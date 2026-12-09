//! Shared chrome for transient feedback and operation history.
use crate::ui_style;
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use std::time::Duration;

mod slot;
pub(crate) use slot::{NotificationSlot, RESULT_RETENTION};

#[derive(Clone, Copy)]
pub(crate) enum Position { Operations, Updates, ReleaseNotes }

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
        return ui_style::appear_menu(("operation-notice-entry", order), body, theme, true);
    }
    body.with_animation(("operation-notice-exit", order), Animation::new(exit_duration(theme)),
        |body, progress| body.opacity(1. - progress).top(px(7. * progress.powi(2))))
        .into_any_element()
}

pub(crate) fn heading(glyph: crate::ui_catalog::Glyph, accent: u32, title: impl IntoElement, close: AnyElement) -> Div {
    div().flex().items_center().gap(px(10.))
        .child(div().size(px(32.)).flex_none().rounded_full().flex().items_center().justify_center()
            .bg(rgba((accent << 8) | 0x1a)).border_1().border_color(rgba((accent << 8) | 0x2c))
            .child(ui_style::glyph(glyph, 15., accent)))
        .child(title).child(close)
}

pub(crate) fn progress_meter(order: u64, ratio: Option<f32>, theme: &ThemeSnapshot, accent: u32) -> Div {
    let fill = div().h_full().rounded_full().bg(rgb(accent));
    let fill = match ratio {
        Some(ratio) => fill.w(relative(ratio.clamp(0., 1.))).into_any_element(),
        None if theme.reduce_motion || theme.animation_ms == 0 =>
            fill.w(relative(0.28)).opacity(0.65).into_any_element(),
        None => fill.absolute().top_0().w(relative(0.28))
            .with_animation(("operation-progress-pulse", order),
                Animation::new(std::time::Duration::from_millis(1350)).repeat(),
                |fill, phase| {
                    let (left, width) = crate::host_recycle_page::empty_motion::indeterminate_capsule(phase);
                    fill.left(relative(left)).w(relative(width))
                }).into_any_element(),
    };
    div().relative().w_full().h(px(5.)).rounded_full().overflow_hidden()
        .bg(rgba((theme.border << 8) | 0x85)).child(fill)
}

pub(crate) fn place(window: &Window, position: Position, body: impl IntoElement, priority: usize) -> AnyElement {
    let size = window.viewport_size();
    let inset = px(12.);
    let (anchor, x, bottom) = match position {
        Position::Operations => (Corner::BottomRight, size.width - inset, px(38.)),
        Position::Updates | Position::ReleaseNotes => (Corner::BottomLeft, inset, inset),
    };
    deferred(anchored().position_mode(AnchoredPositionMode::Window).anchor(anchor)
        .position(point(x, size.height - bottom))
        .snap_to_window_with_margin(px(8.)).child(body)).with_priority(priority).into_any_element()
}
