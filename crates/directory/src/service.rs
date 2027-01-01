//! One bounded directory actor for all own windows. No resident service process.
use crate::{catalog::branch_projection::{BranchProjection, BranchStamp}, watch::WatchManager};
#[path="stable_selection.rs"] mod stable_selection;
#[path="alphabet_jump_work.rs"] mod alphabet_jump_work;
#[cfg(all(test,windows))] #[path="stable_click_actor_tests.rs"] mod stable_click_actor_tests;
#[path="presentation.rs"] mod presentation;
use crate::read_failure;
#[path="watch_refresh.rs"] mod watch_refresh;
#[path = "received_files.rs"] mod received_files;
#[path="coverage_baseline.rs"] mod coverage_baseline;
#[path="discovery_scope.rs"] mod discovery_scope;
#[cfg(test)] #[path="coverage_baseline_tests.rs"] mod coverage_baseline_tests;
#[path="resolution.rs"] mod resolution;
#[cfg(test)] #[path="sort_service_tests.rs"] mod sort_service_tests;
#[cfg(test)]
#[path="service_expansion_tests.rs"] mod expansion_tests;
#[cfg(test)]
#[path="cache_change_tests.rs"] mod cache_change_tests;
#[cfg(test)]
#[path="service_r4_lifecycle_tests.rs"] mod r4_lifecycle_tests;
#[cfg(test)]
#[path="service_root_lifecycle_tests.rs"] mod root_lifecycle_tests;
#[cfg(test)]
#[path="service_error_delivery_tests.rs"] mod error_delivery_tests;
#[cfg(test)]
#[path="service_restore_query_tests.rs"] mod restore_query_tests;
#[cfg(test)]
#[path="service_r30_selection_tests.rs"] mod r30_selection_tests;
#[cfg(test)]
#[path="service_r30_selection_fresh_tests.rs"] mod r30_selection_fresh_tests;
#[cfg(test)]
#[path="service_r30_capture_selection_tests.rs"] mod r30_capture_selection_tests;
#[cfg(all(test, windows))]
#[path="h74_visibility_tests.rs"] mod h74_visibility_tests;
use crate::{
    catalog::Catalog,
    io_pool::{IoPool, ReadResult},
};
use crate::first_batch::{FirstBatchSession, Ingest, NativeIdentity, ProgressEvent, TemporaryRowId};
use fm_contracts::*;
use notify::RecursiveMode;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
// Exhaustion disables reuse; epochs never wrap and alias a live panel.
static CACHE_EPOCHS: AtomicU64 = AtomicU64::new(1);
static ACTOR_REQUESTS: AtomicU64 = AtomicU64::new(1);
static PROVISIONAL_EPOCHS: AtomicU64 = AtomicU64::new(1);
fn cache_epoch() -> u64 { CACHE_EPOCHS.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1)).unwrap_or(0) }
fn provisional_epoch()->Option<u64>{PROVISIONAL_EPOCHS.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|n|n.checked_add(1)).ok()}
#[derive(Debug)]
pub struct FolderSizePage { pub after: i64, pub done: bool, pub directories: Vec<LocatedFile> }
/// Catalog authorization for retaining an already-admitted size request only.
/// Not a filesystem operation capability. Fields are actor-constructed.
#[derive(Clone,Debug)]
pub struct FolderSizePendingReceipt {
    target_validity: crate::catalog::PendingTargetValidity,
    root_validity: crate::catalog::PendingTargetValidity,
    original: crate::folder_size::Binding,
    accepted: crate::folder_size::Binding,
    request: u64,
    root: LocatedFile,
    target: LocatedFile,
}
impl FolderSizePendingReceipt {
    pub fn matches(&self, original:crate::folder_size::Binding, accepted:crate::folder_size::Binding,
        request:u64, root:&LocatedFile,target:&LocatedFile)->bool {
        self.target_validity.valid() && self.root_validity.valid() && self.original==original && self.accepted.ticket==accepted.ticket
            && self.accepted.revision<=accepted.revision && self.request==request
            && &self.root==root && &self.target==target
    }
}
#[derive(Clone)]
pub struct FileFocus {
    pub file: LocatedFile,
    siblings: Vec<LocatedFile>,
    pub cancel: Cancel,
    pub viewport: Option<FocusViewport>,
    query_generation: u64,
    expires: Instant,
}

#[derive(Clone)]
pub struct FocusViewport {
    pub root: LocatedFile,
    pub anchor: Option<LocatedFile>,
    pub top: usize,
}

impl FileFocus {
    pub fn new(file: LocatedFile, cancel: Cancel, viewport: Option<FocusViewport>) -> Self {
        Self { file, siblings: Vec::new(), cancel, viewport, query_generation: 0, expires: Instant::now() + Duration::from_secs(8) }
    }

    /// A Shell selection is one request. Never apply a partial set if a
    /// path is outside the folder, duplicated or exceeds the actor budget.
    pub fn with_siblings(mut self, siblings: Vec<LocatedFile>) -> Option<Self> {
        if siblings.len() >= DIRECTORY_MARQUEE_LIMIT { return None; }
        let parent = self.file.path.parent()?;
        let mut seen = std::collections::HashSet::new();
        seen.insert(&self.file.path);
        if siblings.iter().any(|file| file.path.parent() != Some(parent) || !seen.insert(&file.path)) {
            return None;
        }
        self.siblings = siblings;
        Some(self)
    }

    pub fn siblings(&self) -> &[LocatedFile] { &self.siblings }

    /// An options change advances the generation even on a plain directory.
    /// Match the requesting view instead of assuming it was the initial one.
    pub fn for_projection(mut self, query_generation: u64) -> Self {
        self.query_generation = query_generation;
        self
    }

    pub fn accepts_projection(&self, query_generation: u64) -> bool {
        self.query_generation == query_generation && self.is_live()
    }

    pub fn is_live(&self) -> bool {
        !self.cancel.is_cancelled() && Instant::now() < self.expires
    }
}

pub enum Command {
    /// Completed file operations from this process, independent of native watches.
    FileOperationChanged {
        paths: Vec<PathBuf>,
        rename: Option<(LocatedFile, LocatedFile)>,
    },
    FolderSizeValidatePending { original:crate::folder_size::Binding,
        binding:crate::folder_size::Binding, request:u64, root:LocatedFile,target:LocatedFile,
        reply:SyncSender<std::result::Result<FolderSizePendingReceipt,String>> },
    /// Read-only jump over the full current visible projection; no selection mutation.
    AlphabetJump { ticket:Ticket, revision:u64, query_generation:u64,
        reply:SyncSender<std::result::Result<crate::alphabet_jump::Sections,String>> },
    Compare { ticket: Ticket, revision: u64, query_generation: u64,
        action: crate::comparison::Action },
    FolderSizeOrder { publication:crate::folder_size_order::Publication, reply:SyncSender<std::result::Result<crate::folder_size_order::Receipt,String>> },
    /// Explicit auto-size discovery; no scan or selection capture.
    FolderSizeCandidates { binding: crate::folder_size::Binding, root: LocatedFile, after: i64,
        reply: SyncSender<std::result::Result<FolderSizePage,String>> },
    Diagnostics { ticket: Ticket, revision: u64, query_generation: u64, request: u64 },
    Open {
        ticket: Ticket,
        path: PathBuf,
        expected: Option<FileId>,
        cancel: Cancel,
        reply: SyncSender<DirectoryUpdate>,
    },
    /// Verified relocation of an existing logical panel; never a navigation.
    Rebind {
        ticket: Ticket,
        previous: LocatedFile,
        bound: LocatedFile,
        cancel: Cancel,
    },
    Refresh {
        ticket: Ticket,
        cancel: Cancel,
    },
    Options {
        ticket: Ticket,
        query_generation: u64,
        options: ViewOptions,
    },
    /// UI-only bounded completion receiver; normal Expand callers stay unchanged.
    ExpandObserved {
        ticket: Ticket, row: RowId, how: Expansion, cancel: Cancel,
        reply: SyncSender<u64>,
    },
    Expand {
        ticket: Ticket,
        row: RowId,
        how: Expansion,
        cancel: Cancel,
    },
    Page {
        ticket: Ticket,
        revision: u64,
        start: usize,
    },
    Anchor {
        ticket: Ticket,
        row: Option<RowId>,
        index: usize,
    },
    Select {
        ticket: Ticket,
        revision: u64,
        selection: SelectionCommand,
        primary: Option<RowId>,
    },
    /// Select an exact item from the next ordinary-directory projection that contains it.
    FocusFile { ticket: Ticket, focus: FileFocus },
    /// Plain single selection bound to the rendered member, never capture authority.
    SelectVisibleRow {
        ticket:Ticket, query_generation:u64, row:RowId, expected:LocatedFile, provisional_epoch:Option<u64>,
        reply:SyncSender<std::result::Result<Option<(u64,RowId)>,String>>,
    },
    /// Explicit checkbox toggle only; never an index, range, drag or Open.
    ToggleVisibleRow {
        ticket:Ticket, revision:u64, query_generation:u64,
        row:RowId, expected:LocatedFile,
    },
    Details {
        ticket: Ticket,
        preview: Ticket,
        row: RowId,
    },
    CaptureMemory {
        ticket: Ticket,
        /// Suspended panels accept None; awake panels require the visible revision.
        revision: Option<u64>,
        request: u64,
        fractional_ratio: f32,
        reply: SyncSender<DirectoryUpdate>,
    },
    /// Verified navigation selection/anchor without resetting tree expansion.
    RestoreSelectionMemory { ticket:Ticket, request:u64, memory:ViewMemory },
    RestoreMemory {
        ticket: Ticket,
        request: u64,
        memory: ViewMemory,
    },
    Capture {
        ticket: Ticket,
        revision: u64,
        request: u64,
        one: Option<RowId>,
        reply: SyncSender<DirectoryUpdate>,
    },
    /// Single directory navigation bound to the rendered identity/version, not a row index.
    /// An unrelated projection revision may advance; no metadata or identity proof is reused.
    CaptureOpenDirectory {
        ticket:Ticket, revision:u64, query_generation:u64, request:u64,
        row:RowId, expected:Entry, reply:SyncSender<DirectoryUpdate>,
    },
    /// Capture the selection observed at dispatch. A whole-selection capture
    /// survives background publication only if its membership and versions agree.
    CaptureSelection {
        ticket: Ticket,
        revision: u64,
        expected_selection_revision: u64,
        request: u64,
        one: Option<RowId>,
        reply: SyncSender<DirectoryUpdate>,
    },
    Close(u64),
}
// Private in-process queue envelope; the public Command/wire protocol is unchanged.
struct QueuedCommand{command:Command,completion:Option<RestoreCompletion>}
impl From<Command> for QueuedCommand{fn from(command:Command)->Self{Self{command,completion:None}}}
struct QueueItem {command:Command,completion:Option<RestoreCompletion>, options:Option<Command>, focus:Option<Command>, close_cancel:Option<Arc<AtomicBool>>,
 #[cfg(feature="experimental-compact-index")] admission:Option<Arc<SessionAdmission>>,
 #[cfg(feature="experimental-compact-test-hooks")] barrier:Option<SyncSender<()>>,
}
impl QueueItem {
 fn commands(self)->[Option<QueuedCommand>;3]{
  if self.close_cancel.as_ref().is_some_and(|flag|flag.load(Ordering::Acquire)){return [None,None,None];}
  if self.options.is_some() && matches!(&self.command,Command::Open{cancel,..} if cancel.is_cancelled()){return [None,None,None];}
  [Some(QueuedCommand{command:self.command,completion:self.completion}),self.options.map(Into::into),self.focus.map(Into::into)]
 }
}

// Opaque one-shot completion, constructed only by scoped admission. Its private
// capacity-one destination is never exposed to the caller. Dropping accepted
// work is an explicit terminal refusal, not loss of the caller's request.
struct RestoreCompletion{ticket:Ticket,request:u64,reply:Option<SyncSender<DirectoryUpdate>>,
 #[cfg(all(test,feature="experimental-compact-test-hooks"))] success_hold:Option<Arc<DispatchGate>>,
}
impl RestoreCompletion{
 fn finish(mut self,event:DirectoryUpdate){
  #[cfg(all(test,feature="experimental-compact-test-hooks"))]
  if matches!(&event,DirectoryUpdate::MemoryRestored{result:Ok(_),..}){if let Some(gate)=self.success_hold.take(){gate.entered.store(true,Ordering::Release);let deadline=Instant::now()+Duration::from_secs(30);while !gate.released.load(Ordering::Acquire)&&Instant::now()<deadline{thread::park_timeout(Duration::from_millis(1));}}}
  if let Some(reply)=self.reply.take(){let _=reply.try_send(event);}
 }
}
impl Drop for RestoreCompletion{fn drop(&mut self){if let Some(reply)=self.reply.take(){let _=reply.try_send(DirectoryUpdate::MemoryRestored{ticket:self.ticket,request:self.request,result:Err("directory restore superseded, deferred capacity exhausted, or cancelled before completion".into())});}}}
fn restore_output(p:&mut Panel,completion:&mut Option<RestoreCompletion>,event:DirectoryUpdate){
 if let Some(completion)=completion.take(){completion.finish(event)}else{output(p,event)}
}

#[derive(Default)]
struct QueuedOpens {
 scoped:bool,
 opens:Vec<(Ticket,std::sync::Weak<AtomicBool>)>,
 #[cfg(feature="experimental-compact-index")] retire:RetireState,
}
impl std::ops::Deref for QueuedOpens{type Target=Vec<(Ticket,std::sync::Weak<AtomicBool>)>;fn deref(&self)->&Self::Target{&self.opens}}
impl std::ops::DerefMut for QueuedOpens{fn deref_mut(&mut self)->&mut Self::Target{&mut self.opens}}
/// Private in-process authority. Neither Clone nor serializable; envelopes hold
/// internal Arc clones. Epochs never reuse, even after a logical retirement ACK.
#[cfg(feature="experimental-compact-index")]
pub struct SessionCap{inner:Arc<SessionAdmission>}
#[cfg(feature="experimental-compact-index")]
impl SessionCap{pub fn ticket(&self)->Ticket{self.inner.ticket}pub fn epoch(&self)->u64{self.inner.epoch}}
#[cfg(feature="experimental-compact-index")]
struct SessionAdmission{
 owner:std::sync::Weak<std::sync::Mutex<QueuedOpens>>,ticket:Ticket,epoch:u64,revoked:AtomicBool,submitted:AtomicBool,superseded:AtomicBool,preparing:AtomicBool,
 reply:std::sync::Mutex<Option<SyncSender<DirectoryUpdate>>>,
}
#[cfg(feature="experimental-compact-index")]
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct RetireAck{pub ticket:Ticket,pub nonce:u64,pub epoch:u64}
#[cfg(feature="experimental-compact-index")]
#[derive(Debug)]
pub enum RetireError{Full,Rejected(String),Disconnected}
#[cfg(feature="experimental-compact-index")]
impl std::fmt::Display for RetireError{fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{write!(f,"{self:?}")}}
#[cfg(feature="experimental-compact-index")]
impl std::error::Error for RetireError{}

#[cfg(feature="experimental-compact-index")]
struct RetireRequest{cap:Arc<SessionAdmission>,nonce:u64,reply:SyncSender<std::result::Result<RetireAck,String>>}
#[cfg(feature="experimental-compact-index")]
#[derive(Default)]
struct RetireState{
 #[cfg(all(windows,feature="experimental-compact-index"))]
 preparations:HashMap<u64,Preparation>,
 #[cfg(all(windows,feature="experimental-compact-index"))]
 commits:std::collections::VecDeque<CommitPreparation>,
 disconnected:bool,next:u64,active:HashMap<u64,std::sync::Weak<SessionAdmission>>,
 pending:std::collections::VecDeque<RetireRequest>,
 installed:HashMap<u64,Arc<SessionAdmission>>,
 // <=32 reserved batches; each <=2*RESPONSE_QUEUE+2 replies (two pending
 // root queues plus one active and one not-yet-delivered restore).
 retire_slots:usize,retired_replies:std::collections::VecDeque<std::collections::VecDeque<(SyncSender<DirectoryUpdate>,DirectoryUpdate)>>,
 relays:std::collections::VecDeque<ScopedRelay>,
 rejected:Option<(SyncSender<DirectoryUpdate>,DirectoryUpdate)>,
 #[cfg(feature="experimental-compact-test-hooks")] hold:Option<Arc<DispatchGate>>,
 #[cfg(all(test,feature="experimental-compact-test-hooks"))] restore_hold:Option<Arc<DispatchGate>>,
 #[cfg(all(test,feature="experimental-compact-test-hooks"))] restore_publication_hold:Option<Arc<DispatchGate>>,
 #[cfg(all(test,feature="experimental-compact-test-hooks"))] restore_success_hold:Option<Arc<DispatchGate>>,
}
#[cfg(all(windows,feature="experimental-compact-index"))]
#[derive(Debug)]
pub struct PreparedReady{pub ticket:Ticket,pub epoch:u64,pub nonce:u64,pub root:LocatedFile,_seal:()}
#[cfg(all(windows,feature="experimental-compact-index"))]
#[derive(Debug)]
pub struct PreparedCommitAck{pub ticket:Ticket,pub epoch:u64,pub nonce:u64,pub root:LocatedFile,_seal:()}
#[cfg(all(windows,feature="experimental-compact-index"))]
struct Preparation{cap:Arc<SessionAdmission>,nonce:u64,cancel:Cancel,options:ViewOptions,qg:u64,
 native:Option<fm_platform_windows::prepared_directory::PreparedDirectory>,ready:Option<SyncSender<Result<PreparedReady,String>>>,failed:bool,signed:bool,committing:bool}
