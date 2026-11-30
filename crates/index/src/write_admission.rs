//! Shared cache/staging/TEMP space reservations. SOURCE CANDIDATE: not wired yet.
//!
//! Construct exactly one Book for all writers sharing a cache lease. Resolve
//! paths to stable Windows volume identities before requesting a permit. Never
//! use path strings as volume identities. Sampling must fail closed on errors.
//! Existing allocated files are already excluded from free space; only estimated
//! ADDITIONAL peak bytes are reserved. Estimates are not a VFS hard limit.
use std::{collections::BTreeMap, sync::{Arc, Mutex}};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Volume(pub String);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteKind { MainBatch, MftBatch, MftResolve, Mark, Cleanup, Metadata, Checkpoint }
#[derive(Clone, Debug)]
pub struct Demand {
    pub volume: Volume,
    pub additional_peak: u64,
    pub reserve_floor: u64,
}
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub available: u64,
    pub existing_db: u64,
    pub existing_wal: u64,
    pub existing_temp: u64,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Denied {
    Overflow,
    InvalidVolume,
    EmptyPlan,
    Sampling(String),
    Quarantined,
    Space { volume: Volume, available: u64, required: u64 },
}
#[derive(Default)]
struct State {
    outstanding: BTreeMap<Volume, u64>,
    quarantined: bool,
    // Retain the greatest promised floor for the lifetime of this coordinator.
    floors: BTreeMap<Volume, u64>,
}
#[derive(Clone, Default)]
pub struct Book(Arc<Mutex<State>>);
#[must_use = "hold the permit until commit or confirmed rollback; quarantine on ambiguity"]
pub struct Permit {
    book: Book,
    allocations: BTreeMap<Volume, u64>,
    pub kind: WriteKind,
    confirmed_end: bool,
}
impl Book {
    /// Sample under the same lock as reservations, so a second writer cannot
    /// reserve between capacity sampling and accounting. The sampler must only
    /// read capacity/file metadata, and must not re-enter this Book or do SQL.
    pub fn reserve(
        &self,
        kind: WriteKind,
        demands: &[Demand],
        mut sample: impl FnMut(&Volume) -> Result<Sample, String>,
    ) -> Result<Permit, Denied> {
        if demands.is_empty() { return Err(Denied::EmptyPlan); }
        let mut grouped = BTreeMap::<Volume, (u64, u64)>::new();
        for demand in demands {
            if demand.volume.0.is_empty() { return Err(Denied::InvalidVolume); }
            let entry = grouped.entry(demand.volume.clone()).or_default();
            entry.0 = entry.0.checked_add(demand.additional_peak).ok_or(Denied::Overflow)?;
            // One floor on a shared volume; not one floor per database/file.
            entry.1 = entry.1.max(demand.reserve_floor);
        }
        let mut state = self.0.lock().map_err(|_| Denied::Quarantined)?;
        if state.quarantined { return Err(Denied::Quarantined); }
        let mut proposed = BTreeMap::new();
        // Two-phase in-memory admission: no accounting mutates on partial failure.
        for (volume, (bytes, floor)) in &grouped {
            let existing = state.outstanding.get(volume).copied().unwrap_or(0);
            let reserved = existing.checked_add(*bytes).ok_or(Denied::Overflow)?;
            let floor = (*floor).max(state.floors.get(volume).copied().unwrap_or(0));
            let required = reserved.checked_add(floor).ok_or(Denied::Overflow)?;
            let observed = sample(volume).map_err(Denied::Sampling)?;
            observed.existing_db.checked_add(observed.existing_wal)
                .and_then(|n| n.checked_add(observed.existing_temp)).ok_or(Denied::Overflow)?;
            if observed.available < required {
                return Err(Denied::Space { volume: volume.clone(), available: observed.available, required });
            }
            proposed.insert(volume.clone(), reserved);
        }
        state.outstanding.extend(proposed);
        for (volume, (_, floor)) in &grouped {
            let retained = state.floors.entry(volume.clone()).or_default();
            *retained = (*retained).max(*floor);
        }
        Ok(Permit {
            book: self.clone(),
            allocations: grouped.into_iter().map(|(v, (bytes, _))| (v, bytes)).collect(),
            kind,
            confirmed_end: false,
        })
    }
}
impl Permit {
    /// Call only after successful COMMIT, confirmed ROLLBACK, or refusal before
    /// starting any SQL. Never call merely because a transaction object dropped.
    pub fn finish_after_confirmed_end(mut self) { self.confirmed_end = true; }
    /// Use BEFORE dropping a writer whose commit/rollback outcome is unknown.
    /// Blocks all future writers using this Book. Do not reset in place: close
    /// all old connections, release the cache lease, reopen and verify recovery,
    /// then build a new Book. This flag is NOT durable recovery evidence.
    pub fn quarantine(self) {
        if let Ok(mut state) = self.book.0.lock() { state.quarantined = true; };
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        if let Ok(mut state) = self.book.0.lock() {
            // Panic/unwind or forgotten confirmation fails closed as well.
            if !self.confirmed_end { state.quarantined = true; }
            for (volume, bytes) in &self.allocations {
                match state.outstanding.get(volume).copied().and_then(|n| n.checked_sub(*bytes)) {
                    Some(0) => { state.outstanding.remove(volume); }
                    Some(remaining) => { state.outstanding.insert(volume.clone(), remaining); }
                    None => { state.quarantined = true; }
                }
            }
        }
    }
}

