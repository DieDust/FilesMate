use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use windows::{
    Win32::{
        Foundation::{FILETIME, HANDLE, HWND, LPARAM, WPARAM},
        Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser},
        System::Threading::{
            GetCurrentProcess, GetProcessTimes, OpenProcess, OpenProcessToken, PROCESS_NAME_FORMAT,
            PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
        UI::WindowsAndMessaging::{
            EnumWindows, FindWindowW, GW_OWNER, GetWindow, GetWindowThreadProcessId,
            IsWindowVisible, SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT, SendMessageTimeoutW, WM_CLOSE,
            WM_COMMAND,
        },
    },
    core::{BOOL, PCWSTR, PWSTR, w},
};

mod mcp;

use crate::{
    file_lock::executable,
    ownership::{LEGACY_MAIN, MAIN, Owner, relative_path, same_path, verify_file},
    package::Previous,
    platform::{matching_processes, require_stopped, wide},
};

pub(crate) struct Identity {
    handle: OwnedHandle,
    pub path: PathBuf,
    pub started: u64,
    pub pid: u32,
}

impl Identity {
    pub(crate) fn get(pid: u32) -> Option<Self> {
        Self::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)
    }

    fn open(pid: u32, access: windows::Win32::System::Threading::PROCESS_ACCESS_RIGHTS) -> Option<Self> {
        unsafe {
            let current = OpenProcess(access, false, pid).ok()?;
            let handle = OwnedHandle::from_raw_handle(current.0);
            let mut buffer = vec![0u16; 32768];
            let mut size = buffer.len() as u32;
            QueryFullProcessImageNameW(
                current,
                PROCESS_NAME_FORMAT(0),
                PWSTR(buffer.as_mut_ptr()),
                &mut size,
            )
            .ok()?;
            let mut times = [FILETIME::default(); 4];
            GetProcessTimes(
                current,
                &raw mut times[0],
                &raw mut times[1],
                &raw mut times[2],
                &raw mut times[3],
            )
            .ok()?;
            let start = times[0];
            Some(Self {
                handle,
                path: OsString::from_wide(&buffer[..size as usize]).into(),
                started: u64::from(start.dwHighDateTime) << 32 | u64::from(start.dwLowDateTime),
                pid,
            })
        }
    }

    pub(crate) fn same_user(&self) -> Result<bool> {
        let current = token_user(unsafe { GetCurrentProcess() })?;
        let other = token_user(HANDLE(self.handle.as_raw_handle()))?;
        // Both SID pointers address their corresponding TokenUser buffers.
        unsafe {
            Ok(EqualSid(
                current.as_ptr().cast::<TOKEN_USER>().read().User.Sid,
                other.as_ptr().cast::<TOKEN_USER>().read().User.Sid,
            )
            .is_ok())
        }
    }
}

pub(crate) fn token_user(process: HANDLE) -> Result<Vec<usize>> {
    unsafe {
        let mut handle = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut handle)?;
        let _owned = OwnedHandle::from_raw_handle(handle.0);
        let mut size = 0;
        let _ = GetTokenInformation(handle, TokenUser, None, 0, &mut size);
        ensure!(
            size as usize >= std::mem::size_of::<TOKEN_USER>(),
            "Windows did not provide a process owner"
        );
        let mut buffer = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
        GetTokenInformation(
            handle,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            size,
            &mut size,
        )?;
        Ok(buffer)
    }
}

pub(crate) fn request_exit(target: &Path, previous: &Previous) -> Result<()> {
    request_owner_exit(target, &previous.owner, previous.tray_exit)
}

