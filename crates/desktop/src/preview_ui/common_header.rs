//! File identity, content mode, navigation and window controls share one surface.
use crate::{columns, ui_catalog::Glyph, ui_elided_label, ui_style};
use fm_contracts::{LocatedFile, ThemeSnapshot};
use gpui::{prelude::*, *};
#[path="visual_metrics.rs"]pub(crate) mod proportions;
pub(crate) fn metrics(theme:&ThemeSnapshot)->proportions::Metrics {proportions::Metrics::new(theme.font_size,theme.details_font_size)}

pub(super) fn title_height(theme: &ThemeSnapshot) -> f32 {
    (metrics(theme).title_height + theme.gap * 0.4).clamp(44., 54.)
}

pub(super) fn title_action_edge(theme: &ThemeSnapshot) -> f32 {
    metrics(theme).action_edge.clamp(28., 32.)
}

/// One quiet divider token for the floating card and the inspector filename row.
pub(crate) fn divider_color(theme:&ThemeSnapshot)->Rgba {rgba((theme.border<<8)|0x9e)}

/// Delicate vertical hairline separating logical action groups in preview headers.
pub(crate) fn action_divider(theme: &ThemeSnapshot) -> AnyElement {
    div().w(px(1.)).h(px(14.)).mx(px(3.)).flex_none()
        .bg(divider_color(theme))
        .into_any_element()
}

pub(crate) struct Contents {
    pub title: AnyElement,
    pub format: Option<AnyElement>,
    pub actions: Vec<AnyElement>,
}
pub(crate) fn header(theme: &ThemeSnapshot, content: Contents) -> Stateful<Div> {
    div().id("preview-common-header").w_full().min_w_0().flex().items_center()
        .font(crate::ui_style::font(theme))
        .h(px(title_height(theme))).flex_shrink_0()
        .px(px((theme.gap * 1.25).max(10.))).gap(px(theme.gap * 0.85))
        .border_b_1().border_color(divider_color(theme))
        .bg(ui_style::surface(theme, chrome_color(theme)))
        .child(div().flex_1().min_w_0().overflow_hidden().child(content.title))
        .children(content.format)
        .child(div().flex().items_center().flex_shrink_0().gap(px(2.))
            .children(content.actions))
}

pub(crate) fn capsule(theme: &ThemeSnapshot) -> Div {
    div().flex().items_center().flex_none().max_w_full().gap(px(theme.gap * 0.45))
        .px(px((theme.gap * 1.15).max(8.))).py(px(3.)).rounded_full().border_1()
        .border_color(divider_color(theme))
        .bg(ui_style::floating_material(theme))
        .font(ui_style::font(theme)).text_size(px(theme.details_font_size))
        .text_color(rgb(theme.text))
}

/// Unified floating HUD pill used across PDF, Image, Text and Markdown readers.
pub(crate) fn status_card(theme: &ThemeSnapshot) -> Div {
    capsule(theme)
        .shadow(ui_style::elevation::shadows(theme, ui_style::elevation::Elevation::Popover))
}

/// Sleek segmented control track matching FilesMate's pill ChoiceGroup aesthetic.
pub(crate) fn segmented_track(theme: &ThemeSnapshot) -> Div {
    let track = ui_style::blend(theme.canvas, chrome_color(theme), 0.72);
    div().flex().items_center().flex_none().max_w_full()
        .p(px(2.)).rounded_full().border_1()
        .border_color(divider_color(theme))
        .bg(ui_style::surface(theme, track))
        .font(ui_style::font(theme)).text_size(px(theme.details_font_size))
}

/// Bottom-right floating micro-badge position (clear of the vertical scrollbar rail).
pub(crate) fn corner_footer(content: AnyElement, theme: &ThemeSnapshot) -> Div {
    div().absolute()
        .bottom(px(theme.gap.max(10.)))
        .right(px(theme.gap.max(10.) + 10.))
        .child(content)
}

/// Bottom-center floating HUD wrapper (pointer events pass through margins outside the pill).
pub(crate) fn bottom_center_hud(content: AnyElement, theme: &ThemeSnapshot) -> Div {
    div().absolute().left_0().right_0().bottom(px(theme.gap.max(10.)))
        .px(px(8.)).flex().justify_center()
        .child(content)
}

/// Unified slim footer strip for structured viewers (Archive, JSON Tree, Database, Audio).
pub(crate) fn footer_bar(theme: &ThemeSnapshot) -> Div {
    let surface = chrome_color(theme);
    let ink = super::markdown_view::colors::readable(theme.muted, surface, 4.5);
    let bottom_radius = ui_style::inset_radius(ui_style::CornerRadii::new(theme).surface, 1.);
    div().w_full().min_w_0().min_h(px(28.)).flex_shrink_0()
        .flex().items_center().justify_between().gap(px(theme.gap))
        .px(px((theme.gap * 1.25).max(10.))).py(px(3.))
        .rounded_b(px(bottom_radius))
        .border_t_1().border_color(divider_color(theme))
        .bg(ui_style::surface(theme, surface))
        .font(ui_style::font(theme))
        .text_size(px((theme.details_font_size - 0.5).max(11.5)))
        .text_color(rgb(ink))
}

