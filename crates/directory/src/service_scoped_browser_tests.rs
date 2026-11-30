//! Owned real-actor tests. Retirement ACK is not a native-handle-release claim.
use super::*;
fn fixture(label:&str,scoped:bool)->(PathBuf,Client,Ticket){
 static NEXT:AtomicU64=AtomicU64::new(0);
 let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned test root required")).join(format!("s9-browser-{label}-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
 assert!(!base.exists());std::fs::create_dir(&base).unwrap();let root=base.join("source");std::fs::create_dir(&root).unwrap();std::fs::create_dir(root.join("child")).unwrap();
 let c=if scoped{Client::start_scoped(base.join("cache"))}else{Client::start(base.join("cache"))}.unwrap();(root,c,Ticket{session:901,lane:Lane::Directory,generation:1})
}
fn event(rx:&Receiver<DirectoryUpdate>,predicate:impl Fn(&DirectoryUpdate)->bool)->DirectoryUpdate{
 let deadline=Instant::now()+Duration::from_secs(20);loop{assert!(Instant::now()<deadline,"directory event deadline");match rx.recv_timeout(Duration::from_millis(50)){Ok(e)=>{if predicate(&e){return e}if let DirectoryUpdate::Error{message,..}=e{panic!("unexpected directory error {message}")}},Err(mpsc::RecvTimeoutError::Timeout)=>{},Err(e)=>panic!("{e}")}}
}
fn barrier(c:&Client){let end=Instant::now()+Duration::from_secs(20);loop{match c.test_main_barrier(){Ok(rx)=>{rx.recv_timeout(Duration::from_secs(20)).unwrap();return},Err(_)=>{assert!(Instant::now()<end);thread::sleep(Duration::from_millis(1));}}}}
fn open(c:&Client,root:&PathBuf,t:Ticket,cap:Option<&SessionCap>)->(Receiver<DirectoryUpdate>,ViewSummary,fm_contracts::DirectoryRow){
 let(tx,rx)=mpsc::sync_channel(128);let expected=Some(fm_platform_windows::locate(root).unwrap().id);
 let ok=if let Some(cap)=cap{c.open_configured_for(cap,root.clone(),expected,Cancel::default(),tx,7,ViewOptions::default())}else{c.open_configured(t,root.clone(),expected,Cancel::default(),tx,7,ViewOptions::default())}.unwrap();assert!(ok);
 let DirectoryUpdate::View(v)=event(&rx,|e|matches!(e,DirectoryUpdate::View(v)if v.ticket==t&&v.state==LoadState::Complete))else{unreachable!()};
 let cmd=Command::Page{ticket:t,revision:v.revision,start:0};if let Some(cap)=cap{c.send_for(cap,cmd)}else{c.send(cmd)}.unwrap();
 let DirectoryUpdate::Page{rows,..}=event(&rx,|e|matches!(e,DirectoryUpdate::Page{ticket,..}if *ticket==t))else{unreachable!()};assert_eq!(rows.len(),1);(rx,v,rows.into_iter().next().unwrap())
}
#[test]
fn scoped_and_legacy_browser_capture_select_expand_use_real_handlers(){
 for scoped in [false,true]{let(root,c,t)=fixture(if scoped{"success-scoped"}else{"success-legacy"},scoped);let cap=if scoped{Some(c.new_session(t).unwrap())}else{None};let(_rx,v,row)=open(&c,&root,t,cap.as_ref());
 let send=|cmd|if let Some(cap)=cap.as_ref(){c.send_for(cap,cmd)}else{c.send(cmd)};
 let(tx,rx)=mpsc::sync_channel(1);send(Command::CaptureOpenDirectory{ticket:t,revision:v.revision,query_generation:7,request:90,row:row.id,expected:row.entry.clone(),reply:tx}).unwrap();
 let DirectoryUpdate::Captured{ticket,request,result}=rx.recv_timeout(Duration::from_secs(20)).unwrap()else{panic!("captured")};assert_eq!(ticket,t);assert_eq!(request,90);let files=result.unwrap();assert_eq!(files.len(),1);assert_eq!(files[0],row.entry.file);
 let(tx,rx)=mpsc::sync_channel(1);send(Command::SelectVisibleRow{ticket:t,query_generation:7,row:row.id,expected:row.entry.file.clone(),provisional_epoch:None,reply:tx}).unwrap();assert_eq!(rx.recv_timeout(Duration::from_secs(20)).unwrap().unwrap().unwrap().1,row.id);
 let(tx,rx)=mpsc::sync_channel(1);send(Command::ExpandObserved{ticket:t,row:row.id,how:Expansion::Collapse,cancel:Cancel::default(),reply:tx}).unwrap();assert!(rx.recv_timeout(Duration::from_secs(20)).unwrap()>=v.revision);
 send(Command::ToggleVisibleRow{ticket:t,revision:v.revision,query_generation:7,row:row.id,expected:row.entry.file.clone()}).unwrap();send(Command::Expand{ticket:t,row:row.id,how:Expansion::Collapse,cancel:Cancel::default()}).unwrap();send(Command::Diagnostics{ticket:t,revision:v.revision,query_generation:7,request:91}).unwrap();barrier(&c);
 if let Some(cap)=cap{assert!(c.try_retire(&cap,1).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().is_ok())}else{c.send(Command::Close(t.session)).unwrap()}
 }
}
#[test]
fn scoped_browser_retirement_terminates_full_typed_replies_without_numeric_success(){
 let(root,c,t)=fixture("retire",true);let cap=c.new_session(t).unwrap();let(_rx,v,row)=open(&c,&root,t,Some(&cap));let hold=c.test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();
 let(tx,captured)=mpsc::sync_channel(1);tx.try_send(DirectoryUpdate::Captured{ticket:t,request:0,result:Err("occupied".into())}).unwrap();
 c.send_for(&cap,Command::CaptureOpenDirectory{ticket:t,revision:v.revision,query_generation:7,request:92,row:row.id,expected:row.entry.clone(),reply:tx}).unwrap();
 let(tx,selected)=mpsc::sync_channel(1);tx.try_send(Ok(None)).unwrap();c.send_for(&cap,Command::SelectVisibleRow{ticket:t,query_generation:7,row:row.id,expected:row.entry.file.clone(),provisional_epoch:None,reply:tx}).unwrap();
 let(tx,expanded)=mpsc::sync_channel(1);c.send_for(&cap,Command::ExpandObserved{ticket:t,row:row.id,how:Expansion::Collapse,cancel:Cancel::default(),reply:tx}).unwrap();
 let ack=c.try_retire(&cap,2).unwrap();drop(hold);assert!(ack.recv_timeout(Duration::from_secs(20)).unwrap().is_ok());
 captured.recv_timeout(Duration::from_secs(20)).unwrap();assert!(matches!(captured.recv_timeout(Duration::from_secs(20)).unwrap(),DirectoryUpdate::Captured{request:92,result:Err(_),..}));assert_eq!(selected.recv_timeout(Duration::from_secs(20)).unwrap(),Ok(None));assert!(selected.recv_timeout(Duration::from_secs(20)).unwrap().is_err());assert!(matches!(expanded.recv_timeout(Duration::from_secs(20)),Err(mpsc::RecvTimeoutError::Disconnected)));barrier(&c);
 assert!(c.send_for(&cap,Command::Expand{ticket:t,row:row.id,how:Expansion::Collapse,cancel:Cancel::default()}).is_err());
}
#[test]
fn scoped_browser_shared_credit_exhaustion_preserves_first_error_and_recovers(){
 let(root,c,t)=fixture("credit",true);let cap=c.new_session(t).unwrap();let(_rx,_v,row)=open(&c,&root,t,Some(&cap));let mut outputs=Vec::new();
 for _ in 0..SCOPED_REPLY_LIMIT{let(tx,rx)=mpsc::sync_channel(1);tx.try_send(Ok(None)).unwrap();c.send_for(&cap,Command::SelectVisibleRow{ticket:t,query_generation:999,row:row.id,expected:row.entry.file.clone(),provisional_epoch:None,reply:tx}).unwrap();barrier(&c);outputs.push(rx);}
 let(tx,rejected)=mpsc::sync_channel(1);let e=c.send_for(&cap,Command::ExpandObserved{ticket:t,row:row.id,how:Expansion::Collapse,cancel:Cancel::default(),reply:tx}).unwrap_err();assert_eq!(e,"directory dedicated reply capacity full");assert!(matches!(rejected.try_recv(),Err(mpsc::TryRecvError::Disconnected)));
 let ack=c.try_retire(&cap,3).unwrap();assert!(ack.recv_timeout(Duration::from_secs(20)).unwrap().is_ok());for rx in outputs{assert_eq!(rx.recv_timeout(Duration::from_secs(20)).unwrap(),Ok(None));assert_eq!(rx.recv_timeout(Duration::from_secs(20)).unwrap(),Err("Selection session or query changed".into()));}barrier(&c);assert!(c.queued_opens.lock().unwrap().retire.relays.is_empty());
}
#[test]
fn scoped_browser_foreign_ticket_and_full_main_queue_do_not_reserve_reply_credit(){
 let(root,c,t)=fixture("full-main",true);let cap=c.new_session(t).unwrap();let(_rx,_v,row)=open(&c,&root,t,Some(&cap));let hold=c.test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();let mut barriers=Vec::new();while let Ok(rx)=c.test_main_barrier(){barriers.push(rx);assert!(barriers.len()<=DIRECTORY_COMMAND_QUEUE)}
 let before=c.queued_opens.lock().unwrap().retire.relays.len();let(tx,rx)=mpsc::sync_channel(1);assert!(c.send_for(&cap,Command::SelectVisibleRow{ticket:t,query_generation:7,row:row.id,expected:row.entry.file.clone(),provisional_epoch:None,reply:tx}).unwrap_err().contains("queue unavailable"));assert!(matches!(rx.try_recv(),Err(mpsc::TryRecvError::Disconnected)));assert_eq!(c.queued_opens.lock().unwrap().retire.relays.len(),before);
 let wrong=Ticket{generation:t.generation+1,..t};assert!(c.send_for(&cap,Command::Diagnostics{ticket:wrong,revision:0,query_generation:7,request:93}).is_err());drop(hold);barrier(&c);assert!(c.try_retire(&cap,4).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().is_ok());
}
