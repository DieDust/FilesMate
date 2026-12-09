//! Selection starts in a bar gap, or on a bookmark with Shift held.
use crate::{Browser, settings_tab::{bookmarks::BookmarkKey, list_selection::Gesture}};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use std::{cell::RefCell, collections::{BTreeMap, BTreeSet}, rc::Rc};

#[derive(Default)]
pub(super) struct State {
    selected: BTreeSet<BookmarkKey>,
    drag: Option<Gesture<BookmarkKey>>,
    toggle: Option<BookmarkKey>,
}

#[derive(Default)]
pub(super) struct Layout {
    chips: Rc<RefCell<BTreeMap<BookmarkKey, Bounds<Pixels>>>>,
}

impl Layout {
    pub(super) fn chip(&self, key: BookmarkKey, content: AnyElement, selected: bool,
        theme: &ThemeSnapshot) -> AnyElement {
        let chips = self.chips.clone();
        div().relative().flex_none()
            .when(selected, |chip| chip.bg(rgb(theme.selected))
                .rounded(px(crate::ui_style::CornerRadii::new(theme).control)))
            .child(content)
            .child(canvas(move |bounds, _, _| {
                chips.borrow_mut().insert(key, bounds);
            }, |_, _, _, _| {}).absolute().inset_0().size_full())
            .into_any_element()
    }

    pub(super) fn attach(self, bar: Stateful<Div>, controls: f32, theme: &ThemeSnapshot,
        host: &Browser, cx: &mut Context<Browser>) -> Stateful<Div> {
        let owner = cx.weak_entity();
        let ink = theme.accent;
        let focus = host.semantic_focus(68712, cx);
        let pointer_focus = focus.clone();
        bar.track_focus(&focus)
            .capture_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                if !focus.is_focused(window) || !host.bookmark_bar_has_selection()
                    || event.keystroke.modifiers.modified() { return; }
                match event.keystroke.key.as_str() {
                    "delete" => { if !event.is_held { host.remove_bookmark_bar_selection(cx); } }
                    "escape" => {
                        host.functionality.bookmark_bar_selection = State::default();
                        cx.notify();
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .relative()
            .child(canvas(|_, _, _| {}, move |bounds, (), window, cx| {
                let mut viewport = bounds.intersect(&window.content_mask().bounds);
                viewport.size.width = (viewport.size.width - px(controls)).max(px(0.));
                if let Some(rect) = owner.upgrade().and_then(|host| host.read(cx).functionality
                    .bookmark_bar_selection.drag.as_ref().and_then(|drag| drag.rectangle(viewport))) {
                    window.paint_quad(quad(rect, px(2.), rgba((ink << 8) | 35),
                        px(1.), rgb(ink), BorderStyle::Solid));
                }

                let down = owner.clone();
                let chips = self.chips.clone();
                let focus = pointer_focus.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || event.button != MouseButton::Left
                        || !viewport.contains(&event.position) || cx.has_active_drag() { return; }
                    let measured = chips.borrow();
                    let item = measured.iter().find(|(_, bounds)| bounds.contains(&event.position)).map(|(key, _)| *key);
                    if item.is_some() && !event.modifiers.shift {
                        let _ = down.update(cx, |host, cx| {
                            let state = &mut host.functionality.bookmark_bar_selection;
                            if !state.selected.is_empty() {
                                *state = State::default();
                                cx.notify();
                            }
                        });
                        return;
                    }
                    if measured.is_empty() { return; }
                    let additive = event.modifiers.shift || event.modifiers.control;
                    let scope = Rc::new(measured.keys().copied().collect());
                    let handled = down.update(cx, |host, cx| {
                        if !host.preferences.read(cx).sidebar_writable() || host.current_chrome_menu().is_some() {
                            return false;
                        }
                        let state = &mut host.functionality.bookmark_bar_selection;
                        state.drag = Some(Gesture::begin(event.position, scope, state.selected.clone(), additive));
                        state.toggle = item;
                        window.focus(&focus);
                        cx.notify();
                        true
                    }).unwrap_or(false);
                    if handled && item.is_some() { cx.stop_propagation(); }
                });

                let moved = owner.clone();
                let chips = self.chips.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture { return; }
                    let consumed = moved.update(cx, |host, cx| {
                        let state = &mut host.functionality.bookmark_bar_selection;
                        let Some(drag) = state.drag.as_mut() else { return false; };
                        if event.pressed_button != Some(MouseButton::Left) || cx.has_active_drag() {
                            state.selected = std::mem::take(&mut drag.original);
                            state.drag = None;
                            state.toggle = None;
                            cx.notify();
                            return false;
                        }
                        if drag.update(event.position, viewport, &chips.borrow(), &mut state.selected) {
                            cx.notify();
                        }
                        drag.moved
                    }).unwrap_or(false);
                    if consumed { cx.stop_propagation(); }
                });

                let up = owner.clone();
                let chips = self.chips.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble || event.button != MouseButton::Left { return; }
                    let consumed = up.update(cx, |host, cx| {
                        let state = &mut host.functionality.bookmark_bar_selection;
                        let Some(mut drag) = state.drag.take() else { return false; };
                        drag.update(event.position, viewport, &chips.borrow(), &mut state.selected);
                        let item = state.toggle.take();
                        if !drag.moved {
                            if let Some(item) = item {
                                if !state.selected.remove(&item) { state.selected.insert(item); }
                            } else if !event.modifiers.control && !event.modifiers.shift {
                                state.selected.clear();
                            }
                        }
                        cx.notify();
                        drag.moved || item.is_some()
                    }).unwrap_or(false);
                    if consumed { cx.stop_propagation(); }
                });
            }).absolute().inset_0().size_full())
    }
}

impl Browser {
    pub(super) fn bookmark_bar_selected(&self, key: BookmarkKey) -> bool {
        self.functionality.bookmark_bar_selection.selected.contains(&key)
    }

    pub(crate) fn bookmark_bar_has_selection(&self) -> bool {
        !self.functionality.bookmark_bar_selection.selected.is_empty()
    }

    pub(crate) fn remove_bookmark_bar_selection(&mut self, cx: &mut Context<Self>) {
        let selected = self.functionality.bookmark_bar_selection.selected.clone();
        if self.remove_managed_bookmarks(&selected, cx) {
            self.functionality.bookmark_bar_selection = State::default();
            cx.notify();
        }
    }

    pub(super) fn open_bookmark_bar_context(&mut self, point: Point<Pixels>, cx: &mut Context<Self>) {
        self.approved_chrome.anchors.insert("bookmark-bar-menu", point);
        self.refresh_main_menu("bookmark-bar-menu", cx);
    }
}
