// Real scoped client tests; inherited owned fixture, no GUI or generated outcome oracle.
use super::*;
fn prepare(c:&Client,f:&Fixture,cap:&SessionCap,n:u64,tx:SyncSender<DirectoryUpdate>)->Receiver<Result<PreparedReady,String>>{
 c.prepare_search_for(cap,n,f.root.path.clone(),Some(f.root.id),Scope::Subtree,Cancel::default(),tx,1,ViewOptions::default()).unwrap()
}
#[test]fn prepared_compact_ready_is_not_promotion_and_nonce_is_exact(){
 let f=Fixture::new();let c=f.client("prepared");let cap=c.new_session(ticket(201)).unwrap();let(tx,rx)=mpsc::sync_channel(1);
 let ready=prepare(&c,&f,&cap,7,tx).recv_timeout(Duration::from_secs(20)).unwrap().unwrap();
 assert_eq!((ready.ticket,ready.epoch,ready.nonce),(cap.ticket(),cap.epoch(),7));assert_eq!(ready.root,f.root);
 assert_eq!(c.test_panel_epoch(cap.ticket()).unwrap().recv_timeout(Duration::from_secs(5)).unwrap(),None);
 assert!(rx.try_recv().is_err(),"provisional target must not publish before real promotion");
 assert!(c.try_commit_prepared(&cap,8).unwrap().recv_timeout(Duration::from_secs(5)).unwrap().unwrap_err().contains("nonce"));
 let committed=c.try_commit_prepared(&cap,7).unwrap().recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
 assert_eq!((committed.ticket,committed.epoch,committed.nonce),(cap.ticket(),cap.epoch(),7));assert_eq!(committed.root,f.root);
 assert_eq!(c.test_panel_epoch(cap.ticket()).unwrap().recv_timeout(Duration::from_secs(5)).unwrap(),Some(cap.epoch()));
 assert!(c.try_commit_prepared(&cap,7).unwrap().recv_timeout(Duration::from_secs(5)).unwrap().is_err(),"promotion cannot replay");
 ack(c.try_retire(&cap,9).unwrap(),&cap,9);
}
#[test]fn prepared_compact_bad_expected_keeps_existing_panel_and_no_target_output(){
 let f=Fixture::new();let c=f.client("expected");let old=c.new_session(ticket(210)).unwrap();let(cmd,_old_rx)=f.search(&old);c.send_for(&old,cmd).unwrap();barrier(&c);
 let cap=c.new_session(ticket(211)).unwrap();let(tx,rx)=mpsc::sync_channel(1);let mut wrong=f.root.id;wrong.object^=1;
 let result=c.prepare_search_for(&cap,2,f.root.path.clone(),Some(wrong),Scope::Subtree,Cancel::default(),tx,1,ViewOptions::default()).unwrap().recv_timeout(Duration::from_secs(20)).unwrap();
 assert!(result.unwrap_err().contains("RootMismatch"));assert!(rx.try_recv().is_err());
 assert_eq!(c.test_panel_epoch(old.ticket()).unwrap().recv_timeout(Duration::from_secs(5)).unwrap(),Some(old.epoch()));
 assert_eq!(c.test_panel_epoch(cap.ticket()).unwrap().recv_timeout(Duration::from_secs(5)).unwrap(),None);
 ack(c.try_retire(&cap,3).unwrap(),&cap,3);ack(c.try_retire(&old,4).unwrap(),&old,4);
}
#[test]fn prepared_compact_full_enqueue_does_not_consume_cap_and_retire_discards_late_prepare(){
 let f=Fixture::new();let c=f.client("full");let cap=c.new_session(ticket(220)).unwrap();let hold=c.test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();
 for _ in 0..RESPONSE_QUEUE{c.tx.try_send(Input::Barrier(mpsc::sync_channel(1).0)).unwrap();}
 let(tx,_rx)=mpsc::sync_channel(1);assert!(matches!(c.prepare_search_for(&cap,2,f.root.path.clone(),Some(f.root.id),Scope::Subtree,Cancel::default(),tx,1,ViewOptions::default()),Err(RetireError::Full)));
 drop(hold);barrier(&c);
 let hold=c.test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();let(tx,_rx)=mpsc::sync_channel(1);let ready=prepare(&c,&f,&cap,3,tx);
 let retired=c.try_retire(&cap,4).unwrap();drop(hold);ack(retired,&cap,4);barrier(&c);
 assert!(ready.recv_timeout(Duration::from_secs(5)).unwrap().is_err());
 assert_eq!(c.test_panel_epoch(cap.ticket()).unwrap().recv_timeout(Duration::from_secs(5)).unwrap(),None);
}
#[test]fn prepared_compact_full_ui_does_not_hold_source_pause_after_ready(){
 let f=Fixture::new();let c=f.client("pause");let cap=c.new_session(ticket(230)).unwrap();let(tx,rx)=mpsc::sync_channel(1);
 tx.try_send(DirectoryUpdate::Error{ticket:ticket(999),message:"owned full mailbox marker".into()}).unwrap();
 prepare(&c,&f,&cap,5,tx).recv_timeout(Duration::from_secs(20)).unwrap().unwrap();
 let target=f.root.path.clone();let cancel=Cancel::default();let worker_cancel=cancel.clone();let(ptx,prx)=mpsc::sync_channel(1);
 let worker=thread::spawn(move||{let result=file_reads().pause(&[target],&worker_cancel);let _=ptx.send(result);});
 let paused=prx.recv_timeout(Duration::from_secs(20));if paused.is_err(){cancel.cancel();}
 // Always settle the pause worker before asserting, not an external-timeout-only failure.
 worker.join().unwrap();let pause=paused.expect("source pause must release prepared target despite full UI").unwrap();
 assert!(c.try_commit_prepared(&cap,5).unwrap().recv_timeout(Duration::from_secs(5)).unwrap().is_err());
 assert_eq!(c.test_panel_epoch(cap.ticket()).unwrap().recv_timeout(Duration::from_secs(5)).unwrap(),None);
 assert!(matches!(rx.try_recv().unwrap(),DirectoryUpdate::Error{ticket:t,..} if t==ticket(999)));
 drop(pause);ack(c.try_retire(&cap,6).unwrap(),&cap,6);
}
