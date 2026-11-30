//! MF53 sidecar host proposal. NOT compiled or run in this source-only stage.
//!
//! Call only on the existing waveform background thread, inside the shared
//! one-analysis Permit AND file_reads ReadGuard, passing that guard's cancel.
//! This adapter does not acquire another permit, query source metadata, open a
//! source, initialize Media Foundation, or fall back to an executable on PATH.
//! The package owner must attest the exact sidecar in the candidate manifest.
use super::pcm;
use fm_contracts::{Cancel, FileId, LocatedFile};
use serde_json::{json, Value};
use std::{
    io::{self, Read, Write},
    os::windows::{fs::MetadataExt, io::AsRawHandle, process::CommandExt},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{atomic::{AtomicU64, Ordering}, mpsc},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const SCHEMA: u64 = 2;
const SIDECAR: &str = "filesmate-mf-waveform-worker.exe";
const REQUEST_MAX: usize = 64 * 1024;
const RESPONSE_MAX: usize = 128 * 1024;
const SOURCE_MAX: u64 = 64 * 1024 * 1024;
const DECODED_MAX: u64 = 64 * 1024 * 1024;
const BOTH_PASS_FRAMES_MAX: u64 = 16 * 1024 * 1024;
const PROCESS_MAX: u64 = 192 * 1024 * 1024;
const BINS: u64 = 256;
const WALL: Duration = Duration::from_secs(3);
const CPU_MS: u64 = 1000;
static NONCE: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
struct Metrics {
    pid: u32,
    elapsed_ms: u64,
    cpu_ms: u64,
    private_peak: u64,
    working_peak: u64,
    memory_samples: u64,
    exit_code: Option<i32>,
    cancelled: bool,
    timed_out: bool,
    cpu_budget: bool,
    memory_budget: bool,
    forced: bool,
    // Only a fully validated success may populate these diagnostic fields.
    usage: Option<Value>,
    source: Option<Value>,
}
impl Metrics {
    fn json(&self) -> Value {
        json!({"pid":self.pid,"elapsed_ms":self.elapsed_ms,"cpu_ms":self.cpu_ms,
            "private_bytes_max":self.private_peak,"working_set_bytes_max":self.working_peak,
            "memory_samples":self.memory_samples,"exit_code":self.exit_code,
            "cancelled":self.cancelled,"timed_out":self.timed_out,"cpu_budget_exceeded":self.cpu_budget,
            "memory_budget_exceeded":self.memory_budget,"forced_termination":self.forced,
            "validated_usage":self.usage,"validated_source":self.source})
    }
}
fn error(kind: &str, detail: impl std::fmt::Display) -> String {
    format!("[{kind}] {}",detail.to_string().chars().take(768).collect::<String>())
}
fn read_error(detail: io::Error) -> String { error("read",detail) }
fn protocol(detail: impl std::fmt::Display) -> String { error("protocol",detail) }
fn cancelled(cancel: &Cancel) -> Result<(),String> {
    if cancel.is_cancelled() {Err(error("cancelled","MF waveform analysis cancelled"))} else {Ok(())}
}
fn number(value: &Value, key: &str) -> Result<u64,String> {
    value.get(key).and_then(Value::as_u64).ok_or_else(||protocol(format!("missing or invalid {key}")))
}
fn nonce() -> u64 {
    let now=SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64;
    (now ^ (std::process::id() as u64).rotate_left(32) ^ NONCE.fetch_add(1,Ordering::Relaxed)).max(1)
}
fn request(file: &LocatedFile, nonce: u64) -> Result<Vec<u8>,String> {
    if nonce==0 || !file.path.is_absolute() {return Err(protocol("absolute captured path and nonzero nonce required"));}
    // PathBuf's serde representation is the sidecar protocol. Never use a lossy
    // conversion: an unpaired UTF-16 path is unsupported rather than redirected.
    let path=serde_json::to_value(&file.path)
        .map_err(|e|error("unsupported",format!("source path cannot be encoded without loss: {e}")))?;
    let value=json!({"schema":SCHEMA,"nonce":nonce,"path":path,
        "expected":{"volume":file.id.volume,"object":file.id.object},
        "limits":{"source_bytes":SOURCE_MAX,"decoded_bytes":DECODED_MAX,
            "decoded_frames":BOTH_PASS_FRAMES_MAX,"bins":BINS,"wall_ms":2500,"cpu_ms":CPU_MS}});
    let payload=serde_json::to_vec(&value).map_err(protocol)?;
    if payload.is_empty() || payload.len()>REQUEST_MAX {return Err(protocol("MF53 request exceeds 64KiB"));}
    let mut bytes=Vec::with_capacity(payload.len()+4);
    bytes.extend((payload.len() as u32).to_le_bytes());bytes.extend(payload);Ok(bytes)
}
fn unframe(bytes: &[u8]) -> Result<Value,String> {
    if bytes.len()<8 || bytes.len()>RESPONSE_MAX+8 || &bytes[..4]!=b"FM53" {
        return Err(protocol("invalid MF53 response signature or size"));
    }
    let length=u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    if length==0 || length>RESPONSE_MAX || bytes.len()!=length+8 {return Err(protocol("invalid MF53 response length"));}
    serde_json::from_slice(&bytes[8..]).map_err(protocol)
}
fn hard_exit(status: ExitStatus) -> Option<String> {
    match status.code() {
        Some(124)=>Some(error("budget","MF sidecar hard wall deadline (exit 124)")),
        Some(125)=>Some(error("budget","MF sidecar process CPU budget (exit 125)")),
        Some(126)=>Some(error("budget","MF sidecar private/working-set budget (exit 126)")),
        Some(127)=>Some(error("read","MF sidecar process monitoring failed (exit 127)")),
        Some(130)=>Some(error("cancelled","MF sidecar cancellation grace expired (exit 130)")),
        _=>None,
    }
}
struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(),Ok(Some(_))) {let _=self.0.kill();}
        let _=self.0.wait();
    }
}
fn stop(child: &mut Child, metrics: &mut Metrics) {
    if !matches!(child.try_wait(),Ok(Some(_))) {metrics.forced=true;let _=child.kill();}
    if let Ok(status)=child.wait() {metrics.exit_code=status.code();}
}

