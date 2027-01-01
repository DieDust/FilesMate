#[cfg(windows)]
pub mod directory_snapshot;
#[cfg(windows)]
pub mod source_snapshot;
#[cfg(windows)]
pub mod move_metadata;
#[cfg(windows)]
pub mod private_directory;
pub mod media_preview;
pub mod shell_inventory;
pub mod program_catalog;
pub mod system_integration;
#[cfg(windows)]
pub mod shell_reveal;
pub mod app_compatibility;
pub mod quick_hotkey;
pub mod shell_menu;
#[cfg(windows)]
pub mod tray;
mod media_stream;
pub mod ntfs;
#[cfg(windows)]
pub mod ntfs_service;
#[cfg(windows)]
pub mod ntfs_space;
pub mod office_preview;
pub mod thumbnail_preview;
pub mod system_icons;
use fm_contracts::{FileId, LocatedFile};
#[cfg(windows)]
pub mod accessibility;
#[cfg(windows)]
pub mod window_observer;
#[cfg(windows)]
pub mod window_placement;
#[cfg(windows)]
pub mod dialog_companion;
#[cfg(windows)]
pub mod elevation;
#[cfg(windows)]
use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle};
use std::{
    fs::{File, OpenOptions},
    io,
    path::Path,
};
#[cfg(windows)]
use windows::{
    Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_DISPOSITION_INFO, FileDispositionInfo,
            GetFileInformationByHandle, MoveFileW, SetFileInformationByHandle,
        },
    },
    core::PCWSTR,
};

