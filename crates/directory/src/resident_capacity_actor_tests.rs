//! Real actor budget tests; not a GUI/multi-window or native-resource benchmark.
use super::*;
use std::{fs,sync::mpsc,time::{Instant,Duration}};
fn next_event(rx:&mpsc::Receiver<DirectoryUpdate>,ticket:Ticket)->DirectoryUpdate {
 let end=Instant::now()+Duration::from_secs(30);
 loop {let event=rx.recv_timeout(end.saturating_duration_since(Instant::now())).expect("bounded actor response");
  match &event {DirectoryUpdate::View(v) if v.ticket==ticket&&matches!(v.state,LoadState::Complete|LoadState::Empty|LoadState::Partial(_))=>return event,
   DirectoryUpdate::Error{ticket:t,..}if *t==ticket=>return event,_=>{}}
 }
}
#[test]fn thirty_two_actor_slots_refuse_extra_then_close_and_retry_exact_identity(){
 let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
 let base=std::env::temp_dir().join(format!("fm-resident-capacity-{}-{stamp}",std::process::id()));assert!(!base.exists());fs::create_dir_all(&base).unwrap();
 let client=Client::start(base.join("cache")).unwrap();let mut roots=Vec::new();let mut replies=Vec::new();
 for i in 0..=DIRECTORY_PANELS {
  let path=base.join(format!("root-{i:02}"));fs::create_dir(&path).unwrap();fs::write(path.join("sentinel.txt"),format!("owned-{i}")).unwrap();
  let file=fm_platform_windows::locate(&path).unwrap();let ticket=Ticket{session:900_000+i as u64,lane:Lane::Directory,generation:1};
  let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
  client.send(Command::Open{ticket,path,expected:Some(file.id),cancel:Cancel::default(),reply:tx.clone()}).unwrap();
  let event=next_event(&rx,ticket);
  if i<DIRECTORY_PANELS {assert!(matches!(event,DirectoryUpdate::View(v) if v.root_file.as_ref()==Some(&file)));}
  else {assert!(matches!(event,DirectoryUpdate::Error{message,..}if message==DIRECTORY_CAPACITY_ERROR));}
  roots.push((ticket,file));replies.push((tx,rx));
 }
 client.send(Command::Close(roots[0].0.session)).unwrap();
 let(ticket,file)=&roots[DIRECTORY_PANELS];let retry=Ticket{generation:2,..*ticket};
 client.send(Command::Open{ticket:retry,path:file.path.clone(),expected:Some(file.id),cancel:Cancel::default(),reply:replies[DIRECTORY_PANELS].0.clone()}).unwrap();
 assert!(matches!(next_event(&replies[DIRECTORY_PANELS].1,retry),DirectoryUpdate::View(v)if v.root_file.as_ref()==Some(file)));
 for (ticket,_) in roots.iter().skip(1) {let _=client.send(Command::Close(ticket.session));}
 // Own fixture retained for host supervisor integrity/resource inspection.
}