/// Existing broker must retain its Permit and ReadGuard across this call. Use
/// &read.cancel, so captured file operations also cancel/release this analysis.
/// No join belongs on the UI thread; this synchronous API is background-only.
pub fn analyze(file: &LocatedFile, cancel: &Cancel) -> Result<pcm::Waveform,String> {
    analyze_versioned(file,cancel).map(|result|result.0)
}
/// Carries the already strictly validated native lease stamp through the host.
/// No second source open/probe is used to invent a version for decoded bins.
pub fn analyze_versioned(file:&LocatedFile,cancel:&Cancel)->Result<(pcm::Waveform,super::waveform::SourceStamp),String> {
    cancelled(cancel)?;
    let nonce=nonce();
    let bytes=request(file,nonce)?;
    let exe=std::env::current_exe().map_err(read_error)?;
    let parent=exe.parent().ok_or_else(||error("unsupported","candidate has no sidecar directory"))?;
    let sidecar=parent.join(SIDECAR);
    // This is a sidecar/package check, never a query against file.path.
    match std::fs::symlink_metadata(&sidecar) {
        Ok(meta) if meta.is_file() && meta.file_attributes()&0x400==0=>{},
        Ok(_)=>return Err(error("unsupported","MF sidecar is not an ordinary candidate file")),
        Err(e) if e.kind()==io::ErrorKind::NotFound=>return Err(error("unsupported","MF sidecar is absent from this candidate")),
        Err(e)=>return Err(read_error(e)),
    }
    cancelled(cancel)?;
    let mut command=Command::new(&sidecar);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(0x08000000);
    let started=Instant::now();
    let mut child=OwnedChild(command.spawn().map_err(read_error)?);
    let mut metrics=Metrics{pid:child.0.id(),..Metrics::default()};
    crate::record(json!({"event":"audio_waveform_mf_start","file_id":file.id,"pid":metrics.pid,
        "sidecar":SIDECAR,"wall_limit_ms":3000,"cpu_limit_ms":CPU_MS,"source_limit_bytes":SOURCE_MAX,
        "both_pass_decoded_limit_bytes":DECODED_MAX,"both_pass_frame_limit":BOTH_PASS_FRAMES_MAX}));
    let handle=fm_platform_windows::pdf_preview::process_handle(child.0.as_raw_handle());
    let result=(|| {
        // The child may also constrain itself. Failure to establish the host Job
        // is a real setup failure; never continue with a weaker fallback.
        let _job=fm_platform_windows::pdf_preview::DecoderJob::limit(handle).map_err(read_error)?;
        let mut stdin=child.0.stdin.take().ok_or_else(||protocol("missing child input pipe"))?;
        let stdout=child.0.stdout.take().ok_or_else(||protocol("missing child output pipe"))?;
        let response=thread::scope(|scope| {
            let (control_tx,control_rx)=mpsc::sync_channel::<u8>(1);
            let writer=thread::Builder::new().name("fm-mf53-request".into()).spawn_scoped(scope,move|| {
                stdin.write_all(&bytes)?;
                // A live pipe permits the optional C byte. EOF is also legal;
                // dropping control_tx after child exit releases this writer.
                if let Ok(byte)=control_rx.recv() {stdin.write_all(&[byte])?;}
                Ok::<(),io::Error>(())
            }).map_err(read_error)?;
            let reader=match thread::Builder::new().name("fm-mf53-response".into()).spawn_scoped(scope,move|| {
                let mut bytes=Vec::new();
                stdout.take((RESPONSE_MAX+9) as u64).read_to_end(&mut bytes).map(|_|bytes)
            }) {
                Ok(reader)=>reader,
                Err(e)=>{stop(&mut child.0,&mut metrics);drop(control_tx);return Err(read_error(e));},
            };
            let status=loop {
                let (cpu,private,working,available)=fm_platform_windows::pdf_preview::counters(handle);
                metrics.cpu_ms=metrics.cpu_ms.max(cpu);
                if available {
                    metrics.memory_samples+=1;metrics.private_peak=metrics.private_peak.max(private);
                    metrics.working_peak=metrics.working_peak.max(working);
                }
                if cancel.is_cancelled() {
                    metrics.cancelled=true;let _=control_tx.try_send(b'C');
                    stop(&mut child.0,&mut metrics);break Err(error("cancelled","MF waveform analysis cancelled"));
                }
                if started.elapsed()>=WALL || metrics.cpu_ms>CPU_MS
                    || metrics.private_peak>PROCESS_MAX || metrics.working_peak>PROCESS_MAX {
                    metrics.timed_out=started.elapsed()>=WALL;metrics.cpu_budget=metrics.cpu_ms>CPU_MS;
                    metrics.memory_budget=metrics.private_peak>PROCESS_MAX || metrics.working_peak>PROCESS_MAX;
                    stop(&mut child.0,&mut metrics);
                    break Err(error("budget",if metrics.timed_out {"MF process deadline (3000ms)"}
                        else if metrics.cpu_budget {"MF process CPU limit (1000ms)"} else {"MF process memory limit (192MiB)"}));
                }
                match child.0.try_wait() {
                    Ok(Some(status))=>{metrics.exit_code=status.code();break Ok(status);},
                    Ok(None)=>{},
                    Err(e)=>{stop(&mut child.0,&mut metrics);break Err(read_error(e));},
                }
                thread::park_timeout(Duration::from_millis(20));
            };
            // Stop/exited process and closed command queue precede all pipe joins.
            drop(control_tx);
            let written=writer.join().map_err(|_|protocol("MF request thread failed"));
            let received=reader.join().map_err(|_|protocol("MF response thread failed"));
            let status=status?;
            if let Some(error)=hard_exit(status) {return Err(error);}
            written?.map_err(read_error)?;
            let bytes=received?.map_err(read_error)?;
            let response=match unframe(&bytes) {
                Ok(response)=>response,
                Err(detail) if !status.success()=>return Err(error("read",
                    format!("MF sidecar exited with {:?}; no valid response: {detail}",status.code()))),
                Err(detail)=>return Err(detail),
            };
            // Even an exit0 is insufficient: a framed complete:false is failure.
            let waveform=match parse_response(&response,nonce,file.id) {
                Ok(waveform)=>waveform,
                Err(detail) if !status.success()=>return Err(format!("{detail}; MF sidecar exit {:?}",status.code())),
                Err(detail)=>return Err(detail),
            };
            if !status.success() {return Err(error("read",format!("MF sidecar exited with {:?}",status.code())));}
            Ok((waveform,response))
        })?;
        cancelled(cancel)?;
        metrics.usage=Some(response.1["usage"].clone());
        metrics.source=Some(response.1["waveform"]["source"].clone());
        let source=&response.1["waveform"]["source"];
        let stamp=source_stamp(source)?;
        Ok((response.0,stamp))
    })();
    stop(&mut child.0,&mut metrics);
    metrics.elapsed_ms=started.elapsed().as_millis() as u64;
    metrics.cpu_ms=metrics.cpu_ms.max(fm_platform_windows::pdf_preview::counters(handle).0);
    let result=if cancel.is_cancelled() {metrics.cancelled=true;Err(error("cancelled","MF result cancelled before commit"))}
        else if metrics.cpu_ms>CPU_MS {metrics.cpu_budget=true;Err(error("budget","MF process CPU limit (1000ms)"))}
        else {result};
    crate::record(json!({"event":"audio_waveform_mf_end","file_id":file.id,"metrics":metrics.json(),
        "result":result.as_ref().map(|(w,stamp)|json!({"complete":w.complete,"frames":w.metadata.frame_count,
            "source_bytes":w.bytes_read,"decoded_bits_per_sample":w.metadata.bits_per_sample,
            "source_stamp":stamp.json()})).map_err(|e|e.clone())}));
    result
}

