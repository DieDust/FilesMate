//! Shared PDF host controller. Owners bind exact document identity/version,
//! admit foreground replies and route background replies here before their
//! ordinary foreground gate. No timer, polling loop, thread or Runtime is added.
use super::pdf_reader::{CACHE_BYTES, CACHE_ENTRIES, Completion, Measurement, Surface};
use super::pdf_navigation::{Anchor, ReadingKey};
use fm_application::{
    PdfPreviewOptions, PreviewPixels, Runtime, Session,
    preview_model::{pdf, pdf_reader as model},
};
use fm_contracts::{Cancel, Lane, LocatedFile, Ticket as RuntimeTicket};
use gpui::{App, RenderImage};
use std::{collections::BTreeSet, path::PathBuf, sync::Arc};

pub(crate) type Acceptance = Completion;
pub(crate) const THUMBNAIL_EDGE: u32 = 160;

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    pub body: model::Layout,
    pub thumbnails: Option<model::Layout>,
    pub tiles: Vec<TileBox>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TileBox {
    pub key: model::Key,
    pub left: f32,
    pub top: f32,
    pub size: pdf::Size,
}

impl TileBox {
    pub fn for_page(page: &model::PageBox, key: model::Key) -> Self {
        let [left, top, right, bottom] = key.tile.expect("page region").bounds();
        Self {
            key,
            left: left * page.size.width,
            top: top * page.size.height,
            size: pdf::Size::new((right - left) * page.size.width, (bottom - top) * page.size.height),
        }
    }
}

const LOOKAHEAD_EDGE: u32 = 640;
const RASTER_HEADROOM: usize = 256 * 1024;
const NEXT_PAGE_VIEW_FRACTION: f32 = 0.55;

fn tile_region(page: &model::PageBox, viewport: pdf::Viewport, x: f32, y: f32, height: f32) -> Option<TileBox> {
    // Snap one slightly overscanned rectangle to a stable page grid. Small
    // scroll deltas can reuse it, and the viewport receives one complete raster.
    let axis = |length: f32, offset: f32, extent: f32, view: f32| {
        let step = (extent / 10.).max(96. / viewport.scale);
        let count = (length / step).ceil().clamp(1., f32::from(pdf::Tile::MAX_COUNT)) as u16;
        let step = length / f32::from(count);
        let margin = view * 0.06;
        let first = ((offset - margin) / step).floor().clamp(0., f32::from(count - 1)) as u16;
        let end = ((offset + view + margin) / step).ceil()
            .clamp(f32::from(first + 1), f32::from(count)) as u16;
        (first, count, end - first)
    };
    let (column, columns, column_span) = axis(page.size.width, x - page.left, viewport.width, viewport.width);
    let (row, rows, row_span) = axis(page.size.height, y - page.top, viewport.height, height);
    let tile = pdf::Tile { column, row, columns, rows, column_span, row_span };
    tile.valid().then(|| TileBox::for_page(page, model::Key { tile: Some(tile), ..page.key }))
}
#[derive(Debug)]
pub(crate) enum Schedule {
    Idle,
    Pending,
    Unbound,
    Started {
        ticket: RuntimeTicket,
        key: model::Key,
    },
    Failed {
        key: model::Key,
        error: String,
    },
}
#[derive(Clone)]
struct Binding {
    file: LocatedFile,
    version: u64,
}
struct Pending {
    model: model::Ticket,
    runtime: RuntimeTicket,
    key: model::Key,
    cancel: Cancel,
    version: u64,
    spare: bool,
}
#[derive(Clone, Copy)]
struct Candidate {
    key: model::Key,
    estimated_bytes: usize,
    max_cached_edge: u32,
    spare: bool,
}
impl Candidate {
    fn accepts(&self, key: model::Key) -> bool {
        key.covers(self.key) && key.edge <= self.max_cached_edge
    }
}


pub(crate) struct Controller {
    pub surface: Surface,
    pub reader: model::Reader,
    session: Session,
    binding: Option<Binding>,
    pending: Option<Pending>,
    body: Option<Measurement>,
    thumb: Option<Measurement>,
    thumbnails: bool,
    latest: Option<Plan>,
    candidates: Vec<Candidate>,
    lookahead: bool,
    speculative_misses:BTreeSet<model::Key>,
    // At most the raster cache's entry count; defer mixed-page geometry discovered
    // by speculative results until the page is actually an on-screen candidate.
    deferred_sizes:std::collections::VecDeque<(u32,pdf::Size)>,
    // Speculative jobs get one attempt per plan. Visible jobs can recover
    // evicted pixels because their combined requests fit the cache budget.
    attempted: BTreeSet<model::Key>,
    retry_cancelled_page: Option<u32>,
    retry_cancelled_key: Option<model::Key>,
    jump_target: Option<Jump>,
    explicit_position: Option<(u32, f32)>,
    last_focus: Option<u32>,
    thumbnail_reveal: Option<u32>,
    reveal_selected_thumbnail: bool,
    pending_anchor: Option<Anchor>,
    visible_anchor: Option<Anchor>,
    reading_mode: model::Mode,
    layout_revision: u64,
}

#[derive(Clone, Copy)]
struct Jump { page: u32, bottom: bool }

