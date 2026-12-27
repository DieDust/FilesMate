//! Admission and terminal proof for target-owned incoming OLE MOVE with worker integrity proof.
//! The ordinary coordinator owns mutation, conflicts, durable history and Undo.
use fm_contracts::*;
use fm_operations::coordinator::history::HistorySnapshot;
use fm_platform_windows as platform;

pub fn capture(id:u64, origin:CommandOrigin, sources:Vec<LocatedFile>, target:&LocatedFile)
    -> Result<OperationIntent,String> {
    if sources.is_empty() || sources.len()>DIRECTORY_OPERATION_LIMIT {
        return Err("拖放需要 1–1024 项；未执行部分操作".into());
    }
    if !target.path.is_absolute() || !platform::source_snapshot::local_fixed_path(&target.path)
        || sources.iter().any(|s|!s.path.is_absolute()||!platform::source_snapshot::local_fixed_path(&s.path)) {
        return Err("cross_move.volume".into());
    }
    // The worker validates the entire cross-volume batch before it admits the
    // operation. Native MOVE still requires its live, durable completion proof.
    platform::native_drag::validate_transfer(&sources,target)?;
    crate::file_drop::capture(id,origin,OperationKind::Move,sources,&target.path,Some(target.id))
}

/// A queue acknowledgement, aggregate Shell success, partial report, or missing
/// journal receipt is never proof of a completed batch.
pub fn confirmed(intent:&OperationIntent, report:&FileReport, history:&HistorySnapshot)->bool {
    if intent.kind!=OperationKind::Move || report.operation!=intent.id || intent.sources.is_empty()
        || !matches!(&report.command,FileCommand::Transfer(OperationKind::Move))
        || history.completed_move.as_ref().is_none_or(|proof|!proof.matches(intent,report))
        || report.items.len()!=intent.sources.len() || history.outcome_unknown || !history.can_undo
        || !history.undo.iter().any(|tx|tx.operation==intent.id && !tx.blocked && tx.remaining_actions>0
            && matches!(&tx.command,FileCommand::Transfer(OperationKind::Move))) {
        return false;
    }
    if platform::locate(&intent.target.path).ok().as_ref()!=Some(&intent.target) {return false;}
    let mut seen=std::collections::HashSet::new();
    for item in &report.items {
        let (Some(source),Some(destination))=(&item.source,&item.destination) else{return false;};
        if !matches!(item.state,ItemState::Complete) || !item.source_removed || !item.undoable
            || !seen.insert(source.id) || !intent.sources.contains(source)
            || destination.id.volume!=intent.target.id.volume
            || (source.id.volume==intent.target.id.volume && destination.id!=source.id)
            || platform::locate(&destination.path).ok().as_ref()!=Some(destination)
            || destination.path.parent().and_then(|p|platform::locate(p).ok()).is_none_or(|p|p.id!=intent.target.id)
            || !matches!(std::fs::symlink_metadata(&source.path),Err(e) if e.kind()==std::io::ErrorKind::NotFound) {
            return false;
        }
    }
    seen.len()==intent.sources.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_operations::coordinator::Coordinator;
    use std::{path::PathBuf,fs};
    struct Fixture {root:PathBuf}
    impl Fixture {
        fn new()->Self {
            let root=std::env::temp_dir().join(format!("fm-v77-inbound-{}-{}",std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
            fs::create_dir(&root).unwrap();fs::create_dir(root.join("source")).unwrap();fs::create_dir(root.join("target")).unwrap();
            fs::write(root.join("source/a"),b"owned A").unwrap();fs::write(root.join("source/b"),b"owned B").unwrap();Self{root}
        }
        fn intent(&self,id:u64)->OperationIntent {
            capture(id,CommandOrigin::List,vec![platform::locate(&self.root.join("source/a")).unwrap(),
                platform::locate(&self.root.join("source/b")).unwrap()],&platform::locate(&self.root.join("target")).unwrap()).unwrap()
        }
        fn coordinator(&self)->Coordinator {Coordinator::new(vec![self.root.clone()],&self.root.join("history.jsonl")).unwrap()}
        fn run(c:&mut Coordinator,r:FileRequest)->FileReport {c.run(&r,&Cancel::default(),|_|{},|_|ConflictChoice::Replace)}
    }
    impl Drop for Fixture {
        fn drop(&mut self){assert_eq!(self.root.parent(),Some(std::env::temp_dir().as_path()));
            assert_eq!(self.root.canonicalize().unwrap().parent(),Some(std::env::temp_dir().canonicalize().unwrap().as_path()));
            assert!(self.root.file_name().unwrap().to_string_lossy().starts_with("fm-v77-inbound-"));fs::remove_dir_all(&self.root).unwrap();}
    }
    #[test]
    fn incoming_move_real_coordinator_commit_undo_redo_and_restart() {
        let f=Fixture::new();let intent=f.intent(701);let mut c=f.coordinator();
        let report=Fixture::run(&mut c,intent.clone().into());let history=c.history_snapshot();
        assert!(confirmed(&intent,&report,&history));assert_eq!(fs::read(f.root.join("target/a")).unwrap(),b"owned A");
        let mut undo:FileRequest=intent.clone().into();undo.captured.id=702;undo.command=FileCommand::Undo;
        undo.captured.sources.clear();undo.captured.target=platform::locate(&f.root).unwrap();
        let undone=Fixture::run(&mut c,undo.clone());assert!(undone.items.iter().all(|i|matches!(i.state,ItemState::Complete)),"{undone:?}");
        assert_eq!(platform::locate(&f.root.join("source/a")).unwrap().id,intent.sources[0].id);
        assert!(!f.root.join("target/a").exists());assert_eq!(fs::read(f.root.join("source/b")).unwrap(),b"owned B");
        undo.captured.id=703;let redone=c.redo(&undo,&Cancel::default(),|_|{});assert!(redone.items.iter().all(|i|matches!(i.state,ItemState::Complete)));
        drop(c);let c=Coordinator::resume(vec![f.root.clone()],&f.root.join("history.jsonl")).unwrap();
        assert!(c.history_snapshot().can_undo);assert_eq!(platform::locate(&f.root.join("target/b")).unwrap().id,intent.sources[1].id);
    }
    #[test]
    fn incoming_move_never_confirms_missing_durable_receipt_partial_or_wrong_request() {
        let f=Fixture::new();let intent=f.intent(711);let mut c=f.coordinator();let report=Fixture::run(&mut c,intent.clone().into());let history=c.history_snapshot();
        assert!(confirmed(&intent,&report,&history));let mut h=history.clone();h.undo.clear();assert!(!confirmed(&intent,&report,&h));
        h=history.clone();h.outcome_unknown=true;assert!(!confirmed(&intent,&report,&h));
        let mut r=report.clone();r.operation+=1;assert!(!confirmed(&intent,&r,&history));
        r=report.clone();r.command=FileCommand::Undo;assert!(!confirmed(&intent,&r,&history));
        r=report.clone();r.items[0].state=ItemState::OutcomeUnknown("controlled".into());assert!(!confirmed(&intent,&r,&history));
        r=report.clone();r.items[0].undoable=false;assert!(!confirmed(&intent,&r,&history));
        r=report.clone();r.items.pop();assert!(!confirmed(&intent,&r,&history));
        r=report.clone();r.items[1]=r.items[0].clone();assert!(!confirmed(&intent,&r,&history));
    }
    #[test]
    fn incoming_move_replaced_source_and_target_are_rejected_before_execution() {
        let f=Fixture::new();let intent=f.intent(721);fs::rename(f.root.join("source/a"),f.root.join("source/retained-a")).unwrap();
        fs::write(f.root.join("source/a"),b"replacement").unwrap();
        assert!(capture(722,CommandOrigin::List,intent.sources.clone(),&intent.target).is_err());
        let mut c=f.coordinator();let r=Fixture::run(&mut c,intent.clone().into());assert!(!confirmed(&intent,&r,&c.history_snapshot()));
        assert_eq!(fs::read(f.root.join("source/a")).unwrap(),b"replacement");assert!(!f.root.join("target/a").exists());
        let f=Fixture::new();let intent=f.intent(723);fs::rename(f.root.join("target"),f.root.join("retained-target")).unwrap();fs::create_dir(f.root.join("target")).unwrap();
        assert!(capture(724,CommandOrigin::List,intent.sources,&intent.target).is_err());
    }
    #[test]
    fn incoming_copy_is_unchanged_and_cannot_be_reported_as_move() {
        let f=Fixture::new();let mut intent=f.intent(731);intent.kind=OperationKind::Copy;let mut c=f.coordinator();
        let r=Fixture::run(&mut c,intent.clone().into());assert!(!confirmed(&intent,&r,&c.history_snapshot()));
        assert_eq!(fs::read(f.root.join("source/a")).unwrap(),b"owned A");assert_eq!(fs::read(f.root.join("target/a")).unwrap(),b"owned A");
    }
    #[test]
    fn incoming_move_rejects_cross_volume_claims_nested_and_duplicate_sources() {
        let f=Fixture::new();let intent=f.intent(741);let mut wrong=intent.sources.clone();wrong[0].id.volume^=1;
        assert!(capture(742,CommandOrigin::List,wrong,&intent.target).is_err());
        assert!(capture(743,CommandOrigin::List,vec![intent.sources[0].clone(),intent.sources[0].clone()],&intent.target).is_err());
        let source=platform::locate(&f.root.join("source")).unwrap();let target=platform::locate(&f.root.join("source")).unwrap();
        assert!(capture(744,CommandOrigin::List,vec![source],&target).is_err());
    }
    #[test]
    fn incoming_move_directory_tree_uses_existing_coordinator_and_undo() {
        let f=Fixture::new();fs::create_dir_all(f.root.join("source/tree/sub")).unwrap();
        fs::write(f.root.join("source/tree/sub/data"),b"owned nested payload").unwrap();
        let source=platform::locate(&f.root.join("source/tree")).unwrap();let target=platform::locate(&f.root.join("target")).unwrap();
        let intent=capture(751,CommandOrigin::List,vec![source.clone()],&target).unwrap();let mut c=f.coordinator();
        let report=Fixture::run(&mut c,intent.clone().into());assert!(confirmed(&intent,&report,&c.history_snapshot()));
        assert_eq!(fs::read(f.root.join("target/tree/sub/data")).unwrap(),b"owned nested payload");
        let undo=FileRequest{schema:OPERATION_SCHEMA,command:FileCommand::Undo,captured:OperationIntent{id:752,origin:CommandOrigin::List,
            kind:OperationKind::Move,sources:vec![],target:platform::locate(&f.root).unwrap()}};
        let report=Fixture::run(&mut c,undo);assert!(report.items.iter().all(|i|matches!(i.state,ItemState::Complete)));
        assert_eq!(platform::locate(&source.path).unwrap().id,source.id);
        assert_eq!(fs::read(f.root.join("source/tree/sub/data")).unwrap(),b"owned nested payload");
    }
    #[test]
    fn incoming_move_conflict_skip_is_partial_and_never_confirms_the_batch() {
        let f=Fixture::new();fs::write(f.root.join("target/a"),b"occupied target").unwrap();
        let intent=f.intent(761);let mut c=f.coordinator();let report=c.run(&intent.clone().into(),&Cancel::default(),|_|{},|_|ConflictChoice::Skip);
        assert!(!confirmed(&intent,&report,&c.history_snapshot()));assert!(report.items.iter().any(|i|matches!(i.state,ItemState::Skipped)));
        assert_eq!(fs::read(f.root.join("source/a")).unwrap(),b"owned A");assert_eq!(fs::read(f.root.join("target/a")).unwrap(),b"occupied target");
    }
    #[test]
    #[ignore = "Needs a marked second NTFS fixture volume"]
    fn incoming_move_real_second_volume_capture_does_not_mutate() {
        let base = if let Some(base) = std::env::var_os("FM_CROSS_TEST_BASE") {
            let base = PathBuf::from(base);
            assert_eq!(fs::read_to_string(base.join(".filesmate-test-root")).unwrap().trim(), "filesmate-cross-move");
            base
        } else {
            let base = PathBuf::from(std::env::var_os("FM_V77_CROSS_ROOT").expect("second fixture root"));
            let marker:serde_json::Value=serde_json::from_slice(&fs::read(base.join("OWNED-FIXTURE-BASE.json")).unwrap()).unwrap();
            assert_eq!(marker["filesmate_v77_owned_cross_fixture"],true);
            base
        };
        assert!(base.is_absolute() && !fs::symlink_metadata(&base).unwrap().is_symlink());
        let f=Fixture::new();let second=base.join(f.root.file_name().unwrap());fs::create_dir(&second).unwrap();
        struct Second{root:PathBuf,base:PathBuf}
        impl Drop for Second{fn drop(&mut self){assert_eq!(self.root.canonicalize().unwrap().parent(),Some(self.base.canonicalize().unwrap().as_path()));
            assert!(self.root.file_name().unwrap().to_string_lossy().starts_with("fm-v77-inbound-"));fs::remove_dir_all(&self.root).unwrap();}}
        let second=Second{root:second,base};let path=second.root.join("owned");fs::write(&path,b"owned second volume").unwrap();
        let source=platform::locate(&path).unwrap();let target=platform::locate(&f.root.join("target")).unwrap();
        assert_ne!(source.id.volume,target.id.volume);
        let intent=capture(771,CommandOrigin::List,vec![source.clone()],&target).unwrap();
        assert_eq!(intent.kind,OperationKind::Move);
        assert_eq!(intent.sources,[source.clone()]);
        assert_eq!(platform::locate(&path).unwrap(),source);assert_eq!(fs::read(&path).unwrap(),b"owned second volume");assert!(!target.path.join("owned").exists());
    }
}

#[cfg(test)]
mod cross_volume_tests;
