//! Four owned, bounded read jobs. Slow OS reads cannot block catalog commands.
use crate::catalog::{ScanProgress, ScanStage};
use crate::first_batch::{MemberKey, NativeEntry, NativeIdentity, ProgressEvent, ScanEnd};
use crate::read_failure::{self, Scope, Trace};
use fm_contracts::*;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc},
    thread,
    time::{Duration, Instant},
};
#[path = "subtree_miss.rs"]
mod subtree_miss;
pub(crate) use subtree_miss::NameCheck;

pub const IO_SLOTS: usize = 4;
pub const IO_DEADLINE: Duration = Duration::from_secs(8);
const SCAN_HARD_DEADLINE: Duration = Duration::from_secs(60);
fn deadline_reached(scan:bool,elapsed:Duration,idle:Duration)->bool {
    if scan {idle>=IO_DEADLINE || elapsed>=SCAN_HARD_DEADLINE} else {elapsed>=IO_DEADLINE}
}
#[derive(Clone, Copy)]
pub struct JobMeta {
    pub id: u64,
    pub ticket: Ticket,
    pub work: Option<(RowId, i64)>,
}
pub enum ReadResult {
    Root(Entry),
    #[cfg(all(windows,feature="experimental-compact-index"))]
    PreparedRoot(fm_platform_windows::prepared_directory::PreparedDirectory),
    Scan(ScanStage),
    NoNameMatch(ScanStage, NameCheck),
    ProvisionalOpen(Entry),
    Metadata(Vec<std::result::Result<Entry,String>>),
}
pub struct ProgressReady {
    pub meta: JobMeta,
    pub event: ProgressEvent<Entry>,
}
pub struct Ready {
    pub meta: JobMeta,
    pub result: Result<ReadResult, String>,
    pub trace: Trace,
    _read: Option<ReadGuard>,
}
impl Ready {
    pub fn interrupted(&self) -> bool {
        self._read.as_ref().is_some_and(|r| r.cancel.is_cancelled())
    }
}
type WorkerTask = Box<dyn FnOnce() + Send + 'static>;
struct PoolWorker {
    tx: mpsc::SyncSender<WorkerTask>,
    handle: thread::JoinHandle<()>,
}
impl PoolWorker {
    fn spawn(index: u64) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel::<WorkerTask>(1);
        let handle = thread::Builder::new()
            .name(format!("fm-read-pool-{index}"))
            .spawn(move || {
                while let Ok(task) = rx.recv() {
                    task();
                }
            })?;
        Ok(Self { tx, handle })
    }
    fn shutdown(self) {
        drop(self.tx);
        let _ = self.handle.join();
    }
}
struct Active {
    meta: JobMeta,
    slots: usize,
    cancel: Cancel,
    started: Instant,
    interrupted: bool,
    expired: bool,
    scan: bool,
    trace: Trace,
    worker: PoolWorker,
    finished: Arc<AtomicBool>,
}
impl Active {
    fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire) || self.worker.handle.is_finished()
    }
}
pub struct IoPool {
    next: u64,
    next_worker: u64,
    active: HashMap<u64, Active>,
    idle_workers: Vec<PoolWorker>,
    tx: mpsc::SyncSender<Ready>,
    rx: mpsc::Receiver<Ready>,
    // Completed speculative scans still own their IO/stage reservation until
    // the actor can publish them in view order. Never grow past IO_SLOTS.
    pending: Vec<Ready>,
    progress: HashMap<u64,(JobMeta,mpsc::Receiver<ProgressEvent<Entry>>)>,
    wake: thread::Thread,
    stages:Option<crate::stage_pool::Pool>,
    foreground:Option<(std::sync::Arc<std::sync::atomic::AtomicU64>,std::sync::Arc<std::sync::atomic::AtomicU64>)>,
}
impl IoPool {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::sync_channel(IO_SLOTS);
        Self {
            next: 0,
            next_worker: 0,
            active: HashMap::new(),
            idle_workers: Vec::with_capacity(IO_SLOTS),
            tx,
            rx,
            pending: Vec::new(),
            progress: HashMap::new(),
            wake: thread::current(),
            foreground:None, stages:None,
        }
    }
    pub(crate) fn with_foreground(mut self,epoch:std::sync::Arc<std::sync::atomic::AtomicU64>,target:std::sync::Arc<std::sync::atomic::AtomicU64>)->Self {self.foreground=Some((epoch,target));self}
    pub(crate) fn with_stage_pool(mut self,cache:PathBuf,keep:impl Send+'static)->Self{self.stages=Some(crate::stage_pool::Pool::new(cache,keep));self}
    pub(crate) fn scan_available(&self)->bool{self.available()&&self.stages.as_ref().is_none_or(|s|s.available())}
    pub fn available(&self) -> bool {
        self.free_slots() > 0
    }
    fn free_slots(&self)->usize {IO_SLOTS.saturating_sub(self.active.values().map(|job|job.slots).sum::<usize>())}
    pub fn claimed_rows(&self) -> Vec<RowId> {
        self.active.values().filter_map(|j| j.meta.work.map(|(row, _)| row)).collect()
    }
    #[cfg(test)]
    pub fn submit(
        &mut self,
        ticket: Ticket,
        work: Option<(RowId, i64)>,
        cancel: Cancel,
        read: impl FnOnce() -> Result<ReadResult, String> + Send + 'static,
    ) -> Result<u64, String> {
        self.submit_guard(ticket, work, cancel, None, 1,
            Scope{path:PathBuf::new(),operation:"test",revision:None,query_generation:None},move |_|read())
    }
    fn submit_guard(
        &mut self,
        ticket: Ticket,
        work: Option<(RowId, i64)>,
        cancel: Cancel,
        lease: Option<ReadGuard>,
        slots: usize,
        scope: Scope,
        read: impl FnOnce(JobMeta) -> Result<ReadResult, String> + Send + 'static,
    ) -> Result<u64, String> {
        if slots==0 || slots>self.free_slots() {
            return Err(read_failure::product("read.admission",&scope.path,
                "read budget occupied (4); blocked slots remain reserved until the OS returns"
            ));
        }
        self.next += 1;
        let meta = JobMeta {
            id: self.next,
            ticket,
            work,
        };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        let foreground=if matches!(scope.operation,"root.inspect"|"scan") {self.foreground.clone()}else{None};
        let failure_path=scope.path.clone();
        let scan=scope.operation=="scan";
        let trace=Trace::new(meta.id,ticket,work,cancel.clone(),scope);
        trace.event("read_requested",serde_json::json!({"slots":slots}));
        let worker_trace=trace.clone();
        let finished = Arc::new(AtomicBool::new(false));
        let worker_finished = finished.clone();
        let task: WorkerTask = Box::new(move || {
            let _trace=worker_trace.enter();
            worker_trace.event("read_started",serde_json::json!({}));
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(||read(meta)))
                .unwrap_or_else(|_| {
                    Err("directory read worker panicked; private stage discarded".into())
                });
            #[cfg(test)]
            if matches!(&result,Ok(ReadResult::Scan(_))) {test_scan_result_gate(meta);}
            worker_trace.event("read_worker_returned",match &result {
                Ok(_)=>serde_json::json!({"outcome":"ok","slots":slots}),
                Err(message)=>serde_json::json!({"outcome":"error","message":message,"slots":slots}),
            });
            let delivered = tx.send(Ready {
                meta,
                result,
                trace:worker_trace.clone(),
                _read: lease,
            }).is_ok();
            // A completed foreground root/scan must interrupt an older
            // projection that began after the Open itself was consumed.
            // This is only a scheduling hint. Actor ticket/job/generation
            // validation still decides whether any result can be installed.
            if delivered {if let Some((epoch,target))=foreground {
                if target.load(std::sync::atomic::Ordering::Acquire)==meta.ticket.session {
                    epoch.fetch_add(1,std::sync::atomic::Ordering::Release);
                }
            }}
            // Enqueue before notifying. An unpark token survives a completion
            // that races the actor entering its wait.
            wake.unpark();
            worker_finished.store(true, Ordering::Release);
        });
        let worker = loop {
            if let Some(candidate) = self.idle_workers.pop() {
                if !candidate.handle.is_finished() {
                    break candidate;
                }
                candidate.shutdown();
            } else {
                self.next_worker += 1;
                break PoolWorker::spawn(self.next_worker).map_err(|e| {
                    trace.event("read_spawn_failed",read_failure::io_details(&e));
                    read_failure::native("read.spawn",&failure_path,e)
                })?;
            }
        };
        if let Err(mpsc::TrySendError::Disconnected(task) | mpsc::TrySendError::Full(task)) = worker.tx.try_send(task) {
            worker.shutdown();
            self.next_worker += 1;
            let fresh = PoolWorker::spawn(self.next_worker).map_err(|e| {
                trace.event("read_spawn_failed",read_failure::io_details(&e));
                read_failure::native("read.spawn",&failure_path,e)
            })?;
            fresh.tx.send(task).map_err(|_| read_failure::product("read.spawn", &failure_path, "read worker channel closed"))?;
            self.active.insert(
                meta.id,
                Active {
                    meta,
                    slots,
                    cancel,
                    started: Instant::now(),
                    interrupted: false,
                    expired: false,
                    scan,
                    trace,
                    worker: fresh,
                    finished,
                },
            );
            return Ok(meta.id);
        }
        self.active.insert(
            meta.id,
            Active {
                meta,
                slots,
                cancel,
                started: Instant::now(),
                interrupted: false,
                expired: false,
                scan,
                trace,
                worker,
                finished,
            },
        );
        Ok(meta.id)
    }
    pub fn root(
        &mut self,
        ticket: Ticket,
        path: PathBuf,
        expected: Option<FileId>,
        cancel: Cancel,
        keep_cache: impl Send + 'static,
        query_generation: Option<u64>,
    ) -> Result<u64, String> {
        let read = file_reads().enter(&path, false, &cancel)
            .map_err(|e|read_failure::product("root.read_admission",&path,e))?;
        let token = read.cancel.clone();
        let scope=Scope{path:path.clone(),operation:"root.inspect",revision:None,query_generation};
        self.submit_guard(ticket, None, token.clone(), Some(read), 1, scope, move |_| {
            let _keep_cache = keep_cache;
            #[cfg(test)]
            test_gate(&path);
            if token.is_cancelled() {
                return Err(read_failure::cancelled("root.before_inspect",&path,"root read cancelled"));
            }
            let entry = fm_platform_windows::inspect(&path).map_err(|e|read_failure::native("root.inspect",&path,e))?;
            if expected.is_some_and(|id| id != entry.file.id) {
                return Err("保存的根目录身份已变化，未枚举替换目录".into());
            }
            if token.is_cancelled() {
                return Err(read_failure::cancelled("root.after_inspect",&path,"root read cancelled"));
            }
            Ok(ReadResult::Root(entry))
        })
    }
    #[cfg(all(windows,feature="experimental-compact-index"))]
    pub(crate) fn root_prepared(&mut self,ticket:Ticket,path:PathBuf,expected:Option<FileId>,cancel:Cancel,
        keep_cache:impl Send+'static,query_generation:Option<u64>)->Result<u64,String>{
        let scope=Scope{path:path.clone(),operation:"root.prepare",revision:None,query_generation};
        self.submit_guard(ticket,None,cancel.clone(),None,1,scope,move |_|{
            let _keep_cache=keep_cache;
            #[cfg(test)] test_gate(&path);
            fm_platform_windows::prepared_directory::prepare_directory(&path,expected,&cancel)
                .map(ReadResult::PreparedRoot).map_err(|e|read_failure::native("root.prepare",&path,e))
        })
    }
    pub fn scan(
        &mut self, ticket:Ticket,row:RowId,depth:i64,entry:Entry,file:PathBuf,
        cancel:Cancel,allow_snapshot:bool,keep_cache:impl Send+'static,
        revision:u64,query_generation:u64,
    )->Result<u64,String> {
        self.scan_for_query(ticket,row,depth,entry,file,cancel,allow_snapshot,keep_cache,revision,query_generation,None)
    }
    pub(crate) fn scan_for_query(
        &mut self, ticket:Ticket,row:RowId,depth:i64,entry:Entry,file:PathBuf,
        cancel:Cancel,allow_snapshot:bool,keep_cache:impl Send+'static,
        revision:u64,query_generation:u64, check:Option<NameCheck>,
    )->Result<u64,String> {
        let read=file_reads().enter(&entry.file.path,true,&cancel)
            .map_err(|e|read_failure::product("scan.read_admission",&entry.file.path,e))?;
        let token=read.cancel.clone();
        let scope=Scope{path:entry.file.path.clone(),operation:"scan",revision:Some(revision),query_generation:Some(query_generation)};
        let mut loan=match &self.stages{Some(pool)=>Some(pool.take()?),None=>None};
        self.submit_guard(ticket,Some((row,depth)),token.clone(),Some(read),1,scope,move|meta|{
            let _keep_cache=keep_cache;
            #[cfg(test)] {test_scan_gate(&entry.file.path);test_scan_fault(&entry.file.path)?;}
            if let Some(l)=&mut loan{l.bind(meta,&entry);}
            let stage = crate::catalog::prepare_scan_pooled(entry,file,&token,allow_snapshot,loan)?;
            Ok(match check {
                Some(check) if check.absent(&stage.entry, &token) => ReadResult::NoNameMatch(stage, check),
                _ => ReadResult::Scan(stage),
            })
        })
    }
    /// Cold-root scan with one bounded provisional page. The full Catalog scan
    /// and commit remain authoritative.
    pub fn scan_with_first_batch(
        &mut self,ticket:Ticket,row:RowId,depth:i64,entry:Entry,file:PathBuf,
        cancel:Cancel,allow_snapshot:bool,keep_cache:impl Send+'static,
        revision:u64,query_generation:u64,browse_id:u64,epoch:u64,
        page_order: Option<crate::date_first_page::Order>,
    )->Result<u64,String> {
        let read=file_reads().enter(&entry.file.path,true,&cancel)
            .map_err(|e|read_failure::product("scan.read_admission",&entry.file.path,e))?;
        let token=read.cancel.clone();
        let root_path=entry.file.path.clone();
        let root=NativeIdentity{volume:entry.file.id.volume,file:entry.file.id.object as u128};
        let scope=Scope{path:entry.file.path.clone(),operation:"scan",revision:Some(revision),query_generation:Some(query_generation)};
        let mut loan=match &self.stages{Some(pool)=>Some(pool.take()?),None=>None};
        // A page and a terminal event fit without waiting for the actor.
        let (progress_tx,receiver)=mpsc::sync_channel(2);
        let wake = self.wake.clone();
        let id=self.submit_guard(ticket,Some((row,depth)),token.clone(),Some(read),1,scope,move|meta|{
            let _keep_cache=keep_cache;
            #[cfg(test)] {test_scan_gate(&entry.file.path);test_scan_fault(&entry.file.path)?;}
            if let Some(l)=&mut loan{l.bind(meta,&entry);}
            let native_item = |child: Entry| NativeEntry {
                member: MemberKey { parent: root, normalized_absolute_path: child.file.path.clone() },
                identity: NativeIdentity { volume: child.file.id.volume, file: child.file.id.object as u128 },
                name: child.name.clone(),
                is_directory: child.is_dir && !child.is_link,
                sort_key: child.name.to_lowercase(),
                payload: child,
            };
            let mut publish = |rows: Vec<Entry>| {
                if !token.is_cancelled() && !rows.is_empty()
                    && progress_tx.try_send(ProgressEvent::Batch {
                        browse_id, epoch, root, rows: rows.into_iter().map(native_item).collect(),
                    }).is_ok()
                {
                    wake.unpark();
                }
            };
            let result = if let Some(order) = page_order {
                crate::catalog::prepare_scan_pooled_with_progress(entry,file,&token,allow_snapshot,loan,
                    ScanProgress::Ranked { window: crate::date_first_page::Window::new(order), publish: &mut publish })
            } else {
                const PAGE_ROWS: usize = crate::date_first_page::ROWS;
                let mut first_page = Some(Vec::with_capacity(PAGE_ROWS));
                let mut observe = |child: &Entry| {
                    let Some(rows) = first_page.as_mut() else { return; };
                    if token.is_cancelled() || child.file.path.parent() != Some(root_path.as_path()) {
                        return;
                    }
                    rows.push(child.clone());
                    if rows.len() == PAGE_ROWS {
                        publish(first_page.take().expect("page buffer is present"));
                    }
                };
                let result = crate::catalog::prepare_scan_pooled_with_progress(
                    entry,file,&token,allow_snapshot,loan,ScanProgress::Names(&mut observe));
                if let Some(rows) = first_page {
                    publish(rows);
                }
                result
            }.map(ReadResult::Scan);
            let end=match &result {
                Ok(_)=>ScanEnd::Success,
                Err(_) if token.is_cancelled()=>ScanEnd::Cancelled,
                Err(error)=>ScanEnd::Error(error.clone()),
            };
            let _ = progress_tx.try_send(ProgressEvent::Finished { browse_id, epoch, root, end });
            result
        })?;
        let meta=self.active.get(&id).expect("submitted scan remains active").meta;
        self.progress.insert(id,(meta,receiver));
        Ok(id)
    }
    pub fn drain_progress(&mut self)->Vec<ProgressReady>{
        let mut out=Vec::new();let mut remove=Vec::new();
        for (id,(meta,receiver)) in &self.progress {
            loop {match receiver.try_recv(){
                Ok(event)=>{let finished=matches!(&event,ProgressEvent::Finished{..});out.push(ProgressReady{meta:*meta,event});if finished{remove.push(*id);break;}},
                Err(mpsc::TryRecvError::Empty)=>break,
                Err(mpsc::TryRecvError::Disconnected)=>{remove.push(*id);break;},
            }}
        }
        for id in remove{self.progress.remove(&id);}
        out.sort_by_key(|event|(event.meta.ticket.session,event.meta.id));
        out
    }
    pub fn capture_provisional_entry(
        &mut self,ticket:Ticket,root:LocatedFile,expected:Entry,cancel:Cancel,
        session_cancel:std::sync::Arc<std::sync::atomic::AtomicBool>,
        revision:u64,query_generation:u64,require_directory:bool,
    )->Result<u64,String>{
        let path=expected.file.path.clone();
        let read=file_reads().enter(&path,true,&cancel)
            .map_err(|e|read_failure::product("provisional.open_admission",&path,e))?;
        let token=read.cancel.clone();
        let scope=Scope{path:path.clone(),operation:"provisional.open_capture",revision:Some(revision),query_generation:Some(query_generation)};
        self.submit_guard(ticket,None,token.clone(),Some(read),1,scope,move |_|{
            if token.is_cancelled()||session_cancel.load(std::sync::atomic::Ordering::Acquire){return Err(read_failure::cancelled("provisional.open_before_verify",&path,"directory open cancelled"));}
            if require_directory&&(!expected.is_dir||expected.is_link){return Err("provisional row is not a plain directory".into());}
            let current_root=fm_platform_windows::inspect(&root.path)
                .map_err(|e|read_failure::native("provisional.open_root",&root.path,e))?;
            if token.is_cancelled()||session_cancel.load(std::sync::atomic::Ordering::Acquire){return Err(read_failure::cancelled("provisional.open_after_root",&path,"directory open cancelled"));}
            if current_root.file.id!=root.id{return Err("directory root identity changed".into());}
            let parent=path.parent().ok_or_else(||"provisional directory has no parent".to_string())?;
            if parent!=root.path{return Err("provisional directory moved outside its parent".into());}
            let current_parent=fm_platform_windows::inspect(parent)
                .map_err(|e|read_failure::native("provisional.open_parent",parent,e))?;
            if token.is_cancelled()||session_cancel.load(std::sync::atomic::Ordering::Acquire){return Err(read_failure::cancelled("provisional.open_after_parent",&path,"directory open cancelled"));}
            if current_parent.file.id!=root.id{return Err("directory parent identity changed".into());}
            let current=fm_platform_windows::inspect(&path)
                .map_err(|e|read_failure::native("provisional.open_target",&path,e))?;
            if current.file.id!=expected.file.id||current.is_dir!=expected.is_dir||current.is_link!=expected.is_link
                ||(require_directory&&(!current.is_dir||current.is_link)){
                return Err("provisional entry identity changed".into());
            }
            if token.is_cancelled()||session_cancel.load(std::sync::atomic::Ordering::Acquire){return Err(read_failure::cancelled("provisional.open_after_verify",&path,"directory open cancelled"));}
            Ok(ReadResult::ProvisionalOpen(current))
        })
    }
    pub fn resolve_entries(
        &mut self,ticket:Ticket,root:PathBuf,entries:Vec<(RowId,Entry)>,cancel:Cancel,
        keep_cache:impl Send+'static,
        revision:u64,query_generation:u64,
    )->Result<u64,String> {
        let read=file_reads().enter(&root,true,&cancel)
            .map_err(|e|read_failure::product("metadata.read_admission",&root,e))?;
        let token=read.cancel.clone();
        let scope=Scope{path:root.clone(),operation:"metadata.resolve",revision:Some(revision),query_generation:Some(query_generation)};
        self.submit_guard(ticket,None,token.clone(),Some(read),1,scope,move|_|{
            let _keep_cache=keep_cache;
            let _span=fm_contracts::directory_timing::Span::new("metadata_resolve",&root);
            let mut result=Vec::with_capacity(entries.len());
            for (_,entry) in entries {
                if token.is_cancelled(){return Err(read_failure::cancelled("metadata.before_resolve",&root,"metadata resolution cancelled"));}
                #[cfg(test)] test_gate(&entry.file.path);
                result.push(fm_platform_windows::resolve(&entry.file,&token).map_err(|e|read_failure::metadata_native("metadata.resolve",&entry.file.path,e)));
            }
            if token.is_cancelled(){return Err(read_failure::cancelled("metadata.after_resolve",&root,"metadata resolution cancelled"));}
            Ok(ReadResult::Metadata(result))
        })
    }
    pub fn drain(&mut self) -> Vec<Ready> {
        self.drain_when(|_| true)
    }
    pub(crate) fn drain_when(&mut self, mut publish: impl FnMut(&Ready) -> bool) -> Vec<Ready> {
        let mut ready = vec![];
        while let Ok(r) = self.rx.try_recv() {
            r.trace.event("actor_read_ready",serde_json::json!({"interrupted":r.interrupted()}));
            self.pending.push(r);
        }
        let mut retained = Vec::new();
        for r in self.pending.drain(..) {
            let cancelled=self.active.get(&r.meta.id).is_some_and(|job|job.cancel.is_cancelled());
            // The worker can enqueue progress between the actor's progress and
            // Ready polls. Keep the terminal result in its existing slot until
            // the paired progress has been drained. Cancellations can retire it.
            if !cancelled && !r.interrupted()
                && (self.progress.contains_key(&r.meta.id) || !publish(&r))
            {
                retained.push(r);
                continue;
            }
            if let Some(job) = self.active.remove(&r.meta.id) {
                Self::reclaim_worker(&mut self.idle_workers, job);
            }
            #[cfg(test)] test_scan_drained(r.meta);
            ready.push(r);
        }
        self.pending = retained;
        ready
    }
    fn reclaim_worker(idle_workers: &mut Vec<PoolWorker>, job: Active) {
        // Ready was already sent immediately before `finished` is set; wait for the
        // closure epilogue so the worker is parked on `rx.recv()` before reuse.
        while !job.is_finished() {
            thread::yield_now();
        }
        if !job.interrupted && !job.expired && !job.worker.handle.is_finished() && idle_workers.len() < IO_SLOTS {
            idle_workers.push(job.worker);
        } else {
            job.worker.shutdown();
        }
    }
    /// A sort change can move an unread branch ahead of all four reservations.
    /// Discard one completed speculative stage (never publish it out of order),
    /// leaving its catalog work queued so the actor can admit the new frontier.
    pub(crate) fn release_speculative(&mut self,ticket:Ticket)->Option<JobMeta> {
        let index=self.pending.iter().position(|r|r.meta.ticket==ticket && r.meta.work.is_some_and(|(_,depth)|depth!=0))?;
        let ready=self.pending.remove(index);let meta=ready.meta;
        ready.trace.event("read_result_discarded",serde_json::json!({"reason":"visible frontier reprioritized; work remains queued"}));
        if let Some(job)=self.active.remove(&meta.id){Self::reclaim_worker(&mut self.idle_workers, job);}
        drop(ready);
        Some(meta)
    }
    pub fn deadlines(&mut self) -> Vec<JobMeta> {
        let mut expired = vec![];
        for job in self.active.values_mut() {
            // A result already enqueued must not expire merely because the actor
            // was busy publishing another view. Its ticket is still validated.
            if !job.expired && !job.is_finished() && deadline_reached(job.scan,job.started.elapsed(),job.trace.progress_age()) {
                job.expired = true;
                job.trace.event("read_deadline",serde_json::json!({"idle_limit_ms":IO_DEADLINE.as_millis(),"scan_hard_limit_ms":SCAN_HARD_DEADLINE.as_millis(),"scan":job.scan,"elapsed_ms":job.started.elapsed().as_millis(),"idle_ms":job.trace.progress_age().as_millis()}));
                job.cancel.cancel();
                expired.push(job.meta);
            }
            if !job.interrupted && job.cancel.is_cancelled() {
                job.interrupted = true;
                // No promise that a redirector/driver honors cancellation.
                let result=fm_platform_windows::cancel_thread_io(&job.worker.handle);
                job.trace.event("read_cancel_io_returned",serde_json::json!({"error":result.as_ref().err().map(read_failure::io_details)}));
            }
        }
        expired
    }
}
impl Drop for IoPool {
    fn drop(&mut self) {
        if let Some(s)=&self.stages{s.close();}
        for worker in self.idle_workers.drain(..) {
            worker.shutdown();
        }
        for job in self.active.values() {
            job.cancel.cancel();
            let _ = fm_platform_windows::cancel_thread_io(&job.worker.handle);
        }
    }
}
#[cfg(test)]
type Gate = (
    mpsc::SyncSender<()>,
    std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
);
#[cfg(test)]
static GATES: std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf, Gate>>> =
    std::sync::OnceLock::new();
