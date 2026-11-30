use super::*;
use fm_contracts::{FileId,Lane,Ticket};
use std::sync::mpsc;
fn binding(generation:u64,revision:u64)->Binding {Binding{ticket:Ticket{session:902,lane:Lane::Directory,generation},revision}}
fn file()->LocatedFile {LocatedFile{id:FileId{volume:7,object:1},path:"C:/owned/root/child".into()}}
fn pending(c:&mut Controller,b:Binding,id:u64)->(mpsc::SyncSender<Response>,Cancel) {
 c.synchronize(b).unwrap();let(tx,rx)=mpsc::sync_channel(1);let cancel=Cancel::default();let state=c.states.get_mut(&902).unwrap();
 state.pending=Some(Pending{proofs:None,id,binding:b,accepted_binding:b,manual_root:None,automatic:false,directories:vec![file()],cancel:cancel.clone(),reply:rx});state.snapshot=Snapshot::Measuring{id,directories:vec![file()]};(tx,cancel)
}
fn response(b:Binding,id:u64)->Response {Response{id,binding:b,measurements:vec![Measurement{directory:file(),bytes:19,files:1,directories:0,skipped_links:0,issues:0,problems:vec![],status:Status::Complete}]}}
#[test]
fn sort_or_tree_view_ticket_retires_old_reply_without_user_cancel_terminal() {
 let mut c=Controller::default();let old=binding(1,4);let new=binding(2,4);let(tx,cancel)=pending(&mut c,old,7);
 c.synchronize(new).unwrap();assert!(cancel.is_cancelled());assert!(tx.try_send(response(old,7)).is_err());
 assert!(!c.busy(new));assert!(c.measurement(new,&file()).is_none(),"must be schedulable, not Cancelled terminal");
 let(tx,_)=pending(&mut c,new,8);tx.send(response(new,8)).unwrap();assert!(c.poll(new).unwrap());assert_eq!(c.measurement(new,&file()).unwrap().bytes,19);
}
#[test]
fn transient_missing_view_keeps_complete_rows_and_requeues_only_unfinished_work() {
 let mut c=Controller::default();let b=binding(1,4);let(tx,_)=pending(&mut c,b,1);tx.send(response(b,1)).unwrap();assert!(c.poll(b).unwrap());
 let mut other=file();other.id.object=2;other.path="C:/owned/root/other".into();
 let(tx,cancel)=pending(&mut c,b,2);c.states.get_mut(&902).unwrap().pending.as_mut().unwrap().directories=vec![other.clone()];
 c.suspend(902);assert!(cancel.is_cancelled());assert!(tx.try_send(response(b,2)).is_err());assert!(!c.busy(b));
 assert_eq!(c.measurement(b,&file()).unwrap().bytes,19);assert!(c.measurement(b,&other).is_none());
}
#[test]
fn explicit_user_cancel_is_still_a_terminal_after_sort_and_suspend() {
 let mut c=Controller::default();let b=binding(1,4);let(tx,cancel)=pending(&mut c,b,1);c.cancel(902);assert!(cancel.is_cancelled());
 assert!(c.busy(b));assert!(c.cancellation_requested(b));assert!(!c.poll(b).unwrap());
 let mut terminal=response(b,1);terminal.measurements[0].status=Status::Cancelled;terminal.measurements[0].bytes=0;
 tx.send(terminal).unwrap();assert!(c.poll(b).unwrap());assert!(!c.busy(b));
 assert_eq!(c.measurement(b,&file()).unwrap().status,Status::Cancelled);
 c.suspend(902);let sorted=binding(2,4);c.synchronize(sorted).unwrap();assert_eq!(c.measurement(sorted,&file()).unwrap().status,Status::Cancelled);
}
#[test]
fn navigation_and_replacement_reject_old_callback_and_response() {
 let mut c=Controller::default();let old=binding(1,4);let new=binding(2,8);let(tx,cancel)=pending(&mut c,old,7);c.synchronize(new).unwrap();assert!(cancel.is_cancelled());assert!(tx.try_send(response(old,7)).is_err());
 let(tx,current)=pending(&mut c,new,8);assert!(!c.pause_request(old,7));assert!(!c.close_request(old,7));assert!(!current.is_cancelled());
 tx.send(response(new,8)).unwrap();assert!(c.poll(new).unwrap());assert!(c.measurement(old,&file()).is_none());assert_eq!(c.measurement(new,&file()).unwrap().bytes,19);
}
