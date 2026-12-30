use crate::{Browser, ui_style};
use fm_platform_windows::accessibility::Role;
use gpui::{prelude::*, *};
use super::{appearance::SettingsActionState, components::panel_surface};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Primary,
    Secondary,
    Destructive,
}

impl Action {
    pub(crate) fn primary_when(prominent: bool) -> Self {
        if prominent { Self::Primary } else { Self::Secondary }
    }
}

pub(crate) const COLLECTION_SIDE_BY_SIDE_MIN_WIDTH: f32 = 380.;

impl Browser {
    fn management_gap(&self, cx: &App) -> f32 {
        self.settings_design(cx).card_gap * 0.75
    }

    /// Assign controls to rows before layout measures their height.
    pub(crate) fn settings_management_flow(
        &self, width: f32, controls: impl IntoIterator<Item = (f32, AnyElement)>, cx: &App,
    ) -> Div {
        let width = width.max(1.);
        let gap = self.management_gap(cx);
        let make_row = || div().w_full().min_w_0().flex_none().flex().flex_row().items_center().gap(px(gap));
        let mut rows = div().w(px(width)).max_w_full().min_w_0().flex_none().flex().flex_col().gap(px(gap));
        let mut row = make_row();
        let mut used = 0.;
        for (wanted, control) in controls {
            let span = wanted.clamp(1., width);
            if used != 0. && used + gap + span > width {
                rows = rows.child(row);
                row = make_row();
                used = 0.;
            }
            used += span + if used == 0. { 0. } else { gap };
            row = row.child(div().w(px(span)).min_w_0().flex_none().child(control));
        }
        if used == 0. { rows } else { rows.child(row) }
    }

    pub(crate) fn settings_management_header(
        &self, width: f32, title: Div, actions: Vec<(f32, AnyElement)>, cx: &App,
    ) -> Div {
        let gap = self.management_gap(cx);
        let width = width.max(1.);
        let action_width = actions.iter().map(|(span, _)| *span).sum::<f32>()
            + gap * actions.len().saturating_sub(1) as f32;
        let inline = !actions.is_empty() && width >= action_width + gap + self.settings_design(cx).card_title * 6.;
        let title_width = if inline { width - action_width - gap } else { width };
        let body = div().w(px(width)).max_w_full().min_w_0().flex_none().flex().gap(px(gap))
            .when(inline, |body| body.flex_row().items_center())
            .when(!inline, |body| body.flex_col().items_start())
            .child(div().w(px(title_width)).min_w_0().flex_none().child(title));
        if actions.is_empty() { return body; }
        body.child(self.settings_management_flow(if inline { action_width } else { width }, actions, cx))
    }

    pub(crate) fn settings_management_card(&self, cx: &App) -> Div {
        let theme = self.theme.read(cx);
        let design = self.settings_design(cx);
        panel_surface::surface(theme).w_full().min_w_0().max_w_full().flex_none()
            .flex().flex_col().gap(px(self.management_gap(cx))).p(px(design.card_padding))
    }

    pub(crate) fn settings_management_title(&self, title: &str, cx: &App) -> Div {
        let design = self.settings_design(cx);
        div().w_full().min_w_0().min_h(px(24.)).flex().items_center()
            .text_size(px(design.card_title)).line_height(relative(1.35))
            .font_weight(FontWeight::SEMIBOLD)
            .child(div().min_w_0().truncate().child(title.to_owned()))
    }

    pub(super) fn settings_collection_rail_width(&self, width: f32, minimum: f32, cx: &App) -> Option<f32> {
        let design = self.settings_design(cx);
        (width >= COLLECTION_SIDE_BY_SIDE_MIN_WIDTH * design.text_scale).then(|| {
            (width * 0.25).clamp(152., 214. * design.text_scale)
                .max(minimum).min(width * 0.42)
        })
    }

    pub(super) fn settings_collection_panes(
        &self, rail_width: Option<f32>, rail: Stateful<Div>, results: impl IntoElement, cx: &App,
    ) -> Div {
        let design = self.settings_design(cx);
        let rail = rail.flex_initial()
            .when_some(rail_width, |mut rail, width| {
                rail.style().align_self = Some(AlignSelf::FlexStart);
                rail.w(px(width)).flex_shrink_0().max_h_full()
            })
            .when(rail_width.is_none(), |rail| rail.w_full().max_h(relative(0.38)));
        div().w_full().min_w_0().min_h_0().flex_1().flex().gap(px(design.column_gap))
            .when(rail_width.is_none(), |panes| panes.flex_col())
            .child(rail)
            .child(div().flex_1().min_w_0().min_h_0().flex().flex_col().child(results))
    }

