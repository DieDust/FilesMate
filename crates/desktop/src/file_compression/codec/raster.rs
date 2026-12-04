use super::{Failed, ImageSettings, MAX_EDGE, PngEffort, check_cancel};
use fm_contracts::Cancel;
use image::{
    DynamicImage, ImageDecoder, ImageEncoder, ImageError, Limits,
    codecs::{
        jpeg::{JpegDecoder, JpegEncoder},
        png::PngDecoder,
        webp::WebPDecoder,
    },
    imageops::FilterType::Triangle,
};
use libwebp_sys as webp;
use std::{
    borrow::Cow,
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    ptr::{self, NonNull},
    time::Duration,
};

const DECODE_BUDGET: u64 = 384 * 1024 * 1024;
const WEBP_MAX_EDGE: u32 = 16_383;

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    limits.max_alloc = Some(DECODE_BUDGET);
    limits
}

fn decode_error(error: ImageError) -> Failed {
    if matches!(error, ImageError::Limits(_)) {
        Failed::DecodeBudget
    } else {
        Failed::Invalid
    }
}

pub(super) fn validate_dimensions((width, height): (u32, u32)) -> Result<(), Failed> {
    if width == 0 || height == 0 {
        return Err(Failed::Invalid);
    }
    if width.max(height) > MAX_EDGE {
        return Err(Failed::DecodeBudget);
    }
    Ok(())
}

pub(super) fn jpeg_decoder<R: BufRead + Seek>(input: R) -> Result<JpegDecoder<R>, Failed> {
    let mut decoder = JpegDecoder::new(input).map_err(decode_error)?;
    validate_dimensions(decoder.dimensions())?;
    decoder.set_limits(limits()).map_err(decode_error)?;
    if decoder.total_bytes() > DECODE_BUDGET {
        return Err(Failed::DecodeBudget);
    }
    Ok(decoder)
}

pub(super) fn downsize(image: DynamicImage, edge: Option<u32>) -> DynamicImage {
    match edge {
        Some(edge) if image.width().max(image.height()) > edge => {
            image.resize(edge, edge, Triangle)
        }
        _ => image,
    }
}

pub(super) fn write_png(
    mut input: File,
    output: &mut impl Write,
    effort: PngEffort,
    cancel: &Cancel,
) -> Result<(), Failed> {
    if effort == PngEffort::Indexed {
        return write_indexed_png(input, output, cancel);
    }
    if effort == PngEffort::Small
        && input.metadata().map_err(|_| Failed::Invalid)?.len() <= 48 * 1024 * 1024
    {
        let mut bytes = Vec::new();
        input.read_to_end(&mut bytes).map_err(|_| Failed::Invalid)?;
        let mut options = oxipng::Options::from_preset(4);
        options.timeout = Some(Duration::from_secs(6));
        options.max_decompressed_size = Some(128 * 1024 * 1024);
        check_cancel(cancel)?;
        if let Ok(encoded) = oxipng::optimize_from_memory(&bytes, &options) {
            check_cancel(cancel)?;
            return output.write_all(&encoded).map_err(|_| Failed::Temporary);
        }
        input
            .seek(SeekFrom::Start(0))
            .map_err(|_| Failed::Invalid)?;
    }
    let decoder = png::Decoder::new_with_limits(
        BufReader::new(input),
        png::Limits {
            bytes: 32 * 1024 * 1024,
        },
    );
    let mut reader = decoder.read_info().map_err(png_error)?;
    let mut info = reader.info().clone();
    if info.animation_control.is_some() {
        return Err(Failed::UnsupportedVariant);
    }
    let interlaced = info.interlaced;
    info.interlaced = false;
    let text_lengths = (
        info.uncompressed_latin1_text.len(),
        info.compressed_latin1_text.len(),
        info.utf8_text.len(),
    );
    let mut encoder = png::Encoder::with_info(output, info).map_err(|_| Failed::Invalid)?;
    encoder.set_compression(match effort {
        PngEffort::Fast => png::Compression::Fast,
        PngEffort::Balanced => png::Compression::Balanced,
        PngEffort::Small | PngEffort::Indexed => png::Compression::High,
    });
    let mut writer = encoder.write_header().map_err(|_| Failed::Temporary)?;
    if interlaced {
        let len = reader.output_buffer_size().ok_or(Failed::DecodeBudget)?;
        if len as u64 > DECODE_BUDGET {
            return Err(Failed::DecodeBudget);
        }
        let mut image = vec![0; len];
        let frame = reader.next_frame(&mut image).map_err(png_error)?;
        check_cancel(cancel)?;
        writer
            .write_image_data(&image[..frame.buffer_size()])
            .map_err(|_| Failed::Temporary)?;
    } else {
        let mut stream = writer.stream_writer().map_err(|_| Failed::Temporary)?;
        while let Some(row) = reader.next_row().map_err(png_error)? {
            check_cancel(cancel)?;
            stream
                .write_all(row.data())
                .map_err(|_| Failed::Temporary)?;
        }
        stream.finish().map_err(|_| Failed::Temporary)?;
    }
    reader.finish().map_err(png_error)?;
    let info = reader.info();
    for chunk in info.uncompressed_latin1_text.iter().skip(text_lengths.0) {
        writer
            .write_text_chunk(chunk)
            .map_err(|_| Failed::Temporary)?;
    }
    for chunk in info.compressed_latin1_text.iter().skip(text_lengths.1) {
        writer
            .write_text_chunk(chunk)
            .map_err(|_| Failed::Temporary)?;
    }
    for chunk in info.utf8_text.iter().skip(text_lengths.2) {
        writer
            .write_text_chunk(chunk)
            .map_err(|_| Failed::Temporary)?;
    }
    writer.finish().map_err(|_| Failed::Temporary)
}

