//! Private worker protocol. Only this held broker Child may be terminated.
use super::*;
use std::{io::{Read,Write,BufRead,BufReader},process::{Command,Stdio},os::windows::process::CommandExt,sync::mpsc};
use serde_json::{json,Value};
#[path="office_native_find.rs"] mod find;
#[path="office_native_chrome.rs"] mod chrome;
#[link(name="user32")]unsafe extern "system"{fn IsWindow(hwnd:isize)->i32;fn IsChild(parent:isize,child:isize)->i32;fn GetWindowThreadProcessId(hwnd:isize,pid:*mut u32)->u32;fn ShowWindowAsync(hwnd:isize,how:i32)->i32;
 fn IsWindowVisible(hwnd: isize) -> i32;
 fn GetWindow(hwnd: isize, command: u32) -> isize;
 fn GetWindowRect(hwnd: isize, rect: *mut ScreenRect) -> i32;
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ScreenRect { left: i32, top: i32, right: i32, bottom: i32 }
fn preview_child_visible(proxy: isize, pid: u32, parent: isize) -> bool {
    if !own(proxy, pid, parent) { return false; }
    unsafe {
        if IsWindowVisible(proxy) == 0 { return false; }
        let mut viewport = ScreenRect::default();
        if GetWindowRect(proxy, &mut viewport) == 0 { return false; }
        let mut child = GetWindow(proxy, 5); // GW_CHILD
        for _ in 0..32 {
            if child == 0 { break; }
            let mut rect = ScreenRect::default();
            if IsWindowVisible(child) != 0 && GetWindowRect(child, &mut rect) != 0
                && rect.right.min(viewport.right) > rect.left.max(viewport.left) + 2
                && rect.bottom.min(viewport.bottom) > rect.top.max(viewport.top) + 2 {
                return true;
            }
            child = GetWindow(child, 2); // GW_HWNDNEXT
        }
    }
    false
}
#[link(name="advapi32")]unsafe extern "system"{fn RegOpenKeyExW(key:isize,path:*const u16,options:u32,access:u32,result:*mut isize)->i32;fn RegQueryValueExW(key:isize,value:*const u16,reserved:*mut u32,kind:*mut u32,data:*mut u8,len:*mut u32)->i32;fn RegCloseKey(key:isize)->i32;}
fn own(h:isize,pid:u32,parent:isize)->bool{unsafe{let mut owner=0;IsWindow(h)!=0&&GetWindowThreadProcessId(h,&mut owner)!=0&&owner==pid&&IsWindow(parent)!=0&&IsChild(parent,h)!=0}}
pub(super)fn hide_owned(h:isize,pid:u32,parent:isize){if own(h,pid,parent){unsafe{ShowWindowAsync(h,0);}}}
fn value(path:&str,name:Option<&str>,view:u32)->Option<String>{let wide:Vec<u16>=path.encode_utf16().chain(Some(0)).collect();let name=name.map(|text|text.encode_utf16().chain(Some(0)).collect::<Vec<_>>());let mut h=0;unsafe{if RegOpenKeyExW(0x80000000u32 as i32 as isize,wide.as_ptr(),0,0x20019|view,&mut h)!=0{return None;}let mut kind=0;let mut len=8192;let mut data=vec![0u16;4096];let result=RegQueryValueExW(h,name.as_ref().map_or(std::ptr::null(),|text|text.as_ptr()),std::ptr::null_mut(),&mut kind,data.as_mut_ptr().cast(),&mut len);RegCloseKey(h);if result!=0||!matches!(kind,1|2)||len<2||len>8192{return None;}Some(String::from_utf16_lossy(&data[..(len as usize/2).saturating_sub(1)]))}}
const HANDLERS: [(&str, &str, &str); 3] = [
    ("docx", "84F66100-FF7C-4FB4-B0C0-02CD7FB668FE", "0C7FEF07-DCD9-4120-9647-D1CE32F289CD"),
    ("xlsx", "00020827-0000-0000-C000-000000000046", "E260F96C-8EF4-4C24-A2B9-455F1D116531"),
    ("pptx", "65235197-874B-4A07-BDC5-E65EA825B718", "A1BBCFD9-B54C-443D-BC56-0BC3840120DB"),
];

