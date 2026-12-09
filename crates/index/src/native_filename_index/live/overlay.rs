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
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub(super) const USN_REASON_FILE_CREATE: u32 = 0x0000_0100;
pub(super) const USN_REASON_FILE_DELETE: u32 = 0x0000_0200;
pub(super) const USN_REASON_RENAME_OLD_NAME: u32 = 0x0000_1000;
pub(super) const USN_REASON_RENAME_NEW_NAME: u32 = 0x0000_2000;
pub(super) const USN_REASON_BASIC_INFO_CHANGE: u32 = 0x0000_8000;
pub(super) const USN_REASON_HARD_LINK_CHANGE: u32 = 0x0001_0000;
pub(super) const USN_REASON_REPARSE_POINT_CHANGE: u32 = 0x0010_0000;

/// Structural + metadata reason mask excluding file-content writes (`DATA_OVERWRITE`/`DATA_EXTEND`),
/// so heavy downloads, logs, and browser caches do NOT cause unnecessary USN wakeups.
pub(super) const REALTIME_USN_MASK: u32 = USN_REASON_FILE_CREATE
    | USN_REASON_FILE_DELETE
    | USN_REASON_RENAME_OLD_NAME
    | USN_REASON_RENAME_NEW_NAME
    | USN_REASON_BASIC_INFO_CHANGE
    | USN_REASON_HARD_LINK_CHANGE
    | USN_REASON_REPARSE_POINT_CHANGE;

