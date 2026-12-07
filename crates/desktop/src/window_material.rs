//! Native Windows backdrop materials (Solid / Mica / Acrylic / Frosted Glass / Transparent)
//! and async cached custom background image rendering with Gaussian-approximation blur.
use crate::ui_style;
use fm_contracts::ThemeSnapshot;
use fm_settings::runtime_preferences::{
    BackgroundImageFit, WindowMaterialSettings, WindowMaterialStyle,
};
use gpui::{prelude::*, *};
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
}

#[derive(Default)]
struct WallpaperStore {
    loaded_key: Option<WallpaperKey>,
    image: Option<Arc<RenderImage>>,
    inflight_key: Option<WallpaperKey>,
    last_error: Option<(PathBuf, String)>,
}

static WALLPAPER_STORE: Mutex<WallpaperStore> = Mutex::new(WallpaperStore {
    loaded_key: None,
    image: None,
    inflight_key: None,
    last_error: None,
});

#[derive(Clone, Copy, PartialEq, Eq)]
struct AppliedBackdrop {
    style: WindowMaterialStyle,
    opacity: u8,
    has_wallpaper: bool,
    dark: bool,
    hardware: bool,
    is_primary: bool,
}

/// Synchronizes GPUI composition appearance and Windows 11 DWM backdrop attributes
/// (Mica / Acrylic / Frosted Glass / Transparent / Solid) with per-window deduplication.
pub(crate) fn sync_window_backdrop(
    window: &mut Window,
    cx: &mut App,
    material: &WindowMaterialSettings,
    opacity: u8,
    dark: bool,
    hardware_rendering: bool,
    is_primary: bool,
) {
    let key = AppliedBackdrop {
        style: material.style,
        opacity,
        has_wallpaper: material.has_background_image(),
        dark,
        hardware: hardware_rendering,
        is_primary,
    };
    let cached = window.use_keyed_state("filesmate-window-material-backdrop", cx, |_, _| {
        std::cell::Cell::new(None::<AppliedBackdrop>)
    });
    if cached.read(cx).get() == Some(key) {
        return;
    }
    cached.read(cx).set(Some(key));

    let translucent = !is_primary || opacity < 100 || material.style != WindowMaterialStyle::Solid;
    let gpui_appearance = if !hardware_rendering {
        if translucent {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        }
    } else if !is_primary {
        if opacity < 100
            && matches!(
                material.style,
                WindowMaterialStyle::Acrylic | WindowMaterialStyle::FrostedGlass
            )
        {
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Transparent
        }
    } else {
        match material.style {
            WindowMaterialStyle::Solid => {
                if opacity < 100 {
                    WindowBackgroundAppearance::Transparent
                } else {
                    WindowBackgroundAppearance::Opaque
                }
            }
            WindowMaterialStyle::Mica => {
                // DWMWA_SYSTEMBACKDROP_TYPE = DWMSBT_MAINWINDOW renders behind DirectComposition
                // when ACCENT_DISABLED (Opaque) is set and DWM frame extends into client area.
                WindowBackgroundAppearance::Opaque
            }
            WindowMaterialStyle::Acrylic | WindowMaterialStyle::FrostedGlass => {
                WindowBackgroundAppearance::Blurred
            }
            WindowMaterialStyle::Transparent => WindowBackgroundAppearance::Transparent,
        }
    };

    ui_style::sync_window_material(window, cx, gpui_appearance);

    #[cfg(windows)]
    apply_win32_backdrop(window, material.style, dark, hardware_rendering && is_primary);
}

#[cfg(windows)]
fn apply_win32_backdrop(
    window: &Window,
    style: WindowMaterialStyle,
    dark: bool,
    allow_dwm_backdrop: bool,
) {
    use std::mem::size_of_val;
    use windows::Win32::{
        Foundation::HWND,
        Graphics::Dwm::{
            DWM_SYSTEMBACKDROP_TYPE, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
            DWMSBT_MAINWINDOW, DWMSBT_NONE, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
        },
        UI::Controls::MARGINS,
    };
    let hwnd_raw = crate::host_search::native_window_handle(window);
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut _);
    let dark_val: u32 = u32::from(dark);
    let backdrop: DWM_SYSTEMBACKDROP_TYPE = if allow_dwm_backdrop && style == WindowMaterialStyle::Mica {
        DWMSBT_MAINWINDOW
    } else {
        DWMSBT_NONE
    };
    let margins = if allow_dwm_backdrop && style == WindowMaterialStyle::Mica {
        MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        }
    } else {
        MARGINS {
            cxLeftWidth: 0,
            cxRightWidth: 0,
            cyTopHeight: 0,
            cyBottomHeight: 0,
        }
    };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            std::ptr::from_ref(&dark_val).cast(),
            size_of_val(&dark_val) as u32,
        );
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            std::ptr::from_ref(&backdrop).cast(),
            size_of_val(&backdrop) as u32,
        );
    }
}

