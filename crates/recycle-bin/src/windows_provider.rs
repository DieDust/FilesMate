//! Public Shell namespace API only. No $I/$R filename or on-disk format assumptions.
use crate::selection_index::{SelectionIndex, resolve_selection};
use crate::*;
use fm_contracts::{Cancel, FileId, LocatedFile, OperationResult};
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, PROPERTYKEY},
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_RENAME_INFO, FileRenameInfo,
            GetFileInformationByHandle, SetFileInformationByHandle,
        },
        System::Com::*,
        System::SystemServices::SFGAO_FOLDER,
        UI::Shell::{Common::ITEMIDLIST, *},
    },
    core::{HRESULT, Interface, PCWSTR, PWSTR, Ref, implement},
};

const FROM: PROPERTYKEY = PROPERTYKEY {
    fmtid: FMTID_Displaced,
    pid: PID_DISPLACED_FROM,
};
const DATE: PROPERTYKEY = PROPERTYKEY {
    fmtid: FMTID_Displaced,
    pid: PID_DISPLACED_DATE,
};
const SIZE: PROPERTYKEY = PROPERTYKEY {
    fmtid: FMTID_Storage,
    pid: 12,
};
const ABORT: HRESULT = HRESULT(0x80004004u32 as i32);
static STAGING: AtomicU64 = AtomicU64::new(1);

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}
pub struct WindowsProvider {
    // Field order matters: every cached COM item drops before CoUninitialize.
    prepared: Option<SelectionIndex<PreparedCandidate>>,
    _apartment: Apartment,
}
#[derive(Clone)]
struct PreparedCandidate {
    item: IShellItem2,
    source: LocatedFile,
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct RestoreBatchInspection {
    pub lookup: RestoreLookupStats,
    pub ready_after_revalidation: usize,
    pub failed_after_revalidation: usize,
}
impl WindowsProvider {
    /// Called by the worker factory, never by the UI thread.
    pub fn new() -> Result<Self, Failure> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok() }
            .map_err(native)?;
        Ok(Self {
            prepared: None,
            _apartment: Apartment,
        })
    }
    /// Confirm an exact object and original location via the same namespace
    /// that Explorer and the Recycle Bin page use.
    pub fn recognizes(&self, file: &LocatedFile, original: &Path, deleted: u64, cancel: &Cancel) -> Result<bool, Failure> {
        let walker = Walker::new()?;
        while let Some(item) = walker.next()? {
            if cancel.is_cancelled() {
                return Err(Failure::new(ErrorKind::Cancelled, "Recycle Bin query cancelled"));
            }
            let Ok(path) = shell_name(&item, SIGDN_FILESYSPATH) else { continue; };
            let path = PathBuf::from(OsString::from_wide(&path));
            if !same_shell_path(&path, &file.path) {
                continue;
            }
            let (details, _) = read_entry(&item);
            return Ok(details.identity.as_ref().is_some_and(|id| id.file_id == file.id
                && same_shell_path(&id.original_path, original)
                && id.deleted_filetime.abs_diff(deleted) < 10_000_000));
        }
        Ok(false)
    }
    /// Read-only probe of the exact batch lookup/revalidation path. No MoveItem,
    /// staging directories or mutation leases; consumes its own prepared cache.
    pub fn inspect_restore_batch(
        &mut self,
        selected: &[RecycleIdentity],
        cancel: &Cancel,
    ) -> Result<RestoreBatchInspection, Failure> {
        self.prepare_restore(selected, cancel, &mut || {})?;
        let mut prepared = self
            .prepared
            .take()
            .ok_or_else(|| Failure::new(ErrorKind::Provider, "No prepared batch"))?;
        let mut inspection = RestoreBatchInspection {
            lookup: prepared.stats.clone(),
            ready_after_revalidation: 0,
            failed_after_revalidation: 0,
        };
        for id in selected {
            let ready = !cancel.is_cancelled()
                && prepared
                    .take(id)
                    .and_then(|candidate| fresh_candidate(id, candidate))
                    .is_ok();
            if ready {
                inspection.ready_after_revalidation += 1;
            } else {
                inspection.failed_after_revalidation += 1;
            }
        }
        Ok(inspection)
    }
}
fn same_shell_path(a: &Path, b: &Path) -> bool {
    fn dos(path: &Path) -> Option<&str> {
        let path = path.to_str()?;
        Some(path.strip_prefix(r"\\?\").unwrap_or(path))
    }
    dos(a).zip(dos(b)).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
}
fn fresh_candidate(
    selected: &RecycleIdentity,
    candidate: PreparedCandidate,
) -> Result<PreparedCandidate, Failure> {
    unsafe { candidate.item.Update(None) }.map_err(native)?;
    let (entry, source) = read_entry(&candidate.item);
    if entry.identity.as_ref() != Some(selected) {
        return Err(entry.errors.into_iter().next().unwrap_or_else(|| {
            Failure::new(
                ErrorKind::StaleIdentity,
                "Prepared recycle identity changed before restore",
            )
        }));
    }
    let source =
        source.ok_or_else(|| Failure::new(ErrorKind::Metadata, "No fresh filesystem identity"))?;
    if source != candidate.source {
        return Err(Failure::new(
            ErrorKind::StaleIdentity,
            "Prepared recycle location changed before restore",
        ));
    }
    Ok(PreparedCandidate {
        item: candidate.item,
        source,
    })
}
fn native(error: windows::core::Error) -> Failure {
    let hr = error.code().0;
    let kind = match hr as u32 {
        0x80070005 => ErrorKind::Permission,
        0x80004004 | 0x800704c7 | 0x80270000 | 0x80270001 => ErrorKind::Cancelled,
        _ => ErrorKind::Provider,
    };
    Failure {
        kind,
        message: format!("Windows Shell 0x{:08X}: {error}", hr as u32),
        hresult: Some(hr),
    }
}
fn io_error(error: std::io::Error) -> Failure {
    let kind = match error.kind() {
        std::io::ErrorKind::PermissionDenied => ErrorKind::Permission,
        std::io::ErrorKind::AlreadyExists => ErrorKind::Conflict,
        std::io::ErrorKind::NotFound => ErrorKind::StaleIdentity,
        _ => ErrorKind::Provider,
    };
    Failure::new(kind, error.to_string())
}
fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}
fn text(pointer: PWSTR) -> Vec<u16> {
    let value = unsafe { pointer.as_wide().to_vec() };
    unsafe {
        CoTaskMemFree(Some(pointer.0 as *const _));
    }
    value
}
fn shell_name(item: &IShellItem, kind: SIGDN) -> Result<Vec<u16>, Failure> {
    unsafe { item.GetDisplayName(kind) }
        .map(text)
        .map_err(native)
}
fn locate_file(file: &File, path: PathBuf) -> Result<LocatedFile, Failure> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(native)?;
    Ok(LocatedFile {
        path,
        id: FileId {
            volume: info.dwVolumeSerialNumber as u64,
            object: ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
        },
    })
}
fn inspect_path(path: &Path) -> Result<LocatedFile, Failure> {
    let file = OpenOptions::new()
        .access_mode(0x80)
        .share_mode(7)
        .custom_flags(0x02000000 | 0x00200000)
        .open(path)
        .map_err(io_error)?;
    locate_file(&file, path.to_owned())
}
struct Pidl(*mut ITEMIDLIST);
impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe {
            ILFree(Some(self.0));
        }
    }
}
struct Walker {
    folder: IShellFolder,
    pidl: Pidl,
    enumerator: Option<IEnumIDList>,
}
impl Walker {
    fn new() -> Result<Self, Failure> {
        let pidl = Pidl(
            unsafe { SHGetKnownFolderIDList(&FOLDERID_RecycleBinFolder, 0, None) }
                .map_err(native)?,
        );
        let desktop = unsafe { SHGetDesktopFolder() }.map_err(native)?;
        let folder: IShellFolder = unsafe { desktop.BindToObject(pidl.0, None) }.map_err(native)?;
        let mut enumerator = None;
        let result = unsafe {
            folder.EnumObjects(
                HWND::default(),
                (SHCONTF_FOLDERS.0
                    | SHCONTF_NONFOLDERS.0
                    | SHCONTF_INCLUDEHIDDEN.0
                    | SHCONTF_INCLUDESUPERHIDDEN.0) as u32,
                &mut enumerator,
            )
        };
        result.ok().map_err(native)?;
        // S_FALSE + null and S_OK + empty enumerator are both valid empty bins.
        Ok(Self {
            folder,
            pidl,
            enumerator,
        })
    }
    fn next(&self) -> Result<Option<IShellItem2>, Failure> {
        let Some(enumerator) = &self.enumerator else {
            return Ok(None);
        };
        let mut child = [std::ptr::null_mut()];
        let mut fetched = 0;
        let hr = unsafe { enumerator.Next(&mut child, Some(&mut fetched)) };
        let child = Pidl(child[0]);
        hr.ok().map_err(native)?;
        if fetched == 0 {
            return Ok(None);
        }
        if child.0.is_null() {
            return Err(Failure::new(
                ErrorKind::Provider,
                "Shell returned a null child PIDL",
            ));
        }
        unsafe { SHCreateItemWithParent(Some(self.pidl.0), &self.folder, child.0) }
            .map(Some)
            .map_err(native)
    }
}
fn property<T>(value: Result<T, Failure>, errors: &mut Vec<Failure>, label: &str) -> Option<T> {
    match value {
        Ok(value) => Some(value),
        Err(mut error) => {
            error.message = format!("{label}: {}", error.message);
            errors.push(error);
            None
        }
    }
}
fn original_path(directory: Vec<u16>, name: Vec<u16>) -> Result<PathBuf, Failure> {
    if name.is_empty()
        || name.iter().any(|c| matches!(*c, 0 | 47 | 92 | 58))
        || name == [46]
        || name == [46, 46]
    {
        return Err(Failure::new(
            ErrorKind::Metadata,
            "Shell did not provide an exact original filename",
        ));
    }
    let directory = PathBuf::from(OsString::from_wide(&directory));
    if !directory.is_absolute() {
        return Err(Failure::new(
            ErrorKind::Metadata,
            "Original location is not absolute",
        ));
    }
    Ok(directory.join(OsString::from_wide(&name)))
}
// System.FileName is independent of the Explorer "hide extensions" setting.
// A provider can also return its internal storage name. Only accept an
// expanded name when the entire editing name matches its stem.
fn original_name(item: &IShellItem2) -> Result<Vec<u16>, Failure> {
    const FILE_NAME: PROPERTYKEY = PROPERTYKEY {
        fmtid: windows::core::GUID::from_u128(0x41cf5ae0_f75a_4806_bd87_59c7d9248eb9),
        pid: 100,
    };
    let editing = shell_name(item, SIGDN_PARENTRELATIVEEDITING)?;
    let matches = |full: &Vec<u16>| {
        !editing.is_empty()
            && full.starts_with(&editing)
            && full.get(editing.len()) == Some(&(b'.' as u16))
            && full.len() > editing.len() + 1
            && !full[editing.len() + 1..].iter().any(|u| matches!(*u, 0 | 46 | 47 | 58 | 92))
    };
    if let Some(full) = unsafe { item.GetString(&FILE_NAME) }.ok().map(text).filter(matches) {
        return Ok(full);
    }
    Ok(shell_name(item, SIGDN_PARENTRELATIVEPARSING)
        .ok().filter(matches).unwrap_or(editing))
}
fn read_entry(item: &IShellItem2) -> (RecycleEntry, Option<LocatedFile>) {
    let mut errors = Vec::new();
    let name_units = property(
        original_name(item),
        &mut errors,
        "Original filename",
    );
    let name = name_units
        .as_ref()
        .map(|n| String::from_utf16_lossy(n))
        .unwrap_or_else(|| "Unavailable Recycle Bin item".into());
    let from = property(
        unsafe { item.GetString(&FROM) }.map(text).map_err(native),
        &mut errors,
        "Original location",
    );
    let original = match (from, name_units) {
        (Some(from), Some(name)) => {
            property(original_path(from, name), &mut errors, "Original path")
        }
        _ => None,
    };
    let deleted = property(
        unsafe { item.GetFileTime(&DATE) }
            .map(|t| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64)
            .map_err(native),
        &mut errors,
        "Deletion time",
    );
    let size = property(
        unsafe { item.GetUInt64(&SIZE) }.map_err(native),
        &mut errors,
        "Size",
    );
    let directory = property(
        unsafe { item.GetAttributes(SFGAO_FOLDER) }
            .map(|a| a.0 & SFGAO_FOLDER.0 != 0)
            .map_err(native),
        &mut errors,
        "Item type",
    );
    let parsing = property(
        shell_name(item, SIGDN_DESKTOPABSOLUTEPARSING),
        &mut errors,
        "Shell identity",
    );
    let file = property(
        shell_name(item, SIGDN_FILESYSPATH)
            .and_then(|p| inspect_path(&PathBuf::from(OsString::from_wide(&p)))),
        &mut errors,
        "Filesystem identity",
    );
    let identity = match (&parsing, &file, &original, deleted) {
        (Some(parsing), Some(file), Some(path), Some(deleted)) if deleted != 0 => {
            Some(RecycleIdentity {
                parsing_name: parsing.clone(),
                file_id: file.id,
                deleted_filetime: deleted,
                original_path: path.clone(),
            })
        }
        _ => None,
    };
    if identity.is_none() && errors.is_empty() {
        errors.push(Failure::new(
            ErrorKind::Metadata,
            "Restore identity is incomplete",
        ));
    }
    (
        RecycleEntry {
            identity,
            name,
            original_path: original,
            deleted_filetime: deleted,
            size,
            directory,
            errors,
        },
        file,
    )
}
fn failed(
    id: &RecycleIdentity,
    error: Failure,
    published: Option<PathBuf>,
    retained: bool,
) -> RestoreItemReport {
    let result = if published.is_none() && error.kind == ErrorKind::Cancelled && retained {
        OperationResult::Cancelled
    } else {
        OperationResult::Failed {
            message: error.message.clone(),
            published,
            source_retained: retained,
        }
    };
    RestoreItemReport {
        identity: id.clone(),
        result,
        error: Some(error),
    }
}
fn unknown(id: &RecycleIdentity, message: impl Into<String>) -> RestoreItemReport {
    let error = Failure::new(ErrorKind::OutcomeUnknown, message);
    RestoreItemReport {
        identity: id.clone(),
        result: OperationResult::OutcomeUnknown {
            message: error.message.clone(),
        },
        error: Some(error),
    }
}
fn unverified_failure(id: &RecycleIdentity, error: Failure) -> RestoreItemReport {
    RestoreItemReport {
        identity: id.clone(),
        result: if error.kind == ErrorKind::Cancelled {
            OperationResult::Cancelled
        } else {
            OperationResult::OutcomeUnknown {
                message: format!(
                    "No restore attempted; source retention could not be verified: {}",
                    error.message
                ),
            }
        },
        error: Some(error),
    }
}
fn failed_before_move(
    id: &RecycleIdentity,
    source: &LocatedFile,
    error: Failure,
) -> RestoreItemReport {
    if inspect_path(&source.path).is_ok_and(|file| file.id == id.file_id) {
        failed(id, error, None, true)
    } else {
        unverified_failure(id, error)
    }
}

