//! Pace the live writer's file I/O without pacing foreground SQLite queries.
use super::Shared;
use fm_contracts::{Cancel, ReadGuard, volume_reads};
use rusqlite::{Connection, OpenFlags, ffi};
use std::{
    cell::{Cell, RefCell},
    ffi::{CStr, c_char, c_int, c_void},
    path::Path,
    ptr,
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};

const READ_PER_SECOND: u64 = 768 * 1024;
const CATALOG_READ_PER_SECOND: u64 = 8 * 1024 * 1024;
const WRITE_PER_SECOND: u64 = 512 * 1024;
const BURST: Duration = Duration::from_millis(80);

thread_local! {
    static WRITER: RefCell<Option<Arc<Shared>>> = const { RefCell::new(None) };
    static CATALOG_READ: Cell<bool> = const { Cell::new(false) };
    static VOLUME_CANCEL: RefCell<Option<[Cancel; 3]>> = const { RefCell::new(None) };
}

pub(super) struct VolumeWork {
    _scope: VolumeScope,
    _leases: Vec<ReadGuard>,
}

impl VolumeWork {
    pub(super) fn enter(root: &Path, storage: &Path) -> Option<Self> {
        let session = Cancel::default();
        let source = volume_reads().enter(root, true, &session).ok()?;
        let output = volume_reads().enter(storage, true, &session).ok()?;
        Some(Self {
            _scope: with_volume_cancel(Some([source.cancel.clone(), output.cancel.clone(), session])),
            _leases: vec![source, output],
        })
    }

    pub(super) fn enter_storage_only(storage: &Path) -> Option<Self> {
        let session = Cancel::default();
        let output = volume_reads().enter(storage, true, &session).ok()?;
        let cancel = output.cancel.clone();
        Some(Self {
            _scope: with_volume_cancel(Some([cancel.clone(), cancel, session])),
            _leases: vec![output],
        })
    }
}

pub(super) fn volume_cancel() -> Option<[Cancel; 3]> {
    VOLUME_CANCEL.with(|scope| scope.borrow().clone())
}

pub(super) fn volume_cancelled() -> bool {
    VOLUME_CANCEL.with(|scope| {
        scope.borrow().as_ref().is_some_and(|tokens| tokens.iter().any(Cancel::is_cancelled))
    })
}

pub(super) struct VolumeScope(Option<[Cancel; 3]>);

pub(super) fn with_volume_cancel(cancel: Option<[Cancel; 3]>) -> VolumeScope {
    VolumeScope(VOLUME_CANCEL.replace(cancel))
}

pub(super) fn with_scan_cancel(scan: Option<Cancel>) -> VolumeScope {
    let mut tokens = volume_cancel();
    if let Some(tokens) = &mut tokens && let Some(scan) = scan { tokens[2] = scan; }
    with_volume_cancel(tokens)
}

impl Drop for VolumeScope {
    fn drop(&mut self) {
        VOLUME_CANCEL.replace(self.0.take());
    }
}

pub(super) struct WriterScope(Option<Arc<Shared>>);

pub(super) fn enter(shared: Arc<Shared>) -> WriterScope {
    WriterScope(WRITER.replace(Some(shared)))
}

pub(super) fn suspend_rate_limit() -> WriterScope {
    WriterScope(WRITER.take())
}

impl Drop for WriterScope {
    fn drop(&mut self) {
        WRITER.replace(self.0.take());
    }
}

#[derive(Default)]
struct Timeline {
    next: Option<Instant>,
}

impl Timeline {
    fn reserve(&mut self, now: Instant, bytes: usize, rate: u64) -> Instant {
        let earliest = now.checked_sub(BURST).unwrap_or(now);
        let elapsed = Duration::from_nanos((bytes as u64 * 1_000_000_000).div_ceil(rate));
        let through = self.next.unwrap_or(earliest).max(earliest) + elapsed;
        self.next = Some(through);
        through
    }
}

static READS: Mutex<Timeline> = Mutex::new(Timeline { next: None });
static WRITES: Mutex<Timeline> = Mutex::new(Timeline { next: None });

