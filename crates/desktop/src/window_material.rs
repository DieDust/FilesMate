//! Native Windows backdrop materials (Solid / Mica / Acrylic / Frosted Glass / Transparent)
//! and async cached custom background image rendering with Gaussian-approximation blur.
use crate::ui_style;
use fm_contracts::ThemeSnapshot;
use fm_settings::runtime_preferences::{
    BackgroundImageCrop, BackgroundImageFit, WindowMaterialSettings, WindowMaterialStyle,
};
use gpui::{prelude::*, *};
use image::{GenericImageView, ImageDecoder};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::UNIX_EPOCH,
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct WallpaperKey {
    path: PathBuf,
    modified_ns: u128,
    size_bytes: u64,
    blur: u8,
    crop: Option<BackgroundImageCrop>,
}

#[derive(Default)]
struct WallpaperStore {
    requested_key: Option<WallpaperKey>,
    loaded_key: Option<WallpaperKey>,
    image: Option<Arc<RenderImage>>,
    decoding: bool,
    last_error: Option<(WallpaperKey, String)>,
}

static WALLPAPER_STORE: Mutex<WallpaperStore> = Mutex::new(WallpaperStore {
    requested_key: None,
    loaded_key: None,
    image: None,
    decoding: false,
    last_error: None,
});

#[derive(Clone, Copy, PartialEq, Eq)]
struct AppliedBackdrop {
    style: WindowMaterialStyle,
    translucent: bool,
    dark: bool,
    hardware: bool,
    is_primary: bool,
    corner_radius: u8,
    scale: u32,
}

/// Synchronizes GPUI composition appearance and Windows 11 DWM backdrop attributes
/// (Mica / Acrylic / Frosted Glass / Transparent / Solid) with per-window deduplication.
pub(crate) fn sync_window_backdrop(
    window: &mut Window,
    cx: &mut App,
    material: &WindowMaterialSettings,
    opacity: u8,
    theme: &ThemeSnapshot,
    hardware_rendering: bool,
    is_primary: bool,
) {
    let corner_radius = if is_primary && !window.is_maximized() && !window.is_fullscreen() {
        theme.radius.round().clamp(0., 8.) as u8
    } else {
        0
    };
    let key = AppliedBackdrop {
        style: material.style,
        translucent: opacity < 100,
        dark: !ui_style::color_math::light_surface(theme.panel),
        hardware: hardware_rendering,
        is_primary,
        corner_radius,
        scale: window.scale_factor().to_bits(),
    };
    let cached = window.use_keyed_state("filesmate-window-material-backdrop", cx, |_, _| {
        std::cell::Cell::new(None::<AppliedBackdrop>)
    });
    if cached.read(cx).get() == Some(key) {
        return;
    }
    cached.read(cx).set(Some(key));

    let blurred = matches!(
        material.style,
        WindowMaterialStyle::Acrylic | WindowMaterialStyle::FrostedGlass
    );
    let composited = is_primary && window.set_composition_corner_radius(px(f32::from(corner_radius)));
    let rounded = composited && corner_radius > 0;
    // Whole-window DWM backdrops also fill the pixels outside the compositor's corner mask.
    let use_native_material = is_primary && hardware_rendering && key.translucent && !rounded
        && (blurred || material.style == WindowMaterialStyle::Mica);
    let gpui_appearance = match (is_primary, key.translucent, hardware_rendering, blurred) {
        (false, true, true, true) => WindowBackgroundAppearance::Blurred,
        (false, _, _, _) => WindowBackgroundAppearance::Transparent,
        _ => WindowBackgroundAppearance::Opaque,
    };
    ui_style::sync_window_material(window, cx, gpui_appearance);

    #[cfg(windows)]
    if !apply_win32_backdrop(window, key, use_native_material, rounded)
        && use_native_material && blurred
    {
        ui_style::sync_window_material(window, cx, WindowBackgroundAppearance::Blurred);
    }
}

