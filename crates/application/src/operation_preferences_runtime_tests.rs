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
