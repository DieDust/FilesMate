//! Native, read-only Markdown presentation shared by the card and Inspector.
//! Only bounded worker-produced BGRA buffers become images. Links open on an explicit
//! click; rendering never constructs an HTML interpreter or a path/URI image loader.
use fm_application::preview_model::markdown::{BlockKind, CodeToken, Document, LinkTarget, Mode, Span, SpanKind, TableAlignment};
use fm_contracts::ThemeSnapshot;
use fm_settings::markdown_preview_preferences::{MarkdownPreviewPreferences, Mode as DisplayMode};
use gpui::{prelude::*, *};
use std::{cell::{Cell, OnceCell}, collections::BTreeMap, ops::Range, rc::Rc, sync::Arc};
use super::text_reader::markdown239_landmarks::LIMIT as READING_LANDMARK_LIMIT;
#[path = "markdown_layout.rs"] pub(crate) mod layout;
#[path = "markdown_theme.rs"] pub(crate) mod colors;
#[path = "markdown_outline.rs"] pub(crate) mod outline;
#[path = "markdown_outline_state.rs"] pub(crate) mod outline_state;
#[path = "markdown_outline_ui.rs"] mod outline_ui;
#[path = "markdown_outline_a11y.rs"] pub(crate) mod outline_a11y;
#[path = "markdown_find.rs"] mod find;
#[path = "markdown_virtual.rs"] mod virtual_document;
use virtual_document::Rows;
pub(crate) use virtual_document::Scroll as ReadingScroll;

pub(crate) fn display_preferences(path: &std::path::Path, cx: &App) -> Option<MarkdownPreviewPreferences> {
    if !super::text_reader::is_markdown(path) { return None; }
    cx.try_global::<crate::shared_preferences::Shared>()
        .map(|settings| settings.0.read(cx).prefs.markdown_preview)
}

pub(crate) fn preferred_mode(path: &std::path::Path, cx: &App) -> Option<Mode> {
    display_preferences(path, cx).map(|preferences| match preferences.mode {
        DisplayMode::Rendered => Mode::Rendered,
        DisplayMode::Source => Mode::Source,
    })
}

pub(crate) fn change_display_preferences(
    path: &std::path::Path, cx: &mut App, change: impl FnOnce(&mut MarkdownPreviewPreferences),
) -> bool {
    if !super::text_reader::is_markdown(path) { return false; }
    let Some(settings) = cx.try_global::<crate::shared_preferences::Shared>().map(|settings| settings.0.clone()) else {
        return false;
    };
    settings.update(cx, |settings, cx| settings.change(|prefs| change(&mut prefs.markdown_preview), cx));
    true
}

pub(crate) fn save_mode(path: &std::path::Path, mode: Mode, cx: &mut App) -> bool {
    change_display_preferences(path, cx, |prefs| {
        prefs.mode = match mode {
            Mode::Rendered => DisplayMode::Rendered,
            Mode::Source => DisplayMode::Source,
        };
    })
}

#[derive(Default)]
pub(crate) struct Navigation {
    document: std::sync::Weak<Document>,
    last_mode:std::cell::Cell<Option<Mode>>,
    forward_block:std::cell::Cell<Option<usize>>,
    rendered_block: Rc<Cell<Option<usize>>>,
    rendered: ScrollHandle,
    source: ScrollHandle,
    pub(crate) reader: super::text_reader::Shared,
    pub(crate) rendered_reader: super::text_reader::Shared,
    find_projection: OnceCell<Rc<find::Projection>>,
    blocks: BlockNavigation,
    pub(crate) outline: outline_ui::Controller,
    pub(crate) json: super::json_reader::Reader,
}
impl Navigation {
    pub(crate) fn sync(&mut self, document: Option<&Arc<Document>>) {
        if document.is_some_and(|next| self.document.upgrade().is_some_and(|current| Arc::ptr_eq(&current, next))) { return; }
        if document.is_none() && self.document.upgrade().is_none() && self.blocks.anchors.is_empty()
            && self.blocks.rows.is_none()
            && self.outline.empty() && !self.outline.complete() { return; }
        self.document = document.map_or_else(std::sync::Weak::new, Arc::downgrade);
        self.json.clear();
        self.last_mode.set(None);self.forward_block.set(None);self.rendered_block.set(None);
        self.outline.replace(document.map_or_else(outline::Outline::default, |document| outline::Outline::from_document(document)));
        self.reader.borrow_mut().reset();
        self.rendered_reader.borrow_mut().reset();
        self.find_projection.take();
        self.blocks = BlockNavigation { rendered: self.rendered.clone(), ..Default::default() };
        self.rendered.set_offset(point(px(0.), px(0.))); self.source.set_offset(point(px(0.), px(0.)));
        if let Some(document) = document {
            self.blocks.rows = Rows::new(document);
            if self.blocks.rows.is_some() { return; }
            let mut anchors = BTreeMap::new();
            for (index, block) in document.blocks.iter().enumerate() {
                if index < READING_LANDMARK_LIMIT || block.anchor.is_some() {
                    anchors.insert(index, ScrollAnchor::for_handle(self.rendered.clone()));
                }
            }
            self.blocks.anchors = Rc::new(anchors);
        }
    }
    pub(crate) fn stop_find(&self) {
        self.reader.borrow_mut().stop_find();
        self.rendered_reader.borrow_mut().stop_find();
    }
    fn mode_anchor(&self,document:&Document,mode:Mode,w:&mut Window,cx:&mut App)->Option<usize>{
        let previous=self.last_mode.replace(Some(mode));
        if previous==Some(Mode::Rendered)&&mode==Mode::Source{
            let block=self.blocks.rows.as_ref().map(Rows::top_block)
                .or_else(|| self.rendered_block.get()).or_else(|| self.outline.active_block239());
            self.forward_block.set(block);
            return block.and_then(|block|document.blocks.get(block)).map(|b|b.range.start);
        }
        if previous==Some(Mode::Source)&&mode==Mode::Rendered{
            let reader = self.reader.borrow();
            if let Some(rows) = &self.blocks.rows {
                if let Some(byte) = reader.top_source_byte(&document.source) {
                    let block = document.blocks.partition_point(|block| block.range.start <= byte).saturating_sub(1);
                    rows.jump(block);
                }
            } else {
                let block=reader.markdown_heading239(document.source.as_ref(),self.forward_block.get());
                if block.is_some()&&block!=self.forward_block.get(){if let Some(anchor)=block.and_then(|block|self.blocks.anchors.get(&block)){anchor.scroll_to(w,cx);}}
            }
        }
        None
    }
    fn reading_landmark(&self, row: Div, index: usize) -> Div {
        if index >= READING_LANDMARK_LIMIT { return row; }
        let active = self.rendered_block.clone();
        row.relative().child(canvas(move |bounds, w, _| {
            let mask = w.content_mask().bounds;
            if bounds.bottom() > mask.top() && bounds.top() < mask.bottom()
                && active.get().is_none_or(|current| index < current) {
                active.set(Some(index));
            }
        }, |_, _, _, _| {}).absolute().top_0().left_0().size_full())
    }
    pub(crate) fn scroll(&self, mode: Mode) -> &ScrollHandle { if mode == Mode::Rendered { &self.rendered } else { &self.source } }
    pub(crate) fn reading_scroll(&self, mode: Mode) -> ReadingScroll {
        if mode == Mode::Rendered { self.blocks.scroll() } else { ReadingScroll::Eager(self.source.clone()) }
    }
}

