//! A stdio server has neither a tray icon nor a window. Setup signals this
//! per-process event after verifying the installation, user and process identity.
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows::{
    Win32::{
        Foundation::{FILETIME, HANDLE, WAIT_OBJECT_0},
        System::Threading::{
            CreateEventW, GetCurrentProcess, GetProcessTimes, INFINITE, MUTEX_MODIFY_STATE,
            OpenMutexW, WaitForSingleObject,
        },
    },
    core::HSTRING,
};

/// Match the target lock held by installer/setup/src/platform.rs for this
/// installation only. Do not acquire the mutex or keep it alive.
pub(super) fn install_in_progress() -> bool {
    use sha2::{Digest, Sha256};
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(dir) = exe.parent() else {
        return false;
    };
    let dir = dir.to_string_lossy();
    let digest = Sha256::digest(dir.trim_start_matches(r"\\?\").to_uppercase().as_bytes());
    let name = HSTRING::from(format!(r"Local\FilesMate.Install.{digest:x}"));
    if let Ok(lock) = unsafe { OpenMutexW(MUTEX_MODIFY_STATE, false, &name) } {
        drop(unsafe { OwnedHandle::from_raw_handle(lock.0) });
        return true;
    }
    false
}

pub(super) fn listen(stop: impl FnOnce() + Send + 'static) {
    let mut created = FILETIME::default();
    let mut other = [FILETIME::default(); 3];
    unsafe {
        if GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &raw mut other[0],
            &raw mut other[1],
            &raw mut other[2],
        )
        .is_err()
        {
            return;
        }
    }
    let started = u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime);
    let name = HSTRING::from(format!(
        r"Local\FilesMate.Mcp.Exit.{}.{started}",
        std::process::id()
    ));
    let Ok(handle) = (unsafe { CreateEventW(None, true, false, &name) }) else {
        return;
    };
    let owned = unsafe { OwnedHandle::from_raw_handle(handle.0) };
    // No polling, and no locks held while the client is idle or stdin is blocked.
    let _ = std::thread::Builder::new()
        .name("mcp-exit".into())
        .spawn(move || {
            if unsafe { WaitForSingleObject(HANDLE(owned.as_raw_handle()), INFINITE) }
                == WAIT_OBJECT_0
            {
                stop();
            }
        });
}
