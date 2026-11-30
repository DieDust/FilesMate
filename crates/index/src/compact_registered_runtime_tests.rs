//! Real shared settings owner -> confirmed store -> actor scanner/Page -> clean -> recovery.
use super::*;
use crate::compact_settings_handoff::{self as handoff,source::{Source as Admission,State as AdmissionState}};
use crate::compact_registry_bridge::{Decision,RebuildPolicy};
use fm_settings::compact_registry::Binding;
fn setup(f:&Fixture)->Binding{
 let profile=f.base.join("settings");let namespace=f.base.join("registered");
 std::fs::create_dir(&profile).unwrap();std::fs::create_dir(&namespace).unwrap();
 Binding{profile:fm_platform_windows::locate(&profile).unwrap(),namespace:fm_platform_windows::locate(&namespace).unwrap()}
}
fn owner(b:&Binding)->handoff::Owner{
 let(store,_)=fm_settings::Store::open(b.profile.path.clone(),None).unwrap();handoff::start(store,file_reads().clone()).unwrap()
}
fn options(f:&Fixture,b:&Binding)->FreshOptions{
 let mut o=f.options();o.capacity=crate::capacity_runtime::compact::Capacity::Explicit(512*1024*1024);o.cache_parent=b.namespace.path.clone();o.cache_name="store-00000000000000000000000000000001".into();o
}
fn admit(o:&handoff::Owner,f:&Fixture,b:&Binding,decision:Decision)->Admission{
 admit_with_capacity(o,f,b,decision,crate::capacity_runtime::compact::Capacity::Explicit(512*1024*1024))
}
fn admit_with_capacity(o:&handoff::Owner,f:&Fixture,b:&Binding,decision:Decision,capacity:crate::capacity_runtime::compact::Capacity)->Admission{
 let mut a=Admission::start(&o.registry,b.clone(),file_reads(),&Cancel::default(),decision,
 DiskLimits{capacity,max_batch_bytes:1024*1024},"store-00000000000000000000000000000001".into(),
 RebuildPolicy{max_children:3,max_retained_bytes:512*1024*1024,build_reserve_bytes:64*1024*1024,free_floor_bytes:64*1024*1024},
 read_scope::ReadBinding::Ordinary,f.root.clone(),Default::default()).unwrap();
 let deadline=crate::compact_runtime_router::diagnostics::deadline_or(Instant::now()+Duration::from_secs(20));while a.poll().unwrap()!=AdmissionState::Ready{assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(1));}a
}
fn drain(o:&mut handoff::Owner)->handoff::DrainReport{
 o.begin_drain().unwrap();let deadline=crate::compact_runtime_router::diagnostics::deadline_or(Instant::now()+Duration::from_secs(20));
 loop{
  while let Ok((_,result))=o.receipts.try_recv(){result.unwrap();}
  if let Some(report)=o.poll_drain().unwrap(){assert_eq!(o.join_drained().unwrap(),report);return report}
  assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(1));
 }
}
fn clean(client:&Client){client.close_normal().unwrap().recv_timeout(crate::compact_runtime_router::diagnostics::timeout_or(Duration::from_secs(20))).unwrap().unwrap();}
fn registry(b:&Binding)->serde_json::Value{serde_json::from_slice(&std::fs::read(b.profile.path.join("compact-startup-v1.json")).unwrap()).unwrap()}
#[test]
fn registered_actor_real_page_clean_and_new_owner_recovers_published_rows(){
 fn assert_send<T:Send>(){} assert_send::<OwnedParts>();
 let f=Fixture::new("registered-roundtrip");f.write("a.txt");f.write("b.txt");let b=setup(&f);
 let(store,loaded)=fm_settings::Store::open(b.profile.path.clone(),None).unwrap();let mut snapshot=loaded.snapshot;snapshot.revision=9;
 let mut o=handoff::start(store,file_reads().clone()).unwrap();o.preferences.try_send(snapshot).unwrap();
 let mut admission=admit(&o,&f,&b,Decision::ExplicitRebuild);
 let cache=admission.ready_cache_path().unwrap();let mut opts=options(&f,&b);opts.cache_parent=cache.parent().unwrap().to_path_buf();opts.cache_name=cache.file_name().unwrap().to_owned();
 let client=Client::start_registered(opts,&mut admission).unwrap();drop(admission);
 let(_tx,rx)=search(&client,&f.root,0,RESPONSE_QUEUE);let v=view(&rx,|s|matches!(s,LoadState::Complete));
 assert_eq!(page(&client,&rx,v.revision,0).iter().map(|r|r.entry.name.as_str()).collect::<Vec<_>>(),["a.txt","b.txt"]);
 clean(&client);drop(client);assert_eq!(registry(&b)["active"]["state"]["state"],"Clean");let report=drain(&mut o);assert_eq!(report.preference_receipts,1);assert!(report.registry_receipts>=4);drop(o);
 let(store,loaded)=fm_settings::Store::open(b.profile.path.clone(),None).unwrap();assert_eq!(loaded.snapshot.revision,9);let mut o=handoff::start(store,file_reads().clone()).unwrap();let mut admission=admit(&o,&f,&b,Decision::RecoverOnly);let parts=admission.take_ready().unwrap();drop(admission);
 // Block the new scanner, not the query: rows must come from recovered durable publication.
 f.gate.store(true,Ordering::Release);let client=Client::start_inner(options(&f,&b),Some(parts),false,Some(f.gate.clone())).unwrap();
 let(_tx,rx)=search(&client,&f.root,0,RESPONSE_QUEUE);let DirectoryUpdate::View(v)=wait(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.total==2))else{unreachable!()};
 assert!(!matches!(v.state,LoadState::Complete|LoadState::Empty),"gated recovery is readable, not fresh");
 assert_eq!(page(&client,&rx,v.revision,0).iter().map(|r|r.entry.name.as_str()).collect::<Vec<_>>(),["a.txt","b.txt"]);
 f.gate.store(false,Ordering::Release);clean(&client);drop(client);drain(&mut o);
}
#[test]
fn registered_actor_uses_persisted_epoch_and_dirty_release_is_terminal(){
 let f=Fixture::new("registered-epoch");f.write("x.txt");let b=setup(&f);let o=owner(&b);
 let mut a=admit(&o,&f,&b,Decision::ExplicitRebuild);let c=Client::start_registered(options(&f,&b),&mut a).unwrap();
 let(_,rx)=search(&c,&f.root,0,RESPONSE_QUEUE);view(&rx,|s|matches!(s,LoadState::Complete));clean(&c);drop(c);drop(a);o.stop();o.join().unwrap();
 let o=owner(&b);let mut a=admit(&o,&f,&b,Decision::RecoverOnly);
 let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),None).unwrap();
 assert!(actor.epoch>0);assert_eq!(actor.state,LoadState::Partial("Recovered snapshot awaiting a fresh ordinary scan".into()));
 actor.session.request_release();actor.release_and_resume();assert!(actor.stopped&&actor.session.is_released());
 let status=actor.status().unwrap();assert!(!status.roots[0].work_pending);assert!(status.roots[0].reason.contains("旧索引保持 Dirty"));assert!(status.roots[0].reason.contains("unclassified-release"));actor.invalidate(true);assert!(actor.stopped);assert!(actor.requested.is_none());
 assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");drop(actor);drop(a);o.stop();o.join().unwrap();
}
#[test]
fn registered_pause_releases_real_cache_before_global_ack_without_settings_clean(){
 let f=Fixture::new("registered-pause");f.write("x.txt");let b=setup(&f);let o=owner(&b);let mut a=admit(&o,&f,&b,Decision::ExplicitRebuild);
 let c=Client::start_registered(options(&f,&b),&mut a).unwrap();drop(a);let(_,rx)=search(&c,&f.root,0,RESPONSE_QUEUE);view(&rx,|s|matches!(s,LoadState::Complete));
 let path=b.namespace.path.clone();let(t,r)=mpsc::sync_channel(1);let worker=thread::spawn(move||{t.send(file_reads().pause(&[path],&Cancel::default())).unwrap();});
 let pause=r.recv_timeout(Duration::from_secs(20)).unwrap().unwrap();assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");
 use std::os::windows::fs::OpenOptionsExt;
 let db=b.namespace.path.join("store-00000000000000000000000000000001").join("compact-r6.sqlite");
 let handle=std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(db).unwrap();drop(handle);
 drop(pause);worker.join().unwrap();drop(c);o.stop();o.join().unwrap();
}

