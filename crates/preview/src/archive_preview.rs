//! Bounded archive member listing in the preview worker using the Windows system decoder.
use crate::{catalog::{Catalog, Entry, ROW_LIMIT}, decoder};
use fm_contracts::{Cancel, LocatedFile};
use libloading::os::windows::{Library, LOAD_LIBRARY_SEARCH_SYSTEM32};
use serde::{Deserialize, Serialize};
use std::{
    ffi::c_void, fs::File, io::{self, Read, Seek, SeekFrom, Write}, path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(crate) fn supported(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    [".tar", ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tgz", ".tbz", ".tbz2",
        ".txz", ".tzst", ".7z", ".rar"].iter().any(|suffix| name.ends_with(suffix))
}

const WIRE_LIMIT: u64 = 256 * 1024;
const READ_LIMIT: u64 = 32 * 1024 * 1024;
const NAME_LIMIT: usize = 512;
const EOF: i32 = 1;
const FATAL: i32 = -30;

#[derive(Serialize, Deserialize)]
struct Request { schema: u32, nonce: u128, file: LocatedFile }
#[derive(Serialize, Deserialize)]
struct Response { schema: u32, nonce: u128, result: Result<Catalog, String> }

pub(crate) fn read(file: &LocatedFile, cancel: &Cancel, observe: &mut impl FnMut(decoder::Metrics)) -> io::Result<Catalog> {
    let request = Request {
        schema: 5,
        nonce: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos(),
        file: file.clone(),
    };
    let (wire, _) = decoder::exchange(serde_json::to_vec(&request).map_err(io::Error::other)?,
        WIRE_LIMIT, false, "Windows archive catalog", cancel, observe)?;
    if wire.len() as u64 > WIRE_LIMIT {
        return Err(io::Error::other("Archive preview response exceeds budget"));
    }
    let response: Response = serde_json::from_slice(&wire).map_err(io::Error::other)?;
    if response.schema != request.schema || response.nonce != request.nonce {
        return Err(io::Error::other("Archive preview response does not match its request"));
    }
    let catalog = response.result.map_err(io::Error::other)?;
    if !catalog.archive || catalog.entries.len() > ROW_LIMIT
        || catalog.total < catalog.entries.len()
        || catalog.entries.iter().any(|entry| entry.name.len() > NAME_LIMIT * 3) {
        return Err(io::Error::other("Invalid archive preview catalog"));
    }
    Ok(catalog)
}

pub(crate) fn worker(bytes: &[u8]) -> i32 {
    let Ok(request) = serde_json::from_slice::<Request>(bytes) else { return 2 };
    if request.schema != 5 || !supported(&request.file.path) { return 2; }
    let result = inspect(&request.file).map_err(|error| error.to_string());
    let response = Response { schema: request.schema, nonce: request.nonce, result };
    let Ok(wire) = serde_json::to_vec(&response) else { return 3 };
    if wire.len() as u64 > WIRE_LIMIT { return 3; }
    if io::stdout().write_all(&wire).is_err() { return 4; }
    0
}

type Archive = *mut c_void;
type Member = *mut c_void;
type ArchiveCall = unsafe extern "C" fn(Archive) -> i32;
type ReadCallback = unsafe extern "C" fn(Archive, *mut c_void, *mut *const c_void) -> isize;
type SeekCallback = unsafe extern "C" fn(Archive, *mut c_void, i64, i32) -> i64;
type SkipCallback = unsafe extern "C" fn(Archive, *mut c_void, i64) -> i64;
type Open = unsafe extern "C" fn(
    Archive, *mut c_void, Option<unsafe extern "C" fn(Archive, *mut c_void) -> i32>,
    Option<ReadCallback>, Option<SkipCallback>, Option<unsafe extern "C" fn(Archive, *mut c_void) -> i32>,
) -> i32;

struct Input {
    file: File,
    buffer: [u8; 32 * 1024],
    remaining: u64,
    deadline: Instant,
    limited: bool,
}
impl Input {
    fn within_budget(&mut self) -> bool {
        if self.remaining > 0 && Instant::now() < self.deadline { return true; }
        self.limited = true;
        false
    }
}
unsafe extern "C" fn next_bytes(_: Archive, input: *mut c_void, data: *mut *const c_void) -> isize {
    let input = unsafe { &mut *input.cast::<Input>() };
    if !input.within_budget() { return -1; }
    let capacity = input.buffer.len().min(input.remaining as usize);
    match input.file.read(&mut input.buffer[..capacity]) {
        Ok(length) => {
            input.remaining -= length as u64;
            unsafe { *data = input.buffer.as_ptr().cast() };
            length as isize
        }
        Err(_) => -1,
    }
}
unsafe extern "C" fn seek(_: Archive, input: *mut c_void, offset: i64, origin: i32) -> i64 {
    let input = unsafe { &mut *input.cast::<Input>() };
    if !input.within_budget() { return FATAL.into(); }
    let from = match origin {
        0 if offset >= 0 => SeekFrom::Start(offset as u64),
        1 => SeekFrom::Current(offset),
        2 => SeekFrom::End(offset),
        _ => return FATAL.into(),
    };
    input.file.seek(from).ok().and_then(|position| i64::try_from(position).ok())
        .unwrap_or(FATAL.into())
}

struct Reader { archive: Archive, free: ArchiveCall }
impl Drop for Reader {
    fn drop(&mut self) { unsafe { (self.free)(self.archive) }; }
}

fn inspect(file: &LocatedFile) -> io::Result<Catalog> {
    let lease = fm_platform_windows::source_lease(&file.path, false)?;
    if fm_platform_windows::identity(&lease)? != file.id {
        return Err(io::Error::other("Archive identity changed"));
    }
    let size = lease.metadata()?.len();
    let mut input = Input { file: lease, buffer: [0; 32 * 1024], remaining: READ_LIMIT,
        deadline: Instant::now() + Duration::from_millis(2200), limited: false };
    // The DLL stays loaded until Reader has closed. Every callback borrows the
    // same verified file handle and is synchronous with the native read.
    let library = unsafe { Library::load_with_flags("archiveint.dll", LOAD_LIBRARY_SEARCH_SYSTEM32) }
        .map_err(|_| io::Error::other("The Windows archive reader is unavailable"))?;
    unsafe { inspect_native(&library, &mut input, size) }
}

unsafe fn inspect_native(library: &Library, input: &mut Input, size: u64) -> io::Result<Catalog> {
    let unavailable = |_| io::Error::other("The Windows archive reader is unavailable");
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "Unable to read archive members");
    unsafe {
        let new = library.get::<unsafe extern "C" fn() -> Archive>(b"archive_read_new\0").map_err(unavailable)?;
        let free = *library.get::<ArchiveCall>(b"archive_read_free\0").map_err(unavailable)?;
        let archive = new();
        if archive.is_null() { return Err(io::Error::other("Unable to allocate archive reader")); }
        let _reader = Reader { archive, free };
        // Explicit built-in formats and filters keep the worker on local data.
        for symbol in [b"archive_read_support_format_tar\0".as_slice(), b"archive_read_support_format_7zip\0",
            b"archive_read_support_format_rar\0", b"archive_read_support_format_rar5\0",
            b"archive_read_support_filter_gzip\0", b"archive_read_support_filter_bzip2\0",
            b"archive_read_support_filter_xz\0", b"archive_read_support_filter_zstd\0"] {
            let enable = library.get::<ArchiveCall>(symbol).map_err(unavailable)?;
            if enable(archive) != 0 { return Err(invalid()); }
        }
        let set_seek = library.get::<unsafe extern "C" fn(Archive, Option<SeekCallback>) -> i32>(
            b"archive_read_set_seek_callback\0").map_err(unavailable)?;
        let open = library.get::<Open>(b"archive_read_open2\0").map_err(unavailable)?;
        if set_seek(archive, Some(seek)) != 0
            || open(archive, (input as *mut Input).cast(), None, Some(next_bytes), None, None) != 0 {
            return Err(invalid());
        }
        let next = library.get::<unsafe extern "C" fn(Archive, *mut Member) -> i32>(
            b"archive_read_next_header\0").map_err(unavailable)?;
        let pathname = library.get::<unsafe extern "C" fn(Member) -> *const u16>(
            b"archive_entry_pathname_w\0").map_err(unavailable)?;
        let filetype = library.get::<unsafe extern "C" fn(Member) -> u32>(
            b"archive_entry_filetype\0").map_err(unavailable)?;
        let member_size = library.get::<unsafe extern "C" fn(Member) -> i64>(
            b"archive_entry_size\0").map_err(unavailable)?;
        let size_known = library.get::<unsafe extern "C" fn(Member) -> i32>(
            b"archive_entry_size_is_set\0").map_err(unavailable)?;
        let mut entries = Vec::new();
        let truncated = loop {
            let mut member = std::ptr::null_mut();
            let status = next(archive, &mut member);
            if status == EOF { break false; }
            if input.limited && !entries.is_empty() { break true; }
            if status != 0 || member.is_null() { return Err(invalid()); }
            if entries.len() == ROW_LIMIT { break true; }
            let path = pathname(member);
            if path.is_null() { return Err(invalid()); }
            let len = (0..NAME_LIMIT).find(|&i| *path.add(i) == 0).unwrap_or(NAME_LIMIT);
            let name = String::from_utf16_lossy(std::slice::from_raw_parts(path, len))
                .chars().map(|ch| if ch.is_control() { '\u{fffd}' } else { ch }).collect();
            let is_dir = filetype(member) == 0o040000;
            let size = (!is_dir && size_known(member) != 0).then(|| member_size(member))
                .and_then(|value| u64::try_from(value).ok());
            entries.push(Entry { name, is_dir, size, kind: if is_dir { "Directory" } else { "File" }.into() });
        };
        Ok(Catalog { total: entries.len() + usize::from(truncated), entries, truncated,
            issues: 0, diagnostics: Vec::new(), archive: true, source_bytes: Some(size) })
    }
}
