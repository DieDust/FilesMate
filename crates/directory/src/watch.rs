//! Bounded native monitor owner, shared by directory and search actors.
//! Unwatch + ordered Configure acknowledgement confirms the Windows server closed its handle.
use fm_contracts::*;
use notify::{RecursiveMode, Watcher};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::Duration,
};
#[path = "watch_scope.rs"]
pub(crate) mod scope;
#[path="watch_interest205.rs"]pub(crate) mod interest;
#[path="watch_outputs.rs"] mod outputs;
static DIAGNOSTIC_FILE:std::sync::OnceLock<PathBuf>=std::sync::OnceLock::new();
static OWNED_OUTPUT_DIRECTORIES:std::sync::OnceLock<Vec<PathBuf>>=std::sync::OnceLock::new();
/// Register a bounded, immutable set of software-owned output directories
/// before any actor starts. Never register the profile parent, a volume root,
/// user files, or a shared OS temporary directory. Listings/explicit reads and
/// native gap/mixed-rename handling remain unchanged.
pub fn register_owned_output_directories(paths:Vec<PathBuf>)->Result<(),&'static str> {
    if paths.len()>16 || paths.iter().any(|p|!p.is_absolute()||p.parent().is_none()
        ||p.components().any(|c|matches!(c,std::path::Component::ParentDir))) {
        return Err("invalid owned output directory registration");
    }
    OWNED_OUTPUT_DIRECTORIES.set(paths).map_err(|_|"owned output directories already registered")
}
/// Register only the actual application trace sink, before actors are started.
/// It remains browseable/readable; only self-generated monitor notifications
/// are suppressed to avoid a diagnostic -> refresh -> diagnostic feedback loop.
pub fn register_diagnostic_file(path:PathBuf)->bool {DIAGNOSTIC_FILE.set(path).is_ok()}

