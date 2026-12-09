//! Profile-bound activation and bounded directory requests, before writable startup.
//! Kernel pipe ownership disappears on process death; no endpoint/lock file is removed.
use crate::profile_paths::Plan;
use sha2::{Digest, Sha256};
use std::{ffi::c_void, fs, io, os::windows::fs::MetadataExt,
    path::{Path, PathBuf}, ptr, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}, mpsc},
    thread, time::{Duration, Instant}};

#[path="activation_reply.rs"]
pub mod activation_reply;
#[path="profile_channel.rs"]
pub mod profile_channel;
use activation_reply::Reply;

type H = *mut c_void;
const INVALID: H = -1isize as H;
const BUDGET: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_millis(10);
const MAGIC: &[u8; 8] = b"FM-ACT01";
const OPEN_MAGIC: &[u8; 8] = b"FM-OPN02";
const THIS_PC_MAGIC: &[u8; 8] = b"FM-HOM01";
const RECYCLE_MAGIC: &[u8; 8] = b"FM-BIN01";
#[repr(C)]
struct Attributes { length: u32, descriptor: H, inherit: i32 }
#[link(name="kernel32")]
unsafe extern "system" {
    fn CloseHandle(h: H) -> i32;
    fn WaitForSingleObject(handle:H,milliseconds:u32)->u32;
    fn GetCurrentProcess() -> H;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> H;
    fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    fn QueryFullProcessImageNameW(process: H, flags: u32, name: *mut u16, len: *mut u32) -> i32;
    fn LocalFree(h: H) -> H;
    fn CreateNamedPipeW(name: *const u16, access: u32, mode: u32, instances: u32,
        output: u32, input: u32, timeout: u32, attributes: *const Attributes) -> H;
    fn ConnectNamedPipe(pipe: H, overlapped: H) -> i32;
    fn DisconnectNamedPipe(pipe: H) -> i32;
    fn GetNamedPipeServerProcessId(pipe: H, pid: *mut u32) -> i32;
    fn GetNamedPipeClientProcessId(pipe: H, pid: *mut u32) -> i32;
    fn SetNamedPipeHandleState(pipe: H, mode: *const u32, max: *const u32, timeout: *const u32) -> i32;
    fn CreateFileW(name: *const u16, access: u32, share: u32, security: H, disposition: u32, flags: u32, template: H) -> H;
    fn ReadFile(file: H, buffer: *mut u8, length: u32, read: *mut u32, overlapped: H) -> i32;
    fn WriteFile(file: H, buffer: *const u8, length: u32, written: *mut u32, overlapped: H) -> i32;
}
#[link(name="advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: H, access: u32, token: *mut H) -> i32;
    fn GetTokenInformation(token: H, class: u32, buffer: H, length: u32, needed: *mut u32) -> i32;
    fn ConvertSidToStringSidW(sid: H, text: *mut *mut u16) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(text: *const u16, revision: u32, out: *mut H, size: *mut u32) -> i32;
}
#[link(name="user32")]
unsafe extern "system" { fn AllowSetForegroundWindow(pid: u32) -> i32; }
struct Handle(H);
// Each pipe belongs to one background thread; none is borrowed concurrently.
unsafe impl Send for Handle {}
impl Drop for Handle { fn drop(&mut self) { unsafe { CloseHandle(self.0); } } }
struct Local(H);
impl Drop for Local { fn drop(&mut self) { unsafe { LocalFree(self.0); } } }
fn bad(text: &str) -> io::Error { io::Error::other(text) }
fn wide(text: &str) -> Vec<u16> { text.encode_utf16().chain(Some(0)).collect() }
fn sid(process: H) -> io::Result<String> {
    let mut token = ptr::null_mut();
    if unsafe { OpenProcessToken(process, 8, &mut token) } == 0 { return Err(io::Error::last_os_error()); }
    let token = Handle(token);
    let mut n = 0;
    unsafe { GetTokenInformation(token.0, 1, ptr::null_mut(), 0, &mut n); }
    if n == 0 || n > 65536 { return Err(bad("Invalid activation token size")); }
    let mut data = vec![0usize; (n as usize).div_ceil(std::mem::size_of::<usize>())];
    if unsafe { GetTokenInformation(token.0, 1, data.as_mut_ptr().cast(), n, &mut n) } == 0 { return Err(io::Error::last_os_error()); }
    let mut text = ptr::null_mut();
    let user = unsafe { *(data.as_ptr().cast::<H>()) };
    if unsafe { ConvertSidToStringSidW(user, &mut text) } == 0 { return Err(io::Error::last_os_error()); }
    let _text = Local(text.cast());
    let mut len = 0;
    while len < 256 && unsafe { *text.add(len) } != 0 { len += 1; }
    if len == 256 { return Err(bad("Activation SID exceeds budget")); }
    String::from_utf16(unsafe { std::slice::from_raw_parts(text, len) }).map_err(io::Error::other)
}
fn session(pid: u32) -> io::Result<u32> {
    let mut value = 0;
    if unsafe { ProcessIdToSessionId(pid, &mut value) } == 0 { return Err(io::Error::last_os_error()); }
    Ok(value)
}
// WAIT_TIMEOUT is the only nonsignaled result which permits authentication.
// Unknown/failed waits never become retry permission or authenticated success.
fn process_exited(wait:u32)->io::Result<bool>{
    match wait{0=>Ok(true),258=>Ok(false),u32::MAX=>Err(io::Error::last_os_error()),_=>Err(bad("Unexpected activation process wait result"))}
}
struct Peer { sid: String, session: u32, image: fm_contracts::FileId }
impl Peer {
    fn current() -> io::Result<Self> {
        Ok(Self { sid: sid(unsafe { GetCurrentProcess() })?, session: session(std::process::id())?,
            image: fm_platform_windows::locate(&std::env::current_exe()?)?.id })
    }
    fn verify(&self, pid: u32) -> io::Result<()> {
        let process = unsafe { OpenProcess(0x1000, 0, pid) };
        if process.is_null() { return Err(io::Error::last_os_error()); }
        let process = Handle(process);
        self.verify_process(&process,pid)
    }
    // Keep this process object pinned: a retired PID cannot be recycled between
    // authentication and the liveness decision. No activation bytes sent yet.
    fn verify_activation(&self,pid:u32)->io::Result<bool>{
        let process=unsafe{OpenProcess(0x1000|0x00100000,0,pid)};
        if process.is_null(){return Err(io::Error::last_os_error())}
        let process=Handle(process);
        if process_exited(unsafe{WaitForSingleObject(process.0,0)})?{return Ok(false)}
        match self.verify_process(&process,pid){
            Ok(())=>Ok(true),
            Err(error)=>match process_exited(unsafe{WaitForSingleObject(process.0,0)}){
                Ok(true)=>Ok(false),Ok(false)=>Err(error),Err(liveness)=>Err(liveness),
            },
        }
    }
    fn verify_process(&self,process:&Handle,pid:u32)->io::Result<()>{
        if sid(process.0)? != self.sid || session(pid)? != self.session { return Err(bad("Activation peer belongs to another user/session")); }
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        if unsafe { QueryFullProcessImageNameW(process.0, 0, path.as_mut_ptr(), &mut len) } == 0 { return Err(io::Error::last_os_error()); }
        use std::os::windows::ffi::OsStringExt;
        let path = PathBuf::from(std::ffi::OsString::from_wide(&path[..len as usize]));
        let actual=fm_platform_windows::locate(&path)?.id;
        if actual != self.image {
            let expected_hash=digest_hex(&digest(format!("{:?}",self.image).as_bytes()));
            let actual_hash=digest_hex(&digest(format!("{actual:?}").as_bytes()));
            return Err(bad(&format!("Activation peer is not this executable identity (PID {pid}; expected-id {}; peer-id {}). 另一个程序文件身份正在使用相同配置；未转发打开请求、未接管或删除数据。请正常退出其他 FilesMate 副本后重试。",&expected_hash[..16],&actual_hash[..16])));
        }
        Ok(())
    }
}
// Resolve short-name/case aliases without creating a profile. Existing ancestors
// must remain ordinary directories. Admission is repeated by the caller after mkdir.
fn path_key(path: &Path) -> io::Result<String> {
    if !path.is_absolute() || path.components().any(|c|matches!(c, std::path::Component::ParentDir)) { return Err(bad("Invalid activation profile path")); }
    let mut suffix = Vec::new();
    let mut cursor = path;
    loop {
        match fs::symlink_metadata(cursor) {
            Ok(meta) => {
                if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 { return Err(bad("Activation profile has a link or non-directory ancestor")); }
                break;
            }
            Err(e) if e.kind()==io::ErrorKind::NotFound => {
                suffix.push(cursor.file_name().ok_or_else(||bad("Missing profile ancestor"))?.to_owned());
                cursor=cursor.parent().ok_or_else(||bad("Missing profile parent"))?;
            }
            Err(e) => return Err(e),
        }
    }
    for ancestor in cursor.ancestors() {
        if fs::symlink_metadata(ancestor)?.file_attributes() & 0x400 != 0 { return Err(bad("Activation profile contains a reparse ancestor")); }
    }
    let mut canonical=fs::canonicalize(cursor)?;
    for name in suffix.into_iter().rev() {canonical.push(name);}
    let text=canonical.to_str().ok_or_else(||bad("Profile path cannot be represented losslessly"))?;
    Ok(text.trim_end_matches('\\').to_owned())
}
fn digest(bytes: &[u8]) -> [u8;32] { Sha256::digest(bytes).into() }
struct Identity { names: Vec<Vec<u16>>, digest: [u8;32] }
impl Identity {
    fn new(plan: &Plan, peer: &Peer) -> io::Result<Self> {
        Self::in_namespace(plan, peer, "Activate")
    }
    fn in_namespace(plan: &Plan, peer: &Peer, namespace: &str) -> io::Result<Self> {
        let data=path_key(&plan.data_directory)?;
        let settings=path_key(&plan.settings_directory)?;
        let fingerprint=digest(format!("FilesMate activation v1\0{data}\0{settings}").as_bytes());
        let mut names=vec![data,settings].into_iter().map(|p| {
            // Fold reservation names for simultaneous case aliases, but retain
            // the canonical spelling in the handshake. Distinct case-sensitive
            // directories can collide conservatively, never activate each other.
            let key=digest_hex(&digest(p.to_lowercase().as_bytes()));
            wide(&format!("\\\\.\\pipe\\FilesMate.{namespace}.{}.{}.{}",peer.sid,peer.session,key))
        }).collect::<Vec<_>>();
        names.sort(); names.dedup();
        Ok(Self{names,digest:fingerprint})
    }
}
fn digest_hex(bytes: &[u8]) -> String {bytes.iter().map(|b|format!("{b:02x}")).collect()}
fn descriptor(user: &str) -> io::Result<Local> {
    let text=wide(&format!("D:P(A;;GA;;;SY)(A;;GA;;;{user})"));
    let mut out=ptr::null_mut();
    if unsafe {ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(),1,&mut out,ptr::null_mut())}==0 {return Err(io::Error::last_os_error());}
    Ok(Local(out))
}
fn reserve(name: &[u16], security: &Local) -> io::Result<Handle> {
    let attrs=Attributes{length:std::mem::size_of::<Attributes>() as u32,descriptor:security.0,inherit:0};
    // FIRST_PIPE_INSTANCE + DUPLEX; message boundaries, NOWAIT, reject remote.
    let h=unsafe {CreateNamedPipeW(name.as_ptr(),3|0x80000,4|2|1|8,1,65536,65536,0,&attrs)};
    if h==INVALID {Err(io::Error::last_os_error())} else {Ok(Handle(h))}
}
fn write(pipe: H, bytes: &[u8]) -> io::Result<()> {
    let mut n=0;
    if unsafe {WriteFile(pipe,bytes.as_ptr(),bytes.len() as u32,&mut n,ptr::null_mut())}==0 {return Err(io::Error::last_os_error());}
    // A message-mode PIPE_NOWAIT write can succeed with zero bytes when
    // the previous frame still occupies the outbound buffer.
    if n == 0 && !bytes.is_empty() { return Err(io::ErrorKind::WouldBlock.into()); }
    if n as usize!=bytes.len() {return Err(bad("Incomplete activation message"));}
    Ok(())
}
fn read(pipe: H, bytes: &mut [u8]) -> io::Result<Option<usize>> {
    let mut n=0;
    if unsafe {ReadFile(pipe,bytes.as_mut_ptr(),bytes.len() as u32,&mut n,ptr::null_mut())}==0 {
        let e=io::Error::last_os_error();
        if e.raw_os_error()==Some(232) {return Ok(None);}
        return Err(e);
    }
    Ok(Some(n as usize))
}
pub enum Launch { Primary(Primary), Activated }
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    Activate,
    Path(PathBuf),
    ThisPc,
    RecycleBin,
}
pub struct Activation { reply: mpsc::SyncSender<Reply>, deadline: Instant, pub target: Target }
impl Activation {
    pub fn expired(&self) -> bool {Instant::now()>=self.deadline}
    /// Confirm only after the UI accepted restoration of an owned live window.
    pub fn complete(self, restored: bool) {self.complete_reason(if restored {Reply::Accepted}else{Reply::Unknown});}
    pub fn complete_reason(self, result: Reply) {let result=if self.expired(){Reply::Expired}else{result};let _=self.reply.try_send(result);}
}
pub struct Primary {
    requests: Mutex<mpsc::Receiver<Activation>>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Primary {
    pub fn take_request(&self) -> Option<Activation> {self.requests.lock().ok()?.try_recv().ok()}
}
impl Drop for Primary {
    fn drop(&mut self) {self.stop.store(true,Ordering::Release);if let Some(t)=self.thread.take(){let _=t.join();}}
}
/// Reserve the profile, optionally allowing another instance to restore its window.
pub fn coordinate(plan: &Plan, activation_only: bool) -> io::Result<Launch> {
    coordinate_request(plan, activation_only, &Target::Activate)
}
/// Directory and This PC requests share the authenticated profile reservation.
/// After a write is attempted, an uncertain ACK is never retried as a second navigation.
pub fn coordinate_target(plan: &Plan, target: &Target) -> io::Result<Launch> {
    if let Target::Path(path) = target { validate_open(path)?; }
    coordinate_request(plan, true, target)
}
pub fn coordinate_open(plan:&Plan,open:Option<&Path>)->io::Result<Launch>{
    coordinate_target(plan, &open.map_or(Target::Activate, |path| Target::Path(path.to_owned())))
}
fn validate_open(path:&Path)->io::Result<&str>{
    use std::path::{Component,Prefix};
    let text=path.to_str().ok_or_else(||bad("Directory path is not lossless Unicode"))?;
    if !path.is_absolute()||text.is_empty()||text.len()>16384||text.contains(['\0','\r','\n','"'])||path.components().any(|c|match c{
        Component::ParentDir|Component::CurDir=>true,
        Component::Prefix(p)=>!matches!(p.kind(),Prefix::Disk(_)|Prefix::UNC(_,_)|Prefix::VerbatimDisk(_)|Prefix::VerbatimUNC(_,_)),
        _=>false,
    }){return Err(bad("Only an absolute physical directory path can be forwarded"));}
    Ok(text)
}
fn coordinate_request(plan:&Plan,activation_only:bool,target:&Target)->io::Result<Launch>{
    let peer=Peer::current()?;
    let identity=Identity::new(plan,&peer)?;
    let security=descriptor(&peer.sid)?;
    let end=Instant::now()+BUDGET;
    loop {
        let mut pipes=Vec::new();
        let mut busy=None;
        for name in &identity.names {
            match reserve(name,&security) {
                Ok(pipe)=>pipes.push(pipe),
                Err(e) if matches!(e.raw_os_error(),Some(5|231))=>{busy=Some(name);break;}
                Err(e)=>return Err(e),
            }
        }
        if let Some(name)=busy {
            drop(pipes); // Never hold one reservation while waiting for another.
            if !activation_only {return Err(bad("此配置已在运行；重复启动暂不转发 --open，请在现有窗口打开位置。"));}
            if activate(name,&identity.digest,&peer,end,target)? {return Ok(Launch::Activated);}
        } else {
            let (send,receive)=mpsc::sync_channel(2);
            let stop=Arc::new(AtomicBool::new(false));
            let signal=stop.clone();
            let thread=thread::Builder::new().name("profile-activation".into()).spawn(move||serve(pipes,identity.digest,peer,send,signal))?;
            return Ok(Launch::Primary(Primary{requests:Mutex::new(receive),stop,thread:Some(thread)}));
        }
        if Instant::now()>=end {return Err(bad("已有配置实例未在 10 秒内就绪或正在退出；配置未被接管，请稍后重试。"));}
        thread::sleep(TICK);
    }
}
fn activate(name: &[u16], identity: &[u8;32], peer: &Peer, end: Instant,target:&Target) -> io::Result<bool> {
    // IDENTIFICATION only: even a forged server cannot impersonate this client.
    let h=unsafe {CreateFileW(name.as_ptr(),0xc0000000,0,ptr::null_mut(),3,0x110000,ptr::null_mut())};
    if h==INVALID {
        let e=io::Error::last_os_error();
        return if matches!(e.raw_os_error(),Some(2|231)) {Ok(false)} else {Err(e)};
    }
    let pipe=Handle(h);
    let mut pid=0;
    if unsafe {GetNamedPipeServerProcessId(pipe.0,&mut pid)}==0 {return Err(io::Error::last_os_error());}
    if !peer.verify_activation(pid)? {return Ok(false)}
    let mode=2|1;
    if unsafe {SetNamedPipeHandleState(pipe.0,&mode,ptr::null(),ptr::null())}==0 {return Err(io::Error::last_os_error());}
    // A user-launched secondary can grant the authenticated primary foreground permission.
    // Foreground policy can still refuse; successful IPC is not proof of native focus.
    unsafe {AllowSetForegroundWindow(pid);}
    let magic = match target {
        Target::Activate => MAGIC,
        Target::Path(_) => OPEN_MAGIC,
        Target::ThisPc => THIS_PC_MAGIC,
        Target::RecycleBin => RECYCLE_MAGIC,
    };
    let mut request = Vec::from(magic.as_slice());
    request.extend_from_slice(identity);
    if let Target::Path(path) = target {
        let text = validate_open(path)?;
        request.extend_from_slice(&(text.len() as u32).to_le_bytes());
        request.extend_from_slice(text.as_bytes());
    }
    let activate_only = matches!(target, Target::Activate);
    #[cfg(test)]
    tests::client_gate("before-write");
    let sent=write(pipe.0,&request);
    #[cfg(test)]
    if let Err(error)=&sent {tests::client_io_failure("write",error);}
    // A verified primary can finish exiting after connect/verification. Retry
    // coordination, not the write on this stale handle. Only activation is
    // idempotent; this must not be reused for a future navigation protocol.
    // ERROR_NO_DATA is terminal for WriteFile, but ReadFile uses it for NOWAIT.
    match sent {
        Ok(())=>{},
        Err(e) if activate_only&&matches!(e.raw_os_error(),Some(109|232|233))=>return Ok(false),
        Err(e)=>return Err(e),
    }
    #[cfg(test)]
    tests::client_gate("after-write");
    loop {
        let mut response=[0;1];
        let received=read(pipe.0,&mut response);
        #[cfg(test)]
        if let Err(error)=&received {tests::client_io_failure("read",error);}
        match received {
            Ok(Some(1)) if response[0]==1=>return Ok(true),
            Ok(Some(n))=>return Err(bad(Reply::decode(if n==1 {response[0]}else{0}).message())),
            Ok(None)=>{},
            // No positive ACK was read. Re-enter the same budgeted reservation
            // loop; a replacement owner must pass the complete peer check again.
            Err(e) if activate_only&&matches!(e.raw_os_error(),Some(109|233))=>return Ok(false),
            Err(e)=>return Err(e),
        }
        if Instant::now()>=end {return Err(bad("等待已有实例确认激活超时；未打开第二个配置写入者。"));}
        thread::sleep(TICK);
    }
}
// Diagnose only after a recognized, structurally valid protocol envelope.
// Successful requests retain the original identity and validate_open checks.
fn classify_request(message:&[u8],identity:&[u8;32])->Result<Target,Reply>{
 if message.len()<40{return Err(Reply::InvalidRequest);}
 let legacy=&message[..8]==MAGIC;
 let open=&message[..8]==OPEN_MAGIC;
 let this_pc=&message[..8]==THIS_PC_MAGIC;
 let recycle=&message[..8]==RECYCLE_MAGIC;
 if !legacy&&!open&&!this_pc&&!recycle{return Err(Reply::InvalidRequest);}
 if (legacy || this_pc || recycle) && message.len()!=40{return Err(Reply::InvalidRequest);}
 if open {
  if message.len()<44{return Err(Reply::InvalidRequest);}
  let n=u32::from_le_bytes(message[40..44].try_into().map_err(|_|Reply::InvalidRequest)?) as usize;
  if n==0||n>16384||message.len()!=44+n{return Err(Reply::InvalidRequest);}
 }
 // Never inspect/decode a foreign profile's path. Authorization remains downstream.
 if message[8..40]!=*identity{return Err(Reply::ProfileMismatch);}
 if legacy{return Ok(Target::Activate);}
 if this_pc{return Ok(Target::ThisPc);}
 if recycle{return Ok(Target::RecycleBin);}
 let text=std::str::from_utf8(&message[44..]).map_err(|_|Reply::InvalidRequest)?;
 let path=PathBuf::from(text);validate_open(&path).map_err(|_|Reply::InvalidRequest)?;Ok(Target::Path(path))
}
#[cfg(test)]
fn decode_request(message:&[u8],identity:&[u8;32])->Option<Target>{
 classify_request(message,identity).ok()
}
struct Connection {deadline:Instant, reply:Option<mpsc::Receiver<Reply>>, sent:bool}
fn serve(pipes:Vec<Handle>, identity:[u8;32], peer:Peer, requests:mpsc::SyncSender<Activation>, stop:Arc<AtomicBool>) {
    let mut clients:Vec<Option<Connection>>=(0..pipes.len()).map(|_|None).collect();
    while !stop.load(Ordering::Acquire) {
        for (i,pipe) in pipes.iter().enumerate() {
            if clients[i].is_none() {
                #[cfg(test)]
                tests::before_accept(pipe.0,i,&stop);
                // PIPE_NOWAIT nonzero means available for a new connection,
                // not an authenticated peer. Only PIPE_CONNECTED admits one.
                if unsafe {ConnectNamedPipe(pipe.0,ptr::null_mut())}!=0 {continue;}
                match io::Error::last_os_error().raw_os_error() {
                    Some(535)=>{}, // ERROR_PIPE_CONNECTED: now query the peer PID.
                    Some(536)=>continue, // ERROR_PIPE_LISTENING: preserve listener.
                    Some(232)=>{ // Client closed before accept; reset its old connection.
                        unsafe {DisconnectNamedPipe(pipe.0);}continue;
                    }
                    _=>{ // Fail closed and reset, never admit an unknown pipe state.
                        unsafe {DisconnectNamedPipe(pipe.0);}continue;
                    }
                }
                let mut pid=0;
                if unsafe {GetNamedPipeClientProcessId(pipe.0,&mut pid)}==0||peer.verify(pid).is_err() {
                    let _=write(pipe.0,&[Reply::PeerRejected.encode()]);unsafe {DisconnectNamedPipe(pipe.0);}continue;
                }
                clients[i]=Some(Connection{deadline:Instant::now()+BUDGET,reply:None,sent:false});
            }
            let client=clients[i].as_mut().unwrap();
            if client.sent {
                let mut byte=[0;1];
                if Instant::now()>=client.deadline || !matches!(read(pipe.0,&mut byte),Ok(None)) {
                    unsafe {DisconnectNamedPipe(pipe.0);}
                    clients[i]=None;
                }
                continue;
            }
            let response=if Instant::now()>=client.deadline {Some(Reply::Expired)} else if let Some(reply)=&client.reply {
                match reply.try_recv() {Ok(value)=>Some(value),Err(mpsc::TryRecvError::Empty)=>None,Err(_)=>Some(Reply::UiDisconnected)}
            } else {
                let mut message=[0;16428];
                match read(pipe.0,&mut message) {
                    Ok(Some(n))=>match classify_request(&message[..n],&identity){Ok(target)=>{
                        let (tx,rx)=mpsc::sync_channel(1);
                        if let Err(error)=requests.try_send(Activation{reply:tx,deadline:client.deadline,target}) {Some(match error {mpsc::TrySendError::Full(_)=>Reply::QueueFull,mpsc::TrySendError::Disconnected(_)=>Reply::UiDisconnected})}
                        else {client.reply=Some(rx);None}
                    },Err(reason)=>Some(reason)},
                    Ok(None)=>None,
                    _=>Some(Reply::Transport),
                }
            };
            if let Some(accepted)=response {
                // Keep the connection until the peer closes or the original
                // deadline expires: Disconnect discards unread acknowledgements.
                let _=write(pipe.0,&[accepted.encode()]);
                client.sent=true;
            }
        }
        thread::sleep(if clients.iter().any(Option::is_some) {TICK} else {Duration::from_millis(100)});
    }
}
#[cfg(test)]
#[path="single_instance_tests.rs"]
mod tests;

#[cfg(test)] mod reply_branch_tests {
 use super::*;
 #[test] fn expired_success_cannot_be_accepted(){let(tx,rx)=mpsc::sync_channel(1);Activation{reply:tx,deadline:Instant::now()-Duration::from_secs(1),target:Target::Activate}.complete_reason(Reply::Accepted);assert_eq!(rx.recv().unwrap(),Reply::Expired);}
 #[test] fn each_ui_refusal_is_preserved(){for code in 0..=14 {let value=Reply::decode(code);let(tx,rx)=mpsc::sync_channel(1);Activation{reply:tx,deadline:Instant::now()+Duration::from_secs(30),target:Target::Activate}.complete_reason(value);assert_eq!(rx.recv().unwrap(),value);}}
 #[test] fn foreign_profile_still_rejected(){let mut message=MAGIC.to_vec();message.extend_from_slice(&[7;32]);assert!(decode_request(&message,&[8;32]).is_none());assert_eq!(decode_request(&message,&[7;32]),Some(Target::Activate));}
}