#[test]
fn registered_handoff_rejects_policy_change_before_actor_query_or_scan(){
 let f=Fixture::new("registered-policy");let b=setup(&f);let o=owner(&b);let mut a=admit(&o,&f,&b,Decision::ExplicitRebuild);
 let mut opts=options(&f,&b);opts.exclusions.revision=1;
 assert!(Client::start_registered(opts,&mut a).is_err());
 assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");drop(a);o.stop();o.join().unwrap();
}
#[test]
fn registered_stopped_owner_cannot_mint_clean_or_reopen(){
 let f=Fixture::new("registered-stopped");let b=setup(&f);let o=owner(&b);let mut a=admit(&o,&f,&b,Decision::ExplicitRebuild);
 let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),None).unwrap();
 let cap=actor.session.capability().unwrap();actor.session.with_source(&cap,|s,_|{s.publisher.stop_store_for_read_test();s.normal_close.store(true,Ordering::Release);Ok(())}).unwrap();
 actor.session.request_release();actor.release_and_resume();
 assert!(actor.stopped&&actor.session.is_released()&&actor.receipt.is_none());assert!(actor.clean_pending.is_none());
 assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");drop(actor);drop(a);o.stop();o.join().unwrap();
 // Stopped helper exercises the owner gate, not a fabricated VFS Unknown receipt.
}

