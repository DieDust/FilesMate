//! Lightweight, read-only preview bodies. All rows and diagnostics are supplied by the owner.
//! This layer never enumerates a directory, opens an archive or invents missing records.
use super::body_style;
use crate::{columns, ui_catalog::Glyph, ui_elided_label, ui_style};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CatalogRow {
    pub name: String,
    pub is_dir: bool,
    pub size: Option<u64>,
    pub type_label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ListingKind { Directory, Archive }

/// The caller owns the scroll container and the loading/partial/error meaning of `detail`/`footer`.
/// Archive statistics belong in the owner's fixed status bar, outside this scroll body.
/// A zero-row listing is deliberately not relabelled "empty": enumeration may be incomplete.
pub(crate) fn render_listing(
    name: &str, detail: &str, location: Option<&str>, rows: &[CatalogRow], footer: &str,
    kind: ListingKind, theme: &ThemeSnapshot,
) -> Div {
    render_listing_options(name,detail,location,rows,footer,kind,theme,false)
}

/// Narrow Inspector: the icon keeps kind visible; reserve useful filename width.
/// Full paths remain in the owner's accessible catalog label, never rewritten.
pub(crate) fn render_archive_in_width(rows:&[CatalogRow], width:f32, theme:&ThemeSnapshot)->Div {
    let compact=width<theme.font_size.max(theme.details_font_size)*30.;
    render_listing_options("","",None,rows,"",ListingKind::Archive,theme,compact)
}

fn render_listing_options(
    name: &str, detail: &str, location: Option<&str>, rows: &[CatalogRow], footer: &str,
    kind: ListingKind, theme: &ThemeSnapshot, compact:bool,
) -> Div {
    let archive = kind == ListingKind::Archive;
    let mut palette = super::markdown_view::colors::surface(theme, theme.raised);
    palette.panel = theme.raised;
    let theme = &palette;
    let row_radius = ui_style::CornerRadii::new(theme).row;
    let preview_metrics=super::common_header::metrics(theme);
    let text = theme.font_size.max(theme.details_font_size);
    let size_width=if compact{text*5.5}else{text*7.};
    let mut body = body_style::panel(div(), theme, theme.raised)
        .w_full().min_w_0().flex().flex_col().gap(px(theme.gap * 0.6))
        .px(px(theme.gap * 0.75)).py(px(theme.gap * 0.5)).font(ui_style::font(theme))
        .text_size(px(theme.details_font_size)).text_color(rgb(theme.text));
    if kind == ListingKind::Directory {
        body = body.child(div().w_full().min_w_0().flex().items_center().gap(px(theme.gap * 1.5))
            .pb(px(theme.gap)).border_b_1().border_color(rgba((theme.border<<8)|0x90))
            .child(crate::ui_icons::file_icon(name,true,(text*1.75).max(20.)))
            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(theme.gap * 0.5))
                .child(div().min_w_0().font_weight(FontWeight::SEMIBOLD)
                    .text_size(px((text * 1.25).max(16.)))
                    .child(ui_elided_label::label(name.to_owned(), (text * 1.25).max(16.), ui_elided_label::Elide::Middle)))
                .when(!detail.is_empty(), |d| d.child(div().min_w_0().text_color(rgb(theme.muted))
                    .child(detail.to_owned())))));
    }
    if let Some(location) = location.filter(|value| !value.is_empty()) {
        body = body.child(div().w_full().min_w_0().text_color(rgb(theme.muted))
            .child(ui_elided_label::label(location.to_owned(), theme.details_font_size, ui_elided_label::Elide::Middle)));
    }
    if archive {
        body = body.child(div().w_full().min_w_0().flex().items_center().gap(px(theme.gap))
            .border_b_1().border_color(super::common_header::divider_color(theme))
            .px(px(theme.gap * 0.5)).pb(px(theme.gap * 0.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(theme.muted))
            .child(div().flex_1().min_w_0().pl(px(preview_metrics.row_icon + theme.gap))
                .child(fm_settings::localization::tr("\u{540d}\u{79f0}")))
            .child(div().w(px(size_width)).flex_none().text_right()
                .child(fm_settings::localization::tr("\u{5927}\u{5c0f}")))
            .when(!compact,|d|d.child(div().w(px(text * 7.)).flex_none().text_right()
                .child(fm_settings::localization::tr("\u{7c7b}\u{578b}")))));
    }
    let mut entries = div().w_full().min_w_0().flex().flex_col();
    for (index, entry) in rows.iter().enumerate() {
        let size_label = entry.size.map(columns::format_size).unwrap_or_else(|| "\u{2014}".into());
        let trailing = if entry.is_dir {entry.type_label.clone()} else {size_label.clone()};
        let display_name=if compact {
            entry.name.trim_end_matches('/').rsplit('/').next().unwrap_or(entry.name.as_str()).to_owned()
        }else{entry.name.clone()};
        let row = div().id(("preview-catalog-entry", index))
            .w_full().min_w_0().h(px(preview_metrics.row_height))
            .font(ui_style::font(theme))
            .flex_none().flex().items_center().gap(px(theme.gap))
            .px(px(theme.gap * 0.5)).py(px(theme.gap * 0.25)).rounded(px(row_radius))
            .when(index % 2 == 0, |d| d.bg(ui_style::role_surface(theme, ui_style::SurfaceRole::FileStripe)))
            .child(crate::ui_icons::file_icon(&entry.name,entry.is_dir,preview_metrics.row_icon))
            .child(div().flex_1().min_w_0()
                .child(ui_elided_label::label(display_name, theme.details_font_size,
                    if archive { ui_elided_label::Elide::Middle } else { ui_elided_label::Elide::Tail })))
            .when(archive, |d| d
                .child(div().w(px(size_width)).min_w_0().flex_none().text_color(rgb(theme.muted))
                    .child(ui_elided_label::label(size_label, theme.details_font_size, ui_elided_label::Elide::Tail).align_right()))
                .when(!compact,|d|d.child(div().w(px(text * 7.)).min_w_0().flex_none().text_color(rgb(theme.muted))
                    .child(ui_elided_label::label(entry.type_label.clone(), theme.details_font_size, ui_elided_label::Elide::Tail).align_right()))))
            .when(!archive, |d| d.child(div().w(px(text * 7.)).flex_none().min_w_0().text_color(rgb(theme.muted))
                .child(ui_elided_label::label(trailing, theme.details_font_size, ui_elided_label::Elide::Tail).align_right())));
        let row = row.when(archive, |d| {
            let full_path = entry.name.clone();
            let hint_theme = theme.clone();
            d.tooltip(move |_, cx| cx.new(|_| ui_style::Hint {
                text: full_path.clone(), theme: hint_theme.clone(),
            }).into())
        });
        entries = entries.child(row);
    }
    body = body.child(entries);
    if !footer.is_empty() {
        body = body.child(div().w_full().min_w_0().border_t_1().border_color(rgb(theme.border))
            .pt(px(theme.gap)).text_color(rgb(theme.muted)).child(footer.to_owned()));
    }
    let inset = if compact { theme.gap * 0.5 } else { body_style::inset(theme) };
    body_style::workspace(theme).w_full().min_w_0().p(px(inset)).child(body)
}

