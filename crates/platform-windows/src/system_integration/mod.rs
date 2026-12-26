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
#[cfg(windows)]
pub mod shell_locations;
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
 pub recycle:Result<toggle_policy::State,String>,
}
#[cfg(windows)]
fn toggle_plan(kind: toggle_policy::Toggle) -> Result<toggle_policy::Plan, String> {
    use policy::LaunchMode;
    use std::{io::Read, os::windows::fs::MetadataExt};

    let args = registered_launch_args();
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let marker = exe.with_file_name(".filesmate-portable");
    let metadata = match std::fs::symlink_metadata(&marker) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.to_string()),
    };
    let mode = LaunchMode::folder_launch(args.get(1..).unwrap_or(&[]), metadata.is_some())
        .ok_or(INSTALLED_COPY_REQUIRED)?;
    let path = exe.to_str().ok_or("程序路径不可引用")?;
    let plan = match (kind, mode) {
        (_, LaunchMode::Installed) => toggle_policy::Plan::new(path, kind),
        (toggle_policy::Toggle::DefaultFolders | toggle_policy::Toggle::RecycleBin, LaunchMode::Portable) => {
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
            let metadata = metadata.ok_or("便携版标记无效")?;
            if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err("便携版标记无效".into());
            }
            let mut contents = String::new();
            std::fs::File::open(marker).and_then(|file| file.take(65).read_to_string(&mut contents))
                .map_err(|error| error.to_string())?;
            if contents.len() > 64 || contents.trim() != "FilesMate portable v1" {
                return Err("便携版标记无效".into());
            }
            if kind == toggle_policy::Toggle::RecycleBin {
                toggle_policy::Plan::portable_recycle(path)
            } else {
                toggle_policy::Plan::portable_folders(path)
            }
        }
        _ => Err(INSTALLED_COPY_REQUIRED.into()),
    }?;
    plan.resolve_folder(&mut toggle_native::CurrentUser)
}
#[cfg(windows)] pub fn toggle_snapshot()->ToggleSnapshot {
 let result=(||{
  let _guard=SERIAL.lock().map_err(|_|"系统集成忙碌状态不可用".to_owned())?;
  Ok::<_,String>(ToggleSnapshot{
   startup:toggle_plan(toggle_policy::Toggle::Startup).and_then(|p|p.control_status(&mut toggle_native::CurrentUser)),
   folder:toggle_native::FolderRegistrationLock::acquire().and_then(|_guard| {
       toggle_plan(toggle_policy::Toggle::DefaultFolders)?.control_status(&mut toggle_native::CurrentUser)
   }),
   recycle:toggle_plan(toggle_policy::Toggle::RecycleBin).and_then(|plan| {
       let _folder = toggle_native::FolderRegistrationLock::acquire()?;
       plan.control_status(&mut toggle_native::CurrentUser)
   }),
  })
 })();
 result.unwrap_or_else(|e|ToggleSnapshot{startup:Err(e.clone()),folder:Err(e.clone()),recycle:Err(e)})
}
#[cfg(windows)] pub fn toggle_set(kind:toggle_policy::Toggle,on:bool)->Result<toggle_policy::State,String>{
 let _guard=SERIAL.lock().map_err(|_|"系统集成状态锁不可用")?;
 let _folder = (kind != toggle_policy::Toggle::Startup)
     .then(toggle_native::FolderRegistrationLock::acquire).transpose()?;
 let mut plan=toggle_plan(kind)?;
 if on && plan.can_repair(&mut toggle_native::CurrentUser) {
    plan.repair_unowned(&mut toggle_native::CurrentUser)?;
    plan=toggle_plan(kind)?;
 }
 let result=plan.set(&mut toggle_native::CurrentUser,on);
 if kind!=toggle_policy::Toggle::Startup {toggle_native::notify_folder_associations();}
 result
}
/// Reconcile the independent Recycle Bin entry with the user's choice.
#[cfg(windows)]
pub fn sync_recycle_bin(choice: Option<bool>) -> Result<(), String> {
    use toggle_policy::{State, Toggle};
    let plan = toggle_plan(Toggle::RecycleBin)?;
    let _guard = SERIAL.lock().map_err(|_| "系统集成状态锁不可用")?;
    let _folder = toggle_native::FolderRegistrationLock::acquire()?;
    let mut registry = toggle_native::CurrentUser;
    let enabled = match choice {
        Some(enabled) => enabled,
        None => matches!(toggle_plan(Toggle::DefaultFolders)?.status(&mut registry)?, State::On | State::DefaultOnly),
    };
    let status = plan.status(&mut registry)?;
    // Automatic follow/launch cannot replace missing ownership data. Wait for a click.
    if status == State::MovedInstalled || plan.can_repair(&mut registry) { return Ok(()); }
    let result = if enabled {
        plan.set(&mut registry, true).map(|_| ())
    } else {
        plan.restore_owned_folders(&mut registry)
    };
    if status != (if enabled { State::On } else { State::Off }) {
        toggle_native::notify_folder_associations();
    }
    result
}

