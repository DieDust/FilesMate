//! Application-level Quick entry: one registration and one reusable search window.
use crate::*;
use fm_platform_windows::quick_hotkey::{Hotkey,Snapshot,Status,placement::Invocation};
use std::sync::{Arc,Mutex,OnceLock};
mod settings;
pub(crate) use settings::{binding_label,status_text, prepare_history_binding, finish_history_binding};
static STATUS:OnceLock<Mutex<Option<Arc<Status>>>>=OnceLock::new();
#[derive(Clone)]
struct Launch {root:PathBuf,target:PathBuf,theme:Entity<ThemeSnapshot>,operations:Entity<OperationHub>,display:Option<DisplayId>}
struct PendingChange {native:Hotkey,revision:u64,previous:String,value:String}
struct Origin {window:AnyWindowHandle,hwnd:isize,focus:Option<FocusHandle>}
struct Service {enabled:bool,origin:Option<Origin>,pending:Option<PendingChange>,native:Option<Hotkey>,launch:Launch,folder_default:PathBuf,quick_draft:Option<fm_query::suggestions::SavedSearch>,observed:Option<Snapshot>,error:Option<String>,details:std::collections::BTreeMap<isize,std::rc::Weak<std::cell::Cell<bool>>>}
impl Global for Service {}
const HOTKEY_ENABLED: &str = "quick_hotkey_enabled";
pub(crate) const LAUNCHER_SETTING: &str = "settings-search-launcher-enabled";
pub(crate) const LAUNCHER_LABEL: &str = "启用搜索启动器";
pub(crate) const LAUNCHER_DETAIL: &str = "开启后可通过全局快捷键或托盘打开独立搜索窗口。";
pub(crate) const LAUNCHER_CONTROL: u64 = 53413;

pub(crate) fn launcher_enabled(prefs: &fm_settings::Preferences) -> bool {
    prefs.search_launcher_enabled()
}

pub(crate) fn enabled(prefs: &fm_settings::Preferences) -> bool {
    launcher_enabled(prefs)
        && prefs.extensions.get(HOTKEY_ENABLED).and_then(serde_json::Value::as_bool).unwrap_or(true)
}

fn start_preferred(preferences: &fm_settings::Preferences) -> (Option<Hotkey>, Option<String>) {
    if !enabled(preferences) { return (None, None); }
    #[cfg(filesmate_private61)]
    return (None, Some("Global shortcut is reserved for the main installation.".into()));
    #[cfg(not(filesmate_private61))]
    {
        let binding = fm_settings::global_hotkey::parse(&preferences.search.global_hotkey).unwrap_or_default();
        match Hotkey::start_with_game_mode(binding,preferences.search.launcher_game_mode) {
            Ok(native) => (Some(native), None),
            Err(error) => (None, Some(error.to_string())),
        }
    }
}

fn publish_native(native: Option<&Hotkey>) {
    *STATUS.get_or_init(||Mutex::new(None)).lock().unwrap_or_else(|error|error.into_inner()) =
        native.map(Hotkey::status);
}

pub(crate) fn install(root:PathBuf,target:PathBuf,folder_default:PathBuf,theme:Entity<ThemeSnapshot>,operations:Entity<OperationHub>,display:Option<DisplayId>,cx:&mut App){
    // Install before registering the first hotkey or starting the dialog watcher.
    // A single observer also covers undo, imports and background windows.
    let owner = crate::settings::entity(cx);
    fm_platform_windows::app_compatibility::configure(&owner.read(cx).prefs.app_compatibility);
    cx.observe(&owner, |owner, cx| {
        if fm_platform_windows::app_compatibility::configure(&owner.read(cx).prefs.app_compatibility)
            && let Some(service) = cx.try_global::<Service>()
        {
            for hotkey in service.native.iter().chain(service.pending.iter().map(|change| &change.native)) {
                hotkey.refresh_app_rules();
            }
        }
    }).detach();
    let preferences = &owner.read(cx).prefs;
    let enabled = enabled(preferences);
    let (native, error) = start_preferred(preferences);
    publish_native(native.as_ref());
    cx.set_global(Service {enabled,origin:None,pending:None,native,launch:Launch{root,target,theme,operations,display},folder_default,quick_draft:None,observed:None,error,details:Default::default()});
}

