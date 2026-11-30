//! CPU-only state for the opt-in versioned Windows atlas. No GPU calls.
pub(super) const PAGE_LIMIT: usize = 8 * 1024 * 1024;
pub(super) const SHADOW_LIMIT: usize = 32 * 1024 * 1024;
pub(super) const RETIRED_LIMIT: usize = 32 * 1024 * 1024;

use std::sync::atomic::{AtomicBool, Ordering};
static EXPERIMENT_OWNER: AtomicBool = AtomicBool::new(false);

/// One admitted experimental atlas in this process. Not Clone. Store LAST in
/// its owner so resource fields drop before admission becomes available again.
pub(super) struct ExperimentLease<'a> { gate: &'a AtomicBool }
impl ExperimentLease<'static> {
    pub(super) fn acquire(enabled: bool) -> Option<Self> {
        Self::try_on(&EXPERIMENT_OWNER, enabled)
    }
}
impl<'a> ExperimentLease<'a> {
    fn try_on(gate: &'a AtomicBool, enabled: bool) -> Option<Self> {
        if !enabled { return None; }
        gate.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok().map(|_| Self { gate })
    }
}
impl Drop for ExperimentLease<'_> {
    fn drop(&mut self) { self.gate.store(false, Ordering::Release); }
}

/// Publish nothing until creation succeeds or the original backing is fully
/// updated. The caller marks its shadow committed only on Ok.
pub(super) fn prepare_commit<T, E>(can_version: bool,
    create: impl FnOnce() -> Result<T, E>,
    fallback: impl FnOnce() -> Result<(), E>) -> Result<Option<T>, E> {
    if can_version {
        if let Ok(version) = create() { return Ok(Some(version)); }
    }
    fallback()?;
    Ok(None)
}

pub(super) fn image_len(width: usize, height: usize, bpp: usize) -> Option<usize> {
    if width == 0 || height == 0 || !matches!(bpp, 1 | 4) { return None; }
    width.checked_mul(height)?.checked_mul(bpp)
}

/// Tracks cumulative retained backing versions until device reset/destruction.
/// This deliberately does not promise GPU completion or recycle live resources.
#[derive(Default)]
pub(super) struct VersionBudget { used: usize }
impl VersionBudget {
    pub(super) fn can_retain(&self, bytes: usize) -> bool {
        self.used.checked_add(bytes).is_some_and(|n| n <= RETIRED_LIMIT)
    }
    pub(super) fn retained(&mut self, bytes: usize) {
        assert!(self.can_retain(bytes));
        self.used += bytes;
    }
}

