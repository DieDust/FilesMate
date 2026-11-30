//! Bounded GIF composition. Scan the complete block stream before decoding so
//! every admitted frame shares one display size and none is silently discarded.
use fm_contracts::Cancel;
use image::{AnimationDecoder, ImageDecoder};
use std::io::{self, BufRead, Cursor, Read, Seek, SeekFrom};
use std::time::{Duration, Instant};

const MAX_FRAMES: usize = 240;
const MAX_BYTES: usize = 20 * 1024 * 1024;
const DECODER_BYTES: u64 = 64 * 1024 * 1024;
const TIME_BUDGET: Duration = Duration::from_secs(5);

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn checkpoint(cancel: &Cancel, started: Instant) -> io::Result<()> {
    if cancel.is_cancelled() {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "GIF animation cancelled"));
    }
    if started.elapsed() > TIME_BUDGET {
        return Err(io::Error::new(io::ErrorKind::TimedOut, "GIF composition exceeded time budget"));
    }
    Ok(())
}

/// Decoder reads remain cancellable between compressed input operations, not
/// just between complete output frames. This remains a cooperative soft limit.
struct CheckedReader<'a> {
    input: Cursor<&'a [u8]>,
    cancel: &'a Cancel,
    started: Instant,
}
impl Read for CheckedReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        checkpoint(self.cancel, self.started)?;
        self.input.read(buffer)
    }
}
impl BufRead for CheckedReader<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        checkpoint(self.cancel, self.started)?;
        self.input.fill_buf()
    }
    fn consume(&mut self, amount: usize) { self.input.consume(amount); }
}
impl Seek for CheckedReader<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        checkpoint(self.cancel, self.started)?;
        self.input.seek(position)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Manifest {
    width: u32,
    height: u32,
    frames: usize,
    largest_frame_pixels: u64,
    plays:u32,
}
struct Scanner<'a> {
    bytes: &'a [u8],
    position: usize,
    cancel: &'a Cancel,
    started: Instant,
}
impl<'a> Scanner<'a> {
    fn take(&mut self, length: usize) -> io::Result<&'a [u8]> {
        let end = self.position.checked_add(length).ok_or_else(|| invalid("GIF block length overflow"))?;
        let bytes = self.bytes.get(self.position..end).ok_or_else(|| invalid("GIF block is truncated"))?;
        self.position = end;
        Ok(bytes)
    }
    fn byte(&mut self) -> io::Result<u8> { Ok(self.take(1)?[0]) }
    fn palette(&mut self, packed: u8) -> io::Result<()> {
        if packed & 0x80 != 0 {
            let colors = 1usize << (usize::from(packed & 7) + 1);
            self.take(colors * 3)?;
        }
        Ok(())
    }
    fn subblocks(&mut self) -> io::Result<()> {
        loop {
            checkpoint(self.cancel, self.started)?;
            let length = usize::from(self.byte()?);
            if length == 0 { return Ok(()); }
            self.take(length)?;
        }
    }
}

