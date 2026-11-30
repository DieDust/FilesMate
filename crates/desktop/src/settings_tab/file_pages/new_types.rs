use super::SettingsUi;
use crate::{Browser, semantic, shared_preferences, ui_catalog::Glyph, ui_icons, ui_style};
use crate::settings_tab::appearance::SettingsActionState;
use fm_contracts::{NewFileFormat, TextBuffer};
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::{format as localize, tr};
use fm_settings::new_file_types::{NewFileCatalog, NewFileSettingsAction};
use gpui::{prelude::*, *};

const CUSTOM_TILE_ID: u64 = (1 << 44) + 53_500;
const EXTENSION_INPUT_ID: u64 = 53_440;
const ADD_TYPE_ID: u64 = 53_441;

impl SettingsUi {
    pub(in crate::settings_tab) fn add_new_file_extension(
        &mut self,
        preferences: &Entity<shared_preferences::State>,
        cx: &mut Context<Self>,
    ) {
        let field = self.new_type_extension.read(cx);
        if field.buffer.marked.is_some() || field.buffer.text.trim().is_empty() {
            return;
        }
        let value = field.buffer.text.clone();
        let result = preferences.update(cx, |state, cx| {
            let mut catalog = state.prefs.new_file_types.clone();
            catalog.add_custom(&value)?;
            let revision = state.revision;
            state.change(|prefs| prefs.new_file_types = catalog, cx);
            if state.revision == revision {
                return Err(tr("暂时无法修改设置").into());
            }
            Ok(())
        });
        self.new_type_error = result.err().map(|error| (value, error));
        if self.new_type_error.is_none() {
            self.new_type_extension.update(cx, |field, cx| {
                field.buffer = TextBuffer::default();
                cx.notify();
            });
        }
        cx.notify();
    }
}

impl Browser {
    fn change_new_types(
        &self,
        edit: impl FnOnce(&mut NewFileCatalog) -> Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        self.preferences.update(cx, |state, cx| {
            let mut catalog = state.prefs.new_file_types.clone();
            match edit(&mut catalog) {
                Ok(()) => state.change(|prefs| prefs.new_file_types = catalog, cx),
                Err(error) => { state.notice = error; cx.notify(); }
            }
        });
    }

    pub(super) fn render_new_file_types(
        &self,
        width: f32,
        page: Entity<SettingsUi>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        let icon_size = 16.;
        let padding = 8.;
        let gap = d.card_gap / 2.;
        let catalog = self.preferences.read(cx).prefs.new_file_types.clone();
        let short_labels = [tr("文件夹"), "TXT", "Word", "Excel", "PowerPoint",
            "Markdown", "CSV", "RTF", "HTML", "JSON"];
        let builtins = NewFileFormat::ALL.into_iter().zip(short_labels).enumerate().map(|(index, (format, label))| {
            let enabled = catalog.entries().iter().any(|item| item.format == format && item.enabled);
            (53500 + index as u64, format, label.to_owned(), enabled)
        });
        let custom = catalog.entries().iter()
            .filter(|item| matches!(item.format, NewFileFormat::Custom(_))).enumerate().map(|(index, item)|
                (CUSTOM_TILE_ID + index as u64, item.format.clone(),
                    crate::new_file_formats::format_label(&item.format), item.enabled));
        let tiles = div().w(px(width)).min_w_0().flex().flex_wrap().items_start().gap(px(gap))
            .children(builtins.chain(custom).map(|(id, format, label, enabled)| {
                let description = crate::new_file_formats::format_label(&format);
                let custom = matches!(format, NewFileFormat::Custom(_));
                let label_width = self.settings_text_width(&label, d.field, FontWeight::MEDIUM, window, cx);
                let remove_width = if custom { d.control_height + gap } else { 0. };
                let chip_width = (label_width + padding * 2. + icon_size + gap + 2. + remove_width).min(width);
                let body = ui_style::choice_card(&t, ui_style::ChoiceCardState { selected: enabled, enabled: true })
                    .w_full().min_w_0().h(px(d.control_height)).px(px(padding))
                    .flex().items_center().gap(px(gap))
                    .child(div().size(px(icon_size)).flex_none()
                        .child(ui_icons::file_icon(&format.default_name(), format == NewFileFormat::Folder, icon_size)))
                    .child(div().flex_1().min_w_0().text_size(px(d.field)).font_weight(FontWeight::MEDIUM)
                        .line_height(relative(1.35)).truncate().child(label));
                let toggle = format.clone();
                let card = self.settings_visual_action(id, &description, Role::CheckBox,
                    SettingsActionState::Checked(enabled), true, body, move |host, cx| {
                        host.change_new_types(|catalog| {
                            let format = toggle.clone();
                            let action = catalog.entries().iter().find(|item| item.format == format)
                                .map_or_else(|| NewFileSettingsAction::Add(format.clone()),
                                    |item| NewFileSettingsAction::SetEnabled(format.clone(), !item.enabled));
                            catalog.apply(action)
                        }, cx);
                    }, cx);
                div().w(px(chip_width)).max_w_full().min_w_0().flex_none().flex().items_center()
                    .gap(px(gap)).child(div().flex_1().min_w_0().child(card))
                    .when(custom, |tile| {
                        let label = localize("移除{type}", &[("type", description)]);
                        let remove = self.settings_visual_action(id + 100, &label, Role::Button,
                            SettingsActionState::Checked(false), true,
                            div().size(px(d.control_height)).flex_none().flex().items_center().justify_center()
                                .rounded(px(ui_style::CornerRadii::new(&t).control))
                                .child(ui_style::glyph(Glyph::Close, 10., t.muted)),
                            move |host, cx| host.change_new_types(|catalog|
                                catalog.apply(NewFileSettingsAction::Remove(format.clone())), cx), cx);
                        tile.child(remove)
                    })
            }));
        let state = page.read(cx);
        let input = state.new_type_extension.clone();
        let text = input.read(cx).buffer.text.clone();
        let error = state.new_type_error.as_ref().filter(|(attempt, _)| attempt == &text)
            .map(|(_, error)| error.clone());
        let ready = !text.trim().is_empty() && input.read(cx).buffer.marked.is_none();
        input.update(cx, |field, _| field.set_placeholder(tr("扩展名，例如 .yaml")));
        let field = semantic::element(input.clone(), EXTENSION_INPUT_ID, 1, Role::TextInput,
            tr("扩展名"), Some(semantic::Route::InputEntity(input.clone())),
            Some(input.read(cx).focus.clone()), self.accessibility_frame.as_ref().expect("settings frame"))
            .value(text);
        let preferences = self.preferences.clone();
        let add = self.settings_button(ADD_TYPE_ID, tr("添加类型"), ready,
            move |_, cx| page.update(cx, |ui, cx| ui.add_new_file_extension(&preferences, cx)), cx);
        let input_width = width.min(348.);
        div().w_full().min_w_0().flex().flex_col().gap(px(d.card_gap))
            .child(tiles)
            .child(div().w(px(input_width)).max_w_full().min_w_0().flex().gap(px(gap))
                .when(input_width >= 220., |row| row.items_center())
                .when(input_width < 220., |row| row.flex_col().items_start())
                .child(div().min_w_0()
                    .when(input_width >= 220., |input| input.flex_1())
                    .when(input_width < 220., |input| input.w_full())
                    .child(field))
                .child(div().min_w_0().max_w_full().flex_none().child(add)))
            .when_some(error, |group, error| group.child(self.settings_note(&error, cx).text_color(rgb(t.danger))))
    }
}
