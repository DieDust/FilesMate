use super::*;
use std::path::PathBuf;
fn setup(name:&str)->(Controller,Binding,LocatedFile,LocatedFile,LocatedFile){
 let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required")).join(name);
 std::fs::create_dir(&base).unwrap();std::fs::create_dir(base.join("A")).unwrap();std::fs::create_dir(base.join("cache")).unwrap();std::fs::write(base.join("A/file"),b"abc").unwrap();std::fs::write(base.join("cache/file"),b"xyz").unwrap();
 let root=fm_platform_windows::locate(&base).unwrap();let a=fm_platform_windows::locate(&base.join("A")).unwrap();let cache=fm_platform_windows::locate(&base.join("cache")).unwrap();let bind=Binding{ticket:fm_contracts::Ticket{session:771,lane:fm_contracts::Lane::Directory,generation:1},revision:1};
 let mut c=Controller::default();c.begin_automatic(bind,a.clone(),root.clone(),Limits::default()).unwrap();
 let end=Instant::now()+Duration::from_secs(5);loop{if c.states[&771].pending.as_ref().unwrap().proofs.as_ref().unwrap().get(&a).is_some(){break;}assert!(Instant::now()<end,"this request native proof never available before poll");std::thread::sleep(Duration::from_millis(5));}
 (c,bind,root,a,cache)
}
fn next(b:Binding)->Binding{Binding{revision:b.revision+1,..b}}
fn finish(c:&mut Controller,b:Binding){let end=Instant::now()+Duration::from_secs(5);while !c.poll(b).unwrap(){assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(5));}}

#[test]fn automatic_target_proof_preserves_request_across_two_sibling_revisions(){
 let(mut c,b,root,a,cache)=setup("auto-sibling");let id=c.automatic_request_id(b).unwrap();std::fs::write(cache.path.join("file"),b"xyzxyz").unwrap();std::thread::sleep(Duration::from_millis(150));let n=next(b);assert!(c.adopt_manual_revision(n,&root,&[a.clone()]));let later=next(n);assert!(c.adopt_manual_revision(later,&root,&[a.clone()]));assert_eq!(c.automatic_request_id(later),Some(id));assert_eq!(c.states[&771].pending.as_ref().unwrap().binding,b);finish(&mut c,later);assert_eq!(c.measurement(later,&a).unwrap().known_bytes(),Some(3));
}
#[test]fn automatic_target_mutation_and_navigation_still_refuse(){
 let(mut c,b,root,a,_)=setup("auto-changed");let mut nav=next(b);nav.ticket.generation+=1;assert!(!c.adopt_manual_revision(nav,&root,&[a.clone()]));std::fs::write(a.path.join("file"),b"changed").unwrap();let end=Instant::now()+Duration::from_secs(5);while c.states[&771].pending.as_ref().unwrap().proofs.as_ref().unwrap().get(&a).is_some(){assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(5));}assert!(!c.adopt_manual_revision(next(b),&root,&[a]));
}
