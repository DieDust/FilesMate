//! Pane tabs share the top strip's insertion motion while keeping their pane identity.
use super::{Action, Browser, Shared, Strip, Target, TAB_GAP, route, tab_face};
use crate::{insertion_motion::tab_motion_slot, insertion_policy, ui_style};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

#[derive(Clone)]
struct TabDrag {
    origin: EntityId,
    pane: Target,
    tab: u64,
    pick_x: Rc<Cell<Pixels>>,
}

#[derive(Clone)]
pub(super) struct Preview {
    pub title: String,
    pub pinned: bool,
    pub width: f32,
    pub theme: ThemeSnapshot,
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        tab_face(&self.theme, self.pinned, true, self.title.clone())
            .w(px(self.width))
            .h(px(crate::chrome_ui::metrics(&self.theme).control_height - 6.))
            .bg(ui_style::surface(&self.theme, self.theme.panel))
            .border_color(rgb(self.theme.border))
            .shadow(ui_style::elevation::shadows(&self.theme, ui_style::elevation::Elevation::Floating))
    }
}

pub(super) fn source(
    element: Stateful<Div>,
    owner: EntityId,
    pane: Target,
    tab: u64,
    preview: Preview,
) -> Stateful<Div> {
    let drag = TabDrag { origin: owner, pane, tab, pick_x: Rc::new(Cell::new(px(0.))) };
    element.on_drag(drag, move |drag: &TabDrag, offset, _, cx| {
        drag.pick_x.set(offset.x);
        cx.new(|_| preview.clone())
    })
}

pub(super) fn destination(
    item: AnyElement,
    destination: Option<u64>,
    pane: Target,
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
    let owner = cx.weak_entity();
    let entity_id = cx.entity_id();
    let matches_pane = move |drag: &TabDrag| drag.origin == entity_id && drag.pane == pane;
    tab_motion_slot(&strip.motion, destination, item, theme, true, window, cx)
        .on_drag_move::<TabDrag>(move |event, _, cx| {
            let drag = event.drag(cx);
            if !matches_pane(drag) {
                return;
            }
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
                layout.hover_tab(destination.unwrap_or(0), drag.tab, Some(&order),
                    edge, pitch, event.bounds.contains(&event.event.position), positions.is_some())
            };
            if changed {
                let _ = owner.update(cx, |_, cx| cx.notify());
            }
        })
        .on_drop(cx.listener(move |host, drag: &TabDrag, window, cx| {
            if matches_pane(drag)
                && drop_model.borrow().slots[pane.slot].reorder_indices(drag.tab, destination).is_some()
            {
                let left = f32::from(window.mouse_position().x - drag.pick_x.get());
                drop_motion.borrow_mut().prepare_tab_drop(drag.tab, left);
                route(host, pane, Action::Reorder(drag.tab, destination), cx);
            }
        }))
}
