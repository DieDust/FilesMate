use super::{Result, error, state::valid_path};
use fm_contracts::{FileId, LocatedFile};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path},
};

#[repr(C)]
#[derive(Default)]
struct Information {
    attributes: u32,
    creation: [u32; 2],
    access: [u32; 2],
    write: [u32; 2],
    volume: u32,
    size_high: u32,
    size_low: u32,
    links: u32,
    index_high: u32,
    index_low: u32,
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandle(handle: *mut std::ffi::c_void, info: *mut Information) -> i32;
    fn GetFileType(handle: *mut std::ffi::c_void) -> u32;
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Witness {
    pub file: LocatedFile,
    pub creation_ticks: u64,
    pub is_directory: bool,
}
impl Witness {
    pub fn validate(&self) -> Result<()> {
        valid_path(&self.file.path)?;
        if self.creation_ticks == 0 || self.file.id.object == 0 {
            return Err("Unreliable identity witness".into());
        }
        Ok(())
    }
}
pub struct IdentityLease {
    witness: Witness,
    file: File,
    _ancestors: Vec<File>,
}
fn open(path: &Path, ancestor: bool) -> Result<File> {
    valid_path(path)?;
    for part in path.components() {
        if let Component::Prefix(prefix) = part {
            use std::path::Prefix;
            if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::UNC(_, _)) {
                return Err("Device/verbatim namespace is not a migration choice".into());
            }
        }
        if let Component::Normal(value) = part {
            use std::os::windows::ffi::OsStrExt;
            if value.encode_wide().any(|unit| unit == b':' as u16) {
                return Err("Alternate stream is not a migration choice".into());
            }
        }
    }
    OpenOptions::new()
        .access_mode(0x80)
        .share_mode(if ancestor { 3 } else { 1 })
        .custom_flags(0x02000000 | 0x00200000)
        .open(path)
        .map_err(error)
}
fn information(file: &File) -> Result<Information> {
    let handle = file.as_raw_handle();
    let mut info = Information::default();
    if unsafe { GetFileType(handle) } != 1
        || unsafe { GetFileInformationByHandle(handle, &mut info) } == 0
    {
        return Err("Ordinary disk identity metadata unavailable".into());
    }
    if info.attributes & (0x400 | 0x40) != 0 {
        return Err("Reparse/device migration choice rejected".into());
    }
    if info.attributes & 0x10 == 0 && info.links != 1 {
        return Err("Hard-linked migration choice requires separate review".into());
    }
    Ok(info)
}
fn witness(path: &Path, file: &File) -> Result<Witness> {
    let info = information(file)?;
    let result = Witness {
        file: LocatedFile {
            path: path.to_owned(),
            id: FileId {
                volume: info.volume as u64,
                object: ((info.index_high as u64) << 32) | info.index_low as u64,
            },
        },
        creation_ticks: ((info.creation[1] as u64) << 32) | info.creation[0] as u64,
        is_directory: info.attributes & 0x10 != 0,
    };
    result.validate()?;
    Ok(result)
}
impl IdentityLease {
    /// Capture is only a *proposal*. It never proves continuity with an old path.
    /// Ancestors deny delete sharing; target denies write/delete until drop.
    pub fn capture(selected: &LocatedFile) -> Result<Self> {
        valid_path(&selected.path)?;
        let mut ancestors: Vec<_> = selected
            .path
            .parent()
            .ok_or("Choice has no parent")?
            .ancestors()
            .collect();
        if ancestors.len() > 128 {
            return Err("Migration ancestor budget exceeded".into());
        }
        ancestors.reverse();
        let mut leases = Vec::new();
        for ancestor in ancestors {
            let file = open(ancestor, true)?;
            if information(&file)?.attributes & 0x10 == 0 {
                return Err("Migration ancestor is not an ordinary directory".into());
            }
            leases.push(file);
        }
        let file = open(&selected.path, false)?;
        let captured = witness(&selected.path, &file)?;
        if captured.file.id != selected.id {
            return Err("Selected path now names another identity; confirm a fresh choice".into());
        }
        Ok(Self {
            witness: captured,
            file,
            _ancestors: leases,
        })
    }
    pub fn captured(&self) -> &Witness {
        &self.witness
    }
    pub fn check(&self) -> Result<()> {
        if witness(&self.witness.file.path, &self.file)? != self.witness {
            return Err("Confirmed target metadata changed".into());
        }
        Ok(())
    }
    pub fn reopen(expected: &Witness) -> Result<Self> {
        expected.validate()?;
        let lease = Self::capture(&expected.file)?;
        if lease.witness != *expected {
            return Err(
                "Bookmark identity or creation time changed; retain for confirmation".into(),
            );
        }
        Ok(lease)
    }
}
pub(super) fn directories(path: &Path) -> Result<Vec<File>> {
    valid_path(path)?;
    let mut paths: Vec<_> = path.ancestors().collect();
    if paths.len() > 128 {
        return Err("Migration directory budget exceeded".into());
    }
    paths.reverse();
    let mut leases = Vec::new();
    for path in paths {
        let file = open(path, true)?;
        if information(&file)?.attributes & 0x10 == 0 {
            return Err("Migration storage ancestor is not a directory".into());
        }
        leases.push(file);
    }
    Ok(leases)
}
pub(super) fn ordinary_file(file: &File) -> Result<()> {
    if information(file)?.attributes & 0x10 != 0 {
        return Err("Migration state is not a file".into());
    }
    Ok(())
}
