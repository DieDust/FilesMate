use super::*;
use std::sync::atomic::AtomicU64;
struct Fixture {base:PathBuf,root:LocatedFile}
impl Fixture {
 fn new()->Self{static NEXT:AtomicU64=AtomicU64::new(0);let parent=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root required"));let base=parent.join(format!("s4-compact-admission-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));assert!(!base.exists());std::fs::create_dir(&base).unwrap();let path=base.join("source");std::fs::create_dir(&path).unwrap();Self{base,root:fm_platform_windows::locate(&path).unwrap()}}
 fn client(&self,name:&str)->Client{let mut o=FreshOptions::new(read_scope::ReadBinding::Ordinary,self.root.clone(),self.base.clone(),name.into());o.native_notifications=false;Client::start_fresh_scoped(o).unwrap()}
 fn search(&self,cap:&SessionCap)->(Command,Receiver<DirectoryUpdate>){let(tx,rx)=mpsc::sync_channel(64);(Command::Search{ticket:cap.ticket(),path:self.root.path.clone(),expected:Some(self.root.id),scope:Scope::Subtree,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply:tx},rx)}
}
fn ticket(n:u64)->Ticket{Ticket{session:n,lane:Lane::Directory,generation:1}}
fn barrier(c:&Client){let end=Instant::now()+Duration::from_secs(10);loop{if let Ok(rx)=c.test_dispatch_barrier(){rx.recv_timeout(end.saturating_duration_since(Instant::now())).unwrap();break}assert!(Instant::now()<end);thread::sleep(Duration::from_millis(1));}}
fn ack(rx:Receiver<Result<RetireAck,String>>,cap:&SessionCap,n:u64){assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap().unwrap(),RetireAck{ticket:cap.ticket(),nonce:n,epoch:cap.epoch()})}
#[test]
fn compact_cap_retire_before_queued_search_prevents_resurrection_and_replies_capture(){
 let f=Fixture::new();let c=f.client("cache");let hold=c.test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();
 let cap=c.new_session(ticket(1)).unwrap();let(cmd,rx)=f.search(&cap);c.send_for(&cap,cmd).unwrap();
 let(tx,capture)=mpsc::sync_channel(1);c.send_for(&cap,Command::Directory(DirectoryCommand::CaptureSelection{ticket:cap.ticket(),revision:1,expected_selection_revision:1,request:4,one:None,reply:tx})).unwrap();
 let(tx,memory)=mpsc::sync_channel(1);c.send_for(&cap,Command::Directory(DirectoryCommand::CaptureMemory{ticket:cap.ticket(),revision:None,request:5,fractional_ratio:0.0,reply:tx})).unwrap();
 let retire=c.try_retire(&cap,7).unwrap();assert!(c.send_for(&cap,Command::Directory(DirectoryCommand::Page{ticket:cap.ticket(),revision:1,start:0})).is_err());drop(hold);ack(retire,&cap,7);barrier(&c);
 assert_eq!(c.test_panel_epoch(cap.ticket()).unwrap().recv_timeout(Duration::from_secs(5)).unwrap(),None);
 assert!(matches!(capture.recv_timeout(Duration::from_secs(5)).unwrap(),DirectoryUpdate::Captured{result:Err(_),..}));
 assert!(matches!(memory.recv_timeout(Duration::from_secs(5)).unwrap(),DirectoryUpdate::MemoryCaptured{result:Err(_),..}));
 assert!(rx.try_iter().all(|e|matches!(e,DirectoryUpdate::Error{..})),"retired queued Search must never install a View");
}
#[test]
fn compact_cap_same_ticket_new_epoch_survives_old_retirement(){
 let f=Fixture::new();let c=f.client("cache");let old=c.new_session(ticket(2)).unwrap();let(cmd,_old)=f.search(&old);c.send_for(&old,cmd).unwrap();barrier(&c);
 let new=c.new_session(ticket(2)).unwrap();assert_ne!(old.epoch(),new.epoch());let(cmd,rx)=f.search(&new);c.send_for(&new,cmd).unwrap();barrier(&c);ack(c.try_retire(&old,1).unwrap(),&old,1);
 assert_eq!(c.test_panel_epoch(new.ticket()).unwrap().recv_timeout(Duration::from_secs(5)).unwrap(),Some(new.epoch()));
 assert!(rx.try_iter().any(|e|matches!(e,DirectoryUpdate::IndexBackend{..})));ack(c.try_retire(&new,2).unwrap(),&new,2);
}
#[test]
fn compact_cap_slots_recycle_more_than_32_distinct_sessions_with_old_caps_retained(){
 let f=Fixture::new();let c=f.client("cache");let mut retired=Vec::new();
 for n in 0..70{let cap=c.new_session(ticket(100+n)).unwrap();let(cmd,_rx)=f.search(&cap);c.send_for(&cap,cmd).unwrap();barrier(&c);ack(c.try_retire(&cap,n).unwrap(),&cap,n);retired.push(cap);}
 for cap in &retired{assert!(c.send_for(cap,Command::Directory(DirectoryCommand::Page{ticket:cap.ticket(),revision:0,start:0})).is_err());}
 let current=(0..32).map(|n|c.new_session(ticket(1000+n)).unwrap()).collect::<Vec<_>>();assert!(c.new_session(ticket(2000)).is_err());drop(current);assert!(c.new_session(ticket(2001)).is_ok());
}
#[test]
fn compact_cap_foreign_mismatch_and_full_queue_do_not_consume_new_cap(){
 let f=Fixture::new();let c=f.client("cache");let other=f.client("other");let cap=c.new_session(ticket(3)).unwrap();
 let(cmd,_)=f.search(&cap);assert!(other.send_for(&cap,cmd).is_err());assert!(matches!(other.try_retire(&cap,1),Err(RetireError::Rejected(_))));
 assert!(c.send_for(&cap,Command::Directory(DirectoryCommand::Close(cap.ticket().session))).is_err());
 let hold=c.test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();
 for _ in 0..RESPONSE_QUEUE{c.tx.try_send(Input::Barrier(mpsc::sync_channel(1).0)).unwrap();}
 let(cmd,_)=f.search(&cap);assert!(c.send_for(&cap,cmd).is_err());drop(hold);
 let end=std::time::Instant::now()+Duration::from_secs(5);loop{let(cmd,_)=f.search(&cap);if c.send_for(&cap,cmd).is_ok(){break}assert!(std::time::Instant::now()<end);thread::sleep(Duration::from_millis(2));}
 barrier(&c);ack(c.try_retire(&cap,2).unwrap(),&cap,2);
}

