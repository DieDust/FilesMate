//! Native Office paints into a redirected viewport owned by the preview window.
//! The viewport sits inside the client outline, so it cannot fill the alpha edge.
use std::cell::Cell;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Dwm::{DWMWA_NCRENDERING_POLICY, DWMNCRP_DISABLED, DwmSetWindowAttribute},
            Gdi::ClientToScreen,
        },
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

const TRACK_VIEWPORT: usize = 0x464d4f56;

pub(crate) fn preview_has_native_focus(owner: isize) -> bool {
    let owner = HWND(owner as *mut _);
    if owner.0.is_null() { return false; }
    // The original-layout viewport is an owned popup with child windows from
    // the provider. A click there can deactivate the GPUI window.
    unsafe {
        if in_window_family(owner, GetForegroundWindow()) {
            return true;
        }
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let thread = GetWindowThreadProcessId(owner, None);
        thread != 0 && GetGUIThreadInfo(thread, &mut info).is_ok()
            && in_window_family(owner, info.hwndCapture)
    }
}

fn in_window_family(owner: HWND, target: HWND) -> bool {
    if target.0.is_null() { return false; }
    unsafe {
        if target == owner || IsChild(owner, target).as_bool() {
            return true;
        }
        let mut window = GetAncestor(target, GA_ROOT);
        for _ in 0..8 {
            if window.0.is_null() { return false; }
            if window == owner { return true; }
            let Ok(parent) = GetWindow(window, GW_OWNER) else { return false; };
            window = parent;
        }
    }
    false
}

type Callback = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM, usize, usize) -> LRESULT;

#[link(name = "comctl32")]
unsafe extern "system" {
    fn SetWindowSubclass(hwnd: HWND, callback: Callback, id: usize, data: usize) -> i32;
    fn RemoveWindowSubclass(hwnd: HWND, callback: Callback, id: usize) -> i32;
    fn DefSubclassProc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
}

pub(super) struct Host {
    owner: HWND,
    tracking: Box<Tracking>,
}

struct Tracking {
    window: HWND,
    relative: Cell<RECT>,
    placed: Cell<Option<(RECT, bool)>>,
    wanted: Cell<bool>,
    registered: Cell<bool>,
    owner_destroyed: Cell<bool>,
}

impl Host {
    pub(super) fn create(parent: isize) -> Option<Self> {
        let owner = HWND(parent as *mut _);
        // A genuine redirected HWND lets Office paint nested children even if
        // the owner uses a premultiplied swap chain without a redirection bitmap.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, w!("Static"), w!(""),
                WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0, 0, 1, 1, Some(owner), None, None, None,
            ).ok()?
        };
        let tracking = Box::new(Tracking {
            window,
            relative: Cell::new(RECT::default()),
            placed: Cell::new(None),
            wanted: Cell::new(false),
            registered: Cell::new(false),
            owner_destroyed: Cell::new(false),
        });
        let host = Self { owner, tracking };
        let data = std::ptr::from_ref(host.tracking.as_ref()) as usize;
        unsafe {
            let _ = DwmSetWindowAttribute(window, DWMWA_NCRENDERING_POLICY,
                std::ptr::from_ref(&DWMNCRP_DISABLED).cast(), std::mem::size_of_val(&DWMNCRP_DISABLED) as u32);
            if SetWindowSubclass(owner, track_owner, TRACK_VIEWPORT, data) == 0 {
                return None;
            }
        }
        host.tracking.registered.set(true);
        Some(host)
    }

    pub(super) fn hwnd(&self) -> isize {
        self.tracking.window.0 as isize
    }

    pub(super) fn place(&self, bounds: RECT, presented: bool) {
        self.tracking.relative.set(bounds);
        self.tracking.wanted.set(presented);
        self.tracking.align(self.owner);
    }

    pub(super) fn hide(&self) {
        self.tracking.wanted.set(false);
        self.tracking.hide();
    }

    pub(super) fn return_activation(&self) {
        // Replacing a focused provider tears down its HWND. Pass activation
        // back to this same preview card before Windows selects another window.
        if !self.tracking.owner_destroyed.get()
            && in_window_family(self.tracking.window, unsafe { GetForegroundWindow() })
        {
            fm_platform_windows::quick_hotkey::activate_owned_window(self.owner.0 as isize);
        }
    }
}

impl Tracking {
    fn hide(&self) {
        if let Some((bounds, true)) = self.placed.get() {
            self.placed.set(Some((bounds, false)));
            unsafe { let _ = ShowWindow(self.window, SW_HIDE); }
        }
    }

    fn align(&self, owner: HWND) {
        let relative = self.relative.get();
        if relative.left >= relative.right || relative.top >= relative.bottom {
            self.hide();
            return;
        }
        let visible = self.wanted.get()
            && unsafe { !IsIconic(owner).as_bool() && IsWindowVisible(owner).as_bool() };
        let mut origin = POINT::default();
        if !unsafe { ClientToScreen(owner, &mut origin).as_bool() } { return; }
        let screen = RECT {
            left: origin.x + relative.left, top: origin.y + relative.top,
            right: origin.x + relative.right, bottom: origin.y + relative.bottom,
        };
        if self.placed.get() == Some((screen, visible)) { return; }
        let flags = SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE
            | if visible { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
        let result = unsafe {
            SetWindowPos(self.window, None, screen.left, screen.top, screen.right - screen.left,
                screen.bottom - screen.top, flags)
        };
        if result.is_ok() {
            self.placed.set(Some((screen, visible)));
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.hide();
        unsafe {
            if self.tracking.registered.get() {
                RemoveWindowSubclass(self.owner, track_owner, TRACK_VIEWPORT);
            }
            // Let the current UI dispatch unwind before closing the host and
            // its embedded child. The broker is separately asked to unload.
            if !self.tracking.owner_destroyed.get() {
                let _ = PostMessageW(Some(self.tracking.window), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

unsafe extern "system" fn track_owner(owner: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM,
    id: usize, data: usize) -> LRESULT {
    let tracking = unsafe { &*(data as *const Tracking) };
    match msg {
        WM_WINDOWPOSCHANGED | WM_SHOWWINDOW => tracking.align(owner),
        WM_NCDESTROY => {
            tracking.registered.set(false);
            tracking.owner_destroyed.set(true);
            tracking.placed.set(None);
            unsafe { RemoveWindowSubclass(owner, track_owner, id); }
        }
        _ => {}
    }
    unsafe { DefSubclassProc(owner, msg, wparam, lparam) }
}
