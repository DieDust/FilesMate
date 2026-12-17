//! A warm read-only snapshot owned by the launcher. The manager uses its broker.
use super::{Cancel, Config, wire};
use fm_contracts::{Entry, LocatedFile, ViewOptions, path_on_volume, volume_reads};
use fm_index::{native_entry_order_with_tags, native_entry_plan_terms, native_filename_index::{LiveChanges, Match, MemoryBaseline, Snapshot}};
use fm_query::{categories::{Builtin, Category}, conditions::{Conditions, SearchQuery}, syntax::Flags};
use std::{
    cmp::Ordering,
    collections::{BinaryHeap, HashMap, HashSet},
    ffi::OsStr, fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Mutex, atomic::{AtomicUsize, Ordering as AtomicOrdering}},
    thread,
    time::{Duration, Instant},
};

const INSPECTION_BATCH: usize = 128;
// Full local queries verify every entry even with a warm filename index.
// Amortize scoped thread creation, keeping the same global lane cap, live
// handle checks and per-candidate cancellation. Long paths flush earlier.
const FULL_INSPECTION_BATCH: usize = 1024;
const INSPECTION_PATH_BYTES: usize = 512 * 1024;
const EARLY_INSPECTIONS: usize = 8;
const INSPECTION_LANE_MIN: usize = 32;
const EXTRA_INSPECTION_LANES: usize = 3;
const READ_CACHE_IDLE: Duration = Duration::from_secs(15);
const CONNECTION_CLOSE_IDLE: Duration = Duration::from_secs(45);
static INSPECTION_LANES: AtomicUsize = AtomicUsize::new(EXTRA_INSPECTION_LANES);

pub(super) struct Source {
    reader: Mutex<Reader>,
    root: LocatedFile,
    storage: PathBuf,
    network: bool,
    changes: Option<LiveChanges>,
}

struct Reader {
    snapshot: Option<Snapshot>,
    last_query: Option<Instant>,
}

enum ReadView<'a> {
    Memory(&'a MemoryBaseline),
    Durable(&'a Snapshot),
}

impl ReadView<'_> {
    fn revision(&self) -> Result<u64, String> {
        match self {
            Self::Memory(_) => Ok(0),
            Self::Durable(snapshot) => snapshot.revision().map_err(|error| error.to_string()),
        }
    }

    fn visit_terms<T>(
        &self, terms: &[&str], deadline: Option<Instant>,
        select: impl FnMut(&OsStr, bool) -> Option<T>,
        visit: impl FnMut(Match, T) -> bool,
        cancelled: impl FnMut() -> bool + Send + 'static,
    ) -> Result<(u64, bool), String> {
        match self {
            Self::Memory(snapshot) => snapshot.visit_filtered_until_selected(
                terms.first().copied().unwrap_or(""), deadline, select, visit, cancelled,
            ),
            Self::Durable(snapshot) => snapshot.visit_filtered_until_selected_terms(
                terms, deadline, select, visit, cancelled,
            ),
        }.map_err(|error| error.to_string())
    }
}

impl Source {
    pub(super) fn open(
        storage: &Path, quick_limit: u32, changes: Option<LiveChanges>,
    ) -> Result<(Config, Self), String> {
        if !(1..=1000).contains(&quick_limit) { return Err("Native launcher limit is out of bounds".into()); }
        let (root, snapshot, network) = if let Some(seed) = changes.as_ref().and_then(LiveChanges::memory_baseline) {
            if seed.is_network() {
                (
                    LocatedFile { id: seed.directory(), path: seed.root().to_path_buf() },
                    None,
                    true,
                )
            } else {
                let _read = volume_reads().enter(seed.root(), false, &Cancel::default())?;
                let root = directory(seed.root())?;
                if root.id != seed.directory() {
                    return Err("Native snapshot root identity changed".into());
                }
                (root, None, false)
            }
        } else {
            let (root, snapshot, network) = open_durable(storage)?;
            (root, Some(snapshot), network)
        };
        let config = Config {
            compound_client: false,
            endpoint: String::new(),
            server_pid: std::process::id(),
            root: root.clone(),
        };
        Ok((config, Self {
            reader: Mutex::new(Reader { snapshot, last_query: None }), root, storage: storage.to_owned(), network, changes,
        }))
    }

    pub(super) fn storage(&self) -> &Path { &self.storage }

    pub(super) fn is_network(&self) -> bool { self.network }

    pub(super) fn same_changes(&self, changes: Option<&LiveChanges>) -> bool {
        match (self.changes.as_ref(), changes) {
            (Some(old), Some(new)) => old.same_source(new),
            (None, None) => true,
            _ => false,
        }
    }

    pub(super) fn revision(&self) -> Result<u64, String> {
        let pending = self.changes.as_ref().map_or(0, LiveChanges::revision);
        if self.changes.as_ref().and_then(LiveChanges::memory_baseline).is_some() {
            return Ok(pending);
        }
        let _read = volume_reads().enter(&self.storage, false, &Cancel::default())?;
        let mut reader = self.reader.lock().map_err(|_| "Native index read lock poisoned")?;
        ReadView::Durable(self.durable(&mut reader.snapshot)?).revision().map(|revision| revision + pending)
    }

    pub(super) fn release_idle_cache(&self, now: Instant) -> bool {
        let Ok(_read) = volume_reads().enter(&self.storage, false, &Cancel::default()) else { return false; };
        let Ok(mut reader) = self.reader.try_lock() else { return false; };
        let Some(last) = reader.last_query else {
            return false;
        };
        let idle = now.saturating_duration_since(last);
        if idle >= CONNECTION_CLOSE_IDLE {
            reader.last_query = None;
            return reader.snapshot.take().is_some();
        }
        if idle >= READ_CACHE_IDLE {
            return reader.snapshot.as_ref().is_some_and(|snapshot| snapshot.release_read_cache().is_ok());
        }
        false
    }

    pub(super) fn release_cache_now(&self, drop_connection: bool) -> bool {
        let Ok(_read) = volume_reads().enter(&self.storage, false, &Cancel::default()) else { return false; };
        let Ok(mut reader) = self.reader.try_lock() else { return false; };
        if drop_connection {
            reader.last_query = None;
            return reader.snapshot.take().is_some();
        }
        reader.snapshot.as_ref().is_some_and(|snapshot| snapshot.release_read_cache().is_ok())
    }

