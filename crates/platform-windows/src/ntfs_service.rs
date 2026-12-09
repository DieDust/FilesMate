//! Hardened read-only NTFS Metadata Windows Service (`FilesMateNtfsService`) and
//! local Named Pipe RPC client/server (Everything-style architecture).
//!
//! Security boundary:
//! - Pipe uses `PIPE_REJECT_REMOTE_CLIENTS` and a strict DACL granting access only to
//!   `LocalSystem`, `Built-in Administrators`, object owner, and `INTERACTIVE` local users.
//! - Strictly read-only metadata RPCs: volume info, single-pass MFT filename enumeration
//!   (`FSCTL_ENUM_USN_DATA`), and real-time USN journal streaming (`FSCTL_READ_USN_JOURNAL`).
//! - Never reads file contents, never writes to any NTFS volume, never executes commands.

use crate::ntfs::{self, Journal, Reader, Volume, encode_utf16_compact};
use std::{
    collections::HashMap,
    ffi::{OsStr, c_void},
    fs::File,
    io::{self, BufReader, BufWriter, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub const PIPE_NAME: &str = r"\\.\pipe\FilesMateNtfsService-v1";
pub const SERVICE_NAME: &str = "FilesMateNtfsService";
pub const SERVICE_DISPLAY_NAME: &str = "FilesMate NTFS Index Service";
pub const SERVICE_DESCRIPTION: &str = "Provides read-only NTFS MFT enumeration and real-time USN journal monitoring for FilesMate fast file indexing.";
pub const SERVICE_EXE_NAME: &str = "filesmate-ntfs-service.exe";

const PROTOCOL_MAGIC: &[u8; 4] = b"FMN1";
const PROTOCOL_VERSION: u32 = 1;
const OP_PING: u8 = 1;
const OP_QUERY_VOLUME: u8 = 2;
const OP_ENUM_MFT: u8 = 3;
const OP_READ_USN: u8 = 4;
const STATUS_OK: u8 = 0;
const CHUNK_DATA: u8 = 1;
const CHUNK_END: u8 = 2;
const STATUS_ERR: u8 = 0xff;
const MAX_WAIT_MS: u32 = 10_000;
const MAX_ACTIVE_CLIENTS: usize = 16;
const PIPE_CHUNK_TARGET_BYTES: usize = 128 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceStatus {
    /// Current process already holds elevated Administrator rights (direct NTFS access).
    DirectAdmin,
    /// `FilesMateNtfsService` is running and responding on the local Named Pipe.
    Running { pid: u32 },
    /// Service is installed in SCM but currently stopped.
    Stopped,
    /// Service is not installed on this machine.
    NotInstalled,
}

impl ServiceStatus {
    pub fn fast_ntfs_available(&self) -> bool {
        matches!(self, Self::DirectAdmin | Self::Running { .. })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VolumeSnapshotInfo {
    pub volume: Volume,
    pub root_frn: u64,
    pub journal: Journal,
    pub capacity: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsnStreamRecord {
    pub frn: u64,
    pub parent_frn: u64,
    pub usn: i64,
    pub reason: u32,
    pub attributes: u32,
    /// Compact filename encoding: UTF-8 for valid Unicode, or `0xFF` + UTF-16LE for unpaired surrogates.
    pub name: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsnStreamBatch {
    pub next_usn: i64,
    pub records: Vec<UsnStreamRecord>,
}

pub enum MftStreamEvent<'a> {
    Start(&'a VolumeSnapshotInfo),
    Record {
        frn: u64,
        parent_frn: u64,
        attrs: u32,
        name: &'a [u8],
    },
}

/// Abstract read-only NTFS provider used by the Named Pipe server (real NTFS in production,
/// mock in unit tests).
pub trait VolumeProvider: Send + Sync + 'static {
    fn query_volume(&self, drive: &str) -> io::Result<VolumeSnapshotInfo>;
    fn enum_mft(
        &self,
        drive: &str,
        stop_event: Option<*mut c_void>,
        on_event: &mut dyn FnMut(MftStreamEvent<'_>) -> io::Result<()>,
    ) -> io::Result<Journal>;
    fn read_usn(
        &self,
        drive: &str,
        journal_id: u64,
        start_usn: i64,
        reason_mask: u32,
        wait_ms: u32,
        stop_event: Option<*mut c_void>,
    ) -> io::Result<UsnStreamBatch>;
}

/// Real Windows NTFS volume provider caching overlapped volume handles per drive letter.
#[derive(Default)]
pub struct RealNtfsProvider {
    readers: Mutex<HashMap<u8, Arc<Reader>>>,
}

impl RealNtfsProvider {
    fn reader_for(&self, drive: &str) -> io::Result<Arc<Reader>> {
        let letter = validate_drive_root(drive)?;
        if let Ok(guard) = self.readers.lock()
            && let Some(reader) = guard.get(&letter)
        {
            return Ok(reader.clone());
        }
        let path = PathBuf::from(format!("{}:\\", letter as char));
        let reader = Arc::new(Reader::open_overlapped(&path)?);
        if let Ok(mut guard) = self.readers.lock() {
            guard.insert(letter, reader.clone());
        }
        Ok(reader)
    }

    fn invalidate(&self, drive: &str) {
        if let Ok(letter) = validate_drive_root(drive)
            && let Ok(mut guard) = self.readers.lock()
        {
            guard.remove(&letter);
        }
    }
}

impl VolumeProvider for RealNtfsProvider {
    fn query_volume(&self, drive: &str) -> io::Result<VolumeSnapshotInfo> {
        let reader = self.reader_for(drive)?;
        let res = (|| {
            let (journal, capacity) = reader.journal_with_capacity()?;
            let root_frn = reader.root_frn()?;
            Ok(VolumeSnapshotInfo {
                volume: reader.volume.clone(),
                root_frn,
                journal,
                capacity,
            })
        })();
        if res.is_err() {
            self.invalidate(drive);
        }
        res
    }

    fn enum_mft(
        &self,
        drive: &str,
        stop_event: Option<*mut c_void>,
        on_event: &mut dyn FnMut(MftStreamEvent<'_>) -> io::Result<()>,
    ) -> io::Result<Journal> {
        let reader = self.reader_for(drive)?;
        let (start_journal, capacity) = reader.journal_with_capacity()?;
        let root_frn = reader.root_frn()?;
        let info = VolumeSnapshotInfo {
            volume: reader.volume.clone(),
            root_frn,
            journal: start_journal.clone(),
            capacity,
        };
        on_event(MftStreamEvent::Start(&info))?;
        let mut name_buf = Vec::with_capacity(256);
        let enum_res = reader.enumerate_raw(
            i64::MAX,
            stop_event,
            || Ok(()),
            |frn, parent_frn, attrs, units| {
                if encode_utf16_compact(units, &mut name_buf) {
                    on_event(MftStreamEvent::Record {
                        frn,
                        parent_frn,
                        attrs,
                        name: &name_buf,
                    })?;
                }
                Ok(())
            },
        );
        if let Err(err) = enum_res {
            if err.kind() != io::ErrorKind::Interrupted {
                self.invalidate(drive);
            }
            return Err(err);
        }
        reader.journal()
    }

    fn read_usn(
        &self,
        drive: &str,
        journal_id: u64,
        start_usn: i64,
        reason_mask: u32,
        wait_ms: u32,
        stop_event: Option<*mut c_void>,
    ) -> io::Result<UsnStreamBatch> {
        let reader = self.reader_for(drive)?;
        let mut out_buf = Vec::new();
        let mut records = Vec::new();
        let mut name_buf = Vec::with_capacity(256);
        let next_usn = match reader.read_usn_raw(
            start_usn,
            journal_id,
            reason_mask,
            wait_ms.min(MAX_WAIT_MS),
            stop_event,
            &mut out_buf,
            |frn, parent_frn, usn, reason, attributes, units| {
                if encode_utf16_compact(units, &mut name_buf) {
                    records.push(UsnStreamRecord {
                        frn,
                        parent_frn,
                        usn,
                        reason,
                        attributes,
                        name: name_buf.clone(),
                    });
                }
                Ok(())
            },
        ) {
            Ok(next) => next,
            Err(err) => {
                if !matches!(
                    err.raw_os_error(),
                    Some(1179 | 1181)
                ) && err.kind() != io::ErrorKind::Interrupted
                {
                    self.invalidate(drive);
                }
                return Err(err);
            }
        };
        Ok(UsnStreamBatch { next_usn, records })
    }
}

pub fn validate_drive_root(drive: &str) -> io::Result<u8> {
    let path = Path::new(drive);
    let mut comps = path.components();
    let letter = match comps.next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(b) | Prefix::VerbatimDisk(b) if b.is_ascii_alphabetic() => {
                b.to_ascii_uppercase()
            }
            _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, "Expected local drive root")),
        },
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, "Expected local drive root")),
    };
    if comps.next() != Some(Component::RootDir) || comps.next().is_some() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Expected drive root only (e.g. C:\\)"));
    }
    Ok(letter)
}

