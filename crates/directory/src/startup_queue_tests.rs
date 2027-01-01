use super::*;
fn client()->(Client,Receiver<QueueItem>){let(tx,rx)=mpsc::sync_channel(DIRECTORY_COMMAND_QUEUE);(Client{received:Default::default(),queued_opens:Default::default(),size_epoch:Default::default(),tx,wake:thread::current(),closed:Default::default(),foreground:Arc::new(AtomicU64::new(0)),page_priority:crate::page_priority235::Manager::new(),presentations:Default::default(),shutdown:Default::default(),stopped:Default::default()},rx)}
fn ticket(session:u64,generation:u64)->Ticket{Ticket{session,lane:Lane::Directory,generation}}
fn open(c:&Client,t:Ticket,cancel:Cancel,q:u64)->std::result::Result<bool,String>{let(reply,_)=mpsc::sync_channel(1);let mut options=ViewOptions::default();options.filter=format!("q{q}");c.open_configured(t,"C:/own/root".into(),Some(FileId{volume:1,object:t.session}),cancel,reply,q,options)}
#[test]fn saturated_legacy_open_options_exhibits_half_admission_control(){
 let(c,rx)=client();let t=ticket(1,1);for _ in 0..DIRECTORY_COMMAND_QUEUE-1{c.send(Command::Anchor{ticket:t,row:None,index:0}).unwrap();}
 let(reply,_)=mpsc::sync_channel(1);c.send(Command::Open{ticket:t,path:"C:/own".into(),expected:None,cancel:Cancel::default(),reply}).unwrap();
 assert!(c.send(Command::Options{ticket:t,query_generation:7,options:ViewOptions::default()}).is_err());
 assert_eq!(rx.try_iter().filter(|item|matches!(item.command,Command::Open{..})).count(),1);
}
#[test]fn configured_last_queue_slot_contains_both_halves_and_full_has_no_effect(){
 let(c,rx)=client();let t=ticket(1,1);for _ in 0..DIRECTORY_COMMAND_QUEUE-1{c.send(Command::Anchor{ticket:t,row:None,index:0}).unwrap();}
 assert_eq!(open(&c,t,Cancel::default(),7),Ok(true));let epoch=c.foreground.load(Ordering::Acquire);
 assert_eq!(c.queued_opens.lock().unwrap().len(),1);
 assert_eq!(open(&c,ticket(2,1),Cancel::default(),8),Ok(false));assert_eq!(c.foreground.load(Ordering::Acquire),epoch);
 assert_eq!(c.queued_opens.lock().unwrap().len(),1,"Full must not register configured Open");
 let(reply,_)=mpsc::sync_channel(1);
 assert!(c.send(Command::Open{ticket:ticket(3,1),path:"C:/own/root".into(),expected:None,cancel:Cancel::default(),reply}).is_err());
 assert_eq!(c.queued_opens.lock().unwrap().len(),1,"Full must not register legacy Open");
 for _ in 0..DIRECTORY_COMMAND_QUEUE-1{rx.try_recv().unwrap();}
 let [Some(first),Some(second),None]=rx.try_recv().unwrap().commands().map(|part|part.map(|queued|queued.command)) else{panic!("partial envelope")};
 assert!(matches!(first,Command::Open{ticket,..}if ticket==t));assert!(matches!(second,Command::Options{ticket,query_generation:7,options}if ticket==t&&options.filter=="q7"));assert!(rx.try_recv().is_err());
}
#[test]fn eight_and_thirty_two_configured_restarts_keep_options_and_retry_full(){
 for count in [8,32]{let(c,rx)=client();let t=ticket(999,1);
  // Deterministically hold consumer and saturate; no assumption about scheduler speed.
  for _ in 0..DIRECTORY_COMMAND_QUEUE{c.send(Command::Anchor{ticket:t,row:None,index:0}).unwrap();}
  for session in 1..=count{assert_eq!(open(&c,ticket(session,1),Cancel::default(),session+100),Ok(false));}
  assert!(c.queued_opens.lock().unwrap().is_empty(),"all Full attempts must leave registry empty");
  for _ in 0..DIRECTORY_COMMAND_QUEUE{rx.try_recv().unwrap();}
  for session in 1..=count{assert_eq!(open(&c,ticket(session,1),Cancel::default(),session+100),Ok(true));}
  for session in 1..=count{let [Some(first),Some(second),None]=rx.try_recv().unwrap().commands().map(|part|part.map(|queued|queued.command))else{panic!("missing options")};assert!(matches!(first,Command::Open{ticket,..}if ticket.session==session));assert!(matches!(second,Command::Options{ticket,query_generation,options}if ticket.session==session&&query_generation==session+100&&options.filter==format!("q{}",session+100)));}
 }
}
#[test]fn cancelled_envelope_and_closed_session_do_not_revive_on_retry(){
 let(c,rx)=client();let cancel=Cancel::default();assert_eq!(open(&c,ticket(1,1),cancel.clone(),1),Ok(true));
 cancel.cancel();c.send(Command::Close(1)).unwrap();assert!(rx.try_recv().unwrap().commands().map(|part|part.map(|queued|queued.command)).iter().all(Option::is_none));
 let epoch=c.foreground.load(Ordering::Acquire);assert_eq!(open(&c,ticket(1,2),Cancel::default(),2),Ok(false));assert_eq!(c.foreground.load(Ordering::Acquire),epoch);
 // Actor consumed Close; only a live, explicitly new generation can now enqueue.
 c.closed.lock().unwrap().remove(&1);assert!(open(&c,ticket(1,1),cancel,1).is_err());assert_eq!(open(&c,ticket(1,2),Cancel::default(),9),Ok(true));
 let [Some(_),Some(options),None]=rx.try_recv().unwrap().commands().map(|part|part.map(|queued|queued.command))else{panic!("new generation missing")};assert!(matches!(options,Command::Options{ticket,query_generation:9,..}if ticket.generation==2));
}
#[test]fn disconnected_is_terminal_not_retryable_full(){
 let(c,rx)=client();drop(rx);assert!(open(&c,ticket(1,1),Cancel::default(),1).is_err());
 assert!(c.queued_opens.lock().unwrap().is_empty());
 let(reply,_)=mpsc::sync_channel(1);
 assert!(c.send(Command::Open{ticket:ticket(2,1),path:"C:/own/root".into(),expected:None,cancel:Cancel::default(),reply}).is_err());
 assert!(c.queued_opens.lock().unwrap().is_empty());assert_eq!(c.foreground.load(Ordering::Acquire),0);
}

