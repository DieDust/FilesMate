use std::{
    ffi::c_void,
    ptr,
    time::{Duration, Instant},
};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);

pub(super) fn batch_due(age: Duration, names: bool, disk_busy: bool) -> bool {
    let minimum = Duration::from_secs(if names { 20 } else { 30 });
    age >= minimum && (!disk_busy || age >= Duration::from_secs(40))
}

pub(super) fn reconcile_due(disk_busy: bool, searchable: bool, urgent: bool, age: Duration) -> bool {
    !disk_busy || !searchable || urgent || age >= Duration::from_secs(60)
}

pub(super) fn io_delay(elapsed: Duration, urgent: bool) -> Duration {
    let minimum = Duration::from_millis(if urgent { 650 } else { 1100 });
    elapsed.clamp(minimum, Duration::from_secs(4))
}

pub(super) fn replay_delay(disk_busy: bool) -> Duration {
    Duration::from_millis(if disk_busy { 600 } else { 200 })
}

const WAL_SOFT_LIMIT: usize = 384;
const WAL_HARD_LIMIT: usize = 1024;
const SMALL_WAL_DELAY: Duration = Duration::from_secs(300);
const LARGE_WAL_DELAY: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct WalSchedule {
    pages: usize,
    next: Option<Instant>,
}

impl WalSchedule {
    pub(super) fn inherit(&mut self, now: Instant) {
        self.next = Some(now + LARGE_WAL_DELAY);
    }

    pub(super) fn record(&mut self, pages: usize, now: Instant) {
        if pages == 0 {
            return;
        }
        self.pages = pages;
        let delay = if pages >= WAL_HARD_LIMIT {
            Duration::ZERO
        } else if pages >= WAL_SOFT_LIMIT {
            LARGE_WAL_DELAY
        } else {
            SMALL_WAL_DELAY
        };
        let due = now + delay;
        self.next = Some(self.next.map_or(due, |previous| previous.min(due)));
    }

    pub(super) fn due(&self, now: Instant) -> bool {
        self.next.is_some_and(|due| now >= due)
    }

    pub(super) fn allow_merge(&self) -> bool {
        self.pages < WAL_SOFT_LIMIT
    }

    pub(super) fn complete(&mut self, done: bool, now: Instant) {
        if done {
            *self = Self::default();
        } else {
            self.next = Some(now + LARGE_WAL_DELAY);
        }
    }
}

// Apply the OS resource priority to the writer thread only. Search and UI
// threads can still run at normal priority while the writer is doing I/O.
pub(super) fn enter_background() {
    use windows_thread::{GetCurrentThread, SetThreadPriority};
    const THREAD_MODE_BACKGROUND_BEGIN: i32 = 0x0001_0000;
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN); }
}

mod windows_thread {
    use super::Handle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub(super) fn GetCurrentThread() -> Handle;
        pub(super) fn SetThreadPriority(thread: Handle, priority: i32) -> i32;
    }
}

type Handle = *mut c_void;

#[repr(C)]
struct CounterValue {
    status: u32,
    percent: f64,
}

#[link(name = "pdh")]
unsafe extern "system" {
    fn PdhOpenQueryW(source: *const u16, user: usize, query: *mut Handle) -> u32;
    fn PdhAddEnglishCounterW(query: Handle, path: *const u16, user: usize, counter: *mut Handle) -> u32;
    fn PdhCollectQueryData(query: Handle) -> u32;
    fn PdhGetFormattedCounterValue(
        counter: Handle, format: u32, kind: *mut u32, value: *mut CounterValue,
    ) -> u32;
    fn PdhCloseQuery(query: Handle) -> u32;
}

struct DiskCounter {
    query: Handle,
    counter: Handle,
}

impl DiskCounter {
    fn open() -> Option<Self> {
        let mut query = ptr::null_mut();
        if unsafe { PdhOpenQueryW(ptr::null(), 0, &mut query) } != 0 {
            return None;
        }
        let mut disk = Self { query, counter: ptr::null_mut() };
        let path: Vec<_> = r"\PhysicalDisk(_Total)\% Disk Time".encode_utf16().chain([0]).collect();
        (unsafe { PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut disk.counter) } == 0
            && unsafe { PdhCollectQueryData(query) } == 0).then_some(disk)
    }

    fn busy(&self) -> bool {
        const PDH_FMT_DOUBLE: u32 = 0x200;
        let mut value = CounterValue { status: 0, percent: 0.0 };
        unsafe {
            PdhCollectQueryData(self.query) == 0
                && PdhGetFormattedCounterValue(
                    self.counter, PDH_FMT_DOUBLE, ptr::null_mut(), &mut value,
                ) == 0
                && value.status <= 1
                && value.percent >= 50.0
        }
    }
}

impl Drop for DiskCounter {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
    }
}

pub(super) struct DiskActivity {
    counter: Option<DiskCounter>,
    next: Instant,
    busy: bool,
}

impl DiskActivity {
    pub(super) fn start(now: Instant) -> Self {
        let counter = DiskCounter::open();
        Self { busy: counter.is_some(), counter, next: now + SAMPLE_INTERVAL }
    }

    pub(super) fn busy(&mut self, now: Instant) -> bool {
        if now >= self.next {
            self.busy = self.counter.as_ref().is_some_and(DiskCounter::busy);
            self.next = now + SAMPLE_INTERVAL;
        }
        self.busy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_reconciliation_and_watcher_batches_yield_to_a_busy_disk() {
        assert!(!batch_due(Duration::from_secs(10), true, false));
        assert!(batch_due(Duration::from_secs(20), true, false));
        assert!(!batch_due(Duration::from_secs(20), true, true));
        assert!(batch_due(Duration::from_secs(40), false, true));
        assert!(!reconcile_due(true, true, false, Duration::from_secs(10)));
        assert!(reconcile_due(true, true, false, Duration::from_secs(60)));
        assert!(reconcile_due(true, true, true, Duration::ZERO));
    }

    #[test]
    fn small_writes_stay_in_wal_and_large_batches_get_a_separate_checkpoint() {
        let now = Instant::now();
        let mut wal = WalSchedule::default();
        wal.record(9, now);
        assert!(!wal.due(now + LARGE_WAL_DELAY));
        assert!(wal.allow_merge());
        wal.record(WAL_SOFT_LIMIT, now);
        assert!(wal.due(now + LARGE_WAL_DELAY));
        assert!(!wal.allow_merge());
        wal.complete(true, now);
        assert!(wal.allow_merge());
        assert!(!wal.due(now + SMALL_WAL_DELAY));
    }
}
