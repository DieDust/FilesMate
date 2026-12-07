//! Shared static-image zoom and APNG/GIF transport presentation.
//! Owners supply accepted values, localized labels, document-gated actions and
//! public semantic/focus adapters. This helper never owns a clock or media data.
use crate::{ui_catalog::Glyph, ui_style};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

#[path = "image_tools_model.rs"]
mod model;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Action {
    ZoomOut,
    ResetZoom,
    Fit,
    ZoomIn,
    TogglePlaying,
    /// Normalized position in the accepted animation's actual duration.
    SeekTo(f32),
    ToggleLoop,
    StepFrame(bool),
}
pub(crate) type OnAction = Rc<dyn Fn(Action, &mut Window, &mut App)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Metadata,
    ZoomOut,
    Zoom,
    ZoomIn,
    PlayPause,
    Elapsed,
    Timeline,
    Duration,
    Loop,
    PreviousFrame,
    NextFrame,
}

pub(crate) struct ControlState {
    pub kind: Kind,
    pub action: Option<Action>,
    pub label: String,
    pub enabled: bool,
    pub selected: bool,
    /// Timeline: 0..1; zoom: actual percent; time labels: actual seconds.
    pub value: Option<f64>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ImageState {
    pub native_pixels: bool,
    /// Actual owner zoom ratio, with 1 representing 100 percent.
    pub zoom: f32,
    pub enabled: bool,
    pub can_zoom_out: bool,
    pub can_zoom_in: bool,
}
pub(crate) struct ImageLabels {
    pub zoom_out: String,
    pub reset_zoom: String,
    pub zoom_in: String,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct AnimationState {
    pub frame: usize,
    pub frames: usize,
    pub playing: bool,
    /// Accepted current animation position, not wall-clock uptime.
    pub elapsed_ms: u64,
    /// None until duration is known. Zero never creates a seekable range.
    pub duration_ms: Option<u64>,
    pub looping: bool,
    pub enabled: bool,
}
pub(crate) struct AnimationLabels {
    pub play: String,
    pub pause: String,
    pub timeline: String,
    pub loop_playback: String,
}

#[derive(Default)]
struct GestureState {
    bounds: Cell<Bounds<Pixels>>,
    dragging: Cell<bool>,
}
/// The owner retains this explicit pointer lease across timeline redraws.
/// Call reset before changing document identity, hiding the surface or closing.
/// Only a left press on the enabled timeline admits a captured drag.
#[derive(Clone, Default)]
pub(crate) struct TimelineGesture(Rc<GestureState>);
impl TimelineGesture {
    pub fn reset(&self) { self.0.dragging.set(false); }
    fn fraction(&self, x: Pixels, inset: f32) -> Option<f32> {
        let bounds = self.0.bounds.get();
        model::seek_fraction(f32::from(x), f32::from(bounds.left()), f32::from(bounds.size.width), inset)
    }
}

fn button(
    theme: &ThemeSnapshot,
    state: ControlState,
    glyph: Option<Glyph>,
    caption: Option<String>,
    vertical: bool,
    on_action: &OnAction,
    decorate: &mut impl FnMut(Stateful<Div>, ControlState) -> AnyElement,
) -> AnyElement {
    let hint = state.label.clone();
    let hint_theme = theme.clone();
    let enabled = state.enabled;
    let selected = state.selected;
    let action = state.action;
    let click = on_action.clone();
    let wide = caption.is_some();
    let primary = state.kind == Kind::PlayPause;
    let edge = if matches!(state.kind, Kind::PlayPause | Kind::Loop) {
        crate::media_controls::transport_button_edge(theme)
    } else if vertical {
        super::floating_capsule::VERTICAL_BUTTON_EDGE
    } else {
        super::floating_capsule::HORIZONTAL_BUTTON_EDGE
    };
    let pill_control = matches!(state.kind, Kind::ZoomOut | Kind::Zoom | Kind::ZoomIn | Kind::PlayPause);
    let radius = if pill_control { edge * 0.5 } else { crate::ui_style::CornerRadii::new(theme).control };
    let mut control = div().id(("preview-image-control", state.kind as usize))
        .font(ui_style::font(theme))
        .h(px(if vertical && wide { 20. } else { edge })).min_w_0().flex_shrink_0().flex().items_center().justify_center()
        .gap(px(4.)).rounded(px(if vertical && wide { 6. } else { radius }))
        .text_size(px(if vertical && wide { 9.5 } else { theme.details_font_size }))
        .text_color(rgb(if enabled {theme.text} else {theme.disabled}))
        .when(!wide, |d| d.w(px(edge)))
        .when(wide && vertical, |d| d.w(px(edge)).px(px(0.)).font_family("Consolas").font_weight(FontWeight::MEDIUM))
        .when(wide && !vertical, |d| d.px(px(7.)).min_w(px(if glyph.is_some() {28.} else {48.})).font_family("Consolas"))
        .when(primary, |d| d.bg(ui_style::surface(theme, if enabled {theme.accent} else {theme.selected})))
        .when(selected && !primary, |d| d.bg(ui_style::role_surface(theme, ui_style::SurfaceRole::FileSelected)))
        .when(enabled, |d| d.cursor_pointer().hover(|d| d.bg(if primary {
            ui_style::surface(theme, ui_style::blend(theme.on_accent, theme.accent, 0.12))
        } else { ui_style::role_surface(theme, ui_style::SurfaceRole::ControlHover) })))
        .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {text: hint.clone(), theme: hint_theme.clone()}).into())
        .when(enabled, |d| d.on_click(move |event, window, cx| {
            if !event.is_keyboard() { if let Some(action) = action { click(action, window, cx); } }
            cx.stop_propagation();
        }));
    if primary {
        control = control.child(crate::media_controls::playback_icon(selected, if enabled {theme.on_accent} else {theme.disabled}));
    } else if vertical && matches!(state.kind, Kind::ZoomIn | Kind::ZoomOut) {
        let icon = if state.kind == Kind::ZoomIn {
            super::floating_capsule::CapsuleIcon::Plus
        } else {
            super::floating_capsule::CapsuleIcon::Minus
        };
        control = control.child(super::floating_capsule::vector_glyph(icon, if enabled {theme.text} else {theme.disabled}));
    } else if let Some(icon) = glyph {
        control = control.child(ui_style::glyph(icon, if vertical { 12. } else { 13. }, if enabled {theme.text} else {theme.disabled}));
    }
    if let Some(caption) = caption {
        control = control.child(div().min_w_0().truncate().child(caption));
    }
    decorate(control, state)
}

