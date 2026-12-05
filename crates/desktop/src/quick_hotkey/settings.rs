//! Shared settings and registration use the same process-owned Quick service.
use super::*;

pub(crate) fn binding_label(cx:&App)->String {
    display_snapshot().map(|s|s.binding).unwrap_or_else(||crate::settings::entity(cx).read(cx).prefs.search.global_hotkey.clone())
}
fn display_snapshot() -> Option<Snapshot> {
    #[cfg(all(windows,feature="lertaro-runtime"))]
    if crate::search_process::manager() {
        return crate::search_process_index::observe(|view| view.hotkey.clone());
    }
    snapshot()
}
fn native_status_text(cx:&App)->String {
    use fm_settings::localization::{format,tr};
    match display_snapshot() {
        Some(s) if s.registered => format("settings.search.hotkey.registered",&[("binding",s.binding)]),
        Some(s) if s.error_code==Some(1409) => format("settings.search.hotkey.occupied",&[("binding",s.binding),("code","1409".into())]),
        Some(s) => format("settings.search.hotkey.failed",&[("binding",s.binding),("code",s.error_code.map_or_else(||"unknown".into(),|c|c.to_string()))]),
        None => tr("settings.search.hotkey.service_unavailable").into(),
    }
}
pub(crate) fn status_text(cx:&App)->String {
    if !enabled(&crate::settings::entity(cx).read(cx).prefs) {
        return fm_settings::localization::tr("全局搜索快捷键已关闭").into();
    }
    let status=native_status_text(cx);
    if let Some(pending)=cx.try_global::<Service>().and_then(|s|s.pending.as_ref()) {return fm_settings::localization::format("settings.search.hotkey.saving",&[("binding",pending.value.clone()),("current",status)]);}
    if let Some(error)=cx.try_global::<Service>().and_then(|s|s.error.as_ref()) {format!("{error} {status}")}
    else {status}
}
// Keep the successful registration alive through persistence; probing and then
// registering again would leave a race with another application's registration.
struct RegistrationFailure {occupied:bool,message:String}
fn register(binding:fm_platform_windows::quick_hotkey::Binding)->Result<Hotkey,RegistrationFailure> {
    use fm_settings::localization::format;
    let value=binding.label();
    let replacement=Hotkey::start_with(binding).map_err(|e|RegistrationFailure {occupied:false,message:format("settings.search.hotkey.change_failed",&[("binding",value.clone()),("code",e.raw_os_error().map_or_else(||e.to_string(),|c|c.to_string()))])})?;
    let status=replacement.status().snapshot();
    if !status.registered {
        let occupied=status.error_code==Some(1409);
        return Err(RegistrationFailure {occupied,message:format(if occupied {"settings.search.hotkey.change_occupied"} else {"settings.search.hotkey.change_failed"},
            &[("binding",value),("code",status.error_code.map_or_else(||"unknown".into(),|c|c.to_string()))])});
    }
    Ok(replacement)
}

#[cfg(all(windows,feature="lertaro-runtime"))]
pub(crate) fn stage_remote_binding(labels: Vec<String>, cx: &mut App) -> Result<String, String> {
    let service = cx.try_global::<Service>().ok_or("Search launcher is unavailable")?;
    if !service.enabled || service.pending.is_some() || service.staged.is_some() || labels.is_empty() || labels.len() > 4 {
        return Err(fm_settings::localization::tr("settings.search.hotkey.busy").into());
    }
    let same = snapshot().filter(|status| status.registered).map(|status| status.binding);
    for label in labels {
        let binding = fm_settings::global_hotkey::parse(&label)?;
        let value = binding.label();
        if same.as_ref() == Some(&value) { return Ok(value); }
        match register(binding) {
            Ok(native) => {
                cx.global_mut::<Service>().staged = Some(StagedBinding { native, value: value.clone(), deadline: Instant::now() + Duration::from_secs(8) });
                return Ok(value);
            }
            Err(error) if error.occupied => continue,
            Err(error) => return Err(error.message),
        }
    }
    Err(fm_settings::localization::tr("settings.search.hotkey.alternative_unavailable").into())
}

