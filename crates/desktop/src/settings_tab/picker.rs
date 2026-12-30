//! One settings picker. Options provide existing commands; state is page-owned and transient.
use super::{appearance::{SettingsActionState, SettingsUi}, components::SettingsPickerOption};
use crate::{Browser, semantic, ui_catalog::Glyph, ui_style};
use fm_platform_windows::accessibility::Role;
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

const PICKER_EDGE: f32 = 8.;
const PICKER_GAP: f32 = 6.;
const ROW_INSET: f32 = 10.;
const CHECK_SIZE: f32 = 14.;

fn picker_width(anchor: f32, required: f32, viewport: f32, compact: bool) -> f32 {
    let available = (viewport - 2. * PICKER_EDGE).max(0.);
    let limit = if compact { available } else { available.min(anchor.max(348.)) };
    anchor.max(required).min(limit)
}

/// Only an open popup needs text measurement. Use the same font as the rows
/// so a Latin application name doesn't cost one full em per character.
#[derive(IntoElement)]
struct PickerMenu {
    panel: Stateful<Div>,
    labels: Vec<String>,
    run: TextRun,
    font_size: Pixels,
    anchor_width: f32,
    decoration: f32,
    compact: bool,
}

impl RenderOnce for PickerMenu {
    fn render(mut self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let viewport = f32::from(window.viewport_size().width);
        let fit = |required| picker_width(self.anchor_width, required, viewport, self.compact);
        let limit = fit(f32::INFINITY);
        let mut width = fit(0.);
        // Panel padding + row insets + gap before the check mark.
        let extra = self.decoration + ROW_INSET * 3. + CHECK_SIZE;
        for label in self.labels {
            if width >= limit { break; }
            self.run.len = label.len();
            let line = window.text_system().layout_line(&label, self.font_size, std::slice::from_ref(&self.run), None);
            width = width.max(fit(f32::from(line.width).ceil() + 1. + extra));
        }
        self.panel.w(px(width))
    }
}

fn picker_placement(before: f32, after: f32, ideal: f32) -> (bool, f32) {
    let above = after < ideal && before > after;
    (above, (if above { before } else { after }).clamp(0., ideal))
}

