//! UI request state shared by the real settings callbacks, independently testable.
use super::toggle_policy::{State,Toggle};
#[derive(Default)] pub struct Controls {
 pub startup:Option<Result<State,String>>,pub folder:Option<Result<State,String>>,pub recycle:Option<Result<State,String>>,
 pub busy:bool,pub failure:Option<String>,pub advanced:bool,
}
impl Controls {
 pub fn state(&self,k:Toggle)->Option<&Result<State,String>>{match k{Toggle::Startup=>self.startup.as_ref(),Toggle::DefaultFolders=>self.folder.as_ref(),Toggle::RecycleBin=>self.recycle.as_ref()}}
 pub fn refresh(&mut self)->bool{if self.busy{return false;}self.busy=true;true}
 pub fn request(&mut self,k:Toggle)->Option<bool>{
  if self.busy{return None;}
  let on=match self.state(k)?{Ok(State::Off|State::MovedInstalled|State::Repairable)=>true,Ok(State::Unowned)|Err(_)=>return None,Ok(_)=>false};
  self.busy=true;self.failure=None;Some(on)
 }
 pub fn finish(&mut self,startup:Result<State,String>,folder:Result<State,String>,error:Option<String>){
  self.startup=Some(startup);self.folder=Some(folder);self.busy=false;self.failure=error;
 }
}
#[cfg(test)] mod tests {
 use super::*;
 #[test] fn request_does_not_optimistically_change_switch_and_rejects_second_click(){
  let mut c=Controls::default();c.finish(Ok(State::Off),Ok(State::Off),None);
  assert_eq!(c.request(Toggle::DefaultFolders),Some(true));assert_eq!(c.state(Toggle::DefaultFolders),Some(&Ok(State::Off)));
  assert_eq!(c.request(Toggle::DefaultFolders),None);assert!(!c.refresh());
  c.finish(Ok(State::Off),Ok(State::On),None);assert_eq!(c.request(Toggle::DefaultFolders),Some(false));assert_eq!(c.folder,Some(Ok(State::On)));
 }
 #[test] fn failure_uses_real_readback_not_the_requested_value(){
  let mut c=Controls::default();c.finish(Ok(State::Off),Ok(State::Off),None);assert_eq!(c.request(Toggle::DefaultFolders),Some(true));
  c.finish(Ok(State::Off),Ok(State::Off),Some("denied".into()));assert_eq!(c.folder,Some(Ok(State::Off)));assert_eq!(c.failure.as_deref(),Some("denied"));assert!(!c.busy);
 }
 #[test] fn unknown_windows_approval_is_not_enabled_and_second_click_can_remove_owned_registration(){
  let mut c=Controls::default();c.finish(Ok(State::WindowsUnknown),Err("not admitted".into()),None);assert_eq!(c.request(Toggle::Startup),Some(false));c.finish(Ok(State::Off),Err("not admitted".into()),None);assert_eq!(c.request(Toggle::DefaultFolders),None);
 }
 #[test] fn unread_or_unavailable_states_cannot_issue_a_system_write(){let mut c=Controls::default();assert_eq!(c.request(Toggle::Startup),None);assert!(c.refresh());assert!(!c.refresh());}
}

/// This is registration state, NOT a claim that Windows will execute the Run entry.
pub fn startup_registered(state: Option<&Result<State,String>>) -> bool {
 matches!(state,Some(Ok(State::On|State::WindowsUnknown|State::Disabled)))
}
#[cfg(test)] mod registration_tests {
 use super::*;
 #[test] fn successful_unknown_registration_is_visible_and_removable(){let mut c=Controls::default();c.finish(Ok(State::Off),Ok(State::Off),None);assert!(!startup_registered(c.state(Toggle::Startup)));assert_eq!(c.request(Toggle::Startup),Some(true));assert_eq!(c.request(Toggle::Startup),None);c.finish(Ok(State::WindowsUnknown),Ok(State::Off),None);assert!(startup_registered(c.state(Toggle::Startup)));assert_eq!(c.request(Toggle::Startup),Some(false));}
 #[test] fn disabled_is_registered_not_allowed_and_failure_keeps_readback(){let mut c=Controls::default();c.finish(Ok(State::Disabled),Ok(State::Off),None);assert!(startup_registered(c.state(Toggle::Startup)));assert_eq!(c.request(Toggle::Startup),Some(false));c.finish(Ok(State::Disabled),Ok(State::Off),Some("denied".into()));assert!(startup_registered(c.state(Toggle::Startup)));assert_eq!(c.failure.as_deref(),Some("denied"));}
 #[test] fn no_false_registration_for_unknown_conflict_or_failure(){for state in [None,Some(Ok(State::Off)),Some(Ok(State::Conflict)),Some(Ok(State::Recovery)),Some(Err("denied".into()))]{assert!(!startup_registered(state.as_ref()));}}
}

