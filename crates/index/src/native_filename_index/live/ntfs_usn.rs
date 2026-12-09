//! Real-time kernel-pushed NTFS USN journal watcher driven by either direct
//! elevated access or the read-only `FilesMateNtfsService`.
//!
//! Feeds incoming USN records straight into `LiveOverlay` in RAM (microsecond
//! latency, ZERO SQLite writes per change, ZERO `OpenFileById` syscalls via
//! `dir_frn_blocks`). Gracefully yields back to `ReadDirectoryChangesW` if
//! the service stops or is unavailable.

use super::{
    LivePhase, NtfsIndexMode, Result, Scope, Shared, Snapshot,
    mft_baseline::{source_mode, whole_drive_letter},
    overlay::REALTIME_USN_MASK,
    packed, store,
};
use fm_platform_windows::ntfs_service::NtfsSource;
use std::{
    io, thread,
    time::{Duration, Instant},
};

const PROBE_RETRY_INTERVAL: Duration = Duration::from_secs(30);
const READ_WAIT_MS: u32 = 1_500;
const CAPACITY_POLL_DIRTY_INTERVAL: Duration = Duration::from_secs(30);
const CAPACITY_POLL_IDLE_INTERVAL: Duration = Duration::from_secs(300);
const IDLE_CACHE_RELEASE: Duration = Duration::from_secs(20);
const IDLE_SNAPSHOT_CLOSE: Duration = Duration::from_secs(60);
const ERROR_JOURNAL_NOT_ACTIVE: i32 = 1179;
const ERROR_JOURNAL_ENTRY_DELETED: i32 = 1181;

fn is_journal_gap(err: &io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        Some(ERROR_JOURNAL_NOT_ACTIVE | ERROR_JOURNAL_ENTRY_DELETED)
    )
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

        // Wait until the baseline snapshot on disk is ready and not mid-rescan.
        let ready = {
            let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            let mail = &state[index];
            mail.status.ready && !mail.rescan && mail.status.phase == LivePhase::Ready
        };
        if !ready {
            sleep_interruptible(shared, Duration::from_millis(250));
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

        // Activate real-time overlay mode!
        let mut next_usn = shared.edit(|mailboxes| {
            let mail = &mut mailboxes[index];
            mail.overlay.activate(durable_cursor.clone());
            mail.status.ntfs_mode = mode;
            mail.watching = Some(true);
            mail.status.watching = true;
            mail.overlay
                .memory_cursor
                .as_ref()
                .map_or(durable_cursor.next_usn, |c| c.next_usn)
        });

        let mut loaded_rev = saved_state.revision;
        let mut reader_state = Some((snapshot, saved_state, tombstones));
        let mut last_activity = Instant::now();
        let mut next_capacity_check = Instant::now() + CAPACITY_POLL_IDLE_INTERVAL;
        let mut cache_released = false;

        while !shared.stopped() {
            let rescan_requested = {
                let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                let mail = &state[index];
                mail.rescan || !mail.overlay.active
            };
            if rescan_requested {
                break;
            }

            // Blocking kernel-pushed USN read (wakes in < 2ms on file change, 0% CPU idle).
            let read_res = source.read_usn(
                durable_cursor.journal_id,
                next_usn,
                REALTIME_USN_MASK,
                READ_WAIT_MS,
                None,
            );
            match read_res {
                Ok(batch) => {
                    let now = Instant::now();
                    if !batch.records.is_empty() || batch.next_usn > next_usn {
                        last_activity = now;
                        cache_released = false;
                        let current_disk_rev = reader_state
                            .as_ref()
                            .and_then(|(s, _, _)| s.revision().ok());
                        if current_disk_rev != Some(loaded_rev) || reader_state.is_none() {
                            if let Ok(snap) = Snapshot::open(&scope.root.storage)
                                && let Ok(st) = super::state(&snap.0)
                                && let Ok(tb) = packed::load_tombstones(&snap.0)
                            {
                                loaded_rev = st.revision;
                                reader_state = Some((snap, st, tb));
                            }
                        }

                        if let Some((snap, st, tb)) = &reader_state {
                            let advance = batch.next_usn.max(next_usn);
                            let apply_res = shared.edit(|mailboxes| -> Result<usize> {
                                let mail = &mut mailboxes[index];
                                if !mail.overlay.active {
                                    return Ok(0);
                                }
                                let mut resolver =
                                    packed::DirFrnPathResolver::new(&snap.0, st, tb)?;
                                let applied = mail.overlay.apply_records(
                                    scope,
                                    &batch.records,
                                    advance,
                                    now,
                                    |frn| resolver.resolve_dir_path(frn),
                                )?;
                                if applied > 0 {
                                    mail.revision = mail.revision.saturating_add(1);
                                }
                                Ok(applied)
                            });
                            if apply_res.is_ok() {
                                next_usn = advance;
                            }
                        }
                    } else if reader_state.is_some()
                        && now.duration_since(last_activity) >= IDLE_SNAPSHOT_CLOSE
                    {
                        // Drop idle SQLite reader completely after 60s of zero USN traffic
                        // so zero file handles or page caches stay resident while idle.
                        reader_state = None;
                        cache_released = true;
                    } else if !cache_released && now.duration_since(last_activity) >= IDLE_CACHE_RELEASE {
                        if let Some((snap, _, _)) = &reader_state {
                            let _ = snap.release_read_cache();
                        }
                        cache_released = true;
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
        drop(reader_state);
        if !shared.stopped() {
            sleep_interruptible(shared, Duration::from_secs(2));
        }
    }
}

fn mark_inactive(shared: &Shared, index: usize) {
    shared.edit(|mailboxes| {
        let mail = &mut mailboxes[index];
        if mail.overlay.active || mail.status.ntfs_mode != NtfsIndexMode::Standard {
            mail.overlay.active = false;
            mail.overlay_pressure = false;
            mail.status.ntfs_mode = NtfsIndexMode::Standard;
            mail.watching = None;
            mail.status.watching = false;
        }
    });
}

fn request_mft_rebuild(shared: &Shared, index: usize) {
    shared.edit(|mailboxes| {
        let mail = &mut mailboxes[index];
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
