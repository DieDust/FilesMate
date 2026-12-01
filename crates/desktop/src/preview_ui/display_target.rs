//! Select the current pointer monitor in physical screen coordinates. Per-monitor
//! logical origins cannot be compared across displays with different DPI scales.
use gpui::{App, DisplayId};
use super::window_placement;

#[derive(Debug)]
pub(crate) struct NativePlacement {
    pub before: window_placement::Rect, pub work: window_placement::Rect,
    pub requested: window_placement::Rect, pub actual: window_placement::Rect, pub contained: bool,
}

/// Position and show the just-created preview HWND without activating it. Rectangles
/// are actual outer physical screen pixels, including the non-client frame.
pub(super) fn place_and_show_new_window(hwnd: isize, display: Option<DisplayId>, preferred: Option<super::size_memory::Size>) -> std::io::Result<NativePlacement> {
    place_window(hwnd, display, preferred, true)
}

pub(super) fn resize_existing_window(hwnd: isize, preferred: super::size_memory::Size) -> std::io::Result<()> {
    place_window(hwnd, None, Some(preferred), false).map(|_| ())
}

#[cfg(windows)]
fn place_window(hwnd: isize, display: Option<DisplayId>, preferred: Option<super::size_memory::Size>, show: bool) -> std::io::Result<NativePlacement> {
    use std::{ffi::c_void, io};
    use window_placement::Rect;
    #[repr(C)] struct MonitorInfo { size: u32, monitor: Rect, work: Rect, flags: u32 }
    type Callback = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut Rect, isize) -> i32;
    #[link(name="user32")]
    unsafe extern "system" {
        fn EnumDisplayMonitors(dc:*mut c_void,clip:*const Rect,callback:Option<Callback>,data:isize)->i32;
        fn GetMonitorInfoW(monitor:*mut c_void,info:*mut MonitorInfo)->i32;
        fn GetWindowRect(hwnd:*mut c_void,rect:*mut Rect)->i32;
        fn GetClientRect(hwnd:*mut c_void,rect:*mut Rect)->i32;
        fn GetDpiForWindow(hwnd:*mut c_void)->u32;
        fn GetWindowThreadProcessId(hwnd:*mut c_void,pid:*mut u32)->u32;
        fn MonitorFromWindow(hwnd:*mut c_void,flags:u32)->*mut c_void;
        fn SetWindowPos(hwnd:*mut c_void,after:*mut c_void,x:i32,y:i32,width:i32,height:i32,flags:u32)->i32;
        fn SetThreadDpiAwarenessContext(context:isize)->isize;
    }
    #[link(name="kernel32")] unsafe extern "system" { fn GetCurrentProcessId()->u32; }
    unsafe extern "system" fn collect(monitor:*mut c_void,_:*mut c_void,_:*mut Rect,data:isize)->i32 {
        unsafe { (&mut *(data as *mut Vec<*mut c_void>)).push(monitor); } 1
    }
    let hwnd = hwnd as *mut c_void;
    let mut pid=0; let mut monitors=Vec::<*mut c_void>::new();
    unsafe {
        if GetWindowThreadProcessId(hwnd,&mut pid)==0 || pid!=GetCurrentProcessId() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied,"preview HWND is not owned by this process"));
        }
    }
    // GetWindowRect is DPI-virtualized for unaware callers. Match GPUI's PMv2
    // manifest explicitly for this short native operation, then restore the caller.
    struct Dpi(isize);
    impl Drop for Dpi { fn drop(&mut self) { unsafe { SetThreadDpiAwarenessContext(self.0); } } }
    let previous=unsafe {SetThreadDpiAwarenessContext(-4)};
    if previous==0 {return Err(io::Error::last_os_error());}
    let _dpi=Dpi(previous);
    unsafe {
        if EnumDisplayMonitors(std::ptr::null_mut(),std::ptr::null(),Some(collect),&mut monitors as *mut _ as isize)==0 {
            return Err(io::Error::last_os_error());
        }
    }
    let monitor = if let Some(id) = display {
        monitors.get(u32::from(id) as usize).copied().ok_or_else(||io::Error::other("target preview monitor is no longer present"))?
    } else { unsafe { MonitorFromWindow(hwnd,2) } }; // MONITOR_DEFAULTTONEAREST for an absent fallback ID only.
    let mut info=MonitorInfo{size:std::mem::size_of::<MonitorInfo>() as u32,monitor:Rect::default(),work:Rect::default(),flags:0};
    let mut before=Rect::default();
    unsafe {
        if monitor.is_null() || GetMonitorInfoW(monitor,&mut info)==0 || GetWindowRect(hwnd,&mut before)==0 {
            return Err(io::Error::last_os_error());
        }
    }
    let mut desired=before;
    if let Some(preferred)=preferred {
        let mut client=Rect::default();let dpi=unsafe{GetDpiForWindow(hwnd)} as f32/96.;
        if unsafe{GetClientRect(hwnd,&mut client)}==0{return Err(io::Error::last_os_error());}
        let frame=[before.width()-client.width(),before.height()-client.height()];
        let fitted=super::size_memory::restore(super::size_memory::Record{schema:1,size:preferred},[info.work.width(),info.work.height()],frame,dpi)
            .ok_or_else(||io::Error::other("invalid preview preferred-size geometry"))?;
        let width=(f64::from(fitted.width)*f64::from(dpi)).floor() as i64+frame[0];
        let height=(f64::from(fitted.height)*f64::from(dpi)).floor() as i64+frame[1];
        desired=Rect{left:0,top:0,right:i32::try_from(width.min(info.work.width())).map_err(|_|io::Error::other("preview width overflow"))?,bottom:i32::try_from(height.min(info.work.height())).map_err(|_|io::Error::other("preview height overflow"))?};
    }
    let requested = (if show { window_placement::centered(desired, info.work) }
        else { window_placement::anchored(desired, info.work, before) })
        .ok_or_else(|| io::Error::other("invalid preview work-area geometry"))?;
    let mut actual=Rect::default();
    unsafe {
        // Show in the same call so GPUI activation sees an already-positioned window.
        let flags = 0x0010 | 0x0004 | if show { 0x0040 } else { 0 }; // NOACTIVATE | NOZORDER | SHOWWINDOW
        if ((show || requested != before) && SetWindowPos(hwnd,std::ptr::null_mut(),requested.left,requested.top,
            requested.width() as i32,requested.height() as i32,flags)==0) || GetWindowRect(hwnd,&mut actual)==0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(NativePlacement{before,work:info.work,requested,actual,contained:info.work.contains(actual)})
}
#[cfg(not(windows))]
fn place_window(_: isize, _: Option<DisplayId>, _: Option<super::size_memory::Size>, _: bool) -> std::io::Result<NativePlacement> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
struct Rect { left: i32, top: i32, right: i32, bottom: i32 }
fn containing(monitors: &[Rect], x: i32, y: i32) -> Option<usize> {
    monitors.iter().position(|r| r.left <= x && x < r.right && r.top <= y && y < r.bottom)
}

