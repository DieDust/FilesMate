use super::*;
use std::{fs,path::{Path,PathBuf},thread,time::{Duration,Instant,SystemTime,UNIX_EPOCH},sync::mpsc};
use fm_settings::Store;
fn locate(path:PathBuf)->LocatedFile{let h=fm_platform_windows::directory_lease(&path).unwrap();LocatedFile{id:fm_platform_windows::identity(&h).unwrap(),path}}
fn fixture()->(PathBuf,Binding,LocatedFile){
 let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("explicit owned fixtures"));
 let root=base.join(format!("handoff-source-{}-{}",std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
 fs::create_dir(&root).unwrap();for name in ["settings","compact","source"]{fs::create_dir(root.join(name)).unwrap();}
 fs::write(root.join("sentinel"),b"unchanged").unwrap();
 let binding=Binding{profile:locate(root.join("settings")),namespace:locate(root.join("compact"))};let source=locate(root.join("source"));(root,binding,source)
}
fn owner(binding:&Binding,gate:&Arc<ReadInterlock>)->super::super::Owner{
 let(store,_)=Store::open(binding.profile.path.clone(),None).unwrap();super::super::start(store,gate.clone()).unwrap()
}
fn limits()->Limits{Limits{capacity:crate::capacity_runtime::compact::Capacity::Explicit(512*1024*1024),max_batch_bytes:1024*1024}}
fn budget()->RebuildPolicy{RebuildPolicy{max_children:3,max_retained_bytes:512*1024*1024,build_reserve_bytes:64*1024*1024,free_floor_bytes:64*1024*1024}}
fn name(n:u32)->String{format!("store-{n:032x}")}
fn begin(client:&RegistryClient,binding:&Binding,gate:&Arc<ReadInterlock>,root:&LocatedFile,decision:Decision,n:u32,exclusions:crate::exclusions::Snapshot)->Source{
 Source::start(client,binding.clone(),gate,&Cancel::default(),decision,limits(),name(n),budget(),ReadBinding::Ordinary,root.clone(),exclusions).unwrap()
}
fn drive(source:&mut Source,want:State){
 let deadline=Instant::now()+Duration::from_secs(10);
 loop{let state=source.poll().unwrap();if state==want{return}assert!(Instant::now()<deadline,"phase {:?} expected {:?}",state,want);thread::sleep(Duration::from_millis(1));}
}
fn registry(binding:&Binding)->serde_json::Value{serde_json::from_slice(&fs::read(binding.profile.path.join("compact-startup-v1.json")).unwrap()).unwrap()}
fn changed()->crate::exclusions::Snapshot{
 use crate::exclusions::{Snapshot,Rule,Kind,NameTarget};
 Snapshot{rules:vec![Rule{id:1,volume:None,kind:Kind::NameGlob{pattern:"hidden*".into(),target:NameTarget::Any}}],..Snapshot::default()}
}
#[test]
fn handoff_real_create_confirm_clean_and_new_settings_owner_recover(){
 let(root,b,r)=fixture();let gate=Arc::new(ReadInterlock::default());let o=owner(&b,&gate);
 let mut s=begin(&o.registry,&b,&gate,&r,Decision::ExplicitRebuild,1,Default::default());
 assert_eq!(s.state(),State::Probing);assert!(s.identity().is_err());
 drive(&mut s,State::Confirming);assert!(s.store.is_some());assert!(s.identity().is_err(),"unconfirmed storage cannot escape");
 drive(&mut s,State::Ready);let identity=s.identity().unwrap();assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");
 s.begin_clean().unwrap();assert!(s.store.is_none());assert_eq!(s.state(),State::Closing);drive(&mut s,State::Closed);drop(s);
 o.stop();o.join().unwrap();
 let o=owner(&b,&gate);let mut recovered=begin(&o.registry,&b,&gate,&r,Decision::RecoverOnly,2,Default::default());
 drive(&mut recovered,State::Ready);assert_eq!(recovered.identity().unwrap(),identity);assert!(!b.namespace.path.join(name(2)).exists());
 recovered.begin_clean().unwrap();drive(&mut recovered,State::Closed);drop(recovered);o.stop();o.join().unwrap();
 assert_eq!(fs::read(root.join("sentinel")).unwrap(),b"unchanged");
}
#[test]
fn handoff_policy_mismatch_never_opens_old_store_and_explicit_new_retains_it(){
 let(_,b,r)=fixture();let gate=Arc::new(ReadInterlock::default());let o=owner(&b,&gate);
 let mut first=begin(&o.registry,&b,&gate,&r,Decision::ExplicitRebuild,1,Default::default());drive(&mut first,State::Ready);first.begin_clean().unwrap();drive(&mut first,State::Closed);drop(first);
 let path=b.namespace.path.join(name(1)).join("compact-r6.sqlite");let before=fs::read(&path).unwrap();let reg=fs::read(b.profile.path.join("compact-startup-v1.json")).unwrap();
 let mut bad=begin(&o.registry,&b,&gate,&r,Decision::RecoverOnly,2,changed());
 let deadline=Instant::now()+Duration::from_secs(10);loop{if bad.poll().is_err(){break}assert!(bad.store.is_none());assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(1));}
 assert_eq!(bad.state(),State::Failed);assert!(bad.store.is_none());drop(bad);
 assert_eq!(fs::read(&path).unwrap(),before);assert_eq!(fs::read(b.profile.path.join("compact-startup-v1.json")).unwrap(),reg);
 let mut next=begin(&o.registry,&b,&gate,&r,Decision::ExplicitRebuild,2,changed());drive(&mut next,State::Ready);assert_eq!(next.store.as_ref().unwrap().path(),b.namespace.path.join(name(2)));next.cancel();drop(next);
 assert_eq!(fs::read(path).unwrap(),before);o.stop();o.join().unwrap();
}
#[test]
fn handoff_cancel_confirm_pending_closes_native_store_before_pause_ack(){
 use std::os::windows::fs::OpenOptionsExt;
 let(_,b,r)=fixture();let gate=Arc::new(ReadInterlock::default());let o=owner(&b,&gate);
 let mut s=begin(&o.registry,&b,&gate,&r,Decision::ExplicitRebuild,1,Default::default());drive(&mut s,State::Confirming);
 let child=b.namespace.path.join(name(1));let g=gate.clone();let target=b.namespace.path.clone();let(tx,rx)=mpsc::sync_channel(1);
 let t=thread::spawn(move||{tx.send(g.pause(&[target],&Cancel::default())).unwrap();});
 let deadline=Instant::now()+Duration::from_secs(3);while !s.cancelled(){assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(1));}
 assert!(rx.try_recv().is_err());assert_eq!(s.poll().unwrap(),State::Cancelled);assert!(s.store.is_none());
 let pause=rx.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();
 let lock=fs::OpenOptions::new().read(true).share_mode(0).custom_flags(0x00200000).open(child.join("owner.lock")).unwrap();drop(lock);
 assert_eq!(s.poll().unwrap(),State::Cancelled);drop(s);drop(pause);t.join().unwrap();o.stop();o.join().unwrap();
}
#[test]
fn handoff_drop_probe_never_waits_for_reply_and_releases_source_admission(){
 let(_,b,r)=fixture();let gate=Arc::new(ReadInterlock::default());let o=owner(&b,&gate);
 let s=begin(&o.registry,&b,&gate,&r,Decision::ExplicitRebuild,1,Default::default());assert_eq!(s.state(),State::Probing);drop(s);
 let pause=gate.pause(&[r.path.clone()],&Cancel::default()).unwrap();assert!(!b.namespace.path.join(name(1)).exists());drop(pause);
 o.stop();o.join().unwrap();
}
#[test]
fn handoff_restricted_authority_and_prepaused_source_refuse_before_owner_request(){
 let(_,b,r)=fixture();let gate=Arc::new(ReadInterlock::default());let o=owner(&b,&gate);
 let private=ReadBinding::Private{version:1,roots:vec![r.clone()]};
 assert!(Source::start(&o.registry,b.clone(),&gate,&Cancel::default(),Decision::ExplicitRebuild,limits(),name(1),budget(),private,r.clone(),Default::default()).is_err());
 let pause=gate.pause(&[r.path.clone()],&Cancel::default()).unwrap();
 assert!(Source::start(&o.registry,b.clone(),&gate,&Cancel::default(),Decision::ExplicitRebuild,limits(),name(1),budget(),ReadBinding::Ordinary,r.clone(),Default::default()).is_err());
 assert!(!b.profile.path.join("compact-startup-v1.json").exists());assert!(!b.namespace.path.join(name(1)).exists());drop(pause);o.stop();o.join().unwrap();
}

