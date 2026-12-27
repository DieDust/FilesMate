//! Direct same-volume placement of a Windows Recycle Bin v2 pair.
use crate::{LocatedFile, mutations, ntfs, source_snapshot};
use fm_contracts::{Cancel, FileId};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HLOCAL},
        Security::{
            Authorization::ConvertSidToStringSidW, GetTokenInformation, TOKEN_QUERY, TOKEN_USER,
            TokenUser,
        },
        Storage::FileSystem::{
            FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
        },
        System::{
            Com::CoTaskMemFree,
            Registry::*,
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
        UI::Shell::*,
    },
    core::{HSTRING, Owned, PWSTR},
};

/// Measured capacity failures leave the original in place and grant no delete authority.
pub const OVER_CAPACITY: &str = "item exceeds configured Recycle Bin capacity; original retained";

pub const INSUFFICIENT_SPACE: &str = "insufficient remaining Recycle Bin space; original retained";

const FORMAT_VERSION: u64 = 2;
const EPOCH_FILETIME: u64 = 116_444_736_000_000_000;
const REPARSE: u32 = 0x400;
const ENCRYPTED: u32 = 0x4000;
const UNSUPPORTED: u32 = 0x40 | REPARSE | ENCRYPTED | 0x1000;
const BACKUP_NOFOLLOW: u32 = 0x0200_0000 | 0x0020_0000;
const MAX_RECORD: usize = 28 + 32768 * 2;
#[path = "direct_recycle_usage.rs"]
mod usage;
static NAME_SEQUENCE: AtomicU64 = AtomicU64::new(1);
static USER_SID: OnceLock<Option<String>> = OnceLock::new();

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub source: LocatedFile,
    pub item: LocatedFile,
    pub info: LocatedFile,
    pub bin: LocatedFile,
    pub size: u64,
    pub deleted: u64,
    pub directory: bool,
}

pub struct Candidate {
    source: LocatedFile,
    pub lease: File,
    bin: Bin,
    pub size: u64,
    directory: bool,
}

struct Bin {
    file: LocatedFile,
    _root: File,
    directory: File,
}

pub struct CreatedRecord {
    pub receipt: Receipt,
    handle: File,
    remove_on_drop: bool,
}

impl CreatedRecord {
    /// From here onward, the caller resolves an indeterminate rename via the journal.
    pub fn retain(&mut self) {
        self.remove_on_drop = false;
    }

    pub fn remove(self) -> io::Result<()> {
        remove_info(&self.handle)
    }
}

impl Drop for CreatedRecord {
    fn drop(&mut self) {
        if self.remove_on_drop {
            let _ = remove_info(&self.handle);
        }
    }
}

impl Candidate {
    /// All probes before this returns are read-only. A declined item may use the Shell.
    pub fn prepare(source: &LocatedFile, cancel: &Cancel) -> io::Result<Option<Self>> {
        Self::probe(source, cancel, false)
    }

    pub fn prepare_move(source: &LocatedFile, cancel: &Cancel) -> io::Result<Option<Self>> {
        Self::probe(source, cancel, true)
    }

