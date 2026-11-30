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
    pub(crate) fn tab_close_plan(&self, anchor: Option<u64>, scope: CloseScope) -> ClosePlan {
        let tabs = self
            .tabs
            .iter()
            .map(|tab| policy::Tab {
                session: tab.session.id,
                navigable: matches!(tab.kind, TabKind::Directory | TabKind::Home),
                home: tab.kind == TabKind::Home,
            })
            .collect::<Vec<_>>();
        policy::close_plan(&tabs, anchor, scope)
    }
    pub(crate) fn tab_scope_can_close(&self, anchor: Option<u64>, scope: CloseScope) -> bool {
        !self.tab_close_plan(anchor, scope).targets.is_empty()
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
        let Some(saved) = self.saved_tab(index) else {
            return;
        };
        self.begin_tab_admission(session,saved,cx);
    }
    pub(crate) fn request_tab_close(&mut self, session: u64, cx: &mut Context<Self>) {
        if self.session_closing.is_some() {
            return;
        }
        let Some(index) = self.tabs.iter().position(|tab| tab.session.id == session) else {
            return;
        };
        if let Some(pending)=&mut self.tabs[index].pending_tab_admission {
            pending.cancel_requested=true;self.poll_tab_admissions(cx);return;
        }
        if !crate::workspace_host::can_close_panes(self,index,cx) {
            self.operation_error(fm_settings::localization::tr("请完成分栏中的编辑或等待操作结束后关闭").into(),cx);
            return;
        }
        if !self.tab_scope_can_close(Some(session), CloseScope::One) {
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
        let Some(index) = self.tabs.iter().position(|tab| tab.session.id == session) else {
            return;
        };
        if !crate::workspace_host::can_close_panes(self,index,cx) {
            self.operation_error(fm_settings::localization::tr("请完成分栏中的编辑或等待操作结束后关闭").into(),cx);
            return;
        }
        let plan = self.tab_close_plan(Some(session), CloseScope::One);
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
        self.persist_workspace(cx);
        crate::record(
            serde_json::json!({"event":"session_tab_closed","session":session,"active_session":next}),
        );
        cx.notify();
    }
    pub(crate) fn close_tab_scope(
        &mut self,
        anchor: Option<u64>,
        scope: CloseScope,
        cx: &mut Context<Self>,
    ) {
        let plan = self.tab_close_plan(anchor, scope);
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
        if plan.targets.contains(&active) {
            if let Some(keeper) = anchor.filter(|id| !plan.targets.contains(id)).or(home) {
                self.activate_page_host(keeper, cx);
            }
        }
        self.approved_chrome.batch_closing_tabs = true;
        cx.spawn(async move |host, cx| {
            let mut ui_slice=Instant::now();
            'batch: for target in plan.targets {
                let started = host
                    .update(cx, |s, cx| {
                        if s.session_closing.is_some()
                            || s.pending_tab_close.is_some()
                            || s.failed_tab_close == Some(target)
                        {
                            return false;
                        }
                        if s.tabs.iter().any(|tab| tab.session.id == target) {
                            s.request_tab_close(target, cx);
                        }
                        true
                    })
                    .unwrap_or(false);
                if !started {
                    break;
                }
                let deadline = Instant::now() + Duration::from_secs(6);
                loop {
                    let progress = host
                        .update(cx, |s, _| {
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
                s.approved_chrome.batch_closing_tabs = false;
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
