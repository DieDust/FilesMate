//! Windows mutation primitives. The business layer supplies captured identities.
use crate::*;
use fm_contracts::Cancel;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use windows::Win32::Storage::FileSystem::{FILE_RENAME_INFO, FileRenameInfo};
use windows::{
    Win32::{System::Com::*, UI::Shell::*},
    core::{HRESULT, Ref, implement},
};
#[path = "shell_progress.rs"]
mod shell_progress;
use shell_progress::{shell_step, with_global_progress};
#[path = "recycle_probe.rs"]
mod recycle_probe;
#[path = "recycle_diagnostics.rs"]
pub mod recycle_diagnostics;
#[path = "shell_observation.rs"]
mod shell_observation;
pub use shell_observation::{RECYCLE_ABORTED, RECYCLE_ACCESS_DENIED, RECYCLE_FAILED, RECYCLE_IN_USE, RECYCLE_REMOVABLE, RECYCLE_UNAVAILABLE, RecycleRefusal, ShellObservation};

pub fn mutation_lease(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(0x10000)
        .share_mode(1)
        .custom_flags(0x02000000 | 0x00200000)
        .open(path)
}
/// Batch fingerprinting and rename share one owned handle, denying foreign writes/deletes.
pub fn batch_lease(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(0x80000000 | 0x10000)
        .share_mode(1)
        .custom_flags(0x02000000 | 0x00200000)
        .open(path)
}
/// Creates private staging with a handle that can publish the same object by rename.
pub fn create_rename_stage(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .access_mode(0xc001_0000) // GENERIC_READ | GENERIC_WRITE | DELETE
        .share_mode(1)
        .create_new(true)
        .open(path)
}
/// Until stream-aware receipts exist, never silently drop alternate file data.
pub fn reject_alternate_streams(path: &Path) -> io::Result<()> {
    #[repr(C)]
    struct StreamData {
        size: i64,
        name: [u16; 296],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FindFirstStreamW(
            path: *const u16,
            level: u32,
            data: *mut StreamData,
            flags: u32,
        ) -> *mut std::ffi::c_void;
        fn FindNextStreamW(handle: *mut std::ffi::c_void, data: *mut StreamData) -> i32;
        fn FindClose(handle: *mut std::ffi::c_void) -> i32;
    }
    let path: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .map(|c| if c == 47 { 92 } else { c })
        .chain(Some(0))
        .collect();
    let mut data = StreamData {
        size: 0,
        name: [0; 296],
    };
    let handle = unsafe { FindFirstStreamW(path.as_ptr(), 0, &mut data, 0) };
    if handle as isize == -1 {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(38) {
            Ok(())
        } else {
            Err(error)
        };
    }
    let result = (|| {
        loop {
            let len = data
                .name
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(data.name.len());
            if &data.name[..len] != "::$DATA".encode_utf16().collect::<Vec<_>>().as_slice() {
                return Err(io::Error::other(
                    "alternate data streams require stream-aware copy/undo; original retained",
                ));
            }
            if unsafe { FindNextStreamW(handle, &mut data) } == 0 {
                let error = io::Error::last_os_error();
                return if error.raw_os_error() == Some(38) {
                    Ok(())
                } else {
                    Err(error)
                };
            }
        }
    })();
    unsafe { FindClose(handle) };
    result
}
/// Rename the object referred to by the lease, rather than re-opening its path.
pub fn rename_leased(file: &File, target: &Path) -> io::Result<()> {
    let full = std::path::absolute(target)?;
    let name: Vec<u16> = full.as_os_str().encode_wide().collect();
    // FILE_RENAME_INFO is variable length. Vec<u64> preserves HANDLE alignment.
    let offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    // Include a terminating WCHAR independently of alignment padding. Win32 path
    // conversion also reads the terminator for fully-qualified DOS paths.
    let bytes = offset + (name.len() + 1) * 2;
    let mut buffer = vec![0u64; bytes.div_ceil(8)];
    let info = buffer.as_mut_ptr() as *mut FILE_RENAME_INFO;
    unsafe {
        (*info).Anonymous.ReplaceIfExists = false;
        (*info).RootDirectory = HANDLE::default();
        (*info).FileNameLength = (name.len() * 2) as u32;
        std::ptr::copy_nonoverlapping(name.as_ptr(), (*info).FileName.as_mut_ptr(), name.len());
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileRenameInfo,
            info as *const _,
            bytes as u32,
        )
        .map_err(io::Error::other)
    }
}