#[test]
fn registered_clean_recovery_preserves_durable_failed_without_automatic_rebuild(){
 let f=Fixture::new("registered-failed");let b=setup(&f);let o=owner(&b);let mut a=admit(&o,&f,&b,Decision::ExplicitRebuild);
 let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),None).unwrap();
 let cap=actor.session.capability().unwrap();actor.session.with_source(&cap,|s,_|{
  s.publisher.begin(7,Start::Automatic,Mode::Normal)?;
  assert_eq!(s.publisher.accept(Scan::End{root:f.root.path.clone(),epoch:7,state:LoadState::Failed("typed root failure".into()),issues:1}),Outcome::Failed);
  assert!(!s.publisher.closed());Ok(())}).unwrap();
 let(tx,rx)=mpsc::sync_channel(1);actor.close_normal(tx);let deadline=Instant::now()+Duration::from_secs(20);
 loop{actor.release_and_resume();match rx.try_recv(){Ok(r)=>{r.unwrap();break},Err(mpsc::TryRecvError::Empty)=>{},Err(e)=>panic!("{e}")};assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(1));}
 drop(actor);drop(a);o.stop();o.join().unwrap();
 let o=owner(&b);let mut a=admit(&o,&f,&b,Decision::RecoverOnly);let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),None).unwrap();
 assert_eq!(actor.issues,1);assert_eq!(actor.epoch,7);assert_eq!(actor.state,LoadState::Failed("typed root failure".into()));assert!(actor.requested.is_none());
 #[cfg(not(feature="experimental-compact-hot-display"))]
 {let(_rx,first)=cold_first_view(&mut actor,&f);assert_eq!(first.state,LoadState::Failed("typed root failure".into()));}
 #[cfg(feature="experimental-compact-hot-display")]
 {
  // Hot display must reject terminal failure, not fall back to a readable view.
  actor.release_and_resume();assert!(!actor.scan_active);
  let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
  actor.command(Command::Search{ticket:ticket(),path:f.root.path.clone(),expected:Some(f.root.id),scope:Scope::Subtree,options:ViewOptions::default(),query_generation:17,cancel:Cancel::default(),reply:tx});
  actor.publish_views();let mut rejected=false;
  for event in rx.try_iter(){match event{
   DirectoryUpdate::Error{ticket:actual,message}=>{assert_eq!(actual,ticket());assert_eq!(message,"typed root failure");rejected=true;},
   DirectoryUpdate::View(_)|DirectoryUpdate::Page{..}=>panic!("terminal failed hot source must not publish readable output"),
   _=>{}
  }}
  assert!(rejected,"expected explicit terminal failure response");
 }
 assert!(actor.panels[&ticket().session].total_binding.is_none());
 actor.command(Command::NotificationGap);actor.release_and_resume();actor.maintenance_tick();
 assert_eq!(actor.issues,1);assert_eq!(actor.epoch,7);assert_eq!(actor.state,LoadState::Failed("typed root failure".into()));assert!(actor.requested.is_none());
 drop(actor);drop(a);o.stop();o.join().unwrap();
}

#[test]
fn registered_original_parent_cancel_stops_actor_after_ownership_transfer(){
 let f=Fixture::new("registered-parent-cancel");let b=setup(&f);let o=owner(&b);let parent=Cancel::default();
 let mut a=Admission::start(&o.registry,b.clone(),file_reads(),&parent,Decision::ExplicitRebuild,
 DiskLimits{capacity:crate::capacity_runtime::compact::Capacity::Explicit(512*1024*1024),max_batch_bytes:1024*1024},"store-00000000000000000000000000000001".into(),
 RebuildPolicy{max_children:3,max_retained_bytes:512*1024*1024,build_reserve_bytes:64*1024*1024,free_floor_bytes:64*1024*1024},
 read_scope::ReadBinding::Ordinary,f.root.clone(),Default::default()).unwrap();
 let deadline=Instant::now()+Duration::from_secs(20);while a.poll().unwrap()!=AdmissionState::Ready{assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(1));}
 let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),None).unwrap();drop(a);parent.cancel();
 actor.release_and_resume();assert!(actor.stopped&&actor.session.is_released());assert!(actor.clean_pending.is_none());
 assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");drop(actor);o.stop();o.join().unwrap();
}

#[test]
fn registered_clean_recovery_preserves_partial_issue_count(){
 let f=Fixture::new("registered-partial");let b=setup(&f);let o=owner(&b);let mut a=admit(&o,&f,&b,Decision::ExplicitRebuild);
 let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),None).unwrap();
 let cap=actor.session.capability().unwrap();actor.session.with_source(&cap,|s,_|{
  s.publisher.begin(7,Start::Automatic,Mode::Normal)?;
  assert_eq!(s.publisher.accept(Scan::End{root:f.root.path.clone(),epoch:7,state:LoadState::Partial("typed partial diagnostic".into()),issues:3}),Outcome::Deferred);
  assert!(!s.publisher.closed());Ok(())}).unwrap();
 let(tx,rx)=mpsc::sync_channel(1);actor.close_normal(tx);let deadline=Instant::now()+Duration::from_secs(20);
 loop{actor.release_and_resume();match rx.try_recv(){Ok(r)=>{r.unwrap();break},Err(mpsc::TryRecvError::Empty)=>{},Err(e)=>panic!("{e}")};assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(1));}
 drop(actor);drop(a);o.stop();o.join().unwrap();
 let o=owner(&b);let mut a=admit(&o,&f,&b,Decision::RecoverOnly);let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),None).unwrap();
 assert_eq!(actor.issues,3);assert_eq!(actor.epoch,7);assert_eq!(actor.state,LoadState::Partial("typed partial diagnostic".into()));assert!(actor.requested.is_some());
 drop(actor);drop(a);o.stop();o.join().unwrap();
}

#[test]
fn registered_gap_after_close_intent_before_release_stays_dirty(){
 let f=Fixture::new("registered-close-gap");let b=setup(&f);let o=owner(&b);let mut a=admit(&o,&f,&b,Decision::ExplicitRebuild);
 let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),None).unwrap();
 let(tx,rx)=mpsc::sync_channel(1);actor.close_normal(tx);actor.command(Command::NotificationGap);actor.release_and_resume();
 assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap().is_err());assert!(actor.session.is_released());
 assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");drop(actor);drop(a);o.stop();o.join().unwrap();
}

