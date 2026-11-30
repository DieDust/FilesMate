use super::history::*;
use super::*;

struct Fixture {
    root: PathBuf,
    second: Option<PathBuf>,
    coordinator: Option<Coordinator>,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "fm-history-{}-{}",
            std::process::id(),
            IDS.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir(root.join("dst")).unwrap();
        let coordinator =
            Coordinator::new(vec![root.clone()], &root.join("history.jsonl")).unwrap();
        Self {
            root,
            second: None,
            coordinator: Some(coordinator),
        }
    }
    fn request(&self, command: FileCommand, sources: &[&str], parent: &str) -> FileRequest {
        FileRequest {
            schema: OPERATION_SCHEMA,
            command,
            captured: OperationIntent {
                id: IDS.fetch_add(1, Ordering::Relaxed),
                origin: CommandOrigin::Keyboard,
                kind: OperationKind::Move,
                sources: sources
                    .iter()
                    .map(|p| platform::locate(&self.root.join(p)).unwrap())
                    .collect(),
                target: platform::locate(&self.root.join(parent)).unwrap(),
            },
        }
    }
    fn run(&mut self, request: &FileRequest) -> FileReport {
        self.coordinator.as_mut().unwrap().run(
            request,
            &Cancel::default(),
            |_| {},
            |_| ConflictChoice::Replace,
        )
    }
    fn history(&mut self, direction: HistoryDirection) -> FileReport {
        let request = self.request(FileCommand::Undo, &[], "");
        match direction {
            HistoryDirection::Undo => self.run(&request),
            HistoryDirection::Redo => {
                self.coordinator
                    .as_mut()
                    .unwrap()
                    .redo(&request, &Cancel::default(), |_| {})
            }
        }
    }
    fn restart(&mut self) {
        self.coordinator = None;
        let path = self.root.join("history.jsonl");
        assert_eq!(
            Coordinator::review_journal(&path).unwrap().status,
            RecoveryStatus::Ready
        );
        self.coordinator = Some(Coordinator::resume(vec![self.root.clone()], &path).unwrap());
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Only restore known test receipts into this exact fixture before fixture deletion.
        // Failed verification leaves that receipt untouched for inspection.
        if let Some(coordinator) = &self.coordinator {
            let mut ids = std::collections::HashSet::new();
            for tx in coordinator
                .undo
                .iter()
                .chain(&coordinator.redo)
                .chain(&coordinator.preserved)
            {
                for action in tx.inverse.iter().chain(&tx.completed) {
                    if let Inverse::Restore(saved) = action {
                        if ids.insert(saved.shell.file.id)
                            && manifest(&saved.shell.file, &Cancel::default())
                                .is_ok_and(|s| same_tree(&s, &saved.stamp, true))
                        {
                            // Keep cleanup on the receipt's original volume.
                            if platform::verify(&saved.parent).is_err() {
                                continue;
                            }
                            let destination = saved.parent.path.join(format!(
                                "restored-fixture-{}",
                                IDS.fetch_add(1, Ordering::Relaxed)
                            ));
                            let _ = mutations::restore_recycled(
                                &saved.shell,
                                &destination,
                                &Cancel::default(),
                            );
                        }
                    }
                }
            }
        }
        self.coordinator = None;
        assert_eq!(self.root.parent(), Some(std::env::temp_dir().as_path()));
        let _ = fs::remove_dir_all(&self.root);
        if let Some(second) = &self.second {
            let base = PathBuf::from(std::env::var_os("FM_M3_CROSS_SAMPLE").unwrap());
            assert_eq!(second.parent(), Some(base.as_path()));
            let _ = fs::remove_dir_all(second);
        }
    }
}
fn complete(report: FileReport) {
    assert!(
        !report.items.is_empty()
            && report
                .items
                .iter()
                .all(|i| matches!(i.state, ItemState::Complete)),
        "{report:?}"
    );
}
#[test]
fn history_rename_and_directory_copy_roundtrip_with_restart() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a.txt"), b"original").unwrap();
    let rename = f.request(
        FileCommand::Rename {
            name: "renamed.txt".into(),
        },
        &["src/a.txt"],
        "src",
    );
    complete(f.run(&rename));
    f.restart();
    complete(f.history(HistoryDirection::Undo));
    assert_eq!(fs::read(f.root.join("src/a.txt")).unwrap(), b"original");
    f.restart();
    complete(f.history(HistoryDirection::Redo));
    assert!(!f.root.join("src/a.txt").exists());
    complete(f.history(HistoryDirection::Undo));
    fs::create_dir_all(f.root.join("src/tree/sub")).unwrap();
    fs::write(f.root.join("src/tree/sub/data"), b"nested").unwrap();
    let copy = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/tree"],
        "dst",
    );
    complete(f.run(&copy));
    complete(f.history(HistoryDirection::Undo));
    assert!(!f.root.join("dst/tree").exists());
    f.restart();
    complete(f.history(HistoryDirection::Redo));
    assert_eq!(
        fs::read(f.root.join("dst/tree/sub/data")).unwrap(),
        b"nested"
    );
    assert_eq!(f.coordinator.as_ref().unwrap().redo_depth(), 0);
}
#[test]
fn history_copy_and_move_replacement_roundtrips_preserve_both_versions() {
    for kind in [OperationKind::Copy, OperationKind::Move] {
        let mut f = Fixture::new();
        fs::write(f.root.join("src/a"), b"incoming").unwrap();
        fs::write(f.root.join("dst/a"), b"previous").unwrap();
        let request = f.request(FileCommand::Transfer(kind), &["src/a"], "dst");
        complete(f.run(&request));
        for _ in 0..2 {
            complete(f.history(HistoryDirection::Undo));
            assert_eq!(fs::read(f.root.join("src/a")).unwrap(), b"incoming");
            assert_eq!(fs::read(f.root.join("dst/a")).unwrap(), b"previous");
            complete(f.history(HistoryDirection::Redo));
            assert_eq!(fs::read(f.root.join("dst/a")).unwrap(), b"incoming");
            assert_eq!(f.root.join("src/a").exists(), kind == OperationKind::Copy);
        }
    }
}
#[test]
fn history_create_and_recycle_roundtrips_keep_receipts() {
    let mut f = Fixture::new();
    let create = f.request(
        FileCommand::Create {
            name: "empty".into(),
            directory: true,
        },
        &[],
        "src",
    );
    complete(f.run(&create));
    complete(f.history(HistoryDirection::Undo));
    f.restart();
    complete(f.history(HistoryDirection::Redo));
    assert!(f.root.join("src/empty").is_dir());
    let recycle = f.request(FileCommand::Recycle, &["src/empty"], "src");
    complete(f.run(&recycle));
    complete(f.history(HistoryDirection::Undo));
    complete(f.history(HistoryDirection::Redo));
    assert!(!f.root.join("src/empty").exists());
}
#[test]
fn history_external_content_parent_and_occupied_target_refused() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a"), b"safe").unwrap();
    let request = f.request(FileCommand::Rename { name: "b".into() }, &["src/a"], "src");
    complete(f.run(&request));
    complete(f.history(HistoryDirection::Undo));
    fs::write(f.root.join("src/a"), b"changed").unwrap();
    assert!(matches!(
        f.history(HistoryDirection::Redo).items[0].state,
        ItemState::Failed(_)
    ));
    assert_eq!(fs::read(f.root.join("src/a")).unwrap(), b"changed");
    assert!(!f.root.join("src/b").exists());

    let mut f = Fixture::new();
    fs::write(f.root.join("src/a"), b"safe").unwrap();
    let request = f.request(FileCommand::Rename { name: "b".into() }, &["src/a"], "src");
    complete(f.run(&request));
    complete(f.history(HistoryDirection::Undo));
    fs::write(f.root.join("src/b"), b"occupied").unwrap();
    assert!(matches!(
        f.history(HistoryDirection::Redo).items[0].state,
        ItemState::Failed(_)
    ));
    assert_eq!(fs::read(f.root.join("src/b")).unwrap(), b"occupied");
    fs::remove_file(f.root.join("src/b")).unwrap();
    fs::rename(f.root.join("src"), f.root.join("old-src")).unwrap();
    fs::create_dir(f.root.join("src")).unwrap();
    fs::write(f.root.join("src/a"), b"replacement identity").unwrap();
    assert!(matches!(
        f.history(HistoryDirection::Redo).items[0].state,
        ItemState::Failed(_)
    ));
}
#[test]
fn history_cancel_partial_undo_can_continue_without_losing_reciprocals() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a"), b"a").unwrap();
    fs::write(f.root.join("src/b"), b"b").unwrap();
    let request = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/a", "src/b"],
        "dst",
    );
    complete(f.run(&request));
    let undo = f.request(FileCommand::Undo, &[], "");
    let cancel = Cancel::default();
    let report = f.coordinator.as_mut().unwrap().run(
        &undo,
        &cancel,
        |p| {
            if p.completed_bytes == 1 {
                cancel.cancel();
            }
        },
        |_| ConflictChoice::Cancel,
    );
    assert_eq!(
        report.items.iter().map(|item|item.item).collect::<Vec<_>>(),
        (0..report.items.len()).collect::<Vec<_>>(),
        "partial history terminal must not overwrite a completed receipt identity",
    );
    assert_eq!(
        report
            .items
            .iter()
            .filter(|i| matches!(i.state, ItemState::Complete))
            .count(),
        1
    );
    assert!(
        report
            .items
            .iter()
            .any(|i| matches!(i.state, ItemState::Cancelled))
    );
    assert!(matches!(
        f.history(HistoryDirection::Redo).items[0].state,
        ItemState::Failed(_)
    ));
    let create = f.request(
        FileCommand::Create {
            name: "blocked".into(),
            directory: false,
        },
        &[],
        "dst",
    );
    assert!(matches!(
        f.run(&create).items[0].state,
        ItemState::Failed(_)
    ));
    assert!(!f.root.join("dst/blocked").exists());
    f.restart();
    complete(f.history(HistoryDirection::Undo));
    complete(f.history(HistoryDirection::Redo));
    assert_eq!(fs::read(f.root.join("dst/a")).unwrap(), b"a");
    assert_eq!(fs::read(f.root.join("dst/b")).unwrap(), b"b");
}
#[test]
fn history_new_branch_preserves_abandoned_recycle_receipt() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a"), b"old branch").unwrap();
    let copy = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/a"],
        "dst",
    );
    complete(f.run(&copy));
    complete(f.history(HistoryDirection::Undo));
    let saved = f.coordinator.as_ref().unwrap().history_snapshot().redo[0].locations[0].clone();
    let create = f.request(
        FileCommand::Create {
            name: "new".into(),
            directory: false,
        },
        &[],
        "dst",
    );
    complete(f.run(&create));
    let view = f.coordinator.as_ref().unwrap().history_snapshot();
    assert!(!view.can_redo);
    assert_eq!(view.preserved.len(), 1);
    platform::verify(&saved).unwrap();
    assert_eq!(fs::read(saved.path).unwrap(), b"old branch");
}
#[test]
fn history_batch_swap_roundtrip_and_cancelled_redo_rolls_back() {
    let mut f = Fixture::new();
    let sources = ["src/ab", "src/ba"];
    fs::write(f.root.join(sources[0]), b"first").unwrap();
    fs::write(f.root.join(sources[1]), b"second").unwrap();
    let rule = RenameRule {
        regex: Some("^(a|b)(a|b)$".into()),
        regex_replacement: "$2$1".into(),
        include_extension: true,
        ..Default::default()
    };
    let located = sources
        .iter()
        .map(|s| platform::locate(&f.root.join(s)).unwrap())
        .collect::<Vec<_>>();
    let plan = crate::batch::preview(&located, rule.clone(), &Cancel::default()).unwrap();
    let mut request = f.request(
        FileCommand::BatchRename {
            rule,
            targets: plan.targets,
        },
        &sources,
        "src",
    );
    request.captured.sources = located;
    complete(f.run(&request));
    complete(f.history(HistoryDirection::Undo));
    let redo = f.request(FileCommand::Undo, &[], "");
    let cancel = Cancel::default();
    let result = f.coordinator.as_mut().unwrap().redo(&redo, &cancel, |p| {
        if p.phase == "batch-commit" {
            cancel.cancel();
        }
    });
    assert!(
        result
            .items
            .iter()
            .any(|i| matches!(i.state, ItemState::Cancelled))
    );
    assert_eq!(fs::read(f.root.join("src/ab")).unwrap(), b"first");
    assert_eq!(fs::read(f.root.join("src/ba")).unwrap(), b"second");
    f.restart();
    complete(f.history(HistoryDirection::Redo));
    assert_eq!(fs::read(f.root.join("src/ab")).unwrap(), b"second");
    assert_eq!(fs::read(f.root.join("src/ba")).unwrap(), b"first");
}
#[test]
fn history_torn_unconfirmed_corrupted_and_legacy_logs_never_resume() {
    for suffix in [
        b"{\"event\":\"history_begin\"}\n".as_slice(),
        b"{\"event\":".as_slice(),
    ] {
        let mut f = Fixture::new();
        let create = f.request(
            FileCommand::Create {
                name: "a".into(),
                directory: false,
            },
            &[],
            "dst",
        );
        complete(f.run(&create));
        f.coordinator = None;
        let path = f.root.join("history.jsonl");
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(suffix)
            .unwrap();
        assert_eq!(
            Coordinator::review_journal(&path).unwrap().status,
            RecoveryStatus::OutcomeUnknown
        );
        assert!(Coordinator::resume(vec![f.root.clone()], &path).is_err());
        assert!(f.root.join("dst/a").exists());
    }
    let mut f = Fixture::new();
    let create = f.request(
        FileCommand::Create {
            name: "a".into(),
            directory: false,
        },
        &[],
        "dst",
    );
    complete(f.run(&create));
    f.coordinator = None;
    let path = f.root.join("history.jsonl");
    let text = fs::read_to_string(&path)
        .unwrap()
        .replace("\"retained\":0", "\"retained\":1");
    fs::write(&path, text).unwrap();
    assert_eq!(
        Coordinator::review_journal(&path).unwrap().status,
        RecoveryStatus::OutcomeUnknown
    );
    assert!(Coordinator::resume(vec![f.root.clone()], &path).is_err());
    fs::write(&path, b"{\"event\":\"accepted\"}\n").unwrap();
    assert_eq!(
        Coordinator::review_journal(&path).unwrap().status,
        RecoveryStatus::Legacy
    );
    assert!(Coordinator::resume(vec![f.root.clone()], &path).is_err());
}
#[test]
fn history_unknown_freezes_forward_undo_redo_and_duplicate_id_is_refused() {
    let mut f = Fixture::new();
    let request = f.request(
        FileCommand::Create {
            name: "a".into(),
            directory: false,
        },
        &[],
        "dst",
    );
    complete(f.run(&request));
    assert!(matches!(
        f.run(&request).items[0].state,
        ItemState::Failed(_)
    ));
    f.coordinator.as_mut().unwrap().uncertain = true;
    let original = platform::locate(&f.root.join("dst/a")).unwrap();
    let journal_before = fs::read(f.root.join("history.jsonl")).unwrap();
    let paused_before =
        serde_json::to_vec(&f.coordinator.as_ref().unwrap().history_snapshot()).unwrap();
    assert!(matches!(
        f.history(HistoryDirection::Undo).items[0].state,
        ItemState::Failed(_)
    ));
    assert!(matches!(
        f.history(HistoryDirection::Redo).items[0].state,
        ItemState::Failed(_)
    ));
    let create = f.request(
        FileCommand::Create {
            name: "b".into(),
            directory: false,
        },
        &[],
        "dst",
    );
    assert!(matches!(
        f.run(&create).items[0].state,
        ItemState::Failed(_)
    ));
    assert!(!f.root.join("dst/b").exists());
    platform::verify(&original).unwrap();
    assert!(fs::read(&original.path).unwrap().is_empty());
    assert_eq!(
        fs::read(f.root.join("history.jsonl")).unwrap(),
        journal_before
    );
    assert_eq!(
        serde_json::to_vec(&f.coordinator.as_ref().unwrap().history_snapshot()).unwrap(),
        paused_before
    );
}
#[test]
fn history_active_journal_denies_second_writer() {
    let f = Fixture::new();
    assert!(Coordinator::resume(vec![f.root.clone()], &f.root.join("history.jsonl")).is_err());
}

