//! Search host adapters use the existing actor capture and selection paths.
use crate::*;
#[path="quick_content.rs"] mod quick_content;
pub(super) use quick_content::preferred_mode as preferred_quick_mode;
use fm_settings::search_preferences::GlobalSearchMode as ContentMode;
#[link(name = "user32")]
unsafe extern "system" {
    fn GetForegroundWindow() -> isize;
    fn SetWindowPos(hwnd: isize, after: isize, x: i32, y: i32, width: i32, height: i32, flags: u32) -> i32;
}
pub(super) fn quick_foreground() -> isize { unsafe { GetForegroundWindow() } }
pub(super) fn native_window_handle(window: &Window) -> isize {
    raw_window_handle::HasWindowHandle::window_handle(window).ok().and_then(|handle| {
        if let raw_window_handle::RawWindowHandle::Win32(h) = handle.as_raw() { Some(h.hwnd.get()) } else { None }
    }).unwrap_or(0)
}
fn quick_lower_topmost(hwnd: isize) {
    if hwnd != 0 { unsafe { SetWindowPos(hwnd, -2, 0, 0, 0, 0, 0x0013); } }
}
fn quick_toggle_key(event: &KeyDownEvent) -> Option<bool> {
    let m = event.keystroke.modifiers;
    (event.keystroke.key == "f" && m.control && !m.alt && !m.shift && !m.platform).then_some(!event.is_held)
}
#[derive(Clone)]
struct QuickBinding {
    result: search_ui::ResultIdentity,
    row: RowId,
    file: LocatedFile,
}
impl QuickBinding {
    fn accepts(&self, session: &Session, view: &ViewSummary, query_generation: u64, row: &DirectoryRow) -> bool {
        session.accepts(self.result.ticket) && self.result.matches(view, query_generation)
            && row.id == self.row && row.available && row.entry.file == self.file
    }
}
/// Accepted host projection only; no new query/index/selection model.
#[derive(Clone, Debug)]
pub(crate) struct QuickResultStatus {
    pub total: usize,
    pub presented: usize,
    pub loading: bool,
    pub partial: bool,
    pub index_progress: search_ui::QuickIndexProgress,
    pub session: u64,
    pub ticket: Option<Ticket>,
    pub revision: Option<u64>,
    pub query_generation: u64,
    pub view_query_generation: Option<u64>,
    pub primary_index: Option<usize>,
}
impl QuickResultStatus {
    pub(crate) fn label(&self) -> String {
        let text = if self.total > self.presented {
            let total = if self.partial && self.presented > 0 {
                format!("{}+", self.presented)
            } else {
                self.total.to_string()
            };
            fm_settings::localization::format("{} 个结果 · 显示前 {} 个", &[("0", total), ("1", self.presented.to_string())])
        } else { fm_settings::localization::format("{} 个结果", &[("0", format!("{}", self.total))]) };
        if self.loading { fm_settings::localization::format("{text} · 正在搜索", &[("text", format!("{}", text))]) } else { text }
    }
}
/// Entirely transient and owned by this independent host; never persisted.
#[derive(Default)]
pub(super) struct QuickFolderState {
    handoff: Option<u64>,
    open_request: Option<(u64, Ticket, u64)>,
    pub(crate) content: quick_content::QuickContent,
    pub(super) active: Option<fm_contracts::IndexDirectoryScope>,
    pending: Option<u64>,
    path_request: Option<u64>,
    revision: u64,
    global_pick: Option<(fm_query::suggestions::SavedSearch, LocatedFile)>,
    restore: Option<(Ticket,u64,LocatedFile)>,
}
impl QuickFolderState {
    pub(super) fn cancel_path(&mut self) {
        self.path_request = None;
    }
    pub(super) fn cancel_intents(&mut self) {
        self.cancel_path();
        self.pending=None;
        self.restore=None;
        self.open_request=None;
    }
    fn complete_pending(&mut self,token:u64)->bool {
        if self.pending!=Some(token){return false;}
        self.pending=None;true
    }
    pub(super) fn reset(&mut self){
        self.next();self.cancel_intents();self.active=None;self.global_pick=None;
    }
    fn next(&mut self)->u64 {
        self.revision=self.revision.wrapping_add(1);
        self.revision
    }
}
impl Browser {
    pub(super) fn clear_query_history(&mut self, cx: &mut Context<Self>) {
        if let Some(task) = search_process::clear_query_history(cx) {
            let panel = self.search_panel.clone();
            cx.spawn(async move |_, cx| {
                if let Err(error) = task.await {
                    let _ = panel.update(cx, |panel, cx| panel.history_clear_failed(error, cx));
                }
            }).detach();
            return;
        }
        let result = self.preferences.update(cx, |state, cx| state.clear_query_history(cx));
        if let Err(error) = result {
            self.search_panel.update(cx, |panel, cx| panel.history_clear_failed(error, cx));
        }
    }

    pub(super) fn open_quick_result(&mut self, row: RowId, file: LocatedFile, cx: &mut Context<Self>) {
        if self.is_primary || !self.quick_projection_current() { return; }
        let tab = &self.tabs[self.active];
        let Some(ticket) = tab.directory_ticket else { return; };
        let id = next();
        let session = tab.session.id;
        let mut request = SystemRequest {
            schema: SYSTEM_COMMAND_SCHEMA, id, session, command: SystemCommand::Open,
            origin: if self.accessibility_dispatch { CommandOrigin::Accessibility } else { CommandOrigin::List },
            files: Vec::new(),
        };
        self.quick_folder.open_request = Some((id, ticket, tab.query_generation));
        let usage = self.search_open_context(cx);
        if file.id.volume == 0 || file.id.object == 0 {
            self.capture_action(CapturedAction::System(request, Some(row), usage), cx);
            if !self.pending_operations.contains_key(&id) {
                let error = self.operations.read(cx).message.clone();
                if !error.is_empty() { report_quick_open_result(session, id, Err(error), cx); }
            }
            return;
        }
        // This result already identifies one file. The Windows worker checks its
        // identity on disk before opening it, independent of search selection.
        request.files.push(file);
        let owner = self.native_handle;
        self.operations.update(cx, |hub, cx| {
            hub.system_with_search_usage(request, owner, usage, cx);
            if !hub.system_cancellations.contains_key(&id) {
                report_quick_open_result(session, id, Err(hub.message.clone()), cx);
            }
        });
    }