#[derive(Clone,Copy,PartialEq,Eq)]
struct Request {recursive:bool,generation:u64}
struct NativeLease {read:ReadGuard,recursive:bool,acknowledged:u64}
type Registration=(PathBuf,bool,u64);
fn acknowledge(status:&SyncSender<Registration>,path:&Path,request:Request,acknowledged:&mut u64)->bool {
    if *acknowledged==request.generation {return false;}
    // Full is retried by the next bounded worker iteration, never recorded as
    // delivered. An already registered native mode still owes a new ABA request.
    if status.try_send((path.to_path_buf(),true,request.generation)).is_err() {return false;}
    *acknowledged=request.generation;true
}
#[path="watch_lease_gap.rs"]pub(crate) mod lease_gap;
pub struct WatchManager {
    desired: Arc<Mutex<HashMap<PathBuf, Request>>>,
    wake: Arc<Condvar>,
    next_request:u64,
    stop: Arc<AtomicBool>,
    status: Receiver<Registration>,
    health: HashMap<PathBuf, bool>,
    pending: HashMap<PathBuf, std::time::Instant>,
    overflow_roots: Arc<Mutex<HashSet<PathBuf>>>,
    mode_gaps: Arc<Mutex<HashMap<PathBuf,u64>>>,
    lease_gaps: Arc<Mutex<HashMap<PathBuf,lease_gap::Gap>>>,
    unscoped_overflow: Arc<AtomicBool>,
    ingress:Arc<Mutex<interest::State>>,
}
impl WatchManager {
    pub fn start(
        events: SyncSender<notify::Result<notify::Event>>,
        overflow: Arc<AtomicBool>,
    ) -> Option<Self> {
        Self::start_with_cache(events,overflow,None)
    }
    pub fn start_with_cache(events:SyncSender<notify::Result<notify::Event>>,overflow:Arc<AtomicBool>,cache:Option<PathBuf>)->Option<Self> {
        Self::start_with_cache_observer(events,overflow,cache,None)
    }
    /// Optional ingress observation only. No paths are retained by this hook and
    /// the default directory route installs none. `loss` is a transport failure.
    pub fn start_with_cache_observer(events:SyncSender<notify::Result<notify::Event>>,overflow:Arc<AtomicBool>,cache:Option<PathBuf>,observer:Option<Arc<dyn Fn(&notify::Result<notify::Event>,bool)+Send+Sync>>)->Option<Self> {
        Self::start_delivery(events,overflow,cache,observer,false)
    }
    /// Only for consumers whose synchronous observer retains every required
    /// fact in bounded state. Directory payload consumers MUST use the old API.
    /// Native gaps, lease/registration loss and filtering retain their semantics.
    pub fn start_with_coalesced_cache_observer(events:SyncSender<notify::Result<notify::Event>>,overflow:Arc<AtomicBool>,cache:Option<PathBuf>,observer:Arc<dyn Fn(&notify::Result<notify::Event>,bool)+Send+Sync>)->Option<Self> {
        Self::start_delivery(events,overflow,cache,Some(observer),true)
    }
    fn start_delivery(events:SyncSender<notify::Result<notify::Event>>,overflow:Arc<AtomicBool>,cache:Option<PathBuf>,observer:Option<Arc<dyn Fn(&notify::Result<notify::Event>,bool)+Send+Sync>>,coalesced:bool)->Option<Self> {
        let diagnostic_paths=DIAGNOSTIC_FILE.get().cloned().into_iter()
            .chain(fm_contracts::diagnostic_env("FM_DIRECTORY_TIMING").map(PathBuf::from));
        let own_outputs=outputs::Outputs::new(cache,diagnostic_paths)
            .with_owned_directories(OWNED_OUTPUT_DIRECTORIES.get().into_iter().flatten().cloned());
        let ingress=Arc::new(Mutex::new(interest::State::default()));
        let callback_ingress=ingress.clone();
        let desired = Arc::new(Mutex::new(HashMap::<PathBuf, Request>::new()));
        let wake = Arc::new(Condvar::new());
        let wake_worker = wake.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let overflow_roots=Arc::new(Mutex::new(HashSet::new()));
        let unscoped_overflow=Arc::new(AtomicBool::new(false));
        let mode_gaps=Arc::new(Mutex::new(HashMap::new()));
        let worker_mode_gaps=mode_gaps.clone();
        let lease_gaps=Arc::new(Mutex::new(HashMap::<PathBuf,lease_gap::Gap>::new()));
        let worker_lease_gaps=lease_gaps.clone();
        let owner=thread::current();
        let callback_roots=overflow_roots.clone();
        let callback_unscoped=unscoped_overflow.clone();
        let callback_desired=desired.clone();
        let worker_roots=overflow_roots.clone();
        let (status_tx, status) = mpsc::sync_channel(128);
        let desired_worker = desired.clone();
        let stop_worker = stop.clone();
        thread::Builder::new()
            .name("fm-native-watches".into())
            .spawn(move || {
                let callback_overflow = overflow.clone();
                let callback_owner = owner.clone();
                let mut watcher =
                    notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                        // Reads performed by this application must not trigger their own rescans.
                        if event.as_ref().is_ok_and(|e| matches!(e.kind,notify::EventKind::Access(_)
                            | notify::EventKind::Modify(notify::event::ModifyKind::Metadata(notify::event::MetadataKind::AccessTime)))) {return;}
                        let oversized=event.as_ref().is_ok_and(|e|e.paths.len()>32 || e.paths.iter().any(|p|p.as_os_str().len()>32768));
                        let native_gap=oversized || event.as_ref().map_or(true,|e|e.need_rescan());
                        // Filter before queue capacity, overflow accounting and any
                        // diagnostic write. Keep mixed rename endpoints and gaps.
                        if !native_gap && event.as_ref().is_ok_and(|e|own_outputs.only_own_outputs(&e.paths)) {return;}

                        if let Some(observe)=&observer {observe(&event,false);}
                        let wanted=callback_desired.lock().map(|r|r.iter().map(|(p,q)|(p.clone(),q.recursive)).collect::<HashMap<_,_>>()).unwrap_or_default();
                        // Filter before the bounded queue. Keep both rename endpoints;
                        // no filesystem reads or reparse traversal happen in the callback.
                        if !native_gap && event.as_ref().is_ok_and(|e|!scope::relevant(&wanted,&e.paths)) {return;}
                        let paths=match &event{Ok(e)=>&e.paths,Err(e)=>&e.paths};
                        let boundary=event.as_ref().is_ok_and(|e|matches!(e.kind,notify::EventKind::Remove(_)|notify::EventKind::Modify(notify::event::ModifyKind::Name(_))));
                        if !callback_ingress.lock().map_or(true,|mut s|s.admit(&wanted,paths,boundary,native_gap)){return;}
                        let note=|event:&notify::Result<notify::Event>,native_gap:bool,cause:interest::Loss| {
                            if let Some(observe)=&observer {observe(event,true);}
                            let paths=match event {Ok(e)=>&e.paths,Err(e)=>&e.paths};
                            let related=scope::lost_roots(&wanted,paths,native_gap);
                            if let Ok(mut s)=callback_ingress.lock(){s.loss(&wanted,paths,cause);}
                            if related.is_empty() {callback_unscoped.store(true,Ordering::Release);}
                            if let Ok(mut roots)=callback_roots.lock(){roots.extend(related);}
                            callback_overflow.store(true,Ordering::Release);
                        };
                        if native_gap {let cause=if oversized{interest::Loss::Oversized}else if event.is_err(){interest::Loss::NativeError}else{interest::Loss::NativeRescan};note(&event,true,cause);}
                        // A truncated/invalid frame may omit another root entirely.
                        if oversized {callback_unscoped.store(true,Ordering::Release);}
                        if oversized {return;}
                        if let Err(error)=deliver_observed(event,&events,&callback_owner,coalesced) {match error {mpsc::TrySendError::Full(event)=>note(&event,native_gap,interest::Loss::QueueFull),mpsc::TrySendError::Disconnected(event)=>note(&event,native_gap,interest::Loss::Disconnected)};}
                    })
                    .ok();
                let mut leases = HashMap::<PathBuf, NativeLease>::new();
                let mut failed = HashMap::<PathBuf, (std::time::Instant, u8)>::new();
                loop {
                    #[cfg(test)] for path in leases.keys(){crate::nav182_actor_tests::hit(path,crate::nav182_actor_tests::Point::NativeIteration);}
                    let done = stop_worker.load(Ordering::Acquire);
                    let wanted = if done {
                        HashMap::new()
                    } else {
                        desired_worker.lock().map(|s| s.clone()).unwrap_or_default()
                    };
                    let remove = leases
                        .iter()
                        .filter(|(p, lease)| wanted.get(*p).is_none_or(|q|q.recursive!=lease.recursive) || lease.read.cancel.is_cancelled())
                        .map(|(p, _)| p.clone())
                        .collect::<Vec<_>>();
                    for path in remove {
                        let clean_upgrade=leases.get(&path).is_some_and(|lease|!lease.recursive && !lease.read.cancel.is_cancelled())
                            && wanted.get(&path).is_some_and(|request|request.recursive);
                        let closed = watcher.as_mut().is_some_and(|w| {
                            w.unwatch(&path).is_ok()
                                && w.configure(notify::Config::default()).is_ok()
                        });
                        if closed {
                            // A captured mutation may cancel the read lease while
                            // the native close barrier is in progress.
                            let clean_upgrade=clean_upgrade && leases.get(&path).is_some_and(|lease|!lease.read.cancel.is_cancelled());
                            if wanted.contains_key(&path) {
                                if clean_upgrade {
                                    if let Ok(mut gaps)=worker_mode_gaps.lock(){gaps.insert(path.clone(),wanted[&path].generation);}
                                } else if let Ok(mut roots)=worker_roots.lock(){roots.insert(path.clone());}
                                // fm_index still consumes this original legacy signal.
                                overflow.store(true, Ordering::Release);
                            }
                            leases.remove(&path); // Release read admission only after the native barrier.
                            #[cfg(test)] if clean_upgrade {test_mode_upgrade_gate(&path);}
                        }
                        if !closed {if let Some(request)=wanted.get(&path) {let _=status_tx.try_send((path.clone(),false,request.generation));}}
                    }
                    if done && leases.is_empty() {
                        break;
                    }
                    for (path, request) in &wanted {
                        if let Some(lease)=leases.get_mut(path) {
                            if lease.recursive==request.recursive && !lease.read.cancel.is_cancelled() {
                                if lease.acknowledged!=0 && lease.acknowledged!=request.generation {
                                    if let Ok(mut gaps)=worker_lease_gaps.lock(){
                                        let gap=gaps.entry(path.clone()).or_insert(lease_gap::Gap{generation:request.generation,barrier:std::time::Instant::now()});
                                        if gap.generation!=request.generation {*gap=lease_gap::Gap{generation:request.generation,barrier:std::time::Instant::now()};}
                                    }
                                    overflow.store(true,Ordering::Release);
                                }
                                if acknowledge(&status_tx,path,*request,&mut lease.acknowledged){owner.unpark();#[cfg(test)] crate::nav182_actor_tests::ack(path,request.generation);}
                            }
                            continue;
                        }
                        if failed
                                .get(path)
                                .is_some_and(|(next, _)| std::time::Instant::now() < *next)
                        {
                            continue;
                        }
                        let Ok(lease) = file_reads().enter(path, true, &Cancel::default()) else {
                            continue;
                        };
                        let healthy = watcher
                            .as_mut()
                            .is_some_and(|w| w.watch(path, if request.recursive {RecursiveMode::Recursive} else {RecursiveMode::NonRecursive}).is_ok());
                        if healthy {
                            failed.remove(path);
                            let mut native=NativeLease {read:lease,recursive:request.recursive,acknowledged:0};
                            if acknowledge(&status_tx,path,*request,&mut native.acknowledged){owner.unpark();#[cfg(test)] crate::nav182_actor_tests::ack(path,request.generation);}
                            leases.insert(path.clone(),native);
                        } else {
                            let attempt = failed
                                .get(path)
                                .map(|(_, n)| n.saturating_add(1))
                                .unwrap_or(0);
                            let delay = Duration::from_millis((250u64 << attempt.min(5)).min(8000));
                            failed
                                .insert(path.clone(), (std::time::Instant::now() + delay, attempt));
                        }
                        if !healthy && status_tx.try_send((path.clone(),false,request.generation)).is_ok(){owner.unpark();}
                    }
                    failed.retain(|p, _| wanted.contains_key(p));
                    if stop_worker.load(Ordering::Acquire) {
                        continue;
                    }
                    let wait = failed
                        .values()
                        .map(|(next, _)| next.saturating_duration_since(std::time::Instant::now()))
                        .min()
                        .unwrap_or(Duration::from_millis(250))
                        .clamp(Duration::from_millis(10), Duration::from_millis(250));
                    if let Ok(guard) = desired_worker.lock() {
                        if !stop_worker.load(Ordering::Acquire) && *guard == wanted {
                            let _ = wake_worker.wait_timeout(guard, wait);
                        }
                    }
                }
            })
            .ok()?;
        Some(Self {
            desired,
            wake,
            next_request:0,
            stop,
            status,
            health: HashMap::new(),
            pending: HashMap::new(),
            overflow_roots,
            mode_gaps,lease_gaps,
            unscoped_overflow,ingress,
        })
    }