#[cfg(windows)]
fn apply_win32_backdrop(
    window: &Window,
    key: AppliedBackdrop,
    use_native_material: bool,
    rounded: bool,
) -> bool {
    use std::mem::size_of_val;
    use windows::Win32::{
        Foundation::HWND,
        Graphics::Dwm::{
            DWMNCRP_ENABLED, DWMWA_BORDER_COLOR, DWMWA_NCRENDERING_POLICY,
            DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
            DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
            DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW,
            DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
        },
        UI::Controls::MARGINS,
    };
    let hwnd_raw = crate::host_search::native_window_handle(window);
    if hwnd_raw == 0 {
        return false;
    }
    let hwnd = HWND(hwnd_raw as *mut _);
    let dark_val: u32 = u32::from(key.dark);
    let backdrop = match (use_native_material, key.style) {
        (true, WindowMaterialStyle::Mica) => DWMSBT_MAINWINDOW,
        (true, WindowMaterialStyle::Acrylic | WindowMaterialStyle::FrostedGlass) => {
            DWMSBT_TRANSIENTWINDOW
        }
        _ => DWMSBT_NONE,
    };
    // A thin, equal frame gives the system an outline to cast its shadow.
    // Suppress the border color so the frame cannot paint a caption accent.
    let inset = if use_native_material {
        -1
    } else if rounded {
        1
    } else {
        0
    };
    let margins = MARGINS {
        cxLeftWidth: inset, cxRightWidth: inset, cyTopHeight: inset, cyBottomHeight: inset,
    };
    unsafe {
        if key.is_primary {
            let corners = if key.corner_radius > 0 { DWMWCP_ROUND } else { DWMWCP_DONOTROUND };
            let border_none = 0xffff_fffe_u32;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_NCRENDERING_POLICY,
                std::ptr::from_ref(&DWMNCRP_ENABLED).cast(), size_of_val(&DWMNCRP_ENABLED) as u32);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE,
                std::ptr::from_ref(&corners).cast(), size_of_val(&corners) as u32);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR,
                std::ptr::from_ref(&border_none).cast(), size_of_val(&border_none) as u32);
        }
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            std::ptr::from_ref(&dark_val).cast(),
            size_of_val(&dark_val) as u32,
        );
        let frame = DwmExtendFrameIntoClientArea(hwnd, &margins);
        let backdrop = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            std::ptr::from_ref(&backdrop).cast(),
            size_of_val(&backdrop) as u32,
        );
        frame.is_ok() && backdrop.is_ok()
    }
}

/// Returns the cached `RenderImage` for the active custom background image, scheduling
/// an off-UI-thread decode/resize/blur whenever path, mtime, or blur radius changes.
pub(crate) fn wallpaper_image(
    material: &WindowMaterialSettings,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let source = material.background_image.as_deref().and_then(|raw_path| {
        let path = PathBuf::from(raw_path);
        let meta = std::fs::metadata(&path).ok()?;
        meta.is_file().then_some((path, meta))
    });
    let Some((path, meta)) = source else {
        let stale = {
            let mut guard = WALLPAPER_STORE.lock().unwrap_or_else(|e| e.into_inner());
            guard.requested_key = None;
            guard.loaded_key = None;
            guard.last_error = None;
            guard.image.take()
        };
        if let Some(img) = stale {
            cx.drop_image(img, None);
        }
        return None;
    };

    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let key = WallpaperKey {
        path,
        modified_ns,
        size_bytes: meta.len(),
        blur: material.image_blur,
        crop: material.image_crop,
    };

    let (current_image, should_spawn) = {
        let mut guard = WALLPAPER_STORE.lock().unwrap_or_else(|e| e.into_inner());
        guard.requested_key = Some(key.clone());
        if guard.loaded_key.as_ref() == Some(&key) {
            return guard.image.clone();
        }
        // Rapid slider updates replace the pending request while a decode runs.
        let spawn = !guard.decoding
            && guard.last_error.as_ref().is_none_or(|(failed, _)| failed != &key);
        if spawn {
            guard.decoding = true;
        }
        (guard.image.clone(), spawn)
    };

    if should_spawn {
        let spawn_key = key.clone();
        let bg = cx
            .background_executor()
            .spawn(async move { decode_wallpaper(&spawn_key.path, spawn_key.blur, spawn_key.crop) });
        cx.spawn(async move |cx| {
            let decoded = bg.await;
            let _ = cx.update(|cx| {
                let mut stale = None;
                {
                    let mut guard = WALLPAPER_STORE.lock().unwrap_or_else(|e| e.into_inner());
                    guard.decoding = false;
                    if guard.requested_key.as_ref() == Some(&key) {
                        match decoded {
                            Ok(pixels) => {
                                let img = crate::preview_window::render_image(pixels);
                                stale = guard.image.replace(img);
                                guard.loaded_key = Some(key);
                                guard.last_error = None;
                            }
                            Err(err) => {
                                guard.last_error = Some((key, err));
                            }
                        }
                    }
                }
                if let Some(old) = stale {
                    cx.drop_image(old, None);
                }
                cx.refresh_windows();
            });
        })
        .detach();
    }

    current_image
}