#[cfg(test)]
static SCAN_GATES: std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf, Gate>>> = std::sync::OnceLock::new();
#[cfg(test)]
pub fn block_test_scan(path:PathBuf)->(mpsc::Receiver<()>,std::sync::Arc<(std::sync::Mutex<bool>,std::sync::Condvar)>) {
    let(tx,rx)=mpsc::sync_channel(1);
    let gate=std::sync::Arc::new((std::sync::Mutex::new(false),std::sync::Condvar::new()));
    SCAN_GATES.get_or_init(Default::default).lock().unwrap().insert(path,(tx,gate.clone()));
    (rx,gate)
}
#[cfg(test)]
fn test_scan_gate(path:&std::path::Path) {
    let gate=SCAN_GATES.get_or_init(Default::default).lock().unwrap().remove(path);
    if let Some((tx,gate))=gate {let _=tx.send(());let(lock,changed)=&*gate;
        let mut released=lock.lock().unwrap();while !*released {released=changed.wait(released).unwrap();}}
}
#[cfg(test)]
pub fn block_test_root(
    path: PathBuf,
) -> (
    mpsc::Receiver<()>,
    std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
) {
    let (tx, rx) = mpsc::sync_channel(1);
    let gate = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    GATES
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .insert(path, (tx, gate.clone()));
    (rx, gate)
}
#[cfg(test)]
fn test_gate(path: &std::path::Path) {
    let gate = GATES
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .remove(path);
    if let Some((tx, gate)) = gate {
        let _ = tx.send(());
        let (lock, changed) = &*gate;
        let mut released = lock.lock().unwrap();
        while !*released {
            released = changed.wait(released).unwrap();
        }
    }
}

