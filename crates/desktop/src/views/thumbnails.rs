//! View-local presenter and transport seam. The host supplies the shared service adapter.
#[path = "thumbnail_policy.rs"]
mod policy;
use super::thumbnail_model::{Demand, Model, Scope, Snapshot, Token, Visible};
use super::{folder_cover::Candidate, thumbnail_picture::Picture};
use crate::{Browser, TabKind};
use fm_contracts::{DIRECTORY_PANELS, DirectoryRow, Entry};
use fm_settings::view_preferences::ThumbnailFit;
use gpui::*;
use std::{collections::BTreeMap, rc::Rc, sync::Arc, time::{Duration, Instant}};

const SCROLL_SETTLE: Duration = Duration::from_millis(120);

struct ScrollPosition {
    scope: Scope,
    geometry: super::geometry::Geometry,
    offset: [f32; 2],
    moved_at: Option<Instant>,
}

pub type DemandSink = Rc<dyn Fn(Demand, &mut App)>;
struct Owner {
    entity: EntityId,
    model: Model<Picture>,
    sink: DemandSink,
    layout: Candidate,
    preferences: Option<fm_settings::view_preferences::ThumbnailPreferences>,
    position: Option<ScrollPosition>,
    resume_at: Option<Instant>,
    resume_task: Option<Task<()>>,
}

impl Owner {
    fn reset_scroll(&mut self) {
        self.position = None;
        self.resume_at = None;
        self.resume_task = None;
        self.model.stop_scrolling();
    }

    fn observe_scroll(&mut self, scope: Scope, geometry: super::geometry::Geometry, offset: [f32; 2], now: Instant) {
        let Some(position) = self.position.as_mut().filter(|old| old.scope.same_directory(scope) && old.geometry == geometry) else {
            self.reset_scroll();
            self.position = Some(ScrollPosition { scope, geometry, offset, moved_at: None });
            return;
        };
        let travel = (offset[0] - position.offset[0]).abs().max((offset[1] - position.offset[1]).abs());
        if travel < 0.5 {
            return;
        }
        position.offset = offset;
        let previous = position.moved_at.replace(now);
        if self.resume_at.is_none() {
            let jump = travel >= geometry.band_height.max(36.);
            let rapid = previous.is_some_and(|at| now.duration_since(at) <= Duration::from_millis(85));
            if !jump && !rapid {
                return;
            }
            self.model.start_scrolling();
        }
        self.resume_at = Some(now + SCROLL_SETTLE);
    }
}

pub(crate) fn scrolling(owner: u64, cx: &App) -> bool {
    cx.try_global::<Registry>().and_then(|registry| registry.owners.get(&owner))
        .is_some_and(|owner| owner.resume_at.is_some())
}
#[derive(Default)]
struct Registry {
    owners: BTreeMap<u64, Owner>,
    retired: BTreeMap<u64, Vec<Picture>>,
    next_epoch: u64,
}
impl Global for Registry {}

