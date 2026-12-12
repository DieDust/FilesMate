//! Immutable private view snapshots. Settings references publish them; indexes are not copied.
use fm_contracts::{VIEW_MEMORY_BYTES, ViewMemory};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const REPOSITORY_BYTES: u64 = 64 * 1024 * 1024;
const REPOSITORY_FILES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewReference {
    pub key: Option<String>,
    #[serde(default)]
    pub notice: Option<String>,
}
impl ViewReference {
    pub fn validate(&self) -> Result<(), String> {
        if self.key.as_ref().is_some_and(|k| !valid_key(k))
            || self
                .notice
                .as_ref()
                .is_some_and(|n| n.chars().count() > 512)
        {
            return Err(crate::localization::tr("会话快照引用或说明无效").into());
        }
        Ok(())
    }
}
fn valid_key(key: &str) -> bool {
    key.len() == 64
        && key
            .bytes()
            .all(|x| x.is_ascii_hexdigit() && !x.is_ascii_uppercase())
}
pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Clone)]
pub struct SessionRepository {
    root: PathBuf,
    pending: Arc<Mutex<HashMap<u64, String>>>,
    gate: Arc<Mutex<()>>,
    writable: bool,
}
impl SessionRepository {
    pub fn backup_key(memory: &ViewMemory) -> Result<String, String> {
        memory.validate()?;
        let bytes = serde_json::to_vec(memory).map_err(|e| e.to_string())?;
        if bytes.len() > VIEW_MEMORY_BYTES {
            return Err("Invalid view memory size".into());
        }
        Ok(digest(&bytes))
    }

