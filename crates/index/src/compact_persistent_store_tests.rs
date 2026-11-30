use super::*;
use filesmate_compact_index_slice::{Metadata,Verification,TransactionEnd};
use std::{time::{SystemTime,UNIX_EPOCH}};
fn fixture(label:&str)->PathBuf{
    let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned test root required"));
    crate::read_scope::path_shape(&base).unwrap();
    let path=base.join(format!("compact-r6-{label}-{}-{}",std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir(&path).unwrap();
    eprintln!("COMPACT_R6_FIXTURE {}",path.display());path
}
fn limits()->Limits{Limits{capacity:crate::capacity_runtime::compact::Capacity::Explicit(512*1024*1024),max_batch_bytes:1024*1024}}
fn root()->Root{
    Root{id:1,root_location:i64::MAX,anchor:r"C:\compact-fixture".encode_utf16().collect(),
        volume:u64::MAX-1,file_id:[99;16],epoch:1,journal:0,next_usn:0,
        metadata:metadata(true),verification:Verification::DirectorySnapshot}
}
fn metadata(dir:bool)->Metadata{Metadata{is_dir:dir,is_link:false,size:if dir{0}else{u64::MAX},modified:u64::MAX-2,
    created:None,accessed:Some(0),attributes:Some(0)}}
fn entry(name:&str,id:u32)->SnapshotEntry{
    let mut file_id=[0u8;16];file_id[..4].copy_from_slice(&id.to_le_bytes());
    SnapshotEntry{components:vec![name.encode_utf16().collect()],display_name:name.into(),file_id,
        metadata:metadata(false),verification:Verification::Failed("owned fixture provenance".into())}
}
fn all(s:&mut OwnedStore,t:&Token)->Vec<Entry>{
    let mut after=0;let mut answer=Vec::new();
    loop{let p=s.page(t,after,50).unwrap();assert_eq!(&p.token,t);answer.extend(p.entries);
        if p.done{break;}assert!(p.after_id>after);after=p.after_id;}
    answer
}
#[test]
fn native_guarded_create_write_and_clean_reopen_preserve_snapshot(){
    let parent=fixture("roundtrip");let sentinel=parent.join("unrelated");fs::write(&sentinel,b"untouched").unwrap();
    let mut s=OwnedStore::create(&parent,OsStr::new("owned"),limits()).unwrap();
    let mut token=s.create_root(root()).unwrap();
    let mut inputs=(0..270).map(|i|entry(&format!("item-{i:04}.txt"),i+1)).collect::<Vec<_>>();
    let mut hard=entry("hardlink-copy.txt",1);hard.verification=Verification::HandleVerified;inputs.push(hard);
    let mut raw=entry("display replacement",500);
    raw.components=vec![vec![0xd800,0x78]];inputs.push(raw);
    for chunk in inputs.chunks(100){token=s.append(&token,chunk).unwrap();}
    s.check().unwrap();assert_eq!(s.counts(1).unwrap(),(272,273));
    let before=all(&mut s,&token);assert_eq!(before.len(),272);
    assert!(before.iter().any(|e|e.name==[0xd800,0x78]));
    for e in &before{assert_eq!(e.metadata.size,u64::MAX);assert_eq!(e.metadata.modified,u64::MAX-2);
        assert_eq!(e.metadata.created,None);assert_eq!(e.metadata.accessed,Some(0));}
    let original=before.iter().find(|e|e.display_name=="item-0000.txt").unwrap();
    let hard=before.iter().find(|e|e.display_name=="hardlink-copy.txt").unwrap();
    assert_eq!(original.file_id,hard.file_id);assert_ne!(original.verification,hard.verification);
    s.reopen().unwrap();
    assert_eq!(s.token(1).unwrap(),token);assert_eq!(all(&mut s,&token),before);
    assert_eq!(s.get(&token,hard.location).unwrap(),*hard);s.check().unwrap();
    assert_eq!(fs::read(&sentinel).unwrap(),b"untouched");
    println!("COMPACT_R6_REAL_WINDOWS_VFS clean_reopen=true rows=272 batches=3 source_scope_not_expanded=true; not crash publication or USN");
}
#[test]
fn domain_failure_explicitly_rolls_back_and_limits_preserve_token(){
    let parent=fixture("rollback");let mut s=OwnedStore::create(&parent,OsStr::new("owned"),limits()).unwrap();
    let token=s.create_root(root()).unwrap();
    let good=entry("first.txt",1);let mut missing=entry("missing.txt",2);
    missing.components.insert(0,"missing-parent".encode_utf16().collect());
    let error=s.append(&token,&[good,missing]).unwrap_err();
    match error{Failure::Core(core::Error::Transaction(ref f))=>assert_eq!(f.end,TransactionEnd::RolledBack),other=>panic!("{other:?}")}
    assert!(!s.stopped());assert_eq!(s.token(1).unwrap(),token);assert_eq!(s.counts(1).unwrap(),(1,1));
    let too_many=(0..129).map(|i|entry(&format!("item{i}"),i)).collect::<Vec<_>>();
    assert!(matches!(s.append(&token,&too_many),Err(Failure::Admission(_))));
    let mut huge=entry("huge",7);huge.display_name="x".repeat(1024*1024);
    assert!(matches!(s.append(&token,&[huge]),Err(Failure::Admission(_))));
    assert_eq!(s.token(1).unwrap(),token);assert!(!s.stopped());
    let next=s.append(&token,&[entry("valid.txt",1)]).unwrap();
    s.reopen().unwrap();assert_eq!(s.token(1).unwrap(),next);assert_eq!(s.counts(1).unwrap(),(2,2));
}
#[test]
fn owner_and_name_chain_pins_deny_competition_and_replacement(){
    let parent=fixture("ownership");let s=OwnedStore::create(&parent,OsStr::new("owned"),limits()).unwrap();
    assert!(OpenOptions::new().read(true).write(true).share_mode(0).open(s.path().join("owner.lock")).is_err());
    assert!(fs::rename(s.path(),parent.join("moved")).is_err());
    assert!(fs::rename(s.path().join("temp"),s.path().join("moved-temp")).is_err());
    assert!(fs::rename(s.path().join(MAIN),s.path().join("moved-main")).is_err());
    assert!(fs::rename(&parent,parent.with_extension("moved")).is_err());
    assert!(!s.scope.volume_allowed());assert!(s.scope.inspect_only());
    assert!(s.scope.authorize(s.path()).is_err());
    assert!(s.scope.compact_file_lease("other.sqlite").is_err());
    assert!(OwnedStore::create(&parent,OsStr::new("owned"),limits()).is_err());
}
#[test]
fn foreign_header_identity_and_sidecars_are_retained(){
    let parent=fixture("foreign");
    for suffix in ["-wal","-shm","-journal"]{
        let name=format!("sidecar-{}",suffix.trim_start_matches('-'));
        let mut s=OwnedStore::reserve(&parent,OsStr::new(&name),limits()).unwrap();
        let side=s.path().join(format!("{MAIN}{suffix}"));fs::write(&side,b"foreign sidecar").unwrap();
        assert!(s.connect(OpenMode::ReservedEmpty).is_err());
        assert_eq!(fs::read(&side).unwrap(),b"foreign sidecar");
        assert_eq!(fs::metadata(s.path().join(MAIN)).unwrap().len(),0);
    }
    let mut s=OwnedStore::create(&parent,OsStr::new("header"),limits()).unwrap();
    s.create_root(root()).unwrap();s.checkpoint().unwrap();s.close_connection().unwrap();
    let file=s.path().join(MAIN);let mut bytes=fs::read(&file).unwrap();bytes[68..72].copy_from_slice(&123u32.to_be_bytes());
    fs::write(&file,&bytes).unwrap();
    assert!(s.connect(OpenMode::Existing).is_err());assert_eq!(fs::read(&file).unwrap(),bytes);
    s.sidecars_absent().unwrap();
    let mut s=OwnedStore::create(&parent,OsStr::new("identity"),limits()).unwrap();
    s.create_root(root()).unwrap();let identity=s.identity.unwrap();s.checkpoint().unwrap();s.close_connection().unwrap();
    let file=s.path().join(MAIN);let mut bytes=fs::read(&file).unwrap();
    let positions=bytes.windows(16).enumerate().filter_map(|(i,b)|(b==identity).then_some(i)).collect::<Vec<_>>();
    // The rowid table and its BLOB primary-key index each contain the value.
    assert_eq!(positions.len(),2);for position in positions{bytes[position..position+16].copy_from_slice(&[77;16]);}
    fs::write(&file,&bytes).unwrap();
    assert!(s.connect(OpenMode::Existing).is_err());assert!(s.stopped());
    assert_eq!(fs::read(&file).unwrap(),bytes);s.sidecars_absent().unwrap();
}
#[test]
fn existing_directory_collision_never_adopts_or_modifies_foreign_content(){
    let parent=fixture("collision");let foreign=parent.join("foreign");fs::create_dir(&foreign).unwrap();
    fs::write(foreign.join("sentinel"),b"do not adopt").unwrap();
    assert!(OwnedStore::create(&parent,OsStr::new("foreign"),limits()).is_err());
    assert_eq!(fs::read(foreign.join("sentinel")).unwrap(),b"do not adopt");
    assert_eq!(fs::read_dir(&foreign).unwrap().count(),1);
    assert!(OwnedStore::create(&parent,OsStr::new("../outside"),limits()).is_err());
    let read=ReadScope::private(vec![parent.clone()]).unwrap();
    assert!(read.compact_file_lease(MAIN).is_err());assert!(!read.volume_allowed());
}

#[test]
fn observed_format_four_header_is_rejected_before_settings_without_file_changes(){
 let parent=fixture("observed-old-header");let mut s=OwnedStore::create(&parent,OsStr::new("owned"),limits()).unwrap();
 s.checkpoint().unwrap();s.close_connection().unwrap();s.sidecars_absent().unwrap();
 let file=s.path().join(MAIN);let mut bytes=fs::read(&file).unwrap();assert_eq!(u32::from_be_bytes(bytes[60..64].try_into().unwrap()),6);
 bytes[60..64].copy_from_slice(&4u32.to_be_bytes());fs::write(&file,&bytes).unwrap();
 let before=fs::read(&file).unwrap();let error=s.connect(OpenMode::Existing).unwrap_err();
 assert!(format!("{error:?}").contains("foreign/incomplete compact format-6 header"));
 assert!(s.store.is_none());assert_eq!(fs::read(&file).unwrap(),before);s.sidecars_absent().unwrap();
}

#[path="compact_capacity_product_tests.rs"]
mod capacity_product;

// Real ordinary append admission; not native enumeration or a physical512MiB write.
#[test]
fn explicit_512mib_long_name_append_refusal_is_not_started_and_keeps_rows(){
 use crate::capacity_runtime::compact::Capacity;
 use crate::capacity_space::{Sampler,windows::WindowsSampler};
 let deadline=std::time::Instant::now()+std::time::Duration::from_secs(180);
 let parent=fixture("explicit-append-long");let mut sampler=WindowsSampler;let space=sampler.bind(&parent).unwrap();
 assert!(sampler.available(&space.volume).unwrap()>=2*1024*1024*1024,"requires real2GiB headroom; floor remains enforced");
 let configured=Limits{capacity:Capacity::Explicit(512*1024*1024),max_batch_bytes:1024*1024};
 assert_eq!(configured.capacity,Capacity::Explicit(512*1024*1024));
 let mut store=OwnedStore::create(&parent,OsStr::new("owned"),configured).unwrap();let mut token=store.create_root(root()).unwrap();
 let suffix="x".repeat(220);let name=|i:usize|format!("file-{i:06}-{suffix}.txt");let mut committed=0usize;let mut rejected=false;
 for first in (0..16384usize).step_by(128){
  assert!(std::time::Instant::now()<deadline,"explicit append bounded deadline");
  let rows=(first..first+128).map(|i|entry(&name(i),i as u32+1)).collect::<Vec<_>>();
  let before=token.clone();let counts=store.counts(1).unwrap();
  match store.append(&token,&rows){
   Ok(next)=>{token=next;committed+=128;},
   Err(Failure::Core(core::Error::Transaction(f)))=>{
    assert_eq!(f.phase,core::TransactionPhase::Begin);assert_eq!(f.end,TransactionEnd::NotStarted);
    let native=f.native.expect("guarded admission evidence required");assert_eq!(native.phase,crate::guarded_sql::Phase::Admission);assert_eq!(native.end,crate::guarded_sql::End::NotStarted);
    assert!(native.message.contains("compact file estimate exceeds budget"),"wrong refusal: {native:?}");
    assert!(!store.stopped());assert_eq!(store.token(1).unwrap(),before);assert_eq!(store.counts(1).unwrap(),counts);
    assert!(committed>0,"must retain real previously committed entries");
    let actual=all(&mut store,&before);assert_eq!(actual.len(),committed);
    let by_name=actual.iter().map(|e|(e.display_name.clone(),e)).collect::<std::collections::BTreeMap<_,_>>();assert_eq!(by_name.len(),committed);
    for i in 0..committed{let wanted=entry(&name(i),i as u32+1);let got=by_name.get(&wanted.display_name).unwrap();assert_eq!(got.file_id,wanted.file_id);assert_eq!(got.name,wanted.components[0]);assert_eq!(got.metadata,wanted.metadata);assert_eq!(got.verification,wanted.verification);assert_eq!(store.get(&before,got.location).unwrap(),**got);}
    store.check().unwrap();println!("EXPLICIT_APPEND_NOT_STARTED first={first} committed={committed} preserved=true live_peak_unmeasured=true");rejected=true;break
   },
   Err(other)=>panic!("wrong error at first={first}: {other:?}"),
  }
 }
 assert!(rejected,"explicit cap did not reject within16384 synthetic entries; do not silently widen limits");
 assert!(std::time::Instant::now()<deadline);
}