fn dispatch(owner: u64, demand: Demand, cx: &mut App) {
    if demand.is_empty() {
        return;
    }
    let sink = cx
        .try_global::<Registry>()
        .and_then(|g| g.owners.get(&owner))
        .map(|o| o.sink.clone());
    if let Some(sink) = sink {
        // Leave the Browser lease before invoking an adapter; immediate fixture
        // responses may safely call the identity-checking Browser receiver.
        cx.defer(move |cx| {
            let mut demand = demand;
            demand.start.retain(|r| !r.cancel.is_cancelled());
            if !demand.is_empty() {
                sink(demand, cx);
            }
        });
    }
}
fn detach(owner: u64, cx: &mut App) -> Option<EntityId> {
    let old = cx
        .try_global::<Registry>()
        .and_then(|g| g.owners.get(&owner))
        .is_some();
    if old {
        let mut old = cx.global_mut::<Registry>().owners.remove(&owner).unwrap();
        let demand = old.model.suspend();
        let retired = old.model.take_retired();
        cx.global_mut::<Registry>()
            .retired
            .entry(owner)
            .or_default()
            .extend(retired);
        (old.sink)(demand, cx);
        return Some(old.entity);
    }
    None
}
pub fn disconnect(owner: u64, cx: &mut App) {
    if let Some(entity) = detach(owner, cx) {
        cx.notify(entity);
    }
}
/// Flush retired thumbnail atlas entries across all panes; when `suspend_all` is true
/// (all windows minimized or hidden to tray), also suspend resident thumbnail models so
/// GPU textures and decoded pixel buffers can be reclaimed until a window is shown again.
pub(crate) fn flush_idle_caches(suspend_all: bool, cx: &mut App) {
    if !cx.has_global::<Registry>() {
        return;
    }
    let mut images = Vec::new();
    let mut demands = Vec::new();
    {
        let registry = cx.global_mut::<Registry>();
        for retired in registry.retired.values_mut() {
            images.append(retired);
        }
        registry.retired.clear();
        for (&owner_id, owner) in registry.owners.iter_mut() {
            if suspend_all {
                owner.reset_scroll();
                let demand = owner.model.suspend();
                if !demand.is_empty() {
                    demands.push((owner_id, demand));
                }
            }
            images.extend(owner.model.take_retired());
        }
    }
    for (owner_id, demand) in demands {
        dispatch(owner_id, demand, cx);
    }
    for image in images {
        image.retire_globally(cx);
    }
}
fn close(owner: u64, window: Option<AnyWindowHandle>, cx: &mut App) {
    detach(owner, cx);
    let retired = cx.try_global::<Registry>().map(|_| ())
        .map(|_| cx.global_mut::<Registry>().retired.remove(&owner).unwrap_or_default())
        .unwrap_or_default();
    retire_on_window(retired, window, cx);
}
fn retire_on_window(retired: Vec<Picture>, window: Option<AnyWindowHandle>, cx: &mut App) {
    if retired.is_empty() { return; }
    if let Some(window) = window {
        // The owning window can still hold an atlas even when a pane no longer renders.
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, _| {
                for image in retired { image.retire(window); }
            });
        });
    }
    // An already-destroyed native window releases its own atlas.
}
fn reconcile(owner: u64, scope: Scope, visible: Vec<Visible>, nearby: Vec<Visible>, cx: &mut App) {
    let demand = cx
        .try_global::<Registry>()
        .and_then(|g| g.owners.get(&owner))
        .map(|_| ())
        .map(|_| {
            cx.global_mut::<Registry>()
                .owners
                .get_mut(&owner)
                .unwrap()
                .model
                .reconcile_viewport(scope, visible, nearby)
        });
    if let Some(demand) = demand {
        dispatch(owner, demand, cx);
    }
}
fn update_folder_model(token: Token, update: impl FnOnce(&mut Model<Picture>) -> bool, cx: &mut App) -> bool {
    let Some(registry) = cx.try_global::<Registry>() else {
        return false;
    };
    let Some(owner) = registry.owners.get(&token.owner) else {
        return false;
    };
    let entity = owner.entity;
    let accepted = update(&mut cx
        .global_mut::<Registry>()
        .owners
        .get_mut(&token.owner)
        .unwrap()
        .model);
    if accepted {
        cx.notify(entity);
    }
    accepted
}
fn accept_image(
    token: Token,
    candidate: &Entry,
    image: Option<Arc<RenderImage>>,
    _dip_edge: f32,
    cx: &mut App,
) -> bool {
    let Some(registry) = cx.try_global::<Registry>() else {
        return false;
    };
    let Some(owner) = registry.owners.get(&token.owner) else {
        return false;
    };
    let entity = owner.entity;
    let Some((is_dir, _, _)) = owner.model.layout_for(token, candidate) else {
        return false;
    };
    let image = image.and_then(|image| {
        if image.frame_count() != 1 {
            return None;
        }
        let dimensions = image.size(0);
        if dimensions.width.0 <= 0
            || dimensions.height.0 <= 0
            || dimensions.width.0 > super::thumbnail_model::MAX_PHYSICAL_EDGE as i32
            || dimensions.height.0 > super::thumbnail_model::MAX_PHYSICAL_EDGE as i32
        {
            return None;
        }
        let bytes = image.as_bytes(0)?;
        if bytes.len() > super::thumbnail_model::MAX_IMAGE_BYTES {
            return None;
        }
        let cost = bytes.len() * if is_dir { 2 } else { 1 };
        Some((Picture::new(image), cost))
    });
    let accepted = cx
        .global_mut::<Registry>()
        .owners
        .get_mut(&token.owner)
        .unwrap()
        .model
        .image_for(token, candidate, image);
    if accepted {
        cx.notify(entity);
    }
    accepted
}
pub fn stats(owner: u64, cx: &App) -> (usize, usize) {
    cx.try_global::<Registry>()
        .and_then(|g| g.owners.get(&owner))
        .map_or((0, 0), |o| (o.model.rows(), o.model.bytes()))
}
// Bucket sizes avoid re-decoding on small zoom changes. A contained image
// needs its on-screen size plus a modest sampling margin. Crops and folder
// composites keep the larger rasters that their layouts already use.
fn decode_edge(side: f32, scale: f32, needs_crop: bool) -> u32 {
    let pixels = side * scale;
    let buckets: &[u32] = if needs_crop { &[256, 384] } else { &[96, 144, 192, 256, 384] };
    let requested = if !needs_crop && pixels < 192. { (pixels * 1.25).min(192.) } else { pixels };
    buckets.iter().copied().find(|edge| *edge as f32 >= requested)
        .unwrap_or(super::thumbnail_model::MAX_PHYSICAL_EDGE)
}