    pub(crate) fn begin_interests(&self){if let Ok(mut s)=self.ingress.lock(){s.begin();}}
    pub(crate) fn pending_interests(&self)->Option<u64>{self.ingress.lock().ok()?.pending()}
    pub(crate) fn publish_interests(&self,revision:u64,owners:Vec<interest::Owner>){if let Ok(mut s)=self.ingress.lock(){s.publish(revision,owners);}}
    pub(crate) fn expansion_interest(&self,ticket:Ticket,path:PathBuf,how:Expansion){if let Ok(mut s)=self.ingress.lock(){s.intent(ticket,path,matches!(how,Expansion::All|Expansion::Depth(2..=65535)),how==Expansion::Collapse);}}
    pub(crate) fn interest_intent(&self,ticket:Ticket)->Option<(PathBuf,bool)>{self.ingress.lock().ok()?.get_intent(ticket)}
    pub(crate) fn admitted_interest(&self,ticket:Ticket,memory_revision:u64,path:&Path,depth:i64){if let Ok(mut s)=self.ingress.lock(){s.add_admitted(ticket,memory_revision,path,depth<0||depth>1);}}
    pub(crate) fn report_ingress(&self,force:bool){if fm_contracts::directory_timing::enabled(){if let Some(value)=self.ingress.lock().ok().and_then(|mut s|s.report(force)){fm_contracts::directory_timing::emit("watch_ingress_stats",Path::new(""),value);}}}

