use super::*;
use durable::{Start,State,Terminal};
fn ns()->Namespace{Namespace{anchor:r"C:\durable-fixture".encode_utf16().collect(),volume:u64::MAX-1,file_id:[1;16]}}
fn meta(dir:bool)->Metadata{Metadata{is_dir:dir,is_link:false,size:if dir{0}else{u64::MAX},modified:17,created:None,accessed:Some(0),attributes:Some(if dir{16}else{32})}}
fn entry(name:&str,id:u8)->SnapshotEntry{SnapshotEntry{components:vec![name.encode_utf16().collect()],display_name:name.into(),file_id:[id;16],metadata:meta(false),verification:Verification::DirectorySnapshot}}
fn fixture()->Store{let mut s=Store::memory().unwrap();s.register_namespace(1,ns()).unwrap();s}
fn begin(s:&mut Store,epoch:i64)->GenerationToken{s.begin_generation(1,epoch,meta(true),Verification::HandleVerified,Start::ExplicitRebuild).unwrap()}
fn publish(s:&mut Store,epoch:i64,name:&str)->PublishedToken{
 let cap=begin(s,epoch);let cap=s.append_generation(&cap,&[entry(name,2)]).unwrap();
 s.finish_generation(&cap,Terminal::Complete,0).unwrap().published.unwrap()
}
fn names(s:&mut Store,p:&PublishedToken)->Vec<String>{
 let mut after=0;let mut names=Vec::new();
 loop{let page=s.published_page(p,Scope::All,after,2,3,true,|_,_|true).unwrap();names.extend(page.entries.into_iter().map(|e|e.display_name));
  if page.done{break;}assert!(page.after_id>after);after=page.after_id;}
 names
}
#[test]
fn published_pointer_changes_atomically_and_staging_preserves_old_reader_token(){
 let mut s=fixture();let old=publish(&mut s,1,"old");
 let cap=begin(&mut s,2);assert_eq!(s.durable_state(1).unwrap().published,Some(old.clone()));
 let cap=s.append_generation(&cap,&[entry("new-a",3),entry("new-b",4)]).unwrap();
 assert_eq!(names(&mut s,&old),["old"]);
 let state=s.finish_generation(&cap,Terminal::Complete,0).unwrap();assert_eq!(state.state,State::Complete);
 let new=state.published.unwrap();assert_eq!(new.publication_revision,old.publication_revision+1);assert_ne!(new.generation,old.generation);
 assert!(s.published_page(&old,Scope::All,0,2,3,true,|_,_|true).is_err());
 assert_eq!(names(&mut s,&new),["new-a","new-b"]);assert_eq!(s.counts(old.generation).unwrap(),(2,2));
 assert!(s.finish_generation(&cap,Terminal::Complete,0).is_err());
 let first=s.published_page(&new,Scope::All,0,1,1,true,|_,_|true).unwrap().entries.remove(0);
 assert_eq!(s.published_get(&new,first.location).unwrap(),first);
}
#[test]
fn generic_api_cannot_mutate_or_read_durable_roots_without_publication_capability(){
 let mut s=fixture();let cap=begin(&mut s,1);let raw=cap.token().clone();
 assert!(s.append_snapshot(&raw,&[entry("bypass",3)]).is_err());
 assert!(s.apply(&raw,raw.next_usn,&[]).is_err());
 assert!(s.remove_snapshot_paths(&raw,&[]).is_err());
 assert!(s.page(&raw,Scope::All,0,2,3,true,|_,_|true).is_err());
 assert!(s.get(&raw,i64::MAX-raw.root).is_err());
 assert_eq!(s.token(raw.root).unwrap(),raw);
 let cap=s.append_generation(&cap,&[entry("safe",3)]).unwrap();
 let pubtoken=s.finish_generation(&cap,Terminal::Complete,0).unwrap().published.unwrap();
 assert!(s.append_snapshot(&pubtoken.token,&[]).is_err());assert!(s.apply(&pubtoken.token,0,&[]).is_err());
 assert_eq!(names(&mut s,&pubtoken),["safe"]);
}
#[test]
fn failed_cancelled_partial_and_issue_terminal_keep_previous_publication(){
 let mut s=fixture();let old=publish(&mut s,1,"old");
 for (epoch,terminal,issues,expected) in [
  (2,Terminal::Cancelled,0,State::Cancelled),
  (3,Terminal::Partial("incomplete".into()),1,State::Partial),
  (4,Terminal::Complete,1,State::Partial),
  (5,Terminal::Failed("first failure".into()),1,State::Failed),
 ]{
  let cap=begin(&mut s,epoch);let cap=s.append_generation(&cap,&[entry("never-current",3)]).unwrap();
  let state=s.finish_generation(&cap,terminal,issues).unwrap();assert_eq!(state.state,expected);assert_eq!(state.published,Some(old.clone()));
  assert!(state.active.is_none());assert_eq!(names(&mut s,&old),["old"]);
 }
 assert!(s.begin_generation(1,6,meta(true),Verification::DirectorySnapshot,Start::Automatic).is_err());
 assert_eq!(s.durable_state(1).unwrap().failure.as_deref(),Some("first failure"));
 let cap=begin(&mut s,6);let state=s.finish_generation(&cap,Terminal::Empty,0).unwrap();
 assert_eq!(state.state,State::Empty);assert!(names(&mut s,&state.published.unwrap()).is_empty());
}
#[test]
fn append_rollback_is_not_implicitly_a_failed_terminal_and_false_empty_is_rejected(){
 let mut s=fixture();let old=publish(&mut s,1,"old");let cap=begin(&mut s,2);
 let mut missing=entry("child",4);missing.components.insert(0,"absent".encode_utf16().collect());
 assert!(s.append_generation(&cap,&[entry("rolled-back",3),missing]).is_err());
 let state=s.durable_state(1).unwrap();assert_eq!(state.state,State::Building);assert_eq!(state.active,Some(cap.token().clone()));
 assert_eq!(s.counts(cap.token().root).unwrap(),(1,1));
 let cap=s.append_generation(&cap,&[entry("actual",3)]).unwrap();
 assert!(s.finish_generation(&cap,Terminal::Empty,0).is_err());
 assert_eq!(s.durable_state(1).unwrap().published,Some(old.clone()));
 s.finish_generation(&cap,Terminal::Failed("caller latched after known rollback".into()),1).unwrap();
 assert!(s.begin_generation(1,3,meta(true),Verification::HandleVerified,Start::Automatic).is_err());
 assert_eq!(names(&mut s,&old),["old"]);assert!(!s.must_close());
}
#[test]
fn generation_capability_is_session_local_and_old_epochs_never_publish(){
 let mut a=fixture();let cap=begin(&mut a,1);let mut b=fixture();let _other=begin(&mut b,1);
 assert!(b.append_generation(&cap,&[entry("cross-session",2)]).is_err());
 assert!(b.finish_generation(&cap,Terminal::Complete,0).is_err());
 let newer=begin(&mut a,2);
 assert!(a.append_generation(&cap,&[]).is_err());assert!(a.finish_generation(&cap,Terminal::Empty,0).is_err());
 assert!(a.begin_generation(1,2,meta(true),Verification::HandleVerified,Start::ExplicitRebuild).is_err());
 assert!(a.begin_generation(1,3,meta(true),Verification::HandleVerified,Start::Automatic).is_err());
 assert_eq!(a.durable_state(1).unwrap().active,Some(newer.token().clone()));
}
#[test]
fn namespace_and_generation_budgets_reject_without_garbage_collecting_history(){
 let mut s=fixture();assert_eq!(s.register_namespace(1,ns()).unwrap().last_epoch,0);
 let mut wrong=ns();wrong.volume-=1;assert!(s.register_namespace(1,wrong).is_err());
 for epoch in 1..=durable::MAX_GENERATIONS_PER_LOGICAL {
  let cap=begin(&mut s,epoch);
  s.finish_generation(&cap,Terminal::Cancelled,0).unwrap();
 }
 let before=s.durable_state(1).unwrap();
 assert!(s.begin_generation(1,17,meta(true),Verification::HandleVerified,Start::ExplicitRebuild).is_err());
 assert_eq!(s.durable_state(1).unwrap(),before);
 for id in 2..=durable::MAX_LOGICAL_ROOTS{s.register_namespace(id,ns()).unwrap();}
 assert!(s.register_namespace(durable::MAX_LOGICAL_ROOTS+1,ns()).is_err());
 assert!(!s.must_close());s.check().unwrap();
}
#[test]
fn model_sequence_keeps_exactly_the_last_successful_complete_generation(){
 let mut s=fixture();let mut expected:Option<PublishedToken>=None;
 for epoch in 1..=16{
  let cap=begin(&mut s,epoch);
  let cap=s.append_generation(&cap,&[entry(&format!("epoch-{epoch}"),epoch as u8+1)]).unwrap();
  let terminal=match epoch%4{0=>Terminal::Complete,1=>Terminal::Failed("fixture failure".into()),2=>Terminal::Cancelled,_=>Terminal::Partial("partial".into())};
  let state=s.finish_generation(&cap,terminal,0).unwrap();
  if epoch%4==0{expected=state.published.clone();}
  assert_eq!(state.published,expected);
  if let Some(p)=expected.as_ref(){assert_eq!(names(&mut s,p),[format!("epoch-{}",p.token.epoch)]);}
 }
}
#[cfg(feature="fault-injection")]
#[test]
fn fault_hooks_are_exact_order_and_nested_install_is_refused(){
 use std::{cell::RefCell,rc::Rc};
 let mut s=fixture();let cap=begin(&mut s,1);let seen=Rc::new(RefCell::new(Vec::new()));let capture=seen.clone();
 let _hook=fault_injection::install(move|p|capture.borrow_mut().push(p)).unwrap();
 assert!(fault_injection::install(|_|{}).is_err());
 let cap=s.append_generation(&cap,&[entry("one",2)]).unwrap();
 s.finish_generation(&cap,Terminal::Complete,0).unwrap();
 assert_eq!(*seen.borrow(),[fault_injection::Point::AppendBeforeCommit,fault_injection::Point::PublishBeforeCommit,fault_injection::Point::PublishAfterCommit]);
}
#[cfg(not(feature="guarded"))]
#[test]
fn raw_reopen_restores_pointer_but_never_old_building_capability(){
 let path=std::env::temp_dir().join(format!("compact-r7-core-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
 std::fs::create_dir(&path).unwrap();let db=path.join("core.sqlite");
 let mut s=Store::create(&db).unwrap();s.register_namespace(1,ns()).unwrap();
 let old=publish(&mut s,1,"old");let stale=begin(&mut s,2);s.checkpoint().unwrap();s.close().unwrap();
 let mut s=Store::open(&db).unwrap();assert_eq!(s.durable_state(1).unwrap().published,Some(old.clone()));
 assert!(s.append_generation(&stale,&[]).is_err());assert!(s.finish_generation(&stale,Terminal::Empty,0).is_err());
 assert!(s.begin_generation(1,3,meta(true),Verification::HandleVerified,Start::Automatic).is_err());
 assert_eq!(names(&mut s,&old),["old"]);let _fresh=begin(&mut s,3);s.close().unwrap();
 eprintln!("RAW_DURABLE_FIXTURE_RETAINED {}",path.display());
}

#[test]
fn q1_rejects_entire_stale_capability_before_candidate_read(){
 use sorted_query::{Plan,Column,Grouping};use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};
 let mut s=fixture();let t=publish(&mut s,1,"old");let calls=Arc::new(AtomicUsize::new(0));
 let plan=||{let calls=calls.clone();Plan{cancellation:None,located_candidate:None,candidate:Arc::new(move|_|{calls.fetch_add(1,Ordering::Relaxed);Ok(true)}),path:Arc::new(|_,_,_|true),hidden_ancestor:None,path_key:Arc::new(|p|pack(p)),natural:Arc::new(|a,b|a.cmp(b)),column:Column::Name,grouping:Grouping::Mixed,descending:false,offset:0,limit:1}};
 for field in 0..10{let mut bad=t.clone();match field{0=>bad.logical_id+=1,1=>bad.generation+=1,2=>bad.publication_revision+=1,3=>bad.token.store_identity[0]^=1,4=>bad.token.root+=1,5=>bad.token.epoch+=1,6=>bad.token.journal+=1,7=>bad.token.next_usn+=1,8=>bad.token.revision+=1,_=>bad.token.root=0};assert!(s.published_sorted(&bad,plan()).is_err());assert_eq!(calls.load(Ordering::Relaxed),0);}
 let p=s.published_sorted(&t,plan()).unwrap();assert_eq!(p.total,1);assert_eq!(p.entries[0].display_name,"old");assert!(calls.load(Ordering::Relaxed)>0);
}

#[path="query_cancel_tests.rs"]
mod query_cancel_tests;
