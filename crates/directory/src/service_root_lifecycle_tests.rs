//! Hold actual owned root reads; never inject a catalog result or fake a terminal state.
use super::*;
use std::{fs, path::{Path, PathBuf}};

struct Release(Option<Arc<(std::sync::Mutex<bool>,std::sync::Condvar)>>);
impl Release {
    fn release(&mut self) {
        if let Some(gate)=self.0.take() {
            *gate.0.lock().unwrap_or_else(|p|p.into_inner())=true;
            gate.1.notify_all();
        }
    }
}
impl Drop for Release {fn drop(&mut self){self.release();}}
struct Fixture {base:PathBuf}
impl Fixture {
    fn new()->Self {
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base=std::env::temp_dir().join(format!("fm-r24-root-lifecycle-{}-{nonce}",std::process::id()));
        assert!(!base.exists());fs::create_dir_all(&base).unwrap();Self{base}
    }
    fn root(&self,name:&str)->LocatedFile {
        let path=self.base.join(name);fs::create_dir_all(&path).unwrap();
        fs::write(path.join("keep.txt"),b"owned retained option").unwrap();
        fs::write(path.join("other.txt"),b"owned unfiltered row").unwrap();
        fm_platform_windows::locate(&path).unwrap()
    }
    // Retain the bounded owned fixture; do not recursively delete from a test Drop.
}
fn ticket(session:u64,generation:u64)->Ticket {Ticket{session,lane:Lane::Directory,generation}}
fn open(client:&Client,reply:&SyncSender<DirectoryUpdate>,ticket:Ticket,root:&LocatedFile,cancel:Cancel) {
    client.send(Command::Open {ticket,path:root.path.clone(),expected:Some(root.id),cancel,reply:reply.clone()}).unwrap();
}
fn barrier(client:&Client,ticket:Ticket) {
    let(reply,rx)=mpsc::sync_channel(1);
    client.send(Command::CaptureMemory {ticket,revision:None,request:24,fractional_ratio:0.,reply}).unwrap();
    assert!(matches!(rx.recv_timeout(Duration::from_secs(2)).expect("root command barrier"),
        DirectoryUpdate::MemoryCaptured {request:24,..}));
}
fn options(client:&Client,ticket:Ticket) {
    for (query_generation,filter) in [(7,"other.txt"),(19,"keep.txt"),(11,"other.txt")] {
        client.send(Command::Options {ticket,query_generation,options:ViewOptions {filter:filter.into(),..Default::default()}}).unwrap();
    }
}
fn complete(rx:&Receiver<DirectoryUpdate>,ticket:Ticket,query_generation:u64,rows:usize)->ViewSummary {
    let until=Instant::now()+Duration::from_secs(6);let mut last=None;
    loop {
        match rx.recv_timeout(until.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|e|panic!("root {ticket:?} complete deadline: {e}; last={last:?}")) {
            DirectoryUpdate::View(v) if v.ticket==ticket=>{
                if v.query_generation==query_generation&&v.rows==rows&&v.state==LoadState::Complete {return v;}
                last=Some((v.query_generation,v.rows,v.state,v.revision));
            }
            DirectoryUpdate::Error {ticket:actual,message} if actual==ticket=>panic!("current root error: {message}"),
            _=>{},
        }
    }
}
fn error(rx:&Receiver<DirectoryUpdate>,ticket:Ticket)->String {
    let until=Instant::now()+Duration::from_secs(6);
    loop {
        match rx.recv_timeout(until.saturating_duration_since(Instant::now())).expect("real root failure deadline") {
            DirectoryUpdate::Error {ticket:actual,message} if actual==ticket=>return message,
            DirectoryUpdate::View(v) if v.ticket==ticket=>panic!("unverified root published a View: {:?}",v.state),
            _=>{},
        }
    }
}
fn current_page(client:&Client,rx:&Receiver<DirectoryUpdate>,view:&ViewSummary,root:&Path,count:usize) {
    client.send(Command::Page {ticket:view.ticket,revision:view.revision,start:0}).unwrap();
    let until=Instant::now()+Duration::from_secs(6);
    loop {
        match rx.recv_timeout(until.saturating_duration_since(Instant::now())).expect("current root Page deadline") {
            DirectoryUpdate::Page {ticket,revision,query_generation,start:0,rows}
                if ticket==view.ticket&&revision==view.revision&&query_generation==view.query_generation=>{
                assert_eq!(rows.len(),count);
                for row in rows {
                    assert_eq!(row.entry.file.path.parent(),Some(root));
                    assert_eq!(row.entry.file,fm_platform_windows::locate(&row.entry.file.path).unwrap());
                    if view.query_generation==19 {assert_eq!(row.entry.file.path.file_name().unwrap(),"keep.txt");}
                }
                return;
            }
            DirectoryUpdate::PageDeferred {ticket,revision,start:0} if ticket==view.ticket&&revision==view.revision=>{
                client.send(Command::Page {ticket,revision,start:0}).unwrap();
            }
            DirectoryUpdate::Error {ticket,message} if ticket==view.ticket=>panic!("late Ready damaged current root: {message}"),
            _=>{},
        }
    }
}