#[derive(Clone, Debug)]
pub struct Recycled {
    pub parsing: String,
    pub file: LocatedFile,
}
#[implement(IFileOperationProgressSink)]
struct Sink {
    source: LocatedFile,
    cancel: Cancel,
    recycle: bool,
    progress_only: bool,
    receipt: Arc<Mutex<Option<Result<(String, PathBuf), String>>>>,
    refusal: Arc<Mutex<Option<RecycleRefusal>>>,
    delete_result: Option<Arc<Mutex<Option<HRESULT>>>>,
}
fn aborted() -> windows::core::Error {
    windows::core::Error::from_hresult(HRESULT(0x80004004u32 as i32))
}
fn shell_name(item: &IShellItem, kind: SIGDN) -> windows::core::Result<String> {
    unsafe {
        let p = item.GetDisplayName(kind)?;
        let s = p.to_string();
        CoTaskMemFree(Some(p.0 as *const _));
        Ok(s.map_err(|_| aborted())?)
    }
}
impl Sink_Impl {
    fn before(&self) -> windows::core::Result<()> {
        if self.cancel.is_cancelled() || (!self.progress_only && verify(&self.source).is_err()) {
            return Err(aborted());
        }
        Ok(())
    }
    fn after(&self, hr: HRESULT, item: Ref<'_, IShellItem>) {
        // Global notifications may include descendants. Only the original
        // per-item sink is allowed to publish this operation's object receipt.
        if self.progress_only { return; }
        let value = if hr.is_err() {
            Err(format!("Shell item outcome 0x{:08X}", hr.0))
        } else if let Some(item) = item.as_ref() {
            (|| -> windows::core::Result<_> {
                Ok((
                    shell_name(item, SIGDN_DESKTOPABSOLUTEPARSING)?,
                    PathBuf::from(shell_name(item, SIGDN_FILESYSPATH)?),
                ))
            })()
            .map_err(|e| e.to_string())
        } else {
            Err("Shell omitted the new object; outcome must be checked, no automatic retry".into())
        };
        *self.receipt.lock().unwrap() = Some(value);
    }
}
impl IFileOperationProgressSink_Impl for Sink_Impl {
    fn StartOperations(&self) -> windows::core::Result<()> {
        self.before()
    }
    fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreDeleteItem(&self, flags: u32, _: Ref<'_, IShellItem>) -> windows::core::Result<()> {
        self.before()?;
        if self.progress_only { return Ok(()); }
        if self.recycle && flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            *self.refusal.lock().unwrap() = Some(RecycleRefusal::Unavailable);
            return Err(aborted());
        }
        if !self.recycle && self.delete_result.is_none() {
            return Err(aborted());
        }
        Ok(())
    }
    fn PostDeleteItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        hr: HRESULT,
        new: Ref<'_, IShellItem>,
    ) -> windows::core::Result<()> {
        if let Some(result) = &self.delete_result {
            *result.lock().unwrap() = Some(hr);
            return Ok(());
        }
        if !self.progress_only && self.recycle && hr.is_err() {
            let mut refusal = self.refusal.lock().unwrap();
            if refusal.is_none() {
                *refusal = match hr.0 as u32 {
                    0x80004004 => Some(RecycleRefusal::Aborted),
                    0x800704c7 => Some(RecycleRefusal::Cancelled),
                    _ => None,
                };
            }
        }
        self.after(hr, new);
        Ok(())
    }
    fn PreMoveItem(
        &self,
        flags: u32,
        _: Ref<'_, IShellItem>,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        self.before()?;
        if !self.progress_only && flags & TSF_OVERWRITE_EXIST.0 as u32 != 0 { return Err(aborted()); }
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
        hr: HRESULT,
        new: Ref<'_, IShellItem>,
    ) -> windows::core::Result<()> {
        self.after(hr, new);
        Ok(())
    }
    fn PreRenameItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        if self.progress_only { self.before() } else { Err(aborted()) }
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<'_, IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        if self.progress_only { self.before() } else { Err(aborted()) }
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<'_, IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<'_, IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        if self.progress_only { self.before() } else { Err(aborted()) }
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<'_, IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
        if self.cancel.is_cancelled() {
            Err(aborted())
        } else {
            Ok(())
        }
    }
    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
