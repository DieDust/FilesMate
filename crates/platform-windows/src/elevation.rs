//! On-demand Windows UAC elevation:
//! - Detect whether the current process holds an elevated Administrator token.
//! - Relaunch FilesMate as Administrator on explicit user request (`runas`).
//! - Execute one-shot elevated file operations via `--elevated-file-op` after
//!   a normal-token operation fails with `Access Denied`, without running the
//!   main UI process elevated by default.

use fm_contracts::LocatedFile;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::OpenOptions,
    io::{Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, HWND, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT},
        System::Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_SYNCHRONIZE,
            WaitForSingleObject,
        },
        UI::{
            Shell::{
                SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
                ShellExecuteExW, ShellExecuteW,
            },
            WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL},
        },
    },
    core::{PCWSTR, w},
};

static ELEVATED_CACHE: OnceLock<bool> = OnceLock::new();
static OP_SEQ: AtomicU64 = AtomicU64::new(1);
const MAX_OP_BYTES: usize = 16 * 1024 * 1024;

/// Returns true if this process is running with an elevated Administrator token.
pub fn is_elevated() -> bool {
    *ELEVATED_CACHE.get_or_init(|| unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    })
}

/// Returns true if an error message indicates Windows ACL / permission denial
/// where UAC elevation could help.
pub fn is_access_denied_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("access is denied")
        || lower.contains("access denied")
        || lower.contains("os error 5")
        || lower.contains("0x80070005")
        || lower.contains("permissiondenied")
        || lower.contains("permission denied")
        || message.contains("拒绝访问")
        || message.contains("权限不足")
        || message.contains("没有访问权限")
}

/// Wait for an exiting parent process PID before acquiring single-instance locks
/// during an explicit "Restart as Administrator" handoff.
pub fn wait_for_pid_exit(pid: u32, timeout_ms: u32) {
    if pid == 0 || pid == std::process::id() {
        return;
    }
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(handle, timeout_ms);
            let _ = CloseHandle(handle);
        }
    }
}

fn wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn quote_arg(arg: &str) -> String {
    if arg.is_empty() || arg.chars().any(|c| c.is_whitespace() || c == '"') {
        let mut out = String::with_capacity(arg.len() + 2);
        out.push('"');
        let mut backslashes = 0usize;
        for ch in arg.chars() {
            match ch {
                '\\' => backslashes += 1,
                '"' => {
                    for _ in 0..(backslashes * 2 + 1) {
                        out.push('\\');
                    }
                    out.push('"');
                    backslashes = 0;
                }
                _ => {
                    for _ in 0..backslashes {
                        out.push('\\');
                    }
                    backslashes = 0;
                    out.push(ch);
                }
            }
        }
        for _ in 0..(backslashes * 2) {
            out.push('\\');
        }
        out.push('"');
        out
    } else {
        arg.to_owned()
    }
}

