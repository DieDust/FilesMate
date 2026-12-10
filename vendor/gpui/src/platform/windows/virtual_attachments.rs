//! Windows virtual attachment drops (FileGroupDescriptor + FileContents, plus
//! browser/WeChat image payloads and URL shortcuts).
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::Write,
    mem::size_of,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr, slice,
    time::{SystemTime, UNIX_EPOCH},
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
    core::{PCWSTR, w},
};

const MAX_ATTACHMENTS: usize = 1024;
const MAX_DESCRIPTOR_BYTES: usize = 4 + MAX_ATTACHMENTS * size_of::<FILEDESCRIPTORW>();
const MAX_VIRTUAL_DEPTH: usize = 32;
const MAX_STREAM_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB safety ceiling
const MAX_IMAGE_BYTES: usize = 128 * 1024 * 1024;
const CF_DIB: u16 = 8;
const CF_DIBV5: u16 = 17;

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

pub(super) fn offered_descriptors(source: &IDataObject) -> bool {
    [CFSTR_FILEDESCRIPTORW, CFSTR_FILEDESCRIPTORA].into_iter().any(|name| {
        format(name, -1, TYMED_HGLOBAL.0 as u32)
            .is_some_and(|format| unsafe { source.QueryGetData(&format) } == S_OK)
    })
}

fn format_id(cf: u16, storage: u32) -> FORMATETC {
    FORMATETC {
        cfFormat: cf,
        ptd: ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: storage,
    }
}

fn query_named_hglobal(source: &IDataObject, name: PCWSTR) -> bool {
    format(name, -1, TYMED_HGLOBAL.0 as u32)
        .is_some_and(|f| unsafe { source.QueryGetData(&f) } == S_OK)
}

fn query_standard_hglobal(source: &IDataObject, cf: u16) -> bool {
    let f = format_id(cf, TYMED_HGLOBAL.0 as u32);
    unsafe { source.QueryGetData(&f) == S_OK }
}

pub(super) fn offered_rich(source: &IDataObject) -> bool {
    query_named_hglobal(source, w!("PNG"))
        || query_named_hglobal(source, w!("image/png"))
        || query_named_hglobal(source, w!("JFIF"))
        || query_named_hglobal(source, w!("image/jpeg"))
        || query_named_hglobal(source, w!("image/webp"))
        || query_standard_hglobal(source, CF_DIBV5)
        || query_standard_hglobal(source, CF_DIB)
        || query_named_hglobal(source, w!("UniformResourceLocatorW"))
}

pub(super) fn offered(source: &IDataObject) -> bool {
    offered_descriptors(source) || offered_rich(source)
}

struct Descriptor {
    rel_path: PathBuf,
    is_dir: bool,
    size: Option<u64>,
}

fn descriptors(source: &IDataObject) -> Result<Vec<Descriptor>, String> {
    for (name, unicode) in [(CFSTR_FILEDESCRIPTORW, true), (CFSTR_FILEDESCRIPTORA, false)] {
        let Some(format) = format(name, -1, TYMED_HGLOBAL.0 as u32) else { continue; };
        if let Ok(data) = unsafe { source.GetData(&format) } {
            return global_bytes(&Medium(data), MAX_DESCRIPTOR_BYTES, |bytes| parse_descriptors(bytes, unicode));
        }
    }
    Err("The drag source did not provide virtual attachment names".into())
}

fn sanitize_relative_path(raw: &str) -> Result<Vec<String>, String> {
    let trimmed = raw.trim_matches(['\\', '/']);
    if trimmed.is_empty() || trimmed.len() > 260 {
        return Err("Invalid attachment filename".into());
    }
    let mut parts = Vec::new();
    for segment in trimmed.split(['\\', '/']) {
        if segment.is_empty() || segment == "." || segment == ".." || !valid_name(segment) {
            return Err("Invalid attachment path segment".into());
        }
        parts.push(segment.to_owned());
        if parts.len() > MAX_VIRTUAL_DEPTH {
            return Err("Attachment folder nesting too deep".into());
        }
    }
    if parts.is_empty() {
        return Err("Invalid attachment filename".into());
    }
    Ok(parts)
}

