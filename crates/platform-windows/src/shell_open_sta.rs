//! One in-process STA for ordinary default opens. Jobs have private replies;
//! after admission to Shell, a cancelled waiter cannot revoke the native call.
use super::{Apartment, native_in_apartment, prepare_scoped};
use fm_contracts::{Cancel, ExecutionScope, SystemOutcome, SystemRequest};
use std::{
    ffi::c_void,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{Arc, OnceLock, atomic::{AtomicBool, AtomicU8, Ordering}, mpsc},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::HANDLE,
    UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
        PeekMessageW, QS_ALLINPUT, TranslateMessage, WM_QUIT,
    },
};

const QUEUED: u8 = 0;
const STARTED: u8 = 1;
const CANCELLED: u8 = 2;
const WAIT: Duration = Duration::from_millis(15);
const RESPONSE_LIMIT: Duration = Duration::from_secs(600);
static STOPPING: AtomicBool = AtomicBool::new(false);
static STA: OnceLock<Result<Sta, String>> = OnceLock::new();

struct Sta {
    queue: mpsc::SyncSender<Job>,
    wake: Arc<OwnedHandle>,
}
struct Job {
    request: SystemRequest,
    scope: ExecutionScope,
    cancel: Cancel,
    phase: Arc<AtomicU8>,
    reply: mpsc::SyncSender<SystemOutcome>,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateEventW(attributes: *const c_void, manual: i32, set: i32, name: *const u16) -> *mut c_void;
    fn SetEvent(event: *mut c_void) -> i32;
}

fn signal(handle: &OwnedHandle) -> bool {
    unsafe { SetEvent(handle.as_raw_handle()) != 0 }
}

fn worker() -> Result<&'static Sta, String> {
    if STOPPING.load(Ordering::Acquire) {
        return Err("默认打开正在关闭。".into());
    }
    let sta = STA.get_or_init(|| {
        let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        if event.is_null() { return Err(io::Error::last_os_error().to_string()); }
        let wake = Arc::new(unsafe { OwnedHandle::from_raw_handle(event) });
        let event = wake.clone();
        // The real Runtime already bounds command admission. This is a second,
        // local queue limit, including for callers outside that Runtime.
        let (queue, jobs) = mpsc::sync_channel(2);
        std::thread::Builder::new().name("fm-default-open-sta".into())
            .spawn(move || run(jobs, &event)).map_err(|error| error.to_string())?;
        Ok(Sta { queue, wake })
    }).as_ref().map_err(Clone::clone)?;
    if STOPPING.load(Ordering::Acquire) {
        let _ = signal(&sta.wake);
        return Err("默认打开正在关闭。".into());
    }
    Ok(sta)
}

pub(super) fn prewarm() -> Result<(), String> {
    worker().map(|_| ())
}

pub(super) fn shutdown() {
    STOPPING.store(true, Ordering::Release);
    if let Some(Ok(sta)) = STA.get() { let _ = signal(&sta.wake); }
}

fn uncertain() -> SystemOutcome {
    SystemOutcome::Failed("无法确认 Windows 是否已打开此文件。该请求不会自动重发。".into())
}

fn stop_waiting(phase: &AtomicU8) -> SystemOutcome {
    match phase.compare_exchange(QUEUED, CANCELLED, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) | Err(CANCELLED) => SystemOutcome::Cancelled,
        Err(_) => uncertain(),
    }
}

