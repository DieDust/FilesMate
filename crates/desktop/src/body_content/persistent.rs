//! Refresh the local index independently of the user's current search term.
use super::{super::postings, *};
use crate::media_controls::file_change_time::{self, ChangeTime};
use fm_application::lertaro_query::{NativeDocumentStamp, native_document_stamp};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Condvar, Mutex},
    time::Instant,
};

const FRESH: Duration = Duration::from_millis(900);
const RETAIN: Duration = Duration::from_secs(90);
const MATERIALIZED_FRESH: i64 = 45;
const MATERIALIZED_RETRY: i64 = 10;
const REFRESH_BUDGET: Duration = Duration::from_secs(75);
const MAX_SOURCE_BYTES: u64 = 256 * 1024 * 1024;
const WORKERS: usize = 4;
const TEXT_BATCH: usize = 32;
const OFFICE_BATCH: usize = 8;
const PDF_BATCH: usize = 2;

#[derive(Clone, PartialEq, Eq)]
struct Scope {
    directory: Option<IndexDirectoryScope>,
    hidden: HashSet<FileId>,
    show_hidden: bool,
    source: u64,
}

impl Scope {
    fn new(query: &Query, source: u64) -> Self {
        Self { directory: query.scope.clone(), hidden: query.hidden.clone(), show_hidden: query.show_hidden, source }
    }
}

#[derive(Clone, Default)]
struct State {
    documents: Option<Arc<HashMap<FileId, Entry>>>,
    completed: Option<(Instant, Result<(), String>)>,
    covered: usize,
    total: usize,
    skipped: usize,
    partial: bool,
    written: usize,
    extraction_time: Duration,
    write_time: Duration,
    remaining: usize,
    revision: usize,
}

#[derive(Default)]
struct Refresh {
    state: Mutex<State>,
    changed: Condvar,
}

impl Refresh {
    fn revise(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        change(&mut state);
        state.revision += 1;
        self.changed.notify_all();
    }

    fn snapshot(&self) -> State {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn wait(&self, revision: usize) {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self.changed.wait_timeout_while(state, Duration::from_millis(90), |s| s.revision == revision);
    }
}

static JOBS: Mutex<Vec<(Scope, Arc<Refresh>)>> = Mutex::new(Vec::new());

struct ScopeProof {
    key: [u8; 32],
    revision: [u8; 32],
    authority: NativeDocumentStamp,
}

impl ScopeProof {
    fn current(query: &Query, cancel: &Cancel) -> Option<Self> {
        let authority = native_document_stamp(query.scope.as_ref(), cancel).ok()?;
        let mut hidden: Vec<_> = query.hidden.iter().map(|id| (id.volume, id.object)).collect();
        hidden.sort_unstable();
        let directory = query.scope.as_ref().map(|scope| (&scope.directory, &scope.source_key));
        let query_key = serde_json::to_vec(&(directory, query.show_hidden, hidden)).ok()?;
        let revision = serde_json::to_vec(&authority).ok()?;
        Some(Self { key: Sha256::digest(query_key).into(), revision: Sha256::digest(revision).into(), authority })
    }

