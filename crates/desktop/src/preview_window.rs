#[path = "preview_ui/office_pages67.rs"]
pub(crate) mod office_pages67;
#[path = "preview_ui/office_navigation.rs"]
pub(crate) mod office_navigation;
#[path = "preview_ui/worksheet.rs"]
pub(crate) mod worksheet;
#[path = "preview_ui/pdf_wheel.rs"]
mod zoom_wheel;
#[path = "preview_ui/window_frame.rs"]
mod window_frame;
pub(crate) use window_frame::install_resize_edges;
#[path="preview_ui/workbook_tabs68.rs"] mod workbook_tabs68;

const OFFICE_VIEW: u64 = 176;
const READER_ZOOM_RESET: u64 = 177;
use crate::{OperationHub, next, record, semantic};
use fm_application::{Event, Runtime, RuntimeWake, Session};
use fm_contracts::*;
use gpui::{prelude::*, *};
use std::{sync::Arc, time::Duration};
#[path = "preview_ui/information.rs"]
mod information;
pub use information::{information_view, information_view_with_density, DetailsDensity};
#[path = "preview_ui/event_pump.rs"]
pub(crate) mod event_pump;
#[path = "preview_ui/retention.rs"]
pub(crate) mod retention;
#[path = "preview_ui/markdown.rs"]
pub(crate) mod markdown_view;
#[path = "preview_ui/text_reader.rs"] pub(crate) mod text_reader;
#[path = "preview_ui/json_reader.rs"] pub(crate) mod json_reader;
#[path = "preview_ui/header_layout.rs"] mod header_layout;
#[path = "preview_ui/display_target.rs"] mod display_target;
#[path = "preview_ui/size_memory.rs"] pub(crate) mod size_memory;
#[path = "preview_ui/size_preferences.rs"] pub(crate) mod size_preferences;
#[path = "preview_ui/size_native.rs"] mod size_native;
#[path = "preview_ui/pdf_controls.rs"] pub(crate) mod pdf_controls;
#[path = "preview_ui/pdf_navigation.rs"] pub(crate) mod pdf_navigation;
#[path = "preview_ui/pdf_navigation_ui.rs"] pub(crate) mod pdf_navigation_ui;
#[path = "preview_ui/pdf_reader.rs"] pub(crate) mod pdf_reader;
#[path = "preview_ui/pdf_scroll.rs"] mod pdf_scroll;
#[path = "preview_ui/pdf_reader_host.rs"] pub(crate) mod pdf_reader_host;
#[path = "preview_ui/pdf_text_host.rs"] pub(crate) mod pdf_text_host;
#[path = "preview_ui/pdf_text_controls.rs"] pub(crate) mod pdf_text_controls;
#[path = "preview_ui/window_placement.rs"] pub(crate) mod window_placement;
#[path = "preview_ui/native_visibility_trace.rs"] mod native_visibility_trace;
#[path = "preview_ui/content_layout.rs"] mod content_layout;
#[path = "preview_ui/common_header.rs"] pub(crate) mod common_header;
#[path = "preview_ui/floating_capsule.rs"] pub(crate) mod floating_capsule;
#[path = "preview_ui/zoom_pill.rs"] pub(crate) mod zoom_pill;
#[path = "preview_ui/body_style.rs"] pub(crate) mod body_style;
#[path = "preview_ui/catalog_body.rs"] pub(crate) mod catalog_body;
#[path = "preview_ui/archive_status.rs"] mod archive_status;
#[path = "preview_ui/folder_size_host.rs"] mod folder_size_host;
#[path = "preview_ui/gallery.rs"] mod gallery;
#[path = "preview_ui/database.rs"] pub(crate) mod database;
#[path = "preview_ui/image_tools.rs"] pub(crate) mod image_tools;
#[path = "preview_ui/animation_playback.rs"] pub(crate) mod animation_playback;
#[path="preview_ui/animation_visible.rs"]pub(crate)mod animation_visible;
#[path = "preview_ui/image_host.rs"] mod image_host;
#[path = "preview_ui/image_pan.rs"] pub(crate) mod image_pan;
#[path = "preview_ui/image_wheel.rs"] pub(crate) mod image_wheel;
#[path = "preview_ui/image_detail_host.rs"] mod image_detail_host;
#[path = "preview_ui/information_card.rs"] mod information_card;
pub(crate) use information_card::{launcher as launcher_information_view, render as information_card_view};
#[path = "preview_ui/audio_source_binding.rs"] mod audio_source_binding;
#[path = "preview_ui/fallback_body.rs"] pub(crate) mod fallback_body;
#[path = "preview_ui/fallback_model.rs"] pub(crate) mod binary_model;
use fm_application::preview_model::pdf;
/// Thin presentation callback supplied by the central command/icon catalog.
/// Arguments are command key, fallback label, checked and enabled state; no catalog is stored here.
pub type CommandRenderer =
    std::rc::Rc<dyn Fn(&str, &str, bool, bool, &mut App) -> (String, AnyElement)>;
pub(crate) type FollowingSelection = (
    crate::workspace_host::selected_file::Shared,
    std::rc::Rc<dyn Fn(&mut App)>,
);
pub(crate) fn is_preview_image(path: &std::path::Path) -> bool {
    fm_preview::thumbnails::is_image(path)
        || path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ico") || ext.eq_ignore_ascii_case("svg"))
}

fn follows_file(selection: Option<&fm_application::preview_model::Selection>, file: &LocatedFile) -> bool {
    selection.is_some_and(|selection| {
        selection.file.volume == file.id.volume && selection.file.object == file.id.object
            && selection.file.path == file.path
    })
}

struct HeldImage {
    picture: Arc<RenderImage>,
    frame: usize,
    geometry: Option<image_pan::Geometry>,
    zoom: f32,
    detail: Option<image_detail_host::Cached>,
}

struct ImagePrefetch {
    files: Vec<LocatedFile>,
    edge: u32,
    cancel: Cancel,
    _task: Task<()>,
}

impl Drop for ImagePrefetch {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Read-only navigation binding supplied by the owning Browser. The host rechecks the file and view.
#[derive(Clone)]
pub struct FileNavigation {
    pub file: LocatedFile,
    pub index: usize,
    pub total: usize,
    pub playlist_rows: std::rc::Rc<[(LocatedFile, usize)]>,
    /// When previewing an image, lists only same-type image rows `(file, view_index)` in view order.
    pub image_rows: std::rc::Rc<[(LocatedFile, usize)]>,
    pub select: std::rc::Rc<dyn Fn(usize, &mut App)>,
}
impl FileNavigation {
    fn index_for(&self, file: &LocatedFile) -> Option<usize> {
        if &self.file == file {
            return Some(self.index);
        }
        self.image_rows
            .iter()
            .chain(self.playlist_rows.iter())
            .find_map(|(candidate, index)| (candidate == file).then_some(*index))
    }

    fn image_position(&self, file: &LocatedFile) -> Option<(usize, usize)> {
        if self.image_rows.is_empty() {
            return None;
        }
        let pos = self
            .image_rows
            .iter()
            .position(|(candidate, idx)| candidate == file || (file == &self.file && *idx == self.index))?;
        Some((pos, self.image_rows.len()))
    }

    fn display_total(&self) -> usize {
        if !self.image_rows.is_empty() {
            self.image_rows.len()
        } else {
            self.total
        }
    }