#[derive(Clone, Default)]
struct BlockNavigation {
    rows: Option<Rows>,
    rendered: ScrollHandle,
    anchors: Rc<BTreeMap<usize, ScrollAnchor>>,
    horizontal_scrolls: Rc<std::cell::RefCell<BTreeMap<usize, ScrollHandle>>>,
    table_grabs: Rc<std::cell::RefCell<BTreeMap<usize, Rc<Cell<Option<f32>>>>>>,
}
impl BlockNavigation {
    fn scroll(&self) -> ReadingScroll {
        self.rows.as_ref().map_or_else(|| ReadingScroll::Eager(self.rendered.clone()), |rows| ReadingScroll::Virtual(rows.clone()))
    }
    fn table_scroll(&self,start:usize)->(ScrollHandle,Rc<Cell<Option<f32>>>) {
        let scroll=self.horizontal_scroll(start);
        let grab=self.table_grabs.borrow_mut().entry(start).or_insert_with(||Rc::new(Cell::new(None))).clone();(scroll,grab)
    }
    fn horizontal_scroll(&self, index: usize) -> ScrollHandle {
        self.horizontal_scrolls.borrow_mut().entry(index).or_default().clone()
    }
}

/// Each preview host owns its textures; repainting the same Arc<Document> reuses
/// the same RenderImage IDs. Retirement explicitly drops the atlas textures.
#[derive(Default)]
pub(crate) struct ImageCache {
    document: std::sync::Weak<Document>,
    pub(crate) images: Vec<Arc<RenderImage>>,
}
impl ImageCache {
    pub(crate) fn clear(&mut self, cx: &mut App) {
        self.document = std::sync::Weak::new();
        let images = std::mem::take(&mut self.images);
        if images.is_empty() { return; }
        crate::record(serde_json::json!({"event":"markdown_images_retired","count":images.len()}));
        App::defer(cx, move |cx| { for image in images { cx.drop_image(image, None); } });
    }
    pub(crate) fn sync(&mut self, document: Option<&Arc<Document>>, cx: &mut App) {
        if document.is_some_and(|next| self.document.upgrade().is_some_and(|current| Arc::ptr_eq(&current, next))) { return; }
        self.clear(cx);
        let Some(document) = document else { return; };
        self.document = Arc::downgrade(document);
        self.images = document.images.iter().map(|image| super::render_image(fm_application::PreviewPixels {
            width: image.width, height: image.height, bgra: image.bgra.to_vec(),
        })).collect();
        if !self.images.is_empty() {
            crate::record(serde_json::json!({"event":"markdown_images_created","count":self.images.len(),
                "ids":self.images.iter().map(|image| image.id.0).collect::<Vec<_>>()}));
        }
    }
}

