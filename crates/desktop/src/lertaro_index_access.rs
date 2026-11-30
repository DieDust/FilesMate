//! Use the demand-only backend that the current Windows account approved once.
use super::{ApprovedProcess, LaunchFailure, Process, elevate, pin, pin_ancestor_directories};
use crate::lertaro_live_driver::transport;
use std::{
    ffi::{OsString, c_void},
    fs::File,
    io::{self, Read, Write},
    os::windows::{ffi::OsStringExt, io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle}, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::{Mutex, atomic::{AtomicBool, Ordering}},
    time::{Duration, Instant},
};

#[path="trusted_index_access.rs"]
mod trusted;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Access { Unknown, Checking, Disabled, NeedsRefresh, Enabled }

#[derive(Clone, Copy)]
enum Change { Enable, Refresh, Disable }

impl Change {
    fn command(self) -> &'static str {
        match self { Self::Enable => "grant", Self::Refresh => "refresh", Self::Disable => "revoke" }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SettingStatus {
    access: Access,
    pending: Option<Change>,
    feedback: Option<&'static str>,
}

impl SettingStatus {
    pub(crate) fn enabled(self) -> bool { self.access == Access::Enabled }
    pub(crate) fn busy(self) -> bool { self.pending.is_some() || self.access == Access::Checking }
    pub(crate) fn feedback(self) -> Option<&'static str> {
        match self.pending {
            Some(Change::Enable) => Some("正在开启…"),
            Some(Change::Refresh) => Some("正在更新索引组件…"),
            Some(Change::Disable) => Some("正在关闭…"),
            None if self.access == Access::Checking => Some("正在检查…"),
            None => self.feedback.or_else(|| (self.access == Access::NeedsRefresh).then_some("索引组件待更新")),
        }
    }
}

static STATE: Mutex<SettingStatus> = Mutex::new(SettingStatus {
    access: Access::Unknown, pending: None, feedback: None,
});
static CHANGED: AtomicBool = AtomicBool::new(false);

#[link(name="kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
    fn QueryFullProcessImageNameW(process: *mut c_void, flags: u32, name: *mut u16, size: *mut u32) -> i32;
}
#[link(name="advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
    fn GetTokenInformation(token: *mut c_void, class: u32, out: *mut u32, size: u32, written: *mut u32) -> i32;
}

fn helper_path() -> Result<PathBuf, LaunchFailure> {
    std::env::current_exe().map(|app| app.with_file_name("FilesMate.IndexAccess.exe"))
        .map_err(|_| unavailable("应用位置不可用"))
}

fn helper() -> Result<(PathBuf, File), LaunchFailure> {
    let path = helper_path()?;
    let verified = pin(&path, trusted::SHA256)?;
    Ok((path, verified))
}

fn unavailable(text: &str) -> LaunchFailure { LaunchFailure::NotStarted(text.into()) }

fn caller() -> Result<(String, String), LaunchFailure> {
    let raw = unsafe { GetCurrentProcess() };
    let creation = transport::creation_time(raw).map_err(|_| unavailable("无法确认当前应用的进程身份"))?;
    Ok((std::process::id().to_string(), creation.to_string()))
}

fn run_helper(operation: &str, fields: &[&str]) -> Result<String, LaunchFailure> {
    let (exit, receipt) = helper_response(operation, fields)?;
    if exit.code() == Some(2) {
        return Err(LaunchFailure::Unknown("Windows 未确认索引后台是否启动".into()));
    }
    if !exit.success() { return Err(unavailable("Windows 自动恢复授权不可用")); }
    Ok(receipt)
}

const BUNDLE_REFRESH_REQUIRED: i32 = 0x0400_F177;

fn helper_response(operation: &str, fields: &[&str]) -> Result<(ExitStatus, String), LaunchFailure> {
    let (path, _pin) = helper()?;
    let mut process = Command::new(path).arg(operation).args(fields)
        .creation_flags(0x08000000).stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped())
        .spawn().map_err(|_| unavailable("Windows 索引授权助手未启动"))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let uncertain = || LaunchFailure::Unknown("Windows 尚未确认索引后台的启动结果".into());
    let exit = loop {
        match process.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = process.kill();
                let _ = process.wait();
                return Err(uncertain());
            }
        }
    };
    if !exit.success() { return Ok((exit, String::new())); }
    let mut bytes = Vec::new();
    process.stdout.take().unwrap().take(65537).read_to_end(&mut bytes).map_err(|_| uncertain())?;
    if bytes.len() > 65536 { return Err(uncertain()); }
    // Paths are sent in UTF-8 by the helper and the caller verifies the peer image on its process handle.
    String::from_utf8(bytes).map(|value| (exit, value.trim_end_matches(['\r', '\n']).to_owned())).map_err(|_| uncertain())
}

