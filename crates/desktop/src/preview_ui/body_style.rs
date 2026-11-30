//! Content surfaces for the standalone preview readers.
use crate::ui_style::{self, CornerRadii};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};

pub(crate) fn workspace(theme: &ThemeSnapshot) -> Div {
    div().bg(rgb(theme.canvas))
}

pub(crate) fn panel(body: Div, theme: &ThemeSnapshot, fill: u32) -> Div {
    body.bg(rgb(fill))
        .rounded(px(CornerRadii::new(theme).surface))
        .border_1()
        .border_color(rgb(ui_style::blend(theme.border, theme.canvas, 0.65)))
}

pub(crate) fn inset(theme: &ThemeSnapshot) -> f32 {
    theme.gap * 1.4
}

pub(super) fn navigation_color(theme: &ThemeSnapshot) -> u32 {
    ui_style::blend(theme.sidebar, theme.canvas, 0.65)
}

pub(super) fn navigation_border(theme: &ThemeSnapshot) -> Rgba {
    rgb(ui_style::blend(theme.border, navigation_color(theme), 0.6))
}

pub(super) fn navigation_selection(theme: &ThemeSnapshot) -> u32 {
    ui_style::blend(theme.accent, navigation_color(theme), 0.15)
}
