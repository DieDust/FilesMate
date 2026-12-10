//! One process-wide helper slot. The supervisor never blocks on pipe reads/writes or GPUI.
use super::{Event, Mode, Request, native::validate_owner, protocol::*};
use std::{
    io::Read,
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command as ProcessCommand, Stdio},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::JobObjects::*,
    UI::WindowsAndMessaging::AllowSetForegroundWindow,
};
static BUSY: AtomicBool = AtomicBool::new(false);
static QUARANTINED: AtomicBool = AtomicBool::new(false);
static PREWARM_QUEUED: AtomicBool = AtomicBool::new(false);
static SUPERVISOR: OnceLock<Result<SyncSender<SupervisorRequest>, String>> = OnceLock::new();
const IDLE_LIFETIME: Duration = Duration::from_secs(4);
const WORKER_LIFETIME: Duration = Duration::from_secs(45);
const WORKER_INVENTORIES: usize = 16;

pub fn helper_slot_busy() -> bool {
    BUSY.load(Ordering::Acquire)
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn PeekNamedPipe(
        handle: *mut std::ffi::c_void,
        buffer: *mut std::ffi::c_void,
        size: u32,
        read: *mut u32,
        available: *mut u32,
        left: *mut u32,
    ) -> i32;
}
struct Job(HANDLE);
impl Job {
    fn bind(child: &Child) -> Result<Self, String> {
        let job = Self(unsafe { CreateJobObjectW(None, None) }.map_err(|e| e.to_string())?);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        // Descendants are deliberately NOT put in our kill-on-close job. An explicitly
        // invoked application is not ours to terminate when this short-lived helper exits.
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY
            | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
        limits.ProcessMemoryLimit = 512 * 1024 * 1024;
        unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as _,
                std::mem::size_of_val(&limits) as u32,
            )
        }
        .map_err(|e| e.to_string())?;
        unsafe { AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())) }
            .map_err(|e| e.to_string())?;
        Ok(job)
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}
struct Slot;
impl Drop for Slot {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

struct Work {
    executable: PathBuf,
    request: Request,
    commands: Receiver<Command>,
    events: SyncSender<Event>,
    cancel: Arc<AtomicBool>,
    pid: Arc<AtomicU32>,
    stopped: Arc<OnceLock<InvocationOutcome>>,
    wake: Arc<dyn Fn() + Send + Sync>,
    _slot: Slot,
}

impl Work {
    fn publish(&self, event: Event) -> Result<(), mpsc::TrySendError<Event>> {
        self.events.try_send(event)?;
        (self.wake)();
        Ok(())
    }
}

enum SupervisorRequest {
    Open(Work),
    Prewarm(PathBuf),
}

/// Authoritative worker receipt, independent of the bounded menu-event queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvocationOutcome {
    NotSent,
    MayHaveRun,
    Submitted,
}

impl InvocationOutcome {
    fn note_dispatch(&mut self) {
        if *self == Self::NotSent {
            *self = Self::MayHaveRun;
        }
    }