    fn probe(source: &LocatedFile, cancel: &Cancel, moving: bool) -> io::Result<Option<Self>> {
        // Unknown limits and unsupported probes can still use Shell. A known
        // shortfall must return to the user before any irreversible operation.
        enum Probe {
            Ready(Candidate),
            TooLarge,
            NoRoom,
        }
        let mut step = "source";
        let prepared = (|| -> io::Result<Probe> {
            cancelled(cancel)?;
            let path = dos(&source.path).ok_or_else(unsupported)?;
            if in_bin(&path) {
                return Err(unsupported());
            }
            // A leaf link belongs to its parent volume, even for an absent target.
            step = "volume";
            let volume = ntfs::volume(path.parent().ok_or_else(unsupported)?)?;
            let root = drive_root(&path).ok_or_else(unsupported)?;
            if !source_snapshot::local_fixed_path(&path)
                || !volume.filesystem.eq_ignore_ascii_case("NTFS")
                || volume.serial != source.id.volume
                || dos(&volume.mount).as_ref() != Some(&root)
                || !policy_allows()?
            {
                return Err(unsupported());
            }
            step = "capacity";
            let (max, estimate) = capacity(&volume.guid, moving.then_some(root.as_path()))?;
            step = "lease";
            let lease = mutations::mutation_lease(&source.path)?;
            let facts = source_snapshot::read(&lease)?;
            if facts.id != source.id
                || !recyclable(&lease, facts.attributes)
                || !handle_at(&lease, &source.path)
            {
                return Err(unsupported());
            }
            let directory = facts.attributes & 0x10 != 0;
            step = "size";
            let size = if directory && facts.attributes & REPARSE == 0 {
                tree_size(&source.path, max, cancel)?
            } else {
                within_capacity(0, facts.bytes, max)
            };
            cancelled(cancel)?;
            let Some(size) = size else {
                if estimate { return Err(unsupported()); }
                return Ok(Probe::TooLarge);
            };
            step = "bin";
            let bin = Bin::open(&root)?;
            if bin.file.id.volume != source.id.volume || (moving && !trusted_bin(&bin.directory)) {
                return Err(unsupported());
            }
            step = "usage";
            let used = usage::bytes(&bin, cancel)?;
            cancelled(cancel)?;
            if within_capacity(used, size, max).is_none() {
                if estimate { return Err(unsupported()); }
                return Ok(Probe::NoRoom);
            }
            Ok(Probe::Ready(Self {
                source: source.clone(),
                lease,
                bin,
                size,
                directory,
            }))
        })();
        #[cfg(debug_assertions)]
        if moving && let Err(ref e) = prepared {
            eprintln!("Recycle eligibility: {step} {:?} {:?}", e.kind(), e.raw_os_error());
        }
        match prepared {
            Ok(Probe::Ready(value)) => Ok(Some(value)),
            Ok(Probe::TooLarge) => Err(io::Error::new(io::ErrorKind::FileTooLarge, OVER_CAPACITY)),
            Ok(Probe::NoRoom) => Err(io::Error::new(io::ErrorKind::StorageFull, INSUFFICIENT_SPACE)),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => Err(error),
            Err(_) => Ok(None),
        }
    }

    pub fn create_record(&self) -> io::Result<CreatedRecord> {
        let original = dos(&self.source.path).ok_or_else(unsupported)?;
        let extension = original.extension().and_then(OsStr::to_str).unwrap_or("");
        if extension.encode_utf16().count() > 240 || extension.contains([':', '/', '\\']) {
            return Err(unsupported());
        }
        let deleted = now_filetime()?;
        let bytes = encode(&original, self.size, deleted)?;
        for _ in 0..64 {
            let name = item_name(deleted, self.source.id);
            let suffix = if extension.is_empty() {
                name
            } else {
                format!("{name}.{extension}")
            };
            let info_path = self.bin.file.path.join(format!("$I{suffix}"));
            let item_path = self.bin.file.path.join(format!("$R{suffix}"));
            if !matches!(fs::symlink_metadata(&item_path), Err(e) if e.kind() == io::ErrorKind::NotFound)
            {
                continue;
            }
            let mut handle = match mutations::create_rename_stage(&info_path) {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            };
            let built = (|| {
                handle.write_all(&bytes)?;
                handle.sync_all()?;
                crate::identity(&handle)
            })();
            let info_id = match built {
                Ok(id) => id,
                Err(e) => {
                    remove_info(&handle)?;
                    return Err(e);
                }
            };
            let receipt = Receipt {
                source: self.source.clone(),
                item: LocatedFile {
                    id: self.source.id,
                    path: item_path,
                },
                info: LocatedFile {
                    id: info_id,
                    path: info_path,
                },
                bin: self.bin.file.clone(),
                size: self.size,
                deleted,
                directory: self.directory,
            };
            return Ok(CreatedRecord {
                receipt,
                handle,
                remove_on_drop: true,
            });
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Recycle names could not be reserved",
        ))
    }

    pub fn bin_id(&self) -> FileId {
        self.bin.file.id
    }
}