/// Vertical right-edge floating capsule items + bottom metadata footer for Standalone Space Image preview.
pub(crate) fn image_vertical_capsule(
    theme: &ThemeSnapshot,
    state: ImageState,
    labels: ImageLabels,
    details: Option<(String, String)>,
    on_action: OnAction,
    decorate: &mut impl FnMut(Stateful<Div>, ControlState) -> AnyElement,
) -> (Vec<AnyElement>, Option<AnyElement>) {
    let surface = ui_style::blend(theme.panel, theme.raised, 0.42);
    let zoom_theme = super::markdown_view::colors::surface(theme, surface);
    let valid = state.enabled && state.zoom.is_finite() && state.zoom > 0.;
    let into = button(&zoom_theme, ControlState {kind: Kind::ZoomIn, action: Some(Action::ZoomIn),
        label: labels.zoom_in, enabled: valid && state.can_zoom_in, selected: false, value: None},
        Some(Glyph::Add), None, true, &on_action, decorate);
    let reset_action = model::reset_action(state.native_pixels, fm_settings::localization::current().tag(), &labels.reset_zoom);
    let zoom = button(&zoom_theme, ControlState {kind: Kind::Zoom, action: Some(Action::ResetZoom),
        label: model::zoom_accessible(state.zoom, &reset_action), enabled: valid, selected: false,
        value: valid.then_some(f64::from(state.zoom) * 100.)}, None,
        Some(model::zoom_label(state.zoom)), true, &on_action, decorate);
    let out = button(&zoom_theme, ControlState {kind: Kind::ZoomOut, action: Some(Action::ZoomOut),
        label: labels.zoom_out, enabled: valid && state.can_zoom_out, selected: false, value: None},
        Some(Glyph::Minimize), None, true, &on_action, decorate);
    let fit_action = on_action.clone();
    let fit_btn = super::floating_capsule::vector_button(
        "preview-image-capsule-fit",
        super::floating_capsule::CapsuleIcon::FitReset,
        reset_action,
        valid,
        false,
        true,
        theme,
        move |window, cx| fit_action(Action::ResetZoom, window, cx),
    ).into_any_element();

    let footer = details.map(|(caption, label)| {
        let hint = label.clone();
        let hint_theme = theme.clone();
        let visual = div().id("preview-image-original-size").min_w_0().truncate()
            .font_family("Consolas")
            .child(caption)
            .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into());
        let decorated = decorate(visual, ControlState {
            kind: Kind::Metadata, action: None, label, enabled: true, selected: false, value: None,
        });
        let zoom_badge = div()
            .flex_none()
            .px(px(7.))
            .py(px(1.))
            .rounded_full()
            .border_1()
            .border_color(rgba((theme.border << 8) | 0x58))
            .bg(ui_style::surface(theme, theme.panel))
            .font_family("Consolas")
            .text_size(px((theme.details_font_size - 1.).max(10.5)))
            .text_color(rgb(theme.muted))
            .child(model::zoom_label(state.zoom));
        super::common_header::footer_bar(theme)
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(ui_style::glyph(Glyph::Picture, 12.5, theme.muted))
                    .child(decorated),
            )
            .child(zoom_badge)
            .into_any_element()
    });

    (
        vec![
            into,
            zoom,
            out,
            super::floating_capsule::vertical_divider(theme).into_any_element(),
            fit_btn,
        ],
        footer,
    )
}

