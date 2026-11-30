//! Bounded local image attachments, executed by the existing preview worker.
//! No URL loader, HTML/SVG interpreter or UI-thread decoding is involved.
use crate::model::markdown::{BlockKind, Document, ImageAsset, SpanKind, MAX_MODEL_BYTES};
use fm_contracts::Cancel;
use std::{fs::File, io::{self, Cursor, Read}, path::{Component, Path, PathBuf}, sync::Arc};

pub const MAX_IMAGES: usize = 4;
pub const MAX_COMPRESSED_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_IMAGE_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_DECODED_BYTES: usize = 768 * 1024;
pub const DISPLAY_EDGE: u32 = 256;

fn relative_path(value: &str) -> Option<PathBuf> {
    // Markdown commonly URL-encodes spaces in relative filenames. Decode only
    // that harmless form; do not decode separators, traversal or URI delimiters.
    let value = value.replace("%20", " ");
    // Reject URI schemes, drive/UNC paths, ADS, ambiguous Windows names and URL escapes.
    if value.is_empty() || value.len() > 2048 || value.chars().any(|c| c.is_control())
        || value.contains([':', '%', '?', '#', '<', '>', '"', '|'])
        || value.starts_with(['/', '\\']) { return None; }
    let path = PathBuf::from(value.replace('\\', "/"));
    if path.components().count() > 16 { return None; }
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::Normal(name) => {
                let text = name.to_str()?;
                let stem = text.split('.').next()?.to_ascii_uppercase();
                if text.ends_with([' ', '.']) || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                    || (stem.starts_with("COM") || stem.starts_with("LPT"))
                        && stem.as_bytes().get(3).is_some_and(u8::is_ascii_digit) { return None; }
            }
            _ => return None,
        }
    }
    Some(path)
}

#[cfg(windows)]
fn local_drive(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let Some(Component::Prefix(prefix)) = path.components().next() else { return false; };
    let letter = match prefix.kind() {
        std::path::Prefix::Disk(letter) | std::path::Prefix::VerbatimDisk(letter) => letter,
        _ => return false,
    };
    #[link(name = "kernel32")]
    unsafe extern "system" { fn GetDriveTypeW(root: *const u16) -> u32; }
    let root: Vec<u16> = PathBuf::from(format!("{}:\\", letter as char)).as_os_str().encode_wide().chain(Some(0)).collect();
    matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6)
}

#[cfg(windows)]
fn guarded_source(base: &Path, relative: &Path, cancel: &Cancel) -> io::Result<(File, Vec<File>)> {
    use std::os::windows::fs::MetadataExt;
    if !local_drive(base) { return Err(io::Error::other("non-local image root")); }
    // Hold every directory with no delete-sharing. Reject reparse ancestors before use.
    let mut path = PathBuf::new();
    let mut guards = Vec::new();
    for component in base.components() {
        if cancel.is_cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
        path.push(component.as_os_str());
        if path.is_absolute() {
            if guards.len() >= 64 { return Err(io::Error::other("image path depth budget")); }
            let lease = fm_platform_windows::directory_lease(&path)?;
            if lease.metadata()?.file_attributes() & 0x400 != 0 { return Err(io::Error::other("reparse image ancestor")); }
            guards.push(lease);
        }
    }
    let root = fm_platform_windows::path_of_handle(guards.last().ok_or_else(|| io::Error::other("image root missing"))?)?;
    for component in relative.components() {
        if matches!(component, Component::CurDir) { continue; }
        path.push(component.as_os_str());
        if path == base.join(relative) { break; }
        let lease = fm_platform_windows::directory_lease(&path)?;
        if lease.metadata()?.file_attributes() & 0x400 != 0 { return Err(io::Error::other("reparse image directory")); }
        guards.push(lease);
    }
    let source = fm_platform_windows::source_lease(&path, false)?;
    let metadata = source.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & 0x400 != 0
        || !fm_platform_windows::path_of_handle(&source)?.starts_with(root) {
        return Err(io::Error::other("image escaped verified document directory"));
    }
    Ok((source, guards))
}

#[cfg(not(windows))]
fn guarded_source(_: &Path, _: &Path, _: &Cancel) -> io::Result<(File, Vec<File>)> {
    Err(io::Error::other("local image lease adapter unavailable"))
}

