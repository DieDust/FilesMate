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
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
            QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
        },
        UI::WindowsAndMessaging::{
            EnumWindows, FindWindowW, GW_OWNER, GetWindow, GetWindowThreadProcessId,
            IsWindowVisible, SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT, SendMessageTimeoutW, WM_CLOSE,
            WM_COMMAND,
        },
    },
    core::{BOOL, PCWSTR, PWSTR, w},
};

use crate::{
    file_lock::executable,
    ownership::{LEGACY_MAIN, MAIN, relative_path, same_path, verify_file},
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
        unsafe {
            let current = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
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

const POST_UI_HANG_GRACE: Duration = Duration::from_secs(3);
const ORPHAN_MAIN_GRACE: Duration = Duration::from_secs(3);
const REQUESTED_MAIN_GRACE: Duration = Duration::from_secs(12);
const AUXILIARY_WORKER_GRACE: Duration = Duration::from_secs(2);
const ACCESS_DENIED_GRACE: Duration = Duration::from_secs(6);

fn terminate_verified(target: &Path, entry: &Identity, expected: &str) -> Result<bool> {
    verify_file(&entry.path, expected)?;
    let Some(current) = Identity::get(entry.pid) else {
        return Ok(true);
    };
    ensure!(
        current.started == entry.started
            && same_path(&current.path, &entry.path)
            && current
                .path
                .ancestors()
                .skip(1)
                .any(|path| same_path(path, target))
            && current.same_user()?,
        "The FilesMate process changed before setup could end it"
    );
    let handle = match unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, entry.pid) } {
        Ok(handle) => unsafe { OwnedHandle::from_raw_handle(handle.0) },
        Err(_) => return Ok(false),
    };
    let raw = HANDLE(handle.as_raw_handle());
    if unsafe { TerminateProcess(raw, 0) }.is_err() {
        return Ok(Identity::get(entry.pid).is_none());
    }
    let _ = unsafe { WaitForSingleObject(raw, 3000) };
    Ok(true)
}

