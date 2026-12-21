//! Home visibility and bounded successful-open references; no filesystem work.
use fm_contracts::{LocatedFile, SystemCommand, SystemOutcome, SystemReport};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const RECENT_LIMIT: usize = 64;
pub const RECENT_BYTES: usize = 128 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Component { QuickAccess, Drives, RecentUsed, RecentClosed, Bookmarks, FrequentFolders }
impl Component {
    // Existing positions identify the switches in settings search and Home customization.
    pub const ALL: [Self; 6] = [Self::QuickAccess, Self::Drives, Self::RecentUsed, Self::RecentClosed, Self::Bookmarks, Self::FrequentFolders];
    pub fn setting_key(self) -> &'static str {
        match self {
            Self::QuickAccess => "workspace.home.show_quick_access",
            Self::Drives => "workspace.home.show_drives",
            Self::RecentUsed => "workspace.home.show_recent_used",
            Self::RecentClosed => "workspace.home.show_recent_closed",
            Self::Bookmarks => "workspace.home.show_bookmarks",
            Self::FrequentFolders => "workspace.home.show_frequent_folders",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::QuickAccess => "快速访问", Self::Drives => "驱动器",
            Self::RecentUsed => "home.recent.used", Self::RecentClosed => "最近关闭", Self::Bookmarks => "书签",
            Self::FrequentFolders => "home.frequent.folders",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentUsed {
    pub file: LocatedFile,
    pub directory: bool,
    pub opened_at_ms: u64,
    #[serde(flatten)]
    pub extensions: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HomePreferences {
    pub show_quick_access: bool,
    pub show_drives: bool,
    pub show_recent_used: bool,
    pub show_recent_closed: bool,
    pub show_bookmarks: bool,
    pub show_frequent_folders: bool,
    /// Most recent successful receipt first. Visibility never deletes history.
    pub recent_used: Vec<RecentUsed>,
    #[serde(flatten)]
    pub extensions: BTreeMap<String, serde_json::Value>,
}
impl Default for HomePreferences {
    fn default() -> Self {
        Self { show_quick_access: false, show_drives: true, show_recent_used: true,
            show_recent_closed: true, show_bookmarks: true, show_frequent_folders: true,
            recent_used: Vec::new(), extensions: BTreeMap::new() }
    }
}
impl HomePreferences {
    pub fn visible(&self, component: Component) -> bool {
        match component { Component::QuickAccess => self.show_quick_access, Component::Drives => self.show_drives,
            Component::RecentUsed => self.show_recent_used, Component::RecentClosed => self.show_recent_closed,
            Component::Bookmarks => self.show_bookmarks, Component::FrequentFolders => self.show_frequent_folders }
    }
    pub fn set_visible(&mut self, component: Component, visible: bool) {
        match component { Component::QuickAccess => self.show_quick_access = visible, Component::Drives => self.show_drives = visible,
            Component::RecentUsed => self.show_recent_used = visible, Component::RecentClosed => self.show_recent_closed = visible,
            Component::Bookmarks => self.show_bookmarks = visible, Component::FrequentFolders => self.show_frequent_folders = visible }
    }
    pub fn reset_visibility(&mut self) {
        let defaults = Self::default();
        for component in Component::ALL { self.set_visible(component, defaults.visible(component)); }
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.recent_used.len() > RECENT_LIMIT { return Err("Home recent item limit exceeded".into()); }
        for (index, item) in self.recent_used.iter().enumerate() {
            fm_contracts::valid_saved_location(&item.file)?;
            if item.opened_at_ms == 0 || item.opened_at_ms > 253_402_300_799_999
                || self.recent_used[..index].iter().any(|old| old.file.id == item.file.id || old.file.path == item.file.path)
                || ["file", "directory", "opened_at_ms"].iter().any(|key| item.extensions.contains_key(*key)) {
                return Err("Invalid Home recent reference".into());
            }
        }
        if ["show_quick_access", "show_drives", "show_recent_used", "show_recent_closed", "show_bookmarks", "show_frequent_folders", "recent_used"]
            .iter().any(|key| self.extensions.contains_key(*key)) {
            return Err("Home extension collides with a known setting".into());
        }
        if serde_json::to_vec(&self.recent_used).map_err(|e| e.to_string())?.len() > RECENT_BYTES {
            return Err("Home recent byte limit exceeded".into());
        }
        Ok(())
    }
    /// A Shell submission is an accepted open, not proof of application editing.
    /// Failed/cancelled/property/copy-path requests never become recent items.
    pub fn record_success(&mut self, report: &SystemReport, now_ms: u64) -> Result<bool, String> {
        if report.request.command != SystemCommand::Open { return Ok(false); }
        let (file, directory) = match &report.outcome {
            SystemOutcome::Submitted if report.request.files.len() == 1 => (report.request.files[0].clone(), false),
            SystemOutcome::Navigate(file) if report.request.files.len() == 1
                && report.request.files[0].id == file.id => (file.clone(), true),
            _ => return Ok(false),
        };
        report.request.validate()?;
        fm_contracts::valid_saved_location(&file)?;
        let mut next = self.clone();
        let retained = next.recent_used.iter().find(|item| item.file.id == file.id).map(|item| item.extensions.clone()).unwrap_or_default();
        next.recent_used.retain(|old| old.file.id != file.id && old.file.path != file.path);
        next.recent_used.insert(0, RecentUsed {file, directory, opened_at_ms: now_ms, extensions: retained});
        next.recent_used.truncate(RECENT_LIMIT);
        while serde_json::to_vec(&next.recent_used).map_err(|e| e.to_string())?.len() > RECENT_BYTES {
            if next.recent_used.len() == 1 { return Err("Home recent reference exceeds byte limit".into()); }
            next.recent_used.pop();
        }
        next.validate()?;
        let changed = next != *self;
        if changed { *self = next; }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_policy::{WorkspaceCommand, WorkspacePreferences};

    #[test]
    fn quick_access_is_opt_in_and_saved_choices_survive_loading() {
        let defaults = HomePreferences::default();
        assert!(!defaults.show_quick_access);
        assert!(defaults.show_frequent_folders);
        assert_eq!(serde_json::from_str::<HomePreferences>("{}").unwrap(), defaults);
        for visible in [true, false] {
            let mut home: HomePreferences = serde_json::from_value(
                serde_json::json!({"show_quick_access": visible})
            ).unwrap();
            assert_eq!(home.show_quick_access, visible);
            assert!(home.show_frequent_folders);
            home.set_visible(Component::FrequentFolders, false);
            assert_eq!(home.show_quick_access, visible);
            let saved = serde_json::to_vec(&home).unwrap();
            assert_eq!(serde_json::from_slice::<HomePreferences>(&saved).unwrap(), home);
        }
    }

    #[test]
    fn workspace_reset_restores_visibility_defaults_and_keeps_history_options() {
        let mut prefs = WorkspacePreferences::default();
        prefs.home.extensions.insert("record_open_history".into(), false.into());
        let original = prefs.home.clone();
        for component in Component::ALL {
            let visible = original.visible(component);
            prefs.apply(WorkspaceCommand::SetHomeComponent(component, !visible)).unwrap();
            assert_eq!(prefs.home.visible(component), !visible);
        }
        prefs.apply(WorkspaceCommand::Reset).unwrap();
        assert_eq!(prefs.home, original);
    }
}
