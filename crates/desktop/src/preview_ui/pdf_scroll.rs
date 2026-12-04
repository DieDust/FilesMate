//! Pointer and wheel input for the shared PDF viewport.
use crate::{scrollbar, ui_style};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc, time::{Duration, Instant}};

#[derive(Clone, Copy)]
struct Wheel {
    target: f32,
    updated: Instant,
}

#[derive(Clone, Copy)]
struct Hand {
    button: MouseButton,
    origin: Point<Pixels>,
    offset: Point<Pixels>,
    dragging: bool,
}

#[derive(Clone, Copy)]
struct Thumb {
    grab: f32,
    moved: Instant,
}

#[derive(Clone, Default)]
pub(super) struct Motion {
    wheel: Rc<Cell<Option<Wheel>>>,
    hand: Rc<Cell<Option<Hand>>>,
    thumb: Rc<Cell<Option<Thumb>>>,
}

impl Motion {
    pub fn stop_wheel(&self) {
        self.wheel.set(None);
    }

    pub fn scrubbing(&self) -> bool {
        self.thumb.get().is_some_and(|drag| drag.moved.elapsed() < Duration::from_millis(70))
    }

    pub fn advance(&self, scroll: &ScrollHandle, window: &Window) {
        if self.scrubbing() { window.request_animation_frame(); }
        let Some(mut wheel) = self.wheel.get() else { return; };
        let now = Instant::now();
        let target = wheel.target.min(f32::from(scroll.max_offset().height));
        let old = scroll.offset();
        let (position, active) = eased(-f32::from(old.y), target, (now - wheel.updated).as_secs_f32());
        scroll.set_offset(point(old.x, px(-position)));
        wheel.updated = now;
        self.wheel.set(active.then_some(wheel));
        if active { window.request_animation_frame(); }
    }

