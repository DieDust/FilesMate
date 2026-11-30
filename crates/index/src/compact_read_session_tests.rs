use super::*;
use crate::capacity_runtime::compact::Limits;
use crate::compact_persistent_store::{OwnedStore, RecoveryReceipt};
use std::{ffi::OsStr, path::PathBuf, sync::atomic::{AtomicBool, Ordering}, time::{Duration, Instant}};

const POLICY: &[u8] = b"complete-r9-test-policy-v1";
type Retained = Result<Option<RecoveryReceipt>, String>;
struct Owner {
    scope: ReadScope,
    store: Option<OwnedStore>,
    revoked: Arc<AtomicBool>,
    released: Arc<AtomicBool>,
}
impl SourceOwner for Owner {
    type Retained = Retained;
    fn revoke_source(&mut self) { self.revoked.store(true, Ordering::Release); }
    fn release_source(self) -> Retained {
        let Self { scope, store, revoked, released } = self;
        assert!(revoked.load(Ordering::Acquire));
        drop(scope);
        let receipt = store.map(OwnedStore::close_with_receipt).transpose().map_err(|e| e.to_string());
        // close_with_receipt consumes the store even on failure. Only inert
        // receipt values survive; never keep ReceiptCapture (it retains pins).
        released.store(true, Ordering::Release);
        receipt
    }
}
fn limits() -> Limits { Limits { capacity:crate::capacity_runtime::compact::Capacity::Explicit(512 * 1024 * 1024), max_batch_bytes: 1024 * 1024 } }
struct Fixture {
    base: PathBuf,
    root: LocatedFile,
    child: PathBuf,
    gate: Arc<ReadInterlock>,
    revoked: Arc<AtomicBool>,
    released: Arc<AtomicBool>,
}
impl Fixture {
    fn new(label: &str) -> Self {
        let base = PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned test root required"))
            .join(label);
        assert!(!base.exists(), "tests never adopt or erase existing fixtures");
        std::fs::create_dir_all(base.join("source")).unwrap();
        let child = base.join("source").join("child.txt");
        std::fs::write(&child, b"owned fixture only").unwrap();
        let root = fm_platform_windows::locate(&base.join("source")).unwrap();
        Self { base, root, child, gate: Arc::new(ReadInterlock::default()),
            revoked: Arc::new(AtomicBool::new(false)), released: Arc::new(AtomicBool::new(false)) }
    }
    fn owner(&self, scope: ReadScope, store: Option<OwnedStore>) -> Owner {
        Owner { scope, store, revoked: self.revoked.clone(), released: self.released.clone() }
    }
    fn session(&self, storage: bool) -> SourceSession<Owner> {
        SourceSession::open(ReadScope::ordinary(), self.root.clone(), POLICY.to_vec(), self.gate.clone(),
            Cancel::default(), |scope, _, _| {
                let store = if storage { Some(OwnedStore::create(&self.base, OsStr::new("owned-cache"), limits()).unwrap()) } else { None };
                Ok(self.owner(scope, store))
            }).unwrap()
    }
    fn pause(&self, path: PathBuf) -> (Receiver<Result<fm_contracts::PauseGuard, String>>, JoinHandle<()>) {
        let gate = self.gate.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let worker = thread::spawn(move || { tx.send(gate.pause(&[path], &Cancel::default())).unwrap(); });
        (rx, worker)
    }
}
fn wait_cancel(cap: &SessionCapability) {
    let end = Instant::now() + Duration::from_secs(2);
    while !cap.is_cancelled() && Instant::now() < end { thread::sleep(Duration::from_millis(1)); }
    assert!(cap.is_cancelled(), "recursive child pause must cancel root session");
}
fn release(session: &mut SourceSession<Owner>) -> Retained {
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(retained) = session.poll_release().unwrap() { return retained; }
        assert!(Instant::now() < end, "bounded receiver drop must unblock scan sender");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn read_session_child_pause_disconnects_full_queue_joins_and_releases_real_file_handles() {
    let f = Fixture::new("r9-session-child-pause");
    let mut session = f.session(false);
    let cap = session.capability().unwrap();
    let child = f.child.clone();
    let root = f.root.path.clone();
    let exited = Arc::new(AtomicBool::new(false));
    let worker_exited = exited.clone();
    let (ready, waiting) = mpsc::sync_channel(1);
    session.spawn_scan(&cap, move |scope, cancel, tx| {
        let lease = scope.authorize(&child).unwrap();
        for _ in 0..4 { tx.send(Scan::NormalBaseline { root: root.clone(), epoch: 1 }).unwrap(); }
        ready.send(()).unwrap();
        // Deliberately block with a child handle still alive. Cancelling a token
        // alone cannot wake this send; dropping the ONLY receiver must do so.
        assert!(tx.send(Scan::NormalBaseline { root, epoch: 1 }).is_err());
        assert!(cancel.is_cancelled());
        drop(lease);
        drop(scope);
        worker_exited.store(true, Ordering::Release);
    }).unwrap();
    waiting.recv_timeout(Duration::from_secs(2)).unwrap();
    let renamed = f.child.with_file_name("renamed.txt");
    let renamed_root = f.base.join("renamed-source");
    assert!(std::fs::rename(&f.child, &renamed).is_err());
    assert!(std::fs::rename(&f.root.path, &renamed_root).is_err());
    let (ack, mutation) = f.pause(f.child.clone());
    wait_cancel(&cap);
    assert!(ack.try_recv().is_err());
    assert!(session.with_source(&cap, |_, _| Ok(())).is_err());
    assert!(session.spawn_scan(&cap, |_, _, _| {}).is_err());
    release(&mut session).unwrap();
    let pause = ack.recv_timeout(Duration::from_secs(1)).unwrap().unwrap();
    assert!(exited.load(Ordering::Acquire), "worker must exit before ACK");
    assert!(f.revoked.load(Ordering::Acquire) && f.released.load(Ordering::Acquire));
    assert!(session.is_released());
    std::fs::rename(&f.child, &renamed).unwrap();
    std::fs::remove_file(&renamed).unwrap();
    std::fs::rename(&f.root.path, &renamed_root).unwrap();
    std::fs::rename(&renamed_root, &f.root.path).unwrap();
    let factory_called = AtomicBool::new(false);
    assert!(session.resume(f.root.clone(), POLICY, |scope, _, _| {
        factory_called.store(true, Ordering::Release); Ok(f.owner(scope, None))
    }).is_err());
    assert!(!factory_called.load(Ordering::Acquire), "paused admission must precede factory/cache/source pins");
    assert!(f.gate.enter(&f.child, false, &Cancel::default()).is_err());
    drop(pause);
    mutation.join().unwrap();
    println!("R9_READ_SESSION child_pause=true full_queue_disconnected=true worker_joined=true real_rename_delete_after_ack=true");
}

#[test]
fn read_session_parent_pause_closes_real_store_and_all_cache_ancestor_pins_before_ack() {
    let f = Fixture::new("r9-session-common-ancestor");
    let mut session = f.session(true);
    let cap = session.capability().unwrap();
    let moved = f.base.with_file_name("r9-session-common-ancestor-moved");
    assert!(!moved.exists());
    assert!(std::fs::rename(&f.base, &moved).is_err(), "real OwnedStore must pin common ancestor before pause");
    let (ack, mutation) = f.pause(f.base.clone());
    wait_cancel(&cap);
    let receipt = release(&mut session).unwrap().unwrap();
    let pause = ack.recv_timeout(Duration::from_secs(1)).unwrap().unwrap();
    // This fails if even one source, owner, WAL/TEMP, cache-parent, or receipt
    // capture lease remains. No best-effort counters substitute for this rename.
    std::fs::rename(&f.base, &moved).unwrap();
    std::fs::rename(&moved, &f.base).unwrap();
    drop(pause);
    mutation.join().unwrap();
    let new_cap = session.resume(f.root.clone(), POLICY, |scope, _, _| {
        let store = OwnedStore::recover(receipt, limits()).map_err(|e| e.to_string())?;
        Ok(f.owner(scope, Some(store)))
    }).unwrap();
    assert!(session.with_source(&cap, |_, _| Ok(())).is_err(), "old writer/session admission is never revived");
    session.with_source(&new_cap, |owner, _| owner.store.as_mut().unwrap().check().map_err(|e| e.to_string())).unwrap();
    session.request_release();
    release(&mut session).unwrap();
    println!("R9_READ_SESSION real_owned_store_closed=true common_ancestor_rename_after_ack=true trusted_receipt_recovered=true stale_capability_rejected=true");
}

#[test]
fn read_session_resume_rechecks_path_identity_policy_and_uses_new_capability() {
    let f = Fixture::new("r9-session-fresh-resume");
    let mut session = f.session(false);
    let old = session.capability().unwrap();
    session.request_release();
    release(&mut session).unwrap();
    let factory = |scope, _, _| Ok(f.owner(scope, None));
    assert!(session.resume(f.root.clone(), b"changed-policy", factory).is_err());
    let mut changed_path = f.root.clone(); changed_path.path = f.base.join("different-source");
    assert!(session.resume(changed_path, POLICY, factory).is_err());
    let mut changed_identity = f.root.clone(); changed_identity.id.object ^= 1;
    assert!(session.resume(changed_identity, POLICY, factory).is_err());
    let new = session.resume(f.root.clone(), POLICY, factory).unwrap();
    assert!(session.with_source(&old, |_, _| Ok(())).is_err());
    assert!(session.with_source(&new, |_, cancel| Ok(!cancel.is_cancelled())).unwrap());
    session.request_release();
    release(&mut session).unwrap();
    let former = f.base.join("former-source");
    std::fs::rename(&f.root.path, &former).unwrap();
    std::fs::create_dir(&f.root.path).unwrap();
    let called = AtomicBool::new(false);
    let error = session.resume(f.root.clone(), POLICY, |scope, _, _| {
        called.store(true, Ordering::Release); Ok(f.owner(scope, None))
    }).err().unwrap();
    assert!(error.contains("RebuildRequired"));
    assert!(!called.load(Ordering::Acquire), "fresh replacement identity must reject before factory");
    std::fs::remove_dir(&f.root.path).unwrap(); // failed admission left no root pin
}

#[test]
fn read_session_timeout_never_acks_or_detaches_a_still_pinned_worker() {
    let f = Fixture::new("r9-session-timeout");
    let mut session = f.session(false);
    let cap = session.capability().unwrap();
    let child = f.child.clone();
    let (ready, waiting) = mpsc::sync_channel(1);
    let (finish, blocked) = mpsc::sync_channel(1);
    session.spawn_scan(&cap, move |scope, _, _| {
        let lease = scope.authorize(&child).unwrap();
        ready.send(()).unwrap();
        blocked.recv().unwrap(); // deliberately noncooperative until test allows it
        drop(lease); drop(scope);
    }).unwrap();
    waiting.recv_timeout(Duration::from_secs(2)).unwrap();
    let (ack, mutation) = f.pause(f.child.clone());
    wait_cancel(&cap);
    assert!(session.poll_release().unwrap().is_none());
    assert!(!session.is_released());
    assert!(f.revoked.load(Ordering::Acquire));
    assert!(!f.released.load(Ordering::Acquire));
    let error = match ack.recv_timeout(Duration::from_secs(5)).unwrap() {
        Ok(_) => panic!("pause ACK while worker still owns the child"), Err(error) => error,
    };
    assert!(error.contains("no mutation performed"));
    assert!(std::fs::remove_file(&f.child).is_err());
    assert!(session.with_source(&cap, |_, _| Ok(())).is_err());
    finish.send(()).unwrap();
    release(&mut session).unwrap();
    std::fs::remove_file(&f.child).unwrap();
    mutation.join().unwrap();
}

#[test]
fn read_session_repeated_pause_resume_rejects_every_previous_capability() {
    let f = Fixture::new("r9-session-repeated");
    let mut session = f.session(false);
    let mut stale = Vec::new();
    for _ in 0..3 {
        let cap = session.capability().unwrap();
        let (ack, mutation) = f.pause(f.child.clone());
        wait_cancel(&cap);
        release(&mut session).unwrap();
        let pause = ack.recv_timeout(Duration::from_secs(1)).unwrap().unwrap();
        assert!(session.poll_release().unwrap().is_none());
        session.request_release(); // idempotent after release
        stale.push(cap);
        drop(pause); mutation.join().unwrap();
        let new = session.resume(f.root.clone(), POLICY, |scope, _, _| Ok(f.owner(scope, None))).unwrap();
        for old in &stale { assert!(session.with_source(old, |_, _| Ok(())).is_err()); }
        assert!(session.with_source(&new, |_, _| Ok(())).is_ok());
    }
    session.request_release(); release(&mut session).unwrap();
}

#[test]
fn read_session_private_or_storage_scope_never_becomes_ordinary_authority() {
    let f = Fixture::new("r9-session-authority");
    let private = ReadScope::private(vec![f.root.path.clone()]).unwrap();
    let result = SourceSession::open(private, f.root.clone(), POLICY.to_vec(), f.gate.clone(), Cancel::default(),
        |scope, _, _| Ok(f.owner(scope, None)));
    assert!(result.is_err());
    let binding = crate::read_scope::ReadBinding::InspectStore { version: 1, cache: f.root.clone() };
    let inspect = ReadScope::from_binding(binding).unwrap();
    let result = SourceSession::open(inspect, f.root.clone(), POLICY.to_vec(), f.gate.clone(), Cancel::default(),
        |scope, _, _| Ok(f.owner(scope, None)));
    assert!(result.is_err());
    std::fs::rename(&f.root.path, f.base.join("released-source")).unwrap();
}

#[test]
fn read_session_pause_during_factory_drops_every_pin_before_ack_without_cancelling_parent() {
    let f = Fixture::new("r9-session-factory-pause");
    let parent = Cancel::default();
    let (reply, ack) = mpsc::sync_channel(1);
    let mut mutation = None;
    let result = SourceSession::open(ReadScope::ordinary(), f.root.clone(), POLICY.to_vec(),
        f.gate.clone(), parent.clone(), |scope, _, cancel| {
            let gate = f.gate.clone(); let path = f.root.path.clone();
            mutation = Some(thread::spawn(move || { reply.send(gate.pause(&[path], &Cancel::default())).unwrap(); }));
            let end = Instant::now() + Duration::from_secs(2);
            while !cancel.is_cancelled() && Instant::now() < end { thread::sleep(Duration::from_millis(1)); }
            assert!(cancel.is_cancelled());
            assert!(ack.try_recv().is_err(), "factory's scope is still pinned");
            Ok(f.owner(scope, None))
        });
    assert!(result.is_err());
    assert!(f.revoked.load(Ordering::Acquire) && f.released.load(Ordering::Acquire));
    assert!(!parent.is_cancelled(), "file mutation cancels read child, not enclosing product session");
    let pause = ack.recv_timeout(Duration::from_secs(1)).unwrap().unwrap();
    let renamed = f.base.join("released-source");
    std::fs::rename(&f.root.path, &renamed).unwrap();
    drop(pause); mutation.unwrap().join().unwrap();
}

#[test]
fn read_session_panicked_worker_is_joined_and_warning_preserves_release_result() {
    let f = Fixture::new("r9-session-worker-panic");
    let mut session = f.session(false);
    let cap = session.capability().unwrap();
    let child = f.child.clone();
    let (ready, waiting) = mpsc::sync_channel(1);
    let (panic_now, blocked) = mpsc::sync_channel(1);
    session.spawn_scan(&cap, move |scope, _, _| {
        let _lease = scope.authorize(&child).unwrap();
        ready.send(()).unwrap(); blocked.recv().unwrap();
        panic!("injected scan failure with owned source handles");
    }).unwrap();
    waiting.recv_timeout(Duration::from_secs(2)).unwrap();
    let (ack, mutation) = f.pause(f.child.clone());
    wait_cancel(&cap);
    assert!(session.poll_release().unwrap().is_none());
    assert!(ack.try_recv().is_err());
    panic_now.send(()).unwrap();
    release(&mut session).unwrap();
    let pause = ack.recv_timeout(Duration::from_secs(1)).unwrap().unwrap();
    assert!(session.release_warning().unwrap().contains("panicked"));
    std::fs::remove_file(&f.child).unwrap();
    drop(pause); mutation.join().unwrap();
}