    pub fn watch(&mut self, path: &Path, mode: RecursiveMode) -> Result<(), String> {
        let mut desired = self.desired.lock().map_err(|e| e.to_string())?;
        if desired.len() >= 128 && !desired.contains_key(path) {
            return Err("native monitor budget exhausted (128)".into());
        }
        let recursive=matches!(mode,RecursiveMode::Recursive);
        let changed=desired.get(path).is_none_or(|q|q.recursive!=recursive);
        if changed || !self.health.contains_key(path) {
            self.next_request=self.next_request.checked_add(1).ok_or("native watch request sequence exhausted")?;
            desired.insert(path.to_path_buf(),Request {recursive,generation:self.next_request});
            self.health.insert(path.to_path_buf(), false);
            self.pending.insert(path.to_path_buf(), std::time::Instant::now());
            self.wake.notify_one();
        }
        #[cfg(test)] {TEST_REQUESTED_MODE.get_or_init(Default::default).lock().unwrap().insert(path.to_path_buf(),(recursive,self.registration_status(path)==Some(true)));}
        Ok(())
    }
    pub fn unwatch(&mut self, path: &Path) -> Result<(), String> {
        if let Ok(mut s)=self.ingress.lock(){s.unwatch(path);}
        let removed = self.desired.lock().map_err(|e| e.to_string())?.remove(path).is_some();
        if removed {
            self.wake.notify_one();
        }
        self.health.remove(path);
        self.pending.remove(path);
        if let Ok(mut gaps)=self.mode_gaps.lock(){gaps.remove(path);}
        if let Ok(mut gaps)=self.lease_gaps.lock(){gaps.remove(path);}
        Ok(())
    }
    pub fn healthy(&self,path:&Path)->bool {self.health.get(path).copied().unwrap_or(false)}
    pub(crate) fn registered_recursive(&self,path:&Path)->bool {
        self.desired.lock().is_ok_and(|r|r.get(path).is_some_and(|q|q.recursive))
            && self.registration_status(path)==Some(true)
    }
    /// Queuing a native registration is not a reported monitor failure.
    /// Bound an unanswered registration so a stalled worker cannot hide loss forever.
    pub fn registration_status(&self, path:&Path)->Option<bool> {
        if self.pending.get(path).is_some_and(|start|start.elapsed()<Duration::from_secs(8)) { None }
        else { Some(self.healthy(path)) }
    }
    /// Unknown/pathless loss is reported for manual refresh, never broadened into all-panel scans.
    pub fn take_overflow_roots(&self)->(HashSet<PathBuf>,bool) {
        let(mut roots,gaps,unscoped)=self.take_directory_losses();
        roots.extend(gaps.into_keys()); // Preserve the old public merged API.
        roots.extend(self.take_lease_gaps().into_keys());
        (roots,unscoped)
    }
    pub(crate) fn lease_gap_pending(&self,path:&Path)->bool {self.lease_gaps.lock().map_or(true,|g|g.contains_key(path))}
    pub(crate) fn take_lease_gaps(&self)->HashMap<PathBuf,lease_gap::Gap> {
        self.lease_gaps.lock().map(|mut gaps|std::mem::take(&mut *gaps)).unwrap_or_default()
    }
    /// Read-only registration epoch for a compact consumer's final admission.
    pub fn registration_generation(&self,path:&Path)->Option<u64> {self.request(path).map(|(g,_)|g)}
    pub(crate) fn request(&self,path:&Path)->Option<(u64,Option<bool>)> {
        let request=self.desired.lock().ok()?.get(path).copied()?;
        Some((request.generation,self.registration_status(path)))
    }
    pub(crate) fn recursive_request(&self,path:&Path)->Option<(u64,Option<bool>)> {
        let request=self.desired.lock().ok()?.get(path).copied()?;
        request.recursive.then(||(request.generation,self.registration_status(path)))
    }
    pub(crate) fn take_directory_losses(&self)->(HashSet<PathBuf>,HashMap<PathBuf,u64>,bool) {
        let roots=self.overflow_roots.lock().map(|mut r|std::mem::take(&mut *r)).unwrap_or_default();
        let gaps=self.mode_gaps.lock().map(|mut r|std::mem::take(&mut *r)).unwrap_or_default();
        #[cfg(test)]let (roots,gaps)={let mut roots=roots;let mut gaps=gaps;let paths=self.desired.lock().map(|m|m.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();for(path,loss)in crate::watch196_tests::take_losses(&paths){match loss{crate::watch196_tests::Injected::NativeOverflow=>{roots.insert(path);},crate::watch196_tests::Injected::ModeGap(generation)=>{gaps.insert(path,generation);}}}(roots,gaps)};
        let unscoped=self.unscoped_overflow.swap(false,Ordering::AcqRel);
        let uncertain=if unscoped{self.desired.lock().map(|d|d.keys().cloned().collect::<Vec<_>>()).unwrap_or_default()}else{roots.iter().cloned().collect()};
        if let Ok(mut s)=self.ingress.lock(){s.mark_uncertain(uncertain);}
        (roots,gaps,unscoped)
    }
    pub fn poll(&mut self) -> bool {
        while let Ok((path, healthy, generation)) = self.status.try_recv() {
            // Requests have identities even if the native mode returns to the same
            // value before the worker observes the intervening mode (ABA).
            if !self.desired.lock().is_ok_and(|r|r.get(&path).is_some_and(|q|q.generation==generation)) {continue;}
            if let Some(h) = self.health.get_mut(&path) {
                *h = healthy;
                self.pending.remove(&path);
            }
        }
        self.health.values().any(|h| !h)
    }
}
impl Drop for WatchManager {
    fn drop(&mut self) {
        self.report_ingress(true);
        self.stop.store(true, Ordering::Release);
        self.wake.notify_one();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opened_child_monitor_releases_before_ancestor_rename() {
        let base = std::env::temp_dir().join(format!(
            "fm-watch-gate-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let old = base.join("tree");
        let new = base.join("renamed");
        std::fs::create_dir_all(old.join("child")).unwrap();
        let id = fm_platform_windows::locate(&old).unwrap().id;
        let (tx, _rx) = mpsc::sync_channel(32);
        let mut watches = WatchManager::start(tx, Arc::new(AtomicBool::new(false))).unwrap();
        watches
            .watch(&old.join("child"), RecursiveMode::Recursive)
            .unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(2);
        while watches.poll() && std::time::Instant::now() < until {
            thread::park_timeout(Duration::from_millis(10));
        }
        assert!(
            !watches.poll(),
            "actual child native monitor failed registration"
        );
        let pause = file_reads()
            .pause(std::slice::from_ref(&old), &Cancel::default())
            .unwrap();
        std::fs::rename(&old, &new).unwrap();
        assert_eq!(fm_platform_windows::locate(&new).unwrap().id, id);
        std::fs::rename(&new, &old).unwrap();
        watches.unwatch(&old.join("child")).unwrap();
        drop(watches);
        std::fs::remove_dir_all(base).unwrap();
        drop(pause);
    }
}

#[cfg(test)] mod scope_tests {
    use super::*;
    #[test] fn p0_overflow_paths_only_identify_related_watched_roots() {
        let a=PathBuf::from("C:/one");let b=PathBuf::from("D:/two");
        let roots=HashMap::from([(a.clone(),true),(b,true)]);
        assert_eq!(scope::lost_roots(&roots,&[PathBuf::from("c:/one/child/file")],true),HashSet::from([a]));
        assert!(scope::lost_roots(&roots,&[PathBuf::from("C:/one-other/file")],true).is_empty());
        assert!(scope::lost_roots(&roots,&[],true).is_empty());
    }
}

#[cfg(test)] mod registration_tests {
    use super::*;
    #[test] fn pending_registration_is_not_failure_and_confirmed_loss_is_not_hidden() {
        let path=PathBuf::from("C:/owned-watch-state");let(tx,rx)=mpsc::sync_channel(4);
        let mut w=WatchManager {ingress:Default::default(),desired:Arc::new(Mutex::new(HashMap::new())),wake:Arc::new(Condvar::new()),next_request:0,stop:Arc::new(AtomicBool::new(false)),status:rx,health:HashMap::new(),pending:HashMap::new(),overflow_roots:Arc::new(Mutex::new(HashSet::new())),mode_gaps:Arc::new(Mutex::new(HashMap::new())),lease_gaps:Default::default(),unscoped_overflow:Arc::new(AtomicBool::new(false))};
        w.watch(&path,RecursiveMode::Recursive).unwrap();assert_eq!(w.registration_status(&path),None);
        tx.send((path.clone(),false,1)).unwrap();w.poll();assert_eq!(w.registration_status(&path),Some(false));
        tx.send((path.clone(),true,1)).unwrap();w.poll();assert_eq!(w.registration_status(&path),Some(true));
        tx.send((path.clone(),false,1)).unwrap();w.poll();assert_eq!(w.registration_status(&path),Some(false));
        w.unwatch(&path).unwrap();w.watch(&path,RecursiveMode::Recursive).unwrap();assert_eq!(w.registration_status(&path),None);
        w.pending.insert(path.clone(),std::time::Instant::now()-Duration::from_secs(9));assert_eq!(w.registration_status(&path),Some(false));
        assert_eq!(w.registration_status(Path::new("C:/not-registered")),Some(false));
    }
}


