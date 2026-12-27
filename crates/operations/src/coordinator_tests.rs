use super::coordinator::*;
use fm_contracts::*;
use fm_platform_windows as platform;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
static IDS: AtomicU64 = AtomicU64::new(1);
struct Fixture {
    root: PathBuf,
    coordinator: Coordinator,
    second: Option<PathBuf>,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "fm-m3-test-{}-{}",
            std::process::id(),
            IDS.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir(root.join("dst")).unwrap();
        let mut roots = vec![root.clone()];
        let second = std::env::var_os("FM_M3_CROSS_SAMPLE")
            .map(|base| PathBuf::from(base).join(root.file_name().unwrap()));
        if let Some(second) = &second {
            fs::create_dir_all(second.join("dst")).unwrap();
            roots.push(second.clone());
        }
        let coordinator = Coordinator::new(roots, &root.join("journal.jsonl")).unwrap();
        Self {
            root,
            coordinator,
            second,
        }
    }
    fn request(&self, command: FileCommand, sources: &[&str], target: &Path) -> FileRequest {
        FileRequest {
            schema: OPERATION_SCHEMA,
            command,
            captured: OperationIntent {
                id: IDS.fetch_add(1, Ordering::Relaxed),
                origin: CommandOrigin::Keyboard,
                kind: OperationKind::Copy,
                sources: sources
                    .iter()
                    .map(|p| platform::locate(&self.root.join(p)).unwrap())
                    .collect(),
                target: platform::locate(target).unwrap(),
            },
        }
    }
    fn run(&mut self, r: &FileRequest) -> FileReport {
        self.coordinator
            .run(r, &Cancel::default(), |_| {}, |_| ConflictChoice::Skip)
    }
    fn undo(&mut self) -> FileReport {
        let r = self.request(FileCommand::Undo, &[], &self.root);
        self.run(&r)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Exclusive fixture paths, verified descendants; never delete a drive or shared root.
        assert_eq!(self.root.parent().unwrap(), std::env::temp_dir());
        let _ = fs::remove_dir_all(&self.root);
        if let Some(second) = &self.second {
            let base = PathBuf::from(std::env::var_os("FM_M3_CROSS_SAMPLE").unwrap());
            assert_eq!(second.parent(), Some(base.as_path()));
            let _ = fs::remove_dir_all(second);
        }
    }
}
fn completed(report: &FileReport) {
    assert!(!report.items.is_empty(), "{report:?}");
    assert!(
        report
            .items
            .iter()
            .all(|r| matches!(r.state, ItemState::Complete)),
        "{report:?}"
    );
}
#[test]
fn m3_native_recycle_restore_and_create_undo() {
    let mut f = Fixture::new();
    let src = f.root.join("src");
    let create = f.request(
        FileCommand::Create {
            name: "中文-new.txt".into(),
            directory: false,
        },
        &[],
        &src,
    );
    completed(&f.run(&create));
    let original = platform::locate(&src.join("中文-new.txt")).unwrap();
    fs::write(&original.path, b"sample contents").unwrap();
    let delete = f.request(FileCommand::Recycle, &["src/中文-new.txt"], &src);
    let report = f.run(&delete);
    completed(&report);
    assert!(report.items[0].source_removed);
    assert!(!original.path.exists());
    let recycled = report.items[0].destination.as_ref().unwrap();
    assert_eq!(platform::locate(&recycled.path).unwrap().id, original.id);
    completed(&f.undo());
    assert_eq!(fs::read(&original.path).unwrap(), b"sample contents");
    assert_eq!(platform::locate(&original.path).unwrap().id, original.id);
    // The earlier create receipt no longer matches edited content, so it cannot erase it.
    assert!(matches!(f.undo().items[0].state, ItemState::Failed(_)));
    assert!(original.path.exists());
    let create_dir = f.request(
        FileCommand::Create {
            name: "empty-folder".into(),
            directory: true,
        },
        &[],
        &src,
    );
    completed(&f.run(&create_dir));
    completed(&f.undo());
    assert!(!src.join("empty-folder").exists());
}
#[test]
fn m3_recursive_copy_move_and_identity_undo() {
    let mut f = Fixture::new();
    let source = f.root.join("src/tree");
    fs::create_dir_all(source.join("nested/empty")).unwrap();
    fs::write(source.join("中文.txt"), b"one").unwrap();
    fs::write(source.join("nested/two.bin"), vec![23u8; 300_000]).unwrap();
    let captured = platform::locate(&source).unwrap();
    let dst = f.root.join("dst");
    let copy = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/tree"],
        &dst,
    );
    completed(&f.run(&copy));
    assert_eq!(
        fs::read(dst.join("tree/nested/two.bin")).unwrap(),
        vec![23; 300_000]
    );
    assert!(dst.join("tree/nested/empty").is_dir());
    assert_ne!(platform::locate(&dst.join("tree")).unwrap().id, captured.id);
    completed(&f.undo());
    assert!(!dst.join("tree").exists());
    assert!(source.exists());
    let mov = f.request(
        FileCommand::Transfer(OperationKind::Move),
        &["src/tree"],
        &dst,
    );
    completed(&f.run(&mov));
    assert_eq!(platform::locate(&dst.join("tree")).unwrap().id, captured.id);
    assert!(!source.exists());
    completed(&f.undo());
    assert_eq!(platform::locate(&source).unwrap().id, captured.id);
    assert!(!dst.join("tree").exists());
}
#[test]
fn m3_conflicts_skip_keep_both_replace_and_guarded_undo() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a.txt"), b"new").unwrap();
    fs::write(f.root.join("dst/a.txt"), b"old").unwrap();
    let dst = f.root.join("dst");
    let mut request = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/a.txt"],
        &dst,
    );
    assert!(matches!(f.run(&request).items[0].state, ItemState::Skipped));
    request.captured.id = IDS.fetch_add(1, Ordering::Relaxed);
    let keep = f.coordinator.run(
        &request,
        &Cancel::default(),
        |_| {},
        |_| ConflictChoice::KeepBoth,
    );
    completed(&keep);
    assert_eq!(fs::read(dst.join("a (1).txt")).unwrap(), b"new");
    completed(&f.undo());
    let old = platform::locate(&dst.join("a.txt")).unwrap();
    request.captured.id = IDS.fetch_add(1, Ordering::Relaxed);
    let replaced = f.coordinator.run(
        &request,
        &Cancel::default(),
        |_| {},
        |_| ConflictChoice::Replace,
    );
    completed(&replaced);
    assert_eq!(fs::read(dst.join("a.txt")).unwrap(), b"new");
    completed(&f.undo());
    assert_eq!(platform::locate(&dst.join("a.txt")).unwrap().id, old.id);
    assert_eq!(fs::read(dst.join("a.txt")).unwrap(), b"old");
    let dst2 = f.root.join("dst2");
    fs::create_dir(&dst2).unwrap();
    let copied = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/a.txt"],
        &dst2,
    );
    completed(&f.run(&copied));
    fs::write(dst2.join("a.txt"), b"edited by another owner").unwrap();
    assert!(matches!(f.undo().items[0].state, ItemState::Failed(_)));
    assert_eq!(
        fs::read(dst2.join("a.txt")).unwrap(),
        b"edited by another owner"
    );
}
#[test]
fn copy_to_same_directory_creates_numbered_files_and_folders_with_guarded_undo() {
    let mut f = Fixture::new();
    let parent = f.root.join("src");
    let original = parent.join("说明.txt");
    fs::write(&original, b"file").unwrap();
    fs::write(parent.join("说明 (1).txt"), b"existing").unwrap();
    fs::create_dir_all(parent.join("资料.v1/nested")).unwrap();
    fs::write(parent.join("资料.v1/nested/item.txt"), b"folder item").unwrap();
    let original_id = platform::locate(&original).unwrap().id;

    for (number, folder_suffix) in [(2, 1), (3, 2)] {
        let request = f.request(FileCommand::Transfer(OperationKind::Copy),
            &["src/说明.txt", "src/资料.v1"], &parent);
        let report = f.coordinator.run(&request, &Cancel::default(), |_| {},
            |_| panic!("copying the same object must not prompt for replacement"));
        completed(&report);
        let copy = parent.join(format!("说明 ({number}).txt"));
        assert_eq!(fs::read(&copy).unwrap(), b"file");
        assert_ne!(platform::locate(&copy).unwrap().id, original_id);
        assert_eq!(fs::read(parent.join(format!("资料.v1 ({folder_suffix})/nested/item.txt"))).unwrap(),
            b"folder item");
        assert!(report.items.iter().all(|item| item.undoable && !item.source_removed));
    }

    completed(&f.undo());
    assert!(!parent.join("说明 (3).txt").exists());
    assert!(!parent.join("资料.v1 (2)").exists());
    assert_eq!(fs::read(parent.join("说明 (1).txt")).unwrap(), b"existing");
    assert_eq!(platform::locate(&original).unwrap().id, original_id);
    assert_eq!(fs::read(parent.join("资料.v1/nested/item.txt")).unwrap(), b"folder item");
}

