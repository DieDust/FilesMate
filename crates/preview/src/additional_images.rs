//! Display previews for vector, camera and design files in the isolated image worker.
use crate::{image_decode, Pixels, IMAGE_FILE_BYTES, IMAGE_PIXELS};
use fm_contracts::LocatedFile;
use std::io::{self, Cursor, Read, Seek, SeekFrom};

pub(crate) fn supported(ext: &str) -> bool {
    matches!(ext, "svg" | "ico" | "heic" | "heif" | "raw" | "nef" | "cr2" | "arw" | "dng" | "psd" | "psb")
}

/// A small list cell should never require a full Photoshop canvas or a
/// complete camera file. The interactive viewer keeps its larger budget.
pub(crate) fn thumbnail(file: &LocatedFile, edge: u32) -> io::Result<Pixels> {
    let ext = file.path.extension().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase();
    if ext == "svg" { return read(file, edge); }
    let mut source = fm_platform_windows::source_lease(&file.path, false)?;
    if fm_platform_windows::identity(&source)? != file.id { return Err(invalid("Image identity changed")); }
    let image = if matches!(ext.as_str(), "psd" | "psb") {
        photoshop_preview(&mut source, true)?
    } else {
        let mut bytes = Vec::new();
        source.take(4 * 1024 * 1024).read_to_end(&mut bytes)?;
        camera_preview(&bytes)?
    };
    Ok(scaled(image, edge))
}

