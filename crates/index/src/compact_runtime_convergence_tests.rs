//! R19 deterministic production-type regressions; authored, not run here.
//! All real filesystem activity stays in Fixture-owned directories. No ACL edits.
use super::*;
use crate::compact_runtime_router::convergence::{self,Notice,Retry};
fn start(f:&Fixture)->Actor {
 f.gate.store(true,Ordering::Release);
 let mut a=Actor::open(f.options(),Some(f.gate.clone())).unwrap();
 pump(&mut a,|a|a.scan_active);assert!(matches!(a.state,LoadState::Loading));a
}
fn eof(a:&mut Actor,f:&Fixture)->Scan{f.gate.store(false,Ordering::Release);terminal(a)}
fn change(path:PathBuf)->notify::Result<notify::Event>{Ok(notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Any)).add_path(path))}
#[test]
fn convergence_changed_storm_keeps_epoch_and_real_eof_exposes_partial(){
 let f=Fixture::new("r19-changed");for n in 0..8{f.write(&format!("file{n}.txt"));}
 let mut a=start(&f);let epoch=a.epoch;
 for _ in 0..200 {a.command(Command::Changed(vec![f.root.path.join("file0.txt")]));}
 assert_eq!(a.epoch,epoch);assert!(a.scan_active);assert!(!a.session.release_requested());
 let e=eof(&mut a,&f);assert!(matches!(&e,Scan::ObservedEnd{issues:0,..}));a.accept(e);
 assert_eq!(a.epoch,epoch);assert_eq!(a.issues,1);assert!(matches!(&a.state,LoadState::Partial(s) if s.contains("read_issues=0")&&s.contains("changed_during_enumeration=true")));
 assert!(has_observed(&mut a));assert_eq!(query(&mut a,&f).total,8);assert!(!a.session.release_requested());assert!(a.requested.is_some());
}
#[test]
fn convergence_notify_any_modification_is_not_access_or_unrelated(){
 let f=Fixture::new("r19-events");f.write("a.txt");let mut a=start(&f);
 a.notification(change(f.base.join("unrelated.txt")));assert!(!a.change_seen);
 a.notification(Ok(notify::Event::new(notify::EventKind::Access(notify::event::AccessKind::Any)).add_path(f.root.path.join("a.txt"))));assert!(!a.change_seen);
 a.notification(change(f.root.path.join("a.txt")));assert!(a.change_seen);assert!(!a.session.release_requested());
 let e=eof(&mut a,&f);a.accept(e);assert!(has_observed(&mut a));assert_eq!(query(&mut a,&f).total,1);
 assert_eq!(convergence::classify(&f.root.path,&change(f.root.path.clone())),Notice::Hard);
}
#[test]
fn convergence_clean_zero_issue_and_empty_real_eof_keep_success(){
 for empty in [false,true]{let f=Fixture::new(if empty{"r19-empty"}else{"r19-clean"});if !empty{f.write("a.txt")};let mut a=start(&f);
  let e=eof(&mut a,&f);assert!(matches!(&e,Scan::ObservedEnd{issues:0,..}));a.accept(e);
  // Existing scanner contract is Complete with zero rows, not an invented Empty.
  assert!(matches!(a.state,LoadState::Complete));assert_eq!(query(&mut a,&f).total,usize::from(!empty));assert!(!has_observed(&mut a));assert!(a.requested.is_none());
  // Two separate quiet changes each retain automatic updating. A clean EOF,
  // not a new event, restores the budget for the later independent episode.
  for n in 0..2 {let name=format!("later{n}.txt");f.write(&name);a.notification(change(f.root.path.join(&name)));
   assert!(a.requested.is_some());a.rescan_after=Instant::now();let e=terminal(&mut a);a.accept(e);
   assert!(matches!(a.state,LoadState::Complete));assert!(!a.retry.suspended);assert!(a.requested.is_none());
  }
 }
 // A stable read-issue observation may also settle churn, never become Complete.
 let f=Fixture::new("r19-stable-partial");let _deny=blocked(&f);let mut a=start(&f);let e=eof(&mut a,&f);a.accept(e);
 assert!(matches!(a.state,LoadState::Partial(_)));assert!(has_observed(&mut a));
 for n in 0..2 {let name=format!("later{n}.txt");f.write(&name);a.notification(change(f.root.path.join(&name)));assert!(a.requested.is_some());
  a.rescan_after=Instant::now();let e=terminal(&mut a);a.accept(e);assert!(matches!(a.state,LoadState::Partial(_)));assert!(!a.retry.suspended);assert!(a.requested.is_none());
 }
}
#[test]
fn convergence_read_issues_and_changes_remain_distinct_and_complete_wins(){
 let f=Fixture::new("r19-issues");f.write("old.txt");let mut a=Actor::open(f.options(),None).unwrap();pump(&mut a,|a|matches!(a.state,LoadState::Complete));
 let _deny=blocked(&f);f.write("new.txt");a.invalidate(true);let e=observed(&mut a);
 a.notification(change(f.root.path.join("new.txt")));a.accept(e);
 assert_eq!(a.issues,2);assert!(matches!(&a.state,LoadState::Partial(s) if s.contains("read_issues=1")&&s.contains("changed_during_enumeration=true")));
 assert!(!has_observed(&mut a));let q=query(&mut a,&f);assert_eq!(q.total,1);assert_eq!(q.entries[0].name,"old.txt");
}
#[test]
fn convergence_gap_unknown_and_registration_change_cannot_seal(){
 for kind in 0..4{
  let f=Fixture::new(&format!("r19-hard-{kind}"));f.write("a.txt");let mut a=start(&f);let e=eof(&mut a,&f);
  match kind {
   0=>a.overflow.store(true,Ordering::Release),
   1=>a.ingress.record(Notice::Hard),
   2=>{a.watch_tx.send(Ok(notify::Event::new(notify::EventKind::Any))).unwrap();},
   _=>{a.notify=true;a.monitor_test=Some(true);a.build_watch=Some(99);},
  }
  a.accept(e);assert!(a.session.release_requested());assert!(!released_has_snapshot(&mut a));
 }
}
#[test]
fn convergence_final_change_downgrades_and_post_commit_change_invalidates(){
 let f=Fixture::new("r19-final");f.write("a.txt");let mut a=start(&f);let e=eof(&mut a,&f);
 let clock=a.ingress.clone();let path=f.root.path.join("a.txt");let cap=a.session.capability().unwrap();
 a.session.with_source(&cap,|s,_|{s.publisher.set_before_publish(Box::new(move||clock.observe(&change(path),false)));Ok(())}).unwrap();
 a.accept(e);assert!(has_observed(&mut a));assert!(matches!(a.state,LoadState::Partial(_)));
 let g=Fixture::new("r19-late");g.write("a.txt");let mut b=start(&g);let e=eof(&mut b,&g);b.accept(e);assert!(matches!(b.state,LoadState::Complete));
 b.notification(change(g.root.path.join("a.txt")));assert!(matches!(b.state,LoadState::Partial(_)));assert_eq!(query(&mut b,&g).total,1);assert!(!b.session.release_requested());
}
#[test]
fn convergence_bare_success_and_cancelled_eof_cannot_mint_observation(){
 let f=Fixture::new("r19-bare");f.write("a.txt");let mut a=start(&f);let e=eof(&mut a,&f);
 a.accept(Scan::End{root:f.root.path.clone(),epoch:a.epoch,state:LoadState::Complete,issues:0});a.accept(e);
 assert!(matches!(a.state,LoadState::Failed(_)));assert!(!has_observed(&mut a));
 let g=Fixture::new("r19-cancel");g.write("a.txt");let mut b=start(&g);let e=eof(&mut b,&g);let cap=b.session.capability().unwrap();
 b.session.with_source(&cap,|s,_|{s.cache_guard.cancel.cancel();Ok(())}).unwrap();b.accept(e);assert!(b.session.release_requested());assert!(!released_has_snapshot(&mut b));
 // Existing foreign/old-epoch/root-iterator-abort tests stay in the parent suite.
}
#[test]
fn convergence_retry_deadline_never_slides_and_exhaustion_requires_manual_refresh(){
 let now=Instant::now();let mut retry=Retry::default();let due=retry.schedule(now).unwrap();
 for n in 0..1000{assert_eq!(retry.schedule(now+Duration::from_millis(n)),Some(due));}
 retry.started();assert!(retry.schedule(now+Duration::from_secs(6)).is_none());assert!(retry.suspended);
 for n in 7..1007{assert!(retry.schedule(now+Duration::from_secs(n)).is_none());}
 retry.explicit();assert!(retry.schedule(now).is_some());retry.started();retry.settled();assert!(retry.schedule(now+Duration::from_secs(7200)).is_some());
 let f=Fixture::new("r19-retry");f.write("a.txt");let mut a=start(&f);a.notification(change(f.root.path.join("a.txt")));let e=eof(&mut a,&f);a.accept(e);
 let deadline=a.rescan_after;for _ in 0..100{a.notification(change(f.root.path.join("a.txt")));assert_eq!(a.rescan_after,deadline);}
 // Drive the second real scan without wall-clock waiting; only the actor's test
 // deadline is advanced, the production five-second policy is asserted above.
 a.rescan_after=Instant::now();let e=terminal(&mut a);a.notification(change(f.root.path.join("a.txt")));a.accept(e);
 assert!(a.retry.suspended);assert!(a.requested.is_none());assert!(matches!(&a.state,LoadState::Partial(s) if s==convergence::SUSPENDED));assert!(has_observed(&mut a));
 let status=a.status().unwrap();assert!(!status.roots[0].work_pending);assert!(status.roots[0].reason.contains("automatic_retry_remaining=0"));assert!(status.roots[0].reason.contains("[filesmate-phase:v1:suspended]"));assert!(status.roots[0].reason.contains("正在退避等待"));
 for _ in 0..100{a.notification(change(f.root.path.join("a.txt")));assert!(a.requested.is_none());}
 a.invalidate(true);assert!(!a.retry.suspended);assert!(matches!(a.requested,Some(Start::ExplicitRebuild)));
 let status=a.status().unwrap();assert!(status.roots[0].work_pending);assert!(status.roots[0].reason.contains("automatic_retry_remaining=1"));assert!(status.roots[0].reason.contains("explicit-rebuild-request"));let e=terminal(&mut a);a.accept(e);assert!(matches!(a.state,LoadState::Complete));
 // Publication completes before bounded retired-generation maintenance confirms Idle.
 assert!(!a.maintenance_ready);assert!(!a.scan_active);assert!(a.requested.is_none());
 assert!(a.status().unwrap().roots[0].work_pending);
 let maintenance_deadline=Instant::now()+Duration::from_secs(20);
 while !a.maintenance_ready {
  assert!(Instant::now()<maintenance_deadline,"real maintenance failed to reach Idle after explicit rebuild");
  a.maintenance_tick();assert!(matches!(a.state,LoadState::Complete));assert!(a.requested.is_none());
  thread::sleep(Duration::from_millis(1));
 }
 assert!(!a.status().unwrap().roots[0].work_pending);
}

