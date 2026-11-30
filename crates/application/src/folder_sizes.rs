//! Folder-size state is owned by a directory session, never by whichever panel has focus.
use fm_contracts::{Cancel, LocatedFile};
pub use fm_directory::folder_size::{Binding, Failure, FailureKind, Limits, Measurement, Mode, Stage, Status, invalidation_revision};
use fm_directory::folder_size::{CacheProof, CacheProofs, Client, Request, Response};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
    sync::mpsc::{Receiver, TryRecvError},
};


#[path="folder_sizes_catalog_wait.rs"] mod catalog_wait;
#[path="folder_sizes_terminal_backoff.rs"] mod terminal_backoff;
const SESSION_LIMIT: usize = 64;
struct Pending {
    proofs: Option<CacheProofs>,
    id: u64,
    binding: Binding,
    accepted_binding: Binding,
    manual_root: Option<LocatedFile>,
    automatic: bool,
    directories: Vec<LocatedFile>,
    cancel: Cancel,
    reply: Receiver<Response>,
}
#[derive(Clone, Debug)]
pub enum Snapshot {
    Idle,
    Measuring {
        id: u64,
        directories: Vec<LocatedFile>,
    },
    Ready {
        id: u64,
        measurements: Vec<Measurement>,
    },
    Failed(Failure),
}
struct State {
    binding: Binding,
    pending: Option<Pending>,
    snapshot: Snapshot,
    // Request presentation and independently reusable row results have different lifetimes.
    completed: BTreeMap<(u64, u64, String), (u64, Instant, Measurement)>,
    continuity: BTreeMap<(u64, u64, String), CacheProof>,
    // Presentation only. Never used for scheduling, exact ordering or cache reuse.
    last_complete: BTreeMap<(u64,u64,String),(u64,Measurement)>,
}
const CACHE_LIMIT: usize = 8192;
pub const RESULT_TTL: Duration = Duration::from_secs(300);
fn key(file: &LocatedFile) -> (u64, u64, String) {
    (file.id.volume, file.id.object, fm_contracts::path_key(&file.path))
}
fn store(state: &mut State, id: u64, value: Measurement) {
    store_at(state,id,Instant::now(),value);
}
fn store_at(state: &mut State, id: u64, at: Instant, value: Measurement) {
    let key = key(&value.directory);
    if value.status==Status::Complete {
        if !state.last_complete.contains_key(&key) && state.last_complete.len()>=CACHE_LIMIT {
            if let Some(oldest)=state.last_complete.iter().min_by_key(|(_, (id,_))|*id).map(|(key,_)|key.clone()) {state.last_complete.remove(&oldest);}
        }
        state.last_complete.insert(key.clone(),(id,value.clone()));
    }
    state.continuity.remove(&key);
    if !state.completed.contains_key(&key) && state.completed.len() >= CACHE_LIMIT {
        if let Some(oldest) = state.completed.iter().min_by_key(|(_, (id, _, _))| *id).map(|(key, _)| key.clone()) {
            state.completed.remove(&oldest);
            state.continuity.remove(&oldest);
        }
    }
    state.completed.insert(key, (id, at, value));
}
fn cancel_pending(state: &mut State) {
    if let Some(pending) = state.pending.take() {
        pending.cancel.cancel();
        for directory in pending.directories {
            if !state.completed.contains_key(&key(&directory)) {store(state, pending.id, cancelled(directory));}
        }
    }
}
fn fail_pending(state: &mut State, error: &Failure) {
    if let Some(pending)=state.pending.take() {
        pending.cancel.cancel();
        for directory in pending.directories {
            let mut value=cancelled(directory);value.status=Status::Failed(error.clone());store(state,pending.id,value);
        }
    }
}
fn cancelled(directory: LocatedFile) -> Measurement {
    Measurement { directory, bytes: 0, files: 0, directories: 0, skipped_links: 0,
        issues: 0, problems: Vec::new(), status: Status::Cancelled }
}
// One Controller-wide pass, never one extra cache per session. The snapshot
// only protects existing candidates from eviction by this pass's new misses.
const REUSE_PASS_LIMIT: usize = 128;
type ReusableEntry = (u64, Instant, Measurement, CacheProof);
struct ReusePass {
    binding: Binding,
    nonce: u64,
    root: LocatedFile,
    entries: BTreeMap<(u64,u64,String), ReusableEntry>,
}
#[derive(Default)]
pub struct Controller {
    terminal_overflow:BTreeMap<u64,fm_contracts::Ticket>,
    manual_unproven_revision: BTreeMap<u64,u64>,
    terminal_history:BTreeMap<(u64,(u64,u64,String)),terminal_backoff::TerminalRecord>,
    catalog_receipts:BTreeMap<u64,(u64,fm_directory::service::FolderSizePendingReceipt)>,
    catalog_wait:BTreeMap<u64,catalog_wait::CatalogWait>,
    states: BTreeMap<u64, State>,
    // Only complete measurements with uninterrupted recursive native coverage.
    // A view/session/content epoch is not the identity of a measured directory.
    reusable: BTreeMap<(u64,u64,String),(u64,Instant,Measurement,CacheProof)>,
    next_id: u64,
    reuse_pass: Option<ReusePass>,
}
impl Controller {
    

    

