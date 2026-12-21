//! System integration settings. All I/O is asynchronous and completes with readback.
use crate::*;
use fm_platform_windows::system_integration::{self as integration,toggle_policy::Toggle};
impl Browser {
 pub(crate) fn default_folders_active(&self) -> bool {
  matches!(
   self.functionality.system_toggles.state(Toggle::DefaultFolders),
   Some(Ok(integration::toggle_policy::State::On | integration::toggle_policy::State::DefaultOnly | integration::toggle_policy::State::MovedPortable))
  )
 }
 pub(crate) fn refresh_system_toggles(&mut self,cx:&mut Context<Self>){
  if self.functionality.integration_busy||!self.functionality.system_toggles.refresh(){return;}
  self.system_toggle_task(None,cx);
 }
 fn request_system_toggle(&mut self,kind:Toggle,cx:&mut Context<Self>){
  if self.functionality.integration_busy{return;}
  let Some(on)=self.functionality.system_toggles.request(kind) else{return;};
  self.system_toggle_task(Some((kind,on)),cx);
 }
 fn system_toggle_task(&mut self,request:Option<(Toggle,bool)>,cx:&mut Context<Self>){
  let choice=self.preferences.read(cx).prefs.desktop_recycle_bin();
  let task=cx.background_executor().spawn(async move{
   let error=match request {
    Some((Toggle::RecycleBin,on))=>integration::toggle_set(Toggle::RecycleBin,on).err(),
    Some((Toggle::DefaultFolders,on))=>integration::toggle_set(Toggle::DefaultFolders,on)
        .and_then(|_|integration::sync_recycle_bin(choice)).err(),
    Some((kind,on))=>integration::toggle_set(kind,on).err(),
    None=>None,
   };
   (integration::toggle_snapshot(),error)
  });
  cx.spawn(async move|owner,cx|{
   let (snapshot,error)=task.await;
   let _=owner.update(cx,|host,cx|{
    if error.is_none() && let Some((Toggle::RecycleBin,on))=request {
     host.preferences.update(cx,|preferences,cx|preferences.change(|p|{
      p.extensions.insert(fm_settings::runtime_preferences::DESKTOP_RECYCLE_BIN.into(),serde_json::Value::Bool(on));
     },cx));
    }
    host.functionality.system_toggles.recycle=Some(snapshot.recycle);
    host.functionality.system_toggles.finish(snapshot.startup,snapshot.folder,error);
    let folders_on = host.default_folders_active();
    let (enabled, auto) = {
     let p = &host.preferences.read(cx).prefs;
     (p.dialog_companion_enabled_with_default(folders_on), p.dialog_companion_auto_handoff())
    };
    crate::dialog_companion::configure(enabled, auto, cx);
    host.accessibility_epoch+=1;cx.notify();
   });
  }).detach();cx.notify();
 }
 pub(crate) fn render_system_toggles(&self,width:f32,cx:&mut Context<Self>)->AnyElement{
  let c=&self.functionality.system_toggles;let d=self.settings_design(cx);
  let mut body=div().w(px(width)).min_w_0().flex().flex_col();
  for (index,kind) in [(0,Toggle::Startup),(1,Toggle::DefaultFolders),(2,Toggle::RecycleBin)] {
   let value=c.state(kind);
   let presentation=integration::toggle_controls::presentation(kind,value,c.busy,fm_settings::localization::tr);
   let label=presentation.label;
   let detail=if kind==Toggle::RecycleBin && presentation.detail.is_empty() {
    fm_settings::localization::tr(if self.preferences.read(cx).prefs.desktop_recycle_bin().is_none() {
     "integration.desktop_recycle_bin_follow"
    } else {
     "integration.desktop_recycle_bin_help"
    }).to_owned()
   } else { presentation.detail };let checked=presentation.checked;
   let available=!c.busy&&!self.functionality.integration_busy&&matches!(value,Some(Ok(state)) if *state!=integration::toggle_policy::State::Unowned)
    && (kind!=Toggle::RecycleBin || self.preferences.read(cx).sidebar_writable());
   let toggle=self.settings_toggle_available((1u64<<44)+74000+index,label,checked,available,move|host,cx|host.request_system_toggle(kind,cx),cx);
   body=body.child(self.settings_content_row(label,&detail,width,d.toggle_width,toggle,cx));
  }
  if let Some(error)=&c.failure{body=body.child(self.settings_note(&integration::toggle_controls::failure_detail(error,fm_settings::localization::tr),cx));}
  body.into_any_element()
 }
}
