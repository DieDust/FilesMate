use crate::*;
#[path = "search_ranking.rs"]
mod ranking;
pub use ranking::*;
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchConditionsSnapshot {
    pub folder: String,
    pub extensions: String,
    pub size: String,
    pub modified: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchCategorySnapshot {
    pub id: String,
    pub name: String,
    pub builtin: Option<String>,
    pub extensions: Vec<String>,
    pub visible: bool,
}
impl Default for SearchCategorySnapshot {
    fn default() -> Self {
        Self {
            id: "All".into(),
            name: "\u{5168}\u{90e8}".into(),
            builtin: Some("All".into()),
            extensions: vec![],
            visible: true,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchSnapshot {
    pub ranking: SearchRanking,
    pub usage: Vec<SearchUsageScore>,
    pub conditions: SearchConditionsSnapshot,
    pub category: SearchCategorySnapshot,
    pub sort: String,
    pub descending: bool,
    pub hidden: Vec<FileId>,
    pub include_executables: bool,
}
impl Default for SearchSnapshot {
    fn default() -> Self {
        Self {
            ranking: Default::default(),
            usage: vec![],
            conditions: Default::default(),
            category: Default::default(),
            sort: "name".into(),
            descending: false,
            hidden: vec![],
            include_executables: true,
        }
    }
}
impl SearchSnapshot {
    pub fn validate(&self) -> Result<(), String> {
        self.ranking.validate()?;
        validate_usage_scores(&self.usage)?;
        for (text, limit) in [
            (&self.conditions.folder, 4096),
            (&self.conditions.extensions, 1024),
            (&self.conditions.size, 100),
            (&self.conditions.modified, 100),
        ] {
            if text.encode_utf16().count() > limit || text.contains('\0') {
                return Err("Search condition exceeds its budget or contains NUL".into());
            }
        }
        if ![
            "name",
            "location",
            "type",
            "size",
            "modified",
            "created",
            "extension",
            "attributes",
            "accessed",
            "path",
            "tags",
        ]
        .contains(&self.sort.as_str())
        {
            return Err("Unsupported search sort".into());
        }
        if self.hidden.len() > 1024
            || self
                .hidden
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
                != self.hidden.len()
        {
            return Err("Hidden identity budget or uniqueness violation".into());
        }
        if self.category.id.len() > 64
            || self.category.name.encode_utf16().count() > 24
            || self.category.extensions.len() > 128
        {
            return Err("Search category exceeds its budget".into());
        }
        if serde_json::to_vec(self).map_err(|e| e.to_string())?.len() > MAX_FRAME_BYTES {
            return Err("Search snapshot exceeds frame budget".into());
        }
        Ok(())
    }
}