impl Controller {
    /// The caller supplies a globally unique Session ID, distinct from its
    /// foreground Session and every other popup/Inspector controller.
    pub fn new(session_id: u64) -> Self {
        Self {
            surface: Surface::default(),
            reader: model::Reader::new(),
            session: Session::new(session_id, PathBuf::new()),
            binding: None,
            pending: None,
            body: None,
            thumb: None,
            thumbnails: false,
            latest: None,
            candidates: Vec::new(),
            attempted: BTreeSet::new(),
            lookahead:false,speculative_misses:BTreeSet::new(),deferred_sizes:Default::default(),
            retry_cancelled_page: None,
            retry_cancelled_key: None,
            jump_target: None,
            explicit_position: None,
            last_focus: None,
            thumbnail_reveal: None,
            reveal_selected_thumbnail: false,
            pending_anchor: None,
            visible_anchor: None,
            reading_mode: model::Mode::Continuous,
            layout_revision: 0,
        }
    }
    /// Only the independent popup opts in; the narrow Inspector keeps its own policy.
    pub fn with_lookahead(mut self)->Self {self.lookahead=true;self}
    pub fn speculative(&self)->bool {self.pending.as_ref().is_some_and(|p|p.spare)}
    pub fn mode(&self) -> model::Mode {
        self.reader.mode()
    }
    pub fn thumbnails_enabled(&self) -> bool {
        self.thumbnails
    }
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub fn pending(&self) -> Option<(RuntimeTicket, model::Key)> {
        self.pending.as_ref().map(|p| (p.runtime, p.key))
    }
    pub fn waiting_for_page(&mut self, page: u32, rotation: u16) -> bool {
        let key = model::Key { page, rotation, edge: 1, kind: model::Kind::Full, tile: None };
        self.pending.as_ref().is_some_and(|p| !p.spare && p.key.covers(key))
            && self.surface.images.best(&key).is_none()
            && self.surface.images.best(&model::Key { kind: model::Kind::Thumbnail, ..key }).is_none()
    }
    pub fn measurement(&self, kind: model::Kind) -> Option<Measurement> {
        match kind {
            model::Kind::Full => self.body,
            model::Kind::Thumbnail => self.thumb,
        }
    }
    /// The owner provides its exact identity/version epoch, including changes at
    /// the same path. This method performs no filesystem reads or hashing.
    pub fn bind(
        &mut self,
        file: &LocatedFile,
        version: u64,
        retain: impl FnOnce(usize) -> bool,
        cx: &mut App,
    ) -> bool {
        if self
            .binding
            .as_ref()
            .is_some_and(|b| b.file == *file && b.version == version)
        {
            return false;
        }
        self.reset(retain, cx);
        self.session.directory = file.path.parent().unwrap_or(&file.path).to_path_buf();
        self.binding = Some(Binding {
            file: file.clone(),
            version,
        });
        true
    }
    /// Owners must also invoke this from on_release while App is available.
    /// retain(0) means zero cache bytes; the owner still charges non-image data.
    pub fn reset(&mut self, retain: impl FnOnce(usize) -> bool, cx: &mut App) -> bool {
        self.cancel_pending_inner();
        self.session.cancel(Lane::Preview);
        self.binding = None;
        self.reader = model::Reader::new();
        self.body = None;
        self.thumb = None;
        self.thumbnails = false;
        self.latest = None;
        self.candidates.clear();
        self.attempted.clear();self.speculative_misses.clear();self.deferred_sizes.clear();
        self.retry_cancelled_page = None;
        self.retry_cancelled_key = None;
        self.jump_target = None;
        self.explicit_position = None;
        self.last_focus = None;
        self.thumbnail_reveal=None;self.reveal_selected_thumbnail=false;self.pending_anchor=None;
        self.visible_anchor = None;
        self.reading_mode = model::Mode::Continuous;
        self.layout_revision = 0;
        self.surface.reset(retain, cx)
    }
    /// Hide/suspend reading without discarding cached images or reading mode.
    /// A later visible plan may retry the one explicitly cancelled key once.
    pub fn cancel(&mut self) {
        self.explicit_cancel();
        self.session.cancel(Lane::Preview);
        self.latest = None;
        self.candidates.clear();
    }
    fn cancel_pending_inner(&mut self) -> Option<model::Key> {
        let pending = self.pending.take()?;
        pending.cancel.cancel();
        self.session.cancel(Lane::Preview);
        if pending.spare {self.surface.images.supersede(pending.model);}
        else {self.surface.images.cancel(pending.model);}
        Some(pending.key)
    }
    /// Only an obsolete viewport request is abandoned without a terminal page
    /// marker. Its worker is still cancelled and late results cannot match the
    /// removed Runtime ticket. Explicit owner/user cancellation uses the separate
    /// cancel_pending path and retains its one-retry policy.
    fn supersede_pending(&mut self) {
        let Some(pending) = self.pending.take() else { return; };
        pending.cancel.cancel();
        self.session.cancel(Lane::Preview);
        self.surface.images.supersede(pending.model);
        self.attempted.remove(&pending.key);
    }

    pub fn refresh_rasters(&mut self) {
        self.supersede_pending();
        self.attempted.clear();
        self.speculative_misses.clear();
        self.surface.images.retry_failures();
    }
    /// Explicit foreground navigation/suspension. Cancels the old request while
    /// preserving cache/mode and permits its Cancelled key one later retry.
    pub fn cancel_pending(&mut self) -> Option<model::Key> {
        let key = self.cancel_pending_inner();
        if let Some(key) = key {
            self.attempted.remove(&key);
            self.retry_cancelled_key = Some(key);
        }
        key
    }
    fn explicit_cancel(&mut self) {
        self.cancel_pending();
    }
    pub fn set_mode(&mut self, mode: model::Mode) -> bool {
        let anchor = self.reading_anchor();
        if !self.reader.set_mode(mode) {
            return false;
        }
        if mode != model::Mode::Overview { self.reading_mode = mode; }
        self.explicit_cancel();
        self.clear_navigation();
        self.pending_anchor = anchor;
        self.layout_revision = self.layout_revision.wrapping_add(1);
        self.latest = None;
        self.candidates.clear();
        true
    }
    pub fn reading_mode(&self) -> model::Mode { self.reading_mode }
    pub fn layout_revision(&self) -> u64 { self.layout_revision }
    pub fn reading_anchor(&self) -> Option<Anchor> {
        self.pending_anchor.or(self.visible_anchor)
    }
    pub fn restore_anchor(&mut self, anchor: Anchor) {
        self.clear_navigation();
        self.pending_anchor = Some(anchor);
        self.thumbnail_reveal = Some(anchor.page);
    }
    pub fn user_scrolled(&self, measurement: Measurement) -> bool {
        self.pending_anchor.is_none() && self.jump_target.is_none()
            && self.body.is_some_and(|old| old.viewport == measurement.viewport
                && (old.offset.y - measurement.offset.y).abs() > 0.5)
    }
    fn clear_navigation(&mut self) {
        self.jump_target = None;
        self.explicit_position = None;
        self.pending_anchor = None;
    }
    pub fn reading_key(&mut self, key: ReadingKey) -> Option<pdf::Action> {
        if let ReadingKey::Pdf(action) = key { return Some(action); }
        if let ReadingKey::Screen(direction) = key {
            if self.mode() == model::Mode::Single {
                return Some(if direction < 0. { pdf::Action::Prev } else { pdf::Action::Next });
            }
        }
        if let (Some(body), Some(plan)) = (self.body, &self.latest) {
            let height = body.viewport.height;
            let delta = match key {
                ReadingKey::Line(direction) => direction * 32.,
                ReadingKey::Screen(direction) => direction * height * 0.875,
                ReadingKey::Pdf(_) => unreachable!(),
            };
            let mut offset = self.surface.offset(model::Kind::Full);
            offset.y = (offset.y + delta).clamp(0., (plan.body.content_height - height).max(0.));
            self.clear_navigation();
            self.surface.set_offset(model::Kind::Full, offset);
        }
        None
    }
    pub fn set_thumbnails(&mut self,enabled:bool) {if self.thumbnails!=enabled {self.toggle_thumbnails();}}
    pub fn toggle_thumbnails(&mut self) -> bool {
        self.thumbnails = !self.thumbnails;
        self.reveal_selected_thumbnail=self.thumbnails;
        self.explicit_cancel();
        self.latest = None;
        self.candidates.clear();
        self.thumbnails
    }
    /// Deferred measurement callbacks must first check the owner's captured
    /// identity/epoch. Returns true only for changed valid logical geometry.
    pub fn set_measurement(&mut self, kind: model::Kind, measurement: Measurement) -> bool {
        if !valid_measurement(measurement) {
            return false;
        }
        if kind == model::Kind::Full && self.pending_anchor.is_none() && self.jump_target.is_none()
            && self.body.is_some_and(|old| (old.viewport.width - measurement.viewport.width).abs() > 0.5
                || (old.viewport.height - measurement.viewport.height).abs() > 0.5)
        {
            self.pending_anchor = self.reading_anchor();
        }
        let slot = match kind {
            model::Kind::Full => &mut self.body,
            model::Kind::Thumbnail => &mut self.thumb,
        };
        if *slot == Some(measurement) {
            return false;
        }
        *slot = Some(measurement);
        self.latest = None;
        true
    }
    /// Owner applies its existing pdf::State page action first. This is an
    /// explicit navigation retry for one Cancelled full key, never Failed/Budget.
    pub fn jump(&mut self, page: u32, state: &pdf::State) -> bool {
        self.jump_to(page, false, state)
    }

