use filesmate_compact_index_slice::*;
fn metadata(dir:bool)->Metadata{Metadata{is_dir:dir,is_link:false,size:if dir{0}else{17},modified:9,created:Some(0),accessed:None,attributes:Some(if dir{16}else{32})}}
fn parts(s:&str)->Vec<Vec<u16>>{s.split('/').map(|p|p.encode_utf16().collect()).collect()}
fn entry(path:&str,fid:u8,dir:bool)->SnapshotEntry{SnapshotEntry{components:parts(path),display_name:path.rsplit('/').next().unwrap().into(),file_id:[fid;16],metadata:metadata(dir),verification:Verification::DirectorySnapshot}}
fn store()->(Store,Token){let mut s=Store::memory().unwrap();let t=s.create_root(Root{id:1,root_location:i64::MAX,anchor:"C:\\owned".encode_utf16().collect(),volume:7,file_id:[1;16],epoch:1,journal:0,next_usn:0,metadata:metadata(true),verification:Verification::HandleVerified}).unwrap();(s,t)}
#[test]
fn snapshot_batch_resolves_new_parents_atomically_and_missing_parent_rolls_back(){
 let(mut s,t)=store();let batch=[entry("dir",2,true),entry("dir/a",3,false),entry("missing/b",4,false)];
 assert!(s.append_snapshot(&t,&batch).is_err());assert_eq!(s.token(1).unwrap(),t);assert_eq!(s.counts(1).unwrap(),(1,1));
 let next=s.append_snapshot(&t,&batch[..2]).unwrap();assert_eq!(s.counts(1).unwrap(),(3,3));let child=s.get(&next,2).unwrap();assert_eq!(String::from_utf16(&child.path).unwrap(),"C:\\owned\\dir\\a");assert!(s.append_snapshot(&t,&[]).is_err());
}
#[test]
fn snapshot_hardlink_metadata_conflict_cannot_mix_handle_provenance(){
 let(mut s,t)=store();let mut a=entry("a",9,false);a.verification=Verification::HandleVerified;let mut b=entry("b",9,false);b.metadata.size+=1;
 assert!(s.append_snapshot(&t,&[a.clone(),b.clone()]).is_err());assert_eq!(s.counts(1).unwrap(),(1,1));assert_eq!(s.token(1).unwrap(),t);
 b.metadata=a.metadata.clone();b.verification=Verification::Failed("B only".into());let next=s.append_snapshot(&t,&[a,b]).unwrap();assert_eq!(s.counts(1).unwrap(),(2,3));assert_eq!(s.get(&next,1).unwrap().verification,Verification::HandleVerified);assert_eq!(s.get(&next,2).unwrap().verification,Verification::Failed("B only".into()));
 let done=s.remove_snapshot_paths(&next,&[parts("a"),parts("absent")]).unwrap();assert_eq!(s.counts(1).unwrap(),(2,2));assert_eq!(s.get(&done,2).unwrap().metadata.size,17);s.check().unwrap();
}
#[test]
fn snapshot_identity_replacement_and_invalid_path_batch_are_rejected_without_changes(){
 let(mut s,t)=store();let next=s.append_snapshot(&t,&[entry("a",2,false)]).unwrap();assert!(s.append_snapshot(&next,&[entry("b",3,false),entry("a",4,false)]).is_err());assert_eq!(s.token(1).unwrap(),next);assert_eq!(s.counts(1).unwrap(),(2,2));
 assert!(s.remove_snapshot_paths(&next,&[parts("a"),vec![]]).is_err());assert_eq!(s.token(1).unwrap(),next);assert!(s.get(&next,1).is_ok());
 let mut native=entry("native",5,false);native.components=vec![vec![0xd800,0x61,0xdc00]];let latest=s.append_snapshot(&next,&[native]).unwrap();assert_eq!(s.get(&latest,2).unwrap().name,vec![0xd800,0x61,0xdc00]);
}
#[test]
fn snapshot_overlap_remove_orders_and_repeated_remove_are_atomic(){
 for reverse in [false,true]{
  let(mut s,t)=store();let next=s.append_snapshot(&t,&[entry("dir",2,true),entry("dir/child",3,false),entry("outside",3,false)]).unwrap();
  let mut paths=vec![parts("dir"),parts("dir/child")];if reverse{paths.reverse()}
  let next=s.remove_snapshot_paths(&next,&paths).unwrap();assert_eq!(s.counts(1).unwrap(),(2,2));
  let next=s.remove_snapshot_paths(&next,&paths).unwrap();assert_eq!(s.counts(1).unwrap(),(2,2));
  assert!(s.remove_snapshot_paths(&next,&[parts("outside/child")]).is_err());assert_eq!(s.token(1).unwrap(),next);s.check().unwrap();
 }
}
