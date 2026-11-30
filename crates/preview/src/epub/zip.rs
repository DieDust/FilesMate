//! Small EPUB-specific ZIP32 reader. No path is ever passed to the filesystem.
use super::{Error, Result, check};
use flate2::{Crc, read::DeflateDecoder};
use fm_contracts::Cancel;
use std::{collections::HashMap, io::{Read, Seek, SeekFrom}};

const MAX_FILE: u64 = 128 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
const MAX_DIRECTORY: usize = 2 * 1024 * 1024;
pub(super) const TOTAL: usize = 4 * 1024 * 1024;
const MAX_PACKED_PART: u32 = 2 * 1024 * 1024;
struct Part { flags:u16, method:u16, crc:u32, packed:u32, size:u32, local:u64, regular:bool }
pub(super) struct Archive<'a,R> { source:&'a mut R, parts:HashMap<String,Part>, end:u64, remaining:usize }
fn u16at(b:&[u8],i:usize)->u16 { u16::from_le_bytes([b[i],b[i+1]]) }
fn u32at(b:&[u8],i:usize)->u32 { u32::from_le_bytes([b[i],b[i+1],b[i+2],b[i+3]]) }
pub(super) fn safe(path:&str)->bool {
    !path.is_empty() && path.len()<=1024 && !path.contains(['\\',':']) && !path.chars().any(char::is_control)
        && path.split('/').all(|s| !matches!(s,""|"."|".."))
}
impl<'a,R:Read+Seek> Archive<'a,R> {
    pub fn new(source:&'a mut R,cancel:&Cancel)->Result<Self> {
        check(cancel)?;
        let len=source.seek(SeekFrom::End(0))?;
        if len>MAX_FILE {return Err(Error::Limit)} if len<22 {return Err(Error::Invalid)}
        let tail_len=len.min(65557) as usize;
        source.seek(SeekFrom::End(-(tail_len as i64)))?;
        let mut tail=vec![0;tail_len];source.read_exact(&mut tail)?;
        let e=(0..=tail_len-22).rev().find(|&i|tail[i..i+4]==*b"PK\x05\x06" && i+22+u16at(&tail,i+20) as usize==tail_len).ok_or(Error::Invalid)?;
        if u16at(&tail,e+4)!=0||u16at(&tail,e+6)!=0||u16at(&tail,e+8)!=u16at(&tail,e+10) {return Err(Error::Unsupported)}
        let count=u16at(&tail,e+10) as usize;let bytes=u32at(&tail,e+12) as usize;let end=u32at(&tail,e+16) as u64;
        if count>MAX_ENTRIES||bytes>MAX_DIRECTORY {return Err(Error::Limit)}
        if end+bytes as u64!=len-tail_len as u64+e as u64{return Err(Error::Invalid)}
        source.seek(SeekFrom::Start(end))?;let mut dir=vec![0;bytes];source.read_exact(&mut dir)?;
        let mut parts=HashMap::with_capacity(count);let mut p=0;
        for _ in 0..count {
            check(cancel)?;
            if p+46>bytes||dir[p..p+4]!=*b"PK\x01\x02" {return Err(Error::Invalid)}
            let n=u16at(&dir,p+28) as usize;
            let next=p+46+n+u16at(&dir,p+30) as usize+u16at(&dir,p+32) as usize;
            if next>bytes||n>1024||n==0||u16at(&dir,p+34)!=0 {return Err(Error::Invalid)}
            let name=std::str::from_utf8(&dir[p+46..p+46+n]).map_err(|_|Error::Unsupported)?;
            if !safe(name.strip_suffix('/').unwrap_or(name)){return Err(Error::Invalid)}
            let mode=u32at(&dir,p+38);let typ=(mode>>16)&0xf000;
            let part=Part{flags:u16at(&dir,p+8),method:u16at(&dir,p+10),crc:u32at(&dir,p+16),packed:u32at(&dir,p+20),size:u32at(&dir,p+24),local:u32at(&dir,p+42) as u64,regular:!name.ends_with('/')&&mode&0x10==0&&matches!(typ,0|0x8000)};
            if part.local+30+n as u64+u64::from(part.packed)>end||parts.insert(name.to_string(),part).is_some(){return Err(Error::Invalid)}
            p=next;
        }
        if p!=bytes{return Err(Error::Invalid)}
        Ok(Self{source,parts,end,remaining:TOTAL})
    }
    pub fn contains(&self,name:&str)->bool{self.parts.contains_key(name)}
    pub fn read(&mut self,name:&str,max:usize,cancel:&Cancel)->Result<Vec<u8>>{
        check(cancel)?;let p=self.parts.get(name).ok_or(Error::Invalid)?;
        if p.flags&(1|64|8192)!=0{return Err(Error::Protected)}
        if !p.regular{return Err(Error::Invalid)}
        if !matches!(p.method,0|8)||p.flags & !(0x800|8|6)!=0{return Err(Error::Unsupported)}
        if p.size as usize>max.min(self.remaining)||p.packed>MAX_PACKED_PART{return Err(Error::Limit)}
        self.source.seek(SeekFrom::Start(p.local))?;let mut h=[0;30];self.source.read_exact(&mut h)?;
        let n=u16at(&h,26) as usize;let x=u16at(&h,28) as usize;
        if h[..4]!=*b"PK\x03\x04"||u16at(&h,6)!=p.flags||u16at(&h,8)!=p.method||n!=name.len()||p.local+30+(n+x) as u64+u64::from(p.packed)>self.end{return Err(Error::Invalid)}
        if p.flags&8==0&&(u32at(&h,14)!=p.crc||u32at(&h,18)!=p.packed||u32at(&h,22)!=p.size){return Err(Error::Invalid)}
        let mut local_name=vec![0;n];self.source.read_exact(&mut local_name)?;
        if local_name!=name.as_bytes(){return Err(Error::Invalid)}
        self.source.seek(SeekFrom::Current(x as i64))?;
        let bounded=(&mut *self.source).take(u64::from(p.packed));
        let out=if p.method==0{
            if p.size!=p.packed{return Err(Error::Invalid)}
            inflate(bounded,p.size as usize,cancel)?
        } else {
            let mut stream=DeflateDecoder::new(bounded);
            let bytes=inflate(&mut stream,p.size as usize,cancel)?;
            if stream.total_in()!=u64::from(p.packed){return Err(Error::Invalid)}
            bytes
        };
        let mut crc=Crc::new();crc.update(&out);
        if crc.sum()!=p.crc{return Err(Error::Invalid)}
        self.remaining-=out.len();Ok(out)
    }
}
fn inflate(mut r:impl Read,size:usize,cancel:&Cancel)->Result<Vec<u8>>{
    let mut bytes=Vec::with_capacity(size.min(65536));let mut chunk=[0;8192];
    loop {check(cancel)?;let n=r.read(&mut chunk)?;if n==0{break}if bytes.len()+n>size{return Err(Error::Invalid)}bytes.extend_from_slice(&chunk[..n]);}
    if bytes.len()!=size{return Err(Error::Invalid)} Ok(bytes)
}
