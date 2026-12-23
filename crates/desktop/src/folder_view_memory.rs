//! Folder presentation is saved independently of tabs and live directory queries.
use fm_contracts::ViewOptions;
use fm_settings::directory_sort_memory as legacy;
use fm_settings::view_preferences::{ColumnWidth, IconSize, ViewMode, ViewPreferences};
use fm_settings::Preferences;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::path::{Path, PathBuf};

pub(crate) use legacy::{Scope, Sort};

const KEY: &str = "folder_view_memory_v1";
const LIMIT: usize = 128;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Mode {
    mode: ViewMode,
    icon_size: IconSize,
    list_zoom: u16,
    type_cards_return: Option<ViewMode>,
}

impl Mode {
    fn read(view: &ViewPreferences) -> Self {
        Self { mode: view.mode, icon_size: view.icon_size, list_zoom: view.list_zoom,
            type_cards_return: view.type_cards_return }
    }

    fn apply(&self, view: &mut ViewPreferences) {
        view.mode = self.mode;
        view.icon_size = self.icon_size;
        view.list_zoom = self.list_zoom;
        view.type_cards_return = self.type_cards_return;
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Widths {
    auto_name_width: bool,
    columns: Vec<ColumnWidth>,
}

impl Widths {
    fn read(view: &ViewPreferences) -> Self {
        Self { auto_name_width: view.auto_name_width, columns: view.column_widths.clone() }
    }

    fn apply(self, view: &mut ViewPreferences) {
        view.auto_name_width = self.auto_name_width;
        view.column_widths = self.columns;
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Layout {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mode: Option<Mode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    widths: Option<Widths>,
}

impl Layout {
    fn apply(self, view: &mut ViewPreferences) {
        if let Some(mode) = self.mode { mode.apply(view); }
        if let Some(widths) = self.widths { widths.apply(view); }
    }

    fn is_empty(&self) -> bool { self.mode.is_none() && self.widths.is_none() }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Folder {
    path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sort: Option<Sort>,
    #[serde(default, skip_serializing_if = "Layout::is_empty")]
    layout: Layout,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Memory {
    scope: Scope,
    folders: Vec<Folder>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Previous {
    policy: legacy::Policy,
    folders: Vec<Folder>,
}

fn valid_path(path: &Path) -> bool {
    path.is_absolute() && path.to_str().is_some_and(|text| text.len() <= 1024)
}

impl Memory {
    fn read(prefs: &Preferences) -> Result<Self, String> {
        let memory = if let Some(value) = prefs.extensions.get(KEY) {
            Self::deserialize(value).map_err(|error| error.to_string())?
        } else if let Some(value) = prefs.extensions.get(legacy::KEY) {
            let previous = Previous::deserialize(value).map_err(|error| error.to_string())?;
            Self { scope: previous.policy.scope, folders: previous.folders }
        } else {
            Self { scope: Scope::ThisFolder, folders: Vec::new() }
        };
        if memory.folders.len() > LIMIT || memory.folders.iter().any(|folder| !valid_path(&folder.path)) {
            return Err("Invalid folder view memory".into());
        }
        Ok(memory)
    }

    fn save(self, prefs: &mut Preferences) -> Result<(), String> {
        let value = serde_json::to_value(self).map_err(|error| error.to_string())?;
        prefs.extensions.insert(KEY.into(), value);
        Ok(())
    }

    fn update(&mut self, path: &Path, change: impl FnOnce(&mut Folder)) -> Result<(), String> {
        if !valid_path(path) { return Err("Directory path exceeds view memory limits".into()); }
        let mut folder = self.folders.iter().position(|folder| folder.path == path)
            .map(|index| self.folders.remove(index))
            .unwrap_or_else(|| Folder { path: path.to_owned(), sort: None, layout: Layout::default() });
        change(&mut folder);
        self.folders.push(folder);
        if self.folders.len() > LIMIT { self.folders.remove(0); }
        Ok(())
    }
}

fn header(prefs: &Preferences) -> Result<(Scope, Option<&[Value]>), String> {
    let Some((key, value, scope)) = prefs.extensions.get(KEY).map(|value| (KEY, value, &value["scope"]))
        .or_else(|| prefs.extensions.get(legacy::KEY).map(|value| (legacy::KEY, value, &value["policy"]["scope"])))
    else { return Ok((Scope::ThisFolder, None)); };
    let scope = Scope::deserialize(scope).map_err(|error| format!("{key}.scope · {error}"))?;
    let folders = value["folders"].as_array().filter(|folders| folders.len() <= LIMIT)
        .ok_or_else(|| format!("{key}.folders"))?;
    Ok((scope, Some(folders)))
}

fn record<'a>(prefs: &'a Preferences, path: &Path) -> Option<&'a Value> {
    let (scope, folders) = header(prefs).ok()?;
    if scope != Scope::ThisFolder { return None; }
    let path = path.to_str()?;
    folders?.iter().rev().find(|folder| folder["path"].as_str() == Some(path))
}

/// The window only compares sort choices. Avoid keeping the whole layout
/// JSON or deserializing it again for every tab on each settings change.
#[derive(Clone)]
pub(crate) struct AppliedSort {
    pub default: Sort,
    pub scope: Option<Scope>,
    // None means no valid memory exists. An empty memory still overrides
    // saved tab sort options with the current defaults.
    folders: Option<std::collections::BTreeMap<String, Sort>>,
}

impl AppliedSort {
    pub fn read(prefs: &Preferences) -> Self {
        let default = legacy::default_sort(prefs);
        let (scope, rows) = match header(prefs) {
            Ok((scope, rows)) => (Some(scope), rows),
            Err(_) => (None, None),
        };
        let folders = rows.map(|rows| {
            let mut map = std::collections::BTreeMap::new();
            if scope == Some(Scope::ThisFolder) {
                for row in rows {
                    if let Some(path) = row["path"].as_str() {
                        // Like record(), the last entry wins, including a
                        // newer layout-only entry with no explicit sort.
                        map.insert(path.to_owned(), Sort::deserialize(&row["sort"]).unwrap_or(default));
                    }
                }
            }
            map
        });
        Self { default, scope, folders }
    }

    pub fn has_memory(&self) -> bool { self.folders.is_some() }

    pub fn folder_sort(&self, path: &Path) -> Sort {
        self.folders.as_ref().and_then(|rows| rows.get(path.to_str()?))
            .copied().unwrap_or(self.default)
    }
}

pub(crate) fn scope(prefs: &Preferences) -> Result<Scope, String> {
    header(prefs).map(|(scope, _)| scope)
}

pub(crate) fn has_memory(prefs: &Preferences) -> bool {
    header(prefs).is_ok_and(|(_, folders)| folders.is_some())
}

pub(crate) fn set_scope(prefs: &mut Preferences, scope: Scope) -> Result<(), String> {
    let mut memory = Memory::read(prefs)?;
    memory.scope = scope;
    memory.save(prefs)
}

pub(crate) fn folder_sort(prefs: &Preferences, path: &Path) -> Sort {
    record(prefs, path).and_then(|folder| Sort::deserialize(&folder["sort"]).ok())
        .unwrap_or_else(|| legacy::default_sort(prefs))
}

pub(crate) fn options(prefs: &Preferences, path: Option<&Path>) -> ViewOptions {
    let mut view = ViewOptions { show_hidden: prefs.view.show_hidden, ..Default::default() };
    path.map_or_else(|| legacy::default_sort(prefs), |path| folder_sort(prefs, path)).apply(&mut view);
    view
}

pub(crate) fn remember_sort(prefs: &mut Preferences, path: &Path, sort: Sort) -> Result<(), String> {
    let mut memory = Memory::read(prefs)?;
    if memory.scope == Scope::AllFolders {
        prefs.sort = sort.key;
        prefs.descending = sort.descending;
        prefs.view.grouping = sort.grouping;
        return Ok(());
    }
    memory.update(path, |folder| folder.sort = Some(sort))?;
    memory.save(prefs)
}

pub(crate) fn view<'a>(prefs: &'a Preferences, path: Option<&Path>) -> Cow<'a, ViewPreferences> {
    if let Some(layout) = path.and_then(|path| record(prefs, path))
        .and_then(|folder| Layout::deserialize(&folder["layout"]).ok()) {
        let mut effective = prefs.view.clone();
        layout.apply(&mut effective);
        if effective.validate().is_ok() { return Cow::Owned(effective); }
    }
    Cow::Borrowed(&prefs.view)
}

pub(crate) fn change_view(
    prefs: &mut Preferences, path: Option<&Path>, edit: impl FnOnce(&mut ViewPreferences),
) -> Result<(), String> {
    let Some(path) = path else { edit(&mut prefs.view); return Ok(()); };
    let mut memory = Memory::read(prefs)?;
    if memory.scope == Scope::AllFolders { edit(&mut prefs.view); return Ok(()); }
    let before = view(prefs, Some(path));
    let mut after = before.as_ref().clone();
    edit(&mut after);
    after.validate()?;
    let mode = Mode::read(&after);
    let widths = Widths::read(&after);
    let mode = (mode != Mode::read(&before)).then_some(mode);
    let widths = (widths != Widths::read(&before)).then_some(widths);
    if mode.is_none() && widths.is_none() { return Ok(()); }
    memory.update(path, |folder| {
        if let Some(mode) = mode { folder.layout.mode = Some(mode); }
        if let Some(widths) = widths { folder.layout.widths = Some(widths); }
    })?;
    memory.save(prefs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::{EntryGrouping, SortKey};
    use fm_settings::Column;

    fn directory(name: &str) -> PathBuf {
        std::env::temp_dir().join(name)
    }

    fn modified() -> Sort {
        Sort { key: SortKey::Modified, descending: true, grouping: EntryGrouping::Mixed }
    }

    #[test]
    fn separate_folders_restore_sort_widths_and_icon_modes_after_reload() {
        let mut prefs = Preferences::default();
        let first = directory("folder-a");
        let second = directory("folder-b");
        assert_eq!(scope(&prefs), Ok(Scope::ThisFolder));
        remember_sort(&mut prefs, &first, modified()).unwrap();
        change_view(&mut prefs, Some(&first), |view| {
            view.mode = ViewMode::Icons;
            view.icon_size = IconSize::Large;
        }).unwrap();
        change_view(&mut prefs, Some(&first), |view| {
            view.auto_name_width = false;
            view.set_width(Column::Name, 480.);
            view.set_width(Column::Modified, 194.);
        }).unwrap();
        change_view(&mut prefs, Some(&second), |view| {
            view.mode = ViewMode::List;
            view.list_zoom = 120;
        }).unwrap();
        let saved = serde_json::to_vec(&prefs).unwrap();
        let prefs: Preferences = serde_json::from_slice(&saved).unwrap();
        assert_eq!(folder_sort(&prefs, &first), modified());
        assert_eq!(folder_sort(&prefs, &second), legacy::default_sort(&prefs));
        let first_view = view(&prefs, Some(&first));
        assert_eq!((first_view.mode, first_view.icon_size), (ViewMode::Icons, IconSize::Large));
        assert_eq!(first_view.width(Column::Name), 480.);
        assert_eq!(first_view.width(Column::Modified), 194.);
        let second_view = view(&prefs, Some(&second));
        assert_eq!((second_view.mode, second_view.list_zoom), (ViewMode::List, 120));
        assert_eq!(second_view.width(Column::Name), prefs.view.width(Column::Name));
    }

    #[test]
    fn shared_edit_applies_to_both_folders_and_separate_values_survive_the_switch() {
        let mut prefs = Preferences::default();
        let first = directory("folder-a");
        let second = directory("folder-b");
        change_view(&mut prefs, Some(&first), |view| view.set_width(Column::Name, 480.)).unwrap();
        remember_sort(&mut prefs, &first, modified()).unwrap();
        set_scope(&mut prefs, Scope::AllFolders).unwrap();
        let shared = Sort { key: SortKey::Size, descending: false, grouping: EntryGrouping::Mixed };
        remember_sort(&mut prefs, &second, shared).unwrap();
        change_view(&mut prefs, Some(&second), |view| {
            view.mode = ViewMode::Icons;
            view.icon_size = IconSize::Small;
            view.set_width(Column::Name, 350.);
        }).unwrap();
        for folder in [&first, &second] {
            assert_eq!(folder_sort(&prefs, folder), shared);
            assert_eq!(view(&prefs, Some(folder)).width(Column::Name), 350.);
            assert_eq!(view(&prefs, Some(folder)).icon_size, IconSize::Small);
        }
        set_scope(&mut prefs, Scope::ThisFolder).unwrap();
        assert_eq!(folder_sort(&prefs, &first), modified());
        assert_eq!(view(&prefs, Some(&first)).width(Column::Name), 480.);
        // The folder only changed a column. Its view mode still follows the default.
        assert_eq!(view(&prefs, Some(&first)).mode, ViewMode::Icons);
    }

    #[test]
    fn applied_sorts_match_live_defaults_legacy_overrides_and_invalid_records() {
        let mut prefs = Preferences::default();
        let first = directory("A");
        let second = directory("B");
        let check = |p: &Preferences| {
            let applied = AppliedSort::read(p);
            assert_eq!(applied.scope, scope(p).ok());
            assert_eq!(applied.has_memory(), has_memory(p));
            for path in [&first, &second] {
                assert_eq!(applied.folder_sort(path), folder_sort(p, path));
            }
        };
        check(&prefs);
        legacy::remember(&mut prefs, &first, modified()).unwrap();
        check(&prefs);
        set_scope(&mut prefs, Scope::ThisFolder).unwrap();
        check(&prefs);
        let extra = serde_json::json!({"path": first, "layout": {}});
        prefs.extensions.get_mut(KEY).unwrap()["folders"].as_array_mut().unwrap().push(extra);
        check(&prefs);
        prefs.extensions.get_mut(KEY).unwrap()["scope"] = serde_json::json!("all_folders");
        check(&prefs);
        prefs.extensions.get_mut(KEY).unwrap()["folders"] = Value::Null;
        check(&prefs);
    }

    #[test]
    fn old_scope_and_records_survive_saving_new_view_memory() {
        let mut prefs = Preferences::default();
        let first = directory("old-folder");
        legacy::remember(&mut prefs, &first, modified()).unwrap();
        legacy::set_policy(&mut prefs, legacy::Policy { enabled: false, scope: Scope::ThisFolder }).unwrap();
        let original = prefs.extensions[legacy::KEY].clone();
        assert_eq!(scope(&prefs), Ok(Scope::ThisFolder));
        assert_eq!(folder_sort(&prefs, &first), modified());
        change_view(&mut prefs, Some(&first), |view| view.set_width(Column::Name, 412.)).unwrap();
        assert_eq!(folder_sort(&prefs, &first), modified());
        assert_eq!(prefs.extensions[legacy::KEY], original);
    }
}
