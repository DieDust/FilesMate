//! Each quick action owns one tooltip: its label OR its disabled reason.
use super::{Item, Icon};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
pub(super) fn quick_action(item: &Item, icon: Icon, artwork: Option<AnyElement>, selected: bool, show_tooltips: bool, theme: &ThemeSnapshot) -> Stateful<Div> {
    crate::chrome_ui::action_face(
        ("menu-quick", item.id),
        item.shortcut.as_ref().map_or_else(|| item.label.clone(), |key| format!("{} · {key}", item.label)),
        artwork.is_none().then_some(icon),
        false, item.enabled, selected, false, false,
        show_tooltips && item.disabled_reason.is_none(), theme,
    ).children(artwork)
}
fn visible_disabled_reason(item: &Item, show_tooltips: bool) -> Option<&str> {
    item.disabled_reason.as_deref().filter(|_| show_tooltips)
}

pub(super) fn disabled_hint(row: Stateful<Div>, item: &Item, show_tooltips: bool, theme: &ThemeSnapshot) -> Stateful<Div> {
    row.when_some(visible_disabled_reason(item, show_tooltips).map(str::to_owned), |row, text| {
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
        let _row = disabled_hint(quick_action(&item, crate::ui_catalog::Glyph::Copy.into(), None, false, true, &theme), &item, true, &theme);
    }
    #[test]
    fn enabled_and_disabled_without_reason_keep_label_tooltip() {
        let theme = fm_settings::Preferences::default().theme(1);
        for enabled in [false, true] {
            let item = Item::command(55001, "Copy").enabled(enabled);
            let _row = disabled_hint(quick_action(&item, crate::ui_catalog::Glyph::Copy.into(), None, false, true, &theme), &item, true, &theme);
        }
    }
    #[test]
    fn ordinary_row_keeps_disabled_reason_tooltip() {
        let theme = fm_settings::Preferences::default().theme(1);
        let mut item = Item::command(1, "Unavailable").enabled(false);
        item.disabled_reason = Some("Not ready".into());
        let _row = disabled_hint(div().id("ordinary-row"), &item, true, &theme);
    }
    #[test]
    fn disabled_reason_does_not_show_as_a_tooltip_over_a_child_panel() {
        let item = Item::command(1, "Unavailable").enabled(false)
            .disabled_reason(Some("Not ready".into()));
        assert_eq!(visible_disabled_reason(&item, false), None);
        assert_eq!(visible_disabled_reason(&item, true), Some("Not ready"));
    }
}
