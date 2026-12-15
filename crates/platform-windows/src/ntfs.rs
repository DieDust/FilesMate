//! Read-only NTFS metadata adapter. No privilege, journal creation or service APIs.
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};
pub const BUFFER_BYTES: usize = 256 * 1024;
pub const MFT_ENUM_BUFFER_BYTES: usize = 2 * 1024 * 1024;

/// Encode a UTF-16 filename slice into FilesMate's `PostingLayout::Compact` wire/storage
/// representation: direct UTF-8 for valid Unicode, or `0xFF` + LE UTF-16 bytes for
/// filenames containing unpaired surrogates. Returns `false` if empty or invalid path char.
pub fn encode_utf16_compact(units: &[u16], out: &mut Vec<u8>) -> bool {
    out.clear();
    if units.is_empty() {
        return false;
    }
    let mut ascii_only = true;
    for &u in units {
        if matches!(u, 0 | 47 | 92 | 58) {
            return false;
        }
        if u >= 0x80 {
            ascii_only = false;
        }
    }
    if ascii_only {
        out.reserve(units.len());
        for &u in units {
            out.push(u as u8);
        }
        return true;
    }
    let mut buf = [0u8; 4];
    for decoded in char::decode_utf16(units.iter().copied()) {
        match decoded {
            Ok(ch) => out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes()),
            Err(_) => {
                out.clear();
                out.reserve(1 + units.len() * 2);
                out.push(0xff);
                for &u in units {
                    out.extend_from_slice(&u.to_le_bytes());
                }
                return true;
            }
        }
    }
    !out.is_empty()
}

/// Zero-allocation parser for `FSCTL_ENUM_USN_DATA` and `FSCTL_READ_USN_JOURNAL` buffers
/// (up to `MFT_ENUM_BUFFER_BYTES`). Calls `visit(file_frn, parent_frn, usn, reason, attrs, name_utf16)`.
pub fn parse_raw_records(
    bytes: &[u8],
    mut visit: impl FnMut(u64, u64, i64, u32, u32, &[u16]) -> io::Result<()>,
) -> io::Result<u64> {
    if bytes.len() < 8 || bytes.len() > MFT_ENUM_BUFFER_BYTES {
        return Err(invalid("NTFS response buffer outside budget"));
    }
    let next = u64_at(bytes, 0);
    let mut offset = 8;
    let mut units = [0u16; 260];
    while offset < bytes.len() {
        if bytes.len() - offset < 8 {
            return Err(invalid("truncated USN header"));
        }
        let length = u32_at(bytes, offset) as usize;
        if length < 60 || length % 8 != 0 || length > bytes.len() - offset {
            return Err(invalid("invalid USN record length"));
        }
        let b = &bytes[offset..offset + length];
        let major = u16_at(b, 4);
        let (file, parent, usn, reason, attrs, nlen, noff, minimum) = match major {
            2 => (
                u64_at(b, 8),
                u64_at(b, 16),
                i64_at(b, 24),
                u32_at(b, 40),
                u32_at(b, 52),
                u16_at(b, 56) as usize,
                u16_at(b, 58) as usize,
                60,
            ),
            3 if length >= 76 && u64_at(b, 16) == 0 && u64_at(b, 32) == 0 => (
                u64_at(b, 8),
                u64_at(b, 24),
                i64_at(b, 40),
                u32_at(b, 56),
                u32_at(b, 68),
                u16_at(b, 72) as usize,
                u16_at(b, 74) as usize,
                76,
            ),
            _ => {
                return Err(invalid(
                    "unsupported USN major version or 128-bit identity; enumeration required",
                ));
            }
        };
        if nlen == 0 || nlen % 2 != 0 || noff < minimum || noff > length || nlen > length - noff {
            return Err(invalid("invalid USN filename bounds"));
        }
        let char_count = nlen / 2;
        if char_count <= units.len() {
            for (dst, chunk) in units[..char_count]
                .iter_mut()
                .zip(b[noff..noff + nlen].chunks_exact(2))
            {
                *dst = u16::from_le_bytes([chunk[0], chunk[1]]);
            }
            visit(file, parent, usn, reason, attrs, &units[..char_count])?;
        } else {
            let mut wide = Vec::with_capacity(char_count);
            for chunk in b[noff..noff + nlen].chunks_exact(2) {
                wide.push(u16::from_le_bytes([chunk[0], chunk[1]]));
            }
            visit(file, parent, usn, reason, attrs, &wide)?;
        }
        offset += length;
    }
    Ok(next)
}
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Volume {
    pub mount: PathBuf,
    pub guid: String,
    pub serial: u64,
    pub filesystem: String,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Journal {
    pub id: u64,
    pub first: i64,
    pub next: i64,
    pub lowest_valid: i64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub file: u64,
    pub parent: u64,
    pub usn: i64,
    pub timestamp: i64,
    pub reason: u32,
    pub attributes: u32,
    pub name: OsString,
}
#[derive(Clone, Debug)]
pub struct Batch {
    pub next: u64,
    pub records: Vec<Record>,
}

/// The ordinary-user journal returns identities and change reasons with names removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdChange {
    pub file: u64,
    pub parent: u64,
    pub usn: i64,
    pub reason: u32,
    pub attributes: u32,
}

