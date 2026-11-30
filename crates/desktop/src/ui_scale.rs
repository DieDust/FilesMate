//! One shared preference for all application-owned GPUI windows.
use gpui::{App, Window, Pixels, Size, px, size};
#[path = "ui_scale_geometry.rs"]
mod geometry;
pub(crate) fn observe(window: &mut Window, cx: &mut App) {
    let preferences = crate::settings::entity(cx);
    window.bind_content_scale(&preferences, |state| state.prefs.ui_scale_percent as f32 / 100., cx);
}

/// Resize a content-measured client area without changing the native DPI contract
/// of Window::resize. Stored window dimensions remain native/system DIP.
pub(crate) fn resize_content(window: &mut Window, content: Size<Pixels>) {
    let native = geometry::native_size(
        [f32::from(content.width), f32::from(content.height)], window.content_scale());
    window.resize(size(px(native[0]), px(native[1])));
}