    fn load(&self, db: &postings::Store, query: &Query) -> Option<(State, bool)> {
        let (saved, bytes) = db.materialized(&self.key, &self.revision).ok()??;
        let age = postings::now().checked_sub(saved)?;
        if age < 0 {
            return None;
        }
        let materialized: Materialized = serde_json::from_slice(&bytes).ok()?;
        drop(bytes);
        let total = materialized.entries.len();
        if total > EXTENSIONS.len().saturating_add(1) * DOCUMENT_CANDIDATE_LIMIT
            || materialized.covered.saturating_add(materialized.skipped) > total
            || materialized.remaining > total
        {
            return None;
        }
        let mut documents = HashMap::with_capacity(total);
        for entry in materialized.entries {
            if !self.authority.admits(&entry.file) || !eligible(&entry, query)
                || document_extension(&entry).is_none()
                || entry.details.verification != fm_contracts::EntryVerification::HandleVerified
            {
                return None;
            }
            documents.insert(entry.file.id, entry);
        }
        if documents.len() != total { return None; }
        let seconds = if materialized.skipped == 0 { MATERIALIZED_FRESH } else { MATERIALIZED_RETRY };
        let fresh = materialized.remaining == 0 && age <= seconds;
        Some((State {
            documents: Some(Arc::new(documents)), covered: materialized.covered, skipped: materialized.skipped,
            total, partial: materialized.partial, remaining: materialized.remaining, ..Default::default()
        }, fresh))
    }
}

#[derive(serde::Deserialize, serde::Serialize)]
struct Materialized<E = Vec<Entry>> {
    entries: E,
    covered: usize,
    skipped: usize,
    partial: bool,
    remaining: usize,
}

enum ScopeProbe {
    Pending,
    Observed(Option<ScopeProof>),
}

fn schedule(query: &Query, source: u64, probe: ScopeProbe) -> Arc<Refresh> {
    let key = Scope::new(query, source);
    let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    jobs.retain(|(_, job)| job.snapshot().completed.is_none_or(|(at, _)| at.elapsed() < RETAIN));
    let mut previous = None;
    if let Some(index) = jobs.iter().position(|(scope, _)| *scope == key) {
        let state = jobs[index].1.snapshot();
        if state.completed.as_ref().is_none_or(|(at, result)| result.is_ok() && at.elapsed() < FRESH) {
            return jobs[index].1.clone();
        }
        previous = state.documents;
        jobs.remove(index);
    }
    let job = Arc::new(Refresh::default());
    if let Some(documents) = previous {
        job.revise(|state| state.documents = Some(documents));
    }
    jobs.push((key, job.clone()));
    let worker = job.clone();
    let mut query = query.clone();
    query.term.clear();
    let spawn = std::thread::Builder::new().name("document-index".into()).spawn(move || {
        let started = Instant::now();
        let result = refresh(&query, source, &worker, probe);
        let state = worker.snapshot();
        crate::record(serde_json::json!({
            "event": "body_index_refresh_finished", "elapsed_ms": started.elapsed().as_millis(),
            "candidates": state.total, "indexed": state.covered, "extracted": state.written,
            "skipped": state.skipped, "partial": state.partial, "ok": result.is_ok(),
            "extraction_ms": state.extraction_time.as_millis(), "write_ms": state.write_time.as_millis(),
        }));
        let materialized = matches!(result, Ok(true));
        worker.revise(|state| state.completed = Some((Instant::now(), result.map(|_| ()))));
        if materialized {
            let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
            jobs.retain(|(_, cached)| !Arc::ptr_eq(cached, &worker));
        }
    });
    if let Err(error) = spawn {
        job.revise(|state| state.completed = Some((Instant::now(), Err(error.to_string()))));
    }
    job
}

pub(super) fn preload(query: &Query, source: u64) {
    schedule(query, source, ScopeProbe::Pending);
}

pub(super) fn clear_idle(all: bool) {
    let Ok(mut jobs) = JOBS.lock() else { return; };
    jobs.retain(|(_, job)| {
        let state = job.snapshot();
        match state.completed {
            None => true,
            Some((at, _)) => !all && at.elapsed() < RETAIN,
        }
    });
    if jobs.is_empty() {
        jobs.shrink_to_fit();
    }
}

fn directory() -> Result<(PathBuf, Vec<File>), String> {
    let root = fm_application::data_directory();
    let _parent = hold_directory(&root, false)?;
    let dir = root.join(INDEX_DIRECTORY);
    match std::fs::create_dir(&dir) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.to_string()),
    }
    let lease = hold_directory(&dir, false)?;
    for name in ["documents.sqlite3", "documents.sqlite3-wal", "documents.sqlite3-shm"] {
        match std::fs::symlink_metadata(dir.join(name)) {
            Ok(meta) if meta.is_file() && meta.file_attributes() & 0x400 == 0 => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            _ => return Err("正文索引路径不是普通文件".into()),
        }
    }
    Ok((dir, lease))
}

