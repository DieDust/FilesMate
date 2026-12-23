//! Standard Windows menu items with app-supplied alpha masks. The system
//! continues to handle hit testing, labels, accessibility and keyboard input.
use super::{MENU_EXIT, MENU_RESTORE, MENU_SEARCH};
use windows::Win32::{
    Foundation::POINT,
    Graphics::Gdi::{
        BITMAPINFO, BITMAPINFOHEADER, COLOR_MENUTEXT, CreateDIBSection, DIB_RGB_COLORS,
        DeleteObject, GetSysColor, HBITMAP, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MonitorFromPoint,
    },
    UI::WindowsAndMessaging::{
        GetSystemMetrics, HMENU, MENUINFO, MENUITEMINFOW, MIIM_BITMAP, MIM_STYLE, MNS_CHECKORBMP,
        SM_CXSMICON, SetMenuInfo, SetMenuItemInfoW,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Restore,
    Search,
    Exit,
}

/// Return one byte of coverage per pixel for a square of the requested size.
pub type MenuRenderer = fn(MenuAction, u32) -> Option<Vec<u8>>;

#[link(name = "shcore")]
unsafe extern "system" {
    fn GetDpiForMonitor(monitor: *mut std::ffi::c_void, kind: u32, x: *mut u32, y: *mut u32) -> i32;
}

fn edge_at(point: POINT) -> u32 {
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    let (mut x, mut y) = (0, 0);
    // The invisible owner may be on a different monitor from the taskbar.
    if !monitor.is_invalid() && unsafe { GetDpiForMonitor(monitor.0, 0, &mut x, &mut y) } == 0 && x > 0 {
        ((x.clamp(96, 288) + 3) / 6).clamp(16, 48)
    } else {
        unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 48) as u32
    }
}

pub(super) struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        let _ = unsafe { DeleteObject(HGDIOBJ(self.0.0)) };
    }
}

fn bitmap(edge: u32, mask: &[u8], color: u32) -> Option<Bitmap> {
    if !(16..=48).contains(&edge) || mask.len() != (edge * edge) as usize || !mask.iter().any(|&a| a != 0) {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: edge as i32,
            biHeight: -(edge as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut data = std::ptr::null_mut();
    let image = Bitmap(unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut data, None, 0) }.ok()?);
    if data.is_null() { return None; }
    // The top-down 32-bit DIB has edge * 4 bytes per row, with no padding.
    let pixels = unsafe { std::slice::from_raw_parts_mut(data.cast::<[u8; 4]>(), mask.len()) };
    let [r, g, b, _] = color.to_le_bytes();
    for (pixel, &alpha) in pixels.iter_mut().zip(mask) {
        let premultiply = |c: u8| ((u16::from(c) * u16::from(alpha) + 127) / 255) as u8;
        *pixel = [premultiply(b), premultiply(g), premultiply(r), alpha];
    }
    Some(image)
}

pub(super) fn attach(menu: HMENU, point: POINT, render: MenuRenderer) -> [Option<Bitmap>; 3] {
    let edge = edge_at(point);
    let ink = unsafe { GetSysColor(COLOR_MENUTEXT) };
    let style = MENUINFO {
        cbSize: std::mem::size_of::<MENUINFO>() as u32,
        fMask: MIM_STYLE,
        dwStyle: MNS_CHECKORBMP,
        ..Default::default()
    };
    let _ = unsafe { SetMenuInfo(menu, &style) };
    [
        (MENU_RESTORE, MenuAction::Restore),
        (MENU_SEARCH, MenuAction::Search),
        (MENU_EXIT, MenuAction::Exit),
    ].map(|(command, action)| {
        let mask = render(action, edge)?;
        let image = bitmap(edge, &mask, ink)?;
        let info = MENUITEMINFOW {
            cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_BITMAP,
            hbmpItem: image.0,
            ..Default::default()
        };
        unsafe { SetMenuItemInfoW(menu, command as u32, false, &info) }.ok()?;
        Some(image)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::{core::w, Win32::UI::WindowsAndMessaging::*};

    #[test]
    fn native_menu_keeps_ids_and_separator_even_when_an_icon_is_missing() {
        let menu = unsafe { CreatePopupMenu().unwrap() };
        unsafe {
            AppendMenuW(menu, MF_STRING, MENU_RESTORE, w!("Restore")).unwrap();
            AppendMenuW(menu, MF_STRING, MENU_SEARCH, w!("Search")).unwrap();
            AppendMenuW(menu, MF_SEPARATOR, 0, windows::core::PCWSTR::null()).unwrap();
            AppendMenuW(menu, MF_STRING, MENU_EXIT, w!("Exit")).unwrap();
        }
        let images = attach(menu, POINT::default(), |action, size| {
            (action != MenuAction::Search).then(|| vec![180; (size * size) as usize])
        });
        for (position, expected) in [(0, MENU_RESTORE), (1, MENU_SEARCH), (3, MENU_EXIT)] {
            let mut item = MENUITEMINFOW {
                cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP | MIIM_ID | MIIM_FTYPE,
                ..Default::default()
            };
            unsafe { GetMenuItemInfoW(menu, position, true, &mut item) }.unwrap();
            assert_eq!(item.wID as usize, expected);
            assert_eq!(item.hbmpItem.is_invalid(), expected == MENU_SEARCH);
            assert!(!item.fType.contains(MFT_OWNERDRAW));
        }
        assert_eq!(unsafe { GetMenuItemCount(Some(menu)) }, 4);
        unsafe { DestroyMenu(menu) }.unwrap();
        drop(images);
        assert!(bitmap(16, &[0; 256], 0).is_none());
        assert!(bitmap(16, &[230; 255], 0).is_none());
        assert!(bitmap(u32::MAX, &[], 0).is_none());
    }
}