fn remote_error(value: &Value) -> Result<String,String> {
    let kind=value["kind"].as_str().ok_or_else(||protocol("missing MF error kind"))?;
    let class=match kind {
        "unsupported"=>"unsupported","source_changed"=>"changed","budget"=>"budget","cancelled"=>"cancelled",
        "invalid_request"=>"protocol","io"|"decode"|"resource_setup"|"internal"=>"read",
        _=>return Err(protocol("unknown MF error kind")),
    };
    let message=value["message"].as_str().ok_or_else(||protocol("missing MF error message"))?;
    if message.chars().count()>512 {return Err(protocol("MF error message exceeds limit"));}
    let mut detail=message.to_owned();
    for key in ["hresult","os_error"] {
        if let Some(code)=value.get(key).filter(|v|!v.is_null()) {
            let code=code.as_i64().filter(|n|(i32::MIN as i64..=i32::MAX as i64).contains(n))
                .ok_or_else(||protocol("invalid MF numeric failure code"))?;
            if key=="hresult" {detail.push_str(&format!("; HRESULT 0x{:08X} ({code})",code as i32 as u32));}
            else {detail.push_str(&format!("; OS error {code}"));}
        }
    }
    Ok(error(class,detail))
}

fn source_stamp(source:&Value)->Result<super::waveform::SourceStamp,String> {
    Ok(super::waveform::SourceStamp {length:number(source,"length")?,
        last_write_filetime:number(source,"last_write_filetime")?,
        change_time:super::waveform::change_time::ChangeTime::parse(&source["change_time"]).map_err(protocol)?})
}
fn parse_response(value: &Value, nonce: u64, expected: FileId) -> Result<pcm::Waveform,String> {
    if nonce==0 || number(value,"schema")?!=SCHEMA || number(value,"nonce")?!=nonce {
        // Startup setup failures can precede receipt of the request (nonce0).
        // Refuse them as bound results, while retaining a valid diagnostic.
        let diagnostic=if value["complete"].as_bool()==Some(false) {remote_error(&value["error"]).ok()} else {None};
        return Err(protocol(match diagnostic {Some(detail)=>format!("MF response provenance mismatch; child diagnostic: {detail}"),
            None=>"MF response provenance mismatch".to_owned()}));
    }
    let complete=value["complete"].as_bool().ok_or_else(||protocol("missing MF completion state"))?;
    let usage=&value["usage"];
    // Validate numeric wire types even for failures. Successful results receive
    // the stronger coverage and budget checks below; budget failures stay errors.
    let source_bytes=number(usage,"source_bytes")?;
    let decoded_bytes=number(usage,"decoded_bytes")?;
    let frames_both=number(usage,"decoded_frames_both_passes")?;
    let seeks=number(usage,"source_seeks")?;
    let samples=number(usage,"samples")?;
    let elapsed=number(usage,"elapsed_ms")?;
    let cpu=number(usage,"process_cpu_ms")?;
    let private=number(usage,"observed_private_peak")?;
    let working=number(usage,"observed_working_set_peak")?;
    if !complete {
        if !value["waveform"].is_null() {return Err(protocol("partial MF waveform must not accompany failure"));}
        return Err(remote_error(&value["error"])?);
    }
    if !value["error"].is_null() {return Err(protocol("successful MF response also reports an error"));}
    if source_bytes==0 || source_bytes>SOURCE_MAX || decoded_bytes>DECODED_MAX || frames_both>BOTH_PASS_FRAMES_MAX
        || seeks>4096 || samples<2 || samples>100_000 || elapsed>3000 || cpu>CPU_MS
        || private>PROCESS_MAX || working>PROCESS_MAX {
        return Err(error("budget","MF successful response exceeds negotiated source/decoded/process budgets"));
    }
    let wave=&value["waveform"];
    if number(wave,"passes")?!=2 {return Err(protocol("MF waveform requires two complete passes"));}
    let source=&wave["source"];
    if number(source,"volume")?!=expected.volume || number(source,"object")?!=expected.object {
        return Err(error("changed","MF analyzed source identity mismatch"));
    }
    if number(source,"length")?==0 {return Err(protocol("MF successful source is empty"));}
    source_stamp(source)?;
    let format=&wave["format"];
    let rate=number(format,"sample_rate")?;
    let channels=number(format,"channels")?;
    let bits=number(format,"decoded_bits_per_sample")?;
    let align=number(format,"block_align")?;
    let frames=number(wave,"decoded_frames")?;
    if !(1..=384_000).contains(&rate) || !(1..=32).contains(&channels) || bits!=16 || align!=channels*2
        || frames==0 || frames.checked_mul(2)!=Some(frames_both)
        || frames_both.checked_mul(align)!=Some(decoded_bytes) {
        return Err(protocol("MF PCM layout or complete two-pass coverage mismatch"));
    }
    let first=wave["first_timestamp_100ns"].as_i64().ok_or_else(||protocol("invalid native first timestamp"))?;
    let end=wave["presentation_end_100ns"].as_i64().ok_or_else(||protocol("invalid native presentation endpoint"))?;
    let span=number(wave,"presentation_duration_100ns")?;
    let timeline_samples=number(wave,"timeline_samples")?;
    number(wave,"timeline_fingerprint")?;
    if span==0 || span>864_000_000_000 || i128::from(end)-i128::from(first)!=i128::from(span)
        || timeline_samples==0 || timeline_samples>100_000 || samples<timeline_samples*2
        || number(wave,"decoded_frame_duration_100ns")?!=(u128::from(frames)*10_000_000/u128::from(rate)) as u64
        || number(wave,"decoded_duration_ms")?!=(u128::from(frames)*1000).div_ceil(u128::from(rate)) as u64
        || number(wave,"presentation_duration_ms")?!=span.div_ceil(10_000) {
        return Err(protocol("MF native presentation or decoded-duration contract mismatch"));
    }
    // The axes have different meanings: each bin is an equal native-time span,
    // while first_frame/frames enumerate only PCM that actually exists there.
    // No fictional PCM is inserted to fill a native gap.
    let count=BINS.min(frames);
    let input=wave["bins"].as_array().filter(|bins|bins.len() as u64==count)
        .ok_or_else(||protocol("MF time-bin count does not match the negotiated plan"))?;
    let mut bins=Vec::with_capacity(input.len());let mut cursor=0u64;
    for bin in input {
        let covered=number(bin,"frames")?;
        let minimum=bin["minimum"].as_i64().filter(|n|(i16::MIN as i64..=i16::MAX as i64).contains(n))
            .ok_or_else(||protocol("invalid MF signed PCM minimum"))? as i16;
        let maximum=bin["maximum"].as_i64().filter(|n|(i16::MIN as i64..=i16::MAX as i64).contains(n))
            .ok_or_else(||protocol("invalid MF signed PCM maximum"))? as i16;
        if number(bin,"first_frame")?!=cursor || covered>frames-cursor || minimum>maximum
            || (covered==0 && (minimum!=0 || maximum!=0)) {
            return Err(protocol("MF time bins have invalid PCM coverage or noncanonical empty content"));
        }
        cursor+=covered;
        bins.push(pcm::PeakBin{minimum,maximum,frames:covered});
    }
    if cursor!=frames {return Err(protocol("MF time bins do not cover every decoded frame exactly once"));}
    Ok(pcm::Waveform{metadata:pcm::Metadata{sample_rate:rate as u32,channels:channels as u16,
        // This is decoder PCM16, never the original compressed file's bit depth.
        bits_per_sample:16,frame_count:frames},bins,bytes_read:source_bytes,complete:true,
        presentation:Some(pcm::Presentation{first_timestamp_100ns:first,span_100ns:span})})
}

