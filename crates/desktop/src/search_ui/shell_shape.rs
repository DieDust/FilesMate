//! Device-pixel shape shared by the native clip and its platform-free tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub diameter: i32,
}
impl Shape {
    pub fn new(width: i32, height: i32, left: i32, top: i32, radius: f32, scale: f32) -> Option<Self> {
        if width <= 0 || height <= 0 || !radius.is_finite() || !scale.is_finite() || scale <= 0. {
            return None;
        }
        let right = left.checked_add(width)?;
        let bottom = top.checked_add(height)?;
        // GDI regions use signed 27-bit coordinates. Fail safely before crossing that limit.
        if [left, top, right, bottom].iter().any(|v| !(-(1 << 26)..(1 << 26)).contains(v)) {
            return None;
        }
        let diameter = (radius.max(0.) * 2. * scale).round().min(width.min(height) as f32) as i32;
        Some(Self { left, top, right, bottom, diameter })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coherent_quick_radius_scales_for_native_and_preserves_square_theme() {
        for (surface, diameter) in [(0., 0), (2., 5), (8., 20), (12., 30), (24., 60)] {
            let shape = Shape::new(620, 200, 0, 0, surface, 1.25).unwrap();
            assert_eq!(shape.diameter, diameter);
        }
    }
    #[test]
    fn dpi_changes_shape_without_changing_logical_size() {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let shape = Shape::new((620. * scale) as i32, (187. * scale) as i32, 0, 0, 12., scale).unwrap();
            assert_eq!(shape.diameter, (24. * scale) as i32);
            assert_eq!(shape.right, (620. * scale) as i32);
        }
    }
    #[test]
    fn region_coordinates_are_relative_to_window_not_desktop() {
        let shape = Shape::new(1085, 327, 8, 6, 12., 1.75).unwrap();
        assert_eq!((shape.left, shape.top, shape.right, shape.bottom), (8, 6, 1093, 333));
    }
    #[test]
    fn resize_and_radius_changes_invalidate_cached_shape() {
        let a = Shape::new(620, 187, 0, 0, 12., 1.).unwrap();
        assert_ne!(a, Shape::new(620, 475, 0, 0, 12., 1.).unwrap());
        assert_ne!(a, Shape::new(620, 187, 0, 0, 16., 1.).unwrap());
    }
    #[test]
    fn radius_clamps_to_small_window_and_supports_square_theme() {
        assert_eq!(Shape::new(40, 20, 0, 0, 50., 2.).unwrap().diameter, 20);
        assert_eq!(Shape::new(620, 187, 0, 0, 0., 1.).unwrap().diameter, 0);
    }
    #[test]
    fn invalid_sizes_dpi_and_coordinate_overflow_are_rejected() {
        for scale in [0., -1., f32::NAN, f32::INFINITY] {
            assert!(Shape::new(620, 187, 0, 0, 12., scale).is_none());
        }
        assert!(Shape::new(0, 187, 0, 0, 12., 1.).is_none());
        assert!(Shape::new(620, 187, i32::MAX, 0, 12., 1.).is_none());
        assert!(Shape::new(620, 187, 1 << 26, 0, 12., 1.).is_none());
        assert!(Shape::new(620, 187, 0, 0, f32::NAN, 1.).is_none());
    }
}
