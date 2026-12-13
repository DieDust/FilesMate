//! Display-sized image decoding. Large originals stay in the limited worker;
//! only the requested, validated BGRA raster crosses the private pipe.
use crate::{Pixels, decoder};
use fm_contracts::{Cancel, LocatedFile};
use serde::{Deserialize, Serialize};
use std::io::{self, Cursor};

pub const MAX_EDGE: u32 = 2000;
const MAX_BYTES: usize = MAX_EDGE as usize * MAX_EDGE as usize * 4;
const HEADER_BYTES: usize = 2048;
const MAGIC: &[u8; 8] = b"FMIMG001";
#[derive(Serialize, Deserialize)]
struct Request {
    schema: u32, nonce: u64, file: LocatedFile, edge: u32,
    #[serde(default)]
    thumbnail: bool,
}
#[derive(Serialize, Deserialize)]
struct Header { schema: u32, nonce: u64, width: u32, height: u32, length: usize, error: Option<String> }

pub fn scaled_size(width: u32, height: u32, edge: u32) -> io::Result<(u32, u32)> {
    if width == 0 || height == 0 || !(1..=MAX_EDGE).contains(&edge)
        || u64::from(width) * u64::from(height) > 512 * 1024 * 1024 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid image geometry"));
    }
    let longest = width.max(height);
    if longest <= edge { return Ok((width, height)); }
    Ok((((u64::from(width) * u64::from(edge)) / u64::from(longest)).max(1) as u32,
        ((u64::from(height) * u64::from(edge)) / u64::from(longest)).max(1) as u32))
}

pub fn render(file: &LocatedFile, edge: u32, cancel: &Cancel,
    observe: &mut impl FnMut(decoder::Metrics)) -> io::Result<Pixels> {
    render_pixels(file, edge, false, cancel, observe)
}

pub(crate) fn thumbnail(file: &LocatedFile, edge: u32, cancel: &Cancel,
    observe: &mut impl FnMut(decoder::Metrics)) -> io::Result<Pixels> {
    render_pixels(file, edge, true, cancel, observe)
}

fn render_pixels(file: &LocatedFile, edge: u32, thumbnail: bool, cancel: &Cancel,
    observe: &mut impl FnMut(decoder::Metrics)) -> io::Result<Pixels> {
    if thumbnail && edge > crate::DISPLAY_EDGE {
        return Err(io::Error::other("thumbnail edge exceeds budget"));
    }
    scaled_size(1, 1, edge)?;
    let request = Request { schema: 3,
        nonce: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos() as u64,
        file: file.clone(), edge, thumbnail };
    let label = match thumbnail {
        true if crate::thumbnails::is_video(&file.path) => "video thumbnail pixels",
        true => "thumbnail pixels",
        false => "WIC display image",
    };
    let (bytes, successful_exit) = decoder::exchange(serde_json::to_vec(&request).map_err(io::Error::other)?,
        (if thumbnail { crate::thumbnails::PIXEL_BYTES } else { MAX_BYTES } + HEADER_BYTES + 12) as u64,
        thumbnail, label, cancel, observe)?;
    response(&bytes, &request, successful_exit)
}
fn response(bytes: &[u8], request: &Request, successful: bool) -> io::Result<Pixels> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid display image response");
    if bytes.len() > MAX_BYTES + HEADER_BYTES + 12 { return Err(invalid()); }
    let mut input = Cursor::new(bytes); let mut magic = [0; 8]; let mut length = [0; 4];
    crate::decoder_failure::read_exact(&mut input, &mut magic, "图像消息标识")?; crate::decoder_failure::read_exact(&mut input, &mut length, "图像消息头长度")?;
    if &magic != MAGIC { return Err(invalid()); }
    let length = u32::from_le_bytes(length) as usize;
    if length > HEADER_BYTES { return Err(invalid()); }
    let mut header = vec![0; length]; crate::decoder_failure::read_exact(&mut input, &mut header, "图像消息头")?;
    let h: Header = serde_json::from_slice(&header).map_err(|_| invalid())?;
    if h.schema != 3 || h.nonce != request.nonce { return Err(invalid()); }
    if let Some(error) = h.error {
        if h.length != 0 || h.width != 0 || h.height != 0 || input.position() != bytes.len() as u64 { return Err(invalid()); }
        return Err(io::Error::other(error));
    }
    if !successful || h.width == 0 || h.height == 0 || h.width > request.edge || h.height > request.edge
        || h.length != h.width as usize * h.height as usize * 4 || h.length > MAX_BYTES
        || input.position() as usize + h.length != bytes.len() { return Err(invalid()); }
    let mut bgra = vec![0; h.length]; crate::decoder_failure::read_exact(&mut input, &mut bgra, "图像像素")?;
    Ok(Pixels { width: h.width, height: h.height, bgra })
}
pub(crate) fn worker_frame(input: &[u8]) -> io::Result<Vec<u8>> {
    let request: Request = serde_json::from_slice(input).map_err(io::Error::other)?;
    scaled_size(1, 1, request.edge)?;
    if request.schema != 3 || (request.thumbnail && request.edge > crate::DISPLAY_EDGE) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid pixel request"));
    }
    let decoded = if request.thumbnail {
        crate::thumbnails::worker_pixels(&request.file, request.edge)
    } else if request.file.path.extension().and_then(|ext| ext.to_str())
        .is_some_and(|ext| crate::additional_images::supported(&ext.to_ascii_lowercase())) {
        crate::additional_images::read(&request.file, request.edge)
    } else {
        native(&request.file, request.edge)
    };
    let (pixels, error) = match decoded {
        Ok(pixels) => (Some(pixels), None),
        Err(error) => (None, Some(error.to_string().chars().take(512).collect::<String>())),
    };
    let header = Header { schema: 3, nonce: request.nonce,
        width: pixels.as_ref().map_or(0, |p| p.width), height: pixels.as_ref().map_or(0, |p| p.height),
        length: pixels.as_ref().map_or(0, |p| p.bgra.len()), error };
    decoder::pixel_frame(MAGIC, &header, HEADER_BYTES, pixels.as_ref().map(|p| p.bgra.as_slice()))
}
pub(crate) fn native(file: &LocatedFile, edge: u32) -> io::Result<Pixels> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{Graphics::Imaging::*, System::Com::*};
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }.map_err(io::Error::other)?;
    struct Apartment;
    impl Drop for Apartment { fn drop(&mut self) { unsafe { CoUninitialize(); } } }
    let _apartment = Apartment;
    let source = fm_platform_windows::source_lease(&file.path, false)?;
    if fm_platform_windows::identity(&source)? != file.id { return Err(io::Error::other("display image identity changed")); }
    if source.metadata()?.len() > crate::IMAGE_FILE_BYTES { return Err(io::Error::other("image compressed data exceeds preview budget")); }
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(io::Error::other)?;
        // The decoder reads the verified leased handle, not a second path lookup.
        let decoder = factory.CreateDecoderFromFileHandle(source.as_raw_handle() as usize, std::ptr::null(), WICDecodeMetadataCacheOnDemand).map_err(io::Error::other)?;
        let frame = decoder.GetFrame(0).map_err(io::Error::other)?;
        scale_wic(&factory, &frame, edge)
    }
}

