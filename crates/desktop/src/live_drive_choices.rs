//! Bounded, asynchronous drive metadata only. Never enumerates source files.
use std::{path::PathBuf,sync::{Mutex,OnceLock,atomic::{AtomicBool,Ordering}}};
#[derive(Clone,Debug)]pub(crate) struct Drive{pub root:PathBuf,pub detail:String,pub supported:bool}
#[derive(Clone,Default)]pub(crate) struct Snapshot{pub drives:Vec<Drive>,pub loading:bool,pub error:Option<String>}
static STATE:OnceLock<Mutex<Snapshot>>=OnceLock::new();static STARTED:AtomicBool=AtomicBool::new(false);static BUSY:AtomicBool=AtomicBool::new(false);static CHANGED:AtomicBool=AtomicBool::new(false);
pub(crate) fn take_changed()->bool{CHANGED.swap(false,Ordering::AcqRel)}
pub(crate) fn snapshot()->Snapshot{if !STARTED.swap(true,Ordering::AcqRel){refresh();}STATE.get_or_init(||Mutex::new(Snapshot::default())).lock().unwrap_or_else(|e|e.into_inner()).clone()}
pub(crate) fn refresh(){if BUSY.swap(true,Ordering::AcqRel){return}STATE.get_or_init(||Mutex::new(Snapshot::default())).lock().unwrap_or_else(|e|e.into_inner()).loading=true;CHANGED.store(true,Ordering::Release);
 let started=std::thread::Builder::new().name("fm-index-drive-list".into()).spawn(||{
  let result=(||{let roots=fm_platform_windows::shell_commands::features::home::logical_drives()?;let fixed=fm_platform_windows::shell_commands::features::home::local_fixed_drives()?;
   Ok::<_,String>(roots.into_iter().map(|root|{let(detail,supported)=if !fixed.contains(&root){("当前索引仅支持固定本地 NTFS 磁盘；此盘不受支持".into(),false)}else{match fm_platform_windows::ntfs::volume(&root){Ok(v)=>{let supported=v.filesystem.eq_ignore_ascii_case("NTFS");(if supported{"NTFS · 可建立索引".into()}else{format!("{} · 当前不支持此文件系统",v.filesystem)},supported)},Err(_)=>("磁盘未就绪或无法读取信息".into(),false)}};Drive{root,detail,supported}}).collect())})();
  let mut state=STATE.get().unwrap().lock().unwrap_or_else(|e|e.into_inner());match result{Ok(drives)=>{state.drives=drives;state.error=None},Err(e)=>{state.drives.clear();state.error=Some(e)}}state.loading=false;BUSY.store(false,Ordering::Release);CHANGED.store(true,Ordering::Release);
 });if started.is_err(){let mut s=STATE.get().unwrap().lock().unwrap_or_else(|e|e.into_inner());s.loading=false;s.error=Some("无法读取磁盘列表，请重试".into());BUSY.store(false,Ordering::Release);CHANGED.store(true,Ordering::Release);}}
