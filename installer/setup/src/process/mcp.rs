//! A connected client can keep the headless stdio process alive indefinitely.
//! Never send a window close message to an arbitrary client or its console.
use super::{Identity, main_window, same_path, tray_window, verify_file};
use anyhow::Result;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows::{
    Wdk::System::Threading::{NtQueryInformationProcess, ProcessCommandLineInformation},
    Win32::{
        Foundation::{HANDLE, UNICODE_STRING},
        System::Threading::{
            EVENT_MODIFY_STATE, OpenEventW, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
            SetEvent, TerminateProcess,
        },
    },
    core::HSTRING,
};

pub(super) fn signal(entry: &Identity, expected: &str) -> Result<bool> {
    let name = HSTRING::from(format!(
        r"Local\FilesMate.Mcp.Exit.{}.{}",
        entry.pid, entry.started
    ));
    let Ok(event) = (unsafe { OpenEventW(EVENT_MODIFY_STATE, false, &name) }) else {
        return Ok(false);
    };
    let _event = unsafe { OwnedHandle::from_raw_handle(event.0) };
    if !entry.same_user()? {
        return Ok(false);
    }
    verify_file(&entry.path, expected)?;
    unsafe { SetEvent(event)? };
    Ok(true)
}

// The first shipped MCP and first local preview predate the shutdown event.
// Only these exact binaries, in the read-only mode registered by FilesMate,
// can use this compatibility path. Never generalize this to an image name,
// an arbitrary --mcp invocation, a GUI, or a worker with write access.
const LEGACY: [&str; 2] = [
    "41e2a87fd115a3b73680a44767862fc9139f9e2ac4582132f4e504e6ebb0a535",
    "f04e4f17fa3343a064911b1adfdfad35c42679ba3962ca82c59976450e4ee388",
];

fn read_only_command(path: &str, command: &str) -> bool {
    let Some(exe) = command.trim().strip_suffix(" --mcp --read-only") else {
        return false;
    };
    let exe = exe
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(exe);
    exe.eq_ignore_ascii_case(path)
}

fn is_read_only(entry: &Identity) -> bool {
    // Query only the two allowlisted builds. Treat an unsupported API, a
    // truncated result, or any ambiguous command line as an unknown process.
    let mut words = vec![0usize; 8192];
    let size = std::mem::size_of_val(words.as_slice());
    let mut written = 0;
    let status = unsafe {
        NtQueryInformationProcess(
            HANDLE(entry.handle.as_raw_handle()),
            ProcessCommandLineInformation,
            words.as_mut_ptr().cast(),
            size as u32,
            &mut written,
        )
    };
    let header = std::mem::size_of::<UNICODE_STRING>();
    if status.is_err() || !(header..=size).contains(&(written as usize)) {
        return false;
    }
    let s = unsafe { &*words.as_ptr().cast::<UNICODE_STRING>() };
    let base = words.as_ptr() as usize;
    let offset = (s.Buffer.0 as usize).wrapping_sub(base);
    let len = usize::from(s.Length);
    if offset < header
        || offset % 2 != 0
        || len % 2 != 0
        || offset.saturating_add(len) > written as usize
    {
        return false;
    }
    let slice = unsafe {
        std::slice::from_raw_parts(
            words.as_ptr().cast::<u8>().add(offset).cast::<u16>(),
            len / 2,
        )
    };
    matches!((entry.path.to_str(), String::from_utf16(slice)),
        (Some(path), Ok(cmd)) if read_only_command(path, &cmd))
}

pub(super) fn close_legacy_read_only(entry: &Identity, expected: &str) -> Result<bool> {
    if !LEGACY.contains(&expected) || !entry.same_user()? || !is_read_only(entry) {
        return Ok(false);
    }
    verify_file(&entry.path, expected)?;
    let Some(current) = Identity::open(
        entry.pid,
        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
    ) else {
        return Ok(false);
    };
    if current.started != entry.started
        || !same_path(&current.path, &entry.path)
        || !current.same_user()?
        || !is_read_only(&current)
        || tray_window(entry.pid).is_some()
        || main_window(entry.pid).is_some()
    {
        return Ok(false);
    }
    // Old read-only servers block on stdin and expose no exit RPC. The handle
    // just validated is also the one used for this one-time disconnect.
    Ok(unsafe { TerminateProcess(HANDLE(current.handle.as_raw_handle()), 0) }.is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_managed_read_only_arguments_match() {
        let exe = r"C:\Files Mate\filesmate-rust.exe";
        assert!(read_only_command(
            exe,
            &format!("\"{exe}\" --mcp --read-only")
        ));
        assert!(read_only_command(exe, &format!("{exe} --mcp --read-only")));
        for args in [
            "",
            " --mcp",
            " --mcp --read-only 1",
            " --open --mcp --read-only",
            " --mcp --settings-dir x --read-only",
            " --mcp --read-only-other",
        ] {
            assert!(!read_only_command(exe, &format!("\"{exe}\"{args}")));
        }
        assert!(!read_only_command(
            exe,
            r#""C:\other.exe" --mcp --read-only"#
        ));
    }
}