fn shell_operation_observed(
    source: &LocatedFile,
    parsing: &str,
    destination: Option<&Path>,
    cancel: &Cancel,
) -> io::Result<ShellObservation> {
    unsafe {
        shell_step("initialize_sta", || CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok())
            .map_err(io::Error::other)?;
    }
    let _apartment = Apartment;
    verify(source)?;
    let receipt = Arc::new(Mutex::new(None));
    let refusal = Arc::new(Mutex::new(None));
    let sink: IFileOperationProgressSink = Sink {
        source: source.clone(),
        cancel: cancel.clone(),
        recycle: destination.is_none(),
        progress_only: false,
        receipt: receipt.clone(),
        refusal: refusal.clone(),
        delete_result: None,
    }
    .into();
    let progress: IFileOperationProgressSink = Sink {
        source: source.clone(), cancel: cancel.clone(), recycle: destination.is_none(),
        progress_only: true, receipt: receipt.clone(), refusal: refusal.clone(),
        delete_result: None,
    }.into();
    let wide: Vec<u16> = parsing.encode_utf16().chain(Some(0)).collect();
    let result = unsafe {
        (|| -> windows::core::Result<()> {
            let op: IFileOperation = shell_step("create_operation", ||
                CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER))?;
            with_global_progress(&op, &progress, || {
            // No confirmation auto-accept: inability to recycle must never authorize permanent deletion.
            shell_step("set_flags", || op.SetOperationFlags(FILEOPERATION_FLAGS(
                FOF_SILENT.0
                    | FOF_NOERRORUI.0
                    | FOFX_EARLYFAILURE.0
                    | FOF_NOCONFIRMMKDIR.0
                    | if destination.is_some() { FOF_RENAMEONCOLLISION.0 }
                      else { FOF_ALLOWUNDO.0 | FOFX_RECYCLEONDELETE.0 },
            )))?;
            let item: IShellItem = shell_step("parse_source", ||
                SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None))?;
            if let Some(destination) = destination {
                let parent = destination.parent().ok_or_else(aborted)?;
                let shell_parent = shell_file_path(parent).map_err(|e| {
                    windows::core::Error::new(
                        windows::core::HRESULT(0x80070057u32 as i32),
                        e.to_string(),
                    )
                })?;
                let dir: Vec<u16> = shell_parent.encode_utf16().chain(Some(0)).collect();
                let name: Vec<u16> = destination
                    .file_name()
                    .ok_or_else(aborted)?
                    .encode_wide()
                    .chain(Some(0))
                    .collect();
                let folder: IShellItem = shell_step("parse_destination", ||
                    SHCreateItemFromParsingName(PCWSTR(dir.as_ptr()), None))?;
                shell_step("queue_move", || op.MoveItem(&item, &folder, PCWSTR(name.as_ptr()), &sink))?;
            } else {
                shell_step("queue_recycle", || op.DeleteItem(&item, &sink))?;
            }
            shell_step("perform", || op.PerformOperations())?;
            if shell_step("get_aborted", || op.GetAnyOperationsAborted())?.as_bool() {
                return Err(aborted());
            }
            Ok(())
            })
        })()
    };
    let received = receipt.lock().unwrap().take();
    let mut observation = shell_observation::resolve_observation(result, received, locate);
    if destination.is_none() && observation.observed.is_none() && observation.failure.is_some() {
        observation.recycle_refusal = if cancel.is_cancelled() {
            Some(RecycleRefusal::Cancelled)
        } else {
            refusal.lock().unwrap().take()
        };
    }
    Ok(observation)
}
pub fn recycle(source: &LocatedFile, cancel: &Cancel) -> io::Result<Recycled> {
    recycle_observed(source,cancel)?.into_result()
}
/// Stable per-item failure for an attempted file mutation. Never infer
/// permission to retry from an arbitrary path or translated error string.
pub const FILE_ACCESS_DENIED: &str = "operation.permission.denied";

