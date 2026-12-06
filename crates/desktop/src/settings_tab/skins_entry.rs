//! Host lifetime and entry wiring only. Drafts and persistence belong to the skin owner.
use crate::{Browser, semantic};
use crate::shared_preferences::skin_editor::{EditorClosed, SkinEditor};
use super::{appearance::SettingsUi, category::Category};
use gpui::{prelude::*, *};
pub(super) fn skin_preview_thumbnail(palette: &fm_contracts::skin::Palette, height: f32) -> Div {
    let window = palette.window.rgb();
    let panel = palette.panel.rgb();
    let sidebar = palette.sidebar_color().rgb();
    let border = palette.border.rgb();
    let selected = palette.selected.rgb();
    let accent = palette.accent.rgb();
    let text = palette.text.rgb();
    let muted = palette.secondary_text.rgb();
    div()
        .w_full()
        .h(px(height))
        .rounded(px(6.))
        .overflow_hidden()
        .border_1()
        .border_color(rgb(crate::ui_style::blend(border, panel, 0.72)))
        .bg(rgb(window))
        .flex()
        .flex_col()
        // Mini titlebar with lifted active tab + top accent indicator + window dots
        .child(
            div()
                .h(px(12.))
                .w_full()
                .flex_none()
                .px(px(4.))
                .flex()
                .items_end()
                .justify_between()
                .child(
                    div()
                        .h(px(9.))
                        .w(px(28.))
                        .rounded_t(px(3.))
                        .bg(rgb(panel))
                        .flex()
                        .flex_col()
                        .items_center()
                        .pt(px(1.5))
                        .child(div().w(px(14.)).h(px(1.5)).rounded_full().bg(rgb(accent))),
                )
                .child(
                    div()
                        .h_full()
                        .flex()
                        .items_center()
                        .gap(px(2.5))
                        .child(div().size(px(3.5)).rounded_full().bg(rgb(crate::ui_style::blend(muted, window, 0.45))))
                        .child(div().size(px(3.5)).rounded_full().bg(rgb(crate::ui_style::blend(muted, window, 0.45))))
                        .child(div().size(px(3.5)).rounded_full().bg(rgb(crate::ui_style::blend(accent, window, 0.65)))),
                ),
        )
        // Mini workspace split: sidebar + main file panel
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .border_t_1()
                .border_color(rgb(crate::ui_style::blend(border, panel, 0.55)))
                .child(
                    div()
                        .w(relative(0.28))
                        .h_full()
                        .flex_none()
                        .bg(rgb(sidebar))
                        .border_r_1()
                        .border_color(rgb(crate::ui_style::blend(border, sidebar, 0.50)))
                        .p(px(4.))
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .w_full()
                                .h(px(5.))
                                .rounded(px(2.))
                                .bg(rgb(selected))
                                .flex()
                                .items_center()
                                .pl(px(1.5))
                                .child(div().w(px(2.)).h(px(3.)).rounded_full().bg(rgb(accent))),
                        )
                        .child(div().w(relative(0.75)).h(px(3.)).rounded_full().bg(rgb(crate::ui_style::blend(muted, sidebar, 0.35)))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .bg(rgb(panel))
                        .p(px(5.))
                        .flex()
                        .flex_col()
                        .justify_center()
                        .gap(px(4.))
                        .child(
                            div()
                                .w_full()
                                .h(px(8.))
                                .rounded(px(3.))
                                .bg(rgb(selected))
                                .px(px(4.))
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(div().size(px(4.)).rounded_full().bg(rgb(accent)))
                                .child(div().w(relative(0.55)).h(px(2.5)).rounded_full().bg(rgb(crate::ui_style::blend(text, selected, 0.65)))),
                        )
                        .child(
                            div()
                                .w(relative(0.78))
                                .h(px(2.5))
                                .ml(px(4.))
                                .rounded_full()
                                .bg(rgb(crate::ui_style::blend(muted, panel, 0.45))),
                        ),
                ),
        )
}

