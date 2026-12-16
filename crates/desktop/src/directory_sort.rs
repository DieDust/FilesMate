//! UI admission/identity only; complete-set sorting stays in the directory actor.
use fm_contracts::{SortKey, ViewOptions};
use fm_query::ordering::{SearchSort, SortColumn};
use fm_settings::{Column, Preferences};
use std::path::{Component, Path, Prefix};

// The displayed folder order can change while a filter is open or while
// its view memory is being captured. A filter must never replay an old sort.
pub(crate) fn folder_order(options: &ViewOptions) -> SearchSort {
    SearchSort {
        column: SortColumn::from_id(options.sort.id()).unwrap_or_default(),
        descending: options.descending,
    }
}

#[cfg(test)]
#[test]
fn filter_keeps_the_visible_order_after_back_navigation() {
    let mut options = ViewOptions {
        sort: SortKey::Size,
        descending: true,
        search: Some(fm_contracts::SearchSnapshot {
            sort: "modified".into(), descending: false, ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(folder_order(&options).column.id(), "size");
    assert!(folder_order(&options).descending);
    options.search = None;
    options.sort = SortKey::Type;
    options.descending = false;
    assert_eq!(folder_order(&options).column.id(), "type");
    assert!(!folder_order(&options).descending);
}

pub(crate) fn configured(preferences: &Preferences, recursive: bool, search: bool) -> Vec<SortKey> {
    preferences.directory_columns(recursive).iter().copied()
        .map(Column::sort_key)
        .filter(|key| !search || SortColumn::from_id(key.id()).is_some())
        .collect()
}

pub(crate) fn search_columns(preferences: &Preferences) -> Vec<SortColumn> {
    preferences.directory_columns(false).iter().filter_map(|column| SortColumn::from_id(column.id())).collect()
}

pub(crate) fn label(column: Column) -> &'static str {
    SortColumn::from_id(column.id()).map_or_else(|| column.label(), |sort|
        fm_settings::localization::tr(sort.label()))
}

pub(crate) fn set_visible(columns: &mut Vec<Column>, column: Column, visible: bool) {
    if visible {
        if !columns.contains(&column) {
            columns.push(column);
        }
    } else if column != Column::Name {
        columns.retain(|item| *item != column);
    }
}

fn commit_columns(preferences: &mut Preferences, columns: Vec<Column>) {
    preferences.columns = columns;
    preferences.view.column_order_customized = true;
}

pub(crate) fn adopt_legacy_columns(preferences: &mut Preferences) {
    use fm_settings::filter_sort_settings::{DEFAULT_SORT_ORDER, Management};
    use fm_settings::view_preferences::column_defaults::LEGACY;
    const MIGRATED: &str = "directory_columns_migrated";
    if preferences.extensions.contains_key(MIGRATED) {
        return;
    }
    let Ok(management) = Management::read(preferences) else { return };
    if management.visible_sort_order.iter().map(String::as_str).eq(DEFAULT_SORT_ORDER) {
        return;
    }
    // Keep layouts that were already customized in the view settings or header.
    if !preferences.view.column_order_customized && preferences.columns == LEGACY {
        let mut columns: Vec<_> = management.visible_sort_order.iter()
            .filter_map(|id| Column::from_id(id)).collect();
        if !columns.contains(&Column::Name) {
            columns.insert(0, Column::Name);
        }
        commit_columns(preferences, columns);
    }
    preferences.extensions.insert(MIGRATED.into(), serde_json::Value::Bool(true));
}
/// Keep the four shipped IDs and direction/group IDs stable when order changes.
pub(crate) fn command_id(key: SortKey) -> u64 {
    match key {
        SortKey::Name => 68500,
        SortKey::Size => 68501,
        SortKey::Modified => 68502,
        SortKey::Type => 68503,
        SortKey::Created => 68504,
        SortKey::Tags => 68505,
        SortKey::Extension => 68506,
        SortKey::Attributes => 68507,
        SortKey::Accessed => 68508,
        SortKey::Location => 68509,
        SortKey::FullPath => 68512,
        SortKey::NameLength => 68513,
        SortKey::ReadOnly => 68514,
        SortKey::Compressed => 68515,
        SortKey::FolderName => 68516,
        SortKey::PathLength => 68517,
        SortKey::Hidden => 68518,
        SortKey::System => 68519,
        SortKey::ArchiveFlag => 68520,
        SortKey::Encrypted => 68521,
    }
}
pub(crate) fn unavailable_for_root(id: &str, root: &Path) -> Option<&'static str> {
    if id != "tags" {
        return None;
    }
    if root.to_str().is_none() {
        return Some(fm_settings::localization::tr("当前配置目录的路径不支持标签排序"));
    }
    // This is the tag repository's configured root, not the browsed directory.
    // The reader rejects UNC URI roots; an absent local DB is a known empty store.
    let local = root.has_root()
        && matches!(root.components().next(),Some(Component::Prefix(p))
        if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)));
    (!local).then_some(fm_settings::localization::tr("当前配置目录不支持标签排序，请使用本地配置目录"))
}
pub(crate) fn unavailable(id: &str) -> Option<&'static str> {
    unavailable_for_root(id, &fm_application::data_directory())
}
pub(crate) fn available(id: &str) -> bool {
    unavailable(id).is_none()
}