    /// Import the referenced immutable objects before publishing their settings snapshot.
    pub fn install_backup_views(&self, views: &std::collections::BTreeMap<String, ViewMemory>) -> Result<(), String> {
        if views.is_empty() { return Ok(()); }
        if !self.writable { return Err(crate::localization::tr("源配置不可写，会话快照未保存").into()); }
        let _gate = self.gate.lock().map_err(|e| e.to_string())?;
        let _root = self.root(true)?;
        let mut entries = self.entries()?;
        let mut total = entries.iter().map(|entry| entry.2).sum::<u64>();
        let mut stored: HashSet<String> = entries.drain(..).map(|entry| entry.0).collect();
        for (key, memory) in views {
            let bytes = serde_json::to_vec(memory).map_err(|e| e.to_string())?;
            memory.validate()?;
            if !valid_key(key) || bytes.len() > VIEW_MEMORY_BYTES || digest(&bytes) != *key {
                return Err("Configuration backup contains an invalid view digest".into());
            }
            if stored.contains(key) {
                self.bytes(key)?;
                continue;
            }
            total += bytes.len() as u64;
            if total > REPOSITORY_BYTES || stored.len() >= REPOSITORY_FILES {
                return Err(crate::localization::tr("会话仓库64MiB预算已满，未截断或淘汰引用状态").into());
            }
            self.publish_new(key, &bytes)?;
            stored.insert(key.clone());
        }
        Ok(())
    }
    pub(crate) fn new(profile: &Path, writable: bool) -> Self {
        Self {
            root: profile.join("sessions-v1"),
            pending: Arc::new(Mutex::new(HashMap::new())),
            gate: Arc::new(Mutex::new(())),
            writable,
        }
    }
    pub(crate) fn disable(&mut self) {
        self.writable = false;
    }
    fn root(&self, create: bool) -> Result<std::fs::File, String> {
        if create {
            fs::create_dir_all(&self.root).map_err(|e| e.to_string())?;
        }
        let meta = fs::symlink_metadata(&self.root).map_err(|e| e.to_string())?;
        if !meta.is_dir() || reparse(&meta) {
            return Err(crate::localization::tr("会话仓库不是自有普通目录").into());
        }
        fm_platform_windows::directory_lease(&self.root).map_err(|e| e.to_string())
    }
    fn entries(&self) -> Result<Vec<(String, PathBuf, u64)>, String> {
        let mut out = Vec::new();
        let mut bytes = 0u64;
        for entry in fs::read_dir(&self.root).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(key) = name.strip_suffix(".json") else {
                return Err(crate::localization::tr("会话仓库含未知文件，保留原件并停止回收").into());
            };
            let meta = fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
            if !valid_key(key) || !meta.is_file() || reparse(&meta) {
                return Err(crate::localization::tr("会话仓库含未知或链接文件，保留原件").into());
            }
            bytes = bytes.checked_add(meta.len()).ok_or(crate::localization::tr("会话仓库尺寸溢出"))?;
            out.push((key.into(), entry.path(), meta.len()));
            if out.len() > REPOSITORY_FILES || bytes > REPOSITORY_BYTES {
                return Err(crate::localization::tr("会话仓库超过64MiB/4096文件预算，未保存或截断").into());
            }
        }
        Ok(out)
    }
    fn bytes(&self, key: &str) -> Result<Vec<u8>, String> {
        if !valid_key(key) {
            return Err(crate::localization::tr("会话引用不是有效内容摘要").into());
        }
        let path = self.root.join(format!("{key}.json"));
        let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if !meta.is_file() || reparse(&meta) || meta.len() > VIEW_MEMORY_BYTES as u64 {
            return Err(crate::localization::tr("会话快照类型或大小无效，原件保留").into());
        }
        let mut source =
            fm_platform_windows::source_lease(&path, false).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        Read::by_ref(&mut source)
            .take(VIEW_MEMORY_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > VIEW_MEMORY_BYTES || digest(&bytes) != key {
            return Err(crate::localization::tr("会话快照内容校验失败，未作为文件状态恢复").into());
        }
        Ok(bytes)
    }
    fn publish_new(&self, key: &str, bytes: &[u8]) -> Result<(), String> {
        // The exclusively locked profile and repository gate own this temp file.
        let temp = self.root.with_file_name("session-write-v1.json");
        if temp.exists() {
            let meta = fs::symlink_metadata(&temp).map_err(|e| e.to_string())?;
            if !meta.is_file() || reparse(&meta) {
                return Err(crate::localization::tr("会话临时文件类型无效，原件保留").into());
            }
            fs::remove_file(&temp).map_err(|e| e.to_string())?;
        }
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temp)
            .map_err(|e| e.to_string())?;
        file.write_all(bytes).and_then(|_| file.sync_all()).map_err(|e| e.to_string())?;
        drop(file);
        fm_platform_windows::publish_no_replace(&temp, &self.root.join(format!("{key}.json")))
            .map_err(|e| e.to_string())
    }
    pub fn save(&self, memory: &ViewMemory, lease: u64) -> Result<ViewReference, String> {
        if !self.writable {
            return Err(crate::localization::tr("源配置不可写，会话快照未保存").into());
        }
        memory.validate()?;
        let bytes = serde_json::to_vec(memory).map_err(|e| e.to_string())?;
        if bytes.len() > VIEW_MEMORY_BYTES {
            return Err(crate::localization::tr("会话快照超过1MiB，未截断保存").into());
        }
        let key = digest(&bytes);
        let _gate = self.gate.lock().map_err(|e| e.to_string())?;
        if lease == 0 || self.pending.lock().map_err(|e| e.to_string())?.len() >= 32 {
            return Err(crate::localization::tr("会话保存确认队列已满，未保存").into());
        }
        let _profile = fm_platform_windows::directory_lease(
            self.root.parent().ok_or(crate::localization::tr("会话仓库缺少自有父目录"))?,
        )
        .map_err(|e| e.to_string())?;
        let _root = self.root(true)?;
        let target = self.root.join(format!("{key}.json"));
        if target.exists() {
            if self.bytes(&key)? != bytes {
                return Err(crate::localization::tr("会话内容摘要冲突，原件保留").into());
            }
        } else {
            let entries = self.entries()?;
            if entries.len() >= REPOSITORY_FILES
                || entries.iter().map(|x| x.2).sum::<u64>() + bytes.len() as u64 > REPOSITORY_BYTES
            {
                return Err(crate::localization::tr("会话仓库64MiB预算已满，未截断或淘汰引用状态").into());
            }
            self.publish_new(&key, &bytes)?;
        }
        self.pending
            .lock()
            .map_err(|e| e.to_string())?
            .insert(lease, key.clone());
        Ok(ViewReference {
            key: Some(key),
            notice: None,
        })
    }
    pub fn load(&self, reference: &ViewReference) -> Result<ViewMemory, String> {
        reference.validate()?;
        let key = reference.key.as_deref().ok_or_else(|| {
            reference
                .notice
                .clone()
                .unwrap_or_else(|| crate::localization::tr("此会话没有已保存的视图状态").into())
        })?;
        let _gate = self.gate.lock().map_err(|e| e.to_string())?;
        let _root = self.root(false)?;
        let memory: ViewMemory =
            serde_json::from_slice(&self.bytes(key)?).map_err(|e| e.to_string())?;
        memory.validate()?;
        Ok(memory)
    }
    pub fn release(&self, lease: u64) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&lease);
        }
    }
    /// Caller must have committed settings and include current/backup/history references.
    pub(crate) fn collect(&self, committed: HashSet<String>) -> Result<(), String> {
        if !self.writable || !self.root.exists() {
            return Ok(());
        }
        let _gate = self.gate.lock().map_err(|e| e.to_string())?;
        let _root = self.root(false)?;
        let pending = self.pending.lock().map_err(|e| e.to_string())?;
        // Pending exports remain live until their own reference is committed or released.
        let entries = self.entries()?;
        for (key, path, _) in entries {
            if !committed.contains(&key) && !pending.values().any(|k| k == &key) {
                // A corrupt hash-named file is preserved, never treated as disposable.
                self.bytes(&key)?;
                fs::remove_file(&path).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
}
fn reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}
