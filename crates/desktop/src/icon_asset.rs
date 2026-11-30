//! Icon-only decode adapter. Existing embedded SVG artwork and GPUI stay untouched.
use gpui::{prelude::*, *};
use std::{future::Future, sync::Arc};

struct IconAsset;
impl Asset for IconAsset {
    type Source = (SharedString, u16);
    type Output = Result<Arc<RenderImage>, ImageCacheError>;
    fn load((path, edge): Self::Source, cx: &mut App) -> impl Future<Output=Self::Output> + Send + 'static {
        let decoded = ImageAssetLoader::load(Resource::Embedded(path), cx);
        async move {
            let original = decoded.await?;
            let size = original.size(0);
            let Some((w,h,pixels)) = original.as_bytes(0).and_then(|bytes| super::frame::prepare(
                bytes, u32::from(size.width) as usize, u32::from(size.height) as usize, edge as usize,
            )) else { return Ok(original); };
            let buffer = image::RgbaImage::from_raw(w as u32,h as u32,pixels)
                .ok_or_else(|| ImageCacheError::Asset("Invalid prepared icon frame".into()))?;
            Ok(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
        }
    }
}

pub(super) fn icon(path: SharedString, side: f32) -> Img {
    let fallback = path.clone();
    img(move |window: &mut Window, cx: &mut App| {
        // Keep the existing nine physical-size buckets, bounding asset cache keys.
        let key = fm_platform_windows::system_icons::IconKey::for_name("", true, side, window.scale_factor());
        window.use_asset::<IconAsset>(&(path.clone(),key.pixels),cx)
    })
    .size(px(side)).flex_shrink_0().object_fit(ObjectFit::Contain)
    .with_fallback(move || img(fallback.clone()).size(px(side)).object_fit(ObjectFit::Contain).into_any_element())
}
