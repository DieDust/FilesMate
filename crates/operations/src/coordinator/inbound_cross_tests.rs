//! Regression fixtures are retained under the explicitly marked D/E bases.
use super::*;

struct Fixture {root:PathBuf,peer:PathBuf,c:Coordinator}
impl Fixture {
    fn new()->Self {
        fn base(name:&str)->PathBuf {
            let p=PathBuf::from(std::env::var_os(name).expect("Explicit owned D/E fixture base required"));
            let marker:serde_json::Value=serde_json::from_slice(&fs::read(p.join("OWNED-V82-FIXTURE.json")).unwrap()).unwrap();
            assert_eq!(marker["filesmate_v82_owned_fixture"],true);p
        }
        let name=format!("fm-v82-prior-{}-{}",std::process::id(),IDS.fetch_add(1,Ordering::Relaxed));
        let root=base("FM_V82_FIXTURE_ROOT").join(&name);let peer=base("FM_V82_PEER_ROOT").join(&name);
        for p in [&root,&peer]{fs::create_dir(p).unwrap();fs::create_dir(p.join("src")).unwrap();fs::create_dir(p.join("dst")).unwrap();}
        assert_ne!(platform::locate(&root).unwrap().id.volume,platform::locate(&peer).unwrap().id.volume);
        let c=Coordinator::new_for_scope(ExecutionScope::UserCaptured,&root.join("history.jsonl")).unwrap();Self{root,peer,c}
    }
    fn request(&self,command:FileCommand,sources:&[PathBuf],target:&Path)->FileRequest {
        FileRequest{schema:OPERATION_SCHEMA,command,captured:OperationIntent{id:IDS.fetch_add(1,Ordering::Relaxed),
            origin:CommandOrigin::ExternalDrop,kind:OperationKind::Move,
            sources:sources.iter().map(|p|platform::locate(p).unwrap()).collect(),target:platform::locate(target).unwrap()}}
    }
    fn run(&mut self,r:&FileRequest)->FileReport {self.c.run(r,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel)}
    fn history(&mut self,command:FileCommand)->FileReport {let r=self.request(command,&[],&self.root);self.run(&r)}
    fn recycle(&mut self)->(LocatedFile,FileReport) {
        let path=self.root.join("src/owned.txt");fs::write(&path,b"owned exact recovery payload").unwrap();
        let source=platform::locate(&path).unwrap();let request=self.request(FileCommand::Recycle,&[path],&self.root);
        let report=self.run(&request);(source,report)
    }
    fn evidence(&self,name:&str,report:&FileReport) {
        fs::write(self.root.join(name),serde_json::to_vec_pretty(&serde_json::json!({"fixture":self.root,"report":report,
            "snapshot":self.c.history_snapshot(),"note":"test evidence export; does not establish production journal durability after write failure"})).unwrap()).unwrap();
    }
}
fn complete(r:&FileReport){assert!(!r.items.is_empty());assert!(r.items.iter().all(|i|matches!(i.state,ItemState::Complete)),"{r:?}");}
fn rejected(r:&FileReport){assert!(matches!(&r.items[0].state,ItemState::Failed(m) if m==platform::move_metadata::LINKS),"{r:?}");assert!(r.changed.is_empty());}