fn wait_for_io(bytes: usize, timeline: &Mutex<Timeline>, rate: u64) {
    if bytes == 0 {
        return;
    }
    WRITER.with(|writer| {
        let writer = writer.borrow();
        let Some(shared) = writer.as_ref().filter(|shared| !shared.stopped()) else {
            return;
        };
        let through = timeline
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .reserve(Instant::now(), bytes, rate);
        while let Some(delay) = through.checked_duration_since(Instant::now()) {
            if delay.is_zero() || shared.interrupted() {
                break;
            }
            thread::sleep(delay.min(Duration::from_millis(20)));
        }
    });
}

pub(super) fn read(bytes: usize) {
    let rate = if CATALOG_READ.get() { CATALOG_READ_PER_SECOND } else { READ_PER_SECOND };
    wait_for_io(bytes, &READS, rate);
}

// An interrupted journal needs one sequential read of the existing names.
// Limit that pass separately. SQLite writes still use their ordinary budget.
pub(super) fn catalog_read_scope() -> CatalogReadScope {
    CatalogReadScope(CATALOG_READ.replace(true))
}

pub(super) struct CatalogReadScope(bool);

impl Drop for CatalogReadScope {
    fn drop(&mut self) {
        CATALOG_READ.set(self.0);
    }
}

static SHORT_PATH: OnceLock<c_int> = OnceLock::new();
static LONG_PATH: OnceLock<c_int> = OnceLock::new();

pub(in crate::native_filename_index) fn open(
    path: &Path, flags: OpenFlags, long: bool,
) -> super::super::Result<Connection> {
    if !WRITER.with(|writer| writer.borrow().is_some()) {
        return Ok(if long {
            Connection::open_with_flags_and_vfs(path, flags, "win32-longpath")?
        } else {
            Connection::open_with_flags(path, flags)?
        });
    }
    let (base, registered, name) = if long {
        (c"win32-longpath", &LONG_PATH, c"fm-paced-win32-longpath")
    } else {
        (c"win32", &SHORT_PATH, c"fm-paced-win32")
    };
    let status = *registered.get_or_init(|| register(base, name));
    if status != ffi::SQLITE_OK {
        return Err(rusqlite::Error::SqliteFailure(
            ffi::Error::new(status), Some("Could not register the native index I/O limiter".into()),
        ).into());
    }
    Ok(Connection::open_with_flags_and_vfs(path, flags, name.to_str()?)?)
}

// SQLite owns each native file object and its layout. Only the file's
// method table is replaced. Locks, durability and filesystem access stay
// with SQLite's Windows VFS.
#[repr(C)]
struct FileMethods {
    io: ffi::sqlite3_io_methods,
    native: *const ffi::sqlite3_io_methods,
}

#[repr(C)]
struct Vfs {
    io: ffi::sqlite3_vfs,
    native: *mut ffi::sqlite3_vfs,
}

fn register(base: &CStr, name: &'static CStr) -> c_int {
    // The registered table lives until process exit, as does the built-in VFS.
    unsafe {
        let native = ffi::sqlite3_vfs_find(base.as_ptr());
        if native.is_null() || !(1..=3).contains(&(*native).iVersion) || (*native).xOpen.is_none() {
            return ffi::SQLITE_CANTOPEN;
        }
        // SQLite mutates the registry link as other VFSes are registered.
        // Copy the immutable fields individually and provide our own link.
        let io = ffi::sqlite3_vfs {
            iVersion: (*native).iVersion,
            szOsFile: (*native).szOsFile,
            mxPathname: (*native).mxPathname,
            pNext: ptr::null_mut(),
            zName: name.as_ptr(),
            pAppData: (*native).pAppData,
            xOpen: Some(open_file),
            xDelete: (*native).xDelete,
            xAccess: (*native).xAccess,
            xFullPathname: (*native).xFullPathname,
            xDlOpen: (*native).xDlOpen,
            xDlError: (*native).xDlError,
            xDlSym: (*native).xDlSym,
            xDlClose: (*native).xDlClose,
            xRandomness: (*native).xRandomness,
            xSleep: (*native).xSleep,
            xCurrentTime: (*native).xCurrentTime,
            xGetLastError: (*native).xGetLastError,
            xCurrentTimeInt64: (*native).xCurrentTimeInt64,
            xSetSystemCall: (*native).xSetSystemCall,
            xGetSystemCall: (*native).xGetSystemCall,
            xNextSystemCall: (*native).xNextSystemCall,
        };
        let wrapper = Box::into_raw(Box::new(Vfs { io, native }));
        let result = ffi::sqlite3_vfs_register(&mut (*wrapper).io, 0);
        if result != ffi::SQLITE_OK {
            drop(Box::from_raw(wrapper));
        }
        result
    }
}

