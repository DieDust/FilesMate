// Draft for the repair5-derived isolated contract workspace. NOT COMPILED OR RUN.
//
// Integration (implementer only; this draft does not modify either source file):
// 1. At the end of crates/index/src/notification_regression_tests.rs add:
//      pub(crate) mod monitor_contract_tests {
//          include!(concat!(env!("CARGO_MANIFEST_DIR"),
//              "/../../../adapter-drafts/monitor_contract_tests.rs"));
//      }
//    It must be this child module, not a sibling at crate root: Fixture, Snapshot,
//    scan_holds and low_space_samples are private to its parent module.
// 2. In run(), immediately after the existing capture_actor_overflow call, add:
//      #[cfg(all(test, windows))]
//      notification_regression_tests::monitor_contract_tests::capture_overflow(
//          &store.cache, overflow.clone());
//    This supplies the ACTUAL Arc consumed by run's production overflow branch.
//    Do not replace it with Command::NotificationGap, notify::Err or need_rescan.
//
// Runtime prerequisite: the authorized runner supplies a newly owned, absolute
// FM_PRIVATE_READ_TEST_ROOT and uses --test-threads=1 plus its existing Windows
// Job/timeout controls. No environment mutation or cleanup is performed here.
// Unique child directories are retained for evidence. No live cache is opened.
// The local lock serializes only these five tests, not the entire test binary.
//
// Scope: actual production actor + private in-memory Store + synthetic ingress;
// bounded real enumeration of the newly owned source fixture is used to settle.
// No native WatchManager is started. "overflow" below means the actual actor
// overflow atomic, NOT successful delivery from a real Windows watcher.
// The low-space sample is a before-SQL simulated capacity decision, NOT actual
// SQLITE_FULL, physical storage exhaustion, or disk VFS validation.
// No USN access, ACL mutation, disk SQLite/VFS capacity, or compact equivalence
// is established by these tests. Gap's revival assertion characterizes an
// apparent baseline defect; passing it does NOT approve that behavior.
//
// Reference source locations (repair5): lib.rs 1730-1737, 1852-1897, 2155-2365,
// 2596-2603; scan_lifecycle.rs 3-36; notification_regression_tests.rs 4-55,
// 253-278. Verified reference source manifest hashes:
// notification_regression_tests.rs:
// 288fe745e82ec388fa2fc2e130db2d000a5987200c54bd26e996ed45dffef7a0
// lib.rs:
// 14ecd034fbf04913322bdff6a34c1c89e48d87b4e5e375b58f02bcd779730b6f

use super::*;

const DEADLINE: Duration = Duration::from_secs(5);

fn case_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(())).lock().unwrap()
}

type OverflowReply = SyncSender<Arc<AtomicBool>>;

fn overflow_hooks() -> &'static Mutex<HashMap<PathBuf, OverflowReply>> {
    static HOOKS: OnceLock<Mutex<HashMap<PathBuf, OverflowReply>>> = OnceLock::new();
    HOOKS.get_or_init(Default::default)
}

// Only referenced by the cfg(all(test, windows)) actor observation call above.
// It observes the existing signal; it creates no alternative production branch.
pub(crate) fn capture_overflow(cache: &Path, overflow: Arc<AtomicBool>) {
    if let Some(reply) = overflow_hooks().lock().unwrap().remove(cache) {
        reply.try_send(overflow).expect("one actor must satisfy one overflow hook");
    }
}

struct Actor {
    fixture: Fixture,
    overflow: Arc<AtomicBool>,
}

