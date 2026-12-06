//! Bounded lazy supervisor; GPUI only submits to this queue.
use super::*;
use std::{
    collections::HashMap,
    process::{Child, Command as ProcessCommand, Stdio},
    sync::{Mutex, atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering}},
    time::{Duration, Instant},
};
#[derive(Clone)]
pub struct Client {
    tx: mpsc::SyncSender<Local>,
    pid: Arc<AtomicU32>,
    opening: Arc<AtomicBool>,
    next: Arc<AtomicU64>,
    read_scope: crate::read_scope::ReadScope,
    startup: StartupState,
    stop_requested: Arc<AtomicBool>,
    pause_slots: Arc<PauseSlots>,
}
/// Host-local coherent witness, never inferred from PID/opening atomics.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct StartupKey { pub client:u64, pub generation:u64 }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum StartupPhase { Dormant, Opening{started:Instant}, Connected{started:Instant,at:Instant}, Retired }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct StartupWitness { pub key:StartupKey, pub phase:StartupPhase }
type StartupState=Arc<Mutex<StartupWitness>>;
static NEXT_CLIENT:AtomicU64=AtomicU64::new(1);
fn retire_startup(startup:&StartupState) {
    if let Ok(mut state)=startup.lock() { state.phase=StartupPhase::Retired; }
}
fn connect_startup(startup:&StartupState,generation:u64,started:Instant) {
    if let Ok(mut state)=startup.lock() {
        if state.key.generation==generation && matches!(state.phase,StartupPhase::Opening{..}) {
            state.phase=StartupPhase::Connected{started,at:Instant::now()};
        }
    }
}
fn connected_to(startup:&StartupState,key:StartupKey)->bool {
    startup.lock().ok().is_some_and(|state|state.key==key&&matches!(state.phase,StartupPhase::Connected{..}))
}
enum Local {
    #[cfg(test)]
    KillWorkerForTest,
    #[cfg(test)]
    UnconfirmedExitForTest { entered:mpsc::SyncSender<()>, release:mpsc::Receiver<()> },
    #[cfg(test)]
    FailReleaseForTest { armed:mpsc::SyncSender<()> },
    #[cfg(test)]
    HoldSupervisorForTest { entered:mpsc::SyncSender<()>, release:mpsc::Receiver<()> },
    #[cfg(test)]
    ArmPauseAckHoldForTest { entered:mpsc::SyncSender<()>, release:mpsc::Receiver<()> },
    Abort,
    Command(Command),
    Inspect { command:Command, deadline:Instant },
    Reconcile { command:Command, deadline:Instant, owner:StartupKey },
    Pause {
        request: u64,
        paths: Vec<PathBuf>,
        reply: mpsc::SyncSender<Result<(), String>>,
    },
    Release(u64),
    Stop,
}
struct PendingRequest {
    ticket: Ticket,
    reply: mpsc::SyncSender<DirectoryUpdate>,
    memory: bool,
}
struct Route {
    ticket: Ticket,
    cancel: Cancel,
    cancelled: bool,
    reply: mpsc::SyncSender<DirectoryUpdate>,
}
struct Transport {
    child: Child,
    write: mpsc::SyncSender<Request>,
    read: mpsc::Receiver<Result<Response, String>>,
    _lifetime: Lifetime,
    // No PID or commands before the exact Hello, even after a request timeout.
    opening: Option<Instant>,
}
// Keep accepted requests until their unique terminal reaches a live receiver.
// At most four requests are in flight; stalled terminals backpressure the local
// queue at QUEUE+4 rather than allocating an unbounded reply queue.
struct ManagementRequest {
    reply: mpsc::SyncSender<crate::management::Reply>,
    terminal: Option<crate::management::Reply>,
    finished: Option<Instant>,
    deadline: Option<Instant>,
    opening_generation: Option<u64>,
}
type Management = HashMap<u64, ManagementRequest>;
const MANAGEMENT_REPLIES: usize = QUEUE + 4;
pub struct Metrics {
    pub pid: u32,
    pub opening: bool,
}
impl Client {
    /// Kill only this read-only index child. No real file command is replayed.
    pub fn abort_background(&self) -> Result<(), String> {
        retire_startup(&self.startup);
        self.tx.try_send(Local::Abort).map_err(|e| e.to_string())
    }
    pub fn start(cache: PathBuf, worker: PathBuf) -> Result<Self, String> {
        Self::start_with_tag_catalog(cache,worker,None)
    }
    pub fn start_with_tag_catalog(cache:PathBuf,worker:PathBuf,tag_root:Option<PathBuf>)->Result<Self,String> {
        Self::start_with_read_scope(cache,worker,tag_root,crate::read_scope::ReadScope::ordinary())
    }
    /// Standard application startup only. Explicit cache APIs retain exact paths.
    pub fn start_with_fresh_generation(cache:PathBuf,worker:PathBuf,tag_root:Option<PathBuf>,read_scope:crate::read_scope::ReadScope)->Result<Self,String> {
        let guard=crate::fresh_generation::prepare(&cache,&read_scope)?;
        Self::start_guarded(cache,worker,tag_root,read_scope,guard)
    }
    pub fn start_with_read_scope(cache:PathBuf,worker:PathBuf,tag_root:Option<PathBuf>,read_scope:crate::read_scope::ReadScope)->Result<Self,String> {
        Self::start_guarded(cache,worker,tag_root,read_scope,None)
    }
    fn start_guarded(cache:PathBuf,worker:PathBuf,tag_root:Option<PathBuf>,read_scope:crate::read_scope::ReadScope,guard:Option<crate::fresh_generation::Guard>)->Result<Self,String> {
        if !read_scope.volume_allowed() && tag_root.is_some() {return Err("Private broker cannot attach tag catalog".into());}
        let supervisor_scope=read_scope.clone();
        if tag_root.as_ref().is_some_and(|p|!p.is_absolute()){return Err("Tag catalog root must be absolute".into());}
        let (tx, rx) = mpsc::sync_channel(QUEUE);
        let pid = Arc::new(AtomicU32::new(0));
        let child_pid = pid.clone();
        let opening=Arc::new(AtomicBool::new(false));
        let child_opening=opening.clone();
        let client=NEXT_CLIENT.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|v|v.checked_add(1)).map_err(|_|"Index client identity exhausted")?;
        let startup=Arc::new(Mutex::new(StartupWitness{key:StartupKey{client,generation:0},phase:StartupPhase::Dormant}));
        let child_startup=startup.clone();
        let stop_requested=Arc::new(AtomicBool::new(false));
        let child_stop_requested=stop_requested.clone();
        let pause_slots=Arc::new(PauseSlots::default());
        let child_pause_slots=pause_slots.clone();
        std::thread::Builder::new()
            .name("fm-index-supervisor".into())
            .spawn(move || {
                // Keep generation identity and its entire no-follow name chain
                // pinned for the lazy supervisor, including remote pause owners.
                let _generation_guard=guard;
                supervise(cache, worker, tag_root, supervisor_scope, rx, child_pid, child_opening,child_startup,child_stop_requested,child_pause_slots)
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            tx,
            pid,
            opening,
            next: Arc::new(AtomicU64::new(1)),
            read_scope,
            startup,
            stop_requested,
            pause_slots,
        })
    }
    pub fn send(&self, command: Command) -> Result<(), String> {
        let deadline=matches!(&command,Command::Manage{action:crate::management::Action::Inspect,..}).then(||Instant::now()+Duration::from_secs(10));
        self.enqueue(command,deadline)
    }
    /// Caller-owned absolute deadline; never restart the UI budget at Hello.
    pub fn inspect_before(&self,request:u64,reply:mpsc::SyncSender<crate::management::Reply>,deadline:Instant)->Result<(),String> {
        self.enqueue(Command::Manage{request,action:crate::management::Action::Inspect,reply},Some(deadline))
    }
    pub fn startup(&self)->Option<StartupWitness> {self.startup.lock().ok().map(|state|*state)}
    /// Fresh reconciliation cannot launch/rebind if its witnessed child retires.
    pub fn inspect_connected_before(&self,request:u64,reply:mpsc::SyncSender<crate::management::Reply>,deadline:Instant,owner:StartupKey)->Result<(),String> {
        let command=Command::Manage{request,action:crate::management::Action::Inspect,reply};
        let _lease=self.read_scope.command(&command)?;
        if Instant::now()>=deadline {return Err(INSPECT_EXPIRED.into());}
        if !connected_to(&self.startup,owner) {return Err("索引启动代次已改变；未提交自动核对".into());}
        self.tx.try_send(Local::Reconcile{command,deadline,owner}).map_err(|e|e.to_string())
    }
    fn enqueue(&self,command:Command,deadline:Option<Instant>)->Result<(),String> {
        if self.stop_requested.load(Ordering::Acquire){return Err("Index client has been shut down".into());}
        if let Command::Directory(DirectoryCommand::ExpandObserved { reply, .. }) = command {
            // Refuse before queueing/launch; do not fail unrelated live search routes.
            drop(reply);
            return Err("Observed expansion is directory-local and cannot cross index IPC".into());
        }
        let _scope_lease=self.read_scope.command(&command)?;
        if deadline.is_some_and(|end|Instant::now()>=end){return Err(INSPECT_EXPIRED.into());}
        self.tx
            .try_send(match deadline {Some(deadline)=>Local::Inspect{command,deadline},None=>Local::Command(command)})
            .map_err(|e| format!("索引代理队列不可用：{e}"))
    }
    pub fn metrics(&self) -> Metrics {
        let pid=self.pid.load(Ordering::Acquire);
        Metrics {
            pid,
            opening:pid==0&&self.opening.load(Ordering::Acquire),
        }
    }
    pub fn shutdown(&self) {
        // Out-of-band intent cannot be lost when the bounded command queue is full.
        // Do not set this on Clone/Drop: operation PauseLease remains an owner.
        self.stop_requested.store(true,Ordering::Release);
        retire_startup(&self.startup);
        let _ = self.tx.try_send(Local::Stop);
    }
}
// Reuse the existing 16-command budget for all pending/cold/live pause owners.
// The old four-request check only bounded outstanding ACKs, not all leases.
#[derive(Clone,Copy,Debug)]
enum PausePhase { Queued, Cold, Sent{generation:u64,at:Instant}, Held{generation:u64}, Dead }
struct PauseSignal { request:u64, released:AtomicBool }
struct PauseOwner { signal:Arc<PauseSignal>, phase:PausePhase }
#[derive(Default)]
struct PauseSlots { owners:Mutex<Vec<PauseOwner>> }
impl PauseSlots {
    fn reserve(&self,request:u64)->Result<Arc<PauseSignal>,String>{
        let mut owners=self.owners.lock().map_err(|_|"Index pause ownership unavailable")?;
        if owners.len()>=QUEUE{return Err("Index pause ownership budget (16) is full; no file operation was admitted".into());}
        let signal=Arc::new(PauseSignal{request,released:AtomicBool::new(false)});
        owners.push(PauseOwner{signal:signal.clone(),phase:PausePhase::Queued});Ok(signal)
    }
    fn owner(&self,request:u64)->Option<(Arc<PauseSignal>,PausePhase)>{self.owners.lock().unwrap().iter().find(|o|o.signal.request==request).map(|o|(o.signal.clone(),o.phase))}
    fn phase(&self,request:u64,phase:PausePhase){if let Some(o)=self.owners.lock().unwrap().iter_mut().find(|o|o.signal.request==request){o.phase=phase;}}
    fn remove(&self,request:u64){self.owners.lock().unwrap().retain(|o|o.signal.request!=request);}
    fn released(&self)->Vec<(u64,PausePhase)>{self.owners.lock().unwrap().iter().filter(|o|o.signal.released.load(Ordering::Acquire)).map(|o|(o.signal.request,o.phase)).collect()}
    fn retire(&self,generation:u64){for o in self.owners.lock().unwrap().iter_mut(){if matches!(o.phase,PausePhase::Sent{generation:g,..}|PausePhase::Held{generation:g} if g==generation){o.phase=PausePhase::Dead;}}}
}
struct PauseLease {
    // A live operation remains a supervisor owner after the last Client drops.
    _tx:mpsc::SyncSender<Local>,
    signal:Arc<PauseSignal>,
}
impl Drop for PauseLease {
    fn drop(&mut self) { self.signal.released.store(true,Ordering::Release); }
}
impl RemoteReadPause for Client {
    fn pause(&self, paths:&[PathBuf], cancel:&Cancel)->Result<Box<dyn Send>,String>{
        if self.stop_requested.load(Ordering::Acquire){return Err("Index client has been shut down".into());}
        if cancel.is_cancelled(){return Err("Index pause cancelled before enqueue".into());}
        let request=self.next.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|v|v.checked_add(1)).map_err(|_|"Index pause identity exhausted")?;
        let signal=self.pause_slots.reserve(request)?;
        let lease=PauseLease{_tx:self.tx.clone(),signal};
        let(reply,rx)=mpsc::sync_channel(1);
        if self.tx.try_send(Local::Pause{request,paths:paths.to_vec(),reply}).is_err(){
            // A failed enqueue is known not to have reached the supervisor.
            self.pause_slots.remove(request);return Err("Index pause queue unavailable; no file operation was admitted".into());
        }
        let end=Instant::now()+Duration::from_secs(4);
        loop {
            match rx.recv_timeout(Duration::from_millis(10)) {
                Ok(Ok(()))=>{if cancel.is_cancelled(){return Err("Index pause cancelled before delivery".into());}return Ok(Box::new(lease));},
                Ok(Err(e))=>return Err(format!("Index pause was not acknowledged: {e}; no file operation was admitted")),
                Err(mpsc::RecvTimeoutError::Disconnected)=>return Err("Index pause disconnected; no file operation was admitted".into()),
                Err(mpsc::RecvTimeoutError::Timeout)=>{}
            }
            if cancel.is_cancelled()||Instant::now()>=end{return Err("Index pause timed out or was cancelled; no file operation was admitted".into());}
        }
    }
}
use fm_platform_windows::process_lifetime::Lifetime;
fn launch(
    worker: &std::path::Path,
    cache: &std::path::Path,
    generation: u64,
    tag_root:Option<&std::path::Path>,
    read_scope:&crate::read_scope::ReadScope,
    opening:&AtomicBool,
    startup:&StartupState,
) -> Result<Transport, String> {
    let started = Instant::now();
    if let Ok(mut state)=startup.lock() {state.key.generation=generation;state.phase=StartupPhase::Opening{started};}
    let mut command = ProcessCommand::new(worker);
    command.env_remove(crate::tag_projection::ENV);
    if let Some(root)=tag_root {command.env(crate::tag_projection::ENV,root);}
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("索引后台启动失败：{e}"))?;
    opening.store(true,Ordering::Release);
    let lifetime = match Lifetime::bind(&child) {
        Ok(j) => j,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("索引后台生命周期约束失败：{e}"));
        }
    };
    let mut input = child.stdin.take().ok_or("index stdin missing")?;
    let mut output = child.stdout.take().ok_or("index stdout missing")?;
    let (write, rx) = mpsc::sync_channel::<Request>(QUEUE);
    let (event, read) = mpsc::sync_channel(QUEUE);
    std::thread::Builder::new()
        .name("fm-index-pipe-write".into())
        .spawn(move || {
            while let Ok(r) = rx.recv() {
                if write_frame(&mut input, &r).is_err() {
                    break;
                }
                if matches!(r, Request::Shutdown) {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    std::thread::Builder::new()
        .name("fm-index-pipe-read".into())
        .spawn(move || {
            loop {
                match read_frame::<Response>(&mut output) {
                    Ok(Some(r)) => {
                        if event.send(Ok(r)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => {
                        let _ = event.send(Err("index pipe EOF".into()));
                        break;
                    }
                    Err(e) => {
                        let _ = event.send(Err(e));
                        break;
                    }
                }
            }
        })
        .map_err(|e| e.to_string())?;
    write
        .send(Request::Hello {
            major: PROTOCOL_MAJOR,
            minor: PROTOCOL_MINOR,
            schema: crate::INDEX_SCHEMA,
            frame: MAX_FRAME_BYTES,
            generation,
            cache: WirePath(cache.to_path_buf()),
            read_binding: read_scope.binding(),
        })
        .map_err(|e| e.to_string())?;
    let result = match read.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(response)) => accept_hello(response, generation, child.id()).map(|_| {connect_startup(startup,generation,started);true}),
        Ok(Err(e)) => Err(e),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err("索引后台已启动，但数据库就绪/握手前通信断开；本次请求失败".into()),
        // A request timeout is not a negative Store/identity result. Let this
        // one owned migration finish, without replaying its failed request.
        Err(mpsc::RecvTimeoutError::Timeout) => Ok(false),
    };
    let ready = match result {
        Ok(ready) => ready,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
    };
    if ready {opening.store(false,Ordering::Release);}
    Ok(Transport {
        child,
        write,
        read,
        _lifetime: lifetime,
        opening: (!ready).then_some(started),
    })
}
fn put(t: &Transport, r: Request) -> Result<(), String> {
    r.validate()?;
    encode(&r)?;
    t.write
        .try_send(r)
        .map_err(|_| "IPC写入队列已满或断连".into())
}
fn convert(
    c: Command,
    routes: &mut HashMap<u64, Route>,
    requests: &mut HashMap<u64, PendingRequest>,
    management: &mut Management,
) -> Result<Option<Request>, String> {
    let route = |routes: &mut HashMap<u64, Route>,
                 ticket: Ticket,
                 cancel: Cancel,
                 reply: Option<mpsc::SyncSender<DirectoryUpdate>>|
     -> Result<bool, String> {
        if let Some(old) = routes.get_mut(&ticket.session) {
            if ticket.generation < old.ticket.generation {
                // Obsolete routes must not become errors on the live query.
                return Ok(false);
            }
            old.ticket = ticket;
            old.cancel = cancel;
            old.cancelled = false;
            if let Some(reply) = reply {
                old.reply = reply;
            }
            return Ok(true);
        }
        if routes.len() >= DIRECTORY_PANELS {
            return Err("IPC查询会话达到8个上限".into());
        }
        let reply = reply.ok_or("IPC查询会话尚未建立")?;
        routes.insert(
            ticket.session,
            Route {
                ticket,
                cancel,
                cancelled: false,
                reply,
            },
        );
        Ok(true)
    };
    Ok(Some(match c {
        Command::Search {
            ticket,
            path,
            expected,
            scope,
            options,
            query_generation,
            cancel,
            reply,
        } => {
            let cancelled = cancel.is_cancelled();
            if !route(routes, ticket, cancel, Some(reply))? {
                return Ok(None);
            }
            Request::Search {
                ticket,
                path: WirePath(path),
                expected,
                scope,
                options,
                query_generation,
                cancelled,
            }
        }
        Command::Resume { ticket, cancel } | Command::ResumeIfRootMatches { ticket, cancel } => {
            let cancelled = cancel.is_cancelled();
            if !route(routes, ticket, cancel, None)? {
                return Ok(None);
            }
            Request::Resume { ticket, cancelled }
        }
        Command::ReleaseReadPause { .. } => return Err("read pause barrier is worker-local".into()),
        Command::Manage {
            request,
            action,
            reply,
        } => {
            if management.contains_key(&request) {
                return Err("索引管理请求编号重复；未覆盖原请求".into());
            }
            // supervise reserves one receipt slot before consuming a command.
            if management.len() >= MANAGEMENT_REPLIES {
                return Err("索引管理回执积压；未接收新请求".into());
            }
            let full = management.values().filter(|r| r.terminal.is_none()).count() >= 4;
            management.insert(request, ManagementRequest { reply, terminal: None, finished: None, deadline:None, opening_generation:None });
            if full {
                finish_management(management, crate::management::Reply { request,
                    result: Err("索引管理请求超过4个上限".into()) });
                return Ok(None);
            }
            Request::Manage { request, action }
        }
        Command::RegisterMany(paths) => Request::RegisterMany {
            paths: paths.into_iter().map(WirePath).collect(),
        },
        Command::Register(path) => Request::Register {
            path: WirePath(path),
        },
        Command::RootChanges(changes) => Request::RootChanges { changes },
        Command::Relocate { previous, bound } => Request::Relocate { previous, bound },
        Command::Invalidate => Request::Invalidate,
        Command::Changed(paths) => Request::Changed {
            paths: paths.into_iter().map(WirePath).collect(),
        },
        Command::NotificationGap => Request::NotificationGap,
        Command::Directory(c) => match c {
            DirectoryCommand::ExpandObserved { reply, .. } => {
                // Defensive conversion boundary: no SyncSender is a wire request.
                drop(reply);
                return Err("Observed expansion is directory-local and cannot cross index IPC".into());
            }
            DirectoryCommand::FolderSizeOrder {reply,..} => {let _=reply.try_send(Err("Folder-size ordering is directory-local; no IPC request".into()));return Err("Folder-size ordering is directory-local; no IPC request".into());}
DirectoryCommand::FolderSizeValidatePending{reply,..}=>{let _=reply.try_send(Err("Folder-size validation is directory-local".into()));return Err("Folder-size validation is directory-local".into());}
DirectoryCommand::FolderSizeCandidates {reply,..} => {
                let _=reply.try_send(Err("Folder-size discovery is directory-local; no IPC request".into()));
                return Err("Folder-size discovery is directory-local; no IPC request".into());
            }
            DirectoryCommand::Compare { .. } => return Err("Folder comparison requires an ordinary directory".into()),
            DirectoryCommand::AlphabetJump { reply, .. } => {
                let message="Alphabet jump is directory-local and cannot cross index IPC";
                let _=reply.try_send(Err(message.into()));return Err(message.into());
            }
            DirectoryCommand::Diagnostics { .. } => return Err("目录读取详情仅适用于目录视图".into()),
            DirectoryCommand::Open { .. } => {
                return Err("索引IPC不接受目录Open，请使用Search".into());
            }
            DirectoryCommand::Rebind {
                ticket,
                previous,
                bound,
                cancel,
            } => {
                let cancelled = cancel.is_cancelled();
                if !route(routes, ticket, cancel, None)? {
                    return Ok(None);
                }
                Request::Rebind {
                    ticket,
                    previous,
                    bound,
                    cancelled,
                }
            }
            DirectoryCommand::Refresh { ticket, cancel } => {
                let cancelled = cancel.is_cancelled();
                if !route(routes, ticket, cancel, None)? {
                    return Ok(None);
                }
                Request::Refresh { ticket, cancelled }
            }
            DirectoryCommand::Options {
                ticket,
                query_generation,
                options,
            } => Request::Options {
                ticket,
                query_generation,
                options,
            },
            DirectoryCommand::Expand {
                ticket,
                row,
                how,
                cancel: _,
            } => Request::Expand { ticket, row, how },
            DirectoryCommand::Page {
                ticket,
                revision,
                start,
            } => Request::Page {
                ticket,
                revision,
                start,
            },
            DirectoryCommand::Anchor { ticket, row, index } => {
                Request::Anchor { ticket, row, index }
            }
            DirectoryCommand::Select {
                ticket,
                revision,
                selection,
                primary,
            } => Request::Select {
                ticket,
                revision,
                selection,
                primary,
            },
            DirectoryCommand::Details {
                ticket,
                preview,
                row,
            } => Request::Details {
                ticket,
                preview,
                row,
            },
            DirectoryCommand::CaptureMemory {
                ticket,
                revision,
                request,
                fractional_ratio,
                reply,
            } => {
                if requests.len() >= 32 {
                    return Err("IPC捕获请求已达32个上限".into());
                }
                requests.insert(
                    request,
                    PendingRequest {
                        ticket,
                        reply,
                        memory: true,
                    },
                );
                Request::CaptureMemory {
                    ticket,
                    revision,
                    request,
                    fractional_ratio,
                }
            }
            DirectoryCommand::Capture {
                ticket,
                revision,
                request,
                one,
                reply,
            } => {
                if requests.len() >= 32 {
                    return Err("IPC捕获请求已达32个上限".into());
                }
                requests.insert(
                    request,
                    PendingRequest {
                        ticket,
                        reply,
                        memory: false,
                    },
                );
                Request::Capture {
                    ticket,
                    revision,
                    request,
                    one,
                }
            }
            DirectoryCommand::FileOperationChanged { .. } => return Err("File operation receipts belong to the local directory actor".into()),
            DirectoryCommand::RestoreSelectionMemory { .. } => return Err("Navigation selection belongs to a live directory, not search IPC".into()),
            DirectoryCommand::SelectVisibleRow { .. } | DirectoryCommand::FocusFile { .. } =>
                return Err("Bound selection intent belongs to a directory panel".into()),
            DirectoryCommand::ToggleVisibleRow { .. } => return Err("Bound checkbox intent belongs to a directory panel".into()),
            DirectoryCommand::CaptureOpenDirectory { .. } => return Err("Bound folder navigation belongs to a live directory panel, not a search IPC session".into()),
            DirectoryCommand::CaptureSelection {
                ticket, revision, expected_selection_revision, request, one, reply,
            } => {
                if requests.len() >= 32 { return Err("IPC capture request limit reached".into()); }
                requests.insert(request, PendingRequest { ticket, reply, memory: false });
                Request::CaptureSelection { ticket, revision, expected_selection_revision, request, one }
            }
            DirectoryCommand::RestoreMemory {
                ticket,
                request,
                memory,
            } => Request::RestoreMemory {
                ticket,
                request,
                memory,
            },
            DirectoryCommand::Close(session) => {
                routes.remove(&session);
                requests.retain(|_, p| p.ticket.session != session);
                Request::Close { session }
            }
        },
    }))
}

fn deliver(
    reply: &mpsc::SyncSender<DirectoryUpdate>,
    event: DirectoryUpdate,
    pending: &mut std::collections::VecDeque<(mpsc::SyncSender<DirectoryUpdate>, DirectoryUpdate)>,
) -> Result<(), String> {
    match reply.try_send(event) {
        Ok(()) | Err(mpsc::TrySendError::Disconnected(_)) => Ok(()),
        Err(mpsc::TrySendError::Full(e)) => {
            // At most 64 MiB including worst-case frames. No unbounded producer.
            if pending.len() >= 64 {
                return Err("UI回复积压超过64；后台终止，查询需重新打开".into());
            }
            pending.push_back((reply.clone(), e));
            Ok(())
        }
    }
}
fn fail_all(
    message: &str,
    routes: &HashMap<u64, Route>,
    requests: &mut HashMap<u64, PendingRequest>,
    pending: &mut std::collections::VecDeque<(mpsc::SyncSender<DirectoryUpdate>, DirectoryUpdate)>,
) {
    for r in routes.values() {
        let _ = deliver(
            &r.reply,
            DirectoryUpdate::Error {
                ticket: r.ticket,
                message: message.into(),
            },
            pending,
        );
    }
    for (request, p) in requests.drain() {
        let _ = deliver(&p.reply, capture_failure(&p, request, message), pending);
    }
}
fn capture_failure(p: &PendingRequest, request: u64, message: &str) -> DirectoryUpdate {
    if p.memory {
        DirectoryUpdate::MemoryCaptured {
            ticket: p.ticket,
            revision: 0,
            request,
            result: Err(message.into()),
        }
    } else {
        DirectoryUpdate::Captured {
            ticket: p.ticket,
            request,
            result: Err(message.into()),
        }
    }
}
fn supervise(cache: PathBuf, worker: PathBuf, tag_root:Option<PathBuf>, read_scope:crate::read_scope::ReadScope, rx: mpsc::Receiver<Local>, pid: Arc<AtomicU32>, opening:Arc<AtomicBool>,startup:StartupState,stop_requested:Arc<AtomicBool>,pause_slots:Arc<PauseSlots>) {
    let mut transport: Option<Transport> = None;
    let mut generation = 0;
    // Evidence about child termination is distinct from explicit shutdown intent.
    // Once unknown, remain fail-closed even after transport has been taken.
    let mut exit_uncertain = false;
    let mut routes = HashMap::<u64, Route>::new();
    let mut requests = HashMap::<u64, PendingRequest>::new();
    let mut management = Management::new();
    let mut cold_pauses = std::collections::HashSet::new();
    let mut pauses = HashMap::<u64, mpsc::SyncSender<Result<(), String>>>::new();
    let mut preload = Vec::<PathBuf>::new();
    let mut pending = std::collections::VecDeque::new();
    let mut idle = Instant::now();
    #[cfg(test)] let mut unconfirmed_wait=false;
    #[cfg(test)] let mut fail_release=false;
    #[cfg(test)] let mut pause_ack_hold:Option<(mpsc::SyncSender<()>,mpsc::Receiver<()>)>=None;
    loop {
        if stop_requested.load(Ordering::Acquire) {
            stop(&mut transport,&pid,&opening,&startup,&pause_slots,&stop_requested,generation,&mut exit_uncertain);
            fail_management(&mut management,"Index client has been shut down");
            // Dropping the receiver also disconnects queued commands' reply senders.
            break;
        }
        expire_inspects(&mut management,Instant::now());
        let mut broken = None;
        #[cfg(test)] if unconfirmed_wait {broken=Some("TEST boundary: unconfirmed wait classification".into());}
        if let Some(t) = &mut transport {
            // Reuse the existing 30s idle bound, measured from launch so user
            // retries cannot keep an unready child alive indefinitely.
            if t.opening.is_some_and(|at| at.elapsed() >= Duration::from_secs(30)) {
                broken = Some("索引数据库仍未就绪；后台已停止，请读取状态重试".into());
            }
            for _ in 0..QUEUE {
                if broken.is_some() { break; }
                let response = t.read.try_recv();
                if t.opening.is_some() {
                    match response {
                        Ok(Ok(response)) => match accept_hello(response, generation, t.child.id()) {
                            Ok(()) => {
                                connect_startup(&startup,generation,t.opening.unwrap());
                                t.opening = None;
                                pid.store(t.child.id(), Ordering::Release);
                                opening.store(false,Ordering::Release);
                                if !preload.is_empty() {
                                    let paths=preload.drain(..).map(WirePath).collect();
                                    if let Err(e)=put(t,Request::RegisterMany{paths}) {broken=Some(e);break;}
                                }
                                for request in take_ready_inspects(&mut management,generation,Instant::now()) {
                                    if let Err(e)=put(t,Request::Manage{request,action:crate::management::Action::Inspect}) {broken=Some(e);break;}
                                }
                            }
                            Err(e) => { broken = Some(e); break; }
                        },
                        Ok(Err(e)) => { broken = Some(e); break; }
                        Err(mpsc::TryRecvError::Disconnected) => { broken = Some("worker IPC disconnected before Hello".into()); break; }
                        Err(mpsc::TryRecvError::Empty) => break,
                    }
                    continue;
                }
                match response {
                    Ok(Ok(Response::Event(e))) => {
                        let ticket = event_ticket(&e);
                        let reply = if let Some(id) = event_request(&e) {
                            requests
                                .remove(&id)
                                .filter(|p| p.ticket == ticket)
                                .map(|p| p.reply)
                        } else {
                            routes
                                .get(&ticket.session)
                                .filter(|r| ticket.lane == Lane::Preview || r.ticket == ticket)
                                .map(|r| r.reply.clone())
                        };
                        if let Some(reply) = reply {
                            if let Err(e) = deliver(&reply, e, &mut pending) {
                                broken = Some(e);
                                break;
                            }
                        }
                    }
                    Ok(Ok(Response::Pause { request, result })) => {
                        #[cfg(test)] eprintln!("MONITOR pause_ack request={request} ok={} owner={:?}",result.is_ok(),pause_slots.owner(request).map(|(s,p)|(p,s.released.load(Ordering::Acquire))));
                        let owner=pause_slots.owner(request);
                        let owned=owner.as_ref().is_some_and(|(_,phase)|matches!(phase,PausePhase::Sent{generation:g,..} if *g==generation));
                        // A duplicate/non-Sent response must not release a live owner.
                        if owner.is_some()&&!owned {continue;}
                        if result.is_ok()&&owned {
                            pause_slots.phase(request,PausePhase::Held{generation});
                            let released=owner.as_ref().unwrap().0.released.load(Ordering::Acquire);
                            if !released {cold_pauses.insert(request);}
                            if let Some(reply)=pauses.remove(&request) {
                                let receipt=if released{Err("Index pause cancelled before ACK delivery".into())}else{Ok(())};
                                if reply.send(receipt).is_err(){owner.unwrap().0.released.store(true,Ordering::Release);}
                            } else {owner.unwrap().0.released.store(true,Ordering::Release);}
                        } else {
                            if result.is_ok() {
                                // An old token cannot match any newer request. A late ACK
                                // still requires Release because Acquire uses another thread.
                                if let Err(e)=put(t,Request::Release{request}){broken=Some(e);break;}
                            }
                            cold_pauses.remove(&request);pause_slots.remove(request);
                            if let Some(reply)=pauses.remove(&request){let _=reply.send(result.and_then(|_|Err("Index pause ownership retired".into())));}
                        }
                    }
                    Ok(Ok(Response::Management(reply))) => {
                        finish_management(&mut management, reply);
                    }
                    Ok(Ok(Response::Failure {
                        ticket,
                        request,
                        message,
                    })) => {
                        if let Some(id) = request {
                            if let Some(p) = requests.remove(&id) {
                                let _ = deliver(
                                    &p.reply,
                                    capture_failure(&p, id, &message),
                                    &mut pending,
                                );
                                continue;
                            }
                            if management.contains_key(&id) {
                                finish_management(&mut management, crate::management::Reply {
                                    request: id,
                                    result: Err(message),
                                });
                                continue;
                            }
                        }
                        if let Some(ticket) = ticket {
                            if let Some(r) = routes.get(&ticket.session) {
                                let _ = deliver(
                                    &r.reply,
                                    DirectoryUpdate::Error { ticket, message },
                                    &mut pending,
                                );
                            }
                        } else {
                            broken = Some(message);
                            break;
                        }
                    }
                    Ok(Ok(Response::Hello { .. } | Response::Bye)) => {
                        broken = Some("unexpected worker handshake/exit".into());
                        break;
                    }
                    Ok(Err(e)) => {
                        broken = Some(e);
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        broken = Some("worker IPC disconnected".into());
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            for r in routes.values_mut() {
                if r.cancel.is_cancelled() && !r.cancelled {
                    match put(t, Request::Cancel { ticket: r.ticket }) {
                        Ok(()) => r.cancelled = true,
                        Err(e) => {
                            broken = Some(e);
                            break;
                        }
                    }
                }
            }
            match t.child.try_wait() {
                Ok(Some(code)) => broken = Some(format!("索引后台已退出：{code}")),
                Err(e) => broken = Some(e.to_string()),
                _ => {}
            }
        }
        if broken.is_none() {
            for (request,phase) in pause_slots.released() {
                match phase {
                    PausePhase::Queued|PausePhase::Cold|PausePhase::Dead=>{
                        cold_pauses.remove(&request);pause_slots.remove(request);
                    }
                    PausePhase::Sent{generation:g,at}=>{
                        // Do not discard this tombstone or send an early Release:
                        // the worker's asynchronous Acquire may not own its guard yet.
                        if g!=generation||at.elapsed()>=Duration::from_secs(4){
                            broken=Some("Cancelled index pause did not acknowledge within its existing 4s budget".into());break;
                        }
                    }
                    PausePhase::Held{generation:g}=>{
                        if g!=generation||transport.as_ref().is_none_or(|t|t.opening.is_some()){
                            exit_uncertain=true;
                            stop_requested.store(true,Ordering::Release);
                            broken=Some("Index pause owner generation unavailable; service stopped fail-closed".into());break;
                        }
                        #[cfg(test)] if fail_release {fail_release=false;broken=Some("TEST boundary: Release enqueue failed".into());break;}
                        if let Err(e)=put(transport.as_ref().unwrap(),Request::Release{request}){broken=Some(e);break;}
                        // ACK preceded this Release. It is now reliably in this
                        // generation's ordered pipe; request identities never reuse.
                        cold_pauses.remove(&request);pause_slots.remove(request);
                    }
                }
            }
        }
        if let Some(e) = broken {
            retire_startup(&startup);
            if let Some(mut t) = transport.take() {
                let _ = t.child.kill();
                let ended=t.child.wait();
                #[cfg(test)] eprintln!("MONITOR owned_kill_wait pid={} result={:?}",t.child.id(),ended);
                let confirmed=ended.is_ok();
                #[cfg(test)] let confirmed=if unconfirmed_wait {unconfirmed_wait=false; eprintln!("MONITOR injected_unknown_wait actual_wait_ok={confirmed}"); false}else{confirmed};
                if confirmed{pause_slots.retire(generation);}else{exit_uncertain=true;stop_requested.store(true,Ordering::Release);eprintln!("Index worker exit unconfirmed; client stopped fail-closed, no restart");}
            }
            pid.store(0, Ordering::Release);
            opening.store(false,Ordering::Release);
            let message = format!("索引后台异常：{e}；本次查询失败，重新查询将建立新后台代次");
            fail_all(&message, &routes, &mut requests, &mut pending);
            routes.clear();
            fail_management(&mut management, &message);
            for (_, reply) in pauses.drain() {
                let _ = reply.send(Err(message.clone()));
            }
        }
        // A terminal failure discovered above cannot consume a prequeued start
        // in this same iteration. Re-enter the top-level stop before dispatch.
        if stop_requested.load(Ordering::Acquire) { continue; }
        for _ in 0..64 {
            let Some((reply, event)) = pending.pop_front() else {
                break;
            };
            match reply.try_send(event) {
                Ok(()) | Err(mpsc::TrySendError::Disconnected(_)) => {}
                Err(mpsc::TrySendError::Full(e)) => {
                    pending.push_back((reply, e));
                }
            }
        }
        flush_management(&mut management);
        let item = if management.len() >= MANAGEMENT_REPLIES {
            // No command is consumed without space for its own refusal receipt.
            std::thread::park_timeout(Duration::from_millis(10));
            None
        } else { match rx.recv_timeout(Duration::from_millis(10)) {
            Ok(v) => Some(v),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => Some(Local::Stop),
        }};
        if let Some(item) = item {
            // Also observe an explicit shutdown arriving while recv_timeout waited.
            if stop_requested.load(Ordering::Acquire) { continue; }
            let (item,inspect_deadline,reconcile_owner)=match item {
                Local::Inspect{command,deadline}=>(Local::Command(command),Some(deadline),None),
                Local::Reconcile{command,deadline,owner}=>(Local::Command(command),Some(deadline),Some(owner)),
                other=>(other,None,None),
            };
            let _scope_lease=if let Local::Command(command)=&item {
                match read_scope.command(command) {
                    Ok(lease)=>Some(lease),
                    Err(message)=>{
                        match command {
                            Command::Search{ticket,reply,..}=>{let _=reply.try_send(DirectoryUpdate::Error{ticket:*ticket,message});},
                            Command::Manage{request,reply,..}=>{let _=reply.try_send(crate::management::Reply{request:*request,result:Err(message)});},
                            _=>fail_all(&message,&routes,&mut requests,&mut pending),
                        }
                        continue;
                    }
                }
            } else {None};
            idle = Instant::now();
            match item {
                #[cfg(test)]
                Local::UnconfirmedExitForTest{entered,release}=>{unconfirmed_wait=true;entered.send(()).unwrap();release.recv_timeout(Duration::from_secs(5)).expect("prequeued start control released");}
                #[cfg(test)]
                Local::FailReleaseForTest{armed}=>{fail_release=true;armed.send(()).unwrap();}
                #[cfg(test)]
                Local::ArmPauseAckHoldForTest{entered,release}=>{pause_ack_hold=Some((entered,release));}
                #[cfg(test)]
                Local::HoldSupervisorForTest{entered,release} => {
                    entered.send(()).unwrap();release.recv_timeout(Duration::from_secs(5)).expect("test barrier released");
                }
                #[cfg(test)]
                Local::KillWorkerForTest => {
                    // Test-only fault uses the exact Child handle, never a PID lookup.
                    // Leave Transport in place so the real broken-pipe path retires it.
                    if let Some(t)=&mut transport {t.child.kill().expect("owned worker fault injection");}
                }
                Local::Stop => {
                    stop(&mut transport, &pid, &opening,&startup,&pause_slots,&stop_requested,generation,&mut exit_uncertain);
                    fail_management(&mut management,"索引后台已关闭；本次读取未完成");
                    break;
                }
                Local::Inspect{..}|Local::Reconcile{..}=>unreachable!("Inspect normalized before command admission"),
                Local::Abort => {
                    retire_startup(&startup);
                    if let Some(mut t) = transport.take() {
                        let _ = t.child.kill();
                        let ended=t.child.wait();
                #[cfg(test)] eprintln!("MONITOR owned_kill_wait pid={} result={:?}",t.child.id(),ended);
                if ended.is_ok(){pause_slots.retire(generation);}else{exit_uncertain=true;stop_requested.store(true,Ordering::Release);eprintln!("Index worker exit unconfirmed; client stopped fail-closed, no restart");}
                    }
                    pid.store(0, Ordering::Release);
                    opening.store(false,Ordering::Release);
                    let message = "只读索引后台已重置；新查询将建立新后台代次";
                    fail_all(message, &routes, &mut requests, &mut pending);
                    routes.clear();
                    fail_management(&mut management, message);
                    for (_, tx) in pauses.drain() {
                        let _ = tx.send(Err(message.into()));
                    }
                }
                Local::Pause {
                    request,
                    paths,
                    reply,
                } => {
                    let valid=pause_slots.owner(request).is_some_and(|(signal,phase)|matches!(phase,PausePhase::Queued)&&!signal.released.load(Ordering::Acquire));
                    if !valid {let _=reply.send(Err("Index pause cancelled before admission".into()));continue;}
                    if read_scope.inspect_only() {
                        let _ = reply.send(Err("Inspect Store cannot confirm a directory read pause".into()));
                    } else if let Some(t) = &transport {
                        if t.opening.is_some() {
                            let _ = reply.send(Err("索引数据库尚未就绪，无法确认句柄释放；未执行文件操作".into()));
                        } else if pauses.len() >= 4 {
                            let _ = reply.send(Err("暂停请求达到4个预算".into()));
                        } else {
                            match put(
                                t,
                                Request::Pause {
                                    request,
                                    paths: paths.into_iter().map(WirePath).collect(),
                                },
                            ) {
                                Ok(()) => {
                                    pause_slots.phase(request,PausePhase::Sent{generation,at:Instant::now()});
                                    pauses.insert(request, reply);
                                    #[cfg(test)] if let Some((entered,release))=pause_ack_hold.take(){entered.send(()).unwrap();release.recv_timeout(Duration::from_secs(6)).expect("late ACK test hold released");}
                                }
                                Err(e) => {
                                    let _ = reply.send(Err(e));
                                }
                            }
                        }
                    } else {
                        pause_slots.phase(request,PausePhase::Cold);
                        cold_pauses.insert(request);
                        let _ = reply.send(Ok(()));
                    }
                }
                Local::Release(request) => {
                    cold_pauses.remove(&request);
                    if let Some(t) = &transport {
                        if put(t, Request::Release { request }).is_err() {
                            stop(&mut transport, &pid, &opening,&startup,&pause_slots,&stop_requested,generation,&mut exit_uncertain);
                        }
                    }
                }
                Local::Command(Command::Relocate { previous, bound }) if transport.is_none() => {
                    relocate_preload(&mut preload, &previous, Some(&bound));
                }
                Local::Command(Command::RootChanges(changes)) if transport.is_none() => {
                    for (previous, bound) in changes {
                        relocate_preload(&mut preload, &previous, bound.as_ref());
                    }
                }
                Local::Command(Command::Register(path)) if transport.is_none() => {
                    if preload.len() < crate::INDEX_ROOT_LIMIT && !preload.contains(&path) {
                        preload.push(path);
                    }
                }
                Local::Command(c) => {
                    let start = matches!(&c, Command::Search { .. } | Command::Manage { .. });
                    if transport.is_none() && (!start || !cold_pauses.is_empty()) {
                        match c {
                            Command::Manage { request, reply, .. } => {
                                let _ = reply.try_send(crate::management::Reply {
                                    request,
                                    result: Err("索引后台正在为文件操作暂停".into()),
                                });
                            }
                            Command::Search { ticket, reply, .. } => {
                                let _=deliver(&reply,DirectoryUpdate::Error{ticket,message:"文件操作暂停期间，索引后台尚未启动，请在操作结束后重新查询".into()},&mut pending);
                            }
                            Command::Directory(DirectoryCommand::CaptureMemory {
                                ticket,
                                revision,
                                request,
                                reply,
                                ..
                            }) => {
                                let _ = deliver(
                                    &reply,
                                    DirectoryUpdate::MemoryCaptured {
                                        ticket,
                                        revision: revision.unwrap_or(0),
                                        request,
                                        result: Err("索引后台会话不可用".into()),
                                    },
                                    &mut pending,
                                );
                            }
                            Command::Directory(DirectoryCommand::Capture {
                                ticket,
                                request,
                                reply,
                                ..
                            }) => {
                                let _ = deliver(
                                    &reply,
                                    DirectoryUpdate::Captured {
                                        ticket,
                                        request,
                                        result: Err("索引后台会话不可用".into()),
                                    },
                                    &mut pending,
                                );
                            }
                            _ => {}
                        }
                        continue;
                    }
                    let r = match convert(c, &mut routes, &mut requests, &mut management) {
                        Ok(Some(r)) => r,
                        Ok(None) => continue,
                        Err(e) => {
                            fail_all(&e, &routes, &mut requests, &mut pending);
                            fail_management(&mut management, &e);
                            continue;
                        }
                    };
                    if let (Some(deadline),Request::Manage{request,action:crate::management::Action::Inspect})=(inspect_deadline,&r) {
                        if let Some(pending)=management.get_mut(request) {pending.deadline=Some(deadline);}
                        if Instant::now()>=deadline {
                            finish_management(&mut management,crate::management::Reply{request:*request,result:Err(INSPECT_EXPIRED.into())});
                            continue;
                        }
                    }
                    if let Some(owner)=reconcile_owner {
                        if !connected_to(&startup,owner)||owner.generation!=generation||!transport.as_ref().is_some_and(|t|t.opening.is_none()) {
                            if let Request::Manage{request,..}=&r {finish_management(&mut management,crate::management::Reply{request:*request,result:Err("索引启动代次已退休；未重放自动核对".into())});}
                            continue;
                        }
                    }
                    if transport.is_none() {
                        generation += 1;
                        match launch(&worker, &cache, generation,tag_root.as_deref(),&read_scope,&opening,&startup) {
                            Ok(t) => {
                                if t.opening.is_none() { pid.store(t.child.id(), Ordering::Release); }
                                transport = Some(t);
                            }
                            Err(e) => {
                                retire_startup(&startup);
                                opening.store(false,Ordering::Release);
                                fail_all(&e, &routes, &mut requests, &mut pending);
                                routes.clear();
                                fail_management(&mut management, &e);
                                continue;
                            }
                        }
                    }
                    let t = transport.as_ref().unwrap();
                    if inspect_deadline.is_some_and(|end|Instant::now()>=end) {
                        if let Request::Manage{request,..}=&r {finish_management(&mut management,crate::management::Reply{request:*request,result:Err(INSPECT_EXPIRED.into())});}
                        continue;
                    }
                    if t.opening.is_some() {
                        // Only a still-unfailed read may await this exact Hello.
                        // No arbitrary action or failed request is retained for replay.
                        if let (Some(deadline),Request::Manage{request,action:crate::management::Action::Inspect})=(inspect_deadline,&r) {
                            if let Err(message)=defer_inspect(&mut management,*request,generation,deadline,Instant::now()) {
                                finish_management(&mut management,crate::management::Reply{request:*request,result:Err(message)});
                            }
                            continue;
                        }
                        let message = "索引后台已启动，但等待索引数据库就绪/握手超时（5 秒）；本次请求失败，请读取状态重试";
                        if let Request::Manage{request,..}=&r {
                            finish_management(&mut management,crate::management::Reply{request:*request,result:Err(message.into())});
                        } else {
                            fail_all(message, &routes, &mut requests, &mut pending);
                            routes.clear();
                        }
                        continue;
                    }
                    if !preload.is_empty() {
                        let paths = preload.drain(..).map(WirePath).collect();
                        if let Err(e) = put(t, Request::RegisterMany { paths }) {
                            fail_all(&e, &routes, &mut requests, &mut pending);
                        }
                    }
                    if let Err(e) = put(t, r) {
                        fail_all(&e, &routes, &mut requests, &mut pending);
                        fail_management(&mut management, &e);
                        stop(&mut transport, &pid, &opening,&startup,&pause_slots,&stop_requested,generation,&mut exit_uncertain);
                        routes.clear();
                    }
                }
            }
        }
        // A connected ordinary Store owns native watchers even without search or
        // management requests. Keep that service with the Client, including an
        // empty Store; guessing root ownership from stale status is unsafe.
        // Opening, private and inspect-only children retain their bounded idle
        // policy. Stop, Abort, disconnect and failed Hello still retire normally.
        if transport.is_some()
            && !transport.as_ref().is_some_and(|t| t.opening.is_none() && read_scope.volume_allowed())
            && routes.is_empty()
            && pauses.is_empty()
            && management.is_empty()
            && idle.elapsed() > Duration::from_secs(30)
        {
            stop(&mut transport, &pid, &opening,&startup,&pause_slots,&stop_requested,generation,&mut exit_uncertain);
        }
    }
}
fn stop(transport: &mut Option<Transport>, pid: &AtomicU32, opening:&AtomicBool,startup:&StartupState,pause_slots:&PauseSlots,stop_requested:&AtomicBool,generation:u64,exit_uncertain:&mut bool) {
    retire_startup(startup);
    // Explicit shutdown of a lazy/confirmed-ended client is not a failed wait.
    // Empty transport alone must never erase an earlier unknown termination.
    let mut confirmed=transport.is_none()&&!*exit_uncertain;
    if let Some(mut t) = transport.take() {
        let _ = put(&t, Request::Shutdown);
        let end = Instant::now() + Duration::from_secs(1);
        loop {
            if let Some(status) = t.child.try_wait().ok().flatten() {
                confirmed=!*exit_uncertain;
                #[cfg(test)] eprintln!("MONITOR stop pid={} natural_exit={:?} forced=false",t.child.id(),status.code());
                let _ = status;
                break;
            }
            if Instant::now() >= end {
                let _ = t.child.kill();
                let status = t.child.wait();confirmed=status.is_ok()&&!*exit_uncertain;
                #[cfg(test)] eprintln!("MONITOR stop pid={} natural_exit=false forced=true result={:?}",t.child.id(),status);
                let _ = status;
                break;
            }
            std::thread::park_timeout(Duration::from_millis(10));
        }
    }
    if confirmed {pause_slots.retire(generation);}else{*exit_uncertain=true;stop_requested.store(true,Ordering::Release);eprintln!("Index worker exit unconfirmed; owner generation retained, no restart");}
    pid.store(0, Ordering::Release);
    opening.store(false,Ordering::Release);
}

fn relocate_preload(paths: &mut Vec<PathBuf>, previous: &LocatedFile, bound: Option<&LocatedFile>) {
    let old = path_key(&previous.path);
    paths.retain_mut(|path| {
        let same = path_key(path) == old;
        let suffix = path
            .strip_prefix(&previous.path)
            .ok()
            .map(|p| p.to_path_buf());
        if same || suffix.is_some() {
            if let Some(bound) = bound {
                *path = if same {
                    bound.path.clone()
                } else {
                    bound.path.join(suffix.unwrap())
                };
                true
            } else {
                false
            }
        } else {
            true
        }
    });
}

fn accept_hello(response:Response,generation:u64,pid:u32)->Result<(),String> {
    match response {
        Response::Hello{major,minor,schema,frame,generation:g,pid:got}
            if major==PROTOCOL_MAJOR&&minor==PROTOCOL_MINOR&&schema==crate::INDEX_SCHEMA&&frame==MAX_FRAME_BYTES&&g==generation&&got==pid=>Ok(()),
        Response::Failure{ticket:None,request:None,message}=>Err(format!("索引后台无法启动：{}",message.chars().take(512).collect::<String>())),
        _=>Err("索引后台版本/身份握手不匹配".into()),
    }
}

const INSPECT_EXPIRED:&str="索引状态读取超时，操作结果尚未确认；请读取状态核对";
fn defer_inspect(requests:&mut Management,request:u64,generation:u64,deadline:Instant,now:Instant)->Result<(),String> {
    if now>=deadline{return Err(INSPECT_EXPIRED.into());}
    if requests.iter().any(|(&id,p)|id!=request&&p.terminal.is_none()&&p.opening_generation.is_some()) {
        return Err("正在等待首个索引状态读取；本次未重复提交".into());
    }
    let pending=requests.get_mut(&request).ok_or("索引状态请求已退休")?;
    if pending.terminal.is_some(){return Err("索引状态请求已有终态；未重放".into());}
    pending.deadline=Some(deadline);
    pending.opening_generation=Some(generation);
    Ok(())
}
fn expire_inspects(requests:&mut Management,now:Instant) {
    let expired=requests.iter().filter(|(_,p)|p.terminal.is_none()&&p.deadline.is_some_and(|end|now>=end)).map(|(&id,_)|id).collect::<Vec<_>>();
    for request in expired {finish_management(requests,crate::management::Reply{request,result:Err(INSPECT_EXPIRED.into())});}
}
fn take_ready_inspects(requests:&mut Management,generation:u64,now:Instant)->Vec<u64> {
    let mut ready=Vec::new();let mut refused=Vec::new();
    for (&id,pending) in requests.iter_mut() {
        let Some(owner)=pending.opening_generation else {continue;};
        if pending.terminal.is_some(){continue;}
        if owner!=generation||pending.deadline.is_none_or(|end|now>=end) {refused.push(id);continue;}
        pending.opening_generation=None;
        ready.push(id);
    }
    for request in refused {finish_management(requests,crate::management::Reply{request,result:Err(INSPECT_EXPIRED.into())});}
    ready
}

fn fail_management(
    requests: &mut Management,
    message: &str,
) {
    for (&request, pending) in requests.iter_mut() {
        if pending.terminal.is_none() {
            pending.terminal = Some(crate::management::Reply { request, result: Err(message.into()) });
            pending.finished = Some(Instant::now());
        }
    }
    flush_management(requests);
}
fn finish_management(requests: &mut Management, mut terminal: crate::management::Reply) {
    if let Some(pending) = requests.get_mut(&terminal.request) {
        // A late/duplicate result cannot overwrite the first terminal.
        if pending.terminal.is_none() {
            if terminal.result.is_ok()&&pending.deadline.is_some_and(|end|Instant::now()>=end) {terminal.result=Err(INSPECT_EXPIRED.into());}
            pending.terminal = Some(terminal);
            pending.finished = Some(Instant::now());
        }
    }
    flush_management(requests);
}
fn flush_management(requests: &mut Management) {
    requests.retain(|request, pending| {
        let Some(terminal) = pending.terminal.take() else { return true; };
        match pending.reply.try_send(terminal) {
            Ok(()) | Err(mpsc::TrySendError::Disconnected(_)) => false,
            Err(mpsc::TrySendError::Full(terminal)) => {
                if pending.finished.is_some_and(|at| at.elapsed() >= Duration::from_secs(10)) {
                    eprintln!("Index management receipt {request} remained full for 10s; delivery unconfirmed; explicit Inspect required");
                    false
                } else { pending.terminal = Some(terminal); true }
            }
        }
    });
}

#[cfg(test)]
#[path="broker_capture_selection_tests.rs"]
mod r30_capture_selection_tests;

#[cfg(test)]
mod private_read_binding_tests {
    use super::*;
    #[test]
    fn fifth_manage_refusal_replies_to_rejected_request_only() {
        let mut routes = HashMap::new();
        let mut requests = HashMap::new();
        let mut management = HashMap::new();
        let mut receivers = Vec::new();
        for request in 1..=4 {
            let (reply, rx) = mpsc::sync_channel(1);
            let wire = convert(Command::Manage { request, action: crate::management::Action::Inspect, reply },
                &mut routes, &mut requests, &mut management).unwrap();
            assert!(matches!(wire, Some(Request::Manage { request: got, .. }) if got == request));
            receivers.push(rx);
        }
        let (reply, rx) = mpsc::sync_channel(1);
        let result = convert(Command::Manage { request: 5, action: crate::management::Action::Inspect, reply },
            &mut routes, &mut requests, &mut management);
        let terminal = rx.try_recv().expect("rejected request must receive its own terminal reply");
        assert_eq!(terminal.request, 5);
        assert!(terminal.result.is_err());
        assert!(matches!(result, Ok(None)), "a local capacity refusal must not fail unrelated live requests");
        assert_eq!(management.len(), 4);
        for rx in &receivers { assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty))); }
        fail_management(&mut management, "control terminal");
        for (index, rx) in receivers.iter().enumerate() {
            let terminal = rx.try_recv().unwrap();
            assert_eq!(terminal.request, index as u64 + 1);
            assert_eq!(terminal.result.unwrap_err(), "control terminal");
            assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty | mpsc::TryRecvError::Disconnected)));
        }
    }
    #[test]
    fn full_live_manage_failure_is_retained_until_capacity_returns() {
        let mut routes = HashMap::new(); let mut requests = HashMap::new(); let mut management = HashMap::new();
        let (reply, rx) = mpsc::sync_channel(1);
        reply.send(crate::management::Reply { request: 90, result: Err("older reply".into()) }).unwrap();
        convert(Command::Manage { request: 91, action: crate::management::Action::Inspect, reply },
            &mut routes, &mut requests, &mut management).unwrap();
        fail_management(&mut management, "original failure");
        assert_eq!(management.len(), 1, "a live full receiver must retain its terminal, not lose it");
        assert_eq!(rx.try_recv().unwrap().request, 90);
        fail_management(&mut management, "later failure must not replace original");
        let terminal = rx.try_recv().unwrap();
        assert_eq!(terminal.request, 91);
        assert_eq!(terminal.result.unwrap_err(), "original failure");
        assert!(management.is_empty());
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
    }
    #[test]
    fn full_success_keeps_first_terminal_and_rejects_late_duplicate() {
        let mut routes=HashMap::new(); let mut requests=HashMap::new(); let mut management=HashMap::new();
        let (reply,rx)=mpsc::sync_channel(1);
        reply.send(crate::management::Reply { request: 1, result: Err("older".into()) }).unwrap();
        convert(Command::Manage { request: 2, action: crate::management::Action::Inspect, reply }, &mut routes,&mut requests,&mut management).unwrap();
        let status=crate::management::Status { schema:crate::INDEX_SCHEMA,database_bytes:4096,budget_bytes:8192,automatic_capacity:false,configured_budget_bytes:None,startup_recovery:None,storage:None,roots:vec![],exclusions:Default::default() };
        finish_management(&mut management, crate::management::Reply { request:2,result:Ok(status.clone()) });
        fail_management(&mut management,"late error");
        assert_eq!(management.len(),1);
        assert_eq!(rx.try_recv().unwrap().request,1);
        flush_management(&mut management);
        let result=rx.try_recv().unwrap(); assert_eq!(result.request,2); assert_eq!(result.result.unwrap(),status);
        finish_management(&mut management, crate::management::Reply { request:2,result:Err("duplicate".into()) });
        assert!(management.is_empty()); assert!(matches!(rx.try_recv(),Err(mpsc::TryRecvError::Disconnected)));
    }
    #[test]
    fn full_fifth_refusal_has_bounded_storage_and_preserves_the_first_four() {
        let mut routes=HashMap::new();let mut requests=HashMap::new();let mut management=HashMap::new();let mut accepted=Vec::new();
        for request in 1..=4 {let(reply,rx)=mpsc::sync_channel(1);convert(Command::Manage {request,action:crate::management::Action::Inspect,reply},&mut routes,&mut requests,&mut management).unwrap();accepted.push(rx);}
        let mut refused=Vec::new();
        for request in 5..=MANAGEMENT_REPLIES as u64 {
            let(reply,rx)=mpsc::sync_channel(1);reply.send(crate::management::Reply{request:0,result:Err("older".into())}).unwrap();
            assert!(matches!(convert(Command::Manage{request,action:crate::management::Action::Inspect,reply},&mut routes,&mut requests,&mut management),Ok(None)));
            refused.push((request,rx));
        }
        assert_eq!(management.len(),MANAGEMENT_REPLIES);
        assert_eq!(management.values().filter(|p|p.terminal.is_none()).count(),4);
        for (_,rx) in &refused {assert_eq!(rx.try_recv().unwrap().request,0);}
        flush_management(&mut management);assert_eq!(management.len(),4);
        for (id,rx) in refused {let result=rx.try_recv().unwrap();assert_eq!(result.request,id);assert!(result.result.is_err());}
        for rx in accepted {assert!(matches!(rx.try_recv(),Err(mpsc::TryRecvError::Empty)));}
    }
    #[test]
    fn disconnected_or_expired_receivers_retire_without_retry_spin() {
        let mut routes=HashMap::new();let mut requests=HashMap::new();let mut management=HashMap::new();
        let(reply,rx)=mpsc::sync_channel(1);drop(rx);
        convert(Command::Manage{request:1,action:crate::management::Action::Inspect,reply},&mut routes,&mut requests,&mut management).unwrap();
        fail_management(&mut management,"disconnected");assert!(management.is_empty());
        let(reply,rx)=mpsc::sync_channel(1);reply.send(crate::management::Reply{request:0,result:Err("older".into())}).unwrap();
        convert(Command::Manage{request:2,action:crate::management::Action::Inspect,reply},&mut routes,&mut requests,&mut management).unwrap();
        fail_management(&mut management,"bounded failure");assert_eq!(management.len(),1);
        management.get_mut(&2).unwrap().finished=Some(Instant::now()-Duration::from_secs(11));
        flush_management(&mut management);assert!(management.is_empty());assert_eq!(rx.try_recv().unwrap().request,0);
        assert!(matches!(rx.try_recv(),Err(mpsc::TryRecvError::Disconnected)));
    }
    #[test]
    fn startup_hello_requires_identity_schema_frame_and_generation() {
        for (major, minor, schema, frame, generation, child, accepted) in [
            (PROTOCOL_MAJOR, PROTOCOL_MINOR, crate::INDEX_SCHEMA, MAX_FRAME_BYTES, 71, 333, true),
            (PROTOCOL_MAJOR+1, PROTOCOL_MINOR, crate::INDEX_SCHEMA, MAX_FRAME_BYTES, 71, 333, false),
            (PROTOCOL_MAJOR, PROTOCOL_MINOR, crate::INDEX_SCHEMA+1, MAX_FRAME_BYTES, 71, 333, false),
            (PROTOCOL_MAJOR, PROTOCOL_MINOR, crate::INDEX_SCHEMA, MAX_FRAME_BYTES-1, 71, 333, false),
            (PROTOCOL_MAJOR, PROTOCOL_MINOR, crate::INDEX_SCHEMA, MAX_FRAME_BYTES, 70, 333, false),
            (PROTOCOL_MAJOR, PROTOCOL_MINOR, crate::INDEX_SCHEMA, MAX_FRAME_BYTES, 71, 334, false),
        ] {
            let response=Response::Hello { major, minor, schema, frame, generation, pid:child };
            let mut bytes=Vec::new();write_frame(&mut bytes,&response).unwrap();
            let decoded=read_frame::<Response>(&mut bytes.as_slice()).unwrap().unwrap();
            assert_eq!(accept_hello(decoded,71,333).is_ok(),accepted);
        }
        let error=accept_hello(Response::Failure {ticket:None,request:None,message:"original Store failure".into()},71,333).unwrap_err();
        assert!(error.contains("original Store failure"));
        assert!(accept_hello(Response::Bye,71,333).is_err());
    }
    #[test]
    fn broker_requires_exact_minor_after_actual_frame_decode() {
        for minor in [6,PROTOCOL_MINOR,PROTOCOL_MINOR+1] {
            let response=Response::Hello{major:PROTOCOL_MAJOR,minor,schema:crate::INDEX_SCHEMA,
                frame:MAX_FRAME_BYTES,generation:71,pid:333};
            let mut bytes=Vec::new();write_frame(&mut bytes,&response).unwrap();
            let response:Response=read_frame(&mut bytes.as_slice()).unwrap().unwrap();
            assert_eq!(accept_hello(response,71,333).is_ok(),minor==PROTOCOL_MINOR);
        }
    }
}


