//! Content surfaces for the standalone and sidebar preview readers.
use crate::ui_style::{self, CornerRadii, elevation};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};

pub(crate) fn workspace(theme: &ThemeSnapshot) -> Div {
    div().bg(rgb(theme.canvas))
}

pub(crate) fn panel(body: Div, theme: &ThemeSnapshot, fill: u32) -> Div {
    body.bg(rgb(fill))
        .rounded(px(CornerRadii::new(theme).surface))
        .border_1()
        .border_color(rgb(ui_style::blend(theme.border, theme.canvas, 0.58)))
}

/// Elevated paper/card surface for PDF pages and media frames over `workspace`.
pub(crate) fn paper(body: Div, theme: &ThemeSnapshot, fill: u32) -> Div {
    panel(body, theme, fill)
        .shadow(vec![elevation::control(theme)])
}

pub(crate) fn inset(theme: &ThemeSnapshot) -> f32 {
    (theme.gap * 1.25).clamp(8., 14.)
}

/// Bottom scroll clearance so floating HUD pills never permanently cover final lines.
pub(crate) fn hud_clearance(theme: &ThemeSnapshot) -> f32 {
    (theme.details_font_size * 2.4 + theme.gap * 2.).clamp(40., 56.)
}

pub(super) fn navigation_color(theme: &ThemeSnapshot) -> u32 {
    ui_style::blend(theme.sidebar, theme.canvas, 0.62)
}

pub(super) fn navigation_border(theme: &ThemeSnapshot) -> Rgba {
    rgb(ui_style::blend(theme.border, navigation_color(theme), 0.55))
}

pub(super) fn navigation_selection(theme: &ThemeSnapshot) -> u32 {
    ui_style::blend(theme.accent, navigation_color(theme), 0.14)
}
