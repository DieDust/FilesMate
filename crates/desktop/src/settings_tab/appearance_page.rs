use crate::{Browser, semantic, ui_icons, ui_style};
use fm_contracts::{Skin, skin::Color};
use fm_settings::localization::tr;
use gpui::{prelude::*, *};
use crate::shared_preferences::skin_editor::theme_policy::ThemePolicy;
use super::{appearance::{SettingsUi, SettingsActionState}, design::Design};

mod scene;

impl Browser {
    fn settings_color_picker_button(&self, page: Entity<SettingsUi>, cx: &mut Context<Self>) -> AnyElement {
        let enabled = !page.read(cx).color_picker_open;
        self.settings_button(53835, fm_settings::localization::tr("调色盘…"), enabled, move |host, cx| {
            if page.read(cx).color_picker_open { return; }
            page.update(cx, |ui, cx| { ui.color_picker_open = true; cx.notify(); });
            let mode = host.theme.read(cx).skin;
            let before = Color::new(host.theme.read(cx).accent).expect("theme RGB");
            let task = crate::shared_preferences::skin_editor::picker::open(before, host.theme.clone(), cx);
            let page = page.clone();
            cx.spawn(async move |host, cx| {
                let result = task.await;
                let _ = host.update(cx, |host, cx| {
                    page.update(cx, |ui, cx| { ui.color_picker_open = false; cx.notify(); });
                    host.preferences.update(cx, |state, cx| {
                        let result = match result {
                            Ok(Some(color)) => state.change_skin_accent(mode, color, cx),
                            Ok(None) => Ok(()), Err(error) => Err(error),
                        };
                        if let Err(error) = result { state.notice = error; cx.notify(); }
                    });
                });
            }).detach();
        }, cx)
    }
    pub(crate) fn render_settings_appearance_page(&self, width: f32, state: Entity<SettingsUi>, frame: &semantic::Frame, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        let p = &self.preferences.read(cx).prefs;
        let (scale, reduce_motion, folder_animation) = (p.ui_scale_percent, p.reduce_motion, p.folder_transition_animation);
        let light = p.theme_for_mode(Skin::Light, t.revision);
        let dark = p.theme_for_mode(Skin::Dark, t.revision);
        let li = d.panel(width).content;
        let gap = d.card_gap;
        let option_gap = gap / 2.;
        let options = [
            (52360, Some(Skin::Light), fm_settings::localization::tr("浅色")),
            (52361, Some(Skin::Dark), fm_settings::localization::tr("深色")),
            (53800, None, fm_settings::localization::tr("跟随系统")),
        ];
        let theme_width = d.theme_tile(li);
        let mode_swatch_width = (theme_width * 0.31).clamp(28., 44.);
        let policy = self.preferences.read(cx).theme_policy();
        let selected = match policy {
            ThemePolicy::Fixed(Skin::Light) => 52360,
            ThemePolicy::Fixed(Skin::Dark) => 52361,
            ThemePolicy::Fixed(Skin::Forest) => 52362,
            ThemePolicy::System => 53800,
        };
        let themes = ui_style::ChoiceGroup::new("appearance-themes", Some(selected), &t);
        let mut theme_tiles = div().w(px(li)).min_w_0().flex_none()
            .flex().flex_row().flex_wrap().gap(px(option_gap));
        let longest = options.iter().map(|(_, _, label)|
            self.settings_text_width(label, d.field, FontWeight::SEMIBOLD, window, cx))
            .fold(0., f32::max);
        // Keep the three choices visually aligned when space is tight.
        let swatch_width = mode_swatch_width.min(theme_width - longest - d.card_gap * 1.5 - 2.);
        for (id, skin, label) in options {
            let target = skin.map_or(ThemePolicy::System, ThemePolicy::Fixed);
            let swatch = (swatch_width >= 28.).then(|| {
                let left = if skin == Some(Skin::Dark) { &dark } else { &light };
                scene::palette(left, skin.is_none().then_some(&dark), swatch_width, d)
            });
            let body = self.appearance_option(
                theme_width, policy == target, true, label, swatch, cx,
            );
            theme_tiles = theme_tiles.child(themes.item(id, self.settings_visual_action(id, label,
                fm_platform_windows::accessibility::Role::RadioButton,
                SettingsActionState::Checked(policy == target), true, body, move |s, cx| {
                    s.preferences.update(cx, |state, cx| {
                        state.set_theme_policy(target, cx);
                    });
                }, cx)));
        }
        let mut settings = div().w(px(li)).min_w_0().flex_none().flex().flex_col().gap(px(d.card_gap))
            .child(self.settings_keyboard_choices(vec![52360, 52361, 53800], themes.finish(theme_tiles), cx));
        if policy == ThemePolicy::Fixed(Skin::Forest) {
            settings = settings.child(self.settings_note(fm_settings::localization::tr("当前使用保留的森林主题。"), cx));
        }
        let color_layout = d.color_preview(li);
        let controls_width = color_layout.controls;
        let skin = self.appearance_skin_choices(controls_width, state.clone(), cx);
        let accents = [0x159a74,0x00a875,0x17a398,0x008b8b,0x2274a5,0x3867d6,0x575fcf,0x8854d0,
            0xb339b3,0xd35484,0xc44536,0xdc6b32,0xd49b22,0x899b32,0x5b8c5a,0x527a78,
            0x364b5e,0x586b7a,fm_settings::skin::builtin_skins::gray_accent(t.skin),0x8d6e63,0xb07d62,0x8b5e83,0x6f78a4,0x477f6a];
        let min_swatch_size = d.control_height.min(controls_width);
        let swatch_gap = (gap / 2.).min(min_swatch_size / 2.);
        let swatch_columns = [8, 6, 4, 3, 2, 1].into_iter()
            .find(|&columns| (min_swatch_size + swatch_gap) * columns as f32 - swatch_gap <= controls_width)
            .unwrap_or(1);
        let row_gaps = swatch_gap * (swatch_columns - 1) as f32;
        let swatch_size = min_swatch_size;
        let swatch_radius = ui_style::Metrics::new(&t).control_radius.min(swatch_size / 4.);
        let swatch_width = swatch_size * swatch_columns as f32 + row_gaps;
        let mut swatches = div().w(px(swatch_width)).min_w_0().flex_none().flex().flex_col().gap(px(swatch_gap));
        for (row_index, row) in accents.chunks(swatch_columns).enumerate() {
            let cells = row.iter().copied().enumerate().map(|(column, color)| {
                let i = row_index * swatch_columns + column;
                let label = fm_settings::localization::format("强调色 #{color:06X}", &[("color:06X", format!("{:06X}", color))]);
                let selected = t.accent == color;
                let skin = t.skin;
                self.settings_visual_action(53810 + i as u64, &label, fm_platform_windows::accessibility::Role::RadioButton,
                    SettingsActionState::Checked(selected), true,
                    div().size(px(swatch_size)).flex_none().p(px(gap / 12.)).rounded(px(swatch_radius)).border_1()
                        .border_color(if selected { rgb(t.focus).into() } else { transparent_black() })
                        .child(div().size_full().rounded(px(crate::ui_style::inset_radius(swatch_radius, 1. + gap / 12.))).bg(rgb(color))),
                    move |s, cx| { s.preferences.update(cx, |state, cx| {
                        if let Err(error) = state.change_skin_accent(skin, Color::new(color).expect("RGB palette"), cx) {
                            state.notice = error; cx.notify();
                        }
                    }); }, cx)
            });
            swatches = swatches.child(div().w(px(swatch_width)).min_w_0().flex_none().flex().gap(px(swatch_gap)).children(cells));
        }
        let scale_label = |percent| if percent == 100 { tr("ui.scale.default").to_owned() } else { format!("{percent}%") };
        let scale_writable = self.preferences.read(cx).sidebar_writable();
        let scale_options = [100_u16, 125, 150, 200].into_iter().enumerate().map(|(index, percent)| {
            super::components::SettingsPickerOption {
                id: 58761 + index as u64,
                title: scale_label(percent),
                selected: scale == percent,
                enabled: scale_writable,
                run: std::rc::Rc::new(move |s, cx| s.preferences.update(cx, |state, cx| {
                    if state.sidebar_writable() { state.change(|p| p.ui_scale_percent = percent, cx); }
                })),
            }
        }).collect();
        let scale_control = self.settings_picker(58760, tr("ui.scale.title"), &scale_label(scale),
            scale_options, state.clone(), cx);
        let scale_anchor = super::settings_search::APPLICATION_SCALE;
        let application_scale = self.settings_inline_row_sized(
            fm_settings::localization::tr("ui.scale.title"),
            fm_settings::localization::tr("缩放快捷键 · Ctrl+Alt+0 重置"),
            li, d.field * 13., scale_control, cx,
        ).id(scale_anchor);
        let application_scale = self.settings_search_reveal(scale_anchor, application_scale, cx);
        let font_fields = self.settings_font_fields(li, frame, cx);
        let icons = self.appearance_icon_samples(li, window, cx);
        let accent = div().w_full().min_w_0().flex().flex_row().flex_wrap().items_center()
            .gap(px(gap))
            .child(self.settings_subtitle(tr("强调色"), cx).flex_none())
            .child(self.settings_color_picker_button(state.clone(), cx));
        let palette = div().w(px(controls_width)).min_w_0().flex_none().flex().flex_col().gap(px(gap))
            .child(skin)
            .child(div().w_full().min_w_0().flex().flex_col().gap(px(gap / 2.))
                .child(accent)
                .child(self.settings_keyboard_choices((53810..53834).collect(), swatches, cx)));
        settings = settings.child(self.settings_divider(cx))
            .child(div().w_full().min_w_0().flex().items_start().gap(px(gap))
                .when(!color_layout.inline, |body| body.flex_col())
                .child(palette)
                .child(scene::style_sample(&t, color_layout.preview, color_layout.inline, d)));
        let material_studio = self.render_window_material_studio(li, state.clone(), frame, window, cx);
        let motion = self.settings_toggle(52363, fm_settings::localization::tr("减少动态效果"), reduce_motion,
            |s, cx| { s.preferences.update(cx, |state, cx| state.change(|p| p.reduce_motion = !p.reduce_motion, cx)); }, cx);
        let animations = self.settings_inline_row_sized(fm_settings::localization::tr("减少动态效果"), "", li, d.toggle_width, motion, cx);
        let animations = self.settings_search_reveal(super::settings_search::REDUCE_MOTION,
            animations.id(super::settings_search::REDUCE_MOTION), cx);
        let folder_motion = self.settings_toggle(52364, tr("ui.folder_transition.title"), folder_animation,
            |s, cx| s.preferences.update(cx, |state, cx| state.change(
                |p| p.folder_transition_animation = !p.folder_transition_animation, cx)), cx);
        let folder_motion = self.settings_inline_row_sized(tr("ui.folder_transition.title"),
            "", li, d.toggle_width, folder_motion, cx)
            .id(super::settings_search::FOLDER_TRANSITION);
        let folder_motion = self.settings_search_reveal(super::settings_search::FOLDER_TRANSITION, folder_motion, cx);
        let reset = self.settings_button(53845, fm_settings::localization::tr("恢复字体与效果默认值"), true, |s, cx| {
            let defaults = fm_settings::Preferences::default();
            s.close_font_picker(cx);
            s.preferences.update(cx, |state, cx| state.change(|p| {
                p.ui_scale_percent = defaults.ui_scale_percent;
                p.font = defaults.font; p.name_size = defaults.name_size; p.details_size = defaults.details_size;
                p.reduce_motion = defaults.reduce_motion;
                p.folder_transition_animation = defaults.folder_transition_animation;
                p.background_opacity = defaults.background_opacity;
                p.extensions.remove(fm_settings::runtime_preferences::WINDOW_MATERIAL);
                p.use_system_file_icons = defaults.use_system_file_icons;
                p.explorer_system_file_icons = defaults.explorer_system_file_icons;
            }, cx));
            s.sync_font_settings(cx);
        }, cx);
        let interface = div().w_full().min_w_0().flex().flex_col().gap(px(gap / 2.))
            .child(application_scale)
            .child(self.settings_divider(cx))
            .child(icons)
            .child(self.settings_divider(cx))
            .child(animations)
            .child(self.settings_divider(cx))
            .child(folder_motion);
        let dismiss = state.clone();
        self.settings_sections(cx).id("settings-appearance-body")
            .child(self.settings_card_with_icon("settings-appearance", tr("主题"), Some(crate::ui_catalog::Glyph::Palette), width, settings, cx))
            .child(self.settings_card_with_icon("settings-interface", tr("界面"), Some(crate::ui_catalog::Glyph::View), width, interface, cx))
            .child(self.settings_card("settings-font", tr("字体与字号"), width, font_fields, cx))
            .child(self.settings_card_with_icon("settings-material", tr("窗口材质"), Some(crate::ui_catalog::Glyph::Layers), width, material_studio, cx))
            .child(div().w_full().min_w_0().flex().justify_end().child(reset))
            .on_click(cx.listener(move |_, _, _, cx| dismiss.update(cx, |ui, cx| { ui.dismiss_picker(false); cx.notify(); })))
            .into_any_element()
    }

