//! Drag images live in screen coordinates so the source window cannot crop them.
use crate::{TabKind, chrome_ui, navigation::TabDragPreview, tab_detach::ScreenPoint as Point};
use gpui::{App, AssetSource, Image, ImageFormat};
use std::ffi::c_void;
use std::ptr::{null, null_mut};

type Handle = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Size {
    width: i32,
    height: i32,
}

#[repr(C)]
#[derive(Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct MonitorInfo {
    size: u32,
    monitor: Rect,
    work: Rect,
    flags: u32,
}

#[repr(C)]
struct BitmapInfo {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bits: u16,
    compression: u32,
    image_size: u32,
    x_pixels_per_meter: i32,
    y_pixels_per_meter: i32,
    colors_used: u32,
    colors_important: u32,
    palette: u32,
}

#[repr(C)]
struct Blend {
    operation: u8,
    flags: u8,
    opacity: u8,
    alpha: u8,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn CreateWindowExW(ex_style: u32, class: *const u16, title: *const u16, style: u32,
        x: i32, y: i32, width: i32, height: i32, owner: Handle, menu: Handle,
        instance: Handle, param: *const c_void) -> Handle;
    fn DestroyWindow(window: Handle) -> i32;
    fn SetWindowPos(window: Handle, after: Handle, x: i32, y: i32,
        width: i32, height: i32, flags: u32) -> i32;
    fn UpdateLayeredWindow(window: Handle, screen: Handle, destination: *const Point,
        size: *const Size, source: Handle, origin: *const Point, key: u32,
        blend: *const Blend, flags: u32) -> i32;
    fn DrawTextW(dc: Handle, text: *const u16, len: i32, rect: *mut Rect, format: u32) -> i32;
    fn MonitorFromPoint(point: Point, flags: u32) -> Handle;
    fn GetMonitorInfoW(monitor: Handle, info: *mut MonitorInfo) -> i32;
    fn GetDC(window: Handle) -> Handle;
    fn ReleaseDC(window: Handle, dc: Handle) -> i32;
}

#[link(name = "shcore")]
unsafe extern "system" {
    fn GetDpiForMonitor(monitor: Handle, kind: i32, dpi_x: *mut u32, dpi_y: *mut u32) -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(dc: Handle) -> Handle;
    fn DeleteDC(dc: Handle) -> i32;
    fn CreateDIBSection(dc: Handle, info: *const BitmapInfo, usage: u32,
        bits: *mut *mut c_void, section: Handle, offset: u32) -> Handle;
    fn SelectObject(dc: Handle, object: Handle) -> Handle;
    fn DeleteObject(object: Handle) -> i32;
    fn GdiFlush() -> i32;
    fn BitBlt(target: Handle, x: i32, y: i32, width: i32, height: i32,
        source: Handle, source_x: i32, source_y: i32, operation: u32) -> i32;
    fn SetBkMode(dc: Handle, mode: i32) -> i32;
    fn SetTextColor(dc: Handle, color: u32) -> u32;
    fn CreateFontW(height: i32, width: i32, escapement: i32, orientation: i32, weight: i32,
        italic: u32, underline: u32, strikeout: u32, charset: u32, precision: u32,
        clipping: u32, quality: u32, family: u32, face: *const u16) -> Handle;
}

const STATIC: &[u16] = &[83, 84, 65, 84, 73, 67, 0];

struct Bitmap {
    dc: Handle,
    bitmap: Handle,
    prior: Handle,
    pixels: *mut u32,
    size: Size,
}

