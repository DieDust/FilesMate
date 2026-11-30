//! Real guarded owner close/recover, not a fabricated serialized write capability.
use super::*;
#[test]
fn observed_clean_reopen_reissues_read_token_but_rejects_old_session_and_writer(){
 let root=fixture("observed-reopen");let mut s=create(&root);
 let cap=s.begin_generation(LOGICAL,1,metadata(true,0),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();
 let cap=s.append_generation(&cap,&entries(&OLD_NAMES,10)).unwrap();
 let state=s.finish_observed_partial(&cap,"normal exhaustion with unreadable child".into(),1).unwrap();assert_eq!(state.state,State::Partial);assert!(state.published.is_none());
 let old=s.observed_token(LOGICAL).unwrap().unwrap();let before=s.observed_page(&old,0,10).unwrap().entries;
 assert!(s.reclaim_candidate(LOGICAL).unwrap().is_none());
 // Same-owner clean reconnect uses OwnedStore's pre-SQLite header admission too.
 s.reopen().unwrap();assert!(s.observed_page(&old,0,10).is_err());
 let old=s.observed_token(LOGICAL).unwrap().unwrap();assert_eq!(s.observed_page(&old,0,10).unwrap().entries,before);
 let receipt=s.close_with_receipt().unwrap();assert_eq!(serde_json::to_value(&receipt).unwrap()["format_version"],json!(5));
 let mut reopened=OwnedStore::recover(receipt,limits()).unwrap();assert!(reopened.observed_page(&old,0,10).is_err());assert!(reopened.append_generation(&cap,&[]).is_err());
 let fresh=reopened.observed_token(LOGICAL).unwrap().unwrap();assert_eq!(fresh.token(),old.token());assert_eq!(reopened.observed_page(&fresh,0,10).unwrap().entries,before);
 let cap=reopened.begin_generation(LOGICAL,2,metadata(true,0),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();let cap=reopened.append_generation(&cap,&entries(&NEW_NAMES,20)).unwrap();let complete=reopened.finish_generation(&cap,Terminal::Complete,0).unwrap().published.unwrap();
 assert!(reopened.observed_token(LOGICAL).unwrap().is_none());assert!(reopened.observed_page(&fresh,0,10).is_err());assert_eq!(reopened.published_page(&complete,0,10).unwrap().entries.len(),4);reopened.check().unwrap();
}
#[test]
fn observed_prebegin_low_space_preserves_building_and_cancelled_terminal_cannot_seal(){
 let root=fixture("observed-space");let mut s=create(&root);let cap=s.begin_generation(LOGICAL,1,metadata(true,0),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();let cap=s.append_generation(&cap,&entries(&OLD_NAMES,10)).unwrap();
 let ceiling=s.test_available_cap(0).unwrap();let e=s.finish_observed_partial(&cap,"unreadable child".into(),1).unwrap_err();drop(ceiling);
 assert!(matches!(e,Failure::Core(core::Error::Transaction(ref f)) if f.phase==TransactionPhase::Begin&&f.end==TransactionEnd::NotStarted));assert!(!s.stopped());assert!(s.observed_token(LOGICAL).unwrap().is_none());assert_eq!(s.durable_state(LOGICAL).unwrap().state,State::Building);
 s.finish_generation(&cap,Terminal::Cancelled,0).unwrap();assert!(s.finish_observed_partial(&cap,"late end".into(),1).is_err());assert!(s.observed_token(LOGICAL).unwrap().is_none());s.check().unwrap();
}

const OBSERVED_CHILD: &str = "compact_durable_recovery_tests::observed::observed_clean_recovery_child";
#[test]
#[ignore = "only the observed recovery supervisor supplies an owned root and mode"]
fn observed_clean_recovery_child() {
 let root=child_root();
 match std::env::var("FM_R15_OBSERVED_MODE").unwrap().as_str() {
  "write" => {
   let mut s=create(&root);
   let cap=s.begin_generation(LOGICAL,1,metadata(true,0),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();
   let cap=s.append_generation(&cap,&entries(&OLD_NAMES,10)).unwrap();
   s.finish_observed_partial(&cap,"normal exhaustion: unreadable child".into(),2).unwrap();
   let t=s.observed_token(LOGICAL).unwrap().unwrap();let rows=s.observed_page(&t,0,10).unwrap().entries;
   let receipt=s.close_with_receipt().unwrap();
   write_synced(&root.join("observed-writer.json"),&json!({"pid":std::process::id(),"receipt":receipt,"token":token_json(t.token()),"revision":t.observation_revision(),"issues":t.issues(),"rows_debug":format!("{rows:?}")}));
  },
  "read" => {
   let proof=read_json(&root.join("observed-writer.json"));assert_ne!(proof["pid"],json!(std::process::id()));
   let receipt:RecoveryReceipt=serde_json::from_value(proof["receipt"].clone()).unwrap();
   let mut s=OwnedStore::recover(receipt,limits()).unwrap();
   let state=s.durable_state(LOGICAL).unwrap();assert_eq!(state.state,State::Partial);assert!(state.published.is_none());
   // Reissue only a read capability from persisted state, never deserialize a session capability.
   let t=s.observed_token(LOGICAL).unwrap().unwrap();assert_eq!(token_json(t.token()),proof["token"]);
   assert_eq!(json!(t.observation_revision()),proof["revision"]);assert_eq!(json!(t.issues()),proof["issues"]);
   let rows=s.observed_page(&t,0,10).unwrap().entries;assert_eq!(json!(format!("{rows:?}")),proof["rows_debug"]);
   assert_eq!(rows.iter().map(|e|e.display_name.as_str()).collect::<Vec<_>>(),OLD_NAMES);
   s.check().unwrap();s.close_with_receipt().unwrap();
   write_synced(&root.join("observed-reader.json"),&json!({"pid":std::process::id(),"writer_pid":proof["pid"],"read_from_persisted_partial":true,"rows":rows.len()}));
  },
  _=>panic!("unsupported observed recovery child mode"),
 }
}
#[test]
fn observed_clean_receipt_recovers_in_distinct_process() {
 let root=fixture("observed-process");
 for mode in ["write","read"] {
  let output=Command::new(std::env::current_exe().unwrap()).creation_flags(0x08000000)
   .args(["--exact",OBSERVED_CHILD,"--ignored","--nocapture","--test-threads=1"])
   .env("FM_R7_CHILD_ROOT",&root).env("FM_R15_OBSERVED_MODE",mode).output().unwrap();
  eprintln!("R15_OBSERVED_CHILD {mode} {}\n{}\n{}",output.status,String::from_utf8_lossy(&output.stdout),String::from_utf8_lossy(&output.stderr));
  assert!(output.status.success(),"clean child failed; not a crash/power-loss test");
 }
 let writer=read_json(&root.join("observed-writer.json"));let reader=read_json(&root.join("observed-reader.json"));
 assert_ne!(writer["pid"],reader["pid"]);assert_ne!(reader["pid"],json!(std::process::id()));
 assert_eq!(reader["read_from_persisted_partial"],true);assert_eq!(reader["rows"],3);
 assert_eq!(fs::read(root.join("unrelated-sentinel")).unwrap(),b"retained, never adopted");
}
