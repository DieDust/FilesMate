//! Tab-only commands. Directory loading, save admission and page hosts stay owned
//! by their existing services; every delayed action retains a session identity.
pub(crate) mod policy;
use crate::{
    Browser, TabKind, semantic,
    ui_catalog::CommandId,
    ui_style,
};
use gpui::{prelude::*, *};
use policy::{BatchProgress, ClosePlan, CloseScope};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

impl Browser {
    pub(crate) fn tab_name_editor(&self, input: &Entity<crate::input::Input>,
        frame: &semantic::Frame, cx: &mut Context<Self>) -> (AnyElement, AnyElement) {
        use fm_platform_windows::accessibility::Role;
        use fm_settings::localization::tr;
        use crate::ui_catalog::Glyph;
        let theme = self.theme.read(cx);
        let accent = theme.accent;
        let (ink, hover) = (theme.text, theme.hover);
        let field = input.read(cx);
        let input_id = input.entity_id();
        let field = semantic::element(input.clone(), 9_525_010, 1, Role::TextInput, tr("workspace.pane_tab.title"),
            Some(semantic::Route::InputEntity(input.clone())), Some(field.focus.clone()), frame)
            .value(field.buffer.text.clone());
        let field = div().w_full().min_w_0().overflow_hidden().border_1().border_color(rgb(accent))
            .rounded(px(4.)).child(field).into_any_element();
        let mut actions = div().flex_none().flex().items_center().gap(px(2.));
        for (node, key, label, glyph, save) in [
            (9_525_011, "tab-name-save", tr("保存名称"), Glyph::Check, true),
            (9_525_012, "tab-name-cancel", tr("取消"), Glyph::Close, false),
        ] {
            let run: semantic::Command = std::rc::Rc::new(move |s, cx| s.finish_top_tab_rename(input_id, save, cx));
            let click = run.clone();
            let button = div().id(key).size(px(22.)).flex_none().flex().items_center().justify_center()
                .rounded(px(4.)).cursor_pointer().hover(move |d| d.bg(rgb(hover)))
                .on_mouse_down(MouseButton::Left, |_, w, cx| { w.prevent_default(); cx.stop_propagation(); })
                .on_click(cx.listener(move |s, _, _, cx| { click(s, cx); cx.stop_propagation(); }))
                .child(ui_style::glyph(glyph, 12., ink));
            actions = actions.child(semantic::element(button, node, 1, Role::Button, label,
                Some(semantic::Route::Button { key, run }), None, frame));
        }
        (field, actions.into_any_element())
    }

    pub(crate) fn jump_to_top_tab(&mut self, number: u8, cx: &mut Context<Self>) {
        if crate::workspace_host::route_outer_page(self, cx, move |owner, cx| {
            owner.jump_to_top_tab(number, cx);
        }) { return; }
        if !self.is_primary || self.is_picker() { return; }
        let mut available = self.tabs.iter().filter(|tab| tab.pending_tab_admission.is_none());
        let target = match number {
            1..=8 => available.nth(usize::from(number - 1)),
            9 => available.next_back(),
            _ => None,
        };
        if let Some(tab) = target && tab.session.id != self.tabs[self.active].session.id {
            self.activate_page_host(tab.session.id, cx);
        }
    }

    pub(crate) fn cycle_top_tab(&mut self, backward: bool, cx: &mut Context<Self>) {
        if crate::workspace_host::route_outer_page(self, cx, move |owner, cx| {
            owner.cycle_top_tab(backward, cx);
        }) { return; }
        let len = self.tabs.len();
        let step = if backward { len.saturating_sub(1) } else { 1 };
        let next = (1..len).map(|distance| (self.active + distance * step) % len)
            .find(|&index| self.tabs[index].pending_tab_admission.is_none());
        if let Some(index) = next {
            self.activate_page_host(self.tabs[index].session.id, cx);
        }
    }

