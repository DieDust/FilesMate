//! Bounded handle scanning for captured folders and drives.
use super::{native::{Owner, Report}, process, volume236_model as model};
use fm_contracts::{Cancel, LocatedFile};
use std::{
    collections::BTreeMap,
    ffi::c_void,
    fs::{File, OpenOptions},
    os::windows::{ffi::OsStrExt, fs::{MetadataExt, OpenOptionsExt}, io::AsRawHandle},
    path::{Component, Path},
    sync::{
        Arc, Mutex, mpsc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

type Handle = process::Handle;

#[repr(C)]
#[derive(Clone, Copy)]
struct Row {
    _object: usize,
    pid: usize,
    value: usize,
    _access: u32,
    _trace: u16,
    kind: u16,
    _attributes: u32,
    _reserved: u32,
}
const _: () = assert!(std::mem::size_of::<Row>() == 40);

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, data: *mut c_void, length: u32, used: *mut u32) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CloseHandle(handle: Handle) -> i32;
    fn GetCurrentProcess() -> Handle;
    fn DuplicateHandle(source: Handle, value: Handle, target: Handle, out: *mut Handle, access: u32, inherit: i32, flags: u32) -> i32;
    fn GetFileType(handle: Handle) -> u32;
    fn GetFinalPathNameByHandleW(handle: Handle, path: *mut u16, capacity: u32, flags: u32) -> u32;
    fn CompareStringOrdinal(a: *const u16, a_len: i32, b: *const u16, b_len: i32, ignore_case: i32) -> i32;
}

struct Duplicate(Handle);
impl Drop for Duplicate {
    fn drop(&mut self) { unsafe { CloseHandle(self.0); } }
}

fn nt_path(handle: Handle, buffer: &mut Vec<u16>) -> Result<&[u16], u32> {
    // FILE_NAME_OPENED | VOLUME_NAME_NT avoids normalizing each duplicated path.
    loop {
        let length = unsafe { GetFinalPathNameByHandleW(handle, buffer.as_mut_ptr(), buffer.len() as u32, 10) } as usize;
        if length == 0 {
            return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32);
        }
        if length < buffer.len() { return Ok(&buffer[..length]); }
        if length >= 32768 { return Err(206); }
        buffer.resize((length + 1).next_power_of_two().min(32768), 0);
    }
}

fn equal(a: &[u16], b: &[u16]) -> bool {
    a.len() == b.len() && unsafe { CompareStringOrdinal(a.as_ptr(), a.len() as i32, b.as_ptr(), b.len() as i32, 1) } == 2
}

pub(super) fn same_path(a: &Path, b: &Path) -> bool {
    let a: Vec<_> = a.as_os_str().encode_wide().collect();
    let b: Vec<_> = b.as_os_str().encode_wide().collect();
    equal(&a, &b)
}

fn snapshot(cancel: &Cancel, deadline: Instant) -> Result<Vec<u8>, String> {
    let mut size = 1024 * 1024;
    for _ in 0..6 {
        if cancel.is_cancelled() { return Err("cancelled".into()); }
        if Instant::now() >= deadline { return Err("Handle snapshot deadline exceeded".into()); }
        let mut bytes = vec![0u8; size];
        let mut used = 0;
        let status = unsafe { NtQuerySystemInformation(64, bytes.as_mut_ptr().cast(), bytes.len() as u32, &mut used) };
        if status >= 0 {
            if used as usize > bytes.len() { return Err("Invalid handle metadata length".into()); }
            bytes.truncate(used as usize);
            model::table_count(&bytes).map_err(str::to_owned)?;
            return Ok(bytes);
        }
        if !matches!(status as u32, 0xc0000004 | 0xc0000023) {
            return Err(format!("Handle metadata unavailable (NTSTATUS 0x{:08x})", status as u32));
        }
        size = size.saturating_mul(2).max(used as usize + 65536);
        if size > model::MAX_SNAPSHOT { return Err("Handle metadata budget exceeded".into()); }
    }
    Err("Handle table changed too quickly; retry query".into())
}