pub struct RestoreLease {
    _bin: Bin,
    pub item: File,
    pub info: File,
}

impl Receipt {
    pub fn original_dos_path(&self) -> Option<PathBuf> {
        dos(&self.source.path)
    }

    /// Structural validation for checksummed durable receipts. Live checks also lease the bin.
    pub fn valid(&self) -> bool {
        let Some(original) = dos(&self.source.path) else {
            return false;
        };
        let Some(root) = drive_root(&original) else {
            return false;
        };
        let Some(sid) = user_sid() else {
            return false;
        };
        let expected = root.join("$Recycle.Bin").join(sid);
        let Some(item) = self.item.path.file_name().and_then(OsStr::to_str) else {
            return false;
        };
        let Some(info) = self.info.path.file_name().and_then(OsStr::to_str) else {
            return false;
        };
        !in_bin(&original)
            && self.deleted >= EPOCH_FILETIME
            && self.bin.path == expected
            && self.item.id == self.source.id
            && self.item.id.volume == self.bin.id.volume
            && self.info.id.volume == self.bin.id.volume
            && self.info.id != self.item.id
            && self.info.path.parent() == Some(&expected)
            && self.item.path.parent() == Some(&expected)
            && info
                .strip_prefix("$I")
                .zip(item.strip_prefix("$R"))
                .is_some_and(|(a, b)| a == b && valid_suffix(a))
    }

    pub fn verify(&self) -> io::Result<()> {
        self.leases(false).map(drop)
    }

    pub fn leases(&self, restoring: bool) -> io::Result<RestoreLease> {
        if !self.valid() {
            return Err(unsupported());
        }
        let root = drive_root(&self.source.path).ok_or_else(unsupported)?;
        let bin = Bin::open(&root)?;
        if bin.file != self.bin {
            return Err(unsupported());
        }
        let item = if restoring {
            mutations::mutation_lease(&self.item.path)?
        } else {
            OpenOptions::new()
                .access_mode(0)
                .share_mode(7)
                .custom_flags(BACKUP_NOFOLLOW)
                .open(&self.item.path)?
        };
        let facts = source_snapshot::read(&item)?;
        if facts.id != self.item.id
            || !recyclable(&item, facts.attributes)
            || (facts.attributes & 0x10 != 0) != self.directory
            || !handle_at(&item, &self.item.path)
        {
            return Err(unsupported());
        }
        let info = self.open_info(restoring)?;
        Ok(RestoreLease {
            _bin: bin,
            item,
            info,
        })
    }

    fn open_info(&self, remove: bool) -> io::Result<File> {
        let mut info = OpenOptions::new()
            .read(true)
            .access_mode(if remove { 0x8001_0000 } else { 0x8000_0000 })
            .share_mode(1)
            .custom_flags(0x0020_0000)
            .open(&self.info.path)?;
        let facts = source_snapshot::read(&info)?;
        if facts.id != self.info.id
            || facts.attributes & (UNSUPPORTED | 0x10) != 0
            || facts.links != 1
            || !handle_at(&info, &self.info.path)
        {
            return Err(unsupported());
        }
        let expected = encode(
            &dos(&self.source.path).ok_or_else(unsupported)?,
            self.size,
            self.deleted,
        )?;
        if facts.bytes != expected.len() as u64 {
            return Err(unsupported());
        }
        let mut bytes = vec![0; expected.len()];
        info.read_exact(&mut bytes)?;
        if bytes != expected {
            return Err(unsupported());
        }
        Ok(info)
    }
}

impl Bin {
    fn open(root: &Path) -> io::Result<Self> {
        let global = root.join("$Recycle.Bin");
        let path = global.join(user_sid().ok_or_else(unsupported)?);
        let parent = directory_lease(&global, UNSUPPORTED)?;
        let user = directory_lease(&path, UNSUPPORTED)?;
        let file = LocatedFile {
            id: crate::identity(&user)?,
            path,
        };
        Ok(Self {
            file,
            _root: parent,
            directory: user,
        })
    }
}

