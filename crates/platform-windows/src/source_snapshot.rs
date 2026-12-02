//! Read-only facts from one file handle; no path reopening or source mutation.
use crate::*;
use std::path::{Component, Prefix};
use windows::{
    Win32::{
        Foundation::FILETIME,
        Storage::FileSystem::{FILE_TYPE_DISK, GetDriveTypeW, GetFileType},
    },
    core::PCWSTR,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Facts {
    pub id: FileId,
    pub bytes: u64,
    pub created_100ns: u64,
    pub modified_100ns: u64,
    pub attributes: u32,
    pub links: u32,
}

/// Capture identity, attributes and full-resolution timestamps together.
pub fn read_path(path: &Path) -> io::Result<Facts> {
    read(&open_metadata(path)?)
}

pub fn read(file: &File) -> io::Result<Facts> {
    let handle = HANDLE(file.as_raw_handle());
    if unsafe { GetFileType(handle) } != FILE_TYPE_DISK {
        return Err(io::Error::other("Snapshot requires a disk file"));
    }
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle, &mut info) }.map_err(metadata_windows_error)?;
    let ticks =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    Ok(Facts {
        id: FileId {
            volume: u64::from(info.dwVolumeSerialNumber),
            object: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        },
        bytes: (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow),
        created_100ns: ticks(info.ftCreationTime),
        modified_100ns: ticks(info.ftLastWriteTime),
        attributes: info.dwFileAttributes,
        links: info.nNumberOfLinks,
    })
}
pub fn local_fixed_path(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return false;
    };
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == 3 }
}
