//! The Appearance page shows only the skin surfaces a color choice affects.
use crate::{chrome_ui::Icon, ui_catalog::Glyph, ui_icons, ui_style};
use fm_contracts::ThemeSnapshot;
use fm_settings::localization::tr;
use gpui::{prelude::*, *};

use super::Design;

pub(super) fn palette(light: &ThemeSnapshot, dark: Option<&ThemeSnapshot>, width: f32, d: Design) -> Div {
    let panel = |theme: &ThemeSnapshot| {
        let radius = ui_style::CornerRadii::new(theme).row;
        div().flex_1().min_w_0().h_full().p(px(4.))
            .rounded(px(radius))
            .bg(ui_style::surface(theme, theme.canvas))
            .border_1().border_color(rgb(theme.border))
            .flex().flex_col().justify_center().gap(px(3.))
            .child(div().w_full().h(px(8.)).flex_none().rounded(px(radius))
                .bg(rgb(theme.selected)))
            .child(div().w(relative(0.65)).h(px(2.)).flex_none().rounded(px(1.))
                .bg(rgb(theme.muted)))
    };
    div().w(px(width)).min_w_0().h(px(d.control_height * 0.85)).flex_none()
        .flex().gap(px(3.))
        .child(panel(light))
        .when_some(dark, |body, dark| body.child(panel(dark)))
}

pub(super) fn style_sample(theme: &ThemeSnapshot, width: f32, inline: bool, d: Design) -> Div {
    let radius = ui_style::CornerRadii::new(theme);
    let labelled_rail = width >= 340.;
    let inset = d.card_gap / 2.;
    let icon_slot = 16.;
    let row_height = d.control_height - 6.;
    let file_row = |name: &str, kind: &str, is_folder: bool, selected: bool| {
        div().w_full().min_w_0().h(px(row_height)).flex_none().flex().items_center()
            .px(px(inset / 2.)).gap(px(inset / 2.)).rounded(px(radius.row))
            .when(selected, |row| row.bg(ui_style::surface(theme, ui_style::explorer::selection(theme))))
            .child(ui_icons::file_icon(name, is_folder, icon_slot))
            .child(div().flex_1().min_w_0().truncate().child(name.to_owned()))
            .when(width >= 390., |row| row.child(div().pr(px(inset)).flex_none()
                .text_size(px(d.description)).text_color(rgb(theme.muted)).child(kind.to_owned())))
    };

    let sidebar_width = if labelled_rail { 116. } else { d.control_height + inset };
    let sidebar = div().w(px(sidebar_width)).min_w_0().flex_none().p(px(inset / 2.))
        .bg(ui_style::surface(theme, theme.sidebar)).flex().flex_col().gap(px(inset / 3.))
        .children([
            (Icon::Home, tr("主页"), false),
            (Glyph::Folder.into(), tr("文档"), true),
        ].into_iter().map(|(icon, name, selected)| {
            let ink = if selected { theme.accent } else { theme.muted };
            div().w_full().min_w_0().h(px(row_height)).flex_none().flex().items_center()
                .gap(px(inset / 2.)).rounded(px(radius.row)).text_color(rgb(ink))
                .when(selected, |row| row.bg(ui_style::surface(theme, ui_style::explorer::sidebar_selection(theme))))
                .when(!labelled_rail, |row| row.justify_center())
                .when(labelled_rail, |row| row.px(px(inset)))
                .child(if selected && ui_icons::locations::enabled(theme) {
                    div().size(px(icon_slot)).flex_none()
                        .child(ui_icons::locations::folder(fm_settings::DefaultPinnedFolder::Documents, icon_slot))
                } else { icon.render(theme, icon_slot, ink) })
                .when(labelled_rail, |row| row.child(div().min_w_0().flex_1()
                    .text_size(px(d.description)).truncate().child(name)))
        }));

    let folder = div().flex_1().min_w_0().flex().flex_col()
        .child(div().w_full().min_w_0().flex_none().px(px(inset)).py(px(d.card_gap / 2.))
            .bg(ui_style::surface(theme, theme.canvas))
            .border_b_1().border_color(rgb(ui_style::blend(theme.border, theme.canvas, 0.6)))
            .text_size(px(d.description)).font_weight(FontWeight::MEDIUM)
            .child(tr("文档")))
        .child(div().w_full().min_w_0().p(px(inset)).flex().flex_col().gap(px(inset / 2.))
            .child(file_row(tr("工作资料"), tr("文件夹"), true, true))
            .child(file_row(tr("工作总结.docx"), "DOCX", false, false))
            .child(file_row(tr("设计.png"), "PNG", false, false))
            .when(inline, |rows| rows
                .child(file_row(tr("资料"), tr("文件夹"), true, false))
                .child(file_row(tr("方案.docx"), "DOCX", false, false))));

    let chrome = div()
        .w_full()
        .h(px(20.))
        .flex_none()
        .px(px(inset))
        .bg(ui_style::surface(theme, if theme.explorer { ui_style::explorer::caption(theme) } else { theme.canvas }))
        .border_b_1()
        .border_color(rgb(ui_style::blend(theme.border, theme.canvas, 0.56)))
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(crate::ui_icons::brand(12.))
                .child(
                    div()
                        .text_size(px((d.description - 1.5).max(10.)))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(theme.muted))
                        .child("FilesMate"),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(div().size(px(5.)).rounded_full().bg(rgb(ui_style::blend(theme.muted, theme.canvas, 0.45))))
                .child(div().size(px(5.)).rounded_full().bg(rgb(ui_style::blend(theme.muted, theme.canvas, 0.45))))
                .child(div().size(px(5.)).rounded_full().bg(rgb(ui_style::blend(theme.accent, theme.canvas, 0.65)))),
        );

    div().w(px(width)).max_w_full().min_w_0().flex_none().flex().flex_col().gap(px(d.card_gap / 2.))
        .child(div().text_size(px(d.description)).font_weight(FontWeight::MEDIUM)
            .line_height(relative(1.4)).text_color(rgb(theme.muted)).child(tr("样式预览")))
        .child(div().w_full().min_w_0().flex_none()
            .overflow_hidden().rounded(px(radius.control.max(8.)))
            .border_1().border_color(rgb(ui_style::blend(theme.border, theme.panel, 0.72)))
            .bg(ui_style::surface(theme, theme.panel))
            .shadow(vec![ui_style::elevation::control(theme)])
            .text_size(px(d.description)).text_color(rgb(theme.text)).flex().flex_col()
            .child(chrome)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .when(width >= 160., |body| body.child(sidebar))
                    .child(folder),
            ))
}
