use std::{
    fs::{self, File, OpenOptions},
    io::Read,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    ptr,
    sync::LazyLock,
};

use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde::Deserialize;
use windows::Win32::{
    Foundation::{GENERIC_READ, HANDLE, HLOCAL, LocalFree},
    Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
        Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
        CreateWellKnownSid, DACL_SECURITY_INFORMATION, EqualSid, GetAce,
        GetSecurityDescriptorControl, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
        SE_DACL_PROTECTED, TOKEN_USER, WinBuiltinAdministratorsSid, WinCreatorOwnerSid,
        WinLocalSystemSid,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FILE_TYPE_DISK, FileDispositionInfo, FileIdInfo,
        GetFileInformationByHandle, GetFileInformationByHandleEx, GetFileType, READ_CONTROL,
        SetFileInformationByHandle,
    },
    System::Threading::GetCurrentProcess,
};

use crate::{
    ownership::{full_path, same_path, sha_bytes},
    process::token_user,
};

const PREFIX: &str = "index-output-container-";
const CACHE_PREFIX: u64 = 0x0000_0058_4449_4C53;
const DELTA_PREFIX: u32 = 0x3144_4D46;
const NONCE: &str = "[0-9a-f]{32}";
const SUPPORT_FILES: &[&str] = &[
    "OUTPUT-NONCE",
    "current.source.json",
    "current.compound.source.json",
    "inflight-ledger.json",
    "ownership-ledger.json",
    "snapshot-write-budget.json",
    "snapshot-write-policy.json",
    "writer.lock",
    "session-writer.lock",
    "index-storage.lock",
];
static CACHE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"\A(?:{NONCE}\.(?:idx(?:\.tmp)?|delta)|retired-{NONCE}\.idx)\z"
    ))
    .unwrap()
});
static SUPPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(concat!(
        r"\A(?:{0}\.(?:idx\.source\.json|delta\.(?:source|provenance)\.json|compound\.pending|write-proof)",
        r"|retired-{0}\.idx\.source\.json|ownership-{0}(?:-{0})?\.json",
        r"|(?:ownership-pending|ownership-archive|inflight-pending|snapshot-budget-pending)-{0}\.json",
        r"|commit-{0}\.pending|retirement-{0}(?:\.intent|\.outcome|-recovery-{0})?\.json",
        r"|snapshot-budget-reservation-[0-9]+\.json)\z"), NONCE)).unwrap()
});

#[derive(Deserialize)]
struct Identity {
    path: PathBuf,
    serial64: u64,
    id: String,
}

#[derive(Deserialize)]
struct Receipt {
    storage: Identity,
    parent: Identity,
    nonce: String,
}

// Cleanup is opportunistic. An inaccessible or unqualified cache never prevents installation.
pub(crate) fn retire(profile: &Path, fixture: Option<&Path>) {
    let settings = profile.join("settings-v1");
    let Ok(_pins) = pin_directories(&settings) else {
        return;
    };
    let Ok(owner) = token_user(unsafe { GetCurrentProcess() }) else {
        return;
    };
    let owner_sid = unsafe { owner.as_ptr().cast::<TOKEN_USER>().read().User.Sid };
    if let Ok(entries) = fs::read_dir(settings) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(PREFIX) && name.ends_with(".json") {
                let result = retire_container(&entry.path(), owner_sid, fixture);
                if let Err(error) = result {
                    eprintln!("Legacy index cache retained: {error:#}");
                }
            }
        }
    }
}

const NATIVE_NAMESPACE: &str = "native-filenames-v1";
const RETIRED_NATIVE_DIRS: [&str; 3] = ["compact-product-v1", "search-v4", "search-v4-fresh-r08"];
const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";
const NATIVE_INDEX_APP_ID: i32 = 0x464d_4e49; // "FMNI"
const CURRENT_NATIVE_FORMAT_VERSION: i32 = 9;
const NATIVE_COMPANIONS: [&str; 3] = [
    "filenames.sqlite-wal",
    "filenames.sqlite-shm",
    "filenames.sqlite-journal",
];

/// Opportunistically delete obsolete pre-v8 native filename indexes and retired
/// legacy index directories under `<profile>\data` during install/upgrade so
/// upgraded installs immediately reclaim old index space and rebuild fresh v8.
pub(crate) fn retire_obsolete_native_indexes(profile: &Path) {
    let data = profile.join("data");
    if pin_directories(&data).is_err() {
        return;
    }
    for name in RETIRED_NATIVE_DIRS {
        let dir = data.join(name);
        if open(&dir, true, FILE_READ_ATTRIBUTES.0).is_ok() {
            let _ = fs::remove_dir_all(&dir);
        }
    }
    let namespace = data.join(NATIVE_NAMESPACE);
    if open(&namespace, true, FILE_READ_ATTRIBUTES.0).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(&namespace) else {
        return;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if open(&dir, true, FILE_READ_ATTRIBUTES.0).is_err() {
            continue;
        }
        if retire_obsolete_store_dir(&dir).is_ok() {
            let _ = fs::remove_dir(&dir);
        }
    }
}

