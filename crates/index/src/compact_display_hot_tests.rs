//! Real Actor display calls, SQL differential and delayed-delivery invalidation.
use super::*;
use filesmate_compact_index_slice::sorted_query::Selector;
#[test]fn display_hot_total_ordinals_and_selected_match_original_sql(){
 let trace=crate::compact_runtime_router::hot_diagnostics::capture();
 let(_f,mut a,rx,v)=ready("hot-paired",17);
 let v=select(&mut a,&rx,&v,SelectionCommand::All);
 let p=a.panels.remove(&ticket().session).unwrap();
 let original=a.query_with_cancel(&p.request,p.cancel.clone()).unwrap();
 let hot=a.try_display_read(&p.request,p.cancel.clone(),p.token.as_ref(),None).unwrap().expect("actual hot total path");
 assert_eq!(hot.page.total,original.total);assert_eq!(hot.page.ids,original.ids);assert_eq!(hot.page.entries,original.entries);
 let sql=a.resolve_members(&p,Selector::Ordinals{start:0,end:17},MAX_PAGE,false).unwrap();
 let (fast,seal)=a.resolve_display_page(&p,0,17).unwrap();assert!(seal.is_some());
 assert_eq!(fast.total,sql.total);assert_eq!(fast.entries.len(),sql.entries.len());
 for(x,y)in fast.entries.iter().zip(&sql.entries){assert_eq!(x.ordinal,y.ordinal);assert_eq!(x.id,y.id);assert_eq!(x.entry,y.entry);}
 let expected=sql.entries.iter().map(|m|(m.id,m.entry.clone())).collect::<Vec<_>>();
 a.panels.insert(ticket().session,p);
 let output=rows(&mut a,&rx,&v);assert_eq!(output.len(),expected.len());
 for(r,(id,e))in output.iter().zip(expected){assert_eq!(r.id,id);assert_eq!(r.entry,e);assert!(r.selected);}
 let kinds=trace.kinds();use crate::compact_runtime_router::hot_diagnostics::Kind;
 assert!(kinds.contains(&Kind::ComputedHot));assert!(kinds.contains(&Kind::DeliveredView));assert!(kinds.contains(&Kind::DeliveredPage));
}
#[test]fn display_hot_full_pending_page_revalidates_after_partial(){
 let trace=crate::compact_runtime_router::hot_diagnostics::capture();
 let(_f,mut a,_rx,v)=ready("hot-page-full",3);let(tx,rx)=mpsc::sync_channel(1);
 tx.try_send(DirectoryUpdate::Error{ticket:ticket(),message:"owned blocker".into()}).unwrap();
 a.panels.get_mut(&ticket().session).unwrap().reply=tx;
 a.page(ticket(),v.revision,0);assert_eq!(a.pending.len(),1);
 let before=trace.kinds();use crate::compact_runtime_router::hot_diagnostics::Kind;assert!(before.contains(&Kind::FullPage));assert!(!before.contains(&Kind::DeliveredPage));
 a.ordinary_change();assert!(matches!(a.state,LoadState::Partial(_)));
 assert!(matches!(rx.try_recv().unwrap(),DirectoryUpdate::Error{..}));
 let mut pending=std::mem::take(&mut a.pending);pending.flush_one_display(|f|a.check_queued_display(f));a.pending=pending;
 assert!(matches!(rx.recv_timeout(Duration::from_secs(2)).unwrap(),DirectoryUpdate::PageDeferred{ticket:t,revision:r,start:0}if t==ticket()&&r==v.revision));
 assert_eq!(a.pending.len(),0);let after=trace.kinds();assert!(after.contains(&Kind::RejectedPage));assert!(!after.contains(&Kind::DeliveredPage));
}
#[test]fn display_hot_full_pending_view_never_sends_after_panel_cancel(){
 let trace=crate::compact_runtime_router::hot_diagnostics::capture();
 let(_f,mut a,_rx,_v)=ready("hot-view-full",3);let(tx,rx)=mpsc::sync_channel(1);
 tx.try_send(DirectoryUpdate::Error{ticket:ticket(),message:"owned blocker".into()}).unwrap();
 a.panels.get_mut(&ticket().session).unwrap().reply=tx;a.dirty=true;a.publish_views();
 let p=a.panels.get(&ticket().session).unwrap();assert!(p.pending_view.is_some());assert!(p.pending_view_fence.is_some());p.cancel.cancel();
 let before=trace.kinds();use crate::compact_runtime_router::hot_diagnostics::Kind;assert!(before.contains(&Kind::FullView));
 assert!(matches!(rx.try_recv().unwrap(),DirectoryUpdate::Error{..}));a.flush_status();
 assert!(!matches!(rx.try_recv(),Ok(DirectoryUpdate::View(_))));assert!(a.panels.get(&ticket().session).unwrap().pending_view.is_none());let after=trace.kinds();assert!(after.contains(&Kind::RejectedView));assert!(!after.contains(&Kind::DeliveredView));
}

