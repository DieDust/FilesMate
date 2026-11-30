//! Shared splitter coordinates in logical DIP. GPUI owns the single DPI conversion.
pub const BAR_WIDTH: f32 = 1.;
pub const HIT_WIDTH: f32 = 8.;
pub const GRIP_WIDTH: f32 = 2.;
pub const GRIP_LENGTH: f32 = 24.;
/// The existing sidebar's one-DIP right border is inside its outer edge.
/// Keep the broad input target on the edge; center visible ink on that border.
pub const fn sidebar_grip_fraction() -> f32 { (HIT_WIDTH - BAR_WIDTH) / (2. * HIT_WIDTH) }

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
impl Rect {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self { x, y, width, height }
    }
    /// Half-open ownership keeps adjacent content and shared endpoints unambiguous.
    pub fn contains(self, x: f32, y: f32) -> bool {
        x.is_finite() && y.is_finite() && self.width > 0. && self.height > 0.
            && x >= self.x && x < self.x + self.width
            && y >= self.y && y < self.y + self.height
    }
    fn valid(self) -> Self {
        Self::new(finite(self.x, 0.), finite(self.y, 0.),
            finite(self.width, 0.).max(0.), finite(self.height, 0.).max(0.))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis { X, Y }

#[derive(Clone, Copy, Debug)]
pub struct Handle {
    pub axis: Axis,
    pub hit: Rect,
    pub grip: Rect,
    pub center: f32,
}
fn finite(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}
/// One boundary definition for paint, hit geometry and the captured drag offset.
pub fn bar_center(axis: Axis, bar: Rect) -> f32 {
    match axis {
        Axis::X => bar.x + bar.width / 2.,
        Axis::Y => bar.y + bar.height / 2.,
    }
}
impl Handle {
    /// The bar owns layout; the broad input target overlays content on each side.
    /// Preserve the bar's center when clipping displaces a narrow hit rectangle.
    pub fn from_bar(axis: Axis, bar: Rect, clip: Rect) -> Self {
        let clip = clip.valid();
        let bar = bar.valid();
        // Compute remaining travel in local coordinates before adding the fractional origin.
        let (center, hit) = match axis {
            Axis::X => {
                let center = bar_center(axis, bar).clamp(clip.x, clip.x + clip.width);
                let width = HIT_WIDTH.min(clip.width);
                let y = bar.y.max(clip.y).min(clip.y + clip.height);
                let bottom = (bar.y + bar.height).min(clip.y + clip.height).max(y);
                (center, Rect::new((center - width / 2.).clamp(clip.x, clip.x + (clip.width - width)), y, width, bottom - y))
            }
            Axis::Y => {
                let center = bar_center(axis, bar).clamp(clip.y, clip.y + clip.height);
                let height = HIT_WIDTH.min(clip.height);
                let x = bar.x.max(clip.x).min(clip.x + clip.width);
                let right = (bar.x + bar.width).min(clip.x + clip.width).max(x);
                (center, Rect::new(x, (center - height / 2.).clamp(clip.y, clip.y + (clip.height - height)), right - x, height))
            }
        };
        let fraction = match axis {
            Axis::X => (center - hit.x) / hit.width.max(f32::EPSILON),
            Axis::Y => (center - hit.y) / hit.height.max(f32::EPSILON),
        };
        Self { axis, hit, center, grip: Self::grip_in_hit(axis, hit, fraction) }
    }
    /// Reuse this at paint time with the actual GPUI target bounds, including
    /// proportional layout correction after a window resize. No physical pixels.
    pub fn grip_in_hit(axis: Axis, hit: Rect, fraction: f32) -> Rect {
        let hit = hit.valid();
        let fraction = finite(fraction, 0.5).clamp(0., 1.);
        match axis {
            Axis::X => {
                let width = GRIP_WIDTH.min(hit.width);
                let height = GRIP_LENGTH.min(hit.height);
                Rect::new((hit.x + hit.width * fraction - width / 2.).clamp(hit.x, hit.x + (hit.width - width)),
                    hit.y + (hit.height - height) / 2., width, height)
            }
            Axis::Y => {
                let width = GRIP_LENGTH.min(hit.width);
                let height = GRIP_WIDTH.min(hit.height);
                Rect::new(hit.x + (hit.width - width) / 2.,
                    (hit.y + hit.height * fraction - height / 2.).clamp(hit.y, hit.y + (hit.height - height)), width, height)
            }
        }
    }
    pub fn fraction(self) -> f32 {
        match self.axis {
            Axis::X => (self.center - self.hit.x) / self.hit.width.max(f32::EPSILON),
            Axis::Y => (self.center - self.hit.y) / self.hit.height.max(f32::EPSILON),
        }
    }
}

/// The sidebar host includes bookmarks/toolbar/collection above the file grid.
/// Clip its actual target to the measured file grid before centering or hit testing.
pub fn sidebar(host: Rect, content: Rect) -> Handle {
    let host = host.valid();
    let content = content.valid();
    let top = content.y.max(host.y).min(host.y + host.height);
    let bottom = (content.y + content.height).min(host.y + host.height).max(top);
    Handle::from_bar(Axis::X,
        Rect::new(host.x + host.width / 2. - BAR_WIDTH, top, BAR_WIDTH, bottom - top), host)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn near(a: f32, b: f32) { assert!((a - b).abs() < 0.001, "{a} != {b}"); }
    fn inside(inner: Rect, outer: Rect) {
        assert!(inner.x >= outer.x - 0.001 && inner.y >= outer.y - 0.001);
        assert!(inner.width >= 0. && inner.height >= 0.);
        assert!(inner.x + inner.width <= outer.x + outer.width + 0.001);
        assert!(inner.y + inner.height <= outer.y + outer.height + 0.001);
    }
    #[test]
    fn sidebar_and_middle_grips_use_the_same_file_grid_center() {
        let file = Rect::new(210., 130., 900., 600.);
        let sidebar = sidebar(Rect::new(206., 90., 8., 640.), file);
        let middle = Handle::from_bar(Axis::X, Rect::new(660., 130., 1., 600.), file);
        near(sidebar.grip.y, middle.grip.y);
        near(sidebar.grip.height, middle.grip.height);
        near(sidebar.hit.y, 130.);
        near(sidebar.hit.height, 600.);
        assert!(!sidebar.hit.contains(210., 129.999));
        assert!(!sidebar.hit.contains(210., 730.));
    }
    #[test]
    fn collection_and_bookmarks_change_alignment_without_fixed_toolbar_offsets() {
        let host = Rect::new(196., 70., 8., 760.);
        for top in [70., 108., 146., 246., 810., 830., 900.] {
            let content = Rect::new(200., top, 900., (830. - top).max(0.));
            let handle = sidebar(host, content);
            inside(handle.hit, host);
            inside(handle.grip, handle.hit);
            if top < 830. { near(handle.grip.y + handle.grip.height / 2., (top + 830.) / 2.); }
        }
    }
    #[test]
    fn hit_ownership_is_half_open_and_rejects_nonfinite_coordinates() {
        let r = Rect::new(8., 12., 8., 60.);
        assert!(r.contains(8., 12.));
        assert!(r.contains(15.999, 71.999));
        for p in [(16., 12.), (8., 72.), (7.999, 20.), (8., f32::NAN), (f32::INFINITY, 12.)] {
            assert!(!r.contains(p.0, p.1));
        }
        assert!(!Rect::default().contains(0., 0.));
    }
    #[test]
    fn a_fractional_origin_preserves_the_interval_for_a_full_span_handle() {
        let origin = 219.0_f32 / 1.75;
        // At 175% DPI the historical upper bound rounded down one ULP, below the lower bound.
        let old_upper = (origin + HIT_WIDTH) - HIT_WIDTH;
        assert_eq!(old_upper.to_bits() + 1, origin.to_bits());

        for axis in [Axis::X, Axis::Y] {
            for extent in [0.0, 0.5, GRIP_WIDTH, HIT_WIDTH] {
                let rect = Rect::new(origin, origin, extent, extent);
                let handle = Handle::from_bar(axis, rect, rect);
                match axis {
                    Axis::X => assert_eq!((handle.hit.x, handle.hit.width), (origin, extent)),
                    Axis::Y => assert_eq!((handle.hit.y, handle.hit.height), (origin, extent)),
                }
                inside(handle.hit, rect);
                if extent <= GRIP_WIDTH {
                    for fraction in [0.0, 0.5, 1.0] {
                        assert_eq!(Handle::grip_in_hit(axis, rect, fraction), rect);
                    }
                }
                inside(handle.grip, handle.hit);
            }
        }
    }
    #[test]
    fn tiny_and_invalid_sizes_do_not_make_negative_or_infinite_targets() {
        for width in [0., 0.25, 1., 4., 8., 1200., f32::NAN, f32::INFINITY] {
            for height in [0., 1., 12., 36., 800., f32::NAN] {
                let clip = Rect::new(0., 0., width, height).valid();
                for axis in [Axis::X, Axis::Y] {
                    let handle = Handle::from_bar(axis, clip, clip);
                    inside(handle.hit, clip);
                    inside(handle.grip, handle.hit);
                }
            }
        }
    }
    #[test]
    fn clamped_hit_keeps_the_real_bar_center_for_paint() {
        let handle = Handle::from_bar(Axis::X, Rect::new(0., 0., 1., 100.), Rect::new(0., 0., 8., 100.));
        near(handle.center, 0.5);
        assert_eq!(handle.grip, Handle::grip_in_hit(Axis::X, handle.hit, handle.fraction()));
        near(handle.grip.x, 0.);
    }
    #[test]
    fn horizontal_nested_span_stays_centered_in_its_own_region() {
        let handle = Handle::from_bar(Axis::Y, Rect::new(600., 400., 500., 1.), Rect::new(0., 0., 1100., 800.));
        near(handle.grip.x + handle.grip.width / 2., 850.);
        near(handle.grip.y + handle.grip.height / 2., 400.5);
        inside(handle.grip, handle.hit);
    }
    #[test]
    fn fractional_monitor_scales_apply_once_to_paint_and_input() {
        let handle = Handle::from_bar(Axis::X, Rect::new(600., 130., 1., 600.), Rect::new(0., 130., 1100., 600.));
        for scale in [1., 1.25, 1.5, 1.75, 2., 3.] {
            let logical_pointer = (handle.center + 2., 400.);
            let physical = (logical_pointer.0 * scale, logical_pointer.1 * scale);
            assert!(handle.hit.contains(physical.0 / scale, physical.1 / scale));
            near((handle.grip.y + handle.grip.height / 2.) * scale, 430. * scale);
            near(handle.hit.width * scale, HIT_WIDTH * scale);
        }
    }
    #[test]
    fn unmeasured_content_does_not_install_a_stale_full_sidebar_target() {
        let handle = sidebar(Rect::new(196., 70., 8., 760.), Rect::default());
        near(handle.hit.height, 0.);
        assert!(!handle.hit.contains(200., 450.));
    }
}