fn source_active(source: u64) -> bool {
    fm_application::lertaro_query::native_document_epoch() == Some(source)
}

fn check_source(source: u64) -> Result<(), String> {
    if source_active(source) { Ok(()) } else { Err("文件索引范围已更新，请重新搜索".into()) }
}

fn collect_initial(query: &Query, source: u64, cancel: &Cancel, deadline: Instant) -> Result<CandidateSet, String> {
    let filter = format!("ext:{}", EXTENSIONS.join(";"));
    let mut combined = candidates(query, &filter, deadline, cancel)?;
    // A first search may arrive before the filename owner finishes attaching.
    while combined.entries.is_empty() && combined.partial && !fm_application::lertaro_query::source_ready()
        && Instant::now() < deadline
    {
        check_source(source)?;
        std::thread::sleep(Duration::from_millis(180));
        combined = candidates(query, &filter, deadline, cancel)?;
    }
    check_source(source)?;
    let mut seen = HashSet::new();
    combined.entries.retain(|entry| seen.insert(entry.file.id));
    Ok(combined)
}

fn collect_remaining(query: &Query, source: u64, cancel: &Cancel, deadline: Instant,
    mut seen: HashSet<FileId>) -> Result<(Vec<Entry>, bool), String>
{
    let mut additional = Vec::new();
    let mut partial = false;
    for extension in EXTENSIONS {
        if Instant::now() >= deadline || cancel.is_cancelled() { partial = true; break; }
        check_source(source)?;
        match candidates(query, &format!("ext:{extension}"), deadline, cancel) {
            Ok(files) => {
                partial |= files.partial || files.at_limit;
                additional.extend(files.entries.into_iter().filter(|entry| seen.insert(entry.file.id)));
            }
            Err(_) => partial = true,
        }
    }
    check_source(source)?;
    Ok((additional, partial))
}

