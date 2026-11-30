//! Explicit ordinary-authority native acceptance, never part of a normal run.
//! Retains its fresh fixture/result for inspection; never repairs a journal,
//! elevates, substitutes a reader, filters native pages, or removes fixtures.
use super::*;
use crate::capacity_runtime::compact::Limits as DiskLimits;
use crate::compact_usn_reader::Observation;
use fm_platform_windows::ntfs::Batch;
use fm_query::{conditions::SearchQuery, ordering::SearchSort};
use std::{ffi::{OsStr, OsString}, fs::{File, OpenOptions}, io::Write,
    os::windows::fs::OpenOptionsExt, time::{SystemTime, UNIX_EPOCH}};

const OPT_IN: &str = "FM_COMPACT_NATIVE_USN_TEST";
const MAX_SECONDS: u64 = 30;
const MAX_CHASES: usize = 3;
const MAX_PAGES: usize = 16;
// Initial publication has two intervals, followed by at most three chases.
const MAX_TRACE_PAGES: usize = MAX_PAGES * (2 + MAX_CHASES);
const OLD: &[u8] = b"owned baseline";
const NEW: &[u8] = b"owned native USN refreshed metadata, a different file size";

fn at<T, E: std::fmt::Display>(stage: &str, value: Result<T, E>) -> Result<T, String> {
    value.map_err(|e| format!("{stage}: {e}"))
}
fn require(condition: bool, message: &str) -> Result<(), String> {
    if condition { Ok(()) } else { Err(message.into()) }
}
fn in_time(deadline: Instant) -> Result<(), String> {
    require(Instant::now() < deadline, "native acceptance: 30-second deadline exhausted; not established")
}

// No raw records, filenames from the volume, or Batch Debug values are retained.
// This wrapper forwards every complete result, including unrelated records,
// through the exact NativeReader created by the public production constructor.
struct PageReceipt { start: i64, next: i64, own_usn: Option<i64> }
struct TraceNative {
    native: NativeReader,
    pages: Vec<PageReceipt>,
    observations: usize,
    last_observation: Option<(u64, i64)>,
    own_file: u64,
    own_parent: u64,
    own_name: OsString,
    deadline: Instant,
}
impl JournalReader for TraceNative {
    fn observe(&mut self) -> Result<Observation, String> {
        in_time(self.deadline)?;
        require(self.observations < 64, "native observation budget exhausted")?;
        self.observations += 1;
        let observed = at("NativeReader::observe", self.native.observe())?;
        in_time(self.deadline)?;
        self.last_observation = Some((observed.journal.id, observed.journal.next));
        Ok(observed)
    }
    fn changes(&mut self, start: i64, journal: u64) -> Result<Batch, String> {
        in_time(self.deadline)?;
        require(self.pages.len() < MAX_TRACE_PAGES, "native trace page budget exhausted")?;
        let batch = at("NativeReader::changes", self.native.changes(start, journal))?;
        in_time(self.deadline)?;
        let next = at("native actual page endpoint", i64::try_from(batch.next))?;
        let own_usn = batch.records.iter().filter(|r| {
            r.file == self.own_file && r.parent == self.own_parent && r.name == self.own_name
                && r.reason & (0x1 | 0x2 | 0x4 | 0x8000) != 0
        }).map(|r| r.usn).max();
        self.pages.push(PageReceipt { start, next, own_usn });
        // The production read_interval validates and budgets ALL native records.
        Ok(batch)
    }
}

fn trace(p: Publisher<NativeReader>, file: &Entry, deadline: Instant) -> Publisher<TraceNative> {
    let Publisher { store, id, scope, root, exclusions, cache, policy, budgets,
        read_budgets, reader, durable, state, stage, writer, closed, before_commit } = p;
    let reader = TraceNative { native: reader, pages: Vec::new(), observations: 0,
        last_observation: None, own_file: file.file.id.object, own_parent: root.file.id.object,
        own_name: file.file.path.file_name().unwrap().to_owned(), deadline };
    // Preserve every constructor-created binding/capability. No fake reader or
    // Private/InspectStore authority is promoted into volume authority here.
    Publisher { store, id, scope, root, exclusions, cache, policy, budgets,
        read_budgets, reader, durable, state, stage, writer, closed, before_commit }
}

fn actual_endpoint(p: &Publisher<TraceNative>, mark: usize, from: i64, to: i64) -> Result<(), String> {
    let mut next = from;
    for page in &p.reader.pages[mark..] {
        require(page.start == next && page.next > page.start,
            "accepted native pages are not a contiguous advancing interval")?;
        next = page.next;
    }
    // No pages means unchanged, not advancement to the latest QUERY result.
    require(to == next, "published cursor is not this round's last actual native page.next")
}

