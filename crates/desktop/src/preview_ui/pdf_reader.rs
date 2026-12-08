//! Native PDF reading surfaces and bounded ownership of actual decoded images.
//!
//! The host owns document/version identity, Runtime tickets and cancellation. It
//! maps one model cache ticket to at most one Runtime request, admits the Runtime
//! reply before calling `complete`, and calls `reset` before changing documents
//! or releasing the host. This module never starts work or polls for completion.
//!
//! `retain` receives the total CPU image bytes of this cache after planned LRU
//! eviction. The host adds its retained text/path bytes and replaces its shared
//! CardRetention reservation atomically. GPU textures and a renderer's temporary
//! references to the last frame are separate from these retained BGRA bytes.
use super::{body_style, markdown_view::colors};
use fm_application::preview_model::{pdf, pdf_reader as model};
use fm_contracts::ThemeSnapshot;
pub(crate)type OnZoom=Rc<dyn Fn(bool,&mut App)->bool>;
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc, sync::Arc};

pub(crate) const CACHE_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const CACHE_ENTRIES: usize = 32;

#[derive(Clone)]
pub(crate) struct CachedImage {
    pub image: Arc<RenderImage>,
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
}
impl CachedImage {
    pub fn actual_edge(&self) -> u32 {
        self.width.max(self.height)
    }
}

#[derive(Debug)]
pub(crate) struct Completion {
    pub accepted: bool,
    pub evicted: usize,
    pub invalid_pixels: bool,
    pub reason: Option<model::Reason>,
}

/// Cache values are real RenderImages, rather than model-only admission records.
/// A reset revokes model tickets even if a stale Runtime reply is delivered later.
pub(crate) struct Images {
    cache: model::Cache<CachedImage>,
}
impl Default for Images {
    fn default() -> Self {
        Self {
            cache: model::Cache::new(CACHE_ENTRIES, CACHE_BYTES),
        }
    }
}
impl Images {
    pub fn bytes(&self) -> usize {
        self.cache.bytes()
    }
    pub fn len(&self) -> usize {
        self.cache.len()
    }
    pub fn pending(&self) -> Option<model::Ticket> {
        self.cache.pending()
    }
    pub fn blocked_len(&self) -> usize {
        self.cache.blocked_len()
    }
    pub fn admission_paused(&self) -> bool {
        self.cache.admission_paused()
    }
    pub fn begin(&mut self, key: model::Key, estimated_bytes: usize) -> model::Begin {
        self.cache.begin(key, estimated_bytes)
    }
    pub fn begin_with_cache_limit(
        &mut self, key: model::Key, estimated_bytes: usize, max_cached_edge: u32,
    ) -> model::Begin {
        self.cache.begin_with_cache_limit(key, estimated_bytes, max_cached_edge)
    }
    /// Reuses an equal or sharper requested raster without confusing the actual
    /// decoded edge with the request edge (native raster sizes may round down).
    pub fn get(&mut self, key: &model::Key) -> Option<(model::Key, CachedImage)> {
        self.cache
            .get_covering(key)
            .map(|(key, image)| (key.clone(), image.clone()))
    }
    pub fn get_up_to(&mut self, key: &model::Key, max_edge: u32) -> Option<(model::Key, CachedImage)> {
        self.cache.get_covering_up_to(key, max_edge).map(|(key, image)| (*key, image.clone()))
    }
    pub fn best(&mut self, key: &model::Key) -> Option<(model::Key, CachedImage)> {
        self.cache.get_best(key).map(|(key, image)| (*key, image.clone()))
    }

    fn overlapping_region(&mut self, key: &model::Key) -> Option<(model::Key, CachedImage)> {
        self.cache.get_overlapping_region(key).map(|(key, image)| (*key, image.clone()))
    }

    pub fn retry_failures(&mut self) {
        self.cache.retry_failures();
    }

