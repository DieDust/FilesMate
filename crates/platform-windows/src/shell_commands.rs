//! User-initiated bounded Windows Shell handoff. No mutation verbs, command lines, association writes or global registration.
#[path = "shell_features/mod.rs"]
pub mod features;
#[path = "shell_handoff.rs"]
pub mod handoff;
#[path = "shell_open_sta.rs"]
mod open_sta;
#[path = "shell_open_directory.rs"]
mod open_directory;
#[path = "shell_open_policy.rs"]
mod open_policy;
use fm_contracts::*;
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND},
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FindClose, FindFirstFileW, GetFileAttributesW,
            GetFileInformationByHandle, GetFinalPathNameByHandleW, INVALID_FILE_ATTRIBUTES,
            VOLUME_NAME_DOS, WIN32_FIND_DATAW,
        },
        System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
            IBindCtx,
        },
        UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::PCWSTR,
};

fn handle_info(file: &File) -> std::io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(|e| std::io::Error::from_raw_os_error(e.code().0))?;
    Ok(info)
}

fn info_file_id(info: &BY_HANDLE_FILE_INFORMATION) -> FileId {
    FileId {
        volume: info.dwVolumeSerialNumber as u64,
        object: ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
    }
}

pub(crate) fn is_reparse_tag_name_surrogate(tag: u32) -> bool {
    (tag & 0x2000_0000) != 0
}

/// Distinguish actual path-redirecting reparse points (symlinks / directory junctions,
/// which carry `IsReparseTagNameSurrogate`) from transparent filesystem filter tags
/// such as Windows Cloud Files (OneDrive / iCloud / Dropbox) and WOF compression.
pub(crate) fn is_name_surrogate_reparse_point(path: &Path) -> bool {
    if path.parent().is_none() {
        return false;
    }
    let raw: Vec<u16> = path.as_os_str().encode_wide().collect();
    let trimmed = match raw.iter().rposition(|&c| c != b'\\' as u16 && c != b'/' as u16) {
        Some(end) => &raw[..=end],
        None => return false,
    };
    let mut query = Vec::with_capacity(trimmed.len() + 1);
    query.extend_from_slice(trimmed);
    query.push(0);
    let mut data = WIN32_FIND_DATAW::default();
    let Ok(handle) = (unsafe { FindFirstFileW(PCWSTR(query.as_ptr()), &mut data) }) else {
        return true;
    };
    let _ = unsafe { FindClose(handle) };
    if (data.dwFileAttributes & 0x400) == 0 {
        return false;
    }
    is_reparse_tag_name_surrogate(data.dwReserved0)
}

fn path_attributes_fast(path: &Path) -> std::io::Result<u32> {
    let mut stack = [0u16; 512];
    let mut heap = Vec::new();
    let ptr = {
        let mut len = 0usize;
        let mut overflow = false;
        for unit in path.as_os_str().encode_wide() {
            if len + 1 < stack.len() {
                stack[len] = unit;
                len += 1;
            } else {
                overflow = true;
                break;
            }
        }
        if !overflow {
            stack[len] = 0;
            stack.as_ptr()
        } else {
            heap.extend(path.as_os_str().encode_wide());
            heap.push(0);
            heap.as_ptr()
        }
    };
    let attrs = unsafe { GetFileAttributesW(PCWSTR(ptr)) };
    if attrs == INVALID_FILE_ATTRIBUTES {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(attrs)
    }
}

