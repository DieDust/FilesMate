//! Pure page geometry and cache admission, never a decoder or file reader.
//! Layout values are DIPs. Only existing `pdf::Painting` converts them to pixels.
//! The host must bind/reset document identity, validate Session tickets, cancel
//! its worker, account shared image memory and release every returned image.
use super::pdf::{self, Painting, Size, Viewport};
use std::collections::BTreeMap;

pub const MAX_WINDOW_PAGES: usize = 6;
pub const MAX_THUMBNAIL_PAGES: usize = 16;
const MAX_OVERVIEW_PAGES: usize = 36;
pub const MAX_DOCUMENT_PAGES: u32 = 100_000;
pub const MAX_CACHE_ENTRIES: usize = 64;
pub const MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_BLOCKED_KEYS: usize = 128;
/// Caption belongs below the paper, outside its raster rectangle.
pub const THUMBNAIL_CAPTION_HEIGHT: f32 = 24.;
pub const THUMBNAIL_PAPER_FRACTION: f32 = 0.76;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Mode { #[default] Single, Continuous, Spread, Overview }
impl Mode {
    pub fn continuous(self) -> bool {
        matches!(self, Self::Continuous | Self::Spread)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind { Full, Thumbnail }
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    pub page: u32,
    pub rotation: u16,
    /// Physical decoder request, not DIP size or actual returned raster edge.
    pub edge: u32,
    pub kind: Kind,
    pub tile: Option<pdf::Tile>,
}
impl Key {
    pub fn valid(self) -> bool {
        matches!(self.rotation, 0 | 90 | 180 | 270) && self.edge > 0
            && self.edge <= if self.kind == Kind::Thumbnail { 500 } else { pdf::MAX_RENDER_EDGE }
            && self.tile.is_none_or(|tile| self.kind == Kind::Full && tile.valid())
    }
    pub fn covers(self, desired: Self) -> bool {
        self.valid() && desired.valid() && self.page == desired.page && self.rotation == desired.rotation
            && self.kind == desired.kind && self.tile == desired.tile && self.edge >= desired.edge
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageBox {
    pub page: u32,
    pub top: f32,
    pub left: f32,
    pub size: Size,
    pub painting: Painting,
    pub key: Key,
    /// Unknown pages use the first admitted native DIP size until discovered.
    pub estimated_size: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub pages: Vec<PageBox>,
    pub top_spacer: f32,
    pub bottom_spacer: f32,
    pub content_width: f32,
    pub content_height: f32,
    pub scroll_y: f32,
    pub current_page: u32,
    pub gap: f32,
    /// More than six tiny pages intersect the viewport; only a centered window
    /// is materialized. The caller must not claim every visible page is rendered.
    pub window_limited: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeometryError { TooManyPages, InvalidSize }

#[derive(Clone, Copy, Debug, PartialEq)]
struct Signature {
    mode: Mode, page: u32, zoom: pdf::Mode, rotation: pdf::Rotation,
    viewport: Viewport, revision: u64, gap: f32,
}
#[derive(Clone, Copy, Debug)]
struct Slot { page: u32, top: f64, row_bottom: f64, size: Size }
#[derive(Clone, Debug)]
struct Geometry {
    signature: Signature, slots: Vec<Slot>, width: f32, height: f64,
    columns: usize, paper_viewport: Viewport,
}
#[derive(Clone, Debug)]
pub struct Reader {
    mode: Mode, fallback: Size, native: Vec<Option<Size>>, revision: u64, gap: f32,
    geometry: Option<Geometry>, thumbnails: Option<Geometry>,
}
impl Default for Reader { fn default() -> Self { Self::new() } }
impl Reader {
    pub fn new() -> Self {
        Self { mode: Mode::Single, fallback: Size::new(612., 792.), native: Vec::new(),
            revision: 1, gap: 16., geometry: None, thumbnails: None }
    }
    pub fn mode(&self) -> Mode { self.mode }
    pub fn pages(&self) -> u32 { self.native.len() as u32 }
    pub fn set_mode(&mut self, mode: Mode) -> bool {
        if self.mode == mode { return false; } self.mode = mode; self.geometry = None; true
    }
    /// Metadata is bounded separately from raster entries. Failure leaves the
    /// prior document intact; callers must not silently truncate the document.
    pub fn reset(&mut self, pages: u32, fallback: Size) -> Result<(), GeometryError> {
        if pages > MAX_DOCUMENT_PAGES { return Err(GeometryError::TooManyPages); }
        if !valid_size(fallback) { return Err(GeometryError::InvalidSize); }
        self.native = vec![None; pages as usize]; self.fallback = fallback; self.mode = Mode::Single;
        self.changed(); Ok(())
    }
    fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1); self.geometry = None; self.thumbnails = None;
    }
    pub fn set_page_size(&mut self, page: u32, native_dip: Size) -> bool {
        if !valid_size(native_dip) { return false; }
        let Some(slot) = self.native.get_mut(page as usize) else { return false; };
        if *slot == Some(native_dip) { return false; }
        let changed = slot.unwrap_or(self.fallback) != native_dip;
        *slot = Some(native_dip);
        if changed { self.changed(); }
        true
    }
    pub fn page_size(&self, page: u32) -> Option<Size> {
        self.native.get(page as usize).map(|size| size.unwrap_or(self.fallback))
    }
    pub fn single_page_box(&self, page: u32, state: &pdf::State, viewport: Viewport) -> Option<PageBox> {
        let native = *self.native.get(page as usize)?;
        let painting = Painting::with_quality(native.unwrap_or(self.fallback), viewport,
            state.mode(), state.rotation(), state.quality())?;
        Some(PageBox {
            page,
            top: painting.offset.y,
            left: painting.offset.x,
            size: painting.page_size,
            key: Key {
                page, rotation: state.rotation().degrees(), edge: painting.render_edge,
                kind: Kind::Full, tile: None,
            },
            painting,
            estimated_size: native.is_none(),
        })
    }
    pub fn set_gap(&mut self, gap: f32) -> bool {
        if !gap.is_finite() || !(0.0..=256.0).contains(&gap) || gap == self.gap { return false; }
        self.gap = gap; self.changed(); true
    }
    pub fn painting_viewport(&self, viewport: Viewport) -> Viewport {
        if self.mode == Mode::Spread {
            Viewport::new(((viewport.width - self.gap) * 0.5).max(1.), viewport.height, viewport.scale)
        } else {
            viewport
        }
    }
    fn ensure(&mut self, state: &pdf::State, viewport: Viewport, thumbnail: bool) -> Option<()> {
        if self.native.is_empty() { return None; }
        let signature = Signature {
            mode: if thumbnail { Mode::Continuous } else { self.mode },
            page: if !thumbnail && self.mode == Mode::Single { state.page().min(self.pages() - 1) } else { 0 },
            zoom: if thumbnail { pdf::Mode::FitWidth } else if self.mode == Mode::Overview { pdf::Mode::FitPage } else { state.mode() },
            rotation: state.rotation(), viewport, revision: self.revision, gap: self.gap,
        };
        let previous = if thumbnail { &self.thumbnails } else { &self.geometry };
        if previous.as_ref().is_some_and(|g| g.signature == signature) { return Some(()); }
        let mut slots = Vec::with_capacity(if signature.mode == Mode::Single { 1 } else { self.native.len() });
        let columns = match signature.mode {
            Mode::Spread => 2,
            Mode::Overview => ((viewport.width / 148.) as usize).clamp(1, 6),
            _ => 1,
        };
        let column_width = (viewport.width - self.gap * (columns - 1) as f32) / columns as f32;
        let paper_viewport = if thumbnail {
            Viewport::new(viewport.width * THUMBNAIL_PAPER_FRACTION, viewport.height, viewport.scale)
        } else if signature.mode == Mode::Overview {
            Viewport::new((column_width - self.gap).clamp(1., 132.), 148., viewport.scale)
        } else {
            self.painting_viewport(viewport)
        };
        let mut width = viewport.width;
        let mut height = 0f64;
        let (first, end) = if signature.mode == Mode::Single { (signature.page, signature.page + 1) } else { (0, self.pages()) };
        for row in (first..end).step_by(columns) {
            let row_end = (row + columns as u32).min(end);
            let first_slot = slots.len();
            let mut row_width = self.gap * (row_end - row - 1) as f32;
            let mut row_height = 0.;
            for page in row..row_end {
                let native = self.page_size(page)?;
                let painting = Painting::new(native, paper_viewport, signature.zoom, signature.rotation)?;
                let size = if thumbnail && painting.page_size.height > paper_viewport.width * 1.6 {
                    let height = paper_viewport.width * 1.6;
                    Size::new(painting.page_size.width * height / painting.page_size.height, height)
                } else { painting.page_size };
                let top = if signature.mode == Mode::Single { f64::from(painting.offset.y) } else { height };
                slots.push(Slot { page, top, row_bottom: top, size });
                row_width += size.width;
                row_height = f32::max(row_height, size.height);
            }
            if signature.mode == Mode::Overview { row_height = 148.; }
            let bottom = slots[first_slot].top + f64::from(row_height);
            for slot in &mut slots[first_slot..] { slot.row_bottom = bottom; }
            width = width.max(row_width);
            height = bottom + if thumbnail { f64::from(THUMBNAIL_CAPTION_HEIGHT) } else { 0. }
                + if row_end < end { f64::from(self.gap) } else { 0. };
        }
        height = height.max(f64::from(viewport.height));
        if !height.is_finite() || height > f64::from(f32::MAX) { return None; }
        let geometry = Geometry { signature, slots, width, height, columns, paper_viewport };
        if thumbnail { self.thumbnails = Some(geometry); } else { self.geometry = Some(geometry); }
        Some(())
    }
    pub fn layout(&mut self, state: &pdf::State, viewport: Viewport, scroll_y: f32) -> Option<Layout> {
        self.ensure(state, viewport, false)?;
        self.window(self.geometry.as_ref()?, scroll_y, (self.mode == Mode::Overview).then_some(160), state.quality())
    }
    /// Thumbnail rows have their own geometry and a smaller raster budget than document pages.
    pub fn thumbnail_layout(&mut self, state: &pdf::State, viewport: Viewport, scroll_y: f32, edge: u32) -> Option<Layout> {
        if !(1..=500).contains(&edge) { return None; }
        self.ensure(state, viewport, true)?; self.window(self.thumbnails.as_ref()?, scroll_y, Some(edge), pdf::Quality::Standard)
    }
    /// Explicit navigation reveals its thumbnail once, using the same logical
    /// FitWidth geometry as the rail. User scrolling is never overridden per frame.
    pub fn thumbnail_offset_for_page(&mut self, page: u32, state: &pdf::State, viewport: Viewport) -> Option<f32> {
        self.ensure(state, viewport, true)?;
        let geometry=self.thumbnails.as_ref()?;
        let slot=geometry.slots.get(page as usize).filter(|slot|slot.page==page)?;
        Some(slot.top.clamp(0.,(geometry.height-f64::from(viewport.height)).max(0.)) as f32)
    }
    fn window(&self, geometry: &Geometry, scroll_y: f32, thumbnail_edge: Option<u32>, quality: pdf::Quality) -> Option<Layout> {
        let viewport = geometry.signature.viewport;
        let scroll = finite(scroll_y).clamp(0., (geometry.height - f64::from(viewport.height)).max(0.));
        let center = scroll + f64::from(viewport.height) * 0.5;
        let columns = geometry.columns;
        let focus = nearest_slot(&geometry.slots, center) / columns * columns;
        let first = (geometry.slots.partition_point(|s| s.row_bottom <= scroll).min(geometry.slots.len() - 1)) / columns * columns;
        let end = geometry.slots.partition_point(|s| s.top < scroll + f64::from(viewport.height)).max(first + 1);
        let maximum = if geometry.signature.mode == Mode::Overview {
            MAX_OVERVIEW_PAGES
        } else if thumbnail_edge.is_some() {
            MAX_THUMBNAIL_PAGES
        } else {
            MAX_WINDOW_PAGES
        };
        let limited = end - first > maximum;
        let (mut start, mut stop) = if limited {
            let start = focus.saturating_sub(maximum / 2).clamp(first, end - maximum) / columns * columns;
            (start, start + maximum)
        } else { (first, end) };
        if !limited && stop - start + columns <= maximum && start >= columns { start -= columns; }
        if !limited && stop - start + columns <= maximum { stop = (stop + columns).min(geometry.slots.len()); }
        let mut pages = Vec::with_capacity(stop - start);
        for index in start..stop {
            let slot = geometry.slots[index];
            let detail = if thumbnail_edge.is_none() { quality } else { pdf::Quality::Standard };
            let painting = Painting::with_quality(self.page_size(slot.page)?, geometry.paper_viewport,
                geometry.signature.zoom, geometry.signature.rotation, detail)?;
            let row_start = index / columns * columns;
            let row = &geometry.slots[row_start..(row_start + columns).min(geometry.slots.len())];
            let x = if geometry.signature.mode == Mode::Overview {
                let cell_width = geometry.width / columns as f32;
                cell_width * (index % columns) as f32 + (cell_width - slot.size.width) * 0.5
            } else {
                let row_width = row.iter().map(|slot| slot.size.width).sum::<f32>() + self.gap * (row.len() - 1) as f32;
                (geometry.width - row_width) * 0.5
                    + row[..index % columns].iter().map(|slot| slot.size.width + self.gap).sum::<f32>()
            };
            pages.push(PageBox { page: slot.page, top: slot.top as f32, left: x,
                size: slot.size, key: Key { page: slot.page, rotation: geometry.signature.rotation.degrees(),
                    edge: thumbnail_edge.unwrap_or(painting.render_edge), kind: if thumbnail_edge.is_some() { Kind::Thumbnail } else { Kind::Full }, tile: None },
                painting, estimated_size: self.native[slot.page as usize].is_none() });
        }
        let last = geometry.slots[stop - 1];
        Some(Layout { pages, top_spacer: geometry.slots[start].top as f32,
            bottom_spacer: (geometry.height - last.top - f64::from(last.size.height)).max(0.) as f32,
            content_width: geometry.width, content_height: geometry.height as f32, scroll_y: scroll as f32,
            current_page: geometry.slots[focus].page, gap: if geometry.signature.mode == Mode::Single { 0. } else { self.gap }, window_limited: limited })
    }
    /// Zero-based page index. Out-of-document targets are rejected, never wrapped.
    pub fn offset_for_page(&mut self, page: u32, state: &pdf::State, viewport: Viewport) -> Option<f32> {
        if page >= self.pages() { return None; } self.ensure(state, viewport, false)?;
        let geometry = self.geometry.as_ref()?;
        let index = if geometry.signature.mode == Mode::Single { 0 } else { page as usize };
        let slot = geometry.slots.get(index).filter(|slot| slot.page == page)?;
        Some(slot.top.min((geometry.height - f64::from(viewport.height)).max(0.)) as f32)
    }
    /// Restore a point within a page under the viewport center after reflow.
    pub fn offset_for_anchor(&mut self, page: u32, fraction: f32, state: &pdf::State, viewport: Viewport) -> Option<f32> {
        if page >= self.pages() || !fraction.is_finite() { return None; }
        self.ensure(state, viewport, false)?;
        let geometry = self.geometry.as_ref()?;
        let index = if geometry.signature.mode == Mode::Single { 0 } else { page as usize };
        let slot = geometry.slots.get(index).filter(|slot| slot.page == page)?;
        let height = f64::from(viewport.height);
        let center = slot.top + f64::from(fraction.clamp(0., 1.)) * f64::from(slot.size.height);
        Some((center - height * 0.5).clamp(0., (geometry.height - height).max(0.)) as f32)
    }
    /// Current page follows the viewport center; in a gap choose its nearest edge.
    pub fn nearest_page(&mut self, scroll_y: f32, state: &pdf::State, viewport: Viewport) -> Option<u32> {
        self.ensure(state, viewport, false)?; let geometry = self.geometry.as_ref()?;
        let scroll = finite(scroll_y).clamp(0., (geometry.height - f64::from(viewport.height)).max(0.));
        let index = nearest_slot(&geometry.slots, scroll + f64::from(viewport.height) * 0.5);
        Some(geometry.slots[index / geometry.columns * geometry.columns].page)
    }
}
fn valid_size(size: Size) -> bool {
    size.width.is_finite() && size.height.is_finite() && size.width > 0. && size.height > 0.
        && size.width <= 1_000_000. && size.height <= 1_000_000.
}
fn finite(value: f32) -> f64 { if value.is_finite() { f64::from(value) } else { 0. } }
fn nearest_slot(slots: &[Slot], y: f64) -> usize {
    let index = slots.partition_point(|s| s.top <= y).saturating_sub(1);
    if index + 1 < slots.len() && y > slots[index].row_bottom {
        let previous = y - slots[index].row_bottom;
        if slots[index + 1].top - y < previous { return index + 1; }
    }
    index
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason { InvalidKey, Budget, Cancelled, Failed, Stale, Paused }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket { pub key: Key, generation: u128, serial: u128 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Begin { Hit, Pending, Blocked(Reason), Start(Ticket) }
#[derive(Debug)]
pub struct Store<T> { pub accepted: bool, pub evicted: Vec<T>, pub rejected: Option<T>, pub reason: Option<Reason> }
#[derive(Debug)]
struct Entry<T> { key: Key, value: T, bytes: usize, touched: u128 }
#[derive(Debug)]
pub struct Cache<T> {
    entries: Vec<Entry<T>>, bytes: usize, max_entries: usize, max_bytes: usize,
    pending: Option<Ticket>, generation: u128, serial: u128, clock: u128,
    blocked: BTreeMap<Key, Reason>, paused: bool,
}
impl<T> Cache<T> {
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self { entries: Vec::new(), bytes: 0, max_entries: max_entries.min(MAX_CACHE_ENTRIES), max_bytes: max_bytes.min(MAX_CACHE_BYTES),
            pending: None, generation: 1, serial: 0, clock: 0, blocked: BTreeMap::new(), paused: false }
    }
    pub fn bytes(&self) -> usize { self.bytes }
    pub fn len(&self) -> usize { self.entries.len() }
    pub fn is_empty(&self) -> bool { self.entries.is_empty() }
    pub fn pending(&self) -> Option<Ticket> { self.pending }
    pub fn blocked_len(&self) -> usize { self.blocked.len() }
    pub fn admission_paused(&self) -> bool { self.paused }
    /// Always return removed images so the owner can release renderer handles and
    /// shared ledger charges. This also invalidates every prior document ticket.
    pub fn reset(&mut self) -> Vec<T> {
        self.pending = None; self.generation = self.generation.checked_add(1).unwrap_or(0);
        self.bytes = 0; self.blocked.clear(); self.paused = self.generation == 0;
        self.entries.drain(..).map(|entry| entry.value).collect()
    }
    pub fn get(&mut self, key: &Key) -> Option<&T> {
        let index = self.entries.iter().position(|entry| entry.key == *key)?;
        self.clock = self.clock.saturating_add(1); self.entries[index].touched = self.clock;
        Some(&self.entries[index].value)
    }
    pub fn get_covering(&mut self, key: &Key) -> Option<(&Key, &T)> {
        self.get_covering_up_to(key, pdf::MAX_RENDER_EDGE)
    }
    pub fn get_covering_up_to(&mut self, key: &Key, max_edge: u32) -> Option<(&Key, &T)> {
        let index = self.entries.iter().enumerate()
            .filter(|(_, entry)| entry.key.covers(*key) && entry.key.edge <= max_edge)
            .min_by_key(|(_, entry)| entry.key.edge)
            .map(|(index, _)| index)?;
        self.clock = self.clock.saturating_add(1);
        let entry = &mut self.entries[index];
        entry.touched = self.clock;
        Some((&entry.key, &entry.value))
    }
    /// Use the sharpest available image while its exact request is pending.
    pub fn get_best(&mut self, key: &Key) -> Option<(&Key, &T)> {
        let minimum = Key { edge: 1, ..*key };
        let index = self.entries.iter().enumerate()
            .filter(|(_, entry)| entry.key.covers(minimum))
            .max_by_key(|(_, entry)| entry.key.edge)
            .map(|(index, _)| index)?;
        self.clock = self.clock.saturating_add(1);
        let entry = &mut self.entries[index];
        entry.touched = self.clock;
        Some((&entry.key, &entry.value))
    }
    /// Repaint the overlapping part of the last detailed region while a scroll
    /// position's new region is pending. A different page or rotation is never used.
    pub fn get_overlapping_region(&mut self, key: &Key) -> Option<(&Key, &T)> {
        let [left, top, right, bottom] = key.tile?.bounds();
        let index = self.entries.iter().enumerate().filter_map(|(index, entry)| {
            if entry.key.page != key.page || entry.key.kind != key.kind || entry.key.rotation != key.rotation {
                return None;
            }
            let [x0, y0, x1, y1] = entry.key.tile?.bounds();
            let width = (right.min(x1) - left.max(x0)).max(0.);
            let height = (bottom.min(y1) - top.max(y0)).max(0.);
            (width > 0. && height > 0.).then_some((index, width * height, entry.key.edge))
        }).max_by(|a, b| a.1.total_cmp(&b.1).then(a.2.cmp(&b.2)))?.0;
        self.clock = self.clock.saturating_add(1);
        let entry = &mut self.entries[index];
        entry.touched = self.clock;
        Some((&entry.key, &entry.value))
    }

    pub fn retry_failures(&mut self) {
        self.blocked.clear();
        self.paused = self.generation == 0;
    }
    fn block(&mut self, key: Key, reason: Reason) {
        if self.blocked.contains_key(&key) || self.blocked.len() < MAX_BLOCKED_KEYS { self.blocked.insert(key, reason); }
        else { self.paused = true; }
    }
    pub fn begin(&mut self, key: Key, estimated_bytes: usize) -> Begin {
        self.begin_with_cache_limit(key, estimated_bytes, pdf::MAX_RENDER_EDGE)
    }
    pub fn begin_with_cache_limit(&mut self, key: Key, estimated_bytes: usize, max_cached_edge: u32) -> Begin {
        if !key.valid() { return Begin::Blocked(Reason::InvalidKey); }
        if self.get_covering_up_to(&key, max_cached_edge).is_some() {
            return Begin::Hit;
        }
        if let Some(reason) = self.blocked.get(&key) { return Begin::Blocked(*reason); }
        if self.paused { return Begin::Blocked(Reason::Paused); }
        if self.pending.is_some() { return Begin::Pending; }
        // An estimate is a workload gate only, never a charge for retained BGRA.
        if estimated_bytes == 0 || estimated_bytes > self.max_bytes || self.max_entries == 0 {
            self.block(key, Reason::Budget); return Begin::Blocked(Reason::Budget);
        }
        let Some(serial) = self.serial.checked_add(1) else { self.paused = true; return Begin::Blocked(Reason::Paused); };
        self.serial = serial; let ticket = Ticket { key, generation: self.generation, serial };
        self.pending = Some(ticket); Begin::Start(ticket)
    }
    pub fn fail(&mut self, ticket: Ticket, reason: Reason) -> bool {
        if self.pending != Some(ticket) { return false; }
        self.pending = None; self.block(ticket.key, reason); true
    }
    pub fn cancel(&mut self, ticket: Ticket) -> bool { self.fail(ticket, Reason::Cancelled) }
    /// A viewport change no longer wants this in-flight raster. Revoke exactly
    /// that ticket without poisoning its page key: a later viewport may need it.
    /// Explicit cancellation and real Failed/Budget outcomes remain terminal.
    pub fn supersede(&mut self, ticket: Ticket) -> bool {
        if self.pending != Some(ticket) { return false; }
        self.pending = None;
        true
    }
    /// Only an explicit owner/user retry may clear a failure. Rendering a frame
    /// again, scrolling or receiving an old result does not call this implicitly.
    pub fn retry(&mut self, key: &Key) -> bool {
        let removed = self.blocked.remove(key).is_some();
        if removed && self.generation != 0 { self.paused = false; } removed
    }
    /// Plan eviction before shared-ledger admission. Rejection preserves every
    /// prior entry and returns the new image. `actual_bytes` includes capacity;
    /// the owner, not this generic model, knows the real image allocation.
    pub fn complete(&mut self, ticket: Ticket, value: T, actual_bytes: usize, admit: impl FnOnce(usize) -> bool) -> Store<T> {
        let reject = |value, reason| Store { accepted: false, evicted: Vec::new(), rejected: Some(value), reason: Some(reason) };
        if self.pending != Some(ticket) || ticket.generation != self.generation { return reject(value, Reason::Stale); }
        self.pending = None;
        if actual_bytes == 0 || actual_bytes > self.max_bytes || self.max_entries == 0 {
            self.block(ticket.key, Reason::Budget); return reject(value, Reason::Budget);
        }
        let mut order: Vec<usize> = (0..self.entries.len()).collect(); order.sort_by_key(|index| self.entries[*index].touched);
        let mut remove = Vec::new(); let mut retained = self.bytes; let mut count = self.entries.len();
        for index in order {
            if count < self.max_entries && retained <= self.max_bytes - actual_bytes { break; }
            retained -= self.entries[index].bytes; count -= 1; remove.push(index);
        }
        let total = retained + actual_bytes;
        if !admit(total) { self.block(ticket.key, Reason::Budget); return reject(value, Reason::Budget); }
        remove.sort_unstable_by(|a, b| b.cmp(a)); let mut evicted = Vec::with_capacity(remove.len());
        for index in remove { evicted.push(self.entries.remove(index).value); }
        self.clock = self.clock.saturating_add(1);
        self.entries.push(Entry { key: ticket.key, value, bytes: actual_bytes, touched: self.clock }); self.bytes = total;
        Store { accepted: true, evicted, rejected: None, reason: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state(pages: u32) -> pdf::State { let mut state = pdf::State::default(); state.set_pages(pages); state.apply(pdf::Action::Percent(100)); state }
    fn near(a: f32, b: f32) { assert!((a-b).abs() < 0.01, "{a} != {b}"); }
    #[test]
    fn mixed_spreads_share_a_row_and_respect_its_tallest_page() {
        let mut reader = Reader::new();
        reader.reset(5, Size::new(600., 800.)).unwrap();
        reader.set_page_size(1, Size::new(900., 300.));
        reader.set_mode(Mode::Spread);
        let mut pdf = state(5);
        pdf.apply(pdf::Action::FitWidth);
        let viewport = Viewport::new(1040., 620., 1.);
        let layout = reader.layout(&pdf, viewport, 0.).unwrap();
        let first = layout.pages[0];
        let second = layout.pages[1];
        assert_eq!((first.top, second.top), (0., 0.));
        assert!(second.left >= first.left + first.size.width);
        let next = reader.offset_for_page(2, &pdf, viewport).unwrap();
        near(next, first.size.height.max(second.size.height) + layout.gap);
        assert_eq!(reader.offset_for_page(3, &pdf, viewport), Some(next));
        assert_eq!(reader.nearest_page(next, &pdf, viewport), Some(2));
    }
    #[test]
    fn long_overview_materializes_only_a_small_window_of_thumbnail_keys() {
        let mut reader = Reader::new();
        reader.reset(10_000, Size::new(600., 800.)).unwrap();
        reader.set_mode(Mode::Overview);
        let pdf = state(10_000);
        let viewport = Viewport::new(1180., 760., 1.);
        let offset = reader.offset_for_page(2500, &pdf, viewport).unwrap();
        let layout = reader.layout(&pdf, viewport, offset).unwrap();
        assert!(layout.pages.iter().any(|slot| slot.page == 2500));
        assert!(layout.pages.len() <= MAX_OVERVIEW_PAGES);
        assert!(layout.pages.iter().all(|slot| slot.key.kind == Kind::Thumbnail && slot.key.edge <= 160));
    }
    fn key(page: u32, edge: u32) -> Key { Key { page, edge, rotation: 0, kind: Kind::Full, tile: None } }
    fn begin<T>(cache: &mut Cache<T>, key: Key, bytes: usize) -> Ticket { match cache.begin(key, bytes) { Begin::Start(ticket) => ticket, other => panic!("{other:?}") } }
    #[test]
    fn mixed_pages_spacers_jump_rotation_and_dpi_are_consistent() {
        let mut reader = Reader::new(); reader.reset(12, Size::new(600.,800.)).unwrap(); reader.set_mode(Mode::Continuous);
        reader.set_page_size(1,Size::new(800.,400.)); let mut state=state(12); let view=Viewport::new(900.,600.,1.75);
        let first=reader.layout(&state,view,0.).unwrap(); near(first.content_height,12.*800.-400.+11.*16.);
        let page1=reader.offset_for_page(1,&state,view).unwrap();near(page1,816.);
        let layout=reader.layout(&state,view,page1).unwrap();assert_eq!(layout.current_page,1);assert_eq!(reader.nearest_page(page1,&state,view),Some(1));
        assert!(layout.pages.len()<=MAX_WINDOW_PAGES);let heights:f32=layout.pages.iter().map(|p|p.size.height).sum();
        near(layout.top_spacer+heights+layout.gap*(layout.pages.len()-1) as f32+layout.bottom_spacer,layout.content_height);
        let p=layout.pages.iter().find(|p|p.page==1).unwrap();assert_eq!(p.size,Size::new(800.,400.));assert_eq!(p.painting.requested_edge,1400);
        state.apply(pdf::Action::RotateClockwise);let rotated=reader.layout(&state,view,0.).unwrap();assert_eq!(rotated.pages[0].size,Size::new(800.,600.));
        assert_eq!(rotated.pages[0].key.rotation,90);assert_eq!(rotated.pages[0].painting.requested_edge,1400);
        let same=reader.layout(&state,Viewport::new(900.,600.,1.),0.).unwrap();assert_eq!(same.pages[0].size,rotated.pages[0].size);
        assert_eq!(same.pages[0].painting.requested_edge,800);
    }
    #[test]
    fn reading_anchor_preserves_the_same_point_after_fit_and_resize() {
        let mut reader = Reader::new();
        reader.reset(8, Size::new(600., 800.)).unwrap();
        reader.set_mode(Mode::Continuous);
        reader.set_page_size(3, Size::new(480., 700.));
        let mut state = state(8);
        let fraction = 0.73;
        for (zoom, viewport) in [
            (pdf::Action::FitWidth, Viewport::new(410., 540., 2.)),
            (pdf::Action::FitPage, Viewport::new(780., 660., 1.25)),
            (pdf::Action::Percent(150), Viewport::new(920., 730., 2.)),
        ] {
            state.apply(zoom);
            let offset = reader.offset_for_anchor(3, fraction, &state, viewport).unwrap();
            let layout = reader.layout(&state, viewport, offset).unwrap();
            assert_eq!(layout.current_page, 3);
            let page = layout.pages.iter().find(|page| page.page == 3).unwrap();
            near(offset + viewport.height * 0.5, page.top + fraction * page.size.height);
        }
    }
    #[test]
    fn materialized_window_is_bounded_even_for_many_tiny_visible_pages() {
        let mut reader=Reader::new();reader.reset(1000,Size::new(100.,1.)).unwrap();reader.set_gap(0.);reader.set_mode(Mode::Continuous);
        let state=state(1000);let layout=reader.layout(&state,Viewport::new(500.,500.,2.),100.).unwrap();
        assert_eq!(layout.pages.len(),6);assert!(layout.window_limited);assert_eq!(layout.current_page,350);
        assert!(layout.pages.iter().any(|p|p.page==350));
        let end=reader.layout(&state,Viewport::new(500.,500.,2.),f32::INFINITY).unwrap();near(end.scroll_y,0.);
    }
    #[test]
    fn unknown_geometry_is_estimated_single_is_centered_and_metadata_is_bounded() {
        let mut reader=Reader::new();reader.reset(3,Size::new(200.,300.)).unwrap();let mut state=state(3);
        state.apply(pdf::Action::Jump(2));let view=Viewport::new(600.,700.,1.25);let layout=reader.layout(&state,view,999.).unwrap();
        assert_eq!(layout.pages.len(),1);assert_eq!(layout.pages[0].page,1);near(layout.pages[0].top,200.);near(layout.pages[0].left,200.);
        assert!(layout.pages[0].estimated_size);assert!(reader.set_page_size(1,Size::new(400.,200.)));
        assert!(!reader.layout(&state,view,0.).unwrap().pages[0].estimated_size);
        assert_eq!(reader.reset(MAX_DOCUMENT_PAGES+1,Size::new(200.,300.)),Err(GeometryError::TooManyPages));assert_eq!(reader.pages(),3);
        assert!(!reader.set_page_size(2,Size::new(f32::NAN,1.)));assert!(reader.offset_for_page(3,&state,view).is_none());
    }
    #[test]
    fn thumbnails_have_separate_geometry_and_cache_namespace() {
        let mut reader=Reader::new();reader.reset(30,Size::new(600.,800.)).unwrap();reader.set_mode(Mode::Continuous);let state=state(30);
        let full=reader.layout(&state,Viewport::new(900.,600.,1.75),1600.).unwrap();
        let thumbs=reader.thumbnail_layout(&state,Viewport::new(150.,500.,1.75),500.,160).unwrap();assert!(thumbs.pages.len()<=6);
        assert!(thumbs.pages.iter().all(|p|p.key.kind==Kind::Thumbnail && p.key.edge==160 && (p.size.width-150.*THUMBNAIL_PAPER_FRACTION).abs()<0.01));
        assert_eq!(reader.layout(&state,Viewport::new(900.,600.,1.75),1600.).unwrap(),full);
        assert!(reader.thumbnail_layout(&state,Viewport::new(150.,500.,1.),0.,501).is_none());
    }
    #[test]
    fn thumbnail_captions_have_their_own_space_without_changing_document_geometry() {
        let mut reader=Reader::new();reader.reset(3,Size::new(600.,800.)).unwrap();reader.set_mode(Mode::Continuous);
        let state=state(3);let view=Viewport::new(150.,500.,1.75);
        let full=reader.layout(&state,view,0.).unwrap();
        let thumbs=reader.thumbnail_layout(&state,view,0.,160).unwrap();
        for pair in thumbs.pages.windows(2) {
            near(pair[1].top-pair[0].top-pair[0].size.height,THUMBNAIL_CAPTION_HEIGHT+thumbs.gap);
        }
        let last=thumbs.pages.last().unwrap();
        assert!(thumbs.content_height>=last.top+last.size.height+THUMBNAIL_CAPTION_HEIGHT);
        assert_eq!(reader.layout(&state,view,0.).unwrap(),full);
        let y=reader.thumbnail_offset_for_page(2,&state,view).unwrap();
        assert!(reader.thumbnail_layout(&state,view,y,160).unwrap().pages.iter().any(|p|p.page==2));
    }
    #[test]
    fn lru_coverage_actual_byte_accounting_and_explicit_drop_values() {
        let mut cache=Cache::new(2,100);let a=begin(&mut cache,key(0,1000),40);assert!(cache.complete(a,"a",40,|n|n==40).accepted);
        let b=begin(&mut cache,key(1,1000),40);assert!(cache.complete(b,"b",40,|n|n==80).accepted);
        assert_eq!(cache.begin(key(0,500),1),Begin::Hit);assert_eq!(cache.get_covering(&key(0,500)).map(|(k,v)|(k.edge,*v)),Some((1000,"a")));
        let c=begin(&mut cache,key(2,1000),30);let stored=cache.complete(c,"c",50,|n|n==90);assert!(stored.accepted);assert_eq!(stored.evicted,vec!["b"]);
        assert_eq!((cache.len(),cache.bytes()),(2,90));let mut removed=cache.reset();removed.sort();assert_eq!(removed,vec!["a","c"]);assert_eq!(cache.bytes(),0);
    }
    #[test]
    fn a_compact_page_can_replace_an_oversized_raster_as_the_detail_backing() {
        let mut cache = Cache::new(8, 1000);
        let large_key = key(1, 1900);
        let large = begin(&mut cache, large_key, 700);
        assert!(cache.complete(large, 1900, 700, |_| true).accepted);

        let compact_key = key(1, 800);
        let Begin::Start(compact) = cache.begin_with_cache_limit(compact_key, 100, 1200) else {
            panic!("large raster must not prevent creating the compact backing");
        };
        assert_eq!(cache.get_best(&large_key).map(|(_, value)| *value), Some(1900));
        assert!(cache.complete(compact, 800, 100, |_| true).accepted);
        assert_eq!(cache.get_covering(&key(1, 1)).map(|(_, value)| *value), Some(800));

        let mut detail_key = key(1, 1000);
        detail_key.tile = Some(pdf::Tile { column: 0, row: 0, columns: 2, rows: 2, column_span: 1, row_span: 1 });
        let detail = begin(&mut cache, detail_key, 650);
        let completed = cache.complete(detail, 1000, 650, |_| true);
        assert!(completed.accepted);
        assert_eq!(completed.evicted, vec![1900]);
        assert_eq!(cache.get_best(&large_key).map(|(_, value)| *value), Some(800));
    }

    #[test]
    fn retrying_quality_keeps_the_sharpest_existing_page_and_its_thumbnail() {
        let mut cache = Cache::new(8, 1000);
        let thumbnail = Key { kind: Kind::Thumbnail, ..key(1, 160) };
        for (image, requested) in [(480, key(1, 480)), (1200, key(1, 1200)), (160, thumbnail)] {
            let ticket = begin(&mut cache, requested, 100);
            assert!(cache.complete(ticket, image, 100, |_| true).accepted);
        }
        let target = key(1, 1800);
        let ticket = begin(&mut cache, target, 100);
        assert!(cache.fail(ticket, Reason::Failed));
        cache.retry_failures();
        assert_eq!(cache.get_best(&target).map(|(_, value)| *value), Some(1200));
        assert_eq!(cache.get(&thumbnail), Some(&160));
        assert_eq!(cache.bytes(), 300);
        assert!(matches!(cache.begin(target, 100), Begin::Start(_)));
    }

    #[test]
    fn failed_shared_admission_is_atomic_and_does_not_retry_on_next_frame() {
        let mut cache=Cache::new(1,100);let a=begin(&mut cache,key(0,500),60);cache.complete(a,"old",60,|_|true);
        let b=begin(&mut cache,key(1,500),60);let rejected=cache.complete(b,"new",70,|n|{assert_eq!(n,70);false});
        assert!(!rejected.accepted);assert_eq!(rejected.rejected,Some("new"));assert!(rejected.evicted.is_empty());assert_eq!(cache.get(&key(0,500)),Some(&"old"));assert_eq!(cache.bytes(),60);
        assert_eq!(cache.begin(key(1,500),60),Begin::Blocked(Reason::Budget));assert!(cache.retry(&key(1,500)));
        assert!(matches!(cache.begin(key(1,500),60),Begin::Start(_)));
    }
    #[test]
    fn cancelled_reset_and_out_of_order_results_do_not_revoke_new_work() {
        let mut cache=Cache::new(3,100);let old=begin(&mut cache,key(0,500),20);assert!(cache.cancel(old));
        assert_eq!(cache.begin(key(0,500),20),Begin::Blocked(Reason::Cancelled));cache.reset();
        let current=begin(&mut cache,key(0,500),20);let stale=cache.complete(old,"stale",20,|_|panic!("stale must not reach ledger"));
        assert_eq!(stale.reason,Some(Reason::Stale));assert_eq!(stale.rejected,Some("stale"));assert_eq!(cache.pending(),Some(current));
        assert!(!cache.cancel(old));assert!(cache.complete(current,"current",20,|_|true).accepted);
    }
    #[test]
    fn blocked_history_is_bounded_without_eviction_driven_retry_loops() {
        let mut cache=Cache::<()>::new(1,10);
        for page in 0..MAX_BLOCKED_KEYS as u32+1 { assert!(matches!(cache.begin(key(page,500),11),Begin::Blocked(_))); }
        assert_eq!(cache.blocked_len(),MAX_BLOCKED_KEYS);assert!(cache.admission_paused());
        assert_eq!(cache.begin(key(999,500),1),Begin::Blocked(Reason::Paused));
        assert_eq!(cache.begin(key(0,500),1),Begin::Blocked(Reason::Budget));assert!(cache.retry(&key(0,500)));assert!(!cache.admission_paused());
        let ticket=begin(&mut cache,key(0,500),1);assert!(cache.fail(ticket,Reason::Failed));
        assert_eq!(cache.begin(key(0,500),1),Begin::Blocked(Reason::Failed));
    }
    #[test]
    fn explicit_thumbnail_reveal_uses_mixed_page_geometry_and_clamps_the_last_page() {
        let mut reader=Reader::new();reader.reset(8,Size::new(612.,792.)).unwrap();
        reader.set_page_size(6,Size::new(1200.,600.));
        let mut state=pdf::State::default();state.set_pages(8);
        for dpi in [1.,1.75,2.] {
            let viewport=Viewport::new(82.,360.,dpi);
            let y=reader.thumbnail_offset_for_page(6,&state,viewport).unwrap();
            let layout=reader.thumbnail_layout(&state,viewport,y,160).unwrap();
            assert!(layout.pages.iter().any(|p|p.page==6));
            assert!(layout.pages.iter().any(|p|p.page==7));
            assert!(y>=0. && y<=layout.content_height-viewport.height+0.1);
        }
        state.apply(pdf::Action::RotateClockwise);
        let viewport=Viewport::new(82.,360.,1.75);
        let y=reader.thumbnail_offset_for_page(7,&state,viewport).unwrap();
        assert!(reader.thumbnail_layout(&state,viewport,y,160).unwrap().pages.iter().any(|p|p.page==7));
        assert_eq!(reader.thumbnail_offset_for_page(8,&state,viewport),None);
    }
}
