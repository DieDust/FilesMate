//! Persisted view state contains stable identities and locations, never physical RowIds.
use crate::*;

pub const VIEW_MEMORY_SCHEMA: u16 = 1;
pub const VIEW_MEMORY_ITEMS: usize = 4096;
/// Only these exact capacity errors allow the workspace autosaver to write a
/// separate layout-only snapshot. Operations and live captures still fail.
pub const VIEW_MEMORY_CAPACITY: &str = "会话状态超过4096项/1MiB预算，未截断保存";
const VIEW_MEMORY_IDENTITIES: &str = "会话状态超过4096身份条目预算，未截断保存";
const VIEW_MEMORY_ENCODED: &str = "会话编码超过1MiB预算，未截断保存";
pub fn view_memory_over_capacity(error: &str) -> bool {
    matches!(error, VIEW_MEMORY_CAPACITY | VIEW_MEMORY_IDENTITIES | VIEW_MEMORY_ENCODED
        | "Memory exceeds 4096 selected items; no partial snapshot")
}
pub const VIEW_MEMORY_BYTES: usize = MAX_FRAME_BYTES - 4096;

/// Legacy LocatedFile JSON remains compatible; unknown roots have an explicit null identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRoot {
    #[serde(default)]
    pub id: Option<FileId>,
    #[serde(with = "crate::platform_path")]
    pub path: std::path::PathBuf,
}
impl SavedRoot {
    pub fn located(&self) -> Option<LocatedFile> {
        self.id.map(|id| LocatedFile {
            id,
            path: self.path.clone(),
        })
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.id.is_some() {
            valid_saved_location(&LocatedFile {
                id: self.id.unwrap(),
                path: self.path.clone(),
            })
        } else {
            // Failed raw input stays visible and never opens automatically after restore.
            use std::os::windows::ffi::OsStrExt;
            let raw: Vec<_> = self.path.as_os_str().encode_wide().collect();
            if raw.is_empty() || raw.len() > 32767 || raw.contains(&0) {
                return Err("保存的错误路径无效".into());
            }
            Ok(())
        }
    }
}
impl From<LocatedFile> for SavedRoot {
    fn from(file: LocatedFile) -> Self {
        Self {
            id: Some(file.id),
            path: file.path,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewMemory {
    pub schema: u16,
    pub root: LocatedFile,
    pub options: ViewOptions,
    /// None is a directory view; 0/1/2 are directory/subtree/global query scopes.
    pub query_scope: Option<u8>,
    pub selected: Vec<LocatedFile>,
    pub expanded: Vec<LocatedFile>,
    /// Necessary captured directory ancestors, including collapsed selected parents.
    pub parents: Vec<LocatedFile>,
    pub primary: Option<LocatedFile>,
    pub anchor: Option<LocatedFile>,
    pub anchor_index: usize,
    #[serde(default)]
    pub fractional_ratio: f32,
    pub state: LoadState,
}
impl ViewMemory {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != VIEW_MEMORY_SCHEMA {
            return Err(format!("不支持会话快照版本 {}", self.schema));
        }
        if self.selected.len() + self.expanded.len() + self.parents.len() > VIEW_MEMORY_ITEMS {
            return Err(VIEW_MEMORY_IDENTITIES.into());
        }
        if self.query_scope.is_some_and(|x| x > 2)
            || self.query_scope.is_some() != self.options.query.is_some()
            || self.options.query.as_ref().is_some_and(|x| x.len() > 4096)
            || self.options.filter.len() > 4096
            || !self.fractional_ratio.is_finite()
            || !(0.0..1.0).contains(&self.fractional_ratio)
            || self.anchor_index > i64::MAX as usize
        {
            return Err("会话查询范围或参数无效".into());
        }
        // Reject excessive encoded state before duplicate keys or a full JSON buffer allocate.
        let mut count = EncodedBudget(0);
        serde_json::to_writer(&mut count, self)
            .map_err(|_| VIEW_MEMORY_ENCODED.to_string())?;
        for file in std::iter::once(&self.root)
            .chain(self.selected.iter())
            .chain(self.expanded.iter())
            .chain(self.parents.iter())
            .chain(self.primary.iter())
            .chain(self.anchor.iter())
        {
            valid_saved_location(file)?;
        }
        for items in [&self.selected, &self.expanded, &self.parents] {
            let mut seen = std::collections::HashSet::new();
            if items.iter().any(|f| !seen.insert(path_key(&f.path))) {
                return Err("会话状态包含重复位置".into());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub enum MemoryItems {
    Selected,
    Expanded,
    Parents,
}
pub struct ViewMemoryBuilder {
    memory: ViewMemory,
    bytes: usize,
    count: usize,
}
impl ViewMemoryBuilder {
    pub fn new(memory: ViewMemory) -> Result<Self, String> {
        memory.validate()?;
        if !memory.selected.is_empty() || !memory.expanded.is_empty() || !memory.parents.is_empty()
        {
            return Err("会话构建器需要私有空列表".into());
        }
        let bytes = serde_json::to_vec(&memory)
            .map_err(|e| e.to_string())?
            .len();
        if bytes > VIEW_MEMORY_BYTES {
            return Err("会话元数据超过1MiB预算，未截断".into());
        }
        Ok(Self {
            memory,
            bytes,
            count: 0,
        })
    }
    pub fn push(&mut self, kind: MemoryItems, file: LocatedFile) -> Result<(), String> {
        let size = serde_json::to_vec(&file).map_err(|e| e.to_string())?.len() + 1;
        if self.count >= VIEW_MEMORY_ITEMS || self.bytes + size > VIEW_MEMORY_BYTES {
            return Err(VIEW_MEMORY_CAPACITY.into());
        }
        self.count += 1;
        self.bytes += size;
        match kind {
            MemoryItems::Selected => self.memory.selected.push(file),
            MemoryItems::Expanded => self.memory.expanded.push(file),
            MemoryItems::Parents => self.memory.parents.push(file),
        }
        Ok(())
    }
    pub fn finish(self) -> Result<ViewMemory, String> {
        self.memory.validate()?;
        Ok(self.memory)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemoryRestoreSummary {
    pub selected: usize,
    pub wanted_selected: usize,
    pub expanded: usize,
    pub wanted_expanded: usize,
    pub notice: String,
}
pub fn valid_saved_location(file: &LocatedFile) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let path: Vec<_> = file.path.as_os_str().encode_wide().collect();
        if !file.path.is_absolute() || path.len() > 32767 || path.contains(&0) {
            return Err("保存的身份位置路径无效".into());
        }
    }
    #[cfg(not(windows))]
    if !file.path.is_absolute() || file.path.to_string_lossy().contains('\0') {
        return Err("保存的身份位置路径无效".into());
    }
    Ok(())
}

struct EncodedBudget(usize);
impl std::io::Write for EncodedBudget {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.0.saturating_add(bytes.len()) > VIEW_MEMORY_BYTES {
            return Err(std::io::Error::other("view memory encoded budget"));
        }
        self.0 += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn session_limits_never_match_actor_or_operation_errors() {
    assert!(view_memory_over_capacity(VIEW_MEMORY_CAPACITY));
    assert!(view_memory_over_capacity(VIEW_MEMORY_ENCODED));
    assert!(!view_memory_over_capacity("Capture exceeds 1 MiB; no partial operation"));
    assert!(!view_memory_over_capacity("会话捕获代次/修订已过期或恢复中，未保存旧状态"));
    assert!(!view_memory_over_capacity(&format!("{VIEW_MEMORY_CAPACITY}: disk error")));
}
