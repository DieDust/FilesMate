//! Supported interactive elevation launcher; never called by discovery/status/search.
//! Interactive UI actions and verified upgrade resumes use the same Windows permission flow.
use std::{ffi::c_void,fs::{File,OpenOptions},io::{self,Read},os::windows::{io::{AsRawHandle,RawHandle},fs::{OpenOptionsExt,MetadataExt},process::ExitStatusExt},path::{Path,PathBuf},process::{Child,ExitStatus},sync::mpsc::{self,Receiver}};
use sha2::{Digest,Sha256};
use std::sync::Arc;

#[path="lertaro_batch_approval.rs"]
mod batch;
#[path="lertaro_index_access.rs"]
pub(crate) mod index_access;
pub(crate) use batch::ApprovalBatch;
use crate::lertaro_live_driver::{ApprovalLauncher,LaunchFailure};
#[repr(C)]struct ShellExecuteInfo{size:u32,mask:u32,window:*mut c_void,verb:*const u16,file:*const u16,parameters:*const u16,directory:*const u16,show:i32,instance:*mut c_void,id_list:*mut c_void,class:*const u16,class_key:*mut c_void,hotkey:u32,icon:*mut c_void,process:*mut c_void}
#[link(name="shell32")]unsafe extern "system"{fn ShellExecuteExW(info:*mut ShellExecuteInfo)->i32;}
#[link(name="kernel32")]unsafe extern "system"{fn GetProcessId(h:*mut c_void)->u32;fn WaitForSingleObject(h:*mut c_void,ms:u32)->u32;fn GetExitCodeProcess(h:*mut c_void,code:*mut u32)->i32;fn CloseHandle(h:*mut c_void)->i32;}
#[link(name="ole32")]unsafe extern "system"{fn CoInitializeEx(reserved:*mut c_void,flags:u32)->i32;fn CoUninitialize();}
struct Com;impl Com{fn enter()->Result<Self,LaunchFailure>{if unsafe{CoInitializeEx(std::ptr::null_mut(),2|4)}<0{return Err(LaunchFailure::NotStarted("系统授权线程初始化失败".into()))}Ok(Self)}}impl Drop for Com{fn drop(&mut self){unsafe{CoUninitialize();}}}
pub(crate) struct ApprovedProcess{handle:*mut c_void,pid:u32,_pins:Vec<File>}
unsafe impl Send for ApprovedProcess{}
// Unexpected owner drop must not unlock a still-running elevated payload.
// Wait failure or inability to start the waiter retains handles until parent exit;
// it is not reported as Closed. Parent process exit itself remains a separate boundary.
fn exit_signaled(wait:u32)->bool{wait==0}
fn retain_until_exit(handle:*mut c_void,pins:Vec<File>){
 if handle.is_null(){std::mem::forget(pins);return}
 if exit_signaled(unsafe{WaitForSingleObject(handle,0)}){unsafe{CloseHandle(handle);}return}
 let retained=std::sync::Arc::new(std::sync::Mutex::new(Some((handle as usize,pins))));let worker=retained.clone();
 let spawned=std::thread::Builder::new().name("fm-live-exit-guard".into()).spawn(move||{let resource=worker.lock().unwrap_or_else(|e|e.into_inner()).take();if let Some((raw,pins))=resource{let handle=raw as *mut c_void;if exit_signaled(unsafe{WaitForSingleObject(handle,u32::MAX)}){unsafe{CloseHandle(handle);}drop(pins);}else{std::mem::forget((raw,pins));}}});
 if spawned.is_err(){std::mem::forget(retained);}
}
impl Drop for ApprovedProcess{fn drop(&mut self){let handle=std::mem::replace(&mut self.handle,std::ptr::null_mut());retain_until_exit(handle,std::mem::take(&mut self._pins));}}
pub(crate) enum Process{Ordinary(Child),Approved(ApprovedProcess)}
impl From<Child>for Process{fn from(c:Child)->Self{Self::Ordinary(c)}}
impl AsRawHandle for Process{fn as_raw_handle(&self)->RawHandle{match self{Self::Ordinary(c)=>c.as_raw_handle(),Self::Approved(c)=>c.handle}}}
impl Process{pub fn id(&self)->u32{match self{Self::Ordinary(c)=>c.id(),Self::Approved(c)=>c.pid}}pub fn try_wait(&mut self)->io::Result<Option<ExitStatus>>{match self{Self::Ordinary(c)=>c.try_wait(),Self::Approved(c)=>{match unsafe{WaitForSingleObject(c.handle,0)}{258=>return Ok(None),0=>{},_=>return Err(io::Error::last_os_error())}let mut code=0;if unsafe{GetExitCodeProcess(c.handle,&mut code)}==0{return Err(io::Error::last_os_error())}Ok(Some(ExitStatus::from_raw(code)))}}}}
/// Digest must originate from the installed, verified application payload manifest,
/// never from SourceRecord or the source plan. Main must supply this explicitly.
pub(crate) struct WindowsApprovalLauncher{expected_payload:Vec<(PathBuf,String)>}
impl WindowsApprovalLauncher{pub fn from_compiled_payload(expected_payload:Vec<(PathBuf,String)>)->Result<Self,String>{
 if expected_payload.is_empty()||expected_payload.iter().any(|(p,h)|p.is_absolute()||p.components().any(|c|!matches!(c,std::path::Component::Normal(_)))||h.len()!=64||!h.bytes().all(|b|b.is_ascii_hexdigit())){return Err("缺少应用内固定的完整后台校验清单".into())}
 for required in ["FilesMate.Lertaro.LiveHost.exe","FilesMate.Lertaro.LiveHost.dll","FilesMate.Lertaro.LiveHost.runtimeconfig.json","FilesMate.Lertaro.LiveHost.deps.json","Lertaro.Core.dll","FilesMate.Lertaro.SourceCapture.exe","FilesMate.Lertaro.SourceCapture.dll","FilesMate.Lertaro.SourceCapture.runtimeconfig.json","FilesMate.Lertaro.SourceCapture.deps.json","FilesMate.Lertaro.Host.exe","FilesMate.Lertaro.Host.dll","FilesMate.Lertaro.Host.runtimeconfig.json","FilesMate.Lertaro.Host.deps.json"]{if !expected_payload.iter().any(|(p,_)|p==Path::new(required)){return Err("后台校验清单不完整".into())}}
 Ok(Self{expected_payload})}}
