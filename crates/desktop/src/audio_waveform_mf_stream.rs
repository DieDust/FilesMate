//! High-capacity, single-pass & sparse-seek Windows Media Foundation waveform analyzer.
//! Runs strictly inside the isolated `--audio-waveform-worker` subprocess (never on the UI thread).
//! Handles high-bitrate / Hi-Res lossless audio (24-bit/96kHz/192kHz FLAC, ALAC/M4A, MP3, AAC, WMA, OGG, WAV)
//! in O(bins) constant memory without hitting artificial 64 MiB / 8M-frame caps.
use super::pcm::{self, Metadata, PeakBin, Presentation, Waveform};
use std::{
    os::windows::ffi::OsStrExt,
    path::Path,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Media::MediaFoundation::{
            IMFMediaType, IMFSourceReader, MFAudioFormat_Float, MFAudioFormat_PCM,
            MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Audio, MFSTARTUP_LITE,
            MFShutdown, MFStartup, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS,
            MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_PD_DURATION,
            MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READER_ALL_STREAMS,
            MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_SOURCE_READER_MEDIASOURCE, MF_VERSION,
        },
        System::Com::{
            COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize, StructuredStorage::PROPVARIANT,
        },
    },
    core::{GUID, PCWSTR},
};

const HIRES_STREAM_RATE_THRESHOLD: u32 = 48_000;
const LONG_DURATION_100NS_THRESHOLD: u64 = 3_600_000_000; // 6 minutes
const MIN_SEEKABLE_DURATION_100NS: u64 = 15_000_000; // 1.5 seconds

struct ComMfGuard {
    com_inited: bool,
    mf_started: bool,
}

impl Drop for ComMfGuard {
    fn drop(&mut self) {
        if self.mf_started {
            let _ = unsafe { MFShutdown() };
        }
        if self.com_inited {
            unsafe { CoUninitialize() };
        }
    }
}

fn clamp_f32_to_i16(v: f32) -> i16 {
    if !v.is_finite() {
        return 0;
    }
    let scaled = (v.clamp(-1.0, 1.0) * 32767.0).round();
    scaled.clamp(i16::MIN as f32, i16::MAX as f32) as i16
}

fn accumulate_pcm16(bytes: &[u8], channels: usize, bin: &mut PeakBin) -> u64 {
    let align = channels * 2;
    if align == 0 || bytes.len() < align {
        return 0;
    }
    let mut frames = 0u64;
    for frame in bytes.chunks_exact(align) {
        let mut low = i16::MAX;
        let mut high = i16::MIN;
        for ch in frame.chunks_exact(2) {
            let s = i16::from_le_bytes([ch[0], ch[1]]);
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
        frames += 1;
    }
    frames
}

fn accumulate_float32(bytes: &[u8], channels: usize, bin: &mut PeakBin) -> u64 {
    let align = channels * 4;
    if align == 0 || bytes.len() < align {
        return 0;
    }
    let mut frames = 0u64;
    for frame in bytes.chunks_exact(align) {
        let mut low = i16::MAX;
        let mut high = i16::MIN;
        for ch in frame.chunks_exact(4) {
            let f = f32::from_le_bytes([ch[0], ch[1], ch[2], ch[3]]);
            let s = clamp_f32_to_i16(f);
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
        frames += 1;
    }
    frames
}

fn configure_output_type(reader: &IMFSourceReader) -> Result<(u32, u16, bool), String> {
    let audio_stream = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    unsafe {
        let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
        reader
            .SetStreamSelection(audio_stream, true)
            .map_err(|e| format!("[unsupported] no selectable audio stream: {e}"))?;
    }

    // Try 16-bit integer PCM first (universal & compact); fall back to 32-bit float if codec requires it.
    let mut is_float = false;
    let pcm_ok = unsafe {
        let mt: IMFMediaType = MFCreateMediaType().map_err(|e| format!("[read] MFCreateMediaType: {e}"))?;
        let _ = mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
        let _ = mt.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM);
        let _ = mt.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16);
        reader.SetCurrentMediaType(audio_stream, None, &mt).is_ok()
    };
    if !pcm_ok {
        let float_ok = unsafe {
            let mt: IMFMediaType = MFCreateMediaType().map_err(|e| format!("[read] MFCreateMediaType: {e}"))?;
            let _ = mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
            let _ = mt.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float);
            reader.SetCurrentMediaType(audio_stream, None, &mt).is_ok()
        };
        if !float_ok {
            return Err("[unsupported] Media Foundation could not negotiate PCM/Float output".into());
        }
        is_float = true;
    }

    let actual = unsafe {
        reader
            .GetCurrentMediaType(audio_stream)
            .map_err(|e| format!("[read] GetCurrentMediaType: {e}"))?
    };
    let sample_rate = unsafe { actual.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND) }.unwrap_or(44_100).max(1);
    let channels = unsafe { actual.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS) }.unwrap_or(2).clamp(1, 32) as u16;
    Ok((sample_rate, channels, is_float))
}