pub fn locate(path: &Path) -> io::Result<LocatedFile> {
    let file = open_metadata(path)?;
    Ok(LocatedFile {
        id: identity(&file)?,
        path: path.to_path_buf(),
    })
}
/// Identity and metadata come from one handle, including reparse objects themselves.
/// One query supplies identity and metadata from the same no-follow handle.
#[cfg(windows)]
pub fn inspect(path: &Path) -> io::Result<fm_contracts::Entry> {
    let file = open_metadata(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(metadata_windows_error)?;
    let time = |t: windows::Win32::Foundation::FILETIME| {
        let ticks = ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
        ticks.checked_sub(116_444_736_000_000_000).map(|ticks| ticks / 10_000)
    };
    Ok(fm_contracts::Entry {
        details: fm_contracts::EntryDetails {
            verification: fm_contracts::EntryVerification::HandleVerified,
            created_ms: time(info.ftCreationTime),
            accessed_ms: time(info.ftLastAccessTime),
            attributes: Some(info.dwFileAttributes),
        },
        file: LocatedFile {
            id: FileId {
                volume: info.dwVolumeSerialNumber as u64,
                object: ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
            },
            path: path.to_path_buf(),
        },
        name: path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned(),
        is_dir: info.dwFileAttributes & 0x10 != 0,
        is_link: info.dwFileAttributes & 0x400 != 0,
        size: ((info.nFileSizeHigh as u64) << 32) | info.nFileSizeLow as u64,
        modified_ms: time(info.ftLastWriteTime).unwrap_or(0),
    })
}
#[cfg(not(windows))]
pub fn inspect(path: &Path) -> io::Result<fm_contracts::Entry> {
    let file = open_metadata(path)?;
    let metadata = file.metadata()?;
    #[cfg(windows)]
    let (is_dir, is_link) = {
        use std::os::windows::fs::MetadataExt;
        (
            metadata.file_attributes() & 0x10 != 0,
            metadata.file_attributes() & 0x400 != 0,
        )
    };
    #[cfg(not(windows))]
    let (is_dir, is_link) = (metadata.is_dir(), metadata.file_type().is_symlink());
    let time = |t: io::Result<std::time::SystemTime>| {
        t.ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|t| t.as_millis().min(u64::MAX as u128) as u64)
    };
    #[cfg(windows)]
    let attributes = {
        use std::os::windows::fs::MetadataExt;
        Some(metadata.file_attributes())
    };
    #[cfg(not(windows))]
    let attributes = None;
    Ok(fm_contracts::Entry {
        details: fm_contracts::EntryDetails {
            verification: fm_contracts::EntryVerification::HandleVerified,
            created_ms: time(metadata.created()),
            accessed_ms: time(metadata.accessed()),
            attributes,
        },
        file: LocatedFile {
            id: identity(&file)?,
            path: path.to_path_buf(),
        },
        name: path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned(),
        is_dir,
        is_link,
        size: metadata.len(),
        modified_ms: metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|t| t.as_millis().min(u64::MAX as u128) as u64)
            .unwrap_or(0),
    })
}
/// Best effort only: the owned job retains its slot until the OS call actually returns.
#[cfg(windows)]
pub fn cancel_thread_io(thread: &std::thread::JoinHandle<()>) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CancelSynchronousIo(thread: *mut std::ffi::c_void) -> i32;
    }
    if unsafe { CancelSynchronousIo(thread.as_raw_handle()) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
#[cfg(not(windows))]
pub fn cancel_thread_io(_: &std::thread::JoinHandle<()>) -> io::Result<()> {
    Err(io::Error::other(
        "Windows synchronous cancellation unavailable",
    ))
}
#[cfg(all(test, windows))]
mod io_cancel_tests {
    use super::*;
    use std::{
        io::{Read, Write},
        os::windows::io::FromRawHandle,
        sync::mpsc,
        time::Duration,
    };
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateNamedPipeW(
            name: *const u16,
            access: u32,
            mode: u32,
            instances: u32,
            output: u32,
            input: u32,
            timeout: u32,
            attributes: *const std::ffi::c_void,
        ) -> *mut std::ffi::c_void;
        fn ConnectNamedPipe(pipe: *mut std::ffi::c_void, overlapped: *mut std::ffi::c_void) -> i32;
    }
    #[test]
    fn owned_synchronous_pipe_read_is_cancelled_without_touching_other_threads() {
        let name = format!("\\\\.\\pipe\\filesmate-m2-cancel-{}", std::process::id());
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let handle =
            unsafe { CreateNamedPipeW(wide.as_ptr(), 1, 0, 1, 1024, 1024, 0, std::ptr::null()) };
        assert_ne!(handle as isize, -1);
        let mut server = unsafe { File::from_raw_handle(handle) };
        let (started_tx, started) = mpsc::sync_channel(1);
        let (result_tx, result) = mpsc::sync_channel(1);
        let reader = std::thread::spawn(move || {
            let connected =
                unsafe { ConnectNamedPipe(server.as_raw_handle(), std::ptr::null_mut()) } != 0
                    || io::Error::last_os_error().raw_os_error() == Some(535);
            if !connected {
                let _ = result_tx.send(Err(io::Error::last_os_error()));
                return;
            }
            let _ = started_tx.send(());
            let mut byte = [0];
            let _ = result_tx.send(server.read(&mut byte));
        });
        let mut client = OpenOptions::new().write(true).open(&name).unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        std::thread::park_timeout(Duration::from_millis(50));
        let cancellation = cancel_thread_io(&reader);
        // Always release the owned pipe even if the cancellation assertion fails.
        let outcome = match result.recv_timeout(Duration::from_millis(500)) {
            Ok(r) => r,
            Err(_) => {
                let _ = client.write_all(b"release");
                result.recv_timeout(Duration::from_secs(2)).unwrap()
            }
        };
        reader.join().unwrap();
        cancellation.unwrap();
        assert_eq!(outcome.unwrap_err().raw_os_error(), Some(995));
    }
}
#[cfg(windows)]
fn open_metadata(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(0)
        .share_mode(7)
        .custom_flags(0x02000000 | 0x00200000)
        .open(path)
}
/// Preserve Win32 codes returned through HRESULTs; unrelated HRESULTs retain
/// the original Windows error instead of being relabelled as access denial.
#[cfg(windows)]
fn metadata_windows_error(error: windows::core::Error) -> io::Error {
    let code = error.code().0 as u32;
    if code & 0xffff_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error((code & 0xffff) as i32)
    } else {
        io::Error::other(error)
    }
}
#[cfg(all(test, windows))]
#[path = "metadata_error_tests.rs"]
mod metadata_error_tests;
#[cfg(not(windows))]
fn open_metadata(path: &Path) -> io::Result<File> {
    File::open(path)
}
#[cfg(windows)]
pub fn identity(file: &File) -> io::Result<FileId> {
    identity_and_attributes(file).map(|(identity, _)| identity)
}