impl Actor {
    fn new(label: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let name = format!("monitor-contract-{}-{}-{label}", std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst));
        let base = PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT")
            .expect("runner must supply a newly owned private fixture root"));
        assert!(base.is_absolute(), "private fixture root must be absolute");
        let cache = base.join(&name).join("cache");
        let (reply, receive) = mpsc::sync_channel(1);
        assert!(overflow_hooks().lock().unwrap().insert(cache.clone(), reply).is_none());
        let fixture = Fixture::new(&name);
        let overflow = receive.recv_timeout(DEADLINE)
            .expect("missing cfg(test) capture_overflow wiring in run()");
        assert!(!fixture.client.read_scope.volume_allowed());
        assert!(!fixture.cache.join("index-v4.sqlite").exists());
        assert!(!fixture.cache.join("owner.lock").exists());
        fixture.settled();
        assert_eq!(fixture.snapshot().panels, 0);
        Self { fixture, overflow }
    }

    fn manage(&self, action: management::Action) -> management::Status {
        static REQUEST: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(7_100_000);
        let request = REQUEST.fetch_add(1, Ordering::SeqCst);
        let (reply, receive) = mpsc::sync_channel(1);
        self.fixture.client.send(Command::Manage { request, action, reply }).unwrap();
        let reply = receive.recv_timeout(DEADLINE).expect("actor management response");
        assert_eq!(reply.request, request);
        reply.result.unwrap()
    }

    fn status(&self) -> management::Status {
        self.manage(management::Action::Inspect)
    }

    // Source basis: lib.rs:2394-2396 receives one Command (not a drain loop),
    // after lib.rs:1852-1875 notify polling and 2150-2365 Scan polling.
    // run consumes at most one Command per loop. Two ordered round trips fence
    // an event sent while the actor was already blocked in recv_timeout after
    // its Scan/notify polling stage. Each call site injects only one Scan.
    fn fence(&self) -> Snapshot {
        let _ = self.status();
        let _ = self.status();
        self.fixture.snapshot()
    }

    fn wait_status(&self, predicate: impl Fn(&management::Status) -> bool)
        -> management::Status
    {
        let until = Instant::now() + DEADLINE;
        loop {
            let status = self.status();
            if predicate(&status) { return status; }
            assert!(Instant::now() < until, "actor status deadline: {status:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn synthetic_source_revision(&self) -> Entry {
        let mut entry = fm_platform_windows::inspect(
            &self.fixture.root.join("source.txt")).unwrap();
        // Same captured identity, synthetic metadata only. This is deliberately
        // not labelled as a new handle-verified filesystem observation.
        entry.details.verification = EntryVerification::DirectorySnapshot;
        entry.size = 123_456;
        entry.modified_ms = entry.modified_ms.saturating_add(1);
        entry
    }

    fn fail_before_sql(&self) -> (LoadState, Snapshot) {
        let before = self.fence();
        let injection = LowSpace::new(&self.fixture.cache);
        self.fixture.scans.send(Scan::Batch {
            root: self.fixture.root.clone(), epoch: before.epoch,
            entries: vec![self.synthetic_source_revision()],
        }).unwrap();
        let status = self.wait_status(|s| s.roots.len() == 1
            && matches!(&s.roots[0].state, LoadState::Failed(_)) && !s.work_pending());
        drop(injection);
        let after = self.fence();
        assert_eq!(after.rows, before.rows);
        assert_eq!(after.changes, before.changes, "pre-SQL refusal wrote metadata");
        assert_eq!(after.epoch, before.epoch);
        assert!(after.active.is_none());
        (status.roots[0].state.clone(), after)
    }

    fn assert_failed_unchanged(&self, expected: &LoadState, before: &Snapshot) {
        let after = self.fence();
        let status = self.status();
        assert_eq!(status.roots.len(), 1);
        assert_eq!(&status.roots[0].state, expected, "first failure was overwritten");
        assert!(!status.work_pending());
        assert_eq!(after.epoch, before.epoch);
        assert_eq!(after.rows, before.rows);
        assert_eq!(after.changes, before.changes);
        assert_eq!(after.active, before.active);
        assert_eq!(after.panels, 0);
    }

    fn pulse_overflow_and_wait_consumed(&self) {
        assert!(!self.overflow.swap(true, Ordering::AcqRel));
        let until = Instant::now() + DEADLINE;
        while self.overflow.load(Ordering::Acquire) {
            let _ = self.status();
            assert!(Instant::now() < until, "production overflow atomic not consumed");
        }
        let _ = self.fence();
    }
}

struct LowSpace(PathBuf);
impl LowSpace {
    fn new(cache: &Path) -> Self {
        assert!(low_space_samples().lock().unwrap().insert(cache.to_path_buf()));
        Self(cache.to_path_buf())
    }
}
impl Drop for LowSpace {
    fn drop(&mut self) {
        low_space_samples().lock().unwrap().remove(&self.0);
    }
}

// Reuses the parent's existing scanner entry barrier. It retains the real
// producer and real active ownership, rather than manufacturing active state.
// Its parent implementation has a five-second bounded wait; release promptly.
struct HeldScan {
    root: PathBuf,
    entered: Receiver<Cancel>,
    release: Option<SyncSender<()>>,
}
impl HeldScan {
    fn new(root: &Path) -> Self {
        let (entered, receive) = mpsc::sync_channel(1);
        let (release, parked) = mpsc::sync_channel(1);
        assert!(scan_holds().lock().unwrap()
            .insert(root.to_path_buf(), (entered, parked)).is_none());
        Self { root: root.to_path_buf(), entered: receive, release: Some(release) }
    }
    fn wait_entered(&self) -> Cancel {
        self.entered.recv_timeout(DEADLINE).expect(
            "expected owned scan did not start; baseline characterization may have changed")
    }
    fn release(mut self) {
        self.release.take().unwrap().send(()).expect("held scan was released too late");
    }
}
impl Drop for HeldScan {
    fn drop(&mut self) {
        scan_holds().lock().unwrap().remove(&self.root);
        if let Some(release) = self.release.take() { let _ = release.try_send(()); }
    }
}

// A panic while waiting must still release the parent's actor-side hold.
struct HeldBatch {
    root: PathBuf,
    entered: Receiver<()>,
    release: Option<SyncSender<()>>,
}
impl HeldBatch {
    fn new(root: &Path) -> Self {
        let (entered, release) = park_batch(root);
        Self { root: root.to_path_buf(), entered, release: Some(release) }
    }
    fn wait_entered(&self) {
        self.entered.recv_timeout(DEADLINE)
            .expect("current-epoch Scan FIFO sentinel was not admitted");
    }
    fn release(mut self) {
        self.release.take().unwrap().send(()).expect("held batch was released too late");
    }
}
impl Drop for HeldBatch {
    fn drop(&mut self) {
        batch_holds().lock().unwrap().remove(&self.root);
        if let Some(release) = self.release.take() { let _ = release.try_send(()); }
    }
}

fn scan_cases(root: &Path, epoch: i64, entry: Entry) -> Vec<Scan> {
    vec![
        Scan::Backend { root: root.to_path_buf(), epoch,
            mode: "synthetic-rejected-backend".into(), reason: "contract fixture".into(),
            volume: String::new(), cursor: None },
        Scan::NormalBaseline { root: root.to_path_buf(), epoch },
        Scan::Remove { root: root.to_path_buf(), epoch,
            paths: vec![root.join("source.txt")] },
        Scan::Batch { root: root.to_path_buf(), epoch, entries: vec![entry] },
        Scan::End { root: root.to_path_buf(), epoch,
            state: LoadState::Complete, issues: 0 },
    ]
}

#[test]
fn characterize_notify_ingress_refreshes_owned_source_without_panels() {
    let _serial = case_lock();
    let actor = Actor::new("notify-positive");
    let before = actor.fence();
    let file = actor.fixture.root.join("notified.txt");
    let payload = b"synthetic notification fixture";
    std::fs::write(&file, payload).unwrap();
    actor.fixture.notify(vec![file.clone(), file.clone()]);
    actor.fixture.wait(|s| s.rows.iter()
        .any(|(path, size)| path == &file.to_string_lossy() && *size == payload.len() as u64));
    let after = actor.fence();
    assert_eq!(after.rows.len(), 2);
    assert_eq!(after.epoch, before.epoch, "ordinary delta should keep its root epoch");
    assert_eq!(after.panels, 0);
    assert!(!actor.status().work_pending());
    println!("MONITOR_CONTRACT notify_ingress=true native_watcher=false private_memory=true rows=2");
}

#[test]
fn characterize_failed_root_rejects_scan_notify_error_and_actual_overflow_signal() {
    let _serial = case_lock();
    let actor = Actor::new("failed-boundaries");
    let (failure, before) = actor.fail_before_sql();
    for event in scan_cases(&actor.fixture.root, before.epoch,
        actor.synthetic_source_revision())
    {
        actor.fixture.scans.send(event).unwrap();
        actor.assert_failed_unchanged(&failure, &before);
    }
    actor.fixture.notify(vec![actor.fixture.root.join("source.txt")]);
    // Notify's delta has an existing 150 ms deadline. Fence ingress first, then
    // check repeatedly beyond that deadline instead of mistaking queue delay
    // for rejection. This is a bounded observation, not a general liveness proof.
    let _ = actor.fence();
    let until = Instant::now() + Duration::from_millis(350);
    while Instant::now() < until {
        actor.assert_failed_unchanged(&failure, &before);
        thread::sleep(Duration::from_millis(10));
    }
    actor.fixture.events.send(Err(notify::Error::generic(
        "synthetic transport error; no native monitor was opened"))).unwrap();
    actor.assert_failed_unchanged(&failure, &before);
    actor.pulse_overflow_and_wait_consumed();
    actor.assert_failed_unchanged(&failure, &before);
    println!("MONITOR_CONTRACT failed_latched=true same_epoch_scan_rejected=true notify_error=true actual_actor_overflow=true physical_overflow=false");
}

#[test]
fn characterize_healthy_actual_overflow_signal_resyncs_to_a_new_epoch() {
    let _serial = case_lock();
    let actor = Actor::new("healthy-overflow");
    let before = actor.fence();
    let hold = HeldScan::new(&actor.fixture.root);
    actor.pulse_overflow_and_wait_consumed();
    let cancel = hold.wait_entered();
    assert!(!cancel.is_cancelled());
    let during = actor.fence();
    assert!(during.epoch > before.epoch);
    assert_eq!(during.active, Some((actor.fixture.root.clone(), during.epoch)));
    assert!(actor.status().work_pending());
    hold.release();
    actor.fixture.settled();
    let after = actor.fence();
    assert_eq!(after.rows, before.rows);
    assert_eq!(after.epoch, during.epoch);
    assert!(after.active.is_none());
    println!("MONITOR_CONTRACT healthy_overflow_resync=true old_epoch={} new_epoch={} native_watcher=false",
        before.epoch, after.epoch);
}

#[test]
fn characterize_rebuild_rejects_all_old_epoch_scans_and_late_current_end() {
    let _serial = case_lock();
    let actor = Actor::new("epoch-rejection");
    let old = actor.fence();
    let hold = HeldScan::new(&actor.fixture.root);
    let root = fm_platform_windows::locate(&actor.fixture.root).unwrap();
    actor.manage(management::Action::Rebuild(root));
    let cancel = hold.wait_entered();
    let before = actor.fence();
    assert!(before.epoch > old.epoch);
    assert_eq!(before.active, Some((actor.fixture.root.clone(), before.epoch)));
    for event in scan_cases(&actor.fixture.root, old.epoch,
        actor.synthetic_source_revision())
    {
        actor.fixture.scans.send(event).unwrap();
    }
    // FIFO consumer barrier: a legal current-epoch empty Batch follows all five
    // old events on the SAME Scan channel. The parent's batch hook acknowledges
    // the actor reaching the accepted Batch. An empty guarded transaction adds
    // no SQL row changes, so old-event writes remain detectable below.
    // A regression accepting the old Batch can steal this hook, but its
    // deliberately changed source metadata still fails the zero-write check.
    let sentinel = HeldBatch::new(&actor.fixture.root);
    actor.fixture.scans.send(Scan::Batch {
        root: actor.fixture.root.clone(), epoch: before.epoch, entries: Vec::new(),
    }).unwrap();
    sentinel.wait_entered();
    sentinel.release(); // The actor cannot answer probes until this release.
    let after = actor.fence();
    assert_eq!(after.epoch, before.epoch);
    assert_eq!(after.active, before.active, "old End stole current active ownership");
    assert_eq!(after.rows, before.rows);
    assert_eq!(after.changes, before.changes, "old epoch reached a SQL mutation");
    assert!(!cancel.is_cancelled());
    let status = actor.status();
    assert!(matches!(&status.roots[0].state, LoadState::Loading));
    assert!(status.work_pending());
    hold.release();
    actor.fixture.settled();
    let settled = actor.fence();
    let terminal = actor.status().roots[0].state.clone();
    for state in [LoadState::Complete, LoadState::Cancelled,
        LoadState::Failed("late synthetic terminal".into())]
    {
        actor.fixture.scans.send(Scan::End {
            root: actor.fixture.root.clone(), epoch: settled.epoch, state, issues: 99,
        }).unwrap();
        let after = actor.fence();
        assert_eq!(after.rows, settled.rows);
        assert_eq!(after.changes, settled.changes);
        assert!(after.active.is_none());
        assert_eq!(actor.status().roots[0].state, terminal);
    }
    println!("MONITOR_CONTRACT stale_scan_variants=5 old_epoch_rejected=true late_end_variants=3 active_owner_preserved=true");
}

#[test]
fn characterize_current_notification_gap_revives_previously_failed_root() {
    let _serial = case_lock();
    let actor = Actor::new("gap-characterization");
    let (failure, before) = actor.fail_before_sql();
    assert!(matches!(failure, LoadState::Failed(_)));
    let hold = HeldScan::new(&actor.fixture.root);
    actor.fixture.client.send(Command::NotificationGap).unwrap();
    let cancel = hold.wait_entered();
    let during = actor.fence();
    let status = actor.status();
    // Deliberately characterize the frozen branch, NOT the desired invariant.
    // If Gap is repaired to preserve Failed, this assertion/entry wait changes:
    // review the baseline expectation; do not weaken the production latch.
    assert!(during.epoch > before.epoch, "Gap did not revive the failed root");
    assert_eq!(during.active, Some((actor.fixture.root.clone(), during.epoch)));
    assert!(matches!(&status.roots[0].state, LoadState::Loading));
    assert!(status.work_pending());
    assert!(!cancel.is_cancelled());
    hold.release();
    actor.fixture.settled();
    let after = actor.fence();
    assert_eq!(after.rows, before.rows);
    assert!(after.active.is_none());
    assert!(matches!(&actor.status().roots[0].state, LoadState::Complete | LoadState::Empty));
    println!("MONITOR_CONTRACT characterization_only=true notification_gap_revived_failed=true failure_latch_invariant_conflict=true old_epoch={} new_epoch={} explicit_rebuild_sent=false",
        before.epoch, after.epoch);
}