#[test]
fn numbered_copy_retries_a_late_collision_without_replacing_the_other_file() {
    let mut f = Fixture::new();
    let parent = f.root.join("src");
    fs::write(parent.join("archive.tar.gz"), b"source").unwrap();
    let request = f.request(FileCommand::Transfer(OperationKind::Copy), &["src/archive.tar.gz"], &parent);
    let report = f.coordinator.run(&request, &Cancel::default(), |event| {
        if let Some(OperationProgressDetail::Destination { path }) = event.detail {
            assert_eq!(path.file_name().unwrap(), "archive (1).tar.gz");
            fs::write(path, b"new arrival").unwrap();
        }
    }, |_| panic!("a numbered sibling was expected"));
    completed(&report);
    assert_eq!(fs::read(parent.join("archive (1).tar.gz")).unwrap(), b"new arrival");
    assert_eq!(fs::read(parent.join("archive (2).tar.gz")).unwrap(), b"source");
    completed(&f.undo());
    assert!(!parent.join("archive (2).tar.gz").exists());
    assert_eq!(fs::read(parent.join("archive (1).tar.gz")).unwrap(), b"new arrival");
}

#[test]
fn m3_cancellation_reports_completed_and_every_unattempted_source() {
    let mut f = Fixture::new();
    for name in ["a", "b", "c"] {
        fs::write(f.root.join("src").join(name), vec![7; 300_000]).unwrap();
    }
    let dst = f.root.join("dst");
    let request = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/a", "src/b", "src/c"],
        &dst,
    );
    let cancel = Cancel::default();
    let report = f.coordinator.run(
        &request,
        &cancel,
        |p| {
            if p.phase == "preflight item 2" {
                cancel.cancel();
            }
        },
        |_| ConflictChoice::Skip,
    );
    assert_eq!(report.items.len(), 3);
    assert!(matches!(report.items[0].state, ItemState::Complete));
    assert!(
        report.items[1..]
            .iter()
            .all(|r| matches!(r.state, ItemState::Cancelled))
    );
    assert!(dst.join("a").exists());
    assert!(!dst.join("b").exists());
    assert!(!dst.join("c").exists());
    assert!(f.root.join("src/a").exists());
    completed(&f.undo());
    let cancel = Cancel::default();
    let request = f.request(FileCommand::Transfer(OperationKind::Move), &["src/a"], &dst);
    // Same-volume move is atomic; cancellation before commit leaves the original in place.
    let report = f.coordinator.run(
        &request,
        &cancel,
        |_| cancel.cancel(),
        |_| ConflictChoice::Skip,
    );
    assert!(matches!(report.items[0].state, ItemState::Cancelled));
    assert!(f.root.join("src/a").exists());
}
#[test]
fn m3_stale_source_target_conflict_and_rename_snapshot_rejected() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a.txt"), b"source").unwrap();
    let dst = f.root.join("dst");
    let request = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/a.txt"],
        &dst,
    );
    fs::rename(f.root.join("src/a.txt"), f.root.join("src/retained.txt")).unwrap();
    fs::write(f.root.join("src/a.txt"), b"replacement").unwrap();
    assert!(matches!(
        f.run(&request).items[0].state,
        ItemState::Failed(_)
    ));
    assert!(!dst.join("a.txt").exists());
    let request = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/a.txt"],
        &dst,
    );
    fs::rename(&dst, f.root.join("old-dst")).unwrap();
    fs::create_dir(&dst).unwrap();
    assert!(matches!(
        f.run(&request).items[0].state,
        ItemState::Failed(_)
    ));
    assert!(!dst.join("a.txt").exists());
    let src = f.root.join("src");
    let rename = f.request(
        FileCommand::Rename {
            name: "renamed.txt".into(),
        },
        &["src/a.txt"],
        &src,
    );
    let id = rename.captured.sources[0].id;
    completed(&f.run(&rename));
    assert_eq!(platform::locate(&src.join("renamed.txt")).unwrap().id, id);
    fs::write(src.join("a.txt"), b"occupied").unwrap();
    assert!(matches!(f.undo().items[0].state, ItemState::Failed(_)));
    assert!(src.join("renamed.txt").exists());
    assert_eq!(fs::read(src.join("a.txt")).unwrap(), b"occupied");
}
#[test]
fn m3_root_overlap_name_and_descendant_boundaries() {
    let mut f = Fixture::new();
    let src = f.root.join("src");
    fs::create_dir(src.join("tree")).unwrap();
    let subtree = src.join("tree");
    let request = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/tree"],
        &subtree,
    );
    assert!(matches!(
        f.run(&request).items[0].state,
        ItemState::Failed(_)
    ));
    let overlap = f.request(FileCommand::Recycle, &["src", "src/tree"], &f.root);
    assert!(overlap.captured.sources.len() == 2);
    assert!(
        f.run(&overlap)
            .items
            .iter()
            .all(|r| matches!(r.state, ItemState::Failed(_)))
    );
    assert!(src.exists());
    for name in ["..", "../outside", "CON.txt", "a:", "tail.", "LPT1.bin"] {
        assert!(validate_name(name).is_err(), "{name}");
    }
    assert!(validate_name("中文 emoji 🌳.txt").is_ok());
    let root = f.request(FileCommand::Recycle, &[""], &f.root);
    assert!(matches!(f.run(&root).items[0].state, ItemState::Failed(_)));
    assert!(f.root.exists());
}
#[test]
#[ignore = "Requires FM_M3_CROSS_SAMPLE on a second NTFS volume"]
fn m3_cross_volume_tree_move_is_undoable() {

    let mut f=Fixture::new();let second=f.second.clone().expect("Explicit cross-volume fixture required");let dst=second.join("dst");
    fs::create_dir_all(f.root.join("src/tree/sub")).unwrap();fs::write(f.root.join("src/tree/sub/data"),b"owned tree").unwrap();
    let r=f.request(FileCommand::Transfer(OperationKind::Move),&["src/tree"],&dst);let original=r.captured.sources[0].clone();
    assert_ne!(original.id.volume,r.captured.target.id.volume);let report=f.run(&r);
    completed(&report);
    assert!(!original.path.exists());
    assert_eq!(fs::read(dst.join("tree/sub/data")).unwrap(),b"owned tree");
    completed(&f.undo());
    assert_eq!(platform::locate(&original.path).unwrap(),original);
    assert!(!dst.join("tree").exists());
}
#[test]
fn m3_alternate_streams_case_rename_and_conflict_edit_guard() {
    let mut f = Fixture::new();
    let src = f.root.join("src");
    let dst = f.root.join("dst");
    fs::write(src.join("case.txt"), b"base data").unwrap();
    let id = platform::locate(&src.join("case.txt")).unwrap().id;
    let request = f.request(
        FileCommand::Rename {
            name: "CASE.txt".into(),
        },
        &["src/case.txt"],
        &src,
    );
    completed(&f.run(&request));
    assert_eq!(platform::locate(&src.join("CASE.txt")).unwrap().id, id);
    completed(&f.undo());
    fs::write(src.join("case.txt:private-stream"), b"must not be lost").unwrap();
    let request = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/case.txt"],
        &dst,
    );
    completed(&f.run(&request));
    assert_eq!(fs::read(dst.join("case.txt:private-stream")).unwrap(), b"must not be lost");
    assert_eq!(fs::read(src.join("case.txt:private-stream")).unwrap(), b"must not be lost");
    let old_modified = fs::metadata(dst.join("case.txt")).unwrap().modified().unwrap();
    fs::write(dst.join("case.txt:private-stream"), b"must not be gone").unwrap();
    fs::OpenOptions::new().write(true).open(dst.join("case.txt")).unwrap()
        .set_times(fs::FileTimes::new().set_modified(old_modified)).unwrap();
    let report = f.undo();
    assert!(report.items.iter().any(|item| matches!(&item.state, ItemState::Failed(_))), "{report:?}");
    assert_eq!(fs::read(dst.join("case.txt:private-stream")).unwrap(), b"must not be gone");
    fs::write(src.join("other.txt"), b"new").unwrap();
    fs::write(dst.join("other.txt"), b"before choice").unwrap();
    let request = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/other.txt"],
        &dst,
    );
    let report = f.coordinator.run(
        &request,
        &Cancel::default(),
        |_| {},
        |_| {
            fs::write(dst.join("other.txt"), b"edited during choice").unwrap();
            ConflictChoice::Replace
        },
    );
    assert!(matches!(report.items[0].state, ItemState::Failed(_)));
    assert_eq!(
        fs::read(dst.join("other.txt")).unwrap(),
        b"edited during choice"
    );
}
#[test]
fn m3_undo_original_parent_replacement_guard() {
    let mut f = Fixture::new();
    let src = f.root.join("src");
    let dst = f.root.join("dst");
    fs::write(src.join("a.txt"), b"original").unwrap();
    let request = f.request(
        FileCommand::Transfer(OperationKind::Move),
        &["src/a.txt"],
        &dst,
    );
    completed(&f.run(&request));
    fs::rename(&src, f.root.join("retained-src")).unwrap();
    fs::create_dir(&src).unwrap();
    assert!(matches!(f.undo().items[0].state, ItemState::Failed(_)));
    assert!(dst.join("a.txt").exists());
    assert!(!src.join("a.txt").exists());
}
fn same_volume_source_edit_before_commit_is_refused(edit_during_conflict: bool) {
    for moving in [true, false] {
        let mut f = Fixture::new();
        let source = f.root.join("src/item.txt");
        fs::write(&source, b"captured content").unwrap();
        let source_id = platform::locate(&source).unwrap().id;
        let source_modified = fs::metadata(&source).unwrap().modified().unwrap();
        let target = f.root.join(if moving { "dst" } else { "src" });
        let name = if moving { "item.txt" } else { "renamed.txt" };
        let occupied = target.join(name);
        if edit_during_conflict {
            fs::write(&occupied, b"existing destination").unwrap();
        }
        let command = if moving {
            FileCommand::Transfer(OperationKind::Move)
        } else {
            FileCommand::Rename { name: name.into() }
        };
        let request = f.request(command, &["src/item.txt"], &target);
        assert_eq!(request.captured.sources[0].id.volume, request.captured.target.id.volume);
        let edits = std::cell::Cell::new(0);
        let edit_source = || {
            // Preserve identity, length and modified time: the content digest
            // must bind the preflight proof to the actual object being moved.
            fs::write(&source, b"changed content!").unwrap();
            fs::OpenOptions::new().write(true).open(&source).unwrap()
                .set_times(fs::FileTimes::new().set_modified(source_modified)).unwrap();
            edits.set(edits.get() + 1);
        };
        let report = f.coordinator.run(
            &request,
            &Cancel::default(),
            |p| {
                if !edit_during_conflict
                    && matches!(p.detail, Some(OperationProgressDetail::Destination { .. }))
                {
                    edit_source();
                }
            },
            |_| {
                assert!(edit_during_conflict);
                edit_source();
                ConflictChoice::KeepBoth
            },
        );
        assert_eq!(edits.get(), 1);
        assert_eq!(report.items.len(), 1);
        assert!(matches!(&report.items[0].state, ItemState::Failed(message)
            if message.contains("source tree changed before owned rename")), "{report:?}");
        assert!(report.items[0].destination.is_none());
        assert!(!report.items[0].source_removed);
        assert!(!report.items[0].undoable);
        assert!(report.changed.is_empty());
        assert_eq!(platform::locate(&source).unwrap().id, source_id);
        assert_eq!(fs::read(&source).unwrap(), b"changed content!");
        assert_eq!(fs::metadata(&source).unwrap().modified().unwrap(), source_modified);
        if edit_during_conflict {
            assert_eq!(fs::read(&occupied).unwrap(), b"existing destination");
            let keep_both = if moving { "item (1).txt" } else { "renamed (1).txt" };
            assert!(!target.join(keep_both).exists());
        } else {
            assert!(!occupied.exists());
        }
        let history = f.coordinator.history_snapshot();
        assert!(!history.outcome_unknown);
        assert!(!history.can_undo);
        assert_eq!(f.coordinator.undo_depth(), 0);
        let follow_up = f.request(
            FileCommand::Create { name: "after-source-edit.txt".into(), directory: false },
            &[],
            &target,
        );
        completed(&f.run(&follow_up));
        assert!(target.join("after-source-edit.txt").is_file());
    }
}

