//! File identity, content mode, navigation and window controls share one surface.
use crate::{columns, ui_catalog::Glyph, ui_elided_label, ui_style};
use fm_contracts::{LocatedFile, ThemeSnapshot};
use gpui::{prelude::*, *};
#[path="visual_metrics.rs"]pub(crate) mod proportions;
pub(crate) fn metrics(theme:&ThemeSnapshot)->proportions::Metrics {proportions::Metrics::new(theme.font_size,theme.details_font_size)}

/// One quiet divider token for the floating card and the inspector filename row.
pub(crate) fn divider_color(theme:&ThemeSnapshot)->Rgba {rgba((theme.border<<8)|0xb0)}

pub(crate) struct Contents {
    pub title: AnyElement,
    pub modes: AnyElement,
    pub format: Option<AnyElement>,
    pub default_open: Option<AnyElement>,
    pub navigation: [AnyElement; 2],
    pub window: [AnyElement; 2],
}
pub(crate) fn header(theme: &ThemeSnapshot, content: Contents) -> Stateful<Div> {
    let metrics = metrics(theme);
    div().id("preview-common-header").w_full().min_w_0().flex().items_center()
        .font(crate::ui_style::font(theme))
        .h(px(metrics.title_height)).flex_shrink_0()
        .px(px(theme.gap * 1.25)).gap(px(theme.gap))
        .border_b_1().border_color(divider_color(theme))
        .bg(ui_style::surface(theme, chrome_color(theme)))
        .child(div().flex_1().min_w_0().overflow_hidden().child(content.title))
        .children(content.format)
        .child(div().flex_shrink_0().child(content.modes))
        .children(content.default_open)
        .child(div().flex().items_center().flex_shrink_0().gap(px(theme.gap * 0.25))
            .children(content.navigation))
        .child(div().flex().items_center().flex_shrink_0().gap(px(theme.gap * 0.25))
            .pl(px(theme.gap * 0.5)).border_l_1().border_color(divider_color(theme))
            .children(content.window))
}

pub(super) fn chrome_color(theme: &ThemeSnapshot) -> u32 {
    ui_style::blend(theme.sidebar, theme.raised, 0.35)
}

fn tool_surface(theme: &ThemeSnapshot) -> u32 {
    ui_style::blend(chrome_color(theme), theme.panel, 0.55)
}

pub(super) fn tool_group_color(theme: &ThemeSnapshot) -> u32 {
    ui_style::blend(theme.canvas, tool_surface(theme), 0.68)
}

pub(super) fn tool_group(theme: &ThemeSnapshot) -> Div {
    let radius = ui_style::CornerRadii::new(theme).surface;
    div().flex().items_center().flex_none().whitespace_nowrap()
        .p(px(super::header_layout::TOOL_INSET)).gap(px(super::header_layout::TOOL_GAP))
        .rounded(px(radius))
        .border_1().border_color(divider_color(theme))
        .bg(ui_style::surface(theme, tool_group_color(theme)))
}

pub(super) fn tool_inset(theme: &ThemeSnapshot) -> f32 { (theme.gap * 1.25).clamp(5., 12.) }

pub(super) fn tool_row(theme: &ThemeSnapshot) -> Div {
    div().flex().items_center().w_full().min_w_0().flex_none()
        .min_h(px(metrics(theme).action_edge.max(28.) + super::header_layout::TOOL_INSET * 2. + 4.))
        .px(px(tool_inset(theme)))
}

pub(super) fn tool_strip(theme: &ThemeSnapshot) -> Div {
    let surface = tool_surface(theme);
    let ink = super::markdown_view::colors::readable(theme.text, surface, 4.5);
    div().flex().flex_col().w_full().min_w_0().flex_none()
        .font(ui_style::font(theme)).text_color(rgb(ink))
        .border_color(divider_color(theme)).bg(ui_style::surface(theme, surface))
}

pub(super) fn label_width(label: &str, font_size: f32, theme: &ThemeSnapshot, window: &mut Window) -> f32 {
    let mut font = ui_style::font(theme);
    font.weight = FontWeight::SEMIBOLD;
    let run = TextRun {
        len: label.len(), font, color: rgb(theme.text).into(),
        background_color: None, underline: None, strikethrough: None,
    };
    f32::from(window.text_system().shape_line(label.to_owned().into(), px(font_size), &[run], None).width).ceil()
}

