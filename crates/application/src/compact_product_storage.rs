//! Background accounting for the product-owned namespace only. No deletion.
//! Allocation bytes and logical lengths are reported separately; sampling is not
//! a transactional snapshot while an index is growing.
use std::{collections::HashSet,fs::{self,OpenOptions},path::{Path,PathBuf},sync::{Arc,Mutex,OnceLock,mpsc::{self,SyncSender}},thread,time::{Duration,Instant}};
static SUMMARY:OnceLock<Arc<Mutex<String>>>=OnceLock::new();
pub(super) fn summary()->Option<String>{SUMMARY.get().and_then(|s|s.try_lock().ok().map(|s|s.clone()))}
pub(super) struct Monitor{tx:SyncSender<HashSet<PathBuf>>}
impl Monitor{
 pub fn start(base:PathBuf)->Result<Self,String>{
  let state=SUMMARY.get_or_init(||Arc::new(Mutex::new("索引目录空间正在后台统计；上方大小仅为当前索引文件，不含保留旧代。旧代暂未自动清理。".into()))).clone();
  let(tx,rx)=mpsc::sync_channel(1);
  thread::Builder::new().name("fm-index-storage-sample".into()).spawn(move||{
   let mut last=None;while let Ok(mut active)=rx.recv(){while let Ok(new)=rx.try_recv(){active=new}
    if last.is_some_and(|t:Instant|t.elapsed()<Duration::from_secs(5)){thread::sleep(Duration::from_secs(5));while let Ok(new)=rx.try_recv(){active=new}}
    let sample=sample(&base,&active);last=Some(Instant::now());
    if let Ok(mut s)=state.lock(){*s=sample.message();}
   }
  }).map_err(|e|e.to_string())?;Ok(Self{tx})
 }
 pub fn request(&self,active:HashSet<PathBuf>){let _=self.tx.try_send(active);}
}
#[derive(Default)]struct Usage{active:u64,retained:u64,metadata:u64,logical:u64,files:u64,errors:Vec<String>}
impl Usage{
 fn message(&self)->String{
  let total=self.active.saturating_add(self.retained).saturating_add(self.metadata);let mib=|n:u64|format!("{:.2}",n as f64/1048576.);
  let completeness=if self.errors.is_empty(){"完整枚举本项目索引目录".to_string()}else{format!("统计不完整，仅显示已读部分：{}",self.errors.join("；"))};
  format!("磁盘分配占用（后台采样，非实时原子快照）：当前代 {} MiB；保留旧代 {} MiB；清单等 {} MiB；合计 {} MiB。文件逻辑长度合计 {} MiB。{}。仅统计 compact-product-v1，不含旧版索引。上方当前索引大小不含保留代。自动容量没有固定总大小上限，但保留磁盘安全余量；旧代尚未自动清理，需验证回退版本后通过回收站维护。",mib(self.active),mib(self.retained),mib(self.metadata),mib(total),mib(self.logical),completeness)
 }
}
fn source_name(name:&str)->bool{name.strip_prefix("source-").is_some_and(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit()))}
fn generation_name(name:&str)->bool{name.strip_prefix("generation-").is_some_and(|s|s.len()==20&&s.bytes().all(|b|b.is_ascii_digit()))}
fn sample(base:&Path,active:&HashSet<PathBuf>)->Usage{
 let mut u=Usage::default();let deadline=Instant::now()+Duration::from_millis(750);
 let _ancestors=match pin_ancestors(base){Ok(p)=>p,Err(e)=>{u.errors.push(e);return u}};
 if let Err(e)=walk(base,base,None,active,0,deadline,&mut u){u.errors.push(e)}u
}
fn walk(base:&Path,path:&Path,generation:Option<&Path>,active:&HashSet<PathBuf>,depth:usize,deadline:Instant,u:&mut Usage)->Result<(),String>{
 if depth>7{return Err("目录层数超过已知索引布局".into())}
 if Instant::now()>=deadline||u.files>20000{return Err("达到单次后台统计预算，下次刷新可重试".into())}
 let meta=fs::symlink_metadata(path).map_err(|e|e.to_string())?;
 #[cfg(windows)]{use std::os::windows::fs::MetadataExt;if meta.file_attributes()&0x400!=0{return Err("遇到重解析点，未跟随".into())}}
 if meta.file_type().is_symlink(){return Err("遇到链接，未跟随".into())}
 if meta.is_file(){
  u.files+=1;let allocated=allocated(path)?;
  let target=if let Some(g)=generation{if active.contains(g){&mut u.active}else{&mut u.retained}}else{&mut u.metadata};
  *target=target.checked_add(allocated).ok_or("占用统计溢出")?;u.logical=u.logical.checked_add(meta.len()).ok_or("文件长度统计溢出")?;return Ok(())
 }
 if !meta.is_dir(){return Err("遇到未知文件类型，未扫描".into())}
 let _directory=pin_directory(path)?;
 for entry in fs::read_dir(path).map_err(|e|e.to_string())?{
  if Instant::now()>=deadline||u.files>20000{return Err("达到单次后台统计预算，下次刷新可重试".into())}
  let entry=entry.map_err(|e|e.to_string())?;let p=entry.path();let name=entry.file_name();let Some(name)=name.to_str()else{u.errors.push("未知文件名，未扫描".into());continue};
  let kind=entry.file_type().map_err(|e|e.to_string())?;
  let allowed=match depth{
   0=>if kind.is_dir(){source_name(name)}else{name=="catalog-owner.lock"||name.starts_with("catalog-")&&(name.ends_with(".json")||name.ends_with(".pending"))},
   1=>kind.is_dir()&&generation_name(name),
   2=>kind.is_dir()&&matches!(name,"profile"|"namespace"),
   3=>if path.file_name().is_some_and(|n|n=="namespace"){kind.is_dir()&&name.strip_prefix("store-").is_some_and(|s|s.len()==32&&s.bytes().all(|b|b.is_ascii_hexdigit()))}else{!kind.is_dir()&&matches!(name,"owner.lock"|"settings.json"|"settings.bak"|"compact-startup-v1.json"|"compact-startup-v1.pending")},
   4=>if kind.is_dir(){name=="temp"}else{matches!(name,"owner.lock"|"compact-r6.sqlite"|"compact-r6.sqlite-wal"|"compact-r6.sqlite-shm"|"compact-r6.sqlite-journal")},
   5=>!kind.is_dir()&&path.file_name().is_some_and(|n|n=="temp"),
   _=>false,
  };
  if !allowed{if u.errors.len()<8{u.errors.push(format!("未知索引布局 {}，未进入",p.strip_prefix(base).unwrap_or(&p).display()))}continue}
  let next_generation=if depth==1{Some(p.as_path())}else{generation};
  if let Err(e)=walk(base,&p,next_generation,active,depth+1,deadline,u){if u.errors.len()<8{u.errors.push(e)}}
 }
 Ok(())
}
#[cfg(windows)]fn allocated(path:&Path)->Result<u64,String>{
 use std::os::windows::{fs::OpenOptionsExt,io::AsRawHandle};
 #[repr(C)]struct StandardInfo{allocation:i64,end_of_file:i64,links:u32,delete_pending:u8,directory:u8,padding:[u8;2]}
 #[link(name="kernel32")]unsafe extern "system"{fn GetFileInformationByHandleEx(handle:*mut std::ffi::c_void,class:u32,buffer:*mut std::ffi::c_void,size:u32)->i32;}
 let file=OpenOptions::new().access_mode(0x80).share_mode(7).custom_flags(0x00200000).open(path).map_err(|e|e.to_string())?;
 let metadata=file.metadata().map_err(|e|e.to_string())?;{use std::os::windows::fs::MetadataExt;if metadata.file_attributes()&0x400!=0{return Err("文件变成重解析点，未读取".into())}}
 let mut info=StandardInfo{allocation:0,end_of_file:0,links:0,delete_pending:0,directory:0,padding:[0;2]};
 let ok=unsafe{GetFileInformationByHandleEx(file.as_raw_handle(),1,&mut info as *mut _ as *mut std::ffi::c_void,std::mem::size_of::<StandardInfo>()as u32)};
 if ok==0{return Err(std::io::Error::last_os_error().to_string())}if info.allocation<0||info.directory!=0||info.links!=1{return Err("无有效文件分配长度".into())}Ok(info.allocation as u64)
}
#[cfg(not(windows))]fn allocated(_:&Path)->Result<u64,String>{Err("物理分配统计仅支持Windows".into())}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn report_distinguishes_retained_and_never_claims_deleted(){let s=Usage{active:1048576,retained:2097152,metadata:0,logical:10,files:2,errors:vec![]}.message();assert!(s.contains("当前代 1.00"));assert!(s.contains("保留旧代 2.00"));assert!(s.contains("尚未自动清理"));}
 #[test]fn only_project_source_and_generation_names_are_accepted(){assert!(source_name(&format!("source-{}","a".repeat(64))));assert!(!source_name("personal"));assert!(generation_name("generation-00000000000000000001"));assert!(!generation_name(".."));}
}
#[cfg(windows)]fn pin_directory(path:&Path)->Result<fs::File,String>{
 use std::os::windows::fs::{OpenOptionsExt,MetadataExt};
 let file=OpenOptions::new().access_mode(0x80).share_mode(3).custom_flags(0x00200000|0x02000000).open(path).map_err(|e|e.to_string())?;
 let meta=file.metadata().map_err(|e|e.to_string())?;
 if !meta.is_dir()||meta.file_attributes()&0x400!=0{return Err("目录身份不可安全固定，未继续扫描".into())}Ok(file)
}
#[cfg(not(windows))]fn pin_directory(_:&Path)->Result<fs::File,String>{Err("仅支持Windows安全统计".into())}
fn pin_ancestors(base:&Path)->Result<Vec<fs::File>,String>{let mut pins=vec![];for path in base.ancestors().collect::<Vec<_>>().into_iter().rev(){if !path.as_os_str().is_empty(){pins.push(pin_directory(path)?);}}Ok(pins)}

