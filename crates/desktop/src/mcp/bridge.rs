//! Profile-bound, same-user / same-session / same-executable Named Pipe bridge
//! between `filesmate-rust.exe --mcp` and a live FilesMate desktop window.
//!
//! When FilesMate GUI is running and the user permits the local MCP bridge,
//! External MCP clients can read live workspace state and hand off visual actions
//! (open folder / split pane / reveal file / space analyzer / preview / collection).
//! When GUI is not running, the client returns `Ok(None)` cleanly so headless
//! MCP tools continue working without interruption.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::c_void,
    io,
    path::{Path, PathBuf},
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub(crate) const MCP_BRIDGE_ENABLED_KEY: &str = "mcp_ui_bridge";
const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);
const SERVER_POLL_MS: u64 = 120;

pub(crate) fn bridge_enabled_in_prefs(prefs: &fm_settings::Preferences) -> bool {
    prefs
        .extensions
        .get(MCP_BRIDGE_ENABLED_KEY)
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(crate) enum BridgeRequest {
    Review{request:super::policy::Review},
    ReviewCheck{id:String,commit:bool,abandon:bool},
    WorkspaceStatus,
    OpenFolder { path: String, split: bool },
    RevealFile { path: String },
    AnalyzeSpace { path: String },
    PreviewFile { path: String },
    CollectionList,
    CollectionAdd { paths: Vec<String>, open_drawer: bool },
    CollectionRemove { paths: Vec<String> },
    CollectionClear,
    BookmarksList,
    TagsChanged,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct BridgeResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl BridgeResponse {
    pub fn ok(data: serde_json::Value) -> Self {
        Self {
            ok: true,
            data: Some(data),
            error: None,
        }
    }
    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            data: None,
            error: Some(message.into()),
        }
    }
}

pub(crate) struct PendingBridgeCall {
    pub request: BridgeRequest,
    reply: mpsc::SyncSender<BridgeResponse>,
    deadline: Instant,
}

impl PendingBridgeCall {
    pub fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }
    pub fn respond(self, response: BridgeResponse) {
        let _ = self.reply.try_send(response);
    }
}

pub(crate) struct BridgeServer {
    requests: Mutex<mpsc::Receiver<PendingBridgeCall>>,
    stop: Arc<AtomicBool>,
    enabled: Arc<AtomicBool>,
    pipe_name: String,
    thread: Option<thread::JoinHandle<()>>,
}

impl BridgeServer {
    pub fn start(settings_dir: &Path, data_dir: &Path, enabled: bool) -> io::Result<Self> {
        let peer = Peer::current()?;
        let pipe_name = pipe_path(settings_dir, data_dir, &peer);
        let wide_name: Vec<u16> = pipe_name.encode_utf16().chain(Some(0)).collect();
        let security = SecurityDescriptor::for_sid(&peer.sid)?;
        // Verify we can reserve the pipe on startup before returning success.
        let initial = create_pipe_instance(&wide_name, &security, true)?;
        let (tx, rx) = mpsc::sync_channel(8);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let enabled_flag = Arc::new(AtomicBool::new(enabled));
        let enabled_worker = enabled_flag.clone();
        let thread = thread::Builder::new()
            .name("filesmate-mcp-bridge".into())
            .spawn(move || {
                serve_loop(
                    wide_name,
                    security,
                    initial,
                    peer,
                    tx,
                    stop_flag,
                    enabled_worker,
                )
            })?;
        Ok(Self {
            requests: Mutex::new(rx),
            stop,
            enabled: enabled_flag,
            pipe_name,
            thread: Some(thread),
        })
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);
    }

    pub fn take_call(&self) -> Option<PendingBridgeCall> {
        self.requests.lock().ok()?.try_recv().ok()
    }

    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }
}