#[test]
fn registered_emergency_drop_cancels_started_normal_close_before_native_release(){
 let f=Fixture::new("registered-close-drop");f.write("x.txt");let b=setup(&f);let o=owner(&b);let mut a=admit(&o,&f,&b,Decision::ExplicitRebuild);
 let client=Client::start_registered(options(&f,&b),&mut a).unwrap();drop(a);
 let(_,rx)=search(&client,&f.root,0,RESPONSE_QUEUE);view(&rx,|s|matches!(s,LoadState::Complete));
 let(entered_tx,entered_rx)=mpsc::sync_channel(1);let(release_tx,release_rx)=mpsc::sync_channel(1);
 // A failed assertion or missing entered notification must not strand Drop in
 // an unbounded hook. The outer test releases explicitly before every assertion.
 assert!(client.control.try_send(Control::BeforeClose(Box::new(move||{
  let _=entered_tx.try_send(());let _=release_rx.recv_timeout(Duration::from_secs(15));
 }))).is_ok());
 let closed=client.close_normal();
 let entered=closed.is_ok()&&entered_rx.recv_timeout(Duration::from_secs(5)).is_ok();
 let cancel=client.registered_cancel.clone().unwrap();let dropped=thread::spawn(move||drop(client));
 let deadline=Instant::now()+Duration::from_secs(5);
 while !cancel.is_cancelled()&&Instant::now()<deadline{thread::sleep(Duration::from_millis(1));}
 let observed_cancel=cancel.is_cancelled();
 let _=release_tx.try_send(());let joined=dropped.join();
 assert!(entered,"normal close hook did not enter within five seconds");
 assert!(observed_cancel,"emergency Drop did not cancel within five seconds");
 joined.unwrap();let closed=closed.unwrap();assert!(!matches!(closed.try_recv(),Ok(Ok(()))));
 assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");o.stop();o.join().unwrap();
}

#[test]
fn registered_actor_large_all_live_source_cache_resume_page_and_clean(){
 use std::os::windows::fs::OpenOptionsExt;
 let f=Fixture::new("registered-s2-large-live");for i in 0..5001{f.write(&format!("item-{i:05}.txt"));}
 let _phase_timing=crate::compact_runtime_router::diagnostics::scan_timing::begin();
 let b=setup(&f);let mut o=owner(&b);let mut admission=admit_with_capacity(&o,&f,&b,Decision::ExplicitRebuild,crate::capacity_runtime::compact::Capacity::Automatic);
 let cache=admission.ready_cache_path().unwrap();let mut actor_options=options(&f,&b);actor_options.capacity=crate::capacity_runtime::compact::Capacity::Automatic;
 let c=Client::start_registered(actor_options,&mut admission).unwrap();drop(admission);
 let(_,rx)=search(&c,&f.root,0,RESPONSE_QUEUE);
 let initial=match std::panic::catch_unwind(std::panic::AssertUnwindSafe(||view(&rx,|s|matches!(s,LoadState::Complete)))) {
  Ok(view)=>view,
  Err(original)=>{
   crate::compact_runtime_router::diagnostics::scan_timing::dump("original-20s-failure");
   // Original 20s assertion already failed. Diagnostic is bounded separately;
   // never turns failure into success or changes the response deadline.
   let(tx,status)=mpsc::sync_channel(1);
   match c.send(Command::Manage{request:795001,action:crate::management::Action::Inspect,reply:tx}) {
    Ok(())=>match status.recv_timeout(Duration::from_secs(3)) {
     Ok(reply)=>match reply.result {Ok(value)=>println!("LARGE20_FAILURE_STATUS {}",serde_json::to_string(&value).unwrap()),Err(error)=>println!("LARGE20_FAILURE_STATUS error={error}")},
     Err(error)=>println!("LARGE20_FAILURE_STATUS unavailable={error}"),
    },
    Err(error)=>println!("LARGE20_FAILURE_STATUS send_failed={error}"),
   }
   std::panic::resume_unwind(original)
  }
 };assert_eq!(initial.total,5001);
 c.send(Command::Directory(DirectoryCommand::Select{ticket:ticket(),revision:initial.revision,selection:SelectionCommand::All,primary:None})).unwrap();
 let mut selected=view(&rx,|s|matches!(s,LoadState::Complete));assert_eq!(selected.selected,5001);
 for(turn,path)in [f.root.path.clone(),b.namespace.path.clone()].into_iter().enumerate(){
  let old=selected.clone();let(tx,out)=mpsc::sync_channel(1);let pauser=thread::spawn(move||{let _=tx.send(file_reads().pause(&[path],&Cancel::default()));});
  let pause=out.recv_timeout(crate::compact_runtime_router::diagnostics::timeout_or(Duration::from_secs(20))).unwrap().unwrap();pauser.join().unwrap();
  assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");
  let handle=std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(cache.join("compact-r6.sqlite")).unwrap();drop(handle);
  f.write(&format!("zz-new-{turn}.txt"));drop(pause);
  let DirectoryUpdate::View(v)=wait(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.total==5002+turn&&matches!(v.state,LoadState::Complete)))else{unreachable!()};selected=v;
  assert_eq!(selected.selected,5001);assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");
  let prior_revision=selected.revision;let qg=18+turn as u64;
  c.send(Command::Directory(DirectoryCommand::Options{ticket:ticket(),query_generation:qg,
   options:ViewOptions{query_offset:5001,..Default::default()}})).unwrap();
  let DirectoryUpdate::View(window)=wait(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.query_generation==qg&&v.revision>prior_revision&&matches!(v.state,LoadState::Complete)))else{unreachable!()};selected=window;
  assert_eq!(selected.total,5002+turn);assert_eq!(selected.selected,5001);
  let rows=page(&c,&rx,selected.revision,0);assert_eq!(rows.len(),turn+1);assert!(rows.iter().all(|r|!r.selected));
  let(tx,out)=mpsc::sync_channel(1);c.send(Command::Directory(DirectoryCommand::CaptureSelection{ticket:ticket(),revision:old.revision,expected_selection_revision:old.selection_revision,request:8000+turn as u64,one:None,reply:tx})).unwrap();
  let DirectoryUpdate::Captured{result,..}=out.recv_timeout(crate::compact_runtime_router::diagnostics::timeout_or(Duration::from_secs(5))).unwrap()else{panic!("capture reply")};assert!(result.is_err());
 }
 clean(&c);drop(c);assert_eq!(registry(&b)["active"]["state"]["state"],"Clean");drain(&mut o);
}

