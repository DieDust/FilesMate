//! Unified floating HUD capsules for Quick Preview.
//!
//! - Standalone Space Quick Preview: sleek, draggable glassmorphic vertical pill
//!   docked on the right edge (`38px` wide, 6-dot tactile drag grip, concentric `30px`
//!   circular tools, unified `1.25px` geometric vector icons, click-vs-long-press actions,
//!   volume-style vertical scroll scrubber, and right-to-left expanding floating search flyout).
//! - Sidebar Quick Preview: compact concentric horizontal pill docked at bottom-center.
use super::markdown_view::colors;
use crate::{ui_catalog::Glyph, ui_style};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

pub(crate) const VERTICAL_WIDTH: f32 = 36.;
pub(crate) const VERTICAL_PADDING: f32 = 4.;
pub(crate) const VERTICAL_BUTTON_EDGE: f32 = 28.;
pub(crate) const HORIZONTAL_HEIGHT: f32 = 36.;
pub(crate) const HORIZONTAL_BUTTON_EDGE: f32 = 28.;
const EDGE_MARGIN: f32 = 12.;
const RIGHT_DOCK_MARGIN: f32 = 14.;
const LONG_PRESS_MS: u64 = 360;
const FLYOUT_HEIGHT: f32 = 36.;
const FLYOUT_MIN_WIDTH: f32 = 166.;
const FLYOUT_MAX_WIDTH: f32 = 352.;

/// Visual character unit count (ASCII = 1, CJK/wide = 2) for adaptive search wing width.
pub(crate) fn visual_units(text: &str) -> usize {
    text.chars().map(|ch| if ch.is_ascii() { 1 } else { 2 }).sum()
}

/// Unified geometric vector icon set for floating preview capsules (`12×12`, `1.25px` stroke).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CapsuleIcon {
    Up,
    Down,
    Left,
    Right,
    Close,
    Plus,
    Minus,
    FitReset,
    ExpandAll,
    CollapseAll,
    Search,
    WordWrap,
    ScrollTop,
    ScrollBottom,
}

/// Crisp `12×12` geometric vector glyph drawn with identical `1.25px` stroke weight across all preview types.
pub(crate) fn vector_glyph(icon: CapsuleIcon, ink: u32) -> Div {
    div()
        .size(px(12.))
        .flex_none()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let p = |x: f32, y: f32| point(bounds.left() + px(x), bounds.top() + px(y));
                    if icon == CapsuleIcon::Search {
                        let ring = Bounds::new(p(1.6, 1.6), size(px(6.8), px(6.8)));
                        window.paint_quad(
                            fill(ring, transparent_black())
                                .corner_radii(px(3.4))
                                .border_widths(px(1.25))
                                .border_color(rgb(ink)),
                        );
                        let mut stem = PathBuilder::stroke(px(1.25));
                        stem.move_to(p(7.6, 7.6));
                        stem.line_to(p(10.3, 10.3));
                        if let Ok(path) = stem.build() {
                            window.paint_path(path, rgb(ink));
                        }
                        return;
                    }
                    let mut path = PathBuilder::stroke(px(1.25));
                    match icon {
                        CapsuleIcon::Up => {
                            path.move_to(p(2.8, 7.6));
                            path.line_to(p(6.0, 4.4));
                            path.line_to(p(9.2, 7.6));
                        }
                        CapsuleIcon::Down => {
                            path.move_to(p(2.8, 4.4));
                            path.line_to(p(6.0, 7.6));
                            path.line_to(p(9.2, 4.4));
                        }
                        CapsuleIcon::Left => {
                            path.move_to(p(7.6, 2.8));
                            path.line_to(p(4.4, 6.0));
                            path.line_to(p(7.6, 9.2));
                        }
                        CapsuleIcon::Right => {
                            path.move_to(p(4.4, 2.8));
                            path.line_to(p(7.6, 6.0));
                            path.line_to(p(4.4, 9.2));
                        }
                        CapsuleIcon::Close => {
                            path.move_to(p(3.0, 3.0));
                            path.line_to(p(9.0, 9.0));
                            path.move_to(p(9.0, 3.0));
                            path.line_to(p(3.0, 9.0));
                        }
                        CapsuleIcon::Plus => {
                            path.move_to(p(2.5, 6.0));
                            path.line_to(p(9.5, 6.0));
                            path.move_to(p(6.0, 2.5));
                            path.line_to(p(6.0, 9.5));
                        }
                        CapsuleIcon::Minus => {
                            path.move_to(p(2.5, 6.0));
                            path.line_to(p(9.5, 6.0));
                        }
                        CapsuleIcon::FitReset => {
                            path.move_to(p(2.0, 4.5));
                            path.line_to(p(2.0, 2.0));
                            path.line_to(p(4.5, 2.0));
                            path.move_to(p(7.5, 2.0));
                            path.line_to(p(10.0, 2.0));
                            path.line_to(p(10.0, 4.5));
                            path.move_to(p(2.0, 7.5));
                            path.line_to(p(2.0, 10.0));
                            path.line_to(p(4.5, 10.0));
                            path.move_to(p(7.5, 10.0));
                            path.line_to(p(10.0, 10.0));
                            path.line_to(p(10.0, 7.5));
                        }
                        CapsuleIcon::ExpandAll => {
                            path.move_to(p(3.0, 3.0));
                            path.line_to(p(6.0, 5.7));
                            path.line_to(p(9.0, 3.0));
                            path.move_to(p(3.0, 6.5));
                            path.line_to(p(6.0, 9.2));
                            path.line_to(p(9.0, 6.5));
                        }
                        CapsuleIcon::CollapseAll => {
                            path.move_to(p(3.0, 5.5));
                            path.line_to(p(6.0, 2.8));
                            path.line_to(p(9.0, 5.5));
                            path.move_to(p(3.0, 9.0));
                            path.line_to(p(6.0, 6.3));
                            path.line_to(p(9.0, 9.0));
                        }
                        CapsuleIcon::WordWrap => {
                            path.move_to(p(1.8, 2.6));
                            path.line_to(p(10.2, 2.6));
                            path.move_to(p(1.8, 5.8));
                            path.line_to(p(8.5, 5.8));
                            path.curve_to(p(10.0, 7.4), p(10.0, 5.8));
                            path.curve_to(p(8.5, 9.0), p(10.0, 9.0));
                            path.line_to(p(5.8, 9.0));
                            path.move_to(p(7.2, 7.6));
                            path.line_to(p(5.8, 9.0));
                            path.line_to(p(7.2, 10.4));
                            path.move_to(p(1.8, 9.0));
                            path.line_to(p(4.0, 9.0));
                        }
                        CapsuleIcon::ScrollTop => {
                            path.move_to(p(2.8, 2.3));
                            path.line_to(p(9.2, 2.3));
                            path.move_to(p(6.0, 4.4));
                            path.line_to(p(6.0, 9.9));
                            path.move_to(p(3.4, 6.8));
                            path.line_to(p(6.0, 4.2));
                            path.line_to(p(8.6, 6.8));
                        }
                        CapsuleIcon::ScrollBottom => {
                            path.move_to(p(6.0, 2.1));
                            path.line_to(p(6.0, 7.6));
                            path.move_to(p(3.4, 5.2));
                            path.line_to(p(6.0, 7.8));
                            path.line_to(p(8.6, 5.2));
                            path.move_to(p(2.8, 9.7));
                            path.line_to(p(9.2, 9.7));
                        }
                        CapsuleIcon::Search => unreachable!(),
                    }
                    if let Ok(built) = path.build() {
                        window.paint_path(built, rgb(ink));
                    }
                },
            )
            .size_full(),
        )
}

