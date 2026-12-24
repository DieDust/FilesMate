use super::{Density, Icon, capacity_fraction, icon_slot};
use crate::{ui_catalog::Glyph, ui_style};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
#[path="tab_join_geometry.rs"]mod tab_join_geometry;
#[path="tab_strip_layout.rs"]mod tab_strip_layout;
pub use tab_strip_layout::{adaptive_tab_plan, adaptive_tab_input_width};
pub(crate) use tab_strip_layout::fit_tab_widths;
#[cfg(test)]
#[path="tab_face_tests.rs"]mod tab_face_tests;

pub struct ShellSlots {
    pub tabs: AnyElement,
    pub navigation: AnyElement,
    pub sidebar: AnyElement,
    pub bookmarks: AnyElement,
    pub toolbar: AnyElement,
    /// Collection belongs above the directory, never in the status bar.
    pub collection: Option<AnyElement>,
    pub content: AnyElement,
    pub preview: Option<AnyElement>,
    pub status: AnyElement,
}

pub fn shell(slots: ShellSlots, t: &ThemeSnapshot) -> Div {
    shell_contents(slots, t).bg(ui_style::browser_frame(t))
}

/// Tool pages inherit the same frame as the caption from their outer wrapper.
pub(crate) fn shell_contents(slots: ShellSlots, t: &ThemeSnapshot) -> Div {
    div()
        .relative()
        .size_full()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .font(ui_style::font(t))
        .text_size(px(t.font_size))
        .text_color(rgb(t.text))
        .child(slots.tabs)
        .child(div().flex().flex_col().flex_1().min_h_0()
            .child(slots.navigation)
            .child(div().flex().flex_1().min_h_0().child(slots.sidebar).child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .when(!t.explorer, |d| d.rounded_tl(px(super::metrics(t).card_radius)))
                    .overflow_hidden()
                    .when(!t.explorer, |d| d.border_t_1()).border_l_1().border_color(rgb(ui_style::explorer::divider(t)))
                    .bg(ui_style::underlay_surface(t, t.panel))
                    .child(slots.bookmarks)
                    .child(slots.toolbar)
                    .children(slots.collection)
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .child(slots.content)
                            .children(slots.preview),
                    ),
            )))
        .child(slots.status)
}

pub fn tab_width(label: &str, t: &ThemeSnapshot, window: &Window) -> f32 {
    let text: SharedString = label.to_owned().into();
    let run = TextRun {
        len: text.len(),
        font: ui_style::font(t),
        color: rgb(t.text).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let m = super::metrics(t);
    (f32::from(
        window
            .text_system()
            .shape_line(text, px(super::ChromeRoles::TAB), &[run], None)
            .width,
    ) + m.glyph_slot * 2.
        + m.gap * 5.)
        .clamp(121., 192.)
}

#[derive(Clone, Copy)]
struct TabJoin {
    bounds: Bounds<Pixels>,
    visible: Bounds<Pixels>,
}

type TabHover = (TabJoin, Hsla);

#[derive(Clone, Copy)]
struct RaisedTab {
    join: TabJoin,
    lift: f32,
}

#[derive(Default)]
struct TabStripPaint {
    active: Option<RaisedTab>,
    hover: Option<TabHover>,
    lowering: Vec<RaisedTab>,
}

#[derive(Clone, Default)]
pub struct TabStripDivider {
    paint: std::rc::Rc<std::cell::RefCell<TabStripPaint>>,
    lift: Option<f32>,
}

impl TabStripDivider {
    pub(crate) fn with_lift(mut self, lift: Option<f32>) -> Self {
        self.lift = lift;
        self
    }
}

fn reset_tab_paint(divider: &TabStripDivider) {
    // Rebuild from visible faces each frame so a closed tab leaves no outline.
    let mut paint = divider.paint.borrow_mut();
    paint.active = None;
    paint.hover = None;
    paint.lowering.clear();
}

fn record_tab_face(divider: &TabStripDivider, join: TabJoin, active: bool,
    mouse: Point<Pixels>, hover_surface: Hsla) {
    if join.visible.size.width <= px(0.) || join.visible.size.height <= px(0.) {
        return;
    }
    let mut paint = divider.paint.borrow_mut();
    if active {
        paint.active = Some(RaisedTab { join, lift: divider.lift.unwrap_or(1.) });
    } else if let Some(lift) = divider.lift.filter(|lift| *lift > 0.) {
        paint.lowering.push(RaisedTab { join, lift });
    } else if join.visible.contains(&mouse) {
        paint.hover = Some((join, hover_surface));
    }
}

pub(crate) const TAB_HOVER_INSET: f32 = 4.;

fn tab_hover_geometry(face: Bounds<Pixels>, visible: Bounds<Pixels>) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
    let fill = face.inset(px(TAB_HOVER_INSET));
    let clip = fill.intersect(&visible);
    (clip.size.width > px(0.) && clip.size.height > px(0.)).then_some((fill, clip))
}