#[cfg(all(windows,feature="lertaro-runtime"))]
pub(super) fn poll_remote_binding(cx: &mut App) {
    let preferences = crate::settings::entity(cx);
    let current = &preferences.read(cx).prefs.search.global_hotkey;
    let Some(stage) = cx.try_global::<Service>().and_then(|service| service.staged.as_ref()) else { return; };
    let accepted = &stage.value == current;
    if !accepted && Instant::now() < stage.deadline { return; }
    let service = cx.global_mut::<Service>();
    let Some(mut stage) = service.staged.take() else { return; };
    if accepted {
        if let Some(mut previous) = service.native.replace(stage.native) { previous.stop(); }
        publish_native(service.native.as_ref());
    } else {
        stage.native.stop();
    }
}
fn ready(cx:&App)->Result<(),String> {
    use fm_settings::localization::tr;
    if app_lifecycle::exiting() || cx.try_global::<Service>().is_none() {return Err(tr("settings.search.hotkey.service_unavailable").into());}
    if !cx.global::<Service>().enabled {return Err(tr("请先启用全局搜索快捷键").into());}
    if cx.global::<Service>().pending.is_some() {return Err(tr("settings.search.hotkey.busy").into());}
    if !crate::settings::entity(cx).read(cx).sidebar_writable() {return Err(tr("settings.search.hotkey.read_only").into());}
    Ok(())
}
pub(crate) fn prepare_history_binding(value: &str, cx: &App) -> Result<Option<Hotkey>, String> {
    let Some(service) = cx.try_global::<Service>() else { return Ok(None); };
    if !service.enabled { return Ok(None); }
    ready(cx)?;
    if snapshot().is_some_and(|current| current.registered && current.binding == value) { return Ok(None); }
    register(fm_settings::global_hotkey::parse(value)?).map(Some).map_err(|e| e.message)
}

pub(crate) fn finish_history_binding(native: Hotkey, revision: u64, previous: String, cx: &mut App) {
    let value = native.status().snapshot().binding;
    let service = cx.global_mut::<Service>();
    service.pending = Some(PendingChange {native, revision, previous, value});
    service.error = None;
}