// ---------------------------------------------------------------------------
// Win32 FFI for Named Pipes, Security Descriptors, and Windows Service SCM
// ---------------------------------------------------------------------------

type Handle = *mut c_void;
const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;

#[repr(C)]
struct SecurityAttributes {
    length: u32,
    security_descriptor: *mut c_void,
    inherit_handle: i32,
}

#[repr(C)]
struct Overlapped {
    internal: usize,
    internal_high: usize,
    offset: u32,
    offset_high: u32,
    event: Handle,
}

#[repr(C)]
struct ServiceStatusRaw {
    service_type: u32,
    current_state: u32,
    controls_accepted: u32,
    win32_exit_code: u32,
    service_specific_exit_code: u32,
    check_point: u32,
    wait_hint: u32,
}

#[repr(C)]
struct ServiceTableEntryW {
    service_name: *const u16,
    service_proc: Option<unsafe extern "system" fn(u32, *mut *mut u16)>,
}

#[repr(C)]
struct ServiceDescriptionW {
    description: *const u16,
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
        sec_attrs: *const SecurityAttributes,
    ) -> Handle;
    fn ConnectNamedPipe(pipe: Handle, overlapped: *mut Overlapped) -> i32;
    fn DisconnectNamedPipe(pipe: Handle) -> i32;
    fn FlushFileBuffers(file: Handle) -> i32;
    fn CreateFileW(
        name: *const u16,
        desired_access: u32,
        share_mode: u32,
        sec_attrs: *const SecurityAttributes,
        creation: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    fn WaitNamedPipeW(name: *const u16, timeout_ms: u32) -> i32;
    fn CreateEventW(
        attrs: *const c_void,
        manual_reset: i32,
        initial: i32,
        name: *const u16,
    ) -> Handle;
    fn SetEvent(event: Handle) -> i32;
    fn CloseHandle(h: Handle) -> i32;
    fn WaitForMultipleObjects(count: u32, handles: *const Handle, wait_all: i32, timeout: u32) -> u32;
    fn GetOverlappedResult(file: Handle, overlapped: *mut Overlapped, bytes: *mut u32, wait: i32) -> i32;
    fn CancelIoEx(file: Handle, overlapped: *mut Overlapped) -> i32;
    fn LocalFree(mem: *mut c_void) -> *mut c_void;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        sddl: *const u16,
        revision: u32,
        sd: *mut *mut c_void,
        sd_size: *mut u32,
    ) -> i32;
    fn OpenSCManagerW(machine: *const u16, database: *const u16, desired_access: u32) -> Handle;
    fn OpenServiceW(scm: Handle, name: *const u16, desired_access: u32) -> Handle;
    fn CreateServiceW(
        scm: Handle,
        name: *const u16,
        display_name: *const u16,
        desired_access: u32,
        service_type: u32,
        start_type: u32,
        error_control: u32,
        binary_path: *const u16,
        load_order_group: *const u16,
        tag_id: *mut u32,
        dependencies: *const u16,
        start_name: *const u16,
        password: *const u16,
    ) -> Handle;
    fn ChangeServiceConfigW(
        service: Handle,
        service_type: u32,
        start_type: u32,
        error_control: u32,
        binary_path: *const u16,
        load_order_group: *const u16,
        tag_id: *mut u32,
        dependencies: *const u16,
        start_name: *const u16,
        password: *const u16,
        display_name: *const u16,
    ) -> i32;
    fn ChangeServiceConfig2W(service: Handle, info_level: u32, info: *const c_void) -> i32;
    fn StartServiceW(service: Handle, num_args: u32, args: *const *const u16) -> i32;
    fn ControlService(service: Handle, control: u32, status: *mut ServiceStatusRaw) -> i32;
    fn QueryServiceStatus(service: Handle, status: *mut ServiceStatusRaw) -> i32;
    fn DeleteService(service: Handle) -> i32;
    fn CloseServiceHandle(handle: Handle) -> i32;
    fn StartServiceCtrlDispatcherW(table: *const ServiceTableEntryW) -> i32;
    fn RegisterServiceCtrlHandlerExW(
        name: *const u16,
        handler: unsafe extern "system" fn(u32, u32, *mut c_void, *mut c_void) -> u32,
        context: *mut c_void,
    ) -> Handle;
    fn SetServiceStatus(handle: Handle, status: *const ServiceStatusRaw) -> i32;
}

fn wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

struct ScHandleGuard(Handle);
impl Drop for ScHandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CloseServiceHandle(self.0) };
        }
    }
}

struct SecurityDescriptorGuard(*mut c_void);
impl Drop for SecurityDescriptorGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { LocalFree(self.0) };
        }
    }
}

fn build_pipe_security_descriptor() -> io::Result<SecurityDescriptorGuard> {
    // LocalSystem Full + Admins Full + Owner Full + Local Interactive Users Read/Write.
    const SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;GRGW;;;IU)";
    let sddl_w = wide_null(SDDL);
    let mut sd = ptr::null_mut();
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl_w.as_ptr(),
            1,
            &mut sd,
            ptr::null_mut(),
        )
    };
    if ok == 0 || sd.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(SecurityDescriptorGuard(sd))
}

/// Cancelable Win32 event handle wrapper for cleanly waking blocked overlapped I/O.
#[derive(Clone)]
pub struct StopSignal {
    event: Arc<OwnedHandle>,
    stopped: Arc<AtomicBool>,
}

impl StopSignal {
    pub fn new() -> io::Result<Self> {
        let raw = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let event = unsafe { OwnedHandle::from_raw_handle(raw) };
        Ok(Self {
            event: Arc::new(event),
            stopped: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        unsafe { SetEvent(self.event.as_raw_handle()) };
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    pub fn raw_event(&self) -> *mut c_void {
        self.event.as_raw_handle()
    }
}

// ---------------------------------------------------------------------------
// Wire framing helpers
// ---------------------------------------------------------------------------

fn write_u8(w: &mut impl Write, v: u8) -> io::Result<()> {
    w.write_all(&[v])
}
fn write_u16(w: &mut impl Write, v: u16) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}
fn write_u32(w: &mut impl Write, v: u32) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}
fn write_i32(w: &mut impl Write, v: i32) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}
fn write_u64(w: &mut impl Write, v: u64) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}
fn write_i64(w: &mut impl Write, v: i64) -> io::Result<()> {
    w.write_all(&v.to_le_bytes())
}
fn write_str16(w: &mut impl Write, s: &str) -> io::Result<()> {
    let b = s.as_bytes();
    let len = u16::try_from(b.len()).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "String too long"))?;
    write_u16(w, len)?;
    w.write_all(b)
}
fn write_bytes16(w: &mut impl Write, b: &[u8]) -> io::Result<()> {
    let len = u16::try_from(b.len()).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Bytes too long"))?;
    write_u16(w, len)?;
    w.write_all(b)
}