#[cfg(test)] mod request_reason_tests {
 use super::*;
 fn old(id:u8)->Vec<u8>{let mut b=MAGIC.to_vec();b.extend_from_slice(&[id;32]);b}
 fn open(path:&[u8])->Vec<u8>{let mut b=b"FM-OPN02".to_vec();b.extend_from_slice(&[7;32]);b.extend_from_slice(&(path.len() as u32).to_le_bytes());b.extend_from_slice(path);b}
 #[test] fn bad_magic_foreign_identity_is_not_profile_mismatch(){let mut b=old(8);b[..8].copy_from_slice(b"BAD-MAG!");assert_eq!(classify_request(&b,&[7;32]),Err(Reply::InvalidRequest));}
 #[test] fn short_headers_are_invalid(){let b=old(7);for n in 0..40{assert_eq!(classify_request(&b[..n],&[7;32]),Err(Reply::InvalidRequest));}let b=open(br"C:\fixture");for n in 40..44{assert_eq!(classify_request(&b[..n],&[7;32]),Err(Reply::InvalidRequest));}}
 #[test] fn valid_header_foreign_profile_is_refused(){assert_eq!(classify_request(&old(8),&[7;32]),Err(Reply::ProfileMismatch));let mut b=open(br"C:\fixture");b[8..40].fill(8);assert_eq!(classify_request(&b,&[7;32]),Err(Reply::ProfileMismatch));}
 #[test] fn malformed_lengths_and_paths_are_invalid(){let mut b=old(7);b.push(0);assert_eq!(classify_request(&b,&[7;32]),Err(Reply::InvalidRequest));let mut b=open(br"C:\fixture");b[40..44].copy_from_slice(&0u32.to_le_bytes());assert_eq!(classify_request(&b,&[7;32]),Err(Reply::InvalidRequest));for p in [b"relative".as_slice(),b"C:\\bad\0",b"",b"\xff"]{assert_eq!(classify_request(&open(p),&[7;32]),Err(Reply::InvalidRequest));}}
 #[test]
 fn recycle_activation_checks_identity_and_rejects_extra_data(){
     let mut message = RECYCLE_MAGIC.to_vec();
     message.extend_from_slice(&[7; 32]);
     assert_eq!(classify_request(&message, &[7; 32]), Ok(Target::RecycleBin));
     assert_eq!(classify_request(&message, &[1; 32]), Err(Reply::ProfileMismatch));
     message.push(0);
     assert_eq!(classify_request(&message, &[7; 32]), Err(Reply::InvalidRequest));
 }
 #[test] fn valid_legacy_and_open_keep_acceptance(){assert_eq!(classify_request(&old(7),&[7;32]),Ok(Target::Activate));let path=br"C:\fixture";assert_eq!(classify_request(&open(path),&[7;32]),Ok(Target::Path(PathBuf::from(r"C:\fixture"))));}
 #[test]
 fn this_pc_has_a_fixed_payload_and_the_same_profile_binding() {
     let mut message = THIS_PC_MAGIC.to_vec();
     message.extend_from_slice(&[7; 32]);
     assert_eq!(classify_request(&message, &[7; 32]), Ok(Target::ThisPc));
     assert_eq!(classify_request(&message, &[8; 32]), Err(Reply::ProfileMismatch));
     message.push(0);
     assert_eq!(classify_request(&message, &[7; 32]), Err(Reply::InvalidRequest));
     assert_eq!(classify_request(&open(b"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"), &[7; 32]), Err(Reply::InvalidRequest));
 }
}