pub(super) fn execute(request: &SystemRequest, scope: &ExecutionScope, cancel: &Cancel) -> SystemOutcome {
    if cancel.is_cancelled() || STOPPING.load(Ordering::Acquire) { return SystemOutcome::Cancelled; }
    let sta = match worker() {
        Ok(sta) => sta,
        Err(error) => return SystemOutcome::Failed(error),
    };
    let (reply, result) = mpsc::sync_channel(1);
    let phase = Arc::new(AtomicU8::new(QUEUED));
    let job = Job { request: request.clone(), scope: scope.clone(), cancel: cancel.clone(), phase: phase.clone(), reply };
    if cancel.is_cancelled() || STOPPING.load(Ordering::Acquire) { return SystemOutcome::Cancelled; }
    if let Err(error) = sta.queue.try_send(job) {
        return match error {
            mpsc::TrySendError::Full(_) => SystemOutcome::Failed("默认打开队列已满，请稍后重试。".into()),
            mpsc::TrySendError::Disconnected(_) => SystemOutcome::Failed("默认打开线程不可用。".into()),
        };
    }
    if !signal(&sta.wake) {
        return match stop_waiting(&phase) {
            SystemOutcome::Cancelled => SystemOutcome::Failed("无法唤醒默认打开线程。".into()),
            result => result,
        };
    }
    let deadline = Instant::now() + RESPONSE_LIMIT;
    loop {
        match result.recv_timeout(WAIT) {
            Ok(outcome) => return outcome,
            Err(mpsc::RecvTimeoutError::Disconnected) => return match stop_waiting(&phase) {
                SystemOutcome::Cancelled => SystemOutcome::Failed("默认打开线程不可用。".into()),
                result => result,
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if cancel.is_cancelled() || STOPPING.load(Ordering::Acquire) || Instant::now() >= deadline {
            // The receiver may stop waiting, but never joins, kills or
            // re-submits a native operation whose admission may have won.
            return stop_waiting(&phase);
        }
    }
}

fn run(jobs: mpsc::Receiver<Job>, wake: &OwnedHandle) {
    if STOPPING.load(Ordering::Acquire) { return; }
    let _apartment = match Apartment::new() { Ok(apartment) => apartment, Err(_) => return };
    let handles = [HANDLE(wake.as_raw_handle())];
    let mut message = MSG::default();
    loop {
        if STOPPING.load(Ordering::Acquire) { return; }
        for _ in 0..64 {
            if !unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() { break; }
            if message.message == WM_QUIT { return; }
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        match jobs.try_recv() {
            Ok(job) => {
                let result = dispatch(&job);
                let _ = job.reply.try_send(result);
            }
            Err(mpsc::TryRecvError::Empty) => {
                // Wait for either a file command or a Windows/COM message.
                let result = unsafe { MsgWaitForMultipleObjectsEx(Some(&handles), u32::MAX, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
                if result.0 == u32::MAX { return; }
            }
            Err(mpsc::TryRecvError::Disconnected) => return,
        }
    }
}

fn dispatch(job: &Job) -> SystemOutcome {
    if job.phase.load(Ordering::Acquire) != QUEUED || job.cancel.is_cancelled() || STOPPING.load(Ordering::Acquire) {
        return SystemOutcome::Cancelled;
    }
    let prepare_timing = fm_contracts::directory_timing::Span::new(
        "shell_default_open_prepare", std::path::Path::new(""),
    );
    let prepared = prepare_scoped(&job.request, &job.scope, &job.cancel);
    drop(prepare_timing);
    let prepared = match prepared {
        Ok(prepared) if !prepared.directories[0] => prepared,
        Ok(_) => return SystemOutcome::Failed("文件类型已经变更，请重新选择。".into()),
        Err(_) if job.cancel.is_cancelled() => return SystemOutcome::Cancelled,
        Err(error) => return SystemOutcome::Failed(error),
    };
    if job.cancel.is_cancelled() || STOPPING.load(Ordering::Acquire)
        || job.phase.compare_exchange(QUEUED, STARTED, Ordering::AcqRel, Ordering::Acquire).is_err()
    {
        return SystemOutcome::Cancelled;
    }
    let _handoff_timing = fm_contracts::directory_timing::Span::new(
        "shell_default_open_handoff", std::path::Path::new(""),
    );
    native_in_apartment(0, &job.request, prepared, &job.cancel)
}
