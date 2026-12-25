//! One process-wide helper slot. The supervisor never blocks on pipe reads/writes or GPUI.
use super::{Event, Mode, Request, native::validate_owner, protocol::*};
use std::{
    io::Read,
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command as ProcessCommand, Stdio},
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
static PREWARM_QUEUED: AtomicBool = AtomicBool::new(false);
static SUPERVISOR: OnceLock<Result<SyncSender<SupervisorRequest>, String>> = OnceLock::new();
static SUPERVISOR_THREAD: OnceLock<std::thread::Thread> = OnceLock::new();
const IDLE_LIFETIME: Duration = Duration::from_secs(4);
const USED_HELPER_IDLE: Duration = Duration::from_secs(12);

fn wake_supervisor() {
    if let Some(thread) = SUPERVISOR_THREAD.get() {
        thread.unpark();
    }
}

// An idle helper has acknowledged Close and dropped all menu/selection leases.
// Only retain the STA for a short second click when memory headroom allows it.
fn idle_budget(used: bool, memory: Option<(usize, u64, u32)>) -> Duration {
    if !used { return IDLE_LIFETIME; }
    match memory {
        Some((private, free, load)) if private <= 64 * 1024 * 1024 && free >= 2 * 1024 * 1024 * 1024 && load < 85 => USED_HELPER_IDLE,
        Some((private, free, load)) if private > 96 * 1024 * 1024 || free < 1024 * 1024 * 1024 || load >= 90 => Duration::ZERO,
        _ => IDLE_LIFETIME,
    }
}
const WORKER_LIFETIME: Duration = Duration::from_secs(45);
const WORKER_INVENTORIES: usize = 16;

pub fn helper_slot_busy() -> bool {
    BUSY.load(Ordering::Acquire)
}

// The Shell pipe is synchronous. One reader owned by the isolated worker
// wakes the supervisor on output without a timer per menu frame. The
// supervisor retains command, deadline and authorization decisions.
type Chunk = Result<Vec<u8>, String>;

