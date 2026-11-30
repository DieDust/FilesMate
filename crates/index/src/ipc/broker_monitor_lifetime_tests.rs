//! Real paired worker tests, gated to a launcher-created owned fixture.
use super::*;
use crate::read_scope::{ReadBinding, ReadScope};
use crate::management::{Action, Status};
use crate::guarded_sql::{Connection};
use rusqlite::{OpenFlags};
fn wait(label:&str,seconds:u64,mut ready:impl FnMut()->bool){
    let start=Instant::now();while !ready(){assert!(start.elapsed()<Duration::from_secs(seconds),"timeout: {label}");std::thread::sleep(Duration::from_millis(25));}
}
fn setup(name:&str)->(PathBuf,PathBuf){
    let root=PathBuf::from(std::env::var_os("FM_MONITOR_TEST_ROOT").expect("owned launcher required"));
    assert!(root.is_absolute()&&root.is_dir());let root=root.join(name);std::fs::create_dir(&root).unwrap();
    let worker=PathBuf::from(std::env::var_os("FM_MONITOR_TEST_WORKER").expect("hash-verified paired worker required"));
    assert!(worker.is_absolute()&&worker.is_file());(root,worker)
}
fn request(client:&Client,action:Action)->Status{
    let request=client.next.fetch_add(1,Ordering::Relaxed);let(tx,rx)=mpsc::sync_channel(1);
    client.send(Command::Manage{request,action,reply:tx}).unwrap();
    let reply=rx.recv_timeout(Duration::from_secs(15)).unwrap();assert_eq!(reply.request,request);reply.result.unwrap()
}
fn live(client:&Client)->u32{wait("Hello",10,||client.metrics().pid!=0);let p=client.metrics().pid;eprintln!("MONITOR connected pid={p} generation={:?}",client.startup());p}
fn stop_drop(client:Client){let pid=client.pid.clone();drop(client);wait("last client drop releases worker",5,||pid.load(Ordering::Acquire)==0);}
fn rows(cache:&PathBuf)->Vec<PathBuf>{
    let db=Connection::open_with_flags(cache.join("index-v4.sqlite"),OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let mut st=db.prepare("SELECT e.json FROM entry e JOIN roots r ON e.root=r.path AND e.epoch=r.epoch ORDER BY e.id").unwrap();
    let mut result=st.query_map([],|r|r.get::<_,String>(0)).unwrap().map(|r|serde_json::from_str::<fm_contracts::Entry>(&r.unwrap()).unwrap().file.path).collect::<Vec<_>>();result.sort();result
}
fn settled(cache:&PathBuf)->bool {
    let db=Connection::open_with_flags(cache.join("index-v4.sqlite"),OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    db.query_row("SELECT count(*) FROM roots WHERE state NOT IN ('Complete','Empty')",[],|r|r.get::<_,i64>(0)).unwrap()==0
}
fn exact(cache:&PathBuf,expected:&[PathBuf]){let mut want=expected.to_vec();want.sort();let start=Instant::now();wait("native watcher exact committed rows",10,||rows(cache)==want&&settled(cache));eprintln!("MONITOR native_sync_ms={} rows={}",start.elapsed().as_millis(),want.len());}
#[test]
#[ignore="real paired worker >30-second lifetime; run through owned launcher"]
fn monitor_real_ordinary_idle_two_roots_copy_move_delete_drop(){
    let(root,worker)=setup("multi");let cache=root.join("cache");let a=root.join("A");let b=root.join("B");
    std::fs::create_dir(&a).unwrap();std::fs::create_dir(&b).unwrap();let source=a.join("source.bin");std::fs::write(&source,b"owned source preserved").unwrap();
    let client=Client::start(cache.clone(),worker).unwrap();
    // Before any Manage/Search, even registration remains a lazy preload.
    client.send(Command::Register(a.clone())).unwrap();std::thread::sleep(Duration::from_millis(150));assert_eq!(client.metrics().pid,0);
    request(&client,Action::Inspect);
    request(&client,Action::Register(fm_platform_windows::inspect(&b).unwrap().file));
    wait("both roots complete",15,||{let s=request(&client,Action::Inspect);s.roots.len()==2&&s.roots.iter().all(|r|!r.work_pending&&matches!(r.state,LoadState::Complete|LoadState::Empty))});
    let pid=live(&client);let start=Instant::now();
    // Deliberately NO IPC request during or after this idle interval. Atomic metrics and read-only SQLite are not keepalives.
    std::thread::sleep(Duration::from_secs(33));let after=client.metrics().pid;
    eprintln!("MONITOR idle_seconds={} original_pid={pid} after_pid={after}",start.elapsed().as_secs_f64());
    if after!=pid {stop_drop(client);panic!("ordinary monitor exited during idle: {pid} -> {after}");}
    exact(&cache,&[source.clone()]);
    let copy=a.join("copy.bin");std::fs::copy(&source,&copy).unwrap();assert_eq!(std::fs::read(&copy).unwrap(),std::fs::read(&source).unwrap());exact(&cache,&[source.clone(),copy.clone()]);
    let moved=b.join("moved.bin");std::fs::rename(&copy,&moved).unwrap();assert!(!copy.exists());exact(&cache,&[source.clone(),moved.clone()]);
    // Only delete the generated duplicate; source is the verified equivalent copy.
    assert_eq!(std::fs::read(&moved).unwrap(),std::fs::read(&source).unwrap());std::fs::remove_file(&moved).unwrap();exact(&cache,&[source]);assert_eq!(client.metrics().pid,pid);
    assert!(settled(&cache));stop_drop(client);
    exact(&cache,&[a.join("source.bin")]);assert!(settled(&cache));
    eprintln!("MONITOR post_shutdown exact_rows=1 roots_complete_or_empty=true");
}
#[test]
#[ignore="real paired workers and real 30-second private idle"]
fn monitor_real_empty_roots_modes_abort_stop_and_reconnect(){
    let(root,worker)=setup("modes");let cache=root.join("ordinary");let client=Client::start(cache.clone(),worker.clone()).unwrap();
    assert_eq!(client.metrics().pid,0);assert!(request(&client,Action::Inspect).roots.is_empty());let p=live(&client);
    let retained=client.clone();drop(client);let client=retained;
    std::thread::sleep(Duration::from_secs(33));assert_eq!(client.metrics().pid,p,"ordinary empty-root service lease survives another Client clone drop");
    let owner=client.startup().unwrap().key;let generation=owner.generation;client.abort_background().unwrap();wait("abort releases worker",5,||client.metrics().pid==0);
    let(tx,rx)=mpsc::sync_channel(1);assert!(client.inspect_connected_before(9001,tx,Instant::now()+Duration::from_secs(5),owner).is_err());assert!(rx.try_recv().is_err());
    std::thread::sleep(Duration::from_secs(2));assert_eq!(client.metrics().pid,0);assert_eq!(client.startup().unwrap().key.generation,generation,"abort must not restart automatically");
    assert!(request(&client,Action::Inspect).roots.is_empty());let q=live(&client);assert_ne!(q,p);assert!(client.startup().unwrap().key.generation>generation);
    // Actual unexpected child termination, not a request replay or artificial timeout.
    client.tx.try_send(Local::KillWorkerForTest).unwrap();
    wait("broken child retired",5,||client.metrics().pid==0);let failed_generation=client.startup().unwrap().key.generation;
    std::thread::sleep(Duration::from_secs(2));assert_eq!(client.metrics().pid,0);assert_eq!(client.startup().unwrap().key.generation,failed_generation);
    request(&client,Action::Inspect);live(&client);assert!(client.startup().unwrap().key.generation>failed_generation);
    // Isolate operation-lease ownership from the multi-root persistent Complete test.
    let last=client.metrics().pid;let lease=client.pause(&[root.clone()],&Cancel::default()).unwrap();let observed=client.pid.clone();
    drop(client);std::thread::sleep(Duration::from_millis(150));assert_eq!(observed.load(Ordering::Acquire),last);
    drop(lease);wait("empty-root last operation lease release closes child",5,||observed.load(Ordering::Acquire)==0);
    // Closed ordinary metadata cache now has no live writer. Private fixture is disjoint.
    let private_root=root.join("private-root");std::fs::create_dir(&private_root).unwrap();
    let private=Client::start_with_read_scope(root.join("private-cache"),worker.clone(),None,ReadScope::private(vec![private_root]).unwrap()).unwrap();
    let inspect=Client::start_with_read_scope(cache.clone(),worker,None,ReadScope::from_binding(ReadBinding::InspectStore{version:1,cache:fm_platform_windows::inspect(&cache).unwrap().file}).unwrap()).unwrap();
    request(&private,Action::Inspect);request(&inspect,Action::Inspect);live(&private);live(&inspect);
    std::thread::sleep(Duration::from_secs(33));assert_eq!(private.metrics().pid,0,"Private idle eviction unchanged");assert_eq!(inspect.metrics().pid,0,"InspectStore idle eviction unchanged");stop_drop(private);stop_drop(inspect);
}

#[test]
#[ignore="real worker, deterministic full command queue and explicit Stop"]
fn monitor_real_explicit_shutdown_survives_full_queue(){
    let(root,worker)=setup("full-stop");let client=Client::start(root.join("cache"),worker).unwrap();
    request(&client,Action::Inspect);live(&client);
    let(entered_tx,entered_rx)=mpsc::sync_channel(1);let(release_tx,release_rx)=mpsc::sync_channel(1);
    client.tx.try_send(Local::HoldSupervisorForTest{entered:entered_tx,release:release_rx}).unwrap();entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let mut replies=vec![];
    for request in 0..QUEUE {
        let(tx,rx)=mpsc::sync_channel(1);replies.push(rx);
        client.tx.try_send(Local::Command(Command::Manage{request:10000+request as u64,action:Action::Inspect,reply:tx})).unwrap();
    }
    assert!(matches!(client.tx.try_send(Local::Release(u64::MAX)),Err(mpsc::TrySendError::Full(_))));
    let start=Instant::now();client.shutdown();let elapsed=start.elapsed();release_tx.send(()).unwrap();
    assert!(elapsed<Duration::from_millis(100),"shutdown must not wait for a full queue");
    wait("explicit Stop is not discarded by Full",5,||client.metrics().pid==0);
    for reply in replies {assert!(matches!(reply.recv_timeout(Duration::from_secs(2)),Err(mpsc::RecvTimeoutError::Disconnected)),"unprocessed command must disconnect, not hang or execute");}
    assert!(client.send(Command::Register(root)).is_err());drop(client);
}

#[test]
#[ignore="real nonempty root pause ACK, full queue held beyond old release deadline"]
fn monitor_real_pause_release_survives_full_queue_and_resumes_index(){
    let(root,worker)=setup("full-release");let cache=root.join("cache");let data=root.join("data");std::fs::create_dir(&data).unwrap();
    let source=data.join("source.bin");std::fs::write(&source,b"owned original retained").unwrap();
    let client=Client::start(cache.clone(),worker).unwrap();request(&client,Action::Inspect);
    request(&client,Action::Register(fm_platform_windows::inspect(&data).unwrap().file));exact(&cache,&[source.clone()]);let pid=live(&client);
    let lease=client.pause(&[data.clone()],&Cancel::default()).unwrap();eprintln!("MONITOR nonempty_root_pause_ack pid={pid}");
    let(entered_tx,entered_rx)=mpsc::sync_channel(1);let(release_tx,release_rx)=mpsc::sync_channel(1);
    client.tx.try_send(Local::HoldSupervisorForTest{entered:entered_tx,release:release_rx}).unwrap();entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    for i in 0..QUEUE {client.tx.try_send(Local::Release(u64::MAX-i as u64)).unwrap();}
    assert!(matches!(client.tx.try_send(Local::Release(9999)),Err(mpsc::TrySendError::Full(_))));
    let at=Instant::now();drop(lease);let drop_ms=at.elapsed().as_millis();
    // Keep the queue full for >1 second independently of whether Drop is blocking.
    while at.elapsed()<Duration::from_millis(1250){std::thread::sleep(Duration::from_millis(10));}
    release_tx.send(()).unwrap();std::thread::sleep(Duration::from_millis(250));
    let probe=client.pause(&[data.clone()],&Cancel::default());let remote_released=probe.is_ok();
    eprintln!("MONITOR full_queue lease_drop_ms={drop_ms} remote_reacquire_ok={remote_released} error={:?}",probe.as_ref().err());drop(probe);
    let copied=data.join("after-release.bin");std::fs::copy(&source,&copied).unwrap();
    let mut expected=vec![source,copied];expected.sort();let start=Instant::now();
    while start.elapsed()<Duration::from_secs(10)&&!(rows(&cache)==expected&&settled(&cache)){std::thread::sleep(Duration::from_millis(25));}
    let converged=rows(&cache)==expected&&settled(&cache);let same_pid=client.metrics().pid==pid;
    eprintln!("MONITOR after_pause_release converged={converged} same_pid={same_pid} elapsed_ms={}",start.elapsed().as_millis());
    client.shutdown();wait("controlled full-release test cleanup",5,||client.metrics().pid==0);drop(client);
    assert!(remote_released&&converged&&same_pid,"ACKed remote guard must release despite full queue and native indexing must resume");
}

fn inspect_refused(client:&Client){let(tx,rx)=mpsc::sync_channel(1);let id=client.next.fetch_add(1,Ordering::Relaxed);client.send(Command::Manage{request:id,action:Action::Inspect,reply:tx}).unwrap();assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap().result.is_err());assert_eq!(client.metrics().pid,0);}
#[test]
#[ignore="real cold owners, bounded slots, dead worker and old token isolation"]
fn monitor_real_pause_capacity_dead_owner_and_reused_slot(){
    let(root,worker)=setup("slots");let client=Client::start(root.join("cache"),worker).unwrap();let mut leases=Vec::new();
    for _ in 0..QUEUE{leases.push(client.pause(&[root.clone()],&Cancel::default()).unwrap());}
    assert_eq!(client.pause_slots.owners.lock().unwrap().len(),QUEUE);assert!(client.pause(&[root.clone()],&Cancel::default()).is_err());inspect_refused(&client);
    drop(leases.pop());wait("one slot released",3,||client.pause_slots.owners.lock().unwrap().len()==QUEUE-1);inspect_refused(&client);
    let replacement=client.pause(&[root.clone()],&Cancel::default()).unwrap();assert_eq!(client.pause_slots.owners.lock().unwrap().len(),QUEUE);drop(replacement);drop(leases);
    wait("all cold owners released",3,||client.pause_slots.owners.lock().unwrap().is_empty());request(&client,Action::Inspect);live(&client);
    let old=client.pause(&[root.clone()],&Cancel::default()).unwrap();let old_signal=client.pause_slots.owners.lock().unwrap()[0].signal.clone();let generation=client.startup().unwrap().key.generation;
    client.tx.try_send(Local::KillWorkerForTest).unwrap();wait("held worker died",5,||client.metrics().pid==0);
    let cold=client.pause(&[root.clone()],&Cancel::default()).unwrap();inspect_refused(&client);
    drop(old);wait("old dead owner released",3,||client.pause_slots.owners.lock().unwrap().len()==1);inspect_refused(&client);
    drop(cold);wait("all owners released after death",3,||client.pause_slots.owners.lock().unwrap().is_empty());request(&client,Action::Inspect);live(&client);assert!(client.startup().unwrap().key.generation>generation);
    let newer=client.pause(&[root.clone()],&Cancel::default()).unwrap();let new_id=client.pause_slots.owners.lock().unwrap()[0].signal.request;assert_ne!(old_signal.request,new_id);
    old_signal.released.store(true,Ordering::Release);client.tx.try_send(Local::Release(old_signal.request)).unwrap();std::thread::sleep(Duration::from_millis(100));
    assert!(client.pause(&[root.clone()],&Cancel::default()).is_err(),"old token must not release the new held remote guard");drop(newer);
    wait("new owner releases",3,||client.pause_slots.owners.lock().unwrap().is_empty());let again=client.pause(&[root],&Cancel::default()).unwrap();drop(again);stop_drop(client);
}
#[test]
#[ignore="real queue cancellation and ACK delayed beyond caller's existing deadline"]
fn monitor_real_pause_queued_cancel_and_late_ack_timeout(){
    let(root,worker)=setup("late-ack");let client=Client::start(root.join("cache"),worker).unwrap();request(&client,Action::Inspect);let pid=live(&client);
    let(tx,entered)=mpsc::sync_channel(1);let(release,rx)=mpsc::sync_channel(1);client.tx.try_send(Local::HoldSupervisorForTest{entered:tx,release:rx}).unwrap();entered.recv_timeout(Duration::from_secs(2)).unwrap();
    let cancel=Cancel::default();let other=client.clone();let path=root.clone();let cancellation=cancel.clone();
    let call=std::thread::spawn(move||other.pause(&[path],&cancellation));wait("pause queued",2,||client.pause_slots.owners.lock().unwrap().len()==1);cancel.cancel();assert!(call.join().unwrap().is_err());release.send(()).unwrap();
    wait("queued cancel slot cleared",3,||client.pause_slots.owners.lock().unwrap().is_empty());assert_eq!(client.metrics().pid,pid);
    let(tx,entered)=mpsc::sync_channel(1);let(release,rx)=mpsc::sync_channel(1);client.tx.try_send(Local::ArmPauseAckHoldForTest{entered:tx,release:rx}).unwrap();
    let other=client.clone();let path=root.clone();let call=std::thread::spawn(move||other.pause(&[path],&Cancel::default()));entered.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(call.join().unwrap().is_err(),"caller must time out, not receive a late success");
    assert!(client.pause_slots.owners.lock().unwrap().iter().any(|o|o.signal.released.load(Ordering::Acquire)&&matches!(o.phase,PausePhase::Sent{..})),"in-flight cancellation retains its tombstone");
    release.send(()).unwrap();wait("late ACK reliably released",4,||client.pause_slots.owners.lock().unwrap().is_empty());assert_eq!(client.metrics().pid,pid,"queued late ACK can release without restart");
    let probe=client.pause(&[root],&Cancel::default()).unwrap();drop(probe);stop_drop(client);
}
#[test]
fn pause_slots_failed_enqueue_and_stale_signal_are_bounded(){
    let slots=Arc::new(PauseSlots::default());let first=slots.reserve(1).unwrap();slots.remove(1);let second=slots.reserve(2).unwrap();first.released.store(true,Ordering::Release);assert!(!second.released.load(Ordering::Acquire));assert_eq!(slots.owners.lock().unwrap().len(),1);
    let(tx,rx)=mpsc::sync_channel(1);drop(rx);let client=Client{tx,pid:Arc::new(AtomicU32::new(0)),opening:Arc::new(AtomicBool::new(false)),next:Arc::new(AtomicU64::new(1)),read_scope:ReadScope::ordinary(),startup:Arc::new(Mutex::new(StartupWitness{key:StartupKey{client:777,generation:0},phase:StartupPhase::Dormant})),stop_requested:Arc::new(AtomicBool::new(false)),pause_slots:Arc::new(PauseSlots::default())};
    for _ in 0..QUEUE*2{assert!(client.pause(&[],&Cancel::default()).is_err());assert!(client.pause_slots.owners.lock().unwrap().is_empty());}
}

#[test]
#[ignore="Release enqueue error boundary injection, actual owned child termination"]
fn monitor_real_release_failure_retires_worker_before_recovery(){
    let(root,worker)=setup("release-error");let client=Client::start(root.join("cache"),worker).unwrap();request(&client,Action::Inspect);let pid=live(&client);let generation=client.startup().unwrap().key.generation;
    let lease=client.pause(&[root.clone()],&Cancel::default()).unwrap();let(tx,rx)=mpsc::sync_channel(1);client.tx.try_send(Local::FailReleaseForTest{armed:tx}).unwrap();rx.recv_timeout(Duration::from_secs(2)).unwrap();drop(lease);
    wait("failed Release confirms owned child death",5,||client.metrics().pid==0&&client.pause_slots.owners.lock().unwrap().is_empty());
    std::thread::sleep(Duration::from_millis(200));assert_eq!(client.metrics().pid,0);assert_eq!(client.startup().unwrap().key.generation,generation);
    request(&client,Action::Inspect);assert_ne!(live(&client),pid);assert!(client.startup().unwrap().key.generation>generation);
    let lease=client.pause(&[root],&Cancel::default()).unwrap();drop(lease);stop_drop(client);
}

#[test]
fn unconfirmed_exit_cannot_be_reclassified_by_empty_transport(){
    let slots=PauseSlots::default();let signal=slots.reserve(19).unwrap();slots.phase(19,PausePhase::Held{generation:7});signal.released.store(true,Ordering::Release);
    let stopped=AtomicBool::new(true);let pid=AtomicU32::new(0);let opening=AtomicBool::new(false);let startup=Arc::new(Mutex::new(StartupWitness{key:StartupKey{client:778,generation:7},phase:StartupPhase::Retired}));
    let mut transport=None;let mut exit_uncertain=true;stop(&mut transport,&pid,&opening,&startup,&slots,&stopped,7,&mut exit_uncertain);
    assert!(exit_uncertain);
    assert!(stopped.load(Ordering::Acquire));assert!(matches!(slots.owner(19).unwrap().1,PausePhase::Held{generation:7}),"no successful wait means no Dead/retired owner");
}

#[test]
#[ignore="real worker exit with injected unknown classification and a prequeued start"]
fn monitor_real_unconfirmed_wait_cannot_launch_prequeued_inspect(){
    let(root,worker)=setup("unknown-prequeued");let client=Client::start(root.join("cache"),worker).unwrap();request(&client,Action::Inspect);live(&client);
    let generation=client.startup().unwrap().key.generation;let(tx,entered)=mpsc::sync_channel(1);let(release,rx)=mpsc::sync_channel(1);
    client.tx.try_send(Local::UnconfirmedExitForTest{entered:tx,release:rx}).unwrap();entered.recv_timeout(Duration::from_secs(2)).unwrap();
    // No cold owners: this would have reached launch in the old fall-through.
    let(reply,queued)=mpsc::sync_channel(1);client.send(Command::Manage{request:9002,action:Action::Inspect,reply}).unwrap();release.send(()).unwrap();
    wait("terminal unknown classification",5,||client.stop_requested.load(Ordering::Acquire));
    let receipt=queued.recv_timeout(Duration::from_secs(5));
    let after=client.startup().unwrap().key.generation;let stayed=after==generation;
    eprintln!("MONITOR unknown_wait prequeued_start generation_before={generation} generation_after={after} receipt_disconnected={}",matches!(receipt,Err(mpsc::RecvTimeoutError::Disconnected)));
    wait("terminal test teardown",5,||client.metrics().pid==0);drop(client);
    assert!(stayed,"a classified-unknown worker exit must not attempt a prequeued launch");
    assert!(matches!(receipt,Err(mpsc::RecvTimeoutError::Disconnected)),"unprocessed request must disconnect rather than hang or launch");
}
