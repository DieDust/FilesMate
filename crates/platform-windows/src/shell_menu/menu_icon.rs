//! Copy Shell-owned menu artwork before the menu is released.
use super::protocol::MenuIcon;
use windows::Win32::{
    Foundation::{HWND, LPARAM, RECT, WPARAM},
    Graphics::Gdi::{BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDIBits, GetObjectW, HDC, HGDIOBJ, SelectObject},
    UI::WindowsAndMessaging::{GetMenuItemInfoW, HBMMENU_CALLBACK, HMENU, MENUITEMINFOW,
        MFT_OWNERDRAW, MIIM_BITMAP, MIIM_DATA, MIIM_FTYPE, MIIM_ID, SendMessageW, WM_DRAWITEM},
};

pub(super) fn bitmap(owner: HWND, menu: HMENU, position: u32) -> Option<MenuIcon> {
    let mut item = MENUITEMINFOW {
        cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_BITMAP | MIIM_DATA | MIIM_FTYPE | MIIM_ID,
        ..Default::default()
    };
    unsafe { GetMenuItemInfoW(menu, position, true, &mut item) }.ok()?;
    let handle = item.hbmpItem;
    if handle == HBMMENU_CALLBACK && !item.fType.contains(MFT_OWNERDRAW) {
        return callback(owner, menu, &item).map(compact);
    }
    // Windows also reserves small values for built-in artwork.
    if handle.0 as isize <= 12 { return None; }
    read_bitmap(handle).map(compact)
}

/// Copy a borrowed Shell bitmap without taking ownership of its handle.
pub(crate) fn read_bitmap(handle: windows::Win32::Graphics::Gdi::HBITMAP) -> Option<MenuIcon> {
    let mut dimensions = BITMAP::default();
    let written = unsafe { GetObjectW(HGDIOBJ(handle.0),
        std::mem::size_of::<BITMAP>() as i32, Some((&mut dimensions as *mut BITMAP).cast())) };
    if written == 0 || !(1..=48).contains(&dimensions.bmWidth) || !(1..=48).contains(&dimensions.bmHeight) {
        return None;
    }
    let (width, height) = (dimensions.bmWidth, dimensions.bmHeight);
    let mut header = dib_info(width, height);
    let mut bgra = vec![0u8; (width * height * 4) as usize];
    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.0.is_null() { return None; }
    let rows = unsafe { GetDIBits(dc, handle, 0, height as u32, Some(bgra.as_mut_ptr().cast()),
        &mut header, DIB_RGB_COLORS) };
    let _ = unsafe { DeleteDC(dc) };
    if rows != height { return None; }
    if bgra.chunks_exact(4).all(|pixel| pixel[3] == 0) {
        // GetDIBits does not synthesize alpha for legacy RGB-only bitmaps.
        if bgra.chunks_exact(4).all(|pixel| pixel[..3] == [0, 0, 0]) { return None; }
        for pixel in bgra.chunks_exact_mut(4) { pixel[3] = 255; }
    } else {
        let premultiplied = bgra.chunks_exact(4).all(|pixel| pixel[3] == 0
            || pixel[..3].iter().all(|channel| *channel <= pixel[3]));
        for pixel in bgra.chunks_exact_mut(4) {
            let alpha = u16::from(pixel[3]);
            if alpha == 0 {
                pixel[..3].fill(0);
            } else if premultiplied && alpha < 255 {
                for channel in &mut pixel[..3] {
                    *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha) as u8;
                }
            }
        }
    }
    Some(MenuIcon { width: width as u32, height: height as u32, bgra })
}