unsafe extern "C" fn open_file(
    vfs: *mut ffi::sqlite3_vfs, name: *const c_char, file: *mut ffi::sqlite3_file,
    flags: c_int, output: *mut c_int,
) -> c_int {
    unsafe {
        let native = (*vfs.cast::<Vfs>()).native;
        let Some(open) = (*native).xOpen else { return ffi::SQLITE_CANTOPEN };
        let result = open(native, name, file, flags, output);
        if result != ffi::SQLITE_OK {
            return result;
        }
        let original = (*file).pMethods;
        if original.is_null() {
            return ffi::SQLITE_CANTOPEN;
        }
        let mut io = ptr::read(original);
        // Both callbacks receive the original SQLite file allocation.
        io.xClose = Some(close_file);
        io.xRead = Some(read_file);
        io.xWrite = Some(write_file);
        // Reading memory-mapped pages would bypass xRead.
        if io.iVersion >= 3 {
            io.xFetch = Some(no_fetch);
            io.xUnfetch = Some(no_unfetch);
        }
        (*file).pMethods = Box::into_raw(Box::new(FileMethods { io, native: original })).cast();
        ffi::SQLITE_OK
    }
}

unsafe extern "C" fn close_file(file: *mut ffi::sqlite3_file) -> c_int {
    unsafe {
        let methods = Box::from_raw((*file).pMethods.cast_mut().cast::<FileMethods>());
        (*file).pMethods = methods.native;
        match (*methods.native).xClose {
            Some(close) => close(file),
            None => ffi::SQLITE_IOERR_CLOSE,
        }
    }
}

unsafe extern "C" fn read_file(
    file: *mut ffi::sqlite3_file, output: *mut c_void, count: c_int, offset: i64,
) -> c_int {
    read(count.max(0) as usize);
    unsafe {
        let native = (*(*file).pMethods.cast::<FileMethods>()).native;
        match (*native).xRead {
            Some(read) => read(file, output, count, offset),
            None => ffi::SQLITE_IOERR_READ,
        }
    }
}

unsafe extern "C" fn write_file(
    file: *mut ffi::sqlite3_file, input: *const c_void, count: c_int, offset: i64,
) -> c_int {
    wait_for_io(count.max(0) as usize, &WRITES, WRITE_PER_SECOND);
    unsafe {
        let native = (*(*file).pMethods.cast::<FileMethods>()).native;
        match (*native).xWrite {
            Some(write) => write(file, input, count, offset),
            None => ffi::SQLITE_IOERR_WRITE,
        }
    }
}

unsafe extern "C" fn no_fetch(
    _file: *mut ffi::sqlite3_file, _offset: i64, _count: c_int, output: *mut *mut c_void,
) -> c_int {
    unsafe { *output = ptr::null_mut() };
    ffi::SQLITE_OK
}

unsafe extern "C" fn no_unfetch(
    _file: *mut ffi::sqlite3_file, _offset: i64, _data: *mut c_void,
) -> c_int {
    ffi::SQLITE_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_build_restores_the_writer_budget_on_exit() {
        let shared = Arc::new(Shared {
            stop: std::sync::atomic::AtomicBool::new(false),
            wake: std::sync::Condvar::new(),
            state: Mutex::new(Vec::new()),
        });
        let _writer = enter(shared.clone());
        {
            let _initial_build = suspend_rate_limit();
            assert!(WRITER.with(|writer| writer.borrow().is_none()));
        }
        assert!(WRITER.with(|writer| writer.borrow().as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &shared))));
    }

    #[test]
    fn reservations_share_a_bounded_burst_and_keep_the_remaining_debt() {
        let now = Instant::now();
        let mut rate = Timeline::default();
        assert!(rate.reserve(now, 4096, READ_PER_SECOND) <= now);
        let paid = rate.reserve(now, READ_PER_SECOND as usize, READ_PER_SECOND);
        assert!(paid >= now + Duration::from_millis(920));
        assert!(rate.reserve(now, 4096, READ_PER_SECOND) > paid);
        let later = now + Duration::from_secs(8);
        assert!(rate.reserve(later, 4096, READ_PER_SECOND) <= later);
    }
}
