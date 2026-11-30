//! In-process default open; exact-child isolation for Shell property sheets.
use super::{native_handoff,open_sta,prepare_scoped};
#[path="property_sheet_owner.rs"]mod property_owner;
#[path="shell_handoff_errors.rs"]
mod error_receipt;
use fm_contracts::*;
use std::{ffi::OsString,os::windows::{ffi::OsStrExt,process::CommandExt},path::PathBuf,process::{Command,Stdio},sync::atomic::{AtomicBool,Ordering},time::{Duration,Instant}};

pub const HELPER_FLAG:&str="--fm-shell-command-helper";
static REGISTERED:AtomicBool=AtomicBool::new(false);
static QUARANTINED:AtomicBool=AtomicBool::new(false);
const TIMEOUT:Duration=Duration::from_secs(600);
const INVALID:i32=125;
const PREPARE_FAILED:i32=126;

pub(super) fn append_scope(args:&mut Vec<OsString>,scope:&ExecutionScope)->Result<(),String> {
    match scope {
        ExecutionScope::UserCaptured=>args.push("--user-captured".into()),
        ExecutionScope::Isolated(roots)=>{
            if roots.is_empty() || roots.len()>16 {return Err("系统命令没有有效样本范围".into());}
            args.push("--isolated".into());
            args.extend(roots.iter().map(|p|p.as_os_str().to_owned()));
        }
    }
    Ok(())
}
pub(super) fn parse_scope(args:&[OsString])->Result<ExecutionScope,String> {
    match args.first().and_then(|a|a.to_str()) {
        Some("--user-captured") if args.len()==1=>Ok(ExecutionScope::UserCaptured),
        Some("--isolated") if (2..=17).contains(&args.len())=>Ok(ExecutionScope::Isolated(args[1..].iter().map(PathBuf::from).collect())),
        _=>Err("系统命令助手作用域无效；未执行".into()),
    }
}
fn arguments(request:&SystemRequest,scope:&ExecutionScope)->Result<Vec<OsString>,String> {
    request.validate()?;
    let command=match request.command {SystemCommand::Open=>"open",SystemCommand::Properties=>"properties",_=>return Err("系统命令助手不支持此命令".into())};
    let file=&request.files[0];
    let mut args=vec![HELPER_FLAG.into(),command.into(),request.id.to_string().into(),request.session.to_string().into(),file.id.volume.to_string().into(),file.id.object.to_string().into(),file.path.as_os_str().to_owned()];
    append_scope(&mut args,scope)?;
    if args.iter().map(|a|a.encode_wide().count()*2+3).sum::<usize>()>28000 {return Err("系统命令助手参数超过预算".into());}
    Ok(args)
}
pub(super) fn execute(owner:isize,request:&SystemRequest,scope:&ExecutionScope,cancel:&Cancel)->SystemOutcome {
    if cancel.is_cancelled() {return SystemOutcome::Cancelled;}
    if !REGISTERED.load(Ordering::Acquire) {return SystemOutcome::Failed("System command helper startup hook is not registered".into());}
    if request.command == SystemCommand::Open {
        return open_sta::execute(request, scope, cancel);
    }
    if QUARANTINED.load(Ordering::Acquire) {return SystemOutcome::Failed("系统命令助手退出未确认，后续启动已暂停".into());}
    let args=match arguments(request,scope) {Ok(args)=>args,Err(e)=>return SystemOutcome::Failed(e)};
    let executable=match std::env::current_exe() {Ok(p)=>p,Err(e)=>return SystemOutcome::Failed(e.to_string())};
    if cancel.is_cancelled() {return SystemOutcome::Cancelled;}
    let properties=request.command==SystemCommand::Properties;
    if properties && !property_owner::belongs_to(owner,std::process::id()){return SystemOutcome::Failed("属性窗口的所属窗口已关闭；未启动".into());}
    let stdin=Stdio::piped();
    let mut child=match Command::new(executable).args(args).creation_flags(0x08000000).stdin(stdin).stdout(Stdio::null()).stderr(Stdio::piped()).spawn() {
        Ok(child)=>child,Err(e)=>return SystemOutcome::Failed(e.to_string())
    };
    if properties{
        use std::io::Write;
        // Only the requesting GUI may pass its real window. Keep our pipe endpoint
        // alive so the child can verify the actual Windows server PID after reading.
        property_owner::delegate_foreground(child.id());
        if child.stdin.as_mut().is_none_or(|w|w.write_all(&(owner as i64).to_le_bytes()).is_err()){
            stop(&mut child);return SystemOutcome::Failed("属性窗口归属传递失败；未确认打开".into());
        }
    }
    let mut errors = error_receipt::Buffer::default();
    let mut stderr = child.stderr.take();
    let deadline=Instant::now()+TIMEOUT;
    loop {
        if let Some(pipe) = stderr.as_mut() { errors.drain(pipe); }
        match child.try_wait() {
            Ok(Some(status))=> {
                // A final bounded drain catches the receipt written just before exit.
                // An inherited pipe need not reach EOF; never wait for a player.
                if let Some(pipe) = stderr.as_mut() { errors.drain(pipe); }
                if matches!(status.code(), Some(PREPARE_FAILED)|Some(127)) {
                    if let Some(message) = errors.message(request.id) {
                        return SystemOutcome::Failed(message);
                    }
                }
                return match status.code() {
                Some(0)=>SystemOutcome::Submitted,Some(2)=>SystemOutcome::Cancelled,
                Some(INVALID)=>SystemOutcome::Failed("系统命令助手参数无效；未执行".into()),
                Some(PREPARE_FAILED)=>SystemOutcome::Failed("系统目标身份、范围或可访问性已变化，请重新选择".into()),
                _=>SystemOutcome::Failed("Windows 系统命令失败，未确认外部操作完成".into()),
                };
            },
            Ok(None)=>{},
            Err(e)=>{stop(&mut child);return SystemOutcome::Failed(format!("系统命令助手状态未确认：{e}；不会自动重试"));}
        }
        if cancel.is_cancelled() || (Instant::now()>=deadline && (!properties || !property_owner::visible_for_pid(child.id()))) {
            // Only our exact helper is stopped. It may already have handed off:
            // never claim a safe cancellation, retry, or kill a user's application.
            stop(&mut child);
            return SystemOutcome::Failed("系统命令已停止等待，系统结果未确认；不会自动重试".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}
fn stop(child:&mut std::process::Child) {
    if child.kill().is_err() {QUARANTINED.store(true,Ordering::Release);return;}
    let deadline=Instant::now()+Duration::from_secs(2);
    while Instant::now()<deadline {
        match child.try_wait() {Ok(Some(_))=>return,Ok(None)=>std::thread::sleep(Duration::from_millis(10)),Err(_)=>break}
    }
    QUARANTINED.store(true,Ordering::Release);
}
pub fn prewarm_default_open() -> Result<(), String> {
    open_sta::prewarm()
}

pub fn shutdown_default_open() {
    open_sta::shutdown();
}

pub fn run_helper_if_requested()->Option<i32> {
    REGISTERED.store(true,Ordering::Release);
    let args=std::env::args_os().skip(1).collect::<Vec<_>>();
    if args.first().is_some_and(|s|s=="--fm-shell-open-sta") { return Some(INVALID); }
    if args.first().is_none_or(|s|s!=HELPER_FLAG) {return None;}
    Some(run(&args))
}
fn parse(args:&[OsString])->Result<(SystemRequest,ExecutionScope),()> {
    if !(8..=24).contains(&args.len()) {return Err(());}
    let command=match args[1].to_str() {Some("open")=>SystemCommand::Open,Some("properties")=>SystemCommand::Properties,_=>return Err(())};
    let number=|i:usize|args[i].to_str().ok_or(())?.parse::<u64>().map_err(|_|());
    let request=SystemRequest {schema:SYSTEM_COMMAND_SCHEMA,id:number(2)?,session:number(3)?,origin:CommandOrigin::Menu,command,
        files:vec![LocatedFile{id:FileId{volume:number(4)?,object:number(5)?},path:PathBuf::from(&args[6])}]};
    request.validate().map_err(|_|())?;
    Ok((request,parse_scope(&args[7..]).map_err(|_|())?))
}
fn run(args:&[OsString])->i32 {
    let (request,scope)=match parse(args) {Ok(value)=>value,Err(_)=>return INVALID};
    if request.command != SystemCommand::Properties { return INVALID; }
    let cancel=Cancel::default();
    let prepared=match prepare_scoped(&request,&scope,&cancel) {
        Ok(p)=>p, Err(error)=>{error_receipt::emit(request.id,&error);return PREPARE_FAILED}
    };
    let owner=if request.command==SystemCommand::Properties {match property_owner::from_parent_pipe(){Some(o)=>o,None=>{error_receipt::emit(request.id,"属性所属窗口已失效；未打开");return PREPARE_FAILED;}}}else{0};
    match native_handoff(owner,&request,prepared,&cancel) {
        SystemOutcome::Submitted=>0, SystemOutcome::Cancelled=>2,
        SystemOutcome::Failed(error)=>{error_receipt::emit(request.id,&error);127},
        _=>127,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn explicit_scope_transport_never_defaults_to_user_mode() {
        assert!(parse_scope(&[]).is_err());assert!(parse_scope(&["--isolated".into()]).is_err());
        assert!(parse_scope(&["--user-captured".into(),"extra".into()]).is_err());
        assert_eq!(parse_scope(&["--user-captured".into()]).unwrap(),ExecutionScope::UserCaptured);
        assert!(arguments(&SystemRequest{schema:1,id:1,session:1,origin:CommandOrigin::Menu,command:SystemCommand::Open,files:vec![LocatedFile{id:FileId{volume:1,object:2},path:PathBuf::from(r"C:\owned.txt")}]},&ExecutionScope::Isolated(vec![])).is_err());
    }
    #[test] fn handoff_transport_preserves_captured_identity_scope_and_raw_utf16() {
        use std::os::windows::ffi::OsStringExt;
        let path=PathBuf::from(OsString::from_wide(&[67,58,92,0xd800,46,116,120,116]));
        let r=SystemRequest{schema:1,id:7,session:9,origin:CommandOrigin::Accessibility,command:SystemCommand::Properties,files:vec![LocatedFile{id:FileId{volume:11,object:13},path}]};
        for scope in [ExecutionScope::UserCaptured,ExecutionScope::Isolated(vec![PathBuf::from(r"C:\owned")])] {
            let args=arguments(&r,&scope).unwrap();let (back,actual)=parse(&args).unwrap();
            assert_eq!(back.files,r.files);assert_eq!(back.id,r.id);assert_eq!(back.session,r.session);assert_eq!(actual,scope);
        }
    }
}

// ShellExecuteEx can return while an in-process property sheet is still alive.
// Keep its STA, COM apartment and message loop alive until that owned UI closes.
// The parent bounds this exact child; this never waits for an external app.
pub(super) fn keep_properties_alive() {
    use windows::{core::BOOL,Win32::{Foundation::{HWND,LPARAM},System::Threading::GetCurrentProcessId,
        UI::WindowsAndMessaging::{EnumWindows,GetWindowThreadProcessId,IsWindowVisible,MSG,
            PeekMessageW,TranslateMessage,DispatchMessageW,PM_REMOVE,WM_QUIT}}};
    unsafe extern "system" fn visible(hwnd:HWND,state:LPARAM)->BOOL {
        let mut pid=0;
        unsafe{GetWindowThreadProcessId(hwnd,Some(&mut pid));}
        if pid==unsafe{GetCurrentProcessId()} && unsafe{IsWindowVisible(hwnd)}.as_bool() {
            unsafe{*(state.0 as *mut bool)=true;}
        }
        true.into()
    }
    let grace=Instant::now()+Duration::from_secs(6);
    let mut seen=false;
    loop {
        let mut message=MSG::default();
        while unsafe{PeekMessageW(&mut message,None,0,0,PM_REMOVE)}.as_bool() {
            if message.message==WM_QUIT {return;}
            unsafe{let _=TranslateMessage(&message);DispatchMessageW(&message);}
        }
        let mut open=false;
        unsafe{let _=EnumWindows(Some(visible),LPARAM((&mut open as *mut bool) as isize));}
        if open {seen=true;} else if seen || Instant::now()>=grace {return;}
        std::thread::sleep(Duration::from_millis(30));
    }
}