/// Horizontal bottom-center image controls for narrow/sidebar layouts.
#[allow(dead_code)]
pub(crate) fn image_toolbar(
    theme: &ThemeSnapshot,
    state: ImageState,
    labels: ImageLabels,
    details: Option<(String,String)>,
    on_action: OnAction,
    decorate: &mut impl FnMut(Stateful<Div>, ControlState) -> AnyElement,
) -> Div {
    let zoom_theme = super::markdown_view::colors::surface(theme, theme.raised);
    let valid = state.enabled && state.zoom.is_finite() && state.zoom > 0.;
    let out = button(&zoom_theme, ControlState {kind: Kind::ZoomOut, action: Some(Action::ZoomOut),
        label: labels.zoom_out, enabled: valid && state.can_zoom_out, selected: false, value: None},
        Some(Glyph::Minimize), None, false, &on_action, decorate);
    let reset_action=model::reset_action(state.native_pixels,fm_settings::localization::current().tag(),&labels.reset_zoom);
    let zoom = button(&zoom_theme, ControlState {kind: Kind::Zoom, action: Some(Action::ResetZoom),
        label: model::zoom_accessible(state.zoom,&reset_action), enabled: valid, selected: false,
        value: valid.then_some(f64::from(state.zoom) * 100.)}, None,
        Some(model::zoom_label(state.zoom)), false, &on_action, decorate);
    let into = button(&zoom_theme, ControlState {kind: Kind::ZoomIn, action: Some(Action::ZoomIn),
        label: labels.zoom_in, enabled: valid && state.can_zoom_in, selected: false, value: None},
        Some(Glyph::Add), None, false, &on_action, decorate);
    let has_details = details.is_some();
    let mut dimensions = div().min_w_0().max_w(px(220.)).flex().items_center();
    if let Some((caption,label))=details {
        let hint = label.clone();
        let hint_theme = theme.clone();
        let visual = div().id("preview-image-original-size").min_w_0().truncate()
            .pl(px(4.)).pr(px(2.))
            .text_size(px((theme.details_font_size - 0.5).max(11.5)))
            .text_color(rgb(zoom_theme.muted)).child(caption)
            .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into());
        dimensions = dimensions.child(decorate(visual, ControlState {
            kind:Kind::Metadata, action:None, label, enabled:true, selected:false, value:None,
        }));
    }
    super::floating_capsule::horizontal_shell(theme)
        .when(has_details, |d| d.child(dimensions).child(super::common_header::action_divider(theme)))
        .children([out, zoom, into])
}

