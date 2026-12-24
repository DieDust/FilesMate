//! Shared file-icon presenter. One completion pump refreshes every open view.
#[path = "system_icon_broker.rs"]
mod broker;
#[path = "system_icon_cache.rs"]
mod cache;
use broker::{Broker, Lookup};
use fm_platform_windows::system_icons::{IconKey, Pixels, extract_isolated_cancellable, extract_resource_batch};
use gpui::{prelude::*, *};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

static USE_SYSTEM: AtomicBool = AtomicBool::new(false);
static BROKER: OnceLock<Arc<Broker>> = OnceLock::new();
struct Installed;
impl Global for Installed {}

fn refresh_windows(cx: &mut App) {
    for handle in cx.windows() {
        let _ = handle.update(cx, |_, window, _| window.refresh());
    }
}

fn render_pixels(pixels: Pixels) -> Option<Arc<RenderImage>> {
    // Add sampling guard colors only to the renderer frame.
    let edge = pixels.edge as usize;
    let (width, height, bgra) = super::frame::prepare(&pixels.bgra, edge, edge, edge)?;
    let buffer = image::RgbaImage::from_raw(width as u32, height as u32, bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

fn install(cx: &mut App) {
    if cx.has_global::<Installed>() {
        return;
    }
    cx.set_global(Installed);
    let service = BROKER
        .get_or_init(|| {
            let profile = fm_application::data_directory();
            let output = profile.clone();
            let warm = profile.clone();
            Broker::new(Arc::new(move |keys, cancel| {
                let pixels = if keys.len() == 1 {
                    vec![extract_isolated_cancellable(&keys[0], cancel).ok()]
                } else {
                    extract_resource_batch(keys, cancel).ok()?
                };
                Some(keys.iter().zip(pixels).map(|(key, pixels)| {
                    let pixels = pixels?;
                    if !cancel.is_cancelled() { cache::save(&output, key, &pixels); }
                    render_pixels(pixels)
                }).collect())
            }), Arc::new(move |key| {
                let (pixels, fresh_for) = cache::load(&profile, key)?;
                Some((render_pixels(pixels)?, fresh_for))
            }), Arc::new(move || cache::recent(&warm).into_iter()
                .filter_map(|(key, pixels, fresh_for)| Some((key, render_pixels(pixels)?, fresh_for)))
                .collect()))
        })
        .clone();
    cx.spawn(async move |cx| {
        let mut revision = 0;
        loop {
            revision = service.changed(revision).await;
            // Coalesce bursts of arriving icons (e.g. directory open) into a single repaint.
            Timer::after(std::time::Duration::from_millis(16)).await;
            if cx.update(|cx| {
                drop_retired(&service, cx);
                refresh_windows(cx);
            }).is_err() {
                break;
            }
        }
    })
    .detach();
}
pub(crate) fn configure(enabled: bool, cx: &mut App) {
    // Always install the bounded icon broker in production builds even when
    // `use_system_file_icons` is false: `.exe` and `.lnk` icons in both the
    // main browser and quick launcher rely on this broker for resource icons.
    if enabled || cfg!(not(test)) {
        install(cx);
    }
    if USE_SYSTEM.swap(enabled, Ordering::AcqRel) != enabled {
        if let Some(broker) = BROKER.get() {
            broker.invalidate();
            if enabled {
                broker.prime();
            }
        }
        cx.defer(refresh_windows);
    }
}
pub(crate) fn enabled() -> bool {USE_SYSTEM.load(Ordering::Acquire)}
pub(crate) fn available()->bool {BROKER.get().is_some_and(|b|b.available())}
pub(crate) fn begin_shutdown(){if let Some(b)=BROKER.get(){b.begin_shutdown();}}
pub(crate) fn resume_after_shutdown_cancel() {
    if let Some(broker) = BROKER.get() {
        broker.resume();
        if enabled() {
            broker.prime();
        }
    }
}
fn drop_retired(broker: &Broker, cx: &mut App) {
    for image in broker.take_retired() {
        cx.drop_image(image, None);
    }
}
pub(crate) fn release_idle_cache(cx: &mut App) {
    if let Some(broker) = BROKER.get() {
        broker.invalidate();
        drop_retired(broker, cx);
    }
}
pub(crate) fn stop(){if let Some(b)=BROKER.get(){b.stop();}}
pub(crate) fn snapshot()->serde_json::Value {BROKER.get().map_or(serde_json::Value::Null,|b|b.snapshot())}
/// Called after GPUI returns: native extraction/worker waits never block its event loop.
pub(crate) fn finish_background(){
    stop();let stopped=BROKER.get().is_none_or(|b|b.wait_stopped(std::time::Duration::from_secs(3)));
    cache::close_connection();
    crate::record(serde_json::json!({"event":"system_icon_shutdown","confirmed":stopped,"status":snapshot()}));
}

/// The closure does only a bounded cache/queue lookup on the UI thread.
/// Shell, child supervision and BGRA frame construction stay in the broker.
pub(crate) fn icon(name: &str, directory: bool, side: f32, fallback: SharedString) -> Img {
    type_icon(name, directory, side, fallback, None)
}

pub(crate) fn type_icon(name: &str, directory: bool, side: f32, fallback: SharedString, viewport: Option<u64>) -> Img {
    let name = name.to_owned();
    icon_source(side, fallback, viewport,
        move |w| Some(IconKey::for_name(&name, directory, side, w.scale_factor())))
}

pub(crate) fn location(location: fm_platform_windows::system_icons::ShellLocation, side: f32,
    fallback: impl Fn() -> AnyElement + 'static) -> Img {
    icon_source_with_fallback(side, fallback, None,
        move |w| Some(IconKey::for_location(location.clone(), side, w.scale_factor())))
}

pub(crate) fn packaged_app(id: String, side: f32) -> Img {
    icon_source(side, super::bundled_icon_path("application.exe", false), None,
        move |w| IconKey::for_packaged_app(&id, side, w.scale_factor()))
}

pub(crate) fn executable(file: fm_contracts::LocatedFile, stamp: Option<(u64, u64)>, side: f32,
    fallback: SharedString) -> Img {
    icon_source(side, fallback, None,
        move |w| IconKey::for_executable(file.path.clone(), file.id, stamp, side, w.scale_factor()))
}

pub(crate) fn embedded_entry_icon(entry: &fm_contracts::Entry, side: f32, viewport: Option<u64>) -> Option<Img> {
    let shortcut = super::resource_extension(entry)?.eq_ignore_ascii_case("lnk");
    let entry = entry.clone();
    Some(icon_source_with_fallback(side, {
        let name = entry.name.clone();
        move || if shortcut {
            super::file_icon_with_viewport(&name, false, side, viewport).into_any_element()
        } else {
            super::bundled_file_icon(&name, false, side).into_any_element()
        }
    }, viewport, move |w| entry_resource_key(&entry, side, w.scale_factor())))
}

fn entry_resource_key(entry: &fm_contracts::Entry, side: f32, scale: f32) -> Option<IconKey> {
    let ext = super::resource_extension(entry)?;
    let file = &entry.file;
    let stamp = (entry.size, entry.modified_ms);
    if ext.eq_ignore_ascii_case("lnk") {
        IconKey::for_application_shortcut(file.path.clone(), file.id, stamp, side, scale)
    } else if ext.eq_ignore_ascii_case("ico") {
        IconKey::for_icon_file(file.path.clone(), file.id, stamp, side, scale)
    } else {
        IconKey::for_executable(file.path.clone(), file.id, Some(stamp), side, scale)
    }
}

pub(crate) fn viewport_key(row: &fm_contracts::DirectoryRow, side: f32, scale: f32) -> Option<IconKey> {
    row.available.then(|| entry_resource_key(&row.entry, side, scale)).flatten()
        .or_else(|| enabled().then(|| IconKey::for_name(&row.entry.name, row.entry.is_dir, side, scale)))
}

pub(crate) fn prioritize(viewport: u64, keys: Vec<IconKey>, focused: bool) {
    if let Some(broker) = BROKER.get() {
        broker.prioritize(viewport, keys, focused);
    }
}

pub(crate) fn clear_viewport(viewport: u64) {
    prioritize(viewport, Vec::new(), false);
}

/// The quick list lays out all result rows. Defer native icon demand until the
/// icon actually intersects the scroll viewport in prepaint.
pub(crate) fn visible_icon(icon: Img, side: f32) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let visible = bounds.intersect(&window.content_mask().bounds);
            if visible.size.width <= px(0.) || visible.size.height <= px(0.) {
                return None;
            }
            let mut icon = icon.into_any_element();
            icon.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
            Some(icon)
        },
        |_, icon, window, cx| {
            if let Some(mut icon) = icon {
                icon.paint(window, cx);
            }
        },
    ).size(px(side)).flex_shrink_0()
}

fn icon_source(side: f32, fallback: SharedString, viewport: Option<u64>, key: impl Fn(&Window) -> Option<IconKey> + 'static) -> Img {
    icon_source_with_fallback(side, move || super::bundled::icon(fallback.clone(), side).into_any_element(), viewport, key)
}

fn icon_source_with_fallback(side: f32, fallback: impl Fn() -> AnyElement + 'static, viewport: Option<u64>,
    key: impl Fn(&Window) -> Option<IconKey> + 'static) -> Img {
    img(move |window: &mut Window, cx: &mut App| {
        let scrolling = viewport.is_some_and(|owner| crate::views::thumbnails::scrolling(owner, cx));
        match key(window).and_then(|key| BROKER.get().map(|service| {
            if scrolling { service.cached(&key) } else { service.lookup(key, viewport) }
        })) {
            Some(Lookup::Ready(image)) => Some(Ok(image)),
            _ => Some(Err(ImageCacheError::Asset("system-icon-unavailable".into()))),
        }
    })
    .size(px(side))
    .flex_shrink_0()
    .object_fit(ObjectFit::Contain)
    .with_fallback(fallback)
}
