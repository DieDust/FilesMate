//! Real-time kernel-pushed NTFS USN journal watcher driven by either direct
//! elevated access or the read-only `FilesMateNtfsService`.
//!
//! Feeds incoming USN records straight into `LiveOverlay` in RAM (microsecond
//! latency, ZERO SQLite writes per change, ZERO `OpenFileById` syscalls via
//! `dir_frn_blocks`). Gracefully yields back to `ReadDirectoryChangesW` if
//! the service stops or is unavailable.

use super::{
    LiveJournalProgress, LiveJournalStage, LivePhase, NtfsIndexMode, Result, Scope, Shared,
    Snapshot, State,
    mft_baseline::{source_mode, whole_drive_letter},
    overlay::{HOT_DIR_WINDOW, REALTIME_USN_MASK, USN_REASON_FILE_CREATE},
    packed, physical_directory, store,
};
use fm_platform_windows::ntfs_service::{NtfsSource, UsnStreamBatch};
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const PROBE_RETRY_INTERVAL: Duration = Duration::from_secs(30);
const READ_WAIT_MS: u32 = 2_000;
const BURST_COALESCE_DELAY: Duration = Duration::from_millis(150);
const STARTUP_PROGRESS_MIN_BYTES: u64 = 64 * 1024;
const STARTUP_PROGRESS_INTERVAL: Duration = Duration::from_millis(50);
const INDEX_RETRY_DELAY: Duration = Duration::from_millis(500);
const MAX_CONSECUTIVE_INDEX_ERRORS: usize = 10;
const FRN_CACHE_LIMIT: usize = 1_024;
const CAPACITY_POLL_DIRTY_INTERVAL: Duration = Duration::from_secs(30);
const CAPACITY_POLL_IDLE_INTERVAL: Duration = Duration::from_secs(300);
const IDLE_CACHE_RELEASE: Duration = Duration::from_secs(20);
const IDLE_SNAPSHOT_CLOSE: Duration = Duration::from_secs(60);
const ERROR_JOURNAL_NOT_ACTIVE: i32 = 1179;
const ERROR_JOURNAL_ENTRY_DELETED: i32 = 1181;

#[derive(Debug, PartialEq, Eq)]
enum ApplyOutcome {
    Inactive,
    RetryNeeded,
    EmptyIdle,
    EmptyAdvanced { wake_writer: bool },
    Applied { applied: usize, wake_writer: bool },
}

/// Atomically pre-resolve every durable parent FRN required by `batch` BEFORE mutating
/// `LiveOverlay` or advancing `*next_usn`:
/// - Empty USN batches (`batch.records.is_empty()`) advance the in-memory cursor directly
///   without ever opening SQLite or resolving FRNs.
/// - Any `open_snapshot` or `resolve_missing` error returns `Err(...)` BEFORE touching
///   `LiveOverlay` and WITHOUT advancing `*next_usn`, eliminating partial-batch mutations
///   and silent cursor skipping on index read errors.
/// - If a concurrent `FlushOverlay` commits (`flush_generation` changes) between pre-resolve
///   and overlay apply, returns `ApplyOutcome::RetryNeeded` without mutation or cursor advance.
#[allow(clippy::too_many_arguments)]
fn apply_usn_batch_atomic<S>(
    index: usize,
    scope: &Scope,
    shared: &Shared,
    batch: &UsnStreamBatch,
    next_usn: &mut i64,
    now: Instant,
    reader_state: &mut Option<S>,
    frn_path_cache: &mut HashMap<u64, Option<PathBuf>>,
    cached_flush_gen: &mut u64,
    mut open_snapshot: impl FnMut(&Path) -> Result<S>,
    mut resolve_missing: impl FnMut(&S, &[u64]) -> Result<Vec<(u64, Option<PathBuf>)>>,
) -> Result<ApplyOutcome> {
    if batch.records.is_empty() {
        if batch.next_usn > *next_usn {
            let advance = batch.next_usn;
            let (active, wake_writer) = {
                let mut mailboxes = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                let mail = &mut mailboxes[index];
                if mail.overlay.active {
                    mail.overlay.advance_cursor_only(advance, now);
                    (true, mail.overlay.should_flush(now, mail.overlay_pressure))
                } else {
                    (false, false)
                }
            };
            if !active {
                return Ok(ApplyOutcome::Inactive);
            }
            *next_usn = advance;
            return Ok(ApplyOutcome::EmptyAdvanced { wake_writer });
        }
        return Ok(ApplyOutcome::EmptyIdle);
    }

    // Phase A (read-only lock, zero mutation):
    // 1. Defer the entire batch if a structural `in_flight_overlay` is currently committing!
    //    `take_flush()` already drained `live_dir_frns` before SQLite committed, so reading
    //    SQLite right now would return `Ok(None)` for newly created directories and lose files!
    // 2. Otherwise collect every durable parent FRN missing from RAM caches.
    enum PhaseA {
        Inactive,
        DeferForFlush,
        Ready { flush_gen: u64, missing: Vec<u64> },
    }
    let phase_a = {
        let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let mail = &state[index];
        if !mail.overlay.active {
            PhaseA::Inactive
        } else if mail
            .in_flight_overlay
            .as_ref()
            .is_some_and(|f| f.has_structural_changes())
        {
            PhaseA::DeferForFlush
        } else {
            let flush_gen = mail.overlay.flush_generation;
            let flush_invalidated = flush_gen != *cached_flush_gen;
            let mut batch_created_dirs = HashSet::new();
            let mut missing_set = HashSet::new();
            let mut missing = Vec::new();
            for rec in &batch.records {
                if rec.frn & 0x0000_ffff_ffff_ffff < 16 || rec.name.is_empty() {
                    continue;
                }
                let pfrn = rec.parent_frn;
                let known_in_ram = !flush_invalidated && frn_path_cache.contains_key(&pfrn)
                    || mail.overlay.live_dir_frns.contains_key(&pfrn)
                    || mail.overlay.deleted_dir_frns.contains(&pfrn)
                    || batch_created_dirs.contains(&pfrn);
                if !known_in_ram && missing_set.insert(pfrn) {
                    missing.push(pfrn);
                }
                if rec.reason & USN_REASON_FILE_CREATE != 0 && physical_directory(rec.attributes) {
                    batch_created_dirs.insert(rec.frn);
                }
            }
            PhaseA::Ready { flush_gen, missing }
        }
    };
    let (cur_flush_gen, missing_frns) = match phase_a {
        PhaseA::Inactive => return Ok(ApplyOutcome::Inactive),
        PhaseA::DeferForFlush => return Ok(ApplyOutcome::RetryNeeded),
        PhaseA::Ready { flush_gen, missing } => (flush_gen, missing),
    };
    if cur_flush_gen != *cached_flush_gen {
        frn_path_cache.clear();
        *reader_state = None;
        *cached_flush_gen = cur_flush_gen;
    }

    // Phase B (outside mutex): resolve ALL missing FRNs into `batch_resolved` BEFORE mutating
    // `LiveOverlay` or evicting `frn_path_cache`!
    // - Any open/read error aborts here cleanly with ZERO overlay mutations & ZERO cursor advance.
    // - Existing `frn_path_cache` entries judged as hits in Phase A remain intact through Phase C!
    let mut batch_resolved = HashMap::<u64, Option<PathBuf>>::new();
    if !missing_frns.is_empty() {
        if reader_state.is_none() {
            let opened = open_snapshot(&scope.root.storage)?;
            *reader_state = Some(opened);
        }
        let resolved = match resolve_missing(
            reader_state.as_ref().expect("reader_state opened"),
            &missing_frns,
        ) {
            Ok(pairs) => pairs,
            Err(err) => {
                // Drop possibly stale/broken reader so the retry reopens cleanly.
                *reader_state = None;
                return Err(err);
            }
        };
        for (frn, path) in resolved {
            batch_resolved.insert(frn, path);
        }
    }

    // Phase C (single atomic in-RAM mutation): apply records using pure in-memory lookups.
    let advance = batch.next_usn.max(*next_usn);
    let outcome = {
        let mut mailboxes = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let mail = &mut mailboxes[index];
        if !mail.overlay.active {
            ApplyOutcome::Inactive
        } else if mail.overlay.flush_generation != cur_flush_gen
            || mail
                .in_flight_overlay
                .as_ref()
                .is_some_and(|f| f.has_structural_changes())
        {
            // A structural overlay flush started or committed while we resolved outside the mutex:
            // retry cleanly once it commits, with ZERO partial mutation and ZERO cache pollution!
            ApplyOutcome::RetryNeeded
        } else {
            let stats = mail.overlay.apply_records(
                scope,
                &batch.records,
                advance,
                now,
                |frn| {
                    if let Some(found) = batch_resolved.get(&frn) {
                        return Ok(found.clone());
                    }
                    Ok(frn_path_cache.get(&frn).cloned().flatten())
                },
            )?;
            if stats.visible_changed {
                mail.revision = mail.revision.saturating_add(1);
            }
            if stats.muted_changed {
                mail.status.auto_muted_dirs = mail.overlay.auto_muted_dirs();
            }
            let wake_writer = mail.overlay.should_flush(now, mail.overlay_pressure);
            ApplyOutcome::Applied {
                applied: stats.applied,
                wake_writer,
            }
        }
    };
    if matches!(outcome, ApplyOutcome::Applied { .. }) {
        *next_usn = advance;
        // Evict/merge `frn_path_cache` ONLY AFTER the entire batch has been applied, so Phase-A
        // cache hits are never dropped mid-batch!
        if !batch_resolved.is_empty() {
            if frn_path_cache.len().saturating_add(batch_resolved.len()) > FRN_CACHE_LIMIT {
                frn_path_cache.clear();
            }
            for (frn, path) in batch_resolved.into_iter().take(FRN_CACHE_LIMIT) {
                frn_path_cache.insert(frn, path);
            }
        }
    }
    Ok(outcome)
}

