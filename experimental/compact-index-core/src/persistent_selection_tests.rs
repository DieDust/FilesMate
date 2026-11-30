//! Focused persistent membership contracts. Authored only; no execution receipt.
use super::*;
use crate::durable::{Start,Terminal,Namespace,GenerationToken,PublishedToken};
use crate::sorted_query::{Column,Grouping};
fn meta(dir:bool)->Metadata{Metadata{is_dir:dir,is_link:false,size:7,modified:11,created:None,accessed:Some(0),attributes:None}}
fn fixture()->Store{let mut s=Store::memory().unwrap();s.register_namespace(1,Namespace{anchor:r"C:\persistent-selection".encode_utf16().collect(),volume:7,file_id:[1;16]}).unwrap();s}
fn plan()->Plan{Plan{cancellation:None,located_candidate:None,candidate:Arc::new(|_|Ok(true)),path:Arc::new(|_,_,_|true),hidden_ancestor:None,path_key:Arc::new(|p|pack(p)),natural:Arc::new(|a,b|a.cmp(b)),column:Column::Name,grouping:Grouping::Mixed,descending:false,offset:0,limit:32}}
fn row(i:usize)->SnapshotEntry{let name=format!("row-{i:05}");let mut file_id=[0;16];file_id[..8].copy_from_slice(&(i as u64+2).to_le_bytes());SnapshotEntry{components:vec![name.encode_utf16().collect()],display_name:name,file_id,metadata:meta(false),verification:Verification::DirectorySnapshot}}
fn stage(s:&mut Store,epoch:i64,rows:&[SnapshotEntry])->GenerationToken{let mut t=s.begin_generation(1,epoch,meta(true),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();for chunk in rows.chunks(128){t=s.append_generation(&t,chunk).unwrap()}t}
fn publish(s:&mut Store,epoch:i64,n:usize)->PublishedToken{let c=stage(s,epoch,&(0..n).map(row).collect::<Vec<_>>());s.finish_generation(&c,Terminal::Complete,0).unwrap().published.unwrap()}
fn all()->SymbolicSelection{SymbolicSelection{default_selected:true,..Default::default()}}
fn span(a:usize,b:usize)->SymbolicSelection{SymbolicSelection{ranges:vec![(a,b)],..Default::default()}}
fn generous()->SelectionBudget{SelectionBudget{max_new_members:20000,max_old_members:20000,max_sets:32,max_aux_bytes:1024*1024*1024}}
fn capture()->ResolveBudget{ResolveBudget{max_entries:4096,max_bytes:1024*1024}}
fn select(s:&mut Store,o:&Owner,p:&PublishedToken,selector:SymbolicSelection)->SelectionCap{let budget=s.estimate_published_selection(o,[1;16],None,p,plan(),selector.clone()).unwrap();s.replace_published_selection(o,[1;16],None,p,plan(),selector,budget).unwrap()}
fn members(s:&mut Store,c:&SelectionCap)->Vec<String>{s.selection_capture(c,plan(),capture()).unwrap().entries.into_iter().map(|e|e.entry.display_name).collect()}
#[test]
fn persistent_ten_thousand_all_exact_summary_page_and_capture_memory_refuse(){
 let mut s=fixture();let p=publish(&mut s,1,10000);let o=s.new_selection_owner().unwrap();let cap=select(&mut s,&o,&p,all());assert_eq!(cap.count(),10000);
 let f=s.selection_footprint(&o).unwrap();assert_eq!((f.sets,f.members),(1,10000));let z=s.selection_summary(&cap,None).unwrap();assert_eq!((z.files,z.folders,z.bytes,z.overflow),(10000,0,70000,false));
 let page=s.published_resolve(&p,plan(),crate::sorted_query::Selector::Ordinals{start:9000,end:9200},ResolveBudget{max_entries:200,max_bytes:1024*1024}).unwrap();let ids=page.entries.iter().map(|r|r.entry.location).collect::<Vec<_>>();assert_eq!(s.selection_membership_published(&cap,&p,plan(),ids.clone()).unwrap(),ids);
 for n in [1024,4096]{let e=s.capture_current_published_selection(&cap,&p,plan(),ResolveBudget{max_entries:n,max_bytes:1024*1024}).unwrap_err();assert!(sorted_query::is_budget_error(&e));assert_eq!(s.selection_summary(&cap,None).unwrap().files,10000);}
 assert!(s.selection_membership_published(&cap,&p,plan(),vec![1;257]).is_err());
}
#[test]
fn persistent_actions_replace_union_toggle_remove_and_explicit_clear_are_exact(){
 let mut s=fixture();let p=publish(&mut s,1,12);let o=s.new_selection_owner().unwrap();let mut c=select(&mut s,&o,&p,span(2,6));
 for (a,range,expected) in [(SelectionAction::Union,(4,8),vec![2,3,4,5,6,7]),(SelectionAction::Toggle,(3,7),vec![2,7]),(SelectionAction::Remove,(0,3),vec![7]),(SelectionAction::Replace,(9,11),vec![9,10]),(SelectionAction::Replace,(0,0),vec![])]{
  let b=s.estimate_mutation_published_selection(&o,[1;16],Some(&c),&p,plan(),span(range.0,range.1),a).unwrap();let old=c.clone();c=s.mutate_published_selection(&o,[1;16],Some(&c),&p,plan(),span(range.0,range.1),a,b).unwrap();assert_eq!(members(&mut s,&c),expected.iter().map(|i|format!("row-{i:05}")).collect::<Vec<_>>());assert!(s.selection_summary(&old,None).is_err());
 }
 assert_eq!(c.count(),0);s.drop_selection(&c,generous()).unwrap();assert_eq!(s.selection_footprint(&o).unwrap().sets,0);
}
#[test]
fn persistent_partial_union_keeps_missing_then_explicit_clear_releases_every_reference(){
 let mut s=fixture();let g=stage(&mut s,1,&[row(0),row(1)]);s.finish_observed_partial(&g,"incomplete".into(),1).unwrap();let p=s.observed_token(1).unwrap().unwrap();let o=s.new_selection_owner().unwrap();let c=s.replace_observed_selection(&o,[1;16],None,&p,plan(),all(),generous()).unwrap();
 let g=stage(&mut s,2,&[row(0),row(2)]);s.finish_observed_partial_with_selections(&g,"incomplete".into(),1,vec![RebasePlan{cap:c.clone(),plan:plan()}],generous()).unwrap();let p=s.observed_token(1).unwrap().unwrap();
 let c=s.mutate_observed_selection(&o,[1;16],Some(&c),&p,plan(),all(),SelectionAction::Union,generous()).unwrap();assert_eq!(c.count(),3);assert_eq!(c.roots.len(),2);
 assert!(s.capture_current_observed_selection(&c,&p,plan(),capture()).unwrap_err().to_string().contains(CURRENT_SELECTION_INCOMPLETE));
 let c=s.mutate_observed_selection(&o,[1;16],Some(&c),&p,plan(),SymbolicSelection::default(),SelectionAction::Replace,generous()).unwrap();assert_eq!(c.count(),0);assert_eq!(c.roots.len(),1);assert!(s.reclaim_candidate(1).unwrap().is_some());
}
#[test]
fn persistent_budget_and_cancel_failure_preserve_existing_cap_and_no_inactive_header(){
 let mut s=fixture();let p=publish(&mut s,1,20);let o=s.new_selection_owner().unwrap();let c=select(&mut s,&o,&p,span(0,4));let before=members(&mut s,&c);
 for field in 0..3{let mut b=s.estimate_mutation_published_selection(&o,[1;16],Some(&c),&p,plan(),all(),SelectionAction::Union).unwrap();match field{0=>b.max_new_members-=1,1=>b.max_old_members-=1,_=>b.max_aux_bytes-=1};assert!(s.mutate_published_selection(&o,[1;16],Some(&c),&p,plan(),all(),SelectionAction::Union,b).is_err());assert_eq!(members(&mut s,&c),before);}
 let mut q=plan();q.cancellation=Some(Arc::new(||true));assert!(s.mutate_published_selection(&o,[1;16],Some(&c),&p,q,all(),SelectionAction::Replace,generous()).unwrap_err().is_cancelled());assert_eq!(members(&mut s,&c),before);
 assert_eq!(s.db.query_row("SELECT count(*) FROM selection_sets WHERE active=0",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}
#[test]
fn persistent_old_session_caps_cannot_recover_and_orphans_reclaim_in_bounded_steps(){
 let mut s=fixture();let p=publish(&mut s,1,300);let o=s.new_selection_owner().unwrap();let c=select(&mut s,&o,&p,all());s.session=Arc::new(());let new=s.new_selection_owner().unwrap();assert!(s.selection_summary(&c,None).is_err());assert!(s.selection_footprint(&o).is_err());
 let first=s.selection_orphan(&new).unwrap().unwrap();let a=s.reclaim_selection_orphan(&new,&first,128).unwrap();assert_eq!((a.removed,a.done),(128,false));assert!(s.reclaim_selection_orphan(&new,&first,128).is_err());
 let next=s.selection_orphan(&new).unwrap().unwrap();let a=s.reclaim_selection_orphan(&new,&next,128).unwrap();assert_eq!((a.removed,a.done),(128,false));let next=s.selection_orphan(&new).unwrap().unwrap();let a=s.reclaim_selection_orphan(&new,&next,128).unwrap();assert_eq!((a.removed,a.done),(44,true));assert!(s.selection_orphan(&new).unwrap().is_none());assert_eq!(s.durable_state(1).unwrap().published.unwrap(),p);
}
#[test]
fn persistent_summary_u64_overflow_and_folder_identity_budget_are_explicit(){
 let mut s=fixture();let mut rows=(0..67).map(row).collect::<Vec<_>>();for r in &mut rows[..65]{r.metadata.is_dir=true;}rows[65].metadata.size=u64::MAX;rows[66].metadata.size=1;let g=stage(&mut s,1,&rows);let p=s.finish_generation(&g,Terminal::Complete,0).unwrap().published.unwrap();let o=s.new_selection_owner().unwrap();let c=select(&mut s,&o,&p,all());let z=s.selection_summary(&c,None).unwrap();assert_eq!((z.files,z.folders,z.bytes,z.folder_ids.len(),z.overflow),(2,65,u64::MAX,64,true));assert!(z.folder_ids.iter().all(|(volume,_)|*volume==7));assert!(s.selection_summary(&c,Some(Arc::new(||true))).unwrap_err().is_cancelled());
}
#[test]
fn persistent_current_query_and_located_matcher_cannot_capture_filtered_old_members(){
 let mut s=fixture();let p=publish(&mut s,1,3);let o=s.new_selection_owner().unwrap();let c=select(&mut s,&o,&p,all());let mut q=plan();q.located_candidate=Some(Arc::new(|c,path|Ok(!path.is_empty()&&c.name!="row-00001")));assert!(s.capture_current_published_selection(&c,&p,q,capture()).unwrap_err().to_string().contains(CURRENT_SELECTION_INCOMPLETE));assert_eq!(c.count(),3);
 let mut q=plan();q.located_candidate=Some(Arc::new(|_,_|Err("original located error".into())));let e=s.capture_current_published_selection(&c,&p,q,capture()).unwrap_err();assert!(e.to_string().contains("original located error"));assert!(!e.is_cancelled());
}
#[test]
fn persistent_exact_write_family_and_durable_schema_tail_do_not_drift(){
 let sql=materialize_sql("cq_lower(display_name) COLLATE CQ_NATURAL ASC,cq_lower(display_name) COLLATE CQ_NATURAL,cq_key(path),id",MaterializeKind::Union,false);assert!(is_materialize_sql(&sql));assert!(!is_materialize_sql(&(sql+"; DELETE FROM roots")));assert!(SCHEMA.ends_with(include_str!("durable_schema.sql")));let s=Store::memory().unwrap();validate_format(&s.db).unwrap();assert_eq!(s.db.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0)).unwrap(),6);
}

#[cfg(not(feature="guarded"))]
#[test]
fn persistent_rebase_full_fileid_lookup_is_indexed_and_not_a_new_tree_scan(){
 let mut costs=Vec::new();
 for n in [1000,10000]{
  let mut s=fixture();let p=publish(&mut s,1,64);let o=s.new_selection_owner().unwrap();let c=select(&mut s,&o,&p,all());let target=stage(&mut s,2,&(0..n).map(row).collect::<Vec<_>>());let root=target.token().root;
  let cost=run(&mut s.db,false,|db|sorted_query::with_query_in_tx(db,root,plan(),Some(cte(MaterializeKind::Rebase)),|_|Ok(()),|db,program,_|{
   let sql=format!("{} SELECT count(*) FROM matched",program.cte);
   let explain={let mut q=db.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;let rows=q.query_map(params![root,c.header.id],|r|r.get::<_,String>(3))?;rows.collect::<std::result::Result<Vec<_>,_>>()?};
   assert!(explain.iter().any(|p|p.contains("SEARCH o USING")&&p.contains("sqlite_autoindex_objects_1")&&p.contains("root=?")&&p.contains("file_id=?")),"{explain:?}");
   assert!(explain.iter().any(|p|p.contains("SEARCH l USING")&&p.contains("location_object")),"{explain:?}");
   let mut q=db.prepare(&sql)?;let count:i64=q.query_row(params![root,c.header.id],|r|r.get(0))?;assert_eq!(count,64);let steps=q.get_status(rusqlite::StatementStatus::VmStep);println!("SELECTION_REBASE_PLAN sqlite={} new_rows={n} selected=64 vm={steps} explain={explain:?}",rusqlite::version());Ok(steps)
  })).unwrap();costs.push(cost);
 }
 assert!(costs[1]<costs[0]*3+10000,"lookup work must not track tenfold unselected tree growth: {costs:?}");
}

#[test]
fn persistent_changing_matcher_cannot_exceed_counted_rows_or_leave_half_replacement(){
 use std::sync::atomic::{AtomicUsize,Ordering};
 let mut s=fixture();let p=publish(&mut s,1,20);let o=s.new_selection_owner().unwrap();let c=select(&mut s,&o,&p,span(0,4));let before=members(&mut s,&c);
 let calls=Arc::new(AtomicUsize::new(0));let count=calls.clone();let mut q=plan();q.candidate=Arc::new(move|_|Ok(count.fetch_add(1,Ordering::SeqCst)>=20));
 let e=s.replace_published_selection(&o,[1;16],Some(&c),&p,q,all(),generous()).unwrap_err();assert!(!e.is_cancelled());assert!(calls.load(Ordering::SeqCst)>20);assert_eq!(members(&mut s,&c),before);assert_eq!(s.selection_footprint(&o).unwrap().sets,1);
}

#[cfg(not(feature="guarded"))]
fn disk_store()->(Store,std::path::PathBuf){
 let path=std::env::temp_dir().join(format!("filesmate-s2-transfer-{}-{}.sqlite",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
 let mut s=Store::create(&path).unwrap();s.register_namespace(1,Namespace{anchor:r"C:\persistent-selection".encode_utf16().collect(),volume:7,file_id:[1;16]}).unwrap();(s,path)
}
#[cfg(not(feature="guarded"))]
#[test]
fn persistent_live_transfer_closes_reopens_ten_thousand_without_copying_members(){
 let(mut s,path)=disk_store();let p=publish(&mut s,1,10000);let owner=s.new_selection_owner().unwrap();let old=select(&mut s,&owner,&p,all());let before=s.db.query_row("SELECT sum(location),count(*) FROM selection_members",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).unwrap();
 let transfer=s.close_with_selection_transfer(&owner).unwrap();assert_eq!(transfer.set_count(),1);assert!(owner.session.upgrade().is_none());let mut s=Store::open(&path).unwrap();let new_owner=s.new_selection_owner().unwrap();assert!(s.selection_summary(&old,None).is_err());let caps=s.consume_selection_transfer(transfer,&new_owner).unwrap();assert_eq!(caps.len(),1);assert_eq!(caps[0].count(),10000);assert_eq!(caps[0].revision(),old.revision()+1);assert_eq!(s.selection_summary(&caps[0],None).unwrap().files,10000);assert_eq!(s.db.query_row("SELECT sum(location),count(*) FROM selection_members",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).unwrap(),before);assert!(s.selection_orphan(&new_owner).unwrap().is_none());s.close().unwrap();std::fs::remove_file(&path).unwrap();
}
#[cfg(not(feature="guarded"))]
#[test]
fn persistent_live_transfer_foreign_uuid_and_changed_header_refuse_without_adopting(){
 for change_header in [false,true]{let(mut s,path)=disk_store();let p=publish(&mut s,1,3);let o=s.new_selection_owner().unwrap();let old=select(&mut s,&o,&p,all());let transfer=s.close_with_selection_transfer(&o).unwrap();let mut s=if change_header{Store::open(&path).unwrap()}else{fixture()};let new=s.new_selection_owner().unwrap();if change_header{s.db.execute("UPDATE selection_sets SET revision=revision+1 WHERE id=?",[old.header.id]).unwrap();}assert!(s.consume_selection_transfer(transfer,&new).is_err());assert_eq!(s.selection_footprint(&new).unwrap().sets,0);s.close().unwrap();std::fs::remove_file(&path).unwrap();}
}
#[cfg(not(feature="guarded"))]
#[test]
fn persistent_live_transfer_cancel_after_first_update_rolls_back_every_owner(){
 let(mut s,path)=disk_store();let p=publish(&mut s,1,5);let o=s.new_selection_owner().unwrap();let _a=select(&mut s,&o,&p,all());let _b=s.replace_published_selection(&o,[2;16],None,&p,plan(),all(),generous()).unwrap();let transfer=s.close_with_selection_transfer(&o).unwrap();let mut s=Store::open(&path).unwrap();let new=s.new_selection_owner().unwrap();TRANSFER_UPDATES.with(|n|n.set(0));let error=s.consume_selection_transfer_cancellable(transfer,&new,Some(Arc::new(||TRANSFER_UPDATES.with(|n|n.get()>0)))).unwrap_err();assert!(error.is_cancelled());assert_eq!(TRANSFER_UPDATES.with(|n|n.get()),1);assert_eq!(s.selection_footprint(&new).unwrap().sets,0);assert_eq!(s.db.query_row("SELECT count(*) FROM selection_sets WHERE owner=?",[o.nonce.as_slice()],|r|r.get::<_,i64>(0)).unwrap(),2);s.close().unwrap();std::fs::remove_file(&path).unwrap();
}

#[test]
fn persistent_orphan_wrong_low_high_and_empty_counts_rollback_without_dangling_refs(){
 for (actual,wrong) in [(5,1),(5,7),(0,1)]{
  let mut s=fixture();let p=publish(&mut s,1,actual);let o=s.new_selection_owner().unwrap();let cap=select(&mut s,&o,&p,all());
  s.db.execute("UPDATE selection_sets SET count=? WHERE id=?",params![wrong,cap.header.id]).unwrap();
  s.session=Arc::new(());let owner=s.new_selection_owner().unwrap();let orphan=s.selection_orphan(&owner).unwrap().unwrap();
  assert!(s.reclaim_selection_orphan(&owner,&orphan,128).is_err());
  let remaining:i64=s.db.query_row("SELECT count(*) FROM selection_members WHERE set_id=?",[cap.header.id],|r|r.get(0)).unwrap();assert_eq!(remaining,actual as i64);
  assert_eq!(header(&s.db,cap.header.id).unwrap().count,wrong as u64);assert!(!read_refs(&s.db,cap.header.id).unwrap().is_empty());
 }
}
#[cfg(not(feature="guarded"))]
#[test]
fn persistent_orphan_actual_delete_fk_and_checks_vm_work_does_not_scale_with_remaining_rows(){
 use std::sync::atomic::{AtomicU64,Ordering};let mut costs=Vec::new();
 for n in [1000,10000]{
  let mut s=fixture();let p=publish(&mut s,1,n);let o=s.new_selection_owner().unwrap();let _=select(&mut s,&o,&p,all());s.session=Arc::new(());let owner=s.new_selection_owner().unwrap();
  let count=Arc::new(AtomicU64::new(0));let seen=count.clone();s.db.progress_handler(1,Some(move||{seen.fetch_add(1,Ordering::Relaxed);false}));
  let orphan=s.selection_orphan(&owner).unwrap().unwrap();let progress=s.reclaim_selection_orphan(&owner,&orphan,128).unwrap();assert_eq!(progress.removed,128);assert!(!progress.done);
  s.db.progress_handler(0,None::<fn()->bool>);let vm=count.load(Ordering::Relaxed);println!("SELECTION_ORPHAN_FULL_BATCH remaining={n} removed=128 sqlite={} vm={vm}",rusqlite::version());costs.push(vm);
 }
 assert!(costs[1]<costs[0]*3+10000,"complete reclaim batch must not recount remaining set: {costs:?}");
}

#[test]
fn page_membership_bounds_candidates_but_keeps_whole_cap_checks(){
 use std::sync::atomic::{AtomicUsize,Ordering};
 let mut s=fixture();let p=publish(&mut s,1,513);let o=s.new_selection_owner().unwrap();let cap=select(&mut s,&o,&p,all());
 let page=s.published_sorted(&p,plan()).unwrap();let ids=page.entries.iter().take(8).map(|e|e.location).collect::<Vec<_>>();let calls=Arc::new(AtomicUsize::new(0));let seen=calls.clone();let mut q=plan();q.candidate=Arc::new(move|_|{seen.fetch_add(1,Ordering::SeqCst);Ok(true)});
 assert_eq!(s.selection_membership_published(&cap,&p,q,ids.clone()).unwrap(),ids);assert!(calls.load(Ordering::SeqCst)<=8,"must not evaluate all 513 candidate objects for an 8-row page");
 assert!(s.selection_membership_published(&cap,&p,plan(),vec![ids[0],ids[0]]).is_err());assert!(s.selection_membership_published(&cap,&p,plan(),vec![0]).is_err());
 let mut q=plan();q.cancellation=Some(Arc::new(||true));assert!(s.selection_membership_published(&cap,&p,q,ids.clone()).unwrap_err().is_cancelled());
 let mut q=plan();q.located_candidate=Some(Arc::new(|_,_|Ok(false)));assert!(s.selection_membership_published(&cap,&p,q,ids.clone()).unwrap().is_empty());
 let mut q=plan();q.located_candidate=Some(Arc::new(|_,_|Err("page located failure".into())));assert!(s.selection_membership_published(&cap,&p,q,ids).unwrap_err().to_string().contains("page located failure"));
 s.session=Arc::new(());assert!(s.selection_membership_published(&cap,&p,plan(),Vec::new()).is_err(),"empty page cannot bypass foreign session validation");
}
#[test]
fn page_membership_cross_generation_preserves_identity_and_full_path(){
 let mut s=fixture();let mut alias=row(0);alias.components=vec!["old-alias".encode_utf16().collect()];alias.display_name="old-alias".into();
 let g=stage(&mut s,1,&[row(0),alias.clone(),row(1),row(2),row(3),row(4)]);
 // A Complete baseline intentionally suppresses subsequent Observed publication.
 // Use two real Partial observations to retain old selected identities across generations.
 s.finish_observed_partial(&g,"initial owned observation".into(),1).unwrap();let prior=s.observed_token(1).unwrap().unwrap();let o=s.new_selection_owner().unwrap();
 let cap=s.replace_observed_selection(&o,[1;16],None,&prior,plan(),all(),generous()).unwrap();
 let mut new_alias=row(0);new_alias.components=vec!["new-alias".encode_utf16().collect()];new_alias.display_name="new-alias".into();
 let mut replaced=row(2);replaced.file_id=[99;16];let mut renamed=row(3);renamed.components=vec!["renamed".encode_utf16().collect()];renamed.display_name="renamed".into();
 let g=stage(&mut s,2,&[row(0),alias,new_alias,replaced,renamed,row(4),row(5)]);
 s.finish_observed_partial_with_selections(&g,"owned partial fixture".into(),1,vec![RebasePlan{cap:cap.clone(),plan:plan()}],generous()).unwrap();let current=s.observed_token(1).unwrap().unwrap();
 let page=s.observed_sorted(&current,plan()).unwrap();let ids=page.entries.iter().map(|e|e.location).collect::<Vec<_>>();let marked=s.selection_membership_observed(&cap,&current,plan(),ids).unwrap();
 let mut names=page.entries.into_iter().filter(|e|marked.contains(&e.location)).map(|e|e.display_name).collect::<Vec<_>>();names.sort();assert_eq!(names,vec!["old-alias","row-00000","row-00004"]);
 assert_eq!(cap.count(),6,"page lookup must not mutate retained selection or drop missing identities");assert!(s.selection_membership_observed(&cap,&current,plan(),vec![i64::MAX]).unwrap().is_empty(),"unknown row IDs cannot become selected");
}

#[test]
fn rebase_all_sql_omits_rank_but_keeps_exact_identity_path_and_write_family(){
 let order="cq_lower(display_name) COLLATE CQ_NATURAL ASC,cq_lower(display_name) COLLATE CQ_NATURAL,cq_key(path),id";
 let sql=materialize_sql(order,MaterializeKind::Rebase,false);
 assert!(!sql.contains("row_number()"));assert!(!sql.contains("cq_selected("));
 assert!(sql.contains("oc.file_id=c.file_id AND oc.path=p.path"));
 assert!(sql.contains("FROM action_new LIMIT ?4"));assert!(is_materialize_sql(&sql));
 assert!(!is_materialize_sql(&(sql+"; DELETE FROM selection_members")));
 assert!(materialize_sql(order,MaterializeKind::Replace,false).contains("row_number()"));
}
#[test]
fn rebase_fixed_all_skips_sort_and_error_cancel_leave_old_cap_recoverable(){
 let mut s=fixture();let p=publish(&mut s,1,32);let o=s.new_selection_owner().unwrap();let c=select(&mut s,&o,&p,all());let before=members(&mut s,&c);
 let rows=(0..31).map(row).collect::<Vec<_>>();let g=stage(&mut s,2,&rows);
 let mut q=plan();q.located_candidate=Some(Arc::new(|_,_|Err("owned rebase matcher failure".into())));
 let e=s.finish_generation_with_selections(&g,Terminal::Complete,0,vec![RebasePlan{cap:c.clone(),plan:q}],generous()).unwrap_err();assert!(e.to_string().contains("owned rebase matcher failure"));
 assert_eq!(members(&mut s,&c),before);assert_eq!(s.durable_state(1).unwrap().published.unwrap(),p);
 let mut q=plan();q.cancellation=Some(Arc::new(||true));assert!(s.finish_generation_with_selections(&g,Terminal::Complete,0,vec![RebasePlan{cap:c.clone(),plan:q}],generous()).unwrap_err().is_cancelled());
 assert_eq!(members(&mut s,&c),before);assert_eq!(s.db.query_row("SELECT count(*) FROM selection_sets WHERE active=0",[],|r|r.get::<_,i64>(0)).unwrap(),0);
 let mut q=plan();q.natural=Arc::new(|_,_|panic!("fixed identity rebase must not rank"));
 let (_,caps)=s.finish_generation_with_selections(&g,Terminal::Complete,0,vec![RebasePlan{cap:c.clone(),plan:q}],generous()).unwrap();
 assert_eq!(caps.len(),1);assert_eq!(caps[0].count(),31);assert_eq!(members(&mut s,&caps[0]),before[..31]);assert!(s.selection_summary(&c,None).is_err());
}