impl Bitmap {
    fn new(size: Size) -> Option<Self> {
        let info = BitmapInfo {
            size: 40, width: size.width, height: -size.height, planes: 1, bits: 32,
            compression: 0, image_size: 0, x_pixels_per_meter: 0, y_pixels_per_meter: 0,
            colors_used: 0, colors_important: 0, palette: 0,
        };
        // A top-down DIB provides a premultiplied BGRA surface for the layered window.
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() { return None; }
            let mut pixels = null_mut();
            let bitmap = CreateDIBSection(dc, &info, 0, &mut pixels, null_mut(), 0);
            if bitmap.is_null() {
                DeleteDC(dc);
                return None;
            }
            let prior = SelectObject(dc, bitmap);
            Some(Self { dc, bitmap, prior, pixels: pixels.cast(), size })
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.pixels, (self.size.width * self.size.height) as usize) }
    }

    fn capture_tab(&mut self, hwnd: isize, point: Point) -> bool {
        let hwnd = hwnd as Handle;
        unsafe {
            let dc = GetDC(hwnd);
            if dc.is_null() { return false; }
            let copied = BitBlt(self.dc, 0, 0, self.size.width, self.size.height, dc, point.x, point.y, 0x00cc0020);
            GdiFlush();
            ReleaseDC(hwnd, dc);
            if copied == 0 { return false; }
        }
        let pixels = self.pixels();
        let first = pixels[0] & 0xff_ffff;
        let zero_limit = pixels.len() / 8;
        pixels.iter().filter(|pixel| *pixel & 0xff_ffff == 0).take(zero_limit + 1).count() <= zero_limit
            && pixels.iter().any(|pixel| pixel & 0xff_ffff != first)
    }

    fn label(&self, name: &str, left: i32, right: i32, font_height: i32, color: u32, family: &str) {
        let title: Vec<u16> = name.encode_utf16().take(512).collect();
        let face = family.encode_utf16().take(31).chain(std::iter::once(0)).collect::<Vec<_>>();
        let mut rect = Rect { left, top: 0, right, bottom: self.size.height };
        let color = ((color & 255) << 16) | (color & 0xff00) | (color >> 16 & 255);
        unsafe {
            let font = CreateFontW(-font_height, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 4, 0, face.as_ptr());
            let prior = if font.is_null() { null_mut() } else { SelectObject(self.dc, font) };
            SetBkMode(self.dc, 1);
            SetTextColor(self.dc, color);
            const TEXT_STYLE: u32 = 0x04 | 0x20 | 0x800 | 0x8000;
            DrawTextW(self.dc, title.as_ptr(), title.len() as i32, &mut rect, TEXT_STYLE);
            GdiFlush();
            if !font.is_null() {
                SelectObject(self.dc, prior);
                DeleteObject(font);
            }
        }
    }

    fn folder_icon(&mut self, center: i32, edge: i32, cx: &App) {
        let path = crate::ui_icons::bundled_icon_path("", true);
        let Ok(Some(bytes)) = crate::ui_icons::Assets.load(&path) else { return; };
        let Ok(art) = Image::from_bytes(ImageFormat::Svg, bytes.into_owned()).to_image_data(cx.svg_renderer())
            else { return; };
        let dimensions = art.size(0);
        let Some(source) = art.as_bytes(0).and_then(|bytes| image::RgbaImage::from_raw(
            u32::from(dimensions.width), u32::from(dimensions.height), bytes.to_vec())) else { return; };
        let pixmap = image::imageops::resize(&source, edge as u32, edge as u32, image::imageops::FilterType::Triangle);
        let stride = self.size.width as usize;
        let left = center - pixmap.width() as i32 / 2;
        let top = (self.size.height - pixmap.height() as i32) / 2;
        let target = self.pixels();
        for (x, y, pixel) in pixmap.enumerate_pixels() {
            let at = (top as usize + y as usize) * stride + left as usize + x as usize;
            let below = target[at];
            let remaining = 255 - u32::from(pixel[3]);
            let channel = |color: u8, shift: u32| {
                (u32::from(color) + ((below >> shift) & 255_u32) * remaining / 255) << shift
            };
            target[at] = channel(pixel[0], 16) | channel(pixel[1], 8) | channel(pixel[2], 0);
        }
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.prior);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

struct Popup {
    window: Handle,
    owner: isize,
    size: Size,
    origin: Point,
}

impl Popup {
    fn new(owner: isize, origin: Point, bitmap: &Bitmap) -> Option<Self> {
        const TRANSPARENT_LAYER: u32 = 0x0008_0000 | 0x0800_0000 | 0x0000_0080 | 0x0000_0020;
        const POPUP: u32 = 0x8000_0000;
        const TOPMOST: Handle = -1isize as Handle;
        const SHOW_FLAGS: u32 = 0x0001 | 0x0002 | 0x0010 | 0x0040 | 0x0200;
        unsafe {
            // WS_EX_LAYERED + WS_EX_TRANSPARENT passes hit testing through the image.
            let window = CreateWindowExW(TRANSPARENT_LAYER, STATIC.as_ptr(), null(), POPUP,
                origin.x, origin.y, bitmap.size.width, bitmap.size.height, owner as Handle,
                null_mut(), null_mut(), null());
            if window.is_null() { return None; }
            let image = Self { window, owner, size: bitmap.size, origin };
            let blend = Blend { operation: 0, flags: 0, opacity: 255, alpha: 1 };
            if UpdateLayeredWindow(window, null_mut(), &origin, &bitmap.size,
                bitmap.dc, &Point::default(), 0, &blend, 2) == 0
            {
                return None;
            }
            if SetWindowPos(window, TOPMOST, 0, 0, 0, 0, SHOW_FLAGS) == 0 { return None; }
            Some(image)
        }
    }