struct Scope {
    target: LocatedFile,
    handle: File,
    native_prefix: Vec<u16>,
    dos_prefix: Vec<u16>,
}
impl Scope {
    fn open(target: &LocatedFile, buffer: &mut Vec<u16>) -> Result<Self, String> {
        let options = std::fs::symlink_metadata(&target.path).map_err(|error| error.to_string())?;
        if !options.is_dir() || options.file_attributes() & 0x400 != 0 {
            return Err("Expected a local folder without reparse points".into());
        }
        let handle = OpenOptions::new().access_mode(0).share_mode(7).custom_flags(0x02200000)
            .open(&target.path).map_err(|error| error.to_string())?;
        if fm_platform_windows::identity(&handle).map_err(|error| error.to_string())? != target.id {
            return Err("Folder identity changed before query".into());
        }
        let native_prefix = nt_path(handle.as_raw_handle(), buffer)
            .map_err(|code| format!("Folder mapping unavailable: {code}"))?.to_vec();
        Ok(Self { target: target.clone(), handle, native_prefix, dos_prefix: target.path.as_os_str().encode_wide().collect() })
    }

    fn disk_reference(&self, name: &[u16]) -> Option<String> {
        let relative = model::relative(name, &self.native_prefix, equal)?;
        if relative.is_empty() { return Some(self.target.path.to_string_lossy().into_owned()); }
        let relative = String::from_utf16(relative).ok()?;
        let suffix = Path::new(&relative);
        if relative.contains('\0') || suffix.components().any(|part| !matches!(part, Component::Normal(_))) {
            return None;
        }
        Some(self.target.path.join(suffix).to_string_lossy().into_owned())
    }

    fn contains_dos(&self, path: &[u16]) -> bool {
        model::relative(path, &self.dos_prefix, equal).is_some()
    }
}

const QUERY_LANES: usize = 6;
const QUERY_IDLE: Duration = Duration::from_millis(450);
const MAX_CHECKED: usize = 250_000;

#[derive(Default)]
struct Scan {
    owner: Option<Owner>,
    checked: bool,
    restricted: bool,
    unavailable: bool,
    unresolved: usize,
    limited: bool,
}

enum Progress {
    Owner(Owner),
    Finished(Scan),
}

struct ScanContext {
    scopes: Vec<Scope>,
    deadline: Instant,
    budget: AtomicUsize,
    stop: Cancel,
    volume: bool,
}

impl ScanContext {
    fn expired(&self) -> bool {
        self.stop.is_cancelled() || Instant::now() >= self.deadline
    }
}

fn publish_owner(
    scan: &mut Scan, source: &process::Process, pid: u32, image: &str,
    path: String, bytes: &mut usize, events: &mpsc::Sender<Progress>,
) {
    let first = scan.owner.is_none();
    let owner = scan.owner.get_or_insert_with(|| {
        let mut owner = process::owner(source.0, pid, image.to_owned());
        owner.can_end = process::available(&owner);
        owner
    });
    if !model::append_reference(bytes, &mut owner.references, path) {
        scan.limited = true;
    }
    if first {
        let _ = events.send(Progress::Owner(owner.clone()));
    }
}