fn published(p: &mut Publisher<TraceNative>, seed: &JournalSeed) -> Result<PublishedToken, String> {
    let token = p.token().ok_or("published token missing")?;
    let state = at("durable sealed state", p.store.durable_state(1))?;
    // durable_state validates generations.sealed_revision against roots.revision.
    require(state.state == State::Complete && state.issues == 0 && state.active.is_none()
        && state.published.as_ref() == Some(&token), "durable publication/seal mismatch")?;
    require(at("durable root token", p.store.token(token.token.root))? == token.token,
        "durable root cursor/revision differs from published token")?;
    let journal = at("persisted native binding", p.store.published_journal_token(1))?
        .ok_or("persisted native binding missing")?;
    require(p.journal_token().as_ref() == Some(&journal) && journal.published == token,
        "connection and durable journal publication differ")?;
    require(journal.namespace.anchor == p.root.file.path.as_os_str().encode_wide().collect::<Vec<_>>()
        && journal.namespace.file_id == object_id(p.root.file.id.object)
        && journal.namespace.volume == p.root.file.id.volume
        && journal.volume == seed.volume && journal.volume.serial == p.root.file.id.volume
        && journal.scan_start_usn == seed.next_usn && journal.source_policy == p.policy
        && journal.source_policy == seed.source_policy && token.token.journal == seed.journal_id,
        "root identity/native journal/source-policy provenance mismatch")?;
    at("guarded database integrity", p.store.check())?;
    Ok(token)
}

fn one_entry(p: &mut Publisher<TraceNative>, token: &PublishedToken, request: &QueryRequest) -> Result<Entry, String> {
    let page = at("complete Entry query", p.query(token, request, Limits { rows: 4, logical_bytes: 65536 }))?;
    require(page.total == 1 && page.entries.len() == 1 && page.ids.len() == 1,
        "owned single-file query is not exactly one complete result")?;
    Ok(page.entries.into_iter().next().unwrap())
}