pub(crate) fn status() -> SettingStatus { *STATE.lock().unwrap_or_else(|error| error.into_inner()) }
pub(crate) fn take_changed() -> bool { CHANGED.swap(false, Ordering::AcqRel) }

pub(crate) fn check() -> bool {
    {
        let mut state = STATE.lock().unwrap_or_else(|error| error.into_inner());
        if state.access != Access::Unknown || state.busy() { return state.enabled(); }
        state.access = Access::Checking;
    }
    CHANGED.store(true, Ordering::Release);
    let access = match caller().and_then(|(pid, time)| helper_response("status", &[&pid, &time])) {
        Ok((exit, _)) if exit.success() => Access::Enabled,
        Ok((exit, _)) if exit.code() == Some(BUNDLE_REFRESH_REQUIRED) => Access::NeedsRefresh,
        _ => Access::Disabled,
    };
    let mut state = STATE.lock().unwrap_or_else(|error| error.into_inner());
    if state.access == Access::Checking {
        state.access = access;
        CHANGED.store(true, Ordering::Release);
    }
    state.enabled()
}

pub(crate) fn grant(intents: fm_settings::search_preferences::LiveResumeIntents) {
    let action = if status().access == Access::NeedsRefresh { Change::Refresh } else { Change::Enable };
    configure(action, Some(intents));
}

pub(crate) fn refresh_previous_approval(intents: fm_settings::search_preferences::LiveResumeIntents) -> bool {
    if status().access != Access::NeedsRefresh { return false; }
    configure(Change::Refresh, Some(intents));
    true
}

pub(crate) fn revoke() { configure(Change::Disable, None); }

fn configure(action: Change, intents: Option<fm_settings::search_preferences::LiveResumeIntents>) {
    {
        let mut state = STATE.lock().unwrap_or_else(|error| error.into_inner());
        if state.busy() { return; }
        state.pending = Some(action);
        state.feedback = None;
    }
    CHANGED.store(true, Ordering::Release);
    if let Err(error) = std::thread::Builder::new().name("fm-index-authorize".into()).spawn(move || {
        let result = configure_windows(action);
        let enabled = result.is_ok() && !matches!(action, Change::Disable);
        finish_configure(action, result);
        if enabled {
            if let Some(intents) = intents {
                crate::lertaro_startup::queue_authorized_resume(intents);
            }
        }
    }) {
        finish_configure(action, Err(ConfigureError { message: "无法开启设置任务", detail: error.to_string() }));
    }
}