enum LinkAnchor {
    Measured(ScrollAnchor),
    Virtual(Rows, usize),
}
struct LinkBinding {
    range: Range<usize>, destination: Option<String>, anchor: Option<LinkAnchor>,
}
fn link_binding(document: &Document, span: &Span, range: Range<usize>, navigation: &BlockNavigation) -> Option<LinkBinding> {
    let SpanKind::Link { target, destination } = &span.kind else { return None; };
    let anchor = if *target == LinkTarget::Anchor {
        document.anchor_index(destination).and_then(|index| {
            if let Some(rows) = &navigation.rows { Some(LinkAnchor::Virtual(rows.clone(), index)) }
            else { navigation.anchors.get(&index).cloned().map(LinkAnchor::Measured) }
        })
    } else { None };
    (*target == LinkTarget::External || anchor.is_some()).then(|| LinkBinding {
        range, destination: (*target == LinkTarget::External).then(|| destination.to_string()), anchor,
    })
}
// Mouse activation and the isolated application verifier share this dispatcher.
// The URL opener is supplied at the effect boundary; the product uses App::open_url.
fn activate_link(links: &[LinkBinding], index: usize, window: &mut Window, cx: &mut App,
    open_url: impl FnOnce(&str, &mut App)) -> bool {
    let Some(link) = links.get(index) else { return false; };
    if let Some(anchor) = &link.anchor {
        match anchor {
            LinkAnchor::Measured(anchor) => anchor.scroll_to(window, cx),
            LinkAnchor::Virtual(rows, block) => { rows.jump(*block); window.refresh(); }
        }
        crate::record(serde_json::json!({"event":"markdown_anchor_requested"}));
    } else if let Some(destination) = &link.destination { open_url(destination, cx); }
    else { return false; }
    true
}

fn inline(document: &Document, spans: &[Span], id: usize, theme: &ThemeSnapshot, navigation: &BlockNavigation, weight: FontWeight,
    search: &mut find::Paint<'_>, unit: find::Unit, horizontal: Option<&ScrollHandle>) -> InteractiveText {
    let mut text = String::new();
    let mut runs = Vec::new();
    let mut links = Vec::new();
    for span in spans {
        if find::embedded_image(document, span).is_some() { continue; }
        let start = text.len(); text.push_str(&span.text); if start == text.len() { continue; }
        let mut font = if span.style.code { gpui::font("Consolas") } else { crate::ui_style::font(theme) };
        font.weight = if span.style.strong { FontWeight::BOLD } else { weight };
        if span.style.emphasis { font.style = FontStyle::Italic; }
        let code_bg = crate::ui_style::blend(theme.text, theme.panel, if colors::dark_surface(theme.panel) { 0.1 } else { 0.06 });
        let background = if span.style.code { code_bg } else { theme.panel };
        let mut color = colors::readable(theme.text, background, 4.5); let mut underline = None;
        if let SpanKind::Link { target, .. } = &span.kind {
            if let Some(link) = link_binding(document, span, start..text.len(), navigation) { links.push(link); }
            color = colors::readable(if *target == LinkTarget::Blocked { theme.muted } else { theme.accent }, background, 4.5);
            underline = Some(UnderlineStyle { thickness: px(1.), color: None, wavy: false });
        } else if matches!(span.kind, SpanKind::ImageAlt { .. }) { color = theme.muted; }
        runs.push(TextRun { len: text.len() - start, font, color: rgb(color).into(),
            background_color: span.style.code.then(|| rgb(code_bg).into()), underline,
            strikethrough: span.style.strike.then_some(StrikethroughStyle { thickness: px(1.), color: None }) });
    }
    let ranges = links.iter().map(|link| link.range.clone()).collect();
    let text = StyledText::new(text).with_runs(search.runs(unit, runs, theme));
    InteractiveText::new(("markdown-inline", id), search.track(unit, text, horizontal))
        .on_click(ranges, move |index, window, cx| {
            activate_link(&links, index, window, cx, |url, cx| cx.open_url(url));
        })
}

fn images(document: &Document, handles: &[Arc<RenderImage>], spans: &[Span], mut body: Div, theme: &ThemeSnapshot,
    search: &mut find::Paint<'_>, horizontal: Option<&ScrollHandle>) -> Div {
    for span in spans {
        let Some(index) = find::embedded_image(document, span) else { continue; };
        let image = &document.images[index];
        let Some(source) = handles.get(index).cloned() else { continue; };
        body = body.child(div().min_w_0().w_full().flex().flex_col().gap(px(theme.gap * 0.5))
            .child(img(source).w(px(image.width as f32)).max_w_full().h(px(image.height as f32))
                .object_fit(ObjectFit::Contain).rounded(px(theme.radius)).flex_shrink_0())
            .when(!span.text.is_empty(), |d| d.child(
                div().text_size(px((theme.details_font_size - 1.).max(11.))).text_color(rgb(theme.muted))
                    .child({
                        let unit = find::Unit::Caption(span.range.start);
                        let text = StyledText::new(span.text.to_string()).with_highlights(search.highlights(unit, theme));
                        search.track(unit, text, horizontal)
                    }))));
    }
    body
}