    pub(super) fn release_device_cache(&self, volumes: &[PathBuf]) -> Result<(), String> {
        if volumes.iter().any(|root| path_on_volume(&self.storage, root)) {
            let mut reader = self.reader.try_lock().map_err(|error| error.to_string())?;
            reader.snapshot = None;
            reader.last_query = None;
        }
        Ok(())
    }

    fn durable<'a>(&self, slot: &'a mut Option<Snapshot>) -> Result<&'a Snapshot, String> {
        if slot.is_none() {
            let (root, snapshot, _) = open_durable(&self.storage)?;
            if root != self.root { return Err("Native snapshot root identity changed".into()); }
            *slot = Some(snapshot);
        }
        Ok(slot.as_ref().expect("opened durable snapshot"))
    }

    #[cfg(test)]
    fn query(&self, query: &wire::Query, cancel: &Cancel, lease: &Cancel)
        -> Result<(u64, Vec<Entry>, Option<usize>), String>
    {
        self.query_ordered(query, cancel, lease, &entry_order(query, cancel)?)
    }

    pub(super) fn query_ordered(&self, query: &wire::Query, cancel: &Cancel, lease: &Cancel,
                                order: &fm_index::NativeEntryOrder)
        -> Result<(u64, Vec<Entry>, Option<usize>), String>
    {
        let max_limit = if query.document_candidates { fm_contracts::DOCUMENT_CANDIDATE_LIMIT as u32 } else { 1000 };
        if !(1..=max_limit).contains(&query.limit) {
            return Err("Unsupported native search query budget".into());
        }
        let compare = |a: &Entry, b: &Entry| order.compare(a, b);
        let limit = query.limit as usize;
        let mut hits = BinaryHeap::with_capacity(limit);
        let budget = if limit <= 51 { Duration::from_millis(220) } else { Duration::from_secs(4) };
        let mut matched = 0usize;
        let (revision, complete) = self.scan(query, cancel, lease, Some(budget), |entry| {
            let ranked = Ranked { entry, order: &compare };
            matched += 1;
            if hits.len() < limit {
                hits.push(ranked);
            } else if hits.peek().is_some_and(|worst| ranked < *worst) {
                *hits.peek_mut().expect("full result window") = ranked;
            }
        })?;
        Ok((revision, hits.into_sorted_vec().into_iter().map(|hit| hit.entry).collect(),
            complete.then_some(matched)))
    }

    pub(super) fn scan(
        &self, query: &wire::Query, cancel: &Cancel, lease: &Cancel, budget: Option<Duration>,
        mut offer: impl FnMut(Entry),
    ) -> Result<(u64, bool), String> {
        let source_read = if self.network {
            None
        } else {
            Some(volume_reads().enter(&self.root.path, true, cancel)?)
        };
        let storage_read = volume_reads().enter(&self.storage, false, cancel)?;
        let _timing = fm_contracts::directory_timing::Span::new("native_filename_query", &self.root.path);
        let options = query.native_options.as_ref().ok_or("Native search options are absent")?;
        let search = options.search.as_ref().ok_or("Native search filters are absent")?;
        search.validate()?;
        if options.filter.encode_utf16().count() > 2048 || options.filter.contains('\0') {
            return Err("Unsupported native search order or query budget".into());
        }
        let category = Category {
            id: search.category.id.clone(), name: search.category.name.clone(),
            builtin: search.category.builtin.as_deref()
                .map(|id| Builtin::from_id(id).ok_or("Unknown native search category")).transpose()?,
            extensions: search.category.extensions.clone(), visible: search.category.visible,
        };
        category.validate()?;
        if !category.visible { return Err("Hidden search category cannot be submitted".into()); }
        // Take the in-memory view before opening the SQLite read transaction,
        // so a concurrent commit can at most present the same path twice.
        let pending = self.changes.as_ref().map(LiveChanges::view);
        let memory = pending.as_ref().and_then(|view| view.memory.as_deref());
        // Candidate expansion can hold a read transaction through thousands
        // of handle checks. Keep the foreground read connection available.
        let mut foreground = if memory.is_none() && !query.document_candidates && budget.is_some() {
            let mut reader = self.reader.lock().map_err(|_| "Native index read lock poisoned")?;
            reader.last_query = Some(Instant::now());
            Some(reader)
        } else {
            None
        };
        let mut candidates = None;
        let snapshot = if let Some(seed) = memory {
            ReadView::Memory(seed)
        } else {
            let cached = foreground.as_mut().map(|reader| &mut reader.snapshot);
            ReadView::Durable(self.durable(cached.unwrap_or(&mut candidates))?)
        };
        let pending_revision = pending.as_ref().map_or(0, |view| view.revision);
        let revision = snapshot.revision()? + pending_revision;
        if let Some(scope) = &query.directory {
            if scope.source_revision > revision || scope.directory.id.volume != self.root.id.volume
                || !scope.directory.path.starts_with(&self.root.path)
                || directory(&scope.directory.path)? != scope.directory
            {
                return Err("索引目录或版本已变化，请重新选择搜索范围".into());
            }
        }
        // Apps is populated by the launcher's existing registered application catalog.
        if category.builtin == Some(Builtin::Applications) { return Ok((revision, true)); }
        let prepared = search_query(query, options)?;
        let (mut terms, predicate) = native_entry_plan_terms(&prepared, &category)?;
        // Also intersect the instant view filter if provided and pure ASCII/Han,
        // so filtered searches skip non-matching blocks directly.
        if !options.filter.is_empty()
            && options.filter.len() <= 1024
            && terms.iter().map(String::len).sum::<usize>() + options.filter.len() <= 2048
            && options
                .filter
                .chars()
                .all(|c| c.is_ascii() || matches!(c, '\u{3400}'..='\u{9fff}'))
        {
            terms.push(options.filter.clone());
        }
        let term_refs: Vec<&str> = terms.iter().map(String::as_str).collect();
        let filter = options.filter.to_lowercase();
        let hidden: HashSet<_> = search.hidden.iter().copied().collect();
        let deadline = budget.map(|budget| Instant::now() + budget);
        let scope = query.directory.as_ref().map(|scope| &scope.directory.path);
        let batch_limit = if budget.is_none() && !self.network {
            FULL_INSPECTION_BATCH
        } else {
            INSPECTION_BATCH
        };
        let mut candidates = Vec::with_capacity(INSPECTION_BATCH);
        let mut path_bytes = 0;
        let mut inline_remaining = EARLY_INSPECTIONS;
        let cancelled = || source_read.as_ref().is_some_and(|r| r.cancel.is_cancelled())
            || storage_read.cancel.is_cancelled() || lease.is_cancelled() || cancel.is_cancelled();
        let within_budget = || !cancelled() && deadline.is_none_or(|deadline| Instant::now() < deadline);
        let in_scope = |path: &Path| path.is_absolute() && path.to_str().is_some()
            && path.starts_with(&self.root.path)
            && scope.is_none_or(|root| path != root && path.starts_with(root));
        let visible = |entry: &Entry| entry.file.id.volume == self.root.id.volume
            && (options.show_hidden || entry.details.attributes.is_none_or(|a| a & 2 == 0))
            && fm_contracts::matches_allowed_file_patterns(
                entry.is_dir,
                &entry.name,
                &options.allowed_file_patterns,
            )
            && !hidden.contains(&entry.file.id);
        let name_matches = |name: &str, is_dir| {
            (filter.is_empty() || name.to_lowercase().contains(&filter))
                && (search.include_executables || !executable(Path::new(name), is_dir))
        };
        let inspect = |pending: &PendingCandidate| {
            let candidate = &pending.candidate;
            if self.network && !pending.needs_metadata {
                let entry = cached_network_entry(candidate, self.root.id.volume);
                if !visible(&entry) {
                    return None;
                }
                return Some(entry);
            }
            let mut entry = fm_platform_windows::inspect(&candidate.path).ok()?;
            if (!self.network && candidate.identity.is_some_and(|id| id != entry.file.id))
                || candidate.is_dir != entry.is_dir
                || (!self.network && !visible(&entry))
                || (self.network && (!options.show_hidden && entry.details.attributes.is_some_and(|a| a & 2 != 0)))
                || (pending.needs_metadata && !predicate.matches(&entry))
            {
                return None;
            }
            if self.network {
                entry.file.id = cached_network_id(&entry.file.path, self.root.id.volume);
                entry.details.verification = fm_contracts::EntryVerification::DirectorySnapshot;
                if !visible(&entry) { return None; }
            }
            Some(entry)
        };
        let request_stop = cancel.clone();
        let source_stop = source_read.as_ref().map(|r| r.cancel.clone());
        let storage_stop = storage_read.cancel.clone();
        let retired = lease.clone();
        let mut inspected_all = true;
        let mut offered = HashSet::new();
        let mut removed = HashSet::new();
        let moved_dirs: &[(PathBuf, PathBuf)] = pending
            .as_ref()
            .map_or(&[], |view| view.moved_dirs.as_slice());
        if let Some(view) = &pending {
            let mut readable = HashMap::new();
            for (path, present) in &view.paths {
                if !present {
                    removed.insert(path.as_path());
                    continue;
                }
                if !within_budget() {
                    inspected_all = false;
                    break;
                }
                let Some(name) = path.file_name().and_then(|name| name.to_str()) else { continue; };
                if !in_scope(path)
                    || !name_matches(name, true)
                    || [false, true].into_iter().all(|is_dir| {
                        predicate.candidate(name, Some(path), is_dir) == Some(false)
                    })
                {
                    continue;
                }
                let Some(parent) = path.parent() else { continue; };
                if !*readable.entry(parent).or_insert_with(|| readable_parent(parent, &self.root.path)) {
                    continue;
                }
                if let Ok(entry) = fm_platform_windows::inspect(path)
                    && visible(&entry) && name_matches(name, entry.is_dir) && predicate.matches(&entry)
                {
                    offered.insert(path.as_path());
                    offer(entry);
                }
            }
        }
        let (revision, complete) = snapshot.visit_terms(
            &term_refs,
            deadline,
            |name, is_dir| {
                let name = name.to_str()?;
                if !name_matches(name, is_dir) {
                    return None;
                }
                match predicate.candidate(name, None, is_dir) {
                    Some(false) => None,
                    result => Some(result == Some(true)),
                }
            },
            |mut candidate, name_match_known| {
                if !within_budget() {
                    inspected_all = false;
                    return false;
                }
                if !moved_dirs.is_empty() {
                    for (from, to) in moved_dirs {
                        if candidate.path == *from {
                            // The moved directory itself changed name and is already served via `view.paths`.
                            return true;
                        }
                        if let Ok(rel) = candidate.path.strip_prefix(from) {
                            candidate.path = to.join(rel);
                        }
                    }
                }
                if !in_scope(&candidate.path)
                    || offered.contains(candidate.path.as_path())
                    || (!removed.is_empty() && candidate.path.ancestors().any(|path| removed.contains(path)))
                    || candidate.identity.is_some_and(|id| hidden.contains(&id))
                {
                    return true;
                }
                let needs_metadata = if name_match_known {
                    false
                } else {
                    let Some(name) = candidate.name.to_str() else { return true; };
                    match predicate.candidate(name, Some(&candidate.path), candidate.is_dir) {
                        Some(false) => return true,
                        Some(true) => false,
                        None => true,
                    }
                };
                let pending = PendingCandidate { candidate, needs_metadata };
                // Keep small queries direct and retain useful partial results
                // if a later SQLite scan consumes the remaining deadline.
                if inline_remaining != 0 {
                    inline_remaining -= 1;
                    if let Some(entry) = inspect(&pending) {
                        offer(entry);
                    }
                    return true;
                }
                path_bytes += pending.candidate.path.as_os_str().len() + pending.candidate.name.len();
                candidates.push(pending);
                if candidates.len() == batch_limit || path_bytes >= INSPECTION_PATH_BYTES {
                    inspected_all = inspect_batch(&candidates, &within_budget, &inspect, &mut offer);
                    candidates.clear();
                    path_bytes = 0;
                }
                inspected_all
            },
            move || source_stop.as_ref().is_some_and(Cancel::is_cancelled) || storage_stop.is_cancelled()
                || retired.is_cancelled() || request_stop.is_cancelled(),
        )?;
        if inspected_all && !candidates.is_empty() {
            inspected_all = inspect_batch(&candidates, &within_budget, &inspect, &mut offer);
        }
        if cancelled() {
            return Err("Query cancelled".into());
        }
        Ok((revision + pending_revision, complete && inspected_all && pending.as_ref().is_none_or(|view| view.complete)))
    }
}