// Inspect only a no-follow handle. A volume mount and a junction share a tag,
// but only a junction has a drive-letter substitute path. Never walk either.
pub fn link_data(handle: &File) -> io::Result<Vec<u8>> {
    use windows::Win32::System::{IO::DeviceIoControl, Ioctl::FSCTL_GET_REPARSE_POINT};
    let mut bytes = vec![0u8; 16 * 1024];
    let mut written = 0;
    unsafe {
        DeviceIoControl(
            HANDLE(handle.as_raw_handle()), FSCTL_GET_REPARSE_POINT, None, 0,
            Some(bytes.as_mut_ptr().cast()), bytes.len() as u32, Some(&mut written), None,
        )
    }.map_err(io::Error::other)?;
    bytes.truncate(written as usize);
    if !supported_link(&bytes) {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported recycle link or volume mount"));
    }
    Ok(bytes)
}

fn supported_link(data: &[u8]) -> bool {
    if data.len() < 16 { return false; }
    let word = |i| u16::from_le_bytes([data[i], data[i + 1]]) as usize;
    if word(4) + 8 != data.len() { return false; }
    let tag = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
    let base = match tag {
        0xa000_000c => 20, // IO_REPARSE_TAG_SYMLINK
        0xa000_0003 => 16, // IO_REPARSE_TAG_MOUNT_POINT
        _ => return false,
    };
    let start = base + word(8);
    let length = word(10);
    if start % 2 != 0 || length == 0 || length % 2 != 0 || start + length > data.len() {
        return false;
    }
    if base == 20 { return true; }
    let path = &data[start..start + length];
    path.starts_with(b"\\\0?\0?\0\\\0") && path.len() >= 14 && path[8].is_ascii_alphabetic()
        && &path[9..14] == b"\0:\0\\\0"
}

// EFS is safe for a same-volume handle rename. The bin and $I metadata
// keep the stricter checks. Unknown reparse tags never enter this path.
fn recyclable(handle: &File, attributes: u32) -> bool {
    attributes & (UNSUPPORTED & !(ENCRYPTED | REPARSE)) == 0
        && (attributes & REPARSE == 0 || link_data(handle).is_ok())
}

fn directory_lease(path: &Path, denied: u32) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(3)
        .custom_flags(BACKUP_NOFOLLOW)
        .open(path)?;
    let facts = source_snapshot::read(&file)?;
    if facts.attributes & 0x10 == 0 || facts.attributes & denied != 0 {
        return Err(unsupported());
    }
    Ok(file)
}

fn within_capacity(total: u64, bytes: u64, maximum: u64) -> Option<u64> {
    total.checked_add(bytes).filter(|&size| size <= maximum)
}

fn tree_size(root: &Path, maximum: u64, cancel: &Cancel) -> io::Result<Option<u64>> {
    let mut stack = vec![(fs::read_dir(root)?, None::<File>)];
    let mut total = 0u64;
    while let Some((entries, _)) = stack.last_mut() {
        cancelled(cancel)?;
        let Some(entry) = entries.next() else {
            stack.pop();
            continue;
        };
        let entry = entry?;
        let meta = entry.metadata()?;
        let attributes = meta.file_attributes();
        if attributes & REPARSE != 0 {
            let link = crate::open_metadata(&entry.path())?;
            let current = source_snapshot::read(&link)?;
            if current.attributes & REPARSE == 0 || !recyclable(&link, current.attributes) {
                return Err(unsupported());
            }
            // Count the link itself below. Its target may be another drive or a cycle.
        } else if attributes & (UNSUPPORTED & !ENCRYPTED) != 0 {
            return Err(unsupported());
        } else if meta.is_dir() {
            let path = entry.path();
            let lease = directory_lease(&path, UNSUPPORTED & !ENCRYPTED)?;
            stack.push((fs::read_dir(path)?, Some(lease)));
            continue;
        }
        let Some(next) = within_capacity(total, meta.len(), maximum) else {
            return Ok(None);
        };
        total = next;
    }
    Ok(Some(total))
}

#[cfg(test)]
mod capacity_tests {
    use super::*;

