//! Foreground quota accounting from live NTFS names and cached immutable record headers.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    mem::{offset_of, size_of, size_of_val},
    sync::Mutex,
};
use windows::Win32::Storage::FileSystem::{
    FILE_BASIC_INFO, FILE_ID_BOTH_DIR_INFO, FileBasicInfo, FileIdBothDirectoryInfo,
    FileIdBothDirectoryRestartInfo, GetFileInformationByHandleEx,
};

const MAX_NAMES: usize = 16384;
const MAX_PAIRS: usize = 512;
const BIN_CACHE_LIMIT: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct HeaderStamp {
    id: u64,
    changed: i64,
    length: u64,
    attributes: u32,
}

type Headers = BTreeMap<HeaderStamp, u64>;
static CACHED: OnceLock<Mutex<BTreeMap<(u64, u64), Headers>>> = OnceLock::new();

pub(super) fn bytes(bin: &Bin, cancel: &Cancel) -> io::Result<u64> {
    let mut records = BTreeMap::new();
    let mut items = BTreeSet::new();
    names(&bin.directory, cancel, |name, stamp| {
        let head = name.get(..2).ok_or_else(unsupported)?;
        let tail = name[2..].to_lowercase();
        if head.eq_ignore_ascii_case("$i") {
            if records.insert(tail, (name, stamp)).is_some() {
                return Err(unsupported());
            }
        } else if head.eq_ignore_ascii_case("$r") {
            if !items.insert(tail) || items.len() > MAX_PAIRS {
                return Err(unsupported());
            }
        } else if !name.eq_ignore_ascii_case("desktop.ini") {
            return Err(unsupported());
        }
        Ok(())
    })?;
    let key = (bin.file.id.volume, bin.file.id.object);
    let mut cache = CACHED
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .map_err(|_| unsupported())?;
    if cache.len() >= BIN_CACHE_LIMIT && !cache.contains_key(&key) {
        cache.clear();
    }
    let old = cache.entry(key).or_default();
    let mut verified = Headers::new();
    let mut used = 0u64;
    // The Shell accounts for paired entries. Orphan names are left alone.
    for (name, stamp) in items.iter().filter_map(|name| records.remove(name)) {
        cancelled(cancel)?;
        let size = match old.get(&stamp) {
            Some(&size) => size,
            None => read_size(&bin.file.path.join(name), stamp)?,
        };
        used = used.checked_add(size).ok_or_else(unsupported)?;
        verified.insert(stamp, size);
    }
    *old = verified;
    Ok(used)
}

fn names(
    file: &File,
    cancel: &Cancel,
    mut visit: impl FnMut(String, HeaderStamp) -> io::Result<()>,
) -> io::Result<()> {
    let mut buffer = vec![0u64; 8192];
    let mut mode = FileIdBothDirectoryRestartInfo;
    let mut count = 0;
    const NAME: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
    let capacity = size_of_val(buffer.as_slice());
    loop {
        cancelled(cancel)?;
        let result = unsafe {
            GetFileInformationByHandleEx(
                HANDLE(file.as_raw_handle()),
                mode,
                buffer.as_mut_ptr().cast(),
                capacity as u32,
            )
        };
        match result {
            Ok(()) => mode = FileIdBothDirectoryInfo,
            Err(error) if error.code().0 as u32 == 0x8007_0012 => return Ok(()), // ERROR_NO_MORE_FILES
            Err(error) => return Err(io::Error::other(error)),
        }
        let mut offset = 0usize;
        loop {
            cancelled(cancel)?;
            if count >= MAX_NAMES || capacity - offset < size_of::<FILE_ID_BOTH_DIR_INFO>() {
                return Err(unsupported());
            }
            count += 1;
            let ptr = unsafe { buffer.as_ptr().cast::<u8>().add(offset) };
            // All fields are integer values. The initialized buffer and size
            // check also cover padding in the Windows structure.
            let row = unsafe { ptr.cast::<FILE_ID_BOTH_DIR_INFO>().read_unaligned() };
            let name_len = row.FileNameLength as usize;
            let next = row.NextEntryOffset as usize;
            if name_len == 0
                || name_len % 2 != 0
                || name_len > 510
                || NAME + name_len > capacity - offset
                || next != 0 && (next < NAME + name_len || next > capacity - offset)
            {
                return Err(unsupported());
            }
            // NAME and each NTFS entry offset are UTF-16 aligned.
            if (offset + NAME) % 2 != 0 {
                return Err(unsupported());
            }
            let raw =
                unsafe { std::slice::from_raw_parts(ptr.add(NAME).cast::<u16>(), name_len / 2) };
            let name = String::from_utf16(raw).map_err(io::Error::other)?;
            if name != "." && name != ".." {
                if name.contains(['\\', '/', ':', '\0']) {
                    return Err(unsupported());
                }
                visit(
                    name,
                    HeaderStamp {
                        id: row.FileId as u64,
                        changed: row.ChangeTime,
                        length: u64::try_from(row.EndOfFile).map_err(io::Error::other)?,
                        attributes: row.FileAttributes,
                    },
                )?;
            }
            if next == 0 {
                break;
            }
            offset += next;
        }
    }
}

