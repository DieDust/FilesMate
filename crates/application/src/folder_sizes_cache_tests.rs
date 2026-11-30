//! In-memory Controller regressions: real poll/cache/cancel/synchronize; no Client::shared/native/FS.
use super::*;
use fm_contracts::{FileId,Lane,Ticket};
use std::sync::mpsc::{self,SyncSender};
fn binding(session:u64,epoch:u64)->Binding {Binding{ticket:Ticket{session,lane:Lane::Directory,generation:1},revision:epoch}}
fn directory(n:u64)->LocatedFile {LocatedFile{id:FileId{volume:7,object:n},path:std::path::PathBuf::from(format!("C:/owned/{n}"))}}
fn value(file:LocatedFile,bytes:u64,status:Status)->Measurement {Measurement{directory:file,bytes,files:1,directories:1,skipped_links:0,issues:0,problems:vec![],status}}
fn pending(c:&mut Controller,b:Binding,id:u64,files:Vec<LocatedFile>)->SyncSender<Response> {
 c.synchronize(b).unwrap();let (tx,rx)=mpsc::sync_channel(1);let s=c.states.get_mut(&b.ticket.session).unwrap();cancel_pending(s);
 s.pending=Some(Pending{proofs:None,id,binding:b,accepted_binding:b,manual_root:None,automatic:false,directories:files.clone(),cancel:Cancel::default(),reply:rx});s.snapshot=Snapshot::Measuring{id,directories:files};tx
}
fn complete(c:&mut Controller,b:Binding,id:u64,file:LocatedFile,bytes:u64) {
 let tx=pending(c,b,id,vec![file.clone()]);tx.send(Response{id,binding:b,measurements:vec![value(file,bytes,Status::Complete)]}).unwrap();assert!(c.poll(b).unwrap());
}
#[test]
fn completed_a_survives_b_measuring_and_b_complete() {
 let mut c=Controller::default();let b=binding(1,10);let a=directory(1);let other=directory(2);
 complete(&mut c,b,1,a.clone(),19);
 let tx=pending(&mut c,b,2,vec![other.clone()]);
 assert_eq!(c.measurement(b,&a).unwrap().known_bytes(),Some(19));assert!(c.pending(b,&other));
 tx.send(Response{id:2,binding:b,measurements:vec![value(other.clone(),7,Status::Complete)]}).unwrap();assert!(c.poll(b).unwrap());
 assert_eq!(c.measurement(b,&a).unwrap().known_bytes(),Some(19));assert_eq!(c.measurement(b,&other).unwrap().known_bytes(),Some(7));
}
#[test]
fn unchanged_content_survives_a_new_view_generation_without_a_new_request() {
 let mut c=Controller::default();let b=binding(1,10);let file=directory(1);
 complete(&mut c,b,1,file.clone(),19);
 let mut reopened=b;reopened.ticket.generation+=1;c.synchronize(reopened).unwrap();
 assert_eq!(c.measurement(reopened,&file).map(|m|m.bytes),Some(19));
 assert!(!c.busy(reopened));assert!(!c.poll(reopened).unwrap());
}
#[test]
fn cancel_does_not_erase_a_and_records_unfinished_b() {
 let mut c=Controller::default();let b=binding(1,10);let a=directory(1);let other=directory(2);complete(&mut c,b,1,a.clone(),19);
 let tx=pending(&mut c,b,2,vec![other.clone()]);c.cancel(1);
 assert_eq!(c.measurement(b,&a).unwrap().known_bytes(),Some(19));
 assert!(c.busy(b));assert!(c.cancellation_requested(b));assert!(c.measurement(b,&other).is_none());
 assert!(!c.poll(b).unwrap());assert!(matches!(c.snapshot(b),Some(Snapshot::Measuring{id:2,..})));
 tx.send(Response{id:2,binding:b,measurements:vec![value(other.clone(),0,Status::Cancelled)]}).unwrap();
 assert!(c.poll(b).unwrap());assert!(!c.busy(b));assert_eq!(c.measurement(b,&other).unwrap().status,Status::Cancelled);
 assert_eq!(c.measurement(b,&a).unwrap().known_bytes(),Some(19));assert!(!c.poll(b).unwrap());
}
#[test]
fn changed_content_epoch_or_ticket_cannot_admit_old_response() {
 let mut c=Controller::default();let b=binding(1,10);let a=directory(1);complete(&mut c,b,1,a.clone(),19);
 let tx=pending(&mut c,b,2,vec![a.clone()]);let changed=binding(1,11);c.synchronize(changed).unwrap();
 assert!(c.measurement(changed,&a).is_none());assert!(tx.try_send(Response{id:2,binding:b,measurements:vec![value(a.clone(),99,Status::Complete)]}).is_err());
 let mut next=changed;next.ticket.generation+=1;c.synchronize(next).unwrap();assert!(!c.poll(next).unwrap());assert!(c.measurement(b,&a).is_none());
}
#[test]
fn wrong_request_session_count_path_or_identity_never_relabels_measurement() {
 for fault in 0..6 {
  let mut c=Controller::default();let b=binding(1,10);let a=directory(1);complete(&mut c,b,1,a.clone(),19);let other=directory(2);
  let tx=pending(&mut c,b,2,vec![other.clone()]);let mut response=Response{id:2,binding:b,measurements:vec![value(other.clone(),99,Status::Complete)]};
  match fault {0=>response.id+=1,1=>response.binding.ticket.session+=1,2=>response.binding.revision+=1,3=>response.measurements.clear(),4=>response.measurements[0].directory.id.object+=1,_=>response.measurements[0].directory.path="C:/owned/renamed".into()}
  tx.send(response).unwrap();assert!(c.poll(b).unwrap());assert!(matches!(c.measurement(b,&other).unwrap().status,Status::Failed(_)));assert_eq!(c.measurement(b,&a).unwrap().known_bytes(),Some(19));
 }
}
#[test]
fn disconnected_worker_is_terminal_not_an_automatic_retry_spin() {
 let mut c=Controller::default();let b=binding(1,10);let file=directory(1);let tx=pending(&mut c,b,1,vec![file.clone()]);drop(tx);
 assert!(c.poll(b).unwrap());assert!(!c.busy(b));assert!(matches!(c.measurement(b,&file).unwrap().status,Status::Failed(_)));assert!(!c.poll(b).unwrap());
}
#[test]
fn empty_partial_failed_cancelled_and_positive_values_remain_distinct() {
 let mut c=Controller::default();let b=binding(1,10);c.synchronize(b).unwrap();let state=c.states.get_mut(&1).unwrap();
 let statuses=[Status::Complete,Status::Partial,Status::Cancelled,Status::Failed(Failure::product(Stage::Request,None,"budget"))];
 for (i,status) in statuses.into_iter().enumerate(){store(state,i as u64,value(directory(i as u64),0,status));}
 assert_eq!(c.measurement(b,&directory(0)).unwrap().known_bytes(),Some(0));for i in 1..4{assert_eq!(c.measurement(b,&directory(i)).unwrap().known_bytes(),None);}
}
#[test]
fn same_content_binding_survives_selection_sort_and_session_close_isolated() {
 let mut c=Controller::default();let b=binding(1,10);let other=binding(2,10);let a=directory(1);
 complete(&mut c,b,1,a.clone(),19);complete(&mut c,other,2,a.clone(),23);c.synchronize(b).unwrap();assert_eq!(c.measurement(b,&a).unwrap().bytes,19);
 c.retain_sessions(&[2]);assert!(c.measurement(b,&a).is_none());assert_eq!(c.measurement(other,&a).unwrap().bytes,23);
}
#[test]
fn cache_has_explicit_capacity_and_expiry_is_not_zero() {
 let mut c=Controller::default();let b=binding(1,10);c.synchronize(b).unwrap();let state=c.states.get_mut(&1).unwrap();
 for i in 0..=(CACHE_LIMIT as u64){store(state,i,value(directory(i),i,Status::Complete));}
 assert_eq!(state.completed.len(),CACHE_LIMIT);assert!(!state.completed.contains_key(&key(&directory(0))));
 let last=directory(CACHE_LIMIT as u64);state.completed.get_mut(&key(&last)).unwrap().1=Instant::now()-RESULT_TTL-Duration::from_secs(1);
 assert!(c.expired(b,&last));assert!(c.measurement(b,&last).is_none());assert!(c.expire(b));assert!(c.measurement(b,&last).is_none());
}

