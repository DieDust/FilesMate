use super::*;
use crate::sorted_query::{Plan,Column,Grouping};
fn meta(dir:bool)->Metadata{Metadata{is_dir:dir,is_link:false,size:u64::MAX,modified:17,created:None,accessed:Some(0),attributes:Some(if dir{16}else{32})}}
fn ns()->Namespace{Namespace{anchor:r"C:\observed-fixture".encode_utf16().collect(),volume:7,file_id:[1;16]}}
fn fixture()->Store{let mut s=Store::memory().unwrap();s.register_namespace(1,ns()).unwrap();s}
fn entry(name:&str,id:u8)->SnapshotEntry{SnapshotEntry{components:vec![name.encode_utf16().collect()],display_name:name.into(),file_id:[id;16],metadata:meta(false),verification:Verification::DirectorySnapshot}}
fn stage(s:&mut Store,epoch:i64,name:&str)->GenerationToken{let cap=s.begin_generation(1,epoch,meta(true),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();s.append_generation(&cap,&[entry(name,2)]).unwrap()}
fn observe(s:&mut Store,epoch:i64,name:&str)->ObservedToken{let cap=stage(s,epoch,name);let state=s.finish_observed_partial(&cap,"unreadable child".into(),1).unwrap();assert_eq!(state.state,State::Partial);assert!(state.published.is_none());s.observed_token(1).unwrap().unwrap()}
fn names(s:&mut Store,t:&ObservedToken)->Vec<String>{s.observed_page(t,Scope::All,0,10,20,true,|_,_|true).unwrap().entries.into_iter().map(|e|e.display_name).collect()}
fn plan()->Plan{Plan{cancellation:None,located_candidate:None,candidate:Arc::new(|_|Ok(true)),path:Arc::new(|_,_,_|true),hidden_ancestor:None,path_key:Arc::new(|p|pack(p)),natural:Arc::new(|a,b|a.cmp(b)),column:Column::Name,descending:false,grouping:Grouping::Mixed,offset:0,limit:2}}
#[test]
fn first_and_repeated_observation_are_partial_and_replace_read_token(){
 let mut s=fixture();let old=observe(&mut s,1,"first");assert_eq!(old.issues(),1);assert_eq!(names(&mut s,&old),["first"]);
 let newer=observe(&mut s,2,"second");assert_eq!(newer.observation_revision(),old.observation_revision()+1);assert!(s.observed_get(&old,1).is_err());assert_eq!(names(&mut s,&newer),["second"]);
 assert_eq!(s.reclaim_candidate(1).unwrap().unwrap().generation(),old.generation());
}
#[test]
fn complete_replaces_observed_atomically_and_old_complete_wins_over_later_partial(){
 let mut s=fixture();let old=observe(&mut s,1,"partial");let cap=stage(&mut s,2,"complete");assert_eq!(names(&mut s,&old),["partial"]);
 let complete=s.finish_generation(&cap,Terminal::Complete,0).unwrap().published.unwrap();assert!(s.observed_token(1).unwrap().is_none());assert!(s.observed_sorted(&old,plan()).is_err());
 let cap=stage(&mut s,3,"not-published");s.finish_observed_partial(&cap,"child denied".into(),2).unwrap();assert!(s.observed_token(1).unwrap().is_none());
 let state=s.durable_state(1).unwrap();assert_eq!(state.published,Some(complete.clone()));assert_eq!(state.state,State::Partial);
 assert_eq!(s.published_sorted(&complete,plan()).unwrap().entries[0].display_name,"complete");
 let l=logical(&s.db,1).unwrap();assert_eq!(l.observation_revision,old.observation_revision());
 assert_eq!(generation(&s.db,cap.token.root).unwrap().3,None);
}
#[test]
fn cancelled_failed_gap_and_legacy_partial_never_issue_observed_capability(){
 for terminal in [Terminal::Cancelled,Terminal::Failed("root inaccessible".into()),Terminal::Partial("notification gap".into()),Terminal::Complete]{
  let mut s=fixture();let cap=stage(&mut s,1,"staged");s.finish_generation(&cap,terminal,1).unwrap();assert!(s.observed_token(1).unwrap().is_none());assert!(s.finish_observed_partial(&cap,"late exhausted".into(),1).is_err());
 }
 let mut s=fixture();let cap=stage(&mut s,1,"staged");assert!(s.finish_observed_partial(&cap,"".into(),1).is_err());assert!(s.finish_observed_partial(&cap,"invalid".into(),0).is_err());assert!(s.observed_token(1).unwrap().is_none());
}
#[test]
fn journal_generation_cannot_use_ordinary_observation_terminal(){
 use crate::durable::journal::{JournalSeed,NativeVolumeBinding};
 let mut s=fixture();let seed=JournalSeed{volume:NativeVolumeBinding{guid:r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\".into(),serial:7,filesystem:"NTFS".into()},journal_id:71,next_usn:100,source_policy:b"synthetic storage test; no native reads".to_vec()};
 let cap=s.begin_journal_generation(1,1,meta(true),Verification::HandleVerified,Start::ExplicitRebuild,seed).unwrap();assert!(s.finish_observed_partial(&cap,"not ordinary".into(),1).is_err());assert!(s.observed_token(1).unwrap().is_none());assert_eq!(s.durable_state(1).unwrap().state,State::Building);
}
#[test]
fn observed_seal_refuses_append_generic_mutations_and_cross_scope_tokens(){
 let mut s=fixture();let cap=stage(&mut s,1,"safe");s.finish_observed_partial(&cap,"child denied".into(),1).unwrap();let t=s.observed_token(1).unwrap().unwrap();let row=s.observed_page(&t,Scope::All,0,1,2,true,|_,_|true).unwrap().entries.remove(0);
 assert!(s.append_generation(&cap,&[entry("bad",3)]).is_err());assert!(s.append_snapshot(t.token(),&[]).is_err());assert!(s.remove_snapshot_paths(t.token(),&[]).is_err());assert!(s.apply(t.token(),0,&[]).is_err());
 assert_eq!(s.observed_get(&t,row.location).unwrap(),row);
 let mut wrong=t.clone();wrong.logical_id=2;assert!(s.observed_page(&wrong,Scope::All,0,1,2,true,|_,_|true).is_err());
 let mut wrong=t.clone();wrong.token.epoch+=1;assert!(s.observed_sorted(&wrong,plan()).is_err());let mut other=fixture();assert!(other.observed_get(&t,row.location).is_err());
 // Model replacing only the session owner: old read token never grants a fresh writer.
 s.session=Arc::new(());assert!(s.observed_sorted(&t,plan()).is_err());let fresh=s.observed_token(1).unwrap().unwrap();assert_eq!(names(&mut s,&fresh),["safe"]);assert!(s.append_generation(&cap,&[]).is_err());
}
#[test]
fn observed_reference_protects_gc_and_complete_clear_releases_it(){
 let mut s=fixture();let t=observe(&mut s,1,"pinned");assert!(s.reclaim_candidate(1).unwrap().is_none());
 let cap=stage(&mut s,2,"new");assert!(s.reclaim_candidate(1).unwrap().is_none());s.finish_generation(&cap,Terminal::Complete,0).unwrap();let c=s.reclaim_candidate(1).unwrap().unwrap();assert_eq!(c.generation(),t.generation());
 while !s.reclaim_step(&c,128).unwrap().done{}s.check().unwrap();assert!(s.observed_token(1).unwrap().is_none());assert!(s.observed_sorted(&t,plan()).is_err());
}
#[test]
fn sorted_observed_preserves_exact_projection_order_total_and_cancellation(){
 let mut s=fixture();let cap=s.begin_generation(1,1,meta(true),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();
 let mut raw=entry("raw",4);raw.components=vec![vec![0xd800,65]];raw.verification=Verification::Failed("unreadable metadata".into());
 let cap=s.append_generation(&cap,&[entry("zeta",2),entry("alpha",3),raw]).unwrap();s.finish_observed_partial(&cap,"normal traversal exhausted with child issue".into(),1).unwrap();let t=s.observed_token(1).unwrap().unwrap();
 let p=s.observed_sorted(&t,plan()).unwrap();assert_eq!(p.total,3);assert_eq!(p.entries.iter().map(|e|e.display_name.as_str()).collect::<Vec<_>>(),["alpha","raw"]);assert_eq!(p.entries[1].name,[0xd800,65]);assert_eq!(p.entries[1].metadata.size,u64::MAX);
 let mut q=plan();q.cancellation=Some(Arc::new(||true));assert!(s.observed_sorted(&t,q).unwrap_err().is_cancelled());assert_eq!(names(&mut s,&t).len(),3);
}

#[test]
fn observed_recovery_header_rejects_unsealed_coverage_and_old_format(){
 let mut s=fixture();let t=observe(&mut s,1,"sealed");crate::validate_header(&s.db).unwrap();
 s.db.execute_batch("PRAGMA ignore_check_constraints=ON").unwrap();
 s.db.execute("UPDATE generations SET observed_issues=NULL WHERE root=?",[t.generation()]).unwrap();
 assert!(crate::validate_header(&s.db).is_err());assert!(s.observed_token(1).is_err());
 s.db.execute("UPDATE generations SET observed_issues=1 WHERE root=?",[t.generation()]).unwrap();
 crate::validate_header(&s.db).unwrap();s.db.execute_batch("PRAGMA user_version=4").unwrap();assert!(crate::validate_header(&s.db).is_err());
}

#[test]
fn actual_creation_schema_contains_exact_durable_schema() {
 let schema = crate::SCHEMA;
 let offset = schema.find("CREATE TABLE durable_format").unwrap();
 assert_eq!(&schema[offset..], include_str!("durable_schema.sql"));
 let s = Store::memory().unwrap();
 let version: i64 = s.db.query_row("SELECT version FROM durable_format", [], |r| r.get(0)).unwrap();
 assert_eq!(version, 3);
}