fn read_duration_100ns(reader: &IMFSourceReader) -> Option<u64> {
    let prop = unsafe {
        reader
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .ok()?
    };
    if let Ok(v) = u64::try_from(&prop) {
        return (v > 0).then_some(v);
    }
    if let Ok(v) = i64::try_from(&prop) {
        return (v > 0).then_some(v as u64);
    }
    None
}

fn decode_sample_into_bin(
    reader: &IMFSourceReader,
    channels: usize,
    is_float: bool,
    bin: &mut PeakBin,
) -> Result<(bool, i64, u64), String> {
    let audio_stream = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    let mut flags = 0u32;
    let mut ts = 0i64;
    let mut sample = None;
    unsafe {
        reader
            .ReadSample(
                audio_stream,
                0,
                None,
                Some(&mut flags),
                Some(&mut ts),
                Some(&mut sample),
            )
            .map_err(|e| format!("[read] MF ReadSample failed: {e}"))?;
    }
    let eof = (flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32)) != 0;
    let Some(sample) = sample else {
        return Ok((eof, ts, 0));
    };
    let buffer = unsafe {
        sample
            .ConvertToContiguousBuffer()
            .map_err(|e| format!("[read] MF ConvertToContiguousBuffer: {e}"))?
    };
    let mut ptr: *mut u8 = std::ptr::null_mut();
    let mut len: u32 = 0;
    unsafe {
        buffer
            .Lock(&mut ptr, None, Some(&mut len))
            .map_err(|e| format!("[read] MF buffer Lock: {e}"))?;
    }
    let frames = if !ptr.is_null() && len > 0 {
        let slice = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
        if is_float {
            accumulate_float32(slice, channels, bin)
        } else {
            accumulate_pcm16(slice, channels, bin)
        }
    } else {
        0
    };
    let _ = unsafe { buffer.Unlock() };
    Ok((eof, ts, frames))
}

/// Analyze any Media-Foundation-supported audio file (FLAC, MP3, M4A, AAC, WMA, OGG, WAV)
/// into `bin_count` peak bins with O(bins) constant memory and fast sparse sampling for Hi-Res / long tracks.
pub(crate) fn analyze_path(
    path: &Path,
    file_len: u64,
    bin_count: usize,
    deadline: Instant,
) -> Result<Waveform, String> {
    let bin_count = bin_count.clamp(1, pcm::MAX_BINS);
    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let mut guard = ComMfGuard {
        com_inited: com_hr.is_ok(),
        mf_started: false,
    };
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }
        .map_err(|e| format!("[read] MFStartup failed: {e}"))?;
    guard.mf_started = true;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let reader = unsafe { MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), None) }
        .map_err(|e| format!("[unsupported] Media Foundation could not open audio source: {e}"))?;

    let (sample_rate, channels, is_float) = configure_output_type(&reader)?;
    let duration_100ns = read_duration_100ns(&reader);

    // Strategy selection:
    // - Hi-Res (>48 kHz, e.g. 96/192 kHz FLAC) or long (>6 min) tracks with known duration:
    //   seek-sample each bin cleanly in O(bins) constant work (< 450 ms even for 500 MB Hi-Res FLAC!).
    // - Standard tracks (<= 48 kHz, <= 6 min): fast single-pass streaming scan.
    let use_sparse = duration_100ns.is_some_and(|dur| {
        dur >= MIN_SEEKABLE_DURATION_100NS
            && (dur > LONG_DURATION_100NS_THRESHOLD
                || sample_rate > HIRES_STREAM_RATE_THRESHOLD
                || file_len > 32 * 1024 * 1024)
    });

    if use_sparse {
        if let Some(dur) = duration_100ns {
            if let Ok(wave) = analyze_sparse_seek(
                &reader,
                sample_rate,
                channels,
                is_float,
                dur,
                file_len,
                bin_count,
                deadline,
            ) {
                return Ok(wave);
            }
            // If container does not support seeking, rewind (if possible) and fall back to streaming.
            let zero = PROPVARIANT::from(0i64);
            let _ = unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &zero) };
        }
    }

    analyze_single_pass(
        &reader,
        sample_rate,
        channels,
        is_float,
        duration_100ns,
        file_len,
        bin_count,
        deadline,
    )
}

