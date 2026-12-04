mod ghostscript;
mod placement;

use super::{Failed, ImageSettings, PdfProfile, PdfStats, check_cancel, raster};
use fm_contracts::Cancel;
use image::{DynamicImage, GrayImage, ImageDecoder, RgbImage, codecs::jpeg::JpegEncoder};
use lopdf::{Document, LoadOptions, Object, ObjectId, SaveOptions, Stream};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{Cursor, Read, Write},
    path::Path,
};

const MAX_DOCUMENT_BYTES: u64 = 512 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 192 * 1024 * 1024;

pub(super) fn load(input: File) -> Result<Document, Failed> {
    if input.metadata().map_err(|_| Failed::Invalid)?.len() > MAX_DOCUMENT_BYTES {
        return Err(Failed::Size);
    }
    Document::load_from_with_options(
        input.take(MAX_DOCUMENT_BYTES + 1),
        LoadOptions {
            strict: true,
            max_decompressed_size: Some(16 * 1024 * 1024),
            ..LoadOptions::default()
        },
    )
    .map_err(|_| Failed::Invalid)
}

pub(super) fn write(
    input: File,
    output: &mut impl Write,
    settings: Option<ImageSettings>,
    cancel: &Cancel,
) -> Result<(usize, Option<PdfStats>), Failed> {
    let mut document = load(input)?;
    let pages = admit(&document)?;
    let stats = settings
        .map(|settings| optimize_images(&mut document, settings, &HashMap::new(), cancel))
        .transpose()?;
    save(&mut document, output, cancel)?;
    Ok((pages, stats))
}

pub(super) fn write_profile(
    source: &Path,
    input: File,
    output: &mut impl Write,
    profile: PdfProfile,
    cancel: &Cancel,
) -> Result<(usize, PdfStats), Failed> {
    let mut document = load(input)?;
    let pages = admit(&document)?;
    if let Some(engine) = ghostscript::installed()
        && ghostscript::can_rewrite(&document)
    {
        match ghostscript::compress(engine, source, &document, profile, cancel) {
            Ok(candidate) => {
                let mut input = File::open(candidate.path()).map_err(|_| Failed::Temporary)?;
                let mut buf = [0u8; 64 * 1024];
                loop {
                    check_cancel(cancel)?;
                    let read = input.read(&mut buf).map_err(|_| Failed::Temporary)?;
                    if read == 0 {
                        break;
                    }
                    output
                        .write_all(&buf[..read])
                        .map_err(|_| Failed::Temporary)?;
                }
                return Ok((
                    pages,
                    PdfStats {
                        ghostscript: true,
                        ..PdfStats::default()
                    },
                ));
            }
            Err(Failed::Cancelled) => return Err(Failed::Cancelled),
            Err(_) => {}
        }
    }
    let (ppi, quality, edge) = match profile {
        PdfProfile::Balanced => (150., 70, 1650),
        PdfProfile::Small => (96., 55, 1100),
    };
    let placed_edges = placement::image_edges(&document, ppi, cancel)?;
    let stats = optimize_images(
        &mut document,
        ImageSettings {
            quality,
            edge: Some(edge),
        },
        &placed_edges,
        cancel,
    )?;
    save(&mut document, output, cancel)?;
    Ok((pages, stats))
}

fn admit(document: &Document) -> Result<usize, Failed> {
    let pages = document.get_pages().len();
    if pages == 0
        || document.is_encrypted()
        || document.objects.len() > 150_000
        || document.objects.values().any(|object| {
            object
                .as_dict()
                .is_ok_and(|dict| dict.has(b"ByteRange") || dict.has(b"DocMDP"))
        })
    {
        return Err(Failed::Invalid);
    }

    Ok(pages)
}

fn save(document: &mut Document, output: &mut impl Write, cancel: &Cancel) -> Result<(), Failed> {
    check_cancel(cancel)?;
    document.compress();
    let options = SaveOptions::builder()
        .use_object_streams(true)
        .use_xref_streams(true)
        .compression_level(6)
        .build();
    document
        .save_with_options(output, options)
        .map_err(|_| Failed::Temporary)?;
    Ok(())
}