    #[test]
    fn capacity_counts_the_whole_item_without_wrapping() {
        let gib = 1u64 << 30;
        assert_eq!(within_capacity(0, 0, 1), Some(0));
        assert_eq!(within_capacity(30 * gib, 70 * gib, 100 * gib), Some(100 * gib));
        assert_eq!(within_capacity(30 * gib, 70 * gib + 1, 100 * gib), None);
        assert_eq!(within_capacity(0, 128 * gib, 100 * gib), None);
        assert_eq!(within_capacity(u64::MAX, 1, u64::MAX), None);
        assert_eq!(within_capacity(101, 1, 100), None);
        assert_eq!(within_capacity(100, 1, 100), None);
        assert_eq!(within_capacity(99, 1, 100), Some(100));
    }

    #[test]
    fn capacity_walk_counts_nested_files_and_distinguishes_cancellation() {
        let root = std::env::temp_dir().join(format!("fm-capacity-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let nested = root.join("sub");
        fs::create_dir(&nested).unwrap();
        fs::write(root.join("a"), b"abc").unwrap();
        fs::write(nested.join("b"), b"1234").unwrap();
        let cancel = Cancel::default();
        assert_eq!(tree_size(&root, 7, &cancel).unwrap(), Some(7));
        assert_eq!(tree_size(&root, 6, &cancel).unwrap(), None);
        cancel.cancel();
        assert_eq!(tree_size(&root, 6, &cancel).unwrap_err().kind(), io::ErrorKind::Interrupted);
        fs::remove_file(nested.join("b")).unwrap();
        fs::remove_file(root.join("a")).unwrap();
        fs::remove_dir(nested).unwrap();
        fs::remove_dir(root).unwrap();
    }
}

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "Direct Recycle Bin placement or receipt is unavailable",
    )
}

fn cancelled(cancel: &Cancel) -> io::Result<()> {
    if cancel.is_cancelled() {
        Err(io::ErrorKind::Interrupted.into())
    } else {
        Ok(())
    }
}

pub fn handle_at(file: &File, expected: &Path) -> bool {
    let Some(actual) = crate::path_of_handle(file)
        .ok()
        .and_then(|path| dos(&path))
    else {
        return false;
    };
    let Some(expected) = dos(expected) else {
        return false;
    };
    if actual == expected {
        return true;
    }
    if !actual
        .to_str()
        .zip(expected.to_str())
        .is_some_and(|(found, requested)| found.eq_ignore_ascii_case(requested))
    {
        return false;
    }

    // Volumes can preserve different casing for the Recycle Bin directory.
    // Resolve the expected name and compare both the actual link and identity.
    let Ok(destination) = crate::open_metadata(&expected) else {
        return false;
    };
    let Ok(id) = crate::identity(file) else {
        return false;
    };
    crate::identity(&destination).ok() == Some(id)
        && crate::path_of_handle(&destination)
            .ok()
            .and_then(|path| dos(&path))
            .as_ref() == Some(&actual)
}

#[test]
fn renamed_download_is_found_under_a_recycle_directory_with_different_casing() {
    let scratch = std::env::temp_dir().join(format!(
        "fm-recycle-case-{}-{}",
        std::process::id(),
        now_filetime().unwrap(),
    ));
    let bin = scratch.join("$RECYCLE.BIN");
    fs::create_dir(&scratch).unwrap();
    fs::create_dir(&bin).unwrap();
    let original = scratch.join("download.fdownloading");
    fs::write(&original, b"isolated download fixture").unwrap();
    let intended = scratch.join("$Recycle.Bin").join("$RTEST01.fdownloading");
    let published = bin.join("$RTEST01.fdownloading");
    let lease = mutations::mutation_lease(&original).unwrap();
    mutations::rename_leased(&lease, &intended).unwrap();
    assert_ne!(dos(&crate::path_of_handle(&lease).unwrap()), dos(&intended));
    assert!(handle_at(&lease, &intended));
    assert!(handle_at(&lease, &published));
    assert!(!handle_at(&lease, &original));
    drop(lease);
    assert_eq!(fs::read(&published).unwrap(), b"isolated download fixture");
    fs::remove_file(published).unwrap();
    fs::remove_dir(bin).unwrap();
    fs::remove_dir(scratch).unwrap();
}