fn registered(id: &str, view: u32) -> bool {
    let class = format!(r"CLSID\{{{id}}}");
    if value(&format!(r"{class}\LocalServer32"), None, view).is_some_and(|s| !s.trim().is_empty()) {
        return true;
    }
    let has_inproc = value(&format!(r"{class}\InprocServer32"), None, view).is_some_and(|s| !s.trim().is_empty());
    let app_id = value(&class, Some("AppID"), view).filter(|id| id.len() == 38 && id.starts_with('{') && id.ends_with('}'));
    has_inproc && app_id
        .and_then(|id| value(&format!(r"AppID\{id}"), Some("DllSurrogate"), view))
        .is_some_and(|exe| exe.trim_matches('"').rsplit(['\\', '/']).next()
            .is_some_and(|leaf| leaf.eq_ignore_ascii_case("prevhost.exe")))
}

fn providers(
    ext: &str,
    is_registered: impl Fn(&str, u32) -> bool,
) -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    const X64: (&str, u32) = ("x64", 0x100);
    const X86: (&str, u32) = ("x86", 0x200);
    HANDLERS.into_iter().filter(move |&(kind, _, _)| kind == ext)
        .flat_map(|(_, office, wps)| [
            (office, "Microsoft Office", [X64, X86]),
            (wps, "WPS Office", [X86, X64]),
        ])
        .filter_map(move |(id, name, architectures)| architectures.into_iter()
            .find(|&(_, view)| is_registered(id, view))
            .map(|(arch, _)| (id, arch, name)))
}

#[cfg(test)]
mod provider_tests {
    use super::*;

    #[test]
    fn office_is_first_with_both_installed() {
        let (_, office, wps) = HANDLERS[0];
        let actual = providers("docx", |_, _| true).collect::<Vec<_>>();
        assert_eq!(actual, [(office, "x64", "Microsoft Office"), (wps, "x86", "WPS Office")]);
    }

    #[test]
    fn missing_office_uses_registered_wps_bitness() {
        let (_, _, wps) = HANDLERS[1];
        let actual = providers("xlsx", |id, view| id == wps && view == 0x100).collect::<Vec<_>>();
        assert_eq!(actual, [(wps, "x64", "WPS Office")]);
        assert_eq!(providers("xlsx", |_, _| false).count(), 0);
    }
}
struct RequestFolder {
    root: PathBuf,
    config: PathBuf,
    snapshots: PathBuf,
}
impl RequestFolder {
    fn create(nonce: &str) -> std::io::Result<Self> {
        let root=std::env::temp_dir().join(format!("FilesMate-Office-{nonce}"));
        std::fs::create_dir(&root)?;
        let owned=Self { config:root.join("request.json"),snapshots:root.join("snapshots"),root };
        std::fs::create_dir(&owned.snapshots)?;
        Ok(owned)
    }
}
impl Drop for RequestFolder {
    fn drop(&mut self) {
        let _=std::fs::remove_file(&self.config);
        // The worker removes its own content. These calls only remove empty folders.
        let _=std::fs::remove_dir(&self.snapshots);
        let _=std::fs::remove_dir(&self.root);
    }
}

fn write(pipe:&mut impl Write,nonce:&str,kind:&str,v:Option<Viewport>)->std::io::Result<()>{let data=if let Some(v)=v{json!({"nonce":nonce,"type":kind,"x":v.x,"y":v.y,"width":v.width,"height":v.height})}else{json!({"nonce":nonce,"type":kind})};serde_json::to_writer(&mut *pipe,&data)?;pipe.write_all(b"\n")?;pipe.flush()}

struct PreviewFailure {
    message: &'static str,
    drawing_width: Option<i32>,
    was_presented: bool,
}

impl From<&'static str> for PreviewFailure {
    fn from(message: &'static str) -> Self {
        Self { message, drawing_width: None, was_presented: false }
    }
}