fn read_u8(r: &mut impl Read) -> io::Result<u8> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b)?;
    Ok(b[0])
}
fn read_u16(r: &mut impl Read) -> io::Result<u16> {
    let mut b = [0u8; 2];
    r.read_exact(&mut b)?;
    Ok(u16::from_le_bytes(b))
}
fn read_u32(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}
fn read_i32(r: &mut impl Read) -> io::Result<i32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(i32::from_le_bytes(b))
}
fn read_u64(r: &mut impl Read) -> io::Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}
fn read_i64(r: &mut impl Read) -> io::Result<i64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(i64::from_le_bytes(b))
}
fn read_str16(r: &mut impl Read) -> io::Result<String> {
    let len = read_u16(r)? as usize;
    let mut b = vec![0u8; len];
    r.read_exact(&mut b)?;
    String::from_utf8(b).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid UTF-8"))
}
fn read_bytes16(r: &mut impl Read) -> io::Result<Vec<u8>> {
    let len = read_u16(r)? as usize;
    let mut b = vec![0u8; len];
    r.read_exact(&mut b)?;
    Ok(b)
}

fn write_error_frame(w: &mut impl Write, err: &io::Error) -> io::Result<()> {
    write_u8(w, STATUS_ERR)?;
    write_i32(w, err.raw_os_error().unwrap_or(0))?;
    let msg = err.to_string();
    let trimmed = if msg.len() > 1024 { &msg[..1024] } else { &msg };
    write_str16(w, trimmed)?;
    w.flush()
}

fn read_error_frame(r: &mut impl Read) -> io::Error {
    let code = read_i32(r).unwrap_or(0);
    let msg = read_str16(r).unwrap_or_else(|_| "NTFS service error".to_owned());
    if code != 0 {
        io::Error::from_raw_os_error(code)
    } else {
        io::Error::other(msg)
    }
}

fn write_volume_info(w: &mut impl Write, info: &VolumeSnapshotInfo) -> io::Result<()> {
    write_u64(w, info.root_frn)?;
    write_u64(w, info.journal.id)?;
    write_i64(w, info.journal.first)?;
    write_i64(w, info.journal.next)?;
    write_i64(w, info.journal.lowest_valid)?;
    write_u64(w, info.capacity)?;
    write_u64(w, info.volume.serial)?;
    write_str16(w, &info.volume.guid)?;
    write_str16(w, &info.volume.mount.to_string_lossy())?;
    write_str16(w, &info.volume.filesystem)
}

fn read_volume_info(r: &mut impl Read) -> io::Result<VolumeSnapshotInfo> {
    let root_frn = read_u64(r)?;
    let id = read_u64(r)?;
    let first = read_i64(r)?;
    let next = read_i64(r)?;
    let lowest_valid = read_i64(r)?;
    let capacity = read_u64(r)?;
    let serial = read_u64(r)?;
    let guid = read_str16(r)?;
    let mount = PathBuf::from(read_str16(r)?);
    let filesystem = read_str16(r)?;
    Ok(VolumeSnapshotInfo {
        volume: Volume { mount, guid, serial, filesystem },
        root_frn,
        journal: Journal { id, first, next, lowest_valid },
        capacity,
    })
}

// ---------------------------------------------------------------------------
// Named Pipe Server (runs inside Windows Service or test harness)
// ---------------------------------------------------------------------------

pub fn run_pipe_server(
    pipe_name: &str,
    provider: Arc<dyn VolumeProvider>,
    stop: StopSignal,
) -> io::Result<()> {
    const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
    const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;
    const ERROR_IO_PENDING: i32 = 997;
    const ERROR_PIPE_CONNECTED: i32 = 535;
    const WAIT_OBJECT_0: u32 = 0;

    let pipe_w = wide_null(pipe_name);
    let sd = build_pipe_security_descriptor()?;
    let active_clients = Arc::new(AtomicUsize::new(0));

    while !stop.is_stopped() {
        let sa = SecurityAttributes {
            length: size_of::<SecurityAttributes>() as u32,
            security_descriptor: sd.0,
            inherit_handle: 0,
        };
        let pipe = unsafe {
            CreateNamedPipeW(
                pipe_w.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                MAX_ACTIVE_CLIENTS as u32,
                256 * 1024,
                16 * 1024,
                2_000,
                &sa,
            )
        };
        if pipe == INVALID_HANDLE_VALUE || pipe.is_null() {
            if stop.is_stopped() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
            continue;
        }

        let conn_ev = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if conn_ev.is_null() {
            unsafe { CloseHandle(pipe) };
            return Err(io::Error::last_os_error());
        }
        let mut ov = Overlapped {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: 0,
            event: conn_ev,
        };
        let connected = unsafe { ConnectNamedPipe(pipe, &mut ov) };
        let ok = if connected != 0 {
            true
        } else {
            let err = io::Error::last_os_error();
            match err.raw_os_error() {
                Some(ERROR_PIPE_CONNECTED) => true,
                Some(ERROR_IO_PENDING) => {
                    let handles = [conn_ev, stop.raw_event()];
                    let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, u32::MAX) };
                    if wait == WAIT_OBJECT_0 {
                        let mut dummy = 0u32;
                        unsafe { GetOverlappedResult(pipe, &mut ov, &mut dummy, 1) != 0 }
                    } else {
                        let mut dummy = 0u32;
                        unsafe {
                            CancelIoEx(pipe, &mut ov);
                            GetOverlappedResult(pipe, &mut ov, &mut dummy, 1);
                        }
                        false
                    }
                }
                _ => false,
            }
        };
        unsafe { CloseHandle(conn_ev) };

        if !ok || stop.is_stopped() {
            unsafe {
                DisconnectNamedPipe(pipe);
                CloseHandle(pipe);
            }
            continue;
        }

        if active_clients.load(Ordering::Acquire) >= MAX_ACTIVE_CLIENTS {
            unsafe {
                DisconnectNamedPipe(pipe);
                CloseHandle(pipe);
            }
            continue;
        }

        let pipe_usize = pipe as usize;
        let prov = provider.clone();
        let stop_clone = stop.clone();
        let counter = active_clients.clone();
        counter.fetch_add(1, Ordering::AcqRel);
        let _ = thread::Builder::new()
            .name("fm-ntfs-svc-client".into())
            .spawn(move || {
                struct ClientGuard(usize, Arc<AtomicUsize>);
                impl Drop for ClientGuard {
                    fn drop(&mut self) {
                        let h = self.0 as Handle;
                        unsafe {
                            FlushFileBuffers(h);
                            DisconnectNamedPipe(h);
                            CloseHandle(h);
                        }
                        self.1.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                let _guard = ClientGuard(pipe_usize, counter);
                let _ = handle_client(pipe_usize as Handle, prov.as_ref(), &stop_clone);
            });
    }
    Ok(())
}

/// Synchronous wrapper over an overlapped Win32 pipe handle using a dedicated event per direction.
struct SyncPipeStream {
    handle: Handle,
    event: OwnedHandle,
    stop: StopSignal,
}

impl SyncPipeStream {
    fn new(handle: Handle, stop: StopSignal) -> io::Result<Self> {
        let raw = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            handle,
            event: unsafe { OwnedHandle::from_raw_handle(raw) },
            stop,
        })
    }

    fn wait_overlapped(&self, ov: &mut Overlapped) -> io::Result<usize> {
        const WAIT_OBJECT_0: u32 = 0;
        let handles = [self.event.as_raw_handle(), self.stop.raw_event()];
        let w = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, u32::MAX) };
        let mut transferred = 0u32;
        if w == WAIT_OBJECT_0 + 1 {
            unsafe {
                CancelIoEx(self.handle, ov);
                GetOverlappedResult(self.handle, ov, &mut transferred, 1);
            }
            return Err(io::Error::new(io::ErrorKind::Interrupted, "Service stopping"));
        }
        let ok = unsafe { GetOverlappedResult(self.handle, ov, &mut transferred, 1) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(transferred as usize)
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn ReadFile(
        file: Handle,
        buf: *mut u8,
        len: u32,
        read: *mut u32,
        ov: *mut Overlapped,
    ) -> i32;
    fn WriteFile(
        file: Handle,
        buf: *const u8,
        len: u32,
        written: *mut u32,
        ov: *mut Overlapped,
    ) -> i32;
}

