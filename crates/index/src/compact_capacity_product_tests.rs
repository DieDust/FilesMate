// Capacity tests use owned synthetic core entries, not native filesystem enumeration.
use super::*;
use crate::capacity_runtime::compact::Capacity;
fn automatic()->Limits{Limits{capacity:Capacity::Automatic,max_batch_bytes:1024*1024}}
#[test]
fn automatic_capacity_retains_batch_and_real_space_admission_then_recovers(){
 let parent=fixture("automatic-floor");let mut s=OwnedStore::create(&parent,OsStr::new("owned"),automatic()).unwrap();
 let t=s.create_root(root()).unwrap();let t=s.append(&t,&[entry("kept",1)]).unwrap();
 let before=s.counts(1).unwrap();let bytes=s.footprint().unwrap();assert!(bytes>0);
 let fault=s.test_available_cap(0).unwrap();assert!(s.append(&t,&[entry("denied",2)]).is_err());drop(fault);
 assert!(!s.stopped());assert_eq!(s.token(1).unwrap(),t);assert_eq!(s.counts(1).unwrap(),before);
 let too_many=(0..129).map(|n|entry(&format!("batch-{n}"),n+100)).collect::<Vec<_>>();
 assert!(s.append(&t,&too_many).is_err());assert_eq!(s.token(1).unwrap(),t);
 let receipt=s.close_with_receipt().unwrap();
 let small=Limits{capacity:Capacity::Explicit(1),..automatic()};
 assert!(OwnedStore::recover(receipt.clone(),small).is_err());
 let mut s=OwnedStore::recover(receipt,automatic()).unwrap();assert_eq!(s.limits(),automatic());assert_eq!(s.token(1).unwrap(),t);assert_eq!(s.counts(1).unwrap(),before);
 s.append(&t,&[entry("later",2)]).unwrap();s.check().unwrap();
}
#[test]
#[ignore="writes >512MiB real SQLite; requires FM_S3_LARGE_CAPACITY=1 and >=3GiB free in owned test volume"]
fn automatic_real_vfs_exceeds_512mib_and_explicit_reopen_cap_is_not_silently_removed(){
 assert_eq!(std::env::var("FM_S3_LARGE_CAPACITY").as_deref(),Ok("1"));
 let parent=fixture("automatic-large");
 use crate::capacity_space::{Sampler,windows::WindowsSampler};let mut sampler=WindowsSampler;
 let binding=sampler.bind(&parent).unwrap();assert!(sampler.available(&binding.volume).unwrap()>=3*1024*1024*1024,"large test requires >=3GiB real space before creation");
 let deadline=std::time::Instant::now()+std::time::Duration::from_secs(1800);
 let mut s=OwnedStore::create(&parent,OsStr::new("owned"),automatic()).unwrap();let mut t=s.create_root(root()).unwrap();
 let mut count=0u32;
 while fs::metadata(s.path().join(MAIN)).unwrap().len()<=512*1024*1024{
  assert!(std::time::Instant::now()<deadline,"bounded large fixture deadline; preserve files");assert!(count<7000,"bounded large fixture row ceiling");
  let rows=(0..6).map(|_|{count+=1;let mut e=entry(&format!("large-{count}"),count);e.display_name=format!("{count:08}-{}","x".repeat(100000));e}).collect::<Vec<_>>();
  t=s.append(&t,&rows).unwrap();if count%96==0{s.checkpoint().unwrap();}
 }
 s.checkpoint().unwrap();let main=s.path().join(MAIN);let bytes=fs::metadata(&main).unwrap().len();assert!(bytes>512*1024*1024);assert!(bytes<1024*1024*1024);
 assert_eq!(s.counts(1).unwrap(),(i64::from(count)+1,i64::from(count)+1));
 let receipt=s.close_with_receipt().unwrap();let fixed=Limits{capacity:Capacity::Explicit(512*1024*1024),..automatic()};
 assert!(OwnedStore::recover(receipt.clone(),fixed).is_err());assert_eq!(fs::metadata(&main).unwrap().len(),bytes);
 let mut s=OwnedStore::recover(receipt,automatic()).unwrap();assert_eq!(s.token(1).unwrap(),t);assert_eq!(s.counts(1).unwrap(),(i64::from(count)+1,i64::from(count)+1));s.check().unwrap();
 println!("S3 actual_main_bytes={bytes} synthetic_entries={count} real_owned_vfs=true native_scan=false");
}