#[test]
fn compact_cap_retire_discards_full_mailbox_pending_not_new_epoch(){
 let f=Fixture::new();let c=f.client("cache");let old=c.new_session(ticket(8)).unwrap();
 let(tx,rx)=mpsc::sync_channel(1);tx.try_send(DirectoryUpdate::Error{ticket:old.ticket(),message:"mailbox sentinel".into()}).unwrap();
 let(mut cmd,_)=f.search(&old);if let Command::Search{reply,..}=&mut cmd{*reply=tx;}
 c.send_for(&old,cmd).unwrap();barrier(&c); // IndexBackend is necessarily actor-pending.
 let new=c.new_session(old.ticket()).unwrap();let(cmd,newrx)=f.search(&new);c.send_for(&new,cmd).unwrap();barrier(&c);
 ack(c.try_retire(&old,88).unwrap(),&old,88);
 assert!(matches!(rx.try_recv().unwrap(),DirectoryUpdate::Error{message,..} if message=="mailbox sentinel"));
 barrier(&c);assert!(rx.try_recv().is_err(),"retired actor-pending output must not flush after ACK");
 assert_eq!(c.test_panel_epoch(new.ticket()).unwrap().recv_timeout(Duration::from_secs(5)).unwrap(),Some(new.epoch()));
 assert!(newrx.try_iter().any(|e|matches!(e,DirectoryUpdate::IndexBackend{..})));
 ack(c.try_retire(&new,89).unwrap(),&new,89);
}
#[test]
fn compact_cap_mode_is_fixed_at_creation_and_legacy_stays_legacy(){
 let f=Fixture::new();let scoped=f.client("scoped");let cap=scoped.new_session(ticket(9)).unwrap();
 let(cmd,_)=f.search(&cap);assert!(scoped.send(cmd).is_err());assert!(scoped.send(Command::Directory(DirectoryCommand::Close(9))).is_err());
 ack(scoped.try_retire(&cap,1).unwrap(),&cap,1);let(cmd,_)=f.search(&cap);assert!(scoped.send(cmd).is_err());
 let mut o=FreshOptions::new(read_scope::ReadBinding::Ordinary,f.root.clone(),f.base.clone(),"legacy".into());o.native_notifications=false;
 let legacy=Client::start_fresh(o).unwrap();assert!(legacy.new_session(ticket(9)).is_err());let(cmd,rx)=f.search(&cap);legacy.send(cmd).unwrap();barrier(&legacy);assert!(rx.try_iter().any(|e|matches!(e,DirectoryUpdate::IndexBackend{..})));
}

