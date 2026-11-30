use super::*;
use crate::compact_generation_projection::ProjectionBudgets;
use filesmate_compact_index_slice::{selection::SelectionAction,sorted_query::{Cancellation,SymbolicSelection}};
fn uncancelled()->Cancellation{Arc::new(||false)}
fn publish(f:&Fixture,p:&mut Publisher)->PublishedToken{
 p.begin(1,Start::ExplicitRebuild,Mode::Normal).unwrap();
 let mut entries=vec![f.entry("文件夹",900,true),f.entry("hidden",901,true)];entries[1].details.attributes=Some(18);
 for i in 0..130{entries.push(f.entry(&format!("文件夹\\file{i}.txt"),i+1,false));}
 // Same object, two locations: identity is never the projection slot.
 entries.push(f.entry("alias.txt",1,false));entries.push(f.entry("hidden\\秘密.txt",902,false));entries.push(f.entry("tool.exe",903,false));
 for batch in entries.chunks(64){assert_eq!(p.accept(f.batch(1,batch.to_vec())),Outcome::Staged)}
 assert_eq!(p.accept(f.end(1,LoadState::Complete,0)),Outcome::Published);p.token().unwrap()
}
#[test]fn shadow_guarded_complete_pages_ordinals_hardlinks_filters_and_selection(){
 use fm_query::ordering::SortColumn;
 let f=Fixture::new("s10-matrix");let mut p=f.publisher();let t=publish(&f,&mut p);
 let mut shadow=p.export_shadow(&t,ProjectionBudgets::default(),uncancelled()).unwrap();let token=p.session_token().unwrap().unwrap();
 let request=f.request();p.mutate_selection_session(910,&token,&request,SymbolicSelection{default_selected:true,..Default::default()},SelectionAction::Replace,uncancelled()).unwrap();
 for scope in [Scope::Subtree,Scope::Directory]{for column in [SortColumn::Name,SortColumn::Size,SortColumn::Modified]{for descending in [false,true]{for show_hidden in [false,true]{
  let mut r=f.request();r.scope=scope;r.sort=SearchSort{column,descending};r.show_hidden=show_hidden;r.include_executables=false;r.limit=17;
  let total=p.compare_shadow(&mut shadow,&r,910,uncancelled()).unwrap().sql.total;
  for offset in (0..total).step_by(17).chain([total,total+1]){r.offset=offset;let c=p.compare_shadow(&mut shadow,&r,910,uncancelled()).unwrap();assert_eq!(c.sql.total,total);assert!(c.selected_ids.iter().all(|id|c.sql.ids.contains(id)));}
 }}}}
 let mut r=f.request();r.filter="FILE2".into();r.hidden=vec![f.entry("alias.txt",1,false).file.id];assert!(p.compare_shadow(&mut shadow,&r,910,uncancelled()).is_ok());
}
#[test]fn shadow_export_budget_cancel_and_cross_batch_publication_never_succeed(){
 let f=Fixture::new("s10-export-negative");let mut p=f.publisher();let t=publish(&f,&mut p);
 let mut budget=ProjectionBudgets::default();budget.max_rows=2;assert!(p.export_shadow(&t,budget,uncancelled()).is_err());
 let mut budget=ProjectionBudgets::default();budget.max_bytes=1;assert!(p.export_shadow(&t,budget,uncancelled()).is_err());
 assert!(matches!(p.export_shadow(&t,ProjectionBudgets::default(),Arc::new(||true)),Err(PushedQueryFailure::Cancelled)));
 let flag=Arc::new(std::sync::atomic::AtomicBool::new(false));let c=flag.clone();let cancel:Cancellation=Arc::new(move||c.load(std::sync::atomic::Ordering::Relaxed));
 assert!(matches!(p.export_shadow_inner(&t,ProjectionBudgets::default(),cancel,|_,n|{if n==1{flag.store(true,std::sync::atomic::Ordering::Relaxed)}}),Err(PushedQueryFailure::Cancelled)));
 let result=p.export_shadow_inner(&t,ProjectionBudgets::default(),uncancelled(),|p,n|{if n==1{f.publish_one(p,2,"replacement.txt");}});
 assert!(result.is_err());assert_ne!(p.token().unwrap(),t);
}
#[test]fn shadow_foreign_owner_old_token_and_stopped_owner_are_not_cache_misses(){
 let f=Fixture::new("s10-owner");let mut p=f.publisher();let t=publish(&f,&mut p);let mut shadow=p.export_shadow(&t,ProjectionBudgets::default(),uncancelled()).unwrap();
 let other=Fixture::new("s10-other");let mut q=other.publisher();other.publish_one(&mut q,1,"other.txt");assert!(q.compare_shadow(&mut shadow,&other.request(),0,uncancelled()).is_err());
 f.publish_one(&mut p,2,"next.txt");assert!(p.compare_shadow(&mut shadow,&f.request(),0,uncancelled()).is_err());
 p.store.stop_for_read_test();assert!(p.export_shadow(&p.token().unwrap(),ProjectionBudgets::default(),uncancelled()).is_err());assert!(p.closed());
}

#[test]fn shadow_cross_batch_terminal_error_is_not_success_or_cancellation(){
 let f=Fixture::new("s10-between-stop");let mut p=f.publisher();let t=publish(&f,&mut p);
 let result=p.export_shadow_inner(&t,ProjectionBudgets::default(),uncancelled(),|p,n|{if n==1{p.store.stop_for_read_test();}});
 assert!(matches!(result,Err(PushedQueryFailure::Failure(_))));assert!(p.closed());assert!(matches!(p.state(),LoadState::Failed(_)));
 // One-way instance-local terminal injection, not a fabricated native Unknown.
 assert!(p.export_shadow(&t,ProjectionBudgets::default(),uncancelled()).is_err());
}