    pub(super) fn settings_collection_card(&self, id: &'static str, heading: Div, cx: &App) -> Stateful<Div> {
        let panel = self.settings_management_card(cx).id(id).flex_1().min_h_0().overflow_hidden()
            .gap(px(self.settings_design(cx).card_gap)).child(heading.flex_none());
        self.settings_focus_events(panel, cx)
    }

    pub(super) fn settings_collection_scroll(&self, id: &'static str, scroll: &ScrollHandle) -> Stateful<Div> {
        let keyboard = scroll.clone();
        let wheel = scroll.clone();
        div().id(id).w_full().min_w_0().min_h_0().flex_1().flex().flex_col()
            .overflow_y_scroll().track_scroll(scroll)
            .on_scroll_wheel(move |_, _, cx| {
                if wheel.max_offset().height > px(0.) { cx.stop_propagation(); }
            })
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.modified() { return; }
                let height = keyboard.bounds().size.height;
                let delta = match event.keystroke.key.as_str() {
                    "pageup" => height,
                    "pagedown" => -height,
                    _ => return,
                };
                let old = keyboard.offset();
                let next = (old.y + delta).clamp(-keyboard.max_offset().height, px(0.));
                keyboard.set_offset(point(old.x, next));
                window.refresh();
                cx.stop_propagation();
            })
    }

    pub(crate) fn settings_management_button(
        &self, id: u64, label: &str, role: Action, enabled: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme.read(cx);
        let design = self.settings_design(cx);
        let primary = role == Action::Primary;
        let destructive = role == Action::Destructive;
        let background = match (role, enabled) {
            (Action::Primary, true) => theme.accent,
            (Action::Primary, false) => theme.selected,
            (Action::Destructive, true) => ui_style::blend(theme.danger, theme.panel, 0.08),
            _ => theme.raised,
        };
        let border = match (role, enabled) {
            (Action::Primary, _) => background,
            (Action::Destructive, true) => ui_style::blend(theme.danger, theme.border, 0.42),
            _ => ui_style::blend(theme.border, theme.panel, 0.72),
        };
        let foreground = match (role, enabled) {
            (_, false) => theme.disabled,
            (Action::Primary, true) => theme.on_accent,
            (Action::Secondary, true) => theme.text,
            (Action::Destructive, true) => theme.danger,
        };
        let state = if primary { SettingsActionState::Primary } else { SettingsActionState::Checked(false) };
        let face = div().min_w_0().max_w_full().min_h(px(design.control_height))
            .px(px(design.card_gap)).py(px(3.))
            .rounded(px(ui_style::CornerRadii::new(theme).control)).border_1()
            .border_color(rgb(border))
            .bg(ui_style::surface(theme, background)).text_color(rgb(foreground))
            .when(primary && enabled, |d| d.shadow(vec![ui_style::elevation::control(theme)]))
            .flex().items_center().justify_center().text_size(px(design.field))
            .font_weight(if primary || destructive { FontWeight::MEDIUM } else { FontWeight::NORMAL })
            .line_height(relative(1.35)).child(label.to_owned());
        self.settings_visual_action(id, label, Role::Button, state, enabled, face, action, cx)
    }

    pub(crate) fn settings_management_button_width(&self, label: &str, role: Action, window: &Window, cx: &App) -> f32 {
        let design = self.settings_design(cx);
        let weight = if role == Action::Primary { FontWeight::SEMIBOLD } else { FontWeight::NORMAL };
        self.settings_text_width(label, design.field, weight, window, cx) + design.card_gap * 2. + 4.
    }

    pub(super) fn settings_management_toggle_width(&self, label: &str, window: &Window, cx: &App) -> f32 {
        let design = self.settings_design(cx);
        self.settings_text_width(label, design.description, FontWeight::MEDIUM, window, cx)
            + design.toggle_width + 34.
    }

    pub(crate) fn settings_management_row(&self, selected: bool, cx: &App) -> Div {
        let theme = self.theme.read(cx);
        let design = self.settings_design(cx);
        div().w_full().min_w_0().px(px(design.card_gap / 2.)).py(px(3.))
            .rounded(px(ui_style::CornerRadii::new(theme).row))
            .when(!selected, |row| row.hover(|style| style.bg(ui_style::command_hover_surface(theme, false))))
            .when(selected, |row| row.bg(ui_style::choice_tint(theme, true)))
    }
}
