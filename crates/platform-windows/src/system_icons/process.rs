use super::{
    IconKey, Pixels,
    model::{HEADER, MAGIC, MAX_REQUEST, decode},
    native,
};
use fm_contracts::Cancel;
use std::{
    io::{self, Read, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Child, Command, Stdio},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
    },
};

const FLAG: &str = "--fm-system-icon-v1";
pub const MAX_RESOURCE_BATCH: usize = 8;
const MAX_BATCH_REQUEST: usize = MAX_REQUEST * MAX_RESOURCE_BATCH;
const CIRCUIT_COOLDOWN: Duration = Duration::from_secs(15);
static CIRCUIT_EPOCH: OnceLock<Instant> = OnceLock::new();
static CIRCUIT_UNTIL_MS: AtomicU64 = AtomicU64::new(0);

fn circuit_now_ms() -> u64 {
    let base = CIRCUIT_EPOCH.get_or_init(Instant::now);
    base.elapsed().as_millis().min(u64::MAX as u128) as u64
}

fn circuit_open() -> bool {
    let until = CIRCUIT_UNTIL_MS.load(Ordering::Acquire);
    until != 0 && circuit_now_ms() < until
}

fn trip_circuit() {
    let until = circuit_now_ms().saturating_add(CIRCUIT_COOLDOWN.as_millis() as u64);
    CIRCUIT_UNTIL_MS.store(until.max(1), Ordering::Release);
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn PeekNamedPipe(
        pipe: *mut std::ffi::c_void,
        buffer: *mut std::ffi::c_void,
        size: u32,
        read: *mut u32,
        available: *mut u32,
        left: *mut u32,
    ) -> i32;
}
struct Job(HANDLE);
// Windows kernel job handles support cross-thread use; Arc owns the sole close.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}
impl Job {
    fn bind(child: &Child) -> io::Result<Self> {
        let job = Self(unsafe { CreateJobObjectW(None, None) }.map_err(io::Error::other)?);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        // Unlike the native menu host, icon extraction must never launch apps.
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        limits.ProcessMemoryLimit = 256 * 1024 * 1024;
        unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as _,
                std::mem::size_of_val(&limits) as u32,
            )
        }
        .map_err(io::Error::other)?;
        unsafe { AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())) }.map_err(io::Error::other)?;
        Ok(job)
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct Watchdog {
    cancel: mpsc::SyncSender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Watchdog {
    fn start(job: Arc<Job>, query_cancel: Cancel, timeout: Duration) -> io::Result<Self> {
        let (cancel, receive) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("fm-icon-deadline".into())
            .spawn(move || {
                let deadline=Instant::now()+timeout;
                loop {
                    if query_cancel.is_cancelled()||Instant::now()>=deadline {
                        let _=unsafe {TerminateJobObject(job.0,2)};break;
                    }
                    match receive.recv_timeout(Duration::from_millis(20)) {
                        Ok(())|Err(mpsc::RecvTimeoutError::Disconnected)=>break,
                        Err(mpsc::RecvTimeoutError::Timeout)=>{},
                    }
                }
            })?;
        Ok(Self {
            cancel,
            thread: Some(thread),
        })
    }
}
impl Drop for Watchdog {
    fn drop(&mut self) {
        let _ = self.cancel.try_send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Called only by the bounded background broker, never by the UI renderer.
pub fn extract_isolated(key: &IconKey) -> io::Result<Pixels> {
    extract_isolated_cancellable(key,&Cancel::default())
}
pub fn extract_isolated_cancellable(key:&IconKey,cancel:&Cancel)->io::Result<Pixels> {
    key.validate()?;
    if key.packaged.is_some() || key.location.is_some() {
        return extract_resource_batch(std::slice::from_ref(key), cancel)?
            .pop().flatten().ok_or_else(|| io::Error::other("Shell icon unavailable"));
    }
    let request = key.file.as_ref().map(serde_json::to_vec).transpose().map_err(io::Error::other)?;
    if request.as_ref().is_some_and(|bytes| bytes.len() > MAX_REQUEST) {
        return Err(io::Error::other("Icon request exceeded budget"));
    }
    let kind = if key.is_resource() { "resource" } else if key.directory { "directory" } else { "file" };
    let frame = exchange(kind, key.pixels, &key.extension, request.as_deref(), frame_size(key), cancel)?;
    decode(&frame, key)
}

/// Read a screenful of local resource icons in one bounded, disposable process.
pub fn extract_resource_batch(keys: &[IconKey], cancel: &Cancel) -> io::Result<Vec<Option<Pixels>>> {
    validate_batch(keys)?;
    let request = serde_json::to_vec(keys).map_err(io::Error::other)?;
    if request.len() > MAX_BATCH_REQUEST { return Err(io::Error::other("Icon batch request exceeded budget")); }
    let output_limit = keys.iter().map(|key| 4 + frame_size(key)).sum();
    let frame = exchange("resource-batch", 0, "", Some(&request), output_limit, cancel)?;
    decode_batch(&frame, keys)
}

fn validate_batch(keys: &[IconKey]) -> io::Result<()> {
    if keys.is_empty() || keys.len() > MAX_RESOURCE_BATCH || keys.iter().any(|key| !key.is_resource()) {
        return Err(io::Error::other("Invalid resource icon batch"));
    }
    keys.iter().try_for_each(IconKey::validate)
}

fn frame_size(key: &IconKey) -> usize {
    HEADER + key.pixels as usize * key.pixels as usize * 4
}

fn decode_batch(mut bytes: &[u8], keys: &[IconKey]) -> io::Result<Vec<Option<Pixels>>> {
    let mut results = Vec::with_capacity(keys.len());
    for key in keys {
        let mut length = [0; 4];
        bytes.read_exact(&mut length)?;
        let length = u32::from_le_bytes(length) as usize;
        if length == 0 {
            results.push(None);
        } else {
            let (frame, rest) = bytes.split_at_checked(length).ok_or_else(|| io::Error::other("Incomplete resource icon batch"))?;
            results.push(Some(decode(frame, key)?));
            bytes = rest;
        }
    }
    if !bytes.is_empty() { return Err(io::Error::other("Extra resource icon batch data")); }
    Ok(results)
}

fn exchange(kind: &str, edge: u16, extension: &str, request: Option<&[u8]>, output_limit: usize,
    cancel: &Cancel) -> io::Result<Vec<u8>> {
    if cancel.is_cancelled(){return Err(io::Error::new(io::ErrorKind::Interrupted,"Icon request cancelled"));}
    if circuit_open() {
        return Err(io::Error::other("Icon helper temporarily cooling down after slow termination"));
    }
    let timeout = if kind == "resource-batch" {
        Duration::from_secs(4)
    } else {
        Duration::from_secs(2)
    };
    let mut child = Command::new(crate::process_lifetime::preview_worker_executable()?)
        .arg(FLAG)
        .arg(kind)
        .arg(edge.to_string())
        .arg(extension)
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let job = match Job::bind(&child) {
        Ok(job) => Some(Arc::new(job)),
        Err(error) => {
            let _ = child.kill();
            if !stop_confirmed(&mut child) {
                trip_circuit();
            }
            return Err(error);
        }
    };
    let result = (|| {
        // A separate watchdog enforces the Job deadline even if a synchronous
        // pipe API blocks. At most one watchdog exists per broker worker.
        let _watchdog = Watchdog::start(job.as_ref().unwrap().clone(), cancel.clone(), timeout)?;
        if cancel.is_cancelled(){return Err(io::Error::new(io::ErrorKind::Interrupted,"Icon request cancelled before authorization"));}
        // Helper blocks before Shell lookup until it is inside the restrictive Job.
        let mut input=child.stdin.take().ok_or_else(||io::Error::other("Missing icon input"))?;
        input.write_all(&[1])?;
        if let Some(request) = request {
            input.write_all(&(request.len() as u32).to_le_bytes())?;
            input.write_all(request)?;
        }
        drop(input);
        let mut output = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("Missing icon output"))?;
        let deadline = Instant::now() + timeout;
        let mut frame = Vec::with_capacity(output_limit);
        loop {
            if cancel.is_cancelled(){return Err(io::Error::new(io::ErrorKind::Interrupted,"Icon request cancelled"));}
            if Instant::now() >= deadline {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "System icon helper timed out"));
            }
            let mut available = 0;
            let readable = unsafe {
                PeekNamedPipe(
                    output.as_raw_handle(),
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    &mut available,
                    std::ptr::null_mut(),
                )
            } != 0;
            if readable && available > 0 {
                let mut buffer = [0; 4096];
                let length = (available as usize).min(buffer.len());
                let read = output.read(&mut buffer[..length])?;
                if frame.len() + read > output_limit {
                    return Err(io::Error::other("Icon helper output exceeded budget"));
                }
                frame.extend_from_slice(&buffer[..read]);
                continue;
            }
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    return Err(io::Error::other("System icon helper failed"));
                }
                // The helper can finish between PeekNamedPipe and try_wait.
                let remaining = (output_limit - frame.len()) as u64;
                output.take(remaining + 1).read_to_end(&mut frame)?;
                if frame.len() > output_limit {
                    return Err(io::Error::other("Icon helper output exceeded budget"));
                }
                return Ok(frame);
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    })();
    // Closing the job kills a timed-out handler and denies descendant escape.
    if result.is_err() {
        if let Some(job_ref) = &job {
            let _ = unsafe { TerminateJobObject(job_ref.0, 2) };
        }
        let _ = child.kill();
    }
    drop(job);
    if !stop_confirmed(&mut child) {
        trip_circuit();
        return Err(io::Error::other(
            "Icon helper termination unconfirmed; cooling down briefly",
        ));
    }
    result
}
fn stop_confirmed(child: &mut Child) -> bool {
    let deadline = Instant::now() + Duration::from_millis(2000);
    loop {
        if child.try_wait().ok().flatten().is_some() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

/// Must be dispatched before GPUI, settings, lifecycle and media initialization.
pub fn run_helper_if_requested() -> Option<i32> {
    let arguments: Vec<_> = std::env::args().collect();
    if arguments.get(1).map(String::as_str) != Some(FLAG) {
        return None;
    }
    let result = (|| -> io::Result<()> {
        if arguments.len() != 5 {
            return Err(io::Error::other("Invalid icon helper arguments"));
        }
        let mut authorization = [0];
        let mut stdin = io::stdin().lock();
        stdin.read_exact(&mut authorization)?;
        if authorization != [1] {
            return Err(io::Error::other("Icon helper not authorized"));
        }
        let mut output = io::stdout().lock();
        if arguments[2] == "resource-batch" {
            let keys: Vec<IconKey> = read_request(&mut stdin, MAX_BATCH_REQUEST)?;
            validate_batch(&keys)?;
            for key in keys {
                match native::extract(&key) {
                    Ok(pixels) => {
                        output.write_all(&(frame_size(&key) as u32).to_le_bytes())?;
                        write_pixels(&mut output, &pixels)?;
                    }
                    Err(_) => output.write_all(&0u32.to_le_bytes())?,
                }
            }
            return output.flush();
        }
        let directory = match arguments[2].as_str() {
            "directory" => true,
            "file" | "resource" => false,
            _ => return Err(io::Error::other("Invalid icon kind")),
        };
        let mut key = IconKey {
            directory,
            pixels: arguments[3].parse().map_err(io::Error::other)?,
            extension: arguments[4].clone(),
            file:None,
            packaged:None,
            location:None,
        };
        if arguments[2]=="resource" {
            key.file = Some(read_request(&mut stdin, MAX_REQUEST)?);
        }
        key.validate()?;
        let pixels = native::extract(&key)?;
        write_pixels(&mut output, &pixels)?;
        output.flush()
    })();
    Some(if result.is_ok() { 0 } else { 2 })
}

fn read_request<T: serde::de::DeserializeOwned>(input: &mut impl Read, limit: usize) -> io::Result<T> {
    let mut length = [0; 4];
    input.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length == 0 || length > limit { return Err(io::Error::other("Invalid file icon request size")); }
    let mut bytes = vec![0; length];
    input.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

fn write_pixels(output: &mut impl Write, pixels: &Pixels) -> io::Result<()> {
    output.write_all(&MAGIC)?;
    output.write_all(&pixels.edge.to_le_bytes())?;
    output.write_all(&[0, 0])?;
    output.write_all(&pixels.bgra)
}