fn read_output(mut pipe: impl Read, chunks: SyncSender<Chunk>, supervisor: std::thread::Thread) {
    let mut buf = vec![0u8; 32 * 1024];
    loop {
        let chunk = match pipe.read(&mut buf) {
            Ok(0) => Err("Native menu helper closed its output".to_owned()),
            Ok(n) => Ok(buf[..n].to_vec()),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => Err(e.to_string()),
        };
        let done = chunk.is_err();
        if chunks.send(chunk).is_err() {
            return;
        }
        supervisor.unpark();
        if done {
            break;
        }
    }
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
    // Dispatch, not the later InvokeStarted acknowledgement, is the boundary.
    fn can_abandon_menu(self) -> bool {
        self == Self::NotSent
    }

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
    fn the_pipe_reader_drains_the_last_bytes_before_reporting_exit() {
        let bytes: Vec<_> = (0..90_000).map(|n| (n % 251) as u8).collect();
        let (tx, rx) = mpsc::sync_channel(1);
        let parent = std::thread::current();
        let input = bytes.clone();
        let reader = std::thread::spawn(move || read_output(input.as_slice(), tx, parent));
        let mut output = Vec::new();
        while let Ok(piece) = rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            assert!(!piece.is_empty() && piece.len() <= 32 * 1024);
            output.extend(piece);
        }
        assert_eq!(output, bytes);
        reader.join().unwrap();
        assert!(rx.recv().is_err());
    }

    #[test]
    fn abandoning_a_pending_shell_read_releases_backpressure() {
        let (tx, rx) = mpsc::sync_channel(1);
        let (exit, stopped) = mpsc::channel();
        let parent = std::thread::current();
        let reader = std::thread::spawn(move || {
            read_output(std::io::repeat(0), tx, parent);
            let _ = exit.send(());
        });
        assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap().is_ok());
        drop(rx);
        stopped.recv_timeout(Duration::from_secs(2)).unwrap();
        reader.join().unwrap();
    }

    #[test]
    fn only_a_used_small_helper_keeps_a_longer_idle_budget() {
        let mib = 1024 * 1024;
        let ample = Some((24 * mib, 4096 * mib as u64, 45));
        assert_eq!(idle_budget(false, ample), IDLE_LIFETIME);
        assert_eq!(idle_budget(true, ample), USED_HELPER_IDLE);
        assert_eq!(idle_budget(true, None), IDLE_LIFETIME);
        for (private, free, load) in [(65, 4096, 50), (26, 1536, 55), (26, 4096, 88)] {
            assert_eq!(idle_budget(true, Some((private * mib, free * mib as u64, load))), IDLE_LIFETIME);
        }
        for (private, free, load) in [(97, 4096, 30), (8, 1023, 65), (24, 4096, 90)] {
            assert!(idle_budget(true, Some((private * mib, free * mib as u64, load))).is_zero());
        }
    }

    #[test]
    fn dismissal_and_popup_timeout_stop_at_dispatch_even_before_the_first_receipt() {
        let mut outcome = InvocationOutcome::NotSent;
        assert!(outcome.can_abandon_menu());
        outcome.note_dispatch();
        assert!(!outcome.can_abandon_menu());
        outcome.note_event(&Event::InvokeStarted { token: 1 });
        assert!(!outcome.can_abandon_menu());
        outcome.note_event(&Event::Submitted { token: 1 });
        assert!(!outcome.can_abandon_menu());
    }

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
    fn submit(&self, command: Command) -> Result<(), String> {
        self.tx.try_send(command).map_err(|e| e.to_string())?;
        wake_supervisor();
        Ok(())
    }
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
        self.show_with_paste(x, y, None)
    }
    pub fn show_with_paste(&self, x: i32, y: i32, paste_label: Option<String>) -> Result<(), String> {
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
        self.submit(Command::Show { token: self.token, x, y, paste_label })
    }
    /// A user chose one entry from this exact constructed menu snapshot.
    pub fn choose(&self,index:u32,x:i32,y:i32)->Result<(),String>{
        if self.mode!=Mode::Interactive || index>=128 {return Err("Audit or invalid index cannot select Shell entries".into())}
        let pid=self.pid.load(Ordering::Acquire);if pid==0{return Err("Native helper is not ready".into())}
        if unsafe { AllowSetForegroundWindow(pid) }.is_err() { let _ = unsafe { AllowSetForegroundWindow(u32::MAX) }; }
        self.submit(Command::Choose{token:self.token,index,x,y})
    }
    pub fn expand(&self,node:u32)->Result<(),String>{
        if self.mode!=Mode::Interactive || node>=4224{return Err("Invalid projected expansion".into());}
        self.submit(Command::Expand{token:self.token,node})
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
        self.submit(Command::ChooseNode { token: self.token, node })
    }
    /// Integration calls only after Selected AND a fresh host/context admission.
    pub fn authorize_selected(&self, offset: u32) -> Result<(), String> {
        if self.mode == Mode::Audit {
            return Err("Audit cannot invoke native commands".into());
        }
        self.submit(Command::Invoke { token: self.token, offset })
    }
    pub fn close(&self) {
        if !self.cancel.swap(true, Ordering::AcqRel) { wake_supervisor(); }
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
    if BUSY
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err(super::MENU_BUSY.into());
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

// A user may read a popup for minutes. Only a stalled menu thread, before
// selection/authorization, should expire. Never ping from the UI thread.
struct PopupWatch {
    next: Instant,
    misses: u8,
}

impl PopupWatch {
    const INTERVAL: Duration = Duration::from_millis(320);

    fn new(now: Instant) -> Self {
        Self { next: now + Self::INTERVAL, misses: 0 }
    }

    fn stalled(&mut self, now: Instant, responds: impl FnOnce() -> bool) -> bool {
        if now < self.next { return false; }
        self.next = now + Self::INTERVAL;
        self.misses = if responds() { 0 } else { self.misses.saturating_add(1) };
        self.misses >= 6
    }
}

fn popup_responds(pid: u32) -> bool {
    use windows::Win32::{Foundation::{LPARAM, WPARAM}, UI::WindowsAndMessaging::*};
    let mut after = None;
    // Filter by class only (never ask an extension for its window text).
    // The child handle stays live for the entire transaction.
    while let Ok(window) = unsafe { FindWindowExW(None, after, super::native::OWNER_CLASS, None) } {
        let mut owner = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut owner)); }
        if owner == pid {
            return unsafe {
                SendMessageTimeoutW(window, WM_NULL, WPARAM(0), LPARAM(0),
                    SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT, 32, None).0 != 0
            };
        }
        after = Some(window);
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
    reads: Receiver<Chunk>,
    reader: JoinHandle<()>,
    writes: SyncSender<Input>,
    write_error: Receiver<String>,
    writer: JoinHandle<()>,
}

