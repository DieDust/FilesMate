//! Real Shell COM menus run only in fm-shell-menu-host.exe, never in the GPUI process.
//! Process isolation contains crashes/hangs; it is not a security sandbox for extensions.
#[cfg(windows)]
mod capture;
#[cfg(windows)]
pub use capture::capture_roots_scoped;
mod protocol;
mod projection;
pub use protocol::{Event, Item, MenuIcon, Mode, Request, Snapshot, Target, VERSION};
#[cfg(windows)]
mod client;
#[cfg(windows)]
mod helper;
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod menu_icon;
#[cfg(windows)]
mod packaged;
#[cfg(windows)]
mod prepare;
#[cfg(windows)]
pub use client::{Session, helper_slot_busy, start};

/// Entry point for the dedicated binary. Never call this inside an application window.
#[cfg(windows)]
pub fn helper_main() -> i32 {
    helper::run()
}

#[cfg(all(test, windows))]
mod tests;
