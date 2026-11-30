//! Local Windows volumes only. UNC/SMB without volume GUID is rejected.
//! Follows actual filesystem resolution through mount points; never guesses a
//! volume from a drive letter. These read-only handles are not a disk reservation.
use super::*;
use std::{ffi::{c_void,OsString},os::windows::ffi::{OsStrExt,OsStringExt},ptr};
type Handle=*mut c_void;
#[link(name="kernel32")] unsafe extern "system" {
 fn CloseHandle(h:Handle)->i32;
 fn GetFinalPathNameByHandleW(h:Handle,p:*mut u16,len:u32,flags:u32)->u32;
 fn GetDiskFreeSpaceExW(p:*const u16,available:*mut u64,total:*mut u64,free:*mut u64)->i32;
 fn GetDiskFreeSpaceW(p:*const u16,cluster_sectors:*mut u32,sector_bytes:*mut u32,free_clusters:*mut u32,total_clusters:*mut u32)->i32;
 fn GetVolumeInformationW(p:*const u16,volume_name:*mut u16,name_len:u32,serial:*mut u32,max_component:*mut u32,flags:*mut u32,filesystem:*mut u16,filesystem_len:u32)->i32;
 fn GetFileInformationByHandleEx(h:Handle,class:i32,info:*mut c_void,size:u32)->i32;
 fn DeviceIoControl(h:Handle,code:u32,input:*mut c_void,input_len:u32,output:*mut c_void,output_len:u32,returned:*mut u32,overlapped:*mut c_void)->i32;
}
struct Owned(Handle);impl Drop for Owned{fn drop(&mut self){unsafe{CloseHandle(self.0);}}}
fn io()->Error{Error::Io(std::io::Error::last_os_error().to_string())}
fn wide(p:&Path)->Result<Vec<u16>,Error>{let mut w:Vec<_>=p.as_os_str().encode_wide().collect();if w.contains(&0){return Err(Error::Invalid("NUL in path"))}w.push(0);Ok(w)}
fn open(p:&Path)->Result<Owned,std::io::Error>{
 use std::os::windows::{fs::OpenOptionsExt,io::IntoRawHandle};
 // Rust supplies extended-length paths independently of the host manifest.
 // Preserve metadata-only access, share-delete and mount-point resolution.
 let file=std::fs::OpenOptions::new().access_mode(0).share_mode(7)
  .custom_flags(0x02000000).open(p)?;
 Ok(Owned(file.into_raw_handle()))
}
fn final_path(h:&Owned)->Result<PathBuf,Error>{
 let n=unsafe{GetFinalPathNameByHandleW(h.0,ptr::null_mut(),0,1)};
 if n==0{return Err(io())}let mut buf=vec![0u16;n as usize+1];
 let got=unsafe{GetFinalPathNameByHandleW(h.0,buf.as_mut_ptr(),buf.len() as u32,1)};
 if got==0{return Err(io())}if got as usize>=buf.len(){return Err(Error::Invalid("path changed while resolving"))}
 buf.truncate(got as usize);Ok(OsString::from_wide(&buf).into())
}
fn volume(path:&Path)->Result<Volume,Error>{
 // GUID prefix is ASCII, but preserve non-Unicode filename suffixes separately.
 let w:Vec<u16>=path.as_os_str().encode_wide().collect();
 let prefix:Vec<u16>="\\\\?\\Volume{".encode_utf16().collect();
 if w.len()<prefix.len() || !w[..prefix.len()].iter().zip(&prefix).all(|(a,b)| *a<=127&&*b<=127&&(*a as u8).eq_ignore_ascii_case(&(*b as u8))){return Err(Error::Invalid("local volume GUID unavailable"))}
 let end=w.iter().position(|c|*c==b'}' as u16).ok_or(Error::Invalid("invalid volume GUID"))?;
 if w.get(end+1)!=Some(&(b'\\' as u16)){return Err(Error::Invalid("invalid volume root"))}
 let root=String::from_utf16(&w[..end+2]).map_err(|_|Error::Invalid("invalid volume GUID"))?;
 Ok(Volume(root.to_ascii_lowercase()))
}
#[repr(C)]struct AttributeTag{attributes:u32,reparse_tag:u32}
fn checked_attributes(h:&Owned)->Result<u32,Error>{
 let mut info=AttributeTag{attributes:0,reparse_tag:0};
 // FileAttributeTagInfo=9; actual opened target, not a path-only metadata guess.
 if unsafe{GetFileInformationByHandleEx(h.0,9,(&mut info as *mut AttributeTag).cast(),std::mem::size_of::<AttributeTag>() as u32)}==0{return Err(io())}
 // FSCTL_GET_COMPRESSION (read-only): handles partial/unknown compression
 // state conservatively, in addition to inherited directory attribute checks.
 let mut compression=0_u16;let mut returned=0_u32;
 if unsafe{DeviceIoControl(h.0,0x0009003c,ptr::null_mut(),0,(&mut compression as *mut u16).cast(),2,&mut returned,ptr::null_mut())}==0{return Err(io())}
 if returned!=2{return Err(Error::Invalid("compression metadata unavailable"))}
 super::windows_compat::attributes(info.attributes,info.reparse_tag,compression)?;Ok(info.attributes)
}
fn checked_volume(v:&Volume)->Result<(),Error>{
 let w=wide(Path::new(&v.0))?;let mut sectors=0_u32;let mut bytes=0_u32;let mut free=0_u32;let mut total=0_u32;
 // Only geometry comes from this API. Capacity still uses the 64-bit Ex API.
 if unsafe{GetDiskFreeSpaceW(w.as_ptr(),&mut sectors,&mut bytes,&mut free,&mut total)}==0{return Err(io())}
 let mut fs=[0_u16;32];let mut flags=0_u32;
 if unsafe{GetVolumeInformationW(w.as_ptr(),ptr::null_mut(),0,ptr::null_mut(),ptr::null_mut(),&mut flags,fs.as_mut_ptr(),fs.len() as u32)}==0{return Err(io())}
 let end=fs.iter().position(|n|*n==0).ok_or(Error::Invalid("unterminated filesystem name"))?;
 let fs=String::from_utf16(&fs[..end]).map_err(|_|Error::Invalid("invalid filesystem name"))?;
 super::windows_compat::geometry(&fs,sectors,bytes,flags)?;Ok(())
}
#[derive(Default)]pub struct WindowsSampler;
impl Sampler for WindowsSampler {
 fn bind(&mut self,path:&Path)->Result<Binding,Error>{
    if !path.is_absolute(){return Err(Error::Invalid("absolute SQLite allocation path required"))}
    let canonical=match open(path) {
      Ok(h)=>{
        let attrs=checked_attributes(&h)?;let canonical=final_path(&h)?;
        if attrs&0x10==0{
          // Existing main/WAL/SHM files may be ordinary while their parent
          // would cause newly created sidecars to inherit compression/EFS.
          let parent=canonical.parent().ok_or(Error::Invalid("file has no resolved parent"))?;
          let parent=open(parent).map_err(|e|Error::Io(e.to_string()))?;
          if checked_attributes(&parent)?&0x10==0{return Err(Error::Invalid("allocation parent is not a directory"))}
        }
        canonical
      },
      Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{
        // Only the final component may be absent. Do not walk arbitrarily upward:
        // nonexistent intermediates might later become different volume mounts.
        let parent=path.parent().ok_or(Error::Invalid("missing parent"))?;
        let name=path.file_name().ok_or(Error::Invalid("missing filename"))?;
        let h=open(parent).map_err(|e|Error::Io(e.to_string()))?;
        if checked_attributes(&h)?&0x10==0{return Err(Error::Invalid("allocation parent is not a directory"))}
        final_path(&h)?.join(name)
      },Err(e)=>return Err(Error::Io(e.to_string())),
    };
    let volume=volume(&canonical)?;checked_volume(&volume)?;Ok(Binding{volume,canonical})
 }
 fn available(&mut self,v:&Volume)->Result<u64,Error>{
    // lpFreeBytesAvailableToCaller honors caller quota, unlike total free bytes.
    if volume(Path::new(&v.0))?!=*v{return Err(Error::Invalid("noncanonical volume identity"))}
    checked_volume(v)?;
    let w=wide(Path::new(&v.0))?;let mut n=0u64;
    if unsafe{GetDiskFreeSpaceExW(w.as_ptr(),&mut n,ptr::null_mut(),ptr::null_mut())}==0{return Err(io())}Ok(n)
 }
}

#[cfg(test)]
mod long_path_tests {
 use super::*;
 #[test]
 fn long_path_binding_and_free_space_match_same_volume() {
  let parent=std::env::var_os("FM_PRIVATE_READ_TEST_ROOT")
   .map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
  let base=parent.join(format!("capacity-long-{}-{}",std::process::id(),
   std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
  assert!(!base.exists());
  let mut deep=base.clone();
  while deep.as_os_str().encode_wide().count()<300 {
   deep.push("long-parent-segment-012345678901234567890123456789");
  }
  std::fs::create_dir_all(&deep).unwrap();
  let mut sampler=WindowsSampler;
  let root=sampler.bind(&base).unwrap();
  let existing=sampler.bind(&deep).unwrap();
  let missing=sampler.bind(&deep.join("future.sqlite")).unwrap();
  assert_eq!(existing.volume,root.volume);
  assert_eq!(missing.volume,root.volume);
  assert_eq!(missing.canonical,existing.canonical.join("future.sqlite"));
  sampler.available(&existing.volume).unwrap();
  let file=deep.join("present.sqlite");std::fs::write(&file,b"probe").unwrap();
  assert_eq!(sampler.bind(&file).unwrap().volume,root.volume);
 }
}
