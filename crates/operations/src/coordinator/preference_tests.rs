use super::*;
use crate::preferences::*;
struct Fixture {
    root: PathBuf,
    coordinator: Option<Coordinator>,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "fm-operation-preferences-{}-{}",
            std::process::id(),
            IDS.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::create_dir(root.join("dst")).unwrap();
        let c = Coordinator::new(vec![root.clone()], &root.join("journal.jsonl")).unwrap();
        Self {
            root,
            coordinator: Some(c),
        }
    }
    fn request(&self, command: FileCommand, names: &[&str], target: &str) -> FileRequest {
        FileRequest {
            schema: OPERATION_SCHEMA,
            command,
            captured: OperationIntent {
                id: IDS.fetch_add(1, Ordering::Relaxed),
                origin: CommandOrigin::Menu,
                kind: OperationKind::Copy,
                sources: names
                    .iter()
                    .map(|p| platform::locate(&self.root.join(p)).unwrap())
                    .collect(),
                target: platform::locate(&self.root.join(target)).unwrap(),
            },
        }
    }
    fn run(&mut self, r: &FileRequest, p: &Preferences) -> Outcome {
        self.coordinator.as_mut().unwrap().run_with_preferences(
            r,
            p,
            None,
            &Cancel::default(),
            |_| {},
            |_| panic!("unexpected confirmation"),
        )
    }
    fn backup(&mut self, name: &str, incoming_bytes: u64) -> io::Result<backup::BackupArtifact> {
        let source = platform::locate(&self.root.join(name))?;
        let stamp = manifest(&source, &Cancel::default())?;
        let c = self.coordinator.as_mut().unwrap();
        c.backup_run = Some(backup::Run {
            operation: IDS.fetch_add(1, Ordering::Relaxed),
            artifacts: vec![],
        });
        let result = c.backup_before_replace(&source, &stamp, incoming_bytes, &Cancel::default());
        let artifacts = c.backup_run.take().unwrap().artifacts;
        result?;
        Ok(artifacts.into_iter().next().unwrap())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Restore only exact Shell receipts created by this fixture before deleting its own tree.
        if let Some(c) = self.coordinator.take() {
            let saved = c
                .undo
                .iter()
                .chain(&c.redo)
                .chain(&c.preserved)
                .flat_map(|tx| tx.inverse.iter().chain(&tx.completed))
                .filter_map(|i| match i {
                    Inverse::Restore(s) => Some(s.shell.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            drop(c);
            for (i, s) in saved.into_iter().enumerate() {
                if platform::verify(&s.file).is_ok() {
                    mutations::restore_recycled(
                        &s,
                        &self.root.join(format!("fixture-restored-{i}")),
                        &Cancel::default(),
                    )
                    .expect("restore owned fixture recycle receipt");
                }
            }
        }
        let absolute = fs::canonicalize(&self.root).unwrap();
        let temp = fs::canonicalize(std::env::temp_dir()).unwrap();
        assert_eq!(absolute.parent(), Some(temp.as_path()));
        assert!(
            absolute
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("fm-operation-preferences-")
        );
        fs::remove_dir_all(absolute).unwrap();
    }
}
fn complete(o: &Outcome) {
    assert!(!o.report.items.is_empty());
    assert!(
        o.report
            .items
            .iter()
            .all(|i| matches!(i.state, ItemState::Complete)),
        "{:?}",
        o.report
    );
}
#[test]
fn preference_defaults_and_confirmation_never_confuse_configuration_backup() {
    let p: Preferences = serde_json::from_str("{}").unwrap();
    assert_eq!(p, Preferences::default());
    assert!(!p.file_backup.enabled);
    assert!(
        serde_json::from_str::<FileBackupPreferences>(
            r#"{"enabled":false,"destination":"Anywhere"}"#
        )
        .is_err()
    );
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a"), b"original").unwrap();
    let request = f.request(FileCommand::Recycle, &["src/a"], "src");
    let mut p = p;
    p.operations.delete = DeletePolicy::ConfirmRecycle;
    p.file_backup.enabled = true;
    assert!(p.admit(&request, None).is_err());
    let approval = p.deletion_prompt(&request).unwrap().unwrap().confirm();
    assert!(p.admit(&request, Some(&approval)).is_ok());
    let mut changed = request.clone();
    changed.captured.sources[0].id.object += 1;
    assert!(p.admit(&changed, Some(&approval)).is_err());
    let result = f.run(&request, &p);
    assert!(matches!(result.report.items[0].state, ItemState::Failed(_)));
    assert_eq!(fs::read(f.root.join("src/a")).unwrap(), b"original");
    assert!(!f.root.join("src").join(backup::DIRECTORY).exists());
    assert_eq!(fs::metadata(f.root.join("journal.jsonl")).unwrap().len(), 0);
}
#[test]
fn preference_conflicts_skip_keep_both_and_ask_use_the_same_copy_pipeline() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a.txt"), b"new").unwrap();
    fs::write(f.root.join("dst/a.txt"), b"old").unwrap();
    let mut p = Preferences::default();
    p.operations.conflict = ConflictPolicy::Skip;
    let r = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/a.txt"],
        "dst",
    );
    assert!(matches!(
        f.run(&r, &p).report.items[0].state,
        ItemState::Skipped
    ));
    p.operations.conflict = ConflictPolicy::KeepBoth;
    let r = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/a.txt"],
        "dst",
    );
    complete(&f.run(&r, &p));
    assert_eq!(fs::read(f.root.join("dst/a.txt")).unwrap(), b"old");
    assert_eq!(fs::read(f.root.join("dst/a (1).txt")).unwrap(), b"new");
    p.operations.conflict = ConflictPolicy::Ask;
    let r = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/a.txt"],
        "dst",
    );
    let mut asked = 0;
    let o = f.coordinator.as_mut().unwrap().run_with_preferences(
        &r,
        &p,
        None,
        &Cancel::default(),
        |_| {},
        |c| {
            assert_eq!(c.operation, r.captured.id);
            asked += 1;
            ConflictChoice::Cancel
        },
    );
    assert_eq!(asked, 1);
    assert!(matches!(o.report.items[0].state, ItemState::Cancelled));
}
#[test]
fn preference_progress_notifications_and_history_admission_preserve_undo_redo() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a"), b"same-volume-move").unwrap();
    let mut p = Preferences::default();
    p.operations.history_limit = 1;
    p.operations.show_progress = false;
    p.operations.notify = false;
    let r = f.request(
        FileCommand::Transfer(OperationKind::Move),
        &["src/a"],
        "dst",
    );
    let mut progress = 0;
    let o = f.coordinator.as_mut().unwrap().run_with_preferences(
        &r,
        &p,
        None,
        &Cancel::default(),
        |_| progress += 1,
        |_| panic!(),
    );
    complete(&o);
    assert_eq!(progress, 0);
    assert!(o.effects.notification.is_none());
    let r = f.request(
        FileCommand::Create {
            name: "b".into(),
            directory: false,
        },
        &[],
        "dst",
    );
    let rejected = f.run(&r, &p);
    assert!(!rejected.effects.attention.is_empty());
    assert!(!f.root.join("dst/b").exists());
    assert_eq!(rejected.history.undo.len(), 1);
    let r = f.request(FileCommand::Undo, &[], "");
    complete(&f.run(&r, &p));
    assert!(f.root.join("src/a").exists());
    let r = f.request(FileCommand::Redo, &[], "");
    complete(&f.run(&r, &p));
    assert!(f.root.join("dst/a").exists());
    let r = f.request(FileCommand::Undo, &[], "");
    complete(&f.run(&r, &p));
}
#[test]
fn preference_lowered_history_limit_does_not_drop_receipts_or_restart_recovery() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a"), b"original").unwrap();
    let p = Preferences::default();
    for (old, new) in [("src/a", "b"), ("src/b", "c"), ("src/c", "d")] {
        let r = f.request(FileCommand::Rename { name: new.into() }, &[old], "src");
        complete(&f.run(&r, &p));
    }
    let snapshot = f.coordinator.as_ref().unwrap().history_snapshot();
    let mut p = p;
    p.operations.history_limit = 1;
    let display = history_for_display(snapshot.clone(), &p.operations).unwrap();
    assert_eq!(display.recent.len(), 1);
    assert_eq!(display.undo.len(), 3);
    let r = f.request(FileCommand::Rename { name: "e".into() }, &["src/d"], "src");
    assert!(matches!(
        f.run(&r, &p).report.items[0].state,
        ItemState::Failed(_)
    ));
    drop(f.coordinator.take());
    let c = Coordinator::resume(vec![f.root.clone()], &f.root.join("journal.jsonl")).unwrap();
    assert_eq!(c.undo_depth(), 3);
    f.coordinator = Some(c);
    for _ in 0..3 {
        let r = f.request(FileCommand::Undo, &[], "");
        complete(&f.run(&r, &p));
    }
    assert_eq!(fs::read(f.root.join("src/a")).unwrap(), b"original");
}
#[test]
fn preference_backup_groups_same_parent_and_never_confuses_receipt_names() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/pending.json"), b"first").unwrap();
    fs::write(f.root.join("src/complete.json"), b"second").unwrap();
    let a = f.backup("src/pending.json", 2).unwrap();
    let b = f.backup("src/complete.json", 2).unwrap();
    assert_eq!(a.container.path.parent(), b.container.path.parent());
    assert_eq!(
        fs::read(
            backup::verify_retained(&a, &Cancel::default())
                .unwrap()
                .path
        )
        .unwrap(),
        b"first"
    );
    assert_eq!(
        fs::read(
            backup::verify_retained(&b, &Cancel::default())
                .unwrap()
                .path
        )
        .unwrap(),
        b"second"
    );
    assert_eq!(fs::read(f.root.join("src/pending.json")).unwrap(), b"first");
    let usage =
        backup::inspect_retained(&platform::locate(a.source.path.parent().unwrap()).unwrap())
            .unwrap();
    assert_eq!(usage.entries.len(), 2);
    assert_eq!(usage.reserved_bytes, 11);
}
#[test]
fn preference_replacement_budget_reserves_larger_payload_and_never_cleans_copies() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a"), b"one").unwrap();
    assert!(f.backup("src/a", backup::MAX_FILE_BYTES + 1).is_err());
    assert!(!f.root.join("src").join(backup::DIRECTORY).exists());
    let mut copies = Vec::new();
    fs::write(f.root.join("dst/b"), b"two").unwrap();
    for name in ["src/a", "dst/b", "src/a", "dst/b"] {
        copies.push(f.backup(name, backup::MAX_FILE_BYTES).unwrap());
    }
    assert!(f.backup("src/a", 1).is_err());
    let usage = backup::inspect_budget(&f.root.join(backup::LEDGER_DIRECTORY)).unwrap();
    assert_eq!(usage.retained_files, 4);
    assert_eq!(usage.reserved_bytes, backup::MAX_TOTAL_BYTES);
    assert!(usage.at_capacity);
    drop(f.coordinator.take());
    f.coordinator =
        Some(Coordinator::new(vec![f.root.clone()], &f.root.join("second-journal.jsonl")).unwrap());
    assert!(f.backup("src/a", 1).is_err());
    for copy in copies {
        assert!(fs::read(copy.payload.unwrap().path).unwrap().len() == 3);
    }
    assert_eq!(fs::read(f.root.join("src/a")).unwrap(), b"one");
}
#[test]
fn preference_backup_unknown_directory_and_tampering_fail_closed() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a"), b"original").unwrap();
    let folder = f.root.join("src").join(backup::DIRECTORY);
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("unrelated"), b"leave-me").unwrap();
    assert!(f.backup("src/a", 2).is_err());
    assert!(!folder.join("lock").exists());
    assert_eq!(fs::read(folder.join("unrelated")).unwrap(), b"leave-me");
    // This is a directory created exclusively by this fixture; retain it under a new fixture name.
    fs::rename(&folder, f.root.join("unowned-retained")).unwrap();
    let a = f.backup("src/a", 2).unwrap();
    fs::write(a.payload.as_ref().unwrap().path.clone(), b"changed").unwrap();
    assert!(backup::verify_retained(&a, &Cancel::default()).is_err());
    assert_eq!(fs::read(f.root.join("src/a")).unwrap(), b"original");
}
#[test]
fn preference_backup_nested_storage_and_cancelled_copy_preserve_originals() {
    let mut f = Fixture::new();
    fs::create_dir_all(f.root.join("src/tree").join(backup::DIRECTORY)).unwrap();
    fs::write(f.root.join("src/tree/a"), b"original").unwrap();
    assert!(f.backup("src/tree", 2).is_err());
    assert!(!f.root.join("src").join(backup::DIRECTORY).exists());
    let source = platform::locate(&f.root.join("src/tree/a")).unwrap();
    let stamp = manifest(&source, &Cancel::default()).unwrap();
    let c = f.coordinator.as_mut().unwrap();
    c.backup_run = Some(backup::Run {
        operation: 991,
        artifacts: vec![],
    });
    let cancel = Cancel::default();
    cancel.cancel();
    assert!(
        c.backup_before_replace(&source, &stamp, 0, &cancel)
            .is_err()
    );
    assert!(c.backup_run.take().unwrap().artifacts.is_empty());
    assert_eq!(fs::read(source.path).unwrap(), b"original");
}
#[test]
fn preference_ordinary_delete_and_history_keep_recycle_contract_without_extra_file_backups() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a"), b"fixture-delete").unwrap();
    let mut p = Preferences::default();
    p.file_backup.enabled = true;
    let r = f.request(FileCommand::Recycle, &["src/a"], "src");
    let o = f.run(&r, &p);
    complete(&o);
    assert!(o.effects.backups.is_empty());
    for command in [FileCommand::Undo, FileCommand::Redo, FileCommand::Undo] {
        let r = f.request(command, &[], "");
        let o = f.run(&r, &p);
        complete(&o);
        assert!(o.effects.backups.is_empty());
    }
    assert!(!f.root.join("src").join(backup::DIRECTORY).exists());
    assert_eq!(fs::read(f.root.join("src/a")).unwrap(), b"fixture-delete");
}
#[test]
fn permanent_delete_requires_confirmation_and_records_no_undo() {
    let mut fixture = Fixture::new();
    let path = fixture.root.join("src/retained.txt");
    fs::write(&path, b"owned test fixture").unwrap();
    let preferences = Preferences::default();
    let request = fixture.request(FileCommand::DeletePermanent, &["src/retained.txt"], "src");

    let denied = fixture.run(&request, &preferences);
    assert!(matches!(denied.report.items[0].state, ItemState::Failed(_)));
    assert!(path.is_file());

    let request = fixture.request(FileCommand::DeletePermanent, &["src/retained.txt"], "src");
    let approval = preferences.deletion_prompt(&request).unwrap().unwrap().confirm();
    let completed = fixture.coordinator.as_mut().unwrap().run_with_preferences(
        &request,
        &preferences,
        Some(&approval),
        &Cancel::default(),
        |_| {},
        |_| panic!("unexpected conflict"),
    );
    complete(&completed);
    assert!(completed.report.items[0].source_removed);
    assert!(!completed.report.items[0].undoable);
    assert!(!path.exists());
}