#[cfg(test)]
mod mode_tests {
    use super::*;
    fn registered(w:&mut WatchManager,path:&Path) {
        let deadline=std::time::Instant::now()+Duration::from_secs(3);
        while std::time::Instant::now()<deadline {w.poll();if w.registration_status(path)==Some(true){return;}thread::park_timeout(Duration::from_millis(10));}
        panic!("owned native watch registration did not complete");
    }
    fn saw(rx:&Receiver<notify::Result<notify::Event>>,path:&Path,timeout:Duration)->bool {
        saw_event(rx,path,timeout,|_|true)
    }
    fn saw_event(rx:&Receiver<notify::Result<notify::Event>>,path:&Path,timeout:Duration,accept:impl Fn(&notify::Event)->bool)->bool {
        let deadline=std::time::Instant::now()+timeout;
        while let Ok(event)=rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
            if event.is_ok_and(|e|e.paths.iter().any(|p|p==path)&&accept(&e)) {return true;}
        }
        false
    }
    #[test]
    fn native_nonrecursive_mode_ignores_deep_writes_but_keeps_children_and_mode_upgrade() {
        let base=std::env::temp_dir().join(format!("fm-watch-scope-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let root=base.join("root");let deep=root.join("nested/file.txt");std::fs::create_dir_all(root.join("nested")).unwrap();std::fs::write(&deep,b"owned existing deep file").unwrap();
        let(tx,rx)=mpsc::sync_channel(32);let mut w=WatchManager::start(tx,Arc::new(AtomicBool::new(false))).unwrap();
        w.watch(&root,RecursiveMode::NonRecursive).unwrap();registered(&mut w,&root);
        while rx.try_recv().is_ok(){}
        std::fs::write(&deep,b"owned existing deep file changed").unwrap();
        assert!(!saw(&rx,&deep,Duration::from_millis(250)),"deep events entered an ordinary root queue");
        let direct=root.join("direct.txt");std::fs::write(&direct,b"owned direct child").unwrap();assert!(saw_event(&rx,&direct,Duration::from_secs(2),|e|matches!(e.kind,notify::EventKind::Create(_))));
        let moved=root.join("renamed.txt");std::fs::rename(&direct,&moved).unwrap();assert!(saw_event(&rx,&moved,Duration::from_secs(2),|e|matches!(e.kind,notify::EventKind::Modify(notify::event::ModifyKind::Name(_)))));
        std::fs::remove_file(&moved).unwrap();assert!(saw_event(&rx,&moved,Duration::from_secs(2),|e|matches!(e.kind,notify::EventKind::Remove(_))));
        w.watch(&root,RecursiveMode::Recursive).unwrap();assert_eq!(w.registration_status(&root),None);registered(&mut w,&root);
        // Both requests can arrive within the native worker's 10ms iteration.
        // Its still-recursive lease must confirm each new reopen request.
        for _ in 0..16 {
            w.watch(&root,RecursiveMode::NonRecursive).unwrap();
            w.watch(&root,RecursiveMode::Recursive).unwrap();
            registered(&mut w,&root);
        }
        while rx.try_recv().is_ok(){}
        std::fs::write(&deep,b"owned recursive update after native mode change").unwrap();assert!(saw(&rx,&deep,Duration::from_secs(2)),"recursive descendants stopped updating");
        w.unwatch(&root).unwrap();drop(w);
        // Retain this small owned fixture; no user locations or GUI input involved.
    }
    #[test]
    fn previous_native_mode_acknowledgement_cannot_verify_a_changed_mode() {
        let path=PathBuf::from("C:/owned-mode-state");let(tx,rx)=mpsc::sync_channel(4);
        let mut w=WatchManager {ingress:Default::default(),desired:Arc::new(Mutex::new(HashMap::new())),wake:Arc::new(Condvar::new()),next_request:0,stop:Arc::new(AtomicBool::new(false)),status:rx,health:HashMap::new(),pending:HashMap::new(),overflow_roots:Arc::new(Mutex::new(HashSet::new())),mode_gaps:Arc::new(Mutex::new(HashMap::new())),lease_gaps:Default::default(),unscoped_overflow:Arc::new(AtomicBool::new(false))};
        w.watch(&path,RecursiveMode::NonRecursive).unwrap();w.watch(&path,RecursiveMode::Recursive).unwrap();
        tx.send((path.clone(),true,1)).unwrap();w.poll();assert_eq!(w.registration_status(&path),None);
        tx.send((path.clone(),true,2)).unwrap();w.poll();assert_eq!(w.registration_status(&path),Some(true));
        w.watch(&path,RecursiveMode::Recursive).unwrap();assert_eq!(w.registration_status(&path),Some(true),"same mode must not restart registration");
    }
}

#[cfg(test)] mod generation_tests {
    use super::*;
    #[test]
    fn recursive_collapse_reopen_aba_receives_a_new_request_ack_without_reopening_native_mode() {
        let path=PathBuf::from("C:/owned-watch-aba");let(tx,rx)=mpsc::sync_channel(8);
        let mut w=WatchManager {ingress:Default::default(),desired:Arc::new(Mutex::new(HashMap::new())),wake:Arc::new(Condvar::new()),next_request:0,stop:Arc::new(AtomicBool::new(false)),status:rx,health:HashMap::new(),pending:HashMap::new(),overflow_roots:Arc::new(Mutex::new(HashSet::new())),mode_gaps:Arc::new(Mutex::new(HashMap::new())),lease_gaps:Default::default(),unscoped_overflow:Arc::new(AtomicBool::new(false))};
        w.watch(&path,RecursiveMode::Recursive).unwrap();let mut acknowledged=0;
        let first=*w.desired.lock().unwrap().get(&path).unwrap();assert!(acknowledge(&tx,&path,first,&mut acknowledged));w.poll();assert!(w.registered_recursive(&path));
        w.watch(&path,RecursiveMode::NonRecursive).unwrap();w.watch(&path,RecursiveMode::Recursive).unwrap();
        assert_eq!(w.registration_status(&path),None);
        tx.try_send((path.clone(),true,first.generation)).unwrap();w.poll();assert_eq!(w.registration_status(&path),None,"old same-mode acknowledgement must not end the new request");
        let current=*w.desired.lock().unwrap().get(&path).unwrap();assert!(current.recursive);assert_ne!(current.generation,first.generation);
        // This is the worker's existing-native-lease path: its mode never changed.
        assert!(acknowledge(&tx,&path,current,&mut acknowledged));w.poll();assert_eq!(w.registration_status(&path),Some(true));
        assert!(!acknowledge(&tx,&path,current,&mut acknowledged),"one confirmed request must not flood the bounded status channel");
    }
    #[test]
    fn a_full_status_channel_keeps_the_current_request_unacknowledged_for_retry() {
        let path=Path::new("C:/owned-watch-ack-full");let(tx,rx)=mpsc::sync_channel(1);let request=Request {recursive:true,generation:7};let mut acknowledged=5;
        tx.try_send((path.to_path_buf(),false,5)).unwrap();assert!(!acknowledge(&tx,path,request,&mut acknowledged));assert_eq!(acknowledged,5);
        rx.try_recv().unwrap();assert!(acknowledge(&tx,path,request,&mut acknowledged));assert_eq!(acknowledged,7);
        let(_,healthy,generation)=rx.try_recv().unwrap();assert!(healthy);assert_eq!(generation,7);
    }
}