fn optimize_images(
    document: &mut Document,
    settings: ImageSettings,
    placed_edges: &HashMap<ObjectId, u32>,
    cancel: &Cancel,
) -> Result<PdfStats, Failed> {
    let ids: Vec<_> = document
        .objects
        .iter()
        .filter_map(|(id, object)| {
            let stream = object.as_stream().ok()?;
            let kind = stream
                .dict
                .get_deref(b"Subtype", document)
                .ok()?
                .as_name()
                .ok()?;
            (kind == b"Image").then_some(*id)
        })
        .collect();
    // An alpha image also has subtype Image. Keep its samples and dimensions intact.
    let masks: HashSet<ObjectId> = ids
        .iter()
        .filter_map(|id| document.objects.get(id)?.as_stream().ok())
        .flat_map(|stream| {
            [b"SMask".as_slice(), b"Mask"]
                .into_iter()
                .filter_map(|key| stream.dict.get(key).ok()?.as_reference().ok())
        })
        .collect();
    let mut stats = PdfStats::default();
    for id in ids {
        check_cancel(cancel)?;
        if masks.contains(&id) {
            continue;
        }
        stats.images += 1;
        let Ok(stream) = document.objects[&id].as_stream() else {
            continue;
        };
        let image_settings = ImageSettings {
            edge: placed_edges.get(&id).copied().or(settings.edge),
            ..settings
        };
        let Some(new) = recompress(stream, document, image_settings, cancel) else {
            continue;
        };
        let Some(Object::Stream(stream)) = document.objects.get_mut(&id) else {
            continue;
        };
        stream.dict.set("Width", i64::from(new.width));
        stream.dict.set("Height", i64::from(new.height));
        stream.dict.set("BitsPerComponent", 8);
        stream
            .dict
            .set("Filter", Object::Name(b"DCTDecode".to_vec()));
        stream.dict.remove(b"DecodeParms");
        if new.expand_palette {
            stream
                .dict
                .set("ColorSpace", Object::Name(b"DeviceRGB".to_vec()));
            stream.dict.remove(b"Decode");
        }
        stream.set_content(new.jpeg);
        stats.changed += 1;
    }
    Ok(stats)
}

enum Samples<'a> {
    Gray,
    Rgb,
    Indexed { last: usize, table: &'a Object },
}

struct Replacement {
    jpeg: Vec<u8>,
    width: u32,
    height: u32,
    expand_palette: bool,
}

fn recompress(
    stream: &Stream,
    document: &Document,
    settings: ImageSettings,
    cancel: &Cancel,
) -> Option<Replacement> {
    if stream.content.len() < 1024
        || [b"Mask".as_slice(), b"Alternates"]
            .iter()
            .any(|key| stream.dict.has(key))
    {
        return None;
    }
    let get = |key: &[u8]| stream.dict.get_deref(key, document).ok();
    let number = |key: &[u8]| get(key)?.as_i64().ok();
    if matches!(get(b"ImageMask"), Some(Object::Boolean(true)))
        || number(b"SMaskInData").unwrap_or(0) != 0
    {
        return None;
    }
    let width = u32::try_from(number(b"Width")?).ok()?;
    let height = u32::try_from(number(b"Height")?).ok()?;
    raster::validate_dimensions((width, height)).ok()?;
    let bits = u8::try_from(number(b"BitsPerComponent")?).ok()?;
    let samples = color_samples(get(b"ColorSpace")?, document)?;
    let components: usize = if matches!(samples, Samples::Gray) {
        1
    } else {
        3
    };
    let expand_palette = matches!(samples, Samples::Indexed { .. });
    if let Some(decode) = get(b"Decode") {
        let pairs = decode.as_array().ok()?;
        let (count, upper) = if expand_palette {
            (1, f32::from(2u16.checked_pow(u32::from(bits))? - 1))
        } else {
            (components, 1.)
        };
        if pairs.len() != count * 2
            || !pairs.chunks_exact(2).all(|pair| {
                pair[0].as_float().ok() == Some(0.) && pair[1].as_float().ok() == Some(upper)
            })
        {
            return None;
        }
    }
    let output_bytes = width as usize * height as usize * components;
    if output_bytes > MAX_IMAGE_BYTES {
        return None;
    }
    let (image, exif, icc) =
        if bits == 8 && !expand_palette && get(b"Filter").is_some_and(jpeg_filter) {
            if components == 3
                && get(b"DecodeParms").is_some_and(|params| {
                    let params = params
                        .as_array()
                        .ok()
                        .and_then(|array| array.first())
                        .unwrap_or(params);
                    document
                        .dereference(params)
                        .ok()
                        .and_then(|(_, object)| object.as_dict().ok())
                        .and_then(|dict| dict.get_deref(b"ColorTransform", document).ok())
                        .and_then(|value| value.as_i64().ok())
                        == Some(0)
                })
            {
                return None;
            }
            let mut decoder = raster::jpeg_decoder(Cursor::new(&stream.content)).ok()?;
            if decoder.dimensions() != (width, height)
                || usize::from(decoder.color_type().channel_count()) != components
            {
                return None;
            }
            let exif = decoder.exif_metadata().ok()?;
            let icc = decoder.icc_profile().ok()?;
            (DynamicImage::from_decoder(decoder).ok()?, exif, icc)
        } else {
            let image = decoded_samples(stream, document, samples, bits, width, height, cancel)?;
            (image, None, None)
        };
    check_cancel(cancel).ok()?;
    let edge = if stream.dict.has(b"SMask") {
        None
    } else {
        settings.edge
    };
    let image = raster::downsize(image, edge);
    let mut jpeg = Vec::new();
    raster::encode_jpeg(
        JpegEncoder::new_with_quality(&mut jpeg, settings.quality),
        &image,
        icc,
        exif,
    )
    .ok()?;
    (jpeg.len() < stream.content.len()).then_some(Replacement {
        jpeg,
        width: image.width(),
        height: image.height(),
        expand_palette,
    })
}