#[cfg(test)]
mod hover_record_tests {
 use super::*;
 use ::core::prelude::v1::test;
 fn bounds(left:f32)->Bounds<Pixels>{Bounds::new(point(px(left),px(0.)),size(px(100.),px(32.)))}
 #[test]fn later_non_hovered_tab_does_not_erase_middle_hover(){
  let divider=TabStripDivider::default();let first=bounds(100.);let next=bounds(200.);let mouse=point(px(150.),px(10.));let color=rgb(0x334455).into();
  record_tab_face(&divider,TabJoin{bounds:first,visible:first},false,mouse,color);
  record_tab_face(&divider,TabJoin{bounds:next,visible:next},false,mouse,color);
  assert_eq!(divider.paint.borrow().hover.as_ref().map(|(join,_)|join.bounds),Some(first));
 }
 #[test]fn a_new_frame_without_hover_has_no_stale_join(){
  let divider=TabStripDivider::default();let first=bounds(100.);
  record_tab_face(&divider,TabJoin{bounds:first,visible:first},false,point(px(150.),px(10.)),rgb(0x334455).into());
  reset_tab_paint(&divider);assert!(divider.paint.borrow().hover.is_none());
 }
 #[test]fn a_removed_active_tab_cannot_leave_a_stale_separator_gap(){
  let divider=TabStripDivider::default();let b=bounds(100.);
  record_tab_face(&divider,TabJoin{bounds:b,visible:b},true,point(px(150.),px(10.)),rgb(0x334455).into());
  reset_tab_paint(&divider);assert!(divider.paint.borrow().active.is_none());
 }
 #[test]fn clipped_or_off_surface_pointer_does_not_create_hover(){
  let divider=TabStripDivider::default();let first=bounds(100.);let clipped=Bounds::new(point(px(150.),px(0.)),size(px(50.),px(32.)));
  record_tab_face(&divider,TabJoin{bounds:first,visible:clipped},false,point(px(120.),px(10.)),rgb(0x334455).into());assert!(divider.paint.borrow().hover.is_none());
 }
 #[test]fn inactive_hover_leaves_space_on_all_four_edges(){
  let face=bounds(100.);
  let (fill,clip)=tab_hover_geometry(face,face).unwrap();
  assert_eq!(fill,Bounds::new(point(px(104.),px(4.)),size(px(92.),px(24.))));
  assert_eq!(fill,clip);
 }
 #[test]fn scrolling_clips_the_rounded_fill_without_moving_it(){
  let face=bounds(100.);let visible=Bounds::new(point(px(160.),px(0.)),size(px(40.),px(32.)));
  let (fill,clip)=tab_hover_geometry(face,visible).unwrap();
  assert_eq!(fill.left(),px(104.));assert_eq!(clip.left(),px(160.));
  assert_eq!(clip.right(),px(196.));
  let edge_only=Bounds::new(point(px(198.),px(0.)),size(px(2.),px(32.)));
  assert!(tab_hover_geometry(face,edge_only).is_none());
 }
}

pub fn tab(id: impl Into<ElementId>, label: impl Into<SharedString>, icon: AnyElement, close: AnyElement,
    active: bool, width: f32, t: &ThemeSnapshot) -> Stateful<Div> {
    tab_body(id, label, Some(icon), close, active, width, t, None, true, &[], None)
}
pub fn tab_in_strip(id: impl Into<ElementId>, label: impl Into<SharedString>, icon: AnyElement, close: AnyElement,
    active: bool, width: f32, t: &ThemeSnapshot, divider: TabStripDivider) -> Stateful<Div> {
    tab_body(id, label, Some(icon), close, active, width, t, Some(divider), true, &[], None)
}
type SegmentDecorator<'a> = &'a dyn Fn(usize, Stateful<Div>) -> Stateful<Div>;
pub struct PaneTabCaption {
    pub text: String,
    pub selected: bool,
    pub width: f32,
}
fn tab_body(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: Option<AnyElement>,
    close: AnyElement,
    active: bool,
    width: f32,
    t: &ThemeSnapshot,
    divider: Option<TabStripDivider>,
    show_separator: bool,
    group: &[PaneTabCaption],
    decorate: Option<SegmentDecorator<'_>>,
) -> Stateful<Div> {
    let joined = divider.is_some();
    tab_face(label, icon, close, active, width, t, divider, show_separator, group, decorate, None)
        .id(id)
        .cursor_pointer()
        .hover(move |d| {
            if joined || active { d } else {
                let mut hover: Hsla = rgb(t.text).into();
                hover.a = 0.04 * t.background_alpha.clamp(0., 1.);
                d.bg(hover)
            }
        })
}

fn tab_face_width(width: f32, active: bool) -> f32 {
    if active { width } else { (width - 6.75).max(76.) }
}

pub(crate) const TAB_TITLE_SIZE: f32 = super::ChromeRoles::TAB - 1.;
const TAB_LEFT_INSET: f32 = 12.;
const TAB_RIGHT_INSET: f32 = 8.;
const TAB_FACE_GAP: f32 = 6.;

pub(crate) fn tab_caption_font(t: &ThemeSnapshot) -> Font {
    Font { weight: FontWeight::NORMAL, ..ui_style::font(t) }
}

pub(crate) fn tab_icon_advance(visible: bool) -> f32 {
    if visible { super::ChromeRoles::TAB_ICON_SLOT + TAB_FACE_GAP } else { 0. }
}

pub(crate) fn tab_caption_width(title: f32, show_icon: bool) -> f32 {
    title + TAB_LEFT_INSET + TAB_RIGHT_INSET + TAB_FACE_GAP
        + tab_icon_advance(show_icon) + super::ChromeRoles::TAB_CLOSE_SLOT + 2.
}

// Paint/layout only. Event, focus, cursor and element identity belong to tab_body.
struct TabFaceEditor {
    pane: usize,
    field: AnyElement,
}

// The 16 DIP close button lives in the gutter. On a normal track it can
// appear without shifting the centered name or pushing its neighbor.
const PANE_GUTTER: f32 = 20.;
const PANE_MIN_TEXT: f32 = 26.;

pub(crate) fn pane_caption_width(text_width: f32) -> f32 {
    text_width.ceil().max(PANE_MIN_TEXT) + PANE_GUTTER * 2.
}

fn pane_caption_inset(track: f32) -> f32 {
    // Only collapse the gutters on a compressed strip, keeping two CJK
    // characters (or a character and ellipsis) whenever the track permits.
    ((track - PANE_MIN_TEXT) * 0.5).clamp(4., PANE_GUTTER)
}

const PANE_EDIT_INSET: f32 = 6.;
const PANE_EDIT_ACTIONS: f32 = 46.; // two 22 DIP buttons with a 2 DIP gap
pub(crate) const PANE_EDIT_RESERVE: f32 = PANE_EDIT_INSET * 2. + PANE_EDIT_ACTIONS;

