//! Bounded local NTFS snapshots with filesystem IDs; fields remain explicitly unverified.
use fm_contracts::{Cancel, Entry, EntryDetails, FileId};
use std::{
    ffi::{OsString, c_void},
    fs::{File, OpenOptions},
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};

const BYTES: usize = 262_144;
const HEADER: usize = 104;
const EXTENDED_HEADER: usize = 88;
// Win32 accepts both separators in ordinary DOS paths. Normalize only the
// drive probe, not the caller's path or identity. UNC/device/relative paths
// still use the existing fallback; the resolved handle is checked below.
fn local_drive_probe(path: &[u16]) -> Option<[u16; 4]> {
    let letter = *path.first()?;
    if !((b'A' as u16..=b'Z' as u16).contains(&letter)
        || (b'a' as u16..=b'z' as u16).contains(&letter))
        || path.get(1) != Some(&(b':' as u16))
        || !path.get(2).is_some_and(|c| *c == 92 || *c == 47)
    { return None; }
    Some([letter, 58, 92, 0])
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandleEx(
        file: *mut c_void,
        class: i32,
        buffer: *mut c_void,
        size: u32,
    ) -> i32;
    fn GetVolumeInformationByHandleW(
        file: *mut c_void,
        name: *mut u16,
        name_len: u32,
        serial: *mut u32,
        max_component: *mut u32,
        flags: *mut u32,
        fs: *mut u16,
        fs_len: u32,
    ) -> i32;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetFinalPathNameByHandleW(file: *mut c_void, path: *mut u16, size: u32, flags: u32) -> u32;
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn stopped(cancel: &Cancel) -> io::Result<()> {
    if cancel.is_cancelled() {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "snapshot cancelled",
        ))
    } else {
        Ok(())
    }
}
fn time(ticks: u64) -> Option<u64> {
    ticks
        .checked_sub(116_444_736_000_000_000)
        .map(|v| v / 10000)
}

/// Times/size/attributes belong to a directory record; they are not promised to
/// equal a later handle query. There is deliberately no Into<Entry/LocatedFile>.
#[derive(Clone, Debug)]
pub struct SnapshotRecord {
    pub path: PathBuf,
    pub name: String,
    pub id: FileId,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub modified_ms: u64,
    pub details: EntryDetails,
}

/// Fields available without constructing an owned filename or child path.
pub struct SnapshotMetadata {
    pub object: u64,
    pub attributes: u32,
    pub size: u64,
    pub modified_ms: u64,
    pub created_ms: Option<u64>,
    pub accessed_ms: Option<u64>,
}

