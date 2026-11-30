//! Real Actor/guarded storage fixtures. No runtime/performance claim before execution.
use super::*;
// This helper is only for the four explicitly injected/held negative cases.
// All other tests retain the shared wait() fail-fast-on-unexpected-Error contract.
fn expected_error(rx:&Receiver<DirectoryUpdate>,expected:&str,os32:bool){
 let end=Instant::now()+Duration::from_secs(20);let mut recent=std::collections::VecDeque::with_capacity(4);
 loop{
  assert!(Instant::now()<end,"expected error deadline expected={expected:?} recent={recent:?}");
  let event=rx.recv_timeout(end.saturating_duration_since(Instant::now())).unwrap_or_else(|e|panic!("expected error receive failed: {e:?} expected={expected:?} recent={recent:?}"));
  if let DirectoryUpdate::Error{ticket:actual,message}=&event{
   assert_eq!(*actual,ticket());
   if os32{assert!(message.ends_with("(os error 32)"),"wrong root-writer refusal: {message:?}");}
   else{assert_eq!(message,expected,"wrong expected error");}
   return
  }
  if recent.len()==4{recent.pop_front();}recent.push_back(format!("{event:?}"));
 }
}

fn queries()->usize{super::super::super::total_binding::FULL_QUERIES.with(|n|n.get())}
fn hits(a:&Actor)->usize{a.panels[&ticket().session].total_binding.as_ref().unwrap().hits.load(Ordering::Relaxed)}
#[test]fn total_binding_selection_reuses_verified_total_and_page_stays_complete(){
 let(_f,mut a,rx,v)=ready("s5-selection",3);let before=queries();
 let v=select(&mut a,&rx,&v,SelectionCommand::All);assert_eq!((v.total,v.selected),(3,3));assert_eq!(queries(),before);assert_eq!(hits(&a),1);
 let request=a.panels[&ticket().session].request.clone();let full=a.query_with_cancel(&request,Cancel::default()).unwrap();assert_eq!(full.total,v.total);assert_eq!(full.entries.len(),3);
 let page=rows(&mut a,&rx,&v);assert_eq!(page.len(),3);assert!(page.iter().all(|r|r.selected));
 let before=queries();let mut options=a.panels[&ticket().session].options.clone();options.query_offset=1;
 a.command(Command::Directory(DirectoryCommand::Options{ticket:ticket(),query_generation:18,options}));assert!(a.panels[&ticket().session].total_binding.is_none());a.publish_views();let v=view(&rx,|_|true);assert_eq!(v.total,3);assert!(queries()>before);
}
#[test]fn total_binding_all_request_fields_and_calendar_are_exact(){
 let(_f,a,_rx,_v)=ready("s5-request",1);let q=a.panels[&ticket().session].request.clone();assert!(q.same_total_request(&q));
 let mut variants=Vec::new();let mut x=q.clone();x.offset+=1;variants.push(x);let mut x=q.clone();x.limit-=1;variants.push(x);
 let mut x=q.clone();x.sort.descending=!x.sort.descending;variants.push(x);let mut x=q.clone();x.show_hidden=!x.show_hidden;variants.push(x);
 let mut x=q.clone();x.filter.push('x');variants.push(x);let mut x=q.clone();x.include_executables=!x.include_executables;variants.push(x);
 let mut x=q.clone();x.directory.push("other");variants.push(x);let mut x=q.clone();x.hidden.push(FileId{volume:7,object:9});variants.push(x);
 let mut x=q.clone();x.query.text.push('x');variants.push(x);let mut x=q.clone();x.calendar=None;variants.push(x);
 for x in variants{assert!(!q.same_total_request(&x));}
 // The captured calendar is not re-read on each View, including across wall-clock changes.
 let saved=q.clone();assert!(q.same_total_request(&saved));
}
#[test]fn total_binding_root_writer_rejected_then_full_query_recovers(){
 use std::os::windows::fs::OpenOptionsExt;
 let(f,mut a,rx,_v)=ready("s5-root-admission",1);
 let writer=std::fs::OpenOptions::new().access_mode(0x40000000).share_mode(7).custom_flags(0x02000000|0x00200000).open(&f.root.path).unwrap();
 // Synthetic selection revision isolates cache-hit admission without performing a
 // selection SQL read that would itself correctly reject the competing writer.
 a.panels.get_mut(&ticket().session).unwrap().selection.revision+=1;a.dirty=true;let before=queries();a.publish_views();
 expected_error(&rx,"sharing violation os32",true);assert_eq!(queries(),before);assert!(a.panels[&ticket().session].total_binding.is_none());
 drop(writer);a.dirty=true;a.publish_views();assert_eq!(view(&rx,|_|true).total,1);assert!(queries()>before);
}
#[test]fn total_binding_failed_first_page_never_commits_binding(){
 let(_f,mut a,rx,_v)=ready("s5-error",1);let p=a.panels.get_mut(&ticket().session).unwrap();p.total_binding=None;p.request.limit=0;a.dirty=true;a.publish_views();
 expected_error(&rx,"Page limit exceeds production MAX_PAGE",false);assert!(a.panels[&ticket().session].total_binding.is_none());
 a.panels.get_mut(&ticket().session).unwrap().request.limit=MAX_PAGE;a.dirty=true;let before=queries();a.publish_views();assert_eq!(view(&rx,|_|true).total,1);assert!(queries()>before);
}
#[test]fn total_binding_cancel_and_terminal_owner_never_reuse(){
 for terminal in [false,true]{let(_f,mut a,rx,_v)=ready(if terminal{"s5-stop"}else{"s5-cancel"},1);let cap=a.session.capability().unwrap();
  if terminal{a.session.with_source(&cap,|s,_|{s.publisher.stop_store_for_read_test();Ok(())}).unwrap();}
  else{a.panels[&ticket().session].cancel.cancel();}
  a.panels.get_mut(&ticket().session).unwrap().selection.revision+=1;a.dirty=true;a.publish_views();assert!(a.panels[&ticket().session].total_binding.is_none());
  if terminal{assert!(a.stopped&&a.session.release_requested());expected_error(&rx,"Admission(\"Compact session owner stopped before read\")",false);}
 }
}
#[test]fn total_binding_reopened_owner_and_new_generation_miss(){
 let(f,mut a,_rx,_v)=ready("s5-reopen",1);let old=a.current_query_token().unwrap().unwrap();
 a.build_paused=true;a.session.request_release();a.dirty=true;a.publish_views();assert!(a.panels[&ticket().session].total_binding.is_none());pump(&mut a,|a|a.session.is_released());
 f.gate.store(true,Ordering::Release);a.build_paused=false;a.requested=Some(Start::Automatic);a.rescan_after=Instant::now();a.maintenance_after=Instant::now();a.release_and_resume();
 let fresh=a.current_query_token().unwrap().unwrap();assert_ne!(old,fresh);let cap=a.session.capability().unwrap();
 assert!(a.session.with_source(&cap,|s,_|Ok(s.publisher.admit_cached_total(&old))).unwrap().is_err());f.gate.store(false,Ordering::Release);
}