impl Read for SyncPipeStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        const ERROR_IO_PENDING: i32 = 997;
        const ERROR_BROKEN_PIPE: i32 = 109;
        if buf.is_empty() {
            return Ok(0);
        }
        let mut ov = Overlapped {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: 0,
            event: self.event.as_raw_handle(),
        };
        let mut got = 0u32;
        let ok = unsafe {
            ReadFile(
                self.handle,
                buf.as_mut_ptr(),
                buf.len().min(u32::MAX as usize) as u32,
                &mut got,
                &mut ov,
            )
        };
        if ok != 0 {
            return Ok(got as usize);
        }
        let err = io::Error::last_os_error();
        match err.raw_os_error() {
            Some(ERROR_IO_PENDING) => match self.wait_overlapped(&mut ov) {
                Err(e) if e.raw_os_error() == Some(ERROR_BROKEN_PIPE) => Ok(0),
                other => other,
            },
            Some(ERROR_BROKEN_PIPE) => Ok(0),
            _ => Err(err),
        }
    }
}

impl Write for SyncPipeStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        const ERROR_IO_PENDING: i32 = 997;
        if buf.is_empty() {
            return Ok(0);
        }
        let mut ov = Overlapped {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: 0,
            event: self.event.as_raw_handle(),
        };
        let mut sent = 0u32;
        let ok = unsafe {
            WriteFile(
                self.handle,
                buf.as_ptr(),
                buf.len().min(u32::MAX as usize) as u32,
                &mut sent,
                &mut ov,
            )
        };
        if ok != 0 {
            return Ok(sent as usize);
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(ERROR_IO_PENDING) {
            return self.wait_overlapped(&mut ov);
        }
        Err(err)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn handle_client(
    pipe: Handle,
    provider: &dyn VolumeProvider,
    stop: &StopSignal,
) -> io::Result<()> {
    let mut reader = BufReader::with_capacity(16 * 1024, SyncPipeStream::new(pipe, stop.clone())?);
    let mut writer = BufWriter::with_capacity(256 * 1024, SyncPipeStream::new(pipe, stop.clone())?);

    while !stop.is_stopped() {
        let mut magic = [0u8; 4];
        match reader.read_exact(&mut magic) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        }
        if &magic != PROTOCOL_MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Bad NTFS service magic"));
        }
        let op = read_u8(&mut reader)?;
        let payload_len = read_u32(&mut reader)? as usize;
        if payload_len > 4096 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Request payload too large"));
        }
        let mut payload = vec![0u8; payload_len];
        reader.read_exact(&mut payload)?;
        let mut cur = io::Cursor::new(payload.as_slice());

        match op {
            OP_PING => {
                write_u8(&mut writer, STATUS_OK)?;
                write_u32(&mut writer, PROTOCOL_VERSION)?;
                write_u32(&mut writer, std::process::id())?;
                writer.flush()?;
            }
            OP_QUERY_VOLUME => {
                let drive = read_str16(&mut cur)?;
                match provider.query_volume(&drive) {
                    Ok(info) => {
                        write_u8(&mut writer, STATUS_OK)?;
                        write_volume_info(&mut writer, &info)?;
                        writer.flush()?;
                    }
                    Err(e) => write_error_frame(&mut writer, &e)?,
                }
            }
            OP_ENUM_MFT => {
                let drive = read_str16(&mut cur)?;
                let mut chunk = Vec::with_capacity(PIPE_CHUNK_TARGET_BYTES + 1024);
                let mut sent_header = false;
                let mut write_err: Option<io::Error> = None;

                let res = provider.enum_mft(&drive, Some(stop.raw_event()), &mut |event| {
                    match event {
                        MftStreamEvent::Start(info) => {
                            write_u8(&mut writer, STATUS_OK)?;
                            write_volume_info(&mut writer, info)?;
                            writer.flush()?;
                            sent_header = true;
                        }
                        MftStreamEvent::Record { frn, parent_frn, attrs, name } => {
                            let Ok(nlen) = u16::try_from(name.len()) else {
                                return Ok(());
                            };
                            chunk.extend_from_slice(&frn.to_le_bytes());
                            chunk.extend_from_slice(&parent_frn.to_le_bytes());
                            chunk.extend_from_slice(&attrs.to_le_bytes());
                            chunk.extend_from_slice(&nlen.to_le_bytes());
                            chunk.extend_from_slice(name);
                            if chunk.len() >= PIPE_CHUNK_TARGET_BYTES {
                                write_u8(&mut writer, CHUNK_DATA)?;
                                write_u32(&mut writer, chunk.len() as u32)?;
                                writer.write_all(&chunk)?;
                                chunk.clear();
                            }
                        }
                    }
                    Ok(())
                });
                match res {
                    Ok(end_journal) => {
                        if !chunk.is_empty() {
                            write_u8(&mut writer, CHUNK_DATA)?;
                            write_u32(&mut writer, chunk.len() as u32)?;
                            writer.write_all(&chunk)?;
                            chunk.clear();
                        }
                        write_u8(&mut writer, CHUNK_END)?;
                        write_u64(&mut writer, end_journal.id)?;
                        write_i64(&mut writer, end_journal.first)?;
                        write_i64(&mut writer, end_journal.next)?;
                        write_i64(&mut writer, end_journal.lowest_valid)?;
                        writer.flush()?;
                    }
                    Err(e) => {
                        if sent_header {
                            // Stream already started; emit STATUS_ERR trailer.
                            let _ = write_error_frame(&mut writer, &e);
                        } else {
                            let _ = write_error_frame(&mut writer, &e);
                        }
                        write_err = Some(e);
                    }
                }
                let _ = write_err;
            }
            OP_READ_USN => {
                let drive = read_str16(&mut cur)?;
                let journal_id = read_u64(&mut cur)?;
                let start_usn = read_i64(&mut cur)?;
                let reason_mask = read_u32(&mut cur)?;
                let wait_ms = read_u32(&mut cur)?.min(MAX_WAIT_MS);
                match provider.read_usn(
                    &drive,
                    journal_id,
                    start_usn,
                    reason_mask,
                    wait_ms,
                    Some(stop.raw_event()),
                ) {
                    Ok(batch) => {
                        write_u8(&mut writer, STATUS_OK)?;
                        write_i64(&mut writer, batch.next_usn)?;
                        write_u32(&mut writer, batch.records.len() as u32)?;
                        for rec in &batch.records {
                            write_u64(&mut writer, rec.frn)?;
                            write_u64(&mut writer, rec.parent_frn)?;
                            write_i64(&mut writer, rec.usn)?;
                            write_u32(&mut writer, rec.reason)?;
                            write_u32(&mut writer, rec.attributes)?;
                            write_bytes16(&mut writer, &rec.name)?;
                        }
                        writer.flush()?;
                    }
                    Err(e) => write_error_frame(&mut writer, &e)?,
                }
            }
            _ => {
                write_error_frame(
                    &mut writer,
                    &io::Error::new(io::ErrorKind::InvalidInput, "Unknown NTFS service opcode"),
                )?;
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Named Pipe Client & Unified NtfsSource (DirectAdmin OR Service)
// ---------------------------------------------------------------------------

pub struct NtfsServiceClient {
    reader: BufReader<File>,
    writer: BufWriter<File>,
}

impl NtfsServiceClient {
    pub fn connect() -> io::Result<Self> {
        Self::connect_named(PIPE_NAME, 1_500)
    }

    pub fn connect_named(pipe_name: &str, timeout_ms: u32) -> io::Result<Self> {
        const GENERIC_READ: u32 = 0x8000_0000;
        const GENERIC_WRITE: u32 = 0x4000_0000;
        const OPEN_EXISTING: u32 = 3;
        const ERROR_PIPE_BUSY: i32 = 231;

        let wide = wide_null(pipe_name);
        let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
        loop {
            let h = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    ptr::null(),
                    OPEN_EXISTING,
                    0,
                    ptr::null_mut(),
                )
            };
            if h != INVALID_HANDLE_VALUE && !h.is_null() {
                let file = unsafe { File::from_raw_handle(h) };
                let read_file = file.try_clone()?;
                return Ok(Self {
                    reader: BufReader::with_capacity(256 * 1024, read_file),
                    writer: BufWriter::with_capacity(16 * 1024, file),
                });
            }
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_PIPE_BUSY) && Instant::now() < deadline {
                let remaining = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .min(500) as u32;
                unsafe { WaitNamedPipeW(wide.as_ptr(), remaining.max(1)) };
                continue;
            }
            return Err(err);
        }
    }

    fn send_request(&mut self, op: u8, payload: &[u8]) -> io::Result<()> {
        self.writer.write_all(PROTOCOL_MAGIC)?;
        write_u8(&mut self.writer, op)?;
        write_u32(&mut self.writer, payload.len() as u32)?;
        self.writer.write_all(payload)?;
        self.writer.flush()
    }

    pub fn ping(&mut self) -> io::Result<(u32, u32)> {
        self.send_request(OP_PING, &[])?;
        let status = read_u8(&mut self.reader)?;
        if status != STATUS_OK {
            return Err(read_error_frame(&mut self.reader));
        }
        let ver = read_u32(&mut self.reader)?;
        let pid = read_u32(&mut self.reader)?;
        Ok((ver, pid))
    }

    pub fn query_volume(&mut self, drive: &str) -> io::Result<VolumeSnapshotInfo> {
        let mut payload = Vec::with_capacity(16);
        write_str16(&mut payload, drive)?;
        self.send_request(OP_QUERY_VOLUME, &payload)?;
        let status = read_u8(&mut self.reader)?;
        if status != STATUS_OK {
            return Err(read_error_frame(&mut self.reader));
        }
        read_volume_info(&mut self.reader)
    }

    pub fn enum_mft(
        &mut self,
        drive: &str,
        mut on_record: impl FnMut(u64, u64, u32, &[u8]) -> io::Result<()>,
    ) -> io::Result<(VolumeSnapshotInfo, Journal)> {
        let mut payload = Vec::with_capacity(16);
        write_str16(&mut payload, drive)?;
        self.send_request(OP_ENUM_MFT, &payload)?;
        let status = read_u8(&mut self.reader)?;
        if status != STATUS_OK {
            return Err(read_error_frame(&mut self.reader));
        }
        let info = read_volume_info(&mut self.reader)?;
        let mut chunk_buf = Vec::with_capacity(PIPE_CHUNK_TARGET_BYTES + 1024);
        loop {
            let tag = read_u8(&mut self.reader)?;
            match tag {
                CHUNK_DATA => {
                    let len = read_u32(&mut self.reader)? as usize;
                    if len > 8 * 1024 * 1024 {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "Oversized MFT chunk"));
                    }
                    chunk_buf.resize(len, 0);
                    self.reader.read_exact(&mut chunk_buf)?;
                    let mut pos = 0usize;
                    while pos < chunk_buf.len() {
                        if pos + 22 > chunk_buf.len() {
                            return Err(io::Error::new(io::ErrorKind::InvalidData, "Truncated MFT record"));
                        }
                        let frn = u64::from_le_bytes(chunk_buf[pos..pos + 8].try_into().unwrap());
                        let parent_frn = u64::from_le_bytes(chunk_buf[pos + 8..pos + 16].try_into().unwrap());
                        let attrs = u32::from_le_bytes(chunk_buf[pos + 16..pos + 20].try_into().unwrap());
                        let nlen = u16::from_le_bytes(chunk_buf[pos + 20..pos + 22].try_into().unwrap()) as usize;
                        pos += 22;
                        if pos + nlen > chunk_buf.len() {
                            return Err(io::Error::new(io::ErrorKind::InvalidData, "Truncated MFT name"));
                        }
                        on_record(frn, parent_frn, attrs, &chunk_buf[pos..pos + nlen])?;
                        pos += nlen;
                    }
                }
                CHUNK_END => {
                    let id = read_u64(&mut self.reader)?;
                    let first = read_i64(&mut self.reader)?;
                    let next = read_i64(&mut self.reader)?;
                    let lowest_valid = read_i64(&mut self.reader)?;
                    return Ok((info, Journal { id, first, next, lowest_valid }));
                }
                STATUS_ERR => return Err(read_error_frame(&mut self.reader)),
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Unknown MFT chunk tag",
                    ));
                }
            }
        }
    }

    pub fn read_usn(
        &mut self,
        drive: &str,
        journal_id: u64,
        start_usn: i64,
        reason_mask: u32,
        wait_ms: u32,
    ) -> io::Result<UsnStreamBatch> {
        let mut payload = Vec::with_capacity(48);
        write_str16(&mut payload, drive)?;
        write_u64(&mut payload, journal_id)?;
        write_i64(&mut payload, start_usn)?;
        write_u32(&mut payload, reason_mask)?;
        write_u32(&mut payload, wait_ms.min(MAX_WAIT_MS))?;
        self.send_request(OP_READ_USN, &payload)?;
        let status = read_u8(&mut self.reader)?;
        if status != STATUS_OK {
            return Err(read_error_frame(&mut self.reader));
        }
        let next_usn = read_i64(&mut self.reader)?;
        let count = read_u32(&mut self.reader)? as usize;
        if count > 65_536 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Oversized USN batch"));
        }
        let mut records = Vec::with_capacity(count);
        for _ in 0..count {
            let frn = read_u64(&mut self.reader)?;
            let parent_frn = read_u64(&mut self.reader)?;
            let usn = read_i64(&mut self.reader)?;
            let reason = read_u32(&mut self.reader)?;
            let attributes = read_u32(&mut self.reader)?;
            let name = read_bytes16(&mut self.reader)?;
            records.push(UsnStreamRecord {
                frn,
                parent_frn,
                usn,
                reason,
                attributes,
                name,
            });
        }
        Ok(UsnStreamBatch { next_usn, records })
    }
}

