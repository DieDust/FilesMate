//! Modal dialogs for the active browser window.
use crate::{Browser, semantic, ui_catalog::Glyph, ui_elided_label, ui_style};
use fm_contracts::ThemeSnapshot;
use fm_platform_windows::accessibility::Role;
use gpui::{prelude::*, *};

pub(crate) const PRIORITY: usize = 140;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Action {
    pub key: &'static str,
    pub node: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    Conflict(u64, usize),
    Recycle(u64),
    Empty(crate::host_recycle_page::empty_entry::Pending),
    Elevation(u64),
    Bookmark,
}

pub(crate) const SKIP: Action = Action {
    key: "conflict-skip",
    node: 50,
};
pub(crate) const KEEP: Action = Action {
    key: "conflict-keep",
    node: 51,
};
pub(crate) const REPLACE: Action = Action {
    key: "conflict-replace",
    node: 52,
};
pub(crate) const CANCEL_CONFLICT: Action = Action {
    key: "conflict-cancel",
    node: 53,
};
pub(crate) const INSPECT_CANDIDATE: &str = "conflict-inspect-candidate";
pub(crate) const RETURN_CURRENT: Action = Action {
    key: "conflict-return-current",
    node: 69740,
};
pub(crate) const APPLY_REMAINING: Action = Action {
    key: "conflict-apply-remaining",
    node: 69741,
};
pub(crate) const CANCEL_RECYCLE: Action = Action {
    key: "operation-cancel-recycle",
    node: 53477,
};
pub(crate) const RECYCLE: Action = Action {
    key: "operation-confirm-recycle",
    node: 53476,
};
pub(crate) const CANCEL_EMPTY: Action = Action {
    key: "operation-cancel-empty",
    node: 56531,
};
pub(crate) const EMPTY: Action = Action {
    key: "operation-confirm-empty",
    node: 56532,
};
pub(crate) const CANCEL_ELEVATION: Action = Action {
    key: "operation-cancel-elevation",
    node: 56540,
};
pub(crate) const CONFIRM_ELEVATION: Action = Action {
    key: "operation-confirm-elevation",
    node: 56541,
};
pub(crate) const BROWSE_BOOKMARK: Action = Action {
    key: "bookmark-editor-browse",
    node: 74242,
};
pub(crate) const SAVE_BOOKMARK: Action = Action {
    key: "bookmark-editor-save",
    node: 74243,
};
pub(crate) const CANCEL_BOOKMARK: Action = Action {
    key: "bookmark-editor-cancel",
    node: 74244,
};

impl Decision {
    fn actions(self, host: &Browser, cx: &App) -> &'static [Action] {
        match self {
            Self::Conflict(_, item) if !host.conflict_card.viewing_current(item) => {
                &[CANCEL_CONFLICT, RETURN_CURRENT]
            }
            Self::Conflict(operation, item) if host.conflict_card.can_apply_remaining(operation, item) => {
                &[CANCEL_CONFLICT, SKIP, KEEP, REPLACE, APPLY_REMAINING]
            }
            Self::Conflict(..) => &[CANCEL_CONFLICT, SKIP, KEEP, REPLACE],
            Self::Recycle(_) if host.operations.read(cx).settings_delete_available() => {
                &[CANCEL_RECYCLE, RECYCLE]
            }
            Self::Recycle(_) => &[CANCEL_RECYCLE],
            Self::Empty(pending)
                if crate::host_recycle_page::empty_entry::confirmation_available(
                    host, pending, cx,
                ) =>
            {
                &[CANCEL_EMPTY, EMPTY]
            }
            Self::Empty(_) => &[CANCEL_EMPTY],
            Self::Elevation(_) => &[CANCEL_ELEVATION, CONFIRM_ELEVATION],
            Self::Bookmark if host.bookmark_editor.as_ref().is_some_and(|edit| edit.can_submit(host, cx)) => {
                &[BROWSE_BOOKMARK, CANCEL_BOOKMARK, SAVE_BOOKMARK]
            }
            Self::Bookmark => &[CANCEL_BOOKMARK],
        }
    }

    fn dismiss(self, host: &mut Browser, cx: &mut Context<Browser>) {
        match self {
            Self::Conflict(operation, item) => {
                host.decide_conflict_card(operation, item, fm_contracts::ConflictChoice::Cancel, cx)
            }
            Self::Recycle(operation) => host.cancel_recycle_decision(operation, cx),
            Self::Empty(pending) => {
                crate::host_recycle_page::empty_entry::decide(host, pending, false, cx)
            }
            Self::Elevation(operation) => host.cancel_elevation_retry(operation, cx),
            Self::Bookmark => host.close_bookmark_editor(cx),
        }
    }
}