#[test]
fn initial_root_refresh_keeps_options_and_rejects_late_cancelled_ready() {
    let f=Fixture::new();let root=f.root("root");let client=Client::start(f.base.join("cache")).unwrap();
    let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);let old=ticket(2401,1);let current=ticket(2401,2);
    let(started,gate)=crate::io_pool::block_test_root(root.path.clone());let mut release=Release(Some(gate));
    let drained=crate::io_pool::observe_test_root_drained(old);let cancel=Cancel::default();
    open(&client,&reply,old,&root,cancel.clone());options(&client,old);
    started.recv_timeout(Duration::from_secs(2)).expect("actual first root started");barrier(&client,old);
    let(new_started,new_gate)=crate::io_pool::block_test_root(root.path.clone());let mut new_release=Release(Some(new_gate));
    cancel.cancel();
    client.send(Command::Refresh {ticket:current,cancel:Cancel::default()}).unwrap();
    new_started.recv_timeout(Duration::from_secs(2)).expect("new generation started while the old OS slot remains held");
    client.send(Command::Refresh {ticket:old,cancel:Cancel::default()}).unwrap();
    client.send(Command::Options {ticket:old,query_generation:999,options:ViewOptions::default()}).unwrap();
    barrier(&client,current);new_release.release();
    // A newer request can use a free slot while the cancelled OS slot is retained.
    let view=complete(&rx,current,19,1);assert_eq!(view.root_file.as_ref(),Some(&root));
    assert!(drained.try_recv().is_err(),"old native slot must remain held until its actual return");
    release.release();drained.recv_timeout(Duration::from_secs(2)).expect("actual old root drained");
    client.send(Command::Options {ticket:old,query_generation:999,options:ViewOptions::default()}).unwrap();
    current_page(&client,&rx,&view,&root.path,1);client.send(Command::Close(current.session)).unwrap();
}

#[test]
fn cancelled_initial_root_can_refresh_after_native_ready_was_drained() {
    let f=Fixture::new();let root=f.root("root");let client=Client::start(f.base.join("cache")).unwrap();
    let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);let old=ticket(2402,1);let current=ticket(2402,2);
    let(started,gate)=crate::io_pool::block_test_root(root.path.clone());let mut release=Release(Some(gate));
    let drained=crate::io_pool::observe_test_root_drained(old);let cancel=Cancel::default();
    open(&client,&reply,old,&root,cancel.clone());options(&client,old);
    started.recv_timeout(Duration::from_secs(2)).expect("actual root started");barrier(&client,old);
    cancel.cancel();release.release();drained.recv_timeout(Duration::from_secs(2)).expect("cancelled root drained");
    barrier(&client,old); // Ready acceptance ran before this command; no installed Panel exists.
    assert!(!rx.try_iter().any(|e|matches!(e,DirectoryUpdate::Error {ticket,..} if ticket==old)),
        "user cancellation must not be reported as captured-operation/root failure");
    client.send(Command::Refresh {ticket:current,cancel:Cancel::default()}).unwrap();
    let view=complete(&rx,current,19,1);assert_eq!(view.root_file.as_ref(),Some(&root));
    current_page(&client,&rx,&view,&root.path,1);client.send(Command::Close(current.session)).unwrap();
}

#[test]
fn waiting_initial_root_refresh_survives_cancellation_before_admission() {
    let f=Fixture::new();let client=Client::start(f.base.join("cache")).unwrap();
    let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);let mut releases=Vec::new();let mut started=Vec::new();
    for n in 0..crate::io_pool::IO_SLOTS {
        let root=f.root(&format!("busy-{n}"));let(signal,gate)=crate::io_pool::block_test_root(root.path.clone());
        releases.push(Release(Some(gate)));started.push(signal);
        open(&client,&reply,ticket(2410+n as u64,1),&root,Cancel::default());
    }
    for signal in started {signal.recv_timeout(Duration::from_secs(2)).expect("all four native slots started");}
    let root=f.root("waiting");let old=ticket(2414,1);let current=ticket(2414,2);let cancel=Cancel::default();
    let(started,gate)=crate::io_pool::block_test_root(root.path.clone());let mut release=Release(Some(gate));
    open(&client,&reply,old,&root,cancel.clone());options(&client,old);barrier(&client,old);
    cancel.cancel();barrier(&client,old);
    client.send(Command::Refresh {ticket:current,cancel:Cancel::default()}).unwrap();barrier(&client,current);
    assert!(matches!(started.try_recv(),Err(mpsc::TryRecvError::Empty)),"superseding a waiting root cannot bypass four actual slots");
    drop(releases);started.recv_timeout(Duration::from_secs(2)).expect("new generation admitted after a real slot returned");
    release.release();let view=complete(&rx,current,19,1);assert_eq!(view.root_file.as_ref(),Some(&root));
    current_page(&client,&rx,&view,&root.path,1);
    for session in 2410..=2414 {client.send(Command::Close(session)).unwrap();}
}

