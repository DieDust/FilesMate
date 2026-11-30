//! Default-disabled native read authority and bounded, lossless journal intervals.
//! Persisted tokens and private/storage scopes never confer volume authority.
use crate::{ReadScope, Entry, Cancel, error};
use filesmate_compact_index_slice::durable_journal::{JournalAdvance, NativeVolumeBinding};
use fm_platform_windows::ntfs::{Batch, Journal, Record, Volume};
use std::{os::windows::ffi::OsStrExt, path::PathBuf};

pub(super) const MAX_RECORDS: usize = 4096;
pub(super) const MAX_INTERVAL_BYTES: usize = 1024 * 1024;
#[derive(Clone, Copy)]
pub(super) struct ReadBudgets { pub records: usize, pub bytes: usize, pub pages: usize }
impl Default for ReadBudgets {
    fn default() -> Self { Self { records: MAX_RECORDS, bytes: MAX_INTERVAL_BYTES, pages: 128 } }
}
#[derive(Clone, Debug)]
pub(super) struct Observation { pub volume: Volume, pub journal: Journal }
pub(super) fn binding(volume: &Volume) -> NativeVolumeBinding {
    NativeVolumeBinding { guid: volume.guid.clone(), serial: volume.serial, filesystem: volume.filesystem.clone() }
}
/// Implementations are internal. The injected implementation exists only in tests
/// and has no native handle, factory, or route to NativeReader.
pub(super) trait JournalReader {
    fn observe(&mut self) -> Result<Observation, String>;
    fn changes(&mut self, start: i64, journal: u64) -> Result<Batch, String>;
}
pub(super) struct NativeReader {
    authority: ReadScope,
    metadata_scope: ReadScope,
    root: Entry,
    reader: fm_platform_windows::ntfs::Reader,
}
fn with_native_authority<T>(scope: &ReadScope, open: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    // Deliberately precedes even the factory callback, not just DeviceIoControl.
    if !scope.volume_allowed() || scope.inspect_only() {
        return Err("Native journal requires the original authorized volume read scope".into());
    }
    open()
}
impl NativeReader {
    pub(super) fn open(authority: ReadScope, root: Entry) -> Result<Self, String> {
        let (metadata_scope, reader) = with_native_authority(&authority, || {
            // Narrow metadata reads without deriving or replacing native authority.
            let scope = ReadScope::compact_source(root.file.path.clone())?;
            scope.authorize(&root.file.path)?.verify(&root.file).map_err(error)?;
            if !root.is_dir || root.is_link { return Err("Traversable captured root required".into()); }
            let reader = fm_platform_windows::ntfs::Reader::open(&root.file.path).map_err(error)?;
            if reader.volume.serial != root.file.id.volume { return Err("Native root volume differs".into()); }
            Ok((scope, reader))
        })?;
        Ok(Self { authority, metadata_scope, root, reader })
    }
    pub(super) fn metadata_scope(&self) -> ReadScope { self.metadata_scope.clone() }
}
impl JournalReader for NativeReader {
    fn observe(&mut self) -> Result<Observation, String> {
        with_native_authority(&self.authority, || {
            let lease = self.metadata_scope.authorize(&self.root.file.path)?;
            lease.verify(&self.root.file).map_err(error)?;
            let volume = fm_platform_windows::ntfs::volume(&self.root.file.path).map_err(error)?;
            if binding(&volume) != binding(&self.reader.volume) || volume.serial != self.root.file.id.volume {
                return Err("Native root/reader volume binding changed; explicit rebuild required".into());
            }
            let journal = self.reader.journal().map_err(error)?;
            lease.verify(&self.root.file).map_err(error)?;
            Ok(Observation { volume, journal })
        })
    }
    fn changes(&mut self, start: i64, journal: u64) -> Result<Batch, String> {
        with_native_authority(&self.authority, || self.reader.changes(start, journal).map_err(error))
    }
}