#[test]
fn compact_cap_queued_restore_rejection_reaches_original_full_mailbox(){
 let f=Fixture::new();let c=f.client("cache");let hold=c.test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();
 let cap=c.new_session(ticket(10)).unwrap();let(tx,rx)=mpsc::sync_channel(1);tx.try_send(DirectoryUpdate::Error{ticket:cap.ticket(),message:"sentinel".into()}).unwrap();
 let(mut cmd,_)=f.search(&cap);if let Command::Search{reply,..}=&mut cmd{*reply=tx;}c.send_for(&cap,cmd).unwrap();
 let memory=fm_contracts::ViewMemory{schema:0,root:f.root.clone(),options:ViewOptions::default(),query_scope:None,selected:vec![],expanded:vec![],parents:vec![],primary:None,anchor:None,anchor_index:0,fractional_ratio:0.0,state:LoadState::Complete};
 c.send_for(&cap,Command::Directory(DirectoryCommand::RestoreMemory{ticket:cap.ticket(),request:99,memory})).unwrap();
 let retire=c.try_retire(&cap,1).unwrap();drop(hold);ack(retire,&cap,1);barrier(&c);
 assert!(matches!(rx.recv_timeout(Duration::from_secs(5)).unwrap(),DirectoryUpdate::Error{message,..}if message=="sentinel"));
 let end=Instant::now()+Duration::from_secs(5);loop{match rx.recv_timeout(end.saturating_duration_since(Instant::now())).unwrap(){DirectoryUpdate::MemoryRestored{request:99,result:Err(_),..}=>break,DirectoryUpdate::Error{..}=>{},_=>panic!("old queued Search resurrected")}}
}