fn scan_process(pid: u32, handles: Vec<usize>, context: &ScanContext, events: &mpsc::Sender<Progress>) -> Scan {
    let mut scan = Scan::default();
    if pid <= 4 {
        scan.restricted = true;
        return scan;
    }
    let (source, can_duplicate) = match process::open(pid, 0x40) {
        Ok(source) => (source, true),
        Err(_) => match process::open(pid, 0) {
            Ok(source) => {
                scan.restricted = true;
                (source, false)
            }
            Err(error) => {
                scan.restricted = error.raw_os_error() == Some(5);
                scan.unavailable = !scan.restricted;
                return scan;
            }
        },
    };
    scan.checked = true;
    let image = process::image(source.0, &mut vec![0; 512])
        .unwrap_or_else(|_| "Process details unavailable".into());
    let image_path: Vec<_> = image.encode_utf16().collect();
    let mut used = image.len();
    if context.scopes.iter().any(|scope| scope.contains_dos(&image_path)) {
        publish_owner(&mut scan, &source, pid, &image, image.clone(), &mut used, events);
    }

    let me = unsafe { GetCurrentProcess() };
    let mut path_buffer = vec![0u16; 512];
    for value in handles.into_iter().filter(|_| can_duplicate) {
        if context.expired() || context.budget.fetch_add(1, Ordering::Relaxed) >= MAX_CHECKED {
            break;
        }
        let mut duplicate = std::ptr::null_mut();
        if value == 0 || value > isize::MAX as usize
            || unsafe { DuplicateHandle(source.0, value as Handle, me, &mut duplicate, 0, 0, 2) } == 0
        {
            scan.unresolved += 1;
            continue;
        }
        let duplicate = Duplicate(duplicate);
        match model::disk_type(unsafe { GetFileType(duplicate.0) }) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(()) => { scan.unresolved += 1; continue; }
        }
        let Ok(name) = nt_path(duplicate.0, &mut path_buffer) else {
            scan.unresolved += 1;
            continue;
        };
        if let Some(path) = context.scopes.iter().find_map(|scope| scope.disk_reference(name)) {
            publish_owner(&mut scan, &source, pid, &image, path, &mut used, events);
        }
    }

    if !context.volume && let Some(owner) = &mut scan.owner && owner.created != 0 {
        super::modules::visit(pid, &context.stop, context.deadline, |module| {
            if context.scopes.iter().any(|scope| scope.contains_dos(module))
                && !equal(module, &image_path)
                && let Ok(path) = String::from_utf16(module)
                && !model::append_reference(&mut used, &mut owner.modules, path)
            {
                scan.limited = true;
            }
        });
    }
    scan
}

fn admit_owner(owners: &mut BTreeMap<u32, Owner>, owner: Owner, bytes: &mut usize, coverage: &mut model::Coverage) {
    let size = |owner: &Owner| owner.image.len() + owner.references.iter().chain(&owner.modules)
        .map(String::len).sum::<usize>();
    let old_size = owners.get(&owner.pid).map_or(0, size);
    let next_size = *bytes - old_size + size(&owner);
    if (owners.len() >= 256 && old_size == 0) || next_size > model::MAX_REFERENCES_BYTES {
        coverage.references_limited = true;
        return;
    }
    *bytes = next_size;
    owners.insert(owner.pid, owner);
}

