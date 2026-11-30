//! Retirement of an obsolete host preview image, preserving the current cache.
use gpui::{App, RenderImage};
use std::sync::Arc;

pub(crate) fn replace(
    slot: &mut Option<Arc<RenderImage>>,
    next: Option<Arc<RenderImage>>,
    cx: &mut App,
) {
    let Some(old) = std::mem::replace(slot, next) else {
        return;
    };
    if slot.as_ref().is_some_and(|current| current.id == old.id) {
        return;
    }
    // Window::update temporarily removes the current window from App.windows.
    // After the update its renderer is visible to App::drop_image again.
    App::defer(cx, move |cx| {
        cx.drop_image(old, None);
    });
}