fn retire_obsolete_store_dir(dir: &Path) -> Result<()> {
    let db_path = dir.join("filenames.sqlite");
    let mut main = open_exclusive(&db_path, GENERIC_READ.0 | DELETE.0)?;
    let mut header = [0u8; 100];
    main.read_exact(&mut header)?;
    let user_version = i32::from_be_bytes([header[60], header[61], header[62], header[63]]);
    let app_id = i32::from_be_bytes([header[68], header[69], header[70], header[71]]);
    ensure!(
        &header[0..16] == SQLITE_MAGIC
            && app_id == NATIVE_INDEX_APP_ID
            && user_version < CURRENT_NATIVE_FORMAT_VERSION,
        "Not an obsolete FilesMate native index"
    );
    let mut to_delete = Vec::with_capacity(4);
    for name in NATIVE_COMPANIONS {
        let sidecar = dir.join(name);
        if let Ok(file) = open_exclusive(&sidecar, DELETE.0) {
            to_delete.push(file);
        }
    }
    to_delete.push(main);
    for file in &to_delete {
        let disposition = FILE_DISPOSITION_INFO {
            DeleteFile: true.into(),
        };
        unsafe {
            SetFileInformationByHandle(
                HANDLE(file.as_raw_handle()),
                FileDispositionInfo,
                (&raw const disposition).cast(),
                std::mem::size_of_val(&disposition) as u32,
            )?;
        }
    }
    Ok(())
}

fn open_exclusive(path: &Path, access: u32) -> Result<File> {
    let file = OpenOptions::new()
        .access_mode(access)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .share_mode(0)
        .open(path)?;
    let handle = HANDLE(file.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe {
        ensure!(
            GetFileType(handle) == FILE_TYPE_DISK,
            "The index file is not on disk"
        );
        GetFileInformationByHandle(handle, &mut info)?;
    }
    ensure!(
        info.dwFileAttributes & 0x400 == 0
            && info.dwFileAttributes & 0x10 == 0
            && info.nNumberOfLinks == 1,
        "The index file is a link or directory"
    );
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_sqlite_header(app_id: i32, user_version: i32) -> [u8; 100] {
        let mut buf = [0u8; 100];
        buf[0..16].copy_from_slice(SQLITE_MAGIC);
        buf[60..64].copy_from_slice(&user_version.to_be_bytes());
        buf[68..72].copy_from_slice(&app_id.to_be_bytes());
        buf
    }

    #[test]
    fn retires_obsolete_native_stores_and_preserves_current_v9_and_foreign_dbs() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        let ns = data.join(NATIVE_NAMESPACE);
        let v6_dir = ns.join("old-v6");
        let v7_dir = ns.join("old-v7");
        let v8_dir = ns.join("old-v8");
        let v9_dir = ns.join("current-v9");
        let foreign_dir = ns.join("other-app");
        let retired_dir = data.join("compact-product-v1");
        for d in [&v6_dir, &v7_dir, &v8_dir, &v9_dir, &foreign_dir, &retired_dir] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(
            v6_dir.join("filenames.sqlite"),
            fake_sqlite_header(NATIVE_INDEX_APP_ID, 6),
        )
        .unwrap();
        fs::write(v6_dir.join("filenames.sqlite-wal"), b"wal").unwrap();
        fs::write(
            v7_dir.join("filenames.sqlite"),
            fake_sqlite_header(NATIVE_INDEX_APP_ID, 7),
        )
        .unwrap();
        fs::write(
            v8_dir.join("filenames.sqlite"),
            fake_sqlite_header(NATIVE_INDEX_APP_ID, 8),
        )
        .unwrap();
        fs::write(
            v9_dir.join("filenames.sqlite"),
            fake_sqlite_header(NATIVE_INDEX_APP_ID, CURRENT_NATIVE_FORMAT_VERSION),
        )
        .unwrap();
        fs::write(
            foreign_dir.join("filenames.sqlite"),
            fake_sqlite_header(0x1234_5678, 3),
        )
        .unwrap();
        fs::write(retired_dir.join("stale.bin"), b"stale").unwrap();

        retire_obsolete_native_indexes(temp.path());

        assert!(!v6_dir.exists(), "v6 store and empty folder must be deleted");
        assert!(!v7_dir.exists(), "v7 store and empty folder must be deleted");
        assert!(!v8_dir.exists(), "v8 store and empty folder must be deleted");
        assert!(!retired_dir.exists(), "retired directory must be deleted");
        assert!(
            v9_dir.join("filenames.sqlite").exists(),
            "current v9 store must be preserved"
        );
        assert!(
            foreign_dir.join("filenames.sqlite").exists(),
            "non-FilesMate sqlite file must be preserved"
        );
    }
}