#[test]
fn history_cancel_partial_redo_can_resume_in_its_original_direction() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a"), b"a").unwrap();
    fs::write(f.root.join("src/b"), b"b").unwrap();
    let copy = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/a", "src/b"],
        "dst",
    );
    complete(f.run(&copy));
    complete(f.history(HistoryDirection::Undo));
    let request = f.request(FileCommand::Undo, &[], "");
    let cancel = Cancel::default();
    let report = f
        .coordinator
        .as_mut()
        .unwrap()
        .redo(&request, &cancel, |p| {
            if p.phase == "redo" && p.completed_bytes == 1 {
                cancel.cancel();
            }
        });
    assert_eq!(
        report.items.iter().map(|item|item.item).collect::<Vec<_>>(),
        (0..report.items.len()).collect::<Vec<_>>(),
        "partial history terminal must not overwrite a completed receipt identity",
    );
    assert_eq!(
        report
            .items
            .iter()
            .filter(|i| matches!(i.state, ItemState::Complete))
            .count(),
        1
    );
    assert!(
        report
            .items
            .iter()
            .any(|i| matches!(i.state, ItemState::Cancelled))
    );
    let view = f.coordinator.as_ref().unwrap().history_snapshot();
    assert!(view.can_redo);
    assert!(!view.can_undo);
    assert_eq!(view.redo[0].completed_actions, 1);
    assert!(matches!(
        f.history(HistoryDirection::Undo).items[0].state,
        ItemState::Failed(_)
    ));
    let create = f.request(
        FileCommand::Create {
            name: "blocked".into(),
            directory: false,
        },
        &[],
        "dst",
    );
    assert!(matches!(
        f.run(&create).items[0].state,
        ItemState::Failed(_)
    ));
    f.restart();
    complete(f.history(HistoryDirection::Redo));
    assert_eq!(fs::read(f.root.join("dst/a")).unwrap(), b"a");
    assert_eq!(fs::read(f.root.join("dst/b")).unwrap(), b"b");
    complete(f.history(HistoryDirection::Undo));
    assert!(!f.root.join("dst/a").exists());
    assert!(!f.root.join("dst/b").exists());
}