fn fixed_helper()->io::Result<PathBuf>{Ok(std::env::current_exe()?.parent().ok_or_else(||io::Error::other("application root missing"))?.join(r"companions\lertaro-live\FilesMate.Lertaro.LiveHost.exe"))}
fn arguments(args:&[String])->Result<String,LaunchFailure>{if args.len()!=7||args[0]!="--live-bootstrap"||args[1]!=std::process::id().to_string()||args[6].parse::<u64>().ok().filter(|v|*v>0).is_none(){return Err(LaunchFailure::NotStarted("后台启动参数无效".into()))}let mut seen=std::collections::HashSet::new();for s in &args[2..6]{if s.len()!=32||!s.bytes().all(|b|b.is_ascii_hexdigit())||!seen.insert(s.to_ascii_lowercase()){return Err(LaunchFailure::NotStarted("后台会话标识无效".into()))}}Ok(args.join(" "))}
fn wide(s:&std::ffi::OsStr)->Vec<u16>{use std::os::windows::ffi::OsStrExt;s.encode_wide().chain(Some(0)).collect()}
fn pin(path:&Path,sha:&str)->Result<File,LaunchFailure>{let mut f=OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(path).map_err(|_|LaunchFailure::NotStarted("后台文件不可用".into()))?;let m=f.metadata().map_err(|_|LaunchFailure::NotStarted("后台版本无法验证".into()))?;if !m.is_file()||m.file_attributes()&0x400!=0||m.len()>256*1024*1024{return Err(LaunchFailure::NotStarted("后台文件类型不符合已安装版本".into()))}let mut h=Sha256::new();let mut buf=[0;65536];loop{let n=f.read(&mut buf).map_err(|_|LaunchFailure::NotStarted("后台版本读取失败".into()))?;if n==0{break}h.update(&buf[..n]);}if format!("{:x}",h.finalize())!=sha.to_ascii_lowercase(){return Err(LaunchFailure::NotStarted("后台版本校验失败，未请求系统授权".into()))}Ok(f)}
fn pin_ancestor_directories(root: &Path) -> Result<Vec<File>, LaunchFailure> {
    let mut chain: Vec<_> = root.ancestors().collect();
    chain.reverse();
    chain.into_iter().map(|dir| {
        let sharing = if dir == root { 1 } else { 3 };
        let file = OpenOptions::new().read(true).share_mode(sharing).custom_flags(0x02200000)
            .open(dir).map_err(|_| LaunchFailure::NotStarted("后台目录无法固定".into()))?;
        let metadata = file.metadata().map_err(|_| LaunchFailure::NotStarted("后台目录无法验证".into()))?;
        if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 {
            return Err(LaunchFailure::NotStarted("后台路径含重解析节点".into()));
        }
        Ok(file)
    }).collect()
}
// Installation subtree only. Every actual payload leaf must be listed in the
// compiled trusted manifest. No SourceRecord-controlled or disk-read manifest.
fn pin_payload(helper:&Path,expected:&[(PathBuf,String)])->Result<Vec<File>,LaunchFailure>{
 let root=helper.parent().ok_or_else(||LaunchFailure::NotStarted("后台安装根缺失".into()))?;let app=std::env::current_exe().ok().and_then(|p|p.parent().map(Path::to_path_buf)).ok_or_else(||LaunchFailure::NotStarted("应用路径不可用".into()))?;
 if !root.starts_with(&app){return Err(LaunchFailure::NotStarted("后台不在固定应用目录".into()))}let mut pins=pin_ancestor_directories(root)?;
 let mut actual=std::collections::BTreeSet::new();let mut pending=vec![root.to_path_buf()];while let Some(dir)=pending.pop(){for entry in std::fs::read_dir(&dir).map_err(|_|LaunchFailure::NotStarted("后台文件清单读取失败".into()))?{let path=entry.map_err(|_|LaunchFailure::NotStarted("后台文件清单读取失败".into()))?.path();let m=std::fs::symlink_metadata(&path).map_err(|_|LaunchFailure::NotStarted("后台文件类型不可用".into()))?;if m.file_attributes()&0x400!=0{return Err(LaunchFailure::NotStarted("后台含不允许的重解析点".into()))}if m.is_dir(){let f=OpenOptions::new().read(true).share_mode(1).custom_flags(0x02200000).open(&path).map_err(|_|LaunchFailure::NotStarted("后台目录无法固定".into()))?;let actual=f.metadata().map_err(|_|LaunchFailure::NotStarted("后台目录句柄无法验证".into()))?;if !actual.is_dir()||actual.file_attributes()&0x400!=0{return Err(LaunchFailure::NotStarted("后台目录身份在固定期间变化".into()))}pins.push(f);pending.push(path)}else if m.is_file(){actual.insert(path.strip_prefix(root).unwrap().to_path_buf());}else{return Err(LaunchFailure::NotStarted("后台文件类型不支持".into()))}}}
 let wanted:std::collections::BTreeSet<_>=expected.iter().map(|(p,_)|p.clone()).collect();if actual!=wanted||wanted.len()!=expected.len(){return Err(LaunchFailure::NotStarted("后台内容与应用内可信清单不一致".into()))}for(p,h)in expected{pins.push(pin(&root.join(p),h)?);}Ok(pins)
}
fn elevate(helper: &Path, parameters: &str, pins: Vec<File>) -> Result<ApprovedProcess, LaunchFailure> {
    let _com = Com::enter()?;
    let file = wide(helper.as_os_str());
    let directory = wide(helper.parent().ok_or_else(|| LaunchFailure::NotStarted("后台目录缺失".into()))?.as_os_str());
    let verb = wide(std::ffi::OsStr::new("runas"));
    let params = wide(std::ffi::OsStr::new(parameters));
    let mut info: ShellExecuteInfo = unsafe { std::mem::zeroed() };
    info.size = std::mem::size_of::<ShellExecuteInfo>() as u32;
    info.mask = 0x40 | 0x100;
    info.verb = verb.as_ptr();
    info.file = file.as_ptr();
    info.parameters = params.as_ptr();
    info.directory = directory.as_ptr();
    info.show = 0;
    let ok = unsafe { ShellExecuteExW(&mut info) };
    let shell_error = if ok == 0 { io::Error::last_os_error().raw_os_error() } else { None };
    if !info.process.is_null() {
        let pid = unsafe { GetProcessId(info.process) };
        let process = ApprovedProcess { handle: info.process, pid, _pins: pins };
        if pid == 0 {
            return Err(LaunchFailure::Unknown("后台已请求启动，但进程身份尚未确认".into()));
        }
        return Ok(process);
    }
    if shell_error == Some(1223) { return Err(LaunchFailure::Cancelled); }
    let (unknown, detail) = crate::lertaro_live_driver::failure_notice::shell_no_process_failure(ok != 0, shell_error);
    Err(if unknown { LaunchFailure::Unknown(detail) } else { LaunchFailure::NotStarted(detail) })
}

