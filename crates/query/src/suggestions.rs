//! Bounded submitted-query history and syntax suggestions; never filters visible result rows.
use crate::{categories::Category, conditions::SearchQuery, ordering::SearchSort};
pub const HISTORY_LIMIT: usize = 50;
pub const SUGGESTION_LIMIT: usize = 12;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedSearch {
    pub query: SearchQuery,
    pub category_id: String,
    pub sort: SearchSort,
    /// Existing SearchScope identifier; interpreted by the owner, not a new session/scope engine.
    pub scope_id: String,
    pub directory: String,
}
impl Default for SavedSearch {
    fn default() -> Self {
        Self {
            query: SearchQuery::default(),
            category_id: "All".into(),
            sort: SearchSort::default(),
            scope_id: "directory".into(),
            directory: String::new(),
        }
    }
}
impl SavedSearch {
    pub fn validate(&self) -> Result<(), String> {
        self.query.compile()?;
        self.validate_context()
    }
    pub fn validate_stored(&self) -> Result<(), String> {
        self.query.validate_stored()?;
        self.validate_context()
    }
    pub fn validate_listing_filter(&self) -> Result<(), String> {
        if self.scope_id != "directory" || !self.directory.is_empty() {
            return Err("筛选范围与当前列表不匹配".into());
        }
        self.query.compile()?;
        self.validate_category()
    }
    fn validate_context(&self) -> Result<(), String> {
        if !["directory", "subtree", "global"].contains(&self.scope_id.as_str()) {
            return Err("搜索范围必须显式为当前目录、子树或全局".into());
        }
        if !self.directory.is_empty() {
            crate::syntax::normalize_scope(&self.directory)?;
        }
        if self.directory.is_empty() && self.scope_id != "global" {
            return Err("当前目录和子树搜索需要明确目录".into());
        }
        self.validate_category()
    }
    fn validate_category(&self) -> Result<(), String> {
        if self.category_id.is_empty()
            || self.category_id.len() > 64
            || !self
                .category_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
        {
            return Err("搜索分类标识无效".into());
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub search: SavedSearch,
    pub submitted_ms: u64,
}
#[derive(Clone, Debug, Default)]
pub struct History {
    entries: Vec<HistoryEntry>,
}
impl History {
    pub fn from_entries(entries: impl IntoIterator<Item = HistoryEntry>) -> Self {
        let mut out = Self::default();
        // Imported order is newest-first. Invalid entries are dropped, never executed.
        for entry in entries.into_iter().take(HISTORY_LIMIT * 4) {
            if entry.search.validate_stored().is_ok()
                && !out.entries.iter().any(|e| e.search == entry.search)
            {
                out.entries.push(entry);
                if out.entries.len() == HISTORY_LIMIT {
                    break;
                }
            }
        }
        out
    }
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }
    pub fn record(&mut self, search: SavedSearch, submitted_ms: u64) -> Result<(), String> {
        search.validate()?;
        if search.query.text.trim().is_empty()
            && !search.query.has_conditions()
            && search.category_id == "All"
        {
            return Ok(());
        }
        self.entries.retain(|entry| entry.search != search);
        self.entries.insert(
            0,
            HistoryEntry {
                search,
                submitted_ms,
            },
        );
        self.entries.truncate(HISTORY_LIMIT);
        Ok(())
    }
    pub fn remove(&mut self, index: usize) -> bool {
        if index >= self.entries.len() {
            return false;
        }
        self.entries.remove(index);
        true
    }
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Suggestion {
    History(HistoryEntry),
    Condition {
        label: &'static str,
        token: &'static str,
    },
    Category {
        id: String,
        label: String,
    },
}
pub fn suggest(text: &str, history: &History, categories: &[Category]) -> Vec<Suggestion> {
    if text.encode_utf16().count() > 2048 {
        return vec![];
    }
    let needle = text.trim().to_lowercase();
    let mut results: Vec<_> = history
        .entries()
        .iter()
        .filter(|e| needle.is_empty() || e.search.query.text.to_lowercase().contains(&needle))
        .take(8)
        .cloned()
        .map(Suggestion::History)
        .collect();
    let token = text
        .rsplit(|c: char| c.is_whitespace() || c == '|')
        .next()
        .unwrap_or("")
        .to_lowercase();
    for (label, candidate) in [
        ("仅文件", "file:"),
        ("仅文件夹", "folder:"),
        ("扩展名", "ext:"),
        ("路径文字", "path:"),
        ("直接父目录", "parent:"),
        ("文件大小", "size:"),
        ("本地修改日期", "dm:"),
    ] {
        if !token.is_empty() && candidate.starts_with(&token) {
            results.push(Suggestion::Condition {
                label,
                token: candidate,
            });
        }
    }
    for category in categories.iter().take(crate::categories::CATEGORY_LIMIT) {
        if category.visible && (needle.is_empty() || category.name.to_lowercase().contains(&needle))
        {
            results.push(Suggestion::Category {
                id: category.id.clone(),
                label: category.name.clone(),
            });
        }
    }
    results.truncate(SUGGESTION_LIMIT);
    results
}
/// Only completes a trailing field token. History recall is a full SavedSearch restoration.
pub fn complete_condition(text: &str, token: &str) -> String {
    let start = text
        .rfind(|c: char| c.is_whitespace() || c == '|')
        .map_or(0, |i| i + text[i..].chars().next().unwrap().len_utf8());
    format!("{}{token}", &text[..start])
}
#[cfg(test)]
mod tests {
    use super::*;
    fn saved(text: &str) -> SavedSearch {
        SavedSearch {
            query: SearchQuery {
                text: text.into(),
                ..Default::default()
            },
            directory: r"E:\samples".into(),
            ..Default::default()
        }
    }
    #[test]
    fn history_is_bounded_deduplicated_and_recalls_full_conditions_scope_and_sort() {
        let mut h = History::default();
        for i in 0..80 {
            h.record(saved(&format!("report{i}")), i).unwrap();
        }
        assert_eq!(h.entries().len(), 50);
        let mut q = saved("report79");
        q.query.conditions.size = ">1kb".into();
        q.scope_id = "subtree".into();
        q.sort.descending = true;
        h.record(q.clone(), 100).unwrap();
        h.record(q.clone(), 101).unwrap();
        assert_eq!(h.entries().len(), 50);
        assert_eq!(h.entries()[0].search, q);
        assert_eq!(h.entries()[0].submitted_ms, 101);
        assert!(saved("! report").validate().is_err());
        assert_eq!(complete_condition("report | ex", "ext:"), "report | ext:");
        assert!(
            suggest("ex", &h, &Category::defaults())
                .iter()
                .any(|s| matches!(s, Suggestion::Condition { token: "ext:", .. }))
        );
        assert!(h.remove(0));
        h.clear();
        assert!(h.entries().is_empty());
    }
}