#[derive(Default)]
struct DragData {
    offset_x: f32,
    offset_y: f32,
    viewport: Size<f32>,
    capsule: Size<f32>,
    dragging: Option<(Point<Pixels>, f32, f32)>,
}

impl DragData {
    fn has_layout(&self) -> bool {
        self.viewport.width > 0.
            && self.viewport.height > 0.
            && self.capsule.width > 0.
            && self.capsule.height > 0.
    }

    fn default_origin(&self) -> (f32, f32) {
        let x = (self.viewport.width - self.capsule.width - RIGHT_DOCK_MARGIN)
            .max(EDGE_MARGIN)
            .round();
        let y = ((self.viewport.height - self.capsule.height) * 0.5)
            .max(EDGE_MARGIN)
            .round();
        (x, y)
    }

    fn clamped_origin(&self) -> (f32, f32) {
        let (dx, dy) = self.default_origin();
        let max_x = (self.viewport.width - self.capsule.width - EDGE_MARGIN).max(EDGE_MARGIN);
        let max_y = (self.viewport.height - self.capsule.height - EDGE_MARGIN).max(EDGE_MARGIN);
        (
            (dx + self.offset_x).clamp(EDGE_MARGIN, max_x).round(),
            (dy + self.offset_y).clamp(EDGE_MARGIN, max_y).round(),
        )
    }

    fn clamp_offset_in_place(&mut self) {
        if !self.has_layout() {
            return;
        }
        let (dx, dy) = self.default_origin();
        let (cx, cy) = self.clamped_origin();
        self.offset_x = cx - dx;
        self.offset_y = cy - dy;
    }
}

/// Window-owned pointer drag state for the right-edge vertical capsule.
#[derive(Clone, Default)]
pub(crate) struct CapsuleDrag(Rc<RefCell<DragData>>);

impl CapsuleDrag {
    pub(crate) fn reset(&self) {
        let mut data = self.0.borrow_mut();
        data.offset_x = 0.;
        data.offset_y = 0.;
        data.dragging = None;
    }

    pub(crate) fn cancel_drag(&self) {
        self.0.borrow_mut().dragging = None;
    }

    fn is_dragging(&self) -> bool {
        self.0.borrow().dragging.is_some()
    }
}

/// Window-owned live scrubbing state for the vertical volume-style scroll bar inside the right capsule.
#[derive(Default)]
struct ScrubberData {
    dragging: bool,
    track_bounds: Bounds<Pixels>,
    active_until: Option<Instant>,
}

#[derive(Clone, Default)]
pub(crate) struct ScrubberState(Rc<RefCell<ScrubberData>>, [Hold; 2]);

impl ScrubberState {
    pub(crate) fn reset(&self) {
        let mut data = self.0.borrow_mut();
        data.dragging = false;
        data.active_until = None;
        self.1.iter().for_each(Hold::cancel);
    }

    pub(crate) fn hold(&self, forward: bool) -> &Hold {
        &self.1[usize::from(forward)]
    }

    pub(crate) fn pulse(&self) {
        self.0.borrow_mut().active_until = Some(Instant::now() + Duration::from_millis(650));
    }

    fn is_active(&self) -> bool {
        let data = self.0.borrow();
        data.dragging || data.active_until.is_some_and(|t| Instant::now() < t)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Press {
    #[default]
    Idle,
    Down(u64),
    Fired,
}

/// The pointer can outlive the render that received MouseDown.
#[derive(Clone, Default)]
pub(crate) struct Hold {
    serial: Rc<Cell<u64>>,
    press: Rc<Cell<Press>>,
}

impl Hold {
    fn start(&self) -> u64 {
        let serial = self.serial.get().wrapping_add(1);
        self.serial.set(serial);
        self.press.set(Press::Down(serial));
        serial
    }

    fn fire(&self, serial: u64) -> bool {
        if self.press.get() != Press::Down(serial) { return false; }
        self.press.set(Press::Fired);
        true
    }

    fn release(&self) -> bool {
        matches!(self.press.replace(Press::Idle), Press::Down(_))
    }

    fn cancel(&self) {
        self.press.set(Press::Idle);
    }
}

pub(crate) fn with_hold(
    button: Stateful<Div>,
    hold: &Hold,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    on_long_press: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let down = hold.clone();
    let up = hold.clone();
    let outside = hold.clone();
    let long_action = Rc::new(on_long_press);
    button
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            let serial = down.start();
            let hold = down.clone();
            let action = long_action.clone();
            window.spawn(cx, async move |cx| {
                cx.background_executor().timer(Duration::from_millis(LONG_PRESS_MS)).await;
                if hold.fire(serial) {
                    let _ = cx.update(|window, cx| action(window, cx));
                }
            }).detach();
            cx.stop_propagation();
        })
        .on_mouse_up(MouseButton::Left, move |_, window, cx| {
            if up.release() { on_click(window, cx); }
            cx.stop_propagation();
        })
        .on_mouse_up_out(MouseButton::Left, move |_, _, _| outside.cancel())
}

