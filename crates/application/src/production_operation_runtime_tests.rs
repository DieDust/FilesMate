use super::*;
use fm_operations::coordinator::ExecutionScope;

#[test]
fn system_scope_matches_the_immutable_file_operation_session() {
    let fallback=vec![PathBuf::from(r"C:\fixture-fallback")];
    let configured=vec![PathBuf::from(r"C:\fixture-configured")];
    let mut isolated=Runtime::new();
    assert_eq!(isolated.system_scope(fallback.clone()),ExecutionScope::Isolated(fallback.clone()));
    isolated.configure_operation_scope(ExecutionScope::Isolated(configured.clone())).unwrap();
    assert_eq!(isolated.system_scope(fallback.clone()),ExecutionScope::Isolated(configured));
    assert!(isolated.configure_operation_scope(ExecutionScope::UserCaptured).is_err());
    let mut user=Runtime::new();user.configure_operation_scope(ExecutionScope::UserCaptured).unwrap();
    assert_eq!(user.system_scope(fallback),ExecutionScope::UserCaptured);
    assert_eq!(user.system_scope(vec![]),ExecutionScope::UserCaptured);
}

#[test]
fn production_runtime_explicit_scope_uses_capture_and_keeps_terminal_order() {
    let root = std::env::temp_dir().join(format!("fm-production-runtime-{}", std::process::id()));
    std::fs::create_dir_all(root.join("source")).unwrap();
    std::fs::create_dir(root.join("destination")).unwrap();
    std::fs::create_dir(root.join("profile")).unwrap();
    configure_data_directory(&root.join("profile")).unwrap();
    let source = root.join("source/a.txt"); std::fs::write(&source, b"explicit runtime fixture").unwrap();
    let mut runtime = Runtime::new(); runtime.configure_operation_scope(ExecutionScope::UserCaptured).unwrap();
    assert!(runtime.configure_operation_scope(ExecutionScope::Isolated(vec![root.clone()])).is_err());
    for id in 1..=2 {
        let mut request = FileRequest {
            schema: OPERATION_SCHEMA, command: FileCommand::Transfer(OperationKind::Copy),
            captured: OperationIntent { id, origin: CommandOrigin::Menu, kind: OperationKind::Copy,
                sources: vec![fm_platform_windows::locate(&source).unwrap()],
                target: fm_platform_windows::locate(&root.join("destination")).unwrap() },
        };
        if id == 2 { request.captured.target.id.object += 1; }
        // No isolated roots are authorized; the application-bound mode supplies the policy.
        runtime.operate_request_with_preferences(request, vec![], Default::default(), None).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let mut effects = false;
        loop {
            assert!(std::time::Instant::now() < deadline, "Terminal timeout");
            match runtime.rx.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(Event::OperationEffects(_)) => effects = true,
                Ok(Event::FileOperation { report, history }) => {
                    assert!(effects); assert_eq!(report.operation, id);
                    assert_eq!(history.undo.len(), 1);
                    if id == 1 { assert!(report.items.iter().all(|i| matches!(i.state, ItemState::Complete))); }
                    else { assert!(report.items.iter().all(|i| matches!(i.state, ItemState::Failed(_)))); }
                    runtime.operation_finished(); break;
                }
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {},
                Err(error) => panic!("{error}"),
            }
        }
    }
    assert_eq!(std::fs::read(&source).unwrap(), b"explicit runtime fixture");
    assert_eq!(std::fs::read(root.join("destination/a.txt")).unwrap(), b"explicit runtime fixture");
    assert!(runtime.configure_operation_scope(ExecutionScope::UserCaptured).is_err());
    // Preserve the fixture/profile/journal for review. No user directory is touched.
}
