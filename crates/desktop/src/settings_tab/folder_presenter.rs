//! One photo-stack presenter for directory folders and the settings example.
//! Thumbnail-only artwork is derived from the existing FilesMate folder asset.
#[path = "folder_photo.rs"]
pub(crate) mod photo;
#[path = "folder_face.rs"]
mod face;
use crate::{ui_icons, ui_style, views::thumbnail_picture::Picture};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use std::cell::RefCell;

// Six fixed read-only sample positions (1+2+3), never user paths or a growing map.
// The raw embedded assets are shared with GPUI; each position retains one crop.
thread_local! {
    static EXAMPLES: RefCell<[Option<Picture>; 6]> = const { RefCell::new([None,None,None,None,None,None]) };
}

pub(crate) struct FolderThumbnailPresenter;
impl FolderThumbnailPresenter {
    pub fn slot(edge: f32, count: usize, index: usize) -> (f32, f32, f32, f32) {
        photo::card(edge, count, index).bounds()
    }
    pub fn spec(
        edge: f32,
        count: usize,
        index: usize,
        theme: &ThemeSnapshot,
        scale: f32,
    ) -> photo::Spec {
        photo::spec(
            edge,
            count,
            index,
            ui_style::Metrics::new(theme).control_radius,
            photo::frame_color(theme.raised, theme.text),
            scale,
        )
    }
    pub fn example_photo(
        edge: f32,
        count: usize,
        index: usize,
        asset: &'static str,
        theme: &ThemeSnapshot,
    ) -> Img {
        let resource = Resource::Embedded(asset.into());
        let spec = Self::spec(edge, count, index, theme, 1.);
        let position =
            count.clamp(1, 3) * (count.clamp(1, 3) - 1) / 2 + index.min(count.clamp(1, 3) - 1);
        img(move |window: &mut Window, cx: &mut App| {
            let raw = match window.use_asset::<ImgResourceLoader>(&resource, cx) {
                Some(Ok(raw)) => raw,
                Some(Err(error)) => return Some(Err(error)),
                None => return None,
            };
            let mut spec = spec;
            spec.scale = window.scale_factor();
            Some(Ok(EXAMPLES.with(|cache| {
                let mut cache = cache.borrow_mut();
                let slot = &mut cache[position];
                if slot.as_ref().is_none_or(|old| old.raw.id != raw.id) {
                    if let Some(old) = slot.take() {
                        old.retire(window);
                    }
                    *slot = Some(Picture::new(raw));
                }
                slot.as_ref().unwrap().folder_photo(spec, window)
            })))
        })
        .size_full()
        .object_fit(ObjectFit::Contain)
    }
    pub fn render(edge: f32, theme: &ThemeSnapshot, photos: Vec<AnyElement>) -> Div {
        Self::render_with_motion(edge, theme, photos, true)
    }
    /// Settings assets load independently; do not animate an unready demo.
    pub fn render_still(edge: f32, theme: &ThemeSnapshot, photos: Vec<AnyElement>) -> Div {
        Self::render_with_motion(edge, theme, photos, false)
    }
    fn render_with_motion(edge: f32, theme: &ThemeSnapshot, photos: Vec<AnyElement>, animate: bool) -> Div {
        let count = photos.len().min(3);
        if count == 0 {
            return div()
                .relative()
                .size(px(edge))
                .flex_none()
                .child(ui_icons::file_icon("", true, edge));
        }
        // Folder thumbnails use the approved three original pieces, even when
        // ordinary file icons use the native broker. Never synthesize a second
        // pocket from a clipped duplicate of a complete native folder.
        let back = if cfg!(feature = "c-folder-cover-v4") {
            "filesmate/cover-c-deep-rear.svg"
        } else { "filesmate/folder-photo-back.svg" };
        let mut body = div().relative().size(px(edge)).flex_none().overflow_hidden()
            .child(img(back).size(px(edge)));
        // Input order remains the real candidate order. Reverse only the paint
        // order so image zero stays in front of the other two photographs.
        let mut positioned: Vec<_> = photos.into_iter().take(3).enumerate().collect();
        positioned.reverse();
        for (index, photo) in positioned {
            let (x, y, width, height) = Self::slot(edge, count, index);
            body = body.child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(width))
                    .h(px(height))
                    .child(photo),
            );
        }
        if cfg!(feature = "c-folder-cover-v4") {
            return body.child(img("filesmate/cover-c-front.svg").absolute().left_0().top_0()
                .size(px(edge)).object_fit(ObjectFit::Fill));
        }
        let front = img("filesmate/folder-photo-front.svg")
            .absolute().left_0().w(px(edge)).object_fit(ObjectFit::Fill);
        let project = move |front: Img, progress: f32| {
            let face = face::FrontFace::new(edge, progress);
            front.top(px(face.top)).h(px(face.height))
        };
        if !animate || theme.reduce_motion || theme.animation_ms == 0 {
            body.child(project(front, 1.))
        } else {
            body.child(front.with_animation(("folder-thumbnail-front", count),
                Animation::new(ui_style::motion_duration(theme, ui_style::MotionRole::Selection)),
                project))
        }
    }
}
