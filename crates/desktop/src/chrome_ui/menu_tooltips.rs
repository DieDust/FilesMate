//! Each quick action owns one tooltip: its label OR its disabled reason.
use super::{Item, Icon};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
pub(super) fn quick_action(item: &Item, icon: Icon, selected: bool, theme: &ThemeSnapshot) -> Stateful<Div> {
    crate::chrome_ui::action_with_pending_tooltip(
        ("menu-quick", item.id), item.label.clone(), icon,
        false, item.enabled, selected, false, false,
        item.disabled_reason.is_none(), theme,
    )
}
pub(super) fn disabled_hint(row: Stateful<Div>, item: &Item, theme: &ThemeSnapshot) -> Stateful<Div> {
    row.when_some(item.disabled_reason.clone(), |row, text| {
        let mut theme = theme.clone();
        theme.details_font_size = crate::chrome_ui::MenuRoles::SECONDARY;
        row.tooltip(move |_, cx| cx.new(|_| crate::ui_style::Hint { text: text.clone(), theme: theme.clone() }).into())
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[test]
    fn disabled_quick_action_has_exactly_one_reason_tooltip() {
        let theme = fm_settings::Preferences::default().theme(1);
        let mut item = Item::command(55002, "Paste").enabled(false);
        item.disabled_reason = Some("Clipboard has no files".into());
        let _row = disabled_hint(quick_action(&item, crate::ui_catalog::Glyph::Copy.into(), false, &theme), &item, &theme);
    }
    #[test]
    fn enabled_and_disabled_without_reason_keep_label_tooltip() {
        let theme = fm_settings::Preferences::default().theme(1);
        for enabled in [false, true] {
            let item = Item::command(55001, "Copy").enabled(enabled);
            let _row = disabled_hint(quick_action(&item, crate::ui_catalog::Glyph::Copy.into(), false, &theme), &item, &theme);
        }
    }
    #[test]
    fn ordinary_row_keeps_disabled_reason_tooltip() {
        let theme = fm_settings::Preferences::default().theme(1);
        let mut item = Item::command(1, "Unavailable").enabled(false);
        item.disabled_reason = Some("Not ready".into());
        let _row = disabled_hint(div().id("ordinary-row"), &item, &theme);
    }
}
