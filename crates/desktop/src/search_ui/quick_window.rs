//! Work-area sizing and legacy non-composited clipping for quick search.
use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[repr(C)]
#[derive(Default)]
struct Rect { left: i32, top: i32, right: i32, bottom: i32 }
#[repr(C)]
#[derive(Default)]
struct Point { x: i32, y: i32 }
#[repr(C)]
#[derive(Default)]
struct MonitorInfo { size: u32, monitor: Rect, work: Rect, flags: u32 }
#[link(name = "user32")]
unsafe extern "system" {
    fn MonitorFromWindow(hwnd: isize, flags: u32) -> isize;
    fn GetMonitorInfoW(monitor: isize, info: *mut MonitorInfo) -> i32;
    fn GetClientRect(hwnd: isize, rect: *mut Rect) -> i32;
    fn GetWindowRect(hwnd: isize, rect: *mut Rect) -> i32;
    fn ClientToScreen(hwnd: isize, point: *mut Point) -> i32;
}

pub(super) fn height_limit(window: &Window, gap: f32) -> Option<f32> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return None; };
    let hwnd = handle.hwnd.get();
    let scale = window.scale_factor();
    if !scale.is_finite() || scale <= 0. { return None; }
    let mut info = MonitorInfo { size: std::mem::size_of::<MonitorInfo>() as u32, ..Default::default() };
    let mut client = Rect::default();
    let mut outer = Rect::default();
    let mut origin = Point::default();
    // All calls are reads of this window's monitor/client geometry; no activation or movement.
    unsafe {
        let monitor = MonitorFromWindow(hwnd, 2); // MONITOR_DEFAULTTONEAREST
        if monitor == 0 || GetMonitorInfoW(monitor, &mut info) == 0
            || GetClientRect(hwnd, &mut client) == 0 || GetWindowRect(hwnd, &mut outer) == 0
            || ClientToScreen(hwnd, &mut origin) == 0 { return None; }
    }
    let bottom_border = (outer.bottom - origin.y - client.bottom).max(0);
    Some(super::compact::height_limit(
        (info.work.bottom - bottom_border) as f32 / scale, origin.y as f32 / scale, gap))
}

#[link(name = "user32")]
unsafe extern "system" {
    fn SetWindowRgn(hwnd: isize, region: isize, redraw: i32) -> i32;
    fn GetWindowLongW(hwnd: isize, index: i32) -> i32;
}
#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateRoundRectRgn(left: i32, top: i32, right: i32, bottom: i32, width: i32, height: i32) -> isize;
    fn CreateRectRgn(left: i32, top: i32, right: i32, bottom: i32) -> isize;
    fn DeleteObject(object: isize) -> i32;
}

/// Owns no HRGN: successful SetWindowRgn transfers ownership to Windows.
/// Per-panel cache avoids native shape changes on every caret blink/frame.
#[derive(Default)]
pub(super) struct ShellState {
    attempted: Option<(isize, super::shell_shape::Shape)>,
    composited: Option<isize>,
}
impl ShellState {
    pub fn sync(&mut self, window: &Window, radius: f32) {
        let Ok(handle) = HasWindowHandle::window_handle(window) else { return; };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else { return; };
        let hwnd = handle.hwnd.get();
        if self.composited == Some(hwnd) { return; }
        // WS_EX_NOREDIRECTIONBITMAP identifies GPUI's premultiplied-alpha
        // DirectComposition surface. Let its shader's fractional edge coverage
        // reach DWM; a GDI HRGN would reduce that edge to a binary staircase.
        if unsafe { GetWindowLongW(hwnd, -20) } & 0x0020_0000 != 0 {
            self.composited = Some(hwnd);
            crate::record(serde_json::json!({"event":"quick_shell_compositor_edge","hwnd":hwnd,"native_region":false}));
            return;
        }
        let mut client = Rect::default();
        let mut outer = Rect::default();
        let mut origin = Point::default();
        // Preserve the explicit GPUI_DISABLE_DIRECT_COMPOSITION compatibility
        // path, whose DXGI_ALPHA_MODE_IGNORE surface cannot expose alpha edges.
        // The ordinary GPU composition path above never installs a window region.
        unsafe {
            if GetClientRect(hwnd, &mut client) == 0 || GetWindowRect(hwnd, &mut outer) == 0
                || ClientToScreen(hwnd, &mut origin) == 0 { return; }
        }
        let Some(left) = origin.x.checked_sub(outer.left) else { return; };
        let Some(top) = origin.y.checked_sub(outer.top) else { return; };
        let Some(shape) = super::shell_shape::Shape::new(client.right, client.bottom,
            left, top, radius, window.scale_factor()) else { return; };
        if self.attempted == Some((hwnd, shape)) { return; }
        self.attempted = Some((hwnd, shape));
        unsafe {
            let region = if shape.diameter == 0 {
                CreateRectRgn(shape.left, shape.top, shape.right, shape.bottom)
            } else {
                CreateRoundRectRgn(shape.left, shape.top, shape.right, shape.bottom,
                    shape.diameter, shape.diameter)
            };
            if region == 0 {
                eprintln!("FilesMate quick shell: CreateRoundRectRgn failed: {}", std::io::Error::last_os_error());
            } else if SetWindowRgn(hwnd, region, 1) == 0 {
                let error = std::io::Error::last_os_error();
                DeleteObject(region); // Failure retains ownership in this process.
                eprintln!("FilesMate quick shell: SetWindowRgn failed: {error}");
            }
        }
    }
}

#[link(name="user32")]
unsafe extern "system" {
    fn GetCursorPos(p:*mut Point)->i32;
    fn ReleaseCapture()->i32;
    fn PostMessageW(hwnd:isize,msg:u32,wparam:usize,lparam:isize)->i32;
}

/// Delegate the drag loop to the native window manager. Posting avoids a nested
/// message loop inside GPUI dispatch. Never install hooks or move another HWND.
pub(super) fn begin_geometry(window:&Window, edge:Option<u8>)->bool {
    let Ok(handle)=HasWindowHandle::window_handle(window) else{return false};
    let RawWindowHandle::Win32(handle)=handle.as_raw() else{return false};
    let mut p=Point::default();
    unsafe {
        if GetCursorPos(&mut p)==0{return false;}
        let packed=(((p.y as u32 & 65535)<<16)|(p.x as u32 & 65535)) as isize;
        ReleaseCapture();
        PostMessageW(handle.hwnd.get(),0x0112,edge.map_or(0xf012,|edge|0xf000+usize::from(edge)),packed)!=0
    }
}

#[repr(C)]
#[derive(Default)]
struct GuiThreadInfo {
    size:u32,flags:u32,active:isize,focus:isize,capture:isize,menu_owner:isize,
    move_size:isize,caret:isize,caret_rect:Rect,
}
#[link(name="user32")]
unsafe extern "system" {fn GetGUIThreadInfo(thread:u32,info:*mut GuiThreadInfo)->i32;}
pub(super) fn native_sizing(w:&Window)->bool {
    let Ok(handle)=HasWindowHandle::window_handle(w) else{return false};
    let RawWindowHandle::Win32(handle)=handle.as_raw() else{return false};
    let mut info=GuiThreadInfo{size:std::mem::size_of::<GuiThreadInfo>() as u32,..Default::default()};
    unsafe{GetGUIThreadInfo(0,&mut info)!=0 && (info.flags & 2)!=0 && info.move_size==handle.hwnd.get()}
}
