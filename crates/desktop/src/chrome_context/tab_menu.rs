//! Tab menu owns only captured tab identities and ordinary window commands.
use super::*;
use crate::tab_interaction::policy::CloseScope;

impl Browser {
    fn add_inactive_tab_cleanup(&self, menu: &mut Menu, idle: bool, cx: &App) {
        if self.top_tabs_enabled(cx) {
            menu.add(
                56685,
                fm_settings::localization::tr("关闭所有非活动标签页"),
                Glyph::CloseOtherTabs.into(),
                idle && self.tab_scope_can_close(None, CloseScope::Inactive, cx),
                |s, cx| s.close_tab_scope(None, CloseScope::Inactive, cx),
            );
        }
    }

    pub(crate) fn tab_context(
        &mut self,
        session: Option<u64>,
        anchor: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tab_context_for_target(session.map(workspace_host::TabNameTarget::single), anchor, w, cx);
    }

    pub(crate) fn tab_context_for_target(
        &mut self, target: Option<workspace_host::TabNameTarget>, anchor: Point<Pixels>,
        w: &mut Window, cx: &mut Context<Self>,
    ) {
        let mut menu = Menu::default();
        let idle = !self.approved_chrome.batch_closing_tabs
            && self.pending_tab_close.is_none()
            && self.session_closing.is_none();
        if let Some(target) = target {
            let session = target.group;
            let Some(index) = self.tabs.iter().position(|tab| tab.session.id == session) else {
                return;
            };
            let duplicate =
                self.tabs[index].kind == TabKind::Directory && self.saved_tab(index).is_some();
            let names = target.names(self, cx);
            let has_custom_title = names.as_ref().is_some_and(|(_, custom)| custom.is_some());
            menu.add(
                56686,
                fm_settings::localization::tr("workspace.pane_tab.rename"),
                Glyph::Rename.into(),
                idle && names.is_some() && self.tabs[index].pending_tab_admission.is_none(),
                move |s, cx| s.begin_top_tab_rename(target, cx),
            );
            if has_custom_title {
                menu.add(
                    56687,
                    crate::transfer_ui::l10n("恢复默认名称", "恢復預設名稱", "Reset Tab Name", "タブ名をリセット"),
                    Glyph::Refresh.into(),
                    idle,
                    move |s, cx| target.set(s, None, cx),
                );
            }
            if self.top_tabs_enabled(cx) {
                let pinned = self.top_tab_is_pinned(session, cx);
                menu.add(
                    56684,
                    fm_settings::localization::tr(if pinned { "取消固定标签页" } else { "固定标签页" }),
                    if pinned { Glyph::Unpin } else { Glyph::Pin }.into(),
                    idle && self.tabs[index].pending_tab_admission.is_none(),
                    move |s, cx| s.set_top_tab_pinned(session, !pinned, cx),
                );
            }
            menu.separator();
            menu.add(
                56610,
                fm_settings::localization::tr("关闭标签页"),
                Glyph::Close.into(),
                idle && self.tab_scope_can_close(Some(session), CloseScope::One, cx),
                move |s, cx| s.close_named_tab(session, cx),
            );
            if let Some(keys) = crate::shortcuts::current_label(crate::shortcuts::Command::CloseTab, cx) {
                menu.shortcut(&keys);
            }
            for (id, label, icon, scope) in [
                (56680, "关闭左侧标签页", Glyph::CloseTabsLeft, CloseScope::Left),
                (
                    56616,
                    "关闭右侧标签页",
                    Glyph::CloseTabsRight,
                    CloseScope::Right,
                ),
                (56615, "关闭其他标签页", Glyph::CloseOtherTabs, CloseScope::Others),
            ] {
                let captured = self.tab_close_plan(Some(session), scope, cx);
                menu.add(
                    id,
                    fm_settings::localization::tr(label),
                    icon.into(),
                    idle && !captured.targets.is_empty(),
                    move |s, cx| s.close_captured_tabs(Some(session), captured.clone(), cx),
                );
            }
            let captured = self.tab_close_plan(None, CloseScope::All, cx);
            menu.add(
                56681,
                fm_settings::localization::tr("关闭全部标签页"),
                Glyph::CloseAllTabs.into(),
                idle && !captured.targets.is_empty(),
                move |s, cx| s.close_captured_tabs(None, captured.clone(), cx),
            );
            self.add_inactive_tab_cleanup(&mut menu, idle, cx);
            menu.separator();
            menu.add(
                56611,
                fm_settings::localization::tr("复制标签页"),
                Glyph::Copy.into(),
                idle && duplicate && self.tabs.len() < fm_settings::TAB_LIMIT,
                move |s, cx| s.duplicate_navigation_tab(session, cx),
            );
            menu.add(
                56614,
                fm_settings::localization::tr("重新打开关闭的标签页"),
                Glyph::Undo.into(),
                idle && self.can_reopen_closed_tab(),
                |s, cx| s.reopen_closed_tab(cx),
            );
            menu.shortcut("Ctrl+Shift+T");
            menu.separator();
            menu.add(
                56612,
                fm_settings::localization::tr("移至新窗口"),
                Icon::NewWindow,
                idle && workspace_host::can_move_tab_to_new_window(self, session),
                move |s, cx| workspace_host::move_tab_to_new_window(s, session, cx),
            );
        } else {
            menu.add(
                56613,
                fm_settings::localization::tr("新建标签页"),
                Glyph::Add.into(),
                idle && self.tabs.len() < fm_settings::TAB_LIMIT,
                |s, cx| s.create_home_tab(cx),
            );
            if let Some(keys) = crate::shortcuts::current_label(crate::shortcuts::Command::NewTab, cx) {
                menu.shortcut(&keys);
            }
            menu.add(
                56614,
                fm_settings::localization::tr("重新打开关闭的标签页"),
                Glyph::Undo.into(),
                idle && self.can_reopen_closed_tab(),
                |s, cx| s.reopen_closed_tab(cx),
            );
            menu.shortcut("Ctrl+Shift+T");
            menu.separator();
            let captured = self.tab_close_plan(None, CloseScope::All, cx);
            menu.add(
                56681,
                fm_settings::localization::tr("关闭全部标签页"),
                Glyph::CloseAllTabs.into(),
                idle && !captured.targets.is_empty(),
                move |s, cx| s.close_captured_tabs(None, captured.clone(), cx),
            );
            self.add_inactive_tab_cleanup(&mut menu, idle, cx);
            menu.separator();
            // Window commands always target the same window that opened this menu.
            let handle = w.window_handle();
            menu.add(
                56683,
                crate::ui_catalog::CommandId::Minimize.spec().label,
                Glyph::Minimize.into(),
                true,
                move |_, cx| {
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, _| window.minimize_window());
                    });
                },
            );
            let (label, icon) = if w.is_maximized() {
                ("还原窗口", Glyph::RestoreWindow)
            } else {
                ("最大化窗口", Glyph::Maximize)
            };
            let handle = w.window_handle();
            menu.add(
                56682,
                fm_settings::localization::tr(label),
                icon.into(),
                true,
                move |_, cx| {
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, _| window.zoom_window());
                    });
                },
            );
        }
        menu.open(self, anchor, w, cx);
    }
}