fn jpeg_filter(filter: &Object) -> bool {
    match filter {
        Object::Name(name) => matches!(name.as_slice(), b"DCTDecode" | b"DCT"),
        Object::Array(filters) if filters.len() == 1 => jpeg_filter(&filters[0]),
        _ => false,
    }
}

fn color_samples<'a>(space: &'a Object, document: &'a Document) -> Option<Samples<'a>> {
    if let Ok(name) = space.as_name() {
        return match name {
            b"DeviceGray" | b"G" => Some(Samples::Gray),
            b"DeviceRGB" | b"RGB" => Some(Samples::Rgb),
            _ => None,
        };
    }
    let fields = space.as_array().ok()?;
    match fields.first()?.as_name().ok()? {
        b"CalGray" => Some(Samples::Gray),
        b"CalRGB" => Some(Samples::Rgb),
        b"ICCBased" => {
            let profile = document
                .dereference(fields.get(1)?)
                .ok()?
                .1
                .as_stream()
                .ok()?;
            match profile.dict.get_deref(b"N", document).ok()?.as_i64().ok()? {
                1 => Some(Samples::Gray),
                3 => Some(Samples::Rgb),
                _ => None,
            }
        }
        b"Indexed" | b"I" => {
            let base = document
                .dereference(fields.get(1)?)
                .ok()?
                .1
                .as_name()
                .ok()?;
            if !matches!(base, b"DeviceRGB" | b"RGB") {
                return None;
            }
            let last = usize::from(u8::try_from(fields.get(2)?.as_i64().ok()?).ok()?);
            let table = document.dereference(fields.get(3)?).ok()?.1;
            Some(Samples::Indexed { last, table })
        }
        _ => None,
    }
}

fn decoded_samples(
    stream: &Stream,
    document: &Document,
    samples: Samples<'_>,
    bits: u8,
    width: u32,
    height: u32,
    cancel: &Cancel,
) -> Option<DynamicImage> {
    let components = match (&samples, bits) {
        (Samples::Rgb, 8) => 3,
        (Samples::Gray, 8) | (Samples::Indexed { .. }, 1 | 2 | 4 | 8) => 1,
        _ => return None,
    };
    let stride = (width as usize * components * usize::from(bits)).div_ceil(8);
    let len = stride * height as usize;
    // A PNG predictor can store one additional filter byte per row.
    let bytes = decode_stream(stream, document, len + height as usize)?;
    if bytes.len() != len {
        return None;
    }
    match samples {
        Samples::Gray => GrayImage::from_raw(width, height, bytes).map(DynamicImage::ImageLuma8),
        Samples::Rgb => RgbImage::from_raw(width, height, bytes).map(DynamicImage::ImageRgb8),
        Samples::Indexed { last, table } => {
            let lookup = match table {
                Object::String(bytes, _) => std::borrow::Cow::Borrowed(bytes.as_slice()),
                Object::Stream(stream) => {
                    std::borrow::Cow::Owned(decode_stream(stream, document, (last + 1) * 3)?)
                }
                _ => return None,
            };
            if lookup.len() < (last + 1) * 3 {
                return None;
            }
            let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
            for row in bytes.chunks_exact(stride) {
                check_cancel(cancel).ok()?;
                for x in 0..width as usize {
                    let offset = x * usize::from(bits);
                    let shift = 8 - usize::from(bits) - offset % 8;
                    let index = (usize::from(row[offset / 8]) >> shift) & ((1 << bits) - 1);
                    let index = index.min(last) * 3;
                    rgb.extend_from_slice(&lookup[index..index + 3]);
                }
            }
            RgbImage::from_raw(width, height, rgb).map(DynamicImage::ImageRgb8)
        }
    }
}

fn decode_stream(stream: &Stream, document: &Document, limit: usize) -> Option<Vec<u8>> {
    if !stream.dict.has(b"Filter") {
        return (stream.content.len() <= limit).then(|| stream.content.clone());
    }
    let resolve = |key: &[u8]| stream.dict.get_deref(key, document).ok().cloned();
    if [b"Filter".as_slice(), b"DecodeParms"].iter().any(|key| {
        stream
            .dict
            .get(key)
            .is_ok_and(|value| matches!(value, Object::Reference(_) | Object::Array(_)))
    }) {
        let mut copy = stream.clone();
        for key in [b"Filter".as_slice(), b"DecodeParms"] {
            if let Some(mut value) = resolve(key) {
                if let Object::Array(entries) = &mut value {
                    for entry in entries {
                        *entry = document.dereference(entry).ok()?.1.clone();
                    }
                }
                copy.dict.set(key, value);
            }
        }
        copy.decompressed_content_with_limit(limit).ok()
    } else {
        stream.decompressed_content_with_limit(limit).ok()
    }
}