#[cfg(windows)]
fn pointer_monitor() -> Option<usize> {
    use std::ffi::c_void;
    #[repr(C)] struct Point { x: i32, y: i32 }
    type Callback = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut Rect, isize) -> i32;
    #[link(name = "user32")]
    unsafe extern "system" { fn GetCursorPos(point: *mut Point) -> i32; }
    #[link(name = "user32")]
    unsafe extern "system" { fn EnumDisplayMonitors(hdc: *mut c_void, clip: *const Rect, callback: Option<Callback>, data: isize) -> i32; }
    unsafe extern "system" fn collect(_: *mut c_void, _: *mut c_void, rect: *mut Rect, data: isize) -> i32 {
        if rect.is_null() { return 0; }
        unsafe { (&mut *(data as *mut Vec<Rect>)).push(*rect); }
        1
    }
    let mut point = Point { x: 0, y: 0 }; let mut monitors = Vec::<Rect>::new();
    unsafe {
        if GetCursorPos(&mut point) == 0 || EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(collect), &mut monitors as *mut _ as isize) == 0 { return None; }
    }
    containing(&monitors, point.x, point.y)
}

pub(super) fn current(cx: &App, fallback: Option<DisplayId>) -> Option<DisplayId> {
    let displays = cx.displays();
    // Vendored WindowsDisplay::displays uses the same unfiltered native monitor
    // enumeration as DisplayId. Sample afresh instead of using Browser's startup ID.
    #[cfg(windows)]
    if let Some(index) = pointer_monitor() {
        if let Some(display) = displays.iter().find(|d| u32::from(d.id()) as usize == index) { return Some(display.id()); }
    }
    fallback.filter(|id| displays.iter().any(|d| d.id() == *id))
        .or_else(|| cx.primary_display().map(|d| d.id()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn physical_monitors_include_negative_origins_and_shared_edges() {
        // A 150% monitor left of a 175% primary and a 100% portrait monitor
        // above it: physical rectangles are unambiguous regardless of DIP origins.
        let monitors = [Rect { left:-2560,top:0,right:0,bottom:1440 }, Rect { left:0,top:0,right:3840,bottom:2160 },
            Rect { left:0,top:-1920,right:1080,bottom:0 }];
        for (x,y,expected) in [(-1,100,Some(0)),(0,100,Some(1)),(100,-1,Some(2)),(3839,2159,Some(1)),(3840,2160,None)] {
            assert_eq!(containing(&monitors,x,y),expected);
        }
    }
}
