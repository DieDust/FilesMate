//! Unified horizontal volume-style zoom control shared across all zoomable Quick Previews
//! (PDF, Image, Text/Code, Markdown, JSON, Archive).
//!
//! - Resting state: sleek compact pill `[ − | 100% (editable) | + ]`.
//! - Click `−` / `+`: step ±10%.
//! - Hold `−` / `+` (≥220ms), drag track, hover + wheel, or Ctrl+Wheel anywhere in the preview:
//!   smoothly expands with a lively cubic animation into an interactive volume-bar slider
//!   `[ − | ━━━●━━━ | 100% | + ]`, collapsing gracefully after idle.
use super::{floating_capsule, markdown_view::colors};
use crate::ui_style;
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use std::{cell::RefCell, rc::Rc, time::Duration};

const SLIDER_TRACK_WIDTH: f32 = 82.;
const HOLD_EXPAND_MS: u64 = 220;
const IDLE_COLLAPSE_MS: u64 = 1550;

#[derive(Default)]
struct ZoomPillData {
    expanded: bool,
    expand_epoch: u64,
    collapse_gen: u64,
    hold_gen: u64,
    hold_triggered: bool,
    dragging: bool,
    track_bounds: Bounds<Pixels>,
}

/// Window-owned interactive state for the top-bar volume-style zoom pill.
#[derive(Clone, Default)]
pub(crate) struct ZoomPillState(Rc<RefCell<ZoomPillData>>);

impl ZoomPillState {
    pub(crate) fn reset(&self) {
        let mut data = self.0.borrow_mut();
        data.expanded = false;
        data.dragging = false;
        data.hold_triggered = false;
        data.collapse_gen = data.collapse_gen.wrapping_add(1);
        data.hold_gen = data.hold_gen.wrapping_add(1);
    }

    pub(crate) fn is_expanded(&self) -> bool {
        self.0.borrow().expanded
    }

    /// Expand the horizontal volume slider and schedule automatic idle collapse.
    /// Call from Ctrl+Wheel handlers or keyboard zoom shortcuts.
    pub(crate) fn pulse_expand_app(&self, cx: &mut App) {
        let token = {
            let mut data = self.0.borrow_mut();
            if !data.expanded {
                data.expanded = true;
                data.expand_epoch = data.expand_epoch.wrapping_add(1);
            }
            data.collapse_gen = data.collapse_gen.wrapping_add(1);
            data.collapse_gen
        };
        let state = self.0.clone();
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(Duration::from_millis(IDLE_COLLAPSE_MS))
                .await;
            let collapsed = {
                let mut data = state.borrow_mut();
                if data.collapse_gen == token && !data.dragging && data.expanded {
                    data.expanded = false;
                    true
                } else {
                    false
                }
            };
            if collapsed {
                let _ = cx.update(|cx| cx.refresh_windows());
            }
        })
        .detach();
    }

    pub(crate) fn pulse_expand(&self, window: &mut Window, cx: &mut App) {
        self.pulse_expand_app(cx);
        window.refresh();
    }

    fn begin_hold(&self, window: &mut Window, cx: &mut App) {
        let token = {
            let mut data = self.0.borrow_mut();
            data.hold_gen = data.hold_gen.wrapping_add(1);
            data.hold_triggered = false;
            data.hold_gen
        };
        let state = self.clone();
        window
            .spawn(cx, async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(HOLD_EXPAND_MS))
                    .await;
                let trigger = {
                    let mut data = state.0.borrow_mut();
                    if data.hold_gen == token {
                        data.hold_triggered = true;
                        true
                    } else {
                        false
                    }
                };
                if trigger {
                    let _ = cx.update(|window, cx| state.pulse_expand(window, cx));
                }
            })
            .detach();
    }

    fn end_hold(&self) -> bool {
        let mut data = self.0.borrow_mut();
        data.hold_gen = data.hold_gen.wrapping_add(1);
        std::mem::take(&mut data.hold_triggered)
    }
}

pub(crate) struct Props {
    pub current: u16,
    pub min: u16,
    pub max: u16,
    pub step: u16,
    pub enabled: bool,
    pub input: AnyElement,
    pub input_focused: bool,
    pub on_set: Rc<dyn Fn(u16, &mut Window, &mut App)>,
    pub on_step: Rc<dyn Fn(i16, &mut Window, &mut App)>,
}

fn percent_from_x(x: Pixels, bounds: Bounds<Pixels>, min: u16, max: u16) -> u16 {
    let width = f32::from(bounds.size.width).max(1.);
    let ratio = (f32::from(x - bounds.left()) / width).clamp(0., 1.);
    let raw = f32::from(min) + ratio * f32::from(max.saturating_sub(min));
    (raw.round() as u16).clamp(min, max)
}

