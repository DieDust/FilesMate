//! Single-drive CI forces only route selection. All I/O, identities, conflicts,
//! recycle receipts, journals and Undo are real. The two-drive case below
//! exercises the same code without overriding route selection.
use super::*;
use platform::move_metadata as native;
use std::time::{SystemTime, UNIX_EPOCH};

struct Fixture {
    root: PathBuf,
    src: PathBuf,
    dst: PathBuf,
    worker: Option<Coordinator>,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "fm-cross-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let src = root.join("source");
        let dst = root.join("target");
        fs::create_dir(&src).unwrap();
        fs::create_dir(&dst).unwrap();
        let worker = Some(
            Coordinator::new_for_scope(ExecutionScope::UserCaptured, &root.join("history.jsonl"))
                .unwrap(),
        );
        Self {
            root,
            src,
            dst,
            worker,
        }
    }
    fn c(&mut self) -> &mut Coordinator {
        self.worker.as_mut().unwrap()
    }
    fn restart(&mut self) {
        drop(self.worker.take());
        self.worker = Some(
            Coordinator::resume_for_scope(
                ExecutionScope::UserCaptured,
                &self.root.join("history.jsonl"),
            )
            .unwrap(),
        );
    }
    fn request(&self, command: FileCommand, sources: &[&Path]) -> FileRequest {
        FileRequest {
            schema: OPERATION_SCHEMA,
            command,
            captured: OperationIntent {
                id: IDS.fetch_add(1, Ordering::Relaxed),
                origin: CommandOrigin::Keyboard,
                kind: OperationKind::Move,
                sources: sources
                    .iter()
                    .map(|p| platform::locate(p).unwrap())
                    .collect(),
                target: platform::locate(&self.dst).unwrap(),
            },
        }
    }
    fn moving(&mut self, sources: &[&Path]) -> FileRequest {
        let r = self.request(FileCommand::Transfer(OperationKind::Move), sources);
        self.c().exercise_cross_move = Some(r.captured.sources.last().unwrap().id);
        r
    }
    fn run(&mut self, r: &FileRequest) -> FileReport {
        self.c().run(
            r,
            &Cancel::default(),
            |_| {},
            |_| panic!("unexpected conflict"),
        )
    }
    fn history(&mut self, command: FileCommand) -> FileReport {
        let r = self.request(command, &[]);
        self.run(&r)
    }
    fn no_stage(&self) {
        assert!(fs::read_dir(&self.dst).unwrap().all(|v| {
            !v.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".filesmate-stage-")
        }));
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Restore only exact test-owned receipts. Never empty a shared bin.
        let mut ok = true;
        if let Some(c) = self.worker.take() {
            let mut seen = BTreeSet::new();
            for action in c
                .undo
                .iter()
                .chain(&c.redo)
                .chain(&c.preserved)
                .flat_map(|tx| tx.inverse.iter().chain(&tx.completed))
            {
                if let Inverse::Restore(saved) = action
                    && (saved.original.starts_with(&self.src)
                        || saved.original.starts_with(&self.dst))
                    && seen.insert((saved.shell.file.id.volume, saved.shell.file.id.object))
                    && platform::verify(&saved.shell.file).is_ok()
                {
                    let Some(parent) = saved.original.parent() else {
                        ok = false;
                        continue;
                    };
                    if platform::locate(parent).ok().as_ref() != Some(&saved.parent) {
                        ok = false;
                        continue;
                    }
                    let recovered = parent.join(format!("fm-test-recovered-{}", seen.len()));
                    if let Some(pair) = &saved.pair {
                        let result = pair.record.leases(true).and_then(|leases| {
                            mutations::rename_leased(&leases.item, &recovered)?;
                            platform::direct_recycle::remove_info(&leases.info)
                        });
                        ok &= result.is_ok();
                        platform::direct_recycle::notify(&pair.record, true);
                        continue;
                    }
                    ok &= mutations::restore_recycled(&saved.shell, &recovered, &Cancel::default())
                        .is_ok();
                }
            }
        }
        if !std::thread::panicking() {
            assert!(ok, "test recycle receipt could not be restored");
        }
        // Keep files under the isolated runner TEMP for inspection on failure.
        if ok
            && !std::thread::panicking()
            && self.root.parent() == Some(std::env::temp_dir().as_path())
            && self
                .root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("fm-cross-")
            && self.root.canonicalize().unwrap().parent()
                == Some(std::env::temp_dir().canonicalize().unwrap().as_path())
        {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

fn complete(r: &FileReport) {
    assert!(
        !r.items.is_empty()
            && r.items
                .iter()
                .all(|i| matches!(i.state, ItemState::Complete)),
        "{r:?}"
    );
}

#[test]
fn file_and_stream_move_has_receipts_and_restart_undo() {
    let mut f = Fixture::new();
    let file = f.src.join("文件 file.txt");
    fs::write(&file, b"primary").unwrap();
    fs::write(f.src.join("文件 file.txt:Zone.Identifier"), b"test stream").unwrap();
    let req = f.moving(&[&file]);
    let original = &req.captured.sources[0];
    let meta = native::read(original).unwrap();
    let report = f.run(&req);
    complete(&report);
    assert!(report.items[0].undoable && report.items[0].source_removed);
    assert!(
        f.c()
            .history_snapshot()
            .completed_move
            .as_ref()
            .is_some_and(|p| p.matches(&req.captured, &report))
    );
    let dest = report.items[0].destination.as_ref().unwrap();
    assert_ne!(dest.id, original.id);
    assert!(meta.matches_copy(native::read(dest).unwrap(), false));
    assert!(!file.exists());
    assert_eq!(fs::read(&dest.path).unwrap(), b"primary");
    assert_eq!(
        fs::read(f.dst.join("文件 file.txt:Zone.Identifier")).unwrap(),
        b"test stream"
    );
    f.no_stage();
    f.restart();
    complete(&f.history(FileCommand::Undo));
    assert_eq!(platform::locate(&file).unwrap(), *original);
    assert!(!dest.path.exists());
    assert_eq!(fs::read(&file).unwrap(), b"primary");
}

#[test]
fn directory_copy_rechecks_empty_folders_and_child_attributes() {
    let mut f = Fixture::new();
    let tree = f.src.join("tree");
    fs::create_dir_all(tree.join("sub/empty")).unwrap();
    fs::write(tree.join("sub/file"), b"test").unwrap();
    let req = f.moving(&[&tree]);
    let report = f.run(&req);
    complete(&report);
    assert!(f.dst.join("tree/sub/empty").is_dir());
    assert_eq!(fs::read(f.dst.join("tree/sub/file")).unwrap(), b"test");
    assert!(!tree.exists());
    complete(&f.history(FileCommand::Undo));
    assert!(tree.join("sub/empty").is_dir());
    assert!(!f.dst.join("tree").exists());
    f.no_stage();
}

#[test]
fn mixed_batch_hard_link_rejected_before_progress_conflict_or_history() {
    let mut f = Fixture::new();
    let first = f.src.join("first");
    let second = f.src.join("tree");
    fs::create_dir_all(second.join("sub")).unwrap();
    fs::write(&first, b"first").unwrap();
    fs::write(second.join("sub/file"), b"test").unwrap();
    fs::hard_link(second.join("sub/file"), f.src.join("alias")).unwrap();
    fs::write(f.dst.join("tree"), b"foreign data").unwrap();
    let req = f.moving(&[&first, &second]);
    let report = f.c().run(
        &req,
        &Cancel::default(),
        |_| panic!("no progress"),
        |_| panic!("no conflict"),
    );
    assert!(
        matches!(&report.items[0].state,ItemState::Failed(e) if e==native::LINKS),
        "{report:?}"
    );
    assert!(report.changed.is_empty() && f.c().seen.is_empty() && f.c().recovery.is_empty());
    assert_eq!(fs::read(&first).unwrap(), b"first");
    assert_eq!(fs::read(f.dst.join("tree")).unwrap(), b"foreign data");
    assert!(fs::read(f.root.join("history.jsonl")).unwrap().is_empty());
    f.no_stage();
}

#[test]
fn sparse_child_blocks_the_batch_before_backup_or_hashing_logical_holes() {
    use std::os::windows::fs::MetadataExt;
    let mut f = Fixture::new();
    let tree = f.src.join("folder");
    fs::create_dir(&tree).unwrap();
    let child = tree.join("sparse.bin");
    fs::write(&child, b"payload").unwrap();
    let tool = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/fsutil.exe");
    assert!(
        std::process::Command::new(tool)
            .args(["sparse", "setflag"])
            .arg(&child)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_ne!(fs::metadata(&child).unwrap().file_attributes() & 0x200, 0);
    let existing = f.dst.join("folder");
    fs::write(&existing, b"keep").unwrap();
    let req = f.moving(&[&tree]);
    let mut prefs = crate::preferences::Preferences::default();
    prefs.file_backup.enabled = true;
    let report = f
        .c()
        .run_with_preferences(
            &req,
            &prefs,
            None,
            &Cancel::default(),
            |_| panic!("no progress"),
            |_| panic!("no conflict"),
        )
        .report;
    assert!(
        matches!(&report.items[0].state,ItemState::Failed(message) if message==native::SPECIAL),
        "{report:?}"
    );
    assert!(report.changed.is_empty() && f.c().seen.is_empty() && f.c().undo.is_empty());
    assert_eq!(fs::read(&existing).unwrap(), b"keep");
    assert_eq!(fs::read(&child).unwrap(), b"payload");
    assert_eq!(fs::read_dir(&f.dst).unwrap().count(), 1);
    f.no_stage();
}

#[test]
fn protected_root_creation_keeps_owner_group_and_rights_before_payload() {
    let f = Fixture::new();
    let path = f.src.join("private.txt");
    fs::write(&path, b"source").unwrap();
    let original = platform::locate(&path).unwrap();
    let m = native::read(&original).unwrap();
    let stage = f.dst.join("staged");
    let mut output = m.create(&original, &stage, true).unwrap().unwrap();
    let file = platform::locate(&stage).unwrap();
    let actual = native::read(&file).unwrap();
    assert!(m.matches_access(actual, true), "{m:?} vs {actual:?}");
    output.write_all(b"source").unwrap();
    drop(output);
    m.apply(&file, true).unwrap();
    assert!(m.matches_copy(native::read(&file).unwrap(), true));
    assert_eq!(native::read(&original).unwrap(), m);
}

#[test]
fn protected_stage_preserves_inheritance_for_nested_files_and_directories() {
    let f = Fixture::new();
    let source = f.src.join("tree");
    let stage = f.dst.join("stage");
    fs::create_dir_all(source.join("nested/empty")).unwrap();
    fs::write(source.join("nested/data.bin"), b"data").unwrap();
    let root = platform::locate(&source).unwrap();
    let expected = native::read(&root).unwrap();
    expected.create(&root, &stage, true).unwrap();
    let staged = platform::locate(&stage).unwrap();
    expected.prepare_stage(&staged, true).unwrap();
    assert!(expected.matches_access(native::read(&staged).unwrap(), true));
    // Use the same per-entry policy as a real move. On older volumes a
    // child can already have explicit entries even in a newly created tree.
    for relative in ["nested", "nested/empty", "nested/data.bin"] {
        let file = platform::locate(&source.join(relative)).unwrap();
        let original = native::read(&file).unwrap();
        let dest = stage.join(relative);
        let output = original.create(&file, &dest, false).unwrap();
        let copy = platform::locate(&dest).unwrap();
        original.prepare_stage(&copy, false).unwrap();
        if let Some(mut writer) = output {
            writer.write_all(b"data").unwrap();
        }
        assert_eq!(native::read(&file).unwrap(), original);
        let actual = native::read(&copy).unwrap();
        assert!(
            original.matches_access(actual, false),
            "{relative}: {original:?} vs {actual:?}"
        );
    }
    assert_eq!(native::read(&root).unwrap(), expected);
}

#[test]
fn legacy_parent_with_explicit_child_grants_roundtrips_without_extra_permissions() {
    let mut f = Fixture::new();
    // Create a protected parent in the same way as legacy NTFS clients.
    // Its children may have unmarked grants despite a shared parent ACL.
    let parent = f.src.join("old-parent");
    let template = platform::locate(&f.src).unwrap();
    native::read(&template)
        .unwrap()
        .create(&template, &parent, true)
        .unwrap();
    let tree = parent.join("tree");
    let control = parent.join("control");
    fs::create_dir_all(control.join("sub/empty")).unwrap();
    fs::write(control.join("sub/data.bin"), b"private").unwrap();
    fs::create_dir_all(tree.join("sub/empty")).unwrap();
    fs::write(tree.join("sub/data.bin"), b"private").unwrap();
    let snapshot = || {
        ["", "sub", "sub/empty", "sub/data.bin"].map(|rel| {
            let item = platform::locate(&tree.join(rel)).unwrap();
            (item.id, native::read(&item).unwrap())
        })
    };
    let before = snapshot();
    let req = f.moving(&[&tree]);
    complete(&f.run(&req));
    f.restart();
    for cycle in 0..2 {
        if cycle != 0 {
            complete(&f.history(FileCommand::Redo));
        }
        let tx = f.c().undo.last().unwrap();
        let Inverse::Restore(saved) = tx.inverse.last().unwrap() else {
            panic!("missing source")
        };
        assert!(saved.pair.is_some(), "source did not use direct recycle");
        let proof = cross_move::Receipt::find(tx, saved.shell.file.id).unwrap();
        proof
            .verify(saved.shell.file.id, &saved.stamp, &Cancel::default())
            .expect("permissions changed before restore");
        let undo = f.history(FileCommand::Undo);
        if tree.join("sub/data.bin").is_file() {
            for (actual, expected) in snapshot().into_iter().zip(before) {
                assert_eq!(actual, expected, "Legacy undo cycle {cycle}");
            }
        }
        complete(&undo);
        assert_eq!(snapshot(), before);
        let tx = f.c().redo.last().unwrap();
        let Inverse::Restore(saved) = tx.inverse.last().unwrap() else {
            panic!("missing target")
        };
        assert!(saved.pair.is_some(), "target did not use direct recycle");
        let proof = cross_move::Receipt::find(tx, saved.shell.file.id).unwrap();
        proof
            .verify(saved.shell.file.id, &saved.stamp, &Cancel::default())
            .expect("target permissions changed before restore");
    }
    assert_eq!(fs::read(tree.join("sub/data.bin")).unwrap(), b"private");
    f.no_stage();
}

#[test]
fn changed_recycle_pair_blocks_undo_before_either_copy_moves() {
    let mut f = Fixture::new();
    let source = f.src.join("original");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("data.bin"), b"keep both").unwrap();
    let req = f.moving(&[&source]);
    complete(&f.run(&req));
    f.restart();
    // Simulate a mismatching record without touching the live Recycle Bin.
    let mut tx = f.c().undo.last().unwrap().clone();
    let Inverse::Restore(saved) = tx.inverse.last_mut().unwrap() else {
        panic!("missing restore receipt");
    };
    let pair = saved.pair.as_mut().unwrap();
    let actual = pair.record.clone();
    pair.record.info.id = pair.record.item.id;
    assert!(f.c().preflight_history(&tx, &Cancel::default()).is_err());
    actual.verify().unwrap();
    assert!(!source.exists());
    assert_eq!(
        fs::read(f.dst.join("original/data.bin")).unwrap(),
        b"keep both"
    );
    complete(&f.history(FileCommand::Undo));
    assert_eq!(fs::read(source.join("data.bin")).unwrap(), b"keep both");
}

#[test]
fn protected_directory_with_empty_file_survives_restart_undo_redo() {
    let mut f = Fixture::new();
    let source = f.src.join("protected");
    let template = platform::locate(&f.src).unwrap();
    native::read(&template)
        .unwrap()
        .create(&template, &source, true)
        .unwrap();
    fs::write(source.join("empty.bin"), b"").unwrap();
    let child = source.join("payload");
    fs::write(&child, vec![0x5a; 1024 * 1024 + 7]).unwrap();
    let req = f.moving(&[&source]);
    let original = &req.captured.sources[0];
    let original_meta = native::read(original).unwrap();
    assert!(original_meta.protected);
    complete(&f.run(&req));
    let dest = f.dst.join("protected");
    assert_eq!(fs::metadata(dest.join("empty.bin")).unwrap().len(), 0);
    let published = platform::locate(&dest).unwrap();
    assert!(original_meta.matches_copy(native::read(&published).unwrap(), false));
    f.restart();
    complete(&f.history(FileCommand::Undo));
    // The Shell can normalize inherited ACEs to explicit ones on a protected
    // root. Owner, group, complete ordered rights, protection and times must
    // still match, and the restored identity must be the original one.
    assert_eq!(platform::locate(&source).unwrap(), *original);
    let restored = native::read(original).unwrap();
    assert!(restored.protected && original_meta.matches_copy(restored, false));
    assert_eq!(fs::read(&child).unwrap(), vec![0x5a; 1024 * 1024 + 7]);
    complete(&f.history(FileCommand::Redo));
    assert_eq!(platform::locate(&dest).unwrap(), published);
    assert!(original_meta.matches_copy(native::read(&published).unwrap(), false));
    complete(&f.history(FileCommand::Undo));
    f.no_stage();
}

#[test]
fn cancelled_preflight_does_not_start_a_move_or_touch_an_existing_name() {
    let mut f = Fixture::new();
    let file = f.src.join("item");
    fs::write(&file, b"owned").unwrap();
    let target = f.dst.join("item");
    fs::write(&target, b"existing").unwrap();
    let req = f.moving(&[&file]);
    let cancel = Cancel::default();
    cancel.cancel();
    let report = f.c().run(&req, &cancel, |_| panic!(), |_| panic!());
    assert!(
        matches!(report.items[0].state, ItemState::Cancelled),
        "{report:?}"
    );
    assert!(f.c().seen.is_empty() && report.changed.is_empty());
    assert_eq!(fs::read(&file).unwrap(), b"owned");
    assert_eq!(fs::read(&target).unwrap(), b"existing");
    f.no_stage();
}

#[test]
fn insufficient_capacity_before_conflict_keeps_both_originals() {
    let mut f = Fixture::new();
    let path = f.src.join("same");
    fs::write(&path, b"source").unwrap();
    let dest = f.dst.join("same");
    fs::write(&dest, b"existing").unwrap();
    let req = f.moving(&[&path]);
    f.c().available_space = Some(1);
    let report = f.c().run(
        &req,
        &Cancel::default(),
        |_| panic!("no progress"),
        |_| panic!("no conflict"),
    );
    assert!(matches!(&report.items[0].state,ItemState::Failed(e) if e=="cross_move.capacity"));
    assert!(report.changed.is_empty() && f.c().seen.is_empty());
    assert_eq!(fs::read(path).unwrap(), b"source");
    assert_eq!(fs::read(dest).unwrap(), b"existing");
    f.no_stage();
}

#[test]
fn cancel_during_copy_cleans_stage_without_retiring_source() {
    let mut f = Fixture::new();
    let path = f.src.join("file");
    fs::write(&path, vec![0x44; 600_000]).unwrap();
    let req = f.moving(&[&path]);
    let cancel = Cancel::default();
    let report = f.c().run(
        &req,
        &cancel,
        |p| {
            if p.phase == "copy" {
                cancel.cancel()
            }
        },
        |_| panic!(),
    );
    assert!(
        matches!(report.items[0].state, ItemState::Cancelled),
        "{report:?}"
    );
    assert!(report.changed.is_empty() && f.c().undo_depth() == 0);
    assert_eq!(fs::read(path).unwrap(), vec![0x44; 600_000]);
    assert!(!f.dst.join("file").exists());
    f.no_stage();
}

#[test]
fn cancelled_publication_keeps_original_and_only_undoes_copy() {
    let mut f = Fixture::new();
    let path = f.src.join("file");
    fs::write(&path, b"data").unwrap();
    let req = f.moving(&[&path]);
    let cancel = Cancel::default();
    let report = f.c().run(
        &req,
        &cancel,
        |p| {
            if p.phase == "verified publication" {
                cancel.cancel()
            }
        },
        |_| panic!(),
    );
    let item = &report.items[0];
    assert!(
        matches!(item.state, ItemState::Cancelled) && item.undoable && !item.source_removed,
        "{report:?}"
    );
    assert!(f.c().history_snapshot().completed_move.is_none());
    assert_eq!(fs::read(&path).unwrap(), b"data");
    assert_eq!(fs::read(f.dst.join("file")).unwrap(), b"data");
    complete(&f.history(FileCommand::Undo));
    assert_eq!(fs::read(path).unwrap(), b"data");
    assert!(!f.dst.join("file").exists());
    assert!(!f.c().history_snapshot().can_redo);
}

#[test]
fn changed_source_or_published_target_never_authorizes_retirement() {
    for from in [false, true] {
        let mut f = Fixture::new();
        let path = f.src.join("file");
        fs::write(&path, b"data").unwrap();
        let dest = f.dst.join("file");
        let req = f.moving(&[&path]);
        let report = f.c().run(
            &req,
            &Cancel::default(),
            |p| {
                if p.phase == "verified publication" {
                    fs::write(if from { &path } else { &dest }, b"modified").unwrap();
                }
            },
            |_| panic!(),
        );
        assert!(
            matches!(report.items[0].state, ItemState::Failed(_))
                && !report.items[0].source_removed,
            "{report:?}"
        );
        assert!(f.c().history_snapshot().completed_move.is_none() && f.c().recovery.is_empty());
        assert_eq!(
            fs::read(path).unwrap(),
            if from {
                b"modified".as_slice()
            } else {
                b"data".as_slice()
            }
        );
        assert!(dest.exists());
        if !from {
            let undo = f.history(FileCommand::Undo);
            assert!(matches!(undo.items[0].state, ItemState::Failed(_)));
            assert_eq!(fs::read(dest).unwrap(), b"modified");
        }
    }
}

#[test]
fn replacing_does_not_displace_existing_target_during_copy() {
    let mut f = Fixture::new();
    let file = f.src.join("name");
    fs::write(&file, b"new").unwrap();
    let dest = f.dst.join("name");
    fs::write(&dest, b"old").unwrap();
    let old = platform::locate(&dest).unwrap();
    let req = f.moving(&[&file]);
    let cancel = Cancel::default();
    let report = f.c().run(
        &req,
        &cancel,
        |p| {
            if p.phase == "copy" {
                assert_eq!(platform::locate(&dest).unwrap(), old);
                cancel.cancel()
            }
        },
        |_| ConflictChoice::Replace,
    );
    assert!(
        matches!(report.items[0].state, ItemState::Cancelled),
        "{report:?}"
    );
    assert_eq!(fs::read(&file).unwrap(), b"new");
    assert_eq!(fs::read(&dest).unwrap(), b"old");
    assert!(f.c().recovery.is_empty());
    f.no_stage();
}

#[test]
fn conflict_skip_cancel_keep_both_and_replace_preserve_previous_contents() {
    for choice in [
        ConflictChoice::Skip,
        ConflictChoice::Cancel,
        ConflictChoice::KeepBoth,
        ConflictChoice::Replace,
    ] {
        let mut f = Fixture::new();
        let file = f.src.join("name.txt");
        fs::write(&file, b"new").unwrap();
        let dest = f.dst.join("name.txt");
        fs::write(&dest, b"old").unwrap();
        let old = platform::locate(&dest).unwrap();
        let req = f.moving(&[&file]);
        let report = f.c().run(&req, &Cancel::default(), |_| {}, |_| choice);
        match choice {
            ConflictChoice::Skip => assert!(matches!(report.items[0].state, ItemState::Skipped)),
            ConflictChoice::Cancel => {
                assert!(matches!(report.items[0].state, ItemState::Cancelled))
            }
            ConflictChoice::KeepBoth | ConflictChoice::Replace => {
                complete(&report);
                assert!(!file.exists());
                if choice == ConflictChoice::KeepBoth {
                    assert_eq!(fs::read(f.dst.join("name (1).txt")).unwrap(), b"new");
                    assert_eq!(fs::read(&dest).unwrap(), b"old");
                } else {
                    assert_eq!(fs::read(&dest).unwrap(), b"new");
                }
                complete(&f.history(FileCommand::Undo));
            }
        }
        assert_eq!(platform::locate(&dest).unwrap(), old);
        assert_eq!(fs::read(file).unwrap(), b"new");
        assert_eq!(fs::read(dest).unwrap(), b"old");
        f.no_stage();
    }
}

#[test]
fn redo_requires_complete_new_receipts_and_revalidates_modified_target() {
    let mut f = Fixture::new();
    let path = f.src.join("file.txt");
    fs::write(&path, b"new").unwrap();
    let req = f.moving(&[&path]);
    complete(&f.run(&req));
    let target = f.dst.join("file.txt");
    let published = platform::locate(&target).unwrap();
    complete(&f.history(FileCommand::Undo));
    let tx = f.c().redo.last().unwrap().clone();
    assert!(cross_admission::redo(Some(&tx)).is_ok());
    let mut damaged = tx.clone();
    damaged.cross_moves.clear();
    assert!(cross_admission::redo(Some(&damaged)).is_err());
    let mut damaged = tx.clone();
    damaged.cross_moves[0].destination = damaged.cross_moves[0].source;
    assert!(cross_admission::redo(Some(&damaged)).is_err());
    let mut damaged = tx.clone();
    damaged.inverse.pop();
    assert!(cross_admission::redo(Some(&damaged)).is_err());
    let mut damaged = tx.clone();
    damaged.inverse.push(tx.inverse[0].clone());
    assert!(cross_admission::redo(Some(&damaged)).is_err());
    f.restart();
    assert!(f.c().history_snapshot().can_redo);
    complete(&f.history(FileCommand::Redo));
    assert_eq!(platform::locate(&target).unwrap(), published);
    assert!(!path.exists());
    fs::write(&target, b"user edit").unwrap();
    let undo = f.history(FileCommand::Undo);
    assert!(matches!(undo.items[0].state, ItemState::Failed(_)));
    assert!(!path.exists());
    assert_eq!(fs::read(&target).unwrap(), b"user edit");
}

#[test]
fn mixed_move_and_replacement_replay_both_directions() {
    let mut f = Fixture::new();
    let a = f.src.join("same.txt");
    let b = f.src.join("other.txt");
    let da = f.dst.join("same.txt");
    let db = f.dst.join("other.txt");
    fs::write(&a, b"local").unwrap();
    fs::write(&b, b"incoming").unwrap();
    fs::write(&db, b"prior").unwrap();
    let req = f.moving(&[&a, &b]);
    let ra = platform::locate(&a).unwrap();
    let report = f.c().run(
        &req,
        &Cancel::default(),
        |_| {},
        |_| ConflictChoice::Replace,
    );
    complete(&report);
    assert_eq!(platform::locate(&da).unwrap().id, ra.id);
    assert_eq!(fs::read(&db).unwrap(), b"incoming");
    complete(&f.history(FileCommand::Undo));
    assert_eq!(fs::read(&db).unwrap(), b"prior");
    assert!(a.exists() && b.exists());
    f.restart();
    complete(&f.history(FileCommand::Redo));
    assert!(!a.exists() && !b.exists());
    assert_eq!(fs::read(&db).unwrap(), b"incoming");
    assert_eq!(fs::read(&da).unwrap(), b"local");
    complete(&f.history(FileCommand::Undo));
    assert_eq!(fs::read(&db).unwrap(), b"prior");
    f.no_stage();
}

#[test]
fn failed_undo_never_recycles_the_only_remaining_copy() {
    let mut f = Fixture::new();
    let path = f.src.join("file");
    fs::write(&path, b"only").unwrap();
    let req = f.moving(&[&path]);
    complete(&f.run(&req));
    let dest = f.dst.join("file");
    let undo = f.request(FileCommand::Undo, &[]);
    let report = f.c().run(
        &undo,
        &Cancel::default(),
        |p| {
            if p.completed_bytes == 1 && p.phase == "undo" {
                fs::write(&path, b"other").unwrap();
            }
        },
        |_| panic!(),
    );
    assert!(
        report
            .items
            .iter()
            .any(|item| matches!(item.state, ItemState::Failed(_))),
        "{report:?}"
    );
    assert_eq!(fs::read(dest).unwrap(), b"only");
    assert_eq!(fs::read(path).unwrap(), b"other");
}

#[test]
fn flags_times_and_cancellation_with_readonly_data() {
    for stop in [true, false] {
        let mut f = Fixture::new();
        let path = f.src.join("with flags");
        fs::create_dir(&path).unwrap();
        let child = path.join("child.bin");
        fs::write(&child, b"private").unwrap();
        let file = platform::locate(&child).unwrap();
        let mut meta = native::read(&file).unwrap();
        meta.attributes |= 1 | 2 | 0x2000; // read-only, hidden, not content indexed
        meta.created -= 40_000_000;
        meta.apply(&file, false).unwrap();
        let req = f.moving(&[&path]);
        let cancel = Cancel::default();
        let report = f.c().run(
            &req,
            &cancel,
            |p| {
                if stop && p.phase == "cross-verify" {
                    cancel.cancel()
                }
            },
            |_| panic!(),
        );
        if stop {
            assert!(
                matches!(report.items[0].state, ItemState::Cancelled),
                "{report:?}"
            );
            assert!(!f.dst.join("with flags").exists());
        } else {
            complete(&report);
            let target = platform::locate(&f.dst.join("with flags/child.bin")).unwrap();
            assert!(meta.matches_copy(native::read(&target).unwrap(), false));
            complete(&f.history(FileCommand::Undo));
        }
        assert_eq!(native::read(&file).unwrap(), meta);
        native::writable_stage(&file).unwrap();
        f.no_stage();
    }
}

#[test]
fn copy_and_same_volume_move_do_not_use_cross_volume_policy() {
    let mut f = Fixture::new();
    let file = f.src.join("original.txt");
    fs::write(&file, b"data").unwrap();
    fs::hard_link(&file, f.src.join("linked.txt")).unwrap();
    let mut copy = f.request(FileCommand::Transfer(OperationKind::Copy), &[&file]);
    copy.captured.kind = OperationKind::Copy;
    complete(&f.run(&copy));
    assert!(file.exists());
    let linked = f.src.join("linked.txt");
    let req = f.request(FileCommand::Transfer(OperationKind::Move), &[&linked]);
    complete(&f.run(&req));
    assert_eq!(
        req.captured.sources[0].id,
        platform::locate(&f.dst.join("linked.txt")).unwrap().id
    );
    assert!(f.c().undo.last().unwrap().cross_moves.is_empty());
    complete(&f.history(FileCommand::Undo));
    assert!(linked.exists());
}

#[test]
fn interrupted_redo_resumes_only_the_outstanding_verified_pair() {
    let mut f = Fixture::new();
    let path = f.src.join("file");
    fs::write(&path, b"payload").unwrap();
    let req = f.moving(&[&path]);
    complete(&f.run(&req));
    complete(&f.history(FileCommand::Undo));
    let req = f.request(FileCommand::Redo, &[]);
    let cancel = Cancel::default();
    let report = f.c().run(
        &req,
        &cancel,
        |p| {
            if p.completed_bytes == 1 && p.phase == "redo" {
                cancel.cancel()
            }
        },
        |_| panic!(),
    );
    assert!(
        report
            .items
            .iter()
            .any(|i| matches!(i.state, ItemState::Cancelled)),
        "{report:?}"
    );
    assert!(path.exists() && f.dst.join("file").exists());
    f.restart();
    assert!(f.c().history_snapshot().can_redo);
    complete(&f.history(FileCommand::Redo));
    assert!(!path.exists());
    assert_eq!(fs::read(f.dst.join("file")).unwrap(), b"payload");
}

#[test]
#[ignore = "Needs FM_CROSS_TEST_BASE on another fixed NTFS volume"]
fn two_real_volumes_both_directions_with_mixed_batch_and_undo() {
    let base =
        PathBuf::from(std::env::var_os("FM_CROSS_TEST_BASE").expect("second NTFS fixture root"));
    assert!(base.is_absolute() && !reparse(&fs::symlink_metadata(&base).unwrap()));
    assert_eq!(
        fs::read_to_string(base.join(".filesmate-test-root"))
            .unwrap()
            .trim(),
        "filesmate-cross-move"
    );
    for reverse in [false, true] {
        let mut f = Fixture::new();
        let peer = base.join(f.root.file_name().unwrap());
        fs::create_dir(&peer).unwrap();
        let cross = if reverse { f.src.clone() } else { peer.clone() };
        if reverse {
            f.dst = peer.clone();
        } else {
            f.src = peer.clone();
        }
        let same = f.dst.parent().unwrap().join(format!(
            "local-{}",
            f.root.file_name().unwrap().to_string_lossy()
        ));
        let same = if reverse { peer.join("sibling") } else { same };
        if reverse {
            f.dst = peer.join("destination");
            fs::create_dir(&f.dst).unwrap();
        }
        fs::create_dir(&same).unwrap();
        let local = same.join("same.bin");
        fs::write(&local, b"local").unwrap();
        let file = cross.join("other.bin");
        fs::write(&file, b"other volume").unwrap();
        fs::write(cross.join("other.bin:mark"), b"metadata").unwrap();
        let tree = cross.join("nested");
        fs::create_dir_all(tree.join("folder/empty")).unwrap();
        fs::write(tree.join("folder/data.txt"), b"tree").unwrap();
        let mut request = f.request(
            FileCommand::Transfer(OperationKind::Move),
            &[&local, &file, &tree],
        );
        request.captured.origin = CommandOrigin::ExternalDrop;
        let volume = request.captured.target.id.volume;
        assert_eq!(volume, request.captured.sources[0].id.volume);
        assert_ne!(volume, request.captured.sources[1].id.volume);
        assert!(f.c().exercise_cross_move.is_none());
        // A shell restore can leave the expected bytes in place while
        // changing access rights or the identity of a descendant.
        let snapshot = |dir: &Path| {
            [
                "other.bin",
                "nested",
                "nested/folder",
                "nested/folder/empty",
                "nested/folder/data.txt",
            ]
            .map(|name| {
                let item = platform::locate(&dir.join(name)).unwrap();
                let meta = native::read(&item).unwrap();
                (
                    name,
                    item.id,
                    meta.created,
                    meta.modified,
                    meta.attributes,
                    meta.access,
                    meta.protected,
                )
            })
        };
        let originals = snapshot(&cross);
        let report = f.run(&request);
        complete(&report);
        let copies = snapshot(&f.dst);
        assert!(
            f.c()
                .history_snapshot()
                .completed_move
                .unwrap()
                .matches(&request.captured, &report)
        );
        assert_eq!(fs::read(f.dst.join("other.bin:mark")).unwrap(), b"metadata");
        assert_eq!(
            fs::read(f.dst.join("nested/folder/data.txt")).unwrap(),
            b"tree"
        );
        assert!(f.dst.join("nested/folder/empty").is_dir());
        assert!(!local.exists() && !file.exists() && !tree.exists());
        f.restart();
        complete(&f.history(FileCommand::Undo));
        for original in &request.captured.sources {
            assert_eq!(platform::locate(&original.path).unwrap(), *original);
        }
        assert_eq!(fs::read_dir(&f.dst).unwrap().count(), 0);
        assert_eq!(snapshot(&cross), originals, "Undo, reverse={reverse}");
        let redo = f.history(FileCommand::Redo);
        if f.dst.join("nested/folder/data.txt").is_file() {
            for (actual, expected) in snapshot(&f.dst).into_iter().zip(copies) {
                assert_eq!(actual, expected, "Redo, reverse={reverse}");
            }
        }
        complete(&redo);
        assert_eq!(snapshot(&f.dst), copies);
        complete(&f.history(FileCommand::Undo));
        assert_eq!(
            snapshot(&cross),
            originals,
            "Second Undo, reverse={reverse}"
        );
        drop(f);
        assert_eq!(
            peer.canonicalize().unwrap().parent(),
            Some(base.canonicalize().unwrap().as_path())
        );
        assert!(
            peer.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("fm-cross-")
        );
        fs::remove_dir_all(&peer).unwrap();
    }
}

// Simulate only the drive boundary if no second volume is available. A denied
// parent ACE and an inheritable DELETE denial distinguish preserved security
// from a newly inherited permission set. Never touch the actual volume root.
fn protected_transfer_then_recycle(f: &mut Fixture, force_cross: bool) {
    use std::os::windows::process::CommandExt;
    let dst = f.dst.clone();
    let acl = |args: &[&str]| {
        let exe = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/icacls.exe");
        let r = std::process::Command::new(exe).arg(&dst).args(args)
            .creation_flags(0x08000000).output().unwrap();
        assert!(r.status.success(), "{r:?}");
    };
    struct Guard<'a>(&'a dyn Fn(&[&str]));
    impl Drop for Guard<'_> {
        fn drop(&mut self) { (self.0)(&["/remove:d", "*S-1-1-0"]); }
    }
    let file = f.src.join("setup.exe");
    fs::write(&file, b"safe test content").unwrap();
    fs::write(f.src.join("setup.exe:meta"), b"stream").unwrap();
    let source = platform::locate(&file).unwrap();
    let meta = native::read(&source).unwrap();
    let target = platform::locate(&dst).unwrap();
    let placed = dst.join("setup.exe");
    assert_eq!(source.id.volume == target.id.volume, force_cross);
    if force_cross { f.c().exercise_cross_move = Some(source.id); }
    acl(&["/deny", "*S-1-1-0:(WD,AD,DC)"]);
    let guard = Guard(&acl);
    let initial = f.request(FileCommand::Transfer(OperationKind::Move), &[&file]);
    let denied = f.run(&initial);
    eprintln!("cross move denied: {:?}", denied.items);
    assert!(matches!(&denied.items[0].state, ItemState::Failed(e) if e == mutations::FILE_ACCESS_DENIED));
    assert!(!placed.exists() && platform::verify(&source).is_ok());
    assert!(!f.c().history_snapshot().outcome_unknown);
    // Change only the test folder's allowed writes, as a stand-in for an
    // approved process. Inheritance still denies deletion of ordinary new files.
    acl(&["/remove:d", "*S-1-1-0"]);
    acl(&["/deny", "*S-1-1-0:(DC)"]);
    acl(&["/deny", "*S-1-1-0:(OI)(CI)(IO)(DE)"]);
    let control = dst.join("inherited.txt");
    fs::write(&control, b"ordinary new file").unwrap();
    assert_eq!(fs::remove_file(&control).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    let result = permission_transfer::transfer(f.c(), OperationKind::Move, &[source], &target);
    assert_eq!(result.succeeded, 1, "{result:?}");
    assert!(!file.exists());
    let after = platform::locate(&placed).unwrap();
    assert!(meta.matches_copy(native::read(&after).unwrap(), true));
    assert_eq!(fs::read(&placed).unwrap(), b"safe test content");
    assert_eq!(fs::read(dst.join("setup.exe:meta")).unwrap(), b"stream");
    let delete = f.request(FileCommand::Recycle, &[&placed]);
    let receipt = f.run(&delete);
    eprintln!("recycle without a second permission retry: {:?}", receipt.items);
    complete(&receipt);
    assert!(!placed.exists() && receipt.items[0].source_removed);
    assert!(!f.c().history_snapshot().outcome_unknown);
    drop(guard);
    complete(&f.history(FileCommand::Undo));
    assert_eq!(fs::read(&placed).unwrap(), b"safe test content");
    assert_eq!(fs::read(dst.join("setup.exe:meta")).unwrap(), b"stream");
}