pub(super)fn run(file:LocatedFile,version:(u64,u64),shared:Arc<Shared>){
 let extension=file.path.extension().and_then(|value|value.to_str()).unwrap_or("").to_ascii_lowercase();
 let mut result=Err(PreviewFailure::from("未安装可用组件，显示只读摘要"));
 let mut wps=false;
  for (id,arch,provider) in providers(&extension, registered) {
     if shared.cancel.load(Ordering::Acquire){break;}
     *shared.proxy.lock().unwrap()=None;
     shared.presented.store(false, Ordering::Release);
     wps=provider=="WPS Office";
     result=run_inner(&file,version,&shared,id,arch,provider);
     // A provider already shown for this document keeps the preview session.
     // On a real late failure return to the FilesMate body instead of trying
     // another provider over the visible search results.
     if result.is_ok() || result.as_ref().is_err_and(|failure| failure.was_presented) { break; }
 }
 *shared.proxy.lock().unwrap()=None;
 if shared.cancel.load(Ordering::Acquire) {
     *shared.status.lock().unwrap()=Status::Stopped;
 } else if let Err(failure)=result {
     let status=match failure.drawing_width {
         Some(width) if wps=>Status::RetryAfterWiden(width),
         _=>Status::Failed(failure.message.into()),
     };
     *shared.status.lock().unwrap()=status;
 }
}
fn run_inner(file:&LocatedFile,version:(u64,u64),shared:&Arc<Shared>,id:&str,arch:&str,provider:&'static str)->Result<(),PreviewFailure>{
 let began=Instant::now();let viewport=loop{if shared.cancel.load(Ordering::Acquire){return Ok(());}if let Some(v)=*shared.viewport.lock().unwrap(){if v.width>0&&v.height>0{break v;}}if began.elapsed()>Duration::from_secs(5){return Err("视口不可用，显示只读摘要".into());}std::thread::sleep(Duration::from_millis(25));};
 *shared.status.lock().unwrap()=Status::Opening;
 let exe=std::env::current_exe().map_err(|_|"预览宿主不可用，显示只读摘要")?;let bin=exe.parent().ok_or("预览宿主不可用，显示只读摘要")?;let broker=bin.join(format!("filesmate-office-preview-{arch}.exe"));if !broker.is_file(){return Err("预览宿主不可用，显示只读摘要".into());}
 let nonce=format!("{}-{}-{}",std::process::id(),crate::next(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
 let owned=RequestFolder::create(&nonce).map_err(|_|"预览缓存不可用，显示只读摘要")?;
 let config=&owned.config;
 let snapshot_root=&owned.snapshots;
 let request=json!({"nonce":nonce,"parent":viewport.parent,"client_pid":std::process::id(),"source":file.path,"snapshot_root":snapshot_root,"volume":file.id.volume,"object":file.id.object,"bytes":version.0,"modified_ms":version.1,"clsid":id,"x":viewport.x,"y":viewport.y,"width":viewport.width,"height":viewport.height});
 {let mut f=std::fs::OpenOptions::new().write(true).create_new(true).open(config).map_err(|_|"预览请求不可用")?;
  serde_json::to_writer(&mut f,&request).map_err(|_|"预览请求不可用")?;}
 let spawned=Command::new(&broker).arg(config).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(0x08000000).spawn();
 let mut child=spawned.map_err(|_|"预览宿主无法启动，显示只读摘要")?;let pid=child.id();let mut input=child.stdin.take().unwrap();let output=child.stdout.take().unwrap();let(tx,rx)=mpsc::sync_channel(32);
 std::thread::spawn(move||{let mut reader=BufReader::new(output);loop{let mut line=Vec::new();let count=reader.by_ref().take(16385).read_until(b'\n',&mut line);if !matches!(count,Ok(n)if n>0)||line.len()>16384||line.last()!=Some(&b'\n'){break;}if let Ok(value)=serde_json::from_slice::<Value>(&line){if tx.send(value).is_err(){break;}}else{break;}}});
  let mut geometry=viewport;let mut shown=false;let mut ready=false;let mut failure=None;let mut closing=None;let started=Instant::now();
  let resize_interval = Duration::from_millis(44);
  let mut last_resize = started - resize_interval;
  let mut first_show = None;
  let mut last_probe = last_resize;
  let mut find_key_down = false;
  let mut was_presented = false;
  let mut find_worker = None;
  let mut wps_clip = (provider == "WPS Office").then(|| chrome::WpsClip::new(started));
 loop{
  let cancel=shared.cancel.load(Ordering::Acquire);if cancel&&closing.is_none(){closing=Some(Instant::now());if let Some((h,p,o))=*shared.proxy.lock().unwrap(){hide_owned(h,p,o);}let _=write(&mut input,&nonce,"close",None);}
  while let Ok(event)=rx.try_recv(){if event.get("nonce").and_then(Value::as_str)!=Some(&nonce){continue;}let kind=event["type"].as_str().unwrap_or("");
   if kind=="owned_host"{let h=event["data"]["hwnd"].as_i64().unwrap_or(0)as isize;if own(h,pid,viewport.parent){chrome::clear_host_caption(h,pid,viewport.parent);*shared.proxy.lock().unwrap()=Some((h,pid,viewport.parent));}else{failure=Some("预览宿主验证失败，显示只读摘要");}}
   if kind=="ready"&&!cancel&&failure.is_none(){if shared.proxy.lock().unwrap().is_some(){ready=true;}}
   if matches!(kind,"error"|"source_changed"|"source_unavailable"){failure=Some(if kind=="error"{"组件无法安全预览，显示只读摘要"}else{"文件已变化，请重新选择以刷新预览"});}
   crate::record(json!({"event":"office_native_broker","broker_pid":pid,"generation":nonce,"reply":event}));
  }
  if failure.is_some()&&closing.is_none(){closing=Some(Instant::now());if let Some((h,p,o))=*shared.proxy.lock().unwrap(){hide_owned(h,p,o);}let _=write(&mut input,&nonce,"close",None);}
  if !ready&&closing.is_none()&&started.elapsed()>Duration::from_secs(8){failure=Some("组件响应超时，显示只读摘要");continue;}
  // Never hold the UI geometry mutex during a potentially blocking broker pipe write.
  let current_viewport = *shared.viewport.lock().unwrap();
   if let Some(v) = current_viewport {
       if v.parent != viewport.parent {
           failure = Some("预览窗口已变化，请重新打开");
       } else if closing.is_none() {
           let visible = ready && v.visible && v.width > 0 && v.height > 0;
           let proxy = *shared.proxy.lock().unwrap();
           if visible && (!shown || last_resize.elapsed() >= resize_interval) {
               let target = if let Some(clip) = &mut wps_clip {
                   proxy.and_then(|(hwnd, pid, _)| clip.viewport(hwnd, pid, v))
               } else { Some(v) };
               if let Some(target) = target.filter(|&target| !shown || target != geometry) {
                   if write(&mut input, &nonce, "size", Some(target)).is_err() {
                       failure = Some("组件已退出，显示只读摘要");
                   }
                   geometry = target;
                   last_resize = Instant::now();
               }
           }
           if visible != shown {
               if write(&mut input, &nonce, if visible {"show"} else {"hide"}, None).is_err() {
                   failure = Some("组件已退出，显示只读摘要");
               }
               shown = visible && failure.is_none();
               first_show = shown.then(Instant::now);
               if !shown { shared.presented.store(false, Ordering::Release); }
           }
           if shown && last_probe.elapsed() >= Duration::from_millis(120) {
               last_probe = Instant::now();
               let drawable = proxy.is_some_and(|(h, p, owner)| preview_child_visible(h, p, owner));
               if drawable {
                   was_presented = true;
                   if !shared.presented.swap(true, Ordering::AcqRel) {
                       *shared.status.lock().unwrap() = Status::Ready(provider);
                   }
                   first_show = None;
               } else if first_show.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(2) {
                   shared.presented.store(false, Ordering::Release);
                   failure = Some(NO_PAGE);
               }
           }
           if shown && shared.presented.load(Ordering::Acquire) && shared.find_enabled.load(Ordering::Acquire) {
               if let Some((hwnd, pid, parent)) = proxy.filter(|&(hwnd, pid, parent)| own(hwnd,pid,parent)) {
                   let pressed = find::shortcut_pressed(hwnd,parent);
                   if pressed && !find_key_down { shared.find_requested.store(true,Ordering::Release); }
                   find_key_down = pressed;
                   if shared.find_match.lock().unwrap().is_some() {
                       if find_worker.is_none() {
                           find_worker = find::RevealWorker::start(hwnd, pid, parent, shared.clone());
                       }
                       if let Some(worker) = &find_worker { worker.request(); }
                   }
               }
           } else {
               find_key_down = false;
           }
       }
   }
  match child.try_wait(){Ok(Some(code))=>{if !cancel&&closing.is_none(){failure=Some(if code.success(){"组件已结束，显示只读摘要"}else{"组件异常退出，显示只读摘要"});}break;},Err(_)=>{failure=Some("预览宿主状态异常，显示只读摘要");break;},_=>{}}
  if closing.is_some_and(|at|at.elapsed()>Duration::from_secs(3)){let _=child.kill();let _=child.wait();break;}
  std::thread::sleep(Duration::from_millis(25));
 }
 // This Child owns only the broker, never a COM server or process tree.
 if child.try_wait().ok().flatten().is_none(){let _=child.kill();let _=child.wait();}
 shared.presented.store(false, Ordering::Release);
 drop(input);
 if let Some(message)=failure {
     Err(PreviewFailure {
         message,
         drawing_width: (!was_presented && message == NO_PAGE).then_some(geometry.width),
         was_presented,
     })
 } else { Ok(()) }
}

const NO_PAGE: &str = "组件未显示页面，显示只读摘要";