pub(crate) fn wallpaper_error_for(path: &str) -> Option<String> {
    let guard = WALLPAPER_STORE.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .last_error
        .as_ref()
        .filter(|(key, _)| key.path.to_string_lossy().eq_ignore_ascii_case(path))
        .map(|(_, msg)| msg.clone())
}

/// Renders the layered background behind window content:
/// Layer 1: Base theme canvas (prevents desktop bleed when Solid 100% + wallpaper)
/// Layer 2: Optional custom background image with opacity + fit
/// Layer 3: Brightness / dimming veil (-50..+50)
/// Layer 4: Frosted glass specular top-to-bottom sheen (FrostedGlass)
pub(crate) fn render_backdrop_layers(
    material: &WindowMaterialSettings,
    window_opacity: u8,
    theme: &ThemeSnapshot,
    cx: &mut App,
) -> Option<AnyElement> {
    let wallpaper = wallpaper_image(material, cx);
    let has_wallpaper = wallpaper.is_some() && material.image_opacity > 0;
    let is_frosted = material.style == WindowMaterialStyle::FrostedGlass;
    let is_mica = material.style == WindowMaterialStyle::Mica;
    let is_acrylic = material.style == WindowMaterialStyle::Acrylic;

    if !has_wallpaper && !is_frosted && !is_mica && !is_acrylic {
        return None;
    }

    let dark = !ui_style::color_math::light_surface(theme.panel);
    let base_alpha = (window_opacity as f32 / 100.0).clamp(0.15, 1.0);
    let mut layer = div().absolute().inset_0().overflow_hidden();

    // Base fill beneath wallpaper so Solid 100% + wallpaper stays opaque against the desktop,
    // while lower opacity lets DWM Acrylic / Frosted / Transparent show smoothly behind it.
    if has_wallpaper {
        let mut base_color: Hsla = rgb(theme.canvas).into();
        base_color.a = base_alpha;
        layer = layer.bg(base_color);

        if let Some(image) = wallpaper {
            let fit = match material.image_fit {
                BackgroundImageFit::Cover => ObjectFit::Cover,
                BackgroundImageFit::Contain => ObjectFit::Contain,
            };
            let img_alpha = ((material.image_opacity as f32 / 100.0) * (0.35 + 0.65 * base_alpha))
                .clamp(0.0, 1.0);
            layer = layer.child(
                img(image)
                    .size_full()
                    .object_fit(fit)
                    .opacity(img_alpha),
            );
        }

        if material.image_brightness != 0 {
            let strength = (material.image_brightness.unsigned_abs() as f32 / 50.0).clamp(0.0, 1.0);
            let veil = if material.image_brightness < 0 {
                rgba((0x0000_0000) | ((strength * 0.68 * 255.0).round() as u32))
            } else {
                rgba((0xffff_ff00) | ((strength * 0.58 * 255.0).round() as u32))
            };
            layer = layer.child(div().absolute().inset_0().bg(veil));
        }
    }

    if is_frosted {
        // Luminous satin sheen characteristic of frosted glass
        let (top_alpha, bottom_alpha, frost_rgb) = if dark {
            (0.14_f32, 0.04_f32, 0xe8f1ff_u32)
        } else {
            (0.36_f32, 0.16_f32, 0xffffff_u32)
        };
        let mut top_c: Hsla = rgb(frost_rgb).into();
        top_c.a = top_alpha;
        let mut bot_c: Hsla = rgb(frost_rgb).into();
        bot_c.a = bottom_alpha;
        layer = layer.child(
            div().absolute().inset_0().bg(linear_gradient(
                155.,
                linear_color_stop(top_c, 0.),
                linear_color_stop(bot_c, 1.),
            )),
        );
    } else if (is_mica || is_acrylic) && !has_wallpaper {
        let color = if is_acrylic {
            ui_style::blend(theme.accent, theme.canvas, if dark { 0.52 } else { 0.40 })
        } else {
            ui_style::blend(theme.accent, theme.canvas, 0.12)
        };
        let mut top: Hsla = rgb(color).into();
        top.a = if is_acrylic { 0.36 } else { 0.17 };
        let mut bottom: Hsla = rgb(theme.canvas).into();
        bottom.a = if is_acrylic { 0.11 } else { 0.06 };
        layer = layer.child(div().absolute().inset_0().bg(linear_gradient(
            155.,
            linear_color_stop(top, 0.),
            linear_color_stop(bottom, 1.),
        )));
    }

    Some(layer.into_any_element())
}

