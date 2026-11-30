//! One settings picker. Options provide existing commands; state is page-owned and transient.
use super::{appearance::{SettingsActionState, SettingsUi}, components::SettingsPickerOption};
use crate::{Browser, semantic, ui_catalog::Glyph, ui_style};
use fm_platform_windows::accessibility::Role;
use gpui::{prelude::*, *};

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
            .child(ui_style::glyph(Glyph::ChevronDown, d.field, t.muted).line_height(px(d.field)))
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
        let row_height = if compact { (d.field + 10.).max(25.) } else { d.control_height };
        let inset = if compact { 3. } else { 5. };
        let row_gap = if compact { 1. } else { 3. };
        let session = self.tabs[self.active].session.id; let category = self.settings_category(cx);
        let open = page.read(cx).picker_open == Some(id);
        let ui = page.read(cx);
        let generation = ui.picker_generation;
        let viewport = ui.preview_viewport;
        let scroll = ui.picker_scroll.clone();
        let maximum_height = if compact { (row_height + row_gap) * options.len().max(1) as f32 } else { (row_height * 7. + 8.).min(280.) };
        let (above, room) = ui.picker_anchor.map_or((false, maximum_height), |anchor| {
            let before = f32::from(anchor.top()) - 15.;
            let after = f32::from(viewport.height - anchor.bottom()) - 15.;
            if after < maximum_height && before > after { (true, before) } else { (false, after) }
        });
        let height = room.clamp(row_height, maximum_height);
        let initial = options.iter().find(|o| o.selected && o.enabled).or_else(|| options.iter().find(|o| o.enabled)).map(|o| o.id);
        let longest = options.iter().map(|o| o.title.chars().count()).max().unwrap_or(0);
        let width = if compact { (longest as f32 * d.field + 33.).max(94.) }
            else { (longest as f32 * d.field + 36.).clamp(184., 348.)
                .min((f32::from(viewport.width) - 16.).max(184.)) };
        let hint = current.to_owned(); let hint_theme = t.clone();
        let trigger_page = page.clone();
        let trigger = self.settings_visual_action(id, &format!("{label}：{current}"), Role::Button, SettingsActionState::Expanded(open), true,
            div().w_full().min_w_0().h(px(d.control_height)).px(px(d.card_gap)).rounded(px(crate::ui_style::CornerRadii::new(&t).control)).border_1().border_color(rgb(t.border))
                .bg(ui_style::surface(&t, t.panel)).flex().items_center().gap(px(d.card_gap / 2.))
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
                    else { ui.picker_generation = ui.picker_generation.wrapping_add(1); ui.picker_open = Some(id); ui.picker_focus = initial; ui.picker_anchor = None; ui.picker_scroll = ScrollHandle::new(); }
                    cx.notify();
                });
            }, cx);
        let restore = page.clone(); let owner = page.clone();
        let mut focus_handles = vec![(id, self.semantic_focus(id, cx))];
        let mut list = div().w_full().min_w_0().flex().flex_col().gap(px(row_gap));
        let mut keys = Vec::new();
        if open {
            for (index, option) in options.into_iter().enumerate() {
                let option_id = option.id; let option_focus = self.semantic_focus(option_id, cx);
                focus_handles.push((option_id, option_focus.clone()));
                if option.enabled { keys.push((option_id, option_focus, index)); }
                let weak = page.downgrade(); let run = option.run;
                let hint = option.title.clone(); let hint_theme = t.clone();
                let row = ui_style::choice_card(&t, ui_style::ChoiceCardState { selected: option.selected, enabled: option.enabled })
                    .w_full().min_w_0().min_h(px(row_height)).px(px(8.)).py(px(if compact { 1. } else { 4. })).rounded(px(crate::ui_style::CornerRadii::new(&t).row)).flex().items_center().gap(px(8.))
                    .font_weight(FontWeight::NORMAL).text_color(rgb(if option.enabled { t.text } else { t.disabled }))
                    .child(self.settings_picker_value(option.title.clone(), crate::ui_elided_label::Elide::Tail, cx)
                        .id("settings-picker-option-text")
                        .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into()))
                    .when(option.selected, |d| d.child(ui_style::glyph(Glyph::Check, 14., t.accent)));
                list = list.child(self.settings_visual_action(option_id, &option.title, Role::RadioButton,
                    SettingsActionState::Checked(option.selected), option.enabled, row, move |host, cx| {
                        if host.tabs.get(host.active).is_none_or(|tab| tab.session.id != session) || host.settings_category(cx) != category { return; }
                        let Some(page) = weak.upgrade() else { return; };
                        if host.active_settings_presentation().is_none_or(|p| p.entity_id() != page.entity_id()) { return; }
                        if page.read(cx).picker_open != Some(id) || page.read(cx).picker_generation != generation { return; }
                        host.close_settings_picker(page, cx); run(host, cx);
                    }, cx));
            }
        }
        let outside = page.clone();
        let scroll_keys = scroll.clone();
        let options = div().id(("settings-picker-panel", id)).relative().w(px(width)).min_w_0().p(px(inset))
            .rounded(px(crate::ui_style::CornerRadii::new(&t).surface)).border_1().border_color(rgb(t.border))
            .bg(rgb(t.panel)).shadow_md().occlude()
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
        let initial_index = open.then(|| initial.and_then(|target| focus_handles.iter().skip(1).position(|(key, _)| *key == target))).flatten();
        let body = div().id(("settings-picker", id)).relative().w_full().min_w_0().child(trigger)
            .child(canvas(move |bounds, window, cx| {
                if restore.read(cx).picker_open == Some(id) && restore.read(cx).picker_anchor != Some(bounds) {
                    restore.update(cx, |ui, cx| { ui.picker_anchor = Some(bounds); cx.notify(); });
                }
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
            .when(open, |body| body.child(div().absolute().top_0().left_0().child(deferred(anchored().snap_to_window_with_margin(px(8.))
                .anchor(if above { Corner::BottomLeft } else { Corner::TopLeft })
                .offset(point(px(0.), px(if above { -5. } else { d.control_height + 5. })))
                .child(options)).with_priority(90))))
            .on_key_down(cx.listener(move |host, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && owner.read(cx).picker_open == Some(id) { host.close_settings_picker(owner.clone(), cx); cx.stop_propagation(); }
            }));
        body.into_any_element()
    }
}
