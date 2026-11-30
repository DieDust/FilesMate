use super::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64,Ordering};
static NEXT:AtomicU64=AtomicU64::new(1);
fn stamp()->SourceStamp{SourceStamp::new(LocatedFile{path:PathBuf::from(r"C:\registry-source"),id:fm_contracts::FileId{volume:1,object:2}},b"complete fixture policy".to_vec()).unwrap()}
fn name(n:u32)->String{format!("store-{n:032x}")}
fn locate(path:PathBuf)->LocatedFile{
 let h=fm_platform_windows::directory_lease(&path).unwrap();
 LocatedFile{id:fm_platform_windows::identity(&h).unwrap(),path}
}
fn fixture()->(PathBuf,Store,Binding){
 let base=std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").map(PathBuf::from).expect("explicit owned fixture root required");
 let root=base.join(format!("registry-r11-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
 fs::create_dir(&root).unwrap();let profile=root.join("settings");let namespace=root.join("compact");
 fs::create_dir(&profile).unwrap();fs::create_dir(&namespace).unwrap();
 let b=Binding{profile:locate(profile.clone()),namespace:locate(namespace)};
 let (s,_)=Store::open(profile,None).unwrap();(root,s,b)
}
// Opaque bytes exercise only settings I/O. The bridge tests use real receipts.
fn seed_clean(s:&mut Store,b:&Binding){
 let mut r=s.compact_registry(b.clone()).unwrap();r.reserve_new(name(1),stamp()).unwrap();
 let child=b.namespace.path.join(name(1));fs::create_dir(&child).unwrap();r.confirm_created(locate(child)).unwrap();
 let rev=r.revision();r.publish_clean(rev,&name(1),&stamp(),b"fixture-receipt".to_vec()).unwrap();
}
#[test]
fn clean_cold_start_marks_dirty_before_return(){
 let (_,mut s,b)=fixture();seed_clean(&mut s,&b);drop(s);
 let (mut s,_)=Store::open(b.profile.path.clone(),None).unwrap();
 {let mut r=s.compact_registry(b.clone()).unwrap();assert_eq!(r.mark_dirty(&stamp()).unwrap(),Some(b"fixture-receipt".to_vec()));}
 drop(s);let (mut s,_)=Store::open(b.profile.path.clone(),None).unwrap();
 assert!(s.compact_registry(b).unwrap().mark_dirty(&stamp()).unwrap().is_none());
}
#[test]
fn dirty_reservation_survives_before_create_crash_without_fabricating_identity(){
 let (_,mut s,b)=fixture();{let mut r=s.compact_registry(b.clone()).unwrap();r.reserve_new(name(1),stamp()).unwrap();}drop(s);
 assert!(!b.namespace.path.join(name(1)).exists());
 let (mut s,_)=Store::open(b.profile.path.clone(),None).unwrap();let mut r=s.compact_registry(b).unwrap();
 assert!(r.mark_dirty(&stamp()).unwrap().is_none());assert_eq!(r.active_name(),Some(name(1).as_str()));
 assert_eq!(r.registered_children(),vec![RegisteredChild{name:name(1),identity:None}]);
 assert!(r.reserve_new(name(1),stamp()).is_err());
 let rev=r.revision();assert!(r.publish_clean(rev,&name(1),&stamp(),vec![1]).is_err());
}
#[test]
fn reservations_retain_every_old_name_and_stop_at_fixed_limit(){
 let (_,mut s,b)=fixture();let mut r=s.compact_registry(b.clone()).unwrap();
 for n in 1..=32{r.reserve_new(name(n),stamp()).unwrap();}
 assert_eq!(r.registered_children().len(),32);assert!(r.reserve_new(name(33),stamp()).is_err());
 assert!(r.registered_children().iter().all(|c|c.identity.is_none()));
 assert!(fs::read_dir(&b.namespace.path).unwrap().next().is_none());
}
#[test]
fn wrong_profile_namespace_revision_and_marker_refused(){
 let (_,mut s,b)=fixture();seed_clean(&mut s,&b);
 let mut wrong=b.clone();wrong.namespace.id.object^=1;assert!(s.compact_registry(wrong).is_err());
 let mut wrong=b.clone();wrong.profile.id.object^=1;assert!(s.compact_registry(wrong).is_err());
 let mut r=s.compact_registry(b).unwrap();let old=r.revision();r.mark_dirty(&stamp()).unwrap();
 assert!(r.publish_clean(old,&name(1),&stamp(),vec![1]).is_err());assert!(r.reserve_new("../marker".into(),stamp()).is_err());
}
#[test]
fn pending_write_blockage_keeps_old_clean_and_poisons_instance(){
 let (_,mut s,b)=fixture();seed_clean(&mut s,&b);let original=fs::read(b.profile.path.join(FILE)).unwrap();
 fs::write(b.profile.path.join(TEMP),b"partial write").unwrap();
 let mut r=s.compact_registry(b.clone()).unwrap();assert!(r.mark_dirty(&stamp()).is_err());assert!(r.poisoned);
 assert!(r.mark_dirty(&stamp()).unwrap_err().contains("stopped"));
 assert_eq!(fs::read(b.profile.path.join(FILE)).unwrap(),original);
 assert_eq!(fs::read(b.profile.path.join(TEMP)).unwrap(),b"partial write");
}
#[test]
fn store_lock_blocks_second_owner_and_precomparison_change(){
 let (_,mut s,b)=fixture();seed_clean(&mut s,&b);assert!(Store::open(b.profile.path.clone(),None).is_err());
 let mut r=s.compact_registry(b.clone()).unwrap();fs::write(b.profile.path.join(FILE),b"{}").unwrap();
 assert!(r.mark_dirty(&stamp()).is_err());assert!(r.poisoned);
 assert_eq!(fs::read(b.profile.path.join(FILE)).unwrap(),b"{}");
}
#[test]
fn malformed_unknown_fields_and_truncation_fail_closed(){
 let (_,mut s,b)=fixture();seed_clean(&mut s,&b);let p=b.profile.path.join(FILE);
 let bytes=fs::read(&p).unwrap();let mut v:serde_json::Value=serde_json::from_slice(&bytes).unwrap();v["unexpected"]=true.into();
 fs::write(&p,serde_json::to_vec(&v).unwrap()).unwrap();assert!(s.compact_registry(b.clone()).is_err());
 fs::write(&p,b"{\"version\":").unwrap();assert!(s.compact_registry(b).is_err());
}
#[test]
fn creation_confirmation_binds_exact_child_and_cannot_be_reused(){
 let (_,mut s,b)=fixture();let mut r=s.compact_registry(b.clone()).unwrap();r.reserve_new(name(1),stamp()).unwrap();
 let path=b.namespace.path.join(name(1));fs::create_dir(&path).unwrap();let file=locate(path);
 let mut wrong=file.clone();wrong.path=b.namespace.path.join(name(2));assert!(r.confirm_created(wrong).is_err());
 let mut wrong=file.clone();wrong.id.volume^=1;assert!(r.confirm_created(wrong).is_err());
 r.confirm_created(file.clone()).unwrap();assert!(r.confirm_created(file.clone()).is_err());
 assert_eq!(r.registered_children()[0].identity,Some(file));
}
#[test]
fn registry_hard_link_is_rejected_without_touching_alias(){
 let(root,mut s,b)=fixture();seed_clean(&mut s,&b);let path=b.profile.path.join(FILE);let before=fs::read(&path).unwrap();
 let alias=root.join("registry-alias");fs::hard_link(&path,&alias).unwrap();
 assert!(s.compact_registry(b).is_err());assert_eq!(fs::read(alias).unwrap(),before);
}
#[test]
fn registry_retains_no_profile_delete_denial_handle_between_transactions(){
 use std::os::windows::fs::OpenOptionsExt;
 let(_,mut s,b)=fixture();let mut r=s.compact_registry(b.clone()).unwrap();r.reserve_new(name(1),stamp()).unwrap();
 // Asking for DELETE access does not delete anything. An idle directory pin
 // without FILE_SHARE_DELETE would reject this, unlike the leaf owner.lock.
 let h=OpenOptions::new().access_mode(0x00010000).share_mode(7)
  .custom_flags(0x02000000|0x00200000).open(&b.profile.path).unwrap();drop(h);
 assert_eq!(r.active_name(),Some(name(1).as_str()));
}
#[test]
fn fault_after_compare_withholds_receipt_without_pending_or_new_revision(){
 let(_,mut s,b)=fixture();seed_clean(&mut s,&b);let original=fs::read(b.profile.path.join(FILE)).unwrap();
 let mut r=s.compact_registry(b.clone()).unwrap();let revision=r.revision();
 FAULT.with(|f|f.set(Some(FaultPoint::AfterCompare)));
 assert!(r.mark_dirty(&stamp()).unwrap_err().contains("AfterCompare"));assert!(r.poisoned);assert_eq!(r.revision(),revision);
 assert_eq!(fs::read(b.profile.path.join(FILE)).unwrap(),original);assert!(!b.profile.path.join(TEMP).exists());
 assert!(r.mark_dirty(&stamp()).unwrap_err().contains("stopped"));
}
#[test]
fn flush_and_pre_replace_faults_preserve_pending_and_poison_without_receipt(){
 for point in [FaultPoint::BeforeSync,FaultPoint::AfterSync,FaultPoint::BeforeReplace]{
  let(_,mut s,b)=fixture();seed_clean(&mut s,&b);let original=fs::read(b.profile.path.join(FILE)).unwrap();
  let mut r=s.compact_registry(b.clone()).unwrap();let revision=r.revision();FAULT.with(|f|f.set(Some(point)));
  assert!(r.mark_dirty(&stamp()).unwrap_err().contains("injected registry fault"));assert!(r.poisoned);assert_eq!(r.revision(),revision);
  assert_eq!(fs::read(b.profile.path.join(FILE)).unwrap(),original);
  let pending:Record=serde_json::from_slice(&fs::read(b.profile.path.join(TEMP)).unwrap()).unwrap();
  assert!(matches!(pending.active.unwrap().state,State::Dirty));
  assert!(r.mark_dirty(&stamp()).unwrap_err().contains("stopped"));
  drop(r);assert!(s.compact_registry(b.clone()).is_err(),"new wrapper must not reset owner poison");
  assert!(s.compact_registry_poisoned);assert!(!s.blocked);
 }
}
#[test]
fn post_replace_unknown_completion_never_returns_receipt_or_updates_in_memory_revision(){
 let(_,mut s,b)=fixture();seed_clean(&mut s,&b);let mut r=s.compact_registry(b.clone()).unwrap();let revision=r.revision();
 FAULT.with(|f|f.set(Some(FaultPoint::AfterReplace)));
 assert!(r.mark_dirty(&stamp()).unwrap_err().contains("AfterReplace"));assert!(r.poisoned);assert_eq!(r.revision(),revision);
 let disk:Record=serde_json::from_slice(&fs::read(b.profile.path.join(FILE)).unwrap()).unwrap();
 assert_eq!(disk.revision,revision+1);assert!(matches!(disk.active.unwrap().state,State::Dirty));
 assert!(!b.profile.path.join(TEMP).exists());assert!(r.mark_dirty(&stamp()).unwrap_err().contains("stopped"));
 assert!(r.reserve_new(name(2),stamp()).unwrap_err().contains("stopped"));
 assert!(r.publish_clean(revision,&name(1),&stamp(),vec![1]).unwrap_err().contains("stopped"));drop(r);
 // Rebuilding a short wrapper in the SAME settings owner must not revive writes.
 assert!(s.compact_registry(b.clone()).is_err());assert!(s.compact_registry_poisoned);assert!(!s.blocked);
 // The latch is registry-specific, not a poison of unrelated settings saves.
 let snapshot:crate::Snapshot=serde_json::from_slice(&fs::read(b.profile.path.join("settings.json")).unwrap()).unwrap();
 s.save(&snapshot).unwrap();assert!(s.compact_registry(b.clone()).is_err());
 drop(s);
 // Only a new exclusive settings owner may read the real disk outcome anew.
 // It sees Dirty, not a fabricated receipt. SQLite's independent gate is untouched.
 let(mut s,_)=Store::open(b.profile.path.clone(),None).unwrap();
 assert!(s.compact_registry(b).unwrap().mark_dirty(&stamp()).unwrap().is_none());
}

#[test]
fn exact_source_mismatch_withholds_clean_receipt_without_registry_changes(){
 let(_,mut s,b)=fixture();seed_clean(&mut s,&b);let before=fs::read(b.profile.path.join(FILE)).unwrap();
 let mut r=s.compact_registry(b.clone()).unwrap();let revision=r.revision();
 for kind in 0..4{let mut wrong=stamp();match kind{0=>wrong.root.id.object+=1,1=>wrong.root.path.push("different"),2=>wrong.policy.push(0),_=>wrong.ordinary_version+=1}
  assert!(r.active_source_matches(&wrong).is_err());assert!(r.mark_dirty(&wrong).is_err());
  assert_eq!(r.revision(),revision);assert!(!r.poisoned);assert_eq!(fs::read(b.profile.path.join(FILE)).unwrap(),before);
 }
 assert!(r.mark_dirty(&stamp()).unwrap().is_some());
 let dirty=fs::read(b.profile.path.join(FILE)).unwrap();let mut wrong=stamp();wrong.policy.push(1);
 assert!(r.publish_clean(r.revision(),&name(1),&wrong,vec![1]).is_err());assert_eq!(fs::read(b.profile.path.join(FILE)).unwrap(),dirty);
}
#[test]
fn legacy_without_stamp_requires_explicit_retirement_not_implicit_adoption(){
 let(_,mut s,b)=fixture();seed_clean(&mut s,&b);let path=b.profile.path.join(FILE);
 let mut old:serde_json::Value=serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();old["version"]=1.into();old["active"].as_object_mut().unwrap().remove("source");
 fs::write(&path,serde_json::to_vec(&old).unwrap()).unwrap();let before=fs::read(&path).unwrap();
 let mut r=s.compact_registry(b.clone()).unwrap();assert!(r.mark_dirty(&stamp()).is_err());assert_eq!(fs::read(&path).unwrap(),before);
 r.reserve_new(name(2),stamp()).unwrap();assert_eq!(r.record.version,2);assert_eq!(r.record.retained.len(),1);assert_eq!(r.record.retained[0].name,name(1));
 assert_eq!(r.active_name(),Some(name(2).as_str()));assert!(r.mark_dirty(&stamp()).unwrap().is_none());
 assert!(b.namespace.path.join(name(1)).exists());assert!(!b.namespace.path.join(name(2)).exists());
 drop(r);old["active"]["source"]=serde_json::Value::Null;fs::write(&path,serde_json::to_vec(&old).unwrap()).unwrap();assert!(s.compact_registry(b).is_err());
}
#[test]
fn unknown_source_version_can_only_be_retained_by_explicit_new_reservation(){
 let(_,mut s,b)=fixture();seed_clean(&mut s,&b);let path=b.profile.path.join(FILE);
 let mut record:serde_json::Value=serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();record["active"]["source"]["version"]=99.into();
 fs::write(&path,serde_json::to_vec(&record).unwrap()).unwrap();let before=fs::read(&path).unwrap();
 let mut r=s.compact_registry(b.clone()).unwrap();assert!(r.mark_dirty(&stamp()).is_err());assert_eq!(fs::read(&path).unwrap(),before);
 r.reserve_new(name(2),stamp()).unwrap();assert_eq!(r.registered_children().len(),2);assert!(r.record.retained[0].identity.is_some());
}
#[test]
fn explicit_reservation_never_recovers_old_clean_or_copies_source_to_retained(){
 let(_,mut s,b)=fixture();seed_clean(&mut s,&b);let mut r=s.compact_registry(b.clone()).unwrap();
 let mut next=stamp();next.policy=b"changed complete policy".to_vec();r.reserve_new(name(2),next.clone()).unwrap();
 assert!(r.active_source_matches(&stamp()).is_err());assert!(r.mark_dirty(&next).unwrap().is_none());
 let data=serde_json::to_value(&r.record).unwrap();assert!(data["retained"][0].get("source").is_none());assert!(data["retained"][0].get("state").is_none());
 assert!(b.namespace.path.join(name(1)).exists());assert!(!b.namespace.path.join(name(2)).exists());
}
#[test]
fn source_and_combined_serialized_budget_fail_before_poison_or_pending_write(){
 let(_,mut s,b)=fixture();seed_clean(&mut s,&b);let before=fs::read(b.profile.path.join(FILE)).unwrap();
 assert!(SourceStamp::new(stamp().root,vec![255;MAX_SOURCE]).is_err(),"raw <=64KiB is not serialized <=64KiB");
 let mut r=s.compact_registry(b.clone()).unwrap();let mut too_large=stamp();too_large.policy=vec![255;MAX_SOURCE];
 assert!(r.reserve_new(name(2),too_large).is_err());assert_eq!(fs::read(b.profile.path.join(FILE)).unwrap(),before);assert!(!r.poisoned);assert!(!b.profile.path.join(TEMP).exists());
 r.mark_dirty(&stamp()).unwrap();let dirty=fs::read(b.profile.path.join(FILE)).unwrap();
 assert!(r.publish_clean(r.revision(),&name(1),&stamp(),vec![255;MAX/2]).is_err());
 assert_eq!(fs::read(b.profile.path.join(FILE)).unwrap(),dirty);assert!(!r.poisoned);assert!(!b.profile.path.join(TEMP).exists());
}
#[test]
fn repeated_policy_rebuilds_store_only_one_bounded_active_stamp(){
 let(_,mut s,b)=fixture();let mut r=s.compact_registry(b.clone()).unwrap();
 for i in 1..=32{let mut next=stamp();next.policy=vec![9;12000];next.policy.push(i as u8);r.reserve_new(name(i),next).unwrap();}
 let bytes=fs::read(b.profile.path.join(FILE)).unwrap();assert!(bytes.len()<MAX_SOURCE+16384);
 let value:serde_json::Value=serde_json::from_slice(&bytes).unwrap();assert_eq!(value["retained"].as_array().unwrap().len(),31);
 assert!(value["retained"].as_array().unwrap().iter().all(|v|v.get("source").is_none()));
 assert!(r.reserve_new(name(33),stamp()).is_err());
}

#[test]
fn duplicate_registry_and_source_fields_are_rejected_without_file_changes(){
 let(_,mut s,b)=fixture();seed_clean(&mut s,&b);let path=b.profile.path.join(FILE);
 let clean=String::from_utf8(fs::read(&path).unwrap()).unwrap();
 let cases=[
  clean.replacen("\"version\":2", "\"version\":2,\"version\":2",1),
  clean.replacen("\"revision\":", "\"revision\":0,\"revision\":",1),
  clean.replacen("\"source\":", "\"source\":null,\"source\":",1),
 ];
 for bytes in cases{
  assert_ne!(bytes,clean);fs::write(&path,bytes.as_bytes()).unwrap();
  assert!(s.compact_registry(b.clone()).is_err());assert_eq!(fs::read(&path).unwrap(),bytes.as_bytes());
  assert!(!b.profile.path.join(TEMP).exists());assert!(!s.compact_registry_poisoned);
 }
 let mut legacy:serde_json::Value=serde_json::from_str(&clean).unwrap();legacy["version"]=1.into();legacy["active"].as_object_mut().unwrap().remove("source");
 let legacy=serde_json::to_string(&legacy).unwrap();
 for bytes in [legacy.replacen("\"version\":1","\"version\":1,\"version\":1",1),legacy.replacen("\"revision\":","\"revision\":0,\"revision\":",1)]{
  assert_ne!(bytes,legacy);fs::write(&path,bytes.as_bytes()).unwrap();assert!(s.compact_registry(b.clone()).is_err());
  assert_eq!(fs::read(&path).unwrap(),bytes.as_bytes());assert!(!b.profile.path.join(TEMP).exists());
 }
}

#[test]
fn live_registry_cas_stays_dirty_rotates_revision_and_rejects_replayed_authority(){
 let(_,mut s,b)=fixture();seed_clean(&mut s,&b);let mut r=s.compact_registry(b.clone()).unwrap();let(_,permit)=r.mark_dirty_with_live(&stamp()).unwrap().unwrap();let identity=permit.identity.clone();let rev=r.revision();
 // Adversarial duplicate exists only inside this private test; public authority
 // has no Clone/Deserialize/constructor and cannot be copied by consumers.
 let duplicate=LivePermit{owner:permit.owner.clone(),binding:permit.binding.clone(),source:permit.source.clone(),name:permit.name.clone(),identity:permit.identity.clone(),revision:permit.revision};
 let next=r.resume_live(permit,&stamp(),&name(1),&identity,rev).unwrap();assert_eq!(r.revision(),rev+1);assert!(r.mark_dirty(&stamp()).unwrap().is_none());assert!(r.resume_live(duplicate,&stamp(),&name(1),&identity,rev).is_err());assert!(matches!(r.record.active.as_ref().unwrap().state,State::Dirty));assert_eq!(next.revision,rev+1);
}
#[test]
fn live_registry_cap_cannot_survive_settings_owner_restart_or_come_from_dirty_json(){
 let(_,mut s,b)=fixture();seed_clean(&mut s,&b);let permit={let mut r=s.compact_registry(b.clone()).unwrap();r.mark_dirty_with_live(&stamp()).unwrap().unwrap().1};let identity=permit.identity.clone();let rev=permit.revision;drop(s);
 let(mut s,_)=Store::open(b.profile.path.clone(),None).unwrap();let mut r=s.compact_registry(b.clone()).unwrap();let before=fs::read(b.profile.path.join(FILE)).unwrap();assert!(r.mark_dirty_with_live(&stamp()).unwrap().is_none());assert!(r.resume_live(permit,&stamp(),&name(1),&identity,rev).is_err());assert_eq!(fs::read(b.profile.path.join(FILE)).unwrap(),before);
}
#[test]
fn live_registry_source_child_identity_and_revision_mismatch_never_commit(){
 for field in 0..4{let(_,mut s,b)=fixture();seed_clean(&mut s,&b);let mut r=s.compact_registry(b.clone()).unwrap();let(_,permit)=r.mark_dirty_with_live(&stamp()).unwrap().unwrap();let mut source=stamp();let mut identity=permit.identity.clone();let mut rev=permit.revision;let mut child=name(1);match field{0=>source.policy.push(9),1=>identity.id.object^=1,2=>rev+=1,_=>child=name(2)}let before=fs::read(b.profile.path.join(FILE)).unwrap();assert!(r.resume_live(permit,&source,&child,&identity,rev).is_err());assert_eq!(fs::read(b.profile.path.join(FILE)).unwrap(),before);}
}
#[test]
fn live_registry_prewrite_and_uncertain_replace_errors_never_publish_clean_or_reissue_cap(){
 for point in [FaultPoint::AfterCompare,FaultPoint::AfterReplace]{let(_,mut s,b)=fixture();seed_clean(&mut s,&b);let mut r=s.compact_registry(b.clone()).unwrap();let(_,permit)=r.mark_dirty_with_live(&stamp()).unwrap().unwrap();let identity=permit.identity.clone();let rev=permit.revision;FAULT.with(|f|f.set(Some(point)));assert!(r.resume_live(permit,&stamp(),&name(1),&identity,rev).is_err());assert!(r.poisoned);let record=decode_record(&fs::read(b.profile.path.join(FILE)).unwrap()).unwrap();assert!(matches!(record.active.unwrap().state,State::Dirty));assert!(r.mark_dirty_with_live(&stamp()).is_err());}
}