    pub fn jump_to(&mut self, page: u32, bottom: bool, state: &pdf::State) -> bool {
        self.pending_anchor=None;
        if page >= self.reader.pages() {
            return false;
        }
        self.explicit_cancel();
        self.retry_cancelled_page = Some(page);
        self.jump_target = Some(Jump { page, bottom });
        self.explicit_position = None;
        self.thumbnail_reveal=Some(page);
        self.attempted
            .retain(|key| !(key.kind == model::Kind::Full && key.page == page));
        self.latest = None;
        if self.body.is_some() {
            let _ = self.plan(state);
        }
        true
    }
    /// Layout only; actual source rendering is scheduled separately by the owner
    /// from its existing event/render path. Cached geometry is never an image.
    pub fn plan(&mut self, state: &pdf::State) -> Option<Plan> {
        self.latest = None;
        self.candidates.clear();
        let mut body = self.body?;
        // Use the live handle between deferred measurements. Rewriting its offset
        // every paint cancels wheel easing and can discard the first input after a jump.
        if self.surface.body_scroll.bounds().size.width > gpui::px(0.) {
            body.offset = self.surface.offset(model::Kind::Full);
        }
        let mut repositioned = false;
        if let Some(anchor) = self.pending_anchor {
            if let Some(offset) = self.reader.offset_for_anchor(anchor.page, anchor.fraction, state, body.viewport) {
                self.clear_navigation();
                body.offset.y = offset;
                repositioned = true;
            }
        }
        let mut jumped = None;
        if let Some(Jump { page, bottom }) = self.jump_target {
            let offset = if bottom {
                Some(f32::MAX)
            } else if self.mode() == model::Mode::Single {
                Some(0.)
            } else {
                self.reader.offset_for_page(page, state, body.viewport)
            };
            if let Some(y) = offset {
                body.offset = pdf::Point::new(0., y);
                self.jump_target = None;
                jumped = Some(page);
                repositioned = true;
            }
        }
        let Some(mut body_layout) = self.reader.layout(state, body.viewport, body.offset.y) else {
            self.cancel_pending_inner();return None;
        };
        if self.lookahead && !self.deferred_sizes.is_empty() {
            let mut changed=false;
            let reader=&mut self.reader;
            self.deferred_sizes.retain(|(page,size)|{
                if !body_layout.pages.iter().any(|p|p.page==*page&&visible(p,body_layout.scroll_y,body.viewport.height)){return true;}
                if reader.page_size(*page)!=Some(*size){changed|=reader.set_page_size(*page,*size);}
                false
            });
            if changed {body_layout=self.reader.layout(state,body.viewport,body.offset.y)?;}
        }
        if repositioned {
            body.offset.y = body_layout.scroll_y;
            self.surface.set_offset(model::Kind::Full, body.offset);
            self.body = Some(body);
        }
        if let Some(page) = jumped {
            self.explicit_position = Some((page, body_layout.scroll_y));
        }
        // A short last page may be below the viewport's center at the limit.
        // Keep its number selected until the user actually moves the scroll handle.
        if let Some(page) = page_at_explicit_position(&mut self.explicit_position, body.offset.y) {
            body_layout.current_page=page;
        }
        if self.thumbnails {
            if self.last_focus!=Some(body_layout.current_page) {self.thumbnail_reveal=Some(body_layout.current_page);}
            if self.reveal_selected_thumbnail {self.thumbnail_reveal=Some(body_layout.current_page);self.reveal_selected_thumbnail=false;}
            if let (Some(page),Some(mut thumb))=(self.thumbnail_reveal,self.thumb) {
                if let Some(y)=self.reader.thumbnail_offset_for_page(page,state,thumb.viewport) {
                    thumb.offset=pdf::Point::new(0.,y);self.surface.set_offset(model::Kind::Thumbnail,thumb.offset);
                    self.thumb=Some(thumb);self.thumbnail_reveal=None;
                }
            }
        }
        let thumbnails = if self.thumbnails {
            self.thumb.and_then(|thumb| {
                self.reader
                    .thumbnail_layout(state, thumb.viewport, thumb.offset.y, THUMBNAIL_EDGE)
            })
        } else {
            None
        };
        // The thumbnail viewport can invalidate the raster plan before the body
        // reports its new size. Keep its reading position independently.
        if self.mode() != model::Mode::Overview {
            self.visible_anchor = Anchor::capture(&body_layout, body.viewport.height);
        }
        let ahead = (self.lookahead && matches!(self.mode(), model::Mode::Single | model::Mode::Continuous))
            .then(|| ahead_page(&body_layout, &self.reader, state, body.viewport)).flatten();
        let (tiles, candidates) = requests_with_ahead(
            &body_layout,
            thumbnails.as_ref().zip(self.thumb.map(|m| m.viewport.height)),
            body.viewport,
            body.offset.x,
            state.quality(),
            ahead,
        );
        let plan = Plan { body: body_layout, thumbnails, tiles };
        self.candidates = candidates;
        if self.lookahead {
            for c in self.candidates.iter().filter(|c| !c.spare) {
                if self.speculative_misses.remove(&c.key) {self.attempted.remove(&c.key);}
            }
        }
        let candidates = &self.candidates;
        self.speculative_misses.retain(|key| candidates.iter().any(|c|c.key==*key));
        self.attempted
            .retain(|key| candidates.iter().any(|c| c.key == *key));
        if self.last_focus != Some(plan.body.current_page) {
            // A wheel-navigation focus change may restore an LRU-evicted page
            // once. Existing Failed/Budget/Cancelled markers remain untouched.
            self.attempted.retain(|key| {
                !(key.kind == model::Kind::Full && key.page == plan.body.current_page)
            });
            self.last_focus = Some(plan.body.current_page);
        }
        // Finish a small prefetched page that became visible during its decode.
        // It remains useful as a backing even when the new plan requests a sharper raster.
        let keep_backing = self.pending.as_ref().is_some_and(|pending| {
            let key = pending.key;
            key.kind == model::Kind::Full && key.tile.is_none() && key.edge <= LOOKAHEAD_EDGE
                && self.candidates.iter().any(|c| !c.spare && c.key.kind == model::Kind::Full
                    && c.key.page == key.page && c.key.rotation == key.rotation)
        });
        if keep_backing {
            self.pending.as_mut().unwrap().spare = false;
        }
        let pending_displaced = self.pending.as_ref().is_some_and(|pending| {
            !keep_backing && !self.candidates.iter().any(|c| c.accepts(pending.key))
        });
        let thumbnail_yields = self.pending.as_ref().is_some_and(|p| p.key.kind == model::Kind::Thumbnail)
            && self.visible_raster_needed();
        if pending_displaced || thumbnail_yields {
            self.supersede_pending();
        }
        // Cancel speculative work even if it is still "nearby" whenever
        // a different unattempted visible raster needs the one decoder lane.
        if self.speculative() {
            let key=self.pending.as_ref().unwrap().key;
            if self.candidates.iter().any(|c| !c.spare && c.accepts(key)) {
                self.pending.as_mut().unwrap().spare=false;
            } else if self.visible_raster_needed() {
                self.supersede_pending();
            }
        }
        self.latest = Some(plan.clone());
        Some(plan)
    }
    fn visible_raster_needed(&mut self) -> bool {
        self.candidates.iter().any(|candidate| {
            !candidate.spare && candidate.key.kind == model::Kind::Full
                && !self.attempted.contains(&candidate.key)
                && self.surface.images.get_up_to(&candidate.key, candidate.max_cached_edge).is_none()
        })
    }
    /// Uses the last measured plan, exact bound file and one independent Session
    /// request. Runtime still owns its existing read lease/worker/Job/deadline.
    pub fn schedule(&mut self, runtime: &Runtime, file: &LocatedFile) -> Schedule {
        // Rapid thumb movement updates geometry and page number immediately.
        // Wait for a stable target before asking the decoder for its raster.
        if self.surface.scrubbing() { return Schedule::Idle; }
        let Some(binding) = self.binding.as_ref() else {
            return Schedule::Unbound;
        };
        if binding.file != *file {
            return Schedule::Unbound;
        }
        let version = binding.version;
        if self.pending.is_some() {
            return Schedule::Pending;
        }
        if self.latest.is_none() {
            return Schedule::Idle;
        }
        for candidate in self.candidates.clone() {
            let spare = candidate.spare;
            if self.attempted.contains(&candidate.key)
                && (spare || self.surface.images.get_up_to(&candidate.key, candidate.max_cached_edge).is_some())
            {
                continue;
            }
            if spare {
                if self.surface.images.get_up_to(&candidate.key, candidate.max_cached_edge).is_some() {
                    self.attempted.insert(candidate.key);
                    continue;
                }
                if !self.spare_fits(candidate.key,candidate.estimated_bytes) {continue;}
            }
            let mut begin = self
                .surface
                .images
                .begin_with_cache_limit(candidate.key, candidate.estimated_bytes, candidate.max_cached_edge);
            let explicit_retry = self.retry_cancelled_key == Some(candidate.key)
                || self.retry_cancelled_page.is_some_and(|page| {
                    candidate.key.kind == model::Kind::Full && candidate.key.page == page
                });
            if explicit_retry && begin == model::Begin::Blocked(model::Reason::Cancelled) {
                self.surface.images.retry(&candidate.key);
                begin = self
                    .surface
                    .images
                    .begin_with_cache_limit(candidate.key, candidate.estimated_bytes, candidate.max_cached_edge);
            }
            if explicit_retry && begin != model::Begin::Pending {
                self.retry_cancelled_key = None;
                self.retry_cancelled_page = None;
            }
            match begin {
                model::Begin::Hit | model::Begin::Blocked(_) => {
                    self.attempted.insert(candidate.key);
                }
                model::Begin::Pending => return Schedule::Pending,
                model::Begin::Start(model_ticket) => {
                    self.attempted.insert(candidate.key);
                    let (ticket, cancel) = self.session.begin(Lane::Preview);
                    self.pending = Some(Pending {
                        model: model_ticket,
                        runtime: ticket,
                        key: candidate.key,
                        cancel: cancel.clone(),
                        version,
                        spare,
                    });
                    let options = PdfPreviewOptions {
                        edge: candidate.key.edge,
                        rotation: candidate.key.rotation,
                        tile: candidate.key.tile,
                    };
                    if let Err(error) = runtime.preview_at_with_options(
                        file.clone(),
                        ticket,
                        cancel,
                        candidate.key.page,
                        options,
                    ) {
                        let pending = self.pending.take().unwrap();
                        pending.cancel.cancel();
                        self.session.cancel(Lane::Preview);
                        if spare {self.surface.images.supersede(pending.model);self.speculative_misses.insert(pending.key);continue;}
                        self.surface.images.fail(pending.model, model::Reason::Failed);
                        return Schedule::Failed {
                            key: candidate.key,
                            error,
                        };
                    }
                    return Schedule::Started {
                        ticket,
                        key: candidate.key,
                    };
                }
            }
        }
        Schedule::Idle
    }
    /// Touch this frame's visible entries last, so normal LRU discards stale
    /// images before them. Also protect a lower-resolution interim paint.
    fn spare_fits(&mut self,key:model::Key,additional:usize)->bool {
        let mut protected = BTreeSet::new();
        let mut reserved = 0usize;
        for c in self.candidates.iter().filter(|c| !c.spare) {
            if let Some((cached,image)) = self.surface.images.get_up_to(&c.key, c.max_cached_edge)
                .or_else(|| self.surface.images.best(&c.key))
                && cached != key
                && protected.insert(cached)
            {
                reserved = reserved.saturating_add(image.bytes);
            }
        }
        protected.len() < CACHE_ENTRIES && reserved.saturating_add(additional) <= CACHE_BYTES
    }
    pub fn matches(&self, ticket: RuntimeTicket) -> bool {
        self.pending.as_ref().is_some_and(|p| {
            p.runtime == ticket
                && ticket.lane == Lane::Preview
                && self.session.accepts(ticket)
                && !p.cancel.is_cancelled()
                && self
                    .binding
                    .as_ref()
                    .is_some_and(|b| b.version == p.version)
        })
    }
    /// Background result admission never writes the owner's ordinary selected
    /// file data model. Pixels move into the only persistent image cache owner.
    #[allow(clippy::too_many_arguments)]
    pub fn accept(
        &mut self,
        ticket: RuntimeTicket,
        pixels: Option<PreviewPixels>,
        pages: Option<u32>,
        page: u32,
        native_dip: Option<(f32, f32)>,
        retain: impl FnOnce(usize) -> bool,
        cx: &mut App,
    ) -> Acceptance {
        if !self.matches(ticket) {
            return rejected(model::Reason::Stale);
        }
        let pending = self.pending.take().unwrap();
        if pending.spare && !pixels.as_ref().is_some_and(|v| self.spare_fits(pending.key,v.bgra.capacity())
            && pages==Some(self.reader.pages()) && valid_pixels(v,pending.key) && native_dip.is_some_and(|(w,h)|valid_metadata(pending.key,pages.unwrap_or(0),page,w,h))) {
            self.surface.images.supersede(pending.model);self.speculative_misses.insert(pending.key);return rejected(model::Reason::Stale);
        }
        let Some(pixels) = pixels else {
            self.surface
                .images
                .fail(pending.model, model::Reason::Failed);
            return rejected(model::Reason::Failed);
        };
        if !valid_pixels(&pixels, pending.key)
            || (!pending.spare && !self.geometry(pending.key, pages.unwrap_or(0), page, native_dip))
        {
            self.surface
                .images
                .fail(pending.model, model::Reason::Failed);
            return invalid();
        }
        self.protect_visible();
        let completion = self
            .surface
            .images
            .complete(pending.model, pixels, retain, cx);
        // A refusal of optional work must not poison a later visible request.
        if pending.spare {
            if !completion.accepted {self.surface.images.retry(&pending.key);self.speculative_misses.insert(pending.key);}
            else if let Some((w,h))=native_dip {
                let size=pdf::Size::new(w,h);
                if self.reader.page_size(page)!=Some(size) {
                    self.deferred_sizes.retain(|(p,_)|*p!=page);
                    if self.deferred_sizes.len()>=super::pdf_reader::CACHE_ENTRIES {self.deferred_sizes.pop_front();}
                    self.deferred_sizes.push_back((page,size));
                }
            }
        }
        if self.lookahead && !pending.spare && completion.accepted {
            // A newly admitted visible raster may have evicted an earlier
            // neighbour. Reconsider the bounded (<=2) tail once, not per paint.
            for c in self.candidates.iter().filter(|c| c.spare) {
                if !self.speculative_misses.contains(&c.key) {self.attempted.remove(&c.key);}
            }
        }
        self.latest = None;
        completion
    }
    /// The owner has already applied its foreground identity/Session gate.
    /// No BGRA clone and no persistent self.image may remain after this move.
    #[allow(clippy::too_many_arguments)]
    pub fn admit_foreground(
        &mut self,
        key: model::Key,
        pixels: PreviewPixels,
        pages: u32,
        page: u32,
        native_dip: Option<(f32, f32)>,
        retain: impl FnOnce(usize) -> bool,
        cx: &mut App,
    ) -> Acceptance {
        if self.binding.is_none() {
            return rejected(model::Reason::Stale);
        }
        if !valid_pixels(&pixels, key) || !self.geometry(key, pages, page, native_dip) {
            return invalid();
        }
        self.cancel_pending();
        let begin = self.seed_begin(key, pixels.bgra.capacity());
        let completion = match begin {
            model::Begin::Start(ticket) => self.surface.images.complete(ticket, pixels, retain, cx),
            model::Begin::Hit => {
                if retain(self.surface.images.bytes()) {
                    accepted_hit()
                } else {
                    rejected(model::Reason::Budget)
                }
            }
            model::Begin::Blocked(reason) => rejected(reason),
            model::Begin::Pending => rejected(model::Reason::Stale),
        };
        self.latest = None;
        completion
    }
    #[allow(clippy::too_many_arguments)]
    pub fn seed_image(
        &mut self,
        key: model::Key,
        image: Arc<RenderImage>,
        width: u32,
        height: u32,
        cost: usize,
        pages: u32,
        page: u32,
        native_dip: Option<(f32, f32)>,
        retain: impl FnOnce(usize) -> bool,
        cx: &mut App,
    ) -> Acceptance {
        if self.binding.is_none() {
            retire(image, cx);
            return rejected(model::Reason::Stale);
        }
        if !self.geometry(key, pages, page, native_dip) || width.max(height) > key.edge {
            retire(image, cx);
            return invalid();
        }
        self.cancel_pending();
        let begin = self.seed_begin(key, cost);
        let completion = match begin {
            model::Begin::Start(ticket) => self
                .surface
                .images
                .complete_image(ticket, image, width, height, cost, retain, cx),
            other => {
                retire(image, cx);
                match other {
                    model::Begin::Hit => {
                        if retain(self.surface.images.bytes()) {
                            accepted_hit()
                        } else {
                            rejected(model::Reason::Budget)
                        }
                    }
                    model::Begin::Blocked(reason) => rejected(reason),
                    _ => rejected(model::Reason::Stale),
                }
            }
        };
        self.latest = None;
        completion
    }
    fn seed_begin(&mut self, key: model::Key, bytes: usize) -> model::Begin {
        let mut begin = self.surface.images.begin(key, bytes);
        // A real, owner-admitted foreground raster already exists. Clearing only
        // its Cancelled marker does not start a retry or a second decode.
        if begin == model::Begin::Blocked(model::Reason::Cancelled) {
            self.surface.images.retry(&key);
            begin = self.surface.images.begin(key, bytes);
        }
        self.attempted.insert(key);
        begin
    }
    fn geometry(
        &mut self,
        key: model::Key,
        pages: u32,
        page: u32,
        native: Option<(f32, f32)>,
    ) -> bool {
        let Some((width, height)) = native else {
            return false;
        };
        if !valid_metadata(key, pages, page, width, height) {
            return false;
        }
        let size = pdf::Size::new(width, height);
        if self.reader.pages() == 0 {
            let mode = self.reader.mode();
            if self.reader.reset(pages, size).is_err() {
                return false;
            }
            self.reader.set_mode(mode);
        } else if self.reader.pages() != pages {
            return false;
        }
        let old_size = self.reader.page_size(page);
        let position = self.reading_anchor();
        self.reader.set_page_size(page, size);
        if self.mode().continuous() && old_size != Some(size) {
            if let Some((selected, _)) = self.explicit_position.filter(|(selected, _)| page <= *selected) {
                self.jump_target = Some(Jump { page: selected, bottom: false });
            } else if position.is_some_and(|anchor| page <= anchor.page) {
                self.pending_anchor = position;
            }
        }
        true
    }
    fn protect_visible(&mut self) {
        // Keep planned rasters ahead of stale tiles in the LRU, with the
        // visible body last so it survives even if the next page cannot fit.
        for candidate in self.candidates.iter().rev() {
            if self.surface.images.get_up_to(&candidate.key, candidate.max_cached_edge).is_none() {
                let _ = self.surface.images.best(&candidate.key);
            }
        }
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        self.cancel_pending_inner();
        self.session.cancel(Lane::Preview);
    }
}