// Test-only worker barrier: old native lease is closed before entering, and
// the new recursive native registration cannot begin until released.
#[cfg(test)]
type ModeGate=Arc<(Mutex<bool>,std::sync::Condvar)>;
#[cfg(test)]
static MODE_GATES:std::sync::OnceLock<Mutex<HashMap<PathBuf,(SyncSender<()>,ModeGate)>>> = std::sync::OnceLock::new();
#[cfg(test)]
pub(crate) fn block_test_mode_upgrade(path:PathBuf)->(Receiver<()>,ModeGate) {
    let(tx,rx)=mpsc::sync_channel(1);let gate=Arc::new((Mutex::new(false),std::sync::Condvar::new()));
    MODE_GATES.get_or_init(Default::default).lock().unwrap().insert(path,(tx,gate.clone()));(rx,gate)
}
#[cfg(test)]
fn test_mode_upgrade_gate(path:&Path) {
    let gate=MODE_GATES.get_or_init(Default::default).lock().unwrap().remove(path);
    if let Some((tx,gate))=gate {let _=tx.send(());let(lock,ready)=&*gate;let mut released=lock.lock().unwrap();while !*released {released=ready.wait(released).unwrap();}}
}

#[cfg(test)] mod split_loss_tests {
    use super::*;
    #[test] fn clean_mode_gap_keeps_legacy_signal_and_real_loss_independent() {
        let path=PathBuf::from("C:/owned-r36-loss");let(_tx,status)=mpsc::sync_channel(1);
        let w=WatchManager {ingress:Default::default(),desired:Arc::new(Mutex::new(HashMap::new())),wake:Arc::new(Condvar::new()),next_request:0,stop:Arc::new(AtomicBool::new(false)),status,
            health:HashMap::new(),pending:HashMap::new(),overflow_roots:Arc::new(Mutex::new(HashSet::from([path.clone()]))),
            mode_gaps:Arc::new(Mutex::new(HashMap::from([(path.clone(),2)]))),lease_gaps:Default::default(),unscoped_overflow:Arc::new(AtomicBool::new(false))};
        let(roots,gaps,unscoped)=w.take_directory_losses();assert!(roots.contains(&path));assert_eq!(gaps.get(&path),Some(&2));assert!(!unscoped);
        w.mode_gaps.lock().unwrap().insert(path.clone(),3);let(legacy,_)=w.take_overflow_roots();assert!(legacy.contains(&path));
        w.lease_gaps.lock().unwrap().insert(path.clone(),lease_gap::Gap{generation:4,barrier:std::time::Instant::now()});
        assert!(w.lease_gap_pending(&path));
        let(roots,modes,unknown)=w.take_directory_losses();assert!(roots.is_empty() && modes.is_empty() && !unknown);
        let gaps=w.take_lease_gaps();assert_eq!(gaps[&path].generation,4);assert!(!w.lease_gap_pending(&path));
        w.lease_gaps.lock().unwrap().insert(path.clone(),lease_gap::Gap{generation:5,barrier:std::time::Instant::now()});
        assert!(w.take_overflow_roots().0.contains(&path));

    }
}