#[derive(Debug)]
pub struct IdBatch {
    pub next: i64,
    pub records: Vec<IdChange>,
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}
fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}
fn i64_at(b: &[u8], i: usize) -> i64 {
    u64_at(b, i) as i64
}
pub fn parse_batch(bytes: &[u8]) -> io::Result<Batch> {
    if bytes.len() < 8 || bytes.len() > BUFFER_BYTES {
        return Err(invalid("NTFS response buffer outside budget"));
    }
    let mut offset = 8;
    let mut records = Vec::new();
    while offset < bytes.len() {
        if bytes.len() - offset < 8 {
            return Err(invalid("truncated USN header"));
        }
        let length = u32_at(bytes, offset) as usize;
        if length < 60 || length % 8 != 0 || length > bytes.len() - offset {
            return Err(invalid("invalid USN record length"));
        }
        let b = &bytes[offset..offset + length];
        let (file, parent, usn, time, reason, attrs, nlen, noff) = match u16_at(b, 4) {
            2 => (
                u64_at(b, 8),
                u64_at(b, 16),
                i64_at(b, 24),
                i64_at(b, 32),
                u32_at(b, 40),
                u32_at(b, 52),
                u16_at(b, 56) as usize,
                u16_at(b, 58) as usize,
            ),
            3 if length >= 76 && u64_at(b, 16) == 0 && u64_at(b, 32) == 0 => (
                u64_at(b, 8),
                u64_at(b, 24),
                i64_at(b, 40),
                i64_at(b, 48),
                u32_at(b, 56),
                u32_at(b, 68),
                u16_at(b, 72) as usize,
                u16_at(b, 74) as usize,
            ),
            _ => {
                return Err(invalid(
                    "unsupported USN major version or 128-bit identity; enumeration required",
                ));
            }
        };
        let minimum = if u16_at(b, 4) == 2 { 60 } else { 76 };
        if nlen == 0 || nlen % 2 != 0 || noff < minimum || noff > length || nlen > length - noff {
            return Err(invalid("invalid USN filename bounds"));
        }
        let name = b[noff..noff + nlen]
            .chunks_exact(2)
            .map(|x| u16::from_le_bytes([x[0], x[1]]))
            .collect::<Vec<_>>();
        if name.iter().any(|u| matches!(*u, 0 | 47 | 92 | 58)) {
            return Err(invalid("USN name is not a path component"));
        }
        #[cfg(windows)]
        let name = {
            use std::os::windows::ffi::OsStringExt;
            OsString::from_wide(&name)
        };
        #[cfg(not(windows))]
        let name = OsString::from(String::from_utf16_lossy(&name));
        if records.len() >= 4096 {
            return Err(invalid("USN batch record count exceeded; no truncation"));
        }
        records.push(Record {
            file,
            parent,
            usn,
            timestamp: time,
            reason,
            attributes: attrs,
            name,
        });
        offset += length;
    }
    Ok(Batch {
        next: u64_at(bytes, 0),
        records,
    })
}

fn parse_id_batch(bytes: &[u8]) -> io::Result<IdBatch> {
    if !(8..=BUFFER_BYTES).contains(&bytes.len()) {
        return Err(invalid("Invalid NTFS identity journal page length"));
    }
    let next = i64_at(bytes, 0);
    let mut records = Vec::new();
    let mut remaining = &bytes[8..];
    while !remaining.is_empty() {
        if remaining.len() < 8 {
            return Err(invalid("Truncated NTFS identity journal record"));
        }
        let length = u32_at(remaining, 0) as usize;
        if length < 60 || length % 8 != 0 || length > remaining.len() {
            return Err(invalid("Invalid NTFS identity record length"));
        }
        let row = &remaining[..length];
        let (file, parent, usn, reason, attributes, name_length) = match u16_at(row, 4) {
            2 => (8, 16, 24, 40, 52, 56),
            3 if length >= 76 && u64_at(row, 16) == 0 && u64_at(row, 32) == 0 => {
                (8, 24, 40, 56, 68, 72)
            }
            _ => return Err(invalid("Unsupported NTFS identity journal record")),
        };
        if u16_at(row, name_length) != 0 || records.len() >= 4096 {
            return Err(invalid("Unexpected NTFS identity journal payload"));
        }
        records.push(IdChange {
            file: u64_at(row, file),
            parent: u64_at(row, parent),
            usn: i64_at(row, usn),
            reason: u32_at(row, reason),
            attributes: u32_at(row, attributes),
        });
        remaining = &remaining[length..];
    }
    Ok(IdBatch { next, records })
}