#[test]
fn hard_link_cross_batch_refused_both_directions_before_conflict_or_backup() {
    for reverse in [false,true] {
        let mut f=Fixture::new();let (src,dst)=if reverse{(f.peer.join("src"),f.root.join("dst"))}else{(f.root.join("src"),f.peer.join("dst"))};
        fs::create_dir_all(src.join("tree/sub/empty")).unwrap();fs::write(src.join("tree/sub/data"),b"tree payload").unwrap();
        fs::hard_link(src.join("tree/sub/data"),src.join("tree/sub/hardlink")).unwrap();
        fs::write(dst.join("tree"),b"foreign conflict").unwrap();
        let r=f.request(FileCommand::Transfer(OperationKind::Move),&[src.join("tree")],&dst);
        let before=fs::read(f.root.join("history.jsonl")).unwrap();let source=r.captured.sources[0].clone();
        let report=f.c.run(&r,&Cancel::default(),|_|panic!("no progress before admission"),|_|panic!("no conflict before admission"));rejected(&report);
        assert_eq!(platform::locate(&source.path).unwrap(),source);assert_eq!(fs::read(src.join("tree/sub/data")).unwrap(),b"tree payload");
        assert_eq!(platform::locate(&src.join("tree/sub/data")).unwrap().id,platform::locate(&src.join("tree/sub/hardlink")).unwrap().id);
        assert_eq!(fs::read(dst.join("tree")).unwrap(),b"foreign conflict");assert_eq!(fs::read_dir(&dst).unwrap().count(),1);
        assert_eq!(fs::read(f.root.join("history.jsonl")).unwrap(),before);assert!(f.c.seen.is_empty()&&f.c.recovery.is_empty());
        f.evidence("cross-refused.json",&report);
    }
}
#[test]
fn mixed_batch_with_hard_link_refuses_same_volume_item_before_any_mutation() {
    let mut f=Fixture::new();let a=f.root.join("src/same");let b=f.peer.join("src/cross");fs::write(&a,b"same").unwrap();fs::write(&b,b"cross").unwrap();
    fs::hard_link(&b,f.peer.join("src/alias")).unwrap();
    let r=f.request(FileCommand::Transfer(OperationKind::Move),&[a.clone(),b.clone()],&f.root.join("dst"));rejected(&f.run(&r));
    for source in r.captured.sources{assert_eq!(platform::locate(&source.path).unwrap(),source);}
    assert_eq!(fs::read_dir(f.root.join("dst")).unwrap().count(),0);assert!(f.c.undo.is_empty()&&f.c.seen.is_empty());
}
#[test]
fn cross_hard_link_with_backup_enabled_refuses_before_backup_or_replacement() {
    let mut f=Fixture::new();let source=f.root.join("src/conflict");let target=f.peer.join("dst");
    fs::write(&source,b"owned source").unwrap();fs::write(target.join("conflict"),b"foreign destination").unwrap();
    fs::hard_link(&source,f.root.join("src/alias")).unwrap();
    let r=f.request(FileCommand::Transfer(OperationKind::Move),&[source.clone()],&target);
    let mut prefs=crate::preferences::Preferences::default();prefs.file_backup.enabled=true;
    let outcome=f.c.run_with_preferences(&r,&prefs,None,&Cancel::default(),|_|panic!("no admitted progress"),|_|panic!("no conflict"));
    rejected(&outcome.report);assert_eq!(fs::read(&source).unwrap(),b"owned source");assert_eq!(fs::read(target.join("conflict")).unwrap(),b"foreign destination");
    assert!(!source.parent().unwrap().join(backup::DIRECTORY).exists());assert!(!target.join(backup::DIRECTORY).exists());
    assert!(f.c.backup_run.is_none());assert_eq!(fs::metadata(f.root.join("history.jsonl")).unwrap().len(),0);
}
#[test]
fn successful_recycle_then_first_observation_log_write_failure_retains_exact_receipt() {
    let mut f=Fixture::new();let journal=f.root.join("history.jsonl");
    f.c.observation_probe=Some(Box::new(move |writer,view| {
        assert_eq!(view.kind,"recycle");assert!(view.resolved.is_some()&&view.parsing.is_some()&&view.observed.is_some());
        assert!(!view.source.path.exists());*writer=File::open(&journal).unwrap();
    }));
    let (source,report)=f.recycle();let snapshot=f.c.history_snapshot();
    assert!(!source.path.exists());assert!(snapshot.outcome_unknown&&!snapshot.can_undo&&!snapshot.can_redo);
    let receipt=snapshot.shell_recovery.last().unwrap();assert!(receipt.frozen);assert_eq!(receipt.source,source);
    let exact=receipt.resolved.as_ref().unwrap();assert_eq!(exact.id,source.id);platform::verify(exact).unwrap();
    assert_eq!(platform::locate(Path::new(receipt.parsing.as_ref().unwrap())).unwrap().id,source.id);
    assert_eq!(fs::read(&exact.path).unwrap(),b"owned exact recovery payload");assert!(report.items.iter().any(|r|r.source_removed));
    let raw=receipt.observed.clone();assert!(raw.is_some());f.evidence("first-log-write-failure.json",&report);
    let primary=fs::read_to_string(f.root.join("history.jsonl")).unwrap();
    assert!(primary.contains("before_recycle")&&!primary.contains("shell_item_observation"));
    let next=f.request(FileCommand::Create{name:"blocked".into(),directory:true},&[],&f.root.join("dst"));
    let refused=f.run(&next);assert!(refused.items.iter().all(|i|!matches!(i.state,ItemState::Complete)));assert!(!f.root.join("dst/blocked").exists());
    assert_eq!(f.c.history_snapshot().shell_recovery.last().unwrap().observed,raw);
}
#[test]
fn successful_recycle_then_manifest_failure_keeps_raw_and_resolved_recovery() {
    let mut f=Fixture::new();let held=std::sync::Arc::new(std::sync::Mutex::new(None));let probe_held=held.clone();
    f.c.observation_probe=Some(Box::new(move |_,view| {
        *probe_held.lock().unwrap()=Some(fs::OpenOptions::new().read(true).share_mode(0).open(&view.resolved.as_ref().unwrap().path).unwrap());
    }));
    let (source,report)=f.recycle();f.c.observation_probe=None;held.lock().unwrap().take();
    let snapshot=f.c.history_snapshot();assert!(snapshot.outcome_unknown);let receipt=snapshot.shell_recovery.last().unwrap();
    assert!(receipt.frozen&&receipt.observed.is_some()&&receipt.parsing.is_some());let exact=receipt.resolved.as_ref().unwrap();
    assert_eq!(exact.id,source.id);assert_eq!(fs::read(&exact.path).unwrap(),b"owned exact recovery payload");
    f.evidence("validation-failure.json",&report);
}
#[test]
fn late_restore_original_occupant_is_not_replaced_and_owned_stage_is_retained() {
    let mut f=Fixture::new();let (source,report)=f.recycle();complete(&report);
    f.c.restore_publish_probe=Some(Box::new(|path|{fs::write(path,b"foreign late occupant").unwrap();}));
    let report=f.history(FileCommand::Undo);let snapshot=f.c.history_snapshot();assert!(snapshot.outcome_unknown&&!snapshot.can_undo&&!snapshot.can_redo);
    let foreign=platform::locate(&source.path).unwrap();assert_ne!(foreign.id,source.id);assert_eq!(fs::read(&source.path).unwrap(),b"foreign late occupant");
    let receipt=snapshot.shell_recovery.last().unwrap();assert_eq!(receipt.kind,"restore");assert!(receipt.frozen);
    let stage=receipt.resolved.as_ref().unwrap();assert_eq!(stage.id,source.id);assert_ne!(stage.path,source.path);assert_eq!(stage.path.parent(),source.path.parent());
    assert_eq!(fs::read(&stage.path).unwrap(),b"owned exact recovery payload");assert!(receipt.observed.is_some());
    f.evidence("restore-late-conflict.json",&report);
}
#[test]
fn same_volume_recycle_restore_redo_and_resume_still_work() {
    let mut f=Fixture::new();let (source,report)=f.recycle();complete(&report);complete(&f.history(FileCommand::Undo));
    assert_eq!(platform::locate(&source.path).unwrap(),source);complete(&f.history(FileCommand::Redo));assert!(!source.path.exists());
    let journal=f.root.join("history.jsonl");drop(f.c);
    f.c=Coordinator::resume_for_scope(ExecutionScope::UserCaptured,&journal).unwrap();complete(&f.history(FileCommand::Undo));
    assert_eq!(platform::locate(&source.path).unwrap(),source);assert_eq!(fs::read(&source.path).unwrap(),b"owned exact recovery payload");
}