#[test]
fn history_cross_volume_refusal_keeps_existing_undo() {

    let mut f=Fixture::new();fs::write(f.root.join("src/a"),b"existing same-volume history").unwrap();
    let prior=f.request(FileCommand::Transfer(OperationKind::Copy),&["src/a"],"dst");complete(f.run(&prior));
    let before=f.coordinator.as_ref().unwrap().history_snapshot();let journal=fs::read(f.root.join("history.jsonl")).unwrap();
    let base=PathBuf::from(std::env::var_os("FM_M3_CROSS_SAMPLE").expect("Explicit cross-volume fixture required"));
    let second=base.join(f.root.file_name().unwrap());fs::create_dir(&second).unwrap();f.second=Some(second.clone());
    let mut r=f.request(FileCommand::Transfer(OperationKind::Move),&["src/a"],"dst");r.captured.target=platform::locate(&second).unwrap();
    assert_ne!(r.captured.sources[0].id.volume,r.captured.target.id.volume);let report=f.run(&r);
    assert!(matches!(&report.items[0].state,ItemState::Failed(m) if m.contains("Cross-volume MOVE disabled")));
    assert_eq!(fs::read(f.root.join("history.jsonl")).unwrap(),journal);assert_eq!(f.coordinator.as_ref().unwrap().history_snapshot().undo.len(),before.undo.len());
    f.restart();complete(f.history(HistoryDirection::Undo));assert_eq!(fs::read(f.root.join("src/a")).unwrap(),b"existing same-volume history");assert!(!f.root.join("dst/a").exists());

}