impl SnapshotMetadata {
    fn into_record(self, wide: &[u16], root: &Path, volume: u64) -> SnapshotRecord {
        let name = OsString::from_wide(wide);
        SnapshotRecord {
            path: root.join(&name),
            name: name.to_string_lossy().into_owned(),
            id: FileId { volume, object: self.object },
            is_dir: self.attributes & 0x10 != 0,
            is_link: self.attributes & 0x400 != 0,
            size: self.size,
            modified_ms: self.modified_ms,
            details: EntryDetails {
                verification: fm_contracts::EntryVerification::DirectorySnapshot,
                created_ms: self.created_ms,
                accessed_ms: self.accessed_ms,
                attributes: Some(self.attributes),
            },
        }
    }
}
#[derive(Clone, Copy, Default, Debug)]
pub struct Stats {
    pub calls: usize,
    pub rows: usize,
    pub max_buffer_bytes: usize,
}
pub struct Reader {
    file: File,
    root: Entry,
    buffer: Box<[u64]>,
    name_buffer: Vec<u16>,
    offset: Option<usize>,
    done: bool,
    extended_ids: bool,
    cancel: Cancel,
    pub stats: Stats,
}
impl Reader {
    pub fn open(root: &Entry, cancel: &Cancel) -> io::Result<Self> {
        Self::open_local(root, cancel, false)
    }
    /// A read-only count needs identity and allocation but no DOS short names or
    /// stable membership lease. Ordinary browser snapshots keep their original policy.
    pub fn open_for_analysis(root: &Entry, cancel: &Cancel) -> io::Result<Self> {
        Self::open_local(root, cancel, true)
    }
    fn open_local(root: &Entry, cancel: &Cancel, analysis: bool) -> io::Result<Self> {
        stopped(cancel)?;
        if !root.is_dir || root.is_link {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "prototype refuses reparse/non-directory roots",
            ));
        }
        let path: Vec<u16> = root.file.path.as_os_str().encode_wide().collect();
        let drive = local_drive_probe(&path).ok_or_else(|| io::Error::new(
                io::ErrorKind::Unsupported,
                "prototype is restricted to absolute local drive paths",
            ))?;
        if unsafe { GetDriveTypeW(drive.as_ptr()) } != 3 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "prototype requires a fixed local drive",
            ));
        }
        let file = OpenOptions::new()
            .access_mode(1)
            .share_mode(if analysis { 7 } else { 3 })
            .custom_flags(0x02200000)
            .open(&root.file.path)?;
        let mut handle_info = windows::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION::default();
        unsafe {
            windows::Win32::Storage::FileSystem::GetFileInformationByHandle(
                windows::Win32::Foundation::HANDLE(file.as_raw_handle()),
                &mut handle_info,
            )
        }
        .map_err(|e| io::Error::from_raw_os_error(e.code().0))?;
        if handle_info.dwFileAttributes & 0x400 != 0 {
            return Err(invalid("reparse root must not be followed"));
        }
        let handle_id = FileId {
            volume: handle_info.dwVolumeSerialNumber as u64,
            object: ((handle_info.nFileIndexHigh as u64) << 32) | handle_info.nFileIndexLow as u64,
        };
        if handle_id != root.file.id {
            return Err(invalid("directory identity changed before enumeration"));
        }
        // The resolved handle path, not only the input drive letter, must be local.
        // Use a stack fast path for typical paths to avoid a 64 KiB heap alloc per folder open.
        let mut stack_resolved = [0u16; 512];
        let mut heap_resolved = Vec::new();
        let n = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                stack_resolved.as_mut_ptr(),
                stack_resolved.len() as u32,
                0,
            )
        } as usize;
        if n == 0 {
            return Err(io::Error::last_os_error());
        }
        let resolved: &[u16] = if n < stack_resolved.len() {
            &stack_resolved[..n]
        } else if n < 32768 {
            heap_resolved.resize(n + 1, 0);
            let n2 = unsafe {
                GetFinalPathNameByHandleW(
                    file.as_raw_handle(),
                    heap_resolved.as_mut_ptr(),
                    heap_resolved.len() as u32,
                    0,
                )
            } as usize;
            if n2 == 0 || n2 >= heap_resolved.len() {
                return Err(io::Error::last_os_error());
            }
            &heap_resolved[..n2]
        } else {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "resolved root is not a local DOS drive path",
            ));
        };
        if resolved.len() < 7
            || resolved[..4] != [92, 92, 63, 92]
            || resolved[5] != 58
            || resolved[6] != 92
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "resolved root is not a local DOS drive path",
            ));
        }
        let resolved_drive = [resolved[4], 58, 92, 0];
        if unsafe { GetDriveTypeW(resolved_drive.as_ptr()) } != 3 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "resolved root is not a fixed local drive",
            ));
        }
        let mut fs = [0u16; 64];
        let mut serial = 0;
        if unsafe {
            GetVolumeInformationByHandleW(
                file.as_raw_handle(),
                std::ptr::null_mut(),
                0,
                &mut serial,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs.as_mut_ptr(),
                fs.len() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let name =
            String::from_utf16_lossy(&fs[..fs.iter().position(|c| *c == 0).unwrap_or(fs.len())]);
        if name != "NTFS" || serial as u64 != root.file.id.volume {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "prototype requires matching NTFS volume identity",
            ));
        }
        Ok(Self {
            file,
            root: root.clone(),
            buffer: vec![0u64; BYTES / 8].into_boxed_slice(),
            name_buffer: Vec::with_capacity(128),
            offset: None,
            done: false,
            extended_ids: analysis,
            cancel: cancel.clone(),
            stats: Stats {
                max_buffer_bytes: BYTES,
                ..Default::default()
            },
        })
    }
    /// Reuse this NTFS cursor's buffer for a directory from the same scan.
    /// The directory index is only a hint. Recheck identity on the new handle.
    pub fn reopen_directory(&mut self, expected: fm_contracts::LocatedFile) -> io::Result<()> {
        stopped(&self.cancel)?;
        if expected.id.volume != self.root.file.id.volume {
            return Err(invalid("different volume"));
        }
        let file = OpenOptions::new()
            .access_mode(1)
            .share_mode(7)
            .custom_flags(0x02200000)
            .open(&expected.path)?;
        let (actual, attrs) = crate::identity_and_attributes(&file)?;
        if actual != expected.id || attrs & (0x400 | 0x10) != 0x10 {
            return Err(invalid("changed directory or reparse point"));
        }
        self.file = file;
        self.root.file = expected;
        self.offset = None;
        self.done = false;
        self.stats.calls = 0;
        self.stats.rows = 0;
        Ok(())
    }
    /// Duplicate the already-opened, identity-verified directory handle as a lease
    /// (same `share_mode(3)` and `OPEN_REPARSE_POINT`), avoiding a redundant `CreateFileW`.
    pub fn duplicate_lease(&self) -> io::Result<File> {
        self.file.try_clone()
    }
    pub fn next(&mut self) -> io::Result<Option<SnapshotRecord>> {
        Ok(self.next_metadata()?.map(|(row, _)| row.into_record(
            &self.name_buffer, &self.root.file.path, self.root.file.id.volume,
        )))
    }
    pub fn next_fields(&mut self) -> io::Result<Option<(&[u16], SnapshotMetadata)>> {
        Ok(self.next_metadata()?.map(|(row, _)| (self.name_buffer.as_slice(), row)))
    }
    pub fn next_with_allocation(&mut self) -> io::Result<Option<(&[u16], SnapshotMetadata, u64)>> {
        Ok(self.next_metadata()?.map(|(row, offset)| {
            // Both directory formats share this aligned prefix through FileNameLength. AllocationSize
            // immediately follows EndOfFile, and is needed only by the space analyzer.
            (self.name_buffer.as_slice(), row, self.buffer[offset / 8 + 6])
        }))
    }
    fn page_bytes(&self) -> usize {
        if self.extended_ids && self.stats.calls <= 2 { 8192 } else { BYTES }
    }
    fn next_metadata(&mut self) -> io::Result<Option<(SnapshotMetadata, usize)>> {
        loop {
            stopped(&self.cancel)?;
            if self.done {
                return Ok(None);
            }
            if self.offset.is_none() {
                // Only clear the leading record header (128 bytes) instead of zeroing the full 256 KiB buffer per kernel call.
                self.buffer[..16].fill(0);
                // FileIdExtdDirectoryInfo / FileIdBothDirectoryInfo, with Restart
                // only on the first request for this directory.
                let class = if self.extended_ids { 19 } else { 10 }
                    + i32::from(self.stats.calls == 0);
                self.stats.calls += 1;
                if unsafe {
                    GetFileInformationByHandleEx(
                        self.file.as_raw_handle(),
                        class,
                        self.buffer.as_mut_ptr().cast(),
                        // Most analysis directories fit in one short page. The kernel
                        // also probes the output buffer for the final NO_MORE_FILES.
                        self.page_bytes() as u32,
                    )
                } == 0
                {
                    let error = io::Error::last_os_error();
                    if self.extended_ids && self.stats.calls == 1
                        && matches!(error.raw_os_error(), Some(1 | 50 | 87 | 120 | 124))
                    {
                        self.extended_ids = false;
                        self.stats.calls = 0;
                        continue;
                    }
                    if error.raw_os_error() == Some(18) {
                        self.done = true;
                        return Ok(None);
                    }
                    return Err(error);
                }
                self.offset = Some(0);
            }
            let bytes =
                unsafe { std::slice::from_raw_parts(self.buffer.as_ptr().cast::<u8>(), self.page_bytes()) };
            let offset = self.offset.unwrap();
            let (row, next) = decode_row(bytes, offset, &mut self.name_buffer, self.extended_ids)?;
            self.offset = next;
            if let Some(row) = row {
                self.stats.rows += 1;
                return Ok(Some((row, offset)));
            }
        }
    }
    pub fn verify_root(&self) -> io::Result<()> {
        stopped(&self.cancel)?;
        if crate::identity(&self.file)? != self.root.file.id {
            return Err(invalid("enumeration root handle changed"));
        }
        crate::verify(&self.root.file)
    }
}
#[cfg(test)]
fn decode(bytes: &[u8], offset: usize, name_buffer: &mut Vec<u16>)
    -> io::Result<(Option<SnapshotMetadata>, Option<usize>)>
{
    decode_row(bytes, offset, name_buffer, false)
}
fn decode_row(
    bytes: &[u8],
    offset: usize,
    name_buffer: &mut Vec<u16>,
    extended_ids: bool,
) -> io::Result<(Option<SnapshotMetadata>, Option<usize>)> {
    let header = if extended_ids { EXTENDED_HEADER } else { HEADER };
    if offset % 8 != 0 || offset > bytes.len() || bytes.len() - offset < header {
        return Err(invalid("unaligned/truncated directory record"));
    }
    let b = &bytes[offset..];
    let u32_at = |n: usize| u32::from_le_bytes(b[n..n + 4].try_into().unwrap());
    let u64_at = |n: usize| u64::from_le_bytes(b[n..n + 8].try_into().unwrap());
    let step = u32_at(0) as usize;
    let len = u32_at(60) as usize;
    if step != 0 && (step < header || step % 8 != 0 || step > b.len() - header) {
        return Err(invalid("invalid directory next offset"));
    }
    let bound = if step == 0 { b.len() } else { step };
    if len == 0 || len % 2 != 0 || len > bound - header {
        return Err(invalid("invalid UTF-16 filename length"));
    }
    name_buffer.clear();
    name_buffer.extend(b[header..header + len].chunks_exact(2)
        .map(|v| u16::from_le_bytes([v[0], v[1]])));
    let wide = name_buffer.as_slice();
    let next = if step == 0 { None } else { Some(offset + step) };
    if wide == [46] || wide == [46, 46] {
        return Ok((None, next));
    }
    if wide.iter().any(|v| [0, 47, 92, 58].contains(v)) {
        return Err(invalid("directory filename escapes parent"));
    }
    // The scan admits only verified NTFS volumes. Reject IDs that cannot
    // be represented by the same 64-bit index as the inspected handles.
    let object = if extended_ids {
        if u64_at(80) != 0 { return Err(invalid("non-NTFS file identifier")); }
        u64_at(72)
    } else {
        u64_at(96)
    };
    let size = u64_at(40);
    let attrs = u32_at(56);
    if object == 0 || size > i64::MAX as u64 {
        return Err(invalid("missing file identity or invalid size"));
    }
    Ok((
        Some(SnapshotMetadata {
            object,
            attributes: attrs,
            size,
            modified_ms: time(u64_at(24)).unwrap_or(0),
            created_ms: time(u64_at(8)),
            accessed_ms: time(u64_at(16)),
        }),
        next,
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drive_probe_accepts_dos_separators_without_widening_namespace() {
        for path in ["C:/fixture", "C:\\fixture", "C:/mixed\\child", "c:/"] {
            let probe = local_drive_probe(&path.encode_utf16().collect::<Vec<_>>()).unwrap();
            assert_eq!(probe[1..], [58, 92, 0]);
        }
        for path in ["", "C:", "C:relative", "/root", "//server/share", "\\\\server\\share", "\\\\?\\C:\\fixture", "1:/fixture"] {
            assert!(local_drive_probe(&path.encode_utf16().collect::<Vec<_>>()).is_none(), "{path}");
        }
    }
    #[test]
    fn native_dos_separator_spellings_keep_membership_identity_and_cancel() {
        let back = std::env::temp_dir().join(format!("fm-snapshot-path-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&back).unwrap();
        std::fs::write(back.join("alpha.txt"), b"snapshot equivalence").unwrap();
        std::fs::write(back.join("中文.txt"), b"utf16 identity").unwrap();
        std::fs::create_dir(back.join("folder")).unwrap();
        let slash = PathBuf::from(OsString::from_wide(&back.as_os_str().encode_wide()
            .map(|c| if c == 92 { 47 } else { c }).collect::<Vec<_>>()));
        let collect = |path: &Path| {
            let entry = crate::inspect(path).unwrap();
            let mut reader = Reader::open(&entry, &Cancel::default()).unwrap();
            let mut rows = std::collections::BTreeMap::new();
            while let Some(row) = reader.next().unwrap() {
                let key = row.path.file_name().unwrap().encode_wide().collect::<Vec<_>>();
                assert!(rows.insert(key, (row.id, row.is_dir, row.is_link, row.size)).is_none());
            }
            assert_eq!(rows.len(), 3);
            rows
        };
        let expected = collect(&back);
        assert_eq!(expected, collect(&slash));
        let entry = crate::inspect(&slash).unwrap();
        let mut reader = Reader::open(&entry, &Cancel::default()).unwrap();
        let mut count = 0;
        while let Some((name, row)) = reader.next_fields().unwrap() {
            let id = FileId { volume: entry.file.id.volume, object: row.object };
            assert_eq!(expected.get(name), Some(&(id, row.attributes & 16 != 0,
                row.attributes & 1024 != 0, row.size)));
            count += 1;
        }
        reader.verify_root().unwrap();
        drop(reader);
        assert_eq!(count, expected.len());
        let cancel = Cancel::default(); cancel.cancel();
        assert_eq!(Reader::open(&entry, &cancel).err().unwrap().kind(), io::ErrorKind::Interrupted);
        let mut changed = entry.clone(); changed.file.id.object ^= 1;
        assert!(Reader::open(&changed, &Cancel::default()).is_err());
        let mut link = entry; link.is_link = true;
        assert_eq!(Reader::open(&link, &Cancel::default()).err().unwrap().kind(), io::ErrorKind::Unsupported);
        // Remove only the three exact objects created by this test.
        std::fs::remove_file(back.join("alpha.txt")).unwrap();
        std::fs::remove_file(back.join("中文.txt")).unwrap();
        std::fs::remove_dir(back.join("folder")).unwrap();
        std::fs::remove_dir(back).unwrap();
    }
    fn record(name: &[u16], id: u64) -> Vec<u8> {
        let mut b = vec![0; HEADER + name.len() * 2];
        b[60..64].copy_from_slice(&(name.len() as u32 * 2).to_le_bytes());
        b[96..104].copy_from_slice(&id.to_le_bytes());
        for (i, c) in name.iter().enumerate() {
            b[HEADER + 2 * i..HEADER + 2 * i + 2].copy_from_slice(&c.to_le_bytes());
        }
        b
    }
    #[test]
    fn extended_rows_keep_ntfs_identity_and_reject_wide_ids() {
        let mut row = record(&[65, 66], 123);
        row.copy_within(96..108, 72);
        row[80..88].fill(0);
        row[88..92].copy_from_slice(&[65, 0, 66, 0]);
        let mut name = Vec::new();
        let (entry, _) = decode_row(&row[..92], 0, &mut name, true).unwrap();
        assert_eq!(entry.unwrap().object, 123);
        assert_eq!(name, [65, 66]);
        row[81] = 1;
        assert!(decode_row(&row, 0, &mut name, true).is_err());
        assert!(decode_row(&row[..91], 0, &mut name, true).is_err());
    }
    #[test]
    fn rejects_truncation_offsets_missing_identity_and_parent_escape() {
        for n in [0, 1, HEADER - 1] {
            assert!(decode(&vec![0; n], 0, &mut Vec::new()).is_err());
        }
        let mut b = record(&[97], 9);
        b[0..4].copy_from_slice(&8u32.to_le_bytes());
        assert!(decode(&b, 0, &mut Vec::new()).is_err());
        for name in [vec![47, 97], vec![97, 0], vec![92, 97], vec![97, 58]] {
            assert!(decode(&record(&name, 9), 0, &mut Vec::new()).is_err());
        }
        assert!(decode(&record(&[97], 0), 0, &mut Vec::new()).is_err());
    }
    #[test]
    fn retains_real_file_id_utf16_and_reparse_attribute_without_following() {
        let mut b = record(&[0xD800, 97], 0x123456789AB);
        b[56..60].copy_from_slice(&0x410u32.to_le_bytes());
        let mut wide = Vec::new();
        let (v, next) = decode(&b, 0, &mut wide).unwrap();
        let v = v.unwrap().into_record(&wide, Path::new("E:\\fixture"), 42);
        assert_eq!(
            v.id,
            FileId {
                volume: 42,
                object: 0x123456789AB
            }
        );
        assert!(v.is_dir && v.is_link);
        assert!(next.is_none());
        assert_eq!(
            v.path
                .file_name()
                .unwrap()
                .encode_wide()
                .collect::<Vec<_>>(),
            vec![0xD800, 97]
        );
    }
}

impl SnapshotRecord {
    /// Conversion preserves provenance. Only resolve() can establish current identity.
    pub fn into_entry(self) -> Entry {
        Entry {
            file: fm_contracts::LocatedFile {
                id: self.id,
                path: self.path,
            },
            name: self.name,
            is_dir: self.is_dir,
            is_link: self.is_link,
            size: self.size,
            modified_ms: self.modified_ms,
            details: self.details,
        }
    }
}