fn write_indexed_png(
    mut input: File,
    output: &mut impl Write,
    cancel: &Cancel,
) -> Result<(), Failed> {
    let reader = png::Decoder::new(BufReader::new(&mut input))
        .read_info()
        .map_err(png_error)?;
    let mut info = reader.info().clone();
    if info.animation_control.is_some() {
        return Err(Failed::UnsupportedVariant);
    }
    if info.color_type == png::ColorType::Indexed
        || info
            .icc_profile
            .as_ref()
            .is_some_and(|profile| profile.get(16..20) != Some(b"RGB "))
    {
        drop(reader);
        input
            .seek(SeekFrom::Start(0))
            .map_err(|_| Failed::Invalid)?;
        return write_png(input, output, PngEffort::Small, cancel);
    }
    let pixels = u64::from(info.width) * u64::from(info.height);
    if pixels > 32_000_000 {
        return Err(Failed::DecodeBudget);
    }
    drop(reader);
    input
        .seek(SeekFrom::Start(0))
        .map_err(|_| Failed::Invalid)?;
    let decoder = PngDecoder::with_limits(BufReader::new(input), limits()).map_err(decode_error)?;
    let rgba = DynamicImage::from_decoder(decoder)
        .map_err(decode_error)?
        .into_rgba8();
    check_cancel(cancel)?;
    let image = quantizr::Image::new(rgba.as_raw(), rgba.width() as usize, rgba.height() as usize)
        .map_err(|_| Failed::Invalid)?;
    let mut result = quantizr::QuantizeResult::quantize(&image, &quantizr::Options::default());
    // A modest amount of dithering retains smooth gradients without adding noise everywhere.
    result
        .set_dithering_level(0.35)
        .map_err(|_| Failed::Invalid)?;
    check_cancel(cancel)?;
    let mut indices = vec![0u8; pixels as usize];
    result
        .remap_image(&image, &mut indices)
        .map_err(|_| Failed::Invalid)?;
    let palette = result.get_palette();
    let colors = &palette.entries[..palette.count as usize];
    info.color_type = png::ColorType::Indexed;
    info.bit_depth = png::BitDepth::Eight;
    info.interlaced = false;
    info.palette = Some(Cow::Owned(
        colors.iter().flat_map(|c| [c.r, c.g, c.b]).collect(),
    ));
    info.trns = colors
        .iter()
        .any(|c| c.a != 255)
        .then(|| Cow::Owned(colors.iter().map(|c| c.a).collect()));
    info.sbit = None;
    info.bkgd = None;
    let mut encoder = png::Encoder::with_info(output, info).map_err(|_| Failed::Invalid)?;
    encoder.set_compression(png::Compression::Balanced);
    check_cancel(cancel)?;
    let mut writer = encoder.write_header().map_err(|_| Failed::Temporary)?;
    writer
        .write_image_data(&indices)
        .map_err(|_| Failed::Temporary)?;
    writer.finish().map_err(|_| Failed::Temporary)
}

fn png_error(error: png::DecodingError) -> Failed {
    if matches!(error, png::DecodingError::LimitsExceeded) {
        Failed::DecodeBudget
    } else {
        Failed::Invalid
    }
}

pub(super) fn write_jpeg(
    input: File,
    output: &mut impl Write,
    settings: ImageSettings,
    cancel: &Cancel,
) -> Result<(), Failed> {
    let mut decoder = jpeg_decoder(BufReader::new(input))?;
    let icc = decoder.icc_profile().map_err(decode_error)?;
    let exif = decoder.exif_metadata().map_err(decode_error)?;
    let image = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    check_cancel(cancel)?;
    let image = downsize(image, settings.edge);
    encode_jpeg(
        JpegEncoder::new_with_quality(output, settings.quality),
        &image,
        icc,
        exif,
    )
}

