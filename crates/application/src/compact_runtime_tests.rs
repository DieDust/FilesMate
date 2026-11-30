//! Application-level, real settings/registered actor/directory vertical tests.
//! Real backend hooks are explicit-feature-only; no mock Store, native USN, or GUI claims.
use super::*;
use fm_contracts::*;
use std::{path::PathBuf,sync::{mpsc::{self,Receiver},atomic::{AtomicU64,Ordering}},thread,time::{Duration,Instant}};
use fm_directory::service::Command as DirectoryCommand;
struct Fixture{base:PathBuf,root:LocatedFile,binding:fm_settings::compact_registry::Binding}
impl Fixture{
 fn new(label:&str)->Self{
  static NEXT:AtomicU64=AtomicU64::new(0);
  let parent=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("explicit owned fixture root required"));
  let base=parent.join(format!("s4-app-{label}-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
  assert!(!base.exists());std::fs::create_dir(&base).unwrap();
  for name in ["source","profile","registered","directory-1","directory-2"]{std::fs::create_dir(base.join(name)).unwrap();}
  let root=fm_platform_windows::locate(&base.join("source")).unwrap();
  let binding=fm_settings::compact_registry::Binding{profile:fm_platform_windows::locate(&base.join("profile")).unwrap(),namespace:fm_platform_windows::locate(&base.join("registered")).unwrap()};
  Self{base,root,binding}
 }
 fn write(&self,name:&str){std::fs::write(self.root.path.join(name),name.as_bytes()).unwrap();}
 fn config(&self,decision:Decision,directory:&str)->Config{Config{
  binding:self.binding.clone(),root:self.root.clone(),authority:fm_index::read_scope::ReadBinding::Ordinary,
  directory_cache:self.base.join(directory),new_child:"store-00000000000000000000000000000001".into(),decision,
  limits:Limits{capacity:Capacity::Explicit(512*1024*1024),max_batch_bytes:1024*1024},
  rebuild:RebuildPolicy{max_children:3,max_retained_bytes:512*1024*1024,build_reserve_bytes:64*1024*1024,free_floor_bytes:64*1024*1024},
  exclusions:Default::default(),native_notifications:false,
 }}
 fn start(&self,decision:Decision,directory:&str)->(Runtime,fm_settings::Snapshot){
  let(store,loaded)=fm_settings::Store::open(self.binding.profile.path.clone(),None).unwrap();
  let mut runtime=Runtime::new(store,self.config(decision,directory)).unwrap();
  spin("application start",||runtime.poll_start().unwrap());(runtime,loaded.snapshot)
 }
 fn registry(&self)->serde_json::Value{serde_json::from_slice(&std::fs::read(self.binding.profile.path.join("compact-startup-v1.json")).unwrap()).unwrap()}
 fn db(&self)->PathBuf{self.binding.namespace.path.join("store-00000000000000000000000000000001").join("compact-r6.sqlite")}
}
fn ticket()->Ticket{Ticket{session:44001,lane:Lane::Directory,generation:1}}
fn spin(label:&str,mut done:impl FnMut()->bool){let end=Instant::now()+Duration::from_secs(30);while !done(){assert!(Instant::now()<end,"{label} deadline");thread::sleep(Duration::from_millis(2));}}
fn promoted(runtime:&mut Runtime,id:NavigationId)->PanelLease{
 let mut lease=None;spin("real destination promotion",||{lease=runtime.poll_navigation(&id).unwrap();runtime.poll_cleanup().unwrap();lease.is_some()});let lease=lease.unwrap();runtime.release_projection(&lease).unwrap();lease
}
fn settled_search(runtime:&mut Runtime,request:Search)->Result<PanelLease>{let id=runtime.search(request)?;Ok(promoted(runtime,id))}
fn settled_directory(runtime:&mut Runtime,ticket:Ticket,path:PathBuf,expected:Option<FileId>,cancel:Cancel,reply:SyncSender<DirectoryUpdate>,qg:u64,options:ViewOptions)->Result<Option<PanelLease>>{let id=runtime.open_directory(ticket,path,expected,cancel,reply,qg,options)?;Ok(id.map(|id|promoted(runtime,id)))}
fn update(runtime:&mut Runtime,rx:&Receiver<DirectoryUpdate>,predicate:impl Fn(&DirectoryUpdate)->bool)->DirectoryUpdate{
 let end=Instant::now()+Duration::from_secs(30);
 loop{assert!(Instant::now()<end,"application response deadline");runtime.poll_cleanup().unwrap();match rx.recv_timeout(Duration::from_millis(2)){
  Ok(e)=>{if let DirectoryUpdate::Error{message,..}=&e{panic!("application response error: {message}")}if predicate(&e){return e}},
  Err(mpsc::RecvTimeoutError::Timeout)=>{},Err(e)=>panic!("application response disconnected: {e}"),
 }}
}
fn view(runtime:&mut Runtime,rx:&Receiver<DirectoryUpdate>,predicate:impl Fn(&ViewSummary)->bool)->ViewSummary{
 let DirectoryUpdate::View(v)=update(runtime,rx,|e|matches!(e,DirectoryUpdate::View(v) if predicate(v)))else{unreachable!()};v
}
fn search(runtime:&mut Runtime,f:&Fixture)->Receiver<DirectoryUpdate>{
 let t=runtime.routes.get(&ticket().session).map(|r|Ticket{generation:r.ticket.generation+1,..r.ticket}).unwrap_or_else(ticket);
 let(tx,rx)=mpsc::sync_channel(64);settled_search(runtime,Search{ticket:t,path:f.root.path.clone(),expected:Some(f.root.id),scope:fm_index::Scope::Subtree,
 options:ViewOptions{query:Some(String::new()),..Default::default()},query_generation:17,cancel:Cancel::default(),reply:tx}).unwrap();rx
}
fn send(runtime:&mut Runtime,command:DirectoryCommand)->Result<()>{
 let ticket=command_ticket(&command).expect("test command ticket");
 let identity=runtime.routes.get(&ticket.session).expect("accepted fixture route").identity.clone();
 runtime.send(&PanelLease{identity},command)
}
fn page(runtime:&mut Runtime,rx:&Receiver<DirectoryUpdate>,v:&ViewSummary)->Vec<DirectoryRow>{
 send(runtime,DirectoryCommand::Page{ticket:v.ticket,revision:v.revision,start:0}).unwrap();
 let DirectoryUpdate::Page{rows,..}=update(runtime,rx,|e|matches!(e,DirectoryUpdate::Page{revision,..} if *revision==v.revision))else{unreachable!()};rows
}
fn capture(runtime:&mut Runtime,v:&ViewSummary,selection_revision:u64)->std::result::Result<Vec<LocatedFile>,String>{
 let(tx,rx)=mpsc::sync_channel(1);send(runtime,DirectoryCommand::CaptureSelection{ticket:v.ticket,revision:v.revision,expected_selection_revision:selection_revision,request:91,one:None,reply:tx}).unwrap();
 let DirectoryUpdate::Captured{result,..}=update(runtime,&rx,|_|true)else{panic!("capture result")};result
}
fn close(runtime:&mut Runtime,f:&Fixture){spin("retirement before close",||runtime.poll_cleanup().unwrap());runtime.begin_close().unwrap();spin("application clean close",||runtime.poll_close().unwrap());assert_eq!(f.registry()["active"]["state"]["state"],"Clean");}
fn drain(runtime:&mut Runtime)->usize{
 runtime.begin_drain().unwrap();let mut receipts=0;let end=Instant::now()+Duration::from_secs(30);
 loop{
  while let Some(receipt)=runtime.try_receipt().unwrap(){receipt.1.unwrap();receipts+=1;}
  if let Some(report)=runtime.poll_drain().unwrap(){assert_eq!(report.preference_receipts as usize,receipts);return receipts}
  assert!(Instant::now()<end,"application owner drain deadline");thread::sleep(Duration::from_millis(2));
 }
}
#[test]
fn application_registered_search_selection_memory_directory_clean_and_recover(){
 let f=Fixture::new("vertical");f.write("a.txt");f.write("b.txt");let(mut runtime,mut snapshot)=f.start(Decision::ExplicitRebuild,"directory-1");
 snapshot.revision=19;let preferences=runtime.preferences().unwrap();preferences.try_send(snapshot).unwrap();drop(preferences);
 let rx=search(&mut runtime,&f);let initial=view(&mut runtime,&rx,|v|matches!(v.state,LoadState::Complete)&&v.total==2);
 let rows=page(&mut runtime,&rx,&initial);assert_eq!(rows.iter().map(|r|r.entry.name.as_str()).collect::<Vec<_>>(),["a.txt","b.txt"]);
 send(&mut runtime,DirectoryCommand::Select{ticket:ticket(),revision:initial.revision,selection:SelectionCommand::One{row:rows[1].id,toggle:false},primary:None}).unwrap();
 let selected=view(&mut runtime,&rx,|v|v.selected==1&&v.selection_revision>initial.selection_revision);
 assert!(capture(&mut runtime,&selected,initial.selection_revision).is_err());
 assert_eq!(capture(&mut runtime,&selected,selected.selection_revision).unwrap(),vec![rows[1].entry.file.clone()]);
 let selected_rows=page(&mut runtime,&rx,&selected);assert_eq!(selected_rows.iter().filter(|r|r.selected).map(|r|r.id).collect::<Vec<_>>(),vec![rows[1].id]);
 send(&mut runtime,DirectoryCommand::Details{ticket:ticket(),preview:Ticket{lane:Lane::Preview,..ticket()},row:rows[1].id}).unwrap();
 let DirectoryUpdate::Details{text,..}=update(&mut runtime,&rx,|e|matches!(e,DirectoryUpdate::Details{..}))else{unreachable!()};assert!(text.contains("b.txt"));
 let(tx,memory_rx)=mpsc::sync_channel(1);send(&mut runtime,DirectoryCommand::CaptureMemory{ticket:ticket(),revision:Some(selected.revision),request:92,fractional_ratio:0.25,reply:tx}).unwrap();
 let DirectoryUpdate::MemoryCaptured{result:Ok(memory),..}=update(&mut runtime,&memory_rx,|_|true)else{panic!("memory capture")};assert_eq!(memory.selected,vec![rows[1].entry.file.clone()]);
 send(&mut runtime,DirectoryCommand::Select{ticket:ticket(),revision:selected.revision,selection:SelectionCommand::Clear,primary:None}).unwrap();view(&mut runtime,&rx,|v|v.selected==0);
 send(&mut runtime,DirectoryCommand::RestoreMemory{ticket:ticket(),request:93,memory}).unwrap();
 let DirectoryUpdate::MemoryRestored{result:Ok(restored),..}=update(&mut runtime,&rx,|e|matches!(e,DirectoryUpdate::MemoryRestored{..}))else{panic!("memory restore")};assert_eq!(restored.selected,1);
 let next=Ticket{generation:2,..ticket()};let(tx,directory_rx)=mpsc::sync_channel(64);
 assert!(settled_directory(&mut runtime,next,f.root.path.clone(),Some(f.root.id),Cancel::default(),tx,18,ViewOptions::default()).unwrap().is_some());
 let ordinary=view(&mut runtime,&directory_rx,|v|v.ticket==next&&matches!(v.state,LoadState::Complete));assert_eq!(ordinary.total,2);
 assert_eq!(page(&mut runtime,&directory_rx,&ordinary).len(),2);
 close(&mut runtime,&f);assert_eq!(drain(&mut runtime),1);drop(runtime);
 let(mut recovered,loaded)=f.start(Decision::RecoverOnly,"directory-2");assert_eq!(loaded.revision,19);
 let rx=search(&mut recovered,&f);let v=view(&mut recovered,&rx,|v|matches!(v.state,LoadState::Complete)&&v.total==2);assert_eq!(page(&mut recovered,&rx,&v).len(),2);
 // Recovery follows the real registry route; no claim that the scanner was gated.
 close(&mut recovered,&f);assert_eq!(drain(&mut recovered),0);
}
#[test]
fn application_unsupported_search_preflight_keeps_existing_panel_and_capture(){
 let f=Fixture::new("unsupported");f.write("kept.txt");let(mut runtime,_)=f.start(Decision::ExplicitRebuild,"directory-1");
 let(tx,ordinary_rx)=mpsc::sync_channel(64);
 assert!(settled_directory(&mut runtime,ticket(),f.root.path.clone(),Some(f.root.id),Cancel::default(),tx,16,ViewOptions::default()).unwrap().is_some());
 let ordinary=view(&mut runtime,&ordinary_rx,|v|v.ticket==ticket()&&matches!(v.state,LoadState::Complete));
 let original_rows=page(&mut runtime,&ordinary_rx,&ordinary);assert_eq!(original_rows.len(),1);
 let(tx,_rejected)=mpsc::sync_channel(1);
 let result=settled_search(&mut runtime,Search{ticket:Ticket{generation:2,..ticket()},path:f.root.path.clone(),expected:Some(f.root.id),scope:fm_index::Scope::Global,options:ViewOptions::default(),query_generation:17,cancel:Cancel::default(),reply:tx});
 assert!(matches!(result,Err(Error::Unsupported(QuerySupportError::Global))));
 let preserved=page(&mut runtime,&ordinary_rx,&ordinary);assert_eq!(preserved.iter().map(|r|r.entry.file.clone()).collect::<Vec<_>>(),original_rows.iter().map(|r|r.entry.file.clone()).collect::<Vec<_>>());
 // Same exact root, but Directory rather than the other test's Subtree query.
 let compact_ticket=Ticket{generation:2,..ticket()};let(tx,rx)=mpsc::sync_channel(64);
 settled_search(&mut runtime,Search{ticket:compact_ticket,path:f.root.path.clone(),expected:Some(f.root.id),scope:fm_index::Scope::Directory,options:ViewOptions{query:Some(String::new()),..Default::default()},query_generation:18,cancel:Cancel::default(),reply:tx}).unwrap();
 let v=view(&mut runtime,&rx,|v|v.ticket==compact_ticket&&matches!(v.state,LoadState::Complete)&&v.total==1);
 send(&mut runtime,DirectoryCommand::Select{ticket:compact_ticket,revision:v.revision,selection:SelectionCommand::All,primary:None}).unwrap();let v=view(&mut runtime,&rx,|v|v.selected==1);
 let before=capture(&mut runtime,&v,v.selection_revision).unwrap();
 let mut wrong_id=f.root.id;wrong_id.object^=1;
 for (scope,path,expected,is_global) in [
  (fm_index::Scope::Global,f.root.path.clone(),Some(f.root.id),true),
  (fm_index::Scope::Directory,f.root.path.join("child"),Some(f.root.id),false),
  (fm_index::Scope::Directory,f.root.path.clone(),Some(wrong_id),false),
 ]{
  let(tx,_rejected)=mpsc::sync_channel(1);
  let result=settled_search(&mut runtime,Search{ticket:Ticket{generation:3,..ticket()},path,expected,scope,options:ViewOptions::default(),query_generation:19,cancel:Cancel::default(),reply:tx});
  if is_global{assert!(matches!(result,Err(Error::Unsupported(QuerySupportError::Global))))}
  else{assert!(matches!(result,Err(Error::Unsupported(QuerySupportError::RootMismatch))))}
  assert_eq!(page(&mut runtime,&rx,&v).len(),1);assert_eq!(capture(&mut runtime,&v,v.selection_revision).unwrap(),before);
 }
 close(&mut runtime,&f);drain(&mut runtime);
}

#[cfg(feature="experimental-compact-test-hooks")]
#[test]
fn application_pause_closes_database_without_waiting_for_preference_receipts(){
 use std::os::windows::fs::OpenOptionsExt;
 for which in 0..3{
  let f=Fixture::new(&format!("pause-{which}"));f.write("kept.txt");let(mut runtime,snapshot)=f.start(Decision::ExplicitRebuild,"directory-1");let rx=search(&mut runtime,&f);view(&mut runtime,&rx,|v|matches!(v.state,LoadState::Complete));
  let preferences=runtime.preferences().unwrap();
  let first=snapshot.revision.checked_add(1).expect("preference revision exhausted");
  let expected_revisions:Vec<_>=(0..9).map(|offset|first.checked_add(offset).expect("preference revision exhausted")).collect();
  for &revision in &expected_revisions{
   let mut next=snapshot.clone();next.revision=revision;preferences.try_send(next).unwrap();
   // Observe only real Store success; do not open the file or consume its ACK lane.
   let end=Instant::now()+Duration::from_secs(30);
   loop{
    let observed=runtime.owner.as_ref().unwrap().test_successful_save_revision();
    if observed==revision{break}
    if Instant::now()>=end{
     // Failure diagnostics only: the normal path never consumes an ACK.
     let mut receipts=Vec::new();
     for _ in 0..9{match runtime.try_receipt(){
      Ok(Some((snapshot,result)))=>receipts.push(format!("revision={} result={result:?}",snapshot.revision)),
      Ok(None)=>break,Err(error)=>{receipts.push(format!("receipt read failed: {error:?}"));break},
     }}
     let mut files=Vec::new();
     for name in ["settings.json".to_string(),"settings.bak".to_string(),format!("write-{}.json",std::process::id())]{
      let state=std::fs::read(f.binding.profile.path.join(&name))
       .map_err(|e|format!("read: {e:?}"))
       .and_then(|bytes|serde_json::from_slice::<serde_json::Value>(&bytes).map_err(|e|format!("decode: {e:?}")))
       .and_then(|value|value["revision"].as_u64().ok_or_else(||"decode: missing unsigned revision".to_string()));
      files.push(format!("{name}: {state:?}"));
     }
     panic!("preference write before full-ACK pause deadline: wanted={revision} last_observed={observed:?} receipts={receipts:?} files={files:?}; pause not started");
    }
    thread::sleep(Duration::from_millis(2));
   }
  }
  drop(preferences);
  let path=match which{0=>f.root.path.clone(),1=>f.binding.namespace.path.clone(),_=>f.base.clone()};let(tx,out)=mpsc::sync_channel(1);
  let worker=thread::spawn(move||tx.send(fm_contracts::file_reads().pause(&[path],&Cancel::default())).unwrap());
  let pause=out.recv_timeout(Duration::from_secs(30)).unwrap().unwrap();
  assert_eq!(f.registry()["active"]["state"]["state"],"Dirty");
  let exclusive=std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(f.db()).unwrap();drop(exclusive);
  // ACK arrived while all nine preference receipts were deliberately unread.
  drop(pause);worker.join().unwrap();
  let mut received_revisions=Vec::new();let mut received_results=Vec::new();
  let drain_end=Instant::now()+Duration::from_secs(30);
  loop{
   while let Some((saved,result))=runtime.try_receipt().unwrap(){
    received_results.push(format!("revision={} result={result:?}",saved.revision));
    assert!(result.is_ok(),"preference save failed after pause: {received_results:?}");
    received_revisions.push(saved.revision);
   }
   if received_revisions.len()>=9{break}
   assert!(Instant::now()<drain_end,"drain preference ACKs after pause deadline: expected={expected_revisions:?} received={received_revisions:?} results={received_results:?}");
   thread::sleep(Duration::from_millis(2));
  }
  assert_eq!(received_revisions,expected_revisions,"exact nine preference receipts required: {received_results:?}");
  // Explicitly resubmit a search only after operation release. The same registered
  // runtime owns resume; this never starts a fresh settings owner or adopts Dirty.
  let resume_rx=search(&mut runtime,&f);let v=view(&mut runtime,&resume_rx,|v|matches!(v.state,LoadState::Complete)&&v.total==1);assert_eq!(page(&mut runtime,&resume_rx,&v).len(),1);
  close(&mut runtime,&f);
  runtime.begin_drain().unwrap();let mut report=None;spin("owner drain after consumed receipts",||{report=runtime.poll_drain().unwrap();report.is_some()});assert_eq!(report.unwrap().preference_receipts,9);
 }
}

#[cfg(feature="experimental-compact-test-hooks")]
#[test]
fn application_real_destination_queue_full_preserves_both_old_routes_and_selection(){
 for old_search in [false,true]{
  let f=Fixture::new(if old_search{"full-directory"}else{"full-search"});f.write("keep.txt");
  let(mut runtime,_)=f.start(Decision::ExplicitRebuild,"directory-1");let(tx,rx)=mpsc::sync_channel(64);
  let lease=if old_search{settled_search(&mut runtime,Search{ticket:ticket(),path:f.root.path.clone(),expected:Some(f.root.id),scope:Scope::Subtree,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply:tx}).unwrap()}
  else{settled_directory(&mut runtime,ticket(),f.root.path.clone(),Some(f.root.id),Cancel::default(),tx,1,ViewOptions::default()).unwrap().unwrap()};
  let v=view(&mut runtime,&rx,|v|matches!(v.state,LoadState::Complete)&&v.total==1);
  runtime.send(&lease,DirectoryCommand::Select{ticket:ticket(),revision:v.revision,selection:SelectionCommand::All,primary:None}).unwrap();
  let selected=view(&mut runtime,&rx,|v|v.selected==1);let before=capture(&mut runtime,&selected,selected.selection_revision).unwrap();
  let next=Ticket{generation:2,..ticket()};
  if old_search{
   let hold=runtime.directory.as_ref().unwrap().test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();
   let mut full=false;for _ in 0..4096{if runtime.directory.as_ref().unwrap().test_main_barrier().is_err(){full=true;break}}assert!(full,"real bounded directory queue did not fill");
   let(tx,_)=mpsc::sync_channel(1);assert!(settled_directory(&mut runtime,next,f.root.path.clone(),Some(f.root.id),Cancel::default(),tx,2,ViewOptions::default()).unwrap().is_none());
   assert!(Arc::ptr_eq(&runtime.routes[&ticket().session].identity,&lease.identity));assert!(runtime.retiring.is_empty());drop(hold);
  }else{
   let hold=runtime.actor().unwrap().test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();
   let mut full=false;for _ in 0..4096{if runtime.actor().unwrap().test_dispatch_barrier().is_err(){full=true;break}}assert!(full,"real bounded compact queue did not fill");
   let(tx,_)=mpsc::sync_channel(1);assert!(settled_search(&mut runtime,Search{ticket:next,path:f.root.path.clone(),expected:Some(f.root.id),scope:Scope::Subtree,options:ViewOptions::default(),query_generation:2,cancel:Cancel::default(),reply:tx}).is_err());
   assert!(Arc::ptr_eq(&runtime.routes[&ticket().session].identity,&lease.identity));assert!(runtime.retiring.is_empty());drop(hold);
  }
  // The old backend was never retired: its original mailbox and selection remain usable.
  assert_eq!(page(&mut runtime,&rx,&selected).len(),1);assert_eq!(capture(&mut runtime,&selected,selected.selection_revision).unwrap(),before);
  close(&mut runtime,&f);drain(&mut runtime);
 }
}
#[cfg(feature="experimental-compact-test-hooks")]
#[test]
fn application_pending_retirement_blocks_reverse_then_old_lease_cannot_alias_same_ticket(){
 let f=Fixture::new("retirement");f.write("keep.txt");let(mut runtime,_)=f.start(Decision::ExplicitRebuild,"directory-1");
 let(tx,rx)=mpsc::sync_channel(64);let old=settled_search(&mut runtime,Search{ticket:ticket(),path:f.root.path.clone(),expected:Some(f.root.id),scope:Scope::Subtree,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply:tx}).unwrap();
 let v=view(&mut runtime,&rx,|v|matches!(v.state,LoadState::Complete)&&v.total==1);
 let hold=runtime.actor().unwrap().test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();
 let next=Ticket{generation:2,..ticket()};let(tx,ordinary_rx)=mpsc::sync_channel(64);
 let current=settled_directory(&mut runtime,next,f.root.path.clone(),Some(f.root.id),Cancel::default(),tx,2,ViewOptions::default()).unwrap().unwrap();
 assert!(!runtime.poll_cleanup().unwrap()); // Accepted target, old ACK deliberately cannot yet arrive.
 assert!(runtime.send(&old,DirectoryCommand::Page{ticket:ticket(),revision:v.revision,start:0}).is_err());
 let(tx,_)=mpsc::sync_channel(1);assert!(settled_search(&mut runtime,Search{ticket:Ticket{generation:3,..ticket()},path:f.root.path.clone(),expected:Some(f.root.id),scope:Scope::Subtree,options:ViewOptions::default(),query_generation:3,cancel:Cancel::default(),reply:tx}).is_err());
 assert!(Arc::ptr_eq(&runtime.routes[&next.session].identity,&current.identity));drop(hold);
 spin("retire compact after release",||runtime.poll_cleanup().unwrap());
 let ordinary=view(&mut runtime,&ordinary_rx,|v|v.ticket==next&&matches!(v.state,LoadState::Complete));assert_eq!(page(&mut runtime,&ordinary_rx,&ordinary).len(),1);
 runtime.close_panel(&current).unwrap();spin("retire directory",||runtime.poll_cleanup().unwrap());
 // Reusing an identical full Ticket after a completed close creates a different application capability.
 let(tx,again)=mpsc::sync_channel(64);let fresh=settled_directory(&mut runtime,next,f.root.path.clone(),Some(f.root.id),Cancel::default(),tx,2,ViewOptions::default()).unwrap().unwrap();
 assert!(!Arc::ptr_eq(&fresh.identity,&current.identity));
 assert!(runtime.send(&current,DirectoryCommand::Page{ticket:next,revision:ordinary.revision,start:0}).is_err());assert!(runtime.close_panel(&current).is_err());
 let(tx,stale_capture)=mpsc::sync_channel(1);assert!(runtime.send(&current,DirectoryCommand::CaptureSelection{ticket:next,revision:ordinary.revision,expected_selection_revision:ordinary.selection_revision,request:400,one:None,reply:tx}).is_err());assert!(stale_capture.try_recv().is_err());
 let reopened=view(&mut runtime,&again,|v|matches!(v.state,LoadState::Complete));runtime.send(&fresh,DirectoryCommand::Page{ticket:next,revision:reopened.revision,start:0}).unwrap();
 assert!(matches!(update(&mut runtime,&again,|e|matches!(e,DirectoryUpdate::Page{..})),DirectoryUpdate::Page{rows,..} if rows.len()==1));
 close(&mut runtime,&f);drain(&mut runtime);
}

#[cfg(feature="experimental-compact-test-hooks")]
#[test]
fn application_retirement_deadline_is_explicit_terminal_dirty_not_clean(){
 let f=Fixture::new("retire-timeout");f.write("keep.txt");let(mut runtime,_)=f.start(Decision::ExplicitRebuild,"directory-1");
 let(tx,rx)=mpsc::sync_channel(64);let _old=settled_search(&mut runtime,Search{ticket:ticket(),path:f.root.path.clone(),expected:Some(f.root.id),scope:Scope::Subtree,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply:tx}).unwrap();
 view(&mut runtime,&rx,|v|matches!(v.state,LoadState::Complete));
 let hold=runtime.actor().unwrap().test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();
 let(tx,_)=mpsc::sync_channel(64);let next=Ticket{generation:2,..ticket()};let _new=settled_directory(&mut runtime,next,f.root.path.clone(),Some(f.root.id),Cancel::default(),tx,2,ViewOptions::default()).unwrap().unwrap();
 // Test the deadline branch without lengthening the ordinary functional timeout.
 runtime.retiring.values_mut().find(|r|r.route.ticket.session==next.session).unwrap().deadline=Instant::now();
 assert!(runtime.poll_cleanup().is_err());assert!(runtime.failure.is_some());assert!(runtime.parent.is_cancelled());
 assert!(runtime.routes.values().all(|r|r.cancel.is_cancelled()));assert!(runtime.retiring.values().all(|r|r.route.cancel.is_cancelled()));
 assert!(runtime.begin_close().is_err());assert!(!runtime.clean);assert_eq!(f.registry()["active"]["state"]["state"],"Dirty");
 drop(hold);drop(runtime);
}

#[test]
fn application_navigation_selection_memory_is_typed_unsupported_without_losing_search_route(){
 let f=Fixture::new("nt2-reject");f.write("kept.txt");let(mut runtime,_)=f.start(Decision::ExplicitRebuild,"directory-1");
 let rx=search(&mut runtime,&f);let initial=view(&mut runtime,&rx,|v|matches!(v.state,LoadState::Complete)&&v.total==1);
 send(&mut runtime,DirectoryCommand::Select{ticket:ticket(),revision:initial.revision,selection:SelectionCommand::All,primary:None}).unwrap();
 let selected=view(&mut runtime,&rx,|v|v.selected==1&&v.selection_revision>initial.selection_revision);
 let expected=capture(&mut runtime,&selected,selected.selection_revision).unwrap();
 let identity=runtime.routes.get(&ticket().session).unwrap().identity.clone();
 let(tx,m)=mpsc::sync_channel(1);send(&mut runtime,DirectoryCommand::CaptureMemory{ticket:ticket(),revision:Some(selected.revision),request:774,fractional_ratio:0.0,reply:tx}).unwrap();
 let DirectoryUpdate::MemoryCaptured{result:Ok(memory),..}=update(&mut runtime,&m,|_|true)else{panic!("memory required")};
 assert!(matches!(send(&mut runtime,DirectoryCommand::RestoreSelectionMemory{ticket:ticket(),request:775,memory}),Err(Error::Unsupported(QuerySupportError::UnsupportedOptions(message))) if message=="Navigation selection belongs to a live directory, not search"));
 assert!(Arc::ptr_eq(&identity,&runtime.routes.get(&ticket().session).unwrap().identity));
 assert_eq!(capture(&mut runtime,&selected,selected.selection_revision).unwrap(),expected);
 assert_eq!(page(&mut runtime,&rx,&selected).iter().filter(|r|r.selected).count(),1);
 close(&mut runtime,&f);drain(&mut runtime);
}

#[path="compact_prepared_runtime_tests.rs"]
mod prepared;


#[test]
fn application_scoped_query_unsupported_preserves_route_selection_and_ready_admission(){
 let f=Fixture::new("scoped-query-support");f.write("kept.txt");let(mut runtime,_)=f.start(Decision::ExplicitRebuild,"directory-1");
 let(tx,rx)=mpsc::sync_channel(64);let lease=settled_directory(&mut runtime,ticket(),f.root.path.clone(),Some(f.root.id),Cancel::default(),tx,1,ViewOptions::default()).unwrap().unwrap();
 let initial=view(&mut runtime,&rx,|v|matches!(v.state,LoadState::Complete)&&v.total==1);
 runtime.send(&lease,DirectoryCommand::Select{ticket:ticket(),revision:initial.revision,selection:SelectionCommand::All,primary:None}).unwrap();
 let selected=view(&mut runtime,&rx,|v|v.selected==1);let before=capture(&mut runtime,&selected,selected.selection_revision).unwrap();assert_eq!(before.len(),1);
 let original_identity=runtime.routes[&ticket().session].identity.clone();
 for query in ["(",".*"]{
  let options=ViewOptions{query:Some(query.into()),query_regex:true,..Default::default()};let(tx,_rx)=mpsc::sync_channel(1);
  let result=runtime.open_directory(Ticket{generation:2,..ticket()},f.root.path.clone(),Some(f.root.id),Cancel::default(),tx,2,options.clone());
  assert!(matches!(result,Err(Error::Unsupported(QuerySupportError::UnsupportedOptions(ref e))) if e=="Unsupported scoped directory query semantics: regex"));
  assert!(runtime.navigations.is_empty());assert!(runtime.retiring.is_empty());assert!(Arc::ptr_eq(&original_identity,&runtime.routes[&ticket().session].identity));
  assert!(matches!(runtime.send(&lease,DirectoryCommand::Options{ticket:ticket(),query_generation:2,options}),Err(Error::Unsupported(QuerySupportError::UnsupportedOptions(_)))));
  assert_eq!(capture(&mut runtime,&selected,selected.selection_revision).unwrap(),before);
  let rows=page(&mut runtime,&rx,&selected);assert_eq!(rows.len(),1);assert_eq!(rows[0].entry.file,before[0]);
 }
 // A dormant flag is not a regex request; ordinary navigation remains usable.
 let(tx,rx2)=mpsc::sync_channel(64);let next=settled_directory(&mut runtime,Ticket{generation:2,..ticket()},f.root.path.clone(),Some(f.root.id),Cancel::default(),tx,2,ViewOptions{query_regex:true,..Default::default()}).unwrap().unwrap();
 assert_eq!(next.ticket().generation,2);let v=view(&mut runtime,&rx2,|v|matches!(v.state,LoadState::Complete)&&v.total==1);assert_eq!(v.ticket,next.ticket());
 close(&mut runtime,&f);drain(&mut runtime);
}