impl Browser {
    fn window_decision(&self, cx: &App) -> Option<Decision> {
        if let Some(conflict) = &self.operations.read(cx).conflict {
            return Some(Decision::Conflict(conflict.operation, conflict.item));
        }
        if let Some(operation) = self
            .operations
            .read(cx)
            .operation_policy
            .pending_delete_operation()
        {
            return Some(Decision::Recycle(operation));
        }
        if let Some(pending) = &self.operations.read(cx).pending_elevation
            && pending.op.batch().is_none()
        {
            return Some(Decision::Elevation(pending.id));
        }
        crate::host_recycle_page::empty_entry::pending(self, cx).map(Decision::Empty)
            .or_else(|| self.bookmark_editor.as_ref().map(|_| Decision::Bookmark))
    }

    pub(crate) fn operation_decision_open(&self, cx: &App) -> bool {
        self.window_decision(cx).is_some()
    }

    pub(crate) fn dismiss_operation_decision(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(decision) = self.window_decision(cx) else {
            return false;
        };
        decision.dismiss(self, cx);
        true
    }

    pub(crate) fn permits_operation_decision_route(
        &self,
        route: &semantic::Route,
        cx: &App,
    ) -> bool {
        self.window_decision(cx).is_none_or(|decision| {
            matches!(route, semantic::Route::Button { key, .. }
                if (matches!(decision, Decision::Conflict(..)) && *key == INSPECT_CANDIDATE)
                    || decision.actions(self, cx).iter().any(|action| action.key == *key))
                || matches!((decision, route), (Decision::Bookmark, semantic::Route::InputEntity(field))
                    if self.bookmark_editor.as_ref().is_some_and(|edit| edit.fields().contains(&field)))
        })
    }

