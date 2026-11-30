//! Minimal synchronous, read-only Windows single-name directory-relative I/O.
//! Never accepts an absolute name, a stream, a separator, or an open-by-ID.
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
    fn NtQueryDirectoryFile(file:*mut c_void,event:*mut c_void,apc:*mut c_void,context:*mut c_void,status:*mut IoStatus,buffer:*mut c_void,length:u32,class:u32,single:u8,name:*const UnicodeString,restart:u8)->i32;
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
    if info.attributes&0x400!=0 {return Err(io::Error::other(super::PolicyRefusal::Reparse));}
    if info.attributes&0x10==0 && info.links!=1 {return Err(io::Error::other(super::PolicyRefusal::Hardlink));}
    Ok(info)
}
pub(super) fn open(parent:&File,name:&OsStr,share:u32)->io::Result<File> {
    let text=name.to_str().ok_or_else(||io::Error::other("Private component must be Unicode"))?;
    if text.is_empty() || text=="." || text==".." || text.ends_with([' ','.']) || text.chars().any(|c|c<' ' || "\\/:*?\"<>|".contains(c)) || super::reserved_component(text) {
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
pub(super) fn inspect(file:&File,path:&std::path::Path)->io::Result<Entry> {
    let i=info(file)?;
    let ticks=|t:[u32;2]|((u64::from(t[1])<<32)|u64::from(t[0])).checked_sub(116_444_736_000_000_000).map(|t|t/10_000);
    Ok(Entry{
        file:LocatedFile{id:FileId{volume:u64::from(i.volume),object:(u64::from(i.index_high)<<32)|u64::from(i.index_low)},path:path.to_path_buf()},
        name:path.file_name().unwrap_or(path.as_os_str()).to_str().ok_or_else(||io::Error::other("Private name is not Unicode"))?.to_owned(),
        is_dir:i.attributes&0x10!=0,is_link:false,size:(u64::from(i.size_high)<<32)|u64::from(i.size_low),modified_ms:ticks(i.written).unwrap_or(0),
        details:EntryDetails{verification:EntryVerification::HandleVerified,created_ms:ticks(i.created),accessed_ms:ticks(i.accessed),attributes:Some(i.attributes)},
    })
}
pub(super) fn next_name(file:&File)->io::Result<Option<std::ffi::OsString>> {
    use std::os::windows::ffi::OsStringExt;
    let i=info(file)?;
    if i.attributes&0x10==0 {return Err(io::Error::other("Private enumeration requires a directory"));}
    // Aligned, bounded FILE_NAMES_INFORMATION, one complete name per call.
    let mut storage=vec![0u64;8192];let mut status=IoStatus::default();
    let result=unsafe{NtQueryDirectoryFile(file.as_raw_handle(),ptr::null_mut(),ptr::null_mut(),ptr::null_mut(),&mut status,storage.as_mut_ptr().cast(),65536,12,1,ptr::null(),0)};
    if result as u32==0x80000006 {return Ok(None);}
    if result!=0 {return Err(nt_error(result));}
    if status.information<12 || status.information>65536 {return Err(io::Error::other("Private enumeration returned incomplete information"));}
    let bytes=unsafe{std::slice::from_raw_parts(storage.as_ptr().cast::<u8>(),status.information)};
    let n=u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    if n==0 || n%2!=0 || n>status.information-12 || bytes[0..4]!=[0,0,0,0] {return Err(io::Error::other("Private enumeration returned an invalid name record"));}
    let name=bytes[12..12+n].chunks_exact(2).map(|b|u16::from_le_bytes([b[0],b[1]])).collect::<Vec<_>>();
    Ok(Some(std::ffi::OsString::from_wide(&name)))
}