/// Compact rounded file-type icon badge matching FilesMate's type palette.
pub(crate) fn file_badge(theme: &ThemeSnapshot, name: &str, is_dir: bool, glyph: Glyph, edge: f32) -> Div {
    let (fill, ink) = ui_style::type_badge_colors(theme, name, is_dir);
    let radius = (edge * 0.28).clamp(5., 8.);
    div().size(px(edge)).flex_none().flex().items_center().justify_center()
        .rounded(px(radius)).bg(rgb(fill))
        .child(ui_style::glyph(glyph, (edge * 0.56).clamp(13., 16.), ink))
}

pub(crate) fn chrome_color(theme: &ThemeSnapshot) -> u32 {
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

pub(crate) fn file_glyph(path: &std::path::Path, is_dir: bool) -> Glyph {
    if is_dir { return Glyph::Folder; }
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase();
    match extension.as_str() {
        "png" | "apng" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "tiff" | "tif" | "heic" | "ico" | "avif" => Glyph::Picture,
        "mp4" | "m4v" | "mkv" | "mov" | "webm" | "avi" | "wmv" | "wav" | "mp3" | "m4a" | "flac" | "aac" | "ogg" | "wma" => Glyph::Media,
        "zip" | "7z" | "tar" | "gz" | "rar" => Glyph::Files,
        "exe" | "msi" | "lnk" => Glyph::Application,
        _ => Glyph::Document,
    }
}

pub(super) fn file_details(file: &LocatedFile, information: Option<&super::FileInformation>, aggregate: bool) -> (Glyph, String) {
    if aggregate { return (Glyph::Files, String::new()); }
    let info = information.filter(|info| &info.file == file);
    let extension = file.path.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase();
    let tr = fm_settings::localization::tr;
    let is_dir = info.is_some_and(|info| info.is_dir);
    let glyph = file_glyph(&file.path, is_dir);
    let kind = if is_dir {
        tr("文件夹").to_owned()
    } else {
        match extension.as_str() {
            "md" | "markdown" => "Markdown".to_owned(),
            "" => tr("文件").to_owned(),
            _ => fm_settings::localization::format("{} 文件", &[("0", extension.to_ascii_uppercase())]),
        }
    };
    let mut fields = vec![kind];
    if let Some(info) = info.filter(|info| crate::directory_read_status::usable_metadata_fields(&info.verification, info.attributes)) {
        if let Some(bytes) = info.size { fields.push(columns::format_size(bytes)); }
        if info.modified_ms != 0 { fields.push(columns::format_local_timestamp(info.modified_ms)); }
    }
    (glyph, fields.join(" · "))
}

pub(super) fn identity(theme: &ThemeSnapshot, title: String, details: &str, glyph: Glyph, is_dir: bool, hint: String) -> Stateful<Div> {
    let metrics = metrics(theme);
    let badge_edge = (title_action_edge(theme) - 2.).clamp(24., 28.);
    let title_font = (metrics.title_font + 0.5).clamp(13.5, 16.);
    let foreground = super::markdown_view::colors::surface(theme, chrome_color(theme));
    let detail_font = (theme.details_font_size * 0.88).min(title_font * 0.84);
    let hint_theme = foreground.clone();
    div().id("preview-title-drag").w_full().min_w_0().h(px(title_height(theme)))
        .flex().items_center().gap(px(theme.gap * 0.9)).window_control_area(WindowControlArea::Drag)
        .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into())
        .child(file_badge(theme, &title, is_dir, glyph, badge_edge))
        .child(div().flex_1().min_w_0().flex().flex_col().gap(px(1.)).overflow_hidden()
            .child(div().w_full().min_w_0().text_color(rgb(foreground.text))
                .font_weight(FontWeight(theme.font_weight.max(600) as f32)).line_height(relative(1.2))
                .child(ui_elided_label::label(title, title_font, ui_elided_label::Elide::Middle).with_inherited_line_height()))
            .when(!details.is_empty(), |d| d.child(div().w_full().min_w_0().text_color(rgb(foreground.muted))
                .line_height(relative(1.18)).child(ui_elided_label::label(details.to_owned(), detail_font, ui_elided_label::Elide::Tail).with_inherited_line_height()))))
}

/// Type tools share the header surface and occupy a row only for actions or a page label.
pub(crate) fn type_toolbar(theme: &ThemeSnapshot, left: Option<AnyElement>, right: Option<AnyElement>) -> Stateful<Div> {
    div().id("preview-type-toolbar").w_full().min_w_0().flex().items_center()
        .font(crate::ui_style::font(theme))
        .min_h(px((metrics(theme).toolbar_height).clamp(36., 42.))).flex_shrink_0()
        .px(px((theme.gap * 1.25).max(10.))).py(px(4.))
        .gap(px(theme.gap)).border_b_1().border_color(divider_color(theme))
        .bg(ui_style::surface(theme, tool_surface(theme)))
        .child(div().flex_1().min_w_0().flex().items_center().children(left))
        .children(right.map(|right| div().flex_shrink_0().child(right)))
}
