use super::*;
fn metadata(dir:bool)->Metadata{Metadata{is_dir:dir,is_link:false,size:7,modified:9,created:None,accessed:Some(0),attributes:Some(if dir{16}else{32})}}
fn ns(n:u8)->Namespace{Namespace{anchor:format!("C:\\reclaim{n}").encode_utf16().collect(),volume:7,file_id:[n;16]}}
fn fixture()->Store{let mut s=Store::memory().unwrap();s.register_namespace(1,ns(1)).unwrap();s}
fn entry(path:&str,fid:u8,dir:bool)->SnapshotEntry{SnapshotEntry{components:path.split('/').map(|p|p.encode_utf16().collect()).collect(),display_name:path.rsplit('/').next().unwrap().into(),file_id:[fid;16],metadata:metadata(dir),verification:Verification::DirectorySnapshot}}
fn begin(s:&mut Store,id:i64,epoch:i64)->GenerationToken{s.begin_generation(id,epoch,metadata(true),Verification::HandleVerified,Start::ExplicitRebuild).unwrap()}
fn publish(s:&mut Store,id:i64,epoch:i64,entries:&[SnapshotEntry])->PublishedToken{let c=begin(s,id,epoch);let c=s.append_generation(&c,entries).unwrap();s.finish_generation(&c,Terminal::Complete,0).unwrap().published.unwrap()}
fn finish_gc(s:&mut Store,c:&Candidate,limit:usize){for _ in 0..1000{let p=s.reclaim_step(c,limit).unwrap();assert!(p.removed<=limit);if p.done{return;}assert!(p.removed>0);}panic!("no reclaim progress")}
fn candidate_for(s:&Store,p:&PublishedToken)->Candidate{let(_,_,state,sealed)=generation(&s.db,p.generation).unwrap();Candidate{logical_id:p.logical_id,token:p.token.clone(),state,sealed}}
#[test]
fn reclaim_survives_forty_publications_without_resetting_epoch_or_current(){
 let mut s=fixture();let mut old=None;
 for epoch in 1..=40 {
  let p=publish(&mut s,1,epoch,&[entry("file",2,false)]);
  if let Some(ref old)=old {assert!(s.published_page(old,Scope::All,0,10,10,true,|_,_|true).is_err());}
  while let Some(c)=s.reclaim_candidate(1).unwrap(){finish_gc(&mut s,&c,1);}
  assert_eq!(s.durable_state(1).unwrap().published,Some(p.clone()));
  assert_eq!(s.durable_state(1).unwrap().last_epoch,epoch);
  let count:i64=s.db.query_row("SELECT count(*) FROM generations WHERE logical_id=1",[],|r|r.get(0)).unwrap();assert_eq!(count,1);
  assert_eq!(s.published_page(&p,Scope::All,0,10,10,true,|_,_|true).unwrap().entries.len(),1);s.check().unwrap();old=Some(p);
 }
}
#[test]
fn reclaim_keeps_published_building_and_failed_latch_and_checks_all_references(){
 let mut s=fixture();let first=publish(&mut s,1,1,&[entry("old",2,false)]);let current=publish(&mut s,1,2,&[entry("current",3,false)]);
 let c=s.reclaim_candidate(1).unwrap().unwrap();let active=begin(&mut s,1,3);let state=s.durable_state(1).unwrap();
 assert!(s.reclaim_step(&candidate_for(&s,&current),128).is_err());
 let fake=Candidate{logical_id:1,token:active.token().clone(),state:State::Building,sealed:None};assert!(s.reclaim_step(&fake,128).is_err());
 assert_eq!(s.durable_state(1).unwrap(),state);
 // Even an unexpected reference from another logical root must protect it.
 s.register_namespace(2,ns(8)).unwrap();s.db.execute("UPDATE logical_roots SET published_root=?,publication_revision=1 WHERE id=2",[first.generation]).unwrap();
 assert!(s.reclaim_step(&c,128).is_err());s.db.execute("UPDATE logical_roots SET published_root=NULL,publication_revision=0 WHERE id=2",[]).unwrap();
 let failed=s.finish_generation(&active,Terminal::Failed("keep failure".into()),2).unwrap();finish_gc(&mut s,&c,128);
 assert_eq!(s.durable_state(1).unwrap(),failed);
 assert!(s.begin_generation(1,4,metadata(true),Verification::HandleVerified,Start::Automatic).is_err());
}
#[test]
fn reclaim_is_bounded_postorder_and_does_not_touch_cross_generation_hardlinks(){
 let mut s=fixture();let mut batch=vec![entry("a",2,true),entry("a/b",3,true),entry("a/b/c",4,false),entry("alias",4,false)];
 for n in 0..250 {batch.push(entry(&format!("wide{n}"),4,false));}
 let old=publish(&mut s,1,1,&batch);let current=publish(&mut s,1,2,&[entry("keep",4,false)]);
 s.register_namespace(2,ns(9)).unwrap();let other=publish(&mut s,2,1,&[entry("keep-other",4,false)]);
 let c=s.reclaim_candidate(1).unwrap().unwrap();let p=s.reclaim_step(&c,128).unwrap();assert_eq!(p.removed,128);assert!(!p.done);
 // A new candidate reads committed progress instead of needing an external cursor.
 let resumed=s.reclaim_candidate(1).unwrap().unwrap();assert_eq!(resumed.generation(),old.generation);finish_gc(&mut s,&resumed,128);
 for p in [&current,&other] {assert_eq!(s.published_page(p,Scope::All,0,10,10,true,|_,_|true).unwrap().entries.len(),1);}
 s.check().unwrap();
}
#[test]
fn reclaim_candidate_cannot_cross_store_or_reused_generation_identity(){
 let mut a=fixture();let old=publish(&mut a,1,1,&[entry("old",2,false)]);let candidate=candidate_for(&a,&old);
 let mut b=fixture();publish(&mut b,1,1,&[entry("other",2,false)]);publish(&mut b,1,2,&[]);assert!(b.reclaim_step(&candidate,128).is_err());
 // Highest root is cancelled, then removed, allowing existing allocator to reuse it.
 let abandoned=begin(&mut a,1,2);a.finish_generation(&abandoned,Terminal::Cancelled,0).unwrap();
 let stale=a.reclaim_candidate(1).unwrap().unwrap();let root=stale.generation();finish_gc(&mut a,&stale,128);
 let next=begin(&mut a,1,3);assert_eq!(next.token().root,root);let before=a.durable_state(1).unwrap();
 assert!(a.reclaim_step(&stale,128).is_err());assert_eq!(a.durable_state(1).unwrap(),before);
 assert!(a.reclaim_step(&candidate,0).is_err());assert!(a.reclaim_step(&candidate,129).is_err());
}
#[test]
fn reclaim_rejects_non_postorder_graph_and_rolls_back_earlier_deletes(){
 let mut s=fixture();let old=publish(&mut s,1,1,&[entry("a",2,true),entry("a/child",3,false),entry("higher",4,false)]);publish(&mut s,1,2,&[]);
 let c=s.reclaim_candidate(1).unwrap().unwrap();
 // Build a valid-FK but impossible durable-history ordering: parent ID 2, child ID 1.
 s.db.execute("UPDATE locations SET parent=? WHERE root=? AND id=1",params![2,old.generation]).unwrap();
 s.db.execute("UPDATE locations SET parent=? WHERE root=? AND id=2",params![root_location(&s.db,old.generation).unwrap(),old.generation]).unwrap();
 let before=s.counts(old.generation).unwrap();let error=s.reclaim_step(&c,128).unwrap_err();assert!(!error.must_close());assert_eq!(s.counts(old.generation).unwrap(),before);s.check().unwrap();
}
#[test]
fn raw_move_and_snapshot_remove_cannot_change_durable_ordering(){
 let mut s=fixture();let p=publish(&mut s,1,1,&[entry("a",2,true),entry("a/child",3,false)]);
 assert!(s.apply(&p.token,0,&[Change::Move{location:2,parent:1,name:vec![120],display_name:"x".into()}]).is_err());
 assert!(s.remove_snapshot_paths(&p.token,&[vec![vec![97]]]).is_err());
 assert!(s.append_snapshot(&p.token,&[entry("x",4,false)]).is_err());
}
#[cfg(not(feature="guarded"))]
#[test]
fn reclaim_candidate_limit_uses_root_id_index_without_full_generation_sort(){
 let mut s=fixture();let p=publish(&mut s,1,1,&[]);let anchor=root_location(&s.db,p.generation).unwrap();
 for n in [1000i64,10000,100000]{
  s.db.execute("WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<?1) INSERT OR IGNORE INTO locations SELECT n,?2,?3,(SELECT id FROM objects WHERE root=?2 LIMIT 1),CAST(printf('%016x',n) AS BLOB),'x',1,NULL FROM seq",params![n,p.generation,anchor]).unwrap();
  let mut statement=s.db.prepare(SELECT_LOCATIONS).unwrap();let values=statement.query_map(params![p.generation,anchor,128],|r|r.get::<_,i64>(0)).unwrap().collect::<std::result::Result<Vec<_>,_>>().unwrap();
  assert_eq!(values.len(),128);assert_eq!(values[0],n);let steps=statement.get_status(rusqlite::StatementStatus::VmStep);assert!(steps<5000,"n={n},vm={steps}");
  let plan=s.db.prepare(&format!("EXPLAIN QUERY PLAN {SELECT_LOCATIONS}")).unwrap().query_map(params![p.generation,anchor,128],|r|r.get::<_,String>(3)).unwrap().collect::<std::result::Result<Vec<_>,_>>().unwrap();
  assert!(plan.iter().any(|p|p.contains("sqlite_autoindex_locations_1")&&p.contains("root=?")));assert!(!plan.iter().any(|p|p.contains("TEMP B-TREE")));println!("RECLAIM_PLAN SQLite={} rows={n} limit=128 vm={steps} plan={plan:?}",rusqlite::version());
 }
}
