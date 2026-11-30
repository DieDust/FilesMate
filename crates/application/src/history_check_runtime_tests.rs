use super::*;
#[test]
fn availability_runtime_async_hints_do_not_take_the_gate_and_stale_epochs_are_rejected() {
    let root=std::env::temp_dir().join(format!("fm-availability-runtime-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    for p in ["src","profile"] {std::fs::create_dir_all(root.join(p)).unwrap();}
    std::fs::write(root.join("src/original.bin"),b"owned-runtime-fixture").unwrap();
    configure_data_directory(&root.join("profile")).unwrap();
    let mut runtime=Runtime::new();runtime.configure_operation_scope(fm_operations::coordinator::ExecutionScope::Isolated(vec![root.clone()])).unwrap();
    let make=|id,name:&str,new_name:&str|FileRequest{schema:OPERATION_SCHEMA,command:FileCommand::Rename{name:new_name.into()},captured:OperationIntent{id,origin:CommandOrigin::Menu,kind:OperationKind::Copy,sources:vec![fm_platform_windows::locate(&root.join("src").join(name)).unwrap()],target:fm_platform_windows::locate(&root.join("src")).unwrap()}};
    runtime.operate_request(make(100,"original.bin","renamed.bin"),vec![root.clone()]).unwrap();
    loop {match runtime.rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(){Event::FileOperation{report,..}=>{assert!(matches!(report.items[0].state,ItemState::Complete));runtime.operation_finished();break;},_=>{}}}
    assert!(runtime.poll_history_checks());
    assert!(!runtime.poll_history_checks(),"immediate repeat must be throttled");
    let (epoch,checks)=loop{match runtime.rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(){Event::HistoryChecked{epoch,checks}=>break(epoch,checks),_=>{}}};
    assert!(runtime.history_checks_current(epoch));
    assert_eq!(checks.transactions[0].state,fm_operations::coordinator::history_availability::Availability::Available);
    // Starting another operation must invalidate an otherwise valid delayed result.
    runtime.operate_request(make(101,"renamed.bin","second.bin"),vec![root.clone()]).unwrap();
    assert!(!runtime.history_checks_current(epoch));
    assert!(!runtime.poll_history_checks(),"never start a display probe during an operation");
    loop{match runtime.rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(){Event::FileOperation{report,..}=>{assert!(matches!(report.items[0].state,ItemState::Complete));runtime.operation_finished();break;},_=>{}}}
    assert!(!runtime.history_checks_current(epoch));
    assert!(runtime.poll_history_checks(),"a hint worker must not occupy the operation gate");
    loop{match runtime.rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(){Event::HistoryChecked{epoch:new_epoch,..}=>{assert_ne!(new_epoch,epoch);assert!(runtime.history_checks_current(new_epoch));break;},_=>{}}}
    // Stable hidden checks must be slower than visible checks; reopening preserves proof state.
    std::thread::sleep(std::time::Duration::from_millis(2200));
    assert!(!runtime.poll_history_checks(),"hidden stable history must not poll at 2 seconds");
    runtime.set_history_checks_visible(17,true);assert!(runtime.poll_history_checks());
    loop{if let Event::HistoryChecked{..}=runtime.rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(){break;}}
    std::thread::sleep(std::time::Duration::from_millis(2200));assert!(runtime.poll_history_checks(),"visible history checks at 2 seconds");
    loop{if let Event::HistoryChecked{..}=runtime.rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(){break;}}
    runtime.set_history_checks_visible(17,false);
    std::thread::sleep(std::time::Duration::from_millis(2200));assert!(!runtime.poll_history_checks());
    std::fs::write(root.join("EVIDENCE.json"),serde_json::to_vec_pretty(&serde_json::json!({"checks":checks,"old_epoch_rejected":true,"operation_gate_unblocked":true})).unwrap()).unwrap();
    println!("retained availability fixture: {}",root.display());
}
