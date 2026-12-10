//! Explicit, cancellable folder measurement. Directory enumeration never starts this service.
use fm_contracts::{Cancel, LocatedFile, Ticket};
#[path = "folder_size_failure.rs"]
mod failure;
pub use failure::{Failure, FailureKind, Stage};
#[path = "folder_size_cache.rs"]
mod cache;
pub use cache::{CacheProof, CacheProofs, invalidation_revision};
use std::{
    fs::{File, ReadDir},
    path::PathBuf,
    sync::mpsc::{self, Receiver, SyncSender, TrySendError},
    sync::{Arc,Mutex},
    thread,
    time::{Duration, Instant},
};

pub const BATCH_LIMIT: usize = 64;
const QUEUE_LIMIT: usize = 16;
const ISSUE_LIMIT: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub ticket: Ticket,
    pub revision: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Single,
    Batch,
}
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub entries: u64,
    pub depth: u16,
    pub duration: Duration,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            entries: 1_000_000,
            depth: 256,
            duration: Duration::from_secs(30),
        }
    }
}
impl Limits {
    fn valid(self) -> bool {
        self.entries > 0
            && self.entries <= 10_000_000
            && self.depth > 0
            && self.depth <= 512
            && !self.duration.is_zero()
            && self.duration <= Duration::from_secs(300)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Complete,
    Partial,
    Cancelled,
    Failed(Failure),
}
#[derive(Clone, Debug)]
pub struct Measurement {
    pub directory: LocatedFile,
    /// Sum of regular-file logical lengths, once per directory entry (not allocated disk space).
    pub bytes: u64,
    pub files: u64,
    /// Includes the measured root; reparse directories are excluded.
    pub directories: u64,
    pub skipped_links: u64,
    pub issues: u64,
    pub problems: Vec<Failure>,
    pub status: Status,
}
impl Measurement {
    fn new(directory: LocatedFile) -> Self {
        Self {
            directory,
            bytes: 0,
            files: 0,
            directories: 0,
            skipped_links: 0,
            issues: 0,
            problems: Vec::new(),
            status: Status::Complete,
        }
    }
    /// A zero total is authoritative only after the traversal completes.
    pub fn known_bytes(&self) -> Option<u64> {
        match self.status {
            Status::Complete => Some(self.bytes),
            Status::Partial if self.bytes > 0 => Some(self.bytes),
            _ => None,
        }
    }
    fn issue(&mut self, problem: Failure) {
        self.issues += 1;
        self.status = Status::Partial;
        if self.problems.len() < ISSUE_LIMIT {
            self.problems.push(problem);
        }
    }
}
struct Frame {
    // Parents remain leased while descendants are enumerated. No reparse point is followed.
    _lease: File,
    entries: ReadDir,
    depth: u16,
    path: PathBuf,
}
fn open_frame(directory: &LocatedFile, depth: u16) -> Result<Frame, Failure> {
    let path = Some(directory.path.as_path());
    let lease = fm_platform_windows::directory_lease(&directory.path)
        .map_err(|e| Failure::native(Stage::DirectoryLease, path, e))?;
    if fm_platform_windows::identity(&lease).map_err(|e| Failure::native(Stage::Identity, path, e))? != directory.id {
        return Err(Failure::product(Stage::Identity, path, "目录身份已变化，请刷新后重新统计"));
    }
    let meta = lease
        .metadata()
        .map_err(|e| Failure::native(Stage::Inspect, path, e))?;
    if !meta.is_dir() || is_reparse_point(&meta) {
        return Err(Failure::product(Stage::Identity, path, "目标不是原目录，或属于不跟随的重解析点"));
    }
    let entries = std::fs::read_dir(&directory.path)
        .map_err(|e| Failure::native(Stage::Enumerate, path, e))?;
    Ok(Frame {
        _lease: lease,
        entries,
        depth,
        path: directory.path.clone(),
    })
}
fn open_child_frame(path: &std::path::Path, depth: u16) -> Result<Option<Frame>, Failure> {
    let lease = fm_platform_windows::directory_lease(path)
        .map_err(|e| Failure::native(Stage::DirectoryLease, Some(path), e))?;
    let meta = lease
        .metadata()
        .map_err(|e| Failure::native(Stage::Inspect, Some(path), e))?;
    if is_reparse_point(&meta) {
        return Ok(None);
    }
    if !meta.is_dir() {
        return Err(Failure::product(Stage::Identity, Some(path), "目录身份已变化，请刷新后重新统计"));
    }
    let entries = std::fs::read_dir(path)
        .map_err(|e| Failure::native(Stage::Enumerate, Some(path), e))?;
    Ok(Some(Frame {
        _lease: lease,
        entries,
        depth,
        path: path.to_path_buf(),
    }))
}
pub fn measure(directory: &LocatedFile, cancel: &Cancel, limits: Limits) -> Measurement {
    measure_observed(directory,cancel,limits,&[],&mut |_|{})
}
fn excluded(path:&std::path::Path,keys:&[String])->bool {
    if keys.is_empty(){return false;}let key=fm_contracts::path_key(path);
    keys.iter().any(|p|key==*p||key.strip_prefix(p).is_some_and(|rest|rest.starts_with("005c")))
}
fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}
pub fn measure_observed(directory:&LocatedFile,cancel:&Cancel,limits:Limits,exclude:&[PathBuf],observe:&mut impl FnMut(&Measurement))->Measurement {
    measure_observed_inner(directory,cancel,limits,exclude,observe,#[cfg(windows)] None)
}
fn measure_observed_inner(directory:&LocatedFile,cancel:&Cancel,limits:Limits,exclude:&[PathBuf],observe:&mut impl FnMut(&Measurement),#[cfg(windows)] control:Option<&size_cancel::Scope<'_>>)->Measurement {
    let mut result = Measurement::new(directory.clone());
    if !limits.valid() {
        result.status = Status::Failed(Failure::product(Stage::Request,
            Some(&directory.path), "统计预算无效"));
        return result;
    }
    if cancel.is_cancelled() {
        result.status = Status::Cancelled;
        return result;
    }
    let keys=exclude.iter().map(|p|fm_contracts::path_key(p)).collect::<Vec<_>>();
    if excluded(&directory.path,&keys){result.issue(Failure::product(Stage::Request,Some(&directory.path),"按统计策略跳过此路径；未读取其内容"));observe(&result);return result;}
    // Mutation cancellation must reach this recursive reader before it releases all leases.
    let registration=match fm_contracts::file_reads().enter(&directory.path,true,cancel){Ok(r)=>r,Err(e)=>{result.status=Status::Failed(Failure::product(Stage::Worker,Some(&directory.path),e));observe(&result);return result;}};
    let cancel=&registration.cancel;
    #[cfg(windows)] if let Some(scope)=control {let signal=registration.cancel.clone();if let Err(e)=scope.replace_cancel(Arc::new(move||signal.is_cancelled())){result.status=Status::Failed(Failure::product(Stage::Worker,Some(&directory.path),e));return result;}}
    let started = Instant::now();
    // Reject existing ancestor reparse paths as well as descendants; never follow a loop.
    let mut ancestor_leases=Vec::new();
    for path in directory.path.ancestors().skip(1){
        let checked=(||->Result<File,Failure>{let lease=fm_platform_windows::directory_lease(path).map_err(|e|Failure::native(Stage::DirectoryLease,Some(path),e))?;
            let metadata=lease.metadata().map_err(|e|Failure::native(Stage::Inspect,Some(path),e))?;
            #[cfg(windows)] {use std::os::windows::fs::MetadataExt;if metadata.file_attributes()&0x400!=0{return Err(Failure::product(Stage::Inspect,Some(path),"统计路径祖先是重解析点；未跟随"));}}
            #[cfg(not(windows))] if metadata.file_type().is_symlink(){return Err(Failure::product(Stage::Inspect,Some(path),"统计路径祖先是链接；未跟随"));}
            Ok(lease)})();
        match checked{Ok(lease)=>ancestor_leases.push(lease),Err(e)=>{result.status=Status::Failed(e);observe(&result);return result;}}
        if ancestor_leases.len()>64{result.status=Status::Failed(Failure::product(Stage::DepthBudget,Some(path),"统计路径祖先层级超出预算"));observe(&result);return result;}
    }
    let mut stack = match open_frame(directory, 0) {
        Ok(frame) => vec![frame],
        Err(error) => {
            result.status = Status::Failed(error);
            return result;
        }
    };
    result.directories = 1;
    let mut visited = 0;let mut reported=Instant::now();observe(&result);
    while !stack.is_empty() {
        if visited & 127 == 0 {
            let now = Instant::now();
            if visited > 0 && now.duration_since(reported) >= Duration::from_millis(100) {
                observe(&result);
                reported = now;
            }
            if cancel.is_cancelled() {
                result.status = Status::Cancelled;
                break;
            }
            if now.duration_since(started) >= limits.duration {
                result.issue(Failure::product(Stage::TimeBudget, Some(&directory.path), "已达到统计时间限制，结果尚不完整"));
                break;
            }
        }
        if visited >= limits.entries {
            result.issue(Failure::product(Stage::EntryBudget, Some(&directory.path), "已达到条目数量限制，结果尚不完整"));
            break;
        }
        let frame = stack.last_mut().unwrap();
        let depth = frame.depth;
        let child = match frame.entries.next() {
            None => {
                stack.pop();
                continue;
            }
            Some(Err(error)) => {
                visited += 1;
                result.issue(Failure::native(Stage::Enumerate, Some(&frame.path), error));
                continue;
            }
            Some(Ok(child)) => child,
        };
        visited += 1;
        let path = (!keys.is_empty()).then(|| child.path());
        if let Some(path) = path.as_deref().filter(|path| excluded(path, &keys)) {
            result.issue(Failure::product(Stage::Inspect, Some(path), "按统计策略跳过此路径；未读取其内容"));
            continue;
        }
        // Windows supplies the attributes and length with the directory entry.
        // Traversing a directory still requires a separate identity check and lease.
        let metadata = match child.metadata() {
            Ok(metadata) => metadata,
            Err(error) => {
                let path = path.unwrap_or_else(|| child.path());
                result.issue(Failure::native(Stage::Inspect, Some(&path), error));
                continue;
            }
        };
        if is_reparse_point(&metadata) {
            result.skipped_links += 1;
            result.status = Status::Partial;
            continue;
        }
        if metadata.is_dir() {
            let path = path.unwrap_or_else(|| child.path());
            if depth >= limits.depth {
                result.issue(Failure::product(Stage::DepthBudget, Some(&path), "已达到目录深度限制，结果尚不完整"));
                continue;
            }
            match open_child_frame(&path, depth + 1) {
                Ok(Some(frame)) => {
                    result.directories += 1;
                    stack.push(frame);
                }
                Ok(None) => {
                    result.skipped_links += 1;
                    result.status = Status::Partial;
                }
                Err(error) => result.issue(error),
            }
        } else if let Some(bytes) = result.bytes.checked_add(metadata.len()) {
            result.bytes = bytes;
            result.files += 1;
        } else {
            let path = path.unwrap_or_else(|| child.path());
            result.issue(Failure::product(Stage::ByteOverflow, Some(&path), "已超过可累计的字节范围，结果尚不完整"));
            break;
        }
    }
    observe(&result);
    result
}
/// One latest progress value, never an unbounded event queue.
#[derive(Clone,Default)]
pub struct Observation(Arc<Mutex<Option<Measurement>>>);
impl Observation{pub fn latest(&self)->Option<Measurement>{self.0.lock().unwrap_or_else(|e|e.into_inner()).clone()}fn publish(&self,m:&Measurement){*self.0.lock().unwrap_or_else(|e|e.into_inner())=Some(m.clone());}}
pub struct Request {
    pub id: u64,
    pub binding: Binding,
    pub mode: Mode,
    pub directories: Vec<LocatedFile>,
    pub limits: Limits,
    pub cancel: Cancel,
}
impl Request {
    fn validate(&self) -> Result<(), Failure> {
        if self.id == 0
            || self.binding.ticket.session == 0
            || !self.limits.valid()
            || self.directories.is_empty()
            || self.directories.len() > BATCH_LIMIT
            || (self.mode == Mode::Single && self.directories.len() != 1)
        {
            return Err(Failure::product(Stage::Request, None, "统计请求或数量无效"));
        }
        for (i, file) in self.directories.iter().enumerate() {
            fm_contracts::valid_saved_location(file)
                .map_err(|e| Failure::product(Stage::Request, Some(&file.path), e))?;
            if self.directories[..i].iter().any(|old| old.id == file.id) {
                return Err(Failure::product(Stage::Request, Some(&file.path), "同一批次包含重复目录身份"));
            }
        }
        Ok(())
    }
}
#[derive(Clone, Debug)]
pub struct Response {
    pub id: u64,
    pub binding: Binding,
    pub measurements: Vec<Measurement>,
}
pub type TerminalObserver = Arc<dyn Fn(&Response) + Send + Sync>;
struct Job {
    proofs:Option<CacheProofs>,
    terminal:Option<TerminalObserver>,
    excluded:Vec<PathBuf>,
    progress:Option<Observation>,
    request: Request,
    reply: SyncSender<Response>,
}
#[derive(Clone)]
pub struct Client {
    tx: SyncSender<Job>,
    #[cfg(windows)] control:size_cancel::Observer,
}
impl Client {
    /// One process-wide bounded worker. Hung filesystem calls retain this worker's slot.
    pub fn shared() -> Result<Self, Failure> {
        static SHARED: std::sync::OnceLock<Result<Client, Failure>> = std::sync::OnceLock::new();
        SHARED.get_or_init(Self::start).clone()
    }
    fn start() -> Result<Self, Failure> {
        let (tx, rx) = mpsc::sync_channel::<Job>(QUEUE_LIMIT);
        #[cfg(windows)] let (started,ready)=mpsc::sync_channel(1);
        thread::Builder::new()
            .name("fm-folder-size".into())
            .spawn(move || {
                #[cfg(windows)] let controller=match size_cancel::Controller::for_current_dedicated_worker(){Ok(c)=>{if started.send(Ok(c.observer())).is_err(){return;}c},Err(e)=>{let _=started.send(Err(Failure::native(Stage::Worker,None,e)));return;}};
                while let Ok(Job { request, reply, excluded, progress, terminal, proofs }) = rx.recv() {
                    let measurements = request
                        .directories
                        .iter()
                        .map(|directory| {
                            #[cfg(all(test,windows))]
                            queue_tests::before_directory(request.id,&directory.path);
                            // Superseded queued jobs must not spend native-watch
                            // admission time before acknowledging cancellation.
                            if request.cancel.is_cancelled() {
                                let mut value=Measurement::new(directory.clone());
                                value.status=Status::Cancelled;return value;
                            }
                            if let Some(proofs)=&proofs {proofs.observe(directory);}
                            if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("folder_size_walk",&directory.path,serde_json::json!({"request":request.id,"session":request.binding.ticket.session,"generation":request.binding.ticket.generation,"content_epoch":request.binding.revision}));}
                            #[cfg(windows)] {measure_controlled(&controller,request.id,request.binding,directory,&request.cancel,request.limits,&excluded,&mut|m|{if let Some(p)=&progress{p.publish(m);}})}
                            #[cfg(not(windows))] {measure_observed(directory,&request.cancel,request.limits,&excluded,&mut|m|{if let Some(p)=&progress{p.publish(m);}})}
                        })
                        .collect();
                    // One terminal result per request; a closed owner must never block the worker.
                    let response=Response {id:request.id,binding:request.binding,measurements};
                    // measure_observed returned: its read registrations and directory leases ended.
                    // A retired view may drop its receiver; a bounded observer still gets the real terminal.
                    if let Some(observer)=terminal{let _=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||observer(&response)));}
                    let _=reply.try_send(response);
                }
            })
            .map_err(|e| Failure::native(Stage::Worker, None, e))?;
        #[cfg(windows)] let control=ready.recv_timeout(Duration::from_secs(2)).map_err(|_|Failure::product(Stage::Worker,None,"统计取消监控未能启动"))??;
        Ok(Self { tx,#[cfg(windows)] control })
    }
    
    #[cfg(windows)] pub fn cancellation_pending(&self,binding:Binding,request:u64)->Option<size_cancel::Pending>{self.control.pending_bound([binding.ticket.session,binding.ticket.generation,binding.revision],request)}
    // Process-wide owner shutdown only, never a tab-local cancel.
    #[cfg(windows)] pub fn request_worker_shutdown(&self){self.control.request_shutdown();}
    pub fn submit(&self, request: Request) -> Result<Receiver<Response>, Failure> {
        self.enqueue(request,Vec::new(),None,None,None)
    }
    /// Install recursive continuity before traversing, off the UI thread.
    pub fn submit_cached(&self,request:Request,excluded:Vec<PathBuf>)->Result<(Receiver<Response>,CacheProofs),Failure>{
        self.submit_cached_with_coverage(request,excluded,None)
    }
    /// Only direct children of an explicitly captured root may share recursive coverage.
    pub fn submit_cached_with_coverage(&self,request:Request,excluded:Vec<PathBuf>,coverage:Option<LocatedFile>)->Result<(Receiver<Response>,CacheProofs),Failure>{
        if excluded.len()>128||excluded.iter().any(|p|!p.is_absolute()){return Err(Failure::product(Stage::Request,None,"Invalid cache exclusions"));}
        if coverage.as_ref().is_some_and(|root|!root.path.is_absolute() || request.directories.iter().any(|file|file.path.parent()!=Some(root.path.as_path()))) {
            return Err(Failure::product(Stage::Request,None,"Shared size coverage must be the captured direct parent"));
        }
        let proofs=CacheProofs::with_coverage(coverage);let rx=self.enqueue(request,excluded,None,None,Some(proofs.clone()))?;Ok((rx,proofs))
    }
    pub fn submit_observed(&self,request:Request,excluded:Vec<PathBuf>)->Result<(Receiver<Response>,Observation),Failure>{
        if excluded.len()>128||excluded.iter().any(|p|!p.is_absolute()){return Err(Failure::product(Stage::Request,None,"统计排除路径无效或超出预算"));}
        let progress=Observation::default();let rx=self.enqueue(request,excluded,Some(progress.clone()),None,None)?;Ok((rx,progress))
    }
    pub fn submit_observed_terminal(&self,request:Request,excluded:Vec<PathBuf>,terminal:TerminalObserver)->Result<(Receiver<Response>,Observation),Failure>{
        if excluded.len()>128||excluded.iter().any(|p|!p.is_absolute()){return Err(Failure::product(Stage::Request,None,"Invalid or over-budget excluded paths"));}
        let progress=Observation::default();let rx=self.enqueue(request,excluded,Some(progress.clone()),Some(terminal),None)?;Ok((rx,progress))
    }
    fn enqueue(&self,request:Request,excluded:Vec<PathBuf>,progress:Option<Observation>,terminal:Option<TerminalObserver>,proofs:Option<CacheProofs>)->Result<Receiver<Response>,Failure>{
        request.validate()?;
        let (reply, rx) = mpsc::sync_channel(1);
        self.tx
            .try_send(Job { request, reply, excluded, progress, terminal, proofs })
            .map_err(|error| match error {
                TrySendError::Full(_) => Failure::product(Stage::Queue, None, "统计队列已满，请稍后重试"),
                TrySendError::Disconnected(_) => Failure::product(Stage::Worker, None, "统计工作线程已停止"),
            })?;
        Ok(rx)
    }
}
#[cfg(test)]
#[path = "folder_size_tests.rs"]
mod tests;

