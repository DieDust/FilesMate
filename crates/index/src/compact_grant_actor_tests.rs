//! Real SourceSession/Actor fixtures; only A grant methods invoked, original product replies remain SQL.
use super::*;
use filesmate_compact_index_slice::sorted_query::{Selector,ResolveBudget};
use crate::compact_durable_publisher::{Publisher,generation_grant::{Availability,DisplayAdmission}};
use crate::compact_generation_projection::ProjectionBudgets;
fn granted<T>(v:Availability<T>)->T{match v{Availability::Ready(x)=>x,_=>panic!("grant not ready")}}
fn admitted<T>(actor:&mut Actor,panel:Cancel,f:impl FnOnce(&mut Publisher,&DisplayAdmission<'_>)->T)->T{
 let cap=actor.session.capability().expect("actual source capability");let identity=cap.identity_stamp();let state=actor.state.clone();
 actor.session.with_source(&cap,|source,cancel|{let a=DisplayAdmission::new(identity,cancel.clone(),source.cache_guard.cancel.clone(),panel,&state);Ok(f(&mut source.publisher,&a))}).unwrap()
}
#[test]fn grant_actor_real_admission_sql_page_selection_and_shared_owner(){
 let(f,mut a,rx,v)=ready("grant-actor-page",7);let v=select(&mut a,&rx,&v,SelectionCommand::All);let p=a.panels.remove(&ticket().session).unwrap();
 let actual=a.resolve_members(&p,Selector::Ordinals{start:0,end:7},MAX_PAGE,false).unwrap();let ids=actual.entries.iter().map(|e|e.id.0).collect::<Vec<_>>();let selected=a.selected_page_ids(&p,ids.clone()).unwrap();
 admitted(&mut a,p.cancel.clone(),|pubr,g|{
  granted(pubr.try_prepare_display_grant(g,ProjectionBudgets::default()).unwrap());let seal=pubr.grant_test_snapshot().unwrap();let token=pubr.token().unwrap();
  let page=granted(pubr.read_grant_ordinals(g,&token,&p.request,0,7,ResolveBudget{max_entries:MAX_PAGE,max_bytes:8*1024*1024}).unwrap());assert_eq!(page.total,actual.total);assert_eq!(page.ids,ids);assert_eq!(page.entries,actual.entries.iter().map(|e|e.entry.clone()).collect::<Vec<_>>());let mut members=selected.clone();let mut expected=page.ids.clone();assert_eq!(members.len(),expected.len());members.sort_unstable();expected.sort_unstable();assert!(members.windows(2).all(|w|w[0]!=w[1]));assert_eq!(members,expected);
  // Repeated preparation of this same panel preserves its generation seal.
  granted(pubr.try_prepare_display_grant(g,ProjectionBudgets::default()).unwrap());assert!(seal.is_current());
 });a.panels.insert(ticket().session,p);let sql_rows=rows(&mut a,&rx,&v);assert_eq!(sql_rows.len(),7);assert!(sql_rows.iter().all(|r|r.selected));
 let second=Ticket{session:ticket().session+1,..ticket()};let(reply,rx2)=mpsc::sync_channel(RESPONSE_QUEUE);
 a.command(Command::Search{ticket:second,path:f.root.path.clone(),expected:Some(f.root.id),scope:Scope::Subtree,options:ViewOptions{query:Some(String::new()),..Default::default()},query_generation:18,cancel:Cancel::default(),reply});
 a.publish_views();let _=view(&rx2,|s|matches!(s,LoadState::Complete|LoadState::Empty));assert_eq!(a.panels.len(),2);
 let first_cancel=a.panels.get(&ticket().session).unwrap().cancel.clone();let second_panel=a.panels.get(&second.session).unwrap();let second_cancel=second_panel.cancel.clone();let request=second_panel.request.clone();
 let shared=admitted(&mut a,first_cancel.clone(),|p,g|{granted(p.try_prepare_display_grant(g,ProjectionBudgets::default()).unwrap());p.grant_test_snapshot().unwrap()});
 admitted(&mut a,second_cancel.clone(),|p,g|{granted(p.try_prepare_display_grant(g,ProjectionBudgets::default()).unwrap());assert!(shared.is_current());});
 first_cancel.cancel();assert!(!second_cancel.is_cancelled());
 admitted(&mut a,first_cancel,|p,g|{let t=p.token().unwrap();assert!(matches!(p.read_grant_page(g,&t,&request),Err(PushedQueryFailure::Cancelled)));});
 admitted(&mut a,second_cancel,|p,g|{let t=p.token().unwrap();let page=granted(p.read_grant_page(g,&t,&request).unwrap());assert_eq!(page.total,7);assert_eq!(page.entries.len(),7);assert!(shared.is_current());});
}
#[test]fn grant_actor_source_cache_common_pause_revoke_before_actual_release_ack(){
 for turn in 0..3{
  let(f,mut a,_rx,_v)=ready(&format!("grant-pause-{turn}"),3);
  let seal=admitted(&mut a,Cancel::default(),|p,g|{granted(p.try_prepare_display_grant(g,ProjectionBudgets::default()).unwrap());p.grant_test_snapshot().unwrap()});
  let before_epoch=a.epoch;let before_token=admitted(&mut a,Cancel::default(),|p,_|p.token().unwrap());
  f.gate.store(true,Ordering::Release);
  let path=match turn{0=>f.root.path.clone(),1=>f.base.join("cache"),_=>f.base.clone()};let(tx,out)=mpsc::sync_channel(1);let pauser=thread::spawn(move||{let _=tx.send(file_reads().pause(&[path],&Cancel::default()));});let deadline=Instant::now()+Duration::from_secs(10);
  let pause=loop{a.release_and_resume();match out.try_recv(){Ok(r)=>break r.unwrap(),Err(mpsc::TryRecvError::Empty)=>{},Err(e)=>panic!("pause result {e}")}assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(2));};pauser.join().unwrap();assert!(a.session.is_released());assert!(!seal.is_current(),"release ACK must never retain live grant");drop(pause);
  // The pause is the actual public file_reads interlock path, not manual build_paused.
  // One synchronous resume returns before maintenance allows any new scan.
  a.rescan_after=Instant::now();a.maintenance_after=Instant::now();a.release_and_resume();
  assert!(!a.session.is_released());assert_eq!(a.epoch,before_epoch);assert!(!a.scan_active);assert!(!a.maintenance_ready);
  assert!(!matches!(a.state,LoadState::Complete|LoadState::Empty));
  admitted(&mut a,Cancel::default(),|p,g|{assert_eq!(p.token(),Some(before_token));assert!(matches!(p.try_prepare_display_grant(g,ProjectionBudgets::default()).unwrap(),Availability::NotReady));});
  f.gate.store(false,Ordering::Release);
 }
}
#[test]fn grant_actor_partial_and_post_query_panel_cancel_never_return_success(){
 let(_f,mut a,_rx,_v)=ready("grant-partial",3);let seal=admitted(&mut a,Cancel::default(),|p,g|{granted(p.try_prepare_display_grant(g,ProjectionBudgets::default()).unwrap());p.grant_test_snapshot().unwrap()});a.ordinary_change();assert!(matches!(a.state,LoadState::Partial(_)));assert!(!seal.is_current());
 let(_f,mut a,_rx,_v)=ready("grant-post-cancel",3);let request=a.panels.get(&ticket().session).unwrap().request.clone();let panel=Cancel::default();let fire=panel.clone();
 admitted(&mut a,panel,|p,g|{granted(p.try_prepare_display_grant(g,ProjectionBudgets::default()).unwrap());let token=p.token().unwrap();p.grant_test_before_return(Box::new(move||fire.cancel()));assert!(matches!(p.read_grant_page(g,&token,&request),Err(PushedQueryFailure::Cancelled)));});
}
#[test]fn grant_actor_cold_recovered_old_complete_is_not_new_admission(){
 let(f,mut a,_rx,_v)=ready("grant-cold",3);let old=admitted(&mut a,Cancel::default(),|p,g|{granted(p.try_prepare_display_grant(g,ProjectionBudgets::default()).unwrap());p.grant_test_snapshot().unwrap()});
 let before_epoch=a.epoch;let before_token=admitted(&mut a,Cancel::default(),|p,_|p.token().unwrap());
 // Deliberate internal-state boundary fixture; public CancelBuild already sets Cancelled.
 a.build_paused=true;a.session.request_release();pump(&mut a,|a|a.session.is_released());assert!(!old.is_current());
 f.gate.store(true,Ordering::Release);a.build_paused=false;a.requested=Some(Start::Automatic);a.rescan_after=Instant::now();a.maintenance_after=Instant::now();a.release_and_resume();
 assert!(!a.session.is_released());assert_eq!(a.epoch,before_epoch);assert!(!a.scan_active);assert!(!a.maintenance_ready);
 assert!(!matches!(a.state,LoadState::Complete|LoadState::Empty));admitted(&mut a,Cancel::default(),|p,g|{assert_eq!(p.token(),Some(before_token));assert!(matches!(p.try_prepare_display_grant(g,ProjectionBudgets::default()).unwrap(),Availability::NotReady));});
 f.gate.store(false,Ordering::Release);
}

#[test]fn grant_actor_post_query_each_real_cancel_domain_is_checked(){
 for turn in 0..3{
  let(_f,mut actor,_rx,_v)=ready(&format!("grant-post-domain-{turn}"),3);let request=actor.panels.get(&ticket().session).unwrap().request.clone();let cap=actor.session.capability().unwrap();let identity=cap.identity_stamp();let state=actor.state.clone();
  actor.session.with_source(&cap,|s,source|{
   let panel=Cancel::default();let fire=match turn{0=>source.clone(),1=>s.cache_guard.cancel.clone(),_=>panel.clone()};let a=DisplayAdmission::new(identity,source.clone(),s.cache_guard.cancel.clone(),panel,&state);
   granted(s.publisher.try_prepare_display_grant(&a,ProjectionBudgets::default()).unwrap());let seal=s.publisher.grant_test_snapshot().unwrap();let token=s.publisher.token().unwrap();s.publisher.grant_test_before_return(Box::new(move||fire.cancel()));
   assert!(matches!(s.publisher.read_grant_page(&a,&token,&request),Err(PushedQueryFailure::Cancelled)));if turn<2{assert!(!seal.is_current());}Ok(())
  }).unwrap();
 }
}