/// Unified Everything-grade NTFS metadata source.
/// Uses direct in-process `Reader` when already elevated, otherwise connects to
/// `FilesMateNtfsService` over the local read-only Named Pipe.
pub enum NtfsSource {
    Direct {
        reader: Reader,
        usn_buf: Vec<u8>,
    },
    Service {
        client: NtfsServiceClient,
        drive: String,
    },
}

impl NtfsSource {
    pub fn open(drive_root: &Path) -> io::Result<Self> {
        let letter = validate_drive_root(&drive_root.to_string_lossy())?;
        let drive = format!("{}:\\", letter as char);
        let volume = ntfs::volume(Path::new(&drive))?;
        if !volume.filesystem.eq_ignore_ascii_case("NTFS") {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "NTFS volume required"));
        }
        if crate::elevation::is_elevated()
            && let Ok(reader) = Reader::open_overlapped(Path::new(&drive))
        {
            return Ok(Self::Direct {
                reader,
                usn_buf: Vec::new(),
            });
        }
        let client = NtfsServiceClient::connect()?;
        Ok(Self::Service { client, drive })
    }

    pub fn query_volume(&mut self) -> io::Result<VolumeSnapshotInfo> {
        match self {
            Self::Direct { reader, .. } => {
                let (journal, capacity) = reader.journal_with_capacity()?;
                let root_frn = reader.root_frn()?;
                Ok(VolumeSnapshotInfo {
                    volume: reader.volume.clone(),
                    root_frn,
                    journal,
                    capacity,
                })
            }
            Self::Service { client, drive } => client.query_volume(drive),
        }
    }

    pub fn enum_mft(
        &mut self,
        stop_event: Option<*mut c_void>,
        mut on_record: impl FnMut(u64, u64, u32, &[u8]) -> io::Result<()>,
    ) -> io::Result<(VolumeSnapshotInfo, Journal)> {
        match self {
            Self::Direct { reader, .. } => {
                let (journal, capacity) = reader.journal_with_capacity()?;
                let root_frn = reader.root_frn()?;
                let info = VolumeSnapshotInfo {
                    volume: reader.volume.clone(),
                    root_frn,
                    journal,
                    capacity,
                };
                let mut name_buf = Vec::with_capacity(256);
                reader.enumerate_raw(
                    i64::MAX,
                    stop_event,
                    || Ok(()),
                    |frn, parent_frn, attrs, units| {
                        if encode_utf16_compact(units, &mut name_buf) {
                            on_record(frn, parent_frn, attrs, &name_buf)?;
                        }
                        Ok(())
                    },
                )?;
                let end_journal = reader.journal()?;
                Ok((info, end_journal))
            }
            Self::Service { client, drive } => client.enum_mft(drive, on_record),
        }
    }

    pub fn read_usn(
        &mut self,
        journal_id: u64,
        start_usn: i64,
        reason_mask: u32,
        wait_ms: u32,
        stop_event: Option<*mut c_void>,
    ) -> io::Result<UsnStreamBatch> {
        match self {
            Self::Direct { reader, usn_buf } => {
                let mut records = Vec::new();
                let mut name_buf = Vec::with_capacity(256);
                let next_usn = reader.read_usn_raw(
                    start_usn,
                    journal_id,
                    reason_mask,
                    wait_ms.min(MAX_WAIT_MS),
                    stop_event,
                    usn_buf,
                    |frn, parent_frn, usn, reason, attributes, units| {
                        if encode_utf16_compact(units, &mut name_buf) {
                            records.push(UsnStreamRecord {
                                frn,
                                parent_frn,
                                usn,
                                reason,
                                attributes,
                                name: name_buf.clone(),
                            });
                        }
                        Ok(())
                    },
                )?;
                Ok(UsnStreamBatch { next_usn, records })
            }
            Self::Service { client, drive } => {
                client.read_usn(drive, journal_id, start_usn, reason_mask, wait_ms)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Service Status Probe, SCM Install / Uninstall, and Windows Service Entry
// ---------------------------------------------------------------------------

pub fn probe_status() -> ServiceStatus {
    if let Ok(mut client) = NtfsServiceClient::connect_named(PIPE_NAME, 150)
        && let Ok((PROTOCOL_VERSION, pid)) = client.ping()
    {
        return ServiceStatus::Running { pid };
    }
    if crate::elevation::is_elevated() {
        return ServiceStatus::DirectAdmin;
    }
    const SC_MANAGER_CONNECT: u32 = 0x0001;
    const SERVICE_QUERY_STATUS: u32 = 0x0004;
    const SERVICE_RUNNING: u32 = 0x0000_0004;
    let scm = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT) };
    if scm.is_null() {
        return ServiceStatus::NotInstalled;
    }
    let _scm = ScHandleGuard(scm);
    let name_w = wide_null(SERVICE_NAME);
    let svc = unsafe { OpenServiceW(scm, name_w.as_ptr(), SERVICE_QUERY_STATUS) };
    if svc.is_null() {
        return ServiceStatus::NotInstalled;
    }
    let _svc = ScHandleGuard(svc);
    let mut st = ServiceStatusRaw {
        service_type: 0,
        current_state: 0,
        controls_accepted: 0,
        win32_exit_code: 0,
        service_specific_exit_code: 0,
        check_point: 0,
        wait_hint: 0,
    };
    if unsafe { QueryServiceStatus(svc, &mut st) } != 0 && st.current_state == SERVICE_RUNNING {
        return ServiceStatus::Running { pid: 0 };
    }
    ServiceStatus::Stopped
}

/// Locate `filesmate-ntfs-service.exe` beside the current executable.
pub fn locate_service_executable() -> Result<PathBuf, String> {
    let current = std::env::current_exe().map_err(|e| format!("无法获取当前程序路径：{e}"))?;
    let dir = current.parent().ok_or("无法定位程序目录")?;
    let candidate = dir.join(SERVICE_EXE_NAME);
    if candidate.is_file() {
        return Ok(candidate);
    }
    Err(format!(
        "未找到 {}，请重新安装或构建 FilesMate 服务组件",
        candidate.display()
    ))
}

fn run_elevated_service_cli(owner_hwnd: isize, arg: &str) -> Result<(), String> {
    use windows::{
        Win32::{
            Foundation::{CloseHandle as WinClose, ERROR_CANCELLED, HWND, WAIT_OBJECT_0},
            System::Threading::{GetExitCodeProcess, WaitForSingleObject},
            UI::{
                Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
                WindowsAndMessaging::SW_HIDE,
            },
        },
        core::{PCWSTR, w},
    };
    let exe = locate_service_executable()?;
    if crate::elevation::is_elevated() {
        return match arg {
            "--install" => install_and_start_service(&exe),
            "--uninstall" => uninstall_service(),
            _ => Err("不支持的服务控制参数".into()),
        };
    }
    let exe_w = wide_null(&exe.to_string_lossy());
    let arg_w = wide_null(arg);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        hwnd: if owner_hwnd != 0 {
            HWND(owner_hwnd as *mut _)
        } else {
            HWND::default()
        },
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe_w.as_ptr()),
        lpParameters: PCWSTR(arg_w.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut sei) }.is_err() {
        let last = io::Error::last_os_error();
        if last.raw_os_error() == Some(ERROR_CANCELLED.0 as i32) {
            return Err("已取消管理员授权".into());
        }
        return Err(format!("无法启动 NTFS 服务安装程序：{last}"));
    }
    let proc_handle = sei.hProcess;
    if !proc_handle.is_invalid() {
        let wait = unsafe { WaitForSingleObject(proc_handle, 20_000) };
        let mut exit_code = 1u32;
        if wait == WAIT_OBJECT_0 {
            let _ = unsafe { GetExitCodeProcess(proc_handle, &mut exit_code) };
        }
        let _ = unsafe { WinClose(proc_handle) };
        if wait != WAIT_OBJECT_0 {
            return Err("NTFS 服务操作超时".into());
        }
        if exit_code != 0 {
            return Err(format!("NTFS 服务配置失败（退出码 {exit_code}）"));
        }
    }
    Ok(())
}

