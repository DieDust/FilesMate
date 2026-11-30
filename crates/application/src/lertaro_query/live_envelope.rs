//! LQL1/LQR1 bounded envelope. Inner search bytes remain upstream Wire v12/v6.
use std::io::{self,Read};
const MAX_BODY:usize=1024*1024;
pub fn request(nonce:[u8;16],inc:u64,generation:i64,revision:i64,command:u8,body:&[u8])->io::Result<Vec<u8>>{
 if generation<0||inc==0||body.len()>65536||command>5||(!matches!(command,0|5)&&!body.is_empty())||(matches!(command,0|5)&&body.len()<13){return Err(io::Error::other("invalid live request"))}
 let mut out=Vec::with_capacity(49+body.len());out.extend_from_slice(b"LQL1");out.extend_from_slice(&nonce);out.extend_from_slice(&inc.to_le_bytes());out.extend_from_slice(&generation.to_le_bytes());out.extend_from_slice(&revision.to_le_bytes());out.extend_from_slice(&(body.len()as i32).to_le_bytes());out.push(command);out.extend_from_slice(body);Ok(out)
}
#[derive(Debug)]pub struct Reply{pub status:i32,pub revision:i64,pub body:Vec<u8>}
pub fn response(r:&mut impl Read,inc:u64,generation:i64)->io::Result<Reply>{
 let mut h=[0u8;36];r.read_exact(&mut h)?;
 if &h[..4]!=b"LQR1"||u64::from_le_bytes(h[4..12].try_into().unwrap())!=inc||i64::from_le_bytes(h[12..20].try_into().unwrap())!=generation{return Err(io::Error::other("stale live response"))}
 let status=i32::from_le_bytes(h[20..24].try_into().unwrap());let revision=i64::from_le_bytes(h[24..32].try_into().unwrap());let len=i32::from_le_bytes(h[32..36].try_into().unwrap());
 if !(0..=5).contains(&status)||revision< -1||len<0||len as usize>MAX_BODY{return Err(io::Error::other("invalid live response"))}
 if status==5&&len!=0{return Err(io::Error::other("invalid scope response"))}
 if status==4&&(revision!=-1||len!=0){return Err(io::Error::other("invalid busy response"))}
 let mut body=vec![0;len as usize];r.read_exact(&mut body)?;Ok(Reply{status,revision,body})
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn exact_control_layout(){let b=request([2;16],7,8,-1,1,&[]).unwrap();assert_eq!(b.len(),49);assert_eq!(&b[..4],b"LQL1");assert_eq!(b[48],1);assert_eq!(&b[20..28],&7u64.to_le_bytes());assert_eq!(&b[36..44],&(-1i64).to_le_bytes());}
 #[test]fn query_body_is_not_rewritten(){let body=vec![5;13];let b=request([0;16],1,2,3,0,&body).unwrap();assert_eq!(&b[49..],&body);assert!(request([0;16],1,2,3,2,&body).is_err());}
 #[test]fn stale_and_oversize_reply_rejected_before_allocation(){let mut h=Vec::from(&b"LQR1"[..]);h.extend_from_slice(&7u64.to_le_bytes());h.extend_from_slice(&8i64.to_le_bytes());h.extend_from_slice(&0i32.to_le_bytes());h.extend_from_slice(&9i64.to_le_bytes());h.extend_from_slice(&0i32.to_le_bytes());assert!(response(&mut &h[..],6,8).is_err());assert!(response(&mut &h[..],7,9).is_err());assert_eq!(response(&mut &h[..],7,8).unwrap().revision,9);h[32..36].copy_from_slice(&i32::MAX.to_le_bytes());assert!(response(&mut &h[..],7,8).is_err());}
}

#[cfg(test)] mod raw_busy_response_tests {
 use super::*;
 fn header(status:i32,revision:i64,len:i32)->Vec<u8>{let mut h=b"LQR1".to_vec();h.extend(7u64.to_le_bytes());h.extend(8i64.to_le_bytes());h.extend(status.to_le_bytes());h.extend(revision.to_le_bytes());h.extend(len.to_le_bytes());h}
 #[test] fn raw_busy_reaches_typed_response(){let h=header(4,-1,0);let r=response(&mut &h[..],7,8).unwrap();assert_eq!(r.status,4);assert_eq!(r.revision,-1);assert!(r.body.is_empty());}
 #[test] fn scope_rejection_requires_empty_body_and_rejects_unknown_six(){for rev in [-1,10]{let h=header(5,rev,0);assert_eq!(response(&mut &h[..],7,8).unwrap().status,5);}for h in [header(5,0,1),header(6,-1,0)]{assert!(response(&mut &h[..],7,8).is_err());}}
 #[test] fn raw_busy_rejects_revision_and_body_before_read(){for (revision,len) in [(0,0),(-2,0),(-1,1)]{let h=header(4,revision,len);let e=response(&mut &h[..],7,8).unwrap_err();assert_ne!(e.kind(),io::ErrorKind::UnexpectedEof);}}
 #[test] fn raw_busy_rejects_stale_identity(){let h=header(4,-1,0);assert!(response(&mut &h[..],6,8).is_err());assert!(response(&mut &h[..],7,9).is_err());}
 #[test] fn raw_oversize_and_negative_length_rejected_before_read(){for status in [0,4]{for len in [-1,1048577,i32::MAX]{let h=header(status,-1,len);let e=response(&mut &h[..],7,8).unwrap_err();assert_ne!(e.kind(),io::ErrorKind::UnexpectedEof);}}}
}
