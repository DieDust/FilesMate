//! Read-only disk space query. Call only from the Home background scan.
use std::{os::windows::ffi::OsStrExt, path::Path};
use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::PCWSTR};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capacity {
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub used_bytes: u64,
    /// Windows reports both caller-available and volume-free space. Do not mix scopes.
    pub quota_limited: bool,
}
impl Capacity {
    fn from_windows(total: u64, available: u64, volume_free: u64) -> Result<Self, Failure> {
        if total == 0 {
            return Err(Failure::NotReady);
        }
        if available > total || available > volume_free {
            return Err(Failure::InvalidData);
        }
        Ok(Self {
            total_bytes: total,
            free_bytes: available,
            used_bytes: total - available,
            quota_limited: available < volume_free,
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    NotReady,
    AccessDenied,
    Offline,
    InvalidData,
    Interrupted,
    Windows(u32),
}
fn windows_failure(code: u32) -> Failure {
    match code {
        21 | 1112 | 1005 => Failure::NotReady,
        5 => Failure::AccessDenied,
        2 | 3 | 15 | 53 | 64 | 67 | 1201 | 1231 | 1232 | 2250 => Failure::Offline,
        value => Failure::Windows(value),
    }
}

// Suppress removable-media error dialogs on this worker thread only. Restore exactly
// its prior mode before returning; no process-wide setting, registry or UI operation.
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetThreadErrorMode() -> u32;
    fn SetThreadErrorMode(mode: u32, old: *mut u32) -> i32;
}
pub(super) struct QuietProbe(u32);
impl QuietProbe {
    pub(super) fn enter() -> Result<Self, Failure> {
        let current = unsafe { GetThreadErrorMode() };
        let mut previous = 0;
        if unsafe { SetThreadErrorMode(current | 1, &mut previous) } == 0 {
            return Err(windows_failure(
                std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32,
            ));
        }
        Ok(Self(previous))
    }
}
impl Drop for QuietProbe {
    fn drop(&mut self) {
        unsafe {
            SetThreadErrorMode(self.0, std::ptr::null_mut());
        }
    }
}

pub fn read(path: &Path) -> Result<Capacity, Failure> {
    let _read = fm_contracts::volume_reads().enter(path, false, &fm_contracts::Cancel::default())
        .map_err(|_| Failure::Interrupted)?;
    let wide: Vec<_> = path.as_os_str().encode_wide().collect();
    if !path.is_absolute() || wide.is_empty() || wide.len() >= 32767 || wide.contains(&0) {
        return Err(Failure::InvalidData);
    }
    let wide: Vec<_> = wide.into_iter().chain(Some(0)).collect();
    let _quiet = QuietProbe::enter()?;
    let (mut available, mut total, mut volume_free) = (0u64, 0u64, 0u64);
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(wide.as_ptr()),
            Some(&mut available),
            Some(&mut total),
            Some(&mut volume_free),
        )
    }
    .map_err(|error| windows_failure(error.code().0 as u32 & 0xffff))?;
    Capacity::from_windows(total, available, volume_free)
}