    pub fn cancel(&mut self, ticket: model::Ticket) -> bool {
        self.cache.cancel(ticket)
    }
    pub fn supersede(&mut self, ticket: model::Ticket) -> bool {
        self.cache.supersede(ticket)
    }
    pub fn fail(&mut self, ticket: model::Ticket, reason: model::Reason) -> bool {
        self.cache.fail(ticket, reason)
    }
    pub fn retry(&mut self, key: &model::Key) -> bool {
        self.cache.retry(key)
    }

    /// The only raw-pixel path. Capacity, including unused Vec capacity, is charged
    /// before the image becomes available to layout or paint.
    pub fn complete(
        &mut self,
        ticket: model::Ticket,
        pixels: fm_application::PreviewPixels,
        retain: impl FnOnce(usize) -> bool,
        cx: &mut App,
    ) -> Completion {
        if self.cache.pending() != Some(ticket) {
            return stale();
        }
        let cost = pixels.bgra.capacity();
        let Some(expected) = pixel_bytes(pixels.width, pixels.height) else {
            return self.invalid(ticket);
        };
        if pixels.bgra.len() != expected || cost > CACHE_BYTES {
            return self.invalid(ticket);
        }
        let width = pixels.width;
        let height = pixels.height;
        let Some(buffer) = image::RgbaImage::from_raw(width, height, pixels.bgra) else {
            return self.invalid(ticket);
        };
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        self.complete_image(ticket, image, width, height, cost, retain, cx)
    }

    /// Transfers ownership of an already constructed image, e.g. the admitted
    /// foreground page, without cloning its pixel buffer. The supplied cost must
    /// be the original BGRA Vec capacity. The caller must not keep an additional
    /// uncharged persistent image owner after its cache entry is evicted.
    #[allow(clippy::too_many_arguments)]
    pub fn complete_image(
        &mut self,
        ticket: model::Ticket,
        image: Arc<RenderImage>,
        width: u32,
        height: u32,
        cost: usize,
        retain: impl FnOnce(usize) -> bool,
        cx: &mut App,
    ) -> Completion {
        if self.cache.pending() != Some(ticket) {
            retire(image, cx);
            return stale();
        }
        if !valid_image(&image, width, height, cost) {
            retire(image, cx);
            return self.invalid(ticket);
        }
        let value = CachedImage {
            image,
            width,
            height,
            bytes: cost,
        };
        let outcome = self.cache.complete(ticket, value, cost, retain);
        let evicted = outcome.evicted.len();
        for image in outcome.evicted {
            retire(image.image, cx);
        }
        if let Some(image) = outcome.rejected {
            retire(image.image, cx);
        }
        Completion {
            accepted: outcome.accepted,
            evicted,
            invalid_pixels: false,
            reason: outcome.reason,
        }
    }

    fn invalid(&mut self, ticket: model::Ticket) -> Completion {
        // A malformed worker reply is terminal for its request; explicit retry or
        // a new document is needed. It must not start a render-frame retry loop.
        self.cache.fail(ticket, model::Reason::Failed);
        Completion {
            accepted: false,
            evicted: 0,
            invalid_pixels: true,
            reason: None,
        }
    }

    /// Must also be called from the owning entity's on_release callback, where
    /// App is available to release every renderer entry. Failure to reduce the
    /// ledger leaves a conservative old charge; no image is retained regardless.
    pub fn reset(&mut self, retain: impl FnOnce(usize) -> bool, cx: &mut App) -> bool {
        for image in self.cache.reset() {
            retire(image.image, cx);
        }
        retain(0)
    }
}

fn stale() -> Completion {
    Completion {
        accepted: false,
        evicted: 0,
        invalid_pixels: false,
        reason: Some(model::Reason::Stale),
    }
}

fn pixel_bytes(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 || width > pdf::MAX_RENDER_EDGE || height > pdf::MAX_RENDER_EDGE {
        return None;
    }
    let pixels = (width as usize).checked_mul(height as usize)?;
    if pixels as u64 > pdf::MAX_RENDER_PIXELS {
        return None;
    }
    pixels.checked_mul(4)
}