fn code_block(source: &str, language: &str, tokens: &[CodeToken], index: usize, theme: &ThemeSnapshot, wrap: bool,
    horizontal: &ScrollHandle, search: &mut find::Paint<'_>) -> Div {
    let source = source.trim_end_matches(['\r', '\n']).to_owned();
    let longest = source.lines().map(|line| line.chars().count()).max().unwrap_or(0).min(65_536);
    let size = theme.details_font_size;
    let language = language.to_owned();
    let palette = colors::surface(theme, theme.canvas); let theme = &palette;
    let dark = colors::dark_surface(theme.canvas);
    let text_len = source.len();
    let highlights = tokens.iter().filter(|token| token.range.end <= text_len).map(|token| (token.range.clone(), HighlightStyle {
        color: Some(rgb(colors::readable(if dark { token.dark } else { token.light }, theme.canvas, 4.5)).into()),
        font_weight: (if dark { token.dark_bold } else { token.bold }).then_some(FontWeight::BOLD),
        font_style: (if dark { token.dark_italic } else { token.italic }).then_some(FontStyle::Italic), ..Default::default()
    }));
    let unit = find::Unit::Block(index);
    let text = StyledText::new(source).with_highlights(combine_highlights(highlights, search.highlights(unit, theme)));
    let text = search.track(unit, text, Some(horizontal));
    let header_bg = crate::ui_style::blend(theme.sidebar, theme.canvas, 0.5);
    div().min_w_0().w_full().border_1().border_color(super::common_header::divider_color(theme))
        .rounded(px(crate::ui_style::CornerRadii::new(theme).control))
        .bg(rgb(theme.canvas)).text_color(rgb(theme.text)).overflow_hidden().flex().flex_col()
        .when(!language.is_empty(), |d| d.child(div().px(px(theme.gap * 1.5)).py(px(theme.gap * 0.45))
            .bg(rgb(header_bg))
            .border_b_1().border_color(super::common_header::divider_color(theme))
            .font_family("Consolas").font_weight(FontWeight::MEDIUM)
            .text_size(px((size - 1.5).max(11.)))
            .text_color(rgb(theme.muted)).child(language)))
        .child(div().id(("markdown-code", index)).min_w_0().w_full().overflow_x_scroll().track_scroll(horizontal)
            .child(div().min_w_full().when(!wrap,|d|d.w(px(longest as f32 * size * 0.64 + theme.gap * 3.))).when(wrap,|d|d.w_full())
                .font_family("Consolas").text_size(px(size)).font_weight(FontWeight::NORMAL)
                .line_height(px(size * 1.6)).when(!wrap,|d|d.whitespace_nowrap()).when(wrap,|d|d.whitespace_normal())
                .px(px(theme.gap * 1.5)).py(px(theme.gap))
                .child(div().min_w_0().child(text))))
}