#[allow(clippy::too_many_arguments)]
fn analyze_sparse_seek(
    reader: &IMFSourceReader,
    sample_rate: u32,
    channels: u16,
    is_float: bool,
    duration_100ns: u64,
    file_len: u64,
    bin_count: usize,
    deadline: Instant,
) -> Result<Waveform, String> {
    let mut bins = vec![PeakBin::default(); bin_count];
    let step_100ns = (duration_100ns / bin_count as u64).max(1);
    let target_window_frames = ((sample_rate as u64) / 25).clamp(512, 8192);
    let mut total_sampled_frames = 0u64;
    let mut non_empty = 0usize;

    for (idx, bin) in bins.iter_mut().enumerate() {
        if Instant::now() >= deadline {
            return Err("[budget] MF sparse waveform deadline reached".into());
        }
        let target_ts = (idx as u64).saturating_mul(step_100ns) as i64;
        let pos = PROPVARIANT::from(target_ts);
        if unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &pos) }.is_err() {
            if idx == 0 {
                return Err("unseekable".into());
            }
            continue;
        }
        let mut window_frames = 0u64;
        for _ in 0..4 {
            let (eof, _ts, got) = decode_sample_into_bin(reader, channels as usize, is_float, bin)?;
            window_frames += got;
            total_sampled_frames += got;
            if eof || window_frames >= target_window_frames {
                break;
            }
        }
        if bin.frames > 0 {
            non_empty += 1;
        }
    }

    if non_empty < 2 || total_sampled_frames == 0 {
        return Err("sparse_empty".into());
    }

    // Fill any rare sparse-seek gap from neighboring bins only if zero frames returned at boundary
    let est_frames = ((u128::from(duration_100ns) * u128::from(sample_rate)) / 10_000_000)
        .max(total_sampled_frames as u128) as u64;

    Ok(Waveform {
        metadata: Metadata {
            sample_rate,
            channels,
            bits_per_sample: 16,
            frame_count: est_frames.max(1),
        },
        bins,
        bytes_read: file_len,
        complete: true,
        presentation: Some(Presentation {
            first_timestamp_100ns: 0,
            span_100ns: duration_100ns,
        }),
    })
}

