use crate::{DevicePixels, Pixels, Result, SharedString, Size, size};
use smallvec::SmallVec;

use image::{Delay, Frame};
use std::{
    borrow::Cow,
    fmt,
    hash::Hash,
    sync::{Arc, atomic::{AtomicUsize, Ordering::SeqCst}},
};

/// A source of assets for this app to use.
pub trait AssetSource: 'static + Send + Sync {
    /// Load the given asset from the source path.
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>>;

    /// List the assets at the given path.
    fn list(&self, path: &str) -> Result<Vec<SharedString>>;
}

impl AssetSource for () {
    fn load(&self, _path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(None)
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

/// A unique identifier for the image cache
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ImageId(pub usize);

#[derive(PartialEq, Eq, Hash, Clone)]
pub(crate) struct RenderImageParams {
    pub(crate) image_id: ImageId,
    pub(crate) frame_index: usize,
}

/// A cached and processed image, in BGRA format
pub struct RenderImage {
    /// The ID associated with this image
    pub id: ImageId,
    /// The scale factor of this image on render.
    pub(crate) scale_factor: f32,
    data: ImageData,
}

enum ImageData {
    Frames(SmallVec<[Frame; 1]>),
    Shared {
        width: u32,
        height: u32,
        bytes: Arc<dyn AsRef<[u8]> + Send + Sync>,
    },
}

impl PartialEq for RenderImage {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for RenderImage {}

impl RenderImage {
    /// Create a new image from the given data.
    pub fn new(data: impl Into<SmallVec<[Frame; 1]>>) -> Self {
        Self::from_data(ImageData::Frames(data.into()))
    }

    /// Render a static BGRA image without copying an already shared pixel buffer.
    pub fn from_shared_bgra(width: u32, height: u32, bytes: Arc<dyn AsRef<[u8]> + Send + Sync>) -> Option<Self> {
        let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        if expected == 0 || width > i32::MAX as u32 || height > i32::MAX as u32
            || bytes.as_ref().as_ref().len() != expected
        {
            return None;
        }
        Some(Self::from_data(ImageData::Shared { width, height, bytes }))
    }

    fn from_data(data: ImageData) -> Self {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

        Self {
            id: ImageId(NEXT_ID.fetch_add(1, SeqCst)),
            scale_factor: 1.0,
            data,
        }
    }

    /// Convert this image into a byte slice.
    pub fn as_bytes(&self, frame_index: usize) -> Option<&[u8]> {
        match &self.data {
            ImageData::Frames(frames) => frames.get(frame_index).map(|frame| frame.buffer().as_raw().as_slice()),
            ImageData::Shared { bytes, .. } => (frame_index == 0).then(|| bytes.as_ref().as_ref()),
        }
    }

    /// Get the size of this image, in pixels.
    pub fn size(&self, frame_index: usize) -> Size<DevicePixels> {
        let (width, height) = match &self.data {
            ImageData::Frames(frames) => frames[frame_index].buffer().dimensions(),
            ImageData::Shared { width, height, .. } => {
                assert_eq!(frame_index, 0, "static image frame index out of bounds");
                (*width, *height)
            }
        };
        size(width.into(), height.into())
    }

    /// Get the size of this image, in pixels for display, adjusted for the scale factor.
    pub(crate) fn render_size(&self, frame_index: usize) -> Size<Pixels> {
        self.size(frame_index)
            .map(|v| (v.0 as f32 / self.scale_factor).into())
    }

    /// Get the delay of this frame from the previous
    pub fn delay(&self, frame_index: usize) -> Delay {
        match &self.data {
            ImageData::Frames(frames) => frames[frame_index].delay(),
            ImageData::Shared { .. } => {
                assert_eq!(frame_index, 0, "static image frame index out of bounds");
                Delay::from_numer_denom_ms(0, 1)
            }
        }
    }

    /// Get the number of frames for this image.
    pub fn frame_count(&self) -> usize {
        match &self.data {
            ImageData::Frames(frames) => frames.len(),
            ImageData::Shared { .. } => 1,
        }
    }
}

impl fmt::Debug for RenderImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageData")
            .field("id", &self.id)
            .field("size", &self.size(0))
            .finish()
    }
}
