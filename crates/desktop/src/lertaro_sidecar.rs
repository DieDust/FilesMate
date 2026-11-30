//! Ordinary, explicit QA source lifetime. No service/UAC/volume/index commands.
use std::{path::Path,io::{BufRead,BufReader,Read},process::{Child,Command,Stdio},sync::mpsc::{self,Receiver},thread::{self,JoinHandle},time::{Duration,Instant}};
#[cfg(feature="lertaro-qa")]
#[derive(Clone)]pub struct Config {pub dotnet:PathBuf,pub host_dll:PathBuf,pub snapshot:PathBuf,pub endpoint:String,pub snapshot_sha256:String}
#[cfg(feature="lertaro-qa")]
impl Config {pub fn validate(&self)->Result<(), &'static str>{
if !self.dotnet.is_absolute()||!self.host_dll.is_absolute()||!self.snapshot.is_absolute(){return Err("absolute_paths_required")}
if !self.dotnet.is_file()||!self.host_dll.is_file()||!self.snapshot.is_file(){return Err("artifact_missing")}
if !valid_endpoint(&self.endpoint)||self.snapshot_sha256.len()!=64||!self.snapshot_sha256.bytes().all(|b|b.is_ascii_hexdigit()){return Err("binding_invalid")}Ok(())}}
#[cfg(feature="lertaro-qa")]
use std::path::PathBuf;
fn valid_endpoint(s:&str)->bool{
 let normal=s.strip_prefix("FilesMate-Lertaro-");
 #[cfg(feature="lertaro-qa")]
 let normal=s.strip_prefix("FilesMate-Lertaro-QA-").or(normal);
 normal.is_some_and(|v|v.len()==32&&v.bytes().all(|b|b.is_ascii_hexdigit()))
}
#[derive(Clone,Debug,PartialEq,Eq)]pub enum State{Running,ClosingPending,Closed(Option<i32>)}
#[must_use="Retain until poll reports actual Closed; page closure must not drop the source"]
pub struct Sidecar{input:std::sync::Arc<std::sync::Mutex<Option<std::process::ChildStdin>>>,child:Child,lines:Receiver<Result<String,&'static str>>,reader:Option<JoinHandle<()>>,state:State}
impl Sidecar{
#[cfg(feature="lertaro-qa")]
pub fn spawn(c:&Config)->Result<Self,&'static str>{c.validate()?;let mut command=Command::new(&c.dotnet);command.arg(&c.host_dll).arg("--snapshot-host").arg(&c.snapshot).arg(&c.endpoint).arg(std::process::id().to_string()).arg(&c.snapshot_sha256);Self::spawn_command(command)}
/// host_exe must come from the trusted application installation, NEVER SourceRecord.
pub fn spawn_record(host_exe:&Path,record:&Path,endpoint:&str)->Result<Self,&'static str>{
if !host_exe.is_absolute()||!record.is_absolute()||!host_exe.is_file()||!record.is_file(){return Err("record_or_host_missing")}
if !valid_endpoint(endpoint){return Err("binding_invalid")}
let mut command=Command::new(host_exe);command.arg("--source-record-host").arg(record).arg(endpoint).arg(std::process::id().to_string());Self::spawn_command(command)}
pub fn spawn_commit(host_exe:&Path,record:&Path,endpoint:&str)->Result<Self,&'static str>{
if !host_exe.is_absolute()||!record.is_absolute()||!host_exe.is_file()||!record.is_file(){return Err("record_or_host_missing")}
if !valid_endpoint(endpoint)||record.file_name().and_then(|x|x.to_str())!=Some("current.source.json"){return Err("commit_binding_invalid")}
let mut command=Command::new(host_exe);command.arg("--source-commit-host").arg(record).arg(endpoint).arg(std::process::id().to_string());Self::spawn_command(command)}
pub fn spawn_compound(host:&Path,seed:&Path,head:&Path,endpoint:&str,counts:bool)->Result<Self,&'static str>{
 if ![host,seed,head].iter().all(|p|p.is_absolute()&&p.is_file())||!valid_endpoint(endpoint)||seed.file_name().and_then(|n|n.to_str())!=Some("current.source.json")||head.file_name().and_then(|n|n.to_str())!=Some("current.compound.source.json"){return Err("compound_binding_invalid")}
 let mut command=Command::new(host);command.arg("--source-compound-host").arg(seed).arg(head).arg(endpoint).arg(std::process::id().to_string()).arg(if counts{"counts:authorized"}else{"counts:none"});Self::spawn_command(command)
 }
 fn spawn_command(mut command:Command)->Result<Self,&'static str>{command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
