//! Details headers and rows share one bounded horizontal viewport/offset.
use crate::{Browser, scrollbar, semantic};
use gpui::{prelude::*, *};
use std::{cell::RefCell, rc::Rc};

fn rail_geometry(bounds: Bounds<Pixels>, overflow: Pixels) -> (Pixels, scrollbar::Geometry) {
    let view = f32::from(bounds.size.width).max(0.);
    let inset = 6_f32.min(view / 4.);
    let geometry = scrollbar::Geometry::with_track(view, view + f32::from(overflow), view - inset * 2.);
    (bounds.left() + px(inset), geometry)
}

impl Browser {
    pub(crate) fn render_horizontal_scrollbar(
        &self, geometry: super::Geometry, content_width: f32, frame: &semantic::Frame, cx: &mut Context<Self>,
    ) -> AnyElement {
        let tab = &self.tabs[self.active];
        let viewport = geometry.viewport_width;
        if !matches!(geometry.kind, super::LayoutKind::Details | super::LayoutKind::List)
            || content_width <= viewport + 0.5 {
            tab.horizontal_grab.set(None);
            return div().h(px(0.)).flex_none().into_any_element();
        }
        let handle = tab.horizontal.clone();
        let session = tab.session.id;
        let maximum = (content_width - viewport).max(0.);
        let value = (-f32::from(handle.offset().x)).clamp(0., maximum);
        let focus = self.semantic_focus(36, cx);
        let key_focus = focus.clone();
        let mouse_focus = focus.clone();
        let bounds = Rc::new(RefCell::new(Bounds::<Pixels>::default()));
        let measured = bounds.clone();
        let pressed = bounds.clone();
        let grab = tab.horizontal_grab.clone();
        let pressed_grab = grab.clone();
        let capture_grab = grab.clone();
        let capture_bounds = bounds.clone();
        let capture_owner = cx.weak_entity();
        let paint_handle = handle.clone();
        let press_handle = handle.clone();
        let move_handle = handle.clone();
        let key_handle = handle.clone();
        let theme = self.theme.read(cx).clone();
        let rail = div().id("directory-horizontal-scrollbar").w_full().min_w_0()
            .h(px(12.)).flex_none().track_focus(&focus)
            .on_hover(cx.listener(|_, _: &bool, _, cx| cx.notify()))
            .child(canvas(move |b, _, _| *measured.borrow_mut() = b,
                move |b, _, w, cx| {
                    let (start, geometry) = rail_geometry(b, paint_handle.max_offset().width);
                    let left = geometry.thumb_top(-f32::from(paint_handle.offset().x));
                    let dragging=capture_grab.get().is_some();
                    let height = scrollbar::thumb_width(b.contains(&w.mouse_position()), dragging);
                    let alpha=scrollbar::opacity("horizontal-rail-fade",b,f32::from(paint_handle.offset().x),geometry.max_scroll,dragging,theme.reduce_motion,w,cx);
                    w.paint_quad(fill(b, scrollbar::ink(theme.raised,alpha)));
                    w.paint_quad(fill(Bounds::new(
                        point(start + px(left), b.top() + (b.size.height - px(height)) / 2.),
                        size(px(geometry.thumb), px(height))), scrollbar::ink(theme.muted,alpha))
                        .corner_radii(px(height / 2.)));
                    let owner = capture_owner.clone();
                    let bounds = capture_bounds.clone();
                    let grab = capture_grab.clone();
                    let scroll = move_handle.clone();
                    w.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if phase != DispatchPhase::Capture { return; }
                        let Some(offset) = grab.get() else { return; };
                        if e.pressed_button != Some(MouseButton::Left) { grab.set(None); return; }
                        let b = *bounds.borrow();
                        let (start, geometry) = rail_geometry(b, scroll.max_offset().width);
                        let x = geometry.scroll_at(f32::from(e.position.x - start) - offset);
                        let _ = owner.update(cx, |s, cx| {
                            if s.tabs[s.active].session.id != session { return; }
                            s.tabs[s.active].take_viewport_control("horizontal-drag");
                            scroll.set_offset(point(px(-x), scroll.offset().y));
                            cx.notify(); cx.stop_propagation();
                        });
                    });
                    let grab = capture_grab.clone();
                    w.on_mouse_event(move |_: &MouseUpEvent, phase, _, _| {
                        if phase == DispatchPhase::Capture { grab.set(None); }
                    });
                }).size_full())
            .on_mouse_down(MouseButton::Left, cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                if s.tabs[s.active].session.id != session { return; }
                let b = *pressed.borrow();
                let (start, geometry) = rail_geometry(b, press_handle.max_offset().width);
                let position = f32::from(e.position.x - start);
                let left = geometry.thumb_top(-f32::from(press_handle.offset().x));
                let grab = if position >= left && position <= left + geometry.thumb {
                    position - left
                } else { geometry.thumb / 2. };
                pressed_grab.set(Some(grab));
                s.tabs[s.active].take_viewport_control("horizontal-rail");
                let old = press_handle.offset();
                press_handle.set_offset(point(px(-geometry.scroll_at(position - grab)), old.y));
                w.focus(&mouse_focus);
                cx.notify(); cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                if !key_focus.is_focused(w) || s.tabs[s.active].session.id != session { return; }
                let old = key_handle.offset();
                let maximum = f32::from(key_handle.max_offset().width);
                let value = match e.keystroke.key.as_str() {
                    "left" => -f32::from(old.x) - 40.,
                    "right" => -f32::from(old.x) + 40.,
                    "home" => 0., "end" => maximum, _ => return,
                };
                s.tabs[s.active].take_viewport_control("horizontal-key");
                key_handle.set_offset(point(px(-value.clamp(0., maximum)), old.y));
                cx.notify(); cx.stop_propagation();
            }));
        semantic::element(rail, 36, 1, fm_platform_windows::accessibility::Role::Slider,
            fm_settings::localization::tr("文件列表水平滚动条"), Some(semantic::Route::Scroll { session, handle }),
            Some(focus), frame).numeric(value as f64, 0., maximum as f64).into_any_element()
    }
}