pub(super) fn open_file_manager(cx: &mut App) -> Option<WindowHandle<Browser>> {
    let service = cx.try_global::<Service>()?;
    let launch = service.launch.clone();
    let path = service.folder_default.clone();
    let directories = match DirectoryRuntime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            record(serde_json::json!({"event":"file_manager_reopen_failed","error":error}));
            return None;
        }
    };
    workspace_policy::install_initial_launch(fm_settings::single_instance::Target::Activate, None, cx);
    open_browser(path, launch.root, launch.target, launch.theme, launch.operations,
        false, None, launch.display, Some(directories), cx);
    cx.try_global::<PrimaryWindow>().map(|p| p.0)
}

pub(super) fn idle(cx: &mut App) -> bool {
    cx.try_global::<IndependentSearchWindow>().map(|search|search.0).is_none_or(|handle| {
        handle.update(cx, |browser, _, _| browser.quick_presentation.hidden()).unwrap_or(true)
    })
}

/// Keep the search draft in memory and drop the hidden native window and query actor.
pub(super) fn release_hidden_window(cx: &mut App) {
    let Some(handle) = cx.try_global::<IndependentSearchWindow>().map(|p| p.0) else { return; };
    let retired = handle.update(cx, |browser, window, cx| {
        let operations = browser.operations.read(cx);
        if !browser.quick_presentation.hidden() || browser.quick_transition.is_some()
            || operations.busy || operations.system_pending > 0 || operations.recycle.is_busy()
            || !operations.shell.controller.is_stopped() || !browser.pending_operations.is_empty()
            || !browser.native_drags.is_empty()
        {
            return None;
        }
        let draft = browser.search_panel.read(cx).persisted_draft(cx);
        window.remove_window();
        Some(draft)
    }).ok().flatten();
    if let Some(draft) = retired {
        if cx.try_global::<Service>().is_some() {
            cx.global_mut::<Service>().quick_draft = Some(draft);
        }
        record(serde_json::json!({"event":"launcher_window_released"}));
    }
}

fn refresh_enabled(cx: &mut App) -> bool {
    let Some(service) = cx.try_global::<Service>() else { return false; };
    let entity = crate::settings::entity(cx);
    let preferences = &entity.read(cx).prefs;
    let enabled = enabled(preferences);
    if app_lifecycle::exiting() || service.enabled == enabled || service.pending.is_some() { return false; }
    let (native, error) = start_preferred(preferences);
    publish_native(native.as_ref());
    let service = cx.global_mut::<Service>();
    if let Some(mut old) = service.native.take() { old.stop(); }
    service.native = native;
    service.error = error;
    service.enabled = enabled;
    true
}

impl Browser {
    pub(crate) fn toggle_search_launcher(&mut self, cx: &mut Context<Self>) {
        use fm_settings::runtime_preferences::SEARCH_LAUNCHER_ENABLED;

        self.preferences.update(cx, |state, cx| {
            if !state.sidebar_writable() { return; }
            state.change(|prefs| {
                let keep_background = prefs.keep_background_after_close();
                prefs.runtime.keep_background_after_close.get_or_insert(keep_background);
                if launcher_enabled(prefs) {
                    prefs.extensions.insert(SEARCH_LAUNCHER_ENABLED.to_owned(), false.into());
                } else {
                    prefs.extensions.remove(SEARCH_LAUNCHER_ENABLED);
                }
            }, cx);
        });
    }