#[cfg(test)]mod exited_peer_retry_tests{
 use super::*;
 #[test]fn only_signaled_and_timeout_wait_results_are_admissible(){assert!(process_exited(0).unwrap());assert!(!process_exited(258).unwrap());assert!(process_exited(u32::MAX).is_err());for wait in [1,128,257,259,0x1234]{assert!(process_exited(wait).is_err(),"unexpected wait {wait} must fail closed");}}

 #[test]fn live_same_image_peer_is_accepted(){assert!(Peer::current().unwrap().verify_activation(std::process::id()).unwrap());}
 #[test]fn live_different_image_identity_is_rejected_not_retried(){let mut peer=Peer::current().unwrap();peer.image.object^=1;let error=peer.verify_activation(std::process::id()).unwrap_err().to_string();assert!(error.contains("Activation peer is not this executable identity"));assert!(error.contains(&format!("PID {}",std::process::id())));assert!(error.contains("expected-id")&&error.contains("peer-id"));assert!(!error.contains(&std::env::current_exe().unwrap().display().to_string()));}
 #[test]fn exited_peer_is_retryable_before_any_activation_write(){
  let mut child=std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact","single_instance::exited_peer_retry_tests::live_same_image_peer_is_accepted","--test-threads=1"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
  let pid=child.id();let raw=unsafe{OpenProcess(0x1000|0x00100000,0,pid)};assert!(!raw.is_null());let held=Handle(raw);
  assert!(child.wait().unwrap().success());assert_eq!(unsafe{WaitForSingleObject(held.0,0)},0);
  // Deliberately wrong identity must not be admitted; dead process simply yields
  // another reservation attempt, never a successful activation acknowledgment.
  let mut peer=Peer::current().unwrap();peer.image.object^=1;assert!(!peer.verify_activation(pid).unwrap());
 }
}