fn run(base: &Path) -> Result<serde_json::Value, String> {
    let source = base.join("source");
    let cache_parent = base.join("cache-parent");
    let legacy_cache = base.join("exclusions-cache");
    for path in [&source, &cache_parent, &legacy_cache] {
        at("create fresh owned child directory", std::fs::create_dir(path))?;
    }
    let path = source.join("owned-singlelink.txt");
    {
        let mut file = at("create fresh baseline file", OpenOptions::new().write(true).create_new(true)
            .share_mode(0).custom_flags(0x00200000).open(&path))?;
        at("write baseline", file.write_all(OLD))?;
        at("flush baseline", file.flush())?;
        at("sync baseline", file.sync_all())?;
    } // baseline handle CLOSED before C0, not just flushed
    let root = at("capture ordinary root Entry", ReadScope::ordinary().inspect(&source))?;
    let metadata_scope = at("pin owned metadata root", ReadScope::private(vec![source.clone()]))?;
    let old_entry = at("inspect baseline single-link nofollow file", metadata_scope.inspect(&path))?;
    require(old_entry.size == OLD.len() as u64 && old_entry.details.verification == EntryVerification::HandleVerified
        && !old_entry.is_dir && !old_entry.is_link, "baseline metadata/provenance differs")?;
    let legacy = at("open owned exclusion store", Store::open_with_scope(&legacy_cache, metadata_scope))?;
    let exclusions = legacy.exclusions.clone();
    drop(legacy);
    let store = at("create fresh guarded compact store", OwnedStore::create(&cache_parent, OsStr::new("compact"),
        DiskLimits { capacity: crate::capacity_runtime::compact::Capacity::Explicit(64 * 1024 * 1024), max_batch_bytes: 1024 * 1024 }))?;
    require(!store.path().starts_with(&source), "cache must be outside the indexed source")?;

    let started = Instant::now();
    let deadline = started + Duration::from_secs(MAX_SECONDS);
    // The ONLY volume handle is opened here, using explicit original Ordinary
    // authority. An open/observe failure is returned immediately, not retried.
    let native = at("Publisher::new / NativeReader::open", Publisher::new(store, 1, ReadScope::ordinary(),
        root.clone(), exclusions, Budgets { batch_rows: 4, batch_bytes: 65536,
            generation_rows: Some(4), generation_bytes: Some(65536) }))?;
    let mut p = trace(native, &old_entry, deadline);
    p.read_budgets = ReadBudgets { records: 4096, bytes: 1024 * 1024, pages: MAX_PAGES };
    let observed = p.reader.observe()?;
    at("initial real native continuity", reader::verify_observation(&reader::binding(&observed.volume),
        observed.journal.id, observed.journal.next, &observed))?;
    require(observed.volume.serial == root.file.id.volume, "ordinary root/native volume mismatch")?;

    let observations_before = p.reader.observations;
    at("C0 before production enumeration", p.begin(1, Start::ExplicitRebuild, Mode::Normal))?;
    let seed = p.stage.as_ref().ok_or("C0 stage missing")?.seed.clone();
    require(p.reader.observations == observations_before + 1 && p.reader.pages.is_empty()
        && p.reader.last_observation == Some((seed.journal_id, seed.next_usn)) && p.token().is_none(),
        "C0 was not captured before enumeration/publication")?;
    let scan_scope = p.scan_scope();
    require(!scan_scope.volume_allowed() && !scan_scope.inspect_only(), "scanner has native/storage authority")?;
    let (tx, rx) = mpsc::sync_channel(4);
    let scan_root = root.file.clone();
    let cache = p.cache.clone();
    let cancel = p.cancel().ok_or("scan cancel capability missing")?;
    let scan_cancel = cancel.clone();
    let exclusions = p.exclusions.clone();
    let worker = thread::spawn(move || scan(scan_root, 1, None, tx, cache, scan_cancel, exclusions, scan_scope));
    let mut end_seen = false;
    let mut rows = 0;
    let scan_result = (|| -> Result<(), String> {
        for _ in 0..8 {
            in_time(deadline)?;
            let event = at("production scan receive", rx.recv_timeout(deadline.saturating_duration_since(Instant::now())))?;
            if let Scan::Batch { entries, .. } = &event {
                rows += entries.len();
                require(rows <= 1 && entries.iter().all(|e| e == &old_entry), "normal scan differs from owned baseline")?;
                require(p.token().is_none(), "enumeration published before terminal journal handoff")?;
            }
            let end = matches!(&event, Scan::End { .. });
            let outcome = p.accept(event);
            if matches!(outcome, Outcome::Deferred | Outcome::Failed) {
                return Err(format!("initial real native handoff {outcome:?}: {:?}", p.state()));
            }
            if end {
                require(outcome == Outcome::Published && rows == 1, "normal scan did not publish its single owned file")?;
                end_seen = true;
                break;
            }
        }
        require(end_seen, "production scan event budget exhausted")
    })();
    if scan_result.is_err() { cancel.cancel(); }
    drop(rx); // unblock a sender on a failed bounded receive; never wait forever
    scan_result?;
    worker.join().map_err(|_| "production scan worker panicked".to_owned())?;
    in_time(deadline)?;
    let old_token = published(&mut p, &seed)?;
    actual_endpoint(&p, 0, seed.next_usn, old_token.token.next_usn)?;
    let request = QueryRequest { smart:None,calendar:None, query: SearchQuery::default(), scope: Scope::Subtree, directory: source,
        filter: String::new(), sort: SearchSort::default(), grouping: EntryGrouping::FoldersFirst,
        show_hidden: true, hidden: vec![], include_executables: true, offset: 0, limit: 4 };
    require(one_entry(&mut p, &old_token, &request)? == old_entry,
        "independent baseline query is not the old complete Entry")?;

    let change_mark = p.reader.pages.len();
    {
        // Open existing, nofollow, exclusive; verify identity BEFORE truncation.
        let mut file = at("open own existing single-link file", OpenOptions::new().write(true)
            .share_mode(0).custom_flags(0x00200000).open(&path))?;
        require(at("verify own write handle", fm_platform_windows::identity(&file))? == old_entry.file.id,
            "owned file write handle identity changed")?;
        at("truncate own file", file.set_len(0))?;
        at("modify own file", file.write_all(NEW))?;
        at("flush own modification", file.flush())?;
        at("sync own modification", file.sync_all())?;
    } // CLOSE emits the final native change before chasing.
    let fresh = at("fresh nofollow single-link inspection", p.scope.inspect(&path))?;
    require(fresh.file == old_entry.file && fresh.size == NEW.len() as u64 && fresh != old_entry
        && fresh.details.verification == EntryVerification::HandleVerified, "fresh own file identity/metadata/provenance differs")?;

    let mut updated = None;
    let mut rounds = 0;
    for round in 0..MAX_CHASES {
        in_time(deadline)?;
        rounds = round + 1;
        let before = p.token().ok_or("pre-chase publication missing")?;
        let mark = p.reader.pages.len();
        let outcome = p.chase(&Cancel::default());
        if matches!(outcome, Outcome::Deferred | Outcome::Failed) {
            return Err(format!("real native chase {outcome:?}: {:?}", p.state()));
        }
        let after = published(&mut p, &seed)?;
        actual_endpoint(&p, mark, before.token.next_usn, after.token.next_usn)?;
        let got = one_entry(&mut p, &after, &request)?;
        if got == fresh {
            let own_event = p.reader.pages[change_mark..].iter().any(|page| page.own_usn
                .is_some_and(|usn| usn >= old_token.token.next_usn && usn < after.token.next_usn));
            require(own_event, "fresh metadata lacks an accepted real USN event for the owned file")?;
            require(after.token.next_usn > old_token.token.next_usn && after.token.revision > old_token.token.revision
                && after.generation == old_token.generation && after.token.root == old_token.token.root
                && after.token.epoch == old_token.token.epoch && after.token.store_identity == old_token.token.store_identity,
                "metadata refresh did not advance the same durable generation cursor/revision/seal")?;
            updated = Some(after);
            break;
        }
        require(got == old_entry, "query exposed unexpected or mixed metadata")?;
        if round + 1 < MAX_CHASES { thread::sleep(Duration::from_millis(50)); }
    }
    let new_token = updated.ok_or("real native target update not observed within three bounded chases; not established")?;
    require(p.query(&old_token, &request, Limits::default()).err().as_deref() == Some("Stale publication token"),
        "old publication token was not rejected after native update")?;
    require(one_entry(&mut p, &new_token, &request)? == at("final fresh nofollow inspection", p.scope.inspect(&path))?,
        "updated complete Entry does not match final nofollow inspection")?;
    // Reopen only this already-owned guarded DATABASE, not the native reader.
    at("owned guarded DB checkpoint/reopen", p.store.reopen())?;
    require(published(&mut p, &seed)? == new_token && one_entry(&mut p, &new_token, &request)? == fresh,
        "native metadata/cursor/provenance did not persist across clean DB reopen")?;
    in_time(deadline)?;
    Ok(serde_json::json!({"status":"passed", "evidence":"REAL_NATIVE_ORDINARY_ISOLATED",
        "native_reader_handles":1, "production_normal_scan":true, "c0_before_enumeration":true,
        "c0":seed.next_usn, "baseline_endpoint":old_token.token.next_usn, "final_endpoint":new_token.token.next_usn,
        "actual_page_endpoint_verified":true, "baseline_revision":old_token.token.revision,
        "final_revision":new_token.token.revision, "root_object":root.file.id.object, "root_volume":root.file.id.volume,
        "complete_entry_match":true, "handle_verified":true, "stale_token_rejected":true, "guarded_db_reopen":true,
        "native_pages":p.reader.pages.len(), "native_observations":p.reader.observations, "chase_rounds":rounds,
        "elapsed_ms":started.elapsed().as_millis(), "interval_records":4096, "interval_bytes":1048576,
        "interval_pages":MAX_PAGES, "product_concurrency_or_performance_claim":false}))
}