// Size the whole tab once. Each segment then gets the same fraction of the
// final face, including its outside edges, regardless of script or focus.
pub(crate) fn pane_group_width(group: &[PaneTabCaption], pinned: bool) -> f32 {
    let widest = group.iter().map(|caption| caption.width).fold(0., f32::max);
    (widest + if pinned { 8. } else { 0. }) * group.len() as f32
}

pub(crate) fn fit_pane_captions(group: &mut [PaneTabCaption], available: f32, edit: Option<(usize, f32)>) {
    let count = group.len();
    if count == 0 { return; }
    let room = available.max(0.);
    let equal = room / count as f32;
    // A live rename may need more space for the input. Only then let the
    // siblings share the rest, and restore equal tracks on save or cancel.
    let editor = edit.filter(|(index, _)| *index < count && count > 1);
    let (field, sibling) = match editor {
        Some((_, wanted)) => {
            let field = wanted.min(room * 0.7).max(equal);
            (field, (room - field) / (count - 1) as f32)
        }
        None => (equal, equal),
    };
    for (index, caption) in group.iter_mut().enumerate() {
        caption.width = if editor.is_some_and(|(pane, _)| pane == index) { field } else { sibling };
    }
}

fn tab_face(
    label: impl Into<SharedString>, icon: Option<AnyElement>, close: AnyElement,
    active: bool, width: f32, t: &ThemeSnapshot,
    divider: Option<TabStripDivider>, show_separator: bool, group: &[PaneTabCaption],
    decorate: Option<SegmentDecorator<'_>>, mut edit: Option<TabFaceEditor>,
) -> Div {
    let m = super::metrics(t);
    let width = tab_face_width(width, active);
    let joined = active && divider.is_some();
    let grouped = !group.is_empty();
    let inset = if edit.is_some() { PANE_EDIT_INSET } else { 0. };
    let label: SharedString = label.into();
    let hover_surface=ui_style::surface(t,t.hover);
    let title = if group.is_empty() {
        div().min_w_0().flex_1().child(edit.take().map(|editor| editor.field).unwrap_or_else(||
            crate::ui_elided_label::label(label, TAB_TITLE_SIZE, crate::ui_elided_label::Elide::Tail).into_any_element()))
    } else {
        let emphasis = ui_style::color_math::readable(t.accent, t.panel, 4.5);
        let rule = ui_style::color_math::mix(t.border, t.muted, 1, 8);
        let rule_inset = if active { 0. } else { TAB_HOVER_INSET };
        div().min_w_0().flex_1().h_full().flex().items_center()
            .children(group.iter().enumerate().map(|(index, caption)| {
                let base = div().id(("pane-tab-segment", index as u64)).relative().min_w_0()
                    .w(px(caption.width)).h_full().flex().items_center()
                    .when(index > 0, |d| d.child(
                        div().absolute().left_0().top(px(rule_inset)).bottom(px(rule_inset))
                            .w(px(1.)).bg(rgb(rule))));
                if let Some(editor) = edit.take_if(|editor| editor.pane == index) {
                    return base.flex_shrink_0()
                        .px(px(4.)).child(editor.field);
                }
                let focused = active && caption.selected;
                let padding = pane_caption_inset(caption.width);
                let segment = base.px(px(padding))
                    .when(active, |d| d.text_color(rgb(if focused { emphasis } else { t.muted })))
                    .font_weight(if focused { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                    .child(div().flex_1().min_w_0()
                        .when(decorate.is_some() && padding < PANE_GUTTER, |label| {
                            label.group_hover("pane-segment", move |label| label.pr(px(PANE_GUTTER - padding)))
                        })
                        .child(crate::ui_elided_label::label(caption.text.clone(), TAB_TITLE_SIZE,
                            crate::ui_elided_label::Elide::Tail).align_center_ink()));
                match decorate {
                    Some(decorate) => decorate(index, segment),
                    None => segment,
                }
            }))
    };
    div()
        .relative()
        .w(px(width))
        .h(px(m.tab_height))
        .min_w(px(76.))
        .flex_shrink_0()
        .pl(px(if grouped { inset } else { TAB_LEFT_INSET }))
        .pr(px(if grouped { inset } else { TAB_RIGHT_INSET }))
        .flex()
        .items_center()
        .gap(px(if grouped { 0. } else { TAB_FACE_GAP }))
        .font(tab_caption_font(t))
        .when(active && !t.explorer, |d| d.font_weight(FontWeight::MEDIUM))
        .text_size(px(super::ChromeRoles::TAB))
        .text_color(rgb(if active || t.explorer { t.text } else { t.muted }))
        .rounded_t(px(m.card_radius))
        .when(!active, |d| d.rounded(px(m.card_radius.min(m.tab_height * 0.5))))
        .when(active && !joined, |d| d.border_t_1().border_l_1().border_r_1())
        .border_color(rgb(if active && !joined { active_tab_border(t) } else { t.border }))
        .when(active && t.explorer && !joined, |d| d.bg(ui_style::surface(t, t.raised)))
        // The strip paints hover once for the whole tab, including split tabs.
        .when(!active, |d| d.bg(transparent_black()))
        .when(!active && show_separator, |d| d.child(
            div().absolute().right(px(0.)).top(relative(0.31)).h(relative(0.38))
                .w(px(1.3)).rounded_full().bg(rgb(t.border))))
        .children(icon.filter(|_| !grouped))
        .child(title)
        .child(close)
        .when_some(divider, |d, divider| d.child(canvas(
            move |bounds, window, _| {
                let visible = bounds.intersect(&window.content_mask().bounds);
                record_tab_face(&divider, TabJoin { bounds, visible }, active, window.mouse_position(), hover_surface);
            }, |_, _, _, _| {},
        ).absolute().top(px(0.)).left(px(0.)).size_full()))
}

pub(crate) fn editing_tab_in_strip(id: impl Into<ElementId>, label: String, icon: Option<AnyElement>,
    actions: AnyElement, active: bool, width: f32, theme: &ThemeSnapshot, divider: TabStripDivider,
    show_separator: bool, group: &[PaneTabCaption], editing: usize, field: AnyElement) -> Stateful<Div> {
    tab_face(label, icon, actions, active, width, theme, Some(divider), show_separator,
        group, None, Some(TabFaceEditor { pane: editing, field })).id(id)
}

// Paint the joined outline below the tab contents, outside the tabs' horizontal
// scroll mask. The lower arcs meet the separator with horizontal tangents.
fn trace_tab_join(path: &mut PathBuilder, bounds: Bounds<Pixels>, top_radius: Pixels, foot_radius: Pixels) {
    let k = 0.552_284_8;
    let top_radius = top_radius.min(bounds.size.height * 0.5).min(bounds.size.width * 0.5).max(px(0.));
    let foot_radius = foot_radius.min(bounds.size.height * 0.5).max(px(0.));
    let (left, right, top, bottom) = (bounds.left(), bounds.right(), bounds.top(), bounds.bottom());
    path.move_to(point(left - foot_radius, bottom));
    path.cubic_bezier_to(point(left, bottom - foot_radius),
        point(left - foot_radius + foot_radius * k, bottom),
        point(left, bottom - foot_radius + foot_radius * k));
    path.line_to(point(left, top + top_radius));
    path.cubic_bezier_to(point(left + top_radius, top),
        point(left, top + top_radius - top_radius * k),
        point(left + top_radius - top_radius * k, top));
    path.line_to(point(right - top_radius, top));
    path.cubic_bezier_to(point(right, top + top_radius),
        point(right - top_radius + top_radius * k, top),
        point(right, top + top_radius - top_radius * k));
    path.line_to(point(right, bottom - foot_radius));
    path.cubic_bezier_to(point(right + foot_radius, bottom),
        point(right, bottom - foot_radius + foot_radius * k),
        point(right + foot_radius - foot_radius * k, bottom));
}

fn active_tab_border(theme: &ThemeSnapshot) -> u32 {
    ui_style::blend(theme.text, theme.border, 0.38)
}

fn tab_outer_shadow(bounds: Bounds<Pixels>, top_radius: Pixels, foot_radius: Pixels, spread: Pixels) -> Option<Path<Pixels>> {
    // The hole follows the tab itself, so the shadow never tints its interior.
    let mut path = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions::default().with_fill_rule(FillRule::EvenOdd)));
    let outside = Bounds::new(bounds.origin - point(spread, spread),
        size(bounds.size.width + spread * 2., bounds.size.height + spread));
    trace_tab_join(&mut path, outside, top_radius + spread, foot_radius - spread);
    path.close();
    trace_tab_join(&mut path, bounds, top_radius, foot_radius);
    path.close();
    path.build().ok()
}

