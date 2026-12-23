//! Bounded OLE path handoff. Foreign targets own execution; never delete on an effect code.
use super::*;
use fm_contracts::Cancel;
mod async_state;
mod receipts;
pub use receipts::Handoffs;
mod shell_items;
mod terminal;
mod private_formats;
mod private_streams;
mod image_model;
pub mod preview;
mod drag_image;
#[cfg(test)]
mod drag_image_tests;
pub use async_state::Completion;
pub use terminal::{SourceCounts, TransferAssessment, TransferStatus};
use async_state::AsyncState;
use std::{
    cell::Cell,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::ScreenToClient,
        System::{Com::*, Ole::*, SystemServices::MODIFIERKEYS_FLAGS},
        UI::{WindowsAndMessaging::*, Shell::{IDataObjectAsyncCapability, IDataObjectAsyncCapability_Impl}},
    },
    core::{BOOL, HRESULT, Interface, Result as WResult, implement},
};

static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Read-only process-wide native handoff gate; does not enter OLE or touch files.
pub fn is_active() -> bool { ACTIVE.load(Ordering::Acquire) }
const BAD_FORMAT: HRESULT = HRESULT(0x80040064u32 as i32);
const NOT_IMPL: HRESULT = HRESULT(0x80004001u32 as i32);
const INVALID: HRESULT = HRESULT(0x80070057u32 as i32);
const S_OK_: HRESULT = HRESULT(0);
const S_FALSE_: HRESULT = HRESULT(1);
type Raw = *mut std::ffi::c_void;
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(flags: u32, size: usize) -> Raw;
    fn GlobalLock(h: Raw) -> Raw;
    fn GlobalUnlock(h: Raw) -> i32;
    fn GlobalFree(h: Raw) -> Raw;
    fn GlobalSize(h: Raw) -> usize;
    fn GetCurrentThreadId() -> u32;
    fn GetCurrentProcessId() -> u32;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClipboardFormatW(name: *const u16) -> u32;
    fn GetAsyncKeyState(key: i32) -> i16;
    fn SetCapture(h: Raw) -> Raw;
    fn ReleaseCapture() -> i32;
    fn GetCapture() -> Raw;
    fn GetWindowThreadProcessId(h: Raw, pid: *mut u32) -> u32;
    fn PostThreadMessageW(id: u32, msg: u32, w: usize, l: isize) -> i32;
    fn AttachThreadInput(from: u32, to: u32, attach: i32) -> i32;
}

// A task-local timer wakes an idle OLE pump without injecting system input.
unsafe extern "system" fn cancel_idle_pump(_: HWND, _: u32, timer: usize, _: u32) {
    let _ = unsafe { KillTimer(None, timer) };
    unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_KEYDOWN, 0x1b, 0) };
}
struct PumpDeadline(usize);
impl PumpDeadline {
    fn new(milliseconds: u32) -> Result<Self, String> {
        let timer = unsafe { SetTimer(None, 0, milliseconds, Some(cancel_idle_pump)) };
        if timer == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(Self(timer))
    }
}
impl Drop for PumpDeadline {
    fn drop(&mut self) {
        let _ = unsafe { KillTimer(None, self.0) };
    }
}

fn diagnostic(message: &str) {
    if fm_contracts::diagnostic_env("FM_NATIVE_DRAG_DIAGNOSTICS").is_some() {
        eprintln!("native-ole: {message}");
    }
}