fn retire_container(path: &Path, owner: PSID, fixture: Option<&Path>) -> Result<()> {
    let file = open(path, false, GENERIC_READ.0)?;
    let mut bytes = Vec::new();
    (&file).take(16385).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 16384,
        "The legacy index receipt exceeded its limit"
    );
    let receipt: Receipt = serde_json::from_slice(&bytes)?;
    let storage = exact_local(&receipt.storage.path)?;
    let parent = exact_local(&receipt.parent.path)?;
    ensure!(
        nonce(&receipt.nonce)
            && parent
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(nonce)
            && parent
                .parent()
                .is_some_and(|path| same_path(path, &storage)),
        "Invalid private legacy cache binding"
    );
    if let Some(root) = fixture {
        ensure!(
            parent.ancestors().skip(1).any(|path| same_path(path, root)),
            "The cache escaped its QA fixture"
        );
    }
    ensure!(
        (1..=39).contains(&receipt.storage.id.len())
            && receipt.storage.id.bytes().all(|byte| byte.is_ascii_digit()),
        "Invalid legacy cache identity"
    );
    let binding = format!("[{},\"{}\"]", receipt.storage.serial64, receipt.storage.id);
    let expected = format!("{PREFIX}{}.json", sha_bytes(binding.as_bytes()));
    ensure!(
        path.file_name().and_then(|name| name.to_str()) == Some(&expected),
        "The legacy cache receipt has an unexpected name"
    );
    let pins = pin_directories(&parent)?;
    let container = pins.last().context("Missing private cache directory")?;
    require_identity(&pins[pins.len() - 2], &receipt.storage)?;
    require_identity(container, &receipt.parent)?;
    require_private(container, owner, true)?;
    ensure!(
        read_nonce(&parent.join("OUTPUT-NONCE"))? == receipt.nonce
            && read_nonce(&parent.join("INDEX-CONTAINER-V1"))? == receipt.nonce,
        "The legacy index container identity changed"
    );
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() && entry.file_name().to_str().is_some_and(nonce) {
            if let Err(error) = retire_source(&entry.path(), owner) {
                eprintln!("Legacy index source retained: {error:#}");
            }
        }
    }
    Ok(())
}

fn retire_source(path: &Path, owner: PSID) -> Result<()> {
    let directory = open(path, true, FILE_READ_ATTRIBUTES.0 | READ_CONTROL.0)?;
    require_private(&directory, owner, true)?;
    ensure!(
        nonce(&read_nonce(&path.join("OUTPUT-NONCE"))?),
        "The legacy index directory nonce is invalid"
    );
    let mut pins = Vec::new();
    let mut caches = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name
            .to_str()
            .context("The cache file name needs to use Unicode")?;
        let cache = CACHE.is_match(name);
        ensure!(
            cache || SUPPORT_FILES.contains(&name) || SUPPORT.is_match(name),
            "Found an unrecognized file in the old cache"
        );
        let mut file = open(
            &entry.path(),
            false,
            GENERIC_READ.0 | if cache { DELETE.0 | READ_CONTROL.0 } else { 0 },
        )?;
        if cache {
            require_private(&file, owner, false)?;
            if name.ends_with(".delta") {
                let mut header = [0u8; 4];
                file.read_exact(&mut header)?;
                ensure!(
                    u32::from_le_bytes(header) == DELTA_PREFIX,
                    "Unknown legacy index delta format"
                );
            } else {
                let mut header = [0u8; 8];
                file.read_exact(&mut header)?;
                ensure!(
                    u64::from_le_bytes(header) == CACHE_PREFIX,
                    "Unknown legacy index format"
                );
            }
            caches.push(file);
        } else {
            pins.push(file);
        }
    }
    // Disposition through the pinned handles never interprets directory entries as deletion targets.
    for file in &caches {
        let disposition = FILE_DISPOSITION_INFO {
            DeleteFile: true.into(),
        };
        unsafe {
            SetFileInformationByHandle(
                HANDLE(file.as_raw_handle()),
                FileDispositionInfo,
                (&raw const disposition).cast(),
                std::mem::size_of_val(&disposition) as u32,
            )?;
        }
    }
    Ok(())
}