/// The close glyph/geometry is shared; only the live host adds identity and input.
pub fn tab_close_face(t: &ThemeSnapshot) -> Div {
    div().size(px(super::ChromeRoles::TAB_CLOSE_SLOT)).flex_shrink_0().rounded(px(super::metrics(t).control_radius))
        .flex().items_center().justify_center()
        .child(ui_style::glyph(Glyph::Close, 10., t.muted))
}

/// A floating version of the strip's hover face.
/// GPUI already positions this root at mouse - source pick offset. Do not pad,
/// recenter or DPI-scale it; doing so would move the held point on the tab.
pub fn tab_drag_preview(label: impl Into<SharedString>, icon: Option<AnyElement>,
    active: bool, width: f32, t: &ThemeSnapshot, _show_separator: bool) -> Div {
    let m = super::metrics(t);
    let width = tab_face_width(width, active);
    div().relative().w(px(width)).h(px(m.tab_height)).font(ui_style::font(t))
        .child(div().absolute().top(px(TAB_HOVER_INSET)).bottom(px(TAB_HOVER_INSET))
            .left(px(TAB_HOVER_INSET)).right(px(TAB_HOVER_INSET))
            .rounded(px(m.control_radius)).bg(ui_style::surface(t, t.hover)))
        .child(tab_face(label, icon, tab_close_face(t).into_any_element(), true, width,
            t, None, false, &[], None, None).border_0().bg(transparent_black()))
}

fn paint_tab_shape(tab: RaisedTab, top_radius: Pixels, border: u32, separator: u32,
    active: bool, window: &mut Window) {
    // The page pivots at the separator. Move only its painted upper edge.
    let drop = px(4.5 * (1. - tab.lift));
    let bounds = Bounds::new(tab.join.bounds.origin + point(px(0.), drop),
        size(tab.join.bounds.size.width, tab.join.bounds.size.height - drop));
    let opacity = if active { 0.48 + 0.52 * tab.lift } else { 0.80 * tab.lift };
    let foot_radius = top_radius.min(px(tab_strip_layout::ACTIVE_TAB_FOOT)).max(px(0.));
    for (spread, alpha) in [(2.8, 0.055), (1.3, 0.10)] {
        if let Some(path) = tab_outer_shadow(bounds, top_radius, foot_radius, px(spread)) {
            window.paint_path(path, linear_gradient(180.,
                linear_color_stop(hsla(0., 0., 0., alpha * tab.lift), 0.),
                linear_color_stop(hsla(0., 0., 0., 0.), 1.)));
        }
    }
    // One device pixel, with tangent endpoints meeting the straight separator.
    // Adding half the stroke to the foot compensates the inset of the outline.
    let hair = px(1. / window.scale_factor().max(1.));
    let half = hair * 0.5;
    let outline = Bounds::new(bounds.origin + point(half, half),
        size(bounds.size.width - hair, bounds.size.height - hair));
    let mut stroke = PathBuilder::stroke(hair);
    trace_tab_join(&mut stroke, outline, (top_radius - half).max(px(0.)), foot_radius + half);
    if let Ok(path) = stroke.build() {
        window.paint_path(path, linear_gradient(180.,
            linear_color_stop(Hsla::from(rgb(border)).opacity(opacity), 0.),
            linear_color_stop(Hsla::from(rgb(separator)).opacity(if active { 1. } else { opacity }), 1.)));
    }
}