#[cfg(test)]if let Some(path)=TEST_STDERR.get(){let file=std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|_|"test_stderr_create_failed")?;command.stderr(Stdio::from(file));}
#[cfg(windows)]{use std::os::windows::process::CommandExt;command.creation_flags(0x08000000);}
let mut child=command.spawn().map_err(|_|"sidecar_spawn_failed")?;let stdout=child.stdout.take().expect("piped stdout");let(tx,rx)=mpsc::sync_channel(4);
let reader=thread::spawn(move||{let mut input=BufReader::new(stdout);let mut total=0usize;loop{let mut line=Vec::new();let read=(&mut input).take(8193).read_until(b'\n',&mut line);match read{Ok(0)=>break,Ok(n)=>{total+=n;if n>8192||total>65536{let _=tx.try_send(Err("sidecar_output_limit"));break;}let value=String::from_utf8(line).map_err(|_|"sidecar_output_encoding");let failed=value.is_err();let _=tx.try_send(value);if failed{break}},Err(_)=>{let _=tx.try_send(Err("sidecar_output_read"));break;}}}});
let input=std::sync::Arc::new(std::sync::Mutex::new(child.stdin.take()));Ok(Self{input,child,lines:rx,reader:Some(reader),state:State::Running})}
pub(super) fn stop_ticket(&self)->std::sync::Weak<std::sync::Mutex<Option<std::process::ChildStdin>>>{std::sync::Arc::downgrade(&self.input)}
pub fn pid(&self)->u32{self.child.id()}
pub fn state(&self)->&State{&self.state}
/// Caller must verify ready JSON's pid==pid(), endpoint, snapshot hash and snapshot_only,
/// then perform a fresh pipe-server-PID + Status handshake before configuring any UI route.
/// On any failure retain this object, begin_stop(), and poll to Closed; never fallback to old scan.
pub fn ready_line(&mut self,timeout:Duration)->Result<String,&'static str>{self.lines.recv_timeout(timeout).map_err(|_|"sidecar_ready_timeout")?}
pub fn begin_stop(&mut self){if matches!(self.state,State::Closed(_)|State::ClosingPending){return}self.state=State::ClosingPending;if let Ok(mut v)=self.input.lock(){v.take();}}
pub fn poll(&mut self)->Result<State,&'static str>{if let Some(status)=self.child.try_wait().map_err(|_|"sidecar_exit_check")?{if self.reader.as_ref().map_or(true,|t|t.is_finished()){if let Some(t)=self.reader.take(){let _=t.join();}self.state=State::Closed(status.code());}else{self.state=State::ClosingPending;}}Ok(self.state.clone())}
pub fn stop_for(&mut self,budget:Duration)->Result<State,&'static str>{self.begin_stop();let started=Instant::now();loop{let state=self.poll()?;if matches!(state,State::Closed(_))||started.elapsed()>=budget{return Ok(state)}thread::sleep(Duration::from_millis(10));}}
}
impl Drop for Sidecar{fn drop(&mut self){self.begin_stop();/* best effort only; caller must retain and observe actual Closed */}}
#[cfg(test)]mod tests{use super::*;#[test]fn endpoint_is_explicit(){assert!(valid_endpoint("FilesMate-Lertaro-0123456789abcdef0123456789abcdef"));assert_eq!(valid_endpoint("FilesMate-Lertaro-QA-0123456789abcdef0123456789abcdef"),cfg!(feature="lertaro-qa"));assert!(!valid_endpoint("LertaroPipe"));assert!(!valid_endpoint("FilesMate-Lertaro-QA-../x"));}#[cfg(feature="lertaro-qa")]#[test]fn relative_artifacts_rejected_without_spawn(){let c=Config{dotnet:"dotnet".into(),host_dll:"h.dll".into(),snapshot:"x".into(),endpoint:"x".into(),snapshot_sha256:"0".into()};assert_eq!(c.validate(),Err("absolute_paths_required"));}}

#[cfg(test)]pub(crate) static TEST_STDERR:std::sync::OnceLock<std::path::PathBuf>=std::sync::OnceLock::new();
