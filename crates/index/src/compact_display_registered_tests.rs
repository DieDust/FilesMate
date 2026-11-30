//! Actual registered Owner/admission -> Actor -> source/cache pause -> new owner.
//! Synthetic admission stamps are NOT used. The existing twenty-second pump
//! remains cooperative; no claim of forcibly interruptible native I/O is made.
use super::*;
use crate::compact_durable_publisher::{Publisher,generation_grant::{Availability,DisplayAdmission}};
use crate::compact_generation_projection::ProjectionBudgets;
fn admitted_b<T>(actor:&mut Actor,f:impl FnOnce(&mut Publisher,&DisplayAdmission<'_>)->T)->T{
 let cap=actor.session.capability().expect("real registered source capability");let identity=cap.identity_stamp();let state=actor.state.clone();
 actor.session.with_source(&cap,|source,cancel|{let a=DisplayAdmission::new(identity,cancel.clone(),source.cache_guard.cancel.clone(),Cancel::default(),&state);Ok(f(&mut source.publisher,&a))}).unwrap()
}
fn ready_b<T>(value:Availability<T>)->T{match value{Availability::Ready(value)=>value,_=>panic!("registered grant not ready")}}
#[test]
fn hot_registered_source_cache_pause_reopen_rejects_old_fence_until_new_complete(){
 use std::os::windows::fs::OpenOptionsExt;
 for turn in 0..2{
  let f=Fixture::new(&format!("s13-registered-hot-{turn}"));f.write("a.txt");f.write("b.txt");let binding=setup(&f);let mut settings_owner=owner(&binding);
  let mut admission=admit(&settings_owner,&f,&binding,Decision::ExplicitRebuild);let cache=admission.ready_cache_path().unwrap();
  let mut actor=Actor::open_inner(options(&f,&binding),Some(admission.take_ready().unwrap()),Some(f.gate.clone())).unwrap();drop(admission);
  pump(&mut actor,|a|matches!(a.state,LoadState::Complete));
  let query=request(&ViewOptions{query:Some(String::new()),..Default::default()},Scope::Subtree,&f.root.path).unwrap();
  let before_epoch=actor.epoch;
  let(old_query_token,old_fence,old_snapshot,old_token)=admitted_b(&mut actor,|p,a|{
   ready_b(p.try_prepare_display_grant(a,ProjectionBudgets::default()).unwrap());let qt=p.session_token().unwrap().unwrap();let token=ready_b(p.grant_published_token(a,&qt).unwrap());let page=ready_b(p.read_grant_page(a,&token,&query).unwrap());assert_eq!(page.total,2);assert_eq!(page.entries.len(),2);
   let fence=p.grant_result_fence(a,&token,&query).unwrap();p.validate_grant_result(a,&qt,&query,&fence).unwrap();(qt,fence,p.grant_test_snapshot().unwrap(),token)
  });
  f.gate.store(true,Ordering::Release);
  let path=if turn==0{f.root.path.clone()}else{binding.namespace.path.clone()};let(tx,rx)=mpsc::sync_channel(1);
  let pauser=thread::spawn(move||{let _=tx.send(file_reads().pause(&[path],&Cancel::default()));});
  let deadline=Instant::now()+Duration::from_secs(20);
  let pause=loop{
   actor.release_and_resume();
   match rx.try_recv(){Ok(value)=>break value.unwrap(),Err(mpsc::TryRecvError::Empty)=>{},Err(error)=>panic!("registered pause result: {error}")}
   assert!(Instant::now()<deadline,"registered real pause ACK deadline");thread::sleep(Duration::from_millis(2));
  };
  pauser.join().unwrap();assert!(actor.session.is_released());
  // release_requested after settled Complete sets Cancelled; the recovered
  // boundary preserves this state rather than upgrading it to Partial.
  assert_eq!(actor.state,LoadState::Cancelled);let paused_state=actor.state.clone();
  assert!(!old_snapshot.is_current());assert!(old_fence.check_cancelled_or_revoked().is_err());
  assert_eq!(registry(&binding)["active"]["state"]["state"],"Dirty");
  let handle=std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(cache.join("compact-r6.sqlite")).unwrap();drop(handle);
  f.write("new-after-pause.txt");drop(pause);
  actor.rescan_after=Instant::now();actor.maintenance_after=Instant::now();
  // Poll only registered handoff/release, NOT maintenance or scanner. This
  // observes the actual new-owner boundary before a generation can begin.
  let deadline=Instant::now()+Duration::from_secs(20);
  loop{
   actor.release_and_resume();if actor.session.capability().is_some(){break}
   assert!(!actor.stopped,"registered resume stopped");assert!(Instant::now()<deadline,"registered fresh admission deadline");thread::sleep(Duration::from_millis(2));
  }
  assert_eq!(actor.epoch,before_epoch);assert!(!actor.scan_active);assert!(!actor.maintenance_ready);assert_eq!(actor.state,paused_state);assert!(!matches!(actor.state,LoadState::Complete|LoadState::Empty));
  admitted_b(&mut actor,|p,a|{
   assert_eq!(p.token(),Some(old_token.clone()));assert!(matches!(p.try_prepare_display_grant(a,ProjectionBudgets::default()).unwrap(),Availability::NotReady));
   assert!(p.validate_grant_result(a,&old_query_token,&query,&old_fence).is_err());
  });
  f.gate.store(false,Ordering::Release);
  pump(&mut actor,|a|matches!(a.state,LoadState::Complete)&&a.epoch>before_epoch);
  admitted_b(&mut actor,|p,a|{
   ready_b(p.try_prepare_display_grant(a,ProjectionBudgets::default()).unwrap());let qt=p.session_token().unwrap().unwrap();let token=ready_b(p.grant_published_token(a,&qt).unwrap());assert_ne!(token,old_token);
   let page=ready_b(p.read_grant_page(a,&token,&query).unwrap());assert_eq!(page.total,3);assert_eq!(page.entries.iter().map(|e|e.name.as_str()).collect::<Vec<_>>(),["a.txt","b.txt","new-after-pause.txt"]);
   let fresh=p.grant_result_fence(a,&token,&query).unwrap();p.validate_grant_result(a,&qt,&query,&fresh).unwrap();assert!(!old_snapshot.is_current());
   assert!(p.validate_grant_result(a,&qt,&query,&old_fence).is_err(),"new query token cannot authorize an old-owner fence");
  });
  let(tx,closed)=mpsc::sync_channel(1);actor.close_normal(tx);let deadline=Instant::now()+Duration::from_secs(20);
  loop{actor.release_and_resume();match closed.try_recv(){Ok(result)=>{result.unwrap();break},Err(mpsc::TryRecvError::Empty)=>{},Err(error)=>panic!("normal close: {error}")}assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(2));}
  assert!(actor.session.is_released());assert_eq!(registry(&binding)["active"]["state"]["state"],"Clean");drop(actor);let report=drain(&mut settings_owner);assert!(report.registry_receipts>=4);
 }
}