fn paint_tab_in_strip(bounds: Bounds<Pixels>, tab: RaisedTab, top_radius: Pixels,
    border: u32, active_border: u32, active: bool, window: &mut Window) -> Option<(Pixels, Pixels)> {
    let join = tab.join;
    let foot_radius = top_radius.min(px(tab_strip_layout::ACTIVE_TAB_FOOT)).max(px(0.));
    let (left,right)=tab_join_geometry::span((f32::from(bounds.left()),f32::from(bounds.right())),
        (f32::from(join.bounds.left()),f32::from(join.bounds.right())),
        (f32::from(join.visible.left()),f32::from(join.visible.right())),f32::from(foot_radius))?;
    let (left,right)=(px(left),px(right));
    let mask = ContentMask { bounds: Bounds::new(point(left, bounds.top()), size(right - left, bounds.size.height)) };
    window.with_content_mask(Some(mask), |window| {
        paint_tab_shape(tab, top_radius, active_border, border, active, window);
    });
    Some((left, right))
}

fn paint_tab_join(bounds: Bounds<Pixels>, selected: Option<RaisedTab>, top_radius: Pixels,
    border: u32, active_border: u32, window: &mut Window) {
    let hair = px(1. / window.scale_factor().max(1.));
    let Some((join, (left, right))) = selected.and_then(|tab|
        paint_tab_in_strip(bounds, tab, top_radius, border, active_border, true, window)
            .map(|span| (tab.join, span))) else {
        // A clipped/removed active tab leaves an ordinary continuous separator.
        window.paint_quad(fill(Bounds::new(point(bounds.left(), bounds.bottom() - hair),
            size(bounds.size.width, hair)), rgb(border)));
        return;
    };
    if left > bounds.left() {
        window.paint_quad(fill(Bounds::new(point(bounds.left(), bounds.bottom() - hair),
            size(left - bounds.left() + if join.visible.left() <= join.bounds.left() { hair * 0.5 } else { px(0.) }, hair)), rgb(border)));
    }
    if right < bounds.right() {
        let start = right - if join.visible.right() >= join.bounds.right() { hair * 0.5 } else { px(0.) };
        window.paint_quad(fill(Bounds::new(point(start, bounds.bottom() - hair),
            size(bounds.right() - start, hair)), rgb(border)));
    }
}

pub fn tab_strip(leading: AnyElement, tabs: Vec<AnyElement>, new_tab: AnyElement, controls: AnyElement,
    t: &ThemeSnapshot) -> Stateful<Div> {
    tab_strip_body(leading, tabs, new_tab, controls, t, None, None, None)
}
pub fn tab_strip_in(leading: AnyElement, tabs: Vec<AnyElement>, new_tab: AnyElement, controls: AnyElement,
    t: &ThemeSnapshot, divider: TabStripDivider) -> Stateful<Div> {
    tab_strip_body(leading, tabs, new_tab, controls, t, Some(divider), None, None)
}
pub fn adaptive_tab_strip_in(leading: AnyElement, tabs: Vec<AnyElement>, new_tab: AnyElement,
    controls: AnyElement, t: &ThemeSnapshot, divider: TabStripDivider,
    caption_reserve: AnyElement, scroll: &ScrollHandle) -> Stateful<Div> {
    tab_strip_body(leading, tabs, new_tab, controls, t, Some(divider), Some(caption_reserve), Some(scroll))
}
fn tab_strip_body(
    leading: AnyElement,
    tabs: Vec<AnyElement>,
    new_tab: AnyElement,
    controls: AnyElement,
    t: &ThemeSnapshot,
    divider: Option<TabStripDivider>,
    caption_reserve: Option<AnyElement>,
    scroll: Option<&ScrollHandle>,
) -> Stateful<Div> {
    let m = super::metrics(t);
    let border = t.border;
    let active_border = active_tab_border(t);
    let top_radius = px(m.card_radius);
    let hover_radius = px(m.control_radius);
    let explorer_fill = t.explorer.then(|| ui_style::surface(t, t.raised));
    div()
        .id("approved-titlebar").relative().w_full().min_w_0()
        .h(px(m.title_height))
        .flex_shrink_0()
        .flex()
        .items_end()
        .when(t.explorer, |d| d.bg(ui_style::underlay_surface(t, ui_style::explorer::caption(t))))
        .when(divider.is_none(), |d| d.border_b_1().border_color(rgb(t.border)))
        .when_some(divider, |d, divider| {let prepaint_divider=divider.clone();d.child(canvas(
            move |bounds, _, _| {reset_tab_paint(&prepaint_divider);bounds},
            move |bounds, _, window, _| {
                let paint = divider.paint.borrow();
                if let Some((hover, surface)) = paint.hover
                    && let Some((fill_bounds, clip)) = tab_hover_geometry(hover.bounds, hover.visible.intersect(&bounds)) {
                    let radius = hover_radius.min(fill_bounds.size.height * 0.5).min(fill_bounds.size.width * 0.5);
                    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                        window.paint_quad(fill(fill_bounds, surface).corner_radii(radius));
                    });
                }
                if let Some(fill) = explorer_fill {
                    if let Some(tab) = paint.active {
                        let bounds = tab.join.bounds;
                        let foot = px(tab_strip_layout::ACTIVE_TAB_FOOT).min(top_radius);
                        let visible = tab.join.visible;
                        let left = if visible.left() <= bounds.left() { visible.left() - foot } else { visible.left() };
                        let right = if visible.right() >= bounds.right() { visible.right() + foot } else { visible.right() };
                        let clip = Bounds::new(point(left, visible.top()), size(right - left, visible.size.height));
                        let mut face = PathBuilder::fill();
                        trace_tab_join(&mut face, bounds, top_radius, foot);
                        face.close();
                        if let Ok(path) = face.build() {
                            window.with_content_mask(Some(ContentMask { bounds: clip }), |w| w.paint_path(path, fill));
                        }
                    }
                    return;
                }
                for &tab in &paint.lowering {
                    let _ = paint_tab_in_strip(bounds, tab, top_radius, border, active_border, false, window);
                }
                paint_tab_join(bounds, paint.active, top_radius, border, active_border, window);
            },
        ).absolute().top(px(0.)).left(px(0.)).size_full())})
        .child(
            div()
                .w(px(40.5))
                .h_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .child(leading),
        )
        .child(
            div()
                .id("approved-tabs-scroll")
                .when_some(scroll, |d, handle| d.track_scroll(handle))
                .min_w_0()
                // Intrinsic tab width when space allows: + follows the last tab.
                // Shrink/scroll still applies when the adaptive minimum is reached.
                .flex_initial()
                .overflow_x_scroll()
                .flex()
                .items_end()
                .gap(px(0.))
                .when(scroll.is_some(), |d| d.child(div().w(px(tab_strip_layout::ACTIVE_TAB_FOOT)).flex_none()))
                .children(tabs)
                .when(scroll.is_some(), |d| d.child(div().w(px(tab_strip_layout::ACTIVE_TAB_FOOT)).flex_none())),
        )
        // Keep + reachable even when the tab viewport scrolls.
        .child(div().w(px(m.control_height + m.gap)).flex_shrink_0()
            .h(px(m.tab_height)).flex().items_center().px(px(m.gap * 0.5)).child(new_tab))
        .when_some(caption_reserve, |d, reserve| d.child(
            div().min_w(px(tab_strip_layout::CAPTION_DRAG_WIDTH)).h_full().flex_1().child(reserve)))
        .child(div().h_full().flex_shrink_0().child(controls))
}