pub(crate) fn request_owner_exit(target: &Path, owner: &Owner, tray_exit: bool) -> Result<()> {
    let owned = owner
        .files
        .iter()
        .filter(|entry| executable(Path::new(&entry.path)))
        .map(|entry| Ok((target.join(relative_path(&entry.path)?), &entry.sha256)))
        .collect::<Result<Vec<_>>>()?;
    let paths = owned
        .iter()
        .map(|(path, _)| path.clone())
        .collect::<Vec<_>>();
    let until = Instant::now() + Duration::from_secs(120);
    let mut requested = BTreeSet::new();
    let mut awaiting_tray = BTreeMap::new();
    let mut notified = BTreeSet::new();
    let started = Instant::now();
    let mut unacknowledged = BTreeMap::<_, u8>::new();
    while Instant::now() < until {
        let known = matching_processes(&paths)?
            .into_iter()
            .filter_map(Identity::get)
            .filter(|entry| {
                entry
                    .path
                    .ancestors()
                    .skip(1)
                    .any(|path| same_path(path, target))
            })
            .map(|entry| {
                let (_, expected) = owned
                    .iter()
                    .find(|(file, _)| same_path(file, &entry.path))
                    .context("A process in the installation is outside the verified file table")?;
                Ok((entry, *expected))
            })
            .collect::<Result<Vec<_>>>()?;
        if known.is_empty() {
            return require_stopped(&paths);
        }
        for (entry, expected) in &known {
            if !is_main(&entry.path) {
                // Give child processes time to follow their owner out. Never kill a
                // worker just because it happens to live in the installation.
                if started.elapsed() >= Duration::from_secs(15)
                    && !known.iter().any(|(p, _)| is_main(&p.path))
                {
                    return Err(BackgroundBusy(entry.pid).into());
                }
                continue;
            }
            // A verified build can expose the tray exit command even when its
            // version and file table are newer than the installer's known list.
            let (window, message, command) = if let Some(window) = tray_window(entry.pid) {
                (window, WM_COMMAND, 2)
            } else {
                let key = (entry.pid, entry.started);
                if notified.contains(&key) {
                    continue;
                }
                let since = awaiting_tray.entry(key).or_insert_with(Instant::now);
                if mcp::signal(entry, expected)? {
                    notified.insert(key);
                    continue;
                }
                let expects_tray = tray_exit
                    || include_str!("known-tray-executables.txt")
                        .lines()
                        .any(|sha| sha.eq_ignore_ascii_case(expected));
                if expects_tray && since.elapsed() < Duration::from_secs(2) {
                    continue;
                }
                let Some(window) = main_window(entry.pid) else {
                    if since.elapsed() >= Duration::from_secs(1)
                        && mcp::close_legacy_read_only(entry, expected)?
                    {
                        notified.insert(key);
                    } else if since.elapsed() >= Duration::from_secs(12)
                        && !requested.contains(&(entry.pid, entry.started, WM_COMMAND))
                        && !requested.contains(&(entry.pid, entry.started, WM_CLOSE))
                    {
                        return Err(BackgroundBusy(entry.pid).into());
                    }
                    continue;
                };
                (window, WM_CLOSE, 0)
            };
            // A legacy window close can hide the UI while the tray starts.
            // Still send the tray exit request if that endpoint appears later.
            let request = (entry.pid, entry.started, message);
            if requested.contains(&request) || !entry.same_user()? {
                continue;
            }
            verify_file(&entry.path, expected)?;
            let Some(current) = Identity::get(entry.pid) else {
                continue;
            };
            ensure!(
                current.started == entry.started
                    && same_path(&current.path, &entry.path)
                    && current.same_user()?,
                "The FilesMate process changed before setup could close it"
            );
            ensure!(
                window_owner(window) == entry.pid,
                "The FilesMate window owner changed"
            );
            let result = unsafe {
                SendMessageTimeoutW(
                    window,
                    message,
                    WPARAM(command),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                    2000,
                    None,
                )
            };
            if result.0 == 0 && window_owner(window) == entry.pid {
                // The tray may be busy flushing settings or shutting down its
                // workers. Recheck the process identity before retrying it.
                let attempts = unacknowledged.entry(request).or_default();
                *attempts += 1;
                ensure!(
                    *attempts < 3,
                    "FilesMate is not responding to the exit request. Setup stopped before replacing files. Exit FilesMate from the tray and retry setup."
                );
                continue;
            }
            requested.insert(request);
        }
        thread::sleep(Duration::from_millis(100));
    }
    anyhow::bail!(
        "FilesMate or one of its background tasks is still running. Setup stopped before replacing files. Exit FilesMate from the tray and retry setup."
    )
}

#[derive(Debug)]
pub(crate) struct BackgroundBusy(pub u32);

impl std::fmt::Display for BackgroundBusy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FilesMate background process {} is still running. Finish pending tasks or disconnect FilesMate MCP, then retry.", self.0)
    }
}
impl std::error::Error for BackgroundBusy {}

fn is_main(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        name.eq_ignore_ascii_case(MAIN) || name.eq_ignore_ascii_case(LEGACY_MAIN)
    })
}

fn window_owner(window: HWND) -> u32 {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut pid));
    }
    pid
}

fn tray_window(pid: u32) -> Option<HWND> {
    let class = wide(OsStr::new(&format!("FilesMate.Rust.Tray.{pid}")));
    let hwnd = unsafe {
        FindWindowW(
            PCWSTR(class.as_ptr()),
            w!("FilesMate owned notification icon"),
        )
    }
    .ok()?;
    (window_owner(hwnd) == pid).then_some(hwnd)
}

fn main_window(pid: u32) -> Option<HWND> {
    unsafe extern "system" fn inspect(window: HWND, context: LPARAM) -> BOOL {
        let state = unsafe { &mut *(context.0 as *mut (u32, Option<HWND>)) };
        if window_owner(window) == state.0
            && unsafe { IsWindowVisible(window).as_bool() }
            && !unsafe { GetWindow(window, GW_OWNER) }.is_ok_and(|owner| !owner.0.is_null())
        {
            state.1 = Some(window);
            return false.into();
        }
        true.into()
    }
    let mut state = (pid, None);
    let _ = unsafe {
        EnumWindows(
            Some(inspect),
            LPARAM((&mut state as *mut (u32, Option<HWND>)) as isize),
        )
    };
    state.1
}
