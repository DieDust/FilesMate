//! Coordinator/serde/journal regression. Shell output is an inert receipt, never a bin action.
use super::*;

struct Fixture { root: PathBuf, c: Coordinator }
impl Fixture {
    fn new() -> Self {
        let root=std::env::temp_dir().join(format!("fm-lifecycle-{}-{}",std::process::id(),IDS.fetch_add(1,Ordering::Relaxed)));
        fs::create_dir(&root).unwrap();
        let c=Coordinator::new(vec![root.clone()],&root.join("history.jsonl")).unwrap();
        Self{root,c}
    }
    fn request(&self,id:u64,command:FileCommand)->FileRequest {
        FileRequest{schema:OPERATION_SCHEMA,command,captured:OperationIntent{id,origin:CommandOrigin::Keyboard,
            kind:OperationKind::Move,sources:vec![],target:platform::locate(&self.root).unwrap()}}
    }
    fn tree(&self,n:usize)->Vec<Stamp> {
        let path=self.root.join("owned-tree");
        (0..n).map(|i| {
            let relative=if i==0{PathBuf::new()}else{PathBuf::from(format!("owned-fixture-entry-{i:04}-known.txt"))};
            let id=FileId{volume:2431402980,object:281474980217835+i as u64};
            Stamp{file:LocatedFile{id,path:tree_path(&path,&relative)},relative:LocatedFile{id,path:relative},
                directory:i==0,size:if i==0{0}else{66},modified:1793894337207549900,digest:[157;32],streams:Vec::new()}
        }).collect()
    }
}
fn tx(id:u64)->Transaction {
    Transaction{cross_moves: Vec::new(), authority:vec![],relocations:vec![],command:FileCommand::Recycle,completed:vec![],batch:false,id,inverse:vec![],retained:0,blocked:false}
}

#[test]
fn recycle_access_denial_never_unfreezes_changed_missing_or_observed_items() {
    verify_recycle_refusal(mutations::RecycleRefusal::AccessDenied, "0x80270021");
}

#[test]
fn recycle_access_sharing_conflict_requires_an_intact_original_without_a_receipt() {
    verify_recycle_refusal(mutations::RecycleRefusal::InUse, "0x80270027");
}

#[test]
fn recycle_access_unspecified_usb_error_requires_the_entire_original_tree() {
    verify_generic_recycle_error(mutations::RecycleRefusal::Unspecified, mutations::RECYCLE_FAILED);
}

#[test]
fn recycle_access_removable_bin_error_requires_the_entire_original_tree() {
    verify_generic_recycle_error(mutations::RecycleRefusal::RemovableBin, mutations::RECYCLE_REMOVABLE);
}

fn verify_generic_recycle_error(reason: mutations::RecycleRefusal, retained_message: &str) {
    for case in ["intact", "changed", "missing", "replaced", "observed", "ambiguous"] {
        let mut f = Fixture::new();
        let path = f.root.join("Recordings");
        fs::create_dir(&path).unwrap();
        let child = path.join("recording.ts");
        fs::write(&child, "original").unwrap();
        let mut source = platform::locate(&path).unwrap();
        let stamp = manifest(&source, &Cancel::default()).unwrap();
        let slot = f.c.reserve_recovery("recycle", &source, &path, None, None, &stamp).unwrap();
        match case {
            "changed" => fs::write(&child, "modified").unwrap(),
            "missing" => fs::rename(&path, f.root.join("moved")).unwrap(),
            "replaced" => {
                fs::rename(&path, f.root.join("old")).unwrap();
                fs::create_dir(&path).unwrap();
                fs::write(&child, "original").unwrap();
            }
            "ambiguous" => source.id.object = 0,
            _ => {}
        }
        let obs = mutations::ShellObservation {
            completed: None,
            observed: (case == "observed").then(|| ("unknown".into(), f.root.join("bin"))),
            failure: Some("Shell aggregate outcome: 0x80004005; Shell omitted the per-item receipt".into()),
            recycle_refusal: Some(reason),
        };
        let err = f.c.settle_recycle_observation(slot, obs, &source, &stamp, None, Default::default()).unwrap_err();
        let retained = case == "intact";
        assert_eq!(err.to_string() == retained_message, retained, "{case}");
        assert_eq!(f.c.history_snapshot().outcome_unknown, !retained, "{case}");
        assert_eq!(f.c.recovery[slot].view.verified_recycle_refusal(), retained, "{case}");
        assert_eq!(f.c.recovery[slot].view.frozen, !retained, "{case}");
        if retained {
            assert_eq!(fs::read(&child).unwrap(), b"original");
        }
    }
}

