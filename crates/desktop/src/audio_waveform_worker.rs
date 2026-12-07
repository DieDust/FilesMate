//! Optional, bounded PCM16 WAV analysis in one owned decoder process.
//! The host pins the application's read interlock. The child opens the captured
//! LocatedFile exactly once, verifies its identity, and uses that same lease for
//! metadata and PCM. OS opening/metadata are inside the hard process deadline.
use super::pcm;
#[path="audio_source_changetime.rs"]
pub mod change_time;
use fm_contracts::{Cancel, LocatedFile, file_reads};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::windows::{fs::MetadataExt, io::AsRawHandle, process::CommandExt},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const SCHEMA: u64 = 1;
const MAGIC: &[u8; 8] = b"FMWAV050";
const REQUEST_LIMIT: usize = 256 * 1024;
const RESPONSE_LIMIT: usize = 64 * 1024;
const SOURCE_LIMIT: u64 = 64 * 1024 * 1024;
const FRAME_LIMIT: u64 = 32 * 1024 * 1024;
const HIRES_SOURCE_LIMIT: u64 = 2 * 1024 * 1024 * 1024;
const HIRES_FRAME_LIMIT: u64 = 1024 * 1024 * 1024;
const BINS: usize = 256;
const WALL_LIMIT: Duration = Duration::from_secs(3);
const CPU_LIMIT_MS: u64 = 1000;
const HIRES_WALL_LIMIT: Duration = Duration::from_secs(12);
const HIRES_CPU_LIMIT_MS: u64 = 8000;
static ACTIVE: AtomicBool = AtomicBool::new(false);
static NONCE: AtomicU64 = AtomicU64::new(1);

struct Permit;
impl Permit {
    fn acquire(cancel: &Cancel) -> Result<Self, String> {
        cancelled(cancel)?;
        ACTIVE.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| failure("busy", "another waveform analysis is still releasing its source"))?;
        Ok(Self)
    }
}
impl Drop for Permit { fn drop(&mut self) { ACTIVE.store(false, Ordering::Release); } }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Version { volume: u64, object: u64, length: u64, modified: u64, change:change_time::ChangeTime }
/// Version attested on the same verified native lease as the decoded signal.
/// FILETIME is kept losslessly; owner UI millisecond stamps are not substitutes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceStamp { pub length: u64, pub last_write_filetime: u64, pub change_time:change_time::ChangeTime }
impl SourceStamp {
    pub fn json(self)->Value {json!({"length":self.length,"last_write_filetime":self.last_write_filetime,
        "change_time":self.change_time.json(),"weak":self.change_time.is_weak()})}
}
#[derive(Clone, Debug)]
pub struct VerifiedWaveform { pub waveform: pcm::Waveform, pub source: SourceStamp }
impl Version {
    fn stamp(self) -> SourceStamp {
        SourceStamp { length:self.length,last_write_filetime:self.modified,change_time:self.change }
    }
}
impl Version {
    fn read(file: &File) -> Result<Self, String> {
        let id = fm_platform_windows::identity(file).map_err(read_error)?;
        let metadata = file.metadata().map_err(read_error)?;
        if !metadata.is_file() || metadata.file_attributes() & 0x400 != 0 {
            return Err(failure("unsupported", "waveform source must be a regular non-reparse file"));
        }
        let change=change_time::read(file).map_err(read_error)?;
        Ok(Self { volume: id.volume, object: id.object, length: metadata.len(), modified: metadata.last_write_time(),change })
    }
    fn json(self) -> Value { json!({"volume":self.volume,"object":self.object,"length":self.length,"modified":self.modified,
        "change_time":self.change.json(),"weak":self.change.is_weak()}) }
    fn parse(value: &Value) -> Result<Self, String> {
        Ok(Self { volume: number(value,"volume")?, object: number(value,"object")?,
            length: number(value,"length")?, modified: number(value,"modified")?,
            change:change_time::ChangeTime::parse(&value["change_time"]).map_err(|e|failure("protocol",e))? })
    }
}

#[derive(Clone, Debug, Default)]
pub struct Metrics {
    pub pid: u32,
    pub elapsed_ms: u64,
    pub cpu_ms: u64,
    pub private_bytes_max: u64,
    pub working_set_bytes_max: u64,
    pub memory_samples: u64,
    pub exit_code: Option<i32>,
    pub cancelled: bool,
    pub timed_out: bool,
    pub cpu_budget_exceeded: bool,
    pub forced_termination: bool,
}
impl Metrics {
    pub fn json(&self) -> Value {
        json!({"pid":self.pid,"elapsed_ms":self.elapsed_ms,"cpu_ms":self.cpu_ms,
            "private_bytes_max":self.private_bytes_max,"working_set_bytes_max":self.working_set_bytes_max,
            "memory_samples":self.memory_samples,"exit_code":self.exit_code,"cancelled":self.cancelled,
            "timed_out":self.timed_out,"cpu_budget_exceeded":self.cpu_budget_exceeded,
            "forced_termination":self.forced_termination})
    }
}

