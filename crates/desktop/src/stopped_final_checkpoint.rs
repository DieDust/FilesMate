//! A healthy observer can publish its first compound checkpoint while stopping, after the UI stopped polling.
//! Only its captured output directory and ordinary-Host-verified final head may replace the saved read-only choice.
use std::{fs::{OpenOptions,File},io::Read,path::{Path,PathBuf},os::windows::{fs::{OpenOptionsExt,MetadataExt},io::AsRawHandle}};
use serde_json::Value;use sha2::{Sha256,Digest};
use crate::lertaro_live_driver::compound_source_selection as choice;
pub(super) fn acceptable_predecessor(saved:Option<&Path>,selected:&Path,input:&Path,final_head:&Path)->bool{
    match saved {
        Some(path) => path == final_head || path == input,
        None => input == selected || pinned_current_generation(selected, input),
    }
}
/// The ordinary host pins an immutable generation, while the persisted selection
/// can name its stable authority. Confirm both still reference the exact current
/// snapshot before promoting the first compound checkpoint from that generation.
fn pinned_current_generation(selected: &Path, input: &Path) -> bool {
    use super::source_record::SourceRecord;
    if selected.file_name().and_then(|name| name.to_str()) != Some("current.source.json")
        || selected.parent() != input.parent() { return false; }
    let Ok(authority) = SourceRecord::load(selected) else { return false; };
    let expected = format!("{}.idx.source.json", authority.current.generation);
    if input.file_name().and_then(|name| name.to_str()) != Some(expected.as_str()) { return false; }
    SourceRecord::load(input).is_ok_and(|pinned| {
        pinned.source_id == authority.source_id && pinned.identity == authority.identity &&
            pinned.current == authority.current
    })
}

