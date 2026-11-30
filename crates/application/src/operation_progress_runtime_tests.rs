use super::*;
use fm_operations::coordinator::ExecutionScope;

#[test]
fn progress_data_runtime_copy_and_conflict_cancel_keep_receipts_sources_and_hidden_progress() {
    let root = std::env::temp_dir().join(format!(
        "fm-progress-data-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    for dir in ["source", "destination", "profile"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    configure_data_directory(&root.join("profile")).unwrap();
    let fixtures = [
        ("资料一.txt", vec![0x41u8; 262144]),
        ("资料二.txt", vec![0x42u8; 393216]),
    ];
    for (name, bytes) in &fixtures {
        std::fs::write(root.join("source").join(name), bytes).unwrap();
    }
    let mut runtime = Runtime::new();
    runtime
        .configure_operation_scope(ExecutionScope::Isolated(vec![root.clone()]))
        .unwrap();
    let mut prefs = fm_operations::preferences::Preferences::default();
    prefs.operations.show_progress = false;
    assert!(!prefs.file_backup.enabled);
    assert_eq!(
        prefs.operations.conflict,
        fm_contracts::operation_preferences::ConflictPolicy::Ask
    );
    for id in [9101, 9102] {
        let request = FileRequest {
            schema: OPERATION_SCHEMA,
            command: FileCommand::Transfer(OperationKind::Copy),
            captured: OperationIntent {
                id,
                origin: CommandOrigin::Menu,
                kind: OperationKind::Copy,
                sources: fixtures
                    .iter()
                    .map(|(name, _)| {
                        fm_platform_windows::locate(&root.join("source").join(name)).unwrap()
                    })
                    .collect(),
                target: fm_platform_windows::locate(&root.join("destination")).unwrap(),
            },
        };
        runtime
            .operate_request_with_preferences(request, vec![root.clone()], prefs.clone(), None)
            .unwrap();
        assert_eq!(runtime.file_operation_progress().unwrap().operation, id);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let mut effects = false;
        let mut conflict = false;
        loop {
            assert!(
                std::time::Instant::now() < deadline,
                "file operation terminal timeout; fixture retained at {}",
                root.display()
            );
            match runtime
                .rx
                .recv_timeout(std::time::Duration::from_millis(20))
            {
                Ok(Event::Progress(_)) => panic!("hidden legacy progress must remain hidden"),
                Ok(Event::OperationEffects(_)) => effects = true,
                Ok(Event::Conflict(c)) => {
                    assert_eq!(id, 9102);
                    assert_eq!(c.operation, id);
                    conflict = true;
                    let s = runtime.file_operation_progress().unwrap();
                    assert_eq!(s.status, FileProgressStatus::WaitingForConflict);
                    assert!(s.source.is_some());
                    assert!(s.current_destination.is_some());
                    runtime.cancel_operation();
                    let s = runtime.file_operation_progress().unwrap();
                    assert!(s.cancellation.requested);
                    if !s.status.terminal() {
                        assert!(!s.cancellation.acknowledged);
                        assert_eq!(s.status, FileProgressStatus::CancelRequested);
                    }
                }
                Ok(Event::FileOperation { report, .. }) => {
                    assert!(effects);
                    let s = runtime.file_operation_progress().unwrap();
                    assert_eq!(s.operation, id);
                    if id == 9101 {
                        assert!(!conflict);
                        assert!(
                            report
                                .items
                                .iter()
                                .all(|i| matches!(i.state, ItemState::Complete))
                        );
                        assert_eq!(s.status, FileProgressStatus::Succeeded);
                        assert_eq!(s.items.completed, 2);
                        assert_eq!(s.items.total, Some(2));
                        assert_eq!(
                            s.bytes.unwrap(),
                            ProgressCounter {
                                completed: 655360,
                                total: Some(655360),
                                overflowed: false
                            }
                        );
                        assert_eq!(s.percentage.unwrap().value, 100);
                    } else {
                        assert!(conflict);
                        assert!(
                            report
                                .items
                                .iter()
                                .all(|i| matches!(i.state, ItemState::Cancelled))
                        );
                        assert_eq!(s.status, FileProgressStatus::Cancelled);
                        assert!(s.cancellation.acknowledged);
                        assert_eq!(s.items.cancelled, 2);
                        assert_eq!(s.percentage, None);
                    }
                    assert!(!s.controls.pause.supported);
                    assert!(!s.controls.resume.supported);
                    runtime.operation_finished();
                    assert_eq!(runtime.file_operation_progress(), Some(s));
                    break;
                }
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(e) => panic!("{e}"),
            }
        }
    }
    for (name, bytes) in &fixtures {
        assert_eq!(
            std::fs::read(root.join("source").join(name)).unwrap(),
            *bytes
        );
        assert_eq!(
            std::fs::read(root.join("destination").join(name)).unwrap(),
            *bytes
        );
    }
    println!(
        "Preserved safe copy/cancel fixture, profile and durable journals: {}",
        root.display()
    );
}