/// Returns the cached `RenderImage` for the active custom background image, scheduling
/// an off-UI-thread decode/resize/blur whenever path, mtime, or blur radius changes.
pub(crate) fn wallpaper_image(
    material: &WindowMaterialSettings,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let Some(raw_path) = material.background_image.as_deref().filter(|p| !p.trim().is_empty())
    else {
        let stale = {
            let mut guard = WALLPAPER_STORE.lock().unwrap_or_else(|e| e.into_inner());
            guard.loaded_key = None;
            guard.inflight_key = None;
            guard.last_error = None;
            guard.image.take()
        };
        if let Some(img) = stale {
            cx.drop_image(img, None);
        }
        return None;
    };

    let path = PathBuf::from(raw_path);
    let Ok(meta) = std::fs::metadata(&path) else {
        return None;
    };
    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let key = WallpaperKey {
        path: path.clone(),
        modified_ns,
        size_bytes: meta.len(),
        blur: material.image_blur,
    };

    let (current_image, should_spawn) = {
        let mut guard = WALLPAPER_STORE.lock().unwrap_or_else(|e| e.into_inner());
        if guard.loaded_key.as_ref() == Some(&key) {
            return guard.image.clone();
        }
        let spawn = guard.inflight_key.as_ref() != Some(&key);
        if spawn {
            guard.inflight_key = Some(key.clone());
        }
        (guard.image.clone(), spawn)
    };

    if should_spawn {
        let spawn_key = key.clone();
        let bg = cx
            .background_executor()
            .spawn(async move { decode_wallpaper(&spawn_key.path, spawn_key.blur) });
        cx.spawn(async move |cx| {
            let decoded = bg.await;
            let _ = cx.update(|cx| {
                let mut stale = None;
                {
                    let mut guard = WALLPAPER_STORE.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.inflight_key.as_ref() != Some(&key) {
                        return;
                    }
                    guard.inflight_key = None;
                    match decoded {
                        Ok(pixels) => {
                            let img = crate::preview_window::render_image(pixels);
                            stale = guard.image.replace(img);
                            guard.loaded_key = Some(key);
                            guard.last_error = None;
                        }
                        Err(err) => {
                            guard.last_error = Some((key.path.clone(), err));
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
        .filter(|(p, _)| p.to_string_lossy().eq_ignore_ascii_case(path))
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

    if !has_wallpaper && !is_frosted && !is_mica {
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
            (0.075_f32, 0.020_f32, 0xe8f1ff_u32)
        } else {
            (0.24_f32, 0.08_f32, 0xffffff_u32)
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
    } else if is_mica && !has_wallpaper {
        // Subtle directional Mica tint veil harmonizing with Win11 wallpaper backdrop
        let mut tint: Hsla = rgb(if dark { theme.canvas } else { theme.raised }).into();
        tint.a = (base_alpha * 0.25).clamp(0.04, 0.25);
        layer = layer.child(div().absolute().inset_0().bg(tint));
    }

    Some(layer.into_any_element())
}

fn decode_wallpaper(path: &Path, blur_pct: u8) -> Result<fm_application::PreviewPixels, String> {
    let reader = image::ImageReader::open(path)
        .map_err(|e| format!("无法打开图片: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("无法识别图片格式: {e}"))?;
    let mut img = reader.decode().map_err(|e| format!("图片解码失败: {e}"))?;

    // Downscale large wallpapers cleanly so GPU texture upload and frosted blur stay fast.
    let max_edge: u32 = if blur_pct > 0 { 1280 } else { 1920 };
    if img.width() > max_edge || img.height() > max_edge {
        img = img.resize(max_edge, max_edge, image::imageops::FilterType::Triangle);
    }
    let rgba = img.to_rgba8();
    let width = rgba.width() as usize;
    let height = rgba.height() as usize;
    if width == 0 || height == 0 {
        return Err("图片尺寸无效".into());
    }
    let mut data = rgba.into_raw();

    if blur_pct > 0 {
        let radius = ((blur_pct as f32 / 100.0) * 26.0).round() as usize;
        if radius > 0 {
            box_blur_rgba(&mut data, width, height, radius.min(28));
        }
    }

    // Convert RGBA -> BGRA for GPUI RenderImage
    for px in data.chunks_exact_mut(4) {
        px.swap(0, 2);
    }

    Ok(fm_application::PreviewPixels {
        width: width as u32,
        height: height as u32,
        bgra: data,
    })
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
