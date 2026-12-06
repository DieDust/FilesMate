//! Fixed executable/argument adapters. User paths never become executable code.
use super::{super::prepare_scoped, known_folder};
use fm_contracts::{Cancel, ExecutionScope, SystemOutcome, SystemRequest};
use std::{
    ffi::OsString,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_System, FOLDERID_Windows};

pub(crate) fn open_registered_namespace(parsing_name: &str) -> Result<(), String> {
    let explorer = known_folder(&FOLDERID_Windows)?.join("explorer.exe");
    // The caller has checked the entire parsing name against a known Windows location.
    Command::new(explorer)
        .raw_arg(format!("/e,/root,{parsing_name}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Directly starts the Windows Explorer executable, regardless of the default manager.
/// A successful CreateProcess is only a submission receipt, not proof of a visible window.
pub fn execute_explorer(
    request: &SystemRequest,
    roots: &[PathBuf],
    cancel: &Cancel,
) -> SystemOutcome {
    execute_explorer_scoped(request,&ExecutionScope::Isolated(roots.to_vec()),cancel)
}
pub fn execute_explorer_scoped(request:&SystemRequest,scope:&ExecutionScope,cancel:&Cancel)->SystemOutcome {
    let run = || -> Result<(), String> {
        let prepared = prepare_scoped(request, scope, cancel)?;
        if prepared.canonical_paths.len() != 1 {
            return Err("Explorer requires one captured target".into());
        }
        let executable = known_folder(&FOLDERID_Windows)?.join("explorer.exe");
        let arguments = explorer_arguments(&prepared.canonical_paths[0], prepared.directories[0])?;
        if cancel.is_cancelled() {
            return Err("Cancelled before Explorer submission".into());
        }
        Command::new(executable)
            .raw_arg(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    };
    match run() {
        Ok(()) => SystemOutcome::Submitted,
        Err(_) if cancel.is_cancelled() => SystemOutcome::Cancelled,
        Err(error) => SystemOutcome::Failed(error),
    }
}

/// Terminal uses the selected directory or the captured file's parent.
/// Windows Terminal receives only "-d ."; the fallback receives no command script.
pub fn execute_terminal(
    request: &SystemRequest,
    roots: &[PathBuf],
    cancel: &Cancel,
) -> SystemOutcome {
    execute_terminal_scoped(request,&ExecutionScope::Isolated(roots.to_vec()),cancel)
}
pub fn execute_terminal_scoped(request:&SystemRequest,scope:&ExecutionScope,cancel:&Cancel)->SystemOutcome {
    let run = || -> Result<(), String> {
        let prepared = prepare_scoped(request, scope, cancel)?;
        if prepared.canonical_paths.len() != 1 {
            return Err("Terminal requires one captured target".into());
        }
        let path = &prepared.canonical_paths[0];
        let directory = if prepared.directories[0] {
            path.as_path()
        } else {
            path.parent()
                .ok_or("Captured file has no parent directory")?
        };
        if cancel.is_cancelled() {
            return Err("Cancelled before terminal submission".into());
        }
        let terminal = known_folder(&FOLDERID_LocalAppData)?
            .join("Microsoft")
            .join("WindowsApps")
            .join("wt.exe");
        let start = Command::new(terminal)
            .args(["-d", "."])
            .current_dir(directory)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if start.is_err() {
            // Recheck cancellation before starting a different executable. A successful
            // first submission never falls back or gets replayed.
            if cancel.is_cancelled() {
                return Err("Cancelled before fallback submission".into());
            }
            let powershell = known_folder(&FOLDERID_System)?
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe");
            Command::new(powershell)
                .args(["-NoLogo", "-NoProfile", "-NoExit"])
                .current_dir(directory)
                .creation_flags(0x00000010)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("Windows Terminal and PowerShell unavailable: {e}"))?;
        }
        Ok(())
    };
    match run() {
        Ok(()) => SystemOutcome::Submitted,
        Err(_) if cancel.is_cancelled() => SystemOutcome::Cancelled,
        Err(error) => SystemOutcome::Failed(error),
    }
}

/// Explorer has its own comma grammar. Quote the path alone, not the switch.
/// Windows file names cannot contain a double quote; retain raw UTF-16 otherwise.
pub fn explorer_arguments(path: &Path, directory: bool) -> Result<OsString, String> {
    if !path.is_absolute() {
        return Err("Explorer target must be absolute".into());
    }
    let path: Vec<u16> = path.as_os_str().encode_wide().collect();
    if path.is_empty() || path.contains(&0) || path.contains(&34) {
        return Err("Invalid Explorer path".into());
    }
    let mut out: Vec<u16> = if directory { "/n," } else { "/select," }
        .encode_utf16()
        .collect();
    out.push(34);
    out.extend_from_slice(&path);
    out.push(34);
    if out.len() >= 32767 {
        return Err("Explorer command line exceeds budget".into());
    }
    Ok(OsString::from_wide(&out))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explorer_quotes_only_the_path_and_keeps_shell_metacharacters_as_data() {
        let target = Path::new(r"E:\private samples\a,b;&'中文.txt");
        assert_eq!(
            explorer_arguments(target, false).unwrap(),
            OsString::from(r#"/select,"E:\private samples\a,b;&'中文.txt""#)
        );
        assert_eq!(
            explorer_arguments(Path::new(r"E:\"), true).unwrap(),
            OsString::from(r#"/n,"E:\""#)
        );
        assert!(explorer_arguments(Path::new("relative.txt"), false).is_err());
        assert!(explorer_arguments(Path::new("E:\\bad\"name"), false).is_err());
    }
    #[test]
    fn explorer_keeps_non_unicode_windows_names() {
        let target = PathBuf::from(OsString::from_wide(&[
            69, 58, 92, 0xd800, 46, 116, 120, 116,
        ]));
        let units: Vec<_> = explorer_arguments(&target, false)
            .unwrap()
            .encode_wide()
            .collect();
        assert!(units.contains(&0xd800));
        assert!(!units.contains(&0xfffd));
    }
}