impl WindowsApprovalLauncher {
    fn submit(&self, helper: PathBuf, args: Vec<String>, batch: Option<(Arc<ApprovalBatch>, PathBuf)>)
        -> Result<Receiver<Result<Process, LaunchFailure>>, LaunchFailure>
    {
        let expected = fixed_helper().map_err(|_| LaunchFailure::NotStarted("应用安装位置不可用".into()))?;
        if helper != expected {
            return Err(LaunchFailure::NotStarted("不允许启动来源配置指定的程序".into()));
        }

        let parameters = arguments(&args)?;
        let payload = self.expected_payload.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new().name("fm-live-approval".into()).spawn(move || {
            let result = (|| {
                let pins = pin_payload(&helper, &payload)?;
                match batch {
                    Some((batch, root)) => batch.launch(&helper, &payload, pins, &root, &parameters),
                    None => elevate(&helper, &parameters, pins).map(Process::Approved),
                }
            })();
            // Dropping an unclaimed receipt retains its payload and process
            // handle until the exact child exits, just like a claimed receipt.
            let _ = tx.send(result);
        }).map_err(|_| LaunchFailure::NotStarted("无法启动授权等待任务".into()))?;
        Ok(rx)
    }
}

impl ApprovalLauncher for WindowsApprovalLauncher {
    fn request(&mut self, helper: PathBuf, args: Vec<String>) -> Result<Receiver<Result<Process, LaunchFailure>>, LaunchFailure> {
        self.submit(helper, args, None)
    }