pub(crate) fn pill_fill(theme: &ThemeSnapshot) -> Background {
    let dark = colors::dark_surface(theme.canvas);
    let (top, bottom, alpha) = if dark {
        (
            ui_style::blend(theme.raised, theme.panel, 0.44),
            ui_style::blend(theme.panel, theme.raised, 0.56),
            0xeb,
        )
    } else {
        (
            ui_style::blend(theme.panel, theme.raised, 0.28),
            ui_style::blend(theme.raised, theme.panel, 0.35),
            0xf5,
        )
    };
    linear_gradient(
        180.,
        linear_color_stop(rgba((top << 8) | alpha), 0.),
        linear_color_stop(rgba((bottom << 8) | alpha), 1.),
    )
}

pub(crate) fn pill_border(theme: &ThemeSnapshot, highlighted: bool) -> Rgba {
    if highlighted {
        return rgba((theme.accent << 8) | 0x82);
    }
    let dark = colors::dark_surface(theme.canvas);
    if dark {
        rgba((0xffffff << 8) | 0x1c)
    } else {
        let edge = ui_style::blend(theme.border, theme.panel, 0.52);
        rgba((edge << 8) | 0x62)
    }
}

fn pill_hover_border(theme: &ThemeSnapshot) -> Rgba {
    let dark = colors::dark_surface(theme.canvas);
    let edge = ui_style::blend(theme.accent, theme.border, if dark { 0.38 } else { 0.28 });
    rgba((edge << 8) | if dark { 0x68 } else { 0x6c })
}

pub(crate) fn pill_shadows(theme: &ThemeSnapshot, elevated: bool) -> Vec<BoxShadow> {
    let dark = colors::dark_surface(theme.canvas);
    let ambient = if elevated {
        if dark { 0.46 } else { 0.14 }
    } else if dark {
        0.34
    } else {
        0.095
    };
    let contact = if dark { 0.28 } else { 0.045 };
    vec![
        BoxShadow {
            color: Hsla { h: 0., s: 0., l: 0., a: ambient },
            offset: point(px(0.), px(if elevated { 9. } else { 5. })),
            blur_radius: px(if elevated { 22. } else { 16. }),
            spread_radius: px(-3.),
        },
        BoxShadow {
            color: Hsla { h: 0., s: 0., l: 0., a: contact },
            offset: point(px(0.), px(1.)),
            blur_radius: px(3.),
            spread_radius: px(0.),
        },
    ]
}

/// Delicate horizontal separator inside a vertical floating capsule.
pub(crate) fn vertical_divider(theme: &ThemeSnapshot) -> Div {
    let dark = colors::dark_surface(theme.canvas);
    div()
        .w(px(16.))
        .h(px(1.))
        .my(px(2.))
        .flex_none()
        .bg(if dark {
            rgba((0xffffff << 8) | 0x18)
        } else {
            rgba((theme.border << 8) | 0x66)
        })
}

fn tool_button_shell(
    id: impl Into<ElementId>,
    label: String,
    enabled: bool,
    selected: bool,
    vertical: bool,
    theme: &ThemeSnapshot,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> (Stateful<Div>, u32) {
    let edge = if vertical { VERTICAL_BUTTON_EDGE } else { HORIZONTAL_BUTTON_EDGE };
    let hint_theme = theme.clone();
    let surface = ui_style::blend(theme.panel, theme.raised, 0.35);
    let palette = colors::surface(theme, surface);
    let face = ui_style::button::Face::new(
        &palette,
        if selected { ui_style::button::Tone::Selected } else { ui_style::button::Tone::Quiet },
        enabled,
    );
    let ink = if !enabled {
        palette.disabled
    } else if selected {
        colors::readable(palette.accent, face.fill, 4.5)
    } else {
        palette.text
    };
    let active_ring = rgba((palette.accent << 8) | 0x44);
    let button = face
        .feedback(
            div()
                .id(id)
                .size(px(edge))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(if selected && enabled { active_ring } else { rgba(0) })
                .when(selected && enabled, |d| d.bg(rgb(face.fill))),
        )
        .when(enabled, |d| {
            d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |event, window, cx| {
                    if !event.is_keyboard() {
                        on_click(window, cx);
                    }
                    cx.stop_propagation();
                })
        })
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint { text: label.clone(), theme: hint_theme.clone() }).into()
        });
    (button, ink)
}

/// Concentric circular button using the unified `1.25px` geometric vector icon set.
pub(crate) fn vector_button(
    id: impl Into<ElementId>,
    icon: CapsuleIcon,
    label: impl Into<String>,
    enabled: bool,
    selected: bool,
    vertical: bool,
    theme: &ThemeSnapshot,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let (button, ink) = tool_button_shell(id, label.into(), enabled, selected, vertical, theme, on_click);
    button.child(vector_glyph(icon, ink))
}

