//! Content extents and native window extents are distinct coordinate spaces.
//! Monitor DPI is already handled by Window::resize: apply only content zoom here.
pub(super) fn native_size(content: [f32; 2], content_scale: f32) -> [f32; 2] {
    [content[0] * content_scale, content[1] * content_scale]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_search_relayout_preserves_native_width_and_settles_height() {
        for zoom in [1., 1.25, 1.5, 2.] {
            for dpi in [1., 1.25, 1.5, 2.] {
                let mut physical = [620. * dpi, 110. * dpi];
                for wanted_height in [338., 98., 500., 200.] {
                    for _ in 0..50 {
                        let viewport = [physical[0] / dpi / zoom, physical[1] / dpi / zoom];
                        let native = native_size([viewport[0], wanted_height], zoom);
                        physical = [native[0] * dpi, native[1] * dpi];
                        assert!((physical[0] - 620. * dpi).abs() < 0.001);
                        assert!((physical[1] / dpi / zoom - wanted_height).abs() < 0.001);
                    }
                }
            }
        }
    }
    #[test]
    fn old_search_resize_path_reproduces_width_collapse() {
        for zoom in [1.25, 1.5, 2.] {
            let mut native_width: f32 = 620.;
            for _ in 0..20 { native_width = (native_width / zoom).max(380.); }
            assert_eq!(native_width, 380.);
            assert!(338. / zoom < 338.); // old requested content height cannot settle
        }
    }
    #[test]
    fn system_dpi_is_not_applied_a_second_time() {
        assert_eq!(native_size([310., 169.], 2.), [620., 338.]);
        assert_eq!(native_size([620., 338.], 1.), [620., 338.]);
    }
    #[test]
    fn actual_work_area_limit_roundtrips_to_same_native_bottom() {
        // Native top and bottom may be negative on an above-primary monitor.
        for zoom in [1., 1.25, 1.5, 2.] {
            let native_top = -700.; let native_bottom = -60.; let gap = 8.;
            let limit = native_bottom / zoom - native_top / zoom - gap * 2.;
            let requested = native_size([300., limit], zoom);
            assert!((native_top + requested[1] - (native_bottom - gap * 2. * zoom)).abs() < 0.001);
        }
    }
}
