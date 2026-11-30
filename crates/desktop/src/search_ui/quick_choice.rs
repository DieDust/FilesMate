//! Search-only card paint. The child owns focus, hit testing, events and UIA semantics.
use super::quick_choice_motion::Motion;
use crate::ui_style;
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use std::time::Instant;

pub(super) fn card(key: &str, selected: bool, enabled: bool, quiet: bool, theme: &ThemeSnapshot, body: AnyElement) -> AnyElement {
    Card { id: SharedString::from(format!("quick-choice-paint-{key}")).into(),
        selected: selected && enabled, quiet, theme: theme.clone(), body }.into_any_element()
}
struct Card { id: ElementId, selected: bool, quiet: bool, theme: ThemeSnapshot, body: AnyElement }
impl IntoElement for Card { type Element = Self; fn into_element(self) -> Self { self } }
impl Element for Card {
    type RequestLayoutState = ();
    type PrepaintState = f32;
    fn id(&self) -> Option<ElementId> { Some(self.id.clone()) }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> { None }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, w: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (self.body.request_layout(w, cx), ())
    }
    fn prepaint(&mut self, id: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), w: &mut Window, cx: &mut App) -> f32 {
        self.body.prepaint(w, cx);
        w.with_element_state(id.expect("quick choice has a stable id"), |state: Option<Motion>, w| {
            let mut state = state.unwrap_or_default();
            let (opacity, moving) = state.update(self.selected,
                ui_style::motion_duration(&self.theme, ui_style::MotionRole::Selection), Instant::now());
            if moving { w.request_animation_frame(); }
            (opacity, state)
        })
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), opacity: &mut f32, w: &mut Window, cx: &mut App) {
        let t = &self.theme;
        let radius = px(ui_style::Metrics::new(t).control_radius);
        let mut shadow = ui_style::choice_shadow(t);
        shadow.color.a *= *opacity;
        if self.quiet {
            let tint = ui_style::blend(t.text, t.canvas, 0.055);
            let quiet_fill = if super::quick_contrast(t.text, tint) >= 4.5 { tint } else { t.canvas };
            w.paint_quad(fill(bounds, ui_style::surface(t, quiet_fill)).corner_radii(radius));
        } else {
            if *opacity > 0. { w.paint_shadows(bounds, radius.into(), &[shadow]); }
            w.paint_quad(fill(bounds, ui_style::surface(t, t.raised)).corner_radii(radius)
                .border_widths(px(1.)).border_color(rgb(t.border)));
        }
        if *opacity > 0. {
            let mut tint = ui_style::choice_tint(t, true);
            tint.a *= *opacity;
            w.paint_quad(fill(bounds, tint).corner_radii(radius));
        }
        self.body.paint(w, cx);
    }
}
