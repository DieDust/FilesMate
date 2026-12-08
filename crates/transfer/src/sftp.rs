//! SFTP Remote Bridge leveraging Windows built-in OpenSSH (`sftp.exe`).
//! Supports key-based / ssh-agent authentication without bundling a separate SSH stack.

use crate::{
    sanitize::{unique_destination_path, validate_single_name},
    types::{RemoteEntry, SftpEndpoint},
};
use std::path::{Path, PathBuf};
use tokio::process::Command;

fn sftp_binary() -> PathBuf {
    let sys = PathBuf::from(r"C:\Windows\System32\OpenSSH\sftp.exe");
    if sys.is_file() {
        sys
    } else {
        PathBuf::from("sftp")
    }
}

async fn run_sftp_batch(endpoint: &SftpEndpoint, commands: &str) -> Result<String, String> {
    let mut cmd = Command::new(sftp_binary());
    cmd.arg("-b")
        .arg("-")
        .arg("-P")
        .arg(endpoint.port.to_string())
        .arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg("ConnectTimeout=10")
        .arg("-o")
        .arg("StrictHostKeyChecking=accept-new");
    if let Some(key) = &endpoint.identity_file
        && key.is_file()
    {
        cmd.arg("-i").arg(key);
    }
    let target = if endpoint.username.is_empty() {
        endpoint.host.clone()
    } else {
        format!("{}@{}", endpoint.username, endpoint.host)
    };
    cmd.arg(target)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("无法启动 OpenSSH sftp 客户端: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        use tokio::io::AsyncWriteExt;
        let _ = stdin.write_all(commands.as_bytes()).await;
    }
    let output = child
        .wait_with_output()
        .await
        .map_err(|e| format!("SFTP 执行失败: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("SFTP 操作失败 (退出码 {:?})", output.status.code())
        } else {
            format!("SFTP 错误: {stderr}")
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn quote_sftp(path: &str) -> String {
    format!("\"{}\"", path.replace('"', "\\\""))
}

fn join_sftp_path(endpoint: &SftpEndpoint, rel_path: &str) -> String {
    let base = endpoint.default_remote_dir.trim().trim_end_matches('/');
    let rel = rel_path.trim().trim_matches('/');
    match (base.is_empty(), rel.is_empty()) {
        (true, true) => ".".to_owned(),
        (true, false) => rel.to_owned(),
        (false, true) => base.to_owned(),
        (false, false) => format!("{base}/{rel}"),
    }
}

pub async fn list_dir(endpoint: &SftpEndpoint, rel_path: &str) -> Result<Vec<RemoteEntry>, String> {
    let target = join_sftp_path(endpoint, rel_path);
    let out = run_sftp_batch(endpoint, &format!("ls -l {}\n", quote_sftp(&target))).await?;
    let mut entries = Vec::new();
    let rel_prefix = rel_path.trim().trim_matches('/');
    for line in out.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("sftp>")
            || trimmed.starts_with("total ")
            || trimmed.len() < 10
        {
            continue;
        }
        let first = trimmed.as_bytes()[0];
        if !matches!(first, b'd' | b'-' | b'l') {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() < 9 {
            continue;
        }
        let is_dir = first == b'd';
        let size = parts[4].parse::<u64>().unwrap_or(0);
        let name = parts[8..].join(" ");
        if name == "." || name == ".." {
            continue;
        }
        let entry_rel = if rel_prefix.is_empty() {
            name.clone()
        } else {
            format!("{rel_prefix}/{name}")
        };
        entries.push(RemoteEntry {
            name,
            rel_path: entry_rel,
            is_dir,
            size: if is_dir { 0 } else { size },
            modified_ms: 0,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

pub async fn mkdir(endpoint: &SftpEndpoint, rel_path: &str, name: &str) -> Result<(), String> {
    let clean = validate_single_name(name)?;
    let full = format!("{}/{}", join_sftp_path(endpoint, rel_path).trim_end_matches('/'), clean);
    run_sftp_batch(endpoint, &format!("mkdir {}\n", quote_sftp(&full))).await?;
    Ok(())
}

pub async fn rename(endpoint: &SftpEndpoint, rel_path: &str, new_name: &str) -> Result<(), String> {
    let clean = validate_single_name(new_name)?;
    let src = join_sftp_path(endpoint, rel_path);
    let parent = src.rsplit_once('/').map_or(".", |(p, _)| p);
    let dst = format!("{parent}/{clean}");
    run_sftp_batch(
        endpoint,
        &format!("rename {} {}\n", quote_sftp(&src), quote_sftp(&dst)),
    )
    .await?;
    Ok(())
}

pub async fn delete(endpoint: &SftpEndpoint, rel_path: &str, is_dir: bool) -> Result<(), String> {
    let target = join_sftp_path(endpoint, rel_path);
    let op = if is_dir { "rmdir" } else { "rm" };
    run_sftp_batch(endpoint, &format!("{op} {}\n", quote_sftp(&target))).await?;
    Ok(())
}

pub async fn download_file(
    endpoint: &SftpEndpoint,
    rel_path: &str,
    dest_dir: &Path,
) -> Result<PathBuf, String> {
    let src = join_sftp_path(endpoint, rel_path);
    let name = rel_path.trim_matches('/').rsplit('/').next().unwrap_or("file");
    let clean = validate_single_name(name)?;
    tokio::fs::create_dir_all(dest_dir)
        .await
        .map_err(|e| e.to_string())?;
    let dest = unique_destination_path(dest_dir, Path::new(&clean))?;
    run_sftp_batch(
        endpoint,
        &format!(
            "get {} {}\n",
            quote_sftp(&src),
            quote_sftp(&dest.to_string_lossy())
        ),
    )
    .await?;
    Ok(dest)
}

pub async fn upload_file(
    endpoint: &SftpEndpoint,
    dest_rel_dir: &str,
    local_path: &Path,
) -> Result<(), String> {
    let name = local_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "无效文件名".to_owned())?;
    let clean = validate_single_name(name)?;
    let dst = format!(
        "{}/{}",
        join_sftp_path(endpoint, dest_rel_dir).trim_end_matches('/'),
        clean
    );
    run_sftp_batch(
        endpoint,
        &format!(
            "put {} {}\n",
            quote_sftp(&local_path.to_string_lossy()),
            quote_sftp(&dst)
        ),
    )
    .await?;
    Ok(())
}