fn denied_code(code: u32) -> bool {
    matches!(code, 0x80270002 | 0x80270021 | 0x80270022 | 0x80070005 | 0x800702e4)
}

pub fn permission_denied(error: &io::Error) -> bool {
    error.raw_os_error().is_some_and(|code| matches!(code, 5 | 740) || denied_code(code as u32))
        || error.get_ref().and_then(|inner| inner.downcast_ref::<windows::core::Error>())
            .is_some_and(|inner| denied_code(inner.code().0 as u32))
}

#[test]
fn permission_retry_requires_a_native_denial() {
    for code in [5, 740, 0x80270002u32 as i32, 0x80270021u32 as i32] {
        assert!(permission_denied(&io::Error::from_raw_os_error(code)));
    }
    for code in [0x80070005u32, 0x80270022, 0x800702e4] {
        assert!(permission_denied(&io::Error::other(windows::core::Error::from_hresult(HRESULT(code as i32)))));
    }
    for code in [2, 32, 112, 1223, 0x80270027u32 as i32] {
        assert!(!permission_denied(&io::Error::from_raw_os_error(code)));
    }
    assert!(!permission_denied(&io::Error::other(r"C:\access denied\0x80270021")));
}

// RecycleItem can fail without returning an IShellItem. These HRESULTs are
// candidates only. The coordinator must verify the source before retry is safe.
fn recycle_refusal(hr: HRESULT, attempted: bool, cancelled: bool) -> Option<RecycleRefusal> {
    match hr.0 as u32 {
        // COPYENGINE_E_ACCESS_DENIED_SRC, COPYENGINE_E_ACCESS_DENIED_DEST, E_ACCESSDENIED.
        code if attempted && denied_code(code) => Some(if cancelled {
            RecycleRefusal::Cancelled
        } else {
            RecycleRefusal::AccessDenied
        }),
        // COPYENGINE_E_SHARING_VIOLATION_SRC and HRESULT_FROM_WIN32(ERROR_SHARING_VIOLATION).
        // A sharing conflict is not an access denial. Never retry it elevated.
        0x80270027 | 0x80070020 if attempted => Some(if cancelled {
            RecycleRefusal::Cancelled
        } else {
            RecycleRefusal::InUse
        }),
        0x80270036 | 0x80270037 | 0x80270038 | 0x8027003a => Some(RecycleRefusal::Unavailable),
        0x80270000 | 0x800704c7 => Some(RecycleRefusal::Cancelled),
        // ITransferSource::RecycleItem can return E_FAIL without an item on
        // removable media. This only requests verification of the original.
        // It cannot establish bin availability, a sharing conflict or access denial.
        0x80004005 if attempted => Some(if cancelled {
            RecycleRefusal::Cancelled
        } else {
            RecycleRefusal::Unspecified
        }),
        0x80004004 if cancelled => Some(RecycleRefusal::Cancelled),
        0x80004004 if attempted => Some(RecycleRefusal::Aborted),
        _ => None,
    }
}

