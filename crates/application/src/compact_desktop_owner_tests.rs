//! Real Store/Runtime/registered-directory tests. A private claim per fixture
//! avoids resetting the production process-global singleton. No fake runtime.
use super::*;
use compact_runtime::{Capacity,Limits,Decision,RebuildPolicy};
use std::time::Instant;
struct Fixture{base:PathBuf,root:LocatedFile,binding:fm_settings::compact_registry::Binding}
impl Fixture{
 fn new(label:&str)->Self{
  static NEXT_FIXTURE:AtomicU64=AtomicU64::new(1);
  let parent=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("explicit owned fixture root"));
  let base=parent.join(format!("s7-supervisor-{label}-{}-{}",std::process::id(),NEXT_FIXTURE.fetch_add(1,Ordering::Relaxed)));
  assert!(!base.exists());std::fs::create_dir(&base).unwrap();for n in ["source","profile","registry","directory"]{std::fs::create_dir(base.join(n)).unwrap();}
  std::fs::write(base.join("source/kept.txt"),b"kept").unwrap();
  Self{root:fm_platform_windows::locate(&base.join("source")).unwrap(),binding:fm_settings::compact_registry::Binding{profile:fm_platform_windows::locate(&base.join("profile")).unwrap(),namespace:fm_platform_windows::locate(&base.join("registry")).unwrap()},base}
 }
 fn config(&self)->Config{Config{binding:self.binding.clone(),root:self.root.clone(),authority:fm_index::read_scope::ReadBinding::Ordinary,directory_cache:self.base.join("directory"),new_child:"store-00000000000000000000000000000001".into(),decision:Decision::ExplicitRebuild,limits:Limits{capacity:Capacity::Explicit(512*1024*1024),max_batch_bytes:1024*1024},rebuild:RebuildPolicy{max_children:3,max_retained_bytes:512*1024*1024,build_reserve_bytes:64*1024*1024,free_floor_bytes:64*1024*1024},exclusions:Default::default(),native_notifications:false}}
 fn store(&self)->(Store,Snapshot){let(s,l)=Store::open(self.binding.profile.path.clone(),None).unwrap();(s,l.snapshot)}
 fn start(&self)->(Handle,PreferencePort,Snapshot){let(store,snapshot)=self.store();let(h,p)=start_with_claim(store,Some(self.config()),&AtomicBool::new(false)).unwrap();wait_status(&h,|s|matches!(s,Status::Ready));(h,p,snapshot)}
 fn db(&self)->PathBuf{self.binding.namespace.path.join("store-00000000000000000000000000000001/compact-r6.sqlite")}

}
#[track_caller]
fn spin(mut f:impl FnMut()->bool){let end=Instant::now()+Duration::from_secs(45);while !f(){assert!(Instant::now()<end,"supervisor fixture deadline; {}",diagnostic_snapshot());thread::sleep(Duration::from_millis(2));}}
#[track_caller]
fn wait<T>(mut p:Pending<T>)->T{let mut result=None;spin(||{result=p.poll().unwrap();result.is_some()});result.unwrap()}
#[track_caller]
fn wait_status(h:&Handle,p:impl Fn(&Status)->bool){spin(||{let s=h.status();diagnostic_owner(&s);if let Status::Failed(e)=&s{panic!("supervisor failed: {e}")}p(&s)});}
fn t(session:u64,generation:u64)->Ticket{Ticket{session,lane:Lane::Directory,generation}}
fn search(h:&Handle,f:&Fixture,ticket:Ticket)->(Panel,Receiver<DirectoryUpdate>,ViewSummary){
 let(tx,rx)=mpsc::sync_channel(64);let panel=wait(h.search(Search{ticket,path:f.root.path.clone(),expected:Some(f.root.id),scope:fm_index::Scope::Subtree,options:ViewOptions{query:Some(String::new()),..Default::default()},query_generation:7,cancel:Cancel::default(),reply:tx}).unwrap());
 let mut view=None;spin(||{while let Ok(e)=rx.try_recv(){match e{DirectoryUpdate::View(v)if matches!(v.state,LoadState::Complete)&&v.total==1=>{view=Some(v);return true},DirectoryUpdate::Error{message,..}=>panic!("{message}"),_=>{}}}false});(panel,rx,view.unwrap())
}
fn close(h:&Handle){wait(h.begin_close().unwrap());wait_status(h,|s|matches!(s,Status::Clean));}
fn drained(h:&Handle,p:&PreferencePort)->DrainReport{wait(h.begin_drain().unwrap());let mut report=None;spin(||{while let Ok((_s,r))=p.try_recv(){r.unwrap();}match h.status(){Status::Drained(r)=>{report=Some(r);true},Status::Failed(e)=>panic!("{e}"),_=>false}});report.unwrap()}
#[test]
fn preflight_returns_original_store_and_process_claim_is_once_only(){
 let f=Fixture::new("preflight");let(store,mut snapshot)=f.store();let claim=AtomicBool::new(false);
 let rejected=match start_with_claim(store,None,&claim){Err(e)=>e,Ok(_)=>panic!("missing config accepted")};assert!(!claim.load(Ordering::Acquire));let mut store=rejected.store;snapshot.revision+=1;store.save(&snapshot).unwrap();
 let mut config=f.config();config.limits.max_batch_bytes=0;let rejected=match start_with_claim(store,Some(config),&claim){Err(e)=>e,Ok(_)=>panic!("invalid config accepted")};assert!(!claim.load(Ordering::Acquire));
 let(h,p)=start_with_claim(rejected.store,Some(f.config()),&claim).unwrap();wait_status(&h,|s|matches!(s,Status::Ready));close(&h);drained(&h,&p);assert!(claim.load(Ordering::Acquire));
 let other=Fixture::new("duplicate");let(store,_)=other.store();let rejected=match start_with_claim(store,Some(other.config()),&claim){Err(e)=>e,Ok(_)=>panic!("second process owner")};assert!(matches!(rejected.error,Error::Invalid(_)));drop(rejected.store);
}
#[test]
#[cfg(feature="experimental-compact-test-hooks")]
fn clones_share_real_routes_and_full_ui_receipts_do_not_block_clean_or_fake_delivery(){
 let f=Fixture::new("receipts");let(h,port,snapshot)=f.start();let another=h.clone();assert_eq!(h.instance_id(),another.instance_id());let(panel,rx,v)=search(&h,&f,t(1,1));
 wait(another.send(&panel,DirectoryCommand::Page{ticket:v.ticket,revision:v.revision,start:0}).unwrap());let mut rows=None;spin(||{while let Ok(e)=rx.try_recv(){if let DirectoryUpdate::Page{rows:r,..}=e{rows=Some(r);return true}}false});assert_eq!(rows.unwrap().len(),1);
 let preferences=h.preferences().unwrap().unwrap();let lingering=preferences.clone();let mut expected=Vec::new();
 // Preserve original eight-entry Owner input/receipt behavior. No UI consumes
 // any ACK; the real Owner hook observes only successful Store returns,
 // without opening settings.json and interfering with atomic replacement.
 for offset in 1..=9{let mut next=snapshot.clone();next.revision+=offset;let revision=next.revision;preferences.try_send(next).unwrap();spin(||h.test_successful_save_revision()==revision);expected.push(revision);}
 assert_eq!(h.shared.delivered.load(Ordering::Acquire),0);
 close(&another);assert_eq!(h.shared.delivered.load(Ordering::Acquire),0);wait(h.begin_drain().unwrap());drop(preferences);
 let mut got=Vec::new();for _ in 0..9{let(saved,result)=port.recv_timeout(Duration::from_secs(30)).unwrap();result.unwrap();got.push(saved.revision);}assert_eq!(got,expected);
 thread::sleep(Duration::from_millis(100));assert!(matches!(h.status(),Status::Draining),"UI delivery is not producer disconnection");drop(lingering);
 wait_status(&h,|s|matches!(s,Status::Drained(_)));let Status::Drained(report)=h.status()else{unreachable!()};assert_eq!(report.preference_receipts,9);assert_eq!(report.save_errors,0);
}
#[test]
fn full_main_lane_cannot_starve_priority_close_or_lose_accepted_completion(){
 let f=Fixture::new("priority");let(h,port,_)=f.start();let(panel,_rx,v)=search(&h,&f,t(2,1));
 let gate=Arc::new(TestGate{entered:AtomicBool::new(false),release:AtomicBool::new(false)});*h.shared.hold.lock().unwrap()=Some(gate.clone());let hold=TestHold{gate:gate.clone(),wake:h.wake.clone()};h.wake.unpark();spin(||gate.entered.load(Ordering::Acquire));
 let mut requests=Vec::new();for _ in 0..MAIN{requests.push(h.send(&panel,DirectoryCommand::Page{ticket:v.ticket,revision:v.revision,start:0}).unwrap());}
 assert!(matches!(h.send(&panel,DirectoryCommand::Page{ticket:v.ticket,revision:v.revision,start:0}),Err(Error::Full)));
 let close_request=h.begin_close().unwrap();drop(hold);wait(close_request);
 for mut request in requests{let mut done=false;spin(||match request.poll(){Err(Error::Closing)=>{done=true;true},Ok(None)=>false,_=>panic!("accepted queue request must be explicitly closed")});assert!(done);}
 wait_status(&h,|s|matches!(s,Status::Clean));drained(&h,&port);
}
#[test]
#[cfg(feature="experimental-compact-test-hooks")]
fn ui_full_still_allows_real_source_cache_and_ancestor_pause_to_release_database(){
 use std::os::windows::fs::OpenOptionsExt;
 for which in 0..3{
  let f=Fixture::new(&format!("pause-{which}"));let(h,port,mut snapshot)=f.start();let(_panel,_rx,_v)=search(&h,&f,t(3,1));
  snapshot.revision+=1;let preferences=h.preferences().unwrap().unwrap();preferences.try_send(snapshot.clone()).unwrap();spin(||h.test_successful_save_revision()==snapshot.revision);assert_eq!(h.shared.delivered.load(Ordering::Acquire),0);
  let path=match which{0=>f.root.path.clone(),1=>f.binding.namespace.path.clone(),_=>f.base.clone()};let(tx,rx)=mpsc::sync_channel(1);let worker=thread::spawn(move||{let _=tx.send(file_reads().pause(&[path],&Cancel::default()));});
  let pause=rx.recv_timeout(Duration::from_secs(30)).unwrap().unwrap();let exclusive=std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(f.db()).unwrap();drop(exclusive);assert_eq!(h.shared.delivered.load(Ordering::Acquire),0);drop(pause);worker.join().unwrap();
  let(saved,result)=port.recv_timeout(Duration::from_secs(30)).unwrap();assert_eq!(saved.revision,snapshot.revision);result.unwrap();drop(preferences);
  // Resume uses the same live supervisor, not cold Dirty adoption or a new Owner.
  let(_panel,_rx,_v)=search(&h,&f,t(3,2));close(&h);drained(&h,&port);
 }
}
#[test]
fn original_store_error_receipt_is_unchanged_and_ui_loss_is_never_graceful(){
 let f=Fixture::new("error");let(mut store,mut bad)=f.store();bad.schema=u16::MAX;bad.revision+=1;let expected=store.save_snapshot_receipt(&bad).unwrap_err();
 let(h,port)=start_with_claim(store,Some(f.config()),&AtomicBool::new(false)).unwrap();wait_status(&h,|s|matches!(s,Status::Ready));let preferences=h.preferences().unwrap().unwrap();preferences.try_send(bad.clone()).unwrap();
 let(saved,result)=port.recv_timeout(Duration::from_secs(30)).unwrap();assert_eq!(saved.schema,bad.schema);assert_eq!(saved.revision,bad.revision);assert_eq!(result.unwrap_err(),expected);
 // UI receiver disappears before native Close/Owner drain: never invent success.
 drop(port);drop(preferences);spin(||matches!(h.status(),Status::Failed(Error::UiReceiptLost)));assert!(!matches!(h.status(),Status::Drained(_)));
}
#[test]
fn native_failure_after_transfer_is_terminal_and_cannot_claim_another_owner(){
 let f=Fixture::new("native-failure");let(store,_)=f.store();let claim=AtomicBool::new(false);let mut config=f.config();config.root.id.object^=1;
 assert!(validate_config(&Some(f.config())).is_ok());let(h,_port)=start_with_claim(store,Some(config),&claim).unwrap();spin(||matches!(h.status(),Status::Failed(_)));assert!(claim.load(Ordering::Acquire));assert!(h.preferences().is_err());
}

