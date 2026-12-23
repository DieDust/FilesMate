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

fn visible(icon: &MenuIcon) -> bool {
    icon.valid() && icon.bgra.chunks_exact(4).any(|pixel| pixel[3] != 0)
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

pub(crate) fn observed(snapshot: &Snapshot, prefs: &Preferences, candidates: &[&fm_platform_windows::shell_menu::Item]) -> BTreeMap<String, String> {
    let known = prefs.extensions.get(KEY).and_then(serde_json::Value::as_object);
    let mut found = BTreeMap::new();
    for item in candidates {
        let Some(icon) = item.icon.as_ref().filter(|icon| visible(icon) && icon.width <= 24 && icon.height <= 24) else { continue; };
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

use gpui::{App, RenderImage, Window};
use std::{cell::RefCell, collections::VecDeque, sync::Arc};

const MAX_IMAGES: usize = 192;
const MAX_PIXELS_BYTES: usize = 256 * 1024;

struct Artwork {
    width: u32,
    height: u32,
    image: Arc<RenderImage>,
}

/// Content identity only. The cache must never supply a verb, command ID,
/// filename, enabled state or diagnostic from a previous selection.
#[derive(Default)]
pub(crate) struct ArtworkCache {
    icons: RefCell<ArtworkList>,
}

#[derive(Default)]
struct ArtworkList {
    entries: VecDeque<Artwork>,
    bytes: usize,
}

impl ArtworkList {
    fn get(&mut self, icon: &MenuIcon) -> Option<Arc<RenderImage>> {
        if !visible(icon) {
            return None;
        }
        let entry = if let Some(index) = self.entries.iter().position(|item| {
            item.width == icon.width
                && item.height == icon.height
                && item.image.as_bytes(0) == Some(icon.bgra.as_slice())
        }) {
            self.entries.remove(index)?
        } else {
            let image = crate::preview_window::render_image(fm_application::PreviewPixels {
                width: icon.width,
                height: icon.height,
                bgra: icon.bgra.clone(),
            });
            self.bytes += icon.bgra.len();
            Artwork {
                width: icon.width,
                height: icon.height,
                image,
            }
        };
        let result = entry.image.clone();
        self.entries.push_front(entry);
        Some(result)
    }

    fn trim(&mut self, mut retire: impl FnMut(Arc<RenderImage>)) {
        while self.entries.len() > MAX_IMAGES || self.bytes > MAX_PIXELS_BYTES {
            // Never remove a tile in use by a visible row. A live inventory
            // has its own protocol limits. Retry on the next browser frame.
            let Some(index) = self
                .entries
                .iter()
                .rposition(|e| Arc::strong_count(&e.image) == 1)
            else {
                break;
            };
            let Some(e) = self.entries.remove(index) else {
                break;
            };
            self.bytes -= (e.width * e.height * 4) as usize;
            retire(e.image);
        }
    }
}
impl ArtworkCache {
    pub(crate) fn image(&self, icon: &MenuIcon) -> Option<Arc<RenderImage>> {
        self.icons.borrow_mut().get(icon)
    }

    pub(crate) fn saved(&self, prefs: &Preferences, key: &str) -> Option<Arc<RenderImage>> {
        let label = caption(key.strip_prefix("shell:")?);
        let icon = decode(prefs.extensions.get(KEY)?.get(label)?.as_str()?)?;
        self.image(&icon)
    }

    pub(crate) fn trim(&mut self, window: &mut Window) {
        self.icons.get_mut().trim(|image| {
            let _ = window.drop_image(image);
        });
    }

    pub(crate) fn clear(&mut self, cx: &mut App) {
        let list = std::mem::take(self.icons.get_mut());
        if !list.entries.is_empty() {
            cx.defer(move |cx| {
                for e in list.entries {
                    cx.drop_image(e.image, None);
                }
            });
        }
    }

    pub(super) fn render(&self, prefs: &Preferences, key: &str, side: f32) -> Option<AnyElement> {
        Some(
            img(self.saved(prefs, key)?)
                .size(px(side))
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod artwork_tests {
    use super::*;
    fn tile(i: u32, n: u32) -> MenuIcon {
        let mut bgra = vec![255; (n * n * 4) as usize];
        bgra[..3].copy_from_slice(&i.to_le_bytes()[..3]);
        MenuIcon {
            width: n,
            height: n,
            bgra,
        }
    }
    #[test]
    fn empty_or_malformed_artwork_does_not_create_a_blank_tile() {
        let cache = ArtworkCache::default();
        for bgra in [vec![0, 0, 255, 0], vec![], vec![255; 3]] {
            assert!(cache.image(&MenuIcon { width: 1, height: 1, bgra }).is_none());
        }
        assert!(cache.icons.borrow().entries.is_empty());
    }
    #[test]
    fn identical_pixels_share_a_texture_until_the_bytes_or_shape_change() {
        let c = ArtworkCache::default();
        let x = tile(1, 2);
        let y = c.image(&x).unwrap();
        assert!(Arc::ptr_eq(
            &y,
            &c.image(&decode(&encode(&x)).unwrap()).unwrap()
        ));
        assert!(!Arc::ptr_eq(&y, &c.image(&tile(2, 2)).unwrap()));
        assert!(!Arc::ptr_eq(
            &y,
            &c.image(&MenuIcon {
                width: 1,
                height: 4,
                bgra: x.bgra.clone()
            })
            .unwrap()
        ));
        assert!(
            c.image(&MenuIcon {
                width: 0,
                height: 4,
                bgra: x.bgra
            })
            .is_none()
        );
    }
    #[test]
    fn bounded_content_cache_releases_only_unreferenced_tiles() {
        for n in [1, 48] {
            let mut list = ArtworkList::default();
            let held = list.get(&tile(0, n)).unwrap();
            for i in 1..=240 {
                list.get(&tile(i, n)).unwrap();
            }
            let mut retired = 0;
            list.trim(|image| {
                assert!(!Arc::ptr_eq(&image, &held));
                retired += 1;
            });
            assert!(list.entries.len() <= MAX_IMAGES && list.bytes <= MAX_PIXELS_BYTES);
            assert_eq!(list.entries.len() + retired, 241);
            assert_eq!(list.entries.len() * (n * n * 4) as usize, list.bytes);
            assert!(Arc::ptr_eq(&held, &list.get(&tile(0, n)).unwrap()));
        }
    }
}