#[test]
fn registered_transfer_is_once_only_and_binds_exact_source_policy_and_interlock(){
 let(_,b,r)=fixture();let gate=Arc::new(ReadInterlock::default());let o=owner(&b,&gate);
 let mut s=begin(&o.registry,&b,&gate,&r,Decision::ExplicitRebuild,1,Default::default());
 assert!(s.take_ready().is_err());assert!(s.ready_cache_path().is_err());drive(&mut s,State::Ready);let identity=s.identity().unwrap();
 assert_eq!(s.ready_cache_path().unwrap(),b.namespace.path.join(name(1)));
 let OwnedParts{mut store,lifetime}=s.take_ready().unwrap();assert_eq!(s.state(),State::Transferred);assert!(s.take_ready().is_err());assert!(s.ready_cache_path().is_err());
 // The emptied producer no longer owns cancellation or registry lifetime.
 s.cancel();assert_eq!(s.poll().unwrap(),State::Transferred);drop(s);assert!(!lifetime.is_cancelled());assert_eq!(store.identity().unwrap(),identity);
 let policy=serde_json::to_vec(&crate::exclusions::Snapshot::default()).unwrap();
 lifetime.validate_handoff(&r,&policy,&gate).unwrap();
 let mut wrong=r.clone();wrong.id.object^=1;assert!(lifetime.validate_handoff(&wrong,&policy,&gate).is_err());
 assert!(lifetime.validate_handoff(&r,b"different policy",&gate).is_err());
 assert!(lifetime.validate_handoff(&r,&policy,&Arc::new(ReadInterlock::default())).is_err());
 let mut clean=lifetime.close_clean(store).unwrap();
 let deadline=Instant::now()+Duration::from_secs(10);while clean.poll().unwrap().is_none(){assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(1));}
 assert!(clean.poll().is_err());assert_eq!(registry(&b)["active"]["state"]["state"],"Clean");drop(clean);o.stop();o.join().unwrap();
}
#[test]
fn registered_transferred_both_guards_wait_for_native_dirty_close_before_pause_ack(){
 use std::os::windows::fs::OpenOptionsExt;
 for source_pause in [true,false]{
  let(_,b,r)=fixture();let gate=Arc::new(ReadInterlock::default());let o=owner(&b,&gate);
  let mut s=begin(&o.registry,&b,&gate,&r,Decision::ExplicitRebuild,1,Default::default());drive(&mut s,State::Ready);
  let OwnedParts{store,lifetime}=s.take_ready().unwrap();drop(s);
  let target=if source_pause{r.path.clone()}else{b.namespace.path.clone()};let g=gate.clone();let(tx,rx)=mpsc::sync_channel(1);
  let worker=thread::spawn(move||{tx.send(g.pause(&[target],&Cancel::default())).unwrap();});
  let deadline=Instant::now()+Duration::from_secs(3);while !lifetime.is_cancelled(){assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(1));}
  assert!(rx.try_recv().is_err());lifetime.release_dirty(store);
  let pause=rx.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();
  let lock=fs::OpenOptions::new().read(true).share_mode(0).custom_flags(0x00200000).open(b.namespace.path.join(name(1)).join("owner.lock")).unwrap();drop(lock);
  assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");drop(pause);worker.join().unwrap();o.stop();o.join().unwrap();
 }
}
#[test]
fn registered_cancelled_ready_cannot_transfer_or_publish_clean(){
 let(_,b,r)=fixture();let gate=Arc::new(ReadInterlock::default());let o=owner(&b,&gate);
 let mut s=begin(&o.registry,&b,&gate,&r,Decision::ExplicitRebuild,1,Default::default());drive(&mut s,State::Ready);
 s.cancel.cancel();assert!(s.take_ready().is_err());assert_eq!(s.state(),State::Cancelled);assert!(s.store.is_none());
 assert!(s.begin_clean().is_err());assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");drop(s);o.stop();o.join().unwrap();
}

