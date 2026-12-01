//! Passive sizing provenance for a preview HWND created by this process/thread.
//! No input injection, placement, style changes or access to other windows.
use super::size_memory::{self,Size,Record};
use std::{io,sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}}};
const ID:usize=0x464d535a;
type Callback=unsafe extern "system" fn(isize,u32,usize,isize,usize,usize)->isize;
#[repr(C)]#[derive(Clone,Copy,Default)]struct Rect{left:i32,top:i32,right:i32,bottom:i32}
impl Rect{fn size(self)->Option<[i64;2]>{let a=[i64::from(self.right)-i64::from(self.left),i64::from(self.bottom)-i64::from(self.top)];a.iter().all(|v|*v>0).then_some(a)}}
#[link(name="comctl32")]unsafe extern "system"{
 fn SetWindowSubclass(hwnd:isize,callback:Option<Callback>,id:usize,data:usize)->i32;
 fn GetWindowSubclass(hwnd:isize,callback:Option<Callback>,id:usize,data:*mut usize)->i32;
 fn RemoveWindowSubclass(hwnd:isize,callback:Option<Callback>,id:usize)->i32;
 fn DefSubclassProc(hwnd:isize,message:u32,wparam:usize,lparam:isize)->isize;
}
#[link(name="user32")]unsafe extern "system"{
 fn IsWindow(hwnd:isize)->i32;fn IsIconic(hwnd:isize)->i32;fn IsZoomed(hwnd:isize)->i32;
 fn GetWindowThreadProcessId(hwnd:isize,pid:*mut u32)->u32;
 fn GetClientRect(hwnd:isize,rect:*mut Rect)->i32;fn GetWindowRect(hwnd:isize,rect:*mut Rect)->i32;fn GetDpiForWindow(hwnd:isize)->u32;
}
#[link(name="kernel32")]unsafe extern "system"{fn GetCurrentProcessId()->u32;fn GetCurrentThreadId()->u32;}
struct Tracking{session:size_memory::Session,memory:size_memory::Memory,gesture:Option<size_memory::Gesture>}
struct Sink{hwnd:isize,pid:u32,thread:u32,owner:size_memory::Owner,alive:AtomicBool,native_owned:AtomicBool,allowed:AtomicBool,sizing:AtomicBool,tracking:Mutex<Tracking>,latest:Mutex<Option<Record>>,wake:Arc<dyn Fn()+Send+Sync>}
pub(crate) struct Observer{sink:Arc<Sink>}
impl Observer{
 pub(crate) fn allow(&self,allowed:bool){if self.sink.allowed.swap(allowed,Ordering::AcqRel)&&!allowed{self.programmatic_change();}}
 pub(crate) fn programmatic_change(&self){self.sink.sizing.store(false,Ordering::Release);let mut t=self.sink.tracking.lock().unwrap_or_else(|e|e.into_inner());t.gesture=None;t.session.programmatic_or_dpi_change();}
 pub(crate) fn select_file(&self, record: Option<Record>) {
  self.sink.sizing.store(false, Ordering::Release);
  let mut tracking = self.sink.tracking.lock().unwrap_or_else(|e| e.into_inner());
  tracking.gesture = None;
  tracking.session.select_file(record);
  tracking.memory = size_memory::Memory::loaded(record);
 }
 pub(crate) fn sizing(&self)->bool{self.sink.sizing.load(Ordering::Acquire)}
 pub(crate) fn take(&self)->Option<Record>{self.sink.latest.lock().unwrap_or_else(|e|e.into_inner()).take()}
}
impl Drop for Observer{fn drop(&mut self){self.sink.alive.store(false,Ordering::Release);self.programmatic_change();self.sink.tracking.lock().unwrap_or_else(|e|e.into_inner()).session.close();}}
pub(crate) fn attach(hwnd:isize,epoch:u64,record:Option<Record>,wake:Arc<dyn Fn()+Send+Sync>)->io::Result<Observer>{
 let mut pid=0;let thread=unsafe{GetWindowThreadProcessId(hwnd,&mut pid)};
 if hwnd==0||unsafe{IsWindow(hwnd)}==0||pid!=unsafe{GetCurrentProcessId()}||thread!=unsafe{GetCurrentThreadId()}{return Err(io::Error::other("size memory requires our exact preview HWND/thread"));}
 let mut existing=0;if unsafe{GetWindowSubclass(hwnd,Some(callback),ID,&mut existing)}!=0{return Err(io::Error::other("preview sizing observer already attached"));}
 let owner=size_memory::Owner{window:hwnd as u64,epoch};let sink=Arc::new(Sink{hwnd,pid,thread,owner,alive:AtomicBool::new(true),native_owned:AtomicBool::new(true),allowed:AtomicBool::new(true),sizing:AtomicBool::new(false),tracking:Mutex::new(Tracking{session:size_memory::Session::new(owner,record),memory:size_memory::Memory::loaded(record),gesture:None}),latest:Mutex::new(None),wake});
 let raw=Arc::into_raw(sink.clone());if unsafe{SetWindowSubclass(hwnd,Some(callback),ID,raw as usize)}==0{unsafe{drop(Arc::from_raw(raw));}return Err(io::Error::last_os_error());}Ok(Observer{sink})
}
fn normal(hwnd:isize)->bool{unsafe{IsIconic(hwnd)==0&&IsZoomed(hwnd)==0}}
fn dpi(hwnd:isize)->Option<f32>{let dpi=unsafe{GetDpiForWindow(hwnd)};if (48..=768).contains(&dpi){Some(dpi as f32/96.)}else{None}}
fn client_size(hwnd:isize)->Option<Size>{let mut rect=Rect::default();if unsafe{GetClientRect(hwnd,&mut rect)}==0{return None;}let size=rect.size()?;let dpi=dpi(hwnd)?;Some(Size{width:size[0]as f32/dpi,height:size[1]as f32/dpi})}
fn proposed_client(hwnd:isize,proposed:Rect)->Option<Size>{let mut outer=Rect::default();let mut client=Rect::default();if unsafe{GetWindowRect(hwnd,&mut outer)}==0||unsafe{GetClientRect(hwnd,&mut client)}==0{return None;}let a=outer.size()?;let b=client.size()?;let p=proposed.size()?;let d=dpi(hwnd)?;let frame=[a[0]-b[0],a[1]-b[1]];if frame.iter().any(|v|*v<0){return None;}Some(Size{width:(p[0]-frame[0])as f32/d,height:(p[1]-frame[1])as f32/d})}
unsafe extern "system" fn callback(hwnd:isize,message:u32,wparam:usize,lparam:isize,_id:usize,data:usize)->isize{
 let pointer=data as *const Sink;if pointer.is_null(){return unsafe{DefSubclassProc(hwnd,message,wparam,lparam)};}
 unsafe{Arc::increment_strong_count(pointer);}let sink=unsafe{Arc::from_raw(pointer)};
 if message==0x82{sink.alive.store(false,Ordering::Release);sink.sizing.store(false,Ordering::Release);let result=unsafe{DefSubclassProc(hwnd,message,wparam,lparam)};if sink.native_owned.swap(false,Ordering::AcqRel){unsafe{RemoveWindowSubclass(hwnd,Some(callback),ID);drop(Arc::from_raw(pointer));}}return result;}
 if sink.alive.load(Ordering::Acquire)&&sink.hwnd==hwnd{
  let mut pid=0;let thread=unsafe{GetWindowThreadProcessId(hwnd,&mut pid)};
  if pid==sink.pid&&thread==sink.thread{
   match message{
    0x231=>{if let Some(dpi)=dpi(hwnd){let mut t=sink.tracking.lock().unwrap_or_else(|e|e.into_inner());t.gesture=t.session.begin(sink.owner,dpi,sink.allowed.load(Ordering::Acquire),normal(hwnd));sink.sizing.store(t.gesture.is_some(),Ordering::Release);}}
    0x214 if lparam!=0=>{let proposed=unsafe{std::ptr::read_unaligned(lparam as *const Rect)};if let Some(size)=proposed_client(hwnd,proposed){let mut t=sink.tracking.lock().unwrap_or_else(|e|e.into_inner());if let Some(gesture)=t.gesture{t.session.proposed(gesture,size);}}}
    0x232=>{sink.sizing.store(false,Ordering::Release);let allowed=sink.allowed.load(Ordering::Acquire);let mut t=sink.tracking.lock().unwrap_or_else(|e|e.into_inner());if let(Some(gesture),Some(actual),Some(dpi))=(t.gesture.take(),client_size(hwnd),dpi(hwnd)){let Tracking{session,memory,..}=&mut*t;if let Some(update)=session.end(gesture,actual,dpi,allowed,normal(hwnd),memory){*sink.latest.lock().unwrap_or_else(|e|e.into_inner())=Some(update.record);drop(t);(sink.wake)();}}}
    0x2e0|0x18=>{let mut t=sink.tracking.lock().unwrap_or_else(|e|e.into_inner());t.gesture=None;t.session.programmatic_or_dpi_change();sink.sizing.store(false,Ordering::Release);}
    0x05 if wparam!=0=>{let mut t=sink.tracking.lock().unwrap_or_else(|e|e.into_inner());t.gesture=None;t.session.programmatic_or_dpi_change();sink.sizing.store(false,Ordering::Release);}
    _=>{}
   }
  }
 }
 unsafe{DefSubclassProc(hwnd,message,wparam,lparam)}
}