    fn move_to(&mut self, origin: Point) {
        if origin != self.origin {
            // Preserve z order and activation. Positioning never routes input to the image.
            let moved = unsafe { SetWindowPos(self.window, null_mut(), origin.x, origin.y, 0, 0, 0x0015) };
            if moved != 0 { self.origin = origin; }
        }
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.window); }
    }
}

#[derive(Default)]
pub(crate) struct Overlay {
    ghost: Option<Popup>,
    marker: Option<Popup>,
}

impl Overlay {
    pub(crate) fn show_tab(&mut self, owner: isize, cursor: Point, scale: f32,
        preview: &TabDragPreview, capture: Option<Point>, cx: &App)
    {
        let size = Size {
            width: device(preview.face_width(), scale),
            height: device(chrome_ui::metrics(&preview.theme).tab_height, scale),
        };
        let origin = tab_origin(cursor, size, preview.pick_x, preview.pick_y, scale);
        update(&mut self.ghost, owner, origin, size, || tab_bitmap(size, scale, preview, owner, capture, cx));
    }

    pub(crate) fn hide_tab(&mut self) { self.ghost = None; }

    pub(crate) fn mark(&mut self, owner: isize, top: Point, height: i32, scale: f32, color: u32) {
        let size = Size { width: device(2., scale), height: height.clamp(2, 512) };
        let origin = Point { x: top.x - size.width / 2, y: top.y };
        let previous = self.marker.as_ref().map(|marker| marker.window);
        update(&mut self.marker, owner, origin, size, || {
            let mut bitmap = Bitmap::new(size)?;
            bitmap.pixels().fill(0xff00_0000 | color);
            Some(bitmap)
        });
        if let (Some(ghost), Some(marker)) = (&self.ghost, &self.marker)
            && previous != Some(marker.window)
        {
            // Keep the landing cue behind the moving tab if they overlap.
            unsafe { SetWindowPos(marker.window, ghost.window, 0, 0, 0, 0, 0x0013); }
        }
    }

    pub(crate) fn clear_mark(&mut self) { self.marker = None; }

    pub(crate) fn tab_visible(&self) -> bool { self.ghost.is_some() }
}

fn update(popup: &mut Option<Popup>, owner: isize, origin: Point, size: Size, render: impl FnOnce() -> Option<Bitmap>) {
    if let Some(existing) = popup.as_mut().filter(|existing| existing.owner == owner && existing.size == size) {
        existing.move_to(origin);
    } else {
        *popup = render().and_then(|bitmap| Popup::new(owner, origin, &bitmap));
    }
}

fn device(value: f32, scale: f32) -> i32 { (value * scale.clamp(0.5, 5.)).round().max(1.) as i32 }

fn monitor_info(cursor: Point) -> Option<(Handle, MonitorInfo)> {
    let monitor = unsafe { MonitorFromPoint(cursor, 2) };
    let mut info = MonitorInfo { size: size_of::<MonitorInfo>() as u32,
        monitor: Rect::default(), work: Rect::default(), flags: 0 };
    (unsafe { GetMonitorInfoW(monitor, &mut info) } != 0).then_some((monitor, info))
}

fn fit(origin: Point, size: Size, area: Rect) -> Point {
    Point {
        x: origin.x.clamp(area.left, (area.right - size.width).max(area.left)),
        y: origin.y.clamp(area.top, (area.bottom - size.height).max(area.top)),
    }
}

fn tab_origin(cursor: Point, size: Size, pick_x: f32, pick_y: f32, scale: f32) -> Point {
    let origin = Point { x: cursor.x - device(pick_x, scale).clamp(1, size.width - 1),
        y: cursor.y - device(pick_y, scale).clamp(1, size.height - 1) };
    monitor_info(cursor).map_or(origin, |(_, info)| fit(origin, size, info.monitor))
}

