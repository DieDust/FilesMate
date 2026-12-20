//! Shared preview frame and resize hit targets.
use gpui::{Window, px};
use std::mem::size_of_val;
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Dwm::{
        DWMNCRP_DISABLED, DWMNCRP_ENABLED, DWMWA_BORDER_COLOR, DWMWA_NCRENDERING_POLICY,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
    },
    UI::{
        Controls::MARGINS,
        WindowsAndMessaging::{
            SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
        },
    },
};

const FRAME_SUBCLASS: usize = 0x464d4652;
const CAPTION_SHADOW_ONLY: u32 = 0xffff_fffe;
const WM_NCHITTEST: u32 = 0x0084;
const WM_NCDESTROY: u32 = 0x0082;
const RESIZE_EDGE_DIP: u32 = 7;
type Subclass = unsafe extern "system" fn(isize, u32, usize, isize, usize, usize) -> isize;

#[link(name = "user32")]
unsafe extern "system" {
    fn GetClientRect(hwnd: isize, rect: *mut RECT) -> i32;
    fn GetDpiForWindow(hwnd: isize) -> u32;
    fn IsZoomed(hwnd: isize) -> i32;
    fn ScreenToClient(hwnd: isize, point: *mut POINT) -> i32;
}
#[link(name = "comctl32")]
unsafe extern "system" {
    fn SetWindowSubclass(hwnd: isize, callback: Option<Subclass>, id: usize, data: usize) -> i32;
    fn RemoveWindowSubclass(hwnd: isize, callback: Option<Subclass>, id: usize) -> i32;
    fn DefSubclassProc(hwnd: isize, message: u32, wparam: usize, lparam: isize) -> isize;
}

#[derive(Default)]
pub(super) struct Frame {
    composition: Option<bool>,
    shadow: Option<bool>,
}

impl Frame {
    pub(super) fn sync(&mut self, window: &Window, hwnd: isize, radius: f32, pinned: bool) -> f32 {
        if hwnd == 0 { return 0.; }
        let radius = if unsafe { IsZoomed(hwnd) } != 0 { 0. } else { radius };
        let shadow = pinned && radius > 0. && !window.is_fullscreen();
        // On Windows 11, DWMWCP_ROUND always uses an 8 logical-pixel corner radius.
        // Aligning DirectComposition mask & GPUI border radius to <= 8px when DWM
        // shadow is active eliminates the square/mismatched corner peeking behind.
        let effective_radius = if shadow { radius.min(8.) } else { radius };
        let composited = window.set_composition_corner_radius(px(effective_radius));
        let handle = HWND(hwnd as *mut _);
        if self.shadow != Some(shadow) || self.composition != Some(composited) {
            let rendering = if shadow || !composited { DWMNCRP_ENABLED } else { DWMNCRP_DISABLED };
            let corners = if composited && !shadow { DWMWCP_DONOTROUND } else { DWMWCP_ROUND };
            unsafe {
                let _ = DwmSetWindowAttribute(handle, DWMWA_NCRENDERING_POLICY,
                    std::ptr::from_ref(&rendering).cast(), size_of_val(&rendering) as u32);
                if self.shadow != Some(shadow) {
                    // The composed client fills the HWND. A one-pixel frame inset
                    // gives DWM a frame to shadow without drawing a caption.
                    let inset = i32::from(shadow);
                    let margins = MARGINS {
                        cxLeftWidth: inset,
                        cxRightWidth: inset,
                        cyTopHeight: inset,
                        cyBottomHeight: inset,
                    };
                    let _ = DwmExtendFrameIntoClientArea(handle, &margins);
                    let _ = SetWindowPos(handle, None, 0, 0, 0, 0,
                        SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER);
                }
                let _ = DwmSetWindowAttribute(handle, DWMWA_WINDOW_CORNER_PREFERENCE,
                    std::ptr::from_ref(&corners).cast(), size_of_val(&corners) as u32);
                let _ = DwmSetWindowAttribute(handle, DWMWA_BORDER_COLOR,
                    std::ptr::from_ref(&CAPTION_SHADOW_ONLY).cast(), size_of_val(&CAPTION_SHADOW_ONLY) as u32);
                if self.composition.is_none() {
                    install_resize_edges(hwnd);
                }
            }
            self.composition = Some(composited);
            self.shadow = Some(shadow);
        }
        if composited { effective_radius } else if radius > 0. { radius.min(8.) } else { 0. }
    }
}
/// Install on the owner thread. The subclass releases itself at WM_NCDESTROY.
pub(crate) fn install_resize_edges(hwnd: isize) {
    if hwnd != 0 {
        unsafe { SetWindowSubclass(hwnd, Some(frame_hit_test), FRAME_SUBCLASS, 0); }
    }
}

unsafe extern "system" fn frame_hit_test(hwnd: isize, message: u32, wparam: usize, lparam: isize,
    id: usize, _: usize) -> isize {
    if message == WM_NCDESTROY {
        unsafe { RemoveWindowSubclass(hwnd, Some(frame_hit_test), id); }
    } else if message == WM_NCHITTEST && unsafe { IsZoomed(hwnd) } == 0 {
        // Keep resize targets within the visible client edge.
        let mut point = POINT { x: lparam as i16 as i32, y: (lparam >> 16) as i16 as i32 };
        let mut client = RECT::default();
        if unsafe { ScreenToClient(hwnd, &mut point) != 0 && GetClientRect(hwnd, &mut client) != 0 } {
            if point.x >= 0 && point.y >= 0 && point.x < client.right && point.y < client.bottom {
                let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
                let edge = (RESIZE_EDGE_DIP * dpi).div_ceil(96) as i32;
                let left = point.x < edge;
                let right = point.x >= client.right - edge;
                let top = point.y < edge;
                let bottom = point.y >= client.bottom - edge;
                let hit = match (left, right, top, bottom) {
                    (true, _, true, _) => 13, (false, true, true, _) => 14,
                    (true, _, false, true) => 16, (false, true, false, true) => 17,
                    (true, _, false, false) => 10, (false, true, false, false) => 11,
                    (false, false, true, _) => 12, (false, false, false, true) => 15,
                    _ => 0,
                };
                if hit != 0 { return hit; }
            }
        }
    }
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}