fn final_path_fast(file: &File) -> std::io::Result<PathBuf> {
    let handle = HANDLE(file.as_raw_handle());
    let mut stack = [0u16; 512];
    let n = unsafe { GetFinalPathNameByHandleW(handle, &mut stack, VOLUME_NAME_DOS) } as usize;
    if n == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if n < stack.len() {
        return Ok(PathBuf::from(std::ffi::OsString::from_wide(&stack[..n])));
    }
    let mut heap = vec![0u16; n + 1];
    let n2 = unsafe { GetFinalPathNameByHandleW(handle, &mut heap, VOLUME_NAME_DOS) } as usize;
    if n2 == 0 || n2 >= heap.len() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&heap[..n2])))
}
struct Apartment;
impl Apartment {
    fn new() -> windows::core::Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
        }
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}
/// Read-only capability probe. Execution always repeats the same identity,
/// canonical-root and reparse checks; a successful probe grants no authority.
pub fn properties_available(files: &[LocatedFile], roots: &[PathBuf], cancel: &Cancel) -> Result<(),String> {
    properties_available_scoped(files, &ExecutionScope::Isolated(roots.to_vec()), cancel)
}
pub fn properties_available_scoped(files: &[LocatedFile], scope: &ExecutionScope, cancel: &Cancel) -> Result<(),String> {
    let request=SystemRequest {schema:SYSTEM_COMMAND_SCHEMA,id:1,origin:CommandOrigin::Menu,session:1,
        command:SystemCommand::Properties,files:files.to_vec()};
    prepare_scoped(&request,scope,cancel).map(|_|())
}
struct Prepared {
    paths: Vec<Vec<u16>>,
    canonical_paths: Vec<PathBuf>,
    directories: Vec<bool>,
    _leases: HashMap<PathBuf, File>,
}
fn prepare(
    request: &SystemRequest,
    roots: &[PathBuf],
    cancel: &Cancel,
) -> Result<Prepared, String> {
    prepare_scoped(request, &ExecutionScope::Isolated(roots.to_vec()), cancel)
}
fn prepare_scoped(
    request: &SystemRequest,
    scope: &ExecutionScope,
    cancel: &Cancel,
) -> Result<Prepared, String> {
    request.validate()?;
    let roots = match scope {
        ExecutionScope::UserCaptured => Vec::new(),
        ExecutionScope::Isolated(roots) => {
    if roots.is_empty() || roots.len() > 16 {
        return Err("系统命令没有有效样本范围".into());
    }
    let roots = roots
        .iter()
        .map(std::fs::canonicalize)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("系统命令样本范围不可用：{e}"))?;
    roots
        }
    };
    let mut out = Prepared {
        paths: Vec::new(),
        canonical_paths: Vec::new(),
        directories: Vec::new(),
        _leases: HashMap::new(),
    };
    for source in &request.files {
        if cancel.is_cancelled() {
            return Err("系统命令已取消".into());
        }
        if !source.path.is_absolute() || source.path.components().any(|c| matches!(c,std::path::Component::ParentDir)) {
            return Err("系统目标必须是捕获的绝对路径".into());
        }
        if source.path.ancestors().count()>64 {return Err("系统目标祖先超过64层预算".into());}
        if matches!(scope, ExecutionScope::UserCaptured) {
            // Fast single-pass verification for user-captured targets:
            // 1) Check every ancestor via lightweight GetFileAttributesW (rejects junctions/symlinks without opening handles).
            // 2) Open one no-follow metadata handle on the target and fetch FileId, attributes, is_dir, and canonical path from it.
            for part in source.path.ancestors() {
                let attrs = path_attributes_fast(part)
                    .map_err(|e| format!("系统目标已失效或无法访问：{e}"))?;
                if attrs & 0x400 != 0 && is_name_surrogate_reparse_point(part) {
                    return Err("系统命令拒绝链接或重解析目标".into());
                }
            }
            let lease = open_policy::metadata_handle(&source.path)
                .map_err(|e| format!("系统目标已失效或无法访问：{e}"))?;
            let info = handle_info(&lease)
                .map_err(|e| format!("系统目标已失效或无法访问：{e}"))?;
            if info.dwFileAttributes & 0x400 != 0 && is_name_surrogate_reparse_point(&source.path) {
                return Err("系统命令拒绝链接或重解析目标".into());
            }
            if info_file_id(&info) != source.id {
                return Err("系统目标身份已变化，请重新选择".into());
            }
            let path = final_path_fast(&lease)
                .map_err(|e| format!("系统目标已失效或无法访问：{e}"))?;
            if path.ancestors().count() > 64 {
                return Err("系统目标祖先超过64层预算".into());
            }
            out.directories.push(info.dwFileAttributes & 0x10 != 0);
            let units = shell_path(&path)?;
            out.canonical_paths.push(PathBuf::from(
                std::ffi::OsString::from_wide(&units[..units.len() - 1]),
            ));
            out.paths.push(units);
            // Drop lease immediately so Windows can edit or rename the file or any ancestor.
            drop(lease);
            continue;
        }
        let path = std::fs::canonicalize(&source.path).map_err(|e| format!("系统目标已失效或无法访问：{e}"))?;
        let root = match scope {
            ExecutionScope::Isolated(_) => Some(roots.iter().filter(|r|path.starts_with(r))
                .max_by_key(|r|r.components().count()).ok_or("系统命令只在明确专用样本范围内执行")?),
            ExecutionScope::UserCaptured => None,
        };
        let mut chain = path.ancestors()
            .take_while(|p|root.is_none_or(|root|p.starts_with(root)))
            .map(|p|p.to_path_buf()).collect::<Vec<_>>();
        if chain.len() > 64 {
            return Err("系统目标祖先超过64层预算".into());
        }
        chain.reverse();
        for part in chain {
            if out._leases.contains_key(&part) {
                continue;
            }
            if out._leases.len() >= 8192 {
                return Err("系统目标句柄预算已满".into());
            }
            // An access-zero metadata handle does not participate in NTFS sharing
            // sufficiently to freeze rename. A real read access plus share RW
            // keeps external readers/writers possible, and denies source/ancestor delete.
            let mut options=OpenOptions::new();
            options.read(true).share_mode(3);
            let lease = options.custom_flags(0x02000000 | 0x00200000)
                .open(&part)
                .map_err(|e| e.to_string())?;
            if lease
                .metadata()
                .map_err(|e| e.to_string())?
                .file_attributes()
                & 0x400
                != 0
                && is_name_surrogate_reparse_point(&part)
            {
                return Err("系统命令拒绝链接或重解析目标".into());
            }
            out._leases.insert(part, lease);
        }
        let lease = out._leases.get(&path).ok_or("系统目标未锁定")?;
        let info = handle_info(lease).map_err(|e| e.to_string())?;
        if info_file_id(&info) != source.id {
            return Err("系统目标身份已变化，请重新选择".into());
        }
        out.directories.push(info.dwFileAttributes & 0x10 != 0);
        let units = shell_path(&path)?;
        out.canonical_paths.push(PathBuf::from(
            std::ffi::OsString::from_wide(&units[..units.len() - 1]),
        ));
        out.paths.push(units);
    }
    Ok(out)
}
/// Convert a verified filesystem path to Shell DOS/UNC spelling without Unicode loss.
fn shell_path(path: &std::path::Path) -> Result<Vec<u16>, String> {
    let mut units: Vec<u16> = path.as_os_str().encode_wide().collect();
    if units.starts_with(&[92, 92, 63, 92, 85, 78, 67, 92]) {
        units.splice(0..8, [92, 92]);
    } else if units.starts_with(&[92, 92, 63, 92]) {
        units.drain(0..4);
    }
    if units.contains(&0) || units.len() > 32767 {
        return Err("系统路径无效或过长".into());
    }
    units.push(0);
    Ok(units)
}

