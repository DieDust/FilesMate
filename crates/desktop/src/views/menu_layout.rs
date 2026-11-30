//! Popup placement decisions; colors, fonts and control dimensions stay in shared UI.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub width: f32,
    pub height: f32,
    pub side_by_side: bool,
}
impl Layout {
    pub fn new(width: f32, height: f32, gap: f32) -> Self {
        let gap = if gap.is_finite() { gap.max(0.) } else { 8. };
        let width = if width.is_finite() {
            (width - gap * 2.).max(1.)
        } else {
            220.
        };
        let height = if height.is_finite() {
            (height - gap * 2.).max(1.)
        } else {
            320.
        };
        Self {
            width: width.min(220.),
            height,
            side_by_side: width >= 440. + gap / 2.,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_submenus_remain_reachable_at_narrow_and_short_sizes() {
        for width in [160., 320., 480., 800.] {
            let m = Layout::new(width, 200., 8.);
            let extent = if m.side_by_side {
                m.width * 2. + 4.
            } else {
                m.width
            };
            assert!(extent + 16. <= width);
            assert_eq!(m.height, 184.);
        }
        let m = Layout::new(f32::NAN, f32::INFINITY, f32::NAN);
        assert!(m.width.is_finite() && m.height.is_finite());
    }
}
