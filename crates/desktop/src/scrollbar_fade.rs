//! Paint-only visibility: never changes hit regions, scroll handles or admission.
use super::visibility::{self, Sample, Visibility};
use gpui::*;
use std::{cell::Cell, rc::Rc, time::{Duration, Instant}};
use crate::ui_style::motion::Spring;

pub(crate) fn animated_width(key: impl Into<ElementId>, bounds: Bounds<Pixels>, dragging: bool,
    motion_ms: u16, reduce_motion: bool, w: &mut Window) -> f32 {
    let hovered = bounds.contains(&w.mouse_position());
    let target = super::thumb_width(hovered, dragging);
    let duration = if reduce_motion || motion_ms == 0 { Duration::ZERO }
        else { Duration::from_millis(u64::from(motion_ms).clamp(80, 180)) };
    let now = Instant::now();
    if !duration.is_zero() {
        let view = w.current_view();
        w.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && hovered != bounds.contains(&event.position) { cx.notify(view); }
        });
        if dragging {
            w.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture { cx.notify(view); }
            });
        }
    }
    w.with_global_id(key.into(), |id, w| w.with_element_state(id, |motion: Option<Spring>, w| {
        let mut motion = motion.unwrap_or_else(|| Spring::new(target, now));
        let frame = motion.retarget(target, duration, now);
        if frame.active { w.request_animation_frame(); }
        (frame.value.clamp(3., 8.), motion)
    }))
}

#[derive(Default)]
struct State {
    policy: Visibility,
    scroll_input: Rc<Cell<Option<Instant>>>,
    wake_at: Option<Instant>,
    wake: Option<Task<()>>,
}

pub(crate) fn opacity(key: impl Into<ElementId>, bounds: Bounds<Pixels>, offset: f32,
    maximum: f32, dragging: bool, reduce_motion: bool, w: &mut Window, cx: &mut App) -> f32 {
    let hovered = bounds.contains(&w.mouse_position());
    let view = w.current_view();
    w.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture && (bounds.contains(&event.position) != hovered
            || dragging && event.pressed_button != Some(MouseButton::Left)) {
            cx.notify(view);
        }
    });
    if dragging {
        w.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture { cx.notify(view); }
        });
    }
    animate(key, w, cx, |state, _, now| {
        state.policy.sample(offset, maximum, hovered || dragging, reduce_motion, now)
    })
}

pub(crate) fn quiet_opacity(key: impl Into<ElementId>, bounds: Bounds<Pixels>,
    reduce_motion: bool, w: &mut Window, cx: &mut App) -> f32 {
    let view = w.current_view();
    animate(key, w, cx, |state, w, now| {
        let scroll_input = state.scroll_input.clone();
        // Keep this indicator quiet while the menu opens, resizes or receives
        // Windows commands. Only pointer scrolling starts the fade timer.
        w.on_mouse_event(move |event: &ScrollWheelEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && bounds.contains(&event.position) {
                scroll_input.set(Some(Instant::now()));
                cx.notify(view);
            }
        });
        visibility::after_activity(state.scroll_input.get(), reduce_motion, now)
    })
}

fn animate(key: impl Into<ElementId>, w: &mut Window, cx: &mut App,
    sample: impl FnOnce(&mut State, &mut Window, Instant) -> Sample) -> f32 {
    let view = w.current_view();
    w.with_global_id(key.into(), |id, w| w.with_element_state(id, |state: Option<State>, w| {
        let mut state = state.unwrap_or_default();
        let sample = sample(&mut state, w, Instant::now());
        if state.wake_at != sample.wake_at {
            // Removing the element or replacing a deadline cancels the old task.
            state.wake = sample.wake_at.map(|deadline| w.spawn(cx, async move |cx| {
                Timer::after(deadline.saturating_duration_since(Instant::now())).await;
                let _ = cx.update(|_, cx| cx.notify(view));
            }));
            state.wake_at = sample.wake_at;
        }
        if sample.animating { w.request_animation_frame(); }
        (sample.alpha, state)
    }))
}

pub(crate) fn ink(color: u32, alpha: f32) -> Hsla {
    let mut color: Hsla = rgb(color).into();
    color.a *= alpha;
    color
}
