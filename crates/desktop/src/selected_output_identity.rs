//! Read-only exact selected-parent identity. No directory or ACL changes.
use std::{path::{Path,PathBuf},os::windows::{fs::{OpenOptionsExt,MetadataExt},io::AsRawHandle}};
#[derive(Clone,Debug,PartialEq,Eq,serde::Serialize,serde::Deserialize)]pub(super) struct SelectedOutput{pub path:PathBuf,pub serial64:u64,pub id:String}
#[repr(C)]struct FileIdInfo{serial:u64,id:[u8;16]}
#[link(name="kernel32")]unsafe extern "system"{fn GetFileInformationByHandleEx(handle:*mut std::ffi::c_void,class:i32,info:*mut std::ffi::c_void,size:u32)->i32;}
impl SelectedOutput{
 pub fn capture(path:&Path)->Result<Self,String>{
  let file=std::fs::OpenOptions::new().read(true).share_mode(3).custom_flags(0x02200000).open(path).map_err(|_|"所选输出目录不存在或无法打开；未回退到系统盘")?;
  let meta=file.metadata().map_err(|_|"无法检查所选输出目录")?;if !meta.is_dir()||meta.file_attributes()&0x400!=0{return Err("所选输出位置不是普通目录，或为重解析点".into())}
  let mut info=FileIdInfo{serial:0,id:[0;16]};if unsafe{GetFileInformationByHandleEx(file.as_raw_handle(),18,&mut info as *mut _ as _,std::mem::size_of::<FileIdInfo>() as u32)}==0{return Err("无法取得输出目录完整身份，未准备索引".into())}
  Ok(Self{path:path.to_path_buf(),serial64:info.serial,id:u128::from_le_bytes(info.id).to_string()})
 }
 pub fn revalidate(&self)->Result<(),String>{if Self::capture(&self.path)?!=*self{Err("所选输出目录身份已变化，未创建索引".into())}else{Ok(())}}
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn full_native_identity_revalidates_owned_temp_directory(){let path=std::env::temp_dir();let id=SelectedOutput::capture(&path).unwrap();assert!(id.id.parse::<u128>().is_ok());id.revalidate().unwrap();let mut changed=id.clone();changed.serial64^=1u64<<40;assert!(changed.revalidate().is_err());let mut changed=id;changed.id="0".into();assert!(changed.revalidate().is_err());}
 #[test]fn replacement_is_rejected_and_pinned_parent_cannot_be_renamed(){
  let base=std::env::temp_dir().join(format!("FilesMate-parent-identity-{}",super::super::guid().unwrap()));let selected=base.join("selected");let displaced=base.join("old");std::fs::create_dir_all(&selected).unwrap();let original=SelectedOutput::capture(&selected).unwrap();
  {let _pins=super::super::pin_output_root(&selected).unwrap();assert!(std::fs::rename(&selected,&displaced).is_err());original.revalidate().unwrap();}
  std::fs::rename(&selected,&displaced).unwrap();std::fs::create_dir(&selected).unwrap();assert!(original.revalidate().is_err());
  std::fs::remove_dir(&selected).unwrap();std::fs::remove_dir(&displaced).unwrap();std::fs::remove_dir(&base).unwrap();
 }

}
