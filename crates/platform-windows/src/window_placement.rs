//! Store the restorable rectangle and the actual display independently of the show state.
use serde::{Deserialize, Serialize};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT},
        Graphics::Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
            MONITORINFOEXW, MonitorFromWindow,
        },
        UI::WindowsAndMessaging::{
            GetWindowPlacement, GetWindowThreadProcessId, IsZoomed, SW_HIDE, SW_SHOWMAXIMIZED,
            SetWindowPlacement, ShowWindow, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
        },
    },
    core::BOOL,
};

pub const KEY: &str = "main_window_placement_v1";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Saved {
    display: String,
    /// Normal bounds in WINDOWPLACEMENT workspace coordinates.
    normal: [i32; 4],
    origin: [i32; 2],
    maximized: bool,
}

struct Monitor {
    name: String,
    work: [i32; 4],
    primary: bool,
}

fn monitor(handle: HMONITOR) -> Option<Monitor> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if !unsafe { GetMonitorInfoW(handle, &mut info.monitorInfo) }.as_bool() {
        return None;
    }
    let end = info
        .szDevice
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(info.szDevice.len());
    let monitor = info.monitorInfo.rcMonitor;
    let work = info.monitorInfo.rcWork;
    // Match WINDOWPLACEMENT coordinates, whose local origin excludes the
    // monitor's taskbar inset. Keep the usable dimensions of the work area.
    let work = [
        monitor.left,
        monitor.top,
        monitor
            .left
            .checked_add(work.right.checked_sub(work.left)?)?,
        monitor
            .top
            .checked_add(work.bottom.checked_sub(work.top)?)?,
    ];
    Some(Monitor {
        name: String::from_utf16_lossy(&info.szDevice[..end]),
        work,
        primary: info.monitorInfo.dwFlags & 1 != 0,
    })
}

fn owned(window: isize) -> Option<HWND> {
    let hwnd = HWND(window as *mut _);
    let mut pid = 0;
    let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    (thread != 0 && pid == std::process::id()).then_some(hwnd)
}

fn native() -> WINDOWPLACEMENT {
    WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    }
}

pub fn capture(window: isize) -> Option<Saved> {
    let hwnd = owned(window)?;
    let mut placement = native();
    unsafe { GetWindowPlacement(hwnd, &mut placement) }.ok()?;
    let monitor = monitor(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })?;
    let RECT {
        left,
        top,
        right,
        bottom,
    } = placement.rcNormalPosition;
    dimensions([left, top, right, bottom])?;
    Some(Saved {
        display: monitor.name,
        normal: [left, top, right, bottom],
        origin: [monitor.work[0], monitor.work[1]],
        maximized: placement.showCmd == SW_SHOWMAXIMIZED.0 as u32
            || placement.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0,
    })
}

fn dimensions(rect: [i32; 4]) -> Option<(i64, i64)> {
    let width = i64::from(rect[2]) - i64::from(rect[0]);
    let height = i64::from(rect[3]) - i64::from(rect[1]);
    (width > 0 && height > 0).then_some((width, height))
}

fn fitting(saved: &Saved, monitors: &[Monitor]) -> Option<[i32; 4]> {
    let same = monitors.iter().find(|m| m.name == saved.display);
    let display = same
        .or_else(|| monitors.iter().find(|m| m.primary))
        .or_else(|| monitors.first())?;
    let (width, height) = dimensions(saved.normal)?;
    let (available_width, available_height) = dimensions(display.work)?;
    let width = width.min(available_width);
    let height = height.min(available_height);
    let [left, top, right, bottom] = display.work.map(i64::from);
    let relative = |coordinate: i32, origin: i32| i64::from(coordinate) - i64::from(origin);
    let x = if same.is_some() {
        (left + relative(saved.normal[0], saved.origin[0])).clamp(left, right - width)
    } else {
        left + (available_width - width) / 2
    };
    let y = if same.is_some() {
        (top + relative(saved.normal[1], saved.origin[1])).clamp(top, bottom - height)
    } else {
        top + (available_height - height) / 2
    };
    Some([x as i32, y as i32, (x + width) as i32, (y + height) as i32])
}

/// Apply the remembered normal bounds while the new window is still hidden.
/// The returned flag tells the caller to show it maximized after initialization.
pub fn restore_hidden(window: isize, saved: &Saved) -> Option<bool> {
    let hwnd = owned(window)?;
    let mut monitors: Vec<Monitor> = Vec::new();
    unsafe extern "system" fn add(handle: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let monitors = unsafe { &mut *(data.0 as *mut Vec<Monitor>) };
        if let Some(device) = monitor(handle) {
            monitors.push(device);
        }
        BOOL(1)
    }
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(add),
            LPARAM((&mut monitors as *mut Vec<Monitor>) as isize),
        )
    };
    let [left, top, right, bottom] = fitting(saved, &monitors)?;
    let placement = WINDOWPLACEMENT {
        showCmd: SW_HIDE.0 as u32,
        rcNormalPosition: RECT {
            left,
            top,
            right,
            bottom,
        },
        ..native()
    };
    unsafe { SetWindowPlacement(hwnd, &placement) }.ok()?;
    Some(saved.maximized)
}

pub fn show_maximized(window: isize) -> bool {
    let Some(hwnd) = owned(window) else {
        return false;
    };
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWMAXIMIZED);
        IsZoomed(hwnd).as_bool()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved() -> Saved {
        Saved {
            display: "second".into(),
            normal: [-1720, 140, -520, 960],
            origin: [-1920, 0],
            maximized: true,
        }
    }

    fn primary() -> Monitor {
        Monitor {
            name: "primary".into(),
            work: [0, 0, 1600, 1000],
            primary: true,
        }
    }

    #[test]
    fn reopens_on_a_left_hand_monitor_with_the_normal_rectangle_intact() {
        let second = Monitor {
            name: "second".into(),
            work: [-1920, 0, 0, 1040],
            primary: false,
        };
        assert_eq!(
            fitting(&saved(), &[primary(), second]),
            Some(saved().normal)
        );
    }

    #[test]
    fn the_same_monitor_can_move_above_or_to_the_right() {
        let moved = Monitor {
            name: "second".into(),
            work: [1600, -460, 3320, 580],
            primary: false,
        };
        assert_eq!(
            fitting(&saved(), &[primary(), moved]),
            Some([1800, -320, 3000, 500])
        );
    }

    #[test]
    fn a_removed_monitor_falls_back_to_the_primary_and_fits_the_work_area() {
        let small = Monitor {
            name: "primary".into(),
            work: [0, 0, 1000, 700],
            primary: true,
        };
        assert_eq!(fitting(&saved(), &[small]), Some([0, 0, 1000, 700]));
        assert_eq!(fitting(&saved(), &[]), None);
    }

    #[test]
    fn invalid_saved_bounds_are_ignored() {
        let bad = Saved {
            normal: [3, 2, 1, 0],
            ..saved()
        };
        assert_eq!(fitting(&bad, &[primary()]), None);
    }
}
