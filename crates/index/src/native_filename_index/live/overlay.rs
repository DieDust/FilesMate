//! Everything-style in-memory live overlay for real-time NTFS USN journal changes.
//!
//! Keeps recent file creations, deletions, renames, attribute updates, and O(1)
//! directory moves in RAM so searches reflect changes within milliseconds with
//! ZERO SQLite writes. Dirty state is flushed lazily in one transaction (e.g.
//! every 30 minutes, on 16K+ changes, when the USN journal nears 50% retention,
//! or on clean shutdown).

use super::{DIRECTORY, PostingLayout, Result, Scope, physical_directory, validate_name};
use crate::ntfs_backend::Cursor;
use fm_platform_windows::ntfs_service::UsnStreamRecord;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub(super) const USN_REASON_FILE_CREATE: u32 = 0x0000_0100;
pub(super) const USN_REASON_FILE_DELETE: u32 = 0x0000_0200;
pub(super) const USN_REASON_RENAME_OLD_NAME: u32 = 0x0000_1000;
pub(super) const USN_REASON_RENAME_NEW_NAME: u32 = 0x0000_2000;
pub(super) const USN_REASON_HARD_LINK_CHANGE: u32 = 0x0001_0000;
pub(super) const USN_REASON_REPARSE_POINT_CHANGE: u32 = 0x0010_0000;

/// Pure structural reason mask excluding file-content writes (`DATA_OVERWRITE`/`DATA_EXTEND`)
/// and attribute/timestamp-only touches (`BASIC_INFO_CHANGE`), so busy browsers, games, logs,
/// and antivirus scans do NOT wake the USN loop or churn SQLite when no filename changed.
pub(super) const REALTIME_USN_MASK: u32 = USN_REASON_FILE_CREATE
    | USN_REASON_FILE_DELETE
    | USN_REASON_RENAME_OLD_NAME
    | USN_REASON_RENAME_NEW_NAME
    | USN_REASON_HARD_LINK_CHANGE
    | USN_REASON_REPARSE_POINT_CHANGE;

/// Flush to SQLite once distinct dirty overlay entries hit this threshold.
pub(super) const OVERLAY_FLUSH_MAX_OPS: usize = 16_384;
/// Flush to SQLite once estimated overlay RAM exceeds this cap.
pub(super) const OVERLAY_FLUSH_MAX_BYTES: usize = 8 * 1024 * 1024;
/// Maximum age of unpersisted changes before a lazy background flush (30 min).
pub(super) const OVERLAY_FLUSH_IDLE_INTERVAL: Duration = Duration::from_secs(30 * 60);
/// Maximum deferred USN distance (16 MiB) before persisting cursor + overlay.
pub(super) const OVERLAY_FLUSH_MAX_USN_DELTA: i64 = 16 * 1024 * 1024;
/// Minimum cooldown between consecutive overlay flushes to prevent disk-write storms.
pub(super) const OVERLAY_FLUSH_MIN_INTERVAL: Duration = Duration::from_secs(60);
/// Emergency cooldown when the NTFS USN journal nears retention capacity or cursor-only advance.
pub(super) const OVERLAY_FLUSH_EMERGENCY_INTERVAL: Duration = Duration::from_secs(10);
/// Debounce window before flushing directories moved in from excluded/unknown parents
/// (most short-lived temp/staging renames vanish within seconds and need zero disk I/O).
pub(super) const OVERLAY_RESCAN_DEBOUNCE: Duration = Duration::from_secs(60);
const MAX_RESCAN_DIRS: usize = 256;
const MAX_RESCAN_RETRIES: u8 = 3;
const MAX_PENDING_RENAMES: usize = 2_048;
/// Auto-mute detection thresholds for sustained high-churn leaf directories (e.g. screen
/// preview/device-output writers, continuous frame dumps, live telemetry folders):
/// - Must sustain >= 40 structural USN events per 10s window for 6 consecutive windows (60s),
///   avoiding false positives from brief installs, builds, or archive extractions.
/// - Automatically heals and reconciles once quiet for 5 minutes.
pub(super) const HOT_DIR_WINDOW: Duration = Duration::from_secs(10);
pub(super) const HOT_DIR_WINDOW_EVENTS: u32 = 40;
pub(super) const HOT_DIR_STREAK: u8 = 6;
pub(super) const HOT_DIR_COOLDOWN: Duration = Duration::from_secs(5 * 60);
const MAX_HOT_TRACKERS: usize = 128;
const MAX_AUTO_MUTED_DIRS: usize = 32;

#[derive(Clone, Debug)]
struct HotDirTracker {
    window_start: Instant,
    events_in_window: u32,
    consecutive_hot_windows: u8,
    last_seen: Instant,
}

