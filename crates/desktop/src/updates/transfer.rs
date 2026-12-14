use super::{Owner, mirrors, release::{self, Available}, windows_proxy};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::windows::{fs::{MetadataExt, OpenOptionsExt}, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, atomic::{AtomicU64, Ordering}},
};

#[link(name = "kernel32")]
unsafe extern "system" { fn GetSystemDirectoryW(out: *mut u16, size: u32) -> u32; }
#[link(name = "bcrypt")]
unsafe extern "system" { fn BCryptGenRandom(algorithm: *mut std::ffi::c_void, bytes: *mut u8, length: u32, flags: u32) -> i32; }

fn stage_id() -> Result<String, String> {
    let mut id = [0; 16];
    if unsafe { BCryptGenRandom(std::ptr::null_mut(), id.as_mut_ptr(), id.len() as u32, 2) } < 0 {
        return Err(fm_settings::localization::tr("无法创建更新暂存目录").into());
    }
    Ok(id.iter().map(|byte| format!("{byte:02x}")).collect())
}
fn fetch(url: &str, maximum: u64, connect: &str, timeout: &str, json: bool) -> Result<Child, String> {
    // Use the OS downloader with its normal TLS and proxy configuration. The
    // local curl profile is irrelevant to code downloads, so disable it.
    let mut system = [0u16; 32768];
    let len = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
    if len == 0 || len >= system.len() { return Err(fm_settings::localization::tr("系统下载组件不可用").into()); }
    use std::os::windows::ffi::OsStringExt;
    let curl = PathBuf::from(std::ffi::OsString::from_wide(&system[..len])).join("curl.exe");
    let mut command = Command::new(curl);
    command.args(["--disable", "--silent", "--show-error", "--fail",
        "--location", "--max-redirs", "4", "--proto", "=https", "--proto-redir", "=https",
        "--connect-timeout", connect, "--max-time", timeout, "--max-filesize", &maximum.to_string(),
        "--user-agent", "FilesMate-Rust-Update"]);
    if json { command.args(["--header", "Accept: application/vnd.github+json"]); }
    if timeout == "900" { command.args(["--speed-limit", "16384", "--speed-time", "20"]); }
    windows_proxy::apply(&mut command);
    command.arg(url).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
        .creation_flags(0x08000000).spawn().map_err(|_| fm_settings::localization::tr("无法启动系统下载组件").into())
}

fn manifest(url: &str, limit: u64, connect: &str, timeout: &str, github_api: bool) -> Result<Vec<u8>, String> {
    let mut child = fetch(url, limit, connect, timeout, github_api)?;
    let mut bytes = Vec::new();
    let result = child.stdout.take().unwrap().take(limit + 1).read_to_end(&mut bytes);
    if result.is_err() || bytes.len() as u64 > limit {
        let _ = child.kill();
        let _ = child.wait();
        return Err(fm_settings::localization::tr("读取发布信息失败").into());
    }
    if !child.wait().is_ok_and(|exit| exit.success()) { return Err(fm_settings::localization::tr("暂时无法连接更新源").into()); }
    Ok(bytes)
}

pub(super) fn check(current: &str) -> Result<Option<Available>, String> {
    check_using(current, manifest)
}

pub(super) fn check_using(current: &str,
    mut read: impl FnMut(&str, u64, &str, &str, bool) -> Result<Vec<u8>, String>,
) -> Result<Option<Available>, String> {
    release::version(current).ok_or(fm_settings::localization::tr("此版本未加入 Rust 测试版更新通道"))?;
    let origin = read(release::RELEASES, 2 * 1024 * 1024, "7", "12", true)
        .and_then(|bytes| release::select(&bytes, current).map_err(str::to_owned));
    let origin_error = match origin { Ok(result) => return Ok(result), Err(error) => error };
    let mut invalid = None;
    let mut signed_current = false;
    for prefix in mirrors::PREFIXES {
        let Ok(bytes) = read(&format!("{prefix}{}", mirrors::MANIFEST), mirrors::LIMIT, "5", "8", false) else {
            continue;
        };
        match mirrors::select(&bytes, current, Some(prefix)) {
            Ok(Some(result)) => return Ok(Some(result)),
            Ok(None) => signed_current = true,
            Err(error) => invalid = Some(error),
        }
    }
    if signed_current { return Ok(None); }
    Err(invalid.map_or_else(|| fm_settings::localization::format("{origin_error}，备用更新镜像暂时不可用", &[("origin_error", origin_error.to_string())]), str::to_owned))
}