// Four navigation buttons keep a compact gap independent of the sidebar width.
pub fn navigation_content_left(_sidebar_width: f32, t: &ThemeSnapshot) -> f32 {
    let m = super::metrics(t);
    let button_width = m.control_height.max(super::ChromeRoles::TOOLBAR_ICON_SLOT + m.gap * 1.5);
    button_width * 4. + m.gap * 0.5 * 3. + m.gap * 2.
}

pub fn navigation(
    controls: Vec<AnyElement>,
    path: AnyElement,
    scope: AnyElement,
    query: AnyElement,
    submit: Option<AnyElement>,
    width: f32,
    t: &ThemeSnapshot,
) -> Div {
    navigation_with_sidebar(controls, path, scope, query, submit, width,
        super::sidebar_width(width, Density::for_width(width)), t)
}

pub fn navigation_with_sidebar(
    controls: Vec<AnyElement>, path: AnyElement, scope: AnyElement,
    query: AnyElement, submit: Option<AnyElement>, width: f32,
    sidebar_width: f32, t: &ThemeSnapshot,
) -> Div {
    let m = super::metrics(t);
    let search =
            div()
                  .w(px((width * 0.27).clamp(224., 360.)))
                  .min_w(px(224.))
                  .flex_shrink_0()
                .h(px(m.input_height))
                .flex()
                .items_center()
                .gap(px(m.gap * 0.5))
                 .pr(px(m.gap * 0.5))
                .border_1()
                .border_color(if t.explorer { transparent_black() } else { rgb(t.border).into() })
                .rounded(px(m.address_radius))
                .bg(ui_style::surface(t, ui_style::explorer::field(t)))
                  .child(div().flex_shrink_0().child(scope))
                .child(
                    div()
                        .w(px(1.))
                          .flex_shrink_0()
                        .h(px(m.input_height * 0.5))
                        .bg(rgb(t.border)),
                )
                // Keep the scope gutters, but let Clear and Search share a
                // boundary. Their full button hit regions stay independent.
                .child(div().flex_1().min_w_0().flex().items_center()
                    .child(div().flex_1().min_w_0().h(px(m.input_height - 2.)).child(query))
                    .children(submit.map(|button| div().flex_shrink_0().child(button))))
                  .into_any_element();
    navigation_row(controls, path, Some(search), sidebar_width, t)
}

/// Local advanced editing keeps the current location without a second query editor.
pub fn location_navigation_with_sidebar(
    controls: Vec<AnyElement>, path: AnyElement, sidebar_width: f32, t: &ThemeSnapshot,
) -> Div {
    navigation_row(controls, path, None, sidebar_width, t)
}

fn navigation_row(
    controls: Vec<AnyElement>, path: AnyElement, search: Option<AnyElement>,
    sidebar_width: f32, t: &ThemeSnapshot,
) -> Div {
    let m = super::metrics(t);
    let controls_width = navigation_content_left(sidebar_width, t) - m.gap * 2.;
    let has_controls = !controls.is_empty();
    div()
        .h(px(super::navigation_height(t)))
        .flex_shrink_0()
        .when(t.explorer, |row| row.bg(ui_style::surface(t, t.raised))
            .border_b_1().border_color(rgb(ui_style::explorer::divider(t))))
        .flex()
        .items_center()
        .text_size(px(super::ChromeRoles::NAVIGATION))
        .gap(px(m.gap))
        .pl(px(m.gap))
        .pr(px(m.gap * 1.25))
        .when(has_controls, |row| row.child(
            div()
                .flex()
                .flex_shrink_0()
                .min_w(px(controls_width))
                .gap(px(m.gap * 0.5))
                .children(controls),
        ))
        .child(navigation_path_slot().child(path))
        .children(search)
}

