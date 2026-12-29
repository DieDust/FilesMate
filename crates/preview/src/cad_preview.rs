//! Saved drawings, never live CAD geometry. This module runs only in the
//! limited preview worker. It does not load a CAD application or references.
use crate::Pixels;
use fm_contracts::LocatedFile;
use std::io::{self, Cursor, Read, Seek, SeekFrom};

const OLE: &[u8; 8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";
const MARK: &[u8; 6] = b"\x14\0\x06\0\x08\0";
const PNG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const MAX_STREAM: usize = 4 * 1024 * 1024;

fn unavailable() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "No supported saved CAD thumbnail",
    )
}

pub(super) fn embedded(file: &LocatedFile, edge: u32) -> io::Result<Pixels> {
    let extension = file
        .path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if !matches!(
        extension.to_ascii_lowercase().as_str(),
        "sldprt" | "sldasm" | "slddrw"
    ) {
        return Err(unavailable());
    }
    let mut lease = fm_platform_windows::source_lease(&file.path, false)?;
    if fm_platform_windows::identity(&lease)? != file.id {
        return Err(unavailable());
    }
    let size = lease.metadata()?.len();
    let mut header = [0; 64];
    lease.read_exact(&mut header)?;
    if header.starts_with(OLE) {
        return legacy(&file.path, edge);
    }
    if !header.windows(MARK.len()).any(|m| m == MARK) {
        return Err(unavailable());
    }
    modern(&mut lease, size, header[7], edge)
}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

#[derive(Clone, Copy)]
struct Chunk {
    start: u64,
    compressed: usize,
    expanded: usize,
}

impl Chunk {
    fn image(self, file: &mut (impl Read + Seek), png: bool, edge: u32) -> io::Result<Pixels> {
        if self.compressed > MAX_STREAM || !(8..=MAX_STREAM).contains(&self.expanded) {
            return Err(unavailable());
        }
        file.seek(SeekFrom::Start(self.start))?;
        let mut compressed = vec![0; self.compressed];
        file.read_exact(&mut compressed)?;
        let mut decoded = vec![0; self.expanded + 1];
        let mut inflater = flate2::Decompress::new(false);
        let status = inflater
            .decompress(&compressed, &mut decoded, flate2::FlushDecompress::Finish)
            .map_err(|_| unavailable())?;
        if status != flate2::Status::StreamEnd
            || inflater.total_out() != self.expanded as u64
            || inflater.total_in() != self.compressed as u64
        {
            return Err(unavailable());
        }
        picture(&decoded[..self.expanded], png, edge)
    }
}

// Modern documents have inline stream headers with little-endian lengths.
// Skip over geometry by offset. Bound both bytes read and seeks even on
// malformed files. Never search arbitrary compressed data for image signatures.
fn modern(file: &mut (impl Read + Seek), size: u64, rotation: u8, edge: u32) -> io::Result<Pixels> {
    const PAGE: usize = 32 * 1024;
    const HEADER: usize = 30;
    const OVERLAP: usize = HEADER + 512;
    let mut page = vec![0; PAGE + OVERLAP];
    let mut pos = 0u64;
    let mut dib: Option<Chunk> = None;
    for _ in 0..128 {
        let n = (size - pos).min(page.len() as u64) as usize;
        if n < HEADER {
            break;
        }
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut page[..n])?;
        let mut i = 0;
        while i < PAGE && i + HEADER <= n {
            let h = &page[i..n];
            if &h[4..10] != MARK || u32_at(h, 14) < 65536 {
                i += 1;
                continue;
            }
            let compressed = u32_at(h, 18) as usize;
            let expanded = u32_at(h, 22) as usize;
            let namesize = u32_at(h, 26) as usize;
            if compressed == 0 || !(1..=512).contains(&namesize) || HEADER + namesize > h.len() {
                i += 1;
                continue;
            }
            let name = &h[HEADER..HEADER + namesize];
            let start = pos + (i + HEADER + namesize) as u64;
            if compressed as u64 > size - start {
                i += 1;
                continue;
            }
            let chunk = Chunk {
                start,
                compressed,
                expanded,
            };
            let matches = |s: &[u8]| {
                name.len() == s.len()
                    && name
                        .iter()
                        .zip(s)
                        .all(|(v, c)| v.rotate_left(u32::from(rotation)) == *c)
            };
            if matches(b"PreviewPNG") {
                if let Ok(image) = chunk.image(file, true, edge) {
                    return Ok(image);
                }
                // Stop after the first named PNG, even if it was corrupt.
                return dib.ok_or_else(unavailable)?.image(file, false, edge);
            } else if matches(b"Preview") {
                dib = Some(chunk);
            }
            i += HEADER + namesize + compressed;
        }
        if i + HEADER > n && n as u64 == size - pos {
            break;
        }
        pos += i as u64;
    }
    dib.ok_or_else(unavailable)?.image(file, false, edge)
}