impl Drop for BridgeServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Nudge blocking ConnectNamedPipe by briefly poking our own pipe if needed.
        let wide: Vec<u16> = self.pipe_name.encode_utf16().chain(Some(0)).collect();
        unsafe {
            let h = CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                ptr::null_mut(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            );
            if h != INVALID_HANDLE_VALUE {
                CloseHandle(h);
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Sends one authenticated request to a live FilesMate window bound to `(settings_dir, data_dir)`.
/// Returns `Ok(None)` when no live GUI instance is listening for that profile.
pub(crate) fn send(
    settings_dir: &Path,
    data_dir: &Path,
    request: &BridgeRequest,
) -> io::Result<Option<BridgeResponse>> {
    let peer = Peer::current()?;
    let name = pipe_path(settings_dir, data_dir, &peer);
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let deadline = Instant::now() + CLIENT_TIMEOUT;
    let pipe = loop {
        let h = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                ptr::null_mut(),
                OPEN_EXISTING,
                SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                ptr::null_mut(),
            )
        };
        if h != INVALID_HANDLE_VALUE {
            break Handle(h);
        }
        let err = io::Error::last_os_error();
        match err.raw_os_error() {
            Some(2) => return Ok(None), // ERROR_FILE_NOT_FOUND -> GUI not running
            Some(231) if Instant::now() < deadline => {
                // ERROR_PIPE_BUSY
                thread::sleep(Duration::from_millis(25));
                continue;
            }
            Some(231) => return Err(io::Error::new(io::ErrorKind::TimedOut, "FilesMate UI bridge busy")),
            _ => return Err(err),
        }
    };

    let mut server_pid = 0u32;
    if unsafe { GetNamedPipeServerProcessId(pipe.0, &mut server_pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    peer.verify(server_pid)?;
    unsafe {
        AllowSetForegroundWindow(server_pid);
    }

    let payload = serde_json::to_vec(request).map_err(io::Error::other)?;
    write_frame(pipe.0, &payload)?;
    let reply_bytes = read_frame(pipe.0)?;
    let response: BridgeResponse = serde_json::from_slice(&reply_bytes).map_err(io::Error::other)?;
    Ok(Some(response))
}

fn pipe_path(settings_dir: &Path, data_dir: &Path, peer: &Peer) -> String {
    let mut h = Sha256::new();
    h.update(b"filesmate-mcp-bridge-v1\0");
    h.update(peer.sid.as_bytes());
    h.update(peer.session.to_le_bytes());
    h.update(normalize_key(settings_dir).as_bytes());
    h.update(b"\0");
    h.update(normalize_key(data_dir).as_bytes());
    let digest = h.finalize();
    let hex: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
    format!(r"\\.\pipe\filesmate-mcp-v1-{hex}")
}

fn normalize_key(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_lowercase()
}

fn serve_loop(
    wide_name: Vec<u16>,
    security: SecurityDescriptor,
    first: Handle,
    peer: Peer,
    tx: mpsc::SyncSender<PendingBridgeCall>,
    stop: Arc<AtomicBool>,
    enabled: Arc<AtomicBool>,
) {
    let mut current = Some(first);
    while !stop.load(Ordering::Acquire) {
        let pipe = match current.take() {
            Some(h) => h,
            None => match create_pipe_instance(&wide_name, &security, false) {
                Ok(h) => h,
                Err(_) => {
                    thread::sleep(Duration::from_millis(SERVER_POLL_MS));
                    continue;
                }
            },
        };
        let connected = unsafe { ConnectNamedPipe(pipe.0, ptr::null_mut()) != 0 }
            || io::Error::last_os_error().raw_os_error() == Some(535); // ERROR_PIPE_CONNECTED
        if stop.load(Ordering::Acquire) {
            unsafe {
                DisconnectNamedPipe(pipe.0);
            }
            break;
        }
        if !connected {
            thread::sleep(Duration::from_millis(20));
            continue;
        }
        let response = handle_connection(pipe.0, &peer, &tx, enabled.load(Ordering::Acquire));
        if let Ok(bytes) = serde_json::to_vec(&response) {
            let _ = write_frame(pipe.0, &bytes);
            unsafe {
                FlushFileBuffers(pipe.0);
            }
        }
        unsafe {
            DisconnectNamedPipe(pipe.0);
        }
    }
}

fn handle_connection(
    pipe: H,
    peer: &Peer,
    tx: &mpsc::SyncSender<PendingBridgeCall>,
    enabled: bool,
) -> BridgeResponse {
    let mut client_pid = 0u32;
    if unsafe { GetNamedPipeClientProcessId(pipe, &mut client_pid) } == 0 {
        return BridgeResponse::err("Failed to inspect MCP client process ID");
    }
    if let Err(err) = peer.verify(client_pid) {
        return BridgeResponse::err(format!("MCP bridge authentication failed: {err}"));
    }
    let bytes = match read_frame(pipe) {
        Ok(b) => b,
        Err(err) => return BridgeResponse::err(format!("Failed to read MCP bridge request: {err}")),
    };
    if !enabled {
        return BridgeResponse::err(
            "FilesMate MCP UI bridge is disabled in Settings (Settings -> MCP connections).",
        );
    }
    let request: BridgeRequest = match serde_json::from_slice(&bytes) {
        Ok(r) => r,
        Err(err) => return BridgeResponse::err(format!("Invalid MCP bridge request: {err}")),
    };
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    let call = PendingBridgeCall {
        request,
        reply: reply_tx,
        deadline: Instant::now() + CLIENT_TIMEOUT,
    };
    if tx.try_send(call).is_err() {
        return BridgeResponse::err("FilesMate UI bridge queue is busy; please retry");
    }
    match reply_rx.recv_timeout(CLIENT_TIMEOUT) {
        Ok(resp) => resp,
        Err(_) => BridgeResponse::err("FilesMate UI did not respond in time"),
    }
}

fn write_frame(pipe: H, payload: &[u8]) -> io::Result<()> {
    if payload.len() > MAX_FRAME_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Frame too large"));
    }
    let len = (payload.len() as u32).to_le_bytes();
    write_all(pipe, &len)?;
    write_all(pipe, payload)
}

fn read_frame(pipe: H) -> io::Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    read_exact(pipe, &mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid MCP frame length"));
    }
    let mut buf = vec![0u8; len];
    read_exact(pipe, &mut buf)?;
    Ok(buf)
}