/// Launch a fresh elevated FilesMate instance via UAC (`runas`) that waits for
/// this process to exit and reopens `initial_dir` (if provided).
pub fn relaunch_as_admin(owner_hwnd: isize, initial_dir: Option<&Path>) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法获取程序路径：{e}"))?;
    let mut params = format!("--wait-pid {}", std::process::id());
    if let Some(dir) = initial_dir.filter(|p| p.is_absolute()) {
        params.push_str(" --open ");
        params.push_str(&quote_arg(&dir.to_string_lossy()));
    }
    let exe_w = wide_null(exe.as_os_str());
    let params_w = wide_null(OsStr::new(&params));
    let hwnd = if owner_hwnd != 0 {
        Some(HWND(owner_hwnd as *mut _))
    } else {
        None
    };
    let res = unsafe {
        ShellExecuteW(
            hwnd,
            w!("runas"),
            PCWSTR(exe_w.as_ptr()),
            PCWSTR(params_w.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = res.0 as isize;
    if code <= 32 {
        let last = std::io::Error::last_os_error();
        if last.raw_os_error() == Some(ERROR_CANCELLED.0 as i32) {
            return Err("已取消管理员授权".into());
        }
        return Err(format!("无法以管理员身份重启（代码 {code}：{last}）"));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ElevatedOp {
    Copy {
        sources: Vec<PathBuf>,
        target_dir: PathBuf,
    },
    Move {
        sources: Vec<PathBuf>,
        target_dir: PathBuf,
    },
    Recycle {
        // Keep the pre-prompt identities in the digest-bound request.
        sources: Vec<LocatedFile>,
    },
    DeletePermanent {
        sources: Vec<PathBuf>,
    },
    Rename {
        source: PathBuf,
        new_name: String,
    },
    Create {
        parent_dir: PathBuf,
        name: String,
        directory: bool,
        contents: Vec<u8>,
    },
}

impl ElevatedOp {
    pub fn action_label(&self) -> &'static str {
        match self {
            Self::Copy { .. } => "复制",
            Self::Move { .. } => "移动",
            Self::Recycle { .. } => "移入回收站",
            Self::DeletePermanent { .. } => "永久删除",
            Self::Rename { .. } => "重命名",
            Self::Create { directory: true, .. } => "新建文件夹",
            Self::Create { directory: false, .. } => "新建文件",
        }
    }

    pub fn item_count(&self) -> usize {
        match self {
            Self::Copy { sources, .. }
            | Self::Move { sources, .. }
            | Self::DeletePermanent { sources } => sources.len(),
            Self::Recycle { sources } => sources.len(),
            Self::Rename { .. } | Self::Create { .. } => 1,
        }
    }

    pub fn target_hint(&self) -> String {
        match self {
            Self::Copy { target_dir, .. } | Self::Move { target_dir, .. } => {
                target_dir.display().to_string()
            }
            Self::Recycle { sources } => sources.first()
                .map(|file| file.path.display().to_string()).unwrap_or_default(),
            Self::DeletePermanent { sources } => sources
                .first()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            Self::Rename { source, new_name } => {
                format!("{} → {new_name}", source.display())
            }
            Self::Create { parent_dir, name, .. } => parent_dir.join(name).display().to_string(),
        }
    }

    pub fn affected_paths(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        match self {
            Self::Copy { sources, target_dir } | Self::Move { sources, target_dir } => {
                out.push(target_dir.clone());
                for s in sources {
                    if let Some(p) = s.parent() {
                        out.push(p.to_path_buf());
                    }
                    out.push(s.clone());
                }
            }
            Self::Recycle { sources } => {
                for file in sources {
                    if let Some(parent) = file.path.parent() {
                        out.push(parent.to_path_buf());
                    }
                    out.push(file.path.clone());
                }
            }
            Self::DeletePermanent { sources } => {
                for s in sources {
                    if let Some(p) = s.parent() {
                        out.push(p.to_path_buf());
                    }
                    out.push(s.clone());
                }
            }
            Self::Rename { source, new_name } => {
                if let Some(p) = source.parent() {
                    out.push(p.to_path_buf());
                    out.push(p.join(new_name));
                }
                out.push(source.clone());
            }
            Self::Create { parent_dir, name, .. } => {
                out.push(parent_dir.clone());
                out.push(parent_dir.join(name));
            }
        }
        out
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElevatedOutcome {
    pub succeeded: usize,
    pub failed: Vec<String>,
}

fn request_digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn read_exchange_file(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || metadata.len() > MAX_OP_BYTES as u64
    {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid elevation exchange file"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_OP_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_OP_BYTES {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "elevation exchange file too large"));
    }
    Ok(bytes)
}

fn write_exchange_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if bytes.len() > MAX_OP_BYTES {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "elevation exchange file too large"));
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?
        .write_all(bytes)
}

fn approved_operation(bytes: &[u8], expected_digest: &str) -> Result<ElevatedOp, String> {
    if request_digest(bytes) != expected_digest {
        return Err("管理员授权的文件操作内容已变化".into());
    }
    serde_json::from_slice(bytes).map_err(|e| format!("无效的提权任务：{e}"))
}

/// Spawn a one-shot UAC-elevated worker (`--elevated-file-op`) and wait for its
/// completion receipt. Always call on a background worker thread.
pub fn run_elevated_op(owner_hwnd: isize, op: &ElevatedOp) -> Result<ElevatedOutcome, String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法获取程序路径：{e}"))?;
    let seq = OP_SEQ.fetch_add(1, Ordering::Relaxed);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp = std::env::temp_dir();
    let op_path = temp.join(format!("fm-uac-op-{}-{seq}-{stamp}.json", std::process::id()));
    let out_path = op_path.with_extension("receipt");

    struct TempCleanup(PathBuf, PathBuf);
    impl Drop for TempCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
            let _ = std::fs::remove_file(&self.1);
        }
    }
    let bytes = serde_json::to_vec(op).map_err(|e| e.to_string())?;
    write_exchange_file(&op_path, &bytes).map_err(|e| format!("无法写入提权任务：{e}"))?;
    let _cleanup = TempCleanup(op_path.clone(), out_path.clone());

    // Bind the approved operation to the arguments passed through the UAC prompt.
    let params = format!(
        "--elevated-file-op {} {}",
        quote_arg(&op_path.to_string_lossy()),
        request_digest(&bytes)
    );
    let exe_w = wide_null(exe.as_os_str());
    let params_w = wide_null(OsStr::new(&params));

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        hwnd: if owner_hwnd != 0 {
            HWND(owner_hwnd as *mut _)
        } else {
            HWND::default()
        },
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe_w.as_ptr()),
        lpParameters: PCWSTR(params_w.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };

    if let Err(error) = unsafe { ShellExecuteExW(&mut sei) } {
        if error.code() == windows::core::HRESULT::from_win32(ERROR_CANCELLED.0) {
            return Err("已取消管理员授权".into());
        }
        return Err(format!("管理员授权失败：{error}"));
    }

    let proc_handle = sei.hProcess;
    if !proc_handle.is_invalid() {
        // Wait up to 5 minutes for large elevated copy/move operations.
        let mut waited_ms = 0u32;
        const MAX_WAIT_MS: u32 = 300_000;
        loop {
            let status = unsafe { WaitForSingleObject(proc_handle, 150) };
            if status == WAIT_OBJECT_0 {
                break;
            }
            if status != WAIT_TIMEOUT {
                break;
            }
            waited_ms = waited_ms.saturating_add(150);
            if waited_ms >= MAX_WAIT_MS {
                let _ = unsafe { CloseHandle(proc_handle) };
                return Err("管理员操作执行超时，请检查目标目录结果".into());
            }
        }
        let _ = unsafe { CloseHandle(proc_handle) };
    }

    let out_bytes = read_exchange_file(&out_path)
        .map_err(|_| "管理员执行进程未返回结果，请检查目标位置".to_string())?;
    let outcome: ElevatedOutcome =
        serde_json::from_slice(&out_bytes).map_err(|e| format!("无法解析管理员执行结果：{e}"))?;
    Ok(outcome)
}