fn open_durable(storage: &Path) -> Result<(LocatedFile, Snapshot, bool), String> {
    let snapshot = Snapshot::open(storage).map_err(|error| error.to_string())?;
    let root = snapshot.source_root().map_err(|error| error.to_string())?;
    let network = snapshot.is_network_snapshot().map_err(|error| error.to_string())?;
    if network {
        let id = fm_index::native_filename_index::deterministic_network_root_id(&root);
        snapshot.revision().map_err(|error| error.to_string())?;
        return Ok((LocatedFile { id, path: root }, snapshot, true));
    }
    let _read = volume_reads().enter(&root, false, &Cancel::default())?;
    let root = directory(&root)?;
    if snapshot.source_identity().map_err(|error| error.to_string())?.is_some_and(|id| id != root.id) {
        return Err("Native snapshot root identity changed".into());
    }
    snapshot.revision().map_err(|error| error.to_string())?;
    Ok((root, snapshot, false))
}

pub(super) fn cached_network_id(path: &Path, volume: u64) -> fm_contracts::FileId {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in path.to_string_lossy().as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    fm_contracts::FileId { volume, object: h.max(1) }
}

fn cached_network_entry(candidate: &Match, volume: u64) -> Entry {
    Entry {
        file: LocatedFile { id: cached_network_id(&candidate.path, volume), path: candidate.path.clone() },
        name: candidate.name.to_string_lossy().into_owned(),
        is_dir: candidate.is_dir,
        is_link: false,
        size: 0,
        modified_ms: 0,
        details: fm_contracts::EntryDetails {
            verification: fm_contracts::EntryVerification::DirectorySnapshot,
            attributes: Some(candidate.attributes),
            ..Default::default()
        },
    }
}

