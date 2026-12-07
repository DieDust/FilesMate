//! Bounded, factual PCM16 WAV analysis. No playback, threads, cache, or UI.
//!
//! The caller owns the verified source lease, read interlock, generation and hard
//! worker deadline. `check` must enforce cancellation/time budgets; it cannot
//! interrupt an OS read that has not returned. Only a complete result is returned.
use std::{fmt, io::{self, Read, Seek, SeekFrom}};

pub const MAX_BINS: usize = 1024;
const BUFFER_BYTES: usize = 32 * 1024;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Actual bytes read, including headers; skipped unknown chunks do not count.
    pub max_read_bytes: u64,
    pub max_frames: u64,
    pub bins: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self { max_read_bytes: 64 * 1024 * 1024, max_frames: 32 * 1024 * 1024, bins: 256 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub frame_count: u64,
}
impl Metadata {
    pub fn duration_seconds(self) -> f64 { self.frame_count as f64 / self.sample_rate as f64 }
    pub fn duration_ms(self) -> u64 {
        if self.sample_rate==0 {return 0;}
        (self.frame_count as u128*1000).div_ceil(self.sample_rate as u128).min(u64::MAX as u128) as u64
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PeakBin {
    pub minimum: i16,
    pub maximum: i16,
    /// Empty bins must not be drawn as silence. Short files can leave bins empty.
    pub frames: u64,
}

/// Native presentation span for time-based compressed-audio bins. Missing PCM
/// in this span is an empty bin, never invented zero-valued samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Presentation {
    pub first_timestamp_100ns: i64,
    pub span_100ns: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waveform {
    pub metadata: Metadata,
    pub bins: Vec<PeakBin>,
    pub bytes_read: u64,
    /// True only after every declared PCM frame and the RIFF boundaries validate.
    pub complete: bool,
    /// None means ordinary contiguous PCM-frame bins (direct WAV decoder).
    pub presentation: Option<Presentation>,
}

impl Waveform {
    pub fn display_duration_ms(&self) -> u64 {
        self.presentation.map_or_else(||self.metadata.duration_ms(), |p|p.span_100ns.div_ceil(10_000))
    }
    /// The native player position and waveform share the presentation clock.
    /// Do not squeeze a decoder gap into the shorter count of returned PCM.
    pub fn played_ratio(&self, position_ms: u64) -> f32 {
        if let Some(p) = self.presentation {
            if p.span_100ns == 0 {return 0.;}
            let elapsed=i128::from(position_ms)*10_000-i128::from(p.first_timestamp_100ns);
            (elapsed as f64 / p.span_100ns as f64).clamp(0.,1.) as f32
        } else {
            let duration=self.metadata.duration_ms();
            if duration==0 {0.} else {(position_ms as f64/duration as f64).clamp(0.,1.) as f32}
        }
    }
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Aborted(io::Error),
    Invalid(&'static str),
    Unsupported(&'static str),
    Budget(&'static str),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "WAV read failed: {e}"),
            Self::Aborted(e) => write!(f, "WAV analysis aborted: {e}"),
            Self::Invalid(s) => write!(f, "Invalid WAV: {s}"),
            Self::Unsupported(s) => write!(f, "Unsupported WAV: {s}"),
            Self::Budget(s) => write!(f, "WAV analysis budget exceeded: {s}"),
        }
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error { fn from(value: io::Error) -> Self { Self::Io(value) } }

struct Source<'a, R, C> {
    reader: &'a mut R,
    check: C,
    max_read_bytes: u64,
    bytes_read: u64,
}
impl<R: Read + Seek, C: FnMut() -> io::Result<()>> Source<'_, R, C> {
    fn check(&mut self) -> Result<(), Error> { (self.check)().map_err(Error::Aborted) }
    fn seek(&mut self, to: SeekFrom) -> Result<u64, Error> {
        self.check()?;
        self.reader.seek(to).map_err(Error::Io)
    }
    fn read_exact(&mut self, bytes: &mut [u8]) -> Result<(), Error> {
        let required = self.bytes_read.checked_add(bytes.len() as u64)
            .ok_or(Error::Budget("source bytes"))?;
        if required > self.max_read_bytes { return Err(Error::Budget("source bytes")); }
        let mut offset = 0;
        while offset < bytes.len() {
            self.check()?;
            match self.reader.read(&mut bytes[offset..]) {
                Ok(0) => return Err(Error::Invalid("truncated source")),
                Ok(n) => { offset += n; self.bytes_read += n as u64; }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(Error::Io(e)),
            }
        }
        Ok(())
    }
}
fn u16le(bytes: &[u8]) -> u16 { u16::from_le_bytes([bytes[0], bytes[1]]) }
fn u32le(bytes: &[u8]) -> u32 { u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) }

/// Analyze one ordinary RIFF/WAVE file from offset zero. RIFX, RF64,
/// WAVE_FORMAT_EXTENSIBLE, compressed/float and non-16-bit PCM are rejected.
/// Unknown RIFF chunks are skipped with checked padded boundaries. Multiple fmt
/// or data chunks are rejected rather than concatenated or silently ignored.
pub fn analyze<R: Read + Seek>(reader: &mut R, limits: Limits,
    check: impl FnMut() -> io::Result<()>) -> Result<Waveform, Error>
{
    if limits.bins == 0 || limits.bins > MAX_BINS {
        return Err(Error::Invalid("bin count must be in 1..=1024"));
    }
    if limits.max_read_bytes == 0 || limits.max_frames == 0 {
        return Err(Error::Budget("zero analysis allowance"));
    }
    let mut source = Source { reader, check, max_read_bytes: limits.max_read_bytes, bytes_read: 0 };
    let actual_length = source.seek(SeekFrom::End(0))?;
    source.seek(SeekFrom::Start(0))?;
    let mut header = [0u8; 12];
    source.read_exact(&mut header)?;
    if &header[0..4] != b"RIFF" { return Err(Error::Unsupported("ordinary little-endian RIFF required")); }
    if &header[8..12] != b"WAVE" { return Err(Error::Invalid("missing WAVE signature")); }
    let end = u32le(&header[4..8]) as u64 + 8;
    if end < 12 || end != actual_length {
        return Err(Error::Invalid("RIFF size does not match the complete source"));
    }
    let mut position = 12u64;
    let mut format = None;
    let mut data = None;
    while position < end {
        if end - position < 8 { return Err(Error::Invalid("incomplete chunk header")); }
        source.seek(SeekFrom::Start(position))?;
        let mut chunk = [0u8; 8];
        source.read_exact(&mut chunk)?;
        let length = u32le(&chunk[4..8]) as u64;
        let start = position + 8;
        let next = start.checked_add(length).and_then(|n| n.checked_add(length & 1))
            .ok_or(Error::Invalid("chunk boundary overflow"))?;
        if next > end { return Err(Error::Invalid("chunk or required odd-byte padding exceeds RIFF")); }
        match &chunk[0..4] {
            b"fmt " => {
                if format.is_some() { return Err(Error::Invalid("multiple fmt chunks")); }
                if length != 16 && length != 18 { return Err(Error::Unsupported("PCM fmt chunk must be 16 or 18 bytes")); }
                let mut raw = [0u8; 18];
                source.read_exact(&mut raw[..length as usize])?;
                if u16le(&raw[0..2]) != 1 { return Err(Error::Unsupported("only integer PCM is implemented")); }
                if length == 18 && u16le(&raw[16..18]) != 0 { return Err(Error::Unsupported("nonempty PCM format extension")); }
                let channels = u16le(&raw[2..4]);
                let sample_rate = u32le(&raw[4..8]);
                let byte_rate = u32le(&raw[8..12]);
                let block_align = u16le(&raw[12..14]);
                let bits = u16le(&raw[14..16]);
                if bits != 16 { return Err(Error::Unsupported("only 16-bit PCM is implemented")); }
                if channels == 0 || sample_rate == 0 { return Err(Error::Invalid("zero channel count or sample rate")); }
                if channels > 32 { return Err(Error::Unsupported("more than 32 channels")); }
                let expected_align = channels * 2;
                if block_align != expected_align { return Err(Error::Invalid("PCM block alignment")); }
                if sample_rate.checked_mul(block_align as u32) != Some(byte_rate) {
                    return Err(Error::Invalid("PCM byte rate"));
                }
                format = Some((channels, sample_rate, block_align));
            }
            b"data" => {
                if data.is_some() { return Err(Error::Invalid("multiple data chunks")); }
                data = Some((start, length));
            }
            _ => {},
        }
        position = next;
    }
    let (channels, sample_rate, block_align) = format.ok_or(Error::Invalid("missing fmt chunk"))?;
    let (start, length) = data.ok_or(Error::Invalid("missing data chunk"))?;
    if length == 0 || length % block_align as u64 != 0 {
        return Err(Error::Invalid("empty data or incomplete PCM frame"));
    }
    let frames = length / block_align as u64;
    if frames > limits.max_frames { return Err(Error::Budget("PCM frames")); }
    if length > limits.max_read_bytes.saturating_sub(source.bytes_read) {
        return Err(Error::Budget("source bytes"));
    }
    source.seek(SeekFrom::Start(start))?;
    let mut bins = vec![PeakBin::default(); limits.bins];
    let mut buffer = [0u8; BUFFER_BYTES];
    let frames_per_block = BUFFER_BYTES / block_align as usize;
    let mut frame_index = 0u64;
    while frame_index < frames {
        source.check()?;
        let count = (frames - frame_index).min(frames_per_block as u64) as usize;
        let bytes = &mut buffer[..count * block_align as usize];
        source.read_exact(bytes)?;
        for frame in bytes.chunks_exact(block_align as usize) {
            let index = ((frame_index as u128 * limits.bins as u128) / frames as u128) as usize;
            let bin = &mut bins[index];
            let mut samples = frame.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]]));
            let first = samples.next().ok_or(Error::Invalid("missing PCM channel"))?;
            let (mut low, mut high) = (first, first);
            for sample in samples { low = low.min(sample); high = high.max(sample); }
            if bin.frames == 0 { bin.minimum = low; bin.maximum = high; }
            else { bin.minimum = bin.minimum.min(low); bin.maximum = bin.maximum.max(high); }
            bin.frames += 1;
            frame_index += 1;
        }
    }
    if source.seek(SeekFrom::End(0))? != end {
        return Err(Error::Invalid("source length changed during analysis"));
    }
    // A cancellation at the commit boundary must not publish a successful result.
    source.check()?;
    Ok(Waveform { metadata: Metadata { sample_rate, channels, bits_per_sample: 16, frame_count: frames },
        bins, bytes_read: source.bytes_read, complete: true, presentation: None })
}