// G-R1: these fixtures install real Controller pending/reply slots in memory.
// No Client::shared, directory reads, worker threads or native APIs are used.
#[test]
fn stale_callback_cannot_close_new_root_ticket_request_or_cache() {
 let mut c=Controller::default();let old=binding(1,10);let mut new=binding(1,20);new.ticket.generation+=1;
 let file=directory(2);complete(&mut c,new,2,file.clone(),23);
 let tx=pending(&mut c,new,3,vec![directory(3)]);
 assert!(!c.close_request(old,1));assert!(c.busy(new));
 assert!(matches!(c.snapshot(new),Some(Snapshot::Measuring{id:3,..})));
 assert_eq!(c.measurement(new,&file).unwrap().known_bytes(),Some(23));drop(tx);
}
#[test]
fn stale_callback_cannot_close_new_epoch_on_same_ticket() {
 let mut c=Controller::default();let old=binding(1,10);let new=binding(1,11);let file=directory(1);
 complete(&mut c,new,2,file.clone(),23);let tx=pending(&mut c,new,3,vec![directory(2)]);
 let cancel=c.states.get(&1).unwrap().pending.as_ref().unwrap().cancel.clone();
 assert!(!c.close_request(old,1));assert!(!cancel.is_cancelled());assert!(c.busy(new));
 assert_eq!(c.measurement(new,&file).unwrap().known_bytes(),Some(23));drop(tx);
}
#[test]
fn stale_callback_cannot_close_replacement_request_on_same_binding() {
 let mut c=Controller::default();let b=binding(1,10);let file=directory(1);complete(&mut c,b,1,file.clone(),19);
 let tx=pending(&mut c,b,3,vec![directory(2)]);assert!(!c.close_request(b,2));
 assert!(matches!(c.snapshot(b),Some(Snapshot::Measuring{id:3,..})));
 assert_eq!(c.measurement(b,&file).unwrap().known_bytes(),Some(19));drop(tx);
}
#[test]
fn stale_callback_preserves_completed_replacement_without_pending() {
 let mut c=Controller::default();let old=binding(1,10);let new=binding(1,11);let file=directory(1);
 complete(&mut c,new,2,file.clone(),23);assert!(!c.close_request(old,1));assert!(!c.close_request(new,2));
 assert!(matches!(c.snapshot(new),Some(Snapshot::Ready{id:2,..})));
 assert_eq!(c.measurement(new,&file).unwrap().known_bytes(),Some(23));
}
#[test]
fn obsolete_current_owner_is_cancelled_and_retired() {
 let mut c=Controller::default();let b=binding(1,10);let tx=pending(&mut c,b,1,vec![directory(1)]);
 let cancel=c.states.get(&1).unwrap().pending.as_ref().unwrap().cancel.clone();
 assert!(c.close_request(b,1));assert!(cancel.is_cancelled());assert!(c.snapshot(b).is_none());
 assert!(tx.try_send(Response{id:1,binding:b,measurements:vec![]}).is_err());assert!(!c.close_request(b,1));
}
#[test]
fn closed_session_callback_does_not_recreate_or_close_other_session() {
 let mut c=Controller::default();let b=binding(1,10);let other=binding(2,10);let file=directory(1);
 complete(&mut c,b,1,file.clone(),19);complete(&mut c,other,2,file.clone(),23);c.close(1);
 assert!(!c.close_request(b,1));assert!(c.snapshot(b).is_none());
 assert_eq!(c.measurement(other,&file).unwrap().known_bytes(),Some(23));
}
#[test]
fn owner_cleanup_preserves_polled_typed_terminals() {
 for status in [Status::Complete,Status::Partial,Status::Cancelled,Status::Failed(Failure::product(Stage::Request,None,"fixture"))] {
  let mut c=Controller::default();let b=binding(1,10);let file=directory(1);let tx=pending(&mut c,b,1,vec![file.clone()]);
  tx.send(Response{id:1,binding:b,measurements:vec![value(file.clone(),0,status.clone())]}).unwrap();
  assert!(c.poll(b).unwrap());assert!(!c.close_request(b,1));
  assert!(matches!(c.snapshot(b),Some(Snapshot::Ready{id:1,..})));
  assert_eq!(c.measurement(b,&file).unwrap().status,status);assert!(!c.poll(b).unwrap());
 }
}
#[test]
fn owner_cleanup_preserves_disconnect_and_explicit_cancel_results() {
 let mut c=Controller::default();let b=binding(1,10);let a=directory(1);complete(&mut c,b,1,a.clone(),19);
 let file=directory(2);let tx=pending(&mut c,b,2,vec![file.clone()]);drop(tx);assert!(c.poll(b).unwrap());
 assert!(!c.close_request(b,2));assert!(matches!(c.snapshot(b),Some(Snapshot::Failed(_))));
 assert!(matches!(c.measurement(b,&file).unwrap().status,Status::Failed(_)));
 let tx=pending(&mut c,b,3,vec![file.clone()]);c.cancel(1);
 assert!(c.busy(b));assert!(c.cancellation_requested(b));assert!(!c.poll(b).unwrap());
 assert!(matches!(c.snapshot(b),Some(Snapshot::Measuring{id:3,..})));
 tx.send(Response{id:3,binding:b,measurements:vec![value(file.clone(),0,Status::Cancelled)]}).unwrap();
 assert!(c.poll(b).unwrap());assert!(!c.busy(b));assert!(!c.close_request(b,3));
 assert!(matches!(c.snapshot(b),Some(Snapshot::Ready{id:3,..})));
 assert_eq!(c.measurement(b,&file).unwrap().status,Status::Cancelled);
 assert_eq!(c.measurement(b,&a).unwrap().known_bytes(),Some(19));
}
#[test]
fn alternating_manual_and_automatic_owners_keep_reply_for_current_poller() {
 // Real slots, not native submission: manual=1, automatic=2, replacement manual=3.
 let mut c=Controller::default();let b=binding(1,10);let file=directory(1);
 for (old,id) in [(1,2),(2,3)] {
  let tx=pending(&mut c,b,id,vec![file.clone()]);
  tx.send(Response{id,binding:b,measurements:vec![value(file.clone(),id,Status::Complete)]}).unwrap();
  assert!(!matches!(c.snapshot(b),Some(Snapshot::Measuring{id:current,..}) if *current==old));
  assert!(!c.close_request(b,old));assert!(matches!(c.snapshot(b),Some(Snapshot::Measuring{id:current,..}) if *current==id));
  assert!(c.poll(b).unwrap());assert!(matches!(c.snapshot(b),Some(Snapshot::Ready{id:current,..}) if *current==id));
  assert_eq!(c.measurement(b,&file).unwrap().known_bytes(),Some(id));
 }
}

