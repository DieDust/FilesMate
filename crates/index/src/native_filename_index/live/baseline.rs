//! A directory snapshot can answer filename queries before its SQLite copy is saved.
use super::{Scope, Shared, directory_listing::{Buffers, Listing}, physical_directory};
use super::super::{DIRECTORY, Match, Result, fold, validate_name};
use fm_contracts::FileId;
use memchr::{memchr, memmem::Finder};
use std::{
    borrow::Cow,
    ffi::{OsStr, OsString},
    io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};

pub(super) const ROOT_NODE: u32 = 1;
const QUERY_WINDOW: usize = 1024 * 1024;
const ALLOCATION_CHUNK: usize = 512 * 1024;
const MAX_MEMORY: usize = 256 * 1024 * 1024;
const DIRECTORY_WORKERS: usize = 6;
const DIRECTORY_QUEUE_BYTES: usize = 32 * 1024 * 1024;
const DIRECTORY_BATCH: usize = 512;

#[derive(Clone, Copy)]
struct Name {
    parent: u32,
    end: u32,
    original: u32,
    attributes: u32,
}

pub struct MemoryBaseline {
    root: PathBuf,
    directory: FileId,
    network: bool,
    names: Vec<Name>,
    folded: Vec<u8>,
    original: Vec<u8>,
    volume_layout: bool,
    pub(super) skipped: u64,
    pub(super) incomplete: bool,
    pub(super) checkpoint: Option<crate::ntfs_backend::Cursor>,
}

impl MemoryBaseline {
    pub fn root(&self) -> &Path { &self.root }
    pub fn directory(&self) -> FileId { self.directory }
    pub fn is_network(&self) -> bool { self.network }
    pub fn len(&self) -> u64 { self.names.len() as u64 }
    pub fn is_empty(&self) -> bool { self.names.is_empty() }
    pub fn uses_volume_layout(&self) -> bool { self.volume_layout }

    pub(super) fn memory_bytes(&self) -> usize {
        self.names.capacity() * size_of::<Name>() + self.folded.capacity() + self.original.capacity()
    }

    fn add(&mut self, parent: u32, name: &OsStr, attributes: u32, limit: usize) -> Result<u32> {
        let raw = name.as_encoded_bytes();
        let folded = if raw.is_ascii() && raw.iter().all(|byte| !byte.is_ascii_uppercase()) {
            Cow::Borrowed(raw)
        } else {
            Cow::Owned(fold(&name.to_string_lossy()).into_bytes())
        };
        let mut free = limit.saturating_sub(self.memory_bytes());
        reserve(&mut self.names, 1, &mut free)?;
        reserve(&mut self.folded, folded.len() + 1, &mut free)?;
        let original = if raw == folded.as_ref() {
            0
        } else {
            reserve(&mut self.original, raw.len() + 1, &mut free)?;
            let offset = self.original.len() + 1;
            self.original.extend_from_slice(raw);
            self.original.push(0);
            offset as u32
        };
        self.folded.extend_from_slice(&folded);
        self.folded.push(0);
        let id = self.names.len() as u32 + 2;
        self.names.push(Name { parent, end: self.folded.len() as u32, original, attributes });
        Ok(id)
    }

    fn name(&self, index: usize) -> &OsStr {
        let row = self.names[index];
        let bytes = if row.original == 0 {
            let start = index.checked_sub(1).map_or(0, |previous| self.names[previous].end as usize);
            &self.folded[start..row.end as usize - 1]
        } else {
            let tail = &self.original[row.original as usize - 1..];
            &tail[..memchr(0, tail).expect("captured filename terminator")]
        };
        // Unchanged names came from OsStr on this process. Folded names are UTF-8.
        // Both ranges end at the separator inserted by add, never inside a name.
        unsafe { OsStr::from_encoded_bytes_unchecked(bytes) }
    }

    pub(super) fn records(&self) -> impl Iterator<Item = (u32, &OsStr, u32)> {
        self.names.iter().enumerate()
            .map(|(index, row)| (row.parent, self.name(index), row.attributes))
    }