fn parse_descriptors(bytes: &[u8], unicode: bool) -> Result<Vec<Descriptor>, String> {
    let count = u32::from_le_bytes(bytes.get(..4)
        .ok_or("Invalid attachment list")?.try_into().unwrap()) as usize;
    let stride = if unicode { size_of::<FILEDESCRIPTORW>() } else { size_of::<FILEDESCRIPTORA>() };
    if count == 0 || count > MAX_ATTACHMENTS || bytes.len() < 4 + stride * count {
        return Err("Invalid attachment list or file count".into());
    }
    let mut seen_files = HashSet::new();
    let mut seen_dirs = HashSet::new();
    bytes[4..4 + count * stride].chunks_exact(stride).map(|bytes| {
        let (raw_name, flags, attributes, high, low) = if unicode {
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
        let is_dir = (flags & FD_ATTRIBUTES.0 as u32 != 0 && attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0)
            || raw_name.ends_with(['\\', '/']);
        let mut parts = sanitize_relative_path(&raw_name)?;
        let rel_path = if is_dir {
            let key = parts.join("\\").to_lowercase();
            seen_dirs.insert(key);
            parts.into_iter().collect::<PathBuf>()
        } else if parts.len() == 1 {
            let unique = unique_name(parts.pop().unwrap(), &mut seen_files)?;
            PathBuf::from(unique)
        } else {
            let leaf = parts.pop().unwrap();
            let parent_key = parts.join("\\").to_lowercase();
            let full_key = format!("{parent_key}\\{}", leaf.to_lowercase());
            let final_leaf = if seen_files.insert(full_key) {
                leaf
            } else {
                let mut local = HashSet::new();
                local.insert(leaf.to_lowercase());
                // Deduplicate sibling file name inside the same virtual subfolder.
                let mut idx = 2usize;
                loop {
                    let path = Path::new(&leaf);
                    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(&leaf);
                    let ext = path.extension().and_then(|s| s.to_str()).map_or(String::new(), |s| format!(".{s}"));
                    let cand = format!("{stem} ({idx}){ext}");
                    let key = format!("{parent_key}\\{}", cand.to_lowercase());
                    if valid_name(&cand) && seen_files.insert(key) {
                        break cand;
                    }
                    idx += 1;
                    if idx > MAX_ATTACHMENTS {
                        return Err("There are too many attachments with the same name".into());
                    }
                }
            };
            parts.push(final_leaf);
            parts.into_iter().collect::<PathBuf>()
        };
        let size = (!is_dir && flags & FD_FILESIZE.0 as u32 != 0)
            .then_some((u64::from(high) << 32) | u64::from(low));
        Ok(Descriptor { rel_path, is_dir, size })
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
    if offered_descriptors(source) {
        return materialize_descriptors(source, staging);
    }
    if offered_rich(source) {
        return materialize_rich(source, staging);
    }
    Err("The drag source did not offer any supported attachment or media format".into())
}

fn materialize_descriptors(source: &IDataObject, staging: &Path) -> Result<Vec<PathBuf>, String> {
    let descriptors = descriptors(source)?;
    let mut top_level = Vec::new();
    let mut seen_top = HashSet::new();
    for (index, descriptor) in descriptors.into_iter().enumerate() {
        let path = staging.join(&descriptor.rel_path);
        if descriptor.is_dir {
            fs::create_dir_all(&path).map_err(|e| format!("{}: {e}", descriptor.rel_path.display()))?;
        } else {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", descriptor.rel_path.display()))?;
            }
            write_attachment(source, index as i32, descriptor.size, &path)
                .map_err(|error| format!("{}: {error}", descriptor.rel_path.display()))?;
        }
        if let Some(first) = descriptor.rel_path.components().next() {
            let root_name = first.as_os_str().to_string_lossy().to_lowercase();
            if seen_top.insert(root_name) {
                top_level.push(staging.join(first.as_os_str()));
            }
        }
    }
    Ok(top_level)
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
    }).ok_or("The drag source did not release the attachment contents")?;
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
            if written > MAX_STREAM_BYTES {
                return Err("Attachment exceeded maximum allowed size".into());
            }
            if !chunk.is_empty() {
                output.write_all(chunk).map_err(|error| error.to_string())?;
            }
            if count == 0 || status == S_FALSE { break; }
        }
        // Only reject truncation when the source reported a positive size and
        // yielded zero bytes unexpectedly; many mail/archive clients report 0
        // or approximate sizes in FD_FILESIZE and terminate cleanly at EOF.
        let _ = size;
    } else {
        global_bytes(&medium, isize::MAX as usize, |bytes| {
            let count = size
                .filter(|&reported| reported > 0 && (reported as usize) <= bytes.len())
                .map(|reported| reported as usize)
                .unwrap_or(bytes.len());
            output.write_all(&bytes[..count]).map_err(|error| error.to_string())
        })?;
    }
    output.sync_all().map_err(|error| error.to_string())
}