#[test]
fn manual_epoch_without_proof_keeps_real_reply_but_never_exact_complete(){
 let mut c=Controller::default();let b=binding(91,10);let target=directory(1);let mut root=directory(0);root.path="C:/owned".into();
 let tx=pending(&mut c,b,7,vec![target.clone()]);c.states.get_mut(&91).unwrap().pending.as_mut().unwrap().manual_root=Some(root.clone());
 let n=binding(91,11);assert!(c.retain_manual_pending_revision(n,&root,&[target.clone()]));assert!(c.busy(n));assert!(!c.poll(n).unwrap());
 let later=binding(91,12);assert!(c.retain_manual_pending_revision(later,&root,&[target.clone()]));
 tx.send(Response{id:7,binding:b,measurements:vec![value(target.clone(),19,Status::Complete)]}).unwrap();assert!(c.poll(later).unwrap());
 let shown=c.measurement(later,&target).unwrap();assert_eq!(shown.bytes,19);assert_eq!(shown.status,Status::Partial);assert!(shown.problems.iter().any(|p|p.stage==Stage::Response));assert!(c.ordering_values(later,&root).is_empty());assert!(!c.busy(later));
}
#[test]
fn manual_epoch_retention_rejects_changed_target_root_ticket_and_automatic(){
 for fault in 0..4 {let mut c=Controller::default();let b=binding(92,10);let target=directory(1);let mut root=directory(0);root.path="C:/owned".into();let _tx=pending(&mut c,b,8,vec![target.clone()]);c.states.get_mut(&92).unwrap().pending.as_mut().unwrap().manual_root=Some(root.clone());let mut next=binding(92,11);let mut current=target.clone();match fault{0=>current.id.object+=100,1=>root.id.object+=100,2=>next.ticket.generation+=1,_=>c.states.get_mut(&92).unwrap().pending.as_mut().unwrap().automatic=true};assert!(!c.retain_manual_pending_revision(next,&root,&[current]));assert!(c.busy(b));}
}
#[test]
fn retained_unproven_manual_cancel_still_waits_for_original_response(){
 let mut c=Controller::default();let b=binding(93,10);let target=directory(1);let mut root=directory(0);root.path="C:/owned".into();let tx=pending(&mut c,b,9,vec![target.clone()]);c.states.get_mut(&93).unwrap().pending.as_mut().unwrap().manual_root=Some(root.clone());let n=binding(93,11);assert!(c.retain_manual_pending_revision(n,&root,&[target.clone()]));c.cancel(93);assert!(c.busy(n));assert!(c.cancellation_requested(n));assert!(!c.poll(n).unwrap());tx.send(Response{id:9,binding:b,measurements:vec![value(target.clone(),0,Status::Cancelled)]}).unwrap();assert!(c.poll(n).unwrap());assert!(!c.busy(n));assert_eq!(c.measurement(n,&target).unwrap().status,Status::Cancelled);
}

