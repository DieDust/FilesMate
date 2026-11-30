//! Real compact actor + guarded storage + physical files, no wide-table oracle.
use super::*;
fn ready(label:&str,n:usize)->(Fixture,Actor,Receiver<DirectoryUpdate>,ViewSummary){
 let f=Fixture::new(label);for i in 0..n{f.write(&format!("item-{i:04}.txt"));}
 let mut actor=Actor::open(f.options(),Some(f.gate.clone())).unwrap();pump(&mut actor,|a|matches!(a.state,LoadState::Complete|LoadState::Empty));
 let (reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
 actor.command(Command::Search{ticket:ticket(),path:f.root.path.clone(),expected:Some(f.root.id),scope:Scope::Subtree,options:ViewOptions{query:Some(String::new()),..Default::default()},query_generation:17,cancel:Cancel::default(),reply});
 actor.publish_views();let v=view(&rx,|s|matches!(s,LoadState::Complete|LoadState::Empty));(f,actor,rx,v)
}
fn ready_large_initial(label:&str,n:usize)->(Fixture,Actor,Receiver<DirectoryUpdate>,ViewSummary){
 let f=Fixture::new(label);for i in 0..n{f.write(&format!("item-{i:04}.txt"));}
 let mut actor=Actor::open(f.options(),Some(f.gate.clone())).unwrap();// Only this10k fixture initial enumeration gets a60s functional budget, not a performance claim.
 // Synchronous SQL/native calls are not preempted; the runner retains its hard limit.
 let deadline=super::super::diagnostics::deadline_or(Instant::now()+Duration::from_secs(60));
 while !matches!(actor.state,LoadState::Complete|LoadState::Empty){
  assert!(Instant::now()<deadline,"10k initial ready timeout: state={:?} epoch={} active={} trace={}",actor.state,actor.epoch,actor.scan_active,super::super::diagnostics::snapshot());
  actor.release_and_resume();while let Some(event)=actor.session.try_scan().unwrap(){actor.accept(event);}
  actor.maintenance_tick();thread::sleep(Duration::from_millis(2));
 }
 let (reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
 actor.command(Command::Search{ticket:ticket(),path:f.root.path.clone(),expected:Some(f.root.id),scope:Scope::Subtree,options:ViewOptions{query:Some(String::new()),..Default::default()},query_generation:17,cancel:Cancel::default(),reply});
 actor.publish_views();let v=view(&rx,|s|matches!(s,LoadState::Complete|LoadState::Empty));(f,actor,rx,v)
}
fn select(a:&mut Actor,rx:&Receiver<DirectoryUpdate>,v:&ViewSummary,s:SelectionCommand)->ViewSummary{
 a.command(Command::Directory(DirectoryCommand::Select{ticket:ticket(),revision:v.revision,selection:s,primary:None}));a.publish_views();view(rx,|_|true)
}
fn capture(a:&mut Actor,v:&ViewSummary,selection_revision:u64,one:Option<RowId>)->Result<Vec<LocatedFile>,String>{
 let(tx,rx)=mpsc::sync_channel(1);a.command(Command::Directory(DirectoryCommand::CaptureSelection{ticket:ticket(),revision:v.revision,expected_selection_revision:selection_revision,request:42,one,reply:tx}));
 let DirectoryUpdate::Captured{result,..}=rx.recv_timeout(Duration::from_secs(2)).unwrap()else{panic!("capture reply")};result
}
fn rows(a:&mut Actor,rx:&Receiver<DirectoryUpdate>,v:&ViewSummary)->Vec<DirectoryRow>{
 a.command(Command::Directory(DirectoryCommand::Page{ticket:ticket(),revision:v.revision,start:0}));let DirectoryUpdate::Page{rows,..}=wait(rx,|e|matches!(e,DirectoryUpdate::Page{..}))else{unreachable!()};rows
}
#[test]fn compact_selection_same_count_capture_revision_and_page_flags(){
 let(_f,mut a,rx,v)=ready("s1-selection",3);let r=rows(&mut a,&rx,&v);
 let first=select(&mut a,&rx,&v,SelectionCommand::One{row:r[0].id,toggle:false});assert_eq!(first.selected,1);
 let second=select(&mut a,&rx,&first,SelectionCommand::One{row:r[1].id,toggle:false});assert!(second.selection_revision>first.selection_revision);
 assert!(capture(&mut a,&second,first.selection_revision,None).is_err());
 assert_eq!(capture(&mut a,&second,second.selection_revision,None).unwrap(),vec![r[1].entry.file.clone()]);
 let now=rows(&mut a,&rx,&second);assert_eq!(now.iter().filter(|r|r.selected).map(|r|r.id).collect::<Vec<_>>(),vec![r[1].id]);
}
#[test]fn compact_selection_range_cross_page_all_toggle_clear_and_anchor(){
 let(_f,mut a,rx,v)=ready("s1-range",300);
 let v=select(&mut a,&rx,&v,SelectionCommand::Range{start:125,end:270,additive:false});assert_eq!(v.selected,146);
 let files=capture(&mut a,&v,v.selection_revision,None).unwrap();assert_eq!(files.len(),146);assert_eq!(files[0].path.file_name().unwrap(),"item-0125.txt");
 let v=select(&mut a,&rx,&v,SelectionCommand::All);assert_eq!(v.selected,300);
 let r=rows(&mut a,&rx,&v);a.command(Command::Directory(DirectoryCommand::Anchor{ticket:ticket(),row:Some(r[2].id),index:2}));
 let v=select(&mut a,&rx,&v,SelectionCommand::Index{index:2,toggle:true});assert_eq!(v.selected,299);assert_eq!(v.anchor_index,2);
 let v=select(&mut a,&rx,&v,SelectionCommand::RangeFrom{anchor:r[2].id,end:5,additive:false});assert_eq!(v.selected,4);
 let v=select(&mut a,&rx,&v,SelectionCommand::Clear);assert_eq!(v.selected,0);assert!(capture(&mut a,&v,v.selection_revision,None).unwrap().is_empty());
}
#[test]fn compact_capture_rechecks_same_path_replacement_and_deleted_file(){
 let(f,mut a,rx,v)=ready("s1-replace",2);let r=rows(&mut a,&rx,&v);
 let v=select(&mut a,&rx,&v,SelectionCommand::All);
 std::fs::rename(&r[0].entry.file.path,f.root.path.join("held-original.txt")).unwrap();std::fs::write(&r[0].entry.file.path,b"replacement").unwrap();
 assert_ne!(fm_platform_windows::locate(&r[0].entry.file.path).unwrap().id,r[0].entry.file.id);
 assert!(capture(&mut a,&v,v.selection_revision,Some(r[0].id)).is_err());
 std::fs::remove_file(&r[1].entry.file.path).unwrap();assert!(capture(&mut a,&v,v.selection_revision,None).is_err());
}
#[test]fn compact_capture_whole_selection_over_1024_is_rejected_not_truncated(){
 let(_f,mut a,rx,v)=ready("s1-capture-budget",1025);let v=select(&mut a,&rx,&v,SelectionCommand::All);assert_eq!(v.selected,1025);
 assert!(capture(&mut a,&v,v.selection_revision,None).unwrap_err().contains("1024"));assert_eq!(a.panels[&ticket().session].selection.members.len(),1025);
}
#[test]fn compact_old_publication_row_and_old_view_cannot_capture_new_generation(){
 let(f,mut a,rx,v)=ready("s1-generation",2);let r=rows(&mut a,&rx,&v);let v=select(&mut a,&rx,&v,SelectionCommand::All);
 f.write("new.txt");a.invalidate(true);pump(&mut a,|a|matches!(a.state,LoadState::Complete));a.publish_views();
 let fresh=view(&rx,|s|matches!(s,LoadState::Complete));assert_eq!(fresh.selected,2);
 assert!(capture(&mut a,&v,v.selection_revision,None).is_err());assert!(capture(&mut a,&fresh,fresh.selection_revision,Some(r[0].id)).is_err());
}
#[test]fn compact_memory_identity_roundtrip_details_and_stale_query_rejection(){
 let(_f,mut a,rx,v)=ready("s1-memory",3);let r=rows(&mut a,&rx,&v);let v=select(&mut a,&rx,&v,SelectionCommand::One{row:r[1].id,toggle:false});
 a.command(Command::Directory(DirectoryCommand::Anchor{ticket:ticket(),row:Some(r[1].id),index:1}));
 let(tx,out)=mpsc::sync_channel(1);a.command(Command::Directory(DirectoryCommand::CaptureMemory{ticket:ticket(),revision:Some(v.revision),request:3,fractional_ratio:0.25,reply:tx}));
 let DirectoryUpdate::MemoryCaptured{result:Ok(memory),..}=out.recv_timeout(Duration::from_secs(2)).unwrap()else{panic!("memory")};assert_eq!(memory.selected,vec![r[1].entry.file.clone()]);
 let v=select(&mut a,&rx,&v,SelectionCommand::Clear);assert_eq!(v.selected,0);
 a.command(Command::Directory(DirectoryCommand::RestoreMemory{ticket:ticket(),request:4,memory:memory.clone()}));
 let DirectoryUpdate::MemoryRestored{result:Ok(restored),..}=wait(&rx,|e|matches!(e,DirectoryUpdate::MemoryRestored{..}))else{panic!("restore")};assert_eq!(restored.selected,1);
 a.publish_views();let v=view(&rx,|_|true);assert_eq!(capture(&mut a,&v,v.selection_revision,None).unwrap(),memory.selected);
 a.command(Command::Directory(DirectoryCommand::Details{ticket:ticket(),preview:ticket(),row:r[1].id}));let DirectoryUpdate::Details{text,..}=wait(&rx,|e|matches!(e,DirectoryUpdate::Details{..}))else{unreachable!()};assert!(text.contains("item-0001"));
 let mut invalid=memory;invalid.options.filter="different".into();a.command(Command::Directory(DirectoryCommand::RestoreMemory{ticket:ticket(),request:5,memory:invalid}));
 let DirectoryUpdate::MemoryRestored{result,..}=wait(&rx,|e|matches!(e,DirectoryUpdate::MemoryRestored{..}))else{unreachable!()};assert!(result.is_err());
}
#[test]fn compact_capture_cancel_and_closed_session_reply_without_opening(){
 let(_f,mut a,rx,v)=ready("s1-cancel",1);let v=select(&mut a,&rx,&v,SelectionCommand::All);
 a.panels[&ticket().session].cancel.cancel();assert!(capture(&mut a,&v,v.selection_revision,None).is_err());
 a.command(Command::Directory(DirectoryCommand::Close(ticket().session)));assert!(capture(&mut a,&v,v.selection_revision,None).is_err());
}
#[test]fn compact_native_capture_rejects_new_multilink_without_weakening_scope(){
 let(f,mut a,rx,v)=ready("s1-links",1);let first=rows(&mut a,&rx,&v)[0].entry.file.clone();
 let v=select(&mut a,&rx,&v,SelectionCommand::All);
 let link=f.root.path.join("other-link.txt");std::fs::hard_link(&first.path,&link).unwrap();
 assert_eq!(fm_platform_windows::locate(&link).unwrap().id,first.id);
 // Private native authorization deliberately enforces single-link. Membership
 // hardlink separation is tested in the core resolver, not by weakening capture.
 assert!(capture(&mut a,&v,v.selection_revision,None).is_err());
 assert_eq!(a.panels[&ticket().session].selection.members.len(),1);
}