fn readable_parent(parent: &Path, root: &Path) -> bool {
    parent.ancestors().take_while(|path| path.starts_with(root)).all(|path| {
        fs::symlink_metadata(path).is_ok_and(|metadata| {
            metadata.is_dir() && metadata.file_attributes() & 0x400 == 0
        })
    }) && fs::read_dir(parent).is_ok()
}

struct PendingCandidate {
    candidate: Match,
    needs_metadata: bool,
}

#[cfg(test)]
#[test]
fn full_verification_batch_preserves_order_and_stops_before_next_inspection() {
    let candidates: Vec<_> = (0..FULL_INSPECTION_BATCH).map(|i| {
        let name = format!("项目-{i:05}.MD");
        PendingCandidate { candidate: Match {
            path: PathBuf::from(&name), name: name.into(), is_dir: false, attributes: 0, identity: None,
        }, needs_metadata: false }
    }).collect();
    let mut names = Vec::new();
    let inspect = |p: &PendingCandidate| Some(cached_network_entry(&p.candidate, 5));
    assert!(inspect_batch(&candidates, &|| true, &inspect, |e| names.push(e.name)));
    assert!(names.iter().zip(&candidates).all(|(name, p)| *name == p.candidate.name.to_string_lossy()));
    assert_eq!(names.len(), candidates.len());
    assert!(!inspect_batch(&candidates, &|| false, &|_| panic!("already cancelled"), |_| panic!("late offer")));
}

struct InspectionLanes(usize);

impl InspectionLanes {
    fn acquire(candidates: usize) -> Self {
        let desired = (candidates / INSPECTION_LANE_MIN).saturating_sub(1);
        if desired == 0 {
            return Self(0);
        }
        let previous = INSPECTION_LANES.fetch_update(
            AtomicOrdering::Relaxed,
            AtomicOrdering::Relaxed,
            |available| Some(available.saturating_sub(desired)),
        ).expect("always returns an updated number of verification lanes");
        Self(previous.min(desired))
    }
}

impl Drop for InspectionLanes {
    fn drop(&mut self) {
        if self.0 != 0 {
            INSPECTION_LANES.fetch_add(self.0, AtomicOrdering::Relaxed);
        }
    }
}

fn inspect_chunk(
    candidates: &[PendingCandidate],
    within_budget: &impl Fn() -> bool,
    inspect: &impl Fn(&PendingCandidate) -> Option<Entry>,
    mut offer: impl FnMut(Entry),
) -> bool {
    for candidate in candidates {
        if !within_budget() {
            return false;
        }
        if let Some(entry) = inspect(candidate) {
            offer(entry);
        }
    }
    true
}

fn inspect_batch(
    candidates: &[PendingCandidate],
    within_budget: &(impl Fn() -> bool + Sync),
    inspect: &(impl Fn(&PendingCandidate) -> Option<Entry> + Sync),
    mut offer: impl FnMut(Entry),
) -> bool {
    let extra = InspectionLanes::acquire(candidates.len());
    if extra.0 == 0 {
        return inspect_chunk(candidates, within_budget, inspect, offer);
    }
    thread::scope(|scope| {
        let mut chunks = candidates.chunks(candidates.len().div_ceil(extra.0 + 1));
        let first = chunks.next().expect("a parallel inspection has work");
        let helpers: Vec<_> = chunks.map(|chunk| {
            thread::Builder::new().spawn_scoped(scope, move || {
                let mut checked = Vec::with_capacity(chunk.len());
                let complete = inspect_chunk(chunk, within_budget, inspect, |entry| checked.push(entry));
                (checked, complete)
            }).map_err(|_| chunk)
        }).collect();
        // Preserve visitation order for equal ranks and keep unfinished work
        // out of exact totals when a budget or authority lease expires.
        let mut complete = inspect_chunk(first, within_budget, inspect, &mut offer);
        for worker in helpers {
            match worker {
                Ok(handle) => {
                    let (entries, continued) = handle.join().expect("verification worker panicked");
                    entries.into_iter().for_each(&mut offer);
                    complete &= continued;
                }
                Err(chunk) => complete &= inspect_chunk(chunk, within_budget, inspect, &mut offer),
            }
        }
        complete
    })
}

