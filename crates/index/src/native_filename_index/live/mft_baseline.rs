//! Everything-style single-pass NTFS MFT baseline builder & atomic USN overlay flusher.
//!
//! When either elevated direct volume access or the read-only `FilesMateNtfsService`
//! is available, this builds a complete v7 packed index + `dir_frn_blocks` in ONE
//! sequential MFT scan (zero per-directory `CreateFile`, zero SQLite temp-table spill),
//! then atomically bridges any USN records written during the scan!

use super::{
    DIRECTORY, LivePhase, NtfsIndexMode, Result, Scope, Shared, State,
    overlay::{LiveOverlay, OverlayFlush, OverlayOp, REALTIME_USN_MASK},
    packed, physical_directory,
    store::{ScanProgress, Writer, filename_key, layout_baseline::Build, prepare_reconciliation},
    validate_name, write_state,
};
use crate::ntfs_backend::Cursor;
use fm_contracts::FileId;
use fm_platform_windows::ntfs_service::NtfsSource;
use rusqlite::{Connection, params};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Instant,
};

const ROOT_ID: u64 = 1;

/// Extract drive letter (e.g. `'C'`) if `scope` represents a whole local drive root (`C:\`).
pub(super) fn whole_drive_letter(scope: &Scope) -> Option<char> {
    if scope.is_network() {
        return None;
    }
    use std::path::{Component, Prefix};
    let mut parts = scope.root.root.components();
    let letter = match parts.next()? {
        Component::Prefix(p) => match p.kind() {
            Prefix::Disk(b) | Prefix::VerbatimDisk(b) => (b as char).to_ascii_uppercase(),
            _ => return None,
        },
        _ => return None,
    };
    if parts.next() != Some(Component::RootDir) || parts.next().is_some() {
        return None;
    }
    Some(letter)
}

pub(super) fn source_mode(source: &NtfsSource) -> NtfsIndexMode {
    match source {
        NtfsSource::Direct { .. } => NtfsIndexMode::DirectAdminUsn,
        NtfsSource::Service { .. } => NtfsIndexMode::ServiceUsn,
    }
}

/// Fast non-blocking check whether a whole-drive NTFS fast source (direct admin or service)
/// is available for `scope`.
pub(super) fn ntfs_fast_available(scope: &Scope) -> Option<(char, NtfsIndexMode)> {
    let drive = whole_drive_letter(scope)?;
    let source = NtfsSource::open(&scope.root.root).ok()?;
    Some((drive, source_mode(&source)))
}

/// Attempt a single-pass NTFS MFT baseline build into an open fresh SQLite write transaction.
/// Returns `Ok(None)` when no privileged NTFS source (direct admin or service) is available,
/// allowing graceful fallback to `layout_baseline` or standard recursive directory walk.
pub(super) fn try_build(
    db: &Connection,
    scope: &Scope,
    root: FileId,
    shared: &Shared,
    progress: Option<&mut ScanProgress<'_>>,
) -> Result<Option<(Build, NtfsIndexMode)>> {
    if whole_drive_letter(scope).is_none() {
        return Ok(None);
    }
    let Ok(mut source) = NtfsSource::open(&scope.root.root) else {
        return Ok(None);
    };
    let mode = source_mode(&source);
    if let Some(p) = &progress {
        p.build_method(super::LiveBuildMethod::NtfsVolume);
    }
    match build_from_source(db, scope, root, shared, &mut source, progress)? {
        Some(build) => Ok(Some((build, mode))),
        None => Ok(None),
    }
}