fn page_at_explicit_position(position: &mut Option<(u32, f32)>, offset: f32) -> Option<u32> {
    match *position {
        Some((page, expected)) if (offset - expected).abs() <= 0.75 => Some(page),
        _ => {
            *position = None;
            None
        }
    }
}
fn rejected(reason: model::Reason) -> Completion {
    Completion {
        accepted: false,
        evicted: 0,
        invalid_pixels: false,
        reason: Some(reason),
    }
}
fn accepted_hit() -> Completion {
    Completion {
        accepted: true,
        evicted: 0,
        invalid_pixels: false,
        reason: None,
    }
}
fn invalid() -> Completion {
    Completion {
        accepted: false,
        evicted: 0,
        invalid_pixels: true,
        reason: Some(model::Reason::Failed),
    }
}
fn retire(image: Arc<RenderImage>, cx: &mut App) {
    App::defer(cx, move |cx| {
        cx.drop_image(image, None);
    });
}
fn valid_measurement(measurement: Measurement) -> bool {
    let view = measurement.viewport;
    view.width.is_finite()
        && view.height.is_finite()
        && view.width > 0.
        && view.height > 0.
        && view.width <= 1_000_000.
        && view.height <= 1_000_000.
        && view.scale.is_finite()
        && view.scale > 0.
        && measurement.offset.x.is_finite()
        && measurement.offset.y.is_finite()
        && measurement.offset.x >= 0.
        && measurement.offset.y >= 0.
}
fn valid_metadata(key: model::Key, pages: u32, page: u32, width: f32, height: f32) -> bool {
    key.valid()
        && key.page == page
        && pages > 0
        && pages <= model::MAX_DOCUMENT_PAGES
        && page < pages
        && width.is_finite()
        && height.is_finite()
        && width > 0.
        && height > 0.
        && width <= 1_000_000.
        && height <= 1_000_000.
}
fn valid_pixels(pixels: &PreviewPixels, key: model::Key) -> bool {
    let area = u64::from(pixels.width) * u64::from(pixels.height);
    pixels.width > 0
        && pixels.height > 0
        && pixels.width.max(pixels.height) <= key.edge
        && area <= pdf::MAX_RENDER_PIXELS
        && pixels.bgra.len() as u64 == area * 4
}
fn visible(page: &model::PageBox, scroll: f32, viewport_height: f32) -> bool {
    page.top + page.size.height > scroll && page.top < scroll + viewport_height
}
fn candidate(page: &model::PageBox) -> Candidate {
    candidate_for(page.key, page.size)
}