fn failure(kind: &str, detail: impl std::fmt::Display) -> String {
    format!("[{kind}] {}", detail.to_string().chars().take(384).collect::<String>())
}
fn read_error(error: io::Error) -> String { failure("read", error) }
fn cancelled(cancel: &Cancel) -> Result<(), String> {
    if cancel.is_cancelled() { Err(failure("cancelled", "waveform analysis cancelled")) } else { Ok(()) }
}
fn number(value: &Value, key: &str) -> Result<u64, String> {
    value.get(key).and_then(Value::as_u64).ok_or_else(|| failure("protocol", format!("missing or invalid {key}")))
}
fn framed(value: &Value, limit: usize) -> Result<Vec<u8>, String> {
    let bytes = serde_json::to_vec(value).map_err(|e| failure("protocol",e))?;
    if bytes.len() > limit { return Err(failure("protocol", "message exceeds byte limit")); }
    let mut out = Vec::with_capacity(bytes.len() + 12);
    out.extend(MAGIC); out.extend((bytes.len() as u32).to_le_bytes()); out.extend(bytes); Ok(out)
}
fn unframe(bytes: &[u8], limit: usize) -> Result<Value, String> {
    if bytes.len() < 12 || bytes.len() > limit + 12 || &bytes[..8] != MAGIC {
        return Err(failure("protocol", "invalid message signature or size"));
    }
    let length = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    if length > limit || bytes.len() != length + 12 { return Err(failure("protocol", "invalid message length")); }
    serde_json::from_slice(&bytes[12..]).map_err(|e| failure("protocol",e))
}
fn new_nonce() -> u64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64;
    (time ^ (std::process::id() as u64).rotate_left(32) ^ NONCE.fetch_add(1, Ordering::Relaxed)).max(1)
}

struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) { let _ = self.0.kill(); }
        let _ = self.0.wait();
    }
}
fn stop(child: &mut Child, metrics: &mut Metrics) {
    if !matches!(child.try_wait(), Ok(Some(_))) {
        metrics.forced_termination = true;
        let _ = child.kill();
    }
    if let Ok(status) = child.wait() { metrics.exit_code = status.code(); }
}

/// Call only on a background thread. No cache, partial results or path fallback.
/// Error classes have stable prefixes: unsupported/budget/cancelled/changed/busy/
/// read/protocol. The UI should translate the class and retain the real detail.
/// The 3s hard process deadline covers the child's sole source open, metadata and
/// PCM reads. The host performs no source open or filesystem metadata query.
pub fn analyze(file: &LocatedFile, cancel: &Cancel) -> Result<pcm::Waveform, String> {
    analyze_observed(file, cancel, |_| {})
}

