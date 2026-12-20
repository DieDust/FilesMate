//! Keep a five-row minimum, then stretch both lists to the bottom of their shared section.
use super::*;
use std::{cell::Cell, rc::Rc};

#[derive(Default)]
pub(super) struct State {
    handles: [ScrollHandle; 3],
    hover: [Rc<Cell<bool>>; 3],
    pub(super) grab: Rc<Cell<Option<(usize, f32)>>>,
}

pub(super) fn section(host: &Browser, width: f32, title: &str, heading: Option<AnyElement>, empty: &str,
    items: Vec<AnyElement>, tools: Option<AnyElement>, slot: usize,
    t: &ThemeSnapshot, cx: &mut Context<Browser>) -> AnyElement {
    let m = ui_style::Metrics::new(t);
    // Use a definite header width: percentage/intrinsic sizing let nonempty rows move the tools.
    let heading = heading.unwrap_or_else(|| div().min_w_0().whitespace_normal()
        .text_size(px(t.font_size * 1.15)).font_weight(FontWeight::SEMIBOLD)
        .child(fm_settings::localization::placeholder(title)).into_any_element());
    let header = div().w(px(width)).min_w_0().min_h(px(m.control_height + 4.)).flex_none()
        .flex().flex_wrap().justify_between().items_center().gap(px(t.gap))
        .child(div().min_w_0().max_w_full().flex().items_center().gap(px(t.gap))
            .child(div().size(px(28.)).flex_none().rounded(px(7.))
                .border_1().border_color(rgb(ui_style::blend(t.accent, t.canvas, 0.16)))
                .bg(ui_style::surface(t, ui_style::blend(t.accent, t.canvas, 0.10)))
                .flex().items_center().justify_center()
                .child((if slot==2 {crate::chrome_ui::Icon::Bookmark} else {ui_catalog::Glyph::History.into()}).render(t, t.font_size.max(16.), t.accent)))
            .child(heading))
        .children(tools.map(|tool| div().flex_none().flex().items_center().child(tool)));
    let scroll = host.workspace_policy.home.recent_scroll.handles[slot].clone();
    let hover = host.workspace_policy.home.recent_scroll.hover[slot].clone();
    let grab = host.workspace_policy.home.recent_scroll.grab.clone();
    let min_height = super::sections::layout::recent_viewport_height(width,
        t.font_size, t.details_font_size, t.gap);
    let is_empty = items.is_empty();
    let list = div().w_full().min_w_0().flex().flex_col().flex_none().gap(px(t.gap * 0.5)).children(items);
    let list = if is_empty {
        div().w_full().min_w_0().pr(px(super::sections::layout::RECENT_RAIL_WIDTH))
            .text_color(rgb(t.muted)).child(fm_settings::localization::placeholder(empty).to_owned())
    } else { list };
    let painted_scroll = scroll.clone(); let painted_hover = hover.clone(); let painted_grab = grab.clone();
    let ink = t.muted;
    let reduce_motion=t.reduce_motion;
    let paint = canvas(|bounds, _, _| bounds, move |_, _, window, cx| {
        // Register for the complete drag, even while the pointer leaves the narrow rail.
        let moving_scroll = painted_scroll.clone(); let moving_grab = painted_grab.clone();
        let view = window.current_view();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture {return;}
            let Some((owner, fraction)) = moving_grab.get() else {return;};
            if owner != slot {return;}
            if !event.dragging() {moving_grab.set(None); cx.notify(view); return;}
            let bounds = moving_scroll.bounds();
            let overflow = f32::from(moving_scroll.max_offset().height);
            let y = f32::from(event.position.y - bounds.top());
            let offset = crate::scroll_drag::offset(f32::from(bounds.size.height),
                f32::from(bounds.size.height) + overflow, y, fraction);
            moving_scroll.set_offset(point(px(0.), px(-offset)));
            cx.notify(view); cx.stop_propagation();
        });
        let release = painted_grab.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && event.button == MouseButton::Left
                && release.get().is_some_and(|(owner, _)| owner == slot) {
                release.set(None); cx.notify(view);
            }
        });
        let bounds = painted_scroll.bounds();
        let overflow = f32::from(painted_scroll.max_offset().height);
        if overflow <= 0. {return;}
        let geometry = crate::scrollbar::Geometry::new(f32::from(bounds.size.height),
            f32::from(bounds.size.height) + overflow);
        let top = geometry.thumb_top(-f32::from(painted_scroll.offset().y));
        let width = crate::scrollbar::thumb_width(painted_hover.get(),
            painted_grab.get().is_some_and(|(owner, _)| owner == slot));
        let rail_bounds=Bounds::new(point(bounds.right()-px(super::sections::layout::RECENT_RAIL_WIDTH),bounds.top()),
            size(px(super::sections::layout::RECENT_RAIL_WIDTH),bounds.size.height));
        let alpha=crate::scrollbar::opacity(("home-recent-fade",slot),rail_bounds,f32::from(painted_scroll.offset().y),overflow,
            painted_grab.get().is_some_and(|(owner,_)|owner==slot),reduce_motion,window,cx);
        window.paint_quad(fill(Bounds::new(point(bounds.right() - px(width), bounds.top() + px(top)),
            size(px(width), px(geometry.thumb))), crate::scrollbar::ink(ink,alpha)).corner_radii(px(width / 2.)));
    }).absolute().top_0().left_0().size_full();
    let down_scroll = scroll.clone(); let down_grab = grab.clone();
    // Exclude the list's intrinsic height from the flex calculation. Otherwise
    // the page grows to the entire history while its inner wheel handler traps scrolling.
    let viewport = div().id(("home-recent-viewport",slot)).w(px(width)).min_w_0()
        .min_h(px(min_height)).flex_1().relative()
        .child(div().id(("home-recent-records", slot)).absolute().inset_0().size_full().overflow_y_scroll().track_scroll(&scroll)
            .child(list))
        .child(paint)
        .child(div().id(("home-recent-rail", slot)).absolute().right_0().top_0().bottom_0()
            .w(px(super::sections::layout::RECENT_RAIL_WIDTH))
            .on_hover(cx.listener(move |_, over: &bool, _, cx| {hover.set(*over); cx.notify();}))
            .on_mouse_down(MouseButton::Left, cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                let bounds = down_scroll.bounds(); let overflow = f32::from(down_scroll.max_offset().height);
                if overflow <= 0. {return;}
                let height = f32::from(bounds.size.height);
                let geometry = crate::scrollbar::Geometry::new(height, height + overflow);
                let y = f32::from(event.position.y - bounds.top());
                let fraction = crate::scroll_drag::grab_fraction(geometry, -f32::from(down_scroll.offset().y), y);
                down_grab.set(Some((slot, fraction)));
                down_scroll.set_offset(point(px(0.), px(-crate::scroll_drag::offset(height, height + overflow, y, fraction))));
                cx.notify(); cx.stop_propagation();
            })))
        // Change one offset per wheel event. With nested GPUI scrollers a
        // bubble-only stop can also swallow the list's own scroll listener.
        .capture_scroll_wheel(cx.listener(move |_, event: &ScrollWheelEvent, window, cx| {
            let overflow = f32::from(scroll.max_offset().height);
            if overflow <= 0. { return; }
            let delta = f32::from(event.delta.pixel_delta(window.line_height()).y);
            if delta == 0. { return; }
            let y = f32::from(scroll.offset().y);
            let next = (y + delta).clamp(-overflow, 0.);
            if next != y {
                scroll.set_offset(point(px(0.), px(next)));
                cx.notify();
            }
            cx.stop_propagation();
        }));
    div().w(px(width)).min_w_0().flex_grow().flex_shrink_0().flex().flex_col().gap(px(t.gap))
        .border_t_1().border_color(rgb(ui_style::blend(t.border, t.canvas, 0.50))).pt(px(t.gap * 2.))
        .child(header).child(viewport).into_any_element()
}
