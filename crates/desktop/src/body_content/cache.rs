//! Bounded, process-local extracted text for previously verified documents.
use crate::media_controls::file_change_time::{self, ChangeTime};
use fm_contracts::{Entry, FileId};
use std::{
    collections::VecDeque,
    fs::File,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_FILES: usize = 192;
const MAX_AGE: Duration = Duration::from_secs(90);

#[derive(PartialEq, Eq)]
pub(super) struct Version {
    id: FileId,
    len: u64,
    modified: u64,
    changed: u64,
    format: &'static str,
}

impl Version {
    pub(super) fn verified(file: &File, entry: &Entry, format: &'static str) -> Option<Self> {
        let ChangeTime::Known(changed) = file_change_time::read(file).ok()? else { return None; };
        Some(Self { id: entry.file.id, len: entry.size, modified: entry.modified_ms, changed, format })
    }
}

struct Record {
    version: Version,
    text: Arc<str>,
    pdf_pages: usize,
    last_use: Instant,
}

#[derive(Default)]
struct Cache {
    records: VecDeque<Record>,
    bytes: usize,
}

impl Cache {
    fn discard_oldest(&mut self) {
        if let Some(record) = self.records.pop_front() {
            self.bytes -= record.text.len();
        }
    }
}

static TEXT: Mutex<Cache> = Mutex::new(Cache { records: VecDeque::new(), bytes: 0 });

pub(super) fn get(version: &Version) -> Option<(Arc<str>, usize)> {
    let now = Instant::now();
    let mut cache = TEXT.lock().ok()?;
    while cache.records.front().is_some_and(|record| now.duration_since(record.last_use) > MAX_AGE) {
        cache.discard_oldest();
    }
    let index = cache.records.iter().position(|record| &record.version == version)?;
    let mut record = cache.records.remove(index).expect("verified record position");
    record.last_use = now;
    let hit = (record.text.clone(), record.pdf_pages);
    cache.records.push_back(record);
    Some(hit)
}

pub(super) fn store(version: Version, text: Arc<str>, pdf_pages: usize) {
    let Ok(mut cache) = TEXT.lock() else { return; };
    if text.len() > MAX_BYTES || cache.records.iter().any(|record| record.version == version) { return; }
    while cache.records.len() >= MAX_FILES || cache.bytes + text.len() > MAX_BYTES {
        cache.discard_oldest();
    }
    cache.bytes += text.len();
    cache.records.push_back(Record { version, text, pdf_pages, last_use: Instant::now() });
}

pub(super) fn clear_idle(all: bool) {
    let Ok(mut cache) = TEXT.lock() else { return; };
    if all {
        cache.records.clear();
        cache.records.shrink_to_fit();
        cache.bytes = 0;
        return;
    }
    let now = Instant::now();
    while cache.records.front().is_some_and(|record| now.duration_since(record.last_use) > MAX_AGE) {
        cache.discard_oldest();
    }
}