/// Early CLI entry point for `--elevated-file-op <op_path> <request_sha256>`.
pub fn run_helper_if_requested() -> Option<i32> {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let idx = args.iter().position(|a| a == "--elevated-file-op")?;
    let [op_path, digest] = &args[idx + 1..] else {
        return Some(2);
    };
    let path = Path::new(op_path);
    let Some(digest) = digest.to_str().filter(|value| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())) else {
        return Some(2);
    };
    if !is_elevated() || !path.is_absolute() {
        return Some(2);
    }
    Some(execute_helper(path, digest))
}

fn execute_helper(op_path: &Path, digest: &str) -> i32 {
    let outcome = match read_exchange_file(op_path)
        .map_err(|e| format!("无法读取已授权的文件操作：{e}"))
        .and_then(|bytes| approved_operation(&bytes, digest))
    {
        Ok(op) => execute_op(&op),
        Err(error) => ElevatedOutcome {
            succeeded: 0,
            failed: vec![error],
        },
    };
    let Ok(bytes) = serde_json::to_vec(&outcome) else { return 2 };
    if write_exchange_file(&op_path.with_extension("receipt"), &bytes).is_err() {
        return 2;
    }
    if outcome.failed.is_empty() { 0 } else { 1 }
}

fn valid_leaf_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('\\')
        || name.contains('/')
        || name.contains('\0')
    {
        return Err("名称包含无效字符".into());
    }
    Ok(())
}

fn copy_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(src).map_err(|e| e.to_string())?;
    if meta.file_type().is_symlink() {
        return Err("暂不支持提权复制符号链接".into());
    }
    if meta.is_dir() {
        std::fs::create_dir_all(dst).map_err(|e| e.to_string())?;
        for entry in std::fs::read_dir(src).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(src, dst).map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn move_entry(src: &Path, dst: &Path) -> Result<(), String> {
    match std::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            copy_recursive(src, dst)?;
            let meta = std::fs::symlink_metadata(src).map_err(|e| e.to_string())?;
            if meta.is_dir() {
                std::fs::remove_dir_all(src).map_err(|e| e.to_string())?;
            } else {
                std::fs::remove_file(src).map_err(|e| e.to_string())?;
            }
            Ok(())
        }
    }
}

