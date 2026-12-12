//! Shared chrome for transient feedback and operation history.
use crate::{host_recycle_page::empty_motion, ui_catalog::Glyph, ui_style};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use std::time::Duration;

mod slot;
pub(crate) use slot::{NotificationSlot, RESULT_RETENTION};

#[derive(Clone, Copy)]
pub(crate) enum Position { Operations(f32), Updates, ReleaseNotes }

pub(crate) fn operation_width(available: f32, t: &ThemeSnapshot) -> f32 {
    let scale = (t.font_size.max(t.details_font_size) / 14.).clamp(1., 1.45);
    (available - 32.).clamp(1., 378. * scale)
}

pub(crate) fn status_ink(t: &ThemeSnapshot, error: bool, complete: bool) -> u32 {
    if error { ui_style::status::danger(t, t.panel) }
    else if complete { ui_style::status::success(t, t.panel) }
    else { ui_style::color_math::readable(t.accent, t.panel, 4.5) }
}

/// Keep elevation small enough for the inset at the bottom and right edges.
pub(crate) fn floating(theme: &ThemeSnapshot, id: impl Into<ElementId>, width: f32) -> Stateful<Div> {
    surface(theme, id, width)
        .shadow(ui_style::elevation::shadows(theme, ui_style::elevation::Elevation::Popover))
        .p(px((theme.gap * 1.5).clamp(12., 18.))).gap(px(theme.gap.clamp(8., 12.)))
}

pub(crate) fn surface(theme: &ThemeSnapshot, id: impl Into<ElementId>, width: f32) -> Stateful<Div> {
    let radius = ui_style::CornerRadii::new(theme).surface.max(12.);
    let border = ui_style::blend(theme.border, theme.panel, 0.72);
    div().id(id).w(px(width)).min_w_0().flex_none().flex().flex_col().overflow_hidden().occlude()
        .border_1().border_color(rgb(border)).rounded(px(radius))
        .bg(ui_style::floating_material(theme))
        .font(ui_style::font(theme)).text_color(rgb(theme.text)).text_size(px(ui_style::Typography::BODY))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
}

pub(crate) fn popover(theme: &ThemeSnapshot, id: impl Into<ElementId>, width: f32) -> Stateful<Div> {
    surface(theme, id, width)
        .shadow(ui_style::elevation::shadows(theme, ui_style::elevation::Elevation::Floating))
}

pub(crate) fn exit_duration(theme: &ThemeSnapshot) -> Duration {
    ui_style::motion_duration(theme, ui_style::MotionRole::Popup).min(Duration::from_millis(120))
}

pub(crate) fn animate(body: Stateful<Div>, order: u64, leaving: bool, theme: &ThemeSnapshot) -> AnyElement {
    if !leaving {
        // Progress and completion share one opening, even for very short jobs.
        return reveal_result(("operation-notice-entry", order), body, theme);
    }
    let duration = exit_duration(theme);
    if duration.is_zero() { return body.into_any_element(); }
    body.with_animation(("operation-notice-exit", order), Animation::new(duration),
        |body, progress| body.opacity(1. - progress).top(px(4. * progress.powi(2))))
        .into_any_element()
}

pub(crate) fn reveal_result(id: impl Into<ElementId>, body: Stateful<Div>, theme: &ThemeSnapshot) -> AnyElement {
    ui_style::appear_menu(id, body, theme, true)
}

pub(crate) fn status_badge(theme: &ThemeSnapshot, glyph: Glyph, accent: u32, size: f32,
    running: Option<u64>) -> AnyElement {
    let badge = div().size(px(size)).flex_none().rounded_full().flex()
        .items_center().justify_center()
        .bg(rgba((accent << 8) | 0x18)).border_1().border_color(rgba((accent << 8) | 0x36))
        .child(ui_style::glyph(glyph, (size * 0.45).round(), accent));
    if let Some(order) = running.filter(|_| empty_motion::motion_enabled(theme)) {
        return badge.with_animation(("operation-progress-badge", order),
            Animation::new(Duration::from_millis(1400)).repeat(), move |badge, phase| {
                let alpha = empty_motion::halo_alpha(phase);
                badge.bg(rgba((accent << 8) | (0x0c + alpha / 2)))
                    .border_color(rgba((accent << 8) | alpha))
            }).into_any_element();
    }
    badge.into_any_element()
}

pub(crate) fn heading(badge: AnyElement, title: impl IntoElement, close: AnyElement) -> Div {
    div().w_full().min_w_0().flex().items_center().gap(px(10.))
        .child(badge).child(title).child(close)
}

pub(crate) fn progress_meter(order: u64, ratio: Option<f32>, theme: &ThemeSnapshot, accent: u32) -> Div {
    let track = div().relative().w_full().h(px(5.)).rounded_full().overflow_hidden()
        .bg(rgba((theme.border << 8) | 0x85));
    let fill = div().h_full().rounded_full().bg(rgb(accent));
    let animate = empty_motion::motion_enabled(theme);
    let fill = match ratio {
        Some(ratio) => fill.relative().w(relative(ratio.clamp(0., 1.))).overflow_hidden()
            .when(animate && ratio > 0. && ratio < 1., |fill| fill.child(div().absolute().top_0().bottom_0()
                .w(relative(0.32)).rounded_full().bg(rgba((theme.on_accent << 8) | 0x42))
                .with_animation(("operation-progress-sheen", order),
                    Animation::new(Duration::from_millis(1150)).repeat(),
                    |shine, phase| shine.left(relative(-0.35 + 1.4 * phase)))))
            .into_any_element(),
        None if animate => fill.absolute().top_0().with_animation(("operation-progress-pulse", order),
            Animation::new(Duration::from_millis(1350)).repeat(), |fill, phase| {
                let (left, width) = empty_motion::indeterminate_capsule(phase);
                fill.left(relative(left)).w(relative(width))
            }).into_any_element(),
        None => fill.w(relative(0.28)).opacity(0.65).into_any_element(),
    };
    track.child(fill)
}

pub(crate) fn place(window: &Window, position: Position, body: impl IntoElement, priority: usize) -> AnyElement {
    let size = window.viewport_size();
    let inset = px(12.);
    let (anchor, x, bottom) = match position {
        Position::Operations(status_height) => (Corner::BottomRight, size.width - inset, px(status_height) + inset),
        Position::Updates | Position::ReleaseNotes => (Corner::BottomLeft, inset, inset),
    };
    deferred(anchored().position_mode(AnchoredPositionMode::Window).anchor(anchor)
        .position(point(x, size.height - bottom))
        .snap_to_window_with_margin(px(8.)).child(body)).with_priority(priority).into_any_element()
}