// Called only AFTER synchronous observation and native-gap/loss bookkeeping.
// Full on a payload consumer remains loss; no loss is invented for a consumer
// which has already retained the complete Change/Hard summary synchronously.
fn deliver_observed(event:notify::Result<notify::Event>,events:&SyncSender<notify::Result<notify::Event>>,owner:&thread::Thread,coalesced:bool)->Result<(),mpsc::TrySendError<notify::Result<notify::Event>>>{
    if coalesced {owner.unpark();Ok(())} else {events.try_send(event)}
}
#[cfg(test)]mod coalesced_delivery_tests{
 use super::*;
 #[test]fn only_explicit_coalesced_consumer_avoids_duplicate_payload_queue(){let(tx,rx)=mpsc::sync_channel(1);let owner=thread::current();let event=||Ok(notify::Event::new(notify::EventKind::Any));tx.send(event()).unwrap();assert!(deliver_observed(event(),&tx,&owner,true).is_ok());assert!(matches!(deliver_observed(event(),&tx,&owner,false),Err(mpsc::TrySendError::Full(_))));rx.try_recv().unwrap();assert!(matches!(rx.try_recv(),Err(mpsc::TryRecvError::Empty)));}
 #[test]fn payload_consumer_disconnect_remains_an_error(){let(tx,rx)=mpsc::sync_channel(1);drop(rx);assert!(matches!(deliver_observed(Err(notify::Error::generic("owned test")),&tx,&thread::current(),false),Err(mpsc::TrySendError::Disconnected(_))));}
}

#[cfg(test)] static TEST_REQUESTED_MODE:std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<std::path::PathBuf,(bool,bool)>>>=std::sync::OnceLock::new();
#[cfg(test)] pub(crate) fn test_requested_mode(path:&std::path::Path)->Option<(bool,bool)>{TEST_REQUESTED_MODE.get_or_init(Default::default).lock().unwrap().get(path).copied()}