fn dos(path: &Path) -> Option<PathBuf> {
    let text = path.to_str()?.replace('/', "\\");
    let mut text = text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned();
    if !matches!(Path::new(&text).components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        || !Path::new(&text).is_absolute()
        || Path::new(&text)
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        || text.contains('\0')
    {
        return None;
    }
    text.get_mut(..1)?.make_ascii_uppercase();
    Some(PathBuf::from(text))
}

fn drive_root(path: &Path) -> Option<PathBuf> {
    let path = dos(path)?;
    let text = path.to_str()?;
    Some(PathBuf::from(text.get(..3)?))
}

fn in_bin(path: &Path) -> bool {
    path.components().any(|c| {
        c.as_os_str()
            .to_str()
            .is_some_and(|part| part.eq_ignore_ascii_case("$Recycle.Bin"))
    })
}

fn valid_suffix(value: &str) -> bool {
    value
        .get(..6)
        .is_some_and(|name| name.bytes().all(|c| c.is_ascii_alphanumeric()))
        && (value.len() == 6
            || value
                .get(6..)
                .is_some_and(|rest| rest.starts_with('.') && !rest.contains([':', '/', '\\'])))
}

fn now_filetime() -> io::Result<u64> {
    let ticks = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos()
        / 100;
    Ok(EPOCH_FILETIME + u64::try_from(ticks).map_err(io::Error::other)?)
}

fn item_name(time: u64, id: FileId) -> String {
    let sequence = NAME_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let mut value = time
        ^ id.object.rotate_left(19)
        ^ (std::process::id() as u64).rotate_left(41)
        ^ sequence.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    const CHARACTERS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    (0..6)
        .map(|_| {
            let character = CHARACTERS[(value % 36) as usize] as char;
            value /= 36;
            character
        })
        .collect()
}

fn encode(original: &Path, size: u64, deleted: u64) -> io::Result<Vec<u8>> {
    let path: Vec<_> = original.as_os_str().encode_wide().chain(Some(0)).collect();
    if path.len() > 32768 || path.len() < 2 {
        return Err(unsupported());
    }
    let mut bytes = Vec::with_capacity(28 + path.len() * 2);
    bytes.extend(FORMAT_VERSION.to_le_bytes());
    bytes.extend(size.to_le_bytes());
    bytes.extend(deleted.to_le_bytes());
    bytes.extend((path.len() as u32).to_le_bytes());
    bytes.extend(path.into_iter().flat_map(u16::to_le_bytes));
    Ok(bytes)
}

pub fn remove_info(file: &File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            (&raw const disposition).cast(),
            std::mem::size_of_val(&disposition) as u32,
        )
    }
    .map_err(io::Error::other)
}

fn user_sid() -> Option<&'static str> {
    USER_SID
        .get_or_init(|| {
            let mut token = HANDLE::default();
            unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.ok()?;
            let token = unsafe { Owned::new(token) };
            let mut length = 0;
            let _ = unsafe { GetTokenInformation(*token, TokenUser, None, 0, &mut length) };
            if length < std::mem::size_of::<TOKEN_USER>() as u32 || length > 4096 {
                return None;
            }
            let mut info = vec![0u64; (length as usize).div_ceil(8)];
            unsafe {
                GetTokenInformation(
                    *token,
                    TokenUser,
                    Some(info.as_mut_ptr().cast()),
                    length,
                    &mut length,
                )
            }
            .ok()?;
            let user = unsafe { &*info.as_ptr().cast::<TOKEN_USER>() };
            let mut sid = PWSTR::null();
            unsafe { ConvertSidToStringSidW(user.User.Sid, &mut sid) }.ok()?;
            let _memory = unsafe { Owned::new(HLOCAL(sid.0.cast())) };
            let text = unsafe { sid.to_string() }.ok()?;
            (text.starts_with("S-1-")
                && text
                    .bytes()
                    .skip(2)
                    .all(|b| b.is_ascii_digit() || b == b'-'))
            .then_some(text)
        })
        .as_deref()
}

