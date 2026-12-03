//! Read-only Lertaro v5.13.1 request v12 / response v6 bridge.
//! Thin wire codec, no engine or host/service startup. Transport must be a verified QA peer.
use std::io::{self,Read,Write};
fn bad(s:&str)->io::Error{io::Error::new(io::ErrorKind::InvalidData,s)}
fn string(out:&mut Vec<u8>,s:&str){let mut n=s.len();while n>=128{out.push((n as u8)|128);n>>=7}out.push(n as u8);out.extend_from_slice(s.as_bytes())}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Query {
    pub text: String,
    pub limit: u32,
    pub exact: bool,
    pub directory: Option<fm_contracts::IndexDirectoryScope>,
    #[cfg(feature = "experimental-native-filename-index")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) native_options: Option<fm_contracts::ViewOptions>,
    #[cfg(feature = "experimental-native-filename-index")]
    #[serde(default)]
    pub(super) document_candidates: bool,
}
impl Query {
    pub(super) fn filename(text: String, limit: u32, directory: Option<fm_contracts::IndexDirectoryScope>) -> Self {
        Self { text, limit, exact: true, directory,
            #[cfg(feature = "experimental-native-filename-index")]
            native_options: None,
            #[cfg(feature = "experimental-native-filename-index")]
            document_candidates: false,
        }
    }
}
impl Query{pub fn encode(&self)->io::Result<Vec<u8>>{
 #[cfg(feature="experimental-native-filename-index")]
 if self.native_options.is_some(){return Err(bad("Native search options require the native catalog"));}
 if self.limit==0||self.limit>1000||self.text.is_empty()||self.text.len()>4096||self.text.chars().any(|c|c.is_control()){return Err(bad("invalid query budget/text"))}
 let mut p=vec![if self.directory.is_some(){240}else{5}];let path=if let Some(scope)=&self.directory{
 let f=&scope.directory;let volume=u32::try_from(f.id.volume).map_err(|_|bad("invalid directory volume"))?;let path=f.path.to_str().ok_or_else(||bad("unrepresentable directory"))?;
 if f.id.object==0||!f.path.is_absolute()||path.len()>32760||path.chars().any(char::is_control){return Err(bad("invalid directory scope"))}
 p.extend_from_slice(&volume.to_le_bytes());p.extend_from_slice(&f.id.object.to_le_bytes());Some(path)
 }else{None};p.extend_from_slice(&(self.limit as i32).to_le_bytes());p.extend_from_slice(&0i32.to_le_bytes());if let Some(path)=path{string(&mut p,path)}string(&mut p,&self.text);p.extend_from_slice(&0i32.to_le_bytes());string(&mut p,"");p.extend_from_slice(&[u8::from(self.exact),0,0]);
 let mut out=0x51504c53u32.to_le_bytes().to_vec();out.extend_from_slice(&12u32.to_le_bytes());out.extend_from_slice(&(p.len() as u32).to_le_bytes());out.extend(p);Ok(out)
}}
#[derive(Clone,Debug,PartialEq,Eq,serde::Serialize,serde::Deserialize)]pub struct Hit{pub name:String,pub path:String,pub is_dir:bool,pub drive:String,pub rank:u64,pub size:i64,pub created:u32,pub modified:u32,pub accessed:u32,pub attributes:u32,
 #[cfg(feature="experimental-native-filename-index")]
 #[serde(default, skip_serializing_if="Option::is_none")]
 pub(super) native_entry:Option<fm_contracts::Entry>,
}
struct Cursor<'a>{b:&'a[u8],p:usize}
impl<'a> Cursor<'a>{fn take(&mut self,n:usize)->io::Result<&'a[u8]>{let end=self.p.checked_add(n).filter(|v|*v<=self.b.len()).ok_or_else(||bad("truncated result"))?;let s=&self.b[self.p..end];self.p=end;Ok(s)}fn u32(&mut self)->io::Result<u32>{Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))}fn u64(&mut self)->io::Result<u64>{Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))}fn text(&mut self)->io::Result<String>{let mut n=0u32;for i in 0..5{let b=self.take(1)?[0];if i==4&&b>7{return Err(bad("oversize string varint"))}n|=((b&127)as u32)<<(i*7);if b&128==0{if n>65536{return Err(bad("string budget"))}return String::from_utf8(self.take(n as usize)?.to_vec()).map_err(|_|bad("invalid UTF8"))}}Err(bad("unterminated string"))}}
fn hit(p:&[u8])->io::Result<Hit>{let mut c=Cursor{b:p,p:0};let name=c.text()?;let path=c.text()?;let d=c.take(1)?[0];if d>1{return Err(bad("invalid bool"))}let drive=c.text()?;let rank=c.u64()?;let size=c.u64()?as i64;let created=c.u32()?;let modified=c.u32()?;let accessed=c.u32()?;let attributes=c.u32()?;if c.p!=p.len(){return Err(bad("extra result bytes"))}if path.contains('\0'){return Err(bad("invalid path"))}Ok(Hit{name,path,is_dir:d==1,drive,rank,size,created,modified,accessed,attributes,
 #[cfg(feature="experimental-native-filename-index")]
 native_entry:None,
})}
#[derive(Debug)]pub struct Answer{pub hits:Vec<Hit>,pub not_indexed:bool}
/// EOF before End is failure, not a successful partial result. End means this finite
/// response ended, NOT all index matches exhausted. No response contains a host epoch.
pub fn read_answer(r:&mut impl Read,limit:u32,mut cancelled:impl FnMut()->bool)->io::Result<Answer>{
 if limit==0||limit>1000{return Err(bad("limit"))}let mut header=false;let mut answer=Answer{hits:vec![],not_indexed:false};let mut bytes=0usize;
 loop{if cancelled(){return Err(io::Error::new(io::ErrorKind::Interrupted,"cancelled"))}let mut h=[0;9];r.read_exact(&mut h)?;if u32::from_le_bytes(h[..4].try_into().unwrap())!=0x53524c53{return Err(bad("response magic"))}let len=u32::from_le_bytes(h[5..9].try_into().unwrap())as usize;bytes=bytes.checked_add(len+9).ok_or_else(||bad("byte budget"))?;if len>256*1024||bytes>16*1024*1024{return Err(bad("response budget"))}let mut p=vec![0;len];r.read_exact(&mut p)?;
 match h[4]{255 if !header&&p==6u32.to_le_bytes()=>header=true,0 if header&&len==0=>return Ok(answer),1 if header&&!answer.not_indexed=>{if answer.hits.len()>=limit as usize{return Err(bad("result count budget"))}answer.hits.push(hit(&p)?);},3 if header&&len==0&&answer.hits.is_empty()=>answer.not_indexed=true,_=>return Err(bad("unsupported frame/version/order"))}
 }
}
pub fn exchange(s:&mut(impl Read+Write),q:&Query,cancelled:impl FnMut()->bool)->io::Result<Answer>{s.write_all(&q.encode()?)?;s.flush()?;read_answer(s,q.limit,cancelled)}
#[cfg(test)]mod tests{use super::*;
 fn frame(k:u8,p:&[u8])->Vec<u8>{let mut o=0x53524c53u32.to_le_bytes().to_vec();o.push(k);o.extend_from_slice(&(p.len()as u32).to_le_bytes());o.extend(p);o}
 #[test]fn request_is_query_only_v12(){let q=Query::filename("report".into(),10,None);let b=q.encode().unwrap();assert_eq!(&b[..4],&0x51504c53u32.to_le_bytes());assert_eq!(b[12],5);assert_eq!(u32::from_le_bytes(b[8..12].try_into().unwrap())as usize,b.len()-12);assert_eq!(&b[b.len()-3..],&[1,0,0]);}
 #[test]fn finite_empty_not_full_count_and_notindexed_separate(){let mut b=frame(255,&6u32.to_le_bytes());b.extend(frame(0,&[]));let a=read_answer(&mut &b[..],1,||false).unwrap();assert!(a.hits.is_empty()&&!a.not_indexed);let mut b=frame(255,&6u32.to_le_bytes());b.extend(frame(3,&[]));b.extend(frame(0,&[]));assert!(read_answer(&mut &b[..],1,||false).unwrap().not_indexed);}
 #[test]fn rejects_eof_unknown_version_and_oversize(){let b=frame(255,&7u32.to_le_bytes());assert!(read_answer(&mut &b[..],1,||false).is_err());let b=frame(255,&6u32.to_le_bytes());assert!(read_answer(&mut &b[..],1,||false).is_err());let b=frame(1,&[]);assert!(read_answer(&mut &b[..],1,||false).is_err());}
 #[test]fn decode_owned_hit_and_strict_payload(){let mut p=vec![];string(&mut p,"owned.txt");string(&mut p,r"C:\qa\owned.txt");p.push(0);string(&mut p,"C");p.extend(9u64.to_le_bytes());p.extend(12i64.to_le_bytes());for n in [1u32,2,3,0]{p.extend(n.to_le_bytes())}let mut b=frame(255,&6u32.to_le_bytes());b.extend(frame(1,&p));b.extend(frame(0,&[]));let a=read_answer(&mut &b[..],1,||false).unwrap();assert_eq!(a.hits[0].size,12);assert_eq!(a.hits[0].path,r"C:\qa\owned.txt");p.push(0);assert!(hit(&p).is_err());}
 #[test]fn cancellation_drops_response(){let b=frame(255,&6u32.to_le_bytes());assert_eq!(read_answer(&mut &b[..],1,||true).unwrap_err().kind(),io::ErrorKind::Interrupted);}
}
