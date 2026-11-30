//! Standard Shell item identities for a flat local selection. Only the bounded
//! CIDA bytes are retained; the Shell data object never owns completion/cleanup.
use super::*;
use std::path::{Component, Path, Prefix};
use std::os::windows::ffi::OsStringExt;
use windows::{
    Win32::{Storage::FileSystem::GetDriveTypeW, UI::Shell::{Common::ITEMIDLIST, GPFIDL_DEFAULT, ILFindLastID, SHCreateDataObject, SHGetPathFromIDListEx, SHParseDisplayName}},
    core::PCWSTR,
};

struct Pidl(*mut ITEMIDLIST);
impl Pidl {
    fn parse(path: &Path) -> Option<Self> {
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        // The normal Shell parsing name omits a verbatim DOS prefix. Preserve
        // all filename UTF-16 units, including names not representable in UTF-8.
        if matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::VerbatimDisk(_))) {
            wide.drain(..4);
        }
        if wide.contains(&0) { return None; }
        wide.push(0);
        let mut pidl = Self(std::ptr::null_mut());
        unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl.0, 0, None) }.ok()?;
        (!pidl.0.is_null()).then_some(pidl)
    }
    fn matches(&self, expected: &LocatedFile) -> bool {
        let mut wide = vec![0u16; 32_768];
        if !unsafe { SHGetPathFromIDListEx(self.0, &mut wide, GPFIDL_DEFAULT) }.as_bool() { return false; }
        let Some(length) = wide.iter().position(|unit| *unit == 0) else { return false; };
        let path = PathBuf::from(std::ffi::OsString::from_wide(&wide[..length]));
        locate(&path).is_ok_and(|actual| actual.id == expected.id)
    }
}
impl Drop for Pidl {
    fn drop(&mut self) { unsafe { CoTaskMemFree(Some(self.0 as *const _)); } }
}
struct Medium(STGMEDIUM);
impl Drop for Medium {
    fn drop(&mut self) { unsafe { ReleaseStgMedium(&mut self.0); } }
}

fn local_fixed_path(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else { return false; };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else { return false; };
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    // Network/removable/provider paths keep the existing CF_HDROP path. Avoid
    // adding Shell namespace parsing latency to those drag gestures.
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == 3 }
}

/// Invalid/mixed-parent/unsupported Shell selections keep CF_HDROP unchanged.
pub(super) fn payload(files: &[LocatedFile]) -> Option<Vec<u8>> {
    check_count(files.len()).ok()?;
    let parent = files.first()?.path.parent()?;
    if !local_fixed_path(parent) || files.iter().any(|file| {
        file.path.parent().is_none_or(|p| fm_contracts::path_key(p) != fm_contracts::path_key(parent))
    }) { return None; }
    let deadline = Instant::now() + Duration::from_secs(2);
    let expected_parent = locate(parent).ok()?;
    let folder = Pidl::parse(parent)?;
    if !folder.matches(&expected_parent) { return None; }
    let mut absolute = Vec::with_capacity(files.len());
    for file in files {
        if Instant::now() >= deadline { return None; }
        // Case-folded names alone do not prove a shared parent on an NTFS
        // case-sensitive directory. Also reject Shell reparse redirection.
        if locate(file.path.parent()?).ok()?.id != expected_parent.id { return None; }
        let entry = inspect(&file.path).ok()?;
        if entry.file.id != file.id || entry.is_link { return None; }
        let pidl = Pidl::parse(&file.path)?;
        if !pidl.matches(file) { return None; }
        absolute.push(pidl);
    }
    let children: Vec<*const ITEMIDLIST> = absolute.iter()
        .map(|pidl| unsafe { ILFindLastID(pidl.0) } as *const ITEMIDLIST).collect();
    if children.iter().any(|p| p.is_null()) { return None; }
    let object: IDataObject = unsafe { SHCreateDataObject(Some(folder.0), Some(&children), None) }.ok()?;
    let medium = Medium(unsafe { object.GetData(&etc(format("Shell IDList Array"))) }.ok()?);
    if Instant::now() >= deadline || medium.0.tymed != 1 { return None; }
    let handle = unsafe { medium.0.u.hGlobal.0 };
    let size = unsafe { GlobalSize(handle) };
    if size < 12 || size > fm_contracts::MAX_FRAME_BYTES { return None; }
    let pointer = unsafe { GlobalLock(handle) };
    if pointer.is_null() { return None; }
    let bytes = unsafe { std::slice::from_raw_parts(pointer as *const u8, size) }.to_vec();
    unsafe { GlobalUnlock(handle); }
    valid_cida(&bytes, files.len()).then_some(bytes)
}

/// Every advertised relative/parent PIDL must terminate inside the same block.
fn valid_cida(bytes: &[u8], count: usize) -> bool {
    let read_u32 = |offset: usize| bytes.get(offset..offset + 4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    if count == 0 || count > fm_contracts::DIRECTORY_OPERATION_LIMIT || read_u32(0) != Some(count) { return false; }
    let header = 4 + (count + 1) * 4;
    if bytes.len() < header { return false; }
    let mut walked = 0usize;
    for index in 0..=count {
        let Some(mut at) = read_u32(4 + index * 4).filter(|at| *at >= header && *at < bytes.len()) else { return false; };
        loop {
            let Some(length) = bytes.get(at..at + 2).map(|b| u16::from_le_bytes(b.try_into().unwrap()) as usize) else { return false; };
            walked += length.max(2);
            if walked > bytes.len() { return false; }
            if length == 0 { break; }
            if length < 2 || at.checked_add(length).is_none_or(|end| end > bytes.len()) { return false; }
            at += length;
        }
    }
    true
}

#[cfg(test)]
#[path = "shell_items_tests.rs"]
mod tests;
