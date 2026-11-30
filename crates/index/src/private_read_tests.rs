//! Regression definitions for the actual consumers. NOT RUN in source-only phase.
use super::*;
use crate::read_scope::{ReadBinding, ReadScope};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
fn volume_traps()->&'static std::sync::Mutex<HashMap<PathBuf,Arc<AtomicU64>>>{
    static TRAPS:std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf,Arc<AtomicU64>>>>=std::sync::OnceLock::new();
    TRAPS.get_or_init(Default::default)
}
pub(super) fn volume_probe(path:&Path){
    let counter=volume_traps().lock().unwrap().get(path).cloned();
    if let Some(counter)=counter {counter.fetch_add(1,AtomicOrdering::SeqCst);panic!("private-read-test-volume-boundary-before-native");}
}
struct VolumeTrap{path:PathBuf,counter:Arc<AtomicU64>}
impl VolumeTrap{
    fn new(path:&Path)->Self{let counter=Arc::new(AtomicU64::new(0));assert!(volume_traps().lock().unwrap().insert(path.to_path_buf(),counter.clone()).is_none());Self{path:path.to_path_buf(),counter}}
    fn hits(&self)->u64{self.counter.load(AtomicOrdering::SeqCst)}
}
impl Drop for VolumeTrap{fn drop(&mut self){volume_traps().lock().unwrap().remove(&self.path);}}
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let base = PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT")
            .expect("explicit owned FM_PRIVATE_READ_TEST_ROOT required"))
            .join(format!("private-read-{}-{}",std::process::id(),NEXT.fetch_add(1,AtomicOrdering::SeqCst)));
        assert!(!base.exists());
        std::fs::create_dir_all(base.join("allowed/sub")).unwrap();
        std::fs::create_dir_all(base.join("allowed-sibling")).unwrap();
        std::fs::write(base.join("allowed/positive-private.txt"), b"owned").unwrap();
        Self(base)
    }
    fn scope(&self)->ReadScope {ReadScope::private(vec![self.0.join("allowed")]).unwrap()}
}
impl Drop for Fixture {fn drop(&mut self){let _=std::fs::remove_dir_all(&self.0);}}
#[test]
fn private_nonvolume_scan_never_installs_a_volume_cursor() {
    let f=Fixture::new();let scope=f.scope();let path=f.0.join("allowed");
    let root=fm_platform_windows::locate(&path).unwrap();
    let (tx,rx)=mpsc::sync_channel(64);
    let store=Store::open_with_scope(&f.0.join("cache"),scope.clone()).unwrap();
    let exclusions=store.exclusions.clone();drop(store);
    let trap=VolumeTrap::new(&path);
    scan(root,1,None,tx,f.0.join("cache"),Cancel::default(),exclusions,scope);
    assert_eq!(trap.hits(),0);
    let events=rx.into_iter().collect::<Vec<_>>();
    assert!(events.iter().any(|e|matches!(e,Scan::Batch{entries,..} if entries.iter().any(|e|e.name=="positive-private.txt"))));
    assert!(!events.iter().any(|e|matches!(e,Scan::Backend{cursor:Some(_),..})));
    assert!(events.iter().any(|e|matches!(e,Scan::End{state:LoadState::Complete,..})));
}
#[test]
fn private_store_ignores_existing_database_and_cursor_bytes() {
    let f=Fixture::new();let cache=f.0.join("cache");std::fs::create_dir(&cache).unwrap();
    let poison=b"old database must not be opened or rewritten";
    std::fs::write(cache.join("index-v4.sqlite"),poison).unwrap();
    let s=Store::open_with_scope(&cache,f.scope()).unwrap();
    assert_eq!(s.db.query_row("SELECT count(*) FROM roots",[],|r|r.get::<_,u64>(0)).unwrap(),0);
    let file=fm_platform_windows::locate(&f.0.join("allowed")).unwrap();
    // A malformed saved checkpoint must never be parsed in private mode.
    s.db.execute("INSERT INTO cursor_checkpoint VALUES(?,?)",params![raw(&file.path),"not-json"]).unwrap();
    assert!(cursor_recovery::load(&s,&file).unwrap().is_none());
    assert_eq!(std::fs::read(cache.join("index-v4.sqlite")).unwrap(),poison);
    assert!(!cache.join("owner.lock").exists());
}
#[test]
fn private_actor_accepts_owned_register_but_rejects_sibling_and_global() {
    let f=Fixture::new();let client=Client::start_with_read_scope(f.0.join("cache"),None,f.scope()).unwrap();
    client.send(Command::Register(f.0.join("allowed"))).unwrap();
    assert!(client.send(Command::Register(f.0.join("allowed-sibling"))).is_err());
    let(tx,_rx)=mpsc::sync_channel(8);
    assert!(client.send(Command::Search{ticket:Ticket{session:1,lane:Lane::Query,generation:1},
        path:f.0.join("allowed"),expected:None,scope:Scope::Global,options:ViewOptions::default(),
        query_generation:1,cancel:Cancel::default(),reply:tx}).is_err());
}
#[test]
fn private_register_rechecks_at_actual_actor_consumer() {
    let f=Fixture::new();let s=Store::open_with_scope(&f.0.join("cache"),f.scope()).unwrap();let mut roots=HashMap::new();
    assert!(register(&s,&mut roots,f.0.join("allowed-sibling")).is_err());
    assert!(roots.is_empty());
    register(&s,&mut roots,f.0.join("allowed")).unwrap();
    assert!(roots.values().all(|r|r.recovery.is_none()&&r.journal.is_none()));
}
#[test]
fn private_binding_rejects_missing_legacy_malformed_or_changed_identity() {
    let hello=ipc::Request::Hello{major:ipc::PROTOCOL_MAJOR,minor:ipc::PROTOCOL_MINOR,schema:INDEX_SCHEMA,
        frame:MAX_FRAME_BYTES,generation:1,cache:ipc::WirePath(PathBuf::from(r"C:\unused")),read_binding:ReadBinding::Ordinary};
    let mut bytes=Vec::new();ipc::write_frame(&mut bytes,&hello).unwrap();
    assert!(matches!(ipc::read_frame::<ipc::Request>(&mut bytes.as_slice()).unwrap(),Some(ipc::Request::Hello{read_binding:ReadBinding::Ordinary,..})));
    let mut missing=serde_json::to_value(&hello).unwrap();missing["Hello"].as_object_mut().unwrap().remove("read_binding");
    assert!(serde_json::from_value::<ipc::Request>(missing).is_err());
    assert!(serde_json::from_str::<ReadBinding>(r#"{"Private":{"version":1}}"#).is_err());
    assert!(ReadScope::from_binding(ReadBinding::Private{version:1,roots:vec![]}).is_err());
    let f=Fixture::new();let binding=f.scope().binding();
    if let ReadBinding::Private{version,mut roots}=binding {
        roots[0].id.object=roots[0].id.object.wrapping_add(1);
        assert!(ReadScope::from_binding(ReadBinding::Private{version,roots}).is_err());
    } else {panic!("fixture lost private binding");}
}
#[test]
fn worker_binding_admission_rejects_old_future_and_malformed_before_startup() {
    let admit=|minor,binding|ipc::admit_read_binding(ipc::PROTOCOL_MAJOR,minor,INDEX_SCHEMA,MAX_FRAME_BYTES,binding);
    assert!(admit(ipc::PROTOCOL_MINOR,ReadBinding::Ordinary).unwrap().volume_allowed());
    for minor in [6,8,ipc::PROTOCOL_MINOR+1] {assert!(admit(minor,ReadBinding::Ordinary).is_err());}
    assert!(admit(ipc::PROTOCOL_MINOR,ReadBinding::Private{version:0,roots:vec![]}).is_err());
}
#[test]
fn malformed_sample_arguments_never_select_ordinary_mode() {
    for args in [vec!["--sample-root"],vec!["--sample-peer","C:\\owned"],
        vec!["--sample-root=bad"],vec!["--sample-root","a","--sample-root","b"]] {
        let args=args.into_iter().map(str::to_owned).collect::<Vec<_>>();
        assert!(ReadScope::from_sample_args(&args).is_err());
    }
    assert!(ReadScope::from_sample_args(&[]).unwrap().volume_allowed());
}
#[test]
fn private_path_leases_reject_components_and_short_name_aliases() {
    let f=Fixture::new();let scope=f.scope();
    assert!(scope.authorize(&f.0.join("allowed/sub")).is_ok());
    assert!(scope.authorize(&f.0.join("allowed-sibling")).is_err());
    assert!(scope.authorize(&f.0.join("allowed/../allowed-sibling")).is_err());
    assert!(scope.authorize(Path::new(r"C:\allowed\file:stream")).is_err());
    // Synthetic 8.3 names are rejected when canonical spelling differs; no
    // transport claim is made that this fixture volume creates short names.
    assert!(!crate::read_scope::same_spelling(Path::new(r"C:\OWNED~1"),Path::new(r"C:\owned-long")));
}
#[test]
fn private_dos_device_aliases_fail_in_shape_gate_before_handle_open() {
    for name in ["NUL","con.txt","AUX","prn.log","CONIN$","CONOUT$","CLOCK$","COM1","LPT9.txt","COM\u{b9}","LPT\u{b2}"] {
        let path=PathBuf::from(r"C:\owned").join(name);
        assert_eq!(crate::read_scope::path_shape(&path).unwrap_err(),"Private DOS device components are not allowed");
    }
    assert!(crate::read_scope::path_shape(Path::new(r"C:\owned\company.txt")).is_ok());
}
#[test]
fn ordinary_mode_retains_the_volume_callback_capability() {
    assert!(ReadScope::ordinary().volume_allowed());
    assert!(ReadScope::ordinary().authorize(Path::new("unvalidated ordinary path")).is_ok());
    let f=Fixture::new();assert!(!f.scope().volume_allowed());
}
#[test]
fn volume_tripwire_is_reached_before_any_native_callback() {
    let f=Fixture::new();let path=f.0.join("allowed");let trap=VolumeTrap::new(&path);
    assert!(std::panic::catch_unwind(||volume_probe(&path)).is_err());
    assert_eq!(trap.hits(),1);
}
#[test]
fn private_completed_actor_maintenance_never_reaches_volume_read() {
    let f=Fixture::new();let path=f.0.join("allowed");let trap=VolumeTrap::new(&path);
    let client=Client::start_with_read_scope(f.0.join("cache"),None,f.scope()).unwrap();
    let(tx,rx)=mpsc::sync_channel(64);let ticket=Ticket{session:77,lane:Lane::Query,generation:1};
    let mut options=ViewOptions::default();options.query=Some("positive-private".into());
    client.send(Command::Search{ticket,path,expected:None,scope:Scope::Subtree,options,
        query_generation:1,cancel:Cancel::default(),reply:tx}).unwrap();
    let deadline=Instant::now()+Duration::from_secs(10);let mut complete=false;
    while Instant::now()<deadline {
        if let Ok(DirectoryUpdate::View(view))=rx.recv_timeout(Duration::from_millis(100)) {
            if matches!(view.state,LoadState::Complete|LoadState::Empty){assert_eq!(view.rows,1);complete=true;break;}
        }
    }
    assert!(complete,"private real actor did not finish owned positive query");
    // Keep the real panel alive across the actual one-second maintenance trigger.
    std::thread::sleep(Duration::from_millis(2200));
    let(tx,rx)=mpsc::sync_channel(1);
    client.send(Command::Manage{request:88,action:management::Action::Inspect,reply:tx}).unwrap();
    let status=rx.recv_timeout(Duration::from_secs(3)).unwrap().result.unwrap();
    assert!(status.roots.iter().all(|r|!r.cursor_committed));assert_eq!(trap.hits(),0);
}
#[test]
fn private_cursor_persist_and_recovery_promote_fail_before_database_access() {
    let f=Fixture::new();let path=f.0.join("allowed");let mut store=Store::open_with_scope(&f.0.join("cache"),f.scope()).unwrap();
    let file=fm_platform_windows::locate(&path).unwrap();
    let cursor=ntfs_backend::Cursor{volume:fm_platform_windows::ntfs::Volume{mount:PathBuf::from(r"C:\"),guid:"synthetic-only".into(),serial:file.id.volume,filesystem:"NTFS".into()},journal_id:1,next_usn:1};
    // No registered row exists: rejection must be the capability, not SQL lookup.
    assert_eq!(cursor_recovery::persist(&mut store,&path,&cursor).unwrap_err().to_string(),"Private index cannot persist a volume cursor");
    assert_eq!(cursor_recovery::promote(&mut store,&file,1,2,&[]).unwrap_err().to_string(),"Private index cannot promote journal recovery");
}
#[test]
fn private_reparse_child_is_rejected_before_inspection_or_enumeration() {
    let f=Fixture::new();let link=f.0.join("allowed/escape");
    // Future admission must explicitly allow creation of this owned fixture link;
    // setup failure is ERROR/FAIL, never a skipped or counted GREEN case.
    std::os::windows::fs::symlink_dir(f.0.join("allowed-sibling"),&link).expect("owned link fixture requires Windows symlink capability");
    let scope=f.scope();assert!(scope.authorize(&link).is_err());
    assert!(scope.authorize(&link.join("leaf")).is_err());
}
#[test]
fn private_lease_blocks_component_write_and_rename_until_read_finishes() {
    use std::os::windows::fs::OpenOptionsExt;
    let f=Fixture::new();let scope=f.scope();let sub=f.0.join("allowed/sub");
    let lease=scope.authorize(&sub).unwrap();
    assert!(std::fs::OpenOptions::new().access_mode(0x40000000).share_mode(7).custom_flags(0x02000000|0x00200000).open(&sub).is_err());
    assert!(std::fs::rename(&sub,f.0.join("allowed/moved")).is_err());
    drop(lease);
    std::fs::rename(&sub,f.0.join("allowed/moved")).unwrap();
}

// R1: observe the real metadata seam without replacing the production verifier.
// Each callback is scoped to an owned fixture path; never a global native switch.
type ReleaseObserver = Arc<dyn Fn(&Path) + Send + Sync>;
fn release_observers() -> &'static std::sync::Mutex<HashMap<PathBuf, ReleaseObserver>> {
    static OBSERVERS: std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf, ReleaseObserver>>> = std::sync::OnceLock::new();
    OBSERVERS.get_or_init(Default::default)
}
pub(super) fn release_verify_probe(path: &Path) {
    let observer = release_observers().lock().unwrap().get(path).cloned();
    if let Some(observer) = observer { observer(path); }
}
struct ReleaseProbe { path: PathBuf, hits: Arc<AtomicU64> }
impl ReleaseProbe {
    fn new(path: &Path, observer: impl Fn(&Path) + Send + Sync + 'static) -> Self {
        let hits = Arc::new(AtomicU64::new(0));
        let counter = hits.clone();
        assert!(release_observers().lock().unwrap().insert(path.to_path_buf(), Arc::new(move |path| {
            counter.fetch_add(1, AtomicOrdering::SeqCst);
            observer(path);
        })).is_none());
        Self { path: path.to_path_buf(), hits }
    }
    fn hits(&self) -> u64 { self.hits.load(AtomicOrdering::SeqCst) }
}
impl Drop for ReleaseProbe {
    fn drop(&mut self) { release_observers().lock().unwrap().remove(&self.path); }
}
fn release_panel(file: LocatedFile, session: u64) -> Panel {
    let (reply, _rx) = mpsc::sync_channel(1);
    let cancel = Cancel::default(); cancel.cancel();
    Panel {
        path: file.path.clone(), bound_root: Some(file), preview_signature: None,
        ticket: Ticket { session, lane: Lane::Query, generation: 1 }, scope: Scope::Subtree,
        options: ViewOptions::default(), query_generation: 1, cancel, reply,
        revision: 0, selection_revision: 0, total: 0, primary: None,
        preview_changed: false, dirty: false, anchor: 0, anchor_row: None,
        last: Instant::now(), cancelled: true, restore: None,
    }
}
#[test]
fn release_pause_private_deep_root_holds_lease_through_real_verify_and_resumes() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new();
    let middle = f.0.join("allowed/middle");
    let path = middle.join("leaf");
    std::fs::create_dir_all(&path).unwrap();
    let store = Store::open_with_scope(&f.0.join("cache"), f.scope()).unwrap();
    let mut roots = HashMap::new(); register(&store, &mut roots, path.clone()).unwrap();
    let epoch = roots[&path].epoch;
    let panel = release_panel(roots[&path].file.clone(), 901);
    let ticket = panel.ticket;
    let mut panels = HashMap::from([(ticket.session, panel)]);
    let paths = vec![middle.clone()];
    let guard = file_reads().pause(&paths, &Cancel::default()).unwrap();
    let moved = f.0.join("allowed/moved");
    let lease_middle = middle.clone();
    let probe = ReleaseProbe::new(&path, move |path| {
        assert!(file_reads().paused(path, false), "barrier must retain pause through verify");
        assert!(std::fs::rename(&lease_middle, &moved).is_err(), "ancestor lease ended before verify");
        assert!(std::fs::OpenOptions::new().access_mode(0x40000000).share_mode(7)
            .custom_flags(0x02000000 | 0x00200000).open(path).is_err(), "lease permitted a conflicting writer");
    });
    let resumed = Cancel::default();
    release_read_pause(&store, &mut roots, &mut panels, guard, paths, vec![(ticket, resumed.clone())]);
    assert_eq!(probe.hits(), 1);
    assert_eq!(roots[&path].epoch, epoch); assert!(!roots[&path].awaiting_receipt);
    assert!(!file_reads().paused(&path, false));
    assert!(!panels[&ticket.session].cancelled); assert!(panels[&ticket.session].dirty);
    resumed.cancel(); assert!(panels[&ticket.session].cancel.is_cancelled());
    drop(probe);
    // Normal return released the component lease as well as the pause guard.
    std::fs::rename(&middle, f.0.join("allowed/after-release")).unwrap();
}

// Synthetic non-native cursor/checkpoint state tests the barrier's exact cleanup;
// neither this helper nor these values open a volume or invoke journal APIs.
fn seed_release_state(root: &mut Root) {
    let cursor = ntfs_backend::Cursor {
        volume: fm_platform_windows::ntfs::Volume {
            mount: PathBuf::from(r"C:\"), guid: "synthetic-r1-not-opened".into(),
            serial: root.file.id.volume, filesystem: "NTFS".into(),
        }, journal_id: 7, next_usn: 9,
    };
    root.recovery = Some(serde_json::from_value(serde_json::json!({
        "version": 1, "root": root.file.clone(), "epoch": root.epoch, "cursor": cursor.clone()
    })).unwrap());
    root.cursor = Some(cursor.clone()); root.journal = Some(cursor);
    root.queued = true; root.awaiting_receipt = false;
}
fn assert_release_refusal(store: &Store, root: &Root, old_epoch: i64) {
    assert!(root.awaiting_receipt); assert!(!root.queued); assert_eq!(root.epoch, old_epoch + 1);
    assert!(root.cursor.is_none()); assert!(root.journal.is_none()); assert!(root.recovery.is_none());
    assert!(matches!(&root.state, LoadState::Partial(_)));
    let (epoch, state, entry): (i64, String, String) = store.db.query_row(
        "SELECT epoch,state,entry FROM roots WHERE path=?", [raw(&root.file.path)],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).unwrap();
    assert_eq!(epoch, root.epoch); assert_eq!(state, "awaiting captured receipt");
    assert_eq!(serde_json::from_str::<LocatedFile>(&entry).unwrap(), root.file);
}
#[test]
fn release_pause_intermediate_link_refuses_before_verify_and_settles_sessions() {
    let f = Fixture::new();
    let middle = f.0.join("allowed/middle"); let bad = middle.join("leaf");
    let good = f.0.join("allowed/good");
    std::fs::create_dir_all(&bad).unwrap(); std::fs::create_dir(&good).unwrap();
    std::fs::create_dir(f.0.join("allowed-sibling/leaf")).unwrap();
    let store = Store::open_with_scope(&f.0.join("cache"), f.scope()).unwrap();
    let mut roots = HashMap::new();
    register(&store, &mut roots, bad.clone()).unwrap(); register(&store, &mut roots, good.clone()).unwrap();
    seed_release_state(roots.get_mut(&bad).unwrap()); let epoch = roots[&bad].epoch;
    let bad_panel = release_panel(roots[&bad].file.clone(), 902);
    let good_panel = release_panel(roots[&good].file.clone(), 903);
    let stale_panel = release_panel(roots[&good].file.clone(), 904);
    let bad_ticket = bad_panel.ticket; let good_ticket = good_panel.ticket;
    let stale_ticket = Ticket { generation: 2, ..stale_panel.ticket };
    let mut panels = HashMap::from([(902, bad_panel), (903, good_panel), (904, stale_panel)]);
    let paths = vec![f.0.join("allowed")];
    let guard = file_reads().pause(&paths, &Cancel::default()).unwrap();
    // Registration/scan leases are gone; mutate the intermediate component only
    // during the real pause. The link points to our fixture, never user data.
    let saved = f.0.join("allowed/saved-middle"); std::fs::rename(&middle, &saved).unwrap();
    std::os::windows::fs::symlink_dir(f.0.join("allowed-sibling"), &middle)
        .expect("owned R1 link fixture requires explicit Windows symlink capability; never skip");
    let probe = ReleaseProbe::new(&bad, |_| {});
    let good_probe = ReleaseProbe::new(&good, |_| {});
    release_read_pause(&store, &mut roots, &mut panels, guard, paths, vec![
        (bad_ticket, Cancel::default()), (good_ticket, Cancel::default()), (stale_ticket, Cancel::default())
    ]);
    assert_eq!(probe.hits(), 0, "private refusal must precede native verify");
    assert_eq!(good_probe.hits(), 1, "one denied root must not abandon other roots");
    assert_release_refusal(&store, &roots[&bad], epoch);
    assert!(!file_reads().paused(&bad, false)); assert!(!file_reads().paused(&good, false));
    assert!(panels[&902].cancelled); assert!(!panels[&902].dirty);
    assert!(!panels[&903].cancelled); assert!(panels[&903].dirty);
    assert!(panels[&904].cancelled); assert!(!panels[&904].dirty);
    assert!(file_reads().enter(&good, false, &Cancel::default()).is_ok());
    std::fs::remove_dir(&middle).unwrap(); std::fs::rename(&saved, &middle).unwrap();
}
#[test]
fn release_pause_missing_retained_path_refuses_before_verify() {
    let f = Fixture::new(); let middle = f.0.join("allowed/middle"); let path = middle.join("leaf");
    std::fs::create_dir_all(&path).unwrap();
    let store = Store::open_with_scope(&f.0.join("cache"), f.scope()).unwrap();
    let mut roots = HashMap::new(); register(&store, &mut roots, path.clone()).unwrap();
    seed_release_state(roots.get_mut(&path).unwrap()); let epoch = roots[&path].epoch;
    let panel = release_panel(roots[&path].file.clone(), 905); let ticket = panel.ticket;
    let mut panels = HashMap::from([(905, panel)]); let paths = vec![middle.clone()];
    let guard = file_reads().pause(&paths, &Cancel::default()).unwrap();
    // The captured path disappears during the pause. A missing component is
    // unavailable, not an empty identity or a successful authorization.
    std::fs::rename(&middle, f.0.join("allowed/retained-middle")).unwrap();
    let probe = ReleaseProbe::new(&path, |_| {});
    release_read_pause(&store, &mut roots, &mut panels, guard, paths, vec![(ticket, Cancel::default())]);
    assert_eq!(probe.hits(), 0); assert_release_refusal(&store, &roots[&path], epoch);
    assert!(!file_reads().paused(&path, false)); assert!(panels[&905].cancelled);
}
#[test]
fn release_pause_checks_each_matching_root_not_only_input_paths() {
    let f = Fixture::new(); let middle = f.0.join("allowed/middle");
    let first = middle.join("first"); let second = middle.join("second"); let other = f.0.join("allowed/other");
    for p in [&first, &second, &other] { std::fs::create_dir_all(p).unwrap(); }
    let store = Store::open_with_scope(&f.0.join("cache"), f.scope()).unwrap();
    let mut roots = HashMap::new();
    for p in [&first, &second, &other] { register(&store, &mut roots, p.clone()).unwrap(); }
    let first_probe = ReleaseProbe::new(&first, |_| {}); let second_probe = ReleaseProbe::new(&second, |_| {});
    let probe = ReleaseProbe::new(&other, |_| {});
    let mut panels = HashMap::new(); let paths = vec![middle];
    let guard = file_reads().pause(&paths, &Cancel::default()).unwrap();
    release_read_pause(&store, &mut roots, &mut panels, guard, paths, vec![]);
    assert_eq!(first_probe.hits(), 1); assert_eq!(second_probe.hits(), 1); assert_eq!(probe.hits(), 0);
    assert!(roots.values().all(|r| !r.awaiting_receipt)); assert!(!file_reads().paused(&first, false));
}
#[test]
fn release_pause_ordinary_mode_keeps_verify_guard_and_resume() {
    let f = Fixture::new(); let path = f.0.join("allowed/sub");
    let store = Store::open(&f.0.join("ordinary-cache")).unwrap();
    let mut roots = HashMap::new(); register(&store, &mut roots, path.clone()).unwrap();
    seed_release_state(roots.get_mut(&path).unwrap()); let epoch = roots[&path].epoch;
    let panel = release_panel(roots[&path].file.clone(), 906); let ticket = panel.ticket;
    let mut global = release_panel(roots[&path].file.clone(), 907);
    global.scope = Scope::Global; global.bound_root = None; let global_ticket = global.ticket;
    let mut panels = HashMap::from([(906, panel), (907, global)]);
    let paths = vec![path.clone()]; let guard = file_reads().pause(&paths, &Cancel::default()).unwrap();
    let probe = ReleaseProbe::new(&path, |p| assert!(file_reads().paused(p, false)));
    release_read_pause(&store, &mut roots, &mut panels, guard, paths, vec![(ticket, Cancel::default()), (global_ticket, Cancel::default())]);
    assert_eq!(probe.hits(), 1); assert_eq!(roots[&path].epoch, epoch); assert!(!roots[&path].awaiting_receipt);
    assert!(roots[&path].cursor.is_some()); assert!(roots[&path].journal.is_some()); assert!(roots[&path].recovery.is_some());
    assert!(!file_reads().paused(&path, false)); assert!(panels.values().all(|p| !p.cancelled && p.dirty));
    assert!(store.read_scope.volume_allowed());
}
#[test]
fn release_pause_ordinary_identity_change_keeps_receipt_cleanup() {
    let f = Fixture::new(); let path = f.0.join("allowed/sub");
    let store = Store::open(&f.0.join("ordinary-cache")).unwrap();
    let mut roots = HashMap::new(); register(&store, &mut roots, path.clone()).unwrap();
    seed_release_state(roots.get_mut(&path).unwrap()); let epoch = roots[&path].epoch;
    let panel = release_panel(roots[&path].file.clone(), 908); let ticket = panel.ticket;
    let mut panels = HashMap::from([(908, panel)]); let paths = vec![path.clone()];
    let guard = file_reads().pause(&paths, &Cancel::default()).unwrap();
    std::fs::rename(&path, f.0.join("allowed/retained-sub")).unwrap(); std::fs::create_dir(&path).unwrap();
    let probe = ReleaseProbe::new(&path, |_| {});
    release_read_pause(&store, &mut roots, &mut panels, guard, paths, vec![(ticket, Cancel::default())]);
    assert_eq!(probe.hits(), 1, "ordinary mode still performs the original identity verifier");
    assert_release_refusal(&store, &roots[&path], epoch);
    assert!(!file_reads().paused(&path, false)); assert!(panels[&908].cancelled);
}

#[test]
fn configured_root_guard_keeps_root_protected_without_extending_child_lease() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new(); let root = f.0.join("allowed"); let sub = root.join("sub");
    let scope = f.scope(); let peer = scope.clone();
    let lease = scope.authorize(&sub).unwrap();
    assert!(std::fs::rename(&root, f.0.join("moved-root")).is_err(), "active root must not move");
    assert!(std::fs::rename(&sub, root.join("moved-sub")).is_err(), "active child lease must block rename");
    drop(lease); drop(scope);
    assert!(std::fs::rename(&root, f.0.join("moved-root")).is_err(), "remaining scope must protect configured root");
    // Idle scope anchors deny DELETE, not WRITE. This is a sharing probe,
    // not evidence that a reparse tag was installed or followed.
    let writer = std::fs::OpenOptions::new().access_mode(0x40000000).share_mode(7)
        .custom_flags(0x02000000 | 0x00200000).open(&root)
        .expect("idle configured root permits a write-capable open");
    assert!(peer.authorize(&sub).is_err(), "active read admission must reject the held root writer");
    drop(writer);
    let restored = peer.authorize(&sub).expect("read admission must recover after the writer closes");
    assert!(restored.inspect(&sub).unwrap().is_dir);
    drop(restored);
    assert_eq!(peer.inspect(&root.join("positive-private.txt")).unwrap().size, 5);
    assert_eq!(std::fs::read(root.join("positive-private.txt")).unwrap(), b"owned");
    let moved = root.join("moved-sub");
    std::fs::rename(&sub, &moved).expect("released component lease must permit child rename while root stays protected");
    assert!(peer.authorize(&moved).is_ok());
    drop(peer);
    std::fs::rename(&root, f.0.join("moved-root")).expect("last configured-root guard must release normally");
}

#[test]
fn configured_root_guard_rejects_empty_root_replacement_until_last_scope_drop() {
    let f = Fixture::new(); let root = f.0.join("empty-root");
    std::fs::create_dir(&root).unwrap();
    let scope = ReadScope::private(vec![root.clone()]).unwrap(); let peer = scope.clone();
    let id = fm_platform_windows::locate(&root).unwrap().id;
    assert_eq!(std::fs::remove_dir(&root).unwrap_err().raw_os_error(), Some(32));
    assert_eq!(fm_platform_windows::locate(&root).unwrap().id, id);
    drop(scope);
    assert_eq!(std::fs::rename(&root, f.0.join("saved-root")).unwrap_err().raw_os_error(), Some(32));
    drop(peer);
    std::fs::remove_dir(&root).expect("last guard must permit normal root removal");
    std::fs::create_dir(&root).unwrap();
}

#[test]
fn private_active_read_blocks_ancestor_reparse_writer_and_keeps_normal_read() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new(); let root = f.0.join("allowed");
    let middle = root.join("middle"); let leaf = middle.join("leaf");
    std::fs::create_dir_all(&leaf).unwrap();
    std::fs::write(leaf.join("known.txt"), b"normal-read").unwrap();
    let scope = f.scope(); let lease = scope.authorize(&leaf).unwrap();
    // Setting a directory reparse point requires a write-capable handle.
    // Exercise that real open boundary; no FSCTL success or link privilege is inferred.
    for path in [&f.0, &root, &middle, &leaf] {
        assert_eq!(std::fs::OpenOptions::new().access_mode(0x40000000).share_mode(7)
            .custom_flags(0x02000000 | 0x00200000).open(path).unwrap_err().raw_os_error(), Some(32));
    }
    assert_eq!(std::fs::rename(&middle, root.join("saved-middle")).unwrap_err().raw_os_error(), Some(32));
    assert_eq!(std::fs::read(leaf.join("known.txt")).unwrap(), b"normal-read");
    assert!(std::fs::read_dir(&leaf).unwrap().any(|entry| entry.unwrap().file_name() == "known.txt"));
    drop(lease);
}

#[test]
fn private_read_lease_retains_root_guard_after_scope_drop() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new(); let root = f.0.join("allowed"); let sub = root.join("sub");
    let scope = f.scope(); let lease = scope.authorize(&sub).unwrap(); drop(scope);
    assert_eq!(std::fs::rename(&root, f.0.join("moved-root")).unwrap_err().raw_os_error(), Some(32));
    assert_eq!(std::fs::rename(&sub, root.join("moved-sub")).unwrap_err().raw_os_error(), Some(32));
    assert_eq!(std::fs::OpenOptions::new().access_mode(0x40000000).share_mode(7)
        .custom_flags(0x02000000 | 0x00200000).open(&root).unwrap_err().raw_os_error(), Some(32));
    assert_eq!(std::fs::read(root.join("positive-private.txt")).unwrap(), b"owned");
    drop(lease);
    std::fs::rename(&root, f.0.join("moved-root")).expect("last lease must release duplicated root guard");
}

#[test]
fn private_same_binding_can_be_admitted_while_first_scope_is_alive() {
    let f = Fixture::new(); let scope = f.scope();
    // This is the real binding reconstruction used by IPC Hello admission,
    // not a claim that a worker process was launched.
    let second = ReadScope::from_binding(scope.binding()).expect("host and worker must share a private root binding");
    assert!(second.authorize(&f.0.join("allowed/sub")).is_ok());
    drop(second);
    assert!(scope.authorize(&f.0.join("allowed/sub")).is_ok());
}

#[test]
fn relative_private_scan_does_not_export_metadata_through_external_hardlink_alias() {
    let f = Fixture::new();
    let outside = f.0.join("allowed-sibling/outside-only.txt");
    std::fs::write(&outside, b"outside-fixture-data-not-authorized").unwrap();
    std::fs::hard_link(&outside, f.0.join("allowed/alias.txt")).unwrap();
    let outside_id = fm_platform_windows::locate(&outside).unwrap().id;
    let scope = f.scope();
    let root = fm_platform_windows::locate(&f.0.join("allowed")).unwrap();
    let store = Store::open_with_scope(&f.0.join("cache"), scope.clone()).unwrap();
    let (tx, rx) = mpsc::sync_channel(64);
    scan(root, 1, None, tx, f.0.join("cache"), Cancel::default(), store.exclusions.clone(), scope);
    let events = rx.into_iter().collect::<Vec<_>>();
    assert!(events.iter().any(|event| matches!(event, Scan::Batch {entries,..}
        if entries.iter().any(|entry| entry.name == "positive-private.txt"))), "positive private read must reach the real scanner");
    assert!(!events.iter().any(|event| matches!(event, Scan::Batch {entries,..}
        if entries.iter().any(|entry| entry.file.id == outside_id))), "private scanner exported metadata of the external alias");
    assert!(events.iter().any(|event| matches!(event, Scan::End {state:LoadState::Partial(_),issues,..} if *issues > 0)),
        "refused alias must be visible as a partial read, never silently complete");
}

#[test]
fn relative_private_memory_restore_rechecks_selected_alias_at_store_consumer() {
    let f = Fixture::new(); let root = fm_platform_windows::locate(&f.0.join("allowed")).unwrap();
    let outside = f.0.join("allowed-sibling/memory-outside.txt");
    std::fs::write(&outside, b"memory-outside").unwrap();
    let alias = f.0.join("allowed/memory-alias.txt"); std::fs::hard_link(&outside, &alias).unwrap();
    let captured_alias = fm_platform_windows::locate(&alias).unwrap();
    let mut store = Store::open_with_scope(&f.0.join("cache"), f.scope()).unwrap();
    let mut panel = release_panel(root, 9081); panel.cancel = Cancel::default(); panel.cancelled = false;
    panel.options.query = Some("positive-private".into());
    let mut memory = store.capture_memory(&panel, 0.0).unwrap();
    // A persisted selection is untrusted even if the root itself still verifies.
    memory.selected.push(captured_alias);
    assert!(store.restore_memory(&mut panel, &memory).is_err(), "real Store restore accepted an external hard-link identity");
    assert_eq!(store.db.query_row("SELECT count(*) FROM selected", [], |row| row.get::<_,u64>(0)).unwrap(), 0);
}

#[test]
fn relative_private_idle_retained_name_replacement_refuses_and_settles_session() {
    let f = Fixture::new(); let middle = f.0.join("allowed/middle"); let path = middle.join("leaf");
    std::fs::create_dir_all(&path).unwrap();
    let store = Store::open_with_scope(&f.0.join("cache"), f.scope()).unwrap();
    let mut roots = HashMap::new(); register(&store, &mut roots, path.clone()).unwrap();
    seed_release_state(roots.get_mut(&path).unwrap()); let epoch = roots[&path].epoch;
    let panel = release_panel(roots[&path].file.clone(), 9082); let ticket = panel.ticket;
    let mut panels = HashMap::from([(ticket.session, panel)]);
    let paths = vec![middle.clone()]; let guard = file_reads().pause(&paths, &Cancel::default()).unwrap();
    std::fs::rename(&middle, f.0.join("allowed/saved-middle")).unwrap();
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("replacement-only.txt"), b"replacement-must-not-be-indexed").unwrap();
    let probe = ReleaseProbe::new(&path, |_| {});
    release_read_pause(&store, &mut roots, &mut panels, guard, paths, vec![(ticket, Cancel::default())]);
    assert_eq!(probe.hits(), 1, "same spelling is authorized but actual held-handle identity verification must reject replacement");
    assert_release_refusal(&store, &roots[&path], epoch);
    assert!(!file_reads().paused(&path, false)); assert!(panels[&ticket.session].cancelled);
}

