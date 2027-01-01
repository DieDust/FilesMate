//! Shared Details cells and icon slot. Hosts retain identity and selection commands.
use super::{DetailsMetrics, centered_badge_text};
use crate::ui_style;
use fm_contracts::ThemeSnapshot;
use fm_settings::Column;
use gpui::{prelude::*, *};
#[cfg(test)]
use ::core::prelude::v1::test;

pub fn cell(column: Column, width: f32, t: &ThemeSnapshot) -> Div {
    div().w(px(width)).flex_shrink_0().min_w_0()
        .when(column != Column::Name, |d| d.overflow_hidden())
        .text_size(px(if column == Column::Name {t.font_size} else {t.details_font_size}))
        .text_color(rgb(if column == Column::Name {t.text} else {t.muted}))
}
pub fn name_content(width: f32, inset: f32, icon: AnyElement, label: AnyElement, details: &DetailsMetrics) -> Div {
    div().w_full().min_w_0().overflow_hidden().flex().items_center().pl(px(inset.min(width)))
        .child(div().w(px(details.icon_slot)).flex_shrink_0().flex().items_center().justify_end().child(icon))
        .child(div().w(px(details.name_gap)).flex_shrink_0())
        .child(div().flex_1().min_w_0().child(label))
}
pub fn name_inset(layout: &crate::columns::Layout, t: &ThemeSnapshot, details: &DetailsMetrics) -> f32 {
    super::row_layout::name_slots(true, layout.left, details.name_inset,
        ui_style::Metrics::new(t).command_icon_size, t.gap).1
}
/// The heading and value share the active details alignment.
pub fn type_cell(cell: Div, width: f32, details: &DetailsMetrics) -> Div {
    let padding=details.cell_padding.min(width.max(0.)*0.5);
    cell.px(px(padding)).flex().items_center()
        .when(!details.left_align_type, |d| d.justify_center())
}
pub fn metadata_cell(cell: Div, column: Column, value: String, theme: &ThemeSnapshot, details: &DetailsMetrics) -> Div {
    use crate::ui_elided_label::{Elide, label};
    let cell = cell.px(px(details.cell_padding));
    if column == Column::Size {
        return cell.flex().items_center().justify_end().text_right()
            .child(div().min_w_0().truncate().child(if value.is_empty() { "—".to_owned() } else { value }));
    }
    let elide = match column {
        Column::Location | Column::FullPath => Elide::Middle,
        Column::Modified | Column::Created => Elide::Timestamp,
        _ => Elide::Tail,
    };
    cell.child(label(value, theme.details_font_size, elide))
}
pub(crate) fn folder_badge_width(label: &str, details: &DetailsMetrics) -> f32 {
    // The bundled CJK labels use full-width glyphs. Allow one em per glyph
    // plus the inset, while keeping the regular badge width for shorter labels.
    if label.is_ascii() {
        details.badge_width
    } else {
        details.badge_width.max((label.chars().count() as f32 * details.badge_font_size).ceil() + 6.)
    }
}
pub(crate) fn default_type_label_width(
    folder: &str, file: &str, theme: &ThemeSnapshot, details: &DetailsMetrics,
) -> f32 {
    let badge = folder_badge_width(folder, details);
    if !theme.explorer {
        return badge;
    }
    // Explorer draws the extension plus the localized file label at full size.
    // Allow three em for a typical extension and space without measuring each row.
    let em: f32 = file.chars().map(|c| if c.is_ascii() { 0.5 } else { 1. }).sum();
    badge.max(((3. + em) * theme.details_font_size).ceil())
}

#[cfg(test)]
#[test]
fn default_explorer_type_column_fits_full_width_suffixes() {
    let mut theme = ThemeSnapshot::new(fm_contracts::Skin::Forest, 1);
    theme.details_font_size = 12.;
    let metrics = DetailsMetrics::main(&theme);
    theme.explorer = true;
    assert!(default_type_label_width("フォルダー", "ファイル", &theme, &metrics) >= 84.);
    for (folder, file) in [("文件夹", "文件"), ("資料夾", "檔案"), ("Folder", "File")] {
        assert_eq!(default_type_label_width(folder, file, &theme, &metrics), metrics.badge_width);
    }
    theme.explorer = false;
    assert_eq!(default_type_label_width("フォルダー", "ファイル", &theme, &metrics),
        folder_badge_width("フォルダー", &metrics));
}

pub fn type_badge(label: String, name: &str, directory: bool, selected: bool, ink_opacity: f32,
    t: &ThemeSnapshot, details: &DetailsMetrics) -> Div {
    if t.explorer {
        return div().min_w_0().w_full().truncate().text_size(px(t.details_font_size))
            .text_color(Hsla::from(rgb(t.muted)).opacity(ink_opacity)).child(label);
    }
    let m = ui_style::Metrics::new(t);
    let (background, foreground) = ui_style::type_badge_palette(t, name, directory, selected);
    // Leave room for full-width localized folder labels at the default column width.
    let padding = if directory && !label.is_ascii() { m.name_cell_padding.min(2.) } else { m.name_cell_padding };
    let width = if directory { folder_badge_width(&label, details) } else { details.badge_width };
    div().relative().w(px(width)).h(px(details.badge_height))
        .flex_shrink_0().min_w_0().max_w_full().overflow_hidden()
        .rounded(px(details.badge_radius(t)))
        .text_color(Hsla::from(rgb(foreground)).opacity(ink_opacity)).text_size(px(details.badge_font_size))
        .bg(ui_style::surface(t, background)).flex().items_center().justify_center().text_center().truncate()
        // The label never contributes an intrinsic width to the card.
        // Keep padding inside the absolute text layer so a zero-width column
        // cannot acquire a padding-sized minimum card.
        .child(centered_badge_text(label, details.badge_font_size)
            .absolute().top_0().left_0().size_full().px(px(padding)))
}
