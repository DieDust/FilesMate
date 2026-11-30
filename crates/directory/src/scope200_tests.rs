//! Real actor/native-watch tests. Gates only control cfg(test) callback timing.
use super::*;
struct Peer<'a>{f:&'a Fixture,ticket:Ticket,rx:mpsc::Receiver<DirectoryUpdate>,view:ViewSummary}
impl Drop for Peer<'_>{fn drop(&mut self){let _=self.f.client.send(Command::Close(self.ticket.session));}}
fn peer<'a>(f:&'a Fixture,path:PathBuf)->Peer<'a>{
 let ticket=Ticket{session:NEXT.fetch_add(1,Ordering::SeqCst),..f.ticket};let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
 f.client.send(Command::Open{ticket,path,cancel:Cancel::default(),expected:None,reply:tx}).unwrap();let view=terminal(&rx,ticket);assert!(matches!(view.state,LoadState::Complete|LoadState::Empty));Peer{f,ticket,rx,view}
}
fn expand(f:&Fixture,rows:usize){let(entered,gate,ack)=f.expand(65535);entered.recv_timeout(Duration::from_secs(3)).unwrap();gate.release();ack.recv_timeout(Duration::from_secs(3)).unwrap();f.observe(rows);f.quiet();}
#[test]fn unrelated_peer_does_not_force_second_scan(){let f=Fixture::flat("scope-unrelated");let path=f.base.join("peer");std::fs::create_dir_all(&path).unwrap();let _p=peer(&f,path);expand(&f,2);assert_eq!(f.count(0),1,"covered multi-root gap must not reread root");assert!(f.causes().is_empty());}
#[test]fn ancestor_peer_does_not_force_second_scan(){let f=Fixture::flat("scope-ancestor");let _p=peer(&f,f.base.clone());expand(&f,2);assert_eq!(f.count(0),1,"covered multi-root gap must not reread root");assert!(f.causes().is_empty());}
#[test]fn child_peer_native_events_are_not_swallowed(){
 let f=Fixture::new("scope-child");let p=peer(&f,f.root.join("branch"));let before=f.count(1);expand(&f,5);
 // NTFS can send real Modify(Any) for the child root while its peer is opened.
 // A measured native event must not be discarded to force a one-scan assertion.
 assert!(f.count(0)>=1&&f.count(1)>=before+1);assert_eq!(p.view.rows,1);assert_ne!(p.view.root,f.view.root);
 let causes=f.causes();if f.count(0)>1{assert!(causes.iter().any(|c|c["native_event"]==true));}
}
#[test]fn shared_root_keeps_conservative_refresh(){let f=Fixture::flat("scope-shared");let _p=peer(&f,f.root.clone());expand(&f,2);assert!(f.count(0)>=2);assert!(f.causes().iter().any(|c|!c["mode_gap"].is_null()));}
#[test]fn native_case_alias_keeps_conservative_refresh(){let f=Fixture::flat("scope-alias");let alias=PathBuf::from(f.root.to_string_lossy().to_uppercase());let _p=peer(&f,alias);expand(&f,2);assert!(f.count(0)>=2);assert!(f.causes().iter().any(|c|!c["mode_gap"].is_null()));}
#[test]fn open_and_close_during_held_scan_never_inherit_coverage(){
 let f=Fixture::flat("scope-dynamic-open");let path=f.base.join("peer");std::fs::create_dir_all(&path).unwrap();
 let(point,mut producer)=crate::commit_test_gate::install(&f.root,crate::commit_test_gate::Point::ProducerBeforeCommit);
 let(entered,gate,ack)=f.expand(65535);entered.recv_timeout(Duration::from_secs(3)).unwrap();gate.release();ack.recv_timeout(Duration::from_secs(3)).unwrap();point.recv_timeout(Duration::from_secs(3)).unwrap();
 let p=peer(&f,path);drop(p);producer.release();f.observe(2);f.quiet();assert!(f.count(0)>=2);assert!(f.causes().iter().any(|c|c["coverage_invalidated"]==true));
}
#[test]fn close_peer_during_held_scan_requires_repair(){
 let f=Fixture::flat("scope-dynamic-close");let p=peer(&f,f.base.clone());let(point,mut producer)=crate::commit_test_gate::install(&f.root,crate::commit_test_gate::Point::ProducerBeforeCommit);
 let(entered,gate,ack)=f.expand(65535);entered.recv_timeout(Duration::from_secs(3)).unwrap();gate.release();ack.recv_timeout(Duration::from_secs(3)).unwrap();point.recv_timeout(Duration::from_secs(3)).unwrap();drop(p);producer.release();f.observe(2);f.quiet();assert!(f.count(0)>=2);assert!(f.causes().iter().any(|c|c["coverage_invalidated"]==true));
}
#[test]fn real_changes_in_gap_are_read_with_ancestor_peer(){
 let f=Fixture::new("scope-gap-change");let _p=peer(&f,f.base.clone());
 let(entered,gate,ack)=f.expand(65535);entered.recv_timeout(Duration::from_secs(3)).unwrap();std::fs::remove_file(f.root.join("old.txt")).unwrap();std::fs::write(f.root.join("change.txt"),b"changed-value").unwrap();std::fs::write(f.root.join("new.txt"),b"new").unwrap();gate.release();ack.recv_timeout(Duration::from_secs(3)).unwrap();let v=f.observe(5);
 assert!(!v.cached_rows.iter().any(|(_,r)|r.entry.name=="old.txt"));assert!(v.cached_rows.iter().any(|(_,r)|r.entry.name=="new.txt"));assert!(v.cached_rows.iter().any(|(_,r)|r.entry.name=="change.txt"&&r.entry.size==13));
}
#[test]fn native_change_after_snapshot_still_refreshes_with_peer(){
 let f=Fixture::flat("scope-late-change");let _p=peer(&f,f.base.clone());let(point,mut producer)=crate::commit_test_gate::install(&f.root,crate::commit_test_gate::Point::ProducerBeforeCommit);
 let(entered,gate,ack)=f.expand(65535);entered.recv_timeout(Duration::from_secs(3)).unwrap();gate.release();ack.recv_timeout(Duration::from_secs(3)).unwrap();point.recv_timeout(Duration::from_secs(3)).unwrap();
 let(tx,rx)=mpsc::sync_channel(1);EVENTS.get_or_init(Default::default).lock().unwrap().insert(f.ticket.session,tx);std::fs::write(f.root.join("late.txt"),b"late").unwrap();rx.recv_timeout(Duration::from_secs(3)).unwrap();producer.release();let v=f.observe(3);assert!(v.cached_rows.iter().any(|(_,r)|r.entry.name=="late.txt"));assert!(f.count(0)>=2);assert!(f.causes().iter().any(|c|c["native_event"]==true));
}
#[test]fn overflow_and_late_gap_still_refresh_with_peer(){
 let f=Fixture::flat("scope-required-refresh");let _p=peer(&f,f.base.clone());expand(&f,2);let before=f.count(0);INJECT.get_or_init(Default::default).lock().unwrap().insert(f.root.clone(),Injected::NativeOverflow);f.observe(2);assert!(f.count(0)>before);assert!(f.causes().iter().any(|r|r["native_overflow"]==true));let before=f.count(0);INJECT.get().unwrap().lock().unwrap().insert(f.root.clone(),Injected::ModeGap(2));f.observe(2);assert!(f.count(0)>before);assert!(f.causes().iter().any(|r|r["mode_gap"]==2));
}
#[test]fn create_delete_modify_after_complete_are_observed_with_peer(){
 let f=Fixture::flat("scope-after-complete");let _p=peer(&f,f.base.clone());expand(&f,2);let before=f.count(0);
 let(tx,rx)=mpsc::sync_channel(1);EVENTS.get_or_init(Default::default).lock().unwrap().insert(f.ticket.session,tx);
 std::fs::remove_file(f.root.join("old.txt")).unwrap();std::fs::write(f.root.join("change.txt"),b"changed-value").unwrap();std::fs::write(f.root.join("new.txt"),b"new").unwrap();rx.recv_timeout(Duration::from_secs(3)).unwrap();let v=f.observe(2);
 assert!(f.count(0)>before);assert!(!v.cached_rows.iter().any(|(_,r)|r.entry.name=="old.txt"));assert!(v.cached_rows.iter().any(|(_,r)|r.entry.name=="new.txt"));assert!(v.cached_rows.iter().any(|(_,r)|r.entry.name=="change.txt"&&r.entry.size==13));assert!(f.causes().iter().any(|c|c["native_event"]==true));
}
#[test]fn cancel_switch_keeps_peer_and_new_root_independent(){
 let f=Fixture::flat("scope-cancel");let _p=peer(&f,f.base.clone());let path=f.base.join("peer");std::fs::create_dir_all(&path).unwrap();std::fs::write(path.join("peer-only"),b"peer").unwrap();let(entered,gate,_)=f.expand(65535);entered.recv_timeout(Duration::from_secs(3)).unwrap();assert_eq!(f.count(0),0);let next=Ticket{generation:2,..f.ticket};let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);f.client.send(Command::Open{ticket:next,path:path.clone(),expected:None,cancel:Cancel::default(),reply:tx}).unwrap();gate.release();let v=terminal(&rx,next);assert_eq!(v.rows,1);assert_eq!(v.root_file.unwrap().path,path);assert!(v.cached_rows.iter().all(|(_,r)|r.entry.file.path.starts_with(&path)));
}