#[test]
fn relative_private_idle_ancestor_move_refuses_old_spelling_and_recovers_exact_chain() {
    let f = Fixture::new(); let scope = f.scope(); let root = f.0.join("allowed");
    let moved = f.0.with_file_name(format!("{}-moved", f.0.file_name().unwrap().to_str().unwrap()));
    let attempt = std::fs::rename(&f.0, &moved);
    if let Err(error) = attempt {
        // No-delete on a retained descendant can also physically deny ancestor
        // rename. This is a protective control, not an observed stale-name read.
        assert!(matches!(error.raw_os_error(), Some(5 | 32)));
        assert!(scope.authorize(&root).is_ok());
        return;
    }
    let refused = scope.authorize_io(&root).unwrap_err().kind()!=std::io::ErrorKind::NotFound;
    let saved_id = fm_platform_windows::locate(&moved.join("allowed")).unwrap().id;
    std::fs::rename(&moved, &f.0).expect("restore owned ancestor before assertions");
    assert!(refused, "old spelling must not authorize merely because the retained root ID exists");
    let restored = scope.authorize(&root).unwrap();
    assert_eq!(restored.inspect(&root).unwrap().file.id, saved_id);
}

#[test]
fn relative_private_management_root_changes_and_memory_positive_use_independent_binding() {
    let f = Fixture::new(); let host = f.scope();
    let peer = ReadScope::from_binding(host.binding()).unwrap();
    let path = f.0.join("allowed/sub"); let moved = f.0.join("allowed/moved-sub");
    std::fs::write(path.join("kept.txt"), b"private-positive").unwrap();
    let file = peer.locate(&path).unwrap();
    let mut store = Store::open_with_scope(&f.0.join("cache"), peer).unwrap(); let mut roots = HashMap::new();
    management::perform(&mut store, &mut roots, management::Action::Register(file.clone())).unwrap();
    assert!(roots.contains_key(&path));
    std::fs::rename(&path, &moved).unwrap();
    let bound = store.read_scope.locate(&moved).unwrap(); assert_eq!(bound.id, file.id);
    assert!(root_changes::apply(&store, &mut roots, &[(file, Some(bound.clone()))]).unwrap());
    assert!(!roots.contains_key(&path)); assert_eq!(roots[&moved].file, bound);
    management::perform(&mut store, &mut roots, management::Action::Rebuild(bound.clone())).unwrap();
    let mut panel = release_panel(bound, 9083); panel.cancel = Cancel::default(); panel.cancelled = false;
    panel.options.query = Some("kept".into());
    let mut memory = store.capture_memory(&panel, 0.0).unwrap();
    memory.selected.push(store.read_scope.locate(&moved.join("kept.txt")).unwrap());
    assert_eq!(store.restore_memory(&mut panel, &memory).unwrap().wanted_selected, 1);
    assert_eq!(store.read_scope.read_dir(&moved).unwrap().map(|entry|entry.unwrap().path()).collect::<Vec<_>>(), vec![moved.join("kept.txt")]);
}