    fn path(&self, index: usize) -> Option<PathBuf> {
        let mut parts = Vec::new();
        let mut units = self.root.as_os_str().encode_wide().count();
        let mut id = index as u32 + 2;
        while id != ROOT_NODE {
            let position = (id - 2) as usize;
            let name = self.name(position);
            units += 1 + name.encode_wide().count();
            if units > super::super::WIN32_PATH_LIMIT { return None; }
            parts.push(name);
            id = self.names[position].parent;
        }
        let mut path = self.root.clone();
        path.extend(parts.into_iter().rev());
        Some(path)
    }

    /// Visit actual captured names. Resolve paths only for candidates selected
    /// by the same filename, category and scope logic as the durable reader.
    pub fn visit_filtered_until_selected<T>(
        &self,
        text: &str,
        deadline: impl Into<Option<Instant>>,
        mut select: impl FnMut(&OsStr, bool) -> Option<T>,
        mut visit: impl FnMut(Match, T) -> bool,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<(u64, bool)> {
        let query = text.trim();
        if query.len() > 1024 { return Err("Filename search accepts up to 1024 query bytes".into()); }
        if query.contains('\0') { return Ok((0, true)); }
        // A captured local root can be replaced while a long save runs.
        // Network snapshots stay searchable without touching SMB.
        if !self.network {
            let current = fm_platform_windows::inspect(&self.root)?;
            if !current.is_dir || current.is_link || current.file.id != self.directory {
                return Err("Native index source identity changed".into());
            }
        }
        let mut offer = |index: usize| {
            let name = self.name(index);
            let attributes = self.names[index].attributes;
            let is_dir = attributes & DIRECTORY != 0;
            let Some(selected) = select(name, is_dir) else { return true; };
            let Some(path) = self.path(index) else { return true; };
            visit(Match { path, name: name.to_owned(), is_dir, attributes, identity: None }, selected)
        };
        let deadline = deadline.into();
        let mut within_budget = || !cancelled() && deadline.is_none_or(|deadline| Instant::now() < deadline);
        if query.is_empty() {
            for index in 0..self.names.len() {
                if !within_budget() || !offer(index) { return Ok((0, false)); }
            }
            return Ok((0, true));
        }
        let folded = fold(query);
        let finder = Finder::new(folded.as_bytes());
        let overlap = folded.len() - 1;
        let mut start = 0;
        while start < self.folded.len() {
            if !within_budget() { return Ok((0, false)); }
            let end = (start + QUERY_WINDOW + overlap).min(self.folded.len());
            if let Some(offset) = finder.find(&self.folded[start..end]) {
                let offset = (start + offset) as u32;
                let index = self.names.partition_point(|row| row.end <= offset);
                if !offer(index) { return Ok((0, false)); }
                start = self.names[index].end as usize;
            } else if end == self.folded.len() {
                break;
            } else {
                start = end - overlap;
            }
        }
        Ok((0, true))
    }
}

pub(super) fn reserve<T>(values: &mut Vec<T>, added: usize, free: &mut usize) -> Result<()> {
    let needed = values.len() + added;
    if needed <= values.capacity() { return Ok(()); }
    let width = size_of::<T>();
    let extra = needed - values.capacity();
    if extra > *free / width { return Err("Fast filename scan reached its memory budget".into()); }
    let growth = extra.max((values.capacity() / 2).max(ALLOCATION_CHUNK / width)).min(*free / width);
    let previous = values.capacity();
    values.try_reserve_exact(previous + growth - values.len())?;
    *free = free.saturating_sub((values.capacity() - previous) * width);
    Ok(())
}

struct Directory {
    path: PathBuf,
    node: u32,
    check_exclusions: bool,
}

struct Listed {
    name: OsString,
    attributes: u32,
    child: Option<PathBuf>,
}

struct Capture<F> {
    snapshot: MemoryBaseline,
    directories: Vec<Directory>,
    directory_bytes: usize,
    active: usize,
    error: Option<Box<dyn std::error::Error + Send + Sync>>,
    report: F,
    last_report: Instant,
}

impl Directory {
    fn charge(&self) -> usize { size_of::<Self>() + self.path.capacity() }
}

impl<F: FnMut(u64, u64)> Capture<F> {
    fn add(&mut self, parent: &Directory, rows: impl IntoIterator<Item = Listed>,
        limit: usize,
    ) -> Result<()> {
        for row in rows {
            let node = self.snapshot.add(parent.node, &row.name, row.attributes, limit)?;
            if let Some(path) = row.child {
                let child = Directory { path, node, check_exclusions: parent.check_exclusions };
                self.directory_bytes += child.charge();
                if self.directory_bytes > DIRECTORY_QUEUE_BYTES {
                    return Err("Fast filename scan reached its pending directory budget".into());
                }
                self.directories.push(child);
            }
        }
        if self.last_report.elapsed() >= Duration::from_millis(125) {
            (self.report)(self.snapshot.len(), self.snapshot.skipped);
            self.last_report = Instant::now();
        }
        Ok(())
    }
}

pub(super) fn collect(
    scope: &Scope, shared: &Shared, limit: usize, mut report: impl FnMut(u64, u64) + Send,
) -> Result<MemoryBaseline> {
    let directory = scope.inspect_root()?;
    let mut snapshot = MemoryBaseline {
        root: scope.root.root.clone(), directory, network: scope.is_network(), names: Vec::new(), folded: Vec::new(),
        original: Vec::new(), volume_layout: false, skipped: 0, incomplete: false,
        checkpoint: super::journal::initial_cursor(scope),
    };
    if let Some(start) = snapshot.checkpoint.clone() {
        // This is the same read authorization and directory access filtering
        // used by the durable NTFS layout builder.
        match super::store::layout_baseline::capture(
            scope, directory, shared, &start, limit,
            |parent, name, attrs, room| snapshot.add(parent as u32, name, attrs, room).map(u64::from),
            &mut report,
        ) {
            Ok(Some(skipped)) => {
                shared.checkpoint()?;
                if scope.inspect_root()? != directory {
                    return Err("Native index source changed during enumeration".into());
                }
                snapshot.skipped = skipped;
                snapshot.volume_layout = true;
                return Ok(snapshot);
            }
            Ok(None) => {}
            Err(_) => {
                shared.checkpoint()?;
                snapshot.names = Vec::new();
                snapshot.folded = Vec::new();
                snapshot.original = Vec::new();
            }
        }
    }
    let root = Directory { path: snapshot.root.clone(), node: ROOT_NODE, check_exclusions: true };
    let capture = Mutex::new(Capture {
        snapshot, directory_bytes: root.charge(), directories: vec![root],
        active: 0, error: None, report, last_report: Instant::now(),
    });
    let wake = Condvar::new();
    let max_workers = if scope.is_network() { 2 } else { DIRECTORY_WORKERS };
    let workers = thread::available_parallelism().map_or(1, |workers| workers.get().min(max_workers));
    thread::scope(|tasks| {
        for _ in 0..workers {
            let cancel = super::io_budget::volume_cancel();
            let (capture, wake) = (&capture, &wake);
            tasks.spawn(move || {
                let _volume = super::io_budget::with_volume_cancel(cancel);
                read_directories(scope, shared, capture, wake, limit);
            });
        }
    });
    let capture = capture.into_inner().unwrap_or_else(|error| error.into_inner());
    if let Some(error) = capture.error { return Err(error); }
    shared.checkpoint()?;
    if scope.inspect_root()? != directory {
        return Err("Native index source changed during enumeration".into());
    }
    Ok(capture.snapshot)
}

fn read_directories(
    scope: &Scope, shared: &Shared, capture: &Mutex<Capture<impl FnMut(u64, u64)>>,
    wake: &Condvar, limit: usize,
) {
    super::pacing::enter_background();
    let mut buffers = Buffers::new(true);
    let mut rows = Vec::with_capacity(DIRECTORY_BATCH);
    loop {
        let mut parent = {
            let mut state = capture.lock().unwrap_or_else(|error| error.into_inner());
            loop {
                if shared.interrupted() || state.error.is_some() { return; }
                if let Some(next) = state.directories.pop() {
                    state.directory_bytes -= next.charge();
                    state.active += 1;
                    break next;
                }
                if state.active == 0 { return; }
                state = wake.wait_timeout(state, Duration::from_millis(50))
                    .unwrap_or_else(|error| error.into_inner()).0;
            }
        };
        parent.check_exclusions = parent.check_exclusions && scope.excludes_below(&parent.path);
        let mut skipped = 0;
        let mut incomplete = false;
        let result = (|| -> Result<()> {
            let mut listing = match Listing::open(&parent.path, &mut buffers) {
                Ok(listing) => listing,
                Err(error) if parent.node == ROOT_NODE => return Err(error.into()),
                Err(error) => {
                    skipped += 1;
                    incomplete = !matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied);
                    return Ok(());
                }
            };
            let scanned = (|| -> Result<()> {
                for row in &mut listing {
                    shared.checkpoint()?;
                    let Ok(row) = row else {
                        skipped += 1;
                        incomplete = true;
                        continue;
                    };
                    let (name, attributes) = row.into_parts();
                    if validate_name(&name).is_err() { continue; }
                    let path = parent.check_exclusions.then(|| parent.path.join(&name));
                    if path.as_ref().is_some_and(|path| scope.excluded(path)) { continue; }
                    let Ok(attributes) = attributes else {
                        skipped += 1;
                        incomplete = true;
                        continue;
                    };
                    let child = physical_directory(attributes).then(|| path.unwrap_or_else(|| parent.path.join(&name)));
                    rows.push(Listed { name, attributes, child });
                    if rows.len() == DIRECTORY_BATCH {
                        let mut state = capture.lock().unwrap_or_else(|error| error.into_inner());
                        if state.error.is_some() { return Ok(()); }
                        state.add(&parent, rows.drain(..), limit)?;
                        wake.notify_all();
                    }
                }
                Ok(())
            })();
            listing.close(&mut buffers);
            scanned
        })();
        let mut state = capture.lock().unwrap_or_else(|error| error.into_inner());
        state.snapshot.skipped += skipped;
        state.snapshot.incomplete |= incomplete;
        if state.error.is_none() {
            let result = result.and_then(|()| state.add(&parent, rows.drain(..), limit));
            state.error = result.err();
        };
        state.active -= 1;
        wake.notify_all();
    }
}