fn table_scrollbar(start:usize,handle:ScrollHandle,grab:Rc<Cell<Option<f32>>>,theme:&ThemeSnapshot)->gpui::Stateful<Div>{
    let measured=Rc::new(Cell::new(Bounds::<Pixels>::default()));let paint_bounds=measured.clone();let press_bounds=measured.clone();
    let paint_handle=handle.clone();let press_handle=handle.clone();let paint_grab=grab.clone();let press_grab=grab.clone();let theme=theme.clone();
    div().id(("markdown-table-horizontal-rail",start)).w_full().min_w_0().h(px(12.)).flex_none().cursor_pointer()
        .child(canvas(move|bounds,_,_|paint_bounds.set(bounds),move|bounds,_,window,cx|{
            let max=f32::from(paint_handle.max_offset().width).max(0.);let width=f32::from(bounds.size.width);if max<=0.{return;}
            let geometry=crate::scrollbar::Geometry::new(width,width+max);let left=geometry.thumb_top(-f32::from(paint_handle.offset().x));
            let height=crate::scrollbar::thumb_width(bounds.contains(&window.mouse_position()),paint_grab.get().is_some());
            window.paint_quad(fill(bounds,rgb(theme.raised)));
            window.paint_quad(fill(Bounds::new(point(bounds.left()+px(left),bounds.top()+(bounds.size.height-px(height))/2.),size(px(geometry.thumb),px(height))),rgb(theme.muted)).corner_radii(px(height/2.)));
            let drag=paint_grab.clone();let scroll=paint_handle.clone();window.on_mouse_event(move|event:&MouseMoveEvent,phase,_,cx|{
                if phase!=DispatchPhase::Capture{return;}let Some(offset)=drag.get()else{return;};if event.pressed_button!=Some(MouseButton::Left){drag.set(None);return;}
                let maximum=f32::from(scroll.max_offset().width).max(0.);let geometry=crate::scrollbar::Geometry::new(width,width+maximum);
                let x=geometry.scroll_at(f32::from(event.position.x-bounds.left())-offset);scroll.set_offset(point(px(-x),scroll.offset().y));cx.refresh_windows();cx.stop_propagation();
            });
            let drag=paint_grab.clone();window.on_mouse_event(move|_:&MouseUpEvent,phase,_,_|{if phase==DispatchPhase::Capture{drag.set(None);}});
        }).size_full())
        .on_mouse_down(MouseButton::Left,move|event,window,cx|{
            let bounds=press_bounds.get();let max=f32::from(press_handle.max_offset().width).max(0.);if max<=0.{return;}
            let width=f32::from(bounds.size.width);let geometry=crate::scrollbar::Geometry::new(width,width+max);let position=f32::from(event.position.x-bounds.left());
            let left=geometry.thumb_top(-f32::from(press_handle.offset().x));let offset=if position>=left&&position<=left+geometry.thumb{position-left}else{geometry.thumb/2.};
            press_grab.set(Some(offset));let x=geometry.scroll_at(position-offset);press_handle.set_offset(point(px(-x),press_handle.offset().y));window.refresh();cx.refresh_windows();cx.stop_propagation();
        })
}
fn table(document: &Document, handles: &[Arc<RenderImage>], start: usize, end: usize, theme: &ThemeSnapshot, navigation: &BlockNavigation,
    search: &mut find::Paint<'_>) -> Div {
    let (horizontal,grab)=navigation.table_scroll(start);let horizontal_wheel=horizontal.clone();let vertical=navigation.rendered.clone();
    let reading_scroll = navigation.scroll();
    let probe_v=vertical.clone();let probe_h=horizontal.clone();
    let line = crate::ui_style::blend(theme.border, theme.panel, 0.60);
    let header_fill = crate::ui_style::blend(theme.accent, theme.panel, 0.11);
    let stripe = crate::ui_style::blend(theme.sidebar, theme.panel, 0.32);
    let inner_radius = px((crate::ui_style::CornerRadii::new(theme).control - 1.).max(0.));
    let mut rows = div().min_w_full().flex().flex_col();
    for (index, block) in document.blocks[start..end].iter().enumerate() {
        let BlockKind::TableRow { header, cells, alignments } = &block.kind else { continue; };
        let fill = if *header { header_fill }
            else if index % 2 == 0 { stripe } else { theme.panel };
        let mut inline_theme = colors::surface(theme, fill);
        inline_theme.panel = fill;
        let mut row = div().min_w_full().flex().bg(rgb(fill))
            .when(index == 0, |d| d.rounded_t(inner_radius))
            .when(start + index + 1 == end, |d| d.rounded_b(inner_radius))
            .when(*header, |d| d.font_weight(FontWeight::SEMIBOLD))
            .when(start + index + 1 < end, |d| d.border_b_1().border_color(rgb(line)));
        for (column, cell) in cells.iter().enumerate() {
            let mut body = div().w(px(156.)).min_w(px(100.)).flex_1().flex_shrink_0()
                .px(px(theme.gap * 1.25)).py(px(theme.gap * 0.7))
                .when(alignments.get(column) == Some(&TableAlignment::Center), |d| d.text_center())
                .when(alignments.get(column) == Some(&TableAlignment::Right), |d| d.text_right())
                .child(inline(document, &cell.spans, cell.range.start, &inline_theme, navigation,
                    if *header { FontWeight::SEMIBOLD } else { FontWeight(theme.font_weight as f32) },
                    search, find::Unit::Cell(start + index, column), Some(&horizontal)));
            body = images(document, handles, &cell.spans, body, theme, search, Some(&horizontal));
            row = row.child(body);
        }
        rows = rows.child(row);
    }
    let columns = match &document.blocks[start].kind { BlockKind::TableRow { cells, .. } => cells.len(), _ => 1 };
    div().min_w_0().w_full().rounded(px(crate::ui_style::CornerRadii::new(theme).control))
        .border_1().border_color(rgb(line)).overflow_hidden()
        .child(div().id(("markdown-table", start)).min_w_0().w_full().overflow_hidden().track_scroll(&horizontal)
            .on_scroll_wheel(move|event,_,cx|{
                wheel_probe("callback_before",start,&vertical,&horizontal_wheel,Some(event));
                let mods=event.modifiers;if mods.control||mods.alt||mods.platform{return;}
                let delta=event.delta.pixel_delta(px(40.));
                match super::text_reader::policy::wheel_axis(f32::from(delta.x),f32::from(delta.y),mods.shift){
                    // Match the source reader: choose one dominant axis, including trackpad noise.
                    Some(super::text_reader::policy::WheelAxis::Vertical)=>{
                        reading_scroll.step(px(-f32::from(delta.y)));
                        wheel_probe("vertical_stop",start,&vertical,&horizontal_wheel,Some(event));cx.refresh_windows();cx.stop_propagation();
                    }
                    Some(super::text_reader::policy::WheelAxis::Horizontal) if mods.shift&&delta.x==px(0.)=>{
                        let x=(-f32::from(horizontal_wheel.offset().x)-f32::from(delta.y)).clamp(0.,f32::from(horizontal_wheel.max_offset().width).max(0.));
                        horizontal_wheel.set_offset(point(px(-x),horizontal_wheel.offset().y));wheel_probe("horizontal_stop",start,&vertical,&horizontal_wheel,Some(event));cx.refresh_windows();cx.stop_propagation();
                    }
                    Some(super::text_reader::policy::WheelAxis::Horizontal) if delta.x!=px(0.)=>{
                        let x=(-f32::from(horizontal_wheel.offset().x)-f32::from(delta.x)).clamp(0.,f32::from(horizontal_wheel.max_offset().width).max(0.));
                        horizontal_wheel.set_offset(point(px(-x),horizontal_wheel.offset().y));wheel_probe("horizontal_stop",start,&vertical,&horizontal_wheel,Some(event));cx.refresh_windows();cx.stop_propagation();
                    }
                    _=>{}
                }
            }).child(rows.min_w(px(columns as f32 * 100.)))
            .when(wheel_probe_enabled(),|d|d.child(canvas(|bounds,_,_|bounds,move|_,bounds,w,_|{
                wheel_probe("paint",start,&probe_v,&probe_h,None);
                let v=probe_v.clone();let h=probe_h.clone();
                w.on_mouse_event(move|event:&ScrollWheelEvent,phase,_,_|{
                    if phase==DispatchPhase::Capture&&bounds.contains(&event.position){
                        wheel_probe("capture",start,&v,&h,Some(event));
                    }
                });
            }).absolute().size_full())))
        .child(table_scrollbar(start,horizontal,grab,theme))
}

