use crate::{Browser, semantic, ui_style};
use gpui::{prelude::*, *};
impl Browser {
    pub(crate) fn apply_font_settings(&mut self, cx: &mut Context<Self>) {
        if [
            &self.pref_font,
            &self.pref_name_size,
            &self.pref_details_size,
        ]
        .iter()
        .any(|i| i.read(cx).buffer.marked.is_some())
        {
            return;
        }
        let font = self.pref_font.read(cx).buffer.text.trim().to_string();
        let name = self
            .pref_name_size
            .read(cx)
            .buffer
            .text
            .trim()
            .parse::<f32>();
        let details = self
            .pref_details_size
            .read(cx)
            .buffer
            .text
            .trim()
            .parse::<f32>();
        match (name, details) {
            (Ok(name), Ok(details)) => self.preferences.update(cx, |s, cx| {
                s.change(
                    |p| {
                        p.font = font;
                        p.name_size = name;
                        p.details_size = details;
                    },
                    cx,
                )
            }),
            _ => self.preferences.update(cx, |s, cx| {
                s.notice = fm_settings::localization::tr("字号必须为有效数字").into();
                cx.notify();
            }),
        }
    }
    pub(crate) fn apply_depth_setting(&mut self, cx: &mut Context<Self>) {
        if self.pref_depth.read(cx).buffer.marked.is_some() {
            return;
        }
        match self.pref_depth.read(cx).buffer.text.trim().parse::<u16>() {
            Ok(depth) => self
                .preferences
                .update(cx, |s, cx| s.change(|p| p.recursive_depth = depth, cx)),
            Err(_) => self.preferences.update(cx, |s, cx| {
                s.notice = fm_settings::localization::tr("层数必须为有效数字").into();
                cx.notify();
            }),
        }
    }
    pub(crate) fn render_font_settings_heading(
        &self,
        layout: &super::layout::Layout,
        cx: &mut Context<Self>,
    ) -> Div {
        let defaults = fm_settings::Preferences::default();
        let p = &self.preferences.read(cx).prefs;
        let enabled = p.font != defaults.font
            || p.name_size != defaults.name_size
            || p.details_size != defaults.details_size
            || self.pref_font.read(cx).buffer.text.trim() != defaults.font
            || self
                .pref_name_size
                .read(cx)
                .buffer
                .text
                .trim()
                .parse::<f32>()
                .ok()
                != Some(defaults.name_size)
            || self
                .pref_details_size
                .read(cx)
                .buffer
                .text
                .trim()
                .parse::<f32>()
                .ok()
                != Some(defaults.details_size);
        let gap = ui_style::Metrics::new(self.theme.read(cx)).gap;
        let reset = self.view_available_control(
            52321,
            fm_settings::localization::tr("恢复默认字体与字号"),
            enabled,
            |s, cx| {
                s.close_font_picker(cx);
                let defaults = fm_settings::Preferences::default();
                s.preferences.update(cx, |state, cx| {
                    state.change(
                        |p| {
                            p.font = defaults.font;
                            p.name_size = defaults.name_size;
                            p.details_size = defaults.details_size;
                        },
                        cx,
                    )
                });
                s.sync_font_settings(cx);
            },
            cx,
        );
        self.settings_section(fm_settings::localization::tr("字体"), cx)
            .w(px(layout.content_width))
            .max_w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(gap))
            .child(div().font_weight(FontWeight::NORMAL).child(reset))
    }
    pub(crate) fn render_font_settings(
        &self,
        layout: &super::layout::Layout,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let m = ui_style::Metrics::new(&t);
        let p = self.preferences.read(cx).prefs.clone();
        let card = super::font_card::FontCard::new(
            layout.content_width,
            m.gap * 2.,
            m.gap,
            t.font_size,
            layout.font_columns,
        );
        let name = super::layout::preview_size(
            &self.pref_name_size.read(cx).buffer.text,
            p.name_size,
            10.,
            24.,
        );
        let details = super::layout::preview_size(
            &self.pref_details_size.read(cx).buffer.text,
            p.details_size,
            10.,
            20.,
        );
        let font = self.pref_font.read(cx).buffer.text.trim().to_owned();
        let font = if font.is_empty() {
            t.font.clone()
        } else {
            font
        };
        let sizes = card
            .column()
            .gap(px(m.gap * 1.25))
            .child(self.font_selector(crate::font_picker::FontField::NameSize, frame, cx))
            .child(self.font_selector(crate::font_picker::FontField::DetailsSize, frame, cx));
        card.card()
            .id("settings-font-card")
            .bg(crate::ui_style::surface(&t, t.panel))
            .border_color(rgb(t.border))
            .rounded(px(m.card_radius))
            .child(
                card.fields()
                    .child(
                        card.column()
                            .gap(px(m.gap * 0.75))
                            .child(self.font_selector(
                                crate::font_picker::FontField::Family,
                                frame,
                                cx,
                            ))
                            .child(
                                div()
                                    .text_size(px(m.settings_description_size))
                                    .line_height(relative(1.45))
                                    .text_color(rgb(t.muted))
                                    .child(
                                        fm_settings::localization::tr("应用于软件、菜单与搜索窗口。名称和详情字号可分别设置。"),
                                    ),
                            ),
                    )
                    .child(sizes),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .rounded(px(m.control_radius))
                    .bg(ui_style::role_surface(
                        &t,
                        ui_style::SurfaceRole::TypographyPreview,
                    ))
                    .px(px(m.gap * 1.5))
                    .py(px(m.gap * 1.25))
                    .font_family(font)
                    .flex()
                    .flex_col()
                    .gap(px(m.gap * 0.375))
                    .child(
                        div()
                            .text_size(px(name))
                            .line_height(relative(1.4))
                            .overflow_hidden()
                            .child(crate::ui_elided_label::label(
                                fm_settings::localization::tr("项目资料 · 夏日照片 2026.png"),
                                name,
                                crate::ui_elided_label::Elide::Tail,
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(details))
                            .line_height(relative(1.4))
                            .text_color(rgb(t.muted))
                            .overflow_hidden()
                            .child(crate::ui_elided_label::label(
                                "2026/09/29 12:30 · PNG · 2.4 MB",
                                details,
                                crate::ui_elided_label::Elide::Tail,
                            )),
                    ),
            )
            .into_any_element()
    }
}