// An individual native handle query can block in a filesystem driver. This
// pool lives only in the disposable query process. Completed rows survive a
// blocked lane, and process exit retires any remaining native calls.
fn scan_handles(
    processes: BTreeMap<u32, Vec<usize>>, scopes: Vec<Scope>, volume: bool,
    cancel: &Cancel, deadline: Instant, report: &mut Report,
) -> Result<(), String> {
    let count = processes.len();
    let queue = Arc::new(Mutex::new(processes.into_iter().collect::<Vec<_>>()));
    let context = Arc::new(ScanContext { scopes, deadline, budget: AtomicUsize::new(0), stop: Cancel::default(), volume });
    let (send, receive) = mpsc::channel();
    let mut started = 0;
    for number in 0..QUERY_LANES.min(count) {
        let queue = queue.clone();
        let context = context.clone();
        let send = send.clone();
        if thread::Builder::new().name(format!("lock-scan-{number}")).stack_size(256 * 1024).spawn(move || {
            while !context.expired() {
                let job = queue.lock().unwrap_or_else(|error| error.into_inner()).pop();
                let Some((pid, handles)) = job else { return; };
                let result = scan_process(pid, handles, &context, &send);
                if send.send(Progress::Finished(result)).is_err() { return; }
            }
        }).is_ok() {
            started += 1;
        }
    }
    drop(send);
    if count != 0 && started == 0 {
        return Err("Could not start the owner scan".into());
    }
    let mut completed = 0;
    let mut owners = BTreeMap::new();
    let mut bytes = 0;
    let mut last_progress = Instant::now();
    while completed < count && !cancel.is_cancelled() && Instant::now() < deadline {
        match receive.recv_timeout(Duration::from_millis(30)) {
            Ok(Progress::Owner(owner)) => {
                admit_owner(&mut owners, owner, &mut bytes, &mut report.coverage);
                last_progress = Instant::now();
            }
            Ok(Progress::Finished(scan)) => {
                completed += 1;
                report.coverage.processes_checked += usize::from(scan.checked);
                report.coverage.processes_unavailable += usize::from(scan.unavailable);
                report.coverage.processes_restricted += usize::from(scan.restricted);
                report.coverage.unresolved_handles += scan.unresolved;
                report.coverage.references_limited |= scan.limited;
                if let Some(owner) = scan.owner {
                    admit_owner(&mut owners, owner, &mut bytes, &mut report.coverage);
                }
                last_progress = Instant::now();
            }
            Err(mpsc::RecvTimeoutError::Timeout) if last_progress.elapsed() < QUERY_IDLE => {}
            Err(_) => break,
        }
    }
    context.stop.cancel();
    report.cancelled = cancel.is_cancelled();
    let attempts = context.budget.load(Ordering::Relaxed);
    report.coverage.handles_checked = attempts.min(MAX_CHECKED);
    report.coverage.truncated |= completed != count || attempts >= MAX_CHECKED || Instant::now() >= deadline;
    report.scanned = report.coverage.handles_checked;
    report.partial = report.cancelled || report.coverage.truncated || report.coverage.processes_restricted > 0
        || report.coverage.processes_unavailable > 0 || report.coverage.unresolved_handles > 0;
    report.owners = owners.into_values().collect();
    for scope in &context.scopes {
        if fm_platform_windows::identity(&scope.handle).map_err(|error| error.to_string())? != scope.target.id {
            return Err("Folder identity changed during query".into());
        }
    }
    Ok(())
}

pub(super) fn query(root: &LocatedFile, cancel: &Cancel) -> Result<Report, String> {
    if !super::path_policy::normalize(&root.path)?.1 { return Err("Expected a local drive root".into()); }
    query_folders(std::slice::from_ref(root), true, cancel)
}

pub(super) fn query_folders(targets: &[LocatedFile], volume: bool, cancel: &Cancel) -> Result<Report, String> {
    let mut report = Report { targets: targets.to_vec(), ..Default::default() };
    report.coverage.volume = volume;
    let mut path_buffer = vec![0u16; 512];
    let scopes = targets.iter().map(|target| Scope::open(target, &mut path_buffer)).collect::<Result<Vec<_>, _>>()?;
    let deadline = Instant::now() + Duration::from_secs(4);
    let bytes = match snapshot(cancel, deadline) {
        Ok(bytes) => bytes,
        Err(_) if cancel.is_cancelled() => {
            report.cancelled = true;
            report.partial = true;
            return Ok(report);
        }
        Err(error) => return Err(error),
    };
    let count = model::table_count(&bytes).map_err(str::to_owned)?;
    let rows = (0..count).map(|index| unsafe {
        std::ptr::read_unaligned(bytes.as_ptr().add(16 + index * 40).cast::<Row>())
    });
    let worker_pid = std::process::id() as usize;
    let own_file = scopes[0].handle.as_raw_handle() as usize;
    let file_kind = rows.clone().find(|row| row.pid == worker_pid && row.value == own_file)
        .map(|row| row.kind).filter(|kind| *kind != 0).ok_or("Cannot identify native file-handle type")?;

    let mut processes = BTreeMap::<u32, Vec<usize>>::new();
    for row in rows {
        if row.pid == worker_pid { continue; }
        let Ok(pid) = u32::try_from(row.pid) else { continue; };
        if processes.len() >= model::MAX_PROCESSES && !processes.contains_key(&pid) {
            report.coverage.truncated = true;
            break;
        }
        let handles = processes.entry(pid).or_default();
        if row.kind == file_kind { handles.push(row.value); }
    }
    report.coverage.processes_seen = processes.len();
    report.coverage.handles_seen = processes.values().map(Vec::len).sum();

    scan_handles(processes, scopes, volume, cancel, deadline, &mut report)?;
    Ok(report)
}
