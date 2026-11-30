//! Actual actor/read gates: Options ownership must not revive a superseded restore.
use super::*;

struct Release(Option<Arc<(std::sync::Mutex<bool>,std::sync::Condvar)>>);
impl Drop for Release {
    fn drop(&mut self) {
        if let Some(gate)=self.0.take() {
            *gate.0.lock().unwrap_or_else(|poison|poison.into_inner())=true;
            gate.1.notify_all();
        }
    }
}

fn receive(rx:&Receiver<DirectoryUpdate>, deadline:Instant) -> DirectoryUpdate {
    rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .expect("restore/query actor response deadline")
}

fn fixture(session:u64) -> (PathBuf,Client,Receiver<DirectoryUpdate>,ViewMemory,Ticket) {
    let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let base=std::env::temp_dir().join(format!("fm-r34-restore-query-{}-{nonce}",std::process::id()));
    assert!(!base.exists());let root=base.join("root");std::fs::create_dir_all(&root).unwrap();
    for name in ["a.txt","z.txt"] {std::fs::write(root.join(name),b"owned restore/query fixture").unwrap();}
    let root_file=fm_platform_windows::locate(&root).unwrap();
    let target=fm_platform_windows::locate(&root.join("z.txt")).unwrap();
    let client=Client::start(base.join("cache")).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let ticket=Ticket {session,lane:Lane::Directory,generation:1};
    client.send(Command::Open {ticket,path:root,expected:Some(root_file.id),cancel:Cancel::default(),reply}).unwrap();
    let deadline=Instant::now()+Duration::from_secs(6);
    loop {match receive(&rx,deadline) {
        DirectoryUpdate::View(v) if v.ticket==ticket&&v.rows==2&&v.state==LoadState::Complete=>break,
        DirectoryUpdate::Error {message,..}=>panic!("owned root failed: {message}"),_=>{},
    }}
    client.send(Command::Options {ticket,query_generation:7,options:ViewOptions::default()}).unwrap();
    let deadline=Instant::now()+Duration::from_secs(6);
    loop {match receive(&rx,deadline) {
        DirectoryUpdate::View(v) if v.ticket==ticket&&v.query_generation==7&&v.state==LoadState::Complete=>break,
        DirectoryUpdate::Error {message,..}=>panic!("owned options failed: {message}"),_=>{},
    }}
    let memory=ViewMemory {schema:VIEW_MEMORY_SCHEMA,root:root_file.clone(),options:ViewOptions::default(),
        query_scope:None,selected:vec![target.clone()],expanded:vec![root_file.clone()],parents:vec![root_file],
        primary:Some(target.clone()),anchor:Some(target),anchor_index:1,fractional_ratio:0.25,state:LoadState::Complete};
    // Retain only these owned source files; the normal Client owns its disposable cache.
    (base,client,rx,memory,ticket)
}

fn blocked_restore(client:&Client,ticket:Ticket,request:u64,memory:ViewMemory) -> Release {
    let(started,gate)=crate::io_pool::block_test_scan(memory.root.path.clone());
    let release=Release(Some(gate));
    client.send(Command::RestoreMemory {ticket,request,memory}).unwrap();
    started.recv_timeout(Duration::from_secs(3)).expect("StageRestore parent read was not admitted");
    release
}

fn barrier(client:&Client,ticket:Ticket) {
    let(reply,rx)=mpsc::sync_channel(1);
    client.send(Command::CaptureMemory {ticket,revision:None,request:93499,fractional_ratio:0.,reply}).unwrap();
    assert!(matches!(rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        DirectoryUpdate::MemoryCaptured {ticket:actual,request:93499,..} if actual==ticket));
}

