//! A bounded, one-shot native chooser helper. No association registration flags.
//! The desktop must register run_open_with_helper_if_requested before GUI startup.
//! Until that hook is integrated, the existing execute() compatibility gate stays in place.
use super::super::{Apartment, native_result, prepare_scoped};
use fm_contracts::*;
use std::{
    ffi::OsString,
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use windows::{
    Win32::UI::Shell::{OAIF_EXEC, OAIF_HIDE_REGISTRATION, OPENASINFO, SHOpenWithDialog},
    core::PCWSTR,
};

pub const HELPER_FLAG: &str = "--fm-shell-open-with-helper";
static HELPER_REGISTERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static HELPER_QUARANTINED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
const HELPER_TIMEOUT: Duration = Duration::from_secs(600);
const INVALID_INPUT: i32 = 125;
const PREPARATION_FAILED: i32 = 126;
const NATIVE_FAILED: i32 = 127;

pub fn execute_open_with(
    _owner: isize,
    request: &SystemRequest,
    roots: &[PathBuf],
    cancel: &Cancel,
) -> SystemOutcome {
    execute_open_with_scoped(_owner,request,&ExecutionScope::Isolated(roots.to_vec()),cancel)
}
pub fn execute_open_with_scoped(_owner:isize,request:&SystemRequest,scope:&ExecutionScope,cancel:&Cancel)->SystemOutcome {
    if !HELPER_REGISTERED.load(std::sync::atomic::Ordering::Acquire) {
        return SystemOutcome::Failed("OpenWith helper startup hook is not registered".into());
    }
    if HELPER_QUARANTINED.load(std::sync::atomic::Ordering::Acquire) {
        return SystemOutcome::Failed(
            "Prior OpenWith helper exit is unconfirmed; further launches are paused".into(),
        );
    }
    if request.command != SystemCommand::OpenWith {
        return SystemOutcome::Failed("OpenWith adapter received a different command".into());
    }
    let prepared = match prepare_scoped(request, scope, cancel) {
        Ok(value) => value,
        Err(_) if cancel.is_cancelled() => return SystemOutcome::Cancelled,
        Err(error) => return SystemOutcome::Failed(error),
    };
    if prepared.directories[0] {
        return SystemOutcome::Failed("打开方式仅支持文件".into());
    }
    if cancel.is_cancelled() {
        return SystemOutcome::Cancelled;
    }
    let executable = match std::env::current_exe() {
        Ok(value) => value,
        Err(error) => return SystemOutcome::Failed(error.to_string()),
    };
    let arguments = match helper_arguments_scoped(request, scope) {
        Ok(value) => value,
        Err(error) => return SystemOutcome::Failed(error),
    };
    let child = Command::new(executable)
        .args(arguments)
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match child {
        Ok(value) => value,
        Err(error) => return SystemOutcome::Failed(error.to_string()),
    };
    let deadline = Instant::now() + HELPER_TIMEOUT;
    let outcome = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                break match status.code() {
                    Some(0) => SystemOutcome::Submitted,
                    Some(2) => SystemOutcome::Cancelled,
                    Some(INVALID_INPUT) => SystemOutcome::Failed("打开方式助手参数无效".into()),
                    Some(PREPARATION_FAILED) => {
                        SystemOutcome::Failed("打开方式目标核验失败，请重新选择".into())
                    }
                    _ => SystemOutcome::Failed("Windows 原生打开方式失败，未确认应用打开".into()),
                };
            }
            Ok(None) => {}
            Err(error) => {
                stop_helper(&mut child);
                break SystemOutcome::Failed(format!(
                    "打开方式助手状态未确认：{error}；不会自动重试"
                ));
            }
        }
        if cancel.is_cancelled() || Instant::now() >= deadline {
            // Only our exact child is stopped, never an OS broker or chosen application.
            // Native activation may already have happened: do not report a safe cancellation.
            stop_helper(&mut child);
            break SystemOutcome::Failed("打开方式已停止等待，系统结果未确认；不会自动重试".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    drop(prepared);
    outcome
}

fn stop_helper(child: &mut std::process::Child) {
    if child.kill().is_err() {
        HELPER_QUARANTINED.store(true, std::sync::atomic::Ordering::Release);
        return;
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => break,
        }
    }
    // Keep further launches paused if the exact owned helper could not be reaped.
    HELPER_QUARANTINED.store(true, std::sync::atomic::Ordering::Release);
}