    /// Call with the host's current accepted directory view before reading or starting measurement.
    pub fn synchronize(&mut self, binding: Binding) -> Result<(), Failure> {
        self.terminal_overflow.retain(|s,t|*s!=binding.ticket.session||*t==binding.ticket);
        self.terminal_history.retain(|(session,_),r|*session!=binding.ticket.session||r.binding.ticket==binding.ticket);
        self.catalog_receipts.retain(|session,(id,_)|self.states.get(session).and_then(|s|s.pending.as_ref()).is_some_and(|p|p.id==*id));
        self.catalog_wait.retain(|session,v|self.states.get(session)
            .and_then(|s|s.pending.as_ref()).is_some_and(|p|p.id==v.id));
        self.reusable.retain(|_,(_,at,_,proof)|at.elapsed()<RESULT_TTL&&proof.valid());
        let session = binding.ticket.session;
        if session == 0 {
            return Err(Failure::product(Stage::Session, None, "统计需要有效的目录会话"));
        }
        if self
            .states
            .get(&session)
            .is_some_and(|state| state.binding == binding)
        {
            return Ok(());
        }
        if !self.states.contains_key(&session) && self.states.len() >= SESSION_LIMIT {
            return Err(Failure::product(Stage::Session, None, "已达到可同时统计的目录会话数量限制"));
        }
        if let Some(state) = self.states.get_mut(&session).filter(|state| state.binding.revision == binding.revision) {
            // The actor's content epoch is independent of view generations.
            // Retire request ownership, not an unchanged directory's totals.
            if self.reuse_pass.as_ref().is_some_and(|p|p.binding.ticket.session==session) {self.reuse_pass=None;}
            // A sort/tree-view ticket change is not an explicit user Cancel.
            // Retire this obsolete reply and let the current pass requeue its row.
            if let Some(pending)=state.pending.take() {pending.cancel.cancel();}
            state.binding = binding;
            state.snapshot = Snapshot::Idle;
            return Ok(());
        }
        // A changed content epoch retires request ownership, not the presentation
        // history of identity-matching rows. Unrelated native-proven totals remain
        // fresh; all other old values are presentation-only until remeasured.
        let (last_complete,completed,continuity)=if let Some(mut old)=self.states.remove(&session) {
            cancel_pending(&mut old);
            old.completed.retain(|k,(_,at,m)|m.status==Status::Complete && at.elapsed()<RESULT_TTL
                && old.continuity.get(k).is_some_and(CacheProof::valid));
            old.continuity.retain(|k,_|old.completed.contains_key(k));
            (old.last_complete,old.completed,old.continuity)
        } else {(BTreeMap::new(),BTreeMap::new(),BTreeMap::new())};
        if self.reuse_pass.as_ref().is_some_and(|p|p.binding.ticket.session==session) {self.reuse_pass=None;}
        self.states.insert(
            session,
            State {
                binding,
                pending: None,
                snapshot: Snapshot::Idle,
                completed,
                continuity,
                last_complete,
            },
        );
        Ok(())
    }
    pub fn begin(
        &mut self,
        binding: Binding,
        mode: Mode,
        directories: Vec<LocatedFile>,
        limits: Limits,
    ) -> Result<u64, Failure> {
        for file in &directories{self.reset_terminal_target(binding.ticket.session,file);}
        self.begin_excluded(binding,mode,directories,limits,Vec::new(),None)
    }
    /// Manual request provenance; coverage remains exact per measured target.
    pub fn begin_in_root(&mut self,binding:Binding,mode:Mode,directories:Vec<LocatedFile>,limits:Limits,root:LocatedFile)->Result<u64,Failure>{
        if directories.iter().any(|d|!d.path.starts_with(&root.path)) {return Err(Failure::product(Stage::Identity,None,"统计目标不属于当前目录"));}
        let id=self.begin(binding,mode,directories,limits)?;
        if let Some(p)=self.states.get_mut(&binding.ticket.session).and_then(|s|s.pending.as_mut()){p.manual_root=Some(root);}
        Ok(id)
    }
    /// Presentation binding migration only. The worker response retains its original binding.
    /// Caller supplies current accepted catalog identities; no native IO is performed here.
    pub fn automatic_request_id(&self,binding:Binding)->Option<u64>{self.states.get(&binding.ticket.session).filter(|s|s.binding==binding).and_then(|s|s.pending.as_ref()).filter(|p|p.automatic).map(|p|p.id)}
    pub fn adopt_manual_revision(&mut self,next:Binding,root:&LocatedFile,current_targets:&[LocatedFile])->bool {
        if self.catalog_wait.contains_key(&next.ticket.session){return false;}
        let Some(state)=self.states.get_mut(&next.ticket.session)else{return false;};
        let Some(p)=state.pending.as_mut()else{return false;};
        if next.ticket!=state.binding.ticket || next.revision<=state.binding.revision
            || p.accepted_binding!=state.binding || p.manual_root.as_ref()!=Some(root)
            || p.directories.iter().any(|d|!current_targets.contains(d))
            || (!p.cancel.is_cancelled() && p.proofs.as_ref().is_none_or(|proofs|p.directories.iter().any(|d|proofs.get(d).is_none()))) {return false;}
        // Retain unrelated completed totals only with their own still-valid proof.
        state.completed.retain(|k,(_,at,m)|m.status==Status::Complete&&at.elapsed()<RESULT_TTL&&state.continuity.get(k).is_some_and(CacheProof::valid));
        state.continuity.retain(|k,_|state.completed.contains_key(k));
        state.binding=next;p.accepted_binding=next;true
    }
    /// Preserve only an already-authorized manual read across a same-root metadata epoch.
    /// This is not proof adoption: any unproven interval permanently downgrades this reply.
    pub fn retain_manual_pending_revision(&mut self,next:Binding,root:&LocatedFile,current_targets:&[LocatedFile])->bool {
        let Some(s)=self.states.get_mut(&next.ticket.session)else{return false};
        let Some(p)=s.pending.as_mut()else{return false};
        if p.automatic || next.ticket!=s.binding.ticket || next.revision<=s.binding.revision
            || p.accepted_binding!=s.binding || p.manual_root.as_ref()!=Some(root)
            || p.directories.is_empty() || p.directories.iter().any(|d|!d.path.starts_with(&root.path)||!current_targets.contains(d)) {return false;}
        // A queued target still registering its native watch has not read any
        // contents. Do not permanently mark that pre-read interval as a gap.
        // Failed/lost coverage after registration remains a terminal downgrade;
        // poll also requires a valid original proof on the final response.
        if p.proofs.as_ref().is_none_or(|proofs|p.directories.iter().any(|d|proofs.unproven_started(d))) {
            self.manual_unproven_revision.insert(next.ticket.session,p.id);
        }
        s.completed.retain(|k,(_,at,m)|m.status==Status::Complete&&at.elapsed()<RESULT_TTL&&s.continuity.get(k).is_some_and(CacheProof::valid));
        s.continuity.retain(|k,_|s.completed.contains_key(k));
        s.binding=next;p.accepted_binding=next;true
    }
    pub fn manual_request_adopted(&self,original:Binding,current:Binding,id:u64)->bool {
        original.ticket==current.ticket && self.states.get(&current.ticket.session).filter(|s|s.binding==current)
            .and_then(|s|s.pending.as_ref()).is_some_and(|p|p.id==id&&p.binding.ticket==original.ticket&&p.accepted_binding==current&&p.manual_root.is_some())
    }
    pub fn begin_automatic(&mut self, binding: Binding, directory: LocatedFile, root:LocatedFile, limits: Limits) -> Result<u64,Failure> {
        if directory.path == root.path || !directory.path.starts_with(&root.path) {
            return Err(Failure::product(Stage::Identity, Some(&directory.path), "Folder-size target is outside the current directory"));
        }
        let coverage = (directory.path.parent() == Some(root.path.as_path())).then(|| root.clone());
        let excluded=crate::preview_folder_size::protected_paths(&directory);
        let id=self.begin_excluded(binding,Mode::Single,vec![directory],limits,excluded,coverage)?;
        if let Some(p)=self.states.get_mut(&binding.ticket.session).and_then(|s|s.pending.as_mut()){p.manual_root=Some(root);p.automatic=true;}
        Ok(id)
    }
    fn begin_excluded(&mut self, binding: Binding, mode: Mode, directories: Vec<LocatedFile>, limits: Limits,
        excluded: Vec<std::path::PathBuf>, coverage:Option<LocatedFile>) -> Result<u64,Failure> {
        self.synchronize(binding)?;
        if self.cancellation_requested(binding){return Err(Failure::product(Stage::Worker,None,"统计正在停止，请等待读取返回"));}
        self.catalog_wait.remove(&binding.ticket.session);
        self.catalog_receipts.remove(&binding.ticket.session);
        self.manual_unproven_revision.remove(&binding.ticket.session);
        let id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| Failure::product(Stage::Request, None, "统计请求编号已耗尽"))?;
        let cancel = Cancel::default();
        let request = Request {
            id,
            binding,
            mode,
            directories: directories.clone(),
            limits,
            cancel: cancel.clone(),
        };
        let client=Client::shared()?;
        let (reply,proofs)=client.submit_cached_with_coverage(request,excluded,coverage)?;
        let state = self.states.get_mut(&binding.ticket.session).unwrap();
        cancel_pending(state);
        state.pending = Some(Pending {
            proofs: Some(proofs),
            id,
            binding,
            accepted_binding: binding,
            manual_root: None,
            automatic: false,
            directories: directories.clone(),
            cancel,
            reply,
        });
        state.snapshot = Snapshot::Measuring { id, directories };
        self.next_id = id;
        Ok(id)
    }
    pub fn poll(&mut self, binding: Binding) -> Result<bool, Failure> {
        self.synchronize(binding)?;
        let state = self.states.get_mut(&binding.ticket.session).unwrap();
        let mut denied=self.catalog_receipts.get(&binding.ticket.session).is_some_and(|(id,r)|{
            state.pending.as_ref().filter(|p|p.id==*id).is_some_and(|p|p.manual_root.as_ref()
                .zip(p.directories.first()).is_none_or(|(root,target)|!r.matches(p.binding,binding,p.id,root,target)))
        });
        let manual_unproven=state.pending.as_ref().is_some_and(|p|self.manual_unproven_revision.get(&binding.ticket.session)==Some(&p.id));
        if denied {if let Some(p)=state.pending.as_ref(){p.cancel.cancel();}}
        if let Some(wait)=self.catalog_wait.get_mut(&binding.ticket.session){
            if let Some(p)=state.pending.as_mut().filter(|p|p.id==wait.id){
                if wait.started.elapsed()>Duration::from_secs(2){wait.rejected=true;p.cancel.cancel();}
                if !wait.rejected && !p.cancel.is_cancelled(){return Ok(false);}
                denied=true;wait.rejected=true;p.accepted_binding=binding;
            }else{self.catalog_wait.remove(&binding.ticket.session);}
        }
        let Some(pending) = state.pending.as_ref() else {
            return Ok(false);
        };
        match pending.reply.try_recv() {
            Err(TryRecvError::Empty) => Ok(false),
            Err(TryRecvError::Disconnected) => {
                let error=Failure::product(Stage::Worker, None, "统计工作线程已停止");
                fail_pending(state,&error);
                state.snapshot = Snapshot::Failed(error);
                Ok(true)
            }
            Ok(mut response) => {
                if response.id != pending.id
                    || response.binding != pending.binding
                    || pending.accepted_binding != state.binding
                    || response.measurements.len() != pending.directories.len()
                    || response
                        .measurements
                        .iter()
                        .zip(&pending.directories)
                        .any(|(value, directory)| &value.directory != directory)
                {
                    let error=Failure::product(Stage::Response, None, "统计结果与请求的目录身份或会话不匹配");
                    fail_pending(state,&error);
                    state.snapshot = Snapshot::Failed(error);
                } else {
                    let proofs=pending.proofs.clone();
                    let rebound = pending.binding != pending.accepted_binding;
                    let terminal_root=pending.manual_root.clone();let terminal_automatic=pending.automatic;
                    for value in &mut response.measurements {
                        let proof = proofs.as_ref().and_then(|proofs| proofs.get(&value.directory));
                        if value.status == Status::Complete {
                            if terminal_automatic && !denied && !manual_unproven && proof.is_none()
                                && proofs.as_ref().is_some_and(|proofs| proofs.invalidated(&value.directory))
                            {
                                // A native change crossed this read. The automatic pump retries
                                // this exact request with its existing bounded interruption budget.
                                value.status = Status::Cancelled;
                            } else if denied || manual_unproven || (rebound && proof.is_none()) {
                                value.status = Status::Partial;
                                value.issues = value.issues.saturating_add(1);
                                value.problems.push(Failure::product(Stage::Response,None,"统计期间目标监视已变化，本次结果待重新核验"));
                            }
                        }
                        if let Some(root)=terminal_root.as_ref(){Self::terminal_observed(&mut self.terminal_history,&mut self.terminal_overflow,terminal_automatic,binding,root,value);}
                        store(state, response.id, value.clone());
                        if let Some(proof)=proof.filter(|_|value.status==Status::Complete) {
                            state.continuity.insert(key(&value.directory),proof.clone());
                            if self.reusable.len()>=128&&!self.reusable.contains_key(&key(&value.directory)) {
                                if let Some(oldest)=self.reusable.iter().min_by_key(|(_,(_,at,_,_))|*at).map(|(k,_)|k.clone()){self.reusable.remove(&oldest);}
                            }
                            self.reusable.insert(key(&value.directory),(response.id,Instant::now(),value.clone(),proof));
                        }
                    }
                    self.manual_unproven_revision.remove(&binding.ticket.session);
                    self.catalog_receipts.remove(&binding.ticket.session);
                    self.catalog_wait.remove(&binding.ticket.session);
                    state.pending = None;
                    state.snapshot = Snapshot::Ready {
                        id: response.id,
                        measurements: response.measurements,
                    };
                }
                Ok(true)
            }
        }
    }
    pub fn snapshot(&self, binding: Binding) -> Option<&Snapshot> {
        self.states
            .get(&binding.ticket.session)
            .filter(|state| state.binding == binding)
            .map(|state| &state.snapshot)
    }
    /// A cached result remains visible while another folder (or this one) refreshes.
    pub fn measurement(&self, binding: Binding, file: &LocatedFile) -> Option<&Measurement> {
        self.measurement_at(binding,file,Instant::now())
    }
    fn measurement_at(&self, binding: Binding, file: &LocatedFile, now: Instant) -> Option<&Measurement> {
        let state = self.states.get(&binding.ticket.session).filter(|s| s.binding == binding)?;
        if let Some((_,at,value))=state.completed.get(&key(file)) {
            // A failed/partial/cancelled measurement is a terminal, not a cache miss.
            // Keep it visible until explicit retry or a new directory content binding.
            // Otherwise busy hidden/system trees can turn proof invalidation into a retry loop.
            return ((value.status!=Status::Complete || (now.saturating_duration_since(*at)<RESULT_TTL
                &&state.continuity.get(&key(file)).is_none_or(|p|p.valid_at(now))))
                &&value.directory==*file).then_some(value);
        }
        self.reusable.get(&key(file)).filter(|(_,at,m,proof)|now.saturating_duration_since(*at)<RESULT_TTL&&proof.valid_at(now)&&m.directory==*file).map(|(_,_,m,_)|m)
    }
    /// Stable display fallback. `stale` identifies last-known values for details UI.
    /// Freshness, ordering and rescan use measurement()/ordering_values().
    pub fn display_measurement(&self,binding:Binding,file:&LocatedFile)->Option<(&Measurement,bool)> {
        if let Some(value)=self.measurement(binding,file) {return Some((value,false));}
        // Paint can observe the actor epoch before the view consumer synchronizes.
        // An unrelated sibling edit does not invalidate a target's own native
        // continuity proof. This branch is presentation-only, never sort authority.
        if let Some(state)=self.states.get(&binding.ticket.session)
            .filter(|s|s.binding.ticket==binding.ticket && s.binding.revision<=binding.revision) {
            if let Some((_,at,value))=state.completed.get(&key(file)) {
                // A later partial/failure/cancellation supersedes old exact history.
                if value.directory==*file && value.status!=Status::Complete {return Some((value,true));}
                if value.status==Status::Complete && value.directory==*file
                    && at.elapsed()<RESULT_TTL
                    && state.continuity.get(&key(file)).is_some_and(CacheProof::valid) {
                    return Some((value,false));
                }
            }
        }
        if let Some(value)=self.terminal_display(binding,file){return Some((value,true));}
        // Rendering can observe an accepted newer view before the async pump
        // synchronizes. Keep its identity-matching history visible, but never let
        // an older callback read the newer session's presentation state.
        self.states.get(&binding.ticket.session).filter(|s|
            s.binding.ticket.lane==binding.ticket.lane &&
            (binding.ticket.generation>s.binding.ticket.generation ||
             (binding.ticket.generation==s.binding.ticket.generation && binding.revision>=s.binding.revision)))?
            .last_complete.get(&key(file)).filter(|(_,m)|m.directory==*file)
            .map(|(_,m)|(m,true))
    }
    /// Ordering consumes only producer-held native continuity evidence. Results
    /// lacking a proof stay displayable but never masquerade as exact sort bytes.
    pub fn ordering_values(&self,binding:Binding,root:&LocatedFile)->Vec<fm_directory::folder_size_order::Value> {
        let Some(state)=self.states.get(&binding.ticket.session).filter(|s|s.binding==binding)else{return Vec::new();};
        let mut found=BTreeMap::new();
        for (k,(_,at,m,proof)) in &self.reusable {
            if m.directory.path==root.path || !m.directory.path.starts_with(&root.path){continue;}
            if let Some(value)=fm_directory::folder_size_order::Value::from_measurement(m,proof.clone(),*at+RESULT_TTL){found.insert(k.clone(),value);}
        }
        for (k,(_,at,m)) in &state.completed {
            if m.directory.path==root.path || !m.directory.path.starts_with(&root.path){continue;}
            // A newer local Partial/Cancelled/failed result supersedes reuse.
            found.remove(k);
            if let Some(proof)=state.continuity.get(k) {
                if let Some(value)=fm_directory::folder_size_order::Value::from_measurement(m,proof.clone(),*at+RESULT_TTL){found.insert(k.clone(),value);}
            }
        }
        found.into_values().take(fm_directory::folder_size_order::LIMIT).collect()
    }
    pub fn measurements(&self, binding: Binding) -> Vec<&Measurement> {
        let Some(state)=self.states.get(&binding.ticket.session).filter(|s|s.binding==binding)else{return vec![];};
        let files=state.completed.values().map(|(_,_,m)|&m.directory).chain(self.reusable.values().map(|(_,_,m,_)|&m.directory));
        let mut found=BTreeMap::new();
        for file in files {if let Some(m)=self.measurement(binding,file){found.insert(key(file),m);}}
        found.into_values().collect()
    }
    /// Bind a reused automatic row to this session's existing expiry/retirement
    /// path. Preserve both the original completion time and native proof birth.
    /// Merely reading a row, or an existing local/manual terminal, is unchanged.
    pub fn retain_reusable(&mut self, binding: Binding, file: &LocatedFile) -> bool {
        let key=key(file);
        let Some((id,at,value,proof))=self.reusable.get(&key)
            .filter(|(_,at,m,p)|at.elapsed()<RESULT_TTL && p.valid() && m.directory==*file).cloned() else {return false;};
        let Some(state)=self.states.get_mut(&binding.ticket.session).filter(|s|s.binding==binding) else {return false;};
        if state.completed.contains_key(&key) {return false;}
        store_at(state,id,at,value);
        state.continuity.insert(key,proof);
        true
    }
    /// Called only after the host's current binding/nonce gate for a real actor
    /// candidate. A competing pass replaces this optimization, never its safety.
    /// Original result time and shared proof are preserved; nothing renews TTL.
    pub fn prepare_reuse_pass(&mut self, binding: Binding, nonce: u64, root: &LocatedFile) {
        if !self.states.get(&binding.ticket.session).is_some_and(|s|s.binding==binding) {return;}
        let owns=self.reuse_pass.as_ref().is_some_and(|p|p.binding==binding&&p.nonce==nonce&&p.root==*root);
        if !owns {
            // Drop the previous allocation before cloning: total extra retained
            // entries cannot transiently grow to 256 when ownership changes.
            self.reuse_pass=None;
            let entries=self.reusable.iter().filter(|(_,(_,at,m,p))|
                m.directory.path.parent()==Some(root.path.as_path())
                && at.elapsed()<RESULT_TTL && p.valid())
                .take(REUSE_PASS_LIMIT).map(|(k,v)|(k.clone(),v.clone())).collect();
            self.reuse_pass=Some(ReusePass{binding,nonce,root:root.clone(),entries});
        }
    }
    pub fn pass_measurement(&self,binding:Binding,nonce:u64,root:&LocatedFile,file:&LocatedFile)->Option<&Measurement> {
        if !self.states.get(&binding.ticket.session).is_some_and(|s|s.binding==binding)
            || file.path.parent()!=Some(root.path.as_path()) {return None;}
        self.reuse_pass.as_ref().filter(|p|p.binding==binding&&p.nonce==nonce&&p.root==*root)?
            .entries.get(&key(file)).filter(|(_,at,m,p)|at.elapsed()<RESULT_TTL&&p.valid()&&m.directory==*file)
            .map(|(_,_,m,_)|m)
    }
    pub fn retain_pass_reusable(&mut self,binding:Binding,nonce:u64,root:&LocatedFile,file:&LocatedFile)->bool {
        if self.pass_measurement(binding,nonce,root,file).is_none() {return false;}
        let k=key(file);
        // Keep local manual/failed/cancelled terminals and pending ownership intact.
        if self.states[&binding.ticket.session].completed.contains_key(&k) {return false;}
        let Some((id,at,value,proof))=self.reuse_pass.as_mut().unwrap().entries.remove(&k)
            .filter(|(_,at,m,p)|at.elapsed()<RESULT_TTL&&p.valid()&&m.directory==*file)
            else{return false;};
        let state=self.states.get_mut(&binding.ticket.session).unwrap();
        store_at(state,id,at,value);
        state.continuity.insert(k,proof);
        true
    }
    pub fn finish_reuse_pass(&mut self,binding:Binding,nonce:u64) {
        if self.reuse_pass.as_ref().is_some_and(|p|p.binding==binding&&p.nonce==nonce) {
            self.reuse_pass=None;
        }
    }
    /// Handle only the just-issued ordinary singleton. A card observing an old/list
    /// job never receives this capability, and cannot cancel another consumer's work.
    pub fn property_owned_cancel(&self,binding:Binding,file:&LocatedFile)->Option<Cancel>{
        let s=self.states.get(&binding.ticket.session).filter(|s|s.binding==binding)?;
        let p=s.pending.as_ref().filter(|p|!p.automatic&&p.accepted_binding==binding&&p.directories.as_slice()==std::slice::from_ref(file))?;
        Some(p.cancel.clone())
    }
    pub fn pending(&self, binding: Binding, file: &LocatedFile) -> bool {
        self.states.get(&binding.ticket.session).filter(|s| s.binding == binding)
            .and_then(|s| s.pending.as_ref()).is_some_and(|p| p.directories.contains(file))
    }
    /// Presentation only: an admitted request remains pending while the actor's
    /// unrelated content epoch advances ahead of UI synchronization. This grants
    /// no dispatch, polling, retention, ordering, or completed-result authority.
    pub fn display_pending(&self, binding: Binding, file: &LocatedFile) -> bool {
        let Some(state)=self.states.get(&binding.ticket.session).filter(|s|
            s.binding.ticket==binding.ticket && s.binding.revision<=binding.revision) else {return false;};
        state.pending.as_ref().is_some_and(|p|p.accepted_binding==state.binding
            && p.directories.contains(file)) && !self.cancellation_requested(state.binding)
    }
    /// True while cancellation has been requested but no real terminal was polled.
    /// This never releases the process-wide worker or read registration.
    pub fn cancellation_requested(&self,binding:Binding)->bool {
        let Some(p)=self.states.get(&binding.ticket.session).filter(|s|s.binding==binding).and_then(|s|s.pending.as_ref())else{return false;};
        if p.cancel.is_cancelled(){return true;}
        #[cfg(windows)] {return Client::shared().ok().and_then(|c|c.cancellation_pending(p.binding,p.id)).is_some();}
        #[cfg(not(windows))] {false}
    }
    pub fn busy(&self, binding: Binding) -> bool {
        self.states.get(&binding.ticket.session).filter(|s| s.binding == binding).is_some_and(|s| s.pending.is_some())
    }
    pub fn next_expiry(&self,binding:Binding)->Option<Duration> {
        self.next_expiry_at(binding,Instant::now())
    }
    /// Clock-explicit form used by the host's single expiry scheduler.
    pub fn next_expiry_at(&self,binding:Binding,now:Instant)->Option<Duration> {
        let state=self.states.get(&binding.ticket.session).filter(|s|s.binding==binding)?;
        let complete=state.completed.iter().filter(|(_,(_,_,m))|m.status==Status::Complete).map(|(key,(_,at,_))| {
            let result=RESULT_TTL.saturating_sub(now.saturating_duration_since(*at));
            state.continuity.get(key).map_or(result,|proof| {
                if !proof.valid_at(now) {Duration::ZERO}
                else {result.min(proof.deadline().saturating_duration_since(now))}
            })
        }).min();
        complete.into_iter().chain(self.terminal_expiry(binding,now)).min()
    }
    pub fn expire(&mut self,binding:Binding)->bool {
        self.expire_at(binding,Instant::now())
    }
    /// Retire at the same sampled clock used for the host wake decision.
    pub fn expire_at(&mut self,binding:Binding,now:Instant)->bool {
        let terminal_due=self.expire_terminals(binding,now);
        let Some(state)=self.states.get_mut(&binding.ticket.session).filter(|s|s.binding==binding)else{return false;};
        let continuity=&state.continuity;
        let expired=state.completed.iter().filter(|(key,(_,at,m))|
            m.status==Status::Complete && (now.saturating_duration_since(*at)>=RESULT_TTL || continuity.get(*key).is_some_and(|p|!p.valid_at(now))))
            .map(|(key,_)|key.clone()).collect::<Vec<_>>();
        for key in &expired {
            state.completed.remove(key);state.continuity.remove(key);
            // Do not let the just-retired reusable result be re-adopted by the
            // next normal automatic pass. A newer valid replacement is preserved.
            if self.reusable.get(key).is_some_and(|(_,at,_,proof)|
                now.saturating_duration_since(*at)>=RESULT_TTL || !proof.valid_at(now)) {self.reusable.remove(key);}
        }
        state.continuity.retain(|key,_|state.completed.contains_key(key));
        terminal_due || !expired.is_empty()
    }
    pub fn expired(&self,binding:Binding,file:&LocatedFile)->bool {
        self.states.get(&binding.ticket.session).filter(|s|s.binding==binding)
            .and_then(|s|s.completed.get(&key(file))).is_some_and(|(_,at,m)|m.status==Status::Complete&&at.elapsed()>=RESULT_TTL)
    }
    pub fn retry_cancelled(&mut self,session:u64) {
        if let Some(state)=self.states.get_mut(&session) {state.completed.retain(|_,(_,_,m)|m.status!=Status::Cancelled);}
    }
    pub fn remember_failure(&mut self, binding: Binding, file: LocatedFile, error: Failure) {
        if let Some(state)=self.states.get_mut(&binding.ticket.session).filter(|s|s.binding==binding) {
            let mut value=cancelled(file);value.status=Status::Failed(error);store(state,self.next_id,value);
        }
    }
    /// Yield an automatic pump's exact request to a file operation, without
    /// publishing a user-cancelled row that would block the pump's resumption.
    /// Other requests, bindings and already-published results remain untouched.
    pub fn pause_request(&mut self, binding: Binding, id: u64) -> bool {
        let Some(state)=self.states.get_mut(&binding.ticket.session) else {return false;};
        if state.binding != binding || state.pending.as_ref().is_none_or(|p|p.accepted_binding!=binding || p.id!=id) {return false;}
        let pending=state.pending.take().unwrap();
        pending.cancel.cancel();
        state.snapshot=Snapshot::Idle;
        true
    }
    /// Only the still-current automatic pump may settle its exact published
    /// native interruption. Explicit cancel withdraws Ready ownership; a manual
    /// replacement or another row/request must never be cleared here.
    /// On retry exhaustion retain the real Cancelled terminal, without an
    /// invalidated continuity proof turning it into another rescan demand.
    pub fn retire_interrupted(&mut self, binding: Binding, id: u64, file: &LocatedFile, retry: bool) -> bool {
        let Some(state)=self.states.get_mut(&binding.ticket.session).filter(|s|s.binding==binding) else {return false;};
        let key=key(file);
        if state.pending.is_some()
            || !matches!(&state.snapshot,Snapshot::Ready{id:current,..} if *current==id)
            || !state.completed.get(&key).is_some_and(|(current,_,m)|*current==id && m.directory==*file && m.status==Status::Cancelled) {return false;}
        state.continuity.remove(&key);
        if retry {state.completed.remove(&key);state.snapshot=Snapshot::Idle;}
        true
    }
    /// A transient absence of an accepted view retires work, not completed rows
    /// and not user intent. In particular it must not publish Cancelled terminals.
    pub fn suspend(&mut self,session:u64) {
        if self.reuse_pass.as_ref().is_some_and(|p|p.binding.ticket.session==session) {self.reuse_pass=None;}
        if let Some(state)=self.states.get_mut(&session) {
            if let Some(pending)=state.pending.take(){pending.cancel.cancel();}
            state.snapshot=Snapshot::Idle;
        }
    }
    pub fn cancel(&mut self, session: u64) {
        if self.reuse_pass.as_ref().is_some_and(|p|p.binding.ticket.session==session) {self.reuse_pass=None;}
        if let Some(state) = self.states.get_mut(&session) {
            // User cancellation is a request, not evidence that native I/O exited.
            // Keep the receiver/proofs and Measuring ownership until real response.
            if let Some(pending)=state.pending.as_ref(){pending.cancel.cancel();}
            else{state.snapshot=Snapshot::Idle;}
        }
    }
    /// Retire an obsolete callback's slot only while it still owns this exact request.
    pub fn close_request(&mut self, binding: Binding, id: u64) -> bool {
        let owns = self.states.get(&binding.ticket.session).is_some_and(|state| {
            state.binding == binding && state.pending.as_ref().is_some_and(|pending| {
                pending.accepted_binding == binding && pending.id == id
            })
        });
        if !owns { return false; }
        self.close(binding.ticket.session);
        true
    }
    pub fn close(&mut self, session: u64) {
        self.manual_unproven_revision.remove(&session);
        self.cancel(session);
        self.states.remove(&session);
    }
    pub fn retain_sessions(&mut self, live: &[u64]) {
        self.manual_unproven_revision.retain(|s,_|live.contains(s));
        let closed = self
            .states
            .keys()
            .copied()
            .filter(|id| !live.contains(id))
            .collect::<Vec<_>>();
        for session in closed {
            self.close(session);
        }
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        for state in self.states.values() {
            if let Some(pending) = &state.pending {
                pending.cancel.cancel();
            }
        }
    }
}