    pub(crate) fn operation_decision_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(decision) = self.window_decision(cx) else {
            return false;
        };
        match event.keystroke.key.as_str() {
            "escape" if !event.is_held => decision.dismiss(self, cx),
            key @ ("up" | "down")
                if matches!(decision, Decision::Conflict(..))
                    && !event.keystroke.modifiers.modified()
                    && !event.is_held =>
            {
                self.browse_conflict(key == "down", cx);
            }
            "tab" if !event.keystroke.modifiers.control && !event.keystroke.modifiers.alt => {
                let mut handles = Vec::new();
                if decision == Decision::Bookmark && let Some(edit) = &self.bookmark_editor {
                    handles.extend(edit.fields().map(|field| field.read(cx).focus.clone()));
                }
                for action in decision.actions(self, cx) {
                    handles.push(self.semantic_focus(action.node, cx));
                }
                let backward = event.keystroke.modifiers.shift;
                let next = match handles.iter().position(|handle| handle.is_focused(window)) {
                    Some(index) if backward => (index + handles.len() - 1) % handles.len(),
                    Some(index) => (index + 1) % handles.len(),
                    None if backward => handles.len() - 1,
                    None => 0,
                };
                window.focus(&handles[next]);
            }
            _ => {}
        }
        cx.stop_propagation();
        true
    }

    pub(crate) fn render_operation_decision(
        &mut self,
        window: &mut Window,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // An embedded Browser composes a pane inside the window owner's tree.
        // The shared request has exactly one overlay and one set of controls.
        if self
            .workspace
            .as_ref()
            .is_some_and(|binding| binding.embedded.is_some())
        {
            return None;
        }
        let current = self.window_decision(cx);
        if !matches!(current, Some(Decision::Conflict(..))) {
            self.conflict_card.clear();
        }
        let changed = self.operation_dialog != current;
        self.operation_dialog = current;
        if current.is_none() && let Some(focus) = self.bookmark_editor_return_focus.take() {
            window.focus(&focus);
        }
        let decision = current?;
        if changed {
            if decision == Decision::Bookmark && let Some(edit) = &self.bookmark_editor {
                self.bookmark_editor_return_focus.get_or_insert_with(|| {
                    window.focused(cx).unwrap_or_else(|| self.focus.clone())
                });
                window.focus(&edit.fields()[0].read(cx).focus);
            } else {
                let safe = decision.actions(self, cx)[0];
                window.focus(&self.semantic_focus(safe.node, cx));
            }
        }
        let panel = match decision {
            Decision::Conflict(..) => self.render_conflict_card(window, frame, cx),
            Decision::Recycle(id) => self.render_recycle_confirmation(id, window, frame, cx),
            Decision::Empty(pending) => {
                crate::host_recycle_page::empty_entry::render(self, pending, window, frame, cx)
            }
            Decision::Elevation(id) => self.render_elevation_confirmation(id, window, frame, cx),
            Decision::Bookmark => self.render_bookmark_editor(window, frame, cx),
        }?;
        let viewport = window.viewport_size();
        let backdrop = div()
            .id("file-operation-decision-overlay")
            .w(viewport.width)
            .h(viewport.height)
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x0000005c))
            .occlude()
            .child(panel);
        Some(
            deferred(
                anchored()
                    .position(point(px(0.), px(0.)))
                    .snap_to_window()
                    .child(backdrop),
            )
            .with_priority(PRIORITY)
            .into_any_element(),
        )
    }

    pub(crate) fn confirm_elevation_retry(&mut self, id: u64, cx: &mut Context<Self>) {
        let hwnd = self.native_handle;
        self.operations.update(cx, |hub, cx| hub.start_elevation_retry(id, hwnd, cx));
    }

    pub(crate) fn cancel_elevation_retry(&mut self, id: u64, cx: &mut Context<Self>) {
        self.operations.update(cx, |hub, cx| hub.cancel_elevation_retry(id, cx));
    }

    pub(crate) fn relaunch_as_administrator(&mut self, cx: &mut Context<Self>) {
        #[cfg(windows)]
        {
            if fm_platform_windows::elevation::is_elevated() {
                self.operation_notice(fm_settings::localization::tr("当前已经以管理员身份运行").into(), cx);
                return;
            }
            let current_dir = self
                .tabs
                .get(self.active)
                .filter(|t| t.kind == crate::TabKind::Directory)
                .map(|t| t.session.directory.clone());
            match fm_platform_windows::elevation::relaunch_as_admin(
                self.native_handle,
                current_dir.as_deref(),
            ) {
                Ok(()) => {
                    // User approved UAC: cleanly exit this non-elevated instance
                    // so the elevated child acquires the single-instance & settings lock.
                    crate::app_lifecycle::request_exit(cx);
                }
                Err(err) => {
                    self.operation_error(err, cx);
                }
            }
        }
    }

    fn render_elevation_confirmation(
        &self,
        id: u64,
        window: &Window,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pending = self
            .operations
            .read(cx)
            .pending_elevation
            .as_ref()
            .filter(|p| p.id == id)?
            .clone();
        let theme = self.theme.read(cx).clone();
        let dialog_w = width(window, 468.);
        let action_label = fm_settings::localization::tr(pending.op.action_label());
        let count = pending.op.item_count();
        let target_hint = pending.op.target_hint();
        let summary = fm_settings::localization::format("「{action_label}」操作（共 {count} 项）被系统权限拒绝访问。", &[("action_label", action_label.to_string()), ("count", count.to_string())]);
        let reason_short: String = crate::operation_feedback_model::display_file_errors(&pending.reason)
            .chars().take(160).collect();

        let header = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(heading(fm_settings::localization::tr("需要管理员权限才能继续"), Glyph::Info, &theme))
            .child(subtitle(summary, &theme));

        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                section(&theme, Some(0xD97706))
                    .child(section_title(fm_settings::localization::tr("受限目标"), if crate::ui_style::color_math::dark_surface(theme.canvas) { 0xFCD34D } else { 0xB45309 }, &theme))
                    .child(line("elevation-target-path", target_hint, &theme, ui_elided_label::Elide::Middle))
                    .when(!reason_short.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(theme.details_font_size - 0.5))
                                .text_color(rgb(theme.muted))
                                .whitespace_normal()
                                .child(reason_short),
                        )
                    }),
            )
            .child(
                div()
                    .text_size(px(theme.details_font_size))
                    .text_color(rgb(theme.muted))
                    .whitespace_normal()
                    .child(fm_settings::localization::tr("点击下方按钮后将弹出 Windows UAC 确认框，仅对本次文件操作临时提权，主窗口继续保持普通权限运行（不影响拖放与网络映射盘）。")),
            );

        let cancel_btn = button(
            self,
            CANCEL_ELEVATION,
            fm_settings::localization::tr("取消"),
            Tone::Neutral,
            true,
            move |host, cx| host.cancel_elevation_retry(id, cx),
            frame,
            cx,
        );
        let confirm_btn = button(
            self,
            CONFIRM_ELEVATION,
            fm_settings::localization::tr("以管理员权限重试"),
            Tone::Primary,
            true,
            move |host, cx| host.confirm_elevation_retry(id, cx),
            frame,
            cx,
        );
        let footer = actions().child(cancel_btn).child(confirm_btn);

        Some(panel(
            "operation-elevation-dialog",
            window,
            dialog_w,
            &theme,
            header,
            body,
            footer,
        ))
    }

    pub(crate) fn with_operation_decision(
        &mut self,
        root: Div,
        window: &mut Window,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(overlay) = self.render_operation_decision(window, frame, cx) else {
            return root;
        };
        let root = crate::host_tags::keyboard::isolate_file_actions(
            crate::conflict_card::isolate_navigation(root),
        );
        root.capture_action(cx.listener(|host, _: &crate::CancelTask, _, cx| {
            if host.dismiss_operation_decision(cx) {
                cx.stop_propagation();
            }
        }))
        .on_key_down(cx.listener(|host, event: &KeyDownEvent, window, cx| {
            host.operation_decision_key(event, window, cx);
        }))
        .child(overlay)
    }
}