#[test]
fn history_change_after_preflight_is_rejected_before_recycle() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a"), b"confirmed").unwrap();
    let copy = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/a"],
        "dst",
    );
    complete(f.run(&copy));
    let destination = f.root.join("dst/a");
    let original_id = platform::locate(&destination).unwrap().id;
    let undo = f.request(FileCommand::Undo, &[], "");
    let mut changed = false;
    let report = f.coordinator.as_mut().unwrap().run(
        &undo,
        &Cancel::default(),
        |p| {
            if p.phase == "undo" && !changed {
                changed = true;
                fs::write(&destination, b"foreign update after preflight").unwrap();
            }
        },
        |_| ConflictChoice::Cancel,
    );
    assert!(changed);
    assert!(
        report
            .items
            .iter()
            .all(|i| matches!(i.state, ItemState::Failed(_))),
        "{report:?}"
    );
    assert!(report.changed.is_empty());
    assert_eq!(platform::locate(&destination).unwrap().id, original_id);
    assert_eq!(
        fs::read(&destination).unwrap(),
        b"foreign update after preflight"
    );
    assert_eq!(fs::read(f.root.join("src/a")).unwrap(), b"confirmed");
    assert!(
        !f.coordinator
            .as_ref()
            .unwrap()
            .history_snapshot()
            .outcome_unknown
    );
}