fn valid_image(image: &RenderImage, width: u32, height: u32, cost: usize) -> bool {
    pixel_bytes(width, height).is_some_and(|expected| {
        image.frame_count() == 1
            && image
                .as_bytes(0)
                .is_some_and(|bytes| bytes.len() == expected)
            && image.size(0) == size(DevicePixels(width as i32), DevicePixels(height as i32))
            && cost >= expected
            && cost <= CACHE_BYTES
    })
}

fn retire(image: Arc<RenderImage>, cx: &mut App) {
    // During Window::update the current renderer is absent from App.windows.
    // Defer until it has been restored, as the existing native preview does.
    App::defer(cx, move |cx| {
        cx.drop_image(image, None);
    });
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Measurement {
    pub viewport: pdf::Viewport,
    /// Positive logical distance from the content origin. GPUI stores negatives.
    pub offset: pdf::Point,
    pub scrubbing: bool,
}
pub(crate) type OnMeasure = Rc<dyn Fn(Measurement, &mut App)>;
pub(crate) type OnSelect = Rc<dyn Fn(u32, &mut Window, &mut App)>;

/// Metadata supplied to the host's semantic decoration of actual painted nodes.
/// actual_edge is absent for placeholders: they must not be reported as images.
#[derive(Clone)]
pub(crate) struct PaintInfo {
    pub page: u32,
    pub key: model::Key,
    pub cached_key: Option<model::Key>,
    pub actual_edge: Option<u32>,
}

/// Scroll state and image ownership reused by both the popup and Inspector.
/// Geometry and visible-page/request planning remain in the shared pure model.
pub(crate) struct Surface {
    pub body_scroll: ScrollHandle,
    pub thumb_scroll: ScrollHandle,
    pub images: Images,
    body_measured: Rc<Cell<Option<Measurement>>>,
    thumb_measured: Rc<Cell<Option<Measurement>>>,
    motion: super::pdf_scroll::Motion,
}
impl Default for Surface {
    fn default() -> Self {
        Self {
            body_scroll: ScrollHandle::new(),
            thumb_scroll: ScrollHandle::new(),
            images: Images::default(),
            body_measured: Rc::new(Cell::new(None)),
            thumb_measured: Rc::new(Cell::new(None)),
            motion: Default::default(),
        }
    }
}
impl Surface {
    pub fn scrubbing(&self) -> bool { self.motion.scrubbing() }
    pub fn offset(&self, kind: model::Kind) -> pdf::Point {
        let offset = self.scroll(kind).offset();
        pdf::Point::new(
            (-f32::from(offset.x)).max(0.),
            (-f32::from(offset.y)).max(0.),
        )
    }
    pub fn set_offset(&self, kind: model::Kind, offset: pdf::Point) {
        if offset.x.is_finite() && offset.y.is_finite() {
            if kind == model::Kind::Full { self.motion.stop_wheel(); }
            self.scroll(kind)
                .set_offset(point(px(-offset.x.max(0.)), px(-offset.y.max(0.))));
        }
    }
    fn scroll(&self, kind: model::Kind) -> &ScrollHandle {
        match kind {
            model::Kind::Full => &self.body_scroll,
            model::Kind::Thumbnail => &self.thumb_scroll,
        }
    }
    pub fn reset(&mut self, retain: impl FnOnce(usize) -> bool, cx: &mut App) -> bool {
        self.body_scroll = ScrollHandle::new();
        self.thumb_scroll = ScrollHandle::new();
        self.body_measured = Rc::new(Cell::new(None));
        self.thumb_measured = Rc::new(Cell::new(None));
        self.motion = Default::default();
        self.images.reset(retain, cx)
    }

    /// A real scroll viewport; its canvas measures the fixed outer viewport,
    /// independent of page/loading labels, on each native paint. Wheel scrolling
    /// dirties the actual GPUI owner; changed offset/size is deferred to the host.
    /// The host compares identity/epoch before using this deferred measurement.
    pub fn viewport(&self,kind:model::Kind,id:ElementId,content:AnyElement,on_measure:OnMeasure)->AnyElement{
        self.viewport_impl(kind,id,content,on_measure,None)
    }
    pub fn viewport_zoom(&self, id: ElementId, content: AnyElement, on_measure: OnMeasure,
        theme: &ThemeSnapshot, on_zoom: OnZoom) -> AnyElement {
        div().flex().flex_1().min_w_0().min_h_0().w_full()
            .child(self.viewport_impl(model::Kind::Full, id, content, on_measure, Some((theme.reduce_motion, on_zoom))))
            .child(self.motion.rail(self.body_scroll.clone(), theme))
            .into_any_element()
    }
    fn viewport_impl(&self,kind:model::Kind,id:ElementId,content:AnyElement,on_measure:OnMeasure,reading:Option<(bool, OnZoom)>)->AnyElement{
        let scroll = self.scroll(kind).clone();
        let measured = match kind {
            model::Kind::Full => self.body_measured.clone(),
            model::Kind::Thumbnail => self.thumb_measured.clone(),
        };
        let observed_scroll = scroll.clone();
        let interactive = reading.is_some();
        let motion = self.motion.clone();
        let pointer = self.motion.clone();
        let input_scroll = scroll.clone();
        div()
            .id(id)
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_scroll()
            .track_scroll(&scroll)
            .child(
                canvas(
                    move |_, window, cx| {
                        let bounds=observed_scroll.bounds(); // actual viewport, not the scrolling absolute child
                        if interactive { motion.advance(&observed_scroll, window); }
                        let raw = observed_scroll.offset();
                        let measurement = Measurement {
                            viewport: pdf::Viewport::new(
                                f32::from(bounds.size.width),
                                f32::from(bounds.size.height),
                                window.scale_factor(),
                            ),
                            offset: pdf::Point::new(
                                (-f32::from(raw.x)).max(0.),
                                (-f32::from(raw.y)).max(0.),
                            ),
                            scrubbing: interactive && motion.scrubbing(),
                        };
                        if measured.get() != Some(measurement) {
                            measured.set(Some(measurement));
                            let on_measure = on_measure.clone();
                            App::defer(cx, move |cx| on_measure(measurement, cx));
                        }
                        // The absolute measurement canvas scrolls with content;
                        // its paint bounds are not the viewport hit region.
                        if interactive {
                            let hit = window.insert_hitbox(observed_scroll.bounds(), HitboxBehavior::Normal);
                            window.set_cursor_style(motion.cursor(), &hit);
                            Some(hit)
                        } else { None }
                    },
                    move |_, hitbox, window, _| {
                        if let (Some((reduced_motion, zoom)), Some(hitbox)) = (reading, hitbox) {
                            pointer.input(hitbox, input_scroll, reduced_motion, zoom, window);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(content)
            .into_any_element()
    }

    /// Only the shared model's bounded window is materialized. Absolute page
    /// coordinates preserve the real document extent and native scroll offsets.
    /// `decorate` assigns host-owned labels/routes to an image or placeholder.
    pub fn pages(
        &mut self,
        layout: &model::Layout,
        tiles: &[super::pdf_reader_host::TileBox],
        theme: &ThemeSnapshot,
        label: impl Fn(u32) -> String,
        mut decorate: impl FnMut(PaintInfo, AnyElement) -> AnyElement,
    ) -> AnyElement {
        let mut content = body_style::workspace(theme)
            .relative()
            .flex_shrink_0()
            .w(px(layout.content_width))
            .h(px(layout.content_height));
        let placeholder_ink = colors::readable(theme.muted, theme.raised, 4.5);
        for page in &layout.pages {
            let cached = self.images.best(&page.key)
                .or_else(|| self.images.best(&model::Key { kind: model::Kind::Thumbnail, ..page.key }));
            let mut info = paint_info(page, cached.as_ref());
            let background = match cached {
                Some((_, cached)) => paper_image(cached.image, theme),
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(placeholder_ink))
                    .text_size(px(theme.details_font_size))
                    .child(label(page.page))
                    .into_any_element(),
            };
            let mut visual = div().relative().size_full().overflow_hidden().child(background);
            for tile in tiles.iter().filter(|tile| tile.key.page == page.page) {
                if let Some((key, detail)) = self.images.best(&tile.key)
                    .or_else(|| self.images.overlapping_region(&tile.key))
                {
                    let region = super::pdf_reader_host::TileBox::for_page(page, key);
                    let edge = detail.actual_edge();
                    info.actual_edge = Some(info.actual_edge.unwrap_or(0).max(edge));
                    visual = visual.child(div().absolute().left(px(region.left)).top(px(region.top))
                        .w(px(region.size.width)).h(px(region.size.height))
                        .child(img(detail.image).size_full().object_fit(ObjectFit::Fill)));
                }
            }
            content = content.child(
                body_style::paper(div().absolute(), theme, theme.raised)
                    .left(px(page.left))
                    .top(px(page.top))
                    .w(px(page.size.width))
                    .h(px(page.size.height))
                    .child(decorate(info, visual.into_any_element())),
            );
        }
        content.into_any_element()
    }

    /// Use dedicated thumbnails first, then an already available whole page.
    /// Hosts
    /// decorate the clickable entries with Button/selected/Invoke semantics and
    /// attach their keyboard focus policy; physical clicks call the same action.
    pub fn thumbnails(
        &mut self,
        layout: &model::Layout,
        selected_page: u32,
        theme: &ThemeSnapshot,
        label: impl Fn(u32) -> String,
        on_select: OnSelect,
        mut decorate: impl FnMut(PaintInfo, bool, AnyElement) -> AnyElement,
    ) -> AnyElement {
        let mut content = div()
            .relative()
            .flex_shrink_0()
            .w(px(layout.content_width))
            .h(px(layout.content_height));
        let navigation = body_style::navigation_color(theme);
        let selection = body_style::navigation_selection(theme);
        let caption = colors::readable(theme.text, navigation, 4.5);
        let active_caption = colors::readable(theme.accent, selection, 4.5);
        for page in layout.pages.iter() {
            let cached = self.images.best(&page.key)
                .or_else(|| self.images.best(&model::Key { kind: model::Kind::Full, ..page.key }));
            let info = paint_info(page, cached.as_ref());
            let selected = page.page == selected_page;
            let number = page.page;
            let select = on_select.clone();
            let visual = match cached {
                Some((_, cached)) => paper_image(cached.image, theme),
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(theme.muted))
                    .text_size(px(theme.details_font_size))
                    .into_any_element(),
            };
            let button = div()
                .id(("pdf-reader-thumbnail", number as usize))
                .relative().size_full()
                .flex().flex_col().items_center()
                .rounded(px(crate::ui_style::CornerRadii::new(theme).control)).px(px(8.)).pt(px(5.))
                .font(crate::ui_style::font(theme))
                .when(selected, |d| d.bg(rgb(selection)))
                .cursor_pointer()
                .hover(|d| if selected { d } else { d.bg(rgb(crate::ui_style::blend(theme.text, navigation, 0.055))) })
                .on_click(move |_, window, cx| select(number, window, cx))
                .child(body_style::paper(div().w_full().h(px(page.size.height)).flex_none(), theme, theme.raised)
                    .when(selected, |d| d.border_2().border_color(rgb(theme.accent)))
                    .child(visual))
                .child(div().h(px(model::THUMBNAIL_CAPTION_HEIGHT - 5.)).flex_none()
                    .flex().items_center().justify_center()
                    .child(
                        div()
                            .px(px(7.)).py(px(0.5)).rounded_full()
                            .when(selected, |d| d.bg(rgba((theme.accent << 8) | 0x1c)))
                            .font_family("Consolas").text_size(px((theme.details_font_size - 1.).max(11.)))
                            .text_color(rgb(if selected { active_caption } else { caption }))
                            .when(selected, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .child(number.saturating_add(1).to_string())
                    ))
                .into_any_element();
            content = content.child(
                div()
                    .absolute()
                    .left(px(page.left-8.))
                    .top(px(page.top))
                    .w(px(page.size.width+16.))
                    .h(px(page.size.height + model::THUMBNAIL_CAPTION_HEIGHT))
                    .child(decorate(info, selected, button)),
            );
        }
        content.into_any_element()
    }
}

fn paper_image(image: Arc<RenderImage>, theme: &ThemeSnapshot) -> AnyElement {
    let radius = crate::ui_style::inset_radius(crate::ui_style::CornerRadii::new(theme).surface, 1.);
    img(image).size_full().object_fit(ObjectFit::Contain).rounded(px(radius)).into_any_element()
}

pub(crate) fn overview_tile(visual: AnyElement, page: u32, selected: bool, theme: &ThemeSnapshot) -> Div {
    div().relative().size_full().cursor_pointer()
        .rounded(px(crate::ui_style::CornerRadii::new(theme).control)).border_1()
        .border_color(rgb(if selected { theme.accent } else { theme.border }))
        .shadow(vec![crate::ui_style::elevation::control(theme)])
        .overflow_hidden().hover(|d| d.border_color(rgb(theme.accent)))
        .child(visual)
        .child(div().absolute().bottom(px(5.)).right(px(5.)).px(px(7.)).py(px(1.)).rounded_full()
            .border_1().border_color(super::common_header::divider_color(theme))
            .bg(crate::ui_style::floating_material(theme)).text_color(rgb(theme.text))
            .text_size(px((theme.details_font_size - 0.5).max(11.)))
            .font_weight(FontWeight::MEDIUM)
            .child((page + 1).to_string()))
}

pub(crate) fn reading_transition(body: Div, revision: u64, theme: &ThemeSnapshot) -> AnyElement {
    if revision == 0 || theme.reduce_motion || theme.animation_ms == 0 { return body.into_any_element(); }
    body.with_animation(("pdf-reading-layout", revision),
        Animation::new(std::time::Duration::from_millis(135)),
        |element, progress| element.opacity(1. - 0.22 * (1. - progress).powi(3))).into_any_element()
}

fn paint_info(page: &model::PageBox, image: Option<&(model::Key, CachedImage)>) -> PaintInfo {
    PaintInfo {
        page: page.page,
        key: page.key.clone(),
        cached_key: image.map(|(key, _)| key.clone()),
        actual_edge: image.map(|(_, image)| image.actual_edge()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[test]
    fn raster_validation_rejects_zero_overflow_and_budget_excess_before_constructing_an_image() {
        assert_eq!(pixel_bytes(0, 100), None);
        assert_eq!(pixel_bytes(u32::MAX, u32::MAX), None);
        assert_eq!(pixel_bytes(2000, 2000), None);
        assert_eq!(pixel_bytes(2000, 1000), Some(8_000_000));
        assert_eq!(pixel_bytes(128, 128), Some(65_536));
    }
    #[test]
    fn already_decoded_images_require_truthful_dimensions_one_frame_and_capacity_charge() {
        let mut bytes = Vec::with_capacity(65_536);
        bytes.resize(128 * 64 * 4, 0);
        let cost = bytes.capacity();
        let buffer = image::RgbaImage::from_raw(128, 64, bytes).unwrap();
        let image = RenderImage::new(vec![image::Frame::new(buffer.clone())]);
        assert!(valid_image(&image, 128, 64, cost));
        assert!(
            !valid_image(&image, 64, 128, cost),
            "same byte count cannot excuse false dimensions"
        );
        assert!(!valid_image(&image, 128, 64, 128 * 64 * 4 - 1));
        assert!(!valid_image(&image, 128, 64, CACHE_BYTES + 1));
        let animation = RenderImage::new(vec![
            image::Frame::new(buffer.clone()),
            image::Frame::new(buffer),
        ]);
        assert!(
            !valid_image(&animation, 128, 64, cost),
            "PDF cache never admits hidden animation frames"
        );
        let empty = RenderImage::new(Vec::<image::Frame>::new());
        assert!(
            !valid_image(&empty, 128, 64, cost),
            "empty image is rejected before size(0)"
        );
    }
}
