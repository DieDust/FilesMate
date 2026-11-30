//! Bounded metadata protocol and exact NT-root membership; no filesystem walk.
#[derive(Clone,Debug,Default)]pub struct Coverage{
 pub volume:bool,pub processes_seen:usize,pub processes_checked:usize,pub processes_restricted:usize,pub processes_unavailable:usize,
 pub handles_seen:usize,pub handles_checked:usize,pub unresolved_handles:usize,pub truncated:bool,pub references_limited:bool,
}
pub const MAX_SNAPSHOT:usize=32*1024*1024;
pub const MAX_HANDLES:usize=(MAX_SNAPSHOT-16)/40;
pub const MAX_PROCESSES:usize=4096;
pub const MAX_REFERENCES_BYTES:usize=256*1024;
pub const MAX_REFERENCES_PER_OWNER:usize=64;
pub fn disk_type(kind:u32)->Result<bool,()>{match kind{1=>Ok(true),2|3=>Ok(false),_=>Err(())}}
pub fn table_count(bytes:&[u8])->Result<usize,&'static str>{
 if bytes.len()<16||bytes.len()>MAX_SNAPSHOT{return Err("Invalid handle metadata length")}
 let count=usize::try_from(u64::from_ne_bytes(bytes[..8].try_into().unwrap())).map_err(|_|"Invalid handle metadata count")?;
 if count>MAX_HANDLES||count.checked_mul(40).and_then(|n|n.checked_add(16)).is_none_or(|n|n>bytes.len()){return Err("Invalid handle metadata count")}
 Ok(count)
}
// Length is explicit: no NUL scan or lossy mapping into a different pathname.
pub fn relative<'a>(name:&'a[u16],root:&[u16],equal:impl Fn(&[u16],&[u16])->bool)->Option<&'a[u16]>{
 let root=root.strip_suffix(&[92]).unwrap_or(root);
 if root.is_empty()||name.len()<root.len()||!equal(&name[..root.len()],root){return None}
 if name.len()==root.len(){return Some(&[])}
 if name[root.len()]!=92{return None}Some(&name[root.len()+1..])
}
pub fn append_reference(used:&mut usize,refs:&mut Vec<String>,path:String)->bool{
 if refs.iter().any(|p|p==&path){return true}
 if refs.len()>=MAX_REFERENCES_PER_OWNER||path.len()>32768||path.contains('\0')||used.checked_add(path.len()).is_none_or(|n|n>MAX_REFERENCES_BYTES){return false}
 *used+=path.len();refs.push(path);true
}
#[cfg(test)]mod tests{
 use super::*;
 fn wide(s:&str)->Vec<u16>{s.encode_utf16().collect()}
 fn eq(a:&[u16],b:&[u16])->bool{a.iter().map(|c|if(65..=90).contains(c){c+32}else{*c}).eq(b.iter().map(|c|if(65..=90).contains(c){c+32}else{*c}))}
 #[test]fn exact_root_and_descendants_not_neighbor_volume(){let root=wide("\\Device\\HarddiskVolume6\\");assert_eq!(relative(&wide("\\device\\harddiskvolume6\\dir\\file"),&root,eq),Some(wide("dir\\file").as_slice()));assert!(relative(&wide("\\Device\\HarddiskVolume60\\file"),&root,eq).is_none());assert_eq!(relative(&wide("\\Device\\HarddiskVolume6"),&root,eq),Some([].as_slice()));}
 #[test]fn unicode_remainder_retained_and_not_reparsed(){let name=wide("\\Device\\HarddiskVolume6\\中文\\a.txt");let root=wide("\\Device\\HarddiskVolume6");assert_eq!(String::from_utf16(relative(&name,&root,eq).unwrap()).unwrap(),"中文\\a.txt");}
 #[test]fn malformed_count_rejected_before_rows_are_read(){for count in [1usize,usize::MAX,MAX_HANDLES+1]{let mut b=vec![0u8;16];b[..8].copy_from_slice(&count.to_ne_bytes());assert!(table_count(&b).is_err());}assert!(table_count(&[]).is_err());let mut b=vec![0u8;56];b[..8].copy_from_slice(&1usize.to_ne_bytes());assert_eq!(table_count(&b),Ok(1));}
 #[test]fn references_are_bounded_without_losing_identity_claims(){let mut used=0;let mut paths=vec![];for i in 0..MAX_REFERENCES_PER_OWNER{assert!(append_reference(&mut used,&mut paths,format!("E:\\{i}")));}assert!(!append_reference(&mut used,&mut paths,"E:\\extra".into()));assert!(append_reference(&mut used,&mut paths,"E:\\0".into()));assert_eq!(paths.len(),MAX_REFERENCES_PER_OWNER);assert!(!append_reference(&mut used,&mut vec![],"x".repeat(32769)));}
 #[test]fn unknown_file_type_is_not_evidence_of_no_disk_owner(){assert_eq!(disk_type(1),Ok(true));assert_eq!(disk_type(2),Ok(false));assert_eq!(disk_type(3),Ok(false));assert!(disk_type(0).is_err());assert!(disk_type(0x8000).is_err());}
}
