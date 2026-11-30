//! Ownership is transferred over a private parent-created stdin pipe, not a
//! command-line PID/HWND. Never take foreground from an unrelated application.
use std::{io::Read,os::windows::io::AsRawHandle};
use windows::{core::BOOL,Win32::{Foundation::{HWND,LPARAM},UI::WindowsAndMessaging::{
    GetWindowThreadProcessId,IsWindow,IsWindowVisible,EnumWindows,AllowSetForegroundWindow}}};
#[link(name="kernel32")]unsafe extern "system"{
 fn GetNamedPipeServerProcessId(pipe:*mut std::ffi::c_void,pid:*mut u32)->i32;
}
pub(super) fn belongs_to(owner:isize,pid:u32)->bool{
 if owner==0||pid==0{return false}
 let hwnd=HWND(owner as *mut _);let mut actual=0;
 unsafe{IsWindow(Some(hwnd)).as_bool() && GetWindowThreadProcessId(hwnd,Some(&mut actual))!=0 && actual==pid}
}
pub(super) fn from_parent_pipe()->Option<isize>{
 let input=std::io::stdin();let mut pid=0;
 if unsafe{GetNamedPipeServerProcessId(input.as_raw_handle(),&mut pid)}==0||pid==0{return None}
 let mut b=[0;8];input.lock().read_exact(&mut b).ok()?;
 let owner=isize::try_from(i64::from_le_bytes(b)).ok()?;
 belongs_to(owner,pid).then_some(owner)
}
pub(super) fn delegate_foreground(child:u32){
 // Windows enforces foreground eligibility. Failure is not permission to steal focus.
 let _=unsafe{AllowSetForegroundWindow(child)};
}
pub(super) fn visible_for_pid(pid:u32)->bool{
 struct Probe{pid:u32,visible:bool}
 unsafe extern "system" fn visit(hwnd:HWND,data:LPARAM)->BOOL{
  let p=unsafe{&mut *(data.0 as *mut Probe)};let mut owner=0;
  unsafe{GetWindowThreadProcessId(hwnd,Some(&mut owner));}
  if p.pid==owner&&unsafe{IsWindowVisible(hwnd)}.as_bool(){p.visible=true;return false.into();}
  true.into()
 }
 let mut p=Probe{pid,visible:false};unsafe{let _=EnumWindows(Some(visit),LPARAM((&mut p as *mut Probe) as isize));}p.visible
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn invalid_owner_is_not_accepted(){assert!(!belongs_to(0,std::process::id()));assert!(!belongs_to(1,0));}
}