pub(super) fn snapshot(
    owner: u64,
    scope: Option<Scope>,
    index: usize,
    row: &DirectoryRow,
    edge: f32,
    scale: f32,
    fit: ThumbnailFit,
    cx: &App,
) -> Option<Snapshot<Picture>> {
    if !row.available || row.entry.is_link || !policy::fits(&row.entry.file.path, row.entry.is_dir, edge) {
        return None;
    }
    let registry = cx.try_global::<Registry>()?;
    registry
        .owners
        .get(&owner)?
        .model
        .snapshot(
            scope?,
            index,
            row.id,
            &row.entry,
            decode_edge(edge, scale, row.entry.is_dir || fit == ThumbnailFit::Cover),
        )
        .map(super::thumbnail_model::display)
}
impl Browser {
    fn view_thumbnail_allowed(&self, entry: &Entry, cx: &App) -> bool {
        (!entry.is_dir || self.tabs[self.active].kind == TabKind::Directory)
            && policy::allowed(&self.preferences.read(cx).prefs.view.thumbnails, &entry.file.path, entry.is_dir)
    }
    pub(crate) fn view_thumbnail_scope(&self) -> Option<Scope> {
        let tab = &self.tabs[self.active];
        if !self.is_primary || !matches!(tab.kind, TabKind::Directory | TabKind::Search) || tab.sleeping || tab.unavailable {
            return None;
        }
        let view = tab.view.as_ref()?;
        if view.query_generation != tab.query_generation || !tab.session.accepts(view.ticket) {
            return None;
        }
        Some(Scope {
            ticket: view.ticket,
            revision: view.revision,
            query_generation: view.query_generation,
        })
    }
    fn view_thumbnail_reply_current(&self, token: Token, cx: &Context<Self>) -> bool {
        if token.owner != cx.entity_id().as_u64()
            || !self.preferences.read(cx).prefs.view.thumbnails.any_enabled()
            || self.view_thumbnail_scope().is_none_or(|scope| !scope.same_directory(token.scope))
        {
            return false;
        }
        let geometry = super::geometry_for_view(
            &self.active_folder_view(cx),
            self.theme.read(cx),
            self.tabs[self.active].geometry.viewport_width,
        );
        let Some(registry) = cx.try_global::<Registry>() else {
            return false;
        };
        let Some(owner) = registry.owners.get(&token.owner) else {
            return false;
        };
        if owner.model.request_entry(token).is_none_or(|entry| {
            !policy::fits(&entry.file.path, entry.is_dir, geometry.icon_size)
                || !self.view_thumbnail_allowed(entry, cx)
        }) {
            return false;
        }
        if let Some(row) = self.tabs[self.active].cache.get(&token.index) {
            return row.available
                && self.view_thumbnail_allowed(&row.entry, cx)
                && !row.entry.is_link
                && owner.model.request_matches(token, row.id, &row.entry);
        }
        self.view_thumbnail_scope().is_some_and(|scope| owner.model.token_current_in_scope(token,scope))
    }
    pub(crate) fn accept_view_thumbnail_manifest(
        &mut self,
        token: Token,
        candidates: Vec<Entry>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.view_thumbnail_reply_current(token, cx)
            && update_folder_model(token, |model| model.manifest(token, candidates), cx)
    }
    pub(crate) fn accept_view_thumbnail_observed_manifest(
        &mut self,
        token: Token,
        candidates: Vec<Entry>,
        occupancy: fm_application::view_thumbnails::FolderOccupancy,
        file_types: fm_application::view_thumbnails::FolderFileTypes,
        folder_poster: Option<Arc<fm_preview::Pixels>>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.view_thumbnail_reply_current(token, cx)
            && update_folder_model(token, |model| {
                if !model.observed_manifest_with_types(token,candidates,occupancy,file_types) { return false; }
                if let Some(p)=folder_poster {
                    let bytes=p.bgra.len();
                    if let Some(image) = crate::view_thumbnail_source::render_thumbnail(p) {
                        model.accept_folder_poster(token, Picture::new(image), bytes);
                    }
                }
                true
            }, cx)
    }
    pub(crate) fn refresh_folder_poster(&mut self, token:Token, pixels:Option<Arc<fm_preview::Pixels>>, cx:&mut Context<Self>) {
        if !self.view_thumbnail_reply_current(token,cx) { return; }
        update_folder_model(token,|model| {
            if let Some(p)=pixels {
                let size=p.bgra.len();
                if let Some(image) = crate::view_thumbnail_source::render_thumbnail(p) {
                    model.accept_folder_poster(token, Picture::new(image), size);
                }
                true
            } else { model.clear_folder_poster(token) }
        },cx);
    }
    pub(crate) fn accept_view_thumbnail_nonempty(
        &mut self,
        token: Token,
        cx: &mut Context<Self>,
    ) -> bool {
        self.view_thumbnail_reply_current(token, cx)
            && update_folder_model(token, |model| model.observed_nonempty(token), cx)
    }
    pub(crate) fn accept_view_thumbnail_image(
        &mut self,
        token: Token,
        candidate: &Entry,
        image: Option<Arc<RenderImage>>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.view_thumbnail_reply_current(token, cx) {
            return false;
        }
        let geometry = super::geometry_for_view(
            &self.active_folder_view(cx),
            self.theme.read(cx),
            self.tabs[self.active].geometry.viewport_width,
        );
        accept_image(token, candidate, image, geometry.icon_size, cx)
    }
    pub(crate) fn fail_view_thumbnail_discovery(
        &mut self,
        token: Token,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.view_thumbnail_reply_current(token, cx) {
            return false;
        }
        let accepted = cx
            .global_mut::<Registry>()
            .owners
            .get_mut(&token.owner)
            .unwrap()
            .model
            .discovery_failed(token);
        if accepted {
            cx.notify();
        }
        accepted
    }
    pub(crate) fn invalidate_view_thumbnail(
        &mut self,
        token: Token,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.view_thumbnail_reply_current(token, cx) {
            return false;
        }
        let demand = cx
            .global_mut::<Registry>()
            .owners
            .get_mut(&token.owner)
            .unwrap()
            .model
            .invalidate(token);
        dispatch(token.owner, demand, cx);
        cx.notify();
        true
    }
    /// Host adapter installation. The sink must hold a WeakEntity, not the owning Browser.
    pub(crate) fn configure_view_thumbnail_source(
        &mut self,
        sink: DemandSink,
        cx: &mut Context<Self>,
    ) -> bool {
        let entity = cx.entity_id();
        let owner = entity.as_u64();
        disconnect(owner, cx);
        let registry = cx.default_global::<Registry>();
        if registry.owners.len() >= DIRECTORY_PANELS {
            return false;
        }
        let Some(epoch) = registry.next_epoch.checked_add(1) else {
            return false;
        };
        registry.next_epoch = epoch;
        registry.owners.insert(
            owner,
            Owner {
                entity,
                model: Model::with_epoch(owner, epoch),
                sink,
                layout: Candidate::Partition,
                preferences: None,
                position: None,
                resume_at: None,
                resume_task: None,
            },
        );
        cx.on_release(move |browser, cx| {
            crate::ui_icons::system::clear_viewport(owner);
            close(owner, browser.session_window, cx);
        }).detach();
        cx.notify();
        true
    }
    /// Main host calls this when settings/Quick hide the directory viewport.
    pub(crate) fn suspend_view_thumbnails(&mut self, cx: &mut Context<Self>) {
        let owner = cx.entity_id().as_u64();
        let demand = cx
            .try_global::<Registry>()
            .and_then(|g| g.owners.get(&owner))
            .map(|_| ())
            .map(|_| {
                let view = cx.global_mut::<Registry>().owners.get_mut(&owner).unwrap();
                view.reset_scroll();
                view.model.suspend()
            });
        if let Some(demand) = demand {
            dispatch(owner, demand, cx);
        }
    }
    /// Release hidden panes immediately. They cannot paint the retired queue.
    pub(crate) fn release_hidden_view_thumbnails(&mut self, cx: &mut Context<Self>) {
        self.suspend_view_thumbnails(cx);
        let owner = cx.entity_id().as_u64();
        crate::ui_icons::system::clear_viewport(owner);
        if !cx.has_global::<Registry>() { return; }
        let registry = cx.global_mut::<Registry>();
        let Some(model) = registry.owners.get_mut(&owner).map(|state| &mut state.model) else { return; };
        let before = model.bytes();
        let images = model.take_retired();
        let released = before.saturating_sub(model.bytes());
        if released > 0 {
            crate::record(serde_json::json!({"event":"hidden_pane_thumbnail_release", "bytes":released}));
        }
        retire_on_window(images, self.session_window, cx);
    }

