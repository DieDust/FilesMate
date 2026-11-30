//! One rendering transform for actual components; no per-widget metric or palette copies.
use gpui::*;

pub fn normalize(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(0.05, 2.)
    } else {
        1.
    }
}
pub fn logical_bounds(destination: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
    destination / normalize(scale)
}

pub struct ScaledPreview {
    child: AnyElement,
    scale: f32,
    height: f32,
}
pub fn preview(child: impl IntoElement, scale: f32, height: f32) -> ScaledPreview {
    ScaledPreview {
        child: child.into_any_element(),
        scale: normalize(scale),
        height,
    }
}
impl IntoElement for ScaledPreview {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for ScaledPreview {
    type RequestLayoutState = ();
    type PrepaintState = (Bounds<Pixels>, bool);
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        w: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = px(self.height).into();
        style.flex_shrink = 0.;
        (w.request_layout(style, [], cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        if !bounds.intersects(&w.content_mask().bounds) { return (bounds, false); }
        let logical = logical_bounds(bounds, self.scale);
        w.with_content_mask(Some(ContentMask { bounds }), |w| {
            w.with_static_preview_scale(self.scale, logical.size, |w| {
                self.child
                    .prepaint_as_root(logical.origin, logical.size.into(), w, cx);
            });
        });
        (bounds, true)
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        state: &mut Self::PrepaintState,
        w: &mut Window,
        cx: &mut App,
    ) {
        if !state.1 { return; }
        let bounds = state.0;
        let logical = logical_bounds(bounds, self.scale);
        w.with_content_mask(Some(ContentMask { bounds }), |w| {
            w.with_static_preview_scale(self.scale, logical.size, |w| self.child.paint(w, cx));
        });
    }
}