// R1 actor regression: real private Client, queue and Store; no mocked actor.
fn denial_wait(rx: &Receiver<DirectoryUpdate>, predicate: impl Fn(&DirectoryUpdate)->bool) -> DirectoryUpdate {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let event = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("R1 expected actor reply before deadline");
        if predicate(&event) { return event; }
    }
}
fn denial_panel(f: &Fixture) -> (Client, Ticket, Receiver<DirectoryUpdate>, ViewMemory, u64) {
    let client = Client::start_with_read_scope(f.0.join("cache"), None, f.scope()).unwrap();
    let ticket = Ticket {session: 9256, lane: Lane::Query, generation: 1};
    let (tx, rx) = mpsc::sync_channel(64);
    let mut options = ViewOptions::default(); options.query = Some("positive-private".into());
    client.send(Command::Search {ticket, path: f.0.join("allowed"), expected: None,
        scope: Scope::Subtree, options, query_generation: 1, cancel: Cancel::default(), reply: tx}).unwrap();
    let DirectoryUpdate::View(view) = denial_wait(&rx, |e| matches!(e, DirectoryUpdate::View(v)
        if v.ticket == ticket && matches!(v.state, LoadState::Complete) && v.rows == 1)) else {unreachable!()};
    let memory = denial_capture(&client, ticket, view.revision, 1);
    memory.validate().unwrap();
    (client, ticket, rx, memory, view.revision)
}
fn denial_capture(client: &Client, ticket: Ticket, revision: u64, request: u64) -> ViewMemory {
    let (tx, rx) = mpsc::sync_channel(1);
    client.send(Command::Directory(DirectoryCommand::CaptureMemory {ticket, revision: Some(revision),
        request, fractional_ratio: 0.0, reply: tx})).unwrap();
    match denial_wait(&rx, |e| matches!(e, DirectoryUpdate::MemoryCaptured {request: r,..} if *r == request)) {
        DirectoryUpdate::MemoryCaptured {ticket: t, result,..} => {assert_eq!(t, ticket); result.expect("no pending restore or expired capture")},
        _ => unreachable!(),
    }
}
fn denial_valid_restore(client: &Client, ticket: Ticket, rx: &Receiver<DirectoryUpdate>, memory: &ViewMemory, request: u64) -> u64 {
    client.send(Command::Directory(DirectoryCommand::RestoreMemory {ticket, request, memory: memory.clone()})).unwrap();
    let event = denial_wait(rx, |e| matches!(e, DirectoryUpdate::MemoryRestored {ticket: t, request: r,..} if *t == ticket && *r == request));
    assert!(matches!(event, DirectoryUpdate::MemoryRestored {result: Ok(_),..}), "same actor valid restore failed");
    eprintln!("R1 valid-restore request={request} completed");
    let DirectoryUpdate::View(view) = denial_wait(rx, |e| matches!(e, DirectoryUpdate::View(v) if v.ticket == ticket && matches!(v.state, LoadState::Complete))) else {unreachable!()};
    view.revision
}
#[test]
fn actor_denial_restore_whitebox_queue_returns_correlated_failure_and_recovers() {
    let f = Fixture::new();
    let (client, ticket, rx, memory, _) = denial_panel(&f);
    let revision = denial_valid_restore(&client, ticket, &rx, &memory, 10);
    let outside = f.0.join("allowed-sibling/actor-outside.txt"); std::fs::write(&outside, b"outside").unwrap();
    let alias = f.0.join("allowed/actor-alias.txt"); std::fs::hard_link(outside, &alias).unwrap();
    let mut bad = memory.clone(); bad.selected.push(fm_platform_windows::locate(&alias).unwrap());
    let command = Command::Directory(DirectoryCommand::RestoreMemory {ticket, request: 20, memory: bad});
    assert!(client.read_scope.command(&command).is_err(), "fixture must hit actual second scope refusal");
    // Deliberate white-box consumer seam, not a normal Client::send acceptance claim.
    client.tx.try_send(command).unwrap();
    // FIFO capture proves the preceding command was consumed; a successful capture
    // also proves no restore remains. Do not turn a missing reply into a mere sleep.
    let after = denial_capture(&client, ticket, revision, 21);
    assert_eq!(after.selected, memory.selected, "refusal committed bad selection");
    let replies = rx.try_iter().collect::<Vec<_>>();
    let refused = replies.iter().any(|e| matches!(e, DirectoryUpdate::MemoryRestored {ticket: t, request: 20, result: Err(_)} if *t == ticket));
    eprintln!("R1 whitebox request20 consumed; no pending restore; matching_failure={refused}");
    denial_valid_restore(&client, ticket, &rx, &memory, 30);
    assert!(refused, "actor consumed RestoreMemory but omitted exact ticket/request MemoryRestored Err");
}