impl Browser {
    pub(crate) fn close_settings_skin_editors(&mut self, cx: &mut Context<Self>) {
        let pages: Vec<_> = self.tabs.iter().filter_map(|tab| tab.workspace_settings.as_ref()
            .map(|page| page.presentation.clone()).or_else(|| tab.legacy_settings_presentation.clone())).collect();
        for page in pages {
            page.update(cx, |ui, cx| {
                ui.skin_editor_subscription = None;
                ui.skin_refresh_subscriptions.clear();
                ui.skin_preview = None;
                if ui.skin_editor.take().is_some() { cx.notify(); }
            });
        }
    }
    pub(crate) fn open_settings_skin_editor(&mut self, page: Entity<SettingsUi>, cx: &mut Context<Self>) {
        if page.read(cx).skin_editor.is_some() { return; }
        page.update(cx, |ui, _| { ui.dismiss_picker(false); });
        self.close_font_picker(cx);
        let directory = self.settings_return_session.and_then(|id| self.tabs.iter().find(|tab| tab.session.id == id))
            .map(|tab| tab.session.directory.clone()).unwrap_or_else(|| self.root.clone());
        match SkinEditor::open_shared(self.preferences.clone(), directory, cx) {
            Ok(editor) => {
                let draft_theme = editor.read(cx).preview_theme();
                let preview = super::preview::PreviewState::new(draft_theme.clone(), cx);
                let refresh = vec![cx.observe(&draft_theme, |_, _, cx| cx.notify()),
                    cx.observe(&editor, |_, _, cx| cx.notify())];
                let target = page.downgrade();
                let subscription = cx.subscribe(&editor, move |host, _, _: &EditorClosed, cx| {
                    let _ = target.update(cx, |ui, cx| { ui.skin_editor_subscription = None; ui.skin_refresh_subscriptions.clear(); ui.skin_preview = None; ui.skin_editor = None; cx.notify(); });
                    host.set_settings_category(Category::Appearance.index(), cx);
                    host.accessibility_epoch += 1; cx.notify();
                });
                page.update(cx, |ui, cx| { ui.skin_editor = Some(editor); ui.skin_preview = Some(preview); ui.skin_refresh_subscriptions = refresh; ui.skin_editor_subscription = Some(subscription); cx.notify(); });
                self.accessibility_epoch += 1; cx.notify();
            }
            Err(error) => self.preferences.update(cx, |state, cx| { state.notice = error; cx.notify(); }),
        }
    }
    pub(crate) fn settings_skin_choices(&self, width: f32, page: Entity<SettingsUi>, cx: &mut Context<Self>) -> AnyElement {
        let p = self.preferences.read(cx).prefs.clone();
        let t = self.theme.read(cx).clone();
        let d = super::design::Design::standard();
        let tile = if width >= 360. * d.text_scale { (width - 24.) / 3. } else { width };
        let mut body = div().w_full().min_w_0().flex().flex_col().gap(px(12.));
        let mut cards = div().w_full().min_w_0().flex().flex_wrap().gap(px(12.));
        let selected_builtin = fm_settings::skin::builtin_skins::active(&p);
        for (index, builtin) in fm_settings::skin::builtin_skins::list().iter().enumerate() {
            let id = builtin.id;
            let document = fm_settings::skin::builtin_skins::document(id);
            let palette = document.palette(t.skin);
            let preview = skin_preview_thumbnail(palette, 64.);
            cards = cards.child(self.settings_selection_tile(53850 + index as u64,
                fm_settings::localization::tr(builtin.name), selected_builtin == Some(id), true, tile, preview,
                move |s, cx| { s.preferences.update(cx, |state, cx| {
                    if let Err(error) = state.select_builtin_skin(id, cx) { state.notice = error; cx.notify(); }
                }); }, cx));
        }
        for (index, entry) in p.skin_library.entries.iter().enumerate() {
            let id = entry.id;
            let palette = entry.document.palette(t.skin);
            let selected = selected_builtin.is_none() && p.custom_skin.as_ref() == Some(&entry.document);
            let preview = skin_preview_thumbnail(palette, 64.);
            cards = cards.child(self.settings_selection_tile(53860 + index as u64, &entry.document.name,
                selected, true, tile, preview, move |s, cx| {
                    s.preferences.update(cx, |state, cx| {
                        if let Err(error) = state.select_saved_skin(id, cx) { state.notice = error; cx.notify(); }
                    });
                }, cx));
        }
        body = body.child(cards).child(self.settings_button(53844, fm_settings::localization::tr("自定义皮肤…"), true,
            move |s, cx| s.open_settings_skin_editor(page.clone(), cx), cx));
        if selected_builtin.is_none() && p.custom_skin.is_some() && !p.skin_library.entries.iter().any(|entry| p.custom_skin.as_ref() == Some(&entry.document)) {
            body = body.child(self.settings_note(&fm_settings::localization::format("当前皮肤：{}", &[("0", format!("{}", p.export_skin().name))]), cx));
        }
        body.into_any_element()
    }
    pub(crate) fn render_settings_skin_preferences(&self, width: f32, page: Entity<SettingsUi>, cx: &mut Context<Self>) -> AnyElement {
        let choices = self.settings_skin_choices((width - 46.).max(0.), page, cx);
        let themes = self.settings_theme_tiles(width, cx);
        div().w_full().min_w_0().flex().flex_col().gap(px(16.))
            .child(self.settings_card("settings-skin-library", fm_settings::localization::tr("皮肤"), width, choices, cx))
            .child(self.settings_card("settings-compatible-themes", fm_settings::localization::tr("兼容主题"), width, themes, cx)).into_any_element()
    }
    pub(crate) fn render_settings_skin_editor(&mut self, page: Entity<SettingsUi>, viewport: f32, width: f32,
        frame: &semantic::Frame, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editor = page.read(cx).skin_editor.clone()?;
        let preview_frame = editor.read(cx).preview_frame(cx);
        let draft_theme = editor.read(cx).preview_theme().read(cx).clone();
        let layout = crate::shared_preferences::skin_editor::layout::Layout::new(viewport, width, draft_theme.font_size);
        let preview_width = (layout.right - 30. * layout.scale - 2.).max(0.);
        // The approved preview is 642 DIP wide. Fit the same component uniformly,
        // rather than leaving its height unchanged when the content is reduced.
        let preview_viewport = page.read(cx).preview_viewport;
        let scale = (preview_width / f32::from(preview_viewport.width).max(160.)).clamp(0.05, 1.);
        let directory = self.settings_demo_rows_with_theme(fm_settings::view_preferences::ViewMode::Details,
            crate::shared_preferences::skin_editor::preview::directory_width_with_theme(preview_width, scale, &draft_theme), false, &draft_theme, &preview_frame, cx);
        let previews = page.update(cx, |ui, cx| ui.skin_preview.as_ref()
            .map(|preview| { preview.configure(self.preferences.read(cx).prefs.clone(), preview_viewport); preview.slots_scaled(directory.into_any_element(), &preview_frame, scale, cx) }))?;
        Some(editor.update(cx, |editor, cx| editor.render_in(viewport, width, frame, previews, cx)))
    }
}