    pub(crate) fn toggle_global_hotkey(&self, cx: &mut Context<Self>) {
        if !launcher_enabled(&self.preferences.read(cx).prefs) { return; }
        let editable = cx.try_global::<Service>().is_some_and(|service| service.pending.is_none());
        if !editable { return; }
        self.preferences.update(cx, |state, cx| {
            if state.sidebar_writable() {
                state.change(|prefs| {
                    let next = !enabled(prefs);
                    prefs.extensions.insert(HOTKEY_ENABLED.to_owned(), next.into());
                }, cx);
            }
        });
    }
}
pub(crate) fn snapshot()->Option<Snapshot>{STATUS.get().and_then(|s|s.lock().unwrap_or_else(|e|e.into_inner()).as_ref().map(|s|s.snapshot()))}
pub(crate) fn poll(cx:&mut App){
 let launcher = launcher_enabled(&crate::settings::entity(cx).read(cx).prefs);
 if !launcher {
  if cx.try_global::<Service>().is_some() {
   let service = cx.global_mut::<Service>();
   drop(service.pending.take());
  }
  if let Some(handle) = cx.try_global::<IndependentSearchWindow>().map(|search| search.0) {
   let _ = handle.update(cx, |browser, _, cx| {
    if browser.quick_presentation.interactive() {
     browser.quick_dismiss_with_duration(false, Duration::ZERO, cx);
    }
   });
  }
 }
 settings::poll_change(cx);
 let changed_preference = refresh_enabled(cx);
 let Some(service)=cx.try_global::<Service>() else{return};
 let game_mode = crate::settings::entity(cx).read(cx).prefs.search.launcher_game_mode;
 for native in service.native.iter().chain(service.pending.iter().map(|change| &change.native)) {
  native.set_game_mode(game_mode);
 }
 let current=snapshot();let request=service.native.as_ref().and_then(Hotkey::take_invocation);let changed=changed_preference||service.observed!=current;
 if changed {cx.global_mut::<Service>().observed=current.clone();record(serde_json::json!({"event":"quick_hotkey_status","status":current}));for handle in cx.windows(){let _=handle.update(cx,|_,w,_|w.refresh());}lifecycle::refresh_runtime();}
 if let Some(at)=request.filter(|_|launcher && !app_lifecycle::exiting()){toggle_at(at,cx);}
}
fn activate(handle:WindowHandle<Browser>,at:Invocation,first:bool,cx:&mut App)->bool {
 handle.update(cx,|s,w,cx|{
  let reopening = first || !s.quick_presentation.interactive();
  if reopening || host_search::quick_foreground()!=s.native_handle {
   let placed=at.place(s.native_handle,first);
   record(serde_json::json!({"event":"quick_window_placement","first":first,"placed":placed}));
  }
  s.quick_show(cx);
  if reopening {
   s.query_input.update(cx, |input, cx| {
    input.select_all();
    cx.notify();
   });
  }
  w.activate_window();w.focus(&s.query_input.read(cx).focus);w.refresh();
  let outcome=fm_platform_windows::quick_hotkey::activate_owned_window(s.native_handle);
  record(serde_json::json!({"event":"quick_window_activation","hwnd":s.native_handle,"activation":outcome,"query_preserved":s.query_input.read(cx).buffer.text}));
 }).is_ok()
}
fn remember_source(cx:&mut App) {
 let quick=cx.try_global::<IndependentSearchWindow>().map(|q|q.0.window_id());
 let source=cx.active_window().filter(|h|Some(h.window_id())!=quick).and_then(|handle| {
  handle.update(cx,|_,window,cx| {
   let hwnd=host_search::native_window_handle(window);
   (window.is_window_active() && hwnd!=0 && host_search::quick_foreground()==hwnd)
    .then(||Origin{window:handle,hwnd,focus:window.focused(cx)})
  }).ok().flatten()
 });
 if cx.try_global::<Service>().is_some(){cx.global_mut::<Service>().origin=source;}
}
/// Only a still-live captured GPUI window may receive explicit source focus.
/// Outside dismissal takes/discards the source without stealing the new target.
pub(crate) fn return_source(restore:bool,cx:&mut App) {
 if cx.try_global::<Service>().is_none(){return;}
 let Some(origin)=cx.global_mut::<Service>().origin.take() else{return};
 if !restore{return;}
 let _=origin.window.update(cx,|_,window,cx| {
  if host_search::native_window_handle(window)!=origin.hwnd{return;}
  window.activate_window();
  if let Some(focus)=origin.focus {window.focus(&focus);}
  let _=fm_platform_windows::quick_hotkey::activate_owned_window(origin.hwnd);
  window.refresh();
 });
}
pub(crate) fn toggle_at(at:Invocation,cx:&mut App) {
 if !launcher_enabled(&crate::settings::entity(cx).read(cx).prefs) { return; }
 if let Some(handle)=cx.try_global::<IndependentSearchWindow>().map(|s|s.0) {
  if handle.update(cx,|s,_,cx| {
   if s.search_panel.read(cx).composing(cx){return true;}
   if s.quick_presentation.interactive(){s.quick_close(cx);true}else{false}
  }).unwrap_or(false){return;}
 }
 open_at(at,cx);
}
pub(crate) fn open(cx:&mut App){
    if !launcher_enabled(&crate::settings::entity(cx).read(cx).prefs) {
        if let Some(handle) = app_lifecycle::primary_window(cx) {
            let _ = handle.update(cx, |browser, _, cx| browser.open_global_search_page(cx));
        }
        return;
    }
    open_at(Invocation::capture(0),cx);
}
pub(crate) fn open_at(at:Invocation,cx:&mut App){
 if !launcher_enabled(&crate::settings::entity(cx).read(cx).prefs) { return; }
 if let Some(handle)=cx.try_global::<IndependentSearchWindow>().map(|s|s.0) {
  if handle.update(cx,|s,_,_|!s.quick_presentation.interactive() && host_search::quick_foreground()!=s.native_handle).unwrap_or(false){remember_source(cx);}
  if activate(handle,at,false,cx){return;}
 }
 remember_source(cx);
 let Some(launch)=cx.try_global::<Service>().map(|s|s.launch.clone()) else{return};
 open_browser(launch.root.clone(),launch.root,launch.target,launch.theme,launch.operations,true,None,launch.display,None,cx);
 if let Some(handle)=cx.try_global::<IndependentSearchWindow>().map(|s|s.0){
  if let Some(draft) = cx.global_mut::<Service>().quick_draft.take() {
   let _ = handle.update(cx, |browser, _, cx| {
    browser.search_panel.update(cx, |panel, cx| panel.restore(draft, cx));
   });
  }
  let _=activate(handle,at,true,cx);
 }
}
pub(crate) fn stop(cx:&mut App){if cx.try_global::<Service>().is_some(){if let Some(mut pending)=cx.global_mut::<Service>().pending.take(){pending.native.stop();record(serde_json::json!({"event":"quick_hotkey_pending_cleanup","status":pending.native.status().snapshot()}));}if let Some(native)=cx.global_mut::<Service>().native.as_mut(){native.stop();}}record(serde_json::json!({"event":"quick_hotkey_cleanup","status":snapshot()}));}
pub(crate) fn notice_text(cx:&App)->Option<String> {
 if !enabled(&crate::settings::entity(cx).read(cx).prefs) { return None; }
 if snapshot().is_none_or(|s|!s.registered && !s.paused || s.error.is_some()) || cx.try_global::<Service>().is_some_and(|s|s.error.is_some()) {Some(status_text(cx))} else {None}
}

