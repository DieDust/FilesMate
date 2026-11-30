//! Freshness and presentation must not be interchangeable.
use super::*;
use fm_contracts::{FileId,Lane,Ticket};
fn binding(epoch:u64)->Binding {Binding{ticket:Ticket{session:901,lane:Lane::Directory,generation:1},revision:epoch}}
fn directory(id:u64)->LocatedFile {LocatedFile{id:FileId{volume:7,object:id},path:format!("C:/owned/{id}").into()}}
fn measured(file:LocatedFile,bytes:u64)->Measurement {Measurement{directory:file,bytes,files:1,directories:0,skipped_links:0,issues:0,problems:vec![],status:Status::Complete}}
fn put(c:&mut Controller,b:Binding,file:LocatedFile,bytes:u64) {
 c.synchronize(b).unwrap();store(c.states.get_mut(&b.ticket.session).unwrap(),bytes,measured(file,bytes));
}
#[test]
fn expired_value_remains_explicitly_stale_but_cannot_satisfy_rescan_or_order() {
 let b=binding(1);let f=directory(1);let mut c=Controller::default();put(&mut c,b,f.clone(),19);
 c.states.get_mut(&901).unwrap().completed.get_mut(&key(&f)).unwrap().1=Instant::now()-RESULT_TTL-Duration::from_secs(1);
 assert!(c.measurement(b,&f).is_none());assert!(c.expire(b));assert!(!c.expire(b));
 for _ in 0..100 {let(m,stale)=c.display_measurement(b,&f).unwrap();assert_eq!(m.bytes,19);assert!(stale);assert!(c.measurement(b,&f).is_none());}
 assert!(c.ordering_values(b,&LocatedFile{id:FileId{volume:7,object:99},path:"C:/owned".into()}).is_empty());
 assert!(c.next_expiry(b).is_none(),"stale presentation must not spin expiry timer");
}
#[test]
fn content_change_keeps_only_labelled_history_and_new_result_replaces_it() {
 let b=binding(1);let next=binding(2);let f=directory(1);let mut c=Controller::default();put(&mut c,b,f.clone(),19);
 assert_eq!(c.display_measurement(next,&f).map(|(m,s)|(m.bytes,s)),Some((19,true)),"no blank frame before pump synchronizes");
 c.synchronize(next).unwrap();assert!(c.measurement(next,&f).is_none());assert!(c.display_measurement(b,&f).is_none());
 assert_eq!(c.display_measurement(next,&f).map(|(m,s)|(m.bytes,s)),Some((19,true)));
 put(&mut c,next,f.clone(),23);assert_eq!(c.display_measurement(next,&f).map(|(m,s)|(m.bytes,s)),Some((23,false)));
 let mut sorted=next;sorted.ticket.generation+=1;c.synchronize(sorted).unwrap();assert_eq!(c.display_measurement(sorted,&f).map(|(m,s)|(m.bytes,s)),Some((23,false)));
}
#[test]
fn history_never_crosses_identity_path_session_or_session_close() {
 let b=binding(1);let f=directory(1);let mut c=Controller::default();put(&mut c,b,f.clone(),19);c.synchronize(binding(2)).unwrap();
 let mut changed=f.clone();changed.id.object+=1;assert!(c.display_measurement(binding(2),&changed).is_none());
 changed=f.clone();changed.path="C:/owned/renamed".into();assert!(c.display_measurement(binding(2),&changed).is_none());
 let mut other=binding(2);other.ticket.session+=1;c.synchronize(other).unwrap();assert!(c.display_measurement(other,&f).is_none());
 c.close(901);assert!(c.display_measurement(binding(2),&f).is_none());
}
#[test]
fn newer_failure_is_visible_instead_of_disguised_by_previous_complete_bytes() {
 let b=binding(1);let f=directory(1);let mut c=Controller::default();put(&mut c,b,f.clone(),19);
 c.remember_failure(b,f.clone(),Failure::product(Stage::Worker,None,"fixture"));
 let(m,stale)=c.display_measurement(b,&f).unwrap();assert!(!stale);assert!(matches!(m.status,Status::Failed(_)));assert_eq!(m.known_bytes(),None);
}
#[test]
fn presentation_history_has_a_hard_capacity() {
 let b=binding(1);let mut c=Controller::default();c.synchronize(b).unwrap();
 for id in 0..=CACHE_LIMIT as u64 {store(c.states.get_mut(&901).unwrap(),id,measured(directory(id),id));}
 assert_eq!(c.states[&901].last_complete.len(),CACHE_LIMIT);c.synchronize(binding(2)).unwrap();
 assert!(c.display_measurement(binding(2),&directory(0)).is_none());assert!(c.display_measurement(binding(2),&directory(CACHE_LIMIT as u64)).unwrap().1);
}
#[cfg(windows)]
#[test]
fn content_epoch_change_preserves_only_uninterrupted_native_proven_sibling() {
 let root=std::path::PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required")).join("display-native-sibling");
 std::fs::create_dir(&root).unwrap();for name in ["a","b"] {std::fs::create_dir(root.join(name)).unwrap();std::fs::write(root.join(name).join("owned.txt"),b"abc").unwrap();}
 let parent=fm_platform_windows::locate(&root).unwrap();let a=fm_platform_windows::locate(&root.join("a")).unwrap();let b=binding(1);let mut c=Controller::default();
 c.begin_automatic(b,a.clone(),parent,Limits::default()).unwrap();let end=Instant::now()+Duration::from_secs(5);
 while !c.poll(b).unwrap(){assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(5));}
 assert!(c.states[&901].continuity.get(&key(&a)).is_some_and(CacheProof::valid),"real native proof required");
 std::fs::write(root.join("b/owned.txt"),b"sibling changed").unwrap();std::thread::sleep(Duration::from_millis(300));
 c.synchronize(binding(2)).unwrap();assert_eq!(c.measurement(binding(2),&a).map(|m|m.bytes),Some(3));
 std::fs::write(root.join("a/owned.txt"),b"changed child bytes").unwrap();let end=Instant::now()+Duration::from_secs(5);
 while c.measurement(binding(2),&a).is_some(){assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(5));}
 assert!(c.display_measurement(binding(2),&a).unwrap().1);assert!(c.expire(binding(2)));assert!(c.display_measurement(binding(2),&a).unwrap().1);
}