fn open_reader_state(storage: &Path) -> Result<(Snapshot, State, HashSet<u64>)> {
    let snap = Snapshot::open(storage)?;
    let st = super::state(&snap.0)?;
    let tb = packed::load_tombstones(&snap.0)?;
    Ok((snap, st, tb))
}

fn resolve_frns_from_snapshot(
    reader: &(Snapshot, State, HashSet<u64>),
    missing: &[u64],
) -> Result<Vec<(u64, Option<PathBuf>)>> {
    let (snap, st, tb) = reader;
    let mut resolver = packed::DirFrnPathResolver::new(&snap.0, st, tb)?;
    let mut out = Vec::with_capacity(missing.len());
    for &frn in missing {
        out.push((frn, resolver.resolve_dir_path(frn)?));
    }
    Ok(out)
}

fn is_journal_gap(err: &io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        Some(ERROR_JOURNAL_NOT_ACTIVE | ERROR_JOURNAL_ENTRY_DELETED)
    )
}

struct StartupCatchup {
    start_usn: i64,
    target_usn: i64,
    active: bool,
    had_structural_changes: bool,
    last_progress_at: Instant,
}

impl StartupCatchup {
    fn new(start_usn: i64, target_usn: i64, now: Instant) -> Self {
        Self {
            start_usn,
            target_usn,
            active: target_usn > start_usn,
            had_structural_changes: false,
            last_progress_at: now,
        }
    }

    fn total_bytes(&self) -> u64 {
        self.target_usn.saturating_sub(self.start_usn).max(0) as u64
    }

    fn publish_initial_progress(&self, index: usize, shared: &Shared) {
        let total_bytes = self.total_bytes();
        if self.active && total_bytes >= STARTUP_PROGRESS_MIN_BYTES {
            shared.edit(|mailboxes| {
                mailboxes[index].status.journal_progress = Some(LiveJournalProgress {
                    stage: LiveJournalStage::ReadingJournal,
                    processed_bytes: 0,
                    total_bytes,
                });
            });
        }
    }

    /// Update startup catch-up state after advancing `next_usn`.
    /// Returns `true` if catch-up just finished and requested a one-shot startup flush.
    fn advance(&mut self, index: usize, shared: &Shared, next_usn: i64, now: Instant) -> bool {
        if !self.active {
            return false;
        }
        if next_usn >= self.target_usn {
            return self.finish(index, shared);
        }
        let total_bytes = self.total_bytes();
        if total_bytes >= STARTUP_PROGRESS_MIN_BYTES
            && now.saturating_duration_since(self.last_progress_at) >= STARTUP_PROGRESS_INTERVAL
        {
            self.last_progress_at = now;
            let processed_bytes = next_usn
                .saturating_sub(self.start_usn)
                .max(0) as u64;
            shared.edit(|mailboxes| {
                mailboxes[index].status.journal_progress = Some(LiveJournalProgress {
                    stage: LiveJournalStage::ReadingJournal,
                    processed_bytes: processed_bytes.min(total_bytes),
                    total_bytes,
                });
            });
        }
        false
    }