#[test]
fn r34_restore_options_equal_and_stale_replays_preserve_the_current_request() {
    let(base,client,rx,memory,ticket)=fixture(9341);let request=93401;
    let target=memory.primary.clone().unwrap();
    let release=blocked_restore(&client,ticket,request,memory);
    client.send(Command::Options {ticket,query_generation:7,options:ViewOptions::default()}).unwrap();
    client.send(Command::Options {ticket,query_generation:6,
        options:ViewOptions {query:Some("a".into()),..Default::default()}}).unwrap();
    barrier(&client,ticket);
    for event in rx.try_iter() {
        assert!(!matches!(event,DirectoryUpdate::MemoryRestored {ticket:actual,request:id,..}
            if actual==ticket&&id==request),"equal/stale Options revoked the current restore");
    }
    drop(release);
    let mut acknowledged=false;
    let deadline=Instant::now()+Duration::from_secs(6);
    loop {match receive(&rx,deadline) {
        DirectoryUpdate::MemoryRestored {ticket:actual,request:id,result} if actual==ticket&&id==request=>{
            assert!(!acknowledged,"duplicate restore acknowledgement");
            assert!(result.is_ok(),"equal/stale replay cancelled restoration: {result:?}");acknowledged=true;
        },
        DirectoryUpdate::View(v) if v.ticket==ticket&&v.query_generation==7&&v.state==LoadState::Complete&&acknowledged=>{
            assert_eq!(v.selected,1);assert_eq!(v.anchor_index,1);
            assert_eq!(v.primary.as_ref().map(|(_,entry)|&entry.file),Some(&target));break;
        },
        DirectoryUpdate::Error {message,..}=>panic!("restore/query actor failed: {message}"),_=>{},
    }}
    client.send(Command::Close(ticket.session)).unwrap();
    assert_eq!(std::fs::read(base.join("root/z.txt")).unwrap(),b"owned restore/query fixture");
}

#[test]
fn r34_restore_options_aba_generation_change_cancels_once_without_saved_selection_or_anchor() {
    let(base,client,rx,memory,ticket)=fixture(9342);let request=93402;
    let release=blocked_restore(&client,ticket,request,memory);
    client.send(Command::Options {ticket,query_generation:8,
        options:ViewOptions {query:Some("a".into()),..Default::default()}}).unwrap();
    client.send(Command::Options {ticket,query_generation:9,options:ViewOptions::default()}).unwrap();
    barrier(&client,ticket);
    let deadline=Instant::now()+Duration::from_secs(6);
    loop {match receive(&rx,deadline) {
        DirectoryUpdate::MemoryRestored {ticket:actual,request:id,result}=>{
            assert_eq!(actual,ticket);assert_eq!(id,request);
            assert!(result.is_err(),"superseded query restore unexpectedly committed");break;
        },
        DirectoryUpdate::Error {message,..}=>panic!("query transition failed: {message}"),_=>{},
    }}
    drop(release);
    let deadline=Instant::now()+Duration::from_secs(6);
    loop {match receive(&rx,deadline) {
        DirectoryUpdate::MemoryRestored {ticket:actual,request:id,..} if actual==ticket&&id==request=>
            panic!("superseded restore produced another acknowledgement"),
        DirectoryUpdate::View(v) if v.ticket==ticket&&v.query_generation==9&&v.state==LoadState::Complete=>{
            assert_eq!(v.rows,2);assert_eq!(v.selected,0);assert_eq!(v.anchor_index,0);assert!(v.primary.is_none());break;
        },
        DirectoryUpdate::Error {message,..}=>panic!("query transition failed: {message}"),_=>{},
    }}
    assert!(!rx.try_iter().any(|event|matches!(event,DirectoryUpdate::MemoryRestored {ticket:actual,request:id,..}
        if actual==ticket&&id==request)));
    client.send(Command::Close(ticket.session)).unwrap();
    assert_eq!(std::fs::read(base.join("root/z.txt")).unwrap(),b"owned restore/query fixture");
}

