use super::{Result, STATE_LIMIT, Witness, digest, error, valid_key};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub snapshot_sha256: String,
    pub catalog_sha256: Option<String>,
    pub metadata_sha256: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Bookmark {
    pub legacy_id: String,
    pub label: String,
    pub parent: Option<String>,
    pub ordinal: u32,
    pub is_directory: bool,
    #[serde(with = "fm_contracts::platform_path::optional")]
    pub path: Option<PathBuf>,
    pub binding: Option<Witness>,
    pub source: Value,
    #[serde(flatten)]
    pub extensions: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TagOutcome {
    Pending,
    Applied {
        target: Witness,
        confirmation_sha256: String,
        tag_revision: u64,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingTag {
    pub legacy_key: String,
    #[serde(with = "fm_contracts::platform_path")]
    pub path: PathBuf,
    pub tags: Vec<i64>,
    pub outcome: TagOutcome,
    #[serde(flatten)]
    pub extensions: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TagDefinition {
    pub id: i64,
    pub name: String,
    pub color: u32,
    pub position: u32,
}
impl From<&crate::tag_metadata::Tag> for TagDefinition {
    fn from(tag: &crate::tag_metadata::Tag) -> Self {
        Self {
            id: tag.id,
            name: tag.name.clone(),
            color: tag.color,
            position: tag.position,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct State {
    pub schema: u16,
    pub origin: Origin,
    pub revision: u64,
    pub bar_visible: bool,
    pub visibility_source: String,
    pub collapsed_groups: Vec<String>,
    pub bookmarks: Vec<Bookmark>,
    pub legacy_tag_catalog: Vec<TagDefinition>,
    pub pending_tags: Vec<PendingTag>,
    #[serde(flatten)]
    pub extensions: BTreeMap<String, Value>,
}
fn visible(value: &str, limit: usize) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= limit
        && !value.chars().any(char::is_control)
}
fn extra_fields(extra: &BTreeMap<String, Value>, reserved: &[&str]) -> Result<()> {
    if extra.keys().any(|key| reserved.contains(&key.as_str())) {
        return Err("Extension collides with a known migration field".into());
    }
    Ok(())
}
impl Bookmark {
    pub fn is_group(&self) -> bool {
        self.path.is_none()
    }
    pub fn needs_confirmation(&self) -> bool {
        !self.is_group() && self.binding.is_none()
    }
}
impl State {
    pub fn validate(&self) -> Result<()> {
        extra_fields(
            &self.extensions,
            &[
                "schema",
                "origin",
                "revision",
                "bar_visible",
                "visibility_source",
                "collapsed_groups",
                "bookmarks",
                "legacy_tag_catalog",
                "pending_tags",
            ],
        )?;
        if self.schema != 1
            || self.revision == 0
            || !valid_key(&self.origin.snapshot_sha256)
            || self
                .origin
                .catalog_sha256
                .as_ref()
                .is_some_and(|key| !valid_key(key))
            || self
                .origin
                .metadata_sha256
                .as_ref()
                .is_some_and(|key| !valid_key(key))
            || !matches!(
                self.visibility_source.as_str(),
                "explicit_legacy" | "known_legacy_default" | "user"
            )
            || self.bookmarks.len() > 4096
            || self.pending_tags.len() > 100_000
            || self.legacy_tag_catalog.len() > 256
        {
            return Err("Unknown or invalid migration state; retain without resetting".into());
        }
        let mut ids = HashSet::new();
        let mut ordinals = HashSet::new();
        for bookmark in &self.bookmarks {
            extra_fields(
                &bookmark.extensions,
                &[
                    "legacy_id",
                    "label",
                    "parent",
                    "ordinal",
                    "is_directory",
                    "path",
                    "binding",
                    "source",
                ],
            )?;
            if !visible(&bookmark.legacy_id, 128)
                || !visible(&bookmark.label, 120)
                || !ids.insert(bookmark.legacy_id.as_str())
                || !ordinals.insert(bookmark.ordinal)
                || bookmark.is_group() && (!bookmark.is_directory || bookmark.binding.is_some())
            {
                return Err("Invalid/duplicate migrated bookmark; no entry omitted".into());
            }
            if let Some(path) = &bookmark.path {
                valid_path(path)?;
            }
            if let Some(binding) = &bookmark.binding {
                binding.validate()?;
                if binding.is_directory != bookmark.is_directory {
                    return Err("Bookmark type differs from confirmed target".into());
                }
            }
        }
        let by_id: BTreeMap<_, _> = self
            .bookmarks
            .iter()
            .map(|node| (node.legacy_id.as_str(), node))
            .collect();
        for bookmark in &self.bookmarks {
            let mut seen = HashSet::from([bookmark.legacy_id.as_str()]);
            let mut parent = bookmark.parent.as_deref();
            while let Some(id) = parent {
                let group = by_id.get(id).ok_or("Missing migrated bookmark parent")?;
                if !seen.insert(id) || !group.is_group() {
                    return Err("Invalid/cyclic migrated group".into());
                }
                parent = group.parent.as_deref();
            }
        }
        let mut collapsed = HashSet::new();
        for id in &self.collapsed_groups {
            if !collapsed.insert(id)
                || !by_id.get(id.as_str()).is_some_and(|group| group.is_group())
            {
                return Err("Invalid collapsed group reference".into());
            }
        }
        let mut tag_ids = HashSet::new();
        for tag in &self.legacy_tag_catalog {
            if tag.id <= 0
                || !tag_ids.insert(tag.id)
                || !visible(&tag.name, 64)
                || tag.color > 0xffffff
            {
                return Err("Invalid retained tag definition".into());
            }
        }
        let mut pending = HashSet::new();
        for item in &self.pending_tags {
            extra_fields(&item.extensions, &["legacy_key", "path", "tags", "outcome"])?;
            if !item.legacy_key.starts_with("path:")
                || item.legacy_key.len() > 131_100
                || !pending.insert(&item.legacy_key)
                || item.tags.len() > 64
                || item.tags.is_empty()
                || item.tags.iter().any(|id| !tag_ids.contains(id))
                || item.tags.iter().collect::<HashSet<_>>().len() != item.tags.len()
            {
                return Err("Invalid retained path-only tag association".into());
            }
            valid_path(&item.path)?;
            if let TagOutcome::Applied {
                target,
                confirmation_sha256,
                ..
            } = &item.outcome
            {
                target.validate()?;
                if !valid_key(confirmation_sha256) {
                    return Err("Invalid tag confirmation reference".into());
                }
            }
        }
        if serde_json::to_vec(self).map_err(error)?.len() > STATE_LIMIT {
            return Err("Migration state exceeds 16 MiB; nothing truncated".into());
        }
        Ok(())
    }
    pub fn children(&self, parent: Option<&str>) -> Result<Vec<&Bookmark>> {
        self.validate()?;
        if let Some(id) = parent {
            if !self
                .bookmarks
                .iter()
                .any(|node| node.legacy_id == id && node.is_group())
            {
                return Err("Unknown migrated bookmark group".into());
            }
        }
        let mut result: Vec<_> = self
            .bookmarks
            .iter()
            .filter(|node| node.parent.as_deref() == parent)
            .collect();
        result.sort_by_key(|node| node.ordinal);
        Ok(result)
    }
    pub fn remaining_tags(&self) -> impl Iterator<Item = &PendingTag> {
        self.pending_tags
            .iter()
            .filter(|item| matches!(item.outcome, TagOutcome::Pending))
    }
    /// The caller must hold the returned lease through captured-identity dispatch.
    pub fn open_bookmark(&self, id: &str) -> Result<super::IdentityLease> {
        self.validate()?;
        let node = self
            .bookmarks
            .iter()
            .find(|node| node.legacy_id == id)
            .ok_or("Unknown bookmark")?;
        let binding = node
            .binding
            .as_ref()
            .ok_or("Bookmark needs explicit target confirmation")?;
        super::IdentityLease::reopen(binding)
    }
    pub fn fingerprint(&self) -> Result<String> {
        self.validate()?;
        Ok(digest(&serde_json::to_vec(self).map_err(error)?))
    }
    pub(super) fn next(&self) -> Result<Self> {
        self.validate()?;
        let mut next = self.clone();
        next.revision = next
            .revision
            .checked_add(1)
            .ok_or("Migration state revision exhausted")?;
        Ok(next)
    }
    pub fn set_bar_visible(&self, visible: bool) -> Result<Self> {
        let mut next = self.next()?;
        next.bar_visible = visible;
        next.visibility_source = "user".into();
        Ok(next)
    }
    pub fn set_collapsed(&self, id: &str, collapsed: bool) -> Result<Self> {
        if !self
            .bookmarks
            .iter()
            .any(|node| node.legacy_id == id && node.is_group())
        {
            return Err("Unknown group".into());
        }
        let mut next = self.next()?;
        next.collapsed_groups.retain(|group| group != id);
        if collapsed {
            next.collapsed_groups.push(id.into());
        }
        next.validate()?;
        Ok(next)
    }
}
pub(super) fn valid_path(path: &std::path::Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Component;
    let units: Vec<_> = path.as_os_str().encode_wide().collect();
    if !path.is_absolute()
        || units.len() > 32767
        || units.contains(&0)
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err("Invalid absolute migration path".into());
    }
    Ok(())
}