impl Provider for WindowsProvider {
    fn prepare_restore(
        &mut self,
        selected: &[RecycleIdentity],
        cancel: &Cancel,
        progress: &mut dyn FnMut(),
    ) -> Result<(), Failure> {
        self.prepared = None;
        if cancel.is_cancelled() {
            return Err(Failure::new(
                ErrorKind::Cancelled,
                "Identity lookup cancelled",
            ));
        }
        let walker = Walker::new()?;
        let mut next = || {
            walker
                .next()?
                .map(|item| {
                    shell_name(&item, SIGDN_DESKTOPABSOLUTEPARSING).map(|name| (name, item))
                })
                .transpose()
        };
        let mut metadata = |item: IShellItem2| {
            let (entry, source) = read_entry(&item);
            match (entry.identity, source) {
                (Some(identity), Some(source)) => {
                    Ok((identity, PreparedCandidate { item, source }))
                }
                _ => Err(entry.errors.into_iter().next().unwrap_or_else(|| {
                    Failure::new(
                        ErrorKind::Metadata,
                        "Recycle candidate has incomplete identity",
                    )
                })),
            }
        };
        self.prepared = Some(resolve_selection(
            selected,
            cancel,
            MAX_ENTRIES,
            &mut next,
            &mut metadata,
            progress,
        )?);
        Ok(())
    }
    fn enumerate(
        &mut self,
        cancel: &Cancel,
        entry: &mut dyn FnMut(RecycleEntry) -> bool,
    ) -> Result<(), Failure> {
        let walker = Walker::new()?;
        while !cancel.is_cancelled() {
            let Some(item) = walker.next()? else {
                return Ok(());
            };
            if cancel.is_cancelled() || !entry(read_entry(&item).0) {
                break;
            }
        }
        if cancel.is_cancelled() {
            Err(Failure::new(ErrorKind::Cancelled, "Enumeration cancelled"))
        } else {
            Ok(())
        }
    }
    fn restore(
        &mut self,
        selected: &RecycleIdentity,
        cancel: &Cancel,
        progress: &mut dyn FnMut(),
    ) -> RestoreItemReport {
        if let Err(error) = selected.validate() {
            return unverified_failure(selected, error);
        }
        if self.prepared.is_none() {
            return unverified_failure(
                selected,
                Failure::new(
                    ErrorKind::InvalidRequest,
                    "Restore batch must be prepared before consuming candidates",
                ),
            );
        }
        if cancel.is_cancelled() {
            return unverified_failure(
                selected,
                Failure::new(
                    ErrorKind::Cancelled,
                    "Restore cancelled before revalidation",
                ),
            );
        }
        let candidate = match self
            .prepared
            .as_mut()
            .unwrap()
            .take(selected)
            .and_then(|candidate| fresh_candidate(selected, candidate))
        {
            Ok(value) => value,
            Err(error) => return unverified_failure(selected, error),
        };
        restore_selected(selected, candidate.item, candidate.source, cancel, progress)
    }
    fn empty_confirmed(&mut self, scope: EmptyScope, cancel: &Cancel) -> Result<(), Failure> {
        match scope {EmptyScope::CurrentUserAllDrives=>{}}
        // The service has consumed the UI's current, explicit confirmation token.
        // Suppress extra Shell windows; the host owns confirmation and feedback.
        confirmed_empty(cancel,||unsafe {
            SHEmptyRecycleBinW(None,PCWSTR::null(),SHERB_NOCONFIRMATION|SHERB_NOPROGRESSUI|SHERB_NOSOUND)
        }.map_err(native))
    }
    fn empty_confirmed_with_progress(
        &mut self,
        scope: EmptyScope,
        cancel: &Cancel,
        progress: &(dyn Fn(EmptyProgress) + Send + Sync),
    ) -> Result<(), Failure> {
        match scope { EmptyScope::CurrentUserAllDrives => {} }
        confirmed_empty_with_monitor(
            cancel,
            std::time::Duration::from_millis(120),
            query_recycle_bin_totals,
            progress,
            || {
                unsafe {
                    SHEmptyRecycleBinW(
                        None,
                        PCWSTR::null(),
                        SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
                    )
                }
                .map_err(native)
            },
        )
    }
}