/// Renders the shared horizontal volume-style zoom pill for the preview top header bar.
pub(crate) fn render(
    state: &ZoomPillState,
    theme: &ThemeSnapshot,
    props: Props,
) -> AnyElement {
    let (expanded, expand_epoch, dragging) = {
        let data = state.0.borrow();
        (data.expanded, data.expand_epoch, data.dragging)
    };
    let show_slider = expanded || dragging;
    let dark = colors::dark_surface(theme.canvas);
    let surface = ui_style::blend(theme.panel, theme.raised, 0.36);
    let palette = colors::surface(theme, surface);
    let pill_bg = if dark {
        rgba((ui_style::blend(theme.raised, theme.panel, 0.5) << 8) | 0xdd)
    } else {
        rgba((ui_style::blend(theme.canvas, theme.panel, 0.42) << 8) | 0xec)
    };
    let pill_border = if props.input_focused || dragging {
        rgba((theme.accent << 8) | 0xaa)
    } else if show_slider {
        rgba((theme.accent << 8) | 0x62)
    } else if dark {
        rgba((0xffffff << 8) | 0x1a)
    } else {
        rgba((theme.border << 8) | 0x76)
    };

    let can_out = props.enabled && props.current > props.min;
    let can_in = props.enabled && props.current < props.max;
    let step = props.step as i16;

    let step_btn = |id: &'static str,
                    icon: floating_capsule::CapsuleIcon,
                    label: &'static str,
                    delta: i16,
                    btn_enabled: bool| {
        let face = ui_style::button::Face::new(&palette, ui_style::button::Tone::Quiet, btn_enabled);
        let ink = if btn_enabled { palette.text } else { palette.disabled };
        let hint_theme = theme.clone();
        let down_state = state.clone();
        let up_state = state.clone();
        let out_state = state.clone();
        let on_step = props.on_step.clone();
        face.feedback(
            div()
                .id(id)
                .size(px(22.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full(),
        )
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: label.to_owned(),
                theme: hint_theme.clone(),
            })
            .into()
        })
        .when(btn_enabled, |d| {
            d.on_mouse_down(MouseButton::Left, move |_, window, cx| {
                down_state.begin_hold(window, cx);
                cx.stop_propagation();
            })
            .on_mouse_up(MouseButton::Left, move |_, window, cx| {
                let held = up_state.end_hold();
                if !held {
                    on_step(delta, window, cx);
                    if up_state.is_expanded() {
                        up_state.pulse_expand(window, cx);
                    }
                }
                cx.stop_propagation();
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, _| {
                let _ = out_state.end_hold();
            })
        })
        .child(floating_capsule::vector_glyph(icon, ink))
    };

    let minus_btn = step_btn(
        "preview-zoom-pill-minus",
        floating_capsule::CapsuleIcon::Minus,
        fm_settings::localization::tr("缩小 10%（按住展开滑条）"),
        -step,
        can_out,
    );
    let plus_btn = step_btn(
        "preview-zoom-pill-plus",
        floating_capsule::CapsuleIcon::Plus,
        fm_settings::localization::tr("放大 10%（按住展开滑条）"),
        step,
        can_in,
    );

    let slider_el = show_slider.then(|| {
        let span = f32::from(props.max.saturating_sub(props.min).max(1));
        let ratio = (f32::from(props.current.saturating_sub(props.min)) / span).clamp(0., 1.);
        let track_bg = if dark {
            rgba((0xffffff << 8) | 0x22)
        } else {
            rgba((theme.border << 8) | 0x92)
        };
        let accent = theme.accent;
        let thumb_fill = if dark { theme.text } else { 0xffffff };
        let thumb_ring = rgba((accent << 8) | 0xcc);
        let thumb_shadow = BoxShadow {
            color: Hsla { h: 0., s: 0., l: 0., a: if dark { 0.36 } else { 0.18 } },
            offset: point(px(0.), px(1.)),
            blur_radius: px(3.),
            spread_radius: px(0.),
        };
        let measure_state = state.0.clone();
        let paint_state = state.0.clone();
        let down_state = state.clone();
        let on_set_down = props.on_set.clone();
        let on_set_move = props.on_set.clone();
        let move_state = state.clone();
        let up_state = state.clone();
        let min = props.min;
        let max = props.max;

        let track = div()
            .id("preview-zoom-pill-slider")
            .relative()
            .w(px(SLIDER_TRACK_WIDTH))
            .h(px(22.))
            .mx(px(3.))
            .flex_none()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let bounds = {
                    let mut data = down_state.0.borrow_mut();
                    data.dragging = true;
                    data.track_bounds
                };
                if f32::from(bounds.size.width) > 1. {
                    let pct = percent_from_x(event.position.x, bounds, min, max);
                    on_set_down(pct, window, cx);
                }
                down_state.pulse_expand(window, cx);
                cx.stop_propagation();
            })
            .child(
                canvas(
                    move |bounds, _, _| {
                        measure_state.borrow_mut().track_bounds = bounds;
                    },
                    move |bounds, _, window, _| {
                        let w = f32::from(bounds.size.width);
                        let h = f32::from(bounds.size.height);
                        let bar_h = if dragging { 5. } else { 4. };
                        let pad = 5.5;
                        let usable = (w - pad * 2.).max(1.);
                        let cy = f32::from(bounds.top()) + h * 0.5;
                        let left_x = f32::from(bounds.left()) + pad;
                        // Background groove
                        window.paint_quad(
                            fill(
                                Bounds::new(
                                    point(px(left_x), px(cy - bar_h * 0.5)),
                                    size(px(usable), px(bar_h)),
                                ),
                                track_bg,
                            )
                            .corner_radii(px(bar_h * 0.5)),
                        );
                        // Active filled volume bar
                        let fill_w = (usable * ratio).max(bar_h);
                        window.paint_quad(
                            fill(
                                Bounds::new(
                                    point(px(left_x), px(cy - bar_h * 0.5)),
                                    size(px(fill_w), px(bar_h)),
                                ),
                                rgb(accent),
                            )
                            .corner_radii(px(bar_h * 0.5)),
                        );
                        // Circular volume thumb
                        let thumb_d = if dragging { 12. } else { 10.5 };
                        let thumb_x = left_x + usable * ratio - thumb_d * 0.5;
                        let thumb_bounds = Bounds::new(
                            point(px(thumb_x), px(cy - thumb_d * 0.5)),
                            size(px(thumb_d), px(thumb_d)),
                        );
                        window.paint_shadows(thumb_bounds, Corners::all(px(thumb_d * 0.5)), &[thumb_shadow]);
                        window.paint_quad(
                            fill(thumb_bounds, rgb(thumb_fill))
                                .corner_radii(px(thumb_d * 0.5))
                                .border_widths(px(1.5))
                                .border_color(thumb_ring),
                        );

                        let mv_state = move_state.clone();
                        let mv_set = on_set_move.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            let (is_drag, tb) = {
                                let d = mv_state.0.borrow();
                                (d.dragging, d.track_bounds)
                            };
                            if !is_drag {
                                return;
                            }
                            if event.pressed_button != Some(MouseButton::Left) {
                                mv_state.0.borrow_mut().dragging = false;
                                mv_state.pulse_expand(window, cx);
                                return;
                            }
                            if f32::from(tb.size.width) > 1. {
                                let pct = percent_from_x(event.position.x, tb, min, max);
                                mv_set(pct, window, cx);
                            }
                            cx.stop_propagation();
                        });

                        let end_state = up_state.clone();
                        let _ = paint_state;
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                            if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                                return;
                            }
                            let was_drag = {
                                let mut d = end_state.0.borrow_mut();
                                std::mem::replace(&mut d.dragging, false)
                            };
                            if was_drag {
                                end_state.pulse_expand(window, cx);
                                cx.stop_propagation();
                            }
                        });
                    },
                )
                .size_full(),
            );

        let duration = ui_style::motion_duration(theme, ui_style::MotionRole::Popup)
            .min(Duration::from_millis(185));
        if duration.is_zero() {
            track.into_any_element()
        } else {
            div()
                .overflow_hidden()
                .flex_none()
                .flex()
                .items_center()
                .child(track)
                .with_animation(
                    ("preview-zoom-slider-expand", expand_epoch),
                    Animation::new(duration),
                    |element, progress| {
                        // Lively cubic ease-out with slight spring settle
                        let t = 1. - (1. - progress).powi(3);
                        element.w(px((SLIDER_TRACK_WIDTH + 6.) * t)).opacity(t)
                    },
                )
                .into_any_element()
        }
    });

    let wheel_state = state.clone();
    let wheel_step = props.on_step.clone();
    let wheel_enabled = props.enabled;
    let input_box = div()
        .w(px(46.))
        .h(px(20.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_color(if props.input_focused {
            rgba((theme.accent << 8) | 0x99)
        } else {
            rgba((theme.border << 8) | 0x42)
        })
        .bg(if dark {
            rgba((theme.canvas << 8) | 0xaa)
        } else {
            rgba((theme.panel << 8) | 0xd8)
        })
        .child(props.input);

    div()
        .id("preview-header-zoom-pill")
        .h(px(26.))
        .px(px(3.))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(2.))
        .rounded_full()
        .border_1()
        .border_color(pill_border)
        .bg(pill_bg)
        .when(show_slider, |d| {
            d.shadow(vec![BoxShadow {
                color: Hsla {
                    h: 0.,
                    s: 0.,
                    l: 0.,
                    a: if dark { 0.28 } else { 0.08 },
                },
                offset: point(px(0.), px(2.)),
                blur_radius: px(8.),
                spread_radius: px(-2.),
            }])
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_scroll_wheel(move |event, window, cx| {
            if !wheel_enabled {
                return;
            }
            let delta = event.delta.pixel_delta(px(1.));
            let y = f32::from(delta.y);
            if y.abs() < 0.01 {
                return;
            }
            wheel_step(if y > 0. { step } else { -step }, window, cx);
            wheel_state.pulse_expand(window, cx);
            cx.stop_propagation();
        })
        .child(minus_btn)
        .children(slider_el)
        .child(input_box)
        .child(plus_btn)
        .into_any_element()
}