    pub(crate) fn flush_view_thumbnail_atlas(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !cx.has_global::<Registry>() {
            return;
        }
        let owner = cx.entity_id().as_u64();
        let registry = cx.global_mut::<Registry>();
        let mut images = registry.retired.remove(&owner).unwrap_or_default();
        if let Some(state) = registry.owners.get_mut(&owner) {
            images.extend(state.model.take_retired());
        }
        for image in images {
            image.retire(window);
        }
    }
    pub(super) fn submit_thumbnail_viewport(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_picker() && fm_platform_windows::dialog_companion::picker_move_size_active(self.native_handle) {
            return;
        }
        self.flush_view_thumbnail_atlas(window, cx);
        let tab = &self.tabs[self.active];
        let g = tab.geometry;
        let scale = window.scale_factor();
        let base = tab.scroll.0.borrow().base_handle.clone();
        let x = -f32::from(tab.horizontal.offset().x);
        let y = -f32::from(base.offset().y);
        let width = f32::from(bounds.size.width);
        let height = f32::from(bounds.size.height);
        let rows = self.count();
        let owner_id = cx.entity_id().as_u64();
        let scope = self.view_thumbnail_scope();
        if scope.is_some_and(|scope| Self::defer_thumbnails_during_scroll(owner_id, scope, g, [x, y], cx)) {
            return;
        }
        let indices = super::thumbnail_visibility::sources(g, x, y, width, height, rows);
        let nearby = super::thumbnail_visibility::nearby(g, x, y, width, height, rows, &indices);
        let tab = &self.tabs[self.active];
        if matches!(tab.kind, TabKind::Directory | TabKind::Search) {
            let keys = indices.iter().chain(&nearby).filter_map(|index| tab.cache.get(index))
                .filter_map(|row| crate::ui_icons::system::viewport_key(row, g.icon_size, scale))
                .collect();
            let focused = window.is_window_active() && crate::workspace_host::selected_file::is_active(self);
            crate::ui_icons::system::prioritize(owner_id, keys, focused);
        }
        let preferences = self.preferences.read(cx).prefs.view.thumbnails;
        let Some(owner) = cx
            .try_global::<Registry>()
            .and_then(|g| g.owners.get(&cx.entity_id().as_u64()))
        else {
            return;
        };
        if owner.preferences != Some(preferences) {
            let limits_changed = owner.preferences.is_some_and(|old|
                old.local_max_mib != preferences.local_max_mib || old.network_max_mib != preferences.network_max_mib);
            let owner_id = cx.entity_id().as_u64();
            let state = cx.global_mut::<Registry>().owners.get_mut(&owner_id).unwrap();
            state.preferences = Some(preferences);
            let demand = if limits_changed { state.model.suspend() }
                else { state.model.restrict(|entry| policy::allowed(&preferences,&entry.file.path,entry.is_dir)) };
            dispatch(owner_id,demand,cx);
            self.flush_view_thumbnail_atlas(window, cx);
        }
        let tab = &self.tabs[self.active];
        let Some(scope) = scope else {
            self.suspend_view_thumbnails(cx);
            self.flush_view_thumbnail_atlas(window, cx);
            return;
        };
        let compact = g.icon_size < 32.;
        if !preferences.any_enabled() || (compact && !preferences.enabled(fm_settings::view_preferences::ThumbnailKind::Document)) {
            let demand = cx.global_mut::<Registry>().owners.get_mut(&owner_id).unwrap().model.suspend();
            dispatch(owner_id, demand, cx);
            self.flush_view_thumbnail_atlas(window, cx);
            return;
        }
        let cover = g.kind == super::LayoutKind::Icons
            && self.preferences.read(cx).prefs.view.thumbnail_fit == ThumbnailFit::Cover;
        let request = |index| {
            let row = tab.cache.get(&index);
            if compact && !row.is_some_and(|row| {
                policy::fits(&row.entry.file.path, row.entry.is_dir, g.icon_size)
            }) {
                return None;
            }
            if row.is_some_and(|row| {
                !row.available || row.entry.is_link || !self.view_thumbnail_allowed(&row.entry, cx)
            }) {
                return None;
            }
            Some(Visible {
                index,
                row: row.map(|row| row.id),
                entry: row.map(|row| row.entry.clone()),
                physical_edge: decode_edge(g.icon_size, scale, cover || row.is_some_and(|row| row.entry.is_dir)),
                allow_start: row.is_some_and(|row| !row.entry.is_dir || g.icon_size >= 48.),
            })
        };
        let visible = indices.into_iter().filter_map(request).collect();
        let warmed = if compact { Vec::new() } else { nearby.into_iter().filter_map(request).collect() };
        reconcile(owner_id, scope, visible, warmed, cx);
        self.flush_view_thumbnail_atlas(window, cx);
    }
    fn defer_thumbnails_during_scroll(
        owner_id: u64,
        scope: Scope,
        geometry: super::geometry::Geometry,
        offset: [f32; 2],
        cx: &mut Context<Self>,
    ) -> bool {
        if cx.try_global::<Registry>().and_then(|registry| registry.owners.get(&owner_id)).is_none() {
            return false;
        }
        let state = cx.global_mut::<Registry>().owners.get_mut(&owner_id).unwrap();
        state.observe_scroll(scope, geometry, offset, Instant::now());
        let Some(mut resume_at) = state.resume_at else { return false; };
        if state.resume_task.is_none() {
            let task = cx.spawn(async move |browser, cx| {
                loop {
                    Timer::after(resume_at.saturating_duration_since(Instant::now())).await;
                    let deadline = browser.update(cx, |_, cx| {
                        let state = cx.global_mut::<Registry>().owners.get_mut(&owner_id)?;
                        let deadline = state.resume_at?;
                        if deadline > Instant::now() {
                            return Some(deadline);
                        }
                        state.resume_at = None;
                        state.resume_task = None;
                        state.model.stop_scrolling();
                        cx.notify();
                        None
                    }).ok().flatten();
                    let Some(deadline) = deadline else { break; };
                    resume_at = deadline;
                }
            });
            cx.global_mut::<Registry>().owners.get_mut(&owner_id).unwrap().resume_task = Some(task);
        }
        true
    }