pub(super) fn file_details(file: &LocatedFile, information: Option<&super::FileInformation>, aggregate: bool) -> (Glyph, String) {
    if aggregate { return (Glyph::Files, String::new()); }
    let info = information.filter(|info| &info.file == file);
    let extension = file.path.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase();
    let tr = fm_settings::localization::tr;
    let (glyph, kind) = if info.is_some_and(|info| info.is_dir) {
        (Glyph::Folder, tr("文件夹").to_owned())
    } else {
        let glyph = match extension.as_str() {
            "png" | "apng" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "tiff" | "tif" | "heic" | "ico" | "avif" => Glyph::Picture,
            "mp4" | "m4v" | "mkv" | "mov" | "webm" | "avi" | "wmv" | "wav" | "mp3" | "m4a" | "flac" | "aac" | "ogg" | "wma" => Glyph::Media,
            "zip" | "7z" | "tar" | "gz" | "rar" => Glyph::Files,
            "exe" | "msi" | "lnk" => Glyph::Application,
            _ => Glyph::Document,
        };
        let kind = match extension.as_str() {
            "md" | "markdown" => "Markdown".to_owned(),
            "" => tr("文件").to_owned(),
            _ => fm_settings::localization::format("{} 文件", &[("0", extension.to_ascii_uppercase())]),
        };
        (glyph, kind)
    };
    let mut fields = vec![kind];
    if let Some(info) = info.filter(|info| crate::directory_read_status::usable_metadata_fields(&info.verification, info.attributes)) {
        if let Some(bytes) = info.size { fields.push(columns::format_size(bytes)); }
        if info.modified_ms != 0 { fields.push(columns::format_local_timestamp(info.modified_ms)); }
    }
    (glyph, fields.join(" · "))
}

pub(super) fn identity(theme: &ThemeSnapshot, title: String, details: &str, glyph: Glyph, hint: String) -> Stateful<Div> {
    let metrics = metrics(theme);
    let edge = metrics.action_edge + theme.gap * 0.5;
    let foreground = super::markdown_view::colors::surface(theme, chrome_color(theme));
    let marker = ui_style::blend(theme.accent, chrome_color(theme), 0.16);
    let marker_ink = super::markdown_view::colors::readable(theme.accent, marker, 4.5);
    let detail_font = (theme.details_font_size * 0.9).min(metrics.title_font * 0.82);
    let hint_theme = foreground.clone();
    div().id("preview-title-drag").w_full().min_w_0().h(px(metrics.title_height))
        .flex().items_center().gap(px(theme.gap)).window_control_area(WindowControlArea::Drag)
        .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into())
        .child(div().size(px(edge)).flex_none().flex().items_center().justify_center()
            .rounded(px(ui_style::CornerRadii::new(theme).control))
            .bg(rgb(marker)).child(ui_style::glyph(glyph, metrics.title_icon.max(14.), marker_ink)))
        .child(div().flex_1().min_w_0().flex().flex_col().gap(px(1.)).overflow_hidden()
            .child(div().w_full().min_w_0().text_color(rgb(foreground.text))
                .font_weight(FontWeight(theme.font_weight.max(600) as f32)).line_height(relative(1.16))
                .child(ui_elided_label::label(title, metrics.title_font, ui_elided_label::Elide::Middle).with_inherited_line_height()))
            .when(!details.is_empty(), |d| d.child(div().w_full().min_w_0().text_color(rgb(foreground.muted))
                .line_height(relative(1.18)).child(ui_elided_label::label(details.to_owned(), detail_font, ui_elided_label::Elide::Tail).with_inherited_line_height()))))
}

/// Type tools share the header surface and occupy a row only for actions or a page label.
pub(crate) fn type_toolbar(theme: &ThemeSnapshot, left: Option<AnyElement>, right: Option<AnyElement>) -> Stateful<Div> {
    div().id("preview-type-toolbar").w_full().min_w_0().flex().items_center()
        .font(crate::ui_style::font(theme))
        .h(px(metrics(theme).toolbar_height)).flex_shrink_0().px(px(theme.gap * 1.25))
        .gap(px(theme.gap)).border_b_1().border_color(divider_color(theme))
        .bg(ui_style::surface(theme, chrome_color(theme)))
        .child(div().flex_1().min_w_0().flex().items_center().children(left))
        .children(right.map(|right| div().flex_shrink_0().child(right)))
}
