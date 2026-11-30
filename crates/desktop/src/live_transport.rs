//! Ordinary-token live control/query pipe. Never launches or elevates a process.
use super::{envelope,lifecycle::Binding};
use std::{fs::{File,OpenOptions},io::{self,Read,Write},os::windows::{fs::OpenOptionsExt,io::{AsRawHandle, FromRawHandle, OwnedHandle}},sync::{Arc,atomic::{AtomicBool,Ordering}},time::{Instant,Duration}};
#[derive(Clone,Default)]pub struct Cancel(Arc<AtomicBool>);impl Cancel{pub fn from_signal(s:Arc<AtomicBool>)->Self{Self(s)}pub fn cancel(&self){self.0.store(true,Ordering::Release)}fn stopped(&self)->bool{self.0.load(Ordering::Acquire)}}
#[repr(C)]#[derive(Default)]struct FileTime{low:u32,high:u32}
#[link(name="kernel32")]unsafe extern "system"{
 fn SetNamedPipeHandleState(h:*mut std::ffi::c_void,mode:*const u32,max:*const u32,timeout:*const u32)->i32;
 fn GetNamedPipeServerProcessId(h:*mut std::ffi::c_void,pid:*mut u32)->i32;
 fn OpenProcess(access:u32,inherit:i32,pid:u32)->*mut std::ffi::c_void;
 fn GetProcessTimes(h:*mut std::ffi::c_void,creation:*mut FileTime,exit:*mut FileTime,kernel:*mut FileTime,user:*mut FileTime)->i32;
 fn PeekNamedPipe(h:*mut std::ffi::c_void,b:*mut u8,n:u32,read:*mut u32,available:*mut u32,left:*mut u32)->i32;
}
pub(crate) fn creation_time(raw: std::os::windows::io::RawHandle) -> io::Result<u64> {
    let (mut creation, mut exited, mut kernel, mut user) = (FileTime::default(), FileTime::default(), FileTime::default(), FileTime::default());
    if unsafe { GetProcessTimes(raw, &mut creation, &mut exited, &mut kernel, &mut user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((u64::from(creation.high) << 32) | u64::from(creation.low))
}

fn verify(file: &File, expected_pid: u32, expected_creation: u64) -> io::Result<OwnedHandle> {
    let mut pid = 0;
    if unsafe { GetNamedPipeServerProcessId(file.as_raw_handle(), &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if pid != expected_pid {
        return Err(io::Error::other("live server PID mismatch"));
    }
    let raw = unsafe { OpenProcess(0x1000, 0, pid) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    if creation_time(process.as_raw_handle())? != expected_creation {
        return Err(io::Error::other("live server process identity changed"));
    }
    Ok(process)
}

pub(crate) struct Pipe{file:File,_process:OwnedHandle,end:Instant,cancel:Cancel}
impl Pipe{
 fn check(&self)->io::Result<()>{if self.cancel.stopped(){return Err(io::Error::other("live request cancelled"))}if Instant::now()>=self.end{return Err(io::Error::new(io::ErrorKind::TimedOut,"live request deadline"))}Ok(())}
 pub(crate) fn renew(&mut self, timeout: Duration) { self.end = Instant::now() + timeout; }
 pub(crate) fn into_peer(self) -> OwnedHandle { self._process }
}
impl Read for Pipe{fn read(&mut self,out:&mut[u8])->io::Result<usize>{if out.is_empty(){return Ok(0)}loop{self.check()?;let mut n=0;if unsafe{PeekNamedPipe(self.file.as_raw_handle(),std::ptr::null_mut(),0,std::ptr::null_mut(),&mut n,std::ptr::null_mut())}==0{return Err(io::Error::last_os_error())}if n>0{let n=(n as usize).min(out.len());return self.file.read(&mut out[..n])}std::thread::sleep(Duration::from_millis(5));}}}
impl Write for Pipe{fn write(&mut self,b:&[u8])->io::Result<usize>{loop{self.check()?;match self.file.write(b){Ok(0)if !b.is_empty()=>{},Ok(n)=>return Ok(n),Err(e)if matches!(e.raw_os_error(),Some(232)|Some(536))=>{},Err(e)=>return Err(e)}std::thread::sleep(Duration::from_millis(5));}}fn flush(&mut self)->io::Result<()>{Ok(())}}
fn connect(b: &Binding, control: bool, cancel: &Cancel) -> io::Result<Pipe> {
    let name = if control { &b.control_pipe } else { &b.query_pipe };
    if b.incarnation == 0 || b.query_pipe == b.control_pipe {
        return Err(io::Error::other("invalid live binding"));
    }
    connect_named(name, b.pid, b.creation_time, Duration::from_secs(5), cancel)
}

pub(crate) fn connect_named(name: &str, pid: u32, creation: u64, timeout: Duration, cancel: &Cancel) -> io::Result<Pipe> {
    if pid == 0 || creation == 0 { return Err(io::Error::other("invalid live binding")); }
    connect_with(name, timeout, cancel, |file| verify(file, pid, creation))
}

pub(crate) fn connect_authorized(name: &str, timeout: Duration,
    accept: impl FnOnce(&OwnedHandle) -> io::Result<()>) -> io::Result<Pipe> {
    connect_with(name, timeout, &Cancel::default(), |file| {
        let mut pid = 0;
        if unsafe { GetNamedPipeServerProcessId(file.as_raw_handle(), &mut pid) } == 0 || pid == 0 {
            return Err(io::Error::last_os_error());
        }
        let raw = unsafe { OpenProcess(0x101000, 0, pid) };
        if raw.is_null() { return Err(io::Error::last_os_error()); }
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        accept(&handle)?;
        Ok(handle)
    })
}

fn connect_with(name: &str, timeout: Duration, cancel: &Cancel,
    verify_peer: impl FnOnce(&File) -> io::Result<OwnedHandle>) -> io::Result<Pipe> {
    let suffix = name.strip_prefix("FilesMate-Lertaro-")
        .ok_or_else(|| io::Error::other("invalid endpoint prefix"))?;
    if suffix.len() != 32 || !suffix.bytes().all(|x| x.is_ascii_hexdigit()) {
        return Err(io::Error::other("invalid live binding"));
    }

    let end = Instant::now() + timeout;
    loop {
        if cancel.stopped() {
            return Err(io::Error::other("live connect cancelled"));
        }
        if Instant::now() >= end {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "live connect deadline"));
        }
        match OpenOptions::new().read(true).write(true).custom_flags(0x00100000 | 0x00020000)
            .open(format!(r"\\.\pipe\{name}"))
        {
            Ok(file) => {
                let process = verify_peer(&file)?;
                let mode = 1u32;
                if unsafe { SetNamedPipeHandleState(file.as_raw_handle(), &mode, std::ptr::null(), std::ptr::null()) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                return Ok(Pipe { file, _process: process, end, cancel: cancel.clone() });
            }
            Err(e) if matches!(e.raw_os_error(), Some(2) | Some(231)) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(e),
        }
    }
}
/// Call from a dedicated control/query lane, never block the UI. Caller parses
/// fixed Status JSON and compares source_id+incarnation before granting readiness.
pub fn exchange(b:&Binding,control:bool,command:u8,generation:i64,revision:i64,body:&[u8],cancel:&Cancel)->io::Result<envelope::Reply>{if (control&&!(1..=4).contains(&command))||(!control&&command!=0){return Err(io::Error::other("command on wrong lane"))}let bytes=envelope::request(b.nonce,b.incarnation,generation,revision,command,body)?;let mut pipe=connect(b,control,cancel)?;pipe.write_all(&bytes)?;envelope::response(&mut pipe,b.incarnation,generation)}

/// Actual authenticated bootstrap connection; caller must validate bounded JSON
/// source/incarnation/endpoints/body SHA before treating it as Connected.
pub fn bootstrap(b:&Binding,bootstrap_pipe:&str,body:&[u8],cancel:&Cancel,validate:impl FnOnce(&[u8])->io::Result<()>)->io::Result<Vec<u8>>{
 if !(2..=65536).contains(&body.len())||bootstrap_pipe==b.query_pipe||bootstrap_pipe==b.control_pipe{return Err(io::Error::other("invalid bootstrap frame"))}
 let mut boot=b.clone();boot.query_pipe=bootstrap_pipe.into();let mut pipe=connect(&boot,false,cancel)?;
 let mut frame=b"LBP1".to_vec();frame.extend_from_slice(&(body.len()as i32).to_le_bytes());frame.extend_from_slice(body);pipe.write_all(&frame)?;
 let mut len=[0u8;4];pipe.read_exact(&mut len)?;let len=u32::from_le_bytes(len)as usize;if !(2..=4096).contains(&len){return Err(io::Error::other("bootstrap reply size"))}let mut reply=vec![0;len];pipe.read_exact(&mut reply)?;validate(&reply)?;pipe.write_all(&[0xAC])?;Ok(reply)
}

/// Abort an owned bootstrap before transmitting a source plan. connect verifies
/// PID and creation time; EOF makes the trusted helper reject the empty frame.
/// The caller must still retain the process handle until try_wait confirms exit.
pub fn abort_bootstrap(b:&Binding,bootstrap_pipe:&str)->io::Result<()> {
 if bootstrap_pipe==b.query_pipe||bootstrap_pipe==b.control_pipe{return Err(io::Error::other("invalid bootstrap endpoint"))}
 let mut boot=b.clone();boot.query_pipe=bootstrap_pipe.into();
 drop(connect(&boot,false,&Cancel::default())?);Ok(())
}