fn query_recycle_bin_totals() -> Option<(u64, u64)> {
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        i64Size: 0,
        i64NumItems: 0,
    };
    unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) }.ok()?;
    Some((
        u64::try_from(info.i64NumItems.max(0)).unwrap_or(0),
        u64::try_from(info.i64Size.max(0)).unwrap_or(0),
    ))
}

// The injectable call is exercised only with mocks in tests, never the real bin.
fn confirmed_empty(cancel:&Cancel,run:impl FnOnce()->Result<(),Failure>)->Result<(),Failure> {
    if cancel.is_cancelled() {
        return Err(Failure::new(ErrorKind::Cancelled, "Cancelled before emptying"));
    }
    run().map_err(|mut failure| {
        // Shell may have removed part of the bin before returning an error.
        failure.kind = ErrorKind::OutcomeUnknown;
        failure
    })
}

fn confirmed_empty_with_monitor(
    cancel: &Cancel,
    poll_interval: std::time::Duration,
    query: impl Fn() -> Option<(u64, u64)> + Sync,
    progress: &(dyn Fn(EmptyProgress) + Send + Sync),
    run: impl FnOnce() -> Result<(), Failure>,
) -> Result<(), Failure> {
    if cancel.is_cancelled() {
        return Err(Failure::new(ErrorKind::Cancelled, "Cancelled before emptying"));
    }
    let initial = query().filter(|&(items, bytes)| items > 0 || bytes > 0);
    if let Some((total_items, total_bytes)) = initial {
        progress(EmptyProgress {
            completed_items: 0,
            total_items,
            completed_bytes: 0,
            total_bytes,
        });
    }
    let done = (Mutex::new(false), std::sync::Condvar::new());
    let done_ref = &done;
    let query_ref = &query;
    let result = std::thread::scope(|scope| {
        let monitor = initial.map(|(total_items, total_bytes)| {
            scope.spawn(move || {
                let (lock, cvar) = done_ref;
                let mut last_items = 0u64;
                let mut last_bytes = 0u64;
                let mut finished = lock.lock().unwrap_or_else(|e| e.into_inner());
                while !*finished {
                    let (guard, _) = cvar
                        .wait_timeout(finished, poll_interval)
                        .unwrap_or_else(|e| e.into_inner());
                    finished = guard;
                    if *finished {
                        break;
                    }
                    drop(finished);
                    if let Some((rem_items, rem_bytes)) = query_ref() {
                        // Never report 100% completion before the system call actually returns.
                        let item_cap = total_items.saturating_sub(1);
                        let byte_cap = total_bytes.saturating_sub(1);
                        let done_items = total_items.saturating_sub(rem_items).min(item_cap);
                        let done_bytes = total_bytes.saturating_sub(rem_bytes).min(byte_cap);
                        let next_items = last_items.max(done_items);
                        let next_bytes = last_bytes.max(done_bytes);
                        if next_items != last_items || next_bytes != last_bytes {
                            last_items = next_items;
                            last_bytes = next_bytes;
                            progress(EmptyProgress {
                                completed_items: next_items,
                                total_items,
                                completed_bytes: next_bytes,
                                total_bytes,
                            });
                        }
                    }
                    finished = lock.lock().unwrap_or_else(|e| e.into_inner());
                }
            })
        });
        let outcome = confirmed_empty(cancel, run);
        {
            let (lock, cvar) = &done;
            *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
            cvar.notify_all();
        }
        if let Some(handle) = monitor {
            let _ = handle.join();
        }
        outcome
    });
    result
}