/// The outer host retains its existing independently scrollable preview viewport.
pub(crate) fn render(document: &Document, mode: Mode, theme: &ThemeSnapshot, handles: &[Arc<RenderImage>], navigation: &Navigation, w: &mut Window, cx: &mut App, frame: &crate::semantic::Frame, parent: u64, session: u64, file: &fm_contracts::LocatedFile) -> Div {
    let width = f32::from(w.viewport_size().width);
    render_with_options(document,mode,theme,handles,navigation,true,false,width,w,cx,frame,parent,session,file)
}
pub(crate) fn render_with_options(document: &Document, mode: Mode, theme: &ThemeSnapshot, handles: &[Arc<RenderImage>], navigation: &Navigation, wrap: bool, standalone: bool, width: f32, w: &mut Window, cx: &mut App, frame: &crate::semantic::Frame, parent: u64, session: u64, file: &fm_contracts::LocatedFile) -> Div {
    let source_fallback = document.source_only();
    let source_limited = document.source_truncated && super::text_reader::supported(&file.path)
        && !crate::office_native::eligible(&file.path);
    let source_anchor=if !standalone && !source_fallback {navigation.mode_anchor(document,mode,w,cx)}else{None};
    navigation.outline.set_rendered(mode == Mode::Rendered && !standalone && !source_fallback);
    let palette = colors::surface(theme, theme.panel); let theme = &palette;
    if mode == Mode::Source || standalone || source_fallback {
        navigation.rendered_reader.borrow_mut().deactivate();
        let (text,tokens)=if mode != Mode::Source && !source_fallback {
            match document.blocks.as_slice() { [block]=>match &block.kind {BlockKind::Code{text,tokens,..}=>(text.as_ref(),tokens.as_slice()),_=>(document.source.as_ref(),&[][..])},_=>(document.source.as_ref(),&[][..]) }
        }else{(document.source.as_ref(),&[][..])};
        let binding=super::text_reader::Binding{session,file:file.clone(),frame:frame.clone(),parent};
        let body = if mode == Mode::Source && !standalone && !source_fallback {
            let targets=document.blocks.iter().take(READING_LANDMARK_LIMIT)
                .enumerate().map(|(i,b)|(i,b.range.start)).collect::<Vec<_>>();
            let body=super::text_reader::render_markdown239(text,tokens,theme,wrap,&navigation.reader,w,cx,binding,&targets);
            if let Some(byte)=source_anchor{navigation.reader.borrow().scroll_to_byte239(text,byte,w,cx);}
            body
        } else {
            super::text_reader::render(text,tokens,theme,wrap,&navigation.reader,w,cx,binding)
        };
        let fallback = source_fallback && mode == Mode::Rendered;
        if !fallback && !source_limited { return body; }
        let message = fm_settings::localization::tr(if source_limited {
            "preview.text_limit"
        } else {
            "preview.text_source_fallback"
        }).trim();
        return div().size_full().min_h_0().min_w_0().flex().flex_col()
            .child(div().px(px(theme.gap)).py(px(theme.gap * 0.5)).flex_none()
                .text_size(px(theme.details_font_size)).text_color(rgb(theme.muted)).child(message))
            .child(div().flex_1().min_h_0().min_w_0().child(body));
    }
    navigation.reader.borrow_mut().deactivate();
    navigation.rendered_block.set(None);
    let binding = super::text_reader::Binding { session, file: file.clone(), frame: frame.clone(), parent };
    let projection = navigation.rendered_reader.borrow().find_is_open()
        .then(|| navigation.find_projection.get_or_init(|| Rc::new(find::Projection::new(document))));
    let (matches, focus) = super::text_reader::bind_rendered_find(
        &navigation.rendered_reader, binding, projection.map(|text| &text.source), theme, cx,
    );
    let page_inset = (width * 0.036).clamp(theme.gap * 1.6, theme.gap * 3.25);
    let decorate = native_decorator(frame, parent, session, file);
    let scroll = navigation.reading_scroll(Mode::Rendered);
    let path = &file.path;
    if let Some(rows) = &navigation.blocks.rows
        && let Some(document) = navigation.document.upgrade()
    {
        let layout = rows.clone();
        let render_theme = theme.clone();
        let handles = handles.to_vec();
        let blocks = navigation.blocks.clone();
        let projection = projection.cloned();
        if let Some(block) = projection.as_ref().and_then(|p| p.block_at(matches.jump?, &document)) {
            layout.jump(block);
        }
        let state = rows.list.clone();
        let find_scroll = scroll.clone();
        let item_count = state.item_count();
        let body = div().size_full().min_h_0().min_w_0().child(list(state, move |index, window, _| {
            let mut search = find::Paint { projection: projection.as_deref(), matches: matches.clone(), jump: None };
            let row = match layout.block_range(index) {
                Some(range) => paint_row(&document, &handles, range.start, range.end, &render_theme, &blocks, wrap, &mut search),
                None => limit_message(source_limited, &render_theme),
            };
            search.scroll_to_match_in(find_scroll.clone(), window);
            div().w_full().min_w_0().px(px(page_inset))
                .pt(px(if index == 0 { page_inset } else { render_theme.gap * 1.35 }))
                .when(index + 1 == item_count, |d| d.pb(px(page_inset + super::body_style::hud_clearance(&render_theme))))
                .font(crate::ui_style::font(&render_theme)).text_size(px(render_theme.details_font_size))
                .font_weight(FontWeight(render_theme.font_weight as f32))
                .line_height(px((render_theme.details_font_size * 1.68).max(20.)))
                .text_color(rgb(render_theme.text)).child(row).into_any_element()
        }).size_full());
        let surface = outline_ui::surface(body, &navigation.outline, &scroll, theme, width, path, cx, &decorate);
        return reading_body(surface, navigation, focus, scroll);
    }
    let mut search = find::Paint { projection: projection.map(Rc::as_ref), matches, jump: None };
    let measurement = outline_ui::Measurement::new(&navigation.outline, &navigation.rendered);
    let mut body = div().relative().flex_shrink_0().min_w_0().flex().flex_col().gap(px(theme.gap * 1.35))
        .whitespace_normal()
        .font(crate::ui_style::font(theme)).text_size(px(theme.details_font_size))
        .font_weight(FontWeight(theme.font_weight as f32))
        .line_height(px((theme.details_font_size * 1.68).max(20.)))
        .text_color(rgb(theme.text)).px(px(page_inset)).pt(px(page_inset))
        .pb(px(page_inset + super::body_style::hud_clearance(theme))).child(measurement.root());
    let mut index = 0;
    while index < document.blocks.len() {
        let end = virtual_document::table_end(document, index, usize::MAX);
        let mut row = paint_row(document, handles, index, end, theme, &navigation.blocks, wrap, &mut search);
        if matches!(document.blocks[index].kind, BlockKind::Heading(_)) {
            row = row.relative().child(measurement.heading(index));
        }
        body = body.child(navigation.reading_landmark(row, index).id(("markdown-block", index))
            .anchor_scroll(navigation.blocks.anchors.get(&index).cloned()));
        index = end;
    }
    if source_limited || document.render_truncated {
        body = body.child(limit_message(source_limited, theme));
    }
    search.scroll_to_match(&navigation.rendered, w, cx);
    let surface = outline_ui::surface(body, &navigation.outline, &scroll, theme, width, path, cx, &decorate);
    reading_body(surface, navigation, focus, scroll)
}

