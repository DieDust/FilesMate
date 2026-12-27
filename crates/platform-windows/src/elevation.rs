//! On-demand Windows UAC elevation:
//! - Detect whether the current process holds an elevated Administrator token.
//! - Relaunch FilesMate as Administrator on explicit user request (`runas`).
//! - Execute one-shot elevated file operations via `--elevated-file-op` after
//!   a normal-token operation fails with `Access Denied`, without running the
//!   main UI process elevated by default.

use fm_contracts::{LocatedFile, OperationKind};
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
        Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, HWND, WAIT_OBJECT_0},
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT},
        System::Threading::{
            GetCurrentProcess, GetExitCodeProcess, OpenProcess, OpenProcessToken, PROCESS_SYNCHRONIZE,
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
        sources: Vec<LocatedFile>,
        target_dir: LocatedFile,
    },
    Move {
        sources: Vec<LocatedFile>,
        target_dir: LocatedFile,
    },
    Recycle {
        // Keep the pre-prompt identities in the digest-bound request.
        sources: Vec<LocatedFile>,
    },
    DeletePermanent {
        sources: Vec<LocatedFile>,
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

    pub fn batch(&self) -> Option<&[LocatedFile]> {
        match self {
            Self::Copy { sources, .. } | Self::Move { sources, .. }
            | Self::Recycle { sources } | Self::DeletePermanent { sources } => Some(sources),
            Self::Rename { .. } | Self::Create { .. } => None,
        }
    }

    /// No filesystem calls here. The UI must not probe disks or network shares.
    pub fn valid_capture(&self) -> bool {
        use std::path::{Component, Prefix};
        fn captured(file: &LocatedFile) -> bool {
            let path = &file.path;
            file.id.volume != 0 && file.id.object != 0 && path.is_absolute()
                && path.to_str().is_some_and(|name| !name.contains('\0'))
                && !path.components().any(|c| c == Component::ParentDir)
                && matches!(path.components().next(), Some(Component::Prefix(p))
                    if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        }
        let Some(items) = self.batch() else { return true; };
        if items.is_empty() || items.len() > fm_contracts::DIRECTORY_OPERATION_LIMIT {
            return false;
        }
        let mut ids = std::collections::HashSet::new();
        let mut paths = std::collections::HashSet::new();
        for f in items {
            if !captured(f) || f.path.file_name().is_none() || !ids.insert(f.id)
                || !paths.insert(&f.path) {
                return false;
            }
        }
        match self {
            Self::Copy { target_dir, .. } | Self::Move { target_dir, .. } =>
                captured(target_dir) && !ids.contains(&target_dir.id),
            _ => true,
        }
    }

    /// Called off the UI thread on both sides of the single UAC prompt.
    fn local_batch(&self) -> bool {
        self.valid_capture() && self.batch().is_none_or(|items| items.iter().all(|f|
            crate::source_snapshot::local_fixed_path(&f.path))) && match self {
            Self::Copy { target_dir, .. } | Self::Move { target_dir, .. } =>
                crate::source_snapshot::local_fixed_path(&target_dir.path),
            _ => true,
        }
    }

    // Avoid asking for consent for a stale selection. Permission errors are
    // expected here. The worker checks all identities again after approval.
    fn ready_for_prompt(&self) -> bool {
        fn unchanged(f: &LocatedFile) -> bool {
            match crate::locate(&f.path) {
                Ok(now) => now.id == f.id,
                Err(err) => err.kind() == std::io::ErrorKind::PermissionDenied,
            }
        }
        self.local_batch() && self.batch().is_none_or(|items| items.iter().all(unchanged))
            && match self {
                Self::Copy { target_dir, .. } | Self::Move { target_dir, .. } => unchanged(target_dir),
                _ => true,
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
                target_dir.path.display().to_string()
            }
            Self::Recycle { sources } | Self::DeletePermanent { sources } => sources.first()
                .map(|file| file.path.display().to_string()).unwrap_or_default(),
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
                out.push(target_dir.path.clone());
                for file in sources {
                    if let Some(name) = file.path.file_name() {
                        out.push(target_dir.path.join(name));
                    }
                    if let Some(parent) = file.path.parent() {
                        out.push(parent.to_path_buf());
                    }
                    out.push(file.path.clone());
                }
            }
            Self::Recycle { sources } | Self::DeletePermanent { sources } => {
                for file in sources {
                    if let Some(parent) = file.path.parent() {
                        out.push(parent.to_path_buf());
                    }
                    out.push(file.path.clone());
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

// A normal process exit (including zero) is never a file receipt. Only the
// one-shot worker returns this acknowledgement after verifying every item.
// Unlike a file under TEMP, its exit status crosses the token boundary even
// when the caller cannot read a receipt created by the elevated account.
const VERIFIED_BATCH: i32 = 0x464d4254;

#[derive(Serialize, Deserialize)]
struct HelperReceipt {
    request: String,
    outcome: ElevatedOutcome,
}

fn worker_result(
    op: &ElevatedOp, digest: &str, exit: Option<u32>, receipt: Option<&[u8]>,
) -> Result<ElevatedOutcome, String> {
    if exit == Some(VERIFIED_BATCH as u32)
        && let Some(sources) = op.batch()
        && !sources.is_empty()
    {
        return Ok(ElevatedOutcome { succeeded: sources.len(), failed: vec![] });
    }
    let entry = receipt.and_then(|bytes| serde_json::from_slice::<HelperReceipt>(bytes).ok())
        .filter(|entry| entry.request == digest && match exit {
            None => true,
            Some(0) => entry.outcome.failed.is_empty(),
            Some(1) => !entry.outcome.failed.is_empty(),
            _ => false,
        })
        .ok_or("operation.permission.unconfirmed")?;
    Ok(entry.outcome)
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
    if !op.ready_for_prompt() {
        return Err("operation.permission.unavailable".into());
    }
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
    let digest = request_digest(&bytes);
    let params = format!(
        "--elevated-file-op {} {}",
        quote_arg(&op_path.to_string_lossy()),
        digest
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
    // A large copy can legitimately outlive a UI timeout. Do not discard its
    // receipt, unlock a second writer, or ask again while the helper is alive.
    if proc_handle.is_invalid() {
        return Err("operation.permission.unconfirmed".into());
    }
    let status = unsafe { WaitForSingleObject(proc_handle, u32::MAX) };
    let mut code = 0;
    let exit = unsafe { GetExitCodeProcess(proc_handle, &mut code) }.ok().map(|_| code);
    let _ = unsafe { CloseHandle(proc_handle) };
    if status != WAIT_OBJECT_0 {
        return Err("operation.permission.unconfirmed".into());
    }
    let receipt = read_exchange_file(&out_path).ok();
    worker_result(op, &digest, exit, receipt.as_deref())
}

/// Early CLI entry point for `--elevated-file-op <op_path> <request_sha256>`.
pub fn run_helper_if_requested(transfer: TransferExecutor) -> Option<i32> {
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
    Some(execute_helper(path, digest, transfer))
}

// The application passes the ordinary verified transfer coordinator. Keeping
// the dependency in this direction avoids a separate path-only copy engine.
pub type TransferExecutor = fn(OperationKind, &[LocatedFile], &LocatedFile) -> ElevatedOutcome;

fn execute_helper(op_path: &Path, digest: &str, transfer: TransferExecutor) -> i32 {
    let Some(op) = read_exchange_file(op_path).ok()
        .and_then(|bytes| approved_operation(&bytes, digest).ok())
    else { return 2; };
    let outcome = dispatch_authorized(&op, transfer);
    let complete = outcome.failed.is_empty();
    let verified = complete && op.batch().is_some_and(|batch| {
        !batch.is_empty() && outcome.succeeded == batch.len()
    });
    let receipt = HelperReceipt { request: digest.to_owned(), outcome };
    let written = serde_json::to_vec(&receipt).ok().is_some_and(|bytes|
        write_exchange_file(&op_path.with_extension("receipt"), &bytes).is_ok());
    if verified { VERIFIED_BATCH } else if !written { 2 } else if complete { 0 } else { 1 }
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

// Keep the selected parent and its ancestors stable through a destructive
// call. Never follow a replacement junction on the way to a protected item.
fn delete_parents(file: &LocatedFile) -> Option<Vec<std::fs::File>> {
    let mut chain = Vec::new();
    let parent = file.path.parent()?;
    for path in parent.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if chain.len() >= 64 { return None; }
        let lease = crate::directory_lease(path).ok()?;
        if std::fs::symlink_metadata(path).ok()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return None;
        }
        chain.push(lease);
    }
    crate::verify(file).ok()?;
    Some(chain)
}

fn permanently_delete(file: &LocatedFile) -> bool {
    let Some(_parents) = delete_parents(file) else { return false; };
    if !std::fs::symlink_metadata(&file.path).is_ok_and(|meta|
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0) {
        return false;
    }
    crate::mutations::delete_permanently(file, &fm_contracts::Cancel::default()).is_ok()
        && matches!(std::fs::symlink_metadata(&file.path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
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
    let _parents = delete_parents(file)?;
    let item = crate::mutations::recycle(file, &fm_contracts::Cancel::default()).ok()?;
    (item.file.id == file.id && crate::verify(&item.file).is_ok()
        && matches!(std::fs::symlink_metadata(&file.path), Err(e) if e.kind() == std::io::ErrorKind::NotFound))
        .then_some(item)
}

/// Execute exactly one confirmed request. A failed operation never re-enters UAC.
pub fn dispatch_authorized(op: &ElevatedOp, transfer: TransferExecutor) -> ElevatedOutcome {
    let mut out = ElevatedOutcome::default();
    if !op.local_batch() {
        out.failed.push("operation.permission.unavailable".into());
        return out;
    }
    match op {
        ElevatedOp::Copy { sources, target_dir } => return transfer(OperationKind::Copy, sources, target_dir),
        ElevatedOp::Move { sources, target_dir } => return transfer(OperationKind::Move, sources, target_dir),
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
            for file in sources {
                if permanently_delete(file) {
                    out.succeeded += 1;
                } else {
                    out.failed.push(file.path.display().to_string());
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
    fn permission_retry_worker_can_confirm_success_if_it_cannot_write_the_receipt() {
        let root=std::env::temp_dir().join(format!("fm-ack-{}",std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let req=root.join("job.json");
        let receipt=req.with_extension("receipt");
        let path=root.join("owned-file.txt");
        std::fs::write(&path,b"only this fixture").unwrap();
        let op=ElevatedOp::DeletePermanent {sources:vec![crate::locate(&path).unwrap()]};
        let bytes=serde_json::to_vec(&op).unwrap();
        let digest=request_digest(&bytes);
        write_exchange_file(&req,&bytes).unwrap();
        write_exchange_file(&receipt,b"preexisting").unwrap();
        let code=execute_helper(&req,&digest,|_,_,_|panic!());
        assert!(!path.exists());
        assert_eq!(std::fs::read(&receipt).unwrap(),b"preexisting");
        assert_eq!(worker_result(&op,&digest,Some(code as u32),None).unwrap().succeeded,1);
        std::fs::remove_file(receipt).unwrap();
        std::fs::remove_file(req).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn permission_retry_worker_acknowledgement_is_not_an_ordinary_exit() {
        let source = LocatedFile { path: r"C:\sample.txt".into(), id: fm_contracts::FileId { volume: 1, object: 2 } };
        let op = ElevatedOp::Recycle { sources: vec![source] };
        for code in [None, Some(0), Some(1), Some(2), Some(0xc0000005)] {
            assert!(worker_result(&op, "request", code, None).is_err());
        }
        let confirmed = worker_result(&op, "request", Some(VERIFIED_BATCH as u32), None).unwrap();
        assert_eq!(confirmed.succeeded, 1);
        assert!(confirmed.failed.is_empty());
        let record = serde_json::to_vec(&HelperReceipt { request: "request".into(), outcome: confirmed }).unwrap();
        assert!(worker_result(&op, "other", None, Some(&record)).is_err());
        assert!(worker_result(&op, "request", Some(1), Some(&record)).is_err());
        assert_eq!(worker_result(&op, "request", None, Some(&record)).unwrap().succeeded, 1);
    }

    #[test]
    fn permission_retry_batch_requires_bound_local_identities() {
        let file = LocatedFile { path: r"C:\file".into(), id: fm_contracts::FileId { volume: 1, object: 2 } };
        let bad = |paths| !ElevatedOp::DeletePermanent { sources: paths }.valid_capture();
        assert!(bad(vec![]));
        assert!(bad(vec![file.clone(), file.clone()]));
        for path in [r"C:\", r"\\server\share\x", r"..\file", r"C:\one\..\file"] {
            assert!(bad(vec![LocatedFile { path: path.into(), ..file.clone() }]));
        }
        let op = ElevatedOp::Move {
            sources: vec![file.clone()],
            target_dir: LocatedFile { path: r"D:\".into(), id: fm_contracts::FileId { volume: 3, object: 4 } },
        };
        assert!(op.valid_capture());
        let approved = request_digest(&serde_json::to_vec(&op).unwrap());
        let mut changed = op;
        if let ElevatedOp::Move { target_dir, .. } = &mut changed { target_dir.id.object += 1; }
        assert!(approved_operation(&serde_json::to_vec(&changed).unwrap(), &approved).is_err());
    }

    fn execute_op(op: &ElevatedOp) -> ElevatedOutcome {
        dispatch_authorized(op, |_,_,_| panic!("transfers must use the verified coordinator"))
    }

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
        assert!(request.ready_for_prompt());
        assert_eq!(request.affected_paths(), [root.clone(), path.clone()]);
        std::fs::rename(&path, &original).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        assert!(!request.ready_for_prompt());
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
    fn execute_op_rename_create_delete_work_in_isolated_temp() {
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

        let approved = crate::locate(&src_dir.join("beta.txt")).unwrap();
        let request = ElevatedOp::DeletePermanent { sources: vec![approved.clone()] };
        let moved = dst_dir.join("beta.txt");
        std::fs::rename(&approved.path, &moved).unwrap();
        std::fs::write(&approved.path, "replacement").unwrap();
        assert_eq!(execute_op(&request).succeeded, 0);
        assert_eq!(std::fs::read(&approved.path).unwrap(), b"replacement");
        let captured = crate::locate(&moved).unwrap();
        let del_out = execute_op(&ElevatedOp::DeletePermanent { sources: vec![captured] });
        assert_eq!(del_out.succeeded, 1);
        assert!(!moved.exists());

        let bad_name = execute_op(&ElevatedOp::Rename {
            source: dst_dir.join("beta.txt"),
            new_name: "..\\escape.txt".into(),
        });
        assert_eq!(bad_name.succeeded, 0);
        assert_eq!(bad_name.failed.len(), 1);

        let _ = std::fs::remove_dir_all(&root);
    }
}