fn writer_lease(dir: &Path, source: u64, deadline: Instant) -> Result<File, String> {
    let path = dir.join("refresh.lock");
    loop {
        check_source(source)?;
        match OpenOptions::new().write(true).create(true).truncate(false).share_mode(0)
            .custom_flags(0x00200000).open(&path) {
            Ok(lease) => {
                if lease.metadata().map_err(|e| e.to_string())?.file_attributes() & 0x400 == 0 {
                    return Ok(lease);
                }
                return Err("正文索引锁指向非普通文件".into());
            }
            Err(error) if error.raw_os_error() == Some(32) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(120));
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

fn stamp(file: &File) -> Option<u64> {
    match file_change_time::read(file).ok()? {
        ChangeTime::Known(changed) => Some(changed),
        ChangeTime::Unsupported { .. } => None,
    }
}

fn extract(entry: &Entry, directory: &IndexedDirectory, show_hidden: bool, cancel: &Cancel) -> Option<postings::Extracted> {
    let (_, ext) = document_extension(entry)?;
    let mut file = directory.open(entry, show_hidden).ok()?;
    let changed = stamp(&file)?;
    // The extraction limit is per document, independent of query order.
    let mut pages = fm_preview::pdf_content::MAX_BODY_PAGES as usize;
    let text = match formats::read(&mut file, &entry.file, ext, cancel, &mut pages) {
        Ok(text) if !text.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n')) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => return None,
        _ => None,
    };
    if stamp(&file) != Some(changed) || cancel.is_cancelled() { return None; }
    Some(postings::Extracted { entry: entry.clone(), changed, text })
}

fn extract_group(group: &[&Entry], show_hidden: bool, cancel: &Cancel) -> Vec<postings::Extracted> {
    let mut directory: Option<IndexedDirectory> = None;
    group.iter().filter_map(|entry| {
        let parent = entry.file.path.parent()?;
        if directory.as_ref().is_none_or(|directory| directory.path != parent) {
            directory = IndexedDirectory::hold(parent).ok();
        }
        extract(entry, directory.as_ref()?, show_hidden, cancel)
    }).collect()
}

fn extraction_batch(entry: &Entry) -> (usize, usize) {
    match document_extension(entry).map(|(_, extension)| extension) {
        Some("pdf") => (PDF_BATCH, 1), // Keep a decoder available for interactive preview.
        Some("docx" | "xlsx" | "pptx") => (OFFICE_BATCH, WORKERS),
        _ => (TEXT_BATCH, WORKERS),
    }
}

fn extraction_order(entry: &Entry) -> usize {
    document_extension(entry).map(|(rank, _)| rank).unwrap_or(usize::MAX)
}

fn pending_entries<'a>(entries: &'a [Entry], db: &postings::Store,
    job: &Refresh) -> Result<Vec<&'a Entry>, String>
{
    let mut pending = Vec::new();
    let mut skipped = 0;
    let mut covered = 0;
    db.visit_versions(entries, postings::now(), |entry, version| {
        let Some((_, extension)) = document_extension(entry) else { return; };
        match version {
            Some(postings::CachedVersion::Indexed) => covered += 1,
            Some(postings::CachedVersion::Skipped) => skipped += 1,
            None if entry.size > formats::source_limit(extension) => skipped += 1,
            None => pending.push(entry),
        }
    }).map_err(index_error)?;
    job.revise(|state| {
        state.covered += covered;
        state.skipped += skipped;
        state.remaining += pending.len();
    });
    Ok(pending)
}

fn record_candidates(phase: &str, count: usize, partial: bool, started: Instant) {
    crate::record(serde_json::json!({
        "event": "body_index_candidate_batch", "phase": phase,
        "candidates": count, "elapsed_ms": started.elapsed().as_millis(), "partial": partial,
    }));
}

fn refresh(query: &Query, source: u64, job: &Refresh, probe: ScopeProbe) -> Result<bool, String> {
    let limit = Instant::now() + REFRESH_BUDGET;
    let cancel = Cancel::default();
    let proof = match probe {
        ScopeProbe::Pending => ScopeProof::current(query, &cancel),
        ScopeProbe::Observed(proof) => proof,
    };
    let (dir, _directory_lease) = directory()?;
    let mut db = postings::Store::open(&dir.join("documents.sqlite3")).map_err(index_error)?;
    if let Some((cached, true)) = proof.as_ref().and_then(|proof| proof.load(&db, query)) {
        check_source(source)?;
        job.revise(|state| {
            let revision = state.revision;
            *state = cached;
            state.revision = revision;
        });
        return Ok(true);
    }
    let scan_started = Instant::now();
    let scan_limit = limit.min(scan_started + Duration::from_secs(12));
    let CandidateSet { mut entries, partial, at_limit } = collect_initial(query, source, &cancel, scan_limit)?;
    entries.sort_by_key(extraction_order);
    let initial = Arc::new(entries.iter().map(|entry| (entry.file.id, entry.clone())).collect());
    job.revise(|state| {
        state.total = entries.len();
        state.documents = Some(initial);
        state.partial = partial || at_limit;
    });
    record_candidates("initial", entries.len(), partial || at_limit, scan_started);
    let (additional, _writer) = std::thread::scope(|scope| -> Result<(Vec<Entry>, File), String> {
        let expansion = if at_limit {
            let seen = entries.iter().map(|entry| entry.file.id).collect();
            let initial_count = entries.len();
            let cancel = &cancel;
            Some(std::thread::Builder::new().name("document-candidates".into()).spawn_scoped(scope, move || {
                let (additional, incomplete) = collect_remaining(query, source, cancel, scan_limit, seen)?;
                record_candidates("complete", initial_count + additional.len(), incomplete, scan_started);
                Ok::<_, String>((additional, incomplete))
            }).map_err(|error| error.to_string())?)
        } else {
            record_candidates("complete", entries.len(), partial, scan_started);
            None
        };
        let writer = writer_lease(&dir, source, limit)?;
        let mut pending = pending_entries(&entries, &db, job)?;
        let mut bytes = 0;
        let mut first_commit = true;
        let mut write_batch = |db: &mut postings::Store, pending: &mut &[&Entry], byte_limit: u64| -> Result<bool, String> {
            let Some(first) = pending.first() else { return Ok(false); };
            check_source(source)?;
            if Instant::now() >= limit || bytes >= byte_limit { return Ok(false); }
            let (width, readers) = extraction_batch(first);
            let available = byte_limit - bytes;
            let mut batch_bytes = 0;
            let count = pending.iter().take(width).take_while(|entry| {
                if extraction_batch(entry) != (width, readers) || entry.size > available - batch_bytes {
                    return false;
                }
                batch_bytes += entry.size;
                true
            }).count();
            if count == 0 { return Ok(false); }
            let (batch, rest) = pending.split_at(count);
            *pending = rest;
            let began = Instant::now();
            let read = |group: &[&Entry]| extract_group(group, query.show_hidden, &cancel);
            let results = if readers == 1 || batch.len() == 1 {
                read(batch)
            } else {
                let per_worker = batch.len().div_ceil(readers);
                std::thread::scope(|scope| {
                    let readers: Vec<_> = batch.chunks(per_worker).map(|chunk| {
                        let read = &read;
                        scope.spawn(move || read(chunk))
                    }).collect();
                    readers.into_iter().flat_map(|reader| reader.join().expect("document reader")).collect::<Vec<_>>()
                })
            };
            let extraction_time = began.elapsed();
            check_source(source)?;
            let writing = Instant::now();
            db.write(&results).map_err(index_error)?;
            let write_time = writing.elapsed();
            let extracted = results.iter().filter(|doc| doc.text.is_some()).count();
            if extracted > 0 && std::mem::take(&mut first_commit) {
                crate::record(serde_json::json!({
                    "event": "body_index_first_commit", "batch": batch.len(), "extracted": extracted,
                    "elapsed_ms": scan_started.elapsed().as_millis(),
                }));
            }
            bytes += batch_bytes;
            job.revise(|state| {
                state.covered += extracted;
                state.written += extracted;
                state.extraction_time += extraction_time;
                state.write_time += write_time;
                state.skipped += batch.len() - extracted;
                state.remaining -= batch.len();
            });
            std::thread::yield_now();
            Ok(true)
        };
        let (additional, incomplete) = if let Some(expansion) = expansion {
            // Keep committing verified batches during expansion, leaving room
            // for at least one full batch of the largest remaining file kind.
            let reserve = OFFICE_BATCH as u64 * formats::source_limit("docx");
            let overlap_limit = MAX_SOURCE_BYTES.saturating_sub(reserve);
            let mut next = pending.as_slice();
            while !expansion.is_finished() && Instant::now() < scan_limit
                && write_batch(&mut db, &mut next, overlap_limit).inspect_err(|_| cancel.cancel())? {}
            let consumed = pending.len() - next.len();
            pending.drain(..consumed);
            expansion.join().map_err(|_| "正文候选补扫已中断".to_owned())??
        } else {
            (Vec::new(), partial)
        };
        if at_limit {
            job.revise(|state| {
                if !additional.is_empty() && let Some(documents) = &mut state.documents {
                    Arc::make_mut(documents).extend(additional.iter().map(|entry| (entry.file.id, entry.clone())));
                }
                state.total += additional.len();
                state.partial = incomplete;
            });
            pending.extend(pending_entries(&additional, &db, job)?);
            pending.sort_by_key(|entry| extraction_order(entry));
        }
        let mut pending = pending.as_slice();
        while write_batch(&mut db, &mut pending, MAX_SOURCE_BYTES)? {}
        if !pending.is_empty() {
            job.revise(|state| state.partial = true);
        }
        Ok((additional, writer))
    })?;
    entries.extend(additional);
    if let Some(proof) = proof
        && let Some(after) = ScopeProof::current(query, &cancel)
        && proof.revision == after.revision
        && source_active(source)
    {
        let state = job.snapshot();
        let snapshot = Materialized {
            entries: &entries, covered: state.covered, skipped: state.skipped,
            partial: state.partial, remaining: state.remaining,
        };
        if let Ok(payload) = serde_json::to_vec(&snapshot) {
            // Derived scope cache errors never prevent publication of verified hits.
            return Ok(db.remember_scope(&proof.key, &proof.revision, &payload).unwrap_or(false));
        }
    }
    Ok(false)
}

fn index_error(error: rusqlite::Error) -> String {
    if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull) {
        return "正文索引存储空间不足，已保留可用结果".into();
    }
    fm_settings::localization::format("本地正文索引暂不可用（{error}）", &[("error", error.to_string())])
}

