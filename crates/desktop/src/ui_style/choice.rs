//! One measured selection background per stable group. Child controls keep all events/semantics.
use super::{choice_motion::Motion, choice_tint, choice_shadow, Metrics, MotionRole, motion_duration};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc, time::Instant};
type Measurements = Rc<RefCell<BTreeMap<u64, [f32; 4]>>>;

/// Use stable item keys, a transparent group body, and `choice_group_card` for members.
/// Keep groups small and local: do not animate between unrelated pages or virtualized rows.
#[derive(Clone)]
pub struct ChoiceGroup {
    id: ElementId,
    selected: Option<u64>,
    theme: ThemeSnapshot,
    measurements: Measurements,
    navigation: bool,
    menu_radius: Option<f32>,
    card_surfaces: bool,
    panel_surface: bool,
    underline: bool,
    segment_radii: Option<(f32, f32)>,
    transparent_segment: bool,
    segmented_track: bool,
}
impl ChoiceGroup {
    pub fn new(id: impl Into<ElementId>, selected: Option<u64>, theme: &ThemeSnapshot) -> Self {
        Self { id: id.into(), selected, theme: theme.clone(), measurements: Default::default(), navigation: false, menu_radius: None, card_surfaces: false, panel_surface: false, underline: false, segment_radii: None, transparent_segment:false, segmented_track: false }
    }
    pub fn navigation_surface(mut self) -> Self { self.navigation = true; self }
    /// Modern macOS/Fluent segmented control track with elevated sliding thumb.
    pub fn segmented_track(mut self) -> Self {
        self.segmented_track = true;
        self.segment_radii = Some((6.5, 9.5));
        self
    }
    /// Inset preview segments keep their approved neutral surface and one moving fill.
    pub fn segment_surface(mut self, radius: f32, outer_radius: f32) -> Self {
        self.segment_radii = Some((radius.max(0.), outer_radius.max(0.))); self
    }
    /// Preview chrome has one quiet selected fill; inactive members and track
    /// remain transparent, with no individual card outlines or base capsule.
    pub fn transparent_segments(mut self,radius:f32)->Self {
        self.segment_radii=Some((radius.max(0.),radius.max(0.)));
        self.transparent_segment=true;self
    }
    /// Header tabs reuse the same selection motion with a single bottom rule.
    pub fn underline_surface(mut self) -> Self { self.underline = true; self }
    /// Reuse the same motion with the approved flat menu token/radius. No extra shadow.
    pub fn menu_surface(mut self, radius: f32) -> Self { self.menu_radius = Some(radius.max(0.)); self }
    /// Flat table panel below the same shared selection motion. No extra shadow.
    pub fn panel_surface(mut self, radius: f32) -> Self { self.menu_radius = Some(radius.max(0.)); self.panel_surface = true; self }
    /// Keep neutral search cards below, rather than on top of, their shared selection.
    pub fn card_surfaces(mut self) -> Self { self.card_surfaces = true; self }
    /// Select after building a finite group whose option keys come from the caller.
    pub fn set_selected(&mut self, selected: Option<u64>) { self.selected = selected; }
    pub fn item(&self, key: u64, body: impl IntoElement) -> AnyElement {
        ChoiceMember { key, body: body.into_any_element(), measurements: self.measurements.clone() }.into_any_element()
    }
    pub fn finish(&self, body: impl IntoElement) -> AnyElement {
        ChoiceBackground { group: self.clone(), body: body.into_any_element() }.into_any_element()
    }
}
struct ChoiceMember { key: u64, body: AnyElement, measurements: Measurements }
impl IntoElement for ChoiceMember { type Element=Self; fn into_element(self)->Self { self } }
impl Element for ChoiceMember {
    type RequestLayoutState=(); type PrepaintState=();
    fn id(&self)->Option<ElementId> { None }
    fn source_location(&self)->Option<&'static core::panic::Location<'static>> { None }
    fn request_layout(&mut self,_:Option<&GlobalElementId>,_:Option<&InspectorElementId>,w:&mut Window,cx:&mut App)->(LayoutId,()) {
        (self.body.request_layout(w,cx),())
    }
    fn prepaint(&mut self,_:Option<&GlobalElementId>,_:Option<&InspectorElementId>,b:Bounds<Pixels>,_:&mut (),w:&mut Window,cx:&mut App) {
        self.body.prepaint(w,cx);
        self.measurements.borrow_mut().insert(self.key,[b.origin.x.into(),b.origin.y.into(),b.size.width.into(),b.size.height.into()]);
    }
    fn paint(&mut self,_:Option<&GlobalElementId>,_:Option<&InspectorElementId>,_:Bounds<Pixels>,_:&mut (),_:&mut (),w:&mut Window,cx:&mut App) { self.body.paint(w,cx); }
}
struct ChoiceBackground { group: ChoiceGroup, body: AnyElement }
impl IntoElement for ChoiceBackground { type Element=Self; fn into_element(self)->Self { self } }
impl Element for ChoiceBackground {
    type RequestLayoutState=(); type PrepaintState=Option<Bounds<Pixels>>;
    fn id(&self)->Option<ElementId> { Some(self.group.id.clone()) }
    fn source_location(&self)->Option<&'static core::panic::Location<'static>> { None }
    fn request_layout(&mut self,_:Option<&GlobalElementId>,_:Option<&InspectorElementId>,w:&mut Window,cx:&mut App)->(LayoutId,()) {
        (self.body.request_layout(w,cx),())
    }
    fn prepaint(&mut self,id:Option<&GlobalElementId>,_:Option<&InspectorElementId>,_:Bounds<Pixels>,_:&mut (),w:&mut Window,cx:&mut App)->Self::PrepaintState {
        self.group.measurements.borrow_mut().clear();
        self.body.prepaint(w,cx);
        w.with_element_state(id.expect("choice group has an id"),|state:Option<Motion>,w| {
            let mut state=state.unwrap_or_default();
            let frame=state.update(self.group.selected,&self.group.measurements.borrow(),motion_duration(&self.group.theme,if self.group.segment_radii.is_some() { MotionRole::Segment } else { MotionRole::Selection }),Instant::now());
            let bounds=frame.map(|(r,moving)| {
                if moving { w.request_animation_frame(); }
                Bounds { origin:point(px(r[0]),px(r[1])),size:size(px(r[2]),px(r[3])) }
            });
            (bounds,state)
        })
    }
    fn paint(&mut self,_:Option<&GlobalElementId>,_:Option<&InspectorElementId>,bounds:Bounds<Pixels>,_:&mut (),selection:&mut Self::PrepaintState,w:&mut Window,cx:&mut App) {
        if let Some((_, radius)) = self.group.segment_radii.filter(|_|!self.group.transparent_segment) {
            let t = &self.group.theme;
            if self.group.segmented_track {
                let track = super::blend(t.canvas, t.border, 0.22);
                let track_border = super::blend(t.border, t.panel, 0.56);
                w.paint_quad(
                    fill(bounds, super::surface(t, track))
                        .corner_radii(px(radius))
                        .border_widths(px(1.))
                        .border_color(rgb(track_border)),
                );
            } else {
                w.paint_quad(fill(bounds,rgb(t.canvas)).corner_radii(px(radius)));
            }
        }
        if self.group.panel_surface {
            w.paint_quad(fill(bounds,super::surface(&self.group.theme,self.group.theme.panel)));
        }
        if self.group.card_surfaces {
            let t=&self.group.theme;let radius=px(super::control_corner_radius(t));
            let mask_bounds = Bounds::new(
                point(bounds.left() - px(2.), bounds.top() - px(2.)),
                size(bounds.size.width + px(4.), bounds.size.height + px(4.)),
            );
            w.with_content_mask(Some(ContentMask {bounds: mask_bounds}),|w| {
                for r in self.group.measurements.borrow().values() {
                    let rect=Bounds::new(point(px(r[0]),px(r[1])),size(px(r[2]),px(r[3])));
                    w.paint_quad(fill(rect,super::surface(t,t.raised)).corner_radii(radius).border_widths(px(1.)).border_color(rgb(super::blend(t.border, t.panel, 0.7))));
                }
            });
        }
        if let Some(b)=*selection {
            let t=&self.group.theme; let radius=px(self.group.menu_radius.unwrap_or_else(||if self.group.navigation {Metrics::new(t).row_radius} else {super::control_corner_radius(t)}));
            // Inflate clip mask by 2px for non-scrolling groups so borders and shadows
            // are never shaved off on the left/bottom edges at fractional DPI scales.
            let mask_bounds = if self.group.underline {
                bounds
            } else {
                Bounds::new(
                    point(bounds.left() - px(2.), bounds.top() - px(2.)),
                    size(bounds.size.width + px(4.), bounds.size.height + px(4.)),
                )
            };
            w.with_content_mask(Some(ContentMask { bounds: mask_bounds }),|w| {
                if let Some((radius, _)) = self.group.segment_radii {
                    if self.group.segmented_track {
                        let dark = !super::color_math::light_surface(t.panel);
                        let thumb_fill = super::blend(t.accent, t.panel, if dark { 0.22 } else { 0.08 });
                        let thumb_border = super::blend(t.accent, t.border, if dark { 0.55 } else { 0.42 });
                        w.paint_shadows(b, px(radius).into(), &[choice_shadow(t)]);
                        w.paint_quad(
                            fill(b, super::surface(t, thumb_fill))
                                .corner_radii(px(radius))
                                .border_widths(px(1.))
                                .border_color(rgb(thumb_border)),
                        );
                    } else {
                        // Selection fill and its stroke share this one animated rectangle.
                        w.paint_quad(fill(b,super::surface(t,t.selected)).corner_radii(px(radius))
                            .border_widths(px(if self.group.transparent_segment {0.}else{1.})).border_color(rgb(t.accent)));
                    }
                } else if self.group.underline {
                    let line=Bounds::new(point(b.left(),b.bottom()-px(2.)),size(b.size.width,px(2.)));
                    w.paint_quad(fill(line,super::surface(t,t.accent)));
                } else if self.group.menu_radius.is_some() {
                    w.paint_quad(fill(b,super::role_surface(t,super::SurfaceRole::FileSelected)).corner_radii(radius));
                } else {
                    if self.group.card_surfaces && !self.group.navigation { w.paint_shadows(b,radius.into(),&[choice_shadow(t)]); }
                    w.paint_quad(fill(b,choice_tint(t,true)).corner_radii(radius).border_widths(px(if self.group.navigation||self.group.card_surfaces {0.} else {1.}))
                        .border_color(rgb(super::choice_outline(t, true))));
                    if self.group.navigation {
                        let bar_h = (b.size.height * 0.46).clamp(px(10.), px(20.));
                        let bar_y = b.top() + (b.size.height - bar_h) * 0.5;
                        let bar = Bounds::new(point(b.left() + px(1.), bar_y), size(px(3.), bar_h));
                        w.paint_quad(fill(bar, rgb(t.accent)).corner_radii(px(1.5)));
                    }
                }
            });
        }
        self.body.paint(w,cx);
    }
}
