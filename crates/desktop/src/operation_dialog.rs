//! Window-level decisions for file operations.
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

impl Decision {
    fn actions(self, host: &Browser, cx: &App) -> &'static [Action] {
        match self {
            Self::Conflict(_, item) if !host.conflict_card.viewing_current(item) => {
                &[CANCEL_CONFLICT, RETURN_CURRENT]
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
        }
    }
}

impl Browser {
    fn file_operation_decision(&self, cx: &App) -> Option<Decision> {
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
        crate::host_recycle_page::empty_entry::pending(self, cx).map(Decision::Empty)
    }

    pub(crate) fn operation_decision_open(&self, cx: &App) -> bool {
        self.file_operation_decision(cx).is_some()
    }

    pub(crate) fn dismiss_operation_decision(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(decision) = self.file_operation_decision(cx) else {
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
        self.file_operation_decision(cx).is_none_or(|decision| {
            matches!(route, semantic::Route::Button { key, .. }
                if (matches!(decision, Decision::Conflict(..)) && *key == INSPECT_CANDIDATE)
                    || decision.actions(self, cx).iter().any(|action| action.key == *key))
        })
    }

    pub(crate) fn operation_decision_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(decision) = self.file_operation_decision(cx) else {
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
                let handles: Vec<_> = decision
                    .actions(self, cx)
                    .iter()
                    .map(|action| self.semantic_focus(action.node, cx))
                    .collect();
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
        let current = self.file_operation_decision(cx);
        if !matches!(current, Some(Decision::Conflict(..))) {
            self.conflict_card.clear();
        }
        let changed = self.operation_dialog != current;
        self.operation_dialog = current;
        let decision = current?;
        if changed {
            let safe = decision.actions(self, cx)[0];
            window.focus(&self.semantic_focus(safe.node, cx));
        }
        let panel = match decision {
            Decision::Conflict(..) => self.render_conflict_card(window, frame, cx),
            Decision::Recycle(id) => self.render_recycle_confirmation(id, window, frame, cx),
            Decision::Empty(pending) => {
                crate::host_recycle_page::empty_entry::render(self, pending, window, frame, cx)
            }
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

#[derive(Clone, Copy)]
pub(crate) enum Tone {
    Quiet,
    Neutral,
    Primary,
    Danger,
}

pub(crate) fn button_face(
    id: impl Into<ElementId>,
    text: &'static str,
    tone: Tone,
    enabled: bool,
    theme: &ThemeSnapshot,
) -> Stateful<Div> {
    let (fill, ink, outline, hover) = match tone {
        Tone::Quiet => (theme.panel, theme.text, theme.panel, theme.hover),
        Tone::Neutral => (theme.panel, theme.text, theme.border, theme.hover),
        Tone::Primary => (
            theme.accent,
            theme.on_accent,
            theme.accent,
            ui_style::blend(theme.text, theme.accent, 0.10),
        ),
        Tone::Danger => (
            ui_style::blend(theme.danger, theme.panel, 0.09),
            theme.danger,
            ui_style::blend(theme.danger, theme.border, 0.45),
            ui_style::blend(theme.danger, theme.panel, 0.17),
        ),
    };
    div()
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
        .border_color(rgb(if enabled { outline } else { theme.border }))
        .text_color(rgb(if enabled { ink } else { theme.muted }))
        .bg(ui_style::surface(
            theme,
            if enabled { fill } else { theme.canvas },
        ))
        .when(matches!(tone, Tone::Primary | Tone::Danger), |d| {
            d.font_weight(FontWeight::SEMIBOLD)
        })
        .when(enabled, |d| d.cursor_pointer().hover(|d| d.bg(rgb(hover))))
        .child(text)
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
    let focus = host.semantic_focus(action.node, cx);
    let pointer_focus = focus.clone();
    let key_focus = focus.clone();
    let run: semantic::Command = std::rc::Rc::new(run);
    let pointer_run = run.clone();
    let key_run = run.clone();
    let control = button_face(action.key, label, tone, enabled, host.theme.read(cx))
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
    semantic::element(
        control,
        action.node,
        1,
        Role::Button,
        label,
        Some(semantic::Route::Button {
            key: action.key,
            run,
        }),
        Some(focus),
        frame,
    )
    .disabled(!enabled)
    .into_any_element()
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
                .size(px(32.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(ui_style::Metrics::new(theme).control_radius))
                .bg(ui_style::surface(theme, theme.selected))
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
    div()
        .id(id)
        .w(px(width))
        .max_h(px(height))
        .min_w_0()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(ui_style::Metrics::new(theme).card_radius))
        .border_1()
        .border_color(rgb(theme.border))
        .bg(rgb(theme.panel))
        .text_color(rgb(theme.text))
        .font(ui_style::font(theme))
        .text_size(px(theme.font_size))
        .shadow_lg()
        .occlude()
        .child(
            div()
                .flex_none()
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
                .px(px(pad))
                .py(px(10.))
                .border_t_1()
                .border_color(rgb(theme.border))
                .child(footer),
        )
        .into_any_element()
}