#[test]fn total_binding_cache_and_source_cancellation_invalidate_before_display(){
 for cache in [false,true]{let(_f,mut a,_rx,_v)=ready(if cache{"s5-cache-pause"}else{"s5-source-pause"},1);
  let cap=a.session.capability().unwrap();a.session.with_source(&cap,|s,cancel|{if cache{s.cache_guard.cancel.cancel()}else{cancel.cancel()}Ok(())}).unwrap();
  a.panels.get_mut(&ticket().session).unwrap().selection.revision+=1;a.dirty=true;a.publish_views();assert!(a.panels[&ticket().session].total_binding.is_none());
 }
}
#[test]fn total_binding_actual_query_variants_compare_full_page_and_captured_days(){
 let(_f,mut a,rx,_v)=ready("s5-matrix",3);
 for (i,text) in ["","item-0000","missing","dm:today OR name:item-0000"].into_iter().enumerate(){
  let options=ViewOptions{query:Some(text.into()),query_extended:i==3,..Default::default()};
  a.command(Command::Directory(DirectoryCommand::Options{ticket:ticket(),query_generation:20+i as u64,options}));a.publish_views();let v=view(&rx,|_|true);
  let q=a.panels[&ticket().session].request.clone();let expected=a.query_with_cancel(&q,Cancel::default()).unwrap().total;
  let before=queries();let selected=select(&mut a,&rx,&v,SelectionCommand::All);assert_eq!(selected.total,expected);assert_eq!(queries(),before);
 }
 let mut q=a.panels[&ticket().session].request.clone();q.capture_calendar_at_for_test("2024-03-10").unwrap();let mut next=q.clone();next.capture_calendar_at_for_test("2024-03-11").unwrap();assert!(!q.same_total_request(&next));
}

#[test]fn total_binding_failed_reconcile_must_retry_same_token_before_caching(){
 use super::super::super::total_binding as binding;
 let(_f,mut a,rx,_v)=ready("s5-reconcile-retry",1);
 let p=a.panels.get_mut(&ticket().session).unwrap();p.token=None;p.total_binding=None;
 let before=binding::RECONCILES.with(|n|n.get());binding::FAIL_RECONCILE.with(|f|f.set(true));a.dirty=true;a.publish_views();
 // Explicit injected error after real reconciliation, not a native IO failure.
 expected_error(&rx,"Injected post-reconcile failure",false);
 assert!(a.panels[&ticket().session].token.is_none());assert!(a.panels[&ticket().session].total_binding.is_none());
 a.dirty=true;a.publish_views();assert_eq!(view(&rx,|_|true).total,1);assert_eq!(binding::RECONCILES.with(|n|n.get()),before+2);assert!(a.panels[&ticket().session].total_binding.is_some());
}
#[test]fn total_binding_cancel_after_real_reconcile_cannot_commit_or_publish(){
 use super::super::super::total_binding as binding;
 let(_f,mut a,rx,_v)=ready("s5-post-reconcile-cancel",1);
 let p=a.panels.get_mut(&ticket().session).unwrap();p.token=None;p.total_binding=None;let cancel=p.cancel.clone();
 binding::AFTER_RECONCILE.with(|h|*h.borrow_mut()=Some(Box::new(move||cancel.cancel())));
 a.dirty=true;a.publish_views();assert!(a.panels[&ticket().session].total_binding.is_none());assert!(rx.try_iter().all(|e|!matches!(e,DirectoryUpdate::View(_))));
}
