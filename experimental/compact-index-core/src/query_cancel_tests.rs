use super::*;
use sorted_query::{Plan,Column,Grouping};
use std::sync::{Arc,atomic::{AtomicBool,AtomicUsize,Ordering}};
fn query_plan()->Plan{Plan{cancellation:None,located_candidate:None,candidate:Arc::new(|_|Ok(true)),path:Arc::new(|_,_,_|true),hidden_ancestor:None,path_key:Arc::new(|p|pack(p)),natural:Arc::new(|a,b|a.cmp(b)),column:Column::Name,grouping:Grouping::Mixed,descending:false,offset:0,limit:16}}
fn many(s:&mut Store)->PublishedToken{
 let mut cap=begin(s,1);
 for b in 0..16u64 {let entries=(0..128u64).map(|i|{let n=b*128+i;let mut id=[0;16];id[..8].copy_from_slice(&(n+2).to_le_bytes());SnapshotEntry{components:vec![format!("row-{n}.txt").encode_utf16().collect()],display_name:format!("row-{n}.txt"),file_id:id,metadata:meta(false),verification:Verification::DirectorySnapshot}}).collect::<Vec<_>>();cap=s.append_generation(&cap,&entries).unwrap();}
 s.finish_generation(&cap,durable::Terminal::Complete,0).unwrap().published.unwrap()
}
#[test]
fn q2_precancel_does_not_visit_candidates_or_change_publication(){
 let mut s=fixture();let t=publish(&mut s,1,"one");let before=s.durable_state(1).unwrap();let calls=Arc::new(AtomicUsize::new(0));let count=calls.clone();
 let mut p=query_plan();p.cancellation=Some(Arc::new(||true));p.candidate=Arc::new(move|_|{count.fetch_add(1,Ordering::Relaxed);Ok(true)});
 let e=s.published_sorted(&t,p).unwrap_err();assert!(e.is_cancelled());assert!(!e.must_close());assert_eq!(calls.load(Ordering::Relaxed),0);assert_eq!(s.durable_state(1).unwrap(),before);
 assert_eq!(s.published_sorted(&t,query_plan()).unwrap().total,1);
}
#[test]
fn q2_progress_interrupt_rolls_back_and_old_cancel_cannot_poison_next_query(){
 let mut s=fixture();let t=many(&mut s);let before=s.durable_state(1).unwrap();let cancel=Arc::new(AtomicBool::new(false));let calls=Arc::new(AtomicUsize::new(0));
 let mut p=query_plan();let flag=cancel.clone();p.cancellation=Some(Arc::new(move||flag.load(Ordering::Acquire)));let flag=cancel.clone();let count=calls.clone();
 p.candidate=Arc::new(move|_|{if count.fetch_add(1,Ordering::Relaxed)==7{flag.store(true,Ordering::Release)}Ok(true)});
 let e=s.published_sorted(&t,p).unwrap_err();assert!(e.is_cancelled(),"{e:?}");assert!(!e.must_close(),"{e:?}");assert!(!s.must_close());assert!(calls.load(Ordering::Relaxed)<2048,"must interrupt inside SQL, not just post-check");
 #[cfg(feature="guarded")] {let Error::Transaction(f)=&e else{panic!("missing rollback receipt: {e:?}")};assert_eq!(f.end,TransactionEnd::RolledBack);assert!(matches!(&*f.primary,Error::Cancelled(Some(rusqlite::Error::SqliteFailure(code,_))) if code.code==rusqlite::ErrorCode::OperationInterrupted));assert_eq!(f.native.as_ref().and_then(|n|n.extended_code),Some(rusqlite::ffi::SQLITE_INTERRUPT));}
 assert!(cancel.load(Ordering::Acquire));assert_eq!(s.durable_state(1).unwrap(),before);assert_eq!(s.published_sorted(&t,query_plan()).unwrap().total,2048,"disarmed callback must not interrupt later queries");
}
#[test]
fn q2_late_body_cancellation_does_not_return_partial_page(){
 let mut s=fixture();let t=publish(&mut s,1,"one");let cancel=Arc::new(AtomicBool::new(false));let flag=cancel.clone();let mut p=query_plan();p.cancellation=Some(Arc::new(move||flag.load(Ordering::Acquire)));let flag=cancel.clone();p.path=Arc::new(move|_,_,_|{flag.store(true,Ordering::Release);true});
 let e=s.published_sorted(&t,p).unwrap_err();assert!(e.is_cancelled());assert!(!e.must_close());assert_eq!(s.published_sorted(&t,query_plan()).unwrap().total,1);
}
#[test]
fn q2_cancel_flag_does_not_relabel_an_unrelated_udf_error(){
 let mut s=fixture();let t=publish(&mut s,1,"one");let flag=Arc::new(AtomicBool::new(false));let check=flag.clone();let mut p=query_plan();p.cancellation=Some(Arc::new(move||check.load(Ordering::Acquire)));p.candidate=Arc::new(move|_|{flag.store(true,Ordering::Release);Err("deliberate unrelated predicate failure".into())});
 let e=s.published_sorted(&t,p).unwrap_err();assert!(!e.is_cancelled(),"must retain unrelated failure: {e:?}");assert!(e.to_string().contains("deliberate unrelated predicate failure"));
}
#[cfg(feature="guarded")]
#[test]
fn q2_unknown_rollback_outcome_still_requires_close_even_with_cancel_primary(){
 let e=Error::Transaction(Box::new(TransactionFailure{phase:TransactionPhase::Body,end:TransactionEnd::Unknown,primary:Box::new(Error::Cancelled(None)),rollback:Some(rusqlite::Error::InvalidQuery),native:None}));assert!(e.must_close());assert!(!e.is_cancelled(),"unknown outcome must not become ordinary cancellation");
}