/// Static product keys are localized before composing raw diagnostic text.
/// This projection never changes registration or infers Windows launch permission.
pub struct Presentation {pub label: &'static str,pub detail:String,pub checked:bool}
pub fn presentation(kind:Toggle,state:Option<&Result<State,String>>,busy:bool,tr:fn(&'static str)->&'static str)->Presentation {
 let label=tr(match kind {Toggle::Startup=>"开机启动登记",Toggle::DefaultFolders=>"默认资源管理器",Toggle::RecycleBin=>"integration.desktop_recycle_bin"});
 let checked=if kind==Toggle::Startup {startup_registered(state)}else{matches!(state,Some(Ok(State::On|State::MovedPortable|State::DefaultOnly)))};
 let key=if busy {"更新中…"}else{match (kind,state) {
  (_,None)=>"",
  (Toggle::Startup,Some(Err(error))) if error == super::INSTALLED_COPY_REQUIRED => "仅安装版可用",
  (_,Some(Err(error))) if error == super::INSTALLED_COPY_REQUIRED => "",
  (_,Some(Err(error))) if error=="恢复记录属于另一安装路径"=>"integration.other_copy",
  (_,Some(Err(error))) if error=="原便携版仍可用，请在原位置关闭默认资源管理器"=>"integration.other_portable",
  (_,Some(Err(error)))=>return Presentation{label,detail:format!("{}: {}",tr("无法读取系统集成状态"),error),checked},
  (Toggle::Startup,Some(Ok(State::On)))=>"已登记，Windows允许启动",
  (Toggle::Startup,Some(Ok(State::WindowsUnknown)))=>"已登记；Windows是否允许运行尚未确认，可关闭开关取消登记",
  (Toggle::Startup,Some(Ok(State::Disabled)))=>"已登记，但Windows策略已禁止启动；可关闭开关取消登记",
  (Toggle::Startup,Some(Ok(State::Off)))=>"未登记开机启动",
  (Toggle::Startup,Some(Ok(State::Conflict)))=>"登记已被其他程序更改；点击开关可尝试恢复登记前状态，外部改动将保留",
  (Toggle::Startup,Some(Ok(State::Recovery)))=>"登记未完成；点击开关恢复原状态后可重新登记",
  (_,Some(Ok(State::WindowsUnknown)))=>"Windows 状态未知",
  (_,Some(Ok(State::Disabled)))=>"Windows 已禁用",
  (_,Some(Ok(State::Repairable)))=>"integration.repairable",
  (_,Some(Ok(State::Unowned)))=>"integration.unowned",
  (_,Some(Ok(State::MovedInstalled)))=>"integration.relink",
  (_,Some(Ok(State::DefaultOnly)))=>"integration.default_only",
  (_,Some(Ok(State::Conflict)))=>"integration.restore_conflict",
  (_,Some(Ok(State::Recovery)))=>"待恢复",
  (Toggle::DefaultFolders,Some(Ok(State::MovedPortable)))=>"原便携目录已不可用。关闭此开关可恢复原设置。重新开启会登记当前位置。",
  _=>"",
 }};
 Presentation{label,detail:if key.is_empty(){String::new()}else{tr(key).to_owned()},checked}
}
pub fn failure_detail(error:&str,tr:fn(&'static str)->&'static str)->String {
 let cause=match error {
  "integration.repair_review"=>tr("integration.repair_review"),
  "登记不属于本安装路径"|"已有其他路径或未认领的登记，未覆盖"=>tr("integration.unowned"),
  "恢复记录属于另一安装路径"=>tr("integration.other_copy"),
  "原便携版仍可用，请在原位置关闭默认资源管理器"=>tr("integration.other_portable"),
  "登记未完成或已变化，请先关闭恢复"=>tr("integration.restore_conflict"),
  "文件夹打开方式已由其他程序配置"=>tr("integration.open_changed"),
  _=>error,
 };
 format!("{}: {}",tr("系统集成操作失败"),cause)
}
#[cfg(test)] mod presentation_tests {
 use super::*;
 fn translated(key:&'static str)->&'static str{match key{
  "开机启动登记"=>"Startup registration",
  "默认资源管理器"=>"Default file manager",
  "已登记；Windows是否允许运行尚未确认，可关闭开关取消登记"=>"Registered; permission unconfirmed",
  "已登记，但Windows策略已禁止启动；可关闭开关取消登记"=>"Registered; blocked by Windows policy",
  "登记已被其他程序更改；点击开关可尝试恢复登记前状态，外部改动将保留"=>"Restore pre-registration state; preserve external changes",
  "无法读取系统集成状态"=>"Cannot read integration status",
  "系统集成操作失败"=>"Integration operation failed",
  "更新中…"=>"Updating...",
  _=>key,
 }}
 #[test] fn static_projection_is_localized_and_does_not_equate_registration_with_permission(){
  let p=presentation(Toggle::Startup,Some(&Ok(State::WindowsUnknown)),false,translated);assert!(p.checked);assert_eq!(p.label,"Startup registration");assert_eq!(p.detail,"Registered; permission unconfirmed");
  let p=presentation(Toggle::Startup,Some(&Ok(State::Disabled)),false,translated);assert!(p.checked);assert_eq!(p.detail,"Registered; blocked by Windows policy");
 }
 #[test] fn conflict_action_restores_prior_state_without_claiming_registration_recreation(){let mut c=Controls::default();c.finish(Ok(State::Conflict),Ok(State::Off),None);let p=presentation(Toggle::Startup,c.state(Toggle::Startup),false,translated);assert!(!p.checked);assert_eq!(p.detail,"Restore pre-registration state; preserve external changes");assert_eq!(c.request(Toggle::Startup),Some(false));}
 #[test] fn error_prefix_is_translated_but_raw_diagnostic_is_not(){let error=r"原始错误 / C:\fixture\file : access denied".to_owned();let p=presentation(Toggle::Startup,Some(&Err(error.clone())),false,translated);assert_eq!(p.detail,format!("Cannot read integration status: {error}"));assert_eq!(failure_detail(&error,translated),format!("Integration operation failed: {error}"));}
 #[test] fn pending_projection_is_localized_and_retains_observed_checked_state(){let p=presentation(Toggle::Startup,Some(&Ok(State::WindowsUnknown)),true,translated);assert!(p.checked);assert_eq!(p.detail,"Updating...");}
}