    pub(super) fn view_thumbnail_icon(
        &self,
        index: usize,
        row: &DirectoryRow,
        edge: f32,
        theme: &fm_contracts::ThemeSnapshot,
        cx: &Context<Self>,
    ) -> super::thumbnail_renderer::ThumbnailIcon {
        super::thumbnail_renderer::ThumbnailIcon::new(
            cx.entity_id().as_u64(),
            self.view_thumbnail_scope().filter(|_| self.view_thumbnail_allowed(&row.entry, cx)),
            index,
            row.clone(),
            edge,
            theme.clone(),
            if self.tabs[self.active].geometry.kind==super::LayoutKind::Icons {
                self.preferences.read(cx).prefs.view.thumbnail_fit
            } else {fm_settings::view_preferences::ThumbnailFit::Contain},
        )
    }
}

pub(super) fn candidate(owner: u64, cx: &App) -> Candidate {
    cx.try_global::<Registry>()
        .and_then(|r| r.owners.get(&owner))
        .map_or(Candidate::Partition, |o| o.layout)
}
impl Browser {
    /// Optional view-only comparison switch; existing service methods and tokens are unchanged.
    pub(crate) fn set_view_thumbnail_layout(
        &mut self,
        layout: Candidate,
        cx: &mut Context<Self>,
    ) -> bool {
        let id = cx.entity_id().as_u64();
        let Some(owner) = cx.try_global::<Registry>().and_then(|r| r.owners.get(&id)) else {
            return false;
        };
        if owner.layout == layout {
            return true;
        }
        cx.global_mut::<Registry>()
            .owners
            .get_mut(&id)
            .unwrap()
            .layout = layout;
        self.suspend_view_thumbnails(cx);
        cx.notify();
        true
    }
}