#[test]
#[ignore = "explicit FM_COMPACT_RUNTIME_DIAGNOSTIC=1; 90s functional diagnostic, not performance acceptance"]
fn diagnostic_registered_5001_pause_full_functional_with_bounded_progress(){
 let _diagnostic=crate::compact_runtime_router::diagnostics::Session::begin("diagnostic_registered_5001_pause_full_functional_with_bounded_progress");
 registered_actor_large_all_live_source_cache_resume_page_and_clean();
 crate::compact_runtime_router::diagnostics::check_complete();
}

#[test]
fn registered_actor_rejects_confirmed_capacity_mismatch_without_clean_or_reopen(){
 let f=Fixture::new("s3-capacity-mismatch");let b=setup(&f);let o=owner(&b);let mut source=admit(&o,&f,&b,Decision::ExplicitRebuild);
 let mut options=options(&f,&b);options.capacity=crate::capacity_runtime::compact::Capacity::Automatic;
 let result=Client::start_registered(options,&mut source);assert!(matches!(result,Err(ref e) if e.contains("capacity policy differs")));
 assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");drop(source);o.stop();o.join().unwrap();
}

// Direct Actor driving makes the pre-scan first View deterministic. The scanner
// itself, guarded store, registry Clean and recovery remain the real paths.
struct ColdGate(Arc<AtomicBool>);
impl Drop for ColdGate{fn drop(&mut self){self.0.store(false,Ordering::Release);}}
fn cold_clean(actor:&mut Actor){
 let(tx,rx)=mpsc::sync_channel(1);actor.close_normal(tx);let deadline=crate::compact_runtime_router::diagnostics::deadline_or(Instant::now()+Duration::from_secs(20));
 loop{actor.release_and_resume();match rx.try_recv(){Ok(result)=>{result.unwrap();return},Err(mpsc::TryRecvError::Empty)=>{},Err(e)=>panic!("{e}")};assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(1));}
}
fn cold_first_view(actor:&mut Actor,f:&Fixture)->(Receiver<DirectoryUpdate>,ViewSummary){
 actor.release_and_resume();assert!(!actor.scan_active,"first View must precede new scan start");
 let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
 actor.command(Command::Search{ticket:ticket(),path:f.root.path.clone(),expected:Some(f.root.id),scope:Scope::Subtree,options:ViewOptions::default(),query_generation:17,cancel:Cancel::default(),reply:tx});
 actor.publish_views();let v=view(&rx,|_|true);assert!(actor.panels[&ticket().session].total_binding.is_none());(rx,v)
}
fn cold_page(actor:&mut Actor,rx:&Receiver<DirectoryUpdate>,revision:u64)->Vec<DirectoryRow>{
 actor.command(Command::Directory(DirectoryCommand::Page{ticket:ticket(),revision,start:0}));
 let DirectoryUpdate::Page{rows,..}=wait(rx,|e|matches!(e,DirectoryUpdate::Page{revision:r,..}if *r==revision))else{unreachable!()};rows
}
#[test]
fn registered_cold_complete_and_zero_row_snapshots_are_partial_until_real_rescan(){
 for empty in [false,true]{
  let f=Fixture::new(if empty{"cold-zero"}else{"cold-replaced"});if !empty{f.write("same.txt");}
  let b=setup(&f);let mut o=owner(&b);let mut a=admit(&o,&f,&b,Decision::ExplicitRebuild);
  let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),None).unwrap();
  pump(&mut actor,|a|matches!(a.state,LoadState::Complete|LoadState::Empty));
  let cap=actor.session.capability().unwrap();let durable=actor.session.with_source(&cap,|s,_|Ok((s.publisher.state().clone(),s.publisher.token()))).unwrap();assert!(durable.1.is_some());
  let old_identity=if empty{None}else{Some(fm_platform_windows::locate(&f.root.path.join("same.txt")).unwrap())};
  cold_clean(&mut actor);drop(actor);drop(a);assert_eq!(registry(&b)["active"]["state"]["state"],"Clean");drain(&mut o);drop(o);
  if empty{f.write("new.txt");}else{
   // Keep the original object alive outside the source root so FileID reuse
   // cannot accidentally turn replacement into a same-identity test.
   std::fs::rename(f.root.path.join("same.txt"),f.base.join("retained-old.txt")).unwrap();f.write("same.txt");
   assert_ne!(fm_platform_windows::locate(&f.root.path.join("same.txt")).unwrap().id,old_identity.as_ref().unwrap().id);
  }
  let mut o=owner(&b);let mut a=admit(&o,&f,&b,Decision::RecoverOnly);f.gate.store(true,Ordering::Release);
  let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),Some(f.gate.clone())).unwrap();let gate=ColdGate(f.gate.clone());
  assert_eq!(actor.state,LoadState::Partial("Recovered snapshot awaiting a fresh ordinary scan".into()));
  let cap=actor.session.capability().unwrap();assert_eq!(actor.session.with_source(&cap,|s,_|Ok((s.publisher.state().clone(),s.publisher.token()))).unwrap(),durable,"freshness downgrade must not alter durable publication");
  let(rx,first)=cold_first_view(&mut actor,&f);assert!(matches!(first.state,LoadState::Partial(_)));assert_eq!(first.total,if empty{0}else{1});
  let rows=cold_page(&mut actor,&rx,first.revision);assert_eq!(rows.len(),first.total);
  if let Some(old)=old_identity{
   assert_eq!(rows[0].entry.file,old);
   let identity_error={let scope=ReadScope::private(vec![f.root.path.clone()]).unwrap();let lease=scope.authorize(&old.path).unwrap();lease.verify(&old).unwrap_err().to_string()};
   for selected in [false,true]{let(tx,captured)=mpsc::sync_channel(1);
    let command=if selected{DirectoryCommand::CaptureSelection{ticket:ticket(),revision:first.revision,expected_selection_revision:first.selection_revision,request:701,one:Some(rows[0].id),reply:tx}}else{DirectoryCommand::Capture{ticket:ticket(),revision:first.revision,request:700,one:Some(rows[0].id),reply:tx}};
    actor.command(Command::Directory(command));let DirectoryUpdate::Captured{result,..}=captured.recv_timeout(Duration::from_secs(20)).unwrap()else{panic!("identity refusal")};assert_eq!(result.unwrap_err(),identity_error,"reject actual same-path identity replacement, not an unrelated error");
   }
  }
  // Real selection intent changes selection revision. Partial totals may not
  // reuse a Complete-certified count binding, even though historical rows read.
  let queries=crate::compact_runtime_router::total_binding::FULL_QUERIES.with(|n|n.get());
  actor.command(Command::Directory(DirectoryCommand::Select{ticket:ticket(),revision:first.revision,selection:SelectionCommand::All,primary:None}));actor.publish_views();
  let selected=view(&rx,|s|matches!(s,LoadState::Partial(_)));assert!(selected.selection_revision>first.selection_revision);
  assert!(actor.panels[&ticket().session].total_binding.is_none());assert!(crate::compact_runtime_router::total_binding::FULL_QUERIES.with(|n|n.get())>queries);
  drop(gate);pump(&mut actor,|a|matches!(a.state,LoadState::Complete|LoadState::Empty));actor.publish_views();let complete=view(&rx,|s|matches!(s,LoadState::Complete|LoadState::Empty));
  assert_eq!(complete.total,1);assert!(actor.panels[&ticket().session].total_binding.is_some());let rows=cold_page(&mut actor,&rx,complete.revision);assert_eq!(rows.len(),1);assert_eq!(rows[0].entry.file,fm_platform_windows::locate(&f.root.path.join(if empty{"new.txt"}else{"same.txt"})).unwrap());
  cold_clean(&mut actor);drop(actor);drop(a);drain(&mut o);
 }
}
#[test]
fn registered_cold_observed_snapshot_keeps_partial_diagnostics_and_real_observed_token(){
 let f=Fixture::new("cold-observed");f.write("known.txt");let denied_path=f.root.path.join("denied");std::fs::create_dir(&denied_path).unwrap();std::fs::write(denied_path.join("unseen.txt"),b"fixture").unwrap();
 let denied=crate::compact_ordinary_observation::DeniedChild::new(&f.root.path,&denied_path);
 let b=setup(&f);let mut o=owner(&b);let mut a=admit(&o,&f,&b,Decision::ExplicitRebuild);let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),None).unwrap();
 pump(&mut actor,|a|matches!(a.state,LoadState::Partial(_))&&a.issues==1&&!a.scan_active);
 let state=actor.state.clone();let epoch=actor.epoch;let cap=actor.session.capability().unwrap();assert!(actor.session.with_source(&cap,|s,_|Ok(s.publisher.has_observed_for_test()&&s.publisher.token().is_none())).unwrap());
 cold_clean(&mut actor);drop(actor);drop(a);drain(&mut o);drop(o);
 let mut o=owner(&b);let mut a=admit(&o,&f,&b,Decision::RecoverOnly);f.gate.store(true,Ordering::Release);let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),Some(f.gate.clone())).unwrap();let gate=ColdGate(f.gate.clone());
 assert_eq!((actor.state.clone(),actor.issues,actor.epoch),(state,1,epoch));let cap=actor.session.capability().unwrap();assert!(actor.session.with_source(&cap,|s,_|Ok(s.publisher.has_observed_for_test()&&s.publisher.token().is_none())).unwrap());
 let(rx,first)=cold_first_view(&mut actor,&f);assert!(matches!(first.state,LoadState::Partial(_)));assert_eq!((first.total,first.issues),(2,1));assert_eq!(cold_page(&mut actor,&rx,first.revision).len(),2);
 drop(denied);drop(gate);pump(&mut actor,|a|matches!(a.state,LoadState::Complete));actor.publish_views();let complete=view(&rx,|s|matches!(s,LoadState::Complete));assert_eq!(complete.total,3);assert!(actor.panels[&ticket().session].total_binding.is_some());
 cold_clean(&mut actor);drop(actor);drop(a);drain(&mut o);
}