fn verify_recycle_refusal(refusal: mutations::RecycleRefusal, code: &str) {
    for case in ["verified", "changed", "missing", "replaced", "observed"] {
        let mut f = Fixture::new();
        let path = f.root.join("protected.txt");
        fs::write(&path, "original").unwrap();
        let source = platform::locate(&path).unwrap();
        let stamp = manifest(&source, &Cancel::default()).unwrap();
        let slot = f.c.reserve_recovery("recycle", &source, &path, None, None, &stamp).unwrap();
        match case {
            "changed" => fs::write(&path, "different").unwrap(),
            "missing" => fs::rename(&path, f.root.join("moved.txt")).unwrap(),
            "replaced" => {
                fs::rename(&path, f.root.join("original.txt")).unwrap();
                fs::write(&path, "original").unwrap();
            }
            _ => {}
        }
        let observation = mutations::ShellObservation {
            completed: None,
            observed: (case == "observed").then(|| ("unresolved".into(), f.root.join("observed"))),
            failure: Some(format!("Shell aggregate outcome: {code}")),
            recycle_refusal: Some(refusal),
        };
        let err = f.c.settle_recycle_observation(slot, observation, &source, &stamp, None, Default::default()).unwrap_err();
        assert_eq!(err.kind() == refusal.retained_error().kind(), case == "verified", "{case}");
        assert_eq!(err.to_string() == refusal.retained_error().to_string(), case == "verified", "{case}");
        assert_eq!(f.c.history_snapshot().outcome_unknown, case != "verified", "{case}");
        assert_eq!(f.c.recovery[slot].view.frozen, case != "verified", "{case}");
        assert_eq!(f.c.recovery[slot].view.verified_recycle_refusal(), case == "verified", "{case}");
        f.c.recovery[slot].view.frozen = true;
        assert!(!f.c.recovery[slot].view.verified_recycle_refusal());
    }
}

#[test]
fn aborted_recycle_does_not_pause_mutations_when_the_original_verifies() {
    for original_intact in [true, false] {
        let mut f = Fixture::new();
        let path = f.root.join("owned-recycle-abort.txt");
        fs::write(&path, "original").unwrap();
        let source = platform::locate(&path).unwrap();
        let stamp = manifest(&source, &Cancel::default()).unwrap();
        let slot = f.c.reserve_recovery("recycle", &source, &source.path, None, None, &stamp).unwrap();
        if !original_intact { fs::write(&path, "changed contents").unwrap(); }
        let observation = mutations::ShellObservation {
            completed: None, observed: None, failure: Some("Shell item outcome 0x80004004".into()),
            recycle_refusal: Some(mutations::RecycleRefusal::Aborted),
        };
        let result = f.c.settle_recycle_observation(slot, observation, &source, &stamp, None, Default::default());
        assert_eq!(result.unwrap_err().to_string() == mutations::RECYCLE_ABORTED, original_intact);
        assert_eq!(f.c.history_snapshot().outcome_unknown, !original_intact);
        assert_eq!(f.c.recovery[slot].view.frozen, !original_intact);
    }
}
fn commit_observed_recycle(f:&mut Fixture,request:&FileRequest,tree:Vec<Stamp>,mut tx:Transaction) {
    let source=tree[0].file.clone();
    // These are the real durable producers in saved()/run()/finish_history(). Only native Shell and manifest I/O are inert.
    f.c.log_recycle_before(&source,&tree).unwrap();
    let slot=f.c.reserve_recovery("recycle",&source,&source.path,None,None,&tree).unwrap();
    let file=LocatedFile{id:source.id,path:f.root.join("$Recycle.Bin/owned-result")};
    let shell=mutations::Recycled{parsing:file.path.to_str().unwrap().into(),file:file.clone()};
    f.c.own_observation(slot,mutations::ShellObservation{completed:Some(shell.clone()),observed:Some((shell.parsing.clone(),file.path.clone())),failure:None,recycle_refusal:None});
    f.c.log_observation(slot).unwrap();
    let stamp=relocate_manifest(&tree,&file);
    f.c.recovery[slot].view.phase="recycle identity and tree verified".into();
    f.c.log_recycled(&source,&shell,&stamp,&None).unwrap();
    tx.retained=tree_bytes(&stamp);
    tx.inverse.push(Inverse::Restore(Saved{pair:None,shell,stamp,original:source.path.clone(),parent:platform::locate(&f.root).unwrap()}));
    f.c.retained+=tx.retained;f.c.undo.push(tx);
    let item=ItemReceipt{item:0,source:Some(source),destination:Some(file),state:ItemState::Complete,source_removed:true,undoable:true};
    f.c.log(serde_json::json!({"event":"item","operation":request.captured.id,"receipt":item})).unwrap();
    let report=FileReport{operation:request.captured.id,command:request.command.clone(),items:vec![item],undo_depth:1,changed:vec![]};
    f.c.log(serde_json::json!({"event":"terminal","report":report})).unwrap();
    let report=f.c.finish_history(None,report);
    assert!(report.items.iter().all(|i|matches!(i.state,ItemState::Complete)),"synthetic receipt commit failed");
}