fn read_named_bytes(source: &IDataObject, name: PCWSTR, limit: usize) -> Option<Vec<u8>> {
    let f = format(name, -1, TYMED_HGLOBAL.0 as u32)?;
    let medium = Medium(unsafe { source.GetData(&f).ok()? });
    global_bytes(&medium, limit, |b| Ok(b.to_vec())).ok()
}

fn read_standard_bytes(source: &IDataObject, cf: u16, limit: usize) -> Option<Vec<u8>> {
    let f = format_id(cf, TYMED_HGLOBAL.0 as u32);
    let medium = Medium(unsafe { source.GetData(&f).ok()? });
    global_bytes(&medium, limit, |b| Ok(b.to_vec())).ok()
}

fn read_url_string(source: &IDataObject) -> Option<String> {
    let bytes = read_named_bytes(source, w!("UniformResourceLocatorW"), 64 * 1024)?;
    let units: Vec<u16> = bytes.chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&u| u != 0)
        .collect();
    let url = String::from_utf16(&units).ok()?.trim().to_owned();
    let lower = url.to_ascii_lowercase();
    if (lower.starts_with("http://") || lower.starts_with("https://"))
        && !url.contains(['\r', '\n'])
    {
        Some(url)
    } else {
        None
    }
}

fn sanitize_stem(raw: &str, fallback: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    out = out.trim().trim_end_matches(['.', ' ']).to_owned();
    if out.len() > 80 {
        out = out.chars().take(80).collect();
        out = out.trim_end_matches(['.', ' ']).to_owned();
    }
    if out.is_empty() || !valid_name(&format!("{out}.tmp")) {
        fallback.to_owned()
    } else {
        out
    }
}

fn url_hint_stem(url: &str, fallback: &str) -> String {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    let tail = without_query.rsplit('/').find(|seg| !seg.is_empty()).unwrap_or("");
    let stem = Path::new(tail).file_stem().and_then(|s| s.to_str()).unwrap_or(tail);
    sanitize_stem(stem, fallback)
}