#[test]fn compact_options_revoke_old_view_even_when_new_count_is_cancelled(){
 let(_f,mut a,rx,v)=ready("s1-options-revoke",3);let v=select(&mut a,&rx,&v,SelectionCommand::All);
 let cancel=a.panels[&ticket().session].cancel.clone();a.before_query_return=Some(Box::new(move||cancel.cancel()));
 a.command(Command::Directory(DirectoryCommand::Options{ticket:ticket(),query_generation:18,options:ViewOptions{query:Some("item-0001".into()),..Default::default()}}));
 a.publish_views();assert!(a.panels[&ticket().session].token.is_none());assert!(a.panels[&ticket().session].revision>v.revision);
 assert!(capture(&mut a,&v,v.selection_revision,None).is_err());
}
#[test]fn compact_overbudget_range_is_atomic_and_foreign_row_is_not_a_member(){
 let(_f,mut a,rx,v)=ready("s1-atomic-budget",3);let v=select(&mut a,&rx,&v,SelectionCommand::Index{index:0,toggle:false});
 let before=capture(&mut a,&v,v.selection_revision,None).unwrap();
 a.command(Command::Directory(DirectoryCommand::Select{ticket:ticket(),revision:v.revision,selection:SelectionCommand::Range{start:0,end:4096,additive:false},primary:None}));
 let DirectoryUpdate::Error{message,..}=rx.recv_timeout(Duration::from_secs(2)).unwrap()else{panic!("budget rejection")};assert!(message.contains("budget"));
 assert_eq!(capture(&mut a,&v,v.selection_revision,None).unwrap(),before);
 assert!(capture(&mut a,&v,v.selection_revision,Some(RowId(i64::MAX))).is_err());
}
#[test]fn compact_suspended_memory_is_inert_and_never_reopens_source(){
 let(_f,mut a,rx,v)=ready("s1-suspended-memory",2);let v=select(&mut a,&rx,&v,SelectionCommand::All);
 a.panels[&ticket().session].cancel.cancel();a.session.request_release();
 let(tx,out)=mpsc::sync_channel(1);a.command(Command::Directory(DirectoryCommand::CaptureMemory{ticket:ticket(),revision:None,request:73,fractional_ratio:0.,reply:tx}));
 let DirectoryUpdate::MemoryCaptured{result:Ok(memory),..}=out.recv_timeout(Duration::from_secs(2)).unwrap()else{panic!("suspended memory")};assert_eq!(memory.selected.len(),2);assert_eq!(memory.state,LoadState::Cancelled);
 assert!(capture(&mut a,&v,v.selection_revision,None).is_err());assert!(a.session.release_requested());
}