fn nonce(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && s.bytes().any(|b| b != b'0')
}

fn read_nonce(path: &Path) -> Result<String> {
    let mut file = open(path, false, GENERIC_READ.0)?;
    ensure!(
        file.metadata()?.len() == 32,
        "Invalid private cache nonce length"
    );
    let mut bytes = [0u8; 32];
    file.read_exact(&mut bytes)?;
    Ok(String::from_utf8(bytes.to_vec())?)
}

fn exact_local(path: &Path) -> Result<PathBuf> {
    let raw = path
        .to_str()
        .context("The legacy index path needs to use Unicode")?;
    let full = full_path(path)?;
    ensure!(
        raw.as_bytes().get(1..3) == Some(b":\\")
            && !raw[2..].contains(':')
            && raw.eq_ignore_ascii_case(&full.to_string_lossy()),
        "Invalid legacy local path"
    );
    Ok(full)
}

fn pin_directories(root: &Path) -> Result<Vec<File>> {
    let mut directories: Vec<_> = root.ancestors().collect();
    directories.reverse();
    directories
        .into_iter()
        .map(|path| open(path, true, FILE_READ_ATTRIBUTES.0 | READ_CONTROL.0))
        .collect()
}

fn open(path: &Path, directory: bool, access: u32) -> Result<File> {
    let file = OpenOptions::new()
        .access_mode(access)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .share_mode(FILE_SHARE_READ.0 | if directory { FILE_SHARE_WRITE.0 } else { 0 })
        .open(path)?;
    let handle = HANDLE(file.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe {
        ensure!(
            GetFileType(handle) == FILE_TYPE_DISK,
            "The legacy cache is not on disk"
        );
        GetFileInformationByHandle(handle, &mut info)?;
    }
    ensure!(
        info.dwFileAttributes & 0x400 == 0
            && (info.dwFileAttributes & 0x10 != 0) == directory
            && (directory || info.nNumberOfLinks == 1),
        "The legacy cache object is a link or has an unexpected type"
    );
    Ok(file)
}

fn require_identity(file: &File, expected: &Identity) -> Result<()> {
    let mut info = FILE_ID_INFO::default();
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileIdInfo,
            (&raw mut info).cast(),
            std::mem::size_of_val(&info) as u32,
        )?;
    }
    ensure!(
        info.VolumeSerialNumber == expected.serial64
            && u128::from_le_bytes(info.FileId.Identifier).to_string() == expected.id,
        "The legacy index storage identity changed"
    );
    Ok(())
}

struct Descriptor(PSECURITY_DESCRIPTOR);

impl Drop for Descriptor {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = LocalFree(Some(HLOCAL(self.0.0)));
            }
        }
    }
}

fn require_private(file: &File, owner: PSID, protected: bool) -> Result<()> {
    let mut file_owner = PSID::default();
    let mut dacl: *mut ACL = ptr::null_mut();
    let mut descriptor = Descriptor(PSECURITY_DESCRIPTOR::default());
    unsafe {
        GetSecurityInfo(
            HANDLE(file.as_raw_handle()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut file_owner),
            None,
            Some(&mut dacl),
            None,
            Some(&mut descriptor.0),
        )
        .ok()?;
        ensure!(
            !dacl.is_null() && EqualSid(file_owner, owner).is_ok(),
            "Legacy cache ACL ownership changed"
        );
        let (mut control, mut revision) = (0, 0);
        GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision)?;
        ensure!(
            !protected || control & SE_DACL_PROTECTED.0 != 0,
            "The legacy cache directory inherits access rules"
        );
        let allowed = [
            WinLocalSystemSid,
            WinBuiltinAdministratorsSid,
            WinCreatorOwnerSid,
        ];
        for i in 0..u32::from((*dacl).AceCount) {
            let mut ace = ptr::null_mut();
            GetAce(dacl, i, &mut ace)?;
            let kind = (*ace.cast::<ACE_HEADER>()).AceType;
            ensure!(
                matches!(kind, 0 | 1),
                "Unsupported legacy cache access entry"
            );
            if kind == 1 {
                continue;
            }
            let sid = PSID((&raw mut (*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart).cast());
            let mut is_private = EqualSid(sid, owner).is_ok();
            for identity in allowed {
                let mut data = [0u32; 17];
                let mut size = std::mem::size_of_val(&data) as u32;
                let known = PSID(data.as_mut_ptr().cast());
                CreateWellKnownSid(identity, None, Some(known), &mut size)?;
                is_private |= EqualSid(sid, known).is_ok();
            }
            ensure!(
                is_private,
                "A legacy cache file is shared with another user"
            );
        }
    }
    Ok(())
}