#[test]
fn n1_selection_restore_runs_native_identity_gate_and_preserves_expansion(){
 let(base,client,rx,mut memory,ticket)=fixture(9351);
 let target=memory.primary.clone().unwrap();
 let wait=|request|{let mut ack=false;let deadline=Instant::now()+Duration::from_secs(6);loop{match receive(&rx,deadline){
  DirectoryUpdate::MemoryRestored{request:id,result,..} if id==request=>{assert!(result.is_ok(),"{result:?}");ack=true;},
  DirectoryUpdate::View(v) if v.ticket==ticket&&v.state==LoadState::Complete&&ack=>{assert_eq!(v.selected,1);assert_eq!(v.primary.as_ref().map(|(_,e)|&e.file),Some(&target));break v.revision;},
  DirectoryUpdate::Error{message,..}=>panic!("{message}"),_=>{}
 }}};
 client.send(Command::RestoreMemory{ticket,request:93501,memory:memory.clone()}).unwrap();wait(93501);
 memory.expanded.clear();memory.parents.clear();
 client.send(Command::RestoreSelectionMemory{ticket,request:93502,memory:memory.clone()}).unwrap();let revision=wait(93502);
 let(reply,captured)=mpsc::sync_channel(1);
 client.send(Command::CaptureMemory{ticket,revision:Some(revision),request:93503,fractional_ratio:0.,reply}).unwrap();
 match captured.recv_timeout(Duration::from_secs(3)).unwrap(){
  DirectoryUpdate::MemoryCaptured{result:Ok(saved),..}=>{assert!(saved.expanded.iter().any(|f|f==&memory.root));assert_eq!(saved.primary,Some(target));},
  other=>panic!("capture failed: {other:?}"),
 }
 client.send(Command::Close(ticket.session)).unwrap();
 assert_eq!(std::fs::read(base.join("root/z.txt")).unwrap(),b"owned restore/query fixture");
}
#[test]
fn n1_selection_restore_is_revoked_by_newer_navigation_options(){
 let(_base,client,rx,memory,ticket)=fixture(9352);
 let(started,gate)=crate::io_pool::block_test_scan(memory.root.path.clone());let release=Release(Some(gate));
 client.send(Command::RestoreSelectionMemory{ticket,request:93504,memory}).unwrap();
 started.recv_timeout(Duration::from_secs(3)).unwrap();
 client.send(Command::Options{ticket,query_generation:8,options:ViewOptions{query:Some("a".into()),..Default::default()}}).unwrap();
 barrier(&client,ticket);drop(release);
 let deadline=Instant::now()+Duration::from_secs(6);loop{match receive(&rx,deadline){
  DirectoryUpdate::MemoryRestored{request:93504,result,..}=>{assert!(result.is_err());break;},
  DirectoryUpdate::Error{message,..}=>panic!("{message}"),_=>{}
 }}
 client.send(Command::Close(ticket.session)).unwrap();
}

#[cfg(feature="experimental-compact-index")]
fn scoped_fixture(session:u64) -> (PathBuf,Client,Receiver<DirectoryUpdate>,ViewMemory,Ticket,SessionCap) {
    let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let base=std::env::temp_dir().join(format!("fm-r34-restore-query-{}-{nonce}",std::process::id()));
    assert!(!base.exists());let root=base.join("root");std::fs::create_dir_all(&root).unwrap();
    for name in ["a.txt","z.txt"] {std::fs::write(root.join(name),b"owned restore/query fixture").unwrap();}
    let root_file=fm_platform_windows::locate(&root).unwrap();
    let target=fm_platform_windows::locate(&root.join("z.txt")).unwrap();
    let client=Client::start_scoped(base.join("cache")).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let ticket=Ticket {session,lane:Lane::Directory,generation:1};
    let cap=client.new_session(ticket).unwrap();
    assert!(client.open_configured_for(&cap,root,Some(root_file.id),Cancel::default(),reply,0,ViewOptions::default()).unwrap());
    let deadline=Instant::now()+Duration::from_secs(6);
    loop {match receive(&rx,deadline) {
        DirectoryUpdate::View(v) if v.ticket==ticket&&v.rows==2&&v.state==LoadState::Complete=>break,
        DirectoryUpdate::Error {message,..}=>panic!("owned root failed: {message}"),_=>{},
    }}
    client.send_for(&cap,Command::Options {ticket,query_generation:7,options:ViewOptions::default()}).unwrap();
    let deadline=Instant::now()+Duration::from_secs(6);
    loop {match receive(&rx,deadline) {
        DirectoryUpdate::View(v) if v.ticket==ticket&&v.query_generation==7&&v.state==LoadState::Complete=>break,
        DirectoryUpdate::Error {message,..}=>panic!("owned options failed: {message}"),_=>{},
    }}
    let memory=ViewMemory {schema:VIEW_MEMORY_SCHEMA,root:root_file.clone(),options:ViewOptions::default(),
        query_scope:None,selected:vec![target.clone()],expanded:vec![root_file.clone()],parents:vec![root_file],
        primary:Some(target.clone()),anchor:Some(target),anchor_index:1,fractional_ratio:0.25,state:LoadState::Complete};
    // Retain only these owned source files; the normal Client owns its disposable cache.
    (base,client,rx,memory,ticket,cap)
}