#[test]fn compact_pending_memory_keeps_original_ticket_and_cannot_follow_resume(){
 let(f,mut a,rx,v)=ready("s1-pending-ticket",1);let v=select(&mut a,&rx,&v,SelectionCommand::All);
 let(tx,out)=mpsc::sync_channel(1);a.command(Command::Directory(DirectoryCommand::CaptureMemory{ticket:ticket(),revision:Some(v.revision),request:1,fractional_ratio:0.,reply:tx}));
 let DirectoryUpdate::MemoryCaptured{result:Ok(memory),..}=out.recv_timeout(Duration::from_secs(2)).unwrap()else{panic!("memory")};
 let next=Ticket{generation:2,..ticket()};let(reply,out)=mpsc::sync_channel(RESPONSE_QUEUE);
 a.command(Command::Search{ticket:next,path:f.root.path.clone(),expected:Some(f.root.id),scope:Scope::Subtree,options:memory.options.clone(),query_generation:18,cancel:Cancel::default(),reply});
 a.command(Command::Directory(DirectoryCommand::RestoreMemory{ticket:next,request:74,memory}));assert!(a.panels[&next.session].restore.is_some());
 let resumed=Ticket{generation:3,..next};a.command(Command::Resume{ticket:resumed,cancel:Cancel::default()});a.publish_views();
 let DirectoryUpdate::MemoryRestored{ticket:actual,request,result}=wait(&out,|e|matches!(e,DirectoryUpdate::MemoryRestored{..}))else{unreachable!()};assert_eq!((actual,request),(next,74));assert!(result.is_err());assert!(a.panels[&next.session].selection.members.is_empty());
}
#[test]fn compact_reopened_publisher_rejects_old_session_token_with_same_publication(){
 use filesmate_compact_index_slice::sorted_query::{Selector,ResolveBudget};
 let(f,mut a,_rx,_v)=ready("s1-token-owner",1);let old=a.current_query_token().unwrap().unwrap();
 a.build_paused=true;a.session.request_release();pump(&mut a,|a|a.session.is_released());assert!(a.receipt.is_some());
 f.gate.store(true,Ordering::Release);a.build_paused=false;a.requested=Some(Start::Automatic);a.rescan_after=Instant::now();a.maintenance_after=Instant::now();a.release_and_resume();
 let fresh=a.current_query_token().unwrap().unwrap();assert_ne!(old,fresh);
 let q=request(&ViewOptions::default(),Scope::Subtree,&f.root.path).unwrap();let cap=a.session.capability().unwrap();
 let (old_result,new_result)=a.session.with_source(&cap,|source,_|{
  let budget=ResolveBudget{max_entries:10,max_bytes:1024*1024};
  let rejected=source.publisher.resolve_session(&old,&q,Selector::Ordinals{start:0,end:1},budget,Arc::new(||false),false);
  let accepted=source.publisher.resolve_session(&fresh,&q,Selector::Ordinals{start:0,end:1},budget,Arc::new(||false),false);
  Ok((rejected,accepted))
 }).unwrap();
 f.gate.store(false,Ordering::Release);
 assert!(matches!(old_result,Err(PushedQueryFailure::Failure(ref m)) if m.contains("Foreign publisher")));assert_eq!(new_result.unwrap().entries.len(),1);
}