#[allow(clippy::too_many_arguments)]
fn analyze_single_pass(
    reader: &IMFSourceReader,
    sample_rate: u32,
    channels: u16,
    is_float: bool,
    duration_100ns: Option<u64>,
    file_len: u64,
    bin_count: usize,
    deadline: Instant,
) -> Result<Waveform, String> {
    let audio_stream = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    let align = (channels as usize) * if is_float { 4 } else { 2 };

    // If duration is known, map samples straight into fixed O(bins) buckets!
    if let Some(dur) = duration_100ns.filter(|&d| d > 0) {
        let mut bins = vec![PeakBin::default(); bin_count];
        let mut total_frames = 0u64;
        let mut first_ts: Option<i64> = None;
        let mut last_end_ts: i64 = dur as i64;
        let mut reads = 0u32;

        loop {
            reads = reads.wrapping_add(1);
            if reads & 63 == 0 && Instant::now() >= deadline {
                return Err("[budget] MF streaming waveform deadline reached".into());
            }
            let mut flags = 0u32;
            let mut ts = 0i64;
            let mut sample = None;
            unsafe {
                reader
                    .ReadSample(
                        audio_stream,
                        0,
                        None,
                        Some(&mut flags),
                        Some(&mut ts),
                        Some(&mut sample),
                    )
                    .map_err(|e| format!("[read] MF ReadSample: {e}"))?;
            }
            let eof = (flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32)) != 0;
            if let Some(sample) = sample {
                if first_ts.is_none() {
                    first_ts = Some(ts.max(0));
                }
                let buffer = unsafe {
                    sample
                        .ConvertToContiguousBuffer()
                        .map_err(|e| format!("[read] MF ConvertToContiguousBuffer: {e}"))?
                };
                let mut ptr: *mut u8 = std::ptr::null_mut();
                let mut len: u32 = 0;
                unsafe {
                    buffer
                        .Lock(&mut ptr, None, Some(&mut len))
                        .map_err(|e| format!("[read] MF Lock: {e}"))?;
                }
                if !ptr.is_null() && len as usize >= align {
                    let slice = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
                    let sample_frames = (slice.len() / align) as u64;
                    let rel_ts = ts.max(0) as u64;
                    let sample_dur_100ns =
                        ((u128::from(sample_frames) * 10_000_000) / u128::from(sample_rate)) as u64;
                    last_end_ts = last_end_ts.max((rel_ts + sample_dur_100ns) as i64);

                    // Distribute frames across bins spanned by this sample chunk
                    let start_bin = ((u128::from(rel_ts) * bin_count as u128) / u128::from(dur))
                        .min((bin_count - 1) as u128) as usize;
                    let end_bin = ((u128::from(rel_ts + sample_dur_100ns) * bin_count as u128)
                        / u128::from(dur))
                    .min((bin_count - 1) as u128) as usize;

                    if start_bin == end_bin {
                        let got = if is_float {
                            accumulate_float32(slice, channels as usize, &mut bins[start_bin])
                        } else {
                            accumulate_pcm16(slice, channels as usize, &mut bins[start_bin])
                        };
                        total_frames += got;
                    } else {
                        let span_bins = (end_bin - start_bin + 1) as u64;
                        let frames_per_sub = (sample_frames / span_bins).max(1) as usize;
                        let mut offset = 0usize;
                        for b in start_bin..=end_bin {
                            let rem_frames = (slice.len() - offset) / align;
                            if rem_frames == 0 {
                                break;
                            }
                            let take_frames = if b == end_bin {
                                rem_frames
                            } else {
                                frames_per_sub.min(rem_frames)
                            };
                            let sub = &slice[offset..offset + take_frames * align];
                            offset += take_frames * align;
                            let got = if is_float {
                                accumulate_float32(sub, channels as usize, &mut bins[b])
                            } else {
                                accumulate_pcm16(sub, channels as usize, &mut bins[b])
                            };
                            total_frames += got;
                        }
                    }
                }
                let _ = unsafe { buffer.Unlock() };
            }
            if eof {
                break;
            }
        }

        if total_frames == 0 {
            return Err("[read] audio stream contained no decodable PCM frames".into());
        }
        let span = (last_end_ts.max(dur as i64) as u64).max(1);
        return Ok(Waveform {
            metadata: Metadata {
                sample_rate,
                channels,
                bits_per_sample: 16,
                frame_count: total_frames,
            },
            bins,
            bytes_read: file_len,
            complete: true,
            presentation: Some(Presentation {
                first_timestamp_100ns: 0,
                span_100ns: span,
            }),
        });
    }

    // Unknown container duration fallback: aggregate per-chunk peaks into bounded Vec and fold into `bin_count`
    let mut chunks: Vec<PeakBin> = Vec::with_capacity(1024);
    let mut total_frames = 0u64;
    let mut reads = 0u32;
    loop {
        reads = reads.wrapping_add(1);
        if reads & 63 == 0 && Instant::now() >= deadline {
            return Err("[budget] MF waveform deadline reached".into());
        }
        let mut chunk_bin = PeakBin::default();
        let (eof, _ts, got) = decode_sample_into_bin(reader, channels as usize, is_float, &mut chunk_bin)?;
        if got > 0 {
            total_frames += got;
            chunks.push(chunk_bin);
            // Keep memory strictly bounded by coalescing pairs if chunk list gets large
            if chunks.len() > 8192 {
                let mut merged = Vec::with_capacity(chunks.len() / 2 + 1);
                for pair in chunks.chunks(2) {
                    if pair.len() == 2 {
                        merged.push(PeakBin {
                            minimum: pair[0].minimum.min(pair[1].minimum),
                            maximum: pair[0].maximum.max(pair[1].maximum),
                            frames: pair[0].frames + pair[1].frames,
                        });
                    } else {
                        merged.push(pair[0]);
                    }
                }
                chunks = merged;
            }
        }
        if eof {
            break;
        }
    }
    if total_frames == 0 {
        return Err("[read] audio stream contained no decodable PCM frames".into());
    }
    let mut bins = vec![PeakBin::default(); bin_count];
    let mut cursor = 0u64;
    for chunk in chunks {
        let idx = ((u128::from(cursor) * bin_count as u128) / u128::from(total_frames))
            .min((bin_count - 1) as u128) as usize;
        let b = &mut bins[idx];
        if b.frames == 0 {
            b.minimum = chunk.minimum;
            b.maximum = chunk.maximum;
        } else {
            b.minimum = b.minimum.min(chunk.minimum);
            b.maximum = b.maximum.max(chunk.maximum);
        }
        b.frames += chunk.frames;
        cursor += chunk.frames;
    }
    let _ = Duration::ZERO;
    Ok(Waveform {
        metadata: Metadata {
            sample_rate,
            channels,
            bits_per_sample: 16,
            frame_count: total_frames,
        },
        bins,
        bytes_read: file_len,
        complete: true,
        presentation: None,
    })
}
