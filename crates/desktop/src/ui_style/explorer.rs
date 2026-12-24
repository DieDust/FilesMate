//! Windows 11 chrome. Keep the user's palette, font, scale and material intact.
use super::{blend, color_math};
use crate::ui_catalog::Glyph;
use fm_contracts::{Skin, ThemeSnapshot};
use gpui::{prelude::*, *};

pub(crate) fn caption(t: &ThemeSnapshot) -> u32 {
    if t.skin == Skin::Light { 0xe6ebf0 } else { 0x202428 }
}

pub(crate) fn field(t: &ThemeSnapshot) -> u32 {
    if !t.explorer { return t.panel; }
    if t.skin == Skin::Light { 0xededed } else { 0x383838 }
}

pub(crate) fn divider(t: &ThemeSnapshot) -> u32 {
    if t.explorer { blend(t.border, t.panel, 0.59) } else { t.border }
}

pub(crate) fn sidebar_selection(t: &ThemeSnapshot) -> u32 {
    if !t.explorer { return t.selected; }
    if t.skin == Skin::Light { 0xeaeaea } else { 0x393939 }
}

pub(crate) fn selection(t: &ThemeSnapshot) -> u32 {
    if t.explorer && t.skin != Skin::Light {
        // Keep dark selections distinguishable, including custom accent colors.
        blend(t.accent, t.selected, 0.18)
    } else { t.selected }
}

pub(crate) fn command(id: &ElementId, size: f32, ink: u32, enabled: bool, t: &ThemeSnapshot) -> Option<Div> {
    let ElementId::Name(name) = id else { return None };
    let accent = if enabled { color_math::readable(t.accent, t.panel, 3.) } else { ink };
    let face = div().size(px(size)).flex_none().flex().items_center().justify_center();
    let (symbol, color) = match name.as_ref() {
        "toolbar-new-folder" => return Some(face.rounded_full().border_1().border_color(rgb(ink))
            .child(super::glyph(Glyph::Add, size * 0.72, accent))),
        "toolbar-copy" => {
            let square = |color| div().absolute().size(px(size * 0.72))
                .rounded(px(2.)).border_1().border_color(rgb(color));
            return Some(face.relative()
                .child(square(accent).left(px(1.)).bottom(px(1.)))
                .child(square(ink).right(px(1.)).top(px(1.)).bg(rgb(t.panel))));
        }
        "toolbar-paste" => {
            let clip = if enabled && t.skin == Skin::Light { 0xa56a00 } else { accent };
            return Some(face.relative()
                .child(div().absolute().top(px(3.)).bottom_0().left(px(2.)).right(px(2.))
                    .rounded(px(2.)).border_1().border_color(rgb(ink)))
                .child(div().absolute().top(px(1.)).w(px(8.)).h(px(5.))
                    .rounded(px(2.)).border_1().border_color(rgb(clip)).bg(rgb(t.panel))));
        }
        "back" => ("\u{e72b}", ink),
        "forward" => ("\u{e72a}", ink),
        "up" => ("\u{e74a}", ink),
        "refresh" => ("\u{e72c}", ink),
        "search" => ("\u{e721}", ink),
        "toolbar-cut" => ("\u{e8c6}", accent),
        "toolbar-rename" => ("\u{e8ac}", ink),
        "toolbar-recycle" => ("\u{e74d}", ink),
        "filter-menu" => ("\u{e71c}", accent),
        "sort-menu" => ("\u{e8cb}", accent),
        "view-menu" => ("\u{e8fd}", ink),
        "menu" => ("\u{e712}", ink),
        _ => return None,
    };
    let mut font = gpui::font("Segoe Fluent Icons");
    font.fallbacks = Some(FontFallbacks::from_fonts(vec!["Segoe MDL2 Assets".into()]));
    Some(face.font(font).text_color(rgb(color)).text_size(px(size.min(16.)))
        .line_height(px(size)).child(symbol))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use fm_settings::skin::builtin_skins::{BuiltinSkinId, document};

    #[test]
    fn surfaces_have_contrast_and_other_skins_keep_their_tokens() {
        let mut prefs = fm_settings::Preferences::default();
        for skin in [BuiltinSkinId::Gray, BuiltinSkinId::Explorer] {
            prefs.custom_skin = Some(document(skin));
            for mode in [Skin::Light, Skin::Dark, Skin::Forest] {
                let t = prefs.theme_for_mode(mode, 1);
                if !t.explorer {
                    assert_eq!((field(&t), divider(&t), selection(&t)), (t.panel, t.border, t.selected));
                } else {
                    for fill in [caption(&t), field(&t), selection(&t), sidebar_selection(&t)] {
                        assert!(color_math::contrast(t.text, fill) >= 4.5);
                    }
                    assert!(color_math::contrast(t.muted, selection(&t)) >= 4.5);
                    assert_ne!(caption(&t), t.raised);
                }
            }
        }
    }
}