    fn request_in_batch(&mut self, helper: PathBuf, args: Vec<String>, batch: Arc<ApprovalBatch>, root: PathBuf)
        -> Result<Receiver<Result<Process, LaunchFailure>>, LaunchFailure>
    {
        self.submit(helper, args, Some((batch, root)))
    }
}

#[cfg(test)]mod tests{use super::*;fn args()->Vec<String>{vec!["--live-bootstrap".into(),std::process::id().to_string(),"10101010101010101010101010101010".into(),"20202020202020202020202020202020".into(),"30303030303030303030303030303030".into(),"40404040404040404040404040404040".into(),"1".into()]}
 #[test]fn exact_bootstrap_arguments_only_no_shell_metacharacters(){assert!(arguments(&args()).is_ok());let mut a=args();a[2]="x & calc".into();assert!(arguments(&a).is_err());let mut a=args();a[3]=a[2].clone();assert!(arguments(&a).is_err());let mut a=args();a.push("extra".into());assert!(arguments(&a).is_err());}
 #[test]fn executable_digest_required_before_any_authorization(){assert!(WindowsApprovalLauncher::from_compiled_payload(vec![]).is_err());assert!(WindowsApprovalLauncher::from_compiled_payload(vec![(PathBuf::from("FilesMate.Lertaro.LiveHost.exe"),"a".repeat(64))]).is_err());}
}