const WARM_PROBE_LIMIT: usize = 6;
const WARM_PROBE_BUDGET: Duration = Duration::from_millis(750);

fn indexed_hit(stored: &postings::Match<'_>, entry: &Entry, query: &Query) -> Option<Hit> {
    if entry.file.id != stored.id || entry.file.path.to_str() != Some(stored.path)
        || entry.size != stored.size || entry.modified_ms != stored.modified
    {
        return None;
    }
    let text = stored.text().ok()?;
    let excerpt = line_hit::summarize(&text, &query.term)?;
    let (file, _directories) = open_indexed(entry, query.show_hidden).ok()?;
    if stamp(&file) != Some(stored.changed) { return None; }
    Some(Hit {
        file: entry.file.clone(), entry: entry.clone(), snippet: excerpt.text,
        snippet_matches: excerpt.ranges, additional_lines: excerpt.additional,
        following_snippets: excerpt.following, epoch: query.ticket,
    })
}

fn warm_member_options(query: &Query, path: &Path) -> Option<ViewOptions> {
    let extension = path.extension()?.to_str()?;
    if !EXTENSIONS.iter().any(|candidate| candidate.eq_ignore_ascii_case(extension)) { return None; }
    let name = path.file_name()?.to_str()?;
    let parent = path.parent()?.to_str()?;
    if name.contains(['"', '\0', '*', '?']) || parent.contains(['"', '\0', '*', '?']) {
        return None;
    }
    // These predicates narrow the native probe. Only an exact returned
    // identity under the existing scope and exclusions admits the cache hit.
    let mut options = query_options(query, &format!("file:\"{name}\" parent:\"{parent}\""));
    options.query_case = true;
    Some(options)
}