#[test]
#[cfg(feature="experimental-compact-test-hooks")]
fn shutdown_deadline_after_clean_preserves_clean_for_ui_or_producer_drain_stalls(){
 use std::os::windows::fs::OpenOptionsExt;
 for hold_ui in [true,false]{
  let f=Fixture::new(if hold_ui{"deadline-ui"}else{"deadline-producer"});let(h,port,mut snapshot)=f.start();let(_panel,_rx,_v)=search(&h,&f,t(10,1));
  snapshot.revision+=1;let preferences=h.preferences().unwrap().unwrap();preferences.try_send(snapshot.clone()).unwrap();spin(||h.test_successful_save_revision()==snapshot.revision);
  close(&h);
  let registry=||{let v:serde_json::Value=serde_json::from_slice(&std::fs::read(f.binding.profile.path.join("compact-startup-v1.json")).unwrap()).unwrap();v["active"]["state"]["state"].clone()};
  // Registry read is once after confirmed native Clean, never settings-file
  // polling during atomic preference replacement.
  assert_eq!(registry(),"Clean");
  let owner_lock=f.binding.profile.path.join("owner.lock");
  assert!(std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(&owner_lock).is_err(),"same real settings Store owns its profile before timeout");
  if !hold_ui{let(saved,result)=port.recv_timeout(Duration::from_secs(30)).unwrap();assert_eq!(saved.revision,snapshot.revision);result.unwrap();}
  let deadline=Instant::now()+Duration::from_millis(150);let _intent=h.begin_close_until(deadline).unwrap();
  let _later=h.begin_close_until(deadline+Duration::from_secs(30)).unwrap();let _legacy=h.begin_close().unwrap();let _drain=h.begin_drain().unwrap();
  let retained=if hold_ui{drop(preferences);None}else{Some(preferences)};
  spin(||matches!(h.status(),Status::Failed(Error::ShutdownDeadline{native_closed:true})));
  assert_eq!(*h.shared.shutdown_deadline.lock().unwrap(),Some(deadline));assert_eq!(registry(),"Clean");assert!(!matches!(h.status(),Status::Drained(_)));
  assert_eq!(h.shared.delivered.load(Ordering::Acquire),if hold_ui{0}else{1});
  // Keep both the unique UI port and (in the producer case) the sender alive.
  // Actual profile ownership must release because deadline caused emergency
  // teardown, not because the test disconnected either external endpoint.
  spin(||match std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(&owner_lock){Ok(file)=>{drop(file);true},Err(_)=>false});
  assert!(matches!(h.status(),Status::Failed(Error::ShutdownDeadline{native_closed:true})));assert_eq!(registry(),"Clean");
  h.emergency_cancel();assert!(matches!(h.status(),Status::Failed(Error::ShutdownDeadline{native_closed:true})));
  drop(retained);drop(port);
 }
}
#[test]
fn shutdown_deadline_expired_before_native_close_reports_unconfirmed_close(){
 use std::os::windows::fs::OpenOptionsExt;
 let f=Fixture::new("deadline-before-close");let(h,_port,_snapshot)=f.start();let(_panel,_rx,_v)=search(&h,&f,t(11,1));
 assert!(std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(f.db()).is_err(),"real DB owned before close");
 let gate=Arc::new(TestGate{entered:AtomicBool::new(false),release:AtomicBool::new(false)});*h.shared.hold.lock().unwrap()=Some(gate.clone());let hold=TestHold{gate:gate.clone(),wake:h.wake.clone()};h.wake.unpark();spin(||gate.entered.load(Ordering::Acquire));
 // A full control queue must not install a rejected deadline.
 let mut accepted=Vec::new();for _ in 0..CONTROL{accepted.push(h.begin_close().unwrap());}
 assert!(matches!(h.begin_close_until(Instant::now()),Err(Error::Full)));assert!(h.shared.shutdown_deadline.lock().unwrap().is_none());
 // Release the gate and execute every real accepted Close; a separate fixture
 // below supplies the deterministic pre-close expiry checkpoint. No private
 // queue is cleared, and no native completion is fabricated.
 drop(hold);for pending in accepted{wait(pending);}wait_status(&h,|s|matches!(s,Status::Clean));drained(&h,&_port);
 let f=Fixture::new("deadline-expired");let(h,_port,_snapshot)=f.start();let(_panel,_rx,_v)=search(&h,&f,t(12,1));
 assert!(std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(f.db()).is_err());
 let gate=Arc::new(TestGate{entered:AtomicBool::new(false),release:AtomicBool::new(false)});*h.shared.hold.lock().unwrap()=Some(gate.clone());let hold=TestHold{gate:gate.clone(),wake:h.wake.clone()};h.wake.unpark();spin(||gate.entered.load(Ordering::Acquire));
 let mut queued=h.send(&_panel,DirectoryCommand::Page{ticket:_v.ticket,revision:_v.revision,start:0}).unwrap();
 let mut intent=h.begin_close_until(Instant::now()).unwrap();let mut another=h.begin_drain().unwrap();drop(hold);
 spin(||matches!(h.status(),Status::Failed(Error::ShutdownDeadline{native_closed:false})));
 // Typed completions are available from already admitted queues before native
 // Drop finishes; new control calls cannot replenish an abandoned queue.
 for request in [&mut queued,&mut intent,&mut another]{spin(||match request.poll(){Ok(None)=>false,Err(Error::ShutdownDeadline{native_closed:false})=>true,_=>panic!("accepted completion must reach deadline terminal")});}
 assert!(matches!(h.begin_close(),Err(Error::ShutdownDeadline{native_closed:false})));
 assert!(matches!(h.begin_drain(),Err(Error::ShutdownDeadline{native_closed:false})));
 assert!(!matches!(h.status(),Status::Clean|Status::Drained(_)));
 // Separately observe real native DB release. Merely seeing Failed above did
 // not prove it, and no extra emergency_cancel or dropped UI port causes it.
 spin(||match std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(f.db()){Ok(file)=>{drop(file);true},Err(_)=>false});
 let owner_lock=f.binding.profile.path.join("owner.lock");
 spin(||match std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(&owner_lock){Ok(file)=>{drop(file);true},Err(_)=>false});
 assert!(matches!(h.status(),Status::Failed(Error::ShutdownDeadline{native_closed:false})));
 h.emergency_cancel();assert!(matches!(h.status(),Status::Failed(Error::ShutdownDeadline{native_closed:false})));
 // These are bounded fixture observations, not a hard native teardown deadline
 // or a promise that arbitrary blocked OS I/O can always be interrupted.
}

