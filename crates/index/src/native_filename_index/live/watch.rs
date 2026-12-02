//! Ordinary recursive directory changes. A lost kernel buffer is a rescan.
use std::{
    ffi::{OsString, c_void},
    fs::{File, OpenOptions},
    io,
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf},
    ptr, thread,
    time::Duration,
};

type Handle = *mut c_void;

#[repr(C)]
struct Overlapped {
    internal: usize,
    internal_high: usize,
    offset: u32,
    offset_high: u32,
    event: Handle,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateEventW(
        attributes: *const c_void,
        manual_reset: i32,
        initial_state: i32,
        name: *const u16,
    ) -> Handle;
    fn ResetEvent(event: Handle) -> i32;
    fn ReadDirectoryChangesW(
        directory: Handle,
        buffer: *mut c_void,
        length: u32,
        recursive: i32,
        filter: u32,
        bytes: *mut u32,
        overlapped: *mut Overlapped,
        completion: Option<unsafe extern "system" fn(u32, u32, *mut Overlapped)>,
    ) -> i32;
    fn GetOverlappedResult(
        file: Handle,
        overlapped: *mut Overlapped,
        bytes: *mut u32,
        wait: i32,
    ) -> i32;
    fn CancelIoEx(file: Handle, overlapped: *mut Overlapped) -> i32;
    fn WaitForMultipleObjects(count: u32, handles: *const Handle, all: i32, timeout: u32) -> u32;
}

const IO_INCOMPLETE: i32 = 996;
const IO_PENDING: i32 = 997;
const ENUM_DIR: i32 = 1022;
const BUFFER_WORDS: usize = 16 * 1024;
const MAX_RECORDS: usize = 1024;
const FILE_NAME_CHANGE: u32 = 0x1;
const DIRECTORY_NAME_CHANGE: u32 = 0x2;
const ATTRIBUTES_CHANGE: u32 = 0x4;

#[derive(Debug)]
pub(super) struct Change {
    pub path: PathBuf,
    pub moved_in: bool,
    pub metadata: bool,
    pub present: Option<bool>,
}

pub(super) enum Poll {
    Pending,
    Changes(Vec<Change>),
    Rescan,
}

pub(super) struct Watch {
    file: File,
    event: OwnedHandle,
    buffer: Box<[u32]>,
    operation: Box<Overlapped>,
    pending: bool,
}

impl Watch {
    pub fn open(path: &Path) -> io::Result<Self> {
        const LIST_DIRECTORY: u32 = 1;
        const SHARE_ALL: u32 = 1 | 2 | 4;
        const BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const OVERLAPPED: u32 = 0x4000_0000;
        let file = OpenOptions::new()
            .access_mode(LIST_DIRECTORY)
            .share_mode(SHARE_ALL)
            .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT | OVERLAPPED)
            .open(path)?;
        let raw_event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if raw_event.is_null() {
            return Err(io::Error::last_os_error());
        }
        let event = unsafe { OwnedHandle::from_raw_handle(raw_event) };
        let mut watch = Self {
            file,
            operation: Box::new(operation(&event)),
            event,
            buffer: vec![0; BUFFER_WORDS].into_boxed_slice(),
            pending: false,
        };
        watch.begin()?;
        Ok(watch)
    }

    fn begin(&mut self) -> io::Result<()> {
        // The allocation addresses of the operation and buffer do not change
        // until Windows finishes the request, even when Watch is moved.
        debug_assert!(!self.pending);
        *self.operation = operation(&self.event);
        if unsafe { ResetEvent(self.event.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // The index stores names and attributes. Search reads size and times
        // from the file, so content writes do not need a directory repair.
        let filter = FILE_NAME_CHANGE | DIRECTORY_NAME_CHANGE | ATTRIBUTES_CHANGE;
        let result = unsafe {
            ReadDirectoryChangesW(
                self.file.as_raw_handle(),
                self.buffer.as_mut_ptr().cast(),
                (self.buffer.len() * size_of::<u32>()) as u32,
                1,
                filter,
                ptr::null_mut(),
                &mut *self.operation,
                None,
            )
        };
        if result == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(IO_PENDING) {
                return Err(error);
            }
        }
        self.pending = true;
        Ok(())
    }

    pub fn poll(&mut self) -> io::Result<Poll> {
        let mut bytes = 0;
        let result = unsafe {
            GetOverlappedResult(
                self.file.as_raw_handle(),
                &mut *self.operation,
                &mut bytes,
                0,
            )
        };
        let next = if result == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(IO_INCOMPLETE) {
                return Ok(Poll::Pending);
            }
            self.pending = false;
            if error.raw_os_error() != Some(ENUM_DIR) {
                return Err(error);
            }
            Poll::Rescan
        } else {
            self.pending = false;
            if bytes == 0 || bytes as usize > self.buffer.len() * size_of::<u32>() {
                Poll::Rescan
            } else {
                let data = unsafe {
                    std::slice::from_raw_parts(self.buffer.as_ptr().cast::<u8>(), bytes as usize)
                };
                parse(data).map_or(Poll::Rescan, Poll::Changes)
            }
        };
        self.begin()?;
        Ok(next)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if self.pending {
            let mut bytes = 0;
            // Cancelling does not grant permission to free the overlapped I/O
            // buffers. Drain completion before returning ownership to Rust.
            unsafe {
                CancelIoEx(self.file.as_raw_handle(), &mut *self.operation);
                GetOverlappedResult(
                    self.file.as_raw_handle(),
                    &mut *self.operation,
                    &mut bytes,
                    1,
                );
            }
        }
    }
}