pub(super) fn ensure_regular_path(path: &Path) -> Result<(), String> {
    if !path.is_absolute() { return Err(fm_settings::localization::tr("更新目录无效").into()); }
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(m) if m.file_attributes() & 0x400 != 0 => return Err(fm_settings::localization::tr("更新目录包含重解析点").into()),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct Request<'a> {
    schema: u8,
    client_pid: u32,
    product: &'static str,
    from_version: &'a str,
    to_version: &'a str,
    target: &'a Path,
    setup_sha256: &'a str,
    notes: &'a str,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Receipt {
    pub from_version: String,
    pub to_version: String,
    pub notes: String,
}

pub(super) fn receipt(root: &Path) -> Option<(Receipt, bool)> {
    for (name, fresh) in [("applied.json", true), ("applied-seen.json", false)] {
        let path = root.join(name);
        if ensure_regular_path(&path).is_err() { continue; }
        let Ok(file) = File::open(path) else { continue; };
        let mut bytes = Vec::new();
        if file.take(32769).read_to_end(&mut bytes).is_err() || bytes.len() > 32768 { continue; }
        let Ok(receipt) = serde_json::from_slice::<Receipt>(&bytes) else { continue; };
        if receipt.to_version == crate::diagnostics::VERSION
            && release::version(&receipt.from_version).zip(release::version(&receipt.to_version))
                .is_some_and(|(old, new)| old < new) {
            return Some((receipt, fresh));
        }
    }
    None
}

pub(super) fn ack_receipt(root: &Path) {
    let pending = root.join("applied.json");
    let seen = root.join("applied-seen.json");
    if ensure_regular_path(&pending).is_ok() && ensure_regular_path(&seen).is_ok() {
        let _ = fs::rename(pending, seen);
    }
}

#[derive(Clone)]
pub(super) struct Downloaded {
    pub available: Available,
    installer: PathBuf,
    request: PathBuf,
}

impl Downloaded {
    fn stage(&self) -> &Path { self.request.parent().unwrap() }

    pub(super) fn ready_to_close(&self) -> bool {
        self.stage().join("ready").is_file()
    }

    fn signal(&self, signal: &str) -> Result<(), String> {
        let path = self.stage().join(signal);
        ensure_regular_path(&path)?;
        OpenOptions::new().create_new(true).write(true).open(path).map(|_| ())
            .or_else(|e| if e.kind() == std::io::ErrorKind::AlreadyExists { Ok(()) } else { Err(e) })
            .map_err(|e| e.to_string())
    }

    pub(super) fn allow_close(&self) -> Result<(), String> { self.signal("proceed") }
    pub(super) fn cancel_close(&self) -> Result<(), String> { self.signal("cancel") }

    pub(super) fn reset_handshake(&self) -> Self {
        for name in ["ready", "proceed", "cancel"] { let _ = fs::remove_file(self.stage().join(name)); }
        self.clone()
    }

    pub(super) fn clean(&self) {
        if ensure_regular_path(self.stage()).is_err() { return; }
        for name in ["ready", "proceed", "cancel", "request.json", "payload.part", "setup.exe"] {
            let _ = fs::remove_file(self.stage().join(name));
        }
        let _ = fs::remove_dir(self.stage());
    }

    pub(super) fn launch(&self) -> Result<Child, String> {
        ensure_regular_path(&self.installer)?;
        let file = OpenOptions::new().read(true).share_mode(1).open(&self.installer).map_err(|e| e.to_string())?;
        let mut reader = std::io::BufReader::new(&file);
        let mut hash = Sha256::new();
        if std::io::copy(&mut reader, &mut hash_writer(&mut hash)).is_err()
            || format!("{:x}", hash.finalize()) != self.available.sha {
            return Err(fm_settings::localization::tr("安装启动前的校验失败，请重新下载").into());
        }
        // Keeping the read-only handle open prevents replacement up to CreateProcess.
        let child = Command::new(&self.installer).arg("--filesmate-update").arg(&self.request)
            .current_dir(self.installer.parent().unwrap())
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .creation_flags(0x08000000).spawn().map_err(|e| fm_settings::localization::format("无法启动更新安装器：{e}", &[("e", e.to_string())]));
        drop(file);
        child
    }
}