/// Pin destination ancestry against rename and reject redirected destinations.
fn destination_leases(parent: &Path, source: &LocatedFile) -> Result<Vec<File>, Failure> {
    let mut leases = Vec::new();
    for path in parent.ancestors() {
        if leases.len() >= 64 {
            return Err(Failure::new(
                ErrorKind::Limit,
                "Destination ancestry exceeds 64 levels",
            ));
        }
        let file = OpenOptions::new()
            .read(true)
            .share_mode(3)
            .custom_flags(0x02000000 | 0x00200000)
            .open(path)
            .map_err(io_error)?;
        let metadata = file.metadata().map_err(io_error)?;
        if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 {
            return Err(Failure::new(
                ErrorKind::Unsupported,
                "Restore destination is redirected or not a directory",
            ));
        }
        if leases.is_empty() && locate_file(&file, path.to_owned())?.id.volume != source.id.volume {
            return Err(Failure::new(
                ErrorKind::Unsupported,
                "Original volume changed; cross-volume restore requires a separate reviewed operation",
            ));
        }
        leases.push(file);
    }
    Ok(leases)
}
struct Stage(PathBuf, bool, Option<File>, FileId);
impl Stage {
    fn create(parent: &Path, name: &std::ffi::OsStr) -> Result<Self, Failure> {
        for _ in 0..64 {
            let path = parent.join(format!(
                ".filesmate-restore-{}-{}",
                std::process::id(),
                STAGING.fetch_add(1, Ordering::Relaxed)
            ));
            if wide(&path.join(name)).len() >= 260 {
                return Err(Failure::new(
                    ErrorKind::Unsupported,
                    "Shell staging path exceeds supported parsing budget",
                ));
            }
            match std::fs::create_dir(&path) {
                Ok(()) => {
                    let pinned = (|| {
                        let handle = OpenOptions::new()
                            .read(true)
                            .share_mode(3)
                            .custom_flags(0x02000000 | 0x00200000)
                            .open(&path)
                            .map_err(io_error)?;
                        if handle.metadata().map_err(io_error)?.file_attributes() & 0x400 != 0 {
                            return Err(Failure::new(
                                ErrorKind::StaleIdentity,
                                "Restore staging directory became redirected",
                            ));
                        }
                        let id = locate_file(&handle, path.clone())?.id;
                        Ok((handle, id))
                    })();
                    match pinned {
                        Ok((handle, id)) => return Ok(Self(path, true, Some(handle), id)),
                        Err(mut error) => {
                            error.message.push_str(&format!(
                                "; staging directory retained at {}",
                                path.display()
                            ));
                            return Err(error);
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(io_error(e)),
            }
        }
        Err(Failure::new(
            ErrorKind::Conflict,
            "Could not reserve restore staging directory",
        ))
    }
    fn finish(mut self, mut report: RestoreItemReport) -> RestoreItemReport {
        self.1 = false;
        self.2.take();
        if let Err(error) = std::fs::remove_dir(&self.0) {
            if error.kind() == std::io::ErrorKind::NotFound {
                return report;
            }
            let retained_content = error.kind() == std::io::ErrorKind::DirectoryNotEmpty;
            if retained_content
                && matches!(
                    &report.result,
                    OperationResult::Failed {
                        published: Some(_),
                        ..
                    } | OperationResult::OutcomeUnknown { .. }
                )
            {
                return report;
            }
            let message = format!("Restore staging retained at {}: {error}", self.0.display());
            if matches!(report.result, OperationResult::Complete { .. }) {
                report.error = Some(Failure::new(ErrorKind::Provider, message));
            } else if retained_content {
                return unknown(&report.identity, message);
            } else {
                if let OperationResult::Failed {
                    message: detail, ..
                } = &mut report.result
                {
                    detail.push_str(&format!("; {message}"));
                }
                if let Some(detail) = &mut report.error {
                    detail.message.push_str(&format!("; {message}"));
                }
            }
        }
        report
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        self.2.take();
        // Only our empty owned directory. Never delete staged content or recursively remove.
        if self.1 {
            let _ = std::fs::remove_dir(&self.0);
        }
    }
}

#[derive(Default)]
struct MoveReceipt {
    post: Option<(HRESULT, Option<PathBuf>)>,
}
fn post_completed(receipt: &MoveReceipt, staged: &Path) -> bool {
    receipt.post.as_ref().is_some_and(|(hr, path)| {
        (hr.0 == 0 || hr.0 == 0x00270008) && path.as_deref() == Some(staged)
    })
}
#[implement(IFileOperationProgressSink)]
struct Sink {
    selected: RecycleIdentity,
    source: LocatedFile,
    stage: LocatedFile,
    staged_path: PathBuf,
    cancel: Cancel,
    receipt: Arc<Mutex<MoveReceipt>>,
}
impl Sink_Impl {
    fn check(&self) -> windows::core::Result<()> {
        if self.cancel.is_cancelled() {
            return Err(windows::core::Error::from_hresult(ABORT));
        }
        match inspect_path(&self.source.path) {
            Ok(file) if file.id == self.selected.file_id => Ok(()),
            _ => Err(windows::core::Error::from_hresult(ABORT)),
        }
    }
}
impl IFileOperationProgressSink_Impl for Sink_Impl {
    fn StartOperations(&self) -> windows::core::Result<()> {
        self.check()
    }
    fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        item: Ref<'_, IShellItem>,
        destination: Ref<'_, IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        self.check()?;
        let destination_path = unsafe {
            destination
                .as_ref()
                .ok_or_else(|| windows::core::Error::from_hresult(ABORT))?
                .GetDisplayName(SIGDN_FILESYSPATH)
        }
        .map(text)?;
        if !inspect_path(&PathBuf::from(OsString::from_wide(&destination_path)))
            .is_ok_and(|file| file.id == self.stage.id)
            || !matches!(std::fs::symlink_metadata(&self.staged_path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        {
            return Err(windows::core::Error::from_hresult(ABORT));
        }
        let current: IShellItem2 = item
            .as_ref()
            .ok_or_else(|| windows::core::Error::from_hresult(ABORT))?
            .cast()?;
        unsafe {
            current.Update(None)?;
        }
        if read_entry(&current).0.identity.as_ref() != Some(&self.selected) {
            return Err(windows::core::Error::from_hresult(ABORT));
        }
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
        let path = new
            .as_ref()
            .and_then(|item| shell_name(item, SIGDN_FILESYSPATH).ok())
            .map(|p| OsString::from_wide(&p).into());
        self.receipt.lock().unwrap().post = Some((hr, path));
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
        if self.cancel.is_cancelled() {
            Err(windows::core::Error::from_hresult(ABORT))
        } else {
            Ok(())
        }
    }
    fn PreDeleteItem(&self, _: u32, _: Ref<'_, IShellItem>) -> windows::core::Result<()> {
        Err(windows::core::Error::from_hresult(ABORT))
    }
    fn PostDeleteItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: HRESULT,
        _: Ref<'_, IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreRenameItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Err(windows::core::Error::from_hresult(ABORT))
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
        Err(windows::core::Error::from_hresult(ABORT))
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
        Err(windows::core::Error::from_hresult(ABORT))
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

fn restore_selected(
    selected: &RecycleIdentity,
    item: IShellItem2,
    source: LocatedFile,
    cancel: &Cancel,
    progress: &mut dyn FnMut(),
) -> RestoreItemReport {
    let target = &selected.original_path;
    // Participate in the same local/remote read pause as the existing coordinator.
    // This runs only on the owned worker; no UI waits and no separate ops owner.
    let _read_pause =
        match fm_contracts::file_reads().pause(&[source.path.clone(), target.clone()], cancel) {
            Ok(pause) => pause,
            Err(message) => {
                return failed_before_move(
                    selected,
                    &source,
                    Failure::new(
                        if cancel.is_cancelled() {
                            ErrorKind::Cancelled
                        } else {
                            ErrorKind::Busy
                        },
                        message,
                    ),
                );
            }
        };
    let prepare = (|| {
        if cancel.is_cancelled() {
            return Err(Failure::new(ErrorKind::Cancelled, "Restore cancelled"));
        }
        if std::fs::symlink_metadata(target).is_ok() {
            return Err(Failure::new(
                ErrorKind::Conflict,
                "Original path is occupied; choose another operation explicitly",
            ));
        }
        // Do not treat permission/I/O errors as absence (including dangling symlinks).
        match std::fs::symlink_metadata(target) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(io_error(e)),
            Ok(_) => {
                return Err(Failure::new(
                    ErrorKind::Conflict,
                    "Original path is occupied",
                ));
            }
        }
        let parent = target
            .parent()
            .ok_or_else(|| Failure::new(ErrorKind::Metadata, "No original parent"))?;
        if wide(target).len() >= 260 {
            return Err(Failure::new(
                ErrorKind::Unsupported,
                "Shell restore path exceeds supported parsing budget",
            ));
        }
        let leases = destination_leases(parent, &source)?;
        let stage = Stage::create(parent, target.file_name().unwrap())?;
        let staged = stage.0.join(target.file_name().unwrap());
        Ok((leases, stage, staged))
    })();
    let (_leases, stage, staged) = match prepare {
        Ok(p) => p,
        Err(e) => return failed_before_move(selected, &source, e),
    };
    let report = restore_staged(selected, item, source, cancel, progress, &stage, &staged);
    stage.finish(report)
}
fn restore_staged(
    selected: &RecycleIdentity,
    item: IShellItem2,
    source: LocatedFile,
    cancel: &Cancel,
    progress: &mut dyn FnMut(),
    stage: &Stage,
    staged: &Path,
) -> RestoreItemReport {
    let target = &selected.original_path;
    let receipt = Arc::new(Mutex::new(MoveReceipt::default()));
    let sink: IFileOperationProgressSink = Sink {
        selected: selected.clone(),
        source: source.clone(),
        stage: LocatedFile {
            id: stage.3,
            path: stage.0.clone(),
        },
        staged_path: staged.to_owned(),
        cancel: cancel.clone(),
        receipt: receipt.clone(),
    }
    .into();
    progress();
    let operation = unsafe {
        (|| -> windows::core::Result<bool> {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
            op.SetOperationFlags(FILEOPERATION_FLAGS(
                FOF_SILENT.0 | FOF_NOERRORUI.0 | FOFX_EARLYFAILURE.0 | FOF_NO_CONNECTED_ELEMENTS.0,
            ))?;
            let dir = wide(&stage.0);
            let name: Vec<u16> = target
                .file_name()
                .unwrap()
                .encode_wide()
                .chain(Some(0))
                .collect();
            let folder: IShellItem = SHCreateItemFromParsingName(PCWSTR(dir.as_ptr()), None)?;
            op.MoveItem(&item, &folder, PCWSTR(name.as_ptr()), &sink)?;
            // If PerformOperations itself fails we still inspect the per-item receipt below.
            let performed = op.PerformOperations();
            let aborted = op.GetAnyOperationsAborted()?;
            performed?;
            Ok(aborted.as_bool())
        })()
    };
    let received = receipt.lock().unwrap();
    // Pin the exact staged object until publication, denying foreign writes/deletes.
    let staged_lease = OpenOptions::new()
        .access_mode(0x10000 | 0x80)
        .share_mode(1)
        .custom_flags(0x02000000 | 0x00200000)
        .open(staged);
    let staged_identity = staged_lease
        .as_ref()
        .ok()
        .and_then(|handle| locate_file(handle, staged.to_owned()).ok());
    if staged_identity
        .as_ref()
        .is_some_and(|f| f.id == selected.file_id)
    {
        let post_complete = post_completed(&received, staged);
        if !post_complete
            || operation.as_ref().is_err()
            || operation == Ok(true)
            || cancel.is_cancelled()
        {
            let error = operation.err().map(native).unwrap_or_else(|| {
                Failure::new(
                    ErrorKind::OutcomeUnknown,
                    "Item retained in restore staging; inspect reported location before retrying",
                )
            });
            return failed(selected, error, Some(staged.to_owned()), false);
        }
        drop(received);
        // Publish the same verified handle; reopening by path would permit a
        // foreign replacement between verification and rename.
        let staged_lease = staged_lease.unwrap();
        if let Err(mut error) = rename_without_replace(&staged_lease, target) {
            if matches!(
                error.hresult.map(|h| h as u32),
                Some(0x80070050 | 0x800700b7)
            ) {
                error.kind = ErrorKind::Conflict;
            }
            return failed(selected, error, Some(staged.to_owned()), false);
        }
        match locate_file(&staged_lease, target.clone()) {
            Ok(file) if file.id == selected.file_id => RestoreItemReport {
                identity: selected.clone(),
                result: OperationResult::Complete {
                    destination: target.clone(),
                    source_removed: true,
                },
                error: None,
            },
            _ => unknown(
                selected,
                "Restore publication completed but destination identity could not be verified",
            ),
        }
    } else {
        // Without a visible staged move, only claim retained when the selected
        // backing identity is still verifiably at its original recycle location.
        let retained = inspect_path(&source.path).is_ok_and(|f| f.id == selected.file_id);
        if !retained {
            return unknown(
                selected,
                format!(
                    "Shell restore outcome could not be verified; staging directory: {}",
                    stage.0.display()
                ),
            );
        }
        let error = received
            .post
            .as_ref()
            .filter(|(hr, _)| hr.is_err())
            .map(|(hr, _)| native(windows::core::Error::from_hresult(*hr)))
            .or_else(|| operation.err().map(native))
            .unwrap_or_else(|| {
                Failure::new(
                    if cancel.is_cancelled() {
                        ErrorKind::Cancelled
                    } else {
                        ErrorKind::Provider
                    },
                    "Shell did not complete the selected restore",
                )
            });
        failed(selected, error, None, true)
    }
}
fn rename_without_replace(handle: &File, target: &Path) -> Result<(), Failure> {
    let name: Vec<u16> = target.as_os_str().encode_wide().collect();
    let offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let bytes = offset + (name.len() + 1) * 2;
    let mut buffer = vec![0u64; bytes.div_ceil(8)];
    let info = buffer.as_mut_ptr() as *mut FILE_RENAME_INFO;
    unsafe {
        (*info).Anonymous.ReplaceIfExists = false;
        (*info).RootDirectory = HANDLE::default();
        (*info).FileNameLength = (name.len() * 2) as u32;
        std::ptr::copy_nonoverlapping(name.as_ptr(), (*info).FileName.as_mut_ptr(), name.len());
        SetFileInformationByHandle(
            HANDLE(handle.as_raw_handle()),
            FileRenameInfo,
            info as *const _,
            bytes as u32,
        )
        .map_err(native)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_cancelled_candidate_reports_cancelled_without_native_lookup_or_move() {
        let selected = RecycleIdentity {
            parsing_name: vec![65],
            file_id: FileId {
                volume: 1,
                object: 2,
            },
            deleted_filetime: 1,
            original_path: PathBuf::from("E:\\mock-only\\file.txt"),
        };
        let error = Failure {
            kind: ErrorKind::Cancelled,
            message: "Mock native cancellation".into(),
            hresult: Some(0x800704c7u32 as i32),
        };
        let index = resolve_selection(
            std::slice::from_ref(&selected),
            &Cancel::default(),
            1,
            &mut || -> Result<Option<(Vec<u16>, ())>, Failure> { Err(error.clone()) },
            &mut |_| -> Result<(RecycleIdentity, PreparedCandidate), Failure> {
                panic!("No metadata access allowed")
            },
            &mut || {},
        )
        .unwrap();
        let mut provider = WindowsProvider::new().unwrap();
        provider.prepared = Some(index);
        let report = provider.restore(&selected, &Cancel::default(), &mut || {});
        assert!(matches!(report.result, OperationResult::Cancelled));
        assert_eq!(report.error, Some(error));
        assert_eq!(provider.prepared.as_ref().unwrap().stats.visited, 0);
    }
    #[test]
    fn unprepared_restore_does_not_fallback_to_a_namespace_scan() {
        let selected = RecycleIdentity {
            parsing_name: vec![65],
            file_id: FileId {
                volume: 1,
                object: 2,
            },
            deleted_filetime: 1,
            original_path: PathBuf::from("E:\\mock-only\\file.txt"),
        };
        let mut provider = WindowsProvider::new().unwrap();
        let report = provider.restore(&selected, &Cancel::default(), &mut || {});
        assert_eq!(report.error.unwrap().kind, ErrorKind::InvalidRequest);
        assert!(matches!(
            report.result,
            OperationResult::OutcomeUnknown { .. }
        ));
        assert!(provider.prepared.is_none());
    }
    #[test]
    fn missing_identity_does_not_claim_source_retained() {
        let id = RecycleIdentity {
            parsing_name: vec![65],
            file_id: FileId {
                volume: 1,
                object: 2,
            },
            deleted_filetime: 1,
            original_path: PathBuf::from("E:\\mock-only\\file.txt"),
        };
        for kind in [ErrorKind::StaleIdentity, ErrorKind::Permission] {
            let report = unverified_failure(&id, Failure::new(kind, "Source proof unavailable"));
            assert!(matches!(
                report.result,
                OperationResult::OutcomeUnknown { .. }
            ));
            assert_eq!(report.error.unwrap().kind, kind);
        }
    }
    #[test]
    fn native_empty_guard_invokes_only_the_mock_closure() {
        let mut called=0;
        confirmed_empty(&Cancel::default(),||{called+=1;Ok(())}).unwrap();
        assert_eq!(called,1);
    }
    #[test]
    fn native_empty_cancelled_guard_never_calls_the_shell() {
        let cancel=Cancel::default();cancel.cancel();
        let error=confirmed_empty(&cancel,||panic!("Native Shell must not be called in tests")).unwrap_err();
        assert_eq!(error.kind,ErrorKind::Cancelled);
    }
    #[test]
    fn only_completed_move_hresult_with_exact_receipt_path_is_accepted() {
        let path = PathBuf::from("E:\\mock-only\\stage\\file.txt");
        for hr in [0, 0x00270008] {
            assert!(post_completed(
                &MoveReceipt {
                    post: Some((HRESULT(hr), Some(path.clone())))
                },
                &path
            ));
        }
        for hr in [0x00270005, 0x00270006, 1, 0x80070005u32 as i32] {
            assert!(!post_completed(
                &MoveReceipt {
                    post: Some((HRESULT(hr), Some(path.clone())))
                },
                &path
            ));
        }
        assert!(!post_completed(
            &MoveReceipt {
                post: Some((HRESULT(0), None))
            },
            &path
        ));
        assert!(!post_completed(
            &MoveReceipt {
                post: Some((HRESULT(0), Some("E:\\other".into())))
            },
            &path
        ));
    }
    #[test]
    fn exact_original_path_keeps_extension_and_non_unicode_units() {
        let name = vec![97, 0xd800, 46, 116, 120, 116];
        let path = original_path("E:\\mock-only".encode_utf16().collect(), name.clone()).unwrap();
        assert_eq!(
            path.file_name().unwrap().encode_wide().collect::<Vec<_>>(),
            name
        );
        assert!(
            original_path(
                "E:\\mock-only".encode_utf16().collect(),
                "..\\other".encode_utf16().collect()
            )
            .is_err()
        );
        assert!(
            original_path(
                "relative".encode_utf16().collect(),
                "file.txt".encode_utf16().collect()
            )
            .is_err()
        );
    }
    #[test]
    fn native_permission_failure_keeps_hresult() {
        let error = native(windows::core::Error::from_hresult(HRESULT(
            0x80070005u32 as i32,
        )));
        assert_eq!(error.kind, ErrorKind::Permission);
        assert_eq!(error.hresult, Some(0x80070005u32 as i32));
    }
    #[test]
    fn empty_monitor_returns_immediately_for_fast_completion() {
        let reported = Mutex::new(Vec::new());
        let started = std::time::Instant::now();
        let result = confirmed_empty_with_monitor(
            &Cancel::default(),
            std::time::Duration::from_secs(5),
            || Some((2, 100)),
            &|step| reported.lock().unwrap().push(step),
            || Ok(()),
        );
        assert!(result.is_ok());
        assert!(
            started.elapsed() < std::time::Duration::from_millis(250),
            "fast empty must not wait for poll interval"
        );
        let steps = reported.lock().unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].total_items, 2);
        assert_eq!(steps[0].completed_items, 0);
    }
    #[test]
    fn empty_monitor_reports_monotonic_progress_without_premature_completion() {
        let remaining = std::sync::atomic::AtomicU64::new(10);
        let reported = Mutex::new(Vec::new());
        let result = confirmed_empty_with_monitor(
            &Cancel::default(),
            std::time::Duration::from_millis(10),
            || {
                let rem = remaining.load(Ordering::SeqCst);
                Some((rem, rem * 100))
            },
            &|step| reported.lock().unwrap().push(step),
            || {
                std::thread::sleep(std::time::Duration::from_millis(25));
                remaining.store(4, Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(25));
                remaining.store(0, Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(25));
                Ok(())
            },
        );
        assert!(result.is_ok());
        let steps = reported.lock().unwrap();
        assert!(steps.len() >= 2, "expected incremental progress updates");
        assert!(steps.iter().all(|s| s.completed_items < s.total_items));
        assert!(steps.last().unwrap().completed_items >= 6);
    }
}