    fn neighbor(&self, index: usize, forward: bool) -> Option<usize> {
        if !self.image_rows.is_empty() {
            let pos = self.image_rows.iter().position(|(_, idx)| *idx == index)?;
            let next_pos = if forward {
                pos.checked_add(1).filter(|p| *p < self.image_rows.len())?
            } else {
                pos.checked_sub(1)?
            };
            return Some(self.image_rows[next_pos].1);
        }
        if forward {
            index.checked_add(1).filter(|next| *next < self.total)
        } else {
            index.checked_sub(1)
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInformation {
    pub attributes: Option<u32>,
    pub verification: EntryVerification,
    pub file: LocatedFile,
    pub name: String,
    pub is_dir: bool,
    pub size: Option<u64>,
    pub modified_ms: u64,
    pub created_ms: Option<u64>,
    pub accessed_ms: Option<u64>,
}
impl FileInformation {
    pub fn from_entry(entry: &Entry) -> Self {
        Self {
            attributes:entry.details.attributes,
            verification:entry.details.verification.clone(),
            file: entry.file.clone(),
            name: entry.name.clone(),
            is_dir: entry.is_dir,
            size: (!entry.is_dir).then_some(entry.size),
            modified_ms: entry.modified_ms,
            created_ms: entry.details.created_ms,
            accessed_ms: entry.details.accessed_ms,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PaneMode {
    Preview,
    Information,
}
/// Shared mode controls for the card and Host sidebar. Host supplies routes and UI state, not a second model.
#[allow(clippy::too_many_arguments)]
pub fn pane_tabs<T: 'static>(
    current: PaneMode,
    theme: &ThemeSnapshot,
    nodes: [u64; 3],
    frame: &semantic::Frame,
    routes: [semantic::Route; 2],
    focus: [FocusHandle; 2],
    on_change: fn(&mut T, PaneMode, &mut Context<T>),
    renderer: Option<&CommandRenderer>,
    cx: &mut Context<T>,
) -> semantic::Semantic {
    pane_tabs_in_surface(
        current, theme, nodes, frame, routes, focus, on_change, renderer, true, false, false, None, cx,
    )
}
#[allow(clippy::too_many_arguments)]
fn pane_tabs_in_surface<T: 'static>(
    current: PaneMode,
    theme: &ThemeSnapshot,
    nodes: [u64; 3],
    frame: &semantic::Frame,
    routes: [semantic::Route; 2],
    focus: [FocusHandle; 2],
    on_change: fn(&mut T, PaneMode, &mut Context<T>),
    renderer: Option<&CommandRenderer>,
    compact: bool,
    underline: bool,
    icon_only: bool,
    radius: Option<f32>,
    cx: &mut Context<T>,
) -> semantic::Semantic {
    let mut segment_theme = theme.clone();
    if radius.is_some() {
        segment_theme.canvas = crate::ui_style::blend(theme.canvas, common_header::chrome_color(theme), 0.65);
    }
    let group = crate::ui_style::ChoiceGroup::new(
        ("preview-pane-mode", nodes[2]),
        Some(nodes[usize::from(current == PaneMode::Information)]),
        &segment_theme,
    );
    let preview_metrics=common_header::metrics(theme);
    let group = if let Some(inner) = radius {
        group.segment_surface(inner, crate::ui_style::PdfChromeRadii::new(theme).frame)
    } else if underline { group.underline_surface() } else { group.transparent_segments(preview_metrics.mode_height*0.5) };
    let mut row = div().flex().items_center().gap(px(if underline {theme.gap} else {0.})).flex_shrink_0()
        .when(underline, |d|d.flex_wrap())
        .when(radius.is_some(), |d|d.p(px(2.)).gap(px(2.)));
    for (index, mode, key, label) in [
        (0, PaneMode::Preview, "preview-content", fm_settings::localization::tr("预览")),
        (1, PaneMode::Information, "preview-information", fm_settings::localization::tr("信息")),
    ] {
        let checked = current == mode;
        let (label, body) = renderer
            .map(|render| render(key, label, checked, true, cx))
            .unwrap_or_else(|| {
                let visual = if icon_only {
                    crate::ui_style::glyph_inherited(
                        if index == 0 { crate::ui_catalog::Glyph::Preview } else { crate::ui_catalog::Glyph::Info },
                        preview_metrics.mode_font.max(12.),
                    )
                } else {
                    div().child(label.to_owned())
                };
                (label.to_owned(), visual.into_any_element())
            });
        let mode_surface = if checked { theme.selected } else { segment_theme.canvas };
        let mode_ink = markdown_view::colors::readable(if checked { theme.text } else { theme.muted }, mode_surface, 4.5);
        let hint = label.clone();
        let hint_theme = theme.clone();
        let handle = focus[index].clone();
        let click_focus = handle.clone();
        let tab_focus = focus.clone();
        row = row.child(
            group.item(
                nodes[index],
                semantic::element(
                    div().font(crate::ui_style::font(theme)).text_color(rgb(if radius.is_some() { mode_ink } else if checked { theme.text } else { theme.muted }))
                    .id(("preview-mode", nodes[index]))
                    // QuickPreview uses 10/4 DIP padding; sidebar uses 12/6.
                    .px(px(theme.gap * if compact { 1.25 } else { 1.5 }))
                    .py(px(theme.gap * if compact { 0.5 } else { 0.75 }))
                    .min_h(px(if compact {
                        theme.row_height
                    } else {
                        crate::ui_style::Metrics::new(theme).control_height
                    }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(!underline, |d| d.h(px(preview_metrics.mode_height)).min_h(px(preview_metrics.mode_height))
                        .py_0().px(px(10.)).text_size(px(preview_metrics.mode_font))
                        .font_weight(if checked{FontWeight::SEMIBOLD}else{FontWeight::NORMAL}))
                     .when(icon_only, |d| d.w(px(preview_metrics.action_edge)).px_0()
                         .tooltip(move |_, cx| cx.new(|_| crate::ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into()))
                    .line_height(relative(1.35))
                    .track_focus(&handle)
                    .child(body)
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                        if e.is_keyboard() {
                            cx.stop_propagation();
                            return;
                        }
                        on_change(s, mode, cx);
                        w.focus(&click_focus);
                        cx.stop_propagation();
                    }))
                    .on_key_down(cx.listener(
                        move |s, e: &KeyDownEvent, w, cx| {
                            let target = match e.keystroke.key.as_str() {
                                "enter" | "space" => index,
                                "left" | "home" => 0,
                                "right" | "end" => 1,
                                _ => return,
                            };
                            if e.is_held && matches!(e.keystroke.key.as_str(), "enter" | "space") {
                                cx.stop_propagation();
                                return;
                            }
                            on_change(
                                s,
                                if target == 0 {
                                    PaneMode::Preview
                                } else {
                                    PaneMode::Information
                                },
                                cx,
                            );
                            w.focus(&tab_focus[target]);
                            // Arrows inside the tablist must not also navigate files.
                            cx.stop_propagation();
                        },
                    )),
                    nodes[index],
                    nodes[2],
                    fm_platform_windows::accessibility::Role::Tab,
                    label,
                    Some(routes[index].clone()),
                    Some(handle),
                    frame,
                )
                .selected(checked),
            ),
        );
    }
    let surface = group.finish(row);
    let surface = if radius.is_some() {
        div().flex_none().rounded(px(crate::ui_style::PdfChromeRadii::new(theme).frame))
            .shadow(vec![crate::ui_style::choice_shadow(theme)]).child(surface).into_any_element()
    } else { surface };
    semantic::element(
        surface,
        nodes[2],
        1,
        fm_platform_windows::accessibility::Role::TabList,
        fm_settings::localization::tr("预览视图"),
        None,
        None,
        frame,
    )
}
#[derive(Default)]
pub struct Selection {
    pub file: Option<LocatedFile>,
    pub revision: u64,
    pub count: usize,
    pub sample: Vec<LocatedFile>,
    pub information: Option<FileInformation>,
}
impl Selection {
    pub fn set_information(&mut self, entry: Option<&Entry>) -> bool {
        let information = entry
            .filter(|entry| Some(&entry.file) == self.file.as_ref())
            .map(FileInformation::from_entry);
        if self.information == information {
            return false;
        }
        self.information = information;
        self.revision += 1;
        true
    }
    /// Receives the actor's total; samples come from already cached rows, never another directory model.
    pub fn replace(
        &mut self,
        file: Option<LocatedFile>,
        count: usize,
        sample: impl Iterator<Item = LocatedFile>,
    ) -> bool {
        let count = count.max(usize::from(file.is_some()));
        let sample: Vec<_> = sample.take(8).collect();
        if self.file == file && self.count == count && self.sample == sample {
            return false;
        }
        if self.file != file {
            self.information = None;
        }
        self.file = file;
        self.count = count;
        self.sample = sample;
        self.revision += 1;
        true
    }
}
/// The same empty-content label can be reused by the main/search preview pane.
pub fn preview_label(text: &str, has_visual: bool) -> String {
    if text.is_empty() && !has_visual {
        fm_settings::localization::tr("暂无可显示的预览内容").into()
    } else {
        text.to_owned()
    }
}
/// Presentation only: preserves backend text and reads the caller's central snapshot.
pub fn preview_text(text: &str, has_visual: bool, theme: &ThemeSnapshot) -> Div {
    let label = preview_label(text, has_visual);
    if label.is_empty() {
        // A visual-only preview must not gain an empty padded text row below it.
        return div().min_w_0().w_full();
    }
    let content = div()
        .min_w_0()
        .w_full()
        .font(crate::ui_style::font(theme))
        .text_size(px(theme.details_font_size))
        .font_weight(FontWeight(theme.font_weight as f32))
        .px(px(theme.gap * 1.5))
        .py(px(theme.gap))
        .line_height(px((theme.details_font_size * 20. / 13.).max(20.)))
        .text_color(rgb(if text.is_empty() {
            theme.muted
        } else {
            theme.text
        }))
        .child(label);
    body_style::workspace(theme).w_full().min_w_0().p(px(body_style::inset(theme)))
        .child(body_style::panel(content, theme, theme.raised))
}

/// Image metadata occupies whole fixed lines; the image receives the remainder.
pub fn information_text(file: &LocatedFile, information: Option<&FileInformation>) -> String {
    let mut lines = vec![
        fm_settings::localization::format("文件名：{}", &[("0", format!("{}", file.path.file_name().unwrap_or_default().to_string_lossy()))]),
        fm_settings::localization::format("位置：{}", &[("0", format!("{}", file.path.display()))]),
    ];
    if let Some(info) = information.filter(|info| info.file == *file) {
        if let Some(notice)=crate::directory_read_status::notice(&info.verification) {lines.push(notice.to_owned());}
        if !crate::directory_read_status::usable_metadata_fields(&info.verification,info.attributes) {return lines.join("\n");}
        lines.push(fm_settings::localization::format("类型：{}", &[("0", format!("{}", if info.is_dir {
                fm_settings::localization::tr("文件夹").into()
            } else {
                file.path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .filter(|ext| !ext.is_empty())
                    .map(|ext| fm_settings::localization::format("{} 文件", &[("0", format!("{}", ext.to_ascii_uppercase()))]))
                    .unwrap_or_else(|| fm_settings::localization::tr("文件").into())
            }))]));
        if let Some(size) = info.size {
            lines.push(fm_settings::localization::format("大小：{size} 字节", &[("size", format!("{}", size))]));
        }
        lines.push(fm_settings::localization::format("修改时间：{}", &[("0", format!("{}", crate::columns::format_local_timestamp(info.modified_ms)))]));
        if let Some(created) = info.created_ms {
            lines.push(fm_settings::localization::format("创建时间：{}", &[("0", format!("{}", crate::columns::format_local_timestamp(created)))]));
        }
        if let Some(accessed) = info.accessed_ms {
            lines.push(fm_settings::localization::format("访问时间：{}", &[("0", format!("{}", crate::columns::format_local_timestamp(accessed)))]));
        }
    } else {
        lines.push(fm_settings::localization::tr("详细信息暂不可用").into());
    }
    lines.join("\n")
}
pub fn render_image(p: fm_application::PreviewPixels) -> Arc<RenderImage> {
    let buffer =
        image::RgbaImage::from_raw(p.width, p.height, p.bgra).expect("bounded verified pixels");
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}
pub struct PreviewWindow {
    file: LocatedFile,
    session: Session,
    runtime: Runtime,
    events: event_pump::EventPump,
    event_task: Option<Task<()>>,
    native_visibility_trace: Option<native_visibility_trace::Observer>,
    size_observer: Option<size_native::Observer>,
    user_size_record: Option<size_memory::Record>,
    loading_task: Option<Task<()>>,
    loading: bool,
    loading_hint: bool,
    load_generation: u64,
    displayed: Option<(LocatedFile, u32)>,
    content_revision: usize,
    animate_next: bool,
    return_focus: Option<std::rc::Rc<dyn Fn(&mut App)>>,
    content_height: Option<f32>,
    document_choice_width: f32,
    document_choice_font: f32,
    code_wrap: bool,
    text: UiText,
    image: Option<Arc<RenderImage>>,
    held_image: Option<HeldImage>,
    image_prefetch: Option<ImagePrefetch>,
    following_image_wait: Option<Task<()>>,
    image_animated: bool,
    image_zoom: f32,
    image_detail: image_detail_host::Host,
    image_pan: std::rc::Rc<std::cell::RefCell<image_pan::State>>,
    capsule_drag: floating_capsule::CapsuleDrag,
    zoom_pill: zoom_pill::ZoomPillState,
    reader_zoom_input: Entity<crate::input::Input>,
    scrubber: floating_capsule::ScrubberState,
    pin_epoch: u64,
    search_flyout_epoch: u64,
    search_hit_input: Entity<crate::input::Input>,
    tree_search_open: bool,
    tree_search_query: Entity<crate::input::Input>,
    image_wheel_switch_at: Option<std::time::Instant>,
    image_focus: [FocusHandle; 9],
    fallback_focus: [FocusHandle;2],
    fallback_actions: Vec<u8>,
    default_open_error: Option<String>,
    archive_extract_note: Option<String>,
    image_actions: Vec<image_tools::Action>,
    image_gesture: image_tools::TimelineGesture,
    animation_playback: animation_playback::Playback,
    animation_reduce_motion:bool,
    animation_task: Option<Task<()>>,
    image_request_edge: u32,
    image_decoded_edge: u32,
    image_resize_task: Option<Task<()>>,
    auto_size_pending: bool,
    preview_size_pending: bool,
    steady_navigation: bool,
    navigation_load: Option<Task<()>>,
    information_restore_size: Option<Size<Pixels>>,
    information_needs_fit: bool,
    media: Option<Entity<crate::media_controls::MediaView>>,
    office: Option<Entity<crate::office_native::NativeOffice>>,
    office_content_view: Option<bool>,
    inactive_check: Option<Task<()>>,
    office_find: bool,
    office_find_focus: bool,
    office_pages: office_pages67::Pages,
    office_navigation: office_navigation::Navigation,
    worksheet: worksheet::Grid,
    worksheet_focus: FocusHandle,
    reader_zoom: u16,
    window_frame: window_frame::Frame,
    workbook_tabs:workbook_tabs68::Bar,
    office_view_focus: FocusHandle,
    pinned: bool,
    mode: PaneMode,
    information: Option<FileInformation>,
    navigation: Option<FileNavigation>,
    command_renderer: Option<CommandRenderer>,
    available: bool,
    aggregate: bool,
    gallery: Option<gallery::Gallery>,
    database: Option<database::Database>,
    page: u32,
    pages: Option<u32>,
    pdf: pdf::State,
    pdf_page_size: Option<pdf::Size>,
    pdf_painting: Option<pdf::Painting>,
    pdf_viewport: Option<pdf::Viewport>,
    pdf_scroll: ScrollHandle,
    pdf_pending: Option<(Ticket, pdf::RenderKey)>,
    pdf_decoded: Option<(u32, pdf::Rotation, u32)>,
    pdf_attempted: Option<(u32, pdf::Rotation, u32)>,
    pdf_request_edge: u32,
    pdf_resize_task: Option<Task<()>>,
    pdf_binding: Option<(LocatedFile, Option<u64>, Option<u64>)>,
    pdf_reading_changed: bool,
    pdf_page_input: Entity<crate::input::Input>,
    pdf_zoom_input: Entity<crate::input::Input>,
    pdf_input_error: Option<UiText>,
    pdf_read_error: Option<UiText>,
    pdf_reader: pdf_reader_host::Controller,
    pdf_text: pdf_text_host::Controller,
    pdf_query: Entity<crate::input::Input>,
    pdf_text_focus: FocusHandle,
    pdf_text_button_focus:[FocusHandle;10],
    pdf_outline_focus:std::collections::BTreeMap<u32,FocusHandle>,
    pdf_document_generation: u64,
    pdf_fullscreen_transition: Option<Task<()>>,
    pdf_menu: Option<Entity<crate::chrome_ui::menu::MenuView>>,
    pdf_menu_subscription: Option<Subscription>,
    pdf_menu_bounds: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    pdf_menu_focus: std::rc::Rc<std::cell::RefCell<std::collections::BTreeMap<u64, FocusHandle>>>,
    pdf_menu_requests: Vec<u64>,
    pdf_page_requests: Vec<u32>,
    pdf_thumb_focus: std::collections::BTreeMap<u32, FocusHandle>,
    pdf_input_editing: bool,
    theme: Entity<ThemeSnapshot>,
    selection: Entity<Selection>,
    selection_subscription: Option<Subscription>,
    shared_data: Option<crate::workspace_host::selected_file::Shared>,
    data_selection: Option<fm_application::preview_model::Selection>,
    data_ticket: Option<Ticket>,
    document: Option<Arc<fm_application::preview_model::markdown::Document>>,
    catalog: Option<fm_application::PreviewCatalog>,
    archive_tree: catalog_body::ArchiveTree,
    folder_size: crate::folder_size_preview::State,
    markdown_images: markdown_view::ImageCache,
    markdown_navigation: markdown_view::Navigation,
    local_document_mode: fm_application::preview_model::markdown::Mode,
    bridge: Option<semantic::NativeBridge>,
    hwnd: isize,
    commands: Vec<u8>,
    seeks: Vec<f64>,
    volumes: Vec<f64>,
    focus_request: Option<u64>,
    markdown_frame: Option<semantic::Frame>,
    markdown_actions: Vec<(markdown_view::outline_a11y::Run, fm_platform_windows::accessibility::Action, Option<fm_platform_windows::accessibility::ActionData>)>,
    epoch: u64,
    focus: FocusHandle,
    button_focus: [FocusHandle; 33],
    focus_visibility: semantic::FocusVisibility,
    follow_data: Option<crate::workspace_host::selected_file::Shared>,
    follow_registration: Option<(std::rc::Rc<std::cell::RefCell<Option<WindowHandle<Self>>>>, WindowHandle<Self>)>,
    retention_owner: crate::workspace_host::selected_file::Shared,
    retention: Option<retention::CardRetention>,
    budget_snapshot: (usize, usize),
}
pub(crate) fn native_retention(owner: &crate::workspace_host::selected_file::Shared, id: u64) -> retention::CardRetention {
    let admit = owner.clone();
    let release = owner.clone();
    retention::CardRetention::new(id,
        std::rc::Rc::new(move |id, pinned, bytes| admit.borrow_mut().retain_native(id, pinned, bytes)),
        std::rc::Rc::new(move |id| release.borrow_mut().release_native(id)))
}
impl PreviewWindow {
    fn shared_preview_data(&self) -> Option<&crate::workspace_host::selected_file::Shared> {
        if self.gallery.is_some() { None } else { self.shared_data.as_ref() }
    }

    fn cancel_preview(&mut self) {
        self.image_prefetch = None;
        self.following_image_wait = None;
        self.database = None;
        self.default_open_error = None;
        self.folder_size.clear();
        self.cancel_image_detail();
        self.animation_task = None;
        self.image_gesture.reset();
        self.capsule_drag.cancel_drag();
        self.image_resize_task = None;
        self.pdf_text.cancel();
        self.cancel_pdf_render();
    }
    fn cancel_pdf_render(&mut self) {
        self.navigation_load = None;
        self.pdf_reader.cancel();
        self.pdf_text.cancel_metadata_pending();
        self.pdf_resize_task = None;
        self.pdf_pending = None;
        self.session.cancel(Lane::Preview);
        if let (Some(data), Some(ticket)) = (&self.shared_data, self.data_ticket.take()) {
            data.borrow_mut().suspend(ticket);
        }
    }
    fn pdf_file_binding(&self, file: &LocatedFile, cx: &App) -> (LocatedFile, Option<u64>, Option<u64>) {
        if let Some(selection) = self.data_selection.as_ref().filter(|s| s.file.volume == file.id.volume
            && s.file.object == file.id.object && s.file.path == file.path) {
            return (file.clone(), Some(selection.version.size), Some(selection.version.modified_ms));
        }
        let information = self.selection.read(cx).information.as_ref().filter(|info| info.file == *file);
        (file.clone(), information.and_then(|info| info.size), information.map(|info| info.modified_ms))
    }
    fn pdf_document(&self) -> Option<pdf_navigation::Document> {
        let (file, Some(size), Some(modified_ms)) = self.pdf_binding.as_ref()? else { return None; };
        Some(pdf_navigation::Document { file: file.clone(), size: *size, modified_ms: *modified_ms })
    }
    fn remember_pdf_position(&mut self, cx: &mut Context<Self>) {
        self.pdf_reading_changed = true;
        if let (Some(document), Some(anchor)) = (self.pdf_document(), self.pdf_reader.reading_anchor()) {
            pdf_navigation::remember_position(document, anchor, cx);
        }
    }
    fn reset_pdf(&mut self, cx: &mut Context<Self>) {
        self.pdf_reading_changed = false;
        self.pdf_text.reset(cx);self.pdf_outline_focus.clear();
        self.pdf_query.update(cx,|q,cx|{q.buffer=Default::default();cx.notify();});
        let base = self.pdf_base_bytes(&self.text,cx); let pinned = self.pinned;
        let retention = &mut self.retention;
        self.pdf_reader.reset(|cache| retention.as_mut().is_some_and(|retention|
            retention.retain(pinned, base.saturating_add(cache))), cx);
        self.pdf_document_generation = self.pdf_document_generation.wrapping_add(1);
        self.discard_pdf_menu(); self.pdf_thumb_focus.clear(); self.pdf_page_requests.clear();
        self.pdf.reset(); self.pdf.apply(pdf::Action::FitWidth); self.pdf_page_size = None; self.pdf_painting = None; self.pdf_pending = None;
        self.pdf_decoded = None; self.pdf_attempted = None; self.pdf_resize_task = None; self.pdf_scroll = ScrollHandle::new(); self.pdf_input_error = None; self.pdf_read_error = None;
        self.sync_pdf_page_input(cx);
    }
    fn sync_pdf_zoom_input(&self, cx: &mut Context<Self>) {
        let text = format!("{:.0}%", self.pdf.effective_percent());
        if self.pdf_zoom_input.read(cx).buffer.text == text { return; }
        self.pdf_zoom_input.update(cx, |input, cx| {
            let end = text.len();
            input.buffer = TextBuffer { text, selection: end..end, anchor: end, ..Default::default() };
            cx.notify();
        });
    }

    fn submit_pdf_zoom(&mut self, cx: &mut Context<Self>) {
        let draft = self.pdf_zoom_input.read(cx).buffer.text.trim();
        let digits = draft.strip_suffix('%').unwrap_or(draft).trim_end();
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(percent) = digits.parse::<u16>() {
                if (pdf::MIN_PERCENT..=pdf::MAX_PERCENT).contains(&percent) {
                    self.pdf_action(pdf::Action::Percent(percent), cx);
                }
            }
        }
        self.sync_pdf_zoom_input(cx);
    }

    fn sync_pdf_page_input(&mut self, cx: &mut Context<Self>) {
        let text = if self.pdf.pages() == 0 { String::new() } else { self.pdf.page_number().to_string() };
        self.pdf_page_input.update(cx, |input, cx| {
            let end = text.len();
            input.buffer = TextBuffer { text, selection: end..end, anchor: end, ..Default::default() };
            cx.notify();
        });
    }
    fn update_pdf_geometry(&mut self, preserve: bool) {
        let native = self.pdf_reader.reader.page_size(self.pdf.page()).or(self.pdf_page_size);
        // Only the scroll surface is authoritative once the reader is bound.
        let viewport = self.pdf_reader.measurement(fm_application::preview_model::pdf_reader::Kind::Full)
            .map(|m|m.viewport).or(self.pdf_viewport);
        let (Some(page), Some(viewport)) = (native, viewport) else { return; };
        let old = self.pdf_painting;
        let old_offset = self.pdf_scroll.offset();
        self.pdf_painting = self.pdf.painting(page, self.pdf_reader.reader.painting_viewport(viewport));
        if preserve {
            if let (Some(previous), Some(current)) = (old, self.pdf_painting) {
                let scroll = current.preserve_center(&previous, pdf::Point::new(-f32::from(old_offset.x), -f32::from(old_offset.y)));
                self.pdf_scroll.set_offset(point(px(-scroll.x), px(-scroll.y)));
            }
        }
    }
    fn sync_pdf_quality(&mut self, cx: &mut Context<Self>) {
        if !self.pdf.set_quality(pdf_controls::quality(cx)) || self.pdf_page_size.is_none() {
            return;
        }
        self.pdf_reader.refresh_rasters();
        self.pdf_read_error = None;
        self.pdf_attempted = None;
        self.update_pdf_geometry(false);
        self.schedule_pdf_resolution(cx);
    }
    fn schedule_pdf_resolution(&mut self, cx: &mut Context<Self>) {
        if self.pdf_reader.reader.pages() > 0 { self.update_pdf_reader(cx); return; }
        if self.mode != PaneMode::Preview || !self.available || self.pdf_page_size.is_none() { return; }
        let Some(painting) = self.pdf_painting else { return; };
        if self.pdf_decoded.is_some_and(|(page, rotation, edge)| page == self.pdf.page()
            && rotation == self.pdf.rotation() && edge >= painting.render_edge) { return; }
        // A bounded WinRT raster may round slightly below its requested edge.
        // Completing that request is not a reason to issue it forever again.
        if self.pdf_attempted.is_some_and(|(page, rotation, edge)| page == self.pdf.page()
            && rotation == self.pdf.rotation() && edge >= painting.render_edge) { return; }
        let key = self.pdf.render_key(&painting);
        if self.pdf_pending.is_some_and(|(_, pending)| pending == key) { return; }
        self.pdf_resize_task = Some(cx.spawn(async move |s, cx| {
            Timer::after(Duration::from_millis(120)).await;
            let _ = s.update(cx, |s, cx| {
                if s.available && s.mode == PaneMode::Preview && s.pdf_painting.is_some() {
                    s.capture(s.file.clone(), cx);
                }
            });
        }));
    }
    fn schedule_image_resolution(&mut self, cx: &mut Context<Self>) {
        if self.image_detail.source.is_some(){self.cancel_image_detail();self.image_detail.force=true;self.image_resize_task=None;cx.notify();return;}

        if self.mode != PaneMode::Preview || !self.available || self.loading || self.image.is_none()
            || self.media.is_some() || self.pdf_page_size.is_some() || self.image_animated
            || self.image_decoded_edge.saturating_add(1) < self.image_request_edge { return; }
        let Some(viewport) = self.pdf_viewport else { return; };
        let edge = (viewport.width.max(viewport.height) * viewport.scale * self.image_zoom).ceil().clamp(500., 2000.) as u32;
        if edge <= self.image_request_edge.saturating_add(64) { return; }
        let file = self.file.clone(); let generation = self.load_generation;
        self.image_resize_task = Some(cx.spawn(async move |s, cx| {
            Timer::after(Duration::from_millis(160)).await;
            let _ = s.update(cx, |s, cx| {
                if s.file == file && s.load_generation == generation && s.available && !s.loading
                    && s.mode == PaneMode::Preview && !s.image_animated && s.image.is_some() {
                    // capture cancels the old ticket before beginning a new verified read.
                    s.capture(file, cx);
                }
            });
        }));
    }
    fn pdf_action(&mut self, action: pdf::Action, cx: &mut Context<Self>) {
        self.apply_pdf_action(action, false, cx);
    }

    fn apply_pdf_action(&mut self, action: pdf::Action, bottom: bool, cx: &mut Context<Self>) {
        if self.mode != PaneMode::Preview || !self.available || self.pdf_page_size.is_none() { return; }
        let old_page = self.pdf.page();
        let old_rotation = self.pdf.rotation();
        let prior_zoom = self.pdf.mode();
        let changed = self.pdf.apply(action);
        pdf_navigation::remember_zoom(action, changed, self.pdf.mode(), cx);
        if !changed && !matches!(action, pdf::Action::Jump(_)) {
            if matches!(action,pdf::Action::FitWidth) {self.update_pdf_geometry(false);self.update_pdf_reader(cx);}
            return;
        }
        self.pdf_input_error = None;
        self.pdf_read_error = None;
        self.page = self.pdf.page();
        let anchor = (self.pdf.mode() != prior_zoom).then(|| self.pdf_reader.reading_anchor()).flatten();
        if old_page != self.page { self.pdf_scroll.set_offset(point(px(0.), px(0.))); }
        self.update_pdf_geometry(old_page == self.page);
        if old_rotation != self.pdf.rotation() {
            // Old orientation is never stretched into the new page aspect.
            self.clear_image(cx); self.displayed = None; self.pdf_decoded = None; self.pdf_attempted = None;
        }
        if old_page != self.page { self.sync_pdf_page_input(cx); }
        self.epoch = self.epoch.wrapping_add(1);
        // Explicit actions are immediate. Resize-only detail requests are debounced.
        self.cancel_pdf_render();
        if let Some(anchor) = anchor {
            self.pdf_reader.restore_anchor(anchor);
        } else {
            self.pdf_reader.jump_to(self.pdf.page(), bottom, &self.pdf);
        }
        self.update_pdf_reader(cx);
        if old_page != self.page || matches!(action, pdf::Action::Jump(_)) {
            self.remember_pdf_position(cx);
        }
    }
    fn submit_pdf_page(&mut self, cx: &mut Context<Self>) {
        if self.pdf_page_size.is_none() { return; }
        let number = self.pdf_page_input.read(cx).buffer.text.trim().parse::<u32>().ok();
        if let Some(number) = number.filter(|n| *n > 0 && *n <= self.pdf.pages()) {
            self.pdf_input_error = None; self.open_pdf_page(number - 1, cx);
            self.sync_pdf_page_input(cx);
            cx.notify();
        } else {
            self.pdf_input_error = Some(UiText::format("preview.pdf.page_invalid", &[("pages", self.pdf.pages().to_string())]));
            let bytes = self.pdf_base_bytes(&self.text,cx).saturating_add(self.pdf_reader.surface.images.bytes());
            if !self.retention.as_mut().is_some_and(|retention| retention.retain(self.pinned, bytes)) {
                self.pdf_input_error = Some(UiText::message("preview.retention_budget"));
            }
            cx.notify();
        }
    }
    /// Keep the previously admitted PDF summary and cache. A page failure is one
    /// separately charged message, retained until its full-page request succeeds.
    fn retain_pdf_read_error(&mut self, error: UiText, cx:&App) -> bool {
        let bytes = self.pdf_base_bytes(&self.text,cx)
            .saturating_sub(self.pdf_read_error.as_ref().map_or(0, retention::text_bytes))
            .saturating_add(retention::text_bytes(&error))
            .saturating_add(self.pdf_reader.surface.images.bytes());
        if self.retention.as_mut().is_some_and(|retention| retention.retain(self.pinned, bytes)) {
            self.pdf_read_error = Some(error);
            true
        } else {
            // A static message has no owned argument allocation. The old image
            // and its existing reservation stay intact; no error payload escapes.
            self.pdf_read_error = Some(UiText::message("preview.retention_budget"));
            record(serde_json::json!({"event":"pdf_retained_error_budget_rejected","file":self.file,"pinned":self.pinned}));
            false
        }
    }
    fn retain_content(&mut self, text: &UiText, document: Option<&fm_application::preview_model::markdown::Document>, pixel_bytes: usize) -> bool {
        let bytes = retention::text_bytes(text)
            .saturating_add(document.map_or(0, |document| document.retained_bytes()))
            .saturating_add(pixel_bytes)
            .saturating_add(self.file.path.as_os_str().len() * 2)
            .saturating_add(self.information.as_ref().map_or(0, |information| information.name.capacity()));
        self.retention.as_mut().is_some_and(|retention| retention.retain(self.pinned, bytes))
    }
    fn pdf_base_bytes(&self, text: &UiText, cx:&App) -> usize {
        retention::text_bytes(text)
            .saturating_add(self.pdf_text.retention_bytes())
            .saturating_add(self.pdf_query.read(cx).buffer.text.capacity())
            .saturating_add(self.pdf_input_error.as_ref().map_or(0, retention::text_bytes))
            .saturating_add(self.pdf_read_error.as_ref().map_or(0, retention::text_bytes))
            .saturating_add(self.file.path.as_os_str().len().saturating_mul(2))
            .saturating_add(self.information.as_ref().map_or(0, |information| information.name.capacity()))
    }
    fn update_pdf_reader(&mut self, cx: &mut Context<Self>) {
        if !self.available || self.mode != PaneMode::Preview || self.pdf_page_size.is_none() { return; }
        if self.pdf_reader.plan(&self.pdf).is_some() {
            if let pdf_reader_host::Schedule::Failed { error, .. } = self.pdf_reader.schedule(&self.runtime, &self.file) {
                let _ = self.retain_pdf_read_error(error.into(), cx);
            }
        }
        self.loading_hint = self.pdf_reader.waiting_for_page(self.page, self.pdf.rotation().degrees());
        cx.notify();
    }
    fn set_pdf_reader_mode(&mut self, mode: fm_application::preview_model::pdf_reader::Mode, cx: &mut Context<Self>) {
        if self.page_disabled_reason(26).is_some() { return; }
        pdf_navigation::remember_layout(mode, cx);
        if self.pdf_reader.set_mode(mode) {
            if self.pdf_text.text_enabled() { self.pdf_text_action(pdf_text_host::Action::ShowPage, cx); }
            self.update_pdf_geometry(false);
            self.update_pdf_reader(cx);
            self.remember_pdf_position(cx);
        }
    }
    fn open_pdf_page(&mut self, page: u32, cx: &mut Context<Self>) {
        if self.pdf_reader.mode() == fm_application::preview_model::pdf_reader::Mode::Overview {
            self.pdf_reader.set_mode(self.pdf_reader.reading_mode());
        }
        self.pdf_action(pdf::Action::Jump(page.saturating_add(1)), cx);
    }

    fn pdf_jump_edge(&mut self, bottom: bool, cx: &mut Context<Self>) {
        if self.pdf_reader.mode() == fm_application::preview_model::pdf_reader::Mode::Overview {
            self.pdf_reader.set_mode(self.pdf_reader.reading_mode());
        }
        let page = if bottom { self.pdf.pages() } else { 1 };
        self.apply_pdf_action(pdf::Action::Jump(page), bottom, cx);
    }
    pub(crate) fn enter_pdf_fullscreen(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !w.is_fullscreen() { self.toggle_pdf_fullscreen(w, cx); }
        else { w.activate_window(); w.focus(&self.focus); }
    }
    fn toggle_pdf_fullscreen(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        // Windows can briefly change activation while replacing the window style.
        self.pdf_fullscreen_transition = Some(cx.spawn(async |view, cx| {
            Timer::after(Duration::from_millis(650)).await;
            let _ = view.update(cx, |s, _| s.pdf_fullscreen_transition = None);
        }));
        w.activate_window();
        w.toggle_fullscreen();
        w.focus(&self.focus);
        cx.notify();
    }
    fn measure_pdf_reader(&mut self, generation: u64, kind: fm_application::preview_model::pdf_reader::Kind,
        measurement: pdf_reader::Measurement, cx: &mut Context<Self>) {
        use fm_application::preview_model::pdf_reader::Kind;
        if generation != self.pdf_document_generation || !self.available || self.mode != PaneMode::Preview { return; }
        let user_scrolled = kind == Kind::Full && self.pdf_reader.user_scrolled(measurement);
        if !self.pdf_reader.set_measurement(kind, measurement) { return; }
        if kind == Kind::Full {
            self.pdf_viewport = Some(measurement.viewport);
            if self.pdf_reader.mode().continuous() {
                if let Some(page) = self.pdf_reader.plan(&self.pdf).map(|plan|plan.body.current_page) {
                    if self.pdf.page() != page {
                        self.pdf.apply(pdf::Action::Jump(page.saturating_add(1))); self.page = self.pdf.page();
                        if !self.pdf_input_editing { self.sync_pdf_page_input(cx); }
                    }
                }
            }
            self.update_pdf_geometry(false);
        }
        self.update_pdf_reader(cx);
        if user_scrolled { self.remember_pdf_position(cx); }
    }
    #[allow(clippy::too_many_arguments)]
    fn admit_pdf_foreground(&mut self, ticket: Ticket, text: UiText,
        pixels: Option<fm_application::PreviewPixels>, pages: Option<u32>, page: u32,
        native_dip: Option<(f32, f32)>, cx: &mut Context<Self>) {
        use fm_application::preview_model::pdf_reader::{Key, Kind, Reason};
        let base = self.pdf_base_bytes(&text,cx);
        let old_cache = self.pdf_reader.surface.images.bytes();
        if !self.retention.as_mut().is_some_and(|retention| retention.retain(self.pinned, base.saturating_add(old_cache))) {
            self.invalidate(UiText::message("preview.retention_budget"), cx); return;
        }
        if self.shared_preview_data().is_some_and(|shared| !crate::workspace_host::selected_file::result(
            shared, ticket, &text, None, pixels.as_ref().map(|p| (p.width, p.height)), pages, page)) {
            self.invalidate(String::new(), cx); return;
        }
        self.data_ticket = None; self.loading = false; self.loading_hint = false; self.loading_task = None;
        let Some(pixels) = pixels else { self.pdf_read_error = Some(UiText::message("preview.pdf.page_unavailable")); return; };
        let edge = pixels.width.max(pixels.height);
        let key = Key { page, rotation: self.pdf.rotation().degrees(), edge: self.pdf_request_edge, kind: Kind::Full, tile: None };
        let pinned = self.pinned; let retention = &mut self.retention;
        let rebound = self.pdf_reader.bind(&self.file, self.pdf_document_generation,
            |cache| retention.as_mut().is_some_and(|retention| retention.retain(pinned, base.saturating_add(cache))), cx);
        // Binding clears the shared reader. Apply popup defaults only to a new
        // document identity/version, preserving choices during ordinary paging.
        if rebound {
            self.pdf_reader.set_mode(fm_application::preview_model::pdf_reader::Mode::Continuous);
            if !self.pdf_reader.thumbnails_enabled() { self.pdf_reader.toggle_thumbnails(); }
        }
        let retention = &mut self.retention;
        let completion = self.pdf_reader.admit_foreground(key, pixels, pages.unwrap_or(0), page, native_dip,
            |cache| retention.as_mut().is_some_and(|retention| retention.retain(pinned, base.saturating_add(cache))), cx);
        self.clear_image(cx); // The cache is the sole persistent owner of PDF pixels.
        self.pdf_pending = None;
        if !completion.accepted {
            self.pdf_read_error = Some(UiText::message(if completion.reason == Some(Reason::Budget) {
                "preview.retention_budget"
            } else { "preview.pdf.page_unavailable" }));
            return;
        }
        self.text = text; self.document = None; self.pdf_read_error = None;
        self.displayed = Some((self.file.clone(), page)); self.pages = pages; self.page = page;
        self.pdf.set_pages(pages.unwrap_or(0)); self.pdf.apply(pdf::Action::Jump(page.saturating_add(1)));
        if rebound {
            let document = self.pdf_document();
            pdf_navigation::restore_reading(document.as_ref(), &mut self.pdf, &mut self.pdf_reader, cx);
            self.page = self.pdf.page();
        }
        self.pdf_page_size = native_dip.map(|(w, h)| pdf::Size::new(w, h));
        self.pdf_decoded = Some((page, self.pdf.rotation(), edge));
        self.pdf_attempted = Some((page, self.pdf.rotation(), self.pdf_request_edge));
        self.sync_pdf_page_input(cx); self.update_pdf_geometry(false); self.update_pdf_reader(cx);
    }
    fn new(
        file: LocatedFile,
        selection: Entity<Selection>,
        theme: Entity<ThemeSnapshot>,
        ops: Entity<OperationHub>,
        remembered_size: Option<size_memory::Record>,
        following: Option<FollowingSelection>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|s, cx| {
            s.drain_size_memory(cx);
            s.drain_native_visibility_trace();
            s.event_task = None;
            s.loading_task = None;
            s.cancel_preview();
            s.pdf_reader.reset(|_| true, cx);
            s.pdf_menu = None;
            s.pdf_menu_subscription = None;
            s.session.cancel(Lane::Directory);
            s.retention = None;
            s.clear_media(cx);
            s.markdown_images.clear(cx);
            if let Some(image) = s.image.take() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        cx.observe(&crate::shared_preferences::entity(cx), |_, _, cx| cx.notify()).detach();
        cx.observe(&theme, |s, theme, cx| {
            s.animate_next = true; s.content_revision = s.content_revision.wrapping_add(1);
            record(
                serde_json::json!({"event":"window_theme","hwnd":s.hwnd,"snapshot":theme.read(cx)}),
            );
            cx.notify();
        })
        .detach();
        let selection_subscription = cx.observe(&selection, |s, selection, cx| s.selection_changed(&selection, cx));
        let pdf_page_input = cx.new(|cx| {
            let mut input = crate::input::Input::pdf("preview.pdf.page_number", theme.clone(), cx);
            input.set_pdf_page_alignment();
            input.chrome = false;
            input
        });
        cx.subscribe(&pdf_page_input, |s, _, _: &crate::input::Submitted, cx| s.submit_pdf_page(cx)).detach();
        let pdf_zoom_input = cx.new(|cx| {
            let mut input = crate::input::Input::pdf_zoom(theme.clone(), cx);
            input.chrome = false;
            input
        });
        cx.subscribe(&pdf_zoom_input, |s, _, _: &crate::input::Submitted, cx| s.submit_pdf_zoom(cx)).detach();
        cx.subscribe(&pdf_zoom_input, |s, _, _: &crate::input::Cancelled, cx| s.sync_pdf_zoom_input(cx)).detach();
        cx.subscribe(&pdf_zoom_input, |s, _, _: &crate::input::Blurred, cx| s.sync_pdf_zoom_input(cx)).detach();
        let reader_zoom_input = cx.new(|cx| {
            let mut input = crate::input::Input::pdf_zoom(theme.clone(), cx);
            input.chrome = false;
            input
        });
        cx.subscribe(&reader_zoom_input, |s, _, _: &crate::input::Submitted, cx| s.submit_reader_or_image_zoom(cx)).detach();
        cx.subscribe(&reader_zoom_input, |s, _, _: &crate::input::Cancelled, cx| s.sync_reader_or_image_zoom_now(cx)).detach();
        cx.subscribe(&reader_zoom_input, |s, _, _: &crate::input::Blurred, cx| s.sync_reader_or_image_zoom_now(cx)).detach();
        let search_hit_input = cx.new(|cx| {
            let mut input = crate::input::Input::pdf("0", theme.clone(), cx);
            input.set_pdf_page_alignment();
            input.chrome = false;
            input
        });
        cx.subscribe(&search_hit_input, |s, _, _: &crate::input::Submitted, cx| s.submit_search_hit_jump(cx)).detach();
        let tree_search_query = cx.new(|cx| {
            let mut query = crate::input::Input::preview_find("preview.find.placeholder", theme.clone(), cx);
            query.chrome = false;
            query
        });
        cx.observe(&tree_search_query, |s, input, cx| {
            if !s.tree_search_open { return; }
            let text = input.read(cx).buffer.text.clone();
            if let Some(catalog) = s.catalog.as_ref().filter(|c| c.archive) {
                s.archive_tree.set_search(&text, catalog);
                cx.notify();
            } else if s.markdown_navigation.json.available() {
                s.markdown_navigation.json.set_search(&text);
                cx.notify();
            }
        }).detach();
        cx.subscribe(&tree_search_query, |s, _, _: &crate::input::Submitted, cx| {
            if s.catalog.as_ref().is_some_and(|c| c.archive) {
                s.archive_tree.step_search_state(true);
            } else if s.markdown_navigation.json.available() {
                s.markdown_navigation.json.step_search_state(true);
            }
            cx.notify();
        }).detach();
        let pdf_query=cx.new(|cx| {
            let mut query = crate::input::Input::preview_find("preview.pdf.search.placeholder",theme.clone(),cx);
            query.chrome = false;
            query
        });
        cx.subscribe(&pdf_query,|s,_,_:&crate::input::Submitted,cx|s.pdf_text_action(pdf_text_host::Action::Find,cx)).detach();
        let mut seen = ops.read(cx).revision;
        cx.observe(&ops, move |s, ops, cx| {
            let rev = ops.read(cx).revision;
            if rev != seen {
                let changes = ops
                    .read(cx)
                    .locations
                    .iter()
                    .filter(|(r, _)| *r > seen)
                    .flat_map(|(_, c)| c.clone())
                    .collect();
                seen = rev;
                if s.aggregate {
                    s.invalidate(
                        UiText::message("多选摘要涉及的对象已变更；取消固定后可读取当前选择"),
                        cx,
                    );
                    cx.notify();
                    return;
                }
                let (ticket, cancel) = s.session.begin(Lane::Directory);
                s.cancel_preview();
                s.reset_pdf(cx); s.pdf_binding = None;
                s.clear_media(cx);
                s.available = false;
                s.begin_loading(false, cx);
                if let Err(e) = s.runtime.rebind(vec![(ticket, s.file.clone(), cancel)], changes) {
                    s.invalidate(e, cx);
                }
                cx.notify();
            }
        })
        .detach();
        let runtime = Runtime::new();
        let events = event_pump::EventPump::new(&runtime);
        let mut listener = runtime.event_listener();
        record(serde_json::json!({"event":"preview_event_pump","wired":true}));
        let event_task = cx.spawn(async move |s, cx| {
            while listener.wait().await == RuntimeWake::Activity {
                if s.update(cx, Self::drain_events).is_err() {
                    break;
                }
            }
        });
        let mut s = Self {
            session: Session::new(next(), file.path.clone()),
            file: file.clone(),
            runtime,
            events,
            event_task: Some(event_task),
            native_visibility_trace: None,
            size_observer: None,
            user_size_record: remembered_size,
            loading_task: None,
            loading: false,
            loading_hint: false,
            load_generation: 0,
            displayed: None,
            content_revision: 0,
            animate_next: true,
            return_focus: None,
            content_height: None,
            document_choice_width: 48.,
            document_choice_font: 12.,
            code_wrap: true,
            text: UiText::default(),
            image: None,
            held_image: None,
            image_prefetch: None,
            following_image_wait: None,
            image_animated: false,
            image_zoom: 1.,
            image_detail: Default::default(),
            image_pan: Default::default(),
            capsule_drag: Default::default(),
            zoom_pill: Default::default(),
            reader_zoom_input,
            scrubber: Default::default(),
            pin_epoch: 0,
            search_flyout_epoch: 0,
            search_hit_input,
            tree_search_open: false,
            tree_search_query,
            image_wheel_switch_at: None,
            image_focus: std::array::from_fn(|_|cx.focus_handle()),
            fallback_focus: std::array::from_fn(|_|cx.focus_handle()),
            fallback_actions: Vec::new(),
            default_open_error: None,
            archive_extract_note: None,
            image_actions: Vec::new(),
            image_gesture: Default::default(),
            animation_playback: Default::default(),
            animation_reduce_motion:false,
            animation_task: None,
            image_request_edge: 1400,
            image_decoded_edge: 0,
            image_resize_task: None,
            auto_size_pending: false,
            preview_size_pending: false,
            steady_navigation: false,
            navigation_load: None,
            information_restore_size: None,
            information_needs_fit: false,
            media: None,
            office: None,
            office_content_view: None,
            inactive_check: None,
            reader_zoom: 100,
            office_find: false,
            office_find_focus: false,
            office_pages: Default::default(),
            office_navigation: Default::default(),
            worksheet: Default::default(),
            worksheet_focus: cx.focus_handle(),
            window_frame: Default::default(),
            workbook_tabs: Default::default(),
            office_view_focus: cx.focus_handle(),
            pinned: false,
            mode: PaneMode::Preview,
            information: None,
            navigation: None,
            command_renderer: None,
            available: true,
            aggregate: false,
            gallery: None,
            database: None,
            page: 0,
            pages: None,
            pdf: Default::default(), pdf_page_size: None, pdf_painting: None, pdf_viewport: None,
            pdf_scroll: ScrollHandle::new(), pdf_pending: None, pdf_decoded: None, pdf_attempted: None, pdf_request_edge: 1400, pdf_resize_task: None,
            pdf_binding: None, pdf_reading_changed: false, pdf_page_input, pdf_zoom_input, pdf_input_error: None, pdf_read_error: None,
            pdf_reader: pdf_reader_host::Controller::new(next()).with_lookahead(), pdf_document_generation: 1,
            pdf_fullscreen_transition: None,
            pdf_text:pdf_text_host::Controller::new(next()),pdf_query,pdf_text_focus:cx.focus_handle(),pdf_text_button_focus:std::array::from_fn(|_|cx.focus_handle()),pdf_outline_focus:Default::default(),
            pdf_menu: None, pdf_menu_subscription: None,
            pdf_menu_bounds: Default::default(), pdf_menu_focus: Default::default(),
            pdf_menu_requests: Vec::new(), pdf_page_requests: Vec::new(), pdf_thumb_focus: Default::default(),
            pdf_input_editing: false,
            theme,
            selection,
            selection_subscription: Some(selection_subscription),
            shared_data: None, data_selection: None, data_ticket: None, document: None, catalog: None, archive_tree: Default::default(), folder_size:Default::default(), markdown_images: Default::default(), markdown_navigation: Default::default(), local_document_mode: Default::default(),
            bridge: None,
            hwnd: 0,
            commands: vec![],
            seeks: vec![],
            volumes: vec![],
            focus_request: None,
            markdown_frame: None, markdown_actions: Vec::new(),
            epoch: 1,
            focus: cx.focus_handle(),
            button_focus: std::array::from_fn(|_| cx.focus_handle()),
            focus_visibility: Default::default(),
            follow_data: None, follow_registration: None,
            retention_owner: Default::default(), retention: None,
            budget_snapshot: (usize::MAX, usize::MAX),
        };
        s.retention = Some(native_retention(&s.retention_owner, s.session.id));
        if let Some(preferences) = cx.try_global::<crate::shared_preferences::Shared>().map(|shared| shared.0.clone()) {
            cx.observe(&preferences, |_, _, cx| cx.notify()).detach();
        }
        s.retention_owner.borrow_mut().register_native_wake(s.session.id, s.events.wake_handle());
        if let Some((data, return_focus)) = following {
            s.bind_source(s.selection.clone(), data, return_focus, cx);
        } else {
            let snapshot = s.selection.read(cx);
            let count = snapshot.count;
            let sample = snapshot.sample.clone();
            if count > 1 {
                s.summary(Some(file), count, sample, cx);
            } else {
                s.capture(file, cx);
            }
        }
        s
    }
    fn selection_changed(&mut self, selection: &Entity<Selection>, cx: &mut Context<Self>) {
            let information = selection
                .read(cx)
                .information
                .clone()
                .filter(|info| info.file == self.file);
            if !self.pinned || information.is_some() {
                self.information = information;
                cx.notify();
            }
            if !self.pinned {
                if selection.read(cx).count > 1 {
                    let snapshot = selection.read(cx);
                    if self.gallery.as_ref().is_some_and(|gallery|
                        gallery.primary == snapshot.file && gallery.count == snapshot.count && gallery.files == snapshot.sample) {
                        return;
                    }
                    self.summary(
                        snapshot.file.clone(),
                        snapshot.count,
                        snapshot.sample.clone(),
                        cx,
                    );
                } else if let Some(file) = selection.read(cx).file.clone() {
                    self.clear_gallery(cx);
                    // The list notification can precede the selected-file controller.
                    if self.shared_data.is_some() && !follows_file(self.data_selection.as_ref(), &file) {
                        if self.wait_for_following_image(Some(&file), cx) {
                            self.reconcile_following_image(cx);
                        } else {
                            self.invalidate(UiText::message("当前选择已不可用"), cx);
                            cx.notify();
                        }
                        return;
                    }
                    self.following_image_wait = None;
                    if self.aggregate || !self.available || file != self.file
                        || self.pdf_page_size.is_some() && self.pdf_binding.as_ref() != Some(&self.pdf_file_binding(&file, cx)) {
                        if self.file != file { self.steady_navigation = true; }
                        self.capture(file, cx);
                    }
                } else {
                    self.clear_gallery(cx);
                    if !self.wait_for_following_image(None, cx) {
                        self.invalidate(UiText::message("当前选择已不可用"), cx);
                        cx.notify();
                    }
                }
            }
    }

    // Selection and verified file data are published separately by the browser.
    // Keep the canvas through that gap while the same pane is following pictures.
    fn wait_for_following_image(&mut self, file: Option<&LocatedFile>, cx: &mut Context<Self>) -> bool {
        if self.mode != PaneMode::Preview || !is_preview_image(&self.file.path)
            || file.is_some_and(|file| !is_preview_image(&file.path))
            || (self.image.is_none() && self.held_image.is_none())
        {
            return false;
        }
        if self.following_image_wait.is_none() {
            self.following_image_wait = Some(cx.spawn(async move |owner, cx| {
                Timer::after(Duration::from_millis(750)).await;
                let _ = owner.update(cx, |s, cx| {
                    s.following_image_wait = None;
                    if !s.reconcile_following_image(cx) {
                        s.invalidate(UiText::message("当前选择已不可用"), cx);
                        cx.notify();
                    }
                });
            }));
        }
        true
    }

    fn reconcile_following_image(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some(data), Some(return_focus), Some(file)) =
            (self.shared_data.clone(), self.return_focus.clone(), self.selection.read(cx).file.clone())
        else {
            return false;
        };
        if !data.borrow().current().is_some_and(|current| follows_file(Some(&current.selection), &file)) {
            return false;
        }
        let source = self.selection.clone();
        self.bind_source(source, data, return_focus, cx);
        true
    }

    pub fn bind_source(&mut self, source: Entity<Selection>, data: crate::workspace_host::selected_file::Shared,
        return_focus: std::rc::Rc<dyn Fn(&mut App)>, cx: &mut Context<Self>) {
        if self.pinned { return; }
        // Rebinding focus is required even when the selected file did not change.
        self.set_return_focus(return_focus);
        let data_selection = data.borrow().current().map(|s| s.selection.clone());
        let changed = self.selection.entity_id() != source.entity_id() || self.data_selection != data_selection || self.shared_data.as_ref().is_none_or(|old| !std::rc::Rc::ptr_eq(old, &data));
        if !changed { return; }
        let same_source = self.selection.entity_id() == source.entity_id()
            && std::rc::Rc::ptr_eq(&self.retention_owner, &data);
        let projected = source.read(cx);
        let file = projected.file.clone();
        if same_source && projected.count <= 1 && file.as_ref().is_none_or(|file| !follows_file(data_selection.as_ref(), file))
            && self.wait_for_following_image(file.as_ref(), cx)
        {
            return;
        }
        // Unpinning back to this exact selection can reuse the live PDF reader.
        // A change of file, version or host must still follow the normal rebind.
        if self.mode == PaneMode::Preview && self.available && self.pdf_page_size.is_some()
            && self.shared_data.is_none() && std::rc::Rc::ptr_eq(&self.retention_owner, &data)
            && self.selection.entity_id() == source.entity_id() && self.data_selection == data_selection
            && source.read(cx).file.as_ref() == Some(&self.file)
            && self.pdf_binding.as_ref() == Some(&self.pdf_file_binding(&self.file, cx))
        {
            self.shared_data = Some(data);
            cx.notify();
            return;
        }
        if !same_source {
            self.clear_image_detail(cx);
            self.clear_image(cx);
            self.clear_held_image(cx);
        }
        self.cancel_preview();
        self.reset_pdf(cx); self.pdf_binding = None;
        self.attach_owner(data.clone());
        self.shared_data = Some(data);
        self.data_selection = data_selection;
        self.selection_subscription = Some(cx.observe(&source, |s, selection, cx| s.selection_changed(&selection, cx)));
        self.selection = source.clone();
        self.navigation = None;
        self.clear_gallery(cx);
        self.steady_navigation = false;
        if self.data_selection.is_none() {
            self.invalidate(UiText::message("当前选择已不可用"), cx);
            return;
        }
        self.available = false;
        self.selection_changed(&source, cx);
        cx.notify();
    }
    pub(crate) fn attach_owner(&mut self, data: crate::workspace_host::selected_file::Shared) {
        if !std::rc::Rc::ptr_eq(&self.retention_owner, &data) {
            self.retention = None;
            self.retention_owner = data.clone();
            self.retention = Some(native_retention(&self.retention_owner, self.session.id));
            self.retention_owner.borrow_mut().register_native_wake(self.session.id, self.events.wake_handle());
        }
        self.follow_data = Some(data);
    }

    // Explicit requests are independent of the active pane's current selection.
    // Once pinned or rebound to a pane, a card is no longer ours to repurpose.
    pub(crate) fn present_requested(&mut self, file: LocatedFile, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.pinned || self.shared_data.is_some() { return false; }
        self.selection.update(cx, |s, _| {
            s.replace(Some(file.clone()), 1, std::iter::once(file.clone()));
        });
        self.present(file, w, cx)
    }

    pub fn register_following(&mut self, slot: std::rc::Rc<std::cell::RefCell<Option<WindowHandle<Self>>>>, handle: WindowHandle<Self>) {
        self.follow_registration = Some((slot, handle));
    }
    pub fn document(&self) -> Option<Arc<fm_application::preview_model::markdown::Document>> { self.document.clone() }
    pub fn document_mode(&self, cx: &App) -> fm_application::preview_model::markdown::Mode {
        if is_epub(&self.file.path) || crate::office_native::eligible(&self.file.path) {
            return fm_application::preview_model::markdown::Mode::Rendered;
        }
        if json_reader::is_json(&self.file.path) { return json_reader::preferred_mode(cx); }
        markdown_view::preferred_mode(&self.file.path, cx)
            .unwrap_or_else(|| self.shared_preview_data().map_or(self.local_document_mode, |data| data.borrow().document_mode()))
    }
    pub fn set_document_mode(&mut self, mode: fm_application::preview_model::markdown::Mode, cx: &mut Context<Self>) {
        if self.document_mode(cx) != mode { self.animate_next = true; self.content_revision = self.content_revision.wrapping_add(1); }
        if json_reader::is_json(&self.file.path) {
            json_reader::save_mode(mode, cx);
            cx.notify();
            return;
        }
        if markdown_view::save_mode(&self.file.path, mode, cx) {
            cx.notify();
            return;
        }
        self.local_document_mode = mode;
        if let Some(data) = self.shared_preview_data() {
            let owner = { let mut data = data.borrow_mut(); data.set_document_mode(mode); data.owner.clone() };
            if let Some(owner) = owner { cx.defer(move |cx| { let _ = owner.update(cx, |_, cx| cx.notify()); }); }
        }
        cx.notify();
    }
    fn wrap_text(&self, cx: &App) -> bool {
        markdown_view::display_preferences(&self.file.path, cx).map_or(self.code_wrap, |prefs| prefs.wrap)
    }
    fn drain_native_visibility_trace(&mut self) {
        let Some(observer) = self.native_visibility_trace.as_mut() else { return; };
        while let Ok(native) = observer.rx.try_recv() {
            record(serde_json::json!({"event":"preview_native_visibility_message","native":native.json()}));
        }
        if let Some(total) = observer.take_new_dropped() {
            record(serde_json::json!({"event":"preview_native_visibility_dropped","hwnd":self.hwnd,"total":total}));
        }
    }
    fn user_size_locked(&self)->bool {
        self.user_size_record.is_some()||self.size_observer.as_ref().is_some_and(|observer|observer.sizing())
    }
    fn resize_programmatic(&mut self,w:&mut Window,size:Size<Pixels>){
        if let Some(observer)=&self.size_observer{observer.programmatic_change();}
        w.resize(size);
    }
    // Layout plans use content DIP; persistent/manual dimensions use native DIP.
    fn resize_content_programmatic(&mut self,w:&mut Window,extent:Size<Pixels>){
        if let Some(observer)=&self.size_observer{observer.programmatic_change();}
        crate::ui_scale::resize_content(w,extent);
    }
    fn information_body(&self, theme: &ThemeSnapshot, cx: &Context<Self>) -> Div {
        let video = self.media.as_ref().map(|media| media.read(cx))
            .filter(|media| !media.audio_only()).map(|media| media.video_information());
        let empty = UiText::default();
        let preview = if self.available && self.displayed.as_ref().is_some_and(|(file, _)| file == &self.file)
            && self.pdf_binding.as_ref().is_some_and(|(_, size, modified)| {
                self.information.as_ref().is_none_or(|info|
                    info.size.is_none_or(|known| *size == Some(known))
                        && *modified == Some(info.modified_ms))
            })
        {
            &self.text
        } else {
            &empty
        };
        let body = information_card::render(&self.file, self.information.as_ref(), preview, video, theme);
        if !self.information_needs_fit || self.loading || video.is_some_and(|(_, loading)| loading) {
            return body;
        }
        let owner = cx.entity().downgrade();
        let revision = self.content_revision;
        let file = self.file.clone();
        let scroll = self.markdown_navigation.scroll(self.document_mode(cx)).clone();
        // The scroll viewport includes the real title and border in its complement.
        // Measure the unconstrained card here, after text and long paths wrap.
        body.relative().child(canvas(|_,_,_| (), move |bounds,_,w,cx| {
            let card = f32::from(bounds.size.height);
            let viewport = w.viewport_size();
            let scroll_height = f32::from(scroll.bounds().size.height);
            if card < 1. || scroll_height < 1. { return; }
            let scale = w.content_scale();
            let work_height = w.display(cx).map(|d| f32::from(d.bounds().size.height / scale))
                .unwrap_or(f32::from(viewport.height));
            let chrome = (f32::from(viewport.height) - scroll_height).max(0.);
            let height = content_layout::information_height(card, chrome, work_height);
            let owner = owner.clone();
            let file = file.clone();
            w.defer(cx,move |w,cx| {
                let _ = owner.update(cx,|s,cx| {
                    if s.mode != PaneMode::Information || !s.information_needs_fit
                        || s.aggregate || s.file != file || s.content_revision != revision { return; }
                    // Consume the request before resizing. Subsequent frames and manual
                    // resizes must never start a feedback cycle or overwrite a user size.
                    s.information_needs_fit = false;
                    if w.viewport_size()!=viewport || s.size_observer.as_ref().is_some_and(|v|v.sizing()) { return; }
                    if (f32::from(viewport.height)-height).abs()>1. {
                        s.resize_content_programmatic(w,size(viewport.width,px(height)));
                    }
                    cx.notify();
                });
            });
        }).absolute().size_full())
    }
    fn drain_size_memory(&mut self,cx:&mut App)->bool{
        let Some(preferred)=self.size_observer.as_ref().and_then(|observer|observer.take())else{return false;};
        self.preview_size_pending = false;
        self.user_size_record=Some(preferred);self.auto_size_pending=false;
        self.information_needs_fit=false;
        if self.mode==PaneMode::Information{self.information_restore_size=Some(size(px(preferred.size.width),px(preferred.size.height)));}
        let settings=crate::shared_preferences::entity(cx);
        let directory = self.information.as_ref().is_some_and(|info| info.file == self.file && info.is_dir);
        if let Err(error)=settings.update(cx,|settings,cx|settings.remember_preview_window_size(&self.file,directory,preferred,cx)){
            record(serde_json::json!({"event":"preview_size_save_pending","hwnd":self.hwnd,"error":error}));
        }
        true
    }
    fn drain_events(&mut self, cx: &mut Context<Self>) {
        self.drain_native_visibility_trace();
        let mut dirty=self.drain_size_memory(cx);
        if let Some(bridge) = self.bridge.clone() {
            let bridge = bridge.borrow();
            while let Ok(request) = bridge.rx.try_recv() {
                use fm_platform_windows::accessibility::{Action, ActionData};
                if request.epoch != self.epoch {
                    continue;
                }
                let markdown_route = self.markdown_frame.as_ref().and_then(|frame| frame.borrow().routes.get(&request.request.target_node).cloned());
                if let Some(semantic::Route::Markdown{session,file,run,..}) = markdown_route {
                    if markdown_view::outline_a11y::host_matches(session,self.session.id,file==self.file,
                        self.mode==PaneMode::Preview && self.document_mode(cx)==fm_application::preview_model::markdown::Mode::Rendered) {
                        if request.request.action==Action::Focus {self.focus_visibility.keyboard.set(true);}
                        self.markdown_actions.push((run,request.request.action,request.request.data));
                    }
                    continue;
                }
                if let Some(semantic::Route::TextReader{session,file,generation,state,kind})=markdown_route {
                    if session==self.session.id&&file==self.file&&self.available&&self.mode==PaneMode::Preview&&generation.is_none_or(|g|state.borrow().generation==g){
                        let run:markdown_view::outline_a11y::Run=std::rc::Rc::new(move|action,data,w,cx|{if generation.is_some_and(|g|state.borrow().generation!=g){return false;}text_reader::find_ui::native(&state,kind,action,data,w,cx)});
                        self.markdown_actions.push((run,request.request.action,request.request.data));
                    }
                    continue;
                }
                let node = request.request.target_node.0;
                if request.request.action == Action::Focus {
                    self.focus_visibility.keyboard.set(true);
                }
                if request.request.action == Action::Focus {
                    self.focus_request = Some(node);
                } else if request.request.action == Action::Click {
                    match node {
                        gallery::ITEM_BASE..=368_007 => self.open_gallery_file((node - gallery::ITEM_BASE) as usize, cx),
                        database::TABLE_BASE..=database::TABLE_LAST => self.read_table((node - database::TABLE_BASE) as usize, cx),
                        workbook_tabs68::PREVIOUS|workbook_tabs68::NEXT => {
                            dirty|=self.sheet_pan(node==workbook_tabs68::NEXT,cx);
                        }
                        workbook_tabs68::BASE..=workbook_tabs68::LAST if node>workbook_tabs68::BASE => {
                            dirty|=self.switch_sheet((node-workbook_tabs68::BASE) as u32,cx);
                        }
                        id if preview_menu_node(id) => self.pdf_menu_requests.push(node),
                        400000..=499999 if self.pdf_thumb_focus.contains_key(&((node - 400000) as u32)) => self.pdf_page_requests.push((node - 400000) as u32),
                        2600000..=2602047 => {if let Some(document)=self.pdf_text.outline().map(|o|o.document){self.pdf_text_action(pdf_text_host::Action::Outline{document,id:(node-2600000)as u32},cx);dirty=true;}}
                        141..=147 | 151..=156 => {let action=match node{153=>pdf_text_host::Action::ToggleNavigation,154=>pdf_text_host::Action::ShowThumbnails,155=>pdf_text_host::Action::ShowOutline,151=>pdf_text_host::Action::ShowPage,152|156=>pdf_text_host::Action::ToggleSearch,141=>pdf_text_host::Action::ToggleText,142=>pdf_text_host::Action::Find,143=>pdf_text_host::Action::PreviousHit,144=>pdf_text_host::Action::NextHit,145=>pdf_text_host::Action::ToggleOutline,146=>pdf_text_host::Action::SelectAll,_=>pdf_text_host::Action::CopySelection};self.pdf_text_action(action,cx);dirty=true;}
                        360011 => self.commands.push(29),
                        70 => self.commands.push(0),
                        71 => self.commands.push(1),
                        72 => self.commands.push(2),
                        74 => self.commands.push(3),
                        75 => self.commands.push(4),
                        77 => self.commands.push(5),
                        78 => self.commands.push(6),
                        90 => self.commands.push(7),
                        91 => self.commands.push(8),
                        95 => self.commands.push(17),
                        96 => self.commands.push(18),
                        100..=103 => self.commands.push((node - 81) as u8),
                        105 => self.commands.push(23),
                        106 => self.commands.push(24),
                        109 => self.commands.push(26),
                        110 => self.commands.push(27),
                        111 => self.commands.push(25),
                        157 => self.commands.push(31),
                        158 => self.commands.push(32),
                        130 => self.commands.push(28),
                        128..=129 => self.fallback_actions.push((node-128)as u8),
                        120..=125 | 171..=172 => if let Some(action) = match node {
                            120=>Some(image_tools::Action::ZoomOut),121=>Some(image_tools::Action::ResetZoom),122=>Some(image_tools::Action::ZoomIn),
                            123=>Some(image_tools::Action::TogglePlaying),125=>Some(image_tools::Action::ToggleLoop),
                            171=>Some(image_tools::Action::StepFrame(false)),172=>Some(image_tools::Action::StepFrame(true)),_=>None,
                        } {self.image_actions.push(action);},
                        80..=86 => self.commands.push((node - 80) as u8 + 10),
                        OFFICE_VIEW => dirty |= self.switch_office_view(cx),
                        office_navigation::BASE..=office_navigation::LAST
                        | office_navigation::TOGGLE | office_navigation::PREVIOUS
                        | office_navigation::NEXT => dirty |= self.office_section_command(node, cx),
                        READER_ZOOM_RESET => self.commands.push(30),
                        184 => self.commands.push(9),
                        191 => self.commands.push(33),
                        192 => self.commands.push(34),
                        193 => self.commands.push(35),
                        _ => {}
                    }
                } else if matches!(request.request.action,Action::Expand|Action::Collapse) {
                    self.focus_visibility.keyboard.set(true);
                    let expand=request.request.action==Action::Expand;
                    if node==111 {
                        if expand!=self.pdf_menu.is_some() && !self.commands.contains(&25) {self.commands.push(25);}
                    } else if preview_menu_node(node) {
                        if expand {
                            if !self.pdf_menu_requests.contains(&node) {self.pdf_menu_requests.push(node);}
                        } else if let Some(menu)=self.pdf_menu.clone() {
                            menu.update(cx,|menu,cx|menu.escape(cx));
                        }
                    }
                } else if node == text_reader::NODE_BASE+self.markdown_navigation.reader.borrow().generation && request.request.action == Action::SetValue {
                    if self.mode==PaneMode::Preview && !self.wrap_text(cx) {
                        if let Some(ActionData::NumericValue(value))=request.request.data {dirty|=self.markdown_navigation.reader.borrow().set(value);}
                    }
                } else if node == 140 && request.request.action == Action::SetValue {
                    if let Some(ActionData::Value(value))=request.request.data{let text=value.chars().take(256).collect::<String>();let end=text.len();self.pdf_query.update(cx,|input,cx|{input.buffer=TextBuffer{text,selection:end..end,anchor:end,..Default::default()};cx.notify();});dirty=true;}
                } else if matches!(node, 104 | 107) && request.request.action == Action::SetValue {
                    if let Some(ActionData::Value(value)) = request.request.data {
                        let field = if node == 107 { &self.pdf_zoom_input } else { &self.pdf_page_input };
                        field.update(cx, |input, cx| {
                            let text = value.replace(['\r','\n'], " "); let end = text.len();
                            input.buffer = TextBuffer { text, selection: end..end, anchor: end, ..Default::default() }; cx.notify();
                        });
                    }
                } else if node == 124 && request.request.action == Action::SetValue {
                    if let Some(ActionData::NumericValue(value)) = request.request.data {self.image_actions.push(image_tools::Action::SeekTo(value as f32));}
                } else if node == 88 && request.request.action == Action::SetValue {
                    if let Some(ActionData::NumericValue(value)) = request.request.data {
                        self.seeks.push(value);
                    }
                } else if node == 89 && request.request.action == Action::SetValue {
                    if let Some(ActionData::NumericValue(value)) = request.request.data {
                        self.volumes.push(value);
                    }
                }
            }
        }
        let budget = self.retention_owner.borrow().preview_budget();
        dirty |= budget != self.budget_snapshot;
        self.budget_snapshot = budget;
        while let Ok(event) = self.runtime.rx.try_recv() {
            match event {
                Event::PdfContent{ticket,result} if self.mode == PaneMode::Preview && self.pdf_text.matches(ticket)=>{
                    let is_search=matches!(&result,Ok(fm_application::PdfContent::Search(_)));
                    let operation=match &result {Ok(fm_application::PdfContent::Search(_))=>Some("Find".to_string()),_=>self.pdf_text.pending().map(|(_,op)|format!("{:?}",op))};
                    let base=self.pdf_base_bytes(&self.text,cx).saturating_sub(self.pdf_text.retention_bytes()).saturating_add(self.pdf_reader.surface.images.bytes());
                    let pinned=self.pinned;let retention=&mut self.retention;
                    let admitted=self.pdf_text.accept(ticket,result,|bytes|retention.as_mut().is_some_and(|r|r.retain(pinned,base.saturating_add(bytes))),cx);
                    let jump=self.pdf_text.take_pending_jump();
                    record(serde_json::json!({"event":"pdf_metadata_result","host":"popup","ticket":ticket,"file":self.file,"operation":operation,"metadata_page":self.pdf_text.page().map(|p|p.page),"active_page":self.pdf.page(),"accepted":admitted.accepted,"bytes":self.pdf_text.retention_bytes(),"characters":self.pdf_text.page().map(|p|p.text.chars().count()),"outline_nodes":self.pdf_text.outline().map(|o|o.nodes.len()),"full_doc":is_search,"query":self.pdf_text.search_query(),"hits":self.pdf_text.search_hit_count(),"status":format!("{:?}",self.pdf_text.search_status()),"scanned_pages":self.pdf_text.search_result().map(|r|r.scanned_pages),"search_pages":self.pdf_text.search_result().map(|r|r.pages),"complete":self.pdf_text.search_result().map(|r|r.complete),"limited":self.pdf_text.search_result().map(|r|r.limited),"source_complete":self.pdf_text.search_result().map(|r|r.source_complete),"hit_pages":self.pdf_text.search_result().map(|r|r.hits.iter().map(|h|h.page).collect::<Vec<_>>()),"jump":jump}));
                    if let Some(page)=jump {self.open_pdf_page(page,cx);}
                    dirty=true;
                }
                Event::Preview { ticket, text, pixels, pages, page, pdf_page_size, .. }
                    if self.mode == PaneMode::Preview && self.pdf_reader.matches(ticket) => {
                    let was_spare=self.pdf_reader.speculative();
                    let background_key = self.pdf_reader.pending().map(|(_, key)| key);
                    let base = self.pdf_base_bytes(&self.text,cx); let pinned = self.pinned;
                    let retention = &mut self.retention;
                    let completion = self.pdf_reader.accept(ticket, pixels, pages, page, pdf_page_size,
                        |cache| retention.as_mut().is_some_and(|retention| retention.retain(pinned, base.saturating_add(cache))), cx);
                    if completion.accepted {
                        if background_key.is_some_and(|key| key.kind == fm_application::preview_model::pdf_reader::Kind::Full && key.page == self.pdf.page()) {
                          self.pdf_read_error = None;
                          self.pdf_page_size = self.pdf_reader.reader.page_size(self.pdf.page());
                          self.update_pdf_geometry(false);
                          if let Some((_, image)) = self.pdf_reader.surface.images.get(&fm_application::preview_model::pdf_reader::Key {
                            page, rotation: self.pdf.rotation().degrees(), edge: 1,
                            kind: fm_application::preview_model::pdf_reader::Kind::Full,
                            tile: None,
                        }) {
                            self.displayed = Some((self.file.clone(), page));
                            self.pdf_decoded = Some((page, self.pdf.rotation(), image.actual_edge()));
                          }
                        }
                    } else if !was_spare && background_key.is_some_and(|key| {
                        key.kind == fm_application::preview_model::pdf_reader::Kind::Full
                            && key.tile.is_none() && key.page == self.pdf.page()
                            && self.pdf_reader.surface.images.best(&key).is_none()
                    }) {
                        use fm_application::preview_model::pdf_reader::Reason;
                        if completion.reason == Some(Reason::Budget) {
                            self.pdf_read_error = Some(UiText::message("preview.retention_budget"));
                        } else if completion.reason == Some(Reason::Failed) {
                            let _ = self.retain_pdf_read_error(text, cx);
                        }
                    }
                    self.update_pdf_reader(cx); dirty = true;
                }
                Event::Preview {
                    ticket,
                    text,
                    pixels,
                    pages,
                    page, document, pdf_page_size, animation, catalog, image_source,
                } if self.mode == PaneMode::Preview && self.available && self.session.accepts(ticket) => {
                    if self.pdf_pending.is_some_and(|(pending_ticket, key)| pending_ticket == ticket && !self.pdf.accepts(&key)) {
                        continue;
                    }
                    if pdf_page_size.is_some() {
                        self.admit_pdf_foreground(ticket, text, pixels, pages, page, pdf_page_size, cx);
                        dirty = true; continue;
                    }
                    if self.pdf_page_size.is_some() && pdf_page_size.is_none() && pixels.is_none()
                        && self.pdf_reader.surface.images.len() > 0 {
                        // A failed same-document page read does not erase the last
                        // admitted page. Its old page number remains explicit.
                        self.loading = false; self.loading_hint = false; self.loading_task = None; self.pdf_pending = None;
                        let error = UiText::with("preview.pdf.page_failed", &[
                            ("requested", self.page.saturating_add(1).to_string().into()),
                            ("displayed", self.displayed.as_ref().map_or(1, |(_, page)| page.saturating_add(1)).to_string().into()),
                            ("error", text.clone()),
                        ]);
                        let admitted = self.retain_pdf_read_error(error,cx);
                        if let Some(shared) = self.shared_preview_data() {
                            if !admitted || !crate::workspace_host::selected_file::result(shared, ticket,
                                self.pdf_read_error.as_ref().unwrap_or(&self.text), None, None, None, 0) {
                                // Rejecting a retained error must not leave the
                                // shared request loading or publish its unadmitted text.
                                shared.borrow_mut().suspend(ticket);
                            }
                        }
                        self.data_ticket = None;
                        dirty = true; continue;
                    }
                    if !self.retain_content(&text, document.as_deref(), pixels.as_ref().map_or(0, |pixels| pixels.bgra.capacity())
                        .saturating_add(animation.as_ref().map_or(0, |frames| frames.iter().map(|f| f.buffer().as_raw().capacity()).sum()))
                        .saturating_add(catalog.as_ref().map_or(0, |c| c.entries.iter().map(|e|e.name.capacity()+e.kind.capacity()+std::mem::size_of_val(e)).sum::<usize>()
                            +c.diagnostics.iter().map(String::capacity).sum::<usize>()
                            +c.diagnostics.capacity()*std::mem::size_of::<String>()))) {
                        record(serde_json::json!({"event":"preview_budget_rejected","file":self.file,"pinned":self.pinned}));
                        self.invalidate(UiText::message("preview.retention_budget"), cx);
                        dirty = true;
                        continue;
                    }
                    if self.shared_preview_data().is_some_and(|shared| !crate::workspace_host::selected_file::result(shared, ticket, &text, document.clone(), pixels.as_ref().map(|p| (p.width,p.height)), pages, page)) {
                        self.invalidate(String::new(), cx);
                        dirty = true;
                        continue;
                    }
                    self.data_ticket = None;
                    self.loading = false;
                    self.loading_hint = false;
                    self.loading_task = None;
                    if is_preview_image(&self.file.path) && (pixels.is_some() || animation.is_some()) {
                        self.animate_next = false;
                    }
                    if self.animate_next {
                        self.content_revision += 1;
                    }
                    self.displayed = Some((self.file.clone(), page));
                    self.archive_tree.clear();
        self.archive_extract_note = None;
                    self.catalog = catalog;
                    self.begin_folder_size(ticket,cx);
                    self.document = document;
                    self.text = text;
                    self.clear_image(cx);
                    self.clear_held_image(cx);
                    self.image_animated = animation.as_ref().is_some_and(|a|a.len()>1);
                    self.bind_image_source(image_source,cx);
                    self.animation_playback = animation.as_ref().map_or_else(Default::default, |frames|
                        animation_playback::Playback::with_plays(frames.iter().map(|frame| {
                            let (n,d)=frame.delay().numer_denom_ms();if d==0 {100}else{((u64::from(n)+u64::from(d)/2)/u64::from(d)).max(1)}
                        }),frames.1));
                    self.animation_reduce_motion=self.theme.read(cx).reduce_motion;
                    if self.animation_reduce_motion {self.animation_playback.playing=false;}
                    self.image_decoded_edge = pixels.as_ref().map_or(0, |p| p.width.max(p.height));
                    self.image = animation.map(|frames| Arc::new(RenderImage::new(frames.0))).or_else(|| pixels.map(render_image));
                    self.schedule_image_resolution(cx);
                    self.start_animation_clock(cx);
                    self.prefetch_adjacent_images(cx);
                    self.auto_size_pending = true;
                    if let Some(media) = &self.media {
                        media.update(cx, |m, cx| m.poster(self.image.clone(), cx));
                    }
                    self.pages = pages;
                    self.page = page;
                    self.pdf_pending = None;
                    record(
                        serde_json::json!({"event":"preview_card","ticket":ticket,"file":self.file,"image":self.image.is_some(),"bytes":crate::directory_read_status::preview_text(&self.text).len(),"pinned":self.pinned}),
                    );
                    dirty = true;
                }
                Event::System(report) if report.request.command == SystemCommand::Open
                    && report.request.session == self.session.id && report.request.files == [self.file.clone()] => {
                    if let SystemOutcome::Failed(error) = report.outcome {
                        self.default_open_error = Some(error);
                        dirty = true;
                    }
                }
                Event::RootBinding { ticket, result } if self.session.accepts(ticket) => {
                    match result {
                        Ok(file) => self.capture(file, cx),
                        Err(e) => self.invalidate(UiText::format("预览对象已不可用：{e}", &[("e", format!("{}", e))]), cx),
                    }
                    dirty = true;
                }
                _ => {}
            }
        }
        if dirty
            || !self.commands.is_empty()
            || !self.seeks.is_empty()
            || !self.volumes.is_empty()
            || self.focus_request.is_some()
            || !self.markdown_actions.is_empty()
            || !self.pdf_menu_requests.is_empty()
            || !self.pdf_page_requests.is_empty()
        {
            cx.notify();
        }
    }
    fn stop_loading(&mut self) {
        self.loading = false;
        self.loading_hint = false;
        self.loading_task = None;
    }

    fn clear_preview_payload(&mut self, keep_image: bool, cx: &mut Context<Self>) {
        self.displayed = None;
        self.document = None;
        self.catalog = None;
        self.archive_tree.clear();
        self.archive_extract_note = None;
        self.tree_search_open = false;
        self.zoom_pill.reset();
        self.scrubber.reset();
        self.text.clear();
        self.clear_image(cx);
        if !keep_image {
            self.clear_held_image(cx);
            if let Some(retention) = &mut self.retention { retention.clear(); }
        }
    }

    fn begin_loading(&mut self, preserve: bool, cx: &mut Context<Self>) {
        self.loading_task = None;
        self.loading = true;
        self.loading_hint = false;
        let holding_image = self.held_image.is_some();
        self.animate_next = !preserve && !holding_image;
        self.load_generation += 1;
        if !preserve {
            self.clear_preview_payload(holding_image, cx);
        }
        let generation = self.load_generation;
        self.loading_task = Some(cx.spawn(async move |s, cx| {
            Timer::after(Duration::from_millis(220)).await;
            let _ = s.update(cx, |s, cx| {
                if s.loading && s.load_generation == generation {
                    s.loading_hint = true;
                    cx.notify();
                }
            });
        }));
    }
    fn activation_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.is_window_active() {
            self.inactive_check = None;
            return;
        }
        if self.inactive_check.is_some() || self.pinned || self.follow_registration.is_none() {
            return;
        }
        self.inactive_check = Some(cx.spawn_in(window, async move |owner, cx| {
            loop {
                Timer::after(Duration::from_millis(60)).await;
                let waiting = cx.update(|window, cx| owner.update(cx, |s, cx| {
                    if window.is_window_active() || s.pinned || s.follow_registration.is_none()
                        || window.is_fullscreen() || s.pdf_fullscreen_transition.is_some()
                        || crate::file_compression::dialog_active(window) {
                        return false;
                    }
                    if crate::office_native::preview_has_native_focus(s.hwnd) {
                        return true;
                    }
                    record(serde_json::json!({"event":"preview_inactive_dismissed","hwnd":s.hwnd}));
                    s.close(window, cx);
                    false
                }).unwrap_or(false)).unwrap_or(false);
                if !waiting { break; }
            }
        }));
    }

    /// Only explicit dismissals restore the owning list; Drop never steals focus.
    pub fn set_return_focus(&mut self, callback: std::rc::Rc<dyn Fn(&mut App)>) {
        self.return_focus = Some(callback);
    }
    fn close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.pdf_reading_changed {
            self.remember_pdf_position(cx);
            if let (Some(owner), Some(document), Some(anchor)) = (
                self.follow_data.as_ref().or(self.shared_data.as_ref()).and_then(|data| data.borrow().owner.clone()),
                self.pdf_document(), self.pdf_reader.reading_anchor(),
            ) {
                App::defer(cx, move |cx| {
                    let _ = owner.update(cx, |source, cx| crate::workspace_host::resume_pdf_reading(source, &document, anchor, cx));
                });
            }
        }
        self.drain_size_memory(cx);
        self.size_observer=None;
        self.markdown_navigation.stop_find();
        // Closing an inactive card must not steal focus from another main window.
        let restore_focus = w.is_window_active();
        record(serde_json::json!({"event":"preview_close_accepted","file":self.file,"hwnd":self.hwnd}));
        self.image_pan.borrow_mut().cancel_drag();
        self.cancel_preview();
        self.stop_loading();
        self.clear_preview_payload(false, cx);
        self.clear_gallery(cx);
        self.clear_image_detail(cx);
        self.reset_pdf(cx);
        self.session.cancel(Lane::Directory);
        self.clear_media(cx);
        self.retention = None;
        self.release_following();
        crate::app_lifecycle::schedule_memory_release(cx);
        w.remove_window();
        if restore_focus {
            if let Some(callback) = self.return_focus.clone() {
                App::defer(cx, move |cx| callback(cx));
            }
        } else {
            record(serde_json::json!({"event":"preview_return_focus_skipped","reason":"preview_inactive"}));
        }
    }
    fn clear_gallery(&mut self, cx: &mut Context<Self>) {
        if let Some(mut gallery) = self.gallery.take() {
            for picture in std::mem::take(&mut gallery.pictures).into_iter().flatten() {
                cx.drop_image(picture, None);
            }
        }
    }
    fn summary(
        &mut self,
        primary: Option<LocatedFile>,
        count: usize,
        sample: Vec<LocatedFile>,
        cx: &mut Context<Self>,
    ) {
        self.drain_size_memory(cx);
        self.clear_gallery(cx);
        self.invalidate(String::new(), cx);
        if let Some(file) = &primary {
            self.file = file.clone();
        }
        if let Some(observer)=&self.size_observer{observer.allow(false);}
        self.aggregate = true;
        self.gallery = Some(gallery::Gallery::new(primary, count, sample, cx));
        if self.mode == PaneMode::Preview {
            self.load_gallery_thumbnails(cx);
        } else {
            self.suspend_gallery_thumbnails();
        }
        cx.notify();
    }
    fn clear_image(&mut self, cx: &mut Context<Self>) {
        self.markdown_images.clear(cx);
        self.markdown_navigation.sync(None);
        if let Some(image) = self.image.take() {
            cx.drop_image(image, None);
        }
    }
    fn clear_held_image(&mut self, cx: &mut App) {
        if let Some(held) = self.held_image.take() {
            cx.drop_image(held.picture, None);
            if let Some(detail) = held.detail {
                cx.drop_image(detail.image, None);
            }
        }
    }

    fn hold_image_for(&mut self, next: &LocatedFile, cx: &mut App) {
        if self.mode != PaneMode::Preview || !is_preview_image(&next.path)
            || self.media.is_some() || self.pdf_page_size.is_some() || self.aggregate
        {
            self.clear_held_image(cx);
            return;
        }
        if self.file != *next && let Some(picture) = self.image.take() {
            self.clear_held_image(cx);
            let frame = self.animation_playback.frame().min(picture.frame_count().saturating_sub(1));
            let zoom = self.image_actual_zoom();
            let mut layer = self.image_detail.layer.borrow_mut();
            let detail = if layer.base_covers_view { None } else { layer.ready.take() };
            self.held_image = Some(HeldImage {
                picture,
                frame,
                geometry: self.image_pan.borrow().geometry(),
                zoom,
                detail,
            });
        }
    }

    fn clear_media(&mut self, cx: &mut App) {
        crate::office_native::NativeOffice::clear(&mut self.office,cx);
        if let Some(media) = self.media.take() {
            media.update(cx, |m, cx| m.deactivate(cx));
        }
    }
    fn invalidate(&mut self, message: impl Into<UiText>, cx: &mut Context<Self>) {
        self.clear_image_detail(cx);
        self.image_pan.borrow_mut().cancel_drag();
        self.reset_pdf(cx); self.pdf_binding = None;
        self.loading_task = None;
        self.loading = false;
        self.loading_hint = false;
        self.displayed = None;
        self.document = None;
        self.catalog = None;
        self.archive_tree.clear();
        self.archive_extract_note = None;
        self.tree_search_open = false;
        self.zoom_pill.reset();
        self.scrubber.reset();
        self.cancel_preview();
        self.session.cancel(Lane::Directory);
        self.clear_media(cx);
        self.available = false;
        self.information = None;
        self.pages = None;
        self.page = 0;
        self.clear_image(cx);
        self.clear_held_image(cx);
        self.text = message.into();
        if let Some(retention) = &mut self.retention { retention.clear(); }
        self.commands.clear();
        self.seeks.clear();
        self.volumes.clear();
        self.focus_request = None;
        self.epoch += 1;
    }
    /// Returns false when this fixed card must remain independent of a new Space request.
    /// Host's common preview command toggles an existing unpinned card; fixed cards keep their captured target.
    pub fn toggle(&mut self, file: LocatedFile, return_focus: std::rc::Rc<dyn Fn(&mut App)>,
        w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.pinned {
            self.set_return_focus(return_focus);
            self.close(w, cx);
            true
        } else {
            self.present(file, w, cx)
        }
    }
    pub fn present(&mut self, file: LocatedFile, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.pinned && (self.aggregate || self.file != file) {
            return false;
        }
        if !self.pinned {
            let snapshot = self.selection.read(cx);
            let count = snapshot.count;
            let sample = snapshot.sample.clone();
            if count > 1 {
                self.summary(Some(file), count, sample, cx);
            } else {
                self.capture(file, cx);
            }
        }
        w.activate_window();
        w.focus(&self.focus);
        true
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.aggregate {
            if self.pinned {
                self.invalidate(UiText::message("固定多选摘要需取消固定后重新读取当前选择"), cx);
            } else {
                let snapshot = self.selection.read(cx);
                let file = snapshot.file.clone();
                let count = snapshot.count;
                let sample = snapshot.sample.clone();
                self.summary(file, count, sample, cx);
            }
            cx.notify();
            return;
        }
        self.clear_media(cx);
        self.cancel_preview();
        self.reset_pdf(cx); self.pdf_binding = None; self.page = 0; self.pages = None;
        self.available = false;
        self.begin_loading(
            self.displayed
                .as_ref()
                .is_some_and(|(file, page)| *file == self.file && *page == self.page),
            cx,
        );
        let (ticket, cancel) = self.session.begin(Lane::Directory);
        if let Err(e) = self
            .runtime
            .rebind(vec![(ticket, self.file.clone(), cancel)], vec![])
        {
            self.invalidate(e, cx);
        }
        cx.notify();
    }
    pub fn capture(&mut self, file: LocatedFile, cx: &mut Context<Self>) {
        if self.file != file || self.aggregate {
            // Commit an already finished native gesture to the outgoing file.
            self.drain_size_memory(cx);
            let settings = crate::shared_preferences::entity(cx);
            let directory = self.selection.read(cx).information.as_ref()
                .is_some_and(|info| info.file == file && info.is_dir);
            self.user_size_record = settings.update(cx, |settings, cx| settings.preview_window_size(&file, directory, cx));
            self.preview_size_pending = !self.steady_navigation;
            self.information_restore_size = None;
            if let Some(observer) = &self.size_observer {
                observer.select_file(self.user_size_record);
            }
        }
        self.hold_image_for(&file, cx);
        self.pdf_read_error = None;
        let binding = self.pdf_file_binding(&file, cx);
        let binding_changed = self.pdf_binding.as_ref() != Some(&binding);
        if binding_changed {
            self.reset_pdf(cx); self.page = 0; self.pages = None;
            self.pdf_binding = Some(binding);
        }
        self.cancel_preview();
        if self.file != file {
            self.information_needs_fit = self.mode == PaneMode::Information;
            self.office_content_view = None;
            self.office_navigation = Default::default();
            self.office_find = false;
            self.office_find_focus = false;
            crate::office_native::NativeOffice::clear(&mut self.office,cx);
            self.clear_image_detail(cx);
            self.image_pan.borrow_mut().reset();
            self.image_zoom = 1.;
            self.page = 0;
            self.pages = None;
        }
        self.session.cancel(Lane::Directory);
        self.aggregate = false;
        if let Some(observer)=&self.size_observer{observer.allow(self.mode==PaneMode::Preview);}
        self.available = true;
        self.commands.clear();
        self.seeks.clear();
        self.volumes.clear();
        self.focus_request = None;
        self.file = file.clone();
        self.information = self
            .selection
            .read(cx)
            .information
            .clone()
            .filter(|info| info.file == file);
        let preserve = !binding_changed && self.displayed.as_ref()
            .is_some_and(|(shown, page)| *shown == file && (*page == self.page || self.pdf_page_size.is_some()));
        let render_content = self.mode == PaneMode::Preview;
        if render_content {
            self.begin_loading(preserve, cx);
        } else {
            self.stop_loading();
            if !preserve {
                self.clear_preview_payload(false, cx);
            }
        }
        if database::supports(&file.path) && !self.information.as_ref().is_some_and(|info| info.is_dir) {
            self.clear_media(cx);
            if render_content {
                self.open_database(file, cx);
            } else {
                cx.notify();
            }
            return;
        }
        if render_content && self.pdf_page_size.is_some() { self.loading_hint = true; }
        let new_media = crate::media_controls::MediaView::attach(&mut self.media, Some(&file), &self.theme, cx);
        if new_media
            && let Some(media) = &self.media
        {
            let owner_track = cx.weak_entity();
            let owner_resize = cx.weak_entity();
            media.update(cx, |media, _cx| {
                media.set_on_track_changed(move |next_file, cx| {
                    let next_file = next_file.clone();
                    let _ = owner_track.update(cx, |preview, cx| {
                        if preview.file != next_file {
                            preview.file = next_file;
                            preview.information = None;
                            cx.notify();
                        }
                    });
                });
                media.set_on_playlist_toggled(move |expanded, w, cx| {
                    let _ = owner_resize.update(cx, |preview, cx| {
                        if w.is_maximized() || w.is_fullscreen() {
                            return;
                        }
                        let current = w.viewport_size();
                        let delta = 204.0_f32;
                        let max_h = w
                            .display(cx)
                            .map(|d| (f32::from(d.bounds().size.height) - 96.0).max(360.0))
                            .unwrap_or(760.0);
                        let min_h = if preview
                            .media
                            .as_ref()
                            .is_some_and(|m| m.read(cx).audio_only())
                        {
                            f32::from(crate::media_controls::audio_default_size(&preview.theme.read(cx)).height)
                        } else {
                            360.0
                        };
                        let next_h = if expanded {
                            (f32::from(current.height) + delta).min(max_h)
                        } else {
                            (f32::from(current.height) - delta).max(min_h)
                        };
                        if (next_h - f32::from(current.height)).abs() > 2.0 {
                            preview.resize_programmatic(w, size(current.width, px(next_h)));
                        }
                    });
                });
            });
        }
        if let (Some(renderer), Some(media)) = (&self.command_renderer, &self.media) {
            media.update(cx, |media, cx| {
                media.set_command_renderer(renderer.clone(), cx)
            });
        }
        if new_media && self.mode == PaneMode::Preview
            && crate::shared_preferences::entity(cx).read(cx).prefs.preview_media_autoplay
        {
            if let Some(media) = &self.media {
                media.update(cx, |media, cx| media.command(0, cx));
            }
        }
        if new_media && self.mode == PaneMode::Information {
            if let Some(media) = &self.media {
                media.update(cx, |media, cx| media.pause_for_information(cx));
            }
        }
        self.epoch += 1;
        if !render_content {
            cx.notify();
            return;
        }
        let (ticket, cancel) = self.session.begin(Lane::Preview);
        let options = fm_application::PdfPreviewOptions {
            edge: self.pdf_painting.map_or_else(|| self.pdf_viewport.map_or(1400, |viewport|
                (viewport.width.max(viewport.height) * viewport.scale * self.image_zoom).ceil().clamp(500., 2000.) as u32), |painting| painting.render_edge),
            rotation: self.pdf.rotation().degrees(),
            tile: None,
        };
        let options = if self.pdf_page_size.is_none()
            && file.path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        {
            // Present a readable first page, then refine using measured geometry.
            fm_application::PdfPreviewOptions { edge: options.edge.min(1200), ..options }
        } else {
            options
        };
        self.pdf_request_edge = options.edge;
        self.image_request_edge = options.edge;
        self.pdf_pending = self.pdf_painting.map(|painting| (ticket, self.pdf.render_key(&painting)));
        self.data_ticket = Some(ticket);
        if self.shared_preview_data().is_some_and(|data| !data.borrow_mut()
            .begin(ticket, cancel.clone(), fm_application::preview_model::DataLane::CardPreview))
        {
            self.cancel_preview();
            self.stop_loading();
            if self.held_image.is_some() {
                self.clear_preview_payload(false, cx);
            }
            self.text = UiText::message("preview.retention_budget");
            cx.notify();
            return;
        }
        if self.steady_navigation && !fm_application::image_preview::fit_is_prefetched(&file, options.edge) {
            let wait = cx.background_executor().timer(Duration::from_millis(
                // Coalesce bursts without imposing a 30–55 ms delay on every
                // ordinary image change. Leave document navigation throttled.
                if is_preview_image(&file.path) { 8 }
                else if self.held_image.is_some() { 30 } else { 55 },
            ));
            self.navigation_load = Some(cx.spawn(async move |preview, cx| {
                wait.await;
                if !cancel.is_cancelled() {
                    let _ = preview.update(cx, |view, cx| {
                        view.submit_capture(file, ticket, cancel, options, preserve, cx);
                    });
                }
            }));
        } else {
            self.submit_capture(file, ticket, cancel, options, preserve, cx);
        }
        cx.notify();
    }
    fn submit_capture(&mut self, file: LocatedFile, ticket: Ticket, cancel: Cancel,
        options: fm_application::PdfPreviewOptions, preserve: bool, cx: &mut Context<Self>) {
        if self.mode != PaneMode::Preview || !self.available || self.file != file
            || !self.session.accepts(ticket) || cancel.is_cancelled()
        {
            return;
        }
        if let Err(e) = self.runtime.preview_at_with_options(file, ticket, cancel, self.page, options) {
            self.cancel_preview();
            self.loading = false;
            self.loading_hint = false;
            self.loading_task = None;
            if preserve && self.pdf_page_size.is_some() {
                let error = UiText::format("preview.pdf.page_failed", &[
                    ("requested", self.page.saturating_add(1).to_string()),
                    ("displayed", self.displayed.as_ref().map_or(1, |(_, page)| page.saturating_add(1)).to_string()),
                    ("error", e),
                ]);
                let _ = self.retain_pdf_read_error(error,cx);
            } else {
                self.clear_preview_payload(false, cx);
                self.text = e.into();
                if let Some(retention) = &mut self.retention { retention.clear(); }
            }
        }
        cx.notify();
    }
    fn turn_page(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.office_pages.document().is_some() {
            if self.mode == PaneMode::Preview && self.office_pages.can_turn(forward) { self.office_pages.turn(forward); cx.notify(); }
            return;
        }
        if self.pdf_page_size.is_some() {
            self.pdf_action(if forward { pdf::Action::Next } else { pdf::Action::Prev }, cx);
            return;
        }
        if self
            .page_disabled_reason(if forward { 4 } else { 3 })
            .is_some()
        {
            return;
        }
        let Some(pages) = self.pages else {
            return;
        };
        let page = if forward {
            self.page.saturating_add(1).min(pages.saturating_sub(1))
        } else {
            self.page.saturating_sub(1)
        };
        if page != self.page {
            self.page = page;
            self.capture(self.file.clone(), cx);
        }
    }
    fn release_following(&self) {
        if let Some((slot, handle)) = &self.follow_registration {
            let owns_slot = slot.borrow().is_some_and(|current| current.window_id() == handle.window_id());
            if owns_slot { *slot.borrow_mut() = None; }
        }
    }
    fn pin(&mut self, cx: &mut Context<Self>) {
        if self.pinned {
            // Follow the current native owner, including a different active pane.
            // Deferred rebind avoids borrowing this card during its own update.
            let owner = self.follow_data.as_ref().and_then(|data| data.borrow().owner.clone());
            let Some((owner, (_, handle))) = owner.zip(self.follow_registration.clone()) else { return; };
            if let Err(error) = fm_platform_windows::window_observer::pin_preview(self.hwnd, false) {
                record(serde_json::json!({"event":"preview_topmost_failed","pinned":false,"error":error.to_string()}));
                return;
            }
            if let Some(retention) = &mut self.retention { let _ = retention.retain(false, retention.bytes()); }
            self.pinned = false;
            self.pin_epoch = self.pin_epoch.wrapping_add(1);
            cx.defer(move |cx| {
                let rebound = owner.update(cx, |s, cx| {
                    let previous = *s.quick_preview.borrow();
                    if let Some(previous) = previous.filter(|previous| previous.window_id() != handle.window_id()) {
                        let _ = previous.update(cx, |card, window, _| { card.release_following(); window.remove_window(); });
                    }
                    *s.quick_preview.borrow_mut() = Some(handle);
                    let return_focus = crate::preview_return_focus(s.session_window, cx.entity().downgrade());
                    let _ = handle.update(cx, |card, _, cx| card.bind_source(s.preview_selection.clone(), s.selected_file.clone(), return_focus, cx));
                    s.sync_preview_navigation(cx);
                });
                if rebound.is_err() { let _ = handle.update(cx, |card, _, cx| { card.invalidate(UiText::message("当前选择已不可用"), cx); }); }
            });
            cx.notify();
            return;
        }
        let Some(retention) = self.retention.as_mut() else { return; };
        let bytes = retention.bytes();
        if !retention.retain(true, bytes) {
            record(serde_json::json!({"event":"preview_pin_budget_rejected","file":self.file}));
            return;
        }
        if let Err(error) = fm_platform_windows::window_observer::pin_preview(self.hwnd, true) {
            let _ = retention.retain(false, bytes);
            record(serde_json::json!({"event":"preview_topmost_failed","pinned":true,"error":error.to_string()}));
            return;
        }
        if !text_reader::is_markdown(&self.file.path) {
            self.local_document_mode = self.document_mode(cx);
        }
        self.pinned = true;
        self.pin_epoch = self.pin_epoch.wrapping_add(1);
        self.release_following();
        if let (Some(data), Some(ticket)) = (&self.shared_data, self.data_ticket.take()) {
            data.borrow_mut().detach(ticket);
        }
        self.shared_data = None;
        record(serde_json::json!({"event":"preview_pin","file":self.file,"pinned":self.pinned}));
        cx.notify();
    }
    fn page_disabled_reason(&self, command: u8) -> Option<&'static str> {
        if command == 0 && !self.pinned && !self.retention_owner.borrow().model.can_retain_native(self.session.id, true, self.retention.as_ref().map_or(0, retention::CardRetention::bytes)) {
            return Some(fm_settings::localization::tr("preview.pin_budget"));
        }
        if command==29{return (!self.folder_size.running||self.folder_size.cancelling).then(||fm_settings::localization::tr("统计已结束或正在取消"));}
        if command==28 {return (self.mode!=PaneMode::Preview||self.loading||!(text_reader::supported(&self.file.path)||self.fallback_hex().is_some())).then(||fm_settings::localization::tr("preview.code.not_ready"));}
        if matches!(command, 25 | 30 | 32) { return None; }
        if matches!(command, 17 | 18) {
            return (self.mode != PaneMode::Preview || self.document.is_none())
                .then(|| fm_settings::localization::tr("Markdown 预览尚未就绪"));
        }
        if command >= 19 {
            if command == 19 && self.pdf.effective_percent() <= f32::from(pdf::MIN_PERCENT) {
                return Some(fm_settings::localization::tr("preview.pdf.min_zoom"));
            }
            if command == 20 && self.pdf.effective_percent() >= f32::from(pdf::MAX_PERCENT) {
                return Some(fm_settings::localization::tr("preview.pdf.max_zoom"));
            }
            return (self.mode != PaneMode::Preview || !self.available || self.pdf_page_size.is_none())
                .then(|| fm_settings::localization::tr("preview.pdf.not_ready"));
        }
        if matches!(command, 3 | 4) && self.office_pages.document().is_some() && self.mode == PaneMode::Preview {
            return (!self.office_pages.can_turn(command == 4)).then(|| fm_settings::localization::tr(if command == 4 {"当前已是最后一页"} else {"当前已是第一页"}));
        }
        if !matches!(command, 3 | 4) {
            return None;
        }
        if self.mode == PaneMode::Information {
            return Some(fm_settings::localization::tr("切换到预览后可翻页"));
        }
        if !self.available || self.loading && self.pdf_page_size.is_none() {
            return Some(fm_settings::localization::tr("预览尚未就绪，暂时不能翻页"));
        }
        let Some(pages) = self.pages.filter(|pages| *pages > 0) else {
            return Some(fm_settings::localization::tr("页数尚未就绪，暂时不能翻页"));
        };
        if self.page >= pages {
            return Some(fm_settings::localization::tr("页码尚未就绪，请刷新预览"));
        }
        if command == 3 && self.page == 0 {
            return Some(fm_settings::localization::tr("当前已是第一页"));
        }
        if command == 4 && self.page >= pages - 1 {
            return Some(fm_settings::localization::tr("当前已是最后一页"));
        }
        None
    }
    fn page_hint(&self) -> String {
        let Some(pages) = self.pages else {
            return String::new();
        };
        fm_settings::localization::format("第 {} / {} 页", &[("0", format!("{}", self.page.saturating_add(1))), ("1", format!("{}", pages))])
    }
    pub fn clear_navigation(&mut self, cx: &mut Context<Self>) {
        self.navigation = None;
        self.image_prefetch = None;
        cx.notify();
    }
    pub fn set_navigation(&mut self, navigation: FileNavigation, cx: &mut Context<Self>) {
        self.navigation = Some(navigation);
        self.prefetch_adjacent_images(cx);
        cx.notify();
    }

