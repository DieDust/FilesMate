//! Real backend destination preparation tests, source-only until scheduled.
use super::*;
fn refused(runtime:&mut Runtime,id:NavigationId)->Error{
 let mut failure=None;spin("real preparation refusal",||match runtime.poll_navigation(&id){Err(e)=>{failure=Some(e);true},Ok(None)=>{runtime.poll_cleanup().unwrap();false},Ok(Some(_))=>panic!("invalid destination promoted")});
 spin("failed provisional retirement",||runtime.poll_cleanup().unwrap());failure.unwrap()
}
#[test]
fn prepared_missing_and_wrong_identity_preserve_old_wire_selection_and_capture(){
 let f=Fixture::new("prepared-native-refusal");f.write("keep.txt");let(mut runtime,_)=f.start(Decision::ExplicitRebuild,"directory-1");
 let rx=search(&mut runtime,&f);let v=view(&mut runtime,&rx,|v|matches!(v.state,LoadState::Complete));send(&mut runtime,DirectoryCommand::Select{ticket:v.ticket,revision:v.revision,selection:SelectionCommand::All,primary:None}).unwrap();let v=view(&mut runtime,&rx,|v|v.selected==1);let before=capture(&mut runtime,&v,v.selection_revision).unwrap();let identity=runtime.routes[&v.ticket.session].identity.clone();let wire=runtime.routes[&v.ticket.session].wire;
 let child=f.root.path.join("child");std::fs::create_dir(&child).unwrap();let child_id=fm_platform_windows::locate(&child).unwrap();let mut wrong=child_id.id;wrong.object^=1;
 for(path,expected)in [(f.root.path.join("missing"),None),(child,Some(wrong))]{
  let(tx,target)=mpsc::sync_channel(1);let id=runtime.open_directory(Ticket{generation:2,..v.ticket},path,expected,Cancel::default(),tx,2,ViewOptions::default()).unwrap().unwrap();
  assert!(Arc::ptr_eq(&identity,&runtime.routes[&v.ticket.session].identity));let _error=refused(&mut runtime,id);assert!(target.try_recv().is_err());assert_eq!(runtime.routes[&v.ticket.session].wire,wire);assert_eq!(capture(&mut runtime,&v,v.selection_revision).unwrap(),before);assert_eq!(page(&mut runtime,&rx,&v).len(),1);
 }
 close(&mut runtime,&f);drain(&mut runtime);
}
#[test]
fn prepared_real_ready_cancellation_cannot_promote_or_publish_target(){
 let f=Fixture::new("prepared-cancel");f.write("keep.txt");let(mut runtime,_)=f.start(Decision::ExplicitRebuild,"directory-1");let rx=search(&mut runtime,&f);let old=view(&mut runtime,&rx,|v|matches!(v.state,LoadState::Complete));let identity=runtime.routes[&old.ticket.session].identity.clone();
 let cancel=Cancel::default();let(tx,target)=mpsc::sync_channel(1);let id=runtime.open_directory(Ticket{generation:2,..old.ticket},f.root.path.clone(),Some(f.root.id),cancel.clone(),tx,2,ViewOptions::default()).unwrap().unwrap();
 // Observe the genuine one-shot native Ready without promotion. No synthetic
 // native receipt is constructed; preserve its identity in the same reservation.
 let n=runtime.navigations.get_mut(&id.nonce).unwrap();let ReadyReply::Directory(ready)=&n.ready else{panic!()};let actual=ready.recv_timeout(Duration::from_secs(30)).unwrap().unwrap();assert_eq!(actual.ticket,n.route.wire);assert_eq!(actual.nonce,n.nonce);assert_eq!(actual.root,f.root);n.prepared=Some(actual.root);
 cancel.cancel();let _=refused(&mut runtime,id);assert!(target.try_recv().is_err());assert!(Arc::ptr_eq(&identity,&runtime.routes[&old.ticket.session].identity));assert_eq!(page(&mut runtime,&rx,&old).len(),1);close(&mut runtime,&f);drain(&mut runtime);
}
#[test]
fn prepared_commit_requires_actual_ack_and_projection_release_even_when_ui_full(){
 let f=Fixture::new("prepared-release");f.write("keep.txt");let(mut runtime,_)=f.start(Decision::ExplicitRebuild,"directory-1");
 let(tx,rx)=mpsc::sync_channel(1);let destination=tx.clone();let logical=ticket();let id=runtime.open_directory(logical,f.root.path.clone(),Some(f.root.id),Cancel::default(),tx,1,ViewOptions::default()).unwrap().unwrap();
 let mut lease=None;spin("promotion without UI output",||{lease=runtime.poll_navigation(&id).unwrap();runtime.poll_cleanup().unwrap();assert!(rx.try_recv().is_err());lease.is_some()});let lease=lease.unwrap();assert_eq!(lease.ticket(),logical);assert_ne!(runtime.routes[&logical.session].wire.session,logical.session);
 runtime.release_projection(&lease).unwrap();let v=view(&mut runtime,&rx,|v|matches!(v.state,LoadState::Complete));assert_eq!(v.ticket,logical);
 // A genuinely Full projection mailbox does not block priority retirement.
 match destination.try_send(DirectoryUpdate::Captured{ticket:logical,request:0,result:Err("owned full UI marker".into())}){Ok(())|Err(mpsc::TrySendError::Full(_))=>{},Err(e)=>panic!("{e}")};
 runtime.send(&lease,DirectoryCommand::Page{ticket:logical,revision:v.revision,start:0}).unwrap();spin("real output retained behind full UI",||{runtime.poll_cleanup().unwrap();runtime.routes[&logical.session].output.pending.is_some()});
 runtime.close_panel(&lease).unwrap();spin("native retire independent of UI",||runtime.poll_cleanup().unwrap());assert!(runtime.routes.is_empty());close(&mut runtime,&f);drain(&mut runtime);
}
#[test]
fn prepared_nonce_mismatch_rejects_real_ready_without_touching_old_route(){
 let f=Fixture::new("prepared-nonce");f.write("keep.txt");let(mut runtime,_)=f.start(Decision::ExplicitRebuild,"directory-1");let rx=search(&mut runtime,&f);let v=view(&mut runtime,&rx,|v|matches!(v.state,LoadState::Complete));let identity=runtime.routes[&v.ticket.session].identity.clone();
 let(tx,target)=mpsc::sync_channel(1);let id=runtime.open_directory(Ticket{generation:2,..v.ticket},f.root.path.clone(),Some(f.root.id),Cancel::default(),tx,2,ViewOptions::default()).unwrap().unwrap();runtime.navigations.get_mut(&id.nonce).unwrap().nonce+=1;
 let _=refused(&mut runtime,id);assert!(target.try_recv().is_err());assert!(Arc::ptr_eq(&identity,&runtime.routes[&v.ticket.session].identity));assert_eq!(page(&mut runtime,&rx,&v).len(),1);close(&mut runtime,&f);drain(&mut runtime);
}


