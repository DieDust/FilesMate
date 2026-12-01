//! Shared file actions for Home's recent items and the visit history.
use crate::{Browser, CommandOrigin, SystemCommand, SystemRequest, SYSTEM_COMMAND_SCHEMA,
    chrome_context::Menu, next, semantic, ui_catalog::Glyph, ui_style};
use fm_platform_windows::accessibility::Role;
use fm_settings::{localization::tr, workspace_policy::home::RecentUsed};
use gpui::{prelude::*, *};
use std::rc::Rc;

#[derive(Clone, Copy)]
enum FileAction { Copy, Reveal }

impl FileAction {
    fn label(self) -> &'static str {
        tr(match self {
            Self::Copy => "复制文件",
            Self::Reveal => "在文件夹中定位",
        })
    }

    fn glyph(self) -> Glyph {
        match self {
            Self::Copy => Glyph::Copy,
            Self::Reveal => Glyph::Folder,
        }
    }
}

impl Browser {
    fn recent_file_current(&self, session: u64, recent: &RecentUsed, cx: &App) -> bool {
        self.tabs.get(self.active).is_some_and(|tab| tab.session.id == session)
            && self.preferences.read(cx).prefs.workspace.home.recent_used.contains(recent)
    }

    fn run_recent_file_action(&mut self, session: u64, recent: RecentUsed, action: FileAction,
        cx: &mut Context<Self>) {
        if !self.recent_file_current(session, &recent, cx) {
            return;
        }
        match action {
            FileAction::Reveal => {
                let request = SystemRequest {
                    schema: SYSTEM_COMMAND_SCHEMA, id: next(), origin: CommandOrigin::Sidebar,
                    session, command: SystemCommand::Reveal, files: vec![recent.file],
                };
                self.operations.update(cx, |hub, cx| hub.system(request, self.native_handle, cx));
            }
            FileAction::Copy => {
                let file = recent.file.clone();
                let valid = cx.background_executor().spawn(async move {
                    fm_platform_windows::locate(&file.path).is_ok_and(|current| current.id == file.id)
                });
                cx.spawn(async move |host, cx| {
                    let valid = valid.await;
                    let _ = host.update(cx, |host, cx| {
                        if !host.recent_file_current(session, &recent, cx) { return; }
                        if valid {
                            host.write_captured_clipboard(vec![recent.file], false, cx);
                        } else {
                            host.operation_error(tr("文件已移动或不可访问").into(), cx);
                        }
                    });
                }).detach();
            }
        }
    }

    pub(crate) fn recent_file_menu(&mut self, recent: RecentUsed, anchor: Point<Pixels>,
        window: &mut Window, cx: &mut Context<Self>) {
        let session = self.tabs[self.active].session.id;
        let mut menu = Menu::default();
        for (id, action) in [(992_902, FileAction::Reveal), (992_901, FileAction::Copy)] {
            let recent = recent.clone();
            menu.add(id, action.label(), action.glyph().into(), true,
                move |host, cx| host.run_recent_file_action(session, recent.clone(), action, cx));
        }
        menu.open(self, anchor, window, cx);
    }

    pub(crate) fn with_recent_file_actions(&self, row: Stateful<Div>, row_id: u64, first_id: u64,
        available_height: f32, recent: RecentUsed, window: &Window, frame: &semantic::Frame,
        cx: &mut Context<Self>) -> Stateful<Div> {
        use crate::search_ui::{quick_enter, row_action_capsule, row_action_feedback};
        let theme = self.theme.read(cx).clone();
        let session = self.tabs[self.active].session.id;
        let hover_key = (session, row_id);
        let metrics = ui_style::Metrics::new(&theme);
        let edge = metrics.control_height.min(available_height);
        let gap = metrics.gap.max(4.) * 0.5;
        let row_focus = self.semantic_focus(row_id, cx);
        let copy_focus = self.semantic_focus(first_id, cx);
        let reveal_focus = self.semantic_focus(first_id + 1, cx);
        let visible = !self.approved_chrome.has_popup() && (
            self.recent_actions_hover == Some(hover_key)
                || row_focus.is_focused(window) || copy_focus.is_focused(window) || reveal_focus.is_focused(window)
        );
        let mut slot = div().flex_none().w(px(edge * 2. + gap)).h(px(edge));
        if visible {
            let mut buttons = row_action_capsule(&theme, gap);
            for (node, action, focus) in [
                (first_id + 1, FileAction::Reveal, reveal_focus),
                (first_id, FileAction::Copy, copy_focus),
            ] {
                let record = recent.clone();
                let run: semantic::Command = Rc::new(move |host, cx|
                    host.run_recent_file_action(session, record.clone(), action, cx));
                let mouse = run.clone();
                let keyboard = run.clone();
                let key_focus = focus.clone();
                let click_focus = focus.clone();
                let label = action.label();
                let hint = theme.clone();
                let button = div().id(("recent-file-action", node)).size(px(edge))
                    .flex_none().flex().items_center().justify_center().cursor_pointer()
                    .rounded(px(metrics.control_radius))
                    .child(ui_style::glyph(action.glyph(), metrics.command_icon_size, theme.text))
                    .track_focus(&focus).tab_stop(true)
                    .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {text: label.into(), theme: hint.clone()}).into())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |host, event: &ClickEvent, window, cx| {
                        if !event.is_keyboard() {
                            window.focus(&click_focus);
                            mouse(host, cx);
                        }
                        cx.stop_propagation();
                    }))
                    .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                        if key_focus.is_focused(window) && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            if !event.is_held { keyboard(host, cx); }
                            cx.stop_propagation();
                        }
                    }));
                buttons = buttons.child(semantic::element(row_action_feedback(button, &theme),
                    node, 1, Role::Button, label,
                    Some(semantic::Route::Button {key: "recent-file-action", run}), Some(focus), frame));
            }
            slot = slot.child(quick_enter(("recent-actions", first_id), buttons, &theme, 2.));
        }
        row.on_hover(cx.listener(move |host, hovering: &bool, _, cx| {
                if *hovering {
                    if host.recent_actions_hover == Some(hover_key) { return; }
                    host.recent_actions_hover = Some(hover_key);
                } else if host.recent_actions_hover == Some(hover_key) {
                    host.recent_actions_hover = None;
                } else { return; }
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |host, event: &MouseDownEvent, window, cx| {
                host.recent_file_menu(recent.clone(), event.position, window, cx);
                cx.stop_propagation();
            }))
            .child(slot)
    }
}