fn dib_info(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width, biHeight: -height, biPlanes: 1, biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// COM extensions can provide an icon-sized drawing callback in place of an
/// HBITMAP. Ask the same owner that supplies the real Windows popup to draw it
/// into a bounded memory DC. Full owner-drawn rows need the native popup.
fn callback(owner: HWND, menu: HMENU, item: &MENUITEMINFOW) -> Option<MenuIcon> {
    const EDGE: i32 = 48;
    const BYTES: usize = (EDGE * EDGE * 4) as usize;
    #[repr(C)]
    struct DrawItem {
        control_type: u32,
        control_id: u32,
        item_id: u32,
        action: u32,
        state: u32,
        menu: HMENU,
        dc: HDC,
        bounds: RECT,
        data: usize,
    }

    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.0.is_null() { return None; }
    let result = (|| {
        let info = dib_info(EDGE, EDGE);
        let mut pixels = std::ptr::null_mut();
        let bitmap = unsafe { CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut pixels, None, 0) }.ok()?;
        let object = HGDIOBJ(bitmap.0);
        let previous = unsafe { SelectObject(dc, object) };
        let picture = if !pixels.is_null() && !previous.0.is_null() && previous.0 as isize != -1 {
            let mut draw = DrawItem {
                control_type: 1, control_id: 0, item_id: item.wID, action: 1, state: 0,
                menu, dc, bounds: RECT {left: 0, top: 0, right: EDGE, bottom: EDGE},
                data: item.dwItemData,
            };
            let mut paint = |background| {
                unsafe { std::ptr::write_bytes(pixels.cast::<u8>(), background, BYTES); }
                let result = unsafe { SendMessageW(owner, WM_DRAWITEM, Some(WPARAM(0)),
                    Some(LPARAM((&mut draw as *mut DrawItem) as isize))) };
                let _ = unsafe { GdiFlush() };
                (result.0 != 0).then(|| unsafe {
                    std::slice::from_raw_parts(pixels.cast::<u8>(), BYTES).to_vec()
                })
            };
            let result = paint(0).zip(paint(255)).and_then(|(dark, light)| {
                recover_callback_alpha(dark, &light, EDGE as usize)
            });
            let _ = unsafe { SelectObject(dc, previous) };
            result
        } else {
            None
        };
        let _ = unsafe { DeleteObject(object) };
        picture
    })();
    let _ = unsafe { DeleteDC(dc) };
    result
}

fn recover_callback_alpha(mut dark: Vec<u8>, light: &[u8], edge: usize) -> Option<MenuIcon> {
    let (mut left, mut right, mut top, mut bottom) = (edge, 0, edge, 0);
    for (index, (pixel, white)) in dark.chunks_exact_mut(4).zip(light.chunks_exact(4)).enumerate() {
        let transparency = (0..3).map(|c| u32::from(white[c].saturating_sub(pixel[c]))).sum::<u32>() / 3;
        let alpha = 255 - transparency;
        pixel[3] = alpha as u8;
        if alpha == 0 { continue; }
        for channel in &mut pixel[..3] {
            *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
        }
        left = left.min(index % edge);
        right = right.max(index % edge + 1);
        top = top.min(index / edge);
        bottom = bottom.max(index / edge + 1);
    }
    if top >= bottom || left >= right { return None; }
    // An opaque 48-pixel square signals that the callback painted a whole row.
    if right - left == edge && bottom - top == edge { return None; }
    let bgra = (top..bottom).flat_map(|y| dark[(y * edge + left) * 4..(y * edge + right) * 4].iter().copied()).collect();
    Some(MenuIcon { width: (right - left) as u32, height: (bottom - top) as u32, bgra })
}

/// Win32 can return 32–48 physical pixels for each icon on a high-DPI monitor.
/// Compact the copied raster so one long menu can carry many application icons.
pub(crate) fn compact(icon: MenuIcon) -> MenuIcon {
    const EDGE: u32 = 24;
    let longest = icon.width.max(icon.height);
    if longest <= EDGE { return icon; }
    let width = (icon.width * EDGE / longest).max(1);
    let height = (icon.height * EDGE / longest).max(1);
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let rows = y * icon.height / height..(y + 1) * icon.height / height;
        for x in 0..width {
            let columns = x * icon.width / width..(x + 1) * icon.width / width;
            let count = (rows.end - rows.start) * (columns.end - columns.start);
            let mut alpha = 0u32;
            let mut color = [0u32; 3];
            for row in rows.clone() {
                for column in columns.clone() {
                    let i = ((row * icon.width + column) * 4) as usize;
                    let a = u32::from(icon.bgra[i + 3]);
                    alpha += a;
                    for (c, sum) in color.iter_mut().enumerate() {
                        *sum += u32::from(icon.bgra[i + c]) * a;
                    }
                }
            }
            for c in color {
                pixels.push(c.checked_div(alpha).unwrap_or(0) as u8);
            }
            pixels.push((alpha / count) as u8);
        }
    }
    MenuIcon { width, height, bgra: pixels }
}
