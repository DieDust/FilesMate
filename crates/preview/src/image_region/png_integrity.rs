//! Strict PNG transport/scanline integrity, not a second resident image decoder.
//! WIC may return S_OK with fabricated zero pixels for malformed IDAT. Validate
//! the encoded stream before accepting WIC output, never infer damage from RGB.
use std::io::{self,Read,Seek,SeekFrom};
use flate2::{Crc,Decompress,FlushDecompress,Status};
const BLOCK:usize=64*1024;
fn bad(reason:&str)->io::Error{io::Error::new(io::ErrorKind::InvalidData,format!("PNG数据损坏或不完整：{reason}"))}
fn exact(r:&mut impl Read,bytes:&mut[u8])->io::Result<()>{r.read_exact(bytes).map_err(|e|if e.kind()==io::ErrorKind::UnexpectedEof{bad("数据截断")}else{e})}
#[derive(Clone,Copy,Default)]struct Pass{bytes:u64,rows:u64}
struct Rows{passes:[Pass;7],pass:usize,offset:u64}
impl Rows{
 fn new(h:&[u8;13])->io::Result<Self>{
  let w=u32::from_be_bytes(h[..4].try_into().unwrap());let height=u32::from_be_bytes(h[4..8].try_into().unwrap());super::model::source(w,height)?;
  let depth=h[8];let channels=match h[9]{0 if matches!(depth,1|2|4|8|16)=>1,2 if matches!(depth,8|16)=>3,3 if matches!(depth,1|2|4|8)=>1,4 if matches!(depth,8|16)=>2,6 if matches!(depth,8|16)=>4,_=>return Err(bad("无效位深或颜色类型"))};
  if h[10]!=0||h[11]!=0||h[12]>1{return Err(bad("无效压缩、滤波或交错方法"));}
  let mut passes=[Pass::default();7];
  let layout=if h[12]==0{[(0,0,1,1),(0,0,0,0),(0,0,0,0),(0,0,0,0),(0,0,0,0),(0,0,0,0),(0,0,0,0)]}else{[(0,0,8,8),(4,0,8,8),(0,4,4,8),(2,0,4,4),(0,2,2,4),(1,0,2,2),(0,1,1,2)]};
  for(i,(x,y,dx,dy))in layout.into_iter().enumerate(){if dx==0||w<=x||height<=y{continue;}let width=u64::from((w-x).div_ceil(dx));let rows=u64::from((height-y).div_ceil(dy));passes[i]=Pass{bytes:(width*channels*u64::from(depth)).div_ceil(8)+1,rows};}
  Ok(Self{passes,pass:0,offset:0})
 }
 fn advance(&mut self){while self.pass<7&&self.passes[self.pass].rows==0{self.pass+=1;}}
 fn accept(&mut self,mut data:&[u8])->io::Result<()>{
  while !data.is_empty(){self.advance();if self.pass==7{return Err(bad("扫描行超过声明尺寸"));}let p=&mut self.passes[self.pass];if self.offset==0&&data[0]>4{return Err(bad("无效扫描行滤波标记"));}let n=(p.bytes-self.offset).min(data.len()as u64)as usize;self.offset+=n as u64;data=&data[n..];if self.offset==p.bytes{p.rows-=1;self.offset=0;}}
  Ok(())
 }
 fn complete(&mut self)->bool{self.advance();self.pass==7&&self.offset==0}
}
struct Inflate{decoder:Decompress,rows:Rows,ended:bool,out:Box<[u8;BLOCK]>}
impl Inflate{
 fn new(rows:Rows)->Self{Self{decoder:Decompress::new(true),rows,ended:false,out:Box::new([0;BLOCK])}}
 fn input(&mut self,mut input:&[u8])->io::Result<()>{
  if self.ended&&!input.is_empty(){return Err(bad("IDAT在压缩流结束后仍有数据"));}
  while !input.is_empty(){let before_in=self.decoder.total_in();let before_out=self.decoder.total_out();let status=self.decoder.decompress(input,&mut*self.out,FlushDecompress::None).map_err(|e|bad(&format!("IDAT解压校验失败：{e}")))?;let consumed=(self.decoder.total_in()-before_in)as usize;let produced=(self.decoder.total_out()-before_out)as usize;self.rows.accept(&self.out[..produced])?;input=&input[consumed..];
   if status==Status::StreamEnd{self.ended=true;if !input.is_empty(){return Err(bad("IDAT压缩流尾部多余数据"));}break;}
   if consumed==0&&produced==0{return Err(bad("IDAT解压未取得进展"));}
  }Ok(())
 }
 fn finish(&mut self)->io::Result<()>{
  while !self.ended{let before=self.decoder.total_out();let status=self.decoder.decompress(&[],&mut*self.out,FlushDecompress::Finish).map_err(|e|bad(&format!("IDAT结束校验失败：{e}")))?;let n=(self.decoder.total_out()-before)as usize;self.rows.accept(&self.out[..n])?;if status==Status::StreamEnd{self.ended=true;}else if n==0{return Err(bad("IDAT压缩流未完整结束"));}}
  if !self.rows.complete(){return Err(bad("像素扫描行未完整填充"));}Ok(())
 }
}
pub(super)fn verify(source:&mut(impl Read+Seek))->io::Result<bool>{
 source.seek(SeekFrom::Start(0))?;
 let result=verify_inner(source);let reset=source.seek(SeekFrom::Start(0));match(result,reset){(Err(e),_)=>Err(e),(Ok(_),Err(e))=>Err(e),(Ok(png),Ok(_))=>Ok(png)}
}
fn verify_inner(r:&mut impl Read)->io::Result<bool>{
 let mut signature=[0;8];let mut used=0;
 while used<8{let n=r.read(&mut signature[used..])?;if n==0{return Ok(false);}used+=n;}
 if signature!=*b"\x89PNG\r\n\x1a\n"{return Ok(false);}
 let mut input=Box::new([0;BLOCK]);let mut inflate:Option<Inflate>=None;let mut idat=false;let mut closed=false;let mut palette=false;let mut indexed=false;
 for index in 0..65536{
  let mut header=[0;8];exact(r,&mut header)?;let length=u32::from_be_bytes(header[..4].try_into().unwrap());let kind:[u8;4]=header[4..].try_into().unwrap();if length>0x7fffffff{return Err(bad("块长度无效"));}
  if index==0&&kind!=*b"IHDR"{return Err(bad("首块不是IHDR"));}
  if idat&&kind!=*b"IDAT"&&!closed{inflate.as_mut().ok_or_else(||bad("缺少图像头"))?.finish()?;closed=true;}
  if kind==*b"IDAT"&&(closed||indexed&&!palette){return Err(bad("IDAT顺序或调色板无效"));}
  let mut crc=Crc::new();crc.update(&kind);
  if kind==*b"IHDR"{
   if index!=0||length!=13{return Err(bad("IHDR重复或长度无效"));}let mut bytes=[0;13];exact(r,&mut bytes)?;crc.update(&bytes);indexed=bytes[9]==3;inflate=Some(Inflate::new(Rows::new(&bytes)?));
  }else{
   if kind==*b"PLTE"{if idat||length==0||length>768||length%3!=0{return Err(bad("调色板无效"));}palette=true;}
   if kind==*b"IEND"&&length!=0{return Err(bad("IEND长度无效"));}
   if kind[0]&32==0&&!matches!(&kind,b"PLTE"|b"IDAT"|b"IEND"){return Err(bad("未知必要PNG块"));}
   let mut left=length as usize;
   while left>0{let n=left.min(BLOCK);exact(r,&mut input[..n])?;crc.update(&input[..n]);if kind==*b"IDAT"{inflate.as_mut().ok_or_else(||bad("缺少IHDR"))?.input(&input[..n])?;}left-=n;}
   if kind==*b"IDAT"{idat=true;}
  }
  let mut checksum=[0;4];exact(r,&mut checksum)?;if crc.sum()!=u32::from_be_bytes(checksum){return Err(bad("PNG块CRC校验失败"));}
  if kind==*b"IEND"{if !idat{return Err(bad("缺少IDAT"));}inflate.as_mut().ok_or_else(||bad("缺少IHDR"))?.finish()?;return Ok(true);}
 }Err(io::Error::other("PNG完整性检查超过受控块数量预算"))
}
#[cfg(test)]mod tests{
 use super::*;use std::io::{Cursor,Write};use flate2::{write::ZlibEncoder,Compression};
 fn chunk(out:&mut Vec<u8>,kind:&[u8;4],data:&[u8]){out.extend((data.len()as u32).to_be_bytes());out.extend(kind);out.extend(data);let mut crc=Crc::new();crc.update(kind);crc.update(data);out.extend(crc.sum().to_be_bytes());}
 fn encoded(raw:&[u8])->Vec<u8>{let mut e=ZlibEncoder::new(Vec::new(),Compression::fast());e.write_all(raw).unwrap();e.finish().unwrap()}
 fn png(w:u32,h:u32,depth:u8,color:u8,interlace:u8,data:&[u8],split:usize)->Vec<u8>{let mut p=b"\x89PNG\r\n\x1a\n".to_vec();let mut header=Vec::new();header.extend(w.to_be_bytes());header.extend(h.to_be_bytes());header.extend([depth,color,0,0,interlace]);chunk(&mut p,b"IHDR",&header);if color==3{chunk(&mut p,b"PLTE",&[0,0,0,255,255,255]);}for d in data.chunks(split.max(1)){chunk(&mut p,b"IDAT",d);}chunk(&mut p,b"IEND",&[]);p}
 fn check(p:Vec<u8>)->io::Result<bool>{let mut c=Cursor::new(p);let r=verify(&mut c);assert_eq!(c.position(),0);r}
 #[test]fn malformed_idat_is_rejected_even_with_valid_chunk_crc(){assert!(check(png(640,480,8,6,0,b"not-a-valid-zlib-stream",100)).unwrap_err().to_string().contains("IDAT"));}
 #[test]fn transparent_and_black_pixels_are_both_legitimate(){for pixel in [[0,0,0,0],[0,0,0,255]]{let mut raw=vec![0];raw.extend(pixel);assert_eq!(check(png(1,1,8,6,0,&encoded(&raw),1)).unwrap(),true);}}
 #[test]fn scanline_truncation_is_rejected_after_valid_zlib_end(){assert!(check(png(2,2,8,6,0,&encoded(&[0;9]),100)).unwrap_err().to_string().contains("扫描行"));}
 #[test]fn extra_decoded_pixels_are_rejected(){assert!(check(png(1,1,8,6,0,&encoded(&[0;6]),100)).is_err());}
 #[test]fn invalid_filter_is_rejected(){assert!(check(png(1,1,8,6,0,&encoded(&[5,0,0,0,0]),100)).is_err());}
 #[test]fn zlib_adler_and_truncation_are_not_success(){let mut z=encoded(&[0;5]);*z.last_mut().unwrap()^=1;assert!(check(png(1,1,8,6,0,&z,100)).is_err());z.pop();assert!(check(png(1,1,8,6,0,&z,1)).is_err());}
 #[test]fn arbitrary_idat_splits_and_large_pending_output_work(){let raw=vec![0;1025*200];let z=encoded(&raw);for split in [1,7,65536]{assert!(check(png(256,200,8,6,0,&z,split)).unwrap());}}
 #[test]fn valid_depths_color_types_and_small_adam7_passes(){for(depth,color,channels)in[(1,0,1),(2,0,1),(4,3,1),(8,2,3),(16,2,3),(8,4,2),(16,6,4)]{let bytes=(channels*depth as usize).div_ceil(8);let raw=vec![0;bytes+1];for interlace in [0,1]{assert!(check(png(1,1,depth,color,interlace,&encoded(&raw),3)).unwrap());}}}
 #[test]fn crc_and_iend_truncation_fail(){let mut p=png(1,1,8,6,0,&encoded(&[0;5]),100);p[29]^=1;assert!(check(p).is_err());let mut p=png(1,1,8,6,0,&encoded(&[0;5]),100);p.truncate(p.len()-5);assert!(check(p).is_err());}
 #[test]fn giant_source_is_guarded_before_inflate(){let e=check(png(32768,32768,1,0,0,&encoded(&[0;2]),100)).unwrap_err();assert!(e.to_string().contains("预算"));}
 #[test]fn jpeg_and_bmp_leave_original_decoder_path(){assert!(!check(b"\xff\xd8\xffOTHER-IMAGE".to_vec()).unwrap());assert!(!check(b"BMOTHER-IMAGE".to_vec()).unwrap());}
}
