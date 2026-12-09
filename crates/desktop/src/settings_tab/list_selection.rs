//! Shared selection gestures for the settings' bookmark and visit lists.
use super::appearance::SettingsUi;
use gpui::{prelude::*, *};
use std::{cell::RefCell, collections::{BTreeMap, BTreeSet}, rc::Rc};

type Selection<K> = fn(&mut SettingsUi) -> (&mut State<K>, &mut BTreeSet<K>);

pub(super) struct State<K> {
    gesture: Option<Gesture<K>>,
}
impl<K> Default for State<K> {
    fn default() -> Self { Self { gesture: None } }
}

pub(crate) struct Gesture<K> {
    origin: Point<Pixels>,
    current: Point<Pixels>,
    scope: Rc<BTreeSet<K>>,
    pub(crate) original: BTreeSet<K>,
    additive: bool,
    pub(crate) moved: bool,
}

impl<K> Gesture<K> {
    pub(crate) fn begin(origin: Point<Pixels>, scope: Rc<BTreeSet<K>>, original: BTreeSet<K>, additive: bool) -> Self {
        Self { origin, current: origin, scope, original, additive, moved: false }
    }

    pub(crate) fn rectangle(&self, viewport: Bounds<Pixels>) -> Option<Bounds<Pixels>> {
        let pos = point(self.current.x.clamp(viewport.left(), viewport.right()),
                        self.current.y.clamp(viewport.top(), viewport.bottom()));
        if (pos.x - self.origin.x).abs() < px(4.) && (pos.y - self.origin.y).abs() < px(4.) {
            return None;
        }
        let top = point(self.origin.x.min(pos.x), self.origin.y.min(pos.y));
        let bottom = point(self.origin.x.max(pos.x) + px(1.), self.origin.y.max(pos.y) + px(1.));
        Some(Bounds::from_corners(top, bottom).intersect(&viewport))
    }
}

pub(super) struct List<K> {
    page: Entity<SettingsUi>,
    rows: Rc<RefCell<BTreeMap<K, Bounds<Pixels>>>>,
    keys: Rc<BTreeSet<K>>,
    selection: Selection<K>,
    enabled: bool,
}

