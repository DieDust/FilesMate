//! Background acceptance of the exact drop admission used by bookmark/sidebar/tab/list adapters.
//! Caller supplies two explicitly owned fixture roots. All files are retained as evidence.
use fm_application::file_drop;
use fm_contracts::*;
use fm_operations::coordinator::Coordinator;
use fm_platform_windows as platform;
use serde_json::json;
use std::{fs, path::{Path, PathBuf}, sync::atomic::{AtomicU64, Ordering}};
static IDS: AtomicU64 = AtomicU64::new(91000);
fn next() -> u64 { IDS.fetch_add(1, Ordering::Relaxed) }
fn complete(report: &FileReport) {
    assert!(!report.items.is_empty(), "{report:?}");
    assert!(report.items.iter().all(|r| matches!(r.state, ItemState::Complete)), "{report:?}");
}
fn history(c: &mut Coordinator, root: &Path, command: FileCommand) {
    let request = FileRequest { schema: OPERATION_SCHEMA, command,
        captured: OperationIntent { id: next(), origin: CommandOrigin::Sidebar,
            kind: OperationKind::Copy, sources: vec![], target: platform::locate(root).unwrap() } };
    complete(&c.run(&request, &Cancel::default(), |_| {}, |_| ConflictChoice::Cancel));
}
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    assert_eq!(args.len(), 2);
    let first = fs::canonicalize(PathBuf::from(&args[0])).unwrap();
    let second = fs::canonicalize(PathBuf::from(&args[1])).unwrap();
    for base in [&first,&second] {
        assert_eq!(fs::read_to_string(base.join(".bookmark-fixture")).unwrap(), "owned-bookmark-drop-20261014");
    }
    assert_ne!(platform::locate(&first).unwrap().id.volume, platform::locate(&second).unwrap().id.volume);
    let mut checks = vec![];
    for (name, cross, shift) in [("same-copy",false,false),("same-move",false,true),("cross-copy",true,false),("cross-move",true,true)] {
        let root=first.join(name);fs::create_dir(&root).unwrap();let src=root.join("src");fs::create_dir(&src).unwrap();
        let target=if cross {second.join(name)} else {root.join("target")};fs::create_dir(&target).unwrap();
        let source=src.join("payload.txt");fs::write(&source,b"owned bookmark transfer bytes").unwrap();
        let source_binding=platform::locate(&source).unwrap();let target_binding=platform::locate(&target).unwrap();
        let kind=file_drop::internal_kind(false,shift,false).unwrap();
        let request: FileRequest=file_drop::capture(next(),CommandOrigin::Sidebar,kind,vec![source_binding.clone()],&target,Some(target_binding.id)).unwrap().into();
        let mut c=Coordinator::new(vec![root.clone(),target.clone()],&root.join("journal.jsonl")).unwrap();
        let mut progress=vec![];
        let report=c.run(&request,&Cancel::default(),|p|progress.push(p.phase.clone()),|_|ConflictChoice::Cancel);
        complete(&report);assert!(!progress.is_empty());
        assert_eq!(fs::read(target.join("payload.txt")).unwrap(),b"owned bookmark transfer bytes");
        assert_eq!(source.exists(),!shift);
        if shift && !cross {assert_eq!(platform::locate(&target.join("payload.txt")).unwrap().id,source_binding.id);}
        history(&mut c,&root,FileCommand::Undo);
        assert!(!target.join("payload.txt").exists());assert_eq!(fs::read(&source).unwrap(),b"owned bookmark transfer bytes");
        assert_eq!(platform::locate(&source).unwrap().id,source_binding.id);
        history(&mut c,&root,FileCommand::Redo);
        assert_eq!(fs::read(target.join("payload.txt")).unwrap(),b"owned bookmark transfer bytes");assert_eq!(source.exists(),!shift);
        // Redo restores any own recycled receipt into the fixture; no real user data is involved.
        checks.push(json!({"case":name,"kind":kind,"source_volume":source_binding.id.volume,"target_volume":target_binding.id.volume,"progress_events":progress.len(),"undo_redo":true}));
    }
    let root=first.join("identity");fs::create_dir(&root).unwrap();let target=root.join("target");fs::create_dir(&target).unwrap();
    let binding=platform::locate(&target).unwrap();fs::rename(&target,root.join("retained-target")).unwrap();fs::create_dir(&target).unwrap();
    assert!(file_drop::capture(next(),CommandOrigin::Sidebar,OperationKind::Copy,vec![],&target,Some(binding.id)).is_err());
    let ordinary=root.join("ordinary.txt");fs::write(&ordinary,b"not a directory").unwrap();
    assert!(file_drop::capture(next(),CommandOrigin::Sidebar,OperationKind::Copy,vec![],&ordinary,None).is_err());
    assert!(file_drop::capture(next(),CommandOrigin::Sidebar,OperationKind::Copy,vec![],&root.join("missing"),None).is_err());
    let source=root.join("source.txt");fs::write(&source,b"original").unwrap();
    let old=platform::locate(&source).unwrap();let target_binding=platform::locate(&target).unwrap();
    let request: FileRequest=file_drop::capture(next(),CommandOrigin::Sidebar,OperationKind::Copy,vec![old],&target,Some(target_binding.id)).unwrap().into();
    fs::rename(&source,root.join("retained-source.txt")).unwrap();fs::write(&source,b"replacement").unwrap();
    let mut c=Coordinator::new(vec![root.clone()],&root.join("journal.jsonl")).unwrap();
    let report=c.run(&request,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel);
    assert!(report.items.iter().all(|i|matches!(i.state,ItemState::Failed(_))),"{report:?}");
    assert!(!target.join("source.txt").exists());assert_eq!(fs::read(&source).unwrap(),b"replacement");
    let request:FileRequest=file_drop::capture(next(),CommandOrigin::Sidebar,OperationKind::Copy,vec![platform::locate(&source).unwrap()],&target,Some(target_binding.id)).unwrap().into();
    fs::rename(&target,root.join("target-after-capture")).unwrap();fs::create_dir(&target).unwrap();
    let report=c.run(&request,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel);
    assert!(report.items.iter().all(|i|matches!(i.state,ItemState::Failed(_))),"{report:?}");assert!(!target.join("source.txt").exists());
    checks.push(json!({"case":"identity","replaced_target_before_capture":"rejected","non_directory":"rejected","missing":"rejected","replaced_source_after_capture":"rejected","replaced_target_after_capture":"rejected"}));
    println!("BOOKMARK_DROP_ACCEPTANCE {}",json!({"checks":checks,"fixture_e":first,"fixture_c":second,"source":"real bound drop admission + shared coordinator; no GUI input"}));
}
