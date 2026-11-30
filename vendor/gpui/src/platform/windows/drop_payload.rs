//! Parse only an owned CF_HDROP snapshot, never a foreign STGMEDIUM union.
//! Preserves ANSI/UTF-16 compatibility while rejecting malformed offsets/terminators.
pub(super) const MAX_BYTES:usize=1024*1024;
pub(super) fn valid_medium(tymed:u32,bytes:usize)->bool{tymed==1&&(22..=MAX_BYTES).contains(&bytes)}
#[derive(Debug,PartialEq,Eq)]
pub(super) enum Names {Wide(Vec<Vec<u16>>),Ansi(Vec<Vec<u8>>)}
fn strings<T:Copy+Default+PartialEq>(units:&[T],max_units:usize)->Option<Vec<Vec<T>>>{
 let zero=T::default();let mut rest=units;let mut result=Vec::new();
 loop {
  let end=rest.iter().position(|c|*c==zero)?;
  if end==0{return (!result.is_empty()).then_some(result);}
  if end>max_units||result.len()>=1024{return None;}
  result.push(rest[..end].to_vec());rest=&rest[end+1..];
 }
}
pub(super) fn parse(bytes:&[u8])->Option<Names>{
 if !valid_medium(1,bytes.len()){return None;}
 let offset=u32::from_le_bytes(bytes[..4].try_into().ok()?)as usize;
 let wide=u32::from_le_bytes(bytes[16..20].try_into().ok()?)!=0;
 if offset<20||offset>=bytes.len(){return None;}
 let body=&bytes[offset..];
 if wide {
  if offset%2!=0||body.len()<4{return None;}
  let units:Vec<u16>=body.chunks_exact(2).map(|v|u16::from_le_bytes([v[0],v[1]])).collect();
  strings(&units,32767).map(Names::Wide)
 }else{strings(body,32767*4).map(Names::Ansi)}
}
#[cfg(windows)]
pub(super) fn paths(bytes:&[u8])->Option<Vec<std::path::PathBuf>>{
 use std::{ffi::OsString,os::windows::ffi::OsStringExt,path::PathBuf};
 #[link(name="kernel32")]unsafe extern "system"{fn MultiByteToWideChar(codepage:u32,flags:u32,bytes:*const u8,len:i32,out:*mut u16,capacity:i32)->i32;}
 match parse(bytes)? {
  Names::Wide(names)=>Some(names.into_iter().map(|n|PathBuf::from(OsString::from_wide(&n))).collect()),
  Names::Ansi(names)=>names.into_iter().map(|n|{
   let len=unsafe{MultiByteToWideChar(0,0,n.as_ptr(),n.len()as i32,std::ptr::null_mut(),0)};
   if !(1..=32767).contains(&len){return None;}let mut wide=vec![0u16;len as usize];
   if unsafe{MultiByteToWideChar(0,0,n.as_ptr(),n.len()as i32,wide.as_mut_ptr(),len)}!=len{return None;}
   Some(PathBuf::from(OsString::from_wide(&wide)))
  }).collect()
 }
}
#[cfg(test)]mod tests{
 use super::*;
 fn wide(names:&[&str])->Vec<u8>{let mut b=vec![0;20];b[..4].copy_from_slice(&20u32.to_le_bytes());b[16]=1;for n in names{for c in n.encode_utf16().chain(Some(0)){b.extend_from_slice(&c.to_le_bytes());}}b.extend_from_slice(&0u16.to_le_bytes());b}
 fn ansi(names:&[&[u8]])->Vec<u8>{let mut b=vec![0;20];b[..4].copy_from_slice(&20u32.to_le_bytes());for n in names{b.extend_from_slice(n);b.push(0);}b.push(0);b}
 #[test]fn actual_medium_type_and_size_are_gates(){assert!(valid_medium(1,22));assert!(!valid_medium(4,100));assert!(!valid_medium(0,100));assert!(!valid_medium(1,0));assert!(!valid_medium(1,MAX_BYTES+1));}
 #[test]fn unicode_spaces_symbols_and_many_files_preserved(){let names=["C:\\中文 😀\\a & 100%.txt","D:\\path with space\\b.txt"];assert_eq!(parse(&wide(&names)),Some(Names::Wide(names.iter().map(|s|s.encode_utf16().collect()).collect())));}
 #[test]fn ansi_remains_supported(){assert_eq!(parse(&ansi(&[b"C:\\one.txt",b"D:\\two.txt"])),Some(Names::Ansi(vec![b"C:\\one.txt".to_vec(),b"D:\\two.txt".to_vec()])));}
 #[test]fn offset_header_alignment_and_terminator_rejected(){let good=wide(&["C:\\a"]);for offset in [0u32,19,21,u32::MAX,good.len()as u32]{let mut b=good.clone();b[..4].copy_from_slice(&offset.to_le_bytes());assert!(parse(&b).is_none());}let mut b=good.clone();b.truncate(b.len()-2);assert!(parse(&b).is_none());let mut a=ansi(&[b"C:\\a"]);a.pop();assert!(parse(&a).is_none());assert!(parse(&[0;22]).is_none());}
 #[test]fn max_count_and_path_limits_enforced(){let path="C:\\a";assert!(parse(&wide(&vec![path;1024])).is_some());assert!(parse(&wide(&vec![path;1025])).is_none());assert!(parse(&wide(&[&"x".repeat(32767)])).is_some());assert!(parse(&wide(&[&"x".repeat(32768)])).is_none());}
 #[test]fn multibyte_ansi_limit_is_checked_after_native_conversion(){let bytes=vec![0xe4u8;40000];assert!(parse(&ansi(&[&bytes])).is_some());assert!(parse(&ansi(&[&vec![b'x';32767*4+1]])).is_none());}
 #[test]fn allocation_padding_is_not_a_filename(){let mut b=wide(&["C:\\a"]);b.extend_from_slice(&[0xff,0xff,0xff]);assert_eq!(parse(&b),parse(&wide(&["C:\\a"])));}
 #[test]fn nonzero_wide_bool_and_unpaired_utf16_are_preserved(){let mut b=wide(&["x"]);b[16..20].copy_from_slice(&(-1i32).to_le_bytes());b[20..22].copy_from_slice(&0xd800u16.to_le_bytes());assert_eq!(parse(&b),Some(Names::Wide(vec![vec![0xd800]])));}
 #[cfg(windows)]#[test]fn native_ansi_conversion_and_unicode_paths(){assert_eq!(paths(&ansi(&[b"C:\\a b.txt"])).unwrap()[0],std::path::PathBuf::from(r"C:\a b.txt"));assert_eq!(paths(&wide(&["C:\\中文.txt"])).unwrap()[0],std::path::PathBuf::from("C:\\中文.txt"));}
}