pub fn parse_journal(b: &[u8]) -> io::Result<Journal> {
    if b.len() < 56 || b.len() > BUFFER_BYTES {
        return Err(invalid("invalid USN journal response"));
    }
    let j = Journal {
        id: u64_at(b, 0),
        first: i64_at(b, 8),
        next: i64_at(b, 16),
        lowest_valid: i64_at(b, 24),
    };
    if j.first < 0 || j.next < j.first || j.lowest_valid < 0 || j.lowest_valid > j.next {
        return Err(invalid("invalid USN journal range"));
    }
    Ok(j)
}
#[cfg(windows)]
#[path = "ntfs_layout.rs"]
mod file_layout;
#[cfg(windows)]
pub use file_layout::LayoutName;
#[cfg(windows)]
#[path = "ntfs_layout_worker.rs"]
mod layout_worker;
#[cfg(windows)]
pub use layout_worker::{LayoutReader, run_layout_worker_if_requested};

#[cfg(windows)]
mod native {
    use super::*;
    use std::{
        fs::{File, OpenOptions},
        os::windows::{
            ffi::OsStrExt,
            fs::OpenOptionsExt,
            io::{AsRawHandle, FromRawHandle},
        },
        path::Component,
    };
    use windows::Win32::{
        Foundation::{ERROR_INVALID_PARAMETER, HANDLE},
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_DESCRIPTOR,
            FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdType,
            GetFileInformationByHandle, GetFinalPathNameByHandleW, OpenFileById, VOLUME_NAME_NONE,
        },
    };

    const QUERY_USN_JOURNAL: u32 = 0x900f4;
    const READ_UNPRIVILEGED_USN_JOURNAL: u32 = 0x903ab;
    const QUERY_FILE_LAYOUT: u32 = 0x90277;

    #[repr(align(8))]
    struct ReadJournalInput([u8; 48]);
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetVolumePathNameW(path: *const u16, volume: *mut u16, length: u32) -> i32;
        fn GetVolumeNameForVolumeMountPointW(mount: *const u16, name: *mut u16, length: u32)
        -> i32;
        fn GetVolumeInformationW(
            mount: *const u16,
            name: *mut u16,
            name_length: u32,
            serial: *mut u32,
            maximum: *mut u32,
            flags: *mut u32,
            filesystem: *mut u16,
            filesystem_length: u32,
        ) -> i32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn DeviceIoControl(
            handle: *mut std::ffi::c_void,
            code: u32,
            input: *const u8,
            input_length: u32,
            output: *mut u8,
            output_length: u32,
            returned: *mut u32,
            overlapped: *mut std::ffi::c_void,
        ) -> i32;
    }
    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }
    fn path16(b: &[u16]) -> PathBuf {
        use std::os::windows::ffi::OsStringExt;
        PathBuf::from(OsString::from_wide(
            &b[..b.iter().position(|x| *x == 0).unwrap_or(b.len())],
        ))
    }
    pub fn volume(path: &Path) -> io::Result<Volume> {
        let mut mount = vec![0u16; 32768];
        let path = wide(path);
        if unsafe { GetVolumePathNameW(path.as_ptr(), mount.as_mut_ptr(), mount.len() as u32) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if unsafe { GetDriveTypeW(mount.as_ptr()) } == 4 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "network volume uses enumeration",
            ));
        }
        let mut guid = vec![0u16; 128];
        let mut fs = vec![0u16; 64];
        let (mut serial, mut maximum, mut flags) = (0, 0, 0);
        if unsafe {
            GetVolumeInformationW(
                mount.as_ptr(),
                std::ptr::null_mut(),
                0,
                &mut serial,
                &mut maximum,
                &mut flags,
                fs.as_mut_ptr(),
                fs.len() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if unsafe {
            GetVolumeNameForVolumeMountPointW(mount.as_ptr(), guid.as_mut_ptr(), guid.len() as u32)
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Volume {
            mount: path16(&mount),
            guid: path16(&guid).to_string_lossy().into_owned(),
            serial: serial as u64,
            filesystem: path16(&fs).to_string_lossy().into_owned(),
        })
    }

    /// Parallel staging helps a fixed NTFS drive whose driver reports no seek penalty.
    pub fn supports_parallel_copy(source: &Path, target: &Path, expected_volume: u64) -> bool {
        const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002d_1400;
        const STORAGE_DEVICE_SEEK_PENALTY_PROPERTY: u32 = 7;
        const DRIVE_FIXED: u32 = 3;

        let (Ok(volume), Ok(destination)) = (volume(source), volume(target)) else { return false; };
        if volume.serial != expected_volume || !volume.guid.eq_ignore_ascii_case(&destination.guid)
            || !volume.filesystem.eq_ignore_ascii_case("NTFS")
            || unsafe { GetDriveTypeW(wide(&volume.mount).as_ptr()) } != DRIVE_FIXED
        {
            return false;
        }
        let Ok(device) = OpenOptions::new().access_mode(0).share_mode(3)
            .open(volume.guid.trim_end_matches('\\')) else { return false; };
        // STORAGE_PROPERTY_QUERY with PropertyStandardQuery. The reply has two
        // u32 header fields followed by the one-byte IncursSeekPenalty value.
        let query = [STORAGE_DEVICE_SEEK_PENALTY_PROPERTY, 0, 0];
        let mut descriptor = [0u32; 3];
        let mut written = 0;
        let ok = unsafe {
            DeviceIoControl(device.as_raw_handle(), IOCTL_STORAGE_QUERY_PROPERTY,
                query.as_ptr().cast(), std::mem::size_of_val(&query) as u32,
                descriptor.as_mut_ptr().cast(), std::mem::size_of_val(&descriptor) as u32,
                &mut written, std::ptr::null_mut())
        };
        ok != 0 && written >= 9 && descriptor[0] >= 9 && descriptor[1] >= 9
            && descriptor[2] & 0xff == 0
    }
    pub struct Reader {
        pub volume: Volume,
        file: File,
        overlapped: bool,
    }
    #[repr(C)]
    struct RawOverlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        event: *mut std::ffi::c_void,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateEventW(
            attrs: *const std::ffi::c_void,
            manual_reset: i32,
            initial: i32,
            name: *const u16,
        ) -> *mut std::ffi::c_void;
        fn CloseHandle(h: *mut std::ffi::c_void) -> i32;
        fn WaitForMultipleObjects(
            count: u32,
            handles: *const *mut std::ffi::c_void,
            wait_all: i32,
            timeout_ms: u32,
        ) -> u32;
        fn GetOverlappedResult(
            file: *mut std::ffi::c_void,
            overlapped: *mut RawOverlapped,
            bytes: *mut u32,
            wait: i32,
        ) -> i32;
        fn CancelIoEx(file: *mut std::ffi::c_void, overlapped: *mut RawOverlapped) -> i32;
    }

    impl Reader {
        pub fn open(path: &Path) -> io::Result<Self> {
            Self::open_inner(path, false)
        }
        pub fn open_overlapped(path: &Path) -> io::Result<Self> {
            Self::open_inner(path, true)
        }
        fn open_inner(path: &Path, overlapped: bool) -> io::Result<Self> {
            const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
            let volume = volume(path)?;
            if volume.filesystem.to_uppercase() != "NTFS" {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "non-NTFS volume uses enumeration",
                ));
            }
            let mut opts = OpenOptions::new();
            opts.read(true).access_mode(0x80000000).share_mode(7);
            if overlapped {
                opts.custom_flags(FILE_FLAG_OVERLAPPED);
            }
            let file = opts.open(volume.guid.trim_end_matches('\\'))?;
            Ok(Self { volume, file, overlapped })
        }
        pub(crate) fn space_pages(&self, serial: u64, emit: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
            if self.overlapped || self.volume.serial != serial
                || unsafe { GetDriveTypeW(wide(&self.volume.mount).as_ptr()) } != 3
            {
                return Err(invalid("Expected a fixed NTFS volume"));
            }
            crate::ntfs_space::stream(&self.file, serial as u32, emit)
        }
        fn ioctl_into(
            &self,
            code: u32,
            input: &[u8],
            out: &mut [u8],
            cancel_event: Option<*mut std::ffi::c_void>,
            wait_ms: Option<u32>,
        ) -> io::Result<usize> {
            if !self.overlapped {
                return Ok(control(&self.file, code, input, out)?.len());
            }
            const ERROR_IO_PENDING: i32 = 997;
            const WAIT_OBJECT_0: u32 = 0;
            const WAIT_TIMEOUT: u32 = 258;
            let ev = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
            if ev.is_null() {
                return Err(io::Error::last_os_error());
            }
            struct EventGuard(*mut std::ffi::c_void);
            impl Drop for EventGuard {
                fn drop(&mut self) {
                    unsafe { CloseHandle(self.0) };
                }
            }
            let _guard = EventGuard(ev);
            let mut ov = RawOverlapped {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                event: ev,
            };
            let mut size = 0u32;
            let ok = unsafe {
                DeviceIoControl(
                    self.file.as_raw_handle(),
                    code,
                    input.as_ptr(),
                    input.len() as u32,
                    out.as_mut_ptr(),
                    out.len() as u32,
                    &mut size,
                    (&mut ov as *mut RawOverlapped).cast(),
                )
            };
            if ok != 0 {
                return Ok(size as usize);
            }
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(ERROR_IO_PENDING) {
                return Err(err);
            }
            let handles = [ev, cancel_event.unwrap_or(std::ptr::null_mut())];
            let count = if cancel_event.is_some() { 2 } else { 1 };
            let wait = unsafe {
                WaitForMultipleObjects(count, handles.as_ptr(), 0, wait_ms.unwrap_or(u32::MAX))
            };
            if wait != WAIT_OBJECT_0 {
                let error = match wait {
                    WAIT_TIMEOUT => io::Error::new(io::ErrorKind::TimedOut, "NTFS IO wait expired"),
                    state if state == WAIT_OBJECT_0 + 1 => {
                        io::Error::new(io::ErrorKind::Interrupted, "NTFS IO cancelled")
                    }
                    _ => io::Error::last_os_error(),
                };
                // Drain the request before returning its stack buffers to the caller.
                let completed = unsafe {
                    CancelIoEx(self.file.as_raw_handle(), &mut ov);
                    GetOverlappedResult(self.file.as_raw_handle(), &mut ov, &mut size, 1) != 0
                };
                if wait == WAIT_TIMEOUT && completed {
                    return Ok(size as usize);
                }
                return Err(error);
            }
            let done = unsafe {
                GetOverlappedResult(self.file.as_raw_handle(), &mut ov, &mut size, 1)
            };
            if done == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(size as usize)
        }
        fn control(&self, code: u32, input: &[u8]) -> io::Result<Vec<u8>> {
            let mut out = vec![0; BUFFER_BYTES];
            let size = self.ioctl_into(code, input, &mut out, None, None)?;
            out.truncate(size);
            Ok(out)
        }
        pub fn journal(&self) -> io::Result<Journal> {
            self.journal_with_capacity().map(|(j, _)| j)
        }
        pub fn journal_with_capacity(&self) -> io::Result<(Journal, u64)> {
            let mut out = [0u8; 128];
            let size = self.ioctl_into(QUERY_USN_JOURNAL, &[], &mut out, None, None)?;
            let bytes = out.get(..size).ok_or_else(|| invalid("NTFS journal response overflow"))?;
            Ok((parse_journal(bytes)?, u64_at(bytes, 40)))
        }
        pub fn root_frn(&self) -> io::Result<u64> {
            let dir = OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES.0)
                .share_mode(7)
                .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
                .open(&self.volume.mount)?;
            let id = crate::identity(&dir)?;
            if id.volume != self.volume.serial {
                return Err(invalid("NTFS root directory volume mismatch"));
            }
            Ok(id.object)
        }
        /// Single-pass high-throughput MFT enumeration via `FSCTL_ENUM_USN_DATA` (2 MiB buffer,
        /// zero per-record heap allocations). Streams `(frn, parent_frn, attributes, utf16_name)`.
        pub fn enumerate_raw(
            &self,
            high_usn: i64,
            cancel_event: Option<*mut std::ffi::c_void>,
            mut on_page: impl FnMut() -> io::Result<()>,
            mut on_record: impl FnMut(u64, u64, u32, &[u16]) -> io::Result<()>,
        ) -> io::Result<()> {
            const FSCTL_ENUM_USN_DATA: u32 = 0x900b3;
            const ERROR_HANDLE_EOF: i32 = 38;
            let mut out = vec![0u8; MFT_ENUM_BUFFER_BYTES];
            let mut start: u64 = 0;
            let mut input = [0u8; 24];
            input[8..16].copy_from_slice(&0i64.to_le_bytes());
            input[16..24].copy_from_slice(&high_usn.to_le_bytes());
            loop {
                on_page()?;
                input[0..8].copy_from_slice(&start.to_le_bytes());
                let size = match self.ioctl_into(FSCTL_ENUM_USN_DATA, &input, &mut out, cancel_event, None) {
                    Ok(sz) => sz,
                    Err(e) if e.raw_os_error() == Some(ERROR_HANDLE_EOF) => return Ok(()),
                    Err(e) => return Err(e),
                };
                if size <= 8 {
                    return Ok(());
                }
                let mut count = 0usize;
                let next = parse_raw_records(&out[..size], |file, parent, _, _, attrs, name| {
                    count += 1;
                    on_record(file, parent, attrs, name)
                })?;
                if count == 0 {
                    return Ok(());
                }
                if next <= start {
                    return Err(invalid("MFT cursor did not advance"));
                }
                start = next;
            }
        }
        /// Read full filenames from the journal. A timed overlapped wait with no matching
        /// records returns the same cursor so the watcher can release idle resources.
        pub fn read_usn_raw(
            &self,
            start_usn: i64,
            journal_id: u64,
            reason_mask: u32,
            wait_ms: u32,
            cancel_event: Option<*mut std::ffi::c_void>,
            out_buf: &mut Vec<u8>,
            mut on_record: impl FnMut(u64, u64, i64, u32, u32, &[u16]) -> io::Result<()>,
        ) -> io::Result<i64> {
            const FSCTL_READ_USN_JOURNAL: u32 = 0x900bb;
            if start_usn < 0 {
                return Err(invalid("negative journal cursor"));
            }
            if out_buf.len() < BUFFER_BYTES {
                out_buf.resize(BUFFER_BYTES, 0);
            }
            // NTFS ignores the journal Timeout member on asynchronous handles.
            let timeout_secs = u64::from(wait_ms.div_ceil(1_000));
            let bytes_to_wait = u64::from(wait_ms > 0);
            let mut input = [0u8; 40];
            input[0..8].copy_from_slice(&start_usn.to_le_bytes());
            input[8..12].copy_from_slice(&reason_mask.to_le_bytes());
            input[12..16].copy_from_slice(&0u32.to_le_bytes()); // ReturnOnlyOnClose = 0 (real-time!)
            input[16..24].copy_from_slice(&timeout_secs.to_le_bytes());
            input[24..32].copy_from_slice(&bytes_to_wait.to_le_bytes());
            input[32..40].copy_from_slice(&journal_id.to_le_bytes());
            let size = match self.ioctl_into(
                FSCTL_READ_USN_JOURNAL,
                &input,
                out_buf,
                cancel_event,
                (wait_ms > 0).then_some(wait_ms),
            ) {
                Err(error) if error.kind() == io::ErrorKind::TimedOut => return Ok(start_usn),
                result => result?,
            };
            if size < 8 {
                return Err(invalid("truncated USN journal reply"));
            }
            let next_u64 = parse_raw_records(&out_buf[..size], |f, p, u, r, a, n| {
                on_record(f, p, u, r, a, n)
            })?;
            if next_u64 > i64::MAX as u64 || (next_u64 as i64) < start_usn {
                return Err(invalid("journal cursor rolled back"));
            }
            Ok(next_u64 as i64)
        }
        pub fn file_layout(&self, include: impl Fn(u32) -> bool,
            mut page: impl FnMut() -> io::Result<()>, mut visit: impl FnMut(LayoutName) -> io::Result<()>) -> io::Result<()>
        {
            const RESTART: u8 = 1;
            const INCLUDE_NAMES: u8 = 2;
            const HANDLE_EOF: i32 = 38;
            const NO_MORE_FILES: i32 = 18;
            const MORE_DATA: i32 = 234;
            // QUERY_FILE_LAYOUT_INPUT with no filters. NTFS advances the cursor
            // on this handle, and the next pass explicitly restarts it.
            let mut input = ReadJournalInput([0; 48]);
            input.0[4] = RESTART | INCLUDE_NAMES;
            let mut output = vec![0u8; 1024 * 1024];
            loop {
                page()?;
                let mut size = 0;
                let ok = unsafe { DeviceIoControl(self.file.as_raw_handle(), QUERY_FILE_LAYOUT,
                    input.0.as_ptr(), 32, output.as_mut_ptr(), output.len() as u32, &mut size, std::ptr::null_mut()) };
                input.0[4] = INCLUDE_NAMES;
                let more = if ok == 0 {
                    let error = io::Error::last_os_error();
                    match error.raw_os_error() {
                        Some(HANDLE_EOF | NO_MORE_FILES) => return Ok(()),
                        Some(MORE_DATA) if size >= 16 => true,
                        _ => return Err(error),
                    }
                } else { false };
                if size == 0 { return Ok(()); }
                let bytes = output.get(..size as usize).ok_or_else(|| invalid("NTFS file layout exceeds its buffer"))?;
                if file_layout::decode_page(bytes, &include, &mut visit)? == 0 {
                    return if more { Err(invalid("NTFS file layout stopped before end of volume")) } else { Ok(()) };
                }
            }
        }
        pub fn enumerate(&self, start: u64, high: i64) -> io::Result<Option<Batch>> {
            let mut input = Vec::with_capacity(24);
            input.extend(start.to_le_bytes());
            input.extend(0i64.to_le_bytes());
            input.extend(high.to_le_bytes());
            match self.control(0x900b3, &input) {
                Ok(b) => {
                    let batch = parse_batch(&b)?;
                    if !batch.records.is_empty() && batch.next <= start {
                        return Err(invalid("MFT cursor did not advance"));
                    }
                    Ok(Some(batch))
                }
                Err(e) if e.raw_os_error() == Some(38) => Ok(None),
                Err(e) => Err(e),
            }
        }
        pub fn changes(&self, start: i64, journal: u64) -> io::Result<Batch> {
            if start < 0 {
                return Err(invalid("negative journal cursor"));
            }
            let mut input = Vec::with_capacity(40);
            input.extend(start.to_le_bytes());
            input.extend(u32::MAX.to_le_bytes());
            input.extend(0u32.to_le_bytes());
            input.extend(0u64.to_le_bytes());
            input.extend(0u64.to_le_bytes());
            input.extend(journal.to_le_bytes());
            let batch = parse_batch(&self.control(0x900bb, &input)?)?;
            if batch.next > i64::MAX as u64 || (batch.next as i64) < start {
                return Err(invalid("journal cursor rolled back"));
            }
            Ok(batch)
        }
    }

    /// Read change hints through an ordinary directory handle. The handle never
    /// opens the block device or requests volume read privileges.
    pub struct UnprivilegedJournal {
        pub volume: Volume,
        pub directory: fm_contracts::FileId,
        file: File,
        output: Vec<u8>,
    }

    impl UnprivilegedJournal {
        pub fn open(path: &Path) -> io::Result<Self> {
            let volume = volume(path)?;
            if !volume.filesystem.eq_ignore_ascii_case("NTFS") {
                return Err(io::Error::new(io::ErrorKind::Unsupported, "NTFS required"));
            }
            let file = OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES.0)
                .share_mode(7)
                .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
                .open(path)?;
            let directory = crate::identity(&file)?;
            if !file.metadata()?.is_dir() || directory.volume != volume.serial {
                return Err(invalid("NTFS journal directory identity changed"));
            }
            Ok(Self {
                volume,
                directory,
                file,
                output: Vec::new(),
            })
        }

        pub fn journal(&self) -> io::Result<Journal> {
            query_journal(&self.file)
        }

        pub fn journal_with_capacity(&self) -> io::Result<(Journal, u64)> {
            query_journal_with_capacity(&self.file)
        }

        pub fn changes(&mut self, start: i64, journal: u64, reason: u32) -> io::Result<IdBatch> {
            if start < 0 || journal == 0 || reason == 0 {
                return Err(invalid("Invalid NTFS journal query"));
            }
            // READ_USN_JOURNAL_DATA_V1. Request named-record versions so the
            // journal returns their redacted identities even with range tracking.
            let mut input = ReadJournalInput([0; 48]);
            input.0[0..8].copy_from_slice(&start.to_le_bytes());
            input.0[8..12].copy_from_slice(&reason.to_le_bytes());
            input.0[32..40].copy_from_slice(&journal.to_le_bytes());
            input.0[40..42].copy_from_slice(&2u16.to_le_bytes());
            input.0[42..44].copy_from_slice(&3u16.to_le_bytes());
            if self.output.is_empty() {
                self.output.resize(BUFFER_BYTES, 0);
            }
            let bytes = control(
                &self.file,
                READ_UNPRIVILEGED_USN_JOURNAL,
                &input.0,
                &mut self.output,
            )?;
            parse_id_batch(bytes)
        }

        pub fn path_hint(&self, id: u64) -> io::Result<PathBuf> {
            self.resolve_hint(id, false)
        }

        /// A redacted journal reports the original parent, but not the name.
        /// Resolve metadata directly only if the identity has a single path.
        pub fn single_file_hint(&self, id: u64) -> io::Result<PathBuf> {
            self.resolve_hint(id, true)
        }

        fn resolve_hint(&self, id: u64, single_file: bool) -> io::Result<PathBuf> {
            let mut descriptor = FILE_ID_DESCRIPTOR {
                dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
                Type: FileIdType,
                ..Default::default()
            };
            descriptor.Anonymous.FileId = id as i64;
            let open = |access| {
                unsafe {
                    OpenFileById(
                        HANDLE(self.file.as_raw_handle()),
                        &descriptor,
                        access,
                        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                        None,
                        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                    )
                }
                .map_err(|error| {
                    let error = crate::metadata_windows_error(error);
                    // NTFS can reject a retired file ID as an invalid parameter.
                    // This descriptor and volume handle are fixed for the lookup.
                    if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER.0 as i32) {
                        io::Error::new(io::ErrorKind::NotFound, error)
                    } else {
                        error
                    }
                })
            };
            let handle = match open(FILE_READ_ATTRIBUTES.0) {
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => open(0)?,
                result => result?,
            };
            let file = unsafe { File::from_raw_handle(handle.0) };
            let identity = crate::identity(&file)?;
            if identity.volume != self.volume.serial || identity.object != id {
                return Err(invalid("NTFS path hint identity changed"));
            }
            if single_file {
                let mut info = BY_HANDLE_FILE_INFORMATION::default();
                unsafe { GetFileInformationByHandle(handle, &mut info) }
                    .map_err(crate::metadata_windows_error)?;
                if info.nNumberOfLinks != 1
                    || info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT).0 != 0
                {
                    return Err(io::Error::new(io::ErrorKind::Unsupported, "NTFS file hint is ambiguous"));
                }
            }
            let mut path_buf = [0u16; 512];
            let first =
                unsafe { GetFinalPathNameByHandleW(handle, &mut path_buf, VOLUME_NAME_NONE) }
                    as usize;
            let relative = if first == 0 {
                return Err(io::Error::last_os_error());
            } else if first < path_buf.len() {
                path16(&path_buf[..first])
            } else {
                if first >= 32_768 {
                    return Err(invalid("NTFS path hint exceeds the Windows path limit"));
                }
                let mut long = vec![0u16; first + 1];
                let read = unsafe { GetFinalPathNameByHandleW(handle, &mut long, VOLUME_NAME_NONE) }
                    as usize;
                if read == 0 {
                    return Err(io::Error::last_os_error());
                }
                if read >= long.len() {
                    return Err(invalid("NTFS path hint changed during resolution"));
                }
                path16(&long[..read])
            };
            let mut parts = relative.components();
            if parts.next() != Some(Component::RootDir) {
                return Err(invalid("NTFS path hint is not volume-relative"));
            }
            let mut path = self.volume.mount.clone();
            for part in parts {
                let Component::Normal(name) = part else {
                    return Err(invalid("NTFS path hint contains a non-component"));
                };
                path.push(name);
            }
            let current = crate::locate(&path)?;
            if current.id != identity {
                return Err(invalid("NTFS path changed after resolution"));
            }
            Ok(path)
        }
    }

    fn query_journal(file: &File) -> io::Result<Journal> {
        query_journal_with_capacity(file).map(|(journal, _)| journal)
    }

    fn query_journal_with_capacity(file: &File) -> io::Result<(Journal, u64)> {
        let mut out = [0u8; 128];
        let bytes = control(file, QUERY_USN_JOURNAL, &[], &mut out)?;
        Ok((parse_journal(bytes)?, u64_at(bytes, 40)))
    }

    fn control<'a>(
        file: &File,
        code: u32,
        input: &[u8],
        out: &'a mut [u8],
    ) -> io::Result<&'a [u8]> {
        let mut size = 0;
        let ok = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                code,
                input.as_ptr(),
                input.len() as u32,
                out.as_mut_ptr(),
                out.len() as u32,
                &mut size,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        out.get(..size as usize)
            .ok_or_else(|| invalid("Native NTFS response exceeds its buffer"))
    }
}
#[cfg(windows)]
pub use native::{Reader, UnprivilegedJournal, supports_parallel_copy, volume};
#[cfg(test)]
mod tests {
    use super::*;
    fn record(name: &str) -> Vec<u8> {
        let name = name
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        let length = (60 + name.len() + 7) / 8 * 8;
        let mut b = vec![0u8; length];
        b[..4].copy_from_slice(&(length as u32).to_le_bytes());
        b[4..6].copy_from_slice(&2u16.to_le_bytes());
        b[8..16].copy_from_slice(&99u64.to_le_bytes());
        b[16..24].copy_from_slice(&5u64.to_le_bytes());
        b[24..32].copy_from_slice(&100i64.to_le_bytes());
        b[56..58].copy_from_slice(&(name.len() as u16).to_le_bytes());
        b[58..60].copy_from_slice(&60u16.to_le_bytes());
        b[60..60 + name.len()].copy_from_slice(&name);
        b
    }
    #[test]
    fn bounded_records_preserve_unicode_and_full_identity() {
        let mut b = 101u64.to_le_bytes().to_vec();
        b.extend(record("中文😀.txt"));
        let x = parse_batch(&b).unwrap();
        assert_eq!(x.next, 101);
        assert_eq!(x.records[0].file, 99);
        assert_eq!(x.records[0].parent, 5);
        assert_eq!(x.records[0].name.to_string_lossy(), "中文😀.txt");
    }
    #[test]
    fn malformed_record_and_path_component_are_rejected_without_partial_batch() {
        for name in ["a\\b", "a/b", "a:b"] {
            let mut b = 1u64.to_le_bytes().to_vec();
            b.extend(record(name));
            assert!(parse_batch(&b).is_err());
        }
        let mut b = 1u64.to_le_bytes().to_vec();
        b.extend(record("a"));
        b[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_batch(&b).is_err());
        assert!(parse_batch(&b[..7]).is_err());
    }
    #[test]
    fn unknown_version_requires_enumeration_and_does_not_skip_records() {
        let mut b = 1u64.to_le_bytes().to_vec();
        b.extend(record("first"));
        let mut unknown = record("next");
        unknown[4..6].copy_from_slice(&4u16.to_le_bytes());
        b.extend(unknown);
        assert!(
            parse_batch(&b)
                .unwrap_err()
                .to_string()
                .contains("unsupported")
        );
    }
    #[test]
    fn journal_ranges_reject_invalid_bounds() {
        let mut b = vec![0; 56];
        b[..8].copy_from_slice(&7u64.to_le_bytes());
        b[8..16].copy_from_slice(&100i64.to_le_bytes());
        b[16..24].copy_from_slice(&200i64.to_le_bytes());
        b[24..32].copy_from_slice(&150i64.to_le_bytes());
        assert_eq!(parse_journal(&b).unwrap().lowest_valid, 150);
        b[16..24].copy_from_slice(&99i64.to_le_bytes());
        assert!(parse_journal(&b).is_err());
    }

