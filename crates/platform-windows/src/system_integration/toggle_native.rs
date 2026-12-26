//! Exact-byte HKCU adapter. Only the finite values used by toggle_policy are writable.
//! No recursive key deletion; checked writes explicitly do not promise atomic CAS.
use super::toggle_policy::{Backend,Raw,Gate,DIRECTORY,DIRECTORY_OPEN,DIRECTORY_OPEN_COMMAND,DIRECTORY_EXPLORE,DIRECTORY_EXPLORE_COMMAND,ExploreKeys,FOLDER,RUN,JOURNAL,DEFAULT_VERB,SECONDARY_VERB,RECYCLE_BIN};
use std::{ffi::c_void,ptr};
type H=*mut c_void;
const HKCU:H=0x80000001u32 as i32 as isize as H;
const HKCR:H=0x80000000u32 as i32 as isize as H;
const POLICY:&str=r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";
#[link(name="advapi32")] unsafe extern "system" {
 fn RegOpenKeyExW(key:H,path:*const u16,options:u32,access:u32,out:*mut H)->i32;
 fn RegCreateKeyExW(key:H,path:*const u16,reserved:u32,class:*mut u16,options:u32,access:u32,security:*const c_void,out:*mut H,disposition:*mut u32)->i32;
 fn RegQueryValueExW(key:H,name:*const u16,reserved:*mut u32,kind:*mut u32,data:*mut u8,bytes:*mut u32)->i32;
 fn RegSetValueExW(key:H,name:*const u16,reserved:u32,kind:u32,data:*const u8,bytes:u32)->i32;
 fn RegDeleteKeyW(key:H,path:*const u16)->i32;
 fn RegDeleteValueW(key:H,name:*const u16)->i32;
 fn RegCloseKey(key:H)->i32;
 fn RegEnumValueW(key:H,index:u32,name:*mut u16,len:*mut u32,reserved:*mut u32,kind:*mut u32,data:*mut u8,bytes:*mut u32)->i32;
 fn RegEnumKeyExW(key:H,index:u32,name:*mut u16,len:*mut u32,reserved:*mut u32,class:*mut u16,classlen:*mut u32,time:*mut c_void)->i32;
}
fn wide(s:&str)->Vec<u16>{s.encode_utf16().chain(Some(0)).collect()}
fn error(c:i32)->String{format!("Windows：{}",std::io::Error::from_raw_os_error(c))}
struct Key(H);impl Drop for Key{fn drop(&mut self){unsafe{RegCloseKey(self.0);}}}
pub(super) struct CurrentUser;

pub(super) struct FolderRegistrationLock(windows::Win32::Foundation::HANDLE);

impl FolderRegistrationLock {
    pub(super) fn acquire() -> Result<Self, String> {
        use windows::Win32::{Foundation::*, System::Threading::*};
        let handle = unsafe { CreateMutexW(None, false, windows::core::w!("Local\\FilesMate.DefaultFolders-v1")) }
            .map_err(|error| error.to_string())?;
        match unsafe { WaitForSingleObject(handle, 2000) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(handle)),
            _ => {
                let _ = unsafe { CloseHandle(handle) };
                Err("文件夹打开方式正在由另一个 FilesMate 窗口更新".into())
            }
        }
    }
}

impl Drop for FolderRegistrationLock {
    fn drop(&mut self) {
        let _ = unsafe { windows::Win32::System::Threading::ReleaseMutex(self.0) };
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.0) };
    }
}

