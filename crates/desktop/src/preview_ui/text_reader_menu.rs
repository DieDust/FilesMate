use super::Shared;
use crate::{
    chrome_ui::{menu::{MenuEvent, MenuView}, model::{Item, Model}},
    ui_catalog::Glyph,
};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use std::rc::Rc;

const COPY: u64 = 1;
const COPY_ALL: u64 = 2;
const SELECT_ALL: u64 = 3;

pub(super) struct Menu {
    view: Entity<MenuView>,
    _events: Subscription,
}

pub(super) fn open(shared: &Shared, position: Point<Pixels>, theme: &ThemeSnapshot,
    window: &mut Window, cx: &mut App) {
    use fm_settings::localization::tr;

    let (focus, document, selected) = {
        let mut state = shared.borrow_mut();
        if !state.active || state.source.is_empty() { return; }
        let Some(focus) = state.body_focus.clone() else { return; };
        state.dragging = false;
        (focus, state.document, state.selected_text().is_some())
    };
    let actions = [
        (COPY, tr("复制"), Glyph::Copy, selected),
        (COPY_ALL, tr("preview.copy_all"), Glyph::Copy, true),
        (SELECT_ALL, tr("全选"), Glyph::Check, true),
    ];
    let view = cx.new(|cx| {
        let model = Model::plain(actions.iter().map(|(id, label, _, enabled)| {
            Item::command(*id, *label).enabled(*enabled)
        }).collect());
        let mut menu = MenuView::new(theme.clone(), model, position, cx);
        menu.animate_entry = false;
        menu.icons = actions.iter().map(|(id, _, icon, _)| (*id, (*icon).into())).collect();
        menu
    });
    let owner = window.window_handle();
    let weak = Rc::downgrade(shared);
    let events = cx.subscribe(&view, move |view, event: &MenuEvent, cx| {
        let Some(shared) = weak.upgrade() else { return; };
        let text = {
            let mut state = shared.borrow_mut();
            if !state.active || state.document != document
                || state.menu.as_ref().is_none_or(|menu| menu.view != view)
            {
                return;
            }
            let text = match event {
                MenuEvent::Invoke(COPY) => state.selected_text().map(str::to_owned),
                MenuEvent::Invoke(COPY_ALL) => Some(state.source.to_string()),
                MenuEvent::Invoke(SELECT_ALL) => { state.select_all(); None }
                MenuEvent::Dismissed => None,
                _ => return,
            };
            state.menu = None;
            text
        };
        if let Some(text) = text { cx.write_to_clipboard(ClipboardItem::new_string(text)); }
        let _ = owner.update(cx, |_, window, cx| {
            let restore = !matches!(event, MenuEvent::Dismissed) || view.read(cx).owns_focus(window, cx);
            if restore && window.is_window_active() { window.focus(&focus); }
            window.refresh();
        });
    });
    window.focus(&view.focus_handle(cx));
    shared.borrow_mut().menu = Some(Menu { view, _events: events });
    window.refresh();
}

pub(super) fn dismiss(shared: &Shared, window: &mut Window, _cx: &mut App) -> bool {
    let mut state = shared.borrow_mut();
    if state.menu.take().is_none() { return false; }
    if let Some(focus) = &state.body_focus { window.focus(focus); }
    window.refresh();
    true
}

pub(super) fn overlay(shared: &Shared, window: &Window) -> Option<AnyElement> {
    let view = shared.borrow().menu.as_ref()?.view.clone();
    let viewport = window.viewport_size();
    Some(deferred(anchored().position_mode(AnchoredPositionMode::Window)
        .position(point(px(0.), px(0.)))
        .child(div().relative().w(viewport.width).h(viewport.height).child(view)))
        .with_priority(340).into_any_element())
}
