use super::presentation::{DragItem, DragKind};
use super::*;
use fm_settings::Column;

impl Browser {
    pub(super) fn filter_sort_update(
        &self,
        page: &Entity<SettingsUi>,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut State, &mut Context<SettingsUi>) -> Result<(), String>,
    ) {
        page.update(cx, |ui, cx| {
            let Some(state) = ui.filter_sort.as_mut() else {
                return;
            };
            match change(state, cx) {
                Ok(()) => state.error = None,
                Err(error) => state.error = Some(error),
            }
            cx.notify();
        });
        cx.notify();
    }
    pub(super) fn filter_sort_section(
        &self,
        page: &Entity<SettingsUi>,
        section: Section,
        cx: &mut Context<Self>,
    ) {
        self.filter_sort_update(page, cx, |state, cx| {
            state.flush_category(cx)?;
            state.flush_extension(cx)?;
            state.session.as_mut().ok_or(tr("设置尚未加载"))?.section = section;
            Ok(())
        });
    }
    pub(super) fn filter_sort_edit(
        &self,
        page: &Entity<SettingsUi>,
        edit: Edit,
        cx: &mut Context<Self>,
    ) {
        match &edit {
            Edit::SetSortVisible { id, visible } => {
                if let Some(column) = Column::from_id(id) {
                    self.edit_directory_columns(false, |columns| {
                        crate::directory_sort::set_visible(columns, column, *visible);
                    }, cx);
                }
                return;
            }
            Edit::MoveSort { id, to } => {
                if let Some(column) = Column::from_id(id) {
                    self.edit_directory_columns(false, |columns| {
                        if let Some(from) = columns.iter().position(|item| *item == column)
                            && *to < columns.len() {
                            columns.remove(from);
                            columns.insert(*to, column);
                        }
                    }, cx);
                }
                return;
            }
            Edit::ResetSortOrder => {
                self.reset_directory_columns(cx);
                return;
            }
            _ => {}
        }
        self.filter_sort_update(page, cx, move |state, cx| {
            let clear_rename = matches!(&edit, Edit::RemoveExtension {category:None, extension}
                if state.renaming.as_ref()==Some(extension));
            state
                .session
                .as_mut()
                .ok_or(tr("设置尚未加载"))?
                .edit(edit)?;
            if clear_rename {
                state.renaming = None;
                state::set_text(&state.extension, String::new(), cx);
            }
            Ok(())
        });
    }
    pub(super) fn filter_sort_select(
        &self,
        page: &Entity<SettingsUi>,
        id: String,
        cx: &mut Context<Self>,
    ) {
        self.filter_sort_update(page, cx, move |state, cx| state.select(id, cx));
    }
    pub(super) fn filter_sort_new(&self, page: &Entity<SettingsUi>, cx: &mut Context<Self>) {
        self.filter_sort_update(page, cx, |state, cx| state.start_new(cx));
    }
    pub(super) fn filter_sort_remove_category(
        &self,
        page: &Entity<SettingsUi>,
        id: String,
        cx: &mut Context<Self>,
    ) {
        self.filter_sort_update(page, cx, move |state, cx| {
            state.flush_category(cx)?;
            state
                .session
                .as_mut()
                .ok_or(tr("设置尚未加载"))?
                .edit(Edit::RemoveCategory(id))?;
            state.session.as_mut().unwrap().selected_category = None;
            state.load_selected(cx);
            Ok(())
        });
    }
    pub(super) fn filter_sort_remove_suffix(
        &self,
        page: &Entity<SettingsUi>,
        id: String,
        suffix: String,
        cx: &mut Context<Self>,
    ) {
        self.filter_sort_update(page, cx, move |state, cx| {
            state.flush_category(cx)?;
            state
                .session
                .as_mut()
                .ok_or(tr("设置尚未加载"))?
                .edit(Edit::RemoveExtension {
                    category: Some(id),
                    extension: suffix,
                })?;
            state.load_selected(cx);
            Ok(())
        });
    }
    pub(super) fn filter_sort_add_extensions(
        &self,
        page: &Entity<SettingsUi>,
        cx: &mut Context<Self>,
    ) {
        self.filter_sort_update(page, cx, |state, cx| state.flush_extension(cx));
    }
    pub(super) fn filter_sort_rename_extension(
        &self,
        page: &Entity<SettingsUi>,
        extension: String,
        cx: &mut Context<Self>,
    ) {
        self.filter_sort_update(page, cx, move |state, cx| {
            state.flush_extension(cx)?;
            state.renaming = Some(extension.clone());
            state::set_text(&state.extension, format!(".{extension}"), cx);
            Ok(())
        });
    }
    pub(super) fn filter_sort_reset(&self, page: &Entity<SettingsUi>, cx: &mut Context<Self>) {
        let current = self.preferences.read(cx).prefs.clone();
        self.filter_sort_update(page, cx, move |state, cx| state.reset(&current, cx));
    }
    pub(crate) fn filter_sort_save(&self, page: &Entity<SettingsUi>, cx: &mut Context<Self>) {
        let shared = self.preferences.clone();
        self.filter_sort_update(page, cx, move |state, cx| state.save(&shared, cx));
    }
    pub(super) fn filter_sort_drop(
        &self,
        page: &Entity<SettingsUi>,
        kind: DragKind,
        before: Option<String>,
        drag: &DragItem,
        cx: &mut Context<Self>,
    ) {
        if drag.page.entity_id() != page.entity_id() {
            return;
        }
        let key = drag.key.clone();
        if drag.kind != kind || matches!(kind, DragKind::SortShown | DragKind::SortHidden) {
            return;
        }
        self.filter_sort_update(page, cx, move |state, cx| {
            if kind == DragKind::CategoryExtensions {
                state.flush_category(cx)?;
            }
            let session = state.session.as_mut().ok_or(tr("设置尚未加载"))?;
            let keys: Vec<String> = match kind {
                DragKind::Categories => session
                    .draft()
                    .categories()
                    .iter()
                    .map(|c| c.id.clone())
                    .collect(),
                DragKind::CategoryExtensions => session
                    .selected_category
                    .as_ref()
                    .and_then(|id| session.draft().categories().iter().find(|c| &c.id == id))
                    .map(|c| c.extensions.clone())
                    .ok_or(tr("请选择自定义类别"))?,
                DragKind::Extensions => session.draft().management().extensions.clone(),
                DragKind::SortShown | DragKind::SortHidden => unreachable!(),
            };
            let Some(from) = keys.iter().position(|s| s == &key) else {
                return Ok(());
            };
            let to = match before.and_then(|id| keys.iter().position(|s| s == &id)) {
                Some(at) if at == from => return Ok(()),
                Some(at) => {
                    if from < at {
                        at - 1
                    } else {
                        at
                    }
                }
                None => keys.len() - 1,
            };
            let result = session.edit(match kind {
                DragKind::Categories => Edit::MoveCategory { id: key, to },
                DragKind::CategoryExtensions => Edit::MoveExtension {
                    category: session.selected_category.clone(),
                    extension: key,
                    to,
                },
                DragKind::Extensions => Edit::MoveExtension {
                    category: None,
                    extension: key,
                    to,
                },
                DragKind::SortShown | DragKind::SortHidden => unreachable!(),
            });
            if result.is_ok() && kind == DragKind::CategoryExtensions {
                state.load_selected(cx);
            }
            result
        });
    }
}