pub fn analyze_observed(file: &LocatedFile, cancel: &Cancel,
    mut observe: impl FnMut(&Metrics)) -> Result<pcm::Waveform, String>
{
    analyze_source_observed(file,cancel,&mut observe).map(|result|result.waveform)
}
pub fn analyze_versioned(file: &LocatedFile, cancel: &Cancel) -> Result<VerifiedWaveform,String> {
    analyze_source_observed(file,cancel, |_| {})
}
fn analyze_source_observed(file: &LocatedFile, cancel: &Cancel,
    mut observe: impl FnMut(&Metrics)) -> Result<VerifiedWaveform,String>
{
    let mut metrics = None;
    let result = analyze_inner(file, cancel, &mut metrics);
    if let Some(metrics) = &metrics {
        crate::record(json!({"event":"audio_waveform_end","file_id":file.id,
            "metrics":metrics.json(),"result":result.as_ref().map(|r|json!({"complete":r.waveform.complete,
                "frames":r.waveform.metadata.frame_count,"bytes_read":r.waveform.bytes_read,
                "source_stamp":r.source.json()})).map_err(|e|e.clone())}));
        observe(metrics);
    }
    result
}
fn analyze_inner(file: &LocatedFile, cancel: &Cancel, observed: &mut Option<Metrics>) -> Result<VerifiedWaveform, String> {
    let _permit = Permit::acquire(cancel)?;
    let read = file_reads().enter(&file.path, false, cancel).map_err(|e| {
        if cancel.is_cancelled() { failure("cancelled", e) } else { failure("read",e) }
    })?;
    let cancel = &read.cancel;
    cancelled(cancel)?;
    // Keep both the global decoder permit and read interlock until the owned
    // sidecar has exited. Source open/metadata stay inside its hard deadline.
    let is_wav = file
        .path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"));
    let req_type = if is_wav { "hires_request" } else { "mf_request" };
    match exchange(file, cancel, req_type, observed)
        .and_then(|(bytes, nonce)| parse_hires_versioned_response(&bytes, nonce, file.id))
    {
        Ok(result) => {
            cancelled(cancel)?;
            Ok(result)
        }
        Err(err) if !is_wav && err.starts_with("[unsupported]") => {
            let (waveform, source) = super::waveform_mf::analyze_versioned(file, cancel)?;
            Ok(VerifiedWaveform { waveform, source })
        }
        Err(err) => Err(err),
    }
}
/// Background-only metadata RPC. No host source open, seek or metadata call.
/// Shares the existing single-child permit and keeps ReadGuard until child exit.
pub fn source_version(file:&LocatedFile,cancel:&Cancel)->Result<SourceStamp,String> {
    let _permit=Permit::acquire(cancel)?;
    let read=file_reads().enter(&file.path,false,cancel).map_err(|e| {
        if cancel.is_cancelled() {failure("cancelled",e)} else {failure("read",e)}
    })?;
    let mut observed=None;
    let result:Result<SourceStamp,String>=(|| {
        let (bytes,nonce)=exchange(file,&read.cancel,"metadata",&mut observed)?;
        let stamp=parse_metadata_response(&bytes,nonce,file.id)?;
        cancelled(&read.cancel)?;
        Ok(stamp)
    })();
    if let Some(metrics)=observed {
        crate::record(json!({"event":"audio_source_probe_end","file_id":file.id,
            "metrics":metrics.json(),"result":result.as_ref().map(|v|v.json()).map_err(|e|e.clone())}));
    }
    result
}
fn exchange(file:&LocatedFile,cancel:&Cancel,request_type:&str,observed:&mut Option<Metrics>)->Result<(Vec<u8>,u64),String> {
    cancelled(cancel)?;
    if !file.path.is_absolute() { return Err(failure("read","waveform source path must be absolute")); }
    let mut command = Command::new(std::env::current_exe().map_err(read_error)?);
    command.arg("--audio-waveform-worker").stdin(Stdio::piped()).stdout(Stdio::piped())
        .stderr(Stdio::null()).creation_flags(0x08000000);
    let is_hires = matches!(request_type, "hires_request" | "mf_request");
    let wall_limit = if is_hires { HIRES_WALL_LIMIT } else { WALL_LIMIT };
    let cpu_limit_ms = if is_hires { HIRES_CPU_LIMIT_MS } else { CPU_LIMIT_MS };
    let read_limit = if is_hires { HIRES_SOURCE_LIMIT } else { SOURCE_LIMIT };
    let started = Instant::now();
    let mut child = OwnedChild(command.spawn().map_err(read_error)?);
    *observed = Some(Metrics { pid:child.0.id(), ..Metrics::default() });
    let metrics = observed.as_mut().unwrap();
    crate::record(json!({"event":"audio_waveform_start","request_type":request_type,"file_id":file.id,"pid":metrics.pid,
        "wall_limit_ms":wall_limit.as_millis() as u64,"cpu_limit_ms":cpu_limit_ms,
        "read_limit_bytes":read_limit,"single_verified_child_lease":true}));
    let handle = fm_platform_windows::pdf_preview::process_handle(child.0.as_raw_handle());
    let job = fm_platform_windows::pdf_preview::DecoderJob::limit(handle).map_err(read_error);
    let result = (|| {
        let _job = job?;
        let nonce = new_nonce();
        let request = framed(&json!({"schema":SCHEMA,"type":request_type,"nonce":nonce,"file":file}), REQUEST_LIMIT)?;
        let mut stdin = child.0.stdin.take().ok_or_else(|| failure("protocol","missing child input pipe"))?;
        let stdout = child.0.stdout.take().ok_or_else(|| failure("protocol","missing child output pipe"))?;
        let bytes = thread::scope(|scope| {
            let writer = thread::Builder::new().name("fm-waveform-request".into()).spawn_scoped(scope,
                move || stdin.write_all(&request)).map_err(read_error)?;
            let reader = match thread::Builder::new().name("fm-waveform-response".into()).spawn_scoped(scope, move || {
                let mut bytes = Vec::new();
                stdout.take((RESPONSE_LIMIT + 13) as u64).read_to_end(&mut bytes).map(|_| bytes)
            }) {
                Ok(reader) => reader,
                Err(error) => { stop(&mut child.0, metrics); return Err(read_error(error)); }
            };
            let status = loop {
                let (cpu, private, working, available) = fm_platform_windows::pdf_preview::counters(handle);
                metrics.cpu_ms = metrics.cpu_ms.max(cpu);
                if available {
                    metrics.memory_samples += 1;
                    metrics.private_bytes_max = metrics.private_bytes_max.max(private);
                    metrics.working_set_bytes_max = metrics.working_set_bytes_max.max(working);
                }
                if cancel.is_cancelled() {
                    metrics.cancelled = true; stop(&mut child.0,metrics);
                    break Err(failure("cancelled","waveform analysis cancelled"));
                }
                if started.elapsed() >= wall_limit || metrics.cpu_ms > cpu_limit_ms {
                    metrics.timed_out = started.elapsed() >= wall_limit;
                    metrics.cpu_budget_exceeded = metrics.cpu_ms > cpu_limit_ms;
                    stop(&mut child.0,metrics);
                    break Err(failure("budget",if metrics.cpu_budget_exceeded { format!("CPU limit ({cpu_limit_ms}ms)") } else { format!("process deadline ({}ms)", wall_limit.as_millis()) }));
                }
                match child.0.try_wait() {
                    Ok(Some(status)) => { metrics.exit_code = status.code(); break Ok(status); }
                    Ok(None) => {},
                    Err(error) => { stop(&mut child.0,metrics); break Err(read_error(error)); }
                }
                thread::park_timeout(Duration::from_millis(20));
            };
            // The process has exited or was stopped before pipe-thread joins.
            let written = writer.join().map_err(|_| failure("protocol","request thread failed"));
            let received = reader.join().map_err(|_| failure("protocol","response thread failed"));
            let status = status?;
            written?.map_err(read_error)?;
            let bytes = received?.map_err(read_error)?;
            if !status.success() { return Err(failure("read",format!("analysis worker exited with {:?}",status.code()))); }
            Ok(bytes)
        })?;
        cancelled(cancel)?;
        Ok((bytes,nonce))
    })();
    // Release the child's lease before the host's ReadGuard leaves scope.
    stop(&mut child.0, metrics);
    metrics.elapsed_ms = started.elapsed().as_millis() as u64;
    metrics.cpu_ms = metrics.cpu_ms.max(fm_platform_windows::pdf_preview::counters(handle).0);
    if cancel.is_cancelled() {
        metrics.cancelled = true;
        return Err(failure("cancelled","waveform analysis cancelled before result commit"));
    }
    if metrics.cpu_ms > cpu_limit_ms {
        metrics.cpu_budget_exceeded = true;
        return Err(failure("budget", format!("CPU limit ({cpu_limit_ms}ms)")));
    }
    result
}

