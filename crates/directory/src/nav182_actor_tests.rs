//! Test-only bounded barriers around the real native lease and actor admission.
//! No hooks or delays are compiled into release builds.
use std::{collections::HashMap,path::{Path,PathBuf},sync::{Arc,Mutex,Condvar,OnceLock,mpsc,atomic::{AtomicUsize,Ordering}},time::{Duration,Instant}};
use fm_contracts::*;
use crate::service::{Client,Command};
#[derive(Clone,Copy,Eq,PartialEq,Hash)]pub(crate)enum Point{NativeIteration,ActorAdmission}
type Gate=Arc<(Mutex<bool>,Condvar)>;
static GATES:OnceLock<Mutex<HashMap<(PathBuf,Point),(mpsc::SyncSender<()>,Gate)>>> = OnceLock::new();
static ACKS:OnceLock<Mutex<HashMap<PathBuf,mpsc::SyncSender<u64>>>>=OnceLock::new();
static COUNTS:OnceLock<Mutex<HashMap<PathBuf,Arc<AtomicUsize>>>>=OnceLock::new();
struct Release(Gate);
impl Release {fn release(&mut self){let(lock,cv)=&*self.0;*lock.lock().unwrap()=true;cv.notify_all();}}
impl Drop for Release {fn drop(&mut self){self.release();}}
fn block(path:&Path,point:Point)->(mpsc::Receiver<()>,Release){let(tx,rx)=mpsc::sync_channel(1);let gate=Arc::new((Mutex::new(false),Condvar::new()));assert!(GATES.get_or_init(Default::default).lock().unwrap().insert((path.to_path_buf(),point),(tx,gate.clone())).is_none());(rx,Release(gate))}
pub(crate)fn hit(path:&Path,point:Point){
 let gate=GATES.get_or_init(Default::default).lock().unwrap().remove(&(path.to_path_buf(),point));
 if let Some((tx,gate))=gate {tx.send(()).unwrap();let(lock,cv)=&*gate;let ready=lock.lock().unwrap();let(_ready,timeout)=cv.wait_timeout_while(ready,Duration::from_secs(5),|ready|!*ready).unwrap();assert!(!timeout.timed_out(),"test barrier was not released");}
}
pub(crate)fn ack(path:&Path,generation:u64){if let Some(tx)=ACKS.get_or_init(Default::default).lock().unwrap().get(path){let _=tx.try_send(generation);}}
pub(crate)fn scan(path:&Path){if let Some(count)=COUNTS.get_or_init(Default::default).lock().unwrap().get(path){count.fetch_add(1,Ordering::SeqCst);}}
fn terminal(rx:&mpsc::Receiver<DirectoryUpdate>,ticket:Ticket)->ViewSummary{
 let until=Instant::now()+Duration::from_secs(6);loop{assert!(Instant::now()<until,"terminal deadline");match rx.recv_timeout(Duration::from_millis(100)){
  Ok(DirectoryUpdate::View(v))if v.ticket==ticket && !matches!(v.state,LoadState::Unknown|LoadState::Loading)=>return v,
  Ok(DirectoryUpdate::Error{ticket:t,message})if t==ticket=>panic!("{message}"),_=>{}}}
}
static EVENTS:OnceLock<Mutex<Vec<String>>>=OnceLock::new();
pub(crate)fn event(s:String){let mut e=EVENTS.get_or_init(Default::default).lock().unwrap();if e.len()<256{e.push(s);}}
fn scenario(scan_before_gap:bool){
 EVENTS.get_or_init(Default::default).lock().unwrap().clear();
 let base=PathBuf::from(std::env::var_os("FM_NAV182_TEST_ROOT").unwrap()).join(format!("order-{}-{}",std::process::id(),scan_before_gap));assert!(!base.exists());let root=base.join("data");std::fs::create_dir_all(&root).unwrap();std::fs::write(root.join("known.txt"),b"known").unwrap();
 let client=Client::start(base.join("cache")).unwrap();let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);let first=Ticket{session:18201,lane:Lane::Directory,generation:1};
 client.send(Command::Open{ticket:first,path:root.clone(),expected:None,cancel:Cancel::default(),reply:tx.clone()}).unwrap();let v=terminal(&rx,first);assert_eq!(v.state,LoadState::Complete);assert_eq!(v.rows,1);
 let(native_entered,mut native_release)=block(&root,Point::NativeIteration);native_entered.recv_timeout(Duration::from_secs(3)).unwrap();
 let(admitted,mut admit_release)=block(&root,Point::ActorAdmission);let(ack_tx,ack_rx)=mpsc::sync_channel(2);ACKS.get_or_init(Default::default).lock().unwrap().insert(root.clone(),ack_tx);
 let count=Arc::new(AtomicUsize::new(0));COUNTS.get_or_init(Default::default).lock().unwrap().insert(root.clone(),count.clone());
 // Open itself closes the prior logical panel. Do not insert public Close on
 // its independent side channel: that can legitimately overtake a later Open.
 let second=Ticket{generation:2,..first};client.send(Command::Open{ticket:second,path:root.clone(),expected:None,cancel:Cancel::default(),reply:tx}).unwrap();admitted.recv_timeout(Duration::from_secs(3)).unwrap();
 // The actor is stopped before submitting the refresh. An immediately ready
 // native scan must have no opportunity to delay the first retained View.
 let cached=rx.try_iter().find_map(|event| match event {
     DirectoryUpdate::View(view) if view.ticket==second=>Some(view),
     _=>None,
 }).expect("the retained View must be in the mailbox before refresh admission");
 assert_eq!(cached.state,LoadState::Loading);
 assert_eq!(cached.cached_rows.len(),1);
 assert_eq!(cached.cached_rows[0].1.id,v.cached_rows[0].1.id);
 assert_eq!(cached.cached_rows[0].1.entry.file,v.cached_rows[0].1.entry.file);
 assert!(!cached.cached_rows[0].1.entry.details.verification.verified());
 if scan_before_gap {
  let(scan_entered,scan_gate)=crate::io_pool::block_test_scan(root.clone());let mut scan_release=Release(scan_gate);admit_release.release();scan_entered.recv_timeout(Duration::from_secs(3)).unwrap();
  native_release.release();assert_eq!(ack_rx.recv_timeout(Duration::from_secs(3)).unwrap(),2);
  scan_release.release();
 } else {
  native_release.release();assert_eq!(ack_rx.recv_timeout(Duration::from_secs(3)).unwrap(),2);admit_release.release();
 }
 let complete=terminal(&rx,second);assert_eq!(complete.state,LoadState::Complete);assert_eq!(complete.rows,1);
 // Observe through the real120ms debounce and subsequent publication. No
 // artificial product delay and no performance claim is based on this window.
 let until=Instant::now()+Duration::from_millis(350);while Instant::now()<until {if let Ok(DirectoryUpdate::View(v))=rx.recv_timeout(Duration::from_millis(10)){assert_eq!(v.ticket,second);assert_eq!(v.rows,1);assert!(!matches!(v.state,LoadState::Failed(_)));}}
 eprintln!("coverage events {:#?}",EVENTS.get().unwrap().lock().unwrap());
 assert_eq!(count.load(Ordering::SeqCst),if scan_before_gap{2}else{1},"actual root scans differ from generation/time coverage");
 client.send(Command::Close(second.session)).unwrap();drop(client);ACKS.get().unwrap().lock().unwrap().remove(&root);COUNTS.get().unwrap().lock().unwrap().remove(&root);
}
#[test]fn nav182_actor_scan_after_gap_covers_it_without_second_scan(){scenario(false);}
#[test]fn nav182_actor_scan_before_gap_cannot_cover_it_and_rescans(){scenario(true);}

pub(crate)fn install_count(path:PathBuf)->Arc<AtomicUsize>{let value=Arc::new(AtomicUsize::new(0));assert!(COUNTS.get_or_init(Default::default).lock().unwrap().insert(path,value.clone()).is_none());value}
pub(crate)fn remove_count(path:&Path){COUNTS.get_or_init(Default::default).lock().unwrap().remove(path);}
pub(crate)fn install_ack(path:PathBuf)->mpsc::Receiver<u64>{let(tx,rx)=mpsc::sync_channel(8);assert!(ACKS.get_or_init(Default::default).lock().unwrap().insert(path,tx).is_none());rx}
pub(crate)fn remove_ack(path:&Path){ACKS.get_or_init(Default::default).lock().unwrap().remove(path);}