/// Concentric circular button supporting distinct short-click and long-press actions.
pub(crate) fn press_button(
    id: impl Into<ElementId>,
    icon: CapsuleIcon,
    label: impl Into<String>,
    enabled: bool,
    selected: bool,
    vertical: bool,
    theme: &ThemeSnapshot,
    hold: &Hold,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    on_long_press: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let edge = if vertical { VERTICAL_BUTTON_EDGE } else { HORIZONTAL_BUTTON_EDGE };
    let hint_theme = theme.clone();
    let label = label.into();
    let surface = ui_style::blend(theme.panel, theme.raised, 0.35);
    let palette = colors::surface(theme, surface);
    let face = ui_style::button::Face::new(
        &palette,
        if selected { ui_style::button::Tone::Selected } else { ui_style::button::Tone::Quiet },
        enabled,
    );
    let ink = if !enabled {
        palette.disabled
    } else if selected {
        colors::readable(palette.accent, face.fill, 4.5)
    } else {
        palette.text
    };
    let active_ring = rgba((palette.accent << 8) | 0x44);

    face.feedback(
        div()
            .id(id)
            .size(px(edge))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(if selected && enabled { active_ring } else { rgba(0) })
            .when(selected && enabled, |d| d.bg(rgb(face.fill))),
    )
    .when(enabled, |d| with_hold(d, hold, on_click, on_long_press))
    .tooltip(move |_, cx| {
        cx.new(|_| ui_style::Hint { text: label.clone(), theme: hint_theme.clone() }).into()
    })
    .child(vector_glyph(icon, ink))
}

/// Unified counter readout inside a vertical capsule (PDF current/total page OR Image current/total index).
/// Renders as ONE cohesive recessed vertical fraction badge (`current` / hairline / `total` + micro progress)
/// so both numbers feel harmoniously framed and proportioned across all preview formats.
pub(crate) fn vertical_counter_readout(
    theme: &ThemeSnapshot,
    current_widget: AnyElement,
    current_index: usize,
    total: usize,
) -> AnyElement {
    let surface = ui_style::blend(theme.panel, theme.raised, 0.42);
    let muted = colors::readable(theme.muted, surface, 4.5);
    let dark = colors::dark_surface(theme.canvas);
    let ratio = if total <= 1 {
        1.0_f32
    } else {
        (current_index.saturating_sub(1) as f32 / (total - 1) as f32).clamp(0.08, 1.0)
    };
    let pill_bg = if dark {
        rgba((theme.canvas << 8) | 0xa8)
    } else {
        rgba((theme.canvas << 8) | 0xc8)
    };
    let pill_edge = if dark {
        rgba((0xffffff << 8) | 0x1a)
    } else {
        rgba((theme.border << 8) | 0x6a)
    };
    let rule_color = if dark {
        rgba((0xffffff << 8) | 0x22)
    } else {
        rgba((theme.border << 8) | 0x7a)
    };
    let hover_border = rgba((theme.accent << 8) | 0x7a);

    div()
        .w(px(VERTICAL_BUTTON_EDGE))
        .py(px(5.))
        .px(px(2.))
        .my(px(1.))
        .rounded(px(9.))
        .border_1()
        .border_color(pill_edge)
        .bg(pill_bg)
        .hover(move |s| s.border_color(hover_border))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(2.))
        .child(
            div()
                .w_full()
                .h(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .child(current_widget),
        )
        .child(
            div()
                .w(px(14.))
                .h(px(1.))
                .rounded_full()
                .bg(rule_color),
        )
        .child(
            div()
                .w_full()
                .h(px(14.))
                .flex()
                .items_center()
                .justify_center()
                .font_family("Consolas")
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .line_height(relative(1.0))
                .text_color(rgb(muted))
                .child(total.max(1).to_string()),
        )
        .child(
            div()
                .w(px(18.))
                .h(px(3.))
                .mt(px(2.))
                .rounded_full()
                .overflow_hidden()
                .bg(if dark {
                    rgba((0xffffff << 8) | 0x18)
                } else {
                    rgba((theme.border << 8) | 0x60)
                })
                .child(
                    div()
                        .h_full()
                        .w(relative(ratio))
                        .rounded_full()
                        .bg(rgb(theme.accent)),
                ),
        )
        .into_any_element()
}