#[test]
fn actor_denial_open_returns_incoming_ticket_on_owned_reply_without_replacing_panel() {
    let f = Fixture::new();
    let (client, ticket, rx, memory, revision) = denial_panel(&f);
    let incoming = Ticket {session: ticket.session + 1, lane: Lane::Directory, generation: 7};
    let (reply, events) = mpsc::sync_channel(8);
    let command = Command::Directory(DirectoryCommand::Open {ticket: incoming,
        path: f.0.join("allowed/missing-open"), expected: None, cancel: Cancel::default(), reply});
    assert!(client.read_scope.command(&command).is_err());
    client.tx.try_send(command).unwrap();
    let after = denial_capture(&client, ticket, revision, 41);
    assert_eq!(after.selected, memory.selected);
    let refused = events.try_iter().any(|e| matches!(e, DirectoryUpdate::Error {ticket: t,..} if t == incoming));
    denial_valid_restore(&client, ticket, &rx, &memory, 42);
    eprintln!("R1 Open consumed; matching_owned_error={refused}; old panel recovered");
    assert!(refused, "actor omitted Open Error on its own reply channel/incoming ticket");
}

#[test]
fn actor_denial_rebind_returns_incoming_ticket_and_preserves_normal_rebind() {
    let f = Fixture::new();
    let (client, ticket, rx, memory, revision) = denial_panel(&f);
    let incoming = Ticket {generation: ticket.generation + 1, ..ticket};
    let mut missing = memory.root.clone(); missing.path = f.0.join("allowed/missing-rebind");
    let command = Command::Directory(DirectoryCommand::Rebind {ticket: incoming,
        previous: memory.root.clone(), bound: missing, cancel: Cancel::default()});
    assert!(client.read_scope.command(&command).is_err());
    client.tx.try_send(command).unwrap();
    let after = denial_capture(&client, ticket, revision, 51);
    assert_eq!(after.root, memory.root);
    let refused = rx.try_iter().any(|e| matches!(e, DirectoryUpdate::Error {ticket: t,..} if t == incoming));
    denial_valid_restore(&client, ticket, &rx, &memory, 52);
    client.send(Command::Directory(DirectoryCommand::Rebind {ticket: incoming,
        previous: memory.root.clone(), bound: memory.root.clone(), cancel: Cancel::default()})).unwrap();
    let DirectoryUpdate::View(view) = denial_wait(&rx, |e| matches!(e, DirectoryUpdate::View(v)
        if v.ticket == incoming && matches!(v.state, LoadState::Complete))) else {unreachable!()};
    let rebound = denial_capture(&client, incoming, view.revision, 53);
    assert_eq!(rebound.root, memory.root);
    denial_valid_restore(&client, incoming, &rx, &rebound, 54);
    eprintln!("R1 Rebind consumed; matching_incoming_error={refused}; normal rebind recovered");
    assert!(refused, "actor omitted Rebind Error with incoming ticket on panel reply");
}