/// Flush to SQLite immediately once accumulated dirty ops hit this threshold.
pub(super) const OVERLAY_FLUSH_MAX_OPS: usize = 16_384;
/// Flush to SQLite immediately once estimated overlay RAM exceeds this cap.
pub(super) const OVERLAY_FLUSH_MAX_BYTES: usize = 8 * 1024 * 1024;
/// Maximum age of unpersisted changes before a lazy background flush (30 min).
pub(super) const OVERLAY_FLUSH_IDLE_INTERVAL: Duration = Duration::from_secs(30 * 60);
/// Maximum deferred USN distance (16 MiB) before persisting cursor + overlay.
pub(super) const OVERLAY_FLUSH_MAX_USN_DELTA: i64 = 16 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(super) enum OverlayOp {
    Upsert {
        frn: u64,
        attributes: u32,
        is_dir: bool,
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
}

/// Snapshot of accumulated overlay changes ready to commit in one SQLite write transaction.
#[derive(Clone, Debug)]
pub(super) struct OverlayFlush {
    pub paths: BTreeMap<PathBuf, OverlayOp>,
    pub moved_dirs: Vec<DirMove>,
    pub rescan_dirs: Vec<PathBuf>,
    pub new_dir_frns: Vec<(u64, PathBuf)>,
    pub deleted_dir_frns: Vec<u64>,
    pub cursor: Cursor,
}

impl OverlayFlush {
    pub(super) fn has_structural_changes(&self) -> bool {
        !self.paths.is_empty()
            || !self.moved_dirs.is_empty()
            || !self.rescan_dirs.is_empty()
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
    /// Directories moved into scope from an excluded or unknown parent needing one walk on flush.
    pub rescan_dirs: Vec<PathBuf>,
    /// Newly created or renamed directory FRNs -> current live path (checked before SQLite FRN table).
    pub live_dir_frns: HashMap<u64, PathBuf>,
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
    /// Count of applied structural ops since last flush.
    pub dirty_ops: usize,
    /// Rough RAM byte counter for `paths` + `moved_dirs` + `live_dir_frns`.
    pub approx_bytes: usize,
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
            || self.memory_cursor.as_ref().map(|c| c.next_usn)
                != self.durable_cursor.as_ref().map(|c| c.next_usn)
    }

    pub(super) fn should_flush(&self, now: Instant, near_journal_limit: bool) -> bool {
        if !self.is_dirty() {
            return false;
        }
        if near_journal_limit
            || self.dirty_ops >= OVERLAY_FLUSH_MAX_OPS
            || self.approx_bytes >= OVERLAY_FLUSH_MAX_BYTES
            || !self.rescan_dirs.is_empty()
        {
            return true;
        }
        if let (Some(mem), Some(dur)) = (&self.memory_cursor, &self.durable_cursor)
            && mem.next_usn.saturating_sub(dur.next_usn) >= OVERLAY_FLUSH_MAX_USN_DELTA
        {
            return true;
        }
        self.dirty_since
            .is_some_and(|since| now.duration_since(since) >= OVERLAY_FLUSH_IDLE_INTERVAL)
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

    /// Apply a batch of privileged NTFS USN records in RAM with zero SQLite writes.
    /// Returns the number of visible path/directory changes applied (0 if only excluded/irrelevant).
    pub(super) fn apply_records(
        &mut self,
        scope: &Scope,
        records: &[UsnStreamRecord],
        next_usn: i64,
        now: Instant,
        mut resolve_durable: impl FnMut(u64) -> Result<Option<PathBuf>>,
    ) -> Result<usize> {
        let mut applied = 0usize;
        for rec in records {
            // Skip NTFS metadata files (FRN index 0..15) and invalid names.
            if rec.frn & 0x0000_ffff_ffff_ffff < 16 || rec.name.is_empty() {
                continue;
            }
            let Ok(name) = PostingLayout::Packed.filename(&rec.name) else {
                continue;
            };
            if validate_name(&name).is_err() {
                continue;
            }
            let reason = rec.reason;
            let is_dir = rec.attributes & DIRECTORY != 0;
            let is_phys_dir = physical_directory(rec.attributes);

            let parent_path = self.resolve_parent_path(rec.parent_frn, &mut resolve_durable)?;
            let full_path = parent_path.map(|p| p.join(&name));
            let in_scope_path = full_path.filter(|p| !scope.excluded(p));

            // 1. Deletion (also supersedes a create in the same coalesced USN record)
            if reason & USN_REASON_FILE_DELETE != 0 {
                self.pending_renames.remove(&rec.frn);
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
                if let Some(old_path) = &in_scope_path {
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
                    applied += 1;
                }
                self.pending_renames.insert(
                    rec.frn,
                    PendingRename {
                        old_path: in_scope_path.clone(),
                        is_dir: is_phys_dir,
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
                    (Some(PendingRename { old_path: Some(old_path), is_dir: was_dir }), Some(new_path))
                        if was_dir && is_phys_dir =>
                    {
                        self.record_dir_move(old_path, new_path, rec.frn, rec.attributes);
                        applied += 1;
                    }
                    (Some(PendingRename { old_path: None, .. }), Some(new_path)) => {
                        // Moved INTO indexed scope from an excluded/untracked folder!
                        self.record_upsert(new_path.clone(), rec.frn, rec.attributes, is_dir);
                        if is_phys_dir {
                            self.rescan_dirs.push(new_path);
                        }
                        applied += 1;
                    }
                    (None, Some(new_path)) => {
                        // Standalone RENAME_NEW_NAME without prior RENAME_OLD_NAME in window.
                        self.record_upsert(new_path.clone(), rec.frn, rec.attributes, is_dir);
                        if is_phys_dir {
                            self.rescan_dirs.push(new_path);
                        }
                        applied += 1;
                    }
                    (_, Some(new_path)) => {
                        // Regular file rename (old_path was already marked Delete above).
                        self.record_upsert(new_path, rec.frn, rec.attributes, is_dir);
                        applied += 1;
                    }
                    (_, None) => {
                        // Moved OUT of indexed scope into an excluded folder.
                        if is_dir {
                            self.live_dir_frns.remove(&rec.frn);
                            self.deleted_dir_frns.insert(rec.frn);
                        }
                    }
                }
                continue;
            }

            // 4. Create / Basic Info / Hard Link / Reparse Point Change
            if reason
                & (USN_REASON_FILE_CREATE
                    | USN_REASON_BASIC_INFO_CHANGE
                    | USN_REASON_HARD_LINK_CHANGE
                    | USN_REASON_REPARSE_POINT_CHANGE)
                != 0
                && let Some(path) = in_scope_path
            {
                self.record_upsert(path, rec.frn, rec.attributes, is_dir);
                applied += 1;
            }
        }

        if let Some(cursor) = &mut self.memory_cursor
            && next_usn > cursor.next_usn
        {
            cursor.next_usn = next_usn;
            self.dirty_since.get_or_insert(now);
        }
        if applied > 0 {
            self.dirty_ops = self.dirty_ops.saturating_add(applied);
            self.dirty_since.get_or_insert(now);
        }
        Ok(applied)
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

    fn record_upsert(&mut self, path: PathBuf, frn: u64, attributes: u32, is_dir: bool) {
        if physical_directory(attributes) {
            self.deleted_dir_frns.remove(&frn);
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
            },
        );
    }

    fn record_delete(&mut self, path: PathBuf, frn: u64, is_dir: bool) {
        if is_dir {
            self.live_dir_frns.remove(&frn);
            self.deleted_dir_frns.insert(frn);
            // Drop any in-RAM child directory FRNs underneath the deleted directory.
            self.live_dir_frns.retain(|_, p| !p.starts_with(&path));
            // Drop any child path ops strictly under the deleted directory (the directory
            // Delete op itself hides the entire subtree in search!).
            self.paths.retain(|p, _| p == &path || !p.starts_with(&path));
        }
        self.record_path_op(path, OverlayOp::Delete { frn, is_dir });
    }

    fn record_dir_move(&mut self, old_path: PathBuf, new_path: PathBuf, frn: u64, attributes: u32) {
        // Remove the temporary Delete marker placed by RENAME_OLD_NAME on `old_path`:
        // `moved_dirs` handles hiding `old_path` itself and rewriting all durable descendants
        // in O(1) without tombstoning the subtree!
        if matches!(self.paths.get(&old_path), Some(OverlayOp::Delete { is_dir: true, .. })) {
            self.paths.remove(&old_path);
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
            self.paths.remove(&old_child);
            if let Ok(rel) = old_child.strip_prefix(&old_path) {
                self.paths.insert(new_path.join(rel), op);
            }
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
        let rescan_dirs = std::mem::take(&mut self.rescan_dirs);
        let new_dir_frns: Vec<(u64, PathBuf)> = self
            .live_dir_frns
            .drain()
            .collect();
        let deleted_dir_frns: Vec<u64> = self.deleted_dir_frns.drain().collect();
        self.dirty_ops = 0;
        self.dirty_since = None;
        self.approx_bytes = 0;
        Some(OverlayFlush {
            paths,
            moved_dirs,
            rescan_dirs,
            new_dir_frns,
            deleted_dir_frns,
            cursor,
        })
    }

    /// Record that a flush transaction succeeded durably at `committed_cursor`.
    pub(super) fn commit_flush(&mut self, committed_cursor: Cursor) {
        self.durable_cursor = Some(committed_cursor);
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
        let applied = ov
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
        assert_eq!(applied, 1);
        assert!(ov.is_dirty());
        // Lazy flush policy: NOT due after 1 second (zero disk churn!)
        assert!(!ov.should_flush(t0 + Duration::from_secs(1), false));
        // Due after 30 minutes OR under journal retention pressure!
        assert!(ov.should_flush(t0 + OVERLAY_FLUSH_IDLE_INTERVAL, false));
        assert!(ov.should_flush(t0 + Duration::from_secs(1), true));

        // 2. O(1) directory rename: C:\Docs\Alpha -> C:\Docs\Beta, then create child inside Beta
        let applied = ov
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
        assert_eq!(applied, 3);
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

        // 3. Delete new-note.md -> present flips to false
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
        assert_eq!(view_paths.get(Path::new(r"C:\Docs\new-note.md")), Some(&false));

        // 4. Take flush & commit
        let flush = ov.take_flush().unwrap();
        assert_eq!(flush.cursor.next_usn, 1600);
        assert_eq!(flush.moved_dirs.len(), 1);
        ov.commit_flush(flush.cursor);
        assert!(!ov.is_dirty());
    }
}