pub(crate) fn scale_wic(
    factory: &windows::Win32::Graphics::Imaging::IWICImagingFactory,
    frame: &windows::Win32::Graphics::Imaging::IWICBitmapSource,
    edge: u32,
) -> io::Result<Pixels> {
    use windows::Win32::Graphics::Imaging::*;
    unsafe {
        let (mut width, mut height) = (0, 0); frame.GetSize(&mut width, &mut height).map_err(io::Error::other)?;
        let (width, height) = scaled_size(width, height, edge)?;
        let scaler = factory.CreateBitmapScaler().map_err(io::Error::other)?;
        scaler.Initialize(frame, width, height, WICBitmapInterpolationModeFant).map_err(io::Error::other)?;
        let converter = factory.CreateFormatConverter().map_err(io::Error::other)?;
        converter.Initialize(&scaler, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone,
            None, 0., WICBitmapPaletteTypeCustom).map_err(io::Error::other)?;
        let mut bgra = vec![0; width as usize * height as usize * 4];
        converter.CopyPixels(std::ptr::null(), width * 4, &mut bgra).map_err(io::Error::other)?;
        Ok(Pixels { width, height, bgra })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn large_photographs_scale_to_display_without_rejecting_source_pixel_count() {
        assert_eq!(scaled_size(6000, 4000, 1400).unwrap(), (1400, 933));
        assert_eq!(scaled_size(628, 479, 1400).unwrap(), (628, 479));
        assert_eq!(scaled_size(1, 100000, 2000).unwrap(), (1, 2000));
        assert!(scaled_size(0, 200, 1400).is_err());
        assert!(scaled_size(u32::MAX, u32::MAX, 2000).is_err());
        assert!(scaled_size(6000, 4000, 2001).is_err());
    }
}

/// Keep decoded pixels straight alpha; only resize through a premultiplied
/// 16-bit temporary. At the existing 8-Mipixel limit this buffer is <=64 MiB.
/// Small images retain their native size and need no CPU interpolation.
pub(crate) fn thumbnail_rgba(image: image::DynamicImage, edge: u32) -> image::RgbaImage {
    if image.width() <= edge && image.height() <= edge { return image.into_rgba8(); }
    let opaque = match &image {
        image::DynamicImage::ImageRgba8(p) => p.pixels().all(|p| p[3] == 255),
        image::DynamicImage::ImageRgba16(p) => p.pixels().all(|p| p[3] == 65535),
        image::DynamicImage::ImageLumaA8(p) => p.pixels().all(|p| p[1] == 255),
        image::DynamicImage::ImageLumaA16(p) => p.pixels().all(|p| p[1] == 65535),
        image::DynamicImage::ImageRgba32F(p) => p.pixels().all(|p| p[3] == 1.),
        _ => !image.color().has_alpha(),
    };
    if opaque {
        return image.thumbnail(edge, edge).into_rgba8();
    }
    let mut rgba = image.into_rgba16();
    for p in rgba.pixels_mut() {
        let alpha = u32::from(p[3]);
        for c in 0..3 { p[c] = ((u32::from(p[c]) * alpha + 32767) / 65535) as u16; }
    }
    let mut rgba = image::DynamicImage::ImageRgba16(rgba).thumbnail(edge, edge).into_rgba16();
    for p in rgba.pixels_mut() {
        let alpha = u32::from(p[3]);
        for c in 0..3 {
            p[c] = if alpha == 0 { 0 } else {
                ((u32::from(p[c]) * 65535 + alpha / 2) / alpha).min(65535) as u16
            };
        }
    }
    image::DynamicImage::ImageRgba16(rgba).into_rgba8()
}