fn time_control(
    theme: &ThemeSnapshot, kind: Kind, milliseconds: Option<u64>,
    decorate: &mut impl FnMut(Stateful<Div>, ControlState) -> AnyElement,
) -> AnyElement {
    let caption = milliseconds.map_or_else(|| "\u{2014}".into(), model::time_label);
    let visual = div().id(("preview-image-time", kind as usize)).h(px(28.))
        .min_w(px(40.)).max_w(px(92.)).flex_shrink_0().flex().items_center().justify_center()
        .font_family("Consolas").text_size(px((theme.details_font_size - 0.5).max(11.5))).text_color(rgb(theme.muted))
        .child(div().min_w_0().truncate().child(caption.clone()));
    decorate(visual, ControlState {kind, action: None, label: caption, enabled: true,
        selected: false, value: milliseconds.map(|ms| ms as f64 / 1000.)})
}

fn timeline(
    theme: &ThemeSnapshot, state: AnimationState, label: String, gesture: &TimelineGesture,
    on_action: &OnAction,
    decorate: &mut impl FnMut(Stateful<Div>, ControlState) -> AnyElement,
) -> AnyElement {
    let progress = model::progress(state.elapsed_ms, state.duration_ms);
    let enabled = state.enabled && progress.is_some();
    if !enabled { gesture.reset(); }
    let position = progress.unwrap_or(0.);
    let inset = (theme.gap * 0.5).clamp(6., 8.);
    let paint_gesture = gesture.clone();
    let measure_gesture = gesture.clone();
    let down_gesture = gesture.clone();
    let down_action = on_action.clone();
    let key_action = on_action.clone();
    let captured_action = on_action.clone();
    let ink = theme.accent;
    let rail = theme.border;
    let control = div().id("preview-animation-timeline").relative().h(px(28.))
        .min_w(px(40.)).flex_1().min_w_0()
        .when(enabled, |d| d.cursor_pointer()
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                if let Some(fraction) = down_gesture.fraction(event.position.x, inset) {
                    down_gesture.0.dragging.set(true);
                    down_action(Action::SeekTo(fraction), window, cx);
                }
                // The owner decorator's tracked focus handles this same press.
                // Seeking and focus are complete; prevent the image/body ancestor from taking focus.
                cx.stop_propagation();
            })
            .on_key_down(move |event, window, cx| {
                if event.keystroke.modifiers.modified() { return; }
                let next = match event.keystroke.key.as_str() {
                    "left" | "down" => (position - super::animation_playback::SEEK_FRACTION_STEP).max(0.),
                    "right" | "up" => (position + super::animation_playback::SEEK_FRACTION_STEP).min(1.),
                    "home" => 0., "end" => 1., _ => return,
                };
                key_action(Action::SeekTo(next), window, cx);
                cx.stop_propagation();
            }))
        .child(canvas(move |bounds, _, _| { measure_gesture.0.bounds.set(bounds); },
            move |bounds, _, window, _| {
                if enabled {
                    let moving = paint_gesture.clone();
                    let action = captured_action.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture || !moving.0.dragging.get() { return; }
                        if event.pressed_button == Some(MouseButton::Left) {
                            if let Some(fraction) = moving.fraction(event.position.x, inset) {
                                action(Action::SeekTo(fraction), window, cx);
                            }
                        } else { moving.reset(); }
                        cx.stop_propagation();
                    });
                    let ending = paint_gesture.clone();
                    let action = captured_action.clone();
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture || event.button != MouseButton::Left
                            || !ending.0.dragging.replace(false) { return; }
                        if let Some(fraction) = ending.fraction(event.position.x, inset) {
                            action(Action::SeekTo(fraction), window, cx);
                        }
                        cx.stop_propagation();
                    });
                }
                let width = (f32::from(bounds.size.width) - inset * 2.).max(0.);
                let x = bounds.left() + px(inset);
                let y = bounds.top() + bounds.size.height / 2.;
                let track = Bounds::new(point(x, y - px(2.5)), size(px(width), px(5.)));
                window.paint_quad(fill(track, rgb(rail)).corner_radii(px(2.5)));
                if progress.is_some() && width > 0. {
                    let x = x + px(width * position);
                    window.paint_quad(fill(Bounds::new(track.origin, size(px(width * position), track.size.height)), rgb(ink)).corner_radii(px(2.5)));
                    if enabled {
                        window.paint_quad(fill(Bounds::new(point(x - px(6.), y - px(6.)), size(px(12.), px(12.))), rgb(ink)).corner_radii(px(6.)));
                    }
                }
            }).absolute().top_0().left_0().size_full());
    decorate(control, ControlState {kind: Kind::Timeline, action: None, label, enabled,
        selected: false, value: progress.map(f64::from)})
}