#[test]fn compact_session_read_entries_propagate_instance_stop_without_finishing_sql(){
 for mode in 0..4{
  let(_f,mut a,rx,v)=ready(&format!("s1-terminal-{mode}"),1);let r=rows(&mut a,&rx,&v);let v=select(&mut a,&rx,&v,SelectionCommand::All);
  let(tx,memory_rx)=mpsc::sync_channel(1);a.command(Command::Directory(DirectoryCommand::CaptureMemory{ticket:ticket(),revision:Some(v.revision),request:1,fractional_ratio:0.,reply:tx}));
  let DirectoryUpdate::MemoryCaptured{result:Ok(memory),..}=memory_rx.recv_timeout(Duration::from_secs(2)).unwrap()else{panic!("seed memory")};
  let cap=a.session.capability().unwrap();a.session.with_source(&cap,|s,_|{s.publisher.stop_store_for_read_test();Ok(())}).unwrap();
  // Instance latch propagation, NOT a simulated native VFS Unknown fault.
  match mode{
   0=>{assert!(capture(&mut a,&v,v.selection_revision,None).is_err());},
   1=>a.command(Command::Directory(DirectoryCommand::Details{ticket:ticket(),preview:ticket(),row:r[0].id})),
   2=>{let(tx,out)=mpsc::sync_channel(1);a.command(Command::Directory(DirectoryCommand::CaptureMemory{ticket:ticket(),revision:Some(v.revision),request:2,fractional_ratio:0.,reply:tx}));let DirectoryUpdate::MemoryCaptured{result,..}=out.recv_timeout(Duration::from_secs(2)).unwrap()else{panic!("reply")};assert!(result.is_err());},
   _=>a.command(Command::Directory(DirectoryCommand::RestoreMemory{ticket:ticket(),request:3,memory})),
  }
  assert!(a.stopped&&a.session.release_requested());assert!(matches!(a.state,LoadState::Failed(_)));assert!(a.requested.is_none());assert!(a.receipt.is_none());
 }
}