#[cfg(all(test,windows))]
#[path="folder_size_queue_tests.rs"]
mod queue_tests;

#[cfg(windows)] #[path="folder_size_cancel.rs"] pub mod size_cancel;
#[cfg(windows)]
fn measure_controlled(controller:&size_cancel::Controller,id:u64,binding:Binding,directory:&LocatedFile,cancel:&Cancel,limits:Limits,exclude:&[PathBuf],observe:&mut impl FnMut(&Measurement))->Measurement {
    // Preserve original request validation before registering a cancellation scope.
    if !limits.valid() { return measure_observed(directory,cancel,limits,exclude,observe); }
    let signal=cancel.clone();
    let scope=match controller.begin_bound([binding.ticket.session,binding.ticket.generation,binding.revision],id,limits.duration,Arc::new(move||signal.is_cancelled())){Ok(s)=>s,Err(e)=>{let mut m=Measurement::new(directory.clone());m.status=Status::Failed(Failure::product(Stage::Worker,Some(&directory.path),e));return m;}};
    let mut m=measure_observed_inner(directory,cancel,limits,exclude,observe,Some(&scope));
    // Inner's native handles and ReadInterlock registration have returned/dropped.
    if let Some(pending)=scope.finish(){
        if let Status::Failed(error)=&m.status {if m.problems.len()<ISSUE_LIMIT{m.problems.push(error.clone());m.issues+=1;}}
        match pending.reason {size_cancel::Reason::User|size_cancel::Reason::Shutdown=>m.status=Status::Cancelled,size_cancel::Reason::TimeBudget=>m.issue(Failure::product(Stage::TimeBudget,Some(&directory.path),"已达到统计时间限制，结果不完整")),}
    }m
}

#[cfg(all(test,windows))]
#[path="folder_size_cancel_tests.rs"]mod cancel_lifecycle_tests;