fn queue_change(mut replacement:Hotkey,cx:&mut App)->Result<(),String> {
    let value=replacement.status().snapshot().binding;
    let preferences=crate::settings::entity(cx);
    let previous=preferences.read(cx).prefs.search.global_hotkey.clone();
    // A failed queue unregisters only our proposed replacement.
    if let Err(error)=preferences.update(cx,|state,cx|state.queue_search_preferences(|p|{p.global_hotkey=value.clone();Ok(())},cx)) {
        replacement.stop();return Err(error);
    }
    let revision=preferences.read(cx).revision;
    cx.global_mut::<Service>().pending=Some(PendingChange {native:replacement,revision,previous,value:value.clone()});
    cx.global_mut::<Service>().error=None;
    record(serde_json::json!({"event":"quick_hotkey_change_saving","binding":value,"revision":revision,"retained":snapshot()}));
    Ok(())
}
pub(crate) fn change(binding:fm_platform_windows::quick_hotkey::Binding,cx:&mut App)->Result<(),String> {
    ready(cx)?;
    // Reapplying the active combination does not register or save it twice.
    if snapshot().is_some_and(|s|s.registered && s.binding==binding.label()) {
        cx.global_mut::<Service>().error=None;return Ok(());
    }
    queue_change(register(binding).map_err(|e|e.message)?,cx)
}
fn change_alternative(cx:&mut App)->Result<(),String> {
    ready(cx)?;
    let current=snapshot().filter(|s|s.registered).map(|s|s.binding);
    for label in ["Ctrl+Alt+Shift+F10","Ctrl+Alt+Shift+F9","Ctrl+Alt+Shift+F8","Ctrl+Alt+Shift+F11"] {
        if current.as_deref()==Some(label) {continue;}
        let binding=fm_settings::global_hotkey::parse(label)?;
        match register(binding) {
            Ok(replacement)=>return queue_change(replacement,cx),
            Err(error) if error.occupied=>continue,
            Err(error)=>return Err(error.message),
        }
    }
    Err(fm_settings::localization::tr("settings.search.hotkey.alternative_unavailable").into())
}
pub(super) fn poll_change(cx:&mut App) {
    let Some((revision,value))=cx.try_global::<Service>().and_then(|s|s.pending.as_ref()).map(|p|(p.revision,p.value.clone())) else{return;};
    let preferences=crate::settings::entity(cx);
    let state=preferences.read(cx);
    let saved=state.saved>=revision;
    let failure=state.last_save_failure.as_ref().filter(|(failed,_)|*failed>=revision).map(|(_,error)|error.clone());
    if !saved && failure.is_none() {return;}
    let mut pending=cx.global_mut::<Service>().pending.take().unwrap();
    if saved {
        if let Some(mut previous)=cx.global_mut::<Service>().native.replace(pending.native) {
            previous.stop();record(serde_json::json!({"event":"quick_hotkey_previous_cleanup","status":previous.status().snapshot()}));
        }
        let status=cx.global::<Service>().native.as_ref().unwrap().status();
        *STATUS.get().unwrap().lock().unwrap_or_else(|e|e.into_inner())=Some(status);
        cx.global_mut::<Service>().error=None;
        record(serde_json::json!({"event":"quick_hotkey_binding_changed","binding":value,"savedRevision":revision,"status":snapshot()}));
    } else {
        pending.native.stop();
        preferences.update(cx,|state,cx|state.rollback_global_hotkey(&value,pending.previous,cx));
        let error=fm_settings::localization::format("settings.search.hotkey.save_failed",&[("binding",value.clone()),("error",failure.unwrap())]);
        cx.global_mut::<Service>().error=Some(error.clone());
        record(serde_json::json!({"event":"quick_hotkey_change_rejected","requested":value,"reason":"settings_save_failed","error":error,"replacementCleanup":pending.native.status().snapshot(),"retained":snapshot()}));
    }
    for handle in cx.windows() {let _=handle.update(cx,|_,w,_|w.refresh());}
    lifecycle::refresh_runtime();
}