#[cfg(windows)]
pub fn identity_and_attributes(file: &File) -> io::Result<(FileId, u32)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(metadata_windows_error)?;
    let identity = FileId {
        volume: info.dwVolumeSerialNumber as u64,
        object: (info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64,
    };
    Ok((identity, info.dwFileAttributes))
}
#[cfg(not(windows))]
pub fn identity(_: &File) -> io::Result<FileId> {
    Err(io::Error::other(
        "stable file identity requires Windows adapter",
    ))
}
/// Shared demand-resolution gate: never substitute the identity now occupying
/// a captured path. Consumers still retain their operation-specific source lease.
pub fn resolve(located: &LocatedFile, cancel: &fm_contracts::Cancel) -> io::Result<fm_contracts::Entry> {
    if cancel.is_cancelled() { return Err(io::Error::new(io::ErrorKind::Interrupted,"metadata resolution cancelled")); }
    let entry=inspect(&located.path)?;
    if entry.file.id!=located.id { return Err(io::Error::other("文件身份已变化，请刷新后重试")); }
    if cancel.is_cancelled() { return Err(io::Error::new(io::ErrorKind::Interrupted,"metadata resolution cancelled")); }
    Ok(entry)
}
pub fn verify(located: &LocatedFile) -> io::Result<()> {
    resolve(located,&fm_contracts::Cancel::default()).map(|_|())
}

pub fn directory_lease(path: &Path) -> io::Result<File> {
    #[cfg(windows)]
    {
        OpenOptions::new()
            .access_mode(0)
            .share_mode(3)
            .custom_flags(0x02000000 | 0x00200000)
            .open(path)
    }
    #[cfg(not(windows))]
    {
        File::open(path)
    }
}
#[cfg(windows)]
pub fn show_without_activation(handle: isize) {
    use windows::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, ShowWindowAsync},
    };
    let _ = unsafe { ShowWindowAsync(HWND(handle as *mut _), SW_SHOWNOACTIVATE) };
}

pub fn source_lease(path: &Path, for_move: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        options
            .access_mode(0x80000000 | if for_move { 0x00010000 } else { 0 })
            .share_mode(1)
            .custom_flags(0x00200000);
    }
    options.open(path)
}
pub fn staging(path: &Path) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.read(true).write(true).create_new(true);
    #[cfg(windows)]
    {
        o.share_mode(5);
    }
    o.open(path)
}
#[cfg(windows)]
pub fn publish_no_replace(source: &Path, target: &Path) -> io::Result<()> {
    let a: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let b: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe { MoveFileW(PCWSTR(a.as_ptr()), PCWSTR(b.as_ptr())) }.map_err(metadata_windows_error)
}
#[cfg(not(windows))]
pub fn publish_no_replace(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::other("Windows publication adapter required"))
}
#[cfg(windows)]
pub fn delete_leased(file: &File) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            &info as *const _ as *const _,
            std::mem::size_of_val(&info) as u32,
        )
    }
    .map_err(io::Error::other)
}
#[cfg(not(windows))]
pub fn delete_leased(_: &File) -> io::Result<()> {
    Err(io::Error::other("handle deletion adapter required"))
}
#[cfg(windows)]
pub mod file_clipboard;
#[cfg(windows)]
pub mod mutations;
#[cfg(windows)]
pub mod direct_recycle;
#[cfg(windows)]
pub mod preview_pipe;

pub mod pdf_preview;
pub mod pdfium;