#[cfg(test)]
mod disclosure_route_r2_tests {
    use super::*;
    fn ticket()->Ticket{Ticket{session:28121,lane:Lane::Directory,generation:1}}
    #[test]
    fn broker_send_rejects_observed_before_queue_or_worker_and_disconnects_own_reply() {
        let(tx,queued)=mpsc::sync_channel(1);
        let identity=NEXT_CLIENT.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|v|v.checked_add(1)).unwrap();
        let witness=StartupWitness{key:StartupKey{client:identity,generation:0},phase:StartupPhase::Dormant};
        let client=Client{tx,pid:Arc::new(AtomicU32::new(0)),opening:Arc::new(AtomicBool::new(false)),next:Arc::new(AtomicU64::new(1)),read_scope:crate::read_scope::ReadScope::ordinary(),startup:Arc::new(Mutex::new(witness)),stop_requested:Arc::new(AtomicBool::new(false)),pause_slots:Arc::new(PauseSlots::default())};
        let(reply,done)=mpsc::sync_channel(0);let cancel=Cancel::default();
        let result=client.send(Command::Directory(DirectoryCommand::ExpandObserved{ticket:ticket(),row:RowId(9),how:Expansion::One,cancel:cancel.clone(),reply}));
        assert_eq!(result,Err("Observed expansion is directory-local and cannot cross index IPC".into()));
        assert_eq!(done.try_recv(),Err(mpsc::TryRecvError::Disconnected));
        assert!(matches!(queued.try_recv(),Err(mpsc::TryRecvError::Empty)));
        assert_eq!(client.metrics().pid,0);assert!(!cancel.is_cancelled());
        assert_eq!(client.startup(),Some(witness));
    }
    #[test]
    fn real_converter_keeps_expand_wire_control_and_refuses_observed_without_route_mutation() {
        let t=ticket();let mut routes=HashMap::new();let mut requests=HashMap::new();let mut management=HashMap::new();
        let(reply,unrelated)=mpsc::sync_channel(1);let cancel=Cancel::default();
        routes.insert(t.session,Route{ticket:t,cancel:cancel.clone(),cancelled:false,reply});
        let normal=convert(Command::Directory(DirectoryCommand::Expand{ticket:t,row:RowId(9),how:Expansion::One,cancel:Cancel::default()}),&mut routes,&mut requests,&mut management).unwrap();
        assert!(matches!(normal,Some(Request::Expand{ticket,row:RowId(9),how:Expansion::One}) if ticket==t));
        for ticket in [t,Ticket{session:t.session+1,..t}] {
            let(reply,done)=mpsc::sync_channel(0);
            let result=convert(Command::Directory(DirectoryCommand::ExpandObserved{ticket,row:RowId(9),how:Expansion::One,cancel:Cancel::default(),reply}),&mut routes,&mut requests,&mut management);
            assert!(matches!(result,Err(message) if message=="Observed expansion is directory-local and cannot cross index IPC"));
            assert_eq!(done.try_recv(),Err(mpsc::TryRecvError::Disconnected));
            assert_eq!(routes.len(),1);assert_eq!(routes[&t.session].ticket,t);
            assert!(!routes[&t.session].cancelled);assert!(!cancel.is_cancelled());
            assert!(requests.is_empty()&&management.is_empty());
            assert!(matches!(unrelated.try_recv(),Err(mpsc::TryRecvError::Empty)));
        }
    }
}

