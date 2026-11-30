//! S13 B Publisher tests: real guarded store, synthetic source identity only.
//! Actor tests separately prove admission. Nothing here is a performance claim.
use super::*;
use crate::compact_durable_publisher::generation_grant::{Availability,DisplayAdmission};
use crate::compact_generation_projection::ProjectionBudgets;
use crate::compact_read_session::SessionIdentity;
use filesmate_compact_index_slice::sorted_query::{Cancellation,SymbolicSelection};
use filesmate_compact_index_slice::selection::SelectionAction;
fn nc()->Cancellation{Arc::new(||false)}
fn ready<T>(v:Availability<T>)->T{match v{Availability::Ready(x)=>x,_=>panic!("expected Ready")}}
fn admit<'a>(s:&'a LoadState,id:&SessionIdentity,panel:Cancel)->DisplayAdmission<'a>{DisplayAdmission::new(id.clone(),Cancel::default(),Cancel::default(),panel,s)}

#[test]fn grant_b_hot_prepare_no_current_sql_and_fence_request_binding(){
 let f=Fixture::new("s13-hot-prepare");let mut p=f.publisher();let t=f.publish_one(&mut p,1,"a.txt");let q=f.request();let qt=p.session_token().unwrap().unwrap();let state=LoadState::Complete;let id=SessionIdentity::new_for_test();let a=admit(&state,&id,Cancel::default());
 ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let calls=p.grant_test_current_sql_calls();assert!(calls>0);
 let sql=p.query_pushed_cancellable(&t,&q,nc()).unwrap();
 for _ in 0..3{ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let hot=ready(p.read_grant_page(&a,&t,&q).unwrap());assert_eq!(hot,sql);let fence=p.grant_result_fence(&a,&t,&q).unwrap();p.validate_grant_result(&a,&qt,&q,&fence).unwrap();}
 assert_eq!(p.grant_test_current_sql_calls(),calls,"reuse must not call issuance current-state SQL");
 let fence=p.grant_result_fence(&a,&t,&q).unwrap();let mut other=q.clone();other.offset+=1;assert!(p.validate_grant_result(&a,&qt,&other,&fence).is_err());assert!(fence.check_cancelled_or_revoked().is_err());
}
#[test]fn grant_b_panel_cancel_does_not_revoke_other_panel_generation(){
 let f=Fixture::new("s13-panel-cancel");let mut p=f.publisher();let t=f.publish_one(&mut p,1,"a.txt");let q=f.request();let qt=p.session_token().unwrap().unwrap();let state=LoadState::Complete;let id=SessionIdentity::new_for_test();let cancel=Cancel::default();let a=admit(&state,&id,cancel.clone());
 ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let snapshot=p.grant_test_snapshot().unwrap();let fence=p.grant_result_fence(&a,&t,&q).unwrap();cancel.cancel();
 assert!(matches!(p.validate_grant_result(&a,&qt,&q,&fence),Err(PushedQueryFailure::Cancelled)));assert!(snapshot.is_current());
 let b=admit(&state,&id,Cancel::default());ready(p.try_prepare_display_grant(&b,ProjectionBudgets::default()).unwrap());let fence2=p.grant_result_fence(&b,&t,&q).unwrap();p.validate_grant_result(&b,&qt,&q,&fence2).unwrap();assert!(snapshot.is_current());
 assert!(matches!(p.validate_grant_result(&b,&qt,&q,&fence),Err(PushedQueryFailure::Cancelled)));assert!(snapshot.is_current());
}
#[test]fn grant_b_foreign_query_owner_and_revoked_pending_fence_are_errors(){
 let f=Fixture::new("s13-foreign-a");let mut p=f.publisher();let t=f.publish_one(&mut p,1,"a.txt");let q=f.request();let qt=p.session_token().unwrap().unwrap();let state=LoadState::Complete;let id=SessionIdentity::new_for_test();let a=admit(&state,&id,Cancel::default());
 ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let fence=p.grant_result_fence(&a,&t,&q).unwrap();
 let g=Fixture::new("s13-foreign-b");let mut other=g.publisher();g.publish_one(&mut other,1,"b.txt");let foreign=other.session_token().unwrap().unwrap();assert!(p.grant_published_token(&a,&foreign).is_err());assert!(p.validate_grant_result(&a,&qt,&q,&fence).is_err());
 ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let fence=p.grant_result_fence(&a,&t,&q).unwrap();p.begin(2,Start::Automatic,Mode::Normal).unwrap();assert!(p.validate_grant_result(&a,&qt,&q,&fence).is_err());
}
#[test]fn grant_b_real_observed_seal_stays_sql_only(){
 let f=Fixture::new("s13-observed");let mut p=f.publisher();p.begin(1,Start::ExplicitRebuild,Mode::Normal).unwrap();assert_eq!(p.accept(f.batch(1,vec![f.entry("seen.txt",1,false)])),Outcome::Staged);
 // Seal through the real guarded Store API, not an invented token/kind. This
 // deliberately tests the bridge rather than fabricating Actor EOF readiness.
 let cap=p.stage.as_ref().unwrap().cap.clone();let state=p.store.finish_observed_partial(&cap,"owned observed test".into(),1).unwrap();assert_eq!(state.state,State::Partial);assert!(state.published.is_none());
 let observed=p.store.observed_token(1).unwrap().unwrap();let page=p.store.observed_page(&observed,0,10).unwrap();assert_eq!(page.entries.len(),1);
 let token=p.session_token().unwrap().unwrap();let display_state=LoadState::Partial("observed".into());let identity=SessionIdentity::new_for_test();let a=admit(&display_state,&identity,Cancel::default());assert!(matches!(p.grant_published_token(&a,&token).unwrap(),Availability::Unsupported));
 let members=p.resolve_session(&token,&f.request(),core::sorted_query::Selector::Ordinals{start:0,end:1},core::sorted_query::ResolveBudget{max_entries:1,max_bytes:65536},nc(),false).unwrap();assert_eq!(members.total,1);assert_eq!(members.entries.len(),1);
}
#[test]fn grant_b_native_commit_unknown_revokes_pending_without_synthetic_stop(){
 use crate::capacity_vfs::faults;
 let f=Fixture::new("s13-native-unknown");let mut p=f.publisher();let t=f.publish_one(&mut p,1,"a.txt");let q=f.request();let qt=p.session_token().unwrap().unwrap();let state=LoadState::Complete;let id=SessionIdentity::new_for_test();let a=admit(&state,&id,Cancel::default());
 ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let fence=p.grant_result_fence(&a,&t,&q).unwrap();let held=p.grant_test_snapshot().unwrap();
 let owner=p.store.new_selection_owner().unwrap();let panel=[73;16];let selection=SymbolicSelection{default_selected:true,..Default::default()};let plan=||crate::compact_contract_adapter::pushed_plan(&q,&f.root.file.path,f.root.file.id.volume).unwrap();
 let budget=p.store.estimate_mutation_published_selection(&owner,panel,None,&t,plan(),selection.clone(),SelectionAction::Replace).unwrap();let target=p.store.path().join("compact-r6.sqlite-wal");
 let fault=faults::arm(faults::FaultSpec{owned_root:p.store.path().to_path_buf(),target:target.clone(),point:faults::Point::SyncBefore,phase:crate::guarded_sql::IoPhase::Commit,nth:1}).unwrap();
 let error=p.store.mutate_published_selection(&owner,panel,None,&t,plan(),selection,SelectionAction::Replace,budget).unwrap_err();
 match &error{Failure::Core(core::Error::Transaction(tx))=>{assert_eq!(tx.phase,core::TransactionPhase::Commit);assert_eq!(tx.end,core::TransactionEnd::Unknown);let native=tx.native.as_ref().unwrap();assert_eq!(native.phase,crate::guarded_sql::Phase::Commit);assert_eq!(native.end,crate::guarded_sql::End::Unknown);assert_eq!(native.extended_code,Some(rusqlite::ffi::SQLITE_IOERR_FSYNC));},other=>panic!("not actual native Unknown: {other:?}")}
 let receipt=fault.receipt();assert_eq!(receipt.injected_errors,1);assert_eq!(receipt.selected_calls,1);assert_eq!(receipt.actual_path,Some(target.canonicalize().unwrap()));assert_eq!(receipt.returned_code,Some(rusqlite::ffi::SQLITE_IOERR_FSYNC));assert!(!receipt.delegate_called);assert!(p.store.stopped());
 // Route the actual returned Failure through the same Publisher terminal mapper.
 let mapped=p.pushed_query_failure(error);assert!(matches!(mapped,PushedQueryFailure::Failure(_)));assert!(p.closed());
 assert!(p.validate_grant_result(&a,&qt,&q,&fence).is_err());assert!(!held.is_current());assert!(p.read_grant_page(&a,&t,&q).is_err());
 assert_eq!(serde_json::to_value(fault.receipt()).unwrap(),serde_json::to_value(receipt).unwrap(),"terminal hot reads must not revisit native IO");
}
#[test]fn grant_b_real_root_rename_and_replacement_reject_pending_result(){
 let f=Fixture::new("s13-root-replace");let root_path=f.root.file.path.join("source");std::fs::create_dir(&root_path).unwrap();let root=f.scope.authorize(&root_path).unwrap().inspect(&root_path).unwrap();
 let owned=OwnedStore::create(f.root.file.path.parent().unwrap(),OsStr::new("s13-root-replace-durable"),DiskLimits{capacity:crate::capacity_runtime::compact::Capacity::Explicit(512*1024*1024),max_batch_bytes:1024*1024}).unwrap();
 let mut p=Publisher::new(owned,1,f.scope.clone(),root.clone(),f.store.exclusions.clone(),Budgets::default()).unwrap();p.begin(1,Start::ExplicitRebuild,Mode::Normal).unwrap();assert_eq!(p.accept(Scan::End{root:root_path.clone(),epoch:1,state:LoadState::Empty,issues:0}),Outcome::Published);
 let t=p.token().unwrap();let qt=p.session_token().unwrap().unwrap();let mut q=f.request();q.directory=root_path.clone();let state=LoadState::Empty;let id=SessionIdentity::new_for_test();let a=admit(&state,&id,Cancel::default());ready(p.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let fence=p.grant_result_fence(&a,&t,&q).unwrap();
 let moved=f.root.file.path.join("source-retained");std::fs::rename(&root_path,&moved).unwrap();std::fs::create_dir(&root_path).unwrap();let replacement=f.scope.authorize(&root_path).unwrap().inspect(&root_path).unwrap();assert_ne!(replacement.file.id,root.file.id);
 assert!(p.validate_grant_result(&a,&qt,&q,&fence).is_err());assert!(fence.check_cancelled_or_revoked().is_err());assert!(moved.is_dir()&&root_path.is_dir());
}