/// Atomic replacement restricted by its caller to exclusively owned preference files.
#[cfg(windows)]
pub fn replace_owned_file(source: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        },
        core::PCWSTR,
    };
    // Rust fs uses extended-length paths even when the host EXE has no
    // longPathAware manifest. Do the same for this direct Win32 call. Resolve
    // only the parent: the target may not exist and a file link must be moved,
    // not followed. This does not change caller ownership/lease requirements.
    fn wide_owned_path(path: &Path) -> io::Result<Vec<u16>> {
        let absolute = std::path::absolute(path)?;
        let name = absolute.file_name().ok_or_else(|| io::Error::other("owned replacement needs a file name"))?;
        let parent = absolute.parent().ok_or_else(|| io::Error::other("owned replacement needs a parent"))?;
        let normalized = std::fs::canonicalize(parent)?.join(name);
        let mut wide = normalized.as_os_str().encode_wide().collect::<Vec<_>>();
        if wide.contains(&0) { return Err(io::Error::other("NUL in owned replacement path")); }
        wide.push(0);
        Ok(wide)
    }
    let a = wide_owned_path(source)?;
    let b = wide_owned_path(target)?;
    unsafe {
        MoveFileExW(
            PCWSTR(a.as_ptr()),
            PCWSTR(b.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(io::Error::other)
}
#[cfg(not(windows))]
pub fn replace_owned_file(source: &Path, target: &Path) -> io::Result<()> {
    std::fs::rename(source, target)
}

#[cfg(windows)]
pub fn local_today() -> (i32, u16, u16) {
    use windows::Win32::Foundation::SYSTEMTIME;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(out: *mut SYSTEMTIME);
    }
    let mut t = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut t) };
    (i32::from(t.wYear), t.wMonth, t.wDay)
}
#[cfg(windows)]
pub fn local_midnight_utc(y: i32, m: u16, d: u16) -> io::Result<i64> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn TzSpecificLocalTimeToSystemTime(
            zone: *const std::ffi::c_void,
            local: *const SYSTEMTIME,
            utc: *mut SYSTEMTIME,
        ) -> i32;
        fn SystemTimeToFileTime(time: *const SYSTEMTIME, file: *mut FILETIME) -> i32;
    }
    if !(1601..=9999).contains(&y) {
        return Err(io::Error::other("local date outside Windows calendar"));
    }
    let local = SYSTEMTIME {
        wYear: y as u16,
        wMonth: m,
        wDay: d,
        ..Default::default()
    };
    let mut utc = SYSTEMTIME::default();
    let mut f = FILETIME::default();
    if unsafe { TzSpecificLocalTimeToSystemTime(std::ptr::null(), &local, &mut utc) } == 0
        || unsafe { SystemTimeToFileTime(&utc, &mut f) } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let ticks = (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    Ok((ticks as i128 / 10000 - 11644473600000) as i64)
}

pub mod shell_commands;

pub mod process_lifetime;
/// Current namespace of this owned handle; used to reject ambiguous rename retries.
pub fn path_of_handle(file: &std::fs::File) -> std::io::Result<std::path::PathBuf> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(
            handle: *mut std::ffi::c_void,
            path: *mut u16,
            count: u32,
            flags: u32,
        ) -> u32;
    }
    let mut buffer = vec![0u16; 1024];
    let mut n = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            0,
        )
    };
    if n == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if n as usize >= buffer.len() {
        if n > 32767 {
            return Err(std::io::Error::other("owned handle path exceeds budget"));
        }
        buffer.resize(n as usize + 1, 0);
        n = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                0,
            )
        };
    }
    if n == 0 || n as usize >= buffer.len() {
        return Err(std::io::Error::other(
            "owned handle path unavailable or changed length",
        ));
    }
    Ok(std::ffi::OsString::from_wide(&buffer[..n as usize]).into())
}

#[cfg(windows)]
pub mod native_drag;

/// Uses a preview-only taskbar identity; does not write registrations or file associations.
#[cfg(windows)]
pub fn set_preview_application_identity() -> Result<(), String> {
    unsafe {
        windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(windows::core::w!(
            "FilesMate.Rust.Preview"
        ))
        .map_err(|e| e.to_string())
    }
}

// Explicit same-process destination preparation only; no legacy read changes.
#[cfg(windows)]
pub mod prepared_directory;

#[cfg(all(test, windows))]
mod owned_replace_long_path_tests {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    #[test]
    fn owned_replace_supports_long_parent_for_create_and_replace() {
        let parent = std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let mut root = parent.join(format!("owned-replace-long-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        assert!(!root.exists());
        while root.as_os_str().encode_wide().count() < 280 { root.push("long-parent-segment-012345678901234567890123456789"); }
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("pending.json");
        let target = root.join("settings.json");
        std::fs::write(&source, b"first").unwrap();
        replace_owned_file(&source, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"first");
        assert!(!source.exists());
        std::fs::write(&source, b"second").unwrap();
        replace_owned_file(&source, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"second");
        assert!(!source.exists());
    }
}