fn parse_metadata_response(bytes:&[u8],nonce:u64,id:fm_contracts::FileId)->Result<SourceStamp,String> {
    let value=unframe(bytes,RESPONSE_LIMIT)?;
    if number(&value,"schema")?!=SCHEMA || number(&value,"nonce")?!=nonce || value["type"]!="metadata_result" {
        return Err(failure("protocol","metadata response provenance mismatch"));
    }
    if number(&value["file_id"],"volume")?!=id.volume || number(&value["file_id"],"object")?!=id.object {
        return Err(failure("changed","metadata response file identity mismatch"));
    }
    let kind=value["kind"].as_str().ok_or_else(||failure("protocol","missing metadata result kind"))?;
    if kind!="ok" {
        if !matches!(kind,"unsupported"|"budget"|"changed"|"read"|"protocol") {
            return Err(failure("protocol","unknown metadata result kind"));
        }
        return Err(failure(kind,value["detail"].as_str().unwrap_or("metadata did not complete")));
    }
    if value["complete"].as_bool()!=Some(true) || value.get("waveform").is_some() {
        return Err(failure("protocol","metadata result must be complete and contain no PCM"));
    }
    let version=Version::parse(&value["source"])?;
    if version.volume!=id.volume || version.object!=id.object {
        return Err(failure("changed","metadata lease identity mismatch"));
    }
    Ok(version.stamp())
}