pub(crate) fn place_window(hwnd: isize, cursor: Point) -> std::io::Result<()> {
    let (monitor, info) = monitor_info(cursor).ok_or_else(std::io::Error::last_os_error)?;
    let (mut x_dpi, mut y_dpi) = (96, 96);
    let _ = unsafe { GetDpiForMonitor(monitor, 0, &mut x_dpi, &mut y_dpi) };
    let scale = x_dpi as f32 / 96.;
    let work = info.work;
    let size = Size { width: device(1120., scale).min(work.right - work.left),
        height: device(700., scale).min(work.bottom - work.top) };
    let origin = fit(Point { x: cursor.x - device(60., scale), y: cursor.y - device(20., scale) }, size, work);
    // The new hidden window is positioned in physical coordinates before it is published.
    if unsafe { SetWindowPos(hwnd as Handle, null_mut(), origin.x, origin.y, size.width, size.height, 0x0014) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    crate::record(serde_json::json!({"event":"tab_tear_off_placed","cursor":[cursor.x,cursor.y],
        "rect":[origin.x,origin.y,size.width,size.height]}));
    Ok(())
}

fn tab_bitmap(size: Size, scale: f32, preview: &TabDragPreview, owner: isize,
    capture: Option<Point>, cx: &App) -> Option<Bitmap> {
    let mut bitmap = Bitmap::new(size)?;
    let t = &preview.theme;
    if capture.is_some_and(|point| bitmap.capture_tab(owner, point)) {
        let width = size.width as usize;
        let background = bitmap.pixels()[(size.height as usize / 2) * width + device(7., scale) as usize];
        for pixel in bitmap.pixels() {
            if *pixel & 0xff_ffff == background & 0xff_ffff { *pixel = t.hover; }
        }
    } else {
        // The transient GDI drag bitmap renders native symbols without a GPUI window.
        bitmap.pixels().fill(t.hover);
        let left = device(12., scale);
        if preview.show_icon {
            let (_, icon_size) = crate::navigation::tab_icon(preview.kind);
            let icon_slot = device(chrome_ui::ChromeRoles::TAB_ICON_SLOT, scale);
            if matches!(preview.kind, TabKind::Settings | TabKind::Home) {
                let symbol = if preview.kind == TabKind::Settings { "\u{e713}" } else { "\u{e80f}" };
                bitmap.label(symbol, left, left + icon_slot, device(icon_size, scale), t.muted, "Segoe Fluent Icons");
            } else {
                bitmap.folder_icon(left + icon_slot / 2, device(icon_size, scale), cx);
            }
        }
        let title_left = left + device(chrome_ui::tab_icon_advance(preview.show_icon), scale);
        let margin = device(8., scale);
        let close = device(chrome_ui::ChromeRoles::TAB_CLOSE_SLOT, scale);
        bitmap.label(&preview.label, title_left, size.width - margin - close,
            device(chrome_ui::ChromeRoles::TAB - 1., scale), t.text, &t.font);
        bitmap.label("\u{e711}", size.width - margin - close / 2 - device(4., scale),
            size.width - margin, device(10., scale), t.muted, "Segoe Fluent Icons");
    }

    let inset = device(chrome_ui::TAB_HOVER_INSET, scale);
    let face = Size { width: size.width - 2 * inset, height: size.height - 2 * inset };
    let radius = device(chrome_ui::metrics(t).control_radius, scale);
    let pixels = bitmap.pixels();
    for y in 0..size.height {
        for x in 0..size.width {
            let distance = rounded_distance(face, radius, x - inset, y - inset);
            let ix = (y * size.width + x) as usize;
            let pixel = pixels[ix];
            let alpha = ((0.5 - distance).clamp(0., 1.) * 255.) as u32;
            let channel = |shift: u32| (((pixel >> shift) & 255) * alpha / 255) << shift;
            pixels[ix] = (alpha << 24) | channel(16) | channel(8) | channel(0);
        }
    }
    Some(bitmap)
}

fn rounded_distance(size: Size, radius: i32, x: i32, y: i32) -> f32 {
    let r = radius.min(size.height / 2) as f32;
    let dx = (x.min(size.width - 1 - x) as f32 + 0.5) - r;
    let dy = (y.min(size.height - 1 - y) as f32 + 0.5) - r;
    if dx < 0. && dy < 0. { dx.hypot(dy) - r } else { -dx.min(dy) - r }
}