fn writable(key:&str,name:&str)->bool {
 if key==JOURNAL{return matches!(name,"Startup"|"DefaultFolders"|"RecycleBin");}
 if key==RUN{return name=="FilesMate";}
 if matches!(key,DIRECTORY_OPEN_COMMAND|DIRECTORY_EXPLORE_COMMAND){return name.is_empty();}
 if key==RECYCLE_BIN { return name.is_empty(); }
 let recycle_open = format!(r"{RECYCLE_BIN}\open");
 if key==recycle_open { return name=="FilesMate.Owner"; }
 if key==format!(r"{recycle_open}\command") { return name.is_empty(); }
 [DIRECTORY,FOLDER].iter().any(|root|{
  (key==*root && name.is_empty()) || [DEFAULT_VERB,SECONDARY_VERB].iter().any(|id| {
   let verb=format!(r"{root}\{id}");
   (key==verb&&matches!(name,""|"FilesMate.Owner"))||(key==format!(r"{verb}\command")&&name.is_empty())
  })
 })
}
fn contract_key(root:H,path:&str,values:&[&str],children:&[&str])->Result<bool,String>{
 let mut h=ptr::null_mut();let path=wide(path);let code=unsafe{RegOpenKeyExW(root,path.as_ptr(),0,9,&mut h)};
 if code==2{return Ok(true);}if code!=0{return Err(error(code));}let key=Key(h);
 for subkey in [false,true]{
  let mut finished=false;
  for index in 0..32 {
   let mut buffer=[0u16;1024];let mut len=buffer.len() as u32;
   let code=if subkey{unsafe{RegEnumKeyExW(key.0,index,buffer.as_mut_ptr(),&mut len,ptr::null_mut(),ptr::null_mut(),ptr::null_mut(),ptr::null_mut())}}
    else{unsafe{RegEnumValueW(key.0,index,buffer.as_mut_ptr(),&mut len,ptr::null_mut(),ptr::null_mut(),ptr::null_mut(),ptr::null_mut())}};
   if code==259{finished=true;break;}if code!=0{return Err(error(code));}
   if len as usize>buffer.len(){return Err("系统登记名字长度变化".into());}
   let name=String::from_utf16(&buffer[..len as usize]).map_err(|e|e.to_string())?;
   if !(if subkey{children}else{values}).iter().any(|allowed|name.eq_ignore_ascii_case(allowed)){return Ok(false);}
  }
  if !finished{return Ok(false);}
 }
 Ok(true)
}
fn has_key(root: H, path: &str) -> Result<bool, String> {
    let mut handle = ptr::null_mut();
    match unsafe { RegOpenKeyExW(root,wide(path).as_ptr(),0,9,&mut handle) } {
        0 => { drop(Key(handle)); Ok(true) },
        2 => Ok(false),
        code => Err(error(code)),
    }
}

fn fixed_local_target(exe:&std::path::Path)->Result<bool,String>{
  // A disconnected share or removable volume is not an uninstalled copy.
  let Some(std::path::Component::Prefix(prefix))=exe.components().next() else {return Ok(false)};
  let std::path::Prefix::Disk(letter)=prefix.kind() else {return Ok(false)};
  #[link(name="kernel32")] unsafe extern "system" {fn GetDriveTypeW(root:*const u16)->u32;}
  let root=[letter as u16,58,92,0];
  if unsafe{GetDriveTypeW(root.as_ptr())} != 3 {return Ok(false);}
  for path in exe.ancestors().skip(1) {
   use std::os::windows::fs::MetadataExt;
   match std::fs::symlink_metadata(path) {
    Ok(meta) if meta.file_attributes() & 0x400 != 0 => return Ok(false),
    Err(e) if e.kind()!=std::io::ErrorKind::NotFound => return Ok(false),
    _ => {}
   }
  }
  Ok(true)
 }

// Only prune an emptied key on a verb we have just detached. Never delete
// shell roots, delegates, a non-empty key, or any registry tree recursively.
fn remove_empty_handler_key(path:&str) -> Result<(),String>{
    if !contract_key(HKCU,path,&[],&[])? {return Ok(());}
    match unsafe { RegDeleteKeyW(HKCU,wide(path).as_ptr()) } {
        0|2=>Ok(()),
        code=>Err(error(code)),
    }
}

fn prune_detached_verb(key:&str) -> Result<(),String>{
    // Called only after deleting an exact value on the finite write list.
    if !matches!(key,DIRECTORY|FOLDER|RECYCLE_BIN|RUN|JOURNAL) {
        remove_empty_handler_key(key)?;
        if let Some(verb)=key.strip_suffix(r"\command"){
            remove_empty_handler_key(verb)?;
        }
    }
    Ok(())
}

// A previous uninstaller may have deleted only values. A completely empty
// product-specific verb is evidence for retiring its empty literal-open stub.
// No foreign verb, named value or non-empty command gets deleted here.
pub(super) fn prune_old_empty_verbs() -> Result<(),String> {
    let mut identified=false;
    for base in [DIRECTORY,FOLDER] {
        for name in [DEFAULT_VERB,SECONDARY_VERB] {
            let verb=format!(r"{base}\{name}");
            let mut key=ptr::null_mut();
            if unsafe{RegOpenKeyExW(HKCU,wide(&verb).as_ptr(),0,9,&mut key)}!=0 {continue;}
            drop(Key(key));
            let command=format!(r"{verb}\command");
            if contract_key(HKCU,&verb,&[],&["command"])? && contract_key(HKCU,&command,&[],&[])? {
                identified=true;
                prune_detached_verb(&command)?;
            }
        }
    }
    if identified && contract_key(HKCU,DIRECTORY_OPEN,&[],&["command"])? {
        prune_detached_verb(DIRECTORY_OPEN_COMMAND)?;
    }
    Ok(())
}