// Deterministically exercise the real Controller retain/poll/order path. The
// feature-gated proof registry seam replaces only native watch acquisition.
#[cfg(all(feature="experimental-compact-test-hooks",debug_assertions))]
mod acquisition_controller_tests {
 use super::*;
 use std::sync::atomic::Ordering;
 fn setup(session:u64)->(Controller,Binding,Binding,LocatedFile,LocatedFile,CacheProofs,SyncSender<Response>){
  let mut c=Controller::default();let old=binding(session,10);let next=binding(session,11);
  let target=directory(1);let mut root=directory(0);root.path="C:/owned".into();
  let tx=pending(&mut c,old,7,vec![target.clone()]);let proofs=CacheProofs::default();
  let p=c.states.get_mut(&session).unwrap().pending.as_mut().unwrap();
  p.manual_root=Some(root.clone());p.proofs=Some(proofs.clone());
  (c,old,next,root,target,proofs,tx)
 }
 fn finish(c:&mut Controller,old:Binding,next:Binding,target:&LocatedFile,tx:SyncSender<Response>){
  tx.send(Response{id:7,binding:old,measurements:vec![value(target.clone(),4096,Status::Complete)]}).unwrap();
  assert!(c.poll(next).unwrap());assert!(!c.busy(next));assert!(!c.poll(next).unwrap());
 }
 #[test]
 fn acquisition_pending_epoch_then_valid_reply_is_exact_and_orderable(){
  let(mut c,old,next,root,target,proofs,tx)=setup(201);
  assert!(proofs.get(&target).is_none());
  assert!(c.retain_manual_pending_revision(next,&root,&[target.clone()]));
  assert!(!c.poll(next).unwrap());assert!(c.ordering_values(next,&root).is_empty());
  proofs.test_finish_acquisition(&target,true);
  finish(&mut c,old,next,&target,tx);
  assert_eq!(c.measurement(next,&target).unwrap().status,Status::Complete);
  assert_eq!(c.measurement(next,&target).unwrap().bytes,4096);
  assert_eq!(c.ordering_values(next,&root).len(),1);
 }
 #[test]
 fn presentation_newer_epoch_requires_live_target_proof_and_never_grants_ordering(){
  let(mut c,old,next,root,target,proofs,tx)=setup(205);
  let valid=proofs.test_finish_acquisition(&target,true);
  finish(&mut c,old,old,&target,tx);
  let shown=c.display_measurement(next,&target).unwrap();assert!(!shown.1);assert_eq!(shown.0.bytes,4096);
  assert!(c.measurement(next,&target).is_none());assert!(c.ordering_values(next,&root).is_empty());
  let mut navigation=next;navigation.ticket.generation+=1;
  assert!(c.display_measurement(navigation,&target).unwrap().1);
  assert!(c.display_measurement(binding(205,9),&target).is_none());
  let mut renamed=target.clone();renamed.path=root.path.join("renamed");assert!(c.display_measurement(next,&renamed).is_none());
  c.states.get_mut(&205).unwrap().completed.get_mut(&key(&target)).unwrap().1=Instant::now()-RESULT_TTL;
  assert!(c.display_measurement(next,&target).unwrap().1);
  c.states.get_mut(&205).unwrap().completed.get_mut(&key(&target)).unwrap().1=Instant::now();
  valid.store(false,Ordering::Release);assert!(c.display_measurement(next,&target).unwrap().1);
  c.states.get_mut(&205).unwrap().continuity.remove(&key(&target));assert!(c.display_measurement(next,&target).unwrap().1);
 }
 #[test]
 fn presentation_newer_epoch_never_hides_later_partial_failed_or_cancelled(){
  for (i,status) in [Status::Partial,Status::Cancelled,Status::Failed(Failure::product(Stage::Worker,None,"test failure"))].into_iter().enumerate() {
   let(mut c,old,next,_root,target,proofs,tx)=setup(210+i as u64);
   proofs.test_finish_acquisition(&target,true);finish(&mut c,old,old,&target,tx);
   store(c.states.get_mut(&old.ticket.session).unwrap(),8,value(target.clone(),17,status.clone()));
   let shown=c.display_measurement(next,&target).unwrap();assert_eq!(shown.0.status,status);assert!(shown.1);
  }
 }
 #[test]
 fn acquisition_pending_epoch_then_failed_registration_is_partial_not_orderable(){
  let(mut c,old,next,root,target,proofs,tx)=setup(202);
  assert!(c.retain_manual_pending_revision(next,&root,&[target.clone()]));
  proofs.test_finish_acquisition(&target,false);
  finish(&mut c,old,next,&target,tx);
  let m=c.measurement(next,&target).unwrap();assert_eq!(m.bytes,4096);assert_eq!(m.status,Status::Partial);
  assert!(m.problems.iter().any(|p|p.stage==Stage::Response));assert!(c.ordering_values(next,&root).is_empty());
 }
 #[test]
 fn acquisition_pending_epoch_then_started_proof_loss_is_partial_not_orderable(){
  let(mut c,old,next,root,target,proofs,tx)=setup(203);
  assert!(c.retain_manual_pending_revision(next,&root,&[target.clone()]));
  let valid=proofs.test_finish_acquisition(&target,true);
  // No second epoch callback: final poll alone must catch a post-start loss.
  valid.store(false,Ordering::Release);
  finish(&mut c,old,next,&target,tx);
  assert_eq!(c.measurement(next,&target).unwrap().status,Status::Partial);
  assert!(c.ordering_values(next,&root).is_empty());
 }
 #[test]
 fn acquisition_batch_started_gap_is_not_excused_by_another_queued_target(){
  let(mut c,old,next,root,target,proofs,tx)=setup(204);let second=directory(2);
  c.states.get_mut(&204).unwrap().pending.as_mut().unwrap().directories.push(second.clone());
  let valid=proofs.test_finish_acquisition(&target,true);valid.store(false,Ordering::Release);
  assert!(!proofs.unproven_started(&second));
  assert!(c.retain_manual_pending_revision(next,&root,&[target.clone(),second.clone()]));
  proofs.test_finish_acquisition(&second,true);
  tx.send(Response{id:7,binding:old,measurements:vec![value(target.clone(),4096,Status::Complete),value(second.clone(),17,Status::Complete)]}).unwrap();
  assert!(c.poll(next).unwrap());assert!(!c.busy(next));
  assert_eq!(c.measurement(next,&target).unwrap().status,Status::Partial);
  assert_eq!(c.measurement(next,&second).unwrap().status,Status::Partial);
  assert!(c.ordering_values(next,&root).is_empty());
 }
}

