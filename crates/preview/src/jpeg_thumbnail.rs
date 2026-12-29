//! Small JPEGs in EXIF are useful only when they can actually fill the
//! requested cell. WIC reads from one validated handle either way.
use crate::{Pixels, image_decode};
use fm_contracts::LocatedFile;
use image::metadata::Orientation;
use std::{io, os::windows::io::AsRawHandle};
use windows::{
    Win32::{
        Graphics::Imaging::*,
        System::Com::{StructuredStorage::*, *},
    },
    core::w,
};

fn usable(original: (u32, u32), preview: (u32, u32), edge: u32) -> bool {
    let (w, h) = original;
    let (x, y) = preview;
    if w == 0 || h == 0 || x == 0 || y == 0 || x.max(y) < edge || x.max(y) > 2048 {
        return false;
    }
    // Ignore padded, rotated or differently cropped EXIF images.
    (u64::from(w) * u64::from(y)).abs_diff(u64::from(h) * u64::from(x)) <= u64::from(w.max(h))
}

pub(crate) fn orientation(frame: &IWICBitmapFrameDecode) -> Option<Orientation> {
    unsafe {
        let reader = frame.GetMetadataQueryReader().ok()?;
        let mut prop = PROPVARIANT::default();
        let rotation = reader
            .GetMetadataByName(w!("/app1/ifd/{ushort=274}"), &mut prop)
            .and_then(|_| PropVariantToUInt16(&prop))
            .ok();
        let _ = PropVariantClear(&mut prop);
        Orientation::from_exif(rotation?.try_into().ok()?)
    }
}

pub(crate) fn orient(pixels: Pixels, orientation: Option<Orientation>) -> Pixels {
    let Some(direction) = orientation.filter(|d| *d != Orientation::NoTransforms) else {
        return pixels;
    };
    // Only permute the small, already downscaled BGRA pixels. No color conversion.
    let image = image::RgbaImage::from_raw(pixels.width, pixels.height, pixels.bgra).unwrap();
    let mut image = image::DynamicImage::ImageRgba8(image);
    image.apply_orientation(direction);
    Pixels {
        width: image.width(),
        height: image.height(),
        bgra: image.into_bytes(),
    }
}

pub(super) fn thumbnail(file: &LocatedFile, edge: u32) -> io::Result<Pixels> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }.map_err(io::Error::other)?;
    let _apartment = Apartment;
    let handle = fm_platform_windows::source_lease(&file.path, false)?;
    if fm_platform_windows::identity(&handle)? != file.id {
        return Err(io::ErrorKind::InvalidData.into());
    }
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(io::Error::other)?;
        let decoder = factory
            .CreateDecoderFromFileHandle(
                handle.as_raw_handle() as usize,
                std::ptr::null(),
                WICDecodeMetadataCacheOnDemand,
            )
            .map_err(io::Error::other)?;
        if decoder.GetContainerFormat().map_err(io::Error::other)? != GUID_ContainerFormatJpeg {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let frame = decoder.GetFrame(0).map_err(io::Error::other)?;
        let mut w = 0;
        let mut h = 0;
        frame.GetSize(&mut w, &mut h).map_err(io::Error::other)?;
        let rotation = orientation(&frame);
        if w.max(h) > edge
            && let Ok(preview) = frame.GetThumbnail()
        {
            let mut x = 0;
            let mut y = 0;
            if preview.GetSize(&mut x, &mut y).is_ok()
                && usable((w, h), (x, y), edge)
                && let Ok(small) = image_decode::scale_wic(&factory, &preview, edge)
            {
                return Ok(orient(small, rotation));
            }
        }
        image_decode::scale_wic(&factory, &frame, edge).map(|img| orient(img, rotation))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_upscaled_or_cropped_exif_thumbnail() {
        assert!(usable((6000, 4000), (240, 160), 192));
        assert!(!usable((6000, 4000), (240, 160), 256));
        assert!(!usable((6000, 4000), (240, 180), 192));
        assert!(!usable((6000, 4000), (160, 240), 192));
        assert!(!usable((6000, 4000), (0, 0), 192));
    }
    #[test]
    fn rotation_only_moves_pixels_including_alpha() {
        let p = Pixels {
            width: 2,
            height: 1,
            bgra: vec![30, 20, 10, 240, 4, 3, 2, 1],
        };
        let output = orient(p, Orientation::from_exif(8));
        assert_eq!((output.width, output.height), (1, 2));
        assert_eq!(output.bgra, [4, 3, 2, 1, 30, 20, 10, 240]);
    }
}
