//! Content-sized quick search geometry. Logical DIP only; no query or ranking state.
pub const WINDOW_LIMIT: f32 = 500.;
pub const WINDOW_MINIMUM: f32 = 96.;
pub const VISIBLE_ROWS: usize = 7;

#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub query: f32,
    pub control: f32,
    pub row: f32,
    pub glyph_slot: f32,
    pub details: f32,
    pub gap: f32,
}
impl Style {
    pub fn inset(self) -> f32 { self.gap * 1.25 }
    pub fn row_padding(self) -> f32 { self.gap }
    pub fn query_padding(self) -> f32 { self.row_padding() }
    pub fn header_height(self) -> f32 { self.query + self.gap / 2. + 2. }
    pub fn vertical_padding(self) -> f32 { (self.gap * 0.75).ceil().max(4.) }
    pub fn footer_control_height(self) -> f32 {
        (self.control - 8.).max((self.details * 1.3).ceil() + 6.)
    }
    pub fn footer_height(self) -> f32 { self.footer_control_height() + 5. }
    pub fn status_height(self) -> f32 {
        ((self.details * 1.5).ceil() * 2. + self.gap).max(self.row)
    }
    pub fn chrome_height(self) -> f32 {
        // One shell and input directly above results. Optional filters/summary are explicit extras.
        2. + self.vertical_padding() * 2. + self.header_height()
    }
    pub fn popup_height(self, count: usize, row: f32) -> f32 {
        let rows = count.max(1) as f32;
        // Inline filter content owns its height below the query/category bar.
        // It never stretches the result area or floats over the input controls.
        let chrome = self.gap * 3.5 + (self.details * 1.5).ceil() + 2.;
        chrome + rows * row + (rows - 1.) * self.gap / 2.
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Extent {
    pub result_height: f32,
    pub content_height: f32,
    pub card_height: f32,
    pub window_height: f32,
    pub scroll_limit: f32,
    pub page_rows: usize,
}
impl Extent {
    /// A user-resized launcher keeps its viewport instead of snapping back after each keystroke.
    pub fn fit_manual(&mut self, style:Style, height:f32, extras:f32) {
        self.window_height=height;
        self.result_height=(height-style.chrome_height()-extras).max(0.);
        self.card_height=style.chrome_height()+extras+self.result_height;
        self.page_rows=(self.result_height/style.row).floor().max(1.) as usize;
        self.scroll_limit=(self.content_height-self.result_height).max(0.);
    }
    #[cfg(test)]
    fn new(style: Style, rows: usize, limit: f32, popup: f32,
               notice_height: f32, trailing_error: bool) -> Self {
        Self::with_empty_status_height(style, rows, limit, popup, notice_height, trailing_error, style.status_height())
    }
    #[cfg(test)]
    fn with_empty_status_height(style: Style, rows: usize, limit: f32, popup: f32,
               notice_height: f32, trailing_error: bool, empty_status_height: f32) -> Self {
        let rows = rows.min(50);
        let content_height = if rows == 0 {
            if empty_status_height.is_finite() { empty_status_height.max(0.) } else { style.status_height() }
        } else {
            rows as f32 * style.row + if trailing_error { style.status_height() } else { 0. }
        };
        Self::for_content(style, limit, notice_height + popup, content_height, 0.)
    }

    pub fn for_content(style: Style, limit: f32, extras: f32, content_height: f32, headings: f32) -> Self {
        let chrome = style.chrome_height() + extras;
        let limit = if limit.is_finite() { limit.clamp(WINDOW_MINIMUM, WINDOW_LIMIT) } else { WINDOW_LIMIT };
        let result_height = content_height.min(style.row * VISIBLE_ROWS as f32 + headings)
            .min((limit - chrome).max(1.));
        let card_height = chrome + result_height;
        Self {
            result_height, content_height, card_height,
            window_height: card_height.min(limit).ceil(),
            scroll_limit: (content_height - result_height).max(0.),
            page_rows: ((result_height - headings) / style.row).floor().max(1.) as usize,
        }
    }
}

/// Restrict growth to the space below the current top edge. Shrinking the
/// window must not become the next render's growth ceiling.
pub fn height_limit(display_bottom: f32, window_top: f32, gap: f32) -> f32 {
    (display_bottom - window_top - gap * 2.).clamp(WINDOW_MINIMUM, WINDOW_LIMIT)
}

#[derive(Debug)]
pub struct ScrollState<Q> { query: Option<Q> }
impl<Q> Default for ScrollState<Q> {
    fn default() -> Self { Self { query: None } }
}
impl<Q: Copy + Eq> ScrollState<Q> {
    pub fn offset(&mut self, query: Option<Q>, offset: f32, limit: f32) -> f32 {
        if self.query != query {
            self.query = query;
            return 0.;
        }
        if offset.is_finite() { offset.clamp(-limit.max(0.), 0.) } else { 0. }
    }
}

#[cfg(test)]
#[path = "compact_tests.rs"]
mod tests;

/// One-time outer HWND fit, comparing device pixels only (never DIP to pixels).
pub fn initial_fitted_width(requested:i32,work:i32)->i32 {requested.min(work)}

/// Physical working-area origin may be negative or above the primary display.
pub fn initial_anchor((left,top,ww,wh):(i32,i32,i32,i32),(w,h):(i32,i32))->(i32,i32) {
    (left+(ww-w).max(0)/2,top+(wh*28/100).min((wh-h).max(0)))
}
