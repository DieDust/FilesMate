//! Deterministic tests over real owned native watches and directory actor.
//! All hooks are cfg(test); they are absent from product binaries.
use fm_contracts::*;
use crate::service::{Client,Command};
use std::{collections::HashMap,path::{Path,PathBuf},sync::{Arc,Mutex,Condvar,OnceLock,mpsc,atomic::{AtomicU64,Ordering}},time::{Duration,Instant}};
type Gate=Arc<(Mutex<bool>,Condvar)>;
struct Release(Gate);
impl Release{fn release(&self){let(l,c)=&*self.0;*l.lock().unwrap()=true;c.notify_all();}}
impl Drop for Release{fn drop(&mut self){self.release();}}
#[derive(Clone,Copy)]pub(crate)enum Injected{NativeOverflow,ModeGap(u64)}
static INJECT:OnceLock<Mutex<HashMap<PathBuf,Injected>>>=OnceLock::new();
static REFRESH:OnceLock<Mutex<HashMap<u64,Vec<serde_json::Value>>>>=OnceLock::new();
static EVENTS:OnceLock<Mutex<HashMap<u64,mpsc::SyncSender<()>>>>=OnceLock::new();
static NEXT:AtomicU64=AtomicU64::new(19600);
pub(crate)fn take_losses(paths:&[PathBuf])->Vec<(PathBuf,Injected)>{let mut q=INJECT.get_or_init(Default::default).lock().unwrap();paths.iter().filter_map(|p|q.remove(p).map(|k|(p.clone(),k))).collect()}
// Directory clients in other suites reuse session numbers. Only collect events
// for active watch fixtures, including callbacks that race the open/close.
const MAX_REFRESHES: usize = 32;
struct RefreshLog(u64);
impl RefreshLog {
    fn register(session: u64) -> Self {
        let prior = REFRESH.get_or_init(Default::default).lock().unwrap().insert(session, Vec::new());
        assert!(prior.is_none(), "duplicate watch fixture session");
        Self(session)
    }
}
impl Drop for RefreshLog {
    fn drop(&mut self) {
        let entries = REFRESH.get().unwrap().lock().unwrap().remove(&self.0);
        if !std::thread::panicking() {
            assert!(entries.unwrap().len() <= MAX_REFRESHES, "unexpected native refresh loop");
        }
    }
}
pub(crate) fn refreshed(ticket: Ticket, causes: serde_json::Value) {
    let Some(logs) = REFRESH.get() else { return };
    let mut logs = logs.lock().unwrap();
    if let Some(entries) = logs.get_mut(&ticket.session) {
        // Keep one overflow marker. Fail on the test thread without poisoning
        // the shared lock or taking down an unrelated directory actor.
        if entries.len() <= MAX_REFRESHES {
            entries.push(causes);
        }
    }
}
#[test]
fn late_refreshes_do_not_recreate_retired_sessions() {
    let session = NEXT.fetch_add(1, Ordering::SeqCst);
    let ticket = Ticket { session, lane: Lane::Directory, generation: 1 };
    {
        let _log = RefreshLog::register(session);
        refreshed(ticket, serde_json::Value::Null);
        let n = REFRESH.get().unwrap().lock().unwrap()[&session].len();
        assert_eq!(n, 1);
    }
    for _ in 0..=MAX_REFRESHES {
        refreshed(ticket, serde_json::Value::Null);
    }
    let leaked = REFRESH.get().unwrap().lock().unwrap().contains_key(&session);
    assert!(!leaked);
}
pub(crate)fn event(ticket:Ticket){if let Some(tx)=EVENTS.get_or_init(Default::default).lock().unwrap().get(&ticket.session){let _=tx.try_send(());}}
fn terminal(rx:&mpsc::Receiver<DirectoryUpdate>,ticket:Ticket)->ViewSummary{let until=Instant::now()+Duration::from_secs(8);loop{assert!(Instant::now()<until,"native terminal deadline");match rx.recv_timeout(Duration::from_millis(50)){Ok(DirectoryUpdate::View(v))if v.ticket==ticket&&!matches!(v.state,LoadState::Unknown|LoadState::Loading)=>return v,Ok(DirectoryUpdate::Error{ticket:t,message})if t==ticket=>panic!("{message}"),_=>{}}}}
struct Fixture{_refresh_log:RefreshLog,base:PathBuf,root:PathBuf,client:Client,rx:mpsc::Receiver<DirectoryUpdate>,ticket:Ticket,view:ViewSummary,counts:Vec<(PathBuf,Arc<std::sync::atomic::AtomicUsize>)>}
impl Fixture{
 fn new(label:&str)->Self{Self::layout(label,true)}
 fn flat(label:&str)->Self{Self::layout(label,false)}
 fn layout(label:&str,nested:bool)->Self{let id=NEXT.fetch_add(1,Ordering::SeqCst);let _refresh_log=RefreshLog::register(id);let base=PathBuf::from(std::env::var_os("FM_WATCH196_TEST_ROOT").unwrap()).join(format!("{}-{}-{}",label,std::process::id(),id));assert!(!base.exists());let root=base.join("data");std::fs::create_dir_all(&root).unwrap();if nested{std::fs::create_dir_all(root.join("branch/nested")).unwrap();std::fs::write(root.join("branch/nested/leaf.txt"),b"leaf").unwrap();}std::fs::write(root.join("old.txt"),b"old").unwrap();std::fs::write(root.join("change.txt"),b"x").unwrap();let client=Client::start(base.join("cache")).unwrap();let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);let ticket=Ticket{session:id,lane:Lane::Directory,generation:1};client.send(Command::Open{ticket,path:root.clone(),expected:None,cancel:Cancel::default(),reply:tx}).unwrap();let view=terminal(&rx,ticket);assert_eq!(view.state,LoadState::Complete);assert_eq!(view.rows,if nested{3}else{2});let paths=if nested{vec![root.clone(),root.join("branch"),root.join("branch/nested")]}else{vec![root.clone()]};let counts=paths.into_iter().map(|p|{let count=crate::nav182_actor_tests::install_count(p.clone());(p,count)}).collect();Self{_refresh_log,base,root,client,rx,ticket,view,counts}}
 fn expand(&self,depth:u16)->(mpsc::Receiver<()>,Release,mpsc::Receiver<u64>){let(entered,gate)=crate::watch::block_test_mode_upgrade(self.root.clone());let ack=crate::nav182_actor_tests::install_ack(self.root.clone());self.client.send(Command::Expand{ticket:self.ticket,row:self.view.root,how:Expansion::Depth(depth),cancel:Cancel::default()}).unwrap();(entered,Release(gate),ack)}
 fn observe(&self,expected:usize)->ViewSummary{let deadline=Instant::now()+Duration::from_secs(8);loop{assert!(Instant::now()<deadline,"current expansion reply deadline");match self.rx.recv_timeout(Duration::from_millis(30)){Ok(DirectoryUpdate::View(v))if v.ticket==self.ticket=>{if v.memory_revision<=self.view.memory_revision{eprintln!("skip pre-expansion View memory={} rows={}",v.memory_revision,v.rows);continue;}if !matches!(v.state,LoadState::Unknown|LoadState::Loading){assert_eq!(v.state,LoadState::Complete);assert_eq!(v.rows,expected);return v;}},Ok(DirectoryUpdate::Error{ticket,message})if ticket==self.ticket=>panic!("{message}"),_=>{}}}}
 fn quiet(&self){let until=Instant::now()+Duration::from_millis(350);while Instant::now()<until{if let Ok(DirectoryUpdate::View(v))=self.rx.recv_timeout(Duration::from_millis(10)){if v.ticket==self.ticket{assert!(!matches!(v.state,LoadState::Failed(_)));}}}}
 fn count(&self,index:usize)->usize{self.counts[index].1.load(Ordering::SeqCst)}
 fn causes(&self)->Vec<serde_json::Value>{REFRESH.get_or_init(Default::default).lock().unwrap().get(&self.ticket.session).cloned().unwrap_or_default()}
}
impl Drop for Fixture{fn drop(&mut self){let _=self.client.send(Command::Close(self.ticket.session));for(p,_)in &self.counts{crate::nav182_actor_tests::remove_count(p);}crate::nav182_actor_tests::remove_ack(&self.root);EVENTS.get_or_init(Default::default).lock().unwrap().remove(&self.ticket.session);}}
#[test]fn fresh_depth_after_confirmed_upgrade_needs_only_one_scan_per_directory(){let f=Fixture::flat("fresh");let(entered,gate,ack)=f.expand(65535);entered.recv_timeout(Duration::from_secs(3)).unwrap();gate.release();assert_eq!(ack.recv_timeout(Duration::from_secs(3)).unwrap(),2);let v=f.observe(2);f.quiet();assert_eq!(f.count(0),1,"covered watch mode gap must not reread the full root");assert!(f.causes().is_empty());assert_eq!(v.metadata.pending,0);}
#[test]fn new_delete_modify_inside_registration_gap_are_seen_by_fresh_scan(){let f=Fixture::new("gap-mutation");let(entered,gate,ack)=f.expand(65535);entered.recv_timeout(Duration::from_secs(3)).unwrap();std::fs::remove_file(f.root.join("old.txt")).unwrap();std::fs::write(f.root.join("change.txt"),b"changed-value").unwrap();std::fs::write(f.root.join("new.txt"),b"new").unwrap();gate.release();assert_eq!(ack.recv_timeout(Duration::from_secs(3)).unwrap(),2);let v=f.observe(5);f.quiet();let entries=v.cached_rows.iter().map(|(_,r)|(&r.entry.name,r.entry.size)).collect::<Vec<_>>();assert!(!entries.iter().any(|(n,_)|n.as_str()=="old.txt"));assert!(entries.iter().any(|(n,s)|n.as_str()=="change.txt"&&*s==13));assert!(entries.iter().any(|(n,_)|n.as_str()=="new.txt"));/* Any actual Modify(Any) notification during this nested fixture still requires refresh. */}
#[test]fn native_event_after_ack_and_snapshot_still_requires_refresh(){let f=Fixture::new("late-real-event");let(point,mut producer)=crate::commit_test_gate::install(&f.root,crate::commit_test_gate::Point::ProducerBeforeCommit);let(entered,gate,ack)=f.expand(65535);entered.recv_timeout(Duration::from_secs(3)).unwrap();gate.release();assert_eq!(ack.recv_timeout(Duration::from_secs(3)).unwrap(),2);point.recv_timeout(Duration::from_secs(3)).unwrap();let(tx,rx)=mpsc::sync_channel(1);EVENTS.get_or_init(Default::default).lock().unwrap().insert(f.ticket.session,tx);std::fs::write(f.root.join("late.txt"),b"late").unwrap();rx.recv_timeout(Duration::from_secs(3)).expect("real native filesystem event must reach actor");producer.release();let v=f.observe(6);assert!(v.cached_rows.iter().any(|(_,r)|r.entry.name=="late.txt"));assert!(f.count(0)>=2);assert!(f.causes().iter().any(|r|r["native_event"]==true));}
#[test]fn actual_overflow_handler_and_late_gap_after_complete_still_refresh(){let f=Fixture::new("required-refresh");let(entered,gate,ack)=f.expand(65535);entered.recv_timeout(Duration::from_secs(3)).unwrap();gate.release();assert_eq!(ack.recv_timeout(Duration::from_secs(3)).unwrap(),2);f.observe(5);f.quiet();let before=f.count(0);INJECT.get_or_init(Default::default).lock().unwrap().insert(f.root.clone(),Injected::NativeOverflow);f.observe(5);assert!(f.count(0)>before);assert!(f.causes().iter().any(|r|r["native_overflow"]==true));let before=f.count(0);INJECT.get().unwrap().lock().unwrap().insert(f.root.clone(),Injected::ModeGap(2));f.observe(5);assert!(f.count(0)>before);assert!(f.causes().iter().any(|r|r["mode_gap"]==2));}