impl Backend for CurrentUser {
 fn read(&mut self,key:&str,name:&str)->Result<Option<Raw>,String>{
  if !writable(key,name)&&!(key==POLICY&&name=="DisableCurrentUserRun"){return Err("拒绝非有限系统目标".into());}
  let mut h=ptr::null_mut();let path=wide(key);let label=wide(name);
  let code=unsafe{RegOpenKeyExW(HKCU,path.as_ptr(),0,1,&mut h)};
  if code==2{return Ok(None);}if code!=0{return Err(error(code));}let handle=Key(h);
  let(mut kind,mut length)=(0,0);
  let code=unsafe{RegQueryValueExW(handle.0,label.as_ptr(),ptr::null_mut(),&mut kind,ptr::null_mut(),&mut length)};
  if code==2{return Ok(None);}if code!=0{return Err(error(code));}
  let limit=if key==JOURNAL{1048576}else{65536};if length>limit{return Err("系统登记值过大，未更改".into());}
  let expected_kind=kind;let expected_length=length;let mut data=vec![0u8;length as usize];
  let code=unsafe{RegQueryValueExW(handle.0,label.as_ptr(),ptr::null_mut(),&mut kind,data.as_mut_ptr(),&mut length)};
  if code!=0{return Err(error(code));}if kind!=expected_kind||length!=expected_length{return Err("登记值在读取中变化".into());}
  Ok(Some(Raw{kind,bytes:data}))
 }
 fn checked_write(&mut self,key:&str,name:&str,expected:Option<&Raw>,new:Option<&Raw>)->Result<(),String>{
  if !writable(key,name){return Err("拒绝非有限写入目标".into());}
  if self.read(key,name)?.as_ref()!=expected{return Err("登记值已被其他程序修改".into());}
  let mut h=ptr::null_mut();let path=wide(key);let label=wide(name);
  let code=if new.is_some(){unsafe{RegCreateKeyExW(HKCU,path.as_ptr(),0,ptr::null_mut(),0,3,ptr::null(),&mut h,ptr::null_mut())}}
   else{unsafe{RegOpenKeyExW(HKCU,path.as_ptr(),0,3,&mut h)}};
  if code==2&&new.is_none(){return Ok(());}if code!=0{return Err(error(code));}let handle=Key(h);
  // Win32 has no value CAS here. A non-cooperating writer can race the final check.
  if self.read(key,name)?.as_ref()!=expected{return Err("写入前登记已变化".into());}
  let code=if let Some(v)=new{unsafe{RegSetValueExW(handle.0,label.as_ptr(),0,v.kind,v.bytes.as_ptr(),v.bytes.len() as u32)}}else{unsafe{RegDeleteValueW(handle.0,label.as_ptr())}};
  if code!=0&&!(code==2&&new.is_none()){return Err(error(code));}
  if self.read(key,name)?.as_ref()!=new{return Err("登记写入后回读不一致".into());}
  drop(handle);
  if new.is_none() && expected.is_some() && key!=DIRECTORY_EXPLORE_COMMAND {
      prune_detached_verb(key)?;
  }
  Ok(())
 }
 fn installed_target_missing(&mut self, exe:&std::path::Path)->Result<bool,String>{
    if !fixed_local_target(exe)? { return Ok(false); }
    self.portable_target_missing(exe)
 }
 fn verified_install(&mut self, exe:&std::path::Path)->Result<bool,String>{
    use std::{fs, os::windows::fs::MetadataExt, io::Read};
    if !fixed_local_target(exe)? { return Ok(false); }
    let Some(parent) = exe.parent() else {return Ok(false)};
    let marker = parent.join(".filesmate-test-beta-owner.json");
    for file in [exe, marker.as_path()] {
        let Ok(meta)=fs::symlink_metadata(file) else{return Ok(false)};
        if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {return Ok(false);}
    }
    let mut buf=Vec::new();
    fs::File::open(&marker).and_then(|f|f.take(262145).read_to_end(&mut buf)).map_err(|e|e.to_string())?;
    if buf.len()>262144{return Ok(false);}
    let Ok(meta)=serde_json::from_slice::<serde_json::Value>(&buf) else{return Ok(false)};
    Ok(meta["schema"]==2 && matches!(meta["product_id"].as_str(),Some("FilesMate.TestBeta.StartupP0"|"FilesMate.TestBeta.Latest"))
        && meta["install_root"].as_str().is_some_and(|s|s.eq_ignore_ascii_case(&parent.to_string_lossy()))
        && meta["files"].as_array().is_some_and(|files|files.iter().any(|entry|entry["path"]=="filesmate-rust.exe")))
 }
 fn folder_contract(&mut self,verb_name:&str)->Result<bool,String>{
  for root in [DIRECTORY,FOLDER]{
   let verb=format!("{root}\\{verb_name}");
   let mut h=ptr::null_mut();let path=wide(&verb);let machine=0x80000002u32 as i32 as isize as H;
   let code=unsafe{RegOpenKeyExW(machine,path.as_ptr(),0,1,&mut h)};
   if code==0{let _key=Key(h);return Ok(false);}if code!=2{return Err(error(code));}
   if !contract_key(HKCU,&verb,&["","FilesMate.Owner"],&["command"])?||!contract_key(HKCU,&format!("{verb}\\command"),&[""],&[])?{return Ok(false);}
  }
  Ok(true)
 }
 fn explicit_open_contract(&mut self)->Result<bool,String>{
  // A delegate, DDE or drop target can take precedence over the command.
  // Check the merged view that ShellExecute will actually read.
  let open=DIRECTORY_OPEN.strip_prefix(r"Software\Classes\").unwrap();
  let command=DIRECTORY_OPEN_COMMAND.strip_prefix(r"Software\Classes\").unwrap();
  Ok(contract_key(HKCR,open,&["","Icon","MultiSelectModel"],&["command"])?
      &&contract_key(HKCR,command,&[""],&[])?)
 }
 fn explore_slot(&mut self) -> Result<Option<ExploreKeys>, String> {
    let machine=0x80000002u32 as i32 as isize as H;
    // Read both scopes as well as the merged class. Even a named value,
    // delegate, DDE handler or non-standard subkey disqualifies the slot.
    if has_key(machine,DIRECTORY_EXPLORE)? {return Ok(None);}
    for (root,prefix) in [(HKCR,r"Software\Classes\"),(HKCU,"")] {
        let verb=DIRECTORY_EXPLORE.strip_prefix(prefix).unwrap();
        let command=DIRECTORY_EXPLORE_COMMAND.strip_prefix(prefix).unwrap();
        if !contract_key(root,verb,&[],&["command"])? ||
           !contract_key(root,command,&[],&[])? {return Ok(None);}
    }
    Ok(Some(if has_key(HKCU,DIRECTORY_EXPLORE_COMMAND)? {ExploreKeys::Command}
        else if has_key(HKCU,DIRECTORY_EXPLORE)? {ExploreKeys::Verb}
        else {ExploreKeys::Absent}))
 }
 fn restore_explore_keys(&mut self,keys:ExploreKeys)->Result<(),String> {
    // Only remove keys we introduced. Never prune an old empty command.
    if keys!=ExploreKeys::Command { remove_empty_handler_key(DIRECTORY_EXPLORE_COMMAND)?; }
    if keys==ExploreKeys::Absent { remove_empty_handler_key(DIRECTORY_EXPLORE)?; }
    Ok(())
 }
 fn recycle_contract(&mut self)->Result<bool,String>{
    let root=RECYCLE_BIN.strip_prefix(r"Software\Classes\").unwrap();
    let open=format!(r"{root}\open");
    Ok(contract_key(HKCR,&open,&["","FilesMate.Owner"],&["command"])?
        && contract_key(HKCR,&format!(r"{open}\command"),&[""],&[])?)
 }
 fn startup_gate(&mut self)->Result<Gate,String>{
  if let Some(v)=self.read(POLICY,"DisableCurrentUserRun")? {
   if v.kind!=4||v.bytes.len()!=4{return Ok(Gate::Unknown);}
   if v.bytes==1u32.to_le_bytes(){return Ok(Gate::Disabled);}
  }
  // An unpackaged Run entry has no documented StartupTask enablement readback.
  // Do not guess StartupApproved binary flags, overwrite Windows disablement,
  // or claim matching Run bytes prove actual enabled execution.
  Ok(Gate::Unknown)
 }
}

pub(super) fn notify_folder_associations(){
 #[link(name="shell32")]
 unsafe extern "system" {fn SHChangeNotify(event:i32,flags:u32,first:*const c_void,second:*const c_void);}
 const SHCNE_ASSOCCHANGED:i32=0x08000000;
 unsafe{SHChangeNotify(SHCNE_ASSOCCHANGED,0,ptr::null(),ptr::null());}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system_integration::toggle_policy::{Plan, State, Toggle};
    use std::{process::Command, time::{SystemTime, UNIX_EPOCH}};

    const HKLM: H = 0x80000002u32 as i32 as isize as H;
    const CHILD: &str = "FILESMATE_TEST_PORTABLE_REGISTRY_CHILD";

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegOverridePredefKey(key: H, replacement: H) -> i32;
        fn RegDeleteTreeW(key: H, path: *const u16) -> i32;
    }

    struct TemporaryRegistry {
        path: Vec<u16>,
        remapped: Vec<(H, Key)>,
    }

    impl TemporaryRegistry {
        fn new(name: &str) -> Self {
            let path = wide(name);
            let mut handle = ptr::null_mut();
            let mut created = 0;
            let status = unsafe {
                RegCreateKeyExW(HKCU, path.as_ptr(), 0, ptr::null_mut(), 0, 0xf003f,
                    ptr::null(), &mut handle, &mut created)
            };
            assert_eq!(status, 0);
            let root = Key(handle);
            assert_eq!(created, 1, "expected a new test key");
            let mut temporary = Self { path, remapped: Vec::new() };
            for (predefined, label) in [(HKCR, "Classes"), (HKLM, "Machine"), (HKCU, "User")] {
                let label = wide(label);
                let mut handle = ptr::null_mut();
                let status = unsafe {
                    RegCreateKeyExW(root.0, label.as_ptr(), 0, ptr::null_mut(), 0, 0xf003f,
                        ptr::null(), &mut handle, ptr::null_mut())
                };
                assert_eq!(status, 0);
                let handle = Key(handle);
                assert_eq!(unsafe { RegOverridePredefKey(predefined, handle.0) }, 0);
                temporary.remapped.push((predefined, handle));
            }
            temporary
        }
    }

    impl Drop for TemporaryRegistry {
        fn drop(&mut self) {
            while let Some((predefined, _handle)) = self.remapped.pop() {
                let _ = unsafe { RegOverridePredefKey(predefined, ptr::null_mut()) };
            }
            let status = unsafe { RegDeleteTreeW(HKCU, self.path.as_ptr()) };
            if !std::thread::panicking() {
                assert_eq!(status, 0, "temporary test registry cleanup");
            }
        }
    }

    fn run_in_child(test: &str) -> bool {
        if std::env::var_os(CHILD).is_none() {
            let child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test, "--test-threads=1", "--nocapture"])
                .env(CHILD, "1").output().unwrap();
            let output = String::from_utf8_lossy(&child.stdout);
            assert!(child.status.success() && output.contains("1 passed"),
                "{output}\n{}", String::from_utf8_lossy(&child.stderr));
            return true;
        }
        false
    }

    #[test]
    fn missing_installer_folder_repair_in_isolated_native_registry() {
        use crate::system_integration::toggle_policy::folder_repair::{Failure, Repair};
        if run_in_child("system_integration::toggle_native::tests::missing_installer_folder_repair_in_isolated_native_registry") { return; }
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let _keys = TemporaryRegistry::new(&format!(r"Software\FilesMate-Repair-QA-{}-{nonce}", std::process::id()));
        let mut registry = CurrentUser;
        let root = std::env::temp_dir().join(format!("fm-repair-{nonce}"));
        std::fs::create_dir(&root).unwrap();
        let exe = root.join("filesmate-rust.exe");
        let plan = Plan::new(exe.to_str().unwrap(), Toggle::DefaultFolders).unwrap();
        let defaults = [(DIRECTORY, "old-directory"), (FOLDER, "old-folder"),
            (DIRECTORY_OPEN_COMMAND, "old-open"), (RECYCLE_BIN, "old-recycle")];
        for (key, value) in defaults {
            registry.checked_write(key, "", None, Some(&Raw::sz(value))).unwrap();
        }
        for keep_receipt in [true, false] {
            std::fs::write(&exe, b"test fixture only").unwrap();
            assert_eq!(plan.set(&mut registry, true), Ok(State::On));
            let receipt = registry.read(JOURNAL, "DefaultFolders").unwrap().unwrap();
            if !keep_receipt {
                registry.checked_write(JOURNAL, "DefaultFolders", Some(&receipt), None).unwrap();
            }
            assert!(Repair::inspect().unwrap().is_none(), "live copy must not be touched");
            std::fs::remove_file(&exe).unwrap();
            let approved = Repair::inspect().unwrap().unwrap();
            assert_eq!(approved.has_receipt(), keep_receipt);
            assert!(matches!(approved.test_commit(&mut registry, &root.join("missing")), Err(Failure::Backup)));
            assert_eq!(plan.status(&mut registry).unwrap(), if keep_receipt {State::On} else {State::Conflict});
            std::fs::write(&exe, b"reinstall during confirmation").unwrap();
            assert!(matches!(approved.test_commit(&mut registry, &root), Err(Failure::Review)));
            std::fs::remove_file(&exe).unwrap();
            let backup = approved.test_commit(&mut registry, &root).unwrap();
            let data: serde_json::Value = serde_json::from_slice(&std::fs::read(&backup).unwrap()).unwrap();
            assert_eq!(data["root"], "HKCU");
            assert_eq!(data["values"].as_array().unwrap().len(), 10 + usize::from(keep_receipt));
            std::fs::remove_file(&backup).unwrap();
            for (key, value) in defaults {
                let expected = (keep_receipt || key == RECYCLE_BIN).then(|| Raw::sz(value));
                assert_eq!(registry.read(key, "").unwrap(), expected);
            }
            assert_eq!(registry.read(JOURNAL, "DefaultFolders").unwrap(), None);
            assert!(Repair::inspect().unwrap().is_none());
        }
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn uninstall_must_not_leave_a_dead_open_command_when_receipt_was_cleaned() {
        if run_in_child("system_integration::toggle_native::tests::uninstall_must_not_leave_a_dead_open_command_when_receipt_was_cleaned") { return; }
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let _keys = TemporaryRegistry::new(&format!(r"Software\FilesMate-Uninstall-QA-{}-{nonce}", std::process::id()));
        let mut registry = CurrentUser;
        let exe = std::env::current_exe().unwrap();
        let plan = Plan::new(exe.to_str().unwrap(), Toggle::DefaultFolders).unwrap();
        assert_eq!(plan.set(&mut registry, true), Ok(State::On));
        let receipt = registry.read(JOURNAL, "DefaultFolders").unwrap().unwrap();
        registry.checked_write(JOURNAL, "DefaultFolders", Some(&receipt), None).unwrap();
        crate::system_integration::restore_default_folders_for_uninstall().unwrap();
        {
            assert!(registry.read(DIRECTORY_OPEN_COMMAND, "").unwrap().is_none(), "reported success with stale Directory open");
            assert_eq!(registry.explore_slot().unwrap(),Some(ExploreKeys::Absent));
            assert!(registry.read(DIRECTORY, "").unwrap().is_none(), "reported success with stale Directory selector");
            assert!(registry.read(FOLDER, "").unwrap().is_none(), "reported success with stale Folder selector");
        }
    }

    #[test]
    fn setup_repair_reclaim_and_uninstall_both_handlers_in_isolated_registry() {
        if run_in_child("system_integration::toggle_native::tests::setup_repair_reclaim_and_uninstall_both_handlers_in_isolated_registry") { return; }
        use crate::system_integration::{repair_associations_after_install,restore_default_folders_for_uninstall};
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let _keys = TemporaryRegistry::new(&format!(r"Software\FilesMate-Reclaim-QA-{}-{nonce}",std::process::id()));
        let mut b = CurrentUser;
        let exe = std::env::current_exe().unwrap();
        let old = std::env::temp_dir().join(format!("fm-deleted-{nonce}")).join("filesmate-rust.exe");
        let make = |owner:&std::path::Path| [Toggle::DefaultFolders, Toggle::RecycleBin]
            .map(|t| Plan::new(owner.to_str().unwrap(),t).unwrap());
        let current = make(&exe);
        for (previous, remove_journal) in [(&exe,true),(&old,false),(&old,true)] {
            for plan in make(previous) {
                assert_eq!(plan.set(&mut b,true),Ok(State::On));
                if remove_journal {
                    let receipt=b.read(JOURNAL,plan.journal_name()).unwrap();
                    b.checked_write(JOURNAL,plan.journal_name(),receipt.as_ref(),None).unwrap();
                }
            }
            if remove_journal {
                for plan in &current {
                    let chosen = plan.clone().resolve_folder(&mut b).unwrap();
                    assert_eq!(chosen.control_status(&mut b),Ok(State::Repairable));
                }
            }
            repair_associations_after_install().unwrap();
            repair_associations_after_install().unwrap();
            assert_eq!(b.read(DIRECTORY,"").unwrap(),None);
            assert_eq!(b.read(FOLDER,"").unwrap(),None);
            for plan in &current {
                assert_eq!(plan.control_status(&mut b),Ok(State::Off));
                assert_eq!(plan.set(&mut b,true),Ok(State::On));
            }
            // Healthy upgrades must not turn a real user's choices off.
            repair_associations_after_install().unwrap();
            for plan in &current {assert_eq!(plan.control_status(&mut b),Ok(State::On));}
            restore_default_folders_for_uninstall().unwrap();
            for plan in &current {assert_eq!(plan.control_status(&mut b),Ok(State::Off));}
            for path in [DIRECTORY_OPEN.to_owned(),format!(r"{RECYCLE_BIN}\open"),format!(r"{FOLDER}\{DEFAULT_VERB}")] {
                let mut h=ptr::null_mut();
                assert_eq!(unsafe{RegOpenKeyExW(HKCU,wide(&path).as_ptr(),0,1,&mut h)},2,"leftover key {path}");
            }
        }
    }

    #[test]
    fn uninstall_restores_installed_handlers_in_isolated_native_registry() {
        if run_in_child("system_integration::toggle_native::tests::uninstall_restores_installed_handlers_in_isolated_native_registry") { return; }
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let _keys = TemporaryRegistry::new(&format!(r"Software\FilesMate-Uninstall-QA-{}-{nonce}", std::process::id()));
        let mut registry = CurrentUser;
        let exe = std::env::current_exe().unwrap();
        let defaults = [(DIRECTORY, "old-directory"), (FOLDER, "old-folder"),
            (DIRECTORY_OPEN_COMMAND, "old-open"), (RECYCLE_BIN, "old-recycle")];
        for (key, value) in defaults {
            registry.checked_write(key, "", None, Some(&Raw::sz(value))).unwrap();
        }
        for toggle in [Toggle::DefaultFolders, Toggle::RecycleBin] {
            let plan = Plan::new(exe.to_str().unwrap(), toggle).unwrap();
            assert_eq!(plan.set(&mut registry, true), Ok(State::On));
            assert!(registry.read(JOURNAL, plan.journal_name()).unwrap().is_some());
        }
        for (key, value) in defaults {
            assert_ne!(registry.read(key, "").unwrap(), Some(Raw::sz(value)));
        }
        crate::system_integration::restore_default_folders_for_uninstall().unwrap();
        for (key, value) in defaults {
            assert_eq!(registry.read(key, "").unwrap(), Some(Raw::sz(value)));
        }
        for name in ["DefaultFolders", "RecycleBin"] {
            assert_eq!(registry.read(JOURNAL, name).unwrap(), None);
        }
    }

    #[test]
    fn portable_registration_in_isolated_native_registry() {
        if run_in_child("system_integration::toggle_native::tests::portable_registration_in_isolated_native_registry") { return; }
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let _registry = TemporaryRegistry::new(&format!(r"Software\FilesMate-Portable-QA-{}-{nonce}", std::process::id()));
        let before = Raw::sz("test shell default");
        let original = std::env::temp_dir().join(format!("fm-old-{nonce}")).join("filesmate-rust.exe");
        let relocated = std::env::temp_dir().join(format!("fm-new-{nonce}")).join("filesmate-rust.exe");
        let old = Plan::portable_folders(original.to_str().unwrap()).unwrap();
        let moved = Plan::portable_folders(relocated.to_str().unwrap()).unwrap();
        let mut registry = CurrentUser;
        registry.checked_write(DIRECTORY, "", None, Some(&before)).unwrap();
        assert_eq!(old.set(&mut registry, true), Ok(State::On));
        assert_eq!(registry.read(DIRECTORY_OPEN_COMMAND, "").unwrap(),
            Some(Raw::sz(&format!("\"{}\" --portable --open \"%1\"", original.display()))));
        assert_eq!(moved.status(&mut registry), Ok(State::MovedPortable));
        assert_eq!(moved.set(&mut registry, false), Ok(State::Off));
        assert_eq!(registry.read(DIRECTORY, "").unwrap(), Some(before.clone()));
        assert_eq!(registry.read(DIRECTORY_OPEN_COMMAND, "").unwrap(), None);
        assert_eq!(registry.read(JOURNAL, "DefaultFolders").unwrap(), None);
        assert_eq!(moved.set(&mut registry, true), Ok(State::On));
        assert_eq!(registry.read(DIRECTORY_OPEN_COMMAND, "").unwrap(),
            Some(Raw::sz(&format!("\"{}\" --portable --open \"%1\"", relocated.display()))));
        assert_eq!(moved.set(&mut registry, false), Ok(State::Off));

        let recycle = Plan::portable_recycle(relocated.to_str().unwrap()).unwrap();
        let selector = Raw::sz("WindowsChoice");
        registry.checked_write(RECYCLE_BIN, "", None, Some(&selector)).unwrap();
        let command = format!(r"{RECYCLE_BIN}\open\command");
        assert_eq!(recycle.status(&mut registry), Ok(State::Off));
        assert_eq!(recycle.set(&mut registry, true), Ok(State::On));
        assert_eq!(registry.read(&command, "").unwrap(),
            Some(Raw::sz(&format!("\"{}\" --portable --open-recycle-bin", relocated.display()))));
        assert_eq!(registry.read(RECYCLE_BIN, "").unwrap(), Some(Raw::sz("open")));
        assert_eq!(registry.read(DIRECTORY_OPEN_COMMAND, "").unwrap(), None);
        recycle.restore_owned_folders(&mut registry).unwrap();
        assert_eq!(registry.read(RECYCLE_BIN, "").unwrap(), Some(selector));
        assert_eq!(registry.read(&command, "").unwrap(), None);
        assert_eq!(registry.read(JOURNAL, "RecycleBin").unwrap(), None);
        // Simulate an unrelated handler on the merged Directory open verb.
        let key = wide(r"Directory\shell\open\command");
        let mut delegate = ptr::null_mut();
        assert_eq!(unsafe { RegCreateKeyExW(HKCR, key.as_ptr(), 0, ptr::null_mut(), 0, 0xf003f,
            ptr::null(), &mut delegate, ptr::null_mut()) }, 0);
        let delegate = Key(delegate);
        let name = wide("DelegateExecute");
        let value = Raw::sz("test delegate");
        assert_eq!(unsafe { RegSetValueExW(delegate.0, name.as_ptr(), 0, value.kind,
            value.bytes.as_ptr(), value.bytes.len() as u32) }, 0);
        let folders = Plan::new(r"C:\Fixture\filesmate-rust.exe", Toggle::DefaultFolders).unwrap();
        let original = Raw::sz("previous open command");
        registry.checked_write(DIRECTORY_OPEN_COMMAND, "", None, Some(&original)).unwrap();
        for plan in [folders, moved] {
            assert_eq!(plan.control_status(&mut registry), Ok(State::Off));
            assert_eq!(plan.set(&mut registry, true), Ok(State::DefaultOnly));
            assert_eq!(registry.read(DIRECTORY, "").unwrap(), Some(Raw::sz(DEFAULT_VERB)));
            assert_eq!(registry.read(FOLDER, "").unwrap(), Some(Raw::sz(DEFAULT_VERB)));
            assert_eq!(registry.read(DIRECTORY_OPEN_COMMAND, "").unwrap(), Some(original.clone()));
            assert!(!plan.upgrade_default_folders(&mut registry).unwrap());
            assert_eq!(plan.set(&mut registry, false), Ok(State::Off));
            assert_eq!(registry.read(DIRECTORY, "").unwrap(), Some(before.clone()));
            assert_eq!(registry.read(JOURNAL, "DefaultFolders").unwrap(), None);
            assert_eq!(registry.read(DIRECTORY_OPEN_COMMAND, "").unwrap(), Some(original.clone()));
        }
        let mut len = 0;
        assert_eq!(unsafe { RegQueryValueExW(delegate.0, name.as_ptr(), ptr::null_mut(),
            ptr::null_mut(), ptr::null_mut(), &mut len) }, 0);
        assert_eq!(len as usize, value.bytes.len());
    }

    #[test]
    fn directory_explore_respects_key_shape_and_merged_handlers() {
        if run_in_child("system_integration::toggle_native::tests::directory_explore_respects_key_shape_and_merged_handlers") {return;}
        fn create(root:H, key:&str, value:Option<(&str,&str)>) {
            let mut h=ptr::null_mut();
            assert_eq!(unsafe{RegCreateKeyExW(root,wide(key).as_ptr(),0,ptr::null_mut(),0,0xf003f,
                ptr::null(),&mut h,ptr::null_mut())},0);
            let k=Key(h);
            if let Some((name,data))=value {
                let val=Raw::sz(data);
                assert_eq!(unsafe{RegSetValueExW(k.0,wide(name).as_ptr(),0,val.kind,val.bytes.as_ptr(),val.bytes.len() as u32)},0);
            }
        }
        let path=std::env::current_exe().unwrap();
        let plan=Plan::new(path.to_str().unwrap(),Toggle::DefaultFolders).unwrap();
        for (case,expected) in [
            ("absent",Some(ExploreKeys::Absent)),("verb",Some(ExploreKeys::Verb)),
            ("empty",Some(ExploreKeys::Command)),("delegate",None),
            ("machine",None),("custom",None),("extension",None),
        ] {
            let nonce=SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let _scope=TemporaryRegistry::new(&format!(r"Software\FilesMate-Explore-{}-{nonce}-{case}",std::process::id()));
            let mut b=CurrentUser;
            let cls=r"Folder\shell\explore\command";
            create(HKCR,cls,Some(("DelegateExecute","system")));
            match case {
                "verb"=>create(HKCU,DIRECTORY_EXPLORE,None),
                "empty"=>create(HKCU,DIRECTORY_EXPLORE_COMMAND,None),
                "delegate"=>create(HKCR,r"Directory\shell\explore\command",Some(("DelegateExecute","foreign"))),
                "machine"=>create(HKLM,DIRECTORY_EXPLORE_COMMAND,Some(("","provider"))),
                "custom"=>create(HKCU,DIRECTORY_EXPLORE_COMMAND,Some(("","third-party"))),
                "extension"=>create(HKCU,&format!(r"{DIRECTORY_EXPLORE}\ddeexec"),None),
                _=>{}
            }
            assert_eq!(b.explore_slot().unwrap(),expected);
            let prior=b.read(DIRECTORY_EXPLORE_COMMAND,"").unwrap();
            assert_eq!(plan.set(&mut b,true),Ok(State::On));
            assert_eq!(b.read(DIRECTORY_EXPLORE_COMMAND,"").unwrap(),
                expected.map(|_|plan.entries[8].value.clone()).or_else(||prior.clone()));
            plan.clone().restore_for_removal(&mut b).unwrap();
            assert_eq!(b.explore_slot().unwrap(),expected);
            assert_eq!(b.read(DIRECTORY_EXPLORE_COMMAND,"").unwrap(),prior);
            assert!(!contract_key(HKCR,cls,&[],&[]).unwrap());
            assert!(contract_key(HKCR,cls,&["DelegateExecute"],&[]).unwrap());
        }
    }
}