#[test]
fn history_durable_receipt_failure_freezes_without_replaying_published_copy() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a"), b"single verified publication").unwrap();
    let copy = f.request(
        FileCommand::Transfer(OperationKind::Copy),
        &["src/a"],
        "dst",
    );
    let journal = f.coordinator.as_ref().unwrap().journal.try_clone().unwrap();
    let mut injected = false;
    let report = f.coordinator.as_mut().unwrap().run(
        &copy,
        &Cancel::default(),
        |p| {
            if p.phase == "verified publication" && !injected {
                injected = true;
                // Fault injection confined to this fixture: journal refuses the terminal receipt.
                journal.set_len(16 * 1024 * 1024).unwrap();
            }
        },
        |_| ConflictChoice::Cancel,
    );
    assert!(injected);
    assert!(
        report
            .items
            .iter()
            .any(|i| matches!(i.state, ItemState::OutcomeUnknown(_))),
        "{report:?}"
    );
    let destination = platform::locate(&f.root.join("dst/a")).unwrap();
    assert_eq!(
        fs::read(&destination.path).unwrap(),
        b"single verified publication"
    );
    let count = fs::read_dir(f.root.join("dst")).unwrap().count();
    assert!(matches!(
        f.run(&copy).items[0].state,
        ItemState::OutcomeUnknown(_)
    ));
    assert!(matches!(
        f.history(HistoryDirection::Undo).items[0].state,
        ItemState::Failed(_)
    ));
    assert!(matches!(
        f.history(HistoryDirection::Redo).items[0].state,
        ItemState::Failed(_)
    ));
    assert_eq!(fs::read_dir(f.root.join("dst")).unwrap().count(), count);
    let paused = f.coordinator.as_ref().unwrap().history_snapshot();
    assert!(paused.outcome_unknown && !paused.can_undo && !paused.can_redo);
    platform::verify(&destination).unwrap();
    assert_eq!(
        fs::read(f.root.join("src/a")).unwrap(),
        b"single verified publication"
    );
    f.coordinator = None;
    drop(journal);
    let path = f.root.join("history.jsonl");
    assert_eq!(
        Coordinator::review_journal(&path).unwrap().status,
        RecoveryStatus::OutcomeUnknown
    );
    assert!(Coordinator::resume(vec![f.root.clone()], &path).is_err());
    platform::verify(&destination).unwrap();
}