pub(super) fn encode_jpeg(
    mut encoder: JpegEncoder<impl Write>,
    image: &DynamicImage,
    icc: Option<Vec<u8>>,
    exif: Option<Vec<u8>>,
) -> Result<(), Failed> {
    if let Some(profile) = icc {
        encoder
            .set_icc_profile(profile)
            .map_err(|_| Failed::Invalid)?;
    }
    if let Some(exif) = exif {
        encoder
            .set_exif_metadata(exif)
            .map_err(|_| Failed::Invalid)?;
    }
    encoder.encode_image(image).map_err(decode_error)
}

pub(super) fn write_webp(
    input: File,
    output: &mut impl Write,
    settings: ImageSettings,
    cancel: &Cancel,
) -> Result<(), Failed> {
    let mut decoder = WebPDecoder::new(BufReader::new(input)).map_err(decode_error)?;
    if decoder.has_animation() {
        return Err(Failed::UnsupportedVariant);
    }
    decoder.set_limits(limits()).map_err(decode_error)?;
    let dimensions = decoder.dimensions();
    validate_dimensions(dimensions)?;
    if decoder
        .total_bytes()
        .max(u64::from(dimensions.0) * u64::from(dimensions.1) * 4)
        > DECODE_BUDGET
    {
        return Err(Failed::DecodeBudget);
    }
    let icc = decoder
        .icc_profile()
        .map_err(decode_error)?
        .filter(|profile| profile.get(16..20) == Some(b"RGB "));
    let exif = decoder.exif_metadata().map_err(decode_error)?;
    let xmp = decoder.xmp_metadata().map_err(decode_error)?;
    let image = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    check_cancel(cancel)?;
    let edge = settings.edge.unwrap_or(WEBP_MAX_EDGE).min(WEBP_MAX_EDGE);
    let rgba = downsize(image, Some(edge)).into_rgba8();
    check_cancel(cancel)?;
    let mut encoded = ptr::null_mut();
    let width = rgba.width() as i32;
    let height = rgba.height() as i32;
    // The RGBA allocation spans height rows at width * 4 bytes each. libwebp
    // retains no input pointers after the call and allocates the result with WebPMalloc.
    let size = unsafe {
        webp::WebPEncodeRGBA(
            rgba.as_raw().as_ptr(),
            width,
            height,
            width * 4,
            f32::from(settings.quality),
            &mut encoded,
        )
    };
    drop(rgba);
    let encoded = WebpBuffer(webp::WebPData {
        bytes: encoded,
        size,
    });
    check_cancel(cancel)?;
    if size == 0 || encoded.0.bytes.is_null() {
        return Err(Failed::Invalid);
    }
    let metadata = [(c"ICCP", icc), (c"EXIF", exif), (c"XMP ", xmp)];
    if metadata.iter().all(|(_, bytes)| bytes.is_none()) {
        return encoded.write(output);
    }
    // Mux keeps the encoded bytes borrowed until it is dropped. Metadata chunks
    // are copied because their Vecs go out of scope during the loop.
    let mux = WebpMux(
        NonNull::new(unsafe {
            webp::WebPMuxCreateInternal(&encoded.0, 0, webp::WebPGetMuxABIVersion())
        })
        .ok_or(Failed::Invalid)?,
    );
    for (tag, bytes) in metadata {
        if let Some(bytes) = bytes {
            let chunk = webp::WebPData {
                bytes: bytes.as_ptr(),
                size: bytes.len(),
            };
            if unsafe { webp::WebPMuxSetChunk(mux.0.as_ptr(), tag.as_ptr(), &chunk, 1) }
                != webp::WebPMuxError::WEBP_MUX_OK
            {
                return Err(Failed::Invalid);
            }
        }
    }
    let mut assembled = WebpBuffer(webp::WebPData {
        bytes: ptr::null(),
        size: 0,
    });
    if unsafe { webp::WebPMuxAssemble(mux.0.as_ptr(), &mut assembled.0) }
        != webp::WebPMuxError::WEBP_MUX_OK
    {
        return Err(Failed::Invalid);
    }
    assembled.write(output)
}

struct WebpBuffer(webp::WebPData);

impl WebpBuffer {
    fn write(&self, output: &mut impl Write) -> Result<(), Failed> {
        if self.0.bytes.is_null() || self.0.size == 0 || self.0.size > isize::MAX as usize {
            return Err(Failed::Invalid);
        }
        // The successful encode/mux call owns size initialized bytes until Drop.
        let bytes = unsafe { std::slice::from_raw_parts(self.0.bytes, self.0.size) };
        output.write_all(bytes).map_err(|_| Failed::Temporary)
    }
}

impl Drop for WebpBuffer {
    fn drop(&mut self) {
        unsafe { webp::WebPFree(self.0.bytes.cast_mut().cast()) };
    }
}

struct WebpMux(NonNull<webp::WebPMux>);

impl Drop for WebpMux {
    fn drop(&mut self) {
        unsafe { webp::WebPMuxDelete(self.0.as_ptr()) };
    }
}
