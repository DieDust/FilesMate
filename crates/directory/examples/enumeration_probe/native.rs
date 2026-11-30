//! Experimental NTFS directory snapshots. Not a replacement for verified Entry.
//! Only the isolated feasibility example imports this module.
use fm_contracts::{Cancel, Entry, EntryDetails, FileId};
use std::{ffi::{c_void, OsString}, fs::{File, OpenOptions}, io, os::windows::{ffi::{OsStrExt, OsStringExt}, fs::OpenOptionsExt, io::AsRawHandle}, path::{Path, PathBuf}};

const BYTES: usize = 65536;
const HEADER: usize = 104;
#[link(name="kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandleEx(file:*mut c_void,class:i32,buffer:*mut c_void,size:u32)->i32;
    fn GetVolumeInformationByHandleW(file:*mut c_void,name:*mut u16,name_len:u32,serial:*mut u32,max_component:*mut u32,flags:*mut u32,fs:*mut u16,fs_len:u32)->i32;
    fn GetDriveTypeW(root:*const u16)->u32;
    fn GetFinalPathNameByHandleW(file:*mut c_void,path:*mut u16,size:u32,flags:u32)->u32;
    fn GetProcessTimes(process:*mut c_void,created:*mut u64,exited:*mut u64,kernel:*mut u64,user:*mut u64)->i32;
    fn GetCurrentProcess()->*mut c_void;
}
pub fn process_cpu_ms()->f64 {
    let (mut c,mut e,mut k,mut u)=(0,0,0,0);
    assert_ne!(unsafe{GetProcessTimes(GetCurrentProcess(),&mut c,&mut e,&mut k,&mut u)},0);
    (k+u) as f64/10000.
}
fn invalid(message:&str)->io::Error {io::Error::new(io::ErrorKind::InvalidData,message)}
fn stopped(cancel:&Cancel)->io::Result<()> {
    if cancel.is_cancelled(){Err(io::Error::new(io::ErrorKind::Interrupted,"snapshot cancelled"))}else{Ok(())}
}
fn time(ticks:u64)->Option<u64>{ticks.checked_sub(116_444_736_000_000_000).map(|v|v/10000)}