fn reading_body(body: Div, navigation: &Navigation, focus: FocusHandle, scroll: ReadingScroll) -> Div {
    let reader = navigation.rendered_reader.clone();
    div().size_full().min_h_0().min_w_0()
        .child(div().id("markdown-rendered-find-body").size_full().track_focus(&focus)
            .on_key_down(move |e, w, cx| {
                super::text_reader::find_ui::host_key(&reader, e, w, cx);
                if e.keystroke.modifiers.modified() { return; }
                match e.keystroke.key.as_str() {
                    "home" => scroll.set_offset(point(px(0.), px(0.))),
                    "end" => scroll.set_offset(point(px(0.), -scroll.max_offset().height)),
                    "pageup" => scroll.step(-scroll.bounds().size.height * 0.85),
                    "pagedown" => scroll.step(scroll.bounds().size.height * 0.85),
                    _ => return,
                }
                w.refresh();
                cx.stop_propagation();
            })
            .child(body))
}

fn paint_row(
    document: &Document, handles: &[Arc<RenderImage>], index: usize, end: usize,
    theme: &ThemeSnapshot, navigation: &BlockNavigation, wrap: bool, search: &mut find::Paint<'_>,
) -> Div {
    let block = &document.blocks[index];
    if matches!(block.kind, BlockKind::TableRow { .. }) {
        return div().min_w_0().child(table(document, handles, index, end, theme, navigation, search));
    }
    let unit = find::Unit::Block(index);
    let mut row = div().min_w_0().w_full().flex_shrink_0().whitespace_normal();
    row = match &block.kind {
        BlockKind::Heading(level) => {
            let scale = [1.9, 1.48, 1.25, 1.1, 1.04, 1.0][level.saturating_sub(1).min(5) as usize];
            let weight = if *level == 1 { FontWeight::BOLD } else { FontWeight::SEMIBOLD };
            row.text_size(px(theme.details_font_size * scale)).line_height(relative(1.25))
                .font_weight(weight).pt(px(if index == 0 { 0. } else if *level <= 2 { theme.gap * 1.25 } else { theme.gap * 0.5 }))
                .when(*level == 1 && index == 0, |d| d.pb(px(theme.gap)).border_b_1()
                    .border_color(rgb(crate::ui_style::blend(theme.border, theme.panel, 0.65))))
                .child(inline(document, &block.spans, block.range.start, theme, navigation, weight, search, unit, None))
        }
        BlockKind::Code { language, text, tokens } => code_block(text, language, tokens, index, theme, wrap,
            &navigation.horizontal_scroll(index), search),
        BlockKind::Rule => row.h(px(1.)).my(px(theme.gap * 1.1)).bg(super::common_header::divider_color(theme)),
        BlockKind::Quote { .. } => {
            let mut quote_theme = theme.clone(); quote_theme.text = theme.muted;
            row.text_color(rgb(theme.muted)).child(inline(document, &block.spans, block.range.start, &quote_theme,
                navigation, FontWeight(theme.font_weight as f32), search, unit, None))
        },
        BlockKind::ListItem { ordered, checked, depth } => {
            let marker = if let Some(checked) = checked {
                div().size(px(theme.details_font_size + 2.)).mt(px(3.)).flex_shrink_0().border_1()
                    .border_color(rgb(if *checked { theme.accent } else { theme.muted })).rounded(px(3.))
                    .when(*checked, |d| d.bg(rgb(theme.accent))).flex().items_center().justify_center()
                    .text_color(rgb(colors::readable(theme.on_accent, theme.accent, 4.5))).text_size(px(theme.details_font_size - 1.)).line_height(relative(1.))
                    .child(if *checked { "✓" } else { "" })
            } else {
                div().min_w(px(theme.details_font_size * 1.4)).text_right()
                    .child(ordered.map_or_else(|| "•".to_owned(), |number| format!("{number}.")))
            };
            row.pl(px(theme.gap * 2.5 * *depth as f32)).flex().items_start().gap(px(theme.gap))
                .child(marker).child(div().min_w_0().flex_1().child(inline(document, &block.spans, block.range.start,
                    theme, navigation, FontWeight(theme.font_weight as f32), search, unit, None)))
        }
        BlockKind::Paragraph => row.pl(px(theme.gap * 2.5 * block.indent as f32))
            .child(inline(document, &block.spans, block.range.start, theme,
                navigation, FontWeight(theme.font_weight as f32), search, unit, None)),
        BlockKind::TableRow { .. } => unreachable!(),
    };
    row = images(document, handles, &block.spans, row, theme, search, None);
    if block.quote_depth > 0 {
        let quote_wash = crate::ui_style::blend(theme.accent, theme.panel, if colors::dark_surface(theme.panel) { 0.09 } else { 0.05 });
        let r = crate::ui_style::CornerRadii::new(theme).row;
        row = div().min_w_0().w_full().flex_shrink_0().ml(px(theme.gap * block.quote_depth.saturating_sub(1) as f32))
            .bg(rgb(quote_wash)).rounded(px(r)).overflow_hidden()
            .flex()
            .child(div().py(px(6.)).pl(px(6.)).flex_none().flex()
                .child(div().w(px(3.)).h_full().rounded_full().bg(rgb(theme.accent))))
            .child(div().flex_1().min_w_0().pl(px(theme.gap * 1.2)).pr(px(theme.gap * 1.25)).py(px(theme.gap * 0.65)).child(row));
    }
    row
}

