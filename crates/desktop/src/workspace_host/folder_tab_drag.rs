//! Pane tabs share the top strip's insertion motion while keeping their pane identity,
//! and can move freely across panes, split drop zones, top window tab bars, and new windows.
use super::{
    Action, Browser, Shared, Strip, Target, TAB_GAP, accept_moved_folder_tab,
    accept_top_tab_drop, can_accept_top_tab, route, tab_face,
};
use crate::{insertion_motion::tab_motion_slot, insertion_policy, ui_style};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Clone)]
pub(crate) struct FolderTabDrag {
    pub(crate) owner: WeakEntity<Browser>,
    pub(crate) group: u64,
    pub(crate) origin: EntityId,
    pub(crate) pane: Target,
    pub(crate) tab: u64,
    pub(crate) pinned: bool,
    pub(crate) label: String,
    pub(crate) pick_x: Rc<Cell<Pixels>>,
    pub(crate) handled: Rc<Cell<bool>>,
}

impl FolderTabDrag {
    pub(crate) fn owner(&self) -> &WeakEntity<Browser> {
        &self.owner
    }

    pub(crate) fn belongs_to(&self, owner: EntityId, group: u64) -> bool {
        self.owner.entity_id() == owner && self.group == group
    }

    pub(crate) fn can_leave_pane(&self) -> bool {
        !self.pinned && !self.handled.get()
    }
}

#[derive(Clone)]
pub(super) struct Preview {
    pub title: String,
    pub pinned: bool,
    pub show_icon: bool,
    pub width: f32,
    pub theme: ThemeSnapshot,
}

struct LivePreview {
    preview: Preview,
    #[cfg(windows)]
    _overlay: Rc<RefCell<crate::tab_drag_overlay::Overlay>>,
}

impl Render for LivePreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        tab_face(&self.preview.theme, self.preview.pinned, self.preview.show_icon, true, self.preview.title.clone())
            .w(px(self.preview.width))
            .h(px(crate::chrome_ui::metrics(&self.preview.theme).control_height - 6.))
            .bg(ui_style::surface(&self.preview.theme, self.preview.theme.panel))
            .border_color(rgb(self.preview.theme.border))
            .shadow(ui_style::elevation::shadows(
                &self.preview.theme,
                ui_style::elevation::Elevation::Floating,
            ))
    }
}

pub(super) fn source(
    element: Stateful<Div>,
    outer_owner: WeakEntity<Browser>,
    group: u64,
    origin: EntityId,
    pane: Target,
    tab: u64,
    pinned: bool,
    preview: Preview,
) -> Stateful<Div> {
    let drag = FolderTabDrag {
        owner: outer_owner,
        group,
        origin,
        pane,
        tab,
        pinned,
        label: preview.title.clone(),
        pick_x: Rc::new(Cell::new(px(0.))),
        handled: Rc::new(Cell::new(false)),
    };
    element.cursor_grab().on_drag(drag, move |drag: &FolderTabDrag, offset, w, cx| {
        drag.pick_x.set(offset.x);
        #[cfg(windows)]
        let overlay = Rc::new(RefCell::new(crate::tab_drag_overlay::Overlay::default()));
        #[cfg(windows)]
        if !drag.pinned {
            crate::tab_detach::arm_folder_tab(
                drag.clone(),
                preview.title.clone(),
                preview.theme.clone(),
                offset,
                &overlay,
                w,
                cx,
            );
        }
        cx.new(|_| LivePreview {
            preview: preview.clone(),
            #[cfg(windows)]
            _overlay: overlay,
        })
    })
}