/// Five real actor batches, each with 32 DISTINCT roots plus an over-capacity
/// request. One absolute deadline includes setup, every wait, refusal and retry.
/// This tests reusable logical capacity, not native thread join/handle release.
#[test]
fn five_distinct_root_batches_reuse_all_slots_and_preserve_survivors_after_refusal(){
 const ROUNDS:usize=5;
 let deadline=Instant::now()+Duration::from_secs(180);
 let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
 let base=std::env::temp_dir().join(format!("fm-resident-reuse-{}-{stamp}",std::process::id()));
 assert!(!base.exists());fs::create_dir(&base).unwrap();
 let client=Client::start(base.join("cache")).unwrap();
 fn terminal(rx:&mpsc::Receiver<DirectoryUpdate>,ticket:Ticket,query:u64,deadline:Instant)->DirectoryUpdate{
  loop {
   let remaining=deadline.checked_duration_since(Instant::now()).expect("entire five-batch test deadline exceeded");
   let update=rx.recv_timeout(remaining).expect("actor did not reach terminal before total deadline");
   match &update {
    DirectoryUpdate::Error{ticket:t,..}if *t==ticket=>return update,
    DirectoryUpdate::View(v)if v.ticket==ticket&&v.query_generation==query
      &&matches!(v.state,LoadState::Complete|LoadState::Empty|LoadState::Partial(_))=>return update,
    _=>{}
   }
  }
 }
 fn verify(update:DirectoryUpdate,file:&LocatedFile){
  let DirectoryUpdate::View(view)=update else{panic!("expected accepted root View, got error")};
  assert_eq!(view.root_file.as_ref(),Some(file));assert_eq!(view.rows,1);
  assert!(matches!(view.state,LoadState::Complete),"small fixture must complete, not partial");
  assert!(view.cached_rows.iter().any(|(_,row)|row.entry.file.path==file.path.join("sentinel.txt")));
 }
 for round in 0..ROUNDS {
  assert!(Instant::now()<deadline,"total setup deadline");
  let mut roots=Vec::new();let mut replies=Vec::new();let query=100+round as u64*10;
  for slot in 0..=DIRECTORY_PANELS {
   assert!(Instant::now()<deadline,"total fixture deadline");
   let path=base.join(format!("batch-{round}-root-{slot}"));fs::create_dir(&path).unwrap();
   fs::write(path.join("sentinel.txt"),format!("owned batch={round} slot={slot}")).unwrap();
   let file=fm_platform_windows::locate(&path).unwrap();
   let ticket=Ticket{session:910_000+(round*(DIRECTORY_PANELS+1)+slot) as u64,lane:Lane::Directory,generation:1};
   let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
   // Sequential actual actor terminal waits ensure this test is not the separate
   // saturated UI producer test. open_configured uses the real atomic envelope.
   assert_eq!(client.open_configured(ticket,path,Some(file.id),Cancel::default(),tx.clone(),query,ViewOptions::default()),Ok(true));
   let update=terminal(&rx,ticket,query,deadline);
   if slot<DIRECTORY_PANELS {verify(update,&file);}else{
    assert!(matches!(update,DirectoryUpdate::Error{ticket:t,message}if t==ticket&&message==DIRECTORY_CAPACITY_ERROR));
   }
   roots.push((ticket,file));replies.push((tx,rx));
  }
  // Refusal must not evict/corrupt any original panel. A NEW query publication
  // from each old panel proves it is still reachable; no cached pre-refusal View
  // can satisfy this generation. No root-file/path-only fallback is accepted.
  for slot in 0..DIRECTORY_PANELS {
   let(ticket,file)=&roots[slot];
   client.send(Command::Options{ticket:*ticket,query_generation:query+1,options:ViewOptions::default()}).unwrap();
   verify(terminal(&replies[slot].1,*ticket,query+1,deadline),file);
   assert_eq!(fs::read(file.path.join("sentinel.txt")).unwrap(),format!("owned batch={round} slot={slot}").as_bytes());
  }
  // Reuse the refused session with a NEW generation after one exact Close.
  client.send(Command::Close(roots[0].0.session)).unwrap();
  let(ticket,file)=&roots[DIRECTORY_PANELS];let retry=Ticket{generation:2,..*ticket};
  assert_eq!(client.open_configured(retry,file.path.clone(),Some(file.id),Cancel::default(),replies[DIRECTORY_PANELS].0.clone(),query+2,ViewOptions::default()),Ok(true));
  verify(terminal(&replies[DIRECTORY_PANELS].1,retry,query+2,deadline),file);
  // Original slot0 is already closed. Close the remaining31 plus replacement.
  for (ticket,_) in roots.iter().skip(1){client.send(Command::Close(ticket.session)).unwrap();}
  // Next round's32 new distinct roots prove prior full-batch capacity reuse.
 }
 assert!(Instant::now()<deadline);
 // Final Close requests were accepted; no native join/slot-free receipt asserted.
 // Own165 small directories retained for the external owned-process supervisor.
}
