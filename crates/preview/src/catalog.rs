//! Bounded, read-only catalog capture for directory and ZIP preview bodies.
//! ZIP contents are never extracted or executed; payload CRCs are not verified by a catalog read.
use fm_contracts::Cancel;
use serde::{Deserialize, Serialize};
#[path="zip_names.rs"] mod zip_names;

/// Decode a ZIP central-directory entry filename using the same EFS UTF-8,
/// Info-ZIP Unicode Path Extra Field (`0x7075`), and Windows Chinese GBK/CP936
/// compatibility rules used by ZIP preview.
pub fn decode_zip_entry_name(raw_name: &[u8], flags: u16, extra_field: &[u8]) -> std::io::Result<String> {
    let name_crc = zip_names::crc32(raw_name);
    let mut unicode_name = None;
    let mut pos = 0usize;
    while pos + 4 <= extra_field.len() {
        let header_id = u16::from_le_bytes([extra_field[pos], extra_field[pos + 1]]);
        let length = u16::from_le_bytes([extra_field[pos + 2], extra_field[pos + 3]]) as usize;
        let data_start = pos + 4;
        if data_start + length > extra_field.len() {
            break;
        }
        if header_id == 0x7075
            && let Some(name) = zip_names::unicode_field(&extra_field[data_start..data_start + length], name_crc)?
        {
            unicode_name = Some(name);
            break;
        }
        pos = data_start + length;
    }
    zip_names::decode(raw_name, flags, unicode_name, zip_names::local_code_page())
}
use std::{fs, io::{self, Read, Seek, SeekFrom}, path::Path, time::{Duration, Instant}};

pub const ROW_LIMIT: usize = 128;
const DIRECTORY_TIME: Duration = Duration::from_millis(250);
const CENTRAL_BYTES: u64 = 2 * 1024 * 1024;
const CENTRAL_ENTRIES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub size: Option<u64>,
    /// Stable kind identity; the presentation owner supplies localized display text.
    pub kind: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub entries: Vec<Entry>,
    /// Directory: observed names, a lower bound when truncated. ZIP: exact central entry count.
    pub total: usize,
    pub truncated: bool,
    pub issues: usize,
    /// At most eight bounded native diagnostics; local failures never become invented empty rows.
    pub diagnostics: Vec<String>,
    pub archive: bool,
    /// Physical bytes from the same read-only archive handle; never an unpacked sum.
    pub source_bytes: Option<u64>,
}
fn stopped(cancel: &Cancel) -> io::Result<()> {
    if cancel.is_cancelled() {Err(io::Error::new(io::ErrorKind::Interrupted, "preview cancelled"))} else {Ok(())}
}
fn invalid(message: &'static str) -> io::Error {io::Error::new(io::ErrorKind::InvalidData, message)}
fn diagnostic(catalog: &mut Catalog, path: &Path, error: &io::Error) {
    if catalog.diagnostics.len() >= 8 {return;}
    // Keep native kind/code before detail so a long path or error cannot remove their identity.
    let path = path.to_string_lossy().chars().take(80).collect::<String>();
    let detail = error.to_string().chars().take(100).collect::<String>();
    let text = format!("path={path}; kind={:?}; raw_os_error={:?}; detail={detail}", error.kind(), error.raw_os_error());
    catalog.diagnostics.push(text.chars().take(240).collect());
}

/// Direct children only. Each blocking OS call runs on the preview worker; the time limit is
/// cooperative between calls, not a claim that an individual filesystem call can be interrupted.
/// The caller retains responsibility for the captured root identity/lease before publishing.
pub fn directory(path: &Path, cancel: &Cancel) -> io::Result<Catalog> {
    stopped(cancel)?;
    let started = Instant::now();
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "directory preview does not follow symbolic links"));
    }
    if !metadata.is_dir() {
        return Err(io::Error::new(io::ErrorKind::NotADirectory, "preview root is not a directory"));
    }
    let mut source = fs::read_dir(path)?;
    let mut result = Catalog {entries: Vec::new(), total: 0, truncated: false, issues: 0, diagnostics: Vec::new(), archive: false, source_bytes: None};
    loop {
        stopped(cancel)?;
        if started.elapsed() >= DIRECTORY_TIME {
            result.truncated = true;
            break;
        }
        let Some(entry) = source.next() else {break;};
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {result.issues += 1; result.truncated = true; diagnostic(&mut result, path, &error); continue;}
        };
        result.total += 1;
        if result.entries.len() == ROW_LIMIT {
            result.truncated = true;
            break;
        }
        stopped(cancel)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // file_type and symlink_metadata never follow a child symlink to its target.
        let (is_dir, size, kind) = match entry.file_type() {
            Ok(kind) if kind.is_symlink() => (false, None, "Symbolic link"),
            Ok(kind) if kind.is_dir() => (true, None, "Directory"),
            Ok(kind) if kind.is_file() => match entry.metadata() {
                Ok(metadata) if metadata.file_type().is_symlink() => (false, None, "Symbolic link"),
                Ok(metadata) if metadata.is_dir() => (true, None, "Directory"),
                Ok(metadata) => (false, Some(metadata.len()), "File"),
                Err(error) => {result.issues += 1; diagnostic(&mut result, &entry.path(), &error); (false, None, "File")}
            },
            Ok(_) => (false, None, "Other"),
            Err(error) => {result.issues += 1; diagnostic(&mut result, &entry.path(), &error); (false, None, "Unavailable")}
        };
        result.entries.push(Entry {name, is_dir, size, kind: kind.into()});
    }
    result.entries.sort_by(|left, right| right.is_dir.cmp(&left.is_dir)
        .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase())).then_with(|| left.name.cmp(&right.name)));
    stopped(cancel)?;
    Ok(result)
}