impl Browser {
 // Embedded actors share one native window. Keep its transient disclosure in
 // one cell, retained by live actors only; closed windows leave no strong entry.
 fn quick_hotkey_details_state(&self,cx:&mut App)->std::rc::Rc<std::cell::Cell<bool>> {
  // The initial frame precedes native handle installation. Never retain that
  // placeholder owner; a rehosted actor must also bind to its new window.
  if self.native_handle==0 {return std::rc::Rc::new(std::cell::Cell::new(false));}
  if let Some((owner,state))=self.functionality.hotkey_details.borrow().clone() {
   if owner==self.native_handle {return state;}
  }
  let state=if cx.try_global::<Service>().is_some(){
   let service=cx.global_mut::<Service>();service.details.retain(|_,state|state.strong_count()>0);
   let state=service.details.get(&self.native_handle).and_then(std::rc::Weak::upgrade)
    .unwrap_or_else(||std::rc::Rc::new(std::cell::Cell::new(false)));
   service.details.insert(self.native_handle,std::rc::Rc::downgrade(&state));state
  }else{std::rc::Rc::new(std::cell::Cell::new(false))};
  self.functionality.hotkey_details.replace(Some((self.native_handle,state.clone())));state
 }
 pub(crate) fn render_quick_hotkey_status(&self,frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement {
  let Some(text)=notice_text(cx) else{return div().into_any_element();};
  self.quick_hotkey_details_state(cx);
  let t=self.theme.read(cx).clone();let tooltip_theme=t.clone();let tooltip_text=text.clone();
  let focus=self.semantic_focus(91301,cx);let keyboard_focus=focus.clone();
  let run:semantic::Command=std::rc::Rc::new(|s,cx|{
   let state=s.quick_hotkey_details_state(cx);state.set(!state.get());s.accessibility_epoch+=1;cx.notify();
  });let click=run.clone();let keyboard=run.clone();
  semantic::element(div().id("quick-hotkey-status").h(px(20.)).max_w(px(190.)).min_w_0().flex_shrink_0()
   .flex().items_center().gap(px(4.)).px(px(5.)).rounded(px(crate::ui_style::CornerRadii::new(&t).control)).cursor_pointer()
   .text_size(px(crate::chrome_ui::ChromeRoles::STATUS)).text_color(rgb(t.muted))
   .hover(|d|d.bg(crate::ui_style::surface(&t,t.hover)))
   .child(crate::ui_style::glyph(crate::ui_catalog::Glyph::Info,11.,t.muted))
   .child(div().min_w_0().truncate().child(fm_settings::localization::tr("settings.search.hotkey.notice")))
   .tooltip(move|_,cx|cx.new(|_|crate::ui_style::Hint{text:tooltip_text.clone().into(),theme:tooltip_theme.clone()}).into())
   .track_focus(&focus).tab_stop(true)
   .on_click(cx.listener(move|s,e:&ClickEvent,_,cx|{if !e.is_keyboard(){click(s,cx);}cx.stop_propagation();}))
   .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{
    if keyboard_focus.is_focused(w)&&!e.is_held&&matches!(e.keystroke.key.as_str(),"enter"|"space") {keyboard(s,cx);cx.stop_propagation();}
   })),91301,1,fm_platform_windows::accessibility::Role::Button,text,
   Some(semantic::Route::Button{key:"quick-hotkey-status",run}),Some(focus),frame).into_any_element()
 }
 pub(crate) fn render_quick_hotkey_details(&self,frame:&semantic::Frame,window:&Window,cx:&mut Context<Self>)->AnyElement {
  let Some(text)=notice_text(cx).filter(|_|self.quick_hotkey_details_state(cx).get()) else{return div().into_any_element();};
  let t=self.theme.read(cx).clone();
  let close=self.settings_button(91303,fm_settings::localization::tr("关闭"),true,|s,cx|{
   s.quick_hotkey_details_state(cx).set(false);s.accessibility_epoch+=1;cx.notify();
  },cx);
  let open=self.settings_button(91304,fm_settings::localization::tr("打开全局搜索"),true,|s,cx|{
   s.quick_hotkey_details_state(cx).set(false);s.open_search(cx);cx.notify();
  },cx);
  let configure=self.settings_button(91305,fm_settings::localization::tr("settings.search.hotkey.configure"),true,|s,cx|{s.quick_hotkey_details_state(cx).set(false);s.open_global_hotkey_settings(cx);cx.notify();},cx);
  semantic::element(div().id("quick-hotkey-details").absolute().right(px(12.))
   .bottom(px(crate::chrome_ui::status_height(&t)+6.)).w(px((f32::from(window.viewport_size().width)-24.).clamp(200.,360.)))
   .occlude().p(px(12.)).rounded(px(crate::ui_style::CornerRadii::new(&t).surface)).border_1().border_color(rgb(t.border))
   .bg(crate::ui_style::surface(&t,t.panel)).text_size(px(12.)).text_color(rgb(t.text))
   .flex().flex_col().gap(px(8.)).child(text.clone())
   .child(div().flex().items_center().justify_end().gap(px(8.)).flex_wrap().child(close).child(configure).child(open)),
   91302,1,fm_platform_windows::accessibility::Role::Label,text,None,None,frame).into_any_element()
 }
}
