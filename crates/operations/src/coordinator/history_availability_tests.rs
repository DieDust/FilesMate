use super::*;
use std::{fs, path::PathBuf};

struct Fixture { root:PathBuf, coordinator:Coordinator, original:LocatedFile, modified:std::time::SystemTime }
impl Fixture {
    fn new(label:&str,size:usize)->Self {
        let root=std::env::temp_dir().join(format!("fm-availability-{label}-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(root.join("src")).unwrap();fs::create_dir_all(root.join("profile")).unwrap();
        fs::write(root.join("src/original.bin"),vec![0x31;size]).unwrap();
        let original=fm_platform_windows::locate(&root.join("src/original.bin")).unwrap();
        let modified=fs::metadata(&original.path).unwrap().modified().unwrap();
        let mut coordinator=Coordinator::new(vec![root.clone()],&root.join("profile/journal.jsonl")).unwrap();
        let req=FileRequest{schema:OPERATION_SCHEMA,command:FileCommand::Rename{name:"renamed.bin".into()},captured:OperationIntent{id:100,origin:CommandOrigin::Menu,kind:OperationKind::Copy,sources:vec![original.clone()],target:fm_platform_windows::locate(&root.join("src")).unwrap()}};
        let report=coordinator.run(&req,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel);
        assert!(matches!(report.items[0].state,ItemState::Complete));
        Self{root,coordinator,original,modified}
    }
    fn path(&self)->PathBuf {self.root.join("src/renamed.bin")}
    fn check(&self,cache:&mut ProbeCache)->(HistoryChecks,ProbeStats) {cache.check(self.coordinator.history_probe())}
    fn settle(&self,cache:&mut ProbeCache)->(HistoryChecks,u64) {
        let mut bytes=0;
        for _ in 0..100 {
            let (checks,stats)=self.check(cache);bytes+=stats.hashed_bytes;
            assert!(stats.hashed_bytes<=4*1024*1024);
            if checks.transactions[0].state!=Availability::Unchecked{return(checks,bytes);}
        }
        panic!("availability did not settle; owned fixture retained");
    }
    fn undo(&mut self)->FileReport {
        let req=FileRequest{schema:OPERATION_SCHEMA,command:FileCommand::Undo,captured:OperationIntent{id:101,origin:CommandOrigin::Menu,kind:OperationKind::Copy,sources:vec![],target:fm_platform_windows::locate(&self.root.join("src")).unwrap()}};
        self.coordinator.run(&req,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel)
    }
    fn record(&self,checks:&HistoryChecks,extra:serde_json::Value) {
        fs::write(self.root.join("EVIDENCE.json"),serde_json::to_vec_pretty(&serde_json::json!({"checks":checks,"extra":extra,"original":self.original,"fixture_retained":true,"system_recycle_or_delete_invoked":false})).unwrap()).unwrap();
        println!("retained availability fixture: {}",self.root.display());
    }
}
#[test]
fn availability_normal_undo_and_cached_reopen_do_not_rehash() {
    let mut f=Fixture::new("normal",65536);let mut cache=ProbeCache::default();
    let (checks,bytes)=f.settle(&mut cache);assert_eq!(checks.transactions[0].state,Availability::Available);assert_eq!(bytes,65536);
    let (again,stats)=f.check(&mut cache);assert_eq!(checks,again);assert_eq!(stats.hashed_bytes,0);assert!(stats.cache_hits>0);
    assert!(matches!(f.undo().items[0].state,ItemState::Complete));
    assert_eq!(fm_platform_windows::locate(&f.original.path).unwrap().id,f.original.id);
    f.record(&checks,serde_json::json!({"reopen_stats":stats,"normal_undo_completed":true}));
}
#[test]
fn availability_same_size_content_change_and_mtime_only_are_blocked() {
    for mtime_only in [false,true] {
        let f=Fixture::new(if mtime_only{"mtime"}else{"same-size"},65536);let mut cache=ProbeCache::default();
        assert_eq!(f.settle(&mut cache).0.transactions[0].state,Availability::Available);
        if !mtime_only {fs::write(f.path(),vec![0x72;65536]).unwrap();}
        fs::File::options().write(true).open(f.path()).unwrap().set_times(fs::FileTimes::new().set_modified(f.modified+std::time::Duration::from_secs(2))).unwrap();
        let (checks,stats)=f.check(&mut cache);assert_eq!(checks.transactions[0].state,Availability::Changed);assert_eq!(stats.hashed_bytes,0);
        f.record(&checks,serde_json::json!({"metadata_detected":true,"mtime_only":mtime_only}));
    }
}
#[test]
fn availability_restored_mtime_same_size_content_still_requires_digest() {
    let f=Fixture::new("restored-mtime",65536);let mut cache=ProbeCache::default();assert_eq!(f.settle(&mut cache).0.transactions[0].state,Availability::Available);
    fs::write(f.path(),vec![0x72;65536]).unwrap();
    fs::File::options().write(true).open(f.path()).unwrap().set_times(fs::FileTimes::new().set_modified(f.modified)).unwrap();
    assert_eq!(fs::metadata(f.path()).unwrap().modified().unwrap(),f.modified);
    let (checks,bytes)=f.settle(&mut cache);assert_eq!(checks.transactions[0].state,Availability::Changed);assert_eq!(bytes,65536);
    f.record(&checks,serde_json::json!({"same_size_and_mtime":true,"rehash_bytes":bytes}));
}
#[test]
fn availability_external_rename_delete_and_identity_replace_are_distinct() {
    for mode in ["renamed","deleted","replaced"] {
        let f=Fixture::new(mode,65536);let mut cache=ProbeCache::default();assert_eq!(f.settle(&mut cache).0.transactions[0].state,Availability::Available);
        if mode=="deleted" {fs::remove_file(f.path()).unwrap();} // Explicitly generated fixture only.
        else {fs::rename(f.path(),f.root.join("src/externally-moved.bin")).unwrap();}
        if mode=="replaced" {fs::write(f.path(),vec![0x31;65536]).unwrap();}
        let (checks,_)=f.check(&mut cache);assert_eq!(checks.transactions[0].state,if mode=="replaced"{Availability::Replaced}else{Availability::Missing});
        f.record(&checks,serde_json::json!({"mode":mode}));
    }
}
#[test]
fn availability_original_path_occupied_and_toctou_remain_safe() {
    for occupied in [false,true] {
        let mut f=Fixture::new(if occupied{"occupied"}else{"toctou"},65536);let mut cache=ProbeCache::default();let checked=f.settle(&mut cache).0;assert_eq!(checked.transactions[0].state,Availability::Available);
        if occupied {fs::write(&f.original.path,b"external-occupant").unwrap();let(checks,_)=f.check(&mut cache);assert_eq!(checks.transactions[0].state,Availability::Occupied);}
        else {fs::write(f.path(),vec![0x72;65536]).unwrap();}
        // Deliberately execute using a formerly-Available hint: the original live preflight must reject it.
        let result=f.undo();assert!(matches!(result.items[0].state,ItemState::Failed(_)));assert!(f.path().exists());
        if occupied {assert_eq!(fs::read(&f.original.path).unwrap(),b"external-occupant");}
        else {assert_eq!(fs::read(f.path()).unwrap(),vec![0x72;65536]);assert!(!f.original.path.exists());}
        f.record(&checked,serde_json::json!({"undo_report":result,"live_preflight_rejected":true,"occupied":occupied}));
    }
}
#[test]
fn availability_large_file_hash_is_chunked_and_then_cached() {
    let f=Fixture::new("large",12*1024*1024);let mut cache=ProbeCache::default();
    let (pending,first)=f.check(&mut cache);assert_eq!(pending.transactions[0].state,Availability::Unchecked);assert!(first.hashed_bytes<=4*1024*1024);
    let (available,remaining)=f.settle(&mut cache);assert_eq!(available.transactions[0].state,Availability::Available);assert_eq!(first.hashed_bytes+remaining,12*1024*1024);
    let (again,stats)=f.check(&mut cache);assert_eq!(again,available);assert_eq!(stats.hashed_bytes,0);
    f.record(&available,serde_json::json!({"first_stats":first,"remaining_hash_bytes":remaining,"cached_stats":stats}));
}
#[test]
fn availability_directory_extra_children_invalidate_cached_proofs() {
    let mut f=Fixture::new("directory",1024);
    fs::create_dir_all(f.root.join("src/tree/nested")).unwrap();fs::create_dir_all(f.root.join("dst")).unwrap();
    fs::write(f.root.join("src/tree/nested/payload.bin"),b"owned-tree").unwrap();
    let req=FileRequest{schema:OPERATION_SCHEMA,command:FileCommand::Transfer(OperationKind::Copy),captured:OperationIntent{id:102,origin:CommandOrigin::Menu,kind:OperationKind::Copy,sources:vec![fm_platform_windows::locate(&f.root.join("src/tree")).unwrap()],target:fm_platform_windows::locate(&f.root.join("dst")).unwrap()}};
    assert!(matches!(f.coordinator.run(&req,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel).items[0].state,ItemState::Complete));
    let mut cache=ProbeCache::default();let checked=f.settle(&mut cache).0;assert_eq!(checked.transactions[0].state,Availability::Available);
    fs::write(f.root.join("dst/tree/nested/new-external.bin"),b"external-owned-fixture").unwrap();
    let (checks,_)=f.settle(&mut cache);assert_eq!(checks.transactions[0].state,Availability::Changed);
    assert_eq!(fs::read(f.root.join("dst/tree/nested/payload.bin")).unwrap(),b"owned-tree");
    f.record(&checks,serde_json::json!({"added_child_preserved":true,"no_undo_or_delete_invoked":true}));
}
#[test]
fn availability_case_only_rename_remains_undoable() {
    let mut f=Fixture::new("case-only",1024);
    let req=FileRequest{schema:OPERATION_SCHEMA,command:FileCommand::Rename{name:"RENAMED.bin".into()},captured:OperationIntent{id:102,origin:CommandOrigin::Menu,kind:OperationKind::Copy,sources:vec![fm_platform_windows::locate(&f.path()).unwrap()],target:fm_platform_windows::locate(&f.root.join("src")).unwrap()}};
    assert!(matches!(f.coordinator.run(&req,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel).items[0].state,ItemState::Complete));
    let (checks,_)=f.settle(&mut ProbeCache::default());assert_eq!(checks.transactions[0].state,Availability::Available);
    // Use a fresh allocator ID after the additional forward operation.
    let req=FileRequest{schema:OPERATION_SCHEMA,command:FileCommand::Undo,captured:OperationIntent{id:103,origin:CommandOrigin::Menu,kind:OperationKind::Copy,sources:vec![],target:fm_platform_windows::locate(&f.root.join("src")).unwrap()}};
    assert!(matches!(f.coordinator.run(&req,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel).items[0].state,ItemState::Complete));
    assert_eq!(fm_platform_windows::locate(&f.path()).unwrap().id,f.original.id);
    f.record(&checks,serde_json::json!({"case_alias_undo_completed":true}));
}
