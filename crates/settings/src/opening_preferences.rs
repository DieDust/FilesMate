//! Independent file/folder activation settings; no configurable preview hotkey.
use fm_contracts::item_interaction::ItemOpeningMode;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpeningPreferences {
    pub files: ItemOpeningMode,
    pub folders: ItemOpeningMode,
    pub slow_rename: bool,
    pub preserve_extension: bool,
    pub double_click_blank_parent: bool,
}
impl Default for OpeningPreferences {
    fn default() -> Self {
        Self {
            files: ItemOpeningMode::DoubleClick,
            folders: ItemOpeningMode::DoubleClick,
            slow_rename: true,
            preserve_extension: true,
            double_click_blank_parent: true,
        }
    }
}
impl OpeningPreferences {
    pub fn mode(self, directory: bool) -> ItemOpeningMode {
        if directory { self.folders } else { self.files }
    }
    pub fn slow_rename_allowed(self, directory: bool) -> bool {
        self.slow_rename && self.mode(directory) == ItemOpeningMode::DoubleClick
    }
    /// Select the stem in the unchanged full name. Explicit edits of the suffix remain possible.
    pub fn rename_selection(self, name: &str, directory: bool) -> std::ops::Range<usize> {
        let end = if self.preserve_extension && !directory {
            name.rfind('.')
                .filter(|i| *i > 0 && *i + 1 < name.len())
                .unwrap_or(name.len())
        } else {
            name.len()
        };
        0..end
    }
    /// Old ExplorerPreferencesService writes camelCase string enums. Parse both
    /// fields before changing either; unknown values leave the retained source intact.
    pub fn migrate_explorer(&mut self, value: &serde_json::Value) -> Result<(), String> {
        let read = |camel: &str, pascal: &str, fallback| {
            value
                .get(camel)
                .or_else(|| value.get(pascal))
                .filter(|v| !v.is_null())
                .map(|v| serde_json::from_value(v.clone()).map_err(|e| format!("{camel}: {e}")))
                .unwrap_or(Ok(fallback))
        };
        let files = read("fileOpeningMode", "FileOpeningMode", self.files)?;
        let folders = read("folderOpeningMode", "FolderOpeningMode", self.folders)?;
        let boolean = |key: &str, fallback| {
            value
                .get(key)
                .filter(|v| !v.is_null())
                .map(|v| {
                    v.as_bool()
                        .ok_or_else(|| format!("{key} must be a boolean"))
                })
                .unwrap_or(Ok(fallback))
        };
        let slow_rename = boolean("slowRename", self.slow_rename)?;
        let preserve_extension = boolean("preserveExtension", self.preserve_extension)?;
        *self = Self {
            files,
            folders,
            slow_rename,
            preserve_extension,
            ..*self
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_and_folder_settings_are_independent_and_roundtrip_all_nine_pairs() {
        for files in ItemOpeningMode::ALL {
            for folders in ItemOpeningMode::ALL {
                let prefs = OpeningPreferences {
                    files,
                    folders,
                    ..Default::default()
                };
                assert_eq!(prefs.mode(false), files);
                assert_eq!(prefs.mode(true), folders);
                assert_eq!(
                    serde_json::from_slice::<OpeningPreferences>(
                        &serde_json::to_vec(&prefs).unwrap()
                    )
                    .unwrap(),
                    prefs
                );
            }
        }
        assert_eq!(
            serde_json::from_str::<OpeningPreferences>("{}").unwrap(),
            OpeningPreferences::default()
        );
    }
    #[test]
    fn old_explorer_modes_migrate_atomically_and_ignore_obsolete_preview_modes() {
        let mut prefs = OpeningPreferences::default();
        prefs.migrate_explorer(&serde_json::json!({"fileOpeningMode":"SingleClick", "folderOpeningMode":"NameClick", "previewMode":"exclusive", "previewKey":"P"})).unwrap();
        assert_eq!(prefs.files, ItemOpeningMode::SingleClick);
        assert_eq!(prefs.folders, ItemOpeningMode::NameClick);
        let before = prefs;
        assert!(prefs.migrate_explorer(&serde_json::json!({"fileOpeningMode":"DoubleClick", "folderOpeningMode":"unknown"})).is_err());
        assert_eq!(prefs, before);
        prefs
            .migrate_explorer(&serde_json::json!({"FileOpeningMode":"DoubleClick"}))
            .unwrap();
        assert_eq!(prefs.files, ItemOpeningMode::DoubleClick);
        assert_eq!(prefs.folders, ItemOpeningMode::NameClick);
    }
}