fn waveform_json(wave: &pcm::Waveform) -> Value {
    json!({"metadata":{"sample_rate":wave.metadata.sample_rate,"channels":wave.metadata.channels,
        "bits_per_sample":wave.metadata.bits_per_sample,"frame_count":wave.metadata.frame_count},
        "bins":wave.bins.iter().map(|b|json!({"minimum":b.minimum,"maximum":b.maximum,"frames":b.frames})).collect::<Vec<_>>(),
        "bytes_read":wave.bytes_read,"complete":wave.complete,
        "presentation":wave.presentation.map(|p|json!({"first_timestamp_100ns":p.first_timestamp_100ns,"span_100ns":p.span_100ns}))})
}
fn parse_hires_versioned_response(bytes:&[u8],nonce:u64,id:fm_contracts::FileId)->Result<VerifiedWaveform,String> {
    let value = unframe(bytes,RESPONSE_LIMIT)?;
    if number(&value,"schema")? != SCHEMA || number(&value,"nonce")? != nonce || value["type"] != "result" {
        return Err(failure("protocol","response provenance mismatch"));
    }
    if number(&value["file_id"],"volume")? != id.volume || number(&value["file_id"],"object")? != id.object {
        return Err(failure("changed","worker source identity mismatch"));
    }
    let kind = value["kind"].as_str().ok_or_else(||failure("protocol","missing result kind"))?;
    if kind != "ok" {
        if !matches!(kind,"unsupported"|"budget"|"changed"|"read"|"protocol") {
            return Err(failure("protocol","unknown worker result kind"));
        }
        return Err(failure(kind,value["detail"].as_str().unwrap_or("analysis did not complete")));
    }
    let version = Version::parse(&value["source"])?;
    if version.volume != id.volume || version.object != id.object {
        return Err(failure("changed","analyzed lease identity mismatch"));
    }
    let wave = &value["waveform"];
    if wave["complete"].as_bool() != Some(true) { return Err(failure("protocol","partial waveform is not a complete result")); }
    let meta = &wave["metadata"];
    let rate = number(meta,"sample_rate")?;
    let channels = number(meta,"channels")?;
    let bits = number(meta,"bits_per_sample")?;
    let frames = number(meta,"frame_count")?;
    let bytes_read = number(wave,"bytes_read")?;
    if rate == 0 || rate > u32::MAX as u64 || !(1..=32).contains(&channels) || !matches!(bits, 8 | 16 | 24 | 32)
        || frames == 0 || frames > HIRES_FRAME_LIMIT || bytes_read > HIRES_SOURCE_LIMIT {
        return Err(failure("protocol","invalid hires waveform metadata"));
    }
    let input = wave["bins"].as_array().filter(|b| !b.is_empty() && b.len() <= pcm::MAX_BINS)
        .ok_or_else(||failure("protocol","invalid hires waveform bin count"))?;
    let mut bins = Vec::with_capacity(input.len());
    for value in input {
        let minimum = value["minimum"].as_i64().filter(|n| (i16::MIN as i64..=i16::MAX as i64).contains(n))
            .ok_or_else(|| failure("protocol","invalid PCM minimum"))? as i16;
        let maximum = value["maximum"].as_i64().filter(|n| (i16::MIN as i64..=i16::MAX as i64).contains(n))
            .ok_or_else(|| failure("protocol","invalid PCM maximum"))? as i16;
        let count = number(value,"frames")?;
        if minimum > maximum || (count == 0 && (minimum != 0 || maximum != 0)) {
            return Err(failure("protocol","invalid hires bin peak bounds"));
        }
        bins.push(pcm::PeakBin { minimum, maximum, frames: count });
    }
    let presentation = wave.get("presentation").filter(|v| !v.is_null()).and_then(|p| {
        let first = p["first_timestamp_100ns"].as_i64()?;
        let span = p["span_100ns"].as_u64().filter(|&s| s > 0)?;
        Some(pcm::Presentation { first_timestamp_100ns: first, span_100ns: span })
    });
    Ok(VerifiedWaveform {
        waveform: pcm::Waveform {
            metadata: pcm::Metadata { sample_rate: rate as u32, channels: channels as u16, bits_per_sample: bits as u16, frame_count: frames },
            bins,
            bytes_read,
            complete: true,
            presentation,
        },
        source: version.stamp(),
    })
}
fn parse_versioned_response(bytes:&[u8],nonce:u64,id:fm_contracts::FileId)->Result<VerifiedWaveform,String> {
    let waveform=parse_response(bytes,nonce,id)?;
    let value=unframe(bytes,RESPONSE_LIMIT)?;
    let source=Version::parse(&value["source"])?.stamp();
    Ok(VerifiedWaveform {waveform,source})
}
fn parse_response(bytes: &[u8], nonce: u64, id: fm_contracts::FileId) -> Result<pcm::Waveform, String> {
    let value = unframe(bytes,RESPONSE_LIMIT)?;
    if number(&value,"schema")? != SCHEMA || number(&value,"nonce")? != nonce || value["type"] != "result" {
        return Err(failure("protocol","response provenance mismatch"));
    }
    if number(&value["file_id"],"volume")? != id.volume || number(&value["file_id"],"object")? != id.object {
        return Err(failure("changed","worker source identity mismatch"));
    }
    let kind = value["kind"].as_str().ok_or_else(||failure("protocol","missing result kind"))?;
    if kind != "ok" {
        if !matches!(kind,"unsupported"|"budget"|"changed"|"read"|"protocol") {
            return Err(failure("protocol","unknown worker result kind"));
        }
        return Err(failure(kind,value["detail"].as_str().unwrap_or("analysis did not complete")));
    }
    let version = Version::parse(&value["source"])?;
    if version.volume != id.volume || version.object != id.object {
        return Err(failure("changed","analyzed lease identity mismatch"));
    }
    let wave = &value["waveform"];
    if wave["complete"].as_bool() != Some(true) { return Err(failure("protocol","partial waveform is not a complete result")); }
    let meta = &wave["metadata"];
    let rate = number(meta,"sample_rate")?;
    let channels = number(meta,"channels")?;
    let bits = number(meta,"bits_per_sample")?;
    let frames = number(meta,"frame_count")?;
    let bytes_read = number(wave,"bytes_read")?;
    if rate == 0 || rate > u32::MAX as u64 || !(1..=32).contains(&channels) || bits != 16
        || frames == 0 || frames > FRAME_LIMIT || bytes_read > SOURCE_LIMIT
        || bytes_read > version.length || frames.checked_mul(channels * 2).and_then(|n|n.checked_add(44)).is_none_or(|n|n > bytes_read) {
        return Err(failure("protocol","invalid waveform metadata or byte coverage"));
    }
    let input = wave["bins"].as_array().filter(|b|b.len()==BINS)
        .ok_or_else(||failure("protocol","invalid waveform bin count"))?;
    let mut bins = Vec::with_capacity(BINS);
    for (index, value) in input.iter().enumerate() {
        let minimum = value["minimum"].as_i64().filter(|n| (i16::MIN as i64..=i16::MAX as i64).contains(n))
            .ok_or_else(|| failure("protocol","invalid PCM minimum"))? as i16;
        let maximum = value["maximum"].as_i64().filter(|n| (i16::MIN as i64..=i16::MAX as i64).contains(n))
            .ok_or_else(|| failure("protocol","invalid PCM maximum"))? as i16;
        let count = number(value,"frames")?;
        let ceil = |n: u128| n.div_ceil(BINS as u128);
        let expected = ceil((index as u128 + 1) * frames as u128) - ceil(index as u128 * frames as u128);
        if count as u128 != expected || minimum > maximum || count == 0 && (minimum != 0 || maximum != 0) {
            return Err(failure("protocol","invalid bin coverage or peaks"));
        }
        bins.push(pcm::PeakBin { minimum,maximum,frames:count });
    }
    Ok(pcm::Waveform { metadata:pcm::Metadata { sample_rate:rate as u32,channels:channels as u16,
        bits_per_sample:16,frame_count:frames },bins,bytes_read,complete:true,presentation:None })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WorkerMode {
    LegacyWav,
    HiresWav,
    MediaFoundation,
    MetadataOnly,
}

fn worker_request_mode(bytes: &[u8]) -> Result<(u64, LocatedFile, WorkerMode), String> {
    let value = unframe(bytes,REQUEST_LIMIT)?;
    let mode = match value["type"].as_str() {
        Some("request") => WorkerMode::LegacyWav,
        Some("hires_request") => WorkerMode::HiresWav,
        Some("mf_request") => WorkerMode::MediaFoundation,
        Some("metadata") => WorkerMode::MetadataOnly,
        _ => return Err(failure("protocol","invalid request provenance")),
    };
    if number(&value,"schema")? != SCHEMA || number(&value,"nonce")? == 0 {
        return Err(failure("protocol","invalid request provenance"));
    }
    let file: LocatedFile = serde_json::from_value(value["file"].clone()).map_err(|e|failure("protocol",e))?;
    if !file.path.is_absolute() { return Err(failure("protocol","source path must be absolute")); }
    Ok((number(&value,"nonce")?, file, mode))
}

#[cfg(test)]
fn worker_request(bytes: &[u8]) -> Result<(u64,LocatedFile,bool), String> {
    let (nonce, file, mode) = worker_request_mode(bytes)?;
    Ok((nonce, file, mode == WorkerMode::MetadataOnly))
}
/// Dispatch before GPUI/runtime initialization when --audio-waveform-worker is
/// present. Only private stdin/stdout protocol and one verified read lease are
/// used; no GUI, runtime, cache or user configuration is initialized.
pub fn worker() -> i32 {
    worker_io(io::stdin().lock(),io::stdout().lock())
}
// Shared with the isolated protocol harness. This does not dispatch another
// process or change limits; production worker() always uses private stdio.
pub(crate) fn worker_io(input: impl Read, mut output: impl Write) -> i32 {
    let mut bytes = Vec::new();
    if input.take((REQUEST_LIMIT+13) as u64).read_to_end(&mut bytes).is_err() { return 2; }
    let (nonce, file, mode) = match worker_request_mode(&bytes) { Ok(value)=>value, Err(_)=>return 2 };
    let metadata_only = mode == WorkerMode::MetadataOnly;
    let started = Instant::now();
    let mut source_version = None;
    let result = (|| {
        let mut source = fm_platform_windows::source_lease(&file.path,false).map_err(read_error)?;
        let version = Version::read(&source)?;
        source_version = Some(version);
        if version.volume != file.id.volume || version.object != file.id.object {
            return Err(failure("changed","waveform source identity changed"));
        }
        if metadata_only {
            // Same sole lease, identity + native metadata read twice, zero PCM.
            if Version::read(&source)?!=version {return Err(failure("changed","source version changed during metadata probe"));}
            return Ok(None);
        }
        let wave = match mode {
            WorkerMode::LegacyWav => {
                pcm::analyze(&mut source, pcm::Limits { max_read_bytes:SOURCE_LIMIT,max_frames:FRAME_LIMIT,bins:BINS }, || {
                    if started.elapsed() >= WALL_LIMIT { Err(io::Error::new(io::ErrorKind::TimedOut,"waveform analysis deadline")) } else { Ok(()) }
                }).map_err(|error| match error {
                    pcm::Error::Unsupported(detail) => failure("unsupported",detail),
                    pcm::Error::Budget(detail) => failure("budget",detail),
                    pcm::Error::Aborted(error) => failure("budget",error),
                    pcm::Error::Invalid(detail) => failure("read",format!("invalid WAV: {detail}")),
                    pcm::Error::Io(error) => read_error(error),
                })?
            }
            WorkerMode::HiresWav => {
                let hires = pcm::analyze_hires(&mut source, pcm::Limits { max_read_bytes:HIRES_SOURCE_LIMIT,max_frames:HIRES_FRAME_LIMIT,bins:BINS }, || {
                    if started.elapsed() >= HIRES_WALL_LIMIT { Err(io::Error::new(io::ErrorKind::TimedOut,"waveform analysis deadline")) } else { Ok(()) }
                });
                match hires {
                    Ok(wave) => wave,
                    Err(pcm::Error::Unsupported(_)) => {
                        // Compressed WAV (e.g. ADPCM / RF64): let Media Foundation decode it cleanly.
                        super::waveform_mf_stream::analyze_path(&file.path, version.length, BINS, started + HIRES_WALL_LIMIT)?
                    }
                    Err(pcm::Error::Budget(detail)) => return Err(failure("budget",detail)),
                    Err(pcm::Error::Aborted(error)) => return Err(failure("budget",error)),
                    Err(pcm::Error::Invalid(detail)) => return Err(failure("read",format!("invalid WAV: {detail}"))),
                    Err(pcm::Error::Io(error)) => return Err(read_error(error)),
                }
            }
            WorkerMode::MediaFoundation => {
                super::waveform_mf_stream::analyze_path(&file.path, version.length, BINS, started + HIRES_WALL_LIMIT)?
            }
            WorkerMode::MetadataOnly => unreachable!(),
        };
        if Version::read(&source)? != version { return Err(failure("changed","source version changed before result commit")); }
        Ok(Some(wave))
    })();
    let value = match result {
        Ok(Some(wave)) => json!({"schema":SCHEMA,"type":"result","nonce":nonce,"file_id":file.id,
            "source":source_version.map(Version::json),"kind":"ok","waveform":waveform_json(&wave)}),
        Ok(None) => json!({"schema":SCHEMA,"type":"metadata_result","nonce":nonce,"file_id":file.id,
            "source":source_version.map(Version::json),"kind":"ok","complete":true}),
        Err(error) => {
            let (kind,detail) = ["unsupported","budget","changed","read","protocol"].iter()
                .find_map(|kind|error.strip_prefix(&format!("[{kind}] ")).map(|detail|(*kind,detail)))
                .unwrap_or(("read",error.as_str()));
            json!({"schema":SCHEMA,"type":if metadata_only {"metadata_result"}else{"result"},"nonce":nonce,"file_id":file.id,
                "source":source_version.map(Version::json),"kind":kind,"detail":detail})
        }
    };
    let bytes = match framed(&value,RESPONSE_LIMIT) { Ok(bytes)=>bytes,Err(_)=>return 3 };
    if output.write_all(&bytes).is_err() { return 4; }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    fn version() -> Version { Version { volume:1,object:2,length:48,modified:3,change:change_time::ChangeTime::Known(4) } }
    fn id() -> fm_contracts::FileId { fm_contracts::FileId { volume:1,object:2 } }
    fn sample_response() -> Value {
        let mut bytes = b"RIFF".to_vec(); bytes.extend(40u32.to_le_bytes()); bytes.extend(b"WAVEfmt ");
        bytes.extend(16u32.to_le_bytes()); bytes.extend(1u16.to_le_bytes()); bytes.extend(1u16.to_le_bytes());
        bytes.extend(8000u32.to_le_bytes()); bytes.extend(16000u32.to_le_bytes()); bytes.extend(2u16.to_le_bytes());
        bytes.extend(16u16.to_le_bytes()); bytes.extend(b"data"); bytes.extend(4u32.to_le_bytes()); bytes.extend([0,0,255,127]);
        let wave = pcm::analyze(&mut Cursor::new(bytes),pcm::Limits::default(),||Ok(())).unwrap();
        json!({"schema":SCHEMA,"type":"result","nonce":7,"file_id":id(),"source":version().json(),"kind":"ok","waveform":waveform_json(&wave)})
    }
    #[test]
    fn truthful_round_trip_and_exact_bin_coverage() {
        let bytes = framed(&sample_response(),RESPONSE_LIMIT).unwrap();
        let wave = parse_response(&bytes,7,id()).unwrap(); assert!(wave.complete);
        assert_eq!(wave.metadata.frame_count,2); assert_eq!(wave.bins[128].maximum,32767);
        assert_eq!(wave.bins.iter().map(|b|b.frames).sum::<u64>(),2);
    }
    #[test]
    fn wrong_provenance_source_partial_and_extra_frame_are_rejected() {
        for (key,value) in [("schema",json!(2)),("nonce",json!(8)),("type",json!("request"))] {
            let mut response = sample_response(); response[key]=value;
            assert!(parse_response(&framed(&response,RESPONSE_LIMIT).unwrap(),7,id()).is_err());
        }
        let mut response=sample_response();response["source"]["object"]=json!(4);
        assert!(parse_response(&framed(&response,RESPONSE_LIMIT).unwrap(),7,id()).unwrap_err().starts_with("[changed]"));
        response=sample_response();response["waveform"]["complete"]=json!(false);
        assert!(parse_response(&framed(&response,RESPONSE_LIMIT).unwrap(),7,id()).is_err());
        let mut bytes=framed(&sample_response(),RESPONSE_LIMIT).unwrap();bytes.push(0);assert!(unframe(&bytes,RESPONSE_LIMIT).is_err());
    }
    #[test]
    fn oversized_and_malformed_frames_do_not_parse() {
        assert!(framed(&json!({"detail":"x".repeat(REQUEST_LIMIT)}),REQUEST_LIMIT).is_err());
        for bytes in [vec![],vec![0;12],vec![0;RESPONSE_LIMIT+13]] { assert!(unframe(&bytes,RESPONSE_LIMIT).is_err()); }
        let mut bytes=framed(&sample_response(),RESPONSE_LIMIT).unwrap();bytes[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(unframe(&bytes,RESPONSE_LIMIT).is_err());
    }
    #[test]
    fn invalid_metadata_peaks_empty_bins_and_coverage_are_rejected() {
        let changes=[("sample_rate",json!(0)),("channels",json!(0)),("bits_per_sample",json!(32)),("frame_count",json!(FRAME_LIMIT+1))];
        for (key,value) in changes {
            let mut response=sample_response();response["waveform"]["metadata"][key]=value;
            assert!(parse_response(&framed(&response,RESPONSE_LIMIT).unwrap(),7,id()).is_err());
        }
        for (index,key,value) in [(0,"frames",json!(2)),(0,"maximum",json!(40000)),(1,"maximum",json!(1))] {
            let mut response=sample_response();response["waveform"]["bins"][index][key]=value;
            assert!(parse_response(&framed(&response,RESPONSE_LIMIT).unwrap(),7,id()).is_err());
        }
    }
    #[test]
    fn failure_classes_survive_protocol_without_becoming_complete() {
        for kind in ["unsupported","budget","changed","read","protocol"] {
            let mut response=sample_response();response["kind"]=json!(kind);response["detail"]=json!("actual failure");
            assert!(parse_response(&framed(&response,RESPONSE_LIMIT).unwrap(),7,id()).unwrap_err().starts_with(&format!("[{kind}]")));
        }
    }
    #[test]
    fn captured_file_and_absolute_path_are_required() {
        let file=LocatedFile {id:id(),path:std::path::PathBuf::from(r"E:\owned\sample.wav")};
        let request=json!({"schema":SCHEMA,"type":"request","nonce":7,"file":file});
        assert!(worker_request(&framed(&request,REQUEST_LIMIT).unwrap()).is_ok());
        let mut relative=request.clone();relative["file"]=json!(LocatedFile {id:id(),path:"relative.wav".into()});
        assert!(worker_request(&framed(&relative,REQUEST_LIMIT).unwrap()).is_err());
        let mut missing=request.clone();missing["file"]=Value::Null;
        assert!(worker_request(&framed(&missing,REQUEST_LIMIT).unwrap()).is_err());
        let mut no_nonce=request;no_nonce["nonce"]=json!(0);
        assert!(worker_request(&framed(&no_nonce,REQUEST_LIMIT).unwrap()).is_err());
    }
    #[test]
    fn one_permit_and_cancellation_before_admission() {
        let cancel=Cancel::default();
        let first=Permit::acquire(&cancel).unwrap();
        assert!(Permit::acquire(&cancel).err().unwrap().starts_with("[busy]"));
        let cancelled=Cancel::default();cancelled.cancel();
        assert!(Permit::acquire(&cancelled).err().unwrap().starts_with("[cancelled]"));
        drop(first);assert!(Permit::acquire(&cancel).is_ok());
    }
    fn metadata_response() -> Value {
        json!({"schema":SCHEMA,"type":"metadata_result","nonce":7,"file_id":id(),
            "source":version().json(),"kind":"ok","complete":true})
    }
    #[test]
    fn versioned_result_keeps_the_analyzed_native_stamp() {
        let response=sample_response();
        let result=parse_versioned_response(&framed(&response,RESPONSE_LIMIT).unwrap(),7,id()).unwrap();
        assert_eq!(result.source,version().stamp());assert_eq!(result.waveform.metadata.frame_count,2);
    }
    #[test]
    fn metadata_is_complete_without_pcm_or_waveform_content() {
        let bytes=framed(&metadata_response(),RESPONSE_LIMIT).unwrap();
        assert_eq!(parse_metadata_response(&bytes,7,id()).unwrap(),version().stamp());
        let mut response=metadata_response();response["source"]["length"]=json!(u64::MAX);
        // Metadata-only does not read or reject a file because its body is huge.
        assert_eq!(parse_metadata_response(&framed(&response,RESPONSE_LIMIT).unwrap(),7,id()).unwrap().length,u64::MAX);
        response["source"]["length"]=json!(0);
        assert_eq!(parse_metadata_response(&framed(&response,RESPONSE_LIMIT).unwrap(),7,id()).unwrap().length,0);
    }
    #[test]
    fn metadata_rejects_nonce_source_partial_and_pcm_confusion() {
        for (key,value) in [("schema",json!(2)),("nonce",json!(8)),("type",json!("result")),
            ("complete",json!(false)),("waveform",Value::Null)] {
            let mut response=metadata_response();response[key]=value;
            assert!(parse_metadata_response(&framed(&response,RESPONSE_LIMIT).unwrap(),7,id()).is_err());
        }
        for field in ["file_id","source"] {
            let mut response=metadata_response();response[field]["object"]=json!(3);
            assert!(parse_metadata_response(&framed(&response,RESPONSE_LIMIT).unwrap(),7,id()).unwrap_err().starts_with("[changed]"));
        }
        let mut response=metadata_response();response["source"]["modified"]=Value::Null;
        assert!(parse_metadata_response(&framed(&response,RESPONSE_LIMIT).unwrap(),7,id()).is_err());
    }
    #[test]
    fn metadata_request_dispatch_and_real_error_details_are_preserved() {
        let file=LocatedFile {id:id(),path:std::path::PathBuf::from(r"E:\owned\sample.flac")};
        for (kind,is_probe) in [("metadata",true),("request",false)] {
            let request=json!({"schema":SCHEMA,"type":kind,"nonce":7,"file":file});
            assert_eq!(worker_request(&framed(&request,REQUEST_LIMIT).unwrap()).unwrap().2,is_probe);
        }
        let mut response=metadata_response();response["kind"]=json!("read");response["detail"]=json!("Access is denied. (os error 5)");
        let error=parse_metadata_response(&framed(&response,RESPONSE_LIMIT).unwrap(),7,id()).unwrap_err();
        assert!(error.starts_with("[read]"));assert!(error.contains("os error 5"));
    }
    #[test]
    fn metadata_and_decode_retain_known_or_weak_changetime_without_loss() {
        for change in [change_time::ChangeTime::Known(40),change_time::ChangeTime::Unsupported {
            reason:change_time::WeakReason::ApiUnsupported,os_error:Some(50)}] {
            let mut decoded=sample_response();decoded["source"]["change_time"]=change.json();
            let decoded=parse_versioned_response(&framed(&decoded,RESPONSE_LIMIT).unwrap(),7,id()).unwrap();
            let mut probed=metadata_response();probed["source"]["change_time"]=change.json();
            let probed=parse_metadata_response(&framed(&probed,RESPONSE_LIMIT).unwrap(),7,id()).unwrap();
            assert_eq!(decoded.source,probed);assert_eq!(probed.change_time,change);
            assert_eq!(probed.json()["weak"],json!(change.is_weak()));
        }
    }
    #[test]
    fn missing_changetime_does_not_silently_weaken_old_worker_results() {
        let mut decoded=sample_response();decoded["source"].as_object_mut().unwrap().remove("change_time");
        assert!(parse_versioned_response(&framed(&decoded,RESPONSE_LIMIT).unwrap(),7,id()).is_err());
        let mut probed=metadata_response();probed["source"].as_object_mut().unwrap().remove("change_time");
        assert!(parse_metadata_response(&framed(&probed,RESPONSE_LIMIT).unwrap(),7,id()).is_err());
    }
}
