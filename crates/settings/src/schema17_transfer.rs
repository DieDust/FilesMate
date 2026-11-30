//! Explicit, pure-data downgrade/restore package. Never modifies a live profile.
//! The caller supplies its chosen complete schema-16 projection; no tabs are truncated here.
use crate::{Snapshot, LIMIT, encode_snapshot, validate_snapshot_bytes};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Archive {
    version: u16,
    original17: String,
    original_digest: String,
    selected16: String,
    selected_digest: String,
    // Exact UTF-8 JSON blobs, not re-serialized ViewMemory values.
    views: BTreeMap<String, String>,
}
fn parse(bytes: &[u8], schema: u16) -> Result<Snapshot, String> {
    if bytes.len() as u64 > LIMIT { return Err("Snapshot exceeds 1 MiB".into()); }
    let snapshot: Snapshot = serde_json::from_value(crate::json(bytes)?).map_err(|e|e.to_string())?;
    if snapshot.schema != schema { return Err("Unexpected transfer schema".into()); }
    validate_snapshot_bytes(&snapshot)?;
    Ok(snapshot)
}
fn refs(snapshot: &Snapshot) -> HashSet<String> {
    let mut refs = snapshot.preferences.navigation.referenced_views();
    refs.extend(snapshot.preferences.search_navigation.referenced_views());
    refs
}
impl Archive {
    /// `views` must contain exactly the referenced source and destination blobs.
    pub fn prepare(original17: &[u8], selected16: &Snapshot, views: BTreeMap<String, String>) -> Result<Self, String> {
        parse(original17, 17)?;
        if selected16.schema != 16 { return Err("Explicit schema-16 snapshot required".into()); }
        let selected16 = encode_snapshot(selected16)?;
        let archive = Self {
            version: 1,
            original_digest: crate::sessions::digest(original17),
            original17: String::from_utf8(original17.to_vec()).map_err(|e|e.to_string())?,
            selected_digest: crate::sessions::digest(&selected16),
            selected16: String::from_utf8(selected16).map_err(|e|e.to_string())?,
            views,
        };
        archive.validate()?;
        Ok(archive)
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 || crate::sessions::digest(self.original17.as_bytes()) != self.original_digest
            || crate::sessions::digest(self.selected16.as_bytes()) != self.selected_digest {
            return Err("Invalid transfer archive version or digest".into());
        }
        let source = parse(self.original17.as_bytes(), 17)?;
        let destination = parse(self.selected16.as_bytes(), 16)?;
        let mut required = refs(&source); required.extend(refs(&destination));
        if required.len() != self.views.len() || required.len() > 4096 {
            return Err("Transfer requires every referenced view and no unrelated blobs".into());
        }
        let mut total = 0usize;
        for key in required {
            let bytes = self.views.get(&key).ok_or("Missing referenced view")?.as_bytes();
            if bytes.len() > fm_contracts::VIEW_MEMORY_BYTES || crate::sessions::digest(bytes) != key {
                return Err("Invalid view blob size or digest".into());
            }
            total = total.checked_add(bytes.len()).ok_or("Archive size overflow")?;
            if total > 64*1024*1024 { return Err("Archive views exceed repository budget".into()); }
            let memory: fm_contracts::ViewMemory = serde_json::from_slice(bytes).map_err(|e|e.to_string())?;
            memory.validate()?;
        }
        Ok(())
    }
    /// Validated exact original bytes, including unknown top-level fields and whitespace.
    pub fn restore_original(&self) -> Result<&[u8], String> { self.validate()?; Ok(self.original17.as_bytes()) }
    pub fn downgrade_bytes(&self) -> Result<&[u8], String> { self.validate()?; Ok(self.selected16.as_bytes()) }
    /// Retain these exact raw Snapshot bytes under this name before an offline downgrade.
    /// Schema-17 GC sees all references; older GC conservatively pauses on unknown schema.
    pub fn retained_original_name(&self) -> Result<String, String> {
        self.validate()?; Ok(format!("schema17-original-{}.json", self.original_digest))
    }
    pub fn view_blobs(&self) -> &BTreeMap<String, String> { &self.views }
}