#[cfg(not(windows))]
pub fn sync_recycle_bin(_: Option<bool>) -> Result<(), String> {
    Err("仅 Windows 支持".into())
}

/// Extend a previously verified opt-in for explicit Directory open/explore requests only.
#[cfg(windows)] pub fn upgrade_default_folder_integration()->Result<(),String>{
 let _guard=SERIAL.lock().map_err(|_|"系统集成状态锁不可用")?;
 let _folder = toggle_native::FolderRegistrationLock::acquire()?;
 use toggle_policy::{Backend, JOURNAL, Toggle};
 let mut user=toggle_native::CurrentUser;
 if user.read(JOURNAL,"DefaultFolders")?.is_none() { return Ok(()); }
 if toggle_plan(Toggle::DefaultFolders)?.upgrade_default_folders(&mut user)?{
  toggle_native::notify_folder_associations();
 }
 Ok(())
}
/// Called only after the install worker has verified and committed this image.
#[cfg(windows)]
pub fn repair_associations_after_install()->Result<(),String>{
    use toggle_policy::{Plan,Toggle};
    let _guard=SERIAL.lock().map_err(|_|"系统集成状态锁不可用")?;
    let _lock=toggle_native::FolderRegistrationLock::acquire()?;
    let exe=std::env::current_exe().map_err(|e|e.to_string())?;
    let path=exe.to_str().ok_or("安装路径不可引用")?;
    let mut user=toggle_native::CurrentUser;
    let folders=Plan::new(path,Toggle::DefaultFolders)?.repair_after_install(&mut user);
    let recycle=Plan::new(path,Toggle::RecycleBin)?.repair_after_install(&mut user);
    let empty=toggle_native::prune_old_empty_verbs();
    toggle_native::notify_folder_associations();
    folders.and(recycle).and(empty)
}
#[cfg(windows)] pub fn restore_default_folders_for_uninstall()->Result<(),String>{
 let _guard=SERIAL.lock().map_err(|_|"系统集成状态锁不可用")?;
 let _folder = toggle_native::FolderRegistrationLock::acquire()?;
 let exe=std::env::current_exe().map_err(|e|e.to_string())?;
 let plan=toggle_policy::Plan::new(exe.to_str().ok_or("安装路径不可引用")?,toggle_policy::Toggle::DefaultFolders)?;
 let folders=plan.restore_for_removal(&mut toggle_native::CurrentUser);
 let recycle=toggle_policy::Plan::new(exe.to_str().ok_or("安装路径不可引用")?,toggle_policy::Toggle::RecycleBin)?
     .restore_for_removal(&mut toggle_native::CurrentUser);
 let empty=toggle_native::prune_old_empty_verbs();
 toggle_native::notify_folder_associations();
 folders.and(recycle).and(empty)
}
#[cfg(not(windows))] pub fn toggle_snapshot()->ToggleSnapshot{ToggleSnapshot{startup:Err("仅 Windows 支持".into()),folder:Err("仅 Windows 支持".into()),recycle:Err("仅 Windows 支持".into())}}
#[cfg(not(windows))] pub fn toggle_set(_:toggle_policy::Toggle,_:bool)->Result<toggle_policy::State,String>{Err("仅 Windows 支持".into())}