pub(super) fn memory_budget() -> usize {
    #[repr(C)]
    struct MemoryStatus {
        size: u32,
        load: u32,
        physical_total: u64,
        physical_available: u64,
        other: [u64; 5],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32;
    }
    let mut status = MemoryStatus {
        size: size_of::<MemoryStatus>() as u32, load: 0, physical_total: 0,
        physical_available: 0, other: [0; 5],
    };
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 { return MAX_MEMORY / 4; }
    (status.physical_available / 10).min(MAX_MEMORY as u64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::tests::Fixture;
    use std::{collections::HashSet, fs, sync::atomic::AtomicBool};

    #[test]
    fn memory_queries_keep_original_spelling_and_admit_only_the_selected_tree() {
        let fixture = Fixture::new();
        let mut root = fixture.root("memory");
        let visible = root.root.join("Entries");
        let excluded = root.root.join("Excluded");
        fs::create_dir(&visible).unwrap();
        fs::create_dir(&excluded).unwrap();
        let wanted = visible.join("MiXeD-\u{212a}-\u{6587}.txt");
        fs::write(&wanted, b"visible").unwrap();
        fs::write(excluded.join("mixed-k-\u{6587}.txt"), b"outside the scope").unwrap();
        root.exclude.push(excluded);
        let scope = Scope::new(root, &HashSet::new()).unwrap();
        let shared = Shared { stop: AtomicBool::new(false), state: Mutex::new(vec![]), wake: Condvar::new() };
        let capture = collect(&scope, &shared, 4 * 1024 * 1024, |_, _| {}).unwrap();
        let mut matches = Vec::new();
        let (_, complete) = capture.visit_filtered_until_selected("MIXED-k-\u{6587}", Instant::now() + Duration::from_secs(2),
            |_, is_dir| (!is_dir).then_some(()),
            |entry, ()| { matches.push(entry.path); true }, || false).unwrap();
        assert!(complete);
        assert_eq!(matches, [wanted]);
        assert!(!capture.visit_filtered_until_selected("mixed", Instant::now(),
            |_, _| Some(()), |_, ()| panic!("expired search returned a name"), || false).unwrap().1);
    }
}
