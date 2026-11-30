//! Explicit, finite directory diagnostics. No old log is appended or removed.
use std::{ffi::OsStr,fs::{self,File,OpenOptions},io::{self,BufWriter,Write},
 path::{Component,Path,PathBuf},sync::{Mutex,OnceLock},time::{Instant,SystemTime,UNIX_EPOCH}};

const LINE_BUFFER_BYTES:usize=4096;
const SLOT_COUNT:usize=4;
const SLOT_NAMES:[&str;SLOT_COUNT]=["directory-00.jsonl","directory-01.jsonl","directory-02.jsonl","directory-03.jsonl"];
const FILE_BYTES:u64=8*1024*1024;
const SESSION_BYTES:u64=16*1024*1024;
const MAX_ANCESTORS:usize=64;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum DiagnosticMode {Disabled,Ready,Halted,Closed}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct DiagnosticFailure {
 pub code:&'static str,pub stage:&'static str,pub io_kind:Option<io::ErrorKind>,
 pub raw_os_error:Option<i32>,pub message:String,
}
impl DiagnosticFailure {
 fn policy(code:&'static str,stage:&'static str,message:&str)->Self {
  Self{code,stage,io_kind:None,raw_os_error:None,message:message.chars().take(256).collect()}
 }
 fn io(stage:&'static str,error:&io::Error)->Self {
  Self{code:"io_error",stage,io_kind:Some(error.kind()),raw_os_error:error.raw_os_error(),
   message:error.to_string().chars().take(256).collect()}
 }
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct DiagnosticStatus {
 pub mode:DiagnosticMode,pub file_limit_bytes:u64,pub session_limit_bytes:u64,pub slot_limit:usize,
 pub session_reserved_bytes:u64,pub records_written:u64,pub files_created:usize,
 pub active_slot:Option<usize>,pub first_failure:Option<DiagnosticFailure>,
}
impl DiagnosticStatus {
 fn new(mode:DiagnosticMode,limits:Limits)->Self {
  Self{mode,file_limit_bytes:limits.file,session_limit_bytes:limits.session,slot_limit:SLOT_COUNT,
   session_reserved_bytes:0,records_written:0,files_created:0,active_slot:None,first_failure:None}
 }
}
#[derive(Clone,Copy)]struct Limits {file:u64,session:u64}
const LIMITS:Limits=Limits{file:FILE_BYTES,session:SESSION_BYTES};

// Only the fixed set of unused filenames can be claimed. Existing files are
// immutable inputs to accounting, including partial files left after a crash.
trait Slots {
 type Sink:Write;
 fn create_unused(&mut self)->Result<Option<(usize,Self::Sink)>,DiagnosticFailure>;
 fn close(&mut self) {}
}
struct Active<W>{bytes:u64,sink:W}
struct Session<S:Slots>{slots:S,active:Option<Active<S::Sink>>,limits:Limits,status:DiagnosticStatus}
impl<S:Slots> Session<S> {
 fn new(slots:S,limits:Limits)->Self {
  Self{slots,active:None,limits,status:DiagnosticStatus::new(DiagnosticMode::Ready,limits)}
 }
 fn halt(&mut self,failure:DiagnosticFailure) {
  if self.status.first_failure.is_none(){self.status.first_failure=Some(failure);}
  self.status.mode=DiagnosticMode::Halted;self.active.take();self.status.active_slot=None;self.slots.close();
 }
 fn close(&mut self) {
  // No persistent buffer exists. Every successful record was already flushed;
  // never retry failed IO during close or Drop. This is not fsync durability.
  self.active.take();self.status.active_slot=None;self.slots.close();
  if self.status.mode==DiagnosticMode::Ready{self.status.mode=DiagnosticMode::Closed;}
 }
 fn write_value(&mut self,value:&serde_json::Value) {
  if self.status.mode!=DiagnosticMode::Ready{return;}
  let required=match measure(value,self.limits.file){Ok(bytes)=>bytes,Err(error)=>{self.halt(error);return;}};
  if required>self.limits.session.saturating_sub(self.status.session_reserved_bytes) {
   self.halt(DiagnosticFailure::policy("session_budget","reserve","complete record exceeds remaining session allowance"));return;
  }
  if self.active.as_ref().is_some_and(|active|required>self.limits.file-active.bytes){self.active.take();self.status.active_slot=None;}
  if self.active.is_none() {
   match self.slots.create_unused() {
    Ok(Some((slot,sink)))=>{
     self.status.files_created+=1;self.status.active_slot=Some(slot);
     self.active=Some(Active{bytes:0,sink});
    }
    Ok(None)=>{self.halt(DiagnosticFailure::policy("slot_budget","reserve","all fixed slots are already owned; no overwrite or append"));return;}
    Err(error)=>{self.halt(error);return;}
   }
  }
  // Reserve the entire record before any write. Even an IO error with uncertain
  // completion can never authorize additional bytes or a following bad record.
  self.status.session_reserved_bytes+=required;
  let active=self.active.as_mut().unwrap();
  let (written,failure)=write_record(&mut active.sink,value,required);
  active.bytes+=written;
  if let Some(error)=failure{self.halt(error);return;}
  self.status.records_written+=1;
  if self.status.session_reserved_bytes==self.limits.session {
   self.halt(DiagnosticFailure::policy("session_budget","complete","session allowance consumed at a complete record boundary"));
  }
 }
}
impl<S:Slots> Drop for Session<S>{fn drop(&mut self){self.close();}}

struct Measure {bytes:u64,limit:u64,overflow:bool}
impl Write for Measure {
 fn write(&mut self,bytes:&[u8])->io::Result<usize> {
  match self.bytes.checked_add(bytes.len()as u64).filter(|n|*n<=self.limit) {
   Some(next)=>{self.bytes=next;Ok(bytes.len())}
   None=>{self.overflow=true;Err(io::Error::other("diagnostic record budget"))}
  }
 }
 fn flush(&mut self)->io::Result<()>{Ok(())}
}
fn measure(value:&serde_json::Value,limit:u64)->Result<u64,DiagnosticFailure> {
 let mut count=Measure{bytes:0,limit,overflow:false};
 let result=writeln!(&mut count,"{value}");
 if count.overflow{return Err(DiagnosticFailure::policy("record_budget","measure","complete UTF8 JSON plus LF exceeds one slot"));}
 result.map(|_|count.bytes).map_err(|error|DiagnosticFailure::io("measure",&error))
}

struct Tracked<'a,W:Write>{output:&'a mut W,remaining:u64,written:u64,failure:Option<DiagnosticFailure>}
impl<W:Write> Write for Tracked<'_,W> {
 fn write(&mut self,bytes:&[u8])->io::Result<usize> {
  if bytes.len()as u64>self.remaining {
   self.failure.get_or_insert_with(||DiagnosticFailure::policy("measurement_mismatch","write","serialization exceeded reserved complete-record bytes"));
   return Err(io::Error::other("diagnostic reservation exhausted"));
  }
  match self.output.write(bytes) {
   Ok(0) if !bytes.is_empty()=>{
    let error=io::Error::new(io::ErrorKind::WriteZero,"diagnostic writer accepted zero bytes");
    self.failure.get_or_insert_with(||DiagnosticFailure::io("write",&error));Err(error)
   }
   Ok(written) if written<=bytes.len()=>{self.written+=written as u64;self.remaining-=written as u64;Ok(written)}
   Ok(_)=>{
    self.failure.get_or_insert_with(||DiagnosticFailure::policy("invalid_write_count","write","writer violated Write byte-count contract"));
    Err(io::Error::other("invalid diagnostic writer count"))
   }
   // Preserve std write_all semantics: legal short writes and Interrupted are
   // retried by the existing buffered writer, not treated as terminal failures.
   Err(error) if error.kind()==io::ErrorKind::Interrupted=>Err(error),
   Err(error)=>{self.failure.get_or_insert_with(||DiagnosticFailure::io("write",&error));Err(error)}
  }
 }
 fn flush(&mut self)->io::Result<()> {
  self.output.flush().map_err(|error|{self.failure.get_or_insert_with(||DiagnosticFailure::io("flush",&error));error})
 }
}
fn write_record(output:&mut impl Write,value:&serde_json::Value,reserved:u64)->(u64,Option<DiagnosticFailure>) {
 let mut tracked=Tracked{output,remaining:reserved,written:0,failure:None};
 let mut buffered=BufWriter::with_capacity(LINE_BUFFER_BYTES,&mut tracked);
 let result=writeln!(&mut buffered,"{value}").and_then(|_|buffered.flush());
 let _=buffered.into_parts(); // no Drop retry after a partial error
 if tracked.failure.is_none() {
  if let Err(error)=result{tracked.failure=Some(DiagnosticFailure::io("format_or_flush",&error));}
  else if tracked.remaining!=0{tracked.failure=Some(DiagnosticFailure::policy("measurement_mismatch","complete","written bytes differ from reserved complete record"));}
 }
 (tracked.written,tracked.failure)
}

