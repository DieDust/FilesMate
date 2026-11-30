use super::{
    IconKey, Pixels,
    model::{HEADER, MAGIC, MAX_FRAME, MAX_REQUEST, decode},
    native,
};
use fm_contracts::Cancel;
use std::{
    io::{self, Read, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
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
static CIRCUIT_OPEN: AtomicBool = AtomicBool::new(false);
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
    fn start(job: Arc<Job>, query_cancel: Cancel) -> io::Result<Self> {
        let (cancel, receive) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("fm-icon-deadline".into())
            .spawn(move || {
                let deadline=Instant::now()+Duration::from_secs(2);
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
    if cancel.is_cancelled(){return Err(io::Error::new(io::ErrorKind::Interrupted,"Icon request cancelled"));}
    if CIRCUIT_OPEN.load(Ordering::Acquire) {
        return Err(io::Error::other("Icon helper shutdown was not confirmed"));
    }
    let mut child = Command::new(std::env::current_exe()?)
        .arg(FLAG)
        .arg(if key.file.is_some() { "resource" } else if key.directory { "directory" } else { "file" })
        .arg(key.pixels.to_string())
        .arg(&key.extension)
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
                CIRCUIT_OPEN.store(true, Ordering::Release);
            }
            return Err(error);
        }
    };
    let result = (|| {
        // A separate watchdog enforces the Job deadline even if a synchronous
        // pipe API blocks. At most one watchdog exists per broker worker.
        let _watchdog = Watchdog::start(job.as_ref().unwrap().clone(),cancel.clone())?;
        if cancel.is_cancelled(){return Err(io::Error::new(io::ErrorKind::Interrupted,"Icon request cancelled before authorization"));}
        // Helper blocks before Shell lookup until it is inside the restrictive Job.
        let mut input=child.stdin.take().ok_or_else(||io::Error::other("Missing icon input"))?;
        input.write_all(&[1])?;
            if let Some(file)=&key.file {
                let request=serde_json::to_vec(file).map_err(io::Error::other)?;
            if request.len()>MAX_REQUEST {return Err(io::Error::other("Icon request exceeded budget"));}
            input.write_all(&(request.len() as u32).to_le_bytes())?;
            input.write_all(&request)?;
        }
        drop(input);
        let mut output = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("Missing icon output"))?;
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut frame = Vec::with_capacity(HEADER + key.pixels as usize * key.pixels as usize * 4);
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
                if frame.len() + read > MAX_FRAME {
                    return Err(io::Error::other("Icon helper output exceeded budget"));
                }
                frame.extend_from_slice(&buffer[..read]);
                continue;
            }
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    return Err(io::Error::other("System icon helper failed"));
                }
                return decode(&frame, key);
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    })();
    // Closing the job kills a timed-out handler and denies descendant escape.
    if result.is_err() {
        let _ = child.kill();
    }
    drop(job);
    if !stop_confirmed(&mut child) {
        CIRCUIT_OPEN.store(true, Ordering::Release);
        return Err(io::Error::other(
            "Icon helper termination unconfirmed; further launches disabled",
        ));
    }
    result
}
fn stop_confirmed(child: &mut Child) -> bool {
    let deadline = Instant::now() + Duration::from_millis(500);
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
        };
        let mut authorization = [0];
        let mut stdin=io::stdin().lock();
        stdin.read_exact(&mut authorization)?;
        if authorization != [1] {
            return Err(io::Error::other("Icon helper not authorized"));
        }
        if arguments[2]=="resource" {
            let mut length=[0;4];
            stdin.read_exact(&mut length)?;
            let length=u32::from_le_bytes(length) as usize;
            if length==0 || length>MAX_REQUEST {return Err(io::Error::other("Invalid file icon request size"));}
            let mut request=vec![0;length];
            stdin.read_exact(&mut request)?;
            key.file=Some(serde_json::from_slice(&request).map_err(io::Error::other)?);
        }
        key.validate()?;
        let pixels = native::extract(&key)?;
        let mut output = io::stdout().lock();
        output.write_all(&MAGIC)?;
        output.write_all(&pixels.edge.to_le_bytes())?;
        output.write_all(&[0, 0])?;
        output.write_all(&pixels.bgra)?;
        output.flush()
    })();
    Some(if result.is_ok() { 0 } else { 2 })
}
