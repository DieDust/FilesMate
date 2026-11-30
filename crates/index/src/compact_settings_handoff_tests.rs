use super::*;
use std::{fs,path::PathBuf,time::Instant};
use crate::{read_scope::ReadBinding,compact_registry_bridge::{Decision,RebuildPolicy,Session},capacity_runtime::compact::Limits};
fn located(path:PathBuf)->LocatedFile{let f=fm_platform_windows::directory_lease(&path).unwrap();LocatedFile{path,id:fm_platform_windows::identity(&f).unwrap()}}
fn fixture()->(PathBuf,Store,Snapshot,Binding,SourceStamp){
 let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root"));
 let root=base.join(format!("r18-owner-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
 fs::create_dir(&root).unwrap();for name in ["settings","namespace","source"]{fs::create_dir(root.join(name)).unwrap()}
 let b=Binding{profile:located(root.join("settings")),namespace:located(root.join("namespace"))};
 let source=SourceStamp::new(located(root.join("source")),serde_json::to_vec(&crate::exclusions::Snapshot::default()).unwrap()).unwrap();
 let(s,l)=Store::open(b.profile.path.clone(),None).unwrap();(root,s,l.snapshot,b,source)
}
fn until(mut f:impl FnMut()->bool){let end=Instant::now()+Duration::from_secs(5);while !f(){assert!(Instant::now()<end,"bounded test wait");thread::sleep(Duration::from_millis(1));}}
fn response(p:&mut Pending)->Response{let end=Instant::now()+Duration::from_secs(5);loop{match p.poll(){Ok(Some(r))=>return r,Ok(None)=>{},Err(e)=>panic!("{e}")};assert!(Instant::now()<end);thread::sleep(Duration::from_millis(1));}}
fn preference(owner:&Owner)->PreferenceReceipt{owner.receipts.recv_timeout(Duration::from_secs(5)).unwrap()}
fn seed(settings:&mut Store,b:&Binding,gate:&Arc<ReadInterlock>){
 let s=Session::start(settings,b.clone(),gate,&Cancel::default(),Decision::ExplicitRebuild,Limits{capacity:crate::capacity_runtime::compact::Capacity::Explicit(512*1024*1024),max_batch_bytes:1024*1024},format!("store-{:032x}",1),RebuildPolicy{max_children:3,max_retained_bytes:512*1024*1024,build_reserve_bytes:64*1024*1024,free_floor_bytes:64*1024*1024},ReadBinding::Ordinary,located(b.profile.path.parent().unwrap().join("source")),crate::exclusions::Snapshot::default()).unwrap();
 s.clean_close(settings,gate,&Cancel::default()).unwrap();
}
fn registry(b:&Binding)->serde_json::Value{serde_json::from_slice(&fs::read(b.profile.path.join("compact-startup-v1.json")).unwrap()).unwrap()}
#[test]
fn shared_owner_preserves_snapshot_revision_coalescing_and_real_save_error_receipts(){
 let(_,s,base,b,stamp)=fixture();let gate=Arc::new(ReadInterlock::default());let hold=Arc::new(AtomicBool::new(true));
 let owner=start_inner(s,gate.clone(),Some(hold.clone())).unwrap();assert_eq!(owner.test_successful_save_revision(),0,"new owner has observed no save");
 for rev in [2,5,3]{let mut snap=base.clone();snap.revision=rev;owner.preferences.try_send(snap).unwrap()}
 hold.store(false,Ordering::Release);let(snap,result)=preference(&owner);assert_eq!(snap.revision,5);assert!(result.is_ok());assert_eq!(owner.test_successful_save_revision(),5);
 let mut invalid=base.clone();invalid.revision=6;invalid.schema=0;owner.preferences.try_send(invalid).unwrap();let(snap,result)=preference(&owner);assert_eq!(snap.revision,6);assert!(result.is_err());assert_eq!(owner.test_successful_save_revision(),5,"real Store schema rejection must not publish success");
 let mut session=owner.registry.session(b.clone(),stamp,Cancel::default()).unwrap();assert!(matches!(response(&mut session.request(Operation::Probe).unwrap()),Response::Inventory{active:None,..}));
 drop(session);owner.join().unwrap();let(_,loaded)=Store::open(b.profile.path,None).unwrap();assert_eq!(loaded.snapshot.revision,5);
}
#[test]
fn full_preference_ack_lane_does_not_block_registry_or_stop(){
 let(_,s,base,b,stamp)=fixture();let owner=start(s,Arc::new(ReadInterlock::default())).unwrap();
 for n in 1..=9{let mut snap=base.clone();snap.revision=n;owner.preferences.try_send(snap).unwrap();until(||owner.saved.load(Ordering::Acquire)>=n)}
 // Eight queued receipts plus one retained pending ACK. No receipts consumed.
 let mut session=owner.registry.session(b,stamp,Cancel::default()).unwrap();let mut p=session.request(Operation::Probe).unwrap();assert!(matches!(response(&mut p),Response::Inventory{..}));
 owner.join().unwrap();
}
#[test]
fn abandoned_registry_replies_and_full_request_queue_do_not_block_preferences(){
 let(_,s,base,b,stamp)=fixture();let hold=Arc::new(AtomicBool::new(true));let owner=start_inner(s,Arc::new(ReadInterlock::default()),Some(hold.clone())).unwrap();
 let mut sessions=Vec::new();let mut pending=Vec::new();for _ in 0..QUEUE{let mut session=owner.registry.session(b.clone(),stamp.clone(),Cancel::default()).unwrap();pending.push(session.request(Operation::Probe).unwrap());sessions.push(session)}
 let mut extra=owner.registry.session(b,stamp,Cancel::default()).unwrap();assert!(extra.request(Operation::Probe).is_err());drop(pending);drop(sessions);
 let mut snap=base;snap.revision=10;owner.preferences.try_send(snap).unwrap();hold.store(false,Ordering::Release);assert!(preference(&owner).1.is_ok());owner.join().unwrap();
}
#[test]
fn recover_reply_is_dirty_first_and_late_cancel_cannot_reactivate_it(){
 let(_,mut s,_,b,stamp)=fixture();let gate=Arc::new(ReadInterlock::default());seed(&mut s,&b,&gate);
 let owner=start(s,gate).unwrap();let mut session=owner.registry.session(b.clone(),stamp,Cancel::default()).unwrap();
 let revision=match response(&mut session.request(Operation::Probe).unwrap()){Response::Inventory{revision,..}=>revision,_=>panic!()};
 let mut pending=session.request(Operation::Recover{revision}).unwrap();until(||registry(&b)["active"]["state"]["state"]=="Dirty");
 session.cancel();assert!(pending.poll().is_err());assert!(session.request(Operation::Probe).is_err());assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");owner.join().unwrap();
}
#[test]
fn queued_cancel_has_no_registry_write_and_forged_old_nonce_is_rejected(){
 let(_,s,_,b,stamp)=fixture();let hold=Arc::new(AtomicBool::new(true));let owner=start_inner(s,Arc::new(ReadInterlock::default()),Some(hold.clone())).unwrap();
 let mut session=owner.registry.session(b.clone(),stamp,Cancel::default()).unwrap();let mut p=session.request(Operation::Probe).unwrap();
 // Deliberately malformed transport frame, not an oracle for registry I/O.
 let(tx,rx)=mpsc::sync_channel(1);p.rx=rx;tx.send(Reply{session:session.state.id,nonce:p.nonce+1,result:Ok(Response::Inventory{revision:0,active:None,registered:vec![]})}).unwrap();
 assert!(p.poll().unwrap_err().contains("nonce"));hold.store(false,Ordering::Release);owner.join().unwrap();assert!(!b.profile.path.join("compact-startup-v1.json").exists());
}
#[test]
fn real_registry_write_failure_latches_owner_while_preferences_remain_serviceable(){
 let(_,mut s,base,b,stamp)=fixture();let gate=Arc::new(ReadInterlock::default());seed(&mut s,&b,&gate);let before=fs::read(b.profile.path.join("compact-startup-v1.json")).unwrap();
 fs::write(b.profile.path.join("compact-startup-v1.pending"),b"preserved unknown pending").unwrap();
 let owner=start(s,gate).unwrap();let mut session=owner.registry.session(b.clone(),stamp,Cancel::default()).unwrap();let revision=match response(&mut session.request(Operation::Probe).unwrap()){Response::Inventory{revision,..}=>revision,_=>panic!()};
 let mut pending=session.request(Operation::Recover{revision}).unwrap();until(||match pending.poll(){Ok(None)=>false,Err(_)=>true,Ok(Some(_))=>panic!("pending-file failure hidden")});
 let mut next=session.request(Operation::Probe).unwrap();until(||match next.poll(){Ok(None)=>false,Err(e)=>{assert!(e.contains("stopped"));true},Ok(Some(_))=>panic!("registry poison bypass")});
 let mut snap=base;snap.revision=3;owner.preferences.try_send(snap).unwrap();assert!(preference(&owner).1.is_ok());
 assert_eq!(fs::read(b.profile.path.join("compact-startup-v1.json")).unwrap(),before);owner.join().unwrap();
}

#[test]
fn idle_owner_reaches_bounded_backoff_and_registry_wakes_without_pref_ack_dependency(){
 let(_,s,_,b,stamp)=fixture();let owner=start(s,Arc::new(ReadInterlock::default())).unwrap();
 until(||owner.max_idle.load(Ordering::Acquire)==MAX_IDLE_MS);
 let mut session=owner.registry.session(b,stamp,Cancel::default()).unwrap();
 assert!(matches!(response(&mut session.request(Operation::Probe).unwrap()),Response::Inventory{..}));
 // This checks the configured idle/pickup path, not CPU/RSS or a hard latency SLA.
 assert_eq!(owner.max_idle.load(Ordering::Acquire),64);owner.join().unwrap();
}
fn clean_cancellation_boundary(point:CleanPoint,expected:&str){
 use crate::compact_persistent_store::{OwnedStore,RecoveryReceipt};
 use std::sync::Barrier;
 let(_,mut s,_,b,stamp)=fixture();let gate=Arc::new(ReadInterlock::default());seed(&mut s,&b,&gate);
 let owner=start(s,gate).unwrap();let mut session=owner.registry.session(b.clone(),stamp.clone(),Cancel::default()).unwrap();
 let revision=match response(&mut session.request(Operation::Probe).unwrap()){Response::Inventory{revision,..}=>revision,_=>panic!()};
 let(revision,name,bytes)=match response(&mut session.request(Operation::Recover{revision}).unwrap()){
  Response::Recovery{revision,name,receipt}=>(revision,name,receipt),_=>panic!()
 };
 assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");
 let receipt:RecoveryReceipt=serde_json::from_slice(&bytes).unwrap();
 let store=OwnedStore::recover(receipt,Limits{capacity:crate::capacity_runtime::compact::Capacity::Explicit(512*1024*1024),max_batch_bytes:1024*1024}).unwrap();
 let closed=store.close_with_receipt().unwrap(); // real native close precedes Clean request
 let receipt=serde_json::to_vec(&closed).unwrap();
 let release=Arc::new(Barrier::new(2));let worker_release=release.clone();let(tx,rx)=mpsc::sync_channel(1);
 *session.state.clean_hook.lock().unwrap()=Some(Arc::new(move|p|{if p==point{tx.try_send(p).unwrap();worker_release.wait();}}));
 let mut pending=session.request(Operation::Clean{revision,name,receipt}).unwrap();
 assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(),point);
 session.cancel();assert!(pending.poll().is_err());release.wait();
 // A fresh request is FIFO behind the completed/declined Clean, not a sleep oracle.
 let mut probe=owner.registry.session(b.clone(),stamp,Cancel::default()).unwrap();
 assert!(matches!(response(&mut probe.request(Operation::Probe).unwrap()),Response::Inventory{..}));
 assert_eq!(registry(&b)["active"]["state"]["state"],expected);
 assert!(session.request(Operation::Probe).is_err());owner.join().unwrap();
}
#[test]
fn clean_cancel_before_final_admission_keeps_durable_dirty(){clean_cancellation_boundary(CleanPoint::BeforeFinalCheck,"Dirty")}
#[test]
fn clean_cancel_after_final_admission_can_commit_clean_and_is_not_reported_rolled_back(){clean_cancellation_boundary(CleanPoint::AfterFinalCheck,"Clean")}


fn normal_drain_result(owner:&Owner)->Result<DrainReport>{
 let end=Instant::now()+Duration::from_secs(5);
 loop{
  match owner.poll_drain(){Ok(Some(report))=>return Ok(report),Err(error)=>return Err(error),Ok(None)=>{}}
  assert!(Instant::now()<end,"normal drain did not finish; receipts or producers remain");
  thread::sleep(Duration::from_millis(1));
 }
}
#[test]
fn graceful_drain_full_ack_lane_waits_for_real_consumption_and_keeps_registry_fair(){
 let(_,s,base,b,stamp)=fixture();let mut owner=start(s,Arc::new(ReadInterlock::default())).unwrap();
 for n in 1..=9{let mut snap=base.clone();snap.revision=n;owner.preferences.try_send(snap).unwrap();until(||owner.saved.load(Ordering::Acquire)>=n)}
 let mut session=owner.registry.session(b.clone(),stamp,Cancel::default()).unwrap();
 let mut pending=session.request(Operation::Probe).unwrap();
 owner.begin_drain().unwrap();owner.begin_drain().unwrap();
 assert!(owner.poll_drain().unwrap().is_none());
 assert!(owner.join_drained().unwrap_err().contains("pending"));
 assert!(!owner.stop.load(Ordering::Acquire),"premature normal join must not stop the owner");
 assert!(owner.preferences.try_send(base.clone()).is_err(),"owner sender must be removed");
 // Registry dispatch/reply still completes while the preference ACK lane is full.
 assert!(matches!(response(&mut pending),Response::Inventory{..}));
 for revision in 1..=9{let(snap,result)=owner.receipts.recv_timeout(Duration::from_secs(5)).unwrap();assert_eq!(snap.revision,revision);assert!(result.is_ok())}
 let report=normal_drain_result(&owner).unwrap();
 assert_eq!(report,DrainReport{preference_receipts:9,registry_receipts:1,save_errors:0});
 assert_eq!(owner.join_drained().unwrap(),report);
 // A completed normal drain released the actual sole Store, not only a counter.
 let(_,loaded)=Store::open(b.profile.path,None).unwrap();assert_eq!(loaded.snapshot.revision,9);
}
#[test]
fn graceful_drain_does_not_treat_empty_preferences_with_old_sender_as_closed(){
 let(_,s,_,b,_)=fixture();let mut owner=start(s,Arc::new(ReadInterlock::default())).unwrap();
 let old_sender=owner.preferences.clone();
 owner.begin_drain().unwrap();
 until(||owner.max_idle.load(Ordering::Acquire)==MAX_IDLE_MS);
 assert!(owner.poll_drain().unwrap().is_none(),"an idle Empty queue still has a live producer");
 assert!(owner.join_drained().unwrap_err().contains("pending"));
 assert!(!owner.stop.load(Ordering::Acquire));
 drop(old_sender);
 assert_eq!(normal_drain_result(&owner).unwrap(),DrainReport{preference_receipts:0,registry_receipts:0,save_errors:0});
 owner.join_drained().unwrap();Store::open(b.profile.path,None).unwrap();
}
#[test]
fn graceful_drain_preserves_real_save_io_error_receipt_and_previous_file(){
 let(_,mut s,mut base,b,_)=fixture();base.revision=40;s.save_snapshot_receipt(&base).unwrap();
 let target=b.profile.path.join("settings.json");let before=fs::read(&target).unwrap();
 // A directory at the owned temporary filename makes the actual remove_file
 // operation fail. No fake Store result or invalid-schema shortcut is involved.
 let obstacle=b.profile.path.join(format!("write-{}.json",std::process::id()));fs::create_dir(&obstacle).unwrap();
 let mut owner=start(s,Arc::new(ReadInterlock::default())).unwrap();
 let mut next=base.clone();next.revision=41;owner.preferences.try_send(next).unwrap();owner.begin_drain().unwrap();
 let(snap,result)=owner.receipts.recv_timeout(Duration::from_secs(5)).unwrap();assert_eq!(snap.revision,41);assert!(result.is_err());
 assert_eq!(normal_drain_result(&owner).unwrap(),DrainReport{preference_receipts:1,registry_receipts:0,save_errors:1});
 owner.join_drained().unwrap();assert_eq!(fs::read(&target).unwrap(),before);assert!(obstacle.is_dir());
 let(_,loaded)=Store::open(b.profile.path,None).unwrap();assert_eq!(loaded.snapshot.revision,40);
}
#[test]
fn graceful_drain_registry_cutoff_is_serialized_with_accepted_enqueue(){
 use std::sync::Barrier;
 let(_,s,_,b,stamp)=fixture();let hold=Arc::new(AtomicBool::new(true));
 let owner=start_inner(s,Arc::new(ReadInterlock::default()),Some(hold.clone())).unwrap();
 let mut session=owner.registry.session(b.clone(),stamp.clone(),Cancel::default()).unwrap();
 let release=Arc::new(Barrier::new(2));let worker_release=release.clone();
 let(inside_tx,inside_rx)=mpsc::sync_channel(1);
 *owner.drain.enqueue_hook.lock().unwrap()=Some(Arc::new(move||{inside_tx.try_send(()).unwrap();worker_release.wait();}));
 let enqueue=thread::spawn(move||{let pending=session.request(Operation::Probe).unwrap();(session,pending)});
 inside_rx.recv_timeout(Duration::from_secs(5)).unwrap();
 let(started_tx,started_rx)=mpsc::sync_channel(1);let(done_tx,done_rx)=mpsc::sync_channel(1);
 let cutoff=thread::spawn(move||{let mut owner=owner;started_tx.send(()).unwrap();owner.begin_drain().unwrap();done_tx.send(owner).unwrap();});
 started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
 let early=done_rx.try_recv();
 let completed_early=early.is_ok();
 // Always release the scheduling hook before asserting, even on a regression.
 release.wait();
 let mut owner=match early{Ok(owner)=>owner,Err(TryRecvError::Empty)=>done_rx.recv_timeout(Duration::from_secs(5)).unwrap(),Err(e)=>panic!("{e}")};
 cutoff.join().unwrap();let(mut session,mut pending)=enqueue.join().unwrap();
 hold.store(false,Ordering::Release);owner.registry.wake.unpark();
 assert!(matches!(response(&mut pending),Response::Inventory{..}));
 let refused=match session.request(Operation::Probe){Err(error)=>error,Ok(_)=>panic!("registry cutoff accepted a new request")};assert!(refused.contains("closed"));
 assert!(owner.registry.session(b.clone(),stamp,Cancel::default()).is_err());
 let report=normal_drain_result(&owner).unwrap();assert_eq!(report.registry_receipts,1);owner.join_drained().unwrap();
 assert!(!completed_early,"cutoff must wait for the enqueue linearization mutex");
 Store::open(b.profile.path,None).unwrap();
}
#[test]
fn graceful_drain_reports_dropped_preference_consumer_instead_of_delivery(){
 let(_,s,mut snap,b,_)=fixture();snap.revision=7;let mut owner=start(s,Arc::new(ReadInterlock::default())).unwrap();
 owner.preferences.try_send(snap).unwrap();until(||owner.saved.load(Ordering::Acquire)==1);
 owner.receipts.close();owner.begin_drain().unwrap();
 let error=normal_drain_result(&owner).unwrap_err();assert!(error.contains("delivery failed")&&error.contains("preferences=1"));
 assert!(owner.join_drained().unwrap_err().contains("delivery failed"));
 // Persistence may have succeeded, but delivery must never be claimed.
 let(_,loaded)=Store::open(b.profile.path,None).unwrap();assert_eq!(loaded.snapshot.revision,7);
}
#[test]
fn graceful_drain_waits_for_registry_receipt_and_reports_abandonment(){
 let(_,s,_,b,stamp)=fixture();let mut owner=start(s,Arc::new(ReadInterlock::default())).unwrap();
 let mut session=owner.registry.session(b.clone(),stamp,Cancel::default()).unwrap();
 let pending=session.request(Operation::Probe).unwrap();owner.begin_drain().unwrap();
 until(||owner.max_idle.load(Ordering::Acquire)==MAX_IDLE_MS);
 assert!(owner.poll_drain().unwrap().is_none(),"queued reply is not consumer delivery");
 drop(pending);
 let error=normal_drain_result(&owner).unwrap_err();assert!(error.contains("delivery failed")&&error.contains("registry=1"));
 assert!(owner.join_drained().unwrap_err().contains("delivery failed"));
 Store::open(b.profile.path,None).unwrap();
 // Lifetime accounting is deliberately not reset at begin_drain. This request
 // is intentionally abandoned BEFORE cutoff, while still queued behind a gate.
 let(_,s,_,b,stamp)=fixture();let hold=Arc::new(AtomicBool::new(true));
 let mut prior_owner=start_inner(s,Arc::new(ReadInterlock::default()),Some(hold.clone())).unwrap();
 let mut prior_session=prior_owner.registry.session(b.clone(),stamp,Cancel::default()).unwrap();
 let abandoned=prior_session.request(Operation::Probe).unwrap();drop(abandoned);
 prior_owner.begin_drain().unwrap();hold.store(false,Ordering::Release);prior_owner.registry.wake.unpark();
 let error=normal_drain_result(&prior_owner).unwrap_err();assert!(error.contains("delivery failed")&&error.contains("registry=1"));
 assert!(prior_owner.join_drained().unwrap_err().contains("delivery failed"));
 Store::open(b.profile.path,None).unwrap();
}