#[cfg(feature="guarded")]
#[test]
fn q2_success_commit_does_not_poll_cancel_after_body_disarms(){
 let mut s=fixture();let t=publish(&mut s,1,"one");let control_calls=Arc::new(AtomicUsize::new(0));let seen=control_calls.clone();let mut p=query_plan();
 p.cancellation=Some(Arc::new(move||{let control=matches!(fm_guarded_sql::current_io_phase(),fm_guarded_sql::IoPhase::Commit|fm_guarded_sql::IoPhase::Rollback);if control{seen.fetch_add(1,Ordering::Relaxed);}control}));
 assert_eq!(s.published_sorted(&t,p).unwrap().total,1);assert_eq!(control_calls.load(Ordering::Relaxed),0,"no cancellation polls in transaction cleanup");assert!(!s.must_close());
}

#[test]
fn q3_located_callback_keeps_raw_leaf_separate_and_stale_token_precedes_udfs(){
 let mut s=fixture();let t=publish(&mut s,1,"leaf");let calls=Arc::new(AtomicUsize::new(0));
 let plan=||{let count=calls.clone();let mut p=query_plan();p.located_candidate=Some(Arc::new(move|c,path|{
  count.fetch_add(1,Ordering::Relaxed);assert_eq!(c.raw_name,"leaf".encode_utf16().collect::<Vec<_>>());assert!(path.len()>c.raw_name.len());assert!(path.ends_with(&c.raw_name));Ok(true)
 }));p};
 let mut stale=t.clone();stale.publication_revision+=1;assert!(s.published_sorted(&stale,plan()).is_err());assert_eq!(calls.load(Ordering::Relaxed),0);
 assert_eq!(s.published_sorted(&t,plan()).unwrap().total,1);assert!(calls.load(Ordering::Relaxed)>0);
}
#[test]
fn q3_located_udf_original_error_wins_over_simultaneous_cancel(){
 let mut s=fixture();let t=publish(&mut s,1,"leaf");let before=s.durable_state(1).unwrap();let flag=Arc::new(AtomicBool::new(false));let check=flag.clone();let mut p=query_plan();
 p.cancellation=Some(Arc::new(move||check.load(Ordering::Acquire)));
 p.located_candidate=Some(Arc::new(move|_,_|{flag.store(true,Ordering::Release);Err("Q3 original located predicate failure".into())}));
 let e=s.published_sorted(&t,p).unwrap_err();assert!(!e.is_cancelled(),"{e:?}");assert!(e.to_string().contains("Q3 original located predicate failure"));
 #[cfg(feature="guarded")] {
  assert!(!e.must_close(),"{e:?}");let Error::Transaction(f)=&e else{panic!("missing explicit rollback receipt: {e:?}")};
  assert_eq!(f.phase,TransactionPhase::Body);assert_eq!(f.end,TransactionEnd::RolledBack);assert!(f.rollback.is_none());assert!(matches!(&*f.primary,Error::Sql(_)));
  assert_eq!(s.durable_state(1).unwrap(),before);assert_eq!(s.published_sorted(&t,query_plan()).unwrap().total,1);
 }
 #[cfg(not(feature="guarded"))] {
  // raw run explicitly rolls back but returns the unwrapped primary SQL error.
  // It supplies no typed outcome receipt; the conservative close contract wins.
  assert!(matches!(&e,Error::Sql(_)));assert!(e.must_close());drop(s);let _=before;
 }
}
#[test]
fn q3_located_mid_sql_interrupt_is_typed_and_does_not_return_a_partial_page(){
 let mut s=fixture();let t=many(&mut s);let before=s.durable_state(1).unwrap();let flag=Arc::new(AtomicBool::new(false));let calls=Arc::new(AtomicUsize::new(0));let mut p=query_plan();
 let check=flag.clone();p.cancellation=Some(Arc::new(move||check.load(Ordering::Acquire)));let count=calls.clone();
 p.located_candidate=Some(Arc::new(move|_,_|{if count.fetch_add(1,Ordering::Relaxed)==7{flag.store(true,Ordering::Release)}Ok(true)}));
 let e=s.published_sorted(&t,p).unwrap_err();assert!(e.is_cancelled(),"{e:?}");assert!(!e.must_close());assert!(calls.load(Ordering::Relaxed)<2048);
 #[cfg(feature="guarded")]{let Error::Transaction(f)=&e else{panic!("missing rollback receipt: {e:?}")};assert_eq!(f.end,TransactionEnd::RolledBack);assert!(matches!(&*f.primary,Error::Cancelled(Some(rusqlite::Error::SqliteFailure(code,_))) if code.code==rusqlite::ErrorCode::OperationInterrupted));}
 assert_eq!(s.durable_state(1).unwrap(),before);assert_eq!(s.published_sorted(&t,query_plan()).unwrap().total,2048);
}
