//! Paint-only visibility: never changes hit regions, scroll handles or admission.
use super::visibility::{self, Sample, Visibility};
use gpui::*;
use std::{cell::Cell, rc::Rc, time::Instant};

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