impl Worker {
    fn launch(executable: &Path, mode: Mode, cleanup: &mut Cleanup) -> Result<Self, String> {
        let mut child = ProcessCommand::new(executable)
            .arg("--fm-native-menu-host-v1")
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn().map_err(|e| e.to_string())?;
        let mut writer = None;
        let pipes = (|| {
            let job = Job::bind(&child)?;
            let mut input = child.stdin.take().ok_or("Missing helper input")?;
            let output = child.stdout.take().ok_or("Missing helper output")?;
            let (writes, receive) = mpsc::sync_channel::<Input>(4);
            let (write_errors, write_error) = mpsc::sync_channel(1);
            let supervisor = std::thread::current();
            writer = Some(std::thread::Builder::new().name("fm-shell-output".into()).spawn(move || {
                while let Ok(message) = receive.recv() {
                    if let Err(error) = write_frame(&message, &mut input, REQUEST_LIMIT) {
                        let _ = write_errors.try_send(error);
                        supervisor.unpark();
                        break;
                    }
                }
            }).map_err(|error| error.to_string())?);
            let supervisor = std::thread::current();
            let (chunks, reads) = mpsc::sync_channel(2);
            let reader = std::thread::Builder::new()
                .name("fm-shell-input".into())
                .spawn(move || read_output(output, chunks, supervisor))
                .map_err(|e| e.to_string())?;
            Ok::<_, String>((job, reads, reader, writes, write_error))
        })();
        match pipes {
            Ok((_job, reads, reader, writes, write_error)) => Ok(Self {
                executable: executable.into(), mode, created: Instant::now(), inventories: 0, child, _job,
                reads, reader, writes, write_error, writer: writer.unwrap(),
            }),
            Err(error) => {
                // The writer may already be running if spawning the reader failed.
                cleanup.retire(child, [writer, None]);
                Err(error)
            }
        }
    }