    pub(super) fn activate_top_tab_from_strip(&mut self, session: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.activate_page_host_with_focus(session, false, cx) {
            window.focus(&self.semantic_focus(100 + self.active as u64, cx));
        }
    }

    pub(super) fn step_top_tab_from_strip(
        &mut self, session: u64, direction: isize, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Some(index) = self.tabs.iter().position(|tab| tab.session.id == session) else { return; };
        let next = if direction < 0 {
            self.tabs[..index].iter().rfind(|tab| tab.pending_tab_admission.is_none())
        } else {
            self.tabs[index + 1..].iter().find(|tab| tab.pending_tab_admission.is_none())
        };
        if let Some(session) = next.map(|tab| tab.session.id) {
            self.activate_top_tab_from_strip(session, window, cx);
        }
    }

    pub(super) fn wheel_top_tab_from_strip(
        &mut self, event: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>,
    ) {
        if event.modifiers.modified()
            || !self.preferences.read(cx).prefs.workspace.wheel_switches_tabs
            || self.approved_chrome.has_popup() || self.operation_decision_open(cx) || cx.has_active_drag()
        {
            return;
        }
        let delta = event.delta.pixel_delta(px(1.));
        let x = f32::from(delta.x);
        let y = f32::from(delta.y);
        let movement = if y.abs() >= x.abs() { y } else { x };
        if movement == 0. {
            return;
        }
        let active = self.tabs[self.active].session.id;
        let direction = if movement < 0. { 1 } else { -1 };
        self.step_top_tab_from_strip(active, direction, window, cx);
        cx.stop_propagation();
    }

    pub(crate) fn top_tabs_enabled(&self, cx: &App) -> bool {
        self.is_primary
            && self.workspace.as_ref().is_none_or(|binding| binding.embedded.is_none())
            && self.preferences.read(cx).prefs.workspace.advanced_tabs
    }

    pub(crate) fn top_tab_is_pinned(&self, session: u64, cx: &App) -> bool {
        self.top_tabs_enabled(cx)
            && self.tabs.iter().any(|tab| tab.session.id == session && tab.top_pinned)
    }