#[test]fn compact_selection_index_range_use_query_offset_not_visible_page_origin(){
 let(_f,mut a,rx,_v)=ready("s1-offset",300);
 a.command(Command::Directory(DirectoryCommand::Options{ticket:ticket(),query_generation:18,options:ViewOptions{query:Some(String::new()),query_offset:200,..Default::default()}}));a.publish_views();let v=view(&rx,|_|true);
 let page=rows(&mut a,&rx,&v);assert_eq!(page[0].entry.name,"item-0200.txt");
 let v=select(&mut a,&rx,&v,SelectionCommand::Index{index:0,toggle:false});assert_eq!(capture(&mut a,&v,v.selection_revision,None).unwrap()[0].path.file_name().unwrap(),"item-0200.txt");
 let v=select(&mut a,&rx,&v,SelectionCommand::Range{start:1,end:3,additive:false});let files=capture(&mut a,&v,v.selection_revision,None).unwrap();assert_eq!(files.len(),3);assert_eq!(files[0].path.file_name().unwrap(),"item-0201.txt");assert_eq!(files[2].path.file_name().unwrap(),"item-0203.txt");
}

#[test]fn compact_disk_all_10000_survives_sort_and_refuses_partial_capture_memory(){
 let(_f,mut a,rx,v)=ready_large_initial("s2-disk-all-10000",10_000);
 let v=select(&mut a,&rx,&v,SelectionCommand::All);assert_eq!(v.selected,10_000);
 assert!(a.panels[&ticket().session].selection.members.is_empty(),"large All must not cache full Entries");
 assert!(rows(&mut a,&rx,&v).iter().all(|r|r.selected));
 assert!(capture(&mut a,&v,v.selection_revision,None).unwrap_err().contains("1024"));
 let(tx,out)=mpsc::sync_channel(1);a.command(Command::Directory(DirectoryCommand::CaptureMemory{ticket:ticket(),revision:Some(v.revision),request:9001,fractional_ratio:0.,reply:tx}));
 let DirectoryUpdate::MemoryCaptured{result,..}=out.recv_timeout(Duration::from_secs(2)).unwrap()else{panic!("memory reply")};assert!(result.unwrap_err().contains("4096"));
 let mut options=a.panels[&ticket().session].options.clone();options.descending=!options.descending;
 a.command(Command::Directory(DirectoryCommand::Options{ticket:ticket(),query_generation:18,options}));a.publish_views();let sorted=view(&rx,|_|true);assert_eq!(sorted.selected,10_000);
 assert!(rows(&mut a,&rx,&sorted).iter().all(|r|r.selected));
 let toggled=select(&mut a,&rx,&sorted,SelectionCommand::Index{index:0,toggle:true});assert_eq!(toggled.selected,9999);
 assert!(!rows(&mut a,&rx,&toggled)[0].selected);
 let mut options=a.panels[&ticket().session].options.clone();options.filter="item-0001".into();
 a.command(Command::Directory(DirectoryCommand::Options{ticket:ticket(),query_generation:19,options}));a.publish_views();let filtered=view(&rx,|_|true);assert_eq!(filtered.selected,0);
}