// Only the two named, root-level preview streams are opened. Compound storage
// is read-only and cannot instantiate the document's associated application.
fn legacy(path: &std::path::Path, edge: u32) -> io::Result<Pixels> {
    use windows::Win32::System::Com::{StructuredStorage::StgOpenStorage, *};
    use windows::core::{HSTRING, w};
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }.map_err(io::Error::other)?;
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe {
                CoUninitialize();
            }
        }
    }
    let _apartment = Apartment;
    let storage = unsafe {
        StgOpenStorage(
            &HSTRING::from(path.as_os_str()),
            None,
            STGM_READ | STGM_SHARE_DENY_WRITE,
            None,
            0,
        )
    }
    .map_err(io::Error::other)?;
    for (name, png) in [(w!("PreviewPNG"), true), (w!("Preview"), false)] {
        let Ok(stream) =
            (unsafe { storage.OpenStream(name, None, STGM_READ | STGM_SHARE_EXCLUSIVE, 0) })
        else {
            continue;
        };
        let mut info = STATSTG::default();
        if unsafe { stream.Stat(&mut info, STATFLAG_NONAME) }.is_err()
            || !(8..=MAX_STREAM as u64).contains(&info.cbSize)
        {
            continue;
        }
        let mut bytes = vec![0; info.cbSize as usize];
        let mut count = 0;
        if unsafe {
            stream.Read(
                bytes.as_mut_ptr().cast(),
                bytes.len() as u32,
                Some(&mut count),
            )
        }
        .is_ok()
            && count as usize == bytes.len()
            && let Ok(image) = picture(&bytes, png, edge)
        {
            return Ok(image);
        }
    }
    Err(unavailable())
}

