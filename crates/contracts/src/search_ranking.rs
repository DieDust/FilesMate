//! Wire values shared by UI, settings and index. No database or launch capability.
use crate::FileId;
use serde::{Deserialize, Serialize};

pub const SEARCH_USAGE_LIMIT: usize = 512;
pub const SEARCH_SORT_IDS: [&str; 11] = [
    "name", "location", "type", "size", "modified", "created", "extension",
    "attributes", "accessed", "path", "tags",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchResultType {
    /// Indexed exe/com files only; this is NOT an installed-application catalog.
    Application,
    Shortcut,
    Document,
    Folder,
    Image,
    Media,
    Other,
}
impl SearchResultType {
    pub const ALL: [Self; 7] = [Self::Application, Self::Shortcut, Self::Document,
        Self::Folder, Self::Image, Self::Media, Self::Other];
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchRanking {
    pub secondary_sort: Option<String>,
    pub secondary_descending: bool,
    /// Earlier types first; omitted types share the final rank. Empty preserves grouping.
    pub type_priority: Vec<SearchResultType>,
    pub smart_enabled: bool,
}
impl SearchRanking {
    pub fn validate(&self) -> Result<(), String> {
        if self.secondary_sort.as_deref().is_some_and(|s| !SEARCH_SORT_IDS.contains(&s)) {
            return Err("Unsupported secondary search sort".into());
        }
        let unique: std::collections::HashSet<_> = self.type_priority.iter().collect();
        if unique.len() != self.type_priority.len() || unique.len() > SearchResultType::ALL.len() {
            return Err("Duplicate or excessive search result priorities".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchUsageScore {
    pub file: FileId,
    pub opens: u32,
}
pub fn validate_usage_scores(scores: &[SearchUsageScore]) -> Result<(), String> {
    if scores.len() > SEARCH_USAGE_LIMIT || scores.iter().any(|s| s.opens == 0)
        || scores.iter().map(|s| s.file).collect::<std::collections::HashSet<_>>().len() != scores.len()
    {
        return Err("Invalid search usage score budget/count/identity".into());
    }
    Ok(())
}
