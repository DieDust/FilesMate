//! Shared section treatment for the settings pages.
use super::super::design::Design;
use crate::{ui_catalog::Glyph, ui_style};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};

pub(crate) fn surface(theme: &ThemeSnapshot) -> Div {
    div()
        .rounded(px(ui_style::CornerRadii::new(theme).surface))
        .border_1()
        .border_color(rgb(ui_style::blend(theme.border, theme.panel, 0.56)))
        .bg(ui_style::card_surface(theme, theme.panel))
        .shadow(vec![ui_style::elevation::control(theme)])
}

pub(crate) fn group(
    id: &'static str,
    title: &str,
    icon: Option<Glyph>,
    width: f32,
    body: impl IntoElement,
    theme: &ThemeSnapshot,
    design: Design,
) -> Stateful<Div> {
    let width = width.max(0.);
    let geometry = design.panel(width);
    surface(theme)
        .id(id)
        .w(px(width))
        .max_w_full()
        .min_w_0()
        .flex_none()
        .text_color(rgb(theme.text))
        .flex()
        .flex_col()
        .gap(px(design.card_gap))
        .p(px(geometry.padding))
        .when(!title.is_empty(), |surface| surface.child(
            div().w(px(geometry.content)).max_w_full().min_w_0().flex_none()
                .flex().items_center().gap(px(design.card_gap * 0.75))
                .children(icon.map(|icon| {
                    div().size(px(design.control_height - 5.)).flex_none().flex()
                        .items_center().justify_center()
                        .rounded(px(ui_style::CornerRadii::new(theme).row))
                        .border_1()
                        .border_color(rgb(ui_style::blend(theme.accent, theme.panel, 0.16)))
                        .bg(ui_style::surface(theme, ui_style::blend(theme.accent, theme.panel, 0.11)))
                        .child(ui_style::glyph(icon, design.field, theme.accent))
                }))
                .child(
                    div().flex_1().min_w_0()
                        .text_size(px(design.card_title))
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(relative(1.25))
                        .child(title.to_owned()),
                ),
        ))
        .child(
            div().w(px(geometry.content)).max_w_full().min_w_0().flex_none().child(body),
        )
}