// Join only the originating window queue while the separate STA pumps OLE.
// This does not attach to a foreign drop target or re-enter a borrowed GPUI App.
struct InputAttachment {
    worker: u32,
    owner: u32,
}
impl InputAttachment {
    fn for_owner(owner: isize) -> Result<Self, String> {
        let mut pid = 0;
        let window_thread = unsafe { GetWindowThreadProcessId(owner as Raw, &mut pid) };
        if window_thread == 0 || pid != unsafe { GetCurrentProcessId() } {
            return Err("Native drag owner is not a live window in this process".into());
        }
        let worker = unsafe { GetCurrentThreadId() };
        let mut pending = MSG::default();
        let _ = unsafe { PeekMessageW(&mut pending, None, 0, 0, PM_NOREMOVE) };
        if worker == window_thread || unsafe { AttachThreadInput(worker, window_thread, 1) } == 0 {
            return Err(format!(
                "Native drag input queue attachment failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        diagnostic("source input queues attached");
        Ok(Self {
            worker,
            owner: window_thread,
        })
    }
}
impl Drop for InputAttachment {
    fn drop(&mut self) {
        unsafe { AttachThreadInput(self.worker, self.owner, 0) };
        diagnostic("source input queues detached");
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Outcome {
    pub returned: i32,
    pub effect: u32,
    pub performed: Option<u32>,
    pub logical: Option<u32>,
    pub paste_succeeded: Option<u32>,
    pub completion: Completion,
    pub feedback_conflict: bool,
    pub source_cleanup_rejected: bool,
    pub sources: Vec<(LocatedFile, String)>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DropModifiers {
    pub control: bool,
    pub shift: bool,
    pub alt: bool,
}

/// Match Explorer's same-volume move / cross-volume copy default. Explicit link
/// gestures are rejected rather than silently converted into destructive moves.
pub fn transfer_kind(
    modifiers: DropModifiers,
    sources: &[LocatedFile],
    target: &LocatedFile,
) -> Result<fm_contracts::OperationKind, String> {
    check_count(sources.len())?;
    if modifiers.alt || (modifiers.control && modifiers.shift) {
        return Err("暂不支持拖放创建链接；未执行文件操作".into());
    }
    Ok(if modifiers.control {
        fm_contracts::OperationKind::Copy
    } else if modifiers.shift || sources.iter().all(|s| s.id.volume == target.id.volume) {
        fm_contracts::OperationKind::Move
    } else {
        fm_contracts::OperationKind::Copy
    })
}

fn check_count(count: usize) -> Result<(), String> {
    if count == 0 || count > fm_contracts::DIRECTORY_OPERATION_LIMIT {
        return Err("拖放需要 1–1024 项；未执行部分操作".into());
    }
    Ok(())
}

/// Read-only admission, before handing work to the operation coordinator. The
/// coordinator remains responsible for leases, conflicts, progress and undo.
pub fn validate_transfer(sources: &[LocatedFile], target: &LocatedFile) -> Result<(), String> {
    validate_transfer_for_drop(sources, target, false)
}

/// Only an explicit internal Ctrl+copy may create numbered siblings.
pub fn validate_transfer_for_drop(sources: &[LocatedFile], target: &LocatedFile,
                                  allow_same_parent_copy: bool) -> Result<(), String> {
    check_count(sources.len())?;
    let destination = inspect(&target.path).map_err(|e| e.to_string())?;
    if destination.file != *target || !destination.is_dir || destination.is_link {
        return Err("投放目标已变化或不是普通目录；未执行文件操作".into());
    }
    let target_path = target.path.canonicalize().map_err(|e| e.to_string())?;
    let target_key = fm_contracts::path_key(&target_path);
    let mut entries: Vec<(FileId, PathBuf, bool)> = Vec::with_capacity(sources.len());
    for source in sources {
        let entry = inspect(&source.path).map_err(|e| e.to_string())?;
        if entry.file != *source || entry.is_link {
            return Err("拖放源已变化或是重解析点；未执行文件操作".into());
        }
        let path = source.path.canonicalize().map_err(|e| e.to_string())?;
        if source.id == target.id || (entry.is_dir && contains_path(&path, &target_path)) {
            return Err("不能将目录投放到自身或子目录；未执行文件操作".into());
        }
        if !allow_same_parent_copy && path.parent().is_some_and(|parent| fm_contracts::path_key(parent) == target_key) {
            return Err("源和目标已在同一目录；未执行文件操作".into());
        }
        for (previous, previous_path, is_dir) in &entries {
            if source.id == *previous
                || (*is_dir && contains_path(previous_path, &path))
                || (entry.is_dir && contains_path(&path, previous_path))
            {
                return Err("拖放源重复或包含嵌套目录；未执行部分操作".into());
            }
        }
        entries.push((source.id, path, entry.is_dir));
    }
    Ok(())
}

fn contains_path(parent: &Path, child: &Path) -> bool {
    let key = fm_contracts::path_key(parent);
    child.ancestors().any(|ancestor| fm_contracts::path_key(ancestor) == key)
}

/// Bookmarks/pins only accept verified directory references, never transfers.
pub fn validate_directory_references(files: &[LocatedFile]) -> Result<(), String> {
    check_count(files.len())?;
    for file in files {
        let current = inspect(&file.path).map_err(|e| e.to_string())?;
        if current.file != *file || !current.is_dir || current.is_link {
            return Err("书签和固定栏只接收普通文件夹；未添加部分引用".into());
        }
    }
    Ok(())
}

fn copy_effects_match(effect: u32, performed: Option<u32>, logical: Option<u32>, paste: Option<u32>) -> bool {
    effect == 1 && performed == Some(1) && logical == Some(1) && matches!(paste, None | Some(1))
}

impl Outcome {
    /// A MOVE effect can ask the source to delete. We never do that on a foreign
    /// receipt. Only an observed disappearance confirms a target-owned move.
    pub fn confirmed_effect(&self) -> Option<u32> {
        if self.returned != 0x40100 || self.sources.is_empty() {
            return None;
        }
        if self.completion == Completion::DesktopMoveVerified {
            return (!self.feedback_conflict && !self.source_cleanup_rejected
                && !matches!(self.performed, Some(1 | 2 | 4))
                && !matches!(self.logical, Some(1 | 4))
                && self.paste_succeeded.is_none()
                && self.sources.iter().all(|(_, state)| state == "Missing")).then_some(2);
        }
        if self.completion == Completion::CopyEffectsVerified {
            return (!self.feedback_conflict && !self.source_cleanup_rejected
                && copy_effects_match(self.effect, self.performed, self.logical, self.paste_succeeded)
                && self.sources.iter().all(|(_, state)| state == "Unchanged")).then_some(1);
        }
        let completed = match self.completion {
            Completion::Synchronous => None,
            Completion::Ended { result: 0, effect } => Some(effect),
            _ => return None,
        };
        if self.source_cleanup_rejected || self.performed == Some(2)
            || self.paste_succeeded == Some(2) || completed == Some(2)
            || self.feedback_conflict
            || completed.zip(self.performed).is_some_and(|(end, receipt)| end != receipt)
            || self.paste_succeeded == Some(0)
        {
            return None;
        }
        // Performed NONE (or async End NONE) is the Shell's reliable optimized
        // MOVE receipt. Drop may return COPY/NONE, with no logical receipt.
        let optimized_move = self.performed == Some(0) || completed == Some(0);
        let effective = if optimized_move { 2 } else {
            self.logical.filter(|e| *e != 0)
                .or(self.performed.filter(|e| *e != 0))
                .or(completed.filter(|e| *e != 0)).unwrap_or(self.effect)
        };
        if !matches!(effective, 1 | 2 | 4)
            || effective == 2 && !optimized_move
            || optimized_move && self.effect == 4
            || self.logical.is_some_and(|l| l != 0 && l != effective)
            || self.performed.is_some_and(|p| p != 0 && p != effective)
            || completed.is_some_and(|e| e != 0 && e != effective)
            || self.paste_succeeded.is_some_and(|p| p != effective)
        { return None; }
        match effective {
            1 if self.sources.iter().all(|(_, state)| state == "Unchanged") => Some(1),
            2 if self.sources.iter().all(|(_, state)| state == "Missing") => Some(2),
            4 if self.sources.iter().all(|(_, state)| state == "Unchanged") => Some(4),
            _ => None,
        }
    }
}
pub struct Handoff {
    pub rx: mpsc::Receiver<Result<Outcome, String>>,
    cancel: Cancel,
    thread: Arc<AtomicU32>,
    phase: Arc<AtomicU32>,
}
impl Handoff {
    pub fn cancel(&self) {
        self.cancel.cancel();
        let id = self.thread.load(Ordering::Acquire);
        if id != 0 {
            unsafe {
                PostThreadMessageW(id, WM_KEYDOWN, 0x1b, 0);
            }
        }
    }
}
impl Drop for Handoff {
    fn drop(&mut self) {
        self.cancel();
    }
}
pub fn left_button_down() -> bool {
    unsafe { GetAsyncKeyState(1) as u16 & 0x8000 != 0 }
}
pub fn cursor_outside_client(owner: isize) -> bool {
    let handle = HWND(owner as Raw);
    let mut cursor = POINT::default();
    let mut client = RECT::default();
    unsafe {
        GetCursorPos(&mut cursor).is_ok()
            && GetClientRect(handle, &mut client).is_ok()
            && ScreenToClient(handle, &mut cursor).as_bool()
            && (cursor.x < client.left || cursor.x >= client.right
                || cursor.y < client.top || cursor.y >= client.bottom)
    }
}
pub fn owns_capture(owner: isize) -> bool {
    owner != 0 && unsafe { GetCapture() == owner as Raw }
}
/// Reclaim mouse capture for `owner` when a fast click-to-activate drag from an
/// unfocused window momentarily lost capture while the physical left button is
/// still held down. Never steals capture already owned by another window.
pub fn ensure_capture(owner: isize) -> bool {
    if owner == 0 || !left_button_down() {
        return false;
    }
    if owns_capture(owner) {
        return true;
    }
    unsafe {
        if !IsWindow(Some(HWND(owner as Raw))).as_bool() || !GetCapture().is_null() {
            return false;
        }
        let _ = SetCapture(owner as Raw);
        GetCapture() == owner as Raw
    }
}
pub fn release_owned_capture(owner: isize) -> bool {
    unsafe {
        let h = GetCapture();
        if h.is_null() {
            return true;
        }
        let mut a = 0;
        let mut b = 0;
        GetWindowThreadProcessId(h, &mut a);
        GetWindowThreadProcessId(owner as Raw, &mut b);
        if a == 0 || a != b {
            return false;
        }
        ReleaseCapture() != 0
    }
}
fn format(name: &str) -> u16 {
    let w: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    unsafe { RegisterClipboardFormatW(w.as_ptr()) as u16 }
}
fn etc(f: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: f,
        ptd: std::ptr::null_mut(),
        dwAspect: 1,
        lindex: -1,
        tymed: 1,
    }
}
fn payload(files: &[LocatedFile]) -> Result<Vec<u8>, String> {
    if files.is_empty() || files.len() > fm_contracts::DIRECTORY_OPERATION_LIMIT {
        return Err("拖出来源为空或超过1024项".into());
    }
    let mut bytes = vec![0u8; 20];
    bytes[..4].copy_from_slice(&20u32.to_le_bytes());
    bytes[16..20].copy_from_slice(&1u32.to_le_bytes());
    for f in files {
        for ch in f.path.as_os_str().encode_wide().chain(Some(0)) {
            bytes.extend_from_slice(&ch.to_le_bytes());
        }
        if bytes.len() + 2 > fm_contracts::MAX_FRAME_BYTES {
            return Err("拖出路径超过1MiB".into());
        }
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    Ok(bytes)
}
fn verify(files: &[LocatedFile], roots: &[PathBuf]) -> Result<(), String> {
    let roots: Vec<_> = roots
        .iter()
        .map(|r| r.canonicalize().map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    for f in files {
        crate::verify(f).map_err(|e|format!("拖出来源身份核实失败：{e}"))?;
        let p = f.path.canonicalize().map_err(|e| e.to_string())?;
        if !roots.iter().any(|r| p.starts_with(r)) {
            return Err("拖出来源不在显式样本根内".into());
        }
    }
    Ok(())
}
fn verify_capture(files: &[LocatedFile], roots: Option<&[PathBuf]>) -> Result<(), String> {
    check_count(files.len())?;
    if let Some(roots) = roots { return verify(files, roots); }
    for file in files { crate::verify(file).map_err(|e|e.to_string())?; }
    Ok(())
}
#[derive(Default)]
struct Effects {
    performed: Cell<Option<u32>>,
    logical: Cell<Option<u32>>,
    paste: Cell<Option<u32>>,
    asynchronous: Cell<AsyncState>,
    synchronous_only: Cell<bool>,
    feedback_conflict: Cell<bool>,
    source_cleanup_rejected: Cell<bool>,
    // Source-STA-only, bounded helper metadata; never interpreted as receipts.
    private_formats: std::cell::RefCell<private_formats::Store>,
    accepting_helper_streams: Cell<bool>,
    #[cfg(test)]
    callback_thread: Cell<u32>,
}
// Cell/Rc state belongs to the source STA. The macro otherwise opts into the
// free-threaded marshaler by default, which would bypass the completion pump.
#[implement(IDataObject, IDataObjectAsyncCapability, Agile = false)]
struct PathsData {
    validation: Option<(Vec<LocatedFile>, Option<Vec<PathBuf>>)>,
    bytes: Vec<u8>,
    shell_idlist: Option<Vec<u8>>,
    shell_format: u16,
    performed: u16,
    logical: u16,
    paste: u16,
    effects: std::rc::Rc<Effects>,
}
impl PathsData {
    fn supported(&self, f: u16) -> bool {
        f == 15 || (f == self.shell_format && self.shell_idlist.is_some())
            || self.effects.private_formats.borrow().get(f).is_some()
    }
    fn valid(&self, p: *const FORMATETC) -> bool {
        if p.is_null() {
            return false;
        }
        let f = unsafe { &*p };
        self.supported(f.cfFormat)
            && f.dwAspect == 1
            && f.lindex == -1
            && f.tymed & self.effects.private_formats.borrow().medium(f.cfFormat).unwrap_or(1) != 0
            && f.ptd.is_null()
    }
}
#[allow(non_snake_case)]
impl IDataObject_Impl for PathsData_Impl {
    fn GetData(&self, p: *const FORMATETC) -> WResult<STGMEDIUM> {
        if self.effects.asynchronous.get().terminal().is_some() {
            return Err(INVALID.into());
        }
        if !self.valid(p) {
            return Err(BAD_FORMAT.into());
        }
        if let Some((files, roots)) = &self.validation {
            verify_capture(files, roots.as_deref()).map_err(|e| windows::core::Error::new(BAD_FORMAT, e))?;
        }
        // No fixed Preferred DropEffect: let the Shell target choose its normal
        // same-volume/cross-volume default and respond to live Ctrl/Shift keys.
        let private = self.effects.private_formats.borrow();
        let requested = unsafe { (*p).cfFormat };
        let bytes = if requested == 15 {
            self.bytes.as_slice()
        } else if requested == self.shell_format {
            self.shell_idlist.as_deref().ok_or_else(|| windows::core::Error::from_hresult(BAD_FORMAT))?
        } else {
            private.get(requested).ok_or_else(|| windows::core::Error::from_hresult(BAD_FORMAT))?
        };
        if private.medium(requested)==Some(4) {
            let stream=private_streams::from_bytes(bytes)?;
            return Ok(STGMEDIUM {tymed:4,u:STGMEDIUM_0 {pstm:std::mem::ManuallyDrop::new(Some(stream))},pUnkForRelease:std::mem::ManuallyDrop::new(None)});
        }
        unsafe {
            // GlobalSize can exceed the request; zero the entire allocation so
            // a foreign reader cannot observe uninitialized rounding bytes.
            let h = GlobalAlloc(0x42, bytes.len());
            if h.is_null() {
                return Err(windows::core::Error::from_win32());
            }
            let ptr = GlobalLock(h);
            if ptr.is_null() {
                GlobalFree(h);
                return Err(windows::core::Error::from_win32());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
            GlobalUnlock(h);
            Ok(STGMEDIUM {
                tymed: 1,
                u: STGMEDIUM_0 {
                    hGlobal: HGLOBAL(h),
                },
                pUnkForRelease: std::mem::ManuallyDrop::new(None),
            })
        }
    }
    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> WResult<()> {
        Err(NOT_IMPL.into())
    }
    fn QueryGetData(&self, p: *const FORMATETC) -> HRESULT {
        if self.valid(p) { S_OK_ } else { BAD_FORMAT }
    }
    fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, out: *mut FORMATETC) -> HRESULT {
        if !out.is_null() {
            unsafe {
                (*out).ptd = std::ptr::null_mut();
            }
        }
        NOT_IMPL
    }
    fn SetData(&self, p: *const FORMATETC, m: *const STGMEDIUM, release: BOOL) -> WResult<()> {
        if self.effects.asynchronous.get().terminal().is_some() {
            return Err(INVALID.into());
        }
        if p.is_null() || m.is_null() {
            return Err(INVALID.into());
        }
        let f = unsafe { &*p };
        let medium = unsafe { &*m };
        if f.tymed & medium.tymed == 0
            || f.dwAspect != 1
            || f.lindex != -1
            || !f.ptd.is_null()
            || !matches!(medium.tymed,1|4)
        {
            return Err(BAD_FORMAT.into());
        }
        if ![self.performed, self.logical, self.paste].contains(&f.cfFormat) {
            let protected = [15, self.shell_format, self.performed, self.logical,
                self.paste, format("Preferred DropEffect")];
            if medium.tymed==4 {
                if f.tymed!=4 || !self.effects.accepting_helper_streams.get()
                    || !private_formats::eligible(f.cfFormat,&protected,f.dwAspect,f.lindex,1,!f.ptd.is_null()) {
                    return Err(BAD_FORMAT.into());
                }
                let stream=unsafe { &*medium.u.pstm }.as_ref().ok_or_else(|| windows::core::Error::from_hresult(INVALID))?;
                let bytes=private_streams::snapshot(stream)?;
                self.effects.private_formats.borrow_mut().put_stream(f.cfFormat,bytes).map_err(|_|windows::core::Error::from_hresult(BAD_FORMAT))?;
                if release.as_bool(){unsafe {let mut owned=std::ptr::read(m);ReleaseStgMedium(&mut owned);}}
                return Ok(());
            }
            if !private_formats::eligible(f.cfFormat, &protected, f.dwAspect,
                f.lindex, f.tymed, !f.ptd.is_null()) {
                return Err(BAD_FORMAT.into());
            }
            unsafe {
                let h = medium.u.hGlobal.0;
                let size = GlobalSize(h);
                if !self.effects.private_formats.borrow().admits(f.cfFormat, size) {
                    return Err(BAD_FORMAT.into());
                }
                let ptr = GlobalLock(h);
                if ptr.is_null() { return Err(windows::core::Error::from_win32()); }
                struct Locked(Raw);
                impl Drop for Locked {
                    fn drop(&mut self) { unsafe { GlobalUnlock(self.0); } }
                }
                let locked = Locked(h);
                let mut bytes = Vec::new();
                bytes.try_reserve_exact(size).map_err(|_| windows::core::Error::from_hresult(
                    HRESULT(0x8007000eu32 as i32)))?;
                bytes.extend_from_slice(std::slice::from_raw_parts(ptr as *const u8, size));
                drop(locked);
                self.effects.private_formats.borrow_mut().put(f.cfFormat, bytes)
                    .map_err(|_| windows::core::Error::from_hresult(BAD_FORMAT))?;
                // Deep copy committed first. Never consume the caller's medium
                // on error; FALSE retains it, TRUE transfers exactly once.
                if release.as_bool() {
                    let mut owned = std::ptr::read(m);
                    ReleaseStgMedium(&mut owned);
                }
            }
            return Ok(());
        }
        if medium.tymed!=1 {return Err(BAD_FORMAT.into());}
        unsafe {
            let h = medium.u.hGlobal.0;
            let size = GlobalSize(h);
            if size < 4 || size > 64 {
                return Err(BAD_FORMAT.into());
            }
            let ptr = GlobalLock(h);
            if ptr.is_null() {
                return Err(windows::core::Error::from_win32());
            }
            let effect = std::ptr::read_unaligned(ptr as *const u32);
            GlobalUnlock(h);
            if !matches!(effect, 0 | 1 | 2 | 4) {
                return Err(INVALID.into());
            }
            // Performed MOVE / Paste Succeeded MOVE requests source cleanup.
            // Refuse that unsupported operation before accepting ownership of
            // the medium. Logical MOVE alone does not request source deletion.
            if effect == 2 && (f.cfFormat == self.performed || f.cfFormat == self.paste) {
                self.effects.source_cleanup_rejected.set(true);
                return Err(NOT_IMPL.into());
            }
            let receipt = if f.cfFormat == self.performed {
                &self.effects.performed
            } else if f.cfFormat == self.logical {
                &self.effects.logical
            } else { &self.effects.paste };
            if receipt.get().is_some_and(|previous| previous != effect) {
                self.effects.feedback_conflict.set(true);
            } else { receipt.set(Some(effect)); }
            if release.as_bool() {
                let mut owned = std::ptr::read(m);
                ReleaseStgMedium(&mut owned);
            }
        }
        Ok(())
    }
    fn EnumFormatEtc(&self, direction: u32) -> WResult<IEnumFORMATETC> {
        if direction != 1 {
            return Err(NOT_IMPL.into());
        }
        let mut formats = if self.shell_idlist.is_some() { vec![self.shell_format, 15] } else { vec![15] };
        let store=self.effects.private_formats.borrow();
        formats.extend(store.formats());
        let formats=formats.into_iter().map(|id|{let mut f=etc(id);f.tymed=store.medium(id).unwrap_or(1);f}).collect();
        Ok(Formats {
            formats,
            at: Cell::new(0),
        }
        .into())
    }
    fn DAdvise(
        &self,
        _: *const FORMATETC,
        _: u32,
        _: windows::core::Ref<IAdviseSink>,
    ) -> WResult<u32> {
        Err(NOT_IMPL.into())
    }
    fn DUnadvise(&self, _: u32) -> WResult<()> {
        Err(NOT_IMPL.into())
    }
    fn EnumDAdvise(&self) -> WResult<IEnumSTATDATA> {
        Err(NOT_IMPL.into())
    }
}
#[allow(non_snake_case)]
impl IDataObjectAsyncCapability_Impl for PathsData_Impl {
    fn SetAsyncMode(&self, enabled: BOOL) -> WResult<()> {
        if enabled.as_bool() && self.effects.synchronous_only.get() {
            return Err(NOT_IMPL.into());
        }
        let mut state = self.effects.asynchronous.get();
        state.set_mode(enabled.as_bool()).map_err(|_| windows::core::Error::from_hresult(INVALID))?;
        self.effects.asynchronous.set(state);
        Ok(())
    }
    fn GetAsyncMode(&self) -> WResult<BOOL> {
        Ok(self.effects.asynchronous.get().enabled().into())
    }
    fn StartOperation(&self, reserved: windows::core::Ref<'_, IBindCtx>) -> WResult<()> {
        let mut state = self.effects.asynchronous.get();
        let accepted = state.start(!reserved.is_null());
        self.effects.asynchronous.set(state);
        accepted.map_err(|_| windows::core::Error::from_hresult(INVALID))
    }
    fn InOperation(&self) -> WResult<BOOL> {
        Ok(self.effects.asynchronous.get().in_operation().into())
    }
    fn EndOperation(&self, result: HRESULT, reserved: windows::core::Ref<'_, IBindCtx>, effect: u32) -> WResult<()> {
        #[cfg(test)]
        self.effects.callback_thread.set(unsafe { GetCurrentThreadId() });
        let mut state = self.effects.asynchronous.get();
        let accepted = state.end(result.0, effect, !reserved.is_null());
        self.effects.asynchronous.set(state);
        accepted.map_err(|_| windows::core::Error::from_hresult(INVALID))?;
        if result.0 == 0 && effect == 2 {
            self.effects.source_cleanup_rejected.set(true);
        }
        if result.0 == 0 && self.effects.source_cleanup_rejected.get() {
            // End's effects have the same semantics as Performed DropEffect.
            // The completion was received, but source cleanup is unsupported.
            return Err(NOT_IMPL.into());
        }
        Ok(())
    }
}

/// Run on the source STA after Drop. Pump COM callbacks without keeping input
/// queues attached or blocking GPUI. The deadline never authorizes file cleanup.
fn wait_completion(
    effects: &Effects,
    cancel: &Cancel,
    owner: Option<isize>,
    deadline: Instant,
    mut verified_effect: impl FnMut() -> Option<Completion>,
) -> Completion {
    loop {
        let mut state = effects.asynchronous.get();
        if let Some(terminal) = state.terminal() { return terminal; }
        let stop = if !state.started() { Some(Completion::Synchronous) }
            else if cancel.is_cancelled()
                || owner.is_some_and(|h| !unsafe { IsWindow(Some(HWND(h as Raw))) }.as_bool()) {
                Some(Completion::WaitingCancelled)
            } else {
                verified_effect().or_else(|| (Instant::now() >= deadline).then_some(Completion::TimedOut))
            };
        if let Some(stop) = stop {
            let terminal = state.seal(stop);
            effects.asynchronous.set(state);
            return terminal;
        }
        // PeekMessage also services incoming marshalled COM calls on this STA.
        // Bound each batch so a busy target cannot starve cancellation/deadline.
        for _ in 0..64 {
            let mut message = MSG::default();
            if !unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() { break; }
            if message.message == WM_QUIT {
                cancel.cancel();
                break;
            }
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if effects.asynchronous.get().terminal().is_none() {
            let remaining = deadline.saturating_duration_since(Instant::now()).as_millis().min(20) as u32;
            unsafe { MsgWaitForMultipleObjectsEx(None, remaining, QS_ALLINPUT, MWMO_INPUTAVAILABLE); }
        }
    }
}

/// Explorer's optimized move keeps the file IDs. A matching file name alone is
/// never sufficient, and a copy or a cross-volume move cannot satisfy this check.
fn moved_to_desktop(files: &[LocatedFile], desktop: &LocatedFile) -> bool {
    !files.is_empty() && files.iter().all(|source| {
        source.id.volume == desktop.id.volume
            && source.path.file_name().is_some_and(|name| {
                locate(&desktop.path.join(name)).is_ok_and(|target| target.id == source.id)
            })
            && locate(&source.path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    })
}

fn observe_sources(files: Vec<LocatedFile>) -> Vec<(LocatedFile, String)> {
    files.into_iter().map(|f| {
        let state = match locate(&f.path) {
            Ok(now) if now.id == f.id => "Unchanged".to_string(),
            Ok(_) => "Replaced".to_string(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => "Missing".to_string(),
            Err(e) => format!("Unreadable: {e}"),
        };
        (f, state)
    }).collect()
}

#[implement(IEnumFORMATETC, Agile = false)]
struct Formats {
    formats: Vec<FORMATETC>,
    at: Cell<usize>,
}
#[allow(non_snake_case)]
impl IEnumFORMATETC_Impl for Formats_Impl {
    fn Next(&self, n: u32, out: *mut FORMATETC, fetched: *mut u32) -> HRESULT {
        if out.is_null() || (n != 1 && fetched.is_null()) || n > 16 {
            return INVALID;
        }
        let start = self.at.get();
        let count = (n as usize).min(self.formats.len().saturating_sub(start));
        for i in 0..count {
            unsafe {
                out.add(i).write(self.formats[start + i]);
            }
        }
        self.at.set(start + count);
        if !fetched.is_null() {
            unsafe {
                fetched.write(count as u32);
            }
        }
        if count == n as usize { S_OK_ } else { S_FALSE_ }
    }
    fn Skip(&self, n: u32) -> WResult<()> {
        self.at.set(
            self.at
                .get()
                .saturating_add(n as usize)
                .min(self.formats.len()),
        );
        Ok(())
    }
    fn Reset(&self) -> WResult<()> {
        self.at.set(0);
        Ok(())
    }
    fn Clone(&self) -> WResult<IEnumFORMATETC> {
        Ok(Formats {
            formats: self.formats.clone(),
            at: Cell::new(self.at.get()),
        }
        .into())
    }
}
#[implement(IDropSource, Agile = false)]
struct Source {
    owner: isize,
    cancel: Cancel,
    deadline: Instant,
    queries: Cell<u32>,
}
#[allow(non_snake_case)]
impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        let queries = self.queries.get().saturating_add(1);
        self.queries.set(queries);
        if queries <= 2 {
            diagnostic(&format!(
                "continuation {queries}: keys={} escape={}",
                keys.0,
                escape.as_bool()
            ));
        }
        if escape.as_bool()
            || self.cancel.is_cancelled()
            || Instant::now() >= self.deadline
            || !unsafe { IsWindow(Some(HWND(self.owner as Raw))) }.as_bool()
        {
            return DRAGDROP_S_CANCEL;
        }
        if keys.0 & 1 == 0 {
            DRAGDROP_S_DROP
        } else {
            S_OK_
        }
    }
    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}
fn data(
    bytes: Vec<u8>,
    validation: Option<(Vec<LocatedFile>, Option<Vec<PathBuf>>)>,
) -> (IDataObject, std::rc::Rc<Effects>) {
    let effects = std::rc::Rc::new(Effects::default());
    let shell_idlist = validation.as_ref().and_then(|(files, _)| shell_items::payload(files));
    diagnostic(if shell_idlist.is_some() { "Shell IDList Array available" } else { "using CF_HDROP path format" });
    (
        PathsData {
            validation,
            bytes,
            shell_idlist,
            shell_format: format("Shell IDList Array"),
            performed: format("Performed DropEffect"),
            logical: format("Logical Performed DropEffect"),
            paste: format("Paste Succeeded"),
            effects: effects.clone(),
        }
        .into(),
        effects,
    )
}
pub fn start(
    owner: isize,
    files: Vec<LocatedFile>,
    roots: Vec<PathBuf>,
) -> Result<Handoff, String> {
    start_with_scope(owner, files, Some(roots), None, None)
}
/// The caller must already have captured this exact user selection. This is the
/// user-operation scope; isolated harnesses keep using start with explicit roots.
pub fn start_captured(owner: isize, files: Vec<LocatedFile>) -> Result<Handoff, String> {
    start_with_scope(owner, files, None, None, None)
}
/// Press/context guards apply only before OLE takes ownership. The normal OLE
/// release remains a DROP, rather than being mistaken for task cancellation.
pub fn start_captured_guarded(owner: isize, files: Vec<LocatedFile>, press: Cancel, source: Cancel) -> Result<Handoff, String> {
    start_with_scope(owner, files, None, Some((press, source)), None)
}
pub fn start_guarded(owner: isize, files: Vec<LocatedFile>, roots: Vec<PathBuf>, press: Cancel, source: Cancel) -> Result<Handoff, String> {
    start_with_scope(owner, files, Some(roots), Some((press, source)), None)
}
pub fn start_captured_guarded_with_preview(owner:isize,files:Vec<LocatedFile>,press:Cancel,source:Cancel,preview:Option<Arc<preview::Preview>>)->Result<Handoff,String>{
 start_with_scope(owner,files,None,Some((press,source)),preview)
}
pub fn start_guarded_with_preview(owner:isize,files:Vec<LocatedFile>,roots:Vec<PathBuf>,press:Cancel,source:Cancel,preview:Option<Arc<preview::Preview>>)->Result<Handoff,String>{
 start_with_scope(owner,files,Some(roots),Some((press,source)),preview)
}
fn preflight_cancelled(guard: &Option<(Cancel, Cancel)>) -> bool {
    guard.as_ref().is_some_and(|(press, source)| press.is_cancelled() || source.is_cancelled())
}
fn start_with_scope(owner: isize, files: Vec<LocatedFile>, roots: Option<Vec<PathBuf>>, guard: Option<(Cancel, Cancel)>, preview:Option<Arc<preview::Preview>>) -> Result<Handoff, String> {
    if preflight_cancelled(&guard) || !left_button_down() || (guard.is_some() && !ensure_capture(owner)) {
        return Err("鼠标左键已释放；没有启动原生拖出".into());
    }
    let bytes = payload(&files)?;
    check_count(files.len())?;
    if ACTIVE
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err("已有原生拖出尚未结束".into());
    }
    let cancel = Cancel::default();
    let task = cancel.clone();
    let thread = Arc::new(AtomicU32::new(0));
    let tid = thread.clone();
    let phase = Arc::new(AtomicU32::new(receipts::DRAGGING));
    let progress = phase.clone();
    let (tx, rx) = mpsc::sync_channel(1);
    let spawned = std::thread::Builder::new()
        .name("fm-ole-source".into())
        .spawn(move || {
            struct Active;
            impl Drop for Active {
                fn drop(&mut self) {
                    ACTIVE.store(false, Ordering::Release);
                }
            }
            let _active = Active;
            tid.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
            let result = (|| {
                unsafe { OleInitialize(None) }.map_err(|e| e.to_string())?;
                struct Ole;
                impl Drop for Ole {
                    fn drop(&mut self) {
                        unsafe {
                            OleUninitialize();
                        }
                    }
                }
                let _ole = Ole;
                let _input = InputAttachment::for_owner(owner)?;
                verify_capture(&files, roots.as_deref())?;
                if task.is_cancelled() || preflight_cancelled(&guard) || !left_button_down() {
                    return Err("原生拖出交接前已取消".into());
                }
                let (object, effects) = data(bytes, Some((files.clone(), roots.clone())));
                // Optional artwork must never turn a valid handoff into an error.
                // Keep the helper alive until this handoff/completion scope exits.
                let _drag_image = match initialize_drag_image_preview(owner, &files, &object, &effects, preview.as_deref()) {
                    Ok(image) => Some(image),
                    Err(reason) => {
                        effects.private_formats.borrow_mut().clear();
                        diagnostic(&format!("using default drag cursors: {reason}"));
                        None
                    }
                };
                // Optional Shell format/image construction may take time. A released
                // button/cancelled gesture must never start a late native drop.
                if task.is_cancelled() || preflight_cancelled(&guard) || !left_button_down() {
                    return Err("原生拖出交接前已取消".into());
                }
                let source: IDropSource = Source {
                    owner,
                    cancel: task.clone(),
                    deadline: Instant::now() + Duration::from_secs(60),
                    queries: Cell::new(0),
                }
                .into();
                let asynchronous: IDataObjectAsyncCapability = object.cast().map_err(|e| e.to_string())?;
                let slot = receipts::AsyncSlot::acquire();
                effects.synchronous_only.set(slot.is_none());
                unsafe { asynchronous.SetAsyncMode(slot.is_some()) }.map_err(|e| e.to_string())?;
                let mut effect = DROPEFFECT_NONE;
                let _deadline = PumpDeadline::new(60_000)?;
                if guard.is_some() {
                    // InputAttachment joins only the source queue. Keep its OS
                    // capture through all expensive preparation/image work, then
                    // release immediately before the unchanged OLE handoff.
                    // During fast unfocused click-to-activate drags, Windows may
                    // drop capture to NULL while the physical button stays down;
                    // only refuse if another window owns capture or the press ended.
                    let capture_ok = owns_capture(owner) || unsafe { GetCapture().is_null() };
                    if preflight_cancelled(&guard) || !capture_ok
                        || !left_button_down() || !release_owned_capture(owner)
                        || preflight_cancelled(&guard) || !left_button_down() {
                        return Err("Native drag press ended before OLE handoff".into());
                    }
                }
                diagnostic("entering DoDragDrop");
                let returned = unsafe { DoDragDrop(&object, &source, DROPEFFECT(7), &mut effect) };
                diagnostic(&format!(
                    "DoDragDrop returned: HRESULT={} effect={}",
                    returned.0, effect.0
                ));
                drop(_deadline);
                drop(_input);
                // Release the global drag gate as soon as DoDragDrop returns so
                // a long async copy (e.g. Explorer copying large videos) never
                // blocks the user from starting another drag gesture.
                // Publish this particular gesture's release before another window
                // can acquire the global OLE input gate. Verification may take minutes.
                progress.store(receipts::RELEASED, Ordering::Release);
                drop(_active);
                let in_operation = unsafe { asynchronous.InOperation() }.map_err(|e| e.to_string())?;
                if in_operation.as_bool() { progress.store(receipts::WAITING, Ordering::Release); }
                let desktop = if in_operation.as_bool() && returned.0 == 0x40100 && matches!(effect.0, 0 | 1 | 2) {
                    crate::shell_commands::features::home::desktop_directory().ok()
                        .and_then(|path| locate(&path).ok())
                        .filter(|desktop| files.iter().all(|file| file.id.volume == desktop.id.volume))
                } else { None };
                let mut next_desktop_check = Instant::now();
                let mut copy_receipts_at = None;
                let completion = wait_completion(&effects, &task, Some(owner),
                    Instant::now() + Duration::from_secs(600), || {
                        if effects.feedback_conflict.get() || effects.source_cleanup_rejected.get() {
                            return None;
                        }
                        // Some Explorer targets supply both performed COPY receipts
                        // and omit EndOperation. Give an explicit completion a chance
                        // to arrive before settling on those consistent receipts.
                        if returned.0 == 0x40100 && copy_effects_match(
                            effect.0, effects.performed.get(), effects.logical.get(), effects.paste.get(),
                        ) {
                            let received = copy_receipts_at.get_or_insert_with(Instant::now);
                            return (received.elapsed() >= Duration::from_millis(300))
                                .then_some(Completion::CopyEffectsVerified);
                        }
                        let desktop = desktop.as_ref()?;
                        if Instant::now() < next_desktop_check
                            || matches!(effects.performed.get(), Some(1 | 2 | 4))
                            || matches!(effects.logical.get(), Some(1 | 4))
                            || effects.paste.get().is_some()
                        {
                            return None;
                        }
                        next_desktop_check = Instant::now() + Duration::from_millis(300);
                        moved_to_desktop(&files, desktop).then_some(Completion::DesktopMoveVerified)
                    });
                progress.store(receipts::RELEASED, Ordering::Release);
                drop(slot);
                let states = observe_sources(files);
                Ok(Outcome {
                    returned: returned.0,
                    effect: effect.0,
                    performed: effects.performed.get(),
                    logical: effects.logical.get(),
                    paste_succeeded: effects.paste.get(),
                    completion,
                    feedback_conflict: effects.feedback_conflict.get(),
                    source_cleanup_rejected: effects.source_cleanup_rejected.get(),
                    sources: states,
                })
            })();
            let _ = tx.send(result);
            tid.store(0, Ordering::Release);
        });
    if let Err(e) = spawned {
        ACTIVE.store(false, Ordering::Release);
        return Err(e.to_string());
    }
    Ok(Handoff { rx, cancel, thread, phase })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(volume: u64, object: u64) -> LocatedFile {
        LocatedFile { id:FileId {volume,object},path:format!("C:/sample/{object}").into() }
    }
    #[test]
    fn p0_drop_modifiers_respect_volumes_and_do_not_downgrade_links() {
        use fm_contracts::OperationKind::{Copy,Move};
        let target=sample(1,10); let same=sample(1,1); let other=sample(2,2);
        assert_eq!(transfer_kind(DropModifiers::default(),&[same.clone()],&target).unwrap(),Move);
        assert_eq!(transfer_kind(DropModifiers::default(),&[other.clone()],&target).unwrap(),Copy);
        assert_eq!(transfer_kind(DropModifiers::default(),&[same.clone(),other.clone()],&target).unwrap(),Copy);
        assert_eq!(transfer_kind(DropModifiers {control:true,..Default::default()},&[same.clone()],&target).unwrap(),Copy);
        assert_eq!(transfer_kind(DropModifiers {shift:true,..Default::default()},&[other],&target).unwrap(),Move);
        for modifiers in [DropModifiers {alt:true,..Default::default()},
            DropModifiers {control:true,shift:true,alt:false}] {
            assert!(transfer_kind(modifiers,&[same.clone()],&target).is_err());
        }
        assert!(transfer_kind(DropModifiers::default(),&[],&target).is_err());
    }
    #[test]
    fn p0_target_receipts_cannot_authorize_source_deletion() {
        let mut outcome=Outcome {returned:0x40100,effect:2,performed:Some(2),logical:None,
            paste_succeeded:None,completion:Completion::Synchronous,feedback_conflict:false,
            source_cleanup_rejected:false,sources:vec![(sample(1,1),"Unchanged".into())]};
        assert_eq!(outcome.confirmed_effect(),None);
        outcome.sources[0].1="Missing".into();
        assert_eq!(outcome.confirmed_effect(),None); // nonoptimized cleanup is refused
        outcome.performed=Some(0);outcome.logical=Some(2);
        assert_eq!(outcome.confirmed_effect(),Some(2));
        outcome.returned=0x40101;
        assert_eq!(outcome.confirmed_effect(),None);
    }

    #[test]
    fn p0_drop_admission_rejects_cycles_and_replaced_sources_without_writes() {
        let parent=std::env::temp_dir().canonicalize().unwrap();
        let root=parent.join(format!("fm-p0-drop-{}-{}",std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&root).unwrap();
        struct Fixture(PathBuf,PathBuf);
        impl Drop for Fixture {fn drop(&mut self) {
            assert_eq!(self.0.canonicalize().unwrap().parent(),Some(self.1.as_path()));
            assert!(self.0.file_name().unwrap().to_string_lossy().starts_with("fm-p0-drop-"));
            std::fs::remove_dir_all(&self.0).unwrap();
        }}
        let _fixture=Fixture(root.clone(),parent);
        std::fs::create_dir_all(root.join("source/child")).unwrap();
        std::fs::create_dir(root.join("destination")).unwrap();
        std::fs::write(root.join("source/file.txt"),b"original").unwrap();
        let source=locate(&root.join("source")).unwrap();
        let child=locate(&root.join("source/child")).unwrap();
        let file=locate(&root.join("source/file.txt")).unwrap();
        let target=locate(&root.join("destination")).unwrap();
        verify_capture(&[file.clone()],None).unwrap();
        assert!(verify_capture(&[file.clone()],Some(&[])).is_err());
        validate_directory_references(&[source.clone(),child.clone()]).unwrap();
        assert!(validate_directory_references(&[source.clone(),file.clone()]).is_err());
        validate_transfer(&[source.clone()],&target).unwrap();
        assert!(validate_transfer(&[source.clone()],&source).is_err());
        assert!(validate_transfer(&[source.clone()],&child).is_err());
        assert!(validate_transfer_for_drop(&[source.clone()],&child,true).is_err());
        assert!(validate_transfer_for_drop(&[source.clone()],&source,true).is_err());
        validate_transfer_for_drop(&[file.clone()], &source, true).unwrap();
        assert!(validate_transfer(&[source.clone(),child],&target).is_err());
        assert!(validate_transfer(&[file.clone(),file.clone()],&target).is_err());
        assert!(validate_transfer(&[file.clone()],&source).is_err());
        let mut replaced=target.clone();replaced.id.object^=1;
        assert!(validate_transfer(&[file.clone()],&replaced).is_err());
        std::fs::rename(&file.path,root.join("source/original.txt")).unwrap();
        std::fs::write(&file.path,b"replacement").unwrap();
        assert!(validate_transfer(&[file],&target).is_err());
        assert_eq!(std::fs::read(root.join("source/original.txt")).unwrap(),b"original");
        assert_eq!(std::fs::read(root.join("source/file.txt")).unwrap(),b"replacement");
        assert_eq!(std::fs::read_dir(&target.path).unwrap().count(),0);
        assert!(contains_path(Path::new(r"c:\source"),Path::new(r"c:\source\child")));
        assert!(!contains_path(Path::new(r"c:\source"),Path::new(r"c:\source-other")));
    }
    #[test]
    fn m15_rejects_foreign_or_missing_input_owner() {
        assert!(InputAttachment::for_owner(0).is_err());
    }
    #[test]
    fn m15_idle_timer_posts_only_to_its_own_pump_queue() {
        let _deadline = PumpDeadline::new(20).unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            let mut timer = MSG::default();
            if unsafe { PeekMessageW(&mut timer, None, WM_TIMER, WM_TIMER, PM_REMOVE) }.as_bool() {
                let _ = unsafe { DispatchMessageW(&timer) };
            }
            let mut wake = MSG::default();
            if unsafe { PeekMessageW(&mut wake, None, WM_KEYDOWN, WM_KEYDOWN, PM_REMOVE) }.as_bool()
            {
                assert!(wake.hwnd.0.is_null());
                assert_eq!(wake.wParam.0, 0x1b);
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("task-local timer did not wake the idle pump");
    }

    #[test]
    fn m15_data_object_boundaries_and_owned_hglobal() {
        unsafe {
            OleInitialize(None).unwrap();
        }
        let file = LocatedFile {
            id: fm_contracts::FileId {
                volume: 1,
                object: 2,
            },
            path: PathBuf::from("E:\\样本\\中文.txt"),
        };
        let bytes = payload(&[file]).unwrap();
        let (object, effects) = data(bytes.clone(), None);
        let f = etc(15);
        assert_eq!(unsafe { object.QueryGetData(&f) }, S_OK_);
        let mut m = unsafe { object.GetData(&f) }.unwrap();
        unsafe {
            let h = m.u.hGlobal.0;
            assert!(GlobalSize(h) >= bytes.len() && GlobalSize(h) <= bytes.len() + 16);
            let ptr = GlobalLock(h);
            assert_eq!(
                std::slice::from_raw_parts(ptr as *const u8, bytes.len()),
                bytes
            );
            GlobalUnlock(h);
            ReleaseStgMedium(&mut m);
        }
        let bad = etc(999);
        assert_ne!(unsafe { object.QueryGetData(&bad) }, S_OK_);
        assert!(effects.performed.get().is_none());
        let e = unsafe { object.EnumFormatEtc(1) }.unwrap();
        let mut a = [FORMATETC::default(); 2];
        let mut fetched = 0;
        assert_eq!(unsafe { e.Next(&mut a, Some(&mut fetched)) }, S_FALSE_);
        assert_eq!(fetched, 1);
        assert_eq!(a[0].cfFormat, 15);
        assert_ne!(unsafe { object.QueryGetData(&etc(format("Preferred DropEffect"))) }, S_OK_);
        assert!(payload(&[]).is_err());
        unsafe {
            OleUninitialize();
        }
    }

    #[test]
    fn m15_effect_receipt_transfers_medium_ownership_without_file_execution() {
        unsafe {
            OleInitialize(None).unwrap();
        }
        let (object, effects) = data(vec![0; 22], None);
        let medium = unsafe {
            let h = GlobalAlloc(2, 4);
            assert!(!h.is_null());
            let ptr = GlobalLock(h);
            assert!(!ptr.is_null());
            std::ptr::write_unaligned(ptr as *mut u32, 1);
            GlobalUnlock(h);
            STGMEDIUM { tymed:1, u:STGMEDIUM_0 {hGlobal:HGLOBAL(h)},
                pUnkForRelease:std::mem::ManuallyDrop::new(None) }
        };
        let performed = etc(format("Performed DropEffect"));
        unsafe {
            object.SetData(&performed, &medium, true).unwrap();
        }
        assert_eq!(effects.performed.get(), Some(1));
        assert!(effects.logical.get().is_none());
        unsafe {
            OleUninitialize();
        }
    }
    #[test]
    fn m15_delayed_path_publication_rejects_real_replaced_identity() {
        let parent = std::env::temp_dir().canonicalize().unwrap();
        let root = parent.join(format!(
            "m15-native-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        struct Fixture(PathBuf, PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                assert_eq!(
                    self.0.canonicalize().unwrap().parent(),
                    Some(self.1.as_path())
                );
                assert!(
                    self.0
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with("m15-native-")
                );
                for name in ["source.txt", "original.txt"] {
                    let p = self.0.join(name);
                    if p.exists() {
                        std::fs::remove_file(p).unwrap();
                    }
                }
                std::fs::remove_dir(&self.0).unwrap();
            }
        }
        let _fixture = Fixture(root.clone(), parent);
        let path = root.join("source.txt");
        std::fs::write(&path, b"original source").unwrap();
        let file = locate(&path).unwrap();
        verify(&[file.clone()], &[root.clone()]).unwrap();
        unsafe {
            OleInitialize(None).unwrap();
        }
        let (object, _) = data(
            payload(&[file.clone()]).unwrap(),
            Some((vec![file.clone()], Some(vec![root.clone()]))),
        );
        std::fs::rename(&path, root.join("original.txt")).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        assert!(verify(&[file], &[root.clone()]).is_err());
        assert!(unsafe { object.GetData(&etc(15)) }.is_err());
        assert_eq!(
            std::fs::read(root.join("original.txt")).unwrap(),
            b"original source"
        );
        assert_eq!(std::fs::read(path).unwrap(), b"replacement");
        unsafe {
            OleUninitialize();
        }
    }
    #[test]
    fn m15_source_cancel_and_release_have_distinct_results() {
        let cancel = Cancel::default();
        cancel.cancel();
        let src: IDropSource = Source {
            owner: 0,
            cancel,
            deadline: Instant::now() + Duration::from_secs(2),
            queries: Cell::new(0),
        }
        .into();
        assert_eq!(
            unsafe { src.QueryContinueDrag(false, MODIFIERKEYS_FLAGS(1)) },
            DRAGDROP_S_CANCEL
        );
        assert_eq!(
            unsafe { src.GiveFeedback(DROPEFFECT(7)) },
            DRAGDROP_S_USEDEFAULTCURSORS
        );
    }
}

#[cfg(test)]
mod async_tests;

#[cfg(test)]
#[path = "../../../vendor/gpui/src/platform/windows/drop_policy.rs"]
mod m15_drop_policy;

#[cfg(test)]
#[path = "../../../vendor/gpui/src/platform/windows/inbound_move.rs"]
mod m77_inbound_receipt;
#[cfg(test)]
#[path = "../../../vendor/gpui/src/external_move.rs"]
mod m77_claims;
#[cfg(test)]
mod inbound_receipt_tests;

#[cfg(test)] mod helper_integration_tests;

// Only the source-owned Shell helper may supply IStream metadata. Foreign drop
// targets retain the existing HGLOBAL-only contract, so no arbitrary remote
// stream is synchronously read during the external drag/completion pump.
fn initialize_drag_image(owner:isize,files:&[LocatedFile],object:&IDataObject,effects:&Effects)->Result<drag_image::DragImage,String>{
    initialize_drag_image_preview(owner,files,object,effects,None)
}
fn initialize_drag_image_preview(owner:isize,files:&[LocatedFile],object:&IDataObject,effects:&Effects,preview:Option<&preview::Preview>)->Result<drag_image::DragImage,String>{
    struct Gate<'a>(&'a Cell<bool>,bool);
    impl Drop for Gate<'_>{fn drop(&mut self){self.0.set(self.1);}}
    let _gate=Gate(&effects.accepting_helper_streams,effects.accepting_helper_streams.replace(true));
    drag_image::initialize_with_preview(owner,files,object,preview)
}