impl Browser {
    /// All settings picker values share ordinary UI text, including the font
    /// selector. Selection uses the existing check, fill and focus treatments.
    pub(crate) fn settings_picker_value(&self, value: String, elide: crate::ui_elided_label::Elide, cx: &App) -> Div {
        div().flex_1().min_w_0().font_weight(FontWeight::NORMAL)
            .child(crate::ui_elided_label::label(value, self.settings_design(cx).field, elide))
    }
    /// Shared trailing slot for skin, font-family and both font-size pickers.
    /// Keep glyph size and line box independent from file-name typography.
    pub(crate) fn settings_picker_indicator(&self, cx: &App) -> Div {
        let d = self.settings_design(cx);
        let t = self.theme.read(cx);
        div().w(px(d.field)).h(px(d.control_height - 2.)).flex_none()
            .flex().items_center().justify_center()
            .child(ui_style::glyph(Glyph::ChevronDown, 10.5, t.muted).line_height(px(11.)))
    }
    pub(crate) fn active_settings_presentation(&self) -> Option<Entity<SettingsUi>> {
        let tab = self.tabs.get(self.active)?;
        tab.workspace_settings.as_ref().map(|p| p.presentation.clone()).or_else(|| tab.legacy_settings_presentation.clone())
    }
    pub(crate) fn close_settings_picker(&mut self, page: Entity<SettingsUi>, cx: &mut Context<Self>) {
        page.update(cx, |ui, cx| { ui.dismiss_picker(true); cx.notify(); }); cx.notify();
    }
    pub(crate) fn close_active_settings_picker(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(page) = self.active_settings_presentation() else { return false; };
        if page.read(cx).wallpaper_editor.is_some() {
            self.finish_wallpaper_edit(&page, false, cx);
            return true;
        }
        if page.read(cx).picker_open.is_none() { return false; }
        self.close_settings_picker(page, cx); true
    }
    pub(crate) fn settings_picker(&self, id: u64, label: &str, current: &str,
        options: Vec<SettingsPickerOption>, page: Entity<SettingsUi>, cx: &mut Context<Self>) -> AnyElement {
        self.settings_picker_sized(id, label, current, options, page, false, cx)
    }
    pub(super) fn compact_settings_picker(&self, id: u64, label: &str, current: &str,
        options: Vec<SettingsPickerOption>, page: Entity<SettingsUi>, cx: &mut Context<Self>) -> AnyElement {
        self.settings_picker_sized(id, label, current, options, page, true, cx)
    }
    fn settings_picker_sized(&self, id: u64, label: &str, current: &str,
        options: Vec<SettingsPickerOption>, page: Entity<SettingsUi>, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone(); let d = self.settings_design(cx);
        let row_height = if compact { (d.field + 10.).max(25.) } else { d.control_height + 4. };
        let inset = if compact { 3. } else { 6. };
        let row_gap = if compact { 1. } else { 3. };
        let session = self.tabs[self.active].session.id; let category = self.settings_category(cx);
        let open = page.read(cx).picker_open == Some(id);
        let ui = page.read(cx);
        let generation = ui.picker_generation;
        let viewport = ui.preview_viewport;
        let scroll = ui.picker_scroll.clone();
        let count = options.len().max(1) as f32;
        let content = row_height * count + row_gap * (count - 1.);
        let maximum_height = if compact { content } else { content.min(row_height * 7. + row_gap * 6.).min(280.) };
        let decoration = inset * 2. + 2.;
        let placement = ui.picker_anchor.map(|anchor| {
            let margin = PICKER_EDGE + PICKER_GAP + decoration;
            picker_placement(f32::from(anchor.top()) - margin,
                f32::from(viewport.height - anchor.bottom()) - margin, maximum_height)
        });
        let ready = open && placement.is_some();
        let anchor_width = ui.picker_anchor.map_or(0., |b| f32::from(b.size.width));
        let (above, height) = placement.unwrap_or((false, maximum_height));
        let initial = options.iter().find(|o| o.selected && o.enabled).or_else(|| options.iter().find(|o| o.enabled)).map(|o| o.id);
        let option_radius = ui_style::control_corner_radius(&t);
        let radius = if option_radius > 0. { option_radius + inset + 1. } else { 0. };
        let keyboard = self.settings_keyboard_focus(cx);
        let mut labels = Vec::new();
        let hint = current.to_owned(); let hint_theme = t.clone();
        let trigger_page = page.clone();
        let trigger_bounds = Rc::new(Cell::new(None));
        let click_bounds = trigger_bounds.clone();
        let trigger = self.settings_visual_action(id, &format!("{label}：{current}"), Role::Button, SettingsActionState::Expanded(open), true,
            div().w_full().min_w_0().h(px(d.control_height)).px(px(d.card_gap)).rounded(px(ui_style::control_corner_radius(&t))).border_1()
                .border_color(rgb(ui_style::choice_outline(&t, open)))
                .bg(ui_style::surface(&t, t.raised)).flex().items_center().gap(px(d.card_gap / 2.))
                .child(self.settings_picker_value(current.to_owned(), crate::ui_elided_label::Elide::Tail, cx)
                    .id("settings-picker-value")
                    .when(!open, |value| value.tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into())))
                .child(self.settings_picker_indicator(cx)),
            move |host, cx| {
                if host.tabs.get(host.active).is_none_or(|tab| tab.session.id != session) || host.settings_category(cx) != category { return; }
                if host.active_settings_presentation().is_none_or(|page| page.entity_id() != trigger_page.entity_id()) { return; }
                host.close_font_picker(cx);
                trigger_page.update(cx, |ui, cx| {
                    if ui.picker_open == Some(id) { ui.dismiss_picker(true); }
                    else { ui.picker_generation = ui.picker_generation.wrapping_add(1); ui.picker_open = Some(id); ui.picker_focus = initial; ui.picker_anchor = click_bounds.get(); ui.picker_scroll = ScrollHandle::new(); }
                    cx.notify();
                });
            }, cx);
        let restore = page.clone(); let owner = page.clone();
        let mut focus_handles = vec![(id, self.semantic_focus(id, cx))];
        let mut list = div().w_full().min_w_0().flex().flex_col().gap(px(row_gap));
        let mut keys = Vec::new();
        if ready {
            for (index, option) in options.into_iter().enumerate() {
                let option_id = option.id; let option_focus = self.semantic_focus(option_id, cx);
                focus_handles.push((option_id, option_focus.clone()));
                if option.enabled { keys.push((option_id, option_focus.clone(), index)); }
                let weak = page.downgrade(); let run = option.run;
                let hint = option.title.clone(); let hint_theme = t.clone();
                let focus_color = t.focus;
                // Selection stays on the right. Keyboard navigation moves a
                // separate marker on the left, without framing the row twice.
                let row = div().relative().w_full().min_w_0().h(px(row_height)).flex_none().px(px(ROW_INSET))
                    .rounded(px(option_radius))
                    .when(keyboard && option.enabled, |d| d.child(canvas(|_, _, _| (), move |bounds, _, window, _| {
                        if option_focus.is_focused(window) {
                            window.paint_quad(fill(bounds, rgb(focus_color)).corner_radii(px(option_radius.min(1.5))));
                        }
                    }).absolute().left(px(3.)).w(px(3.)).top(px(8.)).bottom(px(8.))))
                    .flex().items_center().gap(px(ROW_INSET))
                    .when(option.selected, |d| d.bg(ui_style::choice_tint(&t, true)))
                    .when(option.enabled, |d| d.cursor_pointer()
                        .hover(|style| style.bg(ui_style::choice_hover_tint(&t, option.selected, false))))
                    .font_weight(FontWeight::NORMAL).text_color(rgb(if option.enabled { t.text } else { t.disabled }))
                    .child(self.settings_picker_value(option.title.clone(), crate::ui_elided_label::Elide::Tail, cx)
                        .id("settings-picker-option-text")
                        .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into()))
                    .when(option.selected, |d| d.child(ui_style::glyph(Glyph::Check, CHECK_SIZE, t.accent)));
                list = list.child(self.settings_visual_action(option_id, &option.title, Role::RadioButton,
                    SettingsActionState::MenuChoice(option.selected), option.enabled, row, move |host, cx| {
                        if host.tabs.get(host.active).is_none_or(|tab| tab.session.id != session) || host.settings_category(cx) != category { return; }
                        let Some(page) = weak.upgrade() else { return; };
                        if host.active_settings_presentation().is_none_or(|p| p.entity_id() != page.entity_id()) { return; }
                        if page.read(cx).picker_open != Some(id) || page.read(cx).picker_generation != generation { return; }
                        host.close_settings_picker(page, cx); run(host, cx);
                    }, cx));
                labels.push(option.title);
            }
        }
        let outside = page.clone();
        let scroll_keys = scroll.clone();
        let options = div().id(("settings-picker-panel", id)).relative().min_w_0().p(px(inset))
            .rounded(px(radius)).border_1()
            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.72)))
            .bg(ui_style::floating_material(&t))
            .shadow(ui_style::elevation::shadows(&t, ui_style::elevation::Elevation::Floating)).occlude()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(list.id(("settings-picker-options", generation)).max_h(px(height)).overflow_y_scroll().track_scroll(&scroll))
            .on_key_down(cx.listener(move |_, event: &KeyDownEvent, window, cx| {
                if event.is_held || event.keystroke.modifiers.control || event.keystroke.modifiers.alt || event.keystroke.modifiers.platform { return; }
                let step = match event.keystroke.key.as_str() { "up" => -1, "down" => 1, "home" => -2, "end" => 2, _ => return };
                if keys.is_empty() { return; }
                let at = keys.iter().position(|(_, focus, _)| focus.is_focused(window)).unwrap_or(0);
                let next = match step { -2 => 0, 2 => keys.len() - 1, -1 => (at + keys.len() - 1) % keys.len(), _ => (at + 1) % keys.len() };
                window.focus(&keys[next].1); scroll_keys.scroll_to_item(keys[next].2); window.refresh(); cx.stop_propagation();
            }))
            .on_mouse_down_out(cx.listener(move |host, event: &MouseDownEvent, _, cx| {
                let ui = outside.read(cx);
                if event.button == MouseButton::Left && ui.picker_open == Some(id)
                    && ui.picker_generation == generation
                    && !ui.picker_anchor.is_some_and(|anchor| anchor.contains(&event.position)) {
                    host.close_settings_picker(outside.clone(), cx);
                }
            }));
        let initial_index = ready.then(|| initial.and_then(|target| focus_handles.iter().skip(1).position(|(key, _)| *key == target))).flatten();
        let body = div().id(("settings-picker", id)).relative().w_full().min_w_0().child(trigger)
            .child(canvas(move |bounds, window, cx| {
                trigger_bounds.set(Some(bounds));
                if restore.read(cx).picker_open != Some(id) { return; }
                if restore.read(cx).picker_open == Some(id) && restore.read(cx).picker_anchor != Some(bounds) {
                    restore.update(cx, |ui, cx| { ui.picker_anchor = Some(bounds); cx.notify(); });
                }
                if !ready { return; }
                if let Some(target) = restore.read(cx).picker_focus {
                    if let Some((_, focus)) = focus_handles.iter().find(|(key, _)| *key == target) {
                        restore.update(cx, |ui, _| ui.picker_focus = None);
                        if Some(target) == initial {
                            if let Some(index) = initial_index { scroll.scroll_to_item(index); }
                        }
                        window.focus(focus);
                        window.request_animation_frame();
                    }
                }
            }, |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            .when(ready, |body| body.child(div().absolute().top_0().left_0().child(deferred(anchored().snap_to_window_with_margin(px(PICKER_EDGE))
                .anchor(if above { Corner::BottomLeft } else { Corner::TopLeft })
                .offset(point(px(0.), px(if above { -PICKER_GAP } else { d.control_height + PICKER_GAP })))
                .child(PickerMenu {
                    panel: options, labels, compact, decoration,
                    anchor_width,
                    font_size: px(d.field),
                    run: TextRun { len: 0, font: ui_style::font(&t), color: rgb(t.text).into(),
                        background_color: None, underline: None, strikethrough: None },
                })).with_priority(90))))
            .on_key_down(cx.listener(move |host, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && owner.read(cx).picker_open == Some(id) { host.close_settings_picker(owner.clone(), cx); cx.stop_propagation(); }
            }));
        body.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{picker_placement, picker_width};

    #[test]
    fn menus_fit_the_trigger_unless_the_actual_label_needs_more_room() {
        assert_eq!(picker_width(268., 243., 1100., false), 268.);
        assert_eq!(picker_width(268., 289., 1100., false), 289.);
        assert_eq!(picker_width(268., 420., 1100., false), 348.);
        assert_eq!(picker_width(420., 290., 1100., false), 420.);
        assert_eq!(picker_width(268., 420., 240., false), 224.);
        assert_eq!(picker_width(90., 420., 240., true), 224.);
    }

    #[test]
    fn small_lists_fit_below_and_tall_lists_use_the_larger_side() {
        assert_eq!(picker_placement(240., 90., 79.), (false, 79.));
        assert_eq!(picker_placement(152., 90., 162.), (true, 152.));
        assert_eq!(picker_placement(55., 90., 162.), (false, 90.));
    }
}