    fn idle_lifetime(&self) -> Duration {
        use windows::Win32::System::{
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX},
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        };
        let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
        counters.cb = std::mem::size_of_val(&counters) as u32;
        let mut status = MEMORYSTATUSEX::default();
        status.dwLength = std::mem::size_of_val(&status) as u32;
        let sample = unsafe {
            (GlobalMemoryStatusEx(&mut status).is_ok()
                && GetProcessMemoryInfo(HANDLE(self.child.as_raw_handle()),
                    &mut counters as *mut _ as *mut PROCESS_MEMORY_COUNTERS, counters.cb).is_ok())
                .then_some((counters.PrivateUsage, status.ullAvailPhys, status.dwMemoryLoad))
        };
        idle_budget(self.inventories > 0, sample).min(WORKER_LIFETIME.saturating_sub(self.created.elapsed()))
    }

    fn within_reuse_budget(&self) -> bool {
        self.created.elapsed() < WORKER_LIFETIME && self.inventories < WORKER_INVENTORIES
    }

    fn accepts(&mut self, executable: &Path, mode: Mode) -> bool {
        self.mode.can_reuse_worker() && self.mode == mode && self.executable == executable
            && self.within_reuse_budget() && matches!(self.child.try_wait(), Ok(None))
    }

    fn send(&self, input: Input) -> Result<(), String> {
        self.writes.try_send(input).map_err(|e| e.to_string())
    }

    fn transact(&mut self, work: &Work, invocation: &mut InvocationOutcome) -> Result<bool, String> {
        let Work { request, commands, cancel, pid, .. } = work;
        let token = request.token;
        pid.store(self.child.id(), Ordering::Release);
        self.send(Input::Open(request.clone()))?;
        self.inventories += 1;
        let reads = &self.reads;
        let mut exit_seen = None;
        let mut buffer = Vec::new();
        let mut deadline = Instant::now() + Duration::from_secs(15);
        let assembly_deadline = deadline;
        let mut closing = None;
        let mut ready = false;
        let mut classic_only = false;
        let mut package_preview: Option<(Snapshot, Vec<PackageBranch>)> = None;
        let mut selected = None;
        let mut terminal = false;
        let mut popup_requested = false;
        let mut choosing = false;
        let mut popup_watch = None;
        loop {
            if let Ok(error) = self.write_error.try_recv() {
                return Err(format!("Helper input failed: {error}"));
            }
            // Once Invoke is on the pipe the verb owns its lifetime. Dismissing
            // the menu or losing its panel must not cut a write short.
            if invocation.can_abandon_menu() && closing.is_none()
                && (cancel.load(Ordering::Acquire) || validate_owner(request).is_err())
            {
                // A query still inside third-party discovery cannot process Close.
                // No user verb has been admitted, so release the isolated worker slot now.
                if (!ready || package_preview.is_some()) && !popup_requested && !choosing {
                    let _ = work.publish(Event::Closed { token });
                    return Ok(false);
                }
                self.send(Input::Command(Command::Close { token }))?;
                closing = Some(Instant::now());
            }
            let chunk = match reads.try_recv() {
                Ok(Ok(bytes)) => Some(bytes),
                Err(mpsc::TryRecvError::Empty) => None,
                _ if terminal => return Ok(false),
                Ok(Err(message)) => return Err(message),
                Err(mpsc::TryRecvError::Disconnected) => return Err("Shell output reader stopped".into()),
            };
            let received = chunk.is_some();
            if let Some(chunk) = chunk {
                buffer.extend_from_slice(&chunk);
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
                    let after_preview = package_preview.is_some();
                    if let Event::ClassicReady(live) | Event::Ready(live) = &event
                        && let Some((first, _)) = package_preview.take()
                        && !live.binds_package_preview(&first)
                    {
                        return Err("Unverified extension preview".into());
                    }
                    if package_preview.is_some() && !matches!(event, Event::PackagedReady(..) | Event::Closed {..} | Event::Failed {..}) {
                        return Err("Expected a verified extension inventory".into());
                    }
                    match &event {
                        Event::PackagedReady(snapshot, branches)
                            if (!ready || after_preview) && request.mode == Mode::Interactive
                                && request.target == super::Target::Items =>
                        {
                            if let Some((old, groups)) = &package_preview
                                && (snapshot.items.len() <= old.items.len()
                                    || !snapshot.items.starts_with(&old.items)
                                    || !branches.starts_with(groups)
                                    || branches[groups.len()..].iter().any(|b| (b.root as usize) < old.items.len()))
                            {
                                return Err("Extension preview changed".into());
                            }
                            package_preview = Some((snapshot.clone(), branches.clone()));
                            ready = true;
                            classic_only = true;
                        }
                        Event::ClassicReady(_) if (!ready || after_preview) && request.mode == Mode::Interactive => {
                            classic_only = true;
                            ready = true;
                            if !choosing && !popup_requested {
                                deadline = Instant::now() + Duration::from_secs(120);
                            }
                        }
                        Event::Ready(_) if !ready => {
                            ready = true;
                            deadline = Instant::now() + Duration::from_secs(120);
                        }
                        Event::Ready(_) if classic_only && selected.is_none() => {
                            classic_only = false;
                            if after_preview && !choosing && !popup_requested {
                                deadline = Instant::now() + Duration::from_secs(120);
                            }
                        }
                        Event::PackagedReady(..) | Event::ClassicReady(_) | Event::Ready(_) => return Err("Unexpected inventory response".into()),
                        Event::Expanded {..} | Event::ExpansionFailed {..} => {
                            if !choosing && !popup_requested {
                                deadline = Instant::now() + Duration::from_secs(120);
                            }
                        }
                        Event::HostSelected { .. } => {
                            popup_watch = None;
                            if !popup_requested || selected.is_some() {
                                return Err("Unexpected native host action".into());
                            }
                            // This worker may only be dismissed, never authorized.
                            ready = false;
                            deadline = Instant::now() + Duration::from_secs(30);
                        }
                        Event::Selected { offset, .. } => {
                            popup_watch = None;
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
                    if closed && request.can_reuse_worker() {
                        // The receipt comes after the old menu and its identity leases are gone.
                        let _ = work.publish(event);
                        let normal_close = closing.is_some()
                            || (request.mode == Mode::PopupOnly && popup_requested);
                        return Ok(normal_close && ready && !classic_only && *invocation == InvocationOutcome::NotSent
                            && selected.is_none() && buffer.is_empty());
                    }
                    // The controller can disappear after authorizing a verb.
                    // Still drain its terminal receipt even without a listener.
                    if work.publish(event).is_err() && invocation.can_abandon_menu() {
                        return Err("Native menu result queue is full/closed".into());
                    }
                }
            }
            if let Some(status) = self.child.try_wait().map_err(|e| e.to_string())? {
                if received {
                    continue;
                } // Drain the receipt written immediately before exit.
                if terminal {
                    return Ok(false);
                } // A typed failure already explains this exit.
                // The last receipt can still be passing through the reader.
                // Never send a command after observing process exit.
                let exit = *exit_seen.get_or_insert_with(Instant::now);
                if exit.elapsed() < Duration::from_millis(250) {
                    std::thread::park_timeout(Duration::from_millis(20));
                    continue;
                }
                return Err(format!(
                    "Native menu helper exited without a terminal receipt ({status})"
                ));
            }
            if closing.is_none() && !terminal && invocation.can_abandon_menu() {
                while let Ok(command) = commands.try_recv() {
                    match command {
                        Command::Show { .. } | Command::Choose { .. } | Command::Expand { .. } | Command::ChooseNode { .. } if !ready || selected.is_some() || request.mode == Mode::Audit => {
                            return Err("Native menu is not ready for display".into());
                        }
                        Command::Choose { .. } | Command::Expand { .. } | Command::ChooseNode { .. } if request.mode != Mode::Interactive => {
                            return Err("Native menu projection is not enabled".into());
                        }
                        Command::Expand {..} => {
                            deadline = Instant::now() + Duration::from_secs(15);
                        }
                        Command::Show { .. } => {
                            popup_requested = true;
                            popup_watch = Some(PopupWatch::new(Instant::now()));
                            deadline = Instant::now() + Duration::from_secs(600);
                        }
                        Command::Choose { .. } => {
                            choosing = true;
                            popup_watch = Some(PopupWatch::new(Instant::now()));
                            deadline = Instant::now() + Duration::from_secs(600)
                        }
                        Command::ChooseNode { .. } => {
                            // Projected leaves have no popup or user think time.
                            choosing = true;
                            deadline = Instant::now() + Duration::from_secs(3);
                        }
                        Command::Invoke { offset, .. }
                            if selected != Some(offset) || request.mode == Mode::Audit =>
                        {
                            return Err("No matching user-selected command to authorize".into());
                        }
                        _ => {}
                    }
                    // Presentation does not grant a slower handler extra time to
                    // finish constructing its real menu or grant early authority.
                    if package_preview.is_some() {
                        deadline = deadline.min(assembly_deadline);
                    }
                    let dispatch = matches!(command, Command::Invoke { .. });
                    self.send(Input::Command(command))?;
                    if dispatch {
                        invocation.note_dispatch();
                        deadline = Instant::now() + Duration::from_secs(600);
                        break;
                    }
                }
            }
            if invocation.can_abandon_menu() && closing
                .is_some_and(|started: Instant| started.elapsed() >= Duration::from_millis(300))
            {
                let _ = work.publish(Event::Closed { token });
                return Ok(false);
            }
            if closing.is_none() && !terminal && invocation.can_abandon_menu()
                && popup_watch.as_mut().is_some_and(|watch|
                    watch.stalled(Instant::now(), || popup_responds(self.child.id())))
            {
                return Err(super::MENU_TIMEOUT.into());
            }
            if Instant::now() >= deadline {
                return Err(if *invocation == InvocationOutcome::MayHaveRun {
                    "Shell invocation timed out; external outcome is unknown"
                } else {
                    super::MENU_TIMEOUT
                }
                .into());
            }
            if !received {
                // Pipe activity, commands and cancellation wake us directly.
                // Limit the watchdog to ownership/exit and timeout checks.
                let watchdog = if closing.is_some() || terminal { 20 } else { 80 };
                std::thread::park_timeout(deadline.saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(watchdog)));
            }
        }
    }
}