pub fn bookmark(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: &ThemeSnapshot,
) -> Stateful<Div> {
    bookmark_with_icon(id,label,icon_slot(Icon::File { name:"",directory:true },t).into_any_element(),t)
}
pub fn bookmark_with_icon(id:impl Into<ElementId>,label:impl Into<SharedString>,icon:AnyElement,t:&ThemeSnapshot)->Stateful<Div> {
    let m = super::metrics(t);
    div()
        .id(id)
        .h(px(m.control_height))
        .flex_shrink_0()
        .font(ui_style::font(t)).text_size(px(super::ChromeRoles::LABEL))
        .px(px(bookmark_padding(&m)))
        .rounded(px(m.control_radius))
        .flex()
        .items_center()
        .gap(px(4.))
        .border_1()
        .border_color(transparent_black())
        .focus(|d| d.border_color(rgb(t.accent)).bg(ui_style::role_surface(t, ui_style::SurfaceRole::FileSelected)))
        .cursor_pointer()
        .hover(|d| {
            d.bg(ui_style::role_surface(
                t,
                ui_style::SurfaceRole::ControlHover,
            ))
        })
        .child(div().flex_none().child(icon))
        .child(div().flex_1().min_w_0().overflow_hidden().child(crate::ui_elided_label::label(
            bookmark_label(&label.into()), super::ChromeRoles::LABEL, crate::ui_elided_label::Elide::Tail)))
}

fn bookmark_padding(m: &ui_style::Metrics) -> f32 { (m.gap / 2.).max(3.) }

fn bookmark_label(label: &str) -> String {
    label.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

pub(crate) fn bookmark_chip_width(label: &str, theme: &ThemeSnapshot, window: &Window) -> f32 {
    let text = bookmark_label(label);
    let ink = TextRun { len: text.len(), font: ui_style::font(theme), color: rgb(theme.text).into(),
        background_color: None, underline: None, strikethrough: None };
    let advance = window.text_system().shape_line(text.into(), px(super::ChromeRoles::LABEL), &[ink], None).width;
    (f32::from(advance).ceil() + (super::ChromeRoles::SIDEBAR_ICON + 3.)
        + 2. * bookmark_padding(&super::metrics(theme)) + 6.).clamp(42., 220.)
}

pub(crate) fn fit_bookmark_chip(available: f32, desired: f32) -> Option<f32> {
    (available >= 42.).then_some(available.min(desired))
}

#[cfg(test)]
mod bookmark_width_tests {
    #[test]
    fn a_final_bookmark_can_use_the_remaining_space() {
        assert_eq!(super::fit_bookmark_chip(114., 170.), Some(114.));
        assert_eq!(super::fit_bookmark_chip(114., 65.), Some(65.));
        assert_eq!(super::fit_bookmark_chip(39., 90.), None);
    }
}
pub fn bookmarks(items: Vec<AnyElement>, overflow: AnyElement, t: &ThemeSnapshot) -> Div {
    let m = super::metrics(t);
    div().h(px(super::bookmarks_height(t))).flex_shrink_0()
        .when(t.explorer, |bar| bar.bg(ui_style::surface(t, ui_style::blend(t.raised, t.panel, 0.66)))
            .border_b_1().border_color(rgb(ui_style::explorer::divider(t))))
        .flex().items_center().px(px(m.gap))
        .child(div().w_full().min_w_0().h(px(m.control_height)).flex().items_center()
            .child(div().id("approved-bookmarks-scroll").flex_1().min_w_0()
                .overflow_hidden().flex().gap(px(super::ChromeRoles::BOOKMARK_GAP)).children(items))
            .child(div().flex_none().child(overflow)))
}

/// The host supplies visible controls in approved order. Right-side labels and
/// visibility are host preferences; compact layout never mutates those values.
pub fn toolbar(left: Vec<AnyElement>, right: Vec<AnyElement>, t: &ThemeSnapshot) -> Div {
    toolbar_with_overflow(left,right,None,t)
}
/// More owns a nonshrinking slot outside both primary scrolling groups.
pub fn toolbar_with_overflow(left: Vec<AnyElement>, right: Vec<AnyElement>, more: Option<AnyElement>, t: &ThemeSnapshot) -> Div {
    let m=super::metrics(t);
    let has_left=!left.is_empty();let has_right=!right.is_empty();
    div()
        .h(px(m.toolbar_height))
        .when(t.explorer, |bar| bar.relative().bg(ui_style::surface(t, t.panel))
            .child(div().absolute().left_0().right_0().bottom(px(1.)).h(px(1.))
                .bg(rgb(ui_style::explorer::divider(t)))))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(m.gap))
        .px(px(m.gap))
        .when(has_left,|row|row.child(
            div().id("approved-toolbar-left").flex_1().min_w_0()
                .overflow_x_scroll().flex().items_center()
                .gap(px(super::ChromeRoles::TOOL_GAP)).children(left)))
        .when(has_right,|row|row.child(
            div().id("approved-toolbar-right").max_w(relative(0.56)).min_w_0().flex_shrink_0()
                .overflow_x_scroll().flex().items_center()
                .gap(px(super::ChromeRoles::TOOL_GAP)).children(right)))
        .when_some(more,|row,more|row.child(
            div().id("approved-toolbar-more").flex_none().flex().items_center()
                .when(t.explorer, |slot| slot.border_l_1().border_color(rgb(ui_style::explorer::divider(t))))
                .child(more)))
}

pub fn sidebar(groups: Vec<AnyElement>, density: Density, t: &ThemeSnapshot) -> Stateful<Div> {
    sidebar_layout(groups,density,t,None)
}

pub fn sidebar_with_tools(mut groups: Vec<AnyElement>, density: Density, t: &ThemeSnapshot) -> Stateful<Div> {
    let tools=groups.pop();
    sidebar_layout(groups,density,t,tools)
}

fn sidebar_layout(groups: Vec<AnyElement>, density: Density, t: &ThemeSnapshot, tools:Option<AnyElement>) -> Stateful<Div> {
    crate::sidebar::presentation::layout(groups,density,t,tools)
}

pub fn sidebar_group(
    header: AnyElement,
    items: Vec<AnyElement>,
    first: bool,
    t: &ThemeSnapshot,
) -> Div {
    crate::sidebar::presentation::group(header,items,first,t)
}

