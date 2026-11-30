//! Sample the file lengths and disk allocation of a store and its sidecars.
use std::{
    ffi::c_void,
    fs::{self, Metadata, OpenOptions},
    io,
    mem::size_of,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
};

// The writer builds in place, so current writes appear in the database or
// its sidecars. SQLite's shared OS-temp scratch is outside this measurement.
const STORE_FILES: [&str; 4] = [
    "filenames.sqlite",
    "filenames.sqlite-wal",
    "filenames.sqlite-shm",
    "filenames.sqlite-journal",
];
const REPARSE_POINT: u32 = 0x400;
const READ_ATTRIBUTES: u32 = 0x80;
const OPEN_REPARSE_POINT: u32 = 0x00200000;
const FILE_STANDARD_INFO_CLASS: i32 = 1;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct Usage {
    pub(super) allocated: Option<u64>,
    pub(super) logical: Option<u64>,
}

impl Usage {
    const EMPTY: Self = Self {
        allocated: Some(0),
        logical: Some(0),
    };

    fn add(self, other: Self) -> Self {
        Self {
            allocated: self.allocated.zip(other.allocated).and_then(|(a, b)| a.checked_add(b)),
            logical: self.logical.zip(other.logical).and_then(|(a, b)| a.checked_add(b)),
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct StandardInfo {
    allocation_size: i64,
    end_of_file: i64,
    number_of_links: u32,
    delete_pending: u8,
    directory: u8,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandleEx(
        file: *mut c_void,
        class: i32,
        buffer: *mut c_void,
        size: u32,
    ) -> i32;
}

pub(super) fn store_bytes(storage: &Path) -> Usage {
    match fs::symlink_metadata(storage) {
        Ok(metadata) if metadata.is_dir() && metadata.file_attributes() & REPARSE_POINT == 0 => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Usage::EMPTY,
        _ => return Usage::default(),
    }
    STORE_FILES.iter().fold(Usage::EMPTY, |usage, name| {
        usage.add(file_usage(&storage.join(name)))
    })
}

fn file_usage(path: &Path) -> Usage {
    // Open for metadata only with Windows' default read/write/delete sharing.
    let file = match OpenOptions::new()
        .access_mode(READ_ATTRIBUTES)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Usage::EMPTY,
        Err(_) => {
            return Usage {
                allocated: None,
                logical: fs::symlink_metadata(path).ok().as_ref().and_then(regular_file_length),
            }
        }
    };
    let Some(length) = file.metadata().ok().as_ref().and_then(regular_file_length) else {
        return Usage::default();
    };
    let mut info = StandardInfo::default();
    // Standard information returns both EOF and actual allocation, including
    // NTFS compression or sparse regions, from the same handle.
    let read = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FILE_STANDARD_INFO_CLASS,
            (&mut info as *mut StandardInfo).cast(),
            size_of::<StandardInfo>() as u32,
        )
    };
    if read == 0 {
        return Usage { allocated: None, logical: Some(length) };
    }
    Usage {
        allocated: u64::try_from(info.allocation_size).ok(),
        logical: Some(u64::try_from(info.end_of_file).unwrap_or(length)),
    }
}

fn regular_file_length(metadata: &Metadata) -> Option<u64> {
    (metadata.is_file() && metadata.file_attributes() & REPARSE_POINT == 0).then(|| metadata.len())
}
