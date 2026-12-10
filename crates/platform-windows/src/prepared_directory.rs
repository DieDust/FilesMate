//! Temporary no-follow root preparation, never active browse authority.
//! Private handles survive exactly until promotion/cancel. No raw handle export.
use fm_contracts::{Cancel,ReadGuard,file_reads};
use std::path::{Path,PathBuf,Component,Prefix};
use std::os::windows::fs::OpenOptionsExt;
use std::{ffi::{c_void, OsStr}, fs::File, io, os::windows::{ffi::OsStrExt, io::{AsRawHandle, FromRawHandle}}, ptr};
use fm_contracts::{Entry, EntryDetails, EntryVerification, FileId, LocatedFile};
#[repr(C)]
struct UnicodeString { length:u16, maximum_length:u16, buffer:*const u16 }
#[repr(C)]
struct ObjectAttributes { length:u32, root:*mut c_void, name:*const UnicodeString, attributes:u32, security:*mut c_void, quality:*mut c_void }
#[repr(C)]
#[derive(Default)]
struct IoStatus { status:usize, information:usize }
#[repr(C)]
#[derive(Default)]
struct Info { attributes:u32, created:[u32;2], accessed:[u32;2], written:[u32;2], volume:u32, size_high:u32, size_low:u32, links:u32, index_high:u32, index_low:u32 }
#[link(name="ntdll")]
unsafe extern "system" {
    fn NtCreateFile(out:*mut *mut c_void,access:u32,object:*const ObjectAttributes,status:*mut IoStatus,allocation:*const i64,attributes:u32,share:u32,disposition:u32,options:u32,ea:*const c_void,ea_length:u32)->i32;
    fn RtlNtStatusToDosError(status:i32)->u32;
}
#[link(name="kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandle(file:*mut c_void,info:*mut Info)->i32;
    fn GetFileType(file:*mut c_void)->u32;
}
fn nt_error(status:i32)->io::Error {io::Error::from_raw_os_error(unsafe{RtlNtStatusToDosError(status)} as i32)}
fn info(file:&File)->io::Result<Info> {
    if unsafe{GetFileType(file.as_raw_handle())}!=1 {return Err(io::Error::other("Private object is not a disk file"));}
    let mut info=Info::default();
    if unsafe{GetFileInformationByHandle(file.as_raw_handle(),&mut info)}==0 {return Err(io::Error::last_os_error());}
    if info.attributes&0x400!=0 {return Err(io::Error::other("Private read rejects reparse components"));}
    if info.attributes&0x10==0 && info.links!=1 {return Err(io::Error::other("Private read rejects hard-link aliases"));}
    Ok(info)
}
fn open(parent:&File,name:&OsStr,share:u32)->io::Result<File> {
    let text=name.to_str().ok_or_else(||io::Error::other("Private component must be Unicode"))?;
    if text.is_empty() || text=="." || text==".." || text.ends_with([' ','.']) || text.chars().any(|c|c<' ' || "\\/:*?\"<>|".contains(c)) || reserved_component(text) {
        return Err(io::Error::other("Invalid private relative component"));
    }
    info(parent)?; // The parent itself may have acquired a reparse tag since admission.
    let wide=name.encode_wide().collect::<Vec<_>>();
    let length=u16::try_from(wide.len().checked_mul(2).ok_or_else(||io::Error::other("Private component length overflow"))?).map_err(io::Error::other)?;
    let name=UnicodeString{length,maximum_length:length,buffer:wide.as_ptr()};
    let object=ObjectAttributes{length:std::mem::size_of::<ObjectAttributes>() as u32,root:parent.as_raw_handle(),name:&name,attributes:0x40|0x1000,security:ptr::null_mut(),quality:ptr::null_mut()};
    let mut status=IoStatus::default();let mut handle=ptr::null_mut();
    // FILE_OPEN only; SYNCHRONIZE|READ_ATTRIBUTES|READ_DATA/LIST_DIRECTORY.
    // OBJ_DONT_REPARSE rejects reparsing; OPEN_REPARSE_POINT also makes the final
    // reparse object observable without following it. Successful handles are checked.
    let result=unsafe{NtCreateFile(&mut handle,0x00100081,&object,&mut status,ptr::null(),0,share,1,0x00200000|0x20,ptr::null(),0)};
    if result!=0 {return Err(nt_error(result));}
    if handle.is_null() || handle as isize == -1 {return Err(io::Error::other("Private open returned no handle"));}
    let file=unsafe{File::from_raw_handle(handle)};
    info(&file)?;
    Ok(file)
}
fn inspect(file:&File,path:&std::path::Path)->io::Result<Entry> {
    let i=info(file)?;
    let ticks=|t:[u32;2]|((u64::from(t[1])<<32)|u64::from(t[0])).checked_sub(116_444_736_000_000_000).map(|t|t/10_000);
    Ok(Entry{
        file:LocatedFile{id:FileId{volume:u64::from(i.volume),object:(u64::from(i.index_high)<<32)|u64::from(i.index_low)},path:path.to_path_buf()},
        name:path.file_name().unwrap_or(path.as_os_str()).to_str().ok_or_else(||io::Error::other("Private name is not Unicode"))?.to_owned(),
        is_dir:i.attributes&0x10!=0,is_link:false,size:(u64::from(i.size_high)<<32)|u64::from(i.size_low),modified_ms:ticks(i.written).unwrap_or(0),
        details:EntryDetails{verification:EntryVerification::HandleVerified,created_ms:ticks(i.created),accessed_ms:ticks(i.accessed),attributes:Some(i.attributes)},
    })
}

