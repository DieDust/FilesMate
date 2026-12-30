//! Native settings components shared by every settings page.
#[path = "panel_surface.rs"]
pub(crate) mod panel_surface;
use super::{appearance::SettingsActionState, design::Design};
use crate::{Browser, ui_style};
use fm_platform_windows::accessibility::Role;
use gpui::{prelude::*, *};

pub(crate) struct SettingsPickerOption {
    pub id: u64, pub title: String, pub selected: bool, pub enabled: bool, pub run: crate::semantic::Command,
}

impl Browser {
    pub(crate) fn settings_design(&self, cx: &App) -> Design {
        let width = self.active_settings_presentation().map(|p| f32::from(p.read(cx).preview_viewport.width)).unwrap_or(1120.);
        Design::for_width(width)
    }
    /// Shape translated labels with the same font used to paint the control.
    pub(crate) fn settings_text_width(&self, label: &str, size: f32, weight: FontWeight, window: &Window, cx: &App) -> f32 {
        let t = self.theme.read(cx);
        let text: SharedString = label.to_owned().into();
        let mut font = ui_style::font(t); font.weight = weight;
        let run = TextRun { len: text.len(), font, color: rgb(t.text).into(), background_color: None, underline: None, strikethrough: None };
        f32::from(window.text_system().shape_line(text, px(size), &[run], None).width).ceil() + 1.
    }
    pub(crate) fn settings_button_default(&self, id: u64, label: &str,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        self.settings_button(id, label, true, action, cx)
    }
    pub(crate) fn settings_choice(&self, id: u64, label: &str, selected: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        self.settings_available_choice(id, label, selected, true, action, cx)
    }
    pub(crate) fn settings_radio_choice(&self, id: u64, label: &str, selected: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        self.settings_available_radio_choice(id, label, selected, true, action, cx)
    }
    pub(crate) fn settings_group_radio_choice(&self, id: u64, label: &str, selected: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        self.settings_choice_role(id, label, selected, true, Role::RadioButton, true, action, cx)
    }
    pub(crate) fn settings_segment_radio_choice(&self, id: u64, label: &str, selected: bool, enabled: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        let body = ui_style::choice_segment_item(&t, ui_style::ChoiceCardState { selected, enabled })
            .min_h(px((d.control_height - 4.).max(28.))).min_w_0().max_w_full()
            .px(px((d.card_padding - 2.).max(12.))).py(px(2.))
            .flex().items_center().justify_center()
            .text_size(px(d.field)).line_height(relative(1.25)).child(label.to_owned());
        self.settings_visual_action(id, label, Role::RadioButton, SettingsActionState::Checked(selected), enabled, body, action, cx)
    }
    pub(crate) fn settings_available_radio_choice(&self, id: u64, label: &str, selected: bool, enabled: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        self.settings_choice_role(id, label, selected, enabled, Role::RadioButton, false, action, cx)
    }
    pub(crate) fn settings_available_choice(&self, id: u64, label: &str, selected: bool, enabled: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        self.settings_choice_role(id, label, selected, enabled, Role::CheckBox, false, action, cx)
    }
    fn settings_choice_role(&self, id: u64, label: &str, selected: bool, enabled: bool, role: Role, grouped: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        // A ChoiceGroup paints its own animated selection behind this face.
        let face = if grouped { ui_style::choice_group_card } else { ui_style::choice_card };
        let body = face(&t, ui_style::ChoiceCardState { selected, enabled })
            .min_h(px(d.control_height)).min_w_0().max_w_full().px(px(d.card_padding)).py(px(3.))
            .flex().items_center().justify_center()
            .when(selected, |d| d.font_weight(FontWeight::MEDIUM))
            .text_size(px(d.field)).line_height(relative(1.3)).child(label.to_owned());
        self.settings_visual_action(id, label, role, SettingsActionState::Checked(selected), enabled, body, action, cx)
    }
    /// Arrow/Home/End navigation invokes the same semantic routes as clicks and UIA.
    pub(crate) fn settings_keyboard_choices(&self, ids: Vec<u64>, body: impl IntoElement, cx: &mut Context<Self>) -> Stateful<Div> {
        let frame = self.accessibility_frame.as_ref().expect("settings frame").clone();
        let group_id = ids.first().copied().unwrap_or(0);
        let body = div().id(("settings-keys", group_id)).w_full().min_w_0().child(body).on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
            if event.keystroke.modifiers.control || event.keystroke.modifiers.alt || event.keystroke.modifiers.platform { return; }
            let step = match event.keystroke.key.as_str() { "left" | "up" => -1, "right" | "down" => 1, "home" => -2, "end" => 2, _ => return };
            let data = frame.borrow();
            let available: Vec<_> = ids.iter().copied().filter(|id| data.routes.contains_key(&fm_platform_windows::accessibility::NodeId(*id))).collect();
            let Some(at) = available.iter().position(|id| data.focus_handles.get(&fm_platform_windows::accessibility::NodeId(*id)).is_some_and(|focus| focus.is_focused(window))) else { return; };
            let next = match step { -2 => 0, 2 => available.len() - 1, -1 => (at + available.len() - 1) % available.len(), _ => (at + 1) % available.len() };
            let id = fm_platform_windows::accessibility::NodeId(available[next]);
            let route = data.routes.get(&id).cloned();
            let focus = data.focus_handles.get(&id).cloned();
            drop(data);
            if let Some(focus) = focus { window.focus(&focus); }
            if let Some(crate::semantic::Route::Button { run, .. }) = route { run(host, cx); }
            cx.stop_propagation();
        }));
        self.settings_focus_events(body, cx)
    }

    pub(crate) fn settings_button(
        &self, id: u64, label: &str, enabled: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        let face = ui_style::button::Face::new(&t, ui_style::button::Tone::Neutral, enabled);
        self.settings_visual_action(id, label, Role::Button, SettingsActionState::Checked(false), enabled,
            div().min_w_0().max_w_full().min_h(px(d.control_height)).px(px(d.card_padding)).py(px(3.))
                .flex().items_center().justify_center().rounded(px(ui_style::control_corner_radius(&t))).border_1()
                .border_color(rgb(ui_style::blend(face.border, t.panel, 0.72)))
                .bg(ui_style::surface(&t, if enabled { t.raised } else { face.fill }))
                .text_size(px(d.field)).line_height(relative(1.3)).font_weight(FontWeight::MEDIUM)
                .text_color(rgb(face.ink)).child(label.to_owned()), action, cx)
    }

    pub(crate) fn settings_primary_button(&self, id: u64, label: &str, enabled: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        let face = ui_style::button::Face::new(&t, ui_style::button::Tone::Primary, enabled);
        self.settings_visual_action(id, label, Role::Button, SettingsActionState::Primary, enabled,
            div().min_w_0().max_w_full().min_h(px(d.control_height)).px(px(d.card_padding)).py(px(3.))
                .flex().items_center().justify_center().rounded(px(ui_style::control_corner_radius(&t)))
                .bg(ui_style::surface(&t, face.fill))
                .when(enabled, |d| d.shadow(vec![ui_style::elevation::control(&t)]))
                .text_color(rgb(face.ink))
                .text_size(px(d.field)).line_height(relative(1.3))
                .font_weight(FontWeight::SEMIBOLD).child(label.to_owned()), action, cx)
    }

    pub(crate) fn settings_note(&self, text: &str, cx: &App) -> Div {
        let t = self.theme.read(cx);
        let d = self.settings_design(cx);
        div().min_w_0().text_size(px(d.description)).line_height(relative(1.35))
            .font_weight(FontWeight::NORMAL).text_color(rgb(t.muted)).child(text.to_owned())
    }

    pub(crate) fn settings_subtitle(&self, text: &str, cx: &App) -> Div {
        let t = self.theme.read(cx);
        let d = self.settings_design(cx);
        div().min_w_0().text_size(px(d.field)).line_height(relative(1.3))
            .font_weight(FontWeight::SEMIBOLD).text_color(rgb(t.text)).child(text.to_owned())
    }

    pub(crate) fn settings_navigation_choice(
        &self, id: u64, label: &str, short_label: &str, icon: crate::ui_catalog::Glyph,
        selected: bool, compact: bool, width: f32,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let design = self.settings_design(cx);
        let row_height = design.navigation_height;
        let icon_size = ui_style::Typography::ICON;
        let padding = if compact { 3. } else { 10. };
        let gap = 11.;
        let label_width = (width - padding * 2. - gap - icon_size - 2.).max(0.);
        let body = ui_style::choice_group_card(&t, ui_style::ChoiceCardState { selected, enabled: true })
            .w(px(width)).min_w_0().min_h(px(row_height)).flex_none()
            .when(!selected, |d| d.border_color(transparent_black()))
            .px(px(padding)).py(px(4.)).rounded(px(crate::ui_style::CornerRadii::new(&t).row))
            .flex().items_center().gap(px(gap))
            .when(compact, |d| d.justify_center())
            .child(div().size(px(icon_size)).flex_none()
                .flex().items_center().justify_center()
                .child(ui_style::glyph(icon, icon_size, if selected { t.accent } else { ui_style::blend(t.text, t.muted, 0.54) })))
            .when(!compact, |d| d.child(div().w(px(label_width)).flex_none().min_w_0()
                .text_size(px(ui_style::Typography::NAVIGATION * design.text_scale)).line_height(relative(1.35))
                .text_color(rgb(if selected { t.text } else { ui_style::blend(t.text, t.muted, 0.84) }))
                .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .child(short_label.to_owned())));
        let choice = self.settings_visual_action(id, label, Role::RadioButton,
            SettingsActionState::Checked(selected), true, body, action, cx);
        if compact {
            let label = label.to_owned();
            div().id(("settings-navigation-hint", id)).child(choice)
                .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: label.clone(), theme: t.clone() }).into())
                .into_any_element()
        } else {
            choice
        }
    }

    pub(crate) fn settings_card(
        &self,
        id: &'static str,
        title: &str,
        width: f32,
        body: impl IntoElement,
        cx: &App,
    ) -> Stateful<Div> {
        use crate::ui_catalog::Glyph;
        let icon = match id {
            "settings-font" => Glyph::Text,
            "settings-index-status" => Glyph::Index,
            "settings-view-options" => Glyph::List,
            "settings-skin-library" | "settings-compatible-themes" => Glyph::Palette,
            "toolbar-editor-layout" => Glyph::Toolbar,
            "toolbar-editor-fixed" => Glyph::Pin,
            "toolbar-context-menu" => Glyph::ContextMenu,
            "diagnostics-backup" => Glyph::Archive,
            "diagnostics-recovery" => Glyph::Help,
            "diagnostics-support" => Glyph::Tools,
            "filter-sort-categories" => Glyph::View,
            "filter-sort-category-editor" => Glyph::Rename,
            "filter-sort-global-extensions" | "filter-sort-common-extensions" => Glyph::Document,
            "filter-sort-shown" => Glyph::Preview,
            "filter-sort-available" => Glyph::Add,
            _ => Glyph::Adjust,
        };
        self.settings_card_with_icon(id, title, Some(icon), width, body, cx)
    }

    pub(crate) fn settings_stack(&self, cx: &App) -> Div {
        div().w_full().min_w_0().flex_none().flex().flex_col()
            .gap(px(self.settings_design(cx).card_gap))
    }

    pub(crate) fn settings_sections(&self, cx: &App) -> Div {
        self.settings_stack(cx).gap(px(self.settings_design(cx).section_gap))
    }

    pub(crate) fn settings_card_with_icon(&self, id: &'static str, title: &str, icon: Option<crate::ui_catalog::Glyph>, width: f32,
        body: impl IntoElement, cx: &App) -> Stateful<Div> {
        let t = self.theme.read(cx);
        let d = self.settings_design(cx);
        let panel = panel_surface::group(id, title, icon, width, body, t, d);
        self.settings_focus_events(self.settings_search_reveal(id, panel, cx), cx)
    }

    pub(crate) fn selection_tile_content_width(&self, width: f32) -> f32 { (width - 26.).max(0.) }
    pub(crate) fn settings_readonly_tile(&self, label: &str, width: f32, body: impl IntoElement, cx: &App) -> Div {
        self.settings_readonly_tile_sized(label, width, None, body, cx)
    }
    pub(crate) fn settings_readonly_tile_sized(&self, label: &str, width: f32, height: Option<f32>, body: impl IntoElement, cx: &App) -> Div {
        let t = self.theme.read(cx); let d = self.settings_design(cx);
        ui_style::choice_card(t, ui_style::ChoiceCardState { selected: false, enabled: false })
            .w(px(width.max(0.))).max_w_full().min_w_0().flex_none().p(px(12.))
            .when_some(height, |d, height| d.min_h(px(height)))
            .flex().flex_col().gap(px(d.card_gap)).child(div().w(px(self.selection_tile_content_width(width))).max_w_full().min_w_0().flex_none().child(body))
            .child(div().w(px(self.selection_tile_content_width(width))).max_w_full().min_w_0().flex_none()
                .text_size(px(d.field)).line_height(relative(1.35)).font_weight(FontWeight::MEDIUM).child(label.to_owned()))
    }

    pub(crate) fn settings_inline_row(
        &self, title: &str, detail: &str, width: f32, action: AnyElement, cx: &App,
    ) -> Div {
        self.settings_inline_row_sized(title, detail, width, 184., action, cx)
    }

    pub(crate) fn settings_inline_row_sized(
        &self, title: &str, detail: &str, width: f32, action_width: f32, action: AnyElement, cx: &App,
    ) -> Div {
        self.settings_content_row(title,detail,width,action_width,action,cx)
    }

    pub(super) fn settings_choice_row_width(&self, labels: &[&str], window: &Window, cx: &App) -> f32 {
        let d = self.settings_design(cx);
        labels.iter().map(|label| self.settings_text_width(label, d.field,
            FontWeight::NORMAL, window, cx).ceil() + d.card_padding * 2. + 3.).sum::<f32>()
            + d.card_gap / 2. * labels.len().saturating_sub(1) as f32
    }

    /// Shared natural-height row for actual card content. The fixed text width
    /// is resolved before intrinsic measurement, so translated help wraps once.
    pub(crate) fn settings_content_row(&self, title: &str, detail: &str, width: f32,
        action_width: f32, action: AnyElement, cx: &App) -> Div {
        let d = self.settings_design(cx);
        let row = d.content_row(width,action_width);
        div().w(px(width.max(0.))).max_w_full().min_w_0().flex_none().flex()
            .when(row.stacked,|body|body.flex_col()).when(!row.stacked,|body|body.items_center())
            .gap(px(if row.stacked { d.card_gap / 2. } else { row.gap }))
            .py(px(d.row_padding))
            .child(div().w(px(row.label)).min_w_0().flex_none().flex().flex_col().gap(px(3.))
                .child(self.settings_subtitle(title,cx).w(px(row.label)).min_w_0().flex_none().font_weight(FontWeight::NORMAL))
                .when(!detail.is_empty(), |body| body.child(
                    self.settings_note(detail,cx).w(px(row.label.min(540.))).min_w_0().flex_none()
                )))
            .child(div().w(px(row.action)).max_w_full().min_w_0().min_h(px(d.control_height))
                .flex_none().flex().items_center()
                .when(!row.stacked, |action| action.justify_end())
                .child(action))
    }

    pub(crate) fn settings_selection_tile(
        &self, id: u64, label: &str, selected: bool, enabled: bool, width: f32,
        body: impl IntoElement, action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.settings_selection_tile_with_role(id, label, selected, enabled, width, body, action, Role::RadioButton, cx)
    }

    pub(crate) fn settings_group_selection_tile(
        &self, id: u64, label: &str, selected: bool, enabled: bool, width: f32,
        body: impl IntoElement, action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.settings_selection_tile_sized_with_role(id, label, selected, enabled, width, None, body, action, Role::RadioButton, true, cx)
    }

    pub(crate) fn settings_selection_tile_with_role(
        &self, id: u64, label: &str, selected: bool, enabled: bool, width: f32,
        body: impl IntoElement, action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        role: Role, cx: &mut Context<Self>,
    ) -> AnyElement {
        self.settings_selection_tile_sized_with_role(id, label, selected, enabled, width, None, body, action, role, false, cx)
    }
    pub(crate) fn settings_selection_tile_sized(
        &self, id: u64, label: &str, selected: bool, enabled: bool, width: f32, height: f32,
        body: impl IntoElement, action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.settings_selection_tile_sized_with_role(id, label, selected, enabled, width, Some(height), body, action, Role::RadioButton, false, cx)
    }
    fn settings_selection_tile_sized_with_role(
        &self, id: u64, label: &str, selected: bool, enabled: bool, width: f32, height: Option<f32>,
        body: impl IntoElement, action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        role: Role, grouped: bool, cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let design = self.settings_design(cx);
        let face = if grouped { ui_style::choice_group_card } else { ui_style::choice_card };
        let surface = face(&t, ui_style::ChoiceCardState { selected, enabled })
            .w(px(width.max(0.))).max_w_full().min_w_0().flex_none().p(px(12.))
            .when_some(height, |d, height| d.min_h(px(height)))
            .flex().flex_col().gap(px(10.))
            .text_size(px(design.field)).font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(if enabled { t.text } else { t.disabled }))
            .child(div().w(px(self.selection_tile_content_width(width))).max_w_full().min_w_0().flex_none().child(body)).child(div().w(px(self.selection_tile_content_width(width))).max_w_full().min_w_0().flex_none()
                .line_height(relative(1.35)).child(label.to_owned()));
        self.settings_visual_action(id, label, role,
            SettingsActionState::Checked(selected), enabled, surface, action, cx)
    }

    pub(crate) fn settings_divider(&self, cx: &App) -> Div {
        let theme = self.theme.read(cx);
        div().w_full().h(px(1.)).flex_none().bg(rgb(ui_style::blend(theme.border, theme.panel, 0.46)))
    }
}