pub(super) fn destination(
    item: AnyElement,
    destination: Option<u64>,
    pane: Target,
    outer_owner: WeakEntity<Browser>,
    sharing: &Shared,
    strip: &Strip,
    theme: &ThemeSnapshot,
    window: &Window,
    cx: &mut Context<Browser>,
) -> Stateful<Div> {
    let motion = strip.motion.clone();
    let drop_motion = motion.clone();
    let drag_model = sharing.clone();
    let drop_model = sharing.clone();
    let hover_folder = strip.drop_hover.clone();
    let hover_top = strip.drop_hover.clone();
    let drop_hover_folder = strip.drop_hover.clone();
    let drop_hover_top = strip.drop_hover.clone();
    let owner = cx.weak_entity();
    let owner_top = owner.clone();
    let entity_id = cx.entity_id();
    let outer_id = outer_owner.entity_id();
    let outer_check_move = outer_owner.clone();
    let matches_pane = move |drag: &FolderTabDrag| {
        drag.origin == entity_id && drag.pane == pane
    };
    tab_motion_slot(&strip.motion, destination, item, theme, true, window, cx)
        .on_drag_move::<FolderTabDrag>(move |event, _, cx| {
            let drag = event.drag(cx);
            if drag.handled.get() {
                return;
            }
            if matches_pane(drag) {
                let model = drag_model.borrow();
                let slot = &model.slots[pane.slot];
                let positions = slot.reorder_indices(drag.tab, destination);
                let edge = insertion_policy::tab_edge(
                    positions.map(|(from, _)| from),
                    positions.and_then(|(_, to)| destination.map(|_| to)),
                );
                let order: Vec<_> = slot.tabs.iter().map(|tab| tab.id).collect();
                drop(model);
                let changed = {
                    let mut layout = motion.borrow_mut();
                    let pitch = layout.tab_extent(drag.tab).unwrap_or(0.) + TAB_GAP;
                    layout.hover_tab(
                        destination.unwrap_or(0),
                        drag.tab,
                        Some(&order),
                        edge,
                        pitch,
                        event.bounds.contains(&event.event.position),
                        positions.is_some(),
                    )
                };
                if changed {
                    let _ = owner.update(cx, |_, cx| cx.notify());
                }
                return;
            }
            if !drag.can_leave_pane() {
                return;
            }
            let inside = event.bounds.contains(&event.event.position);
            let prev = hover_folder.get();
            let next = if inside {
                Some(destination)
            } else if prev == Some(destination) {
                None
            } else {
                prev
            };
            if prev != next {
                hover_folder.set(next);
                let _ = owner.update(cx, |_, cx| cx.notify());
            }
        })
        .on_drag_move::<crate::navigation::TabDrag>(move |event, _, cx| {
            let drag = event.drag(cx);
            if drag.handled.get() || drag.source.entity_id() != outer_id || drag.session == pane.session {
                return;
            }
            let allowed = outer_check_move
                .upgrade()
                .is_some_and(|host| can_accept_top_tab(host.read(cx), drag, pane));
            let inside = allowed && event.bounds.contains(&event.event.position);
            let prev = hover_top.get();
            let next = if inside {
                Some(destination)
            } else if prev == Some(destination) {
                None
            } else {
                prev
            };
            if prev != next {
                hover_top.set(next);
                let _ = owner_top.update(cx, |_, cx| cx.notify());
            }
        })
        .on_drop(cx.listener(move |host, drag: &FolderTabDrag, window, cx| {
            drop_hover_folder.set(None);
            if drag.handled.get() {
                return;
            }
            if matches_pane(drag) {
                if drop_model.borrow().slots[pane.slot]
                    .reorder_indices(drag.tab, destination)
                    .is_some()
                {
                    let left = f32::from(window.mouse_position().x - drag.pick_x.get());
                    drop_motion.borrow_mut().prepare_tab_drop(drag.tab, left);
                    drag.handled.set(true);
                    route(host, pane, Action::Reorder(drag.tab, destination), cx);
                    cx.stop_propagation();
                }
                return;
            }
            if drag.can_leave_pane() && accept_moved_folder_tab(host, pane, destination, drag, cx) {
                drag.handled.set(true);
                cx.stop_propagation();
            }
        }))
        .on_drop(cx.listener(move |host, drag: &crate::navigation::TabDrag, _, cx| {
            drop_hover_top.set(None);
            if drag.handled.get() {
                return;
            }
            if accept_top_tab_drop(host, pane, destination, drag, cx) {
                drag.handled.set(true);
                cx.stop_propagation();
            }
        }))
}