fn manifest(bytes: &[u8], cancel: &Cancel, started: Instant) -> io::Result<Manifest> {
    let mut scan = Scanner {bytes, position: 0, cancel, started};
    let signature = scan.take(6)?;
    if signature != b"GIF87a" && signature != b"GIF89a" {
        return Err(invalid("invalid GIF signature"));
    }
    let screen = scan.take(7)?;
    let width = u32::from(u16::from_le_bytes([screen[0], screen[1]]));
    let height = u32::from(u16::from_le_bytes([screen[2], screen[3]]));
    if width == 0 || height == 0 { return Err(invalid("invalid GIF logical screen")); }
    scan.palette(screen[4])?;
    let mut plays=1u32;
    let mut frames = 0usize;
    let mut largest_frame_pixels = 0;
    loop {
        checkpoint(cancel, started)?;
        match scan.byte()? {
            0x3b => {
                if frames == 0 { return Err(invalid("GIF contains no image frames")); }
                return Ok(Manifest {width, height, frames, largest_frame_pixels,plays});
            }
            0x21 => {
                // Labels include Graphic Control, Application, Comment and
                // Plain Text. Their payload bytes cannot be image separators.
                let label=scan.byte()?;
                if label==0xff {
                    let length=usize::from(scan.byte()?);let app=scan.take(length)?;
                    if app==b"NETSCAPE2.0"||app==b"ANIMEXTS1.0" {
                        if scan.byte()?!=3||scan.byte()?!=1{return Err(invalid("invalid GIF loop control"));}
                        let repeat=scan.take(2)?;let repeat=u16::from_le_bytes([repeat[0],repeat[1]]);
                        plays=if repeat==0{0}else{u32::from(repeat)+1};
                    }
                    scan.subblocks()?;
                }else{scan.subblocks()?;}
            }
            0x2c => {
                let descriptor = scan.take(9)?;
                let frame_width = u32::from(u16::from_le_bytes([descriptor[4], descriptor[5]]));
                let frame_height = u32::from(u16::from_le_bytes([descriptor[6], descriptor[7]]));
                if frame_width == 0 || frame_height == 0 { return Err(invalid("invalid GIF image descriptor")); }
                largest_frame_pixels = largest_frame_pixels.max(u64::from(frame_width) * u64::from(frame_height));
                scan.palette(descriptor[8])?;
                if !(1..=8).contains(&scan.byte()?) { return Err(invalid("invalid GIF LZW code size")); }
                scan.subblocks()?;
                frames += 1;
                if frames > MAX_FRAMES { return Err(invalid("GIF frame count exceeds composition budget")); }
            }
            _ => return Err(invalid("unexpected GIF block")),
        }
    }
}

fn frame_size(width: u32, height: u32, edge: u32, count: usize) -> io::Result<(u32, u32)> {
    let (width, height) = crate::image_decode::scaled_size(width, height, edge)?;
    if count == 0 || count > MAX_FRAMES { return Err(invalid("invalid GIF frame count")); }
    let pixels = (MAX_BYTES / count / 4) as u64;
    let source = u64::from(width) * u64::from(height);
    if source <= pixels { return Ok((width, height)); }
    let scale = (pixels as f64 / source as f64).sqrt();
    let mut width = (f64::from(width) * scale).floor().max(1.) as u32;
    let mut height = (f64::from(height) * scale).floor().max(1.) as u32;
    // Account for a one-pixel extreme aspect and floating-point rounding.
    if u64::from(width) * u64::from(height) > pixels {
        if width >= height { width = (pixels / u64::from(height)).max(1) as u32; }
        else { height = (pixels / u64::from(width)).max(1) as u32; }
    }
    Ok((width, height))
}