#[test]
fn recycle_access_hresult_requires_attempt_and_respects_cancellation() {
    use RecycleRefusal::*;
    for code in [0x80270002u32, 0x80270021, 0x80270022, 0x80070005, 0x800702e4] {
        let hr = HRESULT(code as i32);
        assert_eq!(recycle_refusal(hr, true, false), Some(AccessDenied));
        assert_eq!(recycle_refusal(hr, true, true), Some(Cancelled));
        assert_eq!(recycle_refusal(hr, false, false), None);
    }
    for code in [0x80270027u32, 0x80070020] {
        let hr = HRESULT(code as i32);
        assert_eq!(recycle_refusal(hr, true, false), Some(InUse));
        assert_eq!(recycle_refusal(hr, true, true), Some(Cancelled));
        assert_eq!(recycle_refusal(hr, false, false), None);
        assert!(!permission_denied(&io::Error::other(windows::core::Error::from_hresult(hr))));
    }
    let generic = HRESULT(0x80004005u32 as i32);
    assert_eq!(recycle_refusal(generic, false, false), None);
    assert_eq!(recycle_refusal(generic, true, false), Some(Unspecified));
    assert_eq!(recycle_refusal(generic, true, true), Some(Cancelled));
    assert!(!permission_denied(&Unspecified.retained_error()));
    for code in [0x80270028u32, 0x80270023, 0x8000ffff, 0] {
        assert_eq!(recycle_refusal(HRESULT(code as i32), true, false), None);
    }
}

pub fn recycle_observed(source: &LocatedFile, cancel: &Cancel) -> io::Result<ShellObservation> {
    use recycle_diagnostics as trace;
    trace::route("shell_identity");
    let path = source
        .path
        .to_str()
        .ok_or_else(|| {
            io::Error::other(
                "Shell recycle receipt requires a Unicode parsing name; source retained",
            )
        })?
        .replace('/', "\\");
    let path = shell_file_path(Path::new(&path))?;
    if locate(Path::new(&path))?.id != source.id {
        return Err(io::Error::other(
            "Shell parsing path resolves to another identity; source retained",
        ));
    }
    // RecycleItem has no permanent-delete fallback. The transfer sink handles
    // decisions directly, so the Shell cannot show a second confirmation.
    if cancel.is_cancelled() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    unsafe {
        shell_step("initialize_sta", || CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok())
            .map_err(io::Error::other)?;
    }
    let _apartment = Apartment;
    trace::route("transfer_source");
    let callbacks = trace::Callbacks::capture();
    let mut attempted = false;
    let wide: Vec<_> = path.encode_utf16().chain(Some(0)).collect();
    let result = unsafe {
        (|| -> windows::core::Result<IShellItem> {
            let item: IShellItem = trace::step("parse_source", || shell_step("parse_source", ||
                SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)))?;
            let parent = trace::step("parent", || item.GetParent())?;
            let transfer: ITransferSource = trace::step("bind_transfer", || parent.BindToHandler(None, &BHID_Transfer))?;
            let bin: IShellItem = trace::step("bin_folder", || SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None))?;
            let sink: ITransferAdviseSink = RecycleProgress { cancel: cancel.clone(), callbacks: callbacks.clone() }.into();
            let cookie = trace::step("advise", || transfer.Advise(&sink))?;
            let result = if cancel.is_cancelled() || verify(source).is_err() {
                Err(aborted())
            } else {
                attempted = true;
                trace::step("recycle_item", || shell_step("recycle_item", || transfer.RecycleItem(&item, &bin, TSF_NORMAL.0 as u32)))
            };
            let _ = trace::step("unadvise", || transfer.Unadvise(cookie));
            result
        })()
    };
    let (status, receipt, refusal) = match result {
        Ok(item) => {
            let receipt = shell_name(&item, SIGDN_DESKTOPABSOLUTEPARSING).and_then(|parsing| {
                shell_name(&item, SIGDN_FILESYSPATH).map(|path| (parsing, PathBuf::from(path)))
            });
            (Ok(()), Some(receipt.map_err(|error| error.to_string())), None)
        }
        Err(error) => {
            let refusal = recycle_refusal(error.code(), attempted, cancel.is_cancelled());
            if !attempted && refusal.is_none() {
                return Err(io::Error::other(error));
            }
            (Err(error), None, refusal)
        }
    };
    // A generic E_FAIL alone is not evidence that a drive lacks a usable bin.
    // Probe only after a real failed attempt. Never let diagnostic mode decide
    // whether to offer a separate, user-confirmed action.
    use recycle_probe::{QueryBin, Volume};
    let mut refusal = refusal;
    let candidate = refusal == Some(RecycleRefusal::Unspecified) && callbacks.only_generic_file_failure();
    let volume = (status.is_err() && attempted && !cancel.is_cancelled()
        && (candidate || callbacks.tracing()))
        .then(|| Volume::read(&source.path, if callbacks.tracing() { QueryBin::Local } else { QueryBin::Removable }));
    if candidate && let Some(Ok(facts)) = &volume
        && facts.matches_refusal(source) && recycle_probe::Access::read(&source.path).writable()
    {
        refusal = Some(RecycleRefusal::RemovableBin);
    }
    if cancel.is_cancelled() && matches!(refusal, Some(RecycleRefusal::Unspecified | RecycleRefusal::RemovableBin)) {
        refusal = Some(RecycleRefusal::Cancelled);
    }
    callbacks.record(source, attempted, status.is_ok(), cancel.is_cancelled(), volume.as_ref());
    let mut observation = shell_observation::resolve_observation(status, receipt, |path| {
        let file = locate(path)?;
        if file.id != source.id {
            return Err(io::Error::other("Recycled item identity changed"));
        }
        Ok(file)
    });
    observation.recycle_refusal = refusal;
    Ok(observation)
}

