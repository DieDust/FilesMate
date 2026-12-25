//! Real Shell COM menus run only in fm-shell-menu-host.exe, never in the GPUI process.
//! Process isolation contains crashes/hangs; it is not a security sandbox for extensions.
/// A new menu can be requested after the previous worker finishes closing.
pub const CLEANUP_PENDING: &str = "Previous menu cleanup is still pending";
pub const MENU_BUSY: &str = "Another native Shell menu is still active";
pub const MENU_TIMEOUT: &str = "Native Shell menu timed out";
#[cfg(windows)]
mod capture;
#[cfg(windows)]
pub use capture::capture_roots_scoped;
mod protocol;
mod projection;
pub use protocol::{Event, HostAction, Item, MenuIcon, Mode, PackageBranch, Request, Snapshot, Target, VERSION};
#[cfg(windows)]
mod client;
#[cfg(windows)]
mod helper;
#[cfg(windows)]
mod early;
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod menu_icon;
#[cfg(windows)]
pub(crate) use menu_icon::read_bitmap;
#[cfg(windows)]
mod packaged;
#[cfg(windows)]
mod prepare;
#[cfg(windows)]
pub use client::{InvocationOutcome, Session, helper_slot_busy, prewarm_helper, start, start_notifying};

/// A Shell handler can set the shared Windows wait cursor during discovery.
/// Ask our client window to restore its own cursor without touching other windows.
#[cfg(windows)]
pub fn restore_query_cursor(owner: isize) {
    use windows::Win32::{
        Foundation::{HWND, LPARAM, RECT, WPARAM},
        Graphics::Gdi::ScreenToClient,
        System::Threading::GetCurrentThreadId,
        UI::WindowsAndMessaging::*,
    };
    let owner = HWND(owner as *mut _);
    let mut cursor = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, ..Default::default() };
    unsafe {
        if GetCursorInfo(&mut cursor).is_err() || WindowFromPoint(cursor.ptScreenPos) != owner
            || GetWindowThreadProcessId(owner, None) != GetCurrentThreadId()
            || ![IDC_WAIT, IDC_APPSTARTING].into_iter().any(|id| LoadCursorW(None, id).ok() == Some(cursor.hCursor))
        {
            return;
        }
        let mut point = cursor.ptScreenPos;
        let mut client = RECT::default();
        if ScreenToClient(owner, &mut point).as_bool() && GetClientRect(owner, &mut client).is_ok()
            && point.x >= client.left && point.x < client.right && point.y >= client.top && point.y < client.bottom
        {
            SendMessageW(owner, WM_SETCURSOR, Some(WPARAM(owner.0 as usize)), Some(LPARAM(HTCLIENT as isize)));
        }
    }
}

/// Entry point for the dedicated binary. Never call this inside an application window.
#[cfg(windows)]
pub fn helper_main() -> i32 {
    helper::run()
}

#[cfg(all(test, windows))]
mod tests;
