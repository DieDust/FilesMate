//! Large, simple startup concepts derived from the actual Home/tab/directory structure.
use crate::{ui_icons, ui_style, ui_catalog::Glyph};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use super::super::design::Design;

// i18n-key: settings.general.startup.preview.drive
const DRIVE: &str = "settings.general.startup.preview.drive";
// i18n-key: settings.general.startup.preview.home_locations
const HOME_LOCATIONS: &str = "settings.general.startup.preview.home_locations";
// i18n-key: settings.general.startup.preview.documents
const DOCUMENTS: &str = "settings.general.startup.preview.documents";
// i18n-key: settings.general.startup.preview.pictures
const PICTURES: &str = "settings.general.startup.preview.pictures";
// i18n-key: settings.general.startup.preview.downloads
const DOWNLOADS: &str = "settings.general.startup.preview.downloads";
// i18n-key: settings.general.startup.preview.choose_path
const CHOOSE_PATH: &str = "settings.general.startup.preview.choose_path";
// i18n-key: settings.general.startup.preview.example_folder
const EXAMPLE_FOLDER: &str = "settings.general.startup.preview.example_folder";

pub(super) fn startup(index: usize, width: f32, t: &ThemeSnapshot, d: Design) -> Div {
    // Match the reference illustration's 104 px height through the shared
    // control role; do not inherit an uncalibrated 104-DIP scene or body font.
    let unit = d.control_height / 38.;
    let mut body = div().w(px(width.max(0.))).max_w_full().min_w_0().min_h(px(104. * unit)).flex_none()
        .rounded(px(7.)).border_1().border_color(rgb(t.border)).bg(ui_style::surface(t, t.canvas))
        .p(px(d.card_gap)).flex().flex_col().justify_center().gap(px(d.card_gap));
    match index {
        0 => {
            body = body.child(div().flex().items_center().gap(px(d.card_gap))
                .child(crate::chrome_ui::Icon::Home.render(t, 28. * unit, t.accent))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(d.card_gap / 2.))
                    .child(div().text_size(px(d.field * 0.75)).line_height(relative(1.35)).font_weight(FontWeight::MEDIUM).child(fm_settings::localization::tr(DRIVE)))
                    .child(div().w_full().h(px(5. * unit)).rounded_full().bg(rgb(t.border))
                        .child(div().w(relative(0.62)).h_full().rounded_full().bg(rgb(t.accent))))))
                .child(div().flex().items_center().gap(px(d.card_gap * 2. / 3.))
                    .child(ui_style::glyph(Glyph::Pin, 16. * unit, t.muted))
                    .child(div().text_size(px(d.description * 0.75)).line_height(relative(1.35)).text_color(rgb(t.muted)).child(fm_settings::localization::tr(HOME_LOCATIONS))));
        }
        1 => {
            body = body.child(div().flex().items_center().gap(px(d.card_gap / 3.)).children([fm_settings::localization::tr(DOCUMENTS), fm_settings::localization::tr(PICTURES), fm_settings::localization::tr(DOWNLOADS)].into_iter().enumerate().map(|(i, name)|
                div().min_w_0().flex_1().px(px(d.card_gap / 2.)).py(px(d.card_gap / 3.)).rounded_t(px(5.)).border_1().border_color(rgb(if i == 0 { t.accent } else { t.border }))
                    .bg(ui_style::surface(t, if i == 0 { t.panel } else { t.canvas })).text_size(px(d.description * 0.75)).line_height(relative(1.35)).child(name))))
                .child(div().flex().items_center().gap(px(d.card_gap)).child(ui_icons::file_icon("", true, 26. * unit))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(d.card_gap / 2.))
                        .child(div().w(relative(0.8)).h(px(4. * unit)).rounded_full().bg(rgb(t.muted)))
                        .child(div().w(relative(0.55)).h(px(4. * unit)).rounded_full().bg(rgb(t.border)))));
        }
        _ => {
            // Native breadcrumb and browse affordance; no text is baked into an asset.
            let path = div().w_full().min_w_0().min_h(px(d.control_height)).flex().items_center()
                .gap(px(d.card_gap / 3.)).px(px(d.card_gap / 2.))
                .rounded(px(ui_style::Metrics::new(t).control_radius.min(d.control_height / 4.)))
                .border_1().border_color(rgb(t.border)).bg(ui_style::surface(t, t.panel))
                .child(div().flex_none().text_size(px(d.description * 0.75)).child(fm_settings::localization::tr(DOCUMENTS)))
                .child(ui_style::glyph(Glyph::ChevronRight, 12. * unit, t.muted))
                .child(div().flex_1().min_w_0().truncate().text_size(px(d.description * 0.75)).child(fm_settings::localization::tr(EXAMPLE_FOLDER)))
                .child(ui_style::glyph(Glyph::More, 16. * unit, t.muted));
            body = body.child(div().w_full().min_w_0().flex().items_center().gap(px(d.card_gap))
                .child(ui_icons::file_icon("", true, 40. * unit))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(d.card_gap / 2.))
                    .child(div().text_size(px(d.field * 0.75)).line_height(relative(1.35)).font_weight(FontWeight::MEDIUM).child(fm_settings::localization::tr(CHOOSE_PATH)))
                    .child(path)));
        }
    }
    body
}