fn request(gate:Option<&OsStr>,target:Option<&OsStr>)->Result<Option<PathBuf>,DiagnosticFailure> {
 if gate!=Some(OsStr::new("1")){return Ok(None);}
 let target=target.ok_or_else(||DiagnosticFailure::policy("missing_target","config","explicit diagnostics requires FM_DIRECTORY_TIMING"))?;
 let target=Path::new(target);
 if !target.is_absolute() || target.components().any(|part|matches!(part,Component::ParentDir|Component::CurDir))
  || target.as_os_str().as_encoded_bytes().len()>8192 {
  return Err(DiagnosticFailure::policy("invalid_target","config","diagnostic target must be a bounded absolute path without dot components"));
 }
 #[cfg(windows)]
 if target.components().any(|part|matches!(part,Component::Prefix(prefix) if !matches!(prefix.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_)))) {
  return Err(DiagnosticFailure::policy("unsupported_target","config","diagnostic destination must be on a local drive"));
 }
 let mut name=target.file_name().ok_or_else(||DiagnosticFailure::policy("invalid_target","config","diagnostic target requires a filename"))?.to_os_string();
 name.push(".bounded-v1");
 Ok(Some(target.with_file_name(name)))
}
fn is_reparse(metadata:&fs::Metadata)->bool {
 if metadata.file_type().is_symlink(){return true;}
 #[cfg(windows)]{use std::os::windows::fs::MetadataExt;return metadata.file_attributes()&0x400!=0;}
 #[cfg(not(windows))]{false}
}
fn pin_directory(path:&Path)->Result<File,DiagnosticFailure> {
 let mut options=OpenOptions::new();options.read(true);
 #[cfg(windows)] {
  use std::os::windows::fs::OpenOptionsExt;
  // Directory handles, no-follow final component; deny deletion/rename while
  // held. Ancestors are pinned root-to-leaf before the child is created.
  options.share_mode(3).custom_flags(0x02000000|0x00200000);
 }
 let file=options.open(path).map_err(|error|DiagnosticFailure::io("pin_directory",&error))?;
 let metadata=file.metadata().map_err(|error|DiagnosticFailure::io("directory_metadata",&error))?;
 if !metadata.is_dir() || is_reparse(&metadata){return Err(DiagnosticFailure::policy("unsafe_directory","open","diagnostic directory/ancestor must be an ordinary directory"));}
 Ok(file)
}
struct FsSlots {directory:PathBuf,used:[bool;SLOT_COUNT],pins:Vec<File>}
impl FsSlots {
 fn open(directory:PathBuf)->Result<Self,DiagnosticFailure> {
  let parent=directory.parent().ok_or_else(||DiagnosticFailure::policy("invalid_target","open","diagnostic directory needs an existing parent"))?;
  let ancestors=parent.ancestors().take(MAX_ANCESTORS+1).collect::<Vec<_>>();
  if ancestors.len()>MAX_ANCESTORS{return Err(DiagnosticFailure::policy("path_budget","open","too many diagnostic ancestor components"));}
  let mut pins=Vec::new();
  for ancestor in ancestors.iter().rev(){pins.push(pin_directory(ancestor)?);}
  match fs::create_dir(&directory){Ok(())=>{},Err(error)if error.kind()==io::ErrorKind::AlreadyExists=>{},Err(error)=>return Err(DiagnosticFailure::io("create_directory",&error))}
  pins.push(pin_directory(&directory)?);
  let mut used=[false;SLOT_COUNT];
  for (position,entry) in fs::read_dir(&directory).map_err(|error|DiagnosticFailure::io("read_directory",&error))?.enumerate() {
   if position>=SLOT_COUNT{return Err(DiagnosticFailure::policy("existing_contents","open","diagnostic directory contains more than the fixed slot set"));}
   let entry=entry.map_err(|error|DiagnosticFailure::io("read_directory",&error))?;
   let index=SLOT_NAMES.iter().position(|name|entry.file_name()==OsStr::new(name))
    .ok_or_else(||DiagnosticFailure::policy("existing_contents","open","unexpected diagnostic directory entry; nothing is removed"))?;
   Self::check_existing(&entry.path())?;used[index]=true;
  }
  if used.iter().all(|used|*used){return Err(DiagnosticFailure::policy("slot_budget","open","all fixed diagnostic slots already exist; no old file is reopened"));}
  Ok(Self{directory,used,pins})
 }
 fn check_existing(path:&Path)->Result<(),DiagnosticFailure> {
  let metadata=fs::symlink_metadata(path).map_err(|error|DiagnosticFailure::io("existing_slot_metadata",&error))?;
  if !metadata.is_file() || is_reparse(&metadata){return Err(DiagnosticFailure::policy("unsafe_slot","open","existing slot is not an ordinary file"));}
  if metadata.len()>FILE_BYTES{return Err(DiagnosticFailure::policy("existing_slot_over_budget","open","existing slot exceeds the fixed allowance; no further file is created"));}
  Ok(())
 }
}
impl Slots for FsSlots {
 type Sink=File;
 fn create_unused(&mut self)->Result<Option<(usize,File)>,DiagnosticFailure> {
  for index in 0..SLOT_COUNT {
   if self.used[index]{continue;}
   let path=self.directory.join(SLOT_NAMES[index]);let mut options=OpenOptions::new();options.write(true).create_new(true);
   #[cfg(windows)]{use std::os::windows::fs::OpenOptionsExt;options.share_mode(1);}
   match options.open(&path) {
    Ok(file)=>{self.used[index]=true;return Ok(Some((index,file)));}
    // Another explicit diagnostic process may atomically win this same slot.
    Err(error)if error.kind()==io::ErrorKind::AlreadyExists=>{Self::check_existing(&path)?;self.used[index]=true;}
    Err(error)=>return Err(DiagnosticFailure::io("create_slot",&error)),
   }
  }
  Ok(None)
 }
 fn close(&mut self){self.pins.clear();}
}

