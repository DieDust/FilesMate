//! One process-wide helper slot. The supervisor never blocks on pipe reads/writes or GPUI.
use super::{Event, Mode, Request, native::validate_owner, protocol::*};
use std::{
    io::Read,
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command as ProcessCommand, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::JobObjects::*,
    UI::WindowsAndMessaging::AllowSetForegroundWindow,
};
static BUSY: AtomicBool = AtomicBool::new(false);
static QUARANTINED: AtomicBool = AtomicBool::new(false);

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
pub struct Session {
    token: u64,
    mode: Mode,
    tx: SyncSender<Command>,
    rx: Receiver<Event>,
    cancel: Arc<AtomicBool>,
    pid: Arc<AtomicU32>,
    stopped: Arc<AtomicBool>,
}
impl Session {
    pub fn token(&self) -> u64 {
        self.token
    }
    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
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
        unsafe { AllowSetForegroundWindow(pid) }
            .map_err(|e| format!("Foreground grant for native menu helper was denied: {e}"))?;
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
        unsafe {AllowSetForegroundWindow(pid)}.map_err(|e|e.to_string())?;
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
    request.validate()?;
    if request.parent_pid != std::process::id() {
        return Err("Request belongs to a different parent process".into());
    }
    if !executable.is_absolute()
        || executable.file_name().is_none_or(|n| {
            !n.to_string_lossy()
                .eq_ignore_ascii_case("fm-shell-menu-host.exe")
        })
    {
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
    let stopped = Arc::new(AtomicBool::new(false));
    let worker_stopped = stopped.clone();
    let token = request.token;
    let mode = request.mode;
    let worker_cancel = cancel.clone();
    let worker_pid = pid.clone();
    let executable = executable.to_path_buf();
    std::thread::Builder::new()
        .name("fm-shell-supervisor".into())
        .spawn(move || {
            let _slot = slot;
            supervise(
                executable,
                request,
                commands,
                events,
                worker_cancel,
                worker_pid,
            );
            drop(_slot);
            worker_stopped.store(true, Ordering::Release);
        })
        .map_err(|e| e.to_string())?;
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
fn supervise(
    executable: PathBuf,
    request: Request,
    commands: Receiver<Command>,
    events: SyncSender<Event>,
    cancel: Arc<AtomicBool>,
    pid: Arc<AtomicU32>,
) {
    let token = request.token;
    let mut invocation = false;
    let mut child: Option<Child> = None;
    let mut job = None;
    let mut writer = None;
    let result = (|| -> Result<(), String> {
        if cancel.load(Ordering::Acquire) {
            let _ = events.try_send(Event::Closed { token });
            return Ok(());
        }
        validate_owner(&request)?;
        // The executable waits for a framed request before loading any COM extension.
        child = Some(
            ProcessCommand::new(executable)
                .arg("--fm-native-menu-host-v1")
                .creation_flags(0x08000000)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| e.to_string())?,
        );
        let process = child.as_mut().unwrap();
        job = Some(Job::bind(process)?);
        pid.store(process.id(), Ordering::Release);
        let mut input = process.stdin.take().ok_or("Missing helper input")?;
        let mut output = process.stdout.take().ok_or("Missing helper output")?;
        let (writes, write_rx) = mpsc::sync_channel::<Command>(4);
        let (write_errors, error_rx) = mpsc::sync_channel(1);
        let initial = request.clone();
        writer = Some(
            std::thread::Builder::new()
                .name("fm-shell-output".into())
                .spawn(move || {
                    let result = (|| {
                        write_frame(&initial, &mut input, REQUEST_LIMIT)?;
                        while let Ok(command) = write_rx.recv() {
                            write_frame(&command, &mut input, REQUEST_LIMIT)?;
                        }
                        Ok::<(), String>(())
                    })();
                    if let Err(e) = result {
                        let _ = write_errors.try_send(e);
                    }
                })
                .map_err(|e| e.to_string())?,
        );
        let mut buffer = Vec::new();
        let mut deadline = Instant::now() + Duration::from_secs(15);
        let mut closing = None;
        let mut ready = false;
        let mut selected = None;
        let mut terminal = false;
        loop {
            if let Ok(error) = error_rx.try_recv() {
                return Err(format!("Helper input failed: {error}"));
            }
            if (cancel.load(Ordering::Acquire) || validate_owner(&request).is_err())
                && closing.is_none()
            {
                let _ = writes.try_send(Command::Close { token });
                closing = Some(Instant::now());
            }
            if closing.is_none() {
                while let Ok(command) = commands.try_recv() {
                    match command {
                        Command::Show { .. } | Command::Choose { .. } | Command::Expand { .. } | Command::ChooseNode { .. } if !ready || selected.is_some() || request.mode == Mode::Audit => {
                            return Err("Native menu is not ready for display".into());
                        }
                        Command::Choose { .. } | Command::Expand { .. } | Command::ChooseNode { .. } if request.mode != Mode::Interactive => {
                            return Err("Native menu projection is not enabled".into());
                        }
                        Command::Expand {..} => {deadline=Instant::now()+Duration::from_secs(15);}
                        Command::Show { .. } | Command::Choose { .. } | Command::ChooseNode { .. } => {
                            deadline = Instant::now() + Duration::from_secs(600)
                        }
                        Command::Invoke { offset, .. }
                            if selected != Some(offset) || request.mode == Mode::Audit =>
                        {
                            return Err("No matching user-selected command to authorize".into());
                        }
                        Command::Invoke { .. } => {
                            invocation = true;
                            deadline = Instant::now() + Duration::from_secs(600);
                        }
                        _ => {}
                    }
                    writes.try_send(command).map_err(|e| e.to_string())?;
                }
            }
            let mut available = 0;
            let peek = unsafe {
                PeekNamedPipe(
                    output.as_raw_handle(),
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    &mut available,
                    std::ptr::null_mut(),
                )
            };
            if peek != 0 && available > 0 {
                let mut chunk = vec![0; available.min(64 * 1024) as usize];
                let count = output.read(&mut chunk).map_err(|e| e.to_string())?;
                buffer.extend_from_slice(&chunk[..count]);
                if buffer.len() > RESPONSE_LIMIT + 4 {
                    return Err("Helper output exceeds frame budget".into());
                }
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
                        *invocation_may_have_started |= invocation;
                    }
                    match &event {
                        Event::Ready(_) => {
                            ready = true;
                            deadline = Instant::now() + Duration::from_secs(120);
                        }
                        Event::Expanded {..} | Event::ExpansionFailed {..} => {deadline=Instant::now()+Duration::from_secs(120);}
                        Event::Selected { offset, .. } => {
                            selected = Some(*offset);
                            deadline = Instant::now() + Duration::from_secs(30);
                        }
                        Event::InvokeStarted { .. } => invocation = true,
                        Event::Closed { .. } | Event::Submitted { .. } | Event::Failed { .. } => {
                            terminal = true;
                            deadline = Instant::now() + Duration::from_secs(2);
                        }
                    }
                    events
                        .try_send(event)
                        .map_err(|_| "Native menu result queue is full/closed")?;
                }
            }
            if let Some(status) = process.try_wait().map_err(|e| e.to_string())? {
                if available > 0 {
                    continue;
                } // Drain the receipt written immediately before exit.
                if terminal && status.success() {
                    return Ok(());
                }
                if terminal {
                    return Ok(());
                } // A typed failure already explains this exit.
                return Err(format!(
                    "Native menu helper exited without a terminal receipt ({status})"
                ));
            }
            if closing
                .is_some_and(|started: Instant| started.elapsed() >= Duration::from_millis(300))
            {
                if !invocation {
                    let _ = events.try_send(Event::Closed { token });
                    return Ok(());
                }
                return Err(
                    "Menu closed after invocation authorization; external outcome is unknown"
                        .into(),
                );
            }
            if Instant::now() >= deadline {
                return Err(if invocation {
                    "Shell invocation timed out; external outcome is unknown"
                } else {
                    "Native Shell menu timed out"
                }
                .into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    })();
    if let Some(process) = child.as_mut() {
        if !stop(process) {
            QUARANTINED.store(true, Ordering::Release);
        }
    }
    drop(job); // Only our helper is in this job; spawned external applications break away.
    if let Some(writer) = writer {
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
    pid.store(0, Ordering::Release);
    if let Err(message) = result {
        let _ = events.try_send(Event::Failed {
            token,
            message,
            invocation_may_have_started: invocation,
        });
    }
    if QUARANTINED.load(Ordering::Acquire) {
        let _ = events.try_send(Event::Failed {
            token,
            message: "Owned helper cleanup was not confirmed; further launches quarantined".into(),
            invocation_may_have_started: invocation,
        });
    }
}
