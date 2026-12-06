//! Real child processes execute the production coordinator and Store. The UI
//! consumer explicitly stands in for restoration; these tests create no window.
use super::*;
use std::{io::Write, process::{Child,Command,Stdio}, sync::atomic::{AtomicUsize,Ordering}};
static NEXT:AtomicUsize=AtomicUsize::new(0);
struct Fixture {root:PathBuf,children:Vec<Child>}
impl Fixture {
    fn new(label:&str)->Self {
        let base=std::env::var_os("FM_REPEAT_TEST_ROOT").map(PathBuf::from)
            .unwrap_or_else(||std::env::temp_dir().join("filesmate-repeat-launch-tests"));
        let root=base.join(format!("{}-{}-{}",label,std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
        fs::create_dir_all(&base).unwrap();fs::create_dir(&root).unwrap();
        fs::write(root.join("keep.txt"),b"private repeat-launch fixture\r\n").unwrap();
        Self{root,children:vec![]}
    }
    fn spawn(&mut self,name:&str,profile:&str,role:&str,delay:u64,other:Option<(&Path,&Path)>)->usize {
        let data=self.root.join(profile).join("data");let settings=data.join("settings-v1");
        let (data,settings)=other.unwrap_or((&data,&settings));
        let executable=if role=="forged" {self.root.join("other-image.exe")}else{std::env::current_exe().unwrap()};
        let out=self.root.join(format!("{name}.stdout.log"));let err=self.root.join(format!("{name}.stderr.log"));
        let child=Command::new(executable).args(["--exact","single_instance::tests::process_entry","--nocapture","--test-threads=1"])
            .env("FM_INSTANCE_ROOT",&self.root).env("FM_INSTANCE_NAME",name).env("FM_INSTANCE_ROLE",role)
            .env("FM_INSTANCE_DATA",data).env("FM_INSTANCE_SETTINGS",settings).env("FM_INSTANCE_DELAY",delay.to_string())
            .env("FM_INSTANCE_ACCEPT_GATE",if role=="disconnect-owner" {self.root.as_os_str()}else{std::ffi::OsStr::new("")})
            .env("FM_INSTANCE_CLIENT_GATE",match role {"pause-before-write"=>"before-write","pause-after-write"|"open-v2-pause"=>"after-write",_=>""})
            .stdout(Stdio::from(fs::File::create(out).unwrap())).stderr(Stdio::from(fs::File::create(err).unwrap())).spawn().unwrap();
        self.children.push(child);self.children.len()-1
    }
    fn wait_file(&self,name:&str)->String {
        let path=self.root.join(name);let end=Instant::now()+Duration::from_secs(15);
        loop {if let Ok(text)=fs::read_to_string(&path){return text;}
            assert!(Instant::now()<end,"timed out waiting for {}",path.display());thread::sleep(TICK);}
    }
    fn finish(&mut self,i:usize,success:bool) {
        let end=Instant::now()+Duration::from_secs(15);
        loop {if let Some(status)=self.children[i].try_wait().unwrap(){assert_eq!(status.success(),success,"child {i}: {status}");break;}
            assert!(Instant::now()<end,"child {i} exceeded budget");thread::sleep(TICK);}
    }
    fn stop(&self,name:&str) {fs::write(self.root.join(format!("{name}.stop")),b"stop").unwrap();}
}
impl Drop for Fixture {fn drop(&mut self){for child in &mut self.children{if child.try_wait().ok().flatten().is_none(){let _=child.kill();}let _=child.wait();}}}
// Publish a complete terminal event once. Readers never observe an empty or
// partial fs::write destination; real ERROR text and existing deadlines survive.
fn publish_event(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    let path = path.as_ref();
    let pending = path.with_extension("event-pending");
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&pending)?;
    file.write_all(bytes.as_ref())?;
    file.sync_all()?;
    drop(file);
    fs::rename(pending, path)
}

fn append(path:&Path,text:&str){writeln!(fs::OpenOptions::new().append(true).create(true).open(path).unwrap(),"{text}").unwrap();}
fn plan(data:PathBuf,settings:PathBuf)->Plan {
    crate::profile_paths::resolve(&std::env::current_exe().unwrap(),&crate::profile_paths::Request{
        mode:crate::profile_paths::RequestedMode::Auto,data_override:Some(data),settings_override:Some(settings),local_app_data:None}).unwrap()
}
#[test]
fn process_entry() {
    let Some(root)=std::env::var_os("FM_INSTANCE_ROOT").map(PathBuf::from) else{return;};
    let name=std::env::var("FM_INSTANCE_NAME").unwrap();let role=std::env::var("FM_INSTANCE_ROLE").unwrap();
    let plan=plan(std::env::var_os("FM_INSTANCE_DATA").unwrap().into(),std::env::var_os("FM_INSTANCE_SETTINGS").unwrap().into());
    let event=root.join(format!("{name}.event"));
    if role=="race" {while !root.join("go").exists(){thread::sleep(TICK);}}
    if role=="legacy" {
        let (_store,_)=crate::Store::open(plan.settings_directory.clone(),None).unwrap();publish_event(&event,b"LEGACY").unwrap();
        while !root.join(format!("{name}.stop")).exists(){thread::sleep(TICK);}return;
    }
    if role=="abandon" {
        let peer=Peer::current().unwrap();let id=Identity::new(&plan,&peer).unwrap();
        let h=unsafe {CreateFileW(id.names[0].as_ptr(),0xc0000000,0,ptr::null_mut(),3,0x110000,ptr::null_mut())};
        assert_ne!(h,INVALID);let pipe=Handle(h);let mut pid=0;
        assert_ne!(unsafe {GetNamedPipeServerProcessId(pipe.0,&mut pid)},0);peer.verify(pid).unwrap();
        drop(pipe);publish_event(event,format!("ABANDONED {pid}")).unwrap();return;
    }
    if role=="invalid" {
        let peer=Peer::current().unwrap();let id=Identity::new(&plan,&peer).unwrap();
        let h=unsafe {CreateFileW(id.names[0].as_ptr(),0xc0000000,0,ptr::null_mut(),3,0,ptr::null_mut())};assert_ne!(h,INVALID);let pipe=Handle(h);
        let mode=3;assert_ne!(unsafe {SetNamedPipeHandleState(pipe.0,&mode,ptr::null(),ptr::null())},0);
        write(pipe.0,b"FM-ACT01invalid profile identity!!!extra extra").unwrap();
        let end=Instant::now()+Duration::from_secs(3);loop {let mut byte=[9];match read(pipe.0,&mut byte){Ok(Some(1))=>{assert_eq!(byte[0],Reply::InvalidRequest.encode());break;},Ok(None)=>{},r=>panic!("invalid response {r:?}")};assert!(Instant::now()<end);thread::sleep(TICK);}
        publish_event(event,b"REJECTED").unwrap();return;
    }
    if let Err(error)=plan.admit_startup(None).and_then(|_|plan.check_test_install_owner()) {
        publish_event(event,format!("ERROR startup admission: {error}")).unwrap();return;
    }
    let started=Instant::now();
    let target=root.join("folder-target");
    let launch=if role.starts_with("open-v2"){coordinate_open(&plan,Some(&target))}else{coordinate(&plan,role!="open")};
    let primary=match launch {
        Ok(Launch::Activated)=>{publish_event(event,format!("ACTIVATED {}",started.elapsed().as_millis())).unwrap();return;}
        Err(error)=>{publish_event(event,format!("ERROR {error}")).unwrap();return;}
        Ok(Launch::Primary(primary))=>primary,
    };
    let _store=if role=="forged"{None}else{
        match crate::Store::open(plan.settings_directory.clone(),None){Ok((store,_))=>Some(store),Err(e)=>{publish_event(event,format!("STORE_ERROR {e}")).unwrap();return;}}
    };
    publish_event(&event,format!("PRIMARY {}",std::process::id())).unwrap();
    let delay=std::env::var("FM_INSTANCE_DELAY").unwrap().parse::<u64>().unwrap();
    let end=Instant::now()+Duration::from_secs(13);
    // Keep the real request alive without replying until the real pipe closes.
    // Dropping it first would manufacture a UI rejection instead of a disconnect.
    let mut held_request=None;
    while !root.join(format!("{name}.stop")).exists()&&Instant::now()<end {
        if role!="unready"&&role!="forged"&&started.elapsed()>=Duration::from_millis(delay) {
            if let Some(request)=primary.take_request(){
                assert!(!request.expired());
                if let Target::Path(path)=&request.target{fs::write(root.join(format!("{name}.target")),path.to_str().unwrap()).unwrap();}
                if role=="hold-ack" {
                    assert!(held_request.is_none());held_request=Some(request);
                    fs::write(root.join(format!("{name}.received")),b"REQUEST_HELD").unwrap();
                } else {
                    let accepted=role!="reject";append(&root.join(format!("{name}.acks")),if accepted{"UI_CONSUMER_ACCEPTED"}else{"UI_CONSUMER_REJECTED"});request.complete(accepted);
                }
            }
        }
        thread::sleep(TICK);
    }
    drop(primary);
    drop(held_request);
}
#[test]
fn concurrent_first_launch_has_one_owner_and_waits_for_ui_ack() {
    let mut f=Fixture::new("race");let a=f.spawn("a","p","race",350,None);let b=f.spawn("b","p","race",350,None);
    fs::write(f.root.join("go"),b"go").unwrap();let left=f.wait_file("a.event");let right=f.wait_file("b.event");
    // One event initially says PRIMARY; wait for the other process's ACK outcome.
    assert_ne!(left.starts_with("PRIMARY"),right.starts_with("PRIMARY"),"{left} / {right}");
    let (primary,secondary,si)=if left.starts_with("PRIMARY"){("a","b",b)}else{("b","a",a)};
    let outcome=f.wait_file(&format!("{secondary}.event"));assert!(outcome.starts_with("ACTIVATED"),"{outcome}");
    f.finish(si,true);f.stop(primary);f.finish(if si==a {b}else{a},true);
    assert_eq!(fs::read_to_string(f.root.join(format!("{primary}.acks"))).unwrap().lines().count(),1);
}
#[test]
fn startup_wait_continuous_activation_and_normal_restart() {
    let mut f=Fixture::new("activation");let p=f.spawn("p","p","primary",700,None);assert!(f.wait_file("p.event").starts_with("PRIMARY"));
    for n in 0..6 {let name=format!("s{n}");let s=f.spawn(&name,"p","secondary",0,None);assert!(f.wait_file(&format!("{name}.event")).starts_with("ACTIVATED"));f.finish(s,true);}
    assert_eq!(fs::read_to_string(f.root.join("p.acks")).unwrap().lines().count(),6);
    f.stop("p");f.finish(p,true);let r=f.spawn("restart","p","primary",0,None);assert!(f.wait_file("restart.event").starts_with("PRIMARY"));f.stop("restart");f.finish(r,true);
}
#[test]
fn abnormal_exit_releases_kernel_endpoint_and_settings_lock() {
    let mut f=Fixture::new("crash");let p=f.spawn("p","p","primary",0,None);assert!(f.wait_file("p.event").starts_with("PRIMARY"));
    let settings=f.root.join("p/data/settings-v1");assert!(settings.join("owner.lock").exists());
    fs::write(settings.join("preserve.txt"),b"unchanged").unwrap();
    f.children[p].kill().unwrap();f.children[p].wait().unwrap();
    let r=f.spawn("r","p","primary",0,None);assert!(f.wait_file("r.event").starts_with("PRIMARY"));f.stop("r");f.finish(r,true);
    assert_eq!(fs::read(settings.join("preserve.txt")).unwrap(),b"unchanged");assert!(settings.join("owner.lock").exists());
}
#[test]
fn different_profiles_and_partial_override_collisions_are_isolated() {
    let mut f=Fixture::new("identity");let a=f.spawn("a","a","primary",0,None);let b=f.spawn("b","b","primary",0,None);
    assert!(f.wait_file("a.event").starts_with("PRIMARY"));assert!(f.wait_file("b.event").starts_with("PRIMARY"));
    let data=f.root.join("a/data");let settings=data.join("settings-v1");
    let otherdata=f.root.join("no-data-write");let othersettings=f.root.join("no-settings-write");
    for (name,d,s) in [("same-settings",&otherdata,&settings),("same-data",&data,&othersettings)] {
        let c=f.spawn(name,"unused","secondary",0,Some((d,s)));assert!(f.wait_file(&format!("{name}.event")).starts_with("ERROR"));f.finish(c,true);
    }
    assert!(!otherdata.exists());assert!(!othersettings.exists());assert!(!f.root.join("a.acks").exists());assert!(!f.root.join("b.acks").exists());
    let alias_data=PathBuf::from(data.to_str().unwrap().to_uppercase());
    let alias_settings=PathBuf::from(settings.to_str().unwrap().to_uppercase());
    let alias=f.spawn("alias","unused","secondary",0,Some((&alias_data,&alias_settings)));
    assert!(f.wait_file("alias.event").starts_with("ACTIVATED"));f.finish(alias,true);
    assert_eq!(fs::read_to_string(f.root.join("a.acks")).unwrap().lines().count(),1);
    let open=f.spawn("open","a","open",0,None);assert!(f.wait_file("open.event").contains("不转发 --open"));f.finish(open,true);
    f.stop("a");f.stop("b");f.finish(a,true);f.finish(b,true);
}
#[test]
fn unknown_settings_owner_is_not_swallowed_or_replaced() {
    let mut f=Fixture::new("unknown-owner");let p=f.spawn("legacy","p","legacy",0,None);assert_eq!(f.wait_file("legacy.event"),"LEGACY");
    let settings=f.root.join("p/data/settings-v1");let before=fs::read_dir(&settings).unwrap().map(|e|e.unwrap().file_name()).collect::<Vec<_>>();
    let c=f.spawn("c","p","primary",0,None);assert!(f.wait_file("c.event").starts_with("STORE_ERROR"));f.finish(c,true);
    assert_eq!(before,fs::read_dir(settings).unwrap().map(|e|e.unwrap().file_name()).collect::<Vec<_>>());f.stop("legacy");f.finish(p,true);
}
#[test]
fn forged_executable_endpoint_and_invalid_payload_are_rejected() {
    let mut f=Fixture::new("untrusted");fs::copy(std::env::current_exe().unwrap(),f.root.join("other-image.exe")).unwrap();
    let p=f.spawn("forged","fake","forged",0,None);assert!(f.wait_file("forged.event").starts_with("PRIMARY"));
    let c=f.spawn("c","fake","secondary",0,None);assert!(f.wait_file("c.event").contains("not this executable identity"));f.finish(c,true);
    assert!(!f.root.join("fake").exists());f.stop("forged");f.finish(p,true);
    let p=f.spawn("p","real","primary",0,None);assert!(f.wait_file("p.event").starts_with("PRIMARY"));
    let c=f.spawn("invalid","real","invalid",0,None);assert_eq!(f.wait_file("invalid.event"),"REJECTED");f.finish(c,true);
    assert!(!f.root.join("p.acks").exists());f.stop("p");f.finish(p,true);
}
#[test]
fn unready_primary_times_out_without_second_writer() {
    let mut f=Fixture::new("unready");let p=f.spawn("p","p","unready",0,None);assert!(f.wait_file("p.event").starts_with("PRIMARY"));
    let start=Instant::now();let c=f.spawn("c","p","secondary",0,None);let result=f.wait_file("c.event");
    assert!(result.starts_with("ERROR"),"{result}");assert!(start.elapsed()>=Duration::from_secs(9));assert!(start.elapsed()<Duration::from_secs(12));f.finish(c,true);
    assert!(!f.root.join("p.acks").exists());f.stop("p");f.finish(p,true);
}
#[test]
fn ui_rejection_is_not_a_successful_secondary_exit_or_new_owner() {
    let mut f=Fixture::new("ui-reject");let p=f.spawn("p","p","reject",0,None);assert!(f.wait_file("p.event").starts_with("PRIMARY"));
    let c=f.spawn("c","p","secondary",0,None);assert!(f.wait_file("c.event").contains(Reply::Unknown.message()));f.finish(c,true);
    assert_eq!(fs::read_to_string(f.root.join("p.acks")).unwrap().trim(),"UI_CONSUMER_REJECTED");
    assert!(f.children[p].try_wait().unwrap().is_none());f.stop("p");f.finish(p,true);
}

// Present only in the test EXE, including for the old-logic negative control.
// The child really connects/closes before the production ConnectNamedPipe call.
// Probe the real Win32 state without disconnecting or replacing its result.
pub(super) fn before_accept(pipe:H,slot:usize,stop:&AtomicBool) {
    if slot!=0 {return;}
    let Some(root)=std::env::var_os("FM_INSTANCE_ACCEPT_GATE").filter(|s|!s.is_empty()).map(PathBuf::from) else{return;};
    let hold=root.join("preaccept.hold");
    let Ok(phase)=fs::read_to_string(&hold) else{return;};
    // A reused instance needs one NOWAIT call to become connectable after
    // DisconnectNamedPipe. Pause only after that listener preparation, before
    // the subsequent call that admits the new peer. Initial negative-control
    // scheduling remains unchanged.
    if phase!="initial" {
        let available=unsafe {ConnectNamedPipe(pipe,ptr::null_mut())}!=0;
        let code=io::Error::last_os_error().raw_os_error();
        append(&root.join("preaccept.listening"),&format!("{phase} available={available} error={code:?}"));
        assert!(available||code==Some(536),"reuse gate was not listening: {available}/{code:?}");
    }
    fs::write(root.join("preaccept.paused"),&phase).unwrap();
    let end=Instant::now()+Duration::from_secs(5);
    while hold.exists()&&!stop.load(Ordering::Acquire) {
        assert!(Instant::now()<end,"test accept gate exceeded budget");thread::sleep(TICK);
    }
    if stop.load(Ordering::Acquire){return;}
    let connected=unsafe {ConnectNamedPipe(pipe,ptr::null_mut())}!=0;
    let code=io::Error::last_os_error().raw_os_error();
    append(&root.join("preaccept.observed"),&format!("{phase} slot={slot} connected={connected} error={code:?}"));
    assert!(!connected&&code==Some(232),"gate did not reach real ERROR_NO_DATA: {connected}/{code:?}");
}
fn wait_phase(root:&Path,phase:&str) {
    let end=Instant::now()+Duration::from_secs(5);
    while fs::read_to_string(root.join("preaccept.paused")).ok().as_deref()!=Some(phase) {
        assert!(Instant::now()<end,"accept gate did not pause at {phase}");thread::sleep(TICK);
    }
}
#[test]
fn preaccept_disconnect_then_legal_secondary_recovers_same_owner() {
    let mut f=Fixture::new("preaccept-disconnect");
    let settings=f.root.join("p/data/settings-v1");fs::create_dir_all(&settings).unwrap();
    let config=serde_json::to_vec(&crate::Snapshot{schema:crate::SCHEMA,revision:7,preferences:crate::Preferences::default()}).unwrap();
    fs::write(settings.join("settings.json"),&config).unwrap();
    fs::write(f.root.join("preaccept.hold"),b"initial").unwrap();
    let primary=f.spawn("owner","p","disconnect-owner",0,None);
    let owner=f.wait_file("owner.event");assert!(owner.starts_with("PRIMARY"));
    let pid=owner.split_whitespace().nth(1).unwrap();
    for (phase,index) in [("initial",0),("after-activation",1)] {
        if index!=0 {fs::write(f.root.join("preaccept.hold"),phase).unwrap();}
        wait_phase(&f.root,phase);
        let aborted_name=format!("aborted{index}");let aborted=f.spawn(&aborted_name,"p","abandon",0,None);
        assert_eq!(f.wait_file(&format!("{aborted_name}.event")),format!("ABANDONED {pid}"));f.finish(aborted,true);
        // Remove only this newly created fixture's own gate, never a product lock.
        fs::remove_file(f.root.join("preaccept.hold")).unwrap();
        let legitimate_name=format!("legal{index}");let legitimate=f.spawn(&legitimate_name,"p","secondary",0,None);
        let result=f.wait_file(&format!("{legitimate_name}.event"));
        println!("DISCONNECT_RECOVERY {phase} owner={pid} result={result}");
        assert!(result.starts_with("ACTIVATED"),"{phase}: legal secondary did not recover: {result}");f.finish(legitimate,true);
        assert!(f.children[primary].try_wait().unwrap().is_none());
        assert_eq!(fs::read(settings.join("settings.json")).unwrap(),config);
        assert_eq!(fs::read_to_string(f.root.join("owner.acks")).unwrap().lines().count(),index+1);
    }
    let observed=fs::read_to_string(f.root.join("preaccept.observed")).unwrap();
    assert_eq!(observed.lines().count(),2);assert_eq!(observed.matches("error=Some(232)").count(),2);
    println!("{observed}");f.stop("owner");f.finish(primary,true);
    assert_eq!(fs::read(settings.join("settings.json")).unwrap(),config);
}

// Only the test EXE can pause an already authenticated client. Gates never
// replace a Win32 return value; the real owner exits normally while it is held.
pub(super) fn client_gate(phase:&str) {
    if std::env::var("FM_INSTANCE_CLIENT_GATE").ok().as_deref()!=Some(phase) {return;}
    let root=PathBuf::from(std::env::var_os("FM_INSTANCE_ROOT").unwrap());
    let name=std::env::var("FM_INSTANCE_NAME").unwrap();
    fs::write(root.join(format!("{name}.{phase}.paused")),b"PAUSED").unwrap();
    let end=Instant::now()+Duration::from_secs(5);
    while !root.join(format!("{name}.release")).exists() {
        assert!(Instant::now()<end,"authenticated client gate exceeded budget");thread::sleep(TICK);
    }
}
pub(super) fn client_io_failure(phase:&str,error:&io::Error) {
    let Ok(root)=std::env::var("FM_INSTANCE_ROOT") else {return;};
    let name=std::env::var("FM_INSTANCE_NAME").unwrap();
    append(&PathBuf::from(root).join(format!("{name}.io-errors")),&format!("{phase} {:?}",error.raw_os_error()));
}
fn wait_exact_file(root:&Path,name:&str,expected:&str) {
    let end=Instant::now()+Duration::from_secs(5);
    while fs::read_to_string(root.join(name)).ok().as_deref()!=Some(expected) {
        assert!(Instant::now()<end,"fixture file {name} did not reach {expected}");thread::sleep(TICK);
    }
}
fn saved_settings(f:&Fixture)->(PathBuf,Vec<u8>) {
    let settings=f.root.join("p/data/settings-v1");fs::create_dir_all(&settings).unwrap();
    let config=serde_json::to_vec(&crate::Snapshot{schema:crate::SCHEMA,revision:7,preferences:crate::Preferences::default()}).unwrap();
    fs::write(settings.join("settings.json"),&config).unwrap();(settings,config)
}
fn assert_real_pipe_closed(f:&Fixture,name:&str) {
    let errors=fs::read_to_string(f.root.join(format!("{name}.io-errors"))).unwrap();
    let first=errors.lines().next().unwrap();
    assert!(matches!(first,"write Some(109)"|"write Some(232)"|"write Some(233)"|"read Some(109)"|"read Some(233)"),"unexpected real pipe failure: {errors}");
    println!("AUTHENTICATED_PIPE_CLOSED {first}");
}
fn disconnect_during_activation(phase:&str,owner_role:&str) {
    let mut f=Fixture::new(phase);let (settings,config)=saved_settings(&f);
    let p=f.spawn("owner","p",owner_role,0,None);let owner=f.wait_file("owner.event");assert!(owner.starts_with("PRIMARY"),"{owner}");
    let role=format!("pause-{phase}");let s=f.spawn("secondary","p",&role,0,None);
    wait_exact_file(&f.root,&format!("secondary.{phase}.paused"),"PAUSED");
    if phase=="after-write" {wait_exact_file(&f.root,"owner.received","REQUEST_HELD");}
    // Wait for the owned child to exit and release BOTH endpoint and Store.
    // No kill, lock deletion, fake error or replacement of the native pipe.
    f.stop("owner");f.finish(p,true);
    assert!(!f.root.join("owner.acks").exists());
    fs::write(f.root.join("secondary.release"),b"release").unwrap();
    let result=f.wait_file("secondary.event");
    assert_real_pipe_closed(&f,"secondary");
    assert!(result.starts_with("PRIMARY"),"{phase}: must re-coordinate after real owner exit, got {result}");
    assert_eq!(fs::read(settings.join("settings.json")).unwrap(),config);
    assert!(settings.join("owner.lock").exists());
    assert!(f.children[s].try_wait().unwrap().is_none());
    f.stop("secondary");f.finish(s,true);
    assert_eq!(fs::read(settings.join("settings.json")).unwrap(),config);
    assert_eq!(fs::read(f.root.join("keep.txt")).unwrap(),b"private repeat-launch fixture\r\n");
}
#[test]
fn authenticated_owner_exit_before_request_recoordinates_without_lock_removal() {
    disconnect_during_activation("before-write","primary");
}
#[test]
fn authenticated_owner_exit_while_waiting_for_ack_recoordinates_without_false_activation() {
    disconnect_during_activation("after-write","hold-ack");
}
#[test]
fn authenticated_disconnect_reauthenticates_replacement_owner() {
    let mut f=Fixture::new("replacement");let (settings,config)=saved_settings(&f);
    let p=f.spawn("owner","p","primary",0,None);assert!(f.wait_file("owner.event").starts_with("PRIMARY"));
    let s=f.spawn("secondary","p","pause-before-write",0,None);
    wait_exact_file(&f.root,"secondary.before-write.paused","PAUSED");
    f.stop("owner");f.finish(p,true);
    let r=f.spawn("replacement","p","primary",0,None);let owner=f.wait_file("replacement.event");assert!(owner.starts_with("PRIMARY"),"{owner}");
    fs::write(f.root.join("secondary.release"),b"release").unwrap();
    let result=f.wait_file("secondary.event");assert_real_pipe_closed(&f,"secondary");
    assert!(result.starts_with("ACTIVATED"),"must activate the replacement, not claim another writer: {result}");f.finish(s,true);
    assert_eq!(fs::read_to_string(f.root.join("replacement.acks")).unwrap().trim(),"UI_CONSUMER_ACCEPTED");
    assert!(!f.root.join("owner.acks").exists());assert!(f.children[r].try_wait().unwrap().is_none());
    assert_eq!(fs::read(settings.join("settings.json")).unwrap(),config);
    f.stop("replacement");f.finish(r,true);
    assert_eq!(fs::read(settings.join("settings.json")).unwrap(),config);
}
#[test]
fn explicit_open_collision_is_visible_and_never_becomes_restore_only() {
    let mut f=Fixture::new("open-boundary");let (settings,config)=saved_settings(&f);
    let p=f.spawn("owner","p","primary",0,None);assert!(f.wait_file("owner.event").starts_with("PRIMARY"));
    let s=f.spawn("open","p","open",0,None);let result=f.wait_file("open.event");
    assert!(result.starts_with("ERROR")&&result.contains("不转发 --open"),"{result}");f.finish(s,true);
    assert!(!f.root.join("owner.acks").exists());assert!(f.children[p].try_wait().unwrap().is_none());
    assert_eq!(fs::read(settings.join("settings.json")).unwrap(),config);f.stop("owner");f.finish(p,true);
}
#[test]
fn activation_completion_keeps_expiry_rejection_and_cancellation_boundaries() {
    for (expired,restored,expected) in [(false,true,true),(false,false,false),(true,true,false)] {
        let (tx,rx)=mpsc::sync_channel(1);
        let now=Instant::now();let deadline=if expired {now-Duration::from_secs(1)}else{now+Duration::from_secs(60)};
        Activation{reply:tx,deadline,target:Target::Activate}.complete(restored);assert_eq!(rx.try_recv().unwrap()==Reply::Accepted,expected);
    }
    let (tx,rx)=mpsc::sync_channel(1);
    drop(Activation{reply:tx,deadline:Instant::now()+Duration::from_secs(60),target:Target::Activate});
    assert_eq!(rx.try_recv(),Err(mpsc::TryRecvError::Disconnected));
    let (tx,rx)=mpsc::sync_channel(1);drop(rx);
    Activation{reply:tx,deadline:Instant::now()+Duration::from_secs(60),target:Target::Activate}.complete(true);
}
#[test]
fn folder_default_request_reaches_existing_primary() {
 let mut f=Fixture::new("folder-open");
 fs::create_dir(f.root.join("folder-target")).unwrap();
 let primary=f.spawn("p","profile","primary",0,None);assert!(f.wait_file("p.event").starts_with("PRIMARY"));
 let second=f.spawn("s","profile","open-v2",0,None);
 let outcome=f.wait_file("s.event");assert!(outcome.starts_with("ACTIVATED"),"directory request rejected: {outcome}");f.finish(second,true);
 assert_eq!(f.wait_file("p.target"),f.root.join("folder-target").to_str().unwrap());
 assert_eq!(fs::read_to_string(f.root.join("p.acks")).unwrap().lines().count(),1);
 f.stop("p");f.finish(primary,true);
}
#[test] fn directory_ack_loss_never_replays_navigation_or_creates_new_writer(){
 let mut f=Fixture::new("open-ack-loss");let (settings,config)=saved_settings(&f);fs::create_dir(f.root.join("folder-target")).unwrap();
 let p=f.spawn("owner","p","hold-ack",0,None);assert!(f.wait_file("owner.event").starts_with("PRIMARY"));
 let s=f.spawn("secondary","p","open-v2-pause",0,None);
 wait_exact_file(&f.root,"secondary.after-write.paused","PAUSED");wait_exact_file(&f.root,"owner.received","REQUEST_HELD");
 f.stop("owner");f.finish(p,true);fs::write(f.root.join("secondary.release"),b"release").unwrap();
 let result=f.wait_file("secondary.event");assert!(result.starts_with("ERROR"),"uncertain directory request retried: {result}");f.finish(s,true);
 assert_eq!(fs::read(settings.join("settings.json")).unwrap(),config);assert!(!f.root.join("secondary.acks").exists());
}
#[test] fn folder_protocol_rejects_wrong_identity_length_and_virtual_paths(){
 let id=[9;32];let path=r"C:\owned samples\folder";let mut message=b"FM-OPN02".to_vec();message.extend_from_slice(&id);message.extend_from_slice(&(path.len() as u32).to_le_bytes());message.extend_from_slice(path.as_bytes());
 assert_eq!(decode_request(&message,&id),Some(Target::Path(PathBuf::from(path))));assert_eq!(decode_request(&message,&[8;32]),None);
 for n in 0..message.len(){assert_eq!(decode_request(&message[..n],&id),None);}
 let mut extra=message.clone();extra.push(0);assert_eq!(decode_request(&extra,&id),None);
 for text in ["relative",r"::{virtual}",r"C:\folder\..\other",r"\\.\PhysicalDrive0","C:\\bad\0name"]{assert!(validate_open(Path::new(text)).is_err());}
 assert!(validate_open(Path::new(&format!("C:\\{}","x".repeat(16385)))).is_err());
}

#[test]
fn complete_error_events_are_published_without_partial_destination() {
    let f = Fixture::new("event-publish");
    let event = f.root.join("test.event");
    assert!(!event.exists());
    publish_event(&event, b"ERROR real admission failure").unwrap();
    assert_eq!(f.wait_file("test.event"), "ERROR real admission failure");
    assert!(!event.with_extension("event-pending").exists());
}
