//! One derived crop OR framed photo per decoded image. Replacing either retires
//! its atlas entry; the existing two-buffer reservation still covers retained bytes.
use crate::settings_tab::folder_presenter::photo;
use gpui::{RenderImage, Window};
use std::{cell::RefCell, rc::Rc, sync::Arc};
#[derive(Clone, Copy, PartialEq, Eq)]
enum Key {
    Cover(u32),
    Photo(photo::Key),
    #[cfg(feature = "c-folder-cover-v4")]
    CoverV4(super::c_folder_cover::Spec),
}
#[derive(Clone)]
pub struct Picture {
    pub raw: Arc<RenderImage>,
    crop: Rc<RefCell<Option<(Key, Arc<RenderImage>)>>>,
    #[cfg(feature = "c-folder-cover-v4")]
    v4_unusable: Rc<std::cell::Cell<Option<super::c_folder_cover::Spec>>>,
}
impl Picture {
    pub fn new(raw: Arc<RenderImage>) -> Self {
        Self {
            raw,
            crop: Rc::new(RefCell::new(None)),
            #[cfg(feature = "c-folder-cover-v4")]
            v4_unusable: Rc::new(std::cell::Cell::new(None)),
        }
    }
    pub fn cover(&self, ratio: f32, window: &mut Window) -> Arc<RenderImage> {
        let key = Key::Cover(ratio.to_bits());
        if let Some((old, image)) = &*self.crop.borrow() {
            if *old == key {
                return image.clone();
            }
        }
        if let Some((_, old)) = self.crop.borrow_mut().take() {
            let _ = window.drop_image(old);
        }
        let size = self.raw.size(0);
        let Some((w, h, bytes)) = super::thumbnail_crop::center(
            size.width.0 as u32,
            size.height.0 as u32,
            self.raw.as_bytes(0).unwrap_or_default(),
            ratio,
        ) else {
            return self.raw.clone();
        };
        let Some(buffer) = image::RgbaImage::from_raw(w, h, bytes) else {
            return self.raw.clone();
        };
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        *self.crop.borrow_mut() = Some((key, image.clone()));
        image
    }
    pub fn folder_photo(&self, spec: photo::Spec, window: &mut Window) -> Arc<RenderImage> {
        let key = Key::Photo(spec.key());
        if let Some((old, image)) = &*self.crop.borrow() {
            if *old == key {
                return image.clone();
            }
        }
        if let Some((_, old)) = self.crop.borrow_mut().take() {
            let _ = window.drop_image(old);
        }
        let size = self.raw.size(0);
        let Some((w, h, bytes)) = photo::raster(
            size.width.0 as u32,
            size.height.0 as u32,
            self.raw.as_bytes(0).unwrap_or_default(),
            spec,
        ) else {
            return self.raw.clone();
        };
        let Some(buffer) = image::RgbaImage::from_raw(w, h, bytes) else {
            return self.raw.clone();
        };
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        *self.crop.borrow_mut() = Some((key, image.clone()));
        image
    }
    #[cfg(feature = "c-folder-cover-v4")]
    pub(super) fn folder_cover_v4(
        &self,
        spec: super::c_folder_cover::Spec,
        window: &mut Window,
    ) -> Option<Arc<RenderImage>> {
        let key = Key::CoverV4(spec);
        if self.v4_unusable.get() == Some(spec) {
            return None;
        }
        if let Some((old, image)) = &*self.crop.borrow() {
            if *old == key {
                return Some(image.clone());
            }
        }
        // Avoid sharing a derivative across layout/slot/DPI; the existing
        // raw+one-crop memory reservation/atlas retirement still applies.
        if let Some((_, old)) = self.crop.borrow_mut().take() {
            let _ = window.drop_image(old);
        }
        let size = self.raw.size(0);
        let raster = self.raw.as_bytes(0).and_then(|bytes| {
            super::c_folder_cover::raster(size.width.0 as u32, size.height.0 as u32, bytes, spec)
        });
        let Some(frame) = raster.and_then(|r| image::RgbaImage::from_raw(r.w, r.h, r.bgra)) else {
            self.v4_unusable.set(Some(spec));
            return None;
        };
        self.v4_unusable.set(None);
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(frame)]));
        *self.crop.borrow_mut() = Some((key, image.clone()));
        Some(image)
    }

    pub fn retire(&self, window: &mut Window) {
        let _ = window.drop_image(self.raw.clone());
        if let Some((_, image)) = self.crop.borrow_mut().take() {
            let _ = window.drop_image(image);
        }
    }

    pub fn retire_globally(self, cx: &mut gpui::App) {
        cx.drop_image(self.raw, None);
        if let Some((_, image)) = self.crop.borrow_mut().take() {
            cx.drop_image(image, None);
        }
    }
}