/// ZIP totals and genuine partial/error states stay visible below the scrolling rows.
/// Let native diagnostics wrap instead of clipping them to the single-line minimum.
pub(crate) fn status_bar(status: &str, theme: &ThemeSnapshot) -> Div {
    let ink = super::markdown_view::colors::readable(theme.muted, theme.raised, 4.5);
    div().w_full().min_w_0().min_h(px(super::common_header::metrics(theme).footer_height))
        .flex_shrink_0().flex().items_center().px(px(theme.gap * 1.25)).py(px(theme.gap * 0.25))
        .border_t_1().border_color(super::common_header::divider_color(theme)).font(ui_style::font(theme))
        .bg(rgb(theme.raised)).text_size(px(theme.details_font_size)).text_color(rgb(ink))
        .child(div().flex_1().min_w_0().child(status.to_owned()))
}

/// Real, owner-validated open/copy actions are passed in as existing semantic controls.
pub(crate) fn unavailable_body(message: &str, detail: Option<&str>, actions: Vec<AnyElement>,
    theme: &ThemeSnapshot) -> Div {
    let text = theme.font_size.max(theme.details_font_size);
    let icon_edge=theme.details_font_size*4.25;
    let palette = super::markdown_view::colors::surface(theme, theme.raised);
    let theme = &palette;
    let mut body = body_style::panel(div(), theme, theme.raised)
        .w_full().min_w_0().flex().flex_col().gap(px(theme.gap * 2.))
        .p(px(theme.gap)).font(ui_style::font(theme)).text_size(px(text)).text_color(rgb(theme.text))
        .child(div().w_full().min_w_0().flex().items_start().gap(px(theme.gap * 2.))
            .child(div().size(px(icon_edge)).flex_none().flex().items_center().justify_center()
                .rounded(px(theme.details_font_size*0.5))
                .bg(ui_style::role_surface(theme,ui_style::SurfaceRole::FileStripe))
                .child(ui_style::glyph(Glyph::Document, text * 2., theme.muted)))
            .child(div().flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD)
                .text_size(px(text * 1.2)).child(message.to_owned())));
    if let Some(detail) = detail.filter(|value| !value.is_empty()) {
        body = body.child(div().w_full().min_w_0().text_color(rgb(theme.muted)).child(detail.to_owned()));
    }
    body = body.child(div().min_w_0().ml(px(icon_edge+theme.gap*2.)).flex().flex_wrap().items_center().gap(px(theme.gap)).children(actions));
    body_style::workspace(theme).w_full().min_w_0().flex().flex_col().gap(px(theme.gap)).p(px(theme.gap * 0.5)).child(body)
}