/// Build a complete v7 packed index from an `NtfsSource` (used both in production and
/// in Named Pipe integration tests).
pub(super) fn build_from_source(
    db: &Connection,
    scope: &Scope,
    root: FileId,
    shared: &Shared,
    source: &mut NtfsSource,
    mut progress: Option<&mut ScanProgress<'_>>,
) -> Result<Option<Build>> {
    db.execute_batch("SAVEPOINT mft_baseline")?;
    let outcome = (|| -> Result<Option<Build>> {
        let pre_info = source.query_volume()?;
        if pre_info.volume.serial != root.volume {
            return Ok(None);
        }
        let mut builder = packed::PackedBuilder::new(db);
        builder.configure_mft(pre_info.root_frn);
        builder.set_exclusions(
            scope.root_key.clone(),
            scope.excluded.clone(),
            scope.sqlite_temp.clone(),
        );

        let (start_info, end_journal) = source.enum_mft(None, |frn, parent_frn, attrs, raw_name| {
            if shared.interrupted() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "Native index stopped",
                ));
            }
            // Skip NTFS internal metafiles (FRN index 0..15, including $MFT and $Extend)
            if frn & 0x0000_ffff_ffff_ffff < 16 || raw_name.is_empty() {
                return Ok(());
            }
            if raw_name == b"." || raw_name == b".." {
                return Ok(());
            }
            if raw_name[0] != 0xff
                && raw_name
                    .iter()
                    .any(|&b| b == 0 || b == b'\\' || b == b'/' || b == b':')
            {
                return Ok(());
            }
            builder
                .add_with_id(frn, parent_frn, raw_name, attrs)
                .map_err(std::io::Error::other)?;
            if let Some(p) = &mut progress {
                p.visit(0);
            }
            Ok(())
        })?;

        if start_info.volume.serial != root.volume {
            return Ok(None);
        }
        if let Some(p) = &progress {
            p.publish(LivePhase::Finalizing, 0);
        }
        let emitted = builder.finish(|| shared.checkpoint())? as i64;
        let start_cursor = Cursor {
            volume: start_info.volume.clone(),
            journal_id: start_info.journal.id,
            next_usn: start_info.journal.next,
        };

        // Write provisional state so DirFrnPathResolver can resolve paths during catch-up.
        let mut temp_state = State {
            root: scope.root.root.clone(),
            root_id: ROOT_ID,
            source: super::Source::Live {
                directory: root,
                excluded: scope.excluded.clone(),
                journal_volume: Some(start_info.volume.clone()),
                network: false,
                last_synced_unix_ms: None,
                pending_rescan_dirs: Vec::new(),
            },
            checkpoint: Some(super::Checkpoint {
                journal_id: start_cursor.journal_id,
                next_usn: start_cursor.next_usn,
            }),
            revision: 1,
            indexed_entries: Some(emitted.max(0) as u64),
        };
        write_state(db, &temp_state)?;

        // Catch up any USN changes written during the multi-second MFT scan!
        let mut final_cursor = start_cursor.clone();
        let mut delta_entries = 0i64;
        let mut pending_rescan_dirs = Vec::new();
        if end_journal.id == start_cursor.journal_id && end_journal.next > start_cursor.next_usn {
            let mut overlay = LiveOverlay::default();
            overlay.activate(start_cursor.clone());
            let empty_tombstones = HashSet::new();
            let mut next_usn = start_cursor.next_usn;
            let mut pages = 0usize;
            while next_usn < end_journal.next && pages < 256 {
                shared.checkpoint()?;
                let batch = source.read_usn(
                    start_cursor.journal_id,
                    next_usn,
                    REALTIME_USN_MASK,
                    0,
                    None,
                )?;
                if batch.next_usn <= next_usn && batch.records.is_empty() {
                    break;
                }
                let advance = batch.next_usn.max(next_usn);
                let mut frn_resolver =
                    packed::DirFrnPathResolver::new(db, &temp_state, &empty_tombstones)?;
                overlay.apply_records(scope, &batch.records, advance, Instant::now(), |frn| {
                    frn_resolver.resolve_dir_path(frn)
                })?;
                if advance <= next_usn {
                    break;
                }
                next_usn = advance;
                pages += 1;
            }
            if let Some(flush) = overlay.take_flush() {
                if flush.rescan_overflow {
                    // Mid-scan catch-up overflowed bounded rescan tracking; avoid committing a
                    // cursor that could skip moved-in directories.
                    return Ok(None);
                }
                final_cursor = flush.cursor.clone();
                if flush.has_structural_changes() {
                    let applied = apply_overlay_flush_tx(db, scope, shared, &temp_state, &flush)?;
                    delta_entries = applied.node_delta;
                    temp_state.indexed_entries =
                        Some(emitted.saturating_add(delta_entries).max(0) as u64);
                    pending_rescan_dirs = applied
                        .failed_rescan_dirs
                        .into_iter()
                        .map(|(dir, _)| dir)
                        .collect();
                }
            }
        }
        Ok(Some(Build {
            entries: emitted.saturating_add(delta_entries),
            changed: true,
            skipped: 0,
            cursor: final_cursor,
            pending_rescan_dirs,
        }))
    })();

    match outcome {
        Ok(Some(build)) => {
            db.execute_batch("RELEASE mft_baseline")?;
            Ok(Some(build))
        }
        Ok(None) => {
            db.execute_batch("ROLLBACK TO mft_baseline; RELEASE mft_baseline")?;
            Ok(None)
        }
        Err(err) => {
            db.execute_batch("ROLLBACK TO mft_baseline; RELEASE mft_baseline")?;
            shared.checkpoint()?;
            if let Some(p) = &mut progress {
                p.visited = 0;
            }
            if err
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::Interrupted)
            {
                return Err(err);
            }
            Ok(None)
        }
    }
}

pub(super) struct OverlayFlushStats {
    pub node_delta: i64,
    pub changed: bool,
    pub failed_rescan_dirs: Vec<(PathBuf, u8)>,
}