/// Prompt UAC once to install and start `FilesMateNtfsService` (`LocalSystem`, auto-start).
pub fn install_and_start_elevated(owner_hwnd: isize) -> Result<(), String> {
    run_elevated_service_cli(owner_hwnd, "--install")
}

/// Prompt UAC once to stop and uninstall `FilesMateNtfsService`.
pub fn uninstall_elevated(owner_hwnd: isize) -> Result<(), String> {
    run_elevated_service_cli(owner_hwnd, "--uninstall")
}

/// Return the Admin-protected system installation path for the `LocalSystem` NTFS service binary:
/// `%ProgramData%\FilesMate\NtfsService\filesmate-ntfs-service.exe`.
///
/// Running the `LocalSystem` service from `%ProgramData%` (Admin/SYSTEM write-only) instead of a
/// user-writable `%LOCALAPPDATA%` app directory provides two guarantees:
/// 1. Prevents unprivileged binary tampering of a `LocalSystem` service.
/// 2. Keeps `%LOCALAPPDATA%\Programs\FilesMate\filesmate-ntfs-service.exe` unlocked so all future
///    per-user FilesMate upgrades succeed with ZERO file-lock conflicts and ZERO UAC prompts!
fn installed_service_dir() -> PathBuf {
    let base = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    base.join("FilesMate").join("NtfsService")
}

fn installed_service_exe() -> PathBuf {
    installed_service_dir().join(SERVICE_EXE_NAME)
}