fn limit_message(source_limited: bool, theme: &ThemeSnapshot) -> Div {
    let key = if source_limited { "preview.text_limit" } else { "preview.markdown_render_limit" };
    div().min_w_0().w_full().flex_shrink_0().whitespace_normal()
        .text_color(rgb(theme.muted)).child(fm_settings::localization::tr(key).trim())
}

fn native_decorator(frame: &crate::semantic::Frame, parent: u64, session: u64, file: &fm_contracts::LocatedFile) -> outline_a11y::Decorate {
    let frame=frame.clone(); let file=file.clone();
    std::rc::Rc::new(move |inner:AnyElement,node:outline_a11y::Control,run:Option<outline_a11y::Run>,focus:Option<FocusHandle>| {
        let route=run.map(|run|crate::semantic::Route::Markdown{session,file:file.clone(),kind:node.kind,run});
        crate::semantic::element(inner,node.id,node.parent.unwrap_or(parent),node.role,node.name.clone(),route,focus,&frame)
            .fallback_parent(node.fallback).with_node(|native|node.configure(native)).into_any_element()
    })
}


// Diagnostic revision only: opt-in, bounded numeric scroll telemetry, no path or body.
fn wheel_probe_enabled()->bool{
 static ON:std::sync::OnceLock<bool>=std::sync::OnceLock::new();
 *ON.get_or_init(||fm_contracts::diagnostic_env("FM_PREVIEW_WHEEL_DIAGNOSTICS").is_some_and(|v|v=="1"))
}
fn wheel_probe(stage:&str,table:usize,vertical:&ScrollHandle,horizontal:&ScrollHandle,event:Option<&ScrollWheelEvent>){
 if !wheel_probe_enabled(){return;}
 static COUNT:std::sync::atomic::AtomicUsize=std::sync::atomic::AtomicUsize::new(0);
 if COUNT.fetch_add(1,std::sync::atomic::Ordering::Relaxed)>=512{return;}
 let v=vertical.offset();let h=horizontal.offset();let vm=vertical.max_offset();let hm=horizontal.max_offset();
 crate::record(serde_json::json!({"event":"preview_wheel_probe","stage":stage,"table":table,
 "vertical":[f32::from(v.x),f32::from(v.y)],"vertical_max":[f32::from(vm.width),f32::from(vm.height)],
 "horizontal":[f32::from(h.x),f32::from(h.y)],"horizontal_max":[f32::from(hm.width),f32::from(hm.height)],
 "input":event.map(|e|{let d=e.delta.pixel_delta(px(40.));serde_json::json!({
 "delta":[f32::from(d.x),f32::from(d.y)],"position":[f32::from(e.position.x),f32::from(e.position.y)],
 "shift":e.modifiers.shift,"control":e.modifiers.control,"alt":e.modifiers.alt,"platform":e.modifiers.platform})})}));
}