#[test]
#[ignore = "Windows NTFS integration, forces only the drive boundary"]
fn permission_retry_cross_move_to_restricted_parent_then_recycle() {
    protected_transfer_then_recycle(&mut Fixture::new(), true);
}

#[test]
#[ignore = "Needs FM_CROSS_TEST_BASE on another fixed NTFS volume"]
fn two_real_volumes_permission_retry_move_then_recycle() {
    let base = PathBuf::from(std::env::var_os("FM_CROSS_TEST_BASE").unwrap());
    assert!(base.is_absolute() && !reparse(&fs::symlink_metadata(&base).unwrap()));
    assert_eq!(fs::read_to_string(base.join(".filesmate-test-root")).unwrap().trim(), "filesmate-cross-move");
    let mut f = Fixture::new();
    let peer = base.join(f.root.file_name().unwrap());
    fs::create_dir(&peer).unwrap();
    f.src = peer.clone();
    protected_transfer_then_recycle(&mut f, false);
    drop(f);
    assert_eq!(peer.canonicalize().unwrap().parent(), Some(base.canonicalize().unwrap().as_path()));
    fs::remove_dir_all(peer).unwrap();
}

// Run explicitly on a standard Windows account to check actual drive-root
// behavior. Do not modify ACLs, accept elevation, or reuse any existing name.
#[test]
#[ignore = "Manual standard-token test, requires C: root to deny adding files"]
fn denied_windows_drive_root_keeps_source_and_returns_a_retryable_result() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = Path::new(r"C:\");
    let denied = || {
        // OPEN_EXISTING on the directory itself. FILE_ADD_FILE is 0x2.
        let probe = fs::OpenOptions::new()
            .access_mode(2)
            .share_mode(7)
            .custom_flags(0x0200_0000 | 0x0020_0000)
            .open(root);
        assert_eq!(probe.unwrap_err().raw_os_error(), Some(5));
    };
    assert!(!platform::elevation::is_elevated());
    denied();
    let mut f = Fixture::new();
    let target = platform::locate(root).unwrap();
    let name = format!("{}.txt", f.root.file_name().unwrap().to_string_lossy());
    let path = f.src.join(&name);
    let destination = root.join(&name);
    let source_bytes = b"FilesMate drive-root denial probe";
    fs::write(&path, source_bytes).unwrap();
    let source = platform::locate(&path).unwrap();
    for (kind, cross) in [
        (OperationKind::Copy, false),
        (OperationKind::Move, false),
        (OperationKind::Move, true),
    ] {
        denied();
        assert_eq!(fs::symlink_metadata(&destination).unwrap_err().kind(), io::ErrorKind::NotFound);
        let mut request = f.request(FileCommand::Transfer(kind), &[&path]);
        request.captured.kind = kind;
        request.captured.target = target.clone();
        f.c().exercise_cross_move = cross.then_some(source.id);
        let report = f.run(&request);
        let item = &report.items[0];
        eprintln!("Windows root {kind:?} cross={cross}: {item:?}");
        assert!(matches!(&item.state, ItemState::Failed(e) if e == mutations::FILE_ACCESS_DENIED));
        assert!(!item.source_removed && !item.undoable && item.destination.is_none());
        assert!(platform::verify(&source).is_ok());
        assert_eq!(fs::read(&path).unwrap(), source_bytes);
        assert_eq!(fs::symlink_metadata(&destination).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert!(!f.c().history_snapshot().outcome_unknown);
    }
}