struct WarmProbe {
    results: std::sync::mpsc::Receiver<Hit>,
    started: Instant,
    stop: Cancel,
}

impl Drop for WarmProbe {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl WarmProbe {
    fn start(query: &Query, authority: NativeDocumentStamp, cancel: &Cancel, source: u64) -> Option<Self> {
        let (output, results) = std::sync::mpsc::channel();
        let started = Instant::now();
        let stop = cancel.child();
        let worker = stop.clone();
        let query = query.clone();
        std::thread::Builder::new().name("document-warm-probe".into()).spawn(move || {
            let run = || -> Result<(), String> {
                let (dir, _lease) = directory()?;
                let db = postings::Store::open(&dir.join("documents.sqlite3")).map_err(index_error)?;
                let mut probes = 0;
                db.visit(&query.term, |stored| {
                    if probes >= WARM_PROBE_LIMIT || worker.is_cancelled()
                        || started.elapsed() >= WARM_PROBE_BUDGET || !source_active(source)
                    {
                        return false;
                    }
                    let file = LocatedFile { id: stored.id, path: PathBuf::from(stored.path) };
                    if query.hidden.contains(&file.id) || !authority.admits(&file) { return true; }
                    let Some(options) = warm_member_options(&query, &file.path) else { return true; };
                    probes += 1;
                    let Some(Ok((entries, _))) =
                        fm_application::lertaro_query::native_document_candidates(&options, &worker)
                    else { return false; };
                    let Some(entry) = entries.iter().find(|entry| entry.file == file && eligible(entry, &query))
                    else { return true; };
                    let Some(hit) = indexed_hit(&stored, entry, &query) else { return true; };
                    !worker.is_cancelled() && started.elapsed() < WARM_PROBE_BUDGET
                        && source_active(source) && output.send(hit).is_ok()
                }).map_err(index_error)
            };
            let _ = run(); // Normal discovery owns error reporting.
        }).ok()?;
        Some(Self { results, started, stop })
    }
}

fn hits(
    db: &postings::Store, query: &Query, cancel: &Cancel, source: u64, documents: &HashMap<FileId, Entry>,
    sent: &mut HashSet<FileId>, first: &mut Option<u128>, started: Instant,
    publish: &mut impl FnMut(Vec<Hit>),
) -> Result<(), String> {
    let mut batch = Vec::new();
    db.visit(&query.term, |stored| {
        if sent.len() >= RESULTS || cancel.is_cancelled() || !source_active(source) { return false; }
        if sent.contains(&stored.id) { return true; }
        let Some(entry) = documents.get(&stored.id) else { return true; };
        let Some(hit) = indexed_hit(&stored, entry, query) else { return true; };
        if cancel.is_cancelled() || !source_active(source) { return false; }
        sent.insert(stored.id);
        if first.is_none() {
            *first = Some(started.elapsed().as_millis());
            publish(vec![hit]);
        } else {
            batch.push(hit);
        }
        true
    }).map_err(index_error)?;
    if !batch.is_empty() && !cancel.is_cancelled() && source_active(source) { publish(batch); }
    Ok(())
}

pub(super) fn search(query: Query, cancel: &Cancel, source: u64,
    mut publish: impl FnMut(Vec<Hit>), mut progress: impl FnMut(String)) -> Result<String, String>
{
    let started = Instant::now();
    let (dir, _directory_lease) = directory()?;
    let db = postings::Store::open(&dir.join("documents.sqlite3")).map_err(index_error)?;
    let mut first = None;
    let mut sent = HashSet::new();
    let mut displayed_warm_scope = false;
    let proof_started = Instant::now();
    let proof = ScopeProof::current(&query, cancel);
    let proof_ms = proof_started.elapsed().as_millis();
    let cached = proof.as_ref().and_then(|proof| proof.load(&db, &query));
    crate::record(serde_json::json!({
        "event": "body_search_scope_probe", "ticket": query.ticket, "source_ready": proof.is_some(),
        "materialized": cached.is_some(), "probe_ms": proof_ms, "elapsed_ms": proof_started.elapsed().as_millis(),
    }));
    if let Some((cached, fresh)) = cached {
        check_source(source)?;
        hits(&db, &query, cancel, source, cached.documents.as_deref().expect("materialized entries"),
            &mut sent, &mut first, started, &mut publish)?;
        if cancel.is_cancelled() { return Err("正文搜索已取消".into()); }
        check_source(source)?;
        if fresh {
            return Ok(finish(&query, &cached, sent.len(), first, started, true));
        }
        displayed_warm_scope = true;
        progress(String::new());
    }
    let mut warm = if sent.is_empty() {
        proof.as_ref().and_then(|proof| WarmProbe::start(&query, proof.authority.clone(), cancel, source))
    } else { None };
    let job = schedule(&query, source, ScopeProbe::Observed(proof));
    let mut observed = None;
    let mut status = None;
    loop {
        if cancel.is_cancelled() { return Err("正文搜索已取消".into()); }
        check_source(source)?;
        if let Some(probe) = &warm {
            let remaining = RESULTS.saturating_sub(sent.len());
            let batch: Vec<_> = probe.results.try_iter()
                .filter(|hit| sent.insert(hit.file.id)).take(remaining).collect();
            if !batch.is_empty() {
                if first.is_none() {
                    first = Some(started.elapsed().as_millis());
                    crate::record(serde_json::json!({
                        "event": "body_search_warm_members", "ticket": query.ticket,
                        "elapsed_ms": started.elapsed().as_millis(), "hits": batch.len(),
                    }));
                }
                if cancel.is_cancelled() { return Err("正文搜索已取消".into()); }
                check_source(source)?;
                publish(batch);
            }
            if remaining == 0 || probe.started.elapsed() >= WARM_PROBE_BUDGET {
                warm = None;
            }
        }
        let state = job.snapshot();
        let disk = db.data_version().map_err(index_error)?;
        let version = (state.revision, disk);
        if observed != Some(version) {
            if let Some(documents) = state.documents.as_deref() {
                hits(&db, &query, cancel, source, documents, &mut sent, &mut first, started, &mut publish)?;
            }
            observed = Some(version);
        }
        if let Some((_, result)) = state.completed.as_ref() {
            if let Err(error) = result {
                if displayed_warm_scope || state.documents.is_some() || !sent.is_empty() {
                    return Ok("正文索引暂未同步，已显示可验证的结果".into());
                }
                return Err(error.clone());
            }
            return Ok(finish(&query, &state, sent.len(), first, started, displayed_warm_scope));
        }
        let message = if state.remaining > 0 {
            fm_settings::localization::format("正在同步正文索引 · {}/{}", &[("0", (state.covered + state.skipped).to_string()), ("1", (state.total).to_string())])
        } else if displayed_warm_scope || !sent.is_empty() {
            String::new()
        } else {
            "正在查询正文…".into()
        };
        if status.as_ref() != Some(&message) {
            progress(message.clone());
            status = Some(message);
        }
        if started.elapsed() >= REFRESH_BUDGET {
            return Ok("正文索引仍在后台更新，已显示可用结果".into());
        }
        job.wait(state.revision);
    }
}

fn finish(query: &Query, state: &State, hits: usize, first: Option<u128>, started: Instant, warm: bool) -> String {
    crate::record(serde_json::json!({
        "event": "body_search_finished", "backend": "persistent_pairs", "ticket": query.ticket,
        "elapsed_ms": started.elapsed().as_millis(), "first_result_ms": first, "hits": hits,
        "scanned": state.total, "indexed": state.covered, "extracted": state.written, "skipped": state.skipped,
        "partial": state.partial, "materialized_scope": warm,
    }));
    if state.partial || state.skipped != 0 {
        fm_settings::localization::format("已索引 {} 份文档 · 部分文档未收录", &[("0", (state.covered).to_string())])
    } else {
        String::new()
    }
}

#[cfg(test)]
mod warm_probe_tests {
    use super::*;
    use fm_query::syntax::{Expr, Field, Flags, Term, parse_with};