#[test]fn display_hot_two_real_panels_cancel_one_keeps_other_page_and_same_generation(){
 let(f,mut a,rx,v)=ready("hot-two-panels",5);let first_cancel=a.panels.get(&ticket().session).unwrap().cancel.clone();
 let other=Ticket{session:ticket().session+1,..ticket()};let(tx,rx2)=mpsc::sync_channel(RESPONSE_QUEUE);
 a.command(Command::Search{ticket:other,path:f.root.path.clone(),expected:Some(f.root.id),scope:Scope::Subtree,options:ViewOptions{query:Some(String::new()),..Default::default()},query_generation:18,cancel:Cancel::default(),reply:tx});
 a.publish_views();let v2=view(&rx2,|s|matches!(s,LoadState::Complete|LoadState::Empty));
 let first_latest=view(&rx,|s|matches!(s,LoadState::Complete|LoadState::Empty));assert!(first_latest.revision>v.revision);
 let p=a.panels.remove(&other.session).unwrap();let seal=a.try_display_read(&p.request,p.cancel.clone(),p.token.as_ref(),None).unwrap().unwrap().fence(&p);a.panels.insert(other.session,p);
 first_cancel.cancel();assert!(a.check_queued_display(&seal).is_ok());
 a.page(other,v2.revision,0);let DirectoryUpdate::Page{ticket:t,rows,..}=rx2.recv_timeout(Duration::from_secs(2)).unwrap()else{panic!("other panel page")};assert_eq!(t,other);assert_eq!(rows.len(),5);
 assert!(a.check_queued_display(&seal).is_ok());
 // The cancelled panel must not deliver a newly requested successful page.
 while rx.try_recv().is_ok(){}assert_eq!(a.panels.get(&ticket().session).unwrap().revision,first_latest.revision);a.page(ticket(),first_latest.revision,0);assert!(rx.try_recv().is_err());
}