#[test]fn compact_disk_all_survives_real_source_and_cache_pause_without_expanding_members(){
 let(f,mut a,rx,v)=ready("s2-live-selection-pause",5000);let mut current=select(&mut a,&rx,&v,SelectionCommand::All);assert_eq!(current.selected,5000);
 for (turn,path) in [f.root.path.clone(),f.base.join("cache")].into_iter().enumerate(){
  let old=current.clone();let(tx,out)=mpsc::sync_channel(1);
  let pauser=thread::spawn(move||{let result=file_reads().pause(&[path],&Cancel::default());let _=tx.send(result);});
  let deadline=Instant::now()+Duration::from_secs(10);
  let pause=loop{a.release_and_resume();match out.try_recv(){Ok(r)=>break r.unwrap(),Err(mpsc::TryRecvError::Empty)=>{},Err(e)=>panic!("pause producer: {e}")}assert!(Instant::now()<deadline,"real pause close timeout");thread::sleep(Duration::from_millis(2));};
  pauser.join().unwrap();assert!(a.session.is_released());assert!(a.live_selection.is_some(),"ACK must retain only an inert live capability");
  f.write(&format!("zz-new-{turn}.txt"));drop(pause);
  pump(&mut a,|a|matches!(a.state,LoadState::Complete)&&a.session.capability().is_some());a.publish_views();current=view(&rx,|s|matches!(s,LoadState::Complete));
  assert_eq!(current.total,5001+turn);assert_eq!(current.selected,5000);
  assert!(capture(&mut a,&old,old.selection_revision,None).is_err(),"old view/session cannot capture after reopen");
  let prior_revision=current.revision;let qg=18+turn as u64;
  let mut options=a.panels[&ticket().session].options.clone();options.query_offset=5000;
  a.command(Command::Directory(DirectoryCommand::Options{ticket:ticket(),query_generation:qg,options}));a.publish_views();
  let DirectoryUpdate::View(window)=wait(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.query_generation==qg&&v.revision>prior_revision&&matches!(v.state,LoadState::Complete)))else{unreachable!()};current=window;
  assert_eq!(current.total,5001+turn);assert_eq!(current.selected,5000);
  a.command(Command::Directory(DirectoryCommand::Page{ticket:ticket(),revision:current.revision,start:0}));
  let DirectoryUpdate::Page{rows,..}=wait(&rx,|e|matches!(e,DirectoryUpdate::Page{revision,query_generation,start:0,..} if *revision==current.revision&&*query_generation==qg))else{unreachable!()};assert_eq!(rows.len(),turn+1);assert!(rows.iter().all(|r|!r.selected));
  assert!(capture(&mut a,&current,current.selection_revision,None).unwrap_err().contains("1024"));
 }
}