pub(super) fn entry_order(query: &wire::Query, cancel: &Cancel) -> Result<fm_index::NativeEntryOrder, String> {
    let options = query.native_options.as_ref().ok_or("Native search options are absent")?;
    let search = options.search.as_ref().ok_or("Native search filters are absent")?;
    let tags = if search.sort == "tags" || search.ranking.secondary_sort.as_deref() == Some("tags") {
        if crate::INDEX_READ_SCOPE.get().is_some_and(|scope| !scope.volume_allowed()) {
            return Err("Private index cannot attach a tag catalog".into());
        }
        let root = crate::data_paths::configured_directory().ok_or("标签排序未绑定应用标签仓库")?;
        Some(crate::tag_metadata::search_tag_keys(&root, cancel)?)
    } else { None };
    native_entry_order_with_tags(options, &search_query(query, options)?, tags)
}

fn search_query(query: &wire::Query, options: &ViewOptions) -> Result<SearchQuery, String> {
    let search = options.search.as_ref().ok_or("Native search filters are absent")?;
    Ok(SearchQuery {
        text: query.text.clone(),
        flags: Flags { match_case: options.query_case, match_path: options.query_path,
            regex: options.query_regex, extended: options.query_extended },
        conditions: Conditions { folder: search.conditions.folder.clone(),
            extensions: search.conditions.extensions.clone(), size: search.conditions.size.clone(),
            modified: search.conditions.modified.clone() },
    })
}

fn from_entry(entry: Entry) -> wire::Hit {
    wire::Hit {
        name: entry.name.clone(), path: entry.file.path.to_string_lossy().into_owned(),
        is_dir: entry.is_dir, size: entry.size.min(i64::MAX as u64) as i64,
        drive: String::new(), rank: 0, created: 0, modified: 0, accessed: 0, attributes: 0,
        native_entry: Some(entry),
    }
}

struct Ranked<'a> { entry: Entry, order: &'a dyn Fn(&Entry, &Entry) -> Ordering }
impl Ord for Ranked<'_> {
    fn cmp(&self, other: &Self) -> Ordering { (self.order)(&self.entry, &other.entry) }
}
impl PartialOrd for Ranked<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> { Some(self.cmp(other)) }
}
impl PartialEq for Ranked<'_> {
    fn eq(&self, other: &Self) -> bool { self.cmp(other) == Ordering::Equal }
}
impl Eq for Ranked<'_> {}

pub(super) struct TopHits {
    limit: usize,
    pub(super) order: std::sync::Arc<fm_index::NativeEntryOrder>,
    entries: Vec<Entry>,
}

impl TopHits {
    pub(super) fn new(query: &wire::Query, cancel: &Cancel) -> Result<Self, String> {
        let order = std::sync::Arc::new(entry_order(query, cancel)?);
        Ok(Self { limit: query.limit as usize, order, entries: Vec::new() })
    }

    pub(super) fn add(&mut self, hits: Vec<Entry>) {
        if hits.is_empty() { return; }
        // Each source already uses this same ordering. Keep only the best
        // unique results so a slow source cannot leave all prior rows resident.
        let capacity = self.limit.min(self.entries.len() + hits.len());
        let mut prior = std::mem::take(&mut self.entries).into_iter().peekable();
        let mut incoming = hits.into_iter().peekable();
        let mut merged = Vec::with_capacity(capacity);
        let mut unique = HashSet::with_capacity(capacity);
        while merged.len() < self.limit {
            let next = match (prior.peek(), incoming.peek()) {
                (Some(left), Some(right)) if self.order.compare(left, right).is_gt() => incoming.next(),
                (Some(_), _) => prior.next(),
                (None, Some(_)) => incoming.next(),
                (None, None) => break,
            };
            let entry = next.expect("selected a nonempty source");
            if unique.insert((entry.file.id, entry.file.path.clone())) {
                merged.push(entry);
            }
        }
        self.entries = merged;
    }

    pub(super) fn into_hits(self) -> Vec<wire::Hit> {
        self.entries.into_iter().map(from_entry).collect()
    }
}

pub(super) fn directory(path: &Path) -> Result<LocatedFile, String> {
    let entry = fm_index::read_scope::ReadScope::ordinary().inspect(path).map_err(|error| error.to_string())?;
    if !entry.is_dir || entry.is_link { return Err("Native search requires a physical directory".into()); }
    Ok(entry.file)
}

fn executable(path: &Path, is_dir: bool) -> bool {
    !is_dir && path.extension().and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("com"))
}

