//! Windows thumbnail cache, inside the time- and memory-limited preview worker.
//! Never start playback or open a URL. A miss here uses the normal Windows poster.
use crate::{Pixels, image_decode};
use fm_contracts::LocatedFile;
use fm_platform_windows as platform;
use std::{io, os::windows::ffi::OsStrExt};
use windows::{
    Win32::{
        Graphics::{Gdi::HPALETTE, Imaging::*},
        System::Com::*,
        UI::Shell::*,
    },
    core::PCWSTR,
};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub(super) fn read(file: &LocatedFile, edge: u32) -> io::Result<Pixels> {
    if platform::thumbnail_preview::network_volume(&file.path) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let lease = platform::source_lease(&file.path, false)?;
    if platform::identity(&lease)? != file.id {
        return Err(io::Error::other("Thumbnail identity changed"));
    }
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }.map_err(io::Error::other)?;
    let _apartment = Apartment;
    let wide: Vec<_> = file.path.as_os_str().encode_wide().chain([0]).collect();
    let path = PCWSTR(wide.as_ptr());
    // The read-only lease prevents replacement while Shell opens the same file.
    let pixels = poster(path, edge).ok_or(io::ErrorKind::Unsupported)?;
    platform::verify(file)?;
    Ok(pixels)
}

fn poster(path: PCWSTR, edge: u32) -> Option<Pixels> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(path, None).ok()?;
        let cache: IThumbnailCache =
            CoCreateInstance(&LocalThumbnailCache, None, CLSCTX_INPROC_SERVER).ok()?;
        let mut bitmap = None;
        let mut flags = WTS_CACHEFLAGS::default();
        if cache
            .GetThumbnail(
                &item,
                edge,
                WTS_INCACHEONLY,
                Some(&mut bitmap),
                Some(&mut flags),
                None,
            )
            .is_err()
            || flags.contains(WTS_LOWQUALITY)
            || bitmap.is_none()
        {
            // Release a low-resolution cache hit before passing the out parameter again.
            bitmap = None;
            cache
                .GetThumbnail(&item, edge, WTS_EXTRACT, Some(&mut bitmap), None, None)
                .ok()?;
        }
        let bitmap = bitmap?;
        let size = bitmap.GetSize().ok()?;
        // A cold 1080p video can supply a 1280x720 bitmap (3.5 MiB). Bound the
        // source dimensions, then scale before copying into the 1 MB reply.
        if !valid_source(size.cx, size.cy) {
            return None;
        }
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        // The shared HBITMAP is borrowed from bitmap for the duration of this conversion.
        let source = wic
            .CreateBitmapFromHBITMAP(
                bitmap.GetSharedBitmap().ok()?,
                HPALETTE::default(),
                if bitmap.GetFormat().ok() == Some(WTSAT_ARGB) { WICBitmapUseAlpha } else { WICBitmapIgnoreAlpha },
            )
            .ok()?;
        image_decode::scale_wic(&wic, &source, edge).ok()
    }
}

fn valid_source(width: i32, height: i32) -> bool {
    (1..=2048).contains(&width) && (1..=2048).contains(&height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cold_video_bitmaps_are_scaled_before_the_reply_budget_applies() {
        for (w, h) in [(1280, 720), (720, 1280), (1920, 1080)] {
            assert!(valid_source(w, h));
            assert!(w * h * 4 > crate::thumbnails::PIXEL_BYTES as i32);
            for edge in [96, 144, 192, 256, 384, 500] {
                let (width, height) = image_decode::scaled_size(w as u32, h as u32, edge).unwrap();
                assert_eq!(width.max(height), edge);
                assert!(width * height * 4 <= crate::thumbnails::PIXEL_BYTES as u32);
            }
        }
        for (w, h) in [(0, 1), (1, -1), (1, 2049), (i32::MAX, 1)] {
            assert!(!valid_source(w, h));
        }
    }
}