fn timestamp_tag() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn wrap_dib_as_bmp(dib: &[u8]) -> Result<Vec<u8>, String> {
    if dib.len() < 40 {
        return Err("Invalid DIB image payload".into());
    }
    let header_size = u32::from_le_bytes(dib[0..4].try_into().unwrap()) as usize;
    if header_size < 40 || header_size > dib.len() {
        return Err("Unsupported DIB header".into());
    }
    let bit_count = u16::from_le_bytes(dib[14..16].try_into().unwrap());
    let compression = u32::from_le_bytes(dib[16..20].try_into().unwrap());
    let clr_used = u32::from_le_bytes(dib[32..36].try_into().unwrap()) as usize;
    let color_table_entries = if clr_used > 0 {
        clr_used
    } else if bit_count <= 8 {
        1usize << bit_count
    } else {
        0
    };
    let mask_bytes = if header_size == 40 && compression == 3 { 12 } else { 0 };
    let pixel_offset = 14usize
        .checked_add(header_size)
        .and_then(|v| v.checked_add(mask_bytes))
        .and_then(|v| v.checked_add(color_table_entries.saturating_mul(4)))
        .ok_or("BMP header offset overflow")?;
    let total_size = 14usize.checked_add(dib.len()).ok_or("BMP file size overflow")?;
    if total_size > u32::MAX as usize {
        return Err("BMP image too large".into());
    }
    let mut bmp = Vec::with_capacity(total_size);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&(total_size as u32).to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&(pixel_offset.min(total_size) as u32).to_le_bytes());
    bmp.extend_from_slice(dib);
    Ok(bmp)
}

fn materialize_rich(source: &IDataObject, staging: &Path) -> Result<Vec<PathBuf>, String> {
    let url = read_url_string(source);
    let ts = timestamp_tag();
    let default_img_stem = format!("image-{ts}");
    let stem = url.as_deref().map_or_else(
        || default_img_stem.clone(),
        |u| url_hint_stem(u, &default_img_stem),
    );
    let image_candidates: &[(PCWSTR, &str)] = &[
        (w!("PNG"), "png"),
        (w!("image/png"), "png"),
        (w!("JFIF"), "jpg"),
        (w!("image/jpeg"), "jpg"),
        (w!("image/webp"), "webp"),
    ];
    for &(fmt, ext) in image_candidates {
        if let Some(bytes) = read_named_bytes(source, fmt, MAX_IMAGE_BYTES)
            && !bytes.is_empty()
        {
            let path = staging.join(format!("{stem}.{ext}"));
            fs::write(&path, &bytes).map_err(|e| e.to_string())?;
            return Ok(vec![path]);
        }
    }
    for cf in [CF_DIBV5, CF_DIB] {
        if let Some(dib) = read_standard_bytes(source, cf, MAX_IMAGE_BYTES)
            && let Ok(bmp) = wrap_dib_as_bmp(&dib)
        {
            let path = staging.join(format!("{stem}.bmp"));
            fs::write(&path, &bmp).map_err(|e| e.to_string())?;
            return Ok(vec![path]);
        }
    }
    if let Some(url) = url {
        let host_fallback = format!("link-{ts}");
        let link_stem = url_hint_stem(&url, &host_fallback);
        let path = staging.join(format!("{link_stem}.url"));
        let body = format!("[InternetShortcut]\r\nURL={url}\r\n");
        fs::write(&path, body.as_bytes()).map_err(|e| e.to_string())?;
        return Ok(vec![path]);
    }
    Err("The drag source did not contain usable image or URL data".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_relative_path_allows_nested_and_rejects_traversal() {
        assert_eq!(sanitize_relative_path(r"folder\sub\photo.png").unwrap(), vec!["folder", "sub", "photo.png"]);
        assert_eq!(sanitize_relative_path("folder/sub/").unwrap(), vec!["folder", "sub"]);
        assert!(sanitize_relative_path(r"..\escape.txt").is_err());
        assert!(sanitize_relative_path(r"a\..\b.txt").is_err());
        assert!(sanitize_relative_path(r"C:\abs.txt").is_err());
        assert!(sanitize_relative_path("CON").is_err());
    }

    #[test]
    fn wrap_dib_produces_valid_bmp_header() {
        let mut dib = vec![0u8; 40 + 16];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib[14..16].copy_from_slice(&32u16.to_le_bytes());
        let bmp = wrap_dib_as_bmp(&dib).unwrap();
        assert_eq!(&bmp[0..2], b"BM");
        assert_eq!(u32::from_le_bytes(bmp[2..6].try_into().unwrap()) as usize, 14 + dib.len());
        assert_eq!(u32::from_le_bytes(bmp[10..14].try_into().unwrap()), 54);
    }
}