#[cfg(test)]
#[test]
fn native_candidates_are_filtered_before_the_cap_and_keep_the_verified_scope() {
    use fm_contracts::{IndexDirectoryScope, SearchSnapshot, ViewOptions};
    use std::{fs, time::{SystemTime, UNIX_EPOCH}};

    let fixture = std::env::temp_dir().join(format!("fm-native-launcher-{}-{}", std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    let root = fixture.join("source");
    let nested = root.join("nested");
    fs::create_dir_all(&nested).unwrap();
    fs::write(root.join("plan-top.txt"), [0; 32]).unwrap();
    fs::write(nested.join("plan-small.txt"), [0; 8]).unwrap();
    fs::write(nested.join("规划 PLAN-large.txt"), [0; 2048]).unwrap();
    let storage = fixture.join("store");
    fm_index::native_filename_index::build_directory(&root, &storage).unwrap();
    let (config, source) = Source::open(&storage, 51, None).unwrap();
    let active = Cancel::default();
    let mut search = SearchSnapshot::default();
    search.conditions.extensions = "txt".into();
    search.conditions.size = ">1kb".into();
    let mut query = wire::Query::filename("plan".into(), 1, None);
    query.native_options = Some(ViewOptions { search: Some(search), ..ViewOptions::default() });
    let (revision, hits, matched) = source.query(&query, &active, &active).unwrap();
    assert_eq!(matched, Some(1));
    assert_eq!(hits.len(), 1);
    let entry = &hits[0];
    assert_eq!(entry.name, "规划 PLAN-large.txt");
    assert_eq!(entry.size, 2048);
    assert_eq!(entry.file, fm_platform_windows::locate(&entry.file.path).unwrap());

    query.text.clear();
    query.directory = Some(IndexDirectoryScope { directory: directory(&config.root.path.join("nested")).unwrap(),
        authority_epoch: 8, source_key: "fixture".into(), source_revision: revision });
    let (_, filtered, _) = source.query(&query, &active, &active).unwrap();
    assert_eq!(filtered, hits);
    query.directory.as_mut().unwrap().source_revision += 1;
    assert!(source.query(&query, &active, &active).is_err());
    query.directory = None;
    let cancelled = Cancel::default();
    cancelled.cancel();
    assert!(source.query(&query, &cancelled, &active).is_err());
}

#[cfg(test)]
#[test]
fn native_batches_keep_live_metadata_ranking_and_exact_counts() {
    use fm_contracts::{IndexDirectoryScope, SearchSnapshot};
    use std::{fs, time::{SystemTime, UNIX_EPOCH}};

    let temp = std::env::temp_dir().canonicalize().unwrap();
    let fixture = temp.join(format!("fm-native-batch-{}-{}", std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    let root = fixture.join("source");
    let folder = root.join("reports");
    fs::create_dir_all(&folder).unwrap();
    let path = |index| folder.join(format!("Report-{index:03}.TXT"));
    for index in 0..160 {
        fs::write(path(index), b"small").unwrap();
    }
    for index in 0..40 {
        fs::write(folder.join(format!("Report-{index:03}.bin")), [0; 4096]).unwrap();
    }
    fs::write(root.join("Report-outside.txt"), [0; 4096]).unwrap();
    fs::create_dir(folder.join("Report-folder.txt")).unwrap();
    let storage = fixture.join("store");
    fm_index::native_filename_index::build_directory(&root, &storage).unwrap();
    for index in 96..160 {
        fs::write(path(index), vec![0; 2048 + index]).unwrap();
    }
    fs::remove_file(path(158)).unwrap();
    fs::remove_file(path(157)).unwrap();
    fs::create_dir(path(157)).unwrap();

    let (config, source) = Source::open(&storage, 51, None).unwrap();
    let mut search = SearchSnapshot::default();
    search.conditions.extensions = "txt".into();
    search.conditions.size = ">1kb".into();
    search.sort = "size".into();
    search.descending = true;
    search.hidden.push(fm_platform_windows::locate(&path(159)).unwrap().id);
    let mut query = wire::Query::filename("REPORT".into(), 52, Some(IndexDirectoryScope {
        directory: directory(&config.root.path.join("reports")).unwrap(),
        authority_epoch: 1,
        source_key: "owned-fixture".into(),
        source_revision: source.revision().unwrap(),
    }));
    query.native_options = Some(ViewOptions { search: Some(search), ..ViewOptions::default() });
    let active = Cancel::default();
    let (revision, hits, matched) = source.query(&query, &active, &active).unwrap();
    assert_eq!(revision, query.directory.unwrap().source_revision);
    assert_eq!(matched, Some(61));
    assert_eq!(hits.len(), 52);
    for (entry, index) in hits.iter().zip((105..=156).rev()) {
        assert_eq!(entry.name, format!("Report-{index:03}.TXT"));
        assert_eq!(entry.size, (2048 + index) as u64);
        assert_eq!(entry.file, fm_platform_windows::locate(&entry.file.path).unwrap());
        assert!(entry.details.verification.verified());
    }
    drop(source);
    let owned = fixture.canonicalize().unwrap();
    assert_eq!(owned.parent(), Some(temp.as_path()));
    assert_eq!(owned.file_name(), fixture.file_name());
    fs::remove_dir_all(owned).unwrap();
}

#[cfg(test)]
#[test]
#[ignore = "owns the process-wide native query actor; run this test alone"]
fn native_catalog_admits_waiting_queries_and_merges_complete_source_windows() {
    use super::*;
    use std::{fs, time::Duration};

    let owned = tempfile::tempdir().unwrap();
    let fixture = owned.path();
    let a = fixture.join("root-a");
    let b = fixture.join("root-b");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    for (root, name, size) in [(&a, "native-match-small.txt", 1), (&a, "native-match-largest.txt", 32),
        (&a, "native-match-large.txt", 16), (&b, "native-match-medium.txt", 8)] {
        fs::write(root.join(name), vec![0; size]).unwrap();
    }
    const MANY: usize = 4_104;
    for number in 0..MANY {
        fs::write(a.join(format!("{number:04}年313历史学历年真题.pdf")), b"sample").unwrap();
    }
    let target = b.join("ZZZ 313历史学考研真题.txt");
    fs::write(&target, b"another indexed root").unwrap();
    let search = |generation, text: &str, column: &str, descending, full| {
        let (sender, receiver) = mpsc::sync_channel(16);
        let ticket = Ticket { session: 740, lane: Lane::Query, generation };
        let options = ViewOptions { query: Some(text.into()), full_filename_results: full,
            search: Some(SearchSnapshot { sort: column.into(), descending, ..Default::default() }),
            ..Default::default() };
        assert!(route(Command::Search { ticket, path: a.clone(), expected: None, scope: fm_index::Scope::Global,
            options, query_generation: generation, cancel: Cancel::default(), reply: sender }).unwrap().is_none());
        receiver
    };
    fn view(receiver: &mpsc::Receiver<DirectoryUpdate>) -> ViewSummary {
        loop {
            match receiver.recv_timeout(Duration::from_secs(6)).unwrap() {
                DirectoryUpdate::View(view) => return view,
                DirectoryUpdate::Error { message, .. } => panic!("{message}"),
                _ => {}
            }
        }
    }
    publish_native_snapshots(&[], 2).unwrap();
    assert!(configured() && !source_ready());
    let waiting = search(1, "native-match", "size", true, false);
    assert!(matches!(view(&waiting).state, LoadState::Loading));

    let sa = fixture.join("store-a");
    let sb = fixture.join("store-b");
    fm_index::native_filename_index::build_directory(&a, &sa).unwrap();
    fm_index::native_filename_index::build_directory(&b, &sb).unwrap();
    let stores = [sa, sb];
    publish_native_snapshots(&stores, 2).unwrap();
    set_native_coverage_complete(true);
    let ready = loop { let update = view(&waiting); if update.total > 0 { break update; } };
    let names: Vec<_> = ready.cached_rows.iter().map(|(_, row)| row.entry.name.as_str()).collect();
    assert_eq!(names, ["native-match-largest.txt", "native-match-large.txt"]);
    let authority = endpoint_set().authority;
    publish_native_snapshots(&stores, 2).unwrap();
    assert_eq!(endpoint_set().authority, authority);
    assert!(matches!(view(&search(2, "absent", "name", false, false)).state, LoadState::Empty));
    // Submit to an isolated panel without running the periodic revision
    // sweep. Its initial full results must still arrive from the worker.
    {
        let mut panels = HashMap::new();
        let (sender, _receiver) = mpsc::sync_channel(16);
        let ticket = Ticket { session: 742, lane: Lane::Query, generation: 1 };
        let options = ViewOptions { query: Some("native-match".into()), full_filename_results: true,
            search: Some(SearchSnapshot::default()), ..Default::default() };
        handle(&native_dispatch_config(), &fm_index::read_scope::ReadScope::ordinary(), None,
            &mut panels, Command::Search { ticket, path: a.clone(), expected: None,
                scope: fm_index::Scope::Global, options, query_generation: 1,
                cancel: Cancel::default(), reply: sender });
        let panel = panels.get_mut(&ticket.session).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(6);
        while panel.host_revision == 0 && !panel.failed && std::time::Instant::now() < until {
            full_search::poll(panel);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(panel.load_state(), LoadState::Complete);
        assert_eq!(panel.rows.len(), 4);
    }
    let full = search(3, "历史", "name", false, true);
    let all = loop {
        let update = view(&full);
        if matches!(update.state, LoadState::Complete) { break update; }
    };
    assert_eq!(all.total, MANY + 1);
    assert_eq!(all.cached_rows.len(), fm_contracts::MAX_PAGE);

    let (sender, receiver) = mpsc::sync_channel(16);
    // Query a separate session with the same full result mode and request a
    // page in the temporary sorted result beyond both old limits.
    let ticket = Ticket { session: 741, lane: Lane::Query, generation: 4 };
    let options = ViewOptions {
        query: Some("313".into()), full_filename_results: true,
        search: Some(SearchSnapshot::default()), ..Default::default()
    };
    assert!(route(Command::Search { ticket, path: a.clone(), expected: None, scope: fm_index::Scope::Global,
        options, query_generation: 4, cancel: Cancel::default(), reply: sender }).unwrap().is_none());
    let complete = loop {
        let update = view(&receiver);
        if matches!(update.state, LoadState::Complete) { break update; }
    };
    assert_eq!(complete.total, MANY + 1);
    assert!(route(Command::Directory(D::Page { ticket, revision: complete.revision, start: MANY - 2 }))
        .unwrap().is_none());
    let late = loop {
        match receiver.recv_timeout(Duration::from_secs(6)).unwrap() {
            DirectoryUpdate::Page { start, rows, .. } if start == MANY - 2 => break rows,
            DirectoryUpdate::Error { message, .. } => panic!("{message}"),
            _ => {}
        }
    };
    assert_eq!(late.len(), 3);
    assert_eq!(late[2].entry.file.path.canonicalize().unwrap(), target.canonicalize().unwrap());
    assert_eq!(late[2].entry.file.id, fm_platform_windows::locate(&target).unwrap().id);
    assert_eq!(late[2].id.0, MANY as i64 + 1);

    let section = |view: &ViewSummary, group| {
        use fm_directory::alphabet_jump::Scope;
        let (reply, positions) = mpsc::sync_channel(1);
        assert!(route(Command::Directory(D::AlphabetJump {
            ticket: view.ticket, revision: view.revision, query_generation: view.query_generation, reply,
        })).unwrap().is_none());
        positions.recv_timeout(Duration::from_secs(1)).unwrap().unwrap().positions(Scope::Files)[group]
    };
    assert_eq!(section(&all, 25), Some(MANY));
    let descending = search(5, "历史", "name", true, true);
    let flipped = view(&descending);
    assert_eq!(flipped.state, LoadState::Complete);
    assert_eq!(flipped.total, all.total);
    assert_eq!(flipped.cached_rows[0].1.entry.file.id, late[2].entry.file.id);
    assert_eq!(section(&flipped, 25), Some(0));
    assert_eq!(section(&flipped, 26), Some(1));
    let by_size = search(6, "历史", "size", false, true);
    let reordered = view(&by_size);
    assert_eq!(reordered.state, LoadState::Complete);
    assert_eq!(reordered.total, all.total);
    assert_eq!(reordered.cached_rows[0].1.entry.size, 6);
    let by_name = search(7, "历史", "name", false, true);
    let ordered = view(&by_name);
    assert_eq!(ordered.state, LoadState::Complete);
    assert_eq!(ordered.total, all.total);
    assert_eq!(section(&ordered, 25), Some(MANY));
    publish_native_snapshots(&stores[1..], 2).unwrap();
    let remaining = view(&search(8, "native-match", "name", false, false));
    assert_eq!(remaining.cached_rows[0].1.entry.name, "native-match-medium.txt");
    shutdown().unwrap();
}

#[cfg(test)]
#[test]
fn network_snapshot_answers_queries_offline_without_touching_source() {
    use fm_contracts::{SearchSnapshot, ViewOptions};
    use fm_index::native_filename_index::{LiveIndex, LiveRoot, RefreshPolicy};
    use std::{fs, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};

    let fixture = std::env::temp_dir().join(format!(
        "fm-native-nas-offline-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
    ));
    let nas = fixture.join("nas-share");
    let media = nas.join("4K");
    fs::create_dir_all(&media).unwrap();
    fs::write(media.join("Interstellar-NAS.mkv"), b"data").unwrap();
    fs::write(media.join("Dune-NAS.mkv"), b"data").unwrap();
    let storage = fixture.join("store");

    let live = LiveIndex::start(vec![LiveRoot::network(
        nas.clone(),
        storage.clone(),
        Vec::new(),
        RefreshPolicy::NetworkEvery6Hours,
    )])
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let s = live.status().pop().unwrap();
        if s.ready && !s.scanning {
            break;
        }
        assert!(Instant::now() < deadline, "NAS index did not finish: {s:?}");
        thread::sleep(Duration::from_millis(25));
    }
    drop(live);

    // Delete source completely to simulate powered-off / disconnected NAS!
    fs::remove_dir_all(&nas).unwrap();

    // Opening & querying must succeed with ZERO SMB/source I/O!
    let (_config, source) = Source::open(&storage, 51, None).unwrap();
    let active = Cancel::default();
    let mut query = wire::Query::filename("interstellar".into(), 20, None);
    query.native_options = Some(ViewOptions {
        search: Some(SearchSnapshot::default()),
        ..ViewOptions::default()
    });
    let started = Instant::now();
    let (_rev, hits, matched) = source.query(&query, &active, &active).unwrap();
    assert!(started.elapsed() < Duration::from_millis(500));
    assert_eq!(matched, Some(1));
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].name, "Interstellar-NAS.mkv");
    assert_eq!(hits[0].file.path, media.join("Interstellar-NAS.mkv"));
    let _ = fs::remove_dir_all(&fixture);
}

#[cfg(all(test, windows))]
#[test]
fn directory_index_on_demand_search_refresh_verifies_hidden_and_system_attributes() {
    use fm_contracts::{SearchSnapshot, ViewOptions};
    use fm_index::native_filename_index::{LiveIndex, LiveRoot};
    use std::{
        fs,
        os::windows::ffi::OsStrExt,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetFileAttributesW(path: *const u16, attrs: u32) -> i32;
    }
    fn set_attrs(path: &Path, attrs: u32) {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let ok = unsafe { SetFileAttributesW(wide.as_ptr(), attrs) };
        assert_ne!(ok, 0, "SetFileAttributesW failed for {}", path.display());
    }

    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;

    let fixture = std::env::temp_dir().join(format!(
        "fm-native-hs-refresh-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
    ));
    let root = fixture.join("corpus");
    let hidden_dir = root.join("HiddenFolder");
    fs::create_dir_all(&hidden_dir).unwrap();
    set_attrs(&hidden_dir, FILE_ATTRIBUTE_HIDDEN);

    let f_normal = root.join("hsprobe-normal.txt");
    let f_hidden = root.join("hsprobe-hidden.txt");
    let f_system = root.join("hsprobe-system-only.txt");
    let f_hs = root.join("hsprobe-hidden-system.txt");
    let f_in_hidden_dir = hidden_dir.join("hsprobe-inside-hidden-dir.txt");

    for f in [&f_normal, &f_hidden, &f_system, &f_hs, &f_in_hidden_dir] {
        fs::write(f, b"probe").unwrap();
    }
    set_attrs(&f_hidden, FILE_ATTRIBUTE_HIDDEN);
    set_attrs(&f_system, FILE_ATTRIBUTE_SYSTEM);
    set_attrs(&f_hs, FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM);

    let storage = fixture.join("store");
    let live = LiveIndex::start(vec![LiveRoot::local(root.clone(), storage.clone(), Vec::new())]).unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let s = live.status().pop().unwrap();
        if s.ready && !s.scanning {
            break;
        }
        assert!(Instant::now() < deadline, "index did not finish: {s:?}");
        thread::sleep(Duration::from_millis(25));
    }
    drop(live);

    // Open static durable index (simulates zero BASIC_INFO_CHANGE index rewrite after attr toggle).
    let (_config, source) = Source::open(&storage, 51, None).unwrap();
    let active = Cancel::default();
    let run_query = |term: &str, show_hidden: bool| -> Vec<(String, Option<u32>)> {
        let mut q = wire::Query::filename(term.into(), 50, None);
        q.native_options = Some(ViewOptions {
            show_hidden,
            search: Some(SearchSnapshot::default()),
            ..ViewOptions::default()
        });
        let (_, hits, _) = source.query(&q, &active, &active).unwrap();
        let mut out: Vec<(String, Option<u32>)> = hits
            .into_iter()
            .map(|e| (e.name, e.details.attributes))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    };

    // 1. Initial on-demand query:
    //    - show_hidden=false filters leaf FILE_ATTRIBUTE_HIDDEN (0x2), including Hidden+System (0x6),
    //      but retains System-only (0x4) and non-hidden children inside a Hidden ancestor folder!
    let names_no_hidden: Vec<String> = run_query("hsprobe-", false).into_iter().map(|(n, _)| n).collect();
    assert_eq!(
        names_no_hidden,
        vec![
            "hsprobe-inside-hidden-dir.txt",
            "hsprobe-normal.txt",
            "hsprobe-system-only.txt",
        ]
    );
    let hidden_dir_no_hidden: Vec<String> = run_query("HiddenFolder", false).into_iter().map(|(n, _)| n).collect();
    assert!(hidden_dir_no_hidden.is_empty(), "Hidden directory itself is filtered when show_hidden=false");

    //    - show_hidden=true returns ALL 5 files plus HiddenFolder with exact attributes!
    let all_with_hidden = run_query("hsprobe-", true);
    assert_eq!(all_with_hidden.len(), 5);
    assert_eq!(run_query("HiddenFolder", true).len(), 1);

    // 2. Dynamically flip Hidden/System attributes on disk WITHOUT updating SQLite (verifies
    //    on-demand search refresh reads LIVE NTFS attributes via fm_platform_windows::inspect!):
    set_attrs(&f_normal, FILE_ATTRIBUTE_HIDDEN);
    set_attrs(&f_hidden, FILE_ATTRIBUTE_NORMAL);
    set_attrs(&f_system, FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM);

    let after_flip_no_hidden: Vec<String> = run_query("hsprobe-", false).into_iter().map(|(n, _)| n).collect();
    assert_eq!(
        after_flip_no_hidden,
        vec![
            "hsprobe-hidden.txt",            // now visible after -H!
            "hsprobe-inside-hidden-dir.txt",
        ],
        "on-demand refresh must reflect live +H/-H/+H+S flips without rewriting SQLite"
    );
    let after_flip_with_hidden = run_query("hsprobe-", true);
    assert_eq!(after_flip_with_hidden.len(), 5);
    let sys_entry = after_flip_with_hidden
        .iter()
        .find(|(n, _)| n == "hsprobe-system-only.txt")
        .unwrap();
    assert_eq!(
        sys_entry.1.unwrap_or(0) & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM),
        FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM
    );

    // Clean attributes before removal
    set_attrs(&hidden_dir, FILE_ATTRIBUTE_NORMAL);
    for f in [&f_normal, &f_hidden, &f_system, &f_hs] {
        set_attrs(f, FILE_ATTRIBUTE_NORMAL);
    }
    let _ = fs::remove_dir_all(&fixture);
}