#[implement(ITransferAdviseSink)]
struct RecycleProgress {
    cancel: Cancel,
    callbacks: recycle_diagnostics::Callbacks,
}

impl ITransferAdviseSink_Impl for RecycleProgress_Impl {
    fn UpdateProgress(&self, _: u64, _: u64, _: i32, _: i32, _: i32, _: i32) -> windows::core::Result<()> {
        self.UpdateTransferState(0)
    }

    fn UpdateTransferState(&self, _: u32) -> windows::core::Result<()> {
        if self.cancel.is_cancelled() { Err(aborted()) } else { Ok(()) }
    }

    fn ConfirmOverwrite(&self, _: Ref<'_, IShellItem>, _: Ref<'_, IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Err(aborted())
    }

    fn ConfirmEncryptionLoss(&self, _: Ref<'_, IShellItem>) -> windows::core::Result<()> {
        Err(aborted())
    }

    fn FileFailure(&self, _: Ref<'_, IShellItem>, _: &PCWSTR, error: HRESULT,
        _: windows::core::PWSTR, _: u32) -> windows::core::Result<()> {
        self.callbacks.failure("FileFailure", error);
        error.ok().and_then(|()| Err(aborted()))
    }

    fn SubStreamFailure(&self, _: Ref<'_, IShellItem>, _: &PCWSTR, error: HRESULT) -> windows::core::Result<()> {
        self.callbacks.failure("SubStreamFailure", error);
        error.ok().and_then(|()| Err(aborted()))
    }

    fn PropertyFailure(&self, _: Ref<'_, IShellItem>, _: *const windows::Win32::Foundation::PROPERTYKEY,
        error: HRESULT) -> windows::core::Result<()> {
        self.callbacks.failure("PropertyFailure", error);
        error.ok().and_then(|()| Err(aborted()))
    }
}