impl Browser {
    #[cfg(all(windows,feature="lertaro-runtime"))]
    fn set_remote_hotkey(&mut self, labels: Vec<String>, cx: &mut Context<Self>) -> bool {
        let Some(task) = crate::search_process::change_hotkey(labels, cx) else { return false; };
        cx.spawn(async move |owner, cx| {
            let result = task.await;
            let _ = owner.update(cx, |host, cx| {
                let result = result.and_then(|binding| {
                    if host.preferences.read(cx).prefs.search.global_hotkey == binding { return Ok(()); }
                    host.preferences.update(cx, |state, cx| state.queue_search_preferences(|prefs| {
                        prefs.global_hotkey = binding;
                        Ok(())
                    }, cx))
                });
                if let Err(error) = result { host.operation_error(error, cx); }
                else { host.sync_hotkey_setting(cx); }
                host.accessibility_epoch += 1;
                cx.notify();
            });
        }).detach();
        true
    }
    pub(crate) fn apply_global_hotkey(&mut self,cx:&mut Context<Self>) {
        if !enabled(&self.preferences.read(cx).prefs) || self.pref_hotkey.read(cx).buffer.marked.is_some() {return;}
        let value=self.pref_hotkey.read(cx).buffer.text.clone();
        #[cfg(all(windows,feature="lertaro-runtime"))]
        if self.set_remote_hotkey(vec![value.clone()], cx) { return; }
        let result=fm_settings::global_hotkey::parse(&value).and_then(|binding|change(binding,cx));
        if let Err(error)=result {
            if cx.try_global::<Service>().is_some() {cx.global_mut::<Service>().error=Some(error.clone());}
            record(serde_json::json!({"event":"quick_hotkey_change_rejected","requested":value,"error":error,"retained":snapshot()}));
            self.operation_error(error,cx);
        } else {self.sync_hotkey_setting(cx);}
        self.accessibility_epoch+=1;cx.notify();
    }
    fn use_alternative_hotkey(&mut self,cx:&mut Context<Self>) {
        #[cfg(all(windows,feature="lertaro-runtime"))]
        {
            let current = binding_label(cx);
            let choices = ["Ctrl+Alt+Shift+F10","Ctrl+Alt+Shift+F9","Ctrl+Alt+Shift+F8","Ctrl+Alt+Shift+F11"]
                .into_iter().filter(|binding| *binding != current).map(str::to_owned).collect();
            if self.set_remote_hotkey(choices, cx) { return; }
        }
        if let Err(error)=change_alternative(cx) {
            if cx.try_global::<Service>().is_some() {cx.global_mut::<Service>().error=Some(error.clone());}
            record(serde_json::json!({"event":"quick_hotkey_change_rejected","requested":"available_alternative","error":error,"retained":snapshot()}));
            self.operation_error(error,cx);
        } else {self.sync_hotkey_setting(cx);}
        self.accessibility_epoch+=1;cx.notify();
    }
    pub(crate) fn sync_hotkey_setting(&self,cx:&mut Context<Self>) {
        let text=self.preferences.read(cx).prefs.search.global_hotkey.clone();
        self.pref_hotkey.update(cx,|input,cx| {
            input.buffer=TextBuffer::default();input.buffer.text=text;
            let end=input.buffer.text.len();input.buffer.selection=end..end;input.buffer.anchor=end;cx.notify();
        });
    }
    pub(crate) fn open_global_hotkey_settings(&mut self,cx:&mut Context<Self>) {
        let category=crate::settings_tab::category::Category::SearchIndex.index();
        self.open_settings_category(category,cx);
    }
    pub(crate) fn render_global_hotkey_settings(
        &self, width: f32, frame: &semantic::Frame, window: &Window, cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::settings_tab::management::Action;
        use fm_settings::localization::tr;
        let d = self.settings_design(cx);
        let input=self.pref_hotkey.clone();
        input.update(cx,|input,_| {input.role=input::InputRole::SettingsOverviewControl;input.settings_overview_metrics=Some((d.field,d.control_height));});
        let field=semantic::element(input.clone(),53643,1,fm_platform_windows::accessibility::Role::TextInput,tr("settings.search.hotkey.label"),
            Some(semantic::Route::InputEntity(input.clone())),Some(input.read(cx).focus.clone()),frame).value(input.read(cx).buffer.text.clone());
        let local = cx.try_global::<Service>().is_some_and(|s|s.pending.is_none());
        #[cfg(all(windows,feature="lertaro-runtime"))]
        let access = local || crate::search_process::manager();
        #[cfg(not(all(windows,feature="lertaro-runtime")))]
        let access = local;
        let launcher = launcher_enabled(&self.preferences.read(cx).prefs);
        let editable=access && launcher && self.preferences.read(cx).sidebar_writable();
        let is_enabled=enabled(&self.preferences.read(cx).prefs);
        let available=editable && is_enabled;
        let toggle=self.settings_toggle_available(53642,tr("全局搜索快捷键"),is_enabled,editable,
            |host,cx|host.toggle_global_hotkey(cx),cx);
        let save_label = tr("settings.search.hotkey.apply");
        let reset_label = tr("settings.search.hotkey.reset");
        let alternative_label = tr("settings.search.hotkey.alternative");
        let draft_changed = input.read(cx).buffer.text != self.preferences.read(cx).prefs.search.global_hotkey;
        let save_role = Action::primary_when(draft_changed);
        let control_width = |label, role| self.settings_management_button_width(label, role, window, cx);
        let save_width = control_width(save_label, save_role);
        let reset_width = control_width(reset_label, Action::Secondary);
        let alternative_width = control_width(alternative_label, Action::Secondary);
        let open_label = tr("打开搜索窗口");
        let open_width = self.settings_text_width(open_label, d.field, FontWeight::NORMAL, window, cx)
            + d.card_padding * 2. + 4.;
        let apply = self.settings_management_button(53644, save_label, save_role, available,
            |s, cx| s.apply_global_hotkey(cx), cx);
        let reset = self.settings_management_button(53646, reset_label, Action::Secondary, available, |s, cx| {
            s.pref_hotkey.update(cx, |input, cx| {
                input.buffer.text = fm_settings::global_hotkey::DEFAULT.into();
                input.buffer.marked = None;
                cx.notify();
            });
            s.apply_global_hotkey(cx);
        }, cx);
        let alternative = self.settings_management_button(53647, alternative_label, Action::Secondary, available,
            |s, cx| s.use_alternative_hotkey(cx), cx);
        let status=status_text(cx);
        let open = self.settings_search_command("search-window", open_label, |s, cx| s.open_search(cx), cx);
        let rules=tr("settings.search.hotkey.rules").to_owned();
        let hint=rules.clone();let theme=self.theme.read(cx).clone();
        let help=semantic::element(div().id("global-hotkey-help").size(px(d.control_height)).flex_none()
            .flex().items_center().justify_center()
            .child(ui_style::glyph(crate::ui_catalog::Glyph::Info, 16., theme.muted))
            .tooltip(move|_,cx|cx.new(|_|ui_style::Hint{text:hint.clone(),theme:theme.clone()}).into()),
            53648,1,fm_platform_windows::accessibility::Role::Label,rules,None,None,frame);
        let row = d.content_row(width, d.toggle_width);
        let status_row = div().w(px(width)).max_w_full().min_w_0().flex_none().flex()
            .gap(px(if row.stacked { d.card_gap / 2. } else { row.gap }))
            .when(row.stacked, |body| body.flex_col())
            .when(!row.stacked, |body| body.items_center())
            .child(div().w(px(row.label)).max_w_full().min_w_0().flex_none().flex().flex_col().gap(px(2.))
                .child(self.settings_subtitle(tr("全局搜索快捷键"), cx))
                .child(semantic::element(self.settings_note(&status,cx),53645,1,
                    fm_platform_windows::accessibility::Role::Label,status,None,None,frame)))
            .child(div().flex_none().child(toggle));
        let group_width = |controls: &[(f32, AnyElement)]| {
            (controls.iter().map(|(width, _)| *width).sum::<f32>()
                + d.card_gap * 0.75 * controls.len().saturating_sub(1) as f32).min(width)
        };
        let editor = is_enabled.then(|| {
            let controls = [
                (196., field.into_any_element()),
                (save_width, apply),
                (d.control_height, help.into_any_element()),
            ];
            self.settings_management_flow(group_width(&controls), controls, cx)
        });
        let mut tools = Vec::with_capacity(3);
        if is_enabled {
            tools.extend([(alternative_width, alternative), (reset_width, reset)]);
        }
        tools.push((open_width, open));
        let tools = self.settings_management_flow(group_width(&tools), tools, cx);
        let controls = div().w_full().min_w_0().flex_none().flex().flex_wrap()
            .items_start().gap(px(d.column_gap))
            .when(is_enabled, |row| row.justify_between())
            .children(editor)
            .child(tools);
        let shortcut = div().w_full().min_w_0().flex_none().flex().flex_col()
            .gap(px(d.card_gap))
            .child(status_row)
            .child(controls);
        let label = tr("关闭启动器时清空搜索框");
        let clear_query = self.preferences.read(cx).prefs.search.clear_launcher_query_on_close;
        let toggle = self.settings_toggle_available(53649, label, clear_query,
            launcher && self.preferences.read(cx).sidebar_writable(), |host, cx| {
                host.preferences.update(cx, |state, cx| state.change(|prefs| {
                    prefs.search.clear_launcher_query_on_close = !prefs.search.clear_launcher_query_on_close;
                }, cx));
            }, cx);
        self.settings_stack(cx).id("global-launcher-content").w(px(width)).max_w_full()
            .child(shortcut)
            .child(self.settings_divider(cx))
            .child(self.settings_content_row(label, "", width, d.toggle_width, toggle, cx))
            .into_any_element()
    }
}