    #[test]
    fn identity_records_have_no_filename_and_keep_both_full_references() {
        let file = 0x00e1_0000_0012_3456u64;
        let parent = 0x0032_0000_0000_0005u64;
        let mut page = vec![0u8; 88];
        page[..8].copy_from_slice(&200i64.to_le_bytes());
        let record = &mut page[8..];
        record[..4].copy_from_slice(&80u32.to_le_bytes());
        record[4..6].copy_from_slice(&3u16.to_le_bytes());
        record[8..16].copy_from_slice(&file.to_le_bytes());
        record[24..32].copy_from_slice(&parent.to_le_bytes());
        record[40..48].copy_from_slice(&100i64.to_le_bytes());
        record[56..60].copy_from_slice(&0x2000u32.to_le_bytes());
        record[68..72].copy_from_slice(&0x10u32.to_le_bytes());
        record[74..76].copy_from_slice(&76u16.to_le_bytes());
        let parsed = parse_id_batch(&page).unwrap();
        assert_eq!(parsed.next, 200);
        assert_eq!(
            parsed.records,
            [IdChange {
                file,
                parent,
                usn: 100,
                reason: 0x2000,
                attributes: 0x10
            }]
        );
        assert!(parse_id_batch(&page[..87]).is_err());
        page[8 + 24 + 8] = 1;
        assert!(parse_id_batch(&page).is_err());
        page[8 + 24 + 8] = 0;
        page[8 + 72] = 2;
        assert!(parse_id_batch(&page).is_err());
    }
}