// A missed deadline does not mean the process or its pipe threads are still
// alive on the next click. Keep the exact handles on the supervisor, never a
// PID or a permanent process-wide failure flag.
#[derive(Default)]
struct Cleanup {
    child: Option<Child>,
    threads: [Option<JoinHandle<()>>; 2],
}

impl Cleanup {
    fn retire(&mut self, mut child: Child, threads: [Option<JoinHandle<()>>; 2]) {
        debug_assert!(self.child.is_none() && self.threads.iter().all(Option::is_none));
        if !matches!(child.try_wait(), Ok(Some(_))) {
            let _ = child.kill();
            self.child = Some(child);
        }
        self.threads = threads;
        for thread in self.threads.iter().flatten() {
            let _ = crate::cancel_thread_io(thread);
        }
        // Share one short grace period. Late exits remain fenced by their
        // handles and are rechecked on the next request.
        let deadline = Instant::now() + Duration::from_millis(120);
        while !self.try_finish() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn try_finish(&mut self) -> bool {
        if let Some(child) = &mut self.child
            && matches!(child.try_wait(), Ok(Some(_)))
        {
            self.child = None;
        }
        for thread in &mut self.threads {
            if let Some(done) = thread.take_if(|t| t.is_finished()) {
                let _ = done.join();
            }
        }
        self.child.is_none() && self.threads.iter().all(Option::is_none)
    }

    fn confirm(&mut self) -> Result<(), String> {
        if self.try_finish() { Ok(()) } else { Err(super::CLEANUP_PENDING.into()) }
    }
}

#[derive(Default)]
struct WorkerSlot {
    active: Option<Worker>,
    cleanup: Cleanup,
}

impl WorkerSlot {
    fn retire(&mut self) {
        if let Some(worker) = self.active.take() {
            drop(worker.reads);
            drop(worker.writes);
            self.cleanup.retire(worker.child, [Some(worker.writer), Some(worker.reader)]);
        }
    }