pub(crate) use ui_style::button::Tone;

pub(crate) fn button_face(
    id: impl Into<ElementId>,
    text: &'static str,
    tone: Tone,
    enabled: bool,
    theme: &ThemeSnapshot,
) -> Stateful<Div> {
    let face = ui_style::button::Face::new(theme, tone, enabled);
    face.feedback(div()
        .id(id)
        .min_w(px(62.))
        .min_h(px(ui_style::Metrics::new(theme).control_height.max(32.)))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .px(px(11.))
        .py(px(3.))
        .rounded(px(ui_style::Metrics::new(theme).control_radius))
        .border_1()
        .border_color(rgb(face.border))
        .text_color(rgb(face.ink))
        .bg(ui_style::surface(theme, face.fill))
        .when(matches!(tone, Tone::Primary | Tone::Danger), |d| {
            d.font_weight(FontWeight::SEMIBOLD)
        })
        .child(text))
}

pub(crate) fn button(
    host: &Browser,
    action: Action,
    label: &'static str,
    tone: Tone,
    enabled: bool,
    run: impl Fn(&mut Browser, &mut Context<Browser>) + 'static,
    frame: &semantic::Frame,
    cx: &mut Context<Browser>,
) -> AnyElement {
    let face = button_face(action.key, label, tone, enabled, host.theme.read(cx));
    action_control(host, action, label, face, None, enabled, run, frame, cx)
}