    fn query() -> Query {
        Query {
            term: "日本 OR private".into(),
            ticket: 7,
            scope: Some(IndexDirectoryScope {
                directory: LocatedFile { id: FileId { volume: 2, object: 3 }, path: r"C:\owned".into() },
                authority_epoch: 5,
                source_key: "fixture".into(),
                source_revision: 13,
            }),
            hidden: HashSet::new(),
            show_hidden: false,
        }
    }

    #[test]
    fn warm_query_preserves_scope_and_uses_the_literal_name_and_direct_parent() {
        let query = query();
        let path = Path::new(r"C:\owned\Notes for Japan\!日本 OR summary (2).PDF");
        let options = warm_member_options(&query, path).unwrap();
        assert_eq!(options.index_directory, query.scope);
        assert!(!options.show_hidden && !options.document_candidates);
        let flags = Flags { match_case: options.query_case, ..Default::default() };
        let ast = parse_with(options.query.as_deref().unwrap(), flags).unwrap();
        let Expr::And(file, parent) = ast else { panic!("missing parent term"); };
        assert_eq!(*parent, Expr::Term(Term::Scope {
            value: r"C:\owned\Notes for Japan".into(),
            recursive: false,
        }));
        let Expr::And(kind, name) = *file else { panic!("missing file-only term"); };
        assert_eq!(*kind, Expr::Term(Term::Kind(false)));
        assert!(matches!(*name, Expr::Term(Term::Text {
            field: Field::Name, value, wildcard: false, case_sensitive: true, ..
        }) if value == "!日本 OR summary (2).PDF"));
    }

    #[test]
    fn warm_query_rejects_unsupported_formats_and_unrepresentable_paths() {
        for path in [
            r"C:\owned\not-a-document.exe",
            r"C:\owned\wild*.txt",
            "C:\\owned\\\".txt",
            r"\\?\C:\owned\name.txt",
        ] {
            assert!(warm_member_options(&query(), Path::new(path)).is_none());
        }
    }
}
