use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::OpenOptionsExt,
    os::windows::io::AsRawHandle,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use fm_office_preview::{DocumentKind, Request};
use windows::Win32::{
    Foundation::{FILETIME, HANDLE},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FileAttributeTagInfo, FileBasicInfo, GetFileInformationByHandle,
        GetFileInformationByHandleEx,
    },
};

use super::{Fault, Result};

pub(super) struct Snapshot {
    pub(super) path: PathBuf,
    version: Stamp,
}

#[derive(PartialEq, Eq)]
struct Stamp {
    volume: u64,
    object: u64,
    bytes: u64,
    modified: u64,
    changed: Option<i64>,
    cloud: bool,
}

fn stamp(file: &File) -> Result<Stamp> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let handle = HANDLE(file.as_raw_handle());
    unsafe { GetFileInformationByHandle(handle, &mut info) }.map_err(|error| Fault {
        event: "source_unavailable",
        ..Fault::com("source_identity", error)
    })?;
    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
        return Err(Fault::at("source_unavailable", "source_kind"));
    }
    let cloud = info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0;
    if cloud {
        let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
        unsafe {
            GetFileInformationByHandleEx(
                handle, FileAttributeTagInfo, (&mut tag as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
                std::mem::size_of_val(&tag) as u32,
            )
        }.map_err(|error| Fault::com("source_tag", error))?;
        if !is_cloud_tag(tag.ReparseTag) {
            return Err(Fault::at("source_unavailable", "source_kind"));
        }
    }
    let mut basic = FILE_BASIC_INFO::default();
    let change = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileBasicInfo,
            (&mut basic as *mut FILE_BASIC_INFO).cast(),
            std::mem::size_of::<FILE_BASIC_INFO>() as u32,
        )
    }
    .ok()
    .map(|()| basic.ChangeTime);
    let FILETIME {
        dwLowDateTime,
        dwHighDateTime,
    } = info.ftLastWriteTime;
    Ok(Stamp {
        volume: u64::from(info.dwVolumeSerialNumber),
        object: join(info.nFileIndexHigh, info.nFileIndexLow),
        bytes: join(info.nFileSizeHigh, info.nFileSizeLow),
        modified: join(dwHighDateTime, dwLowDateTime),
        changed: change,
        cloud,
    })
}

fn join(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

fn is_cloud_tag(tag: u32) -> bool {
    // Windows Cloud Files reserves CLOUD through CLOUD_F. These tags describe
    // data in the same file rather than a redirect to another file.
    tag & !0x0000_f000 == 0x9000_001a
}

fn open_source(path: &Path) -> Result<File> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
        || path
            .file_name()
            .is_none_or(|name| name.to_string_lossy().contains(':'))
    {
        return Err(Fault::at("source_unavailable", "source_path"));
    }
    let mut options = OpenOptions::new();
    options.read(true).share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0);
    let probe = options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .map_err(|error| Fault::io("source_unavailable", "source_open", error))?;
    let checked = stamp(&probe)?;
    if !checked.cloud { return Ok(probe); }
    // Open the contents through the Cloud Files filter after identifying the
    // placeholder. Confirm that the provider returned the same file.
    let source = options.custom_flags(0).open(path)
        .map_err(|error| Fault::io("source_unavailable", "cloud_open", error))?;
    let opened = stamp(&source)?;
    if (opened.volume, opened.object) != (checked.volume, checked.object) {
        return Err(Fault::at("source_changed", "cloud_identity"));
    }
    Ok(source)
}

impl Snapshot {
    pub(super) fn copy(request: &Request, kind: DocumentKind, stop: &AtomicBool) -> Result<Self> {
        let mut source = open_source(&request.source)?;
        let version = stamp(&source)?;
        let timestamp_ms = version.modified.saturating_sub(116_444_736_000_000_000) / 10_000;
        if (version.volume, version.object, version.bytes, timestamp_ms)
            != (
                request.volume,
                request.object,
                request.bytes,
                request.modified_ms,
            )
        {
            return Err(Fault::at("source_changed", "source_version"));
        }
        let path = request.snapshot_root.join(kind.snapshot_name());
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| Fault::io("error", "snapshot_create", error))?;
        let snapshot = Self { path, version };
        let copied = copy_expected(&mut source, &mut output, request.bytes, stop);
        drop(output);
        copied.map_err(|error| match error.kind() {
            io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidData => {
                Fault::io("source_changed", "snapshot_copy", error)
            }
            _ => Fault::io("error", "snapshot_copy", error),
        })?;
        if stamp(&source)? != snapshot.version {
            return Err(Fault::at("source_changed", "snapshot_version"));
        }
        snapshot.verify_source(request)?;
        Ok(snapshot)
    }

    pub(super) fn verify_source(&self, request: &Request) -> Result<()> {
        if stamp(&open_source(&request.source)?)? != self.version {
            return Err(Fault::at("source_changed", "source_reopened"));
        }
        Ok(())
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn copy_expected(
    source: &mut impl Read,
    target: &mut impl Write,
    mut remaining: u64,
    stop: &AtomicBool,
) -> io::Result<()> {
    let mut chunk = [0; 64 * 1024];
    while remaining > 0 {
        if stop.load(Ordering::Acquire) {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        let max = remaining.min(chunk.len() as u64) as usize;
        let count = source.read(&mut chunk[..max])?;
        if count == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        target.write_all(&chunk[..count])?;
        remaining -= count as u64;
    }
    if source.read(&mut chunk[..1])? != 0 {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    Ok(())
}