#[test]
fn m3_same_volume_source_edit_after_destination_is_refused_before_move_or_rename() {
    same_volume_source_edit_before_commit_is_refused(false);
}

#[test]
fn m3_same_volume_source_edit_during_conflict_is_refused_before_move_or_rename() {
    same_volume_source_edit_before_commit_is_refused(true);
}

fn same_volume_added_root_stream_before_commit_is_refused(edit_during_conflict: bool) {
    for moving in [true, false] {
        let mut f = Fixture::new();
        let source = f.root.join("src/streamed.txt");
        fs::write(&source, b"main stream data").unwrap();
        let original = platform::locate(&source).unwrap();
        let original_metadata = fs::metadata(&source).unwrap();
        let original_modified = original_metadata.modified().unwrap();
        let stream = source.with_file_name("streamed.txt:r4-owned");
        let target = f.root.join(if moving { "dst" } else { "src" });
        let name = if moving { "streamed.txt" } else { "renamed.txt" };
        let occupied = target.join(name);
        if edit_during_conflict {
            fs::write(&occupied, b"existing destination").unwrap();
        }
        let command = if moving {
            FileCommand::Transfer(OperationKind::Move)
        } else {
            FileCommand::Rename { name: name.into() }
        };
        let request = f.request(command, &["src/streamed.txt"], &target);
        assert_eq!(original.id.volume, request.captured.target.id.volume);
        let additions = std::cell::Cell::new(0);
        let add_stream = || {
            fs::write(&stream, b"owned alternate payload").unwrap();
            fs::OpenOptions::new().write(true).open(&source).unwrap()
                .set_times(fs::FileTimes::new().set_modified(original_modified)).unwrap();
            assert_eq!(platform::locate(&source).unwrap().id, original.id);
            assert_eq!(fs::metadata(&source).unwrap().len(), original_metadata.len());
            assert_eq!(fs::metadata(&source).unwrap().modified().unwrap(), original_modified);
            assert_eq!(fs::read(&source).unwrap(), b"main stream data");
            additions.set(additions.get() + 1);
        };
        let report = f.coordinator.run(
            &request,
            &Cancel::default(),
            |p| {
                if !edit_during_conflict
                    && matches!(p.detail, Some(OperationProgressDetail::Destination { .. }))
                {
                    add_stream();
                }
            },
            |_| {
                assert!(edit_during_conflict);
                add_stream();
                ConflictChoice::KeepBoth
            },
        );
        assert_eq!(additions.get(), 1);
        assert_eq!(report.items.len(), 1);
        assert!(matches!(&report.items[0].state, ItemState::Failed(message)
            if message.contains("source tree changed before owned rename")), "{report:?}");
        assert!(report.items[0].destination.is_none());
        assert!(!report.items[0].source_removed);
        assert!(!report.items[0].undoable);
        assert!(report.changed.is_empty());
        assert_eq!(platform::locate(&source).unwrap().id, original.id);
        assert_eq!(fs::read(&source).unwrap(), b"main stream data");
        assert_eq!(fs::read(&stream).unwrap(), b"owned alternate payload");
        if edit_during_conflict {
            assert_eq!(fs::read(&occupied).unwrap(), b"existing destination");
            let keep_both = if moving { "streamed (1).txt" } else { "renamed (1).txt" };
            assert!(!target.join(keep_both).exists());
        } else {
            assert!(!occupied.exists());
        }
        let history = f.coordinator.history_snapshot();
        assert!(!history.outcome_unknown);
        assert!(!history.can_undo);
        assert_eq!(f.coordinator.undo_depth(), 0);
        let follow_up = f.request(
            FileCommand::Create { name: "after-stream-refusal.txt".into(), directory: false },
            &[],
            &target,
        );
        completed(&f.run(&follow_up));
    }
}