impl crate::Browser {
    pub(crate) fn edit_directory_columns(&self, recursive: bool, edit: impl FnOnce(&mut Vec<Column>),
        cx: &mut gpui::Context<Self>) {
        self.preferences.update(cx, |state, cx| {
            if !state.sidebar_writable() { return; }
            let current = state.prefs.directory_columns(recursive);
            let mut next = current.to_vec();
            edit(&mut next);
            if next.as_slice() != current {
                state.change(move |prefs| commit_columns(prefs, next), cx);
            }
        });
        cx.notify();
    }

    pub(crate) fn reset_directory_columns(&self, cx: &mut gpui::Context<Self>) {
        self.preferences.update(cx, |state, cx| {
            if state.sidebar_writable() {
                state.change(|prefs| {
                    prefs.columns = fm_settings::view_preferences::column_defaults::LEGACY.to_vec();
                    prefs.view.column_order_customized = false;
                }, cx);
            }
        });
        cx.notify();
    }

    pub(crate) fn directory_sort_keys(&self, cx: &gpui::App) -> Vec<SortKey> {
        let mut keys = configured(&self.preferences.read(cx).prefs, self.recursive_view(),
            self.tabs[self.active].options.query.is_some());
        if self.tabs[self.active].kind == crate::TabKind::Recycle {
            let supported = [SortKey::Name, SortKey::Type, SortKey::Size, SortKey::Modified, SortKey::Location];
            keys.retain(|key| supported.contains(key));
            for key in supported {
                if !keys.contains(&key) { keys.push(key); }
            }
        }
        keys
    }
    pub(crate) fn directory_sort_label(&self, sort: SortKey) -> &'static str {
        let column = fm_settings::Column::from_id(sort.id()).expect("SortKey canonical ID");
        if self.tabs[self.active].kind == crate::TabKind::Recycle { self.details_column_heading(column) }
        else { label(column) }
    }

    pub(crate) fn choose_directory_sort(&mut self, sort: SortKey, cx: &mut gpui::Context<Self>) {
        self.apply_directory_sort_field(sort, false, cx);
    }

    pub(crate) fn activate_directory_sort(&mut self, sort: SortKey, cx: &mut gpui::Context<Self>) {
        self.apply_directory_sort_field(sort, true, cx);
    }

    fn apply_directory_sort_field(&mut self, sort: SortKey, toggle_current: bool, cx: &mut gpui::Context<Self>) {
        if let Some(reason) = unavailable(sort.id()) {
            self.operation_error(fm_settings::localization::tr(reason).into(), cx);
            return;
        }
        let tab = &self.tabs[self.active];
        if tab.options.query.is_some() && SortColumn::from_id(sort.id()).is_none() { return; }
        let (active, descending) = tab.options.search.as_ref()
            .map_or((tab.options.sort.id(), tab.options.descending), |search| (search.sort.as_str(), search.descending));
        let descending = if toggle_current && active == sort.id() { !descending } else { descending };
        self.set_directory_sort(sort, descending, cx);
    }
    pub(crate) fn set_directory_sort(&mut self, sort: SortKey, descending: bool, cx: &mut gpui::Context<Self>) {
        let tab = &self.tabs[self.active];
        if tab.kind == crate::TabKind::Search {
            if let (Some(view), Some(column)) = (&tab.view, SortColumn::from_id(sort.id())) {
                self.sort_search_header(tab.session.id, crate::search_ui::ResultIdentity::from_view(view), column, descending, cx);
            }
            return;
        }
        let tab = &mut self.tabs[self.active];
        tab.capture_sort_viewport();
        tab.options.sort = sort;
        tab.options.descending = descending;
        if let Some(search) = &mut tab.options.search {
            search.sort = sort.id().into();
            search.descending = descending;
        }
        let order = folder_order(&tab.options);
        if let Some(draft) = &mut tab.search_draft { draft.sort = order; }
        if tab.kind == crate::TabKind::Directory {
            self.search_panel.update(cx, |panel, _| panel.sync_folder_order(order));
        }
        self.commit_directory_sort(cx);
    }
    pub(crate) fn commit_directory_sort(&mut self, cx: &mut gpui::Context<Self>) {
        if self.tabs[self.active].kind == crate::TabKind::Recycle {
            self.refresh_recycle_projection(cx);
        } else {
            self.apply_options(cx);
            self.persist_active_directory_sort(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sort_ids_preserve_original_commands_without_direction_collisions() {
        let mut ids = SortKey::ALL.into_iter().map(command_id).collect::<Vec<_>>();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), SortKey::ALL.len());
        assert!(!ids.contains(&68510));
        assert!(!ids.contains(&68511));
        assert_eq!(command_id(SortKey::Name), 68500);
        assert_eq!(command_id(SortKey::Type), 68503);
    }
    #[test]
    fn visibility_edits_change_the_displayed_columns_and_sort_choices() {
        let mut preferences = Preferences::default();
        let mut columns = preferences.directory_columns(false).to_vec();
        set_visible(&mut columns, Column::Created, false);
        set_visible(&mut columns, Column::Name, false);
        set_visible(&mut columns, Column::Extension, true);
        set_visible(&mut columns, Column::ReadOnly, true);
        commit_columns(&mut preferences, columns);
        assert_eq!(preferences.directory_columns(false), [
            Column::Name, Column::Type, Column::Size, Column::Modified, Column::Tags,
            Column::Extension, Column::ReadOnly,
        ]);
        assert!(configured(&preferences, false, false).contains(&SortKey::ReadOnly));
        assert!(!configured(&preferences, false, true).contains(&SortKey::ReadOnly));
        assert!(!configured(&preferences, false, false).contains(&SortKey::Created));
        assert!(search_columns(&preferences).contains(&SortColumn::Extension));
        preferences.validate().unwrap();
    }

    #[test]
    fn legacy_choices_apply_once_to_an_untouched_layout() {
        let mut preferences = Preferences::default();
        preferences.extensions.insert("filter_sort_management".into(),
            serde_json::json!({"format": 1, "extensions": [], "visible_sort_order": ["extension", "modified"]}));
        let mut customized = preferences.clone();
        commit_columns(&mut customized, vec![Column::Size, Column::Name]);
        adopt_legacy_columns(&mut customized);
        assert_eq!(customized.directory_columns(false), [Column::Size, Column::Name]);
        adopt_legacy_columns(&mut preferences);
        assert_eq!(preferences.directory_columns(false), [Column::Name, Column::Extension, Column::Modified]);
        let defaults = Preferences::default();
        preferences.columns = defaults.columns.clone();
        preferences.view.column_order_customized = false;
        adopt_legacy_columns(&mut preferences);
        assert_eq!(preferences.directory_columns(false), defaults.directory_columns(false));
    }
    #[test]
    fn unc_tag_catalog_is_unavailable_without_disabling_other_sort_fields() {
        for root in [
            r"\\server\share\profile",
            r"\\?\UNC\server\share\profile",
            r"relative\profile",
        ] {
            assert!(unavailable_for_root("tags", Path::new(root)).is_some());
            assert!(unavailable_for_root("created", Path::new(root)).is_none());
        }
        for root in [r"C:\owned-profile", r"\\?\C:\owned-profile"] {
            assert!(unavailable_for_root("tags", Path::new(root)).is_none());
        }
    }
}