struct ConfigureError { message: &'static str, detail: String }

fn finish_configure(action: Change, result: Result<(), ConfigureError>) {
    let feedback = match result {
        Ok(()) => match action {
            Change::Enable | Change::Refresh => (Some(Access::Enabled), "已开启"),
            Change::Disable => (Some(Access::Disabled), "已关闭"),
        },
        Err(error) => {
            crate::diagnostics::append(crate::diagnostics::Log::Index,
                &format!("自动恢复设置 {} {}", action.command(), error.detail));
            (None, error.message)
        }
    };
    let mut state = STATE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(access) = feedback.0 { state.access = access; }
    state.pending = None;
    state.feedback = Some(feedback.1);
    CHANGED.store(true, Ordering::Release);
}

fn configure_windows(action: Change) -> Result<(), ConfigureError> {
    let component = |error| ConfigureError { message: "索引组件校验失败", detail: format!("{error:?}") };
    let (pid, time) = caller().map_err(|error| ConfigureError {
        message: "无法确认应用身份", detail: format!("{error:?}"),
    })?;
    let path = helper_path().map_err(component)?;
    let task = path.with_file_name(r"companions\lertaro-live\FilesMate.IndexTask.exe");
    let directory = task.parent().ok_or_else(|| component(unavailable("后台目录缺失")))?;
    let mut pins = pin_ancestor_directories(directory).map_err(component)?;
    pins.push(pin(&path, trusted::SHA256).map_err(component)?);
    pins.push(pin(&path.with_extension("exe.config"), trusted::CONFIG_SHA256).map_err(component)?);
    pins.push(pin(&task, trusted::TASK_SHA256).map_err(component)?);
    let child = elevate(&task, &format!("{} {pid} {time}", action.command()), pins)
        .map_err(|error| ConfigureError {
            message: if matches!(error, LaunchFailure::Cancelled) { "已取消" } else { "无法请求 Windows 授权" },
            detail: format!("{error:?}"),
        })?;
    let mut process = Process::Approved(child);
    loop {
        match process.try_wait() {
            Ok(Some(exit)) if exit.success() => break,
            Ok(Some(exit)) => return Err(configure_exit_failure(exit)),
            Err(error) => return Err(ConfigureError { message: "无法读取设置结果", detail: error.to_string() }),
            Ok(None) => std::thread::sleep(Duration::from_millis(80)),
        }
    }
    if !matches!(action, Change::Disable) {
        run_helper("status", &[&pid, &time]).map_err(|error| ConfigureError {
            message: "无法读取已创建的 Windows 任务", detail: format!("{error:?}"),
        })?;
    }
    Ok(())
}

fn configure_exit_failure(exit: ExitStatus) -> ConfigureError {
    let code = exit.code().unwrap_or(0) as u32;
    // The high byte identifies the failed stage in IndexAccess.cs.
    let message = match code >> 24 {
        1 => "无法确认应用身份",
        2 => "当前 Windows 账户缺少管理员权限",
        3 => "无法连接 Windows 任务计划程序",
        4 => "无法准备索引后台组件",
        5 => "无法创建 Windows 任务",
        6 => "Windows 任务校验失败",
        7 => "无法移除 Windows 任务",
        _ => "无法启动索引授权组件",
    };
    ConfigureError { message, detail: format!("exit={code:08X}") }
}

pub(super) fn launch(command: &str, pins: Vec<File>) -> Result<Process, LaunchFailure> {
    let args: Vec<_> = command.split_ascii_whitespace().collect();
    let (pid, time) = caller()?;
    if args.len() != 7 || args[0] != "--live-bootstrap" || args[1] != pid {
        return Err(unavailable("自动恢复后台参数无效"));
    }
    let fields: [&str; 7] = [&pid, &time, args[2], args[3], args[4], args[5], args[6]];
    let path = PathBuf::from(run_helper("launch", &fields)?);
    if !path.is_absolute() || path.file_name().and_then(|name| name.to_str()) != Some("FilesMate.Lertaro.LiveHost.exe") {
        return Err(LaunchFailure::Unknown("自动恢复后台的路径未确认".into()));
    }
    let received = (|| -> io::Result<OwnedHandle> {
        let mut pipe = transport::connect_authorized(&format!("FilesMate-Lertaro-{}", args[5].to_ascii_lowercase()),
            Duration::from_secs(14), |process| verify_peer(process, &path))?;
        pipe.write_all(&[0xAC])?;
        let mut ack = [0u8; 1];
        pipe.read_exact(&mut ack)?;
        if ack != [0xAC] { return Err(io::Error::other("invalid approved resume receipt")); }
        Ok(pipe.into_peer())
    })().map_err(|_| LaunchFailure::Unknown("自动恢复后台未完成身份校验".into()))?;
    let pid = unsafe { super::GetProcessId(received.as_raw_handle()) };
    if pid == 0 { return Err(LaunchFailure::Unknown("自动恢复后台的进程身份未确认".into())); }
    Ok(Process::Approved(ApprovedProcess { handle: received.into_raw_handle(), pid, _pins: pins }))
}

fn verify_peer(process: &OwnedHandle, expected: &Path) -> io::Result<()> {
    let mut name = vec![0u16; 32768];
    let mut length = name.len() as u32;
    let raw = process.as_raw_handle();
    if unsafe { QueryFullProcessImageNameW(raw, 0, name.as_mut_ptr(), &mut length) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let actual = OsString::from_wide(&name[..length as usize]);
    if !actual.to_string_lossy().trim_start_matches(r"\\?\").eq_ignore_ascii_case(&expected.to_string_lossy()) {
        return Err(io::Error::other("approved index image mismatch"));
    }
    let mut token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(raw, 8, &mut token) } == 0 { return Err(io::Error::last_os_error()); }
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let (mut elevated, mut written) = (0u32, 0u32);
    if unsafe { GetTokenInformation(token.as_raw_handle(), 20, &mut elevated, 4, &mut written) } == 0 || written != 4 || elevated == 0 {
        return Err(io::Error::other("approved index token is not elevated"));
    }
    Ok(())
}