#[test]
fn manual_timer_epoch_churn_keeps_one_receiver_and_rejects_target_removal_or_rename() {
 let mut c=Controller::default();let original=binding(96,10);let target=directory(1);
 let mut root=directory(0);root.path="C:/owned".into();
 let tx=pending(&mut c,original,19,vec![target.clone()]);
 c.states.get_mut(&96).unwrap().pending.as_mut().unwrap().manual_root=Some(root.clone());
 for epoch in 11..40 {
  let now=binding(96,epoch);
  assert!(c.retain_manual_pending_revision(now,&root,&[target.clone()]));
  assert!(c.manual_request_adopted(original,now,19));
  assert!(!c.poll(now).unwrap());
  assert_eq!(c.states[&96].pending.as_ref().unwrap().binding,original);
 }
 let next=binding(96,40);
 assert!(!c.retain_manual_pending_revision(next,&root,&[]));
 let mut renamed=target.clone();renamed.path=root.path.join("renamed");
 assert!(!c.retain_manual_pending_revision(next,&root,&[renamed]));
 assert!(!c.manual_request_adopted(original,next,19));
 let accepted=binding(96,39);
 tx.send(Response{id:19,binding:original,measurements:vec![value(target.clone(),19,Status::Complete)]}).unwrap();
 assert!(c.poll(accepted).unwrap());
 // A missing native proof must not be upgraded by epoch retention.
 assert_eq!(c.measurement(accepted,&target).unwrap().status,Status::Partial);
 assert!(c.ordering_values(accepted,&root).is_empty());
}