struct HashWriter<'a>(&'a mut Sha256);
impl Write for HashWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> { self.0.update(bytes); Ok(bytes.len()) }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}
fn hash_writer(hash: &mut Sha256) -> HashWriter<'_> { HashWriter(hash) }

fn download_from(url: &str, partial: &Path, available: &Available, progress: &AtomicU64) -> Result<(), String> {
    let mut file = OpenOptions::new().create_new(true).write(true).open(partial).map_err(|e| e.to_string())?;
    let mut child = fetch(url, available.bytes, "7", "900", false)?;
    let mut source = child.stdout.take().unwrap();
    let mut hash = Sha256::new();
    let stream = (|| {
        let mut chunk = [0; 65536];
        let mut total = 0;
        loop {
            let n = source.read(&mut chunk).map_err(|_| fm_settings::localization::tr("下载中断，请重试"))?;
            if n == 0 { break; }
            total += n as u64;
            if total > available.bytes { return Err(fm_settings::localization::tr("下载超出发布记录中的大小")); }
            file.write_all(&chunk[..n]).map_err(|_| fm_settings::localization::tr("安装包写入失败"))?;
            hash.update(&chunk[..n]);
            progress.store(total, Ordering::Release);
        }
        Ok(total)
    })();
    drop(source);
    if stream.is_err() { let _ = child.kill(); }
    let completed = child.wait().is_ok_and(|exit| exit.success());
    if stream? != available.bytes || !completed || format!("{:x}", hash.finalize()) != available.sha {
        return Err(fm_settings::localization::tr("下载的安装包未通过校验").into());
    }
    file.sync_all().map_err(|e| e.to_string())
}

fn download_verified(partial: &Path, available: &Available, progress: &AtomicU64) -> Result<(), String> {
    let mut last_error = String::new();
    for url in mirrors::downloads(available) {
        progress.store(0, Ordering::Release);
        match download_from(&url, partial, available, progress) {
            Ok(()) => return Ok(()),
            Err(error) => last_error = error,
        }
        match fs::remove_file(partial) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Err(fm_settings::localization::format("更新源及备用镜像都未提供可用安装包：{last_error}", &[("last_error", last_error.to_string())]))
}

pub(super) fn download(owner: Owner, available: Available, progress: Arc<AtomicU64>) -> Result<Downloaded, String> {
    ensure_regular_path(&owner.updates)?;
    fs::create_dir_all(&owner.updates).map_err(|e| fm_settings::localization::format("无法准备更新目录：{e}", &[("e", e.to_string())]))?;
    ensure_regular_path(&owner.updates)?;
    let stage = owner.updates.join(format!("stage-{}", stage_id()?));
    fs::create_dir(&stage).map_err(|e| e.to_string())?;
    let partial = stage.join("payload.part");
    let installer = stage.join("setup.exe");
    let request = stage.join("request.json");
    let result = (|| {
        download_verified(&partial, &available, &progress)?;
        fs::rename(&partial, &installer).map_err(|e| e.to_string())?;
        let mut file = OpenOptions::new().create_new(true).write(true).open(&request).map_err(|e| e.to_string())?;
        serde_json::to_writer(&mut file, &Request {
            schema: 1, client_pid: std::process::id(), product: super::PRODUCT, from_version: crate::diagnostics::VERSION,
            to_version: &available.version, target: &owner.target, setup_sha256: &available.sha, notes: &available.notes,
        }).map_err(|_| fm_settings::localization::tr("无法保存更新请求"))?;
        file.sync_all().map_err(|e| e.to_string())?;
        Ok(Downloaded { available, installer: installer.clone(), request: request.clone() })
    })();
    if result.is_err() {
        for file in [&partial, &installer, &request] { let _ = fs::remove_file(file); }
        let _ = fs::remove_dir(&stage);
    }
    result
}
