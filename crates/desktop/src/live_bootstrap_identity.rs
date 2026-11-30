//! Frozen trusted CLI. No executable or argument vector from imported records.
use std::path::{Path,PathBuf};
pub struct LaunchIdentity{pub ordinary_pid:u32,pub bootstrap:String,pub query:String,pub control:String,pub nonce:String,pub incarnation:u64}
fn guid(s:&str)->bool{s.len()==32&&s.bytes().all(|b|b.is_ascii_hexdigit())&&s.bytes().any(|b|b!=b'0')}
impl LaunchIdentity{
 pub fn command(&self,application:&Path)->Result<(PathBuf,Vec<String>),&'static str>{
  let a=[&self.bootstrap,&self.query,&self.control,&self.nonce];if self.ordinary_pid==0||self.incarnation==0||!application.is_absolute()||a.iter().any(|s|!guid(s)){return Err("invalid trusted launch identity")}
  for i in 0..4{for j in i+1..4{if a[i].eq_ignore_ascii_case(a[j]){return Err("live GUIDs must be distinct")}}}
  let exe=application.parent().ok_or("missing app directory")?.join("companions").join("lertaro-live").join("FilesMate.Lertaro.LiveHost.exe");
  Ok((exe,vec!["--live-bootstrap".into(),self.ordinary_pid.to_string(),self.bootstrap.clone(),self.query.clone(),self.control.clone(),self.nonce.clone(),self.incarnation.to_string()]))
 }
 /// .NET Guid.ToByteArray byte order, not raw canonical hex bytes.
 pub fn nonce_bytes(&self)->Result<[u8;16],&'static str>{if !guid(&self.nonce){return Err("invalid nonce")};let mut b=[0;16];for(i,n)in b.iter_mut().enumerate(){*n=u8::from_str_radix(&self.nonce[i*2..i*2+2],16).map_err(|_|"invalid nonce")?;}b[..4].reverse();b[4..6].reverse();b[6..8].reverse();Ok(b)}
}
#[cfg(test)]mod tests{use super::*;fn id()->LaunchIdentity{LaunchIdentity{ordinary_pid:7,incarnation:1,bootstrap:"11111111111111111111111111111111".into(),query:"22222222222222222222222222222222".into(),control:"33333333333333333333333333333333".into(),nonce:"00112233445566778899aabbccddeeff".into()}}
#[test]fn fixed_command_and_guid_byte_order(){let i=id();let(exe,args)=i.command(&std::env::temp_dir().join("app.exe")).unwrap();assert!(exe.ends_with("companions/lertaro-live/FilesMate.Lertaro.LiveHost.exe"));assert_eq!(args[0],"--live-bootstrap");assert_eq!(args.len(),7);assert_eq!(i.nonce_bytes().unwrap(),[0x33,0x22,0x11,0,0x55,0x44,0x77,0x66,0x88,0x99,0xaa,0xbb,0xcc,0xdd,0xee,0xff]);}
#[test]fn duplicate_guid_refused(){let mut i=id();i.control=i.query.clone();assert!(i.command(&std::env::temp_dir().join("app.exe")).is_err());}}