fn u16le(bytes: &[u8], offset: usize) -> u16 {u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())}
fn u32le(bytes: &[u8], offset: usize) -> u32 {u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())}
fn read_exact(input: &mut impl Read, bytes: &mut [u8], cancel: &Cancel) -> io::Result<()> {
    for chunk in bytes.chunks_mut(32 * 1024) {stopped(cancel)?; input.read_exact(chunk)?;}
    Ok(())
}

/// ZIP only. Read at most the 65,557-byte end record search and a 2 MiB central directory.
/// Validate every central record, including records beyond the 128 published rows.
pub fn archive(input: &mut (impl Read + Seek), cancel: &Cancel) -> io::Result<Catalog> {
    stopped(cancel)?;
    let size = input.seek(SeekFrom::End(0))?;
    if size < 22 {return Err(invalid("ZIP end record is missing or incomplete"));}
    let tail_size = size.min(65_557) as usize;
    input.seek(SeekFrom::End(-(tail_size as i64)))?;
    let mut tail = vec![0; tail_size];
    read_exact(input, &mut tail, cancel)?;
    let end = (0..=tail_size - 22).rev().find(|&offset| tail[offset..offset + 4] == *b"PK\x05\x06"
        && offset + 22 + u16le(&tail, offset + 20) as usize == tail_size)
        .ok_or_else(|| invalid("ZIP central directory end record is invalid"))?;
    if end >= 20 && tail[end - 20..end - 16] == *b"PK\x06\x07" {
        return Err(invalid("ZIP64 catalogs are not supported"));
    }
    if u16le(&tail, end + 4) != 0 || u16le(&tail, end + 6) != 0
        || u16le(&tail, end + 8) != u16le(&tail, end + 10) {
        return Err(invalid("Multi-disk ZIP catalogs are not supported"));
    }
    let count = u16le(&tail, end + 10) as usize;
    let central_bytes = u32le(&tail, end + 12) as u64;
    let central_offset = u32le(&tail, end + 16) as u64;
    if count == u16::MAX as usize || central_bytes == u32::MAX as u64 || central_offset == u32::MAX as u64 {
        return Err(invalid("ZIP64 catalogs are not supported"));
    }
    if count > CENTRAL_ENTRIES || central_bytes > CENTRAL_BYTES {
        return Err(invalid("ZIP catalog exceeds the 4096-entry or 2 MiB directory budget"));
    }
    let end_position = size - tail_size as u64 + end as u64;
    if central_offset.checked_add(central_bytes) != Some(end_position) {
        return Err(invalid("ZIP central directory bounds are invalid"));
    }
    stopped(cancel)?;
    input.seek(SeekFrom::Start(central_offset))?;
    let mut data = vec![0; central_bytes as usize];
    read_exact(input, &mut data, cancel)?;
    let mut entries = Vec::with_capacity(count.min(ROW_LIMIT));
    let mut offset = 0;
    let legacy_code_page = zip_names::local_code_page();
    for _ in 0..count {
        stopped(cancel)?;
        if offset + 46 > data.len() || data[offset..offset + 4] != *b"PK\x01\x02" {
            return Err(invalid("ZIP central directory entry is incomplete"));
        }
        let name_bytes = u16le(&data, offset + 28) as usize;
        let extra_bytes = u16le(&data, offset + 30) as usize;
        let comment_bytes = u16le(&data, offset + 32) as usize;
        let next = offset + 46 + name_bytes + extra_bytes + comment_bytes;
        if next > data.len() || name_bytes == 0 || name_bytes > 4096 || u16le(&data, offset + 34) != 0 {
            return Err(invalid("ZIP entry lengths, name or disk are invalid"));
        }
        let flags = u16le(&data, offset + 8);
        if flags & (1 | 64 | 8192) != 0 {
            return Err(invalid("Encrypted ZIP catalogs are not supported"));
        }
        let packed = u32le(&data, offset + 20);
        let unpacked = u32le(&data, offset + 24);
        let local = u32le(&data, offset + 42);
        if [packed, unpacked, local].contains(&u32::MAX) {
            return Err(invalid("ZIP64 entry catalogs are not supported"));
        }
        if u64::from(local).checked_add(30 + name_bytes as u64 + u64::from(packed))
            .is_none_or(|minimum_end| minimum_end > central_offset) {
            return Err(invalid("ZIP entry data bounds are invalid"));
        }
        let raw_name = &data[offset+46..offset+46+name_bytes];
        let name_crc = zip_names::crc32(raw_name);
        let mut unicode_name = None;
        let mut extra = offset + 46 + name_bytes;
        let extra_end = extra + extra_bytes;
        while extra < extra_end {
            if extra + 4 > extra_end {return Err(invalid("ZIP extra field is incomplete"));}
            let tag = u16le(&data, extra);
            let length = u16le(&data, extra + 2) as usize;
            extra += 4;
            if extra + length > extra_end {return Err(invalid("ZIP extra field length is invalid"));}
            if tag == 1 {return Err(invalid("ZIP64 entry catalogs are not supported"));}
            if tag == 0x0017 || tag == 0x9901 {return Err(invalid("Encrypted ZIP catalogs are not supported"));}
            if tag == 0x7075 {
                if let Some(name) = zip_names::unicode_field(&data[extra..extra+length], name_crc)? {
                    if unicode_name.is_some_and(|previous| previous != name) {
                        return Err(invalid("ZIP Unicode Path fields conflict"));
                    }
                    unicode_name = Some(name);
                }
            }
            extra += length;
        }
        let name = zip_names::decode(raw_name, flags, unicode_name, legacy_code_page)?;
        let attributes = u32le(&data, offset + 38);
        let unix_type = (attributes >> 16) & 0xf000;
        let symlink = unix_type == 0xa000;
        let is_dir = !symlink && (name.ends_with('/') || attributes & 0x10 != 0 || unix_type == 0x4000);
        if entries.len() < ROW_LIMIT {
            entries.push(Entry {name: name.to_owned(), is_dir,
                size: (!is_dir && !symlink).then_some(u64::from(unpacked)),
                kind: if symlink {"Symbolic link"} else if is_dir {"Directory"} else {"File"}.into()});
        }
        offset = next;
    }
    if offset != data.len() {return Err(invalid("ZIP central directory has an unexpected tail"));}
    stopped(cancel)?;
    Ok(Catalog {entries, total: count, truncated: count > ROW_LIMIT, issues: 0, diagnostics: Vec::new(), archive: true, source_bytes: Some(size)})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    fn package(records: &[(&str, u16)]) -> Vec<u8> {
        let mut bytes = Vec::new(); let mut central = Vec::new();
        for (name, flags) in records {
            let local = bytes.len() as u32;
            let mut header = vec![0; 30]; header[..4].copy_from_slice(b"PK\x03\x04");
            header[26..28].copy_from_slice(&(name.len() as u16).to_le_bytes());
            bytes.extend_from_slice(&header); bytes.extend_from_slice(name.as_bytes());
            let mut header = vec![0; 46]; header[..4].copy_from_slice(b"PK\x01\x02");
            header[8..10].copy_from_slice(&flags.to_le_bytes());
            header[28..30].copy_from_slice(&(name.len() as u16).to_le_bytes());
            header[42..46].copy_from_slice(&local.to_le_bytes());
            central.extend_from_slice(&header); central.extend_from_slice(name.as_bytes());
        }
        let mut end = vec![0; 22]; end[..4].copy_from_slice(b"PK\x05\x06");
        end[8..10].copy_from_slice(&(records.len() as u16).to_le_bytes());
        end[10..12].copy_from_slice(&(records.len() as u16).to_le_bytes());
        end[12..16].copy_from_slice(&(central.len() as u32).to_le_bytes());
        end[16..20].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&central); bytes.extend_from_slice(&end); bytes
    }
    #[test]
    fn zip_publishes_real_names_and_directory_flags_without_opening_contents() {
        let catalog = archive(&mut Cursor::new(package(&[("images/", 0), ("images/photo.png", 0)])), &Cancel::default()).unwrap();
        assert_eq!(catalog.total, 2); assert!(!catalog.truncated); assert!(catalog.archive);
        assert!(catalog.entries[0].is_dir); assert_eq!(catalog.entries[0].size, None);
        assert_eq!(catalog.entries[1].name, "images/photo.png"); assert_eq!(catalog.entries[1].size, Some(0));
    }
    #[test]
    fn published_row_limit_does_not_skip_validation_of_later_records() {
        let names = (0..130).map(|n| format!("entry-{n}.txt")).collect::<Vec<_>>();
        let mut records = names.iter().map(|name| (name.as_str(), 0)).collect::<Vec<_>>();
        let catalog = archive(&mut Cursor::new(package(&records)), &Cancel::default()).unwrap();
        assert_eq!(catalog.entries.len(), ROW_LIMIT); assert_eq!(catalog.total, 130); assert!(catalog.truncated);
        records[129].1 = 1;
        assert!(archive(&mut Cursor::new(package(&records)), &Cancel::default()).unwrap_err().to_string().contains("Encrypted"));
    }
    #[test]
    fn corrupt_lengths_zip64_and_unsafe_names_fail_explicitly() {
        let mut bytes = package(&[("x", 0)]); let central = 31;
        bytes[central + 28..central + 30].copy_from_slice(&4096u16.to_le_bytes());
        assert!(archive(&mut Cursor::new(bytes), &Cancel::default()).is_err());
        let mut bytes = package(&[]); bytes[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(archive(&mut Cursor::new(bytes), &Cancel::default()).unwrap_err().to_string().contains("ZIP64"));
        assert!(archive(&mut Cursor::new(package(&[("../outside", 0)])), &Cancel::default()).is_err());
    }
    #[test]
    fn physical_size_is_not_an_entry_sum_and_empty_is_not_unknown() {
        for records in [vec![],vec![("中文.txt",0x0800)],(0..140).map(|_|("x",0)).collect()] {
            let bytes=package(&records);let len=bytes.len()as u64;
            let c=archive(&mut Cursor::new(bytes),&Cancel::default()).unwrap();
            assert_eq!(c.source_bytes,Some(len));assert_eq!(c.total,records.len());
            assert_eq!(c.truncated,records.len()>ROW_LIMIT);
            assert!(c.entries.iter().all(|e|e.size==Some(0)));
        }
    }
    #[test]
    fn large_empty_zip_keeps_its_physical_prefix_bytes() {
        let prefix=20*1024*1024;let mut bytes=vec![0;prefix];let mut end=package(&[]);
        end[16..20].copy_from_slice(&(prefix as u32).to_le_bytes());bytes.extend(end);
        let size=bytes.len()as u64;let c=archive(&mut Cursor::new(bytes),&Cancel::default()).unwrap();
        assert_eq!(c.total,0);assert_eq!(c.source_bytes,Some(size));assert!(!c.truncated);
    }
    #[test]
    fn cancelled_catalog_is_interrupted_before_reading_input() {
        let cancel = Cancel::default(); cancel.cancel();
        let error = archive(&mut Cursor::new(Vec::<u8>::new()), &cancel).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    }
}
