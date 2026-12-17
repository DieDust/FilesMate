//! One complete manifest for Web Drop, LocalSend and remote uploads.
//! Never publish a partial traversal, or follow a junction out of the selection.
use fm_settings::localization::{format as message, tr};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, Metadata},
    path::{Path, PathBuf},
};

pub(crate) fn read_error(path: &Path, reason: impl std::fmt::Display) -> String {
    message(
        "无法读取 {path}（{reason}）",
        &[
            ("path", path.display().to_string()),
            ("reason", reason.to_string()),
        ],
    )
}

pub(crate) fn link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn name(path: &Path) -> Result<String, String> {
    let Some(os) = path.file_name() else {
        return Ok("Folder".into());
    };
    let Some(s) = os.to_str() else {
        return Err(read_error(path, tr("文件名无效")));
    };
    if s.contains(['/', '\\']) || s == "." || s == ".." || s.chars().any(char::is_control) {
        return Err(read_error(path, tr("文件名无效")));
    }
    Ok(s.to_owned())
}

pub(crate) fn numbered(leaf: &str, directory: bool, n: usize) -> String {
    if !directory
        && let Some((stem, ext)) = leaf.rsplit_once('.')
        && !stem.is_empty()
    {
        return format!("{stem} ({n}).{ext}");
    }
    format!("{leaf} ({n})")
}

fn unique(
    leaf: String,
    directory: bool,
    used: &mut HashSet<String>,
    next: &mut HashMap<String, usize>,
) -> String {
    let key = leaf.to_lowercase();
    if used.insert(key.clone()) {
        return leaf;
    }
    let index = next.entry(key).or_insert(2);
    loop {
        let choice = numbered(&leaf, directory, *index);
        *index += 1;
        if used.insert(choice.to_lowercase()) {
            return choice;
        }
    }
}

fn check(path: &Path, meta: &Metadata) -> Result<(), String> {
    if link(meta) || !(meta.is_file() || meta.is_dir()) {
        return Err(read_error(path, tr("请排除链接或特殊文件后重试")));
    }
    Ok(())
}

pub(crate) fn walk(
    inputs: &[PathBuf],
    web: bool,
    mut visit: impl FnMut(PathBuf, String, Metadata) -> Result<(), String>,
) -> Result<(), String> {
    // Drop repeated roots and parent + child overlaps independently of input order.
    let mut sources = Vec::new();
    let mut roots = HashSet::new();
    for input in inputs {
        let path = std::path::absolute(input).map_err(|e| read_error(input, e))?;
        if roots.insert(path.clone()) {
            let meta = fs::symlink_metadata(&path).map_err(|e| read_error(&path, e))?;
            check(&path, &meta)?;
            sources.push((path, meta));
        }
    }
    let mut stack = Vec::new();
    let mut used = HashSet::new();
    let mut next = HashMap::new();
    for (path, meta) in sources {
        if path.ancestors().skip(1).any(|p| roots.contains(p)) {
            continue;
        }
        let leaf = unique(name(&path)?, meta.is_dir(), &mut used, &mut next);
        stack.push((path, leaf, meta));
    }
    stack.reverse();
    let mut count = 0;
    while let Some((path, rel, meta)) = stack.pop() {
        if meta.is_file() {
            visit(path, rel, meta)?;
            count += 1;
            continue;
        }
        let mut children = Vec::new();
        for entry in fs::read_dir(&path).map_err(|e| read_error(&path, e))? {
            let entry = entry.map_err(|e| read_error(&path, e))?;
            let child = entry.path();
            let leaf = name(&child)?;
            let meta = entry.metadata().map_err(|e| read_error(&child, e))?;
            check(&child, &meta)?;
            let key = leaf.to_lowercase();
            if web
                && meta.is_file()
                && matches!(key.as_str(), "desktop.ini" | "thumbs.db" | ".ds_store")
            {
                continue;
            }
            children.push((key, child, leaf, meta));
        }
        children.sort_unstable_by(|a, b| (&a.0, &a.2).cmp(&(&b.0, &b.2)));
        used.clear();
        next.clear();
        let start = stack.len();
        for (_, child, leaf, meta) in children {
            let leaf = unique(leaf, meta.is_dir(), &mut used, &mut next);
            stack.push((child, format!("{rel}/{leaf}"), meta));
        }
        stack[start..].reverse();
    }
    if count == 0 && !inputs.is_empty() {
        return Err(tr("所选位置没有可发送的文件").into());
    }
    Ok(())
}

pub(crate) fn candidate(leaf: &str, index: usize) -> String {
    if index == 1 {
        return leaf.to_owned();
    }
    let (stem, ext) = leaf
        .rsplit_once('.')
        .filter(|(s, _)| !s.is_empty())
        .map_or((leaf, ""), |(s, _)| (s, &leaf[s.len()..]));
    if let Some((base, num)) = stem.strip_suffix(')').and_then(|s| s.rsplit_once(" ("))
        && let Ok(n) = num.parse::<usize>()
        && n >= 2
        && let Some(next) = n.checked_add(index - 1)
    {
        return format!("{base} ({next}){ext}");
    }
    numbered(leaf, false, index)
}
pub(crate) fn upload_error(name: &str, detail: impl std::fmt::Display) -> String {
    message(
        "上传 {path} 失败（{reason}）",
        &[("path", name.into()), ("reason", detail.to_string())],
    )
}