    fn finish_quick_open(&mut self, session: u64, id: u64, result: Result<(), String>, cx: &mut Context<Self>) {
        let tab = &self.tabs[self.active];
        if tab.session.id != session || !self.quick_presentation.interactive() { return; }
        if self.search_panel.read(cx).matches_app_launch(id) {
            match result {
                Ok(()) => {
                    let duration = if quick_foreground() == self.native_handle {
                        ui_style::motion_duration(self.theme.read(cx), ui_style::MotionRole::Popup)
                            .min(Duration::from_millis(48))
                    } else {
                        Duration::ZERO
                    };
                    self.quick_dismiss_with_duration(false, duration, cx);
                }
                Err(error) => self.search_panel.update(cx, |panel, cx| {
                    panel.finish_app_launch(id, cx);
                    panel.path_error(error, cx);
                }),
            }
            return;
        }
        if !tab.directory_ticket.is_some_and(|ticket| self.quick_folder.open_request == Some((id, ticket, tab.query_generation))) {
            return;
        }
        self.quick_folder.open_request = None;
        match result {
            Ok(()) => self.quick_dismiss_with_duration(false, Duration::ZERO, cx),
            Err(error) => self.search_panel.update(cx, |panel, cx| panel.path_error(error, cx)),
        }
    }

