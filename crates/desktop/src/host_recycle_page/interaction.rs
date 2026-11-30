//! Recycle data/identity adapter for the directory's pure pointer and hit policy.
use super::*;
use super::selection::{Intent, Mode};
use crate::directory_marquee::input::{self, CellHit, Rect};
use std::{cell::{Cell, RefCell}, collections::{BTreeMap, BTreeSet}};

#[derive(Clone, Copy, PartialEq, Eq)]
struct RowKey { stamp: projection::Stamp, index: usize }
struct PaintedRow { identity: Option<RecycleIdentity>, name: item_interaction::NameHit, icon: item_interaction::NameHit }
#[derive(Clone, Copy, PartialEq)]
struct Binding {
    stamp: projection::Stamp,
    viewport: Bounds<Pixels>, origin: Point<Pixels>, vertical: f32, horizontal: f32, row_height: f32, count: usize, active: bool,
}
struct Gesture { binding: Binding, start: (f32, f32), current: (f32, f32), mode: Mode, cells: Vec<CellHit>, preview: Option<BTreeSet<usize>> }
#[derive(Default)]
pub(crate) struct State {
    pub viewport: Cell<Option<Bounds<Pixels>>>,
    pub origin: Cell<Option<Point<Pixels>>>,
    pub horizontal: ScrollHandle,
    pub(super) options: projection::Options,
    pub(super) presentation: u64,
    pub(super) projection: RefCell<Option<projection::Projection>>,
    pub(super) menu_anchors: BTreeMap<super::menus::Menu, Point<Pixels>>,
    painted: BTreeMap<usize, PaintedRow>,
    pointer: input::Pointer<RowKey>,
    gesture: Option<Gesture>,
}
impl State {
    pub fn active(&self) -> bool { self.gesture.is_some() }
    pub(super) fn invalidate_presentation(&mut self) {
        self.presentation = self.presentation.checked_add(1).expect("Recycle presentation generation exhausted");
        *self.projection.borrow_mut() = None;
        self.painted.clear();
        self.pointer.reset();
    }
}