pub(crate) fn checkbox(
    host: &Browser,
    action: Action,
    label: String,
    checked: bool,
    run: impl Fn(&mut Browser, &mut Context<Browser>) + 'static,
    frame: &semantic::Frame,
    cx: &mut Context<Browser>,
) -> AnyElement {
    let theme = host.theme.read(cx);
    let face = div()
        .id(action.key)
        .min_w_0()
        .min_h(px(26.))
        .flex()
        .items_center()
        .gap(px(7.))
        .cursor_pointer()
        .hover(|d| d.text_color(rgb(theme.accent)))
        .child(ui_style::checkbox(checked, theme))
        .child(label.clone());
    action_control(host, action, label, face, Some(checked), true, run, frame, cx)
}

fn action_control(
    host: &Browser,
    action: Action,
    label: impl Into<String>,
    face: Stateful<Div>,
    checked: Option<bool>,
    enabled: bool,
    run: impl Fn(&mut Browser, &mut Context<Browser>) + 'static,
    frame: &semantic::Frame,
    cx: &mut Context<Browser>,
) -> AnyElement {
    let focus = host.semantic_focus(action.node, cx);
    let pointer_focus = focus.clone();
    let key_focus = focus.clone();
    let run: semantic::Command = std::rc::Rc::new(run);
    let pointer_run = run.clone();
    let key_run = run.clone();
    let control = face
        .track_focus(&focus)
        .tab_stop(enabled)
        .on_click(cx.listener(move |host, event: &ClickEvent, window, cx| {
            if enabled && !event.is_keyboard() {
                window.focus(&pointer_focus);
                pointer_run(host, cx);
            }
            cx.stop_propagation();
        }))
        .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
            if enabled
                && key_focus.is_focused(window)
                && !event.keystroke.modifiers.modified()
                && matches!(event.keystroke.key.as_str(), "enter" | "space")
            {
                if !event.is_held {
                    key_run(host, cx);
                }
                cx.stop_propagation();
            }
        }));
    let element = semantic::element(
        control,
        action.node,
        1,
        if checked.is_some() { Role::CheckBox } else { Role::Button },
        label,
        Some(semantic::Route::Button {
            key: action.key,
            run,
        }),
        Some(focus),
        frame,
    )
    .disabled(!enabled);
    match checked {
        Some(checked) => element.checked(checked),
        None => element,
    }.into_any_element()
}

pub(crate) fn actions() -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_wrap()
        .justify_end()
        .items_center()
        .gap(px(7.))
}

pub(crate) fn batch_status(items: fm_contracts::ProgressItems) -> String {
    use fm_settings::localization::tr;
    let mut parts = vec![
        format!("{} {}", tr("已完成"), items.completed),
        format!("{} {}", tr("已跳过"), items.skipped),
    ];
    for (label, count) in [
        ("operation.batch_failure", items.failed),
        ("已取消", items.cancelled),
        ("结果待核对", items.outcome_unknown),
    ] {
        if count != 0 {
            parts.push(format!("{} {count}", tr(label)));
        }
    }
    parts.join(" · ")
}

pub(crate) fn subtitle(text: impl Into<SharedString>, theme: &ThemeSnapshot) -> Div {
    div()
        .min_w_0()
        .whitespace_normal()
        .text_size(px(theme.details_font_size))
        .text_color(rgb(theme.muted))
        .child(text.into())
}

