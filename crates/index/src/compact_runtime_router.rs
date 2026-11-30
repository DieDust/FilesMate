//! Explicit, default-disabled compact enumeration actor. This is a bounded
//! product-contract seam, not a shipped-client replacement or cold-start registry.
//! The existing scanner runs through a freshly narrowed scope, so this route
//! NEVER probes MFT/USN. Known ordinary changes downgrade real EOF to Partial;
//! gaps/cancellation still stop the pass. One follow-up, not live row updating.
use super::*;
use crate::compact_settings_handoff::source::{OwnedParts,RegisteredLifetime,CleanPending,ParkedRegistered,Source as HandoffSource,State as HandoffState};
use crate::capacity_runtime::compact::Limits as DiskLimits;
use crate::compact_contract_adapter::{pushed_plan, CandidatePage, QueryRequest};
use crate::compact_durable_publisher::{Publisher, PushedQueryFailure, Start, MaintenanceStep, MaintenanceFailure};
use crate::compact_persistent_store::{OwnedStore, RecoveryReceipt};
use crate::compact_read_session::{SourceOwner, SourceSession};
use crate::compact_scan_publisher::{Budgets, Mode, Outcome};
use fm_query::{conditions::{Conditions, SearchQuery}, ordering::{SearchSort, SortColumn}};
use std::ffi::OsString;
#[path="compact_notify_convergence.rs"] pub(crate) mod convergence;
#[cfg(test)]
#[path="compact_runtime_diagnostics.rs"] pub(crate) mod diagnostics;
use convergence::{Ingress,Notice,Readiness,Stamp,Retry};

const BACKEND: &str = "Compact ordinary enumeration + notifications";
const REASON: &str = "Enumeration fallback selected explicitly; no MFT/USN or journal continuity. Known ordinary changes allow an exhausted observed Partial; gaps stop the pass. One immediate automatic follow-up, then bounded backoff before another full scan; no live incremental updating. Experimental single-root query subset; no cold-start ownership discovery. Retired generations are reclaimed one bounded transaction per tick before another build; current published/active references remain protected. Free pages are reused, not a promise of file shrinking.";

/// Only creates a never-existing child of an existing, explicitly chosen parent.
/// No database path, marker, or serialized source capability is auto-adopted.
pub struct FreshOptions {
    pub authority: read_scope::ReadBinding,
    pub root: LocatedFile,
    pub cache_parent: PathBuf,
    pub cache_name: OsString,
    pub exclusions: exclusions::Snapshot,
    pub native_notifications: bool,
    pub capacity: crate::capacity_runtime::compact::Capacity,
    pub generation_rows: Option<usize>,
    pub generation_bytes: Option<usize>,
}
impl FreshOptions {
    pub fn new(authority: read_scope::ReadBinding, root: LocatedFile, cache_parent: PathBuf, cache_name: OsString) -> Self {
        Self { authority, root, cache_parent, cache_name, exclusions: Default::default(),
            native_notifications: true, capacity: crate::capacity_runtime::compact::Capacity::Automatic,
            generation_rows: None, generation_bytes: None }
    }
}

#[path="compact_search_session.rs"] mod session_commands;
use session_commands::SelectionState;
#[path="compact_total_binding.rs"] mod total_binding;
use total_binding::TotalBinding;
use crate::compact_durable_publisher::QueryToken;
#[cfg(feature="experimental-compact-hot-display")]
#[path="compact_display_hot.rs"] mod display_hot;
#[cfg(feature="experimental-compact-hot-display")]
#[path="compact_hot_diagnostics.rs"] mod hot_diagnostics;
#[cfg(feature="experimental-compact-hot-display")]
pub use hot_diagnostics::initialize_hot_diagnostics;
#[path="compact_panel_admission.rs"] mod panel_admission;
pub use panel_admission::{SessionCap,RetireAck,RetireError,PreparedReady,PreparedCommitAck};
#[cfg(any(test,feature="experimental-compact-test-hooks"))]
pub use panel_admission::DispatchHold;