fn live_plan()->filesmate_compact_index_slice::sorted_query::Plan{
 use filesmate_compact_index_slice::sorted_query::{Plan,Column,Grouping};
 Plan{cancellation:None,located_candidate:None,candidate:Arc::new(|_|Ok(true)),path:Arc::new(|_,_,_|true),hidden_ancestor:None,path_key:Arc::new(|p|p.iter().flat_map(|w|w.to_le_bytes()).collect()),natural:Arc::new(|a,b|a.cmp(b)),column:Column::Name,grouping:Grouping::Mixed,descending:false,offset:0,limit:200}
}
fn live_meta(dir:bool)->filesmate_compact_index_slice::Metadata{filesmate_compact_index_slice::Metadata{is_dir:dir,is_link:false,size:7,modified:9,created:None,accessed:None,attributes:None}}
fn live_stage(store:&mut OwnedStore,epoch:i64,n:usize)->filesmate_compact_index_slice::GenerationToken{
 use filesmate_compact_index_slice::{SnapshotEntry,Verification,durable::Start};
 let mut g=store.begin_generation(1,epoch,live_meta(true),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();
 for start in (0..n).step_by(128){let rows=(start..(start+128).min(n)).map(|i|{let name=format!("entry-{i:05}");let mut file_id=[0;16];file_id[..8].copy_from_slice(&(i as u64+2).to_le_bytes());SnapshotEntry{components:vec![name.encode_utf16().collect()],display_name:name,file_id,metadata:live_meta(false),verification:Verification::DirectorySnapshot}}).collect::<Vec<_>>();g=store.append_generation(&g,&rows).unwrap();}g
}
#[test]
fn registered_live_large_all_real_close_resume_preserves_members_not_new_all(){
 use filesmate_compact_index_slice::{Namespace,durable::Terminal,sorted_query::SymbolicSelection,selection::{SelectionAction,RebasePlan}};
 use std::os::windows::ffi::OsStrExt;
 let(_,b,r)=fixture();let gate=Arc::new(ReadInterlock::default());let o=owner(&b,&gate);let mut source=begin(&o.registry,&b,&gate,&r,Decision::ExplicitRebuild,1,Default::default());drive(&mut source,State::Ready);let OwnedParts{mut store,lifetime}=source.take_ready().unwrap();drop(source);
 let mut root_id=[0;16];root_id[..8].copy_from_slice(&r.id.object.to_le_bytes());store.register_namespace(1,Namespace{anchor:r.path.as_os_str().encode_wide().collect(),volume:r.id.volume,file_id:root_id}).unwrap();let g=live_stage(&mut store,1,5001);let published=store.finish_generation(&g,Terminal::Complete,0).unwrap().published.unwrap();let selected_owner=store.new_selection_owner().unwrap();let all=SymbolicSelection{default_selected:true,..Default::default()};let selection_budget=store.estimate_mutation_published_selection(&selected_owner,[1;16],None,&published,live_plan(),all.clone(),SelectionAction::Replace).unwrap();let old=store.mutate_published_selection(&selected_owner,[1;16],None,&published,live_plan(),all,SelectionAction::Replace,selection_budget).unwrap();assert_eq!(old.count(),5001);
 let(receipt,transfer)=store.close_with_selection_receipt(&selected_owner).unwrap();let parked=lifetime.park_after_close(receipt).unwrap();assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");
 let mut resumed=Source::resume_live(parked,&gate,&Cancel::default(),limits(),ReadBinding::Ordinary,r.clone(),Default::default()).unwrap();drive(&mut resumed,State::Ready);let OwnedParts{mut store,lifetime}=resumed.take_ready().unwrap();drop(resumed);let new_owner=store.new_selection_owner().unwrap();let caps=store.consume_selection_transfer(transfer,&new_owner,None).unwrap();assert_eq!(caps[0].count(),5001);assert!(store.selection_summary(&old,None).is_err());
 let g=live_stage(&mut store,2,5002);let plans=||vec![RebasePlan{cap:caps[0].clone(),plan:live_plan()}];let budget=store.estimate_selection_rebase(1,g.token(),plans()).unwrap();let(_,fresh)=store.finish_generation_with_selections(&g,Terminal::Complete,0,plans(),budget).unwrap();assert_eq!(fresh[0].count(),5001);assert_eq!(store.selection_summary(&fresh[0],None).unwrap().files,5001);lifetime.release_dirty(store);o.stop();o.join().unwrap();
}
#[test]
fn registered_live_source_cache_and_common_pause_ack_precedes_settings_resume(){
 use std::os::windows::fs::OpenOptionsExt;
 for which in 0..3{let(root,b,r)=fixture();let gate=Arc::new(ReadInterlock::default());let o=owner(&b,&gate);let mut s=begin(&o.registry,&b,&gate,&r,Decision::ExplicitRebuild,1,Default::default());drive(&mut s,State::Ready);let OwnedParts{store,lifetime}=s.take_ready().unwrap();drop(s);
  let target=match which{0=>r.path.clone(),1=>b.namespace.path.clone(),_=>root};let g=gate.clone();let(tx,rx)=mpsc::sync_channel(1);let worker=thread::spawn(move||tx.send(g.pause(&[target],&Cancel::default())).unwrap());let deadline=Instant::now()+Duration::from_secs(3);while !lifetime.is_cancelled(){assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(1));}assert!(rx.try_recv().is_err());
  let receipt=store.close_with_receipt().unwrap();let parked=lifetime.park_after_close(receipt).unwrap();let pause=rx.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();let lock=fs::OpenOptions::new().read(true).share_mode(0).custom_flags(0x00200000).open(b.namespace.path.join(name(1)).join("owner.lock")).unwrap();drop(lock);drop(pause);worker.join().unwrap();
  let mut resumed=Source::resume_live(parked,&gate,&Cancel::default(),limits(),ReadBinding::Ordinary,r.clone(),Default::default()).unwrap();drive(&mut resumed,State::Ready);resumed.cancel();o.stop();o.join().unwrap();
 }
}
#[test]
fn registered_live_rejects_changed_policy_foreign_store_receipt_and_dead_supervisor(){
 for field in 0..3{let(_,b,r)=fixture();let gate=Arc::new(ReadInterlock::default());let o=owner(&b,&gate);let mut s=begin(&o.registry,&b,&gate,&r,Decision::ExplicitRebuild,1,Default::default());drive(&mut s,State::Ready);let OwnedParts{store,lifetime}=s.take_ready().unwrap();drop(s);let receipt=store.close_with_receipt().unwrap();
  if field==0{let mut json=serde_json::to_value(&receipt).unwrap();json["store_identity"][0]=serde_json::json!(receipt.store_identity()[0]^1);let bad:RecoveryReceipt=serde_json::from_value(json).unwrap();assert!(lifetime.park_after_close(bad).is_err());}
  else{let parked=lifetime.park_after_close(receipt).unwrap();if field==2{o.stop();}let result=Source::resume_live(parked,&gate,&Cancel::default(),limits(),ReadBinding::Ordinary,r.clone(),if field==1{changed()}else{Default::default()});assert!(result.is_err());}
  assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");o.stop();o.join().unwrap();
 }
}