/// Place below the APNG/GIF image. All captions and progress describe accepted
/// animation state. Unknown duration remains visibly unknown and cannot seek.
pub(crate) fn animation_transport(
    theme: &ThemeSnapshot,
    state: AnimationState,
    labels: AnimationLabels,
    gesture: &TimelineGesture,
    narrow: bool,
    on_action: OnAction,
    decorate: &mut impl FnMut(Stateful<Div>, ControlState) -> AnyElement,
) -> Div {
    let play = button(theme, ControlState {kind: Kind::PlayPause, action: Some(Action::TogglePlaying),
        label: if state.playing {labels.pause} else {labels.play}, enabled: state.enabled,
        selected: state.playing, value: None}, None, None, false, &on_action, decorate);
    let elapsed = time_control(theme, Kind::Elapsed, Some(state.elapsed_ms), decorate);
    let track = timeline(theme, state, labels.timeline, gesture, &on_action, decorate);
    let duration = time_control(theme, Kind::Duration, state.duration_ms.filter(|ms| *ms > 0), decorate);
    let loop_control = button(theme, ControlState {kind: Kind::Loop, action: Some(Action::ToggleLoop),
        label: labels.loop_playback, enabled: state.enabled, selected: state.looping, value: None},
        Some(Glyph::Refresh), None, false, &on_action, decorate);
    let frames = (state.frames > 1).then(|| {
        let tr = fm_settings::localization::tr;
        let previous = button(theme, ControlState { kind: Kind::PreviousFrame, action: Some(Action::StepFrame(false)),
            label: tr("preview.animation.previous_frame").into(), enabled: state.enabled && state.frame > 0,
            selected: false, value: None }, Some(Glyph::PreviousFile), None, false, &on_action, decorate);
        let next = button(theme, ControlState { kind: Kind::NextFrame, action: Some(Action::StepFrame(true)),
            label: tr("preview.animation.next_frame").into(), enabled: state.enabled && state.frame + 1 < state.frames,
            selected: false, value: None }, Some(Glyph::NextFile), None, false, &on_action, decorate);
        div().flex_none().flex().items_center().gap(px(2.))
            .when(!narrow, |d| d.border_l_1().pl(px(theme.gap * 0.5))
                .border_color(super::common_header::divider_color(theme)))
            .child(previous)
            .child(div().flex_none().text_size(px(theme.details_font_size)).text_color(rgb(theme.muted))
                .child(format!("{} / {}", state.frame + 1, state.frames)))
            .child(next)
    });
    if narrow {
        super::body_style::paper(div(), theme, theme.raised)
            .w_full().min_w_0().flex_none().flex().flex_col()
            .gap(px(theme.gap * 0.35)).px(px(theme.gap * 0.65)).py(px(6.))
            .child(div().w_full().min_w_0().flex().items_center().gap(px(theme.gap * 0.45))
                .children([elapsed, track, duration]))
            .child(div().w_full().min_w_0().flex().items_center().justify_between().gap(px(theme.gap * 0.4))
                .child(div().flex_none().flex().items_center().gap(px(theme.gap * 0.35))
                    .children([play, loop_control]))
                .children(frames))
    } else {
        super::body_style::paper(div(), theme, theme.raised)
            .w_full().min_w_0().flex_none().flex().items_center()
            .gap(px(theme.gap * 0.5)).px(px(theme.gap * 0.75)).py(px(4.))
            .children([play, elapsed, track, duration, loop_control]).children(frames)
    }
}