    // All launches, including prewarm and changes of mode, pass through this
    // check. Never retry a previous menu command or overlap two helpers.
    fn acquire(&mut self, executable: &Path, mode: Mode) -> Result<&mut Worker, String> {
        if !self.active.as_mut().is_some_and(|worker| worker.accepts(executable, mode)) {
            self.retire();
            self.cleanup.confirm()?;
            self.active = Some(Worker::launch(executable, mode, &mut self.cleanup)?);
        }
        Ok(self.active.as_mut().unwrap())
    }
}

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        self.retire();
    }
}

#[cfg(test)]
mod cleanup_tests {
    use super::*;

    #[test]
    fn popup_watch_checks_responsiveness_not_how_long_the_menu_has_been_open() {
        let now = Instant::now();
        let mut watch = PopupWatch::new(now);
        assert!(!watch.stalled(now, || panic!("no probe on open")));
        for i in 1..=300 {
            assert!(!watch.stalled(now + PopupWatch::INTERVAL * i, || i % 6 == 0));
        }
        // The system sleeping or the supervisor being descheduled isn't a hang.
        let later = now + Duration::from_secs(500);
        for i in 0..5 {
            assert!(!watch.stalled(later + PopupWatch::INTERVAL * i, || false));
        }
        assert!(watch.stalled(later + PopupWatch::INTERVAL * 5, || false));
    }