fn thumbnail(mut source: File, cancel: &Cancel, remaining: &mut u64) -> io::Result<(u32, u32, Vec<u8>)> {
    let size = source.metadata()?.len();
    if size == 0 || size > MAX_IMAGE_BYTES || size > *remaining { return Err(io::Error::other("image byte budget")); }
    // Charge attempts too, so malformed/rejected files cannot bypass the document read cap.
    *remaining -= size;
    let mut bytes = Vec::with_capacity(size as usize);
    let mut chunk = [0; 8192];
    while bytes.len() <= size as usize {
        if cancel.is_cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
        let available = (size as usize + 1 - bytes.len()).min(chunk.len());
        let count = source.read(&mut chunk[..available])?;
        if count == 0 { break; }
        bytes.extend_from_slice(&chunk[..count]);
    }
    if bytes.len() as u64 != size { return Err(io::Error::other("image changed during read")); }
    let format = image::guess_format(&bytes).map_err(io::Error::other)?;
    if !matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::Gif
        | image::ImageFormat::WebP | image::ImageFormat::Bmp) { return Err(io::Error::other("image format disabled")); }
    let (width, height) = image::ImageReader::with_format(Cursor::new(&bytes), format).into_dimensions().map_err(io::Error::other)?;
    if width == 0 || height == 0 || width as u64 * height as u64 > 2 * 1024 * 1024 { return Err(io::Error::other("image pixel budget")); }
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192); limits.max_image_height = Some(8192); limits.max_alloc = Some(24 * 1024 * 1024);
    reader.limits(limits);
    let thumbnail = reader.decode().map_err(io::Error::other)?.thumbnail(DISPLAY_EDGE, DISPLAY_EDGE).to_rgba8();
    if cancel.is_cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
    let (width, height) = thumbnail.dimensions();
    let mut bgra = thumbnail.into_raw();
    for pixel in bgra.chunks_exact_mut(4) { pixel.swap(0, 2); }
    Ok((width, height, bgra))
}

/// Called after parsing on the worker, before its immutable document is published.
pub(crate) fn attach(document: &mut Document, path: &Path, cancel: &Cancel) -> io::Result<()> {
    let Some(base) = path.parent() else { return Ok(()); };
    let mut candidates = Vec::new();
    for block in &document.blocks {
        let mut collect = |spans: &[crate::model::markdown::Span]| {
            for span in spans {
                if let SpanKind::ImageAlt { destination, .. } = &span.kind {
                    if candidates.len() < MAX_IMAGES { candidates.push((span.range.clone(), destination.clone())); }
                }
            }
        };
        collect(&block.spans);
        if let BlockKind::TableRow { cells, .. } = &block.kind { for cell in cells { collect(&cell.spans); } }
    }
    let mut remaining = MAX_COMPRESSED_BYTES;
    let mut decoded = 0;
    for (range, destination) in candidates {
        if cancel.is_cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
        let Some(relative) = relative_path(&destination) else { continue; };
        let Ok((source, _guards)) = guarded_source(base, &relative, cancel) else { continue; };
        let Ok((width, height, bgra)) = thumbnail(source, cancel, &mut remaining) else { continue; };
        if bgra.len() + decoded > MAX_DECODED_BYTES { continue; }
        let cost = bgra.len() * 2 + std::mem::size_of::<ImageAsset>();
        if document.retained_bytes().saturating_add(cost) > MAX_MODEL_BYTES { continue; }
        decoded += bgra.len();
        document.images.push(ImageAsset { range, width, height, bgra: Arc::from(bgra) });
    }
    if cancel.is_cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn image_destinations_reject_remote_escape_and_device_names() {
        for value in ["https://example.com/image.png", "//host/share/a.png", "C:/a.png", "../a.png", "x/../../a.png", "file:a.png", "data:image/png;base64,aaa", "a.png:secret", "a%2f.png", "NUL.png", "folder/COM1.png"] {
            assert!(relative_path(value).is_none(), "accepted {value}");
        }
        assert_eq!(relative_path("assets/chart.png"), Some(PathBuf::from("assets/chart.png")));
        assert!(relative_path("./image.png").is_some());
        assert_eq!(relative_path("01%20Image.png"), Some(PathBuf::from("01 Image.png")));
    }
}
