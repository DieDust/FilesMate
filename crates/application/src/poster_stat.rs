//! Optional metadata-only Windows lookup for an already-cached folder video poster.
use fm_contracts::FileId;
use std::path::Path;

#[cfg(windows)]
pub(super) fn version(path: &Path) -> Option<(FileId, u64, u128)> {
    use std::{ffi::c_void, mem::{size_of, transmute}, os::windows::ffi::OsStrExt, sync::OnceLock};
    #[repr(C)]
    #[derive(Default)]
    struct Basic {
        id: i64, creation: i64, access: i64, write: i64, change: i64, allocated: i64, size: i64,
        attributes: u32, tag: u32, links: u32, device: u32, characteristics: u32, reserved: u32,
        volume: i64, id128: [u8; 16],
    }
    type Query = unsafe extern "system" fn(*const u16, i32, *mut c_void, u32) -> i32;
    #[link(name="kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    }
    static QUERY: OnceLock<Option<Query>> = OnceLock::new();
    let query = (*QUERY.get_or_init(|| {
        let kernel: Vec<u16> = "kernel32.dll".encode_utf16().chain(Some(0)).collect();
        // Resolve only an already-loaded system DLL. Older Windows uses the ordinary video badge.
        let module = unsafe { GetModuleHandleW(kernel.as_ptr()) };
        if module.is_null() { return None; }
        let symbol = unsafe { GetProcAddress(module, c"GetFileInformationByName".as_ptr().cast()) };
        if symbol.is_null() { None } else { Some(unsafe { transmute::<*mut c_void, Query>(symbol) }) }
    }))?;
    let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
    if name.contains(&0) { return None; }
    name.push(0);
    let mut info = Basic::default();
    // FILE_STAT_BASIC_INFORMATION / FileStatBasicByNameInfo, WinBase.h. No media handle.
    if unsafe { query(name.as_ptr(), 3, (&mut info as *mut Basic).cast(), size_of::<Basic>() as u32) } == 0
        || info.attributes & (0x10 | 0x400) != 0 || info.id == 0 { return None; }
    let stamp = u64::try_from(info.write).ok()?.checked_sub(116_444_736_000_000_000)?;
    Some((FileId { volume: info.volume as u32 as u64, object: info.id as u64 },
          u64::try_from(info.size).ok()?, u128::from(stamp)*100))
}

#[cfg(not(windows))]
pub(super) fn version(_: &Path) -> Option<(FileId, u64, u128)> { None }
