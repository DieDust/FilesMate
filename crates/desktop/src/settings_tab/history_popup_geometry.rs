//! Content is naturally sized; this only bounds the viewport scrolling region.
pub(super) struct Geometry {
    pub width: f32,
    pub max_height: f32,
    pub body_max_height: f32,
}
impl Geometry {
    pub fn new(width: f32, height: f32, expanded: bool,
        control: f32, gap: f32, padding: f32) -> Self {
        let finite = |n: f32| if n.is_finite() { n.max(0.) } else { 0. };
        let width = (finite(width) - 24.).clamp(0., 400.);
        let max_height = (finite(height) - 100.).clamp(0., if expanded { 420. } else { 240. });
        // Variable-height tools and records share one bounded scrolling body.
        // Header includes the 26px badge, an 8px bottom inset and a divider.
        let chrome = padding * 2. + control.max(26.) + 9. + gap;
        Self { width, max_height, body_max_height: (max_height - chrome - 2.).max(0.) }
    }
}

#[cfg(test)]mod tests{
 use super::*;
 #[test]fn compact_card_is_bounded_in_small_and_large_windows(){for (w,h) in [(160.,160.),(640.,480.),(1480.,1060.)]{let g=Geometry::new(w,h,true,32.,8.,12.);assert!(g.width<=400.&&g.width<=w-24.);assert!(g.max_height<=h-100.);assert!(g.body_max_height+75.<=g.max_height||g.body_max_height==0.);}}
 #[test]fn invalid_or_tiny_viewports_do_not_produce_negative_sizes(){let g=Geometry::new(f32::NAN,30.,true,32.,8.,12.);assert_eq!(g.width,0.);assert_eq!(g.max_height,0.);assert_eq!(g.body_max_height,0.);}
}