fn write_all(pipe: H, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        let mut written = 0u32;
        if unsafe { WriteFile(pipe, data.as_ptr(), data.len() as u32, &mut written, ptr::null_mut()) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if written == 0 {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "Zero write on pipe"));
        }
        data = &data[written as usize..];
    }
    Ok(())
}

fn read_exact(pipe: H, mut buf: &mut [u8]) -> io::Result<()> {
    while !buf.is_empty() {
        let mut read = 0u32;
        if unsafe { ReadFile(pipe, buf.as_mut_ptr(), buf.len() as u32, &mut read, ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if read == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "EOF on pipe"));
        }
        let (_, rest) = buf.split_at_mut(read as usize);
        buf = rest;
    }
    Ok(())
}

fn create_pipe_instance(
    wide_name: &[u16],
    security: &SecurityDescriptor,
    first_instance: bool,
) -> io::Result<Handle> {
    let mut sa = SecurityAttributes {
        length: std::mem::size_of::<SecurityAttributes>() as u32,
        descriptor: security.0,
        inherit: 0,
    };
    let open_mode = PIPE_ACCESS_DUPLEX
        | if first_instance {
            FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            0
        };
    let pipe_mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
    let h = unsafe {
        CreateNamedPipeW(
            wide_name.as_ptr(),
            open_mode,
            pipe_mode,
            2,
            8192,
            8192,
            2000,
            &mut sa,
        )
    };
    if h == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(Handle(h))
    }
}

// --- Windows identity & security primitives (mirrors fm_settings::single_instance) ---

type H = *mut c_void;
const INVALID_HANDLE_VALUE: H = (-1isize) as H;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const OPEN_EXISTING: u32 = 3;
const SECURITY_SQOS_PRESENT: u32 = 0x0010_0000;
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
const PIPE_WAIT: u32 = 0x0000_0000;
const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;

#[repr(C)]
struct SecurityAttributes {
    length: u32,
    descriptor: H,
    inherit: i32,
}

struct Handle(H);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}
unsafe impl Send for Handle {}

struct SecurityDescriptor(H);
impl SecurityDescriptor {
    fn for_sid(sid: &str) -> io::Result<Self> {
        let sddl: Vec<u16> = format!("D:P(A;;GA;;;{sid})")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut ptr_sd = ptr::null_mut();
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut ptr_sd, ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(ptr_sd))
    }
}
impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                LocalFree(self.0);
            }
        }
    }
}
unsafe impl Send for SecurityDescriptor {}

