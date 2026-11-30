//! Shared presentation measurements. No preferences, navigation or file state is stored here.
#[derive(Clone, Copy, Debug)]
pub struct Chrome {
    pub control_height: f32,
    pub header_height: f32,
    pub gap: f32,
    pub name_leading: f32,
}
impl Chrome {
    pub fn new(row_height: f32, gap: f32) -> Self {
        let height = if row_height.is_finite() {
            row_height.clamp(30., 80.)
        } else {
            30.
        };
        let gap = if gap.is_finite() {
            gap.clamp(1., 32.)
        } else {
            8.
        };
        Self {
            control_height: height,
            header_height: height,
            gap,
            name_leading: 26.,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn header_never_clips_its_control_across_supported_fonts() {
        for row in [28., 30., 38., 45.] {
            let chrome = Chrome::new(row, 8.);
            assert!(chrome.header_height >= chrome.control_height);
            assert_eq!(chrome.name_leading, 26.);
        }
    }
    #[test]
    fn invalid_measurements_are_finite() {
        let chrome = Chrome::new(f32::NAN, f32::INFINITY);
        assert!(chrome.control_height.is_finite());
        assert_eq!(chrome.gap, 8.);
    }
}