#[cfg(test)]#[path="startup_error_tests.rs"]mod startup_error_tests;
#[cfg(test)]#[path="first_status_startup_tests.rs"]mod first_status_startup_tests;

#[cfg(test)]
#[path="broker_monitor_lifetime_tests.rs"]
mod broker_monitor_lifetime_tests;

#[cfg(test)]
mod shutdown_evidence_tests {
    use super::*;
    // These execute the real empty-transport stop branch, not a separate model.
    fn empty_stop(generation:u64, uncertain:bool, shutdown:bool)->(bool,bool) {
        let mut transport=None;
        let pid=AtomicU32::new(0);let opening=AtomicBool::new(false);
        let startup=Arc::new(Mutex::new(StartupWitness{
            key:StartupKey{client:1,generation},phase:StartupPhase::Dormant}));
        let slots=PauseSlots::default();let stop_requested=AtomicBool::new(shutdown);
        let mut unknown=uncertain;
        stop(&mut transport,&pid,&opening,&startup,&slots,&stop_requested,generation,&mut unknown);
        // A repeated stop is not fresh proof of termination.
        stop(&mut transport,&pid,&opening,&startup,&slots,&stop_requested,generation,&mut unknown);
        assert!(transport.is_none());assert_eq!(pid.load(Ordering::Acquire),0);
        (unknown,stop_requested.load(Ordering::Acquire))
    }
    #[test]
    fn lazy_explicit_shutdown_is_not_an_unknown_exit() {
        assert_eq!(empty_stop(0,false,true),(false,true));
    }
    #[test]
    fn confirmed_ended_generation_shutdown_is_not_an_unknown_exit() {
        assert_eq!(empty_stop(8,false,true),(false,true));
    }
    #[test]
    fn unknown_exit_stays_terminal_on_empty_transport_and_repeat_stop() {
        assert_eq!(empty_stop(8,true,false),(true,true));
        assert_eq!(empty_stop(8,true,true),(true,true));
    }
}