#[test]
fn pending_presentation_survives_actor_epoch_ahead_without_granting_authority() {
 let mut c=Controller::default();let b=binding(301,10);let file=directory(1);
 let _tx=pending(&mut c,b,1,vec![file.clone()]);
 for epoch in 10..110 {let shown=binding(301,epoch);
  assert!(c.display_pending(shown,&file));
  if epoch>10 {assert!(!c.pending(shown,&file));assert!(c.snapshot(shown).is_none());assert!(!c.busy(shown));}
 }
 assert!(!c.display_pending(binding(301,9),&file));
 let mut other=b;other.ticket.generation+=1;assert!(!c.display_pending(other,&file));
 other=b;other.ticket.session+=1;assert!(!c.display_pending(other,&file));
 other=b;other.ticket.lane=Lane::Query;assert!(!c.display_pending(other,&file));
 let mut replacement=file.clone();replacement.id.object+=1;assert!(!c.display_pending(b,&replacement));
 replacement=file.clone();replacement.path="C:/owned/renamed".into();assert!(!c.display_pending(b,&replacement));
 c.cancel(301);assert!(!c.display_pending(b,&file));assert!(!c.display_pending(binding(301,110),&file));
 assert!(c.busy(b),"presentation must not release original cancellation receiver");
}
#[test]
fn pending_presentation_clears_on_terminal_and_retirement() {
 for retire in [false,true] {let mut c=Controller::default();let b=binding(302,10);let file=directory(1);
  let tx=pending(&mut c,b,1,vec![file.clone()]);assert!(c.display_pending(binding(302,11),&file));
  if retire {c.synchronize(binding(302,11)).unwrap();}
  else {tx.send(Response{id:1,binding:b,measurements:vec![value(file.clone(),123,Status::Complete)]}).unwrap();assert!(c.poll(b).unwrap());}
  assert!(!c.display_pending(binding(302,11),&file));
 }
}
