//! Read-only bounded preview business. Decoding never runs on the GPUI thread.
pub mod model;
pub mod decoder;
mod decoder_failure;
mod epub;
pub mod pdf_content;
mod pdf_source;
mod pdf_engine;
pub mod media;
pub mod office;
pub mod thumbnails;
mod video_thumbnail;
pub mod catalog;
mod archive_preview;
mod additional_images;
mod markdown_images;
mod text_formats;

/// Decode a complete plain-text sample using the same encoding rules as preview.
pub fn decode_plain_text(bytes: &[u8]) -> Option<String> {
    text_formats::readable(bytes, false)
}

/// Decode a potentially truncated file prefix, including unmarked UTF-16 in common text formats.
pub fn decode_text_sample(name: &str, bytes: &[u8], truncated: bool) -> Option<String> {
    text_formats::readable(bytes, truncated).or_else(|| {
        let extension = std::path::Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
        if matches!(extension.as_str(), "ini" | "cfg" | "conf" | "reg" | "txt" | "log") {
            text_formats::readable_unmarked_utf16(bytes, truncated)
        } else {
            None
        }
    })
}

mod image_decode;
pub mod image_region;
mod image_animation;
mod gif_animation;
pub fn is_archive(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zip")) || archive_preview::supported(path)
}
pub fn is_media(path: &std::path::Path) -> bool {
    matches!(
        path.extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "mp4"
            | "m4v"
            | "mov"
            | "wmv"
            | "avi"
            | "mkv"
            | "webm"
            | "wav"
            | "mp3"
            | "flac"
            | "m4a"
            | "aac"
            | "wma"
            | "ogg"
            | "opus"
            | "aiff"
            | "aif"
            | "mpg"
            | "mpeg"
            | "flv"
    )
}
use fm_contracts::*;
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};
pub const TEXT_BYTES: u64 = model::markdown::MAX_SOURCE_BYTES as u64;
pub const IMAGE_FILE_BYTES: u64 = 16 * 1024 * 1024;
pub const IMAGE_PIXELS: u64 = 8 * 1024 * 1024;
pub const DISPLAY_EDGE: u32 = 500;
#[derive(Clone, Debug)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}
impl AsRef<[u8]> for Pixels {
    fn as_ref(&self) -> &[u8] { &self.bgra }
}
#[derive(Clone)]
/// Total plays: zero means infinite, one means once. GIF repeats are normalized by the decoder.
pub struct Animation(pub Vec<image::Frame>,pub u32);
impl std::fmt::Debug for Animation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Animation").field("frames", &self.0.len())
            .field("size", &self.0.first().map(|frame| frame.buffer().dimensions())).finish()
    }
}
impl std::ops::Deref for Animation {
    type Target = [image::Frame];
    fn deref(&self) -> &Self::Target { &self.0 }
}
#[derive(Clone, Debug)]
pub struct Payload {
    pub image_source: Option<image_region::Source>,
    pub catalog: Option<catalog::Catalog>,
    pub animation: Option<Animation>,
    pub pdf_page_size: Option<(f32, f32)>,
    pub document: Option<std::sync::Arc<model::markdown::Document>>,
    pub text: UiText,
    pub pixels: Option<Pixels>,
    pub pages: Option<u32>,
    pub page: u32,
}
#[derive(Debug)]
struct PreviewMessage(&'static str);
impl std::fmt::Display for PreviewMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(self.0) }
}
impl std::error::Error for PreviewMessage {}
/// Only errors explicitly created as application messages are translated.
pub fn error_text(error: &io::Error) -> UiText {
    if error.kind() == io::ErrorKind::PermissionDenied {
        return UiText::format("系统拒绝读取此文件（错误 {code}）。", &[("code", error.raw_os_error().map_or_else(|| "AccessDenied".into(), |code| code.to_string()))]);
    }
    error.get_ref().and_then(|e| e.downcast_ref::<PreviewMessage>())
        .map(|message| UiText::message(message.0)).unwrap_or_else(|| error.to_string().into())
}
pub fn read(file: &LocatedFile, cancel: &Cancel) -> io::Result<Payload> {
    read_at(file, cancel, 0, &mut |_| {})
}
#[derive(Clone, Copy, Debug)]
pub struct PdfOptions { pub edge: u32, pub rotation: u16, pub tile: Option<model::pdf::Tile> }
impl Default for PdfOptions {
    fn default() -> Self { Self { edge: 1400, rotation: 0, tile: None } }
}
pub fn read_at(
    file: &LocatedFile, cancel: &Cancel, page: u32,
    observe: &mut impl FnMut(decoder::Metrics),
) -> io::Result<Payload> {
    read_at_with_options(file, cancel, page, PdfOptions::default(), observe)
}
pub fn read_at_with_options(
    file: &LocatedFile,
    cancel: &Cancel,
    page: u32,
    pdf: PdfOptions,
    observe: &mut impl FnMut(decoder::Metrics),
) -> io::Result<Payload> {
    read_at_impl(file, cancel, page, pdf, observe, false)
}
/// The caller is already inside the one-process, memory/timeout-limited worker.
pub(crate) fn read_thumbnail_in_worker(file: &LocatedFile, cancel: &Cancel) -> io::Result<Payload> {
    read_at_impl(file, cancel, 0, PdfOptions::default(), &mut |_| {}, true)
}
fn read_at_impl(
    file: &LocatedFile, cancel: &Cancel, page: u32, pdf: PdfOptions,
    observe: &mut impl FnMut(decoder::Metrics), in_decoder_worker: bool,
) -> io::Result<Payload> {
    fm_platform_windows::pdf_preview::validate_edge(pdf.edge)?;
    if ![0,90,180,270].contains(&pdf.rotation) || pdf.tile.is_some_and(|tile| !tile.valid()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid PDF rendering options"));
    }
    if cancel.is_cancelled() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "preview cancelled",
        ));
    }
    let verified=fm_platform_windows::resolve(file,cancel)?;
    let mut source = if verified.is_dir {
        fm_platform_windows::directory_lease(&file.path)?
    } else {
        fm_platform_windows::source_lease(&file.path, false)?
    };
    if fm_platform_windows::identity(&source)? != file.id {
        return Err(io::Error::other("preview identity changed"));
    }
    let metadata = source.metadata()?;
    if metadata.is_dir() {
        let listing = catalog::directory(&file.path,cancel)?;
        fm_platform_windows::verify(file)?;
        return Ok(Payload { image_source: None,
            catalog: Some(listing),
            animation: None,
            pdf_page_size: None,
            document: None,
            text: UiText::format("preview.folder", &[("path", file.path.display().to_string())]),
            pixels: None,
            pages: None,
            page: 0,
        });
    }
    if cancel.is_cancelled() {
        return Err(io::Error::other("preview cancelled"));
    }
    let extension = file
        .path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if thumbnails::is_cad(&file.path) {
        drop(source);
        let edge = pdf.edge.min(DISPLAY_EDGE);
        let result = if in_decoder_worker {
            thumbnails::worker_pixels(file, edge)
        } else {
            image_decode::thumbnail(file, edge, cancel, observe)
        };
        if cancel.is_cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        fm_platform_windows::verify(file)?;
        let pixels = match result {
            Ok(pixels) => Some(pixels),
            Err(error) if matches!(error.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::Interrupted) => return Err(error),
            Err(_) => None,
        };
        let key = if pixels.is_some() { "preview.cad.image" } else { "preview.cad.unavailable" };
        return Ok(Payload { image_source: None, catalog: None, animation: None, pdf_page_size: None,
            document: None, text: UiText::message(key), pixels, pages: None, page: 0 });
    }
    if extension == "epub" && !in_decoder_worker {
        let payload = epub::read(&mut source, cancel)?;
        fm_platform_windows::verify(file)?;
        return Ok(payload);
    }
    if is_archive(&file.path) {
        let listing = if extension == "zip" {
            catalog::archive(&mut source, cancel)?
        } else {
            archive_preview::read(file, cancel, observe)?
        };
        return Ok(Payload { image_source: None,catalog:Some(listing),animation:None,pdf_page_size:None,document:None,
            text:UiText::format("preview.archive",&[("path",file.path.display().to_string())]),pixels:None,pages:None,page:0});
    }
    if office::recognizes(&extension) && extension != "rtf" {
        drop(source);
        if office::is_package(&extension) {
            let frame = decoder::office(file, cancel, observe)?;
            if cancel.is_cancelled() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "preview cancelled",
                ));
            }
            let text = frame.text.ok_or_else(|| io::Error::other("Office content missing"))?;
            let (document, text) = if office::content::supported(&extension) {
                let doc = office::content::document(&text)?;
                let text = UiText::from(doc.source.to_string());
                (Some(std::sync::Arc::new(doc)), text)
            } else {
                (None, UiText::from(text))
            };
            return Ok(Payload { image_source: None,
                catalog: None,
                animation: None,
                pdf_page_size: None,
                document,
                text,
                pixels: None,
                pages: None,
                page: 0,
            });
        }
        // Legacy Office receives original layout from the desktop's dedicated
        // preview host. This decoder supplies the fallback while it loads.
        let text = UiText::message("preview.office.open_for_full_document");
        return Ok(Payload { image_source: None,
            catalog: None,
            animation: None,
            pdf_page_size: None,
            document: None,
            text,
            pixels: None,
            pages: None,
            page: 0,
        });
    }
    if is_media(&file.path) {
        drop(source);
        let text = UiText::format("preview.media", &[("path", file.path.display().to_string())]);
        let frame = match decoder::poster(file, cancel, observe) {
            Ok(f) => f,
            Err(e) => {
                if cancel.is_cancelled() {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "preview cancelled",
                    ));
                }
                return Ok(Payload { image_source: None,
                    catalog: None,
                    animation: None,
                    pdf_page_size: None,
                    document: None,
                    text: text.append(UiText::format("preview.poster_unavailable", &[("error", e.to_string())])),
                    pixels: None,
                    pages: None,
                    page: 0,
                });
            }
        };
        if cancel.is_cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "preview cancelled",
            ));
        }
        let mut reader = image::ImageReader::new(Cursor::new(&frame.png))
            .with_guessed_format()
            .map_err(io::Error::other)?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(2000);
        limits.max_image_height = Some(2000);
        limits.max_alloc = Some(32 * 1024 * 1024);
        reader.limits(limits);
        let decoded = reader
            .decode()
            .map_err(io::Error::other)?
            .thumbnail(DISPLAY_EDGE, DISPLAY_EDGE)
            .to_rgba8();
        let (width, height) = decoded.dimensions();
        let mut bgra = decoded.into_raw();
        for pixel in bgra.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        return Ok(Payload { image_source: None,
            catalog: None,
            animation: None,
            pdf_page_size: None,
            document: None,
            text,
            pixels: Some(Pixels {
                width,
                height,
                bgra,
            }),
            pages: None,
            page: 0,
        });
    }
    let mut head = [0u8; 32];
    let length = source.read(&mut head)?;
    source.seek(SeekFrom::Start(0))?;
    if additional_images::supported(&extension) {
        let pixels = if in_decoder_worker {
            additional_images::read(file, pdf.edge)?
        } else {
            image_decode::render(file, pdf.edge, cancel, observe)?
        };
        let text = UiText::format("preview.image.display", &[
            ("render_width", pixels.width.to_string()),
            ("render_height", pixels.height.to_string()),
        ]);
        return Ok(Payload { image_source: None, catalog: None, animation: None, pdf_page_size: None,
            document: None, text, pixels: Some(pixels), pages: None, page: 0 });
    }
    if head[..length].starts_with(b"%PDF-") {
        drop(source);
        let frame = decoder::render_pdf(file, page, pdf, cancel, observe)?;
        if cancel.is_cancelled() { return Err(io::Error::new(io::ErrorKind::Interrupted, "preview cancelled")); }
        let page_size = frame.page_size.ok_or_else(|| io::Error::other("PDF page dimensions missing"))?;
        let mut pixels = frame.pdf_pixels.ok_or_else(|| io::Error::other("PDF raster missing"))?;
        if pdf.tile.is_none() && pdf.rotation != 0 {
            let raster = image::RgbaImage::from_raw(pixels.width, pixels.height, pixels.bgra)
                .ok_or_else(|| io::Error::other("invalid PDF raster"))?;
            // The same four bytes move together during rotation, preserving BGRA order.
            let rotated = match pdf.rotation {
                90 => image::imageops::rotate90(&raster),
                180 => image::imageops::rotate180(&raster),
                270 => image::imageops::rotate270(&raster),
                _ => raster,
            };
            pixels = Pixels { width: rotated.width(), height: rotated.height(), bgra: rotated.into_raw() };
        }
        return Ok(Payload { image_source: None,
            catalog: None,
            animation: None,
            pdf_page_size: Some(page_size),
            document: None,
            text: UiText::format("preview.pdf", &[("page", (frame.page + 1).to_string()),
                ("pages", frame.pages.to_string()), ("path", file.path.display().to_string())]),
            pixels: Some(pixels),
            pages: Some(frame.pages),
            page: frame.page,
        });
    }
    if let Ok(format) = image::guess_format(&head[..length]) {
        if !matches!(
            format,
            image::ImageFormat::Png
                | image::ImageFormat::Jpeg
                | image::ImageFormat::Gif
                | image::ImageFormat::WebP
                | image::ImageFormat::Bmp
                | image::ImageFormat::Avif
                | image::ImageFormat::Tiff
                | image::ImageFormat::Ico
        ) {
            return Err(io::Error::other(PreviewMessage("此图片编码尚未启用")));
        }
        if matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::Bmp
            | image::ImageFormat::Avif | image::ImageFormat::Tiff | image::ImageFormat::Ico)
            && !(format==image::ImageFormat::Png && image_region::animated_png(&mut source)?) {
            drop(source);
            let frame=if in_decoder_worker {image_region::native_fit(file,pdf.edge)?}
                else {image_region::fit(file,pdf.edge,cancel,observe)?};
            let text=UiText::format("preview.image",&[("width",frame.source.width.to_string()),("height",frame.source.height.to_string()),("path",file.path.display().to_string())])
                .append(UiText::from("\n")).append(UiText::format("preview.image.display",&[("render_width",frame.pixels.width.to_string()),("render_height",frame.pixels.height.to_string())]));
            if cancel.is_cancelled(){return Err(io::Error::new(io::ErrorKind::Interrupted,"preview cancelled"));}
            return Ok(Payload{image_source:Some(frame.source),catalog:None,animation:None,pdf_page_size:None,document:None,text,pixels:Some(frame.pixels),pages:None,page:0});
        }
        if metadata.len() > IMAGE_FILE_BYTES {
            drop(source);
            let budget_edge = pdf.edge.min(DISPLAY_EDGE);
            let poster = if in_decoder_worker { thumbnails::worker_pixels(file, budget_edge)? }
                else { image_decode::thumbnail(file, budget_edge, cancel, observe)? };
            if cancel.is_cancelled() { return Err(io::Error::new(io::ErrorKind::Interrupted, "preview cancelled")); }
            return Ok(Payload { image_source: None, catalog: None, animation: None, pdf_page_size: None,
                document: None, text: UiText::message("preview.image.animation_limited"),
                pixels: Some(poster), pages: None, page: 0 });
        }
        let mut bytes = Vec::new();
        source.take(IMAGE_FILE_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > IMAGE_FILE_BYTES {
            return Err(io::Error::other(PreviewMessage("图片读取上限")));
        }
        let dimensions = image::ImageReader::with_format(Cursor::new(&bytes), format)
            .into_dimensions()
            .map_err(io::Error::other)?;
        if dimensions.0 == 0 || dimensions.1 == 0 {
            return Err(io::Error::other("invalid image geometry"));
        }
        let animated = match format {
            image::ImageFormat::Png => image_animation::png(&bytes, pdf.edge, cancel),
            image::ImageFormat::Gif => gif_animation::read(&bytes, pdf.edge, cancel),
            image::ImageFormat::WebP => image_animation::webp(&bytes, pdf.edge, cancel),
            _ => Ok(None),
        };
        let (animation, limited_motion) = match animated {
            Ok(value) => (value, false),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(error),
            Err(_) => (None, true),
        };
        let (pixels, status) = if let Some(frames) = &animation {
            let frame = frames.first().ok_or_else(|| io::Error::other("empty animation"))?;
            (Some(Pixels { width: frame.buffer().width(), height: frame.buffer().height(), bgra: frame.buffer().as_raw().clone() }), UiText::format("preview.image.animated", &[("frames", frames.len().to_string()),
                ("render_width", frame.buffer().width().to_string()), ("render_height", frame.buffer().height().to_string())]))
        } else {
            let pixels = if u64::from(dimensions.0) * u64::from(dimensions.1) > IMAGE_PIXELS {
                if in_decoder_worker { image_decode::native(file, pdf.edge)? }
                else { image_decode::render(file, pdf.edge, cancel, observe)? }
            } else {
                let mut reader = image::ImageReader::with_format(Cursor::new(&bytes), format);
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(8192); limits.max_image_height = Some(8192);
                limits.max_alloc = Some(64 * 1024 * 1024); reader.limits(limits);
                let decoded = reader.decode().map_err(io::Error::other)?;
                let image = image_decode::thumbnail_rgba(decoded, pdf.edge);
                let (width, height) = image.dimensions(); let mut bgra = image.into_raw();
                for pixel in bgra.chunks_exact_mut(4) { pixel.swap(0, 2); }
                Pixels { width, height, bgra }
            };
            let status = UiText::format("preview.image.display", &[("render_width", pixels.width.to_string()), ("render_height", pixels.height.to_string())]);
            let status = if limited_motion {
                status.append(UiText::from("\n")).append(UiText::message("preview.image.animation_limited"))
            } else { status };
            (Some(pixels), status)
        };
        if cancel.is_cancelled() { return Err(io::Error::new(io::ErrorKind::Interrupted, "preview cancelled")); }
        return Ok(Payload { image_source: None,
            catalog: None,
            animation,
            pdf_page_size: None, document: None,
            text: UiText::format("preview.image", &[("width", dimensions.0.to_string()),
                ("height", dimensions.1.to_string()), ("path", file.path.display().to_string())])
                .append(UiText::from("\n")).append(status),
            pages: None, page: 0, pixels,
        });
    }
    let (bytes, limited) = if extension == "gz" {
        text_formats::read_source(flate2::read::GzDecoder::new(BufReader::new(&mut source)), cancel)?
    } else {
        text_formats::read_source(&mut source, cancel)?
    };
    let text = text_formats::readable(&bytes, limited).or_else(|| {
        matches!(extension.as_str(), "nfo" | "rtf")
            .then(|| encoding_rs::WINDOWS_1252.decode_without_bom_handling_and_without_replacement(&bytes))
            .flatten()
            .and_then(|text| text_formats::readable(text.as_bytes(), limited))
    });
    let Some(mut text) = text else {
        let summary = UiText::format("二进制文件 · {bytes} 字节\n仅显示前 {sample} 字节的十六进制；未解释或执行文件内容。", &[
            ("bytes", metadata.len().to_string()), ("sample", bytes.len().min(512).to_string()),
        ]);
        return Ok(Payload { image_source: None,
            catalog: None,
            animation: None,
            pdf_page_size: None,
            document: Some(std::sync::Arc::new(text_formats::binary_document(&bytes, metadata.len(), || cancel.is_cancelled())?)),
            text: summary, pixels: None, pages: None, page: 0,
        });
    };
    let mut end = text.len().min(TEXT_BYTES as usize);
    while !text.is_char_boundary(end) { end -= 1; }
    let limited = limited || end < text.len();
    text.truncate(end);
    let document = if matches!(extension.as_str(), "md" | "markdown" | "mdown") {
        let mut document = model::markdown::parse(&text, limited, || cancel.is_cancelled())?;
        markdown_images::attach(&mut document, &file.path, cancel)?;
        Some(std::sync::Arc::new(document))
    } else { text_formats::document(&text, &extension, limited, || cancel.is_cancelled())?.map(std::sync::Arc::new) };
    if cancel.is_cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
    fm_platform_windows::verify(file)?;
    Ok(Payload { image_source: None,
        catalog: None,
        animation: None,
        pdf_page_size: None,
        document,
        text: if limited {
            UiText::from(text).append(UiText::message("preview.text_limit"))
        } else {
            text.into()
        },
        pixels: None,
        pages: None,
        page: 0,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn access_denied_is_a_real_permission_error_not_binary_or_missing() {
        assert_eq!(error_text(&io::Error::from_raw_os_error(5)), UiText::format("系统拒绝读取此文件（错误 {code}）。", &[("code", "5".into())]));
    }
    #[test]
    fn bounded_utf16_image_and_cancel() {
        let root = std::env::temp_dir().join(format!(
            "fm-m4-preview-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let text = root.join("utf16.txt");
        let bytes = [
            vec![0xff, 0xfe],
            "中文😀".encode_utf16().flat_map(u16::to_le_bytes).collect(),
        ]
        .concat();
        std::fs::write(&text, bytes).unwrap();
        assert_eq!(
            read(
                &fm_platform_windows::locate(&text).unwrap(),
                &Cancel::default()
            )
            .unwrap()
            .text,
            UiText::from("中文😀")
        );
        let photo = root.join("image.png");
        image::RgbaImage::from_pixel(40, 20, image::Rgba([255, 0, 0, 255]))
            .save(&photo)
            .unwrap();
        // The unit-test executable has no --preview-worker entry point.
        let payload = read_thumbnail_in_worker(
            &fm_platform_windows::locate(&photo).unwrap(),
            &Cancel::default(),
        )
        .unwrap();
        let pixels = payload.pixels.unwrap();
        assert!(pixels.bgra.len() <= 1000000);
        assert_eq!(&pixels.bgra[..4], &[0, 0, 255, 255]);
        let stop = Cancel::default();
        stop.cancel();
        assert!(read(&fm_platform_windows::locate(&photo).unwrap(), &stop).is_err());
        let huge = root.join("long.txt");
        let long_text = format!("{}最后一行", "A text line.\r\n".repeat(5400));
        std::fs::write(&huge, &long_text).unwrap();
        let file = fm_platform_windows::locate(&huge).unwrap();
        assert_eq!(read(&file, &Cancel::default()).unwrap().text, long_text.into());
        std::fs::write(&huge, vec![b'x'; TEXT_BYTES as usize + 10]).unwrap();
        let limited = read(&fm_platform_windows::locate(&huge).unwrap(), &Cancel::default()).unwrap().text;
        assert_eq!(limited, UiText::from("x".repeat(TEXT_BYTES as usize)).append(UiText::message("preview.text_limit")));
        // A document whose content equals an application key is still verbatim.
        std::fs::write(&text, "普通枚举\npreview.image\n{name} 中文😀").unwrap();
        assert_eq!(read(&fm_platform_windows::locate(&text).unwrap(), &Cancel::default()).unwrap().text,
            UiText::from("普通枚举\npreview.image\n{name} 中文😀"));
        let unknown = io::Error::other("此图片编码尚未启用");
        assert_eq!(error_text(&unknown), UiText::from("此图片编码尚未启用"));
        assert_eq!(error_text(&io::Error::other(PreviewMessage("此图片编码尚未启用"))), UiText::message("此图片编码尚未启用"));
        // Legacy Office/WPS never enters a decoder, Shell poster or local COM
        // server merely because it has an installed association.
        for extension in ["doc", "xls", "ppt", "wps", "wpt", "et", "ett", "dps", "dpt"] {
            assert!(office::recognizes(extension) && !office::is_package(extension));
            let legacy = root.join(format!("legacy.{extension}"));
            std::fs::write(&legacy, [0xd0,0xcf,0x11,0xe0]).unwrap();
            let file = fm_platform_windows::locate(&legacy).unwrap();
            let mut decoder_called = false;
            let payload = read_at(&file, &Cancel::default(), 0, &mut |_| { decoder_called = true; }).unwrap();
            assert!(!decoder_called && payload.pixels.is_none() && payload.document.is_none());
            assert_eq!(payload.text, UiText::message("preview.office.open_for_full_document"));
        }
        let canonical = root.canonicalize().unwrap();
        assert!(canonical.starts_with(std::env::temp_dir().canonicalize().unwrap()));
        std::fs::remove_dir_all(canonical).unwrap();
    }
}

fn decode_poster(bytes: &[u8]) -> io::Result<Pixels> {
    decode_poster_scaled(bytes, DISPLAY_EDGE, true)
}
fn decode_poster_scaled(bytes: &[u8], edge: u32, upscale: bool) -> io::Result<Pixels> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(io::Error::other)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2000);
    limits.max_image_height = Some(2000);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode().map_err(io::Error::other)?;
    poster_pixels(decoded, edge, upscale)
}

fn poster_pixels(decoded: image::DynamicImage, edge: u32, upscale: bool) -> io::Result<Pixels> {
    let image = if upscale || decoded.width() > edge || decoded.height() > edge {
        decoded.thumbnail(edge, edge).to_rgba8()
    } else {
        decoded.to_rgba8()
    };
    let (width, height) = image.dimensions();
    let mut bgra = image.into_raw();
    for p in bgra.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    Ok(Pixels {
        width,
        height,
        bgra,
    })
}
