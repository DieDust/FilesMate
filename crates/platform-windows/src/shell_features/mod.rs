//! Shell adapters share the existing captured request and identity preparation.
pub mod cloud_locations;
pub mod home;
pub mod known_locations;
pub mod launch;
pub mod open_with;
pub mod shortcut;

// Share is registered by the integration patch after enabling the WinRT features.
pub use launch::{execute_explorer, execute_terminal, execute_explorer_scoped, execute_terminal_scoped};
pub use open_with::{execute_open_with, execute_open_with_scoped, run_open_with_helper_if_requested};

use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
use windows::{
    Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{KNOWN_FOLDER_FLAG, SHGetKnownFolderPath},
    },
    core::GUID,
};

pub(crate) fn known_folder(id: &GUID) -> Result<PathBuf, String> {
    known_folder_with_flags(id, KNOWN_FOLDER_FLAG(0))
}

fn known_folder_with_flags(id: &GUID, flags: KNOWN_FOLDER_FLAG) -> Result<PathBuf, String> {
    let value = unsafe { SHGetKnownFolderPath(id, flags, None) }
        .map_err(|e| e.to_string())?;
    // Keep the allocation bounded, preserve UTF-16 and always free the COM buffer.
    let result = unsafe {
        let mut length = 0;
        while length < 32768 && *value.0.add(length) != 0 {
            length += 1;
        }
        if length == 32768 {
            Err("Windows known-folder path exceeds budget".into())
        } else {
            Ok(PathBuf::from(OsString::from_wide(
                std::slice::from_raw_parts(value.0, length),
            )))
        }
    };
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    result
}