#[cfg(feature="experimental-compact-hot-display")]
#[path="compact_display_registered_tests.rs"] mod display_registered_tests;

// Append to compact_registered_runtime_tests.rs; existing fixtures/helpers reused.
#[test]
fn registered_gap_handoff_preserves_retry_limit_and_explicit_restart() {
 let f=Fixture::new("registered-gap-restart");f.write("x.txt");let b=setup(&f);let mut o=owner(&b);let mut a=admit(&o,&f,&b,Decision::ExplicitRebuild);
 let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),None).unwrap();
 let before=actor.status().unwrap().database_bytes;assert!(before>0);
 actor.hard_notice();actor.release_and_resume();
 assert!(!actor.stopped);assert!(actor.registered_parked.is_some());assert!(actor.session.is_released());
 let paused=actor.status().unwrap();assert_eq!(paused.database_bytes,before);assert!(paused.roots[0].paused);
 assert!(paused.startup_recovery.unwrap().contains("last successful sample"));
 // Exhaust the one finite automatic follow-up episode, then deliver another gap
 // while the native Store is parked. It may not replenish the retry quota.
 actor.retry.started();actor.schedule_followup();assert!(actor.retry.suspended);assert!(actor.requested.is_none());
 actor.hard_notice();assert!(actor.retry.suspended);assert!(actor.requested.is_none());assert!(!actor.stopped);
 // Explicit user rebuild is a distinct authorization and must survive a gap.
 actor.invalidate(true);actor.hard_notice();assert!(matches!(actor.requested,Some(Start::ExplicitRebuild)));assert!(!actor.retry.suspended);
 actor.rescan_after=Instant::now();actor.maintenance_after=Instant::now();
 let end=Instant::now()+Duration::from_secs(20);
 while actor.session.capability().is_none(){actor.release_and_resume();assert!(!actor.stopped,"{:?}",actor.state);assert!(Instant::now()<end);thread::sleep(Duration::from_millis(1));}
 assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");
 cold_clean(&mut actor);drop(actor);drop(a);drain(&mut o);
 assert_eq!(registry(&b)["active"]["state"]["state"],"Clean");
}