#[cfg(test)]
fn helper_arguments(request:&SystemRequest,roots:&[PathBuf])->Result<Vec<OsString>,String> {
    helper_arguments_scoped(request,&ExecutionScope::Isolated(roots.to_vec()))
}
fn helper_arguments_scoped(request: &SystemRequest, scope: &ExecutionScope) -> Result<Vec<OsString>, String> {
    request.validate()?;
    if request.command != SystemCommand::OpenWith {
        return Err("Invalid OpenWith helper request".into());
    }
    let source = &request.files[0];
    let mut arguments = vec![
        OsString::from(HELPER_FLAG),
        request.id.to_string().into(),
        request.session.to_string().into(),
        source.id.volume.to_string().into(),
        source.id.object.to_string().into(),
        source.path.as_os_str().to_owned(),
    ];
    super::super::handoff::append_scope(&mut arguments,scope)?;
    // Conservative bound includes escaping, executable name and separators.
    let units: usize = arguments
        .iter()
        .map(|s| s.encode_wide().count().saturating_mul(2) + 3)
        .sum();
    if units > 30000 || arguments.iter().any(|s| s.encode_wide().any(|v| v == 0)) {
        return Err("OpenWith helper command line exceeds budget".into());
    }
    Ok(arguments)
}

/// Returns None for normal startup; helpers return an exit receipt without starting GPUI.
/// The helper transport carries the captured FileId and paths, never executable fragments.
pub fn run_open_with_helper_if_requested() -> Option<i32> {
    HELPER_REGISTERED.store(true, std::sync::atomic::Ordering::Release);
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if arguments.first().is_none_or(|v| v != HELPER_FLAG) {
        return None;
    }
    Some(run_helper(&arguments))
}
fn run_helper(arguments: &[OsString]) -> i32 {
    let parsed = || -> Result<(SystemRequest, ExecutionScope), ()> {
        if arguments.len() < 7 || arguments.len() > 23 {
            return Err(());
        }
        let number = |index: usize| {
            arguments[index]
                .to_str()
                .ok_or(())?
                .parse::<u64>()
                .map_err(|_| ())
        };
        let request = SystemRequest {
            schema: SYSTEM_COMMAND_SCHEMA,
            id: number(1)?,
            session: number(2)?,
            // Origin is retained by the parent's actual SystemReport. This transport
            // does not emit a second application report.
            origin: CommandOrigin::Menu,
            command: SystemCommand::OpenWith,
            files: vec![LocatedFile {
                id: FileId {
                    volume: number(3)?,
                    object: number(4)?,
                },
                path: PathBuf::from(&arguments[5]),
            }],
        };
        request.validate().map_err(|_| ())?;
        let scope = super::super::handoff::parse_scope(&arguments[6..]).map_err(|_|())?;
        Ok((request, scope))
    };
    let (request, scope) = match parsed() {
        Ok(value) => value,
        Err(()) => return INVALID_INPUT,
    };
    let cancel = Cancel::default();
    let prepared = match prepare_scoped(&request, &scope, &cancel) {
        Ok(value) if !value.directories[0] => value,
        _ => return PREPARATION_FAILED,
    };
    let _apartment = match Apartment::new() {
        Ok(value) => value,
        Err(_) => return NATIVE_FAILED,
    };
    let info = OPENASINFO {
        pcszFile: PCWSTR(prepared.paths[0].as_ptr()),
        pcszClass: PCWSTR::null(),
        oaifInFlags: OAIF_EXEC | OAIF_HIDE_REGISTRATION,
    };
    // Independent helper STA has no cross-thread/cross-process modal owner.
    match native_result(unsafe { SHOpenWithDialog(None, &info) }) {
        SystemOutcome::Submitted => 0,
        SystemOutcome::Cancelled => 2,
        _ => NATIVE_FAILED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn helper_transport_preserves_identity_and_non_unicode_paths() {
        use std::os::windows::ffi::OsStringExt;
        let path = PathBuf::from(OsString::from_wide(&[
            69, 58, 92, 0xd800, 46, 116, 120, 116,
        ]));
        let request = SystemRequest {
            schema: SYSTEM_COMMAND_SCHEMA,
            id: 4,
            session: 7,
            origin: CommandOrigin::Search,
            command: SystemCommand::OpenWith,
            files: vec![LocatedFile {
                id: FileId {
                    volume: 9,
                    object: 11,
                },
                path: path.clone(),
            }],
        };
        let args = helper_arguments(&request, &[PathBuf::from(r"E:\private")]).unwrap();
        assert_eq!(args[3], "9");
        assert_eq!(args[4], "11");
        assert_eq!(PathBuf::from(&args[5]), path);
        assert!(helper_arguments(&request, &[]).is_err());
        assert_eq!(run_helper(&args[..6]), INVALID_INPUT);
    }
}