/// Called after explicit confirmation for a captured network item.
pub fn delete_network(source: &LocatedFile, cancel: &Cancel) -> io::Result<()> {
    if !crate::shell_commands::features::home::is_network_path(&source.path) {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "The captured item is no longer on a network share"));
    }
    delete_permanently(source, cancel)
}

/// Delete a captured item after confirmation to bypass recycling.
pub fn delete_permanently(source: &LocatedFile, cancel: &Cancel) -> io::Result<()> {
    if source.path.parent().is_none() || source.path.file_name().is_none() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Cannot delete a volume root"));
    }
    let path = shell_file_path(&source.path)?;
    if locate(Path::new(&path))?.id != source.id {
        return Err(io::Error::other("Shell source identity changed"));
    }
    let wide: Vec<_> = path.encode_utf16().chain(Some(0)).collect();
    let result = Arc::new(Mutex::new(None));
    let sink: IFileOperationProgressSink = Sink {
        source: source.clone(),
        cancel: cancel.clone(),
        recycle: false,
        progress_only: false,
        receipt: Default::default(),
        refusal: Default::default(),
        delete_result: Some(result.clone()),
    }.into();
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().map_err(io::Error::other)?;
    }
    let _apartment = Apartment;
    let outcome = unsafe {
        (|| -> windows::core::Result<()> {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
            op.SetOperationFlags(FILEOPERATION_FLAGS(
                FOF_SILENT.0 | FOF_NOERRORUI.0 | FOFX_EARLYFAILURE.0 | FOF_NOCONFIRMATION.0,
            ))?;
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)?;
            op.DeleteItem(&item, &sink)?;
            op.PerformOperations()?;
            if let Some(hr) = *result.lock().unwrap() {
                hr.ok()?;
            } else {
                return Err(aborted());
            }
            if op.GetAnyOperationsAborted()?.as_bool() {
                return Err(aborted());
            }
            Ok(())
        })()
    };
    outcome.map_err(|error| {
        if cancel.is_cancelled() {
            io::Error::from(io::ErrorKind::Interrupted)
        } else {
            io::Error::other(error)
        }
    })
}
fn shell_file_path(path: &Path) -> io::Result<String> {
    let text = path
        .to_str()
        .ok_or_else(|| io::Error::other("Shell path requires Unicode"))?
        .replace('/', "\\");
    let normalized = if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
    };
    if normalized.encode_utf16().count() >= 260 {
        return Err(io::Error::other(
            "Shell operation path exceeds supported parsing budget; source retained",
        ));
    }
    Ok(normalized)
}
#[cfg(test)]
mod shell_path_separator_tests {
    use super::*;
    #[test]
    fn dos_and_unc_separators_preserve_shell_namespace_and_budget() {
        for input in ["C:/owned/folder", "C:\\owned/folder", "\\\\?\\C:\\owned\\folder"] {
            assert_eq!(shell_file_path(Path::new(input)).unwrap(), "C:\\owned\\folder");
        }
        assert_eq!(shell_file_path(Path::new("\\\\?\\UNC\\server\\share/folder")).unwrap(), "\\\\server\\share\\folder");
        assert!(shell_file_path(Path::new(&format!("C:/{}", "a".repeat(260)))).is_err());
    }
}
pub fn restore_recycled(source:&Recycled,destination:&Path,cancel:&Cancel)->io::Result<LocatedFile> {
    Ok(restore_recycled_observed(source,destination,cancel)?.into_result()?.file)
}
pub fn restore_recycled_observed(
    source: &Recycled,
    destination: &Path,
    cancel: &Cancel,
) -> io::Result<ShellObservation> {
    if destination.try_exists()? {
        return Err(io::Error::other("restore path is occupied"));
    }
    shell_operation_observed(&source.file, &source.parsing, Some(destination), cancel)
}

#[cfg(test)]
#[path = "shell_progress_tests.rs"]
mod shell_progress_tests;

#[cfg(test)]
#[path = "shell_recovery_collision_tests.rs"]
mod recovery_collision_tests;
