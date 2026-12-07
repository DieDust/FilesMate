use std::{os::windows::ffi::OsStrExt, path::Path};

use anyhow::{Result, ensure};
use windows::{
    Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
    core::PCWSTR,
};

pub(crate) struct VersionInfo(Vec<u32>);

impl VersionInfo {
    pub(crate) fn read(executable: &Path) -> Result<Self> {
        let filename: Vec<_> = executable.as_os_str().encode_wide().chain([0]).collect();
        let filename = PCWSTR(filename.as_ptr());
        let size = unsafe { GetFileVersionInfoSizeW(filename, None) };
        ensure!(
            (1..=65_536).contains(&size),
            "Missing or invalid version resource in {}",
            executable.display()
        );
        let mut resource = vec![0u32; (size as usize).div_ceil(4)];
        unsafe { GetFileVersionInfoW(filename, None, size, resource.as_mut_ptr().cast())? };
        Ok(Self(resource))
    }

    pub(crate) fn string(&self, query: PCWSTR) -> Result<String> {
        let mut value = std::ptr::null_mut();
        let mut words = 0;
        let found = unsafe {
            VerQueryValueW(self.0.as_ptr().cast(), query, &mut value, &mut words).as_bool()
        };
        let start = self.0.as_ptr() as usize;
        let count = words as usize;
        ensure!(
            found
                && count > 0
                && (value as usize).is_multiple_of(2)
                && (value as usize).checked_sub(start).is_some_and(|offset| {
                    offset <= self.0.len() * 4 && count <= (self.0.len() * 4 - offset) / 2
                }),
            "Missing or invalid executable version property"
        );
        // VerQueryValueW returns a UTF-16 string borrowed from the version buffer.
        let wide = unsafe { std::slice::from_raw_parts(value.cast::<u16>(), count) };
        Ok(String::from_utf16(wide)?.trim_end_matches('\0').to_owned())
    }
}