/// Apply an `OverlayFlush` inside an already-open SQLite write transaction!
/// Performs O(1) directory renames via `live_nodes` override rows (no subtree rewrite),
/// updates `live_dir_frns` for newly created/moved/deleted directories, and walks only
/// directories explicitly moved into scope from excluded subtrees.
pub(super) fn apply_overlay_flush_tx(
    db: &Connection,
    scope: &Scope,
    shared: &Shared,
    state: &State,
    flush: &OverlayFlush,
) -> Result<OverlayFlushStats> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS live_dir_frns (
            frn INTEGER PRIMARY KEY,
            node_id INTEGER NOT NULL
         ) STRICT;",
    )?;
    prepare_reconciliation(db)?;
    let mut writer = Writer::new(db, false)?;
    let mut upsert_dir_frn =
        db.prepare("INSERT OR REPLACE INTO live_dir_frns (frn, node_id) VALUES (?1, ?2)")?;
    let mut delete_dir_frn = db.prepare("DELETE FROM live_dir_frns WHERE frn = ?1")?;

    let mut dir_cache = HashMap::<PathBuf, u64>::new();
    dir_cache.insert(scope.root.root.clone(), ROOT_ID);

    let ensure_dir_chain = |writer: &mut Writer<'_>,
                            dir_cache: &mut HashMap<PathBuf, u64>,
                            dir_path: &Path|
     -> Result<Option<u64>> {
        if let Some(&id) = dir_cache.get(dir_path) {
            return Ok(Some(id));
        }
        let Ok(rel) = dir_path.strip_prefix(&scope.root.root) else {
            return Ok(None);
        };
        let mut cur_id = ROOT_ID;
        let mut cur_path = scope.root.root.clone();
        for comp in rel.components() {
            let name = comp.as_os_str();
            cur_path.push(name);
            if let Some(&cached) = dir_cache.get(&cur_path) {
                cur_id = cached;
                continue;
            }
            if let Some(child) = writer.child(cur_id, name)? {
                cur_id = child.id;
                dir_cache.insert(cur_path.clone(), cur_id);
            } else {
                let (new_id, _) = writer.observe(cur_id, name, DIRECTORY, shared, None)?;
                cur_id = new_id;
                dir_cache.insert(cur_path.clone(), cur_id);
            }
        }
        Ok(Some(cur_id))
    };

    // 1. Apply O(1) directory moves first (single `live_nodes` override row per moved folder!).
    let mut extra_rescan_dirs = flush.rescan_dirs.clone();
    {
        let tombstones = packed::load_tombstones(db)?;
        let mut frn_resolver = packed::DirFrnPathResolver::new(db, state, &tombstones)?;
        for mv in &flush.moved_dirs {
            shared.checkpoint()?;
            let existing_id = if let Some(id) = frn_resolver.lookup_node_id(mv.frn)? {
                Some(id)
            } else if let Some((old_parent, old_name)) = mv.from.parent().zip(mv.from.file_name()) {
                let (pid, known) = writer.closest_parent_db(scope, old_parent)?;
                if known == old_parent {
                    writer.child(pid, old_name)?.map(|c| c.id)
                } else {
                    None
                }
            } else {
                None
            };
            let Some((new_parent_path, new_name)) = mv.to.parent().zip(mv.to.file_name()) else {
                continue;
            };
            let Some(new_parent_id) =
                ensure_dir_chain(&mut writer, &mut dir_cache, new_parent_path)?
            else {
                continue;
            };
            if let Some(node_id) = existing_id {
                let raw = filename_key(new_name);
                writer.move_existing_node(node_id, new_parent_id, new_name, &raw, mv.attributes)?;
                if mv.frn != 0 {
                    upsert_dir_frn.execute(params![mv.frn as i64, node_id as i64])?;
                }
                dir_cache.insert(mv.to.clone(), node_id);
            } else if mv.to.is_dir() {
                let (node_id, _) =
                    writer.observe(new_parent_id, new_name, mv.attributes, shared, None)?;
                if mv.frn != 0 {
                    upsert_dir_frn.execute(params![mv.frn as i64, node_id as i64])?;
                }
                dir_cache.insert(mv.to.clone(), node_id);
                extra_rescan_dirs.push((mv.to.clone(), 0));
            }
        }
    }

    // 2. Apply directory upserts first, then file upserts, then deletions!
    for (path, op) in &flush.paths {
        shared.checkpoint()?;
        let OverlayOp::Upsert {
            frn,
            attributes,
            is_dir,
            ..
        } = *op
        else {
            continue;
        };
        if !is_dir {
            continue;
        }
        let Some((parent_path, name)) = path.parent().zip(path.file_name()) else {
            continue;
        };
        if validate_name(name).is_err() {
            continue;
        }
        let Some(parent_id) = ensure_dir_chain(&mut writer, &mut dir_cache, parent_path)? else {
            continue;
        };
        let (node_id, _) = writer.observe(parent_id, name, attributes, shared, None)?;
        if physical_directory(attributes) {
            dir_cache.insert(path.clone(), node_id);
            if frn != 0 {
                upsert_dir_frn.execute(params![frn as i64, node_id as i64])?;
            }
        }
    }

    for (path, op) in &flush.paths {
        shared.checkpoint()?;
        let OverlayOp::Upsert {
            attributes,
            is_dir,
            ..
        } = *op
        else {
            continue;
        };
        if is_dir {
            continue;
        }
        let Some((parent_path, name)) = path.parent().zip(path.file_name()) else {
            continue;
        };
        if validate_name(name).is_err() {
            continue;
        }
        let Some(parent_id) = ensure_dir_chain(&mut writer, &mut dir_cache, parent_path)? else {
            continue;
        };
        writer.observe(parent_id, name, attributes, shared, None)?;
    }

    for (path, op) in &flush.paths {
        shared.checkpoint()?;
        let OverlayOp::Delete { frn, is_dir } = *op else {
            continue;
        };
        let Some((parent_path, name)) = path.parent().zip(path.file_name()) else {
            continue;
        };
        if validate_name(name).is_err() {
            continue;
        }
        let parent_id = if let Some(&id) = dir_cache.get(parent_path) {
            Some(id)
        } else {
            let (id, known) = writer.closest_parent_db(scope, parent_path)?;
            (known == parent_path).then_some(id)
        };
        if let Some(parent_id) = parent_id
            && let Some(child) = writer.child(parent_id, name)?
        {
            if is_dir || child.attributes & DIRECTORY != 0 {
                writer.prune(child.id, true, shared)?;
            }
            writer.delete_single_node(child.id)?;
        }
        if is_dir && frn != 0 {
            delete_dir_frn.execute([frn as i64])?;
        }
    }

    // 3. Persist any newly recorded directory FRNs and clean deleted directory FRNs.
    for (frn, path) in &flush.new_dir_frns {
        if *frn == 0 {
            continue;
        }
        if let Some(&node_id) = dir_cache.get(path) {
            upsert_dir_frn.execute(params![*frn as i64, node_id as i64])?;
        } else if let Some((parent_path, name)) = path.parent().zip(path.file_name()) {
            let (pid, known) = writer.closest_parent_db(scope, parent_path)?;
            if known == parent_path
                && let Some(child) = writer.child(pid, name)?
            {
                upsert_dir_frn.execute(params![*frn as i64, child.id as i64])?;
            }
        }
    }
    for &frn in &flush.deleted_dir_frns {
        if frn != 0 {
            delete_dir_frn.execute([frn as i64])?;
        }
    }

    // 4. Walk any directories moved into indexed scope from outside (rare).
    // Never silently drop directories that fail transiently (e.g. sharing locks, AccessDenied,
    // or partial enumeration with `skipped > 0`): return them in `failed_rescan_dirs` so the
    // caller persists them in SQLite and re-queues bounded retry across restarts.
    let mut failed_rescan_dirs = Vec::new();
    for (dir, attempts) in extra_rescan_dirs {
        shared.checkpoint()?;
        if !dir.starts_with(&scope.root.root) || scope.excluded(&dir) {
            continue;
        }
        match fs::symlink_metadata(&dir) {
            Ok(metadata) if physical_directory(metadata.file_attributes()) => {}
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => {
                failed_rescan_dirs.push((dir, attempts));
                continue;
            }
        }
        let (mut id, existing) = writer.closest_parent_db(scope, &dir)?;
        if existing != dir {
            let Some(ensured) = ensure_dir_chain(&mut writer, &mut dir_cache, &dir)? else {
                failed_rescan_dirs.push((dir, attempts));
                continue;
            };
            id = ensured;
        }
        let complete = writer
            .walk(
                scope,
                shared,
                id,
                &dir,
                true,
                &std::collections::BTreeSet::new(),
                None,
                None,
            )
            .is_ok_and(|(skipped, _)| skipped == 0);
        if !complete {
            // Propagate stop/volume-unmount interrupts; otherwise retain for bounded retry!
            shared.checkpoint()?;
            failed_rescan_dirs.push((dir, attempts));
        }
    }

    let node_delta = writer.node_delta;
    let changed = writer.changed;
    drop(upsert_dir_frn);
    drop(delete_dir_frn);
    drop(writer);
    db.execute_batch("DROP TABLE IF EXISTS live_seen;")?;
    Ok(OverlayFlushStats {
        node_delta,
        changed,
        failed_rescan_dirs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_filename_index::{LiveRoot, Snapshot, fold};
    use fm_platform_windows::{
        ntfs::{Journal, Volume},
        ntfs_service::{
            MftStreamEvent, NtfsServiceClient, StopSignal, UsnStreamBatch, UsnStreamRecord,
            VolumeProvider, VolumeSnapshotInfo, run_pipe_server,
        },
    };
    use std::{
        io,
        sync::{Arc, Condvar, Mutex, atomic::AtomicBool},
        thread,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    struct MockNtfsProvider {
        info: VolumeSnapshotInfo,
        end_journal: Journal,
        mft_entries: Vec<(u64, u64, u32, Vec<u8>)>,
        usn_batches: Mutex<Vec<UsnStreamBatch>>,
    }

    impl VolumeProvider for MockNtfsProvider {
        fn query_volume(&self, _drive: &str) -> io::Result<VolumeSnapshotInfo> {
            Ok(self.info.clone())
        }

        fn enum_mft(
            &self,
            _drive: &str,
            _stop_event: Option<*mut std::ffi::c_void>,
            on_event: &mut dyn FnMut(MftStreamEvent<'_>) -> io::Result<()>,
        ) -> io::Result<Journal> {
            on_event(MftStreamEvent::Start(&self.info))?;
            for (frn, parent_frn, attrs, name) in &self.mft_entries {
                on_event(MftStreamEvent::Record {
                    frn: *frn,
                    parent_frn: *parent_frn,
                    attrs: *attrs,
                    name,
                })?;
            }
            Ok(self.end_journal.clone())
        }

        fn read_usn(
            &self,
            _drive: &str,
            _journal_id: u64,
            start_usn: i64,
            _reason_mask: u32,
            _wait_ms: u32,
            _stop_event: Option<*mut std::ffi::c_void>,
        ) -> io::Result<UsnStreamBatch> {
            let mut batches = self.usn_batches.lock().unwrap();
            if let Some(pos) = batches.iter().position(|b| b.next_usn > start_usn) {
                Ok(batches.remove(pos))
            } else {
                Ok(UsnStreamBatch {
                    next_usn: start_usn,
                    records: Vec::new(),
                })
            }
        }
    }

    #[test]
    fn named_pipe_mft_build_usn_catchup_zero_write_overlay_o1_dir_move_and_compact() {
        let root_frn = 0x0005_0000_0000_0005u64;
        let docs_frn = 0x0001_0000_0000_0100u64;
        let alpha_frn = 0x0001_0000_0000_0200u64;
        let excl_frn = 0x0001_0000_0000_0300u64;
        let new_dir_frn = 0x0001_0000_0000_0400u64;
        let serial = 0x1234_5678u64;

        let vol = Volume {
            mount: PathBuf::from(r"C:\"),
            guid: r"\\?\Volume{11111111-2222-3333-4444-555555555555}\".into(),
            serial,
            filesystem: "NTFS".into(),
        };
        let start_journal = Journal {
            id: 9001,
            first: 0,
            lowest_valid: 0,
            next: 1000,
        };
        let end_journal = Journal {
            id: 9001,
            first: 0,
            lowest_valid: 0,
            next: 1200,
        };
        let provider = Arc::new(MockNtfsProvider {
            info: VolumeSnapshotInfo {
                volume: vol.clone(),
                root_frn,
                journal: start_journal,
                capacity: 32 * 1024 * 1024,
            },
            end_journal,
            mft_entries: vec![
                // NTFS internal metafile (< 16) must be skipped
                (11, root_frn, DIRECTORY, b"$Extend".to_vec()),
                // Out-of-order MFT entries (files before dirs)
                (0x1001, alpha_frn, 0x20, b"preexisting-report.pdf".to_vec()),
                (0x1002, docs_frn, 0x20, b"remove-me.txt".to_vec()),
                (0x1003, excl_frn, 0x20, b"secret-excluded.pdf".to_vec()),
                (alpha_frn, docs_frn, DIRECTORY, b"Alpha".to_vec()),
                (docs_frn, root_frn, DIRECTORY, b"Docs".to_vec()),
                (excl_frn, root_frn, DIRECTORY, b"Excluded".to_vec()),
            ],
            usn_batches: Mutex::new(vec![
                // Batch 1: mid-scan catch-up USN record (1000..1200)
                UsnStreamBatch {
                    next_usn: 1200,
                    records: vec![UsnStreamRecord {
                        frn: 0x1004,
                        parent_frn: docs_frn,
                        usn: 1100,
                        reason: super::super::overlay::USN_REASON_FILE_CREATE,
                        attributes: 0x20,
                        name: b"created-during-mft.md".to_vec(),
                    }],
                },
                // Batch 2: live post-build USN stream (1200..1800)
                UsnStreamBatch {
                    next_usn: 1800,
                    records: vec![
                        // O(1) directory rename: C:\Docs\Alpha -> C:\Docs\Beta
                        UsnStreamRecord {
                            frn: alpha_frn,
                            parent_frn: docs_frn,
                            usn: 1300,
                            reason: super::super::overlay::USN_REASON_RENAME_OLD_NAME,
                            attributes: DIRECTORY,
                            name: b"Alpha".to_vec(),
                        },
                        UsnStreamRecord {
                            frn: alpha_frn,
                            parent_frn: docs_frn,
                            usn: 1364,
                            reason: super::super::overlay::USN_REASON_RENAME_NEW_NAME,
                            attributes: DIRECTORY,
                            name: b"Beta".to_vec(),
                        },
                        // Create a new subdirectory inside Beta + file inside it
                        UsnStreamRecord {
                            frn: new_dir_frn,
                            parent_frn: alpha_frn,
                            usn: 1428,
                            reason: super::super::overlay::USN_REASON_FILE_CREATE,
                            attributes: DIRECTORY,
                            name: b"SubNew".to_vec(),
                        },
                        UsnStreamRecord {
                            frn: 0x1005,
                            parent_frn: new_dir_frn,
                            usn: 1492,
                            reason: super::super::overlay::USN_REASON_FILE_CREATE,
                            attributes: 0x20,
                            name: "周杰伦-新歌.flac".as_bytes().to_vec(),
                        },
                        // Delete remove-me.txt
                        UsnStreamRecord {
                            frn: 0x1002,
                            parent_frn: docs_frn,
                            usn: 1556,
                            reason: super::super::overlay::USN_REASON_FILE_DELETE,
                            attributes: 0x20,
                            name: b"remove-me.txt".to_vec(),
                        },
                    ],
                },
            ]),
        });

        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let pipe_name = format!(r"\\.\pipe\FilesMateMftTest-{}-{nonce}", std::process::id());
        let stop_server = StopSignal::new().unwrap();
        let stop_clone = stop_server.clone();
        let pipe_clone = pipe_name.clone();
        let prov_clone = provider.clone();
        let server_thread = thread::spawn(move || {
            let _ = run_pipe_server(&pipe_clone, prov_clone, stop_clone);
        });
        let mut client = None;
        for _ in 0..40 {
            if let Ok(c) = NtfsServiceClient::connect_named(&pipe_name, 500) {
                client = Some(c);
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        let client = client.expect("connect to test NTFS pipe");
        let mut source = NtfsSource::Service {
            client,
            drive: r"C:\".into(),
        };

        let temp_dir = std::env::temp_dir().join(format!("fm-mft-e2e-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let db_path = temp_dir.join(crate::native_filename_index::DATABASE);
        let mut db = Connection::open(&db_path).unwrap();
        db.execute_batch(
            "PRAGMA page_size = 8192;
             PRAGMA application_id = 1179471433;
             PRAGMA user_version = 9;",
        )
        .unwrap();
        db.execute_batch(include_str!("schema_v7.sql")).unwrap();
        db.execute("INSERT INTO live_format (id) VALUES (?1)", [super::super::LIVE_FORMAT_VERSION])
            .unwrap();

        let scope = Scope::new(
            LiveRoot::local(
                PathBuf::from(r"C:\"),
                temp_dir.clone(),
                vec![PathBuf::from(r"C:\Excluded")],
            ),
            &HashSet::new(),
        )
        .unwrap();
        let shared = Shared {
            stop: AtomicBool::new(false),
            state: Mutex::new(Vec::new()),
            wake: Condvar::new(),
        };
        let root_id = FileId {
            volume: serial,
            object: root_frn,
        };

        // 1. Single-pass MFT build + atomic mid-scan USN catch-up!
        let build = {
            let tx = db.transaction().unwrap();
            let b = build_from_source(&tx, &scope, root_id, &shared, &mut source, None)
                .unwrap()
                .expect("MFT build succeeded");
            write_state(
                &tx,
                &State {
                    root: PathBuf::from(r"C:\"),
                    root_id: ROOT_ID,
                    source: super::super::Source::Live {
                        directory: root_id,
                        excluded: scope.excluded.clone(),
                        journal_volume: Some(vol.clone()),
                        network: false,
                        last_synced_unix_ms: None,
                        pending_rescan_dirs: Vec::new(),
                    },
                    checkpoint: Some(super::super::Checkpoint {
                        journal_id: b.cursor.journal_id,
                        next_usn: b.cursor.next_usn,
                    }),
                    revision: 1,
                    indexed_entries: Some(b.entries as u64),
                },
            )
            .unwrap();
            tx.commit().unwrap();
            b
        };
        assert_eq!(build.cursor.next_usn, 1200);
        // Docs, Alpha, preexisting-report.pdf, remove-me.txt + created-during-mft.md = 5
        assert_eq!(build.entries, 5);

        let search_db = |q: &str| -> Vec<PathBuf> {
            let snap = Snapshot::open(&temp_dir).unwrap();
            snap.search(q, 50)
                .unwrap()
                .into_iter()
                .map(|m| m.path)
                .collect()
        };
        assert_eq!(search_db("created-during-mft"), [PathBuf::from(r"C:\Docs\created-during-mft.md")]);
        assert!(search_db("secret-excluded").is_empty());
        assert!(search_db("$Extend").is_empty());

        // 2. Receive live USN stream over Named Pipe into LiveOverlay with ZERO SQLite writes!
        let rev_before = Snapshot::open(&temp_dir).unwrap().revision().unwrap();
        let batch = source.read_usn(9001, 1200, REALTIME_USN_MASK, 0, None).unwrap();
        assert_eq!(batch.next_usn, 1800);
        assert_eq!(batch.records.len(), 5);

        let mut overlay = LiveOverlay::default();
        overlay.activate(build.cursor.clone());
        {
            let snap = Snapshot::open(&temp_dir).unwrap();
            let st = super::super::state(&snap.0).unwrap();
            let tb = packed::load_tombstones(&snap.0).unwrap();
            let mut resolver = packed::DirFrnPathResolver::new(&snap.0, &st, &tb).unwrap();
            let stats = overlay
                .apply_records(&scope, &batch.records, batch.next_usn, Instant::now(), |frn| {
                    resolver.resolve_dir_path(frn)
                })
                .unwrap();
            assert_eq!(stats.applied, 5);
        }
        // Assert ZERO SQLite writes occurred while overlay immediately exposes every change!
        assert_eq!(Snapshot::open(&temp_dir).unwrap().revision().unwrap(), rev_before);
        let mut live_paths = std::collections::BTreeMap::new();
        let mut live_moves = Vec::new();
        overlay.export_view(&mut live_paths, &mut live_moves);
        assert_eq!(live_moves, vec![(PathBuf::from(r"C:\Docs\Alpha"), PathBuf::from(r"C:\Docs\Beta"))]);
        assert_eq!(live_paths.get(Path::new(r"C:\Docs\Beta\SubNew\周杰伦-新歌.flac")), Some(&true));
        assert_eq!(live_paths.get(Path::new(r"C:\Docs\remove-me.txt")), Some(&false));

        // 3. Flush overlay in ONE SQLite transaction (simulating 30-min lazy flush or clean shutdown)!
        let flush = overlay.take_flush().unwrap();
        {
            let tx = db.transaction().unwrap();
            let st = super::super::state(&tx).unwrap();
            let stats = apply_overlay_flush_tx(&tx, &scope, &shared, &st, &flush).unwrap();
            assert!(stats.changed);
            let mut next_st = st;
            next_st.revision += 1;
            next_st.checkpoint = Some(super::super::Checkpoint {
                journal_id: flush.cursor.journal_id,
                next_usn: flush.cursor.next_usn,
            });
            write_state(&tx, &next_st).unwrap();
            tx.commit().unwrap();
        }
        // Verify O(1) directory rename on disk: preexisting-report.pdf now lives under C:\Docs\Beta!
        assert_eq!(
            search_db("preexisting-report"),
            [PathBuf::from(r"C:\Docs\Beta\preexisting-report.pdf")]
        );
        assert_eq!(
            search_db("周杰伦"),
            [PathBuf::from(r"C:\Docs\Beta\SubNew\周杰伦-新歌.flac")]
        );
        assert!(search_db("remove-me").is_empty());
        assert!(search_db("alpha").is_empty());
        assert_eq!(search_db("beta"), [PathBuf::from(r"C:\Docs\Beta")]);

        // Verify live_dir_frns + dir_frn_blocks resolve BOTH renamed Alpha->Beta AND brand-new SubNew!
        {
            let snap = Snapshot::open(&temp_dir).unwrap();
            let st = super::super::state(&snap.0).unwrap();
            let tb = packed::load_tombstones(&snap.0).unwrap();
            let mut resolver = packed::DirFrnPathResolver::new(&snap.0, &st, &tb).unwrap();
            assert_eq!(resolver.resolve_dir_path(alpha_frn).unwrap(), Some(PathBuf::from(r"C:\Docs\Beta")));
            assert_eq!(resolver.resolve_dir_path(new_dir_frn).unwrap(), Some(PathBuf::from(r"C:\Docs\Beta\SubNew")));
        }

        // 4. Compact and verify ALL renamed paths + FRN mappings survive!
        {
            let tx = db.transaction().unwrap();
            packed::compact(&tx, || Ok(())).unwrap();
            tx.commit().unwrap();
        }
        assert_eq!(
            search_db("preexisting-report"),
            [PathBuf::from(r"C:\Docs\Beta\preexisting-report.pdf")]
        );
        assert_eq!(
            search_db("周杰伦"),
            [PathBuf::from(r"C:\Docs\Beta\SubNew\周杰伦-新歌.flac")]
        );
        {
            let snap = Snapshot::open(&temp_dir).unwrap();
            let st = super::super::state(&snap.0).unwrap();
            let tb = packed::load_tombstones(&snap.0).unwrap();
            let mut resolver = packed::DirFrnPathResolver::new(&snap.0, &st, &tb).unwrap();
            assert_eq!(resolver.resolve_dir_path(alpha_frn).unwrap(), Some(PathBuf::from(r"C:\Docs\Beta")));
            assert_eq!(resolver.resolve_dir_path(new_dir_frn).unwrap(), Some(PathBuf::from(r"C:\Docs\Beta\SubNew")));
        }

        drop(source);
        stop_server.stop();
        let _ = server_thread.join();
        drop(db);
        let _ = std::fs::remove_dir_all(&temp_dir);
        let _ = fold("");
    }

    #[test]
    fn incremental_journal_publish_preserves_pending_rescan_dirs_and_flush_ensures_missing_parent() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root_dir =
            std::env::temp_dir().join(format!("fm-rescan-persist-root-{}-{nonce}", std::process::id()));
        let store_dir =
            std::env::temp_dir().join(format!("fm-rescan-persist-store-{}-{nonce}", std::process::id()));
        let moved_in = root_dir.join("MovedIn").join("Sub");
        fs::create_dir_all(&moved_in).unwrap();
        fs::write(moved_in.join("discovered_after_retry.txt"), b"ok").unwrap();
        fs::create_dir_all(&store_dir).unwrap();

        let scope = Scope::new(
            LiveRoot::local(root_dir.clone(), store_dir.clone(), Vec::new()),
            &HashSet::new(),
        )
        .unwrap();
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            state: Mutex::new(vec![super::super::Mailbox::new(&scope)]),
            wake: Condvar::new(),
        });

        // 1. Build initial baseline store.
        super::super::store::publish(
            &scope,
            super::super::Job::Full,
            0,
            shared.clone(),
            None,
            true,
        )
        .unwrap();

        // 2. Inject a persisted `pending_rescan_dirs` entry into snapshot state (simulating an
        //    earlier failed rescan walk persisted before shutdown).
        let pending_dir = root_dir.join("PendingUnwalked");
        {
            let db_path = store_dir.join(crate::native_filename_index::DATABASE);
            let db = Connection::open(&db_path).unwrap();
            let mut st = super::super::state(&db).unwrap();
            if let super::super::Source::Live {
                pending_rescan_dirs,
                ..
            } = &mut st.source
            {
                *pending_rescan_dirs = vec![pending_dir.clone()];
            }
            write_state(&db, &st).unwrap();
        }

        // 3. Run an incremental `Job::Changes` publish (analogous to restart `Job::Journal`
        //    incremental publish) and verify `pending_rescan_dirs` is NOT wiped!
        let extra_file = root_dir.join("incremental_change.txt");
        fs::write(&extra_file, b"inc").unwrap();
        let mut changes = std::collections::BTreeMap::new();
        changes.insert(
            extra_file,
            super::super::Change {
                moved_in: false,
                metadata: false,
                structural: true,
                present: Some(true),
            },
        );
        super::super::store::publish(
            &scope,
            super::super::Job::Changes(Arc::new(super::super::Batch::Paths(changes))),
            0,
            shared.clone(),
            None,
            true,
        )
        .unwrap();
        let saved_after_inc = super::super::store::reusable(&scope).unwrap().unwrap();
        assert_eq!(
            super::super::store::saved_pending_rescan_dirs(&saved_after_inc),
            vec![pending_dir.clone()],
            "incremental publish must preserve persisted pending_rescan_dirs across restart"
        );

        // 4. Verify `apply_overlay_flush_tx` ensures missing directory chain for a queued
        //    rescan dir (e.g. rolled-up or re-seeded after restart) and walks its files!
        let new_moved = root_dir.join("RolledUpNew").join("Leaf");
        fs::create_dir_all(&new_moved).unwrap();
        fs::write(new_moved.join("found_via_rescan.txt"), b"ok").unwrap();
        let flush = OverlayFlush {
            paths: std::collections::BTreeMap::new(),
            moved_dirs: Vec::new(),
            rescan_dirs: vec![(new_moved.clone(), 0)],
            deferred_muted_dirs: vec![pending_dir.clone()],
            rescan_overflow: false,
            new_dir_frns: Vec::new(),
            deleted_dir_frns: Vec::new(),
            cursor: Cursor {
                volume: Volume {
                    mount: root_dir.clone(),
                    guid: "test-vol".into(),
                    serial: 1,
                    filesystem: "NTFS".into(),
                },
                journal_id: 1,
                next_usn: 200,
            },
        };
        let outcome = super::super::store::flush_overlay(&scope, 0, &shared, &flush).unwrap();
        assert!(outcome.failed_rescan_dirs.is_empty());
        assert!(outcome.changed);
        let saved_after_flush = super::super::store::reusable(&scope).unwrap().unwrap();
        assert_eq!(
            super::super::store::saved_pending_rescan_dirs(&saved_after_flush),
            vec![pending_dir]
        );
        assert_eq!(saved_after_flush.checkpoint.unwrap().next_usn, 200);
        let snap = Snapshot::open(&store_dir).unwrap();
        let hits: Vec<PathBuf> = snap
            .search("found_via_rescan.txt", 10)
            .unwrap()
            .into_iter()
            .map(|m| m.path)
            .collect();
        assert_eq!(hits, vec![new_moved.join("found_via_rescan.txt")]);

        // 5. Full rebuild clears `pending_rescan_dirs`.
        super::super::store::publish(
            &scope,
            super::super::Job::Full,
            0,
            shared,
            None,
            true,
        )
        .unwrap();
        let saved_after_full = super::super::store::reusable(&scope).unwrap().unwrap();
        assert!(super::super::store::saved_pending_rescan_dirs(&saved_after_full).is_empty());

        let _ = fs::remove_dir_all(&root_dir);
        let _ = fs::remove_dir_all(&store_dir);
    }
}