fn reserved_component(s:&str)->bool {let stem=s.split('.').next().unwrap_or("").to_ascii_uppercase();matches!(stem.as_str(),"CON"|"PRN"|"AUX"|"NUL")||((stem.starts_with("COM")||stem.starts_with("LPT"))&&stem.len()==4&&matches!(stem.as_bytes()[3],b'1'..=b'9'))}
#[link(name="kernel32")]
unsafe extern "system"{fn GetFinalPathNameByHandleW(file:*mut c_void,path:*mut u16,length:u32,flags:u32)->u32;}
fn spelling(file:&File,path:&Path)->io::Result<()> {
 // Fast stack buffer covers >99.9% of Windows paths without 64 KiB heap allocs per component.
 let mut stack=[0u16;512];
 let mut heap=Vec::new();
 let n=unsafe{GetFinalPathNameByHandleW(file.as_raw_handle(),stack.as_mut_ptr(),stack.len() as u32,0)};
 if n==0{return Err(io::Error::last_os_error())}
 let slice: &[u16] = if (n as usize) < stack.len() {
  &stack[..n as usize]
 } else {
  if n as usize >= 32768 {return Err(io::Error::other("prepared directory spelling exceeds bound"))}
  heap.resize(n as usize + 1, 0u16);
  let n2=unsafe{GetFinalPathNameByHandleW(file.as_raw_handle(),heap.as_mut_ptr(),heap.len() as u32,0)};
  if n2==0{return Err(io::Error::last_os_error())}
  if n2 as usize >= heap.len(){return Err(io::Error::other("prepared directory spelling exceeds bound"))}
  &heap[..n2 as usize]
 };
 let actual=String::from_utf16(slice).map_err(io::Error::other)?;
 let actual=actual.strip_prefix(r"\\?\").unwrap_or(&actual);
 let expected=path.to_str().ok_or_else(||io::Error::other("prepared directory path must be Unicode"))?;
 if !actual.eq_ignore_ascii_case(expected){return Err(io::Error::other("prepared directory handle spelling changed or aliased"))}Ok(())
}
/// Not Clone. Pins precede the read registration in drop order.
pub struct PreparedDirectory{pins:Vec<File>,chain:Vec<LocatedFile>,entry:Entry,read:ReadGuard}
impl PreparedDirectory{
 pub fn entry(&self)->&Entry{&self.entry}
 pub fn cancelled(&self)->bool{self.read.cancel.is_cancelled()}
 pub fn verify(&self)->io::Result<()> {
  if self.cancelled(){return Err(io::Error::other("prepared directory cancelled"))}
  for (pin,expected) in self.pins.iter().zip(&self.chain){let e=inspect(pin,&expected.path)?;
   if !e.is_dir||e.file.id!=expected.id{return Err(io::Error::other("prepared directory identity changed"))}spelling(pin,&expected.path)?;
  }
  if self.cancelled(){return Err(io::Error::other("prepared directory cancelled"))}Ok(())
 }
}
/// LIST_DIRECTORY access is acquired before Ready, not inferred from metadata.
/// Only exact local absolute non-volume-root paths are supported in this opt-in
/// preparation path. Legacy directory inspection is not changed.
pub fn prepare_directory(path:&Path,expected:Option<FileId>,cancel:&Cancel)->io::Result<PreparedDirectory>{
 let text=path.to_str().ok_or_else(||io::Error::other("prepared directory path must be Unicode"))?;
 if text.split(['\\','/']).any(|s|s=="."||s==".."){return Err(io::Error::other("prepared path contains dot component"))}
 let mut parts=path.components();if !matches!(parts.next(),Some(Component::Prefix(p))if matches!(p.kind(),Prefix::Disk(_)))||!matches!(parts.next(),Some(Component::RootDir))||parts.clone().next().is_none(){return Err(io::Error::other("prepared directory requires a local absolute non-root path"))}
 if parts.clone().any(|p|!matches!(p,Component::Normal(_))){return Err(io::Error::other("invalid prepared directory path component"))}
 let read=file_reads().enter(path,false,cancel).map_err(io::Error::other)?;
 let mut pins=Vec::<File>::new();let mut chain=Vec::new();let mut built=PathBuf::new();
 for part in path.components(){built.push(part.as_os_str());if matches!(part,Component::Prefix(_)){continue}
  if read.cancel.is_cancelled(){return Err(io::Error::other("prepared directory cancelled"))}
  let file=if let Some(parent)=pins.last(){let Component::Normal(name)=part else{return Err(io::Error::other("invalid relative component"))};open(parent,name,1)?}
   else{std::fs::OpenOptions::new().access_mode(0x00100081).share_mode(1).custom_flags(0x02000000|0x00200000).open(&built)?};
  let entry=inspect(&file,&built)?;if !entry.is_dir{return Err(io::Error::other("prepared component is not a directory"))}spelling(&file,&built)?;chain.push(entry.file);pins.push(file);
 }
 let entry=inspect(pins.last().ok_or_else(||io::Error::other("missing prepared root"))?,path)?;
 if expected.is_some_and(|id|id!=entry.file.id){return Err(io::Error::other("prepared directory expected identity mismatch"))}
 let prepared=PreparedDirectory{pins,chain,entry,read};prepared.verify()?;Ok(prepared)
}