    fn prefetch_adjacent_images(&mut self, cx: &mut Context<Self>) {
        if self.pinned || self.loading || self.mode != PaneMode::Preview
            || self.image.is_none() || !is_preview_image(&self.file.path)
        {
            return;
        }
        let mut files = Vec::with_capacity(2);
        if let Some(gallery) = &self.gallery {
            files.extend([true, false].into_iter()
                .filter_map(|forward| gallery.neighbor(forward).and_then(|index| gallery.files.get(index))));
        } else if let Some(navigation) = &self.navigation
            && let Some((index, _)) = navigation.image_position(&self.file)
        {
            files.extend([index.checked_add(1), index.checked_sub(1)].into_iter().flatten()
                .filter_map(|index| navigation.image_rows.get(index).map(|(file, _)| file)));
        }
        let files: Vec<_> = files.into_iter().filter(|file| file.path.extension().is_some_and(|extension|
            ["jpg", "jpeg", "png", "bmp", "tif", "tiff"].iter().any(|ext| extension.eq_ignore_ascii_case(*ext))
        )).cloned().collect();
        let edge = self.pdf_viewport.map_or(1400, |v|
            (v.width.max(v.height) * v.scale).ceil().clamp(500., 2000.) as u32);
        if files.is_empty() || self.image_prefetch.as_ref().is_some_and(|active| active.edge == edge && active.files == files) {
            return;
        }
        let cancel = Cancel::default();
        let worker_cancel = cancel.clone();
        let targets = files.clone();
        let task = cx.background_executor().spawn(async move {
            Timer::after(Duration::from_millis(60)).await;
            for file in targets {
                if worker_cancel.is_cancelled() {
                    break;
                }
                let _ = fm_application::image_preview::prefetch(&file, edge, &worker_cancel);
            }
        });
        self.image_prefetch = Some(ImagePrefetch { files, edge, cancel, _task: task });
    }
    pub fn set_command_renderer(&mut self, renderer: CommandRenderer, cx: &mut Context<Self>) {
        self.command_renderer = Some(renderer.clone());
        if let Some(media) = &self.media {
            media.update(cx, |media, cx| media.set_command_renderer(renderer, cx));
        }
        cx.notify();
    }
    fn navigation_reason(&self, forward: bool) -> Option<&'static str> {
        if self.pinned {
            return Some(fm_settings::localization::tr("固定预览保持当前文件，取消固定后可切换"));
        }
        if let Some(gallery) = &self.gallery {
            return gallery.neighbor(forward).is_none().then(|| fm_settings::localization::tr(
                if forward { "已是视图中的最后一个文件" } else { "已是视图中的第一个文件" }));
        }
        if self.aggregate || !self.available {
            return Some(fm_settings::localization::tr("当前选择不能切换文件"));
        }
        let Some(navigation) = &self.navigation else {
            return Some(fm_settings::localization::tr("文件导航尚未接入当前视图"));
        };
        let Some(index) = navigation.index_for(&self.file) else {
            return Some(fm_settings::localization::tr("文件导航尚未接入当前视图"));
        };
        if navigation.neighbor(index, forward).is_some() {
            None
        } else {
            Some(if forward {
                fm_settings::localization::tr("已是视图中的最后一个文件")
            } else {
                fm_settings::localization::tr("已是视图中的第一个文件")
            })
        }
    }
    fn navigate_file(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.navigation_reason(forward).is_some() {
            return;
        }
        self.steady_navigation = true;
        if let Some(index) = self.gallery.as_ref().and_then(|gallery| gallery.neighbor(forward)) {
            self.open_gallery_file(index, cx);
            return;
        }
        if let Some(navigation) = &self.navigation
            && let Some(index) = navigation.index_for(&self.file)
            && let Some(target) = navigation.neighbor(index, forward)
        {
            (navigation.select)(target, cx);
        }
    }
    fn set_mode(&mut self, mode: PaneMode, cx: &mut Context<Self>) {
        self.steady_navigation = false;
        if self.mode == mode {
            return;
        }
        record(serde_json::json!({"event":"preview_mode_accepted","file":self.file,
            "mode":if mode==PaneMode::Information {"Information"}else{"Preview"},"hwnd":self.hwnd}));
        if mode == PaneMode::Information {
            self.following_image_wait = None;
            self.image_prefetch = None;
            self.cancel_pdf_render();
            self.stop_loading();
            if self.held_image.is_some() {
                self.clear_preview_payload(false, cx);
            }
            self.image_resize_task = None;
            self.suspend_database();
            self.suspend_gallery_thumbnails();
            if self.folder_size.running { self.folder_size.clear(); }
            self.markdown_navigation.stop_find();
            crate::office_native::NativeOffice::clear(&mut self.office,cx);
            if let Some(media) = &self.media {
                media.update(cx, |media, cx| media.pause_for_information(cx));
            }
        }
        self.image_gesture.reset();
        self.image_pan.borrow_mut().cancel_drag();
        if mode == PaneMode::Information {self.animation_playback.playing=false;self.animation_task=None;}
        self.cancel_image_detail();self.image_detail.force=true;
        self.drain_size_memory(cx);
        if let Some(observer)=&self.size_observer{observer.allow(mode==PaneMode::Preview&&!self.aggregate);}
        self.mode = mode;
        self.information_needs_fit = mode == PaneMode::Information;
        self.auto_size_pending = true;
        self.content_height = None;
        if mode == PaneMode::Preview {
            if self.aggregate {
                self.resume_gallery_thumbnails(cx);
            } else if self.available && !self.resume_database(cx) {
                let needs_content = self.displayed.is_none() && self.pdf_page_size.is_none();
                let stopped_folder_size = self.folder_size.key.is_none()
                    && self.catalog.as_ref().is_some_and(|catalog| !catalog.archive);
                if needs_content || stopped_folder_size {
                    self.capture(self.file.clone(), cx);
                } else {
                    self.update_pdf_geometry(true);
                    self.schedule_pdf_resolution(cx);
                }
            }
        } else {
            self.pdf_text.cancel();
            self.discard_pdf_menu();
        }
        self.animate_next = true; self.content_revision = self.content_revision.wrapping_add(1);
        self.commands.clear();
        self.seeks.clear();
        self.volumes.clear();
        self.focus_request = None;
        self.epoch += 1;
        cx.notify();
    }
    fn activate_button(&mut self, command: u8, w: &mut Window, cx: &mut Context<Self>) {
        if self.page_disabled_reason(command).is_some() {
            return;
        }
        if matches!(command, 1 | 5..=8) && !w.is_window_active()
            && self.office.is_some() && crate::office_native::preview_has_native_focus(self.hwnd)
        {
            fm_platform_windows::quick_hotkey::activate_owned_window(self.hwnd);
        }
        match command {
            0 => self.pin(cx),
            1 => self.refresh(cx),
            3 => self.turn_page(false, cx),
            4 => self.turn_page(true, cx),
            5 => self.navigate_file(false, cx),
            6 => self.navigate_file(true, cx),
            7 => self.set_mode(PaneMode::Preview, cx),
            8 => self.set_mode(PaneMode::Information, cx),
            17 => self.set_document_mode(fm_application::preview_model::markdown::Mode::Rendered, cx),
            18 => self.set_document_mode(fm_application::preview_model::markdown::Mode::Source, cx),
            19 => self.pdf_action(pdf::Action::ZoomOut, cx),
            20 => self.pdf_action(pdf::Action::ZoomIn, cx),
            21 => self.pdf_action(pdf::Action::FitPage, cx),
            22 => self.pdf_action(pdf::Action::FitWidth, cx),
            23 => self.pdf_action(pdf::Action::RotateClockwise, cx),
            24 => self.submit_pdf_page(cx),
            25 => self.open_preview_menu(w, cx),
            26 => self.set_pdf_reader_mode(if self.pdf_reader.mode() == fm_application::preview_model::pdf_reader::Mode::Single {
                fm_application::preview_model::pdf_reader::Mode::Continuous
            } else { fm_application::preview_model::pdf_reader::Mode::Single }, cx),
            27 => {self.pdf_text.navigation.toggle();self.pdf_reader.set_thumbnails(self.pdf_text.navigation.thumbnails());self.update_pdf_reader(cx);}
            29 => {self.folder_size.cancel();self.epoch=self.epoch.wrapping_add(1);cx.notify();}
            30 => {
                self.reader_zoom = 100;
                w.focus(&self.focus);
                cx.notify();
            }
            31 => self.toggle_pdf_fullscreen(w, cx),
            32 => w.zoom_window(),
            28 => {
                if !markdown_view::change_display_preferences(&self.file.path, cx, |prefs| prefs.wrap = !prefs.wrap) {
                    self.code_wrap = !self.code_wrap;
                }
                self.epoch = self.epoch.wrapping_add(1);
                cx.notify();
            }
            _ => self.close(w, cx),
        }
    }
    fn discard_pdf_menu(&mut self) {
        self.pdf_menu = None;
        self.pdf_menu_subscription = None;
        self.pdf_menu_focus.borrow_mut().clear();
        self.pdf_menu_requests.clear();
    }
    fn open_preview_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_preview_menu_at(None, w, cx);
    }
    pub(super) fn open_preview_menu_at(&mut self, custom_anchor: Option<Point<Pixels>>, w: &mut Window, cx: &mut Context<Self>) {
        use crate::chrome_ui::{Icon, menu::{MenuEvent, MenuView}, model::Item};
        use crate::ui_catalog::Glyph;
        if self.pdf_menu.is_some() {
            self.discard_pdf_menu();
            if custom_anchor.is_none() {
                w.focus(&self.button_focus[25]);
                cx.notify();
                return;
            }
        }
        let tr = fm_settings::localization::tr;
        let previewing = self.mode == PaneMode::Preview;
        let pdf_ready = previewing && self.available && self.pdf_page_size.is_some();
        let image_ready = previewing && self.available && self.image.is_some() && self.media.is_none() && !pdf_ready;
        let mut icons = std::collections::BTreeMap::<u64, Icon>::new();
        let mut model = if pdf_ready { pdf_controls::overflow_model(pdf_controls::Overflow {
            fit: vec![
                Item::command(320021, tr("preview.pdf.fit_page")).selected(self.pdf.mode() == pdf::Mode::FitPage).radio(320021),
                Item::command(320022, tr("preview.pdf.fit_width")).selected(self.pdf.mode() == pdf::Mode::FitWidth).radio(320021),
            ],
            rotate: Item::command(320023, tr("preview.pdf.rotate_clockwise")),
            reading_mode: Some(pdf_controls::reading_modes(320040, self.pdf_reader.mode())),
            thumbnails: Some(Item::command(320027, tr("preview.pdf.thumbnails")).selected(self.pdf_reader.thumbnails_enabled())),
            jump: Some(Item::command(320024, tr("preview.pdf.jump")).shortcut("Ctrl+G")),
        }) } else { crate::chrome_ui::model::Model::plain(Vec::new()) };
        if pdf_ready {
            icons.extend([
                (320021, Icon::Shared(Glyph::ImageContain)),
                (320022, Icon::Shared(Glyph::FitWidth)),
                (320023, Icon::Shared(Glyph::Rotate)),
                (320040, Icon::Shared(Glyph::Document)),
                (320027, Icon::RightPane),
                (320024, Icon::Shared(Glyph::PageJump)),
                (320020, Icon::Shared(Glyph::Add)),
                (320019, Icon::Shared(Glyph::Minimize)),
                (320047, Icon::Shared(Glyph::Settings)),
                (320032, Icon::Shared(Glyph::Search)),
                (320030, Icon::Shared(Glyph::Document)),
                (320031, Icon::List),
                (320033, Icon::Compress),
                (320035, Icon::Shared(if w.is_fullscreen() { Glyph::RestoreWindow } else { Glyph::Maximize })),
            ]);
            model.items.extend([
                Item::separator(),
                Item::command(320020, tr("preview.pdf.zoom_in")).shortcut("Ctrl++").enabled(self.page_disabled_reason(20).is_none()),
                Item::command(320019, tr("preview.pdf.zoom_out")).shortcut("Ctrl+-").enabled(self.page_disabled_reason(19).is_none()),
                pdf_controls::quality_menu(320047, self.pdf.quality()),
                Item::separator(),
                Item::command(320032, tr("preview.find.label")).shortcut("Ctrl+F"),
                Item::command(320030, tr("preview.pdf.text.title")).selected(self.pdf_text.text_enabled()),
                Item::command(320031, tr("preview.pdf.outline.title")).selected(self.pdf_text.navigation.outline()),
                Item::separator(),
                Item::command(320033, tr("compression.command")),
                Item::command(320035, tr(if w.is_fullscreen() { "preview.pdf.exit_fullscreen" } else { "preview.pdf.fullscreen" })).shortcut("F11"),
            ]);
        }
        if image_ready {
            icons.extend([
                (320051, Icon::Shared(Glyph::ImageContain)),
                (320052, Icon::Shared(Glyph::IconScale)),
                (320054, Icon::Shared(Glyph::Add)),
                (320053, Icon::Shared(Glyph::Minimize)),
                (320033, Icon::Compress),
            ]);
            model.items.extend([
                Item::command(320051, tr("preview.image.fit")).shortcut("0").selected(self.image_detail.fit),
                Item::command(320052, "100%").shortcut("1").enabled(self.image_pixel_dimensions().is_some()),
                Item::separator(),
                Item::command(320054, tr("preview.image.zoom_in")).shortcut("Ctrl++"),
                Item::command(320053, tr("preview.image.zoom_out")).shortcut("Ctrl+-"),
                Item::separator(),
                Item::command(320033, tr("compression.command")),
            ]);
        }
        let json_tree = self.markdown_navigation.json.available()
            && self.document_mode(cx) == fm_application::preview_model::markdown::Mode::Rendered;
        if self.page_disabled_reason(28).is_none() && !image_ready && !pdf_ready && !json_tree
            && self.catalog.is_none() && self.media.is_none() {
            icons.insert(320036, Icon::List);
            model.items.push(Item::command(320036, tr("换行")).selected(self.wrap_text(cx)));
        }
        let can_choose_document_mode = previewing && self.document.is_some()
            && (text_reader::is_markdown(&self.file.path) || self.markdown_navigation.json.available());
        if can_choose_document_mode {
            use fm_application::preview_model::markdown::Mode;
            let rendered = self.document_mode(cx) == Mode::Rendered;
            let kind = if json_reader::is_json(&self.file.path) { "preview.json.tree" } else { "渲染" };
            icons.insert(320055, Icon::Tree);
            icons.insert(320056, Icon::Shared(Glyph::Document));
            model.items.push(Item::command(320055, tr(kind)).selected(rendered).radio(320055));
            model.items.push(Item::command(320056, tr("源码")).selected(!rendered).radio(320055));
        }
        if previewing && self.reader_zoom != 100 {
            icons.insert(320037, Icon::Shared(Glyph::RestoreWindow));
            model.items.push(Item::command(320037, tr("preview.reader.reset_zoom")).shortcut("Ctrl+0"));
        }
        if !model.items.is_empty() { model.items.push(Item::separator()); }
        if self.shows_default_open() {
            icons.insert(320034, Icon::Shared(Glyph::Open));
            model.items.push(Item::command(320034, tr("preview.unavailable.open")).enabled(self.available));
        }
        if !self.aggregate {
            icons.insert(320038, Icon::Shared(if previewing { Glyph::Info } else { Glyph::Preview }));
            model.items.push(Item::command(320038, tr(if previewing { "信息" } else { "预览" })));
            if previewing {
                icons.insert(320039, Icon::Shared(Glyph::Copy));
                model.items.push(Item::command(320039, tr("preview.unavailable.copy_path")));
            }
        }
        model.items.push(Item::separator());
        let tools=if !self.aggregate && self.available
            && !self.information.as_ref().is_some_and(|info| info.file == self.file && info.is_dir) {
            crate::external_tools::actions(std::slice::from_ref(&self.file),cx)
        }else{Vec::new()};
        for (i,t) in tools.iter().enumerate(){
            let id=crate::external_tools::FIRST+i as u64;
            model.items.push(Item::command(id,t.label()));
            icons.insert(id,Icon::Shared(crate::external_tools::glyph(t)));
        }
        if !tools.is_empty(){model.items.push(Item::separator());}
        icons.insert(320050, Icon::Shared(Glyph::Refresh));
        model.items.push(Item::command(320050, tr("刷新")).shortcut("F5"));
        let bounds = if custom_anchor.is_some() { None } else { self.pdf_menu_bounds.get() };
        let anchor = custom_anchor.unwrap_or_else(|| bounds.map_or(point(px(12.), px(44.)), |bounds| bounds.bottom_left()));
        let from_context = custom_anchor.is_some();
        let theme = self.theme.read(cx).clone();
        let menu = cx.new(|cx| {
            let mut menu = MenuView::new(theme, model, anchor, cx);
            menu.icons = icons;
            menu.opener_bounds = bounds;
            menu.pdf_overflow = !from_context;
            menu
        });
        let file = self.file.clone(); let generation = self.load_generation;
        self.pdf_menu_subscription = Some(cx.subscribe_in(&menu, w, move |s, _, event: &MenuEvent, w, cx| {
            let live = s.file == file && s.load_generation == generation;
            let invoke = match event { MenuEvent::Invoke(id) => Some(*id), _ => None };
            s.discard_pdf_menu();
            if from_context { w.focus(&s.focus); } else { w.focus(&s.button_focus[25]); }
            if live {
                match invoke {
                    Some(id) if (crate::external_tools::FIRST..crate::external_tools::END).contains(&id)=>{
                        if let Some(tool)=tools.get((id-crate::external_tools::FIRST) as usize)
                            && crate::external_tools::still_allowed(tool,cx){
                            let tool=tool.clone();let file=file.clone();
                            let task=cx.background_executor().spawn(async move{crate::external_tools::launch(&tool,&[file],false)});
                            let host=w.window_handle();
                            cx.spawn(async move|_,cx|{
                                if let Err(key)=task.await {
                                    let _=host.update(cx,|_,win,cx|{
                                        let _=win.prompt(PromptLevel::Warning,tr("tool.title"),Some(tr(key)),&[PromptButton::new(tr("确定"))],cx);
                                    });
                                }
                            }).detach();
                        }
                    }
                    Some(320030) => s.pdf_text_action(pdf_text_host::Action::ToggleText, cx),
                    Some(320031) => s.pdf_text_action(pdf_text_host::Action::ToggleOutline, cx),
                    Some(320032) => {
                        if !s.pdf_text.search_expanded() {
                            s.pdf_text_action(pdf_text_host::Action::ToggleSearch, cx);
                        }
                        w.focus(&s.pdf_query.read(cx).focus);
                    }
                    Some(320033) => crate::file_compression::start(s.file.path.clone(),s.theme.clone(),w,cx),
                    Some(320034) => s.fallback_action(0,cx),
                    Some(320035) => s.toggle_pdf_fullscreen(w,cx),
                    Some(320036) => s.activate_button(28,w,cx),
                    Some(320037) => s.activate_button(30,w,cx),
                    Some(320038) => s.set_mode(if s.mode == PaneMode::Preview { PaneMode::Information } else { PaneMode::Preview }, cx),
                    Some(320039) => s.fallback_action(1,cx),
                    Some(320050) => s.refresh(cx),
                    Some(320051) => s.image_action(image_tools::Action::Fit,cx),
                    Some(320052) => s.image_action(image_tools::Action::ResetZoom,cx),
                    Some(320053) => s.image_action(image_tools::Action::ZoomOut,cx),
                    Some(320054) => s.image_action(image_tools::Action::ZoomIn,cx),
                    Some(320055) => s.activate_button(17,w,cx),
                    Some(320056) => s.activate_button(18,w,cx),
                    Some(320048) => pdf_controls::set_quality(pdf::Quality::Standard, cx),
                    Some(320049) => pdf_controls::set_quality(pdf::Quality::High, cx),
                    Some(320019) => s.pdf_action(pdf::Action::ZoomOut, cx),
                    Some(320020) => s.pdf_action(pdf::Action::ZoomIn, cx),
                    Some(320021) => s.pdf_action(pdf::Action::FitPage, cx),
                    Some(320022) => s.pdf_action(pdf::Action::FitWidth, cx),
                    Some(320023) => s.pdf_action(pdf::Action::RotateClockwise, cx),
                    Some(320024) => w.focus(&s.pdf_page_input.read(cx).focus),
                    Some(320027) => {s.pdf_text.navigation.toggle_mode(pdf_navigation::Mode::Thumbnails);s.pdf_reader.set_thumbnails(s.pdf_text.navigation.thumbnails());s.update_pdf_reader(cx);}
                    Some(320041..=320044) => {
                        use fm_application::preview_model::pdf_reader::Mode;
                        let mode = [Mode::Single, Mode::Continuous, Mode::Spread, Mode::Overview][(invoke.unwrap() - 320041) as usize];
                        s.set_pdf_reader_mode(mode, cx);
                    }
                    _ => {}
                }
            }
            cx.notify();
        }));
        w.focus(&menu.focus_handle(cx)); self.pdf_menu = Some(menu); cx.notify();
    }
    fn pdf_surface(&mut self, w: &Window, theme: &ThemeSnapshot, frame: &semantic::Frame, width:f32, cx: &mut Context<Self>) -> AnyElement {
        use fm_application::preview_model::pdf_reader::{Kind, Mode};
        let generation = self.pdf_document_generation;
        let overview = self.pdf_reader.mode() == Mode::Overview;
        self.pdf_text.bind(&self.file,generation,cx);
        if !self.loading && !overview && !self.pdf_reader.surface.scrubbing() {
            let _=self.pdf_text.schedule(&self.runtime,self.pdf.page());
        }
        let owner=cx.entity().downgrade();
        let text_action:pdf_text_host::OnAction=std::rc::Rc::new(move|action,w,cx|{let _=owner.update(cx,|s,cx|{if s.pdf_document_generation==generation{if matches!(action,pdf_text_host::Action::Start{..}){w.focus(&s.pdf_text_focus);}s.pdf_text_action(action,cx);}});});
        let (mut navigation_layout, _)=self.pdf_text.navigation.layout(width,theme.details_font_size,theme.gap);
        if overview { navigation_layout.drawn = 0.; }
        self.pdf_reader.set_thumbnails(!overview && self.pdf_text.navigation.thumbnails());
        let outline=self.pdf_text_outline(theme,frame,cx);
        let text_controller=&self.pdf_text;let text_rotation=self.pdf.rotation().degrees();
        let overlay_action=text_action.clone();
        let body_owner = cx.entity().downgrade();
        let body_measure: pdf_reader::OnMeasure = std::rc::Rc::new(move |measurement, cx| {
            let _ = body_owner.update(cx, |s, cx| s.measure_pdf_reader(generation, Kind::Full, measurement, cx));
        });
        let thumb_owner = cx.entity().downgrade();
        let thumb_measure: pdf_reader::OnMeasure = std::rc::Rc::new(move |measurement, cx| {
            let _ = thumb_owner.update(cx, |s, cx| s.measure_pdf_reader(generation, Kind::Thumbnail, measurement, cx));
        });
        let plan = self.pdf_reader.plan(&self.pdf);
        let page_label = |page: u32| fm_settings::localization::format("preview.pdf.page_label", &[("page", page.saturating_add(1).to_string())]);
        let pages = self.pdf.pages();
        let name = self.file.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if overview {
            self.pdf_thumb_focus.retain(|number, _| plan.as_ref().is_some_and(|p| p.body.pages.iter().any(|page| page.page == *number)));
            if let Some(plan) = &plan {
                for page in &plan.body.pages {
                    self.pdf_thumb_focus.entry(page.page).or_insert_with(|| cx.focus_handle());
                }
            }
        }
        let overview_focus = &self.pdf_thumb_focus;
        let overview_owner = cx.weak_entity();
        let selected = self.pdf.page();
        let body = if let Some(plan) = &plan {
            self.pdf_reader.surface.pages(&plan.body, &plan.tiles, theme, page_label, |info, visual| {
                if overview {
                    let page = info.page;
                    let focus = overview_focus[&page].clone();
                    let key_focus = focus.clone();
                    let mouse = overview_owner.clone();
                    let keyboard = overview_owner.clone();
                    let tile = pdf_reader::overview_tile(visual, page, page == selected, theme)
                        .id(("pdf-overview", page)).track_focus(&focus).tab_stop(true)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |event, _, cx| {
                            if !event.is_keyboard() { let _ = mouse.update(cx, |s, cx| s.open_pdf_page(page, cx)); }
                        })
                        .on_key_down(move |event, w, cx| {
                            if key_focus.is_focused(w) && !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                let _ = keyboard.update(cx, |s, cx| s.open_pdf_page(page, cx));
                                cx.stop_propagation();
                            }
                        });
                    return semantic::element(tile, 400000 + u64::from(page), 1, fm_platform_windows::accessibility::Role::Button,
                        page_label(page), Some(semantic::Route::Preview), Some(focus), frame).checked(page == selected).into_any_element();
                }
                let label = if let Some(edge) = info.actual_edge {
                    fm_settings::localization::format("preview.pdf.rendered_page", &[
                        ("page", info.page.saturating_add(1).to_string()), ("pages", pages.to_string()), ("edge", edge.to_string())])
                } else { page_label(info.page) };
                let visual=text_controller.overlay(info.page,text_rotation,visual,overlay_action.clone());
                semantic::element(visual, 200000 + u64::from(info.page), 1,
                    if info.actual_edge.is_some() { fm_platform_windows::accessibility::Role::Image }
                    else { fm_platform_windows::accessibility::Role::Label },
                    format!("{name} · {label}"), None, None, frame).into_any_element()
            })
        } else { div().child(page_label(self.pdf.page())).into_any_element() };
        let zoom_owner=cx.entity().downgrade();
        let zoom:pdf_reader::OnZoom=std::rc::Rc::new(move|inward,cx|zoom_owner.update(cx,|s,cx|{
            if s.pdf_document_generation!=generation||!s.available||s.mode!=PaneMode::Preview||s.pdf_page_size.is_none(){return false;}
            s.zoom_pill.pulse_expand_app(cx);
            s.pdf_action(if inward{pdf::Action::ZoomIn}else{pdf::Action::ZoomOut},cx);true
        }).unwrap_or(false));
        let main_focus = self.focus.clone();
        // Sidebar allocation is already removed by flex; reserve the page insets
        // and a stable 8-DIP scroll gutter outside the measured scrollport.
        let pdf_flyout = self.pdf_search_flyout(w, theme, frame, cx);
        let wheel_pdf_owner = cx.weak_entity();
        let on_pdf_capsule_wheel: std::rc::Rc<dyn Fn(f32, &mut Window, &mut App)> = std::rc::Rc::new(move |dy, _, cx| {
            let _ = wheel_pdf_owner.update(cx, |s, cx| {
                s.turn_page(dy < 0., cx);
            });
        });
        let pager = (self.pdf.pages() > 0).then(|| {
            let items = self.pdf_vertical_capsule_items(theme, frame, cx);
            floating_capsule::vertical_overlay_with_flyout(
                &self.capsule_drag,
                ("preview-pdf-capsule", self.content_revision),
                theme,
                items,
                pdf_flyout,
                Some(on_pdf_capsule_wheel),
            )
        });
        let body = div().relative().min_w_0().min_h_0().flex_1().flex().flex_col()
            .on_mouse_down(MouseButton::Left, move |_, w, _| w.focus(&main_focus))
            .on_mouse_down(MouseButton::Right, cx.listener(|s, e: &MouseDownEvent, w, cx| {
                s.open_preview_menu_at(Some(e.position), w, cx);
                cx.stop_propagation();
            }))
            .child(self.pdf_reader.surface.viewport_zoom("preview-pdf-reader-body".into(), body, body_measure, theme, zoom));
        let navigation_content=if self.pdf_reader.thumbnails_enabled() {
            let select_owner = cx.entity().downgrade();
            let on_select: pdf_reader::OnSelect = std::rc::Rc::new(move |page, _, cx| {
                let _ = select_owner.update(cx, |s, cx| {
                    if s.pdf_document_generation == generation { s.pdf_action(pdf::Action::Jump(page.saturating_add(1)), cx); }
                });
            });
            let thumbnails = if let Some(layout) = plan.as_ref().and_then(|plan| plan.thumbnails.as_ref()) {
                self.pdf_thumb_focus.retain(|page, _| layout.pages.iter().any(|entry| entry.page == *page));
                for page in &layout.pages {
                    self.pdf_thumb_focus.entry(page.page).or_insert_with(|| cx.focus_handle());
                }
                let focus_handles = self.pdf_thumb_focus.clone();
                let select = on_select.clone();
                self.pdf_reader.surface.thumbnails(layout, self.pdf.page(), theme, page_label, on_select,
                    |info, selected, visual| {
                        let id = 400000 + u64::from(info.page);
                        let visual = if let Some(edge) = info.actual_edge {
                            semantic::element(visual, 600000 + u64::from(info.page), id,
                                fm_platform_windows::accessibility::Role::Image,
                                fm_settings::localization::format("preview.pdf.rendered_page", &[
                                    ("page", info.page.saturating_add(1).to_string()), ("pages", pages.to_string()), ("edge", edge.to_string())]),
                                None, None, frame).into_any_element()
                        } else { visual };
                        let focus = focus_handles[&info.page].clone(); let keyboard_focus = focus.clone();
                        let page = info.page; let select = select.clone();
                        semantic::element(div().id(("preview-pdf-thumbnail-focus", page as usize)).size_full().track_focus(&focus).tab_stop(true)
                            .on_key_down(move |event: &KeyDownEvent, w, cx| {
                                if keyboard_focus.is_focused(w) && !event.is_held && !event.keystroke.modifiers.modified()
                                    && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    select(page, w, cx); cx.stop_propagation();
                                }
                            }).child(visual), id, 1, fm_platform_windows::accessibility::Role::Button,
                            page_label(page), Some(semantic::Route::Preview), Some(focus), frame).checked(selected).into_any_element()
                    })
            } else { self.pdf_thumb_focus.clear(); div().into_any_element() };
            self.pdf_reader.surface.viewport(Kind::Thumbnail, "preview-pdf-reader-thumbnails".into(), thumbnails, thumb_measure)
        } else {if !overview { self.pdf_thumb_focus.clear(); } outline};
        let body=if self.pdf_text.text_enabled(){self.pdf_text_body(theme,frame,text_action.clone(),cx)}else{body.into_any_element()};
        let mut stage = div().relative().flex_1().min_h_0().flex().flex_col().child(body);
        if let Some(overlay) = pager {
            stage = stage.child(overlay.observer).child(overlay.capsule).children(overlay.flyout);
        }
        let surface=pdf_navigation_ui::compose_compact(
            stage.into_any_element(),
            navigation_content,navigation_layout,theme);
        let surface=pdf_reader::reading_transition(surface,self.pdf_reader.layout_revision(),theme);
        let text_focus=self.pdf_text_focus.clone();let keyboard=text_focus.clone();let panel_open=self.pdf_text.text_enabled();
        div().flex().flex_col().flex_1().min_h_0().min_w_0()
            .when(!panel_open,|d|d.track_focus(&text_focus))
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{if !panel_open&&keyboard.is_focused(w)&&(e.keystroke.modifiers.control||e.keystroke.modifiers.platform){let a=match e.keystroke.key.as_str(){"c"=>pdf_text_host::Action::CopySelection,"a"=>pdf_text_host::Action::SelectAll,_=>return};s.pdf_text_action(a,cx);cx.stop_propagation();}}))
            .child(surface).into_any_element()
    }
    fn pdf_navigation_button(&mut self,t:&ThemeSnapshot,frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement {
        use pdf_text_host::Action::ToggleNavigation;
        let owner=cx.entity().downgrade();let generation=self.pdf_document_generation;
        let run:pdf_text_host::OnAction=std::rc::Rc::new(move|a,_,cx|{let _=owner.update(cx,|s,cx|{
            if s.pdf_document_generation==generation{s.pdf_text_action(a,cx);}
        });});
        let focuses=&mut self.pdf_outline_focus;
        pdf_navigation_ui::control(t,&self.pdf_text.navigation,&run,|visual,c|{
            let focus=focuses.entry(u32::MAX).or_insert_with(||cx.focus_handle()).clone();let keyboard=focus.clone();let pointer=focus.clone();
            let visual=visual.track_focus(&focus).tab_stop(true).on_mouse_down(MouseButton::Left,move|_,w,_|w.focus(&pointer)).on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{if keyboard.is_focused(w)&&!e.is_held&&!e.keystroke.modifiers.modified()&&matches!(e.keystroke.key.as_str(),"enter"|"space"){s.pdf_text_action(ToggleNavigation,cx);cx.stop_propagation();}}));
            semantic::element(visual,153,1,fm_platform_windows::accessibility::Role::Button,c.label,Some(semantic::Route::Preview),Some(focus),frame).expanded(c.expanded).into_any_element()
        })
    }
    fn pdf_text_outline(&mut self,t:&ThemeSnapshot,frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement{
        let generation=self.pdf_document_generation;let owner=cx.entity().downgrade();
        let run:pdf_text_host::OnAction=std::rc::Rc::new(move|a,_,cx|{let _=owner.update(cx,|s,cx|{if s.pdf_document_generation==generation{s.pdf_text_action(a,cx);}});});
        let focuses=&mut self.pdf_outline_focus;
        self.pdf_text.outline_view_with(t,run,|node,title,a,enabled,visual|{
            let id=2600000+u64::from(node);let focus=focuses.entry(node).or_insert_with(||cx.focus_handle()).clone();let keyboard=focus.clone();
            let visual=div().id(("popup-pdf-outline",node)).track_focus(&focus).tab_stop(enabled).child(visual)
                .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{if enabled&&keyboard.is_focused(w)&&!e.is_held&&matches!(e.keystroke.key.as_str(),"enter"|"space"){s.pdf_text_action(a,cx);cx.stop_propagation();}}));
            semantic::element(visual,id,1,fm_platform_windows::accessibility::Role::Button,title.to_owned(),enabled.then_some(semantic::Route::Preview),Some(focus),frame).disabled(!enabled).into_any_element()
        })
    }
    fn playback_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if self.mode != PaneMode::Preview || !self.available {
            return false;
        }
        let key = event.keystroke.key.as_str();
        if let Some(media) = &self.media {
            let command = match key {
                "space" => 0,
                "left" => 1,
                "right" => 2,
                _ => return false,
            };
            if command != 0 || !event.is_held {
                media.update(cx, |media, cx| media.command(command, cx));
            }
            return true;
        }
        if !self.image_animated || self.animation_playback.duration_ms == 0 {
            return false;
        }
        let action = match key {
            "space" if event.is_held => return true,
            "space" => image_tools::Action::TogglePlaying,
            "left" | "right" => {
                let animation = &self.animation_playback;
                let fraction = animation.position_ms as f32 / animation.duration_ms as f32;
                let step = animation_playback::SEEK_FRACTION_STEP;
                let step = if key == "left" { -step } else { step };
                image_tools::Action::SeekTo((fraction + step).clamp(0., 1.))
            }
            _ => return false,
        };
        self.image_action(action, cx);
        true
    }

    fn shows_office_content(&self) -> bool {
        self.office_content_view
            .unwrap_or_else(|| crate::office_native::prefers_builtin(&self.file.path))
    }

    fn switch_office_view(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.available || self.aggregate || self.mode != PaneMode::Preview
            || !crate::office_native::builtin_view(&self.file.path)
            || self.information.as_ref().is_none_or(|info| info.is_dir || info.size.is_none() || info.file != self.file)
        {
            return false;
        }
        self.office_content_view = Some(!self.shows_office_content());
        self.office_find = false;
        self.office_find_focus = false;
        self.markdown_navigation.stop_find();
        cx.notify();
        true
    }

    fn office_section_command(&mut self, node:u64,cx:&mut Context<Self>)->bool {
        if self.mode!=PaneMode::Preview || self.office_find || !self.available
            || self.office_pages.document().is_none()
            || self.office.as_ref().is_some_and(|office|crate::office_native::NativeOffice::showing(office,cx)) {
            return false;
        }
        if self.office_navigation.act(node,&mut self.office_pages){
            cx.notify();
            return true;
        }
        false
    }

    fn office_view_control(&self, theme: &ThemeSnapshot, frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let label = fm_settings::localization::tr(if self.shows_office_content() {
            "preview.office.original_layout"
        } else {
            "preview.office.document_content"
        });
        let focus = self.office_view_focus.clone();
        let mouse_focus = focus.clone();
        let keyboard = focus.clone();
        let surface = crate::ui_style::command_hover_surface(theme, false);
        let visual = div().id("office-preview-mode").h(px((theme.details_font_size * 1.5 + 5.).max(23.)))
            .min_w_0().flex().items_center().px(px(theme.gap))
            .rounded(px(crate::ui_style::CornerRadii::new(theme).control))
            .border_1().border_color(common_header::divider_color(theme))
            .bg(rgb(theme.panel)).text_color(rgb(theme.accent)).cursor_pointer()
            .hover(move |style| style.bg(surface))
            .track_focus(&focus).tab_stop(true).child(label)
            .on_mouse_down(MouseButton::Left, move |_, w, _| w.focus(&mouse_focus))
            .on_click(cx.listener(|s, event: &ClickEvent, _, cx| {
                if !event.is_keyboard() { s.switch_office_view(cx); }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
                if keyboard.is_focused(w) && !event.is_held && !event.keystroke.modifiers.modified()
                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                {
                    s.switch_office_view(cx);
                    cx.stop_propagation();
                }
            }));
        semantic::element(visual, OFFICE_VIEW, 1, fm_platform_windows::accessibility::Role::Button,
            label, Some(semantic::Route::Preview), Some(focus), frame).into_any_element()
    }

    fn office_text_searchable(&self, cx: &App) -> bool {
        self.mode == PaneMode::Preview && self.available && !self.aggregate && !self.loading
            && crate::office_native::eligible(&self.file.path)
            && (self.shows_office_content() || self.office.as_ref()
                .is_some_and(|view| !crate::office_native::NativeOffice::has_original(view, cx)))
            && matches!(&self.text, UiText::Verbatim(text) if !text.trim().is_empty())
    }

    fn open_office_find(&mut self, cx: &mut Context<Self>) {
        if !self.office_text_searchable(cx) { return; }
        self.office_find = true;
        self.office_find_focus = true;
        cx.notify();
    }

    fn pdf_find_shortcut(&mut self,k:&Keystroke,w:&mut Window,cx:&mut Context<Self>)->bool {
        if self.mode!=PaneMode::Preview || self.pdf_page_size.is_none() || self.pdf_menu.is_some(){return false;}
                    if (k.modifiers.control||k.modifiers.platform)&&!k.modifiers.alt&&k.key=="f"{
                        if !self.pdf_text.search_expanded(){self.pdf_text_action(pdf_text_host::Action::ToggleSearch,cx);}
                        w.focus(&self.pdf_query.read(cx).focus);return true;
                    }else if self.pdf_text.search_expanded() && k.key=="escape" && !k.modifiers.modified() && self.pdf_query.read(cx).buffer.marked.is_none(){
                        self.pdf_text_action(pdf_text_host::Action::ToggleSearch,cx);return true;
                    }else if self.pdf_text.search_expanded() && k.key=="f3" && !k.modifiers.control&&!k.modifiers.platform&&!k.modifiers.alt {
                        self.pdf_text_action(if k.modifiers.shift {pdf_text_host::Action::PreviousHit}else{pdf_text_host::Action::NextHit},cx);return true;
                    }
        false
    }
    fn pdf_text_action(&mut self,action:pdf_text_host::Action,cx:&mut Context<Self>){
        if !self.available||self.pdf_page_size.is_none(){return;}
        let query=self.pdf_query.read(cx).buffer.text.clone();
        let base=self.pdf_base_bytes(&self.text,cx).saturating_sub(self.pdf_text.retention_bytes()).saturating_add(self.pdf_reader.surface.images.bytes());
        let retention=&mut self.retention;let pinned=self.pinned;
        let jump=self.pdf_text.dispatch_app(action,&query,|bytes|retention.as_mut().is_some_and(|r|r.retain(pinned,base.saturating_add(bytes))),cx);
        record(serde_json::json!({"event":"pdf_text_action","host":"popup","action":format!("{:?}",action),"hits":self.pdf_text.search_hit_count(),"jump":jump,"query":self.pdf_text.search_query(),"active_hit":self.pdf_text.active_hit_index(),"active_page":self.pdf.page(),"status":format!("{:?}",self.pdf_text.search_status())}));
        if matches!(action, pdf_text_host::Action::ToggleSearch) {
            if self.pdf_text.search_expanded() {
                self.search_flyout_epoch = self.search_flyout_epoch.wrapping_add(1);
            }
            self.focus_request = Some(if self.pdf_text.search_expanded() { 140 } else { 152 });
        }
        if let Some(page)=jump{self.open_pdf_page(page,cx);}
        cx.notify();
    }
    fn pdf_vertical_capsule_items(&self, theme: &ThemeSnapshot, frame: &semantic::Frame,
        cx: &mut Context<Self>) -> Vec<AnyElement> {
        let tr = fm_settings::localization::tr;
        let field = self.pdf_page_input.read(cx);
        let input = semantic::element(self.pdf_page_input.clone(), 104, 1,
            fm_platform_windows::accessibility::Role::TextInput, tr("preview.pdf.jump_accessible"),
            Some(semantic::Route::InputEntity(self.pdf_page_input.clone())), Some(field.focus.clone()), frame)
            .value(field.buffer.text.clone());
        let search_open = self.pdf_text.search_expanded();
        let search_owner = cx.weak_entity();
        let search_toggle = floating_capsule::vector_button(
            "preview-pdf-capsule-find",
            floating_capsule::CapsuleIcon::Search,
            fm_settings::localization::tr("查找文档内容 · Ctrl+F"),
            true,
            search_open,
            true,
            theme,
            move |w, cx| {
                let _ = search_owner.update(cx, |s, cx| {
                    s.pdf_text_action(pdf_text_host::Action::ToggleSearch, cx);
                    if s.pdf_text.search_expanded() {
                        w.focus(&s.pdf_query.read(cx).focus);
                    }
                });
            },
        );
        let search_focus = self.pdf_text_button_focus[8].clone();
        let search_el = semantic::element(
            search_toggle, 152, 1,
            fm_platform_windows::accessibility::Role::Button,
            tr("preview.pdf.search.find_document"),
            Some(semantic::Route::Preview),
            Some(search_focus),
            frame,
        )
        .checked(search_open)
        .expanded(search_open)
        .into_any_element();
        pdf_controls::vertical_page_items(
            theme,
            self.pdf.page_number(),
            self.pdf.pages(),
            search_el,
            self.button(74, tr("上一页"), 3, frame, cx).into_any_element(),
            input.into_any_element(),
            self.button(75, tr("下一页"), 4, frame, cx).into_any_element(),
        )
    }

    fn sync_reader_or_image_zoom_input(&self, percent: u16, w: &Window, cx: &mut Context<Self>) {
        if self.reader_zoom_input.read(cx).focus.is_focused(w) { return; }
        let text = format!("{percent}%");
        if self.reader_zoom_input.read(cx).buffer.text == text { return; }
        self.reader_zoom_input.update(cx, |input, cx| {
            let end = text.len();
            input.buffer = TextBuffer { text, selection: end..end, anchor: end, ..Default::default() };
            cx.notify();
        });
    }

    fn sync_reader_or_image_zoom_now(&self, cx: &mut Context<Self>) {
        let image_mode = self.mode == PaneMode::Preview && self.image.is_some()
            && self.media.is_none() && self.pdf_page_size.is_none();
        let percent = if image_mode {
            (self.image_actual_zoom() * 100.).round().clamp(1., 1600.) as u16
        } else {
            self.reader_zoom
        };
        let text = format!("{percent}%");
        self.reader_zoom_input.update(cx, |input, cx| {
            let end = text.len();
            input.buffer = TextBuffer { text, selection: end..end, anchor: end, ..Default::default() };
            cx.notify();
        });
    }

    fn submit_reader_or_image_zoom(&mut self, cx: &mut Context<Self>) {
        let draft = self.reader_zoom_input.read(cx).buffer.text.trim().to_owned();
        let digits = draft.strip_suffix('%').unwrap_or(&draft).trim_end();
        let image_mode = self.mode == PaneMode::Preview && self.image.is_some()
            && self.media.is_none() && self.pdf_page_size.is_none();
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(percent) = digits.parse::<u16>() {
                if image_mode {
                    self.set_image_zoom_percent(percent.clamp(25, 400), cx);
                } else {
                    self.reader_zoom = percent.clamp(70, 200);
                    cx.notify();
                }
            }
        }
        self.sync_reader_or_image_zoom_now(cx);
    }

    fn sync_search_hit_input(&self, current: usize, w: &Window, cx: &mut Context<Self>) {
        if self.search_hit_input.read(cx).focus.is_focused(w) { return; }
        let text = current.to_string();
        if self.search_hit_input.read(cx).buffer.text == text { return; }
        self.search_hit_input.update(cx, |input, cx| {
            let end = text.len();
            input.buffer = TextBuffer { text, selection: end..end, anchor: end, ..Default::default() };
            cx.notify();
        });
    }

    fn submit_search_hit_jump(&mut self, cx: &mut Context<Self>) {
        let raw = self.search_hit_input.read(cx).buffer.text.trim().to_owned();
        let Ok(one_based) = raw.parse::<usize>() else { return; };
        if one_based == 0 { return; }
        if self.pdf_page_size.is_some() && self.pdf_text.search_expanded() {
            self.pdf_text_action(pdf_text_host::Action::JumpHit(one_based), cx);
        } else if self.tree_search_open {
            if self.catalog.as_ref().is_some_and(|c| c.archive) {
                self.archive_tree.jump_search_state(one_based);
            } else if self.markdown_navigation.json.available() {
                self.markdown_navigation.json.jump_search_state(one_based);
            }
            cx.notify();
        } else if self.markdown_navigation.rendered_reader.borrow().find_is_open() {
            text_reader::find_ui::jump_to_hit(&self.markdown_navigation.rendered_reader, one_based, cx);
        } else if self.markdown_navigation.reader.borrow().find_is_open() {
            text_reader::find_ui::jump_to_hit(&self.markdown_navigation.reader, one_based, cx);
        }
    }

    fn toggle_tree_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.tree_search_open = !self.tree_search_open;
        if self.tree_search_open {
            self.search_flyout_epoch = self.search_flyout_epoch.wrapping_add(1);
            let query = self.tree_search_query.read(cx).buffer.text.clone();
            if let Some(catalog) = self.catalog.as_ref().filter(|c| c.archive) {
                self.archive_tree.set_search(&query, catalog);
            } else if self.markdown_navigation.json.available() {
                self.markdown_navigation.json.set_search(&query);
            }
            w.focus(&self.tree_search_query.read(cx).focus);
        } else {
            self.archive_tree.clear_search();
            self.markdown_navigation.json.clear_search();
            w.focus(&self.focus);
        }
        cx.notify();
    }

    fn image_gallery_position(&self) -> Option<(usize, usize)> {
        if let Some(pos) = self.gallery.as_ref().and_then(gallery::Gallery::position) {
            return (pos.1 > 1).then_some(pos);
        }
        let nav = self.navigation.as_ref()?;
        if let Some((pos, total)) = nav.image_position(&self.file) {
            return (total > 1).then_some((pos + 1, total));
        }
        (nav.total > 1)
            .then(|| nav.index_for(&self.file).map(|index| (index + 1, nav.total)))
            .flatten()
    }

    fn header_zoom_pill(
        &self,
        t: &ThemeSnapshot,
        w: &Window,
        frame: &semantic::Frame,
        pdf_ready: bool,
        image_metadata: bool,
        reader_zoomable: bool,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if width < 500. {
            return None;
        }
        if pdf_ready {
            let focus = self.pdf_zoom_input.read(cx).focus.clone();
            let input_focused = focus.is_focused(w);
            if !input_focused { self.sync_pdf_zoom_input(cx); }
            let current = self.pdf.effective_percent().round().clamp(
                f32::from(pdf::MIN_PERCENT),
                f32::from(pdf::MAX_PERCENT),
            ) as u16;
            let label = fm_settings::localization::format("preview.pdf.status", &[
                ("page", self.pdf.page_number().to_string()), ("pages", self.pdf.pages().to_string()),
                ("percent", format!("{:.0}", self.pdf.effective_percent())),
                ("degrees", self.pdf.rotation().degrees().to_string()),
            ]);
            let input = semantic::element(self.pdf_zoom_input.clone(), 107, 1,
                fm_platform_windows::accessibility::Role::TextInput, label,
                Some(semantic::Route::InputEntity(self.pdf_zoom_input.clone())), Some(focus), frame)
                .value(self.pdf_zoom_input.read(cx).buffer.text.clone())
                .into_any_element();
            let set_owner = cx.weak_entity();
            let step_owner = cx.weak_entity();
            return Some(zoom_pill::render(
                &self.zoom_pill,
                t,
                zoom_pill::Props {
                    current,
                    min: pdf::MIN_PERCENT,
                    max: pdf::MAX_PERCENT,
                    step: 10,
                    enabled: self.available,
                    input,
                    input_focused,
                    on_set: std::rc::Rc::new(move |pct, _, cx| {
                        let _ = set_owner.update(cx, |s, cx| {
                            s.pdf_action(pdf::Action::Percent(pct), cx);
                        });
                    }),
                    on_step: std::rc::Rc::new(move |delta, _, cx| {
                        let _ = step_owner.update(cx, |s, cx| {
                            let cur = s.pdf.effective_percent().round() as i16;
                            let next = (cur + delta).clamp(pdf::MIN_PERCENT as i16, pdf::MAX_PERCENT as i16) as u16;
                            s.pdf_action(pdf::Action::Percent(next), cx);
                        });
                    }),
                },
            ));
        }
        if image_metadata {
            let current = (self.image_actual_zoom() * 100.).round().clamp(1., 1600.) as u16;
            self.sync_reader_or_image_zoom_input(current, w, cx);
            let input_focused = self.reader_zoom_input.read(cx).focus.is_focused(w);
            let set_owner = cx.weak_entity();
            let step_owner = cx.weak_entity();
            return Some(zoom_pill::render(
                &self.zoom_pill,
                t,
                zoom_pill::Props {
                    current: current.clamp(25, 400),
                    min: 25,
                    max: 400,
                    step: 10,
                    enabled: self.available,
                    input: self.reader_zoom_input.clone().into_any_element(),
                    input_focused,
                    on_set: std::rc::Rc::new(move |pct, _, cx| {
                        let _ = set_owner.update(cx, |s, cx| s.set_image_zoom_percent(pct, cx));
                    }),
                    on_step: std::rc::Rc::new(move |delta, _, cx| {
                        let _ = step_owner.update(cx, |s, cx| s.step_image_zoom_percent(delta, cx));
                    }),
                },
            ));
        }
        if reader_zoomable {
            let current = self.reader_zoom;
            self.sync_reader_or_image_zoom_input(current, w, cx);
            let input_focused = self.reader_zoom_input.read(cx).focus.is_focused(w);
            let set_owner = cx.weak_entity();
            let step_owner = cx.weak_entity();
            return Some(zoom_pill::render(
                &self.zoom_pill,
                t,
                zoom_pill::Props {
                    current,
                    min: 70,
                    max: 200,
                    step: 10,
                    enabled: self.available,
                    input: self.reader_zoom_input.clone().into_any_element(),
                    input_focused,
                    on_set: std::rc::Rc::new(move |pct, _, cx| {
                        let _ = set_owner.update(cx, |s, cx| {
                            s.reader_zoom = pct.clamp(70, 200);
                            cx.notify();
                        });
                    }),
                    on_step: std::rc::Rc::new(move |delta, _, cx| {
                        let _ = step_owner.update(cx, |s, cx| {
                            s.reader_zoom = (s.reader_zoom as i16 + delta).clamp(70, 200) as u16;
                            cx.notify();
                        });
                    }),
                },
            ));
        }
        None
    }

    fn pdf_search_flyout(
        &self,
        w: &Window,
        _t: &ThemeSnapshot,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> Option<floating_capsule::SearchFlyoutProps> {
        if !self.pdf_text.search_expanded() {
            return None;
        }
        let query_focus = self.pdf_query.read(cx).focus.clone();
        let query_focused = query_focus.is_focused(w);
        let query_text = self.pdf_query.read(cx).buffer.text.clone();
        let query_chars = floating_capsule::visual_units(query_text.trim());
        let query_input = semantic::element(
            self.pdf_query.clone(),
            140,
            1,
            fm_platform_windows::accessibility::Role::TextInput,
            fm_settings::localization::tr("preview.pdf.search.placeholder"),
            Some(semantic::Route::InputEntity(self.pdf_query.clone())),
            Some(query_focus),
            frame,
        )
        .focus_outline(false)
        .value(query_text)
        .into_any_element();
        let current = self.pdf_text.active_hit_index();
        let total = self.pdf_text.search_hit_count();
        self.sync_search_hit_input(current, w, cx);
        let index_focused = self.search_hit_input.read(cx).focus.is_focused(w);
        let status_note = if self.pdf_text.search_busy() {
            fm_settings::localization::tr("正在查找…").to_owned()
        } else if matches!(self.pdf_text.search_status(), pdf_text_host::SearchStatus::Complete) && total == 0 {
            "未找到匹配项".to_owned()
        } else {
            String::new()
        };
        let can_nav = !self.pdf_text.search_busy() && total > 0;
        let doc_gen = self.pdf_document_generation;
        let prev_owner = cx.weak_entity();
        let next_owner = cx.weak_entity();
        let close_owner = cx.weak_entity();
        Some(floating_capsule::SearchFlyoutProps {
            id: "preview-pdf-search-flyout",
            epoch: self.search_flyout_epoch,
            query_input,
            query_focused,
            query_chars,
            index_input: self.search_hit_input.clone().into_any_element(),
            index_focused,
            total_hits: total,
            status_note,
            can_navigate: can_nav,
            on_prev: std::rc::Rc::new(move |_, cx| {
                let _ = prev_owner.update(cx, |s, cx| {
                    if s.pdf_document_generation == doc_gen {
                        s.pdf_text_action(pdf_text_host::Action::PreviousHit, cx);
                    }
                });
            }),
            on_next: std::rc::Rc::new(move |_, cx| {
                let _ = next_owner.update(cx, |s, cx| {
                    if s.pdf_document_generation == doc_gen {
                        s.pdf_text_action(pdf_text_host::Action::NextHit, cx);
                    }
                });
            }),
            on_close: std::rc::Rc::new(move |w, cx| {
                let _ = close_owner.update(cx, |s, cx| {
                    if s.pdf_document_generation == doc_gen {
                        s.pdf_text_action(pdf_text_host::Action::ToggleSearch, cx);
                        w.focus(&s.focus);
                    }
                });
            }),
        })
    }

    fn reader_search_flyout(
        &self,
        reader: &text_reader::Shared,
        w: &Window,
        _t: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<floating_capsule::SearchFlyoutProps> {
        let (query_entity, current, total, can_nav, status_note) =
            text_reader::find_ui::flyout_parts(reader, cx)?;
        let query_focused = query_entity.read(cx).focus.is_focused(w);
        let query_chars = floating_capsule::visual_units(query_entity.read(cx).buffer.text.trim());
        self.sync_search_hit_input(current, w, cx);
        let index_focused = self.search_hit_input.read(cx).focus.is_focused(w);
        let prev_reader = reader.clone();
        let next_reader = reader.clone();
        let close_reader = reader.clone();
        Some(floating_capsule::SearchFlyoutProps {
            id: "preview-text-search-flyout",
            epoch: self.search_flyout_epoch,
            query_input: query_entity.into_any_element(),
            query_focused,
            query_chars,
            index_input: self.search_hit_input.clone().into_any_element(),
            index_focused,
            total_hits: total,
            status_note,
            can_navigate: can_nav,
            on_prev: std::rc::Rc::new(move |w, cx| {
                text_reader::find_ui::native(
                    &prev_reader,
                    text_reader::find_ui::Kind::Previous,
                    fm_platform_windows::accessibility::Action::Click,
                    None,
                    w,
                    cx,
                );
            }),
            on_next: std::rc::Rc::new(move |w, cx| {
                text_reader::find_ui::native(
                    &next_reader,
                    text_reader::find_ui::Kind::Next,
                    fm_platform_windows::accessibility::Action::Click,
                    None,
                    w,
                    cx,
                );
            }),
            on_close: std::rc::Rc::new(move |w, cx| {
                text_reader::find_ui::native(
                    &close_reader,
                    text_reader::find_ui::Kind::Close,
                    fm_platform_windows::accessibility::Action::Click,
                    None,
                    w,
                    cx,
                );
            }),
        })
    }

    fn tree_search_flyout(
        &self,
        w: &Window,
        _t: &ThemeSnapshot,
        is_archive: bool,
        cx: &mut Context<Self>,
    ) -> Option<floating_capsule::SearchFlyoutProps> {
        if !self.tree_search_open {
            return None;
        }
        let query_focused = self.tree_search_query.read(cx).focus.is_focused(w);
        let query_text = self.tree_search_query.read(cx).buffer.text.trim().to_owned();
        let query_chars = floating_capsule::visual_units(&query_text);
        let (current, total) = if is_archive {
            self.archive_tree.search_counts()
        } else {
            self.markdown_navigation.json.search_counts()
        };
        self.sync_search_hit_input(current, w, cx);
        let index_focused = self.search_hit_input.read(cx).focus.is_focused(w);
        let status_note = if !query_text.is_empty() && total == 0 {
            "未找到匹配项".to_owned()
        } else {
            String::new()
        };
        let prev_owner = cx.weak_entity();
        let next_owner = cx.weak_entity();
        let close_owner = cx.weak_entity();
        Some(floating_capsule::SearchFlyoutProps {
            id: if is_archive { "preview-archive-search-flyout" } else { "preview-json-search-flyout" },
            epoch: self.search_flyout_epoch,
            query_input: self.tree_search_query.clone().into_any_element(),
            query_focused,
            query_chars,
            index_input: self.search_hit_input.clone().into_any_element(),
            index_focused,
            total_hits: total,
            status_note,
            can_navigate: total > 0,
            on_prev: std::rc::Rc::new(move |w, cx| {
                let _ = prev_owner.update(cx, |s, cx| {
                    if is_archive { s.archive_tree.step_search(false, w); }
                    else { s.markdown_navigation.json.step_search(false, w); }
                    cx.notify();
                });
            }),
            on_next: std::rc::Rc::new(move |w, cx| {
                let _ = next_owner.update(cx, |s, cx| {
                    if is_archive { s.archive_tree.step_search(true, w); }
                    else { s.markdown_navigation.json.step_search(true, w); }
                    cx.notify();
                });
            }),
            on_close: std::rc::Rc::new(move |w, cx| {
                let _ = close_owner.update(cx, |s, cx| {
                    if s.tree_search_open { s.toggle_tree_search(w, cx); }
                });
            }),
        })
    }

    fn pdf_text_tools(&self,t:&ThemeSnapshot,w:&Window,frame:&semantic::Frame,cx:&mut Context<Self>)->pdf_text_controls::Parts{
        use pdf_text_controls::{Kind,State};
        let focus=self.pdf_query.read(cx).focus.clone();
        let query_focused = focus.is_focused(w);
        let input=semantic::element(self.pdf_query.clone(),140,1,fm_platform_windows::accessibility::Role::TextInput,fm_settings::localization::tr("preview.pdf.search.placeholder"),Some(semantic::Route::InputEntity(self.pdf_query.clone())),Some(focus),frame).focus_outline(false).value(self.pdf_query.read(cx).buffer.text.clone()).into_any_element();
        let generation=self.pdf_document_generation;let owner=cx.entity().downgrade();
        let run:pdf_text_host::OnAction=std::rc::Rc::new(move|a,_,cx|{let _=owner.update(cx,|s,cx|{if s.pdf_document_generation==generation{s.pdf_text_action(a,cx);}});});
        let state=State{search_expanded:self.pdf_text.search_expanded(),query_focused,hit_count:self.pdf_text.search_hit_count(),current_hit:self.pdf_text.active_hit_index(),pending:self.pdf_text.search_busy(),status:self.pdf_text.search_status(),progress:self.pdf_text.search_progress()};
        pdf_text_controls::parts(t,state,input,run,|visual,c|{
            let id=match c.kind {Kind::Find=>142,Kind::Previous=>143,Kind::Next=>144,Kind::SearchToggle=>152,Kind::CloseSearch=>156};
            let focus=self.pdf_text_button_focus[match id {152=>8,156=>9,_=>(id-141)as usize}].clone();let keyboard=focus.clone();let action=c.action;let enabled=c.enabled;
            let pointer_focus=focus.clone();
            let visual=visual.track_focus(&focus).tab_stop(enabled).on_mouse_down(MouseButton::Left,move|_,w,_|w.focus(&pointer_focus)).on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{if enabled&&keyboard.is_focused(w)&&!e.is_held&&matches!(e.keystroke.key.as_str(),"enter"|"space"){s.pdf_text_action(action,cx);cx.stop_propagation();}}));
            semantic::element(visual,id,1,fm_platform_windows::accessibility::Role::Button,c.label,enabled.then_some(semantic::Route::Preview),Some(focus),frame).segment_focus(c.kind==Kind::SearchToggle).checked(c.selected).disabled(!enabled)
                .when(c.kind == Kind::SearchToggle, |button| button.expanded(c.selected)).into_any_element()
        },|visual,label|{
            let label=if label.is_empty(){fm_settings::localization::tr("preview.pdf.search.find_document").to_owned()}else{label};
            semantic::element(visual,148,1,fm_platform_windows::accessibility::Role::Label,label,None,None,frame).into_any_element()
        },true)
    }
    fn pdf_text_body(&self,t:&ThemeSnapshot,frame:&semantic::Frame,run:pdf_text_host::OnAction,cx:&mut Context<Self>)->AnyElement{
        self.pdf_text.body_with(t,&self.pdf_text_focus,run,|a,label,visual|{
            let id=if matches!(a,pdf_text_host::Action::SelectAll){146}else{147};let focus=self.pdf_text_button_focus[(id-141)as usize].clone();let keyboard=focus.clone();
            let visual=div().id(("popup-pdf-text-body-action",id)).track_focus(&focus).tab_stop(true).child(visual).on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{if keyboard.is_focused(w)&&!e.is_held&&matches!(e.keystroke.key.as_str(),"enter"|"space"){s.pdf_text_action(a,cx);cx.stop_propagation();}}));
            semantic::element(visual,id,149,fm_platform_windows::accessibility::Role::Button,label.to_owned(),Some(semantic::Route::Preview),Some(focus),frame).into_any_element()
        })
    }
    fn pdf_chrome(&self, theme: &ThemeSnapshot) -> Option<crate::ui_style::PdfChromeRadii> {
        self.file.path.extension().filter(|ext| ext.eq_ignore_ascii_case("pdf"))
            .map(|_| crate::ui_style::PdfChromeRadii::new(theme))
    }

    fn button(
        &self,
        id: u64,
        label: &str,
        command: u8,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> semantic::Semantic {
        let base = self.theme.read(cx).clone();
        let focus = self.button_focus[command as usize].clone();
        let reason = if matches!(command, 5 | 6) {
            self.navigation_reason(command == 6)
        } else {
            self.page_disabled_reason(command)
        };
        let pdf_hold = self.mode == PaneMode::Preview && self.available
            && self.pdf_page_size.is_some() && matches!(command, 3 | 4);
        let reason = if pdf_hold && self.pdf_reader.surface.body_scroll.max_offset().height > px(0.) {
            None
        } else { reason };
        let enabled = reason.is_none();
        let short_pdf = cx.weak_entity();
        let long_pdf = cx.weak_entity();
        let checked = match command {
            0 => self.pinned,
            7 => self.mode == PaneMode::Preview,
            8 => self.mode == PaneMode::Information,
            17 => self.document_mode(cx) == fm_application::preview_model::markdown::Mode::Rendered,
            18 => self.document_mode(cx) == fm_application::preview_model::markdown::Mode::Source,
            21 => self.pdf.mode() == pdf::Mode::FitPage,
            22 => self.pdf.mode() == pdf::Mode::FitWidth,
            26 => self.pdf_reader.mode() == fm_application::preview_model::pdf_reader::Mode::Continuous,
            27 => self.pdf_text.navigation.open(),
            28 => self.wrap_text(cx),
            _ => false,
        };
        let background = if checked && matches!(command, 0 | 17 | 18 | 22) { base.selected }
            else if matches!(command, 17 | 18) { base.canvas }
            else if matches!(command, 0 | 2..=6 | 25 | 31 | 32) { common_header::chrome_color(&base) }
            else { base.raised };
        let t = markdown_view::colors::surface(&base, background);
        use crate::ui_catalog::{self, CommandId, CommandState};
        let identity = match command {
            0 => CommandId::PinPreview,
            1 => CommandId::RefreshPreview,
            2 => CommandId::ClosePreview,
            3 => CommandId::PreviousPage,
            4 => CommandId::NextPage,
            5 => CommandId::PreviousFile,
            6 => CommandId::NextFile,
            7 => CommandId::PreviewContent,
            17 => CommandId::MarkdownRendered,
            18 => CommandId::MarkdownSource,
            _ => CommandId::PreviewInformation,
        };
        let presentation =
            ui_catalog::resolve(identity, CommandState::enabled(enabled).checked(checked));
        // The card owns density; command identity/glyphs still come from the catalog.
        let body = if matches!(command, 17 | 18) {
            div().whitespace_nowrap().child(label.to_owned()).into_any_element()
        } else if command==28 {div().whitespace_nowrap().child(fm_settings::localization::tr("换行")).into_any_element()}
        else if command==29 {div().child(label.to_owned()).into_any_element()}
        else if command==30 {div().whitespace_nowrap().child(format!("{}%", self.reader_zoom)).into_any_element()}
        else if matches!(command, 3 | 4) && self.pdf_page_size.is_some() {
            let icon = if command == 3 {
                floating_capsule::CapsuleIcon::Up
            } else {
                floating_capsule::CapsuleIcon::Down
            };
            floating_capsule::vector_glyph(icon, if enabled { t.text } else { t.disabled }).into_any_element()
        }
        else if command == 0 {
            let icon_color = if !enabled { t.disabled } else if checked { t.accent } else { t.text };
            let glyph = crate::chrome_ui::controls::caption_icon(crate::ui_catalog::Glyph::Pin, icon_color);
            if self.pin_epoch > 0 && !t.reduce_motion && t.animation_ms > 0 {
                glyph
                    .with_animation(
                        ("preview-pin-motion", self.pin_epoch),
                        Animation::new(Duration::from_millis(185)),
                        move |el, progress| {
                            // Subtle tactile pin press & spring settle
                            let dip = (progress * std::f32::consts::PI).sin() * if checked { 2.2 } else { -1.6 };
                            el.relative().top(px(dip))
                        },
                    )
                    .into_any_element()
            } else {
                glyph.into_any_element()
            }
        }
        else if command == 2 {
            let icon_color = if !enabled { t.disabled } else { t.text };
            crate::chrome_ui::controls::caption_icon(crate::ui_catalog::Glyph::Close, icon_color).into_any_element()
        }
        else if matches!(command, 31 | 32) {
            let icon = if label == fm_settings::localization::tr("preview.pdf.exit_fullscreen")
                || label == fm_settings::localization::tr("还原窗口") {
                crate::ui_catalog::Glyph::RestoreWindow
            } else { crate::ui_catalog::Glyph::Maximize };
            crate::chrome_ui::controls::caption_icon(icon, t.text).into_any_element()
        }
        else if command==22 {
            div().whitespace_nowrap().child(label.to_owned()).into_any_element()
        }
        else if matches!(command,19|20) {
            let icon = if command == 19 {
                floating_capsule::CapsuleIcon::Minus
            } else {
                floating_capsule::CapsuleIcon::Plus
            };
            floating_capsule::vector_glyph(icon, if enabled { t.text } else { t.disabled }).into_any_element()
        } else if command >= 19 {
            if matches!(command, 25..=27) {
                crate::ui_style::glyph(match command {
                    25 => crate::ui_catalog::Glyph::More,
                    26 => crate::ui_catalog::Glyph::Document,
                    _ => crate::ui_catalog::Glyph::View,
                }, 13.5, if enabled { t.text } else { t.muted }).into_any_element()
            } else {
                match command {
                    23 => crate::ui_style::glyph_inherited(crate::ui_catalog::Glyph::Rotate, 14.).into_any_element(),
                    24 => crate::ui_style::glyph_inherited(crate::ui_catalog::Glyph::PageJump, 14.).into_any_element(),
                    _ => div().child(fm_settings::localization::tr("preview.pdf.fit_page_short")).into_any_element(),
                }
            }
        } else if let Some(icon) = presentation.spec.icon {
            let icon_color = if !enabled {
                t.disabled
            } else if command == 0 && checked {
                t.accent
            } else {
                t.text
            };
            crate::ui_style::glyph(icon, 13., icon_color).into_any_element()
        } else if matches!(command, 17 | 18 | 22 | 27) {
            div().flex_shrink_0().whitespace_nowrap().child(presentation.spec.label).into_any_element()
        } else {
            crate::ui_style::command_content(&presentation, true, &t).into_any_element()
        };
        let label = if command >= 17 || command == 0 && self.pinned {
            label.to_owned()
        } else {
            presentation.spec.label.to_owned()
        };
        let semantic_label = reason
            .map(|reason| format!("{label} · {reason}"))
            .unwrap_or_else(|| label.clone());
        let hint = semantic_label.clone();
        let hint_theme = t.clone();
        let metrics = crate::ui_style::Metrics::new(&t);
        let pdf_vertical_btn = self.pdf_page_size.is_some() && matches!(command, 3 | 4 | 19 | 20);
        let button_radius = if pdf_vertical_btn {
            floating_capsule::VERTICAL_BUTTON_EDGE * 0.5
        } else if matches!(command, 17 | 18 | 28) {
            common_header::metrics(&t).mode_height * 0.5
        } else {
            metrics.control_radius
        };
        let edge = if pdf_vertical_btn {
            floating_capsule::VERTICAL_BUTTON_EDGE
        } else if matches!(command, 0 | 2..=6 | 25 | 31 | 32) || self.pdf_page_size.is_some() && matches!(command, 19..=27) {
            common_header::title_action_edge(&t)
        } else {
            metrics.control_height
        };
        let close_danger = command == 2;
        let danger_face = close_danger.then(|| crate::ui_style::button::Face::new(&t, crate::ui_style::button::Tone::Danger, enabled));
        semantic::element(
            div()
                .id(("preview-button", id))
                
                .h(px(edge)).when(!matches!(command, 22 | 30), |d| d.w(px(edge)))
                
                .when(matches!(command,17|18),|d|d.w(px(self.document_choice_width)).h(px(common_header::metrics(&t).mode_height)))
                .when(command==28, |d| d.w_auto().px(px(t.gap)).h(px(common_header::metrics(&t).mode_height)))
                .when(matches!(command, 22 | 30), |d| d.min_w(px(edge)).px(px(6.)))
                .flex()
                .items_center()
                .justify_center()
                .max_w_full()
                .flex_shrink_0()
                .border_1()
                .border_color(gpui::transparent_black())
                .rounded(px(button_radius))
                .when(command == 30, |d| d.border_color(common_header::divider_color(&t)))
                .when(matches!(command, 0 | 22) && checked,|d|d.bg(crate::ui_style::surface(&t,t.selected)).border_color(rgb(t.accent)))
                .when(checked && !matches!(command,17|18|21|22|26), |d| d.bg(crate::ui_style::surface(&t, t.selected)))
                .font(crate::ui_style::font(&t))
                .text_color(rgb(if !enabled {t.muted}else if checked&&matches!(command,21|22|26|27){t.accent}else{t.text}))
                .text_size(px(if matches!(command,17|18|28){self.document_choice_font}else{t.details_font_size}))
                .when(matches!(command,17|18)&&checked,|d|d.font_weight(FontWeight::SEMIBOLD))
                .child(body)
                .tooltip(move |_, cx| {
                    cx.new(|_| crate::ui_style::Hint {
                        text: hint.clone(),
                        theme: hint_theme.clone(),
                    })
                    .into()
                })
                .when(enabled, |d| {
                    d.cursor_pointer()
                        .track_focus(&focus).tab_stop(true)
                        .when(!matches!(command,17|18), |d| {
                            if let Some(danger) = danger_face.as_ref() {
                                danger.feedback(d)
                            } else {
                                d.hover(|s| s.bg(crate::ui_style::command_hover_surface(&t, checked)))
                            }
                        })
                        .when(pdf_hold, |d| floating_capsule::with_hold(
                            d, self.scrubber.hold(command == 4),
                            move |w, cx| {
                                let _ = short_pdf.update(cx, |s, cx| {
                                    w.focus(&s.focus);
                                    s.turn_page(command == 4, cx);
                                });
                            },
                            move |w, cx| {
                                let _ = long_pdf.update(cx, |s, cx| {
                                    w.focus(&s.focus);
                                    s.pdf_jump_edge(command == 4, cx);
                                });
                            },
                        ))
                        .when(!pdf_hold, |d| d.on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                            if e.is_keyboard() {
                                cx.stop_propagation();
                                return;
                            }
                            w.focus(&s.button_focus[command as usize]);
                            s.activate_button(command, w, cx);
                            cx.stop_propagation();
                        })))
                        .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                            if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                                if !e.is_held && !e.keystroke.modifiers.modified() {
                                    s.activate_button(command, w, cx);
                                }
                                cx.stop_propagation();
                            }
                        }))
                }),
            id,
            1,
            if matches!(command, 7 | 8) {
                fm_platform_windows::accessibility::Role::Tab
            } else if matches!(command, 17 | 18) {
                fm_platform_windows::accessibility::Role::RadioButton
            } else {
                fm_platform_windows::accessibility::Role::Button
            },
            semantic_label,
            Some(semantic::Route::Preview),
            Some(focus),
            frame,
        )
        .segment_focus(matches!(command, 17 | 18))
        .when(matches!(command, 0 | 17 | 18 | 21 | 22 | 26 | 27 | 28), |element| element.checked(checked))
        .when(command == 25, |element| element.expanded(self.pdf_menu.is_some()))
        .when(matches!(command, 7 | 8), |element| {
            element.selected(checked)
        })
        .disabled(!enabled)
    }
}
impl Render for PreviewWindow {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_pdf_quality(cx);
        let office_binding=if self.available&&!self.aggregate&&self.mode==PaneMode::Preview {
            self.information.as_ref().filter(|info|info.file==self.file&&!info.is_dir)
                .and_then(|info|info.size.map(|bytes|(&info.file,(bytes,info.modified_ms))))
        } else {None};
        let native_requested = !self.shows_office_content() || (!self.loading && self.document.is_none());
        crate::office_native::NativeOffice::attach(&mut self.office, office_binding.filter(|_|native_requested), cx);
        if let Some(office) = &self.office {
            crate::office_native::NativeOffice::suspend(office, self.pdf_menu.is_some(), cx);
        }
        if self.office_find && !self.office_find_focus && !self.markdown_navigation.reader.borrow().find_is_open() {
            self.office_find = false;
        }
        let office_anchor=self.office.as_ref().and_then(|v|crate::office_native::NativeOffice::floating_anchor(v,cx));
        let office_notice = self.office.as_ref().and_then(|view| crate::office_native::NativeOffice::status_label(view, cx))
            .or_else(|| (office_binding.is_some() && crate::office_native::eligible(&self.file.path))
                .then(|| fm_settings::localization::tr("preview.office.read_only").into()));
        let office_switch_visible = office_binding.is_some() && crate::office_native::builtin_view(&self.file.path)
            && self.document.is_some();
        let office_showing = self.office.as_ref().is_some_and(|view| crate::office_native::NativeOffice::showing(view, cx));