    fn quick_folder_capture(&mut self, bound: QuickBinding, levels_up: usize, cx: &mut Context<Self>) {
        if self.is_primary || !self.quick_bound(&bound)
            || self.search_panel.read(cx).composing(cx) {return;}
        let Some(saved)=self.quick_committed_query(cx) else{return;};
        let t=&self.tabs[self.active];
        let Some(view)=t.view.as_ref() else{return;};
        let ticket=view.ticket;let generation=t.query_generation;let revision=view.revision;
        let token=self.quick_folder.next();
        self.quick_folder.pending=Some(token);
        self.quick_folder.restore=None;
        self.close_file_context(cx);
        cx.notify(); // immediately guards Enter, reveal/copy, menus, and row commands.
        let file=bound.file.clone();
        let task=cx.background_executor().spawn(async move {
            fm_application::capture_index_ancestor_scope(ticket, generation, revision, &file, levels_up)
        });
        cx.spawn(async move |owner,cx|{
            let result=task.await;
            let _=owner.update(cx,|s,cx|{
                if !s.quick_folder.complete_pending(token) {return;}
                if s.is_primary || !s.quick_bound(&bound) || s.search_panel.read(cx).composing(cx)
                    || s.quick_committed_query(cx).as_ref()!=Some(&saved) {cx.notify();return;}
                let scope=match result {
                    Ok(scope)=>scope,
                    Err(error) => {
                        s.search_panel.update(cx, |panel, cx| panel.path_error(error, cx));
                        cx.notify();
                        return;
                    }
                };
                if s.quick_folder.active.as_ref().is_some_and(|old|old.directory==scope.directory
                    && old.authority_epoch==scope.authority_epoch){cx.notify();return;}
                if s.quick_folder.active.is_none() {
                    s.quick_folder.global_pick=Some((saved,bound.file.clone()));
                }
                record(serde_json::json!({
                    "event": "quick_folder_scope_applied",
                    "directory": scope.directory.path,
                    "levels_up": levels_up,
                }));
                s.quick_folder.active=Some(scope);
                s.quick_folder_replace_query(cx);
            });
        }).detach();
    }
    fn quick_folder_replace_query(&mut self,cx:&mut Context<Self>) {
        let tab=&mut self.tabs[self.active];
        // Invalidate old row menus and key targets synchronously, before the next paint.
        tab.task.cancel();
        tab.view=None;tab.cache.clear();tab.primary=None;tab.anchor=None;
        tab.pending_pages.clear();tab.offset=0;tab.total=0;
        self.close_file_context(cx);
        self.search(0,cx);
        if let Some(window)=cx.try_global::<IndependentSearchWindow>().map(|w|w.0) {
            cx.defer(move |cx|{
                let _=window.update(cx,|s,w,cx|{
                    if s.quick_presentation.interactive()&&!s.search_panel.read(cx).composing(cx){
                        w.focus(&s.query_input.read(cx).focus);
                    }
                });
            });
        }
        cx.notify();
    }
    fn quick_folder_clear(&mut self,revision:u64,cx:&mut Context<Self>) {
        if self.is_primary || self.quick_folder.revision!=revision
            || self.quick_folder.active.is_none() || self.search_panel.read(cx).composing(cx) {return;}
        self.quick_folder.active=None;
        self.quick_folder.next();
        self.quick_folder.cancel_intents();
        let current=self.search_panel.read(cx).accepted_quick_search(cx);
        let restore=self.quick_folder.global_pick.take()
            .filter(|(old,_)|current.as_ref()==Some(old)).map(|(_,file)|file);
        // If the current keyboard draft is newer, do not submit its old text
        // or interrupt its composition/debounce. Its next normal query is global.
        if current.is_none() {
            self.cancel_search_only(cx);
            let tab=&mut self.tabs[self.active];
            tab.view=None;tab.cache.clear();tab.primary=None;tab.anchor=None;
            cx.notify();return;
        }
        self.quick_folder_replace_query(cx);
        let tab=&self.tabs[self.active];
        self.quick_folder.restore=tab.directory_ticket.zip(restore)
            .map(|(ticket,file)|(ticket,tab.query_generation,file));
    }
    fn quick_folder_restore_pick(&mut self,cx:&mut Context<Self>) {
        if !self.quick_projection_current() {return;}
        let Some((ticket,generation,file))=self.quick_folder.restore.clone() else{return;};
        let tab=&self.tabs[self.active];
        let Some(view)=tab.view.as_ref() else{return;};
        if tab.directory_ticket!=Some(ticket)||tab.query_generation!=generation||tab.primary.is_some() {
            self.quick_folder.restore=None;return;
        }
        if view.ticket!=ticket||view.query_generation!=generation {return;}
        // At most 50 rows are installed into Quick; restoring an offscreen or
        // removed result must not pick a lookalike or alter list bookkeeping.
        if let Some(row)=(0..view.rows.min(50)).filter_map(|i|tab.cache.get(&i))
            .find(|r|r.available && r.entry.file==file) {
            let cmd=DirectoryCommand::Select{ticket,revision:view.revision,
                selection:SelectionCommand::One{row:row.id,toggle:false},primary:Some(row.id)};
            self.quick_folder.restore=None;
            let _=self.send_directory_command(cmd,cx);
        } else if (0..view.rows.min(50)).all(|i|tab.cache.contains_key(&i)){
            self.quick_folder.restore=None;
        }
    }
    pub(crate) fn quick_result_status(&self, presented: usize) -> QuickResultStatus {
        let tab = &self.tabs[self.active];
        QuickResultStatus { total: tab.view.as_ref().map_or(0, |v| v.total), presented,
            partial:matches!(tab.session.state,LoadState::Partial(_)),
            index_progress: {
                #[cfg(all(windows, feature = "native-search-default"))]
                { crate::native_search_runtime::progress() }
                #[cfg(not(all(windows, feature = "native-search-default")))]
                { search_ui::QuickIndexProgress::Ready }
            },
            loading: tab.session.state == LoadState::Loading, session: tab.session.id,
            ticket: tab.view.as_ref().map(|v| v.ticket), revision: tab.view.as_ref().map(|v| v.revision),
            query_generation: tab.query_generation,
            view_query_generation: tab.view.as_ref().map(|v| v.query_generation),
            primary_index: tab.view.as_ref().and_then(|v| v.primary_index) }
    }
    pub(super) fn quick_show(&mut self, cx: &mut Context<Self>) {
        self.suspend_operation_details(cx);
        self.quick_folder.content.mode = preferred_quick_mode(
            self.preferences.read(cx).prefs.search.global_mode, cx);
        let needs_resume = self.quick_presentation.hidden();
        let interrupted_dismissal = self.quick_transition.take().is_some();
        self.quick_blur = None;
        let theme = self.theme.read(cx);
        let duration = if theme.reduce_motion { Duration::ZERO } else {
            ui_style::motion_duration(theme, ui_style::MotionRole::Popup).min(Duration::from_millis(150))
        };
        if self.quick_presentation.show(Instant::now(), duration).is_none() { return; }
        self.search_panel.update(cx, |panel, cx| {
            if interrupted_dismissal { panel.clear_app_launch(cx); }
            if needs_resume { panel.resume_quick(cx); } else { panel.set_active(true, cx); }
        });
        cx.notify();
    }
    fn quick_focus_inside(&self, foreground: isize, cx: &mut App) -> bool {
        if foreground == self.native_handle { return true; }
        let preview = *self.quick_preview.borrow();
        preview.is_some_and(|handle| handle.update(cx, |_, window, _| {
            native_window_handle(window) == foreground
        }).unwrap_or(false))
    }
    pub(super) fn observe_quick_activation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        cx.observe_window_activation(w, |s, w, cx| {
            if w.is_window_active() {
                s.quick_presentation.activated();
                s.quick_blur = None;
                w.set_ime_sensitive_topmost(s.quick_presentation.interactive());
            } else {
                s.search_panel.update(cx, |panel, _| panel.cancel_quick_path());
                w.set_ime_sensitive_topmost(false);
                s.schedule_quick_blur(cx);
            }
        }).detach();
    }
    pub(super) fn schedule_quick_blur(&mut self, cx: &mut Context<Self>) {
        let Some(ticket) = self.quick_presentation.blur_ticket() else { return; };
        self.quick_blur = Some(cx.spawn(async move |owner, cx| {
            Timer::after(Duration::from_millis(150)).await;
            let _ = owner.update(cx, |s, cx| {
                if !s.quick_presentation.accepts_blur(ticket) || s.quick_folder.content.pending_picker || s.file_context_requested() { return; }
                let _completion = s.quick_blur.take();
                let foreground = quick_foreground();
                // Only this Quick and its explicitly retained preview are internal.
                // Unknown foreground is not evidence of an outside click.
                if foreground != 0 && !s.quick_focus_inside(foreground, cx) {
                    record(serde_json::json!({"event":"quick_dismiss_external_focus","hwnd":s.native_handle,"foreground":foreground}));
                    s.quick_dismiss(false, cx);
                }
            });
        }));
    }
    fn activate_host_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(owner) = self.tabs.get(index).map(|tab| tab.session.id) {
            self.activate_page_host(owner, cx);
        }
    }
    fn quick_bound(&self, binding: &QuickBinding) -> bool {
        let tab = &self.tabs[self.active];
        self.quick_projection_current()
            && tab.view.as_ref().is_some_and(|view| tab.cache.values().any(|row|
                binding.accepts(&tab.session, view, tab.query_generation, row)))
    }
    pub(crate) fn locate_quick_file(&mut self, file: LocatedFile, cx: &mut Context<Self>) {
        if !self.quick_presentation.interactive() || self.quick_folder.path_request.is_some() { return; }
        let token = next();
        self.quick_folder.path_request = Some(token);
        #[cfg(all(windows, feature = "lertaro-runtime"))]
        if let Some(task) = crate::search_process::locate_file(file.clone(), cx) {
            cx.spawn(async move |owner, cx| {
                let result = task.await;
                let _ = owner.update(cx, |s, cx| s.finish_quick_location(token, result, cx));
            }).detach();
            return;
        }
        let target = cx.background_executor().spawn(async move { fm_application::input_path::resolve_reveal(&file) });
        cx.spawn(async move |owner, cx| {
            let result = target.await;
            let _ = owner.update(cx, |s, cx| {
                if s.quick_folder.path_request != Some(token) { return; }
                let result = result.and_then(|target| {
                    app_lifecycle::open_captured_location(target, cx).then_some(())
                        .ok_or_else(|| fm_settings::localization::tr("主窗口暂时不能打开路径").into())
                });
                s.finish_quick_location(token, result, cx);
            });
        }).detach();
    }
    fn finish_quick_location(&mut self, token: u64, result: Result<(), String>, cx: &mut Context<Self>) {
        if self.quick_folder.path_request != Some(token) { return; }
        self.quick_folder.cancel_path();
        match result {
            Ok(()) => self.quick_dismiss(false, cx),
            Err(error) => self.search_panel.update(cx, |panel, cx| panel.path_error(error, cx)),
        }
    }
    pub(super) fn quick_open_typed_path(&mut self, cx: &mut Context<Self>) -> bool {
        if self.is_primary || !self.quick_presentation.interactive() || self.search_panel.read(cx).composing(cx) {
            return false;
        }
        let input = self.query_input.read(cx).buffer.text.clone();
        let Some(path) = crate::typed_navigation::quick_path(&input).map(std::path::Path::to_path_buf) else {
            return false;
        };
        if self.quick_folder.path_request.is_some() {
            return true;
        }
        #[cfg(all(windows, feature = "lertaro-runtime"))]
        if let Some(task) = crate::search_process::open_path(path.clone(), cx) {
            let token = next();
            self.quick_folder.path_request = Some(token);
            cx.spawn(async move |window, cx| {
                let result = task.await;
                let _ = window.update(cx, |browser, cx| {
                    if browser.quick_folder.path_request != Some(token) { return; }
                    browser.quick_folder.cancel_path();
                    match result {
                        Ok(()) => browser.quick_dismiss(false, cx),
                        Err(error) => browser.search_panel.update(cx, |panel, cx| panel.path_error(error, cx)),
                    }
                });
            }).detach();
            return true;
        }
        let request = crate::next();
        self.quick_folder.path_request = Some(request);
        self.search_panel.update(cx, |panel, cx| panel.path_error(String::new(), cx));
        let probe = cx.background_executor().spawn(async move {
            fm_application::input_path::resolve_normalized(&path)
        });
        cx.spawn(async move |window, cx| {
            let target = probe.await;
            let _ = window.update(cx, |s, cx| {
                if s.quick_folder.path_request != Some(request) {
                    return;
                }
                s.quick_folder.cancel_path();
                if !s.quick_presentation.interactive() || s.search_panel.read(cx).composing(cx)
                    || s.query_input.read(cx).buffer.text != input {
                    return;
                }
                let result = target.and_then(|target| {
                    let primary = app_lifecycle::primary_window(cx).ok_or("主窗口不可用")?;
                    let moved = primary.update(cx, |host, window, cx| {
                        if host.session_closing.is_some() { return false; }
                        host.navigate_input_target(host.active, target, cx);
                        window.activate_window();
                        true
                    }).unwrap_or(false);
                    if moved { Ok(()) } else { Err("主窗口暂时不能打开路径".into()) }
                });
                match result {
                    Ok(()) => s.quick_dismiss(false, cx),
                    Err(error) => s.search_panel.update(cx, |panel, cx| panel.path_error(error, cx)),
                }
            });
        }).detach();
        true
    }

    pub(super) fn quick_close(&mut self, cx: &mut Context<Self>) {
        if !self.search_panel.read(cx).composing(cx) { self.quick_dismiss(true, cx); }
    }
    pub(crate) fn quick_document_search_entry(&mut self, term:String, cx:&mut Context<Self>) {
        if self.search_panel.read(cx).composing(cx) || self.quick_folder.pending.is_some(){return;}
        #[cfg(all(windows,feature="lertaro-runtime"))]
        if let Some(task) = crate::search_process::document_search(self.quick_folder.active.as_ref().map(|scope| scope.directory.path.clone()), term.clone(), cx) {
            cx.spawn(async move |owner, cx| {
                let result = task.await;
                let _ = owner.update(cx, |host, cx| match result {
                    Ok(()) => host.quick_dismiss(false, cx),
                    Err(error) => host.operation_error(error, cx),
                });
            }).detach();
            return;
        }
        if app_lifecycle::primary_window(cx).is_none(){self.operation_error("主窗口不可用".into(),cx);return;}
        let root=self.quick_folder.active.as_ref().map(|s|s.directory.path.clone());
        self.quick_dismiss(false,cx);
        self.open_document_search_entry(root,term,cx);
    }
    fn quick_dismiss(&mut self, restore: bool, cx: &mut Context<Self>) {
        let theme = self.theme.read(cx);
        let duration = if theme.reduce_motion { Duration::ZERO } else {
            ui_style::motion_duration(theme, ui_style::MotionRole::Popup).min(Duration::from_millis(84))
        };
        self.quick_dismiss_with_duration(restore, duration, cx);
    }

    pub(crate) fn quick_dismiss_with_duration(&mut self, restore: bool, duration: Duration, cx: &mut Context<Self>) {
        let Some(epoch) = self.quick_presentation.dismiss(Instant::now(), duration, restore) else { return; };
        if let Some(search) = self.search_panel.read(cx).accepted_quick_search(cx) {
            self.remember_search(&search, true, cx);
        }
        self.quick_blur = None;
        self.quick_folder.cancel_path();
        self.quick_folder.handoff = None;
        self.quick_folder.open_request = None;
        workspace_host::set_launcher_inspector(self, false, cx);
        self.close_file_context(cx);
        // Presentation cancellation keeps the Browser/actor alive, including any
        // already captured file operation. Real window/app close retains its guards.
        self.quick_transition = Some(cx.spawn(async move |owner, cx| {
            Timer::after(duration).await;
            let _ = owner.update(cx, |s, cx| {
                let Some(restore) = s.quick_presentation.finish_hide(epoch) else { return; };
                let _completion = s.quick_transition.take();
                let return_focus = restore && quick_foreground() == s.native_handle;
                let hidden = fm_platform_windows::tray::hide_owned_window(s.native_handle);
                record(serde_json::json!({"event":"quick_hidden","hwnd":s.native_handle,"hidden":hidden}));
                if !hidden {
                    s.search_panel.update(cx, |panel, cx| panel.clear_app_launch(cx));
                    s.quick_show(cx);
                    return;
                }
                s.quick_folder.content.revoke();
                let clear_query = s.preferences.read(cx).prefs.search.clear_launcher_query_on_close;
                s.search_panel.update(cx, |panel, cx| {
                    panel.content_menu.open = false;
                    panel.set_active(false, cx);
                    if clear_query {
                        let mut draft = panel.snapshot(cx);
                        draft.query.text.clear();
                        panel.restore(draft, cx);
                    }
                });
                s.cancel_search_only(cx);
                app_lifecycle::schedule_memory_release(cx);
                quick_hotkey::return_source(return_focus, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }
    pub(super) fn quick_projection_current(&self) -> bool {
        let tab = &self.tabs[self.active];
        self.quick_folder.content.mode!=ContentMode::Text && self.quick_presentation.interactive() && self.quick_folder.pending.is_none() && tab.directory_projection_current()
    }
    fn quick_inline_view(&self) -> Option<search_ui::inline_details::View<Ticket>> {
        use search_ui::inline_details::{Query, View};
        let tab = &self.tabs[self.active];
        let view = tab.view.as_ref()?;
        if !self.quick_projection_current()
            || !matches!(tab.session.state, LoadState::Complete | LoadState::Empty | LoadState::Partial(_))
            || tab.directory_ticket != Some(view.ticket)
            || !tab.session.accepts(view.ticket)
            || view.query_generation != tab.query_generation
        { return None; }
        Some(View { query: Query { ticket: view.ticket, generation: view.query_generation }, revision: view.revision })
    }
    fn quick_inline_primary(&self) -> Option<(&RowId, &LocatedFile, &DirectoryRow)> {
        let stamp = self.quick_inline_view()?;
        let tab = &self.tabs[self.active];
        let view = tab.view.as_ref()?;
        let index = view.primary_index.filter(|i| *i < view.rows.min(50))?;
        if !tab.selection_fresh.contains(&index) { return None; }
        let (id, file) = tab.primary.as_ref()?;
        let row = tab.cache.get(&index)?;
        let binding = QuickBinding { result: search_ui::ResultIdentity::from_view(view), row: *id, file: file.clone() };
        if stamp.query.ticket != view.ticket || !row.selected
            || !binding.accepts(&tab.session, view, tab.query_generation, row) { return None; }
        Some((id, file, row))
    }
    pub(crate) fn quick_toggle_inline_details(&mut self, displayed: search_ui::inline_details::View<Ticket>, cx: &mut Context<Self>) {
        let current = self.quick_inline_view();
        let has_primary = self.quick_inline_primary().is_some();
        let changed = self.search_panel.update(cx, |panel, cx|
            panel.toggle_quick_details(displayed, current, has_primary, cx));
        if changed { cx.notify(); }
    }
    fn quick_committed_query(&self, cx: &App) -> Option<fm_query::suggestions::SavedSearch> {
        let tab = &self.tabs[self.active];
        if !matches!(tab.session.state, LoadState::Complete | LoadState::Empty | LoadState::Partial(_)) {
            return None;
        }
        let view = tab.view.as_ref()?;
        if view.total == 0 || view.ticket.session != tab.session.id
            || view.query_generation != tab.query_generation
            || tab.directory_ticket != Some(view.ticket) || !tab.session.accepts(view.ticket)
        {
            return None;
        }
        let saved = self.search_panel.read(cx).accepted_quick_search(cx)?;
        if tab.search_draft.as_ref() != Some(&saved) { return None; }
        Some(saved)
    }
    fn quick_more(&mut self, cx: &mut Context<Self>) {
        if !self.quick_projection_current() || self.quick_folder.handoff.is_some() { return; }
        let Some(search) = self.quick_committed_query(cx) else { return; };
        let tab = &self.tabs[self.active];
        let view = tab.view.as_ref().expect("committed query has an admitted view");
        let source = search_ui::ResultIdentity::from_view(view);
        let selected = tab.primary.as_ref().map(|(_, file)| file.clone());
        let anchor = selected.clone().or_else(|| {
            if view.total <= search_ui::QUICK_FILE_LIMIT { return None; }
            tab.cache.get(&(search_ui::QUICK_FILE_LIMIT - 1))
                .filter(|row| row.available).map(|row| row.entry.file.clone())
        });
        let directory = self.quick_folder.active.clone();
        #[cfg(all(windows, feature = "lertaro-runtime"))]
        if let Some(task) = crate::search_process::open_results(&search, directory.clone(), cx) {
            let token = next();
            self.quick_folder.handoff = Some(token);
            cx.spawn(async move |window, cx| {
                let result = task.await;
                let _ = window.update(cx, |browser, cx| {
                    if browser.quick_folder.handoff != Some(token) { return; }
                    browser.quick_folder.handoff = None;
                    match result {
                        Ok(()) => browser.quick_dismiss(false, cx),
                        Err(error) => browser.search_panel.update(cx, |panel, cx| panel.path_error(error, cx)),
                    }
                });
            }).detach();
            return;
        }
        let Some(primary) = app_lifecycle::primary_window(cx) else {
            self.search_panel.update(cx, |panel,cx| panel.path_error("主窗口暂不可用".into(),cx));
            return;
        };
        let request = search_ui::PageOpenRequest::Results { source, search: search.clone() };
        let requested_scope = directory.clone();
        let owner = primary.update(cx, |host, _, cx| {
            if host.session_closing.is_some() { return None; }
            host.open_search_page_with_body(request, None, requested_scope, cx)
        }).ok().flatten();
        let Some(owner) = owner else {
            self.search_panel.update(cx, |panel,cx| panel.path_error("搜索页无法打开，请检查主窗口后重试".into(),cx));
            return;
        };
        let attempt = next();
        self.quick_folder.handoff = Some(attempt);
        record(serde_json::json!({"event":"quick_more_accepted","source":source.ticket,
            "revision":source.revision,"destination":owner,"term":search.query.text}));
        cx.notify();
        cx.spawn(async move |quick, cx| {
            let began = Instant::now();
            loop {
                Timer::after(Duration::from_millis(26)).await;
                let Ok(pending) = quick.update(cx, |quick,cx| {
                    if quick.quick_folder.handoff != Some(attempt) { return false; }
                    let current = quick.tabs[quick.active].query_generation == source.query_generation
                        && quick.quick_projection_current() && quick.quick_folder.active == directory
                        && quick.search_panel.read(cx).accepted_quick_search(cx).as_ref() == Some(&search);
                    if !current {
                        quick.quick_folder.handoff = None;
                        cx.notify();
                        return false;
                    }
                    let yield_loading = began.elapsed() >= Duration::from_secs(3);
                    let transition = primary.update(cx, |host, window, cx| {
                        let tab = &host.tabs[host.active];
                        if tab.session.id != owner || tab.search_draft.as_ref() != Some(&search) || tab.options.index_directory != directory {
                            return Some(false);
                        }
                        if !yield_loading && matches!(tab.session.state, LoadState::Unknown | LoadState::Loading) { return None; }
                        let current_view = tab.view.as_ref().filter(|_| tab.directory_projection_current());
                        let target = anchor.as_ref().and_then(|file| current_view.and_then(|_|
                            tab.cache.iter().find(|(_, row)| row.available && row.entry.file == *file).map(|(&index, _)| index)
                        ));
                        if !yield_loading && anchor.is_some() && target.is_none() {
                            if let Some(view) = current_view {
                                let initial = 0..view.rows.min(search_ui::QUICK_FILE_LIMIT);
                                if initial.clone().any(|index| !tab.cache.contains_key(&index)) {
                                    host.request_range(initial, cx);
                                    return None;
                                }
                            }
                        }
                        if let Some(index) = target {
                            if selected.as_ref() == anchor.as_ref() {
                                host.select_model(index, Modifiers::default(), cx);
                            }
                            host.reveal_view_source(index);
                        }
                        quick_lower_topmost(quick.native_handle);
                        window.activate_window();
                        let _ = fm_platform_windows::quick_hotkey::activate_owned_window(host.native_handle);
                        record(serde_json::json!({"event":"quick_handoff_visible","session":owner,
                            "continued_at":target,"loaded":!matches!(host.tabs[host.active].session.state,LoadState::Loading)}));
                        Some(true)
                    }).ok().flatten();
                    match transition {
                        Some(true) => { quick.quick_dismiss(false,cx); false }
                        Some(false) => { quick.quick_folder.handoff = None; cx.notify(); false }
                        None if yield_loading => { quick.quick_folder.handoff = None; cx.notify(); false }
                        None => true,
                    }
                }) else { break; };
                if !pending { break; }
            }
        }).detach();
    }
    pub(super) fn render_quick_search(
        &mut self,
        frame: &semantic::Frame,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.quick_native_configured && self.native_handle != 0 {
            w.set_ime_sensitive_topmost(self.quick_presentation.interactive());
            self.quick_native_configured = true;
        }
        let theme = self.theme.read(cx).clone();
        if self.quick_folder.content.mode!=ContentMode::Text {self.request_range(0..self.count().min(50), cx);}
        let roles = ui_style::Metrics::new(&theme);
        let weak = cx.entity().downgrade();
        self.quick_folder_restore_pick(cx);
        let current = self.quick_projection_current();
        let tab = &self.tabs[self.active];
        let page_ready = tab.view.as_ref().is_some_and(|view| {
            (0..view.rows.min(search_ui::QUICK_FILE_LIMIT)).all(|index| tab.cache.contains_key(&index))
        });
        let visible_projection = (current && page_ready) || self.quick_presentation.hiding();
        let more_enabled = current && page_ready && self.quick_committed_query(cx).is_some();
        let handoff_pending = self.quick_folder.handoff.is_some();
        let chip=self.quick_folder.active.as_ref().map(|scope|{
            let p=&scope.directory.path;
            let full_path=p.to_string_lossy().into_owned();
            let label=p.file_name().map(|n|n.to_string_lossy().into_owned()).unwrap_or_else(||full_path.clone());
            let revision=self.quick_folder.revision;
            search_ui::QuickFolderChip{label,full_path,clear:std::rc::Rc::new(move|s,cx|s.quick_folder_clear(revision,cx))}
        });
        let menu_requested=self.file_context_requested();
        self.search_panel.update(cx, |p, cx| {
            p.set_host_menu_requested(menu_requested,cx);
            p.freeze_quick_size(self.quick_presentation.hiding());
            p.set_quick_folder_chip(chip);
            p.quick_more_pending = handoff_pending;
            p.quick_actions(
                weak,
                Some(std::rc::Rc::new(|s, cx| s.open_settings(cx))),
                Some(std::rc::Rc::new(|s, cx| s.quick_close(cx))),
                more_enabled.then(|| std::rc::Rc::new(|s: &mut Browser, cx: &mut Context<Browser>| s.quick_more(cx)) as semantic::Command),
                cx,
            )
        });
        let mut rows = Vec::new();
        if let Some(view) = self.tabs[self.active].view.as_ref().filter(|_| match self.quick_folder.content.mode {
            ContentMode::Files => visible_projection,
            ContentMode::Text => false,
            ContentMode::Both => visible_projection && self.tabs[self.active].search_draft.as_ref()
                .is_some_and(|draft| draft.query.text.trim() == self.query_input.read(cx).buffer.text.trim()),
        }) {
            let session = self.tabs[self.active].session.id;
            let visible = view.rows.min(search_ui::QUICK_FILE_LIMIT);
            rows.reserve(visible);
            let result = search_ui::ResultIdentity::from_view(view);
            for index in 0..visible {
                let Some(row) = self.row(index) else { continue };
                let id = row.id;
                let file = row.entry.file.clone();
                let binding = QuickBinding { result, row: id, file: file.clone() };
                let clicked = binding.clone();
                let available = row.available && visible_projection;
                let selected = row.selected;
                let action = |command: SystemCommand| -> semantic::Command {
                    let bound = binding.clone();
                    std::rc::Rc::new(move |s, cx| {
                        if s.quick_bound(&bound) {
                            match command {
                                SystemCommand::Open => s.open_quick_result(id, bound.file.clone(), cx),
                                SystemCommand::Reveal => s.locate_captured_file(bound.file.clone(), cx),
                                _ => s.system_command(command, CommandOrigin::List, Some(id), cx),
                            }
                        }
                    })
                };
                let interaction_key = self.interaction_key(index);
                let context_binding=binding.clone();
                let selection_binding = binding.clone();
                rows.push(search_ui::QuickRow {
                    file: file.clone(), actor_index: index, is_dir:row.entry.is_dir,excerpt:None,
                    entry: row.entry.clone(),
                    select: available.then(|| std::rc::Rc::new(move |host: &mut Browser, cx: &mut Context<Browser>| {
                        if host.quick_bound(&selection_binding)
                            && host.tabs[host.active].primary.as_ref().is_none_or(|(id, file)|
                                *id != selection_binding.row || *file != selection_binding.file)
                        {
                            host.select_model(index, Modifiers::default(), cx);
                        }
                    }) as semantic::Command),
                    narrow: (available && !row.entry.is_link && file.path.parent().is_some()
                        && fm_application::index_parent_scope_available()).then(|| {
                        let binding = binding.clone();
                        std::rc::Rc::new(move |levels_up, host: &mut Browser, cx: &mut Context<Browser>|
                            host.quick_folder_capture(binding.clone(), levels_up, cx)) as search_ui::QuickFolder
                    }),
                    context:available.then(||std::rc::Rc::new(move |position,window:&mut Window,host:&mut Browser,cx:&mut Context<Browser>|{
                        if host.quick_bound(&context_binding) && let Some(key) = interaction_key {
                            host.open_file_context(index, key, &context_binding.file, position, window, cx);
                        }
                    }) as search_ui::QuickContext),
                    key: format!("{session}-{}", id.0),
                    title_matches: if available {crate::ui_elided_label::spans::filename(&row.entry.name,&self.tabs[self.active].options)} else {Vec::new()},
                    title: row.entry.name.clone(),
                    location: file
                        .path
                        .parent()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    kind: if row.entry.is_dir { fm_settings::localization::tr("文件夹").into() } else {
                        file.path.extension().map(|s| s.to_string_lossy().to_uppercase())
                            .filter(|s| !s.is_empty()).unwrap_or_else(|| fm_settings::localization::tr("文件").into())
                    },
                    selected,
                    icon: Some(ui_icons::launcher_entry_icon(&row.entry, available, roles.quick_icon_size)),
                    click: available.then(|| {
                        std::rc::Rc::new(
                            move |event: &ClickEvent, name_hit: bool, scale: f32,
                                  s: &mut Browser,
                                  cx: &mut Context<Browser>| {
                                if !s.quick_projection_current() || s.row(index).is_none_or(|row| row.entry.file != clicked.file) {
                                    return;
                                }
                                if let Some(key) = interaction_key {
                                    s.route_item_click(index, key, name_hit, event, scale, cx);
                                }
                            },
                        ) as search_ui::QuickClick
                    }),
                    open: available.then(|| action(SystemCommand::Open)),
                    reveal: available.then(|| action(SystemCommand::Reveal)),
                    copy_path: available.then(|| action(SystemCommand::CopyPath)),
                    open_with: (available && !row.entry.is_dir).then(|| action(SystemCommand::OpenWith)),
                    properties: available.then(|| action(SystemCommand::Properties)),
                });
            }
        }
        // Use the accepted actor index, never an index into the sparse Quick row Vec.
        let inline_view = self.quick_inline_view();
        let inline_primary = self.quick_inline_primary().map(|(id, file, row)| {
            let path = &row.entry.file.path;
            search_ui::InlinePrimary {
                primary_id: *id, primary_file: file.clone(), row_id: row.id, file: row.entry.file.clone(),
                selected: row.selected, available: row.available, name: row.entry.name.clone(),
                kind: if row.entry.is_dir { fm_settings::localization::tr("文件夹").into() } else {
                    path.extension().map(|s| s.to_string_lossy().to_uppercase())
                        .filter(|s| !s.is_empty()).unwrap_or_else(|| fm_settings::localization::tr("文件").into())
                },
                parent: path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
            }
        });
        self.search_panel.update(cx, |p, _| p.set_quick_inline_projection(inline_view, inline_primary));
        let mut result_status=self.quick_result_status(rows.len().min(50));
        result_status.loading |= current && !page_ready;
        let body_only=self.quick_folder.content.mode==ContentMode::Text;
        let projection=self.quick_content_projection(&mut rows,cx);
        if body_only {
            result_status.total=0;result_status.loading=false;result_status.partial=false;result_status.primary_index=None;
            result_status.index_progress = search_ui::QuickIndexProgress::Ready;
        }
        self.search_panel.update(cx,|p,_|p.content_projection=projection);
        let error = match &self.tabs[self.active].session.state {
            LoadState::Failed(message) if !body_only => Some(message.clone()), _ => None,
        };
        let trace = serde_json::json!({"event":"quick_result_status","hwnd":self.native_handle,
            "total":result_status.total,"presented":result_status.presented,"loading":result_status.loading,
            "session":result_status.session,"ticket":result_status.ticket,"revision":result_status.revision,
            "error":error,"more_enabled":more_enabled,
            "theme":{"font":theme.font,"fallbacks":theme.fallbacks,"weight":theme.font_weight,
                "name_size":theme.font_size,"details_size":theme.details_font_size,
                "canvas":theme.canvas,"text":theme.text,
                "query_size":roles.quick_query_size,
                "result_name_size":roles.quick_name_size,
                "result_details_size":roles.quick_details_size},
            "selected_rows":rows.iter().enumerate().filter(|(_, r)| r.selected)
                .map(|(i,r)| (i,r.title.clone())).collect::<Vec<_>>()});
        if self.last_quick_trace.as_ref() != Some(&trace) {
            record(trace.clone());
            self.last_quick_trace = Some(trace);
        }
        {
            let p = &self.preferences.read(cx).prefs.search;
            let include = p.include_executables;
            let hidden = p.hidden.clone();
            self.search_panel.update(cx, |panel,_| panel.set_app_privacy(include, &hidden));
        }
        let requested = self.search_panel.read(cx).launcher_preview_file(cx);
        let file = requested.filter(|file| current && self.tabs[self.active].primary.as_ref()
            .is_some_and(|(_, primary)| primary == file));
        let viewport_width = f32::from(w.viewport_size().width);
        let preview_width = search_ui::quick_interaction::pane_width(viewport_width - 2.5 * theme.gap - 2., theme.gap);
        workspace_host::sync_launcher_inspector(self, file.is_some() && preview_width >= 80., cx);
        let inspector = file.and_then(|file| workspace_host::render_launcher_inspector(self, preview_width, w, frame, cx)
            .map(|body| (file, body)));
        let card = search_ui::SearchPanel::render_quick_card_with_status(
            &self.search_panel,
            frame,
            rows,
            &result_status,
            error.as_deref(),
            inspector,
            w,
            cx,
        );
        let context_menu=self.render_file_context(w,frame,cx);
        let (visual, animating) = self.quick_presentation.visual(Instant::now());
        let offset = if self.search_panel.read(cx).composing(cx) { 0. } else { visual.offset };
        if animating { w.request_animation_frame(); }
        semantic::element(
            div()
                .size_full()
                .relative().top(px(offset)).opacity(visual.opacity)
                .text_color(rgb(theme.text))
                .font(ui_style::font(&theme))
                .text_size(px(theme.font_size))
                .track_focus(&self.focus)
                .key_context("Browser QuickSearch")
                .on_action(cx.listener(|s, _: &OpenSettings, _, cx| s.open_settings(cx)))
                .on_action(cx.listener(|s, _: &NewSearch, _, cx| s.toggle_search(cx)))
                .on_action(cx.listener(|s, _: &OpenSelected, _, cx| {
                    if s.quick_projection_current() && !s.search_panel.read(cx).composing(cx) {
                        s.system_command(SystemCommand::Open, CommandOrigin::Keyboard, None, cx);
                    }
                }))
                .on_action(cx.listener(|s, _: &CopyFiles, _, cx| {
                    if s.quick_projection_current() && !s.search_panel.read(cx).composing(cx) {
                        s.capture_action(CapturedAction::Clipboard(false), cx);
                    }
                }))
                .on_action(cx.listener(|s, _: &CancelTask, w, cx| {
                    if !s.dismiss_context_popup(cx)
                        && !s.search_panel.update(cx, |p, cx| p.dismiss_popup(cx) || p.quick_back(w, cx))
                    { s.quick_close(cx); }
                    cx.stop_propagation();
                }))
                .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                    if let Some(toggle) = quick_toggle_key(e) {
                        if toggle { s.toggle_search(cx); }
                        cx.stop_propagation(); return;
                    }
                    if !s.search_panel.read(cx).composing(cx)
                        && crate::chrome_ui::route_tab(e, w, cx) { return; }
                    if s.quick_projection_current() && s.query_input.read(cx).buffer.marked.is_none()
                        && matches!(
                            e.keystroke.key.as_str(),
                            "up" | "down" | "pageup" | "pagedown" | "home" | "end"
                        )
                    {
                        s.key_selection(&e.keystroke.key, e.keystroke.modifiers, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(card).children(context_menu),
            1,
            1,
            fm_platform_windows::accessibility::Role::Window,
            fm_settings::localization::tr("FilesMate 搜索"),
            None,
            None,
            frame,
        )
        .root(self.accessibility.clone())
        .into_any_element()
    }
}
pub(super) fn report_quick_open_result(session: u64, id: u64, result: Result<(), String>, cx: &mut App) {
    if let Some(launcher) = cx.try_global::<IndependentSearchWindow>().map(|window| window.0) {
        cx.defer(move |cx| {
            let _ = launcher.update(cx, |host, _, cx| host.finish_quick_open(session, id, result, cx));
        });
    }
}
#[cfg(test)]
mod search_polish_tests {
    use super::*;
    fn fixture() -> (Session, ViewSummary, DirectoryRow, QuickBinding) {
        let mut session=Session::new(7, "C:/search-fixture".into());
        let (ticket,_)=session.begin(Lane::Query);
        let row=DirectoryRow { tree_lines: None, id:RowId(9), entry:Entry {
            details:Default::default(),file:LocatedFile {id:FileId{volume:1,object:2},path:"C:/search-fixture/a.txt".into()},
            name:"a.txt".into(),is_dir:false,is_link:false,size:12,modified_ms:0,
        }, depth:0,expanded:false,selected:true,available:true,state:LoadState::Complete };
        let view=ViewSummary {
            cache_epoch:0,selection_revision:0,memory_revision:0,cached_rows:vec![],
            metadata:Default::default(),selection_size:Default::default(),ticket,revision:5,
            query_generation:3,root:RowId(1),root_file:None,rows:1,total:1,selected:1,
            state:LoadState::Complete,issues:0,unknown:0,anchor_index:0,preview_changed:false,
            primary:Some((row.id,row.entry.clone())),primary_index:Some(0),
        };
        let binding=QuickBinding {result:search_ui::ResultIdentity::from_view(&view),row:row.id,file:row.entry.file.clone()};
        (session,view,row,binding)
    }
    #[test]
    fn cancelled_and_replaced_queries_cannot_use_retained_row_actions() {
        let (mut session,view,row,binding)=fixture();
        assert!(binding.accepts(&session,&view,3,&row));
        session.cancel(Lane::Query);
        assert!(!binding.accepts(&session,&view,3,&row));
        let (next,_)=session.begin(Lane::Query);
        assert!(!binding.accepts(&session,&view,3,&row));
        let mut new=view.clone();new.ticket=next;new.query_generation=4;
        assert!(!binding.accepts(&session,&new,4,&row));
        let fresh=QuickBinding {result:search_ui::ResultIdentity::from_view(&new),..binding};
        assert!(fresh.accepts(&session,&new,4,&row));
        assert!(!fresh.accepts(&session,&new,5,&row));
        new.revision+=1;assert!(!fresh.accepts(&session,&new,4,&row));
        assert!(!fresh.accepts(&Session::new(8,"C:/other".into()),&new,4,&row));
    }
    #[test]
    fn row_callbacks_keep_path_file_identity_and_availability_together() {
        let (session,view,row,binding)=fixture();
        for change in 0..4 {
            let mut replaced=row.clone();
            match change {
                0=>replaced.id=RowId(10),
                1=>replaced.entry.file.id.object+=1,
                2=>replaced.entry.file.path="C:/search-fixture/renamed.txt".into(),
                _=>replaced.available=false,
            }
            assert!(!binding.accepts(&session,&view,3,&replaced));
        }
    }
    #[test]
    fn quick_toggle_consumes_only_ctrl_f_and_held_keys_never_toggle_again() {
        let key=|text:&str,held|KeyDownEvent{keystroke:Keystroke::parse(text).unwrap(),is_held:held};
        assert_eq!(quick_toggle_key(&key("ctrl-f",false)),Some(true));
        assert_eq!(quick_toggle_key(&key("ctrl-f",true)),Some(false));
        for text in ["f","ctrl-shift-f","alt-f","ctrl-alt-f","tab","shift-tab","enter","space"] {
            assert_eq!(quick_toggle_key(&key(text,false)),None);
        }
    }
}
#[cfg(test)]
#[path = "host_search_user_path_tests.rs"]
mod user_path_tests;
#[cfg(all(test, windows))]
#[path = "search_restore_user_path_tests.rs"]
mod search_restore_user_path_tests;

#[cfg(test)]
mod quick_folder_scope_tests {
    use super::QuickFolderState;
    #[test]
    fn clear_and_retype_does_not_allow_a_late_capture_to_own_next_query() {
        let mut state=QuickFolderState::default();
        let abandoned=state.next();state.pending=Some(abandoned);
        state.reset();
        let current=state.next();state.pending=Some(current);
        assert!(!state.complete_pending(abandoned));
        assert_eq!(state.pending,Some(current));
        assert!(state.complete_pending(current));
        assert!(!state.complete_pending(current));
    }
    #[test]
    fn dismissal_rejects_a_pending_scope_capture_without_issuing_io() {
        let mut state=QuickFolderState::default();
        let abandoned=state.next();state.pending=Some(abandoned);
        state.cancel_intents();
        assert!(!state.complete_pending(abandoned));
    }
}

#[cfg(all(windows,feature="lertaro-qa",feature="experimental-compact-test-hooks"))]
#[path="qa_scope21_flow.rs"] mod qa_scope21_flow;
#[cfg(all(windows,feature="lertaro-qa",feature="experimental-compact-test-hooks"))]
pub(super) use qa_scope21_flow::begin as begin_scope21_qa;
