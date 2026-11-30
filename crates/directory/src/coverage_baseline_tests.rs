//! Actual first-upgrade gap regressions; no GUI or physical-input claims.
use super::*;
use std::{collections::BTreeSet,fs,sync::{Mutex,Condvar}};
type Gate=Arc<(Mutex<bool>,Condvar)>;
struct Release(Gate);
impl Drop for Release {fn drop(&mut self){*self.0.0.lock().unwrap()=true;self.0.1.notify_all();}}
struct Fixture {base:PathBuf,client:Client,rx:Receiver<DirectoryUpdate>,ticket:Ticket,root:RowId}
impl Fixture {
    fn new()->Self {
        static NEXT:AtomicU64=AtomicU64::new(0);
        let base=std::env::temp_dir().join(format!("fm-r36-first-gap-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
        assert!(!base.exists());fs::create_dir_all(base.join("root/nested")).unwrap();
        for name in ["old.txt","obsolete.txt"] {fs::write(base.join("root/nested").join(name),b"owned gap fixture").unwrap();}
        let client=Client::start(base.join("cache")).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
        let ticket=Ticket{session:1,lane:Lane::Directory,generation:1};
        client.send(Command::Open{ticket,path:base.join("root"),expected:None,cancel:Cancel::default(),reply}).unwrap();
        let opened=view(&rx,|v|v.rows==1 && v.state==LoadState::Complete);
        Self{base,client,rx,ticket,root:opened.root}
    }
    fn expand(&self,how:Expansion) {self.client.send(Command::Expand{ticket:self.ticket,row:self.root,how,cancel:Cancel::default()}).unwrap();}
    fn mutate_gap(&self) {
        fs::write(self.base.join("root/nested/new.txt"),b"owned create in unmonitored gap").unwrap();
        fs::rename(self.base.join("root/nested/old.txt"),self.base.join("root/nested/renamed.txt")).unwrap();
        fs::remove_file(self.base.join("root/nested/obsolete.txt")).unwrap();
        fs::create_dir(self.base.join("root/nested/child")).unwrap();
        fs::write(self.base.join("root/nested/child/leaf.txt"),b"owned new descendant").unwrap();
        fs::rename(self.base.join("root/nested"),self.base.join("root/relocated")).unwrap();
    }
    fn assert_current(&self,memory_revision:u64) {
        let v=view(&self.rx,|v|v.memory_revision==memory_revision && v.rows==5 && v.state==LoadState::Complete);
        let names=v.cached_rows.iter().map(|(_,r)|r.entry.name.clone()).collect::<BTreeSet<_>>();
        assert_eq!(names,BTreeSet::from(["relocated".into(),"new.txt".into(),"renamed.txt".into(),"child".into(),"leaf.txt".into()]));
        assert!(v.cached_rows.iter().all(|(_,r)|r.entry.file.path.starts_with(self.base.join("root/relocated"))));
        assert_eq!(v.unknown,0);assert_eq!(v.issues,0);
    }
}
impl Drop for Fixture {fn drop(&mut self){let _=self.client.send(Command::Close(1));}}
fn view(rx:&Receiver<DirectoryUpdate>,accept:impl Fn(&ViewSummary)->bool)->ViewSummary {
    let deadline=Instant::now()+Duration::from_secs(6);let mut last=None;
    loop {match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(DirectoryUpdate::View(v))=>{last=Some((v.rows,v.memory_revision,v.state.clone()));if accept(&v){return v;}},
        Ok(DirectoryUpdate::Error{message,..})=>panic!("first gap native error: {message}"),
        Ok(_)=>{},Err(error)=>panic!("first gap deadline {error:?}; last={last:?}"),
    }}
}
#[test]
fn r36_first_root_all_waits_for_native_upgrade_and_observes_gap_mutations() {
    let f=Fixture::new();
    let(mode_entered,mode_gate)=crate::watch::block_test_mode_upgrade(f.base.join("root"));let mode_release=Release(mode_gate);
    let(scan_entered,scan_gate)=crate::io_pool::block_test_scan(f.base.join("root"));let scan_release=Release(scan_gate);
    f.expand(Expansion::All);mode_entered.recv_timeout(Duration::from_secs(3)).expect("actual mode close gate did not enter");
    view(&f.rx,|v|v.memory_revision==1 && v.state==LoadState::Loading);
    assert!(matches!(scan_entered.recv_timeout(Duration::from_millis(80)),Err(mpsc::RecvTimeoutError::Timeout)),"root scan began before recursive acknowledgement");
    f.mutate_gap();drop(mode_release);
    scan_entered.recv_timeout(Duration::from_secs(3)).expect("root scan did not start after recursive acknowledgement");drop(scan_release);
    f.assert_current(1);
}
#[test]
fn r36_pending_upgrade_cancel_mutate_reall_cannot_reuse_old_membership() {
    let f=Fixture::new();
    let(mode_entered,mode_gate)=crate::watch::block_test_mode_upgrade(f.base.join("root"));let mode_release=Release(mode_gate);
    let(scan_entered,scan_gate)=crate::io_pool::block_test_scan(f.base.join("root"));let scan_release=Release(scan_gate);
    f.expand(Expansion::All);mode_entered.recv_timeout(Duration::from_secs(3)).expect("actual first mode gap missing");
    view(&f.rx,|v|v.memory_revision==1 && v.state==LoadState::Loading);
    f.expand(Expansion::Collapse);view(&f.rx,|v|v.memory_revision==2 && v.rows==1);
    f.mutate_gap();f.expand(Expansion::All);view(&f.rx,|v|v.memory_revision==3 && v.state==LoadState::Loading);
    assert!(matches!(scan_entered.recv_timeout(Duration::from_millis(80)),Err(mpsc::RecvTimeoutError::Timeout)),"replacement All bypassed pending recursive coverage");
    drop(mode_release);scan_entered.recv_timeout(Duration::from_secs(3)).expect("replacement root All reused unpaid cached membership");drop(scan_release);
    f.assert_current(3);
}
