//! Tab menu owns only captured tab identities and ordinary window commands.
use super::*;
use crate::tab_interaction::policy::CloseScope;

impl Browser {
    pub(crate) fn tab_context(
        &mut self,
        session: Option<u64>,
        anchor: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut menu = Menu::default();
        let idle = !self.approved_chrome.batch_closing_tabs
            && self.pending_tab_close.is_none()
            && self.session_closing.is_none();
        if let Some(session) = session {
            let Some(index) = self.tabs.iter().position(|tab| tab.session.id == session) else {
                return;
            };
            let duplicate =
                self.tabs[index].kind == TabKind::Directory && self.saved_tab(index).is_some();
            menu.add(
                56610,
                fm_settings::localization::tr("关闭标签页"),
                Glyph::Close.into(),
                idle && self.tab_scope_can_close(Some(session), CloseScope::One),
                move |s, cx| s.close_named_tab(session, cx),
            );
            menu.shortcut("Ctrl+W");
            for (id, label, icon, scope) in [
                (56680, "关闭左侧标签页", Glyph::Back, CloseScope::Left),
                (
                    56616,
                    "关闭右侧标签页",
                    Glyph::ChevronRight,
                    CloseScope::Right,
                ),
                (56615, "关闭其他标签页", Glyph::Close, CloseScope::Others),
            ] {
                let captured = self.tab_close_plan(Some(session), scope);
                menu.add(
                    id,
                    fm_settings::localization::tr(label),
                    icon.into(),
                    idle && !captured.targets.is_empty(),
                    move |s, cx| s.close_captured_tabs(Some(session), captured.clone(), cx),
                );
            }
            let captured = self.tab_close_plan(None, CloseScope::All);
            menu.add(
                56681,
                fm_settings::localization::tr("关闭全部标签页"),
                Glyph::Close.into(),
                idle && !captured.targets.is_empty(),
                move |s, cx| s.close_captured_tabs(None, captured.clone(), cx),
            );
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
                idle && !self.closed_tabs.is_empty(),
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
            menu.shortcut("Ctrl+T");
            let captured = self.tab_close_plan(None, CloseScope::All);
            menu.add(
                56681,
                fm_settings::localization::tr("关闭全部标签页"),
                Glyph::Close.into(),
                idle && !captured.targets.is_empty(),
                move |s, cx| s.close_captured_tabs(None, captured.clone(), cx),
            );
            menu.add(
                56614,
                fm_settings::localization::tr("重新打开关闭的标签页"),
                Glyph::Undo.into(),
                idle && !self.closed_tabs.is_empty(),
                |s, cx| s.reopen_closed_tab(cx),
            );
            menu.shortcut("Ctrl+Shift+T");
            menu.separator();
            // Defer to the originating window after the menu callback releases
            // its current borrow; do not accidentally operate another active window.
            let handle = w.window_handle();
            menu.add(
                56682,
                crate::ui_catalog::CommandId::Maximize.spec().label,
                Glyph::Maximize.into(),
                true,
                move |_, cx| {
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, _| window.zoom_window());
                    });
                },
            );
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
        }
        menu.open(self, anchor, w, cx);
    }
}