#[path="compact_global_page.rs"] mod global_page;
pub use global_page::compare_global_entries;
enum Control { #[cfg(any(test,feature="experimental-compact-test-hooks"))] ParkForRebuildTest(SyncSender<Result<(),String>>), GlobalPage{ticket:Ticket,revision:u64,start:usize}, CommitPrepared(panel_admission::Commit), #[cfg(test)] BeforeReplyEmit(panel_admission::Hold), #[cfg(any(test,feature="experimental-compact-test-hooks"))] Hold(panel_admission::Hold), #[cfg(any(test,feature="experimental-compact-test-hooks"))] PanelEpoch(Ticket,SyncSender<Option<u64>>), Command(Command), CloseNormal(SyncSender<Result<(),String>>), CloseForRebuild(SyncSender<Result<(),String>>), #[cfg(test)] BeforeClose(Box<dyn FnOnce()+Send>) }
enum Input {
    Prepare(panel_admission::Prepare),
    Admitted(panel_admission::Envelope),
    #[cfg(any(test,feature="experimental-compact-test-hooks"))] Barrier(SyncSender<()>),
    Command(Command),
    #[cfg(test)] Event(Scan),
    #[cfg(test)] BeforePublish(Box<dyn FnOnce() + Send>),
}
/// A separate opt-in client deliberately holds NO cloned source ReadScope.
/// Unsupported commands fail synchronously, never accidentally reach the wide DB.
pub struct Client {
    tx: SyncSender<Input>,
    scoped:bool,
    admissions:Arc<panel_admission::Admissions>,
    retire:SyncSender<panel_admission::Retirement>,
    control: SyncSender<Control>,
    notifications: SyncSender<notify::Result<notify::Event>>,
    notification_loss: Arc<AtomicBool>, ingress:Arc<Ingress>,
    registered_cancel:Option<Cancel>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Client {
    #[cfg(any(test,feature="experimental-compact-test-hooks"))]
    pub fn test_park_after_exhausted_followup(&self)->Result<Receiver<Result<(),String>>,String>{
        let(tx,rx)=mpsc::sync_channel(1);self.control.try_send(Control::ParkForRebuildTest(tx)).map_err(error)?;Ok(rx)
    }

    pub fn global_page(&self,ticket:Ticket,revision:u64,start:usize)->Result<(),String>{
        if ticket.session < (1u64<<63){return Err("Global ordinal query requires an internal child session".into());}
        self.control.try_send(Control::GlobalPage{ticket,revision,start}).map_err(error)
    }
    /// Caller polls the settings handoff without blocking UI/control work first.
    /// Confirmed Ready is storage ownership, never evidence of a Complete scan.
    /// Build cache_parent/cache_name from Source::ready_cache_path(), not a
    /// guessed registry child; exact matching is checked again before transfer use.
    pub fn start_registered(options: FreshOptions, source: &mut crate::compact_settings_handoff::source::Source) -> Result<Self,String> {
        let parts=source.take_ready()?;
        Self::start_inner(options,Some(parts),false,#[cfg(test)] None)
    }
    pub fn start_registered_scoped(options:FreshOptions,source:&mut crate::compact_settings_handoff::source::Source)->Result<Self,String>{
        Self::start_inner(options,Some(source.take_ready()?),true,#[cfg(test)] None)
    }
    pub fn start_fresh_scoped(options:FreshOptions)->Result<Self,String>{Self::start_inner(options,None,true,#[cfg(test)] None)}
    /// Explicit replacement may retire an already closed Dirty owner, but must
    /// never reinterpret a native close failure as a successful retirement.
    pub fn close_for_rebuild(&self)->Result<Receiver<Result<(),String>>,String>{
        let(tx,rx)=mpsc::sync_channel(1);self.control.try_send(Control::CloseForRebuild(tx)).map_err(error)?;Ok(rx)
    }
    pub fn close_normal(&self)->Result<Receiver<Result<(),String>>,String>{
        let(tx,rx)=mpsc::sync_channel(1);self.control.try_send(Control::CloseNormal(tx)).map_err(error)?;Ok(rx)
    }
    pub fn start_fresh(options: FreshOptions) -> Result<Self, String> {
        Self::start(options, #[cfg(test)] None)
    }
    fn start(options: FreshOptions, #[cfg(test)] gate: Option<Arc<AtomicBool>>) -> Result<Self, String> {
        Self::start_inner(options,None,false,#[cfg(test)] gate)
    }
    fn start_inner(options:FreshOptions, parts:Option<OwnedParts>, scoped:bool, #[cfg(test)] gate:Option<Arc<AtomicBool>>)->Result<Self,String>{
        let registered_cancel=parts.as_ref().map(|p|p.lifetime.stable_cancel());
        let (tx, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let (control, controls) = mpsc::sync_channel(RESPONSE_QUEUE);
        let (retire, retirements)=mpsc::sync_channel(32);
        let admissions=Arc::new(panel_admission::Admissions::default());
        let (ready, result) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false)); let shutdown = stop.clone();
        let worker = thread::Builder::new().name("fm-compact-enumeration".into()).spawn(move || {
            match Actor::open_inner(options, parts, #[cfg(test)] gate) {
                Ok(mut actor) => {
                    let ready_value = (actor.watch_tx.clone(), actor.overflow.clone(),actor.ingress.clone());
                    if ready.send(Ok(ready_value)).is_ok() { actor.run_with_retirement(rx, controls, retirements, shutdown); }
                },
                Err(e) => { let _ = ready.send(Err(e)); },
            }
        }).map_err(error)?;
        match result.recv().map_err(error)? {
            Ok((notifications, notification_loss,ingress)) => Ok(Self { tx, scoped, admissions, retire, control, notifications, notification_loss, ingress,registered_cancel,stop, worker: Some(worker) }),
            Err(e) => { let _ = worker.join(); Err(e) },
        }
    }
    pub fn send(&self, command: Command) -> Result<(), String> {
        if self.scoped && matches!(&command,Command::Search{..}|Command::Directory(_)|Command::Resume{..}|Command::ResumeIfRootMatches{..}){return Err("Scoped compact panel requires SessionCap".into())}
        if self.scoped && matches!(&command,Command::ReleaseReadPause{resume,..} if !resume.is_empty()){return Err("Scoped compact pause release cannot resume bare panel tickets".into())}
        let supported = matches!(&command,
            Command::Search { .. } | Command::Changed(_) | Command::NotificationGap | Command::Invalidate
            | Command::Resume { .. } | Command::ResumeIfRootMatches { .. } | Command::ReleaseReadPause { .. }
            | Command::Manage { action: management::Action::Inspect | management::Action::Rebuild(_) | management::Action::CancelBuild(_), .. }
            | Command::Directory(DirectoryCommand::Page { .. } | DirectoryCommand::Close(_)
                | DirectoryCommand::Options { .. } | DirectoryCommand::Refresh { .. }
                | DirectoryCommand::Select { .. } | DirectoryCommand::Anchor { .. }
                | DirectoryCommand::Capture { .. } | DirectoryCommand::CaptureSelection { .. }
                | DirectoryCommand::Details { .. } | DirectoryCommand::CaptureMemory { .. } | DirectoryCommand::RestoreSelectionMemory { .. } | DirectoryCommand::RestoreMemory { .. }));
        if !supported { return Err("Unsupported compact actor command: registration, relocation, tags, global/program catalog and policy mutation are not integrated".into()); }
        // Publish invalidation before a bounded control send; a terminal cannot
        // mistake an already submitted Changed/gap for a quiet ingress window.
        match &command {
            Command::Changed(paths)=>self.ingress.changed_paths(paths),
            Command::NotificationGap|Command::Invalidate=>self.ingress.record(Notice::Hard),
            _=>{},
        }
        if matches!(&command, Command::ReleaseReadPause { .. } | Command::Manage { .. }
            | Command::Resume { .. } | Command::ResumeIfRootMatches { .. } | Command::Changed(_)
            | Command::NotificationGap | Command::Invalidate
            | Command::Directory(DirectoryCommand::Close(_) | DirectoryCommand::Refresh { .. })) {
            return self.control.try_send(Control::Command(command)).map_err(error);
        }
        self.tx.try_send(Input::Command(command)).map_err(error)
    }
    /// Feed an existing notification transport. Errors, rescan flags and oversize
    /// events are continuity loss, never evidence for a successful empty result.
    pub fn notification(&self, event: notify::Result<notify::Event>) -> Result<(), String> {
        self.ingress.observe(&event,false);
        self.notifications.try_send(event).map_err(|e| {
            self.ingress.record(Notice::Hard);
            self.notification_loss.store(true, Ordering::Release); error(e)
        })
    }
}
impl Drop for Client {
    fn drop(&mut self) { if let Some(cancel)=&self.registered_cancel{cancel.cancel();} self.stop.store(true, Ordering::Release); if let Some(worker) = self.worker.take() { let _ = worker.join(); } }
}

enum Released { Fresh(RecoveryReceipt), FreshSelection(RecoveryReceipt,crate::compact_durable_publisher::LiveSelection), RegisteredSelection(ParkedRegistered,Option<crate::compact_durable_publisher::LiveSelection>), Clean(CleanPending), Dirty }
struct Source {
    publisher: Publisher,
    watcher: Option<WatchManager>,
    cache_guard: ReadGuard,
    registered:Option<RegisteredLifetime>,
    normal_close:Arc<AtomicBool>,
    restart_after_close:bool,
    monitor_ready: bool,
}
impl SourceOwner for Source {
    // Receipt is inert in-memory provenance, not an owner.lock/path discovery.
    type Retained = Result<Released, String>;
    fn revoke_source(&mut self) {
        self.publisher.revoke_display_grant();
        if !self.publisher.closed() { self.publisher.cancel_current(); }
        // WatchManager's native worker holds its own ReadInterlock lease until
        // unwatch + Configure ACK. Dropping it requests that close barrier.
        self.watcher.take();
    }
    fn release_source(self) -> Self::Retained {
        let Source { publisher, watcher, cache_guard, registered, normal_close, restart_after_close, .. } = self; drop(watcher);
        // Close CACHE pins too: even a sibling cache pins common ancestors.
        if let Some(lifetime)=registered {
            let closed=publisher.closed();
            let result=if normal_close.load(Ordering::Acquire)&&!closed&&!lifetime.is_cancelled(){lifetime.close_clean(publisher.into_store()).map(Released::Clean)}
            else if !normal_close.load(Ordering::Acquire)&&!closed&&(lifetime.operation_paused()||restart_after_close){
                publisher.close_with_live_selection().and_then(|(receipt,selection)|lifetime.park_after_close(receipt).map(|parked|Released::RegisteredSelection(parked,selection)))
            }else{lifetime.release_dirty(publisher.into_store());Ok(Released::Dirty)};
            drop(cache_guard);return result;
        }
        let receipt = if publisher.closed() {
            let message = match publisher.state() { LoadState::Failed(message) => message.clone(), _ => "Compact owner stopped".into() };
            // Native close/drop only after terminal failure: no checkpoint,
            // generation finish, clean receipt or automatic recovery authority.
            drop(publisher.into_store()); Err(message)
        } else { publisher.close_with_live_selection() };
        drop(cache_guard); // All cache handles have closed, even on failure.
        receipt.map(|(receipt,selection)|match selection{Some(selection)=>Released::FreshSelection(receipt,selection),None=>Released::Fresh(receipt)})
    }
}
struct SearchPanel {
    admission_epoch:Option<u64>,
    _admission_guard:Option<Arc<panel_admission::Admission>>,
    total_binding:Option<TotalBinding>, token: Option<QueryToken>, selection: SelectionState, options: ViewOptions, restore:Option<(Ticket,u64,ViewMemory)>,
    ticket: Ticket, query_generation: u64, request: QueryRequest, cancel: Cancel,
    reply: SyncSender<DirectoryUpdate>, revision: u64, total: usize,
    // Status is not a response to a Page command. Keep the latest View and the
    // first undelivered query failure per live panel, independently of control
    // traffic. Page/command Error responses retain their original FIFO below.
    pending_view: Option<ViewSummary>, pending_error: Option<String>,
    #[cfg(feature="experimental-compact-hot-display")] pending_view_fence:Option<display_hot::OutputFence>,
}
#[derive(Debug)]
enum QueryFailure { Paused, Failure(String) }
const NORMAL_PENDING_HIGH_WATER: usize = 64;
struct Actor {
    #[cfg(test)] before_close:Option<Box<dyn FnOnce()+Send>>,
    normal_close_intent:Arc<AtomicBool>,
    closing:Option<SyncSender<Result<(),String>>>, clean_pending:Option<CleanPending>, registered:bool,
    root: LocatedFile, cache: PathBuf, policy: Vec<u8>, exclusions: Arc<exclusions::Compiled>,
    budgets: Budgets, disk: DiskLimits, session: SourceSession<Source>,
    closed_selections:std::collections::BTreeSet<u64>,registered_root_cancel:Option<Cancel>,registered_parked:Option<ParkedRegistered>,registered_resuming:Option<HandoffSource>,
    receipt: Option<RecoveryReceipt>, live_selection:Option<crate::compact_durable_publisher::LiveSelection>, epoch: i64, state: LoadState, issues: usize, published_entries: usize, scan_progress: Option<management::ScanProgress>,last_stop_class:&'static str,
    ingress:Arc<Ingress>, build_stamp:Stamp, seen_gap:u64, seen_change:u64, build_watch:Option<u64>,
    scan_active:bool, change_seen:bool, retry:Retry,
    requested: Option<Start>, rescan_after: Instant, build_paused: bool, stopped: bool, dirty: bool,
    retired_dirty:bool,
    #[cfg(any(test,feature="experimental-compact-test-hooks"))] test_park_reply:Option<(SyncSender<Result<(),String>>,Instant)>,
    last_storage_bytes:Option<u64>,
    maintenance_ready: bool, maintenance_after: Instant, maintenance_notice: Option<String>,
    #[cfg(test)] maintenance_steps: Vec<filesmate_compact_index_slice::durable::reclaim::Progress>,
    prepared_panels:HashMap<u64,panel_admission::Prepared>,
    panels: HashMap<u64, SearchPanel>, pending: panel_admission::Pending, retired_replies:VecDeque<panel_admission::RetiredReply>,
    notify: bool, watch_tx: SyncSender<notify::Result<notify::Event>>,
    watch_rx: Receiver<notify::Result<notify::Event>>, overflow: Arc<AtomicBool>,
    #[cfg(test)] gate: Option<Arc<AtomicBool>>,
    #[cfg(test)] monitor_test: Option<bool>,
    #[cfg(test)] before_query_return: Option<Box<dyn FnOnce()>>,
    #[cfg(test)] query_cancel_probe: Option<Arc<dyn Fn() + Send + Sync>>,
}
fn make_source(store: OwnedStore, cache_guard: ReadGuard, scope: ReadScope, root: Entry,
    exclusions: Arc<exclusions::Compiled>, budgets: Budgets, notify: bool,
    events: SyncSender<notify::Result<notify::Event>>, overflow: Arc<AtomicBool>, ingress:Arc<Ingress>) -> Result<Source, String> {
    let cache = store.path().to_path_buf();
    let publisher = Publisher::new(store, 1, scope, root.clone(), exclusions, budgets)?;
    let mut watcher = if notify { WatchManager::start_with_coalesced_cache_observer(events, overflow, Some(cache),Arc::new(move|event,loss|ingress.observe(event,loss))) } else { None };
    if let Some(w) = &mut watcher { w.watch(&root.file.path, RecursiveMode::Recursive)?; }
    Ok(Source { publisher, watcher, cache_guard, registered:None, normal_close:Arc::new(AtomicBool::new(false)), restart_after_close:false, monitor_ready: false })
}
impl Actor {
    fn backend(&self) -> &'static str {
        if self.notify { BACKEND } else { "Compact ordinary enumeration (explicit notifications/manual refresh)" }
    }
    fn monitor_lost(&mut self) -> bool {
        if !self.notify { return false; }
        let Some(cap) = self.session.capability() else { return false; };
        let root = self.root.path.clone();
        let expected=if self.scan_active{self.build_watch}else{None};
        #[cfg(test)] let monitor_test = self.monitor_test;
        self.session.with_source(&cap, |s, _| {
            let healthy = s.watcher.as_mut().is_some_and(|w| { w.poll(); w.healthy(&root) });
            #[cfg(test)] let healthy = monitor_test.unwrap_or(healthy);
            let generation=s.watcher.as_ref().and_then(|w|w.registration_generation(&root));
            #[cfg(test)] let generation=if monitor_test.is_some(){Some(0)}else{generation};
            let lost = s.monitor_ready && (!healthy||expected.is_some_and(|g|Some(g)!=generation));
            if lost { s.monitor_ready = false;self.ingress.note_hard(convergence::HardReason::RegistrationLost); }
            Ok(lost)
        }).unwrap_or(false)
    }
    fn open(options: FreshOptions, #[cfg(test)] gate: Option<Arc<AtomicBool>>) -> Result<Self, String> {
        Self::open_inner(options,None,#[cfg(test)] gate)
    }
    fn open_inner(options:FreshOptions, mut parts:Option<OwnedParts>, #[cfg(test)] gate:Option<Arc<AtomicBool>>)->Result<Self,String>{
        // An ordinary client is an explicit caller decision, never an upgrade of
        // Private/InspectStore. Reject BEFORE opening source or cache paths.
        if !matches!(&options.authority, read_scope::ReadBinding::Ordinary) {
            return Err("Compact actor requires original Ordinary authority; restricted bindings are not upgraded".into());
        }
        let authority = ReadScope::from_binding(options.authority)?;
        let cache = options.cache_parent.join(&options.cache_name);
        read_scope::path_shape(&cache)?;
        let cache_key = path_key(&cache); let root_key = path_key(&options.root.path);
        let exclusions = Arc::new(exclusions::Compiled::new(options.exclusions)?);
        let source_in_output = cache_key == root_key || root_key.starts_with(&(cache_key.clone() + "005c"));
        let output_in_source = cache_key.starts_with(&(root_key.clone() + "005c"));
        // Only the registered path has already validated profile/namespace layout.
        // Protect the entire namespace, not just this generation's cache child.
        let protected_output = parts.is_some()
            && exclusions.excludes_directory(&options.cache_parent, options.root.id.volume);
        if Path::new(&options.cache_name).components().count() != 1
            || !matches!(Path::new(&options.cache_name).components().next(), Some(std::path::Component::Normal(_)))
            || source_in_output || (output_in_source && !protected_output)
            || exclusions.excludes(&options.root.path, options.root.id.volume, true) {
            return Err("Compact cache requires a single child and protected output outside the indexed source set".into());
        }
        if options.generation_rows == Some(0) || options.generation_bytes == Some(0) { return Err("Nonzero compact budgets required".into()); }
        let policy = serde_json::to_vec(&exclusions.snapshot).map_err(error)?;
        let disk = DiskLimits { capacity: options.capacity, max_batch_bytes: 1024 * 1024 };
        let registered=parts.is_some();
        if let Some(p)=parts.as_ref(){
            p.lifetime.validate_handoff(&options.root,&policy,file_reads())?;
            if p.store.limits()!=disk{return Err("Confirmed capacity policy differs from actor options".into())}
            if p.store.path()!=cache{return Err("Confirmed cache differs from actor options".into())}
        }

        let budgets = Budgets { generation_rows: options.generation_rows, generation_bytes: options.generation_bytes, ..Budgets::default() };
        let (watch_tx, watch_rx) = mpsc::sync_channel(32); let overflow = Arc::new(AtomicBool::new(false));
        let ingress=Arc::new(Ingress::with_exclusions(options.root.path.clone(),exclusions.clone(),options.root.id.volume));
        let registered_root_cancel=parts.as_ref().map(|p|p.lifetime.stable_cancel());
        let parent_cancel=parts.as_ref().map(|p|p.lifetime.cancellation()).unwrap_or_default();
        let mut session = SourceSession::open(authority, options.root.clone(), policy.clone(),
            file_reads().clone(), parent_cancel, |scope, root, cancel| {
                let cache_guard = file_reads().enter(&cache, true, &cancel)?;
                let (store,lifetime)=match parts.take(){Some(p)=>(p.store,Some(p.lifetime)),None=>(OwnedStore::create(&options.cache_parent,&options.cache_name,disk).map_err(error)?,None)};
                let mut source=make_source(store, cache_guard, scope, root, exclusions.clone(), budgets, options.native_notifications, watch_tx.clone(), overflow.clone(),ingress.clone())?;
                source.registered=lifetime;Ok(source)
            })?;
        let cap=session.capability().ok_or("Missing active source")?;
        let (epoch,state,issues,normal_close_intent,last_storage_bytes)=session.with_source(&cap,|s,_|Ok((s.publisher.last_epoch(),s.publisher.state().clone(),s.publisher.issues()?,s.normal_close.clone(),s.publisher.disk_footprint().ok())))?;
        // A recovered publication remains readable, but a clean database receipt
        // proves neither current source contents nor ordinary watcher continuity.
        // Do not rewrite the durable publisher/token or clear a Failed latch.
        let state=match state{
            LoadState::Complete|LoadState::Empty=>LoadState::Partial("Recovered snapshot awaiting a fresh ordinary scan".into()),
            other=>other,
        };
        let requested=if matches!(state,LoadState::Failed(_)){None}else{Some(Start::Automatic)};
        Ok(Self { #[cfg(test)] before_close:None,normal_close_intent,closing:None,clean_pending:None,registered,root: options.root, cache, policy, exclusions, budgets, disk, session,
            closed_selections:Default::default(),registered_root_cancel,registered_parked:None,registered_resuming:None,receipt: None, live_selection:None, epoch, state, issues, published_entries: 0, scan_progress: None,last_stop_class:"none",
            ingress,build_stamp:Stamp::default(),seen_gap:0,seen_change:0,build_watch:None,scan_active:false,change_seen:false,retry:Retry::default(),
            requested, rescan_after: Instant::now(), build_paused: false, stopped: false, dirty: true,
            retired_dirty:false,
            #[cfg(any(test,feature="experimental-compact-test-hooks"))] test_park_reply:None,last_storage_bytes,maintenance_ready: false, maintenance_after: Instant::now(), maintenance_notice: None,
            #[cfg(test)] maintenance_steps: Vec::new(),
            prepared_panels:HashMap::new(), panels: HashMap::new(), pending: panel_admission::Pending::default(), retired_replies:VecDeque::new(), notify: options.native_notifications,
            watch_tx, watch_rx, overflow, #[cfg(test)] gate, #[cfg(test)] monitor_test: None,
            #[cfg(test)] before_query_return: None, #[cfg(test)] query_cancel_probe: None })
    }
    fn revoke_display_grant(&mut self){
 #[cfg(feature="experimental-compact-hot-display")]
 if let Some(cap)=self.session.capability(){let _=self.session.with_source(&cap,|s,_|{s.publisher.revoke_display_grant();Ok(())});}
 }
    fn fail(&mut self, message: String) {
        if !matches!(self.state, LoadState::Failed(_)) { self.revoke_display_grant();self.state = LoadState::Failed(message); self.issues = self.issues.saturating_add(1); }
        for p in self.panels.values_mut(){p.total_binding=None;}
        self.requested = None; self.dirty = true;
    }
    fn invalidate(&mut self, explicit: bool) {
        // A notification must never turn Failed into Partial/Loading (R3 bug).
        if self.stopped || (!explicit && (self.build_paused || matches!(self.state, LoadState::Failed(_)))) { return; }
        self.last_stop_class=if explicit{"explicit-rebuild-request"}else{"invalidation"};
        self.scan_active=false;
        if explicit {self.retry.explicit();}
        // Coalesce a burst before allocating another finite durable generation.
        // Automatic events cannot downgrade an already explicit rebuild request.
        if explicit || !matches!(self.requested, Some(Start::ExplicitRebuild)) {
            self.requested = Some(if explicit { Start::ExplicitRebuild } else { Start::Automatic });
        }
        self.rescan_after = Instant::now() + if explicit { Duration::ZERO } else { Duration::from_millis(150) };
        if explicit { self.build_paused = false; self.maintenance_after = Instant::now(); }
        self.maintenance_ready = false;
        if !matches!(self.state, LoadState::Failed(_)) { self.revoke_display_grant();self.state = LoadState::Partial("Enumeration invalidated; any prior readable snapshot retained".into()); }
        // Only explicit healthy invalidation grants same-supervisor continuation.
        // Raw release and revoked normal-close intent must still remain Dirty.
        if self.registered && self.closing.is_none() && !self.normal_close_intent.load(Ordering::Acquire) {
            if let Some(cap)=self.session.capability(){let _=self.session.with_source(&cap,|source,_|{
                if !source.publisher.closed(){source.restart_after_close=true;} Ok(())
            });}
        }
        self.session.request_release(); self.dirty = true;
    }
    fn related(&self, path: &Path) -> bool {
        let p = path_key(path); let r = path_key(&self.root.path);
        p == r || p.starts_with(&(r.clone() + "005c")) || r.starts_with(&(p + "005c"))
    }
    fn schedule_followup(&mut self) {
        if self.stopped||self.build_paused||matches!(self.state,LoadState::Failed(_)){return}
        if matches!(self.requested,Some(Start::ExplicitRebuild)){return}
        if let Some(at)=self.retry.schedule(Instant::now()) {
            self.requested=Some(Start::Automatic);self.rescan_after=at;self.maintenance_ready=false;
        }else{
            self.requested=None;self.revoke_display_grant();self.state=LoadState::Partial(convergence::SUSPENDED.into());
        }
        self.dirty=true;
    }
    fn poll_quiet_recovery(&mut self,now:Instant){
        if self.stopped||self.build_paused||self.closing.is_some()||self.clean_pending.is_some()
            ||self.normal_close_intent.load(Ordering::Acquire)||matches!(self.state,LoadState::Failed(_)|LoadState::Cancelled)
            ||self.registered_root_cancel.as_ref().is_some_and(Cancel::is_cancelled){return}
        if self.retry.recover_after_quiet(now,self.ingress.stamp()){
            self.requested=Some(Start::Automatic);self.rescan_after=now;self.maintenance_ready=false;
            self.revoke_display_grant();self.state=LoadState::Partial("等待退避结束，重新验证通知并安排完整扫描；尚未确认完整结果".into());self.dirty=true;
        }
    }
    // Gap wins and consumes the concurrent change stamp too, avoiding replay.
    // Includes idle published sources, not just a scan's publication boundary.
    fn consume_ingress(&mut self) {
        let stamp=self.ingress.stamp();let gap=stamp.gap!=self.seen_gap;
        let changed=stamp.change!=self.seen_change;
        self.seen_gap=stamp.gap;self.seen_change=stamp.change;
        if gap {self.hard_notice();} else if changed {self.ordinary_change();}
    }
    fn ordinary_change(&mut self) {
        if self.stopped||self.build_paused||matches!(self.state,LoadState::Failed(_)){return}
        self.change_seen=true;
        if !self.scan_active&&!self.session.release_requested(){
            self.revoke_display_grant();self.state=LoadState::Partial("Ordinary changes pending; previous readable snapshot retained".into());
            self.schedule_followup();
        }
    }
    fn hard_notice(&mut self) {
        if self.registered&&(self.registered_parked.is_some()||self.registered_resuming.is_some())
            &&self.closing.is_none()&&!self.stopped&&!self.build_paused&&!matches!(self.state,LoadState::Failed(_))
            &&!self.registered_root_cancel.as_ref().is_some_and(Cancel::is_cancelled){
            // A new gap invalidates scan freshness, not the validated closed Store.
            // Continue admission, then do a full scan; never grant old Complete.
            self.schedule_followup(); // preserves explicit intent and the finite retry quota
            if !self.retry.suspended {self.state=LoadState::Partial("Notification gap during live restart; full rescan pending".into());}
            self.maintenance_ready=false;self.dirty=true;return;
        }
        // A gap arriving after close intent but before native release cancels
        // that intent too. Once Clean passed settings admission it may commit.
        if self.registered&&self.closing.is_some(){
            self.normal_close_intent.store(false,Ordering::Release);
            if let Some(pending)=self.clean_pending.as_mut(){pending.cancel();}
        }
        if self.stopped||self.build_paused||matches!(self.state,LoadState::Failed(_)){return}
        self.invalidate(false);self.last_stop_class="notification-gap";self.schedule_followup();
    }
    fn notification(&mut self, event: notify::Result<notify::Event>) {
        let notice=self.ingress.classify(&event);self.ingress.record(notice);
        match notice{Notice::Ignore=>{},Notice::Change=>self.ordinary_change(),Notice::Hard=>{
            self.seen_gap=self.ingress.stamp().gap;self.hard_notice();
        }}
    }
    // Successful source-owner recovery is not fresh filesystem completeness.
    // Keep existing Failed/Cancelled/Partial reasons; never grant on old Complete.
    fn recovered_owner_display_boundary(&mut self){
        self.revoke_display_grant();
        if matches!(self.state,LoadState::Complete|LoadState::Empty){
            self.state=LoadState::Partial("Recovered snapshot awaiting a fresh ordinary scan".into());
        }
        self.dirty=true;
    }
    fn poll_registered_resume(&mut self)->Result<bool,String>{
        if self.registered_resuming.is_none(){
            let Some(parked)=self.registered_parked.take()else{return Ok(false)};
            let parent=self.registered_root_cancel.as_ref().ok_or("Missing stable registered cancellation")?;
            self.registered_resuming=Some(HandoffSource::resume_live(parked,file_reads(),parent,self.disk,read_scope::ReadBinding::Ordinary,self.root.clone(),self.exclusions.snapshot.clone())?);
        }
        let pending=self.registered_resuming.as_mut().unwrap();
        match pending.poll()?{HandoffState::Ready=>{},HandoffState::Cancelled|HandoffState::Closed|HandoffState::Failed=>return Err("Live registration cancelled/closed; no automatic adoption".into()),_=>return Ok(false)}
        if pending.ready_cache_path()?!=self.cache{return Err("Live confirmed cache changed".into())}
        let parts=pending.take_ready()?;parts.lifetime.validate_handoff(&self.root,&self.policy,file_reads())?;
        self.registered_resuming.take();
        let parent=parts.lifetime.cancellation();let live=self.live_selection.take();let cache=self.cache.clone();let exclusions=self.exclusions.clone();let budgets=self.budgets;
        let notify=self.notify;let events=self.watch_tx.clone();let overflow=self.overflow.clone();let ingress=self.ingress.clone();
        let authority=ReadScope::from_binding(read_scope::ReadBinding::Ordinary)?;
        let session=SourceSession::open(authority,self.root.clone(),self.policy.clone(),file_reads().clone(),parent,move|scope,root,cancel|{
            let cache_guard=file_reads().enter(&cache,true,&cancel)?;
            let mut source=make_source(parts.store,cache_guard,scope,root,exclusions,budgets,notify,events,overflow,ingress)?;
            source.registered=Some(parts.lifetime);
            if let Some(live)=live{let a=cancel.clone();let b=source.cache_guard.cancel.clone();source.publisher.resume_live_selection(live,Arc::new(move||a.is_cancelled()||b.is_cancelled()))?;}
            Ok(source)
        })?;
        self.session=session;let cap=self.session.capability().ok_or("Missing resumed source")?;
        self.normal_close_intent=self.session.with_source(&cap,|source,_|Ok(source.normal_close.clone()))?;
        self.recovered_owner_display_boundary();
        self.maintenance_ready=false;Ok(true)
    }
    fn registered_resume_error(&mut self,message:String){
        let cancelled=self.registered_resuming.as_ref().is_some_and(|s|s.state()==HandoffState::Cancelled)
            ||self.registered_root_cancel.as_ref().is_some_and(Cancel::is_cancelled);
        self.registered_resuming.take();self.registered_parked.take();self.live_selection.take();self.stopped=true;self.requested=None;
        if cancelled&&!matches!(self.state,LoadState::Failed(_)){self.revoke_display_grant();self.state=LoadState::Cancelled;self.dirty=true;}else{self.fail(message.clone());}
        if let Some(reply)=self.closing.take(){let _=reply.try_send(Err(message));}
    }
    fn release_and_resume(&mut self) {
        self.release_cancelled_prepared();
        if self.registered_resuming.is_some()||self.registered_parked.is_some(){
            if self.stopped||self.build_paused||self.registered_root_cancel.as_ref().is_some_and(Cancel::is_cancelled){
                self.registered_resume_error("Registered live handoff cancelled; registry remains Dirty".into());return;
            }
            // Pending admission owns independent pause guards. Poll cancellation
            // BEFORE waiting for global Pause to end, otherwise ACK could deadlock.
            // Transfer the existing close intent across the replaced Source Arc.
            // Hard may revoke it while admission is pending; Ready cannot regrant it.
            let close_authorized=self.normal_close_intent.load(Ordering::Acquire);
            if self.registered_resuming.is_some()||self.closing.is_some(){match self.poll_registered_resume(){Ok(true)=>{if self.closing.is_some(){if let Some(cap)=self.session.capability(){let _=self.session.with_source(&cap,|s,_|{s.normal_close.store(close_authorized,Ordering::Release);Ok(())});}self.session.request_release();}},Ok(false)=>{},Err(e)=>{self.registered_resume_error(e);return;}}}
        }
        if let Some(cap) = self.session.capability() {
            if self.session.with_source(&cap, |s, _| Ok(s.cache_guard.cancel.is_cancelled())).unwrap_or(false) { self.session.request_release(); }
        }
        if self.closing.is_some(){self.requested=None;}
        if self.closing.is_none() && self.session.release_requested() && self.requested.is_none() && !self.build_paused && !self.stopped && !self.retry.suspended
            && !matches!(self.state, LoadState::Failed(_)) {
            self.requested = Some(Start::Automatic); self.revoke_display_grant();self.state = LoadState::Cancelled; self.dirty = true;
        }
        match self.session.poll_release() {
            Ok(Some(Ok(Released::Fresh(receipt)))) => { self.receipt = Some(receipt); if let Some(w) = self.session.release_warning() { self.fail(w.to_owned()); } },
            Ok(Some(Ok(Released::FreshSelection(receipt,selection))))=>{self.receipt=Some(receipt);self.live_selection=Some(selection);if let Some(w)=self.session.release_warning(){self.fail(w.to_owned());}},
            Ok(Some(Ok(Released::RegisteredSelection(parked,selection))))=>{self.registered_parked=Some(parked);self.live_selection=selection;if let Some(w)=self.session.release_warning(){self.fail(w.to_owned());}},
            Ok(Some(Ok(Released::Clean(pending))))=>{self.clean_pending=Some(pending);self.requested=None;},
            Ok(Some(Ok(Released::Dirty)))=>{if self.last_stop_class=="none"{self.last_stop_class="unclassified-release";}self.retired_dirty=self.session.release_warning().is_none();self.stopped=true;self.requested=None;if !matches!(self.state,LoadState::Failed(_)){self.revoke_display_grant();self.state=LoadState::Cancelled;}self.dirty=true;if let Some(reply)=self.closing.take(){let _=reply.try_send(Err("Registered session released dirty".into()));}},
            Ok(Some(Err(e))) | Err(e) => { self.retired_dirty=false; self.stopped = true; if let Some(reply)=self.closing.take(){let _=reply.try_send(Err(e.clone()));} self.fail(format!("Compact close failed; owner stopped: {e}")); },
            _ => {},
        }
        if let Some(pending)=self.clean_pending.as_mut(){
            match pending.poll(){Ok(Some(()))=>{self.clean_pending=None;self.stopped=true;if let Some(reply)=self.closing.take(){let _=reply.try_send(Ok(()));}},Ok(None)=>{},Err(e)=>{self.clean_pending=None;self.stopped=true;if let Some(reply)=self.closing.take(){let _=reply.try_send(Err(e));}}}
        }
        if self.closing.is_some()||self.clean_pending.is_some(){return}
        if self.stopped || self.build_paused || self.requested.is_none() || self.session.is_paused() || file_reads().paused(&self.cache, true) { return; }
        if Instant::now() < self.rescan_after || Instant::now() < self.maintenance_after { return; }
        if self.registered && self.session.is_released(){
            match self.poll_registered_resume(){Ok(true)=>{},Ok(false)=>return,Err(e)=>{self.registered_resume_error(format!("Registered live resume refused: {e}"));return}}
        }
        if self.session.is_released() {
            let Some(receipt) = self.receipt.take() else { return; };
            let live_selection=self.live_selection.take();
            let exclusions = self.exclusions.clone(); let budgets = self.budgets; let disk = self.disk;
            let notify = self.notify; let events = self.watch_tx.clone(); let overflow = self.overflow.clone(); let cache = self.cache.clone(); let ingress=self.ingress.clone();
            if let Err(e) = self.session.resume(self.root.clone(), &self.policy, move |scope, root, cancel| {
                let cache_guard = file_reads().enter(&cache, true, &cancel)?;
                let mut source=make_source(OwnedStore::recover(receipt, disk).map_err(error)?, cache_guard, scope, root, exclusions, budgets, notify, events, overflow,ingress)?;
                if let Some(selection)=live_selection{let a=cancel.clone();let b=source.cache_guard.cancel.clone();source.publisher.resume_live_selection(selection,Arc::new(move||a.is_cancelled()||b.is_cancelled()))?;}
                Ok(source)
            }) { self.stopped = true; self.fail(format!("RebuildRequired: source/cache admission changed: {e}")); return; }
            self.recovered_owner_display_boundary();
            self.maintenance_ready = false;
        }
        // A Close received while paused retained only this bounded ID intent.
        // Finish its guarded deletion before issuing any new scan generation.
        if let Some(id)=self.closed_selections.iter().next().copied(){
            match self.drop_panel_selection(id){Ok(())=>{self.closed_selections.remove(&id);},Err(QueryFailure::Paused)=>self.session.request_release(),Err(QueryFailure::Failure(e))=>self.fail(e)}
            return;
        }
        let Some(cap) = self.session.capability() else { return; };
        if self.notify {
            let root = self.root.path.clone();
            #[cfg(test)] let monitor_test = self.monitor_test;
            let healthy = self.session.with_source(&cap, |s, _| {
                let ready = s.watcher.as_mut().is_some_and(|w| { w.poll(); w.healthy(&root) });
                #[cfg(test)] let ready = monitor_test.unwrap_or(ready);
                s.monitor_ready = ready; Ok(ready)
            }).unwrap_or(false);
            if !healthy {
                let partial = LoadState::Partial("Native notification registration unavailable/pending; no baseline declared complete. Choose explicit-notification mode to use manual refresh.".into());
                if self.state != partial && !matches!(self.state, LoadState::Failed(_)) { self.revoke_display_grant();self.state = partial; self.dirty = true; }
                return;
            }
        }
        // A pending rebuild owns neither a new epoch nor generation until all
        // reclaimable history is gone. Maintenance runs elsewhere, once/tick.
        if !self.maintenance_ready { return; }
        let Some(start) = self.requested else { return; };
        match self.session.join_finished_scan(){Ok(true)=>{},Ok(false)=>return,Err(e)=>{self.fail(e);self.session.request_release();return;}}
        self.build_stamp=self.ingress.stamp();
        if self.build_stamp.gap==u64::MAX{self.fail("Notification counter exhausted".into());self.session.request_release();return;}
        self.build_watch=self.session.with_source(&cap,|s,_|Ok(s.watcher.as_ref().and_then(|w|w.registration_generation(&self.root.path)))).ok().flatten();
        #[cfg(test)] if self.monitor_test.is_some(){self.build_watch=Some(0);}

        let epoch = match next_root_epoch(self.epoch) { Ok(e) => e, Err(e) => { self.fail(e); return; } };
        let started = self.session.with_source(&cap, |s, cancel| {
            if cancel.is_cancelled() || s.cache_guard.cancel.is_cancelled() { return Ok(None); }
            Ok(Some(s.publisher.begin_after_maintenance(epoch, start, cancel)))
        });
        match started { Ok(Some(Ok(()))) => {}, Ok(Some(Err(e))) => { self.maintenance_error(e); return; }, _ => return }
        self.requested = None; self.maintenance_ready = false; self.maintenance_notice = None;
        self.epoch = epoch; self.revoke_display_grant();self.state = LoadState::Loading; self.issues = 0; self.dirty = true;
        self.scan_active=true;self.change_seen=false;self.retry.started();
        self.scan_progress=Some(management::ScanProgress{epoch,accepted_entries:0,last_progress_unix_ms:None});
        #[cfg(test)] let _diagnostic=diagnostics::actor(self,"scan-start");
        let producer = match self.session.with_source(&cap, |s,_| Ok(s.publisher.observation_producer())) {
            Ok(Some(p))=>p, _=>{self.fail("Ordinary scan producer unavailable".into());self.session.request_release();return;}
        };
        let root = self.root.clone(); let cache = self.cache.clone();
        #[cfg(test)] let gate = self.gate.clone();
        if let Err(e) = self.session.spawn_scan(&cap, move |scope, cancel, tx| {
            #[cfg(test)] if let Some(gate) = gate { while gate.load(Ordering::Acquire) && !cancel.is_cancelled() { thread::sleep(Duration::from_millis(1)); } }
            // The scope is ALWAYS private here; the native-volume branch in scan
            // is unreachable even when the original user authority was Ordinary.
            producer.scan(root, epoch, tx, cache, cancel, scope);
        }) { self.fail(e); self.session.request_release(); }
    }
    fn maintenance_error(&mut self, error: MaintenanceFailure) {
        match error {
            MaintenanceFailure::NotStarted(message) => {
                // This typed pre-BEGIN refusal may include ordinary low space.
                // Retain the original reason and retry no faster than once/sec.
                // Never borrow the recovery reserve or hide current results.
                self.maintenance_notice = Some(format!("Maintenance deferred before BEGIN: {message}"));
                self.maintenance_after = Instant::now() + Duration::from_secs(1);
                self.maintenance_ready = false; self.dirty = true;
            },
            MaintenanceFailure::RolledBack(message) | MaintenanceFailure::Failed(message) => {
                self.maintenance_notice = Some(message.clone()); self.fail(message);
            },
            MaintenanceFailure::Stopped(message) => {
                self.stopped = true; self.maintenance_notice = Some(message.clone());
                self.fail(message); self.session.request_release();
            },
        }
    }
    fn maintenance_tick(&mut self) {
        if self.stopped || self.build_paused || self.session.release_requested() || self.session.is_released()
            || self.maintenance_ready || Instant::now() < self.maintenance_after
            || (matches!(self.state, LoadState::Failed(_)) && !matches!(self.requested, Some(Start::ExplicitRebuild))) { return; }
        let Some(cap) = self.session.capability() else { return; };
        let result = self.session.with_source(&cap, |s, cancel| {
            let cache_cancel = s.cache_guard.cancel.clone();
            Ok(s.publisher.maintenance_step(|| cancel.is_cancelled() || cache_cancel.is_cancelled()))
        });
        match result {
            Ok(Ok(MaintenanceStep::Idle)) => { self.maintenance_ready = true; self.maintenance_notice = None; },
            Ok(Ok(MaintenanceStep::Progress(progress))) => {
                debug_assert!(progress.removed <= 128);
                #[cfg(test)] self.maintenance_steps.push(progress);
                // Even the final header step yields. A later tick confirms no
                // next candidate before allowing a new full-generation build.
            },
            Ok(Ok(MaintenanceStep::Paused)) => {self.last_stop_class="maintenance-read-paused";self.session.request_release()},
            Ok(Ok(MaintenanceStep::Busy)) | Err(_) => {},
            Ok(Err(error)) => self.maintenance_error(error),
        }
    }
    fn accept(&mut self, event: Scan) {
        #[cfg(test)] let _phase_timing=diagnostics::scan_timing::span(7);
        #[cfg(test)] let _diagnostic=diagnostics::accept(self,&event);
        if self.stopped || matches!(self.state,LoadState::Failed(_)) { return; }
        if self.monitor_lost() { self.hard_notice(); return; }
        let Some(cap) = self.session.capability() else { return; };
        let accepted_batch_rows=match &event{Scan::Batch{entries,..}=>entries.len(),_=>0};
        let genuine_eof=matches!(&event,Scan::ObservedEnd{..});
        #[cfg(test)] let _eof_timing=if genuine_eof{Some(diagnostics::scan_timing::span(6))}else{None};
        let terminal = matches!(&event, Scan::End { .. } | Scan::ObservedEnd { .. });
        let terminal_issues = match &event { Scan::End { issues, .. } | Scan::ObservedEnd { issues, .. } => Some(*issues), _ => None };
        let root=self.root.path.clone(); let overflow=self.overflow.clone(); let notify=self.notify;
        let watch_rx=&self.watch_rx; let mut continuity_lost=false; let mut lease_cancelled=false;
        let ingress=self.ingress.clone();let initial=self.build_stamp;let expected_watch=self.build_watch;
        let mut changed=self.change_seen;
        #[cfg(test)] let monitor_test=self.monitor_test;
        let result = self.session.with_source(&cap, |s, cancel| {
            let watcher=&mut s.watcher; let cache_cancel=s.cache_guard.cancel.clone();
            let mut ready=|| {
                if cancel.is_cancelled() || cache_cancel.is_cancelled() {
                    lease_cancelled=true; return Readiness::Stop;
                }
                if overflow.swap(false,Ordering::AcqRel) {
                    ingress.note_hard(convergence::HardReason::ActorOverflow);
                    continuity_lost=true; return Readiness::Stop;
                }
                if notify {
                    let (healthy,generation)=watcher.as_mut().map_or((false,None),|w|{w.poll();(w.healthy(&root),w.registration_generation(&root))});
                    #[cfg(test)] let healthy=monitor_test.unwrap_or(healthy);
                    #[cfg(test)] let generation=if monitor_test.is_some(){Some(0)}else{generation};
                    if !healthy||generation!=expected_watch {ingress.note_hard(convergence::HardReason::RegistrationLost);continuity_lost=true;return Readiness::Stop;}
                }
                // A filled queue is conservative loss. Ordinary frames instead
                // downgrade only, without cancelling a genuinely exhausted pass.
                let mut empty=false;
                for _ in 0..32 {
                    match watch_rx.try_recv() {
                        Ok(event)=>match ingress.classify(&event){
                            Notice::Ignore=>{},Notice::Change=>{changed=true;},Notice::Hard=>{continuity_lost=true;return Readiness::Stop;}
                        },
                        Err(mpsc::TryRecvError::Empty)=>{empty=true;break},
                        Err(mpsc::TryRecvError::Disconnected)=>{continuity_lost=true;return Readiness::Stop;},
                    }
                }
                let now=ingress.stamp();
                if !empty||now.gap!=initial.gap||now.gap==u64::MAX {continuity_lost=true;return Readiness::Stop;}
                changed|=now.change!=initial.change;
                // This is the last observed callback boundary, not an OS barrier.
                if changed{Readiness::Changed}else{Readiness::Clean}
            };
            let outcome = s.publisher.accept_observed(event,&mut ready);
            Ok((outcome, s.publisher.state().clone(), s.publisher.closed()))
        });
        self.change_seen=changed;
        let mut accepted_terminal=false;
        match result {
            Ok((Outcome::Ignored, _, _)) => {},
            Ok((outcome, state, closed)) => {
                accepted_terminal=terminal;
                if matches!(outcome,Outcome::Staged)&&accepted_batch_rows>0 {
                    if let Some(progress)=self.scan_progress.as_mut(){
                        progress.accepted_entries=progress.accepted_entries.saturating_add(accepted_batch_rows);
                        progress.last_progress_unix_ms=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().and_then(|t|u64::try_from(t.as_millis()).ok());
                    }
                }
                if genuine_eof&&!changed&&!continuity_lost&&!lease_cancelled
                    &&matches!(state,LoadState::Complete|LoadState::Empty|LoadState::Partial(_)) {
                    self.retry.settled();
                }
                // Only the accepted terminal owns these diagnostics. A stale
                // epoch/root or a late End after failure/publication is Ignored
                // above and cannot clear or replace the current issue count.
                if matches!(outcome, Outcome::Failed) {
                    self.issues = terminal_issues.map_or_else(|| self.issues.saturating_add(1), |n| n.max(1));
                    self.requested = None;
                } else if let Some(issues) = terminal_issues { self.issues = issues; }
                if terminal || matches!(outcome, Outcome::Failed) {
                    self.scan_active=false;self.revoke_display_grant();self.state = state; self.maintenance_ready = false; self.dirty = true;
                    if terminal&&matches!(self.state,LoadState::Partial(_))&&changed&&!continuity_lost {
                        self.issues=terminal_issues.unwrap_or(0).saturating_add(1);
                    }
                }
                if matches!(outcome, Outcome::Published) || (terminal && matches!(self.state, LoadState::Partial(_))) {
                    if let Ok(q) = request(&ViewOptions::default(), Scope::Subtree, &self.root.path) {
                        match self.query(&q) {
                            Ok(page) => self.published_entries = page.total,
                            Err(QueryFailure::Paused) => self.dirty = true,
                            Err(QueryFailure::Failure(e)) => self.fail(e),
                        }
                    }
                }
                if closed { self.stopped = true; self.session.request_release(); }
            },
            Err(e) => { if !self.session.release_requested() { self.fail(e); } },
        }
        // Cooperative source/cache pause revokes admission, not notification continuity.
        // Release real pins before trusted resume; neither spend nor reset retry quota.
        if lease_cancelled { self.last_stop_class="read-admission-cancelled";self.session.request_release(); }
        if continuity_lost { self.hard_notice(); }
        else if !lease_cancelled&&accepted_terminal&&!self.scan_active&&changed&&matches!(self.state,LoadState::Partial(_)){self.schedule_followup();}
        #[cfg(test)] let _diagnostic_after=diagnostics::actor(self,"accept-result");
    }
    fn query(&mut self, request: &QueryRequest) -> Result<CandidatePage, QueryFailure> {
        self.query_with_cancel(request, Cancel::default())
    }
    fn query_with_cancel(&mut self, request: &QueryRequest, panel_cancel: Cancel) -> Result<CandidatePage, QueryFailure> {
  #[cfg(test)] let _phase_timing=crate::compact_runtime_router::diagnostics::scan_timing::span(9);
        #[cfg(test)] total_binding::FULL_QUERIES.with(|n|n.set(n.get()+1));
        if self.stopped {
            return Err(QueryFailure::Failure(match &self.state { LoadState::Failed(message) => message.clone(), _ => "Compact owner stopped".into() }));
        }
        let cap = self.session.capability().ok_or(QueryFailure::Paused)?;
        #[cfg(test)] let before_return = self.before_query_return.take();
        #[cfg(test)] let query_cancel_probe = self.query_cancel_probe.clone();
        // Outer failure is only SourceSession admission. Inner failure is the
        // actual query result, so a concurrent pause NEVER masks a storage error.
        let (result, closed) = self.session.with_source(&cap, |s, cancel| {
            let result = (|| -> Result<CandidatePage, QueryFailure> {
            if cancel.is_cancelled() || panel_cancel.is_cancelled() || s.cache_guard.cancel.is_cancelled() { return Err(QueryFailure::Paused); }
            let source_cancel = cancel.clone(); let query_cancel = panel_cancel.clone();
            // The sibling cache has independent admission. Its pause does not
            // cancel the source until the next actor tick, so SQL must observe
            // this third cancellation directly rather than waiting for return.
            let cache_cancel = s.cache_guard.cancel.clone();
            let page = match s.publisher.query_available_cancellable(request, Arc::new(move || {
                #[cfg(test)] if let Some(probe) = &query_cancel_probe { probe(); }
                source_cancel.is_cancelled() || query_cancel.is_cancelled() || cache_cancel.is_cancelled()
            })) {
                Ok(page) => page,
                Err(PushedQueryFailure::Cancelled) => return Err(QueryFailure::Paused),
                Err(PushedQueryFailure::Failure(message)) => return Err(QueryFailure::Failure(message)),
            };
            #[cfg(test)] if let Some(hook) = before_return { hook(); }
            if cancel.is_cancelled() || panel_cancel.is_cancelled() || s.cache_guard.cancel.is_cancelled() { return Err(QueryFailure::Paused); }
            Ok(page)
            })();
            Ok((result, s.publisher.closed()))
        }).map_err(|_| QueryFailure::Paused)?;
        if closed {
            // Drop the source borrow before requesting release. Preserve the
            // original query error over any later cleanup/admission diagnostics.
            let message = match &result { Err(QueryFailure::Failure(message)) => message.clone(), _ => "Compact query owner stopped".into() };
            self.stopped = true; self.fail(message); self.session.request_release();
        }
        if result.is_err(){for p in self.panels.values_mut(){p.total_binding=None;}}
        result
    }
    fn status(&mut self) -> Result<management::Status,String> {
        let Some(cap)=self.session.capability() else {return Ok(self.status_without_storage_sample());};
        // Separate admission loss from a real disk_footprint failure. A pause
        // racing this read may fall back, but storage errors must remain errors.
        let sampled=self.session.with_source(&cap,|s,_|Ok(s.publisher.disk_footprint()));
        let bytes=match sampled {Ok(sample)=>sample?,Err(_) if self.session.capability().is_none()=>return Ok(self.status_without_storage_sample()),Err(e)=>return Err(e)};
        self.last_storage_bytes=Some(bytes);
        Ok(self.status_with_sample(bytes,false))
    }
    fn status_without_storage_sample(&self)->management::Status {
        // Do not replace the real lifecycle error/count with a sampling error,
        // and never reopen a paused Store just to obtain statistics.
        let mut status=self.status_with_sample(self.last_storage_bytes.unwrap_or(0),false);
        let note=if self.last_storage_bytes.is_some(){"Storage is released; bytes are the last successful sample, not current disk usage"}
            else{"Storage is released; no byte sample available (zero is unknown, not empty)"};
        status.startup_recovery=Some(note.into());
        if let Some(root)=status.roots.first_mut(){root.reason=format!("{}; {}",root.reason,note);}
        status
    }
    fn lifecycle_status_reason(&self)->String {
        let(code,stage)=if self.stopped&&self.retired_dirty{("dirty","已安全停止且旧索引保持 Dirty；需要显式重建，不会自动恢复")}
            else if self.stopped{("stopped","索引运行实例已停止；请检查失败原因")}
            else if self.build_paused{("paused","构建暂停标志已设置；等待显式恢复")}
            else if self.retry.suspended{("suspended","通知不连续，正在退避等待后重新完整扫描；当前不在构建，也不是手动暂停")}
            else if self.registered_resuming.is_some(){("resuming","正在重新校验来源和存储身份")}
            else if self.registered_parked.is_some(){("parked","存储已安全释放，等待重新准入或暂停解除")}
            else if self.requested.is_some(){("requested","已安排构建，等待准入、维护或退避期限")}
            else if self.scan_active&&self.session.capability().is_some(){("scan","普通枚举正在进行；条目数是已发布计数，不是扫描进度")}
            else{("idle","当前没有排队的构建请求")};
        let previous=self.maintenance_notice.as_ref().map_or_else(||REASON.to_owned(),|m|format!("{REASON} {m}"));format!("{previous}; [filesmate-phase:v1:{code}]{stage}[/filesmate-phase]; automatic_retry_remaining={}; last_stop_class={}; {}",self.retry.remaining(),self.last_stop_class,self.ingress.hard_summary())
    }
    fn status_with_sample(&self,bytes:u64,before_cancel:bool)->management::Status {
        management::Status { schema: 6, database_bytes: bytes, budget_bytes: self.disk.capacity.configured().unwrap_or(0),
            automatic_capacity: self.disk.capacity.configured().is_none(), configured_budget_bytes: self.disk.capacity.configured(),
            startup_recovery: Some(format!("Experimental format 6; actual main/sidecar bytes sampled{}; automatic capacity has no configured ceiling; Complete preferred, Partial totals are observations",if before_cancel{" immediately before cancellation, not after close"}else{" at inspect time"})),
            storage: None, exclusions: self.exclusions.snapshot.clone(), roots: vec![management::RootStatus {
                scan_progress: self.scan_progress.clone(),
                root: self.root.clone(), state: self.state.clone(), entries: self.published_entries, backend: self.backend().into(),
                reason: self.lifecycle_status_reason(),
                cursor_committed: false, paused: self.build_paused || self.session.is_released() || self.session.release_requested(),
                work_pending: lifecycle_work_pending(self.stopped,self.build_paused,self.retry.suspended,matches!(self.state,LoadState::Failed(_))&&!matches!(self.requested,Some(Start::ExplicitRebuild)),self.requested.is_some(),matches!(self.state,LoadState::Loading),self.maintenance_ready),
            }] }
    }
    fn command(&mut self, command: Command) {self.command_inner(command,None)}
    fn command_inner(&mut self, command: Command, admission:Option<Arc<panel_admission::Admission>>) {
        let admission_epoch=admission.as_ref().map(|a|a.epoch);
        match command {
            Command::Search { ticket, path, expected, scope, options, query_generation, cancel, reply } => {
                let result = if let Err(error) = validate_product_search_directory(&self.root,&path,expected) {
                    Err(error)
                } else if self.panels.len() >= DIRECTORY_PANELS && !self.panels.contains_key(&ticket.session) {
                    Err("Compact panel budget exhausted".into())
                } else { request_at(&options, scope, &path, &self.root.path) };
                match result {
                    Ok(request) => {
                        if self.closed_selections.contains(&ticket.session){
                            if let Err(e)=self.drop_panel_selection(ticket.session){let message=match e{QueryFailure::Paused=>"Previous selection release pending".into(),QueryFailure::Failure(e)=>e};emit(&reply,DirectoryUpdate::Error{ticket,message},&mut self.pending);return;}
                            self.closed_selections.remove(&ticket.session);
                        }
                        if let Some(mut old) = self.panels.remove(&ticket.session) {
                            if old.selection.cap.is_some(){if let Err(e)=self.drop_panel_selection(ticket.session){let message=match e{QueryFailure::Paused=>"Previous selection owner paused; search not replaced".into(),QueryFailure::Failure(e)=>e};self.panels.insert(ticket.session,old);emit(&reply,DirectoryUpdate::Error{ticket,message},&mut self.pending);return;}}
                            self.complete_retired_restore(&mut old);
                            old.cancel.cancel();
                        }
                        emit(&reply, DirectoryUpdate::IndexBackend { ticket, mode: self.backend().into(), reason: REASON.into(), volume: String::new() }, &mut self.pending);
                        self.pending.bind(ticket,admission.as_ref());
                        self.panels.insert(ticket.session, SearchPanel { admission_epoch, _admission_guard:admission, total_binding:None, token:None, selection:SelectionState::default(), options, restore:None, ticket, query_generation, request, cancel, reply, revision: 0, total: 0,
                            pending_view: None, pending_error: None,
                            #[cfg(feature="experimental-compact-hot-display")] pending_view_fence:None }); self.dirty = true;
                    },
                    Err(message) => emit(&reply, DirectoryUpdate::Error { ticket, message }, &mut self.pending),
                }
            },
            Command::Changed(paths) => {
                if paths.is_empty()||paths.len()>1024 {self.ingress.record(Notice::Hard);self.hard_notice();}
                else {for path in paths {
                    let event=Ok(notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Any)).add_path(path));self.notification(event);
                }}
            },
            Command::NotificationGap | Command::Invalidate => {self.ingress.record(Notice::Hard);self.hard_notice();},
            Command::Manage { request, action, reply } => {
                // Sample before revoking read admission; cancellation must not wait for a new storage admission.
                let before_cancel=if matches!(&action,management::Action::CancelBuild(root) if root==&self.root){Some(self.status().map(|s|s.database_bytes))}else{None};
                let result = match action {
                    management::Action::Inspect => Ok(()),
                    management::Action::Rebuild(root) if root == self.root && !self.stopped => { self.invalidate(true); Ok(()) },
                    management::Action::CancelBuild(root) if root == self.root => { self.last_stop_class="cancel-build-command";self.build_paused = true; self.requested = None; self.session.request_release(); if !matches!(self.state, LoadState::Failed(_)) { self.revoke_display_grant();self.state = LoadState::Cancelled; } self.dirty = true; Ok(()) },
                    _ => Err("Compact management target changed or owner stopped; fresh explicit owner required".into()),
                }.and_then(|_| match before_cancel{Some(sample)=>sample.map(|bytes|self.status_with_sample(bytes,true)),None=>self.status()});
                let _ = reply.try_send(management::Reply { request, result });
            },
            Command::Directory(command) if session_commands::supported(&command) => self.session_command(command),
            Command::Directory(DirectoryCommand::Page { ticket, revision, start }) => self.page(ticket, revision, start),
            Command::Directory(DirectoryCommand::Close(id)) => {
                if let Some(p) = self.panels.remove(&id) {
                    if p.selection.cap.is_some() {match self.drop_panel_selection(id){Ok(())=>{self.closed_selections.remove(&id);},Err(QueryFailure::Paused)=>{self.closed_selections.insert(id);},Err(QueryFailure::Failure(e))=>{self.closed_selections.insert(id);self.fail(e);}}}
                    p.cancel.cancel();
                }
                self.pending.retain(|(_, e)| ipc::event_ticket(e).session != id);
            },
            Command::Directory(DirectoryCommand::Options { ticket, query_generation, options }) => {
                if let Some(mut p)=self.panels.remove(&ticket.session){
                    if p.ticket==ticket&&query_generation>=p.query_generation{
                        let changed=p.options.show_hidden!=options.show_hidden||p.options.query!=options.query||p.options.filter!=options.filter
                            ||p.options.query_case!=options.query_case||p.options.query_path!=options.query_path||p.options.query_regex!=options.query_regex||p.options.query_extended!=options.query_extended;
                        let result=request_at(&options,p.request.scope,&p.request.directory,&self.root.path).and_then(|r|self.change_selection_query(&mut p,r,changed).map_err(|e|match e{QueryFailure::Paused=>"Options cancelled or paused".into(),QueryFailure::Failure(e)=>e}));
                        match result{
                            Ok(r)=>{session_commands::reject_restore(&mut p,"Query changed before memory restore",&mut self.pending);p.total_binding=None;p.token=None;p.revision=p.revision.saturating_add(1);p.options=options;p.request=r;p.query_generation=query_generation;self.dirty=true;},
                            Err(message)=>emit(&p.reply,DirectoryUpdate::Error{ticket,message},&mut self.pending),
                        }
                    }
                    self.panels.insert(ticket.session,p);
                }
            },
            Command::Directory(DirectoryCommand::Refresh { ticket, cancel }) | Command::Resume { ticket, cancel }
            | Command::ResumeIfRootMatches { ticket, cancel } => {
                if let Some(p) = self.panels.get_mut(&ticket.session).filter(|p| p.ticket.lane == ticket.lane && p.ticket.generation <= ticket.generation) {
                    if p.ticket != ticket { p.pending_view = None; p.pending_error = None;
                        #[cfg(feature="experimental-compact-hot-display")] {p.pending_view_fence=None;} }
                    p.ticket = ticket; p.cancel = cancel; self.dirty = true; self.retry.explicit(); self.invalidate(false);
                }
            },
            Command::ReleaseReadPause { guard, paths, resume } => {
                drop(guard);
                if paths.iter().any(|p| self.related(p)) {
                    // Explicit completed-operation handoff is a new refresh
                    // episode. Native notifications cannot replenish this quota.
                    self.retry.explicit();self.invalidate(false);
                }
                for (ticket, cancel) in resume { self.command(Command::ResumeIfRootMatches { ticket, cancel }); }
            },
            _ => {}, // Public client rejects everything else before queuing.
        }
    }
    fn page(&mut self, ticket: Ticket, revision: u64, start: usize) {
        let Some(mut p)=self.panels.remove(&ticket.session) else{return};
        if p.ticket!=ticket||p.revision!=revision||p.cancel.is_cancelled(){self.panels.insert(ticket.session,p);return}
        #[cfg(feature="experimental-compact-hot-display")] let mut display_result=None;
        let result=if start>=MAX_PAGE {Ok(vec![])} else {
            p.request.offset.checked_add(start).and_then(|a|p.request.offset.checked_add(MAX_PAGE).map(|b|(a,b)))
            .ok_or_else(||QueryFailure::Failure("Page offset overflow".into())).and_then(|(a,b)|{
                let end=b.min(p.total);let start=a.min(end);
                #[cfg(feature="experimental-compact-hot-display")]
                let resolved=self.resolve_display_page(&p,start,end).map(|(members,display)|{display_result=display;members});
                #[cfg(not(feature="experimental-compact-hot-display"))]
                let resolved=self.resolve_members(&p,filesmate_compact_index_slice::sorted_query::Selector::Ordinals{start,end},MAX_PAGE,false);
                resolved.and_then(|resolved|{
                    let ids=resolved.entries.iter().map(|m|m.id.0).collect();let entries=resolved.entries.into_iter().map(|m|m.entry).collect();
                    framed_rows(CandidatePage{total:resolved.total,ids,entries}).map_err(QueryFailure::Failure)
                }).and_then(|mut rows|{let selected=self.selected_page_ids(&p,rows.iter().map(|row|row.id.0).collect())?;for row in &mut rows{row.selected=selected.contains(&row.id.0)}Ok(rows)})
            })
        };
        if result.is_err(){p.total_binding=None;}
        let event=match result{Ok(rows)=>DirectoryUpdate::Page{ticket,revision,query_generation:p.query_generation,start,rows},Err(QueryFailure::Paused)=>DirectoryUpdate::PageDeferred{ticket,revision,start},Err(QueryFailure::Failure(message))=>DirectoryUpdate::Error{ticket,message}};
        #[cfg(feature="experimental-compact-hot-display")]
        if matches!(&event,DirectoryUpdate::Page{..}) {
            if let Some(display)=display_result {
                let fence=display.fence_for_page(&p,start);let mut pending=std::mem::take(&mut self.pending);
                pending.emit_display(&p.reply,event,fence,|f|self.check_display_output(&p,f));
                self.pending=pending;self.panels.insert(ticket.session,p);return
            }
        }
        emit(&p.reply,event,&mut self.pending);self.panels.insert(ticket.session,p);
    }
    fn publish_views(&mut self) {
        #[cfg(test)] let _phase_timing=diagnostics::scan_timing::span(8);
        if !self.dirty { return; }
        #[cfg(test)] let _diagnostic=diagnostics::actor(self,"view");
        self.dirty = false;
        // A pause may arrive after the successful generation commit but before
        // its count query. Do not label retained pre-pause counts Complete.
        if self.session.release_requested() && matches!(self.state, LoadState::Complete | LoadState::Empty | LoadState::Loading) {
            self.revoke_display_grant();self.state = LoadState::Cancelled;
        }
        let ids: Vec<_> = self.panels.keys().copied().collect();
        for id in ids {
            let mut p=self.panels.remove(&id).unwrap();
            if p.cancel.is_cancelled(){p.total_binding=None;self.panels.insert(id,p);continue}
            let panel_cancel=p.cancel.clone();
            #[cfg(feature="experimental-compact-hot-display")] let mut display_result=None;
            let token=if self.session.capability().is_some(){self.current_query_token()}else{Ok(p.token.clone())};
            let result=(||->Result<(),QueryFailure>{
                let token=token?;
                if self.session.capability().is_some(){
                    let request=if p.token!=token{self.prepared_selection_request(&p)?}else{p.request.clone()};
                    let validated_request=request.clone();
                    let cached=p.total_binding.as_ref().filter(|b|b.matches(&token,&request,&p,self));
                    #[cfg(feature="experimental-compact-hot-display")]
                    let display=self.try_display_read_for(&request,panel_cancel.clone(),token.as_ref(),None,hot_diagnostics::Context::panel(&p))?;
                    #[cfg(feature="experimental-compact-hot-display")]
                    let display_total=display.as_ref().map(|r|r.page.total);
                    #[cfg(feature="experimental-compact-hot-display")] {display_result=display;}
                    #[cfg(not(feature="experimental-compact-hot-display"))] let display_total:Option<usize>=None;
                    let total=if let Some(total)=display_total{total}else if let Some(binding)=cached{
                        #[cfg(feature="experimental-compact-hot-display")] hot_diagnostics::decision(&p,&request,Some(&binding.token),None,hot_diagnostics::Kind::CachedTotal);
                        self.admit_total_with_cancel(&binding.token,panel_cancel)?;
                        #[cfg(test)] { binding.hits.fetch_add(1,Ordering::Relaxed); }
                        binding.total
                    }else{
                        #[cfg(feature="experimental-compact-hot-display")] hot_diagnostics::decision(&p,&request,token.as_ref(),None,hot_diagnostics::Kind::SqlTotal);
                        self.query_with_cancel(&request,panel_cancel)?.total};
                    // Neither token assignment nor a successful Page alone certifies
                    // reconciliation. Commit the independent binding only afterwards.
                    p.total=total;
                    if p.token!=token {
                        p.request=request;p.token=token;
                        let reconciled=self.reconcile_selection(&mut p);
                        #[cfg(test)] let reconciled=total_binding::after_reconcile(reconciled);
                        if let Err(error)=reconciled{p.token=None;return Err(error)}
                    }
                    // Full reads also need a fresh post-reconciliation admission:
                    // optional focus/memory reads may have observed cancellation.
                    if matches!(self.state,LoadState::Complete|LoadState::Empty){
                        let validated=p.token.as_ref().ok_or_else(||QueryFailure::Failure("No complete total token".into()))?;
                        self.admit_total_with_cancel(validated,p.cancel.clone())?;
                    }
                    p.total_binding=if matches!(self.state,LoadState::Complete|LoadState::Empty)&&validated_request.same_total_request(&p.request){
                        p.token.clone().map(|token|TotalBinding::new(token,p.request.clone(),p.total,p.selection.revision,p.total_binding.as_ref()))
                    }else{None};
                }else{p.total_binding=None;
                }
                Ok(())
            })();
            #[cfg(feature="experimental-compact-hot-display")]
            if result.is_err(){p.pending_view=None;p.pending_view_fence=None;}
            match result{
                Err(QueryFailure::Paused)=>{p.total_binding=None;self.dirty=true;self.panels.insert(id,p);continue},
                Err(QueryFailure::Failure(message))=>{p.total_binding=None;p.pending_error.get_or_insert(message);self.panels.insert(id,p);continue},Ok(())=>{}
            }
            p.revision=p.revision.saturating_add(1);
            #[cfg(feature="experimental-compact-hot-display")]
            {p.pending_view_fence=display_result.map(|display|display.fence(&p));}
            p.pending_view=Some(ViewSummary{cache_epoch:0,selection_revision:p.selection.revision,memory_revision:p.selection.memory_revision,
                cached_rows:vec![],metadata:Default::default(),selection_size:p.selection.size(),ticket:p.ticket,
                revision:p.revision,query_generation:p.query_generation,root:RowId(0),root_file:Some(self.root.clone()),
                rows:MAX_PAGE.min(p.total.saturating_sub(p.request.offset)),total:p.total,selected:p.selection.count,state:self.state.clone(),issues:self.issues,unknown:0,
                anchor_index:p.selection.anchor_index,preview_changed:true,primary:p.selection.primary.as_ref().map(|m|(m.id,m.entry.clone())),primary_index:p.selection.primary.as_ref().and_then(|m|m.ordinal.checked_sub(p.request.offset))});
            self.panels.insert(id,p);
        }
        self.finish_restores();
        self.flush_status();
    }
    fn flush_status(&mut self) {
        let ids:Vec<_>=self.panels.keys().copied().collect();
        for id in ids {
            let Some(mut p)=self.panels.remove(&id)else{continue};
            if p._admission_guard.as_ref().is_some_and(|a|a.is_revoked()){
                p.pending_view=None;p.pending_error=None;
                #[cfg(feature="experimental-compact-hot-display")] {p.pending_view_fence=None;}
                self.panels.insert(id,p);continue
            }
            if let Some(message) = p.pending_error.take() {
                if let Err(TrySendError::Full(DirectoryUpdate::Error { message, .. })) =
                    p.reply.try_send(DirectoryUpdate::Error { ticket: p.ticket, message }) { p.pending_error = Some(message); }
            }
            #[cfg(feature="experimental-compact-hot-display")]
            if p.pending_view.is_some(){if let Some(fence)=p.pending_view_fence.as_ref(){
                if let Err(error)=self.check_display_output(&p,fence){
                    fence.rejected(&error,hot_diagnostics::Kind::RejectedView);
                    p.pending_view=None;p.pending_view_fence=None;p.total_binding=None;
                    match error{QueryFailure::Paused=>self.dirty=true,QueryFailure::Failure(message)=>{p.pending_error.get_or_insert(message);}}
                }
            }}
            if let Some(view) = p.pending_view.take() {
                match p.reply.try_send(DirectoryUpdate::View(view)) {
                    Ok(())=>{#[cfg(feature="experimental-compact-hot-display")] if let Some(f)=&p.pending_view_fence{f.record(hot_diagnostics::Kind::DeliveredView);}},
                    Err(TrySendError::Full(DirectoryUpdate::View(view)))=>{p.pending_view=Some(view);#[cfg(feature="experimental-compact-hot-display")] if let Some(f)=&p.pending_view_fence{f.record(hot_diagnostics::Kind::FullView);}},
                    Err(TrySendError::Disconnected(_))=>{#[cfg(feature="experimental-compact-hot-display")] if let Some(f)=&p.pending_view_fence{f.record(hot_diagnostics::Kind::DisconnectedView);}},
                    Err(TrySendError::Full(_))=>unreachable!("View sender returned another variant"),
                }
                #[cfg(feature="experimental-compact-hot-display")]
                if p.pending_view.is_none(){p.pending_view_fence=None;}
            }
            self.panels.insert(id,p);
        }
    }
    #[cfg(any(test,feature="experimental-compact-test-hooks"))]
    fn test_begin_park(&mut self,reply:SyncSender<Result<(),String>>){
        if self.test_park_reply.is_some()||!self.registered||self.stopped||self.build_paused||self.closing.is_some()||self.registered_resuming.is_some()||self.session.capability().is_none()||matches!(self.state,LoadState::Failed(_)){
            let _=reply.try_send(Err("Test park requires an active healthy registered owner".into()));return;
        }
        // Production hard-notice/release paths, with deterministic finite retry
        // scheduling only. Never assign parked or fabricate a native receipt.
        self.retry.explicit();self.hard_notice();self.retry.started();self.hard_notice();
        self.test_park_reply=Some((reply,Instant::now()+Duration::from_secs(20)));
    }
    #[cfg(any(test,feature="experimental-compact-test-hooks"))]
    fn test_poll_park(&mut self){
        let Some((_,deadline))=&self.test_park_reply else{return};
        let result=if self.session.is_released()&&self.registered_parked.is_some()&&self.registered_resuming.is_none()&&self.retry.suspended&&!self.stopped{Some(Ok(()))}
            else if self.stopped||matches!(self.state,LoadState::Failed(_)){Some(Err("Real release did not produce a resumable parked owner".into()))}
            else if Instant::now()>=*deadline{Some(Err("Timed out waiting for real registered close".into()))}else{None};
        if let Some(result)=result{if let Some((reply,_))=self.test_park_reply.take(){let _=reply.try_send(result);}}
    }
    fn close_for_rebuild(&mut self,reply:SyncSender<Result<(),String>>){
        if self.registered&&!self.stopped&&self.session.is_released()
            &&self.registered_parked.is_some()&&self.registered_resuming.is_none()
            &&self.closing.is_none()&&self.clean_pending.is_none()
            &&self.session.release_warning().is_none()&&!matches!(self.state,LoadState::Failed(_))
            &&!self.normal_close_intent.load(Ordering::Acquire)
            &&!self.registered_root_cancel.as_ref().is_some_and(Cancel::is_cancelled) {
            // ParkedRegistered can only follow a successful native close and
            // identity-bound receipt. No Store, scan job or native pins remain.
            // Retire this in-memory continuation, NEVER adopt old Dirty storage
            // or write Clean. Product owner must drain settings and create its
            // separate new namespace before another source can be enabled.
            self.registered_parked.take();self.live_selection.take();self.prepared_panels.clear();
            self.requested=None;self.stopped=true;self.retired_dirty=true;self.revoke_display_grant();
            let _=reply.try_send(Ok(()));return;
        }

        if self.registered && self.stopped && self.retired_dirty && self.session.is_released()
            && self.closing.is_none() && self.clean_pending.is_none()
            && self.registered_parked.is_none() && self.registered_resuming.is_none() {
            // This does not publish Clean or recover the previous database.
            // The caller still drops the actor and drains its settings owner.
            self.prepared_panels.clear();self.requested=None;self.revoke_display_grant();
            let _=reply.try_send(Ok(()));return;
        }
        self.close_normal(reply);
    }
    fn close_normal(&mut self,reply:SyncSender<Result<(),String>>){
        if !self.registered||self.closing.is_some()||self.stopped{let _=reply.try_send(Err("Registered active owner required for normal close".into()));return}
        self.last_stop_class="normal-close-request";self.revoke_display_grant();self.closing=Some(reply);self.prepared_panels.clear();self.requested=None;
        self.normal_close_intent.store(true,Ordering::Release);
        if let Some(cap)=self.session.capability(){let _=self.session.with_source(&cap,|s,_|{s.normal_close.store(true,Ordering::Release);Ok(())});}
        #[cfg(test)] if let Some(hook)=self.before_close.take(){hook();}
        self.session.request_release();
    }
    fn run(&mut self, rx: Receiver<Input>, controls: Receiver<Control>, stop: Arc<AtomicBool>) {
        let (_tx,retirements)=mpsc::sync_channel(1);self.run_with_retirement(rx,controls,retirements,stop)
    }
    fn run_with_retirement(&mut self, rx: Receiver<Input>, controls: Receiver<Control>, retirements:Receiver<panel_admission::Retirement>, stop: Arc<AtomicBool>) {
        while !stop.load(Ordering::Acquire) {
            self.flush_retired_replies();
            for _ in 0..32 {match retirements.try_recv(){Ok(r)=>self.retire_panel(r),Err(_)=>break}}
            if self.overflow.swap(false, Ordering::AcqRel) { self.ingress.note_hard(convergence::HardReason::ActorOverflow);self.ingress.record(Notice::Hard); }
            self.consume_ingress();
            for _ in 0..32 { match self.watch_rx.try_recv() { Ok(e) => self.notification(e), Err(_) => break } }
            if self.monitor_lost() { self.hard_notice(); }
            // Operation guard release, cancellation, management and close never
            // wait for a full UI response receiver or normal query backpressure.
            for _ in 0..16 { match controls.try_recv() { #[cfg(any(test,feature="experimental-compact-test-hooks"))] Ok(Control::ParkForRebuildTest(reply))=>self.test_begin_park(reply), Ok(Control::GlobalPage{ticket,revision,start})=>self.global_page(ticket,revision,start), Ok(Control::CommitPrepared(c))=>self.commit_prepared_panel(c), #[cfg(test)] Ok(Control::BeforeReplyEmit(hold))=>self.pending.before_reply_emit=Some(hold), #[cfg(any(test,feature="experimental-compact-test-hooks"))] Ok(Control::Hold(hold))=>hold.run(&stop), #[cfg(any(test,feature="experimental-compact-test-hooks"))] Ok(Control::PanelEpoch(ticket,reply))=>{let _=reply.try_send(self.panels.get(&ticket.session).filter(|p|p.ticket==ticket).and_then(|p|p.admission_epoch));}, Ok(Control::Command(command)) => self.command(command),Ok(Control::CloseNormal(reply))=>self.close_normal(reply),Ok(Control::CloseForRebuild(reply))=>self.close_for_rebuild(reply), #[cfg(test)] Ok(Control::BeforeClose(hook))=>self.before_close=Some(hook), Err(_) => break } }
            // Controls and notifications precede admission, scan, and GC.
            self.poll_quiet_recovery(Instant::now());
            self.release_and_resume();
            #[cfg(any(test,feature="experimental-compact-test-hooks"))] self.test_poll_park();
            // Commands/notification gaps win over a queued successful terminal.
            for _ in 0..16 {
                for _ in 0..32 {match retirements.try_recv(){Ok(r)=>self.retire_panel(r),Err(_)=>break}}
                if self.pending.len().saturating_add(2) > NORMAL_PENDING_HIGH_WATER { break; }
                match rx.try_recv() {
                Ok(Input::Prepare(p))=>self.prepare_panel(p),
                Ok(Input::Admitted(envelope))=>self.admitted(envelope),
                #[cfg(any(test,feature="experimental-compact-test-hooks"))] Ok(Input::Barrier(reply))=>{let _=reply.try_send(());},
                Ok(Input::Command(command)) => self.command(command),
                #[cfg(test)] Ok(Input::Event(event)) => self.accept(event),
                #[cfg(test)] Ok(Input::BeforePublish(hook)) => {
                    if let Some(cap) = self.session.capability() { let _ = self.session.with_source(&cap, |s, _| { s.publisher.set_before_publish(hook); Ok(()) }); }
                },
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            } }
            for _ in 0..4 { match self.session.try_scan() {
                Ok(Some(event)) => self.accept(event), Ok(None) => break,
                Err(e) => { self.fail(e); self.session.request_release(); break; },
            } }
            self.publish_views();
            let count = self.pending.len();
            #[cfg(feature="experimental-compact-hot-display")]
            {let mut pending=std::mem::take(&mut self.pending);for _ in 0..count{pending.flush_one_display(|f|self.check_queued_display(f));}self.pending=pending;}
            #[cfg(not(feature="experimental-compact-hot-display"))]
            for _ in 0..count { self.pending.flush_one(); }
            self.flush_status();
            // Never drain from accept/publish_views. At most one <=128-row
            // transaction; pause ACK waits for any already-started transaction.
            self.maintenance_tick();
            // Normal input reserves two FIFO responses: a replaced pending memory
            // request plus the current command terminal. Restore completion also
            // observes this same fixed high-water mark.
            // continuous controls only update the two fixed slots per panel.
            assert!(self.pending.len() <= NORMAL_PENDING_HIGH_WATER);
            thread::sleep(Duration::from_millis(5));
        }
        self.session.request_release();
    }
}

/// Pure support check, not filesystem authority or a reusable query token.
/// Caller must still submit through the actor, which repeats all admission.
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum QuerySupportError { Global, RootMismatch, UnsupportedOptions(String) }
pub fn check_query_support(root:&LocatedFile,path:&Path,expected:Option<FileId>,
    scope:Scope,options:&ViewOptions)->Result<(),QuerySupportError>{
    if scope==Scope::Global{return Err(QuerySupportError::Global)}
    if path!=root.path||expected.is_some_and(|id|id!=root.id){return Err(QuerySupportError::RootMismatch)}
    request(options,scope,&root.path).map(|_|()).map_err(QuerySupportError::UnsupportedOptions)
}

fn request(options: &ViewOptions, scope: Scope, root: &Path) -> Result<QueryRequest, String> {
    request_at(options,scope,root,root)
}
/// Actual child identity is checked without widening its requested scope.
fn validate_product_search_directory(root:&LocatedFile,path:&Path,expected:Option<FileId>)->Result<(),String>{
    let (lo,hi)=path_storage::subtree(&root.path);let key=scope_key(path);
    if key!=scope_key(&root.path)&&!(key>=lo&&key<hi){return Err("Search directory is outside registered root".into())}
    let cancel=Cancel::default();let guard=file_reads().enter(path,false,&cancel)?;
    let scope=ReadScope::compact_source(root.path.clone())?;
    let current_root=scope.inspect(&root.path).map_err(error)?;
    if current_root.file!=*root{return Err("Registered root identity changed".into())}
    let current=scope.inspect(path).map_err(error)?;
    if guard.cancel.is_cancelled()||!current.is_dir||current.is_link||current.details.attributes.unwrap_or(0)&0x400!=0||expected.is_some_and(|id|id!=current.file.id){return Err("Search directory identity changed or admission paused".into())}
    Ok(())
}
fn request_at(options: &ViewOptions, scope: Scope, directory: &Path, root: &Path) -> Result<QueryRequest, String> {
    let (conditions, sort, hidden, include_executables) = if let Some(s) = &options.search {
        s.validate()?;
        if s.category.builtin.as_deref()!=Some("All") || !s.category.extensions.is_empty() || s.ranking.secondary_sort.is_some() {
            return Err("Unsupported compact query: non-All category or secondary ranking not integrated".into());
        }
        (Conditions { folder: s.conditions.folder.clone(), extensions: s.conditions.extensions.clone(), size: s.conditions.size.clone(), modified: s.conditions.modified.clone() },
            SearchSort { column: SortColumn::from_id(&s.sort).ok_or("Unsupported sort")?, descending: s.descending }, s.hidden.clone(), s.include_executables)
    } else {
        (Conditions::default(), SearchSort { column: SortColumn::from_id(options.sort.id()).ok_or("Unsupported sort")?, descending: options.descending }, vec![], true)
    };
    let mut request = QueryRequest { smart:None, calendar:None, query: SearchQuery { text: options.query.clone().unwrap_or_default(), flags: query_flags(options), conditions },
        scope, directory: directory.to_path_buf(), filter: options.filter.clone(), sort, grouping: options.grouping,
        show_hidden: options.show_hidden, hidden, include_executables, offset: options.query_offset, limit: MAX_PAGE };
    request.smart=options.search.as_ref().and_then(|s|crate::compact_contract_adapter::SmartRank::new(&request.query,s));
    request.capture_calendar()?;
    // Compile support before opening any candidate read. The placeholder volume
    // is never evaluated; Publisher recompiles with the captured identity. There
    // is deliberately no error-string fallback to the old full-snapshot query.
    let _ = pushed_plan(&request, root, 0)?;
    Ok(request)
}
fn framed_rows(page: CandidatePage) -> Result<Vec<DirectoryRow>, String> {
    let mut rows = Vec::new(); let mut bytes = 1024usize;
    for (id, entry) in page.ids.into_iter().zip(page.entries) {
        let size = serde_json::to_vec(&entry).map_err(error)?.len().checked_add(256).ok_or("Page size overflow")?;
        if size > MAX_FRAME_BYTES - 1024 { return Err("Compact row exceeds production frame budget".into()); }
        if bytes + size > MAX_FRAME_BYTES { break; } bytes += size;
        rows.push(DirectoryRow { tree_lines: None, id: RowId(id), entry, depth: 0, expanded: false, selected: false, available: true, state: LoadState::Complete });
    }
    Ok(rows)
}

#[cfg(test)]
#[path = "compact_runtime_router_tests.rs"]
mod tests;

#[cfg(test)]
#[path="compact_panel_admission_tests.rs"] mod panel_admission_tests;

fn emit(reply:&SyncSender<DirectoryUpdate>,event:DirectoryUpdate,pending:&mut panel_admission::Pending){pending.emit(reply,event)}

#[cfg(test)]mod product_child_query_regressions{
 use super::*;
 #[test]fn child_query_keeps_directory_not_volume_root(){
  let root=Path::new(r"C:\");let child=Path::new(r"C:\Documents");
  let r=request_at(&ViewOptions::default(),Scope::Subtree,child,root).unwrap();
  assert_eq!(r.directory,child);assert_eq!(r.scope,Scope::Subtree);
  assert!(pushed_plan(&r,root,0).is_ok());
 }
 #[test]fn child_identity_admission_rejects_wrong_expected_and_sibling(){
  let root=std::env::temp_dir().join(format!("fm-child-query-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
  std::fs::create_dir_all(root.join("child")).unwrap();std::fs::create_dir(root.join("other")).unwrap();
  let source=fm_platform_windows::inspect(&root).unwrap().file;let child=fm_platform_windows::inspect(&root.join("child")).unwrap().file;let other=fm_platform_windows::inspect(&root.join("other")).unwrap().file;
  validate_product_search_directory(&source,&child.path,Some(child.id)).unwrap();
  assert!(validate_product_search_directory(&source,&child.path,Some(other.id)).is_err());
  assert!(validate_product_search_directory(&source,&root.with_extension("sibling"),None).is_err());
 }
}

#[cfg(test)]mod normal_gui_dto_tests {
 use super::*;
 #[test]fn actual_gui_dto_admits_default_smart_and_usage_without_mutating_options(){
  let mut options:ViewOptions=serde_json::from_str(include_str!("compact_gui_query_fixture.json")).unwrap();
  let before=serde_json::to_vec(&options).unwrap();
  let r=request(&options,Scope::Subtree,Path::new(r"C:\fixture")).unwrap();assert!(r.smart.is_some());
  assert_eq!(serde_json::to_vec(&options).unwrap(),before);
  options.search.as_mut().unwrap().usage.push(fm_contracts::SearchUsageScore{file:FileId{volume:1,object:2},opens:9});
  let changed=request(&options,Scope::Subtree,Path::new(r"C:\fixture")).unwrap();assert!(!r.same_total_request(&changed));
  options.search.as_mut().unwrap().category.name="All localized title".into();assert!(request(&options,Scope::Subtree,Path::new(r"C:\fixture")).is_ok());
  options.search.as_mut().unwrap().category.builtin=Some("Images".into());assert!(request(&options,Scope::Subtree,Path::new(r"C:\fixture")).is_err());
  options.search.as_mut().unwrap().category.builtin=Some("All".into());options.search.as_mut().unwrap().ranking.secondary_sort=Some("size".into());assert!(request(&options,Scope::Subtree,Path::new(r"C:\fixture")).is_err());
 }
 #[test]fn smart_relevance_beats_frequency_and_nonliteral_is_not_invented(){
  let mut o:ViewOptions=serde_json::from_str(include_str!("compact_gui_query_fixture.json")).unwrap();
  let s=o.search.as_mut().unwrap();s.usage.push(fm_contracts::SearchUsageScore{file:FileId{volume:1,object:2},opens:u32::MAX});
  let r=request(&o,Scope::Subtree,Path::new(r"C:\fixture")).unwrap();let rank=r.smart.unwrap();
  assert!(rank.key("needle.txt",false,FileId{volume:1,object:1})<rank.key("needle-prefix.txt",false,FileId{volume:1,object:2}));
  assert!(rank.key("needle-prefix.txt",false,FileId{volume:1,object:2})<rank.key("needle-prefix.txt",false,FileId{volume:1,object:1}));
  o.query_regex=true;assert!(request(&o,Scope::Subtree,Path::new(r"C:\fixture")).unwrap().smart.is_none());
 }
}

// Status only: this cannot resume, cancel, or grant read authority.
fn lifecycle_work_pending(stopped:bool,paused:bool,suspended:bool,failed:bool,requested:bool,loading:bool,maintenance_ready:bool)->bool{
 !stopped&&!paused&&!suspended&&!failed&&(requested||loading||!maintenance_ready)
}
#[cfg(test)]mod released_lifecycle_status_tests{
 use super::*;
 #[test]fn retired_or_suspended_owner_is_not_reported_as_building(){for(stopped,paused,suspended,failed)in[(true,false,false,false),(false,true,false,false),(false,false,true,false),(false,false,false,true)]{assert!(!lifecycle_work_pending(stopped,paused,suspended,failed,true,true,false));}}
 #[test]fn healthy_queued_loading_and_maintenance_still_report_work(){assert!(lifecycle_work_pending(false,false,false,false,true,false,true));assert!(lifecycle_work_pending(false,false,false,false,false,true,true));assert!(lifecycle_work_pending(false,false,false,false,false,false,false));assert!(!lifecycle_work_pending(false,false,false,false,false,false,true));}
}
