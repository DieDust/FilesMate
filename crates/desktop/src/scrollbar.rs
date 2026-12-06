//! Geometry shared by list scrollbar paint and native pointer handling.
#[path="scrollbar_visibility.rs"]
pub(crate) mod visibility;
#[path="scrollbar_fade.rs"]
mod fade;
pub(crate) use fade::{animated_width, opacity, quiet_opacity, ink};
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub thumb: f32,
    pub travel: f32,
    pub max_scroll: f32,
}
impl Geometry {
    pub fn new(view: f32, content: f32) -> Self {
        Self::with_track(view, content, view)
    }
    pub fn with_track(view: f32, content: f32, track: f32) -> Self {
        let view = view.max(0.);
        let track = track.max(0.);
        let thumb = if content > view {
            (track * view / content).max(24.).min(track)
        } else {
            track
        };
        Self {
            thumb,
            travel: (track - thumb).max(0.),
            max_scroll: (content - view).max(0.),
        }
    }
    pub fn thumb_top(self, scroll: f32) -> f32 {
        if self.max_scroll > 0. {
            scroll.clamp(0., self.max_scroll) / self.max_scroll * self.travel
        } else {
            0.
        }
    }
    pub fn scroll_at(self, thumb_top: f32) -> f32 {
        if self.travel > 0. {
            thumb_top.clamp(0., self.travel) / self.travel * self.max_scroll
        } else {
            0.
        }
    }
}
pub fn thumb_width(hovered:bool,dragging:bool)->f32 {if hovered||dragging {8.}else{3.}}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_thumb_is_thin_and_hover_or_drag_widens_without_changing_hit_target() {
        assert_eq!(thumb_width(false,false),3.);assert_eq!(thumb_width(true,false),8.);assert_eq!(thumb_width(false,true),8.);assert_eq!(thumb_width(false,false),3.);
    }
    #[test]
    fn large_directory_thumb_reaches_both_ends_without_overscroll() {
        let g = Geometry::new(480., 16385. * 28.);
        assert_eq!(g.thumb, 24.);
        assert_eq!(g.scroll_at(-500.), 0.);
        assert_eq!(g.scroll_at(5000.), g.max_scroll);
        assert_eq!(g.thumb_top(g.max_scroll), g.travel);
        let middle = g.scroll_at(g.travel / 2.);
        assert!((g.thumb_top(middle) - g.travel / 2.).abs() < 0.01);
    }
    #[test]
    fn horizontal_gutters_preserve_the_full_scroll_range() {
        let width = 425.25;
        let inset = 6.;
        let geometry = Geometry::with_track(width, width + 310., width - 2. * inset);
        assert_eq!(geometry.max_scroll, 310.);
        assert_eq!(inset + geometry.thumb_top(0.), inset);
        assert!((inset + geometry.thumb_top(310.) + geometry.thumb - (width - inset)).abs() < 0.001);
        assert_eq!(geometry.scroll_at(geometry.travel + inset), 310.);
    }
    #[test]
    fn empty_short_and_zero_viewports_are_finite() {
        for (view, content) in [(0., 0.), (0., 100.), (500., 20.), (500., 500.)] {
            let g = Geometry::new(view, content);
            assert!(g.scroll_at(100.).is_finite());
            assert_eq!(g.scroll_at(100.), 0.);
            assert_eq!(g.thumb_top(100.), 0.);
        }
    }
}