/// Volume-style interactive vertical scroll scrubber for Text / Code / Markdown right capsules.
/// - `↑` / `↓`: single click steps several lines; long-press jumps straight to Top / Bottom.
/// - Center track: drag or hover+wheel to scrub smoothly; lights up dynamically during document wheel scroll.
pub(crate) fn vertical_scrubber_items(
    id_prefix: &'static str,
    state: &ScrubberState,
    theme: &ThemeSnapshot,
    ratio: f32,
    scrollable: bool,
    on_step: Rc<dyn Fn(f32, &mut Window, &mut App)>,
    on_jump_edge: Rc<dyn Fn(bool, &mut Window, &mut App)>,
    on_scrub: Rc<dyn Fn(f32, &mut Window, &mut App)>,
) -> Vec<AnyElement> {
    let clamped = ratio.clamp(0., 1.);
    let dragging_thumb = state.0.borrow().dragging;
    let dark = colors::dark_surface(theme.canvas);

    let up_step = on_step.clone();
    let up_edge = on_jump_edge.clone();
    let up_state = state.clone();
    let up_state_hold = state.clone();
    let up_btn = press_button(
        (id_prefix, 1u64),
        CapsuleIcon::Up,
        fm_settings::localization::tr("向上滚动（长按回到顶部）"),
        scrollable && clamped > 0.001,
        false,
        true,
        theme,
        state.hold(false),
        move |window, cx| {
            up_state.pulse();
            up_step(-1., window, cx);
        },
        move |window, cx| {
            up_state_hold.pulse();
            up_edge(false, window, cx);
        },
    )
    .into_any_element();

    let down_step = on_step.clone();
    let down_edge = on_jump_edge.clone();
    let down_state = state.clone();
    let down_state_hold = state.clone();
    let down_btn = press_button(
        (id_prefix, 2u64),
        CapsuleIcon::Down,
        fm_settings::localization::tr("向下滚动（长按跳到底部）"),
        scrollable && clamped < 0.999,
        false,
        true,
        theme,
        state.hold(true),
        move |window, cx| {
            down_state.pulse();
            down_step(1., window, cx);
        },
        move |window, cx| {
            down_state_hold.pulse();
            down_edge(true, window, cx);
        },
    )
    .into_any_element();

    let ratio_from_y = |y: Pixels, bounds: Bounds<Pixels>| -> f32 {
        let h = f32::from(bounds.size.height).max(1.);
        let pad = 6.;
        ((f32::from(y - bounds.top()) - pad) / (h - pad * 2.).max(1.)).clamp(0., 1.)
    };

    let track_bg = if dark {
        rgba((0xffffff << 8) | 0x1c)
    } else {
        rgba((theme.border << 8) | 0x7e)
    };
    let accent = theme.accent;
    let thumb_fill = if dark { theme.text } else { 0xffffff };
    let thumb_ring = rgba((accent << 8) | 0xcc);
    let thumb_shadow = BoxShadow {
        color: Hsla { h: 0., s: 0., l: 0., a: if dark { 0.35 } else { 0.16 } },
        offset: point(px(0.), px(1.)),
        blur_radius: px(3.),
        spread_radius: px(0.),
    };

    let measure_state = state.0.clone();
    let down_scrub_state = state.clone();
    let down_scrub_cb = on_scrub.clone();
    let move_scrub_state = state.clone();
    let move_scrub_cb = on_scrub.clone();
    let up_scrub_state = state.clone();
    let wheel_scrub_state = state.clone();
    let wheel_step = on_step.clone();
    let hint_theme = theme.clone();

    let track = div()
        .id((id_prefix, 3u64))
        .relative()
        .w(px(VERTICAL_BUTTON_EDGE))
        .h(px(62.))
        .my(px(1.))
        .flex_none()
        .when(scrollable, |d| d.cursor_pointer())
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: fm_settings::localization::tr("拖动或滚轮定位文档进度").into(),
                theme: hint_theme.clone(),
            })
            .into()
        })
        .when(scrollable, |d| {
            d.on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let bounds = {
                    let mut data = down_scrub_state.0.borrow_mut();
                    data.dragging = true;
                    data.active_until = Some(Instant::now() + Duration::from_millis(800));
                    data.track_bounds
                };
                if f32::from(bounds.size.height) > 1. {
                    down_scrub_cb(ratio_from_y(event.position.y, bounds), window, cx);
                }
                cx.stop_propagation();
            })
            .on_scroll_wheel(move |event, window, cx| {
                let delta = event.delta.pixel_delta(px(1.));
                let y = f32::from(delta.y);
                if y.abs() < 0.01 {
                    return;
                }
                wheel_scrub_state.pulse();
                wheel_step(if y < 0. { 0.65 } else { -0.65 }, window, cx);
                cx.stop_propagation();
            })
        })
        .child(
            canvas(
                move |bounds, _, _| {
                    measure_state.borrow_mut().track_bounds = bounds;
                },
                move |bounds, _, window, _| {
                    let w = f32::from(bounds.size.width);
                    let h = f32::from(bounds.size.height);
                    let pad = 6.;
                    let usable = (h - pad * 2.).max(1.);
                    let cx_pos = f32::from(bounds.left()) + w * 0.5;
                    let top_y = f32::from(bounds.top()) + pad;
                    let bar_w = if dragging_thumb { 4.5 } else { 4.0 };

                    // Track groove
                    window.paint_quad(
                        fill(
                            Bounds::new(
                                point(px(cx_pos - bar_w * 0.5), px(top_y)),
                                size(px(bar_w), px(usable)),
                            ),
                            track_bg,
                        )
                        .corner_radii(px(bar_w * 0.5)),
                    );

                    // Filled progress volume bar
                    if scrollable {
                        let fill_h = (usable * clamped).max(bar_w);
                        window.paint_quad(
                            fill(
                                Bounds::new(
                                    point(px(cx_pos - bar_w * 0.5), px(top_y)),
                                    size(px(bar_w), px(fill_h)),
                                ),
                                rgb(accent),
                            )
                            .corner_radii(px(bar_w * 0.5)),
                        );
                        let thumb_d = if dragging_thumb { 10. } else { 9. };
                        let thumb_y = top_y + usable * clamped - thumb_d * 0.5;
                        let thumb_bounds = Bounds::new(
                            point(px(cx_pos - thumb_d * 0.5), px(thumb_y)),
                            size(px(thumb_d), px(thumb_d)),
                        );
                        window.paint_shadows(
                            thumb_bounds,
                            Corners::all(px(thumb_d * 0.5)),
                            &[thumb_shadow],
                        );
                        window.paint_quad(
                            fill(thumb_bounds, rgb(thumb_fill))
                                .corner_radii(px(thumb_d * 0.5))
                                .border_widths(px(1.5))
                                .border_color(thumb_ring),
                        );
                    }

                    let mv_state = move_scrub_state.clone();
                    let mv_cb = move_scrub_cb.clone();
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
                            window.refresh();
                            return;
                        }
                        if f32::from(tb.size.height) > 1. {
                            mv_state.pulse();
                            mv_cb(ratio_from_y(event.position.y, tb), window, cx);
                        }
                        cx.stop_propagation();
                    });

                    let end_state = up_scrub_state.clone();
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                            return;
                        }
                        let was_drag = {
                            let mut d = end_state.0.borrow_mut();
                            std::mem::replace(&mut d.dragging, false)
                        };
                        if was_drag {
                            end_state.pulse();
                            window.refresh();
                            cx.stop_propagation();
                        }
                    });
                },
            )
            .size_full(),
        )
        .into_any_element();

    vec![up_btn, track, down_btn]
}

/// Props for the seamless 3D-elevated, adaptive-width search wing fused directly into the capsule's `🔍` slot.
pub(crate) struct SearchFlyoutProps {
    pub id: &'static str,
    pub epoch: u64,
    pub query_input: AnyElement,
    pub query_focused: bool,
    pub query_chars: usize,
    pub index_input: AnyElement,
    pub index_focused: bool,
    pub total_hits: usize,
    pub status_note: String,
    pub can_navigate: bool,
    pub on_prev: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_next: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_close: Rc<dyn Fn(&mut Window, &mut App)>,
}

