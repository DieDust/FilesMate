//! Offline single-page reading state and geometry. All public sizes are logical
//! DIPs until `pixel_size`; scale is applied exactly once at the render boundary.
//! The owner still binds document identity/version and cancels its Session worker.

pub const MIN_PERCENT: u16 = 25;
pub const MAX_PERCENT: u16 = 400;
pub use fm_platform_windows::pdf_preview::{MAX_EDGE as MAX_RENDER_EDGE, MAX_PIXELS as MAX_RENDER_PIXELS, Quality};
const MAX_LAYOUT_DIP: f64 = 1_000_000.;
const ZOOM_STEPS: &[u16] = &[25, 33, 50, 67, 75, 90, 100, 110, 125, 150, 175, 200, 250, 300, 350, 400];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size { pub width: f32, pub height: f32 }
impl Size {
    pub const fn new(width: f32, height: f32) -> Self { Self { width, height } }
    fn valid(self) -> bool {
        self.width.is_finite() && self.height.is_finite() && self.width > 0. && self.height > 0.
            && f64::from(self.width) <= MAX_LAYOUT_DIP && f64::from(self.height) <= MAX_LAYOUT_DIP
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point { pub x: f32, pub y: f32 }
impl Point { pub const fn new(x: f32, y: f32) -> Self { Self { x, y } } }
#[derive(Clone, Copy, Debug, PartialEq)]
/// Usable page viewport after the caller subtracts toolbars/padding, in DIPs.
pub struct Viewport { pub width: f32, pub height: f32, pub scale: f32 }
impl Viewport {
    pub const fn new(width: f32, height: f32, scale: f32) -> Self { Self { width, height, scale } }
    fn valid(self) -> bool { Size::new(self.width, self.height).valid() && self.scale.is_finite() && self.scale > 0. }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PixelSize { pub width: u32, pub height: u32 }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Mode { #[default] FitPage, FitWidth, Percent(u16) }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rotation { #[default] R0, R90, R180, R270 }
impl Rotation {
    pub fn degrees(self) -> u16 { self.quarter_turns() * 90 }
    pub fn quarter_turns(self) -> u16 { match self { Self::R0 => 0, Self::R90 => 1, Self::R180 => 2, Self::R270 => 3 } }
    pub fn swaps_axes(self) -> bool { matches!(self, Self::R90 | Self::R270) }
    pub fn clockwise(self) -> Self { match self { Self::R0 => Self::R90, Self::R90 => Self::R180, Self::R180 => Self::R270, Self::R270 => Self::R0 } }
    pub fn counterclockwise(self) -> Self { match self { Self::R0 => Self::R270, Self::R90 => Self::R0, Self::R180 => Self::R90, Self::R270 => Self::R180 } }
    /// Normalized unrotated document coordinates -> clockwise presentation.
    pub fn orient(self, p: Point) -> Point {
        match self { Self::R0 => p, Self::R90 => Point::new(1. - p.y, p.x), Self::R180 => Point::new(1. - p.x, 1. - p.y), Self::R270 => Point::new(p.y, 1. - p.x) }
    }
    pub fn unorient(self, p: Point) -> Point {
        match self { Self::R0 => p, Self::R90 => Self::R270.orient(p), Self::R180 => Self::R180.orient(p), Self::R270 => Self::R90.orient(p) }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Prev, Next,
    /// A UI page number, starting at 1. Zero is rejected; past the end clamps.
    Jump(u32),
    ZoomIn, ZoomOut, Percent(u16), FitPage, FitWidth,
    RotateClockwise, RotateCounterclockwise,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderKey { pub revision: u64, pub page: u32, pub rotation: Rotation, pub edge: u32 }

/// A rectangular region on a grid in the rotated page's display orientation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Tile {
    pub column: u16,
    pub row: u16,
    pub columns: u16,
    pub rows: u16,
    #[serde(default = "one_cell")]
    pub column_span: u16,
    #[serde(default = "one_cell")]
    pub row_span: u16,
}
const fn one_cell() -> u16 { 1 }

impl Tile {
    pub const MAX_COUNT: u16 = 1024;

    pub fn valid(self) -> bool {
        (1..=Self::MAX_COUNT).contains(&self.columns)
            && (1..=Self::MAX_COUNT).contains(&self.rows)
            && self.column_span > 0 && self.row_span > 0
            && u32::from(self.column) + u32::from(self.column_span) <= u32::from(self.columns)
            && u32::from(self.row) + u32::from(self.row_span) <= u32::from(self.rows)
            && (self.column_span < self.columns || self.row_span < self.rows)
    }

    pub fn bounds(self) -> [f32; 4] {
        let columns = f32::from(self.columns);
        let rows = f32::from(self.rows);
        [
            f32::from(self.column) / columns,
            f32::from(self.row) / rows,
            (f32::from(self.column) + f32::from(self.column_span)) / columns,
            (f32::from(self.row) + f32::from(self.row_span)) / rows,
        ]
    }
}

#[derive(Clone, Debug)]
pub struct State {
    page: u32, pages: u32, mode: Mode, rotation: Rotation, revision: u64,
    effective_percent: f32, planned_edge: Option<u32>,
    quality: Quality,
}
impl Default for State {
    fn default() -> Self { Self { page: 0, pages: 0, mode: Mode::FitPage, rotation: Rotation::R0, revision: 1,
        effective_percent: 100., planned_edge: None, quality: Quality::Standard } }
}
impl State {
    pub fn page(&self) -> u32 { self.page }
    pub fn page_number(&self) -> u32 { if self.pages == 0 { 0 } else { self.page + 1 } }
    pub fn pages(&self) -> u32 { self.pages }
    pub fn mode(&self) -> Mode { self.mode }
    pub fn rotation(&self) -> Rotation { self.rotation }
    pub fn revision(&self) -> u64 { self.revision }
    pub fn can_prev(&self) -> bool { self.pages > 0 && self.page > 0 }
    pub fn can_next(&self) -> bool { self.pages > 0 && self.page < self.pages - 1 }
    pub fn effective_percent(&self) -> f32 { self.effective_percent }
    pub fn quality(&self) -> Quality { self.quality }
    pub fn set_quality(&mut self, quality: Quality) -> bool {
        if self.quality == quality { return false; }
        self.quality = quality;
        self.changed();
        true
    }
    fn changed(&mut self) { self.revision = self.revision.wrapping_add(1).max(1); self.planned_edge = None; }
    /// Call for every new identity/version, even if it has the same path/page count.
    /// This invalidates geometry keys; the host separately cancels its old worker.
    pub fn reset(&mut self) {
        self.page = 0; self.pages = 0; self.mode = Mode::FitPage; self.rotation = Rotation::R0;
        self.effective_percent = 100.; self.changed();
    }
    pub fn set_pages(&mut self, pages: u32) -> bool {
        let page = self.page.min(pages.saturating_sub(1));
        if self.pages == pages && self.page == page { return false; }
        self.pages = pages; self.page = page; self.changed(); true
    }
    pub fn apply(&mut self, action: Action) -> bool {
        let before = (self.page, self.mode, self.rotation);
        match action {
            Action::Prev if self.can_prev() => self.page -= 1,
            Action::Next if self.can_next() => self.page += 1,
            Action::Jump(number) if number > 0 && self.pages > 0 => self.page = (number - 1).min(self.pages - 1),
            Action::Percent(percent) => self.mode = Mode::Percent(percent.clamp(MIN_PERCENT, MAX_PERCENT)),
            Action::ZoomIn | Action::ZoomOut => {
                let current = match self.mode { Mode::Percent(p) => f32::from(p), _ => self.effective_percent };
                if action == Action::ZoomIn && current >= f32::from(MAX_PERCENT)
                    || action == Action::ZoomOut && current <= f32::from(MIN_PERCENT) { return false; }
                let percent = if action == Action::ZoomIn {
                    ZOOM_STEPS.iter().copied().find(|p| f32::from(*p) > current + 0.01).unwrap_or(MAX_PERCENT)
                } else {
                    ZOOM_STEPS.iter().copied().rev().find(|p| f32::from(*p) < current - 0.01).unwrap_or(MIN_PERCENT)
                };
                self.mode = Mode::Percent(percent);
            }
            Action::FitPage => self.mode = Mode::FitPage,
            Action::FitWidth => self.mode = Mode::FitWidth,
            Action::RotateClockwise => self.rotation = self.rotation.clockwise(),
            Action::RotateCounterclockwise => self.rotation = self.rotation.counterclockwise(),
            _ => {}
        }
        if before == (self.page, self.mode, self.rotation) { return false; }
        self.changed(); true
    }
    /// Recompute on resize/DPI changes. Call before zoom actions so stepping from
    /// FitPage/FitWidth starts at the actual displayed scale, not a hardcoded 100%.
    pub fn painting(&mut self, native_page: Size, viewport: Viewport) -> Option<Painting> {
        let Some(painting) = Painting::with_quality(native_page, viewport, self.mode, self.rotation, self.quality) else {
            if self.planned_edge.is_some() { self.changed(); }
            return None;
        };
        if self.planned_edge.is_some_and(|edge| edge != painting.render_edge) { self.changed(); }
        self.planned_edge = Some(painting.render_edge);
        self.effective_percent = painting.effective_percent;
        Some(painting)
    }
    pub fn render_key(&self, painting: &Painting) -> RenderKey {
        RenderKey { revision: self.revision, page: self.page, rotation: self.rotation, edge: painting.render_edge }
    }
    /// Geometry cancellation only: Session/file identity admission remains required.
    pub fn accepts(&self, key: &RenderKey) -> bool {
        key.revision == self.revision && key.page == self.page && key.rotation == self.rotation
            && self.planned_edge == Some(key.edge) && (self.pages == 0 || key.page < self.pages)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Painting {
    /// Rotated, zoomed logical target. A capped bitmap does not shrink this canvas.
    pub page_size: Size,
    /// Scrollable content; at least as large as the viewport on both axes.
    pub content_size: Size,
    /// Page origin inside content. Positive centering only on a non-overflow axis.
    pub offset: Point,
    pub viewport: Viewport,
    pub rotation: Rotation,
    pub effective_percent: f32,
    /// Physical decoder request, never multiply this by scale again.
    pub render_edge: u32,
    pub pixel_size: PixelSize,
    pub requested_edge: u32,
    /// True when desired physical detail exceeds the explicit bitmap budget.
    pub limited: bool,
}
impl Painting {
    pub fn new(native_page: Size, viewport: Viewport, mode: Mode, rotation: Rotation) -> Option<Self> {
        Self::with_quality(native_page, viewport, mode, rotation, Quality::Standard)
    }

    pub(crate) fn with_quality(native_page: Size, viewport: Viewport, mode: Mode, rotation: Rotation, quality: Quality) -> Option<Self> {
        if !native_page.valid() || !viewport.valid() { return None; }
        let (width, height) = if rotation.swaps_axes() { (native_page.height, native_page.width) } else { (native_page.width, native_page.height) };
        let width = f64::from(width); let height = f64::from(height);
        let zoom = match mode {
            Mode::FitPage => (f64::from(viewport.width) / width).min(f64::from(viewport.height) / height),
            Mode::FitWidth => f64::from(viewport.width) / width,
            Mode::Percent(percent) => f64::from(percent.clamp(MIN_PERCENT, MAX_PERCENT)) / 100.,
        };
        let target_width = width * zoom; let target_height = height * zoom;
        if !target_width.is_finite() || !target_height.is_finite() || target_width <= 0. || target_height <= 0.
            || target_width > MAX_LAYOUT_DIP || target_height > MAX_LAYOUT_DIP { return None; }
        let page_size = Size::new(target_width as f32, target_height as f32);
        let effective_percent = (zoom * 100.) as f32;
        if !page_size.valid() || !effective_percent.is_finite() { return None; }
        // This is the only DIP -> physical conversion. Rotation changes aspect,
        // not the amount of detail needed along the longest page edge.
        let (edge_limit, pixel_limit, detail) = quality.limits();
        let desired = target_width.max(target_height) * f64::from(viewport.scale) * detail;
        let requested_edge = desired.ceil().clamp(1., f64::from(u32::MAX)) as u32;
        let mut low = 1; let mut high = requested_edge.min(edge_limit);
        while low < high {
            let edge = low + (high - low + 1) / 2;
            let pixels = pixels_for_edge(width, height, edge);
            if u64::from(pixels.width) * u64::from(pixels.height) <= pixel_limit { low = edge; } else { high = edge - 1; }
        }
        let render_edge = low;
        let content_size = Size::new(page_size.width.max(viewport.width), page_size.height.max(viewport.height));
        Some(Self { page_size, content_size, offset: Point::new((content_size.width - page_size.width) * 0.5,
            (content_size.height - page_size.height) * 0.5), viewport, rotation, effective_percent,
            render_edge, pixel_size: pixels_for_edge(width, height, render_edge), requested_edge,
            limited: requested_edge > render_edge })
    }
    /// Positive scroll offsets into content, unlike GPUI's negative paint offset.
    pub fn clamp_scroll(&self, scroll: Point) -> Point {
        let finite = |value: f32| if value.is_finite() { value } else { 0. };
        Point::new(finite(scroll.x).clamp(0., (self.content_size.width - self.viewport.width).max(0.)),
            finite(scroll.y).clamp(0., (self.content_size.height - self.viewport.height).max(0.)))
    }
    /// Capture a normalized, unrotated document anchor under a viewport point.
    pub fn document_anchor(&self, viewport_point: Point, scroll: Point) -> Point {
        let scroll = self.clamp_scroll(scroll);
        let unit = |value: f32| if value.is_finite() { value.clamp(0., 1.) } else { 0.5 };
        self.rotation.unorient(Point::new(unit((viewport_point.x + scroll.x - self.offset.x) / self.page_size.width),
            unit((viewport_point.y + scroll.y - self.offset.y) / self.page_size.height)))
    }
    /// Restore an anchor after zoom/rotation/resize, clamped at document edges.
    pub fn scroll_for_anchor(&self, document: Point, viewport_point: Point) -> Point {
        let unit = |value: f32| if value.is_finite() { value.clamp(0., 1.) } else { 0.5 };
        let oriented = self.rotation.orient(Point::new(unit(document.x), unit(document.y)));
        self.clamp_scroll(Point::new(self.offset.x + oriented.x * self.page_size.width - viewport_point.x,
            self.offset.y + oriented.y * self.page_size.height - viewport_point.y))
    }
    pub fn preserve_anchor(&self, previous: &Painting, previous_scroll: Point, viewport_point: Point) -> Point {
        self.scroll_for_anchor(previous.document_anchor(viewport_point, previous_scroll), viewport_point)
    }
    pub fn preserve_center(&self, previous: &Painting, previous_scroll: Point) -> Point {
        let anchor = previous.document_anchor(Point::new(previous.viewport.width * 0.5, previous.viewport.height * 0.5), previous_scroll);
        self.scroll_for_anchor(anchor, Point::new(self.viewport.width * 0.5, self.viewport.height * 0.5))
    }
}

#[cfg(test)]
#[test]
fn high_quality_only_changes_the_raster() {
    let mut state = State::default();
    let page = Size::new(612., 792.);
    let viewport = Viewport::new(1410., 1600., 1.5);
    let standard = state.painting(page, viewport).unwrap();
    let old_key = state.render_key(&standard);
    assert!(state.set_quality(Quality::High));
    let high = state.painting(page, viewport).unwrap();
    assert_eq!(high.page_size, standard.page_size);
    assert_eq!(high.effective_percent, standard.effective_percent);
    assert!(high.render_edge > standard.render_edge);
    assert!(u64::from(high.pixel_size.width) * u64::from(high.pixel_size.height) <= MAX_RENDER_PIXELS);
    assert!(!state.accepts(&old_key));
    state.reset();
    assert_eq!(state.quality(), Quality::High);
}

fn pixels_for_edge(width: f64, height: f64, edge: u32) -> PixelSize {
    if width >= height { PixelSize { width: edge, height: (f64::from(edge) * height / width).round().clamp(1., f64::from(edge)) as u32 } }
    else { PixelSize { width: (f64::from(edge) * width / height).round().clamp(1., f64::from(edge)) as u32, height: edge } }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn near(a: f32, b: f32) { assert!((a - b).abs() < 0.002, "{a} != {b}"); }
    #[test]
    fn page_actions_are_bounded_and_reset_revokes_document_state() {
        let mut state = State::default(); assert!(!state.apply(Action::Next)); assert!(!state.apply(Action::Jump(0)));
        assert!(state.set_pages(8)); assert_eq!(state.page_number(), 1);
        assert!(state.apply(Action::Jump(99))); assert_eq!(state.page(), 7); assert!(!state.apply(Action::Next));
        assert!(state.set_pages(3)); assert_eq!(state.page_number(), 3);
        assert!(state.apply(Action::Prev)); assert_eq!(state.page_number(), 2);
        state.apply(Action::Percent(0)); assert_eq!(state.mode(), Mode::Percent(25));
        state.apply(Action::Percent(u16::MAX)); assert_eq!(state.mode(), Mode::Percent(400));
        state.apply(Action::RotateClockwise); state.reset();
        assert_eq!((state.page_number(), state.pages(), state.mode(), state.rotation()), (0,0,Mode::FitPage,Rotation::R0));
        state.set_pages(u32::MAX); state.apply(Action::Jump(u32::MAX)); assert_eq!(state.page_number(), u32::MAX);
    }
    #[test]
    fn dpi_is_applied_once_and_physical_budgets_cover_portrait_square_and_wide_pages() {
        let (edge_limit, pixel_limit, _) = Quality::Standard.limits();
        for scale in [1.,1.25,1.5,1.75,2.,2.5,3.] {
            let p = Painting::new(Size::new(600.,800.),Viewport::new(600.,800.,scale),Mode::Percent(100),Rotation::R0).unwrap();
            assert_eq!(p.page_size,Size::new(600.,800.));
            assert_eq!(p.requested_edge,(800_f32 * scale).ceil() as u32);
            assert!(p.render_edge <= edge_limit && u64::from(p.pixel_size.width)*u64::from(p.pixel_size.height) <= pixel_limit);
            if scale <= 2. { assert_eq!(p.render_edge,p.requested_edge); assert!(!p.limited); }
        }
        for page in [Size::new(1000.,1000.),Size::new(100.,10000.),Size::new(10000.,100.)] {
            let p=Painting::new(page,Viewport::new(800.,600.,3.),Mode::Percent(400),Rotation::R0).unwrap();
            assert!(p.limited && p.render_edge <= edge_limit);
            assert!(u64::from(p.pixel_size.width)*u64::from(p.pixel_size.height) <= MAX_RENDER_PIXELS);
            assert_eq!(p.page_size,Size::new(page.width*4.,page.height*4.));
        }
    }
    #[test]
    fn fit_and_zoom_preserve_layout_scale_and_offer_real_overflow() {
        let mut state=State::default();state.set_pages(2);
        let page=Size::new(600.,1200.);let view=Viewport::new(600.,600.,1.75);
        let fit=state.painting(page,view).unwrap();assert_eq!(fit.page_size,Size::new(300.,600.));assert_eq!(fit.offset,Point::new(150.,0.));
        assert!(state.apply(Action::ZoomIn));assert_eq!(state.mode(),Mode::Percent(67));
        state.apply(Action::FitWidth);let width=state.painting(page,view).unwrap();
        assert_eq!(width.page_size,Size::new(600.,1200.));assert_eq!(width.content_size,Size::new(600.,1200.));
        assert_eq!(width.clamp_scroll(Point::new(100.,10000.)),Point::new(0.,600.));
        state.apply(Action::FitPage);state.painting(Size::new(10000.,10000.),Viewport::new(100.,100.,1.)).unwrap();
        assert!(!state.apply(Action::ZoomOut),"zoom out at 1% fit must not jump forward to 25%");
        assert!(state.apply(Action::ZoomIn));assert_eq!(state.mode(),Mode::Percent(25));
    }
    #[test]
    fn obsolete_page_zoom_rotation_resize_and_reset_keys_are_rejected() {
        let mut state=State::default();state.set_pages(4);let page=Size::new(600.,800.);let view=Viewport::new(600.,800.,1.);
        let p=state.painting(page,view).unwrap();let key=state.render_key(&p);assert!(state.accepts(&key));
        state.apply(Action::Next);assert!(!state.accepts(&key));
        let p=state.painting(page,view).unwrap();let key=state.render_key(&p);state.apply(Action::ZoomIn);assert!(!state.accepts(&key));
        let p=state.painting(page,view).unwrap();let key=state.render_key(&p);state.apply(Action::RotateClockwise);assert!(!state.accepts(&key));
        state.apply(Action::FitPage);let p=state.painting(page,view).unwrap();let key=state.render_key(&p);
        state.painting(page,Viewport::new(300.,400.,2.));assert!(state.accepts(&key),"same physical detail stays useful across this DPI/size pair");
        state.painting(page,Viewport::new(200.,300.,1.));assert!(!state.accepts(&key));
        let p=state.painting(page,view).unwrap();let key=state.render_key(&p);state.reset();assert!(!state.accepts(&key));
    }
    #[test]
    fn rotation_and_zoom_anchor_roundtrip_keeps_the_document_point() {
        let page=Size::new(600.,800.);let view=Viewport::new(300.,200.,1.75);let focus=Point::new(150.,100.);
        for rotation in [Rotation::R0,Rotation::R90,Rotation::R180,Rotation::R270] {
            let a=Point::new(0.3,0.6);let back=rotation.unorient(rotation.orient(a));near(back.x,a.x);near(back.y,a.y);
            let before=Painting::new(page,view,Mode::Percent(200),Rotation::R0).unwrap();
            let old_scroll=before.scroll_for_anchor(a,focus);
            let after=Painting::new(page,view,Mode::Percent(250),rotation).unwrap();
            let scroll=after.preserve_anchor(&before,old_scroll,focus);let anchor=after.document_anchor(focus,scroll);
            near(anchor.x,a.x);near(anchor.y,a.y);
            assert_eq!(after.page_size,if rotation.swaps_axes(){Size::new(2000.,1500.)}else{Size::new(1500.,2000.)});
        }
        let before=Painting::new(page,view,Mode::Percent(200),Rotation::R0).unwrap();
        let old_scroll=before.scroll_for_anchor(Point::new(0.4,0.5),focus);
        let resized=Painting::new(page,Viewport::new(480.,300.,2.),Mode::Percent(200),Rotation::R0).unwrap();
        let scroll=resized.preserve_center(&before,old_scroll);
        let anchor=resized.document_anchor(Point::new(240.,150.),scroll);near(anchor.x,0.4);near(anchor.y,0.5);
    }
    #[test]
    fn invalid_or_hidden_viewport_cancels_geometry_and_never_produces_nan_or_zero_pixels() {
        let mut state=State::default();let page=Size::new(600.,800.);
        let p=state.painting(page,Viewport::new(600.,800.,1.)).unwrap();let key=state.render_key(&p);
        assert!(state.painting(page,Viewport::new(0.,800.,1.)).is_none());assert!(!state.accepts(&key));
        for invalid in [Viewport::new(1.,1.,0.),Viewport::new(1.,1.,f32::NAN),Viewport::new(f32::INFINITY,1.,1.)] {
            assert!(Painting::new(page,invalid,Mode::FitPage,Rotation::R0).is_none());
        }
        assert!(Painting::new(Size::new(0.,800.),Viewport::new(1.,1.,1.),Mode::FitPage,Rotation::R0).is_none());
        let p=Painting::new(Size::new(1.,10000.),Viewport::new(1.,1.,0.5),Mode::FitPage,Rotation::R0).unwrap();
        assert!(p.pixel_size.width > 0 && p.pixel_size.height > 0);
    }
}