        self.pdf_input_editing = self.pdf_page_input.read(cx).focus.is_focused(w);
        self.office_pages.sync(&self.file.path, self.document.as_ref());
        let slide_reading = !office_showing && !self.office_find && self.mode == PaneMode::Preview
            && self.office_pages.document().is_some();
        let sheet = self.office_pages.worksheet();
        let workbook_content = sheet.is_some() && self.workbook_ready() && !office_showing && !self.office_find;
        self.worksheet.sync(sheet);
        let shown_document = (!office_showing && !self.office_find && !workbook_content)
            .then(|| self.office_pages.document().cloned()
            .or_else(|| self.document.clone())).flatten();
        let rendered_document = if self.mode == PaneMode::Preview && self.document_mode(cx) == fm_application::preview_model::markdown::Mode::Rendered {
            shown_document.as_ref()
        } else { None };
        self.markdown_images.sync(rendered_document, cx);
        self.markdown_navigation.sync(shown_document.as_ref());
        let json_available = self.markdown_navigation.json.sync(&self.file.path, shown_document.as_ref());
        let is_json = json_reader::is_json(&self.file.path);
        let markdown_images = self.markdown_images.images.clone();
        self.markdown_navigation.outline.set_rendered(self.mode==PaneMode::Preview && self.document_mode(cx)==fm_application::preview_model::markdown::Mode::Rendered);
        for (run,action,data) in std::mem::take(&mut self.markdown_actions) {run(action,data.as_ref(),w,cx);}
        self.markdown_navigation.reader.borrow_mut().active=false;
        for command in [3, 4, 5, 6] {
            let disabled = if command >= 5 {
                self.navigation_reason(command == 6).is_some()
            } else {
                self.page_disabled_reason(command).is_some()
            };
            if disabled && self.button_focus[command as usize].is_focused(w) {
                let other = match command {
                    3 => 4,
                    4 => 3,
                    5 => 6,
                    _ => 5,
                };
                let other_enabled = if other >= 5 {
                    self.navigation_reason(other == 6).is_none()
                } else {
                    self.page_disabled_reason(other).is_none()
                };
                let focus = if other_enabled {
                    &self.button_focus[other as usize]
                } else {
                    &self.focus
                };
                w.focus(focus);
            }
        }
        if let Some(node) = self.focus_request.take() {
            let focus = match node {
                gallery::ITEM_BASE..=368_007 => self.gallery.as_ref()
                    .and_then(|g| g.focus.get((node-gallery::ITEM_BASE) as usize)).cloned(),
                database::TABLE_BASE..=database::TABLE_LAST => self.database.as_ref()
                    .and_then(|db| db.focus.get((node-database::TABLE_BASE) as usize)).cloned(),
                workbook_tabs68::PREVIOUS|workbook_tabs68::NEXT => self.workbook_tabs.arrows.get(&node).cloned(),
                workbook_tabs68::BASE..=workbook_tabs68::LAST if node>workbook_tabs68::BASE => self.workbook_tabs.focus.get(&((node-workbook_tabs68::BASE) as u32)).cloned(),
                OFFICE_VIEW => Some(self.office_view_focus.clone()),
                READER_ZOOM_RESET if self.reader_zoom != 100 => Some(self.button_focus[30].clone()),
                1 => Some(self.focus.clone()),
                70..=72 => Some(self.button_focus[(node - 70) as usize].clone()),
                74..=75 if self.page_disabled_reason((node - 71) as u8).is_none() => {
                    Some(self.button_focus[(node - 71) as usize].clone())
                }
                77..=78 if self.navigation_reason(node == 78).is_none() => {
                    Some(self.button_focus[(node - 72) as usize].clone())
                }
                90..=91 => Some(self.button_focus[(node - 83) as usize].clone()),
                95..=96 if self.page_disabled_reason((node - 78) as u8).is_none() =>
                    Some(self.button_focus[(node - 78) as usize].clone()),
                130 => Some(self.button_focus[28].clone()),
                360011 if self.folder_size.running && !self.folder_size.cancelling => Some(self.button_focus[29].clone()),
                128..=129 => Some(self.fallback_focus[(node-128)as usize].clone()),
                120..=125 => Some(self.image_focus[(node-120)as usize].clone()),
                171..=172 => Some(self.image_focus[(node-164)as usize].clone()),
                100..=103 if self.pdf_page_size.is_some() => Some(self.button_focus[(node - 81) as usize].clone()),
                107 if self.pdf_page_size.is_some() => Some(self.pdf_zoom_input.read(cx).focus.clone()),
                104 if self.pdf_page_size.is_some() => Some(self.pdf_page_input.read(cx).focus.clone()),
                2600000..=2602047 => self.pdf_outline_focus.get(&((node-2600000)as u32)).cloned(),
                140 if self.pdf_page_size.is_some() => Some(self.pdf_query.read(cx).focus.clone()),
                153..=155 if self.pdf_page_size.is_some() => self.pdf_outline_focus.get(&(u32::MAX-(node-153)as u32)).cloned(),
                151 if self.pdf_page_size.is_some() => Some(self.pdf_text_button_focus[7].clone()),
                152 if self.pdf_page_size.is_some() => Some(self.pdf_text_button_focus[8].clone()),
                156 if self.pdf_page_size.is_some() => Some(self.pdf_text_button_focus[9].clone()),
                157 if self.page_disabled_reason(31).is_none() => Some(self.button_focus[31].clone()),
                141..=147 if self.pdf_page_size.is_some() => Some(self.pdf_text_button_focus[(node-141)as usize].clone()),
                105..=106 if self.pdf_page_size.is_some() => Some(self.button_focus[(node - 82) as usize].clone()),
                109..=110 if self.pdf_page_size.is_some() => Some(self.button_focus[(node - 83) as usize].clone()),
                111 => Some(self.button_focus[25].clone()),
                158 => Some(self.button_focus[32].clone()),
                id if preview_menu_node(id) => self.pdf_menu_focus.borrow().get(&node).cloned(),
                400000..=499999 => self.pdf_thumb_focus.get(&((node - 400000) as u32)).cloned(),
                80..=86 if self.mode == PaneMode::Preview => self.media.as_ref().and_then(|m| {
                    let media = m.read(cx);
                    let index = (node - 80) as usize;
                    media.focus_enabled(index).then(|| media.focus(index))
                }),
                88 if self.mode == PaneMode::Preview => self.media.as_ref().and_then(|m| {
                    let media = m.read(cx);
                    media.focus_enabled(7).then(|| media.focus(7))
                }),
                89 if self.mode == PaneMode::Preview => self.media.as_ref().and_then(|m| {
                    let media = m.read(cx);
                    media.focus_enabled(9).then(|| media.focus(9))
                }),
                184 if self.mode == PaneMode::Preview => self.media.as_ref().map(|m| m.read(cx).focus(8)),
                _ => None,
            };
            if let Some(focus) = focus {
                w.focus(&focus);
            }
        }
        for seconds in std::mem::take(&mut self.seeks) {
            if let Some(media) = &self.media {
                media.update(cx, |m, cx| m.seek_seconds(seconds, cx));
            }
        }
        for volume in std::mem::take(&mut self.volumes) {
            if let Some(media) = &self.media {
                media.update(cx, |m, cx| m.set_volume(volume, cx));
            }
        }
        for id in std::mem::take(&mut self.pdf_menu_requests) {
            if let Some(menu) = self.pdf_menu.clone() { menu.update(cx, |menu, cx| menu.activate_id(id, cx)); }
        }
        for page in std::mem::take(&mut self.pdf_page_requests) {
            self.open_pdf_page(page, cx);
        }
        for action in std::mem::take(&mut self.fallback_actions) {self.fallback_action(action,cx);}
        for action in std::mem::take(&mut self.image_actions) { self.image_action(action,cx); }
        for command in std::mem::take(&mut self.commands) {
            match command {
                9 if self.mode == PaneMode::Preview => {
                    if let Some(media) = &self.media { media.update(cx, |m, cx| m.command(8, cx)); }
                }
                33 if self.mode == PaneMode::Preview => {
                    if let Some(media) = &self.media { media.update(cx, |m, cx| m.command(9, cx)); }
                }
                34 if self.mode == PaneMode::Preview => {
                    if let Some(media) = &self.media { media.update(cx, |m, cx| m.command(10, cx)); }
                }
                35 if self.mode == PaneMode::Preview => {
                    if let Some(media) = &self.media { media.update(cx, |m, cx| m.command(11, cx)); }
                }
                0 => self.pin(cx),
                1 => self.refresh(cx),
                3 => self.turn_page(false, cx),
                4 => self.turn_page(true, cx),
                command if crate::folder_preview_policy::preview_button_command(command) => self.activate_button(command, w, cx),
                10..=16 if self.mode == PaneMode::Preview => {
                    if let Some(media) = &self.media {
                        media.update(cx, |m, cx| m.command(command - 10, cx));
                    }
                }
                10..=16 => {}
                2 => self.close(w, cx),
                _ => {}
            }
        }
        // A semantic Invoke may activate a control without focusing it. If it
        // hides the focused PDF input, return focus to its visible owner.
        if self.pdf_page_size.is_some()
            && (self.mode == PaneMode::Information || !self.pdf_text.search_expanded())
            && self.pdf_query.read(cx).focus.is_focused(w)
        {
            let owner = if self.mode == PaneMode::Information {
                &self.button_focus[25]
            } else {
                &self.pdf_text_button_focus[8]
            };
            w.focus(owner);
        }
        let frame = semantic::frame(self.epoch, self.theme.read(cx).clone());
        self.markdown_frame = Some(frame.clone());
        frame.borrow_mut().focus_visibility = Some(self.focus_visibility.clone());
        if let Some(menu) = self.pdf_menu.clone() {
            let menu_frame = frame.clone(); let focuses = self.pdf_menu_focus.clone();
            menu.update(cx, |menu, _| {
                menu.decorator = Some(std::rc::Rc::new(move |row, item| {
                    focuses.borrow_mut().insert(item.id, item.focus.clone());
                    semantic::element(row, item.id, 1,
                        if item.heading { fm_platform_windows::accessibility::Role::Label }
                        else { fm_platform_windows::accessibility::Role::Button },
                        item.label, if item.heading { None } else { Some(semantic::Route::Preview) },
                        Some(item.focus), &menu_frame)
                        .disabled(!item.enabled).when(item.choice, |node| node.checked(item.selected))
                        .description(item.description).into_any_element()
                }));
            });
        }
        let t = self.theme.read(cx).clone();
        crate::ui_style::sync_window_composition(w, cx, t.background_alpha < 1.);
        let name = self
            .file
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        w.set_window_title(&fm_settings::localization::format("FilesMate 预览 · {name}", &[("name", format!("{}", name))]));
        let metrics = crate::ui_style::Metrics::new(&t);
        let code_lines=self.document.as_ref().and_then(|document|match document.blocks.as_slice() {
            [block]=>match &block.kind {
                fm_application::preview_model::markdown::BlockKind::Code{text,..}=>
                    Some(text.trim_end_matches(['\r','\n']).lines().count().max(1)),
                _=>None,
            },_=>None,
        });
        let is_code=text_reader::is_standalone_code(&self.file.path,code_lines.is_some());
        if let Some(observer)=&self.size_observer{observer.allow(self.mode==PaneMode::Preview&&!self.aggregate);}
        self.drain_size_memory(cx);
        let single_file = !self.aggregate && !self.information.as_ref().is_some_and(|info| info.is_dir);
        let reading_window = single_file.then(|| reading_window(&self.file.path)).flatten();
        let audio_only = single_file && crate::media_controls::is_audio_file(&self.file.path);
        let audio_preview = self.mode == PaneMode::Preview && audio_only;
        let video = !self.aggregate && self.media.as_ref().is_some_and(|media| !media.read(cx).audio_only());
        let media_preview = self.mode == PaneMode::Preview && (audio_only || video);
        if self.steady_navigation && self.mode == PaneMode::Preview && self.information_restore_size.is_none() {
            self.auto_size_pending = false;
            self.preview_size_pending = false;
        }
        if self.preview_size_pending && self.mode == PaneMode::Preview && !self.aggregate
            && !self.size_observer.as_ref().is_some_and(|observer| observer.sizing())
        {
            self.preview_size_pending = false;
            self.information_restore_size = None;
            self.content_height = None;
            let remembered = self.user_size_record;
            let reading_size = reading_window.map(|reader| {
                reader.initial_size(w.display(cx).map(|display| preview_dimensions(display.bounds().size)))
            });
            let preferred = initial_preview_size(remembered, audio_only, reading_size, &t, w.content_scale());
            let (file, hwnd) = (self.file.clone(), self.hwnd);
            let window = w.window_handle();
            // WM_SIZE must run after GPUI releases the window and render context.
            cx.spawn(async move |preview, cx| {
                let current = preview.update(cx, |view, _| {
                    view.file == file && view.hwnd == hwnd && view.mode == PaneMode::Preview
                        && !view.aggregate && view.user_size_record == remembered
                        && !view.size_observer.as_ref().is_some_and(|observer| observer.sizing())
                });
                if matches!(current, Ok(true)) && display_target::resize_existing_window(hwnd, preferred).is_err() {
                    let _ = window.update(cx, |_, w, _| w.resize(size(px(preferred.width), px(preferred.height))));
                }
            }).detach();
        }
        if self.auto_size_pending && !self.loading {
            if self.mode==PaneMode::Information && !self.aggregate {
                self.information_restore_size.get_or_insert_with(|| {
                    let viewport=w.viewport_size();let zoom=w.content_scale();
                    size(viewport.width*zoom,viewport.height*zoom)
                });
                self.auto_size_pending=false;self.content_height=None;
            } else if self.mode==PaneMode::Preview {
                if let Some(previous)=self.information_restore_size.take() {
                    self.resize_programmatic(w,previous);
                    self.auto_size_pending=false;self.content_height=None;
                }
            }
        }
        if audio_preview {
            self.auto_size_pending = false;
        }
        if self.auto_size_pending && reading_window.is_some() && !self.loading && self.mode == PaneMode::Preview
            && (self.pdf_page_size.is_some() || self.document.is_some()
                || workbook_content || office_showing || self.office_pages.document().is_some()
                || self.catalog.as_ref().is_some_and(|catalog| catalog.archive)
                || text_reader::supported(&self.file.path) && !self.failed_preview())
        {
            self.auto_size_pending = false;
            self.content_height = None;
        }
        if self.auto_size_pending&&!self.loading&&self.mode==PaneMode::Preview&&self.user_size_locked(){self.auto_size_pending=false;}
        if self.auto_size_pending && !self.loading && self.mode == PaneMode::Preview
            && (crate::office_native::eligible(&self.file.path) || workbook_content || self.pdf_page_size.is_some() || self.image_animated
                || self.media.is_some() && !audio_only)
        {
            let view = w.viewport_size();
            if f32::from(view.height) < 360. {
                let display = w.display(cx).map(|display| display.bounds().size.map(|v| v / w.content_scale())).unwrap_or(view);
                let plan = content_layout::card_size(f32::from(display.width), f32::from(display.height),
                    f32::from(view.width).max(580.), 480.);
                self.resize_content_programmatic(w, size(px(plan.width), px(plan.height)));
            }
            self.auto_size_pending = false;
            self.content_height = None;
        }
        if self.auto_size_pending && !self.loading && self.media.is_none() && self.office.is_none() {
            self.auto_size_pending = false;
            if self.mode == PaneMode::Preview && self.image.is_none() && self.media.is_none() && self.pdf_page_size.is_none() {
                let slide=self.office_pages.document().filter(|_|self.file.path.extension().is_some_and(|v|v.eq_ignore_ascii_case("pptx")));
                let text = slide.or(self.document.as_ref()).map(|d| d.source.to_string()).unwrap_or_else(|| crate::directory_read_status::preview_text(&self.text));
                let work = w.display(cx).map(|d| d.bounds().size).unwrap_or_else(|| w.viewport_size());
                let plan = if let Some(catalog)=self.catalog.as_ref() {
                    let row=common_header::metrics(&t).row_height;
                    let height=if catalog.archive {
                        content_layout::archive_height(t.details_font_size,t.gap,
                            common_header::metrics(&t).title_height,row,catalog.entries.len(),
                            1+usize::from(!catalog.diagnostics.is_empty()))
                    } else {common_header::metrics(&t).title_height+t.gap*5.
                        +t.details_font_size*6.+row*catalog.entries.len().min(12) as f32};
                    content_layout::card_size(f32::from(work.width),f32::from(work.height),600.,height)
                } else if self.unsupported_document() || self.failed_preview() {
                    let preview_metrics=common_header::metrics(&t);
                    let plan=content_layout::card_size(f32::from(work.width),f32::from(work.height),600.,180.);
                    let detail=crate::directory_read_status::preview_text(&self.text);
                    let hex_rows=self.fallback_hex().map_or(0,|hex|hex.lines().count());
                    let height=content_layout::recovery_height(&detail,t.font_size.max(t.details_font_size),
                        t.details_font_size,t.gap,preview_metrics.title_height,
                        preview_metrics.recovery_height,plan.width,hex_rows);
                    let height=height+self.archive_status().map_or(0.,|_|preview_metrics.footer_height.max(t.details_font_size*1.35+t.gap*0.5+1.))
                        +if self.fallback_hex().is_some(){preview_metrics.toolbar_height+t.details_font_size*1.6+t.gap}else{0.};
                    content_layout::card_size(f32::from(work.width),f32::from(work.height),plan.width,height.max(180.))
                } else if is_code {
                    let preview_metrics=common_header::metrics(&t);
                    content_layout::code_size(&text,t.details_font_size,t.gap,
                        preview_metrics.title_height+preview_metrics.toolbar_height+preview_metrics.footer_height,
                        f32::from(work.width),f32::from(work.height),self.code_wrap)
                } else {
                    content_layout::text_size(&text,t.details_font_size,metrics.control_height,t.gap,
                        f32::from(work.width),f32::from(work.height),self.document.is_some())
                };
                let plan=if let Some(slide)=slide {
                    // Use the same page and bounded image sizes as the reader. This sits
                    // in the existing first-size branch, after its explicit user-size guard.
                    let pictures=slide.images.iter().map(|image|image.height as f32+t.gap*2.).sum::<f32>();
                    content_layout::card_size(f32::from(work.width),f32::from(work.height),plan.width,plan.height+pictures)
                } else {plan};
                self.resize_content_programmatic(w,size(px(plan.width),px(plan.height)));
                self.content_height = None;
            }
        }
        let padding = t.gap * 1.5;
        let visible_image = self.image.clone().or_else(|| self.held_image.as_ref().map(|held| held.picture.clone()));
        let has_visual = visible_image.is_some() || self.media.is_some();
        let body_text = if office_showing || workbook_content {
            String::new()
        } else if self.mode == PaneMode::Information && !self.aggregate {
            information_text(&self.file, self.information.as_ref())
        } else {
            crate::directory_read_status::preview_text(&self.text)
        };
        let body_label = preview_label(
            &body_text,
            (has_visual || self.loading) && self.mode == PaneMode::Preview,
        );
        if self.animation_reduce_motion!=t.reduce_motion {self.animation_reduce_motion=t.reduce_motion;if t.reduce_motion {self.animation_playback.playing=false;self.animation_task=None;}}
        let image_metadata = self.mode == PaneMode::Preview && visible_image.is_some()
            && self.media.is_none() && self.pdf_page_size.is_none();
        let (image_capsule_items, image_footer, animation_transport) = if image_metadata && self.image.is_some() {
            let (items, footer, transport) = self.image_controls(&t, &frame, cx);
            (Some(items), footer, transport)
        } else { (None, None, None) };
        let page_hint = self.page_hint();
        let unsupported=self.unsupported_document();
        let binary_reading=self.fallback_hex().is_some();
        use fm_application::preview_model::markdown::Mode as DocumentMode;
        let document_mode = if is_json && !json_available { DocumentMode::Source } else { self.document_mode(cx) };
        let json_tree = self.mode == PaneMode::Preview && json_available && document_mode == DocumentMode::Rendered;
        let wrap = self.wrap_text(cx);
        let markdown_controls = self.mode == PaneMode::Preview && shown_document.is_some() && !is_json && !is_code && !unsupported;
        let source_fallback = shown_document.as_ref().is_some_and(|document| document.source_only());
        let markdown_reading = markdown_controls && !source_fallback
            && document_mode == fm_application::preview_model::markdown::Mode::Rendered;
        let office_find = self.office_find && self.office_text_searchable(cx);
        let text_reading = office_find || !json_tree && !office_showing && !workbook_content
            && self.mode==PaneMode::Preview && !self.loading && self.available && !self.aggregate
            && (!unsupported||binary_reading) && !self.failed_preview() && self.image.is_none() && self.media.is_none() && self.catalog.is_none()
            && (binary_reading || text_reader::supported(&self.file.path) && (self.document.is_none()
                || is_code || source_fallback || document_mode==fm_application::preview_model::markdown::Mode::Source));
        let rendered_find = markdown_reading && !office_showing && !crate::office_native::eligible(&self.file.path);
        let reader_zoomable = text_reading || markdown_reading || json_tree || workbook_content
            || self.mode == PaneMode::Preview && self.available && self.catalog.is_some();
        let mut reader_theme = t.clone();
        let reader_scale = f32::from(self.reader_zoom) / 100.;
        reader_theme.font_size *= reader_scale;
        reader_theme.details_font_size *= reader_scale;
        let reader = if rendered_find { self.markdown_navigation.rendered_reader.clone() } else { self.markdown_navigation.reader.clone() };
        let width = f32::from(w.viewport_size().width);
        let markdown_width = self.office_navigation.body_width(self.pdf_viewport.map_or(width, |v| v.width),slide_reading);
        let preview_metrics = common_header::metrics(&t);
        let tr = fm_settings::localization::tr;
        let can_switch_format = width >= 470. && self.mode == PaneMode::Preview
            && (json_available || markdown_controls && !is_epub(&self.file.path) && !crate::office_native::eligible(&self.file.path));
        let document_toolbar_plan = markdown_view::layout::toolbar(
            text_reader::find_model::toolbar_budget((markdown_width - t.gap * 2.5).max(0.), t.gap, true),
            preview_metrics.mode_font, t.gap);
        let switches = [tr(if is_json {"preview.json.tree"} else {"渲染"}), tr("源码")];
        let format_width = can_switch_format.then(|| {
            let labels = switches.map(|label| common_header::label_width(label, document_toolbar_plan.font, &t, w));
            header_layout::document_choice_width(labels[0].max(labels[1]), t.gap)
        });
        self.document_choice_width = format_width.unwrap_or(document_toolbar_plan.item);
        self.document_choice_font = document_toolbar_plan.font;
        let folder_footer = self.folder_footer(&t, &frame, cx);
        let archive_footer = self.archive_status();
        let content_height = self.content_height.unwrap_or_else(||
            (f32::from(w.viewport_size().height) - common_header::title_height(&t)).max(metrics.control_height));
        let (type_icon, metadata) = common_header::file_details(&self.file, self.information.as_ref(), self.aggregate);
        let is_dir_identity = !self.aggregate && self.information.as_ref().is_some_and(|info| info.file == self.file && info.is_dir);
        let display_name = if self.aggregate { tr("多选预览").to_owned() } else { name.clone() };
        let title_hint = if self.aggregate { display_name.clone() }
            else { format!("{}\n{metadata}", self.file.path.display()) };
        let title = semantic::element(common_header::identity(&t, display_name.clone(), "", type_icon, is_dir_identity, title_hint.clone()),
            98, 1, fm_platform_windows::accessibility::Role::Label, display_name, None, None, &frame)
            .description(Some(title_hint));
        let pdf_ready = self.mode == PaneMode::Preview && self.pdf_page_size.is_some();
        let menu_bounds = self.pdf_menu_bounds.clone();
        let more = div().relative().flex_none().child(self.button(111, tr("更多选项"), 25, &frame, cx))
            .child(canvas(move |bounds, _, _| { menu_bounds.set(Some(bounds)); }, |_, _, _, _| {})
                .absolute().left_0().top_0().size_full()).into_any_element();
        let pdf_toggle = (pdf_ready && self.pdf_reader.mode() != fm_application::preview_model::pdf_reader::Mode::Overview)
            .then(|| self.pdf_navigation_button(&t, &frame, cx));
        let zoom = self.header_zoom_pill(&t, w, &frame, pdf_ready, image_metadata, reader_zoomable, width, cx);
        let mut actions = Vec::new();
        actions.extend(self.gallery_return_button(&t, cx));
        if self.mode == PaneMode::Preview
            && self.catalog.is_some()
            && crate::archive_extract::is_zip(&self.file.path)
        {
            let zip_path = self.file.path.clone();
            let btn_hover = crate::ui_style::blend(t.accent, t.panel, 0.14);
            let btn_border = crate::ui_style::blend(t.accent, t.border, 0.45);
            let btn_label = self
                .archive_extract_note
                .clone()
                .unwrap_or_else(|| "解压到同名文件夹".to_owned());
            actions.push(
                div()
                    .id("preview-archive-extract-zip")
                    .h(px(26.))
                    .px(px(10.))
                    .rounded(px(999.))
                    .border_1()
                    .border_color(rgb(btn_border))
                    .bg(rgba((t.accent << 8) | 0x18))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px((t.font_size - 1.5).max(11.5)))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(t.accent))
                    .hover(move |s| s.bg(rgb(btn_hover)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let target = zip_path.clone();
                        this.archive_extract_note = Some(fm_settings::localization::tr("正在解压…").to_owned());
                        cx.notify();
                        let task = cx.background_executor().spawn(async move {
                            crate::archive_extract::extract_zip(
                                &target,
                                crate::archive_extract::ExtractMode::IntoSubfolder,
                                &Cancel::default(),
                            )
                        });
                        cx.spawn(async move |this, cx| {
                            let res = task.await;
                            let _ = this.update(cx, |this, cx| {
                                this.archive_extract_note = Some(match res {
                                    Ok(sum) => fm_settings::localization::format("已解压 {} 个文件 ✓", &[("0", (sum.files_extracted).to_string())]),
                                    Err(err) => fm_settings::localization::format("解压失败：{err}", &[("err", err.to_string())]),
                                });
                                cx.notify();
                            });
                        })
                        .detach();
                    }))
                    .child(crate::ui_style::glyph(crate::ui_catalog::Glyph::Folder, 12., t.accent))
                    .child(btn_label)
                    .into_any_element(),
            );
        }
        actions.extend(pdf_toggle);
        actions.extend(zoom);
        if !actions.is_empty() {
            actions.push(common_header::action_divider(&t));
        }
        if !image_metadata && (self.gallery.as_ref().and_then(gallery::Gallery::position).is_some()
            || self.navigation.as_ref().is_some_and(|nav| nav.display_total() > 1 && nav.index_for(&self.file).is_some())) {
            actions.push(self.button(77, tr("上一个文件"), 5, &frame, cx).into_any_element());
            actions.push(self.button(78, tr("下一个文件"), 6, &frame, cx).into_any_element());
        }
        actions.push(more);
        actions.push(common_header::action_divider(&t));
        actions.extend([
            self.button(70,tr(if self.pinned {"preview.window.unpin"}else{"preview.window.topmost"}),0,&frame,cx).into_any_element(),
            self.button(158,tr(if w.is_maximized() {"还原窗口"} else {"最大化窗口"}),32,&frame,cx).into_any_element(),
            self.button(72,tr("关闭预览"),2,&frame,cx).into_any_element(),
        ]);
        let format_selector = can_switch_format.then(|| {
            let pill_radius = preview_metrics.mode_height * 0.5;
            let choices = crate::ui_style::ChoiceGroup::new(("preview-document-mode", self.session.id),
                Some(if document_mode == fm_application::preview_model::markdown::Mode::Rendered { 95 } else { 96 }), &t)
                .transparent_segments(pill_radius);
            common_header::segmented_track(&t)
                .child(choices.finish(div().flex().items_center()
                    .child(choices.item(95, self.button(95, switches[0], 17, &frame, cx)))
                    .child(choices.item(96, self.button(96, switches[1], 18, &frame, cx)))))
                .into_any_element()
        });
        let header = common_header::header(&t, common_header::Contents {
            title: title.into_any_element(), format: format_selector, actions,
        });
        let default_open_notice = self.default_open_error.as_ref().map(|error| {
            let label = fm_settings::localization::format("preview.default_open.failed", &[("error", error.clone())]);
            let hint = label.clone();
            let theme = t.clone();
            let message = semantic::element(
                div().id("preview-default-open-error").min_w_0().truncate().text_color(rgb(t.danger))
                    .child(label.clone()).tooltip(move |_, cx| {
                        cx.new(|_| crate::ui_style::Hint { text: hint.clone(), theme: theme.clone() }).into()
                    }),
                136, 1, fm_platform_windows::accessibility::Role::Label, label, None, None, &frame,
            ).into_any_element();
            common_header::type_toolbar(&t, Some(message), None)
        });
        let workbook_footer = (!office_showing && !self.office_find).then(|| self.workbook_footer(&t, &frame, cx)).flatten();
        let slide_actions = slide_reading.then(|| {
            let owner=cx.weak_entity();
            let document=std::sync::Arc::downgrade(self.document.as_ref().unwrap());
            let action:office_navigation::Select=std::rc::Rc::new(move|node,_,cx|{
                let _=owner.update(cx,|s,cx|{
                    if s.office_pages.belongs_to(&document){s.office_section_command(node,cx);}
                });
            });
            let route:office_navigation::Route=std::rc::Rc::new(|_|semantic::Route::Preview);
            (action,route)
        });
        let office_toolbar=slide_actions.as_ref().map(|(action,route)|
            self.office_navigation.toolbar(&self.office_pages,true,&t,&frame,action,route));
        let page_toolbar = (self.mode == PaneMode::Preview && self.pages.is_some() && !pdf_ready).then(||
            div().flex().items_center().justify_center().flex_shrink_0().gap(px(t.gap))
                .child(self.button(74, tr("上一页"), 3, &frame, cx))
                .child(div().text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(page_hint))
                .child(self.button(75, tr("下一页"), 4, &frame, cx)));
        let measure = cx.entity().downgrade();
        let measured_viewport = self.pdf_viewport;
        let measured_scale = w.scale_factor();
        let content_scroll = if self.mode == PaneMode::Preview && self.pdf_page_size.is_some() { self.pdf_scroll.clone() }
            else { self.markdown_navigation.scroll(document_mode).clone() };
        let pdf_image = if self.mode == PaneMode::Preview { self.image.clone().zip(self.pdf_painting) } else { None };
        let pdf_loading_label = if self.pdf_page_size.is_some() {
            if let Some((_, page)) = &self.displayed {
                fm_settings::localization::format("preview.pdf.loading_page_with_previous", &[
                    ("page", self.page.saturating_add(1).to_string()), ("displayed", page.saturating_add(1).to_string())])
            } else {
                fm_settings::localization::format("preview.pdf.loading_page", &[("page", self.page.saturating_add(1).to_string())])
            }
        } else { fm_settings::localization::tr("正在读取预览…").to_owned() };
        let database_view = self.mode == PaneMode::Preview && self.database.is_some();
        let archive_view = self.mode == PaneMode::Preview && self.available
            && self.catalog.as_ref().is_some_and(|catalog| catalog.archive);
        let content = div()
            .id("preview-card-scroll")
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .overflow_scroll()
            .when(image_metadata || markdown_reading || text_reading || json_tree || media_preview || database_view || workbook_content,|d|d.overflow_hidden())
            .when(media_preview, |d| d.flex().flex_col())
            .when(!image_metadata && !markdown_reading && !text_reading && !json_tree && !media_preview && !workbook_content && !archive_view,|d|d.track_scroll(&content_scroll))
            .when(archive_view, |d| d.overflow_hidden())
            .when(self.catalog.is_some() && self.mode == PaneMode::Preview, |d| d.bg(rgb(t.canvas)))
            .when(!text_reading && !workbook_content,|d|d.on_mouse_down(MouseButton::Left, cx.listener(|s, _, w, _| w.focus(&s.focus))))
            .on_mouse_down(MouseButton::Right, cx.listener(|s, e: &MouseDownEvent, w, cx| {
                s.open_preview_menu_at(Some(e.position), w, cx);
                cx.stop_propagation();
            }))
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let height = f32::from(bounds.size.height);
                        let width = f32::from(bounds.size.width);
                        if office_showing || height <= 0. || width <= 0.
                            || measured_viewport.is_some_and(|old| (old.height - height).abs() <= 0.5
                                && (old.width - width).abs() <= 0.5 && (old.scale - measured_scale).abs() < 0.001)
                        {
                            return;
                        }
                        let measure = measure.clone();
                        cx.defer(move |cx| {
                            let _ = measure.update(cx, |s, cx| {
                                if s.pdf_viewport.is_none_or(|old| (old.height - height).abs() > 0.5
                                    || (old.width - width).abs() > 0.5 || (old.scale - measured_scale).abs() >= 0.001) {
                                    s.content_height = Some(height);
                                    s.pdf_viewport = Some(pdf::Viewport::new(width, height, measured_scale));
                                    if s.mode == PaneMode::Preview {
                                        s.update_pdf_geometry(true);
                                        s.schedule_pdf_resolution(cx);
                                        s.schedule_image_resolution(cx);
                                        s.prefetch_adjacent_images(cx);
                                    }
                                    cx.notify();
                                }
                            });
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(t.gap * 0.5))
                    .min_w_0()
                    .when(image_metadata || markdown_reading || text_reading || json_tree || database_view || workbook_content || archive_view,|d|d.h_full().min_h_0())
                    .when(media_preview, |d| d.flex_1().min_h_0())
                    .when_some(
                        if self.mode == PaneMode::Preview {
                            self.media.clone()
                        } else {
                            None
                        },
                        |d, media| {
                            let version=self.information.as_ref().filter(|info|info.file==self.file)
                                .and_then(|info|info.size.map(|size|(size,info.modified_ms)))
                                .or_else(||audio_source_binding::selected_version(&self.file,self.data_selection.as_ref()));
                            media.update(cx,|media,cx|media.observe_source_version(version,cx));
                            d.child(crate::media_controls::MediaView::element_in_preview(
                                &media,
                                &frame,
                                Some(content_height),
                                cx,
                            ))
                        },
                    )
                    .when_some(
                        if image_metadata { visible_image } else { None },
                        |d, image| {
                            let width=self.pdf_viewport.map_or(f32::from(w.viewport_size().width)-padding*2.,|v|v.width);
                            let height=(content_height-t.gap*0.5).max(0.);
                            d.child(self.image_picture(image,width,height,&frame,cx))
                        },
                    )
                    .when_some(pdf_image, |d, (image, painting)| {
                        d.child(semantic::element(div().relative().w(px(painting.content_size.width)).h(px(painting.content_size.height)).flex_shrink_0()
                            .child(img(image).absolute().left(px(painting.offset.x)).top(px(painting.offset.y))
                                .w(px(painting.page_size.width)).h(px(painting.page_size.height)).object_fit(ObjectFit::Contain)),
                            73, 1, fm_platform_windows::accessibility::Role::Image,
                            fm_settings::localization::format("preview.pdf.rendered_page", &[
                                ("page", self.displayed.as_ref().map_or(1, |(_, page)| page.saturating_add(1)).to_string()),
                                ("pages", self.pdf.pages().to_string()), ("edge", self.pdf_decoded.map_or(0, |(_,_,edge)| edge).to_string())]),
                            None, None, &frame))
                    })
                    .when(
                        !office_showing && (self.mode == PaneMode::Information
                            || !image_metadata && self.media.is_none() && self.pdf_page_size.is_none()),
                        |d| {
                            d.child(semantic::element(
                                if self.mode == PaneMode::Preview && self.database.is_some() {
                                    self.database_body(width, &t, &frame, cx)
                                } else if workbook_content {
                                    self.worksheet.render(&reader_theme, width, self.worksheet_focus.clone())
                                } else if self.aggregate && self.gallery.is_some() {
                                    self.gallery_grid(&t, &frame, cx)
                                } else if self.mode == PaneMode::Information && !self.aggregate {
                                    self.information_body(&t,cx)
                                } else if let Some(catalog) = self.catalog.as_ref().filter(|_|self.available) {
                                    if catalog.archive {
                                        self.archive_tree.render(catalog, self.content_revision as u64, width, &reader_theme, cx)
                                    } else {
                                    let tr=fm_settings::localization::tr;
                                    let rows=catalog.entries.iter().map(|entry|catalog_body::CatalogRow{
                                        name:entry.name.clone(),is_dir:entry.is_dir,size:entry.size,
                                        type_label:match entry.kind.as_str(){"Directory"=>tr("\u{6587}\u{4ef6}\u{5939}"),"Symbolic link"=>tr("preview.catalog.link"),"Unavailable"=>tr("preview.catalog.unavailable"),_=>tr("\u{6587}\u{4ef6}")}.into(),
                                    }).collect::<Vec<_>>();
                                    let detail=fm_settings::localization::format(if catalog.truncated {"preview.catalog.partial"}else{"preview.catalog.total"},
                                        &[("shown",rows.len().to_string()),("total",catalog.total.to_string())]);
                                    let mut footer=String::new();
                                    if catalog.issues>0 {footer.push_str(" · ");footer.push_str(&fm_settings::localization::format("preview.catalog.issues",&[("count",catalog.issues.to_string())]));}
                                    if let Some(issue)=catalog.diagnostics.first() {footer.push_str("\n");footer.push_str(issue);}
                                    catalog_body::render_directory(&name,&detail,&rows,&footer,&reader_theme)
                                    }
                                } else if self.mode == PaneMode::Preview && !self.loading && (unsupported || self.failed_preview()) {
                                    self.fallback_body(&body_text,&t,&frame,w,cx)
                                } else if json_tree {
                                    self.markdown_navigation.json.render(&reader_theme, &frame, 73, self.session.id, &self.file, cx)
                                } else if self.mode == PaneMode::Preview && shown_document.is_some() && !self.office_find {
                                    { let mut body_theme = reader_theme.clone(); body_theme.panel = t.raised; body_theme.radius=common_header::metrics(&t).code_radius;
                                        let body=markdown_view::render_with_options(shown_document.as_ref().unwrap(), document_mode, &body_theme, &markdown_images, &self.markdown_navigation,wrap,is_code,markdown_width,w,cx,&frame,73,self.session.id,&self.file);
                                        if let Some((action,route))=&slide_actions {
                                            let focus=self.office_navigation.focus.get_or_insert_with(||cx.focus_handle()).clone();
                                            div().size_full().min_h_0().min_w_0().child(self.office_navigation.with_body(
                                                &self.office_pages,width,true,body.into_any_element(),&t,&frame,action.clone(),route.clone(),focus))
                                        }else{body}
                                    }
                                } else if text_reading {
                                    text_reader::render(&body_text,&[],&reader_theme,wrap,&self.markdown_navigation.reader,w,cx,text_reader::Binding{session:self.session.id,file:self.file.clone(),frame:frame.clone(),parent:73})
                                } else {
                                    preview_text(
                                        &body_text,
                                        (has_visual || self.loading)
                                            && self.mode == PaneMode::Preview,
                                        &t,
                                    )
                                },
                                73,
                                1,
                                fm_platform_windows::accessibility::Role::Label,
                                body_label,
                                None,
                                None,
                                &frame,
                            ))
                        },
                    ),
            )
            .when(!office_showing && self.loading_hint && self.mode == PaneMode::Preview
                && (self.pdf_page_size.is_none() || self.displayed.as_ref().is_none_or(|(_, shown)| *shown != self.page)), |d| {
                d.child(semantic::element(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .px(px(t.gap))
                        .text_size(px(t.details_font_size))
                        .text_color(rgb(t.muted))
                        .bg(crate::ui_style::role_surface(
                            &t,
                            crate::ui_style::SurfaceRole::Floating,
                        ))
                        .child(pdf_loading_label.clone()),
                    79,
                    1,
                    fm_platform_windows::accessibility::Role::Label,
                    pdf_loading_label.clone(),
                    None,
                    None,
                    &frame,
                ))
            });
        // A single shared appearance for accepted non-media content. No animation
        // is attached to frame/position updates or the window closing path.
        let content = if self.mode == PaneMode::Preview && self.pdf_page_size.is_some() {
            self.pdf_surface(w, &t, &frame, f32::from(w.viewport_size().width), cx)
        } else { content.into_any_element() };
        let office_switch = office_switch_visible.then(|| self.office_view_control(&t, &frame, cx));
        if text_reading && std::mem::take(&mut self.office_find_focus) {
            let reader = self.markdown_navigation.reader.clone();
            w.defer(cx, move |window, cx| {
                use fm_platform_windows::accessibility::Action;
                text_reader::find_ui::native(&reader, text_reader::find_ui::Kind::Open, Action::Click, None, window, cx);
            });
        }
        let content = if let Some(anchor) = office_anchor {
            let viewport_inset = (crate::ui_style::CornerRadii::new(&t).surface * 0.3 + 2.).max(6.);
            div().flex().flex_col().flex_1().min_h_0().min_w_0().w_full()
                // Keep the child inside the resize tile and the preview outline.
                .when(!self.shows_office_content(), |d| d.p(px(viewport_inset)))
                .child(div().relative().flex().flex_col().flex_1().min_h_0().min_w_0()
                    .w_full().child(content).child(anchor)).into_any_element()
        } else { content };
        let error = self.pdf_input_error.as_ref().or(self.pdf_read_error.as_ref()).map(fm_settings::localization::render);
        let pdf_page_mismatch = self.displayed.as_ref().is_none_or(|(_, shown)| *shown != self.page);
        let notice = if let Some(error) = error { Some((112, error, true)) }
            else if self.mode == PaneMode::Preview && self.pdf_page_size.is_some()
                && self.loading_hint && pdf_page_mismatch
            {
                Some((79, pdf_loading_label.clone(), false))
            } else { None };
        let reader_rail=if text_reading && !wrap {
            let reader=self.markdown_navigation.reader.clone();let generation=reader.borrow().generation;let id=text_reader::NODE_BASE+generation;
            let owner=cx.entity().downgrade();let focus=self.focus.clone();
            Some(text_reader::rail(reader.clone(),id,semantic::Route::TextScroll{session:self.session.id,file:self.file.clone(),generation,state:reader},focus,&frame,&t,
                std::rc::Rc::new(move|cx|{let _=owner.update(cx,|_,cx|cx.notify());})))
        }else{None};
        let zoom_owner = cx.weak_entity();
        let scroll_scrubber = self.scrubber.clone();
        let zoom_wheel = reader_zoomable.then(|| {
            canvas(|bounds, _, _| bounds, move |_, bounds, w, _| {
                let owner = zoom_owner.clone();
                let scrubber = scroll_scrubber.clone();
                w.on_mouse_event(move |event: &ScrollWheelEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture || !bounds.contains(&event.position) { return; }
                    let mods = event.modifiers;
                    if !mods.control && !mods.platform && !mods.alt {
                        scrubber.pulse();
                    }
                    let delta = event.delta.pixel_delta(px(1.));
                    let Some(up) = zoom_wheel::direction([f32::from(delta.x), f32::from(delta.y)],
                        mods.control, mods.platform, mods.alt, mods.shift) else { return };
                    let _ = owner.update(cx, |view, cx| {
                        view.reader_zoom = view.reader_zoom.saturating_add_signed(if up { 10 } else { -10 }).clamp(70, 200);
                        view.zoom_pill.pulse_expand_app(cx);
                        cx.notify();
                    });
                    cx.stop_propagation();
                });
            }).absolute().inset_0()
        });
        let source_footer = (text_reading && !office_find && !binary_reading)
            .then(|| {
                let kind = text_reader::type_label(&self.file.path, false);
                let line_count = reader.borrow().line_count();
                let char_count = reader.borrow().char_count();
                let lines = fm_settings::localization::format("preview.code.lines", &[
                    ("lines", line_count.to_string()),
                ]);
                let left_text = if kind.is_empty() { lines } else { format!("{kind} · {lines}") };
                let right_text = if self.reader_zoom != 100 {
                    fm_settings::localization::format("{char_count} 字符 · {} · {}%", &[("char_count", char_count.to_string()), ("0", (if wrap { fm_settings::localization::tr("自动换行") } else { fm_settings::localization::tr("不换行") }).to_string()), ("1", (self.reader_zoom).to_string())])
                } else {
                    fm_settings::localization::format("{char_count} 字符 · {}", &[("char_count", char_count.to_string()), ("0", (if wrap { fm_settings::localization::tr("自动换行") } else { fm_settings::localization::tr("不换行") }).to_string())])
                };
                let status = semantic::element(
                    div().id("preview-text-status").flex_none().child(left_text.clone()),
                    133, 1, fm_platform_windows::accessibility::Role::Label, left_text, None, None, &frame);
                common_header::footer_bar(&t)
                    .child(status)
                    .child(div().flex_none().font_family("Consolas").child(right_text))
                    .into_any_element()
            });
        // Unified draggable right-edge vertical capsule & left-expanding search flyout
        // for Standalone Space Preview (PDF owns its own capsule inside pdf_surface;
        // Image, Archive, JSON, Text & Markdown all share the exact same unified design language).
        let _ = image_capsule_items;
        let mut capsule_flyout: Option<floating_capsule::SearchFlyoutProps> = None;
        let mut capsule_wheel: Option<std::rc::Rc<dyn Fn(f32, &mut Window, &mut App)>> = None;
        let vertical_capsule_items: Option<Vec<AnyElement>> = if image_metadata {
            self.image_gallery_position().map(|(pos, total)| {
                let prev_enabled = self.navigation_reason(false).is_none();
                let next_enabled = self.navigation_reason(true).is_none();
                let prev_owner = cx.weak_entity();
                let next_owner = cx.weak_entity();
                let wheel_owner = cx.weak_entity();
                capsule_wheel = Some(std::rc::Rc::new(move |dy, _, cx| {
                    let _ = wheel_owner.update(cx, |s, cx| {
                        let forward = dy < 0.;
                        if s.navigation_reason(forward).is_none() {
                            s.navigate_file(forward, cx);
                        }
                    });
                }));
                let readout = floating_capsule::vertical_counter_readout(
                    &t,
                    div()
                        .font_family("Consolas")
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(relative(1.0))
                        .text_color(rgb(t.text))
                        .child(pos.to_string())
                        .into_any_element(),
                    pos,
                    total,
                );
                vec![
                    floating_capsule::vector_button(
                        "preview-image-capsule-prev",
                        floating_capsule::CapsuleIcon::Up,
                        fm_settings::localization::tr("上一张图片"),
                        prev_enabled,
                        false,
                        true,
                        &t,
                        move |_, cx| {
                            let _ = prev_owner.update(cx, |s, cx| s.navigate_file(false, cx));
                        },
                    ).into_any_element(),
                    readout,
                    floating_capsule::vector_button(
                        "preview-image-capsule-next",
                        floating_capsule::CapsuleIcon::Down,
                        fm_settings::localization::tr("下一张图片"),
                        next_enabled,
                        false,
                        true,
                        &t,
                        move |_, cx| {
                            let _ = next_owner.update(cx, |s, cx| s.navigate_file(true, cx));
                        },
                    ).into_any_element(),
                ]
            })
        } else if archive_view {
            capsule_flyout = self.tree_search_flyout(w, &t, true, cx);
            let search_owner = cx.weak_entity();
            let mut items = vec![
                floating_capsule::vector_button(
                    "preview-archive-capsule-find",
                    floating_capsule::CapsuleIcon::Search,
                    fm_settings::localization::tr("搜索压缩包条目 · Ctrl+F"),
                    true,
                    self.tree_search_open,
                    true,
                    &t,
                    move |window, cx| {
                        let _ = search_owner.update(cx, |s, cx| s.toggle_tree_search(window, cx));
                    },
                ).into_any_element(),
            ];
            if self.archive_tree.has_expandable() {
                let expand_one = self.archive_tree.state_handle();
                let expand_all = self.archive_tree.state_handle();
                let collapse_one = self.archive_tree.state_handle();
                let collapse_all = self.archive_tree.state_handle();
                items.push(floating_capsule::vertical_divider(&t).into_any_element());
                items.push(
                    floating_capsule::press_button(
                        "preview-archive-expand",
                        floating_capsule::CapsuleIcon::ExpandAll,
                        fm_settings::localization::tr("单击展开一层 · 长按展开全部"),
                        true,
                        false,
                        true,
                        &t,
                        self.scrubber.hold(false),
                        move |window, _| catalog_body::ArchiveTree::expand_one_level_handle(&expand_one, window),
                        move |window, _| catalog_body::ArchiveTree::expand_all_handle(&expand_all, window),
                    ).into_any_element(),
                );
                items.push(
                    floating_capsule::press_button(
                        "preview-archive-collapse",
                        floating_capsule::CapsuleIcon::CollapseAll,
                        fm_settings::localization::tr("单击收起一层 · 长按收起全部"),
                        true,
                        false,
                        true,
                        &t,
                        self.scrubber.hold(true),
                        move |window, _| catalog_body::ArchiveTree::collapse_one_level_handle(&collapse_one, window),
                        move |window, _| catalog_body::ArchiveTree::collapse_all_handle(&collapse_all, window),
                    ).into_any_element(),
                );
            }
            let top_tree = self.archive_tree.state_handle();
            items.push(floating_capsule::vertical_divider(&t).into_any_element());
            items.push(
                floating_capsule::vector_button(
                    "preview-archive-scroll-top",
                    floating_capsule::CapsuleIcon::ScrollTop,
                    fm_settings::localization::tr("回到顶部"),
                    true,
                    false,
                    true,
                    &t,
                    move |window, _| catalog_body::ArchiveTree::scroll_to_top_handle(&top_tree, window),
                ).into_any_element(),
            );
            Some(items)
        } else if json_tree {
            capsule_flyout = self.tree_search_flyout(w, &t, false, cx);
            let search_owner = cx.weak_entity();
            let mut items = vec![
                floating_capsule::vector_button(
                    "preview-json-capsule-find",
                    floating_capsule::CapsuleIcon::Search,
                    fm_settings::localization::tr("搜索 JSON 键或值 · Ctrl+F"),
                    true,
                    self.tree_search_open,
                    true,
                    &t,
                    move |window, cx| {
                        let _ = search_owner.update(cx, |s, cx| s.toggle_tree_search(window, cx));
                    },
                ).into_any_element(),
            ];
            if self.markdown_navigation.json.has_collapsible() {
                let expand_one = self.markdown_navigation.json.clone();
                let expand_all = self.markdown_navigation.json.clone();
                let collapse_one = self.markdown_navigation.json.clone();
                let collapse_all = self.markdown_navigation.json.clone();
                items.push(floating_capsule::vertical_divider(&t).into_any_element());
                items.push(
                    floating_capsule::press_button(
                        "preview-json-expand",
                        floating_capsule::CapsuleIcon::ExpandAll,
                        fm_settings::localization::tr("单击展开一层 · 长按展开全部"),
                        true,
                        false,
                        true,
                        &t,
                        self.scrubber.hold(false),
                        move |window, _| expand_one.expand_one_level(window),
                        move |window, _| expand_all.expand_all(window),
                    ).into_any_element(),
                );
                items.push(
                    floating_capsule::press_button(
                        "preview-json-collapse",
                        floating_capsule::CapsuleIcon::CollapseAll,
                        fm_settings::localization::tr("单击收起一层 · 长按收起全部"),
                        true,
                        false,
                        true,
                        &t,
                        self.scrubber.hold(true),
                        move |window, _| collapse_one.collapse_one_level(window),
                        move |window, _| collapse_all.collapse_all(window),
                    ).into_any_element(),
                );
            }
            let top_json = self.markdown_navigation.json.clone();
            items.push(floating_capsule::vertical_divider(&t).into_any_element());
            items.push(
                floating_capsule::vector_button(
                    "preview-json-scroll-top",
                    floating_capsule::CapsuleIcon::ScrollTop,
                    fm_settings::localization::tr("回到顶部"),
                    true,
                    false,
                    true,
                    &t,
                    move |window, _| top_json.scroll_to_top(window),
                ).into_any_element(),
            );
            Some(items)
        } else if text_reading && !office_find && !binary_reading {
            capsule_flyout = self.reader_search_flyout(&reader, w, &t, cx);
            let find_reader = reader.clone();
            let find_owner = cx.weak_entity();
            let wrap_owner = cx.weak_entity();
            let (scroll_ratio, scrollable) = reader.borrow().scroll_ratio();
            let step_reader = reader.clone();
            let edge_reader = reader.clone();
            let scrub_reader = reader.clone();
            let mut items = vec![
                floating_capsule::vector_button(
                    "preview-text-capsule-find",
                    floating_capsule::CapsuleIcon::Search,
                    fm_settings::localization::tr("查找文本 · Ctrl+F"),
                    true,
                    reader.borrow().find_is_open(),
                    true,
                    &t,
                    move |window, cx| {
                        let _ = find_owner.update(cx, |s, _| {
                            s.search_flyout_epoch = s.search_flyout_epoch.wrapping_add(1);
                        });
                        text_reader::find_ui::toggle(&find_reader, window, cx);
                    },
                ).into_any_element(),
                floating_capsule::vector_button(
                    "preview-text-capsule-wrap",
                    floating_capsule::CapsuleIcon::WordWrap,
                    if wrap { fm_settings::localization::tr("自动换行：已开启") } else { fm_settings::localization::tr("自动换行：已关闭") },
                    self.page_disabled_reason(28).is_none(),
                    wrap,
                    true,
                    &t,
                    move |window, cx| {
                        let _ = wrap_owner.update(cx, |s, cx| s.activate_button(28, window, cx));
                    },
                ).into_any_element(),
                floating_capsule::vertical_divider(&t).into_any_element(),
            ];
            items.extend(floating_capsule::vertical_scrubber_items(
                "preview-text-scrubber",
                &self.scrubber,
                &t,
                scroll_ratio,
                scrollable,
                std::rc::Rc::new(move |dir, window, _| {
                    step_reader.borrow().scroll_step(dir);
                    window.refresh();
                }),
                std::rc::Rc::new(move |bottom, window, _| {
                    if bottom { edge_reader.borrow().scroll_to_bottom(); }
                    else { edge_reader.borrow().scroll_to_top(); }
                    window.refresh();
                }),
                std::rc::Rc::new(move |r, window, _| {
                    scrub_reader.borrow().set_scroll_ratio(r);
                    window.refresh();
                }),
            ));
            Some(items)
        } else if markdown_reading && !office_showing {
            capsule_flyout = self.reader_search_flyout(&reader, w, &t, cx);
            let md_scroll = self.markdown_navigation.reading_scroll(document_mode);
            let max_y = f32::from(md_scroll.max_offset().height).max(0.);
            let scrollable = max_y > 1.;
            let scroll_ratio = if scrollable {
                (-f32::from(md_scroll.offset().y) / max_y).clamp(0., 1.)
            } else { 0. };
            let find_reader = reader.clone();
            let find_owner = cx.weak_entity();
            let step_scroll = md_scroll.clone();
            let edge_scroll = md_scroll.clone();
            let scrub_scroll = md_scroll.clone();
            let mut items = vec![
                floating_capsule::vector_button(
                    "preview-md-capsule-find",
                    floating_capsule::CapsuleIcon::Search,
                    fm_settings::localization::tr("查找文档内容 · Ctrl+F"),
                    true,
                    reader.borrow().find_is_open(),
                    true,
                    &t,
                    move |window, cx| {
                        let _ = find_owner.update(cx, |s, _| {
                            s.search_flyout_epoch = s.search_flyout_epoch.wrapping_add(1);
                        });
                        text_reader::find_ui::toggle(&find_reader, window, cx);
                    },
                ).into_any_element(),
                floating_capsule::vertical_divider(&t).into_any_element(),
            ];
            items.extend(floating_capsule::vertical_scrubber_items(
                "preview-md-scrubber",
                &self.scrubber,
                &t,
                scroll_ratio,
                scrollable,
                std::rc::Rc::new(move |dir, window, _| {
                    let vp = f32::from(step_scroll.bounds().size.height).max(160.);
                    step_scroll.step(px(dir * vp * 0.35));
                    window.refresh();
                }),
                std::rc::Rc::new(move |bottom, window, _| {
                    let max = f32::from(edge_scroll.max_offset().height).max(0.);
                    edge_scroll.set_offset(point(px(0.), px(if bottom { -max } else { 0. })));
                    window.refresh();
                }),
                std::rc::Rc::new(move |r, window, _| {
                    let max = f32::from(scrub_scroll.max_offset().height).max(0.);
                    scrub_scroll.set_offset(point(px(0.), px(-(max * r.clamp(0., 1.)))));
                    window.refresh();
                }),
            ));
            Some(items)
        } else {
            None
        };
        let vertical_overlay = vertical_capsule_items.map(|items| {
            floating_capsule::vertical_overlay_with_flyout(
                &self.capsule_drag,
                ("preview-capsule-entry", self.content_revision),
                &t,
                items,
                capsule_flyout,
                capsule_wheel,
            )
        });
        let content = div().relative().flex_1().min_w_0().min_h_0().w_full().flex().flex_col()
            .children(office_notice.map(|text| crate::office_native::notice(&t, text, office_switch)))
            .child(content).children(reader_rail).children(zoom_wheel)
            .when_some(notice, |d, (id, message, error)| {
                let hint = message.clone(); let hint_theme = t.clone();
                let ink = if error { t.danger } else { markdown_view::colors::readable(t.muted, t.raised, 4.5) };
                d.child(semantic::element(
                    common_header::status_card(&t).id(("preview-pdf-notice", id))
                        .absolute().top(px(10.)).right(px(18.)).max_w(px(280.))
                        .py(px(4.)).px(px(10.)).gap(px(6.))
                        .text_size(px((t.details_font_size - 0.5).max(11.5)))
                        .text_color(rgb(ink))
                        .child(crate::ui_style::glyph(crate::ui_catalog::Glyph::Info, 13., ink))
                        .child(div().min_w_0().truncate().child(message.clone()))
                        .tooltip(move |_, cx| cx.new(|_| crate::ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into()),
                    id, 1, fm_platform_windows::accessibility::Role::Label, message, None, None, &frame))
            });
        let content = if !self.loading
            && !office_showing && !workbook_content
            && self.animate_next
            && self.media.is_none()
        {
            crate::ui_style::appear(("preview-ready", self.content_revision), content, &t)
        } else {
            content.into_any_element()
        };
        let content = div().relative().flex().flex_col().flex_1().min_h_0().min_w_0().overflow_hidden()
            .child(content)
            .when_some(vertical_overlay, |d, overlay| {
                d.child(overlay.observer).child(overlay.capsule).children(overlay.flyout)
            });
        let frame_radius = self.window_frame.sync(w, self.hwnd, crate::ui_style::CornerRadii::new(&t).surface, self.pinned);
        let frame_border = rgb(t.border);
        semantic::element(
            div()
                .relative()
                .size_full()
                .min_w_0()
                .min_h_0()

                .rounded(px(frame_radius))
                .overflow_hidden()
                .flex()
                .flex_col()
                .gap(px(0.))
                .bg(rgb(crate::ui_style::ink(&t, crate::ui_style::SurfaceRole::Floating)))
                .text_color(rgb(t.text))
                .font(crate::ui_style::font(&t))
                .text_size(px(t.font_size))
                .line_height(relative(1.35))
                .track_focus(&self.focus)
                .capture_key_down(cx.listener(move |s,e:&KeyDownEvent,w,cx|{
                    let mods = e.keystroke.modifiers;
                    if !e.is_held && s.pdf_page_size.is_some()
                        && crate::shortcuts::matching(crate::shortcuts::Command::FullScreen, &e.keystroke, cx) {
                        s.activate_button(31, w, cx);
                        cx.stop_propagation();
                        return;
                    }
                    if s.pdf_find_shortcut(&e.keystroke,w,cx) { cx.stop_propagation(); return; }
                    if (archive_view || json_tree) && !e.is_held {
                        if (mods.control || mods.platform) && !mods.alt && e.keystroke.key == "f" {
                            if !s.tree_search_open { s.toggle_tree_search(w, cx); }
                            else { w.focus(&s.tree_search_query.read(cx).focus); }
                            cx.stop_propagation();
                            return;
                        }
                        if s.tree_search_open && !mods.modified() && e.keystroke.key == "escape" {
                            s.toggle_tree_search(w, cx);
                            cx.stop_propagation();
                            return;
                        }
                        if s.tree_search_open && !mods.control && !mods.platform && !mods.alt && e.keystroke.key == "f3" {
                            let forward = !mods.shift;
                            if archive_view { s.archive_tree.step_search(forward, w); }
                            else { s.markdown_navigation.json.step_search(forward, w); }
                            cx.notify();
                            cx.stop_propagation();
                            return;
                        }
                    }
                    if !e.is_held && !mods.modified() && e.keystroke.key == "escape" && w.is_fullscreen() {
                        s.toggle_pdf_fullscreen(w, cx);
                        cx.stop_propagation();
                        return;
                    }
                    if reader_zoomable && (mods.control || mods.platform) && !mods.alt {
                        let zoom = match e.keystroke.key.as_str() {
                            "=" | "+" => Some(s.reader_zoom.saturating_add(10).min(200)),
                            "-" => Some(s.reader_zoom.saturating_sub(10).max(70)),
                            "0" => Some(100),
                            _ => None,
                        };
                        if let Some(zoom) = zoom {
                            s.reader_zoom = zoom;
                            s.zoom_pill.pulse_expand_app(cx);
                            cx.notify();
                            cx.stop_propagation();
                            return;
                        }
                    }
                    if mods.alt && !mods.control && !mods.shift && !mods.platform
                        && matches!(e.keystroke.key.as_str(), "left" | "right") {
                        s.navigate_file(e.keystroke.key == "right", cx);
                        cx.stop_propagation();
                        return;
                    }
                    if e.keystroke.key == "escape" && !e.is_held && !mods.modified() && s.gallery.is_some() {
                        if s.aggregate { s.close(w, cx); } else { s.return_to_gallery(w, cx); }
                        cx.stop_propagation();
                        return;
                    }
                    if s.sheet_key(&e.keystroke,w,cx) {cx.stop_propagation();return;}
                    if slide_reading && (s.focus.is_focused(w)
                        || s.office_navigation.focus.as_ref().is_some_and(|f|f.is_focused(w))
                        || s.markdown_navigation.rendered_reader.borrow().body_is_focused(w))
                        && let Some(node)=office_navigation::Navigation::key(&e.keystroke,&s.office_pages) {
                        s.office_section_command(node,cx);
                        cx.stop_propagation();
                        return;
                    }
                    if s.office_text_searchable(cx) && !e.is_held && e.keystroke.key == "f"
                        && (e.keystroke.modifiers.control || e.keystroke.modifiers.platform)
                        && !e.keystroke.modifiers.alt {
                        s.open_office_find(cx);
                        cx.stop_propagation();
                        return;
                    }
                }))
                .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                    if s.pdf_menu.is_some() { return; }
                    if s.pdf_page_input.read(cx).focus.is_focused(w)
                        || s.pdf_zoom_input.read(cx).focus.is_focused(w)
                        || s.reader_zoom_input.read(cx).focus.is_focused(w)
                        || s.search_hit_input.read(cx).focus.is_focused(w)
                        || s.tree_search_query.read(cx).focus.is_focused(w)
                        || s.pdf_query.read(cx).focus.is_focused(w) { return; }
                    let pdf_focused = s.pdf_page_size.is_some() && s.available && s.mode == PaneMode::Preview
                        && !s.pdf_text.text_enabled() && (s.focus.is_focused(w) || s.pdf_text_focus.is_focused(w));
                    if pdf_focused {
                        if w.is_fullscreen() && e.keystroke.key == "space" && !e.keystroke.modifiers.modified() {
                            if let Some(action) = s.pdf_reader.reading_key(pdf_navigation::ReadingKey::Screen(1.)) { s.pdf_action(action, cx); }
                            else { cx.notify(); }
                            cx.stop_propagation();
                            return;
                        }
                        if let Some(key) = pdf_navigation::ReadingKey::from_key(&e.keystroke, s.pdf.pages()) {
                            if let Some(action) = s.pdf_reader.reading_key(key) { s.pdf_action(action, cx); }
                            else { cx.notify(); }
                            cx.stop_propagation();
                            return;
                        }
                    }
                    if text_reading || rendered_find {
                        let reader = if rendered_find { &s.markdown_navigation.rendered_reader } else { &s.markdown_navigation.reader };
                        if text_reader::find_ui::host_key(reader, e, w, cx) { return; }
                    }
                    let playback_focused = s.focus.is_focused(w) || s.image_animated && s.image_focus[4].is_focused(w);
                    if playback_focused && !e.keystroke.modifiers.modified() && s.playback_key(e, cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if crate::shortcuts::matching(crate::shortcuts::Command::QuickPreview, &e.keystroke, cx)
                        && (s.focus.is_focused(w) || pdf_focused) {
                        if !e.is_held { s.close(w, cx); }
                        cx.stop_propagation();
                        return;
                    }
                    if crate::shortcuts::matching(crate::shortcuts::Command::Refresh, &e.keystroke, cx) {
                        if !e.is_held { s.refresh(cx); }
                        cx.stop_propagation();
                        return;
                    }
                    match e.keystroke.key.as_str() {
                        "escape" => {
                            let reader = if rendered_find { &s.markdown_navigation.rendered_reader } else { &s.markdown_navigation.reader };
                             let controls_focused = s.focus.is_focused(w) || pdf_focused
                                || (rendered_find || text_reading) && reader.borrow().body_is_focused(w)
                                || s.button_focus.iter().chain(s.fallback_focus.iter()).any(|focus| focus.is_focused(w))
                                || s.image_focus.iter().any(|focus| focus.is_focused(w))
                                || s.archive_tree.is_focused(w) || s.markdown_navigation.json.is_focused(w)
                                || s.office_view_focus.is_focused(w) || s.worksheet_focus.is_focused(w)
                                || s.office_navigation.focus.as_ref().is_some_and(|f|f.is_focused(w))
                                || s.workbook_tabs.focus.values().chain(s.workbook_tabs.arrows.values())
                                    .any(|focus| focus.is_focused(w))
                                || s.database.as_ref().is_some_and(|db| db.focus.iter().any(|focus| focus.is_focused(w)))
                                || s.media.as_ref().is_some_and(|media| (0..10).any(|index| media.read(cx).focus(index).is_focused(w)));
                            if controls_focused && !e.is_held && !e.keystroke.modifiers.modified() {
                                s.close(w, cx);
                            }
                        }
                        "pageup" | "pagedown" if s.focus.is_focused(w) && !e.keystroke.modifiers.modified() => {
                            s.turn_page(e.keystroke.key == "pagedown", cx);
                        }
                        "left" | "right" if !e.keystroke.modifiers.modified() && s.focus.is_focused(w)
                            && !text_reading && !rendered_find
                            && s.pdf_page_size.is_none() && s.catalog.is_none() && s.database.is_none() =>
                        {
                            s.navigate_file(e.keystroke.key == "right", cx);
                        }
                        "up" | "down" if image_metadata && !e.keystroke.modifiers.modified() && s.focus.is_focused(w) => {
                            s.navigate_file(e.keystroke.key == "down", cx);
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .when(!w.is_fullscreen() || self.pdf_page_size.is_none(), |d| d.child(header))
                .children(default_open_notice)
                .children(office_toolbar)
                .children(page_toolbar)
                .child(content)
                .children(animation_transport.map(|transport| div().w_full().flex_none()
                    .px(px(body_style::inset(&t))).pb(px(t.gap * 0.7)).child(transport)))
                .children(image_footer)
                .children(source_footer)
                .children(workbook_footer)
                .when_some(folder_footer,|d,footer|d.child(footer))
                .when_some(archive_footer, |d, (status,accessible)| {
                    let hint=accessible.clone();let theme=t.clone();
                    d.child(semantic::element(catalog_body::status_bar(&status, &t).id("preview-archive-status")
                        .tooltip(move|_,cx|cx.new(|_|crate::ui_style::Hint{text:hint.clone(),theme:theme.clone()}).into()),
                        134, 1, fm_platform_windows::accessibility::Role::Label, accessible, None, None, &frame))
                })
                .when_some(self.pdf_menu.clone(), |d, menu| d.child(menu))
                .when(!w.is_fullscreen(), |d| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(frame_radius))
                            .border_1()
                            .border_color(frame_border),
                    )
                }),
            1,
            0,
            fm_platform_windows::accessibility::Role::Window,
            fm_settings::localization::format("FilesMate 预览 · {name}", &[("name", format!("{}", name))]),
            None,
            Some(self.focus.clone()),
            &frame,
        )
        .root(self.bridge.clone())
    }
}
impl Drop for PreviewWindow {
    fn drop(&mut self) {
        self.release_following();
        self.image_pan.borrow_mut().cancel_drag();
        self.capsule_drag.cancel_drag();
        self.cancel_preview();
        self.session.cancel(Lane::Directory);
        let _ = fm_platform_windows::window_observer::pin_preview(self.hwnd, false);
    }
}
pub fn open(
    file: LocatedFile,
    selection: Entity<Selection>,
    theme: Entity<ThemeSnapshot>,
    ops: Entity<OperationHub>,
    cx: &mut App,
) -> Option<WindowHandle<PreviewWindow>> {
    open_on_display(file, selection, theme, ops, None, None, cx)
}
pub(crate) fn is_epub(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("epub"))
}