enum Output {Disabled,Failed(DiagnosticFailure),Active(Mutex<Session<FsSlots>>)}
static OUT:OnceLock<Output>=OnceLock::new();
static FAILURE_REPORTED:OnceLock<()>=OnceLock::new();
fn write_failure_notice(output:&mut impl Write,error:&DiagnosticFailure)->io::Result<()> {
 // Do not expose the original error message, root, or configured destination.
 writeln!(output,"FilesMate directory diagnostics stopped: code={} stage={} io_kind={:?} raw_os_error={:?}",
  error.code,error.stage,error.io_kind,error.raw_os_error)
}
fn report_failure_once(error:&DiagnosticFailure) {
 FAILURE_REPORTED.get_or_init(||{let stderr=io::stderr();let mut locked=stderr.lock();
  let _=write_failure_notice(&mut locked,error);});
}
fn output()->&'static Output {
 OUT.get_or_init(||{
  let gate=crate::diagnostic_env("FM_DIRECTORY_DIAGNOSTICS");let target=crate::diagnostic_env("FM_DIRECTORY_TIMING");
  let configured=match request(gate.as_deref(),target.as_deref()) {
   Ok(None)=>Output::Disabled,
   Ok(Some(directory))=>match FsSlots::open(directory){Ok(slots)=>Output::Active(Mutex::new(Session::new(slots,LIMITS))),Err(error)=>Output::Failed(error)},
   Err(error)=>Output::Failed(error),
  };
  if let Output::Failed(error)=&configured{report_failure_once(error);}
  configured
 })
}
fn poisoned(session:&mut Session<FsSlots>) {
 session.halt(DiagnosticFailure::policy("mutex_poisoned","lock","diagnostic state poisoned; no further writes"));
 if let Some(error)=&session.status.first_failure{report_failure_once(error);}
}
pub fn enabled()->bool {
 match output(){Output::Active(lock)=>match lock.lock(){Ok(session)=>session.status.mode==DiagnosticMode::Ready,
  Err(error)=>{poisoned(&mut error.into_inner());false}},_=>false}
}
/// Queryable first failure; this never recursively logs and needs no stderr.
pub fn status()->DiagnosticStatus {
 match output(){Output::Disabled=>DiagnosticStatus::new(DiagnosticMode::Disabled,LIMITS),
  Output::Failed(error)=>{let mut status=DiagnosticStatus::new(DiagnosticMode::Halted,LIMITS);status.first_failure=Some(error.clone());status},
  Output::Active(lock)=>match lock.lock(){Ok(session)=>session.status.clone(),Err(error)=>{let mut session=error.into_inner();poisoned(&mut session);session.status.clone()}}}
}
pub fn shutdown() {
 if let Output::Active(lock)=output(){match lock.lock(){Ok(mut session)=>session.close(),Err(error)=>{let mut session=error.into_inner();poisoned(&mut session);}}}
}
pub fn emit(phase:&str,root:&Path,detail:serde_json::Value) {
 if let Output::Active(lock)=output(){match lock.lock(){Ok(mut session)=>{
  if session.status.mode!=DiagnosticMode::Ready{return;}
  // Preserve original ordering: timestamp and frame creation happen after lock.
  let value=serde_json::json!({"phase":phase,"root":root,"utc_us":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros(),"detail":detail});
  session.write_value(&value);
  if let Some(error)=&session.status.first_failure{report_failure_once(error);}
 },Err(error)=>{let mut session=error.into_inner();poisoned(&mut session);}}}
}
pub struct Span {phase:&'static str,root:std::path::PathBuf,start:Option<Instant>}
impl Span {pub fn new(phase:&'static str,root:&Path)->Self {Self{phase,root:if enabled(){root.into()}else{Default::default()},start:enabled().then(Instant::now)}}}
impl Drop for Span {fn drop(&mut self){if let Some(start)=self.start{emit(self.phase,&self.root,serde_json::json!({"duration_ms":start.elapsed().as_secs_f64()*1000.}));}}}

#[cfg(test)]#[path="directory_timing_budget_tests.rs"]mod tests;

/// Private output used only by the optional compact hot diagnostic worker.
/// Same finite file policy, but a disjoint directory and wholly separate Session:
/// never calls output(), locks OUT, or reports through the synchronous global sink.
/// Construct off the actor thread; move into its one writer, never share or join it.
pub struct CompactHotOutput { session:Session<FsSlots> }
impl CompactHotOutput {
 pub fn open_from_environment()->Result<Option<Self>,DiagnosticFailure>{
  if crate::diagnostic_env("FM_COMPACT_HOT_DIAGNOSTICS").as_deref()!=Some(OsStr::new("1")){return Ok(None)}
  let gate=crate::diagnostic_env("FM_DIRECTORY_DIAGNOSTICS");let target=crate::diagnostic_env("FM_DIRECTORY_TIMING");
  let Some(base)=request(gate.as_deref(),target.as_deref())?else{return Ok(None)};
  let mut name=base.file_name().ok_or_else(||DiagnosticFailure::policy("invalid_target","config","diagnostic target requires a filename"))?.to_os_string();name.push(".compact-hot-v1");
  let directory=base.with_file_name(name);
  Ok(Some(Self{session:Session::new(FsSlots::open(directory)?,LIMITS)}))
 }
 pub fn write(&mut self,detail:serde_json::Value){
  self.session.write_value(&serde_json::json!({"phase":"compact_hot","root":"","utc_us":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros(),"detail":detail}));
 }
 pub fn ready(&self)->bool{self.session.status.mode==DiagnosticMode::Ready}
}
#[cfg(test)]mod compact_hot_output_tests{
 use super::*;
 struct Owned<W:Write>{sink:Option<W>}
 impl<W:Write> Slots for Owned<W>{type Sink=W;fn create_unused(&mut self)->Result<Option<(usize,W)>,DiagnosticFailure>{Ok(self.sink.take().map(|w|(0,w)))}}
 struct Blocked{entered:std::sync::mpsc::SyncSender<()>,release:std::sync::mpsc::Receiver<()>}
 impl Write for Blocked{fn write(&mut self,b:&[u8])->io::Result<usize>{let _=self.entered.try_send(());self.release.recv().map_err(|_|io::Error::other("test release"))?;Ok(b.len())}fn flush(&mut self)->io::Result<()>{Ok(())}}
 #[test]fn blocked_private_session_does_not_serialize_business_session(){
  let(entered,waiting)=std::sync::mpsc::sync_channel(1);let(release,blocked)=std::sync::mpsc::sync_channel(1);
  let worker=std::thread::spawn(move||{let mut private=Session::new(Owned{sink:Some(Blocked{entered,release:blocked})},LIMITS);private.write_value(&serde_json::json!({"read_id":1}));assert_eq!(private.status.records_written,1);});
  waiting.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
  let mut business=Session::new(Owned{sink:Some(Vec::<u8>::new())},LIMITS);business.write_value(&serde_json::json!({"business":1}));assert_eq!(business.status.records_written,1);
  release.send(()).unwrap();worker.join().unwrap();
 }
}

/// Explicit path-free GUI interaction diagnostics, written only by its worker.
/// Does not activate the legacy root/path-emitting diagnostic stream.
pub struct InteractionOutput{session:Session<FsSlots>}
impl InteractionOutput{
 pub fn open_from_environment()->Result<Option<Self>,DiagnosticFailure>{
  let gate=crate::diagnostic_env("FM_INTERACTION_DIAGNOSTICS");let target=crate::diagnostic_env("FM_INTERACTION_TIMING");
  let Some(base)=request(gate.as_deref(),target.as_deref())?else{return Ok(None)};
  let mut name=base.file_name().unwrap().to_os_string();name.push(".interaction-v1");
  Ok(Some(Self{session:Session::new(FsSlots::open(base.with_file_name(name))?,Limits{file:1024*1024,session:2*1024*1024})}))
 }
 pub fn write(&mut self,value:serde_json::Value){self.session.write_value(&value)}
 pub fn ready(&self)->bool{self.session.status.mode==DiagnosticMode::Ready}
}

/// Disjoint bounded path-free pipeline sink; writer-thread only.
pub struct PipelineOutput{session:Session<FsSlots>}
impl PipelineOutput{
 pub fn open_from_environment()->Result<Option<Self>,DiagnosticFailure>{
  let gate=crate::diagnostic_env("FM_PIPELINE_DIAGNOSTICS");let target=crate::diagnostic_env("FM_PIPELINE_TIMING");
  let Some(base)=request(gate.as_deref(),target.as_deref())?else{return Ok(None)};
  let mut name=base.file_name().unwrap().to_os_string();name.push(".pipeline-v1");
  Ok(Some(Self{session:Session::new(FsSlots::open(base.with_file_name(name))?,Limits{file:1024*1024,session:2*1024*1024})}))
 }
 pub fn write(&mut self,value:serde_json::Value){self.session.write_value(&value)}
 pub fn ready(&self)->bool{self.session.status.mode==DiagnosticMode::Ready}
}