// Append to compact_registered_runtime_tests.rs; uses the existing owned Fixture.
#[test]
fn registered_retired_dirty_allows_explicit_rebuild_close_once_without_clean_receipt(){
 let f=Fixture::new("retired-dirty-rebuild");f.write("keep.txt");let b=setup(&f);let mut o=owner(&b);
 let mut a=admit(&o,&f,&b,Decision::ExplicitRebuild);
 let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),None).unwrap();
 let db=actor.cache.join("compact-r6.sqlite");assert!(db.exists());
 actor.session.request_release();actor.release_and_resume();
 assert!(actor.stopped&&actor.session.is_released()&&actor.retired_dirty);
 let(tx,rx)=mpsc::sync_channel(1);actor.close_normal(tx);assert!(rx.recv().unwrap().is_err());
 let(tx,rx)=mpsc::sync_channel(1);actor.close_for_rebuild(tx);rx.recv().unwrap().unwrap();
 assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");assert!(db.exists());
 drop(actor);drop(a);drain(&mut o);assert!(db.exists());
}
#[test]
fn registered_real_checkpoint_failure_cannot_be_accepted_as_retired_dirty(){
 let f=Fixture::new("rebuild-native-close-error");f.write("keep.txt");let b=setup(&f);let mut o=owner(&b);
 let mut a=admit(&o,&f,&b,Decision::ExplicitRebuild);
 let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),None).unwrap();
 let db=actor.cache.join("compact-r6.sqlite");
 // A real external SQLite read transaction retains the earlier WAL snapshot.
 // The owner's subsequent write cannot checkpoint/truncate through this reader.
 let reader=rusqlite::Connection::open_with_flags_and_vfs(std::fs::canonicalize(&db).unwrap(),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,"win32-longpath").unwrap();
 reader.execute_batch("BEGIN").unwrap();let _:i64=reader.query_row("SELECT count(*) FROM sqlite_master",[],|r|r.get(0)).unwrap();
 let cap=actor.session.capability().unwrap();
 actor.session.with_source(&cap,|s,_|{s.publisher.begin(7,Start::Automatic,Mode::Normal)?;Ok(())}).unwrap();
 let(tx,rx)=mpsc::sync_channel(1);actor.close_for_rebuild(tx);
 let deadline=Instant::now()+Duration::from_secs(20);
 let failure=loop{actor.release_and_resume();match rx.try_recv(){Ok(r)=>break r.expect_err("reader must prevent a trustworthy normal close"),Err(mpsc::TryRecvError::Empty)=>{},Err(e)=>panic!("{e}")};assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(1));};
 assert!(!failure.is_empty());assert!(actor.stopped);assert!(!actor.retired_dirty);
 let(tx,rx)=mpsc::sync_channel(1);actor.close_for_rebuild(tx);assert!(rx.recv().unwrap().is_err(),"actual close failure must not be silently accepted on retry");
 assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");assert!(db.exists());
 reader.execute_batch("ROLLBACK").unwrap();drop(reader);drop(actor);drop(a);drain(&mut o);
}