fn denial_pending(client: &Client, ticket: Ticket, revision: u64, request: u64) {
    let (reply, events) = mpsc::sync_channel(1);
    client.send(Command::Directory(DirectoryCommand::CaptureMemory {ticket, revision: Some(revision),
        request, fractional_ratio: 0.0, reply})).unwrap();
    let event = denial_wait(&events, |e| matches!(e, DirectoryUpdate::MemoryCaptured {request: r,..} if *r == request));
    assert!(matches!(event, DirectoryUpdate::MemoryCaptured {ticket: t, revision: r, result: Err(_),..}
        if t == ticket && r == revision), "same-version capture must observe a pending restore");
}

#[test]
fn actor_denial_restore_keeps_other_pending_request_and_ignores_stale_ticket() {
    let f = Fixture::new();
    let (client, ticket, rx, mut memory, revision) = denial_panel(&f);
    memory.selected.push(client.read_scope.locate(&f.0.join("allowed/positive-private.txt")).unwrap());
    // The real read interlock holds resync queued, so restore100 stays pending.
    // This changes scheduling explicitly; no native IO or actor is mocked.
    let pause = file_reads().pause(&[memory.root.path.clone()], &Cancel::default()).unwrap();
    client.send(Command::Invalidate).unwrap();
    client.send(Command::Directory(DirectoryCommand::RestoreMemory {ticket, request: 100, memory: memory.clone()})).unwrap();
    denial_pending(&client, ticket, revision, 101);
    let mut bad = memory.clone();
    bad.selected[0].path = f.0.join("allowed/missing-selection");
    for (incoming, request) in [(ticket, 102), (Ticket {generation: ticket.generation - 1, ..ticket}, 103)] {
        let command = Command::Directory(DirectoryCommand::RestoreMemory {ticket: incoming, request, memory: bad.clone()});
        assert!(client.read_scope.command(&command).is_err());
        client.tx.try_send(command).unwrap();
    }
    denial_pending(&client, ticket, revision, 104);
    let before = rx.try_iter().collect::<Vec<_>>();
    assert_eq!(before.iter().filter(|e| matches!(e, DirectoryUpdate::MemoryRestored {ticket: t, request: 102, result: Err(_)} if *t == ticket)).count(), 1);
    assert!(!before.iter().any(|e| matches!(e, DirectoryUpdate::MemoryRestored {request: 100 | 103,..})),
        "refusal settled another request or emitted a stale-ticket restore");
    drop(pause);
    let completed = denial_wait(&rx, |e| matches!(e, DirectoryUpdate::MemoryRestored {request: 100,..}));
    assert!(matches!(completed, DirectoryUpdate::MemoryRestored {ticket: t, result: Ok(_),..} if t == ticket));
    let DirectoryUpdate::View(view) = denial_wait(&rx, |e| matches!(e, DirectoryUpdate::View(v)
        if v.ticket == ticket && matches!(v.state, LoadState::Complete))) else {unreachable!()};
    let after = denial_capture(&client, ticket, view.revision, 105);
    assert_eq!(after.selected, memory.selected, "other request selection was cleared");
    denial_valid_restore(&client, ticket, &rx, &memory, 106);
    eprintln!("R1 pending100 retained across current102 denial and stale103; valid selection recovered");
}

