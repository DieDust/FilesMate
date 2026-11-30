//! Recycle-specific column semantics, with no I/O or restore policy.
pub(super) const FILETIME_UNIX_EPOCH: u64 = 116_444_736_000_000_000;
pub(super) fn deleted_unix_ms(value: Option<u64>) -> Option<u64> {
    let ms = value?.checked_sub(FILETIME_UNIX_EPOCH)? / 10_000;
    (ms <= 253_402_300_799_999).then_some(ms)
}

/// Same extent drives header, row cells and horizontal scroll. Logical pixels
/// scale column minima with typography instead of shrinking the selected font.
pub(super) fn widths(viewport: f32, font_size: f32, inset: f32) -> [f32; 5] {
    let scale = if font_size.is_finite() { (font_size / 13.).max(1.) } else { 1. };
    let viewport = if viewport.is_finite() { viewport.max(1.) } else { 800. };
    let inset = if inset.is_finite() { inset.max(0.) } else { 28. };
    let size = 96. * scale;
    let date = 170. * scale;
    let kind = 88. * scale;
    let flexible = (viewport - inset - size - date - kind).max(400. * scale);
    // A long original path must not consume an unbounded share of a wide pane.
    // This is only the default; saved widths and the shared resize handle win.
    let location = (flexible * 0.45).clamp(220. * scale, 300. * scale);
    let name = (flexible - location).max(180. * scale);
    [name, kind, size, date, location]
}
