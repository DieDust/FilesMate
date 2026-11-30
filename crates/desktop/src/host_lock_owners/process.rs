//! Operations are bound to the queried process instance, including its creation time.
use super::native::Owner;
use std::{ffi::c_void, io, path::Path, time::{Duration, Instant}};

pub(super) type Handle = *mut c_void;
const QUERY: u32 = 0x1000; // PROCESS_QUERY_LIMITED_INFORMATION
const SYNCHRONIZE: u32 = 0x0010_0000;
const TERMINATE: u32 = 1;
const WAIT_TIMEOUT: u32 = 258;

#[repr(C)]
#[derive(Default)]
struct FileTime {
    low: u32,
    high: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    fn CloseHandle(handle: Handle) -> i32;
    fn GetProcessTimes(handle: Handle, created: *mut FileTime, exit: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    fn QueryFullProcessImageNameW(handle: Handle, flags: u32, path: *mut u16, len: *mut u32) -> i32;
    fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    fn IsProcessCritical(handle: Handle, critical: *mut i32) -> i32;
    fn TerminateProcess(handle: Handle, code: u32) -> i32;
    fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumWindows(callback: unsafe extern "system" fn(Handle, isize) -> i32, state: isize) -> i32;
    fn GetWindowThreadProcessId(window: Handle, pid: *mut u32) -> u32;
    fn GetWindow(window: Handle, command: u32) -> Handle;
    fn IsWindowVisible(window: Handle) -> i32;
    fn PostMessageW(window: Handle, message: u32, wparam: usize, lparam: isize) -> i32;
}

pub(super) struct Process(pub(super) Handle);
impl Drop for Process {
    fn drop(&mut self) { unsafe { CloseHandle(self.0); } }
}

pub(super) fn open(pid: u32, extra: u32) -> io::Result<Process> {
    let handle = unsafe { OpenProcess(QUERY | extra, 0, pid) };
    if handle.is_null() { Err(io::Error::last_os_error()) } else { Ok(Process(handle)) }
}

fn creation_time(handle: Handle) -> io::Result<u64> {
    let (mut created, mut exit, mut kernel, mut user) = (
        FileTime::default(), FileTime::default(), FileTime::default(), FileTime::default(),
    );
    if unsafe { GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((u64::from(created.high) << 32) | u64::from(created.low))
}

pub(super) fn image(handle: Handle, buffer: &mut Vec<u16>) -> io::Result<String> {
    loop {
        let mut length = buffer.len() as u32;
        if unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut length) } != 0 {
            return Ok(String::from_utf16_lossy(&buffer[..length as usize]));
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(122) || buffer.len() >= 32768 {
            return Err(error);
        }
        buffer.resize((buffer.len() * 2).min(32768), 0);
    }
}

pub(super) fn owner(handle: Handle, pid: u32, image: String) -> Owner {
    let image_file = super::path_policy::normalize(Path::new(&image)).ok()
        .filter(|(path, root)| !root && super::native::check_local_drive(path).is_ok())
        .and_then(|(path, _)| fm_platform_windows::locate(&path).ok());
    Owner {
        pid,
        created: creation_time(handle).unwrap_or(0),
        image,
        can_end: false,
        image_file,
        files: Vec::new(),
        references: Vec::new(),
        modules: Vec::new(),
    }
}

fn verify(handle: Handle, owner: &Owner) -> io::Result<()> {
    let me = std::process::id();
    if owner.pid <= 4 || owner.pid == me || owner.created == 0 || creation_time(handle)? != owner.created {
        return Err(io::Error::other("lock.owner.process_changed"));
    }
    let image = image(handle, &mut vec![0; 512])?;
    if image != owner.image || std::env::current_exe().is_ok_and(|path| {
        super::volume236_native::same_path(&path, Path::new(&image))
    }) {
        return Err(io::Error::other("lock.owner.process_changed"));
    }
    let (mut my_session, mut session, mut critical) = (0, 0, 0);
    if unsafe { ProcessIdToSessionId(me, &mut my_session) } == 0
        || unsafe { ProcessIdToSessionId(owner.pid, &mut session) } == 0
        || session != my_session
        || unsafe { IsProcessCritical(handle, &mut critical) } == 0
        || critical != 0
    {
        return Err(io::Error::other("lock.owner.process_restricted"));
    }
    Ok(())
}

pub(super) fn available(owner: &Owner) -> bool {
    owner.created != 0 && open(owner.pid, TERMINATE | SYNCHRONIZE)
        .is_ok_and(|handle| verify(handle.0, owner).is_ok())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action { Release, End }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status { Exited, Pending, NoWindow }

#[derive(Default)]
struct CloseWindows { pid: u32, found: bool, posted: bool }

unsafe extern "system" fn close_window(window: Handle, state: isize) -> i32 {
    let state = unsafe { &mut *(state as *mut CloseWindows) };
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    if pid == state.pid && unsafe { IsWindowVisible(window) } != 0
        && unsafe { GetWindow(window, 4) }.is_null() // GW_OWNER
    {
        state.found = true;
        state.posted |= unsafe { PostMessageW(window, 0x0010, 0, 0) } != 0; // WM_CLOSE
    }
    1
}

enum Started {
    Waiting(Process),
    Done(Status),
}

fn start(owner: &Owner, action: Action) -> io::Result<Started> {
    let access = SYNCHRONIZE | match action { Action::Release => 0, Action::End => TERMINATE };
    let handle = match open(owner.pid, access) {
        Err(error) if error.raw_os_error() == Some(87) => return Ok(Started::Done(Status::Exited)),
        other => other?,
    };
    verify(handle.0, owner)?;
    if unsafe { WaitForSingleObject(handle.0, 0) } == 0 {
        return Ok(Started::Done(Status::Exited));
    }
    match action {
        Action::Release => {
            let mut windows = CloseWindows { pid: owner.pid, ..Default::default() };
            unsafe { EnumWindows(close_window, (&mut windows as *mut CloseWindows) as isize) };
            if !windows.found { return Ok(Started::Done(Status::NoWindow)); }
            if !windows.posted { return Err(io::Error::other("lock.owner.close_denied")); }
        }
        Action::End => {
            if unsafe { TerminateProcess(handle.0, 1) } == 0 {
                if unsafe { WaitForSingleObject(handle.0, 0) } == 0 {
                    return Ok(Started::Done(Status::Exited));
                }
                return Err(io::Error::last_os_error());
            }
        }
    }
    Ok(Started::Waiting(handle))
}

pub(super) fn act_many(owners: &[Owner], action: Action) -> Vec<io::Result<Status>> {
    // An application with a save prompt must not hold up requests to others.
    let requests: Vec<_> = owners.iter().map(|owner| start(owner, action)).collect();
    let deadline = Instant::now() + Duration::from_secs(1);
    requests.into_iter().map(|request| {
        let handle = match request? {
            Started::Done(status) => return Ok(status),
            Started::Waiting(handle) => handle,
        };
        let remaining = deadline.saturating_duration_since(Instant::now()).as_millis();
        match unsafe { WaitForSingleObject(handle.0, remaining as u32) } {
            0 => Ok(Status::Exited),
            WAIT_TIMEOUT => Ok(Status::Pending),
            _ => Err(io::Error::last_os_error()),
        }
    }).collect()
}