pub(super) fn verify_observation(expected: &NativeVolumeBinding, journal_id: u64, start: i64, observed: &Observation) -> Result<(), String> {
    let j = &observed.journal;
    if j.id == 0 || j.first < 0 || j.lowest_valid < 0 || j.next < j.first || j.next < j.lowest_valid || start < 0 {
        return Err("Malformed journal bounds; explicit rebuild required".into());
    }
    if binding(&observed.volume) != *expected || expected.filesystem != "NTFS" {
        return Err("Native volume binding changed; explicit rebuild required".into());
    }
    let saved = crate::ntfs_backend::Cursor { volume: observed.volume.clone(), journal_id, next_usn: start };
    if !matches!(crate::ntfs_backend::continuity(&saved, &observed.volume, j), crate::ntfs_backend::Continuity::Continue) {
        return Err("Journal gap or replacement; explicit rebuild required".into());
    }
    Ok(())
}
pub(super) struct Interval { pub advance: JournalAdvance, pub records: Vec<Record> }
/// Capture one fence, accept every record from every accepted page (including
/// records beyond that fence), and commit only the last page's actual next USN.
pub(super) fn read_interval<R: JournalReader>(reader: &mut R, expected: &NativeVolumeBinding, journal_id: u64,
    start: i64, budgets: ReadBudgets, cancel: &Cancel) -> Result<Interval, String> {
    if budgets.records == 0 || budgets.records > MAX_RECORDS || budgets.bytes == 0 || budgets.bytes > MAX_INTERVAL_BYTES || budgets.pages == 0 || budgets.pages > 128 {
        return Err("Invalid journal interval budgets".into());
    }
    if cancel.is_cancelled() { return Err("Journal chase cancelled".into()); }
    let before = reader.observe()?;
    verify_observation(expected, journal_id, start, &before)?;
    let fence = before.journal.next;
    let mut next = start;
    let mut records = Vec::new();
    let mut bytes = 0usize;
    let mut pages = 0usize;
    while next < fence {
        if cancel.is_cancelled() { return Err("Journal chase cancelled".into()); }
        if pages == budgets.pages { return Err("Journal page budget exceeded; no cursor committed".into()); }
        let page = reader.changes(next, journal_id)?;
        let actual_next = i64::try_from(page.next).map_err(|_| "Journal endpoint exceeds signed USN")?;
        if actual_next <= next { return Err("Nonadvancing journal page; no cursor committed".into()); }
        let mut previous = None;
        let mut page_bytes = 8usize;
        for record in &page.records {
            let name = record.name.encode_wide().collect::<Vec<_>>();
            if name.is_empty() || name == [46] || name == [46,46] || name.iter().any(|n| [0,47,58,92].contains(n)) {
                return Err("Malformed native journal name".into());
            }
            if record.usn < next || record.usn >= actual_next || previous.is_some_and(|u| record.usn < u) {
                return Err("Unsorted/out-of-range journal page; no cursor committed".into());
            }
            previous = Some(record.usn);
            // V3 is the larger accepted native layout. The native parser already
            // bounds its actual buffer; this also bounds injected logical pages.
            page_bytes = page_bytes.checked_add(80 + name.len() * 2).ok_or("Journal payload overflow")?;
        }
        if page_bytes > fm_platform_windows::ntfs::BUFFER_BYTES { return Err("Journal page payload budget exceeded".into()); }
        bytes = bytes.checked_add(page_bytes).ok_or("Journal payload overflow")?;
        if bytes > budgets.bytes || records.len().checked_add(page.records.len()).is_none_or(|n| n > budgets.records) {
            return Err("Journal interval budget exceeded; no prefix cursor committed".into());
        }
        records.extend(page.records);
        next = actual_next;
        pages += 1;
    }
    let after = reader.observe()?;
    // Checking the original cursor catches wrap during this exact read window.
    verify_observation(expected, journal_id, start, &after)?;
    verify_observation(expected, journal_id, next, &after)?;
    if cancel.is_cancelled() { return Err("Journal chase cancelled".into()); }
    Ok(Interval { advance: JournalAdvance { journal_id, from_usn: start, next_usn: next }, records })
}

#[cfg(test)]
#[path="compact_usn_reader_tests.rs"]
mod tests;
