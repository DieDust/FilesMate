//! A single, local, one-way preview notification. Never connect just to probe.
use std::{
    ffi::c_void,
    fs::OpenOptions,
    io::{self, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn WaitNamedPipeW(name: *const u16, ms: u32) -> i32;
    fn SetNamedPipeHandleState(
        pipe: *mut c_void,
        mode: *const u32,
        max: *const u32,
        timeout: *const u32,
    ) -> i32;
}

pub fn send(name: &str, message: &str) -> io::Result<()> {
    let sid = if name.contains("{sid}") {
        super::direct_recycle::user_sid().ok_or(io::ErrorKind::PermissionDenied)?
    } else {
        ""
    };
    let name = name.replace("{sid}", sid);
    if name.is_empty()
        || name.len() > 235
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        || message.contains(['\r', '\n', '\0'])
        || message.len() > 32768
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let path = format!(r"\\.\pipe\{name}");
    // SECURITY_IDENTIFICATION prevents a server from impersonating the caller.
    let connect = || {
        OpenOptions::new()
            .write(true)
            .security_qos_flags(0x10000)
            .open(&path)
    };
    let mut pipe = match connect() {
        Err(err) if err.raw_os_error() == Some(231) => {
            let wide: Vec<_> = path.encode_utf16().chain(Some(0)).collect();
            if unsafe { WaitNamedPipeW(wide.as_ptr(), 120) } == 0 {
                return Err(io::Error::last_os_error());
            }
            connect()?
        }
        other => other?,
    };
    let mode = 1u32; // PIPE_NOWAIT. A busy peer must not strand the worker.
    if unsafe {
        SetNamedPipeHandleState(
            pipe.as_raw_handle(),
            &mode,
            std::ptr::null(),
            std::ptr::null(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let line = format!("{message}\r\n");
    pipe.write_all(line.as_bytes())
}