#[test]
fn registered_live_pause_ack_and_registry_lane_do_not_wait_for_full_preference_ack(){
 use std::sync::atomic::Ordering;
 let(_,b,r)=fixture();let gate=Arc::new(ReadInterlock::default());let(settings,loaded)=Store::open(b.profile.path.clone(),None).unwrap();let o=super::super::start(settings,gate.clone()).unwrap();let mut s=begin(&o.registry,&b,&gate,&r,Decision::ExplicitRebuild,1,Default::default());drive(&mut s,State::Ready);let OwnedParts{store,lifetime}=s.take_ready().unwrap();drop(s);let stable=lifetime.stable_cancel();
 for revision in 1..=9{let mut snapshot=loaded.snapshot.clone();snapshot.revision=revision;o.preferences.try_send(snapshot).unwrap();let end=Instant::now()+Duration::from_secs(5);while o.saved.load(Ordering::Acquire)<revision{assert!(Instant::now()<end);thread::sleep(Duration::from_millis(1));}}
 let g=gate.clone();let target=r.path.clone();let(tx,rx)=mpsc::sync_channel(1);let worker=thread::spawn(move||tx.send(g.pause(&[target],&Cancel::default())).unwrap());let end=Instant::now()+Duration::from_secs(3);while !lifetime.is_cancelled(){assert!(Instant::now()<end);thread::sleep(Duration::from_millis(1));}assert!(!stable.is_cancelled());
 let receipt=store.close_with_receipt().unwrap();let parked=lifetime.park_after_close(receipt).unwrap();let pause=rx.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();drop(pause);worker.join().unwrap();
 let mut s=Source::resume_live(parked,&gate,&stable,limits(),ReadBinding::Ordinary,r.clone(),Default::default()).unwrap();drive(&mut s,State::Ready);stable.cancel();assert_eq!(s.poll().unwrap(),State::Cancelled);assert!(s.store.is_none());assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");o.stop();o.join().unwrap();
}
#[test]
fn registered_live_cancel_at_registry_cas_boundaries_never_opens_or_publishes_clean(){
 use super::super::CleanPoint;
 for point in [CleanPoint::BeforeFinalCheck,CleanPoint::AfterFinalCheck]{
  let(_,b,r)=fixture();let gate=Arc::new(ReadInterlock::default());let o=owner(&b,&gate);let mut s=begin(&o.registry,&b,&gate,&r,Decision::ExplicitRebuild,1,Default::default());drive(&mut s,State::Ready);let OwnedParts{store,lifetime}=s.take_ready().unwrap();drop(s);let rev=lifetime.revision;
  let barrier=Arc::new(std::sync::Barrier::new(2));let wait=barrier.clone();let(tx,rx)=mpsc::sync_channel(1);*lifetime.registry.as_ref().unwrap().state.clean_hook.lock().unwrap()=Some(Arc::new(move|seen|if seen==point{tx.send(()).unwrap();wait.wait();}));
  let receipt=store.close_with_receipt().unwrap();let parked=lifetime.park_after_close(receipt).unwrap();let mut resumed=Source::resume_live(parked,&gate,&Cancel::default(),limits(),ReadBinding::Ordinary,r.clone(),Default::default()).unwrap();rx.recv_timeout(Duration::from_secs(5)).unwrap();resumed.cancel.cancel();barrier.wait();assert_eq!(resumed.poll().unwrap(),State::Cancelled);assert!(resumed.store.is_none());o.stop();o.join().unwrap();let record=registry(&b);assert_eq!(record["active"]["state"]["state"],"Dirty");assert_eq!(record["revision"].as_u64().unwrap(),rev+u64::from(point==CleanPoint::AfterFinalCheck));
 }
}

