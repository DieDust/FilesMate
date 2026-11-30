//! Scoped rendering for read-only component previews. The platform scale and user settings are untouched.
use super::*;

impl Window {
    /// Lay out/prepaint or paint a capability-free subtree at one uniform scale.
    ///
    /// `viewport` is the subtree's unscaled logical viewport. The caller prepaints
    /// at `destination.origin / scale` and paints within the same scope. All GPUI
    /// primitives, glyph rasterization and layout rounding then use DPI * scale.
    /// No hitbox, focus or input/action listener is registered for the subtree.
    /// Deferred overlays/tooltips are intentionally excluded from a static preview.
    /// Call during prepaint/paint only; this is not an interactive zoom API.
    pub fn with_static_preview_scale<R>(
        &mut self,
        scale: f32,
        viewport: Size<Pixels>,
        draw: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.invalidator.debug_assert_paint_or_prepaint();
        assert!(scale.is_finite() && scale > 0. && scale <= 2.);
        let previous_scale = self.scale_factor;
        let previous_viewport = self.viewport_size;
        let previous_static = self.static_preview;
        let previous_refresh = self.refreshing;
        let previous_mouse = self.mouse_position;
        let previous_masks = self.content_mask_stack.clone();
        let tooltip_count = self.next_frame.tooltip_requests.len();
        let deferred_count = self.next_frame.deferred_draws.len();
        self.scale_factor *= scale;
        self.viewport_size = viewport;
        self.mouse_position = point(px(-1_000_000.), px(-1_000_000.));
        self.static_preview = true;
        self.refreshing = true; // cached paint records must never cross scale scopes
        for mask in &mut self.content_mask_stack {
            mask.bounds = mask.bounds / scale;
        }
        let result = draw(self);
        self.next_frame.tooltip_requests.truncate(tooltip_count);
        self.next_frame.deferred_draws.truncate(deferred_count);
        self.content_mask_stack = previous_masks;
        self.scale_factor = previous_scale;
        self.viewport_size = previous_viewport;
        self.mouse_position = previous_mouse;
        self.static_preview = previous_static;
        self.refreshing = previous_refresh;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{self as gpui, TestAppContext, prelude::*};

    #[gpui::test]
    fn static_preview_paints_at_one_scale_restores_window_and_has_no_input(
        cx: &mut TestAppContext,
    ) {
        let cx = cx.add_empty_window();
        cx.draw(point(px(0.), px(0.)), size(px(900.), px(700.)), |_, _| {
            crate::canvas(
                |bounds, w, _| {
                    let count = w.next_frame.hitboxes.len();
                    let factor = w.scale_factor();
                    let viewport = w.viewport_size();
                    w.with_static_preview_scale(0.8, size(px(800.), px(600.)), |w| {
                        assert_eq!(w.scale_factor(), factor * 0.8);
                        w.insert_hitbox(bounds, HitboxBehavior::Normal);
                        assert_eq!(w.next_frame.hitboxes.len(), count);
                    });
                    assert_eq!(w.scale_factor(), factor);
                    assert_eq!(w.viewport_size(), viewport);
                    assert!(!w.static_preview);
                },
                |_, _, w, _| {
                    let count = w.next_frame.mouse_listeners.len();
                    let factor = w.scale_factor();
                    let clip = Bounds::new(point(px(100.), px(100.)), size(px(600.), px(500.)));
                    w.with_content_mask(Some(ContentMask { bounds: clip }), |w| {
                        let original_mask = w.content_mask();
                        w.with_static_preview_scale(0.8, size(px(800.), px(600.)), |w| {
                            assert_eq!(w.content_mask().bounds, original_mask.bounds / 0.8);
                            w.on_mouse_event(|_: &MouseDownEvent, _, _, _| {
                                panic!("preview registered an input handler")
                            });
                            w.paint_quad(crate::fill(
                                Bounds::new(point(px(250.), px(250.)), size(px(100.), px(50.))),
                                crate::rgb(0x123456),
                            ));
                            let quad = w.next_frame.scene.quads.last().unwrap();
                            assert_eq!(
                                quad.bounds,
                                Bounds::new(point(px(200.), px(200.)), size(px(80.), px(40.)))
                                    .scale(factor)
                            );
                        });
                        assert_eq!(w.content_mask(), original_mask);
                    });
                    assert_eq!(w.next_frame.mouse_listeners.len(), count);
                    assert_eq!(w.scale_factor(), factor);
                    w.on_mouse_event(|_: &MouseDownEvent, _, _, _| {});
                    assert_eq!(w.next_frame.mouse_listeners.len(), count + 1);
                },
            )
            .size_full()
        });
    }
}