pub(super) fn wait_for_change<'a>(watches: impl Iterator<Item = &'a Watch>, interval: Duration) {
    let mut handles = [ptr::null_mut(); super::MAX_ROOTS];
    let mut count = 0;
    for watch in watches {
        handles[count] = watch.event.as_raw_handle();
        count += 1;
    }
    if count == 0 {
        thread::park_timeout(interval);
        return;
    }
    // Drain completed reads as they arrive. A fixed sleep after every read
    // gives a burst of unrelated changes time to fill the kernel buffer.
    let timeout = interval.as_millis() as u32;
    if unsafe { WaitForMultipleObjects(count as u32, handles.as_ptr(), 0, timeout) } == u32::MAX {
        thread::park_timeout(interval);
    }
}

fn operation(event: &OwnedHandle) -> Overlapped {
    Overlapped {
        internal: 0,
        internal_high: 0,
        offset: 0,
        offset_high: 0,
        event: event.as_raw_handle(),
    }
}

fn parse(mut data: &[u8]) -> Option<Vec<Change>> {
    let mut changes = Vec::new();
    loop {
        let header = data.get(..12)?;
        let next = u32::from_le_bytes(header[..4].try_into().ok()?) as usize;
        let action = u32::from_le_bytes(header[4..8].try_into().ok()?);
        let length = u32::from_le_bytes(header[8..12].try_into().ok()?) as usize;
        if changes.len() >= MAX_RECORDS
            || !(1..=5).contains(&action)
            || length == 0
            || length % 2 != 0
            || (next != 0 && (next < 12 + length || next >= data.len() || next % 4 != 0))
        {
            return None;
        }
        let units = data
            .get(12..12usize.checked_add(length)?)?
            .chunks_exact(2)
            .map(|part| u16::from_le_bytes([part[0], part[1]]))
            .collect::<Vec<_>>();
        if units.contains(&0) {
            return None;
        }
        let path = PathBuf::from(OsString::from_wide(&units));
        if !path.components().all(|part| {
            matches!(part, Component::Normal(name) if super::super::validate_name(name).is_ok())
        }) {
            return None;
        }
        changes.push(Change {
            path,
            moved_in: matches!(action, 1 | 5),
            metadata: action == 3,
            present: (action != 3).then_some(matches!(action, 1 | 5)),
        });
        if next == 0 {
            return Some(changes);
        }
        data = &data[next..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusts_only_bounded_relative_notify_records() {
        let record = |action: u32, path: &str| {
            let name: Vec<u8> = path.encode_utf16().flat_map(u16::to_le_bytes).collect();
            [
                0u32.to_le_bytes(),
                action.to_le_bytes(),
                (name.len() as u32).to_le_bytes(),
            ]
            .into_iter()
            .flatten()
            .chain(name)
            .collect::<Vec<u8>>()
        };
        assert!(parse(&record(5, "rename\\目标.txt")).unwrap()[0].moved_in);
        assert!(parse(&record(5, r"..\escape.txt")).is_none());
        assert!(parse(&record(1, r"C:\absolute.txt")).is_none());
        assert!(parse(&record(1, r"a.txt:alternate")).is_none());
        assert!(parse(&record(1, "ab")[..14]).is_none());
        assert!(parse(&[]).is_none());
    }
}