#[test]
fn history_journal_budget_refusal_precedes_new_publication() {
    let mut f = Fixture::new();
    f.coordinator
        .as_mut()
        .unwrap()
        .journal
        .set_len(16 * 1024 * 1024 - 1024)
        .unwrap();
    let create = f.request(
        FileCommand::Create {
            name: "blocked".into(),
            directory: false,
        },
        &[],
        "dst",
    );
    let report = f.run(&create);
    assert!(matches!(report.items[0].state, ItemState::Failed(_)));
    assert!(report.changed.is_empty());
    assert!(!f.root.join("dst/blocked").exists());
}

#[test]
fn history_cross_volume_refusal_preserves_resumable_checkpoint() {

    let mut f=Fixture::new();fs::write(f.root.join("src/a"),b"existing same-volume history").unwrap();
    let prior=f.request(FileCommand::Transfer(OperationKind::Copy),&["src/a"],"dst");complete(f.run(&prior));
    let before=f.coordinator.as_ref().unwrap().history_snapshot();let journal=fs::read(f.root.join("history.jsonl")).unwrap();
    let base=PathBuf::from(std::env::var_os("FM_M3_CROSS_SAMPLE").expect("Explicit cross-volume fixture required"));
    let second=base.join(f.root.file_name().unwrap());fs::create_dir(&second).unwrap();f.second=Some(second.clone());
    let mut r=f.request(FileCommand::Transfer(OperationKind::Move),&["src/a"],"dst");r.captured.target=platform::locate(&second).unwrap();
    assert_ne!(r.captured.sources[0].id.volume,r.captured.target.id.volume);let report=f.run(&r);
    assert!(matches!(&report.items[0].state,ItemState::Failed(m) if m.contains("Cross-volume MOVE disabled")));
    assert_eq!(fs::read(f.root.join("history.jsonl")).unwrap(),journal);assert_eq!(f.coordinator.as_ref().unwrap().history_snapshot().undo.len(),before.undo.len());
    f.restart();complete(f.history(HistoryDirection::Undo));assert_eq!(fs::read(f.root.join("src/a")).unwrap(),b"existing same-volume history");assert!(!f.root.join("dst/a").exists());

}

// Retained local fixtures. These cases never invoke Shell recycle or restore.

