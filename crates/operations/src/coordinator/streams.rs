//! Preserve and verify NTFS named data streams alongside the file's main contents.
use super::*;
use std::{ffi::OsString, os::windows::{ffi::OsStringExt, io::AsRawHandle}};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct StreamStamp {
    // NTFS names are raw UTF-16, including the leading colon and the :$DATA suffix.
    pub name: Vec<u16>,
    pub size: u64,
    pub digest: [u8; 32],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandleEx(handle: *mut std::ffi::c_void, kind: u32, info: *mut std::ffi::c_void, size: u32) -> i32;
    fn GetVolumeInformationByHandleW(handle: *mut std::ffi::c_void, name: *mut u16, name_size: u32,
        serial: *mut u32, component: *mut u32, flags: *mut u32, fs: *mut u16, fs_size: u32) -> i32;
}

pub(super) fn supported(file: &File) -> io::Result<bool> {
    let mut flags = 0;
    let good = unsafe { GetVolumeInformationByHandleW(file.as_raw_handle(), std::ptr::null_mut(), 0,
        std::ptr::null_mut(), std::ptr::null_mut(), &mut flags, std::ptr::null_mut(), 0) };
    if good == 0 { return Err(io::Error::last_os_error()); }
    Ok(flags & 0x0004_0000 != 0) // FILE_NAMED_STREAMS
}

pub(super) fn directory_lease(path: &Path) -> io::Result<File> {
    fs::OpenOptions::new().access_mode(0x80).share_mode(3)
        .custom_flags(0x0200_0000 | 0x0020_0000).open(path)
}

pub(super) fn list(file: &File) -> io::Result<Vec<(Vec<u16>, u64)>> {
    let mut stack = [0u64; 128];
    let mut large = Vec::<u64>::new();
    let bytes = loop {
        let buffer = if large.is_empty() { &mut stack[..] } else { large.as_mut_slice() };
        let bytes = std::mem::size_of_val(buffer);
        let good = unsafe {
            GetFileInformationByHandleEx(file.as_raw_handle(), 7, buffer.as_mut_ptr().cast(), bytes as u32)
        };
        if good != 0 {
            break unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), bytes) };
        }
        let failure = io::Error::last_os_error();
        match failure.raw_os_error() {
            Some(38) => return Ok(Vec::new()),
            Some(1 | 50 | 87) if !supported(file)? => return Ok(Vec::new()),
            Some(111 | 122 | 234) if bytes < 128 * 1024 => large.resize(bytes / 2, 0),
            _ => return Err(failure),
        }
    };
    const UNNAMED: &[u16] = &[58, 58, 36, 68, 65, 84, 65];
    let mut result = Vec::new();
    let mut remaining = bytes;
    loop {
        let malformed = || error("Invalid file stream information");
        let header = remaining.get(..24).ok_or_else(malformed)?;
        let next = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
        let len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
        let size = i64::from_le_bytes(header[8..16].try_into().unwrap());
        if len % 2 != 0 || len > 592 || size < 0 { return Err(malformed()); }
        let name = remaining.get(24..24 + len).ok_or_else(malformed)?.chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect::<Vec<_>>();
        if name != UNNAMED {
            let suffix = &UNNAMED[1..];
            if name.len() <= 1 + suffix.len() || name.first() != Some(&58)
                || !name.ends_with(suffix)
                || name[1..name.len() - suffix.len()].iter().any(|c| matches!(*c, 0 | 47 | 58 | 92))
            { return Err(malformed()); }
            result.push((name, size as u64));
        }
        if next == 0 { break; }
        if next < 24 + len || next % 8 != 0 { return Err(malformed()); }
        remaining = remaining.get(next..).ok_or_else(malformed)?;
    }
    result.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(result)
}

fn stream_path(path: &Path, name: &[u16]) -> PathBuf {
    let mut raw: OsString = path.as_os_str().into();
    raw.push(OsString::from_wide(name));
    raw.into()
}

pub(super) fn open(path: &Path, name: &[u16], id: FileId) -> io::Result<File> {
    let file = fs::OpenOptions::new().read(true).share_mode(5).custom_flags(0x0020_0000)
        .open(stream_path(path, name))?;
    if platform::identity(&file)? != id || reparse(&file.metadata()?) {
        return Err(error("File changed while opening a named stream"));
    }
    Ok(file)
}

pub(super) fn stamp(file: &File, located: &LocatedFile, cancel: &Cancel, buffer: &mut Vec<u8>)
    -> io::Result<Vec<StreamStamp>>
{
    let before = list(file)?;
    let mut stamps = Vec::with_capacity(before.len());
    for (name, size) in &before {
        let mut input = open(&located.path, name, located.id)?;
        let digest = fingerprint(&mut input, cancel, buffer)?;
        if input.metadata()?.len() != *size { return Err(error("File stream changed while reading")); }
        stamps.push(StreamStamp { name: name.clone(), size: *size, digest });
    }
    if !before.is_empty() && before != list(file)? {
        return Err(error("File streams changed while reading"));
    }
    Ok(stamps)
}

pub(super) fn stage(
    source: &Path, target: &Path, stamp: &Stamp, target_id: FileId, cancel: &Cancel, buffer: &mut [u8],
    mut advance: impl FnMut(u64),
) -> io::Result<()> {
    for stream in &stamp.streams {
        check(cancel)?;
        let mut input = open(source, &stream.name, stamp.file.id)?;
        let mut output = platform::staging(&stream_path(target, &stream.name))?;
        if platform::identity(&output)? != target_id {
            return Err(error("Staged file changed while opening a named stream"));
        }
        let mut hasher = Sha256::new();
        let mut copied = 0u64;
        loop {
            check(cancel)?;
            let n = input.read(buffer)?;
            if n == 0 { break; }
            copied += n as u64;
            if copied > stream.size { return Err(error("File stream grew during copy")); }
            output.write_all(&buffer[..n])?;
            hasher.update(&buffer[..n]);
            advance(n as u64);
        }
        if copied != stream.size || <[u8; 32]>::from(hasher.finalize()) != stream.digest {
            return Err(error("File stream changed during copy"));
        }
        output.sync_all()?;
    }
    Ok(())
}
