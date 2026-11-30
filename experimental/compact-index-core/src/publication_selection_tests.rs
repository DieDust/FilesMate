//! Publication/selection atomicity tests. Authored, not executed in this stage.
use super::*;
use crate::selection::{Owner,RebasePlan,SelectionBudget,SelectionCap};
use crate::sorted_query::{Column,Grouping,Plan,ResolveBudget,SymbolicSelection};
fn meta(dir:bool)->Metadata{Metadata{is_dir:dir,is_link:false,size:7,modified:9,created:None,accessed:Some(0),attributes:Some(if dir{16}else{32})}}
fn plan()->Plan{Plan{cancellation:None,located_candidate:None,candidate:Arc::new(|_|Ok(true)),path:Arc::new(|_,_,_|true),hidden_ancestor:None,path_key:Arc::new(|p|pack(p)),natural:Arc::new(|a,b|a.cmp(b)),column:Column::Name,grouping:Grouping::Mixed,descending:false,offset:0,limit:32}}
fn budget()->SelectionBudget{SelectionBudget{max_new_members:4096,max_old_members:4096,max_sets:32,max_aux_bytes:64*1024*1024}}
fn all()->SymbolicSelection{SymbolicSelection{default_selected:true,..Default::default()}}
fn fixture()->Store{let mut s=Store::memory().unwrap();s.register_namespace(1,Namespace{anchor:r"C:\selection-publish".encode_utf16().collect(),volume:7,file_id:[1;16]}).unwrap();s}
fn entry(name:&str,id:u8)->SnapshotEntry{SnapshotEntry{components:vec![name.encode_utf16().collect()],display_name:name.into(),file_id:[id;16],metadata:meta(false),verification:Verification::DirectorySnapshot}}
fn stage(s:&mut Store,epoch:i64,rows:&[SnapshotEntry])->GenerationToken{let c=s.begin_generation(1,epoch,meta(true),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();s.append_generation(&c,rows).unwrap()}
fn publish(s:&mut Store,epoch:i64,rows:&[SnapshotEntry])->PublishedToken{let c=stage(s,epoch,rows);s.finish_generation(&c,Terminal::Complete,0).unwrap().published.unwrap()}
fn select(s:&mut Store,owner:&Owner,panel:u8,p:&PublishedToken)->SelectionCap{s.replace_published_selection(owner,[panel;16],None,p,plan(),all(),budget()).unwrap()}
fn rp(cap:&SelectionCap)->RebasePlan{RebasePlan{cap:cap.clone(),plan:plan()}}
fn names(s:&mut Store,c:&SelectionCap)->Vec<String>{s.selection_capture(c,plan(),ResolveBudget{max_entries:4096,max_bytes:4*1024*1024}).unwrap().entries.into_iter().map(|e|e.entry.display_name).collect()}
fn rows(s:&Store)->Vec<(Vec<u8>,i64,i64,i64)>{let mut q=s.db.prepare("SELECT s.panel,s.revision,m.generation,m.location FROM selection_sets s JOIN selection_members m ON m.set_id=s.id WHERE s.active=1 ORDER BY s.panel,m.generation,m.location").unwrap();q.query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap().collect::<std::result::Result<Vec<_>,_>>().unwrap()}
#[test]
fn selection_publication_requires_complete_live_set_and_rejects_foreign_duplicate_stale_caps(){
 let mut s=fixture();let p=publish(&mut s,1,&[entry("a",2),entry("b",3)]);let owner=s.new_selection_owner().unwrap();let a=select(&mut s,&owner,10,&p);let b=select(&mut s,&owner,11,&p);
 let c=stage(&mut s,2,&[entry("a",2),entry("b",3),entry("new",4)]);let before=s.durable_state(1).unwrap();let selected=rows(&s);
 assert!(s.finish_generation(&c,Terminal::Complete,0).is_err());
 assert!(s.finish_generation_with_selections(&c,Terminal::Complete,0,vec![rp(&a)],budget()).is_err());
 assert!(s.finish_generation_with_selections(&c,Terminal::Complete,0,vec![rp(&a),rp(&a)],budget()).is_err());
 let mut other=fixture();let op=publish(&mut other,1,&[entry("a",2)]);let oo=other.new_selection_owner().unwrap();let foreign=select(&mut other,&oo,11,&op);
 assert!(s.finish_generation_with_selections(&c,Terminal::Complete,0,vec![rp(&a),rp(&foreign)],budget()).is_err());
 assert_eq!(s.durable_state(1).unwrap(),before);assert_eq!(rows(&s),selected);
 let next_a=s.replace_published_selection(&owner,[10;16],Some(&a),&p,plan(),all(),budget()).unwrap();
 assert!(s.finish_generation_with_selections(&c,Terminal::Complete,0,vec![rp(&a),rp(&b)],budget()).is_err());
 let (next,caps)=s.finish_generation_with_selections(&c,Terminal::Complete,0,vec![rp(&next_a),rp(&b)],budget()).unwrap();
 assert_eq!(caps.len(),2);assert_eq!(next.state,State::Complete);
 for cap in &caps{assert_eq!(cap.count(),2);assert_eq!(names(&mut s,cap),vec!["a","b"]);assert_eq!(cap.generation(),next.published.as_ref().unwrap().generation);}
 assert!(s.selection_capture(&a,plan(),ResolveBudget{max_entries:10,max_bytes:4096}).is_err());
}
#[test]
fn selection_publication_second_panel_failure_preserves_all_panels_and_new_seal(){
 let mut s=fixture();let p=publish(&mut s,1,&[entry("a",2),entry("b",3)]);let owner=s.new_selection_owner().unwrap();let a=select(&mut s,&owner,10,&p);let b=select(&mut s,&owner,11,&p);
 let c=stage(&mut s,2,&[entry("b",3),entry("new",4)]);let before=s.durable_state(1).unwrap();let selected=rows(&s);
 let mut bad=plan();bad.candidate=Arc::new(|_|Err("intentional second-panel matcher error".into()));
 let e=s.finish_generation_with_selections(&c,Terminal::Complete,0,vec![rp(&a),RebasePlan{cap:b.clone(),plan:bad}],budget()).unwrap_err();assert!(!e.is_cancelled());
 #[cfg(feature="guarded")] assert!(!e.must_close()); // Only guarded run classifies confirmed body rollback.
 assert_eq!(s.durable_state(1).unwrap(),before);assert_eq!(rows(&s),selected);assert_eq!(names(&mut s,&a),vec!["a","b"]);assert_eq!(names(&mut s,&b),vec!["a","b"]);
 let sealed:Option<i64>=s.db.query_row("SELECT sealed_revision FROM generations WHERE root=?",[c.token().root],|r|r.get(0)).unwrap();assert_eq!(sealed,None);
 let(next,caps)=s.finish_generation_with_selections(&c,Terminal::Complete,0,vec![rp(&a),rp(&b)],budget()).unwrap();assert_eq!(next.state,State::Complete);assert!(caps.iter().all(|c|c.count()==1));
}
#[test]
fn selection_publication_remaps_full_identity_and_path_not_new_all_or_same_fileid_alias(){
 let mut s=fixture();let mut high=entry("high",5);high.file_id[15]=99;
 let p=publish(&mut s,1,&[entry("a",2),entry("alias",2),high.clone()]);let owner=s.new_selection_owner().unwrap();let selected=select(&mut s,&owner,10,&p);
 high.file_id[15]=100;let c=stage(&mut s,2,&[entry("renamed-a",2),entry("alias",2),high,entry("new",8)]);
 let(_,caps)=s.finish_generation_with_selections(&c,Terminal::Complete,0,vec![rp(&selected)],budget()).unwrap();assert_eq!(caps[0].count(),1);assert_eq!(names(&mut s,&caps[0]),vec!["alias"]);
}
#[test]
fn selection_partial_keeps_missing_identity_and_generation_reference_until_complete(){
 let mut s=fixture();let c=stage(&mut s,1,&[entry("a",2),entry("b",3)]);s.finish_observed_partial(&c,"bounded changed scan".into(),1).unwrap();let p=s.observed_token(1).unwrap().unwrap();let owner=s.new_selection_owner().unwrap();
 let selected=s.replace_observed_selection(&owner,[10;16],None,&p,plan(),all(),budget()).unwrap();let old_generation=selected.generation();
 let c=stage(&mut s,2,&[entry("a",2)]);assert!(s.finish_observed_partial(&c,"still changed".into(),1).is_err());
 let before=s.durable_state(1).unwrap();let members=rows(&s);let mut cancelled=plan();cancelled.cancellation=Some(Arc::new(||true));let error=s.finish_observed_partial_with_selections(&c,"still changed".into(),1,vec![RebasePlan{cap:selected.clone(),plan:cancelled}],budget()).unwrap_err();assert!(error.is_cancelled());assert_eq!(s.durable_state(1).unwrap(),before);assert_eq!(rows(&s),members);
 let(state,caps)=s.finish_observed_partial_with_selections(&c,"still changed".into(),1,vec![rp(&selected)],budget()).unwrap();assert_eq!(state.state,State::Partial);assert!(state.published.is_none());
 assert_eq!(caps[0].generation(),old_generation);assert_eq!(caps[0].revision(),selected.revision());assert_eq!(caps[0].count(),2);assert_eq!(names(&mut s,&caps[0]),vec!["a","b"]);assert!(s.reclaim_candidate(1).unwrap().is_none());
 let c=stage(&mut s,3,&[entry("a",2),entry("b",3),entry("new",4)]);let(state,caps)=s.finish_generation_with_selections(&c,Terminal::Complete,0,vec![rp(&caps[0])],budget()).unwrap();
 assert_eq!(caps[0].count(),2);assert_eq!(caps[0].generation(),state.published.unwrap().generation);assert_eq!(names(&mut s,&caps[0]),vec!["a","b"]);assert!(s.reclaim_candidate(1).unwrap().is_some());
}
#[test]
fn selection_gc_rechecks_new_reference_after_candidate_was_issued(){
 let mut s=fixture();let old=publish(&mut s,1,&[entry("old",2)]);let current=publish(&mut s,2,&[entry("current",3)]);let candidate=s.reclaim_candidate(1).unwrap().unwrap();assert_eq!(candidate.generation(),old.generation);
 let owner=s.new_selection_owner().unwrap();let cap=select(&mut s,&owner,10,&current);let set:i64=s.db.query_row("SELECT id FROM selection_sets WHERE panel=? AND active=1",[[10u8;16].as_slice()],|r|r.get(0)).unwrap();
 // Internal adversarial fixture: a valid-FK additional generation reference was
 // added after candidate issuance. Reclaim must respect every ref, not just the
 // current selection header, and must recheck inside each write transaction.
 s.db.execute("INSERT INTO selection_roots(set_id,generation,epoch,root_revision) VALUES(?,?,?,?)",params![set,old.generation,old.token.epoch,old.token.revision]).unwrap();
 let before=s.changed_rows_since_open();assert!(s.reclaim_step(&candidate,128).is_err());assert_eq!(s.changed_rows_since_open(),before);assert!(s.reclaim_candidate(1).unwrap().is_none());
 s.db.execute("DELETE FROM selection_roots WHERE set_id=? AND generation=?",params![set,old.generation]).unwrap();assert!(s.reclaim_step(&candidate,128).is_ok());assert_eq!(names(&mut s,&cap),vec!["current"]);
}
fn seed()->journal::JournalSeed{journal::JournalSeed{volume:journal::NativeVolumeBinding{guid:r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\".into(),serial:7,filesystem:"NTFS".into()},journal_id:11,next_usn:100,source_policy:b"selection-journal-test".to_vec()}}
fn advance(to:i64)->journal::JournalAdvance{journal::JournalAdvance{journal_id:11,from_usn:100,next_usn:to}}
fn refresh(s:&mut Store,w:&journal::JournalWriteToken,id:u8,size:u64)->journal::MetadataRefresh{let l=s.published_journal_locations(w,[id;16]).unwrap().remove(0);let e=l.entry;let mut metadata=e.metadata;metadata.size=size;journal::MetadataRefresh{location:e.location,parent:e.parent.unwrap(),file_id:e.file_id,parent_file_id:l.parent_file_id.unwrap(),name:e.name,metadata,verification:Verification::HandleVerified}}
#[test]
fn selection_journal_revision_prunes_existing_members_and_never_adds_new_matches(){
 let mut s=fixture();let c=s.begin_journal_generation(1,1,meta(true),Verification::HandleVerified,Start::ExplicitRebuild,seed()).unwrap();let mut b=entry("b",3);b.metadata.size=9;let c=s.append_generation(&c,&[entry("a",2),b]).unwrap();let(_,w)=s.finish_journal_generation(&c,&advance(100),&[],Terminal::Complete,0).unwrap();let w=w.unwrap();
 let owner=s.new_selection_owner().unwrap();let mut only7=plan();only7.candidate=Arc::new(|c|Ok(c.size==7));let cap=s.replace_published_selection(&owner,[10;16],None,&w.expected().published,only7,all(),budget()).unwrap();assert_eq!(cap.count(),1);
 let ra=refresh(&mut s,&w,2,9);let rb=refresh(&mut s,&w,3,7);assert!(s.apply_published_journal(&w,&advance(120),&[ra.clone(),rb.clone()]).is_err());assert_eq!(s.published_journal_token(1).unwrap().unwrap(),*w.expected());
 let mut only7=plan();only7.candidate=Arc::new(|c|Ok(c.size==7));let(next,caps)=s.apply_published_journal_with_selections(&w,&advance(120),&[ra,rb],vec![RebasePlan{cap:cap.clone(),plan:only7}],budget()).unwrap();
 assert_eq!(next.expected().published.generation,w.expected().published.generation);assert_eq!(next.expected().published.token.next_usn,120);assert_eq!(caps[0].count(),0);assert!(names(&mut s,&caps[0]).is_empty());assert!(s.selection_capture(&cap,plan(),ResolveBudget{max_entries:10,max_bytes:4096}).is_err());
}
#[test]
fn selection_cancelled_rebase_preserves_previous_publication_and_whole_selection(){
 let mut s=fixture();let p=publish(&mut s,1,&[entry("a",2)]);let owner=s.new_selection_owner().unwrap();let cap=select(&mut s,&owner,10,&p);let c=stage(&mut s,2,&[entry("a",2),entry("b",3)]);let before=s.durable_state(1).unwrap();let selected=rows(&s);
 let mut cancelled=plan();cancelled.cancellation=Some(Arc::new(||true));let err=s.finish_generation_with_selections(&c,Terminal::Complete,0,vec![RebasePlan{cap:cap.clone(),plan:cancelled}],budget()).unwrap_err();assert!(err.is_cancelled());assert!(!err.must_close());assert_eq!(s.durable_state(1).unwrap(),before);assert_eq!(rows(&s),selected);assert_eq!(names(&mut s,&cap),vec!["a"]);
}

#[test]
fn selection_journal_finish_refresh_rebase_and_publication_are_one_transaction(){
 let mut s=fixture();let mut b=entry("b",3);b.metadata.size=9;let p=publish(&mut s,1,&[entry("a",2),b.clone()]);let owner=s.new_selection_owner().unwrap();let mut only7=plan();only7.candidate=Arc::new(|c|Ok(c.size==7));let cap=s.replace_published_selection(&owner,[10;16],None,&p,only7,all(),budget()).unwrap();
 let c=s.begin_journal_generation(1,2,meta(true),Verification::HandleVerified,Start::ExplicitRebuild,seed()).unwrap();let c=s.append_generation(&c,&[entry("a",2),b,entry("new",4)]).unwrap();let l=s.journal_generation_locations(&c,[2;16]).unwrap().remove(0);let e=l.entry;let mut m=e.metadata.clone();m.size=9;let r=journal::MetadataRefresh{location:e.location,parent:e.parent.unwrap(),file_id:e.file_id,parent_file_id:l.parent_file_id.unwrap(),name:e.name.clone(),metadata:m,verification:Verification::HandleVerified};let before=s.durable_state(1).unwrap();let selected=rows(&s);
 assert!(s.finish_journal_generation(&c,&advance(140),&[r.clone()],Terminal::Complete,0).is_err());
 let mut bad=plan();bad.candidate=Arc::new(|_|Err("intentional post-refresh rebase refusal".into()));assert!(s.finish_journal_generation_with_selections(&c,&advance(140),&[r.clone()],Terminal::Complete,0,vec![RebasePlan{cap:cap.clone(),plan:bad}],budget()).is_err());
 assert_eq!(s.durable_state(1).unwrap(),before);assert_eq!(rows(&s),selected);assert_eq!(s.token(c.token().root).unwrap(),*c.token());assert_eq!(s.journal_generation_locations(&c,[2;16]).unwrap()[0].entry.metadata.size,7);
 let mut only7=plan();only7.candidate=Arc::new(|c|Ok(c.size==7));let(state,writer,caps)=s.finish_journal_generation_with_selections(&c,&advance(140),&[r],Terminal::Complete,0,vec![RebasePlan{cap,plan:only7}],budget()).unwrap();let writer=writer.unwrap();assert_eq!(state.published.as_ref(),Some(&writer.expected().published));assert_eq!(writer.expected().published.token.next_usn,140);assert_eq!(caps[0].count(),0);assert!(names(&mut s,&caps[0]).is_empty());
}