#[test]
fn admitted_recycle_reserves_next_undo_after_its_own_real_durable_growth() {
    let mut f=Fixture::new();let tree=f.tree(4094);
    let request=f.request(1112,FileCommand::Recycle);
    f.c.begin_history(&request,None).unwrap();
    f.c.log(serde_json::json!({"schema":OPERATION_SCHEMA,"event":"accepted","request":request})).unwrap();
    let transaction=tx(1112);
    let admitted=f.c.metadata_budget(&transaction,metadata_bytes(&tree).unwrap())
        .and_then(|_|f.c.recycle_lifecycle_budget(&request,&transaction,metadata_bytes(&tree)?)).is_ok();
    println!("forward_admitted={admitted} metadata={} journal={}",metadata_bytes(&tree).unwrap(),f.c.journal.metadata().unwrap().len());
    if admitted {
        commit_observed_recycle(&mut f,&request,tree,transaction);
        println!("after_checkpoint={} journal={}",f.c.checkpoint_size().unwrap(),f.c.journal.metadata().unwrap().len());
        let undo=f.request(1190,FileCommand::Undo);
        let result=f.c.begin_history(&undo,Some(HistoryDirection::Undo));
        assert!(result.is_ok(),"undoable forward admission stranded its next inverse: {result:?}");
        assert!(f.c.seen.contains(&1190));
    } else {
        assert!(f.c.recovery.is_empty() && f.c.undo.is_empty());
        assert!(!f.c.seen.contains(&1190));
        let bytes=fs::read(&f.c.journal_path).unwrap();
        assert!(!String::from_utf8(bytes).unwrap().contains("before_recycle"));
    }
}

#[test]
fn small_inert_receipts_fit_the_reserved_real_checkpoint_and_log_growth() {
    for count in [1,64,256] {
        let mut f=Fixture::new();let tree=f.tree(count);let request=f.request(11,FileCommand::Recycle);let transaction=tx(11);
        f.c.begin_history(&request,None).unwrap();
        f.c.log(serde_json::json!({"schema":OPERATION_SCHEMA,"event":"accepted","request":request})).unwrap();
        let before=f.c.journal.metadata().unwrap().len();
        let reservation=f.c.recycle_reservation(&request,&transaction,metadata_bytes(&tree).unwrap()).unwrap();
        f.c.recycle_lifecycle_budget(&request,&transaction,metadata_bytes(&tree).unwrap()).unwrap();
        commit_observed_recycle(&mut f,&request,tree,transaction);
        let after=f.c.journal.metadata().unwrap().len();let checkpoint=f.c.checkpoint_size().unwrap();
        assert!(checkpoint<=reservation.checkpoint && after-before<=reservation.forward as u64);
        let undo=f.request(12,FileCommand::Undo);
        f.c.begin_history(&undo,Some(HistoryDirection::Undo)).unwrap();
        println!("count={count} checkpoint={checkpoint}/{} forward={}/{} reserved={}",reservation.checkpoint,after-before,reservation.forward,reservation.required());
    }
}

#[test]
fn lifecycle_session_threshold_accepts_exactly_and_refuses_one_byte_over() {
    let f=Fixture::new();let r=f.c.recycle_reservation(&f.request(1,FileCommand::Recycle),&tx(1),metadata_bytes(&f.tree(1)).unwrap()).unwrap();
    assert!(r.required()<16*1024*1024);
    let edge=16*1024*1024-r.required();
    assert!(r.check(edge-1).is_ok());assert!(r.check(edge).is_ok());assert!(r.check(edge+1).is_err());assert!(r.check(u64::MAX).is_err());
}