#[test]
fn registered_live_resume_refuses_capacity_policy_change_before_registry_cas(){
 let(_,b,r)=fixture();let gate=Arc::new(ReadInterlock::default());let o=owner(&b,&gate);
 let mut source=begin(&o.registry,&b,&gate,&r,Decision::ExplicitRebuild,1,Default::default());drive(&mut source,State::Ready);
 let OwnedParts{store,lifetime}=source.take_ready().unwrap();drop(source);
 let receipt=store.close_with_receipt().unwrap();let parked=lifetime.park_after_close(receipt).unwrap();let before=registry(&b);
 let different=Limits{capacity:crate::capacity_runtime::compact::Capacity::Automatic,..limits()};
 let result=Source::resume_live(parked,&gate,&Cancel::default(),different,ReadBinding::Ordinary,r,Default::default());
 assert!(matches!(result,Err(ref e) if e.contains("capacity policy changed")));assert_eq!(registry(&b),before);assert_eq!(before["active"]["state"]["state"],"Dirty");o.stop();o.join().unwrap();
}

#[test]
fn registered_selection_count_id_all_actions_keep_exact_members_and_empty_counts(){
 use filesmate_compact_index_slice::{Namespace,durable::Terminal,sorted_query::SymbolicSelection,selection::SelectionAction};
 use std::os::windows::ffi::OsStrExt;
 let(_,b,r)=fixture();let gate=Arc::new(ReadInterlock::default());let o=owner(&b,&gate);let mut source=begin(&o.registry,&b,&gate,&r,Decision::ExplicitRebuild,1,Default::default());drive(&mut source,State::Ready);let OwnedParts{mut store,lifetime}=source.take_ready().unwrap();drop(source);
 let mut id=[0;16];id[..8].copy_from_slice(&r.id.object.to_le_bytes());store.register_namespace(1,Namespace{anchor:r.path.as_os_str().encode_wide().collect(),volume:r.id.volume,file_id:id}).unwrap();let g=live_stage(&mut store,1,12);let p=store.finish_generation(&g,Terminal::Complete,0).unwrap().published.unwrap();let owner=store.new_selection_owner().unwrap();let mut old=None;
 for (action,range,expected) in [(SelectionAction::Replace,(2,6),vec![2,3,4,5]),(SelectionAction::Union,(4,8),vec![2,3,4,5,6,7]),(SelectionAction::Toggle,(3,7),vec![2,7]),(SelectionAction::Remove,(0,3),vec![7]),(SelectionAction::Replace,(0,0),vec![])]{
  let selector=SymbolicSelection{ranges:vec![range],..Default::default()};let budget=store.estimate_mutation_published_selection(&owner,[1;16],old.as_ref(),&p,live_plan(),selector.clone(),action).unwrap();assert_eq!(budget.max_new_members,expected.len() as u64);
  let cap=store.mutate_published_selection(&owner,[1;16],old.as_ref(),&p,live_plan(),selector,action,budget).unwrap();assert_eq!(cap.count(),expected.len() as u64);
  let rows=store.selection_memory(&cap,live_plan(),filesmate_compact_index_slice::sorted_query::ResolveBudget{max_entries:32,max_bytes:65536}).unwrap();assert_eq!(rows.entries.iter().map(|e|e.entry.display_name.clone()).collect::<Vec<_>>(),expected.iter().map(|i|format!("entry-{i:05}")).collect::<Vec<_>>());old=Some(cap);
 }
 lifetime.release_dirty(store);o.stop();o.join().unwrap();
}
#[test]
fn registered_selection_count_id_partial_missing_groups_keep_both_generations(){
 use filesmate_compact_index_slice::{Namespace,sorted_query::SymbolicSelection,selection::{SelectionAction,SelectionBudget,RebasePlan}};
 use std::os::windows::ffi::OsStrExt;
 let(_,b,r)=fixture();let gate=Arc::new(ReadInterlock::default());let o=owner(&b,&gate);let mut source=begin(&o.registry,&b,&gate,&r,Decision::ExplicitRebuild,1,Default::default());drive(&mut source,State::Ready);let OwnedParts{mut store,lifetime}=source.take_ready().unwrap();drop(source);
 let mut id=[0;16];id[..8].copy_from_slice(&r.id.object.to_le_bytes());store.register_namespace(1,Namespace{anchor:r.path.as_os_str().encode_wide().collect(),volume:r.id.volume,file_id:id}).unwrap();let g=live_stage(&mut store,1,3);store.finish_observed_partial(&g,"partial".into(),1).unwrap();let p=store.observed_token(1).unwrap().unwrap();let owner=store.new_selection_owner().unwrap();let all=SymbolicSelection{default_selected:true,..Default::default()};
 let budget=store.estimate_mutation_observed_selection(&owner,[1;16],None,&p,live_plan(),all.clone(),SelectionAction::Replace).unwrap();let cap=store.mutate_observed_selection(&owner,[1;16],None,&p,live_plan(),all.clone(),SelectionAction::Replace,budget).unwrap();assert_eq!(cap.count(),3);
 let g=live_stage(&mut store,2,1);store.finish_observed_partial_with_selections(&g,"partial".into(),1,vec![RebasePlan{cap:cap.clone(),plan:live_plan()}],SelectionBudget{max_new_members:0,max_old_members:3,max_sets:1,max_aux_bytes:0}).unwrap();let p=store.observed_token(1).unwrap().unwrap();
 let budget=store.estimate_mutation_observed_selection(&owner,[1;16],Some(&cap),&p,live_plan(),all.clone(),SelectionAction::Union).unwrap();assert_eq!(budget.max_new_members,3);let cap=store.mutate_observed_selection(&owner,[1;16],Some(&cap),&p,live_plan(),all,SelectionAction::Union,budget).unwrap();assert_eq!(cap.count(),3);assert_eq!(store.selection_summary(&cap,None).unwrap().files,3);assert!(store.reclaim_candidate(1).unwrap().is_none(),"old generation remains referenced by the missing members");
 lifetime.release_dirty(store);o.stop();o.join().unwrap();
}