struct R4Fixture {
    root: PathBuf,
    coordinator: Option<Coordinator>,
}
impl R4Fixture {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "fm-r4-operations-{label}-{}-{}",
            std::process::id(),
            IDS.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&root).unwrap();
        for name in ["src", "dst"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        let coordinator = Coordinator::new(vec![root.clone()], &root.join("history.jsonl")).unwrap();
        Self { root, coordinator: Some(coordinator) }
    }
    fn c(&self) -> &Coordinator {
        self.coordinator.as_ref().unwrap()
    }
    fn c_mut(&mut self) -> &mut Coordinator {
        self.coordinator.as_mut().unwrap()
    }
    fn request(&self, command: FileCommand, sources: &[PathBuf], target: &Path) -> FileRequest {
        let kind = match &command {
            FileCommand::Transfer(kind) => *kind,
            _ => OperationKind::Move,
        };
        FileRequest {
            schema: OPERATION_SCHEMA,
            command,
            captured: OperationIntent {
                id: IDS.fetch_add(1, Ordering::Relaxed),
                origin: CommandOrigin::Menu,
                kind,
                sources: sources.iter().map(|p| platform::locate(p).unwrap()).collect(),
                target: platform::locate(target).unwrap(),
            },
        }
    }
    fn assert_current_history(&self, expected_undo: usize) {
        let c = self.c();
        let view = c.history_snapshot();
        assert!(!view.outcome_unknown);
        assert_eq!(view.undo.len(), expected_undo);
        assert_eq!(view.can_undo, expected_undo != 0);
        assert!(!view.can_redo);
        assert!(view.redo.is_empty());
        assert!(view.preserved.is_empty());
        assert!(view.shell_recovery.is_empty());
        for transaction in &c.undo {
            assert!(!transaction.blocked);
            assert!(transaction.completed.is_empty());
            // Prove the recorded inverse still matches the live objects, without
            // invoking Copy Undo (which would use the real Shell recycle bin).
            c.preflight_history(transaction, &Cancel::default()).unwrap();
        }
    }
    fn restart(&mut self) {
        self.coordinator = None;
        let journal = self.root.join("history.jsonl");
        assert_eq!(Coordinator::review_journal(&journal).unwrap().status, history::RecoveryStatus::Ready);
        self.coordinator = Some(Coordinator::resume(vec![self.root.clone()], &journal).unwrap());
    }
    fn evidence(&self, report: &FileReport, hashes: serde_json::Value) {
        fs::write(
            self.root.join("EVIDENCE.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "root": self.root,
                "report": report,
                "history": self.c().history_snapshot(),
                "hashes": hashes,
                "shellRecycleOrRestoreInvoked": false,
                "fixtureRetained": true,
            })).unwrap(),
        ).unwrap();
        println!("Retained r4 operation fixture: {}", self.root.display());
    }
}
fn r4_digest(path: &Path) -> String {
    format!("{:x}", Sha256::digest(fs::read(path).unwrap()))
}
fn r4_complete(report: &FileReport) {
    assert!(!report.items.is_empty(), "{report:?}");
    assert!(report.items.iter().all(|i| matches!(i.state, ItemState::Complete)), "{report:?}");
}

#[test]
fn r4_same_volume_copy_move_skip_keep_both_keep_hashes_and_restartable_history() {
    for kind in [OperationKind::Copy, OperationKind::Move] {
        for choice in [None, Some(ConflictChoice::Skip), Some(ConflictChoice::KeepBoth)] {
            let mut f = R4Fixture::new("matrix");
            let source_path = f.root.join("src/tree");
            fs::create_dir_all(source_path.join("nested/empty")).unwrap();
            fs::write(source_path.join("empty.bin"), []).unwrap();
            let payload = (0..400_000).map(|n| (n % 239) as u8).collect::<Vec<_>>();
            fs::write(source_path.join("nested/data.bin"), &payload).unwrap();
            let source = platform::locate(&source_path).unwrap();
            let initial = manifest(&source, &Cancel::default()).unwrap();
            let before = r4_digest(&source_path.join("nested/data.bin"));
            let target = f.root.join("dst");
            assert_eq!(source.id.volume, platform::locate(&target).unwrap().id.volume);
            let occupied = target.join("tree");
            let conflict = choice.map(|_| {
                fs::create_dir(&occupied).unwrap();
                fs::write(occupied.join("existing.bin"), b"prior destination payload").unwrap();
                let file = platform::locate(&occupied).unwrap();
                let stamp = manifest(&file, &Cancel::default()).unwrap();
                (file, stamp)
            });
            let request = f.request(FileCommand::Transfer(kind), &[source_path.clone()], &target);
            let decisions = std::cell::Cell::new(0);
            let report = f.c_mut().run(
                &request,
                &Cancel::default(),
                |_| {},
                |_| {
                    decisions.set(decisions.get() + 1);
                    choice.expect("empty target must not require a conflict decision")
                },
            );
            assert_eq!(decisions.get(), usize::from(choice.is_some()));
            assert_eq!(report.items.len(), 1);
            if let Some((file, stamp)) = &conflict {
                assert!(same_tree(stamp, &manifest(file, &Cancel::default()).unwrap(), true));
            }
            let skipped = choice == Some(ConflictChoice::Skip);
            let destination = target.join(if choice == Some(ConflictChoice::KeepBoth) { "tree (1)" } else { "tree" });
            if skipped {
                assert!(matches!(report.items[0].state, ItemState::Skipped));
                assert!(report.items[0].destination.is_none());
                assert!(!report.items[0].source_removed);
                assert!(!report.items[0].undoable);
                assert!(report.changed.is_empty());
                assert!(same_tree(&initial, &manifest(&source, &Cancel::default()).unwrap(), true));
                assert_eq!(r4_digest(&source_path.join("nested/data.bin")), before);
                assert!(!target.join("tree (1)").exists());
            } else {
                r4_complete(&report);
                let published = platform::locate(&destination).unwrap();
                assert_eq!(report.items[0].destination.as_ref(), Some(&published));
                assert_eq!(report.items[0].source_removed, kind == OperationKind::Move);
                assert!(report.items[0].undoable);
                assert!(same_tree(&initial, &manifest(&published, &Cancel::default()).unwrap(), kind == OperationKind::Move));
                assert_eq!(r4_digest(&destination.join("nested/data.bin")), before);
                assert!(destination.join("nested/empty").is_dir());
                assert_eq!(fs::metadata(destination.join("empty.bin")).unwrap().len(), 0);
                if kind == OperationKind::Copy {
                    assert_ne!(published.id, source.id);
                    assert!(same_tree(&initial, &manifest(&source, &Cancel::default()).unwrap(), true));
                } else {
                    assert_eq!(published.id, source.id);
                    assert!(!source_path.exists());
                }
            }
            f.assert_current_history(usize::from(!skipped));
            f.restart();
            f.assert_current_history(usize::from(!skipped));
            let actual = if skipped || kind == OperationKind::Copy {
                r4_digest(&source_path.join("nested/data.bin"))
            } else {
                r4_digest(&destination.join("nested/data.bin"))
            };
            assert_eq!(actual, before);
            f.evidence(&report, serde_json::json!({"initialSha256": before, "retainedSha256": actual}));
        }
    }
}