#[test]
fn lifecycle_record_threshold_counts_the_commit_envelope() {
    use super::super::recycle_budget::Reservation;
    assert!(Reservation{checkpoint:8*1024*1024-128,forward:1,inverse:1}.check(0).is_ok());
    assert!(Reservation{checkpoint:8*1024*1024-127,forward:1,inverse:1}.check(0).is_err());
}

#[test]
fn actual_forward_consumer_refuses_before_shell_and_keeps_seen_and_data() {
    let mut f=Fixture::new();let source=f.root.join("known.txt");fs::write(&source,b"owned source bytes").unwrap();
    let original=platform::locate(&source).unwrap();
    let mut request=f.request(101,FileCommand::Recycle);request.captured.sources.push(original.clone());
    let tree=manifest(&original,&Cancel::default()).unwrap();let reservation=f.c.recycle_reservation(&request,&tx(101),metadata_bytes(&tree).unwrap()).unwrap();
    let target=(16*1024*1024-reservation.required()+1) as usize;
    let empty=serde_json::to_vec(&serde_json::json!({"event":"fixture_padding","text":""})).unwrap().len()+1;
    f.c.log(serde_json::json!({"event":"fixture_padding","text":"x".repeat(target-empty)})).unwrap();
    // The old forward-only guard still permits this setup; the new lifetime guard must be the refusal.
    f.c.metadata_budget(&tx(101),metadata_bytes(&tree).unwrap()).unwrap();
    let report=f.c.run(&request,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel);
    assert!(matches!(&report.items[0].state,ItemState::Failed(m) if m.contains("complete Recycle/Undo lifecycle")));
    assert!(!report.items[0].source_removed && !report.items[0].undoable && report.changed.is_empty());
    assert_eq!(platform::locate(&source).unwrap().id,original.id);assert_eq!(fs::read(&source).unwrap(),b"owned source bytes");
    assert!(f.c.seen.contains(&101) && f.c.undo.is_empty() && f.c.recovery.is_empty() && !f.c.uncertain);
    assert!(!recovery_store::directory(&f.c.journal_path).exists());
    let before=fs::read(&f.c.journal_path).unwrap();
    assert!(!String::from_utf8(before.clone()).unwrap().contains("before_recycle"));
    assert!(matches!(f.c.run(&request,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel).items[0].state,ItemState::Failed(_)));
    assert_eq!(fs::read(&f.c.journal_path).unwrap(),before);
}

#[test]
fn small_real_recycle_resume_undo_preserves_identity_and_both_recovery_stores() {
    let mut f=Fixture::new();let path=f.root.join("small-owned.txt");let bytes=b"new owned lifecycle fixture";
    fs::write(&path,bytes).unwrap();fs::write(f.root.join("independent-backup.bin"),bytes).unwrap();
    let original=platform::locate(&path).unwrap();let mut request=f.request(201,FileCommand::Recycle);request.captured.sources.push(original.clone());
    let report=f.c.run(&request,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel);
    assert!(report.items.iter().all(|i|matches!(i.state,ItemState::Complete)) && report.items[0].undoable);
    assert!(!path.exists());let journal=f.c.journal_path.clone();let root=f.root.clone();
    // Release the real writer, then follow production typed loading/reconciliation and root authorization.
    let Fixture{c,root:_}=f;drop(c);
    assert_eq!(Coordinator::review_journal(&journal).unwrap().status,RecoveryStatus::Ready);
    let mut c=Coordinator::resume(vec![root.clone()],&journal).unwrap();
    assert!(c.seen.contains(&201) && c.recovery.len()==1 && c.undo.len()==1);
    let undo=FileRequest{schema:OPERATION_SCHEMA,command:FileCommand::Undo,captured:OperationIntent{
        id:202,origin:CommandOrigin::Keyboard,kind:OperationKind::Move,sources:vec![],target:platform::locate(&root).unwrap()}};
    let report=c.run(&undo,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel);
    assert!(report.items.iter().all(|i|matches!(i.state,ItemState::Complete)),"{report:?}");
    assert_eq!(platform::locate(&path).unwrap().id,original.id);assert_eq!(fs::read(path).unwrap(),fs::read(root.join("independent-backup.bin")).unwrap());
    assert!(c.seen.contains(&201) && c.seen.contains(&202) && c.recovery.len()==2 && c.redo.len()==1);
    drop(c);
    assert_eq!(Coordinator::review_journal(&journal).unwrap().status,RecoveryStatus::Ready);
}