fn flyout_target_width(props: &SearchFlyoutProps, max_available: f32) -> f32 {
    let has_query = props.query_chars > 0 || props.total_hits > 0 || !props.status_note.is_empty();
    let desired = if !has_query {
        FLYOUT_MIN_WIDTH
    } else {
        let digits = props.total_hits.max(1).ilog10() as f32 + 1.;
        // Reserve clean room for: counter ([idx] / N) + prev/next + divider + close + fused search cap
        let controls_w = 152. + digits * 6.5;
        let query_w = (54. + props.query_chars as f32 * 7.8).clamp(58., 184.);
        (controls_w + query_w).clamp(218., FLYOUT_MAX_WIDTH)
    };
    desired.min(max_available.max(FLYOUT_MIN_WIDTH))
}

fn flyout_3d_shadows(theme: &ThemeSnapshot) -> Vec<BoxShadow> {
    let dark = colors::dark_surface(theme.canvas);
    vec![
        BoxShadow {
            color: Hsla { h: 0., s: 0., l: 0., a: if dark { 0.56 } else { 0.18 } },
            offset: point(px(0.), px(10.)),
            blur_radius: px(24.),
            spread_radius: px(-3.),
        },
        BoxShadow {
            color: Hsla { h: 0., s: 0., l: 0., a: if dark { 0.34 } else { 0.10 } },
            offset: point(px(-2.), px(3.)),
            blur_radius: px(10.),
            spread_radius: px(-1.),
        },
        BoxShadow {
            color: Hsla { h: 0., s: 0., l: 0., a: if dark { 0.28 } else { 0.06 } },
            offset: point(px(0.), px(1.)),
            blur_radius: px(3.),
            spread_radius: px(0.),
        },
    ]
}