#[test]
#[cfg(feature="experimental-compact-index")]
fn scoped_selection_only_restore_preserves_native_expansion(){
 let(base,client,rx,mut memory,ticket,cap)=scoped_fixture(9361);
 let target=memory.primary.clone().unwrap();
 let wait=|request|{let mut ack=false;let deadline=Instant::now()+Duration::from_secs(6);loop{match receive(&rx,deadline){
  DirectoryUpdate::MemoryRestored{request:id,result,..} if id==request=>{assert!(result.is_ok(),"{result:?}");ack=true;},
  DirectoryUpdate::View(v) if v.ticket==ticket&&v.state==LoadState::Complete&&ack=>{assert_eq!(v.selected,1);assert_eq!(v.primary.as_ref().map(|(_,e)|&e.file),Some(&target));break v.revision;},
  DirectoryUpdate::Error{message,..}=>panic!("{message}"),_=>{}
 }}};
 client.send_for(&cap,Command::RestoreMemory{ticket,request:93501,memory:memory.clone()}).unwrap();wait(93501);
 memory.expanded.clear();memory.parents.clear();
 client.send_for(&cap,Command::RestoreSelectionMemory{ticket,request:93502,memory:memory.clone()}).unwrap();let revision=wait(93502);
 let(reply,captured)=mpsc::sync_channel(1);
 client.send_for(&cap,Command::CaptureMemory{ticket,revision:Some(revision),request:93503,fractional_ratio:0.,reply}).unwrap();
 match captured.recv_timeout(Duration::from_secs(3)).unwrap(){
  DirectoryUpdate::MemoryCaptured{result:Ok(saved),..}=>{assert!(saved.expanded.iter().any(|f|f==&memory.root));assert_eq!(saved.primary,Some(target));},
  other=>panic!("capture failed: {other:?}"),
 }
 let ack=client.try_retire(&cap,93601).unwrap().recv_timeout(Duration::from_secs(6)).unwrap().unwrap();assert_eq!((ack.ticket,ack.epoch),(ticket,cap.epoch()));
 assert_eq!(std::fs::read(base.join("root/z.txt")).unwrap(),b"owned restore/query fixture");
}
#[test]
#[cfg(feature="experimental-compact-test-hooks")]
fn scoped_queued_selection_only_restore_retirement_delivers_memory_terminal(){
 let(_base,client,rx,memory,ticket,cap)=scoped_fixture(9362);
 let hold=client.test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(6)).unwrap();
 client.send_for(&cap,Command::RestoreSelectionMemory{ticket,request:93602,memory}).unwrap();
 let retired=client.try_retire(&cap,93603).unwrap();drop(hold);
 let ack=retired.recv_timeout(Duration::from_secs(6)).unwrap().unwrap();assert_eq!((ack.ticket,ack.epoch),(ticket,cap.epoch()));
 let deadline=Instant::now()+Duration::from_secs(6);
 loop{if let DirectoryUpdate::MemoryRestored{ticket:actual,request:93602,result}=receive(&rx,deadline){assert_eq!(actual,ticket);assert!(result.is_err());break}}
}