    fn release_thread(tx: mpsc::Sender<()>, thread: &JoinHandle<()>) {
        tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while !thread.is_finished() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
    }

    #[test]
    fn late_pipe_threads_block_each_mode_only_until_both_have_exited() {
        let mut slot = WorkerSlot::default();
        let (writer, wait_writer) = mpsc::channel();
        let (reader, wait_reader) = mpsc::channel();
        slot.cleanup.threads = [
            Some(std::thread::spawn(move || { let _ = wait_writer.recv(); })),
            Some(std::thread::spawn(move || { let _ = wait_reader.recv(); })),
        ];
        let missing = Path::new("");
        for mode in [Mode::Interactive, Mode::PopupOnly, Mode::Audit] {
            assert_eq!(slot.acquire(missing, mode).err().as_deref(), Some(super::super::CLEANUP_PENDING));
        }
        release_thread(writer, slot.cleanup.threads[0].as_ref().unwrap());
        assert!(!slot.cleanup.try_finish());
        assert!(slot.cleanup.threads[0].is_none());
        assert_eq!(slot.acquire(missing, Mode::PopupOnly).err().as_deref(), Some(super::super::CLEANUP_PENDING));
        release_thread(reader, slot.cleanup.threads[1].as_ref().unwrap());
        assert!(slot.cleanup.confirm().is_ok());
        assert!(slot.cleanup.threads.iter().all(Option::is_none));
        assert!(slot.cleanup.try_finish());
    }
}

fn supervise(queue: Receiver<SupervisorRequest>) {
    let _ = SUPERVISOR_THREAD.set(std::thread::current());
    let mut slot = WorkerSlot::default();
    loop {
        let idle = slot.active.as_ref().map_or(IDLE_LIFETIME, Worker::idle_lifetime);
        let work = match queue.recv_timeout(idle) {
            Ok(work) => work,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                slot.retire();
                let Ok(work) = queue.recv() else { break; };
                work
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let work = match work {
            SupervisorRequest::Open(work) => work,
            SupervisorRequest::Prewarm(executable) => {
                if !helper_slot_busy() {
                    let _ = slot.acquire(&executable, Mode::Interactive);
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
            slot.acquire(&work.executable, work.request.mode)?.transact(&work, &mut invocation)
        })();
        if !matches!(result, Ok(true)) || slot.active.as_ref().is_some_and(|worker| !worker.within_reuse_budget()) {
            slot.retire();
        }
        work.pid.store(0, Ordering::Release);
        // Preserve the original failure, and don't release a pending host
        // action (e.g. paste) as a clean Close if shutdown is unconfirmed.
        if let Err(message) = result.and_then(|_| slot.cleanup.confirm()) {
            let _ = work.publish(Event::Failed { token, message, invocation_may_have_started: invocation != InvocationOutcome::NotSent });
        }
        let stopped = work.stopped.clone();
        let wake = work.wake.clone();
        drop(work);
        let _ = stopped.set(invocation);
        wake();
    }
}