/// Builds the fused, 3D-elevated, adaptive-width search wing whose active circular `🔍` cap
/// locks directly onto the right capsule's top `🔍` slot and unfolds smoothly leftward (or rightward if docked left).
fn build_fused_search_wing(
    theme: &ThemeSnapshot,
    props: SearchFlyoutProps,
    target_w: f32,
    expand_left: bool,
) -> AnyElement {
    let dark = colors::dark_surface(theme.canvas);
    let surface = ui_style::blend(theme.panel, theme.raised, 0.36);
    let palette = colors::surface(theme, surface);
    let focused = props.query_focused || props.index_focused;
    let has_query = props.query_chars > 0 || props.total_hits > 0 || !props.status_note.is_empty();
    let border = if focused {
        rgba((theme.accent << 8) | 0xb4)
    } else {
        rgba((theme.accent << 8) | if dark { 0x62 } else { 0x68 })
    };
    let idx_border = if props.index_focused {
        rgba((theme.accent << 8) | 0x99)
    } else if dark {
        rgba((0xffffff << 8) | 0x1e)
    } else {
        rgba((theme.border << 8) | 0x72)
    };
    let idx_bg = if dark {
        rgba((theme.canvas << 8) | 0xb8)
    } else {
        rgba((theme.canvas << 8) | 0xdc)
    };
    let muted = colors::readable(theme.muted, surface, 4.5);

    let mini_btn = |sub_id: u64,
                    icon: CapsuleIcon,
                    tip: &'static str,
                    enabled: bool,
                    cb: Rc<dyn Fn(&mut Window, &mut App)>| {
        let face = ui_style::button::Face::new(&palette, ui_style::button::Tone::Quiet, enabled);
        let ink = if enabled { palette.text } else { palette.disabled };
        let hint_theme = theme.clone();
        face.feedback(
            div()
                .id((props.id, sub_id))
                .size(px(22.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full(),
        )
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint { text: tip.to_owned(), theme: hint_theme.clone() }).into()
        })
        .when(enabled, |d| {
            d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |e, window, cx| {
                    if !e.is_keyboard() {
                        cb(window, cx);
                    }
                    cx.stop_propagation();
                })
        })
        .child(vector_glyph(icon, ink))
    };

    // Fused glowing circular `🔍` end cap sitting directly over the capsule's `🔍` slot
    let close_cap_cb = props.on_close.clone();
    let cap_hint_theme = theme.clone();
    let cap_hover = rgb(ui_style::blend(0xffffff, theme.accent, 0.14));
    let cap_shadow = BoxShadow {
        color: Hsla { h: 0., s: 0., l: 0., a: if dark { 0.36 } else { 0.20 } },
        offset: point(px(0.), px(1.)),
        blur_radius: px(4.),
        spread_radius: px(0.),
    };
    let fused_cap = div()
        .id((props.id, 30u64))
        .size(px(VERTICAL_BUTTON_EDGE))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(rgb(theme.accent))
        .hover(move |s| s.bg(cap_hover))
        .shadow(vec![cap_shadow])
        .cursor_pointer()
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: fm_settings::localization::tr("收起查找栏 · Esc").into(),
                theme: cap_hint_theme.clone(),
            })
            .into()
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |e, window, cx| {
            if !e.is_keyboard() {
                close_cap_cb(window, cx);
            }
            cx.stop_propagation();
        })
        .child(vector_glyph(CapsuleIcon::Search, theme.on_accent));

    let counter_section = has_query.then(|| {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(
                div()
                    .w(px(26.))
                    .h(px(20.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(idx_border)
                    .bg(idx_bg)
                    .child(props.index_input),
            )
            .child(
                div()
                    .pl(px(1.))
                    .pr(px(2.))
                    .font_family("Consolas")
                    .text_size(px(11.))
                    .text_color(rgb(muted))
                    .child(format!("/{}", props.total_hits)),
            )
            .child(mini_btn(20, CapsuleIcon::Up, fm_settings::localization::tr("上一个匹配 · Shift+F3"), props.can_navigate, props.on_prev))
            .child(mini_btn(21, CapsuleIcon::Down, fm_settings::localization::tr("下一个匹配 · F3"), props.can_navigate, props.on_next))
            .child(div().w(px(1.)).h(px(13.)).mx(px(1.)).bg(rgba((theme.border << 8) | 0x62)))
    });

    let close_btn = mini_btn(22, CapsuleIcon::Close, fm_settings::localization::tr("关闭查找 · Esc"), true, props.on_close);
    let input_slot = div()
        .flex_1()
        .min_w(px(46.))
        .h(px(24.))
        .pl(px(if expand_left { 6. } else { 2. }))
        .flex()
        .items_center()
        .child(props.query_input);

    let mut bar = div()
        .id((props.id, 10u64))
        .h(px(FLYOUT_HEIGHT))
        .px(px(3.))
        .flex()
        .items_center()
        .gap(px(2.))
        .overflow_hidden()
        .rounded_full()
        .border_1()
        .border_color(border)
        .bg(pill_fill(theme))
        .shadow(flyout_3d_shadows(theme))
        .font(ui_style::font(theme))
        .text_size(px(theme.details_font_size))
        .text_color(rgb(theme.text))
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

    if expand_left {
        bar = bar
            .child(input_slot)
            .children(counter_section)
            .child(close_btn)
            .child(fused_cap);
    } else {
        bar = bar
            .child(fused_cap)
            .child(input_slot)
            .children(counter_section)
            .child(close_btn);
    }

    let duration = ui_style::motion_duration(theme, ui_style::MotionRole::Popup)
        .min(Duration::from_millis(210));
    let animated_bar: AnyElement = if duration.is_zero() {
        bar.w(px(target_w)).into_any_element()
    } else {
        bar.with_animation(
            (props.id, props.epoch),
            Animation::new(duration),
            move |element, progress| {
                // Elastic-feel cubic unfold out of the 36px magnifying glass cap!
                let eased = 1. - (1. - progress).powi(3);
                let current_w = FLYOUT_HEIGHT + (target_w - FLYOUT_HEIGHT) * eased;
                element
                    .w(px(current_w))
                    .opacity(0.35 + 0.65 * eased)
            },
        )
        .into_any_element()
    };

    let status_chip = (!props.status_note.is_empty()).then(|| {
        div()
            .px(px(9.))
            .py(px(2.5))
            .mr(px(if expand_left { VERTICAL_WIDTH + 4. } else { 0. }))
            .ml(px(if expand_left { 0. } else { VERTICAL_WIDTH + 4. }))
            .rounded_full()
            .border_1()
            .border_color(pill_border(theme, false))
            .bg(pill_fill(theme))
            .shadow(pill_shadows(theme, false))
            .text_size(px(11.))
            .text_color(rgb(muted))
            .child(props.status_note)
    });

    div()
        .w(px(target_w))
        .flex()
        .flex_col()
        .when(expand_left, |d| d.items_end())
        .when(!expand_left, |d| d.items_start())
        .gap(px(4.))
        .child(animated_bar)
        .children(status_chip)
        .into_any_element()
}

/// Concentric circular button using a Fluent glyph (for controls not in the vector set).
#[allow(dead_code)]
pub(crate) fn icon_button(
    id: impl Into<ElementId>,
    glyph: Glyph,
    label: impl Into<String>,
    enabled: bool,
    selected: bool,
    vertical: bool,
    theme: &ThemeSnapshot,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let icon_size = if vertical { 12.5 } else { 13. };
    let (button, ink) = tool_button_shell(id, label.into(), enabled, selected, vertical, theme, on_click);
    button.child(ui_style::glyph(glyph, icon_size, ink))
}

/// Smooth concentric horizontal floating pill for Sidebar Quick Preview.
pub(crate) fn horizontal_shell(theme: &ThemeSnapshot) -> Div {
    div()
        .flex()
        .items_center()
        .flex_none()
        .max_w_full()
        .h(px(HORIZONTAL_HEIGHT))
        .px(px(5.))
        .py(px(4.))
        .gap(px(3.))
        .rounded(px(HORIZONTAL_HEIGHT * 0.5))
        .border_1()
        .border_color(pill_border(theme, false))
        .bg(pill_fill(theme))
        .shadow(pill_shadows(theme, false))
        .font(ui_style::font(theme))
        .text_size(px(theme.details_font_size))
        .text_color(rgb(theme.text))
        .occlude()
}

/// Sibling layers placed inside a `.relative()` preview viewport so clicks and
/// wheel scrolling pass unobstructed everywhere outside the floating capsule & search flyout.
pub(crate) struct VerticalOverlay {
    pub observer: AnyElement,
    pub flyout: Option<AnyElement>,
    pub capsule: AnyElement,
}

/// Sleek, unified draggable right-edge vertical capsule for Standalone Space Quick Preview.
pub(crate) fn vertical_overlay(
    drag: &CapsuleDrag,
    entry_id: impl Into<ElementId>,
    theme: &ThemeSnapshot,
    items: Vec<AnyElement>,
) -> VerticalOverlay {
    vertical_overlay_with_flyout(drag, entry_id, theme, items, None, None)
}

/// Draggable right-edge vertical capsule with optional seamless 3D search wing and capsule-level wheel handler.
pub(crate) fn vertical_overlay_with_flyout(
    drag: &CapsuleDrag,
    entry_id: impl Into<ElementId>,
    theme: &ThemeSnapshot,
    items: Vec<AnyElement>,
    flyout: Option<SearchFlyoutProps>,
    on_capsule_wheel: Option<Rc<dyn Fn(f32, &mut Window, &mut App)>>,
) -> VerticalOverlay {
    let measure_viewport = drag.0.clone();
    let paint_drag = drag.0.clone();
    let measure_capsule = drag.0.clone();
    let down_drag = drag.0.clone();
    let dragging = drag.is_dragging();

    let (has_layout, left, top, viewport_w) = {
        let data = drag.0.borrow();
        let has = data.has_layout();
        let (x, y) = data.clamped_origin();
        (has, x, y, data.viewport.width)
    };

    // Crisp 6-dot (2×3) tactile drag grip — visually distinct from top-right `···` More menu
    let dot_color = if dragging {
        rgba((theme.accent << 8) | 0xe2)
    } else {
        rgba((theme.muted << 8) | 0x6e)
    };
    let dot = || div().size(px(2.)).rounded_full().bg(dot_color);
    let dot_row = || div().flex().items_center().justify_center().gap(px(3.)).child(dot()).child(dot()).child(dot());
    let grip_hover_bg = ui_style::role_surface(theme, ui_style::SurfaceRole::ControlHover);
    let hint_theme = theme.clone();
    let grip = div()
        .id("preview-capsule-drag-handle")
        .w(px(VERTICAL_BUTTON_EDGE))
        .h(px(14.))
        .flex_none()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(2.))
        .rounded_full()
        .cursor(if dragging { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
        .hover(move |s| s.bg(grip_hover_bg))
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: fm_settings::localization::tr("按住拖动工具栏（双击复位）").into(),
                theme: hint_theme.clone(),
            })
            .into()
        })
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            let mut data = down_drag.borrow_mut();
            if event.click_count >= 2 {
                data.offset_x = 0.;
                data.offset_y = 0.;
                data.dragging = None;
                drop(data);
                window.refresh();
                cx.stop_propagation();
                return;
            }
            data.clamp_offset_in_place();
            let (ox, oy) = (data.offset_x, data.offset_y);
            data.dragging = Some((event.position, ox, oy));
            drop(data);
            window.refresh();
            cx.stop_propagation();
        })
        .child(dot_row())
        .child(dot_row());

    let hover_edge = pill_hover_border(theme);
    let pill = div()
        .id("preview-vertical-capsule")
        .relative()
        .w(px(VERTICAL_WIDTH))
        .p(px(VERTICAL_PADDING))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(2.))
        .rounded(px(VERTICAL_WIDTH * 0.5))
        .border_1()
        .border_color(pill_border(theme, dragging))
        .bg(pill_fill(theme))
        .shadow(pill_shadows(theme, dragging))
        .opacity(if dragging { 1. } else { 0.96 })
        .hover(move |s| s.opacity(1.).border_color(hover_edge))
        .font(ui_style::font(theme))
        .text_size(px((theme.details_font_size - 1.).max(10.)))
        .text_color(rgb(theme.text))
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when_some(on_capsule_wheel, |d, on_wheel| {
            d.on_scroll_wheel(move |event, window, cx| {
                let delta = event.delta.pixel_delta(px(1.));
                let y = f32::from(delta.y);
                if y.abs() < 0.01 {
                    return;
                }
                on_wheel(y, window, cx);
                cx.stop_propagation();
            })
        })
        .child(
            canvas(
                move |bounds, window, _| {
                    let mut data = measure_capsule.borrow_mut();
                    let w = f32::from(bounds.size.width).round();
                    let h = f32::from(bounds.size.height).round();
                    // Ignore ±1px sub-pixel DPI rounding jitter; only re-layout on genuine size changes.
                    let changed = data.capsule.width <= 0.
                        || data.capsule.height <= 0.
                        || (data.capsule.width - w).abs() > 1.5
                        || (data.capsule.height - h).abs() > 1.5;
                    if changed && w > 0. && h > 0. {
                        data.capsule = Size { width: w, height: h };
                        window.request_animation_frame();
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .child(grip)
        .children(items);

    let positioned_flyout = flyout.map(|props| {
        let max_avail = if has_layout {
            (viewport_w - EDGE_MARGIN * 2.).max(FLYOUT_MIN_WIDTH)
        } else {
            FLYOUT_MAX_WIDTH
        };
        let target_w = flyout_target_width(&props, max_avail);
        if has_layout {
            let desired_left = left + VERTICAL_WIDTH - target_w;
            let expand_left = desired_left >= EDGE_MARGIN;
            let flyout_left = if expand_left {
                desired_left
            } else {
                left.min((viewport_w - target_w - EDGE_MARGIN).max(EDGE_MARGIN))
            };
            // Align the 36px-tall search wing concentrically over the 28px `🔍` button
            // (border 1 + pad 4 + grip 14 + gap 2.5 + 14 half-btn - 18 half-wing = 17.5px).
            let flyout_top = (top + 17.5).max(EDGE_MARGIN);
            let wing = build_fused_search_wing(theme, props, target_w, expand_left);
            div()
                .absolute()
                .left(px(flyout_left))
                .top(px(flyout_top))
                .child(wing)
                .into_any_element()
        } else {
            let wing = build_fused_search_wing(theme, props, target_w, true);
            div()
                .absolute()
                .right(px(RIGHT_DOCK_MARGIN))
                .top(px(48. + 17.5))
                .child(wing)
                .into_any_element()
        }
    });

    let positioned_capsule = if has_layout {
        div().absolute().left(px(left)).top(px(top)).child(pill)
    } else {
        div().absolute().right(px(RIGHT_DOCK_MARGIN)).top(px(48.)).child(pill)
    }.id(entry_id);

    let observer = canvas(
        move |bounds, window, _| {
            let mut data = measure_viewport.borrow_mut();
            let w = f32::from(bounds.size.width).round();
            let h = f32::from(bounds.size.height).round();
            let changed = data.viewport.width <= 0.
                || data.viewport.height <= 0.
                || (data.viewport.width - w).abs() > 1.5
                || (data.viewport.height - h).abs() > 1.5;
            if changed && w > 0. && h > 0. {
                data.viewport = Size { width: w, height: h };
                data.clamp_offset_in_place();
                window.request_animation_frame();
            }
        },
        move |_, _, window, _| {
            let moving = paint_drag.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let mut data = moving.borrow_mut();
                let Some((start, start_x, start_y)) = data.dragging else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    data.dragging = None;
                    drop(data);
                    window.refresh();
                    return;
                }
                data.offset_x = start_x + f32::from(event.position.x - start.x);
                data.offset_y = start_y + f32::from(event.position.y - start.y);
                data.clamp_offset_in_place();
                drop(data);
                window.refresh();
                cx.stop_propagation();
            });
            let ending = paint_drag.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                    return;
                }
                let mut data = ending.borrow_mut();
                if data.dragging.take().is_some() {
                    drop(data);
                    window.refresh();
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .inset_0();

    VerticalOverlay {
        observer: observer.into_any_element(),
        flyout: positioned_flyout,
        capsule: positioned_capsule.into_any_element(),
    }
}
