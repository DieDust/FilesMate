//! Logical-DIP content roles projected from the shared preferences snapshot.
//! No search-only font scale, persistent setting, palette, or DPI multiplier.
use fm_contracts::ThemeSnapshot;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContentMetrics {
    pub name_size: f32,
    pub details_size: f32,
    pub control_height: f32,
    pub input_height: f32,
    pub quick_result_height: f32,
}

impl ContentMetrics {
    pub fn new(theme: &ThemeSnapshot) -> Self {
        let name_size = theme.font_size;
        let details_size = theme.details_font_size;
        let control_height = (name_size * 1.35 + 12.).ceil().max(32.);
        let input_height = (control_height + 4.).max(36.);
        // Match the two text lines and existing quick-row padding/hit geometry.
        // Consumers use this same height for painting, scrolling and page navigation.
        let quick_result_height =
            ((name_size * 1.5).ceil() + (details_size * 1.5).ceil() + theme.gap.max(4.) / 4.).max(40.);
        Self {
            name_size,
            details_size,
            control_height,
            input_height,
            quick_result_height,
        }
    }
}
