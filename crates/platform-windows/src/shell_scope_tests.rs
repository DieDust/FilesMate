use super::*;

fn fixture(name:&str)->PathBuf {
    let root=std::env::temp_dir().join(format!("fm-system-scope-{}-{name}",std::process::id()));
    assert!(!root.exists());std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(root.join("isolated")).unwrap();
    std::fs::write(root.join("outside.txt"),b"task-created harmless text").unwrap();root
}
fn request(path:&std::path::Path,command:SystemCommand)->SystemRequest {
    SystemRequest{schema:1,id:1,session:1,origin:CommandOrigin::Menu,command,files:vec![crate::locate(path).unwrap()]}
}
#[test] fn captured_user_scope_and_fixture_scope_share_identity_checks_without_fallback() {
    let root=fixture("policy");let path=root.join("outside.txt");let r=request(&path,SystemCommand::Open);
    let isolated=ExecutionScope::Isolated(vec![root.join("isolated")]);
    for command in [SystemCommand::Open,SystemCommand::Properties] {
        let r=SystemRequest{command,..r.clone()};
        assert!(prepare_scoped(&r,&ExecutionScope::UserCaptured,&Cancel::default()).is_ok());
        assert!(prepare_scoped(&r,&isolated,&Cancel::default()).err().unwrap().contains("样本范围"));
        assert!(prepare_scoped(&r,&ExecutionScope::Isolated(vec![]),&Cancel::default()).is_err());
        assert!(prepare_scoped(&r,&ExecutionScope::Isolated(vec![root.join("missing")]),&Cancel::default()).is_err());
    }
    assert!(properties_available_scoped(&r.files,&ExecutionScope::UserCaptured,&Cancel::default()).is_ok());
    assert!(properties_available_scoped(&r.files,&isolated,&Cancel::default()).is_err());
    std::fs::write(root.join("isolated/in.txt"),b"inside").unwrap();
    assert!(prepare_scoped(&request(&root.join("isolated/in.txt"),SystemCommand::Properties),&isolated,&Cancel::default()).is_ok());
}
#[test] fn user_scope_rejects_replaced_missing_and_cancelled_targets() {
    let root=fixture("identity");let path=root.join("outside.txt");let r=request(&path,SystemCommand::Open);
    std::fs::rename(&path,root.join("original.txt")).unwrap();std::fs::write(&path,b"replacement").unwrap();
    assert!(prepare_scoped(&r,&ExecutionScope::UserCaptured,&Cancel::default()).err().unwrap().contains("身份已变化"));
    assert!(matches!(execute_scoped(0,&r,&ExecutionScope::UserCaptured,&Cancel::default()),SystemOutcome::Failed(e) if e.contains("身份已变化")));
    std::fs::remove_file(&path).unwrap();
    assert!(prepare_scoped(&r,&ExecutionScope::UserCaptured,&Cancel::default()).err().unwrap().contains("失效"));
    let cancel=Cancel::default();cancel.cancel();
    assert!(matches!(execute_scoped(0,&r,&ExecutionScope::UserCaptured,&cancel),SystemOutcome::Cancelled));
}
#[test] fn user_metadata_validation_does_not_lock_property_edits_or_ancestor_rename() {
    let root=fixture("leases");let path=root.join("outside.txt");let r=request(&path,SystemCommand::Properties);
    let held=prepare_scoped(&r,&ExecutionScope::UserCaptured,&Cancel::default()).unwrap();
    std::fs::rename(&path,root.join("renamed.txt")).unwrap();
    std::fs::rename(&root,root.with_extension("moved")).unwrap();drop(held);
}