#[test]
#[ignore = "explicit FM_COMPACT_RUNTIME_DIAGNOSTIC=1; 90s functional diagnostic, not performance acceptance"]
fn diagnostic_10000_full_functional_with_bounded_progress(){
 let _diagnostic=crate::compact_runtime_router::diagnostics::Session::begin("diagnostic_10000_full_functional_with_bounded_progress");
 compact_disk_all_10000_survives_sort_and_refuses_partial_capture_memory();
 crate::compact_runtime_router::diagnostics::check_complete();
}

#[path="compact_total_binding_tests.rs"] mod total_binding_tests;

// Append to compact_search_session_tests.rs after merging exact S5 test delta.
#[test]
fn compact_public_none_query_memory_retains_scope_and_rejects_wrong_intent(){
 for scope in [Scope::Directory,Scope::Subtree]{
  let(f,mut actor,_old_rx,_)=ready("none-memory",2);
  let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
  actor.command(Command::Search{ticket:ticket(),path:f.root.path.clone(),expected:Some(f.root.id),scope,options:ViewOptions::default(),query_generation:18,cancel:Cancel::default(),reply:tx});
  actor.publish_views();let v=view(&rx,|s|matches!(s,LoadState::Complete|LoadState::Empty));
  assert_eq!(v.total,2);let listed=rows(&mut actor,&rx,&v);
  actor.command(Command::Directory(DirectoryCommand::Select{ticket:ticket(),revision:v.revision,selection:SelectionCommand::All,primary:Some(listed[0].id)}));
  actor.publish_views();let v=view(&rx,|_|true);
  let(tx,out)=mpsc::sync_channel(1);
  actor.command(Command::Directory(DirectoryCommand::CaptureMemory{ticket:ticket(),revision:Some(v.revision),request:301,fractional_ratio:0.0,reply:tx}));
  let event=out.recv_timeout(Duration::from_secs(2)).unwrap();
  let DirectoryUpdate::MemoryCaptured{result:Ok(memory),..}=event else{panic!("None-query memory: {event:?}")};
  let memory:ViewMemory=serde_json::from_slice(&serde_json::to_vec(&memory).unwrap()).unwrap();
  memory.validate().unwrap();assert_eq!(memory.options.query.as_deref(),Some(""));
  assert_eq!(memory.query_scope,Some(if matches!(scope,Scope::Directory){0}else{1}));
  assert_eq!(memory.primary,Some(listed[0].entry.file.clone()));
  assert_eq!(memory.selected.len(),2);assert!(actor.panels[&ticket().session].options.query.is_none());
  for bad in 0..4{
   let mut rejected=memory.clone();
   match bad{0=>rejected.query_scope=Some(if memory.query_scope==Some(0){1}else{0}),1=>rejected.options.query=Some("different".into()),2=>{rejected.options.query=None;rejected.query_scope=None;},_=>rejected.expanded.push(f.root.clone())}
   actor.command(Command::Directory(DirectoryCommand::RestoreMemory{ticket:ticket(),request:302,memory:rejected}));
   let event=wait(&rx,|e|matches!(e,DirectoryUpdate::MemoryRestored{..}));
   assert!(matches!(&event,DirectoryUpdate::MemoryRestored{result:Err(_),..}),"case={bad} event={event:?}");
  }
  let cleared=select(&mut actor,&rx,&v,SelectionCommand::Clear);assert_eq!(cleared.selected,0);
  actor.command(Command::Directory(DirectoryCommand::RestoreMemory{ticket:ticket(),request:303,memory:memory.clone()}));
  let event=wait(&rx,|e|matches!(e,DirectoryUpdate::MemoryRestored{..}));
  assert!(matches!(&event,DirectoryUpdate::MemoryRestored{result:Ok(r),..} if r.selected==2),"event={event:?}");
  actor.publish_views();let v=view(&rx,|_|true);assert_eq!(capture(&mut actor,&v,v.selection_revision,None).unwrap(),memory.selected);
  assert_eq!(actor.panels[&ticket().session].selection.primary.as_ref().map(|m|m.entry.file.clone()),memory.primary);
  assert!(actor.panels[&ticket().session].options.query.is_none());
 }
}

