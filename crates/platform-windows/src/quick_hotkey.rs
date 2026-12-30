//! Process-owned registration, independent of Explorer's notification area.
mod binding;
mod game_mode;
pub mod placement;
use placement::Invocation;
pub use binding::Binding;
use serde::Serialize;
use std::{sync::{Arc,Mutex,mpsc,atomic::{AtomicBool,AtomicU32,Ordering}},thread::{self,JoinHandle},time::{Duration,Instant}};
use windows::Win32::{Foundation::{LPARAM,WPARAM},System::Threading::GetCurrentThreadId,UI::WindowsAndMessaging::{PostThreadMessageW,WM_QUIT}};
#[link(name="user32")]
unsafe extern "system" {
    fn RegisterHotKey(hwnd:isize,id:i32,modifiers:u32,key:u32)->i32;
    fn UnregisterHotKey(hwnd:isize,id:i32)->i32;
    #[link_name="SetActiveWindow"] fn set_owned_active(hwnd:isize)->isize;
    #[link_name="GetActiveWindow"] fn get_owned_active()->isize;
}
pub const ID:i32=0x4d46;
pub const MODIFIERS:u32=0x4001;
pub const KEY:u32=0x20;
#[derive(Clone,Debug,PartialEq,Eq,Serialize,serde::Deserialize)]
pub struct Snapshot {
    pub binding:String, pub thread:u32, pub registered:bool,
    #[serde(default)]
    pub paused:bool,
    #[serde(default)]
    pub paused_by_app:bool,
    pub stopped:bool, pub events:u32, pub unregisters:u32,
    pub error_code:Option<i32>, pub error:Option<String>,
}
pub struct Status {
    binding:Binding, thread:AtomicU32, registered:AtomicBool,
    paused:AtomicBool, paused_by_app:AtomicBool, game_mode:AtomicBool, detect:fn()->bool,
    stopped:AtomicBool, pending:Mutex<Option<Invocation>>, events:AtomicU32,
    unregisters:AtomicU32, error:Mutex<Option<(Option<i32>,String)>>, stop:AtomicBool,
}
impl Status {
 fn new(binding:Binding,mode:bool,detect:fn()->bool)->Self {Self {binding,paused:false.into(),paused_by_app:false.into(),game_mode:mode.into(),detect,thread:0.into(),registered:false.into(),stopped:false.into(),pending:Mutex::new(None),events:0.into(),unregisters:0.into(),error:Mutex::new(None),stop:false.into()}}
 pub fn snapshot(&self)->Snapshot {let error=self.error.lock().unwrap_or_else(|e|e.into_inner()).clone();Snapshot {binding:self.binding.label(),thread:self.thread.load(Ordering::Acquire),paused:self.paused.load(Ordering::Acquire),paused_by_app:self.paused_by_app.load(Ordering::Acquire),registered:self.registered.load(Ordering::Acquire),stopped:self.stopped.load(Ordering::Acquire),events:self.events.load(Ordering::Acquire),unregisters:self.unregisters.load(Ordering::Acquire),error_code:error.as_ref().and_then(|e|e.0),error:error.map(|e|e.1)}}
 fn error(&self,error:std::io::Error){*self.error.lock().unwrap_or_else(|e|e.into_inner())=Some((error.raw_os_error(),error.to_string()));}
}
pub struct Hotkey {status:Arc<Status>,thread:Option<JoinHandle<()>>}
impl Hotkey {
 pub fn start()->std::io::Result<Self> { Self::start_with(Binding::default()) }
 /// The acknowledgement makes registration failure observable before a caller
 /// replaces an existing service. Every registration is owned by its worker.
 pub fn start_with(binding:Binding)->std::io::Result<Self> {
  Self::start_with_game_mode(binding,false)
 }
 pub fn start_with_game_mode(binding:Binding,mode:bool)->std::io::Result<Self> {
  Self::start_guarded(binding,mode,game_mode::fullscreen)
 }
 pub fn refresh_app_rules(&self) {
  if !self.status.stopped.load(Ordering::Acquire) {
   game_mode::wake(self.status.thread.load(Ordering::Acquire));
  }
 }
 pub fn set_game_mode(&self,enabled:bool) {
  if !self.status.stopped.load(Ordering::Acquire) && self.status.game_mode.load(Ordering::Acquire)!=enabled {
   self.status.game_mode.store(enabled,Ordering::Release);
   game_mode::wake(self.status.thread.load(Ordering::Acquire));
  }
 }
 fn start_guarded(binding:Binding,mode:bool,detect:fn()->bool)->std::io::Result<Self> {
  let status=Arc::new(Status::new(binding,mode,detect));let worker=status.clone();let (tx,rx)=mpsc::sync_channel(1);
  let thread=thread::Builder::new().name("fm-global-search".into()).spawn(move||game_mode::run(&worker,tx))?;
  let mut result=Self {status,thread:Some(thread)};
  if rx.recv_timeout(Duration::from_secs(1)).is_err() {result.stop();return Err(std::io::Error::new(std::io::ErrorKind::TimedOut,"Global hotkey registration timed out"));}
  Ok(result)
 }
 pub fn status(&self)->Arc<Status>{self.status.clone()}
 pub fn take_invocation(&self)->Option<Invocation> {
  let at = self.status.pending.lock().unwrap_or_else(|e|e.into_inner()).take()?;
  // The foreground can change while GPUI is busy processing another event.
  if self.status.paused.load(Ordering::Acquire) || self.status.blocked() {None} else {Some(at)}
 }
 pub fn take_request(&self)->bool {self.take_invocation().is_some()}
 pub fn stop(&mut self){
  self.status.stop.store(true,Ordering::Release);
  let Some(worker)=self.thread.take() else{return;};
  let thread=self.status.thread.load(Ordering::Acquire);
  if thread!=0 && !worker.is_finished() {let _=unsafe {PostThreadMessageW(thread,WM_QUIT,WPARAM(0),LPARAM(0))};}
  let end=Instant::now()+Duration::from_secs(2);while !worker.is_finished()&&Instant::now()<end{thread::park_timeout(Duration::from_millis(5));}if worker.is_finished(){let _=worker.join();}
 }
}
impl Drop for Hotkey {fn drop(&mut self){self.stop();}}
#[derive(Debug,Default,Serialize)]
pub struct Activation {pub owned:bool,pub visible:bool,pub active:bool,pub foreground:bool}
pub fn activate_owned_window(raw:isize)->Activation {
 use windows::Win32::{Foundation::HWND,System::Threading::GetCurrentProcessId,UI::WindowsAndMessaging::*};
 let hwnd=HWND(raw as *mut _);let mut pid=0;
 if raw==0||!unsafe {IsWindow(Some(hwnd))}.as_bool(){return Activation::default();}
 unsafe {GetWindowThreadProcessId(hwnd,Some(&mut pid));}
 if pid!=unsafe {GetCurrentProcessId()}{return Activation::default();}
 unsafe {let _=ShowWindow(hwnd,if IsIconic(hwnd).as_bool(){SW_RESTORE}else{SW_SHOW});let _=set_owned_active(raw);let _=SetForegroundWindow(hwnd);}
 Activation {owned:true,visible:unsafe {IsWindowVisible(hwnd)}.as_bool(),active:unsafe {get_owned_active()}==raw,foreground:unsafe {GetForegroundWindow()}==hwnd}
}
