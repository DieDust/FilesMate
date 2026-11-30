use super::*;
use fm_contracts::{FileId,Lane,Ticket};
use std::{fs,path::PathBuf,os::windows::{ffi::OsStrExt,fs::OpenOptionsExt}};
fn binding(n:u64)->Binding{Binding{ticket:Ticket{session:n,lane:Lane::Directory,generation:1},revision:1}}
fn fixture(name:&str)->PathBuf {
    let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("isolated fixture root required"));
    let p=base.join(name);fs::create_dir(&p).unwrap();p
}
fn wait(c:&mut Controller,b:Binding){
    let until=Instant::now()+Duration::from_secs(10);
    while !c.poll(b).unwrap(){assert!(Instant::now()<until);std::thread::sleep(Duration::from_millis(5));}
}
#[test]
fn failed_partial_cancelled_terminals_have_no_automatic_expiry_or_poll_loop(){
    let b=binding(1411);let mut c=Controller::default();c.synchronize(b).unwrap();
    let file=LocatedFile{path:PathBuf::from(r"C:\owned\denied"),id:FileId{volume:1,object:1}};
    for status in [Status::Partial,Status::Cancelled,Status::Failed(Failure::native(Stage::DirectoryLease,Some(&file.path),std::io::Error::from_raw_os_error(5)))] {
        let state=c.states.get_mut(&b.ticket.session).unwrap();
        let mut m=cancelled(file.clone());m.status=status.clone();store_at(state,1,Instant::now()-RESULT_TTL-Duration::from_secs(1),m);
        for _ in 0..100 {
            assert_eq!(c.measurement(b,&file).map(|m|&m.status),Some(&status));
            assert!(c.next_expiry(b).is_none());assert!(!c.expire(b));assert!(!c.expired(b,&file));assert!(!c.poll(b).unwrap());
        }
    }
}
#[test]
fn hidden_partial_stays_terminal_through_native_changes_and_manual_retry_succeeds(){
    #[link(name="kernel32")] unsafe extern "system"{fn SetFileAttributesW(name:*const u16,attrs:u32)->i32;}
    let path=fixture("hidden-partial-terminal");let child=path.join("hidden");fs::create_dir(&child).unwrap();
    let wide:Vec<u16>=child.as_os_str().encode_wide().chain(Some(0)).collect();
    assert_ne!(unsafe{SetFileAttributesW(wide.as_ptr(),2)},0);
    fs::write(child.join("one.txt"),b"abc").unwrap();
    let root=fm_platform_windows::locate(&path).unwrap();let file=fm_platform_windows::locate(&child).unwrap();
    let b=binding(1412);let mut c=Controller::default();
    c.begin_automatic(b,file.clone(),root.clone(),Limits{duration:Duration::from_nanos(1),..Limits::default()}).unwrap();wait(&mut c,b);
    assert_eq!(c.measurement(b,&file).unwrap().status,Status::Partial);
    assert!(!c.states[&b.ticket.session].continuity.contains_key(&key(&file)),"partial result must not become watch-driven retry demand");
    for n in 0..20 {
        fs::write(child.join("one.txt"),format!("changed-{n}")).unwrap();std::thread::sleep(Duration::from_millis(10));
        assert_eq!(c.measurement(b,&file).unwrap().status,Status::Partial);assert!(!c.expire(b));assert!(c.next_expiry(b).is_none());
    }
    assert_eq!(c.next_id,1);
    fs::write(child.join("one.txt"),b"manual-retry").unwrap();
    c.begin(b,Mode::Single,vec![file.clone()],Limits::default()).unwrap();wait(&mut c,b);
    assert_eq!(c.measurement(b,&file).unwrap().status,Status::Complete);
    assert_eq!(c.measurement(b,&file).unwrap().bytes,12);assert_eq!(c.next_id,2);
}
#[test]
fn real_native_sharing_failure_stays_visible_and_does_not_block_next_folder(){
    let path=fixture("native-failure-terminal");let bad=path.join("blocked");let good=path.join("good");
    fs::create_dir(&bad).unwrap();fs::create_dir(&good).unwrap();fs::write(good.join("one.txt"),b"abc").unwrap();
    let bad=fm_platform_windows::locate(&bad).unwrap();let good=fm_platform_windows::locate(&good).unwrap();
    let root=fm_platform_windows::locate(&path).unwrap();
    let held=fs::OpenOptions::new().read(true).share_mode(0).custom_flags(0x02000000).open(&bad.path).unwrap();
    let mut c=Controller::default();let b=binding(1413);
    c.begin_automatic(b,bad.clone(),root.clone(),Limits::default()).unwrap();wait(&mut c,b);
    let failure=c.measurement(b,&bad).unwrap().status.clone();
    assert!(matches!(&failure,Status::Failed(f) if f.os_code==Some(32)),"actual native sharing failure: {failure:?}");
    drop(held);
    c.begin_automatic(b,good.clone(),root,Limits::default()).unwrap();wait(&mut c,b);
    assert_eq!(c.measurement(b,&good).unwrap().known_bytes(),Some(3));
    for _ in 0..100 {assert_eq!(c.measurement(b,&bad).map(|m|&m.status),Some(&failure));assert!(!c.busy(b));assert!(!c.poll(b).unwrap());}
    c.begin(b,Mode::Single,vec![bad.clone()],Limits::default()).unwrap();wait(&mut c,b);
    assert_eq!(c.measurement(b,&bad).unwrap().status,Status::Complete);
}