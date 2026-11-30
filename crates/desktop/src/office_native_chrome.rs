//! WPS presents its toolbar as a short Qt child at the top of the preview.
use std::time::{Duration, Instant};

use super::{ScreenRect, Viewport, own};

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumChildWindows(hwnd: isize, callback: unsafe extern "system" fn(isize, isize) -> i32, data: isize) -> i32;
    fn GetClassNameW(hwnd: isize, class: *mut u16, capacity: i32) -> i32;
    fn GetDpiForWindow(hwnd: isize) -> u32;
    fn GetWindowLongW(hwnd: isize, index: i32) -> i32;
    fn SetWindowRgn(hwnd: isize, region: isize, redraw: i32) -> i32;
    fn SendMessageTimeoutW(hwnd: isize, message: u32, wparam: usize, lparam: isize, flags: u32, limit_ms: u32, result: *mut usize) -> isize;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateRectRgn(left: i32, top: i32, right: i32, bottom: i32) -> isize;
    fn DeleteObject(object: isize) -> i32;
}

const GWL_STYLE: i32 = -16;
const WS_VISIBLE: i32 = 0x1000_0000;
const WM_NULL: u32 = 0;
const WM_SETTEXT: u32 = 0x000c;
const BOUNDED_SEND: u32 = 0x0002 | 0x0020; // SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT
const FIRST_PROBE_DELAY: Duration = Duration::from_millis(100);
const MAX_PROBE_DELAY: Duration = Duration::from_secs(2);

pub(super) fn has_visible_style(hwnd: isize) -> bool {
    unsafe { GetWindowLongW(hwnd, GWL_STYLE) & WS_VISIBLE != 0 }
}

/// Name text belongs to the broker's Static HWND. Clear it before presentation
/// so its diagnostic caption cannot appear between document paints.
pub(super) fn clear_host_caption(hwnd: isize, pid: u32, owner: isize) {
    if !own(hwnd, pid, owner) { return; }
    let empty = [0u16];
    unsafe {
        SendMessageTimeoutW(hwnd, WM_SETTEXT, 0, empty.as_ptr() as isize, BOUNDED_SEND, 40, std::ptr::null_mut());
    }
}

fn toolbar_height(frame: ScreenRect, child: ScreenRect, dpi: u32) -> Option<i32> {
    let tolerance = 2;
    let height = child.bottom - frame.top;
    let physical = |logical: i32| logical * dpi as i32 / 96;
    (frame.right - frame.left > physical(120)
        && (frame.left - child.left).abs() <= tolerance
        && (frame.right - child.right).abs() <= tolerance
        && (frame.top - child.top).abs() <= tolerance
        && height >= physical(18)
        && height <= physical(80)
        && height <= (frame.bottom - frame.top) / 4).then_some(height)
}

struct Detection {
    frame: ScreenRect,
    dpi: u32,
    count: usize,
    height: Option<i32>,
}

unsafe extern "system" fn inspect_child(hwnd: isize, data: isize) -> i32 {
    let detection = unsafe { &mut *(data as *mut Detection) };
    detection.count += 1;
    if detection.count > 96 { return 0; }
    if !has_visible_style(hwnd) { return 1; }
    let mut class = [0u16; 32];
    let len = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
    let class = &class[..len.max(0) as usize];
    let qt_class = |name: &str| class.iter().copied().eq(name.encode_utf16());
    if !qt_class("Qt5QWindowIcon") && !qt_class("Qt6QWindowIcon") { return 1; }
    let mut child = ScreenRect::default();
    if unsafe { super::GetWindowRect(hwnd, &mut child) } != 0 {
        detection.height = toolbar_height(detection.frame, child, detection.dpi);
    }
    i32::from(detection.height.is_none())
}

fn detect_toolbar(hwnd: isize, dpi: u32) -> Option<i32> {
    let mut frame = ScreenRect::default();
    if unsafe { super::GetWindowRect(hwnd, &mut frame) } == 0 { return None; }
    let mut detection = Detection { frame, dpi, count: 0, height: None };
    unsafe { EnumChildWindows(hwnd, inspect_child, (&mut detection as *mut Detection) as isize); }
    detection.height
}

fn apply_clip(hwnd: isize, width: i32, height: i32, inset: i32) -> bool {
    unsafe {
        if SendMessageTimeoutW(hwnd, WM_NULL, 0, 0, BOUNDED_SEND, 40, std::ptr::null_mut()) == 0 { return false; }
        let region = CreateRectRgn(0, inset, width, height.saturating_add(inset));
        if region == 0 { return false; }
        if SetWindowRgn(hwnd, region, 1) != 0 { return true; }
        DeleteObject(region);
        false
    }
}

pub(super) struct WpsClip {
    inset: i32,
    dpi: u32,
    applied: Option<(i32, i32, i32)>,
    next_probe: Option<Instant>,
    probe_delay: Duration,
    next_apply: Instant,
}

impl WpsClip {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            inset: 0, dpi: 0, applied: None, next_probe: Some(now),
            probe_delay: FIRST_PROBE_DELAY, next_apply: now,
        }
    }

    /// All coordinates are in physical pixels. Extending the viewport upward
    /// lets the document and bottom controls occupy the full FilesMate area.
    pub(super) fn viewport(&mut self, hwnd: isize, pid: u32, view: Viewport) -> Option<Viewport> {
        if !own(hwnd, pid, view.parent) { return None; }
        let now = Instant::now();
        let dpi = unsafe { GetDpiForWindow(view.parent) }.clamp(96, 768);
        if self.dpi != dpi {
            self.dpi = dpi;
            self.next_probe = Some(now);
            self.probe_delay = FIRST_PROBE_DELAY;
        }
        if self.next_probe.is_some_and(|at| now >= at) {
            if let Some(inset) = detect_toolbar(hwnd, dpi) {
                self.inset = inset;
                self.next_probe = None;
            } else {
                // WPS can show the workbook before its login/actions toolbar
                // exists. Back off between probes until the band is available.
                self.next_probe = Some(now + self.probe_delay);
                self.probe_delay = (self.probe_delay * 2).min(MAX_PROBE_DELAY);
            }
        }
        let shape = (view.width, view.height, self.inset);
        if self.inset > 0 && self.applied != Some(shape) {
            if now < self.next_apply || !apply_clip(hwnd, shape.0, shape.1, shape.2) {
                if now >= self.next_apply { self.next_apply = now + FIRST_PROBE_DELAY; }
                // Retain any previous, verified crop until the broker responds.
                return self.applied.is_none().then_some(view);
            }
            if self.applied.is_none() {
                crate::record(serde_json::json!({"event":"office_wps_toolbar_clipped","broker_pid":pid,"height":self.inset,"dpi":dpi}));
            }
            self.applied = Some(shape);
        }
        Some(Viewport { y: view.y - self.inset, height: view.height + self.inset, ..view })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_only_a_short_full_width_toolbar_at_the_top() {
        let frame = ScreenRect { left: 104, top: 709, right: 1300, bottom: 1573 };
        let toolbar = ScreenRect { bottom: 773, ..frame };
        assert_eq!(toolbar_height(frame, toolbar, 192), Some(64));
        assert_eq!(toolbar_height(frame, toolbar, 96), Some(64));
        assert_eq!(toolbar_height(frame, frame, 192), None);
        assert_eq!(toolbar_height(frame, ScreenRect { left: 128, ..toolbar }, 192), None);
        assert_eq!(toolbar_height(frame, ScreenRect { top: 1509, ..frame }, 192), None);
    }
}
