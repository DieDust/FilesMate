// Real OwnedStore/VFS admission characterization, not physical >512MiB data or native enumeration.
use super::*;
use crate::capacity_runtime::compact::Capacity;
use std::time::{Duration,Instant};
fn complete_rows(store:&mut OwnedStore,token:&PublishedToken)->Vec<Entry>{
 let mut after=0;let mut entries=Vec::new();loop{let page=store.published_page(token,after,128).unwrap();assert_eq!(page.token,token.token);entries.extend(page.entries);if page.done{return entries}assert!(page.after_id>after);after=page.after_id;}
}
fn build(store:&mut OwnedStore,epoch:i64,end:Instant)->core::durable::GenerationToken{
 let mut cap=store.begin_generation(LOGICAL,epoch,metadata(true,0),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();
 for first in (0..5000u64).step_by(128){assert!(Instant::now()<end,"capacity fixture cooperative deadline; outer Job remains required");let rows=(first..(first+128).min(5000)).map(|n|input(&format!("same-{n:05}.txt"),n+100)).collect::<Vec<_>>();cap=store.append_generation(&cap,&rows).unwrap();}cap
}
#[test]
fn guarded_gc_128_explicit_cap_not_started_vs_automatic_selection_recovery(){
 let end=Instant::now()+Duration::from_secs(180);
 for automatic in [false,true]{
  let root=fixture(if automatic{"gc-auto-5000"}else{"gc-explicit-5000"});
  use crate::capacity_space::{Sampler,windows::WindowsSampler};let mut sampler=WindowsSampler;let binding=sampler.bind(&root).unwrap();
  assert!(sampler.available(&binding.volume).unwrap()>=2*1024*1024*1024,"requires real >=2GiB available for conservative admission, not a bypass");
  let limits=Limits{capacity:if automatic{Capacity::Automatic}else{Capacity::Explicit(512*1024*1024)},max_batch_bytes:1024*1024};
  let mut store=OwnedStore::create(&root,OsStr::new("owned"),limits).unwrap();
  store.register_namespace(LOGICAL,Namespace{anchor:anchor(&root),volume:0x1020304050607080,file_id:[0x53;16]}).unwrap();
  let first=build(&mut store,OLD_EPOCH,end);let old=store.finish_generation(&first,Terminal::Complete,0).unwrap().published.unwrap();
  let second=build(&mut store,NEW_EPOCH,end);let current=store.finish_generation(&second,Terminal::Complete,0).unwrap().published.unwrap();
  let owner=store.new_selection_owner().unwrap();
  let selection_budget=store.estimate_mutation_published_selection(&owner,[17;16],None,&current,plan(),selected(true),SelectionAction::Replace).unwrap();
  let selected_cap=store.mutate_published_selection(&owner,[17;16],None,&current,plan(),selected(true),SelectionAction::Replace,selection_budget).unwrap();
  assert_eq!(selected_cap.count(),5000);assert_eq!(store.selection_summary(&selected_cap,None).unwrap().files,5000);
  let before=tuple(&mut store);assert_eq!(rows(&before,"selection_sets").len(),1);assert_eq!(rows(&before,"selection_roots").len(),1);assert_eq!(rows(&before,"selection_members").len(),5000);
  let all=complete_rows(&mut store,&current);assert_eq!(all.len(),5000);let ids=all.iter().map(|e|e.location).collect::<Vec<_>>();
  for batch in ids.chunks(128){assert_eq!(store.selection_membership_published(&selected_cap,&current,plan(),batch.to_vec()).unwrap(),batch);}
  let state=store.durable_state(LOGICAL).unwrap();let old_counts=store.counts(old.generation).unwrap();let candidate=store.reclaim_candidate(LOGICAL).unwrap().unwrap();assert_eq!(candidate.generation(),old.generation);
  if !automatic{
   match store.reclaim_step(&candidate,128).unwrap_err(){
    Failure::Core(core::Error::Transaction(f))=>{assert_eq!(f.phase,TransactionPhase::Begin);assert_eq!(f.end,TransactionEnd::NotStarted);let native=f.native.expect("exact guarded BEGIN-admission evidence");assert_eq!(native.phase,crate::guarded_sql::Phase::Admission);assert_eq!(native.end,crate::guarded_sql::End::NotStarted);assert!(native.message.contains("compact file estimate exceeds budget"),"wrong admission cause: {native:?}");},
    other=>panic!("expected exact Begin/NotStarted, not another failure: {other:?}"),
   }
   assert!(!store.stopped());assert_eq!(tuple(&mut store),before);assert_eq!(store.durable_state(LOGICAL).unwrap(),state);assert_eq!(store.counts(old.generation).unwrap(),old_counts);assert_eq!(complete_rows(&mut store,&current),all);assert_eq!(store.selection_summary(&selected_cap,None).unwrap().files,5000);store.check().unwrap();
   println!("GC_CAPACITY explicit=512MiB rows=5000 reclaimed=0 exact_not_started=true");continue
  }
  let mut done=false;for _ in 0..256{assert!(Instant::now()<end,"bounded complete GC deadline");let progress=store.reclaim_step(&candidate,128).unwrap();assert!(progress.removed<=128);if progress.done{done=true;break}assert!(progress.removed>0);}assert!(done,"bounded GC never finished");
  assert!(store.reclaim_candidate(LOGICAL).unwrap().is_none());assert_eq!(store.durable_state(LOGICAL).unwrap(),state);assert_eq!(complete_rows(&mut store,&current),all);
  let after=tuple(&mut store);for table in ["selection_sets","selection_roots","selection_members"]{assert_eq!(rows(&after,table),rows(&before,table));}
  let(receipt,transfer)=store.close_with_selection_receipt(&owner).unwrap();let mut store=OwnedStore::recover(receipt,limits).unwrap();assert_eq!(store.limits(),limits);assert_eq!(complete_rows(&mut store,&current),all);assert_eq!(store.durable_state(LOGICAL).unwrap(),state);
  assert!(store.selection_summary(&selected_cap,None).is_err());assert!(!store.stopped());let new_owner=store.new_selection_owner().unwrap();let mut caps=store.consume_selection_transfer(transfer,&new_owner,None).unwrap();assert_eq!(caps.len(),1);let cap=caps.pop().unwrap();assert_eq!(cap.count(),5000);
  let third=build(&mut store,NEW_EPOCH+1,end);let budget=store.estimate_selection_rebase(LOGICAL,third.token(),vec![RebasePlan{cap:cap.clone(),plan:plan()}]).unwrap();let plans=vec![RebasePlan{cap:cap.clone(),plan:plan()}];
  let(state,caps)=store.finish_generation_with_selections(&third,Terminal::Complete,0,plans,budget).unwrap();let published=state.published.unwrap();assert_eq!(caps.len(),1);assert_eq!(caps[0].count(),5000);
  let final_rows=complete_rows(&mut store,&published);assert_eq!(final_rows.len(),5000);
  for (a,b) in all.iter().zip(&final_rows){assert_eq!((a.volume,a.file_id,&a.path,&a.metadata,&a.verification),(b.volume,b.file_id,&b.path,&b.metadata,&b.verification));}
  let final_ids=final_rows.iter().map(|e|e.location).collect::<Vec<_>>();for batch in final_ids.chunks(128){assert_eq!(store.selection_membership_published(&caps[0],&published,plan(),batch.to_vec()).unwrap(),batch);}store.check().unwrap();
  println!("GC_CAPACITY automatic=true rows=5000 bounded_gc=true clean_reopen=true third_generation=true synthetic_entries=true");
 }
}
