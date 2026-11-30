//! Process-memory continuity proofs for completed folder measurements.
//! Reuses the native watch owner's pause/close barriers. No journal or disk cache.
use fm_contracts::LocatedFile;
use crate::watch::WatchManager;
use notify::RecursiveMode;
use std::{collections::HashMap,path::PathBuf,sync::{Arc,Weak,Mutex,mpsc,atomic::{AtomicBool,AtomicU64,Ordering}},time::{Instant,Duration},thread};
const WATCH_LIMIT:usize=128;
const PROOF_LIMIT:usize=8192;
const TTL:Duration=Duration::from_secs(300);
static INVALIDATION_REVISION: AtomicU64 = AtomicU64::new(0);

/// The browser can observe native changes on its existing event drain.
pub fn invalidation_revision() -> u64 {
    INVALIDATION_REVISION.load(Ordering::Acquire)
}

fn invalidate_flag(flag: &Weak<AtomicBool>) {
    if flag.upgrade().is_some_and(|flag| flag.swap(false, Ordering::AcqRel)) {
        INVALIDATION_REVISION.fetch_add(1, Ordering::Release);
    }
}
#[derive(Clone,Debug)]
pub struct CacheProof { valid:Arc<AtomicBool>, scope:Option<Arc<AtomicBool>>, born:Instant }
impl CacheProof {
    pub fn valid(&self)->bool {self.valid_at(Instant::now())}
    pub fn valid_at(&self,now:Instant)->bool {self.valid.load(Ordering::Acquire)&&self.scope.as_ref().is_none_or(|v|v.load(Ordering::Acquire))&&now.saturating_duration_since(self.born)<TTL}
    pub fn deadline(&self)->Instant {self.born+TTL}
}
#[derive(Clone,Default)]
pub struct CacheProofs {
    entries: Arc<Mutex<Vec<(LocatedFile,Option<CacheProof>)>>>,
    coverage: Option<LocatedFile>,
}
impl CacheProofs {
    pub(super) fn with_coverage(coverage:Option<LocatedFile>)->Self {Self{coverage,..Self::default()}}
    pub fn get(&self,file:&LocatedFile)->Option<CacheProof>{self.entries.lock().ok()?.iter().filter(|(f,_)|f==file).filter_map(|(_,p)|p.as_ref()).find(|p|p.valid()).cloned()}
    pub fn invalidated(&self, file: &LocatedFile) -> bool {
        self.entries.lock().is_ok_and(|entries| entries.iter().any(|(entry, proof)|
            entry == file && proof.as_ref().is_some_and(|proof| !proof.valid())))
    }
    /// Missing entry means registration has not returned and traversal has not started.
    /// An entry (including a failed acquisition) is published under the same mutex
    /// before observe returns to the measurement worker. Never renew a lost proof.
    pub fn unproven_started(&self,file:&LocatedFile)->bool {
        self.entries.lock().map_or(true,|entries|entries.iter().any(|(f,p)|f==file&&p.as_ref().is_none_or(|p|!p.valid())))
    }
    fn record_acquisition(&self,file:&LocatedFile,proof:Option<CacheProof>){
        if let Ok(mut entries)=self.entries.lock(){entries.push((file.clone(),proof));}
    }
    // Cross-crate deterministic Controller tests only. Never enabled by default
    // or in optimized product builds; no watch, filesystem or native calls.
    #[cfg(all(feature="experimental-compact-test-hooks",debug_assertions))]
    #[doc(hidden)]
    pub fn test_finish_acquisition(&self,file:&LocatedFile,success:bool)->Arc<AtomicBool>{
        assert!(!self.entries.lock().unwrap().iter().any(|(f,_)|f==file),"single acquisition per target");
        let valid=Arc::new(AtomicBool::new(success));
        let proof=success.then(||CacheProof{valid:valid.clone(),scope:None,born:Instant::now()});
        self.record_acquisition(file,proof);valid
    }
    pub(super) fn observe(&self,file:&LocatedFile){
        // Automatic children share only their explicitly captured, identity-verified
        // current root. Manual reads keep exact per-directory coverage.
        let scope=self.coverage.as_ref().unwrap_or(file);
        let proof=acquire(scope.clone(),file.clone());
        self.record_acquisition(file,proof);
    }
}
struct Entry {file:LocatedFile,valid:Weak<AtomicBool>,born:Instant,reply:Option<(mpsc::SyncSender<Option<CacheProof>>,LocatedFile)>,leases:Option<Vec<std::fs::File>>,scopes:HashMap<PathBuf,(LocatedFile,Weak<AtomicBool>)>}
// Verify components from the volume root before opening children. Keep identity
// stable only through native registration; cached results must not lease names.
fn admission(file:&LocatedFile)->Option<Vec<std::fs::File>> {
    if !file.path.is_absolute(){return None;}
    let paths=file.path.ancestors().collect::<Vec<_>>();
    if paths.len()>65{return None;}
    let mut leases=Vec::new();
    for path in paths.into_iter().rev(){
        let lease=fm_platform_windows::directory_lease(path).ok()?;
        let entry=fm_platform_windows::inspect(path).ok()?;
        if !entry.is_dir||entry.is_link{return None;}
        if path==file.path && fm_platform_windows::identity(&lease).ok()?!=file.id{return None;}
        leases.push(lease);
    }
    Some(leases)
}
impl Entry {
    fn invalidate(&self){invalidate_flag(&self.valid);}
    fn scoped(&mut self,mut proof:CacheProof,file:&LocatedFile)->CacheProof {
        let valid=self.scopes.get(&file.path).filter(|(f,_)|f==file)
            .and_then(|(_,v)|v.upgrade()).filter(|v|v.load(Ordering::Acquire));
        let valid=valid.unwrap_or_else(|| {
            let v=Arc::new(AtomicBool::new(true));
            if let Some((_,old))=self.scopes.insert(file.path.clone(),(file.clone(),Arc::downgrade(&v))) {
                invalidate_flag(&old);
            }
            v
        });
        proof.scope=Some(valid);proof
    }
    fn change(&self,event:&notify::Result<notify::Event>) {
        let Ok(e)=event else {self.invalidate();return;};
        if matches!(e.kind,notify::EventKind::Any|notify::EventKind::Other)||e.need_rescan()||e.paths.is_empty(){self.invalidate();return;}
        for path in &e.paths {
            // A scope ancestor rename/removal or unqualified root change cannot
            // be narrowed. Ordinary sibling events retire only intersecting proofs.
            if covers(path,&self.file.path){self.invalidate();return;}
            for(file,valid)in self.scopes.values(){
                if covers(&file.path,path)||covers(path,&file.path) {
                    invalidate_flag(valid);
                }
            }
        }
    }
}
fn covers(root:&std::path::Path,path:&std::path::Path)->bool {
    let r=fm_contracts::path_key(root);let p=fm_contracts::path_key(path);
    p==r||p.strip_prefix(&r).is_some_and(|tail|tail.starts_with("005c"))
}
struct Acquire {file:LocatedFile,measured:LocatedFile,reply:mpsc::SyncSender<Option<CacheProof>>}
struct Client {tx:mpsc::SyncSender<Acquire>,wake:thread::Thread}
fn acquire(file:LocatedFile,measured:LocatedFile)->Option<CacheProof>{
    static CLIENT:std::sync::OnceLock<Option<Client>>=std::sync::OnceLock::new();
    let c=CLIENT.get_or_init(||{
        let(tx,rx)=mpsc::sync_channel(16);let handle=thread::Builder::new().name("fm-size-cache".into()).spawn(move||monitor(rx)).ok()?;
        Some(Client{tx,wake:handle.thread().clone()})
    }).as_ref()?;
    let(tx,rx)=mpsc::sync_channel(1);c.tx.try_send(Acquire{file,measured,reply:tx}).ok()?;c.wake.unpark();
    rx.recv_timeout(Duration::from_secs(2)).ok().flatten()
}
fn monitor(rx:mpsc::Receiver<Acquire>){
    let(tx,events)=mpsc::sync_channel(128);let overflow=Arc::new(AtomicBool::new(false));
    let Some(mut watches)=WatchManager::start(tx.clone(),overflow.clone()) else {return;};
    let mut waiting=None;
    let mut entries=HashMap::<PathBuf,Entry>::new();
    // A proof being registered is strongly held here until native acknowledgement.
    let mut starting=HashMap::<PathBuf,CacheProof>::new();
    loop {
        watches.poll();
        let(lost,unscoped)=watches.take_overflow_roots();
        let all_lost=unscoped||overflow.swap(false,Ordering::AcqRel);
        for(path,entry)in &entries {if all_lost||lost.contains(path)||watches.registration_status(path)==Some(false){entry.invalidate();}}
        while let Ok(event)=events.try_recv(){
            for entry in entries.values() {entry.change(&event);}
        }
        let paths=entries.keys().cloned().collect::<Vec<_>>();
        for path in paths {
            let entry=entries.get_mut(&path).unwrap();
            entry.scopes.retain(|_,(_,v)|v.strong_count()>0);
            let valid=entry.valid.upgrade().is_some_and(|v|v.load(Ordering::Acquire))&&entry.born.elapsed()<TTL;
            if let Some((reply,file))=entry.reply.take(){
                if valid&&watches.registered_recursive(&path){
                    let proof=starting.remove(&path).map(|p|entry.scoped(p,&file));entry.leases=None;let _=reply.try_send(proof);
                }else if !valid||entry.born.elapsed()>Duration::from_secs(1){let _=reply.try_send(None);entry.invalidate();}
                else {entry.reply=Some((reply,file));}
            }
            if !valid {
                let old=entries.remove(&path).unwrap();old.invalidate();starting.remove(&path);let _=watches.unwatch(&path);
            }
        }
        while let Some(Acquire{file,measured,reply})=waiting.take().or_else(||rx.try_recv().ok()){
            // Global bounded proof metadata, independent of the 128 native watches.
            let count:usize=entries.values().map(|e|e.scopes.len()).sum();
            let existing=entries.get(&file.path).is_some_and(|e|e.scopes.contains_key(&measured.path));
            if count>=PROOF_LIMIT && !existing {let _=reply.try_send(None);continue;}
            let Some(leases)=admission(&file) else {let _=reply.try_send(None);continue;};
            if let Some(old)=entries.get_mut(&file.path).filter(|e|e.file==file&&e.reply.is_none()&&e.born.elapsed()<TTL) {
                if let Some(valid)=old.valid.upgrade().filter(|v|v.load(Ordering::Acquire)) {let proof=old.scoped(CacheProof{valid,scope:None,born:old.born},&measured);let _=reply.try_send(Some(proof));continue;}
            }
            if let Some(old)=entries.remove(&file.path){old.invalidate();starting.remove(&file.path);let _=watches.unwatch(&file.path);}
            if entries.len()>=WATCH_LIMIT {
                if let Some(path)=entries.iter().min_by_key(|(_,e)|e.born).map(|(p,_)|p.clone()) {
                    let old=entries.remove(&path).unwrap();old.invalidate();starting.remove(&path);let _=watches.unwatch(&path);
                }
            }
            let proof=CacheProof{valid:Arc::new(AtomicBool::new(true)),scope:None,born:Instant::now()};
            if watches.watch(&file.path,RecursiveMode::Recursive).is_err(){let _=reply.try_send(None);continue;}
            entries.insert(file.path.clone(),Entry{file:file.clone(),valid:Arc::downgrade(&proof.valid),born:proof.born,reply:Some((reply,measured)),leases:Some(leases),scopes:HashMap::new()});
            starting.insert(file.path,proof);
        }
        if entries.is_empty() {
            // No cache owns a native reader: retire the monitor rather than add
            // another forever-running idle polling task after first use.
            drop(watches);
            let Ok(command)=rx.recv() else{return;};
            let Some(next)=WatchManager::start(tx.clone(),overflow.clone()) else{let _=command.reply.try_send(None);return;};
            watches=next;waiting=Some(command);
        } else {
            thread::park_timeout(if starting.is_empty(){Duration::from_millis(100)}else{Duration::from_millis(5)});
        }
    }
}

#[cfg(all(test,windows))]
#[path="folder_size_cache_tests.rs"]
mod tests;

#[cfg(test)] mod acquisition_tests {
 use super::*;
 fn file(n:u64)->LocatedFile{LocatedFile{id:fm_contracts::FileId{volume:1,object:n},path:format!("owned/{n}").into()}}
 #[test] fn pending_registration_is_not_a_gap_but_failed_started_read_is(){let p=CacheProofs::default();let f=file(1);assert!(p.get(&f).is_none());assert!(!p.unproven_started(&f));p.entries.lock().unwrap().push((f.clone(),None));assert!(p.unproven_started(&f));assert!(p.get(&f).is_none());}
 #[test] fn each_batch_target_has_its_own_started_boundary(){let p=CacheProofs::default();let a=file(1);let b=file(2);let valid=Arc::new(AtomicBool::new(true));let proof=CacheProof{valid:valid.clone(),scope:None,born:Instant::now()};p.entries.lock().unwrap().push((a.clone(),Some(proof)));assert!(!p.unproven_started(&a));assert!(!p.unproven_started(&b));valid.store(false,Ordering::Release);assert!(p.unproven_started(&a));assert!(!p.unproven_started(&b));assert!(p.get(&a).is_none());}
}