pub(crate) fn verify_installed_payload(expected:&[(PathBuf,String)])->Result<Vec<File>,LaunchFailure>{let helper=fixed_helper().map_err(|_|LaunchFailure::NotStarted("应用位置不可用".into()))?;pin_payload(&helper,expected)}

#[cfg(test)]mod payload_pin_tests{use super::*;
 fn fixture()->(PathBuf,Vec<(PathBuf,String)>){let exe=std::env::current_exe().unwrap();let app=exe.parent().unwrap();let base=PathBuf::from(std::env::var_os("FM_LERTARO_PIN_TEST_ROOT").expect("explicit owned pin fixture root"));assert!(base.is_absolute()&&base.starts_with(app)&&base.is_dir());let root=base.join(format!("pin-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir(&root).unwrap();let mut expected=Vec::new();for name in ["FilesMate.Lertaro.LiveHost.exe","Lertaro.Core.dll","owned.runtimeconfig.json"]{let bytes=format!("owned non-executable fixture {name}");std::fs::write(root.join(name),bytes.as_bytes()).unwrap();expected.push((PathBuf::from(name),format!("{:x}",Sha256::digest(bytes.as_bytes()))));}(root,expected)}
 #[test]#[ignore="explicit owned fixture only, never executes binaries"]fn complete_payload_pins_hold_dependency_against_write(){let(root,list)=fixture();let pins=pin_payload(&root.join("FilesMate.Lertaro.LiveHost.exe"),&list).unwrap();assert!(std::fs::OpenOptions::new().write(true).open(root.join("Lertaro.Core.dll")).is_err());drop(pins);assert!(std::fs::OpenOptions::new().write(true).open(root.join("Lertaro.Core.dll")).is_ok());}
 #[test]#[ignore="explicit owned fixture only, never modifies published bundle"]fn modified_dependency_rejected_before_authorization(){let(root,list)=fixture();std::fs::write(root.join("Lertaro.Core.dll"),b"owned changed fixture").unwrap();assert!(pin_payload(&root.join("FilesMate.Lertaro.LiveHost.exe"),&list).is_err());}
 #[test]#[ignore="explicit owned fixture only, keeps renamed evidence"]fn missing_dependency_rejected_before_authorization(){let(root,list)=fixture();std::fs::rename(root.join("Lertaro.Core.dll"),root.join("Lertaro.Core.dll.saved")).unwrap();assert!(pin_payload(&root.join("FilesMate.Lertaro.LiveHost.exe"),&list).is_err());}
}

#[cfg(test)]mod exit_guard_tests{use super::*;#[test]fn only_signaled_process_releases_payload(){assert!(exit_signaled(0));for uncertain in [258,u32::MAX,128,259]{assert!(!exit_signaled(uncertain));}}}

pub(crate) fn already_elevated() -> bool {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: *mut std::ffi::c_void, access: u32, token: *mut *mut std::ffi::c_void) -> i32;
        fn GetTokenInformation(token: *mut std::ffi::c_void, class: u32, information: *mut u32,
            size: u32, written: *mut u32) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" { fn GetCurrentProcess() -> *mut std::ffi::c_void; }
    let mut token = std::ptr::null_mut();
    let mut elevated = 0;
    let mut written = 0;
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), 0x0008, &mut token) == 0 { return false; }
        let owned = OwnedHandle::from_raw_handle(token);
        GetTokenInformation(owned.as_raw_handle(), 20, &mut elevated, 4, &mut written) != 0
            && written == 4 && elevated != 0
    }
}
