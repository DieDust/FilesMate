//! Windows virtual attachment drops (FileGroupDescriptor and indexed FileContents).
use std::{
    collections::HashSet,
    fs::OpenOptions,
    io::Write,
    mem::size_of,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr, slice,
};
use windows::{
    Win32::{
        Foundation::{HGLOBAL, S_FALSE, S_OK},
        Globalization::{CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar},
        Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY,
        System::{
            Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGM_SHARE_EXCLUSIVE,
                STGM_WRITE, TYMED_HGLOBAL, TYMED_ISTORAGE, TYMED_ISTREAM, StructuredStorage::StgCreateDocfile},
            DataExchange::RegisterClipboardFormatW,
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
            Ole::ReleaseStgMedium,
        },
        UI::Shell::{CFSTR_FILECONTENTS, CFSTR_FILEDESCRIPTORA, CFSTR_FILEDESCRIPTORW,
            FD_ATTRIBUTES, FD_FILESIZE, FILEDESCRIPTORA, FILEDESCRIPTORW},
    },
    core::PCWSTR,
};

const MAX_ATTACHMENTS: usize = 1024;
const MAX_DESCRIPTOR_BYTES: usize = 4 + MAX_ATTACHMENTS * size_of::<FILEDESCRIPTORW>();

struct Medium(STGMEDIUM);

impl Drop for Medium {
    fn drop(&mut self) { unsafe { ReleaseStgMedium(&mut self.0) }; }
}

struct Locked(HGLOBAL);

impl Drop for Locked {
    fn drop(&mut self) { let _ = unsafe { GlobalUnlock(self.0) }; }
}

fn global_bytes<T>(
    medium: &Medium, limit: usize, read: impl FnOnce(&[u8]) -> Result<T, String>,
) -> Result<T, String> {
    if medium.0.tymed != TYMED_HGLOBAL.0 as u32 {
        return Err("Attachment data used an unexpected storage type".into());
    }
    let handle = unsafe { medium.0.u.hGlobal };
    if handle.is_invalid() || unsafe { GlobalSize(handle) } > limit {
        return Err("Attachment data is invalid or too large".into());
    }
    let pointer = unsafe { GlobalLock(handle) };
    if pointer.is_null() {
        if unsafe { GlobalSize(handle) } == 0 { return read(&[]); }
        return Err("Attachment memory could not be opened".into());
    }
    let _locked = Locked(handle);
    let bytes = unsafe { GlobalSize(handle) };
    if bytes > limit || bytes > isize::MAX as usize {
        return Err("Attachment data is too large".into());
    }
    read(unsafe { slice::from_raw_parts(pointer.cast::<u8>(), bytes) })
}

fn format(name: PCWSTR, index: i32, storage: u32) -> Option<FORMATETC> {
    let value = unsafe { RegisterClipboardFormatW(name) };
    (value != 0).then_some(FORMATETC {
        cfFormat: value as u16,
        ptd: ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: index,
        tymed: storage,
    })
}

pub(super) fn offered(source: &IDataObject) -> bool {
    [CFSTR_FILEDESCRIPTORW, CFSTR_FILEDESCRIPTORA].into_iter().any(|name| {
        format(name, -1, TYMED_HGLOBAL.0 as u32)
            .is_some_and(|format| unsafe { source.QueryGetData(&format) } == S_OK)
    })
}

struct Descriptor {
    name: String,
    size: Option<u64>,
}

fn descriptors(source: &IDataObject) -> Result<Vec<Descriptor>, String> {
    for (name, unicode) in [(CFSTR_FILEDESCRIPTORW, true), (CFSTR_FILEDESCRIPTORA, false)] {
        let Some(format) = format(name, -1, TYMED_HGLOBAL.0 as u32) else { continue; };
        if let Ok(data) = unsafe { source.GetData(&format) } {
            return global_bytes(&Medium(data), MAX_DESCRIPTOR_BYTES, |bytes| parse_descriptors(bytes, unicode));
        }
    }
    Err("The mail app did not provide its attachment names".into())
}

fn parse_descriptors(bytes: &[u8], unicode: bool) -> Result<Vec<Descriptor>, String> {
    let count = u32::from_le_bytes(bytes.get(..4)
        .ok_or("Invalid attachment list")?.try_into().unwrap()) as usize;
    let stride = if unicode { size_of::<FILEDESCRIPTORW>() } else { size_of::<FILEDESCRIPTORA>() };
    if count == 0 || count > MAX_ATTACHMENTS || bytes.len() < 4 + stride * count {
        return Err("Invalid attachment list or file count".into());
    }
    let mut names = HashSet::new();
    bytes[4..4 + count * stride].chunks_exact(stride).map(|bytes| {
        let (name, flags, attributes, high, low) = if unicode {
            let descriptor = unsafe { ptr::read_unaligned(bytes.as_ptr().cast::<FILEDESCRIPTORW>()) };
            let filename = descriptor.cFileName;
            let end = filename.iter().position(|c| *c == 0).ok_or("Invalid attachment filename")?;
            (String::from_utf16(&filename[..end]).map_err(|e| e.to_string())?,
                descriptor.dwFlags, descriptor.dwFileAttributes, descriptor.nFileSizeHigh, descriptor.nFileSizeLow)
        } else {
            let descriptor = unsafe { ptr::read_unaligned(bytes.as_ptr().cast::<FILEDESCRIPTORA>()) };
            let end = descriptor.cFileName.iter().position(|c| *c == 0).ok_or("Invalid attachment filename")?;
            let input: Vec<u8> = descriptor.cFileName[..end].iter().map(|c| *c as u8).collect();
            let mut output = [0_u16; 260];
            let written = unsafe { MultiByteToWideChar(CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), &input, Some(&mut output)) };
            if written <= 0 { return Err("Invalid attachment filename".into()); }
            (String::from_utf16(&output[..written as usize]).map_err(|e| e.to_string())?,
                descriptor.dwFlags, descriptor.dwFileAttributes, descriptor.nFileSizeHigh, descriptor.nFileSizeLow)
        };
        if flags & FD_ATTRIBUTES.0 as u32 != 0 && attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
            return Err("The drag source provided a virtual folder rather than a file".into());
        }
        if !valid_name(&name) { return Err("Invalid attachment filename".into()); }
        let name = unique_name(name, &mut names)?;
        let size = (flags & FD_FILESIZE.0 as u32 != 0).then_some((u64::from(high) << 32) | u64::from(low));
        Ok(Descriptor { name, size })
    }).collect()
}