    fn note_event(&mut self, event: &Event) {
        match event {
            Event::Submitted { .. } => *self = Self::Submitted,
            Event::InvokeStarted { .. }
            | Event::Failed { invocation_may_have_started: true, .. } => self.note_dispatch(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod invocation_tests {
    use super::*;

    #[test]
    fn malformed_response_before_dispatch_keeps_the_command_unstarted() {
        let mut outcome = InvocationOutcome::NotSent;
        outcome.note_event(&Event::Failed {
            token: 1,
            message: "Malformed helper frame".into(),
            invocation_may_have_started: false,
        });
        assert_eq!(outcome, InvocationOutcome::NotSent);
    }

    #[test]
    fn a_lost_terminal_stays_uncertain_and_a_received_terminal_survives_cleanup_errors() {
        let mut outcome = InvocationOutcome::NotSent;
        outcome.note_dispatch();
        assert_eq!(outcome, InvocationOutcome::MayHaveRun);
        outcome.note_event(&Event::Submitted { token: 1 });
        outcome.note_event(&Event::Failed {
            token: 1,
            message: "Helper cleanup failed".into(),
            invocation_may_have_started: true,
        });
        assert_eq!(outcome, InvocationOutcome::Submitted);
    }
}

fn supervisor() -> Result<&'static SyncSender<SupervisorRequest>, String> {
    SUPERVISOR.get_or_init(|| {
        // Each kind has one outstanding sender. A prewarm can't fill the slot
        // reserved for a real menu request.
        let (tx, rx) = mpsc::sync_channel(2);
        std::thread::Builder::new().name("fm-shell-supervisor".into())
            .spawn(move || supervise(rx)).map_err(|e| e.to_string())?;
        Ok(tx)
    }).as_ref().map_err(Clone::clone)
}
pub struct Session {
    token: u64,
    mode: Mode,
    tx: SyncSender<Command>,
    rx: Receiver<Event>,
    cancel: Arc<AtomicBool>,
    pid: Arc<AtomicU32>,
    stopped: Arc<OnceLock<InvocationOutcome>>,
}
impl Session {
    pub fn token(&self) -> u64 {
        self.token
    }
    pub fn is_interactive(&self) -> bool {
        self.mode == Mode::Interactive
    }
    pub fn is_stopped(&self) -> bool {
        self.outcome().is_some()
    }
    pub fn outcome(&self) -> Option<InvocationOutcome> {
        self.stopped.get().copied()
    }
    pub fn try_event(&self) -> Result<Event, mpsc::TryRecvError> {
        self.rx.try_recv()
    }
    pub fn show(&self, x: i32, y: i32) -> Result<(), String> {
        if self.mode == Mode::Audit {
            return Err("Audit cannot display native menus".into());
        }
        let pid = self.pid.load(Ordering::Acquire);
        if pid == 0 {
            return Err("Native helper is not ready".into());
        }
        // Call from the foreground UI input handler, never a background auto-popup.
        if unsafe { AllowSetForegroundWindow(pid) }.is_err() { let _ = unsafe { AllowSetForegroundWindow(u32::MAX) }; }
        // Best-effort foreground grant: do not fail native menu popup if Windows denies transfer.
        self.tx
            .try_send(Command::Show {
                token: self.token,
                x,
                y,
            })
            .map_err(|e| e.to_string())
    }
    /// A user chose one entry from this exact constructed menu snapshot.
    pub fn choose(&self,index:u32,x:i32,y:i32)->Result<(),String>{
        if self.mode!=Mode::Interactive || index>=128 {return Err("Audit or invalid index cannot select Shell entries".into())}
        let pid=self.pid.load(Ordering::Acquire);if pid==0{return Err("Native helper is not ready".into())}
        if unsafe { AllowSetForegroundWindow(pid) }.is_err() { let _ = unsafe { AllowSetForegroundWindow(u32::MAX) }; }
        self.tx.try_send(Command::Choose{token:self.token,index,x,y}).map_err(|e|e.to_string())
    }
    pub fn expand(&self,node:u32)->Result<(),String>{
        if self.mode!=Mode::Interactive || node>=4224{return Err("Invalid projected expansion".into());}
        self.tx.try_send(Command::Expand{token:self.token,node}).map_err(|e|e.to_string())
    }
    pub fn choose_node(&self, node: u32) -> Result<(), String> {
        if self.mode != Mode::Interactive || node >= 4224 {
            return Err("Invalid projected choice".into());
        }
        let pid = self.pid.load(Ordering::Acquire);
        if pid == 0 {
            return Err("Native helper is not ready".into());
        }
        // The FilesMate menu is already visible. Windows can refuse foreground
        // activation even though the selected verb can run normally.
        let _ = unsafe { AllowSetForegroundWindow(pid) };
        self.tx
            .try_send(Command::ChooseNode { token: self.token, node })
            .map_err(|e| e.to_string())
    }
    /// Integration calls only after Selected AND a fresh host/context admission.
    pub fn authorize_selected(&self, offset: u32) -> Result<(), String> {
        if self.mode == Mode::Audit {
            return Err("Audit cannot invoke native commands".into());
        }
        self.tx
            .try_send(Command::Invoke {
                token: self.token,
                offset,
            })
            .map_err(|e| e.to_string())
    }
    pub fn close(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

/// Captured request must come from the existing identity/selection coordinator. This
/// performs no filesystem/COM work on the caller thread. Pass the deployed helper path.
pub fn start(executable: &Path, request: Request) -> Result<Session, String> {
    start_notifying(executable, request, Arc::new(|| {}))
}

fn valid_helper_path(executable: &Path) -> bool {
    executable.is_absolute() && executable.file_name().is_some_and(|name| {
        name.to_string_lossy().eq_ignore_ascii_case("fm-shell-menu-host.exe")
    })
}

/// Start only our console helper and its COM apartment, without a selection
/// or a Shell request. The idle supervisor owns and expires the process.
pub fn prewarm_helper(executable: &Path) {
    if !valid_helper_path(executable) || helper_slot_busy()
        || QUARANTINED.load(Ordering::Acquire)
        || PREWARM_QUEUED.swap(true, Ordering::AcqRel)
    {
        return;
    }
    let queued = supervisor().and_then(|queue| queue
        .try_send(SupervisorRequest::Prewarm(executable.to_path_buf()))
        .map_err(|error| error.to_string()));
    if queued.is_err() {
        PREWARM_QUEUED.store(false, Ordering::Release);
    }
}

pub fn start_notifying(
    executable: &Path,
    request: Request,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<Session, String> {
    request.validate()?;
    if request.parent_pid != std::process::id() {
        return Err("Request belongs to a different parent process".into());
    }
    if !valid_helper_path(executable) {
        return Err("Expected an absolute deployed fm-shell-menu-host.exe path".into());
    }
    if QUARANTINED.load(Ordering::Acquire) {
        return Err(
            "Previous owned helper could not be reaped; restart before launching another".into(),
        );
    }
    if BUSY
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err("Another native Shell menu is still active".into());
    }
    let slot = Slot;
    let (tx, commands) = mpsc::sync_channel(4);
    let (events, rx) = mpsc::sync_channel(16);
    let cancel = Arc::new(AtomicBool::new(false));
    let pid = Arc::new(AtomicU32::new(0));
    let stopped = Arc::new(OnceLock::new());
    let token = request.token;
    let mode = request.mode;
    supervisor()?.try_send(SupervisorRequest::Open(Work {
        executable: executable.to_path_buf(),
        request,
        commands,
        events,
        cancel: cancel.clone(),
        pid: pid.clone(),
        stopped: stopped.clone(),
        wake,
        _slot: slot,
    })).map_err(|e| e.to_string())?;
    Ok(Session {
        token,
        mode,
        tx,
        rx,
        cancel,
        pid,
        stopped,
    })
}

fn stop(child: &mut Child) -> bool {
    if child.try_wait().ok().flatten().is_some() {
        return true;
    }
    let _ = child.kill();
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if child.try_wait().ok().flatten().is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}
struct Worker {
    executable: PathBuf,
    mode: Mode,
    created: Instant,
    inventories: usize,
    child: Child,
    _job: Job,
    output: ChildStdout,
    writes: Option<SyncSender<Input>>,
    write_error: Receiver<String>,
    writer: Option<JoinHandle<()>>,
}

impl Worker {
    fn launch(executable: &Path, mode: Mode) -> Result<Self, String> {
        let mut child = ProcessCommand::new(executable)
            .arg("--fm-native-menu-host-v1")
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn().map_err(|e| e.to_string())?;
        let pipes = (|| {
            let job = Job::bind(&child)?;
            let mut input = child.stdin.take().ok_or("Missing helper input")?;
            let output = child.stdout.take().ok_or("Missing helper output")?;
            let (writes, receive) = mpsc::sync_channel::<Input>(4);
            let (write_errors, write_error) = mpsc::sync_channel(1);
            let writer = std::thread::Builder::new().name("fm-shell-output".into()).spawn(move || {
                while let Ok(message) = receive.recv() {
                    if let Err(error) = write_frame(&message, &mut input, REQUEST_LIMIT) {
                        let _ = write_errors.try_send(error);
                        break;
                    }
                }
            }).map_err(|error| error.to_string())?;
            Ok::<_, String>((job, output, writes, write_error, writer))
        })();
        match pipes {
            Ok((_job, output, writes, write_error, writer)) => Ok(Self {
                executable: executable.into(), mode, created: Instant::now(), inventories: 0, child, _job,
                output, writes: Some(writes), write_error, writer: Some(writer),
            }),
            Err(error) => {
                if !stop(&mut child) { QUARANTINED.store(true, Ordering::Release); }
                Err(error)
            }
        }
    }

    fn within_reuse_budget(&self) -> bool {
        self.created.elapsed() < WORKER_LIFETIME && self.inventories < WORKER_INVENTORIES
    }

    fn accepts(&mut self, executable: &Path, mode: Mode) -> bool {
        self.mode.can_reuse_worker() && self.mode == mode && self.executable == executable
            && self.within_reuse_budget() && matches!(self.child.try_wait(), Ok(None))
    }

    fn send(&self, input: Input) -> Result<(), String> {
        self.writes.as_ref().ok_or("Helper input is closed")?.try_send(input).map_err(|e| e.to_string())
    }

    fn transact(&mut self, work: &Work, invocation: &mut InvocationOutcome) -> Result<bool, String> {
        let Work { request, commands, cancel, pid, .. } = work;
        let token = request.token;
        pid.store(self.child.id(), Ordering::Release);
        self.send(Input::Open(request.clone()))?;
        self.inventories += 1;
        let mut buffer = Vec::new();
        let mut deadline = Instant::now() + Duration::from_secs(15);
        let mut closing = None;
        let mut ready = false;
        let mut classic_only = false;
        let mut selected = None;
        let mut terminal = false;
        let mut popup_requested = false;
        loop {
            if let Ok(error) = self.write_error.try_recv() {
                return Err(format!("Helper input failed: {error}"));
            }
            if (cancel.load(Ordering::Acquire) || validate_owner(request).is_err())
                && closing.is_none()
            {
                // A query still inside third-party discovery cannot process Close.
                // No user verb has been admitted, so release the isolated worker slot now.
                if request.mode == Mode::Interactive && !ready {
                    let _ = work.publish(Event::Closed { token });
                    return Ok(false);
                }
                self.send(Input::Command(Command::Close { token }))?;
                closing = Some(Instant::now());
            }
            let mut available = 0;
            let peek = unsafe {
                PeekNamedPipe(
                    self.output.as_raw_handle(),
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    &mut available,
                    std::ptr::null_mut(),
                )
            };
            if peek != 0 && available > 0 {
                let mut chunk = vec![0; available.min(64 * 1024) as usize];
                let count = self.output.read(&mut chunk).map_err(|e| e.to_string())?;
                buffer.extend_from_slice(&chunk[..count]);
                while buffer.len() >= 4 {
                    let size = u32::from_le_bytes(buffer[..4].try_into().unwrap()) as usize;
                    if size == 0 || size > RESPONSE_LIMIT {
                        return Err("Malformed helper frame".into());
                    }
                    if buffer.len() < size + 4 {
                        break;
                    }
                    let mut event: Event =
                        serde_json::from_slice(&buffer[4..size + 4]).map_err(|e| e.to_string())?;
                    buffer.drain(..size + 4);
                    event.validate(token)?;
                    if !ready {
                        if let Event::Failed {message,invocation_may_have_started:false,..} = &mut event {
                            if message.as_str() == "Invalid menu protocol/version/token" {
                                *message = "Windows menu helper version mismatch; reinstall matching FilesMate and menu helper. No command was invoked.".into();
                            }
                        }
                    }
                    if let Event::Failed {
                        invocation_may_have_started,
                        ..
                    } = &mut event
                    {
                        *invocation_may_have_started |= *invocation != InvocationOutcome::NotSent;
                    }
                    invocation.note_event(&event);
                    match &event {
                        Event::ClassicReady(_) if !ready && request.mode == Mode::Interactive => {
                            classic_only = true;
                            ready = true;
                            deadline = Instant::now() + Duration::from_secs(120);
                        }
                        Event::Ready(_) if !ready => {
                            ready = true;
                            deadline = Instant::now() + Duration::from_secs(120);
                        }
                        Event::Ready(_) if classic_only && selected.is_none() => {
                            classic_only = false;
                        }
                        Event::ClassicReady(_) | Event::Ready(_) => return Err("Unexpected inventory response".into()),
                        Event::Expanded {..} | Event::ExpansionFailed {..} => {deadline=Instant::now()+Duration::from_secs(120);}
                        Event::Selected { offset, .. } => {
                            selected = Some(*offset);
                            deadline = Instant::now() + Duration::from_secs(30);
                        }
                        Event::InvokeStarted { .. } => {}
                        Event::Closed { .. } | Event::Submitted { .. } | Event::Failed { .. } => {
                            terminal = true;
                            deadline = Instant::now() + Duration::from_secs(2);
                        }
                    }
                    let closed = matches!(event, Event::Closed { .. });
                    if closed && request.mode.can_reuse_worker() {
                        // The receipt comes after the old menu and its identity leases are gone.
                        let _ = work.publish(event);
                        let normal_close = closing.is_some()
                            || (request.mode == Mode::PopupOnly && popup_requested);
                        return Ok(normal_close && ready && !classic_only && *invocation == InvocationOutcome::NotSent
                            && selected.is_none() && buffer.is_empty());
                    }
                    work.publish(event).map_err(|_| "Native menu result queue is full/closed")?;
                }
            }
            if let Some(status) = self.child.try_wait().map_err(|e| e.to_string())? {
                if available > 0 {
                    continue;
                } // Drain the receipt written immediately before exit.
                if terminal && status.success() {
                    return Ok(false);
                }
                if terminal {
                    return Ok(false);
                } // A typed failure already explains this exit.
                return Err(format!(
                    "Native menu helper exited without a terminal receipt ({status})"
                ));
            }
            if closing.is_none() && !terminal {
                while let Ok(command) = commands.try_recv() {
                    match command {
                        Command::Show { .. } | Command::Choose { .. } | Command::Expand { .. } | Command::ChooseNode { .. } if !ready || selected.is_some() || request.mode == Mode::Audit => {
                            return Err("Native menu is not ready for display".into());
                        }
                        Command::Choose { .. } | Command::Expand { .. } | Command::ChooseNode { .. } if request.mode != Mode::Interactive => {
                            return Err("Native menu projection is not enabled".into());
                        }
                        Command::Expand {..} => {deadline=Instant::now()+Duration::from_secs(15);}
                        Command::Show { .. } => {
                            popup_requested = true;
                            deadline = Instant::now() + Duration::from_secs(600);
                        }
                        Command::Choose { .. } | Command::ChooseNode { .. } => {
                            deadline = Instant::now() + Duration::from_secs(600)
                        }
                        Command::Invoke { offset, .. }
                            if selected != Some(offset) || request.mode == Mode::Audit =>
                        {
                            return Err("No matching user-selected command to authorize".into());
                        }
                        _ => {}
                    }
                    let dispatch = matches!(command, Command::Invoke { .. });
                    self.send(Input::Command(command))?;
                    if dispatch {
                        invocation.note_dispatch();
                        deadline = Instant::now() + Duration::from_secs(600);
                    }
                }
            }
            if closing
                .is_some_and(|started: Instant| started.elapsed() >= Duration::from_millis(300))
            {
                if *invocation == InvocationOutcome::NotSent {
                    let _ = work.publish(Event::Closed { token });
                    return Ok(false);
                }
                return Err(
                    "Menu closed after invocation authorization; external outcome is unknown"
                        .into(),
                );
            }
            if Instant::now() >= deadline {
                return Err(if *invocation == InvocationOutcome::MayHaveRun {
                    "Shell invocation timed out; external outcome is unknown"
                } else {
                    "Native Shell menu timed out"
                }
                .into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.writes.take();
        if !stop(&mut self.child) {
            QUARANTINED.store(true, Ordering::Release);
        }
        if let Some(writer) = self.writer.take() {
            let _ = crate::cancel_thread_io(&writer);
            let deadline = Instant::now() + Duration::from_secs(1);
            while !writer.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if writer.is_finished() {
                let _ = writer.join();
            } else {
                QUARANTINED.store(true, Ordering::Release);
            }
        }
    }
}

fn supervise(queue: Receiver<SupervisorRequest>) {
    let mut worker: Option<Worker> = None;
    loop {
        let work = match queue.recv_timeout(IDLE_LIFETIME) {
            Ok(work) => work,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                worker = None;
                let Ok(work) = queue.recv() else { break; };
                work
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let work = match work {
            SupervisorRequest::Open(work) => work,
            SupervisorRequest::Prewarm(executable) => {
                if !helper_slot_busy() && !QUARANTINED.load(Ordering::Acquire)
                    && !worker.as_mut().is_some_and(|worker| worker.accepts(&executable, Mode::Interactive))
                {
                    worker = None;
                    if !QUARANTINED.load(Ordering::Acquire) {
                        worker = Worker::launch(&executable, Mode::Interactive).ok();
                    }
                }
                PREWARM_QUEUED.store(false, Ordering::Release);
                continue;
            }
        };
        let token = work.request.token;
        let mut invocation = InvocationOutcome::NotSent;
        let result = (|| {
            if work.cancel.load(Ordering::Acquire) {
                let _ = work.publish(Event::Closed { token });
                return Ok(false);
            }
            validate_owner(&work.request)?;
            if !worker.as_mut().is_some_and(|worker| worker.accepts(&work.executable, work.request.mode)) {
                worker = None;
                if QUARANTINED.load(Ordering::Acquire) {
                    return Err("Owned helper cleanup was not confirmed; further launches quarantined".into());
                }
                worker = Some(Worker::launch(&work.executable, work.request.mode)?);
            }
            worker.as_mut().unwrap().transact(&work, &mut invocation)
        })();
        if !matches!(result, Ok(true)) || worker.as_ref().is_some_and(|worker| !worker.within_reuse_budget()) {
            worker = None;
        }
        work.pid.store(0, Ordering::Release);
        if let Err(message) = result {
            let _ = work.publish(Event::Failed { token, message, invocation_may_have_started: invocation != InvocationOutcome::NotSent });
        }
        if QUARANTINED.load(Ordering::Acquire) {
            let _ = work.publish(Event::Failed { token,
                message: "Owned helper cleanup was not confirmed; further launches quarantined".into(),
                invocation_may_have_started: invocation != InvocationOutcome::NotSent });
        }
        let stopped = work.stopped.clone();
        let wake = work.wake.clone();
        drop(work);
        let _ = stopped.set(invocation);
        wake();
    }
}
