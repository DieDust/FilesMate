//! Markdown derives ink from the actual opaque surface, including custom skins.
//! Highlight grammars remain worker-owned; both lexical palettes are already in
//! the document, so a live theme publication needs only repainting, not reparsing.
use fm_contracts::ThemeSnapshot;
use std::sync::OnceLock;

fn luminance(color: u32) -> f64 {
    static LINEAR: OnceLock<[f64; 256]> = OnceLock::new();
    let values = LINEAR.get_or_init(|| std::array::from_fn(|index| {
        let value = index as f64 / 255.;
        if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
    }));
    0.2126 * values[((color >> 16) & 255) as usize]
        + 0.7152 * values[((color >> 8) & 255) as usize]
        + 0.0722 * values[(color & 255) as usize]
}
pub(crate) fn contrast(a: u32, b: u32) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
pub(crate) fn dark_surface(background: u32) -> bool {
    contrast(0xffffff, background) > contrast(0, background)
}
/// Keep a readable supplied color exactly; otherwise minimally mix towards the
/// better contrasting endpoint. Quantized RGB is checked without rounding ratios.
pub(crate) fn readable(ink: u32, background: u32, minimum: f64) -> u32 {
    if contrast(ink, background) >= minimum { return ink; }
    let endpoint = if dark_surface(background) { 0xffffff } else { 0 };
    let mix = |amount: u32| {
        [16, 8, 0].into_iter().fold(0, |color, shift| {
            let a = (ink >> shift) & 255; let b = (endpoint >> shift) & 255;
            color | (((a * (256 - amount) + b * amount + 128) / 256) << shift)
        })
    };
    let (mut low, mut high) = (0, 256);
    while low < high {
        let mid = (low + high) / 2;
        if contrast(mix(mid), background) >= minimum { high = mid; } else { low = mid + 1; }
    }
    mix(high)
}
pub(crate) fn surface(theme: &ThemeSnapshot, background: u32) -> ThemeSnapshot {
    let mut colors = theme.clone();
    colors.text = readable(theme.text, background, 4.5);
    colors.muted = readable(theme.muted, background, 4.5);
    colors.accent = readable(theme.accent, background, 4.5);
    if theme.custom_colors { colors.border = readable(theme.border, background, 1.5); }
    colors
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::Skin;
    #[test]
    fn lexical_palette_tracks_the_actual_custom_surface_instead_of_its_base_mode() {
        let mut theme = ThemeSnapshot::new(Skin::Light, 1);
        theme.canvas = 0x142328; theme.custom_colors = true;
        assert!(dark_surface(theme.canvas));
        theme.skin = Skin::Dark; theme.canvas = 0xfff5e6;
        assert!(!dark_surface(theme.canvas));
    }
    #[test]
    fn safe_theme_colors_are_preserved_and_low_contrast_ink_is_repaired() {
        let theme = ThemeSnapshot::new(Skin::Light, 1);
        assert_eq!(readable(theme.text, theme.panel, 4.5), theme.text);
        for background in [0, 0xffffff, 0x142328, 0xfff5e6, 0x777777, 0x809080] {
            for ink in [0, 0xffffff, background, 0x159a74, 0x999999, 0x922456, 0xabcde0] {
                let output = readable(ink, background, 4.5);
                assert!(contrast(output, background) >= 4.5, "{output:06x} on {background:06x}");
                assert_eq!(readable(output, background, 4.5), output);
            }
        }
    }
    #[test]
    fn per_surface_adaptation_keeps_geometry_and_skin_backgrounds_intact() {
        let mut input = ThemeSnapshot::new(Skin::Light, 31);
        input.custom_colors = true; input.panel = 0x162328; input.canvas = 0xfaf0dd;
        input.text = input.panel; input.muted = input.panel; input.accent = input.panel;
        let body = surface(&input, input.panel); let code = surface(&input, input.canvas);
        assert!(contrast(body.text, input.panel) >= 4.5);
        assert!(contrast(code.text, input.canvas) >= 4.5);
        assert_eq!((body.panel, body.canvas), (input.panel, input.canvas));
        assert_eq!((body.font_size, body.details_font_size, body.gap, body.radius),
            (input.font_size, input.details_font_size, input.gap, input.radius));
        assert_eq!(body.revision, 31);
    }
}
