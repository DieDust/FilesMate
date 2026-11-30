//! APNG composition retains every admitted frame and its delay. Display detail
//! adapts to a fixed total animation budget rather than silently dropping frames.
use fm_contracts::Cancel;
use image::{AnimationDecoder, ImageDecoder};
use std::io::{self, Cursor};
pub const MAX_BYTES: usize = 20 * 1024 * 1024;
const MAX_FRAMES: usize = 240;

pub fn png(bytes: &[u8], edge: u32, cancel: &Cancel) -> io::Result<Option<crate::Animation>> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192); limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    let decoder = image::codecs::png::PngDecoder::with_limits(Cursor::new(bytes), limits).map_err(io::Error::other)?;
    if !decoder.is_apng().map_err(io::Error::other)? { return Ok(None); }
    let (width, height) = decoder.dimensions();
    let (count,plays)=animation_control(bytes).ok_or_else(||io::Error::other("invalid APNG animation control"))?;
    if count == 0 || count > MAX_FRAMES || u64::from(width) * u64::from(height) > crate::IMAGE_PIXELS {
        return Err(io::Error::other("animation exceeds bounded composition budget"));
    }
    let frames = decoder.apng().map_err(io::Error::other)?.into_frames();
    compose(frames, (width, height), count, plays, edge, cancel).map(Some)
}

pub fn webp(bytes: &[u8], edge: u32, cancel: &Cancel) -> io::Result<Option<crate::Animation>> {
    use image::metadata::LoopCount;
    let decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)).map_err(io::Error::other)?;
    if !decoder.has_animation() { return Ok(None); }
    let dimensions = decoder.dimensions();
    let plays = match decoder.loop_count() {
        LoopCount::Infinite => 0,
        LoopCount::Finite(count) => count.get(),
    };
    let count = webp_frame_count(bytes).ok_or_else(|| io::Error::other("invalid animated WebP frames"))?;
    compose(decoder.into_frames(), dimensions, count, plays, edge, cancel).map(Some)
}

fn webp_frame_count(bytes: &[u8]) -> Option<usize> {
    if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WEBP" { return None; }
    let end = 8_usize.checked_add(u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?) as usize)?;
    if end > bytes.len() { return None; }
    let mut at = 12;
    let mut count = 0;
    while at < end {
        let chunk = bytes.get(at..at + 8)?;
        let len = u32::from_le_bytes(chunk[4..8].try_into().ok()?) as usize;
        if &chunk[..4] == b"ANMF" { count += 1; }
        at = at.checked_add(8 + len + len % 2)?;
    }
    (at == end && count > 0).then_some(count)
}

fn compose(iter: image::Frames<'_>, (width, height): (u32, u32), count: usize, plays: u32,
    edge: u32, cancel: &Cancel) -> io::Result<crate::Animation> {
    if u64::from(width) * u64::from(height) > crate::IMAGE_PIXELS {
        return Err(io::Error::other("animation source pixels exceed budget"));
    }
    let (target_width, target_height) = frame_size(width, height, edge, count)?;
    let _permit = crate::decoder::acquire(cancel)?;
    let mut frames = Vec::with_capacity(count);
    let mut retained = 0usize;
    let started = std::time::Instant::now();
    for frame in iter {
        if cancel.is_cancelled() { return Err(io::Error::new(io::ErrorKind::Interrupted, "animation cancelled")); }
        if started.elapsed() > std::time::Duration::from_secs(5) { return Err(io::Error::new(io::ErrorKind::TimedOut, "animation composition exceeded time budget")); }
        if frames.len() >= count { return Err(io::Error::other("animation frame count changed")); }
        let frame = frame.map_err(io::Error::other)?;
        if frame.buffer().dimensions() != (width, height) { return Err(io::Error::other("animation frame size changed")); }
        let delay = frame.delay();
        let mut buffer = if frame.buffer().dimensions() == (target_width, target_height) { frame.into_buffer() }
            else { image::imageops::resize(frame.buffer(), target_width, target_height, image::imageops::FilterType::Triangle) };
        retained = retained.saturating_add(buffer.as_raw().capacity());
        if retained > MAX_BYTES { return Err(io::Error::other("animation retained pixels exceed budget")); }
        for pixel in buffer.chunks_exact_mut(4) { pixel.swap(0, 2); }
        frames.push(image::Frame::from_parts(buffer, 0, 0, delay));
    }
    if frames.len() != count { return Err(io::Error::other("animation is incomplete")); }
    Ok(crate::Animation(frames, plays))
}
pub(crate) fn frame_count(bytes:&[u8])->Option<usize>{animation_control(bytes).map(|v|v.0)}
fn animation_control(bytes: &[u8]) -> Option<(usize,u32)> {
    if bytes.get(..8)? != b"\x89PNG\r\n\x1a\n" { return None; }
    let mut position = 8usize;
    while position.checked_add(12)? <= bytes.len() {
        let length = u32::from_be_bytes(bytes.get(position..position+4)?.try_into().ok()?) as usize;
        let end = position.checked_add(length)?.checked_add(12)?;
        if end > bytes.len() { return None; }
        if bytes.get(position+4..position+8)? == b"acTL" {
            if length != 8 { return None; }
            return Some((u32::from_be_bytes(bytes.get(position+8..position+12)?.try_into().ok()?)as usize,u32::from_be_bytes(bytes.get(position+12..position+16)?.try_into().ok()?)));
        }
        position = end;
    }
    None
}
fn frame_size(width: u32, height: u32, edge: u32, count: usize) -> io::Result<(u32, u32)> {
    let (width, height) = crate::image_decode::scaled_size(width, height, edge)?;
    if count == 0 || count > MAX_FRAMES { return Err(io::Error::other("invalid animation frame count")); }
    let bytes = u64::from(width) * u64::from(height) * 4 * count as u64;
    if bytes <= MAX_BYTES as u64 { return Ok((width, height)); }
    let scale = (MAX_BYTES as f64 / bytes as f64).sqrt();
    Ok(((f64::from(width) * scale).floor().max(1.) as u32, (f64::from(height) * scale).floor().max(1.) as u32))
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn all_42_sample_frames_fit_without_discarding_animation() {
        let (w,h) = frame_size(628,479,1400,42).unwrap();
        assert!(w > 350 && h > 250);
        assert!(w as usize * h as usize * 4 * 42 <= MAX_BYTES);
        assert_eq!(frame_size(40,20,1400,2).unwrap(), (40,20));
        assert!(frame_size(100,100,1400,MAX_FRAMES+1).is_err());
    }
}
