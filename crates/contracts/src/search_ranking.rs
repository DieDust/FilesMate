//! Wire values shared by UI, settings and index. No database or launch capability.
use crate::{CustomFileExtension, FileId};
use serde::{Deserialize, Serialize};

pub const SEARCH_USAGE_LIMIT: usize = 512;
pub const SEARCH_EXTENSION_PRIORITY_LIMIT: usize = 32;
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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extension_priority: Vec<SearchExtensionPriority>,
    pub smart_enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchExtensionPriority {
    pub extension: CustomFileExtension,
    /// The number of built-in file types preceding this extension.
    pub before_type: usize,
}

impl SearchRanking {
    pub fn priority_count(&self) -> usize {
        self.type_priority.len() + self.extension_priority.len()
    }

    pub fn builtin_rank(&self, index: usize) -> usize {
        index + self.extension_priority.iter().take_while(|rule| rule.before_type <= index).count()
    }

    pub fn extension_rank(&self, index: usize) -> usize {
        self.extension_priority[index].before_type + index
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.secondary_sort.as_deref().is_some_and(|s| !SEARCH_SORT_IDS.contains(&s)) {
            return Err("Unsupported secondary search sort".into());
        }
        let unique: std::collections::HashSet<_> = self.type_priority.iter().collect();
        if unique.len() != self.type_priority.len() || unique.len() > SearchResultType::ALL.len() {
            return Err("Duplicate or excessive search result priorities".into());
        }
        let extensions: std::collections::HashSet<_> = self.extension_priority.iter()
            .map(|rule| &rule.extension).collect();
        if extensions.len() != self.extension_priority.len() || extensions.len() > SEARCH_EXTENSION_PRIORITY_LIMIT
            || self.extension_priority.iter().any(|rule| rule.before_type > self.type_priority.len())
            || self.extension_priority.windows(2).any(|pair| pair[0].before_type > pair[1].before_type)
        {
            return Err("Invalid search extension priority".into());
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
