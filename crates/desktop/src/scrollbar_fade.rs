//! Paint-only visibility: never changes hit regions, scroll handles or admission.
use super::visibility::Visibility;
use gpui::*;
use std::time::Instant;
#[derive(Default)]
struct State { policy: Visibility, wake_at: Option<Instant>, wake: Option<Task<()>> }

pub(crate) fn opacity(key: impl Into<ElementId>, bounds: Bounds<Pixels>, offset: f32,
    maximum: f32, dragging: bool, reduce_motion: bool, w: &mut Window, cx: &mut App) -> f32 {
    let hovered=bounds.contains(&w.mouse_position());
    let view=w.current_view();
    // Hidden ink is still discoverable at its original rail. Only crossing the
    // rail boundary (or ending an outside drag) invalidates this owning view.
    w.on_mouse_event(move |e:&MouseMoveEvent,phase,_,cx| {
        if phase==DispatchPhase::Capture && (bounds.contains(&e.position)!=hovered
            || dragging && e.pressed_button!=Some(MouseButton::Left)) {cx.notify(view);}
    });
    if dragging {w.on_mouse_event(move |_:&MouseUpEvent,phase,_,cx| {
        if phase==DispatchPhase::Capture {cx.notify(view);}
    });}
    w.with_global_id(key.into(),|id,w|w.with_element_state(id,|state:Option<State>,w| {
        let mut state=state.unwrap_or_default();let now=Instant::now();
        let sample=state.policy.sample(offset,maximum,hovered||dragging,reduce_motion,now);
        if state.wake_at!=sample.wake_at {
            // Dropping an old Task cancels it. There is at most one delayed wake
            // per rendered rail; removing the element drops its timer as well.
            state.wake=None;state.wake_at=sample.wake_at;
            if let Some(deadline)=sample.wake_at {
                state.wake=Some(w.spawn(cx,async move |cx| {
                    Timer::after(deadline.saturating_duration_since(Instant::now())).await;
                    let _=cx.update(|_,cx|cx.notify(view));
                }));
            }
        }
        if sample.animating {w.request_animation_frame();}
        (sample.alpha,state)
    }))
}
pub(crate) fn ink(color:u32,alpha:f32)->Hsla {let mut color:Hsla=rgb(color).into();color.a*=alpha;color}