struct LocalMem(H);
impl Drop for LocalMem {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                LocalFree(self.0);
            }
        }
    }
}

struct Peer {
    sid: String,
    session: u32,
    image: fm_contracts::FileId,
}

impl Peer {
    fn current() -> io::Result<Self> {
        Ok(Self {
            sid: process_sid(unsafe { GetCurrentProcess() })?,
            session: process_session(std::process::id())?,
            image: fm_platform_windows::locate(&std::env::current_exe()?)?.id,
        })
    }

    fn verify(&self, pid: u32) -> io::Result<()> {
        let process = unsafe { OpenProcess(0x1000, 0, pid) };
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let process = Handle(process);
        if process_sid(process.0)? != self.sid || process_session(pid)? != self.session {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Peer belongs to another user or session",
            ));
        }
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        if unsafe { QueryFullProcessImageNameW(process.0, 0, path.as_mut_ptr(), &mut len) } == 0 {
            return Err(io::Error::last_os_error());
        }
        use std::os::windows::ffi::OsStringExt;
        let path = PathBuf::from(std::ffi::OsString::from_wide(&path[..len as usize]));
        let actual = fm_platform_windows::locate(&path)?.id;
        if actual != self.image {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Peer executable identity does not match FilesMate",
            ));
        }
        Ok(())
    }
}

fn process_sid(process: H) -> io::Result<String> {
    let mut token = ptr::null_mut();
    if unsafe { OpenProcessToken(process, 8, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = Handle(token);
    let mut n = 0u32;
    let _ = unsafe { GetTokenInformation(token.0, 1, ptr::null_mut(), 0, &mut n) };
    if n == 0 || n > 65536 {
        return Err(io::Error::last_os_error());
    }
    let mut data = vec![0usize; (n as usize).div_ceil(std::mem::size_of::<usize>())];
    if unsafe { GetTokenInformation(token.0, 1, data.as_mut_ptr().cast(), n, &mut n) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut text = ptr::null_mut();
    let user = unsafe { *(data.as_ptr().cast::<H>()) };
    if unsafe { ConvertSidToStringSidW(user, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let _local = LocalMem(text.cast());
    let mut len = 0usize;
    while len < 256 && unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    String::from_utf16(unsafe { std::slice::from_raw_parts(text, len) }).map_err(io::Error::other)
}

fn process_session(pid: u32) -> io::Result<u32> {
    let mut value = 0u32;
    if unsafe { ProcessIdToSessionId(pid, &mut value) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(value)
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateNamedPipeW(
        name: *const u16,
        open_mode: u32,
        pipe_mode: u32,
        max_instances: u32,
        out_buf: u32,
        in_buf: u32,
        default_timeout: u32,
        security: *mut SecurityAttributes,
    ) -> H;
    fn ConnectNamedPipe(pipe: H, overlapped: H) -> i32;
    fn DisconnectNamedPipe(pipe: H) -> i32;
    fn FlushFileBuffers(pipe: H) -> i32;
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: H,
        creation: u32,
        flags: u32,
        template: H,
    ) -> H;
    fn ReadFile(pipe: H, buf: *mut u8, len: u32, read: *mut u32, overlapped: H) -> i32;
    fn WriteFile(pipe: H, buf: *const u8, len: u32, written: *mut u32, overlapped: H) -> i32;
    fn CloseHandle(h: H) -> i32;
    fn LocalFree(h: H) -> H;
    fn GetCurrentProcess() -> H;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> H;
    fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    fn QueryFullProcessImageNameW(process: H, flags: u32, name: *mut u16, size: *mut u32) -> i32;
    fn GetNamedPipeClientProcessId(pipe: H, pid: *mut u32) -> i32;
    fn GetNamedPipeServerProcessId(pipe: H, pid: *mut u32) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: H, access: u32, token: *mut H) -> i32;
    fn GetTokenInformation(token: H, class: u32, info: H, len: u32, ret_len: *mut u32) -> i32;
    fn ConvertSidToStringSidW(sid: H, text: *mut *mut u16) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        sddl: *const u16,
        revision: u32,
        sd: *mut H,
        size: *mut u32,
    ) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn AllowSetForegroundWindow(pid: u32) -> i32;
}