fn trusted_bin(folder: &File) -> bool {
    use windows::Win32::Security::{
        Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
        OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    };
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let mut owner = PSID::default();
    // Use the leased directory handle, not a new open of the path.
    unsafe {
        if GetSecurityInfo(
            HANDLE(folder.as_raw_handle()), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION,
            Some(&mut owner), None, None, None, Some(&mut sd),
        ).ok().is_err() {
            return false;
        }
        let _descriptor = Owned::new(HLOCAL(sd.0));
        let mut sid = PWSTR::null();
        if owner.is_invalid() || ConvertSidToStringSidW(owner, &mut sid).is_err() {
            return false;
        }
        let _memory = Owned::new(HLOCAL(sid.0.cast()));
        sid.to_string().is_ok_and(|value| {
            value == "S-1-5-18" || value == "S-1-5-32-544" || user_sid() == Some(value.as_str())
        })
    }
}

fn policy_allows() -> io::Result<bool> {
    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        if dword(hive, KEY, "NoRecycleFiles")?.unwrap_or(0) != 0
            || dword(hive, KEY, "RecycleBinSize")?.is_some()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn capacity(volume: &str, moved_on: Option<&Path>) -> io::Result<(u64, bool)> {
    let start = volume.find('{').ok_or_else(unsupported)?;
    let end = volume
        .find('}')
        .filter(|end| *end > start)
        .ok_or_else(unsupported)?;
    let key = format!(
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{}",
        &volume[start..=end]
    );
    if dword(HKEY_CURRENT_USER, &key, "NukeOnDelete")?.unwrap_or(0) != 0 {
        return Err(unsupported());
    }
    if let Some(size) = dword(HKEY_CURRENT_USER, &key, "MaxCapacity")? {
        return (size != 0).then_some((u64::from(size) * 1024 * 1024, false)).ok_or_else(unsupported);
    }
    // A new drive can have an existing Windows bin and no custom quota.
    // Only use the fast path for small moves in this case. Leave all other
    // decisions to Windows. A disabled bin or failed policy read never gets here.
    let root = moved_on.ok_or_else(unsupported)?;
    let mut total = 0;
    unsafe {
        windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            &HSTRING::from(root.as_os_str()), None, Some(&mut total), None,
        )
    }.map_err(|_| unsupported())?;
    (total != 0).then_some(((total / 100).min(64 * 1024 * 1024), true)).ok_or_else(unsupported)
}

fn dword(hive: HKEY, key: &str, value: &str) -> io::Result<Option<u32>> {
    let mut data = 0u32;
    let mut length = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            hive,
            &HSTRING::from(key),
            &HSTRING::from(value),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut data).cast()),
            Some(&mut length),
        )
    };
    match status.0 {
        0 if length == std::mem::size_of::<u32>() as u32 => Ok(Some(data)),
        2 | 3 => Ok(None),
        _ => Err(unsupported()),
    }
}

pub fn notify(receipt: &Receipt, restored: bool) {
    let original = HSTRING::from(receipt.source.path.as_os_str());
    let event = match (restored, receipt.directory) {
        (true, true) => SHCNE_MKDIR,
        (true, false) => SHCNE_CREATE,
        (false, true) => SHCNE_RMDIR,
        (false, false) => SHCNE_DELETE,
    };
    unsafe {
        SHChangeNotify(
            event,
            SHCNF_PATHW | SHCNF_FLUSHNOWAIT,
            Some(original.as_ptr().cast()),
            None,
        );
        if let Ok(bin) = SHGetKnownFolderIDList(&FOLDERID_RecycleBinFolder, 0, None) {
            SHChangeNotify(
                SHCNE_UPDATEDIR,
                SHCNF_IDLIST | SHCNF_FLUSHNOWAIT,
                Some(bin.cast()),
                None,
            );
            CoTaskMemFree(Some(bin.cast()));
        }
    }
}
