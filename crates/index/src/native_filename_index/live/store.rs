//! SQLite read snapshots stay in place. A scan changes names and its revision
//! in the same transaction, so a warm query never crosses a half-written tree.
use super::directory_listing::{Buffers, Listing};
use super::*;
use crate::ntfs_backend::Cursor;
use rusqlite::{Statement, config::DbConfig, hooks::Wal};
use std::{borrow::Cow, cell::Cell, collections::{BTreeSet, VecDeque}};

#[path = "layout_baseline.rs"]
pub(super) mod layout_baseline;
#[path = "layout_recovery.rs"]
mod layout_recovery;

use fm_platform_windows::ntfs::LayoutReader;

const ROOT_ID: u64 = 1;
const WALK_CACHE_BYTES: usize = 1024 * 1024;
const JOURNAL_WALK_CACHE_BYTES: usize = 4 * 1024 * 1024;

thread_local! {
    // A live writer does one SQLite transaction at a time on its own thread.
    static WAL_PAGES: Cell<usize> = const { Cell::new(0) };
}

fn note_commit(_: &Wal, pages: i32) -> rusqlite::Result<()> {
    WAL_PAGES.set(pages.max(0) as usize);
    Ok(())
}

pub(super) fn take_wal_pages() -> usize {
    WAL_PAGES.replace(0)
}

pub(super) fn has_wal(scope: &Scope) -> bool {
    fs::metadata(scope.root.storage.join("filenames.sqlite-wal")).is_ok_and(|file| file.len() > 32)
}

pub(super) fn checkpoint_wal(scope: &Scope, shared: &Shared) -> Result<bool> {
    shared.checkpoint()?;
    if !has_wal(scope) {
        return Ok(true);
    }
    require_physical_storage(&scope.root.storage)?;
    let db = open_file(&scope.root.storage.join(DATABASE), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    if store_format(&db)? != (APPLICATION_ID, LIVE_FORMAT_VERSION) {
        return Ok(true);
    }
    // First pass copies frames without blocking active readers.
    let (busy, log, copied): (i32, i32, i32) =
        db.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
    if busy != 0 || copied < log {
        return Ok(false);
    }
    // Reclaim a bounded slice of freelist pages BEFORE TRUNCATE so incremental_vacuum
    // never re-dirties the WAL right after TRUNCATE (which caused 15s retry loops).
    let freelist: i64 = db
        .pragma_query_value(None, "freelist_count", |row| row.get(0))
        .unwrap_or(0);
    if freelist > 256 {
        let _ = db.execute_batch("PRAGMA incremental_vacuum(256);");
    }
    // Truncate the WAL file back to 0 bytes so idle stores do not retain
    // dead WAL frames on disk. Because busy_timeout is 0 on this connection,
    // TRUNCATE never waits on readers.
    let (trunc_busy, trunc_log, trunc_copied): (i32, i32, i32) =
        db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
    let truncated = trunc_busy == 0 && trunc_copied >= trunc_log && !has_wal(scope);
    if truncated {
        super::super::note_storage_usage_changed();
    }
    Ok(truncated)
}

fn at_path(
    operation: &str,
    path: &Path,
    error: impl std::fmt::Display,
) -> Box<dyn Error + Send + Sync> {
    format!("{operation} {}: {error}", path.display()).into()
}

pub(super) fn reusable(scope: &Scope) -> Result<Option<State>> {
    Ok(reusable_with_frn_index(scope)?.map(|(state, _)| state))
}

pub(super) fn reusable_with_frn_index(scope: &Scope) -> Result<Option<(State, bool)>> {
    let directory = if scope.is_network() {
        deterministic_network_root_id(&scope.root.root)
    } else {
        scope.inspect_root()?
    };
    let Some(db) = open_current_reader(&scope.root.storage)? else {
        return Ok(None);
    };
    let Some(saved) = persisted(&db)?.filter(|saved| compatible(saved, scope, directory)) else {
        return Ok(None);
    };
    let has_frn_index = if !scope.is_network()
        && scope.is_whole_drive()
        && saved_cursor(&saved).is_some()
    {
        let has_table: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='dir_frn_blocks')",
                [],
                |row| row.get(0),
            )
            .unwrap_or(false);
        has_table
            && db
                .query_row("SELECT EXISTS(SELECT 1 FROM dir_frn_blocks)", [], |row| {
                    row.get::<_, bool>(0)
                })
                .unwrap_or(false)
    } else {
        false
    };
    Ok(Some((saved, has_frn_index)))
}