fn read_size(path: &Path, stamp: HeaderStamp) -> io::Result<u64> {
    if stamp.attributes & (UNSUPPORTED | 0x10) != 0
        || !(30..=MAX_RECORD as u64).contains(&stamp.length)
    {
        return Err(unsupported());
    }
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(0x0020_0000)
        .open(path)?;
    let facts = source_snapshot::read(&file)?;
    let mut basic = FILE_BASIC_INFO::default();
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileBasicInfo,
            (&raw mut basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    }
    .map_err(io::Error::other)?;
    if facts.id.object != stamp.id
        || facts.links != 1
        || facts.bytes != stamp.length
        || basic.ChangeTime != stamp.changed
        || basic.FileAttributes != stamp.attributes
    {
        return Err(unsupported());
    }
    let mut header = [0; 28];
    file.read_exact(&mut header)?;
    let version = u64::from_le_bytes(header[..8].try_into().unwrap());
    let size = u64::from_le_bytes(header[8..16].try_into().unwrap());
    let units = u32::from_le_bytes(header[24..28].try_into().unwrap());
    if version != FORMAT_VERSION
        || !(2..=32768).contains(&units)
        || stamp.length != 28 + u64::from(units) * 2
    {
        return Err(unsupported());
    }
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_quota_counts_pairs_and_invalidates_changed_header_with_restored_mtime() {
        let root = std::env::temp_dir().join(format!(
            "fm-recycle-quota-{}-{}",
            std::process::id(),
            now_filetime().unwrap()
        ));
        let path = root.join("bin");
        fs::create_dir_all(&path).unwrap();
        let bin = Bin {
            file: crate::locate(&path).unwrap(),
            _root: directory_lease(&root, UNSUPPORTED).unwrap(),
            directory: directory_lease(&path, UNSUPPORTED).unwrap(),
        };
        let original = root.join("example.bin");
        let deleted = now_filetime().unwrap();
        let info = path.join("$IABCDEF.bin");
        fs::write(&info, encode(&original, 19, deleted).unwrap()).unwrap();
        fs::write(path.join("$RABCDEF.bin"), b"recycled sample").unwrap();
        fs::write(path.join("$IGHIJKL.bin"), b"orphan record").unwrap();
        fs::write(path.join("$RMNOPQR.bin"), b"orphan data").unwrap();
        let cancel = Cancel::default();
        assert_eq!(bytes(&bin, &cancel).unwrap(), 19);
        assert_eq!(bytes(&bin, &cancel).unwrap(), 19);

        let modified = fs::metadata(&info).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&info, encode(&original, 91, deleted).unwrap()).unwrap();
        OpenOptions::new()
            .write(true)
            .open(&info)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(modified))
            .unwrap();
        assert_eq!(fs::metadata(&info).unwrap().modified().unwrap(), modified);
        assert_eq!(bytes(&bin, &cancel).unwrap(), 91);
    }
}