    pub(super) fn set_top_tab_pinned(&mut self, session: u64, pinned: bool, cx: &mut Context<Self>) {
        if !self.top_tabs_enabled(cx)
            || self.approved_chrome.batch_closing_tabs
            || self.pending_tab_close.is_some()
            || self.session_closing.is_some()
        {
            return;
        }
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.session.id == session) else {
            return;
        };
        if tab.pending_tab_admission.is_some() || tab.top_pinned == pinned {
            return;
        }
        tab.top_pinned = pinned;
        self.accessibility_epoch += 1;
        self.persist_workspace(cx);
        cx.notify();
    }

    fn inactive_top_tab(&self, index: usize, now: Instant) -> bool {
        let tab = &self.tabs[index];
        tab.pending_tab_admission.is_none()
            && policy::inactive_for_cleanup(index == self.active, tab.last_top_activity, now)
    }

    fn can_cleanup_top_tab(&self, session: u64, cx: &App) -> bool {
        self.top_tabs_enabled(cx)
            && self.tabs.iter().position(|tab| tab.session.id == session).is_some_and(|index| {
                !self.tabs[index].top_pinned && self.inactive_top_tab(index, Instant::now())
            })
    }

    fn skip_inactive_tab_close(&mut self, session: u64, cx: &mut Context<Self>) -> bool {
        if self.approved_chrome.inactive_tab_close_target != Some(session)
            || self.can_cleanup_top_tab(session, cx)
        {
            return false;
        }
        self.abandon_inactive_tab_close_wait(cx);
        true
    }

    fn abandon_inactive_tab_close_wait(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.approved_chrome.inactive_tab_close_target else { return; };
        if self.pending_tab_close.is_some_and(|(pending, _)| pending == session) {
            self.pending_tab_close = None;
        }
        let waiting = fm_settings::localization::tr("正在保存该标签的最新视图，确认后关闭");
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.session.id == session)
            .filter(|tab| tab.memory_notice == waiting)
        {
            tab.memory_notice.clear();
            cx.notify();
        }
    }

    pub(crate) fn tab_close_plan(
        &self, anchor: Option<u64>, scope: CloseScope, cx: &App,
    ) -> ClosePlan {
        let advanced = self.top_tabs_enabled(cx);
        let now = Instant::now();
        let tabs = self.tabs.iter().enumerate().map(|(index, tab)| policy::Tab {
            session: tab.session.id,
            navigable: matches!(tab.kind, TabKind::Directory | TabKind::Home),
            home: tab.kind == TabKind::Home,
            pinned: advanced && tab.top_pinned,
            inactive: advanced && scope == CloseScope::Inactive && self.inactive_top_tab(index, now),
        }).collect::<Vec<_>>();
        policy::close_plan(&tabs, anchor, scope)
    }

    pub(crate) fn tab_scope_can_close(&self, anchor: Option<u64>, scope: CloseScope, cx: &App) -> bool {
        !self.tab_close_plan(anchor, scope, cx).targets.is_empty()
    }
    fn append_home_tab(&mut self, cx: &mut Context<Self>) -> Result<u64,String> {
        // Home has no directory path or directory actor demand. During last-tab
        // replacement this may temporarily allocate one extra tab in this same
        // callback; the old tab is removed before the next frame or persistence.
        let index=self.ensure_recovery_home(cx)?;
        Ok(self.tabs[index].session.id)
    }
    pub(crate) fn create_home_tab(&mut self, cx: &mut Context<Self>) {
        if self.approved_chrome.batch_closing_tabs || self.session_closing.is_some() {
            return;
        }
        if self.tabs.len() >= fm_settings::TAB_LIMIT {
            self.operation_error(
                fm_settings::localization::tr("标签最多32个；请关闭不用的标签").into(),
                cx,
            );
            return;
        }
        self.stash_search_draft(cx);
        let index = match self.add_tab_content(PathBuf::new(), TabKind::Home, cx) {
            Ok(index) => index,
            Err(error) => {
                self.operation_error(error, cx);
                return;
            }
        };
        let session = self.tabs[index].session.id;
        self.activate_page_host(session, cx);
        self.persist_workspace(cx);
        crate::record(
            serde_json::json!({"event":"tab_created","session":session,"kind":"Home","tabs":self.tabs.len()}),
        );
        cx.notify();
    }
    pub(crate) fn duplicate_navigation_tab(&mut self, session: u64, cx: &mut Context<Self>) {
        if self.approved_chrome.batch_closing_tabs || self.tabs.len() >= fm_settings::TAB_LIMIT {
            return;
        }
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.session.id == session && tab.kind == TabKind::Directory)
        else {
            return;
        };
        let tab=&self.tabs[index];
        let ready=policy::duplicate_root_ready(tab.root_file.as_ref(),&tab.session.directory,
            &tab.session.state,tab.directory_projection_current(),tab.view.as_ref().and_then(|view|view.root_file.as_ref()));
        if !ready {
            self.operation_error(fm_settings::localization::tr("目录身份尚未就绪，未复制标签；请等待加载完成后重试").into(),cx);
            return;
        }
        let Some(mut saved) = self.saved_tab(index) else {
            return;
        };
        saved.pinned = false;
        let _ = self.begin_tab_admission(session,saved,cx);
    }
    pub(crate) fn request_tab_close(&mut self, session: u64, cx: &mut Context<Self>) {
        if self.session_closing.is_some() {
            return;
        }
        let Some(index) = self.tabs.iter().position(|tab| tab.session.id == session) else {
            return;
        };
        if self.top_tab_is_pinned(session, cx) {
            self.operation_error(fm_settings::localization::tr("请先取消固定此标签页").into(), cx);
            return;
        }
        if let Some(pending)=&mut self.tabs[index].pending_tab_admission {
            pending.cancel_requested=true;self.poll_tab_admissions(cx);return;
        }
        if !crate::workspace_host::can_close_panes(self,index,cx) {
            self.operation_error(fm_settings::localization::tr("请完成分栏中的编辑或等待操作结束后关闭").into(),cx);
            return;
        }
        if !self.tab_scope_can_close(Some(session), CloseScope::One, cx) {
            return;
        }
        if let Some((pending, _)) = self.pending_tab_close {
            if pending == session {
                return;
            }
            let tab = &self.tabs[index];
            // A standalone Home or Settings page has no directory view to save.
            let independent = matches!(tab.kind, TabKind::Home | TabKind::Settings)
                && tab.panes.model.geometry.layout == crate::workspace_host::pane_geometry::Layout::Single;
            if !independent {
                self.operation_error(
                    fm_settings::localization::tr("已有标签正在保存后关闭，请稍候").into(),
                    cx,
                );
                return;
            }
        }
        self.prepare_navigation_only_close_at(index,cx);
        self.persist_workspace(cx);
        // Never switch the active tab to save/close a background target.
        if self.tabs[index].kind == TabKind::Directory
            && self.failed_tab_close != Some(session)
            && !self.tab_close_ready(index, cx)
        {
            self.pending_tab_close = Some((session, Instant::now() + Duration::from_secs(4)));
            self.tabs[index].memory_notice =
                fm_settings::localization::tr("正在保存该标签的最新视图，确认后关闭").into();
            crate::record(
                serde_json::json!({"event":"session_tab_close_waiting","session":session}),
            );
            self.memory_tick(cx);
            cx.notify();
            return;
        }
        self.commit_tab_close(session, cx);
    }
    pub(crate) fn commit_tab_close(&mut self, session: u64, cx: &mut Context<Self>) {
        if self.skip_inactive_tab_close(session, cx) || self.top_tab_is_pinned(session, cx) {
            return;
        }
        let Some(index) = self.tabs.iter().position(|tab| tab.session.id == session) else {
            return;
        };
        if !crate::workspace_host::can_close_panes(self,index,cx) {
            self.operation_error(fm_settings::localization::tr("请完成分栏中的编辑或等待操作结束后关闭").into(),cx);
            return;
        }
        let plan = self.tab_close_plan(Some(session), CloseScope::One, cx);
        if plan.targets.is_empty() {
            return;
        }
        let active = self.tabs[self.active].session.id;
        if plan.needs_home {
            if let Err(e)=self.append_home_tab(cx){self.operation_error(e,cx);return;}
        }
        // Resolve again after any Home insertion; the caller's old index is not
        // an admission token and is never retained across an asynchronous save.
        let Some(index) = self.tabs.iter().position(|tab| tab.session.id == session) else {
            return;
        };
        let ids = self
            .tabs
            .iter()
            .map(|tab| tab.session.id)
            .collect::<Vec<_>>();
        let preferred_index = self.policy_after_close(index, cx);
        let preferred = ids
            .iter()
            .copied()
            .filter(|id| *id != session)
            .nth(preferred_index);
        let Some(next) = policy::active_after_remove(&ids, active, session, preferred) else {
            return;
        };
        if active == session {
            self.before_page_activation(cx);
        }
        self.remember_closed_tab(index, cx);
        let mut tab = self.tabs.remove(index);
        crate::workspace_host::release_inspector(&mut tab,cx);
        if tab.kind == TabKind::Recycle {
            self.operations.update(cx, |hub, cx| {
                hub.recycle.close(session);
                hub.runtime.wake_handle().notify();
                cx.notify();
            });
        }
        if let Some(media) = tab.media.take() {
            media.update(cx, |media, cx| media.deactivate(cx));
        }
        tab.task.cancel();
        if matches!(tab.kind, TabKind::Directory | TabKind::Search) {
            let _ = self
                .directories
                .client
                .send(fm_application::DirectoryCommand::Close(session));
        }
        self.active = self
            .tabs
            .iter()
            .position(|tab| tab.session.id == next)
            .expect("close plan retains a live page");
        if self.pending_tab_close.is_some_and(|(id, _)| id == session) {
            self.pending_tab_close = None;
        }
        if self.failed_tab_close == Some(session) {
            self.failed_tab_close = None;
        }
        self.accessibility_epoch += 1;
        if active == session {
            self.resume_tab(self.active, cx);
            self.update_path(cx);
            self.after_page_activation(cx);
            self.restore_list_focus = self.tabs[self.active].kind == TabKind::Directory;
        }
        self.persist_workspace_after_tab_close(cx);
        crate::record(
            serde_json::json!({"event":"session_tab_closed","session":session,"active_session":next}),
        );
        crate::app_lifecycle::schedule_memory_release(cx);
        cx.notify();
    }
    /// Remove a single-pane unpinned tab whose content has already been moved into a split pane
    /// or pane folder-tab strip. Unlike closing a tab, moving does not record it in recently closed tabs.
    pub(crate) fn remove_moved_tab(&mut self, session: u64, cx: &mut Context<Self>) -> bool {
        if self.session_closing.is_some() || self.approved_chrome.batch_closing_tabs {
            return false;
        }
        let Some(index) = self.tabs.iter().position(|tab| tab.session.id == session) else {
            return false;
        };
        if index == self.active
            || self.tabs.len() <= 1
            || self.top_tab_is_pinned(session, cx)
            || !self.tabs[index].panes.model.peers.is_empty()
            || !crate::workspace_host::can_close_panes(self, index, cx)
        {
            return false;
        }
        let active = self.tabs[self.active].session.id;
        let mut tab = self.tabs.remove(index);
        crate::workspace_host::release_inspector(&mut tab, cx);
        if let Some(mut old) = tab.search_page.take() {
            old.editor.update(cx, |page, cx| page.set_active(false, cx));
            old.detach_owner();
        }
        if tab.kind == TabKind::Recycle {
            self.operations.update(cx, |hub, cx| {
                hub.recycle.close(session);
                hub.runtime.wake_handle().notify();
                cx.notify();
            });
        }
        if let Some(media) = tab.media.take() {
            media.update(cx, |media, cx| media.deactivate(cx));
        }
        tab.task.cancel();
        if matches!(tab.kind, TabKind::Directory | TabKind::Search) {
            let _ = self
                .directories
                .client
                .send(fm_application::DirectoryCommand::Close(session));
        }
        self.active = self
            .tabs
            .iter()
            .position(|tab| tab.session.id == active)
            .unwrap_or(0);
        if self.pending_tab_close.is_some_and(|(id, _)| id == session) {
            self.pending_tab_close = None;
        }
        if self.failed_tab_close == Some(session) {
            self.failed_tab_close = None;
        }
        if self.settings_return_session == Some(session) {
            self.settings_return_session = self
                .tabs
                .iter()
                .find(|t| t.kind == TabKind::Directory)
                .map(|t| t.session.id);
        }
        self.accessibility_epoch += 1;
        self.persist_workspace(cx);
        crate::record(serde_json::json!({
            "event": "session_tab_moved_to_pane",
            "session": session,
            "active_session": active
        }));
        crate::app_lifecycle::schedule_memory_release(cx);
        cx.notify();
        true
    }
    pub(crate) fn close_tab_scope(
        &mut self,
        anchor: Option<u64>,
        scope: CloseScope,
        cx: &mut Context<Self>,
    ) {
        let plan = self.tab_close_plan(anchor, scope, cx);
        self.close_captured_tabs(anchor, plan, cx);
    }
    pub(crate) fn close_captured_tabs(
        &mut self,
        anchor: Option<u64>,
        plan: ClosePlan,
        cx: &mut Context<Self>,
    ) {
        if self.approved_chrome.batch_closing_tabs
            || self.pending_tab_close.is_some()
            || self.session_closing.is_some()
        {
            return;
        }
        if anchor.is_some_and(|id| !self.tabs.iter().any(|tab| tab.session.id == id)) {
            return;
        }
        if plan.targets.is_empty() {
            return;
        }
        // Last-directory replacement creates Home only at commit, keeping even
        // a full eight-tab batch within its visible limit while saves are pending.
        let home = plan.retained_home;
        let active = self.tabs[self.active].session.id;
        if plan.scope != CloseScope::Inactive && plan.targets.contains(&active) {
            if let Some(keeper) = anchor.filter(|id| !plan.targets.contains(id)).or(home) {
                self.activate_page_host(keeper, cx);
            }
        }
        self.approved_chrome.batch_closing_tabs = true;
        let inactive_only = plan.scope == CloseScope::Inactive;
        cx.spawn(async move |host, cx| {
            let mut ui_slice=Instant::now();
            'batch: for target in plan.targets {
                let Some(started) = host.update(cx, |s, cx| {
                    if !s.tabs.iter().any(|tab| tab.session.id == target)
                        || s.top_tab_is_pinned(target, cx)
                        || (inactive_only && !s.can_cleanup_top_tab(target, cx))
                    {
                        return Some(false);
                    }
                    if s.session_closing.is_some()
                        || s.pending_tab_close.is_some()
                        || s.failed_tab_close == Some(target)
                    {
                        return None;
                    }
                    s.approved_chrome.inactive_tab_close_target = inactive_only.then_some(target);
                    s.request_tab_close(target, cx);
                    Some(true)
                }).ok().flatten() else {
                    break;
                };
                if !started {
                    continue;
                }
                let deadline = Instant::now() + Duration::from_secs(6);
                loop {
                    let progress = host
                        .update(cx, |s, cx| {
                            if s.skip_inactive_tab_close(target, cx) {
                                return BatchProgress::Advance;
                            }
                            let live = s.tabs.iter().map(|tab| tab.session.id).collect::<Vec<_>>();
                            policy::batch_progress(
                                target,
                                &live,
                                s.pending_tab_close.map(|(id, _)| id),
                                s.failed_tab_close,
                                Instant::now() >= deadline,
                            )
                        })
                        .unwrap_or(BatchProgress::Abort);
                    match progress {
                        BatchProgress::Advance => break,
                        BatchProgress::Abort => break 'batch,
                        BatchProgress::Wait => {}
                    }
                    Timer::after(Duration::from_millis(50)).await;
                }
                // Keep all per-tab save/identity checks. Yield between commits when a GUI slice is used up.
                if ui_slice.elapsed()>=Duration::from_millis(8){Timer::after(Duration::from_millis(1)).await;ui_slice=Instant::now();}
            }
            let _ = host.update(cx, |s, cx| {
                s.abandon_inactive_tab_close_wait(cx);
                s.approved_chrome.batch_closing_tabs = false;
                s.approved_chrome.inactive_tab_close_target = None;
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn render_tab_close(
        &self,
        session: u64,
        node: u64,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let run: semantic::Command = std::rc::Rc::new(move |s, cx| s.close_named_tab(session, cx));
        semantic::element(
            crate::chrome_ui::tab_close_face(&t)
                .id(("tab-close", session))
                .cursor_pointer()
                .hover(|d| d.bg(ui_style::command_hover_surface(&t, false)))
                // The close hit target cannot start a tab drag or select its parent.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| cx.stop_propagation()),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|_, _, _, cx| cx.stop_propagation()),
                )
                .on_click(cx.listener(move |s, event: &ClickEvent, _, cx| {
                    if event.standard_click() && !event.is_keyboard() {
                        s.close_named_tab(session, cx);
                    }
                    cx.stop_propagation();
                })),
            node,
            1,
            fm_platform_windows::accessibility::Role::Button,
            CommandId::CloseTab.spec().label,
            Some(semantic::Route::Button {
                key: "close-tab",
                run,
            }),
            None,
            frame,
        )
        .into_any_element()
    }
}
