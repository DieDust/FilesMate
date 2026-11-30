//! Native regressions over private source files and a private SQLite index only.
use super::*;
use management::{Action, perform};
struct Fixture { root: PathBuf, store: Store, roots: HashMap<PathBuf,Root> }
impl Fixture {
    fn new() -> Self {
        let root=std::env::temp_dir().join(format!("fm-index-management-ui-{}-{}",std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        for name in ["a","b","c"] {std::fs::create_dir_all(root.join(name)).unwrap();std::fs::write(root.join(name).join("keep.txt"),name.as_bytes()).unwrap();}
        Self {store:Store::open(&root.join("cache")).unwrap(),root,roots:HashMap::new()}
    }
    fn locate(&self,name:&str)->LocatedFile {fm_platform_windows::locate(&self.root.join(name)).unwrap()}
    fn add(&mut self,name:&str)->LocatedFile {
        let file=self.locate(name);
        perform(&mut self.store,&mut self.roots,Action::Register(file.clone())).unwrap();file
    }
    fn seed(&mut self,root:&LocatedFile)->i64 {
        let entry=fm_platform_windows::inspect(&root.path.join("keep.txt")).unwrap();
        let tx=self.store.db.transaction().unwrap();
        entry_ingest::entry(&tx,&entry,&root.path,self.roots[&root.path].epoch).unwrap();
        tx.commit().unwrap();
        let id:i64=self.store.db.query_row("SELECT id FROM entry WHERE path=?",[raw(&entry.file.path)],|r|r.get(0)).unwrap();
        let n:i64=self.store.db.query_row("SELECT count(*) FROM results WHERE session=91",[],|r|r.get(0)).unwrap();
        self.store.db.execute("INSERT INTO results VALUES(91,?,?)",params![n,id]).unwrap();
        self.store.db.execute("INSERT INTO selected VALUES(91,?)",[id]).unwrap();id
    }
}
#[test]
fn empty_inspection_is_stable_and_read_only_for_repeated_idle_samples() {
    let mut f=Fixture::new();
    let before=f.store.db.total_changes();
    let first=perform(&mut f.store,&mut f.roots,Action::Inspect).unwrap();
    for _ in 0..120 {assert_eq!(perform(&mut f.store,&mut f.roots,Action::Inspect).unwrap(),first);}
    assert!(first.roots.is_empty()); assert_eq!(before,f.store.db.total_changes());
}
#[test]
fn replace_and_remove_invalidate_affected_results_and_selection_without_source_writes() {
    let mut f=Fixture::new();let a=f.add("a");let b=f.add("b");
    let aid=f.seed(&a);let bid=f.seed(&b);let c=f.locate("c");
    let token=f.roots[&a.path].scan_cancel.clone();let epoch=f.roots[&a.path].epoch;
    let status=perform(&mut f.store,&mut f.roots,Action::Replace{old:a.clone(),new:c.clone()}).unwrap();
    assert!(token.is_cancelled());assert_eq!(status.roots.len(),2);
    assert!(!f.roots.contains_key(&a.path));assert!(f.roots[&c.path].epoch>epoch);
    assert!(f.roots.contains_key(&b.path));
    for table in ["results","selected"] {
        assert_eq!(f.store.db.query_row(&format!("SELECT count(*) FROM {table} WHERE id=?"),[aid],|r|r.get::<_,i64>(0)).unwrap(),0);
        assert_eq!(f.store.db.query_row(&format!("SELECT count(*) FROM {table} WHERE id=?"),[bid],|r|r.get::<_,i64>(0)).unwrap(),1);
    }
    perform(&mut f.store,&mut f.roots,Action::Remove(c.clone())).unwrap();
    perform(&mut f.store,&mut f.roots,Action::Remove(b.clone())).unwrap();
    assert!(f.roots.is_empty());
    for name in ["a","b","c"] {assert_eq!(std::fs::read(f.root.join(name).join("keep.txt")).unwrap(),name.as_bytes());}
}
#[test]
fn rejected_replace_keeps_live_scan_metadata_and_saved_stop_intent() {
    let mut f=Fixture::new();let a=f.add("a");let c=f.locate("c");
    let epoch=f.roots[&a.path].epoch;let token=f.roots[&a.path].scan_cancel.clone();
    let mut stale=a.clone();stale.id.object=stale.id.object.wrapping_add(1);
    assert!(perform(&mut f.store,&mut f.roots,Action::Replace{old:stale,new:c.clone()}).is_err());
    assert!(!token.is_cancelled());assert_eq!(f.roots[&a.path].epoch,epoch);
    f.store.db.execute_batch("CREATE TEMP TRIGGER fail_replacement BEFORE INSERT ON roots BEGIN SELECT RAISE(ABORT,'injected replacement failure'); END;").unwrap();
    assert!(perform(&mut f.store,&mut f.roots,Action::Replace{old:a.clone(),new:c}).is_err());
    assert!(!token.is_cancelled());assert_eq!(f.roots.len(),1);assert_eq!(f.roots[&a.path].epoch,epoch);
    assert_eq!(f.store.db.query_row("SELECT count(*) FROM roots WHERE path=?",[raw(&a.path)],|r|r.get::<_,i64>(0)).unwrap(),1);
}
#[test]
fn cancel_resume_and_rapid_remove_readd_revoke_every_previous_scan_generation() {
    let mut f=Fixture::new();let a=f.add("a");let old=f.roots[&a.path].scan_cancel.clone();let e1=f.roots[&a.path].epoch;
    perform(&mut f.store,&mut f.roots,Action::CancelBuild(a.clone())).unwrap();
    let paused=&f.roots[&a.path];assert!(old.is_cancelled());assert!(paused.build_paused);assert!(!paused.queued);assert!(paused.epoch>e1);
    assert!(build_intent::paused(&f.store.db,&a.path).unwrap());
    let old=paused.scan_cancel.clone();let e2=paused.epoch;
    perform(&mut f.store,&mut f.roots,Action::Rebuild(a.clone())).unwrap();
    assert!(old.is_cancelled());assert!(!f.roots[&a.path].build_paused);assert!(f.roots[&a.path].queued);assert!(f.roots[&a.path].epoch>e2);
    let mut epochs=std::collections::HashSet::new();epochs.insert(e1);epochs.insert(e2);
    for _ in 0..24 {
        let previous=f.roots[&a.path].epoch;let token=f.roots[&a.path].scan_cancel.clone();
        perform(&mut f.store,&mut f.roots,Action::Remove(a.clone())).unwrap();
        assert!(token.is_cancelled());
        perform(&mut f.store,&mut f.roots,Action::Register(a.clone())).unwrap();
        let current=f.roots[&a.path].epoch;assert!(current>previous);assert!(epochs.insert(current));
        // Worker Scan::Batch/End admission compares the retained root epoch. No old epoch can match.
        assert!(!epochs.iter().any(|old|*old!=current&&f.roots.get(&a.path).is_some_and(|r|r.epoch==*old)));
    }
}
#[test]
fn replacement_into_an_existing_parent_is_rejected_without_losing_original_range() {
    let mut f=Fixture::new();let a=f.add("a");let b=f.add("b");
    let nested=f.root.join("b/nested");std::fs::create_dir(&nested).unwrap();let nested=fm_platform_windows::locate(&nested).unwrap();
    let token=f.roots[&a.path].scan_cancel.clone();
    assert!(perform(&mut f.store,&mut f.roots,Action::Replace{old:a.clone(),new:nested}).is_err());
    assert!(!token.is_cancelled());assert!(f.roots.contains_key(&a.path)&&f.roots.contains_key(&b.path));
}
#[test]
fn removed_rehydrated_root_cannot_reuse_its_unseen_epoch_on_reregistration() {
    let mut f=Fixture::new();let a=f.add("a");
    // Simulate startup rehydration carrying an epoch beyond this allocator's last value.
    let restored=f.roots[&a.path].epoch+10_000;
    f.roots.get_mut(&a.path).unwrap().epoch=restored;
    f.store.db.execute("UPDATE roots SET epoch=? WHERE path=?",params![restored,raw(&a.path)]).unwrap();
    perform(&mut f.store,&mut f.roots,Action::Remove(a.clone())).unwrap();
    perform(&mut f.store,&mut f.roots,Action::Register(a.clone())).unwrap();
    assert!(f.roots[&a.path].epoch>restored);
}

#[test]
fn replacement_rejects_both_overlap_directions_without_touching_other_root_state() {
    for outer in [true,false] {
        let mut f=Fixture::new();let a=f.add("a");
        let child=f.root.join("b/child");std::fs::create_dir_all(&child).unwrap();std::fs::write(child.join("keep.txt"),b"child").unwrap();
        let other=f.add(if outer{"b/child"}else{"b"});
        perform(&mut f.store,&mut f.roots,Action::CancelBuild(other.clone())).unwrap();
        let id=f.seed(&other);let token=f.roots[&other.path].scan_cancel.clone();let a_token=f.roots[&a.path].scan_cancel.clone();
        let before=management::inspect(&f.store,&f.roots).unwrap();let changes=f.store.db.total_changes();
        let target=f.locate(if outer{"b"}else{"b/child"});
        assert!(perform(&mut f.store,&mut f.roots,Action::Replace{old:a.clone(),new:target}).is_err());
        assert_eq!(management::inspect(&f.store,&f.roots).unwrap(),before);assert_eq!(f.store.db.total_changes(),changes);
        assert!(!token.is_cancelled()&&!a_token.is_cancelled());assert!(build_intent::paused(&f.store.db,&other.path).unwrap());
        for table in ["results","selected"] {assert_eq!(f.store.db.query_row(&format!("SELECT count(*) FROM {table} WHERE id=?"),[id],|r|r.get::<_,i64>(0)).unwrap(),1);}
        assert_eq!(std::fs::read(child.join("keep.txt")).unwrap(),b"child");assert_eq!(std::fs::read(a.path.join("keep.txt")).unwrap(),b"a");
    }
}

#[test]
fn replacement_same_path_case_alias_and_captured_identity_rename_have_explicit_semantics() {
    let mut f=Fixture::new();let a=f.add("a");let epoch=f.roots[&a.path].epoch;let token=f.roots[&a.path].scan_cancel.clone();
    for path in [a.path.clone(),PathBuf::from(a.path.to_string_lossy().to_uppercase())] {
        let alias=fm_platform_windows::locate(&path).unwrap();
        perform(&mut f.store,&mut f.roots,Action::Replace{old:a.clone(),new:alias}).unwrap();
        assert_eq!(f.roots[&a.path].epoch,epoch);assert!(!token.is_cancelled());
    }
    let moved=f.root.join("renamed-owned-a");std::fs::rename(&a.path,&moved).unwrap();let new=fm_platform_windows::locate(&moved).unwrap();assert_eq!(new.id,a.id);
    perform(&mut f.store,&mut f.roots,Action::Replace{old:a.clone(),new:new.clone()}).unwrap();
    assert!(token.is_cancelled());assert!(!f.roots.contains_key(&a.path));assert!(f.roots[&new.path].epoch>epoch);
    assert_eq!(std::fs::read(moved.join("keep.txt")).unwrap(),b"a");
    let retained=f.root.join("retired-owned-a");std::fs::rename(&moved,&retained).unwrap();std::fs::create_dir(&moved).unwrap();
    let changed=fm_platform_windows::locate(&moved).unwrap();assert_ne!(changed.id,new.id);
    let token=f.roots[&new.path].scan_cancel.clone();let before=management::inspect(&f.store,&f.roots).unwrap();
    assert!(perform(&mut f.store,&mut f.roots,Action::Replace{old:new,new:changed}).is_err());
    assert!(!token.is_cancelled());assert_eq!(management::inspect(&f.store,&f.roots).unwrap(),before);
    assert_eq!(std::fs::read(retained.join("keep.txt")).unwrap(),b"a");
}

static PAUSE_HOOK:std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf,mpsc::SyncSender<()>>>>=std::sync::OnceLock::new();
pub(super) fn wait_for_test_pause(path:&Path,cancel:&Cancel) {
    let hook=PAUSE_HOOK.get_or_init(Default::default).lock().unwrap().remove(path);
    if let Some(hook)=hook {
        let _=hook.send(());let until=Instant::now()+Duration::from_secs(5);
        while !cancel.is_cancelled()&&Instant::now()<until {thread::sleep(Duration::from_millis(2));}
    }
}
#[test]
fn queued_interrupted_scan_is_followed_until_terminal_then_polling_stops() {
    let f=Fixture::new();let a=f.locate("a");let(start,started)=mpsc::sync_channel(1);
    PAUSE_HOOK.get_or_init(Default::default).lock().unwrap().insert(a.path.clone(),start);
    let client=Client::start(f.root.join("actor-cache")).unwrap();let mut request=0;
    let mut manage=|action| {request+=1;let(tx,rx)=mpsc::sync_channel(1);client.send(Command::Manage{request,action,reply:tx}).unwrap();rx.recv_timeout(Duration::from_secs(5)).unwrap().result.unwrap()};
    manage(Action::Register(a.clone()));started.recv_timeout(Duration::from_secs(5)).unwrap();
    let pause=file_reads().pause(&[a.path.clone()],&Cancel::default()).unwrap();
    let end=Instant::now()+Duration::from_secs(5);
    loop {
        let status=manage(Action::Inspect);
        if matches!(status.roots[0].state,LoadState::Partial(_)) {assert!(status.work_pending());break;}
        assert!(Instant::now()<end,"scan did not publish interruption");thread::sleep(Duration::from_millis(10));
    }
    // The same management predicate used by the UI follows the waiting job.
    drop(pause);let end=Instant::now()+Duration::from_secs(10);let mut reads=0;
    let final_status=loop {
        let status=manage(Action::Inspect);reads+=1;
        if !status.work_pending(){break status;}
        assert!(Instant::now()<end,"queued scan never reached terminal: {status:?}");thread::sleep(Duration::from_millis(10));
    };
    assert!(matches!(final_status.roots[0].state,LoadState::Complete|LoadState::Empty));
    for _ in 0..120 {if final_status.work_pending(){reads+=1;}}
    assert!(reads>0&&reads<1000);assert_eq!(std::fs::read(a.path.join("keep.txt")).unwrap(),b"a");
}

// Per-private-path hooks: production still owns the actual scan and overflow
// atomic. No alternate status implementation or protocol command is introduced.
struct ScanHold { entered: mpsc::SyncSender<i64>, release: mpsc::Receiver<()> }
static OVERFLOW_SCANS: std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf,VecDeque<ScanHold>>>>=std::sync::OnceLock::new();
static OVERFLOW_ACTORS: std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf,mpsc::SyncSender<Arc<AtomicBool>>>>>=std::sync::OnceLock::new();
pub(super) fn capture_actor_overflow(cache:&Path,overflow:Arc<AtomicBool>) {
    if let Some(reply)=OVERFLOW_ACTORS.get_or_init(Default::default).lock().unwrap().remove(cache) {
        let _=reply.try_send(overflow);
    }
}
pub(super) fn wait_for_overflow_scan(path:&Path,epoch:i64,cancel:&Cancel) {
    let hold=OVERFLOW_SCANS.get_or_init(Default::default).lock().unwrap()
        .get_mut(path).and_then(VecDeque::pop_front);
    if let Some(hold)=hold {
        let _=hold.entered.try_send(epoch);
        let deadline=Instant::now()+Duration::from_secs(10);
        while !cancel.is_cancelled() {
            match hold.release.recv_timeout(Duration::from_millis(10)) {
                Ok(())|Err(mpsc::RecvTimeoutError::Disconnected)=>return,
                Err(mpsc::RecvTimeoutError::Timeout)=>assert!(Instant::now()<deadline,"private overflow scan hold timed out"),
            }
        }
    }
}

#[test]
fn r3_active_overflow_is_followed_through_resync_then_stops() {
    let f=Fixture::new();let a=f.locate("a");
    let cache=f.root.join("overflow-actor-cache");
    let (actor_tx,actor_rx)=mpsc::sync_channel(1);
    OVERFLOW_ACTORS.get_or_init(Default::default).lock().unwrap().insert(cache.clone(),actor_tx);
    let (entered_tx,entered_rx)=mpsc::sync_channel(2);
    let mut holds=VecDeque::new();let mut release=Vec::new();
    for _ in 0..2 {
        let (tx,rx)=mpsc::sync_channel(1);release.push(tx);
        holds.push_back(ScanHold{entered:entered_tx.clone(),release:rx});
    }
    OVERFLOW_SCANS.get_or_init(Default::default).lock().unwrap().insert(a.path.clone(),holds);
    let client=Client::start(cache).unwrap();
    let overflow=actor_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut request=0u64;
    let mut manage=|action| {
        request+=1;let(tx,rx)=mpsc::sync_channel(1);
        client.send(Command::Manage{request,action,reply:tx}).unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap().result.unwrap()
    };
    manage(Action::Register(a.clone()));
    let first_epoch=entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let initial=manage(Action::Inspect);assert!(initial.work_pending());
    // This is the exact atomic consumed by run's production overflow branch.
    overflow.store(true,Ordering::Release);
    let deadline=Instant::now()+Duration::from_secs(5);
    let partial=loop {
        let status=manage(Action::Inspect);
        if matches!(&status.roots[0].state,LoadState::Partial(reason) if reason.contains("通知队列溢出")) {break status;}
        assert!(Instant::now()<deadline,"actor did not consume injected overflow: {status:?}");
    };
    println!("r3 active epoch={first_epoch} overflow={partial:?}");
    assert!(partial.work_pending(),"active scan was hidden by Partial status");
    assert!(!partial.roots[0].paused && partial.roots[0].work_pending,"pause admission disappeared while scan was held");
    for _ in 0..4 {
        let status=manage(Action::Inspect);
        assert!(status.work_pending());assert!(matches!(status.roots[0].state,LoadState::Partial(_)));
    }
    release[0].send(()).unwrap();
    let deadline=Instant::now()+Duration::from_secs(5);let mut follow_reads=0;
    let second_epoch=loop {
        let status=manage(Action::Inspect);follow_reads+=1;
        // Pending resync must keep the UI following even in the interval
        // between the first End and the second scan being scheduled.
        assert!(status.work_pending(),"settled before scheduled resync began: {status:?}");
        if let Ok(epoch)=entered_rx.try_recv(){break epoch;}
        assert!(Instant::now()<deadline,"resync scan never started");
    };
    assert!(second_epoch>first_epoch);
    let resync=manage(Action::Inspect);assert!(resync.work_pending());
    println!("r3 resync epoch={second_epoch} follow_reads={follow_reads} status={resync:?}");
    release[1].send(()).unwrap();
    let deadline=Instant::now()+Duration::from_secs(5);
    let terminal=loop {
        let status=manage(Action::Inspect);follow_reads+=1;
        if !status.work_pending(){break status;}
        assert!(Instant::now()<deadline,"resync never settled: {status:?}");
    };
    assert!(matches!(terminal.roots[0].state,LoadState::Complete|LoadState::Empty));
    assert_eq!(terminal.roots[0].entries,1);assert!(!terminal.roots[0].paused);
    for _ in 0..8 {assert!(!manage(Action::Inspect).work_pending());}
    let before=follow_reads;
    for _ in 0..120 {if terminal.work_pending(){follow_reads+=1;}}
    assert_eq!(follow_reads,before,"terminal management predicate continued idle polling");
    assert_eq!(std::fs::read(a.path.join("keep.txt")).unwrap(),b"a");
    println!("r3 terminal status={terminal:?} total_follow_reads={follow_reads}; source unchanged");
    // Negative boundaries use the same production inspector. These supplement
    // the actor sequence above; they are not a substitute for it.
    let mut idle=Fixture::new();let file=idle.add("b");
    let root=idle.roots.get_mut(&file.path).unwrap();
    root.queued=false;root.state=LoadState::Partial("permission-limited fixture with no pending job".into());
    let epoch=root.epoch;
    let actual=(file.path.clone(),epoch);
    let wrong_epoch=(file.path.clone(),epoch-1);
    let other_root=(idle.root.join("c"),epoch);
    for active in [None,Some(&wrong_epoch),Some(&other_root)] {
        assert!(!management::inspect_with_work(&idle.store,&idle.roots,active,false).unwrap().work_pending());
    }
    assert!(management::inspect_with_work(&idle.store,&idle.roots,Some(&actual),false).unwrap().work_pending());
    assert!(management::inspect_with_work(&idle.store,&idle.roots,None,true).unwrap().work_pending());
    idle.roots.get_mut(&file.path).unwrap().build_paused=true;
    assert!(!management::inspect_with_work(&idle.store,&idle.roots,Some(&actual),true).unwrap().work_pending());
    println!("r3 idle Partial=false; other root/old epoch=false; matching owner=true; queued resync=true; paused=false");
}