#[test]
fn denial_terminal_emit_retains_distinct_requests_under_full_channel_control() {
    // Existing real emit, not an actor-queue or OS transport proof.
    let ticket = Ticket {session: 9257, lane: Lane::Query, generation: 1};
    let (reply, events) = mpsc::sync_channel(1);
    reply.try_send(DirectoryUpdate::Error {ticket, message: "owned full-channel control".into()}).unwrap();
    let mut pending = VecDeque::new();
    for request in [201, 202] {
        emit(&reply, DirectoryUpdate::MemoryRestored {ticket, request, result: Err("owned refusal".into())}, &mut pending);
    }
    assert_eq!(pending.len(), 2, "terminal events must not be dropped or coalesced");
    assert!(matches!(events.try_recv().unwrap(), DirectoryUpdate::Error {..}));
    for expected in [201, 202] {
        let (sender, event) = pending.pop_front().unwrap(); sender.try_send(event).unwrap();
        assert!(matches!(events.try_recv().unwrap(), DirectoryUpdate::MemoryRestored {ticket: t, request, result: Err(_)} if t == ticket && request == expected));
    }
    assert!(pending.is_empty());
}


#[test]
fn typed_admission_preserves_missing_descendant_without_hiding_refusal() {
    use std::os::windows::fs::OpenOptionsExt;
    let f=Fixture::new();let scope=f.scope();let root=f.0.join("allowed");
    assert_eq!(scope.authorize_io(&root.join("removed.txt")).unwrap_err().kind(),std::io::ErrorKind::NotFound);
    assert_ne!(scope.authorize_io(&f.0.join("allowed-sibling/missing.txt")).unwrap_err().kind(),std::io::ErrorKind::NotFound);
    let held=root.join("held.txt");std::fs::write(&held,b"owned").unwrap();
    let guard=std::fs::OpenOptions::new().read(true).share_mode(0).open(&held).unwrap();
    let denied=scope.authorize_io(&held).unwrap_err();assert_ne!(denied.kind(),std::io::ErrorKind::NotFound);
    assert_eq!(denied.raw_os_error(),Some(32));drop(guard);
    assert!(scope.authorize_io(&held).is_ok());
    // Windows access-denied classification is distinct too; no ACL is modified.
    assert_eq!(std::io::Error::from_raw_os_error(5).kind(),std::io::ErrorKind::PermissionDenied);
}

