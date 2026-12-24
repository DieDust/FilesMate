//! Anchor the transfer hub to the invoking FilesMate window in physical screen pixels.
use crate::preview_window::window_placement::{Rect, anchored, centered};
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    UI::WindowsAndMessaging::{
        GetWindowRect, IsIconic, IsZoomed, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW,
        SetWindowPos,
    },
};

fn over_owner(outer: Rect, owner: Rect, work: Rect) -> Option<Rect> {
    let fitted = centered(outer, work)?;
    if owner.width() <= 0 || owner.height() <= 0 {
        return None;
    }
    // A small owner must not shrink the hub. Only the work area limits its size.
    let left = i64::from(owner.left) + (owner.width() - fitted.width()) / 2;
    let top = i64::from(owner.top) + (owner.height() - fitted.height()) / 2;
    let anchor = Rect {
        left: left.clamp(work.left.into(), work.right.into()) as i32,
        top: top.clamp(work.top.into(), work.bottom.into()) as i32,
        ..fitted
    };
    anchored(fitted, work, anchor)
}

fn rect(r: RECT) -> Rect {
    Rect {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

fn bounds(hwnd: HWND) -> Option<Rect> {
    let mut frame = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut frame) }.ok()?;
    Some(rect(frame))
}

pub(super) fn position(hub: isize, owner: isize, show: bool) -> Option<()> {
    if hub == 0 || owner == 0 || hub == owner {
        return None;
    }
    let hub = HWND(hub as *mut _);
    let owner = HWND(owner as *mut _);
    if unsafe { IsIconic(owner).as_bool() || IsIconic(hub).as_bool() || IsZoomed(hub).as_bool() } {
        return None;
    }
    let monitor = unsafe { MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let owner = bounds(owner)?;
    let work = rect(info.rcWork);
    let mut flags = SWP_NOACTIVATE | SWP_NOZORDER;
    if show {
        flags |= SWP_SHOWWINDOW;
    }
    // Moving a reused window across screens can synchronously resize it on WM_DPICHANGED.
    // Re-read the resulting outer size once, without moving it on subsequent repaints.
    for _ in 0..2 {
        let before = bounds(hub)?;
        let target = over_owner(before, owner, work)?;
        if before == target && !flags.contains(SWP_SHOWWINDOW) {
            break;
        }
        unsafe {
            SetWindowPos(
                hub,
                None,
                target.left,
                target.top,
                target.width() as i32,
                target.height() as i32,
                flags,
            )
        }
        .ok()?;
        flags &= !SWP_SHOWWINDOW;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn follows_the_current_owner_instead_of_the_screen_center() {
        let work = rect(0, 0, 3168, 1380);
        let owner = rect(37, 50, 1177, 862);
        let hub = rect(1317, 373, 1852, 1068);
        assert_eq!(over_owner(hub, owner, work), Some(rect(339, 108, 874, 803)));
        let other = rect(1890, 510, 3030, 1322);
        assert_eq!(
            over_owner(hub, other, work),
            Some(rect(2192, 568, 2727, 1263))
        );
    }

    #[test]
    fn keeps_a_larger_hub_visible_on_a_negative_origin_monitor_with_a_taskbar() {
        let work = rect(-1880, 44, 0, 1080);
        let hub = rect(0, 0, 535, 695);
        assert_eq!(
            over_owner(hub, rect(-2000, 0, -1600, 500), work),
            Some(rect(-1880, 44, -1345, 739))
        );
        assert_eq!(
            over_owner(hub, rect(-360, 600, 0, 1100), work),
            Some(rect(-535, 385, 0, 1080))
        );
        let small = rect(20, 10, 420, 610);
        assert_eq!(over_owner(hub, work, small), Some(small));
        assert_eq!(over_owner(hub, Rect::default(), work), None);
    }
}