pub(super) fn cursor_ok(floor:Option<(u64,i64)>,journal:u64,cursor:i64)->bool{floor.is_some_and(|(j,n)|j==journal&&n>=0&&cursor>=n)}
pub(crate) fn raise_floor(old:Option<(u64,i64)>,journal:u64,cursor:i64)->Result<Option<(u64,i64)>,String>{
 if cursor<0||old.is_some_and(|(j,_)|j!=journal){return Err("增量来源日志身份变化".into())}Ok(Some((journal,old.map(|v|v.1).unwrap_or(0).max(cursor))))
}
#[repr(C)]struct FileId{serial:u64,id:[u8;16]}
#[link(name="kernel32")]unsafe extern "system"{fn GetFileInformationByHandleEx(handle:*mut std::ffi::c_void,class:i32,info:*mut std::ffi::c_void,len:u32)->i32;}
pub(super) fn pin_output(plan:&Value,path:&Path)->Result<Vec<File>,String>{
 if plan["Schema"]!=3||plan["CompoundCheckpointV2"]!=true||plan["Intent"]!="restore"||plan["OutputPath"].as_str().map(Path::new)!=Some(path){return Err("不是本次已授权的增量输出".into())}
 let serial=plan["OutputSerial64"].as_u64().ok_or("输出卷身份缺失")?;
 let id=plan["OutputId"].as_str().and_then(|s|s.parse::<u128>().ok()).ok_or("输出目录身份缺失")?;
 let nonce=plan["OutputNonce"].as_str().filter(|s|s.len()==32&&s.bytes().all(|c|c.is_ascii_hexdigit())).ok_or("输出标识缺失")?;
 let dir=OpenOptions::new().read(true).share_mode(3).custom_flags(0x02200000).open(path).map_err(|_|"无法固定本次输出目录")?;
 let meta=dir.metadata().map_err(|_|"输出目录不可读")?;let mut fi=FileId{serial:0,id:[0;16]};
 if !meta.is_dir()||meta.file_attributes()&0x400!=0||unsafe{GetFileInformationByHandleEx(dir.as_raw_handle(),18,(&mut fi as *mut FileId).cast(),std::mem::size_of::<FileId>() as u32)}==0||fi.serial!=serial||u128::from_le_bytes(fi.id)!=id{return Err("本次输出目录身份已变化".into())}
 let marker=OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(path.join("OUTPUT-NONCE")).map_err(|_|"输出标识不可读")?;let m=marker.metadata().map_err(|_|"输出标识不可读")?;
 let mut bytes=Vec::new();if !m.is_file()||m.file_attributes()&0x400!=0||m.len()!=32{return Err("输出标识无效".into())}(&marker).take(33).read_to_end(&mut bytes).map_err(|_|"输出标识不可读")?;
 if bytes!=nonce.as_bytes(){return Err("输出标识不一致".into())}Ok(vec![dir,marker])
}
fn digest(path:&Path)->Result<Option<[u8;32]>,String>{
 let f=match OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(path){Ok(f)=>f,Err(e)if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),Err(_)=>return Err("选择记录不可读".into())};let m=f.metadata().map_err(|_|"选择记录不可读")?;
 if !m.is_file()||m.file_attributes()&0x400!=0||m.len()>16384{return Err("选择记录无效".into())}
 let mut b=vec![];f.take(16385).read_to_end(&mut b).map_err(|_|"选择记录不可读")?;if b.len()>16384{return Err("选择记录过大".into())}Ok(Some(Sha256::digest(b).into()))
}
pub(super) struct Pointer{tmp:PathBuf,dest:PathBuf,prior:Option<[u8;32]>,legacy:PathBuf,old_legacy:Option<[u8;32]>}
impl Pointer{
 pub(super) fn prepare(pointer:&Path,base:&Path,root:&Path,plan:&Value,source:&str,generation:&str,head:&Path,expected:Option<&Path>)->Result<Self,String>{
  let _g=choice::pointer_writer()?;let current=choice::prefer_saved(pointer,base,source,root)?;
  if current.as_deref()!=expected{return Err("保存的增量选择已经改变".into())}
  let dest=choice::scoped_pointer(pointer,source)?;let prior=digest(&dest)?;let old_legacy=digest(pointer)?;
  let (tmp,actual)=choice::prepare_verified_publication(pointer,plan,source,generation,head)?;if dest!=actual{return Err("保存目的已变化".into())}
  Ok(Self{tmp,dest,prior,legacy:pointer.into(),old_legacy})
 }
 pub(super) fn recheck(&self)->Result<(),String>{if digest(&self.dest)?!=self.prior||digest(&self.legacy)?!=self.old_legacy{return Err("保存的增量选择已被替换".into())}Ok(())}
 pub(super) fn publish(&self)->Result<(),String>{std::fs::rename(&self.tmp,&self.dest).map_err(|_|"增量选择原子提交失败".into())}
}
impl Drop for Pointer{fn drop(&mut self){let _=std::fs::remove_file(&self.tmp);}}
#[cfg(test)]mod tests{use super::*;#[test]fn final_head_must_cover_same_journal_and_the_authenticated_cursor(){assert!(!cursor_ok(None,4,30));assert!(!cursor_ok(Some((3,29)),4,30));assert!(!cursor_ok(Some((4,31)),4,30));assert!(cursor_ok(Some((4,30)),4,30));assert!(cursor_ok(Some((4,30)),4,32));assert!(raise_floor(Some((3,1)),4,4).is_err());assert_eq!(raise_floor(Some((4,30)),4,29).unwrap(),Some((4,30)));}
#[test]fn only_exact_original_choice_or_already_published_current_head_can_be_replaced(){let b=Path::new("base");let old=Path::new("old");let new=Path::new("new");assert!(acceptable_predecessor(None,b,b,new));assert!(acceptable_predecessor(Some(old),b,old,new));assert!(acceptable_predecessor(Some(new),b,old,new));assert!(!acceptable_predecessor(None,b,old,new));assert!(!acceptable_predecessor(Some(Path::new("changed")),b,old,new));}}

#[cfg(test)]pub(super) fn test_output_id(path:&Path)->(u64,u128){let f=OpenOptions::new().read(true).share_mode(3).custom_flags(0x02200000).open(path).unwrap();let mut fi=FileId{serial:0,id:[0;16]};assert_ne!(unsafe{GetFileInformationByHandleEx(f.as_raw_handle(),18,(&mut fi as *mut FileId).cast(),std::mem::size_of::<FileId>() as u32)},0);(fi.serial,u128::from_le_bytes(fi.id))}
