//! Bounded file and directory-paste clipboard adapter. Text editing stays in GPUI.
use super::*;
#[path = "file_clipboard_content.rs"]
mod content;
#[path="file_clipboard_effect.rs"]
mod preferred_effect;
pub use content::{DirectoryPaste, ImageClipboardFormat, MAX_CONTENT_BYTES, paste_available, read_for_paste};
use std::{ffi::c_void, path::PathBuf, ptr};
type Raw = *mut c_void;
#[link(name = "user32")]
unsafe extern "system" {
    fn OpenClipboard(owner: Raw) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(format: u32, memory: Raw) -> Raw;
    fn GetClipboardData(format: u32) -> Raw;
    fn IsClipboardFormatAvailable(format:u32)->i32;
    fn GetClipboardSequenceNumber() -> u32;
    fn RegisterClipboardFormatW(name: *const u16) -> u32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(flags: u32, size: usize) -> Raw;
    fn GlobalLock(memory: Raw) -> Raw;
    fn GlobalUnlock(memory: Raw) -> i32;
    fn GlobalFree(memory: Raw) -> Raw;
    fn GlobalSize(memory: Raw) -> usize;
}
#[link(name = "shell32")]
unsafe extern "system" {
    fn DragQueryFileW(drop: Raw, item: u32, file: *mut u16, count: u32) -> u32;
}
struct Open;
impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}
fn open(owner: isize) -> io::Result<Open> {
    if unsafe { OpenClipboard(owner as Raw) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(Open)
    }
}
fn effect_format() -> u32 {
    let name: Vec<u16> = "Preferred DropEffect"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    unsafe { RegisterClipboardFormatW(name.as_ptr()) }
}
unsafe fn publish(format: u32, data: &[u8]) -> io::Result<()> {
    let memory = unsafe { GlobalAlloc(2, data.len()) };
    if memory.is_null() {
        return Err(io::Error::last_os_error());
    }
    let ptr = unsafe { GlobalLock(memory) };
    if ptr.is_null() {
        unsafe { GlobalFree(memory) };
        return Err(io::Error::last_os_error());
    }
    unsafe {
        ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
        GlobalUnlock(memory);
    }
    if unsafe { SetClipboardData(format, memory) }.is_null() {
        unsafe { GlobalFree(memory) };
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
fn remote_copy_format() -> u32 {
    unsafe { RegisterClipboardFormatW(windows::core::w!("FilesMate.RemoteCopy").as_ptr()) }
}

pub fn write_remote_copy(owner: isize) -> io::Result<u32> {
    let format = remote_copy_format();
    if format == 0 { return Err(io::Error::last_os_error()); }
    let _clipboard = open(owner)?;
    if unsafe { EmptyClipboard() } == 0 { return Err(io::Error::last_os_error()); }
    unsafe { publish(format, &[1])?; }
    Ok(sequence())
}

pub fn remote_copy_available(expected: u32) -> bool {
    let format = remote_copy_format();
    format != 0 && sequence() == expected && unsafe { IsClipboardFormatAvailable(format) != 0 }
}

/// Only advertise file paste for a stable CF_HDROP offer. Reading paths and
/// validating their preferred effect still happens at paste time.
pub fn offered_file_sequence() -> Option<u32> {
    let before = sequence();
    (before != 0 && unsafe { IsClipboardFormatAvailable(15) != 0 } && sequence() == before).then_some(before)
}
pub fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}
pub fn write(owner: isize, files: &[LocatedFile], cut: bool) -> io::Result<u32> {
    write_expected(owner, files, cut, None)
}
pub fn write_if_sequence(owner: isize, files: &[LocatedFile], cut: bool, expected: u32) -> io::Result<u32> {
    write_expected(owner, files, cut, Some(expected))
}
fn write_expected(owner: isize, files: &[LocatedFile], cut: bool, expected: Option<u32>) -> io::Result<u32> {
    if files.is_empty() || files.len() > fm_contracts::DIRECTORY_OPERATION_LIMIT {
        return Err(io::Error::other("clipboard capture is empty/too large"));
    }
    let mut data = vec![0u8; 20];
    data[..4].copy_from_slice(&20u32.to_le_bytes());
    data[16..20].copy_from_slice(&1u32.to_le_bytes());
    for file in files {
        for ch in file.path.as_os_str().encode_wide().chain(Some(0)) {
            data.extend_from_slice(&ch.to_le_bytes());
        }
    }
    data.extend_from_slice(&0u16.to_le_bytes());
    if data.len() > fm_contracts::MAX_FRAME_BYTES {
        return Err(io::Error::other("file clipboard exceeds 1 MiB"));
    }
    let effect = effect_format();
    if effect == 0 {return Err(io::Error::other(format!("暂时无法写入复制或剪切信息，请重试。详细原因：{}",io::Error::last_os_error())));}
    let _open = open(owner)?;
    if expected.is_some_and(|expected| sequence() != expected) {
        return Err(io::Error::other("剪贴板已变化，未覆盖当前内容"));
    }
    if unsafe { EmptyClipboard() } == 0 {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        if let Err(error)=publish(15,&data).and_then(|_|publish(effect,&if cut {2u32}else{1u32}.to_le_bytes())) {
            // We still own the open clipboard. Do not leave a cut request as
            // a plain HDROP which another application would treat as copy.
            let cleared=EmptyClipboard()!=0;
            return Err(if cleared {io::Error::other(format!("复制或剪切信息写入失败，未完成的剪贴板内容已清理，请重新复制或剪切。详细原因：{error}"))}else{io::Error::other(format!("复制或剪切信息写入失败，且未能清理未完成的剪贴板内容；请重新复制或剪切后再粘贴。详细原因：{error}"))});
        }
    }
    Ok(sequence())
}
pub struct Snapshot {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
    pub sequence: u32,
}
pub fn read(owner: isize) -> io::Result<Snapshot> {
    let _open = open(owner)?;
    read_open_files()
}
fn read_open_files() -> io::Result<Snapshot> {
    use std::os::windows::ffi::OsStringExt;
    let drop = unsafe { GetClipboardData(15) };
    if drop.is_null() {
        return Err(io::Error::other("clipboard has no files"));
    }
    if unsafe { GlobalSize(drop) } > fm_contracts::MAX_FRAME_BYTES {
        return Err(io::Error::other("file clipboard exceeds 1 MiB"));
    }
    let count = unsafe { DragQueryFileW(drop, u32::MAX, ptr::null_mut(), 0) };
    if count == 0 || count as usize > fm_contracts::DIRECTORY_OPERATION_LIMIT {
        return Err(io::Error::other("clipboard file count out of bounds"));
    }
    let mut paths = Vec::new();
    let mut total = 0usize;
    for i in 0..count {
        let len = unsafe { DragQueryFileW(drop, i, ptr::null_mut(), 0) };
        total += len as usize * 2;
        if len == 0 || total > fm_contracts::MAX_FRAME_BYTES {
            return Err(io::Error::other("clipboard paths out of bounds"));
        }
        let mut path = vec![0u16; len as usize + 1];
        if unsafe { DragQueryFileW(drop, i, path.as_mut_ptr(), len + 1) } != len {
            return Err(io::Error::other("clipboard path read failed"));
        }
        paths.push(PathBuf::from(std::ffi::OsString::from_wide(
            &path[..len as usize],
        )));
    }
    let format=effect_format();
    if format==0 {return Err(io::Error::other(format!("剪贴板操作信息暂时无法读取，未执行粘贴，请重新复制或剪切。详细原因：{}",io::Error::last_os_error())));}
    let cut=if unsafe{IsClipboardFormatAvailable(format)}==0 {
        preferred_effect::cut(None).map_err(io::Error::other)?
    }else{
        let effect=unsafe{GetClipboardData(format)};
        if effect.is_null(){return Err(io::Error::other("剪贴板操作信息暂时无法读取，未执行粘贴，请重新复制或剪切。"));}
        if unsafe{GlobalSize(effect)}<4{return Err(io::Error::other("剪贴板操作信息不完整，未执行粘贴，请重新复制或剪切。"));}
        let ptr=unsafe{GlobalLock(effect)};
        if ptr.is_null(){return Err(io::Error::other("剪贴板操作信息暂时无法读取，未执行粘贴，请重新复制或剪切。"));}
        let value=unsafe{ptr::read_unaligned(ptr as *const u32)};
        unsafe{GlobalUnlock(effect);}
        preferred_effect::cut(Some(&value.to_le_bytes())).map_err(io::Error::other)?
    };
    Ok(Snapshot {
        paths,
        cut,
        sequence: sequence(),
    })
}
pub fn clear_if_sequence(owner: isize, expected: u32) -> io::Result<bool> {
    let _open = open(owner)?;
    if sequence() != expected {
        return Ok(false);
    }
    if unsafe { EmptyClipboard() } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(true)
}

/// Explicit path-copy publishes Unicode text, never CF_HDROP or a cut effect.
pub fn write_paths(owner: isize, files: &[LocatedFile]) -> io::Result<u32> {
    if files.is_empty() || files.len() > 1024 {
        return Err(io::Error::other("路径数量超过预算"));
    }
    let mut units = Vec::<u16>::new();
    for (i, file) in files.iter().enumerate() {
        if i != 0 {
            units.extend_from_slice(&[13, 10]);
        }
        for unit in file.path.as_os_str().encode_wide() {
            if unit == 0 || units.len() >= 512 * 1024 - 1 {
                return Err(io::Error::other("路径文本无效或超过1MiB"));
            }
            units.push(unit);
        }
    }
    units.push(0);
    let bytes: Vec<u8> = units.into_iter().flat_map(u16::to_le_bytes).collect();
    let _open = open(owner)?;
    if unsafe { EmptyClipboard() } == 0 {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        publish(13, &bytes)?;
    }
    Ok(unsafe { GetClipboardSequenceNumber() })
}