/// Actual encoded batch sizes and affected-row sizes must be measured by the
/// caller, BEFORE starting a transaction. Includes duplicated path/name/JSON
/// encodings and old row bytes for updates. This deliberately does not accept a
/// configured database capacity as an input.
#[derive(Clone, Copy, Debug)]
pub struct BatchShape {
    pub rows: u64,
    pub new_encoded_bytes: u64,
    pub old_encoded_bytes: u64,
    pub page_size: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Estimate { pub main: u64, pub wal: u64 }
impl BatchShape {
    /// Conservative planning estimate, NOT a guaranteed SQLite write bound:
    /// FTS merges, triggers and range writes require separately bounded plans.
    /// Caller must split oversized input batches rather than reject the dataset.
    pub fn estimate(self) -> Result<Estimate, Denied> {
        if self.page_size < 512 || self.page_size > 65536 || !self.page_size.is_power_of_two() {
            return Err(Denied::Sampling("invalid SQLite page size".into()));
        }
        let payload = self.new_encoded_bytes.checked_add(self.old_encoded_bytes).ok_or(Denied::Overflow)?;
        let amplified = payload.checked_mul(16).ok_or(Denied::Overflow)?;
        let pages = amplified.checked_add(self.page_size - 1).ok_or(Denied::Overflow)? / self.page_size;
        // Per-row B-tree/index allowance plus a small transaction fixed cost.
        let dirty = pages.checked_add(self.rows.checked_mul(96).ok_or(Denied::Overflow)?)
            .and_then(|n| n.checked_add(32)).ok_or(Denied::Overflow)?;
        Ok(Estimate {
            main: dirty.checked_mul(self.page_size).ok_or(Denied::Overflow)?,
            wal: dirty.checked_mul(self.page_size + 24).and_then(|n| n.checked_add(32)).ok_or(Denied::Overflow)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn d(v: &str, bytes: u64) -> Demand { Demand { volume: Volume(v.into()), additional_peak: bytes, reserve_floor: 10 } }
    fn sample(available: u64) -> Sample { Sample { available, existing_db: 1000, existing_wal: 100, existing_temp: 80 } }
    #[test]
    fn shared_volume_adds_demands_once_and_does_not_subtract_existing_files() {
        let book = Book::default();
        let permit = book.reserve(WriteKind::MainBatch, &[d("A", 20), d("A", 30)], |_| Ok(sample(60))).unwrap();
        assert_eq!(book.0.lock().unwrap().outstanding[&Volume("A".into())], 50);
        permit.finish_after_confirmed_end();
        assert!(book.0.lock().unwrap().outstanding.is_empty());
    }
    #[test]
    fn concurrent_writers_cannot_spend_same_free_space() {
        let book = Book::default();
        let first = book.reserve(WriteKind::MainBatch, &[d("A", 30)], |_| Ok(sample(60))).unwrap();
        let worker = book.clone();
        assert!(std::thread::spawn(move || worker.reserve(WriteKind::MftBatch, &[d("A", 30)], |_| Ok(sample(60))).is_err()).join().unwrap());
        first.finish_after_confirmed_end();
        assert!(book.reserve(WriteKind::MftBatch, &[d("A", 30)], |_| Ok(sample(60))).is_ok());
    }
    #[test]
    fn multi_volume_rejection_reserves_nothing() {
        let book = Book::default();
        assert!(book.reserve(WriteKind::Cleanup, &[d("A", 20), d("B", 30)], |v| Ok(sample(if v.0=="A" {30} else {39}))).is_err());
        assert!(book.0.lock().unwrap().outstanding.is_empty());
    }
    #[test]
    fn sampling_failure_reserves_nothing() {
        let book = Book::default();
        assert!(book.reserve(WriteKind::Mark, &[d("A", 20)], |_| Err("volume unavailable".into())).is_err());
        assert!(book.0.lock().unwrap().outstanding.is_empty());
    }
    #[test]
    fn quarantine_blocks_other_writers_after_permit_is_released() {
        let book = Book::default();
        book.reserve(WriteKind::Metadata, &[d("A", 1)], |_| Ok(sample(11))).unwrap().quarantine();
        assert!(matches!(book.reserve(WriteKind::Checkpoint, &[d("A", 1)], |_| Ok(sample(u64::MAX))), Err(Denied::Quarantined)));
    }
    #[test]
    fn exact_boundary_one_byte_and_overflow() {
        let book = Book::default();
        assert!(book.reserve(WriteKind::MftResolve, &[d("A", 20)], |_| Ok(sample(29))).is_err());
        let permit=book.reserve(WriteKind::MftResolve, &[d("A", 20)], |_| Ok(sample(30))).unwrap();
        permit.finish_after_confirmed_end(); // No SQL started in this policy test.
        assert!(matches!(book.reserve(WriteKind::MainBatch, &[d("A", u64::MAX)], |_| Ok(sample(u64::MAX))), Err(Denied::Overflow)));
    }
    #[test]
    fn unconfirmed_drop_quarantines_even_after_accounting_release() {
        let book = Book::default();
        let permit = book.reserve(WriteKind::MainBatch, &[d("A", 1)], |_| Ok(sample(11))).unwrap();
        drop(permit);
        assert!(book.0.lock().unwrap().outstanding.is_empty());
        assert!(matches!(book.reserve(WriteKind::MainBatch, &[d("A", 1)], |_| Ok(sample(11))), Err(Denied::Quarantined)));
    }
    #[test]
    fn later_writer_cannot_reduce_existing_reserve_floor() {
        let book = Book::default();
        let mut high = d("A", 20); high.reserve_floor = 100;
        let first = book.reserve(WriteKind::MainBatch, &[high], |_| Ok(sample(140))).unwrap();
        assert!(book.reserve(WriteKind::MftBatch, &[d("A", 21)], |_| Ok(sample(140))).is_err());
        first.finish_after_confirmed_end();
    }
    #[test]
    fn estimate_uses_input_not_database_cap_and_checks_overflow() {
        let small = BatchShape { rows: 1, new_encoded_bytes: 1024, old_encoded_bytes: 0, page_size: 4096 };
        let a = small.estimate().unwrap();
        let b = BatchShape { old_encoded_bytes: 1048576, ..small }.estimate().unwrap();
        assert!(b.main > a.main && b.wal > a.wal);
        assert!(BatchShape { new_encoded_bytes: u64::MAX, ..small }.estimate().is_err());
        assert!(BatchShape { page_size: 0, ..small }.estimate().is_err());
    }
}