    /// Complete startup catch-up (either reached `target_usn` or journal returned empty idle).
    /// Clears progress UI and requests a single atomic startup flush if net structural changes
    /// remain after in-RAM ephemeral temp-file cancellation.
    fn finish(&mut self, index: usize, shared: &Shared) -> bool {
        if !self.active {
            return false;
        }
        self.active = false;
        let had_structural = self.had_structural_changes;
        shared.edit(|mailboxes| {
            let mail = &mut mailboxes[index];
            mail.status.journal_progress = None;
            mail.overlay.track_live_churn = true;
            let net_structural = mail.overlay.dirty_ops > 0
                || mail.overlay.rescan_overflow
                || (had_structural && !mail.overlay.rescan_dirs.is_empty());
            if net_structural && mail.overlay.last_flush_at.is_none() {
                mail.overlay.request_startup_flush();
                true
            } else {
                false
            }
        })
    }
}

fn wait_until_ready(shared: &Shared, index: usize) -> bool {
    let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    let deadline = Instant::now() + Duration::from_millis(250);
    while !shared.stopped() {
        let mail = &state[index];
        if mail.status.ready && !mail.rescan && mail.status.phase == LivePhase::Ready {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        state = shared
            .wake
            .wait_timeout(state, deadline - now)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    false
}

/// Run the real-time NTFS USN loop for one whole-drive local scope.
pub(super) fn run_drive_usn_watcher(index: usize, scope: &Scope, shared: &Shared) {
    if whole_drive_letter(scope).is_none() {
        return;
    }
    let mut upgraded_missing_frn = false;

    while !shared.stopped() {
        let Ok(mut source) = NtfsSource::open(&scope.root.root) else {
            mark_inactive(shared, index);
            sleep_interruptible(shared, PROBE_RETRY_INTERVAL);
            continue;
        };
        let mode = source_mode(&source);

        // Wait on the mailbox condvar until baseline snapshot is ready (wakes in < 1ms).
        if !wait_until_ready(shared, index) {
            continue;
        }

        // Open read-only Snapshot and verify saved USN cursor + dir_frn_blocks.
        let Ok(snapshot) = Snapshot::open(&scope.root.storage) else {
            sleep_interruptible(shared, Duration::from_secs(2));
            continue;
        };
        let Ok(saved_state) = super::state(&snapshot.0) else {
            sleep_interruptible(shared, Duration::from_secs(2));
            continue;
        };
        let Some(durable_cursor) = store::saved_cursor(&saved_state) else {
            if !upgraded_missing_frn {
                upgraded_missing_frn = true;
                request_mft_rebuild(shared, index);
            }
            sleep_interruptible(shared, Duration::from_secs(2));
            continue;
        };
        let tombstones = match packed::load_tombstones(&snapshot.0) {
            Ok(t) => t,
            Err(_) => {
                sleep_interruptible(shared, Duration::from_secs(2));
                continue;
            }
        };
        let has_frn_map = packed::DirFrnPathResolver::new(&snapshot.0, &saved_state, &tombstones)
            .map(|r| r.has_frn_index())
            .unwrap_or(false);
        if !has_frn_map {
            // Existing v7 snapshot was built via ReadDir without dir_frn_blocks.
            // Upgrade once via fast ~5s MFT build so real-time USN needs 0 OpenFileById!
            if !upgraded_missing_frn {
                upgraded_missing_frn = true;
                request_mft_rebuild(shared, index);
            }
            sleep_interruptible(shared, Duration::from_secs(2));
            continue;
        }
        upgraded_missing_frn = false;

        // Validate that the live NTFS journal matches the saved cursor before activating.
        let vol_info = match source.query_volume() {
            Ok(info) => info,
            Err(_) => {
                mark_inactive(shared, index);
                sleep_interruptible(shared, PROBE_RETRY_INTERVAL);
                continue;
            }
        };
        if vol_info.volume.serial != durable_cursor.volume.serial
            || vol_info.journal.id != durable_cursor.journal_id
            || durable_cursor.next_usn < vol_info.journal.lowest_valid
        {
            request_mft_rebuild(shared, index);
            sleep_interruptible(shared, Duration::from_secs(2));
            continue;
        }

        // Activate real-time overlay mode and re-queue any persisted pending rescan dirs!
        let persisted_rescans = store::saved_pending_rescan_dirs(&saved_state);
        let activate_now = Instant::now();
        let (mut next_usn, mut cached_flush_gen) = shared.edit(|mailboxes| {
            let mail = &mut mailboxes[index];
            mail.overlay.activate(durable_cursor.clone());
            for dir in persisted_rescans {
                if dir.starts_with(&scope.root.root) && !scope.excluded(&dir) {
                    mail.overlay.queue_rescan_dir(scope, dir, 0, activate_now);
                }
            }
            mail.status.ntfs_mode = mode;
            mail.watching = Some(true);
            mail.status.watching = true;
            if mail.status.detail.as_deref()
                == Some("Change notifications are unavailable. The source is checked periodically.")
            {
                mail.status.detail = None;
            }
            let usn = mail
                .overlay
                .memory_cursor
                .as_ref()
                .map_or(durable_cursor.next_usn, |c| c.next_usn);
            mail.overlay.track_live_churn = usn >= vol_info.journal.next;
            mail.status.auto_muted_dirs = mail.overlay.auto_muted_dirs();
            (usn, mail.overlay.flush_generation)
        });

        // Drain any offline USN backlog back-to-back with `wait_ms = 0` and ZERO coalescing
        // sleep before entering blocking real-time watch mode.
        let mut catchup = StartupCatchup::new(next_usn, vol_info.journal.next, activate_now);
        catchup.publish_initial_progress(index, shared);

        let mut reader_state = Some((snapshot, saved_state, tombstones));
        let mut frn_path_cache: HashMap<u64, Option<PathBuf>> = HashMap::with_capacity(128);
        let mut last_activity = Instant::now();
        let mut next_capacity_check = activate_now + CAPACITY_POLL_IDLE_INTERVAL;
        let mut next_muted_check = activate_now + HOT_DIR_WINDOW;
        let mut cache_released = false;
        let mut consecutive_index_errors = 0usize;

        while !shared.stopped() {
            let rescan_requested = {
                let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                let mail = &state[index];
                mail.rescan || !mail.overlay.active
            };
            if rescan_requested {
                break;
            }

            // During startup catch-up, drain buffered offline pages immediately (`wait_ms = 0`,
            // no 150ms sleep). Once at the live head, block in the kernel (`wait_ms = READ_WAIT_MS`).
            let wait_ms = if catchup.active { 0 } else { READ_WAIT_MS };
            let read_res = source.read_usn(
                durable_cursor.journal_id,
                next_usn,
                REALTIME_USN_MASK,
                wait_ms,
                None,
            );
            match read_res {
                Ok(batch) => {
                    let now = Instant::now();
                    match apply_usn_batch_atomic(
                        index,
                        scope,
                        shared,
                        &batch,
                        &mut next_usn,
                        now,
                        &mut reader_state,
                        &mut frn_path_cache,
                        &mut cached_flush_gen,
                        open_reader_state,
                        resolve_frns_from_snapshot,
                    ) {
                        Ok(ApplyOutcome::Inactive) => break,
                        Ok(ApplyOutcome::RetryNeeded) => {
                            // Structural flush in flight or just committed; wait briefly and retry
                            // the exact same `next_usn` batch once the transaction finishes!
                            sleep_interruptible(shared, Duration::from_millis(25));
                            continue;
                        }
                        Ok(ApplyOutcome::Applied { applied, wake_writer }) => {
                            consecutive_index_errors = 0;
                            last_activity = now;
                            cache_released = false;
                            if catchup.active && applied > 0 {
                                catchup.had_structural_changes = true;
                            }
                            let startup_flush = catchup.advance(index, shared, next_usn, now);
                            if wake_writer || startup_flush {
                                shared.wake.notify_all();
                            }
                            if !catchup.active {
                                sleep_interruptible(shared, BURST_COALESCE_DELAY);
                            }
                        }
                        Ok(ApplyOutcome::EmptyAdvanced { wake_writer }) => {
                            consecutive_index_errors = 0;
                            let startup_flush = catchup.advance(index, shared, next_usn, now);
                            if wake_writer || startup_flush {
                                shared.wake.notify_all();
                            }
                            if !catchup.active {
                                if reader_state.is_some()
                                    && now.duration_since(last_activity) >= IDLE_SNAPSHOT_CLOSE
                                {
                                    reader_state = None;
                                    frn_path_cache.clear();
                                    frn_path_cache.shrink_to_fit();
                                    cache_released = true;
                                } else if !cache_released
                                    && now.duration_since(last_activity) >= IDLE_CACHE_RELEASE
                                {
                                    if let Some((snap, _, _)) = &reader_state {
                                        let _ = snap.release_read_cache();
                                    }
                                    cache_released = true;
                                }
                                sleep_interruptible(shared, BURST_COALESCE_DELAY);
                            }
                        }
                        Ok(ApplyOutcome::EmptyIdle) => {
                            consecutive_index_errors = 0;
                            if catchup.finish(index, shared) {
                                shared.wake.notify_all();
                            }
                            if reader_state.is_some()
                                && now.duration_since(last_activity) >= IDLE_SNAPSHOT_CLOSE
                            {
                                reader_state = None;
                                frn_path_cache.clear();
                                frn_path_cache.shrink_to_fit();
                                cache_released = true;
                            } else if !cache_released
                                && now.duration_since(last_activity) >= IDLE_CACHE_RELEASE
                            {
                                if let Some((snap, _, _)) = &reader_state {
                                    let _ = snap.release_read_cache();
                                }
                                cache_released = true;
                            }
                        }
                        Err(_) => {
                            // Index open/read failed BEFORE mutating LiveOverlay or advancing
                            // `next_usn`: retry the EXACT SAME batch after a short backoff, or
                            // escalate to a clean MFT rebuild if the store remains unreadable.
                            consecutive_index_errors += 1;
                            if consecutive_index_errors >= MAX_CONSECUTIVE_INDEX_ERRORS {
                                request_mft_rebuild(shared, index);
                                break;
                            }
                            sleep_interruptible(shared, INDEX_RETRY_DELAY);
                            continue;
                        }
                    }

                    // One quiet directory can resume while other directories keep the volume busy.
                    if !catchup.active && now >= next_muted_check {
                        next_muted_check = now + HOT_DIR_WINDOW;
                        let mut mailboxes = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                        let mail = &mut mailboxes[index];
                        if mail.overlay.heal_quiet_muted_dirs(scope, now) {
                            mail.status.auto_muted_dirs = mail.overlay.auto_muted_dirs();
                            shared.wake.notify_all();
                        }
                    }

                    // Check USN journal capacity pressure infrequently (30s when dirty, 5 min when clean)
                    // so completely idle systems perform virtually zero background RPCs.
                    if now >= next_capacity_check {
                        let is_dirty = {
                            let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                            state[index].overlay.is_dirty()
                        };
                        next_capacity_check = now
                            + if is_dirty {
                                CAPACITY_POLL_DIRTY_INTERVAL
                            } else {
                                CAPACITY_POLL_IDLE_INTERVAL
                            };
                        match source.query_volume() {
                            Ok(info) => {
                                if info.journal.id != durable_cursor.journal_id
                                    || next_usn < info.journal.lowest_valid
                                {
                                    request_mft_rebuild(shared, index);
                                    break;
                                }
                                let cap = info.capacity;
                                let near_limit = shared.edit(|mailboxes| {
                                    let mail = &mut mailboxes[index];
                                    let dur_usn = mail
                                        .overlay
                                        .durable_cursor
                                        .as_ref()
                                        .map_or(next_usn, |c| c.next_usn);
                                    let near = cap != 0
                                        && info.journal.next.saturating_sub(dur_usn) as u64
                                            >= cap / 2;
                                    mail.overlay_pressure = near;
                                    near
                                });
                                if near_limit {
                                    shared.wake.notify_all();
                                }
                            }
                            Err(err) if is_journal_gap(&err) => {
                                request_mft_rebuild(shared, index);
                                break;
                            }
                            Err(_) => {
                                mark_inactive(shared, index);
                                break;
                            }
                        }
                    }
                }
                Err(_) if shared.stopped() => {
                    break;
                }
                Err(err) if is_journal_gap(&err) => {
                    request_mft_rebuild(shared, index);
                    break;
                }
                Err(_) => {
                    mark_inactive(shared, index);
                    break;
                }
            }
        }
        if catchup.active {
            shared.edit(|mailboxes| {
                mailboxes[index].status.journal_progress = None;
            });
        }
        drop(reader_state);
        if !shared.stopped() {
            sleep_interruptible(shared, Duration::from_secs(2));
        }
    }
}

fn mark_inactive(shared: &Shared, index: usize) {
    shared.edit(|mailboxes| {
        let mail = &mut mailboxes[index];
        mail.status.journal_progress = None;
        if mail.overlay.active || mail.status.ntfs_mode != NtfsIndexMode::Standard {
            mail.overlay.active = false;
            mail.overlay_pressure = false;
            mail.status.ntfs_mode = NtfsIndexMode::Standard;
            mail.status.auto_muted_dirs.clear();
            mail.watching = None;
            mail.status.watching = false;
        }
    });
}

fn request_mft_rebuild(shared: &Shared, index: usize) {
    shared.edit(|mailboxes| {
        let mail = &mut mailboxes[index];
        mail.status.journal_progress = None;
        mail.status.auto_muted_dirs.clear();
        mail.overlay.reset();
        mail.overlay_pressure = false;
        mail.force_full = true;
        mail.require_rescan();
        mail.immediate = true;
    });
}

fn sleep_interruptible(shared: &Shared, duration: Duration) {
    let deadline = Instant::now() + duration;
    while !shared.stopped() {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let step = (deadline - now).min(Duration::from_millis(200));
        thread::park_timeout(step);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        native_filename_index::{LiveRoot, live::Mailbox},
        ntfs_backend::Cursor,
    };
    use fm_platform_windows::{ntfs::Volume, ntfs_service::UsnStreamRecord};
    use std::sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    fn test_scope() -> Scope {
        Scope::new(
            LiveRoot::local(PathBuf::from(r"C:\"), PathBuf::from(r"Z:\store"), Vec::new()),
            &HashSet::new(),
        )
        .unwrap()
    }

    fn test_cursor(usn: i64) -> Cursor {
        Cursor {
            volume: Volume {
                mount: PathBuf::from(r"C:\"),
                guid: r"\\?\Volume{00000000-0000-0000-0000-000000000001}\".into(),
                serial: 99,
                filesystem: "NTFS".into(),
            },
            journal_id: 555,
            next_usn: usn,
        }
    }

    fn test_shared(scope: &Scope, start_usn: i64) -> Shared {
        let mut mail = Mailbox::new(scope);
        mail.overlay.activate(test_cursor(start_usn));
        Shared {
            stop: AtomicBool::new(false),
            state: Mutex::new(vec![mail]),
            wake: Condvar::new(),
        }
    }

    #[test]
    fn empty_usn_batches_never_reopen_sqlite_and_index_errors_retry_same_batch_atomically() {
        let scope = test_scope();
        let shared = test_shared(&scope, 1000);
        let mut next_usn = 1000i64;
        let mut reader_state: Option<u32> = None;
        let mut frn_cache = HashMap::new();
        let mut flush_gen = 0u64;
        let now = Instant::now();

        // 1. Empty USN batches with advancing cursor must NEVER call open_snapshot or resolve_missing.
        let opens = AtomicUsize::new(0);
        let resolves = AtomicUsize::new(0);
        for step in 1..=50i64 {
            let empty_batch = UsnStreamBatch {
                next_usn: 1000 + step * 64,
                records: Vec::new(),
            };
            let outcome = apply_usn_batch_atomic(
                0,
                &scope,
                &shared,
                &empty_batch,
                &mut next_usn,
                now,
                &mut reader_state,
                &mut frn_cache,
                &mut flush_gen,
                |_| {
                    opens.fetch_add(1, Ordering::SeqCst);
                    Ok(1u32)
                },
                |_, _| {
                    resolves.fetch_add(1, Ordering::SeqCst);
                    Ok(Vec::new())
                },
            )
            .unwrap();
            assert_eq!(outcome, ApplyOutcome::EmptyAdvanced { wake_writer: false });
            assert_eq!(next_usn, 1000 + step * 64);
        }
        assert_eq!(opens.load(Ordering::SeqCst), 0, "empty USN batches must not reopen SQLite");
        assert_eq!(resolves.load(Ordering::SeqCst), 0);
        assert!(reader_state.is_none());

        // 2. Snapshot open failure on non-empty batch must NOT advance `next_usn` or mutate overlay!
        let dir_a = 0x100u64;
        let dir_b = 0x200u64;
        let batch = UsnStreamBatch {
            next_usn: next_usn + 512,
            records: vec![
                UsnStreamRecord {
                    frn: 0x1001,
                    parent_frn: dir_a,
                    usn: next_usn + 64,
                    reason: USN_REASON_FILE_CREATE,
                    attributes: 0x20,
                    name: b"alpha.txt".to_vec(),
                },
                UsnStreamRecord {
                    frn: 0x1002,
                    parent_frn: dir_b,
                    usn: next_usn + 128,
                    reason: USN_REASON_FILE_CREATE,
                    attributes: 0x20,
                    name: b"beta.txt".to_vec(),
                },
            ],
        };
        let usn_before_err = next_usn;
        let err_res = apply_usn_batch_atomic(
            0,
            &scope,
            &shared,
            &batch,
            &mut next_usn,
            now,
            &mut reader_state,
            &mut frn_cache,
            &mut flush_gen,
            |_| Err("simulated SQLite open busy".into()),
            |_, _| Ok(Vec::new()),
        );
        assert!(err_res.is_err());
        assert_eq!(next_usn, usn_before_err, "next_usn must NOT advance when Snapshot::open fails");
        {
            let guard = shared.state.lock().unwrap();
            assert!(guard[0].overlay.paths.is_empty(), "overlay must have ZERO partial mutations");
            assert_eq!(guard[0].revision, 0);
        }

        // 3. Mid-batch resolver failure (succeeds opening snapshot, fails resolving dir_b) must
        //    also leave ZERO partial-batch mutations, drop broken reader_state, and keep next_usn!
        let mid_err = apply_usn_batch_atomic(
            0,
            &scope,
            &shared,
            &batch,
            &mut next_usn,
            now,
            &mut reader_state,
            &mut frn_cache,
            &mut flush_gen,
            |_| Ok(2u32),
            |_, missing| {
                assert_eq!(missing.len(), 2);
                Err("simulated mid-batch SQLite read error".into())
            },
        );
        assert!(mid_err.is_err());
        assert!(reader_state.is_none(), "broken reader_state must be dropped for clean retry");
        assert_eq!(next_usn, usn_before_err, "next_usn must NOT advance on mid-batch resolve error");
        assert!(frn_cache.is_empty(), "failed pre-resolve must not pollute frn_cache");
        {
            let guard = shared.state.lock().unwrap();
            assert!(guard[0].overlay.paths.is_empty(), "no half-batch apply allowed");
            assert_eq!(guard[0].revision, 0);
        }

        // 4. Retrying the exact same batch once SQLite is readable applies BOTH records atomically!
        let ok_res = apply_usn_batch_atomic(
            0,
            &scope,
            &shared,
            &batch,
            &mut next_usn,
            now,
            &mut reader_state,
            &mut frn_cache,
            &mut flush_gen,
            |_| Ok(3u32),
            |_, missing| {
                let mut pairs = Vec::new();
                for &frn in missing {
                    let p = match frn {
                        0x100 => Some(PathBuf::from(r"C:\DirA")),
                        0x200 => Some(PathBuf::from(r"C:\DirB")),
                        _ => None,
                    };
                    pairs.push((frn, p));
                }
                Ok(pairs)
            },
        )
        .unwrap();
        assert_eq!(ok_res, ApplyOutcome::Applied { applied: 2, wake_writer: false });
        assert_eq!(next_usn, batch.next_usn);
        {
            let guard = shared.state.lock().unwrap();
            assert!(guard[0].overlay.paths.contains_key(Path::new(r"C:\DirA\alpha.txt")));
            assert!(guard[0].overlay.paths.contains_key(Path::new(r"C:\DirB\beta.txt")));
            assert_eq!(guard[0].revision, 1);
        }

        // 5. Concurrent structural flush changing `flush_generation` mid-batch returns RetryNeeded
        //    without mutating overlay or advancing next_usn!
        let batch2 = UsnStreamBatch {
            next_usn: next_usn + 256,
            records: vec![UsnStreamRecord {
                frn: 0x1003,
                parent_frn: 0x300,
                usn: next_usn + 64,
                reason: USN_REASON_FILE_CREATE,
                attributes: 0x20,
                name: b"gamma.txt".to_vec(),
            }],
        };
        let usn_before_race = next_usn;
        let race_res = apply_usn_batch_atomic(
            0,
            &scope,
            &shared,
            &batch2,
            &mut next_usn,
            now,
            &mut reader_state,
            &mut frn_cache,
            &mut flush_gen,
            |_| Ok(4u32),
            |_, _| {
                // Simulate concurrent structural flush committing while resolving outside mutex!
                shared.state.lock().unwrap()[0]
                    .overlay
                    .commit_flush(test_cursor(usn_before_race), now, true);
                Ok(vec![(0x300, Some(PathBuf::from(r"C:\DirC")))])
            },
        )
        .unwrap();
        assert_eq!(race_res, ApplyOutcome::RetryNeeded);
        assert_eq!(next_usn, usn_before_race);
        assert!(!shared.state.lock().unwrap()[0].overlay.paths.contains_key(Path::new(r"C:\DirC\gamma.txt")));
    }

    #[test]
    fn structural_in_flight_overlay_defers_batch_until_commit_without_missing_new_dir_children() {
        use std::sync::Arc;

        let scope = test_scope();
        let shared = test_shared(&scope, 2000);
        let now = Instant::now();
        let new_dir_frn = 0x500u64;

        // 1. Create `C:\NewDir` in LiveOverlay, then start a structural flush:
        //    `take_flush()` drains `live_dir_frns` and places the flush in `in_flight_overlay`
        //    BEFORE SQLite commits!
        {
            let mut guard = shared.state.lock().unwrap();
            let mail = &mut guard[0];
            let root_frn = 5u64;
            mail.overlay
                .apply_records(
                    &scope,
                    &[UsnStreamRecord {
                        frn: new_dir_frn,
                        parent_frn: root_frn,
                        usn: 2064,
                        reason: USN_REASON_FILE_CREATE,
                        attributes: super::super::DIRECTORY,
                        name: b"NewDir".to_vec(),
                    }],
                    2100,
                    now,
                    |frn| Ok((frn == root_frn).then(|| PathBuf::from(r"C:\"))),
                )
                .unwrap();
            let flush = mail.overlay.take_flush().unwrap();
            assert!(flush.has_structural_changes());
            assert!(mail.overlay.live_dir_frns.is_empty());
            mail.in_flight_overlay = Some(Arc::new(flush));
        }

        // 2. While SQLite flush is still in flight, a USN record arrives for `NewDir\child.txt`!
        let mut next_usn = 2100i64;
        let mut reader_state: Option<u32> = None;
        let mut frn_cache = HashMap::new();
        let mut flush_gen = 0u64;
        let child_batch = UsnStreamBatch {
            next_usn: 2200,
            records: vec![UsnStreamRecord {
                frn: 0x501,
                parent_frn: new_dir_frn,
                usn: 2164,
                reason: USN_REASON_FILE_CREATE,
                attributes: 0x20,
                name: b"child.txt".to_vec(),
            }],
        };

        let opens = AtomicUsize::new(0);
        let resolves = AtomicUsize::new(0);
        let deferred = apply_usn_batch_atomic(
            0,
            &scope,
            &shared,
            &child_batch,
            &mut next_usn,
            now,
            &mut reader_state,
            &mut frn_cache,
            &mut flush_gen,
            |_| {
                opens.fetch_add(1, Ordering::SeqCst);
                Ok(1u32)
            },
            |_, _| {
                resolves.fetch_add(1, Ordering::SeqCst);
                Ok(vec![(new_dir_frn, None)])
            },
        )
        .unwrap();
        assert_eq!(deferred, ApplyOutcome::RetryNeeded);
        assert_eq!(next_usn, 2100, "cursor must stay at 2100 while structural flush is in flight");
        assert_eq!(opens.load(Ordering::SeqCst), 0, "must not query uncommitted SQLite snapshot");
        assert_eq!(resolves.load(Ordering::SeqCst), 0);
        assert!(frn_cache.is_empty(), "must not cache false None for in-flight directory FRN");

        // 3. Flush finishes committing to SQLite (`in_flight_overlay = None`, `flush_generation += 1`).
        {
            let mut guard = shared.state.lock().unwrap();
            let mail = &mut guard[0];
            let finished = mail.in_flight_overlay.take().unwrap();
            mail.overlay.commit_flush(finished.cursor.clone(), now, true);
        }

        // 4. Retrying the exact same batch now resolves `0x500 -> C:\NewDir` from committed SQLite
        //    and applies `C:\NewDir\child.txt` with ZERO lost entries!
        let applied = apply_usn_batch_atomic(
            0,
            &scope,
            &shared,
            &child_batch,
            &mut next_usn,
            now,
            &mut reader_state,
            &mut frn_cache,
            &mut flush_gen,
            |_| Ok(2u32),
            |_, missing| {
                assert_eq!(missing, &[new_dir_frn]);
                Ok(vec![(new_dir_frn, Some(PathBuf::from(r"C:\NewDir")))])
            },
        )
        .unwrap();
        assert_eq!(applied, ApplyOutcome::Applied { applied: 1, wake_writer: false });
        assert_eq!(next_usn, 2200);
        assert!(
            shared.state.lock().unwrap()[0]
                .overlay
                .paths
                .contains_key(Path::new(r"C:\NewDir\child.txt"))
        );
    }

    #[test]
    fn frn_cache_eviction_at_capacity_boundary_preserves_phase_a_hits_during_batch_apply() {
        let scope = test_scope();
        let shared = test_shared(&scope, 3000);
        let now = Instant::now();
        let mut next_usn = 3000i64;
        let mut reader_state: Option<u32> = Some(1u32);
        let mut flush_gen = 0u64;

        // Pre-fill `frn_cache` to EXACT capacity (`FRN_CACHE_LIMIT`), including `hit_frn`.
        let hit_frn = 0x1000u64;
        let miss_frn = 0x9999u64;
        let mut frn_cache = HashMap::with_capacity(FRN_CACHE_LIMIT);
        frn_cache.insert(hit_frn, Some(PathBuf::from(r"C:\HitDir")));
        for i in 1..FRN_CACHE_LIMIT {
            frn_cache.insert(0x2000 + i as u64, Some(PathBuf::from(format!(r"C:\Filler{i}"))));
        }
        assert_eq!(frn_cache.len(), FRN_CACHE_LIMIT);

        // Batch mixes ONE record under `hit_frn` (Phase-A cache hit) and ONE under `miss_frn`
        // (pushes cache over `FRN_CACHE_LIMIT`!). Eviction MUST occur AFTER Phase C apply!
        let batch = UsnStreamBatch {
            next_usn: 3256,
            records: vec![
                UsnStreamRecord {
                    frn: 0x1001,
                    parent_frn: hit_frn,
                    usn: 3064,
                    reason: USN_REASON_FILE_CREATE,
                    attributes: 0x20,
                    name: b"from-cache-hit.txt".to_vec(),
                },
                UsnStreamRecord {
                    frn: 0x1002,
                    parent_frn: miss_frn,
                    usn: 3128,
                    reason: USN_REASON_FILE_CREATE,
                    attributes: 0x20,
                    name: b"from-cache-miss.txt".to_vec(),
                },
            ],
        };
        let outcome = apply_usn_batch_atomic(
            0,
            &scope,
            &shared,
            &batch,
            &mut next_usn,
            now,
            &mut reader_state,
            &mut frn_cache,
            &mut flush_gen,
            |_| unreachable!("reader_state already open"),
            |_, missing| {
                assert_eq!(missing, &[miss_frn], "hit_frn must be served from frn_cache");
                Ok(vec![(miss_frn, Some(PathBuf::from(r"C:\MissDir")))])
            },
        )
        .unwrap();
        assert_eq!(outcome, ApplyOutcome::Applied { applied: 2, wake_writer: false });
        assert_eq!(next_usn, 3256);
        assert!(frn_cache.len() <= FRN_CACHE_LIMIT);
        let guard = shared.state.lock().unwrap();
        assert!(
            guard[0].overlay.paths.contains_key(Path::new(r"C:\HitDir\from-cache-hit.txt")),
            "Phase-A cache hit MUST NOT be dropped by capacity eviction!"
        );
        assert!(
            guard[0].overlay.paths.contains_key(Path::new(r"C:\MissDir\from-cache-miss.txt"))
        );
    }

    #[test]
    fn pending_rescan_dirs_persists_in_snapshot_state_json_across_restart() {
        let dir_a = PathBuf::from(r"C:\MovedIn\PendingA");
        let dir_b = PathBuf::from(r"C:\MovedIn\PendingB");
        let state = State {
            root: PathBuf::from(r"C:\"),
            root_id: 1,
            source: super::super::Source::Live {
                directory: fm_contracts::FileId { volume: 1, object: 5 },
                excluded: Vec::new(),
                journal_volume: None,
                network: false,
                last_synced_unix_ms: None,
                pending_rescan_dirs: vec![dir_a.clone(), dir_b.clone()],
            },
            checkpoint: Some(super::super::Checkpoint {
                journal_id: 77,
                next_usn: 4096,
            }),
            revision: 3,
            indexed_entries: Some(100),
        };
        let encoded = serde_json::to_string(&state).unwrap();
        let decoded: State = serde_json::from_str(&encoded).unwrap();
        assert_eq!(store::saved_pending_rescan_dirs(&decoded), vec![dir_a, dir_b]);

        // Legacy v9 JSON without `pending_rescan_dirs` must deserialize cleanly with empty Vec.
        let legacy_json = r#"{"root":"C:\\","root_id":1,"source":{"Live":{"directory":{"volume":1,"object":5},"excluded":[],"journal_volume":null,"network":false}},"checkpoint":null,"revision":1,"indexed_entries":10}"#;
        let legacy: State = serde_json::from_str(legacy_json).unwrap();
        assert!(store::saved_pending_rescan_dirs(&legacy).is_empty());
    }

    #[test]
    fn fresh_whole_drive_ntfs_watch_skip_initializes_watching_so_first_build_cannot_deadlock() {
        let scope = test_scope();
        let mut mail = Mailbox::new(&scope);
        let sched = super::super::ReconcileSchedule::new();
        let now = Instant::now();
        assert!(scope.is_whole_drive());
        assert!(!mail.status.ready);
        // Before `watch_roots` marks watching initialized, `wants_reconcile` waits for watcher init.
        assert!(!mail.wants_reconcile(false, &sched, now));
        // Once `watch_roots` skips ReadDirectoryChangesW for whole NTFS drives, it sets
        // `watching = Some(false)`, unblocking the initial MFT baseline build immediately.
        mail.watching = Some(false);
        assert!(mail.wants_reconcile(false, &sched, now));
    }

    #[test]
    fn fast_ntfs_startup_handoff_bypasses_slow_unprivileged_reconcile_and_drains_back_to_back() {
        let scope = test_scope();
        let mut mail = Mailbox::new(&scope);
        let sched = super::super::ReconcileSchedule::new();
        let now = Instant::now();

        // Simulate `collect_baselines` fast handoff for a reusable v9 MFT+USN volume.
        mail.bootstrap = super::super::Bootstrap::Complete;
        mail.status.ready = true;
        mail.rescan = false;
        mail.immediate = false;
        mail.status.scanning = false;
        mail.status.phase = LivePhase::Ready;
        mail.status.ntfs_mode = NtfsIndexMode::ServiceUsn;
        mail.watching = Some(true);
        mail.status.watching = true;
        assert!(
            !mail.wants_reconcile(false, &sched, now),
            "fast NTFS startup handoff MUST bypass unprivileged journal::Recovery"
        );

        // 1. Offline catch-up with ephemeral-only create+delete cancels in RAM -> ZERO flush!
        let shared = test_shared(&scope, 10_000);
        let mut catchup = StartupCatchup::new(10_000, 10_000 + 200_000, now);
        assert!(catchup.active);
        catchup.publish_initial_progress(0, &shared);
        {
            let guard = shared.state.lock().unwrap();
            let prog = guard[0].status.journal_progress.unwrap();
            assert_eq!(prog.stage, LiveJournalStage::ReadingJournal);
            assert_eq!(prog.total_bytes, 200_000);
        }

        let mut next_usn = 10_000i64;
        let mut reader_state: Option<u32> = Some(1);
        let mut frn_cache = HashMap::from([(0x100u64, Some(PathBuf::from(r"C:\Temp")))]);
        let mut flush_gen = 0u64;

        let ephemeral_batch = UsnStreamBatch {
            next_usn: 210_000,
            records: vec![
                UsnStreamRecord {
                    frn: 0x201,
                    parent_frn: 0x100,
                    usn: 10_100,
                    reason: USN_REASON_FILE_CREATE,
                    attributes: 0x20,
                    name: b"ephemeral_offline.tmp".to_vec(),
                },
                UsnStreamRecord {
                    frn: 0x201,
                    parent_frn: 0x100,
                    usn: 10_200,
                    reason: 0x0000_0200, // USN_REASON_FILE_DELETE
                    attributes: 0x20,
                    name: b"ephemeral_offline.tmp".to_vec(),
                },
            ],
        };
        let outcome = apply_usn_batch_atomic(
            0,
            &scope,
            &shared,
            &ephemeral_batch,
            &mut next_usn,
            now,
            &mut reader_state,
            &mut frn_cache,
            &mut flush_gen,
            |_| unreachable!(),
            |_, _| unreachable!(),
        )
        .unwrap();
        assert!(matches!(outcome, ApplyOutcome::Applied { applied: 2, wake_writer: false }));
        catchup.had_structural_changes = true;
        let flush_requested = catchup.advance(0, &shared, next_usn, now + Duration::from_millis(10));
        assert!(!catchup.active);
        assert!(!flush_requested, "ephemeral-only offline churn must NOT force SQLite flush");
        {
            let guard = shared.state.lock().unwrap();
            assert!(guard[0].status.journal_progress.is_none());
            assert!(!guard[0].overlay.should_flush(now, false));
        }

        // 2. Offline catch-up with real created file triggers ONE startup flush immediately!
        let shared2 = test_shared(&scope, 10_000);
        let mut catchup2 = StartupCatchup::new(10_000, 10_000 + 200_000, now);
        let mut next_usn2 = 10_000i64;
        let real_batch = UsnStreamBatch {
            next_usn: 210_000,
            records: vec![UsnStreamRecord {
                frn: 0x202,
                parent_frn: 0x100,
                usn: 50_000,
                reason: USN_REASON_FILE_CREATE,
                attributes: 0x20,
                name: b"offline_created.txt".to_vec(),
            }],
        };
        let outcome2 = apply_usn_batch_atomic(
            0,
            &scope,
            &shared2,
            &real_batch,
            &mut next_usn2,
            now,
            &mut reader_state,
            &mut frn_cache,
            &mut flush_gen,
            |_| unreachable!(),
            |_, _| unreachable!(),
        )
        .unwrap();
        assert!(matches!(outcome2, ApplyOutcome::Applied { applied: 1, wake_writer: false }));
        catchup2.had_structural_changes = true;
        let flush_requested2 = catchup2.advance(0, &shared2, next_usn2, now + Duration::from_millis(10));
        assert!(!catchup2.active);
        assert!(flush_requested2, "real offline changes must trigger one-shot startup flush");
        {
            let mut guard = shared2.state.lock().unwrap();
            assert!(guard[0].status.journal_progress.is_none());
            assert!(guard[0].overlay.is_urgent_flush(false));
            assert!(guard[0].overlay.should_flush(now, false));
            let flush = guard[0].overlay.take_flush().unwrap();
            assert!(flush.paths.contains_key(Path::new(r"C:\Temp\offline_created.txt")));
            // After taking the one-shot startup flush, flag is cleared.
            assert!(!guard[0].overlay.is_urgent_flush(false));
        }
    }
}