// Ninth group added after the original eight: policy empty is not observed EOF.
#[test]
fn convergence_excluded_root_policy_empty_is_distinct_from_real_eof(){
 use crate::exclusions::{Rule,Kind,NameTarget};
 for glob in [false,true]{
  let f=Fixture::new(if glob{"r19-excluded-glob"}else{"r19-excluded-directory"});f.write("must-not-enumerate.txt");
  let mut o=f.options();o.exclusions.rules.push(Rule{id:1,volume:Some(f.root.id.volume),kind:if glob{
   Kind::NameGlob{pattern:"source".into(),target:NameTarget::Directories}
  }else{Kind::Directory{path:f.root.path.clone()}}});
  let mut a=Actor::open(o,None).unwrap();let e=terminal(&mut a);
  // Obtained from the real scanner's exclusion early return, never hand-built.
  assert!(matches!(&e,Scan::End{state:LoadState::Complete,issues:0,..}));
  // Policy completion must not replenish an exhausted unstable-episode budget.
  a.retry.schedule(Instant::now()).unwrap();a.retry.started();assert!(a.retry.schedule(Instant::now()).is_none());
  a.accept(e);assert!(matches!(a.state,LoadState::Complete));assert_eq!(query(&mut a,&f).total,0);
  assert!(!has_observed(&mut a));assert!(a.retry.suspended);
 }
 for wrong_volume in [false,true]{
  let f=Fixture::new(if wrong_volume{"r19-wrong-volume"}else{"r19-files-only"});f.write("visible.txt");
  let mut o=f.options();o.exclusions.rules.push(Rule{id:1,volume:Some(if wrong_volume{f.root.id.volume^1}else{f.root.id.volume}),
   kind:Kind::NameGlob{pattern:"source".into(),target:if wrong_volume{NameTarget::Directories}else{NameTarget::Files}}});
  let mut a=Actor::open(o,None).unwrap();let real=terminal(&mut a);assert!(matches!(&real,Scan::ObservedEnd{issues:0,..}));
  a.accept(Scan::End{root:f.root.path.clone(),epoch:a.epoch,state:LoadState::Complete,issues:0});
  assert!(matches!(a.state,LoadState::Failed(_)));assert!(!has_observed(&mut a));a.accept(real);assert!(matches!(a.state,LoadState::Failed(_)));
 }
 for hazard in 0..5{
  let f=Fixture::new(&format!("r19-excluded-hazard-{hazard}"));f.write("hidden-by-policy.txt");
  let mut o=f.options();o.exclusions.rules.push(Rule{id:1,volume:Some(f.root.id.volume),kind:Kind::Directory{path:f.root.path.clone()}});
  let mut a=Actor::open(o,None).unwrap();let e=terminal(&mut a);assert!(matches!(&e,Scan::End{state:LoadState::Complete,issues:0,..}));
  match hazard{
   0=>{let cap=a.session.capability().unwrap();a.session.with_source(&cap,|s,_|{s.publisher.cancel().unwrap().cancel();Ok(())}).unwrap();},
   1=>{let cap=a.session.capability().unwrap();a.session.with_source(&cap,|s,_|{s.cache_guard.cancel.cancel();Ok(())}).unwrap();},
   2=>{let cap=a.session.capability().unwrap();a.session.with_source(&cap,|_,cancel|{cancel.cancel();Ok(())}).unwrap();},
   3=>a.ingress.record(Notice::Hard),
   _=>a.ingress.observe(&change(f.root.path.join("hidden-by-policy.txt")),false),
  }
  a.accept(e);assert!(!matches!(a.state,LoadState::Complete|LoadState::Empty|LoadState::Failed(_)));
  // Inspect after real consuming release, so cancellation cannot be mistaken
  // for a failed query on a still-pinned owner. No new readable snapshot exists.
  a.session.request_release();assert!(!released_has_snapshot(&mut a));
 }
}