fn create_admin_protected_dir(dir: &Path) -> Result<(), String> {
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("创建服务目录失败（{}）：{e}", parent.display()))?;
    }
    // Protected DACL: SYSTEM Full, Built-in Admins Full, Built-in Users Read+Execute only.
    const DIR_SDDL: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";
    let sddl_w = wide_null(DIR_SDDL);
    let mut sd: *mut c_void = ptr::null_mut();
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl_w.as_ptr(), 1, &mut sd, ptr::null_mut())
    };
    if ok == 0 || sd.is_null() {
        return Err(format!("构造服务目录安全描述符失败：{}", io::Error::last_os_error()));
    }
    struct SdGuard(*mut c_void);
    impl Drop for SdGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { LocalFree(self.0) };
            }
        }
    }
    let _sd = SdGuard(sd);
    let sa = SecurityAttributes {
        length: size_of::<SecurityAttributes>() as u32,
        security_descriptor: sd,
        inherit_handle: 0,
    };
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateDirectoryW(path: *const u16, security: *const SecurityAttributes) -> i32;
    }
    const ERROR_ALREADY_EXISTS: i32 = 183;
    let dir_w = wide_null(&dir.to_string_lossy());
    if unsafe { CreateDirectoryW(dir_w.as_ptr(), &sa) } == 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(ERROR_ALREADY_EXISTS) {
            return Err(format!("创建受保护的服务目录失败：{err}"));
        }
    }
    // Re-apply explicit ACL if directory already existed to ensure non-admins cannot tamper.
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = std::process::Command::new("icacls.exe")
        .arg(dir)
        .args(["/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F", "/grant:r", "*S-1-5-32-544:(OI)(CI)F", "/grant:r", "*S-1-5-32-545:(OI)(CI)RX"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    Ok(())
}

fn stop_existing_service(svc: Handle) {
    const SERVICE_CONTROL_STOP: u32 = 1;
    const SERVICE_STOPPED: u32 = 1;
    let mut st = ServiceStatusRaw {
        service_type: 0,
        current_state: 0,
        controls_accepted: 0,
        win32_exit_code: 0,
        service_specific_exit_code: 0,
        check_point: 0,
        wait_hint: 0,
    };
    unsafe { ControlService(svc, SERVICE_CONTROL_STOP, &mut st) };
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline {
        if unsafe { QueryServiceStatus(svc, &mut st) } != 0 && st.current_state == SERVICE_STOPPED {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Returns `true` if `FilesMateNtfsService` is not yet running or if the deployed
/// `%ProgramData%` binary differs from `candidate_exe`. Returns `false` when the
/// service is already running with identical bytes (so future upgrades need ZERO UAC).
pub fn service_needs_install_or_update(candidate_exe: &Path) -> bool {
    if !matches!(probe_status(), ServiceStatus::Running { .. }) {
        return true;
    }
    let deployed = installed_service_exe();
    match (std::fs::read(candidate_exe), std::fs::read(&deployed)) {
        (Ok(src), Ok(dst)) => src != dst,
        _ => true,
    }
}

/// Install (or update binary path) and start `FilesMateNtfsService`. Requires Administrator rights.
pub fn install_and_start_service(exe_path: &Path) -> Result<(), String> {
    const SC_MANAGER_ALL_ACCESS: u32 = 0x000F_003F;
    const SERVICE_ALL_ACCESS: u32 = 0x000F_01FF;
    const SERVICE_WIN32_OWN_PROCESS: u32 = 0x0000_0010;
    const SERVICE_AUTO_START: u32 = 0x0000_0002;
    const SERVICE_ERROR_NORMAL: u32 = 0x0000_0001;
    const SERVICE_CONFIG_DESCRIPTION: u32 = 1;
    const SERVICE_RUNNING: u32 = 0x0000_0004;
    const ERROR_SERVICE_ALREADY_RUNNING: i32 = 1056;

    if !exe_path.is_absolute() || !exe_path.is_file() {
        return Err("无效的服务可执行文件路径".into());
    }

    let scm = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_ALL_ACCESS) };
    if scm.is_null() {
        return Err(format!("打开服务管理器失败：{}", io::Error::last_os_error()));
    }
    let _scm = ScHandleGuard(scm);

    let name_w = wide_null(SERVICE_NAME);
    let existing = unsafe { OpenServiceW(scm, name_w.as_ptr(), SERVICE_ALL_ACCESS) };

    // Deploy service binary into Admin-protected `%ProgramData%\FilesMate\NtfsService\`.
    let target_dir = installed_service_dir();
    create_admin_protected_dir(&target_dir)?;
    let target_exe = installed_service_exe();
    let needs_copy = match (std::fs::read(exe_path), std::fs::read(&target_exe)) {
        (Ok(src), Ok(dst)) => src != dst,
        (Ok(_), Err(_)) => true,
        (Err(e), _) => return Err(format!("读取服务程序失败：{e}")),
    };
    if needs_copy {
        if !existing.is_null() {
            stop_existing_service(existing);
            thread::sleep(Duration::from_millis(150));
        }
        std::fs::copy(exe_path, &target_exe)
            .map_err(|e| format!("部署服务程序至 {} 失败：{e}", target_exe.display()))?;
    }

    let bin_cmd = format!("\"{}\" --service", target_exe.display());
    let display_w = wide_null(SERVICE_DISPLAY_NAME);
    let bin_w = wide_null(&bin_cmd);
    let desc_w = wide_null(SERVICE_DESCRIPTION);

    let svc = if !existing.is_null() {
        let ok = unsafe {
            ChangeServiceConfigW(
                existing,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                bin_w.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                display_w.as_ptr(),
            )
        };
        if ok == 0 {
            let err = io::Error::last_os_error();
            unsafe { CloseServiceHandle(existing) };
            return Err(format!("更新服务配置失败：{err}"));
        }
        existing
    } else {
        let created = unsafe {
            CreateServiceW(
                scm,
                name_w.as_ptr(),
                display_w.as_ptr(),
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                bin_w.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                ptr::null(), // LocalSystem
                ptr::null(),
            )
        };
        if created.is_null() {
            return Err(format!("创建 NTFS 服务失败：{}", io::Error::last_os_error()));
        }
        created
    };
    let _svc = ScHandleGuard(svc);

    let desc = ServiceDescriptionW {
        description: desc_w.as_ptr(),
    };
    unsafe {
        ChangeServiceConfig2W(
            svc,
            SERVICE_CONFIG_DESCRIPTION,
            (&desc as *const ServiceDescriptionW).cast(),
        );
    }

    if unsafe { StartServiceW(svc, 0, ptr::null()) } == 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(ERROR_SERVICE_ALREADY_RUNNING) {
            return Err(format!("启动 NTFS 服务失败：{err}"));
        }
    }

    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        let mut st = ServiceStatusRaw {
            service_type: 0,
            current_state: 0,
            controls_accepted: 0,
            win32_exit_code: 0,
            service_specific_exit_code: 0,
            check_point: 0,
            wait_hint: 0,
        };
        if unsafe { QueryServiceStatus(svc, &mut st) } != 0 && st.current_state == SERVICE_RUNNING {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(120));
    }
    Err("NTFS 服务启动超时".into())
}

/// Stop and remove `FilesMateNtfsService` and its `%ProgramData%` binary. Requires Administrator rights.
pub fn uninstall_service() -> Result<(), String> {
    const SC_MANAGER_ALL_ACCESS: u32 = 0x000F_003F;
    const SERVICE_ALL_ACCESS: u32 = 0x000F_01FF;
    const ERROR_SERVICE_DOES_NOT_EXIST: i32 = 1060;

    let scm = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_ALL_ACCESS) };
    if scm.is_null() {
        return Err(format!("打开服务管理器失败：{}", io::Error::last_os_error()));
    }
    let _scm = ScHandleGuard(scm);
    let name_w = wide_null(SERVICE_NAME);
    let svc = unsafe { OpenServiceW(scm, name_w.as_ptr(), SERVICE_ALL_ACCESS) };
    if !svc.is_null() {
        let _svc = ScHandleGuard(svc);
        stop_existing_service(svc);
        if unsafe { DeleteService(svc) } == 0 {
            return Err(format!("删除 NTFS 服务失败：{}", io::Error::last_os_error()));
        }
    } else {
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(ERROR_SERVICE_DOES_NOT_EXIST) {
            return Err(format!("打开服务失败：{err}"));
        }
    }
    let target_exe = installed_service_exe();
    let _ = std::fs::remove_file(&target_exe);
    let _ = std::fs::remove_dir(installed_service_dir());
    Ok(())
}

// ---------------------------------------------------------------------------
// Windows Service Control Dispatcher Host (`--service`)
// ---------------------------------------------------------------------------

static SERVICE_STOP_SIGNAL: Mutex<Option<StopSignal>> = Mutex::new(None);
static SERVICE_STATUS_HANDLE: Mutex<usize> = Mutex::new(0);

fn report_scm_state(state: u32, exit_code: u32, wait_hint: u32) {
    const SERVICE_WIN32_OWN_PROCESS: u32 = 0x0000_0010;
    const SERVICE_RUNNING: u32 = 4;
    const SERVICE_ACCEPT_STOP: u32 = 1;
    const SERVICE_ACCEPT_SHUTDOWN: u32 = 4;
    let raw_handle = SERVICE_STATUS_HANDLE.lock().map(|g| *g).unwrap_or(0) as Handle;
    if raw_handle.is_null() {
        return;
    }
    let status = ServiceStatusRaw {
        service_type: SERVICE_WIN32_OWN_PROCESS,
        current_state: state,
        controls_accepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        win32_exit_code: exit_code,
        service_specific_exit_code: 0,
        check_point: 0,
        wait_hint,
    };
    unsafe { SetServiceStatus(raw_handle, &status) };
}