#[test]
fn compact_cap_pause_release_nonempty_resume_rejected_empty_releases_guard(){
 let f=Fixture::new();let c=f.client("cache");let cap=c.new_session(ticket(11)).unwrap();let(cmd,_rx)=f.search(&cap);c.send_for(&cap,cmd).unwrap();barrier(&c);
 let unrelated=f.base.join("pause-only");std::fs::create_dir(&unrelated).unwrap();let pause=file_reads().pause(std::slice::from_ref(&unrelated),&Cancel::default()).unwrap();
 let mut newer=cap.ticket();newer.generation+=1;
 assert!(c.send(Command::ReleaseReadPause{guard:pause,paths:vec![],resume:vec![(newer,Cancel::default())]}).is_err());
 assert_eq!(c.test_panel_epoch(cap.ticket()).unwrap().recv_timeout(Duration::from_secs(5)).unwrap(),Some(cap.epoch()));
 let pause=file_reads().pause(std::slice::from_ref(&unrelated),&Cancel::default()).unwrap();assert!(file_reads().paused(&unrelated,true));
 c.send(Command::ReleaseReadPause{guard:pause,paths:vec![],resume:vec![]}).unwrap();let end=Instant::now()+Duration::from_secs(5);while file_reads().paused(&unrelated,true){assert!(Instant::now()<end);thread::sleep(Duration::from_millis(1));}
 ack(c.try_retire(&cap,1).unwrap(),&cap,1);
 let mut o=FreshOptions::new(read_scope::ReadBinding::Ordinary,f.root.clone(),f.base.clone(),"legacy".into());o.native_notifications=false;let legacy=Client::start_fresh(o).unwrap();let(cmd,_)=f.search(&cap);legacy.send(cmd).unwrap();barrier(&legacy);
 let pause=file_reads().pause(std::slice::from_ref(&unrelated),&Cancel::default()).unwrap();legacy.send(Command::ReleaseReadPause{guard:pause,paths:vec![],resume:vec![(newer,Cancel::default())]}).unwrap();
}
#[test]
fn compact_cap_accepted_restore_full_mailbox_survives_retire_and_replacement(){
 for replace in [false,true]{
  let f=Fixture::new();let mut o=FreshOptions::new(read_scope::ReadBinding::Ordinary,f.root.clone(),f.base.clone(),"cache".into());o.native_notifications=false;
  let gate=Arc::new(AtomicBool::new(true));let c=Client::start_inner(o,None,true,Some(gate.clone())).unwrap();
  let cap=c.new_session(ticket(12)).unwrap();let(tx,rx)=mpsc::sync_channel(1);let(mut cmd,_)=f.search(&cap);if let Command::Search{reply,..}=&mut cmd{*reply=tx;}c.send_for(&cap,cmd).unwrap();barrier(&c);
  let memory=fm_contracts::ViewMemory{schema:fm_contracts::VIEW_MEMORY_SCHEMA,root:f.root.clone(),options:ViewOptions::default(),query_scope:None,selected:vec![],expanded:vec![],parents:vec![],primary:None,anchor:None,anchor_index:0,fractional_ratio:0.0,state:LoadState::Complete};
  c.send_for(&cap,Command::Directory(DirectoryCommand::RestoreMemory{ticket:cap.ticket(),request:100,memory})).unwrap();barrier(&c);
  let next=if replace{let new=c.new_session(cap.ticket()).unwrap();let(cmd,_)=f.search(&new);c.send_for(&new,cmd).unwrap();barrier(&c);Some(new)}else{None};
  ack(c.try_retire(&cap,1).unwrap(),&cap,1);assert!(c.send_for(&cap,Command::Directory(DirectoryCommand::Page{ticket:cap.ticket(),revision:0,start:0})).is_err());
  // The old one-slot mailbox still holds IndexBackend; the accepted restore
  // terminal must survive separately and arrive after that mailbox is drained.
  assert!(matches!(rx.recv_timeout(Duration::from_secs(5)).unwrap(),DirectoryUpdate::IndexBackend{..}));
  let end=Instant::now()+Duration::from_secs(5);loop{match rx.recv_timeout(end.saturating_duration_since(Instant::now())).unwrap(){DirectoryUpdate::MemoryRestored{request:100,result:Err(_),..}=>break,DirectoryUpdate::View(_)=>{},_=>panic!("unexpected old completion")}}
  if let Some(new)=next{ack(c.try_retire(&new,2).unwrap(),&new,2)}gate.store(false,Ordering::Release);
 }
}