pub(crate) fn read(file: &LocatedFile, edge: u32) -> io::Result<Pixels> {
    let ext = file.path.extension().and_then(|ext| ext.to_str()).unwrap_or("").to_ascii_lowercase();
    if matches!(ext.as_str(), "heic" | "heif") {
        return image_decode::native(file, edge);
    }
    let mut source = fm_platform_windows::source_lease(&file.path, false)?;
    if fm_platform_windows::identity(&source)? != file.id {
        return Err(io::Error::other("Image identity changed"));
    }
    match ext.as_str() {
        "svg" => {
            let mut bytes = Vec::new();
            source.take(2 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
            if bytes.len() > 2 * 1024 * 1024 {
                return Err(invalid("SVG data exceeds the preview limit"));
            }
            svg(&bytes, edge)
        }
        "psd" | "psb" => {
            let image = photoshop(&mut source)?;
            Ok(scaled(image, edge))
        }
        "ico" => {
            let mut source = std::io::BufReader::new(source);
            let mut reader = image::ImageReader::with_format(&mut source, image::ImageFormat::Ico);
            reader.limits(raster_limits());
            let image = reader.decode().map_err(io::Error::other)
                .or_else(|_| png_icon(&mut source));
            image.map(|image| scaled(image, edge)).or_else(|_| image_decode::native(file, edge))
        }
        "raw" | "nef" | "cr2" | "arw" | "dng" => {
            let mut bytes = Vec::new();
            source.take(IMAGE_FILE_BYTES).read_to_end(&mut bytes)?;
            camera_preview(&bytes).map(|image| scaled(image, edge))
                .or_else(|_| crate::image_decode::native(file, edge))
        }
        _ => Err(invalid("Unsupported image preview")),
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn svg(bytes: &[u8], edge: u32) -> io::Result<Pixels> {
    use resvg::{tiny_skia, usvg};
    let mut options = usvg::Options::default();
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    // Most file icons are paths only. Font discovery can cost more than
    // rendering the entire vector. Keep normal font resolution for text.
    if bytes.windows(4).any(|w| w == b"text") || bytes.windows(5).any(|w| w == b"tspan") {
        options.fontdb_mut().load_system_fonts();
    }
    let tree = usvg::Tree::from_data(bytes, &options).map_err(io::Error::other)?;
    let size = tree.size();
    let (width, height) = image_decode::scaled_size(size.width().ceil() as u32, size.height().ceil() as u32, edge)?;
    let mut canvas = tiny_skia::Pixmap::new(width, height).ok_or_else(|| invalid("Invalid SVG surface"))?;
    let transform = tiny_skia::Transform::from_scale(width as f32 / size.width(), height as f32 / size.height());
    resvg::render(&tree, transform, &mut canvas.as_mut());
    let mut bgra = canvas.take();
    for pixel in bgra.chunks_exact_mut(4) {
        let alpha = u16::from(pixel[3]);
        if alpha > 0 {
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
        pixel.swap(0, 2);
    }
    Ok(Pixels { width, height, bgra })
}

fn jpeg_reader(bytes: &[u8]) -> image::ImageReader<Cursor<&[u8]>> {
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Jpeg);
    reader.limits(raster_limits());
    reader
}
fn raster_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    limits
}

fn png_icon(source: &mut (impl Read + Seek)) -> io::Result<image::DynamicImage> {
    // Some ICO writers store RGB PNG frames while declaring an RGBA directory
    // entry. Decode such PNGs with their own color type and verified dimensions.
    let invalid_icon = || invalid("ICO contains no readable PNG frame");
    let file_bytes = source.seek(SeekFrom::End(0))?;
    source.rewind()?;
    let mut header = [0; 6];
    source.read_exact(&mut header)?;
    let entries = u64::from(u16::from_le_bytes([header[4], header[5]]));
    if header[..4] != [0, 0, 1, 0] || !(1..=256).contains(&entries) {
        return Err(invalid_icon());
    }
    let directory_end = 6 + entries * 16;
    let mut frames = Vec::new();
    for _ in 0..entries {
        let mut entry = [0; 16];
        source.read_exact(&mut entry)?;
        let dimension = |v| if v == 0 { 256 } else { u32::from(v) };
        let width = dimension(entry[0]);
        let height = dimension(entry[1]);
        let length = u64::from(u32::from_le_bytes(entry[8..12].try_into().unwrap()));
        let offset = u64::from(u32::from_le_bytes(entry[12..16].try_into().unwrap()));
        if (24..=IMAGE_FILE_BYTES).contains(&length) && offset >= directory_end
            && offset + length <= file_bytes {
            frames.push((width * height, width, height, offset, length));
        }
    }
    frames.sort_by_key(|frame| std::cmp::Reverse(frame.0));
    for (_, width, height, offset, length) in frames.into_iter().take(8) {
        source.seek(SeekFrom::Start(offset))?;
        let mut png = [0; 24];
        source.read_exact(&mut png)?;
        if &png[..8] != b"\x89PNG\r\n\x1a\n" || &png[12..16] != b"IHDR"
            || png[16..20] != width.to_be_bytes() || png[20..24] != height.to_be_bytes() {
            continue;
        }
        let mut body = png.to_vec();
        source.take(length - png.len() as u64).read_to_end(&mut body)?;
        let mut reader = image::ImageReader::with_format(Cursor::new(body), image::ImageFormat::Png);
        reader.limits(raster_limits());
        if let Ok(frame) = reader.decode() { return Ok(frame); }
    }
    Err(invalid_icon())
}

fn camera_preview(bytes: &[u8]) -> io::Result<image::DynamicImage> {
    // Camera files commonly embed a self-contained JPEG. Dimensions from the
    // decoder distinguish that image from the tiny EXIF thumbnail and stray markers.
    let mut candidates: Vec<_> = bytes.windows(3).enumerate()
        .filter(|(_, word)| *word == [0xff, 0xd8, 0xff]).take(128)
        .filter_map(|(offset, _)| {
            let (width, height) = jpeg_reader(&bytes[offset..]).into_dimensions().ok()?;
            let area = u64::from(width) * u64::from(height);
            (area > 0 && area <= IMAGE_PIXELS).then_some((area, offset))
        }).collect();
    candidates.sort_unstable_by_key(|&(area, offset)| (std::cmp::Reverse(area), offset));
    for (_, offset) in candidates.into_iter().take(4) {
        if let Ok(image) = jpeg_reader(&bytes[offset..]).decode() {
            return Ok(image);
        }
    }
    Err(invalid("This camera file contains no readable embedded preview"))
}

fn be_u32(source: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    source.read_exact(&mut bytes)?;
    Ok(u32::from_be_bytes(bytes))
}

fn photoshop(source: &mut (impl Read + Seek)) -> io::Result<image::DynamicImage> {
    photoshop_preview(source, false)
}

fn photoshop_preview(source: &mut (impl Read + Seek), thumbnail_only: bool) -> io::Result<image::DynamicImage> {
    let mut header = [0; 26];
    source.read_exact(&mut header)?;
    let large = &header[..6] == b"8BPS\0\x02";
    if !large && &header[..6] != b"8BPS\0\x01" {
        return Err(invalid("Invalid Photoshop file header"));
    }
    let color_data = be_u32(source)?;
    source.seek(SeekFrom::Current(color_data.into()))?;
    let resources = be_u32(source)? as usize;
    if resources as u64 > IMAGE_FILE_BYTES {
        return Err(invalid("Photoshop preview resources exceed the read limit"));
    }
    let end = source.stream_position()?.checked_add(resources as u64)
        .ok_or_else(|| invalid("Invalid Photoshop resources"))?;
    // Resource blocks include EXIF, XMP and ICC data. Skip them by offset
    // and only allocate the thumbnail block, never the entire section.
    for _ in 0..4096 {
        if source.stream_position()? >= end { break; }
        let mut id = [0; 7];
        source.read_exact(&mut id)?;
        if &id[..4] != b"8BIM" { break; }
        let padded = (u64::from(id[6]) + 2) & !1;
        source.seek(SeekFrom::Current(padded as i64 - 1))?;
        let length = u64::from(be_u32(source)?);
        let offset = source.stream_position()?;
        if offset > end || length > end - offset { return Err(invalid("Invalid Photoshop resource length")); }
        if matches!(&id[4..6], [4, 12] | [4, 9]) && (29..=2*1024*1024).contains(&length) {
            let mut block = vec![0; length as usize];
            source.read_exact(&mut block)?;
            if block[..4] == [0, 0, 0, 1] && let Ok(mut image) = jpeg_reader(&block[28..]).decode() {
                if id[5] == 9 {
                    let mut rgb = image.into_rgb8();
                    for px in rgb.pixels_mut() { px.0.swap(0, 2); }
                    image = image::DynamicImage::ImageRgb8(rgb);
                }
                return Ok(image);
            }
        }
        source.seek(SeekFrom::Start(offset + length + length % 2))?;
    }
    if thumbnail_only { return Err(invalid("No saved Photoshop thumbnail")); }
    source.seek(SeekFrom::Start(end))?;
    let height = u32::from_be_bytes(header[14..18].try_into().unwrap());
    let width = u32::from_be_bytes(header[18..22].try_into().unwrap());
    let area = u64::from(width) * u64::from(height);
    let channels = u16::from_be_bytes([header[12], header[13]]);
    if header[22..26] != [0, 8, 0, 3] || channels < 3 || area == 0 || area > IMAGE_PIXELS {
        return Err(invalid("This Photoshop file contains no readable preview"));
    }
    let layers = if large {
        let mut bytes = [0; 8];
        source.read_exact(&mut bytes)?;
        u64::from_be_bytes(bytes)
    } else {
        u64::from(be_u32(source)?)
    };
    let position = source.stream_position()?.checked_add(layers)
        .ok_or_else(|| invalid("Invalid Photoshop layer length"))?;
    source.seek(SeekFrom::Start(position))?;
    let mut compression = [0; 2];
    source.read_exact(&mut compression)?;
    if compression != [0, 0] {
        return Err(invalid("This Photoshop file contains no supported composite preview"));
    }
    let area = area as usize;
    let mut planes = vec![0; area * 3];
    source.read_exact(&mut planes)?;
    let rgb: Vec<_> = (0..area).flat_map(|i| [planes[i], planes[i + area], planes[i + area * 2]]).collect();
    let image = image::RgbImage::from_raw(width, height, rgb).ok_or_else(|| invalid("Invalid Photoshop canvas"))?;
    Ok(image::DynamicImage::ImageRgb8(image))
}

fn scaled(image: image::DynamicImage, edge: u32) -> Pixels {
    let raster = image_decode::thumbnail_rgba(image, edge);
    let (width, height) = raster.dimensions();
    let mut bgra = raster.into_raw();
    for pixel in bgra.chunks_exact_mut(4) { pixel.swap(0, 2); }
    Pixels { width, height, bgra }
}