unsafe extern "system" fn service_ctrl_handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    const SERVICE_CONTROL_STOP: u32 = 1;
    const SERVICE_CONTROL_INTERROGATE: u32 = 4;
    const SERVICE_CONTROL_SHUTDOWN: u32 = 5;
    const SERVICE_STOP_PENDING: u32 = 3;
    const NO_ERROR: u32 = 0;
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            report_scm_state(SERVICE_STOP_PENDING, 0, 3_000);
            if let Ok(guard) = SERVICE_STOP_SIGNAL.lock()
                && let Some(sig) = guard.as_ref()
            {
                sig.stop();
            }
            NO_ERROR
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR,
        _ => NO_ERROR,
    }
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut *mut u16) {
    const SERVICE_START_PENDING: u32 = 2;
    const SERVICE_RUNNING: u32 = 4;
    const SERVICE_STOPPED: u32 = 1;

    let name_w = wide_null(SERVICE_NAME);
    let handle = unsafe {
        RegisterServiceCtrlHandlerExW(name_w.as_ptr(), service_ctrl_handler, ptr::null_mut())
    };
    if handle.is_null() {
        return;
    }
    if let Ok(mut guard) = SERVICE_STATUS_HANDLE.lock() {
        *guard = handle as usize;
    }
    report_scm_state(SERVICE_START_PENDING, 0, 3_000);

    let Ok(stop) = StopSignal::new() else {
        report_scm_state(SERVICE_STOPPED, 1, 0);
        return;
    };
    if let Ok(mut guard) = SERVICE_STOP_SIGNAL.lock() {
        *guard = Some(stop.clone());
    }

    report_scm_state(SERVICE_RUNNING, 0, 0);
    let provider = Arc::new(RealNtfsProvider::default());
    let exit_code = if run_pipe_server(PIPE_NAME, provider, stop).is_ok() {
        0
    } else {
        1
    };
    report_scm_state(SERVICE_STOPPED, exit_code, 0);
}

/// Entry point when launched by Windows SCM with `--service`.
pub fn run_windows_service() -> io::Result<()> {
    let name_w = wide_null(SERVICE_NAME);
    let table = [
        ServiceTableEntryW {
            service_name: name_w.as_ptr(),
            service_proc: Some(service_main),
        },
        ServiceTableEntryW {
            service_name: ptr::null(),
            service_proc: None,
        },
    ];
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockNtfsProvider {
        info: VolumeSnapshotInfo,
        mft_entries: Vec<(u64, u64, u32, Vec<u8>)>,
        usn_batch: UsnStreamBatch,
    }

    impl VolumeProvider for MockNtfsProvider {
        fn query_volume(&self, drive: &str) -> io::Result<VolumeSnapshotInfo> {
            let _ = validate_drive_root(drive)?;
            Ok(self.info.clone())
        }

        fn enum_mft(
            &self,
            drive: &str,
            _stop_event: Option<*mut c_void>,
            on_event: &mut dyn FnMut(MftStreamEvent<'_>) -> io::Result<()>,
        ) -> io::Result<Journal> {
            let _ = validate_drive_root(drive)?;
            on_event(MftStreamEvent::Start(&self.info))?;
            for (frn, parent, attrs, name) in &self.mft_entries {
                on_event(MftStreamEvent::Record {
                    frn: *frn,
                    parent_frn: *parent,
                    attrs: *attrs,
                    name,
                })?;
            }
            let mut end = self.info.journal.clone();
            end.next += 128;
            Ok(end)
        }

        fn read_usn(
            &self,
            drive: &str,
            journal_id: u64,
            start_usn: i64,
            _reason_mask: u32,
            _wait_ms: u32,
            _stop_event: Option<*mut c_void>,
        ) -> io::Result<UsnStreamBatch> {
            let _ = validate_drive_root(drive)?;
            if journal_id != self.info.journal.id || start_usn < self.info.journal.first {
                return Err(io::Error::from_raw_os_error(1181));
            }
            Ok(self.usn_batch.clone())
        }
    }

    #[test]
    fn named_pipe_rpc_roundtrips_ping_volume_mft_stream_and_usn() {
        let pipe_name = format!(
            r"\\.\pipe\FilesMateNtfsTest-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        );
        let mut mft_entries = Vec::new();
        for i in 0..8_000u64 {
            let mut name = Vec::new();
            let s = if i % 5 == 0 {
                format!("周杰伦_作品_{i}.flac")
            } else {
                format!("report_2026_{i:05}.pdf")
            };
            let wide: Vec<u16> = s.encode_utf16().collect();
            assert!(encode_utf16_compact(&wide, &mut name));
            mft_entries.push((100 + i, 5, 0x20, name));
        }
        // Include an unpaired surrogate filename to verify lossless roundtrip.
        let mut raw_surrogate = Vec::new();
        assert!(encode_utf16_compact(&[b'x' as u16, 0xD800, b'y' as u16], &mut raw_surrogate));
        assert_eq!(raw_surrogate[0], 0xff);
        mft_entries.push((99_999, 5, 0x20, raw_surrogate.clone()));

        let info = VolumeSnapshotInfo {
            volume: Volume {
                mount: PathBuf::from(r"C:\"),
                guid: r"\\?\Volume{11111111-2222-3333-4444-555555555555}\".into(),
                serial: 0xDEAD_BEEF,
                filesystem: "NTFS".into(),
            },
            root_frn: 5,
            journal: Journal {
                id: 777,
                first: 1000,
                next: 2000,
                lowest_valid: 1000,
            },
            capacity: 32 * 1024 * 1024,
        };
        let usn_batch = UsnStreamBatch {
            next_usn: 2256,
            records: vec![UsnStreamRecord {
                frn: 123456,
                parent_frn: 5,
                usn: 2048,
                reason: 0x0000_0100,
                attributes: 0x20,
                name: b"live_created.txt".to_vec(),
            }],
        };
        let provider = Arc::new(MockNtfsProvider {
            info: info.clone(),
            mft_entries: mft_entries.clone(),
            usn_batch: usn_batch.clone(),
        });

        let stop = StopSignal::new().unwrap();
        let server_stop = stop.clone();
        let server_pipe = pipe_name.clone();
        let server = thread::spawn(move || {
            run_pipe_server(&server_pipe, provider, server_stop).unwrap();
        });

        // Connect and exercise every RPC on the same persistent pipe!
        let mut client = None;
        for _ in 0..40 {
            if let Ok(c) = NtfsServiceClient::connect_named(&pipe_name, 500) {
                client = Some(c);
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        let mut client = client.expect("connect to test NTFS pipe");

        let (ver, pid) = client.ping().unwrap();
        assert_eq!(ver, PROTOCOL_VERSION);
        assert_eq!(pid, std::process::id());

        let q = client.query_volume(r"C:\").unwrap();
        assert_eq!(q, info);

        let mut received = Vec::new();
        let (stream_info, end_journal) = client
            .enum_mft(r"C:\", |frn, parent, attrs, name| {
                received.push((frn, parent, attrs, name.to_vec()));
                Ok(())
            })
            .unwrap();
        assert_eq!(stream_info, info);
        assert_eq!(end_journal.next, info.journal.next + 128);
        assert_eq!(received.len(), mft_entries.len());
        assert_eq!(received.last().unwrap().3, raw_surrogate);

        let got_usn = client.read_usn(r"C:\", 777, 2000, 0x3300, 0).unwrap();
        assert_eq!(got_usn, usn_batch);

        // Verify journal-wrap error preserves Win32 error code 1181 (ERROR_JOURNAL_ENTRY_DELETED).
        let err = client.read_usn(r"C:\", 777, 100, 0x3300, 0).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(1181));

        drop(client);
        stop.stop();
        server.join().unwrap();
    }
}
