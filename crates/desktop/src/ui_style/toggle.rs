//! Paint-only toggle. The settings control owns its interaction and UIA state.
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use std::time::{Duration, Instant};

pub(crate) fn track(id: u64, checked: bool, enabled: bool, dimensions: [f32; 4], theme: &ThemeSnapshot) -> Div {
    let [width, height, thumb, padding] = dimensions;
    let theme = theme.clone();
    let duration = if !enabled || theme.reduce_motion || theme.animation_ms == 0 {
        Duration::ZERO
    } else {
        Duration::from_millis(u64::from(theme.animation_ms).clamp(90, 200))
    };
    div().w(px(width)).h(px(height)).flex_none().child(canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let now = Instant::now();
            let target = if checked { 1. } else { 0. };
            let value = window.with_global_id(("settings-toggle-track", id).into(), |id, window| {
                window.with_element_state(id, |motion: Option<super::motion::Spring>, window| {
                    let mut motion = motion.unwrap_or_else(|| super::motion::Spring::new(target, now));
                    let frame = motion.retarget(target, duration, now);
                    if frame.active { window.request_animation_frame(); }
                    (frame.value.clamp(0., 1.), motion)
                })
            });
            let fill = super::blend(theme.accent, theme.raised, if enabled { value } else { 0. });
            let border = if enabled { super::blend(theme.accent, theme.border, value) } else { theme.disabled };
            window.paint_quad(fill_quad(bounds, &theme, fill, border, height));
            let ink = if enabled { super::blend(theme.on_accent, theme.muted, value) } else { theme.disabled };
            let travel = (width - thumb - padding * 2.).max(0.);
            let knob = Bounds::new(point(bounds.left() + px(padding + value * travel),
                bounds.top() + px((height - thumb) * 0.5)), size(px(thumb), px(thumb)));
            window.paint_quad(gpui::fill(knob, rgb(ink)).corner_radii(px(thumb * 0.5)));
        },
    ).size_full())
}

fn fill_quad(bounds: Bounds<Pixels>, theme: &ThemeSnapshot, color: u32, border: u32, height: f32) -> PaintQuad {
    quad(bounds, px(height / 2.), super::surface(theme, color),
        px(1.), rgb(border), BorderStyle::default())
}