fn native_result(result: windows::core::Result<()>) -> SystemOutcome {
    match result {
        Ok(()) => SystemOutcome::Submitted,
        Err(e) if matches!(e.code().0 as u32, 0x800704c7 | 0x80004004) => SystemOutcome::Cancelled,
        Err(e) => SystemOutcome::Failed(format!("Windows 系统命令失败：{e}")),
    }
}
pub fn execute(
    owner: isize,
    request: &SystemRequest,
    roots: &[PathBuf],
    cancel: &Cancel,
) -> SystemOutcome {
    execute_scoped(owner,request,&ExecutionScope::Isolated(roots.to_vec()),cancel)
}
pub fn execute_scoped(
    owner: isize,
    request: &SystemRequest,
    scope: &ExecutionScope,
    cancel: &Cancel,
) -> SystemOutcome {
    if let Err(e) = request.validate() {
        return SystemOutcome::Failed(e);
    }
    if cancel.is_cancelled() {
        return SystemOutcome::Cancelled;
    }
    // M7 native trials on this platform left SHOpenWithDialog pending without
    // an identifiable chooser. Fail explicitly before taking leases or entering
    // that modal API; do not spend an unbounded task slot on an unproven surface.
    if request.command == SystemCommand::OpenWith {
        return SystemOutcome::Failed(
            "此平台的原生打开方式选择器尚未通过兼容验收，暂不可用".into(),
        );
    }
    // In-application directory navigation is a read operation and remains
    // available beyond the experimental mutation/external-execution sample roots.
    if request.command == SystemCommand::Open {
        if let Err(e) = request.validate() {
            return SystemOutcome::Failed(e);
        }
        if cancel.is_cancelled() {
            return SystemOutcome::Cancelled;
        }
        let source = &request.files[0];
        let directory = (|| -> Result<bool, String> {
            // Single handle + single GetFileInformationByHandle classifies directory/reparse/identity.
            let lease = open_policy::metadata_handle(&source.path)
                .map_err(|e| e.to_string())?;
            let info = handle_info(&lease).map_err(|e| e.to_string())?;
            if info_file_id(&info) != source.id {
                return Err(if info.dwFileAttributes & 0x10 != 0 {
                    "目录身份已变化，请重新选择".into()
                } else {
                    "系统目标身份已变化，请重新选择".into()
                });
            }
            if info.dwFileAttributes & 0x10 == 0 {
                return Ok(false);
            }
            if info.dwFileAttributes & 0x400 != 0 {
                return Err("目录链接目标须单独核验，当前不自动跟随".into());
            }
            Ok(true)
        })();
        return match directory {
            Ok(true) => SystemOutcome::Navigate(source.clone()),
            Err(error) => SystemOutcome::Failed(error),
            // The open STA verifies the captured identity and scope just before
            // handing the file to Windows. Checking the same ancestors here
            // would repeat that work on the command worker.
            Ok(false) => handoff::execute(owner, request, scope, cancel),
        };
    }
    let p = match prepare_scoped(request, scope, cancel) {
        Ok(p) => p,
        Err(e) => {
            return if cancel.is_cancelled() {
                SystemOutcome::Cancelled
            } else {
                SystemOutcome::Failed(e)
            };
        }
    };
    if cancel.is_cancelled() {
        return SystemOutcome::Cancelled;
    }
    if request.command == SystemCommand::CopyPath {
        return match super::file_clipboard::write_paths(owner, &request.files) {
            Ok(sequence) => SystemOutcome::ClipboardWritten { sequence },
            Err(e) => SystemOutcome::Failed(e.to_string()),
        };
    }
    if request.command == SystemCommand::Properties {
        // Neither the GUI process nor its worker holds leases while a handler runs.
        drop(p);
        return handoff::execute(owner,request,scope,cancel);
    }
    native_handoff(owner,request,p,cancel)
}