pub(super) struct PageShadow {
    pub(super) pixels: Vec<u8>,
    pub(super) width: usize,
    height: usize,
    bpp: usize,
    revision: u64,
    committed: u64,
}
impl PageShadow {
    pub(super) fn new(width: usize, height: usize, bpp: usize, already_used: usize) -> Option<Self> {
        let len = image_len(width, height, bpp)?;
        if len > PAGE_LIMIT || already_used.checked_add(len)? > SHADOW_LIMIT { return None; }
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(len).ok()?;
        pixels.resize(len, 0);
        Some(Self { pixels, width, height, bpp, revision: 0, committed: 0 })
    }
    pub(super) fn pitch(&self) -> usize { self.width * self.bpp }
    pub(super) fn dirty(&self) -> bool { self.revision != self.committed }
    pub(super) fn committed(&mut self) { self.committed = self.revision; }
    pub(super) fn write(&mut self, x: usize, y: usize, w: usize, h: usize, bytes: &[u8]) -> Result<(), &'static str> {
        let len = image_len(w, h, self.bpp).ok_or("invalid tile dimensions")?;
        if x.checked_add(w).filter(|n| *n <= self.width).is_none()
            || y.checked_add(h).filter(|n| *n <= self.height).is_none() || len != bytes.len() {
            return Err("invalid tile bounds or byte count");
        }
        let next = self.revision.checked_add(1).ok_or("atlas revision overflow")?;
        let row = w * self.bpp;
        for iy in 0..h {
            let dst = (y + iy) * self.pitch() + x * self.bpp;
            self.pixels[dst..dst + row].copy_from_slice(&bytes[iy * row..(iy + 1) * row]);
        }
        self.revision = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn admission_disabled_denied_and_reacquired_after_close() {
        let gate=AtomicBool::new(false);
        assert!(ExperimentLease::try_on(&gate,false).is_none());
        for _ in 0..1000 {
            let lease=ExperimentLease::try_on(&gate,true).unwrap();
            assert!(ExperimentLease::try_on(&gate,true).is_none());
            drop(lease); assert!(!gate.load(Ordering::Acquire));
        }
    }
    #[test] fn simultaneous_windows_admit_exactly_one() {
        let gate=AtomicBool::new(false);
        let barrier=std::sync::Barrier::new(16);
        let winners=std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..16 { scope.spawn(|| {
                barrier.wait();
                let lease=ExperimentLease::try_on(&gate,true);
                if lease.is_some() { winners.fetch_add(1,Ordering::Relaxed); }
                // Nobody drops until every competing acquisition has finished.
                barrier.wait(); drop(lease);
            }); }
        });
        assert_eq!(winners.load(Ordering::Relaxed),1);
        assert!(ExperimentLease::try_on(&gate,true).is_some());
    }
    #[test] fn failed_constructor_and_unwind_return_admission() {
        let gate=AtomicBool::new(false);
        let fail=|| -> Result<(),()> { let _lease=ExperimentLease::try_on(&gate,true).unwrap(); Err(()) };
        assert!(fail().is_err()); assert!(!gate.load(Ordering::Acquire));
        let result=std::panic::catch_unwind(|| {
            let _lease=ExperimentLease::try_on(&gate,true).unwrap(); panic!("injected constructor failure");
        });
        assert!(result.is_err()); assert!(!gate.load(Ordering::Acquire));
    }
    #[test] fn concurrent_repeated_open_close_never_overlaps_owners() {
        let gate=AtomicBool::new(false);
        let active=std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..8 { scope.spawn(|| {
                for _ in 0..500 {
                    if let Some(lease)=ExperimentLease::try_on(&gate,true) {
                        assert_eq!(active.fetch_add(1,Ordering::SeqCst),0);
                        std::thread::yield_now();
                        assert_eq!(active.fetch_sub(1,Ordering::SeqCst),1);
                        drop(lease);
                    } else { std::thread::yield_now(); }
                }
            }); }
        });
        assert_eq!(active.load(Ordering::SeqCst),0);
        assert!(!gate.load(Ordering::Acquire));
    }
    #[test] fn live_atlas_failure_keeps_lease_until_its_resources_drop() {
        let gate=AtomicBool::new(false);
        let lease=ExperimentLease::try_on(&gate,true).unwrap();
        assert!(PageShadow::new(usize::MAX,1,4,0).is_none());
        assert_eq!(prepare_commit::<u8,_>(true,||Err("SRV"),||Ok(())),Ok(None));
        assert!(ExperimentLease::try_on(&gate,true).is_none());
        drop(lease); assert!(ExperimentLease::try_on(&gate,true).is_some());
    }
    #[test] fn owner_drop_and_device_reset_release_resources_before_lease() {
        struct Resource<'a>(&'a AtomicBool);
        impl Drop for Resource<'_> { fn drop(&mut self) { assert!(self.0.load(Ordering::Acquire)); } }
        struct Owner<'a> { resources:Vec<Resource<'a>>, lease:Option<ExperimentLease<'a>> }
        let gate=AtomicBool::new(false);
        let mut owner=Owner{resources:vec![Resource(&gate)],lease:ExperimentLease::try_on(&gate,true)};
        owner.resources.clear(); // reset must clear every resource first
        owner.lease=None;
        assert!(!gate.load(Ordering::Acquire));
        let other=ExperimentLease::try_on(&gate,true).unwrap();
        owner.lease=ExperimentLease::try_on(&gate,true); // reset loser is legacy
        assert!(owner.lease.is_none()); drop(other);
        owner.lease=ExperimentLease::try_on(&gate,true);
        owner.resources.push(Resource(&gate)); drop(owner);
        assert!(!gate.load(Ordering::Acquire));
    }
    #[test] fn successful_version_never_mutates_old_backing() {
        assert_eq!(prepare_commit(true, || Ok::<_, ()>(42), || panic!("must not upload old texture")), Ok(Some(42)));
    }
    #[test] fn failed_creation_falls_back_before_publication() {
        let calls=std::cell::Cell::new(0);
        assert_eq!(prepare_commit::<u8,_>(true, || Err("SRV failed"), || { calls.set(calls.get()+1); Ok(()) }), Ok(None));
        assert_eq!(calls.get(),1);
    }
    #[test] fn removed_device_never_reports_committed() {
        assert_eq!(prepare_commit::<u8,_>(true, || Err("removed"), || Err("removed")), Err("removed"));
    }
    #[test] fn budget_exhaustion_does_not_create_another_resource() {
        assert_eq!(prepare_commit::<u8,()>(false, || panic!("must respect cap"), || Ok(())), Ok(None));
    }
    #[test] fn mono_rows_preserve_old_pixels_and_zero_padding() {
        let mut p = PageShadow::new(5, 4, 1, 0).unwrap();
        p.write(1, 1, 2, 2, &[1, 2, 3, 4]).unwrap();
        p.committed();
        p.write(4, 3, 1, 1, &[9]).unwrap();
        assert_eq!(p.pixels, [0,0,0,0,0, 0,1,2,0,0, 0,3,4,0,0, 0,0,0,0,9]);
        assert!(p.dirty());
    }
    #[test] fn bgra_row_pitch_nonzero_offset() {
        let mut p = PageShadow::new(4, 3, 4, 0).unwrap();
        p.write(2, 1, 1, 2, &[1,2,3,4,5,6,7,8]).unwrap();
        assert_eq!(&p.pixels[24..28], &[1,2,3,4]);
        assert_eq!(&p.pixels[40..44], &[5,6,7,8]);
        assert_eq!(p.pixels.iter().filter(|v| **v != 0).count(), 8);
    }
    #[test] fn invalid_write_is_atomic() {
        let mut p = PageShadow::new(3, 3, 1, 0).unwrap();
        for (x,y,w,h,b) in [(3,0,1,1,vec![1]), (0,3,1,1,vec![1]), (usize::MAX,0,2,1,vec![1,2]), (0,0,2,2,vec![1]), (0,0,0,1,vec![])] {
            assert!(p.write(x,y,w,h,&b).is_err());
            assert!(p.pixels.iter().all(|v| *v == 0));
            assert!(!p.dirty());
        }
    }
    #[test] fn page_and_total_limits_are_inclusive() {
        assert!(PageShadow::new(1024,2048,4,SHADOW_LIMIT-PAGE_LIMIT).is_some());
        assert!(PageShadow::new(1024,2048,4,SHADOW_LIMIT-PAGE_LIMIT+1).is_none());
        assert!(PageShadow::new(1025,2048,4,0).is_none());
        assert!(PageShadow::new(1,1,1,usize::MAX).is_none());
        assert!(PageShadow::new(usize::MAX,2,4,0).is_none());
        assert!(PageShadow::new(1,1,2,0).is_none());
    }
    #[test] fn failed_commit_stays_dirty_retry_preserves_new_content() {
        let mut p = PageShadow::new(2,2,1,0).unwrap();
        p.write(0,0,1,1,&[8]).unwrap();
        // A failed GPU transaction does not call committed().
        assert!(p.dirty()); assert_eq!(p.pixels[0],8);
        p.committed(); assert!(!p.dirty());
        p.write(1,1,1,1,&[9]).unwrap();
        assert!(p.dirty()); assert_eq!(p.pixels[0],8);
    }
    #[test] fn retirement_cap_and_reset() {
        let mut b=VersionBudget::default();
        for _ in 0..4 { assert!(b.can_retain(PAGE_LIMIT)); b.retained(PAGE_LIMIT); }
        assert!(!b.can_retain(1)); assert!(!b.can_retain(usize::MAX));
        b=VersionBudget::default(); assert!(b.can_retain(PAGE_LIMIT));
    }
    #[test] fn reused_slot_has_no_pixels_or_revision_from_old_page() {
        let mut old=PageShadow::new(2,2,1,0).unwrap(); old.write(0,0,1,1,&[7]).unwrap();
        drop(old);
        let new=PageShadow::new(2,2,1,0).unwrap();
        assert!(!new.dirty()); assert_eq!(new.pixels,[0;4]);
    }
    #[test] fn revision_overflow_leaves_pixels_unchanged() {
        let mut p=PageShadow::new(1,1,1,0).unwrap(); p.revision=u64::MAX;
        assert!(p.write(0,0,1,1,&[1]).is_err()); assert_eq!(p.pixels,[0]);
    }
}
