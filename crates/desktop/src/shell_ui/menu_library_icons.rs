//! Bounded artwork retained from an accepted Windows menu snapshot.
use fm_platform_windows::shell_menu::{MenuIcon, Snapshot};
use fm_settings::Preferences;
use gpui::{prelude::*, AnyElement, ObjectFit, img, px};
use std::{collections::BTreeMap, fmt::Write};

pub(crate) const KEY: &str = "shell_menu_icons_v1";
const LIMIT: usize = 128 * 1024;

fn caption(label: &str) -> String {
    label.split('\t').next().unwrap_or_default().replace('&', "").trim().to_lowercase()
}

fn encode(icon: &MenuIcon) -> String {
    let mut pixels = format!("{}x{}:", icon.width, icon.height);
    for pixel in &icon.bgra {
        let _ = write!(pixels, "{pixel:02x}");
    }
    pixels
}

fn decode(value: &str) -> Option<MenuIcon> {
    let (size, pixels) = value.split_once(':')?;
    let (w, h) = size.split_once('x')?;
    let (width, height): (u32, u32) = (w.parse().ok()?, h.parse().ok()?);
    if !(1..=24).contains(&width) || !(1..=24).contains(&height)
        || pixels.len() != (width * height * 8) as usize {
        return None;
    }
    let bgra = pixels.as_bytes().chunks_exact(2).map(|pair|
        u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    Some(MenuIcon {width, height, bgra})
}

pub(crate) fn observed(snapshot: &Snapshot, prefs: &Preferences) -> BTreeMap<String, String> {
    let known = prefs.extensions.get(KEY).and_then(serde_json::Value::as_object);
    let mut found = BTreeMap::new();
    for item in &snapshot.items {
        let Some(icon) = item.icon.as_ref().filter(|icon| icon.valid() && icon.width <= 24 && icon.height <= 24) else { continue; };
        let label = caption(&item.label);
        if label.is_empty() || label.len() > 256 { continue; }
        let add = |found: &mut BTreeMap<_, _>, label: String| {
            if !known.is_some_and(|icons| icons.contains_key(&label)) {
                found.entry(label).or_insert_with(|| encode(icon));
            }
        };
        add(&mut found, label);
        if snapshot.registered_verbs.get(&item.label).is_some_and(|verb| {
            let verb = verb.to_ascii_lowercase();
            (verb.starts_with("snowshot.file.") || verb.starts_with("snowshotmini.file."))
                && (verb.ends_with(".edit_images") || verb.ends_with(".pin_to_screen_and_annotate"))
        }) {
            for label in ["使用 Snow Shot 编辑", "使用 Snow Shot 編輯", "Edit with Snow Shot"] {
                add(&mut found, caption(label));
            }
        }
    }
    found
}

pub(crate) fn remember(prefs: &mut Preferences, found: BTreeMap<String, String>) {
    if found.is_empty() { return; }
    let saved = prefs.extensions.entry(KEY.to_owned()).or_insert_with(|| serde_json::json!({}));
    let Some(saved) = saved.as_object_mut() else { return; };
    let mut size = saved.values().filter_map(|v| v.as_str()).map(str::len).sum::<usize>();
    for (label, pixels) in found {
        if size + pixels.len() > LIMIT || saved.len() >= 128 { break; }
        if !saved.contains_key(&label) {
            size += pixels.len();
            saved.insert(label, pixels.into());
        }
    }
}

pub(crate) fn has_space(prefs: &Preferences) -> bool {
    let Some(saved) = prefs.extensions.get(KEY).and_then(serde_json::Value::as_object) else { return true; };
    saved.len() < 128 && saved.values().filter_map(|v| v.as_str()).map(str::len).sum::<usize>() + 24 * 24 * 8 < LIMIT
}

pub(crate) fn image(prefs: &Preferences, key: &str) -> Option<std::sync::Arc<gpui::RenderImage>> {
    let label = caption(key.strip_prefix("shell:")?);
    let icon = decode(prefs.extensions.get(KEY)?.get(label)?.as_str()?)?;
    let pixels = fm_application::PreviewPixels { width: icon.width, height: icon.height, bgra: icon.bgra };
    Some(crate::preview_window::render_image(pixels))
}

pub(super) fn render(prefs: &Preferences, key: &str, side: f32) -> Option<AnyElement> {
    Some(img(image(prefs, key)?).size(px(side)).object_fit(ObjectFit::Contain).into_any_element())
}
