use super::*;
use fm_operations::{
    coordinator::Coordinator,
    preferences::{ConflictPolicy, DeletePolicy, Preferences},
};
use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
static TEST_IDS: AtomicU64 = AtomicU64::new(1);
struct Fixture {
    root: PathBuf,
    runtime: Option<Runtime>,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "fm-preference-runtime-{}-{}",
            std::process::id(),
            TEST_IDS.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::create_dir(root.join("dst")).unwrap();
        let mut runtime = Runtime::new();
        runtime.coordinator = Some(Arc::new(Mutex::new(
            Coordinator::new(vec![root.clone()], &root.join("journal.jsonl")).unwrap(),
        )));
        Self {
            root,
            runtime: Some(runtime),
        }
    }
    fn request(&self, id: u64, command: FileCommand) -> FileRequest {
        FileRequest {
            schema: OPERATION_SCHEMA,
            command,
            captured: OperationIntent {
                id,
                origin: CommandOrigin::Menu,
                kind: OperationKind::Copy,
                sources: vec![fm_platform_windows::locate(&self.root.join("src/a")).unwrap()],
                target: fm_platform_windows::locate(&self.root.join("dst")).unwrap(),
            },
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        drop(self.runtime.take());
        let root = fs::canonicalize(&self.root).unwrap();
        let temp = fs::canonicalize(std::env::temp_dir()).unwrap();
        assert_eq!(root.parent(), Some(temp.as_path()));
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("fm-preference-runtime-")
        );
        fs::remove_dir_all(root).unwrap();
    }
}
#[test]
fn operation_preferences_runtime_routes_policy_terminal_and_suppresses_only_progress() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a"), vec![13u8; 300_000]).unwrap();
    fs::write(f.root.join("dst/a"), b"existing").unwrap();
    let mut prefs = Preferences::default();
    prefs.operations.conflict = ConflictPolicy::KeepBoth;
    prefs.operations.show_progress = false;
    prefs.operations.notify = false;
    let request = f.request(11, FileCommand::Transfer(OperationKind::Copy));
    let runtime = f.runtime.as_mut().unwrap();
    runtime
        .operate_request_with_preferences(request, vec![f.root.clone()], prefs, None)
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut effects = false;
    loop {
        assert!(Instant::now() < deadline, "terminal event timeout");
        match runtime.rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Event::OperationEffects(e)) => {
                assert_eq!(e.operation, 11);
                assert!(e.notification.is_none());
                effects = true;
            }
            Ok(Event::FileOperation { report, history }) => {
                assert!(effects);
                assert!(
                    report
                        .items
                        .iter()
                        .all(|i| matches!(i.state, ItemState::Complete))
                );
                assert_eq!(history.undo.len(), 1);
                runtime.operation_finished();
                break;
            }
            Ok(Event::Progress(_)) => panic!("suppressed progress was emitted"),
            Ok(Event::Conflict(_)) => panic!("policy was not consumed"),
            Ok(_) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(e) => panic!("{e}"),
        }
    }
    assert_eq!(fs::read(f.root.join("dst/a")).unwrap(), b"existing");
    assert_eq!(
        fs::metadata(f.root.join("dst/a (1)")).unwrap().len(),
        300_000
    );
}
#[test]
fn operation_preferences_runtime_confirmation_rejects_before_any_worker_or_backup_write() {
    let mut f = Fixture::new();
    fs::write(f.root.join("src/a"), b"original").unwrap();
    let mut prefs = Preferences::default();
    prefs.operations.delete = DeletePolicy::ConfirmRecycle;
    prefs.file_backup.enabled = true;
    let request = f.request(12, FileCommand::Recycle);
    let runtime = f.runtime.as_mut().unwrap();
    assert!(
        runtime
            .operate_request_with_preferences(request, vec![f.root.clone()], prefs, None)
            .is_err()
    );
    assert!(runtime.operation.is_none());
    assert!(runtime.rx.try_recv().is_err());
    assert_eq!(fs::metadata(f.root.join("journal.jsonl")).unwrap().len(), 0);
    assert_eq!(fs::read(f.root.join("src/a")).unwrap(), b"original");
    assert!(!f.root.join("src/.filesmate-backups").exists());
}