// Pure relay protocol checks: these do not stand in for native completion tests.
#[test]
fn cancelled_direct_relay_waits_for_real_first_error_instead_of_synthesizing_early(){
 let logical=ticket();let wire=Ticket{session:logical.session+1,..logical};let(original,received)=mpsc::sync_channel(1);let(backend,rx)=mpsc::sync_channel(1);let cancel=Cancel::default();
 let mut reply=DirectReply{wire:wire.session,ticket:logical,kind:DirectKind::Captured(88),pipe:DirectPipe::Update(original,rx),mapping:crate::compact_wire::Mapping::new(logical,wire).unwrap(),cancel:cancel.clone(),value:None};
 cancel.cancel();assert!(!reply.poll());assert!(matches!(received.try_recv(),Err(TryRecvError::Empty)));
 backend.try_send(DirectoryUpdate::Captured{ticket:wire,request:88,result:Err("actual first backend failure".into())}).unwrap();assert!(reply.poll());
 assert!(matches!(received.try_recv().unwrap(),DirectoryUpdate::Captured{ticket,request:88,result:Err(e)}if ticket==logical&&e=="actual first backend failure"));
}
#[test]
fn full_retained_restore_success_is_revoked_at_delivery_but_original_error_survives(){
 for first_error in [false,true]{
  let logical=ticket();let wire=Ticket{session:logical.session+1,..logical};let(destination,rx)=mpsc::sync_channel(1);destination.try_send(DirectoryUpdate::Captured{ticket:logical,request:0,result:Err("owned Full marker".into())}).unwrap();let(backend,source)=mpsc::sync_channel(1);
  let mut output=Runtime::output(logical,wire,destination,source).unwrap();output.released=true;output.restores.push_back(89);
  let result=if first_error{Err("original restore failure".into())}else{Ok(MemoryRestoreSummary{selected:0,wanted_selected:0,expanded:0,wanted_expanded:0,notice:String::new()})};
  backend.try_send(DirectoryUpdate::MemoryRestored{ticket:wire,request:89,result}).unwrap();output.poll(logical,false);assert!(output.pending.is_some());assert_eq!(output.restores.len(),1);rx.try_recv().unwrap();
  output.poll(logical,true);let DirectoryUpdate::MemoryRestored{result:Err(message),..}=rx.try_recv().unwrap()else{panic!("retired successful restore cannot be delivered")};
  assert_eq!(message,if first_error{"original restore failure"}else{"route retired before restore completion delivery"});assert!(output.restores.is_empty());
 }
}
#[cfg(feature="experimental-compact-test-hooks")]
#[test]
fn cancel_after_real_commit_enqueue_waits_for_retire_ack_without_replacing_old_route(){
 let f=Fixture::new("prepared-commit-cancel");f.write("keep.txt");let(mut runtime,_)=f.start(Decision::ExplicitRebuild,"directory-1");let rx=search(&mut runtime,&f);let old=view(&mut runtime,&rx,|v|matches!(v.state,LoadState::Complete));let identity=runtime.routes[&old.ticket.session].identity.clone();
 let cancel=Cancel::default();let(tx,target)=mpsc::sync_channel(1);let next=Ticket{generation:2,..old.ticket};let id=runtime.open_directory(next,f.root.path.clone(),Some(f.root.id),cancel.clone(),tx,2,ViewOptions::default()).unwrap().unwrap();
 let n=runtime.navigations.get_mut(&id.nonce).unwrap();let ReadyReply::Directory(ready)=&n.ready else{panic!()};let actual=ready.recv_timeout(Duration::from_secs(30)).unwrap().unwrap();assert_eq!(actual.ticket,n.route.wire);assert_eq!(actual.nonce,n.nonce);assert_eq!(actual.root,f.root);n.prepared=Some(actual.root);
 let hold=runtime.directory.as_ref().unwrap().test_hold_dispatch().unwrap();hold.wait_entered(Duration::from_secs(5)).unwrap();
 assert!(runtime.poll_navigation(&id).unwrap().is_none());assert!(runtime.navigations[&id.nonce].commit.is_some());cancel.cancel();assert!(runtime.poll_navigation(&id).unwrap().is_none());assert!(runtime.cancelled_navigations.contains_key(&id.nonce));assert!(!runtime.poll_cleanup().unwrap());
 assert!(Arc::ptr_eq(&identity,&runtime.routes[&old.ticket.session].identity));assert_eq!(page(&mut runtime,&rx,&old).len(),1);
 let(tx,_)=mpsc::sync_channel(1);assert!(runtime.open_directory(next,f.root.path.clone(),Some(f.root.id),Cancel::default(),tx,2,ViewOptions::default()).is_err());assert!(target.try_recv().is_err());drop(hold);
 spin("actual prepared retirement ACK",||runtime.poll_cleanup().unwrap());let error=runtime.poll_navigation(&id).err().expect("cancelled promotion must not report success");assert!(error.to_string().contains("retirement acknowledged"));assert!(runtime.failure.is_none());
 let(tx,new_output)=mpsc::sync_channel(64);let fresh=settled_directory(&mut runtime,next,f.root.path.clone(),Some(f.root.id),Cancel::default(),tx,2,ViewOptions::default()).unwrap().unwrap();assert_eq!(fresh.ticket(),next);view(&mut runtime,&new_output,|v|v.ticket==next&&matches!(v.state,LoadState::Complete));close(&mut runtime,&f);drain(&mut runtime);
}