impl Browser {
    pub(super) fn clear_recycle_hits(&mut self) { self.recycle_input.painted.clear(); }
    pub(super) fn register_recycle_hits(&mut self, index: usize, identity: Option<RecycleIdentity>, name: item_interaction::NameHit, icon: item_interaction::NameHit) {
        self.recycle_input.painted.insert(index, PaintedRow { identity, name, icon });
    }
    pub(super) fn recycle_pointer_down(&mut self, cx: &mut Context<Self>) {
        self.recycle_marquee_cancel(cx);
        self.recycle_input.pointer.reset();
    }
    pub(super) fn recycle_pointer_item(&mut self, stamp: projection::Stamp, index: usize) {
        self.recycle_input.pointer.item(RowKey { stamp, index });
    }
    pub(super) fn recycle_pointer_click(&self, stamp: projection::Stamp, index: usize, cx: &App) -> bool {
        self.recycle_projection_current(stamp, cx)
            && self.recycle_input.pointer.accepts_click(RowKey { stamp, index })
    }
    pub(super) fn recycle_pointer_up(&mut self, event: &MouseUpEvent, w: &mut Window, cx: &mut Context<Self>) {
        if event.button == MouseButton::Left && self.recycle_input.pointer.release() { self.recycle_marquee_finish(event, w, cx); }
    }
    fn recycle_binding(&self, w: &Window, cx: &App) -> Option<Binding> {
        let tab = &self.tabs[self.active];
        if tab.kind != TabKind::Recycle || self.session_closing.is_some() { return None; }
        let hub = self.operations.read(cx);
        let page = hub.recycle.page(tab.session.id)?;
        if page.running { return None; }
        let projection = self.recycle_projection(cx)?;
        Some(Binding { stamp: projection.stamp,
            viewport: self.recycle_input.viewport.get()?, origin: self.recycle_input.origin.get()?, vertical: -f32::from(tab.scroll.0.borrow().base_handle.offset().y),
            horizontal: -f32::from(self.recycle_input.horizontal.offset().x), row_height: super::render::row_height(self.theme.read(cx)),
            count: projection.sources.len(), active: w.is_window_active() })
    }
    fn recycle_cells(&self, binding: Binding, cx: &App) -> Vec<CellHit> {
        let viewport = binding.viewport;
        let clip = Rect { x: f32::from(viewport.left()), y: f32::from(viewport.top()), w: f32::from(viewport.size.width), h: f32::from(viewport.size.height) };
        let first = (binding.vertical.max(0.) / binding.row_height).floor() as usize;
        let end = ((binding.vertical + clip.h).max(0.) / binding.row_height).ceil() as usize;
        let hub = self.operations.read(cx);
        let page = hub.recycle.page(binding.stamp.session);
        let projection = self.recycle_projection(cx);
        let mut cells = Vec::new();
        for index in first..end.min(binding.count) {
            let unknown = Rect { x: clip.x, y: clip.y + index as f32 * binding.row_height - binding.vertical, w: clip.w, h: binding.row_height };
            let painted = self.recycle_input.painted.get(&index).filter(|p| page.and_then(|page| projection.as_ref().and_then(|p| p.source(binding.stamp, index, &page.entries, None)).and_then(|source| page.entries.get(source))).is_some_and(|entry| entry.identity == p.identity));
            let regions = painted.map(|p| { let mut regions = p.name.borrow().clone(); regions.extend(p.icon.borrow().iter().copied()); regions }).unwrap_or_default();
            if regions.is_empty() { cells.push(CellHit { index, available: false, rect: unknown }); continue; }
            for region in regions {
                let rect = Rect { x: f32::from(region.left()), y: f32::from(region.top()), w: f32::from(region.size.width), h: f32::from(region.size.height) };
                if rect.intersects(clip) { cells.push(CellHit { index, available: painted.is_some_and(|p| p.identity.is_some()), rect }); }
            }
        }
        cells
    }
    pub(super) fn recycle_marquee_cancel(&mut self, cx: &mut Context<Self>) -> bool {
        let active = self.recycle_input.gesture.take().is_some();
        if active { record(serde_json::json!({"event":"recycle_marquee_cancelled"})); cx.notify(); }
        active
    }
    pub(super) fn cancel_stale_recycle_marquee(&mut self, w: &Window, cx: &mut Context<Self>) {
        if self.recycle_input.gesture.as_ref().is_some_and(|g| Some(g.binding) != self.recycle_binding(w, cx)) { self.recycle_marquee_cancel(cx); }
    }
    pub(super) fn recycle_marquee_begin(&mut self, event: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.recycle_input.pointer.can_begin_blank() || cx.has_active_drag() { return false; }
        let Some(binding) = self.recycle_binding(w, cx) else { return false; };
        let cells = self.recycle_cells(binding, cx);
        let point = (f32::from(event.position.x), f32::from(event.position.y));
        if !binding.viewport.contains(&event.position) || cells.iter().any(|c| c.rect.contains(point.0, point.1)) { return false; }
        if !self.recycle_input.pointer.blank() { return false; }
        self.item_interaction.cancel_context();
        self.recycle_input.gesture = Some(Gesture { binding, start: point, current: point,
            mode: if event.modifiers.control { Mode::Toggle } else if event.modifiers.shift { Mode::Add } else { Mode::Replace }, cells, preview: None });
        w.focus(&self.focus);
        record(serde_json::json!({"event":"recycle_marquee_started","ticket":binding.stamp.ticket,"revision":binding.stamp.revision,"presentation":binding.stamp.presentation}));
        cx.notify(); true
    }
    pub(super) fn recycle_marquee_update(&mut self, event: &MouseMoveEvent, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.recycle_input.active() { return false; }
        self.cancel_stale_recycle_marquee(w, cx);
        if event.pressed_button != Some(MouseButton::Left) { self.recycle_marquee_cancel(cx); return true; }
        if let Some(gesture) = &mut self.recycle_input.gesture {
            let v = gesture.binding.viewport;
            gesture.current = (f32::from(event.position.x.clamp(v.left(), v.right())), f32::from(event.position.y.clamp(v.top(), v.bottom())));
            let rect = Rect::between(gesture.start, gesture.current);
            gesture.preview = if rect.w < 3. && rect.h < 3. { None } else { input::hits(&gesture.cells, rect, fm_recycle_bin::MAX_SELECTION).ok().map(|hits| hits.into_iter().collect()) };
            cx.notify();
        }
        true
    }
    pub(super) fn recycle_marquee_selected(&self, index: usize, selected: bool) -> bool {
        let Some(gesture) = &self.recycle_input.gesture else { return selected; };
        let Some(preview) = &gesture.preview else { return selected; };
        interaction_policy::preview(selected, preview.contains(&index), match gesture.mode { Mode::Replace => 0, Mode::Add => 1, Mode::Toggle => 2 })
    }
    pub(super) fn recycle_marquee_finish(&mut self, event: &MouseUpEvent, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.recycle_input.active() { return false; }
        self.cancel_stale_recycle_marquee(w, cx);
        let Some(mut gesture) = self.recycle_input.gesture.take() else { return true; };
        let v = gesture.binding.viewport;
        gesture.current = (f32::from(event.position.x.clamp(v.left(), v.right())), f32::from(event.position.y.clamp(v.top(), v.bottom())));
        let rect = Rect::between(gesture.start, gesture.current);
        let indices = if rect.w < 3. && rect.h < 3. { Ok(vec![]) } else { input::hits(&gesture.cells, rect, fm_recycle_bin::MAX_SELECTION) };
        match indices {
            Ok(indices) => { self.recycle_selection_intent(gesture.binding.stamp.session, gesture.binding.stamp.ticket,
                if indices.is_empty() && gesture.mode == Mode::Replace { Intent::Clear } else { Intent::Indices { indices, mode: gesture.mode } }, Some(gesture.binding.stamp), cx); }
            Err(error) => self.recycle_selection_error(match error { input::HitError::Limit => selection::Error::Limit, input::HitError::Unknown => selection::Error::Unknown }, cx),
        }
        cx.notify(); true
    }
    pub(super) fn render_recycle_marquee(&self, cx: &App) -> AnyElement {
        let Some(gesture) = &self.recycle_input.gesture else { return div().into_any_element(); };
        let rect = Rect::between(gesture.start, gesture.current);
        if rect.w < 3. && rect.h < 3. { return div().into_any_element(); }
        let theme = self.theme.read(cx);
        div().absolute().left(px(rect.x - f32::from(gesture.binding.origin.x))).top(px(rect.y - f32::from(gesture.binding.origin.y)))
            .w(px(rect.w)).h(px(rect.h)).border_1().border_color(rgb(theme.accent)).bg(rgba((theme.accent << 8) | 0x24)).into_any_element()
    }
}