#[cfg(test)]
type ScanKey=(u64,u64,i64);
#[cfg(test)]
fn scan_key(ticket:Ticket,row:RowId)->ScanKey {(ticket.session,ticket.generation,row.0)}
#[cfg(test)]
static SCAN_RESULT_GATES:std::sync::OnceLock<std::sync::Mutex<HashMap<ScanKey,Gate>>>=std::sync::OnceLock::new();
#[cfg(test)]
static SCAN_DRAIN_WAITERS:std::sync::OnceLock<std::sync::Mutex<HashMap<ScanKey,mpsc::SyncSender<()>>>>=std::sync::OnceLock::new();
/// Hold an actual successfully prepared ScanStage before Ready delivery.
#[cfg(test)]
pub fn block_test_scan_result(ticket:Ticket,row:RowId)->(mpsc::Receiver<()>,std::sync::Arc<(std::sync::Mutex<bool>,std::sync::Condvar)>) {
    let(tx,rx)=mpsc::sync_channel(1);let gate=std::sync::Arc::new((std::sync::Mutex::new(false),std::sync::Condvar::new()));
    assert!(SCAN_RESULT_GATES.get_or_init(Default::default).lock().unwrap().insert(scan_key(ticket,row),(tx,gate.clone())).is_none());
    (rx,gate)
}
#[cfg(test)]
fn test_scan_result_gate(meta:JobMeta) {
    let Some((row,_))=meta.work else{return};
    let gate=SCAN_RESULT_GATES.get_or_init(Default::default).lock().unwrap().remove(&scan_key(meta.ticket,row));
    if let Some((tx,gate))=gate {
        let _=tx.try_send(());let(lock,changed)=&*gate;
        let mut released=lock.lock().unwrap_or_else(|poisoned|poisoned.into_inner());
        while !*released {released=changed.wait(released).unwrap_or_else(|poisoned|poisoned.into_inner());}
    }
}
/// One-shot notification after join, before Ready is handed back to the actor.
#[cfg(test)]
pub fn observe_test_scan_drained(ticket:Ticket,row:RowId)->mpsc::Receiver<()> {
    let(tx,rx)=mpsc::sync_channel(1);
    assert!(SCAN_DRAIN_WAITERS.get_or_init(Default::default).lock().unwrap().insert(scan_key(ticket,row),tx).is_none());rx
}
#[cfg(test)]
static ROOT_DRAIN_WAITERS:std::sync::OnceLock<std::sync::Mutex<HashMap<(u64,u64),mpsc::SyncSender<()>>>>=std::sync::OnceLock::new();
/// Observe an actual initial native root job after join, before actor acceptance.
#[cfg(test)]
pub fn observe_test_root_drained(ticket:Ticket)->mpsc::Receiver<()> {
    let(tx,rx)=mpsc::sync_channel(1);
    assert!(ROOT_DRAIN_WAITERS.get_or_init(Default::default).lock().unwrap()
        .insert((ticket.session,ticket.generation),tx).is_none());rx
}
#[cfg(test)]
fn test_scan_drained(meta:JobMeta) {
    if let Some((row,_))=meta.work {
        if let Some(tx)=SCAN_DRAIN_WAITERS.get_or_init(Default::default).lock().unwrap().remove(&scan_key(meta.ticket,row)) {let _=tx.try_send(());}
    } else if let Some(tx)=ROOT_DRAIN_WAITERS.get_or_init(Default::default).lock().unwrap()
        .remove(&(meta.ticket.session,meta.ticket.generation)) {let _=tx.try_send(());}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn first_viewport_is_atomic_and_precedes_ready() {
        use std::fs;

        let base = std::env::temp_dir().join(format!("fm-first-viewport-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        for count in [0, 1, 17, 80] {
            let root = base.join(count.to_string());
            fs::create_dir(&root).unwrap();
            for index in 0..count {
                fs::File::create(root.join(format!("file-{index:03}"))).unwrap();
            }
            let ticket = Ticket { session: 9280, lane: Lane::Directory, generation: 1 };
            let cancel = Cancel::default();
            let expected = fm_platform_windows::locate(&root).unwrap();
            let entry = fm_platform_windows::resolve(&expected, &cancel).unwrap();
            let (started, release) = block_test_scan(root);
            let mut pool = IoPool::new();
            let id = pool.scan_with_first_batch(
                ticket, RowId(1), -1, entry, base.join("stage.sqlite"), cancel,
                true, (), 0, 0, ticket.session, 5, None,
            ).unwrap();

            // Let the entire worker finish between the actor's first and second
            // channel polls, which used to let Ready overtake progress.
            let entered = started.recv_timeout(Duration::from_secs(5));
            let earlier_progress = pool.drain_progress();
            let (released, changed) = &*release;
            *released.lock().unwrap() = true;
            changed.notify_all();
            entered.unwrap();
            assert!(earlier_progress.is_empty());
            let deadline = Instant::now() + Duration::from_secs(5);
            while !pool.active[&id].is_finished() && Instant::now() < deadline {
                thread::yield_now();
            }
            assert!(pool.active[&id].is_finished());
            assert!(pool.drain().is_empty(), "Ready must wait for its progress");
            assert_eq!(pool.free_slots(), IO_SLOTS - 1);

            let mut progress = pool.drain_progress().into_iter().map(|update| update.event);
            let expected_rows = count.min(crate::date_first_page::ROWS);
            if expected_rows > 0 {
                assert!(matches!(progress.next(), Some(ProgressEvent::Batch { rows, epoch: 5, .. })
                    if rows.len() == expected_rows && rows.iter().all(|row|
                        row.identity.volume == expected.id.volume && row.identity.file != 0)));
            }
            assert!(matches!(progress.next(), Some(ProgressEvent::Finished { end: ScanEnd::Success, .. })));
            assert!(progress.next().is_none(), "only one first viewport is published");
            let ready = pool.drain();
            assert_eq!(ready.len(), 1);
            assert!(matches!(&ready[0].result, Ok(ReadResult::Scan(_))));
            assert_eq!(pool.free_slots(), IO_SLOTS);
        }
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn ordered_publication_retains_slots_and_cancel_releases_held_results() {
        let mut pool=IoPool::new();
        let ticket=Ticket{session:91,lane:Lane::Directory,generation:1};
        let cancel=Cancel::default();
        for row in 1..=4 {
            pool.submit(ticket,Some((RowId(row),-1)),cancel.clone(),||Err("owned speculative result".into())).unwrap();
        }
        let until=Instant::now()+Duration::from_secs(2);
        while pool.active.values().any(|j|!j.is_finished()) && Instant::now()<until {thread::yield_now();}
        assert!(pool.active.values().all(|j|j.is_finished()));
        assert!(pool.drain_when(|_|false).is_empty());
        assert_eq!(pool.pending.len(),4);assert!(!pool.available());
        let ready=pool.drain_when(|r|r.meta.work.unwrap().0==RowId(1));
        assert_eq!(ready.len(),1);assert_eq!(pool.free_slots(),1);
        assert_eq!(pool.pending.len(),3);assert!(pool.deadlines().is_empty());
        let discarded=pool.release_speculative(ticket).unwrap();
        assert_ne!(discarded.work.unwrap().0,RowId(1));
        assert_eq!(pool.free_slots(),2);assert_eq!(pool.pending.len(),2);
        cancel.cancel();
        assert_eq!(pool.drain_when(|_|false).len(),2);
        assert_eq!(pool.free_slots(),4);assert!(pool.pending.is_empty());
    }
    #[test]
    fn scan_budget_distinguishes_progress_stall_and_hard_limit() {
        let s=Duration::from_secs;
        assert!(!deadline_reached(true,s(12),s(1)),"healthy large scan is not an eight-second read");
        assert!(deadline_reached(true,s(12),s(8)),"stalled scan remains bounded");
        assert!(!deadline_reached(true,s(59),s(0)));
        assert!(deadline_reached(true,s(60),s(0)),"progress cannot extend the absolute cap");
        assert!(deadline_reached(false,s(8),s(0)),"root/metadata deadlines do not change");
    }
    #[test]
    fn completed_result_is_not_expired_by_actor_delay() {
        let mut pool=IoPool::new();
        let id=pool.submit(Ticket{session:1,lane:Lane::Directory,generation:1},None,Cancel::default(),||Err("ready".into())).unwrap();
        let until=Instant::now()+Duration::from_secs(2);
        while !pool.active[&id].is_finished() && Instant::now()<until {thread::yield_now();}
        assert!(pool.active[&id].is_finished());
        pool.active.get_mut(&id).unwrap().started-=Duration::from_secs(61);
        assert!(pool.deadlines().is_empty());
        let ready=pool.drain();assert_eq!(ready.len(),1);assert!(!ready[0].interrupted());
    }
    #[test]
    fn scan_progress_does_not_release_cancelled_worker_slot() {
        let mut pool=IoPool::new();let(tx,rx)=mpsc::sync_channel(1);
        let cancel=Cancel::default();
        let id=pool.submit_guard(Ticket{session:1,lane:Lane::Directory,generation:1},Some((RowId(1),0)),cancel.clone(),None,1,
            Scope{path:"C:/owned/progress".into(),operation:"scan",revision:None,query_generation:None},move |_|{
                read_failure::scan_progress();rx.recv().unwrap();Err("released".into())
            }).unwrap();
        pool.active.get_mut(&id).unwrap().started-=Duration::from_secs(61);
        assert_eq!(pool.deadlines().len(),1);assert!(cancel.is_cancelled());assert_eq!(pool.free_slots(),3);
        assert!(pool.deadlines().is_empty());tx.send(()).unwrap();
        let until=Instant::now()+Duration::from_secs(2);
        while !pool.active.is_empty()&&Instant::now()<until {pool.drain();thread::yield_now();}
        assert_eq!(pool.free_slots(),4);
    }
    #[test]
    fn completed_read_wakes_actor_even_before_it_parks() {
        let (tx,rx)=mpsc::sync_channel(1);
        let actor=thread::spawn(move|| {
            let mut pool=IoPool::new();
            let ticket=Ticket {session:1,lane:Lane::Directory,generation:1};
            pool.submit(ticket,None,Cancel::default(),||Err("completed owned read".into())).unwrap();
            // The worker has sent the result and unparked this actor before wait.
            while pool.active.values().any(|job|!job.is_finished()) {thread::yield_now();}
            thread::park_timeout(Duration::from_secs(5));
            tx.send(pool.drain().len()).unwrap();
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).expect("completion wake token lost"),1);
        actor.join().unwrap();
    }
    #[test]
    fn expired_reads_keep_budget_until_the_worker_returns() {
        let mut pool = IoPool::new();
        let (release_tx, release_rx) = mpsc::sync_channel::<()>(1);
        let shared = std::sync::Arc::new(std::sync::Mutex::new(release_rx));
        let ticket = Ticket {
            session: 1,
            lane: Lane::Directory,
            generation: 1,
        };
        for _ in 0..IO_SLOTS {
            let rx = shared.clone();
            pool.submit(ticket, None, Cancel::default(), move || {
                rx.lock().unwrap().recv().unwrap();
                Err("controlled read returned".into())
            })
            .unwrap();
        }
        assert!(!pool.available());
        assert!(
            pool.submit(ticket, None, Cancel::default(), || unreachable!())
                .is_err()
        );
        for job in pool.active.values_mut() {
            job.started -= IO_DEADLINE;
        }
        assert_eq!(pool.deadlines().len(), IO_SLOTS);
        assert!(!pool.available());
        assert!(pool.deadlines().is_empty());
        for _ in 0..IO_SLOTS {
            release_tx.send(()).unwrap();
        }
        let until = Instant::now() + Duration::from_secs(2);
        while !pool.active.is_empty() && Instant::now() < until {
            pool.drain();
            thread::park_timeout(Duration::from_millis(5));
        }
        assert!(pool.active.is_empty());
    }
    #[test]
    fn parallel_scans_retain_reserved_slots_until_children_return() {
        let mut pool=IoPool::new();let ticket=Ticket{session:1,lane:Lane::Directory,generation:1};
        let (tx,rx)=mpsc::sync_channel::<()>(2);let rx=std::sync::Arc::new(std::sync::Mutex::new(rx));
        for _ in 0..2 {let rx=rx.clone();pool.submit_guard(ticket,None,Cancel::default(),None,2,
            Scope{path:"C:/owned/pool-guard".into(),operation:"test_guard",revision:None,query_generation:None},
            move|_|{rx.lock().unwrap().recv().unwrap();Err("controlled return".into())}).unwrap();}
        assert_eq!(pool.free_slots(),0);assert_eq!(pool.active.len(),2);
        assert!(pool.submit(ticket,None,Cancel::default(),||unreachable!()).is_err());
        for job in pool.active.values_mut(){job.started-=IO_DEADLINE;}
        assert_eq!(pool.deadlines().len(),2);assert_eq!(pool.free_slots(),0);
        tx.send(()).unwrap();tx.send(()).unwrap();
        let until=Instant::now()+Duration::from_secs(2);
        while !pool.active.is_empty()&&Instant::now()<until{pool.drain();thread::park_timeout(Duration::from_millis(5));}
        assert_eq!(pool.free_slots(),4);
    }

    #[test]fn tree101_foreground_ready_handoff_is_targeted_and_after_enqueue(){
        use std::sync::{Arc,atomic::{AtomicU64,Ordering}};
        for (session,operation,wanted) in [(7,"scan",true),(7,"root.inspect",true),(8,"scan",false),(7,"metadata.resolve",false)] {
            let epoch=Arc::new(AtomicU64::new(4));let target=Arc::new(AtomicU64::new(7));
            let mut pool=IoPool::new().with_foreground(epoch.clone(),target);
            pool.submit_guard(Ticket{session,lane:Lane::Directory,generation:1},None,Cancel::default(),None,1,Scope{path:"E:/owned/foreground".into(),operation,revision:None,query_generation:None},|_|Err("owned test result".into())).unwrap();
            let until=Instant::now()+Duration::from_secs(2);
            while pool.active.values().any(|j|!j.is_finished())&&Instant::now()<until {thread::yield_now();}
            assert!(pool.active.values().all(|j|j.is_finished()));
            assert_eq!(epoch.load(Ordering::Acquire),if wanted{5}else{4});
            assert_eq!(pool.drain().len(),1);assert_eq!(pool.free_slots(),IO_SLOTS);
        }
    }

}

#[cfg(test)] static SCAN_FAULTS:std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf,mpsc::SyncSender<()>>>>=std::sync::OnceLock::new();
#[cfg(test)] pub(crate) fn fail_test_scan(path:PathBuf)->mpsc::Receiver<()> {let(tx,rx)=mpsc::sync_channel(1);SCAN_FAULTS.get_or_init(Default::default).lock().unwrap().insert(path,tx);rx}
#[cfg(test)] fn test_scan_fault(path:&std::path::Path)->Result<(),String>{if let Some(tx)=SCAN_FAULTS.get_or_init(Default::default).lock().unwrap().remove(path){let _=tx.try_send(());return Err("OWNED_TEST_PERMISSION_DENIED".into());}Ok(())}