impl Fixture {
    fn run_batch(
        &mut self,
        id: u64,
        command: FileCommand,
        names: &[&str],
        mut decide: impl FnMut(&FileConflict) -> (ConflictChoice, bool),
    ) -> FileReport {
        let request = FileRequest {
            schema: OPERATION_SCHEMA,
            captured: OperationIntent {
                id,
                origin: CommandOrigin::Keyboard,
                kind: match command {
                    FileCommand::Transfer(kind) => kind,
                    _ => OperationKind::Copy,
                },
                sources: names
                    .iter()
                    .map(|name| {
                        fm_platform_windows::locate(&self.root.join("src").join(name)).unwrap()
                    })
                    .collect(),
                target: fm_platform_windows::locate(&self.root.join("dst")).unwrap(),
            },
            command,
        };
        let runtime = self.runtime.as_mut().unwrap();
        let mut prefs = Preferences::default();
        prefs.operations.conflict = ConflictPolicy::Ask;
        runtime
            .operate_request_with_preferences(request, vec![self.root.clone()], prefs, None)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            assert!(Instant::now() < deadline, "batch timed out");
            match runtime.rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Event::Conflict(conflict)) => {
                    let (choice, all) = decide(&conflict);
                    runtime.resolve_conflict_with_scope(choice, all).unwrap();
                }
                Ok(Event::FileOperation { report, .. }) => {
                    runtime.operation_finished();
                    return report;
                }
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(e) => panic!("{e}"),
            }
        }
    }
}

#[test]
fn one_choice_for_ten_conflicts_is_scoped_to_the_transfer_and_move_can_be_undone() {
    let mut f = Fixture::new();
    let names = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
    for name in names {
        fs::write(f.root.join("src").join(name), format!("new {name}")).unwrap();
        fs::write(f.root.join("dst").join(name), format!("old {name}")).unwrap();
    }
    for (id, kind, choice) in [
        (21, OperationKind::Copy, ConflictChoice::Skip),
        (22, OperationKind::Copy, ConflictChoice::KeepBoth),
        (23, OperationKind::Move, ConflictChoice::Replace),
    ] {
        let mut prompts = 0;
        let report = f.run_batch(id, FileCommand::Transfer(kind), &names, |conflict| {
            prompts += 1;
            assert_eq!(operation_policy::remaining_conflicts(conflict).count(), 9);
            (choice, true)
        });
        assert_eq!((prompts, report.items.len()), (1, 10));
        for (name, receipt) in names.iter().zip(&report.items) {
            let replaced = choice == ConflictChoice::Replace;
            assert!(
                match choice {
                    ConflictChoice::Skip => matches!(receipt.state, ItemState::Skipped),
                    _ => matches!(receipt.state, ItemState::Complete) && receipt.undoable,
                },
                "{receipt:?}"
            );
            let dst = f.root.join("dst");
            let version = if replaced { "new" } else { "old" };
            assert_eq!(
                fs::read_to_string(dst.join(name)).unwrap(),
                format!("{version} {name}")
            );
            assert_eq!(f.root.join("src").join(name).exists(), !replaced);
            if choice == ConflictChoice::KeepBoth {
                assert_eq!(
                    fs::read_to_string(dst.join(format!("{name} (1)"))).unwrap(),
                    format!("new {name}")
                );
            }
        }
    }
    let undo = f.run_batch(24, FileCommand::Undo, &[], |_| {
        panic!("unexpected undo prompt")
    });
    assert!(
        undo.items
            .iter()
            .all(|r| matches!(r.state, ItemState::Complete)),
        "{undo:?}"
    );
    for name in names {
        assert_eq!(
            fs::read_to_string(f.root.join("src").join(name)).unwrap(),
            format!("new {name}")
        );
        assert_eq!(
            fs::read_to_string(f.root.join("dst").join(name)).unwrap(),
            format!("old {name}")
        );
    }
}

#[test]
fn batch_does_not_cover_settled_items_other_kinds_or_changed_and_new_destinations() {
    let mut f = Fixture::new();
    let names = ["a", "b", "folder", "c", "changed", "new", "mismatch"];
    let dst = f.root.join("dst");
    for name in names {
        let src = f.root.join("src").join(name);
        if name == "folder" {
            fs::create_dir(src).unwrap();
        } else {
            fs::write(src, b"incoming").unwrap();
        }
        match name {
            "folder" | "mismatch" => fs::create_dir(dst.join(name)).unwrap(),
            "new" => {}
            _ => fs::write(dst.join(name), b"old").unwrap(),
        }
    }
    let mut prompts = Vec::new();
    let report = f.run_batch(
        31,
        FileCommand::Transfer(OperationKind::Copy),
        &names,
        |conflict| {
            prompts.push(conflict.item);
            if conflict.item == 1 {
                let remaining: Vec<_> = operation_policy::remaining_conflicts(conflict)
                    .map(|c| c.item)
                    .collect();
                assert_eq!(remaining, [3, 4]);
                fs::rename(dst.join("changed"), dst.join("previous")).unwrap();
                fs::write(dst.join("changed"), b"changed").unwrap();
                fs::write(dst.join("new"), b"added").unwrap();
                return (ConflictChoice::KeepBoth, true);
            }
            (ConflictChoice::Skip, false)
        },
    );
    assert_eq!(prompts, [0, 1, 2, 4, 5, 6], "{report:?}");
    assert!(dst.join("b (1)").exists() && dst.join("c (1)").exists());
    assert_eq!(fs::read(dst.join("changed")).unwrap(), b"changed");
    assert_eq!(fs::read(dst.join("new")).unwrap(), b"added");
    assert!(dst.join("mismatch").is_dir());
}
