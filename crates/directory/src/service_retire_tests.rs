//! Real directory actor retirement tests. ACK is logical retirement, not an OS
//! read-completion or handle-release receipt. Only owned fixture paths are used.
use super::*;
fn ticket(session:u64,generation:u64)->Ticket{Ticket{session,lane:Lane::Directory,generation}}
fn fixture(label:&str)->(PathBuf,Client){
 static NEXT:AtomicU64=AtomicU64::new(0);
 let parent=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned test root required"));
 let base=parent.join(format!("s4-retire-{label}-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
 assert!(!base.exists());std::fs::create_dir(&base).unwrap();let root=base.join("source");std::fs::create_dir(&root).unwrap();std::fs::write(root.join("kept.txt"),b"owned").unwrap();
 (root,Client::start_scoped(base.join("cache")).unwrap())
}
#[cfg(feature="experimental-compact-test-hooks")]
fn barrier(c:&Client){let end=Instant::now()+Duration::from_secs(20);loop{match c.test_main_barrier(){Ok(rx)=>{rx.recv_timeout(Duration::from_secs(20)).unwrap();return},Err(_)=>{assert!(Instant::now()<end);thread::sleep(Duration::from_millis(1));}}}}
fn open(c:&Client,cap:&SessionCap,path:&PathBuf)->Receiver<DirectoryUpdate>{
 let(tx,rx)=mpsc::sync_channel(64);let expected=fm_platform_windows::locate(path).unwrap().id;
 assert!(c.open_configured_for(cap,path.clone(),Some(expected),Cancel::default(),tx,7,ViewOptions::default()).unwrap());rx
}
fn complete(rx:&Receiver<DirectoryUpdate>,t:Ticket)->ViewSummary{
 let end=Instant::now()+Duration::from_secs(20);loop{assert!(Instant::now()<end,"directory view deadline");match rx.recv_timeout(Duration::from_millis(100)){
  Ok(DirectoryUpdate::View(v)) if v.ticket==t&&matches!(v.state,LoadState::Complete)=>return v,
  Ok(DirectoryUpdate::Error{message,..})=>panic!("directory error {message}"),Ok(_)=>{},Err(mpsc::RecvTimeoutError::Timeout)=>{},Err(e)=>panic!("{e}"),
 }}
}
fn ack(rx:Receiver<std::result::Result<RetireAck,String>>,cap:&SessionCap,nonce:u64){assert_eq!(rx.recv_timeout(Duration::from_secs(20)).unwrap().unwrap(),RetireAck{ticket:cap.ticket(),epoch:cap.epoch(),nonce});}
#[test]
#[cfg(feature="experimental-compact-test-hooks")]
fn real_full_main_queue_retire_precedes_old_open_and_rejects_queued_capture(){
 let(root,c)=fixture("main-full");let old=c.new_session(ticket(1,1)).unwrap();let hold=c.test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();
 let old_rx=open(&c,&old,&root);let(tx,captured)=mpsc::sync_channel(1);
 c.send_for(&old,Command::CaptureSelection{ticket:old.ticket(),revision:1,expected_selection_revision:1,request:71,one:None,reply:tx}).unwrap();
 let mut filled=2;let mut fill_barriers=Vec::new();while let Ok(rx)=c.test_main_barrier(){fill_barriers.push(rx);filled+=1;assert!(filled<=DIRECTORY_COMMAND_QUEUE)}assert_eq!(filled,DIRECTORY_COMMAND_QUEUE);
 let retired=c.try_retire(&old,41).unwrap();assert!(c.try_retire(&old,41).is_err());
 assert!(c.send_for(&old,Command::Page{ticket:old.ticket(),revision:1,start:0}).is_err());
 let next=c.new_session(ticket(1,2)).unwrap();let(tx,_unused)=mpsc::sync_channel(1);
 assert!(!c.open_configured_for(&next,root.clone(),None,Cancel::default(),tx,8,ViewOptions::default()).unwrap());
 drop(hold);ack(retired,&old,41);
 let DirectoryUpdate::Captured{request,result,..}=captured.recv_timeout(Duration::from_secs(20)).unwrap()else{panic!("old capture must receive refusal")};assert_eq!(request,71);assert!(result.is_err());
 barrier(&c);assert!(!old_rx.try_iter().any(|e|matches!(e,DirectoryUpdate::View(_))),"retired queued Open cannot publish");
 let rx=open(&c,&next,&root);let v=complete(&rx,next.ticket());assert_eq!(v.total,1);ack(c.try_retire(&next,42).unwrap(),&next,42);
}
#[test]
#[cfg(feature="experimental-compact-test-hooks")]
fn precise_old_epoch_retire_preserves_new_generation_and_old_commands_cannot_capture_it(){
 let(root,c)=fixture("new-generation");let old=c.new_session(ticket(2,1)).unwrap();let old_rx=open(&c,&old,&root);complete(&old_rx,old.ticket());
 let next=c.new_session(ticket(2,2)).unwrap();let rx=open(&c,&next,&root);let v=complete(&rx,next.ticket());
 let hold=c.test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();
 let(tx,captured)=mpsc::sync_channel(1);c.send_for(&old,Command::Capture{ticket:old.ticket(),revision:v.revision,request:72,one:None,reply:tx}).unwrap();
 let retired=c.try_retire(&old,43).unwrap();drop(hold);ack(retired,&old,43);
 let DirectoryUpdate::Captured{result,..}=captured.recv_timeout(Duration::from_secs(20)).unwrap()else{panic!("capture refusal")};assert!(result.is_err());
 c.send_for(&next,Command::Page{ticket:next.ticket(),revision:v.revision,start:0}).unwrap();
 let end=Instant::now()+Duration::from_secs(20);loop{assert!(Instant::now()<end);if let Ok(DirectoryUpdate::Page{ticket,rows,..})=rx.recv_timeout(Duration::from_millis(100)){assert_eq!(ticket,next.ticket());assert_eq!(rows.len(),1);break}}
 ack(c.try_retire(&next,44).unwrap(),&next,44);
 // Identical Ticket is safe only with a newly allocated epoch, never old authority.
 let same=c.new_session(next.ticket()).unwrap();assert!(same.epoch()>next.epoch());let rx=open(&c,&same,&root);complete(&rx,same.ticket());assert!(c.send_for(&next,Command::Page{ticket:next.ticket(),revision:v.revision,start:0}).is_err());ack(c.try_retire(&same,45).unwrap(),&same,45);
}
#[test]
fn real_actor_recycles_more_than_32_distinct_sessions_without_historical_tombstones(){
 let(_root,c)=fixture("recycle");let mut retired=Vec::new();
 for session in 1..=96{let cap=c.new_session(ticket(session,1)).unwrap();ack(c.try_retire(&cap,session).unwrap(),&cap,session);retired.push(cap);}
 assert!(c.queued_opens.lock().unwrap().retire.active.is_empty());
 for cap in &retired{assert!(c.send_for(cap,Command::Anchor{ticket:cap.ticket(),row:None,index:0}).is_err());}
 let live=(200..232).map(|id|c.new_session(ticket(id,1)).unwrap()).collect::<Vec<_>>();assert!(c.new_session(ticket(233,1)).is_err());drop(live);assert!(c.new_session(ticket(234,1)).is_ok());
}
#[test]
fn cap_cross_client_foreign_ticket_and_zero_nonce_never_revoke_valid_authority(){
 let(root,a)=fixture("owner-a");let(_,b)=fixture("owner-b");let cap=a.new_session(ticket(3,1)).unwrap();let(tx,_rx)=mpsc::sync_channel(1);
 assert!(b.open_configured_for(&cap,root.clone(),None,Cancel::default(),tx,1,ViewOptions::default()).is_err());assert!(b.try_retire(&cap,46).is_err());
 assert!(a.send_for(&cap,Command::Anchor{ticket:ticket(3,2),row:None,index:0}).is_err());assert!(matches!(a.try_retire(&cap,0),Err(RetireError::Rejected(_))));
 assert!(a.send_for(&cap,Command::Close(3)).is_err());let rx=open(&a,&cap,&root);complete(&rx,cap.ticket());ack(a.try_retire(&cap,47).unwrap(),&cap,47);
}
#[test]
#[cfg(feature="experimental-compact-test-hooks")]
fn full_old_reply_retains_explicit_refusal_but_does_not_block_retire_ack(){
 let(root,c)=fixture("reply-full");let old=c.new_session(ticket(4,1)).unwrap();let rx=open(&c,&old,&root);let v=complete(&rx,old.ticket());
 let hold=c.test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();
 let(tx,out)=mpsc::sync_channel(1);tx.try_send(DirectoryUpdate::Captured{ticket:old.ticket(),request:99,result:Err("occupied".into())}).unwrap();
 c.send_for(&old,Command::CaptureSelection{ticket:old.ticket(),revision:v.revision,expected_selection_revision:v.selection_revision,request:100,one:None,reply:tx}).unwrap();
 let retired=c.try_retire(&old,48).unwrap();drop(hold);ack(retired,&old,48);
 let another=c.new_session(ticket(5,1)).unwrap();ack(c.try_retire(&another,49).unwrap(),&another,49);
 let DirectoryUpdate::Captured{request,..}=out.recv_timeout(Duration::from_secs(20)).unwrap()else{panic!("occupied")};assert_eq!(request,99);
 let DirectoryUpdate::Captured{request,result,..}=out.recv_timeout(Duration::from_secs(20)).unwrap()else{panic!("retire refusal")};assert_eq!(request,100);assert!(result.is_err());barrier(&c);
}
#[test]
#[cfg(feature="experimental-compact-test-hooks")]
fn full_control_lane_has_no_cap_revocation_or_nonce_side_effect(){
 let(_root,c)=fixture("control-full");let cap=c.new_session(ticket(6,1)).unwrap();let hold=c.test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();
 // The 32-active bound normally prevents a 33rd live caller. Inject ONLY queue
 // saturation, never a fake ACK or actor state, to exercise the typed Full edge.
 let mut receipts=Vec::new();{
  let mut q=c.queued_opens.lock().unwrap();for n in 1..=32{let(tx,rx)=mpsc::sync_channel(1);q.retire.pending.push_back(RetireRequest{cap:cap.inner.clone(),nonce:n,reply:tx});receipts.push(rx);}
 }
 assert!(matches!(c.try_retire(&cap,50),Err(RetireError::Full)));assert!(!cap.inner.revoked.load(Ordering::Acquire));
 {let mut q=c.queued_opens.lock().unwrap();q.retire.pending.clear();}drop(receipts);
 let rx=c.try_retire(&cap,50).unwrap();drop(hold);ack(rx,&cap,50);
}

#[test]
fn client_modes_never_admit_legacy_commands_into_cap_owned_actor(){
 let(root,scoped)=fixture("mode-scoped");let cap=scoped.new_session(ticket(7,1)).unwrap();
 let(tx,_rx)=mpsc::sync_channel(1);
 assert!(scoped.open_configured(cap.ticket(),root.clone(),None,Cancel::default(),tx.clone(),1,ViewOptions::default()).is_err());
 assert!(scoped.send(Command::Open{ticket:cap.ticket(),path:root.clone(),expected:None,cancel:Cancel::default(),reply:tx.clone()}).is_err());
 assert!(scoped.send(Command::Close(cap.ticket().session)).is_err());
 assert!(scoped.send_for(&cap,Command::Page{ticket:cap.ticket(),revision:0,start:0}).is_err());
 let cancelled=Cancel::default();cancelled.cancel();assert!(scoped.open_configured_for(&cap,root.clone(),None,cancelled,tx.clone(),1,ViewOptions::default()).is_err());
 let rx=open(&scoped,&cap,&root);complete(&rx,cap.ticket());
 assert!(scoped.open_configured_for(&cap,root.clone(),None,Cancel::default(),tx.clone(),1,ViewOptions::default()).is_err());
 ack(scoped.try_retire(&cap,51).unwrap(),&cap,51);
 assert!(scoped.send(Command::Open{ticket:cap.ticket(),path:root.clone(),expected:None,cancel:Cancel::default(),reply:tx}).is_err());
 assert!(scoped.send(Command::Close(cap.ticket().session)).is_err());
 let legacy=Client::start(root.parent().unwrap().join("legacy-cache")).unwrap();assert!(legacy.new_session(ticket(8,1)).is_err());
 let(tx,rx)=mpsc::sync_channel(64);assert!(legacy.open_configured(ticket(8,1),root.clone(),Some(fm_platform_windows::locate(&root).unwrap().id),Cancel::default(),tx,7,ViewOptions::default()).unwrap());
 let v=complete(&rx,ticket(8,1));assert_eq!(v.total,1);legacy.send(Command::Close(8)).unwrap();
}

#[test]
fn installed_panel_keeps_active_cap_accounting_after_callers_drop_cap(){
 let(root,c)=fixture("installed-owner");let cap=c.new_session(ticket(10,1)).unwrap();let rx=open(&c,&cap,&root);complete(&rx,cap.ticket());let epoch=cap.epoch();drop(cap);
 assert!(c.queued_opens.lock().unwrap().retire.active[&epoch].upgrade().is_some());
 assert!(c.new_session(ticket(10,1)).is_err());
 let other=(11..42).map(|session|c.new_session(ticket(session,1)).unwrap()).collect::<Vec<_>>();assert!(c.new_session(ticket(42,1)).is_err());drop(other);
 // Client destruction owns emergency actor teardown; this is not a forged retire cap.
}
#[test]
#[cfg(feature="experimental-compact-test-hooks")]
fn accepted_restore_retire_keeps_full_reply_and_new_panel_still_progresses(){
 for replacement in [false,true]{
 let(root,c)=fixture(if replacement{"accepted-restore-replace"}else{"accepted-restore"});let cap=c.new_session(ticket(50,1)).unwrap();let(tx,rx)=mpsc::sync_channel(4);
 assert!(c.open_configured_for(&cap,root.clone(),Some(fm_platform_windows::locate(&root).unwrap().id),Cancel::default(),tx.clone(),7,ViewOptions::default()).unwrap());let v=complete(&rx,cap.ticket());
 let(reply,memory_rx)=mpsc::sync_channel(1);c.send_for(&cap,Command::CaptureMemory{ticket:cap.ticket(),revision:Some(v.revision),request:111,fractional_ratio:0.,reply}).unwrap();
 let DirectoryUpdate::MemoryCaptured{result:Ok(memory),..}=memory_rx.recv_timeout(Duration::from_secs(20)).unwrap()else{panic!("real memory")};
 let gate=Arc::new(DispatchGate{entered:AtomicBool::new(false),released:AtomicBool::new(false)});c.queued_opens.lock().unwrap().retire.restore_hold=Some(gate.clone());let hold=DispatchHold{gate,wake:c.wake.clone()};
 c.send_for(&cap,Command::RestoreMemory{ticket:cap.ticket(),request:112,memory}).unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();
 while rx.try_recv().is_ok(){}
 for _ in 0..4{tx.try_send(DirectoryUpdate::OrderingPending{ticket:cap.ticket(),query_generation:7}).unwrap();}
 let retired=if replacement{None}else{Some(c.try_retire(&cap,52).unwrap())};
 // New generation in the same session must detach accepted Restore before legacy Close.
 let next=c.new_session(if replacement{ticket(50,2)}else{ticket(51,1)}).unwrap();let next_rx=open(&c,&next,&root);
 drop(hold);if let Some(retired)=retired{ack(retired,&cap,52)}complete(&next_rx,next.ticket());
 if replacement{ack(c.try_retire(&cap,52).unwrap(),&cap,52)}
 let end=Instant::now()+Duration::from_secs(20);loop{assert!(Instant::now()<end);match rx.recv_timeout(Duration::from_millis(100)){
  Ok(DirectoryUpdate::MemoryRestored{ticket,request,result})=>{assert_eq!(ticket,cap.ticket());assert_eq!(request,112);assert!(result.is_err());break},Ok(_)|Err(mpsc::RecvTimeoutError::Timeout)=>{},Err(e)=>panic!("{e}"),
 }}
 ack(c.try_retire(&next,53).unwrap(),&next,53);
 }
}

#[test]
#[cfg(feature="experimental-compact-test-hooks")]
fn dedicated_reply_full_matrix_never_blocks_handler_or_retirement_and_keeps_distinct_senders(){
 let(root,c)=fixture("dedicated-relays");let cap=c.new_session(ticket(60,1)).unwrap();let rx=open(&c,&cap,&root);let v=complete(&rx,cap.ticket());
 let mut outputs=Vec::new();
 // Two identical Capture request IDs intentionally have distinct reply endpoints.
 for kind in 0..4{let(tx,out)=mpsc::sync_channel(1);tx.try_send(DirectoryUpdate::OrderingPending{ticket:cap.ticket(),query_generation:7}).unwrap();
  let command=match kind{
   0|1=>Command::Capture{ticket:cap.ticket(),revision:u64::MAX,request:200,one:None,reply:tx},
   2=>Command::CaptureSelection{ticket:cap.ticket(),revision:u64::MAX,expected_selection_revision:v.selection_revision,request:201,one:None,reply:tx},
   _=>Command::CaptureMemory{ticket:cap.ticket(),revision:Some(u64::MAX),request:202,fractional_ratio:0.,reply:tx},
  };c.send_for(&cap,command).unwrap();outputs.push(out);
 }
 // FIFO marker proves each real handle path returned despite every caller inbox Full.
 barrier(&c);
 let hold=c.test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();
 let original_errors={let mut q=c.queued_opens.lock().unwrap();pump_scoped_relays(&mut q.retire);q.retire.relays.iter().map(|r|match r{ScopedRelay::Directory(r)=>match &r.pending{
  Some(DirectoryUpdate::Captured{result:Err(e),..}|DirectoryUpdate::MemoryCaptured{result:Err(e),..})=>e.clone(),_=>panic!("real invalid revision must already have failed"),
 },_=>panic!("expected Directory relay for capture/memory matrix")}).collect::<Vec<_>>()};assert_eq!(original_errors.len(),4);
 let retired=c.try_retire(&cap,61).unwrap();drop(hold);ack(retired,&cap,61);
 let next=c.new_session(ticket(61,1)).unwrap();let next_rx=open(&c,&next,&root);complete(&next_rx,next.ticket());
 for(kind,out)in outputs.into_iter().enumerate(){assert!(matches!(out.recv_timeout(Duration::from_secs(20)).unwrap(),DirectoryUpdate::OrderingPending{..}));
  match out.recv_timeout(Duration::from_secs(20)).unwrap(){
   DirectoryUpdate::Captured{ticket,request,result}=>{assert!(kind<3);assert_eq!(ticket,cap.ticket());assert_eq!(request,if kind<2{200}else{201});assert_eq!(result.unwrap_err(),original_errors[kind]);},
   DirectoryUpdate::MemoryCaptured{ticket,request,result,..}=>{assert_eq!(kind,3);assert_eq!(ticket,cap.ticket());assert_eq!(request,202);assert_eq!(result.unwrap_err(),original_errors[kind]);},_=>panic!("dedicated terminal refusal"),
  }
 }
 // Also exercise an error still inside the private receiver at revocation,
 // distinct from the real Full mailbox cases above (which already have pending).
 let(private,received)=mpsc::sync_channel(1);let(original,out)=mpsc::sync_channel(1);
 private.try_send(DirectoryUpdate::Captured{ticket:cap.ticket(),request:203,result:Err("original-private-error".into())}).unwrap();
 let mut state=RetireState::default();state.relays.push_back(ScopedRelay::Directory(DirectoryRelay{cap:cap.inner.clone(),original,rx:received,pending:None,kind:0,request:203,revision:0}));pump_scoped_relays(&mut state);
 let DirectoryUpdate::Captured{result,..}=out.try_recv().unwrap()else{panic!("private error")};assert_eq!(result.unwrap_err(),"original-private-error");assert!(state.relays.is_empty());
 ack(c.try_retire(&next,62).unwrap(),&next,62);
}

#[test]
#[cfg(feature="experimental-compact-test-hooks")]
fn dedicated_reply_admission_budget_is_per_request_and_recycles_after_delivery_or_disconnect(){
 let(root,c)=fixture("reply-budget");let cap=c.new_session(ticket(70,1)).unwrap();let rx=open(&c,&cap,&root);complete(&rx,cap.ticket());
 let mut outputs=Vec::new();
 for n in 0..SCOPED_REPLY_LIMIT{
  let(tx,out)=mpsc::sync_channel(1);tx.try_send(DirectoryUpdate::OrderingPending{ticket:cap.ticket(),query_generation:7}).unwrap();
  c.send_for(&cap,Command::Capture{ticket:cap.ticket(),revision:u64::MAX,request:n as u64,one:None,reply:tx}).unwrap();
  outputs.push(out);barrier(&c);
 }
 assert_eq!(c.queued_opens.lock().unwrap().retire.relays.len(),SCOPED_REPLY_LIMIT);
 let(tx,denied)=mpsc::sync_channel(1);assert!(c.send_for(&cap,Command::CaptureMemory{ticket:cap.ticket(),revision:Some(u64::MAX),request:999,fractional_ratio:0.,reply:tx}).is_err());
 assert!(matches!(denied.try_recv(),Err(mpsc::TryRecvError::Disconnected)));
 // Each accepted same-cap request has its own preserved endpoint and reservation.
 let delivered=outputs.remove(0);assert!(matches!(delivered.recv_timeout(Duration::from_secs(20)).unwrap(),DirectoryUpdate::OrderingPending{..}));
 let DirectoryUpdate::Captured{request,result,..}=delivered.recv_timeout(Duration::from_secs(20)).unwrap()else{panic!("accepted reply")};assert_eq!(request,0);assert!(result.is_err());
 drop(outputs);let end=Instant::now()+Duration::from_secs(20);loop{barrier(&c);if c.queued_opens.lock().unwrap().retire.relays.is_empty(){break}assert!(Instant::now()<end);thread::sleep(Duration::from_millis(1));}
 // Failed MAIN enqueue also does not consume a reply slot.
 let hold=c.test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();let mut markers=Vec::new();while let Ok(marker)=c.test_main_barrier(){markers.push(marker);}
 let(tx,_out)=mpsc::sync_channel(1);assert!(c.send_for(&cap,Command::Capture{ticket:cap.ticket(),revision:u64::MAX,request:1000,one:None,reply:tx}).is_err());assert!(c.queued_opens.lock().unwrap().retire.relays.is_empty());drop(hold);barrier(&c);
 let(tx,out)=mpsc::sync_channel(1);c.send_for(&cap,Command::Capture{ticket:cap.ticket(),revision:u64::MAX,request:1001,one:None,reply:tx}).unwrap();
 let DirectoryUpdate::Captured{request,result,..}=out.recv_timeout(Duration::from_secs(20)).unwrap()else{panic!("reused slot")};assert_eq!(request,1001);assert!(result.is_err());ack(c.try_retire(&cap,71).unwrap(),&cap,71);
}