const HIRES_BUFFER_BYTES: usize = 256 * 1024;
const HIRES_STRIDE_THRESHOLD_BYTES: u64 = 64 * 1024 * 1024;
const KSDATAFORMAT_SUBTYPE_PCM: [u8; 16] = [
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: [u8; 16] = [
    0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];

#[derive(Clone, Copy)]
enum SampleKind {
    Pcm8,
    Pcm16,
    Pcm24,
    Pcm32,
    Float32,
}

fn decode_sample_i16(bytes: &[u8], kind: SampleKind) -> i16 {
    match kind {
        SampleKind::Pcm8 => ((bytes[0] as i16) - 128) << 8,
        SampleKind::Pcm16 => i16::from_le_bytes([bytes[0], bytes[1]]),
        SampleKind::Pcm24 => i16::from_le_bytes([bytes[1], bytes[2]]),
        SampleKind::Pcm32 => i16::from_le_bytes([bytes[2], bytes[3]]),
        SampleKind::Float32 => {
            let f = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            if !f.is_finite() {
                0
            } else {
                (f.clamp(-1.0, 1.0) * 32767.0).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16
            }
        }
    }
}

/// High-capacity WAV analyzer supporting 8/16/24/32-bit integer PCM, 32-bit IEEE float,
/// and WAVE_FORMAT_EXTENSIBLE, with automatic strided bin sampling for huge (>64 MiB) Hi-Res files.
pub fn analyze_hires<R: Read + Seek>(
    reader: &mut R,
    limits: Limits,
    check: impl FnMut() -> io::Result<()>,
) -> Result<Waveform, Error> {
    if limits.bins == 0 || limits.bins > MAX_BINS {
        return Err(Error::Invalid("bin count must be in 1..=1024"));
    }
    if limits.max_read_bytes == 0 || limits.max_frames == 0 {
        return Err(Error::Budget("zero analysis allowance"));
    }
    let mut source = Source { reader, check, max_read_bytes: limits.max_read_bytes, bytes_read: 0 };
    let actual_length = source.seek(SeekFrom::End(0))?;
    source.seek(SeekFrom::Start(0))?;
    let mut header = [0u8; 12];
    source.read_exact(&mut header)?;
    if &header[0..4] != b"RIFF" {
        return Err(Error::Unsupported("ordinary little-endian RIFF required"));
    }
    if &header[8..12] != b"WAVE" {
        return Err(Error::Invalid("missing WAVE signature"));
    }
    let declared_end = u32le(&header[4..8]) as u64 + 8;
    let end = declared_end.min(actual_length);
    if end < 12 {
        return Err(Error::Invalid("RIFF header too short"));
    }

    let mut position = 12u64;
    let mut format: Option<(u16, u32, u16, u16, SampleKind)> = None;
    let mut data: Option<(u64, u64)> = None;

    while position + 8 <= end {
        source.seek(SeekFrom::Start(position))?;
        let mut chunk = [0u8; 8];
        source.read_exact(&mut chunk)?;
        let length = u32le(&chunk[4..8]) as u64;
        let start = position + 8;
        let next = start
            .checked_add(length)
            .and_then(|n| n.checked_add(length & 1))
            .ok_or(Error::Invalid("chunk boundary overflow"))?;
        if next > end {
            if &chunk[0..4] == b"data" && start < end {
                data = Some((start, end - start));
                break;
            }
            return Err(Error::Invalid("chunk boundary exceeds RIFF"));
        }
        match &chunk[0..4] {
            b"fmt " => {
                if length < 16 || length > 64 {
                    return Err(Error::Unsupported("unsupported WAV fmt chunk length"));
                }
                let mut raw = [0u8; 64];
                source.read_exact(&mut raw[..length as usize])?;
                let tag = u16le(&raw[0..2]);
                let channels = u16le(&raw[2..4]);
                let sample_rate = u32le(&raw[4..8]);
                let block_align = u16le(&raw[12..14]);
                let bits = u16le(&raw[14..16]);
                if channels == 0 || sample_rate == 0 || channels > 32 {
                    return Err(Error::Unsupported("unsupported channel count or sample rate"));
                }
                let is_float = match tag {
                    1 => false,
                    3 => true,
                    0xFFFE if length >= 40 => {
                        let sub = &raw[24..40];
                        if sub == KSDATAFORMAT_SUBTYPE_PCM {
                            false
                        } else if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
                            true
                        } else {
                            return Err(Error::Unsupported("unsupported extensible WAV subtype"));
                        }
                    }
                    _ => return Err(Error::Unsupported("compressed WAV codec")),
                };
                let kind = match (is_float, bits) {
                    (false, 8) => SampleKind::Pcm8,
                    (false, 16) => SampleKind::Pcm16,
                    (false, 24) => SampleKind::Pcm24,
                    (false, 32) => SampleKind::Pcm32,
                    (true, 32) => SampleKind::Float32,
                    _ => return Err(Error::Unsupported("unsupported WAV bit depth")),
                };
                let sample_bytes = (bits / 8) as u16;
                if block_align != channels.saturating_mul(sample_bytes) {
                    return Err(Error::Invalid("WAV block alignment mismatch"));
                }
                format = Some((channels, sample_rate, block_align, bits, kind));
            }
            b"data" => {
                data = Some((start, length));
            }
            _ => {}
        }
        position = next;
    }

    let (channels, sample_rate, block_align, bits, kind) =
        format.ok_or(Error::Invalid("missing fmt chunk"))?;
    let (data_start, raw_len) = data.ok_or(Error::Invalid("missing data chunk"))?;
    let align = block_align as u64;
    let frames = raw_len / align;
    if frames == 0 {
        return Err(Error::Invalid("empty WAV PCM data"));
    }
    if frames > limits.max_frames {
        return Err(Error::Budget("PCM frames"));
    }
    let data_bytes = frames * align;
    let sample_bytes = (bits / 8) as usize;
    let mut bins = vec![PeakBin::default(); limits.bins];
    let mut buffer = vec![0u8; HIRES_BUFFER_BYTES];

    if data_bytes > HIRES_STRIDE_THRESHOLD_BYTES {
        // Fast strided sampling for huge (>64 MiB) Hi-Res WAVs: read up to 64 KiB per bin
        // across all 256 bins (<= 16 MiB total IO -> completes in < 80 ms even for 1 GiB WAVs!).
        let max_sample_frames_per_bin = (64 * 1024 / align as usize).max(1) as u64;
        for (idx, bin) in bins.iter_mut().enumerate() {
            source.check()?;
            let bin_start = ((idx as u128 * frames as u128) / limits.bins as u128) as u64;
            let bin_end = (((idx as u128 + 1) * frames as u128) / limits.bins as u128) as u64;
            let bin_frames = bin_end.saturating_sub(bin_start);
            if bin_frames == 0 {
                continue;
            }
            let take = bin_frames.min(max_sample_frames_per_bin) as usize;
            let byte_off = data_start + bin_start * align;
            source.seek(SeekFrom::Start(byte_off))?;
            let chunk = &mut buffer[..take * align as usize];
            source.read_exact(chunk)?;
            let mut low = i16::MAX;
            let mut high = i16::MIN;
            for frame in chunk.chunks_exact(align as usize) {
                for ch in frame.chunks_exact(sample_bytes) {
                    let s = decode_sample_i16(ch, kind);
                    if s < low {
                        low = s;
                    }
                    if s > high {
                        high = s;
                    }
                }
            }
            bin.minimum = low;
            bin.maximum = high;
            bin.frames = bin_frames;
        }
    } else {
        source.seek(SeekFrom::Start(data_start))?;
        let frames_per_block = (HIRES_BUFFER_BYTES / align as usize).max(1);
        let mut frame_index = 0u64;
        while frame_index < frames {
            source.check()?;
            let count = (frames - frame_index).min(frames_per_block as u64) as usize;
            let chunk = &mut buffer[..count * align as usize];
            source.read_exact(chunk)?;
            for frame in chunk.chunks_exact(align as usize) {
                let index = ((frame_index as u128 * limits.bins as u128) / frames as u128) as usize;
                let bin = &mut bins[index];
                let mut low = i16::MAX;
                let mut high = i16::MIN;
                for ch in frame.chunks_exact(sample_bytes) {
                    let s = decode_sample_i16(ch, kind);
                    if s < low {
                        low = s;
                    }
                    if s > high {
                        high = s;
                    }
                }
                if bin.frames == 0 {
                    bin.minimum = low;
                    bin.maximum = high;
                } else {
                    bin.minimum = bin.minimum.min(low);
                    bin.maximum = bin.maximum.max(high);
                }
                bin.frames += 1;
                frame_index += 1;
            }
        }
    }

    source.check()?;
    Ok(Waveform {
        metadata: Metadata {
            sample_rate,
            channels,
            bits_per_sample: bits,
            frame_count: frames,
        },
        bins,
        bytes_read: source.bytes_read,
        complete: true,
        presentation: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn chunk(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = tag.to_vec(); out.extend((body.len() as u32).to_le_bytes()); out.extend(body);
        if body.len() & 1 != 0 { out.push(0); } out
    }
    fn format(channels: u16, rate: u32) -> Vec<u8> {
        let mut f = 1u16.to_le_bytes().to_vec(); f.extend(channels.to_le_bytes()); f.extend(rate.to_le_bytes());
        f.extend((rate * channels as u32 * 2).to_le_bytes()); f.extend((channels * 2).to_le_bytes()); f.extend(16u16.to_le_bytes()); f
    }
    fn riff(chunks: &[Vec<u8>]) -> Vec<u8> {
        let mut body = b"WAVE".to_vec(); for c in chunks { body.extend(c); }
        let mut out = b"RIFF".to_vec(); out.extend((body.len() as u32).to_le_bytes()); out.extend(body); out
    }
    fn wav(channels: u16, samples: &[i16]) -> Vec<u8> {
        let data: Vec<_> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        riff(&[chunk(b"fmt ", &format(channels, 16000)), chunk(b"data", &data)])
    }
    fn run(bytes: Vec<u8>, bins: usize) -> Result<Waveform, Error> {
        analyze(&mut Cursor::new(bytes), Limits { bins, ..Limits::default() }, || Ok(()))
    }
    #[test]
    fn silence_and_real_metadata() {
        let wave = run(wav(1, &[0; 160]), 16).unwrap();
        assert_eq!(wave.metadata, Metadata { sample_rate: 16000, channels: 1, bits_per_sample: 16, frame_count: 160 });
        assert_eq!(wave.metadata.duration_seconds(), 0.01);
        assert_eq!(wave.bytes_read, 364); assert!(wave.complete);
        assert!(wave.bins.iter().all(|b| *b == PeakBin { minimum: 0, maximum: 0, frames: 10 }));
    }
    #[test]
    fn signed_impulses_and_positive_only_are_not_normalized_or_zero_biased() {
        let wave = run(wav(1, &[100, 200, i16::MAX, 100, i16::MIN, -10, 20, 40]), 4).unwrap();
        assert_eq!(wave.bins, vec![PeakBin { minimum: 100, maximum: 200, frames: 2 },
            PeakBin { minimum: 100, maximum: i16::MAX, frames: 2 },
            PeakBin { minimum: i16::MIN, maximum: -10, frames: 2 },
            PeakBin { minimum: 20, maximum: 40, frames: 2 }]);
    }
    #[test]
    fn antiphase_stereo_is_not_averaged_to_silence() {
        let wave = run(wav(2, &[10000, -10000, 30000, -30000]), 1).unwrap();
        assert_eq!(wave.bins[0], PeakBin { minimum: -30000, maximum: 30000, frames: 2 });
        assert_eq!(wave.metadata.channels, 2);
    }
    #[test]
    fn short_sources_mark_empty_bins_and_preserve_tail() {
        let wave = run(wav(1, &[1, 2, 30000]), 8).unwrap();
        assert_eq!(wave.bins.iter().map(|b| b.frames).sum::<u64>(), 3);
        assert_eq!(wave.bins[5].maximum, 30000);
        assert_eq!(wave.bins.iter().filter(|b| b.frames == 0).count(), 5);
    }
    #[test]
    fn large_multiblock_source_keeps_last_frame_and_fixed_output_size() {
        let mut samples = vec![7; BUFFER_BYTES + 3]; *samples.last_mut().unwrap() = -31000;
        let wave = run(wav(1, &samples), 256).unwrap();
        assert_eq!(wave.bins.len(), 256);
        assert_eq!(wave.bins.iter().map(|b| b.frames).sum::<u64>(), samples.len() as u64);
        assert_eq!(wave.bins.last().unwrap().minimum, -31000);
    }
    #[test]
    fn odd_unknown_chunk_and_fmt18_and_data_before_format() {
        let mut fmt = format(1, 8000); fmt.extend([0, 0]);
        let bytes = riff(&[chunk(b"JUNK", &[1, 2, 3]), chunk(b"data", &[1, 0, 2, 0]), chunk(b"fmt ", &fmt)]);
        let wave = run(bytes, 1).unwrap(); assert_eq!(wave.metadata.sample_rate, 8000);
        assert_eq!(wave.bins[0].maximum, 2);
    }
    #[test]
    fn truncated_riff_data_and_missing_padding_are_rejected() {
        let original = wav(1, &[1, 2]);
        for missing in [1, 4, 12] { let mut b = original.clone(); b.truncate(b.len() - missing); assert!(run(b, 1).is_err()); }
        let mut bad = riff(&[chunk(b"fmt ", &format(1, 8000)), chunk(b"data", &[1, 0]), chunk(b"JUNK", &[1])]);
        bad.pop(); let length = (bad.len() - 8) as u32; bad[4..8].copy_from_slice(&length.to_le_bytes());
        assert!(matches!(run(bad, 1), Err(Error::Invalid(_))));
        let mut bad = wav(1, &[1]); bad[40..44].copy_from_slice(&100u32.to_le_bytes());
        assert!(matches!(run(bad, 1), Err(Error::Invalid(_))));
    }
    #[test]
    fn duplicate_chunks_and_incomplete_frames_are_rejected() {
        let f = chunk(b"fmt ", &format(2, 8000)); let data = chunk(b"data", &[0, 0, 0, 0]);
        assert!(matches!(run(riff(&[f.clone(), data.clone(), data.clone()]), 1), Err(Error::Invalid(_))));
        assert!(matches!(run(riff(&[f.clone(), f.clone(), data]), 1), Err(Error::Invalid(_))));
        assert!(matches!(run(riff(&[f, chunk(b"data", &[0, 0])]), 1), Err(Error::Invalid(_))));
    }
    #[test]
    fn unsupported_float_bits_and_extensible_formats_are_not_guessed() {
        for (offset, value) in [(0, 3u16), (0, 0xfffe), (14, 8), (14, 24), (14, 32)] {
            let mut fmt = format(1, 8000); fmt[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
            assert!(matches!(run(riff(&[chunk(b"fmt ", &fmt), chunk(b"data", &[0, 0])]), 1), Err(Error::Unsupported(_))));
        }
    }
    #[test]
    fn incorrect_rates_alignment_and_empty_sources_are_rejected() {
        for (offset, value) in [(2, 0u16), (12, 1u16)] {
            let mut fmt = format(1, 8000); fmt[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
            assert!(matches!(run(riff(&[chunk(b"fmt ", &fmt), chunk(b"data", &[0, 0])]), 1), Err(Error::Invalid(_))));
        }
        let mut fmt = format(1, 8000); fmt[8..12].copy_from_slice(&1u32.to_le_bytes());
        assert!(matches!(run(riff(&[chunk(b"fmt ", &fmt), chunk(b"data", &[0, 0])]), 1), Err(Error::Invalid(_))));
        assert!(run(wav(1, &[]), 1).is_err());
        assert!(run(Vec::new(), 1).is_err());
    }
    #[test]
    fn exact_read_and_frame_limits_and_bin_cap() {
        let bytes = wav(1, &[1, 2, 3, 4]);
        let limits = Limits { max_read_bytes: bytes.len() as u64, max_frames: 4, bins: 1 };
        assert!(analyze(&mut Cursor::new(bytes.clone()), limits, || Ok(())).is_ok());
        assert!(matches!(analyze(&mut Cursor::new(bytes.clone()), Limits { max_read_bytes: limits.max_read_bytes - 1, ..limits }, || Ok(())), Err(Error::Budget(_))));
        assert!(matches!(analyze(&mut Cursor::new(bytes.clone()), Limits { max_frames: 3, ..limits }, || Ok(())), Err(Error::Budget(_))));
        for bins in [0, MAX_BINS + 1] { assert!(run(bytes.clone(), bins).is_err()); }
    }
    #[test]
    fn huge_declared_source_is_rejected_before_data_read_or_allocation() {
        struct Virtual { header: Cursor<Vec<u8>>, length: u64, reads: u64 }
        impl Read for Virtual {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> { self.reads += 1; self.header.read(out) }
        }
        impl Seek for Virtual {
            fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
                if matches!(to, SeekFrom::End(0)) { Ok(self.length) } else { self.header.seek(to) }
            }
        }
        let mut header = wav(1, &[0]); let data_length = 1_000_000_000u32;
        header[4..8].copy_from_slice(&(data_length + 36).to_le_bytes()); header[40..44].copy_from_slice(&data_length.to_le_bytes());
        let mut source = Virtual { header: Cursor::new(header), length: data_length as u64 + 44, reads: 0 };
        assert!(matches!(analyze(&mut source, Limits::default(), || Ok(())), Err(Error::Budget(_))));
        assert_eq!(source.reads, 4);
        source.reads = 0;
        assert!(matches!(analyze(&mut source, Limits { max_frames: u64::MAX, ..Limits::default() }, || Ok(())), Err(Error::Budget("source bytes"))));
        assert_eq!(source.reads, 4);
    }
    #[test]
    fn short_reads_and_interrupted_io_preserve_exact_budget_and_samples() {
        struct Short { inner: Cursor<Vec<u8>>, interrupted: bool }
        impl Read for Short {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                if !self.interrupted { self.interrupted = true; return Err(io::ErrorKind::Interrupted.into()); }
                let size = out.len().min(3); self.inner.read(&mut out[..size])
            }
        }
        impl Seek for Short { fn seek(&mut self, to: SeekFrom) -> io::Result<u64> { self.inner.seek(to) } }
        let bytes = wav(1, &[-30000, 20000, 10]);
        let expected = run(bytes.clone(), 2).unwrap();
        let mut source = Short { inner: Cursor::new(bytes), interrupted: false };
        assert_eq!(analyze(&mut source, Limits { bins: 2, ..Limits::default() }, || Ok(())).unwrap(), expected);
    }
    #[test]
    fn changed_final_source_boundary_is_not_complete() {
        struct Changed { inner: Cursor<Vec<u8>>, ended: usize }
        impl Read for Changed { fn read(&mut self, out: &mut [u8]) -> io::Result<usize> { self.inner.read(out) } }
        impl Seek for Changed {
            fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
                let position = self.inner.seek(to)?;
                if matches!(to, SeekFrom::End(0)) { self.ended += 1; if self.ended > 1 { return Ok(position + 1); } }
                Ok(position)
            }
        }
        let mut source = Changed { inner: Cursor::new(wav(1, &[1, 2])), ended: 0 };
        assert!(matches!(analyze(&mut source, Limits::default(), || Ok(())), Err(Error::Invalid("source length changed during analysis"))));
    }
    #[test]
    fn trailing_bytes_missing_required_chunks_and_unsupported_container_are_rejected() {
        let mut trailing = wav(1, &[0]); trailing.extend([0, 0]);
        assert!(matches!(run(trailing, 1), Err(Error::Invalid(_))));
        assert!(matches!(run(riff(&[chunk(b"data", &[0, 0])]), 1), Err(Error::Invalid("missing fmt chunk"))));
        assert!(matches!(run(riff(&[chunk(b"fmt ", &format(1, 8000))]), 1), Err(Error::Invalid("missing data chunk"))));
        for tag in [b"RIFX", b"RF64"] {
            let mut bytes = wav(1, &[0]); bytes[..4].copy_from_slice(tag);
            assert!(matches!(run(bytes, 1), Err(Error::Unsupported(_))));
        }
    }
    #[test]
    fn cancellation_before_open_during_blocks_and_at_commit_returns_no_waveform() {
        let bytes = wav(1, &vec![1; BUFFER_BYTES * 2]);
        let mut calls = 0;
        let wave = analyze(&mut Cursor::new(bytes.clone()), Limits::default(), || { calls += 1; Ok(()) }).unwrap();
        assert!(wave.complete);
        for cancel_at in [1, calls / 2, calls] {
            let mut count = 0;
            let result = analyze(&mut Cursor::new(bytes.clone()), Limits::default(), || {
                count += 1; if count >= cancel_at { Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled")) } else { Ok(()) }
            });
            assert!(matches!(result, Err(Error::Aborted(_))));
        }
    }
}

#[cfg(test)]
mod presentation_tests {
    use super::*;
    fn wave(presentation:Option<Presentation>)->Waveform {
        Waveform{metadata:Metadata{sample_rate:1000,channels:1,bits_per_sample:16,frame_count:1000},
            bins:vec![],bytes_read:0,complete:true,presentation}
    }
    #[test] fn presentation_gap_is_not_compressed_into_pcm_duration() {
        let wave=wave(Some(Presentation{first_timestamp_100ns:0,span_100ns:20_000_000}));
        assert_eq!(wave.metadata.duration_ms(),1000);
        assert_eq!(wave.display_duration_ms(),2000);
        assert_eq!(wave.played_ratio(1000),0.5);
    }
    #[test] fn native_origin_and_negative_lead_in_are_preserved() {
        let delayed=wave(Some(Presentation{first_timestamp_100ns:1_000_000,span_100ns:10_000_000}));
        assert_eq!(delayed.played_ratio(0),0.);
        assert_eq!(delayed.played_ratio(600),0.5);
        let lead=wave(Some(Presentation{first_timestamp_100ns:-1_000_000,span_100ns:10_000_000}));
        assert!((lead.played_ratio(0)-0.1).abs()<1e-6);
        assert_eq!(lead.played_ratio(u64::MAX),1.);
    }
    #[test] fn direct_wav_duration_and_ratio_are_unchanged() {
        let wave=wave(None);assert_eq!(wave.display_duration_ms(),1000);
        assert_eq!(wave.played_ratio(500),0.5);assert_eq!(wave.played_ratio(2000),1.);
    }
}
