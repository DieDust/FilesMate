use super::*;
use std::path::PathBuf;
fn setup(name:&str)->(Controller,Binding,LocatedFile,LocatedFile,LocatedFile){
 let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required")).join(name);
 std::fs::create_dir(&base).unwrap();std::fs::create_dir(base.join("A")).unwrap();std::fs::create_dir(base.join("cache")).unwrap();std::fs::write(base.join("A/file"),b"abc").unwrap();std::fs::write(base.join("cache/file"),b"xyz").unwrap();
 let root=fm_platform_windows::locate(&base).unwrap();let a=fm_platform_windows::locate(&base.join("A")).unwrap();let cache=fm_platform_windows::locate(&base.join("cache")).unwrap();let bind=Binding{ticket:fm_contracts::Ticket{session:771,lane:fm_contracts::Lane::Directory,generation:1},revision:1};
 let mut c=Controller::default();c.begin_in_root(bind,Mode::Single,vec![a.clone()],Limits::default(),root.clone()).unwrap();
 let end=Instant::now()+Duration::from_secs(5);loop{if c.states[&771].pending.as_ref().unwrap().proofs.as_ref().unwrap().get(&a).is_some(){break;}assert!(Instant::now()<end,"this request native proof never available before poll");std::thread::sleep(Duration::from_millis(5));}
 (c,bind,root,a,cache)
}
fn next(b:Binding)->Binding{Binding{revision:b.revision+1,..b}}
fn finish(c:&mut Controller,b:Binding){let end=Instant::now()+Duration::from_secs(5);while !c.poll(b).unwrap(){assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(5));}}
#[test]fn own_pending_proof_keeps_original_response_binding_through_sibling_revision(){
 let(mut c,b,root,a,cache)=setup("sibling");std::fs::write(cache.path.join("file"),b"xyzxyz").unwrap();std::thread::sleep(Duration::from_millis(150));let n=next(b);let id=c.states[&771].pending.as_ref().unwrap().id;
 assert!(c.adopt_manual_revision(n,&root,&[a.clone()]));let p=c.states[&771].pending.as_ref().unwrap();assert_eq!(p.binding,b);assert_eq!(p.accepted_binding,n);assert_eq!(p.id,id);assert!(c.busy(n));finish(&mut c,n);assert_eq!(c.measurement(n,&a).unwrap().known_bytes(),Some(3));assert!(c.ordering_values(n,&root).iter().any(|v|v.file()==&a));
}
#[test]fn root_and_target_identity_and_ticket_changes_refuse_adoption(){
 let(mut c,b,root,a,_)=setup("identities");let n=next(b);let mut wrongroot=root.clone();wrongroot.id.object=wrongroot.id.object.wrapping_add(1);assert!(!c.adopt_manual_revision(n,&wrongroot,&[a.clone()]));wrongroot=root.clone();wrongroot.path.push("other");assert!(!c.adopt_manual_revision(n,&wrongroot,&[a.clone()]));let mut replaced=a.clone();replaced.id.object=replaced.id.object.wrapping_add(1);assert!(!c.adopt_manual_revision(n,&root,&[replaced]));assert!(!c.adopt_manual_revision(n,&root,&[]));let mut nav=n;nav.ticket.generation+=1;assert!(!c.adopt_manual_revision(nav,&root,&[a.clone()]));assert_eq!(c.states[&771].binding,b);
}
#[test]fn target_change_after_adoption_never_publishes_complete(){
 let(mut c,b,root,a,_)=setup("target-change");let n=next(b);assert!(c.adopt_manual_revision(n,&root,&[a.clone()]));std::fs::write(a.path.join("file"),b"changed").unwrap();let end=Instant::now()+Duration::from_secs(5);while c.states[&771].pending.as_ref().unwrap().proofs.as_ref().unwrap().get(&a).is_some(){assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(5));}finish(&mut c,n);assert_ne!(c.measurement(n,&a).unwrap().status,Status::Complete);assert!(c.ordering_values(n,&root).is_empty());
}
#[test]fn missing_proof_refuses_active_adoption_but_cancel_retains_receiver(){
 let(mut c,b,root,a,_)=setup("no-proof");c.states.get_mut(&771).unwrap().pending.as_mut().unwrap().proofs=None;assert!(!c.adopt_manual_revision(next(b),&root,&[a.clone()]));c.cancel(771);let n=next(b);assert!(c.adopt_manual_revision(n,&root,&[a]));assert!(c.busy(n));finish(&mut c,n);
}
#[test]fn accepted_binding_pause_and_close_still_retire_exact_request(){
 let(mut c,b,root,a,_)=setup("retire");let id=c.states[&771].pending.as_ref().unwrap().id;let n=next(b);assert!(c.adopt_manual_revision(n,&root,&[a]));assert!(!c.pause_request(b,id));assert!(c.pause_request(n,id));assert!(!c.busy(n));
}

#[test]fn adopted_user_cancel_retains_original_receiver_until_response(){
 let(mut c,b,root,a,_)=setup("adopt-cancel");let n=next(b);assert!(c.adopt_manual_revision(n,&root,&[a]));c.cancel(771);assert!(c.busy(n));assert!(c.cancellation_requested(n));assert_eq!(c.states[&771].pending.as_ref().unwrap().binding,b);let later=next(n);let target=c.states[&771].pending.as_ref().unwrap().directories.clone();assert!(c.adopt_manual_revision(later,&root,&target));assert!(c.busy(later));assert!(c.cancellation_requested(later));finish(&mut c,later);assert!(!c.busy(later));assert!(matches!(c.snapshot(later),Some(Snapshot::Ready{..})));
}
#[test]fn response_rewritten_to_accepted_binding_is_rejected(){
 let(mut c,b,root,a,_)=setup("forged-binding");let n=next(b);assert!(c.adopt_manual_revision(n,&root,&[a.clone()]));let (tx,rx)=std::sync::mpsc::channel();let p=c.states.get_mut(&771).unwrap().pending.as_mut().unwrap();let id=p.id;p.reply=rx;
 tx.send(Response{id,binding:n,measurements:vec![Measurement{directory:a,bytes:3,files:1,directories:1,skipped_links:0,issues:0,problems:vec![],status:Status::Complete}]}).unwrap();assert!(c.poll(n).unwrap());assert!(matches!(c.snapshot(n),Some(Snapshot::Failed(e)) if e.stage==Stage::Response));
}