#[test]
fn close_cancels_dequeued_and_queued_open_envelopes_but_not_later_generation(){
 for configured in [false,true] {
  let(c,rx)=client();let t=ticket(77,1);let(reply,_)=mpsc::sync_channel(1);
  if configured {assert_eq!(open(&c,t,Cancel::default(),3),Ok(true));}
  else {c.send(Command::Open{ticket:t,path:"C:/own/root".into(),expected:None,cancel:Cancel::default(),reply}).unwrap();}
  let dequeued=rx.try_recv().unwrap();
  assert_eq!(open(&c,ticket(77,2),Cancel::default(),4),Ok(true));
  c.send(Command::Close(77)).unwrap();
  // Simulate the actual actor Close drain. Cancellation survives set removal.
  c.closed.lock().unwrap().remove(&77);
  assert!(dequeued.commands().map(|part|part.map(|queued|queued.command)).iter().all(Option::is_none));
  assert!(rx.try_recv().unwrap().commands().map(|part|part.map(|queued|queued.command)).iter().all(Option::is_none));
  assert_eq!(open(&c,ticket(77,3),Cancel::default(),5),Ok(true));
  let [Some(Command::Open{ticket:current,..}),Some(Command::Options{query_generation:5,..}),None]=rx.try_recv().unwrap().commands().map(|part|part.map(|queued|queued.command))else{panic!("fresh generation lost")};
  assert_eq!(current,ticket(77,3));
  assert!(c.queued_opens.lock().unwrap().len()<=DIRECTORY_COMMAND_QUEUE+1);
 }
}

#[test]
fn repeated_enqueue_consume_close_prunes_weak_records_without_session_tombstones(){
 let(c,rx)=client();
 for generation in 1..=100 {
  for configured in [false,true] {
   let t=ticket(700,generation);
   if configured {assert_eq!(open(&c,t,Cancel::default(),generation),Ok(true));}
   else {let(reply,_)=mpsc::sync_channel(1);c.send(Command::Open{ticket:t,path:"C:/own/root".into(),expected:None,cancel:Cancel::default(),reply}).unwrap();}
   assert_eq!(c.queued_opens.lock().unwrap().len(),1);
   let commands=rx.try_recv().unwrap().commands().map(|part|part.map(|queued|queued.command));
   assert!(matches!(&commands[0],Some(Command::Open{ticket,..})if *ticket==t));
   assert!(c.queued_opens.lock().unwrap().iter().all(|(_,flag)|flag.strong_count()==0));
   c.send(Command::Close(t.session)).unwrap();
   assert!(c.queued_opens.lock().unwrap().is_empty(),"Close prunes dead queue-lifetime records");
   assert!(c.closed.lock().unwrap().remove(&t.session));
   assert!(c.closed.lock().unwrap().is_empty());
  }
 }
}