#[cfg(all(windows,feature="experimental-compact-index"))]
struct CommitPreparation{cap:Arc<SessionAdmission>,nonce:u64,reply:SyncSender<Result<PreparedCommitAck,String>>}
#[cfg(all(windows,feature="experimental-compact-index"))]
fn preparation_pending(queue:&Arc<std::sync::Mutex<QueuedOpens>>,ticket:Ticket)->bool{
 queue.lock().ok().is_some_and(|q|q.retire.preparations.values().any(|p|p.cap.ticket==ticket))
}
// Conservative integration gate: prepared native ownership is not equivalent
// to the visible panel map. This does not replace Catalog active-root checks.
fn foreground_retirement_preparations_pending(
 #[cfg(all(windows,feature="experimental-compact-index"))] queue:&Arc<std::sync::Mutex<QueuedOpens>>,
)->bool {
 #[cfg(all(windows,feature="experimental-compact-index"))]
 {queue.lock().map(|q|!q.retire.preparations.is_empty()||!q.retire.commits.is_empty()).unwrap_or(true)}
 #[cfg(not(all(windows,feature="experimental-compact-index")))]
 {false}
}
// One reservation per accepted dedicated reply, independent of request IDs or
// caller sender equality. No worker/thread per request; actor fairly pumps <=128.
#[cfg(feature="experimental-compact-index")]
const SCOPED_REPLY_LIMIT:usize=128;
#[cfg(feature="experimental-compact-index")]
struct DirectoryRelay{cap:Arc<SessionAdmission>,original:SyncSender<DirectoryUpdate>,rx:Receiver<DirectoryUpdate>,pending:Option<DirectoryUpdate>,kind:u8,request:u64,revision:u64}
#[cfg(feature="experimental-compact-index")]
impl DirectoryRelay{
 fn refusal(&self)->DirectoryUpdate{let ticket=self.cap.ticket;let request=self.request;let message="directory scoped request retired, replaced, or disconnected".to_owned();match self.kind{
  0=>DirectoryUpdate::Captured{ticket,request,result:Err(message)},
  1=>DirectoryUpdate::MemoryCaptured{ticket,revision:self.revision,request,result:Err(message)},
  _=>DirectoryUpdate::MemoryRestored{ticket,request,result:Err(message)},
 }}
}
#[cfg(feature="experimental-compact-index")]
fn relay_command(command:&mut Command,cap:&Arc<SessionAdmission>,completion:&mut Option<RestoreCompletion>)->Option<ScopedRelay>{
 match command{
  Command::SelectVisibleRow{reply,..}=>{let(tx,rx)=mpsc::sync_channel(1);let original=std::mem::replace(reply,tx);return Some(ScopedRelay::Selection{cap:cap.clone(),original,rx,pending:None})},
  Command::ExpandObserved{reply,..}=>{let(tx,rx)=mpsc::sync_channel(1);let original=std::mem::replace(reply,tx);return Some(ScopedRelay::Expansion{cap:cap.clone(),original,rx,pending:None})},
  _=>{}
 }
 if matches!(command,Command::RestoreMemory{..}|Command::RestoreSelectionMemory{..}){
  let original=cap.reply.lock().ok()?.as_ref()?.clone();
  let (ticket,request)=match command{Command::RestoreMemory{ticket,request,..}|Command::RestoreSelectionMemory{ticket,request,..}=>(*ticket,*request),_=>unreachable!()};
  let(tx,rx)=mpsc::sync_channel(1);
  *completion=Some(RestoreCompletion{ticket,request,reply:Some(tx),#[cfg(all(test,feature="experimental-compact-test-hooks"))] success_hold:None});
  return Some(ScopedRelay::Directory(DirectoryRelay{cap:cap.clone(),original,rx,pending:None,kind:2,request,revision:0}));
 }

 let(kind,request,revision,reply)=match command{
  Command::Capture{request,reply,..}|Command::CaptureSelection{request,reply,..}|Command::CaptureOpenDirectory{request,reply,..}=>(0,*request,0,reply),
  Command::CaptureMemory{request,revision,reply,..}=>(1,*request,revision.unwrap_or(0),reply),_=>return None,
 };
 let(tx,rx)=mpsc::sync_channel(1);let original=std::mem::replace(reply,tx);
 Some(ScopedRelay::Directory(DirectoryRelay{cap:cap.clone(),original,rx,pending:None,kind,request,revision}))
}
#[cfg(feature="experimental-compact-index")]
enum ScopedRelay{
 Directory(DirectoryRelay),
 Selection{cap:Arc<SessionAdmission>,original:SyncSender<std::result::Result<Option<(u64,RowId)>,String>>,rx:Receiver<std::result::Result<Option<(u64,RowId)>,String>>,pending:Option<std::result::Result<Option<(u64,RowId)>,String>>},
 Expansion{cap:Arc<SessionAdmission>,original:SyncSender<u64>,rx:Receiver<u64>,pending:Option<u64>},
}
#[cfg(feature="experimental-compact-index")]
impl ScopedRelay{
 fn cap(&self)->&Arc<SessionAdmission>{match self{Self::Directory(r)=>&r.cap,Self::Selection{cap,..}|Self::Expansion{cap,..}=>cap}}
 fn restore_success(&self)->bool{matches!(self,Self::Directory(DirectoryRelay{pending:Some(DirectoryUpdate::MemoryRestored{result:Ok(_),..}),..}))}
 fn pump(&mut self)->bool{match self{
  Self::Directory(r)=>r.pump(),
  Self::Selection{cap,original,rx,pending}=>{
   if pending.is_none(){match rx.try_recv(){Ok(v)=>*pending=Some(v),Err(mpsc::TryRecvError::Disconnected)=>*pending=Some(Err("directory scoped selection disconnected".into())),Err(mpsc::TryRecvError::Empty)=>{}}}
   if (cap.revoked.load(Ordering::Acquire)||cap.superseded.load(Ordering::Acquire))&&!matches!(pending,Some(Err(_))){*pending=Some(Err("directory scoped selection retired or replaced".into()));}
   if let Some(v)=pending.take(){match original.try_send(v){Ok(())|Err(mpsc::TrySendError::Disconnected(_))=>return true,Err(mpsc::TrySendError::Full(v))=>*pending=Some(v)}}false
  },
  Self::Expansion{cap,original,rx,pending}=>{
   // Numeric replies have no error variant. Cancellation disconnects, never
   // fabricates a successful revision or waits for the consumer.
   if cap.revoked.load(Ordering::Acquire)||cap.superseded.load(Ordering::Acquire){return true}
   if pending.is_none(){match rx.try_recv(){Ok(v)=>*pending=Some(v),Err(mpsc::TryRecvError::Disconnected)=>return true,Err(mpsc::TryRecvError::Empty)=>{}}}
   if let Some(v)=pending.take(){match original.try_send(v){Ok(())|Err(mpsc::TrySendError::Disconnected(_))=>return true,Err(mpsc::TrySendError::Full(v))=>*pending=Some(v)}}false
  }
 }}
}
#[cfg(feature="experimental-compact-index")]
impl DirectoryRelay{fn pump(&mut self)->bool{
  // Preserve an already completed first error, including one still in the
  // private relay. Revocation invalidates successful data, not failure evidence.
  if self.pending.is_none(){match self.rx.try_recv(){Ok(event)=>self.pending=Some(event),Err(mpsc::TryRecvError::Disconnected)=>self.pending=Some(self.refusal()),Err(mpsc::TryRecvError::Empty)=>{}}}
  if self.cap.revoked.load(Ordering::Acquire)||self.cap.superseded.load(Ordering::Acquire){
   let first_error=matches!(&self.pending,Some(DirectoryUpdate::Captured{result:Err(_),..}|DirectoryUpdate::MemoryCaptured{result:Err(_),..}|DirectoryUpdate::MemoryRestored{result:Err(_),..}));
   if !first_error{self.pending=Some(self.refusal());}
  }
  if let Some(event)=self.pending.take(){match self.original.try_send(event){Ok(())|Err(mpsc::TrySendError::Disconnected(_))=>return true,Err(mpsc::TrySendError::Full(event))=>self.pending=Some(event)}}
 false
}}
#[cfg(feature="experimental-compact-index")]
fn pump_scoped_relays(state:&mut RetireState){
 let n=state.relays.len();for _ in 0..n{let mut relay=state.relays.pop_front().unwrap();if !relay.pump(){state.relays.push_back(relay);}}
}
#[cfg(feature="experimental-compact-index")]
fn cap_ticket(command:&Command)->Option<Ticket>{match command{
 Command::FolderSizeValidatePending{binding,..}=>Some(binding.ticket),
 Command::Page{ticket,..}|Command::Select{ticket,..}|Command::Anchor{ticket,..}|Command::Options{ticket,..}
 |Command::Refresh{ticket,..}|Command::Details{ticket,..}|Command::Capture{ticket,..}|Command::CaptureSelection{ticket,..}
 |Command::CaptureOpenDirectory{ticket,..}|Command::SelectVisibleRow{ticket,..}|Command::FocusFile{ticket,..}|Command::ToggleVisibleRow{ticket,..}|Command::ExpandObserved{ticket,..}|Command::Expand{ticket,..}|Command::Diagnostics{ticket,..}|Command::AlphabetJump{ticket,..}
 |Command::CaptureMemory{ticket,..}|Command::RestoreMemory{ticket,..}|Command::RestoreSelectionMemory{ticket,..}
 |Command::Compare{ticket,..}=>Some(*ticket),_=>None}}

#[cfg(feature="experimental-compact-test-hooks")]
struct DispatchGate{entered:AtomicBool,released:AtomicBool}
#[cfg(feature="experimental-compact-test-hooks")]
pub struct DispatchHold{gate:Arc<DispatchGate>,wake:thread::Thread}
#[cfg(feature="experimental-compact-test-hooks")]
impl DispatchHold{
 pub fn wait_entered(&self,timeout:Duration)->std::result::Result<(),String>{let deadline=Instant::now()+timeout;while !self.gate.entered.load(Ordering::Acquire){if Instant::now()>=deadline{return Err("directory test dispatch hold deadline".into())}thread::sleep(Duration::from_millis(1));}Ok(())}
}
#[cfg(feature="experimental-compact-test-hooks")]
impl Drop for DispatchHold{fn drop(&mut self){self.gate.released.store(true,Ordering::Release);self.wake.unpark();}}
#[cfg(feature="experimental-compact-test-hooks")]
fn test_dispatch_hold(queue:&Arc<std::sync::Mutex<QueuedOpens>>){
 let gate=queue.lock().ok().and_then(|mut q|q.retire.hold.take());
 if let Some(gate)=gate{gate.entered.store(true,Ordering::Release);let deadline=Instant::now()+Duration::from_secs(30);while !gate.released.load(Ordering::Acquire)&&Instant::now()<deadline{thread::park_timeout(Duration::from_millis(1));}}
}
/// Cap-only ordinary-directory support, not a query parser. Legacy literal semantics are unchanged.
#[cfg(feature="experimental-compact-index")]
pub fn check_scoped_options(o:&ViewOptions)->Result<(),String>{
 if o.query_subtree&&o.query.is_none(){return Err("Subtree query requires an explicit name query".into())}
 if o.search.is_some(){return Err("Unsupported scoped directory search snapshot".into())}
 if o.query.is_some()&&!o.filter.is_empty(){return Err("Unsupported scoped directory query with filter".into())}
 if o.query.is_some(){for(requested,name)in [(o.query_case,"case"),(o.query_path,"path"),(o.query_regex,"regex"),(o.query_extended,"extended")]{if requested{return Err(format!("Unsupported scoped directory query semantics: {name}"))}}}
 Ok(())
}
/// Full restore validates the original stored options; selection-only does not request query semantics.
#[cfg(feature="experimental-compact-index")]
pub fn check_scoped_command(c:&Command)->Result<(),String>{
 match c{Command::Options{options,..}=>check_scoped_options(options),Command::RestoreMemory{memory,..}=>check_scoped_options(&memory.options),_=>Ok(())}
}
#[derive(Clone)]
pub struct Client {
    received: Arc<received_files::Pending>,
    size_epoch: crate::catalog::projection_reuse::SizeClock,
    tx: SyncSender<QueueItem>,
    queued_opens: Arc<std::sync::Mutex<QueuedOpens>>,
    wake: thread::Thread,
    closed: Arc<std::sync::Mutex<std::collections::HashSet<u64>>>,
    foreground:Arc<AtomicU64>,
    page_priority:Arc<crate::page_priority235::Manager>,
    presentations:Arc<std::sync::Mutex<presentation::Presentations>>,
    shutdown: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
}
impl Client {
    pub fn start(cache: PathBuf) -> std::result::Result<Self, String> {
        Self::start_with_tag_catalog(cache, None)
    }
    /// Explicit tag source shared with the application's index client; no implicit profile lookup.
    pub fn start_with_tag_catalog(cache: PathBuf, tag_root: Option<PathBuf>) -> std::result::Result<Self, String> {
        Self::start_mode(cache,tag_root,false,false,None)
    }
    /// Interactive directory browsing uses the filesystem's enumerated date
    /// fields. Verification for file operations continues in the normal path.
    pub fn start_for_browsing(cache: PathBuf, tag_root: Option<PathBuf>) -> Result<Self, String> {
        Self::start_mode(cache, tag_root, false, true, None)
    }
    /// Wake the current recipient after admitting the first paintable page of
    /// a browse. The caller still drains the existing bounded reply channel.
    pub fn start_for_browsing_notifying(
        cache: PathBuf, tag_root: Option<PathBuf>, ready: impl Fn(u64) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let wake = BrowseReady { notify: Arc::new(ready), ongoing: false, notify_all: false };
        Self::start_mode(cache, tag_root, false, true, Some(wake))
    }
    /// Notify an interactive viewport after delivering both its first content
    /// and later rows, and after completing selection checks. Notification
    /// follows delivery to the existing bounded reply channel.
    pub fn start_for_browsing_with_delivery(
        cache: PathBuf, tag_root: Option<PathBuf>, notify: impl Fn(u64) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let wake = BrowseReady { notify: Arc::new(notify), ongoing: true, notify_all: false };
        Self::start_mode(cache, tag_root, false, true, Some(wake))
    }
    /// Cap-only from creation: there can be no queued legacy panel command when
    /// scoped authority is issued. Default start remains the legacy service.
    #[cfg(feature="experimental-compact-index")]
    pub fn start_scoped(cache:PathBuf)->std::result::Result<Self,String>{Self::start_scoped_with_tag_catalog(cache,None)}
    #[cfg(feature="experimental-compact-index")]
    pub fn start_scoped_with_tag_catalog(cache:PathBuf,tag_root:Option<PathBuf>)->std::result::Result<Self,String>{Self::start_mode(cache,tag_root,true,false,None)}
    #[cfg(feature="experimental-compact-index")]
    pub fn start_scoped_with_wake(
        cache: PathBuf,
        tag_root: Option<PathBuf>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::result::Result<Self, String> {
        let ready = BrowseReady {
            notify: Arc::new(move |_| wake()),
            ongoing: true,
            notify_all: true,
        };
        Self::start_mode(cache, tag_root, true, true, Some(ready))
    }
    fn start_mode(cache:PathBuf,tag_root:Option<PathBuf>,scoped:bool,interactive_browse:bool,
        browse_ready: Option<BrowseReady>) -> Result<Self, String> {
        if tag_root.as_ref().is_some_and(|p| !p.is_absolute()) {
            return Err("Tag catalog root must be absolute".into());
        }
        let (tx, rx) = mpsc::sync_channel(DIRECTORY_COMMAND_QUEUE);
        let received = Arc::new(received_files::Pending::default());
        let received_worker = received.clone();
        let queued_opens:Arc<std::sync::Mutex<QueuedOpens>>=Arc::new(std::sync::Mutex::new(QueuedOpens{scoped,..Default::default()}));
        #[cfg(feature="experimental-compact-index")] let actor_queued=queued_opens.clone();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let closed = Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));
        let closed_worker = closed.clone();
        let foreground=Arc::new(AtomicU64::new(0));let foreground_worker=foreground.clone();
        let page_priority=crate::page_priority235::Manager::new();let page_worker=page_priority.clone();
        let presentations=Arc::new(std::sync::Mutex::new(presentation::Presentations::default()));let presentations_worker=presentations.clone();
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_worker = shutdown.clone();
        let stopped = Arc::new(AtomicBool::new(false));
        let stopped_worker = stopped.clone();
        thread::Builder::new()
            .name("fm-directory".into())
            .spawn(move || {
                let result = (|| {
                    let lease = CacheLease::open(&cache)?;
                    // The owner lock proves this process owns the disposable cache.
                    // Recreate the database even after a crash/PID reuse left corrupt
                    // pages. Never recover directory state across a watcher gap.
                    for name in [
                        "catalog-v2.sqlite",
                        "catalog-v2.sqlite-journal",
                        "catalog-v2.sqlite-wal",
                        "catalog-v2.sqlite-shm",
                    ] {
                        let file = lease.cache.join(name);
                        match std::fs::symlink_metadata(&file) {
                            Ok(metadata) => {
                                if !metadata.is_file() || metadata.file_type().is_symlink() {
                                    return Err(
                                        "private cache database is not a regular file".into()
                                    );
                                }
                                #[cfg(windows)]
                                {
                                    use std::os::windows::fs::MetadataExt;
                                    if metadata.file_attributes() & 0x400 != 0 {
                                        return Err(
                                            "private cache database is a reparse point".into()
                                        );
                                    }
                                }
                                std::fs::remove_file(file).map_err(|e| e.to_string())?;
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                            Err(e) => return Err(e.to_string()),
                        }
                    }
                    let mut catalog = Catalog::open_with_tag_catalog(&cache.join("catalog-v2.sqlite"), tag_root)?;
                    catalog.native_date_display = interactive_browse && cfg!(windows);
                    if interactive_browse {
                        catalog.enable_browse_retirement();
                    }
                    Ok::<_, String>((Arc::new(lease), catalog))
                })();
                match result {
                    Ok((lease, catalog)) => {
                        let _ = ready_tx.send(Ok((thread::current(), catalog.folder_size_clock())));
                        run(catalog, rx, cache.clone(), closed_worker, lease,foreground_worker,presentations_worker,page_worker,browse_ready,shutdown_worker,received_worker,
                        #[cfg(feature="experimental-compact-index")] actor_queued);
                        stopped_worker.store(true, Ordering::Release);
                    }
                    Err(e) => {
                        stopped_worker.store(true, Ordering::Release);
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let (wake,size_epoch)=ready_rx.recv().map_err(|e| e.to_string())??;
        Ok(Self { tx, closed, wake,foreground,presentations,page_priority,size_epoch,queued_opens,shutdown,stopped,received })
    }
    /// Only call once the receiver has published the final name on disk.
    pub fn received_file(&self, root: &std::path::Path, file: &std::path::Path) {
        if self.received.push(root, file) {
            self.wake.unpark();
        }
    }
    /// Cleanly stop the background directory actor so `Catalog` and `CacheLease`
    /// drop before process exit and delete `directories-v2/process-<pid>`.
    pub fn shutdown_and_wait(&self, timeout: Duration) {
        self.shutdown.store(true, Ordering::Release);
        self.wake.unpark();
        let deadline = Instant::now() + timeout;
        while !self.stopped.load(Ordering::Acquire) && Instant::now() < deadline {
            thread::park_timeout(Duration::from_millis(10));
        }
    }
    /// Actual consumer visibility, never inferred from focus, recent pages, or IO.
    /// Unknown callers retain eager projection; showing a dirty panel wakes and
    /// interrupts old visible SQL through the existing foreground epoch.
    pub fn presentation(&self,ticket:Ticket,visible:bool) {
        if self.queued_opens.lock().map_or(true,|q|q.scoped){return}
        let changed=self.presentations.lock().ok().is_some_and(|mut p|p.report(ticket,visible));
        if changed {
            if visible {self.foreground.fetch_add(1,Ordering::Release);}
            self.wake.unpark();
            if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("directory_presentation_reported",std::path::Path::new(""),serde_json::json!({"ticket":ticket,"visible":visible}));}
        }
    }
    #[cfg(feature="experimental-compact-test-hooks")]
    pub fn test_hold_dispatch(&self)->std::result::Result<DispatchHold,String>{
        let mut q=self.queued_opens.lock().map_err(|e|e.to_string())?;
        if q.retire.disconnected||q.retire.hold.is_some(){return Err("directory hold unavailable".into())}
        let gate=Arc::new(DispatchGate{entered:AtomicBool::new(false),released:AtomicBool::new(false)});
        q.retire.hold=Some(gate.clone());self.wake.unpark();Ok(DispatchHold{gate,wake:self.wake.clone()})
    }
    /// Test-only FIFO consumption barrier; does not promise native I/O quiescence.
    #[cfg(feature="experimental-compact-test-hooks")]
    pub fn test_main_barrier(&self)->std::result::Result<Receiver<()>,String>{
        let(tx,rx)=mpsc::sync_channel(1);
        self.tx.try_send(QueueItem{completion:None,command:Command::Anchor{ticket:Ticket{session:0,lane:Lane::Directory,generation:0},row:None,index:0},options:None,focus:None,close_cancel:None,admission:None,barrier:Some(tx)}).map_err(|e|format!("directory barrier queue unavailable: {e}"))?;
        self.wake.unpark();Ok(rx)
    }
    /// At most 32 currently admitted/retiring caps; no historical session limit.
    #[cfg(feature="experimental-compact-index")]
    pub fn new_session(&self,ticket:Ticket)->std::result::Result<SessionCap,String>{
        if ticket.lane!=Lane::Directory{return Err("directory session lane required".into())}
        let mut q=self.queued_opens.lock().map_err(|e|e.to_string())?;
        if !q.scoped{return Err("session caps require a cap-only directory client".into())}
        q.retire.active.retain(|_,c|c.strong_count()!=0);
        if q.retire.disconnected{return Err("directory actor disconnected".into())}
        if q.retire.active.len()>=32{return Err("directory active session-cap capacity exceeded".into())}
        if q.retire.active.values().filter_map(|c|c.upgrade()).any(|c|c.ticket==ticket&&!c.revoked.load(Ordering::Acquire)){return Err("directory ticket already has a live session cap".into())}
        let epoch=q.retire.next.checked_add(1).ok_or("directory admission epoch exhausted")?;
        let cap=Arc::new(SessionAdmission{owner:Arc::downgrade(&self.queued_opens),ticket,epoch,revoked:AtomicBool::new(false),submitted:AtomicBool::new(false),superseded:AtomicBool::new(false),preparing:AtomicBool::new(false),reply:Default::default()});
        q.retire.next=epoch;q.retire.active.insert(epoch,Arc::downgrade(&cap));Ok(SessionCap{inner:cap})
    }
    #[cfg(feature="experimental-compact-index")]
    fn validate_cap(&self,q:&QueuedOpens,cap:&SessionCap)->std::result::Result<(),String>{
        if !q.scoped{return Err("session caps require a cap-only directory client".into())}
        if q.retire.disconnected{return Err("directory actor disconnected".into())}
        if !cap.inner.owner.ptr_eq(&Arc::downgrade(&self.queued_opens))||cap.inner.revoked.load(Ordering::Acquire)
            ||!q.retire.active.get(&cap.epoch()).is_some_and(|w|w.ptr_eq(&Arc::downgrade(&cap.inner))){return Err("foreign, retired, or inactive directory session cap".into())}Ok(())
    }
    #[cfg(feature="experimental-compact-index")]
    pub fn open_configured_for(&self,cap:&SessionCap,path:PathBuf,expected:Option<FileId>,cancel:Cancel,
        reply:SyncSender<DirectoryUpdate>,query_generation:u64,options:ViewOptions)->std::result::Result<bool,String>{
        check_scoped_options(&options)?;
        if cancel.is_cancelled(){return Err("directory startup cancelled".into())}
        let mut q=self.queued_opens.lock().map_err(|e|e.to_string())?;self.validate_cap(&q,cap)?;
        if self.closed.lock().map_err(|e|e.to_string())?.contains(&cap.ticket().session){return Ok(false)}
        if cap.inner.submitted.load(Ordering::Acquire){return Err("directory cap initial Open already submitted".into())}
        if q.retire.retire_slots>=32{return Ok(false)}
        let mut reply_slot=cap.inner.reply.lock().map_err(|e|e.to_string())?;
        let flag=Arc::new(AtomicBool::new(false));let saved_reply=reply.clone();
        let item=QueueItem{completion:None,command:Command::Open{ticket:cap.ticket(),path,expected,cancel,reply},options:Some(Command::Options{ticket:cap.ticket(),query_generation,options}),focus:None,close_cancel:Some(flag.clone()),admission:Some(cap.inner.clone()),#[cfg(feature="experimental-compact-test-hooks")] barrier:None};
        match self.tx.try_send(item){
            Ok(())=>{cap.inner.submitted.store(true,Ordering::Release);q.retire.retire_slots+=1;*reply_slot=Some(saved_reply);q.retain(|(_,f)|f.strong_count()!=0);q.push((cap.ticket(),Arc::downgrade(&flag)));self.foreground.fetch_add(1,Ordering::Release);self.wake.unpark();Ok(true)},
            Err(mpsc::TrySendError::Full(_))=>Ok(false),Err(mpsc::TrySendError::Disconnected(_))=>Err("directory actor disconnected before startup".into()),
        }
    }
    #[cfg(all(windows,feature="experimental-compact-index"))]
    pub fn prepare_open_for(&self,cap:&SessionCap,nonce:u64,path:PathBuf,expected:Option<FileId>,cancel:Cancel,
        reply:SyncSender<DirectoryUpdate>,query_generation:u64,options:ViewOptions)->std::result::Result<Receiver<Result<PreparedReady,String>>,RetireError>{
        let attempt=(||->Result<Receiver<Result<PreparedReady,String>>,RetireError>{
        check_scoped_options(&options).map_err(RetireError::Rejected)?;
        if nonce==0{return Err(RetireError::Rejected("nonzero preparation nonce required".into()))}
        let (ready_tx,ready_rx)=mpsc::sync_channel(1);
        if cancel.is_cancelled(){return Err(RetireError::Rejected("directory startup cancelled".into()))}
        let mut q=self.queued_opens.lock().map_err(|e|RetireError::Rejected(e.to_string()))?;self.validate_cap(&q,cap).map_err(RetireError::Rejected)?;
        if self.closed.lock().map_err(|e|RetireError::Rejected(e.to_string()))?.contains(&cap.ticket().session){return Err(RetireError::Full)}
        if cap.inner.submitted.load(Ordering::Acquire){return Err(RetireError::Rejected("directory cap initial Open already submitted".into()))}
        if q.retire.installed.contains_key(&cap.ticket().session)||q.retire.active.values().filter_map(|v|v.upgrade()).any(|v|v.epoch!=cap.epoch()&&v.ticket.session==cap.ticket().session&&v.submitted.load(Ordering::Acquire)&&!v.revoked.load(Ordering::Acquire)){return Err(RetireError::Rejected("prepared directory requires an isolated wire session".into()))}
        if q.retire.retire_slots>=32{return Err(RetireError::Full)}
        let mut reply_slot=cap.inner.reply.lock().map_err(|e|RetireError::Rejected(e.to_string()))?;
        let flag=Arc::new(AtomicBool::new(false));let saved_reply=reply.clone();
        let prepare_cancel=cancel.clone();let prepare_options=options.clone();
        let item=QueueItem{completion:None,command:Command::Open{ticket:cap.ticket(),path,expected,cancel,reply},options:Some(Command::Options{ticket:cap.ticket(),query_generation,options}),focus:None,close_cancel:Some(flag.clone()),admission:Some(cap.inner.clone()),#[cfg(feature="experimental-compact-test-hooks")] barrier:None};
        match self.tx.try_send(item){
            Ok(())=>{cap.inner.submitted.store(true,Ordering::Release);q.retire.retire_slots+=1;*reply_slot=Some(saved_reply);q.retain(|(_,f)|f.strong_count()!=0);q.push((cap.ticket(),Arc::downgrade(&flag)));cap.inner.preparing.store(true,Ordering::Release);q.retire.preparations.insert(cap.epoch(),Preparation{cap:cap.inner.clone(),nonce,cancel:prepare_cancel,options:prepare_options,qg:query_generation,native:None,ready:Some(ready_tx),failed:false,signed:false,committing:false});self.foreground.fetch_add(1,Ordering::Release);self.wake.unpark();Ok(ready_rx)},
            Err(mpsc::TrySendError::Full(_))=>Err(RetireError::Full),Err(mpsc::TrySendError::Disconnected(_))=>Err(RetireError::Disconnected),
        }
    })();attempt
    }
    #[cfg(all(windows,feature="experimental-compact-index"))]
    pub fn try_commit_prepared(&self,cap:&SessionCap,nonce:u64)->Result<Receiver<Result<PreparedCommitAck,String>>,RetireError>{
        let mut q=self.queued_opens.lock().map_err(|e|RetireError::Rejected(e.to_string()))?;
        self.validate_cap(&q,cap).map_err(RetireError::Rejected)?;
        if q.retire.commits.len()>=32{return Err(RetireError::Full)}
        let p=q.retire.preparations.get_mut(&cap.epoch()).ok_or_else(||RetireError::Rejected("no prepared directory".into()))?;
        if p.nonce!=nonce||!p.signed||p.failed||p.committing||p.cancel.is_cancelled(){return Err(RetireError::Rejected("directory preparation not commit-ready".into()))}
        let(tx,rx)=mpsc::sync_channel(1);p.committing=true;q.retire.commits.push_back(CommitPreparation{cap:cap.inner.clone(),nonce,reply:tx});drop(q);self.wake.unpark();Ok(rx)
    }
    /// All scoped envelopes retain this exact epoch. Open and Close use their
    /// dedicated admission/retirement methods; unsupported DTOs fail synchronously.
    #[cfg(feature="experimental-compact-index")]
    pub fn send_for(&self,cap:&SessionCap,mut command:Command)->std::result::Result<(),String>{
        check_scoped_command(&command)?;
        if cap_ticket(&command)!=Some(cap.ticket()){return Err("unsupported command or foreign directory ticket".into())}
        let mut q=self.queued_opens.lock().map_err(|e|e.to_string())?;self.validate_cap(&q,cap)?;
        if !cap.inner.submitted.load(Ordering::Acquire){return Err("directory cap has no submitted initial Open".into())}
        #[cfg(all(windows,feature="experimental-compact-index"))]
        if cap.inner.preparing.load(Ordering::Acquire){return Err("directory preparation is not committed".into())}
        let dedicated=matches!(&command,Command::Capture{..}|Command::CaptureSelection{..}|Command::CaptureMemory{..}|Command::CaptureOpenDirectory{..}|Command::SelectVisibleRow{..}|Command::ExpandObserved{..}|Command::RestoreMemory{..}|Command::RestoreSelectionMemory{..});
        if dedicated&&q.retire.relays.len()>=SCOPED_REPLY_LIMIT{return Err("directory dedicated reply capacity full".into())}
        // The admission mutex reserves this checked slot across try_send; on failure
        // the private relay is dropped, on success it is installed before unlocking.
        let mut completion=None;let relay=relay_command(&mut command,&cap.inner,&mut completion);
        if dedicated&&relay.is_none(){return Err("directory reply destination unavailable".into())}
        #[cfg(all(test,feature="experimental-compact-test-hooks"))]
        if let Some(completion)=completion.as_mut(){completion.success_hold=q.retire.restore_success_hold.take();}
        let page=if let Command::Page{ticket,revision,..}=&command{Some((*ticket,*revision))}else{None};
        self.tx.try_send(QueueItem{completion,command,options:None,focus:None,close_cancel:None,admission:Some(cap.inner.clone()),#[cfg(feature="experimental-compact-test-hooks")] barrier:None}).map_err(|e|format!("directory command queue unavailable: {e}"))?;
        if let Some(relay)=relay{q.retire.relays.push_back(relay);}if let Some((t,r))=page{self.page_priority.demand(t,r)}self.wake.unpark();Ok(())
    }
    /// Full does not revoke the cap or consume the nonce. Accepted retirement is
    /// irreversible; the one receiver owns its ACK. ACK does not await native IO.
    #[cfg(feature="experimental-compact-index")]
    pub fn try_retire(&self,cap:&SessionCap,nonce:u64)->std::result::Result<Receiver<std::result::Result<RetireAck,String>>,RetireError>{
        if nonce==0{return Err(RetireError::Rejected("nonzero directory retire nonce required".into()))}
        let mut q=self.queued_opens.lock().map_err(|e|RetireError::Rejected(e.to_string()))?;
        if q.retire.disconnected{return Err(RetireError::Disconnected)}
        self.validate_cap(&q,cap).map_err(RetireError::Rejected)?;
        if q.retire.pending.len()>=32||q.retire.retire_slots>=32{return Err(RetireError::Full)}
        let(tx,rx)=mpsc::sync_channel(1);cap.inner.revoked.store(true,Ordering::Release);q.retire.retire_slots+=1;
        q.retire.pending.push_back(RetireRequest{cap:cap.inner.clone(),nonce,reply:tx});
        drop(q);self.foreground.fetch_add(1,Ordering::Release);self.wake.unpark();Ok(rx)
    }
    /// Saturation fails closed. A node writer changes this even before the next UI View.
    pub fn folder_size_epoch(&self,root:RowId) -> Option<u64> {self.size_epoch.current(root)}
    /// Atomic queue admission only, NOT root validation. Full is retryable and
    /// admits neither half. Existing queue capacity and native IO slots unchanged.
    pub fn open_configured(&self,ticket:Ticket,path:PathBuf,expected:Option<FileId>,
        cancel:Cancel,reply:SyncSender<DirectoryUpdate>,query_generation:u64,options:ViewOptions)
        ->std::result::Result<bool,String> {
        self.open_focused(ticket,path,expected,cancel,reply,query_generation,options,None)
    }
    pub fn open_focused(&self,ticket:Ticket,path:PathBuf,expected:Option<FileId>,
        cancel:Cancel,reply:SyncSender<DirectoryUpdate>,query_generation:u64,options:ViewOptions,
        focus:Option<FileFocus>) ->std::result::Result<bool,String> {
        if cancel.is_cancelled(){return Err("directory startup cancelled".into());}
        let mut queued=self.queued_opens.lock().map_err(|e|e.to_string())?;
        if queued.scoped{return Err("cap-only directory client refuses legacy open".into())}
        queued.retain(|(_,flag)|flag.strong_count()!=0);
        if self.closed.lock().map_err(|e|e.to_string())?.contains(&ticket.session){return Ok(false);}
        let flag=Arc::new(AtomicBool::new(false));
        let item=QueueItem{completion:None,command:Command::Open{ticket,path,expected,cancel,reply},
            options:Some(Command::Options{ticket,query_generation,options}),
            focus:focus.map(|focus| Command::FocusFile{ticket,focus}),close_cancel:Some(flag.clone()),
            #[cfg(feature="experimental-compact-index")] admission:None,#[cfg(feature="experimental-compact-test-hooks")] barrier:None};
        match self.tx.try_send(item){
            Ok(())=>{queued.push((ticket,Arc::downgrade(&flag)));self.foreground.fetch_add(1,Ordering::Release);self.wake.unpark();Ok(true)},
            Err(mpsc::TrySendError::Full(_))=>Ok(false),
            Err(mpsc::TrySendError::Disconnected(_))=>Err("directory actor disconnected before startup".into()),
        }
    }
    /// Admission is all-or-nothing; drive the existing Options handler then the
    /// original proof gate before the directory actor may emit another View.
    pub fn send_options_with_size_order(&self, options:Command, order:Command)->std::result::Result<(),String>{
        if self.queued_opens.lock().map_err(|e|e.to_string())?.scoped {
            return Err("cap-only directory client refuses unscoped ordering".into());
        }
        let matching=matches!((&options,&order), (
            Command::Options{ticket,query_generation,options},
            Command::FolderSizeOrder{publication,..}) if *ticket==publication.binding.ticket
            && *query_generation==publication.query_generation
            && options.sort==SortKey::Size && options.query.is_none() && options.search.is_none()
            && options.index_directory.is_none() && !options.query_subtree
            && !publication.values.is_empty() && publication.values.len()<=crate::folder_size_order::LIMIT);
        if !matching {return Err("Folder-size sort envelope identity mismatch".into());}
        self.tx.try_send(QueueItem{completion:None,command:options,options:Some(order),focus:None,close_cancel:None,
            #[cfg(feature="experimental-compact-index")] admission:None,
            #[cfg(feature="experimental-compact-test-hooks")] barrier:None})
            .map_err(|e|format!("directory sort queue unavailable: {e}"))?;
        self.wake.unpark();Ok(())
    }
    pub fn send(&self, command: Command) -> std::result::Result<(), String> {
        if self.queued_opens.lock().map_err(|e|e.to_string())?.scoped{return Err("cap-only directory client refuses legacy commands".into())}
        if let Command::Close(session) = command {
            // Serialize queue publication against Close; retain no permanent session tombstone.
            let mut queued=self.queued_opens.lock().map_err(|e|e.to_string())?;
            queued.retain(|(_,flag)|flag.strong_count()!=0);
            let mut closed = self.closed.lock().map_err(|e| e.to_string())?;
            if closed.len() >= DIRECTORY_PANELS && !closed.contains(&session) {
                return Err("close queue full".into());
            }
            closed.insert(session);
            for (_,flag) in queued.iter().filter(|(id,_)|id.session==session) {
                if let Some(flag)=flag.upgrade(){flag.store(true,Ordering::Release);}
            }
            drop(closed); drop(queued);
            if let Ok(mut p)=self.presentations.lock(){p.forget(session);}
            self.foreground.fetch_add(1,Ordering::Release);
            self.wake.unpark();
            return Ok(());
        }
        let page=if let Command::Page{ticket,revision,..}=&command{Some((*ticket,*revision))}else{None};
        let foreground=matches!(&command,Command::Open{..});
        let mut queued=if foreground {Some(self.queued_opens.lock().map_err(|e|e.to_string())?)}else{None};
        if let Some(queued)=queued.as_mut(){queued.retain(|(_,flag)|flag.strong_count()!=0);}
        let open_session=if let Command::Open{ticket,..}=&command {Some(*ticket)}else{None};
        let flag=open_session.map(|_|Arc::new(AtomicBool::new(false)));
        let result=self.tx.try_send(QueueItem{completion:None,command,options:None,focus:None,close_cancel:flag.clone(),#[cfg(feature="experimental-compact-index")] admission:None,#[cfg(feature="experimental-compact-test-hooks")] barrier:None}).map_err(|e|format!("directory command queue unavailable: {e}"));
        if result.is_ok(){if let (Some(queued),Some(session),Some(flag))=(queued.as_mut(),open_session,flag.as_ref()){queued.push((session,Arc::downgrade(flag)));}}
        if result.is_ok() {if let Some((ticket,revision))=page{self.page_priority.demand(ticket,revision);}if foreground {self.foreground.fetch_add(1,Ordering::Release);}self.wake.unpark();}
        result
    }
}
/// A private lock file permits pruning only known, inactive own cache directories.
struct CacheLease {
    _file: Option<std::fs::File>,
    cache: PathBuf,
}
impl CacheLease {
    fn lock(path: &std::path::Path, create: bool) -> std::io::Result<std::fs::File> {
        let mut o = std::fs::OpenOptions::new();
        o.read(true).write(true).create(create);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            o.share_mode(0);
        }
        o.open(path)
    }
    fn open(cache: &std::path::Path) -> std::result::Result<Self, String> {
        std::fs::create_dir_all(cache).map_err(|e| e.to_string())?;
        let canonical = cache.canonicalize().map_err(|e| e.to_string())?;
        let lease = Self {
            _file: Some(
                Self::lock(&canonical.join(".owner.lock"), true).map_err(|e| e.to_string())?,
            ),
            cache: canonical.clone(),
        };
        if let Some(parent) = canonical.parent() {
            for item in std::fs::read_dir(parent).map_err(|e| e.to_string())? {
                let Ok(item) = item else {
                    continue;
                };
                let p = item.path();
                if p == canonical {
                    continue;
                }
                let name = item.file_name();
                let name = name.to_string_lossy();
                if !name
                    .strip_prefix("process-")
                    .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
                {
                    continue;
                }
                let Ok(m) = std::fs::symlink_metadata(&p) else {
                    continue;
                };
                if !m.is_dir() || m.file_type().is_symlink() {
                    continue;
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if m.file_attributes() & 0x400 != 0 {
                        continue;
                    }
                }
                if p.parent() != Some(parent) || !p.starts_with(parent) {
                    continue;
                }
                if let Ok(lock) = Self::lock(&p.join(".owner.lock"), false) {
                    // Any process-* directory whose exclusive lock we can acquire
                    // belongs to an already-exited process; reclaim it immediately.
                    drop(lock);
                    let _ = std::fs::remove_dir_all(p);
                }
            }
        }
        Ok(lease)
    }
}
impl Drop for CacheLease {
    fn drop(&mut self) {
        self._file.take();
        // Path was canonicalized at creation; the last owned reader releases this lease.
        let _ = std::fs::remove_dir_all(&self.cache);
    }
}
struct PendingOpen {
    /// Same-session, exact-path hint only. An OS read and identity check are
    /// mandatory, including for edits that supersede a queued replacement.
    predecessor: Option<RowId>,
    id: u64,
    ticket: Ticket,
    path: PathBuf,
    expected: Option<FileId>,
    cancel: Cancel,
    reply: SyncSender<DirectoryUpdate>,
    deferred: Vec<QueuedCommand>,
    pending_error: Option<(u64,String)>,
}
// Keep the one terminal response inside the existing bounded logical-root slot.
// A full UI mailbox may delay a real failure, but must not turn it into silence.
fn retry_root_error(open:&mut PendingOpen,first_attempt:bool)->bool {
    let Some((job,message))=open.pending_error.take() else {return false;};
    let delivery=match open.reply.try_send(DirectoryUpdate::Error{ticket:open.ticket,message:message.clone()}) {
        Ok(())=>"sent",
        Err(mpsc::TrySendError::Full(_))=>{open.pending_error=Some((job,message));"mailbox_full"},
        Err(mpsc::TrySendError::Disconnected(_))=>"disconnected",
    };
    if first_attempt || delivery!="mailbox_full" {
        read_failure::actor("actor_root_error_delivery",&open.path,open.ticket,None,None,
            serde_json::json!({"job":job,"delivery":delivery}));
    }
    delivery=="disconnected"
}
fn discard_root_error(open:&mut PendingOpen,reason:&str) {
    if let Some((job,message))=open.pending_error.take() {
        read_failure::actor("actor_root_error_superseded",&open.path,open.ticket,None,None,
            serde_json::json!({"job":job,"message":message,"reason":reason}));
    }
}
// Retain the logical root after cancellation/failure until Close or a new Open.
// A UI generation can advance before its Refresh/Rebind reaches this actor.
// Dormant roots share the existing eight-panel budget and never retry themselves.
fn suspend_root(reads: &mut Reads, mut open: PendingOpen, reason: &str, message: Option<String>) {
    let job=open.id;
    if fm_contracts::directory_timing::enabled() {
        fm_contracts::directory_timing::emit("actor_root_suspended", &open.path,
            serde_json::json!({"ticket":open.ticket,"job":open.id,"reason":reason}));
    }
    open.cancel.cancel();
    open.id = 0;
    if let Some(message) = message {
        read_failure::actor("actor_root_error",&open.path,open.ticket,None,
            open.deferred.iter().filter_map(|c|match &c.command {Command::Options{query_generation,..}=>Some(*query_generation),_=>None}).max(),
            serde_json::json!({"job":job,"reason":reason,"message":message}));
        open.pending_error=Some((job,message));
        if retry_root_error(&mut open,true) {return;}
    } else {
        discard_root_error(&mut open,reason);
    }
    reads.waiting.insert(open.ticket.session, open);
}
#[derive(Clone)]
struct BrowseReady {
    notify: Arc<dyn Fn(u64) + Send + Sync>,
    ongoing: bool,
    notify_all: bool,
}

struct Reads {
    browse_ready: Option<BrowseReady>,
    alphabet:alphabet_jump_work::State,
    resolution: resolution::State,
    pool: IoPool,
    opens: HashMap<u64, PendingOpen>,
    provisional_opens: HashMap<u64, PendingProvisionalOpen>,
    waiting: std::collections::BTreeMap<u64, PendingOpen>,
    lease: Arc<CacheLease>,
    cache: PathBuf,
    next_stage: u64,
}
struct PendingProvisionalOpen {
    ticket: Ticket,
    query_generation: u64,
    request: u64,
    row: RowId,
    epoch: u64,
    refresh_revision: u64,
    root: LocatedFile,
    expected: Entry,
    require_directory: bool,
    cancel: Cancel,
    session_cancel: Arc<AtomicBool>,
    reply: SyncSender<DirectoryUpdate>,
}
struct PendingRestore {
    completion: Option<RestoreCompletion>,
    selection_only: bool,
    request: u64,
    memory: ViewMemory,
    parents: std::collections::VecDeque<LocatedFile>,
    missing_parents: usize,
    checked_parent: Option<RowId>,
    verification: Option<bool>,
    unavailable_selected: usize,
}
/// Latest disclosure only; channel identity, not a shared memory counter, owns ACK.
struct ExpansionFeedback {row:RowId,expanded:bool,reply:SyncSender<u64>}
impl ExpansionFeedback {
    fn published(slot:&mut Option<Self>,actual:std::result::Result<bool,String>,revision:u64,running:bool,cancelled:bool)->bool {
        let Some(f)=slot.as_ref()else{return false;};
        match actual {
            Ok(expanded) if !cancelled && expanded==f.expanded=>{
                // The corresponding authoritative projection was just output.
                return slot.take().is_some_and(|f|f.reply.try_send(revision).is_ok());
            }
            Err(_)=>{slot.take();}
            _ if cancelled||!running=>{slot.take();}
            _=>{} // accepted Loading has not reached the requested row target
        }
        false
    }
}
struct Panel {
    browse_ready: Option<BrowseReady>,
    first_content_notified: bool,
    disclosure:Option<ExpansionFeedback>,
    published_branch_stamp: Option<BranchStamp>,
    branch_projection: Option<BranchProjection>,
    cache_epoch: u64,
    metadata: MetadataStatus,
    scan_epoch: u64,
    empty_check: Option<crate::io_pool::NameCheck>,
    sort_waiting: bool,
    ticket: Ticket,
    root: RowId,
    path: PathBuf,
    reply: SyncSender<DirectoryUpdate>,
    cancel: Cancel,
    options: ViewOptions,
    revision: u64,
    selection_revision: u64,
    memory_revision: u64,
    refresh_revision: u64,
    recent_pages: std::collections::VecDeque<usize>,
    query_generation: u64,
    anchor: Option<RowId>,
    index: usize,
    dirty: bool,
    projection_dirty: bool,
    page_preempt_spent:Arc<AtomicBool>,
    projected_total: usize,
    unknown: usize,
    running: bool,
    state: LoadState,
    issues: usize,
    preview_changed: bool,
    last_publish: Instant,
    publish_urgent: bool,
    pending: Option<DirectoryUpdate>,
    primary: Option<RowId>,
    file_focus: Option<FileFocus>,
    dead: bool,
    exhaustive: bool,
    restore: Option<PendingRestore>,
    task_error: Option<String>,
    inflight: HashMap<u64, RowId>,
    reuse_expansion: bool,
    first_structure: bool,
    presentation_visible:bool,
    foreground_view_sent:bool,
    has_cached_content:bool,
    coalescing:bool,
    publication_budget:crate::publication_budget::Budget,
    last_scan_progress:Instant,
    watch_recursive: bool,
    coverage: coverage_baseline::Coverage,
    lease_coverage:crate::watch::lease_gap::Coverage,
    provisional: Option<FirstBatchSession<Entry>>,
    provisional_active: bool,
    provisional_publish_pending: bool,
    provisional_watch_generation: Option<u64>,
}

// The actor owns this catalog read. Failed/oversized/aliased snapshots fall back
// to native coverage; they never fail the view or certify an IO identity.
fn publish_watch_interests(c:&Catalog,panels:&HashMap<u64,Panel>,watcher:&Option<WatchManager>){
    let Some(w)=watcher.as_ref()else{return;};let Some(revision)=w.pending_interests()else{return;};
    let mut owners=Vec::new();
    for p in panels.values(){
        let Ok(entry)=c.entry(p.root)else{return;};
        let mut wide=p.watch_recursive||entry.is_link||entry.file.path!=p.path||p.options.query_subtree||p.options.search.is_some();
        // Cached, folded directories are still dependencies of future reuse.
        // Include known membership parents, not only current visible expansion.
        let paths=if wide{Vec::new()}else{match c.watch_interest_paths(p.root){Ok(paths)=>paths,Err(_)=>{wide=true;Vec::new()}}};
        owners.push(crate::watch::interest::Owner::new(p.ticket,p.memory_revision,entry.file,wide,paths,w.interest_intent(p.ticket)));
    }
    w.publish_interests(revision,owners);
}

fn size_event_for(root:&std::path::Path,path:&std::path::Path)->bool {
    let root=fm_contracts::path_key(root);let path=fm_contracts::path_key(path);
    root == path || key_below(&root, &path) || key_below(&path, &root)
}
fn key_below(root: &str, path: &str) -> bool {
    // path_key encodes the separator as a hexadecimal UTF-16 unit.
    path.strip_prefix(root).is_some_and(|tail| tail.starts_with("005c"))
}
fn publication_head(catalog: &Catalog, p: &Panel) -> Result<Option<RowId>, String> {
    let session = p.ticket.session;
    let work = if p.options.query_subtree {
        catalog.next_search_work(session, &[])?
    } else {
        catalog.next_work_at(session, p.index)?
    };
    Ok(work.map(|(row, _)| row))
}

fn recursive_watch(p: &Panel) -> bool { p.watch_recursive || p.options.query_subtree || p.options.search.is_some() }

fn reconcile_file_operation(
    catalog: &mut Catalog,
    panels: &mut HashMap<u64, Panel>,
    paths: Vec<PathBuf>,
    rename: Option<(LocatedFile, LocatedFile)>,
) {
    let renamed = rename
        .and_then(|(source, destination)| catalog.apply_completed_rename(&source, &destination).ok())
        .unwrap_or_default();
    let paths: std::collections::HashSet<_> = paths.into_iter().collect();
    let parents: std::collections::HashSet<_> = paths.iter().filter_map(|path| path.parent()).collect();
    let affected: std::collections::HashSet<_> = paths.iter()
        .flat_map(|path| {
            // The operation often reports both the child and its target directory.
            // A reported parent already covers membership without scanning its parent too.
            if parents.contains(path.as_path()) {
                catalog.directories_at(path)
            } else {
                catalog.affected(path)
            }.unwrap_or_default()
        })
        .collect();
    let clock = catalog.folder_size_clock();
    for panel in panels.values_mut().filter(|panel| !panel.cancel.is_cancelled()) {
        if paths.iter().any(|path| size_event_for(&panel.path, path)) {
            clock.changed(panel.root.0);
            panel.dirty = true;
        }
        let mut refresh = false;
        for &directory in &affected {
            if !catalog.contains(panel.root, directory).unwrap_or(false) {
                continue;
            }
            if renamed.contains(&directory) {
                panel.scan_epoch = panel.scan_epoch.wrapping_add(1);
                panel.dirty = true;
                panel.projection_dirty = true;
                panel.preview_changed = true;
                panel.publish_urgent = true;
            } else if directory == panel.root || recursive_watch(panel) {
                panel.reuse_expansion = false;
                if matches!(catalog.state(directory), Ok(LoadState::Complete | LoadState::Empty)) {
                    let _ = catalog.set_state(directory, LoadState::Unknown);
                }
                if catalog.expanded(panel.ticket.session, directory).unwrap_or(false)
                    && catalog.db_enqueue_refresh(panel.ticket.session, directory).is_ok()
                {
                    refresh = true;
                }
            }
        }
        if refresh {
            panel.running = true;
            panel.dirty = true;
        }
    }
}
fn coverage_target_valid(c:&Catalog,p:&Panel)->bool{
    p.coverage.subtree_target().is_none_or(|(row,file)|c.entry(row).is_ok_and(|entry|entry.file==*file&&entry.is_dir&&!entry.is_link))
}

// Serialize at most the four UI cache pages within the existing frame budget.
// Rows come from the catalog; unresolved rows use the existing deduplicated
// metadata scheduler without requiring a separate UI Page request.
fn snapshot_pages(c: &Catalog, p: &Panel, focus: Option<usize>, reads:&mut Reads) -> Vec<(usize, DirectoryRow)> {
    let mut starts=p.recent_pages.iter().copied().collect::<Vec<_>>();
    // A new panel has no Page requests yet. Publish its first visible page in
    // the authoritative View, instead of requiring a placeholder frame and a
    // second UI -> actor round trip. Restored/changed anchors get the same rule.
    let anchor_page=p.index/DIRECTORY_PAGE*DIRECTORY_PAGE;
    if !starts.contains(&anchor_page){starts.push(anchor_page);}
    starts.sort_by_key(|s| s.abs_diff(p.index));
    if let Some(index) = focus {
        let page = index / DIRECTORY_PAGE * DIRECTORY_PAGE;
        starts.retain(|start| *start != page);
        starts.insert(0, page);
    }
    starts.truncate(DIRECTORY_UI_PAGES);
    let mut rows=Vec::new(); let mut bytes=4096;
    // Serialize to the same wire format for the exact frame bound, reusing
    // the scratch buffer instead of growing a fresh Vec for every row.
    let mut scratch = Vec::new();
    for start in starts {
        let Ok(page)=c.page(p.ticket.session,start) else {continue};
        // Rows inserted into an already cached page also need demand resolution.
        // Existing in-flight observations are deduplicated by file identity/version.
        let _=resolution::page(reads,p,start,&page);
        for (offset,row) in page.into_iter().enumerate() {
            scratch.clear();
            if serde_json::to_writer(&mut scratch, &row).is_err() { return rows; }
            let cost = scratch.len() + 32;
            if bytes+cost>MAX_FRAME_BYTES/2 { return rows; }
            bytes+=cost;rows.push((start+offset,row));
        }
    }
    rows
}

// This uses the complete visible projection rather than the window's paged
// cache. Native file actions still resolve and verify the selected identity.
fn apply_file_focus(catalog: &mut Catalog, panel: &mut Panel, anchor: usize) -> Option<(usize, usize, usize)> {
    let focus = panel.file_focus.take()?;
    if !focus.accepts_projection(panel.query_generation) || panel.cancel.is_cancelled()
        || panel.options.query.is_some() || panel.options.search.is_some()
        || matches!(panel.state, LoadState::Failed(_) | LoadState::Cancelled) {
        return None;
    }
    let Some((row, index)) = catalog.memory_node(panel.root, &focus.file).ok().flatten()
        .and_then(|row| catalog.index_of(panel.ticket.session, row).ok().flatten().map(|index| (row, index))) else {
        panel.file_focus = Some(focus);
        return None;
    };
    let session = panel.ticket.session;
    let count = focus.siblings.len() + 1;
    let command = if focus.siblings.is_empty() {
        SelectionCommand::One { row, toggle: false }
    } else {
        let mut indices = vec![index];
        for file in &focus.siblings {
            let Some(other) = catalog.memory_node(panel.root, file).ok().flatten()
                .and_then(|id| catalog.index_of(session, id).ok().flatten()) else {
                panel.file_focus = Some(focus);
                return None;
            };
            indices.push(other);
        }
        indices.sort_unstable();
        indices.dedup();
        if indices.len() != count || !focus.is_live() { return None; }
        SelectionCommand::Indices { indices, mode: SelectionMode::Replace,
            expected_selection_revision: panel.selection_revision }
    };
    catalog.select(session, command).ok()?;
    panel.selection_revision = panel.selection_revision.wrapping_add(1);
    panel.memory_revision = panel.memory_revision.wrapping_add(1);
    panel.primary = Some(row);
    panel.preview_changed = true;
    let preferred = focus.viewport.filter(|viewport|
        catalog.entry(panel.root).is_ok_and(|entry| entry.file == viewport.root));
    let mut anchor_index = anchor;
    if let Some(viewport) = preferred {
        panel.anchor = viewport.anchor.and_then(|file| catalog.memory_node(panel.root, &file).ok().flatten());
        anchor_index = panel.anchor.and_then(|row| catalog.index_of(session, row).ok().flatten())
            .unwrap_or(viewport.top);
    }
    Some((index, anchor_index, count))
}
fn first_page_order(catalog: &Catalog, panel: &Panel) -> Option<crate::date_first_page::Order> {
    (!panel.watch_recursive).then(|| catalog.native_page_order(&panel.options)).flatten()
}

fn provisional_page(session:&FirstBatchSession<Entry>, start: usize, count: usize,
    order: Option<crate::date_first_page::Order>)->Vec<DirectoryRow>{
    let rows = if let Some(order) = order {
        session.visible_projection_with(start, count, |a, b| order.compare(&a.payload, &a.sort_key, &b.payload, &b.sort_key))
    } else {
        session.visible_projection(start, count, true)
    };
    rows.into_iter().filter_map(|row|{
        let slot=i64::try_from(row.id.slot).ok()?;
        let id=RowId(slot.checked_neg()?);
        let entry=row.entry.payload;
        let available=(!entry.is_dir||!entry.is_link)&&entry.file.id.volume!=0&&entry.file.id.object!=0;
        Some(DirectoryRow{tree_lines: None,id,entry,depth:0,expanded:false,selected:false,available,state:LoadState::Unknown})
    }).collect()
}
fn discard_provisional(p:&mut Panel){
    if let Some(session)=p.provisional.as_mut(){session.cancel();}
    p.provisional=None;p.provisional_active=false;p.provisional_publish_pending=false;p.provisional_watch_generation=None;
}
fn provisional_selection_id(selection:&SelectionCommand)->Option<RowId>{
    match selection{
        SelectionCommand::One{row,..}=>row.0.lt(&0).then_some(*row),
        SelectionCommand::RangeFrom{anchor,..}=>anchor.0.lt(&0).then_some(*anchor),
        _=>None,
    }
}
fn output(p: &mut Panel, event: DirectoryUpdate) {
    let pipeline_key=if fm_contracts::pipeline_timing::enabled(){fm_contracts::pipeline_timing::update_key(&event)}else{None};
    if let Some(k)=pipeline_key{fm_contracts::pipeline_timing::mark(fm_contracts::pipeline_timing::Phase::SendAttempt,Some(k),0);}
    if let DirectoryUpdate::Error{ticket,message}=&event {
        p.disclosure=None;
        read_failure::actor("actor_directory_error",&p.path,*ticket,Some(p.revision),Some(p.query_generation),
            serde_json::json!({"message":message,"current_ticket":p.ticket,"cancelled":p.cancel.is_cancelled()}));
    }
    let view_delivery = if fm_contracts::directory_timing::enabled() {
        if let DirectoryUpdate::View(v) = &event {
            if let Some(root) = &v.root_file {
                fm_contracts::directory_timing::emit("actor_view_published", &root.path,
                    serde_json::json!({"ticket":v.ticket,"query_generation":v.query_generation,"revision":v.revision,
                        "selection_revision":v.selection_revision,"cache_epoch":v.cache_epoch,
                        "state":v.state,"total":v.total,"cached_rows":v.cached_rows.len(),"delivery":"attempt"}));
            }
            Some((v.ticket, v.query_generation, v.revision, v.selection_revision, v.cache_epoch))
        } else { None }
    } else { None };
    // Pages/captures are never silently dropped. UI must drain before commands resume.
    let ready_view=matches!(&event,DirectoryUpdate::View(v) if v.total>0 || !matches!(&v.state,LoadState::Loading|LoadState::Unknown));
    let first_content = p.browse_ready.is_some() && !p.first_content_notified && match &event {
        DirectoryUpdate::ProvisionalRows { rows, .. } => !rows.is_empty(),
        DirectoryUpdate::View(view) => !view.cached_rows.is_empty() || !matches!(view.state, LoadState::Loading | LoadState::Unknown),
        DirectoryUpdate::Error { .. } => true,
        _ => false,
    };
    // A deferred page still needs the normal retry cadence so it cannot
    // immediately request itself again while the I/O slot is busy.
    let viewport_update = matches!(&event, DirectoryUpdate::Page { .. }) || ready_view;
    let result = p.reply.try_send(event);
    if let Some(k)=pipeline_key{use fm_contracts::pipeline_timing::{mark,Phase};mark(match &result{Ok(())=>Phase::Sent,Err(mpsc::TrySendError::Full(_))=>Phase::SendFull,Err(_)=>Phase::SendDisconnected},Some(k),0);}
    if ready_view && result.is_ok(){
        if !p.foreground_view_sent && fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("actor_first_usable_view_sent",&p.path,serde_json::json!({"ticket":p.ticket,"revision":p.revision}));}
        p.foreground_view_sent=true;
    }
    if result.is_ok() && let Some(wake) = p.browse_ready.as_ref()
        && (wake.notify_all || first_content || wake.ongoing && viewport_update && p.presentation_visible)
    {
        (wake.notify)(p.ticket.session);
        p.first_content_notified |= first_content;
        if !wake.ongoing {
            p.browse_ready = None;
        }
    }
    let delivery = match &result {
        Ok(()) => "sent",
        Err(mpsc::TrySendError::Full(_)) => "full",
        Err(mpsc::TrySendError::Disconnected(_)) => "disconnected",
    };
    if let Err(e) = result {
        match e {
            mpsc::TrySendError::Full(e) => p.pending = Some(e),
            mpsc::TrySendError::Disconnected(_) => {
                p.cancel.cancel();
                p.dead = true;
            }
        }
    }
    if let Some((ticket, query_generation, revision, selection_revision, cache_epoch)) = view_delivery {
        fm_contracts::directory_timing::emit("actor_view_send_result", &p.path,
            serde_json::json!({"ticket":ticket,"query_generation":query_generation,"revision":revision,"selection_revision":selection_revision,"cache_epoch":cache_epoch,"delivery":delivery}));
    }
}
// Every command dequeue path uses this boundary. Close sent before a queued
// Open is dispatched must release its slot before that Open's budget check.
fn dispatch_queue_item(item:QueueItem,
    closed:&Arc<std::sync::Mutex<std::collections::HashSet<u64>>>,
    foreground_session:&Arc<AtomicU64>,foreground_open:&mut Option<(u64,Instant)>,
    catalog:&mut Catalog,panels:&mut HashMap<u64,Panel>,watcher:&mut Option<WatchManager>,
    watched:&mut HashMap<PathBuf,usize>,watch_health:&mut bool,reads:&mut Reads,
    #[cfg(feature="experimental-compact-index")] retire_queue:&Arc<std::sync::Mutex<QueuedOpens>>) {
    #[cfg(all(test,windows))] close_order_actor_tests::before_dispatch(&item);
    #[cfg(feature="experimental-compact-index")]
    drain_retire(retire_queue,foreground_session,foreground_open,catalog,panels,watcher,watched,reads);
    let close=closed.lock().map(|mut q|q.drain().collect::<Vec<_>>()).unwrap_or_default();
    for id in close {
        if foreground_session.load(Ordering::Acquire)==id {
            foreground_session.store(0,Ordering::Release);*foreground_open=None;
        }
        #[cfg(feature="experimental-compact-index")] if let Ok(mut q)=retire_queue.lock(){q.retire.installed.remove(&id);}
        handle(Command::Close(id),catalog,panels,watcher,watched,watch_health,reads);
    }
    #[cfg(feature="experimental-compact-test-hooks")]
    if let Some(reply)=&item.barrier{let _=reply.try_send(());return}
    #[cfg(feature="experimental-compact-index")]
    if let Some(cap)=&item.admission{
        let invalid=cap.revoked.load(Ordering::Acquire)||matches!(&item.command,Command::Open{cancel,..} if cancel.is_cancelled())||item.close_cancel.as_ref().is_some_and(|f|f.load(Ordering::Acquire))
          ||(!matches!(&item.command,Command::Open{..})&&!retire_queue.lock().ok().is_some_and(|q|q.retire.installed.get(&cap.ticket.session).is_some_and(|old|old.ticket==cap.ticket&&old.epoch==cap.epoch)));
        if invalid{if matches!(&item.command,Command::Open{..}){if let Ok(mut q)=retire_queue.lock(){q.retire.retire_slots-=1;}}reject_scoped_item(item,retire_queue);return}
    }
    #[cfg(feature="experimental-compact-index")]
    if let Command::Open{ticket,cancel,..}=&item.command{
        if !cancel.is_cancelled()&&!item.close_cancel.as_ref().is_some_and(|f|f.load(Ordering::Acquire)){
        if let Some(cap)=&item.admission{
            let old=retire_queue.lock().ok().and_then(|q|q.retire.installed.get(&ticket.session).cloned());
            let mut refused=std::collections::VecDeque::new();let mut failure=None;
            if let Some(old)=old{old.superseded.store(true,Ordering::Release);let(result,replies)=detach_scoped(&old,foreground_session,foreground_open,catalog,panels,watcher,watched,reads);refused=replies;failure=result.err();}
            if let Ok(mut q)=retire_queue.lock(){q.retire.installed.remove(&ticket.session);if refused.is_empty(){q.retire.retire_slots-=1;}else{q.retire.retired_replies.push_back(refused);}if failure.is_none(){q.retire.installed.insert(ticket.session,cap.clone());}}
            if failure.is_some(){cap.superseded.store(true,Ordering::Release);reject_scoped_item(item,retire_queue);return}
        }else if let Ok(mut q)=retire_queue.lock(){q.retire.installed.remove(&ticket.session);}
        }else if item.admission.is_some(){
            // Cancellation can arrive between the first check and this boundary.
            if let Ok(mut q)=retire_queue.lock(){q.retire.retire_slots-=1;}
            reject_scoped_item(item,retire_queue);return
        }
    }
    #[cfg(feature="experimental-compact-index")] let alphabet_scope=item.admission.clone();
    for command in item.commands().into_iter().flatten(){
        let QueuedCommand{command,completion}=command;
        let command=match command {
            Command::AlphabetJump{ticket,revision,query_generation,reply}=>{
                reads.alphabet.queue(panels,ticket,revision,query_generation,reply,Instant::now(),
                    #[cfg(feature="experimental-compact-index")] alphabet_scope.clone());
                continue;
            }
            command=>QueuedCommand{command,completion},
        };
        if let Command::Open{ticket,..}=&command.command {
            *foreground_open=Some((ticket.session,Instant::now()));
            foreground_session.store(ticket.session,Ordering::Release);
        }
        #[cfg(all(test,feature="experimental-compact-test-hooks"))]
        let is_restore=matches!(&command.command,Command::RestoreMemory{..}|Command::RestoreSelectionMemory{..});
        handle_queued(command,catalog,panels,watcher,watched,watch_health,reads);
        #[cfg(all(test,feature="experimental-compact-test-hooks"))]
        if is_restore{
            let gate=retire_queue.lock().ok().and_then(|mut q|q.retire.restore_hold.take());
            if let Some(gate)=gate{gate.entered.store(true,Ordering::Release);let deadline=Instant::now()+Duration::from_secs(30);while !gate.released.load(Ordering::Acquire)&&Instant::now()<deadline{thread::park_timeout(Duration::from_millis(1));}
                drain_retire(retire_queue,foreground_session,foreground_open,catalog,panels,watcher,watched,reads);
            }
        }
    }
    #[cfg(feature="experimental-compact-index")]
    if let Ok(mut q)=retire_queue.lock(){q.retire.installed.retain(|session,_|panels.contains_key(session)||reads.opens.contains_key(session)||reads.waiting.contains_key(session));}
}


#[cfg(feature="experimental-compact-index")]
struct RetireActorLifetime(Arc<std::sync::Mutex<QueuedOpens>>);
#[cfg(feature="experimental-compact-index")]
impl Drop for RetireActorLifetime{fn drop(&mut self){if let Ok(mut q)=self.0.lock(){q.retire.disconnected=true;#[cfg(all(windows,feature="experimental-compact-index"))]{q.retire.preparations.clear();q.retire.commits.clear();}q.retire.pending.clear();q.retire.rejected.take();q.retire.retired_replies.clear();q.retire.relays.clear();q.retire.installed.clear();q.retire.active.clear();q.retire.retire_slots=0;}}}

#[cfg(feature="experimental-compact-index")]
fn reject_scoped_item(item:QueueItem,queue:&Arc<std::sync::Mutex<QueuedOpens>>){
 if item.completion.is_some(){return} // private completion Drop retains this request

 let cap=item.admission.expect("scoped item");let message="directory session retired or replaced before command execution".to_owned();
 let command=match item.command{
  Command::SelectVisibleRow{reply,..}=>{let _=reply.try_send(Err(message));return},
  Command::ExpandObserved{..}=>return,
  command=>command,
 };
 let ordinary=cap.reply.lock().ok().and_then(|r|r.clone());
 let dedicated=matches!(&command,Command::Capture{..}|Command::CaptureSelection{..}|Command::CaptureMemory{..}|Command::CaptureOpenDirectory{..});
 let pair=match command{
  Command::Capture{ticket,request,reply,..}|Command::CaptureSelection{ticket,request,reply,..}|Command::CaptureOpenDirectory{ticket,request,reply,..}=>(reply,DirectoryUpdate::Captured{ticket,request,result:Err(message)}),
  Command::CaptureMemory{ticket,revision,request,reply,..}=>(reply,DirectoryUpdate::MemoryCaptured{ticket,revision:revision.unwrap_or(0),request,result:Err(message)}),
  Command::RestoreMemory{ticket,request,..}|Command::RestoreSelectionMemory{ticket,request,..}=>{let Some(reply)=ordinary else{return};(reply,DirectoryUpdate::MemoryRestored{ticket,request,result:Err(message)})},
  Command::Open{ticket,reply,..}=>(reply,DirectoryUpdate::Error{ticket,message}),
  _=>{let Some(reply)=ordinary else{return};(reply,DirectoryUpdate::Error{ticket:cap.ticket,message})},
 };
 if dedicated{let _=pair.0.try_send(pair.1);return}
 let mut q=queue.lock().expect("directory retirement state");
 assert!(q.retire.rejected.is_none(),"bounded rejection must drain before next command");q.retire.rejected=Some(pair);drop(q);retry_scoped_rejection(queue);
}
#[cfg(feature="experimental-compact-index")]
fn retry_scoped_rejection(queue:&Arc<std::sync::Mutex<QueuedOpens>>)->bool{
 let Ok(mut q)=queue.lock()else{return false};
 pump_scoped_relays(&mut q.retire);
 let batches=q.retire.retired_replies.len();
 // One attempt per reserved batch per pass, fair even if an old receiver stays Full.
 for _ in 0..batches{
  let mut batch=q.retire.retired_replies.pop_front().unwrap();
  if let Some((reply,event))=batch.pop_front(){if let Err(mpsc::TrySendError::Full(event))=reply.try_send(event){batch.push_front((reply,event));}}
  if batch.is_empty(){q.retire.retire_slots-=1;}else{q.retire.retired_replies.push_back(batch);}
 }
 if let Some((reply,event))=q.retire.rejected.take(){if let Err(mpsc::TrySendError::Full(event))=reply.try_send(event){q.retire.rejected=Some((reply,event));}}
 q.retire.rejected.is_none()
}
#[cfg(feature="experimental-compact-index")]
fn retire_deferred(open:&mut PendingOpen,out:&mut std::collections::VecDeque<(SyncSender<DirectoryUpdate>,DirectoryUpdate)>){
 for queued in open.deferred.drain(..){if queued.completion.is_some(){continue}let command=queued.command;let message="directory session retired before deferred request completed".to_owned();match command{
  Command::RestoreMemory{ticket,request,..}|Command::RestoreSelectionMemory{ticket,request,..}=>out.push_back((open.reply.clone(),DirectoryUpdate::MemoryRestored{ticket,request,result:Err(message)})),
  Command::Capture{ticket,request,reply,..}|Command::CaptureSelection{ticket,request,reply,..}=>out.push_back((reply,DirectoryUpdate::Captured{ticket,request,result:Err(message)})),
  Command::CaptureMemory{ticket,revision,request,reply,..}=>out.push_back((reply,DirectoryUpdate::MemoryCaptured{ticket,revision:revision.unwrap_or(0),request,result:Err(message)})),
  _=>{},
 }}
}
#[cfg(feature="experimental-compact-index")]
fn detach_scoped(cap:&Arc<SessionAdmission>,foreground:&Arc<AtomicU64>,foreground_open:&mut Option<(u64,Instant)>,
 c:&mut Catalog,panels:&mut HashMap<u64,Panel>,watcher:&mut Option<WatchManager>,watched:&mut HashMap<PathBuf,usize>,reads:&mut Reads)
 ->(std::result::Result<(),String>,std::collections::VecDeque<(SyncSender<DirectoryUpdate>,DirectoryUpdate)>){
 let t=cap.ticket;let mut result=Ok(());let mut refused=std::collections::VecDeque::new();

   if reads.waiting.get(&t.session).is_some_and(|p|p.ticket==t){let mut p=reads.waiting.remove(&t.session).unwrap();retire_deferred(&mut p,&mut refused);discard_root_error(&mut p,"precise-retire");p.cancel.cancel();}
   if reads.opens.get(&t.session).is_some_and(|p|p.ticket==t){let mut p=reads.opens.remove(&t.session).unwrap();retire_deferred(&mut p,&mut refused);p.cancel.cancel();}
   let jobs=reads.provisional_opens.iter().filter_map(|(id,p)|(p.ticket==t).then_some(*id)).collect::<Vec<_>>();
   for job in jobs{reads.provisional_opens.remove(&job).unwrap().cancel.cancel();}
   if panels.get(&t.session).is_some_and(|p|p.ticket==t){
    let mut p=panels.remove(&t.session).unwrap();
    if let Some(mut r)=p.restore.take(){let event=DirectoryUpdate::MemoryRestored{ticket:t,request:r.request,result:Err("directory session retired during restore".into())};if let Some(completion)=r.completion.take(){completion.finish(event)}else{refused.push_back((p.reply.clone(),event));}}
    if let Some(DirectoryUpdate::MemoryRestored{ticket,request,..})=p.pending.take(){refused.push_back((p.reply.clone(),DirectoryUpdate::MemoryRestored{ticket,request,result:Err("directory session retired before restore reply delivery".into())}));}
    p.cancel.cancel();discard_provisional(&mut p);
    if let Err(e)=c.close_panel(t.session){result=Err(e.to_string());}
    if let Some(n)=watched.get_mut(&p.path){*n-=1;if *n==0{if let Some(w)=watcher{let _=w.unwatch(&p.path);}watched.remove(&p.path);}}
   }
   if foreground.load(Ordering::Acquire)==t.session{foreground.store(0,Ordering::Release);*foreground_open=None;}
 assert!(refused.len()<=2*RESPONSE_QUEUE+2);(result,refused)
}
#[cfg(feature="experimental-compact-index")]
fn drain_retire(queue:&Arc<std::sync::Mutex<QueuedOpens>>,foreground:&Arc<AtomicU64>,foreground_open:&mut Option<(u64,Instant)>,
 c:&mut Catalog,panels:&mut HashMap<u64,Panel>,watcher:&mut Option<WatchManager>,watched:&mut HashMap<PathBuf,usize>,reads:&mut Reads){
 let requests=match queue.lock(){Ok(mut q)=>q.retire.pending.drain(..).collect::<Vec<_>>(),Err(_)=>return};
 for request in requests{
  let cap=request.cap;let t=cap.ticket;let mut result=Ok(RetireAck{ticket:t,nonce:request.nonce,epoch:cap.epoch});
  let mut refused=std::collections::VecDeque::new();
  let installed=queue.lock().ok().is_some_and(|q|q.retire.installed.get(&t.session).is_some_and(|old|old.ticket==t&&old.epoch==cap.epoch));
  if installed{let(detached,replies)=detach_scoped(&cap,foreground,foreground_open,c,panels,watcher,watched,reads);refused=replies;if let Err(e)=detached{result=Err(e)}}
  if let Ok(mut q)=queue.lock(){
   if q.retire.installed.get(&t.session).is_some_and(|old|old.ticket==t&&old.epoch==cap.epoch){q.retire.installed.remove(&t.session);}
   #[cfg(all(windows,feature="experimental-compact-index"))]
   if let Some(p)=q.retire.preparations.remove(&cap.epoch){p.cancel.cancel();drop(p);}
   q.retire.active.remove(&cap.epoch);
   // Two bounded PendingOpen queues plus one pending and one active restore.
   assert!(refused.len()<=2*RESPONSE_QUEUE+2);
   if refused.is_empty(){q.retire.retire_slots-=1;}else{q.retire.retired_replies.push_back(refused);}
  }
  let _=request.reply.try_send(result);
 }
}
#[cfg(all(windows,feature="experimental-compact-index"))]
fn fail_preparation(queue:&Arc<std::sync::Mutex<QueuedOpens>>,ticket:Ticket,message:&str,wake:Option<&BrowseReady>){
 let mut sent = false;
 if let Ok(mut q)=queue.lock(){if let Some(p)=q.retire.preparations.values_mut().find(|p|p.cap.ticket==ticket){
  p.failed=true;p.cancel.cancel();p.native.take();if let Some(reply)=p.ready.take(){let _=reply.try_send(Err(message.to_owned())); sent = true;}
 }}
 if sent && let Some(w) = wake { (w.notify)(ticket.session); }
}
#[cfg(all(windows,feature="experimental-compact-index"))]
fn advance_preparations(queue:&Arc<std::sync::Mutex<QueuedOpens>>,foreground:&Arc<AtomicU64>,catalog:&mut Catalog,panels:&mut HashMap<u64,Panel>,wake:Option<&BrowseReady>){
 // Remove one record while doing native/SQL verification: never hold admission
 // mutex across native work. The actor alone produces Ready/commit receipts.
 let epochs=queue.lock().map(|q|q.retire.preparations.keys().copied().collect::<Vec<_>>()).unwrap_or_default();
 for epoch in epochs{
  let Some(mut p)=queue.lock().ok().and_then(|mut q|q.retire.preparations.remove(&epoch))else{continue};
  let mut ready_delivery=None;
  let ticket_session = p.cap.ticket.session;
  let failed=if p.failed{None}else if p.cancel.is_cancelled()||p.cap.revoked.load(Ordering::Acquire)||p.cap.superseded.load(Ordering::Acquire)||p.native.as_ref().is_some_and(|n|n.cancelled()){
   Some("prepared directory cancelled before promotion".to_owned())
  }else if !p.signed {if let Some(native)=p.native.as_ref(){
   let result=(||->Result<bool,String>{
    native.verify().map_err(|e|e.to_string())?;
    let panel=panels.get(&p.cap.ticket.session).filter(|v|v.ticket==p.cap.ticket).ok_or("prepared root panel installation failed")?;
    if panel.cancel.is_cancelled()||panel.query_generation!=p.qg||panel.options!=p.options{return Err("prepared initial options were not admitted".into())}
    let expected=foreground.load(Ordering::Acquire);
    catalog.folder_size_order_context(panel.ticket,p.qg);
    let admitted=catalog.project_interruptible(panel.ticket.session,&p.options,None,0,Some(crate::catalog::projection_control::Control{epoch:foreground.clone(),expected,cancel:Some(p.cancel.clone()),page:None}))?;
    if admitted.is_none(){return Ok(false)}
    native.verify().map_err(|e|e.to_string())?;
    if p.cap.revoked.load(Ordering::Acquire)||p.cap.superseded.load(Ordering::Acquire)||p.cancel.is_cancelled(){return Err("prepared directory cancelled before Ready".into())}
    Ok(true)
   })();
   match result{Ok(true)=>{let ready=PreparedReady{ticket:p.cap.ticket,epoch,nonce:p.nonce,root:native.entry().file.clone(),_seal:()};
    if let Some(tx)=p.ready.take(){p.signed=true;ready_delivery=Some((tx,ready));None}else{Some("prepared Ready receiver disconnected".into())}},Ok(false)=>None,Err(e)=>Some(e)}
  }else{None}}else{None};
  let mut notify_ready = false;
  if let Some(message)=failed{p.failed=true;p.cancel.cancel();p.native.take();if let Some(reply)=p.ready.take(){let _=reply.try_send(Err(message)); notify_ready = true;}}
  if let Ok(mut q)=queue.lock(){q.retire.preparations.insert(epoch,p);
   // Record must be visible before the receiver can request commit.
   if let Some((tx,ready))=ready_delivery{
    if tx.try_send(Ok(ready)).is_err(){if let Some(p)=q.retire.preparations.get_mut(&epoch){p.failed=true;p.cancel.cancel();p.native.take();}}
    else { notify_ready = true; }
   }
  }
  if notify_ready && let Some(w) = wake { (w.notify)(ticket_session); }
 }
 let commits=queue.lock().map(|mut q|q.retire.commits.drain(..).collect::<Vec<_>>()).unwrap_or_default();
 for request in commits{
  let epoch=request.cap.epoch;
  let ticket_session=request.cap.ticket.session;
  let p=queue.lock().ok().and_then(|mut q|q.retire.preparations.remove(&epoch));
  let Some(mut p)=p else{let _=request.reply.try_send(Err("prepared directory no longer exists".into())); if let Some(w)=wake{(w.notify)(ticket_session);} continue};
  let result=(||->Result<PreparedCommitAck,String>{
   if !Arc::ptr_eq(&p.cap,&request.cap)||p.nonce!=request.nonce||p.failed||!p.signed||p.cancel.is_cancelled()||p.cap.revoked.load(Ordering::Acquire)||p.cap.superseded.load(Ordering::Acquire){return Err("stale or cancelled prepared directory commit".into())}
   let native=p.native.as_ref().ok_or("missing prepared native directory")?;native.verify().map_err(|e|e.to_string())?;
   let panel=panels.get(&p.cap.ticket.session).filter(|v|v.ticket==p.cap.ticket&&!v.cancel.is_cancelled()).ok_or("prepared panel no longer installed")?;
   if panel.query_generation!=p.qg||panel.options!=p.options{return Err("prepared query changed before commit".into())}
   let installed=queue.lock().ok().is_some_and(|q|q.retire.installed.get(&panel.ticket.session).is_some_and(|c|Arc::ptr_eq(c,&p.cap)));
   if !installed{return Err("prepared cap is no longer installed".into())}
   native.verify().map_err(|e|e.to_string())?;
   if p.cancel.is_cancelled()||p.cap.revoked.load(Ordering::Acquire){return Err("prepared directory cancelled at promotion".into())}
   Ok(PreparedCommitAck{ticket:p.cap.ticket,epoch,nonce:p.nonce,root:native.entry().file.clone(),_seal:()})
  })();
  if result.is_err(){p.failed=true;p.cancel.cancel();p.native.take();if let Ok(mut q)=queue.lock(){q.retire.preparations.insert(epoch,p);}}
  else{ // Same installed panel becomes active; no second path open/inspection.
   p.cap.preparing.store(false,Ordering::Release);
   drop(p); // native pins, then read registration, before successful commit ACK
  }
  let _=request.reply.try_send(result);
  if let Some(w) = wake { (w.notify)(ticket_session); }
 }
}
fn run(
    mut catalog: Catalog,
    rx: Receiver<QueueItem>,
    cache: PathBuf,
    closed: Arc<std::sync::Mutex<std::collections::HashSet<u64>>>,
    lease: Arc<CacheLease>,
    foreground:Arc<AtomicU64>,
    presentations:Arc<std::sync::Mutex<presentation::Presentations>>,
    page_priority:Arc<crate::page_priority235::Manager>,
    browse_ready: Option<BrowseReady>,
    shutdown: Arc<AtomicBool>,
    received: Arc<received_files::Pending>,
    #[cfg(feature="experimental-compact-index")] retire_queue:Arc<std::sync::Mutex<QueuedOpens>>,
) {
    #[cfg(feature="experimental-compact-index")] let _retire_lifetime=RetireActorLifetime(retire_queue.clone());
    let mut panels = HashMap::<u64, Panel>::new();
    let (watch_tx, watch_rx) = mpsc::sync_channel::<notify::Result<notify::Event>>(32);
    let overflow = Arc::new(AtomicBool::new(false));
    let mut watcher = WatchManager::start_with_cache(watch_tx, overflow.clone(),Some(cache.clone()));
    let foreground_session=Arc::new(AtomicU64::new(0));
    let mut reads = Reads {
        browse_ready,
        alphabet:Default::default(),
        resolution: Default::default(),
        pool: IoPool::new().with_foreground(foreground.clone(),foreground_session.clone()).with_stage_pool(cache.clone(),lease.clone()),
        opens: HashMap::new(),
        provisional_opens: HashMap::new(),
        waiting: Default::default(),
        lease,
        cache: cache.clone(),
        next_stage: 0,
    };
    let mut watched = HashMap::<PathBuf, usize>::new();
    let mut watch_health = watcher.is_none();
    let mut panel_watch_health=HashMap::<u64,Option<bool>>::new();
    let mut watch_refresh=HashMap::<u64,watch_refresh::Refresh>::new();
    let mut unscoped_watch_loss=HashMap::<u64,u64>::new();
    let mut foreground_open:Option<(u64,Instant)>=None;
    let mut release_pages_at = None;
    loop {
        if shutdown.load(Ordering::Acquire) {
            break;
        }
        #[cfg(feature="experimental-compact-test-hooks")] test_dispatch_hold(&retire_queue);
        #[cfg(feature="experimental-compact-index")]
        drain_retire(&retire_queue,&foreground_session,&mut foreground_open,&mut catalog,&mut panels,&mut watcher,&mut watched,&mut reads);
        #[cfg(all(windows,feature="experimental-compact-index"))]
        advance_preparations(&retire_queue,&foreground,&mut catalog,&mut panels,reads.browse_ready.as_ref());
        let handled_epoch=foreground.load(Ordering::Acquire);
        reads.alphabet.expire(&panels,Instant::now());
        // A tag revision invalidates ordering only, never directory membership/metadata.
        if panels.values().any(|p| !p.cancel.is_cancelled() && p.options.sort == SortKey::Tags)
            && catalog.poll_tag_sort() {
            for p in panels.values_mut().filter(|p| !p.cancel.is_cancelled() && p.options.sort == SortKey::Tags) {
                p.dirty = true;
                p.projection_dirty = true;
            }
        }
        promote_waiting_roots(&mut reads,#[cfg(all(windows,feature="experimental-compact-index"))] &retire_queue);
        if let Some(w)=&mut watcher {watch_health=w.poll();}
        panel_watch_health.retain(|session,_|panels.contains_key(session));
        unscoped_watch_loss.retain(|session,revision|panels.get(session).is_some_and(|p|p.refresh_revision==*revision));
        watch_refresh.retain(|session,_|panels.contains_key(session));
        for p in panels.values_mut() {
            let unhealthy=if unscoped_watch_loss.contains_key(&p.ticket.session) {Some(true)}
                else {watcher.as_ref().map_or(Some(true),|w|w.registration_status(&p.path).map(|healthy|!healthy))};
            if panel_watch_health.insert(p.ticket.session,unhealthy)!=Some(unhealthy) {
                p.dirty=true;
                if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("watch_state",&p.path,serde_json::json!({"ticket":p.ticket,"unhealthy":unhealthy}));}
            }
        }
        for meta in reads.pool.deadlines() {
            if resolution::deadline(&mut reads,meta.id) { continue; }
            if let Some((id, depth)) = meta.work {
                if let Some(p) = panels
                    .get_mut(&meta.ticket.session)
                    .filter(|p| p.inflight.contains_key(&meta.id))
                {
                    p.inflight.remove(&meta.id);
                    let message = "directory read exceeded its budget (8 seconds without entry progress or 60 seconds total); cancellation requested; OS slot retained until return".to_string();
                    let _ = catalog.set_state(id, LoadState::Failed(message.clone()));
                    let _ = catalog.complete_expansion_work(p.ticket.session, id, depth, false);
                    p.task_error = Some(message);
                    p.dirty = true;
                    p.projection_dirty = true;
                }
            } else if reads
                .opens
                .get(&meta.ticket.session)
                .is_some_and(|p| p.id == meta.id)
            {
                let open = reads.opens.remove(&meta.ticket.session).unwrap();
                let message = (!open.cancel.is_cancelled()).then(||
                    "root read exceeded 8 seconds; cancellation requested; OS slot retained until return".into());
                suspend_root(&mut reads, open, "deadline", message);
            } else if let Some(pending)=reads.provisional_opens.remove(&meta.id) {
                let _=pending.reply.send(DirectoryUpdate::Captured{ticket:pending.ticket,request:pending.request,
                    result:Err("provisional directory verification exceeded the read deadline".into())});
            }
        }
        let progress_updates=reads.pool.drain_progress();
        let had_scan_progress=!progress_updates.is_empty();
        for update in progress_updates {
            let meta=update.meta;
            let Some(p)=panels.get_mut(&meta.ticket.session).filter(|p|p.ticket==meta.ticket
                &&p.provisional_active&&!p.cancel.is_cancelled()
                &&p.inflight.contains_key(&meta.id)
                &&meta.work.is_some_and(|(row,_)|row==p.root))else{continue;};
            let Some(session)=p.provisional.as_mut()else{continue;};
            let is_batch=matches!(&update.event,ProgressEvent::Batch{..});
            match session.ingest(update.event) {
            Ingest::Accepted(count) if is_batch&&count>0=>{
                p.provisional_publish_pending=true;
                // Preserve the first native page before a fast Catalog commit can
                // retire the provisional scanner. The initial View remains first.
                if p.pending.is_none()&&!p.projection_dirty {
                    let update=p.provisional.as_ref().and_then(|session|{
                        let root=catalog.entry(p.root).ok()?.file;
                        let identity=NativeIdentity{volume:root.id.volume,file:root.id.object as u128};
                        (identity==session.root_identity()).then(||DirectoryUpdate::ProvisionalRows{
                        provisional_epoch:session.epoch(),
                            ticket:p.ticket,revision:p.revision,query_generation:p.query_generation,root,
                            rows:provisional_page(session,0,crate::date_first_page::ROWS,first_page_order(&catalog,p)),total_seen:session.row_count(),
                        })
                    });
                    if let Some(update)=update {
                        p.provisional_publish_pending=false;
                        output(p,update);
                    }
                }
            }
                Ingest::Accepted(_)|Ingest::WrongBrowse|Ingest::StaleEpoch|Ingest::WrongRoot
                |Ingest::Cancelled|Ingest::InvalidParent|Ingest::AfterFinish=>{}
            }
        }
        // Reordering while all four slots hold lower siblings must not strand
        // an unread new first branch. Recycle only a completed private stage;
        // keep its queued intent, native cancellation and resource limits.
        let ready = {
        // Catalog work is immutable until the result-application loop below.
        // Share its ordered head across speculative recycling and ready checks.
        let mut frontier = crate::frontier_snapshot::FrontierSnapshot::new();
        for p in panels.values_mut() {
            if reads.pool.available(){break;}
            if p.cancel.is_cancelled(){continue;}
            if let Ok(Some(head))=frontier.head(p.ticket.session, || publication_head(&catalog, p)) {
                if !reads.pool.claimed_rows().contains(&head) {
                    if let Some(meta)=reads.pool.release_speculative(p.ticket) {p.inflight.remove(&meta.id);}
                }
            }
        }
        reads.pool.drain_when(|ready| {
            let meta=ready.meta;
            let Some((row,depth))=meta.work else{return true};
            let Some(p)=panels.get(&meta.ticket.session) else{return true};
            if p.ticket!=meta.ticket || p.cancel.is_cancelled() || !p.inflight.contains_key(&meta.id) {return true;}
            // A pending initial View or a full mailbox can defer sending the
            // ingested page. Leave its result in the existing slot until then.
            if row==p.root && p.provisional_active && p.provisional_publish_pending {return false;}
            if depth==0 {return true;} // Refresh does not expand the view.
            // Completed look-ahead reads retain their reservation until the
            // current visible frontier has been published.
            frontier.head(meta.ticket.session, || publication_head(&catalog, p))
                .map_or(true,|head|head.is_none_or(|id|id==row))
        })
        }; // Never carry cached heads across catalog mutations.
        let read_progress=!ready.is_empty()||had_scan_progress;
        for ready in ready {
            let meta = ready.meta;
            let trace=ready.trace.clone();
            if let Some(pending)=reads.provisional_opens.remove(&meta.id){
                let slot=pending.row.0.checked_neg().and_then(|slot|u64::try_from(slot).ok());
                let current=panels.get(&pending.ticket.session).filter(|p|p.ticket==pending.ticket
                    &&p.query_generation==pending.query_generation&&p.refresh_revision==pending.refresh_revision
                    &&!p.cancel.is_cancelled()&&!pending.session_cancel.load(Ordering::Acquire)&&p.provisional.as_ref().is_some_and(|session|{
                        session.epoch()==pending.epoch&&slot.is_some_and(|slot|session.row(TemporaryRowId{
                            browse_id:pending.ticket.session,epoch:pending.epoch,slot
                        }).is_some_and(|row|row.payload.file==pending.expected.file))
                    })).is_some_and(|p|catalog.entry(p.root).is_ok_and(|root|root.file.id==pending.root.id));
                let result=if !current||pending.cancel.is_cancelled()||pending.session_cancel.load(Ordering::Acquire)||ready.interrupted(){
                    Err("directory open context or identity changed; no operation".into())
                }else{match ready.result{
                    Ok(ReadResult::ProvisionalOpen(entry)) if entry.file.id==pending.expected.file.id
                        &&entry.file.path==pending.expected.file.path&&entry.is_dir==pending.expected.is_dir
                        &&entry.is_link==pending.expected.is_link
                        &&(!pending.require_directory||(entry.is_dir&&!entry.is_link))=>Ok(vec![entry.file]),
                    Ok(ReadResult::ProvisionalOpen(_))=>Err("provisional directory identity changed".into()),
                    Ok(_)=>Err("invalid provisional directory verification response".into()),
                    Err(error)=>Err(error),
                }};
                let _=pending.reply.send(DirectoryUpdate::Captured{ticket:pending.ticket,request:pending.request,result});
                continue;
            }
            if reads.resolution.owns(meta.id) { resolution::ready(&mut reads,ready); continue; }
            if ready.interrupted() {
                trace.event("read_result_discarded",serde_json::json!({"reason":"read lease interrupted","returned_error":ready.result.as_ref().err()}));
                if let Some(p) = panels
                    .get_mut(&meta.ticket.session)
                    .filter(|p| p.inflight.contains_key(&meta.id) && !p.cancel.is_cancelled())
                {
                    if meta.work.is_some_and(|(row,_)|row==p.root)&&p.provisional_active{
                        let root=meta.work.and_then(|_|catalog.entry(p.root).ok());
                        let next=provisional_epoch();
                        if let (Some(root),Some(epoch))=(root,next){
                            if let Some(session)=p.provisional.as_mut(){session.cancel();}
                            p.provisional=Some(FirstBatchSession::new(p.ticket.session,epoch,
                                NativeIdentity{volume:root.file.id.volume,file:root.file.id.object as u128},
                                Arc::new(AtomicBool::new(false))));
                            p.provisional_publish_pending=true;
                        }else{discard_provisional(p);}
                    }
                    p.inflight.remove(&meta.id);
                    // Keep the queued work and current private snapshot. Admission resumes after mutation.
                    p.running = true;
                } else if reads
                    .opens
                    .get(&meta.ticket.session)
                    .is_some_and(|p| p.id == meta.id)
                {
                    let open = reads.opens.remove(&meta.ticket.session).unwrap();
                    let message = (!open.cancel.is_cancelled()).then(||
                        "root read interrupted by a captured operation; reopen after completion".into());
                    suspend_root(&mut reads, open, "interrupted", message);
                }
                continue; // Drops the staged scan/handle before its read guard.
            }
            if let Some((id, depth)) = meta.work {
                // Preserve access observations whenever any containing recursive,
                // query or access-sort panel needs them. Ordinary root-only views
                // retain the last handle-verified blob for the same content version.
                let track_access=panels.values().any(|p| catalog.contains(p.root,id).unwrap_or(false)
                    && (recursive_watch(p) || p.root!=id || crate::watch::scope::access_sensitive(&p.options)));
                let mut changed = false;
                if let Some(p) = panels.get_mut(&meta.ticket.session).filter(|p| {
                    p.ticket == meta.ticket
                        && p.inflight.contains_key(&meta.id)
                        && !p.cancel.is_cancelled()
                }) {
                    p.inflight.remove(&meta.id);
                    let was_expanded=catalog.expanded(p.ticket.session,id).unwrap_or(false);
                    let branch_scan = p.branch_projection.as_ref().is_some_and(|branch| {
                        branch.accepts_scan(id, depth, catalog.branch_stamp(&p.options))
                    });
                    let mut checked = None;
                    let (scanned,frontier)=match ready.result {
                        Ok(ReadResult::NoNameMatch(stage, check)) => {
                            checked = Some(check);
                            catalog.apply_scan_and_frontier(id,stage,&p.cancel,track_access,p.ticket.session,depth)
                        }
                        Ok(ReadResult::Scan(stage))=>catalog.apply_scan_and_frontier(id,stage,&p.cancel,track_access,p.ticket.session,depth),
                        Ok(_)=>(Err("invalid read response".into()),crate::catalog::FrontierPublication::Separate),
                        Err(e)=>(Err(e),crate::catalog::FrontierPublication::Separate),
                    };
                    if branch_scan && matches!(&scanned, Ok(crate::catalog::ScanPublication::Applied(_))) {
                        if let (Some(branch), Some(stamp)) = (&mut p.branch_projection, catalog.branch_stamp(&p.options)) {
                            branch.scan_committed(stamp);
                        }
                    }
                    if let Err(e)=&scanned {
                        if frontier!=crate::catalog::FrontierPublication::Separate {
                            // A failed atomic publication must not retire its frontier in
                            // another transaction or repeatedly re-admit the same failed job.
                            // Existing cancellation drain publishes the genuine task error.
                            let mut message=e.clone();
                            if frontier==crate::catalog::FrontierPublication::AtomicPending {
                                // Retain existing failed-refresh semantics: unverified
                                // cached rows cannot survive as a fresh directory result.
                                if let Err(cleanup)=catalog.discard_failed_navigation_refresh(id) {
                                    message=format!("{message}; failed cached-view cleanup: {cleanup}");
                                }
                                if let Err(state)=catalog.set_state(id,LoadState::Failed(message.clone())) {
                                    message=format!("{message}; failed error-state publication: {state}");
                                }
                            }
                            p.task_error=Some(message);p.cancel.cancel();p.dirty=true;p.projection_dirty=true;
                            if frontier==crate::catalog::FrontierPublication::Committed {
                                // DETACH may fail after membership and frontier are already durable.
                                // Refresh other affected projections without retiring the work twice
                                // or hiding the origin's real error. Uncertain containment is dirty.
                                for peer in panels.values_mut() {
                                    if peer.ticket.session!=meta.ticket.session
                                        && catalog.contains(peer.root,id).unwrap_or(true) {
                                        peer.scan_epoch=peer.scan_epoch.wrapping_add(1);
                                        peer.dirty=true;
                                        peer.projection_dirty=true;
                                        peer.preview_changed=true;
                                    }
                                }
                            }
                            continue;
                        }
                    }
                    if id==p.root {
                        if let Some(w)=&mut watcher {watch_health=w.poll();}
                        if let Ok(root)=catalog.entry(p.root) {
                            let owner=crate::watch::lease_gap::Owner{ticket:p.ticket,memory_revision:p.memory_revision,root:p.root,identity:root.file.id};
                            let healthy=watcher.as_ref().and_then(|w|w.request(&p.path)).and_then(|(g,h)|(h==Some(true)).then_some(g));
                            let success=matches!(&scanned,Ok(crate::catalog::ScanPublication::Applied(_))) && !p.cancel.is_cancelled()
                                && matches!(catalog.state(id),Ok(LoadState::Complete|LoadState::Empty));
                            let lease_refresh=p.lease_coverage.finish(owner,meta.id,success,healthy);
                            if lease_refresh {
                                watch_refresh.entry(p.ticket.session).or_default().request(None,Instant::now());
                            }
                            if let Some(provisional)=p.provisional.as_mut(){
                                let catalog_complete=matches!(&scanned,Ok(crate::catalog::ScanPublication::Applied(_)))
                                    &&matches!(catalog.state(id),Ok(LoadState::Complete|LoadState::Empty));
                                let stable=p.provisional_watch_generation.is_some_and(|generation|Some(generation)==healthy)
                                    &&!lease_refresh
                                    &&!watch_refresh.get(&p.ticket.session).is_some_and(|refresh|refresh.pending());
                                let commit=if catalog_complete{Ok(())}else{Err(format!("Catalog scan ended as {:?}",catalog.state(id).unwrap_or(LoadState::Unknown)))};
                                let root=NativeIdentity{volume:root.file.id.volume,file:root.file.id.object as u128};
                                let epoch=provisional.epoch();
                                let _=provisional.catalog_committed(epoch,root,commit,stable);
                            }
                        }
                    }
                    trace.event("read_result_applied",serde_json::json!({"current_ticket":p.ticket,
                        "current_revision":p.revision,"current_query_generation":p.query_generation,
                        "publication":scanned.as_ref().ok().map(|outcome|outcome.kind()),
                        "returned_error":scanned.as_ref().err()}));
                    fm_contracts::pipeline_timing::mark(fm_contracts::pipeline_timing::Phase::ScanApplied,Some(fm_contracts::pipeline_timing::Key::new(p.ticket,p.revision)),0);
                    p.publication_budget.scanned();
                    changed = match &scanned {Ok(crate::catalog::ScanPublication::Applied(changed))=>*changed,Ok(_)=>false,Err(_)=>true};
                    p.scan_epoch=p.scan_epoch.wrapping_add(1);
                    if id == p.root && matches!(&scanned, Ok(crate::catalog::ScanPublication::Applied(_))) {
                        // The opened root has arrived. Subsequent child completions
                        // must not repeatedly interrupt this query's own projection.
                        // Explicit navigation and edits still preempt it as usual.
                        if p.options.query_subtree
                            && foreground_open.is_some_and(|(s, _)| s == p.ticket.session)
                        {
                            foreground_session.store(0, Ordering::Release);
                            foreground_open = None;
                        }
                        p.empty_check = checked;
                        if p.empty_check.is_some() {
                            p.dirty = true;
                            p.projection_dirty = true;
                            p.publish_urgent = true;
                        }
                    }
                    let descend = match scanned {
                        Ok(crate::catalog::ScanPublication::Cancelled|crate::catalog::ScanPublication::Superseded)=>{
                            // Cancellation drain below forces the terminal View. A
                            // superseded node keeps its queue intent for a fresh read.
                            // Neither disposition is an I/O failure or a completed scan.
                            if id==p.root&&p.provisional_active {
                                if p.cancel.is_cancelled(){discard_provisional(p);}
                                else if let (Ok(root),Some(epoch))=(catalog.entry(p.root),provisional_epoch()) {
                                    if let Some(session)=p.provisional.as_mut(){session.cancel();}
                                    p.provisional=Some(FirstBatchSession::new(p.ticket.session,epoch,
                                        NativeIdentity{volume:root.file.id.volume,file:root.file.id.object as u128},
                                        Arc::new(AtomicBool::new(false))));
                                    p.provisional_publish_pending=false;p.provisional_watch_generation=None;
                                }else{discard_provisional(p);}
                            }
                            continue;
                        }
                        Ok(crate::catalog::ScanPublication::Applied(_)) => {
                            matches!(
                                catalog.state(id),
                                Ok(LoadState::Complete | LoadState::Empty | LoadState::Partial(_))
                            ) && catalog.entry(id).is_ok_and(|e| !e.is_link)
                        }
                        Err(mut e) => {
                            if let Err(cleanup)=catalog.discard_failed_navigation_refresh(id) {
                                e=format!("{e}; failed cached-view cleanup: {cleanup}");
                            }
                            p.task_error = Some(e.clone());
                            let _ = catalog.set_state(id, LoadState::Failed(e));
                            false
                        }
                    };
                    if frontier!=crate::catalog::FrontierPublication::Committed {
                        if let Err(e)=catalog.complete_expansion_work(p.ticket.session,id,depth,descend) {
                            p.task_error=Some(e);p.cancel.cancel();p.dirty=true;p.projection_dirty=true;continue;
                        }
                    }
                    let expansion_changed=depth!=0 && !was_expanded;
                    p.publish_urgent |= p.first_structure && (changed || expansion_changed);
                    p.preview_changed |= changed;
                    p.dirty |= changed || expansion_changed;
                    p.projection_dirty |= changed || expansion_changed;
                    if fm_contracts::directory_timing::enabled() {
                        fm_contracts::directory_timing::emit("actor_scan_applied", &p.path,
                            serde_json::json!({"ticket":p.ticket,"node":id,"changed":changed,"expansion_changed":expansion_changed}));
                    }
                } else {
                    let disposition=if panels.get(&meta.ticket.session).is_some_and(|p|p.ticket==meta.ticket&&p.cancel.is_cancelled()){
                        crate::catalog::ScanPublication::Cancelled
                    }else{crate::catalog::ScanPublication::Superseded};
                    trace.event("read_result_discarded",serde_json::json!({"reason":"scan ticket, job, or cancellation binding changed",
                        "publication":disposition.kind(),"current_ticket":panels.get(&meta.ticket.session).map(|p|p.ticket),"returned_error":ready.result.as_ref().err()}));
                }
                if changed {
                    for p in panels.values_mut() {
                        if catalog.contains(p.root, id).unwrap_or(false) {
                            p.scan_epoch=p.scan_epoch.wrapping_add(1);
                            p.dirty = true;
                            p.projection_dirty = true;
                            p.preview_changed = true;
                        }
                    }
                }
            } else if reads
                .opens
                .get(&meta.ticket.session)
                .is_some_and(|p| p.id == meta.id && p.ticket == meta.ticket)
            {
                let open = reads.opens.remove(&meta.ticket.session).unwrap();
                if !open.cancel.is_cancelled() {
                    trace.event("read_result_selected",serde_json::json!({"operation":"install_root","returned_error":ready.result.as_ref().err()}));
                    #[cfg(all(windows,feature="experimental-compact-index"))]
                    let root_result=match ready.result{
                        Ok(ReadResult::PreparedRoot(native))=>{let entry=native.entry().clone();
                            if let Ok(mut q)=retire_queue.lock(){if let Some(prep)=q.retire.preparations.values_mut().find(|p|p.cap.ticket==meta.ticket&&!p.failed){prep.native=Some(native);}}
                            Ok(ReadResult::Root(entry))},other=>other,
                    };
                    #[cfg(not(all(windows,feature="experimental-compact-index")))]
                    let root_result=ready.result;
                    match root_result {
                        Ok(ReadResult::Root(entry)) => {
                            let deferred = install_panel(
                                open,
                                entry,
                                &mut catalog,
                                &mut panels,
                                &mut watcher,
                                &mut watched,
                                &mut watch_health,
                                &mut reads,
                            );
                            for command in deferred {
                                handle_queued(
                                    command,
                                    &mut catalog,
                                    &mut panels,
                                    &mut watcher,
                                    &mut watched,
                                    &mut watch_health,
                                    &mut reads,
                                );
                            }
                        }
                        Err(message) => {
                            #[cfg(all(windows,feature="experimental-compact-index"))]
                            fail_preparation(&retire_queue,meta.ticket,&message,reads.browse_ready.as_ref());
                            suspend_root(&mut reads, open, "failed", Some(message));
                        }
                        _ => {}
                    }
                } else {
                    trace.event("read_result_discarded",serde_json::json!({"reason":"root request cancelled","returned_error":ready.result.as_ref().err()}));
                    suspend_root(&mut reads, open, "cancelled", None);
                }
            } else {
                trace.event("read_result_discarded",serde_json::json!({"reason":"root job or ticket superseded","returned_error":ready.result.as_ref().err()}));
            }
        }
        let mut close = closed
            .lock()
            .map(|mut q| q.drain().collect::<Vec<_>>())
            .unwrap_or_default();
        close.extend(panels.iter().filter_map(|(id, p)| p.dead.then_some(*id)));
        for id in close {
            if panels.contains_key(&id) {
                release_pages_at = Some(Instant::now() + Duration::from_secs(3));
            }
            #[cfg(feature="experimental-compact-index")] if let Ok(mut q)=retire_queue.lock(){q.retire.installed.remove(&id);}
            if foreground_session.load(Ordering::Acquire)==id {foreground_session.store(0,Ordering::Release);foreground_open=None;}
            handle(
                Command::Close(id),
                &mut catalog,
                &mut panels,
                &mut watcher,
                &mut watched,
                &mut watch_health,
                &mut reads,
            );
        }
        #[cfg(feature="experimental-compact-index")]
        drain_retire(&retire_queue,&foreground_session,&mut foreground_open,&mut catalog,&mut panels,&mut watcher,&mut watched,&mut reads);
        let mut blocked = false;
        #[cfg(feature="experimental-compact-index")] {blocked|=!retry_scoped_rejection(&retire_queue);}
        for p in panels.values_mut() {
            if let Some(e) = p.pending.take() {
                output(p, e);
                if p.pending.is_some() {
                    blocked = true;
                }
            }
            if p.pending.is_none()&&p.provisional_publish_pending&&!p.projection_dirty
                &&!p.cancel.is_cancelled()&&p.provisional_active {
                let update=p.provisional.as_ref().and_then(|session|{
                    let root=catalog.entry(p.root).ok()?.file;
                    let identity=NativeIdentity{volume:root.id.volume,file:root.id.object as u128};
                    (identity==session.root_identity()).then(||DirectoryUpdate::ProvisionalRows{
                        provisional_epoch:session.epoch(),
                        ticket:p.ticket,revision:p.revision,query_generation:p.query_generation,root,
                        rows:provisional_page(session,0,crate::date_first_page::ROWS,first_page_order(&catalog,p)),total_seen:session.row_count(),
                    })
                });
                p.provisional_publish_pending=false;
                if let Some(update)=update{output(p,update);if p.pending.is_some(){blocked=true;}}
            }
        }
        // drain() recycled completed native reservations after the loop's first
        // root admission pass. Offer them to waiting roots before background
        // metadata or tree work can refill all four slots again.
        promote_waiting_roots(&mut reads,#[cfg(all(windows,feature="experimental-compact-index"))] &retire_queue);
        resolution::pump(&mut catalog,&mut panels,&mut reads);
        blocked |= panels.values().any(|p|p.pending.is_some());
        if !blocked {
            match rx.try_recv() {
                Ok(item)=>{dispatch_queue_item(item,&closed,&foreground_session,&mut foreground_open,&mut catalog,&mut panels,&mut watcher,&mut watched,&mut watch_health,&mut reads,
                #[cfg(feature="experimental-compact-index")] &retire_queue);},
                Err(mpsc::TryRecvError::Disconnected)=>break,
                Err(mpsc::TryRecvError::Empty) if !read_progress=>{
                    // Commands and completed IO enqueue first, then unpark this
                    // owner. Keep timed fallbacks for watcher health/deadlines.
                    let alphabet_ready=foreground_open.is_none()&&reads.opens.is_empty()&&reads.waiting.is_empty()
                        &&reads.alphabet.wants_slice(&panels,Instant::now())
                        &&!foreground_retirement_preparations_pending(#[cfg(all(windows,feature="experimental-compact-index"))] &retire_queue);
                    let wait_ms=if alphabet_ready {0}else if catalog.foreground_retirement_pending() && !foreground_retirement_preparations_pending(#[cfg(all(windows,feature="experimental-compact-index"))] &retire_queue) && reads.waiting.is_empty() && reads.opens.is_empty() && panels.values().all(|p|p.foreground_view_sent && !p.projection_dirty && !p.dirty && p.pending.is_none()){0}else if reads.opens.is_empty() && !reads.resolution.busy() && panels.values().all(|p|!p.running) {
                        // Open commands and read completions unpark the actor directly.
                        // When all panels are clean and idle, back off to 250ms.
                        if reads.waiting.is_empty()
                            && panels.values().all(|p| !p.dirty && !p.projection_dirty && p.pending.is_none())
                        {
                            250
                        } else {
                            25
                        }
                    }else{2};
                    if release_pages_at.is_some_and(|at| Instant::now() >= at)
                        && wait_ms >= 25
                        && foreground_open.is_none()
                        && reads.waiting.is_empty()
                        && panels.values().all(|p| !p.dirty && !p.projection_dirty)
                    {
                        release_pages_at = None;
                        let released = catalog.release_page_cache().is_ok();
                        if fm_contracts::directory_timing::enabled() {
                            fm_contracts::directory_timing::emit("catalog_idle_page_release", std::path::Path::new(""),
                                serde_json::json!({"released":released,"panels":panels.len()}));
                        }
                    }
                    let began=fm_contracts::directory_timing::enabled().then(Instant::now);
                    thread::park_timeout(Duration::from_millis(wait_ms));
                    let command=rx.try_recv();
                    if let Some(began)=began {fm_contracts::directory_timing::emit("actor_command_wait",std::path::Path::new(""),serde_json::json!({"requested_ms":wait_ms,"duration_ms":began.elapsed().as_secs_f64()*1000.,"command_received":command.is_ok(),"wake_mode":"event_or_timeout"}));}
                    match command {
                        Ok(item)=>{dispatch_queue_item(item,&closed,&foreground_session,&mut foreground_open,&mut catalog,&mut panels,&mut watcher,&mut watched,&mut watch_health,&mut reads,
                #[cfg(feature="experimental-compact-index")] &retire_queue);},
                        Err(mpsc::TryRecvError::Disconnected)=>break,
                        Err(mpsc::TryRecvError::Empty)=>{}
                    }
                }
                // A completed read already made progress: publish it and start
                // the next queued directory without another timer wait.
                Err(mpsc::TryRecvError::Empty)=>{}
            }
        } else {
            thread::park_timeout(Duration::from_millis(5));
            continue;
        }
        // Drain only the bounded public command queue, preserving FIFO. Never
        // interleave a full background projection between Open and its Options.
        let mut public_queue_empty=false;
        for _ in 0..DIRECTORY_COMMAND_QUEUE {
            #[cfg(feature="experimental-compact-index")] if !retry_scoped_rejection(&retire_queue){break}
            let item=match rx.try_recv(){
                Ok(item)=>item,
                Err(mpsc::TryRecvError::Empty)=>{public_queue_empty=true;break;}
                Err(mpsc::TryRecvError::Disconnected)=>break,
            };
            dispatch_queue_item(item,&closed,&foreground_session,&mut foreground_open,&mut catalog,&mut panels,&mut watcher,&mut watched,&mut watch_health,&mut reads,
                #[cfg(feature="experimental-compact-index")] &retire_queue);
        }
        promote_waiting_roots(&mut reads,#[cfg(all(windows,feature="experimental-compact-index"))] &retire_queue);
        if foreground.load(Ordering::Acquire)!=handled_epoch {continue;}
        // A shared root is recursive if any panel needs descendants. Mode changes
        // retain the native unwatch barrier and trigger bounded gap recovery.
        if let Some(w)=&mut watcher {
            let mut scopes=HashMap::<PathBuf,bool>::new();
            for p in panels.values() {*scopes.entry(p.path.clone()).or_default() |= recursive_watch(p);}
            for (path,recursive) in scopes {if w.watch(&path,if recursive {RecursiveMode::Recursive} else {RecursiveMode::NonRecursive}).is_err() {watch_health=true;}}
        }
        publish_watch_interests(&catalog,&panels,&watcher);
        let mut changed = std::collections::HashSet::new();
        let receive_overflow = received.merge(&catalog, &mut panels, &mut changed);
        for _ in 0..32 {
            let Ok(event) = watch_rx.try_recv() else {
                break;
            };
            match event {
                Ok(e) => {
                    #[cfg(test)] if cache_change_tests::suppress(&e.paths) { continue; }
                    #[cfg(test)] cache_change_tests::observe(&e.paths);
                    if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("watch_event",std::path::Path::new(""),serde_json::json!({"kind":format!("{:?}",e.kind),"paths":e.paths}));}
                    // A native event may concern a descendant not materialized in the catalog.
                    let clock=catalog.folder_size_clock();
                    for panel in panels.values_mut() {
                        if e.paths.iter().any(|path|!path.starts_with(&cache)&&size_event_for(&panel.path,path)) {
                            clock.changed(panel.root.0);panel.dirty=true;
                        }
                    }
                    for path in e.paths {
                        if path.starts_with(&cache) {
                            continue;
                        }
                        if let Ok(ids) = catalog.affected(&path) {
                            changed.extend(ids);
                        }
                    }
                }
                Err(_) => {}
            }
        }
        let _=overflow.swap(false,Ordering::AcqRel); // legacy index monitor signal
        let (overflow_roots,mode_gaps,unscoped)=watcher.as_ref().map(|w|w.take_directory_losses()).unwrap_or_default();
        let lease_gaps=watcher.as_ref().map(|w|w.take_lease_gaps()).unwrap_or_default();
        let clock=catalog.folder_size_clock();
        for panel in panels.values_mut() {
            if unscoped||overflow_roots.contains(&panel.path)||mode_gaps.contains_key(&panel.path)||lease_gaps.contains_key(&panel.path) {
                clock.changed(panel.root.0);panel.dirty=true;
            }
        }
        if let Some(w)=watcher.as_ref(){w.report_ingress(unscoped||!overflow_roots.is_empty());}
        if fm_contracts::directory_timing::enabled() && (unscoped || !overflow_roots.is_empty() || !mode_gaps.is_empty() || !lease_gaps.is_empty()) {
            fm_contracts::directory_timing::emit("watch_loss_sources",std::path::Path::new(""),serde_json::json!({
                "native_overflow_roots":overflow_roots.iter().map(|p|read_failure::path_value(p)).collect::<Vec<_>>(),
                "mode_gaps":mode_gaps.iter().map(|(p,g)|serde_json::json!({"path":read_failure::path_value(p),"generation":g})).collect::<Vec<_>>(),
                "lease_gaps":lease_gaps.iter().map(|(p,g)|serde_json::json!({"path":read_failure::path_value(p),"generation":g.generation})).collect::<Vec<_>>(),"unscoped":unscoped}));
        }
        if unscoped {for p in panels.values(){unscoped_watch_loss.insert(p.ticket.session,p.refresh_revision);}}
        let now=Instant::now();
        let discovery_scopes=if panels.values().any(|p|p.coverage.bounded_scope()) {discovery_scope::eligible(&catalog,&panels,&reads)}else{Default::default()};
        for p in panels.values_mut() {
            let refresh=watch_refresh.entry(p.ticket.session).or_default();
            if receive_overflow {
                p.lease_coverage.distrust();
                refresh.request(None, now);
            }
            if p.coverage.take_repair(){refresh.request_from(None,now,watch_refresh::Cause::CoverageInvalidated);}
            let owner=coverage_baseline::Owner{ticket:p.ticket,memory_revision:p.memory_revision};
            let single=watched.get(&p.path)==Some(&1) && (!p.coverage.bounded_scope() || discovery_scopes.contains(&p.ticket.session));
            let registration=watcher.as_ref().and_then(|w|w.recursive_request(&p.path));
            if !coverage_target_valid(&catalog,p){p.coverage.distrust();}
            let _=p.coverage.admit(owner,registration,single);
            if unscoped || overflow_roots.contains(&p.path) {p.coverage.distrust();p.lease_coverage.distrust();}
            if let Ok(root)=catalog.entry(p.root) {
                let lease_owner=crate::watch::lease_gap::Owner{ticket:p.ticket,memory_revision:p.memory_revision,root:p.root,identity:root.file.id};
                let healthy=watcher.as_ref().and_then(|w|w.request(&p.path)).and_then(|(g,h)|(h==Some(true)).then_some(g));
                if let Some(gap)=lease_gaps.get(&p.path) {
                    p.reuse_expansion=false;p.dirty=true;
                    if p.lease_coverage.observe(lease_owner,*gap,healthy,single && !recursive_watch(p)) {refresh.request_from(None,now,watch_refresh::Cause::LeaseGap(gap.generation));}
                }
                if p.lease_coverage.abandon_missing(lease_owner,|job|p.inflight.contains_key(&job),p.cancel.is_cancelled()) {refresh.request_from(None,now,watch_refresh::Cause::AbandonedLease);}
            } else if lease_gaps.contains_key(&p.path) || p.lease_coverage.pending() {refresh.request_from(None,now,watch_refresh::Cause::AbandonedLease);}

            if let Some(generation)=mode_gaps.get(&p.path) {
                p.reuse_expansion=false;
                let held=p.coverage.gap(owner,*generation,single);
                if !held {refresh.request_from(None,now,watch_refresh::Cause::ModeGap(*generation));}
                if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("watch_mode_gap_coverage",&p.path,serde_json::json!({"ticket":p.ticket,"generation":generation,"held":held,"fresh_discovery":p.coverage.fresh_discovery(),"known_subtree":p.coverage.subtree_target().map(|(row,file)|serde_json::json!({"row":row,"file":file}))}));}
            }
            if overflow_roots.contains(&p.path) {p.reuse_expansion=false;refresh.request_from(None,now,watch_refresh::Cause::NativeOverflow);}
            for id in &changed {
                if (recursive_watch(p) || *id==p.root) && catalog.contains(p.root,*id).unwrap_or(false) {
                    p.lease_coverage.distrust();
                    p.reuse_expansion = false;
                    let first_for_row = refresh.request_native(*id, now);
                    #[cfg(test)] crate::watch196_tests::event(p.ticket);
                    // An acknowledged notification invalidates membership immediately,
                    // before the debounce interval can be bypassed by another Expand.
                    let invalidated = matches!(catalog.state(*id), Ok(LoadState::Complete | LoadState::Empty));
                    if invalidated {
                        let _ = catalog.set_state(*id, LoadState::Unknown);
                    }
                    // A repeat event for the same pending read still affects the
                    // watcher and size state. It shares the earlier row invalidation.
                    p.dirty = true;
                    p.projection_dirty |= first_for_row || invalidated;
                }
            }
            // Commands are handled before watch coalescing. An Expand received
            // after the event must not re-enable reuse while that event is pending.
            if refresh.pending(){
                p.empty_check = None;
                p.reuse_expansion=false;
                if p.provisional_active{discard_provisional(p);}
            }
            if let Some((all,ids,causes))=refresh.take_with_causes(now,p.running) {
                #[cfg(test)] crate::watch196_tests::refreshed(p.ticket,causes.json());
                if all {
                    if recursive_watch(p) {let _=catalog.resync_queue(p.ticket.session);}
                    else {let _=catalog.db_enqueue_refresh(p.ticket.session,p.root);}
                    p.running=true;
                }
                for id in ids {
                    if catalog.expanded(p.ticket.session,id).unwrap_or(false) {
                        let _=catalog.db_enqueue_refresh(p.ticket.session,id);p.running=true;
                    } else {let _=catalog.set_state(id,LoadState::Unknown);}
                }
                p.dirty=true; // scan completion decides whether the projection actually changed
                if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("watch_refresh",&p.path,serde_json::json!({"ticket":p.ticket,"overflow":all,"scope_all":all,"causes":causes.json()}));}
            }
        }
        for p in panels.values_mut() {
            if p.restore.is_some() && p.pending.is_none() {
                if let Some(w)=watcher.as_ref(){w.begin_interests();}
                if let Err(e) = advance_restore(&mut catalog, p, &mut reads) {
                    if let Some(mut r) = p.restore.take() {
                        restore_output(p,&mut r.completion,
                            DirectoryUpdate::MemoryRestored {
                                ticket: p.ticket,
                                request: r.request,
                                result: Err(e),
                            },
                        );
                    }
                }
            }
        }
        // Forward completed restore receipts before their normal publication.
        // Full UI mailboxes remain retained by the bounded relay, never waited.
        #[cfg(feature="experimental-compact-index")]
        if let Ok(mut q)=retire_queue.lock(){pump_scoped_relays(&mut q.retire);}
        #[cfg(all(test,feature="experimental-compact-test-hooks"))]
        {let gate=retire_queue.lock().ok().and_then(|mut q|{
          if q.retire.relays.iter().any(|r|r.restore_success()){q.retire.restore_publication_hold.take()}else{None}});
         if let Some(gate)=gate{gate.entered.store(true,Ordering::Release);let deadline=Instant::now()+Duration::from_secs(30);while !gate.released.load(Ordering::Acquire)&&Instant::now()<deadline{thread::park_timeout(Duration::from_millis(1));}}
        }
        for p in panels.values_mut() {
            #[cfg(all(windows,feature="experimental-compact-index"))]
            if preparation_pending(&retire_queue,p.ticket){continue}
            if p.running && p.reuse_expansion && !p.cancel.is_cancelled() && p.pending.is_none()
                && !file_reads().paused(&p.path,true)
                && panel_watch_health.get(&p.ticket.session)==Some(&Some(false)) {
                match catalog.reuse_known_expansion_work_at(p.ticket.session,&reads.pool.claimed_rows(),p.index) {
                    Ok(count) if count>0 => {p.dirty=true;p.projection_dirty=true;
                        if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("expansion_cache_reused",&p.path,serde_json::json!({"directories":count}));}}
                    Err(e)=>{p.task_error=Some(e);p.reuse_expansion=false;}
                    _=>{}
                }
            }
        }
        publish_watch_interests(&catalog,&panels,&watcher);
        // Restore/reuse and completed-read application are above this boundary.
        // Reuse query compilation only, not Entry data or watcher receipts.
        let mut admission_binding_reader=None;
        // Round-robin admission across panels, at most four owned native jobs in total.
        // A blocked sibling retains its OS slot, but cannot serialize the whole panel.
        // A newly inspected foreground root gets the first free scan reservation,
        // not just first publication after background scans already filled all slots.
        let mut admission_order=panels.values_mut().collect::<Vec<_>>();
        admission_order.sort_by_key(|p|(foreground_open.is_none_or(|(session,_)|session!=p.ticket.session),p.ticket.session));
        for _ in 0..crate::io_pool::IO_SLOTS {
            for p in admission_order.iter_mut() {
                let session = p.ticket.session;
                if p.cancel.is_cancelled() && p.running {
                    if p.provisional_active{discard_provisional(p);}
                    let _ = catalog.stop_work(session);
                    p.inflight.clear();
                    p.reuse_expansion=false;
                    if p.coverage.bounded_scope(){p.coverage.stop();}
                    p.running = false;
                    p.state = p.task_error.take().map(LoadState::Failed).unwrap_or_else(|| {
                        // A watcher can requeue work after a terminal scan error.
                        // Cancelling that work must not erase the real failure
                        // already published for this same ticket.
                        if matches!(p.state,LoadState::Failed(_)) {p.state.clone()}
                        else {LoadState::Cancelled}
                    });
                    p.dirty = true;
                    p.projection_dirty = true;
                }
                if !p.running || p.pending.is_some() { continue; }
                let owner=coverage_baseline::Owner{ticket:p.ticket,memory_revision:p.memory_revision};
                let registration=watcher.as_ref().and_then(|w|w.recursive_request(&p.path));
                let single=watched.get(&p.path)==Some(&1) && (!p.coverage.bounded_scope() || discovery_scopes.contains(&p.ticket.session));
                let target_valid=if let Some((row,file))=p.coverage.subtree_target(){
                    // Preserve cancellation/skip order; prepare at the first original lookup.
                    if admission_binding_reader.is_none(){admission_binding_reader=catalog.admission_binding_reader().ok();}
                    admission_binding_reader.as_mut().is_some_and(|reader|reader.matches(row,file))
                }else{true};
                if !target_valid{p.coverage.distrust();}
                if !p.coverage.admit(owner,registration,single) {continue;}
                if !reads.pool.available() && !p.inflight.is_empty() {continue;}
                let claimed=reads.pool.claimed_rows();
                let work = if p.options.query_subtree {
                    catalog.next_search_work(session, &claimed)
                } else {
                    catalog.next_unclaimed_work_at(session, &claimed, p.index)
                };
                match work {
                    Ok(Some((id, depth))) if reads.pool.scan_available() => {
                        // Give a revived root its initial retained projection
                        // before starting the refresh. Otherwise the worker's
                        // Ready wake can interrupt this ticket's own first View
                        // and put the refresh transaction ahead of cached rows.
                        // The pending reply guard above preserves send order.
                        if id == p.root && p.revision == 0 && p.dirty && !p.provisional_active
                            && catalog.navigation_refresh_pending(id).unwrap_or(false)
                        {
                            continue;
                        }
                        match catalog.entry(id) {
                            Ok(entry) => {
                                // A batch may leave known work behind. Yield it to the next
                                // bounded cache batch instead of launching redundant reads.
                                if p.reuse_expansion && !entry.is_link
                                    && panel_watch_health.get(&session)==Some(&Some(false))
                                    && matches!(catalog.state(id),Ok(LoadState::Complete|LoadState::Empty)) {continue;}
                                if file_reads().paused(&entry.file.path, true) { continue; }
                                if let Some(w)=watcher.as_ref(){w.admitted_interest(p.ticket,p.memory_revision,&entry.file.path,depth);}
                                reads.next_stage += 1;
                                let file=reads.cache.join(format!("read-{}.sqlite", reads.next_stage));
                                #[cfg(test)] crate::nav182_actor_tests::hit(&entry.file.path,crate::nav182_actor_tests::Point::ActorAdmission);
                                #[cfg(test)] crate::nav182_actor_tests::scan(&entry.file.path);
                                let lease_owner=crate::watch::lease_gap::Owner{ticket:p.ticket,memory_revision:p.memory_revision,root:p.root,identity:entry.file.id};
                                let lease_generation=watcher.as_ref().and_then(|w|w.request(&p.path)).map(|(g,_)|g);
                                let lease_started=Instant::now();
                                let provisional_epoch=(id==p.root&&p.provisional_active)
                                    .then(||p.provisional.as_ref().map(FirstBatchSession::epoch)).flatten();
                                let order = (id == p.root).then(|| first_page_order(&catalog,p)).flatten();
                                let snapshot = order.is_some() || !resolution::requires_exact(&p.options);
                                let scan=if let Some(epoch)=provisional_epoch {
                                    p.provisional_watch_generation=watcher.as_ref().and_then(|watcher|
                                        watcher.request(&p.path)).and_then(|(generation,status)|
                                            (status==Some(true)).then_some(generation));
                                    reads.pool.scan_with_first_batch(p.ticket,id,depth,entry,file,p.cancel.clone(),
                                        snapshot,reads.lease.clone(),p.revision,p.query_generation,
                                        p.ticket.session,epoch,order)
                                } else {
                                    let check = if id == p.root && depth < 0 {
                                        crate::io_pool::NameCheck::start(&p.options, p.query_generation, registration)
                                    } else { None };
                                    reads.pool.scan_for_query(p.ticket,id,depth,entry,file,p.cancel.clone(),
                                        snapshot,reads.lease.clone(),p.revision,p.query_generation,check)
                                };
                                match scan {
                                    Ok(job) => {
                                        p.inflight.insert(job,id);
                                        if id==p.root && !recursive_watch(p) && watched.get(&p.path)==Some(&1) {
                                            p.lease_coverage.start(lease_owner,job,lease_generation,lease_started);
                                        }
                                        if fm_contracts::directory_timing::enabled() {
                                            fm_contracts::directory_timing::emit("scan_admitted",&p.path,
                                                serde_json::json!({"job":job,"node":id,"panel_inflight":p.inflight.len(),"global_scan_jobs":reads.pool.claimed_rows().len(),
                                                    "memory_revision":p.memory_revision,
                                                    "healthy_recursive_generation":watcher.as_ref().and_then(|w|w.recursive_request(&p.path))
                                                        .and_then(|(generation,status)|(status==Some(true)).then_some(generation))}));
                                        }
                                    }
                                    Err(e) => {
                                        p.task_error=Some(e);
                                        let _=catalog.complete_expansion_work(session,id,depth,false);
                                        p.dirty=true;p.projection_dirty=true;
                                    }
                                }
                            }
                            Err(_) => {
                                let _=catalog.complete_expansion_work(session,id,depth,false);
                                p.dirty=true;p.projection_dirty=true;
                            }
                        }
                    }
                    Ok(None) if p.inflight.is_empty() && catalog.next_work(session).ok().flatten().is_none() => {
                        // A full-root baseline must wait for an already queued,
                        // necessary watch repair before it consumes its receipt.
                        // Debt is still paid only by finish's original successful,
                        // clean, same-owner/generation checks. Bounded plans retain
                        // their existing scope rules; cancellation/failure never wait.
                        let defer_coverage_finish=p.exhaustive && !p.coverage.bounded_scope()
                            && !p.cancel.is_cancelled() && p.task_error.is_none()
                            && watch_refresh.get(&session).is_some_and(|r|r.pending());
                        if p.coverage.active() && !defer_coverage_finish {
                            let healthy=watcher.as_ref().and_then(|w|w.recursive_request(&p.path))
                                .and_then(|(generation,status)|(status==Some(true)).then_some(generation));
                            let successful=coverage_target_valid(&catalog,p) && p.task_error.is_none() && !p.cancel.is_cancelled()
                                && catalog.issue_count(p.root).ok()==Some(0) && (p.coverage.bounded_scope() || catalog.unknown_count(p.root).ok()==Some(0))
                                && matches!(catalog.state(p.root),Ok(LoadState::Complete|LoadState::Empty));
                            let covered=p.coverage.finish(owner,healthy,single,successful);
                            if p.coverage.take_repair(){watch_refresh.entry(p.ticket.session).or_default().request_from(None,Instant::now(),watch_refresh::Cause::CoverageInvalidated);}
                            if covered && fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("watch_mode_gap_covered",&p.path,serde_json::json!({"ticket":p.ticket,"healthy_generation":healthy}));}
                        }
                        p.running=false;p.reuse_expansion=false;
                        p.empty_check = None;
                        p.state=p.task_error.take().map(LoadState::Failed)
                            .unwrap_or_else(||catalog.state(p.root).unwrap_or(LoadState::Unknown));
                        p.dirty=true;
                    }
                    Err(e) => {
                        p.running=false;p.state=LoadState::Failed(e);
                        p.dirty=true;p.projection_dirty=true;
                    }
                    _ => {}
                }
            }
        }
        // Drop before projection/commands/next completed-read application.
        drop(admission_order);
        drop(admission_binding_reader);
        let mut publish_order=panels.values_mut().collect::<Vec<_>>();
        publish_order.sort_by_key(|p| (foreground_open.is_none_or(|(session,_)|session!=p.ticket.session),p.ticket.session));
        for p in publish_order {
            // A successful restore receipt must reach this exact lease's mailbox
            // before its restored View. Keep dirty state intact if the UI is full;
            // other panels, retire controls and native cleanup still advance.
            #[cfg(feature="experimental-compact-index")]
            if retire_queue.lock().ok().is_some_and(|q|q.retire.installed.get(&p.ticket.session).is_some_and(|cap|
                cap.ticket==p.ticket&&q.retire.relays.iter().any(|r|Arc::ptr_eq(cap,r.cap())&&r.restore_success()))){continue;}
            let visible=presentations.lock().ok().map_or(true,|d|d.visible(p.ticket));
            if visible && !p.presentation_visible && p.projection_dirty {p.publish_urgent=true;}
            if visible!=p.presentation_visible && fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("actor_presentation_changed",&p.path,serde_json::json!({"ticket":p.ticket,"visible":visible,"dirty":p.projection_dirty,"running":p.running}));}
            p.presentation_visible=visible;
            // Coalesce only explicitly invisible intermediate structure. Keep
            // first usable content, eager visible consumers, restore, errors,
            // cancellation and final publication on their original paths.
            let coalesce=p.task_error.is_none() && !p.cancel.is_cancelled()
                && presentation::coalesce(visible,p.running,p.projection_dirty,p.first_structure,
                    p.publish_urgent,p.restore.is_some(),p.has_cached_content);
            if coalesce {
                if !p.coalescing && fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("actor_projection_coalescing",&p.path,serde_json::json!({"ticket":p.ticket,"revision":p.revision,"projected_total":p.projected_total,"scan_epoch":p.scan_epoch}));}
                p.coalescing=true;continue;
            }
            if p.coalescing {
                if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("actor_projection_coalescing_flush",&p.path,serde_json::json!({"ticket":p.ticket,"visible":visible,"running":p.running,"cancelled":p.cancel.is_cancelled(),"urgent":p.publish_urgent,"scan_epoch":p.scan_epoch}));}
                p.coalescing=false;
            }
            // Optional progress is bounded and never replaces a pending critical
            // view/page/capture/terminal reply. No full-catalog query runs here.
            if visible&&p.running&&p.publication_budget.enabled()&&p.publication_budget.completed>0
                &&p.pending.is_none()&&p.last_scan_progress.elapsed()>=Duration::from_millis(250) {
                p.last_scan_progress=Instant::now();
                let progress=DirectoryScanProgress{ticket:p.ticket,revision:p.revision,query_generation:p.query_generation,
                    memory_revision:p.memory_revision,scan_epoch:p.scan_epoch,completed_directories:p.publication_budget.completed};
                if matches!(p.reply.try_send(DirectoryUpdate::ScanProgress(progress)),Err(mpsc::TrySendError::Disconnected(_))){p.cancel.cancel();p.dead=true;}
            }
            // A new foreground root gets at most two nominal frame budgets to
            // obtain first content before background structural work resumes.
            // Native timeouts/fairness remain unchanged; this is no latency SLA.
            if p.projection_dirty && foreground_open.is_some_and(|(session,start)|session!=p.ticket.session && start.elapsed()<Duration::from_millis(32)) {continue;}
            // At most one exact-metadata recovery per explicit view request. Publish
            // usable rows while it runs; inaccessible retained descendants cannot cause
            // an automatic resync loop after the attempted scan has terminated.
            if p.dirty && p.pending.is_none() && resolution::requires_exact(&p.options)
                && (p.watch_recursive || catalog.native_date_order(&p.options).is_none())
                && !p.cancel.is_cancelled() && !p.running && !p.sort_waiting
                && !matches!(p.state,LoadState::Failed(_)) && catalog.pending_metadata(p.root).unwrap_or(false) {
                let _=catalog.resync_queue(p.ticket.session);
                p.running=true;p.sort_waiting=true;p.reuse_expansion=false;
                output(p,DirectoryUpdate::OrderingPending{ticket:p.ticket,query_generation:p.query_generation});
            }
            if p.dirty
                && p.pending.is_none()
                && (!p.running
                    || p.cancel.is_cancelled()
                    || p.task_error.is_some()
                    || p.publish_urgent
                    || !p.projection_dirty
                    || p.last_publish.elapsed()
                        >= Duration::from_millis(p.publication_budget.delay_ms(p.projected_total)))
            {
                let budget_started=p.publication_budget.enabled().then(Instant::now);
                let build_started = fm_contracts::directory_timing::enabled().then(Instant::now);
                fm_contracts::pipeline_timing::mark(fm_contracts::pipeline_timing::Phase::ProjectionBegin,Some(fm_contracts::pipeline_timing::Key::new(p.ticket,p.revision)),0);
                let structural = p.projection_dirty;
                let projection = if p.projection_dirty {
                    let page_lease=(!p.cancel.is_cancelled()&&p.projected_total>0).then(||page_priority.enter(p.ticket,p.revision,p.page_preempt_spent.clone()));
                    catalog.folder_size_order_context(p.ticket,p.query_generation);
                    let branch = p.branch_projection.take().filter(|_| !p.cancel.is_cancelled());
                    catalog.project_with_branch(
                        p.ticket.session, &p.options, p.anchor, p.index,
                        Some(crate::catalog::projection_control::Control {epoch:foreground.clone(),expected:handled_epoch,cancel:Some(p.cancel.clone()),page:page_lease.as_ref().map(|lease|lease.flag.clone())}),
                        branch.as_ref(),
                    )
                } else {
                    catalog.selection_summary(
                        p.ticket.session,
                        p.anchor,
                        p.index,
                        p.projected_total,
                    ).map(Some)
                };
                let project_done = build_started.map(|_| Instant::now());
                match projection {
                    Ok(None)=>{
                        if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("actor_projection_yield",&p.path,serde_json::json!({"ticket":p.ticket,"expected_epoch":handled_epoch,"current_epoch":foreground.load(Ordering::Acquire)}));}
                        break; // no revision/state/cache mutation; process commands
                    }
                    Ok(Some((rows, total, mut selected, mut anchor_index))) => {
                        let focus_index = apply_file_focus(&mut catalog, p, anchor_index)
                            .map(|(index, anchor, count)| {
                                selected = count;
                                anchor_index = anchor.min(rows.saturating_sub(1));
                                index
                            });
                        if p.projection_dirty {
                            p.revision += 1;
                            page_priority.published(p.ticket,p.revision,&p.page_preempt_spent);
                            p.published_branch_stamp = catalog.branch_stamp(&p.options);
                        }
                        if structural && p.options.sort==SortKey::Size {catalog.folder_size_projection_committed(p.ticket,p.query_generation,p.revision);}
                        p.metadata=catalog.metadata_status(p.ticket.session).unwrap_or_default();
                        p.index = anchor_index;
                        if p.projection_dirty {
                            p.issues = catalog.issue_count(p.root).unwrap_or(0);
                            p.unknown = catalog.unknown_count(p.root).unwrap_or(0);
                        }
                        if foreground_open.is_some_and(|(session,_)|session==p.ticket.session) && (total>0 || !p.running) {foreground_open=None;foreground_session.store(0,Ordering::Release);}
                        p.projected_total = total;
                        p.projection_dirty = false;
                        p.first_structure = false;
                        let unknown = p.unknown;
                        // Registration may have completed while synchronous apply/project ran.
                        // Poll real receipts before deciding the terminal state, never guess health.
                        if let Some(w)=&mut watcher {watch_health=w.poll();}
                        let unhealthy=if unscoped_watch_loss.contains_key(&p.ticket.session){Some(true)}else{watcher.as_ref().map_or(Some(true),|w|w.registration_status(&p.path).map(|h|!h))};
                        panel_watch_health.insert(p.ticket.session,unhealthy);
                        let watch_pending=watch_refresh.get(&p.ticket.session).is_some_and(|r|r.pending()) || p.lease_coverage.pending() || watcher.as_ref().is_some_and(|w|w.lease_gap_pending(&p.path));
                        // A complete native name walk can answer this one query while the
                        // catalog is still collecting metadata. Never transfer that answer to
                        // another edit, a cancelled job or a changed watch generation.
                        let verified_empty = p.running && !watch_pending && total == 0
                            && p.issues == 0 && p.metadata.failed == 0 && p.task_error.is_none()
                            && !p.cancel.is_cancelled() && unhealthy == Some(false)
                            && matches!(p.state, LoadState::Loading)
                            && p.empty_check.as_ref().is_some_and(|check| check.current(
                                &p.options, p.query_generation, watcher.as_ref().and_then(|w| w.recursive_request(&p.path))
                            ));
                        let unknown = if verified_empty { 0 } else { unknown };
                        let state = if verified_empty {
                            LoadState::Complete
                        } else if p.running || (watch_pending && !p.cancel.is_cancelled()
                            && !matches!(p.state,LoadState::Cancelled|LoadState::Failed(_))) {
                            LoadState::Loading
                        } else if matches!(p.state, LoadState::Cancelled | LoadState::Failed(_)) || (matches!(p.state,LoadState::Partial(_)) && panel_watch_health.get(&p.ticket.session).is_none_or(|health|health.is_none())) {
                            // Unknown descendants describe completeness; they must
                            // not replace an explicit cancellation/failure terminal.
                            p.state.clone()
                        } else if panel_watch_health.get(&p.ticket.session)==Some(&Some(true)) {
                            LoadState::Partial(format!(
                                "{:?}; native watcher unavailable, manual refresh required",
                                p.state
                            ))
                        } else if p.issues > 0 {
                            LoadState::Partial(format!("{:?}; {} read issues", p.state, p.issues))
                        } else if p.metadata.failed>0 {
                            LoadState::Partial(if resolution::requires_exact(&p.options) {
                                format!("{} 项信息核实失败，已置于末尾；排序不完整",p.metadata.failed)
                            } else {format!("{} 项信息核实失败",p.metadata.failed)})
                        } else if p.exhaustive && unknown > 0 {
                            LoadState::Partial(format!(
                                "{unknown} directories remain unknown after changes; expand all to complete"
                            ))
                        } else if panel_watch_health.get(&p.ticket.session).is_none_or(|health|health.is_none()) {
                            // Preserve usable rows while the asynchronous monitor registers;
                            // pending registration must not flash an unavailable-monitor error.
                            LoadState::Loading
                        } else {
                            p.state.clone()
                        };
                        let primary_index = p
                            .primary
                            .and_then(|id| catalog.index_of(p.ticket.session, id).ok().flatten());
                        // Keep the logical primary for show-again, but never present
                        // an item outside the hidden-filtered projection as visible.
                        let primary = p.primary
                            .filter(|_| p.options.show_hidden || primary_index.is_some())
                            .and_then(|id| catalog.entry(id).ok().map(|entry| (id, entry)));
                        let aggregate_done = build_started.map(|_| Instant::now());
                        let cached_rows = snapshot_pages(&catalog, p, focus_index, &mut reads);
                        let snapshot_done = build_started.map(|_| Instant::now());
                        let cached_rows_count = cached_rows.len();
                        p.has_cached_content |= cached_rows_count>0;
                        if p.provisional_active&&!p.running{p.provisional_active=false;p.provisional_publish_pending=false;}
                        let event = DirectoryUpdate::View(ViewSummary {
                            cache_epoch: p.cache_epoch,
                            selection_revision: p.selection_revision,
                            memory_revision: p.memory_revision,
                            cached_rows,
                            metadata: p.metadata,
                            selection_size: catalog.selection_size(p.ticket.session).unwrap_or_else(|_| SelectionSize::unknown(selected)),
                            ticket: p.ticket,
                            revision: p.revision,
                            query_generation: p.query_generation,
                            root: p.root,
                            root_file: catalog.entry(p.root).ok().map(|e| e.file),
                            rows,
                            total,
                            selected,
                            state,
                            issues: p.issues,
                            unknown,
                            anchor_index,
                            preview_changed: p.preview_changed,
                            primary,
                            primary_index,
                        });
                        let build_done = build_started.map(|_| Instant::now());
                        p.preview_changed = false;
                        p.dirty = false;
                        if structural {if let Some(start)=budget_started {p.publication_budget.published(total,start.elapsed().as_millis().min(u64::MAX as u128)as u64);}}
                        if !p.running {p.publication_budget.reset();}
                        p.last_publish = Instant::now();
                        p.publish_urgent = false;
                        if let (Some(start), Some(project), Some(aggregate), Some(snapshot), Some(done)) =
                            (build_started, project_done, aggregate_done, snapshot_done, build_done)
                        {
                            let before = aggregate.duration_since(project);
                            let after = done.duration_since(snapshot);
                            fm_contracts::directory_timing::emit("actor_view_build", &p.path,
                                serde_json::json!({"ticket":p.ticket,"query_generation":p.query_generation,"revision":p.revision,
                                    "selection_revision":p.selection_revision,"cache_epoch":p.cache_epoch,
                                    "ok":true,"structural":structural,"running":p.running,"rows":rows,"cached_rows":cached_rows_count,
                                    "project_ms":project.duration_since(start).as_secs_f64()*1000.,
                                    "aggregate_before_snapshot_ms":before.as_secs_f64()*1000.,
                                    "aggregate_after_snapshot_ms":after.as_secs_f64()*1000.,
                                    "aggregate_ms":(before+after).as_secs_f64()*1000.,
                                    "snapshot_pages_ms":snapshot.duration_since(aggregate).as_secs_f64()*1000.,
                                    "build_ms":done.duration_since(start).as_secs_f64()*1000.}));
                        }
                        fm_contracts::pipeline_timing::update(fm_contracts::pipeline_timing::Phase::ViewBuilt,&event);
                        output(p, event);
                        if let Some(row)=p.disclosure.as_ref().map(|f|f.row) {
                            if ExpansionFeedback::published(&mut p.disclosure,catalog.expanded(p.ticket.session,row),p.revision,p.running,p.cancel.is_cancelled()){fm_contracts::pipeline_timing::mark(fm_contracts::pipeline_timing::Phase::ExpansionAckSent,Some(fm_contracts::pipeline_timing::Key::new(p.ticket,p.revision)),0);}
                        }
                    }
                    Err(e) => {
                        if let (Some(start), Some(project)) = (build_started, project_done) {
                            fm_contracts::directory_timing::emit("actor_view_build", &p.path,
                                serde_json::json!({"ticket":p.ticket,"query_generation":p.query_generation,"revision":p.revision,
                                    "selection_revision":p.selection_revision,"cache_epoch":p.cache_epoch,
                                    "ok":false,"structural":structural,"running":p.running,
                                    "project_ms":project.duration_since(start).as_secs_f64()*1000.,
                                    "build_ms":start.elapsed().as_secs_f64()*1000.}));
                        }
                        let e=read_failure::product("catalog.project",&p.path,e);
                        p.dirty = false;
                        p.publish_urgent = false;
                        output(
                            p,
                            DirectoryUpdate::Error {
                                ticket: p.ticket,
                                message: e,
                            },
                        );
                    }
                }
            }
        }
        // As with foreground retirement, at most one bounded SQL batch per loop.
        // Root admissions, queued commands, watch work and projection publication run first.
        if public_queue_empty&&foreground_open.is_none()&&reads.opens.is_empty()&&reads.waiting.is_empty()
            &&reads.alphabet.wants_slice(&panels,Instant::now())
            &&!foreground_retirement_preparations_pending(#[cfg(all(windows,feature="experimental-compact-index"))] &retire_queue){
            reads.alphabet.step(&catalog,&panels,||foreground.load(Ordering::Acquire)!=handled_epoch);
        }
        // Publish ready directory work first, then give old trees one bounded slice.
        if public_queue_empty && foreground.load(Ordering::Acquire) == handled_epoch
            && !foreground_retirement_preparations_pending(#[cfg(all(windows,feature="experimental-compact-index"))] &retire_queue)
            && reads.waiting.is_empty() && reads.opens.is_empty()
            && panels.values().all(|p|p.foreground_view_sent && !p.projection_dirty && !p.dirty && p.pending.is_none())
        {
            let _ = catalog.pump_foreground_retirement();
        }
    }
    #[cfg(feature="experimental-compact-index")] if let Ok(mut q)=retire_queue.lock(){q.retire.disconnected=true;q.retire.pending.clear();}
    // Close SQLite before the final cache lease can remove its files on Windows.
    drop(catalog);
    drop(reads);
}
fn promote_waiting_roots(reads: &mut Reads,#[cfg(all(windows,feature="experimental-compact-index"))] queue:&Arc<std::sync::Mutex<QueuedOpens>>) {
    let sessions = reads.waiting.keys().copied().collect::<Vec<_>>();
    for session in sessions {
        if retry_root_error(reads.waiting.get_mut(&session).unwrap(),false) {
            reads.waiting.remove(&session);
            continue;
        }
        if reads.waiting[&session].cancel.is_cancelled() {
            continue; // Suspended logical root; only an explicit request can restart it.
        }
        if file_reads().paused(&reads.waiting[&session].path, false) {
            continue;
        }
        if !reads.pool.available() {
            break;
        }
        let mut open = reads.waiting.remove(&session).unwrap();
        #[cfg(all(windows,feature="experimental-compact-index"))]
        let prepared=preparation_pending(queue,open.ticket);
        let result={
            #[cfg(all(windows,feature="experimental-compact-index"))]
            if prepared { reads.pool.root_prepared(
            open.ticket,
            open.path.clone(),
            open.expected,
            open.cancel.clone(),
            reads.lease.clone(),
            open.deferred.iter().filter_map(|command|match &command.command {
                Command::Options{query_generation,..}=>Some(*query_generation),_=>None,
            }).max(),
        ) } else { reads.pool.root(
            open.ticket,
            open.path.clone(),
            open.expected,
            open.cancel.clone(),
            reads.lease.clone(),
            open.deferred.iter().filter_map(|command|match &command.command {
                Command::Options{query_generation,..}=>Some(*query_generation),_=>None,
            }).max(),
        ) }
            #[cfg(not(all(windows,feature="experimental-compact-index")))]
            { reads.pool.root(
            open.ticket,
            open.path.clone(),
            open.expected,
            open.cancel.clone(),
            reads.lease.clone(),
            open.deferred.iter().filter_map(|command|match &command.command {
                Command::Options{query_generation,..}=>Some(*query_generation),_=>None,
            }).max(),
        ) }
        };
        match result {
            Ok(id) => {
                open.id = id;
                reads.opens.insert(session, open);
            }
            Err(message) => {
                #[cfg(all(windows,feature="experimental-compact-index"))] fail_preparation(queue,open.ticket,&message,reads.browse_ready.as_ref());
                suspend_root(reads, open, "admission_failed", Some(message));
            }
        }
    }
}
fn advance_restore(c: &mut Catalog, p: &mut Panel, reads: &mut Reads) -> Result<(), String> {
    if p.cancel.is_cancelled() {
        if let Some(mut r) = p.restore.take() {
            restore_output(p,&mut r.completion,
                DirectoryUpdate::MemoryRestored {
                    ticket: p.ticket,
                    request: r.request,
                    result: Err("会话恢复已取消，已保存快照仍保留".into()),
                },
            );
        }
        return Ok(());
    }
    if p.running || !p.inflight.is_empty() {
        return Ok(());
    }
    let Some(mut r) = p.restore.take() else {
        return Ok(());
    };
    macro_rules! try_restore {
        ($expression:expr) => {
            match $expression {
                Ok(value) => value,
                Err(e) => {
                    p.restore = Some(r);
                    return Err(e);
                }
            }
        };
    }
    if let Some(row) = r.checked_parent.take() {
        match try_restore!(c.state(row)) {
            LoadState::Complete | LoadState::Empty | LoadState::Partial(_) => {}
            state => {
                let request = r.request;
                restore_output(p,&mut r.completion,
                    DirectoryUpdate::MemoryRestored {
                        ticket: p.ticket,
                        request,
                        result: Err(format!(
                            "恢复父目录未通过真实读取，未应用保存选择：{state:?}"
                        )),
                    },
                );
                return Ok(());
            }
        }
    }
    while let Some(parent) = r.parents.pop_front() {
        if let Some(row) = try_restore!(c.memory_node(p.root, &parent)) {
            // Every saved parent, including the root, is verified and enumerated
            // through the existing four native read slots. No OS metadata call is
            // made by this projection actor while restoring a session.
            try_restore!(c.enqueue_expansion(p.ticket.session, row, Expansion::One));
            p.reuse_expansion = false;
            p.running = true;
            p.state = LoadState::Loading;
            p.projection_dirty = true;
            p.dirty = true;
            r.checked_parent = Some(row);
            p.restore = Some(r);
            return Ok(());
        } else {
            r.missing_parents += 1;
        }
    }
    let root = try_restore!(c.entry(p.root)).file;
    if root.id != r.memory.root.id || path_key(&root.path) != path_key(&r.memory.root.path) {
        let request = r.request;
        restore_output(p,&mut r.completion,
            DirectoryUpdate::MemoryRestored {
                ticket: p.ticket,
                request,
                result: Err("读取期间根目录身份或位置变化，未应用保存选择".into()),
            },
        );
        return Ok(());
    }
    if r.verification != Some(true) {
        if r.verification.is_none() {
            let mut entries = Vec::new();
            for file in r.memory.selected.iter().chain(r.memory.primary.iter()) {
                if let Some(row) = try_restore!(c.memory_node(p.root,file)) {
                    if !entries.iter().any(|(id,_)| *id==row) { entries.push((row,try_restore!(c.entry(row)))); }
                }
            }
            if entries.is_empty() { r.verification=Some(true); }
            else {
                let request=r.request;
                p.restore=Some(r);
                if resolution::restore(reads,p,entries,request) { p.restore.as_mut().unwrap().verification=Some(false); }
                return Ok(());
            }
        } else { p.restore=Some(r);return Ok(()); }
    }
    let (primary, anchor, mut summary) =
        try_restore!(c.restore_memory_state(p.ticket.session, p.root, &r.memory, r.selection_only));
    summary.wanted_selected += r.unavailable_selected;
    if r.unavailable_selected > 0 { summary.notice += &format!("；已跳过 {} 个无法核实的选择",r.unavailable_selected); }
    if r.missing_parents > 0 {
        summary.notice += &format!("；{}个父目录未恢复", r.missing_parents);
    }
    if !matches!(r.memory.state, LoadState::Complete | LoadState::Empty) {
        summary.notice += "；上次遍历未完成，仅恢复已知逻辑展开";
    }
    p.watch_recursive |= summary.expanded>1;
    p.primary = primary;
    p.anchor = anchor;
    p.index = r.memory.anchor_index;
    p.preview_changed = true;
    p.projection_dirty = true;
    p.dirty = true;
    restore_output(p,&mut r.completion,
        DirectoryUpdate::MemoryRestored {
            ticket: p.ticket,
            request: r.request,
            result: Ok(summary),
        },
    );
    Ok(())
}
fn handle(
    command: impl Into<QueuedCommand>,
    c: &mut Catalog,
    panels: &mut HashMap<u64, Panel>,
    watcher: &mut Option<WatchManager>,
    watched: &mut HashMap<PathBuf, usize>,
    watch_health: &mut bool,
    reads: &mut Reads,
) {
    handle_queued(command.into(),c,panels,watcher,watched,watch_health,reads);
}
fn handle_queued(
    queued: QueuedCommand,
    c: &mut Catalog,
    panels: &mut HashMap<u64, Panel>,
    watcher: &mut Option<WatchManager>,
    watched: &mut HashMap<PathBuf, usize>,
    watch_health: &mut bool,
    reads: &mut Reads,
) {
    let QueuedCommand{command,mut completion}=queued;
    if let Command::FileOperationChanged { paths, rename } = command {
        reconcile_file_operation(c, panels, paths, rename);
        return;
    }
    if fm_contracts::pipeline_timing::enabled(){use fm_contracts::pipeline_timing::{mark,Phase,Key};match &command {
      Command::Open{ticket,..}=>mark(Phase::ActorOpen,Some(Key::new(*ticket,0)),0),
      Command::ExpandObserved{ticket,row,..}|Command::Expand{ticket,row,..}=>{let mut k=Key::new(*ticket,0);k.offset=row.0 as u64;mark(Phase::ActorExpand,Some(k),0)},
      Command::Page{ticket,revision,start,..}=>{let mut k=Key::new(*ticket,*revision);k.offset=*start as u64;mark(Phase::ActorPage,Some(k),0)},_=>{}
    }}
    if let Command::SelectVisibleRow {ticket,query_generation,row,expected,provisional_epoch,reply} = command {
        let result=(|| {
            let p=panels.get_mut(&ticket.session).ok_or("Selection session closed")?;
            if p.ticket!=ticket || p.query_generation!=query_generation || p.cancel.is_cancelled() {
                return Err("Selection session or query changed".into());
            }
            let resolved=if row.0<0 {
                let session=p.provisional.as_ref().ok_or("Temporary selection expired")?;
                stable_selection::temporary_epoch(provisional_epoch,session.epoch())?;
                let slot=row.0.checked_neg().and_then(|n|u64::try_from(n).ok()).ok_or("Invalid temporary selection")?;
                let member=session.row(TemporaryRowId{browse_id:ticket.session,epoch:session.epoch(),slot})
                    .ok_or("Temporary selection expired")?;
                stable_selection::same_member(&expected,&member.payload.file)?;
                if p.provisional_active {
                    // Only a fully verified new intent can revoke the previous authority.
                    // A stale render payload must not capture the old multi-selection.
                    c.select(ticket.session,SelectionCommand::Clear)?;
                    p.selection_revision=p.selection_revision.wrapping_add(1);
                    p.memory_revision=p.memory_revision.wrapping_add(1);
                    p.primary=None;p.preview_changed=true;p.dirty=true;p.publish_urgent=true;
                    p.publication_budget.reset();
                    return Ok(None);
                }
                c.memory_node(p.root,&expected)?.ok_or("Selected item no longer exists")?
            } else { row };
            let current=c.capture_entries(ticket.session,Some(resolved))?;
            stable_selection::visible_member(resolved,&expected,&current)?;
            c.select(ticket.session,SelectionCommand::One{row:resolved,toggle:false})?;
            p.file_focus = None;
            p.selection_revision=p.selection_revision.wrapping_add(1);
            p.memory_revision=p.memory_revision.wrapping_add(1);
            p.primary=Some(resolved);p.preview_changed=true;p.dirty=true;p.publish_urgent=true;
            p.publication_budget.reset();
            Ok(Some((p.selection_revision,resolved)))
        })();
        let _=reply.try_send(result);
        return;
    }
    if let Command::FolderSizeOrder {publication,reply} = command {
        let result=(|| {
            let binding=publication.binding;
            let p=panels.get_mut(&binding.ticket.session).ok_or("Folder-size session closed")?;
            if p.ticket!=binding.ticket || p.query_generation!=publication.query_generation
                || p.cancel.is_cancelled() || p.running
                || c.folder_size_clock().current(p.root)!=Some(binding.revision)
                || c.entry(p.root)?.file!=publication.root {
                return Err("Folder-size ordering owner changed or is not ready".into());
            }
            if p.options.sort!=SortKey::Size{return Err("Folder-size ordering no longer selected".into());}
            let sequence=publication.sequence;
            c.publish_folder_size_order(publication)?;
            c.await_folder_size_projection(binding.ticket.session,sequence,reply.clone());
            p.dirty=true;p.projection_dirty=true;
            Ok(())
        })();
        if let Err(error)=result {let _=reply.try_send(Err(error));}return;
    }
    if let Command::FolderSizeValidatePending {original,binding,request,root,target,reply}=command {
        let result=(|| {
            let p=panels.get(&binding.ticket.session).ok_or("Folder-size session closed")?;
            if request==0 || original.ticket!=binding.ticket || original.revision>binding.revision
                || p.ticket!=binding.ticket || p.cancel.is_cancelled() || p.running
                || c.folder_size_clock().current(p.root)!=Some(binding.revision) {
                return Err("Folder-size pending context changed".into());
            }
            let (target_validity,root_validity)=c.folder_size_validate_pending(binding.ticket.session,&root,&target)?;
            Ok(FolderSizePendingReceipt{target_validity,root_validity,original,accepted:binding,request,root,target})
        })();
        let _=reply.try_send(result);return;
    }
    if let Command::FolderSizeCandidates {binding,root,after,reply} = command {
        let result=(|| {
            let p=panels.get_mut(&binding.ticket.session).ok_or("Folder-size session closed")?;
            let epoch=c.folder_size_clock().current(p.root);
            if p.ticket != binding.ticket || p.cancel.is_cancelled()
                || epoch != Some(binding.revision) || p.running {
                return Err("Folder-size content changed or is not ready".into());
            }
            // Keep recursive change observation while cached values are retained. No traversal.
            p.watch_recursive=true;
            if let Some(w)=watcher.as_ref(){w.begin_interests();}
            c.folder_size_candidates(binding.ticket.session,&root,after)
        })();
        let _=reply.try_send(result); return;
    }
    if matches!(&command,Command::Open{..}|Command::Rebind{..}|Command::Close(_)|Command::Refresh{..}|Command::Options{..}|Command::Expand{..}|Command::ExpandObserved{..}|Command::RestoreMemory{..}|Command::RestoreSelectionMemory{..}){if let Some(w)=watcher.as_ref(){w.begin_interests();}}
    if matches!(&command,Command::Open{..}|Command::Rebind{..}|Command::Close(_)){discovery_scope::membership_command(panels);}
    if let Command::CaptureMemory {
        ticket,
        revision,
        request,
        fractional_ratio,
        reply,
    } = &command
    {
        let _capture_timing = fm_contracts::directory_timing::Span::new(
            "actor_capture_memory", std::path::Path::new(""));
        let result = if let Some(p) = panels.get(&ticket.session) {
            if p.ticket != *ticket
                || revision.is_some_and(|r| r != p.revision)
                || (revision.is_none() && !p.cancel.is_cancelled())
                || p.restore.is_some()
            {
                Err("会话捕获代次/修订已过期或恢复中，未保存旧状态".into())
            } else {
                c.capture_memory(
                    ticket.session,
                    p.root,
                    &p.options,
                    p.primary,
                    p.anchor,
                    p.index,
                    *fractional_ratio,
                    if p.cancel.is_cancelled() {
                        LoadState::Cancelled
                    } else {
                        p.state.clone()
                    },
                )
            }
        } else {
            Err("会话目录面板未就绪".into())
        };
        let captured_revision = panels.get(&ticket.session).map(|p| p.revision).unwrap_or(0);
        let _ = reply.send(DirectoryUpdate::MemoryCaptured {
            ticket: *ticket,
            revision: captured_revision,
            request: *request,
            result,
        });
        return;
    }
    // A checkbox is an explicit, commutative toggle of this stable item, not
    // an operation on its old visual position. Validate on the same actor and
    // normalize only this intent into the existing selection implementation.
    let command=match command {
        Command::ToggleVisibleRow{ticket,revision:_,query_generation,row,expected}=>{
            let checked=panels.get(&ticket.session)
                .filter(|p|p.ticket==ticket&&p.query_generation==query_generation&&!p.cancel.is_cancelled())
                .ok_or_else(||"Checkbox session or query changed".to_string())
                .and_then(|p|c.capture_entries(ticket.session,Some(row)).and_then(|current|{
                    crate::bound_toggle::validate(row,&expected,&current)?;Ok(p.revision)
                }));
            match checked {
                Ok(revision)=>Command::Select{ticket,revision,selection:SelectionCommand::One{row,toggle:true},primary:Some(row)},
                Err(message)=>{
                    if let Some(p)=panels.get_mut(&ticket.session){let rejected=DirectoryUpdate::Rejected{ticket,revision:p.revision,query_generation:p.query_generation,message};output(p,rejected);}
                    return;
                }
            }
        },
        command=>command,
    };
    // Check selection on the actor, before the catalog snapshots any rows.
    let command = match command {
        Command::CaptureSelection { ticket, revision, expected_selection_revision,
            request, one, reply } => {
            let Some(p) = panels.get(&ticket.session).filter(|p| p.ticket == ticket
                && p.revision == revision && !p.cancel.is_cancelled()) else {
                let _ = reply.send(DirectoryUpdate::Captured { ticket, request,
                    result: Err("captured source session/revision changed; no partial operation".into()) });
                return;
            };
            if p.selection_revision != expected_selection_revision {
                let _ = reply.send(DirectoryUpdate::Captured { ticket, request,
                    result: Err("captured source selection changed; no partial operation".into()) });
                return;
            }
            if one.is_none() {
                match c.capture_entries(ticket.session, None) {
                    Ok(entries) => resolution::capture(reads, p, entries,
                        resolution::CaptureScope::Selection { root: p.root, selection_revision: p.selection_revision },
                        request, reply),
                    Err(message) => {
                        let _ = reply.send(DirectoryUpdate::Captured { ticket, request, result: Err(message) });
                    }
                }
                return;
            }
            Command::Capture { ticket, revision, request, one, reply }
        }
        command => command,
    };
    if let Command::CaptureOpenDirectory {ticket,revision,query_generation,request,row,expected,reply}=command {
        let Some(p)=panels.get(&ticket.session).filter(|p|p.ticket==ticket && p.query_generation==query_generation && !p.cancel.is_cancelled())else{
            let _=reply.send(DirectoryUpdate::Captured{ticket,request,result:Err("directory open context changed; no operation".into())});return;
        };
        if row.0<0 {
            let Some(slot)=row.0.checked_neg().and_then(|slot|u64::try_from(slot).ok())else{
                let _=reply.send(DirectoryUpdate::Captured{ticket,request,result:Err("temporary directory row id is invalid".into())});return;
            };
            let Some(session)=p.provisional.as_ref()else{
                let _=reply.send(DirectoryUpdate::Captured{ticket,request,result:Err("provisional directory row expired".into())});return;
            };
            let temporary=TemporaryRowId{browse_id:ticket.session,epoch:session.epoch(),slot};
            let Some(native)=session.row(temporary)else{
                let _=reply.send(DirectoryUpdate::Captured{ticket,request,result:Err("provisional directory row expired".into())});return;
            };
            let root=match c.entry(p.root){Ok(root)=>root.file,Err(error)=>{
                let _=reply.send(DirectoryUpdate::Captured{ticket,request,result:Err(error)});return;
            }};
            let same_member=native.payload.file==expected.file&&native.payload.is_dir==expected.is_dir
                &&native.payload.is_link==expected.is_link
                &&native.member.normalized_absolute_path==expected.file.path
                &&native.identity.volume==expected.file.id.volume
                &&native.identity.file==expected.file.id.object as u128
                &&session.root_identity().volume==root.id.volume
                &&session.root_identity().file==root.id.object as u128;
            if !same_member||!expected.is_dir||expected.is_link {
                let _=reply.send(DirectoryUpdate::Captured{ticket,request,result:Err("provisional directory identity changed".into())});return;
            }
            let epoch=session.epoch();
            let session_cancel=session.cancellation_token();
            let refresh_revision=p.refresh_revision;
            let cancel=p.cancel.clone();
            match reads.pool.capture_provisional_entry(ticket,root.clone(),expected.clone(),cancel.clone(),session_cancel.clone(),revision,query_generation,true){
                Ok(job)=>{reads.provisional_opens.insert(job,PendingProvisionalOpen{ticket,query_generation,request,row,epoch,refresh_revision,root,expected,require_directory:true,cancel,session_cancel,reply});}
                Err(error)=>{let _=reply.send(DirectoryUpdate::Captured{ticket,request,result:Err(error)});}
            }
            return;
        }
        match c.capture_entries(ticket.session,Some(row)).and_then(|entries| {
            crate::bound_open::validate(row,&expected,&entries)?;Ok(entries)
        }) {
            Ok(entries)=>{
                if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("bound_directory_open_capture",&p.path,serde_json::json!({"ticket":ticket,"request":request,"requested_revision":revision,"current_revision":p.revision,"query_generation":query_generation,"row":row,"projection_rebased":revision!=p.revision}));}
                resolution::capture(reads,p,entries,resolution::CaptureScope::OpenDirectory,request,reply);
            },
            Err(message)=>{let _=reply.send(DirectoryUpdate::Captured{ticket,request,result:Err(message)});},
        }
        return;
    }
    if let Command::Capture{ticket,revision,request,one:Some(row),reply}=&command {
        if row.0<0 {
            let Some(p)=panels.get(&ticket.session).filter(|p|p.ticket==*ticket&&p.revision==*revision&&!p.cancel.is_cancelled())else{
                let _=reply.send(DirectoryUpdate::Captured{ticket:*ticket,request:*request,result:Err("provisional capture context changed".into())});return;
            };
            let slot=row.0.checked_neg().and_then(|slot|u64::try_from(slot).ok());
            let Some(session)=p.provisional.as_ref()else{
                let _=reply.send(DirectoryUpdate::Captured{ticket:*ticket,request:*request,result:Err("provisional entry expired".into())});return;
            };
            let Some(slot)=slot.filter(|slot|session.row(TemporaryRowId{browse_id:ticket.session,epoch:session.epoch(),slot:*slot}).is_some())else{
                let _=reply.send(DirectoryUpdate::Captured{ticket:*ticket,request:*request,result:Err("provisional entry expired".into())});return;
            };
            let temp_id=TemporaryRowId{browse_id:ticket.session,epoch:session.epoch(),slot};
            let entry=session.row(temp_id).expect("row checked above").payload.clone();
            let root=match c.entry(p.root){Ok(root)=>root.file,Err(error)=>{
                let _=reply.send(DirectoryUpdate::Captured{ticket:*ticket,request:*request,result:Err(error)});return;
            }};
            let epoch=session.epoch();let session_cancel=session.cancellation_token();let refresh_revision=p.refresh_revision;let cancel=p.cancel.clone();
            match reads.pool.capture_provisional_entry(*ticket,root.clone(),entry.clone(),cancel.clone(),session_cancel.clone(),*revision,p.query_generation,false){
                Ok(job)=>{reads.provisional_opens.insert(job,PendingProvisionalOpen{ticket:*ticket,query_generation:p.query_generation,request:*request,row:*row,epoch,refresh_revision,root,expected:entry,require_directory:false,cancel,session_cancel,reply:reply.clone()});}
                Err(error)=>{let _=reply.send(DirectoryUpdate::Captured{ticket:*ticket,request:*request,result:Err(error)});}
            }
            return;
        }
    }
    if let Command::Capture {
        ticket,
        revision,
        request,
        one,
        reply,
    } = command
    {
        if let Some(p)=panels.get(&ticket.session).filter(|p|p.ticket==ticket && p.revision==revision && !p.cancel.is_cancelled()) {
            match c.capture_entries(ticket.session,one) {
                Ok(entries)=>resolution::capture(reads,p,entries,resolution::CaptureScope::Projection,request,reply),
                Err(message)=>{let _=reply.send(DirectoryUpdate::Captured{ticket,request,result:Err(message)});}
            }
        } else {
            let _=reply.send(DirectoryUpdate::Captured{ticket,request,result:Err("captured source session/revision changed; no partial operation".into())});
        }
        return;
    }
    if let Command::Close(session) = command {
        if let Some(mut open) = reads.waiting.remove(&session) {
            discard_root_error(&mut open,"close");
            open.cancel.cancel();
        }
        if let Some(open) = reads.opens.remove(&session) {
            open.cancel.cancel();
        }
        if let Some(mut p) = panels.remove(&session) {
            p.cancel.cancel();
            let discard_timer=fm_contracts::directory_timing::enabled().then(Instant::now);
            discard_provisional(&mut p);
            if let Some(t)=discard_timer {fm_contracts::directory_timing::emit("retirement_discard_provisional",&p.path,serde_json::json!({"ticket":p.ticket,"duration_ms":t.elapsed().as_secs_f64()*1000.}));}
            let _ = c.close_panel(session);
            if let Some(n) = watched.get_mut(&p.path) {
                *n -= 1;
                if *n == 0 {
                    if let Some(w) = watcher {
                        let _ = w.unwatch(&p.path);
                    }
                    watched.remove(&p.path);
                }
            }
        }
        return;
    }
    if let Command::Open {
        ticket,
        path,
        expected,
        cancel,
        reply,
    } = command
    {
        if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("actor_open_received",&path,serde_json::json!({"ticket":ticket}));}
        if !panels.contains_key(&ticket.session)
            && !reads.opens.contains_key(&ticket.session)
            && !reads.waiting.contains_key(&ticket.session)
            && panels.len() + reads.opens.len() + reads.waiting.len() >= DIRECTORY_PANELS
        {
            let _ = reply.try_send(DirectoryUpdate::Error {
                ticket,
                message: DIRECTORY_CAPACITY_ERROR.into(),
            });
            return;
        }
        let predecessor = panels.get(&ticket.session)
            .filter(|panel| panel.path.as_os_str() == path.as_os_str() && !panel.dead)
            .map(|panel| panel.root)
            .or_else(|| reads.waiting.get(&ticket.session).or_else(|| reads.opens.get(&ticket.session))
                .filter(|open| open.path.as_os_str() == path.as_os_str())
                .and_then(|open| open.predecessor));
        handle(
            Command::Close(ticket.session),
            c,
            panels,
            watcher,
            watched,
            watch_health,
            reads,
        );
        // Admission is queued before an OS read starts. At most DIRECTORY_PANELS logical
        // panels (live, reading or waiting) exist; four actual I/O slots remain.
        reads.waiting.insert(
            ticket.session,
            PendingOpen {
                predecessor,
                id: 0,
                ticket,
                path,
                expected,
                cancel,
                reply,
                deferred: vec![],
                pending_error: None,
            },
        );
        return;
    }
    let ticket = match &command {
        Command::Rebind { ticket, .. }
        | Command::Refresh { ticket, .. }
        | Command::Options { ticket, .. }
        | Command::Expand { ticket, .. }
        | Command::ExpandObserved { ticket, .. }
        | Command::Page { ticket, .. }
        | Command::Anchor { ticket, .. }
        | Command::Select { ticket, .. }
        | Command::FocusFile { ticket, .. }
        | Command::Capture { ticket, .. }
        | Command::Details { ticket, .. }
        | Command::Diagnostics { ticket, .. }
        | Command::AlphabetJump { ticket, .. }
        | Command::Compare { ticket, .. }
        | Command::ToggleVisibleRow { ticket, .. }
        | Command::CaptureMemory { ticket, .. }
        | Command::RestoreMemory { ticket, .. }
        | Command::RestoreSelectionMemory { ticket, .. }
        => *ticket,
        _ => return,
    };
    let restart = match &command {
        Command::Refresh {cancel,..} => Some((None,cancel.clone(),"refresh")),
        Command::Rebind {bound,cancel,..} => Some((Some(bound.clone()),cancel.clone(),"rebind")),
        _ => None,
    };
    if let Some((bound,cancel,reason)) = restart {
        let pending = reads.waiting.get(&ticket.session).or_else(||reads.opens.get(&ticket.session));
        if pending.is_some_and(|open| ticket.lane == open.ticket.lane
            && ticket.generation >= open.ticket.generation) {
            let mut open = reads.waiting.remove(&ticket.session)
                .or_else(||reads.opens.remove(&ticket.session)).unwrap();
            if fm_contracts::directory_timing::enabled() {
                fm_contracts::directory_timing::emit("actor_root_restarted", &open.path,
                    serde_json::json!({"previous":open.ticket,"ticket":ticket,"job":open.id,"reason":reason}));
            }
            open.cancel.cancel();
            discard_root_error(&mut open,reason);
            open.id = 0; // A late interrupted/deadline Ready must not own the replacement.
            open.ticket = ticket;
            open.cancel = cancel;
            if let Some(bound) = bound {
                // There is no installed catalog to relocate. Verify this application
                // receipt again in a fresh native root read, including its FileId.
                open.path = bound.path;
                open.expected = Some(bound.id);
            }
            // Options belong to the logical view. Row/revision/restore commands
            // belong to the superseded snapshot and must never be relabelled.
            let options = open.deferred.drain(..).filter_map(|queued| match queued.command {
                Command::Options {query_generation,options,..} => Some((query_generation,options)),
                _ => None,
            }).max_by_key(|(generation,_)|*generation);
            if let Some((query_generation,options)) = options {
                open.deferred.push(Command::Options {ticket,query_generation,options}.into());
            }
            reads.waiting.insert(ticket.session, open);
            return;
        }
    }
    if let Some(open) = reads.waiting.get_mut(&ticket.session)
        .or_else(||reads.opens.get_mut(&ticket.session)) {
        if ticket == open.ticket && open.deferred.len() < RESPONSE_QUEUE {
            open.deferred.push(QueuedCommand{command,completion:completion.take()});
        }
        return;
    }
    let discovery_exclusive=matches!(&command,Command::Expand{how:Expansion::All,..}|Command::Expand{how:Expansion::Depth(1..=65535),..}|Command::ExpandObserved{how:Expansion::All,..}|Command::ExpandObserved{how:Expansion::Depth(1..=65535),..}) && discovery_scope::eligible(c,panels,reads).contains(&ticket.session);
    let subtree_target=if discovery_exclusive {if let Command::Expand{row,how:Expansion::All,..}|Command::ExpandObserved{row,how:Expansion::All,..}=&command{discovery_scope::subtree_target(c,panels,ticket.session,*row)}else{None}}else{None};
    let Some(p) = panels.get_mut(&ticket.session) else {
        return;
    };
    if matches!(&command, Command::Refresh { .. } | Command::Rebind { .. })
        && ticket.generation > p.ticket.generation
    {
        c.clear_folder_size_order(ticket.session);
        p.file_focus = None;
        p.ticket = ticket;
    }
    if ticket.generation != p.ticket.generation || ticket.lane != p.ticket.lane {
        read_failure::actor("actor_command_discarded",&p.path,ticket,Some(p.revision),Some(p.query_generation),
            serde_json::json!({"reason":"ticket superseded","current_ticket":p.ticket}));
        return;
    }
    // Defer the complete tracked command above while its root is pending. Dropped
    // commands drop their sender; stale ticket rejection cannot retain fake intent.
    // Normalize only after pending-root deferral: queued selection-only intent
    // must not turn into full session restore when the native root read finishes.
    let mut restore_completion=completion.take();
    let (command,selection_only_restore)=match command {
        Command::RestoreSelectionMemory{ticket,request,memory}=>(Command::RestoreMemory{ticket,request,memory},true),
        command=>(command,false),
    };
    let (command,feedback)=match command {
        Command::ExpandObserved{ticket,row,how,cancel,reply}=>
            (Command::Expand{ticket,row,how,cancel},Some(ExpansionFeedback{row,expanded:how!=Expansion::Collapse,reply})),
        command=>(command,None),
    };
    if matches!(&command,Command::Expand{..}|Command::Refresh{..}|Command::Rebind{..}|Command::RestoreMemory{..}){p.disclosure=None;}
    if matches!(&command,Command::Expand{..}|Command::Refresh{..}|Command::Rebind{..}|Command::RestoreMemory{..}|Command::Options{..}){
        p.branch_projection = None;
    }
    if matches!(
        &command,
        Command::Select { .. }
            | Command::Expand { .. }
            | Command::Rebind { .. }
            | Command::Refresh { .. }
    ) {
        if let Some(mut r) = p.restore.take() {
            restore_output(p,&mut r.completion,
                DirectoryUpdate::MemoryRestored {
                    ticket,
                    request: r.request,
                    result: Err("会话恢复被更新的用户命令或根变更取消".into()),
                },
            );
        }
    }
    if matches!(&command,Command::Refresh{..}|Command::Rebind{..}) {p.coverage.stop();}
    if p.coverage.bounded_scope() && matches!(&command,Command::Options{..}|Command::RestoreMemory{..}) {p.coverage.distrust();}
    // Explicit view edits keep their original publication timing; never carry an
    // ExpandAll budget into a different query, hidden filter, restore or refresh.
    if matches!(&command,Command::Options{..}|Command::Refresh{..}|Command::Rebind{..}|Command::RestoreMemory{..}|Command::Select{..}) {p.publication_budget.reset();}
    if !p.presentation_visible && matches!(&command,Command::Options{..}|Command::Expand{..}|Command::Refresh{..}|Command::Rebind{..}|Command::RestoreMemory{..}) {p.publish_urgent=true;}
    let actor_request=ACTOR_REQUESTS.fetch_add(1,Ordering::Relaxed);
    let command_started=Instant::now();
    let command_detail=match &command {
        Command::Refresh{..}=>serde_json::json!({"command":"refresh"}),
        Command::Rebind{previous,bound,..}=>serde_json::json!({"command":"rebind",
            "previous_id":previous.id,"previous_path":read_failure::path_value(&previous.path),
            "bound_id":bound.id,"bound_path":read_failure::path_value(&bound.path)}),
        Command::Options{query_generation,..}=>serde_json::json!({"command":"options","requested_query_generation":query_generation}),
        Command::Expand{row,how,..}=>serde_json::json!({"command":"expand","row":row,"how":how}),
        Command::Page{revision,start,..}=>serde_json::json!({"command":"page","requested_revision":revision,"start":start}),
        Command::Select{revision,..}=>serde_json::json!({"command":"select","requested_revision":revision}),
        Command::Anchor{row,index,..}=>serde_json::json!({"command":"anchor","row":row,"index":index}),
        Command::Details{row,preview,..}=>serde_json::json!({"command":"details","row":row,"preview":preview}),
        Command::Diagnostics{revision,query_generation,request,..}=>serde_json::json!({"command":"diagnostics","requested_revision":revision,"requested_query_generation":query_generation,"request":request}),
        Command::RestoreMemory{request,..}=>serde_json::json!({"command":"restore_memory","request":request}),
        _=>serde_json::json!({"command":"other"}),
    };
    read_failure::actor("actor_command_started",&p.path,ticket,Some(p.revision),Some(p.query_generation),
        serde_json::json!({"actor_request":actor_request,"command":command_detail}));
    let result = (|| -> std::result::Result<(), String> {
        match command {
            Command::FocusFile { focus, .. } => {
                if focus.accepts_projection(p.query_generation) && p.options.query.is_none() && p.options.search.is_none()
                    && focus.file.id.volume != 0 && focus.file.id.object != 0
                {
                    p.file_focus = Some(focus);
                    p.dirty = true;
                    p.publish_urgent = true;
                }
            }
            Command::RestoreMemory {
                request, memory, ..
            } => {
                let validation = (|| -> Result<(), String> {
                    memory.validate()?;
                    let root = c.entry(p.root)?.file;
                    if p.cancel.is_cancelled()
                        || root.id != memory.root.id
                        || path_key(&root.path) != path_key(&memory.root.path)
                        || p.options != memory.options
                        || memory.query_scope != p.options.query.as_ref().map(|_| if p.options.query_subtree {1}else{0})
                    {
                        return Err("会话恢复的根身份/位置/查询已变化或仍休眠".into());
                    }
                    Ok(())
                })();
                if let Err(e) = validation {
                    restore_output(p,&mut restore_completion,
                        DirectoryUpdate::MemoryRestored {
                            ticket,
                            request,
                            result: Err(e),
                        },
                    );
                } else {
                    let mut parents = memory.parents.clone();
                    if !parents.iter().any(|f| {
                        f.id == memory.root.id && path_key(&f.path) == path_key(&memory.root.path)
                    }) {
                        parents.push(memory.root.clone());
                    }
                    parents.sort_by_key(|x| x.path.components().count());
                    p.memory_revision = p.memory_revision.wrapping_add(1);
                    if let Some(mut old)=p.restore.take(){let event=DirectoryUpdate::MemoryRestored{ticket:p.ticket,request:old.request,result:Err("directory restore replaced by a newer restore".into())};restore_output(p,&mut old.completion,event);}
                    p.restore = Some(PendingRestore {
                        completion: restore_completion.take(),
                        selection_only: selection_only_restore,
                        request,
                        memory,
                        parents: parents.into(),
                        missing_parents: 0,
                        checked_parent: None,
                        verification: None,
                        unavailable_selected: 0,
                    });
                    p.preview_changed = true;
                    p.dirty = true;
                }
            }

            Command::Rebind {
                previous,
                bound,
                cancel,
                ..
            } => {
                let relocated = previous != bound;
                c.rebind_panel(ticket.session, &previous, &bound, &cancel)?;
                p.cancel.cancel();
                discard_provisional(p);
                p.cancel = cancel;
                if p.path != bound.path {
                    if let Some(n) = watched.get_mut(&p.path) {
                        *n -= 1;
                        if *n == 0 {
                            if let Some(w) = watcher {
                                let _ = w.unwatch(&p.path);
                            }
                            watched.remove(&p.path);
                        }
                    }
                    if !watched.contains_key(&bound.path) {
                        if let Some(w) = watcher {
                            if w.watch(&bound.path, if recursive_watch(p) {RecursiveMode::Recursive} else {RecursiveMode::NonRecursive}).is_err() {
                                *watch_health = true;
                            }
                        }
                    }
                    *watched.entry(bound.path.clone()).or_default() += 1;
                }
                p.scan_epoch=p.scan_epoch.wrapping_add(1);
                p.path = bound.path;
                p.inflight.clear();
                p.reuse_expansion=false;
                p.task_error = None;
                if previous.id != bound.id {
                    p.primary = None;
                }
                c.refresh_queue(ticket.session)?;
                p.running = true;
                p.state = LoadState::Loading;
                p.dirty = true;
                p.projection_dirty |= relocated;
                p.preview_changed = true;
            }
            Command::Refresh { cancel, .. } => {
                c.retry_failed_metadata(p.root)?;
                p.refresh_revision=p.refresh_revision.wrapping_add(1);
                p.scan_epoch=p.scan_epoch.wrapping_add(1);
                p.sort_waiting=false;
                p.cancel.cancel();
                discard_provisional(p);
                p.inflight.clear();
                p.reuse_expansion=false;
                p.task_error = None;
                p.cancel = cancel;
                if p.options.query_subtree {c.enqueue_expansion(ticket.session,p.root,Expansion::All)?;p.exhaustive=true;}else{c.refresh_queue(ticket.session)?;}
                p.running = true;
                p.state = LoadState::Loading;
                p.dirty = true;
            }
            Command::Options {
                options,
                query_generation,
                ..
            } => {
                if query_generation >= p.query_generation {
                    if query_generation != p.query_generation || options.query.is_some() || options.search.is_some() {
                        p.file_focus = None;
                    }
                    if options.search.is_some() {
                        crate::local_filter::validate(&options)?;
                    } else if options.query_subtree && (options.query.is_none() || !options.filter.is_empty() || !crate::local_filter::literal(&options)) {
                        return Err("Unsupported local subtree query semantics".into());
                    }
                    let enter_subtree=options.query_subtree && !p.options.query_subtree;
                    let leave_subtree=!options.query_subtree && p.options.query_subtree;
                    // Initial Options travel with Open. Later option changes
                    // retire the preview so results from its old order stay private.
                    if (options != p.options || query_generation > p.query_generation)
                        && (p.revision != 0 || !p.inflight.is_empty()
                            || (options != ViewOptions::default() && c.native_page_order(&options).is_none()))
                    {
                        discard_provisional(p);
                    }
                    let visibility_only = options.show_hidden != p.options.show_hidden && {
                        let mut previous = p.options.clone();
                        previous.show_hidden = options.show_hidden;
                        previous == options
                    };
                    let ordinary_reorder = options.query.is_none() && options.search.is_none()
                        && p.options.query.is_none() && p.options.search.is_none()
                        && options.index_directory.is_none() && p.options.index_directory.is_none()
                        && !options.query_subtree && !p.options.query_subtree && {
                            let mut previous = p.options.clone();
                            previous.sort = options.sort;
                            previous.descending = options.descending;
                            previous.grouping = options.grouping;
                            previous == options
                        };
                    // Equal-generation replays and rejected stale Options do not
                    // own a new restore intent. Only an accepted newer query
                    // revokes the old request before it can apply saved state.
                    if query_generation > p.query_generation {
                        if ordinary_reorder {
                            c.rebind_folder_size_order_query(ticket, p.query_generation, query_generation);
                        } else {
                            c.clear_folder_size_order(ticket.session);
                        }
                        p.coverage.distrust();
                        if let Some(mut r) = p.restore.take() {
                            restore_output(p,&mut r.completion, DirectoryUpdate::MemoryRestored {
                                ticket: p.ticket,
                                request: r.request,
                                result: Err("会话恢复被更新的用户命令或根变更取消".into()),
                            });
                        }
                    }
                    if resolution::requires_exact(&options) {p.reuse_expansion=false;}
                    let repeat_field = ordinary_reorder && p.options.sort == options.sort;
                    let access_only=!visibility_only && !repeat_field && options.sort==SortKey::Accessed && c.require_access_metadata(p.root)?;
                    if options.query != p.options.query || options.filter != p.options.filter {
                        c.select(ticket.session, SelectionCommand::Clear)?;
                        p.primary = None;
                    }
                    if options.query != p.options.query
                        || options.query_offset != p.options.query_offset
                    {
                        p.anchor = None;
                        p.index = 0;
                    }
                    // A display-only projection must not re-arm the existing
                    // one-shot exact-sort recovery scan or access observation.
                    if !visibility_only && !repeat_field { p.sort_waiting=access_only; }
                    if p.options != options { p.memory_revision = p.memory_revision.wrapping_add(1); }
                    // A query reuses the established root authority/cancellation token and IO pool.
                    // New unknown descendants enter the normal All frontier; cached rows alone
                    // cannot make this query Complete. Existing pending native calls stay bounded
                    // by the pool and cannot acquire the new scan epoch.
                    if enter_subtree || leave_subtree {
                        p.scan_epoch=p.scan_epoch.wrapping_add(1);p.inflight.clear();
                        p.reuse_expansion=false;p.coverage.stop();p.task_error=None;
                        p.sort_waiting=false;p.first_structure=true;
                        if enter_subtree {
                            c.enqueue_expansion(ticket.session,p.root,Expansion::All)?;
                            if let Some(w)=watcher.as_ref(){w.expansion_interest(ticket,p.path.clone(),Expansion::All);}
                            p.exhaustive=true;p.running=true;
                            p.last_scan_progress=Instant::now();
                            p.coverage.begin(coverage_baseline::Owner{ticket:p.ticket,memory_revision:p.memory_revision});
                            p.state=LoadState::Loading;
                        } else {c.stop_work(ticket.session)?;if let Some(w)=watcher.as_ref(){w.expansion_interest(ticket,p.path.clone(),Expansion::Collapse);}p.exhaustive=false;p.running=false;p.state=c.state(p.root)?;}
                    }
                    p.empty_check = None;
                    p.options = options;
                    p.query_generation = query_generation;
                    if access_only {output(p,DirectoryUpdate::OrderingPending{ticket:p.ticket,query_generation});}
                    p.dirty = true;
                    p.projection_dirty = true;
                }
            }
            Command::Expand {
                row, how, cancel, ..
            } => {
                if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("actor_expand_received",&p.path,serde_json::json!({"ticket":ticket,"row":row,"how":how}));}
                if !p.projection_dirty && !p.running && p.pending.is_none() && !p.provisional_active {
                    p.branch_projection = p.published_branch_stamp.and_then(|stamp| {
                        c.prepare_branch_projection(ticket.session, p.root, row, how, &p.options, p.projected_total, stamp)
                    });
                }
                let fresh_discovery=coverage_baseline::FRESH_DISCOVERY_ENABLED && discovery_exclusive
                    && matches!(how,Expansion::Depth(n)if n>0) && row==p.root && !recursive_watch(p)
                    && !p.running && !p.coverage.has_debt() && p.options.query.is_none() && p.options.search.is_none()
                    && !resolution::requires_exact(&p.options) && !c.entry(p.root)?.is_link && c.fresh_discovery_root(p.root)?;
                let known_subtree=subtree_target.filter(|_| !recursive_watch(p)&&!p.running&&!p.coverage.has_debt()
                    && p.options.query.is_none()&&p.options.search.is_none()&&!resolution::requires_exact(&p.options));
                if how==Expansion::All && row==p.root && p.options.query.is_none() && p.options.search.is_none() {p.publication_budget.start(p.projected_total);}else{p.publication_budget.reset();}
                p.last_scan_progress=Instant::now();
                p.scan_epoch=p.scan_epoch.wrapping_add(1);
                p.cancel.cancel();
                discard_provisional(p);
                p.inflight.clear();
                p.reuse_expansion=false;
                p.coverage.stop();
                p.task_error = None;
                p.cancel = cancel;
                c.enqueue_expansion(ticket.session, row, how)?;
                if let Some(w)=watcher.as_ref(){
                    let scope=c.entry(row).ok().map(|e|e.file.path);
                    // An optimization must not turn a catalog lookup error into a view failure.
                    w.expansion_interest(ticket,scope.clone().unwrap_or_else(||p.path.clone()),if scope.is_none()&&how!=Expansion::Collapse{Expansion::All}else{how});
                }
                // Mode switch can lose changes outside the requested subtree too.
                // Reconcile all previously known memberships in THIS first pass;
                // unknown siblings remain unexpanded. OR IGNORE retains target All.
                if known_subtree.is_some(){c.reconcile_outside_subtree(ticket.session,row)?;}
                let watched_recursively=recursive_watch(p);
                if how!=Expansion::Collapse {p.watch_recursive=true;}
                // Keep established recursive coverage while this panel lives.
                // Folding changes visible intent; deep notifications must still
                // invalidate cached descendants before a later expansion.
                // A nonrecursive native watch did not validate hidden descendants.
                // Re-entering recursion must scan the requested depth before reuse.
                p.reuse_expansion=watched_recursively && !p.running && how!=Expansion::Collapse && !p.coverage.has_debt() && !resolution::requires_exact(&p.options)
                    && watcher.as_ref().is_some_and(|w|w.registered_recursive(&p.path));
                p.first_structure=true;
                p.sort_waiting=false;
                p.memory_revision = p.memory_revision.wrapping_add(1);
                if how==Expansion::All && row==p.root && (!watched_recursively || p.coverage.has_debt()
                    || !watcher.as_ref().is_some_and(|w|w.registered_recursive(&p.path))) {
                    p.coverage.begin(coverage_baseline::Owner{ticket:p.ticket,memory_revision:p.memory_revision});
                } else if fresh_discovery {p.coverage.begin_discovery(coverage_baseline::Owner{ticket:p.ticket,memory_revision:p.memory_revision});}
                else if let Some(file)=known_subtree{p.coverage.begin_subtree(coverage_baseline::Owner{ticket:p.ticket,memory_revision:p.memory_revision},row,file);}
                p.exhaustive = how == Expansion::All && row == p.root;
                p.running = how != Expansion::Collapse;
                p.state = if p.running {
                    LoadState::Loading
                } else {
                    c.state(p.root)?
                };
                p.dirty = true;
                // Queuing one new branch does not yet change visible membership.
                // Publish its Loading state and wait for the actual child read.
                p.projection_dirty |= how != Expansion::One || p.branch_projection.is_none();
            }
            Command::Page {
                revision, start, ..
            } => {
                if revision == p.revision {
                    p.recent_pages.retain(|s| *s != start);
                    p.recent_pages.push_front(start);
                    p.recent_pages.truncate(DIRECTORY_UI_PAGES);
                    if fm_contracts::directory_timing::enabled() {
                        fm_contracts::directory_timing::emit("actor_page_received", &p.path,
                            serde_json::json!({"ticket":ticket,"start":start}));
                    }
                    let root_identity=c.entry(p.root).ok().map(|entry|NativeIdentity{volume:entry.file.id.volume,file:entry.file.id.object as u128});
                    let provisional=p.provisional_active.then(||p.provisional.as_ref()).flatten()
                        .filter(|session|root_identity==Some(session.root_identity()));
                    let rows=if let Some(session)=provisional {
                        provisional_page(session,start,DIRECTORY_PAGE,first_page_order(c,p))
                    }else{
                        let rows={
                            let _page_timing=fm_contracts::directory_timing::Span::new("catalog_page",&p.path);
                            c.page(ticket.session,start)?
                        };
                        if !resolution::page(reads,p,start,&rows){
                            output(p,DirectoryUpdate::PageDeferred{ticket,revision,start});
                            return Ok(());
                        }
                        rows
                    };
                    output(
                        p,
                        DirectoryUpdate::Page {
                            ticket,
                            revision,
                            query_generation: p.query_generation,
                            start,
                            rows,
                        },
                    );
                }
            }
            Command::Anchor { row, index, .. } => {
                p.anchor = row;
                p.index = index;
            }
            Command::Select {
                revision,
                selection,
                primary,
                ..
            } => {
                if revision != p.revision {
                    let rejected=DirectoryUpdate::Rejected {
                        ticket, revision:p.revision, query_generation:p.query_generation,
                        message:"selection projection changed; retry with current rows".into(),
                    };
                    output(p,rejected);
                    return Ok(());
                }
                if let SelectionCommand::Indices {expected_selection_revision,..}=&selection {
                    if *expected_selection_revision!=p.selection_revision {
                        let rejected=DirectoryUpdate::Rejected {
                            ticket, revision:p.revision, query_generation:p.query_generation,
                            message:"rectangle selection changed before release".into(),
                        };
                        output(p,rejected);
                        return Ok(());
                    }
                }
                if provisional_selection_id(&selection).is_some_and(|row|row.0<0)
                    &&p.provisional.as_ref().is_some_and(|session|{
                        provisional_selection_id(&selection).and_then(|row|row.0.checked_neg())
                            .and_then(|slot|u64::try_from(slot).ok())
                            .is_some_and(|slot|session.row(TemporaryRowId{browse_id:ticket.session,epoch:session.epoch(),slot}).is_some())
                    }) {
                    // Temporary rows are intentionally not written into Catalog.
                    // The UI keeps the local highlight; the authoritative View
                    // replaces it as soon as the scan transaction commits.
                    return Ok(());
                }
                c.select(ticket.session, selection.clone())?;
                p.file_focus = None;
                p.selection_revision = p.selection_revision.wrapping_add(1);
                p.memory_revision = p.memory_revision.wrapping_add(1);
                // Index/range commands without an explicit row originate in keyboard
                // navigation. Reveal the accepted stable row in the same snapshot.
                let reveal = primary.is_none()
                    && matches!(
                        selection,
                        SelectionCommand::Index { .. }
                            | SelectionCommand::Range { .. }
                            | SelectionCommand::RangeFrom { .. }
                    );
                let primary = primary.or_else(|| match selection {
                    SelectionCommand::Index { index, .. } => c.row_at(ticket.session, index).ok(),
                    SelectionCommand::Indices {ref indices,..} => indices.last().and_then(|index|c.row_at(ticket.session,*index).ok()),
                    SelectionCommand::Range { end, .. }
                    | SelectionCommand::RangeFrom { end, .. } => c.row_at(ticket.session, end).ok(),
                    _ => None,
                });
                if primary.is_some() {
                    p.primary = primary;
                    p.preview_changed = true;
                    if reveal {
                        p.anchor = primary;
                        p.index = primary
                            .and_then(|row| c.index_of(ticket.session, row).ok().flatten())
                            .unwrap_or(p.index);
                    }
                }
                if matches!(&selection, SelectionCommand::Clear)||matches!(&selection,SelectionCommand::Indices {indices,mode:SelectionMode::Replace,..} if indices.is_empty()) {
                    p.primary = None;
                }
                p.dirty = true;
                // A user's accepted selection must not wait behind the 200/500ms
                // structural publication cadence. The existing projection path
                // still checks identities and preserves loading/error state.
                p.publish_urgent = true;
            }
            Command::Compare { revision, query_generation, action, .. } => {
                use crate::comparison::Action;
                let current = revision == p.revision && query_generation == p.query_generation
                    && !p.projection_dirty && !p.provisional_active
                    && matches!(p.state, LoadState::Complete | LoadState::Partial(_))
                    && p.options.query.is_none() && p.options.search.is_none();
                match action {
                    Action::Read { cancel, reply } => {
                        let result = if current { c.comparison_members(ticket.session, p.root, &cancel) }
                            else { Err("directory changed during comparison".into()) };
                        let _ = reply.try_send(result);
                    }
                    Action::Select { expected_selection_revision, rows } => {
                        if !current || expected_selection_revision != p.selection_revision || p.restore.is_some() {
                            output(p, DirectoryUpdate::Rejected { ticket, revision: p.revision,
                                query_generation: p.query_generation, message: "comparison selection changed".into() });
                            return Ok(());
                        }
                        p.primary = c.select_comparison(ticket.session, p.root, rows)?;
                        if let Some(row) = p.primary {
                            p.anchor = Some(row);
                            p.index = c.index_of(ticket.session, row)?.unwrap_or(p.index);
                        }
                        p.selection_revision = p.selection_revision.wrapping_add(1);
                        p.memory_revision = p.memory_revision.wrapping_add(1);
                        p.preview_changed = true;
                        p.dirty = true;
                        p.publish_urgent = true;
                    }
                }
            }
            Command::AlphabetJump { reply, .. } => {
                // Public requests are intercepted after admission in dispatch_queue_item.
                // A replay through a different path cannot bypass that check.
                let _=reply.try_send(Err("目录已变化，请重新选择字母。".into()));
            }
            Command::Diagnostics { revision, query_generation, request, .. } => {
                let report = if revision == p.revision && query_generation == p.query_generation {
                    c.diagnostics(p.ticket.session, p.root)
                } else { Err("读取范围已经变化，请重新展开详情".into()) };
                output(p, DirectoryUpdate::Diagnostics { ticket, revision, query_generation, request, report });
            }
            Command::Details { preview, row, .. } => {
                if c.contains(p.root, row)? {
                    let text = c.details(row)?;
                    output(
                        p,
                        DirectoryUpdate::Details {
                            ticket: preview,
                            text,
                        },
                    );
                }
            }
            _ => {}
        }
        Ok(())
    })();
    read_failure::actor("actor_command_returned",&p.path,ticket,Some(p.revision),Some(p.query_generation),
        serde_json::json!({"actor_request":actor_request,"command":command_detail,
            "elapsed_ms":command_started.elapsed().as_secs_f64()*1000.,"error":result.as_ref().err()}));
    if let Err(message) = result {
        output(p, DirectoryUpdate::Error { ticket, message });
    } else if feedback.is_some() {p.disclosure=feedback;}
}

fn install_panel(
    open: PendingOpen,
    entry: Entry,
    c: &mut Catalog,
    panels: &mut HashMap<u64, Panel>,
    watcher: &mut Option<WatchManager>,
    watched: &mut HashMap<PathBuf, usize>,
    watch_health: &mut bool,
    reads: &mut Reads,
) -> Vec<QueuedCommand> {
    if let Some(w)=watcher.as_ref(){w.begin_interests();}
    match c.install_panel_entry(open.ticket.session, &entry, open.predecessor) {
        Ok(root) => {
            let PendingOpen {
                ticket,
                path,
                cancel,
                reply,
                deferred,
                ..
            } = open;
            if !watched.contains_key(&path) {
                if let Some(w) = watcher {
                    if w.watch(&path, RecursiveMode::NonRecursive).is_err() {
                        *watch_health = true;
                    }
                }
            }
            *watched.entry(path.clone()).or_default() += 1;
            let cached_refresh=c.navigation_refresh_pending(root).unwrap_or(false);
            let state = c.state(root).unwrap_or(LoadState::Unknown);
            let has_cached_rows=c.page(ticket.session,0).is_ok_and(|rows|!rows.is_empty());
            let running = !matches!(
                state,
                LoadState::Complete | LoadState::Empty | LoadState::Partial(_)
            );
            if running {
                let _ = c.enqueue_expansion(ticket.session, root, Expansion::One);
            }
            let provisional=if state==LoadState::Unknown&&!cached_refresh&&!has_cached_rows
                && entry.is_dir&&!entry.is_link {
                provisional_epoch().map(|epoch|FirstBatchSession::new(ticket.session,epoch,
                    NativeIdentity{volume:entry.file.id.volume,file:entry.file.id.object as u128},
                    Arc::new(AtomicBool::new(false))))
            }else{None};
            let provisional_active=provisional.is_some();
            panels.insert(
                ticket.session,
                Panel {
                    browse_ready: reads.browse_ready.clone(),
                    first_content_notified: false,
                    disclosure:None,
                    published_branch_stamp: None,
                    branch_projection: None,
                    cache_epoch: cache_epoch(),
                metadata:Default::default(),scan_epoch:0,empty_check:None,sort_waiting:false,
                    ticket,
                    root,
                    path,
                    reply,
                    cancel,
                    options: ViewOptions::default(),
                    revision: 0,
                    selection_revision: 0,
                    memory_revision: 0,
                    refresh_revision: 0,
                    recent_pages: Default::default(),
                    query_generation: 0,
                    anchor: None,
                    index: 0,
                    dirty: true,
                    projection_dirty: true,
                    page_preempt_spent:Arc::new(AtomicBool::new(false)),
                    projected_total: 0,
                    unknown: 0,
                    running,
                    state: if running { LoadState::Loading } else { state },
                    issues: 0,
                    preview_changed: false,
                    last_publish: Instant::now(),
                    pending: None,
                    primary: None,
                    file_focus: None,
                    dead: false,
                    exhaustive: false,
                    restore: None,
                    task_error: None,
                    inflight: HashMap::new(),reuse_expansion:false,first_structure:true,presentation_visible:true,foreground_view_sent:false,has_cached_content:false,coalescing:false,publication_budget:Default::default(),last_scan_progress:Instant::now(),watch_recursive:false,coverage:Default::default(),lease_coverage:Default::default(),
                    provisional,provisional_active,provisional_publish_pending:false,provisional_watch_generation:None,
                    // Establish a root-identity Loading View before the first native
                    // page so the UI can apply its revision-bound provisional rows.
                    publish_urgent: cached_refresh || provisional_active,
                },
            );
            deferred
        }
        Err(message) => {
            // Keep the admitted logical root and its original terminal response.
            // Full mailboxes, Refresh/Rebind and Close use the same bounded path
            // as a failed native root read; deferred row commands stay dormant.
            suspend_root(reads, open, "install_failed", Some(message));
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

// Paste this function inside the existing service.rs #[cfg(test)] mod tests.
// It reuses that module's use super::*, use std::fs, and wait(...) helper.
// Source-reviewed draft only: not compiled or executed by this subtask.
#[test]
fn waiting_root_uses_recycled_slot_before_fifth_tree_scan() {
    use std::sync::{Condvar, Mutex};

    type Gate = Arc<(Mutex<bool>, Condvar)>;

    struct Release(Gate);
    impl Release {
        fn release(&self) {
            *self.0.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
            self.0.1.notify_all();
        }
    }
    impl Drop for Release {
        fn drop(&mut self) {
            self.release();
        }
    }

    enum Evidence {
        Update(DirectoryUpdate),
        RootEntered,
        FifthPrepared,
        ObserverTimeout(&'static str),
    }

    struct Finally<'a> {
        gates: &'a [Release],
        root: &'a Release,
        client: &'a Client,
        sessions: [u64; 2],
        stop: Arc<AtomicBool>,
    }
    impl Drop for Finally<'_> {
        fn drop(&mut self) {
            // Release before stopping observers or requesting actor closure.
            for gate in self.gates {
                gate.release();
            }
            self.root.release();
            for session in self.sessions {
                let _ = self.client.send(Command::Close(session));
            }
            self.stop.store(true, Ordering::Release);
        }
    }

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!(
        "fm-root-slot-fairness-{}-{nonce}",
        std::process::id()
    ));
    assert!(!base.exists());
    let a_path = base.join("a");
    let b_path = base.join("b");
    for n in 0..5 {
        fs::create_dir_all(a_path.join(format!("branch-{n}"))).unwrap();
    }
    fs::create_dir_all(&b_path).unwrap();
    fs::write(b_path.join("sentinel.txt"), b"owned fairness sample").unwrap();

    let a_file = fm_platform_windows::locate(&a_path).unwrap();
    let b_file = fm_platform_windows::locate(&b_path).unwrap();
    let a = Ticket {
        session: 670031,
        lane: Lane::Directory,
        generation: 1,
    };
    let b = Ticket {
        session: 670032,
        lane: Lane::Directory,
        generation: 1,
    };
    let client = Client::start(base.join("cache")).unwrap();
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    client.send(Command::Open {
        ticket: a,
        path: a_path.clone(),
        expected: Some(a_file.id),
        cancel: Cancel::default(),
        reply: reply.clone(),
    }).unwrap();

    let opened = match wait(&rx, |event| {
        matches!(event, DirectoryUpdate::View(v)
            if v.ticket == a && v.rows == 5 && v.state == LoadState::Complete)
            || matches!(event, DirectoryUpdate::Error { .. })
    }) {
        DirectoryUpdate::View(v) => v,
        DirectoryUpdate::Error { message, .. } => panic!("bootstrap A: {message}"),
        _ => unreachable!(),
    };
    assert_eq!(opened.metadata.failed, 0, "bootstrap metadata failure");

    // Successful resolution may publish Metadata without another View.
    if opened.metadata.pending != 0 {
        match wait(&rx, |event| match event {
            DirectoryUpdate::Metadata { ticket, status, .. } =>
                *ticket == a && status.pending == 0,
            DirectoryUpdate::View(v) =>
                v.ticket == a && v.rows == 5 && v.metadata.pending == 0,
            DirectoryUpdate::Error { .. } => true,
            _ => false,
        }) {
            DirectoryUpdate::Metadata { status, .. } =>
                assert_eq!(status.failed, 0, "bootstrap metadata failure"),
            DirectoryUpdate::View(v) =>
                assert_eq!(v.metadata.failed, 0, "bootstrap metadata failure"),
            DirectoryUpdate::Error { message, .. } =>
                panic!("bootstrap metadata: {message}"),
            _ => unreachable!(),
        }
    }

    assert_eq!(opened.cached_rows.len(), 5);
    let mut rows = opened.cached_rows.iter().map(|(_, row)| {
        assert!(row.entry.is_dir && !row.entry.is_link);
        assert_eq!(row.entry.file.path.parent(), Some(a_path.as_path()));
        row.id
    }).collect::<Vec<_>>();
    rows.sort_by_key(|row| row.0);
    rows.dedup();
    assert_eq!(rows.len(), 5);

    let mut prepared = Vec::new();
    let mut gates = Vec::new();
    for row in &rows {
        let (signal, gate) = crate::io_pool::block_test_scan_result(a, *row);
        prepared.push(signal);
        gates.push(Release(gate));
    }
    let fifth = prepared.pop().unwrap();
    let (root_entered, root_gate) =
        crate::io_pool::block_test_root(b_path.clone());
    let root_release = Release(root_gate);

    thread::scope(|scope| {
        // One common upper bound for every phase with native gates held.
        // Bootstrap above has no deliberately held native job.
        let until = Instant::now() + Duration::from_secs(6);
        let left = || until.saturating_duration_since(Instant::now());
        let stop = Arc::new(AtomicBool::new(false));
        let _finally = Finally {
            gates: &gates,
            root: &root_release,
            client: &client,
            sessions: [a.session, b.session],
            stop: stop.clone(),
        };
        let (evidence_tx, evidence_rx) = mpsc::channel();

        // Drain throughout the experiment, excluding reply backpressure.
        // The timeout only bounds observer shutdown; receiving an update
        // wakes immediately and does not delay native work or actor work.
        let updates_tx = evidence_tx.clone();
        let updates_stop = stop.clone();
        scope.spawn(move || {
            while !updates_stop.load(Ordering::Acquire) {
                match rx.recv_timeout(Duration::from_millis(10)) {
                    Ok(update) => {
                        if updates_tx.send(Evidence::Update(update)).is_err() {
                            break;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });

        client.send(Command::Expand {
            ticket: a,
            row: opened.root,
            how: Expansion::All,
            cancel: Cancel::default(),
        }).unwrap();

        // Independent sibling work is selected in node-ID order.
        // Each signal precedes Ready delivery: four signals prove four
        // native ScanStage jobs still own all four active reservations.
        for signal in &prepared {
            signal.recv_timeout(left())
                .expect("PRECONDITION: four A ScanStages must occupy four slots");
        }

        client.send(Command::Open {
            ticket: b,
            path: b_path.clone(),
            expected: Some(b_file.id),
            cancel: Cancel::default(),
            reply: reply.clone(),
        }).unwrap();

        // Dedicated reply acknowledges the FIFO after Open(B), independently
        // of View revision. Capture may legitimately return Err here.
        let (ack, ack_rx) = mpsc::sync_channel(1);
        client.send(Command::CaptureMemory {
            ticket: a,
            revision: None,
            request: 670033,
            fractional_ratio: 0.,
            reply: ack,
        }).unwrap();
        assert!(matches!(
            ack_rx.recv_timeout(left()).expect("PRECONDITION: Open(B) FIFO barrier"),
            DirectoryUpdate::MemoryCaptured {
                ticket, request: 670033, ..
            } if ticket == a
        ));
        assert!(matches!(root_entered.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "PRECONDITION: B entered despite four held A reservations");
        assert!(matches!(fifth.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "PRECONDITION: fifth A entered despite four held A reservations");

        let root_tx = evidence_tx.clone();
        scope.spawn(move || {
            let event = if root_entered.recv_timeout(
                until.saturating_duration_since(Instant::now())
            ).is_ok() {
                Evidence::RootEntered
            } else {
                Evidence::ObserverTimeout("B root")
            };
            let _ = root_tx.send(event);
        });
        let fifth_tx = evidence_tx.clone();
        scope.spawn(move || {
            let event = if fifth.recv_timeout(
                until.saturating_duration_since(Instant::now())
            ).is_ok() {
                Evidence::FifthPrepared
            } else {
                Evidence::ObserverTimeout("fifth A scan")
            };
            let _ = fifth_tx.send(event);
        });

        let drained = crate::io_pool::observe_test_scan_drained(a, rows[0]);
        gates[0].release();
        drained.recv_timeout(left())
            .expect("PRECONDITION: released A result must recycle one slot");

        let next_gate = || loop {
            match evidence_rx.recv_timeout(left())
                .expect("WITNESS: admission event deadline")
            {
                Evidence::RootEntered => break true,
                Evidence::FifthPrepared => break false,
                Evidence::ObserverTimeout(name) => panic!("WITNESS: {name} timed out"),
                Evidence::Update(DirectoryUpdate::Error { message, .. }) =>
                    panic!("WITNESS: actor error: {message}"),
                Evidence::Update(_) => {}
            }
        };
        let root_was_first = next_gate();
        eprintln!(
            "FAIRNESS_WITNESS first_recycled_slot={}",
            if root_was_first { "B_root" } else { "A_fifth_scan" }
        );

        // Do not release this second reservation until the first witness is
        // received. Thus delayed relay scheduling cannot reverse the result:
        // the other job cannot enter before this release at all.
        // B's root gate remains CLOSED, so B cannot advance to its own scan.
        gates[1].release();
        assert_ne!(root_was_first, next_gate(), "WITNESS: expected the other job");

        // Fail specifically on the scheduling invariant, after both positive
        // gate observations. B completion is a separate success-path control.
        assert!(root_was_first,
            "FAIRNESS: waiting B root lost recycled slot to fifth A scan");

        root_release.release();
        for gate in &gates {
            gate.release();
        }
        loop {
            match evidence_rx.recv_timeout(left())
                .expect("CONTROL: B must complete after all gates release")
            {
                Evidence::Update(DirectoryUpdate::View(v))
                    if v.ticket == b && v.rows == 1 && v.state == LoadState::Complete =>
                {
                    assert_eq!(v.root_file.as_ref(), Some(&b_file));
                    assert!(v.cached_rows.iter().any(|(_, row)|
                        row.entry.file.path == b_path.join("sentinel.txt")));
                    break;
                }
                Evidence::Update(DirectoryUpdate::Error { message, .. }) =>
                    panic!("CONTROL: actor error: {message}"),
                Evidence::ObserverTimeout(name) => panic!("CONTROL: {name} timed out"),
                _ => {}
            }
        }
    });
    // Keep this bounded owned fixture; never recursively delete in Drop.
}


    #[test]
    fn first_visible_rows_arrive_with_each_new_directory_view_without_a_page_request() {
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base=std::env::temp_dir().join(format!("fm-first-view-{}-{nonce}",std::process::id()));
        assert!(!base.exists());fs::create_dir_all(base.join("a")).unwrap();fs::create_dir_all(base.join("b")).unwrap();
        fs::write(base.join("a/first-a.txt"),b"owned a").unwrap();fs::write(base.join("b/first-b.txt"),b"owned b").unwrap();
        let client=Client::start(base.join("cache")).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
        for (generation,folder,name) in [(1,"a","first-a.txt"),(2,"b","first-b.txt")] {
            let ticket=Ticket{session:1,lane:Lane::Directory,generation};
            client.send(Command::Open{ticket,path:base.join(folder),expected:None,cancel:Cancel::default(),reply:reply.clone()}).unwrap();
            let view=match wait(&rx,|event|matches!(event,DirectoryUpdate::View(view) if view.ticket==ticket&&view.rows>0)) {
                DirectoryUpdate::View(view)=>view,_=>unreachable!(),
            };
            assert_eq!(view.rows,1);assert_eq!(view.cached_rows.len(),1,"the first nonempty View must carry the visible rows");
            assert_eq!(view.cached_rows[0].0,0);assert_eq!(view.cached_rows[0].1.entry.name,name);
            assert_eq!(view.cached_rows[0].1.entry.file.path,base.join(folder).join(name));
            assert_eq!(view.root_file.as_ref().unwrap().path,base.join(folder));
        }
        client.send(Command::Close(1)).unwrap();drop(client);drop(reply);drop(rx);
        assert_eq!(base.parent(),Some(std::env::temp_dir().as_path()));let _=fs::remove_dir_all(base);
    }

    #[test]
    fn marquee_selection_is_atomic_and_rejects_a_stale_selection_version() {
        let base=std::env::temp_dir().join(format!("fm-marquee-selection-{}",std::process::id()));assert!(!base.exists());fs::create_dir_all(base.join("root")).unwrap();
        for n in 0..4 {fs::write(base.join(format!("root/{n}.txt")),b"owned").unwrap();}
        let client=Client::start(base.join("cache")).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);let ticket=Ticket{session:1,lane:Lane::Directory,generation:1};
        client.send(Command::Open{ticket,path:base.join("root"),expected:None,cancel:Cancel::default(),reply}).unwrap();
        let mut view=match wait(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.rows==4&&!matches!(v.state,LoadState::Loading))){DirectoryUpdate::View(v)=>v,_=>unreachable!()};
        thread::park_timeout(Duration::from_millis(150));for event in rx.try_iter(){if let DirectoryUpdate::View(v)=event {view=v;}}
        client.send(Command::Select{ticket,revision:view.revision,selection:SelectionCommand::Indices{indices:vec![0,2],mode:SelectionMode::Replace,expected_selection_revision:view.selection_revision},primary:None}).unwrap();
        let selected=match wait(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.selected==2)){DirectoryUpdate::View(v)=>v,_=>unreachable!()};assert_eq!(selected.revision,view.revision);assert_eq!(selected.selection_revision,view.selection_revision+1);
        client.send(Command::Select{ticket,revision:view.revision,selection:SelectionCommand::Indices{indices:vec![1],mode:SelectionMode::Replace,expected_selection_revision:view.selection_revision},primary:None}).unwrap();
        match wait(&rx,|e|matches!(e,DirectoryUpdate::Rejected{..}|DirectoryUpdate::Error{..})) {
            DirectoryUpdate::Rejected{ticket:actual,revision,query_generation,message}=>{
                assert_eq!(actual,ticket);assert_eq!(revision,selected.revision);assert_eq!(query_generation,selected.query_generation);
                assert_eq!(message,"rectangle selection changed before release");
            }
            DirectoryUpdate::Error{message,..}=>panic!("stale rectangle must not fail the readable directory: {message}"),
            _=>unreachable!(),
        }
        client.send(Command::Page{ticket,revision:view.revision,start:0}).unwrap();let rows=match wait(&rx,|e|matches!(e,DirectoryUpdate::Page{..})){DirectoryUpdate::Page{rows,..}=>rows,_=>unreachable!()};
        assert_eq!(rows.len(),4);
        assert_eq!(rows.iter().enumerate().filter(|(_,r)|r.selected).map(|(i,_)|i).collect::<Vec<_>>(),vec![0,2]);
        for row in &rows {assert_eq!(row.entry.file,fm_platform_windows::locate(&row.entry.file.path).unwrap());}
        assert_eq!(selected.primary.as_ref().map(|(row,_)|*row),Some(rows[2].id));
        client.send(Command::Select{ticket,revision:selected.revision,selection:SelectionCommand::One{row:rows[1].id,toggle:false},primary:Some(rows[1].id)}).unwrap();
        let next=match wait(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.selected==1&&v.selection_revision==selected.selection_revision+1)) {DirectoryUpdate::View(v)=>v,_=>unreachable!()};
        assert_eq!(next.rows,4);assert_eq!(next.revision,selected.revision);assert_eq!(next.primary.as_ref().map(|(row,_)|*row),Some(rows[1].id));
        client.send(Command::Page{ticket,revision:next.revision,start:0}).unwrap();
        let next_rows=match wait(&rx,|e|matches!(e,DirectoryUpdate::Page{..})){DirectoryUpdate::Page{rows,..}=>rows,_=>unreachable!()};
        assert_eq!(next_rows.iter().map(|row|row.entry.file.id).collect::<Vec<_>>(),rows.iter().map(|row|row.entry.file.id).collect::<Vec<_>>());
        assert_eq!(next_rows.iter().enumerate().filter(|(_,row)|row.selected).map(|(index,_)|index).collect::<Vec<_>>(),vec![1]);
        client.send(Command::Close(1)).unwrap();drop(client);assert_eq!(base.parent(),Some(std::env::temp_dir().as_path()));let _=fs::remove_dir_all(base);
    }
    #[test]
    fn stale_projection_selection_is_rejected_without_losing_real_rows() {
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base=std::env::temp_dir().join(format!("fm-stale-projection-{}-{nonce}",std::process::id()));
        assert!(!base.exists());fs::create_dir_all(base.join("root")).unwrap();fs::create_dir(base.join("owned-tags")).unwrap();
        for n in 0..3 {fs::write(base.join(format!("root/{n}.txt")),b"owned").unwrap();}
        let root=fm_platform_windows::locate(&base.join("root")).unwrap();
        let client=Client::start_with_tag_catalog(base.join("cache"),Some(base.join("owned-tags"))).unwrap();
        let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);let ticket=Ticket{session:1,lane:Lane::Directory,generation:1};
        client.send(Command::Open{ticket,path:root.path.clone(),expected:Some(root.id),cancel:Cancel::default(),reply}).unwrap();
        let first=match wait(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.rows==3&&v.state==LoadState::Complete)){DirectoryUpdate::View(v)=>v,_=>unreachable!()};
        client.send(Command::Page{ticket,revision:first.revision,start:0}).unwrap();
        let original=match wait(&rx,|e|matches!(e,DirectoryUpdate::Page{..})){DirectoryUpdate::Page{rows,..}=>rows,_=>unreachable!()};
        assert_eq!(original.len(),3);
        client.send(Command::Options{ticket,query_generation:7,options:ViewOptions{descending:true,..Default::default()}}).unwrap();
        let current=match wait(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.query_generation==7&&v.revision>first.revision&&v.state==LoadState::Complete)){DirectoryUpdate::View(v)=>v,_=>unreachable!()};
        assert_eq!(current.root_file.as_ref(),Some(&root));assert_eq!(current.rows,3);
        client.send(Command::Select{ticket,revision:first.revision,selection:SelectionCommand::One{row:original[0].id,toggle:false},primary:Some(original[0].id)}).unwrap();
        match wait(&rx,|e|matches!(e,DirectoryUpdate::Rejected{..}|DirectoryUpdate::Error{..})) {
            DirectoryUpdate::Rejected{ticket:actual,revision,query_generation,message}=>{
                assert_eq!(actual,ticket);assert_eq!(revision,current.revision);assert_eq!(query_generation,7);
                assert_eq!(message,"selection projection changed; retry with current rows");
            }
            DirectoryUpdate::Error{message,..}=>panic!("stale row input must not fail the readable directory: {message}"),
            _=>unreachable!(),
        }
        client.send(Command::Page{ticket,revision:current.revision,start:0}).unwrap();
        let rows=match wait(&rx,|e|matches!(e,DirectoryUpdate::Page{..})){DirectoryUpdate::Page{rows,..}=>rows,_=>unreachable!()};
        assert_eq!(rows.len(),3);assert!(rows.iter().all(|row|!row.selected));
        assert_eq!(rows.iter().map(|row|row.entry.file.id).collect::<Vec<_>>(),original.iter().rev().map(|row|row.entry.file.id).collect::<Vec<_>>());
        for row in &rows {assert_eq!(row.entry.file,fm_platform_windows::locate(&row.entry.file.path).unwrap());}
        client.send(Command::Select{ticket,revision:current.revision,selection:SelectionCommand::One{row:rows[0].id,toggle:false},primary:Some(rows[0].id)}).unwrap();
        let accepted=match wait(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.selected==1&&v.selection_revision==current.selection_revision+1)){DirectoryUpdate::View(v)=>v,_=>unreachable!()};
        assert_eq!(accepted.rows,3);assert_eq!(accepted.revision,current.revision);assert_eq!(accepted.query_generation,7);
        assert_eq!(accepted.root_file.as_ref(),Some(&root));assert_eq!(accepted.primary.as_ref().map(|(row,_)|*row),Some(rows[0].id));
        client.send(Command::Close(ticket.session)).unwrap();
        // Retain this bounded owned fixture; the actor releases its private cache.
    }
    #[test]
    fn p0_selection_keeps_data_revision_and_does_not_request_a_page() {
        let base=std::env::temp_dir().join(format!("fm-p0-selection-{}",std::process::id()));
        assert!(!base.exists());fs::create_dir_all(base.join("root")).unwrap();
        fs::write(base.join("root/a.txt"),b"selection sample").unwrap();
        let client=Client::start(base.join("cache")).unwrap();
        let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
        let ticket=Ticket{session:1,lane:Lane::Directory,generation:1};
        client.send(Command::Open{ticket,path:base.join("root"),expected:None,cancel:Cancel::default(),reply}).unwrap();
        let mut view=match wait(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.rows==1 && !matches!(v.state,LoadState::Loading))) {DirectoryUpdate::View(v)=>v,_=>unreachable!()};
        thread::park_timeout(Duration::from_millis(150));
        for e in rx.try_iter(){if let DirectoryUpdate::View(v)=e {view=v;}}
        client.send(Command::Page{ticket,revision:view.revision,start:0}).unwrap();
        let row=match wait(&rx,|e|matches!(e,DirectoryUpdate::Page{..})){DirectoryUpdate::Page{rows,..}=>rows[0].id,_=>unreachable!()};
        client.send(Command::Select{ticket,revision:view.revision,selection:SelectionCommand::One{row,toggle:false},primary:Some(row)}).unwrap();
        let selected=match wait(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.selected==1)){DirectoryUpdate::View(v)=>v,_=>unreachable!()};
        client.send(Command::Close(1)).unwrap();drop(client);
        assert_eq!(selected.revision,view.revision,"selection must not invalidate paged directory data");
        assert_eq!(selected.selection_revision,view.selection_revision+1);
        assert!(selected.cached_rows.iter().any(|(_,r)|r.id==row && r.selected),"view commits the selected row without another Page request");
        assert!(!rx.try_iter().any(|e|matches!(e,DirectoryUpdate::Page{..})),"selection must not emit replacement pages");
        assert_eq!(base.parent(),Some(std::env::temp_dir().as_path()));
        let _=fs::remove_dir_all(base);
    }
    #[test]
    fn root_burst_waits_for_four_slots_keeps_options_and_cancels_waiting_panel() {
        let base =
            std::env::temp_dir().join(format!("fm-m8-root-admission-{}", std::process::id()));
        assert!(!base.exists());
        fs::create_dir_all(base.join("root")).unwrap();
        fs::write(base.join("root/a.txt"), b"private admission sample").unwrap();
        struct Release(std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>);
        impl Drop for Release {
            fn drop(&mut self) {
                *self.0.0.lock().unwrap() = true;
                self.0.1.notify_all();
            }
        }
        let mut started = Vec::new();
        let mut releases = Vec::new();
        for n in 1..=4 {
            let path = base.join(format!("slow-{n}"));
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("a.txt"), b"private gated root").unwrap();
            let (signal, gate) = crate::io_pool::block_test_root(path);
            started.push(signal);
            releases.push(Release(gate));
        }
        let client = Client::start(base.join("cache")).unwrap();
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        for session in 1..=8 {
            let ticket = Ticket {
                session,
                lane: Lane::Directory,
                generation: 1,
            };
            client
                .send(Command::Open {
                    expected: None,
                    ticket,
                    path: if session <= 4 {
                        base.join(format!("slow-{session}"))
                    } else {
                        base.join("root")
                    },
                    cancel: Cancel::default(),
                    reply: reply.clone(),
                })
                .unwrap();
            client
                .send(Command::Options {
                    ticket,
                    query_generation: session,
                    options: ViewOptions {
                        filter: "a.txt".into(),
                        ..Default::default()
                    },
                })
                .unwrap();
        }
        for signal in started {
            signal.recv_timeout(Duration::from_secs(2)).unwrap();
        }
        thread::park_timeout(Duration::from_millis(100));
        assert!(
            !rx.try_iter()
                .any(|e| matches!(e, DirectoryUpdate::Error { .. })),
            "unsubmitted reads wait instead of failing on occupied slots"
        );
        client.send(Command::Close(8)).unwrap();
        thread::park_timeout(Duration::from_millis(30));
        drop(releases);
        let until = Instant::now() + Duration::from_secs(4);
        let mut complete = std::collections::HashSet::new();
        while complete.len() < 7 && Instant::now() < until {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(DirectoryUpdate::View(v))
                    if v.rows == 1
                        && v.query_generation == v.ticket.session
                        && matches!(v.state, LoadState::Complete | LoadState::Partial(_)) =>
                {
                    assert_ne!(v.ticket.session, 8);
                    complete.insert(v.ticket.session);
                }
                Ok(DirectoryUpdate::Error { message, .. }) => {
                    panic!("unexpected root admission error: {message}")
                }
                _ => {}
            }
        }
        assert_eq!(
            complete.len(),
            7,
            "waiting roots retain options and finish after slots release"
        );
        for session in 1..8 {
            client.send(Command::Close(session)).unwrap();
        }
        drop(client);
        drop(reply);
        drop(rx);
        // Keep the small bounded source fixture; actor releases its private cache lease.
    }
    #[test]
    fn cancellation_terminal_keeps_unknown_descendants_and_current_snapshot() {
        let base =
            std::env::temp_dir().join(format!("fm-m2-cancel-terminal-{}", std::process::id()));
        assert!(!base.exists());
        fs::create_dir_all(base.join("root/a")).unwrap();
        fs::create_dir_all(base.join("root/b")).unwrap();
        let client = Client::start(base.join("cache")).unwrap();
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let ticket = Ticket {
            session: 1,
            lane: Lane::Directory,
            generation: 1,
        };
        client
            .send(Command::Open {
                expected: None,
                ticket,
                path: base.join("root"),
                cancel: Cancel::default(),
                reply: reply.clone(),
            })
            .unwrap();
        let initial = match wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v) if v.rows==2&&v.state==LoadState::Complete),
        ) {
            DirectoryUpdate::View(v) => v,
            _ => unreachable!(),
        };
        assert_eq!(initial.unknown, 2);
        let cancel = Cancel::default();
        cancel.cancel();
        client
            .send(Command::Expand {
                ticket,
                row: initial.root,
                how: Expansion::All,
                cancel,
            })
            .unwrap();
        let terminal = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v) if v.revision>initial.revision&&v.state==LoadState::Cancelled),
        );
        assert!(
            matches!(terminal,DirectoryUpdate::View(v) if v.rows==2&&v.unknown==2&&v.issues==0)
        );
        client.send(Command::Close(1)).unwrap();
        drop(client);
        drop(reply);
        drop(rx);
        for _ in 0..100 {
            if !base.join("cache").exists() {
                break;
            }
            thread::park_timeout(Duration::from_millis(10));
        }
        assert!(!base.join("cache").exists());
        assert_eq!(base.parent(), Some(std::env::temp_dir().as_path()));
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn corrupt_inactive_process_cache_is_rebuilt_after_owner_lock() {
        let base = std::env::temp_dir().join(format!("fm-m2-corrupt-cache-{}", std::process::id()));
        assert!(!base.exists());
        fs::create_dir_all(base.join("cache")).unwrap();
        fs::create_dir_all(base.join("root")).unwrap();
        fs::write(
            base.join("cache/catalog-v2.sqlite"),
            b"interrupted disposable cache",
        )
        .unwrap();
        fs::write(base.join("root/current.txt"), b"current source").unwrap();
        let client = Client::start(base.join("cache")).unwrap();
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let ticket = Ticket {
            session: 1,
            lane: Lane::Directory,
            generation: 1,
        };
        client
            .send(Command::Open {
                expected: None,
                ticket,
                path: base.join("root"),
                cancel: Cancel::default(),
                reply: reply.clone(),
            })
            .unwrap();
        let update = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v) if v.ticket==ticket&&v.rows==1&&v.state==LoadState::Complete),
        );
        assert!(matches!(update,DirectoryUpdate::View(v) if v.unknown==0));
        client.send(Command::Close(1)).unwrap();
        drop(client);
        drop(reply);
        drop(rx);
        for _ in 0..100 {
            if !base.join("cache").exists() {
                break;
            }
            thread::park_timeout(Duration::from_millis(10));
        }
        assert!(!base.join("cache").exists());
        assert_eq!(base.parent(), Some(std::env::temp_dir().as_path()));
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn asynchronous_expansion_finishes_depth_and_all_after_initial_snapshot() {
        let base =
            std::env::temp_dir().join(format!("fm-m2-expand-service-{}", std::process::id()));
        assert!(!base.exists());
        fs::create_dir_all(base.join("root/parent/child/grand")).unwrap();
        fs::create_dir_all(base.join("root/empty")).unwrap();
        fs::write(base.join("root/parent/parent.txt"), b"P").unwrap();
        fs::write(base.join("root/parent/child/grand/deep.txt"), b"D").unwrap();
        let client = Client::start(base.join("cache")).unwrap();
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let ticket = Ticket {
            session: 1,
            lane: Lane::Directory,
            generation: 1,
        };
        let initial = Cancel::default();
        client
            .send(Command::Open {
                expected: None,
                ticket,
                path: base.join("root"),
                cancel: initial.clone(),
                reply: reply.clone(),
            })
            .unwrap();
        let root = match wait(
            &rx,
            |e| matches!(e, DirectoryUpdate::View(v) if v.ticket == ticket && v.state == LoadState::Complete),
        ) {
            DirectoryUpdate::View(v) => v.root,
            _ => unreachable!(),
        };
        initial.cancel();
        let depth = Cancel::default();
        client
            .send(Command::Expand {
                ticket,
                row: root,
                how: Expansion::Depth(2),
                cancel: depth.clone(),
            })
            .unwrap();
        let view = wait(
            &rx,
            |e| matches!(e, DirectoryUpdate::View(v) if v.ticket == ticket && v.rows == 4 && v.state == LoadState::Complete),
        );
        assert!(matches!(view, DirectoryUpdate::View(v) if v.unknown == 1));
        depth.cancel();
        client
            .send(Command::Expand {
                ticket,
                row: root,
                how: Expansion::All,
                cancel: Cancel::default(),
            })
            .unwrap();
        let view = wait(
            &rx,
            |e| matches!(e, DirectoryUpdate::View(v) if v.ticket == ticket && v.rows == 6 && v.state == LoadState::Complete),
        );
        assert!(matches!(view, DirectoryUpdate::View(v) if v.unknown == 0));
        client.send(Command::Close(ticket.session)).unwrap();
        drop(client);
        drop(reply);
        drop(rx);
        for _ in 0..100 {
            if !base.join("cache").exists() {
                break;
            }
            thread::park_timeout(Duration::from_millis(10));
        }
        assert!(!base.join("cache").exists());
        assert_eq!(base.parent(), Some(std::env::temp_dir().as_path()));
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn blocked_root_read_does_not_block_local_panels_or_cached_queries() {
        let base = std::env::temp_dir().join(format!("fm-m2-blocked-{}", std::process::id()));
        assert!(!base.exists());
        fs::create_dir_all(base.join("slow")).unwrap();
        fs::create_dir_all(base.join("local")).unwrap();
        fs::write(base.join("local/a.txt"), b"local").unwrap();
        let (started, gate) = crate::io_pool::block_test_root(base.join("slow"));
        struct Release(std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>);
        impl Drop for Release {
            fn drop(&mut self) {
                *self.0.0.lock().unwrap() = true;
                self.0.1.notify_all();
            }
        }
        let release = Release(gate);
        let client = Client::start(base.join("cache")).unwrap();
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let ticket = Ticket {
            session: 1,
            lane: Lane::Directory,
            generation: 1,
        };
        let cancel = Cancel::default();
        client
            .send(Command::Open {
                expected: None,
                ticket,
                path: base.join("slow"),
                cancel: cancel.clone(),
                reply: reply.clone(),
            })
            .unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        let local = Ticket {
            session: 2,
            ..ticket
        };
        let began = Instant::now();
        client
            .send(Command::Open {
                expected: None,
                ticket: local,
                path: base.join("local"),
                cancel: Cancel::default(),
                reply: reply.clone(),
            })
            .unwrap();
        let _initial_view = match wait(
            &rx,
            |e| matches!(e, DirectoryUpdate::View(v) if v.ticket == local && v.state == LoadState::Complete),
        ) {
            DirectoryUpdate::View(v) => v,
            _ => unreachable!(),
        };
        assert!(began.elapsed() < Duration::from_secs(2));
        client
            .send(Command::Options {
                ticket: local,
                query_generation: 7,
                options: ViewOptions {
                    filter: "a.txt".into(),
                    ..Default::default()
                },
            })
            .unwrap();
        let view = match wait(
            &rx,
            |e| matches!(e, DirectoryUpdate::View(v) if v.ticket == local && v.query_generation == 7),
        ) {
            DirectoryUpdate::View(v) => v,
            _ => unreachable!(),
        };
        assert_eq!(view.rows, 1);
        client
            .send(Command::Page {
                ticket: local,
                revision: view.revision,
                start: 0,
            })
            .unwrap();
        assert!(
            matches!(wait(&rx, |e| matches!(e, DirectoryUpdate::Page { .. })), DirectoryUpdate::Page { rows, .. } if rows.len() == 1 && rows[0].entry.name == "a.txt")
        );
        cancel.cancel();
        client.send(Command::Close(ticket.session)).unwrap();
        drop(release);
        thread::park_timeout(Duration::from_millis(100));
        assert!(
            !rx.try_iter()
                .any(|e| matches!(e, DirectoryUpdate::View(v) if v.ticket == ticket))
        );
        client.send(Command::Close(local.session)).unwrap();
        drop(client);
        drop(reply);
        drop(rx);
        for _ in 0..100 {
            if !base.join("cache").exists() {
                break;
            }
            thread::park_timeout(Duration::from_millis(10));
        }
        assert!(!base.join("cache").exists());
        assert_eq!(base.parent(), Some(std::env::temp_dir().as_path()));
        fs::remove_dir_all(base).unwrap();
    }
    fn wait(
        rx: &Receiver<DirectoryUpdate>,
        pred: impl Fn(&DirectoryUpdate) -> bool,
    ) -> DirectoryUpdate {
        let until = Instant::now() + Duration::from_secs(8);
        loop {
            let e = rx
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .expect("directory actor response deadline");
            if pred(&e) {
                return e;
            }
        }
    }
    fn wait_preserving(
        rx: &Receiver<DirectoryUpdate>,
        deferred: &mut std::collections::VecDeque<DirectoryUpdate>,
        label: &str,
        pred: impl Fn(&DirectoryUpdate) -> bool,
    ) -> DirectoryUpdate {
        if let Some(index)=deferred.iter().position(&pred) {return deferred.remove(index).unwrap();}
        let until=Instant::now()+Duration::from_secs(8);
        loop {
            let event=rx.recv_timeout(until.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|_|panic!("directory actor response deadline while waiting for {label}"));
            if pred(&event){return event;}
            deferred.push_back(event);
        }
    }
    #[test]
    fn native_changes_update_shared_panels_and_reject_stale_capture() {
        let base = std::env::temp_dir().join(format!("fm-m2-service-{}", std::process::id()));
        assert!(!base.exists());
        fs::create_dir_all(base.join("root")).unwrap();
        fs::write(base.join("root/a.txt"), b"A").unwrap();
        let client = Client::start(base.join("cache")).unwrap();
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let t1 = Ticket {
            session: 1,
            lane: Lane::Directory,
            generation: 1,
        };
        let t2 = Ticket { session: 2, ..t1 };
        client
            .send(Command::Open {
                expected: None,
                ticket: t1,
                path: base.join("root"),
                cancel: Cancel::default(),
                reply: reply.clone(),
            })
            .unwrap();
        let v1 = match wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v) if v.ticket==t1 && v.state==LoadState::Complete),
        ) {
            DirectoryUpdate::View(v) => v,
            _ => unreachable!(),
        };
        client
            .send(Command::Open {
                expected: None,
                ticket: t2,
                path: base.join("root"),
                cancel: Cancel::default(),
                reply: reply.clone(),
            })
            .unwrap();
        let v2 = match wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v) if v.ticket==t2 && v.state==LoadState::Complete),
        ) {
            DirectoryUpdate::View(v) => v,
            _ => unreachable!(),
        };
        client
            .send(Command::Page {
                ticket: t2,
                revision: v2.revision,
                start: 0,
            })
            .unwrap();
        let row = match wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::Page{ticket,..} if *ticket==t2),
        ) {
            DirectoryUpdate::Page { rows, .. } => rows[0].id,
            _ => unreachable!(),
        };
        client
            .send(Command::Select {
                ticket: t2,
                revision: v2.revision,
                selection: SelectionCommand::One { row, toggle: false },
                primary: Some(row),
            })
            .unwrap();
        wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v) if v.ticket==t2 && v.selected==1),
        );
        fs::rename(base.join("root/a.txt"), base.join("root/renamed.txt")).unwrap();
        let mut seen = std::collections::HashSet::new();
        let mut selected_view = None;
        let until = Instant::now() + Duration::from_secs(8);
        while seen.len() < 2 {
            let e = rx
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .unwrap();
            if let DirectoryUpdate::View(v) = e {
                if v.ticket == t1 && v.revision > v1.revision && v.rows == 1 && v.preview_changed {
                    seen.insert(1);
                }
                if v.ticket == t2
                    && v.primary
                        .as_ref()
                        .is_some_and(|(id, e)| *id == row && e.file.path.ends_with("renamed.txt"))
                {
                    assert_eq!(v.selected, 1);
                    seen.insert(2);
                    selected_view = Some(v);
                }
            }
        }
        let view = selected_view.unwrap();
        client
            .send(Command::Capture {
                ticket: t2,
                revision: view.revision,
                request: 1,
                one: None,
                reply: reply.clone(),
            })
            .unwrap();
        match wait(&rx, |e| {
            matches!(e, DirectoryUpdate::Captured { request: 1, .. })
        }) {
            DirectoryUpdate::Captured { result, .. } => {
                assert!(result.unwrap()[0].path.ends_with("renamed.txt"))
            }
            _ => unreachable!(),
        }
        client
            .send(Command::Capture {
                ticket: t2,
                revision: 0,
                request: 2,
                one: None,
                reply: reply.clone(),
            })
            .unwrap();
        assert!(matches!(
            wait(&rx, |e| matches!(
                e,
                DirectoryUpdate::Captured { request: 2, .. }
            )),
            DirectoryUpdate::Captured { result: Err(_), .. }
        ));
        client
            .send(Command::Options {
                ticket: t2,
                query_generation: 3,
                options: ViewOptions {
                    query: Some("no-match".into()),
                    ..Default::default()
                },
            })
            .unwrap();
        let v = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v) if v.ticket==t2 && v.query_generation==3),
        );
        assert!(matches!(
            v,
            DirectoryUpdate::View(ViewSummary {
                rows: 0,
                total: 0,
                selected: 0,
                ..
            })
        ));
        client
            .send(Command::Options {
                ticket: t2,
                query_generation: 2,
                options: ViewOptions::default(),
            })
            .unwrap();
        client
            .send(Command::Capture {
                ticket: t2,
                revision: 0,
                request: 3,
                one: None,
                reply: reply.clone(),
            })
            .unwrap();
        wait(&rx, |e| {
            matches!(e, DirectoryUpdate::Captured { request: 3, .. })
        });
        client.send(Command::Close(1)).unwrap();
        client.send(Command::Close(2)).unwrap();
        drop(client);
        drop(rx);
        drop(reply);
        for _ in 0..20 {
            if !base.join("cache").exists() {
                break;
            }
            thread::park_timeout(Duration::from_millis(20));
        }
        assert!(!base.join("cache").exists());
        assert_eq!(base.parent(), Some(std::env::temp_dir().as_path()));
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn command_and_close_wake_an_idle_actor() {
        for close in [false,true] {
            let (armed_tx,armed_rx)=mpsc::sync_channel(1);
            let (done_tx,done_rx)=mpsc::sync_channel(1);
            let (tx,rx)=mpsc::sync_channel(1);
            let closed=Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));
            let observed=closed.clone();
            let actor=thread::spawn(move|| {
                armed_tx.send(()).unwrap();
                thread::park_timeout(Duration::from_secs(5));
                let received=if close {observed.lock().unwrap().contains(&7)}else{matches!(rx.try_recv().map(|item:QueueItem|item.command),Ok(Command::Anchor {..}))};
                done_tx.send(received).unwrap();
            });
            let client=Client {received:Default::default(),queued_opens:Default::default(),size_epoch:Default::default(),tx,closed,wake:actor.thread().clone(),foreground:Arc::new(AtomicU64::new(0)),page_priority:crate::page_priority235::Manager::new(),presentations:Default::default(),shutdown:Default::default(),stopped:Default::default()};
            armed_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            client.send(if close {Command::Close(7)}else{Command::Anchor {ticket:Ticket {session:7,lane:Lane::Directory,generation:1},row:None,index:0}}).unwrap();
            assert!(done_rx.recv_timeout(Duration::from_secs(2)).expect("idle actor was not notified"));
            actor.join().unwrap();
        }
    }
    #[test]
    fn command_and_close_channels_have_independent_bounds() {
        let (tx, _rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let client = Client {
            received: Default::default(),
            queued_opens:Default::default(),
            size_epoch:Default::default(),
            foreground:Arc::new(AtomicU64::new(0)),
            presentations:Default::default(),
            page_priority:crate::page_priority235::Manager::new(),
            tx,
            wake: thread::current(),
            closed: Arc::new(std::sync::Mutex::new(std::collections::HashSet::new())),
            shutdown: Default::default(),
            stopped: Default::default(),
        };
        let ticket = Ticket {
            session: 1,
            lane: Lane::Directory,
            generation: 1,
        };
        for _ in 0..RESPONSE_QUEUE {
            client
                .send(Command::Anchor {
                    ticket,
                    row: None,
                    index: 0,
                })
                .unwrap();
        }
        assert!(
            client
                .send(Command::Anchor {
                    ticket,
                    row: None,
                    index: 0
                })
                .is_err()
        );
        for n in 0..DIRECTORY_PANELS {
            client.send(Command::Close(n as u64)).unwrap();
        }
        assert!(client.send(Command::Close(100)).is_err());
    }

    #[test]
    fn cold_directory_publishes_and_revalidates_a_provisional_open() {
        let base=std::env::temp_dir().join(format!("fm-first-batch-service-{}",std::process::id()));
        assert!(!base.exists());
        let root=base.join("root");
        for n in 0..80{fs::create_dir_all(root.join(format!("folder-{n:03}"))).unwrap();}
        let root_file=fm_platform_windows::locate(&root).unwrap();
        let client=Client::start(base.join("cache")).unwrap();
        let (reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
        let ticket=Ticket{session:918271,lane:Lane::Directory,generation:1};
        client.send(Command::Open{ticket,path:root.clone(),expected:Some(root_file.id),cancel:Cancel::default(),reply:reply.clone()}).unwrap();
        let initial=wait(&rx,|event|matches!(event,DirectoryUpdate::View(view)if view.ticket==ticket));
        assert!(matches!(initial,DirectoryUpdate::View(view)
            if view.rows==0&&view.total==0&&view.state==LoadState::Loading),
            "cold roots must publish an identity-bearing Loading View before scanning completes");
        let mut deferred=std::collections::VecDeque::new();
        let provisional=wait_preserving(&rx,&mut deferred,"ProvisionalRows",|event|matches!(event,DirectoryUpdate::ProvisionalRows{ticket:current,..}if *current==ticket));
        assert!(!deferred.iter().any(|event|matches!(event,DirectoryUpdate::View(view)
            if view.ticket==ticket&&view.rows==80&&!matches!(view.state,LoadState::Loading))),
            "the first native batch must arrive before the final Catalog View");
        let (revision,query_generation,row)=match provisional{
            DirectoryUpdate::ProvisionalRows{revision,query_generation,rows,..}=>{
                assert_eq!(rows.len(), crate::date_first_page::ROWS, "the first native update fills the viewport");
                let row=rows.into_iter().find(|row|row.available&&row.entry.is_dir&&!row.entry.is_link).expect("first batch includes an openable native directory");
                assert!(row.id.0<0,"provisional ids must not alias Catalog RowIds");
                (revision,query_generation,row)
            },
            _=>unreachable!(),
        };
        client.send(Command::CaptureOpenDirectory{ticket,revision,query_generation,request:991,row:row.id,expected:row.entry.clone(),reply:reply.clone()}).unwrap();
        let captured=wait_preserving(&rx,&mut deferred,"Captured request 991",|event|matches!(event,DirectoryUpdate::Captured{request:991,..}));
        assert!(matches!(captured,DirectoryUpdate::Captured{result:Ok(files),..}
            if files.len()==1&&files[0].path==row.entry.file.path&&files[0].id==row.entry.file.id));
        let terminal=wait_preserving(&rx,&mut deferred,"terminal Catalog View",|event|matches!(event,DirectoryUpdate::View(view)
            if view.ticket==ticket&&view.rows==80&&!matches!(view.state,LoadState::Loading)));
        assert!(matches!(terminal,DirectoryUpdate::View(view)
            if view.total==80&&matches!(view.state,LoadState::Complete|LoadState::Partial(_))));
        fs::remove_dir_all(&row.entry.file.path).unwrap();
        fs::create_dir(&row.entry.file.path).unwrap();
        client.send(Command::CaptureOpenDirectory{ticket,revision,query_generation,request:992,row:row.id,expected:row.entry.clone(),reply:reply.clone()}).unwrap();
        let stale=wait_preserving(&rx,&mut deferred,"Captured request 992",|event|matches!(event,DirectoryUpdate::Captured{request:992,..}));
        assert!(matches!(stale,DirectoryUpdate::Captured{result:Err(_),..}),"a replaced provisional member must not open");
        client.send(Command::Close(ticket.session)).unwrap();
        let cache=base.join("cache");
        drop(client);drop(reply);drop(rx);
        for _ in 0..100{if !cache.exists(){break;}thread::park_timeout(Duration::from_millis(10));}
        assert!(!cache.exists(),"service cache lease must drain after Close");
        fs::remove_dir_all(base).unwrap();
    }
}

#[cfg(test)]
#[path="disclosure_feedback_tests.rs"]
mod disclosure_feedback_tests;

#[cfg(all(test,windows))] #[path="folder_size_order_actor_tests.rs"] mod folder_size_order_actor_tests;

#[cfg(all(test,windows))]
#[path="resident_capacity_actor_tests.rs"]
mod resident_capacity_actor_tests;

#[cfg(test)]#[path="startup_queue_tests.rs"]mod startup_queue_tests;

#[cfg(all(test,windows))]
#[path="close_order_actor_tests.rs"]
mod close_order_actor_tests;

#[cfg(all(test,windows,feature="experimental-compact-index"))]
#[path="service_retire_tests.rs"]mod retire_tests;

#[cfg(all(test,windows,feature="experimental-compact-test-hooks"))]
#[path="service_scoped_browser_tests.rs"] mod scoped_browser_tests;

#[cfg(all(test,windows,feature="experimental-compact-index"))]
#[path="service_prepared_tests.rs"] mod prepared_tests;

#[cfg(all(test,windows,feature="experimental-compact-index"))]
#[path="service_foreground_prepared_tests.rs"]
mod service_foreground_prepared_tests;

#[cfg(all(test,windows))]
#[path="local_subtree_query_tests.rs"]mod local_subtree_query_tests;