/// Stream independent results with at most four blocking queries per Home scan.
/// A missing/slow removable or mapped drive must not hold up every later drive.
pub fn scan(
    paths: Vec<std::path::PathBuf>,
    emit: impl Fn(std::path::PathBuf, Result<Capacity, Failure>) -> bool + Sync,
) {
    scan_with(paths, read, emit);
}
fn scan_with(
    paths: Vec<std::path::PathBuf>,
    read: impl Fn(&Path) -> Result<Capacity, Failure> + Sync,
    emit: impl Fn(std::path::PathBuf, Result<Capacity, Failure>) -> bool + Sync,
) {
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };
    let count = paths.len().min(26);
    let paths = Mutex::new(
        paths
            .into_iter()
            .take(26)
            .collect::<std::collections::VecDeque<_>>(),
    );
    let cancelled = AtomicBool::new(false);
    let worker = || loop {
        if cancelled.load(Ordering::Acquire) {
            break;
        }
        let path = paths.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
        let Some(path) = path else {
            break;
        };
        let value = read(&path);
        if !emit(path, value) {
            cancelled.store(true, Ordering::Release);
            break;
        }
    };
    std::thread::scope(|scope| {
        for index in 1..count.min(4) {
            // If a helper cannot start, this background worker still drains the queue.
            let _ = std::thread::Builder::new()
                .name(format!("fm-capacity-{index}"))
                .spawn_scoped(scope, &worker);
        }
        worker();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capacities_keep_u64_precision_and_never_mix_quota_scopes() {
        let total = 20u64 * 1024 * 1024 * 1024 * 1024;
        let c = Capacity::from_windows(total, total - 1, total - 1).unwrap();
        assert_eq!(c.used_bytes, 1);
        assert!(!c.quota_limited);
        let quota = Capacity::from_windows(100, 30, 500).unwrap();
        assert_eq!(
            (quota.total_bytes, quota.free_bytes, quota.used_bytes),
            (100, 30, 70)
        );
        assert!(quota.quota_limited);
        assert_eq!(
            Capacity::from_windows(u64::MAX, 0, 0).unwrap().used_bytes,
            u64::MAX
        );
        assert_eq!(Capacity::from_windows(0, 0, 0), Err(Failure::NotReady));
        assert_eq!(
            Capacity::from_windows(100, 101, 101),
            Err(Failure::InvalidData)
        );
        assert_eq!(
            Capacity::from_windows(100, 50, 49),
            Err(Failure::InvalidData)
        );
    }
    #[test]
    fn media_and_permission_errors_remain_distinct() {
        assert_eq!(windows_failure(21), Failure::NotReady);
        assert_eq!(windows_failure(1112), Failure::NotReady);
        assert_eq!(windows_failure(5), Failure::AccessDenied);
        assert_eq!(windows_failure(53), Failure::Offline);
        assert_eq!(windows_failure(2250), Failure::Offline);
        assert_eq!(windows_failure(999), Failure::Windows(999));
    }
    #[test]
    fn fixture_query_is_read_only_and_restores_worker_error_mode_on_success_and_failure() {
        let root = std::env::temp_dir().join(format!(
            "fm-home-capacity-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("retained.txt");
        std::fs::write(&file, b"unchanged").unwrap();
        let before = unsafe { GetThreadErrorMode() };
        let capacity = read(&root).unwrap();
        assert!(capacity.total_bytes > 0);
        assert_eq!(
            capacity.free_bytes + capacity.used_bytes,
            capacity.total_bytes
        );
        assert_eq!(unsafe { GetThreadErrorMode() }, before);
        assert!(read(&root.join("missing")).is_err());
        assert_eq!(unsafe { GetThreadErrorMode() }, before);
        assert_eq!(std::fs::read(&file).unwrap(), b"unchanged");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        assert_eq!(read(Path::new("relative")), Err(Failure::InvalidData));
    }
    #[test]
    fn slow_drive_does_not_hold_other_results_and_cancel_bounds_remaining_queries() {
        use std::sync::{
            Condvar, Mutex,
            atomic::{AtomicUsize, Ordering},
        };
        let progress = (Mutex::new(false), Condvar::new());
        let running = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let results = Mutex::new(Vec::new());
        let blocked = std::sync::atomic::AtomicBool::new(false);
        scan_with(
            (0..12).map(|i| i.to_string().into()).collect(),
            |path| {
                let active = running.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(active, Ordering::SeqCst);
                if path == Path::new("0") {
                    let guard = progress.0.lock().unwrap();
                    let (ready, _) = progress
                        .1
                        .wait_timeout_while(guard, std::time::Duration::from_secs(1), |ready| {
                            !*ready
                        })
                        .unwrap();
                    if !*ready {
                        blocked.store(true, Ordering::SeqCst);
                    }
                }
                running.fetch_sub(1, Ordering::SeqCst);
                if path == Path::new("1") {
                    Err(Failure::NotReady)
                } else {
                    Capacity::from_windows(1024, 512, 512)
                }
            },
            |path, value| {
                if path != Path::new("0") {
                    *progress.0.lock().unwrap() = true;
                    progress.1.notify_all();
                }
                results.lock().unwrap().push((path, value));
                true
            },
        );
        assert!(!blocked.load(Ordering::SeqCst));
        assert!(peak.load(Ordering::SeqCst) <= 4);
        assert_eq!(results.lock().unwrap().len(), 12);
        assert!(
            results
                .lock()
                .unwrap()
                .iter()
                .any(|(path, result)| path == Path::new("1") && *result == Err(Failure::NotReady))
        );
        let reads = AtomicUsize::new(0);
        scan_with(
            (0..26).map(|i| i.to_string().into()).collect(),
            |_| {
                reads.fetch_add(1, Ordering::SeqCst);
                Err(Failure::NotReady)
            },
            |_, _| false,
        );
        assert!(reads.load(Ordering::SeqCst) <= 4);
    }
}