pub fn group_heading(
    label: impl Into<SharedString>, icon: Icon, trailing: Option<AnyElement>,
    density: Density, t: &ThemeSnapshot,
) -> Div {
    crate::sidebar::presentation::heading(label,icon,trailing,density,t)
}

/// Keep group titles and item rhythm shared across pinned, drives, tags, cloud and tools.
/// Reference main07 uses a compact non-interactive drive heading and footer rows.
pub fn compact_group_heading(label: impl Into<SharedString>, icon: Icon,
    density: Density, t: &ThemeSnapshot) -> Div {
    let height = super::metrics(t).control_height;
    group_heading(label, icon, None, density, t).h(px(height)).line_height(px(height))
}
pub fn sidebar_tool_height(t: &ThemeSnapshot) -> f32 { crate::sidebar::presentation::metrics(t).row }
pub fn sidebar_tool_icon_size(t: &ThemeSnapshot) -> f32 { crate::sidebar::presentation::metrics(t).icon }

pub fn sidebar_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: AnyElement,
    selected: bool,
    density: Density,
    t: &ThemeSnapshot,
) -> Stateful<Div> {
    crate::sidebar::presentation::item(id,label,icon,selected,density,t)
}

pub fn drive(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    capacity_label: impl Into<SharedString>,
    used: u64,
    total: u64,
    density: Density,
    t: &ThemeSnapshot,
) -> Stateful<Div> {
    drive_with_letter(id, label, capacity_label, used, total, density, t, None)
}

/// The host supplies identity from the filesystem root before capturing navigation.
pub fn drive_with_letter(
    id: impl Into<ElementId>, label: impl Into<SharedString>, capacity_label: impl Into<SharedString>,
    used: u64, total: u64, density: Density, t: &ThemeSnapshot, letter: Option<char>,
) -> Stateful<Div> {
    crate::sidebar::presentation::drive(id,label,capacity_label,used,total,density,t,letter,false,false,true)
}

/// Home shares the approved drive icon, capacity bar, theme and interaction style.
/// Capacity labels keep their meaning at narrow widths and grow naturally.
pub fn drive_card(
    id: impl Into<ElementId>, label: impl Into<SharedString>, capacity_label: impl Into<SharedString>,
    used: u64, total: u64, t: &ThemeSnapshot,
) -> Stateful<Div> {
    drive_with_letter(id, label, capacity_label, used, total, Density::Full, t, None)
}

pub fn status_height(t: &ThemeSnapshot) -> f32 {
    (super::metrics(t).gap * 3.5).max(25.).max((t.details_font_size * 1.5).ceil() + 8.)
}

pub fn status(count: impl Into<SharedString>, recent: AnyElement, t: &ThemeSnapshot) -> Div {
    status_with_content(div().min_w_0().truncate().child(count.into()).into_any_element(), recent, t)
}
pub fn status_with_content(count: AnyElement, recent: AnyElement, t: &ThemeSnapshot) -> Div {
    div()
        .h(px(status_height(t)))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(t.gap))
        .px(px(t.gap * 2.))
        .border_t_1()
        .border_color(rgb(ui_style::explorer::divider(t)))
        .text_size(px(t.details_font_size))
        .child(div().flex_1().min_w_0().child(count))
        .child(recent)
}

pub fn sidebar_groups(home: AnyElement, pins: AnyElement, drives: AnyElement, tools: AnyElement) -> Vec<AnyElement> { vec![home, pins, drives, tools] }

/// The active tab joins its page's semantic surface without changing other tabs or theme state.
pub fn tab_on_surface(id: impl Into<ElementId>, label: impl Into<SharedString>, icon: AnyElement, close: AnyElement,
    active: bool, width: f32, theme: &ThemeSnapshot, surface: u32) -> Stateful<Div> {
    let mut presentation = theme.clone(); presentation.panel = surface;
    tab(id, label, icon, close, active, width, &presentation)
}

pub fn tab_on_surface_in_strip(id: impl Into<ElementId>, label: impl Into<SharedString>, icon: AnyElement, close: AnyElement,
    active: bool, width: f32, theme: &ThemeSnapshot, surface: u32, divider: TabStripDivider,
    show_separator: bool, group: &[PaneTabCaption]) -> Stateful<Div> {
    tab_on_surface_with_segments(id, label, Some(icon), close, active, width, theme, surface, divider, show_separator, group, None)
}

pub fn tab_on_surface_with_segments(id: impl Into<ElementId>, label: impl Into<SharedString>, icon: Option<AnyElement>, close: AnyElement,
    active: bool, width: f32, theme: &ThemeSnapshot, surface: u32, divider: TabStripDivider,
    show_separator: bool, group: &[PaneTabCaption], decorate: Option<SegmentDecorator<'_>>) -> Stateful<Div> {
    let mut presentation = theme.clone(); presentation.panel = surface;
    tab_body(id, label, icon, close, active, width, &presentation, Some(divider), show_separator, group, decorate)
}

pub use tab_strip_layout::tab_reveal_is_current;

/// The navigation row assigns this slot its remaining width. Use flex layout
/// for its percentage-width path child: the default Block slot was observed
/// with a zero-width child in Host. Flex-column establishes a cross-axis width
/// contract; the upstream percentage-layout mechanism is not yet proven.
/// No fixed minimum may steal search/control space.
fn navigation_path_slot() -> Div {
    div().flex_1().min_w_0().flex().flex_col()
}

#[cfg(test)]
mod address_slot_tests {
    use ::core::prelude::v1::test;
    use super::*;
    #[test]
    fn navigation_path_slot_is_a_growing_flex_column() {
        let mut slot = navigation_path_slot();
        let style = slot.style();
        assert_eq!(style.display, Some(Display::Flex));
        assert_eq!(style.flex_direction, Some(FlexDirection::Column));
        assert_eq!(style.flex_grow, Some(1.));
        assert_eq!(style.flex_shrink, Some(1.));
    }
}