#[test]
fn convergence_volume_root_children_are_changes_without_disk_enumeration(){
 for (root,child) in [(r"C:\",r"C:\foo.txt"),(r"D:\",r"D:\dir\file.txt"),(r"C:\root",r"c:\root\child.txt"),(r"\\server\share\",r"\\server\share\child.txt")] {
  assert_eq!(convergence::classify(Path::new(root),&change(PathBuf::from(child))),Notice::Change,"{root} -> {child}");
 }
 assert_eq!(convergence::classify(Path::new(r"C:\root"),&change(PathBuf::from(r"C:\root-other\child"))),Notice::Ignore);
 assert_eq!(convergence::classify(Path::new(r"C:\"),&change(PathBuf::from(r"D:\child"))),Notice::Ignore);
 assert_eq!(convergence::classify(Path::new(r"C:\"),&change(PathBuf::from(r"C:\"))),Notice::Hard);
}


#[test]
fn coalesced_ingress_invalidates_idle_published_source_once(){
 let f=Fixture::new("coalesced-idle");f.write("a.txt");let mut a=start(&f);let e=eof(&mut a,&f);a.accept(e);assert!(matches!(a.state,LoadState::Complete));
 a.ingress.observe(&change(f.root.path.join("a.txt")),false);a.consume_ingress();
 assert!(matches!(a.state,LoadState::Partial(_)));assert!(a.requested.is_some());assert!(!a.session.release_requested());let due=a.rescan_after;let left=a.retry.remaining();
 for _ in 0..20{a.consume_ingress();}assert_eq!(a.rescan_after,due);assert_eq!(a.retry.remaining(),left);
}
#[test]
fn coalesced_gap_wins_and_does_not_replay_its_change_stamp(){
 let f=Fixture::new("coalesced-hard");f.write("a.txt");let mut a=start(&f);a.ingress.observe(&change(f.root.path.join("a.txt")),false);a.ingress.observe(&Err(notify::Error::generic("owned native error seam")),false);a.consume_ingress();
 assert!(a.session.release_requested());assert_eq!(a.seen_change,a.ingress.stamp().change);assert_eq!(a.seen_gap,a.ingress.stamp().gap);let left=a.retry.remaining();a.consume_ingress();assert_eq!(a.retry.remaining(),left);
}
