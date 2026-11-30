//! Cross-profile exclusion for newly supported writers. A dedicated thread owns
//! the OS mutex for this application's lifetime, not merely a preparation task.
use std::{sync::mpsc,ffi::c_void};
#[repr(C)]#[derive(Default)]struct FileTime{low:u32,high:u32}
#[link(name="kernel32")]unsafe extern "system"{fn GetCurrentProcess()->*mut c_void;fn GetProcessTimes(handle:*mut c_void,creation:*mut FileTime,exit:*mut FileTime,kernel:*mut FileTime,user:*mut FileTime)->i32;fn CreateMutexW(attrs:*const c_void,owned:i32,name:*const u16)->*mut c_void;fn OpenMutexW(access:u32,inherit:i32,name:*const u16)->*mut c_void;fn WaitForSingleObject(handle:*mut c_void,millis:u32)->u32;fn ReleaseMutex(handle:*mut c_void)->i32;fn CloseHandle(handle:*mut c_void)->i32;}
pub(super) fn owner_identity()->Result<(u32,u64),String>{let(mut c,mut e,mut k,mut u)=(FileTime::default(),FileTime::default(),FileTime::default(),FileTime::default());if unsafe{GetProcessTimes(GetCurrentProcess(),&mut c,&mut e,&mut k,&mut u)}==0{return Err("无法确认输出卷许可所属应用身份".into())}Ok((std::process::id(),((c.high as u64)<<32)|c.low as u64))}
pub(super) fn acquire(serial64:u64)->Result<mpsc::Sender<()>,String>{
 let(ready,receipt)=mpsc::sync_channel::<Result<(),String>>(1);let(keepalive,release)=mpsc::channel();
 std::thread::Builder::new().name("fm-output-volume-lease".into()).spawn(move||{
  let name:Vec<u16>=format!("Global\\FilesMate-IndexOutput-v1-{serial64:016x}").encode_utf16().chain(Some(0)).collect();let h=unsafe{CreateMutexW(std::ptr::null(),0,name.as_ptr())};
  if h.is_null(){let _=ready.send(Err("无法取得输出卷独占许可；未准备或启动索引".into()));return}
  let status=unsafe{WaitForSingleObject(h,0)};
  if status!=0{
   // WAIT_ABANDONED acquired ownership, but an old helper may still hold a pin
   // while finishing a write. Exit this owning thread WITHOUT ReleaseMutex so
   // the object remains abandoned until every old helper handle is gone.
   unsafe{CloseHandle(h)};let _=ready.send(Err(if status==0x80{"上次索引后台仍在收尾，输出卷许可未安全释放；未启动新任务"}else{"此输出卷已由另一个应用实例使用，未创建第二个索引容器"}.into()));return
  }
  if ready.send(Ok(())).is_ok(){let _=release.recv();}unsafe{ReleaseMutex(h);CloseHandle(h);}
 }).map_err(|_|"无法建立输出卷生命周期保护".to_string())?;
 receipt.recv().map_err(|_|"输出卷许可回执缺失".to_string())??;Ok(keepalive)
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn another_profile_cannot_acquire_same_output_volume_until_owner_releases(){let serial=((std::process::id()as u64)<<32)^0xF17E0000;let first=acquire(serial).unwrap();assert!(acquire(serial).is_err());drop(first);let end=std::time::Instant::now()+std::time::Duration::from_secs(2);loop{match acquire(serial){Ok(next)=>{drop(next);break},Err(_)if std::time::Instant::now()<end=>std::thread::sleep(std::time::Duration::from_millis(10)),Err(e)=>panic!("{e}")}}}
 #[test]fn abandoned_owner_with_live_helper_pin_refuses_until_pin_closes(){
  let serial=((std::process::id()as u64)<<32)^0xF17E0001;let name:Vec<u16>=format!("Global\\FilesMate-IndexOutput-v1-{serial:016x}").encode_utf16().chain(Some(0)).collect();let owner_name=name.clone();let(tx_ready,rx_ready)=mpsc::channel();let(tx_exit,rx_exit)=mpsc::channel();
  let owner=std::thread::spawn(move||{let h=unsafe{CreateMutexW(std::ptr::null(),0,owner_name.as_ptr())};assert!(!h.is_null());assert_eq!(unsafe{WaitForSingleObject(h,0)},0);tx_ready.send(()).unwrap();rx_exit.recv().unwrap();unsafe{CloseHandle(h)};});
  rx_ready.recv().unwrap();let pin=unsafe{OpenMutexW(0x00100000,0,name.as_ptr())};assert!(!pin.is_null());tx_exit.send(()).unwrap();owner.join().unwrap();assert!(acquire(serial).is_err());assert!(acquire(serial).is_err());unsafe{CloseHandle(pin)};
  let end=std::time::Instant::now()+std::time::Duration::from_secs(2);loop{match acquire(serial){Ok(next)=>{drop(next);break},Err(_)if std::time::Instant::now()<end=>std::thread::sleep(std::time::Duration::from_millis(10)),Err(e)=>panic!("{e}")}}
 }

}
