//! Color calculations shared by chrome, search and document preview.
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

pub(crate) fn light_surface(color: u32) -> bool { luminance(color) > 0.35 }

pub(crate) fn ink_endpoint(surface: u32) -> u32 {
    if contrast(0xffffff, surface) > contrast(0, surface) { 0xffffff } else { 0 }
}

pub(crate) fn dark_surface(surface: u32) -> bool { ink_endpoint(surface) == 0xffffff }

pub(crate) fn mix(base: u32, tint: u32, tint_parts: u32, parts: u32) -> u32 {
    [0, 8, 16].into_iter().fold(0, |color, shift| {
        let channel = |ink: u32| (ink >> shift) & 255;
        color | (((channel(base) * (parts - tint_parts)
            + channel(tint) * tint_parts + parts / 2) / parts) << shift)
    })
}

/// Keep a readable color exactly. Adjust the closest available channel mix
/// toward the highest-contrast endpoint when the supplied tone is too faint.
pub(crate) fn readable(ink: u32, surface: u32, minimum: f64) -> u32 {
    if contrast(ink, surface) >= minimum { return ink; }
    let endpoint = ink_endpoint(surface);
    let (mut low, mut high) = (0, 256);
    while low < high {
        let mid = (low + high) / 2;
        if contrast(mix(ink, endpoint, mid, 256), surface) >= minimum { high = mid; }
        else { low = mid + 1; }
    }
    mix(ink, endpoint, high, 256)
}

pub(crate) fn emphasized_fill(fill: u32, foreground: u32, pressed: bool) -> u32 {
    let endpoint = if luminance(foreground) > luminance(fill) { 0 } else { 0xffffff };
    mix(fill, endpoint, if pressed { 22 } else { 13 }, 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_feedback_increases_contrast_toward_both_polarities() {
        for (fill, ink) in [(0x157c67, 0xffffff), (0x98d3ad, 0x192820), (0x8ebadf, 0x092338)] {
            let hover = contrast(emphasized_fill(fill, ink, false), ink);
            assert!(hover >= contrast(fill, ink));
            assert!(contrast(emphasized_fill(fill, ink, true), ink) > hover);
        }
    }
}
