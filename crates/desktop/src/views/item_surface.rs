//! One icon selection affordance for directory and recycle item surfaces.
use crate::{ThemeSnapshot,ui_style};
use gpui::{prelude::*,*};
#[path = "item_surface_model.rs"]
mod model;
pub(crate) use model::SelectionIconMode;

pub(crate) fn selection_icon(
    icon:AnyElement,edge:f32,selected:bool,enabled:bool,theme:&ThemeSnapshot,
    on_toggle:impl Fn(&ClickEvent,&mut Window,&mut App)+'static,
)->AnyElement {
    selection_icon_with_mode(icon,edge,selected,enabled,SelectionIconMode::Replace,None,theme,on_toggle)
}

pub(crate) fn selection_icon_with_mode(
    icon:AnyElement,edge:f32,selected:bool,enabled:bool,mode:SelectionIconMode,
    control_hit:Option<crate::item_interaction::NameHit>,theme:&ThemeSnapshot,
    on_toggle:impl Fn(&ClickEvent,&mut Window,&mut App)+'static,
)->AnyElement {
    // The replacement owns the icon slot; the overlay owns only its painted check.
    // Hover changes opacity without changing either press target.
    let logo=div().size_full().child(icon)
        .when(enabled && mode.hide_icon_on_hover(),|d|d.group_hover("item-selection-icon",|d|d.opacity(0.)));
    let check=div().id("item-selection-toggle").absolute().top_0().left_0()
        .size(px(mode.target_edge(edge))).flex().items_center().justify_center()
        .opacity(if enabled && mode.show_checked_without_hover(selected) {1.} else {0.})
        .when(enabled,|d|d.group_hover(mode.hover_group(),|d|d.opacity(1.)))
        .child(ui_style::checkbox(selected,theme))
        .when(enabled,|d|d.cursor_pointer()
        .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
        .on_click(move|event,w,cx|{
            if !event.is_keyboard(){on_toggle(event,w,cx);}
            cx.stop_propagation();
        }));
    let check=if enabled {if let Some(hit)=control_hit {
        check.child(crate::drag_visuals::record_hit(hit))
    }else{check}}else{check};
    div().id("item-selection-icon").group("item-selection-icon").relative().size(px(edge)).flex_none()
        .child(logo).child(check).into_any_element()
}

/// The check uses the tile's origin in every zoom level, independently of the artwork.
pub(crate) fn tile_selection(selected: bool, hit: crate::item_interaction::NameHit,
    theme: &ThemeSnapshot, on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static)
    -> impl IntoElement {
    div().id("tile-selection-toggle").absolute().left(px(6.)).top(px(6.)).size(px(16.))
        .flex().items_center().justify_center().cursor_pointer()
        .opacity(if selected { 1. } else { 0. })
        .group_hover("directory-row", |control| control.opacity(1.))
        .child(ui_style::checkbox(selected, theme))
        .child(crate::drag_visuals::record_hit(hit))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |event, w, cx| {
            if !event.is_keyboard() { on_toggle(event, w, cx); }
            cx.stop_propagation();
        })
}