fn record(file: &mut File, value: serde_json::Value) {
    writeln!(file, "{value}").expect("write owned native acceptance result");
    file.sync_all().expect("sync owned native acceptance result");
}

#[test]
#[ignore = "REAL native volume read: set FM_COMPACT_NATIVE_USN_TEST=1 and FM_PRIVATE_READ_TEST_ROOT to an owned isolated directory; no elevation or journal changes"]
fn native_usn_ordinary_owned_handoff_smoke() {
    assert_eq!(std::env::var(OPT_IN).as_deref(), Ok("1"),
        "explicit real-native opt-in missing; not an injected/private-only test");
    let parent = PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture parent required"));
    // Parent validation rejects aliases/reparse components before any creation.
    let parent_scope = ReadScope::private(vec![parent.clone()]).expect("nofollow owned fixture parent required");
    let _parent_lease = parent_scope.authorize(&parent).expect("pin owned fixture parent");
    let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let base = parent.join(format!("r8-real-native-usn-{}-{unique}", std::process::id()));
    std::fs::create_dir(&base).expect("reserve fresh owned fixture, never reuse an existing path");
    let result_path = base.join("native-result.jsonl");
    let mut output = OpenOptions::new().write(true).create_new(true).share_mode(0)
        .custom_flags(0x00200000).open(&result_path).expect("create fresh native result artifact");
    eprintln!("R8_REAL_NATIVE_RESULT={}", result_path.display());
    record(&mut output, serde_json::json!({"status":"started", "evidence":"REAL_NATIVE_ORDINARY_ISOLATED",
        "no_elevation":true, "no_journal_mutations":true, "no_native_fallback":true,
        "deadline_seconds":MAX_SECONDS, "max_explicit_chases":MAX_CHASES}));
    match run(&base) {
        Ok(summary) => { record(&mut output, summary); println!("R8_REAL_NATIVE_USN_ACCEPTANCE passed"); }
        Err(detail) => {
            record(&mut output, serde_json::json!({"status":"failed_not_established",
                "evidence":"REAL_NATIVE_ORDINARY_ISOLATED", "detail":detail, "retry_or_fallback":false}));
            panic!("R8_REAL_NATIVE_USN_ACCEPTANCE failed/not established: {detail}");
        }
    }
}