#[test]
fn r4_same_volume_root_stream_added_after_destination_is_refused_before_move_or_rename() {
    same_volume_added_root_stream_before_commit_is_refused(false);
}

#[test]
fn r4_same_volume_root_stream_added_during_conflict_is_refused_before_move_or_rename() {
    same_volume_added_root_stream_before_commit_is_refused(true);
}

#[test]
fn m3_regular_file_move_undo_all_rename_buffer_alignments() {
    let mut f = Fixture::new();
    let dst = f.root.join("dst");
    for n in 1..=8 {
        let name = format!("{}.txt", "x".repeat(n));
        let relative = format!("src/{name}");
        fs::write(f.root.join(&relative), b"verified bytes").unwrap();
        let request = f.request(
            FileCommand::Transfer(OperationKind::Move),
            &[relative.as_str()],
            &dst,
        );
        completed(&f.run(&request));
        completed(&f.undo());
        assert_eq!(fs::read(f.root.join(&relative)).unwrap(), b"verified bytes");
        assert!(!dst.join(name).exists());
    }
}
#[test]
#[ignore = "Requires FM_M3_CROSS_SAMPLE on a second NTFS volume"]
fn m3_cross_volume_hard_link_refused_before_publication() {

    let mut f=Fixture::new();let second=f.second.clone().expect("Explicit cross-volume fixture required");let dst=second.join("dst");
    fs::create_dir_all(f.root.join("src/tree/sub")).unwrap();fs::write(f.root.join("src/tree/sub/data"),b"owned tree").unwrap();
    fs::hard_link(f.root.join("src/tree/sub/data"),f.root.join("src/alias")).unwrap();
    let r=f.request(FileCommand::Transfer(OperationKind::Move),&["src/tree"],&dst);let original=r.captured.sources[0].clone();
    assert_ne!(original.id.volume,r.captured.target.id.volume);let report=f.run(&r);
    assert!(matches!(&report.items[0].state,ItemState::Failed(m) if m==platform::move_metadata::LINKS));assert!(report.changed.is_empty());
    assert_eq!(platform::locate(&original.path).unwrap(),original);assert!(!dst.join("tree").exists());assert_eq!(f.coordinator.undo_depth(),0);

}


