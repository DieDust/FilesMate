//! Serializable values only. The shared preferences store owns schema, migration and writes.
use fm_contracts::{FileId, SearchRanking};
mod usage;
mod live_resume_intents;
pub use live_resume_intents::LiveResumeIntents;
mod default_ranking;
pub use usage::SearchUsageRecord;
use fm_query::{
    categories::{Builtin, CATEGORY_LIMIT, Category},
    conditions::{Conditions, SearchQuery},
    ordering::{SearchSort, SortColumn},
    suggestions::{HISTORY_LIMIT, History, HistoryEntry, SavedSearch},
    syntax::Flags,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all="snake_case")]
pub enum GlobalSearchMode { #[default] Files, Text, Both }
impl GlobalSearchMode {
    pub fn label(self)->&'static str {match self {Self::Files=>"搜文件",Self::Text=>"搜正文",Self::Both=>"搜文件和正文"}}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DefaultMatching {
    pub match_case: bool,
    pub match_path: bool,
    pub regex: bool,
    pub extended: bool,
}

impl DefaultMatching {
    pub fn flags(self) -> Flags {
        Flags {
            match_case: self.match_case, match_path: self.match_path,
            regex: self.regex, extended: self.extended,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchPreferences {
    /// Independent launcher preference. The content directory is intentionally session-only.
    pub global_mode: GlobalSearchMode,
    #[serde(default,deserialize_with="live_resume_intents::read_intents")]
    pub live_resume_intents: LiveResumeIntents,
    pub global_hotkey: String,
    /// Legacy launcher residency used to migrate the window-close policy.
    pub keep_launcher_after_close: bool,
    pub clear_launcher_query_on_close: bool,
    /// Suspend only the launcher's system-wide shortcut for foreground fullscreen apps.
    pub launcher_game_mode: bool,
    /// Preserve the old key when upgrading a profile with the structural-loss guard.
    #[serde(rename = "native_index_low_io")]
    _legacy_native_index_low_io: bool,
    #[serde(default = "default_ranking::value", deserialize_with = "default_ranking::deserialize")]
    pub ranking: SearchRanking,
    pub usage: Vec<SearchUsageRecord>,
    pub usage_generation: u64,
    pub categories: Vec<CategoryPreference>,
    pub sort: String,
    pub descending: bool,
    pub history_enabled: bool,
    pub suggestions_enabled: bool,
    // Keep the old wire key for settings compatibility and the structural-loss check.
    #[serde(rename = "show_body_snippets")]
    legacy_show_body_snippets: bool,
    pub body_snippet_lines: u8,
    pub history: Vec<HistoryPreference>,
    pub hidden: Vec<FileId>,
    pub include_executables: bool,
    pub default_matching: DefaultMatching,
}
impl Default for SearchPreferences {
    fn default() -> Self {
        Self {
            live_resume_intents: Default::default(),
            global_mode: GlobalSearchMode::Files,
            global_hotkey: crate::global_hotkey::default_value(),
            keep_launcher_after_close: true,
            clear_launcher_query_on_close: false,
            launcher_game_mode: true,
            _legacy_native_index_low_io: false,
            ranking: default_ranking::value(),
            usage: vec![],
            usage_generation: 0,
            categories: Category::defaults()
                .into_iter()
                .map(CategoryPreference::from)
                .collect(),
            sort: "name".into(),
            descending: false,
            history_enabled: true,
            suggestions_enabled: true,
            legacy_show_body_snippets: true,
            body_snippet_lines: Self::DEFAULT_BODY_LINES,
            history: vec![],
            hidden: vec![],
            include_executables: true,
            default_matching: DefaultMatching::default(),
        }
    }
}
/// A former explicit Off preference becomes the current default on load.
pub(super) fn read<'de, D: serde::Deserializer<'de>>(input: D) -> Result<SearchPreferences, D::Error> {
    let mut search = SearchPreferences::deserialize(input)?;
    if !search.legacy_show_body_snippets {
        search.body_snippet_lines = SearchPreferences::DEFAULT_BODY_LINES;
        search.legacy_show_body_snippets = true;
    }
    Ok(search)
}

impl SearchPreferences {
    const DEFAULT_BODY_LINES: u8 = 3;

    pub fn body_line_limit(&self) -> usize {
        usize::from(self.body_snippet_lines.clamp(1, 10))
    }
    pub fn validate(&self) -> Result<(), String> {
        crate::global_hotkey::parse(&self.global_hotkey)?;
        if !(1..=10).contains(&self.body_snippet_lines) {
            return Err("正文片段显示行数必须为 1–10".into());
        }
        self.validate_ranking()?;
        self.sort_value()?;
        self.category_values()?;
        if self.history.len() > HISTORY_LIMIT || self.hidden.len() > 1024 {
            return Err(crate::localization::tr("搜索历史或隐藏身份超过上限").into());
        }
        let unique: std::collections::HashSet<_> = self.hidden.iter().collect();
        if unique.len() != self.hidden.len() {
            return Err(crate::localization::tr("隐藏结果身份重复").into());
        }
        for entry in &self.history {
            entry.search.value()?.validate_stored()?;
        }
        if !self.history_enabled && !self.history.is_empty() {
            return Err(crate::localization::tr("禁用历史时应清除历史").into());
        }
        Ok(())
    }
    pub fn sort_value(&self) -> Result<SearchSort, String> {
        let column = SortColumn::from_id(&self.sort).filter(|c| SortColumn::AVAILABLE.contains(c)).ok_or(crate::localization::tr("搜索排序列无效"))?;
        Ok(SearchSort {
            column,
            descending: self.descending,
        })
    }
    pub fn category_values(&self) -> Result<Vec<Category>, String> {
        if self.categories.is_empty() || self.categories.len() > CATEGORY_LIMIT {
            return Err(crate::localization::tr("搜索分类必须为 1–32 项").into());
        }
        let mut out: Vec<Category> = Vec::new();
        for value in &self.categories {
            let category = value.value()?;
            if out.iter().any(|c| c.id == category.id) {
                return Err(crate::localization::tr("搜索分类标识重复").into());
            }
            out.push(category);
        }
        if !out.iter().any(|c| c.visible) {
            return Err(crate::localization::tr("至少保留一个可见分类").into());
        }
        if Builtin::ALL
            .into_iter()
            .any(|b| !out.iter().any(|c| c.builtin == Some(b)))
        {
            return Err(crate::localization::tr("内置分类需要保留；可以隐藏或重排").into());
        }
        Ok(out)
    }
    pub fn history_value(&self) -> History {
        if !self.history_enabled {
            return History::default();
        }
        History::from_entries(self.history.iter().filter_map(|h| {
            h.search.value().ok().map(|search| HistoryEntry {
                search,
                submitted_ms: h.submitted_ms,
            })
        }))
    }
    pub fn record(&mut self, search: SavedSearch, submitted_ms: u64) -> Result<(), String> {
        if !self.history_enabled {
            return Ok(());
        }
        let mut history = self.history_value();
        history.record(search, submitted_ms)?;
        self.history = history
            .entries()
            .iter()
            .map(HistoryPreference::from)
            .collect();
        Ok(())
    }
    pub fn clear_history(&mut self) {
        self.history.clear();
    }
    pub fn set_history_enabled(&mut self, enabled: bool) {
        self.history_enabled = enabled;
        if !enabled {
            self.clear_history();
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CategoryPreference {
    pub id: String,
    pub name: String,
    /// Canonical builtin id; None indicates a custom suffix category.
    pub builtin: Option<String>,
    pub extensions: Vec<String>,
    pub visible: bool,
}
impl From<Category> for CategoryPreference {
    fn from(c: Category) -> Self {
        Self {
            id: c.id,
            name: c.name,
            builtin: c.builtin.map(|b| b.id().into()),
            extensions: c.extensions,
            visible: c.visible,
        }
    }
}
impl CategoryPreference {
    pub fn value(&self) -> Result<Category, String> {
        let mut value = if let Some(id) = &self.builtin {
            let b = Builtin::from_id(id).ok_or(crate::localization::tr("未知内置分类"))?;
            Category {
                id: self.id.clone(),
                name: self.name.clone(),
                builtin: Some(b),
                extensions: self.extensions.clone(),
                visible: self.visible,
            }
        } else {
            Category::custom(&self.id, &self.name, &self.extensions.join(","))?
        };
        value.visible = self.visible;
        value.validate()?;
        Ok(value)
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedSearchPreference {
    pub text: String,
    pub match_case: bool,
    pub match_path: bool,
    pub regex: bool,
    pub extended: bool,
    pub folder: String,
    pub extensions: String,
    pub size: String,
    pub modified: String,
    pub category_id: String,
    pub sort: String,
    pub descending: bool,
    pub scope_id: String,
    pub directory: String,
}
impl SavedSearchPreference {
    pub fn value(&self) -> Result<SavedSearch, String> {
        let sort = SortColumn::from_id(&self.sort).ok_or(crate::localization::tr("历史排序列无效"))?;
        let search = SavedSearch {
            query: SearchQuery {
                text: self.text.clone(),
                flags: Flags {
                    match_case: self.match_case,
                    match_path: self.match_path,
                    regex: self.regex,
                    extended: self.extended,
                },
                conditions: Conditions {
                    folder: self.folder.clone(),
                    extensions: self.extensions.clone(),
                    size: self.size.clone(),
                    modified: self.modified.clone(),
                },
            },
            category_id: self.category_id.clone(),
            sort: SearchSort {
                column: sort,
                descending: self.descending,
            },
            scope_id: self.scope_id.clone(),
            directory: self.directory.clone(),
        };
        search.validate_stored()?;
        Ok(search)
    }
}
impl From<&SavedSearch> for SavedSearchPreference {
    fn from(s: &SavedSearch) -> Self {
        Self {
            text: s.query.text.clone(),
            match_case: s.query.flags.match_case,
            match_path: s.query.flags.match_path,
            regex: s.query.flags.regex,
            extended: s.query.flags.extended,
            folder: s.query.conditions.folder.clone(),
            extensions: s.query.conditions.extensions.clone(),
            size: s.query.conditions.size.clone(),
            modified: s.query.conditions.modified.clone(),
            category_id: s.category_id.clone(),
            sort: s.sort.column.id().into(),
            descending: s.sort.descending,
            scope_id: s.scope_id.clone(),
            directory: s.directory.clone(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryPreference {
    pub search: SavedSearchPreference,
    pub submitted_ms: u64,
}
impl From<&HistoryEntry> for HistoryPreference {
    fn from(h: &HistoryEntry) -> Self {
        Self {
            search: (&h.search).into(),
            submitted_ms: h.submitted_ms,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preference_roundtrip_retains_conditions_and_disabling_history_erases_it() {
        let mut p = SearchPreferences::default();
        let mut saved = SavedSearch {
            directory: r"E:\samples".into(),
            ..Default::default()
        };
        saved.query.conditions.extensions = "*.pdf".into();
        saved.scope_id = "subtree".into();
        p.record(saved.clone(), 123).unwrap();
        let bytes = serde_json::to_vec(&p).unwrap();
        let mut restored: SearchPreferences = serde_json::from_slice(&bytes).unwrap();
        restored.validate().unwrap();
        assert_eq!(restored.history_value().entries()[0].search, saved);
        restored.set_history_enabled(false);
        assert!(restored.history.is_empty());
        restored.validate().unwrap();
        restored.categories[0].visible = false;
        restored.validate().unwrap();
        restored.categories[1].id = "All".into();
        assert!(restored.validate().is_err());
    }
    #[test]
    fn newly_unsupported_saved_regex_is_retained_but_never_executed_or_upgraded() {
        let mut saved = SavedSearch {
            directory: r"E:\samples".into(),
            ..Default::default()
        };
        saved.query.text = "^.$".into();
        saved.query.flags.regex = true;
        assert!(saved.validate().is_err());
        saved.validate_stored().unwrap();
        let mut prefs = SearchPreferences::default();
        prefs.history.push(HistoryPreference {
            search: (&saved).into(),
            submitted_ms: 1,
        });
        prefs.validate().unwrap();
        let restored: SearchPreferences =
            serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        assert_eq!(restored.history_value().entries()[0].search, saved);
        assert!(
            !restored.history_value().entries()[0]
                .search
                .query
                .flags
                .extended
        );
        assert!(
            restored.history_value().entries()[0]
                .search
                .validate()
                .is_err()
        );
    }
}

#[cfg(test)]
mod resident_pref_tests {
    use super::SearchPreferences;
    #[test] fn old_settings_gain_launcher_but_explicit_opt_out_survives() {
        let legacy:SearchPreferences=serde_json::from_str("{}").unwrap();
        assert!(legacy.keep_launcher_after_close);
        let mut old:crate::Preferences=serde_json::from_str(r#"{"runtime":{"background_after_close":false,"tray_left_action":"show_menu"}}"#).unwrap();
        assert!(old.search.keep_launcher_after_close);
        assert!(!old.runtime.background_after_close);
        assert_eq!(old.runtime.tray_left_action,crate::runtime_preferences::TrayLeftAction::RestoreWindow);
        old.search.keep_launcher_after_close=false;
        let saved:crate::Preferences=serde_json::from_slice(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(!saved.search.keep_launcher_after_close);
        assert_eq!(saved.runtime,old.runtime);
    }
}

#[cfg(test)]
#[test]
fn launcher_game_mode_does_not_replace_saved_shortcuts_or_close_policy() {
    let mut search: SearchPreferences = serde_json::from_str(
        r#"{"global_hotkey":"Ctrl+Alt+F9","clear_launcher_query_on_close":true}"#
    ).unwrap();
    assert!(search.launcher_game_mode);
    search.launcher_game_mode = false;
    let loaded: SearchPreferences = serde_json::from_value(serde_json::to_value(search).unwrap()).unwrap();
    assert!(!loaded.launcher_game_mode);
    assert_eq!(loaded.global_hotkey, "Ctrl+Alt+F9");
    assert!(loaded.clear_launcher_query_on_close);
}