fn valid_name(name: &str) -> bool {
    let device = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let reserved = matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ["COM", "LPT"].iter().any(|prefix| device.strip_prefix(prefix).is_some_and(|number|
            matches!(number, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")));
    !name.is_empty() && !name.ends_with(['.', ' ']) && !reserved
        && name.encode_utf16().count() <= 255
        && !name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*'))
}

fn unique_name(name: String, names: &mut HashSet<String>) -> Result<String, String> {
    if names.insert(name.to_lowercase()) { return Ok(name); }
    let path = Path::new(&name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(&name);
    let extension = path.extension().and_then(|s| s.to_str()).map_or(String::new(), |s| format!(".{s}"));
    for index in 2..=MAX_ATTACHMENTS {
        let suffix = format!(" ({index}){extension}");
        let max = 255usize.saturating_sub(suffix.encode_utf16().count());
        let mut fitting = String::new();
        for character in stem.chars() {
            if fitting.encode_utf16().count() + character.len_utf16() > max { break; }
            fitting.push(character);
        }
        let candidate = fitting + &suffix;
        if valid_name(&candidate) && names.insert(candidate.to_lowercase()) { return Ok(candidate); }
    }
    Err("There are too many attachments with the same name".into())
}

pub(super) fn materialize(source: &IDataObject, staging: &Path) -> Result<Vec<PathBuf>, String> {
    let descriptors = descriptors(source)?;
    descriptors.into_iter().enumerate().map(|(index, descriptor)| {
        let name = descriptor.name;
        let path = staging.join(&name);
        write_attachment(source, index as i32, descriptor.size, &path)
            .map_err(|error| format!("{name}: {error}"))?;
        Ok(path)
    }).collect()
}

fn write_attachment(source: &IDataObject, index: i32, size: Option<u64>, path: &Path) -> Result<(), String> {
    let medium = [
        TYMED_ISTREAM.0 | TYMED_HGLOBAL.0 | TYMED_ISTORAGE.0,
        TYMED_ISTREAM.0,
        TYMED_HGLOBAL.0,
        TYMED_ISTORAGE.0,
    ].into_iter().find_map(|storage| {
        let format = format(CFSTR_FILECONTENTS, index, storage as u32)?;
        unsafe { source.GetData(&format).ok() }.map(Medium)
    }).ok_or("The mail app did not release the attachment contents")?;
    if medium.0.tymed == TYMED_ISTORAGE.0 as u32 {
        let source = unsafe { &medium.0.u.pstg }.as_ref().ok_or("Invalid attachment storage")?;
        let wide: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        return unsafe {
            StgCreateDocfile(PCWSTR(wide.as_ptr()), STGM_WRITE | STGM_SHARE_EXCLUSIVE, None)
                .and_then(|destination| source.CopyTo(None, None, &destination).and_then(|()| destination.Commit(0)))
        }.map_err(|error| error.to_string());
    }
    let mut output = OpenOptions::new().write(true).create_new(true).open(path)
        .map_err(|error| error.to_string())?;
    if medium.0.tymed == TYMED_ISTREAM.0 as u32 {
        let stream = unsafe { &medium.0.u.pstm }.as_ref().ok_or("Invalid attachment stream")?;
        let mut bytes = vec![0_u8; 128 * 1024];
        let mut written = 0_u64;
        loop {
            let mut count = 0;
            let status = unsafe { stream.Read(bytes.as_mut_ptr().cast(), bytes.len() as u32, Some(&mut count)) };
            status.ok().map_err(|error| error.to_string())?;
            let chunk = bytes.get(..count as usize).ok_or("Invalid attachment stream size")?;
            written = written.checked_add(u64::from(count)).ok_or("Attachment size overflow")?;
            if size.is_some_and(|size| written > size) { return Err("Attachment exceeded its reported size".into()); }
            output.write_all(chunk).map_err(|error| error.to_string())?;
            if count == 0 || status == S_FALSE { break; }
        }
        if size.is_some_and(|size| size != written) { return Err("The attachment ended before all data was available".into()); }
    } else {
        global_bytes(&medium, isize::MAX as usize, |bytes| {
            let count = usize::try_from(size.unwrap_or(bytes.len() as u64)).map_err(|error| error.to_string())?;
            let content = bytes.get(..count).ok_or("The attachment ended before all data was available")?;
            output.write_all(content).map_err(|error| error.to_string())
        })?;
    }
    output.sync_all().map_err(|error| error.to_string())
}