#[test]
fn preference_backup_replacement_preserves_old_bytes_and_is_undoable() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a"), b"new").unwrap();
    fs::write(f.root.join("dst/a"), b"old").unwrap();
    let mut p = Preferences::default();
    p.operations.conflict = ConflictPolicy::Replace;
    p.file_backup.enabled = true;
    let r = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/a"],
        "dst",
    );
    let o = f.run(&r, &p);
    complete(&o);
    assert_eq!(o.effects.backups.len(), 1);
    assert_eq!(
        fs::read(o.effects.backups[0].payload.as_ref().unwrap().path.clone()).unwrap(),
        b"old"
    );
    assert_eq!(fs::read(f.root.join("dst/a")).unwrap(), b"new");
    let r = f.request(FileCommand::Undo, &[], "");
    let o = f.run(&r, &p);
    complete(&o);
    assert!(o.effects.backups.is_empty());
    assert_eq!(fs::read(f.root.join("dst/a")).unwrap(), b"old");
    p.file_backup.enabled = false;
    let r = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/a"],
        "dst",
    );
    let o = f.run(&r, &p);
    complete(&o);
    assert!(o.effects.backups.is_empty());
    assert_eq!(
        backup::inspect_retained(&platform::locate(&f.root.join("dst")).unwrap())
            .unwrap()
            .entries
            .len(),
        1
    );
    let r = f.request(FileCommand::Undo, &[], "");
    complete(&f.run(&r, &p));
    assert_eq!(fs::read(f.root.join("dst/a")).unwrap(), b"old");
}