#[test]fn cancel_and_switch_before_recursive_ack_never_publish_old_root_as_new(){
 let f=Fixture::new("cancel-switch");let peer=f.base.join("peer");std::fs::create_dir_all(&peer).unwrap();std::fs::write(peer.join("peer-only.txt"),b"peer").unwrap();let(entered,gate,_ack)=f.expand(65535);entered.recv_timeout(Duration::from_secs(3)).unwrap();assert_eq!(f.count(0),0,"fresh discovery must wait for the confirmed new native generation");let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);let next=Ticket{generation:2,..f.ticket};f.client.send(Command::Open{ticket:next,path:peer.clone(),expected:None,cancel:Cancel::default(),reply:tx}).unwrap();gate.release();let v=terminal(&rx,next);assert_eq!(v.state,LoadState::Complete);assert_eq!(v.rows,1);assert_eq!(v.root_file.as_ref().unwrap().path,peer);assert!(v.cached_rows.iter().all(|(_,row)|row.entry.file.path.starts_with(&peer)));let until=Instant::now()+Duration::from_millis(300);while Instant::now()<until{if let Ok(DirectoryUpdate::View(v))=rx.recv_timeout(Duration::from_millis(10)){assert_eq!(v.ticket,next);assert!(v.cached_rows.iter().all(|(_,row)|row.entry.file.path.starts_with(&peer)));}}
}

#[path="scope200_tests.rs"] mod scoped;

#[path="subtree201_tests.rs"]mod subtree;