#[cfg(test)]
mod tests {
    // Source-level regression cases supplied for the later approved compilation.
    // None have been run as part of this proposal-only stage.
    use super::*;
    fn id()->FileId {FileId{volume:1,object:2}}
    fn valid()->Value {
        json!({"schema":2,"nonce":9,"complete":true,"waveform":{
            "format":{"sample_rate":8000,"channels":1,"decoded_bits_per_sample":16,"block_align":2},
            "decoded_frames":2,"decoded_duration_ms":1,"decoded_frame_duration_100ns":2500,
            "first_timestamp_100ns":-100,"presentation_end_100ns":2400,"presentation_duration_100ns":2500,
            "presentation_duration_ms":1,"timeline_samples":1,"timeline_fingerprint":42,"passes":2,
            "bins":[{"first_frame":0,"frames":1,"minimum":-7,"maximum":8},
                {"first_frame":1,"frames":1,"minimum":10,"maximum":20}],
            "source":{"volume":1,"object":2,"length":2,"last_write_filetime":30,
                "change_time":{"state":"known","filetime":31}}},
            "usage":{"source_bytes":4,"decoded_bytes":8,"decoded_frames_both_passes":4,
                "source_seeks":2,"samples":2,"elapsed_ms":30,"process_cpu_ms":10,
                "observed_private_peak":1000,"observed_working_set_peak":2000}})
    }
    #[test] fn compressed_bytes_are_independent_of_decoded_and_source_length() {
        let wave=parse_response(&valid(),9,id()).unwrap();assert!(wave.complete);
        assert_eq!(wave.bytes_read,4);assert_eq!(wave.bins.len(),2);assert_eq!(wave.metadata.frame_count,2);
    }
    #[test] fn nonce_identity_partial_and_bin_coverage_are_required() {
        assert!(parse_response(&valid(),10,id()).is_err());
        let mut value=valid();value["waveform"]["source"]["object"]=json!(3);
        assert!(parse_response(&value,9,id()).unwrap_err().starts_with("[changed]"));
        let mut value=valid();value["complete"]=json!(false);assert!(parse_response(&value,9,id()).is_err());
        let mut value=valid();value["waveform"]["bins"][1]["first_frame"]=json!(0);
        assert!(parse_response(&value,9,id()).is_err());
    }
    #[test] fn both_pass_pcm_budgets_and_exact_duration_are_required() {
        for (field,value) in [("decoded_bytes",json!(DECODED_MAX+1)),("decoded_frames_both_passes",json!(BOTH_PASS_FRAMES_MAX+1))] {
            let mut response=valid();response["usage"][field]=value;assert!(parse_response(&response,9,id()).is_err());
        }
        let mut response=valid();response["usage"]["decoded_bytes"]=json!(4);assert!(parse_response(&response,9,id()).is_err());
        let mut response=valid();response["waveform"]["decoded_duration_ms"]=json!(0);assert!(parse_response(&response,9,id()).is_err());
    }
    #[test] fn exit0_false_preserves_real_error_codes_without_success() {
        let mut value=valid();value["complete"]=json!(false);value["waveform"]=Value::Null;
        value["error"]=json!({"kind":"io","message":"real permission failure","os_error":5,"hresult":-2147024891i32});
        let error=parse_response(&value,9,id()).unwrap_err();
        assert!(error.starts_with("[read]"));assert!(error.contains("OS error 5"));assert!(error.contains("0x80070005"));
    }
    #[test] fn frame_size_and_trailing_data_are_rejected() {
        let payload=serde_json::to_vec(&valid()).unwrap();let mut frame=b"FM53".to_vec();
        frame.extend((payload.len() as u32).to_le_bytes());frame.extend(payload);
        assert!(unframe(&frame).is_ok());frame.push(0);assert!(unframe(&frame).is_err());
        assert!(unframe(&vec![0;RESPONSE_MAX+9]).is_err());
    }
    #[test] fn native_gaps_and_actual_silence_are_distinct() {
        let mut response=valid();
        // Four real frames: t=0ms, then t=7/8/9ms at 1kHz. The 10ms
        // presentation spans four equal time bins; one has no PCM at all.
        response["waveform"]["format"]["sample_rate"]=json!(1000);
        response["waveform"]["decoded_frames"]=json!(4);
        response["waveform"]["decoded_frame_duration_100ns"]=json!(40000);
        response["waveform"]["decoded_duration_ms"]=json!(4);
        response["waveform"]["first_timestamp_100ns"]=json!(0);
        response["waveform"]["presentation_end_100ns"]=json!(100000);
        response["waveform"]["presentation_duration_100ns"]=json!(100000);
        response["waveform"]["presentation_duration_ms"]=json!(10);
        response["waveform"]["timeline_samples"]=json!(2);
        response["usage"]["samples"]=json!(4);
        response["usage"]["decoded_frames_both_passes"]=json!(8);
        response["usage"]["decoded_bytes"]=json!(16);
        response["waveform"]["bins"]=json!([
            {"first_frame":0,"frames":1,"minimum":0,"maximum":0},
            {"first_frame":1,"frames":0,"minimum":0,"maximum":0},
            {"first_frame":1,"frames":1,"minimum":-2,"maximum":3},
            {"first_frame":2,"frames":2,"minimum":-4,"maximum":5}]);
        let wave=parse_response(&response,9,id()).unwrap();
        assert_eq!(wave.bins[0].frames,1);assert_eq!(wave.bins[1].frames,0);
        assert_eq!(wave.display_duration_ms(),10);assert_eq!(wave.metadata.duration_ms(),4);
        assert_eq!(wave.played_ratio(5),0.5);
        response["waveform"]["bins"][1]["maximum"]=json!(1);
        assert!(parse_response(&response,9,id()).is_err());
    }
    #[test] fn schema_and_native_span_cannot_be_silently_reinterpreted() {
        let mut response=valid();response["schema"]=json!(1);
        assert!(parse_response(&response,9,id()).is_err());
        for (field,value) in [("presentation_duration_100ns",json!(0)),
            ("presentation_end_100ns",json!(i64::MAX)),("timeline_samples",json!(0)),
            ("timeline_fingerprint",Value::Null),("decoded_frame_duration_100ns",json!(1))] {
            let mut response=valid();response["waveform"][field]=value;
            assert!(parse_response(&response,9,id()).is_err());
        }
    }
    #[test] fn known_or_weak_changetime_survives_the_mf_decode_source() {
        use super::super::waveform::change_time::{ChangeTime,WeakReason};
        for change in [ChangeTime::Known(31),ChangeTime::Unsupported {reason:WeakReason::ApiUnsupported,os_error:Some(50)}] {
            let mut response=valid();response["waveform"]["source"]["change_time"]=change.json();
            assert!(parse_response(&response,9,id()).is_ok());
            let stamp=source_stamp(&response["waveform"]["source"]).unwrap();
            assert_eq!(stamp.change_time,change);
            assert_eq!(stamp.json()["weak"],json!(change.is_weak()));
        }
    }
    #[test] fn old_or_zero_changetime_never_silently_weakens_a_success() {
        let mut response=valid();response["waveform"]["source"].as_object_mut().unwrap().remove("change_time");
        assert!(parse_response(&response,9,id()).is_err());
        response["waveform"]["source"]["change_time"]=json!({"state":"known","filetime":0});
        assert!(parse_response(&response,9,id()).is_err());
    }

}
