use super::*;
use fm_contracts::{LocatedFile,PauseGuard};
use std::{fs,path::{Path,PathBuf},sync::mpsc,thread,time::{Duration,Instant}};
use filesmate_compact_index_slice::durable::{Namespace,Start,Terminal,State};
use filesmate_compact_index_slice::{Metadata,Verification};
fn name(n:u32)->String{format!("store-{n:032x}")}
fn limits()->Limits{Limits{capacity:crate::capacity_runtime::compact::Capacity::Explicit(512*1024*1024),max_batch_bytes:1024*1024}}
fn policy()->RebuildPolicy{RebuildPolicy{max_children:3,max_retained_bytes:512*1024*1024,build_reserve_bytes:64*1024*1024,free_floor_bytes:64*1024*1024}}
fn locate(path:PathBuf)->LocatedFile{let h=fm_platform_windows::directory_lease(&path).unwrap();LocatedFile{id:fm_platform_windows::identity(&h).unwrap(),path}}
fn fixture()->(PathBuf,Binding){
 let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root"));
 let root=base.join(format!("registry-bridge-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
 fs::create_dir(&root).unwrap();let p=root.join("settings");let n=root.join("compact");fs::create_dir(&p).unwrap();fs::create_dir(&n).unwrap();fs::create_dir(root.join("source")).unwrap();
 let binding=Binding{profile:locate(p),namespace:locate(n)};(root,binding)
}
fn start(settings:&mut Store,b:&Binding,gate:&Arc<ReadInterlock>,decision:Decision,n:u32)->Result<Session>{
 start_with_source(settings,b,gate,decision,n,policy(),crate::exclusions::Snapshot::default())
}
fn start_with_source(settings:&mut Store,b:&Binding,gate:&Arc<ReadInterlock>,decision:Decision,n:u32,budget:RebuildPolicy,exclusions:crate::exclusions::Snapshot)->Result<Session>{
 let root=locate(b.profile.path.parent().unwrap().join("source"));
 Session::start(settings,b.clone(),gate,&Cancel::default(),decision,limits(),name(n),budget,ReadBinding::Ordinary,root,exclusions)
}
fn fixture_stamp(b:&Binding)->SourceStamp{
 SourceStamp::new(locate(b.profile.path.parent().unwrap().join("source")),serde_json::to_vec(&crate::exclusions::Snapshot::default()).unwrap()).unwrap()
}
fn disk_registry(b:&Binding)->serde_json::Value{serde_json::from_slice(&fs::read(b.profile.path.join("compact-startup-v1.json")).unwrap()).unwrap()}
fn assert_dirty(b:&Binding){assert_eq!(disk_registry(b)["active"]["state"]["state"],"Dirty");}
fn assert_no_directory_pin(path:&Path){
 use std::os::windows::fs::OpenOptionsExt;
 let h=fs::OpenOptions::new().access_mode(0x00010000).share_mode(7)
  .custom_flags(0x02000000|0x00200000).open(path).unwrap();drop(h);
}
fn fixture_rename_probe(root:&Path)->bool{
 let moved=root.with_file_name(format!("{}-moved",root.file_name().unwrap().to_string_lossy()));
 match fs::rename(root,&moved){Ok(())=>{fs::rename(&moved,root).unwrap();true},Err(_)=>false}
}
fn pause(gate:&Arc<ReadInterlock>,path:PathBuf)->(mpsc::Receiver<Result<PauseGuard>>,thread::JoinHandle<()>){
 let gate=gate.clone();let(tx,rx)=mpsc::sync_channel(1);
 let worker=thread::spawn(move||{tx.send(gate.pause(&[path],&Cancel::default())).unwrap();});(rx,worker)
}
fn wait_cancel(session:&Session){
 let end=Instant::now()+Duration::from_secs(2);
 while !session.is_cancelled()&&Instant::now()<end{thread::sleep(Duration::from_millis(1))}
 assert!(session.is_cancelled());
}
fn register_sample(session:&mut Session){
 use std::os::windows::ffi::OsStrExt;
 let root=locate(session.binding.profile.path.parent().unwrap().join("source"));
 let mut id=[0;16];id[..8].copy_from_slice(&root.id.object.to_le_bytes());
 session.store.register_namespace(17,Namespace{anchor:root.path.as_os_str().encode_wide().collect(),volume:root.id.volume,file_id:id}).unwrap();
}
#[test]
fn real_owned_close_new_settings_store_and_recover(){
 let(_,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let mut session=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap();register_sample(&mut session);
 session.clean_close(&mut settings,&gate,&Cancel::default()).unwrap();drop(settings);
 let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let mut session=start(&mut settings,&b,&gate,Decision::RecoverOnly,2).unwrap();assert!(session.rebuild_reason().is_none());
 assert_eq!(session.store.path(),b.namespace.path.join(name(1)));assert!(session.store.durable_state(17).is_ok());
 assert!(!b.namespace.path.join(name(2)).exists());session.clean_close(&mut settings,&gate,&Cancel::default()).unwrap();
}
#[test]
fn dirty_drop_needs_explicit_decision_and_retains_old_database(){
 let(_,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap().release_dirty();drop(settings);
 let old=b.namespace.path.join(name(1)).join("compact-r6.sqlite");let before=fs::read(&old).unwrap();
 let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 assert!(start(&mut settings,&b,&gate,Decision::RecoverOnly,2).err().unwrap().contains("NeedExplicitRebuild"));
 assert!(!b.namespace.path.join(name(2)).exists());assert_eq!(fs::read(&old).unwrap(),before);
 let session=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,2).unwrap();
 assert_eq!(session.store.path(),b.namespace.path.join(name(2)));assert!(session.rebuild_reason().is_some());
 session.clean_close(&mut settings,&gate,&Cancel::default()).unwrap();assert_eq!(fs::read(old).unwrap(),before);
}
#[test]
fn missing_registration_is_not_automatic_fresh_creation(){
 let(_,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 assert!(start(&mut settings,&b,&gate,Decision::RecoverOnly,1).err().unwrap().contains("NeedExplicitRebuild"));
 assert!(!b.profile.path.join("compact-startup-v1.json").exists());assert!(fs::read_dir(&b.namespace.path).unwrap().next().is_none());
}
#[test]
fn foreign_clean_receipt_is_dirtied_then_refused_without_adopting_another_child(){
 let(_,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap().clean_close(&mut settings,&gate,&Cancel::default()).unwrap();
 let path=b.profile.path.join("compact-startup-v1.json");let mut v=disk_registry(&b);
 // Same trusted-record corruption seam as the original test, not an authorization source.
 v["active"]["name"]=name(2).into();
 let child=b.namespace.path.join(name(2));fs::create_dir(&child).unwrap();
 v["active"]["identity"]=serde_json::to_value(locate(child)).unwrap();
 fs::write(&path,serde_json::to_vec(&v).unwrap()).unwrap();
 let old=fs::read(b.namespace.path.join(name(1)).join("compact-r6.sqlite")).unwrap();
 assert!(start(&mut settings,&b,&gate,Decision::RecoverOnly,3).err().unwrap().contains("refused"));
 assert_dirty(&b);assert!(!b.namespace.path.join(name(3)).exists());
 assert_eq!(fs::read(b.namespace.path.join(name(1)).join("compact-r6.sqlite")).unwrap(),old);
}
#[test]
fn unknown_namespace_child_refuses_before_reservation_and_never_traverses_it(){
 let(_,b)=fixture();let unknown=b.namespace.path.join("unregistered");fs::create_dir(&unknown).unwrap();
 fs::write(unknown.join("do-not-open"),b"preserve unknown child").unwrap();
 let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 assert!(start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).err().unwrap().contains("unknown namespace child"));
 assert!(!b.namespace.path.join(name(1)).exists());assert!(!b.profile.path.join("compact-startup-v1.json").exists());
 assert_eq!(fs::read(unknown.join("do-not-open")).unwrap(),b"preserve unknown child");
}
#[test]
fn actual_retained_bytes_and_real_space_sample_control_rebuild_admission(){
 let(_,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap().release_dirty();
 let small=RebuildPolicy{max_retained_bytes:0,..policy()};
 let error=start_with_source(&mut settings,&b,&gate,Decision::ExplicitRebuild,2,small,crate::exclusions::Snapshot::default()).err().unwrap();
 assert!(error.contains("retained byte budget"));assert!(!b.namespace.path.join(name(2)).exists());
 // This test seam can only LOWER the actual WindowsSampler result, never replace
 // bind/available or increase available capacity with a caller-supplied estimate.
 budget::FREE_CEILING.with(|c|c.set(Some(0)));
 let result=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,2);
 budget::FREE_CEILING.with(|c|c.set(None));
 assert!(result.err().unwrap().contains("actual available space"));assert!(!b.namespace.path.join(name(2)).exists());
 assert_eq!(disk_registry(&b)["active"]["name"],name(1));
}
#[test]
fn unknown_retained_layout_nonempty_temp_and_unverified_partial_child_refuse(){
 for case in ["unknown-leaf","nonempty-temp","unverified"]{
  let(_,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
  if case=="unverified"{
   settings.compact_registry(b.clone()).unwrap().reserve_new(name(1),fixture_stamp(&b)).unwrap();
   fs::create_dir(b.namespace.path.join(name(1))).unwrap();
  }else{
   start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap().release_dirty();
   let p=b.namespace.path.join(name(1)).join(if case=="nonempty-temp"{"temp/unknown"}else{"unknown-file"});
   fs::write(p,b"retained, not adopted").unwrap();
  }
  let error=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,2).err().unwrap();
  assert!(error.contains("unknown")||error.contains("unverified"),"{error}");
  assert!(!b.namespace.path.join(name(2)).exists());assert_dirty(&b);
 }
}
#[test]
fn registered_child_identity_change_is_not_adopted(){
 let(_,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap().release_dirty();
 let original=b.namespace.path.join(name(1));let moved=b.namespace.path.with_file_name(format!("retained-{}",name(1)));
 fs::rename(&original,&moved).unwrap();fs::create_dir(&original).unwrap();
 let error=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,2).err().unwrap();
 assert!(error.contains("identity/type changed"));assert!(!b.namespace.path.join(name(2)).exists());
 assert!(moved.join("compact-r6.sqlite").is_file());
}
#[test]
fn running_session_has_no_profile_pin_and_paused_profile_clean_close_stays_dirty(){
 let(_,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let session=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap();
 assert_no_directory_pin(&b.profile.path);
 let pause=gate.pause(&[b.profile.path.clone()],&Cancel::default()).unwrap();
 assert!(!session.is_cancelled(),"profile pause is independent of running storage guard");
 assert!(session.clean_close(&mut settings,&gate,&Cancel::default()).is_err());assert_dirty(&b);
 assert!(gate.enter(&b.namespace.path,true,&Cancel::default()).is_ok(),"close released storage before refusing paused profile I/O");
 drop(pause);
}
#[test]
fn common_ancestor_pause_releases_dirty_without_reentering_a_paused_guard(){
 let(root,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let session=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap();
 let(rx,worker)=pause(&gate,root.clone());wait_cancel(&session);assert!(rx.try_recv().is_err());
 session.release_dirty();let pause=rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();assert_dirty(&b);
 // Settings Store's preexisting owner.lock remains live. Prove only that this
 // adapter's directory pins are gone, and report the baseline owner's effect.
 assert_no_directory_pin(&root);assert_no_directory_pin(&b.profile.path);
 let owner_open_rename=fixture_rename_probe(&root);
 println!("R11_REGISTRY_RELEASE added_directory_pins_released=true settings_owner_open_rename={owner_open_rename}");
 drop(settings);assert!(fixture_rename_probe(&root),"all fixture owners are now closed");
 drop(pause);worker.join().unwrap();
}
#[test]
fn storage_cancelled_clean_close_cannot_publish_clean_after_ack(){
 let(_,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let session=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap();
 let(rx,worker)=pause(&gate,b.namespace.path.clone());wait_cancel(&session);
 assert!(session.clean_close(&mut settings,&gate,&Cancel::default()).err().unwrap().contains("cancelled close"));
 let pause=rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();assert_dirty(&b);drop(pause);worker.join().unwrap();
}
#[test]
fn paused_profile_start_has_no_registry_or_namespace_side_effects(){
 let(_,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let pause=gate.pause(&[b.profile.path.clone()],&Cancel::default()).unwrap();
 assert!(start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).is_err());
 assert!(!b.profile.path.join("compact-startup-v1.json").exists());assert!(fs::read_dir(&b.namespace.path).unwrap().next().is_none());
 drop(pause);
}
#[test]
fn short_profile_transaction_releases_complete_chain_before_pause_ack(){
 let(root,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let(mut receive,mut mutation)=(None,None);
 registry_io(&mut settings,&b,&gate,&Cancel::default(),|_|{
  let(rx,worker)=pause(&gate,root.clone());
  let end=Instant::now()+Duration::from_secs(2);
  while !gate.paused(&root,true)&&Instant::now()<end{thread::sleep(Duration::from_millis(1))}
  assert!(gate.paused(&root,true));assert!(rx.try_recv().is_err());
  let moved=root.with_file_name(format!("{}-moved",root.file_name().unwrap().to_string_lossy()));
  assert!(fs::rename(&root,&moved).is_err(),"complete profile chain is still owned inside I/O");
  receive=Some(rx);mutation=Some(worker);Ok(())
 }).unwrap();
 let pause=receive.unwrap().recv_timeout(Duration::from_secs(2)).unwrap().unwrap();
 assert_no_directory_pin(&root);assert_no_directory_pin(&b.profile.path);
 println!("R11_PROFILE_IO_RELEASE short_chain_released=true settings_owner_open_rename={}",fixture_rename_probe(&root));
 drop(settings);assert!(fixture_rename_probe(&root));drop(pause);mutation.unwrap().join().unwrap();
}
#[test]
fn real_inventory_rejects_hardlinks_and_checked_budget_overflow(){
 let(root,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap().release_dirty();
 let main=b.namespace.path.join(name(1)).join("compact-r6.sqlite");let before=fs::read(&main).unwrap();
 fs::hard_link(&main,root.join("retained-main-alias")).unwrap();
 let error=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,2).err().unwrap();
 assert!(error.contains("hard-link"),"{error}");assert_eq!(fs::read(main).unwrap(),before);assert!(!b.namespace.path.join(name(2)).exists());
 let(_,b)=fixture();let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let overflow=RebuildPolicy{build_reserve_bytes:u64::MAX,..policy()};
 let error=start_with_source(&mut settings,&b,&gate,Decision::ExplicitRebuild,1,overflow,crate::exclusions::Snapshot::default()).err().unwrap();
 assert!(error.contains("overflow"));assert!(fs::read_dir(&b.namespace.path).unwrap().next().is_none());
}
#[test]
fn clean_recovery_preserves_failed_terminal_instead_of_automatic_rebuild(){
 let(_,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let mut session=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap();register_sample(&mut session);
 // Use the existing durable API, not a reconstructed serialized generation token.
 let meta=Metadata{is_dir:true,is_link:false,size:0,modified:0,created:None,accessed:None,attributes:Some(16)};
 let cap=session.store.begin_generation(17,1,meta,Verification::HandleVerified,Start::ExplicitRebuild).unwrap();
 session.store.finish_generation(&cap,Terminal::Failed("retained failure".into()),1).unwrap();
 session.clean_close(&mut settings,&gate,&Cancel::default()).unwrap();
 let mut recovered=start(&mut settings,&b,&gate,Decision::RecoverOnly,2).unwrap();
 assert_eq!(recovered.store.durable_state(17).unwrap().state,State::Failed);assert!(!b.namespace.path.join(name(2)).exists());
 recovered.release_dirty();
}
#[test]
#[ignore="invoked only in an isolated owned-fixture child"]
fn registry_process_child(){
 let root=PathBuf::from(std::env::var_os("FM_R11_CHILD_ROOT").expect("explicit child root"));
 let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").unwrap()).canonicalize().unwrap();
 let actual=root.canonicalize().unwrap();assert!(actual!=base&&actual.starts_with(&base));
 let b=Binding{profile:locate(root.join("settings")),namespace:locate(root.join("compact"))};
 let mode=std::env::var("FM_R11_CHILD_MODE").unwrap();let recover=mode.starts_with("recover");
 let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let mut session=start(&mut settings,&b,&gate,if recover{Decision::RecoverOnly}else{Decision::ExplicitRebuild},if recover{2}else{1}).unwrap();
 if recover{assert!(session.rebuild_reason().is_none());assert!(session.store.durable_state(17).is_ok());}
 else{register_sample(&mut session);}
 if mode.ends_with("clean"){session.clean_close(&mut settings,&gate,&Cancel::default()).unwrap();std::process::exit(0)}
 std::process::exit(73) // abrupt child exit, not a power-loss simulation
}
fn child(root:&Path,mode:&str)->std::process::Output{
 use std::os::windows::process::CommandExt;
 std::process::Command::new(std::env::current_exe().unwrap()).creation_flags(0x08000000)
 .args(["--exact","compact_registry_bridge::tests::registry_process_child","--ignored","--nocapture","--test-threads=1"])
 .env("FM_R11_CHILD_ROOT",root).env("FM_R11_CHILD_MODE",mode).output().unwrap()
}
#[test]
fn actual_process_clean_restart_then_recovery_crash_requires_explicit_rebuild(){
 let(root,b)=fixture();let output=child(&root,"create-clean");assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
 let output=child(&root,"recover-dirty");assert_eq!(output.status.code(),Some(73),"{}",String::from_utf8_lossy(&output.stderr));
 let old=b.namespace.path.join(name(1)).join("compact-r6.sqlite");let bytes=fs::read(&old).unwrap();
 let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 assert!(start(&mut settings,&b,&gate,Decision::RecoverOnly,2).err().unwrap().contains("NeedExplicitRebuild"));
 let session=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,2).unwrap();assert!(session.rebuild_reason().is_some());
 session.clean_close(&mut settings,&gate,&Cancel::default()).unwrap();assert_eq!(fs::read(old).unwrap(),bytes);
}
#[test]
fn actual_process_creation_crash_never_recovers_dirty_database(){
 let(root,b)=fixture();let output=child(&root,"create-dirty");assert_eq!(output.status.code(),Some(73),"{}",String::from_utf8_lossy(&output.stderr));
 let old=b.namespace.path.join(name(1)).join("compact-r6.sqlite");let bytes=fs::read(&old).unwrap();
 let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 assert!(start(&mut settings,&b,&gate,Decision::RecoverOnly,2).err().unwrap().contains("NeedExplicitRebuild"));
 let mut session=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,2).unwrap();
 assert!(session.store.durable_state(17).is_err());session.clean_close(&mut settings,&gate,&Cancel::default()).unwrap();
 assert_eq!(fs::read(old).unwrap(),bytes);
}

fn changed_exclusions()->crate::exclusions::Snapshot{
 use crate::exclusions::{Rule,Kind,NameTarget,Snapshot};
 Snapshot{rules:vec![Rule{id:1,volume:None,kind:Kind::NameGlob{pattern:"private*".into(),target:NameTarget::Any}}],..Snapshot::default()}
}
#[test]
fn source_policy_change_is_readonly_refusal_then_explicit_new_database(){
 let(_,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let mut session=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap();register_sample(&mut session);
 session.clean_close(&mut settings,&gate,&Cancel::default()).unwrap();
 let registry=b.profile.path.join("compact-startup-v1.json");let before=fs::read(&registry).unwrap();
 let main=b.namespace.path.join(name(1)).join("compact-r6.sqlite");let db=fs::read(&main).unwrap();
 // Both policies have revision 0: content, not revision alone, binds recovery.
 let error=start_with_source(&mut settings,&b,&gate,Decision::RecoverOnly,2,policy(),changed_exclusions()).err().unwrap();assert!(error.contains("Source")||error.contains("source"));
 assert_eq!(fs::read(&registry).unwrap(),before);assert_eq!(fs::read(&main).unwrap(),db);assert!(!b.namespace.path.join(name(2)).exists());
 let mut fresh=start_with_source(&mut settings,&b,&gate,Decision::ExplicitRebuild,2,policy(),changed_exclusions()).unwrap();
 assert_eq!(fresh.store.path(),b.namespace.path.join(name(2)));assert!(fresh.store.durable_state(17).is_err());
 fresh.clean_close(&mut settings,&gate,&Cancel::default()).unwrap();assert_eq!(fs::read(&main).unwrap(),db);
 assert!(disk_registry(&b)["retained"][0].get("source").is_none());
}
#[test]
fn explicit_rebuild_never_opens_old_clean_database_even_with_matching_source(){
 let(_,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap().clean_close(&mut settings,&gate,&Cancel::default()).unwrap();
 let main=b.namespace.path.join(name(1)).join("compact-r6.sqlite");
 // A known retained ordinary file is counted, never parsed as a recovery DB.
 let mut bytes=fs::read(&main).unwrap();bytes[0]=b'X';fs::write(&main,&bytes).unwrap();
 let fresh=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,2).unwrap();assert_eq!(fresh.store.path(),b.namespace.path.join(name(2)));
 fresh.release_dirty();assert_eq!(fs::read(&main).unwrap(),bytes);
}
#[test]
fn legacy_or_unknown_source_is_not_recovered_but_can_be_explicitly_retired(){
 for legacy in [true,false]{
 let(_,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap().clean_close(&mut settings,&gate,&Cancel::default()).unwrap();drop(settings);
 let file=b.profile.path.join("compact-startup-v1.json");let mut record=disk_registry(&b);
 if legacy{record["version"]=serde_json::json!(1);record["active"].as_object_mut().unwrap().remove("source");}
 else{record["active"]["source"]["version"]=serde_json::json!(999);}
 let bytes=serde_json::to_vec(&record).unwrap();fs::write(&file,&bytes).unwrap();
 let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 assert!(start(&mut settings,&b,&gate,Decision::RecoverOnly,2).is_err());assert_eq!(fs::read(&file).unwrap(),bytes);
 let fresh=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,2).unwrap();assert_eq!(fresh.store.path(),b.namespace.path.join(name(2)));fresh.release_dirty();
 assert_eq!(disk_registry(&b)["version"],2);
 }
}
#[test]
fn changed_source_identity_rejects_cold_recovery_before_registry_write(){
 let(root,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap().clean_close(&mut settings,&gate,&Cancel::default()).unwrap();
 let registry=b.profile.path.join("compact-startup-v1.json");let before=fs::read(&registry).unwrap();
 fs::rename(root.join("source"),root.join("old-source-retained")).unwrap();fs::create_dir(root.join("source")).unwrap();
 assert!(start(&mut settings,&b,&gate,Decision::RecoverOnly,2).is_err());assert_eq!(fs::read(&registry).unwrap(),before);
 let fresh=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,2).unwrap();fresh.release_dirty();
}
#[test]
fn source_scope_and_captured_identity_are_verified_before_registry_or_cache_side_effects(){
 let(root,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let actual=locate(root.join("source"));let mut wrong=actual.clone();wrong.id.object^=1;
 assert!(Session::start(&mut settings,b.clone(),&gate,&Cancel::default(),Decision::ExplicitRebuild,limits(),name(1),policy(),ReadBinding::Ordinary,wrong,crate::exclusions::Snapshot::default()).is_err());
 let scope=ReadScope::private(vec![actual.path.clone()]).unwrap();let restricted=scope.binding();drop(scope);assert!(Session::start(&mut settings,b.clone(),&gate,&Cancel::default(),Decision::ExplicitRebuild,limits(),name(1),policy(),restricted,actual,crate::exclusions::Snapshot::default()).is_err());
 assert!(!b.profile.path.join("compact-startup-v1.json").exists());assert!(fs::read_dir(&b.namespace.path).unwrap().next().is_none());
}

#[test]
fn source_only_pause_waits_for_real_store_close_without_long_source_pins(){
 let(root,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let session=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap();
 // Source is a sibling: storage pins do not incidentally protect this directory.
 assert_no_directory_pin(&root.join("source"));
 let(rx,worker)=pause(&gate,root.join("source"));wait_cancel(&session);
 assert!(rx.try_recv().is_err(),"source ACK must wait for Session store close");
 session.release_dirty();let held=rx.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();
 assert_no_directory_pin(&b.namespace.path.join(name(1)));assert_dirty(&b);
 drop(held);worker.join().unwrap();
}

#[test]
fn source_pause_clean_close_closes_database_but_cannot_publish_clean(){
 let(root,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let session=start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).unwrap();
 let(rx,worker)=pause(&gate,root.join("source"));wait_cancel(&session);assert!(rx.try_recv().is_err());
 assert!(session.clean_close(&mut settings,&gate,&Cancel::default()).is_err());
 let held=rx.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();assert_dirty(&b);
 assert_no_directory_pin(&b.namespace.path.join(name(1)));assert_no_directory_pin(&root.join("source"));
 drop(held);worker.join().unwrap();
}

#[test]
fn already_paused_source_refuses_before_source_pins_registry_or_cache_creation(){
 let(root,b)=fixture();let gate=Arc::new(ReadInterlock::default());let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let held=gate.pause(&[root.join("source")],&Cancel::default()).unwrap();
 assert!(start(&mut settings,&b,&gate,Decision::ExplicitRebuild,1).is_err());
 assert_no_directory_pin(&root.join("source"));assert!(!b.profile.path.join("compact-startup-v1.json").exists());
 assert!(fs::read_dir(&b.namespace.path).unwrap().next().is_none());drop(held);
}

#[path="compact_registry_profile_tests.rs"] mod profile_lease;

fn output_exclusions(b:&Binding)->crate::exclusions::Snapshot {
 use crate::exclusions::{Rule,Kind,Snapshot};
 Snapshot{rules:vec![Rule{id:9001,volume:None,kind:Kind::Directory{path:b.profile.path.clone()}},
 Rule{id:9002,volume:None,kind:Kind::Directory{path:b.namespace.path.clone()}}],..Snapshot::default()}
}
#[test]
fn containing_source_requires_precise_output_exclusions(){
 let (base,b)=fixture();let source=locate(base.clone());let exclusions=output_exclusions(&b);
 assert!(validate_registry_layout(&b,&source,&crate::exclusions::Snapshot::default()).is_err());
 assert!(validate_registry_layout(&b,&source,&exclusions).is_ok());
 let mut missing=exclusions.clone();missing.rules.pop();assert!(validate_registry_layout(&b,&source,&missing).is_err());
 let mut wrong_volume=exclusions.clone();wrong_volume.rules[0].volume=Some(source.id.volume.wrapping_add(1));
 assert!(validate_registry_layout(&b,&source,&wrong_volume).is_err());
 assert!(validate_registry_layout(&b,&b.profile,&exclusions).is_err());
 assert!(validate_registry_layout(&b,&b.namespace,&exclusions).is_err());
 let compiled=crate::exclusions::Compiled::new(exclusions).unwrap();
 assert!(compiled.excludes_directory(&b.profile.path,source.id.volume));
 assert!(!compiled.excludes_directory(&base.join("settings-not-ours"),source.id.volume));
 assert!(compiled.excludes(&b.profile.path.join("settings.json"),source.id.volume,false));
 assert!(compiled.excludes(&b.namespace.path.join("store-1").join("index.db"),source.id.volume,false));
 assert!(!compiled.excludes(&base.join("settings-not-ours").join("document.txt"),source.id.volume,false));
 assert!(!compiled.excludes(&base.join("source"),source.id.volume,true));
}
#[test]
fn containing_source_can_create_and_cleanly_recover_real_store(){
 let(base,b)=fixture();let root=locate(base.clone());let rules=output_exclusions(&b);
 let gate=Arc::new(ReadInterlock::default());let cancel=Cancel::default();
 let(mut settings,_)=Store::open(b.profile.path.clone(),None).unwrap();
 let session=Session::start(&mut settings,b.clone(),&gate,&cancel,Decision::ExplicitRebuild,limits(),name(71),policy(),ReadBinding::Ordinary,root.clone(),rules.clone()).unwrap();
 session.clean_close(&mut settings,&gate,&cancel).unwrap();
 let recovered=Session::start(&mut settings,b.clone(),&gate,&cancel,Decision::RecoverOnly,limits(),name(72),policy(),ReadBinding::Ordinary,root,rules).unwrap();
 recovered.clean_close(&mut settings,&gate,&cancel).unwrap();
}
#[test]
fn local_volume_source_shape_does_not_upgrade_private_storage_authority(){
 use std::path::Path;
 assert!(crate::read_scope::source_path_shape(Path::new(r"C:\")).is_ok());
 assert!(crate::read_scope::source_path_shape(Path::new(r"D:\")).is_ok());
 assert!(crate::read_scope::path_shape(Path::new(r"C:\")).is_err());
 for bad in [r"C:",r"\\server\share\",r"\\?\C:\",r"C:\folder\..\",r"C:\NUL",r"C:\file:stream"] {
  assert!(crate::read_scope::source_path_shape(Path::new(bad)).is_err(),"{bad}");
 }
}