fn candidate_for(key: model::Key, size: pdf::Size) -> Candidate {
    let edge = f64::from(key.edge);
    let aspect = f64::from(size.width) / f64::from(size.height);
    let other = if aspect >= 1. {
        edge / aspect
    } else {
        edge * aspect
    };
    Candidate {
        key,
        estimated_bytes: (edge * other.ceil().max(1.)).min(pdf::MAX_RENDER_PIXELS as f64) as usize * 4,
        max_cached_edge: pdf::MAX_RENDER_EDGE,
        spare: false,
    }
}
fn ahead_page(layout: &model::Layout, reader: &model::Reader, state: &pdf::State, viewport: pdf::Viewport)
    -> Option<model::PageBox>
{
    if layout.window_limited { return None; }
    let page = layout.current_page.checked_add(1)?;
    if reader.mode() == model::Mode::Single {
        return reader.single_page_box(page, state, viewport);
    }
    layout.pages.iter().copied().find(|next| {
        next.page == page && !visible(next, layout.scroll_y, viewport.height)
    })
}
#[cfg(test)]
fn requests(
    body: &model::Layout,
    thumbnails: Option<(&model::Layout, f32)>,
    viewport: pdf::Viewport,
    x: f32,
    quality: pdf::Quality,
) -> (Vec<TileBox>, Vec<Candidate>) {
    requests_with_ahead(body, thumbnails, viewport, x, quality, None)
}

