//! Windows network-drive mapping, owned by the requesting FilesMate window.

use std::{io, sync::Mutex};
use windows::Win32::{
    Foundation::{ERROR_CANCELLED, HWND},
    UI::WindowsAndMessaging::IsWindow,
};

#[link(name = "mpr")]
unsafe extern "system" {
    fn WNetConnectionDialog(owner: HWND, resource_type: u32) -> u32;
}

static MAPPING_DIALOG: Mutex<()> = Mutex::new(());

pub fn map_drive_dialog(owner: isize) -> io::Result<bool> {
    let Ok(_dialog) = MAPPING_DIALOG.try_lock() else {
        return Ok(false);
    };
    let owner = HWND(owner as _);
    if !unsafe { IsWindow(Some(owner)) }.as_bool() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid dialog owner",
        ));
    }

    const RESOURCETYPE_DISK: u32 = 1;
    match unsafe { WNetConnectionDialog(owner, RESOURCETYPE_DISK) } {
        0 => Ok(true),
        code if code == u32::MAX || code == ERROR_CANCELLED.0 => Ok(false),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}