#[test]
fn r4_same_volume_copy_move_partial_cancel_keeps_hashes_and_current_history() {
    for kind in [OperationKind::Copy, OperationKind::Move] {
        let mut f = R4Fixture::new("partial-cancel");
        let paths = ["a.bin", "b.bin", "c.bin"].map(|name| f.root.join("src").join(name));
        for (i, path) in paths.iter().enumerate() {
            fs::write(path, vec![31 + i as u8; 300_000]).unwrap();
        }
        let sources = paths.iter().map(|p| platform::locate(p).unwrap()).collect::<Vec<_>>();
        let before = paths.iter().map(|p| r4_digest(p)).collect::<Vec<_>>();
        let target = f.root.join("dst");
        let request = f.request(FileCommand::Transfer(kind), &paths, &target);
        let cancel = Cancel::default();
        let report = f.c_mut().run(
            &request,
            &cancel,
            |p| {
                if matches!(p.detail, Some(OperationProgressDetail::ItemStarted { index: 1, .. })) {
                    cancel.cancel();
                }
            },
            |_| panic!("dedicated empty target must not conflict"),
        );
        assert_eq!(report.items.len(), 3);
        assert!(matches!(report.items[0].state, ItemState::Complete));
        assert_eq!(report.items[0].source_removed, kind == OperationKind::Move);
        assert!(report.items[0].undoable);
        for receipt in &report.items[1..] {
            assert!(matches!(receipt.state, ItemState::Cancelled));
            assert!(!receipt.source_removed);
            assert!(!receipt.undoable);
            assert!(receipt.destination.is_none());
        }
        assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
        for (i, source) in sources.iter().enumerate() {
            if i == 0 {
                let published = target.join("a.bin");
                assert_eq!(r4_digest(&published), before[i]);
                if kind == OperationKind::Move {
                    assert_eq!(platform::locate(&published).unwrap().id, source.id);
                    assert!(!source.path.exists());
                } else {
                    assert_eq!(r4_digest(&source.path), before[i]);
                    assert_eq!(platform::locate(&source.path).unwrap().id, source.id);
                }
            } else {
                assert_eq!(r4_digest(&source.path), before[i]);
                assert_eq!(platform::locate(&source.path).unwrap().id, source.id);
                assert!(!target.join(source.path.file_name().unwrap()).exists());
            }
        }
        f.assert_current_history(1);
        f.restart();
        f.assert_current_history(1);
        if kind == OperationKind::Move {
            let undo = f.request(FileCommand::Undo, &[], &f.root);
            r4_complete(&f.c_mut().run(&undo, &Cancel::default(), |_| {}, |_| panic!()));
            let view = f.c().history_snapshot();
            assert!(!view.outcome_unknown);
            assert!(view.can_redo);
            assert!(!view.can_undo);
            for (i, source) in sources.iter().enumerate() {
                assert_eq!(r4_digest(&source.path), before[i]);
                assert_eq!(platform::locate(&source.path).unwrap().id, source.id);
            }
            let redo = f.request(FileCommand::Redo, &[], &f.root);
            r4_complete(&f.c_mut().run(&redo, &Cancel::default(), |_| {}, |_| panic!()));
            assert_eq!(r4_digest(&target.join("a.bin")), before[0]);
            assert_eq!(platform::locate(&target.join("a.bin")).unwrap().id, sources[0].id);
            assert!(!paths[0].exists());
            f.assert_current_history(1);
        }
        f.evidence(&report, serde_json::json!({"sourceSha256Before": before, "allHashesAndIdentitiesVerified": true}));
    }
}