fn pane_intent(f:&Fixture,ticket:Ticket)->crate::compact_pane::Intent{crate::compact_pane::Intent{ticket,path:f.root.path.clone(),expected:Some(f.root.id),scope:Some(fm_index::Scope::Subtree),options:ViewOptions{query:Some(String::new()),..Default::default()},query_generation:ticket.generation}}
#[track_caller]
fn pane_view(p:&mut crate::compact_pane::Pane,selected:usize)->ViewSummary{let mut view=None;spin(||{for event in diagnostic_poll(p){match event{crate::compact_pane::Event::Update(DirectoryUpdate::View(v))if matches!(v.state,LoadState::Complete)&&v.selected==selected=>view=Some(v),crate::compact_pane::Event::Refused(e)|crate::compact_pane::Event::CommandRefused(e)=>panic!("{e}"),_=>{}}}view.is_some()});view.unwrap()}
#[test]
fn desktop_panes_commit_only_real_admission_and_isolate_two_mailboxes(){
 use crate::compact_pane::{Pane,Event};
 let _diagnostic=PaneDiagnosticGuard::begin();diagnostic_stage("startup");
 let f=Fixture::new("pane-commit");let(h,port,_)=f.start();let mut left=Pane::new(h.clone());let mut right=Pane::new(h.clone());assert_eq!(left.instance_id(),right.instance_id());
 diagnostic_stage("enqueue two navigations");
 left.navigate(pane_intent(&f,t(701,1))).unwrap();right.navigate(pane_intent(&f,t(702,1))).unwrap();assert!(left.current().is_none());assert!(right.current().is_none());
 diagnostic_stage("left first View");let first=pane_view(&mut left,0);diagnostic_stage("right first View");let other=pane_view(&mut right,0);assert_ne!(first.ticket.session,other.ticket.session);
 diagnostic_stage("left Select/View");
 left.send(DirectoryCommand::Select{ticket:first.ticket,revision:first.revision,selection:SelectionCommand::All,primary:None}).unwrap();let selected=pane_view(&mut left,1);
 diagnostic_stage("unsupported navigation refusal");
 let before=left.current().unwrap().clone();let mut unsupported=pane_intent(&f,t(701,2));unsupported.scope=Some(fm_index::Scope::Global);left.navigate(unsupported).unwrap();
 assert_eq!(left.current().unwrap().ticket,before.ticket);let mut refused=false;spin(||{for e in diagnostic_poll(&mut left){if let Event::Refused(Error::Runtime(compact_runtime::Error::Unsupported(_)))=e{refused=true}}refused});assert_eq!(left.current().unwrap().ticket,before.ticket);assert_eq!(left.current().unwrap().options,before.options);
 diagnostic_stage("left CaptureSelection");
 let(tx,rx)=mpsc::sync_channel(1);left.send(DirectoryCommand::CaptureSelection{ticket:selected.ticket,revision:selected.revision,expected_selection_revision:selected.selection_revision,request:901,one:None,reply:tx}).unwrap();let mut captured=None;spin(||{diagnostic_poll(&mut left);if let Ok(e)=rx.try_recv(){captured=Some(e);true}else{false}});assert!(matches!(captured.unwrap(),DirectoryUpdate::Captured{result:Ok(files),..} if files==vec![fm_platform_windows::locate(&f.root.path.join("kept.txt")).unwrap()]));
 diagnostic_stage("right updated View after left Select");
 let mut right_view=None;spin(||{for e in diagnostic_poll(&mut right){match e{Event::Update(DirectoryUpdate::View(v))if v.ticket==other.ticket&&v.query_generation==other.query_generation&&v.revision>other.revision&&matches!(v.state,LoadState::Complete)=>{assert_eq!(v.selected,0);assert_eq!(v.total,1);assert_eq!(v.rows,1);right_view=Some(v)},Event::Refused(e)|Event::CommandRefused(e)=>panic!("{e}"),_=>{}}}right_view.is_some()});let right_after_select=right_view.unwrap();
 diagnostic_stage("right Page after left Select");diagnostic_request(other.ticket,right_after_select.revision);
 right.send(DirectoryCommand::Page{ticket:other.ticket,revision:right_after_select.revision,start:0}).unwrap();let mut page=false;spin(||{for e in diagnostic_poll(&mut right){if let Event::Update(DirectoryUpdate::Page{ticket,revision,query_generation,start,rows})=e{assert_eq!(ticket,other.ticket);assert_eq!(revision,right_after_select.revision);assert_eq!(query_generation,right_after_select.query_generation);assert_eq!(start,0);assert_eq!(rows.len(),1);assert!(!rows[0].selected);page=true}}page});
 // Options commit belongs to this exact admitted lease, never optimistic UI state.
 diagnostic_stage("Options gate");
 let old_options=left.current().unwrap().options.clone();let mut next_options=old_options.clone();next_options.query=Some("kept".into());
 let qg=left.current().unwrap().query_generation+1;
 let gate=Arc::new(TestGate{entered:AtomicBool::new(false),release:AtomicBool::new(false)});*h.shared.hold.lock().unwrap()=Some(gate.clone());let hold=TestHold{gate:gate.clone(),wake:h.wake.clone()};h.wake.unpark();spin(||gate.entered.load(Ordering::Acquire));
 left.send(DirectoryCommand::Options{ticket:selected.ticket,query_generation:qg,options:next_options.clone()}).unwrap();assert_eq!(left.current().unwrap().options,old_options);
 let mut conflicting=next_options.clone();conflicting.query=Some("different second query".into());
 assert!(matches!(left.send(DirectoryCommand::Options{ticket:selected.ticket,query_generation:qg,options:conflicting}),Err(Error::Invalid(_))));
 assert_eq!(left.current().unwrap().options,old_options);drop(hold);
 diagnostic_stage("Options commit and View");
 let mut options_commit=false;let mut options_view=None;spin(||{for e in diagnostic_poll(&mut left){match e{Event::OptionsCommitted(i)=>{assert_eq!(i.query_generation,qg);options_commit=true},Event::Update(DirectoryUpdate::View(v))if v.query_generation==qg&&matches!(v.state,LoadState::Complete)=>options_view=Some(v),Event::CommandRefused(e)=>panic!("{e}"),_=>{}}}options_commit&&options_view.is_some()});
 let current_view=options_view.unwrap();assert_eq!(left.current().unwrap().options,next_options);
 assert!(left.send(DirectoryCommand::Options{ticket:current_view.ticket,query_generation:qg,options:ViewOptions::default()}).is_err());assert_eq!(left.current().unwrap().options,next_options);
 let(expanded,_)=mpsc::sync_channel(1);assert!(matches!(left.send(DirectoryCommand::ExpandObserved{ticket:current_view.ticket,row:RowId(1),how:Expansion::All,cancel:Cancel::default(),reply:expanded}),Err(Error::Runtime(compact_runtime::Error::Unsupported(_)))));
 // Thirty-two real reply requests retain credit after supervisor Ok. Each caller
 // mailbox is Full; neither another pane nor source retirement waits on them.
 let gate=Arc::new(TestGate{entered:AtomicBool::new(false),release:AtomicBool::new(false)});*h.shared.hold.lock().unwrap()=Some(gate.clone());let hold=TestHold{gate:gate.clone(),wake:h.wake.clone()};h.wake.unpark();spin(||gate.entered.load(Ordering::Acquire));
 diagnostic_stage("enqueue 32 CaptureMemory");
 let mut receivers=Vec::new();for i in 0..32u64{let(tx,rx)=mpsc::sync_channel(1);tx.try_send(DirectoryUpdate::MemoryCaptured{ticket:current_view.ticket,revision:current_view.revision,request:10000+i,result:Err("owned full mailbox marker".into())}).unwrap();left.send(DirectoryCommand::CaptureMemory{ticket:current_view.ticket,revision:Some(current_view.revision),request:11000+i,fractional_ratio:0.,reply:tx}).unwrap();receivers.push(Some(rx));}
 assert!(matches!(left.send(DirectoryCommand::Page{ticket:current_view.ticket,revision:current_view.revision,start:0}),Err(Error::Full)));drop(hold);
 diagnostic_stage("32 completion terminals");
 spin(||{diagnostic_poll(&mut left);left.test_completion_state()==(32,0,32)});
 diagnostic_stage("right updated View after left Options");
 let mut right_view=None;spin(||{for e in diagnostic_poll(&mut right){match e{Event::Update(DirectoryUpdate::View(v))if v.ticket==other.ticket&&v.query_generation==other.query_generation&&v.revision>right_after_select.revision&&matches!(v.state,LoadState::Complete)=>{assert_eq!(v.selected,0);assert_eq!(v.total,1);assert_eq!(v.rows,1);right_view=Some(v)},Event::Refused(e)|Event::CommandRefused(e)=>panic!("{e}"),_=>{}}}right_view.is_some()});let right_after_options=right_view.unwrap();
 diagnostic_stage("right Page after left Options");diagnostic_request(other.ticket,right_after_options.revision);
 right.send(DirectoryCommand::Page{ticket:other.ticket,revision:right_after_options.revision,start:0}).unwrap();let mut right_progress=false;spin(||{for e in diagnostic_poll(&mut right){if let Event::Update(DirectoryUpdate::Page{ticket,revision,query_generation,start,rows})=e{assert_eq!(ticket,other.ticket);assert_eq!(revision,right_after_options.revision);assert_eq!(query_generation,right_after_options.query_generation);assert_eq!(start,0);assert_eq!(rows.len(),1);assert!(!rows[0].selected);right_progress=true}}right_progress});
 diagnostic_stage("replacement navigation");
 left.navigate(pane_intent(&f,t(701,3))).unwrap();let mut committed=false;spin(||{for e in diagnostic_poll(&mut left){match e{Event::Committed(i)=>{assert_eq!(i.ticket,t(701,3));committed=true},Event::Update(DirectoryUpdate::View(v))if committed=>assert_eq!(v.ticket,t(701,3)),Event::Refused(e)=>panic!("{e}"),_=>{}}}committed});
 diagnostic_stage("pane close with full replies");
 left.begin_close();right.begin_close();spin(||{diagnostic_poll(&mut left);diagnostic_poll(&mut right);right.is_closed()});assert!(!left.is_closed());assert_eq!(left.test_completion_state().0,32);
 diagnostic_stage("deliver retained terminal replies");
 for (i,rx) in receivers.iter_mut().enumerate(){if i%2==0{let rx=rx.take().unwrap();assert!(matches!(rx.recv_timeout(Duration::from_secs(5)).unwrap(),DirectoryUpdate::MemoryCaptured{request,..}if request==10000+i as u64));let mut result=None;spin(||{diagnostic_poll(&mut left);match rx.try_recv(){Ok(e)=>{result=Some(e);true},Err(mpsc::TryRecvError::Empty)=>false,Err(e)=>panic!("{e}")}});assert!(matches!(result.unwrap(),DirectoryUpdate::MemoryCaptured{request,result:Ok(_),..}if request==11000+i as u64));assert!(rx.try_recv().is_err());}else{drop(rx.take());}}
 diagnostic_stage("left Closed then owner Clean/drain");
 spin(||{diagnostic_poll(&mut left);left.is_closed()});assert_eq!(left.test_completion_state().0,0);close(&h);drained(&h,&port);
}
#[test]
fn desktop_pane_full_preserves_projection_and_async_restore_refusal_has_terminal(){
 use crate::compact_pane::{Pane,Event};
 let f=Fixture::new("pane-full");let(h,port,_)=f.start();let mut pane=Pane::new(h.clone());pane.navigate(pane_intent(&f,t(703,1))).unwrap();let v=pane_view(&mut pane,0);
 let gate=Arc::new(TestGate{entered:AtomicBool::new(false),release:AtomicBool::new(false)});*h.shared.hold.lock().unwrap()=Some(gate.clone());let hold=TestHold{gate:gate.clone(),wake:h.wake.clone()};h.wake.unpark();spin(||gate.entered.load(Ordering::Acquire));
 // Bounded real supervisor queue, not a fake sender. No accepted navigation occurs.
 let mut fills=Vec::new();let before=pane.current().unwrap().clone();
 for _ in 0..MAIN{let(tx,_rx)=mpsc::sync_channel(1);fills.push(h.search(Search{ticket:t(800,1),path:f.root.path.clone(),expected:Some(f.root.id),scope:fm_index::Scope::Global,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply:tx}).unwrap());}
 assert!(matches!(pane.navigate(pane_intent(&f,t(703,2))),Err(Error::Full)));assert_eq!(pane.current().unwrap().ticket,before.ticket);assert_eq!(pane.current().unwrap().options,before.options);drop(hold);
 for mut p in fills{let mut done=false;spin(||match p.poll(){Err(Error::Runtime(compact_runtime::Error::Unsupported(_)))=>{done=true;true},Ok(None)=>false,other=>panic!("expected actual unsupported result, not accepted route: {}",other.is_ok())});assert!(done)}
 let memory=ViewMemory{schema:VIEW_MEMORY_SCHEMA,root:f.root.clone(),options:ViewOptions::default(),query_scope:None,selected:vec![],expanded:vec![],parents:vec![],primary:None,anchor:None,anchor_index:0,fractional_ratio:0.,state:LoadState::Complete};
 pane.send(DirectoryCommand::RestoreSelectionMemory{ticket:v.ticket,request:902,memory}).unwrap();let mut terminal=false;spin(||{for e in pane.poll(){if let Event::Completion{update:DirectoryUpdate::MemoryRestored{ticket,request:902,result:Err(message)},..}=e{assert_eq!(ticket,v.ticket);assert!(message.contains("Navigation selection belongs to a live directory, not search"));terminal=true}}terminal});assert_eq!(pane.current().unwrap().ticket,before.ticket);
 // Same mailbox/request: first is rejected by the actual Runtime search
 // contract, second is admitted and completed by the actual compact backend.
 // Obtain a real valid memory instead of inventing a compatible snapshot.
 let(tx,rx)=mpsc::sync_channel(1);pane.send(DirectoryCommand::CaptureMemory{ticket:v.ticket,revision:Some(v.revision),request:903,fractional_ratio:0.,reply:tx}).unwrap();
 let mut saved=None;spin(||{pane.poll();match rx.try_recv(){Ok(DirectoryUpdate::MemoryCaptured{result:Ok(memory),..})=>{saved=Some(memory);true},Ok(_)=>panic!("real capture must succeed"),Err(mpsc::TryRecvError::Empty)=>false,Err(e)=>panic!("{e}")}});let saved=saved.unwrap();
 let gate=Arc::new(TestGate{entered:AtomicBool::new(false),release:AtomicBool::new(false)});*h.shared.hold.lock().unwrap()=Some(gate.clone());let hold=TestHold{gate:gate.clone(),wake:h.wake.clone()};h.wake.unpark();spin(||gate.entered.load(Ordering::Acquire));
 pane.send(DirectoryCommand::RestoreSelectionMemory{ticket:v.ticket,request:904,memory:saved.clone()}).unwrap();
 pane.send(DirectoryCommand::RestoreMemory{ticket:v.ticket,request:904,memory:saved}).unwrap();
 assert_eq!(pane.test_completion_state().0,2);drop(hold);
 let mut results=Vec::new();spin(||{for event in pane.poll(){match event{
  Event::Completion{ticket,update:DirectoryUpdate::MemoryRestored{request:904,result,..},..}=>{assert_eq!(ticket,v.ticket);results.push(result);assert!(results.len()<=2)},
  Event::CompletionUnknown{request:Some(904),..}=>panic!("known reject and actual success must not become unknown"),_=>{}
 }}results.len()==2});
 assert!(results[0].as_ref().unwrap_err().contains("Navigation selection belongs to a live directory, not search"));assert!(results[1].is_ok());assert_eq!(pane.test_completion_state().0,0);
 pane.begin_close();spin(||{pane.poll();pane.is_closed()});close(&h);drained(&h,&port);
 // Real ordinary-route Restore terminals survive a committed navigation. Two
 // accepted calls deliberately reuse the same request number; both must finish.
 for selection_only in [false,true]{
  let f=Fixture::new(if selection_only{"pane-old-selection"}else{"pane-old-full"});let(h,port,_)=f.start();let mut pane=Pane::new(h.clone());
  let mut intent=pane_intent(&f,t(704,1));intent.scope=None;intent.options=ViewOptions::default();pane.navigate(intent).unwrap();let v=pane_view(&mut pane,0);let old_route=pane.route_epoch().unwrap();
  let file=fm_platform_windows::locate(&f.root.path.join("kept.txt")).unwrap();let memory=ViewMemory{schema:VIEW_MEMORY_SCHEMA,root:f.root.clone(),options:ViewOptions::default(),query_scope:None,selected:vec![file.clone()],expanded:vec![],parents:vec![f.root.clone()],primary:Some(file),anchor:None,anchor_index:0,fractional_ratio:0.,state:LoadState::Complete};
  let gate=Arc::new(TestGate{entered:AtomicBool::new(false),release:AtomicBool::new(false)});*h.shared.hold.lock().unwrap()=Some(gate.clone());let hold=TestHold{gate:gate.clone(),wake:h.wake.clone()};h.wake.unpark();spin(||gate.entered.load(Ordering::Acquire));
  for _ in 0..2{let command=if selection_only{DirectoryCommand::RestoreSelectionMemory{ticket:v.ticket,request:12000,memory:memory.clone()}}else{DirectoryCommand::RestoreMemory{ticket:v.ticket,request:12000,memory:memory.clone()}};pane.send(command).unwrap();}
  let(tx,captured)=mpsc::sync_channel(1);tx.try_send(DirectoryUpdate::MemoryCaptured{ticket:v.ticket,revision:v.revision,request:12001,result:Err("owned pending marker".into())}).unwrap();pane.send(DirectoryCommand::CaptureMemory{ticket:v.ticket,revision:Some(v.revision),request:12002,fractional_ratio:0.,reply:tx}).unwrap();
  let mut target=pane_intent(&f,t(704,2));target.scope=None;target.options=ViewOptions::default();pane.navigate(target).unwrap();drop(hold);
  let mut terminals=0;let mut switched=false;spin(||{for event in pane.poll(){match event{Event::Committed(i)=>{assert_eq!(i.ticket,t(704,2));switched=true},Event::Completion{route,ticket:bound,update:DirectoryUpdate::MemoryRestored{ticket,request:12000,..}}=>{assert_eq!(bound,v.ticket);assert_eq!(route,old_route);assert_eq!(ticket,v.ticket);terminals+=1;assert!(terminals<=2)},Event::Update(DirectoryUpdate::View(view))if switched=>assert_eq!(view.ticket,t(704,2)),Event::Refused(e)=>panic!("{e}"),_=>{}}}switched&&terminals==2&&pane.test_completion_state().1==0});
  pane.begin_close();for _ in 0..8{pane.poll();thread::sleep(Duration::from_millis(2));}assert!(!pane.is_closed());
  assert!(matches!(captured.recv_timeout(Duration::from_secs(5)).unwrap(),DirectoryUpdate::MemoryCaptured{request:12001,..}));let mut terminal=None;spin(||{for event in pane.poll(){if matches!(event,Event::Completion{update:DirectoryUpdate::MemoryRestored{request:12000,..},..}){panic!("duplicate restore terminal")}}match captured.try_recv(){Ok(e)=>{terminal=Some(e);true},Err(mpsc::TryRecvError::Empty)=>false,Err(e)=>panic!("{e}")}});assert!(matches!(terminal.unwrap(),DirectoryUpdate::MemoryCaptured{ticket,request:12002,..}if ticket==v.ticket));
  spin(||{pane.poll();pane.is_closed()});close(&h);drained(&h,&port);
 }
 // An actual emergency worker exit drops both admission and backend-reply
 // channels. Report unknown, not an invented "not executed" retryable refusal.
 let f=Fixture::new("pane-unknown");let(h,_port,_)=f.start();let mut pane=Pane::new(h.clone());pane.navigate(pane_intent(&f,t(705,1))).unwrap();let v=pane_view(&mut pane,0);
 let gate=Arc::new(TestGate{entered:AtomicBool::new(false),release:AtomicBool::new(false)});*h.shared.hold.lock().unwrap()=Some(gate.clone());let hold=TestHold{gate:gate.clone(),wake:h.wake.clone()};h.wake.unpark();spin(||gate.entered.load(Ordering::Acquire));
 let(tx,rx)=mpsc::sync_channel(1);pane.send(DirectoryCommand::CaptureMemory{ticket:v.ticket,revision:Some(v.revision),request:13000,fractional_ratio:0.,reply:tx}).unwrap();h.emergency_cancel();drop(hold);
 let mut unknown=false;let mut reply=None;spin(||{for event in pane.poll(){if let Event::CompletionUnknown{ticket,request:Some(13000)}=event{assert_eq!(ticket,v.ticket);unknown=true}}if reply.is_none(){reply=rx.try_recv().ok();}unknown&&reply.is_some()});assert!(matches!(reply.unwrap(),DirectoryUpdate::MemoryCaptured{request:13000,result:Err(message),..}if message.contains("outcome unknown")));assert!(!pane.is_closed());spin(||h.worker_returned());
 {use std::os::windows::fs::OpenOptionsExt;
  for path in [f.db(),f.binding.profile.path.join("owner.lock")]{spin(||match std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(&path){Ok(file)=>{drop(file);true},Err(_)=>false});}
 }
}