const MAX_DECODE_BYTES: u64 = 256 * 1024 * 1024;
const EDITOR_PREVIEW_EDGE: u32 = 1024;
static IMAGE_DECODE: Mutex<()> = Mutex::new(());

pub(crate) fn decode_wallpaper_editor(path: &Path) -> Result<fm_application::PreviewPixels, String> {
    let pixels = load_wallpaper_pixels(path, EDITOR_PREVIEW_EDGE, None)?;
    Ok(into_bgra(pixels))
}

fn load_wallpaper_pixels(
    path: &Path,
    max_edge: u32,
    crop: Option<BackgroundImageCrop>,
) -> Result<image::RgbaImage, String> {
    // The preview and window share this decode slot. Only the bounded output
    // texture survives once the decoder and source bitmap have been dropped.
    let _decode = IMAGE_DECODE.lock().unwrap_or_else(|e| e.into_inner());
    let mut reader = image::ImageReader::open(path)
        .map_err(|e| fm_settings::localization::format("无法打开图片: {e}", &[("e", e.to_string())]))?
        .with_guessed_format()
        .map_err(|e| fm_settings::localization::format("无法识别图片格式: {e}", &[("e", e.to_string())]))?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(|e| fm_settings::localization::format("图片解码失败: {e}", &[("e", e.to_string())]))?;
    if decoder.total_bytes() == 0 || decoder.total_bytes() > MAX_DECODE_BYTES {
        return Err("图片尺寸超出预览限制。".into());
    }
    let source = image::DynamicImage::from_decoder(decoder).map_err(|e| fm_settings::localization::format("图片解码失败: {e}", &[("e", e.to_string())]))?;
    let (width, height) = source.dimensions();
    let (x, y, crop_width, crop_height, turns) = source_crop(width, height, crop);
    let longest = crop_width.max(crop_height);
    let (out_width, out_height) = if longest > max_edge {
        let scaled = |axis: u32| (u64::from(axis) * u64::from(max_edge) / u64::from(longest)).max(1) as u32;
        (scaled(crop_width), scaled(crop_height))
    } else {
        (crop_width, crop_height)
    };

    let pixels = if (crop_width, crop_height) == (width, height) && (out_width, out_height) == (width, height) {
        source.into_rgba8()
    } else {
        let region = source.view(x, y, crop_width, crop_height);
        // Resample directly into the destination texture. A separable resize
        // also allocates an intermediate row pass at the source image width.
        let bounded = image::imageops::thumbnail(&*region, out_width, out_height);
        drop(source);
        bounded
    };
    Ok(match turns {
        1 => image::imageops::rotate90(&pixels),
        2 => image::imageops::rotate180(&pixels),
        3 => image::imageops::rotate270(&pixels),
        _ => pixels,
    })
}

