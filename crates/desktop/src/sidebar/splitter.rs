//! Invisible full-span hit target; only active states paint a compact boundary grip.
use super::feedback::{Feedback, focus_visible};
use crate::*;
use std::{cell::Cell, rc::Rc};
#[path="splitter_geometry.rs"] pub(crate) mod geometry;
pub(crate) fn sidebar_hit(
    s: &Browser, key: u64, dragging: bool, focused: bool,
    t: &ThemeSnapshot, cx: &mut Context<Browser>,
) -> Stateful<Div> {
    feedback_hit(s, key, true, geometry::sidebar_grip_fraction(), dragging, focused, t, cx)
}
pub(crate) fn hit(
    s: &Browser, key: u64, vertical: bool, dragging: bool, focused: bool,
    t: &ThemeSnapshot, cx: &mut Context<Browser>,
) -> Stateful<Div> {
    feedback_hit(s, key, vertical, 0.5, dragging, focused, t, cx)
}
pub(crate) fn pane_hit(
    s: &Browser, key: u64, handle: geometry::Handle, dragging: bool, focused: bool,
    t: &ThemeSnapshot, cx: &mut Context<Browser>,
) -> Stateful<Div> {
    feedback_hit(s, key, handle.axis == geometry::Axis::X, handle.fraction(), dragging, focused, t, cx)
}
fn feedback_hit(
    s: &Browser,
    key: u64,
    vertical: bool,
    fraction: f32,
    dragging: bool,
    _focused: bool,
    t: &ThemeSnapshot,
    cx: &mut Context<Browser>,
) -> Stateful<Div> {
    let cell: Rc<Cell<Feedback>> = s
        .sidebar_state
        .feedback
        .borrow_mut()
        .entry(key)
        .or_default()
        .clone();
    let hover = cell.clone();
    let down = cell.clone();
    let up = cell.clone();
    let outside = cell.clone();
    let paint_state = cell.clone();
    // The sidebar and Inspector callers historically pass false. Resolve their
    // same stable focus handle at paint time instead of trusting a cached flag.
    let focus = s.semantic_focus(key, cx);
    let keyboard_focus = s.accessibility_frame.as_ref()
        .and_then(|frame| frame.borrow().focus_visibility.clone())
        .map(|visibility| visibility.keyboard.clone());
    let accent = t.accent;
    let neutral = t.muted;
    let axis = if vertical { geometry::Axis::X } else { geometry::Axis::Y };
    let line = canvas(
        move |bounds, _, _| {
            let hit = geometry::Rect::new(f32::from(bounds.left()), f32::from(bounds.top()),
                f32::from(bounds.size.width), f32::from(bounds.size.height));
            (hit, geometry::Handle::grip_in_hit(axis, hit, fraction))
        },
        move |_, (hit, grip), window, _| {
            let pointer = window.mouse_position();
            let focused = focus_visible(focus.is_focused(window), keyboard_focus.as_ref().map(|flag| flag.get()));
            let appearance = paint_state.get().appearance(focused, dragging,
                window.is_window_active(), hit.contains(f32::from(pointer.x), f32::from(pointer.y)));
            if !appearance.visible() || grip.width <= 0. || grip.height <= 0. { return; }
            let mut ink: Hsla = rgb(if appearance.accent() { accent } else { neutral }).into();
            ink.a = appearance.alpha();
            window.paint_quad(fill(Bounds::new(point(px(grip.x), px(grip.y)),
                size(px(grip.width), px(grip.height))), ink)
                .corner_radii(px((geometry::GRIP_WIDTH / 2.).min(grip.width / 2.).min(grip.height / 2.))));
        },
    ).absolute().top_0().left_0().size_full();
    div()
        .id(("resize-feedback", key))
        .group("workspace-resize")
        .relative()
        .flex()
        .items_center()
        .justify_center()
        // This entire input rectangle stays transparent in every state.
        .child(line)
        .on_hover(cx.listener(move |_, over: &bool, _, cx| {
            let mut state = hover.get();
            state.hover(*over);
            hover.set(state);
            cx.notify();
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _, _, cx| {
                let mut s = down.get();
                s.pressed = true;
                down.set(s);
                cx.notify();
            }),
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |_, _, _, cx| {
                let mut s = up.get();
                s.pressed = false;
                up.set(s);
                cx.notify();
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(move |_, _, _, cx| {
                let mut s = outside.get();
                s.pressed = false;
                outside.set(s);
                cx.notify();
            }),
        )
}

/// Deferred prepaint runs after the file grid measured its current frame. The
/// semantic node, its input handlers and the painted grip receive one rectangle.
pub(crate) fn aligned_sidebar(inner: AnyElement, content: Rc<Cell<Bounds<Pixels>>>) -> AnyElement {
    AlignedSidebar { inner, content }.into_any_element()
}
struct AlignedSidebar { inner: AnyElement, content: Rc<Cell<Bounds<Pixels>>> }
impl IntoElement for AlignedSidebar {
    type Element = Self;
    fn into_element(self) -> Self { self }
}
impl Element for AlignedSidebar {
    type RequestLayoutState = ();
    type PrepaintState = bool;
    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> { None }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>,
        window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size = size(relative(1.).into(), relative(1.).into());
        (window.request_layout(style, [], cx), ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> bool {
        let rect = |b: Bounds<Pixels>| geometry::Rect::new(f32::from(b.left()), f32::from(b.top()),
            f32::from(b.size.width), f32::from(b.size.height));
        let handle = geometry::sidebar(rect(bounds), rect(self.content.get()));
        if handle.hit.width <= 0. || handle.hit.height <= 0. { return false; }
        self.inner.prepaint_as_root(point(px(handle.hit.x), px(handle.hit.y)),
            size(AvailableSpace::Definite(px(handle.hit.width)), AvailableSpace::Definite(px(handle.hit.height))), window, cx);
        true
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>,
        _: &mut (), visible: &mut bool, window: &mut Window, cx: &mut App) {
        if *visible { self.inner.paint(window, cx); }
    }
}