#[test]
fn registered_suspended_parked_owner_retires_without_clean_or_adoption(){
 let f=Fixture::new("parked-rebuild-retire");f.write("keep.txt");let b=setup(&f);let mut o=owner(&b);let mut a=admit(&o,&f,&b,Decision::ExplicitRebuild);
 let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),None).unwrap();let db=actor.cache.join("compact-r6.sqlite");
 // Two real actor gap boundaries consume the finite follow-up allowance.
 actor.hard_notice();actor.retry.started();actor.hard_notice();assert!(actor.retry.suspended);assert!(actor.requested.is_none());
 actor.release_and_resume();assert!(actor.session.is_released());assert!(actor.registered_parked.is_some());assert!(actor.registered_resuming.is_none());assert!(!actor.stopped);
 let(tx,rx)=mpsc::sync_channel(1);actor.close_for_rebuild(tx);rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();
 assert!(actor.stopped&&actor.retired_dirty);assert!(actor.registered_parked.is_none());assert!(actor.registered_resuming.is_none());assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");assert!(db.exists());
 drop(actor);drop(a);drain(&mut o);assert!(db.exists());
 // Independent new namespace, not recovery/adoption of the retired database.
 let profile=f.base.join("next-settings");let namespace=f.base.join("next-generation");std::fs::create_dir(&profile).unwrap();std::fs::create_dir(&namespace).unwrap();let next=Binding{profile:fm_platform_windows::locate(&profile).unwrap(),namespace:fm_platform_windows::locate(&namespace).unwrap()};let mut owner2=owner(&next);let mut admission=admit(&owner2,&f,&next,Decision::ExplicitRebuild);let client=Client::start_registered(options(&f,&next),&mut admission).unwrap();let(_,updates)=search(&client,&f.root,0,RESPONSE_QUEUE);assert_eq!(view(&updates,|s|matches!(s,LoadState::Complete)).total,1);clean(&client);drop(client);drop(admission);drain(&mut owner2);assert!(db.exists());
}

#[test]
fn registered_suspended_parked_normal_shutdown_is_clean_without_scan(){
 let f=Fixture::new("parked-normal-close");f.write("keep.txt");let b=setup(&f);let mut o=owner(&b);let mut a=admit(&o,&f,&b,Decision::ExplicitRebuild);
 let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),None).unwrap();
 actor.hard_notice();actor.retry.started();actor.hard_notice();actor.release_and_resume();assert!(actor.registered_parked.is_some());
 let epoch=actor.epoch;let(tx,rx)=mpsc::sync_channel(1);actor.close_normal(tx);let deadline=Instant::now()+Duration::from_secs(20);
 loop{actor.release_and_resume();match rx.try_recv(){Ok(r)=>{r.unwrap();break},Err(mpsc::TryRecvError::Empty)=>{},Err(e)=>panic!("{e}")}assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(1));}
 assert_eq!(actor.epoch,epoch,"shutdown must never scan");assert!(actor.stopped);assert_eq!(registry(&b)["active"]["state"]["state"],"Clean");drop(actor);drop(a);drain(&mut o);
}
#[test]
fn quiet_recovery_does_not_restart_manual_pause_cancel_or_close(){
 let f=Fixture::new("quiet-recovery-guard");let mut actor=Actor::open_inner(f.options(),None,None).unwrap();
 actor.retry.started();actor.retry.schedule(Instant::now());actor.retry.started();actor.retry.schedule(Instant::now());assert!(actor.retry.suspended);actor.requested=None;
 actor.build_paused=true;actor.poll_quiet_recovery(Instant::now()+Duration::from_secs(600));assert!(actor.requested.is_none());actor.build_paused=false;
 actor.state=LoadState::Cancelled;actor.poll_quiet_recovery(Instant::now()+Duration::from_secs(600));assert!(actor.requested.is_none());actor.state=LoadState::Partial("waiting".into());
 let(tx,_rx)=mpsc::sync_channel(1);actor.closing=Some(tx);actor.poll_quiet_recovery(Instant::now()+Duration::from_secs(600));assert!(actor.requested.is_none());actor.closing=None;
 actor.poll_quiet_recovery(Instant::now()+Duration::from_secs(600));assert!(matches!(actor.requested,Some(Start::Automatic)));assert!(!matches!(actor.state,LoadState::Complete));
}

#[test]
fn parked_close_hard_before_resume_ready_never_regrants_clean(){
 let f=Fixture::new("parked-close-hard");f.write("keep.txt");let b=setup(&f);let mut o=owner(&b);let mut a=admit(&o,&f,&b,Decision::ExplicitRebuild);
 let mut actor=Actor::open_inner(options(&f,&b),Some(a.take_ready().unwrap()),None).unwrap();actor.hard_notice();actor.retry.started();actor.hard_notice();actor.release_and_resume();assert!(actor.registered_parked.is_some());
 let(tx,rx)=mpsc::sync_channel(1);actor.close_normal(tx);assert!(actor.normal_close_intent.load(Ordering::Acquire));
 // Real live admission is in-flight, not a fabricated Ready or receipt.
 let parked=actor.registered_parked.take().unwrap();
 actor.registered_resuming=Some(HandoffSource::resume_live(parked,file_reads(),actor.registered_root_cancel.as_ref().unwrap(),actor.disk,read_scope::ReadBinding::Ordinary,actor.root.clone(),actor.exclusions.snapshot.clone()).unwrap());
 assert_eq!(actor.registered_resuming.as_ref().unwrap().state(),HandoffState::LiveResuming);
 actor.hard_notice();assert!(!actor.normal_close_intent.load(Ordering::Acquire));
 let deadline=Instant::now()+Duration::from_secs(20);loop{actor.release_and_resume();match rx.try_recv(){Ok(r)=>{assert!(r.is_err(),"gap-revoked close must not receive Clean success");break},Err(mpsc::TryRecvError::Empty)=>{},Err(e)=>panic!("{e}")}assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(1));}
 assert_eq!(registry(&b)["active"]["state"]["state"],"Dirty");assert!(actor.stopped);drop(actor);drop(a);drain(&mut o);
}
