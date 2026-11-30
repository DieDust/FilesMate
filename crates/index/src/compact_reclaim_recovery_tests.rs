//! GC uses the actual owned Windows store/VFS. Process exit skips Rust Drop,
//! but is controlled process termination, never a physical power-loss claim.
use super::*;
use filesmate_compact_index_slice::{durable::reclaim::Candidate,durable_journal::{JournalSeed,NativeVolumeBinding,JournalAdvance}};
const GC_CHILD:&str="compact_durable_recovery_tests::reclaim::reclaim_recovery_child";
fn setup(root:&Path)->(OwnedStore,PublishedToken,PublishedToken,Candidate){
 let mut store=create(root);
 // Synthetic source binding, written through the real journal-generation API.
 // No volume is opened and this is not native USN evidence.
 let seed=JournalSeed{volume:NativeVolumeBinding{guid:"\\\\?\\Volume{10203040-5060-7080-90a0-b0c0d0e0f001}\\".into(),serial:0x1020304050607080,filesystem:"NTFS".into()},journal_id:71,next_usn:100,source_policy:b"GC storage fixture; no native source reads".to_vec()};
 let mut cap=store.begin_journal_generation(LOGICAL,OLD_EPOCH,metadata(true,0),Verification::HandleVerified,Start::ExplicitRebuild,seed).unwrap();
 assert_eq!(store.test_reclaim_journal_rows(cap.token().root).unwrap(),1);
 let rows:Vec<_>=(0..300).map(|i|input(&format!("retired-{i:04}"),i+100)).collect();
 for batch in rows.chunks(100){cap=store.append_generation(&cap,batch).unwrap();}
 let old=store.finish_journal_generation(&cap,&JournalAdvance{journal_id:71,from_usn:100,next_usn:100},&[],Terminal::Complete,0).unwrap().0.published.unwrap();
 let cap=store.begin_generation(LOGICAL,NEW_EPOCH,metadata(true,0),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();
 let cap=store.append_generation(&cap,&entries(&NEW_NAMES,1000)).unwrap();
 let current=store.finish_generation(&cap,Terminal::Complete,0).unwrap().published.unwrap();
 let candidate=store.reclaim_candidate(LOGICAL).unwrap().unwrap();assert_eq!(candidate.generation(),old.generation);
 assert_eq!(store.counts(old.generation).unwrap(),(301,301));assert_eq!(store.test_reclaim_journal_rows(old.generation).unwrap(),1);
 (store,old,current,candidate)
}
fn current_rows(store:&mut OwnedStore,current:&PublishedToken)->Vec<Entry>{
 let mut after=0;let mut result=Vec::new();loop{let p=store.published_page(current,after,2).unwrap();assert_eq!(p.token,current.token);result.extend(p.entries);if p.done{return result;}assert!(p.after_id>after);after=p.after_id;}
}
fn drain(store:&mut OwnedStore,c:&Candidate){
 for _ in 0..32{let p=store.reclaim_step(c,128).unwrap();assert!(p.removed<=128);if p.done{return;}assert!(p.removed>0);}panic!("GC made no bounded progress");
}
#[test]
fn guarded_reclaim_clean_close_and_recovery_continue_after_committed_128(){
 let root=fixture("reclaim-clean");let(mut store,old,current,c)=setup(&root);let before=current_rows(&mut store,&current);let state=store.durable_state(LOGICAL).unwrap();
 let p=store.reclaim_step(&c,128).unwrap();assert_eq!(p.removed,128);assert_eq!(store.counts(old.generation).unwrap(),(301,173));
 let receipt=store.close_with_receipt().unwrap();let mut store=OwnedStore::recover(receipt,limits()).unwrap();
 assert_eq!(store.durable_state(LOGICAL).unwrap(),state);assert_eq!(current_rows(&mut store,&current),before);assert!(store.published_page(&old,0,2).is_err());
 let next=store.reclaim_candidate(LOGICAL).unwrap().unwrap();assert_eq!(next.generation(),c.generation());assert_eq!(store.test_reclaim_journal_rows(old.generation).unwrap(),1);drain(&mut store,&next);assert_eq!(store.test_reclaim_journal_rows(old.generation).unwrap(),0);
 assert!(store.reclaim_step(&c,128).is_err());assert!(store.reclaim_candidate(LOGICAL).unwrap().is_none());
 assert_eq!(current_rows(&mut store,&current),before);assert_eq!(store.durable_state(LOGICAL).unwrap(),state);store.check().unwrap();
 assert_eq!(fs::read(root.join("unrelated-sentinel")).unwrap(),b"retained, never adopted");
}
#[test]
fn guarded_reclaim_body_refusal_rolls_back_first_delete_without_stopping_owner(){
 let root=fixture("reclaim-body");let(mut store,old,current,c)=setup(&root);let before=current_rows(&mut store,&current);let state=store.durable_state(LOGICAL).unwrap();
 let fault=store.test_reclaim_delete_after(1).unwrap();let error=store.reclaim_step(&c,128).unwrap_err();drop(fault);
 match error {Failure::Core(core::Error::Transaction(f))=>{assert_eq!(f.phase,TransactionPhase::Body);assert_eq!(f.end,TransactionEnd::RolledBack);assert_eq!(f.native.unwrap().phase,crate::guarded_sql::Phase::Admission);},other=>panic!("expected executed body rollback: {other:?}")}
 assert!(!store.stopped());assert_eq!(store.counts(old.generation).unwrap(),(301,301));assert_eq!(store.durable_state(LOGICAL).unwrap(),state);assert_eq!(current_rows(&mut store,&current),before);
 drain(&mut store,&c);store.check().unwrap();
}
#[test]
fn guarded_reclaim_header_failure_restores_actual_journal_binding(){
 let root=fixture("reclaim-journal-rollback");let(mut store,old,current,c)=setup(&root);let state=store.durable_state(LOGICAL).unwrap();let rows=current_rows(&mut store,&current);
 for _ in 0..16{if store.counts(old.generation).unwrap()==(0,0){break;}assert!(!store.reclaim_step(&c,128).unwrap().done);}
 assert_eq!(store.counts(old.generation).unwrap(),(0,0));assert_eq!(store.test_reclaim_journal_rows(old.generation).unwrap(),1);
 let fault=store.test_reclaim_header_after_journal().unwrap();let error=store.reclaim_step(&c,128).unwrap_err();drop(fault);
 match error{Failure::Core(core::Error::Transaction(f))=>{assert_eq!(f.phase,TransactionPhase::Body);assert_eq!(f.end,TransactionEnd::RolledBack);},other=>panic!("header rollback expected: {other:?}")}
 assert!(!store.stopped());assert_eq!(store.test_reclaim_journal_rows(old.generation).unwrap(),1);store.check().unwrap();
 assert_eq!(store.durable_state(LOGICAL).unwrap(),state);assert_eq!(current_rows(&mut store,&current),rows);
 assert!(store.reclaim_step(&c,128).unwrap().done);assert_eq!(store.test_reclaim_journal_rows(old.generation).unwrap(),0);store.check().unwrap();
}
#[test]
fn guarded_reclaim_zero_available_sample_refuses_before_begin_and_retains_current(){
 let root=fixture("reclaim-space");let(mut store,old,current,c)=setup(&root);let before=current_rows(&mut store,&current);let state=store.durable_state(LOGICAL).unwrap();
 let cap=store.test_available_cap(0).unwrap();let error=store.reclaim_step(&c,128).unwrap_err();drop(cap);
 match error {Failure::Core(core::Error::Transaction(f))=>{assert_eq!(f.phase,TransactionPhase::Begin);assert_eq!(f.end,TransactionEnd::NotStarted);assert_eq!(f.native.unwrap().phase,crate::guarded_sql::Phase::Admission);},other=>panic!("expected capacity preflight refusal: {other:?}")}
 assert!(!store.stopped());assert_eq!(store.counts(old.generation).unwrap(),(301,301));assert_eq!(store.durable_state(LOGICAL).unwrap(),state);assert_eq!(current_rows(&mut store,&current),before);store.check().unwrap();
 println!("RECLAIM_LOW_SPACE real_path_binding=true real_VFS=true available_sample_capped_to_zero=true actual_disk_exhaustion=false reserve_unchanged=true");
}
fn run(root:&Path,mode:&str,scenario:u8)->Output{
 let output=Command::new(std::env::current_exe().unwrap()).creation_flags(0x08000000)
  .args(["--exact",GC_CHILD,"--ignored","--nocapture","--test-threads=1"])
  .env("FM_R7_CHILD_ROOT",root).env("FM_R10_CHILD_MODE",mode).env("FM_R10_SCENARIO",scenario.to_string()).output().unwrap();
 eprintln!("RECLAIM_CHILD mode={mode} scenario={scenario} status={}\n{}\n{}",output.status,String::from_utf8_lossy(&output.stdout),String::from_utf8_lossy(&output.stderr));output
}
fn exit_proof(root:&Path,scenario:u8,capture:&ReceiptCapture,expected:&Value,fault:Option<Value>)->!{
 let receipt=capture.capture().unwrap();write_synced(&root.join("gc-writer.json"),&json!({"writer_pid":std::process::id(),"scenario":scenario,"receipt":receipt,"expected":expected,"fault":fault,"skip_rust_drop":true}));
 write_synced(&root.join("gc-exit.json"),&json!({"writer_pid":std::process::id(),"code":100+scenario,"proof_flushed":true}));
 println!("RECLAIM_CONTROLLED_PROCESS_EXIT scenario={scenario} skip_rust_drop=true not_power_loss=true");std::io::stdout().flush().unwrap();std::process::exit(i32::from(100+scenario))
}
fn write_child(root:&Path,scenario:u8){
 let(mut store,old,current,c)=setup(root);let expected=json!({"old":published_json(&old),"current":published_json(&current),"state":state_json(&store.durable_state(LOGICAL).unwrap()),"rows":current_rows(&mut store,&current).iter().map(entry_json).collect::<Vec<_>>()});
 let capture=store.receipt_capture().unwrap();
 if scenario<=3 || scenario==6 {
  let path=root.to_path_buf();let expected_point=match scenario{1=>core::fault_injection::Point::ReclaimBeforeCommit,2=>core::fault_injection::Point::ReclaimAfterCommit,3=>core::fault_injection::Point::ReclaimAfterJournalDelete,6=>core::fault_injection::Point::ReclaimAfterCommit,_=>unreachable!()};
  let commits=std::cell::Cell::new(0);
  let _hook=core::fault_injection::install(move|point|{if point==expected_point{
   if scenario==6{commits.set(commits.get()+1);if commits.get()!=8{return;}} // 3 location + anchor + 3 object + final header transactions.
   exit_proof(&path,scenario,&capture,&expected,None);
  }}).unwrap();
  drain(&mut store,&c);panic!("GC process exit seam did not fire");
 }
 assert!(scenario==4||scenario==5);
 let point=if scenario==4{faults::Point::SyncBefore}else{faults::Point::SyncAfter};let target=store.path().join(format!("{MAIN}-wal"));
 let guard=faults::arm(faults::FaultSpec{owned_root:store.path().to_path_buf(),target:target.clone(),point,phase:IoPhase::Commit,nth:1}).unwrap();
 let error=store.reclaim_step(&c,128).unwrap_err();
 match error {Failure::Core(core::Error::Transaction(f))=>{assert_eq!(f.phase,TransactionPhase::Commit);assert_eq!(f.end,TransactionEnd::Unknown);let native=f.native.unwrap();assert_eq!(native.phase,crate::guarded_sql::Phase::Commit);assert_eq!(native.end,crate::guarded_sql::End::Unknown);assert_eq!(native.extended_code,Some(rusqlite::ffi::SQLITE_IOERR_FSYNC));},other=>panic!("not actual commit failure: {other:?}")}
 let evidence=guard.receipt();assert_eq!(evidence.injected_errors,1);assert_eq!(evidence.selected_calls,1);assert_eq!(evidence.point,point);assert_eq!(evidence.phase,"Commit");assert_eq!(evidence.target,target.canonicalize().unwrap());assert_eq!(evidence.actual_path.as_ref(),Some(&evidence.target));assert_eq!(evidence.delegate_called,scenario==5);assert_eq!(evidence.returned_code,Some(rusqlite::ffi::SQLITE_IOERR_FSYNC));
 assert!(store.stopped());assert!(store.reclaim_step(&c,128).is_err());assert!(store.durable_state(LOGICAL).is_err());assert!(store.published_page(&current,0,2).is_err());assert!(store.checkpoint().is_err());assert!(store.reopen().is_err());
 assert_eq!(serde_json::to_value(guard.receipt()).unwrap(),serde_json::to_value(&evidence).unwrap(),"Unknown must not reach further matching I/O");
 exit_proof(root,scenario,&capture,&expected,Some(serde_json::to_value(evidence).unwrap()))
}
fn recover_child(root:&Path,scenario:u8){
 let proof=read_json(&root.join("gc-supervisor.json"));let receipt:RecoveryReceipt=serde_json::from_value(proof["receipt"].clone()).unwrap();
 let mut store=OwnedStore::recover(receipt,limits()).unwrap();let expected=&proof["expected"];let current=old_token(&expected["current"]).unwrap();let old=old_token(&expected["old"]).unwrap();
 assert_ne!(proof["writer_pid"],json!(std::process::id()));assert_eq!(state_json(&store.durable_state(LOGICAL).unwrap()),expected["state"]);assert_eq!(json!(current_rows(&mut store,&current).iter().map(entry_json).collect::<Vec<_>>()),expected["rows"]);assert!(store.published_page(&old,0,2).is_err());
 let before=store.counts(old.generation).unwrap();
 match scenario {1=>assert_eq!(before,(301,301)),2=>assert_eq!(before,(301,173)),3|6=>assert_eq!(before,(0,0)),4|5=>assert!(before==(301,301)||before==(301,173),"commit-unknown cannot expose partial GC batch: {before:?}"),_=>panic!("unknown scenario")}
 store.check().unwrap();
 assert_eq!(store.test_reclaim_journal_rows(old.generation).unwrap(),if scenario==6{0}else{1});
 if scenario==6{assert!(store.reclaim_candidate(LOGICAL).unwrap().is_none());}
 else{let candidate=store.reclaim_candidate(LOGICAL).unwrap().unwrap();assert_eq!(candidate.generation(),old.generation);drain(&mut store,&candidate);assert!(store.reclaim_candidate(LOGICAL).unwrap().is_none());assert!(store.reclaim_step(&candidate,128).is_err());}
 assert_eq!(store.test_reclaim_journal_rows(old.generation).unwrap(),0);store.check().unwrap();
 assert_eq!(state_json(&store.durable_state(LOGICAL).unwrap()),expected["state"]);assert_eq!(json!(current_rows(&mut store,&current).iter().map(entry_json).collect::<Vec<_>>()),expected["rows"]);
 write_synced(&root.join("gc-recovered.json"),&json!({"recover_pid":std::process::id(),"writer_pid":proof["writer_pid"],"scenario":scenario,"retired_counts_before":before,"integrity_check":true,"current_unchanged":true,"old_token_rejected":true,"reclaim_finished":true}));
}
#[test]
#[ignore="exact child entry point, only through the owned GC supervisor"]
fn reclaim_recovery_child(){let root=child_root();let scenario=std::env::var("FM_R10_SCENARIO").unwrap().parse().unwrap();match std::env::var("FM_R10_CHILD_MODE").unwrap().as_str(){"write"=>write_child(&root,scenario),"recover"=>recover_child(&root,scenario),other=>panic!("invalid child mode {other}")}}
fn case(scenario:u8){
 let root=fixture(&format!("reclaim-process-{scenario}"));let writer=run(&root,"write",scenario);assert_eq!(writer.status.code(),Some(i32::from(100+scenario)),"must reach designated hook, never treat a panic/admission denial as crash evidence");
 let proof=read_json(&root.join("gc-writer.json"));let marker=read_json(&root.join("gc-exit.json"));assert_eq!(proof["scenario"],json!(scenario));assert_eq!(proof["skip_rust_drop"],json!(true));assert_eq!(proof["writer_pid"],marker["writer_pid"]);assert_eq!(marker["proof_flushed"],json!(true));assert_eq!(marker["code"],json!(100+scenario));assert_ne!(proof["writer_pid"],json!(std::process::id()));
 let receipt:RecoveryReceipt=serde_json::from_value(proof["receipt"].clone()).unwrap();let serialized=serde_json::to_value(receipt).unwrap();assert_eq!(serialized["format_version"],json!(5));let cache=PathBuf::from(serialized["cache"]["path"].as_str().unwrap());assert_eq!(cache.canonicalize().unwrap(),root.join("owned").canonicalize().unwrap());assert!(!serialized["wal"].is_null());assert!(!serialized["shm"].is_null());
 write_synced(&root.join("gc-supervisor.json"),&proof);let recovered=run(&root,"recover",scenario);assert!(recovered.status.success());let result=read_json(&root.join("gc-recovered.json"));assert_eq!(result["current_unchanged"],json!(true));assert_eq!(result["integrity_check"],json!(true));assert_eq!(result["reclaim_finished"],json!(true));assert_ne!(result["recover_pid"],proof["writer_pid"]);assert_ne!(result["recover_pid"],json!(std::process::id()));assert_eq!(fs::read(root.join("unrelated-sentinel")).unwrap(),b"retained, never adopted");
}
#[test]
fn guarded_reclaim_process_termination_before_after_commit_and_headers(){for scenario in [1,2,3,6]{case(scenario);}}
#[test]
fn guarded_reclaim_native_commit_unknown_recovers_only_in_new_process(){for scenario in 4..=5{case(scenario);}}
