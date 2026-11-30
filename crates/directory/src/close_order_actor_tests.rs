//! Exact real-actor ordering test. No sleeps, retry or increased budgets.
use super::*;
use std::sync::Mutex;
struct Gate {ticket:Ticket, entered:mpsc::SyncSender<()>, release:mpsc::Receiver<()>}
static GATE:Mutex<Option<Gate>>=Mutex::new(None);
struct ResetGate;
impl Drop for ResetGate {fn drop(&mut self){if let Ok(mut gate)=GATE.lock(){gate.take();}}}
pub(super) fn before_dispatch(item:&QueueItem){
 let Command::Open{ticket,..}=&item.command else{return};
 let gate={let mut gate=GATE.lock().unwrap();
  if gate.as_ref().is_some_and(|g|g.ticket==*ticket){gate.take()}else{None}};
 if let Some(gate)=gate {gate.entered.send(()).unwrap();gate.release.recv_timeout(Duration::from_secs(30)).expect("test barrier not released");}
}
#[test]
fn close_returned_during_dequeued_open_releases_slot_before_admission(){
 let deadline=Instant::now()+Duration::from_secs(60);
 let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
 let base=std::env::temp_dir().join(format!("fm-close-order-{}-{nonce}",std::process::id()));
 std::fs::create_dir(&base).unwrap();
 let client=Client::start(base.join("cache")).unwrap();let mut roots=Vec::new();let mut replies=Vec::new();
 fn terminal(rx:&Receiver<DirectoryUpdate>,ticket:Ticket,deadline:Instant)->DirectoryUpdate{
  loop {let update=rx.recv_timeout(deadline.checked_duration_since(Instant::now()).expect("total test deadline")).unwrap();
   match &update {DirectoryUpdate::Error{ticket:t,..}if *t==ticket=>return update,
    DirectoryUpdate::View(v)if v.ticket==ticket&&v.query_generation==77&&matches!(v.state,LoadState::Complete)=>return update,_=>{}}
  }
 }
 for slot in 0..=DIRECTORY_PANELS {
  let path=base.join(format!("root-{slot}"));std::fs::create_dir(&path).unwrap();std::fs::write(path.join("sentinel"),b"owned").unwrap();
  let file=fm_platform_windows::locate(&path).unwrap();let ticket=Ticket{session:981000+slot as u64,lane:Lane::Directory,generation:1};
  let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);roots.push((ticket,file));replies.push((tx,rx));
 }
 for slot in 0..DIRECTORY_PANELS {
  let(ticket,file)=&roots[slot];assert_eq!(client.open_configured(*ticket,file.path.clone(),Some(file.id),Cancel::default(),replies[slot].0.clone(),77,ViewOptions::default()),Ok(true));
  let event=terminal(&replies[slot].1,*ticket,deadline);
  assert!(matches!(event,DirectoryUpdate::View(v)if v.root_file.as_ref()==Some(file)));
 }
 let _reset_gate=ResetGate;
 let(entered_tx,entered_rx)=mpsc::sync_channel(1);let(release_tx,release_rx)=mpsc::sync_channel(1);
 let(ticket,file)=&roots[DIRECTORY_PANELS];
 *GATE.lock().unwrap()=Some(Gate{ticket:*ticket,entered:entered_tx,release:release_rx});
 assert_eq!(client.open_configured(*ticket,file.path.clone(),Some(file.id),Cancel::default(),replies[DIRECTORY_PANELS].0.clone(),77,ViewOptions::default()),Ok(true));
 entered_rx.recv_timeout(deadline.checked_duration_since(Instant::now()).unwrap()).unwrap();
 // Actor has dequeued Open AFTER its old top-of-loop Close drain. Close must
 // complete synchronously before releasing this exact production dispatch.
 client.send(Command::Close(roots[0].0.session)).unwrap();release_tx.send(()).unwrap();
 let result=terminal(&replies[DIRECTORY_PANELS].1,*ticket,deadline);
 match result {DirectoryUpdate::View(v)=>assert_eq!(v.root_file.as_ref(),Some(file)),
  DirectoryUpdate::Error{ticket,message}=>panic!("Close returned before dispatch but admission failed {ticket:?}: {message}"),_=>unreachable!()}
 for(ticket,_)in roots.iter().skip(1){client.send(Command::Close(ticket.session)).unwrap();}
 // Fixture retained; logical reuse only, not native handle/join proof.
}