#[test]fn display_hot_nonzero_window_subpage_and_changed_full_event_are_exact(){
 let(_f,mut a,rx,v)=ready("hot-offset-page",20);let _=select(&mut a,&rx,&v,SelectionCommand::All);
 let options=ViewOptions{query:Some(String::new()),query_offset:3,..Default::default()};
 a.command(Command::Directory(DirectoryCommand::Options{ticket:ticket(),query_generation:18,options:options.clone()}));a.publish_views();let v=view(&rx,|_|true);
 let p=a.panels.remove(&ticket().session).unwrap();assert_eq!(p.request.offset,3);
 let sql=a.resolve_members(&p,Selector::Ordinals{start:5,end:20},MAX_PAGE,false).unwrap();let(hot,display)=a.resolve_display_page(&p,5,20).unwrap();
 assert_eq!(hot.total,sql.total);assert_eq!(hot.entries.len(),15);
 for(x,y)in hot.entries.iter().zip(&sql.entries){assert_eq!(x.id,y.id);assert_eq!(x.entry,y.entry);assert_eq!(x.ordinal,y.ordinal);}
 let selected=a.selected_page_ids(&p,hot.entries.iter().map(|m|m.id.0).collect()).unwrap();assert_eq!(selected.len(),15);
 let make_rows=||{let mut rows=framed_rows(CandidatePage{total:sql.total,ids:sql.entries.iter().map(|m|m.id.0).collect(),entries:sql.entries.iter().map(|m|m.entry.clone()).collect()}).unwrap();for r in &mut rows{r.selected=selected.contains(&r.id.0);}rows};
 let fence=display.unwrap().fence_for_page(&p,2);
 let event=DirectoryUpdate::Page{ticket:ticket(),revision:v.revision,query_generation:18,start:2,rows:make_rows()};fence.validate_page_event(&event).unwrap();
 let wrong=DirectoryUpdate::Page{ticket:ticket(),revision:v.revision,query_generation:18,start:3,rows:make_rows()};assert!(fence.validate_page_event(&wrong).is_err());
 a.panels.insert(ticket().session,p);a.page(ticket(),v.revision,2);
 let DirectoryUpdate::Page{start:2,rows,..}=rx.recv_timeout(Duration::from_secs(2)).unwrap()else{panic!("nonzero Page")};assert_eq!(rows.len(),15);for(r,m)in rows.iter().zip(&sql.entries){assert_eq!(r.id,m.id);assert_eq!(r.entry,m.entry);assert!(r.selected);}
 let(tx,out)=mpsc::sync_channel(1);tx.try_send(DirectoryUpdate::Error{ticket:ticket(),message:"blocker".into()}).unwrap();
 let mut pending=std::mem::take(&mut a.pending);pending.emit_display(&tx,event,fence,|f|a.check_queued_display(f));a.pending=pending;assert_eq!(a.pending.len(),1);
 a.command(Command::Directory(DirectoryCommand::Options{ticket:ticket(),query_generation:19,options}));
 assert!(matches!(out.try_recv().unwrap(),DirectoryUpdate::Error{..}));let mut pending=std::mem::take(&mut a.pending);pending.flush_one_display(|f|a.check_queued_display(f));a.pending=pending;
 assert!(matches!(out.recv_timeout(Duration::from_secs(2)).unwrap(),DirectoryUpdate::Error{ticket:t,..}if t==ticket()));assert_eq!(a.pending.len(),0);
}