fn native_handoff(owner:isize,request:&SystemRequest,p:Prepared,cancel:&Cancel)->SystemOutcome {
    if cancel.is_cancelled() {return SystemOutcome::Cancelled;}
    let _apartment = match Apartment::new() {
        Ok(v) => v,
        Err(e) => return SystemOutcome::Failed(e.to_string()),
    };
    native_in_apartment(owner,request,p,cancel)
}

fn native_in_apartment(owner:isize,request:&SystemRequest,mut p:Prepared,cancel:&Cancel)->SystemOutcome {
    if cancel.is_cancelled() { return SystemOutcome::Cancelled; }
    let path = PCWSTR(p.paths[0].as_ptr());
    let hwnd = HWND(owner as *mut _);
    match request.command {
        SystemCommand::OpenWith => {
            unreachable!("OpenWith compatibility gate precedes native handoff")
        }
        SystemCommand::Reveal => {
            let mut pidl = std::ptr::null_mut();
            let parsed = unsafe { SHParseDisplayName(path, None::<&IBindCtx>, &mut pidl, 0, None) };
            if let Err(e) = parsed {
                return SystemOutcome::Failed(e.to_string());
            }
            let result = unsafe { SHOpenFolderAndSelectItems(pidl, None, 0) };
            unsafe {
                ILFree(Some(pidl));
            }
            native_result(result)
        }
        SystemCommand::Open | SystemCommand::Properties => {
            // Association Open is the registered default action, not necessarily
            // a literal "open" verb (media handlers can register "play").
            // Properties remains explicit. No fallback retry after a handoff.
            let verb = open_policy::verb(request.command == SystemCommand::Properties);
            // The helper inherits the manager's process cwd, not the selected
            // file's directory. Supply a per-launch cwd from the already verified
            // canonical executable target; never mutate the manager/helper process cwd.
            // Properties and directory navigation retain their existing semantics.
            let open_directory = if request.command == SystemCommand::Open && !p.directories[0] {
                match open_directory::for_verified_file(&p.canonical_paths[0]) {
                    Ok(directory) => directory,
                    Err(error) => return SystemOutcome::Failed(error.into()),
                }
            } else {
                None
            };
            let mut info = SHELLEXECUTEINFOW {
                cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOASYNC
                    | SEE_MASK_FLAG_NO_UI
                    | SEE_MASK_NOCLOSEPROCESS
                    | if request.command == SystemCommand::Properties {
                        SEE_MASK_INVOKEIDLIST
                    } else {
                        0
                    },
                hwnd,
                lpVerb: PCWSTR(verb.as_ref().map_or(std::ptr::null(), |v| v.as_ptr())),
                lpFile: path,
                lpDirectory: PCWSTR(open_directory.as_ref().map_or(std::ptr::null(), |d| d.as_ptr())),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            // Properties may enter a modal third-party handler. Validation is
            // complete immediately before handoff; do not retain ancestor locks
            // for the lifetime of an editable Windows dialog.
            if request.command == SystemCommand::Properties { p._leases.clear(); }
            if cancel.is_cancelled() { return SystemOutcome::Cancelled; }
            let result = unsafe { ShellExecuteExW(&mut info) };
            // This handle is a Shell receipt, not an application-owned process.
            // Never terminate or wait for external user applications.
            if !info.hProcess.is_invalid() {
                let _ = unsafe { CloseHandle(info.hProcess) };
            }
            let outcome=native_result(result);
            if request.command==SystemCommand::Properties && matches!(outcome,SystemOutcome::Submitted) {
                handoff::keep_properties_alive();
            }
            outcome
        }
        _ => unreachable!(),
    }
}
/// Read-only default-handler capability; no launch or registry mutation.
pub fn default_executable(extension: &str) -> Result<Option<String>, String> {
    if extension.is_empty()
        || extension.len() > 64
        || !extension.starts_with('.')
        || extension.contains(['\\', '/', '\0'])
    {
        return Err("非法扩展名".into());
    }
    let _apartment = Apartment::new().map_err(|e| e.to_string())?;
    let extension: Vec<u16> = extension.encode_utf16().chain(Some(0)).collect();
    let mut count = 0;
    let hr = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_EXECUTABLE,
            PCWSTR(extension.as_ptr()),
            PCWSTR::null(),
            None,
            &mut count,
        )
    };
    if count == 0 {
        return Ok(None);
    }
    if count > 32768 {
        return Err("关联程序路径超过预算".into());
    }
    if hr.is_err() && hr.0 as u32 != 0x8007007a {
        return Err(format!("关联查询失败：{hr:?}"));
    }
    let mut text = vec![0u16; count as usize];
    unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_EXECUTABLE,
            PCWSTR(extension.as_ptr()),
            PCWSTR::null(),
            Some(windows::core::PWSTR(text.as_mut_ptr())),
            &mut count,
        )
        .ok()
        .map_err(|e| e.to_string())?;
    }
    let end = text.iter().position(|v| *v == 0).unwrap_or(text.len());
    Ok(Some(
        String::from_utf16(&text[..end]).map_err(|e| e.to_string())?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn captured_system_target_rejects_replacement_and_outside_scope_before_handoff() {
        let root = PathBuf::from(
            std::env::var_os("FM_SYSTEM_TEST_ROOT").expect("explicit private test root required"),
        );
        let root = std::fs::canonicalize(root).unwrap();
        let fixture = root.join(format!(
            "system-identity-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&fixture).unwrap();
        let scope = fixture.join("scope");
        std::fs::create_dir(&scope).unwrap();
        let source = scope.join("private.txt");
        std::fs::write(&source, b"captured source").unwrap();
        let original = super::super::locate(&source).unwrap();
        let request = SystemRequest {
            schema: SYSTEM_COMMAND_SCHEMA,
            id: 1,
            origin: CommandOrigin::Keyboard,
            session: 8,
            command: SystemCommand::Open,
            files: vec![original.clone()],
        };
        let held = prepare(&request, std::slice::from_ref(&scope), &Cancel::default()).unwrap();
        assert!(
            std::fs::rename(&source, scope.join("blocked.txt")).is_err(),
            "held source/ancestor identity cannot relocate during handoff"
        );
        drop(held);
        std::fs::rename(&source, scope.join("captured-original.txt")).unwrap();
        std::fs::write(&source, b"replacement").unwrap();
        assert!(
            prepare(&request, std::slice::from_ref(&scope), &Cancel::default())
                .err()
                .unwrap()
                .contains("身份已变化")
        );
        let outside = fixture.join("outside.txt");
        std::fs::write(&outside, b"private outside boundary").unwrap();
        let outside = SystemRequest {
            files: vec![super::super::locate(&outside).unwrap()],
            ..request
        };
        assert!(
            prepare(&outside, std::slice::from_ref(&scope), &Cancel::default())
                .err()
                .unwrap()
                .contains("样本范围")
        );
        let readable = fixture.join("read-only-navigation");
        std::fs::create_dir(&readable).unwrap();
        let navigation = SystemRequest {
            files: vec![super::super::locate(&readable).unwrap()],
            ..outside
        };
        assert!(
            matches!(execute(0,&navigation,&[scope],&Cancel::default()),SystemOutcome::Navigate(file) if file.id==navigation.files[0].id),
            "directory navigation stays available outside mutation sample roots"
        );
        // Keep the tiny explicit fixture as evidence; no recursive deletion.
    }
}

#[cfg(test)] mod properties_probe_tests {
    use super::*;
    fn fixture(name:&str)->(PathBuf,LocatedFile) {
        let root=std::env::temp_dir().join(format!("fm-properties-probe-{}-{name}",std::process::id()));
        assert!(!root.exists());std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("owned.txt"),b"owned property probe payload").unwrap();
        let file=crate::locate(&root.join("owned.txt")).unwrap();(root,file)
    }
    fn cleanup(root:PathBuf) {std::fs::remove_file(root.join("owned.txt")).unwrap();std::fs::remove_dir(root).unwrap();}
    #[test] fn allowed_probe_is_read_only() {let(root,file)=fixture("allowed");
        assert!(properties_available(&[file.clone()],std::slice::from_ref(&root),&Cancel::default()).is_ok());
        assert_eq!(std::fs::read(&file.path).unwrap(),b"owned property probe payload");cleanup(root);}
    #[test] fn out_of_scope_probe_does_not_expand_authority() {let(root,file)=fixture("denied");
        let scope=root.join("scope");std::fs::create_dir(&scope).unwrap();
        assert!(properties_available(&[file],&[scope.clone()],&Cancel::default()).is_err());
        std::fs::remove_dir(scope).unwrap();cleanup(root);}
    #[test] fn changed_identity_probe_is_rejected() {let(root,mut file)=fixture("identity");file.id.object^=1;
        assert!(properties_available(&[file],std::slice::from_ref(&root),&Cancel::default()).is_err());cleanup(root);}
}

#[cfg(test)]
#[path = "shell_scope_tests.rs"]
mod scope_tests;
