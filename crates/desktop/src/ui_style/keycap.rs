use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};

pub(crate) fn shell(theme: &ThemeSnapshot, fill: u32, ink: u32, border: u32) -> Div {
    div().flex_none().flex().items_center().justify_center()
        .rounded(px(theme.radius.min(4.))).border_1().border_color(rgb(border))
        .bg(rgb(fill)).text_color(rgb(ink)).font_weight(FontWeight::MEDIUM)
}

pub(crate) fn on_accent(label: &'static str, theme: &ThemeSnapshot, button: &super::button::Face) -> Div {
    let border = super::blend(button.ink, button.fill, 0.4);
    shell(theme, button.fill, button.ink, border).px(px(4.)).py(px(1.))
        .text_size(px(theme.details_font_size)).child(label)
}