/// Attach append-to-strip drop & hover handlers across the entire folder-tab bar container,
/// so dropping anywhere on the blank strip (not just on an existing tab chip) inserts cleanly.
pub(super) fn strip_container(
    container: Stateful<Div>,
    pane: Target,
    outer_owner: WeakEntity<Browser>,
    sharing: &Shared,
    strip: &Strip,
    cx: &mut Context<Browser>,
) -> Stateful<Div> {
    let entity_id = cx.entity_id();
    let outer_id = outer_owner.entity_id();
    let outer_check_move = outer_owner.clone();
    let hover_folder = strip.drop_hover.clone();
    let hover_top = strip.drop_hover.clone();
    let drop_hover_folder = strip.drop_hover.clone();
    let drop_hover_top = strip.drop_hover.clone();
    let owner = cx.weak_entity();
    let owner_top = owner.clone();
    let drop_model = sharing.clone();
    let drop_motion = strip.motion.clone();
    let matches_pane = move |drag: &FolderTabDrag| {
        drag.origin == entity_id && drag.pane == pane
    };
    container
        .on_drag_move::<FolderTabDrag>(move |event, _, cx| {
            let drag = event.drag(cx);
            if drag.handled.get() || matches_pane(drag) || !drag.can_leave_pane() {
                return;
            }
            let inside = event.bounds.contains(&event.event.position);
            let prev = hover_folder.get();
            let next = if inside {
                Some(None)
            } else if prev == Some(None) {
                None
            } else {
                prev
            };
            if prev != next {
                hover_folder.set(next);
                let _ = owner.update(cx, |_, cx| cx.notify());
            }
        })
        .on_drag_move::<crate::navigation::TabDrag>(move |event, _, cx| {
            let drag = event.drag(cx);
            if drag.handled.get() || drag.source.entity_id() != outer_id || drag.session == pane.session {
                return;
            }
            let allowed = outer_check_move
                .upgrade()
                .is_some_and(|host| can_accept_top_tab(host.read(cx), drag, pane));
            let inside = allowed && event.bounds.contains(&event.event.position);
            let prev = hover_top.get();
            let next = if inside {
                Some(None)
            } else if prev == Some(None) {
                None
            } else {
                prev
            };
            if prev != next {
                hover_top.set(next);
                let _ = owner_top.update(cx, |_, cx| cx.notify());
            }
        })
        .on_drop(cx.listener(move |host, drag: &FolderTabDrag, window, cx| {
            drop_hover_folder.set(None);
            if drag.handled.get() {
                return;
            }
            if matches_pane(drag) {
                if drop_model.borrow().slots[pane.slot]
                    .reorder_indices(drag.tab, None)
                    .is_some()
                {
                    let left = f32::from(window.mouse_position().x - drag.pick_x.get());
                    drop_motion.borrow_mut().prepare_tab_drop(drag.tab, left);
                    drag.handled.set(true);
                    route(host, pane, Action::Reorder(drag.tab, None), cx);
                    cx.stop_propagation();
                }
                return;
            }
            if drag.can_leave_pane() && accept_moved_folder_tab(host, pane, None, drag, cx) {
                drag.handled.set(true);
                cx.stop_propagation();
            }
        }))
        .on_drop(cx.listener(move |host, drag: &crate::navigation::TabDrag, _, cx| {
            drop_hover_top.set(None);
            if drag.handled.get() {
                return;
            }
            if accept_top_tab_drop(host, pane, None, drag, cx) {
                drag.handled.set(true);
                cx.stop_propagation();
            }
        }))
}