pub(crate) fn section(theme: &ThemeSnapshot, accent: Option<u32>) -> Div {
    let (fill, border) = match accent {
        Some(ink) => (
            ui_style::blend(ink, theme.panel, 0.085),
            ui_style::blend(ink, theme.border, 0.28),
        ),
        None => (theme.panel, theme.border),
    };
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(theme.gap * 0.75))
        .p(px(theme.gap))
        .rounded(px(ui_style::CornerRadii::new(theme).surface))
        .border_1()
        .border_color(rgb(border))
        .bg(ui_style::surface(theme, fill))
}

pub(crate) fn section_title(text: impl Into<SharedString>, color: u32, theme: &ThemeSnapshot) -> Div {
    div()
        .min_w_0()
        .text_size(px(theme.details_font_size))
        .text_color(rgb(color))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

pub(crate) fn heading(title: impl Into<SharedString>, glyph: Glyph, theme: &ThemeSnapshot) -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(
            div()
                .size(px(34.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(ui_style::Metrics::new(theme).control_radius.max(8.)))
                .border_1()
                .border_color(rgb(ui_style::blend(theme.accent, theme.panel, 0.18)))
                .bg(ui_style::surface(theme, ui_style::blend(theme.accent, theme.panel, 0.11)))
                .child(ui_style::glyph(glyph, 17., theme.accent)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_size(px(theme.font_size + 3.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
}

pub(crate) fn line(
    id: impl Into<ElementId>,
    value: String,
    theme: &ThemeSnapshot,
    mode: ui_elided_label::Elide,
) -> Stateful<Div> {
    let full = value.clone();
    let hint_theme = theme.clone();
    div()
        .id(id)
        .w_full()
        .min_w_0()
        .child(ui_elided_label::label(value, theme.details_font_size, mode))
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: full.clone(),
                theme: hint_theme.clone(),
            })
            .into()
        })
}

pub(crate) fn width(window: &Window, ideal: f32) -> f32 {
    (f32::from(window.viewport_size().width) - 32.).clamp(1., ideal)
}

pub(crate) fn panel(
    id: &'static str,
    window: &Window,
    width: f32,
    theme: &ThemeSnapshot,
    header: impl IntoElement,
    body: impl IntoElement,
    footer: impl IntoElement,
) -> AnyElement {
    let height = (f32::from(window.viewport_size().height) - 32.).max(1.);
    let pad = if width < 410. { 12. } else { 18. };
    let outer_radius = ui_style::CornerRadii::new(theme).surface.max(12.);
    let inner_radius = (outer_radius - 1.).max(0.);
    let footer_bg = ui_style::blend(theme.sidebar, theme.panel, 0.42);
    let divider = ui_style::blend(theme.border, theme.panel, 0.56);
    let dialog = div()
        .id(id)
        .w(px(width))
        .max_h(px(height))
        .min_w_0()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(outer_radius))
        .border_1()
        .border_color(rgb(ui_style::blend(theme.border, theme.panel, 0.72)))
        .bg(rgb(theme.panel))
        .text_color(rgb(theme.text))
        .font(ui_style::font(theme))
        .text_size(px(theme.font_size))
        .shadow(ui_style::elevation::shadows(theme, ui_style::elevation::Elevation::Modal))
        .occlude()
        .child(
            div()
                .flex_none()
                .rounded_t(px(inner_radius))
                .px(px(pad))
                .pt(px(pad))
                .pb(px(10.))
                .child(header),
        )
        .child(
            div()
                .id("decision-body")
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .px(px(pad))
                .pb(px(13.))
                .child(body),
        )
        .child(
            div()
                .flex_none()
                .rounded_b(px(inner_radius))
                .px(px(pad))
                .py(px(11.))
                .bg(ui_style::surface(theme, footer_bg))
                .border_t_1()
                .border_color(rgb(divider))
                .child(footer),
        );
    ui_style::appear((id, 1_u64), dialog, theme)
}