#[test]
fn desktop_pane_serial_admission_and_close_drain_real_accepted_reply(){
 use crate::compact_pane::{Pane,Event};
 // One cooperative deadline covers startup, both gates, navigation and drain.
 // Native synchronous calls remain outside any hard real-time guarantee.
 let deadline=Instant::now()+Duration::from_secs(45);
 let until=|f:&mut dyn FnMut()->bool|{while !f(){assert!(Instant::now()<deadline,"shared pane serial deadline");thread::sleep(Duration::from_millis(2));}};
 struct Emergency(Handle);impl Drop for Emergency{fn drop(&mut self){self.0.emergency_cancel();}}
 let f=Fixture::new("pane-serial");let(store,_)=f.store();let(h,port)=start_with_claim(store,Some(f.config()),&AtomicBool::new(false)).unwrap();let _cleanup=Emergency(h.clone());
 until(&mut ||match h.status(){Status::Ready=>true,Status::Failed(e)=>panic!("{e}"),_=>false});
 let mut pane=Pane::new(h.clone());pane.navigate(pane_intent(&f,t(706,1))).unwrap();let mut initial=None;
 until(&mut ||{for e in pane.poll(){match e{Event::Update(DirectoryUpdate::View(v))if matches!(v.state,LoadState::Complete)=>initial=Some(v),Event::Refused(e)|Event::CommandRefused(e)=>panic!("{e}"),_=>{}}}initial.is_some()});
 let original=pane.current().unwrap().clone();let original_epoch=pane.route_epoch();
 let gate=Arc::new(TestGate{entered:AtomicBool::new(false),release:AtomicBool::new(false)});*h.shared.hold.lock().unwrap()=Some(gate.clone());let hold=TestHold{gate:gate.clone(),wake:h.wake.clone()};h.wake.unpark();until(&mut ||gate.entered.load(Ordering::Acquire));
 pane.navigate(pane_intent(&f,t(706,2))).unwrap();
 assert!(matches!(pane.navigate(pane_intent(&f,t(706,3))),Err(Error::Full)));
 assert_eq!(pane.current().unwrap().ticket,original.ticket);assert_eq!(pane.current().unwrap().options,original.options);assert_eq!(pane.route_epoch(),original_epoch);
 for event in pane.poll(){assert!(!matches!(event,Event::Committed(_)|Event::Refused(_)),"held supervisor cannot settle staged target");}assert_eq!(pane.current().unwrap().ticket,original.ticket);drop(hold);
 let mut a_commits=0;let mut a_view=None;
 until(&mut ||{for e in pane.poll(){match e{Event::Committed(i)=>{assert_eq!(i.ticket,t(706,2));a_commits+=1;assert_eq!(a_commits,1)},Event::Update(DirectoryUpdate::View(v))if v.ticket==t(706,2)&&matches!(v.state,LoadState::Complete)=>a_view=Some(v),Event::Refused(e)|Event::CommandRefused(e)=>panic!("{e}"),_=>{}}}a_commits==1&&a_view.is_some()});let a_view=a_view.unwrap();
 // Keep one real accepted direct completion Full across the next target's
 // cancellation and logical Close. Closed cannot discard its original sender.
 let gate=Arc::new(TestGate{entered:AtomicBool::new(false),release:AtomicBool::new(false)});*h.shared.hold.lock().unwrap()=Some(gate.clone());let hold=TestHold{gate:gate.clone(),wake:h.wake.clone()};h.wake.unpark();until(&mut ||gate.entered.load(Ordering::Acquire));
 let(tx,rx)=mpsc::sync_channel(1);tx.try_send(DirectoryUpdate::MemoryCaptured{ticket:a_view.ticket,revision:a_view.revision,request:14000,result:Err("owned full marker".into())}).unwrap();
 pane.send(DirectoryCommand::CaptureMemory{ticket:a_view.ticket,revision:Some(a_view.revision),request:14001,fractional_ratio:0.,reply:tx}).unwrap();
 pane.navigate(pane_intent(&f,t(706,4))).unwrap();pane.begin_close();drop(hold);
 let mut c_commits=0;
 until(&mut ||{for e in pane.poll(){match e{Event::Committed(i)=>{assert_eq!(i.ticket,t(706,4));c_commits+=1;assert!(c_commits<=1)},Event::CompletionUnknown{..}=>panic!("live backend must provide accepted completion"),Event::Closed=>panic!("full caller reply cannot be discarded"),_=>{}}}let state=pane.test_completion_state();state.0==1&&state.1==0&&state.2==1});assert!(!pane.is_closed());
 assert!(matches!(rx.try_recv().unwrap(),DirectoryUpdate::MemoryCaptured{request:14000,..}));let mut reply=None;let mut closed_events=0;
 until(&mut ||{for e in pane.poll(){match e{Event::Committed(i)=>{assert_eq!(i.ticket,t(706,4));c_commits+=1;assert!(c_commits<=1)},Event::Closed=>closed_events+=1,Event::CompletionUnknown{..}=>panic!("completion outcome lost"),_=>{}}}if reply.is_none(){reply=rx.try_recv().ok();}pane.is_closed()&&reply.is_some()});
 assert!(matches!(reply.unwrap(),DirectoryUpdate::MemoryCaptured{ticket,request:14001,..}if ticket==a_view.ticket));assert_eq!(closed_events,1);assert_eq!(a_commits,1);assert_eq!(pane.test_completion_state(),(0,0,0));assert!(rx.try_recv().is_err());assert!(pane.poll().is_empty());
 let mut close=h.begin_close().unwrap();until(&mut ||close.poll().unwrap().is_some());until(&mut ||match h.status(){Status::Clean=>true,Status::Failed(e)=>panic!("{e}"),_=>false});
 let mut drain=h.begin_drain().unwrap();until(&mut ||drain.poll().unwrap().is_some());until(&mut ||{while let Ok((_,r))=port.try_recv(){r.unwrap();}match h.status(){Status::Drained(_)=>true,Status::Failed(e)=>panic!("{e}"),_=>false}});
}

