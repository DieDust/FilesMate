//! Plan a remote selection and publish completed copies in the captured local folder.
use super::{RemoteSource, TransferHandle};
use crate::{sanitize, types::RemoteEntry};
use fm_contracts::{Cancel, LocatedFile};
use std::{collections::{HashSet, VecDeque}, fs, path::{Path, PathBuf}};

pub(super) struct Plan {
    target: LocatedFile,
    staging: tempfile::TempDir,
    top_names: Vec<String>,
    pub files: Vec<(String, PathBuf)>,
    pub total_bytes: u64,
}

impl Plan {
    pub fn verify_target(&self) -> Result<(), String> {
        verify_target(&self.target)
    }

    pub fn publish(self, cancel: &Cancel) -> Result<Vec<PathBuf>, String> {
        check_cancel(cancel)?;
        let mut result = Vec::with_capacity(self.top_names.len());
        for name in &self.top_names {
            self.verify_target()?;
            let output = sanitize::unique_destination_path(&self.target.path, Path::new(name))?;
            publish_no_replace(&self.staging.path().join(name), &output)
                .map_err(|error| format!("无法将 {name} 保存到所选文件夹：{error}"))?;
            result.push(output);
        }
        Ok(result)
    }
}

pub(super) async fn prepare(
    service: &TransferHandle,
    source: &RemoteSource,
    root_id: &str,
    entries: Vec<RemoteEntry>,
    target: LocatedFile,
    cancel: &Cancel,
) -> Result<Plan, String> {
    if entries.is_empty() {
        return Err("没有要复制的远端项目".into());
    }
    verify_target(&target)?;
    let staging = tempfile::Builder::new().prefix(".filesmate-rx-").tempdir_in(&target.path)
        .map_err(|error| format!("无法在目标文件夹暂存文件：{error}"))?;
    let mut plan = Plan { target, staging, top_names: Vec::new(), files: Vec::new(), total_bytes: 0 };
    let mut directories = VecDeque::new();
    let mut captured = HashSet::new();
    for entry in entries {
        let name = leaf(&entry.rel_path)?;
        let relative = PathBuf::from(&name);
        plan.top_names.push(name);
        queue_entry(&mut plan, &mut directories, &mut captured, entry, relative)?;
    }
    while let Some((remote_dir, relative)) = directories.pop_front() {
        check_cancel(cancel)?;
        plan.verify_target()?;
        let children = service.remote_list_dir(source.clone(), root_id.to_owned(), remote_dir.clone())
            .await.map_err(|_| "远端目录读取中断".to_owned())??;
        let prefix = format!("{remote_dir}/");
        for entry in children {
            let child = entry.rel_path.strip_prefix(&prefix)
                .filter(|child| !child.contains('/'))
                .ok_or_else(|| "远端返回了共享文件夹以外的项目".to_owned())?;
            let child_path = relative.join(sanitize::validate_single_name(child)?);
            queue_entry(&mut plan, &mut directories, &mut captured, entry, child_path)?;
        }
    }
    Ok(plan)
}

fn queue_entry(
    plan: &mut Plan,
    directories: &mut VecDeque<(String, PathBuf)>,
    captured: &mut HashSet<String>,
    entry: RemoteEntry,
    relative: PathBuf,
) -> Result<(), String> {
    // A finite manifest also bounds traversal through a server-side directory alias.
    if captured.len() >= 100_000 || relative.components().count() > 128 {
        return Err("远端选择包含过多项目或目录层级过深".into());
    }
    if !captured.insert(sanitize::normalize_compare_key(&relative)) {
        return Err("远端返回了重复路径".into());
    }
    if entry.is_dir {
        fs::create_dir(plan.staging.path().join(&relative)).map_err(|error| error.to_string())?;
        directories.push_back((entry.rel_path, relative));
    } else {
        plan.total_bytes = plan.total_bytes.saturating_add(entry.size);
        let directory = plan.staging.path().join(relative.parent().unwrap_or(Path::new("")));
        plan.files.push((entry.rel_path, directory));
    }
    Ok(())
}

fn leaf(relative: &str) -> Result<String, String> {
    sanitize::sanitize_relative_path(relative)?;
    sanitize::validate_single_name(relative.rsplit('/').next().unwrap_or(relative))
}

fn verify_target(target: &LocatedFile) -> Result<(), String> {
    match fm_platform_windows::inspect(&target.path) {
        Ok(entry) if entry.file.id == target.id && entry.is_dir && !entry.is_link => Ok(()),
        _ => Err("所选本地文件夹已变化，复制已停止".into()),
    }
}

fn check_cancel(cancel: &Cancel) -> Result<(), String> {
    if cancel.is_cancelled() { Err("已取消下载".into()) } else { Ok(()) }
}

#[cfg(windows)]
fn publish_no_replace(source: &Path, target: &Path) -> std::io::Result<()> {
    fm_platform_windows::publish_no_replace(source, target)
}

#[cfg(not(windows))]
fn publish_no_replace(source: &Path, target: &Path) -> std::io::Result<()> {
    if target.try_exists()? {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(source, target)
}