impl<K: Clone + Ord + 'static> List<K> {
    pub(super) fn new(page: Entity<SettingsUi>, keys: BTreeSet<K>, selection: Selection<K>, enabled: bool) -> Self {
        Self { page, rows: Default::default(), keys: Rc::new(keys), selection, enabled }
    }

    pub(super) fn row(&self, key: K, row: impl IntoElement) -> Div {
        let geometry = self.rows.clone();
        div().relative().w_full().min_w_0().flex_none().child(row)
            .child(canvas(move |bounds, _, _| { geometry.borrow_mut().insert(key.clone(), bounds); }, |_, _, _, _| {})
                .absolute().inset_0().size_full())
    }

    pub(super) fn bind_shortcuts(&self, editing: bool, cx: &mut App) {
        let page = self.page.downgrade();
        let keys = self.keys.clone();
        let selection = self.selection;
        let enabled = self.enabled;
        let handle = move |event: &KeyDownEvent, cx: &mut App| {
            if !enabled || editing { return; }
            let key = &event.keystroke;
            if key.key == "a" && key.modifiers.alt && !key.modifiers.control
                && !key.modifiers.shift && !key.modifiers.platform
            {
                if !event.is_held {
                    let _ = page.update(cx, |ui, cx| {
                        let (state, selected) = selection(ui);
                        state.gesture = None;
                        *selected = (*keys).clone();
                        crate::record(serde_json::json!({"event":"settings_list_select_all","count":keys.len()}));
                        cx.notify();
                    });
                }
                cx.stop_propagation();
            } else if key.key == "escape" {
                let _ = page.update(cx, |ui, cx| {
                    let (state, selected) = selection(ui);
                    if let Some(gesture) = state.gesture.take() {
                        *selected = gesture.original;
                        cx.stop_propagation();
                        cx.notify();
                    }
                });
            }
        };
        self.page.update(cx, |ui, _| ui.list_shortcut = Some(Rc::new(handle)));
    }

    pub(super) fn viewport(&self, body: Stateful<Div>, scroll: &ScrollHandle, theme: &fm_contracts::ThemeSnapshot) -> Div {
        let selection = self.selection;
        let page = self.page.downgrade();
        let scope = self.keys.clone();
        let viewport = scroll.clone();
        let can_begin = self.enabled && !self.keys.is_empty();
        let panel = div().relative().w_full().min_w_0().min_h_0().flex_1().flex().flex_col()
            .child(body.pr(px(12.)))
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                if !can_begin || cx.has_active_drag() || !viewport.bounds().contains(&event.position) {
                    return;
                }
                let _ = page.update(cx, |ui, _| {
                    let (state, selected) = selection(ui);
                    state.gesture = Some(Gesture::begin(event.position, scope.clone(), selected.clone(),
                        event.modifiers.control || event.modifiers.shift));
                });
            });

        let owner = self.page.downgrade();
        let scope = self.keys.clone();
        let viewport = scroll.clone();
        let painted = self.rows.clone();
        let ink = theme.accent;
        panel.child(canvas(|_, _, _| {}, move |_, (), window, cx| {
            let rect = owner.update(cx, |ui, _| selection(ui).0.gesture.as_ref()
                .and_then(|gesture| gesture.rectangle(viewport.bounds()))).ok().flatten();
            if let Some(rect) = rect {
                window.paint_quad(quad(rect, px(2.), rgba((ink << 8) | 0x20), px(1.), rgb(ink), BorderStyle::Solid));
            }

            let page = owner.clone();
            let scope_for_move = scope.clone();
            let viewport_for_move = viewport.clone();
            let rows_for_move = painted.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture { return; }
                let moved = page.update(cx, |ui, cx| {
                    let (state, selected) = selection(ui);
                    let Some(gesture) = state.gesture.as_mut() else { return false; };
                    if *gesture.scope != *scope_for_move {
                        state.gesture = None;
                        cx.notify();
                        return false;
                    }
                    if event.pressed_button != Some(MouseButton::Left) {
                        *selected = gesture.original.clone();
                        state.gesture = None;
                        cx.notify();
                        return false;
                    }
                    if gesture.update(event.position, viewport_for_move.bounds(), &rows_for_move.borrow(), selected) {
                        cx.notify();
                    }
                    gesture.moved
                }).unwrap_or(false);
                if moved { cx.stop_propagation(); }
            });

            let page = owner.clone();
            let scope = scope.clone();
            let viewport = viewport.clone();
            let painted = painted.clone();
            // Leave MouseUp capture intact so GPUI releases every armed click.
            // This last child runs first in the bubble phase and suppresses
            // row open/delete commands only for an actual completed marquee.
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble || event.button != MouseButton::Left { return; }
                let consumed = page.update(cx, |ui, cx| {
                    let (state, selected) = selection(ui);
                    let Some(mut gesture) = state.gesture.take() else { return false; };
                    if *gesture.scope == *scope {
                        gesture.update(event.position, viewport.bounds(), &painted.borrow(), selected);
                        if gesture.moved {
                            crate::record(serde_json::json!({
                                "event":"settings_list_marquee_commit", "selected":selected.len()
                            }));
                        }
                    }
                    if gesture.moved { cx.notify(); }
                    gesture.moved
                }).unwrap_or(false);
                if consumed { cx.stop_propagation(); }
            });
        }).absolute().inset_0().size_full())
    }
}

impl<K: Clone + Ord> Gesture<K> {
    pub(crate) fn update(
        &mut self, position: Point<Pixels>, viewport: Bounds<Pixels>,
        rows: &BTreeMap<K, Bounds<Pixels>>, selected: &mut BTreeSet<K>,
    ) -> bool {
        if position == self.current { return false; }
        self.current = position;
        if let Some(rect) = self.rectangle(viewport) {
            self.moved = true;
            let mut picked = if self.additive { self.original.clone() } else { BTreeSet::new() };
            picked.extend(rows.iter().filter(|(key, row)| self.scope.contains(*key)
                && row.intersects(&viewport) && row.intersects(&rect)).map(|(key, _)| key.clone()));
            *selected = picked;
        } else if self.moved {
            *selected = self.original.clone();
        }
        self.moved
    }
}

/// Child controls keep their normal click/drag recognition. Their presses do not
/// bubble into the collection's marquee. Row text still opens on a plain click.
pub(super) fn control(element: impl IntoElement) -> Div {
    div().flex_none().child(element)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}