// Enabled only by the one failing fixture. Caches observations already obtained
// by its original polling; timeout never polls, takes an owner lock, or reads SQL.
#[derive(Default,Debug)]
struct PaneDiagnostic{stage:&'static str,owner:&'static str,request:Option<(Ticket,u64)>,pane:String,events:std::collections::VecDeque<String>}
thread_local!{static PANE_DIAGNOSTIC:std::cell::RefCell<Option<PaneDiagnostic>>=const{std::cell::RefCell::new(None)};}
struct PaneDiagnosticGuard;
impl PaneDiagnosticGuard{fn begin()->Self{PANE_DIAGNOSTIC.with(|d|{assert!(d.borrow().is_none());*d.borrow_mut()=Some(PaneDiagnostic::default());});Self}}
impl Drop for PaneDiagnosticGuard{fn drop(&mut self){PANE_DIAGNOSTIC.with(|d|*d.borrow_mut()=None);}}
fn diagnostic_stage(stage:&'static str){PANE_DIAGNOSTIC.with(|d|if let Some(d)=d.borrow_mut().as_mut(){d.stage=stage;eprintln!("pane fixture stage: {stage}");});}
fn diagnostic_request(ticket:Ticket,revision:u64){PANE_DIAGNOSTIC.with(|d|if let Some(d)=d.borrow_mut().as_mut(){d.request=Some((ticket,revision));});}
fn diagnostic_owner(s:&Status){PANE_DIAGNOSTIC.with(|d|if let Some(d)=d.borrow_mut().as_mut(){d.owner=match s{Status::Starting=>"Starting",Status::Ready=>"Ready",Status::Closing=>"Closing",Status::Clean=>"Clean",Status::Draining=>"Draining",Status::Drained(_)=>"Drained",Status::Failed(_)=>"Failed"};});}
fn diagnostic_snapshot()->String{PANE_DIAGNOSTIC.with(|d|format!("cached observations only: {:?}",*d.borrow()))}
fn diagnostic_poll(p:&mut crate::compact_pane::Pane)->Vec<crate::compact_pane::Event>{
 let events=p.poll(); // Exactly the original poll, never an additional one.
 PANE_DIAGNOSTIC.with(|d|{let mut slot=d.borrow_mut();let Some(d)=slot.as_mut()else{return};
  d.pane=format!("current={:?} completion={:?} busy={} closed={}",p.current().map(|i|(i.ticket,i.query_generation)),p.test_completion_state(),p.is_busy(),p.is_closed());
  for e in &events{use crate::compact_pane::Event;let summary=match e{
   Event::Committed(i)=>format!("Committed {:?} qg={}",i.ticket,i.query_generation),
   Event::OptionsCommitted(i)=>format!("OptionsCommitted {:?} qg={}",i.ticket,i.query_generation),
   Event::Update(DirectoryUpdate::View(v))=>format!("View {:?} rev={} qg={} selected={} total={} state={:?}",v.ticket,v.revision,v.query_generation,v.selected,v.total,std::mem::discriminant(&v.state)),
   Event::Update(DirectoryUpdate::Page{ticket,revision,start,rows,..})=>format!("Page {ticket:?} rev={revision} start={start} rows={}",rows.len()),
   Event::Update(DirectoryUpdate::Error{ticket,..})=>format!("Error {ticket:?}"),
   Event::Update(_)=>"OtherUpdate".into(),Event::Completion{ticket,..}=>format!("Completion {ticket:?}"),
   Event::Refused(_)=>"Refused".into(),Event::CommandRefused(_)=>"CommandRefused".into(),
   Event::CompletionUnknown{ticket,request}=>format!("CompletionUnknown {ticket:?} request={request:?}"),Event::Closed=>"Closed".into(),
  };if d.events.len()==4{d.events.pop_front();}d.events.push_back(summary);}
 });events
}