#[test]
fn copy_and_move_preserve_named_streams_and_support_undo() {
    for kind in [OperationKind::Copy, OperationKind::Move] {
        let f = Fixture::new();
        let mut f = f;
        let source = f.root.join("src/streamed");
        let target = f.root.join("dst");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("artifact.iso"), b"image contents").unwrap();
        fs::write(source.join("artifact.iso:Zone.Identifier"), b"[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
        fs::write(source.join("artifact.iso:metadata"), b"extra data").unwrap();
        fs::write(source.with_file_name("streamed:directory"), b"directory data").unwrap();
        let req = f.request(FileCommand::Transfer(kind), &["src/streamed"], &target);
        let report = f.coordinator.run(&req, &Cancel::default(), |_| {}, |_| ConflictChoice::Cancel);
        assert!(matches!(report.items[0].state, ItemState::Complete), "{report:?}");
        let published = target.join("streamed");
        for name in ["artifact.iso", "artifact.iso:Zone.Identifier", "artifact.iso:metadata"] {
            assert!(fs::read(published.join(name)).is_ok(), "{name}");
        }
        assert_eq!(fs::read(published.join("artifact.iso:metadata")).unwrap(), b"extra data");
        assert_eq!(fs::read(published.join("artifact.iso:Zone.Identifier")).unwrap(), b"[ZoneTransfer]\r\nZoneId=3\r\n");
        assert_eq!(fs::read(published.with_file_name("streamed:directory")).unwrap(), b"directory data");
        assert_eq!(source.exists(), kind == OperationKind::Copy);
        let undo = f.request(FileCommand::Undo, &[], &target);
        let report = f.coordinator.run(&undo, &Cancel::default(), |_| {}, |_| ConflictChoice::Cancel);
        assert!(matches!(report.items[0].state, ItemState::Complete), "{report:?}");
        assert!(!published.exists());
        assert_eq!(fs::read(source.join("artifact.iso:metadata")).unwrap(), b"extra data");
    }
}