#[cfg(test)]
#[path = "folder_sizes_cache_tests.rs"]
mod cache_tests;

#[cfg(all(test, windows))]
#[path = "folder_sizes_tests.rs"]
mod tests;

#[cfg(all(test, windows))]
mod deadline_tests {
    use super::*;
    fn wait(c:&mut Controller,b:Binding) {
        let end=Instant::now()+Duration::from_secs(5);
        while !c.poll(b).unwrap() {assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(1));}
    }
    #[test]
    fn native_shared_proof_expiry_wakes_before_completed_result_ttl() {
        let base=std::path::PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required")).join("proof-born");
        std::fs::create_dir(&base).unwrap();
        for name in ["A","B"] {std::fs::create_dir(base.join(name)).unwrap();std::fs::write(base.join(name).join("owned.txt"),b"abc").unwrap();}
        let root=fm_platform_windows::locate(&base).unwrap();
        let a=fm_platform_windows::locate(&base.join("A")).unwrap();let b=fm_platform_windows::locate(&base.join("B")).unwrap();
        let binding=Binding{ticket:fm_contracts::Ticket{session:370,lane:fm_contracts::Lane::Directory,generation:1},revision:10};
        let mut c=Controller::default();
        c.begin_automatic(binding,a.clone(),root.clone(),Limits::default()).unwrap();wait(&mut c,binding);
        let proof=c.states[&370].continuity[&key(&a)].clone();assert!(proof.valid(),"native recursive registration required");
        // Reuse the actual older recursive parent registration, not a synthetic proof.
        std::thread::sleep(Duration::from_millis(30));
        c.begin_automatic(binding,b.clone(),root,Limits::default()).unwrap();wait(&mut c,binding);
        assert_eq!(c.states[&370].continuity[&key(&b)].deadline(),proof.deadline());
        assert_eq!(c.measurement(binding,&b).and_then(Measurement::known_bytes),Some(3));
        let now=Instant::now();let due=proof.deadline();
        let result_due=c.states[&370].completed[&key(&b)].1+RESULT_TTL;
        assert!(result_due>due+Duration::from_millis(20));
        let wake=c.next_expiry_at(binding,now).unwrap();
        println!("DEADLINE370 {}",serde_json::json!({"phase":"native-proof-deadline","proof_remaining_ns":due.saturating_duration_since(now).as_nanos(),"wake_ns":wake.as_nanos(),"result_after_proof_ns":result_due.duration_since(due).as_nanos(),"native_valid":proof.valid()}));
        assert!(wake<=due.saturating_duration_since(now),"result can disappear at proof TTL before the scheduled production expiry wake");
        // These are the very same production predicates at a finite future Instant,
        // not an elapsed300s native run, forged validity, or an independent model.
        let before=due-Duration::from_nanos(1);
        assert!(c.measurement_at(binding,&a,before).is_some());assert!(c.measurement_at(binding,&b,before).is_some());
        assert!(!c.expire_at(binding,before));
        assert!(c.measurement_at(binding,&a,due).is_none());assert!(c.measurement_at(binding,&b,due).is_none());
        assert!(c.expire_at(binding,due));assert!(!c.expire_at(binding,due));
        assert_eq!(c.next_expiry_at(binding,due),None);assert_eq!(c.next_id,2,"expiry must not submit native work");
    }
}

#[cfg(all(test,windows))]
#[path = "folder_sizes_reuse_pass_tests.rs"]
mod reuse_pass_tests;

pub use fm_directory::folder_size_order::{Publication as OrderPublication,Value as OrderValue,Receipt as OrderReceipt};

#[cfg(all(test,windows))]
#[path="folder_sizes_terminal_tests.rs"]
mod terminal_tests;

#[cfg(test)]
#[path="folder_sizes_display_tests.rs"]
mod display_tests;

#[cfg(test)]
#[path="folder_sizes_requeue_tests.rs"]
mod requeue_tests;

#[cfg(test)]#[path="folder_sizes_cancel_tests.rs"]mod cancel_terminal_tests;

#[cfg(all(test,windows))]
#[path="folder_sizes_revision_tests.rs"]
mod revision_tests;

#[cfg(all(test,windows))]
#[path="folder_sizes_auto_revision_tests.rs"]
mod auto_revision_tests;