fn requests_with_ahead(
    body: &model::Layout,
    thumbnails: Option<(&model::Layout, f32)>,
    viewport: pdf::Viewport,
    x: f32,
    quality: pdf::Quality,
    ahead: Option<model::PageBox>,
) -> (Vec<TileBox>, Vec<Candidate>) {
    let center = body.scroll_y + viewport.height * 0.5;
    let mut pages: Vec<_> = body.pages.iter().filter(|page| {
        visible(page, body.scroll_y, viewport.height)
            && page.left + page.size.width > x && page.left < x + viewport.width
    }).collect();
    pages.sort_by_key(|page| page.page != body.current_page);
    let rail: Vec<_> = thumbnails.into_iter().flat_map(|(layout, height)| {
        layout.pages.iter().filter(move |page| visible(page, layout.scroll_y, height)).map(candidate)
    }).collect();
    if pages.is_empty() || pages[0].key.kind == model::Kind::Thumbnail {
        return (Vec::new(), pages.into_iter().map(candidate).chain(rail).collect());
    }

    let mut pages: Vec<_> = pages.into_iter().map(|page| (page, false)).collect();
    pages.extend(ahead.as_ref().map(|page| (page, true)));
    let thumbnail_bytes = rail.iter().map(|item| item.estimated_bytes).sum::<usize>();
    let available = CACHE_BYTES.saturating_sub(thumbnail_bytes + RASTER_HEADROOM);
    let full_bytes = pages.iter().map(|(page, _)| {
        let size = if page.estimated_size { pdf::Size::new(1., 1.) } else { page.size };
        candidate_for(page.key, size).estimated_bytes
    }).sum::<usize>();
    let use_tiles = full_bytes > available || pages.iter().any(|(page, _)| page.painting.limited);
    if !use_tiles {
        // Both the visible page and next page fit at the requested density.
        let direct = pages.into_iter().map(|(page, spare)| {
            let mut request = candidate(page);
            request.max_cached_edge = request.key.edge;
            request.spare = spare;
            request
        });
        return (Vec::new(), direct.chain(rail).collect());
    }

    let regions: Vec<_> = pages.iter().map(|(page, spare)| {
        let lead = viewport.height * NEXT_PAGE_VIEW_FRACTION;
        let y = body.scroll_y.max(page.top);
        let height = if *spare { lead } else { (body.scroll_y + viewport.height - y).max(lead) };
        let x = x.min((page.left + page.size.width - viewport.width).max(0.));
        tile_region(page, viewport, x, y, height)
    }).collect();

    let (base_edge, reuse_edge) = if pages.len() == 1 { (800, 1200) } else { (640, 800) };
    let backings: Vec<_> = pages.iter().map(|(page, spare)| {
        let key = model::Key { edge: page.key.edge.min(base_edge), ..page.key };
        let mut request = candidate_for(key, page.size);
        request.max_cached_edge = page.key.edge.min(reuse_edge);
        request.spare = *spare;
        request
    }).collect();
    let backing_bytes = pages.iter().zip(&backings).map(|((page, _), request)| {
        // A page can still have its estimated shape when its first request is made.
        let size = if page.estimated_size { pdf::Size::new(1., 1.) } else { page.size };
        candidate_for(model::Key { edge: request.max_cached_edge, ..request.key }, size).estimated_bytes
    }).sum::<usize>();
    let area = |size: pdf::Size| size.width * size.height;
    let detail_area: f32 = pages.iter().zip(&regions)
        .map(|((page, _), region)| area(region.map_or(page.size, |region| region.size))).sum();
    let detail_pixels = available.saturating_sub(backing_bytes) as f32 / 4.;
    let density = (viewport.scale * quality.limits().2 as f32).min((detail_pixels / detail_area).sqrt());

    // Budget the first viewport of the next page together with the visible
    // regions so entering the next page can reuse the prefetched detail.
    let edge_for = |size: pdf::Size, cap: u32| {
        let limit = ((size.width.max(size.height) * density).floor() as u32).min(cap);
        ((limit / 32 * 32).max(1), limit.max(1))
    };
    let mut tiles = Vec::new();
    let mut details = Vec::new();
    for (((page, spare), region), backing) in pages.iter().zip(regions).zip(&backings) {
        let (key, size, top, cap) = match region {
            Some(region) => (region.key, region.size, region.top, pdf::MAX_RENDER_EDGE),
            None => (page.key, page.size, 0., page.key.edge),
        };
        let (edge, max_cached_edge) = edge_for(size, cap);
        let detail_density = edge as f32 / size.width.max(size.height);
        let backing_density = backing.key.edge as f32 / page.size.width.max(page.size.height);
        if edge < 160 || detail_density <= backing_density {
            continue;
        }
        let key = model::Key { edge, ..key };
        let mut request = candidate_for(key, size);
        request.max_cached_edge = max_cached_edge;
        request.spare = *spare;
        details.push((page.top + top + size.height * 0.5, request));
        if let Some(region) = region {
            tiles.push(TileBox { key, ..region });
        }
    }
    details.sort_by(|(a, _), (b, _)| (*a - center).abs().total_cmp(&(*b - center).abs()));
    let mut queue: Vec<_> = backings.into_iter().chain(details.into_iter().map(|(_, item)| item)).collect();
    queue.sort_by_key(|c| c.spare);
    queue.extend(rail);
    (tiles, queue)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn next_page_uses_reading_quality_rotation_and_document_edges(){
        for mode in [model::Mode::Single,model::Mode::Continuous] {
            let mut reader=model::Reader::new();reader.reset(5,pdf::Size::new(600.,800.)).unwrap();reader.set_mode(mode);
            reader.set_page_size(2,pdf::Size::new(800.,500.));
            let mut state=pdf::State::default();state.set_pages(5);
            for (page,width,dpi) in [(0,600.,1.),(1,400.,1.75),(4,190.,2.)] {
                state.apply(pdf::Action::Jump(page+1));state.apply(pdf::Action::FitWidth);
                state.set_quality(pdf::Quality::High);
                state.apply(pdf::Action::RotateClockwise);
                let view=pdf::Viewport::new(width,210.,dpi);
                let y=reader.offset_for_page(page,&state,view).unwrap();
                let layout=reader.layout(&state,view,y).unwrap();
                let next = layout.current_page + 1;
                let already_visible = layout.pages.iter()
                    .any(|p| p.page == next && visible(p, layout.scroll_y, view.height));
                let ahead = ahead_page(&layout, &reader, &state, view);
                assert_eq!(ahead.map(|p| p.page), (next < 5 && !already_visible).then_some(next));
                if let Some(ahead) = ahead {
                    let expected = reader.single_page_box(next, &state, view).unwrap();
                    assert_eq!(ahead.key, expected.key);
                }
            }
        }
    }
    #[test]
    fn portrait_prefetch_keeps_reading_detail_when_the_next_page_enters_view() {
        let mut reader = model::Reader::new();
        let native = pdf::Size::new(595. * 4. / 3., 842. * 4. / 3.);
        reader.reset(51, native).unwrap();
        reader.set_page_size(0, native);
        reader.set_mode(model::Mode::Continuous);
        let mut state = pdf::State::default();
        state.set_pages(51);
        state.set_quality(pdf::Quality::High);
        state.apply(pdf::Action::Percent(125));
        let viewport = pdf::Viewport::new(1280., 925., 1.);
        let body = reader.layout(&state, viewport, 0.).unwrap();
        let ahead = ahead_page(&body, &reader, &state, viewport).unwrap();
        let rail = reader.thumbnail_layout(&state, pdf::Viewport::new(150., 925., 1.), 0., 160).unwrap();
        let (tiles, queue) = requests_with_ahead(&body, Some((&rail, 925.)), viewport, 0., state.quality(), Some(ahead));
        let prefetched = queue.iter().filter(|c| c.spare).max_by_key(|c| c.key.edge).unwrap();
        assert_eq!(prefetched.key.page, 1);
        assert!(prefetched.key.edge > 1000, "prefetched {:?}", prefetched.key);
        assert_cached_raster_budget(&body, &tiles, &queue);
        let entered = reader.layout(&state, viewport, ahead.top - viewport.height * 0.75).unwrap();
        let (_, entering) = requests(&entered, Some((&rail, 925.)), viewport, 0., state.quality());
        assert!(entering.iter().any(|c| c.key.page == prefetched.key.page && c.key.tile == prefetched.key.tile),
            "{:?}", prefetched.key);
    }
    #[test]
    fn deferred_next_page_does_not_preempt_the_thumbnail_decoder() {
        let key = model::Key { page: 1, rotation: 0, edge: 1200, kind: model::Kind::Full, tile: None };
        let mut controller = Controller::new(1);
        let mut request = candidate_for(key, pdf::Size::new(595., 842.));
        request.spare = true;
        controller.candidates.push(request);
        assert!(!controller.visible_raster_needed());
        controller.candidates[0].spare = false;
        assert!(controller.visible_raster_needed());
    }
    #[test]
    fn width_fit_matches_scrollport_across_drawer_window_and_dpi(){
        let mut reader=model::Reader::new();reader.reset(5,pdf::Size::new(600.,800.)).unwrap();
        let mut state=pdf::State::default();state.set_pages(5);state.apply(pdf::Action::FitWidth);
        let mut nav=super::super::pdf_navigation::State::default();
        for (outer,open,dpi) in [(900.,true,1.),(900.,false,1.),(650.,true,1.75),(650.,true,2.)] {
            let (mut plan,_)=nav.layout(outer,14.,8.);
            if nav.open()!=open{nav.toggle();plan=nav.layout(outer,14.,8.).0;}
            let viewport=pdf::Viewport::new(outer-plan.reserve-16.-8.,300.,dpi);
            let layout=reader.layout(&state,viewport,0.).unwrap();
            assert!((layout.pages[0].size.width-viewport.width).abs()<0.01);
            assert_eq!(layout.pages[0].painting.requested_edge,(layout.pages[0].size.height*dpi).ceil() as u32);
        }
    }
    #[test]
    fn zoomed_vector_pages_render_visible_rows_and_columns_within_the_cache_budget() {
        let mut reader = model::Reader::new();
        let native = pdf::Size::new(680., 920.);
        reader.reset(1, native).unwrap();
        reader.set_page_size(0, native);
        let mut state = pdf::State::default();
        state.set_pages(1);
        state.apply(pdf::Action::Percent(400));
        let viewport = pdf::Viewport::new(1360., 1070., 1.5);
        let layout = reader.layout(&state, viewport, 1450.).unwrap();
        let (tiles, queue) = requests(&layout, None, viewport, 700., pdf::Quality::High);
        assert_eq!(tiles.len(), 1);
        assert_eq!(queue.iter().filter(|candidate| candidate.key.tile.is_some()).count(), 1);
        let grid = tiles[0].key.tile.unwrap();
        assert!(grid.columns > 1 && grid.rows > 1);
        assert!(grid.column_span > 1 && grid.row_span > 1);
        let page = &layout.pages[0];
        let tile = tiles[0];
        assert!(page.left + tile.left <= 700.);
        assert!(page.top + tile.top <= layout.scroll_y);
        assert!(page.left + tile.left + tile.size.width >= 700. + viewport.width);
        assert!(page.top + tile.top + tile.size.height >= layout.scroll_y + viewport.height);
        for tile in &tiles {
            assert!(tile.key.valid());
            assert!(tile.top + tile.size.height > layout.scroll_y);
            assert!(tile.left + tile.size.width > 700.);
            assert!(tile.key.edge as f32 / tile.size.width.max(tile.size.height)
                > layout.pages[0].key.edge as f32 / layout.pages[0].size.height);
        }
        assert!(queue[0].key.tile.is_none());
        assert_cached_raster_budget(&layout, &tiles, &queue);
    }

    #[test]
    fn metadata_and_actual_pixel_bounds_reject_mismatched_or_bad_native_results() {
        let key = model::Key {
            page: 1,
            rotation: 90,
            edge: 1600,
            kind: model::Kind::Full,
            tile: None,
        };
        assert!(valid_metadata(key, 2, 1, 600., 800.));
        assert!(!valid_metadata(key, 2, 0, 600., 800.));
        assert!(!valid_metadata(key, 2, 1, f32::NAN, 800.));
        assert!(!valid_metadata(
            key,
            model::MAX_DOCUMENT_PAGES + 1,
            1,
            600.,
            800.
        ));
        let pixels = PreviewPixels {
            width: 2,
            height: 3,
            bgra: vec![0; 24],
        };
        assert!(valid_pixels(&pixels, key));
        assert!(!valid_pixels(&pixels, model::Key { edge: 2, ..key }));
    }
    #[test]
    fn continuous_zoom_refines_both_visible_pages_and_fills_the_thumbnail_rail() {
        let mut reader = model::Reader::new();
        let native = pdf::Size::new(1280., 720.);
        reader.reset(49, native).unwrap();
        reader.set_mode(model::Mode::Continuous);
        for page in 0..49 {
            reader.set_page_size(page, native);
        }
        let mut state = pdf::State::default();
        state.set_pages(49);
        state.set_quality(pdf::Quality::High);
        state.apply(pdf::Action::Percent(175));
        let viewport = pdf::Viewport::new(1380., 980., 1.5);
        let boundary = reader.offset_for_page(3, &state, viewport).unwrap();
        let body = reader.layout(&state, viewport, boundary - viewport.height * 0.5).unwrap();
        let rail = reader.thumbnail_layout(&state, pdf::Viewport::new(150., 1200., 1.5), 300., 160).unwrap();
        let (tiles, queue) = requests(&body, Some((&rail, 1200.)), viewport, 450., state.quality());

        assert_eq!(queue[0].key.page, body.current_page);
        for page in [2, 3] {
            assert!(queue[..2].iter().any(|c| c.key.page == page && c.key.tile.is_none()));
            assert!(queue[2..].iter().any(|c| c.key.page == page && c.key.kind == model::Kind::Full));
        }
        let visible_thumbnails: Vec<_> = rail.pages.iter()
            .filter(|page| visible(page, rail.scroll_y, 1200.)).map(|page| page.key).collect();
        assert!(visible_thumbnails.len() > 6);
        assert_eq!(queue.iter().filter(|c| c.key.kind == model::Kind::Thumbnail)
            .map(|c| c.key).collect::<Vec<_>>(), visible_thumbnails);
        assert!(queue[..queue.len() - visible_thumbnails.len()].iter().all(|c| c.key.kind == model::Kind::Full));
        assert_cached_raster_budget(&body, &tiles, &queue);
    }

    #[test]
    fn a_fitted_page_decodes_at_reading_resolution_before_thumbnails() {
        let mut reader = model::Reader::new();
        let native = pdf::Size::new(600., 800.);
        reader.reset(20, native).unwrap();
        reader.set_page_size(0, native);
        reader.set_mode(model::Mode::Single);
        let mut state = pdf::State::default();
        state.set_pages(20);
        state.set_quality(pdf::Quality::High);
        state.apply(pdf::Action::FitPage);
        let viewport = pdf::Viewport::new(1000., 900., 1.);
        let body = reader.layout(&state, viewport, 0.).unwrap();
        let rail = reader.thumbnail_layout(&state, pdf::Viewport::new(150., 900., 1.), 0., 160).unwrap();
        let (tiles, queue) = requests(&body, Some((&rail, 900.)), viewport, 0., state.quality());

        assert!(tiles.is_empty());
        assert_eq!(queue[0].key, body.pages[0].key);
        assert!(queue[0].key.edge > 800);
        assert!(queue[1..].iter().all(|c| c.key.kind == model::Kind::Thumbnail));
        assert_cached_raster_budget(&body, &tiles, &queue);
    }

    fn assert_cached_raster_budget(body: &model::Layout, tiles: &[TileBox], queue: &[Candidate]) {
        assert!(queue.len() <= CACHE_ENTRIES);
        let bytes = queue.iter().map(|request| {
            let key = model::Key { edge: request.max_cached_edge, ..request.key };
            if key.kind == model::Kind::Thumbnail {
                return request.estimated_bytes;
            }
            let size = tiles.iter().find(|cell| cell.key == request.key).map(|cell| cell.size)
                .unwrap_or_else(|| body.pages.iter().find(|page| page.page == key.page).unwrap().size);
            candidate_for(key, size).estimated_bytes
        }).sum::<usize>();
        assert!(bytes <= CACHE_BYTES, "{bytes} bytes for {} rasters", queue.len());
    }
}
