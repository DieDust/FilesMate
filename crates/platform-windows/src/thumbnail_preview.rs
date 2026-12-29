//! On-demand native poster adapter, without creating a MediaPlayer.
use fm_contracts::LocatedFile;
use std::{io, os::windows::ffi::OsStrExt};
use windows::{
    Storage::{
        FileProperties::{ThumbnailMode, ThumbnailOptions, ThumbnailType},
        StorageFile,
        Streams::DataReader,
    },
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::HSTRING,
};

/// Types with a useful type-specific fallback even on a machine without CAD software.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CadKind {
    Part,
    Assembly,
    Drawing,
}

pub fn cad_kind(extension: &str) -> Option<CadKind> {
    use CadKind::*;
    // This runs per visible row as well as on the worker. Avoid a heap
    // allocation in large directories, including for non-CAD files.
    let mut buffer = [0u8; 10];
    let suffix = buffer.get_mut(..extension.len())?;
    suffix.copy_from_slice(extension.as_bytes());
    suffix.make_ascii_lowercase();
    Some(match std::str::from_utf8(suffix).ok()? {
        "sldprt" | "ipt" | "catpart" | "step" | "stp" | "iges" | "igs" | "stl"
        | "3mf" | "3dm" | "skp" => Part,
        "sldasm" | "iam" | "catproduct" => Assembly,
        "slddrw" | "dwg" | "dxf" | "idw" | "catdrawing" => Drawing,
        _ => return None,
    })
}

#[path = "thumbnail_association.rs"]
mod association;
pub use association::has_thumbnail_provider;

/// The shared thumbnail actor uses this once; interactive decoder threads are unaffected.
pub fn lower_background_priority() -> io::Result<()> {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) }
        .map_err(io::Error::other)
}
/// Shell may return a generic type icon when it cannot extract image content.
pub fn require_content(kind: ThumbnailType) -> io::Result<()> {
    if kind != ThumbnailType::Image {
        return Err(io::Error::other("Native thumbnail is not image content"));
    }
    Ok(())
}
pub fn render(file: &LocatedFile) -> io::Result<Vec<u8>> {
    render_at(file, 500)
}
pub fn render_at(file: &LocatedFile, edge: u32) -> io::Result<Vec<u8>> {
    if !(1..=500).contains(&edge) { return Err(io::Error::other("Invalid native poster size")); }
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED).map_err(io::Error::other)?;
    }
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe {
                RoUninitialize();
            }
        }
    }
    let _apartment = Apartment;
    let lease = crate::source_lease(&file.path, false)?;
    if crate::identity(&lease)? != file.id {
        return Err(io::Error::other("Poster identity changed"));
    }
    // StorageFile does not accept the Win32 verbatim prefix. Preserve raw UTF-16.
    let wide = file.path.as_os_str().encode_wide().collect::<Vec<_>>();
    let drive_prefix = &[92u16, 92, 63, 92];
    let unc_prefix = &[92u16, 92, 63, 92, 85, 78, 67, 92];
    let normal = if wide.starts_with(unc_prefix) {
        [vec![92, 92], wide[unc_prefix.len()..].to_vec()].concat()
    } else if wide.starts_with(drive_prefix) {
        wide[drive_prefix.len()..].to_vec()
    } else {
        wide
    };
    let name = HSTRING::from_wide(&normal);
    let stored = StorageFile::GetFileFromPathAsync(&name)
        .map_err(io::Error::other)?
        .get()
        .map_err(io::Error::other)?;
    let mut thumbnail = stored
        .GetThumbnailAsyncOverloadDefaultOptions(ThumbnailMode::SingleItem, edge)
        .map_err(io::Error::other)?
        .get()
        .map_err(io::Error::other)?;
    // A first lookup can return a large uncompressed BMP while populating the
    // Shell cache with the compact poster. Read that entry once, without
    // triggering a second extraction or relaxing the encoded reply budget.
    if thumbnail.Size().map_err(io::Error::other)? > 1_000_000 {
        let _ = thumbnail.Close();
        thumbnail = stored
            .GetThumbnailAsync(ThumbnailMode::SingleItem, edge, ThumbnailOptions::ReturnOnlyIfCached)
            .and_then(|op| op.get())
            .map_err(io::Error::other)?;
    }
    if let Err(error) = require_content(thumbnail.Type().map_err(io::Error::other)?) {
        let _ = thumbnail.Close();
        return Err(error);
    }
    let size = thumbnail.Size().map_err(io::Error::other)?;
    if size == 0 || size > 1_000_000 {
        let _ = thumbnail.Close();
        return Err(io::Error::other(
            "Native poster unavailable or exceeds budget",
        ));
    }
    let input = thumbnail.GetInputStreamAt(0).map_err(io::Error::other)?;
    let reader = DataReader::CreateDataReader(&input).map_err(io::Error::other)?;
    let loaded = reader
        .LoadAsync(size as u32)
        .map_err(io::Error::other)?
        .get()
        .map_err(io::Error::other)?;
    if loaded != size as u32 {
        return Err(io::Error::other("Incomplete native poster"));
    }
    let mut bytes = vec![0; size as usize];
    reader.ReadBytes(&mut bytes).map_err(io::Error::other)?;
    let _ = reader.Close();
    let _ = thumbnail.Close();
    // A path-based Shell adapter must verify the same identity after native lookup too.
    crate::verify(file)?;
    Ok(bytes)
}
/// Classify UNC paths and mapped Windows drives without opening the file.
pub fn network_volume(path: &std::path::Path) -> bool {
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(root)) = path.components().next() else { return false };
    match root.kind() {
        Prefix::UNC(..) | Prefix::VerbatimUNC(..) => true,
        #[cfg(windows)]
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
            use windows::{core::PCWSTR, Win32::Storage::FileSystem::GetDriveTypeW};
            let drive = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
            unsafe { GetDriveTypeW(PCWSTR(drive.as_ptr())) == 4 }
        }
        _ => false,
    }
}
