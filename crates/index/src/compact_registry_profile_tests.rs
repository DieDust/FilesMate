//! R21: actual registry replacement plus exact-root write-compatible profile pin.
//! No owner.lock in the isolated rename/replace guard fixture, so it cannot
//! accidentally provide the no-delete guarantee being tested.
use super::*;
#[test]
fn profile_lease_real_session_reserves_confirms_closes_clean_and_recovers(){
 let(_,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let mut session=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap();
 let identity=session.store.identity().unwrap();register_sample(&mut session);
 let record=disk_registry(&b);assert_eq!(record["revision"],2);assert_eq!(record["active"]["state"]["state"],"Dirty");
 assert!(!record["active"]["identity"].is_null());assert_eq!(record["active"]["name"],name(1));
 assert!(b.namespace.path.join(name(1)).join("compact-r6.sqlite").is_file());
 session.clean_close(&mut settings,&gate,&Cancel::default()).unwrap();assert_eq!(disk_registry(&b)["active"]["state"]["state"],"Clean");drop(settings);
 let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();let mut recovered=start(&mut settings,&b,&gate,Decision::RecoverOnly,2).unwrap();
 assert_eq!(recovered.store.identity().unwrap(),identity);assert!(recovered.store.durable_state(17).is_ok());assert_dirty(&b);
 assert!(!b.namespace.path.join(name(2)).exists());recovered.clean_close(&mut settings,&gate,&Cancel::default()).unwrap();
 assert_eq!(disk_registry(&b)["active"]["state"]["state"],"Clean");assert!(!b.profile.path.join("compact-startup-v1.pending").exists());
}
#[test]
fn profile_lease_refuses_nonprivate_multiple_descendant_alias_and_wrong_identity(){
 let(_,b)=fixture();let scope=ReadScope::from_binding(ReadBinding::Private{version:1,roots:vec![b.profile.clone()]}).unwrap();
 assert!(scope.compact_registry_profile_lease(&b.profile).is_ok());
 assert!(ReadScope::ordinary().compact_registry_profile_lease(&b.profile).is_err());
 let inspect=ReadScope::from_binding(ReadBinding::InspectStore{version:1,cache:b.profile.clone()}).unwrap();assert!(inspect.compact_registry_profile_lease(&b.profile).is_err());
 let multiple=ReadScope::private(vec![b.profile.path.clone(),b.namespace.path.clone()]).unwrap();assert!(multiple.compact_registry_profile_lease(&b.profile).is_err());
 let child=b.profile.path.join("descendant");fs::create_dir(&child).unwrap();assert!(scope.compact_registry_profile_lease(&locate(child)).is_err());
 let mut wrong=b.profile.clone();wrong.id.object^=1;assert!(scope.compact_registry_profile_lease(&wrong).is_err());
 let mut alias=b.profile.clone();alias.path.push(".");assert!(scope.compact_registry_profile_lease(&alias).is_err());
}
#[test]
fn profile_lease_replacement_and_no_delete_chain_guard_without_settings_owner(){
 let(root,b)=fixture();assert!(!b.profile.path.join("owner.lock").exists());
 let scope=ReadScope::from_binding(ReadBinding::Private{version:1,roots:vec![b.profile.clone()]}).unwrap();
 let lease=scope.compact_registry_profile_lease(&b.profile).unwrap();
 let from=b.profile.path.join("owned.pending");let to=b.profile.path.join("owned.json");fs::write(&from,b"exact staged bytes").unwrap();
 fm_platform_windows::replace_owned_file(&from,&to).unwrap();assert_eq!(fs::read(&to).unwrap(),b"exact staged bytes");assert!(!from.exists());
 assert!(!fixture_rename_probe(&b.profile.path));assert!(!fixture_rename_probe(&root));lease.verify(&b.profile).unwrap();
 drop(lease);drop(scope);assert!(fixture_rename_probe(&b.profile.path));assert!(fixture_rename_probe(&root));
 assert_eq!(locate(b.profile.path.clone()),b.profile);assert!(!b.profile.path.join("owner.lock").exists());
}
#[test]
fn profile_registry_unknown_pending_preserved_and_failure_latched_without_child(){
 let(_,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let pending=b.profile.path.join("compact-startup-v1.pending");fs::write(&pending,b"unknown pending must stay").unwrap();
 let first=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).err().expect("unknown pending must refuse registry reservation");assert!(first.contains("pending"));
 assert_eq!(fs::read(&pending).unwrap(),b"unknown pending must stay");assert!(!b.profile.path.join("compact-startup-v1.json").exists());assert_eq!(fs::read_dir(&b.namespace.path).unwrap().count(),0);
 let second=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,2).err().expect("same Store must retain registry failure latch");assert!(second.contains("uncertain")||second.contains("poison"));
 assert_eq!(fs::read(&pending).unwrap(),b"unknown pending must stay");assert_eq!(fs::read_dir(&b.namespace.path).unwrap().count(),0);
}

#[test]
fn overlapping_profile_source_or_namespace_refused_before_sync_or_async_registry_io(){
 for layout in 0..6{
  let(root,mut b)=fixture();let mut source=locate(root.join("source"));
  match layout{
   0=>b.namespace=b.profile.clone(),
   1=>{let n=b.profile.path.join("nested-namespace");fs::create_dir(&n).unwrap();b.namespace=locate(n);},
   2=>b.namespace=locate(root.clone()),
   3=>source=b.profile.clone(),
   4=>{let p=b.profile.path.join("nested-source");fs::create_dir(&p).unwrap();source=locate(p);},
   5=>source=locate(root.clone()),_=>unreachable!(),
  }
  let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
  let before=fs::read(b.profile.path.join("settings.json")).unwrap();
  let err=Session::start(&mut settings,b.clone(),&gate,&Cancel::default(),Decision::ExplicitRebuild,limits(),name(1),policy(),ReadBinding::Ordinary,source.clone(),Default::default()).err().expect("overlap must refuse");assert!(err.contains("disjoint"));
  let owner=crate::compact_settings_handoff::start(settings,gate.clone()).unwrap();
  let err=crate::compact_settings_handoff::source::Source::start(&owner.registry,b.clone(),&gate,&Cancel::default(),Decision::ExplicitRebuild,limits(),name(1),policy(),ReadBinding::Ordinary,source,Default::default()).err().expect("async overlap must refuse");assert!(err.contains("disjoint"));
  owner.stop();owner.join().unwrap();
  assert_eq!(fs::read(b.profile.path.join("settings.json")).unwrap(),before);
  assert!(!b.profile.path.join("compact-startup-v1.pending").exists());assert!(!b.profile.path.join("compact-startup-v1.json").exists());assert!(!b.namespace.path.join(name(1)).exists());
 }
}