pub fn read(bytes: &[u8], edge: u32, cancel: &Cancel) -> io::Result<Option<crate::Animation>> {
    let started = Instant::now();
    checkpoint(cancel, started)?;
    let Some(signature) = bytes.get(..6) else { return Ok(None); };
    if signature != b"GIF87a" && signature != b"GIF89a" { return Ok(None); }
    if bytes.len() as u64 > crate::IMAGE_FILE_BYTES { return Err(invalid("GIF source bytes exceed budget")); }
    let info = manifest(bytes, cancel, started)?;
    if info.frames == 1 { return Ok(None); }
    if u64::from(info.width) * u64::from(info.height) > crate::IMAGE_PIXELS
        || info.largest_frame_pixels > crate::IMAGE_PIXELS {
        return Err(invalid("GIF source pixels exceed composition budget"));
    }
    let (target_width, target_height) = frame_size(info.width, info.height, edge, info.frames)?;
    // Share interactive decode admission with APNG/WIC preview requests.
    let _permit = crate::decoder::acquire(cancel)?;
    checkpoint(cancel, started)?;
    let input = CheckedReader {input: Cursor::new(bytes), cancel, started};
    let mut decoder = image::codecs::gif::GifDecoder::new(input).map_err(io::Error::other)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(u32::from(u16::MAX));
    limits.max_image_height = Some(u32::from(u16::MAX));
    limits.max_alloc = Some(DECODER_BYTES);
    decoder.set_limits(limits).map_err(io::Error::other)?;
    if decoder.dimensions() != (info.width, info.height) { return Err(invalid("GIF logical screen changed")); }
    let mut decoded = decoder.into_frames();
    let mut frames = Vec::with_capacity(info.frames);
    let mut retained = 0usize;
    loop {
        checkpoint(cancel, started)?;
        let Some(frame) = decoded.next() else { break; };
        checkpoint(cancel, started)?;
        if frames.len() >= info.frames { return Err(invalid("GIF frame count changed")); }
        let frame = frame.map_err(io::Error::other)?;
        if frame.buffer().dimensions() != (info.width, info.height) {
            return Err(invalid("GIF composed frame geometry changed"));
        }
        let (numerator, denominator) = frame.delay().numer_denom_ms();
        if denominator == 0 { return Err(invalid("invalid GIF frame delay")); }
        let delay=frame.delay();
        let mut buffer = if frame.buffer().dimensions() == (target_width, target_height) { frame.into_buffer() }
            else { image::imageops::resize(frame.buffer(), target_width, target_height, image::imageops::FilterType::Triangle) };
        checkpoint(cancel, started)?;
        retained = retained.checked_add(buffer.as_raw().capacity()).ok_or_else(|| invalid("GIF retained bytes overflow"))?;
        if retained > MAX_BYTES { return Err(invalid("GIF retained pixels exceed budget")); }
        for pixel in buffer.chunks_exact_mut(4) { pixel.swap(0, 2); }
        frames.push(image::Frame::from_parts(buffer, 0, 0, delay));
    }
    checkpoint(cancel, started)?;
    if frames.len() != info.frames { return Err(invalid("GIF animation is incomplete")); }
    Ok(Some(crate::Animation(frames,info.plays)))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(count: usize) -> Vec<u8> {
        let mut bytes = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\xff\x00\x00\x00\xff\x00".to_vec();
        // An extension containing separator/trailer bytes must not add frames.
        bytes.extend_from_slice(&[0x21, 0xfe, 3, 0x2c, 0x3b, 0x21, 0]);
        for index in 0..count {
            let delay = if index % 2 == 0 {5} else {12};
            bytes.extend_from_slice(&[0x21, 0xf9, 4, 8, delay, 0, 0, 0]);
            bytes.extend_from_slice(&[0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2]);
            bytes.extend_from_slice(&[if index % 2 == 0 {0x44} else {0x4c}, 1, 0]);
        }
        bytes.push(0x3b);
        bytes
    }
    #[test]
    fn complete_scan_counts_descriptors_and_skips_extension_payloads() {
        let cancel = Cancel::default();
        let bytes = fixture(2);
        assert_eq!(manifest(&bytes, &cancel, Instant::now()).unwrap(),
            Manifest {width: 1, height: 1, frames: 2, largest_frame_pixels: 1,plays:1});
        for end in [5, 12, 17, bytes.len()-2, bytes.len()-1] {
            assert!(manifest(&bytes[..end], &cancel, Instant::now()).is_err());
        }
        assert!(manifest(&fixture(MAX_FRAMES+1), &cancel, Instant::now()).is_err());
    }
    #[test]
    fn all_frames_receive_one_budgeted_size_including_extreme_aspects() {
        for count in [2, 42, 240] {
            for (width,height) in [(4096,2048),(2048,4096),(65535,1)] {
                let (w,h)=frame_size(width,height,2000,count).unwrap();
                assert!(w>0 && h>0 && w<=width && h<=height);
                assert!(w as usize*h as usize*4*count<=MAX_BYTES);
            }
        }
        assert!(frame_size(20,10,2000,MAX_FRAMES+1).is_err());
    }
    #[test]
    fn two_real_frames_keep_colors_delays_and_complete_length() {
        let cancel = Cancel::default();
        let animation = read(&fixture(2), 500, &cancel).unwrap().unwrap();
        assert_eq!(animation.len(),2);
        assert_eq!(animation[0].buffer().as_raw().as_slice(), &[0,0,255,255]);
        assert_eq!(animation[1].buffer().as_raw().as_slice(), &[0,255,0,255]);
        assert_eq!(animation[0].delay().numer_denom_ms(), (50,1));
        assert_eq!(animation[1].delay().numer_denom_ms(), (120,1));
        assert!(read(&fixture(1),500,&cancel).unwrap().is_none());
        cancel.cancel();
        assert_eq!(read(&fixture(2),500,&cancel).unwrap_err().kind(),io::ErrorKind::Interrupted);
    }
}
