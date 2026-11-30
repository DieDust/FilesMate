//! Narrow Windows FILE_CREATE operation: return the newly created directory's
//! no-delete handle atomically. Never FILE_OPEN_IF, never follow a child reparse.
use std::{ffi::{c_void, OsStr}, fs::{File, OpenOptions}, io,
    os::windows::{ffi::OsStrExt, fs::{MetadataExt, OpenOptionsExt}, io::{AsRawHandle, FromRawHandle}},
    path::Path, ptr};
#[repr(C)]
struct UnicodeString { length: u16, maximum_length: u16, buffer: *const u16 }
#[repr(C)]
struct ObjectAttributes { length: u32, root: *mut c_void, name: *const UnicodeString,
    attributes: u32, security: *mut c_void, quality: *mut c_void }
#[repr(C)]
#[derive(Default)]
struct IoStatus { status: usize, information: usize }
#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtCreateFile(out: *mut *mut c_void, access: u32, object: *const ObjectAttributes,
        status: *mut IoStatus, allocation: *const i64, attributes: u32, share: u32,
        disposition: u32, options: u32, ea: *const c_void, ea_length: u32) -> i32;
    fn RtlNtStatusToDosError(status: i32) -> u32;
}
pub(super) fn create_directory(parent: &Path, parent_id: fm_contracts::FileId, name: &OsStr) -> io::Result<File> {
    // The caller already holds the complete existing no-follow parent lease.
    // Reopen only that pinned parent and verify its identity before relative create.
    let parent = OpenOptions::new().access_mode(0x00100081).share_mode(1)
        .custom_flags(0x02000000 | 0x00200000).open(parent)?;
    let metadata = parent.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0
        || fm_platform_windows::identity(&parent)? != parent_id {
        return Err(io::Error::other("Fresh index parent identity changed"));
    }
    let text = name.to_str().ok_or_else(|| io::Error::other("Fresh index name must be Unicode"))?;
    if text.is_empty() || text == "." || text == ".." || text.ends_with([' ', '.'])
        || text.chars().any(|c| c < ' ' || "\\/:*?\"<>|".contains(c)) {
        return Err(io::Error::other("Fresh index needs one ordinary directory name"));
    }
    let wide = name.encode_wide().collect::<Vec<_>>();
    let length = u16::try_from(wide.len().checked_mul(2)
        .ok_or_else(|| io::Error::other("Fresh index name length overflow"))?).map_err(io::Error::other)?;
    let name = UnicodeString { length, maximum_length: length, buffer: wide.as_ptr() };
    let object = ObjectAttributes { length: std::mem::size_of::<ObjectAttributes>() as u32,
        root: parent.as_raw_handle(), name: &name, attributes: 0x40 | 0x1000,
        security: ptr::null_mut(), quality: ptr::null_mut() };
    let mut status = IoStatus::default(); let mut handle = ptr::null_mut();
    // SYNCHRONIZE|READ_ATTRIBUTES|LIST_DIRECTORY, share READ only (no delete),
    // FILE_CREATE=2, DIRECTORY_FILE|SYNCHRONOUS_IO_NONALERT|OPEN_REPARSE_POINT.
    let result = unsafe { NtCreateFile(&mut handle, 0x00100081, &object, &mut status,
        ptr::null(), 0, 1, 2, 0x1 | 0x20 | 0x00200000, ptr::null(), 0) };
    if result != 0 { return Err(io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(result) } as i32)); }
    if handle.is_null() || handle as isize == -1 { return Err(io::Error::other("Fresh index create returned no handle")); }
    let file = unsafe { File::from_raw_handle(handle) };
    let metadata = file.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 || status.information != 2 {
        return Err(io::Error::other("Fresh index create did not return a newly created ordinary directory"));
    }
    Ok(file)
}
