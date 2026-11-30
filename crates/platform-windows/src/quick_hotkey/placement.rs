//! Capture the calling monitor before a delayed GPUI action can activate Quick.
//! HWNDs in Invocation are only identity tags. Never move a source/foreign window.
#[repr(C)]
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct Rect { left: i32, top: i32, right: i32, bottom: i32 }
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Point { x: i32, y: i32 }
#[repr(C)]
#[derive(Default)]
struct MonitorInfo { size: u32, monitor: Rect, work: Rect, flags: u32 }

#[link(name = "user32")]
unsafe extern "system" {
    fn GetForegroundWindow() -> isize;
    fn GetDesktopWindow() -> isize;
    fn GetShellWindow() -> isize;
    fn GetAncestor(hwnd: isize, flags: u32) -> isize;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn IsIconic(hwnd: isize) -> i32;
    fn GetCursorPos(p: *mut Point) -> i32;
    fn MonitorFromWindow(hwnd: isize, flags: u32) -> isize;
    fn MonitorFromPoint(p: Point, flags: u32) -> isize;
    fn GetMonitorInfoW(h: isize, info: *mut MonitorInfo) -> i32;
    fn GetWindowRect(hwnd: isize, rect: *mut Rect) -> i32;
    fn GetDpiForWindow(hwnd: *mut std::ffi::c_void) -> u32;
    fn GetWindowThreadProcessId(hwnd: *mut std::ffi::c_void, pid: *mut u32) -> u32;
    fn SetWindowPos(hwnd: isize, after: isize, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
}
const NEAREST: u32 = 2;
const PRIMARY: u32 = 1;
const NO_ZORDER_OR_ACTIVATION: u32 = 0x0014;

#[derive(Clone, Copy, Debug, Default)]
struct Source { root: isize, monitor: isize }
impl Source {
    fn capture(hwnd: isize) -> Self {
        if hwnd == 0 { return Self::default(); }
        unsafe {
            let root = GetAncestor(hwnd, 2); // GA_ROOT, not the process's main window
            if root == 0 || root == GetDesktopWindow() || root == GetShellWindow()
                || IsWindowVisible(root) == 0 || IsIconic(root) != 0 {
                return Self::default();
            }
            Self { root, monitor: MonitorFromWindow(root, NEAREST) }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Invocation { owner: Source, foreground: Source, cursor: isize }
impl Invocation {
    /// owner is supplied only by an in-app command. Global hotkeys capture on receipt.
    pub fn capture(owner: isize) -> Self {
        let mut cursor = Point::default();
        unsafe {
            Self {
                owner: Source::capture(owner),
                foreground: Source::capture(GetForegroundWindow()),
                cursor: if GetCursorPos(&mut cursor) != 0 { MonitorFromPoint(cursor, NEAREST) } else { 0 },
            }
        }
    }

    fn candidate<T>(self, popup: isize, mut resolve: impl FnMut(isize) -> Option<T>, primary: impl FnOnce() -> isize) -> Option<T> {
        for s in [self.owner, self.foreground] {
            if s.root != 0 && s.root != popup && s.monitor != 0 {
                if let Some(value) = resolve(s.monitor) { return Some(value); }
            }
        }
        if self.cursor != 0 {
            if let Some(value) = resolve(self.cursor) { return Some(value); }
        }
        resolve(primary())
    }

    /// Hidden first creation and reuse both call this before show/focus. On the
    /// current screen a user's dragged position is retained (and clamped).
    pub fn place(self, hwnd: isize, first: bool) -> bool {
        let mut pid = 0;
        if hwnd == 0 || unsafe { GetWindowThreadProcessId(hwnd as *mut _, &mut pid) } == 0 ||
            pid != std::process::id() { return false; }
        let Some((monitor, work)) = self.candidate(hwnd, |monitor| {
            let mut info = MonitorInfo { size: std::mem::size_of::<MonitorInfo>() as _, ..Default::default() };
            if monitor == 0 || unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 { return None; }
            Some((monitor, info.work))
        }, || unsafe { MonitorFromPoint(Point::default(), PRIMARY) }) else { return false; };
        let Some(original) = window_rect(hwnd) else { return false; };
        let from_dpi = unsafe { GetDpiForWindow(hwnd as *mut _) };
        let same = unsafe { MonitorFromWindow(hwnd, NEAREST) } == monitor;
        let retain_position = same && !first;
        let Some(initial) = fitted(work, original, from_dpi, from_dpi, retain_position) else { return false; };
        if initial != original && !set_rect(hwnd, initial) { return false; }
        // The crossing above synchronously delivers WM_DPICHANGED. GPUI may apply
        // Windows' suggested rectangle. Use the popup's actual new DPI (never a
        // foreign app's DPI), and correct exactly once from the ORIGINAL size.
        let to_dpi = unsafe { GetDpiForWindow(hwnd as *mut _) };
        let Some(final_rect) = fitted(work, original, from_dpi, to_dpi, retain_position) else { return false; };
        if window_rect(hwnd) != Some(final_rect) && !set_rect(hwnd, final_rect) { return false; }
        window_rect(hwnd) == Some(final_rect) && unsafe { MonitorFromWindow(hwnd, NEAREST) == monitor }
    }
}

fn window_rect(hwnd: isize) -> Option<Rect> {
    let mut rect = Rect::default();
    (unsafe { GetWindowRect(hwnd, &mut rect) } != 0).then_some(rect)
}
fn set_rect(hwnd: isize, r: Rect) -> bool {
    unsafe { SetWindowPos(hwnd, 0, r.left, r.top, r.right-r.left, r.bottom-r.top, NO_ZORDER_OR_ACTIVATION) != 0 }
}

fn fitted(area: Rect, current: Rect, from: u32, to: u32, retain: bool) -> Option<Rect> {
    let (aw, ah) = (area.right.checked_sub(area.left)?, area.bottom.checked_sub(area.top)?);
    let (cw, ch) = (current.right.checked_sub(current.left)?, current.bottom.checked_sub(current.top)?);
    if [aw, ah, cw, ch].into_iter().any(|v| v <= 0) { return None; }
    let scale = |n: i32, cap: i32| {
        let px = if from != 0 && to != 0 {
            (i64::from(n) * i64::from(to) + i64::from(from)/2) / i64::from(from)
        } else { i64::from(n) };
        px.clamp(1, i64::from(cap)) as i32
    };
    let (w, h) = (scale(cw, aw), scale(ch, ah));
    let (left, top) = if retain {
        (current.left.clamp(area.left, area.right - w), current.top.clamp(area.top, area.bottom - h))
    } else {
        (area.left + (aw-w)/2, area.top + ((i64::from(ah)*28/100) as i32).min(ah-h))
    };
    Some(Rect { left, top, right: left+w, bottom: top+h })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn src(root: isize, monitor: isize) -> Source { Source { root, monitor } }
    fn r(left: i32, top: i32, right: i32, bottom: i32) -> Rect { Rect { left, top, right, bottom } }
    const POPUP: isize = 44;
    #[test] fn foreground_beats_opposite_cursor_in_both_directions() {
        for (focus, cursor) in [(1,2),(2,1)] {
            let call = Invocation { owner: Source::default(), foreground: src(12,focus), cursor };
            assert_eq!(call.candidate(POPUP, Some, || panic!("not primary")),Some(focus));
        }
    }
    #[test] fn command_owner_beats_foreground_and_never_use_quick_as_source() {
        let mut call = Invocation { owner: src(7,2), foreground: src(9,1), cursor: 3 };
        assert_eq!(call.candidate(POPUP, Some, || 4),Some(2));
        call.owner.root = POPUP;
        assert_eq!(call.candidate(POPUP, Some, || 4),Some(1));
        call.foreground.root = POPUP;
        assert_eq!(call.candidate(POPUP, Some, || 4),Some(3));
        call.cursor = 0;
        assert_eq!(call.candidate(POPUP, Some, || 4),Some(4));
    }
    #[test] fn removed_monitor_falls_back_without_reusing_popup_monitor() {
        let call = Invocation { owner: Source::default(), foreground: src(7,1), cursor: 2 };
        assert_eq!(call.candidate(POPUP, |h| (h!=1).then_some(h), || 4),Some(2));
    }
    #[test] fn mixed_dpi_with_offset_taskbar_and_negative_virtual_origins() {
        let current = r(800,200,1600,360); // 800 x 160 at 100%
        let left = r(-1860,-280,0,760);
        let moved = fitted(left,current,96,144,false).unwrap();
        assert_eq!(moved, r(-1530,11,-330,251)); // 1200 x 240 at 150%
        assert_eq!(fitted(r(48,0,2048,1050),moved,144,96,false),Some(r(648,294,1448,454)));
    }
    #[test] fn retained_manual_size_and_position_fit_both_dimensions() {
        let work = r(60,-100,1360,600);
        assert_eq!(fitted(work,r(300,40,850,140),120,120,true),Some(r(300,40,850,140)));
        assert_eq!(fitted(work,r(1200,510,1750,610),120,120,true),Some(r(810,500,1360,600)));
        assert_eq!(fitted(work,r(-2000,-500,0,800),96,144,false),Some(work));
        assert_eq!(fitted(r(1,1,0,0),work,96,96,false),None);
    }
}