fn source_crop(width: u32, height: u32, crop: Option<BackgroundImageCrop>) -> (u32, u32, u32, u32, u8) {
    let Some(crop) = crop else { return (0, 0, width, height, 0); };
    let scale = u32::from(BackgroundImageCrop::SCALE);
    let [x, y, w, h] = crop.region.map(u32::from);
    let (source_x, source_y, source_w, source_h) = match crop.quarter_turns {
        1 => (y, scale - x - w, h, w),
        2 => (scale - x - w, scale - y - h, w, h),
        3 => (scale - y - h, x, h, w),
        _ => (x, y, w, h),
    };
    let to_pixels = |part: u32, full: u32| (u64::from(part) * u64::from(full) / u64::from(scale)) as u32;
    let left = to_pixels(source_x, width).min(width - 1);
    let top = to_pixels(source_y, height).min(height - 1);
    let right = to_pixels(source_x + source_w, width).max(left + 1);
    let bottom = to_pixels(source_y + source_h, height).max(top + 1);
    (left, top, right - left, bottom - top, crop.quarter_turns)
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn wallpaper_crop_tracks_the_rotated_preview() {
    let source = image::RgbaImage::from_fn(12, 8, |x, y| image::Rgba([x as u8, y as u8, 0, 255]));
    let rotate = |image: &image::RgbaImage, turns| match turns {
        1 => image::imageops::rotate90(image),
        2 => image::imageops::rotate180(image),
        3 => image::imageops::rotate270(image),
        _ => image.clone(),
    };
    for turns in 0..4 {
        let crop = BackgroundImageCrop { quarter_turns: turns, region: [2500, 0, 5000, 7500] };
        let (x, y, w, h, _) = source_crop(12, 8, Some(crop));
        let actual = rotate(&source.view(x, y, w, h).to_image(), turns);
        let rotated = rotate(&source, turns);
        let expected = rotated.view(rotated.width() / 4, 0, rotated.width() / 2, rotated.height() * 3 / 4).to_image();
        assert_eq!(actual, expected);
    }
}

fn decode_wallpaper(
    path: &Path,
    blur_pct: u8,
    crop: Option<BackgroundImageCrop>,
) -> Result<fm_application::PreviewPixels, String> {
    let max_edge = if blur_pct > 0 { 1280 } else { 1920 };
    let mut rgba = load_wallpaper_pixels(path, max_edge, crop)?;
    let (width, height) = rgba.dimensions();

    if blur_pct > 0 {
        let radius = ((blur_pct as f32 / 100.0) * 26.0).round() as usize;
        if radius > 0 {
            box_blur_rgba(rgba.as_mut(), width as usize, height as usize, radius.min(28));
        }
    }
    Ok(into_bgra(rgba))
}

fn into_bgra(rgba: image::RgbaImage) -> fm_application::PreviewPixels {
    let (width, height) = rgba.dimensions();
    let mut bgra = rgba.into_raw();
    for pixel in bgra.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    fm_application::PreviewPixels { width, height, bgra }
}

/// Fast O(W*H) 3-pass separable box blur approximating a true Gaussian kernel.
fn box_blur_rgba(buf: &mut [u8], width: usize, height: usize, radius: usize) {
    if radius == 0 || width == 0 || height == 0 {
        return;
    }
    let mut scratch = vec![0u8; buf.len()];
    let r = radius.min(width.max(height).saturating_sub(1));
    if r == 0 {
        return;
    }
    for _ in 0..3 {
        box_blur_h(buf, &mut scratch, width, height, r);
        box_blur_v(&scratch, buf, width, height, r);
    }
}

fn box_blur_h(src: &[u8], dst: &mut [u8], width: usize, height: usize, r: usize) {
    let div = (2 * r + 1) as u32;
    let w_max = width - 1;
    for y in 0..height {
        let row = y * width * 4;
        let mut sr = 0u32;
        let mut sg = 0u32;
        let mut sb = 0u32;
        let mut sa = 0u32;

        let first = row;
        sr += (r as u32 + 1) * src[first] as u32;
        sg += (r as u32 + 1) * src[first + 1] as u32;
        sb += (r as u32 + 1) * src[first + 2] as u32;
        sa += (r as u32 + 1) * src[first + 3] as u32;
        for i in 1..=r {
            let idx = row + i.min(w_max) * 4;
            sr += src[idx] as u32;
            sg += src[idx + 1] as u32;
            sb += src[idx + 2] as u32;
            sa += src[idx + 3] as u32;
        }

        for x in 0..width {
            let out = row + x * 4;
            dst[out] = (sr / div) as u8;
            dst[out + 1] = (sg / div) as u8;
            dst[out + 2] = (sb / div) as u8;
            dst[out + 3] = (sa / div) as u8;

            let add_idx = row + (x + r + 1).min(w_max) * 4;
            let sub_idx = row + x.saturating_sub(r) * 4;
            sr = sr + src[add_idx] as u32 - src[sub_idx] as u32;
            sg = sg + src[add_idx + 1] as u32 - src[sub_idx + 1] as u32;
            sb = sb + src[add_idx + 2] as u32 - src[sub_idx + 2] as u32;
            sa = sa + src[add_idx + 3] as u32 - src[sub_idx + 3] as u32;
        }
    }
}

fn box_blur_v(src: &[u8], dst: &mut [u8], width: usize, height: usize, r: usize) {
    let div = (2 * r + 1) as u32;
    let h_max = height - 1;
    let stride = width * 4;
    for x in 0..width {
        let col = x * 4;
        let mut sr = 0u32;
        let mut sg = 0u32;
        let mut sb = 0u32;
        let mut sa = 0u32;

        sr += (r as u32 + 1) * src[col] as u32;
        sg += (r as u32 + 1) * src[col + 1] as u32;
        sb += (r as u32 + 1) * src[col + 2] as u32;
        sa += (r as u32 + 1) * src[col + 3] as u32;
        for i in 1..=r {
            let idx = i.min(h_max) * stride + col;
            sr += src[idx] as u32;
            sg += src[idx + 1] as u32;
            sb += src[idx + 2] as u32;
            sa += src[idx + 3] as u32;
        }

        for y in 0..height {
            let out = y * stride + col;
            dst[out] = (sr / div) as u8;
            dst[out + 1] = (sg / div) as u8;
            dst[out + 2] = (sb / div) as u8;
            dst[out + 3] = (sa / div) as u8;

            let add_idx = (y + r + 1).min(h_max) * stride + col;
            let sub_idx = y.saturating_sub(r) * stride + col;
            sr = sr + src[add_idx] as u32 - src[sub_idx] as u32;
            sg = sg + src[add_idx + 1] as u32 - src[sub_idx + 1] as u32;
            sb = sb + src[add_idx + 2] as u32 - src[sub_idx + 2] as u32;
            sa = sa + src[add_idx + 3] as u32 - src[sub_idx + 3] as u32;
        }
    }
}