/// Times/size/attributes belong to a directory record; they are not promised to
/// equal a later handle query. There is deliberately no Into<Entry/LocatedFile>.
#[derive(Clone,Debug)]
pub struct SnapshotRecord {
    pub path:PathBuf,
    pub name:String,
    pub id:FileId,
    pub is_dir:bool,
    pub is_link:bool,
    pub size:u64,
    pub modified_ms:u64,
    pub details:EntryDetails,
}
#[derive(Clone,Copy,Default,Debug)]
pub struct Stats {pub calls:usize,pub rows:usize,pub max_buffer_bytes:usize}
pub struct Reader {
    file:File,
    root:Entry,
    buffer:Box<[u64;BYTES/8]>,
    offset:Option<usize>,
    done:bool,
    cancel:Cancel,
    pub stats:Stats,
}
impl Reader {
    pub fn open(root:&Entry,cancel:&Cancel)->io::Result<Self> {
        stopped(cancel)?;
        if !root.is_dir || root.is_link {return Err(io::Error::new(io::ErrorKind::Unsupported,"prototype refuses reparse/non-directory roots"));}
        let path:Vec<u16>=root.file.path.as_os_str().encode_wide().collect();
        if path.len()<3 || path[1]!=b':' as u16 || path[2]!=b'\\' as u16 {
            return Err(io::Error::new(io::ErrorKind::Unsupported,"prototype is restricted to absolute local drive paths"));
        }
        let drive=[path[0],path[1],path[2],0];
        if unsafe{GetDriveTypeW(drive.as_ptr())}!=3 {return Err(io::Error::new(io::ErrorKind::Unsupported,"prototype requires a fixed local drive"));}
        let file=OpenOptions::new().access_mode(1).share_mode(3).custom_flags(0x02200000).open(&root.file.path)?;
        if fm_platform_windows::identity(&file)?!=root.file.id {return Err(invalid("directory identity changed before enumeration"));}
        // The resolved handle path, not only the input drive letter, must be local.
        let mut resolved=vec![0u16;32768];
        let n=unsafe{GetFinalPathNameByHandleW(file.as_raw_handle(),resolved.as_mut_ptr(),resolved.len() as u32,0)} as usize;
        if n==0{return Err(io::Error::last_os_error());}
        if n>=resolved.len() || n<7 || resolved[..4]!=[92,92,63,92] || resolved[5]!=58 || resolved[6]!=92 {
            return Err(io::Error::new(io::ErrorKind::Unsupported,"resolved root is not a local DOS drive path"));
        }
        let resolved_drive=[resolved[4],58,92,0];
        if unsafe{GetDriveTypeW(resolved_drive.as_ptr())}!=3 {return Err(io::Error::new(io::ErrorKind::Unsupported,"resolved root is not a fixed local drive"));}
        let mut fs=[0u16;64];let mut serial=0;
        if unsafe{GetVolumeInformationByHandleW(file.as_raw_handle(),std::ptr::null_mut(),0,&mut serial,std::ptr::null_mut(),std::ptr::null_mut(),fs.as_mut_ptr(),fs.len() as u32)}==0 {return Err(io::Error::last_os_error());}
        let name=String::from_utf16_lossy(&fs[..fs.iter().position(|c|*c==0).unwrap_or(fs.len())]);
        if name!="NTFS" || serial as u64!=root.file.id.volume {return Err(io::Error::new(io::ErrorKind::Unsupported,"prototype requires matching NTFS volume identity"));}
        Ok(Self{file,root:root.clone(),buffer:Box::new([0;BYTES/8]),offset:None,done:false,cancel:cancel.clone(),stats:Stats{max_buffer_bytes:BYTES,..Default::default()}})
    }
    pub fn next(&mut self)->io::Result<Option<SnapshotRecord>> {
        loop {
            stopped(&self.cancel)?;
            if self.done{return Ok(None);}
            if self.offset.is_none(){
                self.buffer.fill(0);
                let class=if self.stats.calls==0{11}else{10};
                self.stats.calls+=1;
                if unsafe{GetFileInformationByHandleEx(self.file.as_raw_handle(),class,self.buffer.as_mut_ptr().cast(),BYTES as u32)}==0 {
                    let error=io::Error::last_os_error();
                    if error.raw_os_error()==Some(18){self.done=true;return Ok(None);}
                    return Err(error);
                }
                self.offset=Some(0);
            }
            let bytes=unsafe{std::slice::from_raw_parts(self.buffer.as_ptr().cast::<u8>(),BYTES)};
            let (row,next)=decode(bytes,self.offset.unwrap(),&self.root.file.path,self.root.file.id.volume)?;
            self.offset=next;
            if let Some(row)=row {self.stats.rows+=1;return Ok(Some(row));}
        }
    }
    pub fn verify_root(&self)->io::Result<()> {
        stopped(&self.cancel)?;
        if fm_platform_windows::identity(&self.file)?!=self.root.file.id {return Err(invalid("enumeration root handle changed"));}
        fm_platform_windows::verify(&self.root.file)
    }
}
fn decode(bytes:&[u8],offset:usize,root:&Path,volume:u64)->io::Result<(Option<SnapshotRecord>,Option<usize>)> {
    if offset%8!=0 || offset>bytes.len() || bytes.len()-offset<HEADER {return Err(invalid("unaligned/truncated directory record"));}
    let b=&bytes[offset..];
    let u32_at=|n:usize|u32::from_le_bytes(b[n..n+4].try_into().unwrap());
    let u64_at=|n:usize|u64::from_le_bytes(b[n..n+8].try_into().unwrap());
    let step=u32_at(0) as usize;let len=u32_at(60) as usize;
    if step!=0 && (step<HEADER || step%8!=0 || step>b.len()-HEADER) {return Err(invalid("invalid directory next offset"));}
    let bound=if step==0{b.len()}else{step};
    if len==0 || len%2!=0 || len>bound-HEADER {return Err(invalid("invalid UTF-16 filename length"));}
    let wide=b[HEADER..HEADER+len].chunks_exact(2).map(|v|u16::from_le_bytes([v[0],v[1]])).collect::<Vec<_>>();
    let next=if step==0{None}else{Some(offset+step)};
    if wide==[46] || wide==[46,46] {return Ok((None,next));}
    if wide.iter().any(|v|[0,47,92,58].contains(v)) {return Err(invalid("directory filename escapes parent"));}
    let object=u64_at(96);let size=u64_at(40);let attrs=u32_at(56);
    if object==0 || size>i64::MAX as u64 {return Err(invalid("missing file identity or invalid size"));}
    let name=OsString::from_wide(&wide);
    Ok((Some(SnapshotRecord{path:root.join(&name),name:name.to_string_lossy().into_owned(),id:FileId{volume,object},is_dir:attrs&0x10!=0,is_link:attrs&0x400!=0,size,modified_ms:time(u64_at(24)).unwrap_or(0),details:EntryDetails{verification:fm_contracts::EntryVerification::DirectorySnapshot,created_ms:time(u64_at(8)),accessed_ms:time(u64_at(16)),attributes:Some(attrs)}}),next))
}
/// One selected/visible item becomes exact only after matching the captured ID.
/// A same-path replacement is an error, never rebound to the replacement.
pub fn verify_current(path:&Path,expected:FileId,cancel:&Cancel)->io::Result<Entry>{
    stopped(cancel)?;
    let current=fm_platform_windows::inspect(path)?;
    if current.file.id!=expected{return Err(invalid("snapshot identity no longer matches current file"));}
    stopped(cancel)?;
    Ok(current)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn record(name:&[u16],id:u64)->Vec<u8>{
        let mut b=vec![0;HEADER+name.len()*2];b[60..64].copy_from_slice(&(name.len() as u32*2).to_le_bytes());b[96..104].copy_from_slice(&id.to_le_bytes());
        for (i,c) in name.iter().enumerate(){b[HEADER+2*i..HEADER+2*i+2].copy_from_slice(&c.to_le_bytes());}b
    }
    #[test] fn rejects_truncation_offsets_missing_identity_and_parent_escape(){
        for n in [0,1,HEADER-1]{assert!(decode(&vec![0;n],0,Path::new("E:\\fixture"),7).is_err());}
        let mut b=record(&[97],9);b[0..4].copy_from_slice(&8u32.to_le_bytes());assert!(decode(&b,0,Path::new("E:\\fixture"),7).is_err());
        for name in [vec![47,97],vec![97,0],vec![92,97],vec![97,58]]{assert!(decode(&record(&name,9),0,Path::new("E:\\fixture"),7).is_err());}
        assert!(decode(&record(&[97],0),0,Path::new("E:\\fixture"),7).is_err());
    }
    #[test] fn retains_real_file_id_utf16_and_reparse_attribute_without_following(){
        let mut b=record(&[0xD800,97],0x123456789AB);b[56..60].copy_from_slice(&0x410u32.to_le_bytes());
        let (v,next)=decode(&b,0,Path::new("E:\\fixture"),42).unwrap();let v=v.unwrap();assert_eq!(v.id,FileId{volume:42,object:0x123456789AB});assert!(v.is_dir&&v.is_link);assert!(next.is_none());
        assert_eq!(v.path.file_name().unwrap().encode_wide().collect::<Vec<_>>(),vec![0xD800,97]);
    }
}