#[test]
fn failed_initial_root_can_refresh_when_the_owned_root_recovers() {
    let f=Fixture::new();let client=Client::start(f.base.join("cache")).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let old=ticket(2420,1);let current=ticket(2420,2);let path=f.base.join("missing");
    client.send(Command::Open {ticket:old,path:path.clone(),expected:None,cancel:Cancel::default(),reply}).unwrap();
    assert!(!error(&rx,old).is_empty());barrier(&client,old);
    let root=f.root("missing");
    client.send(Command::Refresh {ticket:current,cancel:Cancel::default()}).unwrap();
    let view=complete(&rx,current,0,2);assert_eq!(view.root_file.as_ref(),Some(&root));
    current_page(&client,&rx,&view,&path,2);client.send(Command::Close(current.session)).unwrap();
}

#[test]
fn pending_root_refresh_preserves_identity_and_rebind_recovers_relocated_root() {
    let f=Fixture::new();let original=f.root("root");let client=Client::start(f.base.join("cache")).unwrap();
    let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);let old=ticket(2421,1);let refresh=ticket(2421,2);let rebound=ticket(2421,3);
    let(started,gate)=crate::io_pool::block_test_root(original.path.clone());let mut release=Release(Some(gate));
    let drained=crate::io_pool::observe_test_root_drained(old);let cancel=Cancel::default();
    open(&client,&reply,old,&original,cancel.clone());options(&client,old);
    started.recv_timeout(Duration::from_secs(2)).expect("original root read started");barrier(&client,old);
    fs::rename(&original.path,f.base.join("moved")).unwrap();let replacement=f.root("root");assert_ne!(replacement.id,original.id);
    cancel.cancel();client.send(Command::Refresh {ticket:refresh,cancel:Cancel::default()}).unwrap();
    assert!(!error(&rx,refresh).is_empty(),"Refresh must retain the captured expected FileId");barrier(&client,refresh);
    let bound=fm_platform_windows::locate(&f.base.join("moved")).unwrap();assert_eq!(bound.id,original.id);
    client.send(Command::Rebind {ticket:rebound,previous:original,bound:bound.clone(),cancel:Cancel::default()}).unwrap();
    let view=complete(&rx,rebound,19,1);assert_eq!(view.root_file.as_ref(),Some(&bound));
    release.release();drained.recv_timeout(Duration::from_secs(2)).expect("superseded original root drained");
    current_page(&client,&rx,&view,&bound.path,1);client.send(Command::Close(rebound.session)).unwrap();
}

#[test]
fn cancelled_initial_roots_share_the_existing_panel_budget_and_close_releases_it() {
    let f=Fixture::new();let root=f.root("root");let client=Client::start(f.base.join("cache")).unwrap();
    let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let(started,gate)=crate::io_pool::block_test_root(root.path.clone());let mut release=Release(Some(gate));
    let first = 2430;
    let extra = first + DIRECTORY_PANELS as u64;
    for session in first..extra {
        let cancel=Cancel::default();cancel.cancel();open(&client,&reply,ticket(session,1),&root,cancel);
        // The panel budget is larger than the command queue. Wait for
        // admission without closing any panels or consuming an I/O slot.
        barrier(&client, ticket(session, 1));
    }
    assert!(matches!(started.try_recv(),Err(mpsc::TryRecvError::Empty)),"dormant opens cannot start an OS read");
    let rejected=ticket(extra,1);open(&client,&reply,rejected,&root,Cancel::default());
    assert!(error(&rx,rejected).contains("panel budget exhausted"));
    client.send(Command::Close(extra - 1)).unwrap();barrier(&client,ticket(extra - 1,1));
    let current=ticket(extra,2);open(&client,&reply,current,&root,Cancel::default());
    started.recv_timeout(Duration::from_secs(2)).expect("Close released a logical slot without bypassing IO admission");
    release.release();let view=complete(&rx,current,0,2);assert_eq!(view.root_file.as_ref(),Some(&root));
    // The displaced panel is already closed. Only the live IDs remain.
    for ticket in (first..extra - 1).map(|session|ticket(session,1)).chain(std::iter::once(current)) {
        client.send(Command::Close(ticket.session)).unwrap();
        // Close is out of band. One normal command can share its arrival turn;
        // a second acknowledged command proves the next Close-drain ran.
        barrier(&client,ticket);barrier(&client,ticket);
    }
}
