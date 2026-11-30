//! Real guarded Publisher tests. Source stamps here are synthetic; Actor tests separately use actual admission.
use super::*;
use crate::compact_durable_publisher::generation_grant::{Availability,DisplayAdmission};
use crate::compact_generation_projection::ProjectionBudgets;
use crate::compact_read_session::SessionIdentity;
use filesmate_compact_index_slice::sorted_query::{Cancellation,Selector,ResolveBudget,SymbolicSelection};
use filesmate_compact_index_slice::selection::SelectionAction;
fn no_cancel()->Cancellation{Arc::new(||false)}
fn admission(state:&LoadState)->DisplayAdmission<'_>{DisplayAdmission::new(SessionIdentity::new_for_test(),Cancel::default(),Cancel::default(),Cancel::default(),state)}
fn ready<T>(x:Availability<T>)->T{match x{Availability::Ready(x)=>x,_=>panic!("expected granted result")}}
fn publish_many(f:&Fixture,p:&mut Publisher)->PublishedToken{
 p.begin(1,Start::ExplicitRebuild,Mode::Normal).unwrap();
 let mut e=vec![f.entry("目录",1000,true),f.entry("hidden",1001,true)];e[1].details.attributes=Some(18);
 for n in 0..130{e.push(f.entry(&format!("目录\\file{n}.txt"),n+1,false))}
 e.push(f.entry("alias.txt",1,false));e.push(f.entry("hidden\\隐.txt",2000,false));
 for (batch,v) in e.chunks(64).enumerate(){let outcome=p.accept(f.batch(1,v.to_vec()));assert_eq!(outcome,Outcome::Staged,"batch={batch} rows={} state={:?} closed={} last_epoch={}",v.len(),p.state(),p.closed(),p.last_epoch());}
 assert_eq!(p.accept(f.end(1,LoadState::Complete,0)),Outcome::Published);p.token().unwrap()
}
#[test]fn grant_real_store_page_ordinals_hardlinks_and_selection_preserve_generation(){
 let f=Fixture::new("grant-matrix");let mut p=f.publisher();let t=publish_many(&f,&mut p);let state=LoadState::Complete;let a=admission(&state);
 ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let seal=p.grant_test_snapshot().unwrap();
 let token=p.session_token().unwrap().unwrap();let q=f.request();
 p.mutate_selection_session(42,&token,&q,SymbolicSelection{default_selected:true,..Default::default()},SelectionAction::Replace,no_cancel()).unwrap();assert!(seal.is_current());
 for sort in [fm_query::ordering::SortColumn::Name,fm_query::ordering::SortColumn::Size,fm_query::ordering::SortColumn::Modified]{for hidden in [true,false]{
  let mut q=f.request();q.sort.column=sort;q.show_hidden=hidden;q.limit=17;
  let total=p.query_pushed_cancellable(&t,&q,no_cancel()).unwrap().total;
  for offset in [0,17,total.saturating_sub(1),total,total+1]{
   q.offset=offset;let sql=p.query_pushed_cancellable(&t,&q,no_cancel()).unwrap();let hot=ready(p.read_grant_page(&a,&t,&q).unwrap());assert_eq!(hot,sql);
   let start=offset.min(total);let end=(offset+17).min(total);let budget=ResolveBudget{max_entries:MAX_PAGE,max_bytes:8*1024*1024};
   let rows=p.resolve_session(&token,&q,Selector::Ordinals{start,end},budget.clone(),no_cancel(),false).unwrap();let page=ready(p.read_grant_ordinals(&a,&t,&q,start,end,budget).unwrap());
   assert_eq!(page.total,rows.total);assert_eq!(page.ids,rows.entries.iter().map(|e|e.id.0).collect::<Vec<_>>());assert_eq!(page.entries,rows.entries.iter().map(|e|e.entry.clone()).collect::<Vec<_>>());assert!(rows.entries.iter().enumerate().all(|(i,e)|e.ordinal==start+i));
   let mut members=p.selected_membership(42,&token,&q,page.ids.clone(),no_cancel()).unwrap();let mut expected=page.ids.clone();assert_eq!(members.len(),expected.len());members.sort_unstable();expected.sort_unstable();assert!(members.windows(2).all(|w|w[0]!=w[1]));assert_eq!(members,expected);assert!(seal.is_current());
  }
 }}
 p.drop_selection_session(42).unwrap();assert!(seal.is_current());
}
#[test]fn grant_begin_partial_cancel_gc_and_direct_guard_error_revoke(){
 let f=Fixture::new("grant-revoke");let mut p=f.publisher();let t=f.publish_one(&mut p,1,"a.txt");let state=LoadState::Complete;let a=admission(&state);
 ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let old=p.grant_test_snapshot().unwrap();
 p.cancel_current();assert!(!old.is_current());assert!(p.read_grant_page(&a,&t,&f.request()).is_err());
 ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let old=p.grant_test_snapshot().unwrap();let _=p.maintenance_step(||false);assert!(!old.is_current());
 ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let old=p.grant_test_snapshot().unwrap();p.begin(2,Start::Automatic,Mode::Normal).unwrap();assert!(!old.is_current());assert!(matches!(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap(),Availability::NotReady));
 assert_eq!(p.accept(f.end(2,LoadState::Partial("incomplete".into()),1)),Outcome::Deferred);assert!(matches!(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap(),Availability::NotReady));
 f.publish_one(&mut p,3,"next.txt");ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let old=p.grant_test_snapshot().unwrap();
 use std::os::windows::fs::OpenOptionsExt;
 let writer=std::fs::OpenOptions::new().access_mode(0x40000000).share_mode(7).custom_flags(0x02000000).open(&f.root.file.path).unwrap();
 assert!(p.query_pushed_cancellable(&p.token().unwrap(),&f.request(),no_cancel()).is_err());assert!(!old.is_current());drop(writer);
}
#[test]fn grant_close_reopen_same_generation_has_no_old_owner_eligibility(){
 let f=Fixture::new("grant-reopen");let mut p=f.publisher();let t=f.publish_one(&mut p,1,"a.txt");let state=LoadState::Complete;let a=admission(&state);ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let old=p.grant_test_snapshot().unwrap();
 let(receipt,_)=p.close_with_live_selection().unwrap();assert!(!old.is_current());
 let store=OwnedStore::recover(receipt,DiskLimits{capacity:crate::capacity_runtime::compact::Capacity::Explicit(512*1024*1024),max_batch_bytes:1024*1024}).unwrap();let mut p=Publisher::new(store,1,f.scope.clone(),f.root.clone(),f.store.exclusions.clone(),Budgets::default()).unwrap();assert_eq!(p.token(),Some(t.clone()));
 assert!(matches!(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap(),Availability::NotReady));assert!(!old.is_current());
 f.publish_one(&mut p,2,"new.txt");ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());assert!(p.read_grant_page(&a,&t,&f.request()).is_err());
}
#[test]fn grant_terminal_failure_wins_cancel_and_nonce_exhaustion_never_reissues(){
 let f=Fixture::new("grant-terminal");let mut p=f.publisher();let t=f.publish_one(&mut p,1,"a.txt");let state=LoadState::Complete;let a=admission(&state);ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let old=p.grant_test_snapshot().unwrap();
 p.store.stop_for_read_test();let c=Cancel::default();c.cancel();let cancelled=DisplayAdmission::new(SessionIdentity::new_for_test(),c,Cancel::default(),Cancel::default(),&state);
 assert!(matches!(p.read_grant_page(&cancelled,&t,&f.request()),Err(PushedQueryFailure::Failure(_))));assert!(!old.is_current());assert!(p.closed());
 let f=Fixture::new("grant-exhaustion");let mut p=f.publisher();f.publish_one(&mut p,1,"a.txt");p.grant_test_force_nonce(u64::MAX);assert!(matches!(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap(),Availability::NotReady));assert!(matches!(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap(),Availability::NotReady));
}
#[test]fn grant_export_interleaving_and_typed_budget_unsupported_preserve_errors(){
 let f=Fixture::new("grant-export");let mut p=f.publisher();let t=publish_many(&f,&mut p);let state=LoadState::Complete;let a=admission(&state);
 let mut b=ProjectionBudgets::default();b.max_rows=2;assert!(matches!(p.try_prepare_display_grant(&a,b).unwrap(),Availability::BudgetDeclined));
 assert!(p.grant_test_prepare_between(&a,ProjectionBudgets::default(),|p,n|{if n==1{p.revoke_display_grant();}}).is_err());
 ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let held=p.grant_test_snapshot().unwrap();
 for small in [ProjectionBudgets{max_rows:0,max_bytes:0,max_ordered_rows:0,max_ordered_bytes:0},ProjectionBudgets{max_rows:1,..ProjectionBudgets::default()}]{assert!(matches!(p.try_prepare_display_grant(&a,small).unwrap(),Availability::BudgetDeclined));assert!(held.is_current());}
 ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let mut q=f.request();q.sort.column=fm_query::ordering::SortColumn::Created;assert!(matches!(p.read_grant_page(&a,&t,&q).unwrap(),Availability::Unsupported));
 let foreign=admission(&state);assert!(p.read_grant_page(&foreign,&t,&f.request()).is_err());
 // Permission/revocation cannot be converted into unsupported fallback.
 assert!(p.read_grant_page(&a,&t,&q).is_err());
}
#[test]fn grant_real_empty_published_generation_can_issue(){
 let f=Fixture::new("grant-empty");let mut p=f.publisher();p.begin(1,Start::ExplicitRebuild,Mode::Normal).unwrap();assert_eq!(p.accept(f.end(1,LoadState::Empty,0)),Outcome::Published);let state=LoadState::Empty;let a=admission(&state);ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let q=ready(p.read_grant_page(&a,&p.token().unwrap(),&f.request()).unwrap());assert_eq!(q.total,0);assert!(q.ids.is_empty()&&q.entries.is_empty());
}