#[test]fn display_hot_real_select_commit_unknown_rejects_both_full_output_queues(){
 use crate::capacity_vfs::faults;
 let(_f,mut a,rx,v)=ready("hot-actor-native-unknown",3);
 // Create the real selection owner before arming a fault in the later mutation.
 let selected=select(&mut a,&rx,&v,SelectionCommand::Index{index:0,toggle:false});assert_eq!(selected.selected,1);
 let(tx,out)=mpsc::sync_channel(1);tx.try_send(DirectoryUpdate::Error{ticket:ticket(),message:"owned blocker".into()}).unwrap();
 a.panels.get_mut(&ticket().session).unwrap().reply=tx;a.dirty=true;a.publish_views();
 let p=a.panels.get(&ticket().session).unwrap();let current=p.revision;assert!(current>selected.revision);assert!(p.pending_view.is_some());let view_fence=p.pending_view_fence.clone().expect("real fenced pending View");
 a.check_queued_display(&view_fence).unwrap();a.page(ticket(),current,0);
 assert_eq!(a.pending.len(),1);assert!(matches!(a.pending.iter().next().unwrap().1,DirectoryUpdate::Page{revision,..}if *revision==current));
 let cap=a.session.capability().unwrap();let old=a.session.with_source(&cap,|s,_|Ok(s.publisher.grant_test_snapshot().unwrap())).unwrap();assert!(old.is_current());
 let cache=a.cache.clone();let target=cache.join("compact-r6.sqlite-wal");let exact=target.canonicalize().unwrap();
 let fault=faults::arm(faults::FaultSpec{owned_root:cache,target,point:faults::Point::SyncBefore,phase:crate::guarded_sql::IoPhase::Commit,nth:1}).unwrap();
 // This is the ordinary public command, through disk_call and Publisher's mapper.
 a.command(Command::Directory(DirectoryCommand::Select{ticket:ticket(),revision:current,selection:SelectionCommand::All,primary:None}));
 let first=match &a.state{LoadState::Failed(message)=>message.clone(),other=>panic!("native fault did not stop Actor: {other:?}")};
 assert!(a.stopped);assert!(a.session.release_requested());assert!(!old.is_current());
 assert!(first.contains("phase: Commit")&&first.contains("end: Unknown")&&first.contains("native: Some"),"original native transaction failure: {first}");
 let receipt=fault.receipt();assert_eq!(receipt.phase,"Commit");assert_eq!(receipt.injected_errors,1);assert_eq!(receipt.selected_calls,1);assert_eq!(receipt.actual_path,Some(exact));assert_eq!(receipt.returned_code,Some(rusqlite::ffi::SQLITE_IOERR_FSYNC));assert!(!receipt.delegate_called);
 // Both queues are still Full. Their old successes must turn into the same
 // terminal error before any receiver space becomes available.
 a.flush_status();assert!(a.panels.get(&ticket().session).unwrap().pending_view.is_none());assert_eq!(a.panels.get(&ticket().session).unwrap().pending_error.as_ref(),Some(&first));
 let n=a.pending.len();let mut pending=std::mem::take(&mut a.pending);for _ in 0..n{pending.flush_one_display(|f|a.check_queued_display(f));}a.pending=pending;
 for(_,event)in a.pending.iter(){assert!(matches!(event,DirectoryUpdate::Error{ticket:t,message}if *t==ticket()&&message==&first));}
 a.flush_status();assert_eq!(a.panels.get(&ticket().session).unwrap().pending_error.as_ref(),Some(&first));
 assert!(matches!(out.try_recv().unwrap(),DirectoryUpdate::Error{message,..}if message=="owned blocker"));
 let mut errors=0;for _ in 0..8{let mut pending=std::mem::take(&mut a.pending);pending.flush_one_display(|f|a.check_queued_display(f));a.pending=pending;a.flush_status();while let Ok(event)=out.try_recv(){match event{DirectoryUpdate::Error{ticket:t,message}=>{assert_eq!(t,ticket());assert_eq!(message,first);errors+=1},other=>panic!("old success after native Unknown: {other:?}")}}}
 assert!(errors>=2);assert_eq!(a.pending.len(),0);assert!(a.panels.get(&ticket().session).unwrap().pending_error.is_none());
 assert_eq!(serde_json::to_value(fault.receipt()).unwrap(),serde_json::to_value(receipt).unwrap(),"terminal delivery may not repeat native IO");
}

#[test]fn display_hot_diagnostics_full_retry_and_disconnect_are_not_sent(){
 use crate::compact_runtime_router::hot_diagnostics::{capture,Kind};
 let trace=capture();let(_f,mut a,_rx,v)=ready("hot-diagnostic-retry",3);let _=trace.records();
 let(tx,rx)=mpsc::sync_channel(1);tx.try_send(DirectoryUpdate::Error{ticket:ticket(),message:"blocker".into()}).unwrap();
 a.panels.get_mut(&ticket().session).unwrap().reply=tx;a.page(ticket(),v.revision,0);
 let before=trace.records();let full=before.iter().find(|(kind,_)|*kind==Kind::FullPage).unwrap().1;
 assert!(!before.iter().any(|(k,_)|*k==Kind::DeliveredPage));rx.try_recv().unwrap();
 let mut pending=std::mem::take(&mut a.pending);pending.flush_one_display(|f|a.check_queued_display(f));a.pending=pending;
 assert!(matches!(rx.try_recv().unwrap(),DirectoryUpdate::Page{..}));let after=trace.records();
 assert_eq!(after.iter().filter(|(k,_)|*k==Kind::DeliveredPage).map(|(_,id)|*id).collect::<Vec<_>>(),vec![full]);
 drop(rx);a.page(ticket(),v.revision,0);let disconnected=trace.records();
 assert!(disconnected.iter().any(|(k,_)|*k==Kind::DisconnectedPage));assert!(!disconnected.iter().any(|(k,_)|*k==Kind::DeliveredPage));
}