fn reading_window(path: &std::path::Path) -> Option<size_memory::ReaderWindow> {
    let extension = path.extension()?;
    if extension.eq_ignore_ascii_case("pdf") {
        Some(size_memory::ReaderWindow::Pdf)
    } else if fm_preview::thumbnails::is_image(path) {
        Some(size_memory::ReaderWindow::Image)
    } else if fm_preview::is_archive(path) {
        Some(size_memory::ReaderWindow::Archive)
    } else if text_reader::supported(path) || is_epub(path) || crate::office_native::eligible(path) {
        Some(size_memory::ReaderWindow::Document)
    } else {
        None
    }
}

fn preview_dimensions(extent: Size<Pixels>) -> size_memory::Size {
    size_memory::Size { width: f32::from(extent.width), height: f32::from(extent.height) }
}

fn initial_preview_size(
    remembered: Option<size_memory::Record>,
    audio: bool,
    reading: Option<size_memory::Size>,
    theme: &ThemeSnapshot,
    zoom: f32,
) -> size_memory::Size {
    if let Some(record) = remembered {
        record.size
    } else if audio {
        let extent = crate::media_controls::audio_default_size(theme).map(|axis| axis * zoom);
        size_memory::Size { width: f32::from(extent.width).max(360.), height: f32::from(extent.height).max(180.) }
    } else {
        reading.unwrap_or(size_memory::Size { width: 600., height: 500. })
    }
}