    fn appearance_option(&self, width: f32, selected: bool, enabled: bool, label: &str,
        scene: Option<Div>, cx: &App) -> Div {
        let t = self.theme.read(cx);
        let d = self.settings_design(cx);
        let m = ui_style::Metrics::new(t);
        let hint = label.to_owned();
        let hint_theme = t.clone();
        let title = div().id("appearance-option-label")
            .max_w_full().min_w_0().flex_1().truncate()
            .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
            .line_height(relative(1.35))
            .tooltip(move |_, cx| {
                cx.new(|_| ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into()
            })
            .text_size(px(d.field)).child(label.to_owned());
        ui_style::choice_group_card(t, ui_style::ChoiceCardState { selected, enabled })
            .w(px(width.max(0.))).max_w_full().min_w_0().min_h(px(d.control_height + d.card_gap)).flex_none()
            .px(px(d.card_gap * 0.65)).rounded(px(m.control_radius)).flex().flex_row().items_center()
            .gap(px(d.card_gap / 2.)).children(scene).child(title)
    }

    fn appearance_skin_choices(&self, width: f32, page: Entity<SettingsUi>, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.preferences.read(cx).prefs;
        let d = self.settings_design(cx);
        use fm_settings::skin::builtin_skins;
        let selected_builtin = builtin_skins::active(p);
        // A color edit creates a real, unsaved document. Keep it available when
        // the user temporarily selects Original or a saved skin.
        if let Some(document) = p.custom_skin.as_ref().filter(|document|
            page.read(cx).unsaved_skin.as_ref() != Some(*document)
                && builtin_skins::identify_document(document).is_none()
                && !p.skin_library.entries.iter().any(|entry| &entry.document == *document)).cloned() {
            page.update(cx, |ui, _| ui.unsaved_skin = Some(document));
        }
        let p = &self.preferences.read(cx).prefs;
        let draft = page.read(cx).unsaved_skin.clone().filter(|document|
            builtin_skins::identify_document(document).is_none()
                && !p.skin_library.entries.iter().any(|entry| &entry.document == document));
        let draft_label = draft.as_ref().map(|document|
            format!("{} · {}", fm_settings::localization::tr("自定义皮肤"), document.name));
        let current = if let Some(builtin) = builtin_skins::list().iter().find(|entry| Some(entry.id) == selected_builtin) {
            fm_settings::localization::tr(builtin.name).to_owned()
        } else if let Some(entry) = p.skin_library.entries.iter().find(|entry| p.custom_skin.as_ref() == Some(&entry.document)) {
            entry.document.name.clone()
        } else { draft_label.clone().unwrap_or_else(|| p.export_skin().name) };
        let selected_saved = if selected_builtin.is_none() {
            p.skin_library.entries.iter().position(|entry| p.custom_skin.as_ref() == Some(&entry.document))
        } else { None };
        let mut options = Vec::new();
        for (index, builtin) in fm_settings::skin::builtin_skins::list().iter().enumerate() {
            let id = builtin.id;
            options.push(super::components::SettingsPickerOption { id: 53850 + index as u64, title: fm_settings::localization::tr(builtin.name).to_owned(), selected: selected_builtin == Some(id), enabled: true,
                run: std::rc::Rc::new(move |host, cx| host.preferences.update(cx, |state, cx| {
                    if let Err(error) = state.select_builtin_skin(id, cx) { state.notice = error; cx.notify(); }
                })) });
        }
        // Keep the edited document as a recoverable choice after switching away.
        // While its preset is active, only the preset should be shown as selected.
        if let Some(document) = draft.filter(|document|
            selected_builtin.is_none() || p.custom_skin.as_ref() != Some(document)) {
            options.push(super::components::SettingsPickerOption { id: 53849,
                title: draft_label.expect("draft label"), selected: p.custom_skin.as_ref() == Some(&document), enabled: true,
                run: std::rc::Rc::new(move |host, cx| host.preferences.update(cx, |state, cx| {
                    if let Err(error) = state.commit_skin(Some(document.clone()), cx) { state.notice = error; cx.notify(); }
                })) });
        }
        for (index, entry) in p.skin_library.entries.iter().enumerate() {
            let id = entry.id;
            options.push(super::components::SettingsPickerOption { id: 53860 + index as u64, title: entry.document.name.clone(), selected: selected_saved == Some(index), enabled: true,
                run: std::rc::Rc::new(move |host, cx| host.preferences.update(cx, |state, cx| {
                    if let Err(error) = state.select_saved_skin(id, cx) { state.notice = error; cx.notify(); }
                })) });
        }
        let t = self.theme.read(cx).clone();
        let tile_gap = d.card_gap * 0.6;
        let columns = if width >= 256. { 3. } else if width >= 170. { 2. } else { 1. };
        let tile_w = ((width - tile_gap * (columns - 1.)) / columns).floor().max(72.);
        let label_w = (tile_w - 14.).max(24.);
        let mut skin_cards = div().w(px(width)).max_w_full().min_w_0().flex_none()
            .flex().flex_row().flex_wrap().gap(px(tile_gap));
        for (index, builtin) in builtin_skins::list().iter().enumerate() {
            let id = builtin.id;
            let doc = builtin_skins::document(id);
            let palette = doc.palette(t.skin);
            let active = selected_builtin == Some(id);
            let label = tr(builtin.name);
            let card = ui_style::choice_card(&t, ui_style::ChoiceCardState { selected: active, enabled: true })
                .w(px(tile_w))
                .min_w_0()
                .flex_none()
                .p(px(6.))
                .rounded(px(8.))
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(super::skins_entry::skin_preview_thumbnail(palette, 40.))
                .child(
                    div()
                        .w(px(label_w))
                        .min_w_0()
                        .flex_none()
                        .text_size(px(d.description - 0.5))
                        .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                        .text_color(rgb(if active { t.accent } else { t.text }))
                        .child(crate::ui_elided_label::label(
                            label,
                            d.description - 0.5,
                            crate::ui_elided_label::Elide::Tail,
                        )),
                );
            skin_cards = skin_cards.child(self.settings_visual_action(
                53870 + index as u64,
                label,
                fm_platform_windows::accessibility::Role::RadioButton,
                SettingsActionState::Checked(active),
                true,
                card,
                move |host, cx| {
                    host.preferences.update(cx, |state, cx| {
                        if let Err(error) = state.select_builtin_skin(id, cx) {
                            state.notice = error;
                            cx.notify();
                        }
                    });
                },
                cx,
            ));
        }
        let picker = self.settings_picker(53848, fm_settings::localization::tr("当前皮肤"), &current, options, page.clone(), cx);
        let editor_page = page.clone();
        let editor = self.settings_button(53844, fm_settings::localization::tr("编辑配色"), true,
            move |host, cx| host.open_settings_skin_editor(editor_page.clone(), cx), cx);
        let import_page = page.clone();
        let import = self.settings_button(53846, fm_settings::localization::tr("导入 JSON…"), true,
            move |host, cx| host.appearance_skin_io(import_page.clone(), true, cx), cx);
        let export = self.settings_button(53847, fm_settings::localization::tr("导出 JSON…"), true,
            move |host, cx| host.appearance_skin_io(page.clone(), false, cx), cx);
        div().w(px(width)).min_w_0().flex_none().flex().flex_col().gap(px(d.card_gap * 0.75))
            .child(self.settings_subtitle(tr("皮肤"), cx))
            .child(skin_cards)
            .child(div().w(px(width)).max_w_full().min_w_0().flex_none()
                .flex().flex_row().flex_wrap().items_center().gap(px(d.card_gap / 2.))
                .child(div().w(px(width.min(168.))).min_w_0().flex_none().child(picker))
                .children([editor, import, export].into_iter().map(|button|
                    div().min_w_0().max_w_full().flex_none().child(button))))
            .into_any_element()
    }

    fn appearance_skin_io(&mut self, page: Entity<SettingsUi>, import: bool, cx: &mut Context<Self>) {
        self.open_settings_skin_editor(page.clone(), cx);
        if let Some(editor) = page.read(cx).skin_editor.clone() {
            editor.update(cx, |editor, cx| editor.overview_json_dialog(import, cx));
        }
    }

    fn appearance_icon_samples(&self, width: f32, window: &Window, cx: &mut Context<Self>) -> Div {
        let d = self.settings_design(cx);
        let use_system = self.preferences.read(cx).prefs.effective_system_file_icons();
        let available = ui_icons::system::available();
        let sample_gap = d.card_gap / 2.;
        let side = 18.;
        let preview_width = side * 3. + sample_gap * 2.;
        let mut actions_width = sample_gap;
        let active = if use_system { 799811 } else { 799810 };
        let group = ui_style::ChoiceGroup::new("appearance-file-icons", Some(active), self.theme.read(cx));
        let mut choices = div().w_full().min_w_0().flex().flex_row().flex_wrap()
            .justify_end().gap(px(sample_gap));
        for (id, label, system) in [(799811, tr("系统图标"), true), (799810, tr("FilesMate 图标"), false)] {
            let selected = system == use_system;
            let enabled = !system || available;
            let label_width = self.settings_text_width(label, d.field, FontWeight::SEMIBOLD, window, cx);
            let option_width = (label_width + preview_width + sample_gap * 4. + 2.).min(width);
            actions_width += option_width;
            let show_icons = option_width >= label_width + preview_width + sample_gap * 3. + 2.;
            let sample = show_icons.then(|| div().w(px(preview_width)).flex_none()
                .flex().flex_row().items_center().gap(px(sample_gap))
                .children([( "", true), ("sample.docx", false), ("sample.png", false)]
                    .into_iter().map(|(name, directory)| {
                        if system { ui_icons::system_file_icon(name, directory, side) }
                        else { ui_icons::bundled_file_icon(name, directory, side) }
                    })));
            let body = self.appearance_option(option_width, selected, enabled, label, sample, cx);
            choices = choices.child(group.item(id, self.settings_visual_action(id, label,
                fm_platform_windows::accessibility::Role::RadioButton,
                SettingsActionState::Checked(selected), enabled, body, move |host, cx| {
                    host.preferences.update(cx, |state, cx| state.change(|p| p.set_system_file_icons(system), cx));
                }, cx)));
        }
        let control = self.settings_keyboard_choices(vec![799811, 799810], group.finish(choices), cx);
        self.settings_content_row(tr("文件图标"), if available { "" } else { tr("系统图标暂不可用。") },
            width, actions_width.min(width), control.into_any_element(), cx)
    }

    fn settings_font_fields(&self, width: f32, frame: &semantic::Frame, cx: &mut Context<Self>) -> Div {
        let fields = [
            (crate::font_picker::FontField::Family, fm_settings::localization::tr("字体")),
            (crate::font_picker::FontField::NameSize, fm_settings::localization::tr("字号")),
            (crate::font_picker::FontField::DetailsSize, fm_settings::localization::tr("详情字号")),
        ];
        let mut rows = div().w_full().min_w_0().flex().flex_col().gap(px(self.settings_design(cx).card_gap / 2.));
        for (kind, label) in fields {
            let control = self.font_selector_control(kind, frame, cx);
            rows = rows.child(self.settings_inline_row_sized(label, "", width, 240., control, cx));
        }
        rows
    }
}