fn picture(bytes: &[u8], png: bool, edge: u32) -> io::Result<Pixels> {
    if png {
        if !bytes.starts_with(PNG) {
            return Err(unavailable());
        }
        return crate::decode_poster_scaled(bytes, edge, false);
    }
    // The legacy Preview stream is a length-prefixed Windows DIB (no BMP header).
    if bytes.len() < 44
        || u32_at(bytes, 0) as usize != bytes.len() - 4
        || !matches!(u32_at(bytes, 4), 40 | 108 | 124)
    {
        return Err(unavailable());
    }
    let width = u32_at(bytes, 8);
    let height = (u32_at(bytes, 12) as i32).unsigned_abs();
    if width == 0 || height == 0 || width > 4096 || height > 4096 || width * height > 4_194_304 {
        return Err(unavailable());
    }
    let bmp = image::codecs::bmp::BmpDecoder::new_without_file_header(Cursor::new(&bytes[4..]))
        .map_err(io::Error::other)?;
    let decoded = image::DynamicImage::from_decoder(bmp).map_err(io::Error::other)?;
    crate::poster_pixels(decoded, edge, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thumbnails::{is_cad, supports_file, validate_pixels, worker_pixels};
    use std::{io::Write, path::Path};

    #[test]
    fn cad_is_case_insensitive_and_not_a_blanket_image_decoder() {
        for s in [
            "面板.SLDPRT",
            "前门.SldAsm",
            "plan.slddrw",
            "drawing.DWG",
            "s.step",
        ] {
            assert!(is_cad(Path::new(s)) && supports_file(Path::new(s)));
        }
        for s in [
            "photo.png",
            "part.SLDPRT.bak",
            "thing.txt",
            "sldasm",
            "~temp.tmp",
        ] {
            assert!(!is_cad(Path::new(s)));
        }
    }

    fn chunk(name: &[u8], compressed: &[u8], size: usize) -> Vec<u8> {
        let mut bytes = vec![0u8; 30];
        bytes[4..10].copy_from_slice(MARK);
        bytes[14..18].copy_from_slice(&65536u32.to_le_bytes());
        bytes[18..22].copy_from_slice(&(compressed.len() as u32).to_le_bytes());
        bytes[22..26].copy_from_slice(&(size as u32).to_le_bytes());
        bytes[26..30].copy_from_slice(&(name.len() as u32).to_le_bytes());
        bytes.extend(name.iter().map(|v| v.rotate_right(4)));
        bytes.extend_from_slice(compressed);
        bytes
    }

    fn dib() -> Vec<u8> {
        let mut data = vec![0u8; 48];
        data[0] = 44;
        data[4] = 40;
        data[8] = 1;
        data[12] = 1;
        data[16] = 1;
        data[18] = 24;
        data[44..47].copy_from_slice(&[1, 2, 3]);
        data
    }

    fn compressed(bytes: &[u8]) -> Vec<u8> {
        let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(bytes).unwrap();
        enc.finish().unwrap()
    }

    fn extract(bytes: &[u8]) -> io::Result<Pixels> {
        modern(&mut Cursor::new(bytes), bytes.len() as u64, 4, 96)
    }

    #[test]
    fn named_preview_across_boundary_skips_geometry_and_prefers_png() {
        let mut png = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            4,
            2,
            image::Rgba([42, 61, 78, 255]),
        ))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
        let image = png.into_inner();
        let encoded = compressed(&image);
        let mut data = chunk(b"Geometry", &vec![0; 80000], 1_000_000);
        data.extend(chunk(b"Other", &encoded, image.len()));
        assert!(extract(&data).is_err());
        data.extend(chunk(b"Preview", &compressed(&dib()), dib().len()));
        assert_eq!(extract(&data).unwrap().width, 1);
        data.resize(80038 + 32768 - 10, 0);
        data.extend(chunk(b"PreviewPNG", &encoded, image.len()));
        let img = extract(&data).unwrap();
        assert_eq!((img.width, img.height), (4, 2));
        assert_eq!(&img.bgra[..4], &[78, 61, 42, 255]);
        validate_pixels(&img, 96).unwrap();
    }

    #[test]
    fn rejects_broken_or_oversized_streams_and_dimensions() {
        let p = compressed(&dib());
        let chunk_data = chunk(b"Preview", &p, dib().len());
        for length in 0..chunk_data.len() {
            assert!(extract(&chunk_data[..length]).is_err());
        }
        for size in [
            0,
            8,
            dib().len() - 1,
            dib().len() + 1,
            MAX_STREAM + 1,
            u32::MAX as usize,
        ] {
            assert!(extract(&chunk(b"Preview", &p, size)).is_err());
        }
        let mut corrupt = dib();
        corrupt[12..16].copy_from_slice(&i32::MIN.to_le_bytes());
        assert!(picture(&corrupt, false, 96).is_err());
        assert!(picture(&dib(), true, 96).is_err());
        assert!(extract(&chunk(b"PreviewPNG", &[0xff; 16], 64)).is_err());
    }

    #[test]
    #[ignore = "Requires the external SOLIDWORKS QA samples"]
    fn saved_part_assembly_and_drawing_previews() {
        let root = std::env::var_os("FM_CAD_TEST_ROOT").unwrap();
        for item in [
            "Part1.SLDPRT",
            "SketchAssm.SLDASM",
            "Assem5.SLDASM",
            "Cubes.SLDASM",
            "SW2026.SLDPRT",
            "Legacy.SLDPRT",
            "Table.SLDDRW",
            "Part64.SLDDRW",
        ] {
            let file = fm_platform_windows::locate(&Path::new(&root).join(item)).unwrap();
            let small = embedded(&file, 96).unwrap_or_else(|e| panic!("{item}: {e}"));
            validate_pixels(&small, 96).unwrap();
            let large = worker_pixels(&file, 256).unwrap();
            assert!(
                large
                    .bgra
                    .chunks_exact(4)
                    .any(|pixel| pixel != &large.bgra[..4])
            );
            println!(
                "{item}: {}x{} and {}x{}",
                small.width, small.height, large.width, large.height
            );
        }
    }
}