pub(crate) fn request_exit(target: &Path, previous: &Previous) -> Result<()> {
    let owned = previous
        .owner
        .files
        .iter()
        .filter(|entry| executable(Path::new(&entry.path)))
        .map(|entry| Ok((target.join(relative_path(&entry.path)?), &entry.sha256)))
        .collect::<Result<Vec<_>>>()?;
    let paths = owned
        .iter()
        .map(|(path, _)| path.clone())
        .collect::<Vec<_>>();
    let until = Instant::now() + Duration::from_secs(45);
    let mut requested = BTreeSet::new();
    let mut requested_at = BTreeMap::<(u32, u64), Instant>::new();
    let mut no_ui_since = BTreeMap::<(u32, u64), Instant>::new();
    let mut aux_seen_since = BTreeMap::<(u32, u64), Instant>::new();
    let mut denied_since = BTreeMap::<(u32, u64), Instant>::new();
    let mut unacknowledged = BTreeMap::<_, u8>::new();
    while Instant::now() < until {
        let now = Instant::now();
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
        let any_main_alive = known.iter().any(|(entry, _)| is_main(&entry.path));
        for (entry, expected) in &known {
            let proc_key = (entry.pid, entry.started);
            let same_user = entry.same_user().unwrap_or(false);
            if !same_user {
                let since = *denied_since.entry(proc_key).or_insert(now);
                if now.duration_since(since) >= ACCESS_DENIED_GRACE {
                    let name = entry
                        .path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "filesmate-rust.exe".to_owned());
                    anyhow::bail!(
                        "进程 {name} (PID {}) 正以管理员或其他账户运行，安装程序无法自动关闭。请手动退出或在任务管理器结束该进程后重试。",
                        entry.pid
                    );
                }
                continue;
            }
            if !is_main(&entry.path) {
                if !any_main_alive {
                    let since = *aux_seen_since.entry(proc_key).or_insert(now);
                    if now.duration_since(since) >= AUXILIARY_WORKER_GRACE
                        && !terminate_verified(target, entry, expected)?
                    {
                        let since_denied = *denied_since.entry(proc_key).or_insert(now);
                        if now.duration_since(since_denied) >= ACCESS_DENIED_GRACE {
                            let name = entry
                                .path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            anyhow::bail!(
                                "后台进程 {name} (PID {}) 无法自动关闭，请在任务管理器结束该进程后重试。",
                                entry.pid
                            );
                        }
                    }
                }
                continue;
            }
            let tray = tray_window(entry.pid);
            let main = main_window(entry.pid);
            if tray.is_none() && main.is_none() {
                // Once both tray and visible windows are gone, GPUI has already flushed
                // settings and quit (or the process was an already-wedged post-exit zombie,
                // e.g. older builds blocked in `LiveIndex::shutdown()`). Give a brief grace
                // window for normal finalization, then terminate the verified install process.
                let since = *no_ui_since.entry(proc_key).or_insert(now);
                let grace = if requested_at.contains_key(&proc_key) {
                    POST_UI_HANG_GRACE
                } else {
                    ORPHAN_MAIN_GRACE
                };
                if now.duration_since(since) >= grace {
                    if !terminate_verified(target, entry, expected)? {
                        let since_denied = *denied_since.entry(proc_key).or_insert(now);
                        if now.duration_since(since_denied) >= ACCESS_DENIED_GRACE {
                            anyhow::bail!(
                                "FilesMate 进程 (PID {}) 可能以管理员身份运行，安装程序无法自动结束它。请在任务管理器结束该进程后重试。",
                                entry.pid
                            );
                        }
                    }
                }
                continue;
            }
            no_ui_since.remove(&proc_key);

            // If we already asked this process to exit gracefully and it still has not exited
            // after REQUESTED_MAIN_GRACE (e.g. UIPI blocked a message to an elevated window or
            // shutdown hung before closing windows), attempt verified termination cleanly.
            if let Some(since) = requested_at.get(&proc_key)
                && now.duration_since(*since) >= REQUESTED_MAIN_GRACE
            {
                if !terminate_verified(target, entry, expected)? {
                    anyhow::bail!(
                        "FilesMate 进程 (PID {}) 未响应退出请求（可能以管理员身份运行）。请手动退出或在任务管理器结束该进程后重试。",
                        entry.pid
                    );
                }
                continue;
            }

            // A verified build can expose the tray exit command even when its
            // version and file table are newer than the installer's known list.
            let (window, message, command) = if let Some(window) = tray {
                (window, WM_COMMAND, 2)
            } else {
                let expects_tray = previous.tray_exit
                    || include_str!("known-tray-executables.txt")
                        .lines()
                        .any(|sha| sha.eq_ignore_ascii_case(expected));
                if expects_tray {
                    // Only wait briefly for a tray window; if a secondary/dialog window has no
                    // tray window, fall back to WM_CLOSE instead of spinning forever.
                    let since = *requested_at.entry(proc_key).or_insert(now);
                    if now.duration_since(since) < Duration::from_secs(2) {
                        continue;
                    }
                }
                let Some(window) = main else {
                    continue;
                };
                (window, WM_CLOSE, 0)
            };
            // A legacy window close can hide the UI while the tray starts.
            // Still send the tray exit request if that endpoint appears later.
            let request = (entry.pid, entry.started, message);
            if requested.contains(&request) {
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
                if *attempts >= 3 {
                    // Window is hung; mark requested so verified termination recovers it.
                    requested.insert(request);
                    requested_at.entry(proc_key).or_insert(now);
                }
                continue;
            }
            requested.insert(request);
            requested_at.entry(proc_key).or_insert(now);
        }
        thread::sleep(Duration::from_millis(100));
    }
    anyhow::bail!(
        "FilesMate 或其后台任务未能正常退出，安装已安全中止。请手动退出 FilesMate（或在任务管理器结束残留进程）后重试安装。"
    )
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ownership::{OwnedFile, Owner};
    use sha2::{Digest, Sha256};
    use std::{fs, os::windows::process::CommandExt, process::Command};

    #[test]
    fn request_exit_recovers_orphaned_windowless_main_process() {
        let dir = tempfile::tempdir().unwrap();
        // Copy a tiny standard Windows executable (`timeout.exe` or `cmd.exe`) as `filesmate-rust.exe`
        // inside a synthetic install folder, run it hidden/windowless (mimicking a wedged post-GPUI
        // process whose windows & tray have closed while `LiveIndex::shutdown` hung), and verify
        // `request_exit` detects the windowless orphan, verifies its identity & SHA-256, and exits
        // cleanly within seconds instead of hanging for 120s.
        let src = PathBuf::from(r"C:\Windows\System32\cmd.exe");
        let dst = dir.path().join(MAIN);
        fs::copy(&src, &dst).unwrap();
        let bytes = fs::read(&dst).unwrap();
        let sha256 = format!("{:x}", Sha256::digest(&bytes));
        let previous = Previous {
            owner: Owner {
                schema: 1,
                product_id: "FilesMate.TestBeta.StartupP0".to_owned(),
                version: "0.1.0-test-beta.20261210.polish374".to_owned(),
                install_root: dir.path().to_path_buf(),
                profile_root: dir.path().join("profile"),
                manifest_sha256: "0".repeat(64),
                files: vec![OwnedFile {
                    path: MAIN.to_owned(),
                    sha256,
                }],
            },
            marker_bytes: Vec::new(),
            tray_exit: true,
        };
        let mut child = Command::new(&dst)
            .args(["/C", "ping -n 60 127.0.0.1 >nul"])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn()
            .unwrap();
        let started = Instant::now();
        let res = request_exit(dir.path(), &previous);
        let elapsed = started.elapsed();
        let _ = child.kill();
        let _ = child.wait();
        assert!(res.is_ok(), "request_exit failed: {res:?}");
        assert!(
            elapsed < Duration::from_secs(10),
            "expected fast orphan recovery, took {elapsed:?}"
        );
    }
}