// Do not locate a new object by name after the UAC prompt. RecycleItem
// checks the captured identity again immediately before the Shell call.
fn recycle_with_shell(file: &LocatedFile) -> Option<crate::mutations::Recycled> {
    if !file.path.is_absolute() || file.path.parent().is_none()
        || file.id.volume == 0 || file.id.object == 0
        || crate::verify(file).is_err()
    {
        return None;
    }
    let item = crate::mutations::recycle(file, &fm_contracts::Cancel::default()).ok()?;
    (item.file.id == file.id && crate::verify(&item.file).is_ok()
        && matches!(std::fs::symlink_metadata(&file.path), Err(e) if e.kind() == std::io::ErrorKind::NotFound))
        .then_some(item)
}

pub(crate) fn execute_op(op: &ElevatedOp) -> ElevatedOutcome {
    let mut out = ElevatedOutcome::default();
    match op {
        ElevatedOp::Copy { sources, target_dir } => {
            for src in sources {
                let Some(name) = src.file_name() else {
                    out.failed.push(format!("无效源路径：{}", src.display()));
                    continue;
                };
                let dst = target_dir.join(name);
                match copy_recursive(src, &dst) {
                    Ok(()) => out.succeeded += 1,
                    Err(e) => out.failed.push(format!("{}：{e}", src.display())),
                }
            }
        }
        ElevatedOp::Move { sources, target_dir } => {
            for src in sources {
                let Some(name) = src.file_name() else {
                    out.failed.push(format!("无效源路径：{}", src.display()));
                    continue;
                };
                let dst = target_dir.join(name);
                match move_entry(src, &dst) {
                    Ok(()) => out.succeeded += 1,
                    Err(e) => out.failed.push(format!("{}：{e}", src.display())),
                }
            }
        }
        ElevatedOp::Recycle { sources } => {
            for src in sources {
                if recycle_with_shell(src).is_some() {
                    out.succeeded += 1;
                } else {
                    // The host localizes the result. Do not imply a missing
                    // receipt means that the operation can safely be replayed.
                    out.failed.push(src.path.display().to_string());
                }
            }
        }
        ElevatedOp::DeletePermanent { sources } => {
            for src in sources {
                let res = match std::fs::symlink_metadata(src) {
                    Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(src),
                    Ok(_) => std::fs::remove_file(src),
                    Err(e) => Err(e),
                };
                match res {
                    Ok(()) => out.succeeded += 1,
                    Err(e) => out.failed.push(format!("{}：{e}", src.display())),
                }
            }
        }
        ElevatedOp::Rename { source, new_name } => {
            if let Err(e) = valid_leaf_name(new_name) {
                out.failed.push(e);
            } else if let Some(parent) = source.parent() {
                match std::fs::rename(source, parent.join(new_name)) {
                    Ok(()) => out.succeeded += 1,
                    Err(e) => out.failed.push(format!("{}：{e}", source.display())),
                }
            } else {
                out.failed.push("无法重命名根目录".into());
            }
        }
        ElevatedOp::Create { parent_dir, name, directory, contents } => {
            if let Err(e) = valid_leaf_name(name) {
                out.failed.push(e);
            } else {
                let dst = parent_dir.join(name);
                let res = if *directory {
                    std::fs::create_dir(&dst)
                } else {
                    OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&dst)
                        .and_then(|mut file| file.write_all(contents))
                };
                match res {
                    Ok(()) => out.succeeded += 1,
                    Err(e) => out.failed.push(format!("{}：{e}", dst.display())),
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_denied_classifier_recognizes_windows_and_localized_errors() {
        assert!(is_access_denied_error("Access is denied. (os error 5)"));
        assert!(is_access_denied_error("拒绝访问。 (os error 5)"));
        assert!(is_access_denied_error("HRESULT 0x80070005"));
        assert!(is_access_denied_error("权限不足，无法删除"));
        assert!(!is_access_denied_error("The process cannot access the file because it is being used by another process. (os error 32)"));
        assert!(!is_access_denied_error("已取消"));
    }

    #[test]
    fn recycle_access_retry_binds_the_approved_identity_and_refuses_a_replacement() {
        let root = std::env::temp_dir().join(format!("fm-uac-recycle-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("sample.exe");
        let original = root.join("original.exe");
        std::fs::write(&path, b"selected").unwrap();
        let source = crate::locate(&path).unwrap();
        let request = ElevatedOp::Recycle { sources: vec![source.clone()] };
        let bytes = serde_json::to_vec(&request).unwrap();
        let digest = request_digest(&bytes);
        assert_eq!(approved_operation(&bytes, &digest).unwrap(), request);
        assert_eq!(request.item_count(), 1);
        assert_eq!(request.affected_paths(), [root.clone(), path.clone()]);
        std::fs::rename(&path, &original).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        let other = ElevatedOp::Recycle { sources: vec![crate::locate(&path).unwrap()] };
        assert!(approved_operation(&serde_json::to_vec(&other).unwrap(), &digest).is_err());
        let outcome = execute_op(&request);
        assert_eq!(outcome.succeeded, 0);
        assert_eq!(outcome.failed, [path.display().to_string()]);
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
        assert_eq!(std::fs::read(&original).unwrap(), b"selected");
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(&original).unwrap();
        std::fs::remove_dir(&root).unwrap();
    }

    #[test]
    #[ignore = "Windows integration, exercises the worker without requesting UAC"]
    fn recycle_access_worker_checks_a_real_shell_receipt_and_restores_exact_item() {
        let root = std::env::temp_dir().join(format!("fm-recycle-retry-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("authorized.exe");
        std::fs::write(&path, b"isolated").unwrap();
        let source = crate::locate(&path).unwrap();
        let item = recycle_with_shell(&source).unwrap();
        assert!(!path.exists());
        let restored = crate::mutations::restore_recycled(&item, &path, &fm_contracts::Cancel::default()).unwrap();
        assert_eq!(restored.id, source.id);
        assert_eq!(std::fs::read(&path).unwrap(), b"isolated");
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn quote_arg_handles_spaces_and_trailing_backslashes() {
        assert_eq!(quote_arg("C:\\Windows\\System32"), "C:\\Windows\\System32");
        assert_eq!(quote_arg("C:\\Program Files\\"), "\"C:\\Program Files\\\\\"");
        assert_eq!(quote_arg("a\"b"), "\"a\\\"b\"");
    }

    #[test]
    fn elevated_request_must_match_the_operation_confirmed_before_the_prompt() {
        let op = ElevatedOp::Create {
            parent_dir: PathBuf::from(r"C:\fixture"),
            name: "confirmed.txt".into(),
            directory: false,
            contents: Vec::new(),
        };
        let bytes = serde_json::to_vec(&op).unwrap();
        let digest = request_digest(&bytes);
        assert_eq!(approved_operation(&bytes, &digest), Ok(op));
        let mut changed = bytes;
        changed.push(b' ');
        assert!(approved_operation(&changed, &digest).is_err());
    }

    #[test]
    fn execute_op_copy_move_rename_create_work_in_isolated_temp() {
        let root = std::env::temp_dir().join(format!("fm-elev-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src_dir = root.join("src");
        let dst_dir = root.join("dst");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::create_dir_all(&dst_dir).unwrap();

        let create_out = execute_op(&ElevatedOp::Create {
            parent_dir: src_dir.clone(),
            name: "alpha.txt".into(),
            directory: false,
            contents: b"template content".to_vec(),
        });
        assert_eq!(create_out.succeeded, 1);
        assert!(create_out.failed.is_empty());
        assert!(src_dir.join("alpha.txt").exists());
        assert_eq!(std::fs::read(src_dir.join("alpha.txt")).unwrap(), b"template content");

        let rename_out = execute_op(&ElevatedOp::Rename {
            source: src_dir.join("alpha.txt"),
            new_name: "beta.txt".into(),
        });
        assert_eq!(rename_out.succeeded, 1);
        assert!(src_dir.join("beta.txt").exists());

        let copy_out = execute_op(&ElevatedOp::Copy {
            sources: vec![src_dir.join("beta.txt")],
            target_dir: dst_dir.clone(),
        });
        assert_eq!(copy_out.succeeded, 1);
        assert!(dst_dir.join("beta.txt").exists());

        let del_out = execute_op(&ElevatedOp::DeletePermanent {
            sources: vec![dst_dir.join("beta.txt")],
        });
        assert_eq!(del_out.succeeded, 1);
        assert!(!dst_dir.join("beta.txt").exists());

        let move_out = execute_op(&ElevatedOp::Move {
            sources: vec![src_dir.join("beta.txt")],
            target_dir: dst_dir.clone(),
        });
        assert_eq!(move_out.succeeded, 1);
        assert!(!src_dir.join("beta.txt").exists());
        assert!(dst_dir.join("beta.txt").exists());

        let bad_name = execute_op(&ElevatedOp::Rename {
            source: dst_dir.join("beta.txt"),
            new_name: "..\\escape.txt".into(),
        });
        assert_eq!(bad_name.succeeded, 0);
        assert_eq!(bad_name.failed.len(), 1);

        let _ = std::fs::remove_dir_all(&root);
    }
}