pub fn open_on_display(
    file: LocatedFile,
    selection: Entity<Selection>,
    theme: Entity<ThemeSnapshot>,
    ops: Entity<OperationHub>,
    display: Option<DisplayId>,
    following: Option<FollowingSelection>,
    cx: &mut App,
) -> Option<WindowHandle<PreviewWindow>> {
    let display = display_target::current(cx, display);
    let preferences = crate::shared_preferences::entity(cx);
    let selection_state = selection.read(cx);
    let single = selection_state.count <= 1;
    let directory = selection_state.information.as_ref().is_some_and(|info| info.file == file && info.is_dir);
    let initial_audio = single && !directory && crate::media_controls::is_audio_file(&file.path);
    let remembered = single.then(|| preferences.update(cx, |settings, cx| settings.preview_window_size(&file, directory, cx))).flatten();
    let reading_size = (single && !directory).then(|| reading_window(&file.path)).flatten().map(|reader| {
        let extent = display.and_then(|id| cx.displays().into_iter().find(|display| display.id() == id))
            .map(|display| preview_dimensions(display.bounds().size));
        reader.initial_size(extent)
    });
    let prefs = &preferences.read(cx).prefs;
    let initial = initial_preview_size(remembered, initial_audio, reading_size, theme.read(cx), f32::from(prefs.ui_scale_percent) / 100.);
    let preferred = (remembered.is_some() || initial_audio || reading_size.is_some()).then_some(initial);
    let initial_size = size(px(initial.width), px(initial.height));
    let result = cx
        .open_window(
            WindowOptions {
                #[cfg(windows)]
                clip_composition_corners: true,
                display_id: display,
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    display,
                    initial_size,
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some(fm_settings::localization::tr("FilesMate · 预览").into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                show: false,
                focus: false,
                is_minimizable: false,
                window_min_size: Some(size(px(360.), px(180.))),
                ..Default::default()
            },
            move |w, cx| {
                crate::ui_scale::observe(w, cx);
                cx.new(|cx| PreviewWindow::new(file, selection, theme, ops, remembered, following, cx))
            },
        )
        .ok()?;
    result
        .update(cx, |s, w, cx| {
            cx.observe_window_activation(w, PreviewWindow::activation_changed).detach();
            if let Ok(h) = raw_window_handle::HasWindowHandle::window_handle(w) {
                if let raw_window_handle::RawWindowHandle::Win32(h) = h.as_raw() {
                    s.hwnd = h.hwnd.get();
                    let radius = crate::ui_style::CornerRadii::new(s.theme.read(cx)).surface;
                    s.window_frame.sync(w, s.hwnd, radius, s.pinned);
                    let wake=s.events.wake_handle();
                    match size_native::attach(s.hwnd,s.session.id,s.user_size_record,Arc::new(move||wake.notify())){
                        Ok(observer)=>s.size_observer=Some(observer),
                        Err(error)=>record(serde_json::json!({"event":"preview_size_observer_unavailable","hwnd":s.hwnd,"error":error.to_string()})),
                    }
                    // Explicit task-local opt-in only; no global environment change.
                    if crate::TRACE.get().is_some()
                        && fm_contracts::diagnostic_env("FM_PREVIEW_VISIBILITY_TRACE").as_deref()
                            == Some(std::ffi::OsStr::new("1"))
                    {
                        let wake = s.events.wake_handle();
                        match native_visibility_trace::attach(s.hwnd, Arc::new(move || wake.notify())) {
                            Ok(observer) => {
                                s.native_visibility_trace = Some(observer);
                                record(serde_json::json!({"event":"preview_native_visibility_attached","hwnd":s.hwnd}));
                            }
                            Err(error) => record(serde_json::json!({"event":"preview_native_visibility_attach_failed","hwnd":s.hwnd,"error":error.to_string()})),
                        }
                    }
                    let mut bridge = fm_platform_windows::accessibility::Bridge::new(s.hwnd);
                    s.events.attach_accessibility(&mut bridge);
                    s.bridge = Some(std::rc::Rc::new(std::cell::RefCell::new(bridge)));
                }
            }
            match display_target::place_and_show_new_window(s.hwnd, display, preferred) {
                Ok(placement) => record(serde_json::json!({"event":"preview_work_area_placement","hwnd":s.hwnd,
                    "before":placement.before.array(),"work":placement.work.array(),"requested":placement.requested.array(),
                    "actual":placement.actual.array(),"contained":placement.contained})),
                Err(error) => {
                    record(serde_json::json!({"event":"preview_work_area_placement","hwnd":s.hwnd,"error":error.to_string()}));
                    fm_platform_windows::show_without_activation(s.hwnd);
                }
            }
            w.activate_window();
            w.focus(&s.focus);
        })
        .ok()?;
    Some(result)
}

fn preview_menu_node(node:u64) -> bool {
    (320000..=320100).contains(&node) ||
        (crate::external_tools::FIRST..crate::external_tools::END).contains(&node)
}
#[std::prelude::v1::test]
fn external_tools_accessibility_routes_the_whole_dynamic_menu_only() {
    assert!(preview_menu_node(320033));
    assert!(preview_menu_node(crate::external_tools::FIRST));
    assert!(preview_menu_node(crate::external_tools::END - 1));
    assert!(!preview_menu_node(crate::external_tools::END));
}