#[cfg(feature="experimental-compact-test-hooks")]
fn credit_barrier(client:&Client){
 let until=Instant::now()+Duration::from_secs(10);
 loop{match client.test_main_barrier(){Ok(rx)=>{rx.recv_timeout(Duration::from_secs(10)).unwrap();return},Err(_)=>{assert!(Instant::now()<until);thread::sleep(Duration::from_millis(1));}}}
}
#[cfg(feature="experimental-compact-test-hooks")]
fn restore_command(only:bool,ticket:Ticket,request:u64,memory:ViewMemory)->Command{
 if only{Command::RestoreSelectionMemory{ticket,request,memory}}else{Command::RestoreMemory{ticket,request,memory}}
}
#[cfg(feature="experimental-compact-test-hooks")]
fn pending_credit_fixture(session:u64)->(Client,SessionCap,Receiver<DirectoryUpdate>,ViewMemory,Release){
 let parent=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned test root required"));
 let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
 let base=parent.join(format!("nt2-credit-{}-{session}-{nonce}",std::process::id()));assert!(!base.exists());
 let root=base.join("source");std::fs::create_dir_all(&root).unwrap();std::fs::write(root.join("kept.txt"),b"owned restore credit").unwrap();
 let root_file=fm_platform_windows::locate(&root).unwrap();let target=fm_platform_windows::locate(&root.join("kept.txt")).unwrap();
 let c=Client::start_scoped(base.join("cache")).unwrap();let ticket=Ticket{session,lane:Lane::Directory,generation:1};let cap=c.new_session(ticket).unwrap();
 let(started,gate)=crate::io_pool::block_test_root(root.clone());let release=Release(Some(gate));
 let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);assert!(c.open_configured_for(&cap,root,Some(root_file.id),Cancel::default(),tx,0,ViewOptions::default()).unwrap());
 started.recv_timeout(Duration::from_secs(6)).unwrap();credit_barrier(&c);
 let memory=ViewMemory{schema:VIEW_MEMORY_SCHEMA,root:root_file.clone(),options:ViewOptions::default(),query_scope:None,selected:vec![target.clone()],expanded:vec![],parents:vec![root_file],primary:Some(target.clone()),anchor:Some(target),anchor_index:0,fractional_ratio:0.,state:LoadState::Complete};
 (c,cap,rx,memory,release)
}
#[cfg(feature="experimental-compact-test-hooks")]
fn credit_terminals(rx:&Receiver<DirectoryUpdate>,ticket:Ticket,wanted:&[u64])->Vec<(u64,String)>{
 let mut got=Vec::new();let end=Instant::now()+Duration::from_secs(10);
 while got.len()<wanted.len(){if let DirectoryUpdate::MemoryRestored{ticket:t,request,result}=receive(rx,end){assert_eq!(t,ticket);assert!(wanted.contains(&request),"unexpected request {request}");assert!(!got.iter().any(|(id,_)|*id==request),"duplicate terminal");got.push((request,result.expect_err("cancelled restore must fail")));}}
 got
}
#[test]
#[cfg(feature="experimental-compact-test-hooks")]
fn scoped_both_restore_variants_deferred_full_keep_all_accepted_terminals(){
 for only in [false,true]{let(c,cap,rx,memory,release)=pending_credit_fixture(9370+only as u64);let t=cap.ticket();
  // Configured Open already queued one Options intent behind the blocked root.
  for i in 0..(RESPONSE_QUEUE-1) as u64{c.send_for(&cap,restore_command(only,t,1000+i,memory.clone())).unwrap();credit_barrier(&c);}
  c.send_for(&cap,restore_command(only,t,2000,memory)).unwrap();credit_barrier(&c);
  let errors=credit_terminals(&rx,t,&[2000]);assert!(errors[0].1.contains("deferred capacity exhausted"));
  let retired=c.try_retire(&cap,1).unwrap();let ack=retired.recv_timeout(Duration::from_secs(6)).unwrap().unwrap();assert_eq!(ack.epoch,cap.epoch());
  credit_terminals(&rx,t,&(1000..1000+(RESPONSE_QUEUE-1) as u64).collect::<Vec<_>>());drop(release);
 }
}
#[test]
#[cfg(feature="experimental-compact-test-hooks")]
fn scoped_both_restore_variants_refresh_drain_keeps_original_request_refusals(){
 for only in [false,true]{let(c,cap,rx,memory,release)=pending_credit_fixture(9380+only as u64);let t=cap.ticket();
  c.send_for(&cap,restore_command(only,t,3000,memory.clone())).unwrap();credit_barrier(&c);
  c.send_for(&cap,Command::Refresh{ticket:t,cancel:Cancel::default()}).unwrap();credit_barrier(&c);
  credit_terminals(&rx,t,&[3000]);let ack=c.try_retire(&cap,2).unwrap().recv_timeout(Duration::from_secs(6)).unwrap().unwrap();assert_eq!(ack.epoch,cap.epoch());drop(release);
 }
}
#[test]
#[cfg(feature="experimental-compact-test-hooks")]
fn scoped_both_restore_variants_replacement_completes_old_request_before_native_read(){
 for only in [false,true]{let(_base,c,rx,memory,t,cap)=scoped_fixture(9390+only as u64);
  let(started,gate)=crate::io_pool::block_test_scan(memory.root.path.clone());let release=Release(Some(gate));
  c.send_for(&cap,restore_command(only,t,4000,memory.clone())).unwrap();started.recv_timeout(Duration::from_secs(6)).unwrap();
  c.send_for(&cap,restore_command(only,t,4001,memory)).unwrap();credit_barrier(&c);
  let errors=credit_terminals(&rx,t,&[4000]);assert!(errors[0].1.contains("newer restore"));
  let ack=c.try_retire(&cap,3).unwrap().recv_timeout(Duration::from_secs(6)).unwrap().unwrap();assert_eq!(ack.epoch,cap.epoch());credit_terminals(&rx,t,&[4001]);drop(release);
 }
}
#[test]
#[cfg(feature="experimental-compact-test-hooks")]
fn scoped_restore_credit_full_rejects_before_enqueue_and_consumption_recycles_slots(){
 let(c,cap,rx,memory,release)=pending_credit_fixture(9400);let t=cap.ticket();
 let hold=c.test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(6)).unwrap();
 // Main-queue Full also rolls back the prospective completion credit.
 let mut barriers=Vec::new();while let Ok(rx)=c.test_main_barrier(){barriers.push(rx);assert!(barriers.len()<=DIRECTORY_COMMAND_QUEUE);}
 assert_eq!(barriers.len(),DIRECTORY_COMMAND_QUEUE);
 assert!(c.send_for(&cap,restore_command(false,t,9998,memory.clone())).is_err());
 assert!(c.queued_opens.lock().unwrap().retire.relays.is_empty());
 let sender=cap.inner.reply.lock().unwrap().as_ref().unwrap().clone();let mut occupied=0;
 while sender.try_send(DirectoryUpdate::Error{ticket:t,message:"owned full-mailbox marker".into()}).is_ok(){occupied+=1;}assert!(occupied>0);drop(sender);drop(hold);for barrier in barriers{barrier.recv_timeout(Duration::from_secs(6)).unwrap();}
 for i in 0..SCOPED_REPLY_LIMIT as u64{c.send_for(&cap,restore_command(i%2==0,t,5000+i,memory.clone())).unwrap();credit_barrier(&c);}
 let error=c.send_for(&cap,restore_command(true,t,9999,memory.clone())).unwrap_err();assert!(error.contains("reply capacity full"));
 assert_eq!(c.queued_opens.lock().unwrap().retire.relays.len(),SCOPED_REPLY_LIMIT);
 let ack=c.try_retire(&cap,4).unwrap().recv_timeout(Duration::from_secs(6)).unwrap().unwrap();assert_eq!(ack.epoch,cap.epoch());
 let errors=credit_terminals(&rx,t,&(5000..5000+SCOPED_REPLY_LIMIT as u64).collect::<Vec<_>>());
 assert!(errors.iter().filter(|(id,_)|*id>=5000+RESPONSE_QUEUE as u64).all(|(_,message)|message.contains("deferred capacity exhausted")),"revocation must preserve already-produced errors");
 let end=Instant::now()+Duration::from_secs(10);while !c.queued_opens.lock().unwrap().retire.relays.is_empty(){assert!(Instant::now()<end);credit_barrier(&c);}
 assert!(!rx.try_iter().any(|e|matches!(e,DirectoryUpdate::MemoryRestored{request:9999,..})),"failed admission produced no request");
 drop(release);
 // A new cap is admitted after old completion credits are really delivered.
 let next=c.new_session(Ticket{generation:2,..t}).unwrap();let(tx,out)=mpsc::sync_channel(RESPONSE_QUEUE);
 assert!(c.open_configured_for(&next,memory.root.path.clone(),Some(memory.root.id),Cancel::default(),tx,0,ViewOptions::default()).unwrap());
 let end=Instant::now()+Duration::from_secs(10);loop{if let DirectoryUpdate::View(v)=receive(&out,end){if matches!(v.state,LoadState::Complete){break}}}
 let hold=c.test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(6)).unwrap();
 c.send_for(&next,restore_command(true,next.ticket(),6000,memory)).unwrap();
 let retired=c.try_retire(&next,5).unwrap();drop(hold);retired.recv_timeout(Duration::from_secs(6)).unwrap().unwrap();credit_terminals(&out,next.ticket(),&[6000]);
}