#[test]
fn compact_navigation_selection_restore_is_rejected_without_changing_search_members(){
 let(_f,mut a,rx,v)=ready("nt2-search-reject",3);let v=select(&mut a,&rx,&v,SelectionCommand::All);
 let expected=capture(&mut a,&v,v.selection_revision,None).unwrap();
 let(tx,memory_rx)=mpsc::sync_channel(1);a.command(Command::Directory(DirectoryCommand::CaptureMemory{ticket:ticket(),revision:Some(v.revision),request:770,fractional_ratio:0.0,reply:tx}));
 let DirectoryUpdate::MemoryCaptured{result:Ok(memory),..}=memory_rx.recv_timeout(Duration::from_secs(5)).unwrap()else{panic!("real memory capture required")};
 a.command(Command::Directory(DirectoryCommand::RestoreSelectionMemory{ticket:ticket(),request:771,memory}));
 let DirectoryUpdate::MemoryRestored{ticket:t,request:771,result:Err(message)}=wait(&rx,|e|matches!(e,DirectoryUpdate::MemoryRestored{request:771,..}))else{panic!("typed rejection required")};
 assert_eq!(t,ticket());assert_eq!(message,"Navigation selection belongs to a live directory, not search");
 let p=a.panels.get(&ticket().session).unwrap();assert_eq!(p.revision,v.revision);assert_eq!(p.selection.revision,v.selection_revision);assert_eq!(p.selection.count,3);
 assert_eq!(capture(&mut a,&v,v.selection_revision,None).unwrap(),expected);
 assert_eq!(rows(&mut a,&rx,&v).iter().filter(|r|r.selected).count(),3);
}

#[cfg(feature="experimental-compact-shadow")]
#[path="compact_shadow_actor_tests.rs"] mod shadow_actor_tests;

#[cfg(feature="experimental-compact-hot-display")]
#[path="compact_grant_actor_tests.rs"] mod grant_actor_tests;

#[cfg(feature="experimental-compact-hot-display")]
#[path="compact_display_hot_tests.rs"] mod display_hot_tests;

#[test]
#[ignore="explicit 90s functional diagnostic, not 20s performance acceptance"]
fn diagnostic_5000_pause_functional(){
 let _diagnostic=super::super::diagnostics::Session::begin("diagnostic_5000_pause_functional");
 compact_disk_all_survives_real_source_and_cache_pause_without_expanding_members();
 super::super::diagnostics::check_complete();
}