fn open_current_reader(storage: &Path) -> Result<Option<Connection>> {
    let file = storage.join(DATABASE);
    if !file.try_exists()? {
        return Ok(None);
    }
    require_physical_storage(storage)?;
    let db = open_file(&file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if store_format(&db)? != (APPLICATION_ID, LIVE_FORMAT_VERSION) {
        return Ok(None);
    }
    configure(&db)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    Ok(Some(db))
}

pub(super) fn can_capture(scope: &Scope) -> bool {
    let storage = &scope.root.storage;
    let file = storage.join(DATABASE);
    if matches!(file.try_exists(), Ok(false)) { return true; }
    (|| -> Result<bool> {
        require_physical_storage(storage)?;
        let db = open_file(&file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        if store_format(&db)? != (APPLICATION_ID, LIVE_FORMAT_VERSION) { return Ok(false); }
        Ok(db.query_row("SELECT NOT EXISTS(SELECT 1 FROM snapshot)", [], |row| row.get(0))?)
    })().unwrap_or(false)
}

pub(super) fn update(scope: &Scope, job: Job, index: usize, shared: Arc<Shared>) -> Result<u64> {
    update_with_checkpoint(scope, job, index, shared, None)
}

pub(super) fn posting_backlog(scope: &Scope) -> Result<usize> {
    require_physical_storage(&scope.root.storage)?;
    let snapshot = Snapshot::open(&scope.root.storage)?;
    packed::delta_count(&snapshot.0)
}

pub(super) fn merge_postings(scope: &Scope, shared: &Shared) -> Result<usize> {
    shared.checkpoint()?;
    let directory = scope.inspect_root()?;
    let (mut db, fresh) = writer_connection(scope, directory, shared)?;
    if fresh {
        return Ok(0);
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let saved = state(&tx)?;
    if !compatible(&saved, scope, directory) {
        return Err("Filename index source changed before posting maintenance".into());
    }
    let remaining = packed::compact(&tx, || shared.checkpoint())?;
    shared.checkpoint()?;
    tx.commit()?;
    let _ = db.execute_batch("PRAGMA incremental_vacuum;");
    Ok(remaining)
}

#[cfg(test)]
pub(super) fn load_journal_checkpoint(scope: &Scope) -> Result<Option<Cursor>> {
    read_journal_checkpoint(scope, &mut None)
}

pub(super) fn read_journal_checkpoint(
    scope: &Scope,
    replay_reader: &mut Option<Snapshot>,
) -> Result<Option<Cursor>> {
    let directory = scope.inspect_root()?;
    let Some(db) = open_current_reader(&scope.root.storage)? else {
        return Ok(None);
    };
    let cursor = persisted(&db)?
        .filter(|state| compatible(state, scope, directory))
        .and_then(|state| saved_cursor(&state));
    // Keep a read connection so slices can reuse the WAL index after checking
    // the durable cursor. Obsolete caches never seed the new scan.
    if cursor.is_some() && replay_reader.is_none() {
        *replay_reader = Some(Snapshot(db, PostingLayout::Packed));
    }
    Ok(cursor)
}

pub(super) fn save_journal_checkpoint(scope: &Scope, prior: &Cursor, next: &Cursor) -> Result<()> {
    if next.volume != prior.volume || next.journal_id != prior.journal_id
        || next.next_usn <= prior.next_usn
    {
        return Ok(());
    }
    let directory = scope.inspect_root()?;
    require_physical_storage(&scope.root.storage)?;
    let mut db = open_file(&scope.root.storage.join(DATABASE), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    db.busy_timeout(Duration::from_millis(25))?;
    if store_format(&db)? != (APPLICATION_ID, LIVE_FORMAT_VERSION) {
        return Ok(());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut saved = state(&tx)?;
    if !compatible(&saved, scope, directory) || saved_cursor(&saved).as_ref() != Some(prior) {
        return Ok(());
    }
    saved.checkpoint = Some(Checkpoint { journal_id: next.journal_id, next_usn: next.next_usn });
    write_state(&tx, &saved)?;
    if scope.inspect_root()? == directory {
        tx.commit()?;
    }
    Ok(())
}

pub(super) fn update_with_checkpoint(
    scope: &Scope,
    job: Job,
    index: usize,
    shared: Arc<Shared>,
    checkpoint: Option<Cursor>,
) -> Result<u64> {
    Ok(publish(scope, job, index, shared, checkpoint, true)?.skipped)
}

pub(super) struct Publication {
    pub(super) skipped: u64,
    pub(super) checkpoint: Option<Cursor>,
    pub(super) observed_parents: Vec<u64>,
}

pub(super) fn publish(
    scope: &Scope,
    job: Job,
    index: usize,
    shared: Arc<Shared>,
    checkpoint: Option<Cursor>,
    persist_cursor_only: bool,
) -> Result<Publication> {
    let root = &scope.root.root;
    let storage = &scope.root.storage;
    let directory = scope
        .inspect_root()
        .map_err(|error| at_path("Could not inspect index source", root, error))?;
    // UAC can wait for a user to respond. Open the reader before taking the
    // SQLite write transaction, and let the helper wait for a scan command.
    let mut rebuild_layout = None;
    let mut volume_access_denied = false;
    if let Job::Rebuild(owner) = &job && let Some(start) = &checkpoint {
        match LayoutReader::open(root, *owner, || layout_baseline::cancel(&shared)) {
            Ok(reader) if reader.volume == start.volume && reader.volume.serial == directory.volume => {
                rebuild_layout = Some(reader);
            }
            Err(error) => {
                shared.checkpoint()?;
                volume_access_denied = error.kind() == io::ErrorKind::PermissionDenied
                    || error.raw_os_error() == Some(1223);
            }
            _ => {}
        }
    }
    let (mut db, empty_at_open) = writer_connection(scope, directory, &shared)
        .map_err(|error| at_path("Could not open index storage for writing", storage, error))?;
    // Full/rebuild/gap-recovery MFT scans rewrite the entire packed index in one shot
    // (e.g. after updating excluded directories or clicking Rebuild). Suspend the 512 KB/s
    // incremental write throttle and allow a 16 MB page cache so MFT rebuilds finish in
    // seconds instead of minutes, just like first builds and layout recovery.
    let mft_bulk_candidate = matches!(&job, Job::Full | Job::Rebuild(_) | Job::RecoverJournalGap)
        && mft_baseline::ntfs_fast_available(scope).is_some();
    if mft_bulk_candidate && !empty_at_open {
        let _ = db.execute_batch("PRAGMA cache_size = -16384;");
    }
    // Let Windows schedule the first local build or MFT full rebuild at background priority.
    // Restoring the budget on exit keeps later incremental updates paced on this writer.
    let _first_build = ((empty_at_open || mft_bulk_candidate) && !scope.is_network())
        .then(io_budget::suspend_rate_limit);
    db.progress_handler(
        4096,
        Some({
            let shared = shared.clone();
            move || shared.interrupted()
        }),
    )?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|error| at_path("Could not begin index update in", storage, error))?;
    let previous = persisted(&tx)?;
    if let Some(saved) = &previous {
        if !matches!(saved.source, Source::Live { directory: id, .. } if id == directory)
            || key(&saved.root) != scope.root_key
        {
            return Err("Native index storage belongs to another source directory".into());
        }
    }
    let fresh = previous.is_none();
    if fresh != empty_at_open {
        return Err("Native index store changed before a build could start".into());
    }
    if let Job::Baseline(snapshot) = &job
        && (!fresh || snapshot.root() != root || snapshot.directory() != directory)
    {
        return Err("Captured filename index no longer belongs to this source".into());
    }
    let cursor_only = matches!(&job, Job::Journal(repair) if repair.cursor_only());
    let skipped_hints = match &job {
        Job::Journal(repair) => repair.inaccessible,
        _ => 0,
    };
    if !fresh && !cursor_only {
        prepare_reconciliation(&tx)?;
    }
    let scope_changed = previous
        .as_ref()
        .is_none_or(|state| !compatible(state, scope, directory));
    let recover_gap = !scope_changed && matches!(&job, Job::RecoverJournalGap);
    let full_check = matches!(&job, Job::Full | Job::Rebuild(_) | Job::RecoverJournalGap | Job::Baseline(_));
    let journal_repair = matches!(&job, Job::Journal(_));
    let refresh_metadata = matches!(&job, Job::Journal(repair)
        if !repair.parents.is_empty() || !repair.files.is_empty());
    if journal_repair && scope_changed {
        return Err("Filename index scope changed during journal catch-up".into());
    }
    let scanned = full_check || matches!(&job, Job::Journal(repair) if repair.report_progress);
    let mut progress = scanned.then(|| {
        let (visited, skipped_before) = if journal_repair {
            let state = shared.state.lock().unwrap_or_else(|error| error.into_inner());
            let status = &state[index].status;
            if status.check == Some(LiveCheck::Incremental) { (status.entries, status.skipped) } else { (0, 0) }
        } else if let Job::Baseline(snapshot) = &job {
            (snapshot.len(), 0)
        } else { (0, 0) };
        ScanProgress { shared: &shared, index, visited, skipped_before, last_report: Instant::now() }
    });
    if let Some(progress) = &progress && !scope.is_network()
        && (fresh && matches!(&job, Job::Full | Job::Baseline(_)) || matches!(&job, Job::Rebuild(_)))
    {
        progress.build_method(if volume_access_denied {
            LiveBuildMethod::DirectoriesVolumeAccessDenied
        } else { LiveBuildMethod::Directories });
    }
    let recovered = if recover_gap && let Some(start) = &checkpoint {
        layout_recovery::try_recover(&tx, scope, directory, &shared, start, progress.as_mut())?
    } else { None };
    let mut mft_replaced_all = false;
    let mut mft_mode_used = None;
    let bulk = if mft_bulk_candidate {
        if !fresh {
            tx.execute_batch("SAVEPOINT mft_replace_all")?;
            tx.execute_batch(
                "DELETE FROM node_blocks;
                 DELETE FROM block_grams;
                 DELETE FROM block_bloom;
                 DELETE FROM dir_frn_blocks;
                 DELETE FROM live_dir_frns;
                 DELETE FROM live_nodes;
                 DELETE FROM live_tombstones;
                 DELETE FROM packed_meta;",
            )?;
            match mft_baseline::try_build(&tx, scope, directory, &shared, progress.as_mut())? {
                Some((build, mode)) => {
                    tx.execute_batch("RELEASE mft_replace_all")?;
                    mft_replaced_all = true;
                    mft_mode_used = Some(mode);
                    if let Some(p) = &progress {
                        p.build_method(LiveBuildMethod::NtfsVolume);
                    }
                    Some(build)
                }
                None => {
                    tx.execute_batch("ROLLBACK TO mft_replace_all; RELEASE mft_replace_all")?;
                    recovered
                }
            }
        } else {
            match mft_baseline::try_build(&tx, scope, directory, &shared, progress.as_mut())? {
                Some((build, mode)) => {
                    mft_mode_used = Some(mode);
                    if let Some(p) = &progress {
                        p.build_method(LiveBuildMethod::NtfsVolume);
                    }
                    Some(build)
                }
                None => {
                    if let Some(start) = checkpoint.clone() {
                        layout_baseline::try_build(
                            &tx,
                            scope,
                            directory,
                            &shared,
                            start,
                            rebuild_layout.as_mut(),
                            progress.as_mut(),
                        )?
                    } else {
                        None
                    }
                }
            }
        }
    } else if fresh
        && matches!(&job, Job::Full | Job::Rebuild(_))
        && let Some(start) = checkpoint.clone()
    {
        layout_baseline::try_build(
            &tx,
            scope,
            directory,
            &shared,
            start,
            rebuild_layout.as_mut(),
            progress.as_mut(),
        )?
    } else if !scope_changed && let Some(reader) = rebuild_layout.as_mut() {
        layout_recovery::try_rebuild(&tx, scope, directory, &shared, reader, progress.as_mut())?
    } else { recovered };
    let rebuilt_from_layout = matches!(&job, Job::Rebuild(_)) && bulk.is_some();
    drop(rebuild_layout);
    let checkpoint = if recover_gap && bulk.is_none() {
        // The layout attempt can take longer than the retained log interval.
        Some(journal::initial_cursor(scope).ok_or("NTFS change journal unavailable for index recovery")?)
    } else { checkpoint };
    let mut observed_parents = Vec::new();
    let bulk_pending_rescans = bulk.as_ref().map(|b| b.pending_rescan_dirs.clone());
    let (skipped, changed, node_delta, incomplete, checkpoint) = if let Some(bulk) = bulk {
        (bulk.skipped, bulk.changed, bulk.entries, false, Some(bulk.cursor))
    } else if cursor_only {
        if let Some(progress) = &progress {
            progress.publish(LivePhase::Finalizing, skipped_hints);
        }
        (skipped_hints, false, 0, false, checkpoint)
    } else {
        let mut writer = Writer::new(&tx, fresh)?;
        let skipped = match job {
            Job::Baseline(snapshot) => {
                for (parent, name, attributes) in snapshot.records() {
                    shared.checkpoint()?;
                    writer.observe(u64::from(parent), name, attributes, &shared, None)?;
                }
                writer.incomplete = snapshot.incomplete;
                snapshot.skipped
            }
            Job::Changes(batch) if !scope_changed => {
                let mut repair = journal::Repair::default();
                writer.collect_changes(scope, &shared, &batch, &mut repair)?;
                writer.apply_parent_folders(scope, &shared, repair, None, directory.volume)?.0
            }
            Job::Journal(mut repair) => {
                if let Some(batch) = repair.batch.take() {
                    writer.collect_changes(scope, &shared, &batch, &mut repair)?;
                }
                let (skipped, observed) = writer.apply_parent_folders(
                    scope, &shared, repair, progress.as_mut(), directory.volume,
                )?;
                observed_parents = observed;
                skipped
            }
            _ => writer.walk(
                scope, &shared, ROOT_ID, &scope.root.root, true, &BTreeSet::new(), progress.as_mut(), None,
            )?.0,
        };
        if journal_repair && writer.incomplete {
            return Err("Could not fully enumerate a directory changed in the journal".into());
        }
        if let Some(progress) = &progress {
            journal::set_stage(&shared, index, LiveJournalStage::SavingIndex);
            progress.publish(LivePhase::Finalizing, skipped);
        }
        let (skipped, checkpoint) = if recover_gap {
            // A low-memory or interrupted layout falls back to streaming
            // directories. That fallback also has to bridge to the new log
            // before its changes can replace the previous committed view.
            let start = checkpoint.ok_or("Missing NTFS recovery checkpoint")?;
            let (cursor, repaired) = writer.replay_recovery(scope, &shared, directory.volume, start)?;
            (skipped.saturating_add(repaired), Some(cursor))
        } else { (skipped, checkpoint) };
        let node_delta = if fresh {
            writer.finish_fresh(&shared)? as i64
        } else {
            writer.node_delta
        };
        (skipped, writer.changed, node_delta, writer.incomplete, checkpoint)
    };
    // A partially read directory cannot establish a complete journal
    // baseline. Definite missing or inaccessible subtrees are pruned below.
    let checkpoint = checkpoint.filter(|_| !incomplete);
    let changed = changed || scope_changed;
    shared.checkpoint()?;
    let prior_cursor = previous.as_ref().and_then(saved_cursor);
    let previous_entries = previous.as_ref().and_then(|saved| saved.indexed_entries);
    let persist_cursor = persist_cursor_only || changed || previous_entries.is_none();
    let mut cursor = checkpoint.filter(|_| persist_cursor).or_else(|| {
        (!full_check && !scope_changed)
            .then(|| prior_cursor.clone())
            .flatten()
    });
    if !full_check && !scope_changed
        && let (Some(current), Some(prior)) = (&mut cursor, &prior_cursor)
        && current.volume.guid == prior.volume.guid
        && current.volume.serial == prior.volume.serial
        && current.journal_id == prior.journal_id
    {
        current.next_usn = current.next_usn.max(prior.next_usn);
    }
    let cursor_key = |cursor: &Cursor| Checkpoint {
        journal_id: cursor.journal_id,
        next_usn: cursor.next_usn,
    };
    let cursor_changed = prior_cursor.as_ref().map(|c| (&c.volume, cursor_key(c)))
        != cursor.as_ref().map(|c| (&c.volume, cursor_key(c)));
    let indexed_entries = if fresh || mft_replaced_all {
        node_delta.max(0) as u64
    } else if previous_entries.is_some() {
        previous_entries.unwrap_or(0).checked_add_signed(node_delta).ok_or("Invalid live index count")?
    } else {
        packed::count_live_entries(&tx)?
    };
    let synced_at = scope.is_network().then(now_unix_ms);
    let preserved_pending_rescans = if let Some(dirs) = bulk_pending_rescans {
        dirs
    } else if full_check || scope_changed || mft_replaced_all {
        Vec::new()
    } else {
        previous
            .as_ref()
            .map(saved_pending_rescan_dirs)
            .unwrap_or_default()
    };
    let pending_rescans_changed = previous
        .as_ref()
        .is_some_and(|saved| saved_pending_rescan_dirs(saved) != preserved_pending_rescans);
    if changed
        || cursor_changed
        || previous_entries.is_none()
        || scope.is_network()
        || pending_rescans_changed
    {
        let revision = previous
            .as_ref()
            .map_or(Some(1), |saved| {
                saved.revision.checked_add(u64::from(changed))
            })
            .ok_or("Native index revision overflow")?;
        write_state(
            &tx,
            &State {
                root: scope.root.root.clone(),
                root_id: ROOT_ID,
                source: Source::Live {
                    directory,
                    excluded: scope.excluded.clone(),
                    journal_volume: cursor.as_ref().map(|cursor| cursor.volume.clone()),
                    network: scope.is_network(),
                    last_synced_unix_ms: synced_at,
                    pending_rescan_dirs: preserved_pending_rescans,
                },
                checkpoint: cursor.as_ref().map(cursor_key),
                revision,
                indexed_entries: Some(indexed_entries),
            },
        )?;
    }
    // A mounted drive can have disappeared while temporary results were being
    // written. Do not publish paths from two roots into a single database.
    if scope.inspect_root().map_err(|error| {
        at_path(
            "Could not verify index source before committing",
            root,
            error,
        )
    })? != directory
    {
        return Err(format!(
            "Native index source {} changed during enumeration",
            root.display()
        )
        .into());
    }
    shared.checkpoint()?;
    let posting_backlog = packed::delta_count(&tx)?;
    if recover_gap || rebuilt_from_layout {
        journal::verify_cursor(scope, cursor.as_ref().ok_or("Missing recovered NTFS checkpoint")?)?;
    }
    tx.commit()
        .map_err(|error| at_path("Could not commit index update in", storage, error))?;
    if mft_replaced_all {
        let _ = db.execute_batch("PRAGMA incremental_vacuum;");
        let _ = db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        super::super::note_storage_usage_changed();
    }
    if fresh {
        // Readers and incremental reconciliation always use WAL after the
        // first complete state is durable.
        journal(&db, false)
            .map_err(|error| at_path("Could not enable the index journal in", storage, error))?;
    }
    shared.edit(|mail| {
        let mail = &mut mail[index];
        mail.status.indexed_entries = Some(indexed_entries);
        if let Some(mode) = mft_mode_used {
            mail.status.ntfs_mode = mode;
        }
        if let Some(ts) = synced_at {
            mail.status.last_synced_unix_ms = Some(ts);
            mail.status.offline = false;
        }
        mail.set_posting_backlog(posting_backlog, Instant::now());
        if (full_check || refresh_metadata) && !changed {
            // Search reads size and timestamps from the file. Refresh active
            // results without rewriting the durable snapshot for those values.
            mail.revision += 1;
        }
    });
    Ok(Publication { skipped, checkpoint: cursor, observed_parents })
}

pub(super) struct OverlayFlushOutcome {
    pub changed: bool,
    pub failed_rescan_dirs: Vec<(PathBuf, u8)>,
}

/// Atomically flush an accumulated in-memory `LiveOverlay` into SQLite in one transaction.
pub(super) fn flush_overlay(
    scope: &Scope,
    index: usize,
    shared: &Shared,
    flush: &overlay::OverlayFlush,
) -> Result<OverlayFlushOutcome> {
    let directory = scope.inspect_root()?;
    let (mut db, fresh) = writer_connection(scope, directory, shared)?;
    if fresh {
        return Ok(OverlayFlushOutcome {
            changed: false,
            failed_rescan_dirs: Vec::new(),
        });
    }
    // Keep incremental overlay reconciliation strictly in RAM (zero %TEMP%\etilqs_* disk churn)
    // and avoid per-commit full disk fsyncs in WAL mode (crash-safe: USN cursor rolls back
    // atomically with the WAL transaction and replays cleanly on next start).
    db.execute_batch("PRAGMA temp_store = MEMORY; PRAGMA synchronous = NORMAL;")?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let Some(mut saved) = persisted(&tx)? else {
        return Ok(OverlayFlushOutcome {
            changed: false,
            failed_rescan_dirs: Vec::new(),
        });
    };
    if !compatible(&saved, scope, directory) {
        return Err("Native index source changed before overlay flush".into());
    }
    let stats = if flush.has_structural_changes() {
        mft_baseline::apply_overlay_flush_tx(&tx, scope, shared, &saved, flush)?
    } else {
        mft_baseline::OverlayFlushStats {
            node_delta: 0,
            changed: false,
            failed_rescan_dirs: Vec::new(),
        }
    };
    let next_entries = saved
        .indexed_entries
        .unwrap_or(0)
        .saturating_add_signed(stats.node_delta);
    if stats.changed {
        saved.revision = saved
            .revision
            .checked_add(1)
            .ok_or("Native index revision overflow")?;
    }
    saved.indexed_entries = Some(next_entries);
    if let Source::Live {
        journal_volume,
        pending_rescan_dirs,
        ..
    } = &mut saved.source
    {
        *journal_volume = Some(flush.cursor.volume.clone());
        *pending_rescan_dirs = stats
            .failed_rescan_dirs
            .iter()
            .map(|(path, _)| path)
            .chain(&flush.deferred_muted_dirs)
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
    }
    saved.checkpoint = Some(Checkpoint {
        journal_id: flush.cursor.journal_id,
        next_usn: flush.cursor.next_usn,
    });
    write_state(&tx, &saved)?;
    if scope.inspect_root()? != directory {
        return Err("Native index source changed during overlay flush".into());
    }
    let posting_backlog = packed::delta_count(&tx)?;
    tx.commit()?;
    shared.edit(|mail| {
        if let Some(mail) = mail.get_mut(index) {
            mail.status.indexed_entries = Some(next_entries);
            mail.set_posting_backlog(posting_backlog, Instant::now());
        }
    });
    Ok(OverlayFlushOutcome {
        changed: stats.changed,
        failed_rescan_dirs: stats.failed_rescan_dirs,
    })
}

pub(super) fn prepare_reconciliation(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS live_seen (
            parent INTEGER NOT NULL, id INTEGER NOT NULL, PRIMARY KEY (parent, id)
         ) WITHOUT ROWID;
         DELETE FROM live_seen;
         PRAGMA temp.cache_size = -8192;",
    )?;
    Ok(())
}

pub(super) fn saved_pending_rescan_dirs(state: &State) -> Vec<PathBuf> {
    match &state.source {
        Source::Live {
            pending_rescan_dirs,
            ..
        } => pending_rescan_dirs.clone(),
        _ => Vec::new(),
    }
}

pub(super) fn saved_cursor(state: &State) -> Option<Cursor> {
    let Source::Live {
        journal_volume: Some(volume),
        ..
    } = &state.source
    else {
        return None;
    };
    let checkpoint = state.checkpoint?;
    Some(Cursor {
        volume: volume.clone(),
        journal_id: checkpoint.journal_id,
        next_usn: checkpoint.next_usn,
    })
}

pub(super) struct ScanProgress<'a> {
    shared: &'a Shared,
    index: usize,
    pub(super) visited: u64,
    skipped_before: u64,
    last_report: Instant,
}

impl ScanProgress<'_> {
    pub(super) fn visit(&mut self, skipped: u64) {
        self.visited += 1;
        if self.visited.is_multiple_of(128)
            && self.last_report.elapsed() >= Duration::from_millis(125)
        {
            self.publish(LivePhase::Enumerating, skipped);
            self.last_report = Instant::now();
        }
    }

    pub(super) fn build_method(&self, method: LiveBuildMethod) {
        self.shared.edit(|mail| mail[self.index].status.build_method = Some(method));
    }

    pub(super) fn publish(&self, phase: LivePhase, skipped: u64) {
        self.shared.edit(|mail| {
            let status = &mut mail[self.index].status;
            status.phase = phase;
            status.entries = self.visited;
            status.skipped = self.skipped_before.saturating_add(skipped);
        });
    }
}

fn compatible(saved: &State, scope: &Scope, directory: FileId) -> bool {
    saved.root == scope.root.root
        && saved.root_id == ROOT_ID
        && matches!(&saved.source, Source::Live { directory: id, excluded, network, .. }
            if *id == directory && *excluded == scope.excluded && *network == scope.is_network())
}

fn persisted(db: &Connection) -> Result<Option<State>> {
    let raw: Option<String> = db
        .query_row("SELECT state FROM snapshot WHERE id = 1", [], |row| {
            row.get(0)
        })
        .optional()?;
    raw.map(|encoded| serde_json::from_str(&encoded).map_err(Into::into))
        .transpose()
}

fn require_physical_storage(storage: &Path) -> Result<()> {
    for path in storage.ancestors() {
        if path.as_os_str().is_empty() {
            break;
        }
        match fs::symlink_metadata(path) {
            Ok(metadata) => {
                if !physical_directory(metadata.file_attributes())
                    || key(&fs::canonicalize(path)?) != key(path)
                {
                    return Err("Native index stores must be physical directories".into());
                }
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    for name in [
        DATABASE,
        "filenames.sqlite-wal",
        "filenames.sqlite-shm",
        "filenames.sqlite-journal",
    ] {
        match fs::symlink_metadata(storage.join(name)) {
            Ok(meta) if !meta.is_file() || meta.file_attributes() & REPARSE_POINT != 0 => {
                return Err("Native index store contains an aliased database file".into());
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn writer_connection(
    scope: &Scope,
    directory: FileId,
    shared: &Shared,
) -> Result<(Connection, bool)> {
    let path = &scope.root.storage;
    require_physical_storage(path)?;
    fs::create_dir_all(path)?;
    let file = path.join(DATABASE);
    let mut db = open_file(&file, OpenFlags::default())?;
    let (mut app, mut version) = store_format(&db)?;
    if app == APPLICATION_ID && obsolete_live_format(version) {
        drop(db);
        shared.checkpoint()?;
        super::legacy::retire_if_needed(scope, directory)?;
        shared.checkpoint()?;
        require_physical_storage(path)?;
        db = open_file(&file, OpenFlags::default())?;
        (app, version) = store_format(&db)?;
    }
    configure(&db)?;
    let empty: bool = db.query_row("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
        r.get(0)
    })?;
    if app == 0 && version == 0 && empty {
        // Enable incremental auto-vacuum before creating any tables so future
        // compactions return freed pages to the OS without rewriting the file.
        db.execute_batch("PRAGMA auto_vacuum = INCREMENTAL;")?;
        // The marker and empty schema commit together. On interruption the
        // same owned path is safe to resume without losing a previous view.
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.pragma_update(None, "application_id", APPLICATION_ID)?;
        tx.pragma_update(None, "user_version", LIVE_FORMAT_VERSION)?;
        tx.execute_batch(include_str!("schema_v7.sql"))?;
        tx.commit()?;
    } else if app != APPLICATION_ID
        || version != LIVE_FORMAT_VERSION
        || !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'live_format'
            AND type = 'table')",
            [],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err("Native index storage is not a FilesMate live store".into());
    }
    let fresh = db.query_row("SELECT NOT EXISTS(SELECT 1 FROM snapshot)", [], |row| {
        row.get(0)
    })?;
    if fresh && fs::metadata(&file).is_ok_and(|meta| meta.len() > 256 * 1024) {
        // Reclaim dead pages left behind by an interrupted first build.
        let _ = db.execute_batch("VACUUM;");
    }
    journal(&db, fresh)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    // The hook reports the current WAL size and replaces the inline
    // autocheckpoint. The writer queue schedules the actual checkpoint.
    db.wal_hook(Some(note_commit));
    if fresh {
        db.execute_batch(
            "
            PRAGMA synchronous = FULL;
            PRAGMA cache_size = -8192;
            PRAGMA temp_store = FILE;
            PRAGMA temp.cache_size = -8192;
        ",
        )?;
    } else {
        // Incremental updates run in WAL mode with crash-safe USN checkpoints: keep SQLite
        // temp tables (`live_seen`, sort buffers) strictly in RAM (`temp_store = MEMORY`) to
        // eliminate `%TEMP%\etilqs_*` disk churn, and use `synchronous = NORMAL` to avoid
        // per-slice fsync storms.
        db.execute_batch(
            "
            PRAGMA synchronous = NORMAL;
            PRAGMA cache_size = -4096;
            PRAGMA temp_store = MEMORY;
        ",
        )?;
    }
    Ok((db, fresh))
}

fn store_format(db: &Connection) -> Result<(i32, i32)> {
    Ok((
        db.pragma_query_value(None, "application_id", |row| row.get(0))?,
        db.pragma_query_value(None, "user_version", |row| row.get(0))?,
    ))
}

fn journal(db: &Connection, fresh: bool) -> Result<()> {
    // A first build has no prior searchable state. A rollback journal keeps
    // those original schema pages safe, without recording and replaying every
    // newly allocated posting page through a WAL checkpoint.
    let (sql, wanted) = if fresh {
        ("PRAGMA journal_mode = DELETE", "delete")
    } else {
        ("PRAGMA journal_mode = WAL", "wal")
    };
    let actual: String = db.query_row(sql, [], |row| row.get(0))?;
    if actual != wanted {
        return Err("Could not establish the native index journal mode".into());
    }
    Ok(())
}

pub(super) fn filename_key(name: &OsStr) -> Cow<'_, [u8]> {
    if let Some(utf8) = name.to_str() {
        return Cow::Borrowed(utf8.as_bytes());
    }
    // Invalid UTF-8 cannot begin a regular key. The marker preserves Windows
    // filenames containing unpaired UTF-16 surrogates without changing the name.
    let mut wide = vec![0xff];
    wide.extend(name.encode_wide().flat_map(u16::to_le_bytes));
    Cow::Owned(wide)
}

fn name_hash(bytes: &[u8]) -> i32 {
    // Stable FNV-1a projection. Exact BLOB equality decides the match.
    let mut hash = 0x811c_9dc5_u32;
    for &byte in bytes {
        hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    hash as i32
}

#[derive(Clone, Copy)]
pub(super) struct Child {
    pub(super) id: u64,
    pub(super) attributes: u32,
}

struct CachedChild {
    name: Vec<u8>,
    node: Child,
    seen: bool,
}

pub(super) struct ChildCache {
    // Ordered by the SQLite BLOB key, including case and exact UTF-16 units.
    children: Vec<CachedChild>,
    bytes: usize,
}

impl ChildCache {
    fn observe(&mut self, name: &[u8]) -> Option<Child> {
        let index = self
            .children
            .binary_search_by(|item| item.name.as_slice().cmp(name))
            .ok()?;
        let child = &mut self.children[index];
        child.seen = true;
        Some(child.node)
    }
}

pub(super) struct Writer<'db> {
    db: &'db Connection,
    builder: Option<packed::PackedBuilder<'db>>,
    live_insert: Statement<'db>,
    live_child: Statement<'db>,
    live_delete: Statement<'db>,
    tombstone_insert: Statement<'db>,
    reconcile: Option<Reconcile<'db>>,
    packed_lookup: Option<packed::PackedLookup<'db>>,
    tombstones: HashSet<u64>,
    /// Union of `tombstones` and packed node IDs currently overridden in `live_nodes`
    /// (e.g. moved/renamed directories), so `PackedLookup` ignores stale packed locations.
    hidden_packed: HashSet<u64>,
    max_packed_id: u64,
    recovery_catalog: Option<layout_recovery::Catalog>,
    next: u64,
    pub(super) node_delta: i64,
    pub(super) changed: bool,
    incomplete: bool,
}

struct Reconcile<'db> {
    live_children: Statement<'db>,
    seen: Statement<'db>,
    is_seen: Statement<'db>,
    finish_directory: Statement<'db>,
}

impl<'db> Reconcile<'db> {
    fn new(db: &'db Connection) -> Result<Self> {
        Ok(Self {
            live_children: db.prepare(
                "SELECT name, id, attributes FROM live_nodes INDEXED BY live_nodes_children
                 WHERE parent = ?1",
            )?,
            seen: db.prepare("INSERT OR IGNORE INTO live_seen VALUES (?1, ?2)")?,
            is_seen: db.prepare("SELECT 1 FROM live_seen WHERE parent = ?1 AND id = ?2")?,
            finish_directory: db.prepare("DELETE FROM live_seen WHERE parent = ?1")?,
        })
    }

    fn cache(
        &mut self,
        parent: u64,
        budget: usize,
        packed_lookup: &mut packed::PackedLookup<'db>,
        tombstones: &HashSet<u64>,
        hidden_packed: &HashSet<u64>,
    ) -> Result<Option<ChildCache>> {
        // Charge for name allocation and spare capacity as well as live rows.
        const ITEM_BYTES: usize = size_of::<CachedChild>();
        const ROW_BYTES: usize = 2 * ITEM_BYTES + 24;
        const BASE_BYTES: usize = 4 * ITEM_BYTES;
        if budget.saturating_sub(BASE_BYTES) < ROW_BYTES {
            return Ok(None);
        }
        let mut cache = ChildCache {
            children: Vec::new(),
            bytes: BASE_BYTES,
        };
        let mut seen_ids = HashSet::new();
        {
            let mut rows = self.live_children.query([parent as i64])?;
            while let Some(row) = rows.next()? {
                let id = row.get::<_, i64>(1)? as u64;
                if tombstones.contains(&id) {
                    continue;
                }
                let name: Vec<u8> = row.get(0)?;
                cache.bytes += ROW_BYTES + name.capacity();
                if cache.bytes > budget {
                    return Ok(None);
                }
                seen_ids.insert(id);
                cache.children.push(CachedChild {
                    name,
                    node: Child {
                        id,
                        attributes: row.get(2)?,
                    },
                    seen: false,
                });
            }
        }
        let mut exceeded = false;
        packed_lookup.visit_children(parent, hidden_packed, |name_bytes, id, attributes| {
            if seen_ids.contains(&id) {
                return Ok(true);
            }
            let name = name_bytes.to_vec();
            cache.bytes += ROW_BYTES + name.capacity();
            if cache.bytes > budget {
                exceeded = true;
                return Ok(false);
            }
            cache.children.push(CachedChild {
                name,
                node: Child { id, attributes },
                seen: false,
            });
            Ok(true)
        })?;
        if exceeded {
            return Ok(None);
        }
        cache.children.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Ok(Some(cache))
    }
}

impl<'db> Writer<'db> {
    pub(super) fn new(db: &'db Connection, fresh: bool) -> Result<Self> {
        let (builder, reconcile, packed_lookup, tombstones, hidden_packed, max_packed_id, next) = if fresh {
            (
                Some(packed::PackedBuilder::new(db)),
                None,
                None,
                HashSet::new(),
                HashSet::new(),
                ROOT_ID,
                ROOT_ID + 1,
            )
        } else {
            let lookup = packed::PackedLookup::new(db)?;
            let max_packed_id = lookup.max_packed_id().max(ROOT_ID);
            let live_max: i64 = db.query_row(
                "SELECT coalesce(max(id), 1) FROM live_nodes",
                [],
                |row| row.get(0),
            )?;
            let next = (live_max.max(1) as u64)
                .max(max_packed_id)
                .checked_add(1)
                .ok_or("Native index has exhausted its node IDs")?;
            let tombstones = packed::load_tombstones(db)?;
            let mut hidden_packed = tombstones.clone();
            hidden_packed.extend(packed::load_overridden_ids(db, max_packed_id)?);
            (
                None,
                Some(Reconcile::new(db)?),
                Some(lookup),
                tombstones,
                hidden_packed,
                max_packed_id,
                next,
            )
        };
        Ok(Self {
            db,
            builder,
            live_insert: db.prepare(
                "INSERT INTO live_nodes (id, parent, name, folded, attributes, name_hash)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(id) DO UPDATE SET
                    parent = excluded.parent,
                    name = excluded.name,
                    folded = excluded.folded,
                    attributes = excluded.attributes,
                    name_hash = excluded.name_hash",
            )?,
            live_child: db.prepare(
                "SELECT id, attributes FROM live_nodes INDEXED BY live_nodes_children
                 WHERE parent = ?1 AND name_hash = ?2 AND name = ?3",
            )?,
            live_delete: db.prepare("DELETE FROM live_nodes WHERE id = ?1")?,
            tombstone_insert: db.prepare("INSERT OR IGNORE INTO live_tombstones (id) VALUES (?1)")?,
            reconcile,
            packed_lookup,
            tombstones,
            hidden_packed,
            max_packed_id,
            recovery_catalog: None,
            next,
            node_delta: 0,
            changed: false,
            incomplete: false,
        })
    }

    pub(super) fn move_existing_node(
        &mut self,
        id: u64,
        new_parent: u64,
        name: &OsStr,
        raw: &[u8],
        attributes: u32,
    ) -> Result<()> {
        self.upsert_live_node(id, new_parent, name, raw, attributes)?;
        if id <= self.max_packed_id {
            self.hidden_packed.insert(id);
        }
        self.changed = true;
        Ok(())
    }

    fn finish_fresh(&mut self, shared: &Shared) -> Result<u64> {
        let Some(builder) = self.builder.take() else {
            return Ok(self.node_delta.max(0) as u64);
        };
        builder.finish(|| shared.checkpoint())
    }

    pub(super) fn child(&mut self, parent: u64, name: &OsStr) -> Result<Option<Child>> {
        if self.reconcile.is_none() {
            return Ok(None);
        }
        validate_name(name)?;
        self.child_encoded(parent, &filename_key(name))
    }

    fn child_encoded(&mut self, parent: u64, name: &[u8]) -> Result<Option<Child>> {
        if let Some(found) = self
            .live_child
            .query_row(params![parent as i64, name_hash(name), name], |row| {
                Ok(Child {
                    id: row.get::<_, i64>(0)? as u64,
                    attributes: row.get(1)?,
                })
            })
            .optional()?
        {
            if !self.tombstones.contains(&found.id) {
                return Ok(Some(found));
            }
        }
        if let Some(lookup) = &mut self.packed_lookup
            && let Some((id, attributes)) = lookup.find_child(parent, name, &self.hidden_packed)?
        {
            return Ok(Some(Child { id, attributes }));
        }
        Ok(None)
    }

    pub(super) fn observe(
        &mut self,
        parent: u64,
        name: &OsStr,
        attributes: u32,
        shared: &Shared,
        cache: Option<&mut ChildCache>,
    ) -> Result<(u64, bool)> {
        let raw = filename_key(name);
        if let Some(builder) = &mut self.builder {
            let id = builder.add(parent, &raw, attributes)?;
            self.node_delta += 1;
            self.changed = true;
            return Ok((id, true));
        }
        let known = if let Some(catalog) = &mut self.recovery_catalog {
            match catalog.observe(parent, &raw)? {
                Some(child) => Some(child),
                None => self.child_encoded(parent, &raw)?,
            }
        } else if self.reconcile.is_some() {
            match cache.and_then(|cache| cache.observe(&raw)) {
                Some(child) => Some(child),
                None => self.child_encoded(parent, &raw)?,
            }
        } else {
            None
        };
        if let Some(known) = known {
            return self.observe_existing(parent, name, &raw, known, attributes, shared);
        }
        let id = self.next;
        if id > i64::MAX as u64 {
            return Err("Native index has exhausted its node IDs".into());
        }
        self.next += 1;
        self.upsert_live_node(id, parent, name, &raw, attributes)?;
        self.node_delta += 1;
        self.changed = true;
        Ok((id, true))
    }

    fn upsert_live_node(
        &mut self,
        id: u64,
        parent: u64,
        name: &OsStr,
        raw: &[u8],
        attributes: u32,
    ) -> Result<()> {
        let folded = fold(&name.to_string_lossy());
        let stored_folded = name
            .to_str()
            .is_none_or(|name| !name.eq_ignore_ascii_case(&folded))
            .then_some(folded.as_str());
        self.live_insert.execute(params![
            id as i64,
            parent as i64,
            raw,
            stored_folded,
            attributes,
            name_hash(raw)
        ])?;
        Ok(())
    }

    fn observe_existing(
        &mut self,
        parent: u64,
        name: &OsStr,
        raw: &[u8],
        known: Child,
        attributes: u32,
        shared: &Shared,
    ) -> Result<(u64, bool)> {
        if known.attributes != attributes {
            if physical_directory(known.attributes) && !physical_directory(attributes) {
                self.prune(known.id, true, shared)?;
            }
            self.upsert_live_node(known.id, parent, name, raw, attributes)?;
            self.changed = true;
        }
        Ok((known.id, !physical_directory(known.attributes)))
    }

    pub(super) fn delete_single_node(&mut self, id: u64) -> Result<bool> {
        let deleted_live = self.live_delete.execute([id as i64])? > 0;
        let tombstoned = if id <= self.max_packed_id && self.tombstones.insert(id) {
            self.hidden_packed.insert(id);
            self.tombstone_insert.execute([id as i64])?;
            true
        } else {
            false
        };
        if deleted_live || tombstoned {
            self.node_delta -= 1;
            self.changed = true;
            return Ok(true);
        }
        Ok(false)
    }

    fn replay_recovery(
        &mut self, scope: &Scope, shared: &Shared, volume: u64, start: Cursor,
    ) -> Result<(Cursor, u64)> {
        if self.incomplete {
            return Err("Could not read the complete filename tree during index recovery".into());
        }
        journal::replay_baseline(scope, shared, start, |changes| {
            let observed = self.apply_parent_folders(scope, shared, changes, None, volume)?;
            if self.incomplete {
                return Err("Could not reconcile changes made during index recovery".into());
            }
            Ok(observed)
        })
    }

    fn collect_changes(
        &mut self,
        scope: &Scope,
        shared: &Shared,
        batch: &Batch,
        repair: &mut journal::Repair,
    ) -> Result<()> {
        let paths = match batch {
            Batch::Paths(paths) => paths,
            Batch::Directories(directories) => {
                if directories.root_metadata {
                    repair.parents.insert(scope.root.root.clone());
                }
                for path in &directories.paths {
                    repair.parents.insert(path.clone());
                    repair.recheck_subtrees.insert(key(path));
                }
                return Ok(());
            }
        };
        for (path, change) in paths {
            shared.checkpoint()?;
            let handled = if change.structural {
                self.update_exact_file(scope, shared, path, change.present)?
            } else {
                self.update_existing_metadata(scope, path)?
            };
            if handled {
                continue;
            }
            if change.moved_in {
                repair.moved.insert(key(path));
            }
            if let Some(parent) = path.parent() {
                repair.parents.insert(parent.to_path_buf());
            }
        }
        Ok(())
    }

    fn update_exact_file(
        &mut self,
        scope: &Scope,
        shared: &Shared,
        path: &Path,
        present: Option<bool>,
    ) -> Result<bool> {
        let Some((parent, name)) = path.parent().zip(path.file_name()) else {
            return Ok(false);
        };
        let (parent_id, known_parent) = self.closest_parent(scope, parent)?;
        if known_parent != parent {
            return Ok(false);
        }
        let known = self.child(parent_id, name)?;
        if known.is_some_and(|node| !ordinary_file(node.attributes)) {
            return Ok(false);
        }
        match (present, fs::symlink_metadata(path)) {
            (Some(true), Ok(meta)) if ordinary_file(meta.file_attributes()) => {
                // A Windows notification may contain an alias or a name that
                // was already renamed again. Check the actual leaf spelling.
                if !fs::canonicalize(path).is_ok_and(|leaf| leaf.file_name() == Some(name)) {
                    return Ok(false);
                }
                self.observe(parent_id, name, meta.file_attributes(), shared, None)?;
                Ok(true)
            }
            (Some(false), Err(error)) if error.kind() == io::ErrorKind::NotFound => {
                let Some(node) = known else { return Ok(false) };
                self.delete_single_node(node.id)?;
                Ok(true)
            }
            // Directories, links, unmatched names and ambiguous notifications
            // retain the full parent repair with its existing coverage rules.
            _ => Ok(false),
        }
    }

    fn apply_parent_folders(
        &mut self,
        scope: &Scope,
        shared: &Shared,
        mut repair: journal::Repair,
        mut progress: Option<&mut ScanProgress<'_>>,
        volume: u64,
    ) -> Result<(u64, Vec<u64>)> {
        let mut visited = BTreeSet::new();
        let mut deep = Vec::<PathBuf>::new();
        let mut observed_parents = Vec::new();
        let mut skipped = repair.inaccessible;
        let mut exact_parents = BTreeMap::new();
        for (path, hint) in repair.files {
            shared.checkpoint()?;
            let Some(parent) = path.parent() else { continue };
            if repair.parents.contains(parent) {
                continue;
            }
            let parent_id = if let Some(&id) = exact_parents.get(parent) {
                id
            } else {
                let (id, known_parent) = self.closest_parent(scope, parent)?;
                if known_parent != parent {
                    repair.parents.insert(parent.to_owned());
                    continue;
                }
                exact_parents.insert(parent.to_owned(), id);
                id
            };
            if !self.update_journal_file(parent_id, shared, &path, hint, volume)? {
                repair.parents.insert(parent.to_path_buf());
            }
        }
        if !repair.parents.is_empty() && let Some(progress) = &progress {
            journal::set_stage(shared, progress.index, LiveJournalStage::CheckingDirectories);
        }
        for parent in repair.parents {
            shared.checkpoint()?;
            let (id, existing) = self.closest_parent(scope, &parent)?;
            let recursive = existing == parent && repair.recheck_subtrees.contains(&key(&parent));
            if !deep.iter().any(|path| existing.starts_with(path)) && visited.insert((id, recursive)) {
                let expected = repair.parent_ids.get(&parent)
                    .filter(|_| existing == parent)
                    .map(|object| FileId { volume, object: *object });
                let (omitted, observed) = self.walk(
                    scope,
                    shared,
                    id,
                    &existing,
                    recursive,
                    &repair.moved,
                    progress.as_deref_mut(),
                    expected,
                )?;
                skipped += omitted;
                if let Some(observed) = observed {
                    observed_parents.push(observed.object);
                }
                if recursive {
                    deep.push(existing);
                }
            }
        }
        Ok((skipped, observed_parents))
    }

    fn update_journal_file(
        &mut self,
        parent: u64,
        shared: &Shared,
        path: &Path,
        hint: journal::FileHint,
        volume: u64,
    ) -> Result<bool> {
        let Some(name) = path.file_name() else { return Ok(false) };
        let Ok(entry) = fm_platform_windows::inspect(path) else { return Ok(false) };
        let Some(attributes) = entry.details.attributes else { return Ok(false) };
        if entry.file.id != (FileId { volume, object: hint.object }) || !ordinary_file(attributes) {
            return Ok(false);
        }
        if let Some(node) = self.child(parent, name)? {
            if !ordinary_file(node.attributes) {
                return Ok(false);
            }
            self.refresh_attributes(parent, name, node, attributes)?;
        } else if hint.may_insert
            && fs::canonicalize(path).is_ok_and(|leaf| leaf.file_name() == Some(name))
        {
            self.observe(parent, name, attributes, shared, None)?;
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    fn update_existing_metadata(&mut self, scope: &Scope, path: &Path) -> Result<bool> {
        let Some((parent, name)) = path.parent().zip(path.file_name()) else {
            return Ok(false);
        };
        let (id, known_parent) = self.closest_parent(scope, parent)?;
        if known_parent != parent {
            return Ok(false);
        }
        let Some(node) = self.child(id, name)? else {
            return Ok(false);
        };
        let Ok(metadata) = fs::symlink_metadata(path) else { return Ok(false) };
        let attributes = metadata.file_attributes();
        if physical_directory(node.attributes) != physical_directory(attributes) {
            return Ok(false);
        }
        self.refresh_attributes(id, name, node, attributes)?;
        Ok(true)
    }

    fn refresh_attributes(
        &mut self,
        parent: u64,
        name: &OsStr,
        node: Child,
        attributes: u32,
    ) -> Result<()> {
        if node.attributes != attributes {
            let raw = filename_key(name);
            self.upsert_live_node(node.id, parent, name, &raw, attributes)?;
            self.changed = true;
        }
        Ok(())
    }

    pub(super) fn closest_parent_db(&mut self, scope: &Scope, path: &Path) -> Result<(u64, PathBuf)> {
        let mut id = ROOT_ID;
        let mut current = scope.root.root.clone();
        let Ok(relative) = path.strip_prefix(&current) else {
            return Ok((id, current));
        };
        for part in relative.components() {
            let name = part.as_os_str();
            let candidate = current.join(name);
            let Some(child) = self.child(id, name)? else {
                break;
            };
            if !physical_directory(child.attributes) || scope.excluded(&candidate) {
                break;
            }
            id = child.id;
            current = candidate;
        }
        Ok((id, current))
    }

    fn closest_parent(&mut self, scope: &Scope, path: &Path) -> Result<(u64, PathBuf)> {
        let mut id = ROOT_ID;
        let mut current = scope.root.root.clone();
        let relative = path.strip_prefix(&current)?;
        for part in relative.components() {
            let name = part.as_os_str();
            let candidate = current.join(name);
            let Some(child) = self.child(id, name)? else {
                break;
            };
            if !physical_directory(child.attributes) || scope.excluded(&candidate) {
                break;
            }
            if !fs::symlink_metadata(&candidate)
                .is_ok_and(|m| physical_directory(m.file_attributes()))
            {
                break;
            }
            id = child.id;
            current = candidate;
        }
        Ok((id, current))
    }

    pub(super) fn walk(
        &mut self,
        scope: &Scope,
        shared: &Shared,
        id: u64,
        path: &Path,
        deep: bool,
        moved: &BTreeSet<String>,
        mut progress: Option<&mut ScanProgress<'_>>,
        expected: Option<FileId>,
    ) -> Result<(u64, Option<FileId>)> {
        let mut skipped = 0;
        let mut budget = if expected.is_some() { JOURNAL_WALK_CACHE_BYTES } else { WALK_CACHE_BYTES };
        let mut buffers = Buffers::new(deep || expected.is_some());
        let mut root = match Frame::open(scope, id, path, deep, true, &mut buffers) {
            Ok(frame) => frame,
            Err(error) if id != ROOT_ID && unavailable_directory(&error) => {
                // An incremental repair may begin at a directory a full
                // walk would have skipped and pruned from its parent's view.
                self.prune(id, true, shared)?;
                return Ok((1, None));
            }
            Err(error) => return Err(at_path("Could not enumerate index directory", path, error)),
        };
        let observed = expected.filter(|id| root.entries.identity() == Some(*id));
        self.cache_frame(&mut root, &mut budget)?;
        let mut stack = vec![root];
        while let Some(frame) = stack.last_mut() {
            shared.checkpoint()?;
            let Some(entry) = frame.entries.next() else {
                if self.recovery_catalog.is_none() {
                    if frame.complete {
                        self.prune_frame(frame, shared)?;
                    }
                    if let Some(cache) = frame.cache.take() {
                        budget += cache.bytes;
                    } else if let Some(reconcile) = &mut self.reconcile {
                        // Keep only the marks for directories still on the DFS stack.
                        reconcile.finish_directory.execute([frame.id as i64])?;
                    }
                }
                stack.pop().unwrap().entries.close(&mut buffers);
                continue;
            };
            if let Some(progress) = &mut progress {
                progress.visit(skipped);
            }
            let Ok(entry) = entry else {
                frame.complete = false;
                self.incomplete = true;
                skipped += 1;
                continue;
            };
            let (name, attributes) = entry.into_parts();
            let path = frame.check_exclusions.then(|| frame.path.join(&name));
            if path.as_ref().is_some_and(|path| scope.excluded(path)) {
                continue;
            }
            let Ok(attributes) = attributes else {
                frame.complete = false;
                self.incomplete = true;
                skipped += 1;
                continue;
            };
            if validate_name(&name).is_err() {
                continue;
            }
            let (id, new_branch) =
                self.observe(frame.id, &name, attributes, shared, frame.cache.as_mut())?;
            if self.recovery_catalog.is_none() && frame.cache.is_none()
                && let Some(reconcile) = &mut self.reconcile
            {
                reconcile.seen.execute(params![frame.id as i64, id as i64])?;
            }
            if !physical_directory(attributes) {
                continue;
            }
            let path = path.unwrap_or_else(|| frame.path.join(&name));
            let follow =
                frame.deep || new_branch || !moved.is_empty() && moved.contains(&key(&path));
            if follow {
                match Frame::open(scope, id, &path, true, frame.check_exclusions, &mut buffers) {
                    Ok(mut child) => {
                        self.cache_frame(&mut child, &mut budget)?;
                        stack.push(child);
                    }
                    Err(error) => {
                        skipped += 1;
                        if unavailable_directory(&error) {
                            if self.recovery_catalog.is_none() {
                                self.prune(id, true, shared)?;
                            }
                        } else {
                            self.incomplete = true;
                        }
                    }
                }
            }
        }
        Ok((skipped, observed.filter(|_| skipped == 0)))
    }

    fn cache_frame(&mut self, frame: &mut Frame, budget: &mut usize) -> Result<()> {
        if self.recovery_catalog.is_none()
            && let (Some(reconcile), Some(packed)) = (&mut self.reconcile, &mut self.packed_lookup)
            && let Some(cache) = reconcile.cache(frame.id, *budget, packed, &self.tombstones, &self.hidden_packed)?
        {
            *budget -= cache.bytes;
            frame.cache = Some(cache);
        }
        Ok(())
    }

    fn prune_frame(&mut self, frame: &Frame, shared: &Shared) -> Result<()> {
        let Some(cache) = &frame.cache else {
            return self.prune(frame.id, false, shared);
        };
        let missing = cache
            .children
            .iter()
            .filter(|child| !child.seen)
            .map(|child| (child.node.id, child.node.attributes))
            .collect::<Vec<_>>();
        if missing.is_empty() {
            return Ok(());
        }
        self.prune_subtree(missing, shared)
    }

    fn collect_direct_children(
        &mut self,
        parent: u64,
        filter_unseen: bool,
    ) -> Result<Vec<(u64, u32)>> {
        let mut children = Vec::new();
        let mut seen_ids = HashSet::new();
        if let Some(reconcile) = &mut self.reconcile {
            let mut rows = reconcile.live_children.query([parent as i64])?;
            while let Some(row) = rows.next()? {
                let id = row.get::<_, i64>(1)? as u64;
                if self.tombstones.contains(&id) {
                    continue;
                }
                let attrs: u32 = row.get(2)?;
                seen_ids.insert(id);
                if !filter_unseen
                    || !reconcile
                        .is_seen
                        .exists(params![parent as i64, id as i64])?
                {
                    children.push((id, attrs));
                }
            }
        }
        if let Some(packed) = &mut self.packed_lookup {
            let mut packed_children = Vec::new();
            packed.visit_children(parent, &self.hidden_packed, |_, id, attrs| {
                if !seen_ids.contains(&id) {
                    packed_children.push((id, attrs));
                }
                Ok(true)
            })?;
            if filter_unseen {
                if let Some(reconcile) = &mut self.reconcile {
                    for (id, attrs) in packed_children {
                        if !reconcile
                            .is_seen
                            .exists(params![parent as i64, id as i64])?
                        {
                            children.push((id, attrs));
                        }
                    }
                }
            } else {
                children.extend(packed_children);
            }
        }
        Ok(children)
    }

    /// Delete the entries a scan proved absent and their unreachable subtrees.
    pub(super) fn prune(&mut self, id: u64, all_children: bool, shared: &Shared) -> Result<()> {
        if self.reconcile.is_none() {
            return Ok(());
        }
        let seeds = self.collect_direct_children(id, !all_children)?;
        if seeds.is_empty() {
            return Ok(());
        }
        self.prune_subtree(seeds, shared)
    }

    fn prune_subtree(&mut self, seeds: Vec<(u64, u32)>, shared: &Shared) -> Result<()> {
        let mut queue = VecDeque::from(seeds);
        let mut visited = HashSet::new();
        while let Some((id, attrs)) = queue.pop_front() {
            shared.checkpoint()?;
            if !visited.insert(id) {
                continue;
            }
            if attrs & DIRECTORY != 0 {
                let children = self.collect_direct_children(id, false)?;
                queue.extend(children);
            }
            self.delete_single_node(id)?;
        }
        Ok(())
    }

    /// Remove an already-enumerated set of absent node IDs (used by layout recovery).
    pub(super) fn remove_missing_ids(&mut self, ids: Vec<u64>, shared: &Shared) -> Result<()> {
        for (idx, id) in ids.into_iter().enumerate() {
            if idx.is_multiple_of(1024) {
                shared.checkpoint()?;
            }
            self.delete_single_node(id)?;
        }
        Ok(())
    }
}

struct Frame {
    id: u64,
    path: PathBuf,
    entries: Listing,
    deep: bool,
    complete: bool,
    check_exclusions: bool,
    cache: Option<ChildCache>,
}

fn ordinary_file(attributes: u32) -> bool {
    attributes & (DIRECTORY | REPARSE_POINT) == 0
}

fn unavailable_directory(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
    )
}

impl Frame {
    fn open(
        scope: &Scope,
        id: u64,
        path: &Path,
        deep: bool,
        parent_has_exclusions: bool,
        buffers: &mut Buffers,
    ) -> io::Result<Self> {
        Ok(Self {
            id,
            path: path.to_path_buf(),
            entries: Listing::open(path, buffers)?,
            deep,
            complete: true,
            check_exclusions: parent_has_exclusions && scope.excludes_below(path),
            cache: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn stopped_rebuild_skips_retiring_an_old_cache() {
        let fixture = crate::native_filename_index::live::tests::Fixture::new();
        let root = fixture.root("upgrade");
        let scope = Scope::new(root.clone(), &HashSet::new()).unwrap();
        let directory = scope.inspect_root().unwrap();
        crate::native_filename_index::live::tests::legacy_cache(
            &root, directory, COMPACT_V6_LIVE_FORMAT_VERSION,
        );

        let shared = Shared {
            stop: AtomicBool::new(true),
            state: Mutex::new(Vec::new()),
            wake: Condvar::new(),
        };
        assert!(writer_connection(&scope, directory, &shared).is_err());
        let reader = Snapshot::open(&root.storage).unwrap();
        assert_eq!(store_format(&reader.0).unwrap().1, COMPACT_V6_LIVE_FORMAT_VERSION);
        assert_eq!(reader.search("旧缓存", 20).unwrap().len(), 1);
    }

    #[test]
    fn compact_child_index_distinguishes_collisions_and_rejects_exact_duplicates() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema_v7.sql")).unwrap();
        prepare_reconciliation(&db).unwrap();
        let name = b"costarring.txt";
        let other = b"liquid.txt";
        assert_eq!(name_hash(name), name_hash(other));
        let mut builder = packed::PackedBuilder::new(&db);
        let dir_id = builder.add(1, name, DIRECTORY).unwrap();
        builder.add(1, other, 0).unwrap();
        builder.add(dir_id, other, 0).unwrap();
        builder.finish(|| Ok(())).unwrap();
        let mut writer = Writer::new(&db, false).unwrap();
        let dir_child = writer.child_encoded(1, name).unwrap().unwrap();
        assert_eq!(dir_child.attributes, DIRECTORY);
        assert!(writer.child_encoded(1, other).unwrap().is_some());
        assert!(writer.child_encoded(dir_child.id, other).unwrap().is_some());

        // Duplicate name under same parent must be rejected during packed build.
        let db_dup = Connection::open_in_memory().unwrap();
        db_dup.execute_batch(include_str!("schema_v7.sql")).unwrap();
        let mut dup = packed::PackedBuilder::new(&db_dup);
        dup.add(1, other, 0).unwrap();
        dup.add(1, other, 0).unwrap();
        assert!(dup.finish(|| Ok(())).is_err());
    }
}