#[test]
#[cfg(feature="experimental-compact-test-hooks")]
fn scoped_restore_full_mailbox_one_free_slot_cannot_publish_restored_view_before_ack(){
 for only in [false,true]{let(_base,c,rx,memory,t,cap)=scoped_fixture(9410+only as u64);
  // Hold only after the real native reads and verification yielded success.
  // Earlier progress is consumed normally; no fabricated result/state is used.
  let success_gate=Arc::new(DispatchGate{entered:AtomicBool::new(false),released:AtomicBool::new(false)});
  c.queued_opens.lock().unwrap().retire.restore_success_hold=Some(success_gate.clone());let success=DispatchHold{gate:success_gate.clone(),wake:c.wake.clone()};
  c.send_for(&cap,restore_command(only,t,7000,memory)).unwrap();
  let end=Instant::now()+Duration::from_secs(10);
  while !success_gate.entered.load(Ordering::Acquire){assert!(Instant::now()<end);match rx.recv_timeout(Duration::from_millis(5)){Ok(DirectoryUpdate::MemoryRestored{request:7000,..})=>panic!("success escaped its gate"),Ok(_)=>{},Err(mpsc::RecvTimeoutError::Timeout)=>{},Err(e)=>panic!("{e}")}}
  let sender=cap.inner.reply.lock().unwrap().as_ref().unwrap().clone();
  while sender.try_send(DirectoryUpdate::Error{ticket:t,message:"owned ordering marker".into()}).is_ok(){}drop(sender);
  let gate=Arc::new(DispatchGate{entered:AtomicBool::new(false),released:AtomicBool::new(false)});
  c.queued_opens.lock().unwrap().retire.restore_publication_hold=Some(gate.clone());let publication=DispatchHold{gate,wake:c.wake.clone()};
  drop(success);publication.wait_entered(Duration::from_secs(10)).unwrap();
  // Actual success is now retained after a Full relay attempt. Free exactly one
  // mailbox slot before the actor gets its publication opportunity.
  let first=rx.recv_timeout(Duration::from_secs(6)).unwrap();assert!(!matches!(first,DirectoryUpdate::MemoryRestored{request:7000,..}));drop(publication);
  let other=c.new_session(Ticket{session:9420+only as u64,..t}).unwrap();c.try_retire(&other,6).unwrap().recv_timeout(Duration::from_secs(6)).unwrap().unwrap();
  let end=Instant::now()+Duration::from_secs(10);let mut ack=false;
  loop{match receive(&rx,end){
   DirectoryUpdate::MemoryRestored{request:7000,result,..}=>{assert!(!ack);assert!(result.is_ok());ack=true;},
   DirectoryUpdate::View(v) if v.ticket==t&&v.selected==1=>{assert!(ack,"restored View overtook the successful receipt");break;},_=>{}}}
  c.try_retire(&cap,7).unwrap().recv_timeout(Duration::from_secs(6)).unwrap().unwrap();
 }
}