    pub fn input(
        &self, viewport: Hitbox, scroll: ScrollHandle, reduced_motion: bool,
        on_zoom: super::pdf_reader::OnZoom, window: &mut Window,
    ) {
        let wheel_hit = viewport.clone();
        let motion = self.clone();
        let wheel_scroll = scroll.clone();
        window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture || !wheel_hit.should_handle_scroll(window) { return; }
            let delta = event.delta.pixel_delta(px(38.));
            let m = event.modifiers;
            if let Some(inward) = super::zoom_wheel::direction(
                [f32::from(delta.x), f32::from(delta.y)], m.control, m.platform, m.alt, m.shift,
            ) {
                motion.stop_wheel();
                if on_zoom(inward, cx) { cx.stop_propagation(); }
                return;
            }
            if reduced_motion || event.delta.precise() || m.modified()
                || delta.y == px(0.) || delta.x.abs() > delta.y.abs() {
                motion.stop_wheel();
                return;
            }
            let maximum = f32::from(wheel_scroll.max_offset().height);
            if maximum <= 0. || motion.hand.get().is_some() || motion.thumb.get().is_some() { return; }
            let current = -f32::from(wheel_scroll.offset().y);
            let pending = motion.wheel.get().map_or(current, |wheel| wheel.target);
            let target = (pending - f32::from(delta.y)).clamp(0., maximum);
            motion.wheel.set(Some(Wheel { target, updated: Instant::now() - Duration::from_millis(12) }));
            // Input dispatch has no rendered view. Request the first paint here;
            // advance() schedules subsequent frames while laying out the viewport.
            window.refresh();
            cx.stop_propagation();
        });

        let hand = self.clone();
        let press_scroll = scroll.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            // Bubble gives actual PDF glyph selection and overview buttons first
            // refusal. Blank paper and the gutter fall through to the hand.
            if phase != DispatchPhase::Bubble || !viewport.is_hovered(window)
                || !matches!(event.button, MouseButton::Left | MouseButton::Middle)
                || event.modifiers.modified() { return; }
            let maximum = press_scroll.max_offset();
            if maximum.height <= px(0.) && maximum.width <= px(0.) { return; }
            hand.stop_wheel();
            hand.hand.set(Some(Hand {
                button: event.button, origin: event.position, offset: press_scroll.offset(), dragging: false,
            }));
            if event.button == MouseButton::Middle { cx.stop_propagation(); }
        });
        let hand = self.hand.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture { return; }
            let Some(mut drag) = hand.get() else { return; };
            if event.pressed_button != Some(drag.button) {
                hand.set(None);
                window.refresh();
                return;
            }
            let delta = event.position - drag.origin;
            if !drag.dragging && delta.x.abs().max(delta.y.abs()) < px(3.) { return; }
            drag.dragging = true;
            hand.set(Some(drag));
            let maximum = scroll.max_offset();
            let x = (drag.offset.x + delta.x).clamp(-maximum.width, px(0.));
            let y = (drag.offset.y + delta.y).clamp(-maximum.height, px(0.));
            scroll.set_offset(point(x, y));
            window.refresh();
            cx.stop_propagation();
        });
        let hand = self.hand.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture { return; }
            if let Some(drag) = hand.get().filter(|drag| drag.button == event.button) {
                hand.set(None);
                window.refresh();
                if drag.dragging { cx.stop_propagation(); }
            }
        });
    }

    pub fn cursor(&self) -> CursorStyle {
        if self.hand.get().is_some_and(|hand| hand.dragging) { CursorStyle::ClosedHand }
        else { CursorStyle::OpenHand }
    }

    pub fn rail(&self, scroll: ScrollHandle, theme: &ThemeSnapshot) -> AnyElement {
        let motion = self.clone();
        let track = ui_style::blend(theme.muted, theme.panel, 0.13);
        let thumb = ui_style::blend(theme.muted, theme.panel, 0.65);
        let accent = theme.accent;
        div().id("pdf-document-scrollbar").w(px(14.)).h_full().flex_none()
            .child(canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |bounds, hit, window, _| {
                    let inset = px(4.).min(bounds.size.height / 4.);
                    let view = f32::from(scroll.bounds().size.height);
                    let maximum = f32::from(scroll.max_offset().height);
                    let geometry = scrollbar::Geometry::with_track(
                        view, view + maximum, f32::from(bounds.size.height - inset * 2.),
                    );
                    if maximum <= 0.5 || geometry.travel <= 0. { return; }
                    let top = bounds.top() + inset;
                    let active = motion.thumb.get().is_some();
                    let hovered = hit.is_hovered(window);
                    let width = px(if active || hovered { 8. } else { 5. });
                    let x = bounds.center().x - width / 2.;
                    window.paint_quad(fill(
                        Bounds::new(point(x, top), size(width, bounds.size.height - inset * 2.)), rgb(track),
                    ).corner_radii(width / 2.));
                    let cursor = geometry.thumb_top(-f32::from(scroll.offset().y));
                    window.paint_quad(fill(
                        Bounds::new(point(x, top + px(cursor)), size(width, px(geometry.thumb))),
                        rgb(if active || hovered { accent } else { thumb }),
                    ).corner_radii(width / 2.));
                    window.set_cursor_style(CursorStyle::PointingHand, &hit);
                    let press = motion.clone();
                    let press_scroll = scroll.clone();
                    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture || event.button != MouseButton::Left
                            || !hit.is_hovered(window) { return; }
                        press.stop_wheel();
                        let y = f32::from(event.position.y - top);
                        let grab = if (cursor..=cursor + geometry.thumb).contains(&y) { y - cursor }
                            else { geometry.thumb / 2. };
                        press.thumb.set(Some(Thumb { grab, moved: Instant::now() }));
                        move_thumb(&press_scroll, geometry, y - grab);
                        window.refresh();
                        cx.stop_propagation();
                    });
                    let dragged = motion.thumb.clone();
                    let drag_scroll = scroll.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture { return; }
                        let Some(mut drag) = dragged.get() else { return; };
                        if event.pressed_button != Some(MouseButton::Left) {
                            dragged.set(None);
                            window.refresh();
                            return;
                        }
                        if move_thumb(&drag_scroll, geometry, f32::from(event.position.y - top) - drag.grab) {
                            drag.moved = Instant::now();
                            dragged.set(Some(drag));
                            window.refresh();
                        }
                        cx.stop_propagation();
                    });
                    let released = motion.thumb.clone();
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture && event.button == MouseButton::Left
                            && released.take().is_some() {
                            window.refresh();
                            cx.stop_propagation();
                        }
                    });
                },
            ).size_full()).into_any_element()
    }
}

fn move_thumb(scroll: &ScrollHandle, geometry: scrollbar::Geometry, position: f32) -> bool {
    let previous = scroll.offset();
    let next = point(previous.x, px(-geometry.scroll_at(position)));
    if next == previous { return false; }
    scroll.set_offset(next);
    true
}

fn eased(position: f32, target: f32, seconds: f32) -> (f32, bool) {
    let distance = target - position;
    if distance.abs() <= 0.35 { return (target, false); }
    let step = 1. - (-seconds.clamp(0.002, 0.05) / 0.048).exp();
    (position + distance * step, true)
}

#[cfg(test)]
mod tests {
    use super::eased;

    #[test]
    fn discrete_scroll_settles_without_overshooting_or_running_in_idle() {
        for target in [120., -120.] {
            let mut position = 0.;
            let mut moving = true;
            for _ in 0..40 {
                let (next, active) = eased(position, target, 1. / 60.);
                assert!((target - next).abs() <= (target - position).abs());
                position = next;
                moving = active;
            }
            assert_eq!(position, target);
            assert!(!moving);
        }
    }
}
