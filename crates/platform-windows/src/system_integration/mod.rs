//! No side effects at load/startup. Only explicit UI commands reach this module.
mod shell_args;
/// Decode only the exact legacy registration before both navigation and integration admission.
pub fn registered_launch_args() -> Vec<String> {
    let mut args: Vec<_> = std::env::args().collect();
    shell_args::normalize_registered_open(&mut args);
    args
}
/// Literal path from the exact registered Shell command shape, still subject to read admission.
pub fn registered_open_literal(args:&[String])->Option<std::path::PathBuf>{shell_args::registered_open_literal(args)}
pub mod policy;
pub mod toggle_policy;
pub mod toggle_controls;

const INSTALLED_COPY_REQUIRED: &str = "仅普通安装版支持系统集成；便携/自定义配置/测试参数不会登记到登录启动或文件夹菜单";
#[cfg(windows)] mod toggle_native;
#[cfg(windows)] mod native;
pub use policy::{Kind,Status};
static SERIAL:std::sync::Mutex<()>=std::sync::Mutex::new(());
#[derive(Clone,Debug)] pub struct Snapshot {pub startup:Result<Status,String>,pub folder:Result<Status,String>}
fn current_plan(kind:Kind)->Result<policy::Plan,String>{
    let args = registered_launch_args();
    let exe=std::env::current_exe().map_err(|e|e.to_string())?;
    let portable=exe.parent().is_some_and(|parent|parent.join(".filesmate-portable").exists());
    if !policy::launch_supported(args.get(1..).unwrap_or(&[]),portable) {return Err(INSTALLED_COPY_REQUIRED.into());}
    policy::Plan::new(exe.to_str().ok_or("安装路径不能转换为 Windows 命令")?,kind)
}
#[cfg(windows)] pub fn snapshot()->Snapshot {
    match SERIAL.lock(){
        Ok(_guard)=>Snapshot{startup:current_plan(Kind::Startup).and_then(|p|p.status(&mut native::CurrentUser)),folder:current_plan(Kind::FolderVerb).and_then(|p|p.status(&mut native::CurrentUser))},
        Err(_)=>Snapshot{startup:Err("系统集成状态锁不可用".into()),folder:Err("系统集成状态锁不可用".into())},
    }
}
#[cfg(windows)] pub fn set(kind:Kind,enabled:bool)->Result<Status,String>{let _guard=SERIAL.lock().map_err(|_|"系统集成状态锁不可用")?;current_plan(kind)?.apply(&mut native::CurrentUser,enabled)}
#[cfg(windows)] pub fn open_settings(startup:bool)->Result<(),String>{native::open_settings(startup)}
#[cfg(not(windows))] pub fn snapshot()->Snapshot{Snapshot{startup:Err("仅 Windows 支持".into()),folder:Err("仅 Windows 支持".into())}}
#[cfg(not(windows))] pub fn set(_:Kind,_:bool)->Result<Status,String>{Err("仅 Windows 支持".into())}
#[cfg(not(windows))] pub fn open_settings(_:bool)->Result<(),String>{Err("仅 Windows 支持".into())}

#[derive(Clone,Debug)] pub struct ToggleSnapshot {
 pub startup:Result<toggle_policy::State,String>,
 pub folder:Result<toggle_policy::State,String>,
}
fn toggle_plan(kind:toggle_policy::Toggle)->Result<toggle_policy::Plan,String>{
 // Reuse the installed/private launch admission; never persist sample/profile args.
 let old=current_plan(Kind::FolderVerb)?;
 let _=old;
 let exe=std::env::current_exe().map_err(|e|e.to_string())?;
 toggle_policy::Plan::new(exe.to_str().ok_or("安装路径不可引用")?,kind)
}
#[cfg(windows)] pub fn toggle_snapshot()->ToggleSnapshot {
 let result=(||{
  let _guard=SERIAL.lock().map_err(|_|"系统集成忙碌状态不可用".to_owned())?;
  Ok::<_,String>(ToggleSnapshot{
   startup:toggle_plan(toggle_policy::Toggle::Startup).and_then(|p|p.status(&mut toggle_native::CurrentUser)),
   folder:toggle_plan(toggle_policy::Toggle::DefaultFolders).and_then(|p|p.status(&mut toggle_native::CurrentUser)),
  })
 })();
 result.unwrap_or_else(|e|ToggleSnapshot{startup:Err(e.clone()),folder:Err(e)})
}
#[cfg(windows)] pub fn toggle_set(kind:toggle_policy::Toggle,on:bool)->Result<toggle_policy::State,String>{
 let _guard=SERIAL.lock().map_err(|_|"系统集成状态锁不可用")?;
 let result=toggle_plan(kind)?.set(&mut toggle_native::CurrentUser,on);
 if kind==toggle_policy::Toggle::DefaultFolders {toggle_native::notify_folder_associations();}
 result
}
/// Add the explicit folder-open verb only to an already enabled registration.
#[cfg(windows)] pub fn upgrade_default_folder_integration()->Result<(),String>{
 let _guard=SERIAL.lock().map_err(|_|"系统集成状态锁不可用")?;
 if toggle_plan(toggle_policy::Toggle::DefaultFolders)?.upgrade_default_folders(&mut toggle_native::CurrentUser)?{
  toggle_native::notify_folder_associations();
 }
 Ok(())
}
#[cfg(windows)] pub fn restore_default_folders_for_uninstall()->Result<(),String>{
 let _guard=SERIAL.lock().map_err(|_|"系统集成状态锁不可用")?;
 let exe=std::env::current_exe().map_err(|e|e.to_string())?;
 let plan=toggle_policy::Plan::new(exe.to_str().ok_or("安装路径不可引用")?,toggle_policy::Toggle::DefaultFolders)?;
 let result=plan.restore_owned_folders(&mut toggle_native::CurrentUser);
 toggle_native::notify_folder_associations();
 result
}
#[cfg(not(windows))] pub fn toggle_snapshot()->ToggleSnapshot{ToggleSnapshot{startup:Err("仅 Windows 支持".into()),folder:Err("仅 Windows 支持".into())}}
#[cfg(not(windows))] pub fn toggle_set(_:toggle_policy::Toggle,_:bool)->Result<toggle_policy::State,String>{Err("仅 Windows 支持".into())}