#[test]fn grant_export_actual_publication_change_and_terminal_stop_reject_issue(){
 for terminal in [false,true]{
  let f=Fixture::new(if terminal{"grant-export-stop"}else{"grant-export-publish"});let mut p=f.publisher();publish_many(&f,&mut p);let state=LoadState::Complete;let a=admission(&state);
  let r=p.grant_test_prepare_between(&a,ProjectionBudgets::default(),|p,n|{if n==1{if terminal{p.store.stop_for_read_test()}else{f.publish_one(p,2,"replacement.txt");}}});
  assert!(matches!(r,Err(PushedQueryFailure::Failure(_))));if terminal{assert!(p.closed());assert!(matches!(p.state(),LoadState::Failed(_)));}
 }
}

#[test]fn grant_actual_maintenance_not_started_preserves_publication_but_revokes(){
 let f=Fixture::new("grant-gc-notstarted");let mut p=f.publisher();f.publish_one(&mut p,1,"old.txt");let token=f.publish_one(&mut p,2,"new.txt");
 let state=LoadState::Complete;let a=admission(&state);let before=p.query_pushed_cancellable(&token,&f.request(),no_cancel()).unwrap();
 ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let seal=p.grant_test_snapshot().unwrap();let fault=p.maintenance_test_available(0);
 assert!(matches!(p.maintenance_step(||false),Err(MaintenanceFailure::NotStarted(_))));assert!(!seal.is_current());assert!(!p.closed());assert_eq!(p.token(),Some(token.clone()));drop(fault);
 let after=p.query_pushed_cancellable(&token,&f.request(),no_cancel()).unwrap();assert_eq!(before,after);
}