#[test]
fn owned_junction_is_rejected_by_private_no_follow_without_symlink_privilege() {
    use std::os::windows::{ffi::OsStrExt,fs::{OpenOptionsExt,MetadataExt},io::AsRawHandle};
    #[link(name="kernel32")]
    unsafe extern "system" {
        fn DeviceIoControl(handle:*mut std::ffi::c_void,code:u32,input:*const u8,input_len:u32,
            output:*mut u8,output_len:u32,returned:*mut u32,overlapped:*mut std::ffi::c_void)->i32;
    }
    let f=Fixture::new();let scope=f.scope();let link=f.0.join("allowed").join("owned-junction");let target=f.0.join("allowed-sibling");
    assert!(link.starts_with(&f.0)&&target.starts_with(&f.0));
    // Same native owned-fixture protocol as compact_usn_publisher_tests.
    // Never open a volume or modify an existing user directory.
    assert!(!link.exists());std::fs::create_dir(&link).unwrap();
    let canonical=std::fs::canonicalize(&target).unwrap();
    assert!(canonical.starts_with(std::fs::canonicalize(&f.0).unwrap()));
    let mut substitute:Vec<u16>=canonical.as_os_str().encode_wide().collect();
    assert!(substitute.starts_with(&[92,92,63,92]));substitute[1]=63;
    let mut names=substitute.clone();names.push(0);let print_offset=names.len()*2;
    names.extend(&substitute);names.push(0);
    let mut buffer=Vec::new();buffer.extend(0xA0000003u32.to_le_bytes());
    buffer.extend(u16::try_from(8+names.len()*2).unwrap().to_le_bytes());buffer.extend(0u16.to_le_bytes());
    for n in [0,substitute.len()*2,print_offset,substitute.len()*2]{buffer.extend(u16::try_from(n).unwrap().to_le_bytes());}
    for unit in names{buffer.extend(unit.to_le_bytes());}
    let handle=std::fs::OpenOptions::new().access_mode(0x40000000).share_mode(7)
        .custom_flags(0x02000000|0x00200000).open(&link).expect("fresh owned junction setup writer");
    let mut returned=0;
    let ok=unsafe{DeviceIoControl(handle.as_raw_handle(),0x000900A4,buffer.as_ptr(),u32::try_from(buffer.len()).unwrap(),
        std::ptr::null_mut(),0,&mut returned,std::ptr::null_mut())};
    assert_ne!(ok,0,"owned junction setup failed: {:?}",std::io::Error::last_os_error());
    let mut actual=[0u8;16*1024];let mut actual_len=0;
    let readback=unsafe{DeviceIoControl(handle.as_raw_handle(),0x000900A8,std::ptr::null(),0,
        actual.as_mut_ptr(),actual.len()as u32,&mut actual_len,std::ptr::null_mut())};
    assert_ne!(readback,0,"owned junction tag readback failed: {:?}",std::io::Error::last_os_error());
    assert!(actual_len>=8);assert_eq!(u32::from_le_bytes(actual[..4].try_into().unwrap()),0xA0000003);
    drop(handle);
    assert_ne!(std::fs::symlink_metadata(&link).unwrap().file_attributes()&0x400,0);
    let denied=scope.authorize_io(&link).unwrap_err();assert_ne!(denied.kind(),std::io::ErrorKind::NotFound);
    let direct_parent=scope.authorize(&f.0.join("allowed")).unwrap();
    assert!(scope.authorize_direct_child(&direct_parent,&link).is_err());
    drop(direct_parent);
    assert!(scope.authorize_io(&link.join("missing.txt")).is_err());
    std::fs::remove_dir(&link).unwrap(); // Remove only the junction, never its owned target.
    assert!(target.is_dir());assert!(scope.authorize(&f.0.join("allowed/positive-private.txt")).is_ok());
}