#[derive(Clone, Debug)]
struct MutedDir {
    path: PathBuf,
    last_event_at: Instant,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ApplyStats {
    pub applied: usize,
    pub visible_changed: bool,
    pub muted_changed: bool,
}

#[derive(Clone, Debug)]
pub(super) enum OverlayOp {
    Upsert {
        frn: u64,
        attributes: u32,
        is_dir: bool,
        /// True when freshly created (`FILE_CREATE`) since the last flush without an earlier
        /// delete at this path in the same overlay. If deleted before flush, the entry never
        /// existed in SQLite and is canceled completely in RAM (zero SQLite work).
        created_in_overlay: bool,
    },
    Delete {
        frn: u64,
        is_dir: bool,
    },
}

impl OverlayOp {
    pub(super) fn is_present(&self) -> bool {
        matches!(self, Self::Upsert { .. })
    }
}

#[derive(Clone, Debug)]
pub(super) struct DirMove {
    pub from: PathBuf,
    pub to: PathBuf,
    pub frn: u64,
    pub attributes: u32,
}

#[derive(Clone, Debug)]
struct PendingRename {
    old_path: Option<PathBuf>,
    is_dir: bool,
    was_created_in_overlay: bool,
}

/// Snapshot of accumulated overlay changes ready to commit in one SQLite write transaction.
#[derive(Clone, Debug)]
pub(super) struct OverlayFlush {
    pub paths: BTreeMap<PathBuf, OverlayOp>,
    pub moved_dirs: Vec<DirMove>,
    /// Directories moved into scope from excluded/unknown parents `(path, retry_attempt)`.
    pub rescan_dirs: Vec<(PathBuf, u8)>,
    /// Directories whose skipped file changes must be repaired after restart.
    pub deferred_muted_dirs: Vec<PathBuf>,
    /// True when rescan directories overflowed bounded tracking or exhausted retries and require
    /// a clean MFT+USN rescan rather than silently dropping any directory.
    pub rescan_overflow: bool,
    pub new_dir_frns: Vec<(u64, PathBuf)>,
    pub deleted_dir_frns: Vec<u64>,
    pub cursor: Cursor,
}

impl OverlayFlush {
    pub(super) fn has_structural_changes(&self) -> bool {
        !self.paths.is_empty()
            || !self.moved_dirs.is_empty()
            || !self.rescan_dirs.is_empty()
            || self.rescan_overflow
            || !self.new_dir_frns.is_empty()
            || !self.deleted_dir_frns.is_empty()
    }
}

/// In-memory real-time USN overlay for one NTFS volume.
#[derive(Default)]
pub(super) struct LiveOverlay {
    /// Whether this source is currently driven by privileged/service real-time USN.
    pub active: bool,
    /// Unflushed file/directory upserts & tombstones (visible immediately to search).
    pub paths: BTreeMap<PathBuf, OverlayOp>,
    /// Ordered O(1) directory moves `(from -> to)` not yet flushed to SQLite.
    pub moved_dirs: Vec<DirMove>,
    /// Directories moved into scope from excluded/unknown parents -> retry attempt count.
    pub rescan_dirs: BTreeMap<PathBuf, u8>,
    /// True when rescan tracking exceeded bounded capacity even after parent rollup or exhausted
    /// retries; forces a full MFT catch-up on flush so no directory is ever silently dropped.
    pub rescan_overflow: bool,
    /// Earliest timestamp a pending `rescan_dirs` entry was queued (debounced before flush).
    pub rescan_dir_since: Option<Instant>,
    /// Newly created or renamed directory FRNs -> current live path (checked before SQLite FRN table).
    pub live_dir_frns: HashMap<u64, PathBuf>,
    /// Directory FRNs freshly created since the last flush (never persisted in SQLite yet).
    created_dir_frns: HashSet<u64>,
    /// Directory FRNs deleted or moved out of scope since last flush.
    pub deleted_dir_frns: HashSet<u64>,
    /// In-progress `RENAME_OLD_NAME` records awaiting their paired `RENAME_NEW_NAME`.
    pending_renames: HashMap<u64, PendingRename>,
    /// Durable USN cursor currently saved in SQLite `snapshot`.
    pub durable_cursor: Option<Cursor>,
    /// Latest USN cursor applied into RAM.
    pub memory_cursor: Option<Cursor>,
    /// Timestamp of the earliest unflushed change (structural or cursor advance).
    pub dirty_since: Option<Instant>,
    /// Timestamp of the last completed flush (enforces minimum flush cooldown).
    pub last_flush_at: Option<Instant>,
    /// Monotonic counter incremented on every committed flush so the USN watcher knows
    /// in O(1) RAM when to refresh its read-only SQLite snapshot without polling SQLite.
    pub flush_generation: u64,
    /// One-shot flag set after fast privileged startup USN catch-up finishes with net structural
    /// changes so offline creates/renames/deletes/moves persist in one atomic WAL commit without
    /// waiting 30 minutes (or being replayed on an immediate second restart).
    startup_flush_requested: bool,
    /// Distinct dirty path/move count (does not grow on repeated churn to the same path).
    pub dirty_ops: usize,
    /// Rough RAM byte counter for `paths` + `moved_dirs` + `live_dir_frns`.
    pub approx_bytes: usize,
    /// Measure churn only on live events, after the saved journal backlog has been drained.
    pub track_live_churn: bool,
    /// Per-leaf-directory churn trackers for automatic sustained-spam detection.
    hot_dir_trackers: HashMap<u64, HotDirTracker>,
    /// Leaf directory FRNs auto-muted due to sustained continuous high-frequency churn.
    muted_dir_frns: HashMap<u64, MutedDir>,
}

impl LiveOverlay {
    pub(super) fn activate(&mut self, durable: Cursor) {
        self.active = true;
        self.durable_cursor = Some(durable.clone());
        if self.memory_cursor.is_none() {
            self.memory_cursor = Some(durable);
        }
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn is_dirty(&self) -> bool {
        self.dirty_ops > 0
            || !self.rescan_dirs.is_empty()
            || self.rescan_overflow
            || self.memory_cursor.as_ref().map(|c| c.next_usn)
                != self.durable_cursor.as_ref().map(|c| c.next_usn)
    }

    pub(super) fn request_startup_flush(&mut self) {
        if self.last_flush_at.is_none() && self.is_dirty() {
            self.startup_flush_requested = true;
        }
    }

    pub(super) fn is_urgent_flush(&self, near_journal_limit: bool) -> bool {
        near_journal_limit
            || self.startup_flush_requested
            || self.rescan_overflow
            || self.rescan_dirs.len() >= MAX_RESCAN_DIRS / 2
            || self.dirty_ops >= OVERLAY_FLUSH_MAX_OPS
            || self.approx_bytes >= OVERLAY_FLUSH_MAX_BYTES
    }

    pub(super) fn should_flush(&self, now: Instant, near_journal_limit: bool) -> bool {
        if !self.is_dirty() {
            return false;
        }
        if self.startup_flush_requested && self.last_flush_at.is_none() {
            return true;
        }
        let cursor_delta_due = self
            .memory_cursor
            .as_ref()
            .zip(self.durable_cursor.as_ref())
            .is_some_and(|(mem, dur)| {
                mem.next_usn.saturating_sub(dur.next_usn) >= OVERLAY_FLUSH_MAX_USN_DELTA
            });
        let rescan_batch_pressure =
            self.rescan_overflow || self.rescan_dirs.len() >= MAX_RESCAN_DIRS / 2;
        // Hard cooldown: never hammer SQLite with back-to-back overlay flushes.
        if let Some(last) = self.last_flush_at {
            let urgent = near_journal_limit
                || rescan_batch_pressure
                || (cursor_delta_due && self.dirty_ops == 0 && self.rescan_dirs.is_empty());
            let min_gap = if urgent {
                OVERLAY_FLUSH_EMERGENCY_INTERVAL
            } else {
                OVERLAY_FLUSH_MIN_INTERVAL
            };
            if now.saturating_duration_since(last) < min_gap {
                return false;
            }
        }
        if near_journal_limit
            || cursor_delta_due
            || rescan_batch_pressure
            || self.dirty_ops >= OVERLAY_FLUSH_MAX_OPS
            || self.approx_bytes >= OVERLAY_FLUSH_MAX_BYTES
        {
            return true;
        }
        if !self.rescan_dirs.is_empty()
            && self
                .rescan_dir_since
                .is_some_and(|since| now.saturating_duration_since(since) >= OVERLAY_RESCAN_DEBOUNCE)
        {
            return true;
        }
        self.dirty_since
            .is_some_and(|since| now.saturating_duration_since(since) >= OVERLAY_FLUSH_IDLE_INTERVAL)
    }

    /// Advance only the in-memory USN cursor when a batch contained zero matching filename records
    /// (zero SQLite reads, zero resolver allocations).
    pub(super) fn advance_cursor_only(&mut self, next_usn: i64, now: Instant) {
        if let Some(cursor) = &mut self.memory_cursor
            && next_usn > cursor.next_usn
        {
            cursor.next_usn = next_usn;
            self.dirty_since.get_or_insert(now);
        }
    }

    /// Resolve a directory FRN using the live in-memory map first, falling back to
    /// the caller's SQLite `DirFrnPathResolver` (with O(1) `moved_dirs` rewrite).
    pub(super) fn resolve_parent_path(
        &self,
        parent_frn: u64,
        mut resolve_durable: impl FnMut(u64) -> Result<Option<PathBuf>>,
    ) -> Result<Option<PathBuf>> {
        if self.deleted_dir_frns.contains(&parent_frn) {
            return Ok(None);
        }
        if let Some(path) = self.live_dir_frns.get(&parent_frn) {
            return Ok(Some(path.clone()));
        }
        let Some(mut path) = resolve_durable(parent_frn)? else {
            return Ok(None);
        };
        // If any ancestor of the durable directory was moved in RAM since the last flush,
        // apply `moved_dirs` in chronological order so children land under the new path!
        for mv in &self.moved_dirs {
            if let Ok(rel) = path.strip_prefix(&mv.from) {
                path = if rel.as_os_str().is_empty() {
                    mv.to.clone()
                } else {
                    mv.to.join(rel)
                };
            }
        }
        Ok(Some(path))
    }

    pub(super) fn auto_muted_dirs(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = self
            .muted_dir_frns
            .values()
            .map(|m| m.path.clone())
            .collect();
        dirs.sort_by_key(|p| super::key(p));
        dirs
    }

    /// Manually resume real-time tracking for an auto-muted directory and queue one clean rescan.
    pub(super) fn unmute_dir(&mut self, scope: &Scope, dir: &Path, now: Instant) -> bool {
        let target_key = super::key(dir);
        let removed: Vec<(u64, PathBuf)> = self
            .muted_dir_frns
            .iter()
            .filter(|(_, m)| super::key(&m.path) == target_key)
            .map(|(&frn, m)| (frn, m.path.clone()))
            .collect();
        if removed.is_empty() {
            return false;
        }
        for (frn, path) in removed {
            self.muted_dir_frns.remove(&frn);
            self.hot_dir_trackers.remove(&frn);
            if !scope.excluded(&path) {
                self.queue_rescan_dir(scope, path, 0, now);
            }
        }
        true
    }

    /// Auto-heal any auto-muted directory that has been quiet for `HOT_DIR_COOLDOWN` (5 min),
    /// queuing one clean leaf rescan so no real files are permanently missed.
    pub(super) fn heal_quiet_muted_dirs(&mut self, scope: &Scope, now: Instant) -> bool {
        if self.muted_dir_frns.is_empty() {
            return false;
        }
        let healed: Vec<(u64, PathBuf)> = self
            .muted_dir_frns
            .iter()
            .filter(|(_, m)| now.saturating_duration_since(m.last_event_at) >= HOT_DIR_COOLDOWN)
            .map(|(&frn, m)| (frn, m.path.clone()))
            .collect();
        if healed.is_empty() {
            return false;
        }
        for (frn, path) in healed {
            self.muted_dir_frns.remove(&frn);
            self.hot_dir_trackers.remove(&frn);
            if !scope.excluded(&path) {
                self.queue_rescan_dir(scope, path, 0, now);
            }
        }
        true
    }

    fn observe_hot_parent(
        &mut self,
        scope: &Scope,
        parent_frn: u64,
        parent_path: &Path,
        now: Instant,
    ) -> bool {
        // Never auto-mute the volume root itself, already-excluded folders, or user-whitelisted folders.
        if parent_frn == 0
            || parent_path == scope.root.root
            || scope.excluded(parent_path)
            || scope.auto_mute_whitelisted(parent_path)
            || self.muted_dir_frns.len() >= MAX_AUTO_MUTED_DIRS
        {
            return false;
        }
        if !self.hot_dir_trackers.contains_key(&parent_frn)
            && self.hot_dir_trackers.len() >= MAX_HOT_TRACKERS
        {
            self.hot_dir_trackers
                .retain(|_, t| now.saturating_duration_since(t.last_seen) < HOT_DIR_WINDOW * 2);
            if self.hot_dir_trackers.len() >= MAX_HOT_TRACKERS {
                if let Some((&oldest_frn, _)) = self
                    .hot_dir_trackers
                    .iter()
                    .min_by_key(|(_, t)| (t.consecutive_hot_windows, t.last_seen))
                {
                    self.hot_dir_trackers.remove(&oldest_frn);
                }
            }
        }
        let tracker = self.hot_dir_trackers.entry(parent_frn).or_insert(HotDirTracker {
            window_start: now,
            events_in_window: 0,
            consecutive_hot_windows: 0,
            last_seen: now,
        });
        tracker.last_seen = now;
        let elapsed = now.saturating_duration_since(tracker.window_start);
        if elapsed >= HOT_DIR_WINDOW {
            if tracker.events_in_window >= HOT_DIR_WINDOW_EVENTS && elapsed < HOT_DIR_WINDOW * 2 {
                tracker.consecutive_hot_windows = tracker.consecutive_hot_windows.saturating_add(1);
            } else {
                tracker.consecutive_hot_windows = 0;
            }
            tracker.window_start = now;
            tracker.events_in_window = 1;
        } else {
            tracker.events_in_window = tracker.events_in_window.saturating_add(1);
        }
        if tracker.consecutive_hot_windows >= HOT_DIR_STREAK {
            self.hot_dir_trackers.remove(&parent_frn);
            self.muted_dir_frns.insert(
                parent_frn,
                MutedDir {
                    path: parent_path.to_path_buf(),
                    last_event_at: now,
                },
            );
            // Drop any RAM-only ephemeral child entries strictly inside the newly muted folder
            // so the folder stops consuming overlay budget immediately.
            let ephemeral_children: Vec<PathBuf> = self
                .paths
                .iter()
                .filter(|(p, op)| {
                    p.parent() == Some(parent_path)
                        && matches!(op, OverlayOp::Upsert {
                            is_dir: false,
                            created_in_overlay: true,
                            ..
                        })
                })
                .map(|(p, _)| p.clone())
                .collect();
            for child in ephemeral_children {
                self.remove_path_op(&child);
            }
            return true;
        }
        false
    }

    /// Apply a batch of privileged NTFS USN records in RAM with zero SQLite writes.
    /// Returns exact counts + whether the visible filename set actually changed (suppressing
    /// redundant open-search-tab re-queries on repeated atomic same-filename replacements!).
    pub(super) fn apply_records(
        &mut self,
        scope: &Scope,
        records: &[UsnStreamRecord],
        next_usn: i64,
        now: Instant,
        mut resolve_durable: impl FnMut(u64) -> Result<Option<PathBuf>>,
    ) -> Result<ApplyStats> {
        let mut applied = 0usize;
        let mut muted_changed = false;
        let moved_before = self.moved_dirs.len();
        let mut touched_before: HashMap<PathBuf, Option<bool>> = HashMap::new();
        for rec in records {
            // Skip NTFS metadata files (FRN index 0..15) and invalid names.
            if rec.frn & 0x0000_ffff_ffff_ffff < 16 || rec.name.is_empty() {
                continue;
            }
            let reason = rec.reason;
            let is_dir = rec.attributes & DIRECTORY != 0;
            // Directory events carry the identity and location of pending repairs.
            let can_mute = self.track_live_churn && !is_dir;
            if can_mute && let Some(muted) = self.muted_dir_frns.get_mut(&rec.parent_frn) {
                muted.last_event_at = now;
                self.pending_renames.remove(&rec.frn);
                continue;
            }
            let Ok(name) = PostingLayout::Packed.filename(&rec.name) else {
                continue;
            };
            if validate_name(&name).is_err() {
                continue;
            }
            let is_phys_dir = physical_directory(rec.attributes);

            let parent_path = self.resolve_parent_path(rec.parent_frn, &mut resolve_durable)?;
            if can_mute
                && let Some(parent) = &parent_path
                && self.observe_hot_parent(scope, rec.parent_frn, parent, now)
            {
                muted_changed = true;
                self.pending_renames.remove(&rec.frn);
                continue;
            }
            let full_path = parent_path.map(|p| p.join(&name));
            let in_scope_path = full_path.filter(|p| !scope.excluded(p));
            if let Some(path) = &in_scope_path {
                touched_before
                    .entry(path.clone())
                    .or_insert_with(|| self.paths.get(path).map(|op| op.is_present()));
            }

            // 1. Deletion (also supersedes a create in the same coalesced USN record)
            if reason & USN_REASON_FILE_DELETE != 0 {
                self.pending_renames.remove(&rec.frn);
                if is_dir {
                    muted_changed |= self.remove_muted_subtree(rec.frn, in_scope_path.as_deref());
                }
                if let Some(path) = in_scope_path {
                    self.record_delete(path, rec.frn, is_dir);
                    applied += 1;
                } else if is_dir {
                    self.live_dir_frns.remove(&rec.frn);
                    self.deleted_dir_frns.insert(rec.frn);
                }
                continue;
            }

            // 2. Rename Old Name: remember source path for pairing with RENAME_NEW_NAME
            if reason & USN_REASON_RENAME_OLD_NAME != 0 {
                let mut was_created_in_overlay = is_phys_dir && self.created_dir_frns.contains(&rec.frn);
                if let Some(old_path) = &in_scope_path {
                    if matches!(
                        self.paths.get(old_path),
                        Some(OverlayOp::Upsert { created_in_overlay: true, .. })
                    ) {
                        // File or directory was freshly created in RAM since the last flush —
                        // simply remove its temporary Upsert without leaving a dead Delete marker!
                        was_created_in_overlay = true;
                        self.remove_path_op(old_path);
                    } else {
                        // Hide old path immediately in case RENAME_NEW_NAME lands in an excluded
                        // folder or next batch. If paired as a directory move, `record_dir_move`
                        // converts this into an O(1) `moved_dirs` entry!
                        self.record_path_op(
                            old_path.clone(),
                            OverlayOp::Delete {
                                frn: rec.frn,
                                is_dir,
                            },
                        );
                    }
                    applied += 1;
                }
                if self.pending_renames.len() >= MAX_PENDING_RENAMES {
                    self.pending_renames.clear();
                }
                self.pending_renames.insert(
                    rec.frn,
                    PendingRename {
                        old_path: in_scope_path.clone(),
                        is_dir: is_phys_dir,
                        was_created_in_overlay,
                    },
                );
                // If the same record also carries RENAME_NEW_NAME (unusual, defensive), fall through.
                if reason & USN_REASON_RENAME_NEW_NAME == 0 {
                    continue;
                }
            }

            // 3. Rename New Name: pair with RENAME_OLD_NAME
            if reason & USN_REASON_RENAME_NEW_NAME != 0 {
                let pending = self.pending_renames.remove(&rec.frn);
                match (pending, in_scope_path) {
                    (
                        Some(PendingRename {
                            old_path: Some(old_path),
                            is_dir: was_dir,
                            was_created_in_overlay,
                        }),
                        Some(new_path),
                    ) if was_dir && is_phys_dir => {
                        self.muted_dir_frns.retain(|_, muted| {
                            let Ok(relative) = muted.path.strip_prefix(&old_path) else {
                                return true;
                            };
                            muted.path = if relative.as_os_str().is_empty() {
                                new_path.clone()
                            } else {
                                new_path.join(relative)
                            };
                            muted_changed = true;
                            !scope.excluded(&muted.path)
                        });
                        self.record_dir_move(
                            old_path,
                            new_path,
                            rec.frn,
                            rec.attributes,
                            was_created_in_overlay,
                        );
                        applied += 1;
                    }
                    (Some(PendingRename { old_path: None, .. }), Some(new_path)) => {
                        // Moved INTO indexed scope from an excluded/untracked folder!
                        self.record_upsert(new_path.clone(), rec.frn, rec.attributes, is_dir, false);
                        if is_phys_dir {
                            self.queue_rescan_dir(scope, new_path, 0, now);
                        }
                        applied += 1;
                    }
                    (None, Some(new_path)) => {
                        // Standalone RENAME_NEW_NAME without prior RENAME_OLD_NAME in window.
                        self.record_upsert(new_path.clone(), rec.frn, rec.attributes, is_dir, false);
                        if is_phys_dir {
                            self.queue_rescan_dir(scope, new_path, 0, now);
                        }
                        applied += 1;
                    }
                    (_, Some(new_path)) => {
                        // Regular file rename (old_path was already removed/marked Delete above).
                        // Destination might replace an existing durable file, so created_in_overlay = false.
                        self.record_upsert(new_path, rec.frn, rec.attributes, is_dir, false);
                        applied += 1;
                    }
                    (pending, None) => {
                        // Moved OUT of indexed scope into an excluded folder.
                        if is_dir {
                            let old_path = pending.as_ref().and_then(|p| p.old_path.as_deref());
                            muted_changed |= self.remove_muted_subtree(rec.frn, old_path);
                            self.live_dir_frns.remove(&rec.frn);
                            if !self.created_dir_frns.remove(&rec.frn) {
                                self.deleted_dir_frns.insert(rec.frn);
                            }
                        }
                    }
                }
                continue;
            }

            // 4. Create / Hard Link / Reparse Point Change (excludes BASIC_INFO_CHANGE noise!)
            if reason
                & (USN_REASON_FILE_CREATE
                    | USN_REASON_HARD_LINK_CHANGE
                    | USN_REASON_REPARSE_POINT_CHANGE)
                != 0
                && let Some(path) = in_scope_path
            {
                let pure_create = reason & USN_REASON_FILE_CREATE != 0
                    && reason & (USN_REASON_HARD_LINK_CHANGE | USN_REASON_REPARSE_POINT_CHANGE) == 0;
                self.record_upsert(path, rec.frn, rec.attributes, is_dir, pure_create);
                applied += 1;
            }
        }

        if let Some(cursor) = &mut self.memory_cursor
            && next_usn > cursor.next_usn
        {
            cursor.next_usn = next_usn;
            self.dirty_since.get_or_insert(now);
        }
        if applied > 0 || muted_changed {
            self.dirty_ops = self.paths.len().saturating_add(self.moved_dirs.len());
            if applied > 0 {
                self.dirty_since.get_or_insert(now);
            }
        }
        let visible_changed = self.moved_dirs.len() != moved_before
            || touched_before
                .into_iter()
                .any(|(path, before)| self.paths.get(&path).map(|op| op.is_present()) != before);
        Ok(ApplyStats {
            applied,
            visible_changed,
            muted_changed,
        })
    }

    /// Queue a directory for bounded walk reconciliation on flush without EVER silently dropping
    /// directories when `MAX_RESCAN_DIRS` is reached:
    /// 1. Deduplicates against existing ancestors/descendants.
    /// 2. When exceeding `MAX_RESCAN_DIRS`, rolls up sibling directories into their shared
    ///    non-root parent inside `scope.root.root` so coverage stays 100% lossless and bounded.
    /// 3. If > `MAX_RESCAN_DIRS` distinct top-level roots exist even after rollup, sets
    ///    `rescan_overflow = true` so the next flush triggers a complete MFT+USN reconciliation.
    pub(super) fn queue_rescan_dir(&mut self, scope: &Scope, dir: PathBuf, attempt: u8, now: Instant) {
        if self.rescan_overflow {
            return;
        }
        if self.rescan_dirs.keys().any(|existing| dir.starts_with(existing)) {
            return;
        }
        self.rescan_dirs.retain(|existing, _| !existing.starts_with(&dir));
        self.rescan_dirs.insert(dir, attempt);
        self.rescan_dir_since.get_or_insert(now);

        while self.rescan_dirs.len() > MAX_RESCAN_DIRS {
            // Find the non-root parent inside `scope.root.root` covering the most queued dirs.
            let mut parent_counts: HashMap<PathBuf, usize> = HashMap::new();
            for path in self.rescan_dirs.keys() {
                if let Some(parent) = path.parent()
                    && parent != scope.root.root
                    && parent.starts_with(&scope.root.root)
                {
                    *parent_counts.entry(parent.to_path_buf()).or_insert(0) += 1;
                }
            }
            if let Some((best_parent, count)) = parent_counts
                .into_iter()
                .max_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)))
                && count >= 2
            {
                let max_attempt = self
                    .rescan_dirs
                    .iter()
                    .filter(|(p, _)| p.starts_with(&best_parent))
                    .map(|(_, &a)| a)
                    .max()
                    .unwrap_or(0);
                self.rescan_dirs
                    .retain(|existing, _| !existing.starts_with(&best_parent));
                self.rescan_dirs.insert(best_parent, max_attempt);
                continue;
            }
            // Fallback rollup: lift the deepest non-top-level directory up one level so future
            // sibling merges can collapse it, without dropping anything.
            let deepest_lift = self
                .rescan_dirs
                .keys()
                .filter_map(|p| {
                    let parent = p.parent()?;
                    (parent != scope.root.root && parent.starts_with(&scope.root.root))
                        .then(|| (p.components().count(), parent.to_path_buf()))
                })
                .max_by_key(|(depth, _)| *depth)
                .map(|(_, parent)| parent);
            if let Some(parent) = deepest_lift {
                let max_attempt = self
                    .rescan_dirs
                    .iter()
                    .filter(|(p, _)| p.starts_with(&parent))
                    .map(|(_, &a)| a)
                    .max()
                    .unwrap_or(0);
                self.rescan_dirs
                    .retain(|existing, _| !existing.starts_with(&parent));
                self.rescan_dirs.insert(parent, max_attempt);
                continue;
            }
            // More than MAX_RESCAN_DIRS distinct top-level roots directly under volume root:
            // promote to explicit overflow rescan so ZERO directories are silently dropped!
            self.rescan_dirs.clear();
            self.rescan_overflow = true;
            break;
        }
    }

    /// Re-queue directories that transiently failed to walk during an overlay flush (e.g. due to
    /// temporary file locks or `AccessDenied`) for bounded retry, promoting to `rescan_overflow`
    /// if retries exhaust. Never treats `PermissionDenied` as non-existent (`Path::is_dir()` would!).
    pub(super) fn requeue_failed_rescan_dirs(
        &mut self,
        scope: &Scope,
        failed: Vec<(PathBuf, u8)>,
        now: Instant,
    ) {
        for (dir, attempts) in failed {
            if !dir.starts_with(&scope.root.root) || scope.excluded(&dir) {
                continue;
            }
            match fs::symlink_metadata(&dir) {
                Ok(meta) if physical_directory(meta.file_attributes()) => {}
                Ok(_) => continue,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => {}
            }
            let next_attempt = attempts.saturating_add(1);
            if next_attempt > MAX_RESCAN_RETRIES {
                self.rescan_dirs.clear();
                self.rescan_overflow = true;
                self.dirty_since.get_or_insert(now);
                break;
            }
            self.queue_rescan_dir(scope, dir, next_attempt, now);
            self.dirty_since.get_or_insert(now);
        }
    }

    fn remove_path_op(&mut self, path: &Path) -> Option<OverlayOp> {
        let removed = self.paths.remove(path)?;
        let freed = path.as_os_str().encode_wide().count() * 2 + 64;
        self.approx_bytes = self.approx_bytes.saturating_sub(freed);
        Some(removed)
    }

    fn record_path_op(&mut self, path: PathBuf, op: OverlayOp) {
        let added = if self.paths.contains_key(&path) {
            0
        } else {
            path.as_os_str().encode_wide().count() * 2 + 64
        };
        self.paths.insert(path, op);
        self.approx_bytes = self.approx_bytes.saturating_add(added);
    }

    fn record_upsert(
        &mut self,
        path: PathBuf,
        frn: u64,
        attributes: u32,
        is_dir: bool,
        pure_create: bool,
    ) {
        // Only mark `created_in_overlay = true` when there was NO earlier Delete/Upsert for this
        // path in the current overlay (so deleting + recreating a durable file keeps `false`).
        let created_in_overlay = pure_create && !self.paths.contains_key(&path);
        if physical_directory(attributes) {
            self.deleted_dir_frns.remove(&frn);
            if created_in_overlay && frn != 0 {
                self.created_dir_frns.insert(frn);
            }
            if !self.live_dir_frns.contains_key(&frn) {
                self.approx_bytes = self
                    .approx_bytes
                    .saturating_add(path.as_os_str().encode_wide().count() * 2 + 40);
            }
            self.live_dir_frns.insert(frn, path.clone());
        }
        self.record_path_op(
            path,
            OverlayOp::Upsert {
                frn,
                attributes,
                is_dir,
                created_in_overlay,
            },
        );
    }

    fn remove_muted_subtree(&mut self, frn: u64, path: Option<&Path>) -> bool {
        self.hot_dir_trackers.remove(&frn);
        let count = self.muted_dir_frns.len();
        self.muted_dir_frns.retain(|&directory, muted| {
            directory != frn && !path.is_some_and(|parent| muted.path.starts_with(parent))
        });
        self.muted_dir_frns.len() != count
    }

    fn record_delete(&mut self, path: PathBuf, frn: u64, is_dir: bool) {
        let was_created_only = matches!(
            self.paths.get(&path),
            Some(OverlayOp::Upsert { created_in_overlay: true, .. })
        );
        if is_dir {
            self.live_dir_frns.remove(&frn);
            let dir_was_created = self.created_dir_frns.remove(&frn);
            if !dir_was_created {
                self.deleted_dir_frns.insert(frn);
            }
            // Drop any in-RAM child directory FRNs underneath the deleted directory.
            self.live_dir_frns.retain(|_, p| !p.starts_with(&path));
            // Drop any child path ops strictly under the deleted directory (the directory
            // Delete op itself hides the entire subtree in search!).
            let child_keys: Vec<PathBuf> = self
                .paths
                .keys()
                .filter(|p| *p != &path && p.starts_with(&path))
                .cloned()
                .collect();
            for child in child_keys {
                self.remove_path_op(&child);
            }
            // Cancel any pending rescan inside the deleted directory!
            self.rescan_dirs.retain(|p, _| !p.starts_with(&path));
            if self.rescan_dirs.is_empty() {
                self.rescan_dir_since = None;
            }
            // If this directory had an unflushed durable `DirMove (orig -> path)` and is now
            // deleted before flush, drop the move and delete `orig` directly instead!
            if let Some(pos) = self.moved_dirs.iter().rposition(|m| m.to == path) {
                let mv = self.moved_dirs.remove(pos);
                self.remove_path_op(&path);
                self.record_path_op(
                    mv.from,
                    OverlayOp::Delete {
                        frn: mv.frn,
                        is_dir: true,
                    },
                );
                return;
            }
            if was_created_only && dir_was_created {
                self.remove_path_op(&path);
                return;
            }
        } else if was_created_only {
            // Ephemeral temp file created & deleted before flush: cancel completely in RAM!
            self.remove_path_op(&path);
            return;
        }
        self.record_path_op(path, OverlayOp::Delete { frn, is_dir });
    }

    fn record_dir_move(
        &mut self,
        old_path: PathBuf,
        new_path: PathBuf,
        frn: u64,
        attributes: u32,
        was_created_in_overlay: bool,
    ) {
        // Remove the temporary Delete marker placed by RENAME_OLD_NAME on `old_path`:
        // `moved_dirs` handles hiding `old_path` itself and rewriting all durable descendants
        // in O(1) without tombstoning the subtree!
        if matches!(self.paths.get(&old_path), Some(OverlayOp::Delete { is_dir: true, .. })) {
            self.remove_path_op(&old_path);
        }
        // Rewrite any in-RAM `live_dir_frns` inside `old_path`.
        for val in self.live_dir_frns.values_mut() {
            if let Ok(rel) = val.strip_prefix(&old_path) {
                *val = if rel.as_os_str().is_empty() {
                    new_path.clone()
                } else {
                    new_path.join(rel)
                };
            }
        }
        self.deleted_dir_frns.remove(&frn);
        self.live_dir_frns.insert(frn, new_path.clone());

        // Rewrite any pending `paths` entries strictly inside `old_path`.
        let affected: Vec<(PathBuf, OverlayOp)> = self
            .paths
            .iter()
            .filter(|(p, _)| *p != &old_path && p.starts_with(&old_path))
            .map(|(p, op)| (p.clone(), op.clone()))
            .collect();
        for (old_child, op) in affected {
            self.remove_path_op(&old_child);
            if let Ok(rel) = old_child.strip_prefix(&old_path) {
                self.record_path_op(new_path.join(rel), op);
            }
        }

        // Rewrite any pending `rescan_dirs` under `old_path`.
        if !self.rescan_dirs.is_empty() {
            let moved_rescans: Vec<(PathBuf, u8)> = self
                .rescan_dirs
                .iter()
                .filter(|(p, _)| p.starts_with(&old_path))
                .map(|(p, &a)| (p.clone(), a))
                .collect();
            for (old_dir, attempt) in moved_rescans {
                self.rescan_dirs.remove(&old_dir);
                if let Ok(rel) = old_dir.strip_prefix(&old_path) {
                    let target = if rel.as_os_str().is_empty() {
                        new_path.clone()
                    } else {
                        new_path.join(rel)
                    };
                    self.rescan_dirs.insert(target, attempt);
                }
            }
        }

        let dir_only_in_ram =
            was_created_in_overlay && frn != 0 && self.created_dir_frns.contains(&frn);
        if dir_only_in_ram {
            // Directory was freshly created since the last flush (never existed in SQLite at
            // `old_path`): all its children were rewritten above, so NO `DirMove` or `walk` needed!
            let created_in_overlay = !self.paths.contains_key(&new_path);
            self.record_path_op(
                new_path,
                OverlayOp::Upsert {
                    frn,
                    attributes,
                    is_dir: true,
                    created_in_overlay,
                },
            );
            return;
        }

        // Collapse chained moves `A -> B` + `B -> C` into `A -> C` when possible,
        // otherwise append chronologically so nested moves replay faithfully.
        if let Some(prev) = self.moved_dirs.iter_mut().rev().find(|m| m.to == old_path) {
            prev.to = new_path.clone();
            prev.attributes = attributes;
        } else {
            self.approx_bytes = self.approx_bytes.saturating_add(
                (old_path.as_os_str().encode_wide().count()
                    + new_path.as_os_str().encode_wide().count())
                    * 2
                    + 64,
            );
            self.moved_dirs.push(DirMove {
                from: old_path,
                to: new_path.clone(),
                frn,
                attributes,
            });
        }
        // Ensure the renamed directory itself is immediately searchable by its new name!
        self.record_path_op(
            new_path,
            OverlayOp::Upsert {
                frn,
                attributes,
                is_dir: true,
                created_in_overlay: false,
            },
        );
    }

    /// Export the live search overlay (`paths` + `moved_dirs`) for `LiveChanges::view()`.
    pub(super) fn export_view(
        &self,
        out_paths: &mut BTreeMap<PathBuf, bool>,
        out_moved_dirs: &mut Vec<(PathBuf, PathBuf)>,
    ) {
        for mv in &self.moved_dirs {
            out_moved_dirs.push((mv.from.clone(), mv.to.clone()));
        }
        for (path, op) in &self.paths {
            out_paths.insert(path.clone(), op.is_present());
        }
    }

    /// Take the current dirty state to flush to SQLite while keeping `durable_cursor`
    /// unchanged until `finish_flush` confirms the commit succeeded.
    pub(super) fn take_flush(&mut self) -> Option<OverlayFlush> {
        if !self.is_dirty() {
            return None;
        }
        let cursor = self.memory_cursor.clone()?;
        let paths = std::mem::take(&mut self.paths);
        let moved_dirs = std::mem::take(&mut self.moved_dirs);
        let rescan_dirs: Vec<(PathBuf, u8)> =
            std::mem::take(&mut self.rescan_dirs).into_iter().collect();
        let rescan_overflow = std::mem::take(&mut self.rescan_overflow);
        self.rescan_dir_since = None;
        let new_dir_frns: Vec<(u64, PathBuf)> = self
            .live_dir_frns
            .drain()
            .collect();
        self.created_dir_frns.clear();
        let deleted_dir_frns: Vec<u64> = self.deleted_dir_frns.drain().collect();
        self.dirty_ops = 0;
        self.dirty_since = None;
        self.approx_bytes = 0;
        self.startup_flush_requested = false;
        Some(OverlayFlush {
            paths,
            moved_dirs,
            rescan_dirs,
            deferred_muted_dirs: self.auto_muted_dirs(),
            rescan_overflow,
            new_dir_frns,
            deleted_dir_frns,
            cursor,
        })
    }

    /// Record that a flush transaction succeeded durably at `committed_cursor`.
    /// Only increments `flush_generation` when durable structure changed so cursor-only flushes
    /// never needlessly invalidate the USN watcher's FRN cache or reopen SQLite.
    pub(super) fn commit_flush(
        &mut self,
        committed_cursor: Cursor,
        now: Instant,
        structural_changed: bool,
    ) {
        self.durable_cursor = Some(committed_cursor);
        self.last_flush_at = Some(now);
        if structural_changed {
            self.flush_generation = self.flush_generation.wrapping_add(1);
        }
    }

    /// Apply a list of `(old_prefix, new_prefix)` directory moves to a candidate path
    /// from the durable snapshot. Returns:
    /// - `None` if `path` equals an `old_prefix` itself (its own name changed; the new
    ///   directory name is already present in `view.paths`),
    /// - `Some(rewritten)` otherwise (unchanged if no move matched).
    pub(super) fn remap_snapshot_path(
        path: &Path,
        moved_dirs: &[(PathBuf, PathBuf)],
    ) -> Option<PathBuf> {
        if moved_dirs.is_empty() {
            return Some(path.to_path_buf());
        }
        let mut current = path.to_path_buf();
        for (from, to) in moved_dirs {
            if current == *from {
                return None;
            }
            if let Ok(rel) = current.strip_prefix(from) {
                current = to.join(rel);
            }
        }
        Some(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_filename_index::LiveRoot;
    use fm_platform_windows::ntfs::Volume;

    fn dummy_scope(root: &str, excluded: Vec<&str>) -> Scope {
        Scope::new(
            LiveRoot::local(
                PathBuf::from(root),
                PathBuf::from(r"Z:\store"),
                excluded.into_iter().map(PathBuf::from).collect(),
            ),
            &HashSet::new(),
        )
        .unwrap()
    }

    fn dummy_cursor(usn: i64) -> Cursor {
        Cursor {
            volume: Volume {
                mount: PathBuf::from(r"C:\"),
                guid: r"\\?\Volume{00000000-0000-0000-0000-000000000001}\".into(),
                serial: 42,
                filesystem: "NTFS".into(),
            },
            journal_id: 77,
            next_usn: usn,
        }
    }

    fn rec(frn: u64, parent_frn: u64, usn: i64, reason: u32, attrs: u32, name: &str) -> UsnStreamRecord {
        UsnStreamRecord {
            frn,
            parent_frn,
            usn,
            reason,
            attributes: attrs,
            name: name.as_bytes().to_vec(),
        }
    }

    #[test]
    fn overlay_handles_create_delete_rename_o1_dir_move_and_lazy_flush_policy() {
        let scope = dummy_scope(r"C:\", vec![r"C:\Excluded"]);
        let root_frn = 5u64;
        let docs_frn = 0x100u64;
        let proj_frn = 0x200u64;
        let file_frn = 0x300u64;
        let excluded_frn = 0x400u64;

        let durable_dirs: HashMap<u64, PathBuf> = HashMap::from([
            (root_frn, PathBuf::from(r"C:\")),
            (docs_frn, PathBuf::from(r"C:\Docs")),
            (proj_frn, PathBuf::from(r"C:\Docs\Alpha")),
            (excluded_frn, PathBuf::from(r"C:\Excluded")),
        ]);
        let mut resolve = |frn: u64| Ok(durable_dirs.get(&frn).cloned());

        let t0 = Instant::now();
        let mut ov = LiveOverlay::default();
        ov.activate(dummy_cursor(1000));

        // 1. Create a file inside Docs + ignored file inside Excluded
        let stats = ov
            .apply_records(
                &scope,
                &[
                    rec(file_frn, docs_frn, 1064, USN_REASON_FILE_CREATE, 0x20, "new-note.md"),
                    rec(0x301, excluded_frn, 1128, USN_REASON_FILE_CREATE, 0x20, "secret.db"),
                ],
                1200,
                t0,
                &mut resolve,
            )
            .unwrap();
        assert_eq!(stats.applied, 1);
        assert!(stats.visible_changed);
        assert!(ov.is_dirty());
        // Lazy flush policy: NOT due after 1 second (zero disk churn!)
        assert!(!ov.should_flush(t0 + Duration::from_secs(1), false));
        // Due after 30 minutes OR under journal retention pressure!
        assert!(ov.should_flush(t0 + OVERLAY_FLUSH_IDLE_INTERVAL, false));
        assert!(ov.should_flush(t0 + Duration::from_secs(1), true));

        // 2. O(1) directory rename: C:\Docs\Alpha -> C:\Docs\Beta, then create child inside Beta
        let stats = ov
            .apply_records(
                &scope,
                &[
                    rec(proj_frn, docs_frn, 1264, USN_REASON_RENAME_OLD_NAME, DIRECTORY, "Alpha"),
                    rec(proj_frn, docs_frn, 1328, USN_REASON_RENAME_NEW_NAME, DIRECTORY, "Beta"),
                    rec(0x302, proj_frn, 1392, USN_REASON_FILE_CREATE, 0x20, "inside-beta.txt"),
                ],
                1456,
                t0 + Duration::from_secs(2),
                &mut resolve,
            )
            .unwrap();
        assert_eq!(stats.applied, 3);
        assert!(stats.visible_changed);
        let mut view_paths = BTreeMap::new();
        let mut view_moves = Vec::new();
        ov.export_view(&mut view_paths, &mut view_moves);
        assert_eq!(view_moves, vec![(PathBuf::from(r"C:\Docs\Alpha"), PathBuf::from(r"C:\Docs\Beta"))]);
        assert_eq!(view_paths.get(Path::new(r"C:\Docs\new-note.md")), Some(&true));
        assert_eq!(view_paths.get(Path::new(r"C:\Docs\Beta")), Some(&true));
        assert_eq!(view_paths.get(Path::new(r"C:\Docs\Beta\inside-beta.txt")), Some(&true));
        assert!(!view_paths.contains_key(Path::new(r"C:\Excluded\secret.db")));

        // Verify snapshot path remapping for descendants of moved directory!
        assert_eq!(
            LiveOverlay::remap_snapshot_path(Path::new(r"C:\Docs\Alpha\old-child.pdf"), &view_moves),
            Some(PathBuf::from(r"C:\Docs\Beta\old-child.pdf"))
        );
        // Old directory itself is skipped (its new name C:\Docs\Beta is in view_paths!)
        assert_eq!(
            LiveOverlay::remap_snapshot_path(Path::new(r"C:\Docs\Alpha"), &view_moves),
            None
        );

        // 3. Delete freshly created new-note.md -> ephemeral create+delete cancels completely in RAM!
        ov.apply_records(
            &scope,
            &[rec(file_frn, docs_frn, 1520, USN_REASON_FILE_DELETE, 0x20, "new-note.md")],
            1600,
            t0 + Duration::from_secs(3),
            &mut resolve,
        )
        .unwrap();
        view_paths.clear();
        view_moves.clear();
        ov.export_view(&mut view_paths, &mut view_moves);
        assert!(!view_paths.contains_key(Path::new(r"C:\Docs\new-note.md")));

        // 4. Take flush & commit (structural change increments flush_generation; cursor-only does not)
        let flush = ov.take_flush().unwrap();
        assert_eq!(flush.cursor.next_usn, 1600);
        assert_eq!(flush.moved_dirs.len(), 1);
        ov.commit_flush(flush.cursor, t0 + Duration::from_secs(4), true);
        assert!(!ov.is_dirty());
        assert_eq!(ov.flush_generation, 1);
        ov.advance_cursor_only(1610, t0 + Duration::from_secs(4));
        let cur_flush = ov.take_flush().unwrap();
        assert!(!cur_flush.has_structural_changes());
        ov.commit_flush(cur_flush.cursor, t0 + Duration::from_secs(4), false);
        assert_eq!(ov.flush_generation, 1, "cursor-only flush must not bump flush_generation");

        // 5. Verify rescan_dirs debounce + cooldown + temp-dir deletion cancellation (zero disk storm!)
        let t1 = t0 + Duration::from_secs(5);
        ov.apply_records(
            &scope,
            &[rec(0x900, docs_frn, 1664, USN_REASON_RENAME_NEW_NAME, DIRECTORY, "TempStaging")],
            1700,
            t1,
            &mut resolve,
        )
        .unwrap();
        assert_eq!(ov.rescan_dirs.len(), 1);
        // Must NOT flush immediately after 1s (debounced by OVERLAY_RESCAN_DEBOUNCE & cooldown!)
        assert!(!ov.should_flush(t1 + Duration::from_secs(1), false));
        // Deleting the short-lived staging dir cancels its rescan completely!
        ov.apply_records(
            &scope,
            &[rec(0x900, docs_frn, 1728, USN_REASON_FILE_DELETE, DIRECTORY, "TempStaging")],
            1800,
            t1 + Duration::from_secs(2),
            &mut resolve,
        )
        .unwrap();
        assert!(ov.rescan_dirs.is_empty());
        assert!(!ov.should_flush(t1 + Duration::from_secs(90), false));
        // Durable/unmatched delete of TempStaging is preserved in paths (1 entry).
        let paths_before_ephemeral = ov.paths.len();
        assert_eq!(paths_before_ephemeral, 1);

        // 6. Ephemeral unique temp files (CREATE -> DELETE) cancel completely in RAM
        //    and NEVER trigger a 16K flush even after 20,000 unique temp files!
        for step in 0..20_000i64 {
            let tmp_name = format!("ephemeral_{step:05}.tmp");
            let frn = 0x10_000 + step as u64;
            ov.apply_records(
                &scope,
                &[
                    rec(frn, docs_frn, 1900 + step * 128, USN_REASON_FILE_CREATE, 0x20, &tmp_name),
                    rec(frn, docs_frn, 1964 + step * 128, USN_REASON_FILE_DELETE, 0x20, &tmp_name),
                ],
                2028 + step * 128,
                t1 + Duration::from_secs(20),
                &mut resolve,
            )
            .unwrap();
        }
        assert_eq!(ov.paths.len(), paths_before_ephemeral);
        assert_eq!(ov.dirty_ops, paths_before_ephemeral);
        assert!(!ov.should_flush(t1 + Duration::from_secs(90), false));

        // 7. Ephemeral directory CREATE -> RENAME -> DELETE creates ZERO DirMove and ZERO rescan_dirs!
        let stage_frn = 0x99_001u64;
        ov.apply_records(
            &scope,
            &[
                rec(stage_frn, docs_frn, 3_000_000, USN_REASON_FILE_CREATE, DIRECTORY, "StageA"),
                rec(0x99_002, stage_frn, 3_000_064, USN_REASON_FILE_CREATE, 0x20, "inner.tmp"),
                rec(stage_frn, docs_frn, 3_000_128, USN_REASON_RENAME_OLD_NAME, DIRECTORY, "StageA"),
                rec(stage_frn, docs_frn, 3_000_192, USN_REASON_RENAME_NEW_NAME, DIRECTORY, "StageB"),
            ],
            3_000_256,
            t1 + Duration::from_secs(30),
            &mut resolve,
        )
        .unwrap();
        assert!(ov.moved_dirs.is_empty(), "RAM-only dir rename must not emit DirMove");
        assert!(ov.rescan_dirs.is_empty());
        assert!(ov.paths.contains_key(Path::new(r"C:\Docs\StageB\inner.tmp")));
        ov.apply_records(
            &scope,
            &[rec(stage_frn, docs_frn, 3_000_320, USN_REASON_FILE_DELETE, DIRECTORY, "StageB")],
            3_000_384,
            t1 + Duration::from_secs(31),
            &mut resolve,
        )
        .unwrap();
        assert_eq!(ov.paths.len(), paths_before_ephemeral);
        assert_eq!(ov.dirty_ops, paths_before_ephemeral);
    }

    #[test]
    fn rescan_dirs_overflow_rolls_up_parents_and_never_silently_drops_directories() {
        let scope = dummy_scope(r"C:\", vec![r"C:\Excluded"]);
        let t0 = Instant::now();
        let mut ov = LiveOverlay::default();
        ov.activate(dummy_cursor(1000));

        // 1. Queue 320 nested moved-in directories (> MAX_RESCAN_DIRS = 256) under 4 shared parents.
        //    Rollup must collapse children into their parent folders with ZERO dropped coverage!
        let mut queued_paths = Vec::new();
        for g in 0..4 {
            for i in 0..80 {
                let p = PathBuf::from(format!(r"C:\Projects\Group{g}\Sub{i:03}"));
                ov.queue_rescan_dir(&scope, p.clone(), 0, t0);
                queued_paths.push(p);
            }
        }
        assert!(ov.rescan_dirs.len() <= MAX_RESCAN_DIRS);
        assert!(!ov.rescan_overflow, "nested sibling rollup should stay bounded without full overflow");
        // Every single one of the 320 directories MUST be covered by an entry in `rescan_dirs`!
        for p in &queued_paths {
            assert!(
                ov.rescan_dirs.keys().any(|covered| p.starts_with(covered)),
                "directory {} was silently dropped!",
                p.display()
            );
        }
        // Bounded batch flush becomes due on emergency pressure before unbounded growth.
        assert!(ov.should_flush(t0 + OVERLAY_FLUSH_EMERGENCY_INTERVAL, false));

        // 2. Queue > MAX_RESCAN_DIRS distinct top-level directories directly under C:\:
        //    cannot roll up to C:\ as a regular dir, so it must explicitly set `rescan_overflow = true`
        //    instead of silently dropping directories 257..300!
        let mut ov2 = LiveOverlay::default();
        ov2.activate(dummy_cursor(2000));
        for i in 0..(MAX_RESCAN_DIRS + 40) {
            ov2.queue_rescan_dir(&scope, PathBuf::from(format!(r"C:\TopDir{i:04}")), 0, t0);
        }
        assert!(ov2.rescan_overflow, "top-level overflow must promote to explicit full rescan");
        assert!(ov2.should_flush(t0 + OVERLAY_FLUSH_EMERGENCY_INTERVAL, false));
        let flush = ov2.take_flush().unwrap();
        assert!(flush.rescan_overflow);
    }

    #[test]
    fn requeue_failed_rescan_dirs_drops_not_found_and_retains_existing_until_retry_limit() {
        let root = std::env::temp_dir().join(format!(
            "fm-overlay-requeue-{}",
            std::process::id()
        ));
        let existing_dir = root.join("PresentDir");
        let missing_dir = root.join("DeletedDir");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&existing_dir).unwrap();

        let scope = dummy_scope(&root.to_string_lossy(), Vec::new());
        let t0 = Instant::now();
        let mut ov = LiveOverlay::default();
        ov.activate(dummy_cursor(100));

        ov.requeue_failed_rescan_dirs(
            &scope,
            vec![(existing_dir.clone(), 0), (missing_dir.clone(), 0)],
            t0,
        );
        assert_eq!(ov.rescan_dirs.get(&existing_dir), Some(&1));
        assert!(!ov.rescan_dirs.contains_key(&missing_dir));
        assert!(!ov.rescan_overflow);

        // Exhausting MAX_RESCAN_RETRIES promotes explicitly to `rescan_overflow`.
        ov.requeue_failed_rescan_dirs(&scope, vec![(existing_dir.clone(), MAX_RESCAN_RETRIES)], t0);
        assert!(ov.rescan_overflow);
        assert!(ov.is_urgent_flush(false));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn atomic_same_filename_replace_does_not_bump_visible_revision_after_first_frame() {
        let scope = dummy_scope(r"D:\", Vec::new());
        let preview_frn = 0x500u64;
        let mut resolve = |frn: u64| -> Result<Option<PathBuf>> {
            Ok((frn == preview_frn).then(|| PathBuf::from(r"D:\Screen\data\preview")))
        };
        let t0 = Instant::now();
        let mut ov = LiveOverlay::default();
        ov.activate(dummy_cursor(1000));

        // Frame 1: preview.tmp -> preview.png (first time seen -> visible_changed = true)
        let s1 = ov
            .apply_records(
                &scope,
                &[
                    rec(0x901, preview_frn, 1064, USN_REASON_FILE_CREATE, 0x20, "preview.tmp"),
                    rec(0x901, preview_frn, 1128, USN_REASON_RENAME_OLD_NAME, 0x20, "preview.tmp"),
                    rec(0x900, preview_frn, 1192, USN_REASON_FILE_DELETE, 0x20, "preview.png"),
                    rec(0x901, preview_frn, 1256, USN_REASON_RENAME_NEW_NAME, 0x20, "preview.png"),
                ],
                1320,
                t0,
                &mut resolve,
            )
            .unwrap();
        assert!(s1.visible_changed);
        assert_eq!(ov.paths.len(), 1);

        // Frames 2..20: repeated atomic replace of the exact same `preview.png` must NOT bump
        // `visible_changed` (prevents 500ms search-tab re-query storms!) and keeps dirty_ops == 1.
        for frame in 2..=20u64 {
            let base = 2000 + frame as i64 * 512;
            let s = ov
                .apply_records(
                    &scope,
                    &[
                        rec(0x900 + frame, preview_frn, base, USN_REASON_FILE_CREATE, 0x20, "preview.tmp"),
                        rec(0x900 + frame, preview_frn, base + 64, USN_REASON_RENAME_OLD_NAME, 0x20, "preview.tmp"),
                        rec(0x900 + frame - 1, preview_frn, base + 128, USN_REASON_FILE_DELETE, 0x20, "preview.png"),
                        rec(0x900 + frame, preview_frn, base + 192, USN_REASON_RENAME_NEW_NAME, 0x20, "preview.png"),
                    ],
                    base + 256,
                    t0 + Duration::from_millis(frame * 150),
                    &mut resolve,
                )
                .unwrap();
            assert!(!s.visible_changed, "repeated atomic replace of same filename must not churn revision");
        }
        assert_eq!(ov.paths.len(), 1);
        assert_eq!(ov.dirty_ops, 1);
    }

    #[test]
    fn hot_dir_guard_auto_mutes_sustained_churn_respects_whitelist_and_auto_heals() {
        let preview_path = PathBuf::from(r"D:\Screen\data\preview");
        let whitelisted_path = PathBuf::from(r"D:\MyBuild\output");
        let scope = Scope::new(
            LiveRoot::local(PathBuf::from(r"D:\"), PathBuf::from(r"Z:\store"), Vec::new())
                .with_auto_mute_whitelist(vec![PathBuf::from(r"D:\MyBuild")]),
            &HashSet::new(),
        )
        .unwrap();
        let preview_frn = 0x500u64;
        let white_frn = 0x600u64;
        let mut resolve = |frn: u64| -> Result<Option<PathBuf>> {
            Ok(match frn {
                x if x == preview_frn => Some(preview_path.clone()),
                x if x == white_frn => Some(whitelisted_path.clone()),
                _ => None,
            })
        };

        let t0 = Instant::now();
        let mut ov = LiveOverlay::default();
        ov.activate(dummy_cursor(1000));
        ov.track_live_churn = true;
        let mut usn = 1100i64;

        // Simulate 6 consecutive 10s hot windows (60s sustained churn) on BOTH preview and whitelisted.
        let mut muted_triggered = false;
        for w in 0..=HOT_DIR_STREAK {
            let win_t = t0 + HOT_DIR_WINDOW * u32::from(w);
            let mut batch = Vec::new();
            for i in 0..HOT_DIR_WINDOW_EVENTS {
                usn += 64;
                batch.push(rec(0x10_000 + u64::from(w) * 1000 + u64::from(i), preview_frn, usn, USN_REASON_FILE_CREATE, 0x20, &format!("f_{w}_{i}.tmp")));
                usn += 64;
                batch.push(rec(0x20_000 + u64::from(w) * 1000 + u64::from(i), white_frn, usn, USN_REASON_FILE_CREATE, 0x20, &format!("w_{w}_{i}.tmp")));
            }
            let stats = ov.apply_records(&scope, &batch, usn + 64, win_t, &mut resolve).unwrap();
            muted_triggered |= stats.muted_changed;
        }
        assert!(muted_triggered, "sustained 60s churn in non-whitelisted leaf dir must auto-mute");
        assert_eq!(ov.auto_muted_dirs(), vec![preview_path.clone()]);

        // Subsequent events in muted preview dir are dropped in O(1) with zero overlay ops!
        let stats_after = ov
            .apply_records(
                &scope,
                &[rec(0x99999, preview_frn, usn + 128, USN_REASON_FILE_CREATE, 0x20, "dropped.png")],
                usn + 256,
                t0 + Duration::from_secs(75),
                &mut resolve,
            )
            .unwrap();
        assert_eq!(stats_after.applied, 0);
        assert!(!stats_after.visible_changed);
        assert!(!ov.paths.contains_key(&preview_path.join("dropped.png")));

        let renamed_path = preview_path.with_file_name("renamed");
        let parent_frn = 0x700;
        let parent_path = preview_path.parent().unwrap();
        let directory_records = [
            rec(0x701, preview_frn, usn + 320, USN_REASON_FILE_CREATE, DIRECTORY, "child"),
            rec(preview_frn, parent_frn, usn + 384, USN_REASON_RENAME_OLD_NAME, DIRECTORY, "preview"),
            rec(preview_frn, parent_frn, usn + 448, USN_REASON_RENAME_NEW_NAME, DIRECTORY, "renamed"),
        ];
        ov.apply_records(&scope, &directory_records, usn + 512, t0 + Duration::from_secs(76), |frn| {
            if frn == parent_frn {
                Ok(Some(parent_path.to_path_buf()))
            } else {
                resolve(frn)
            }
        })
        .unwrap();
        let flush = ov.take_flush().unwrap();
        assert_eq!(flush.cursor.next_usn, usn + 512);
        assert_eq!(flush.deferred_muted_dirs, vec![renamed_path.clone()]);
        assert!(flush.paths.contains_key(&renamed_path.join("child")));
        assert!(flush.rescan_dirs.is_empty());

        // Quiet for five minutes: resume live tracking and queue a repair at the new path.
        assert!(!ov.heal_quiet_muted_dirs(&scope, t0 + Duration::from_secs(120)));
        assert!(ov.heal_quiet_muted_dirs(&scope, t0 + Duration::from_secs(75) + HOT_DIR_COOLDOWN));
        assert!(ov.auto_muted_dirs().is_empty());
        assert!(ov.rescan_dirs.contains_key(&renamed_path));
    }
}