#[test]
fn compact_cap_inflight_success_and_full_pending_complete_as_errors(){
 for memory in [false,true]{for inflight in [false,true]{
  let f=Fixture::new();let c=f.client("cache");let cap=c.new_session(ticket(13)).unwrap();let(mut cmd,updates)=f.search(&cap);let Command::Search{options,..}=&mut cmd else{unreachable!()};options.query=Some("".into());c.send_for(&cap,cmd).unwrap();
  let end=Instant::now()+Duration::from_secs(10);let view=loop{if let DirectoryUpdate::View(v)=updates.recv_timeout(end.saturating_duration_since(Instant::now())).unwrap(){if matches!(v.state,LoadState::Complete|LoadState::Empty){break v}}};
  // Establish a valid real memory result before testing retirement conversion.
  let(pre_tx,pre_reply)=mpsc::sync_channel(1);
  c.send_for(&cap,Command::Directory(DirectoryCommand::CaptureMemory{ticket:cap.ticket(),revision:Some(view.revision),request:199,fractional_ratio:0.0,reply:pre_tx})).unwrap();
  let prerequisite=pre_reply.recv_timeout(Duration::from_secs(5)).unwrap();
  match &prerequisite{
   DirectoryUpdate::MemoryCaptured{ticket,revision,request:199,result:Ok(snapshot)}=>{
    assert_eq!(*ticket,cap.ticket());assert_eq!(*revision,view.revision);
    snapshot.validate().unwrap();assert_eq!(snapshot.query_scope,Some(1));assert_eq!(snapshot.options.query.as_deref(),Some(""));
   },
   _=>panic!("memory prerequisite failed: memory={memory} inflight={inflight} event={prerequisite:?}"),
  }
  let(tx,reply)=mpsc::sync_channel(1);tx.try_send(DirectoryUpdate::Error{ticket:cap.ticket(),message:"sentinel".into()}).unwrap();
  let hold=if inflight{Some(c.test_hold_next_completion().unwrap())}else{None};
  let command=if memory{DirectoryCommand::CaptureMemory{ticket:cap.ticket(),revision:Some(view.revision),request:200,fractional_ratio:0.0,reply:tx}}else{DirectoryCommand::CaptureSelection{ticket:cap.ticket(),revision:view.revision,expected_selection_revision:view.selection_revision,request:200,one:None,reply:tx}};
  c.send_for(&cap,Command::Directory(command)).unwrap();
  if let Some(h)=hold.as_ref(){h.wait_entered(Duration::from_secs(5)).unwrap()}else{barrier(&c)}
  let retired=c.try_retire(&cap,1).unwrap();drop(hold);ack(retired,&cap,1);
  assert!(matches!(reply.recv_timeout(Duration::from_secs(5)).unwrap(),DirectoryUpdate::Error{message,..}if message=="sentinel"));
  let event=reply.recv_timeout(Duration::from_secs(5)).unwrap();
  if memory{assert!(matches!(&event,DirectoryUpdate::MemoryCaptured{request:200,result:Err(e),..}if e.contains("retired before reply")),"memory={memory} inflight={inflight} event={event:?}")}else{assert!(matches!(&event,DirectoryUpdate::Captured{request:200,result:Err(e),..}if e.contains("retired before reply")),"memory={memory} inflight={inflight} event={event:?}")}
 }}
}

#[test]
fn compact_cap_queued_navigation_restore_retirement_keeps_typed_full_mailbox_terminal(){
 let f=Fixture::new();let c=f.client("cache");let hold=c.test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();
 let cap=c.new_session(ticket(71)).unwrap();let(tx,rx)=mpsc::sync_channel(1);tx.try_send(DirectoryUpdate::Error{ticket:cap.ticket(),message:"sentinel".into()}).unwrap();
 let(mut cmd,_)=f.search(&cap);if let Command::Search{reply,..}=&mut cmd{*reply=tx;}c.send_for(&cap,cmd).unwrap();
 let memory=fm_contracts::ViewMemory{schema:0,root:f.root.clone(),options:ViewOptions::default(),query_scope:None,selected:vec![],expanded:vec![],parents:vec![],primary:None,anchor:None,anchor_index:0,fractional_ratio:0.0,state:LoadState::Complete};
 c.send_for(&cap,Command::Directory(DirectoryCommand::RestoreSelectionMemory{ticket:cap.ticket(),request:772,memory:memory.clone()})).unwrap();
 let retire=c.try_retire(&cap,73).unwrap();drop(hold);ack(retire,&cap,73);barrier(&c);
 assert!(matches!(rx.recv_timeout(Duration::from_secs(5)).unwrap(),DirectoryUpdate::Error{message,..}if message=="sentinel"));
 let end=Instant::now()+Duration::from_secs(5);loop{match rx.recv_timeout(end.saturating_duration_since(Instant::now())).unwrap(){DirectoryUpdate::MemoryRestored{ticket:t,request:772,result:Err(message)}=>{assert_eq!(t,cap.ticket());assert!(message.contains("retired"),"{message}");break},DirectoryUpdate::Error{..}=>{},other=>panic!("old Search resurrected: {other:?}")}}
 assert_eq!(c.test_panel_epoch(cap.ticket()).unwrap().recv_timeout(Duration::from_secs(5)).unwrap(),None);
 assert!(c.send_for(&cap,Command::Directory(DirectoryCommand::RestoreSelectionMemory{ticket:cap.ticket(),request:773,memory})).is_err());
}

#[path="compact_prepared_panel_tests.rs"] mod prepared_tests;
