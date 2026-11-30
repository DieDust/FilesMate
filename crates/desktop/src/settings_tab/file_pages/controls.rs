//! Compact presenters for existing preference values. No schema or file-operation implementation.
use super::super::{
    appearance::{SettingsActionState, SettingsUi},
    components::SettingsPickerOption,
    filter_sort_binding::Section,
};
use crate::{Browser, ui_catalog::Glyph, ui_style};
use fm_contracts::{EntryGrouping, SortKey, operation_preferences::{ConflictPolicy, DeletePolicy}};
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::tr;
use gpui::{prelude::*, *};
use std::rc::Rc;

#[derive(Clone, Copy)]
pub(crate) enum FilesChoice {
    Conflict(ConflictPolicy),
    Delete(DeletePolicy),
    Group(EntryGrouping),
    Sort(SortKey),
    Descending(bool),
}
impl FilesChoice {
    fn apply(self, p: &mut fm_settings::Preferences) {
        match self {
            Self::Conflict(value) => p.operations.conflict = value,
            Self::Delete(value) => p.operations.delete = value,
            Self::Group(value) => p.view.grouping = value,
            Self::Sort(value) => p.sort = value,
            Self::Descending(value) => p.descending = value,
        }
    }
}
impl Browser {
    pub(crate) fn files_line(&self, cx: &App) -> Div {
        self.settings_divider(cx)
    }
    pub(crate) fn files_row(&self, title: &str, detail: &str, width: f32, action_width: f32, action: AnyElement, cx: &App) -> Div {
        self.settings_content_row(title, detail, width, action_width, action, cx)
    }
    /// Page-specific values only. The shared owner supplies the picker paint/lifetime/focus API.
    /// See FILES-PAGE-SHARED-INTERFACES.json; this is deliberately not another popup renderer.
    pub(crate) fn files_picker(&self, id: u64, label: &str, current: &str,
        choices: Vec<(u64, String, bool, FilesChoice)>, page: Entity<SettingsUi>, cx: &mut Context<Self>) -> AnyElement {
        let options = choices.into_iter().map(|(id, title, selected, choice)| SettingsPickerOption {
            id, title, selected, enabled: true,
            run: Rc::new(move |host, cx| host.preferences.update(cx, |state, cx| state.change(|p| choice.apply(p), cx))),
        }).collect();
        self.settings_picker(id, label, current, options, page, cx)
    }
    pub(crate) fn files_sorting_group(&self, width: f32, page: Entity<SettingsUi>, cx: &mut Context<Self>) -> Div {
        let (grouping, sort_key, descending) = {
            let prefs = &self.preferences.read(cx).prefs;
            (prefs.view.grouping, prefs.sort, prefs.descending)
        };
        let d = self.settings_design(cx);
        let theme = self.theme.read(cx).clone();
        let grouping_label = tr("排列顺序");
        let sort_label = tr("排序方式");
        let direction_label = tr("排序方向");

        let groups = [
            (52110, EntryGrouping::FoldersFirst, tr("文件夹在上")),
            (52111, EntryGrouping::Mixed, tr("混排")),
            (52112, EntryGrouping::FilesFirst, tr("文件在上")),
        ];
        let current_group = groups.iter().find(|(_, value, _)| *value == grouping).unwrap().2;
        let group_picker = self.files_picker(54702, grouping_label, current_group,
            groups.into_iter().map(|(id, value, label)| {
                (id, label.to_owned(), value == grouping, FilesChoice::Group(value))
            }).collect(), page.clone(), cx);

        let mut sorts = vec![
            (52150, SortKey::Name, tr("名称")),
            (52151, SortKey::Modified, tr("修改日期")),
            (52152, SortKey::Type, tr("类型")),
            (52153, SortKey::Size, tr("大小")),
        ];
        let current_sort = match sorts.iter().find(|(_, value, _)| *value == sort_key) {
            Some((_, _, label)) => *label,
            None => {
                // An existing profile can use an extended heading from the directory sort menu.
                let label = fm_settings::Column::from_id(sort_key.id())
                    .map_or(sort_key.id(), crate::directory_sort::label);
                sorts.push((52157, sort_key, label));
                label
            }
        };
        let sort_picker = self.files_picker(54703, sort_label, current_sort,
            sorts.into_iter().map(|(id, value, label)| {
                (id, label.to_owned(), value == sort_key, FilesChoice::Sort(value))
            }).collect(), page.clone(), cx);

        let ascending_label = tr("升序");
        let descending_label = tr("降序");
        let direction = self.files_picker(52154, direction_label,
            if descending { descending_label } else { ascending_label },
            [(52155, false, ascending_label), (52156, true, descending_label)]
                .into_iter().map(|(id, value, label)| {
                    (id, label.to_owned(), value == descending, FilesChoice::Descending(value))
                }).collect(), page, cx);

        let rules_label = tr("排序规则");
        let configure_sort = self.settings_visual_action(
            74781, rules_label, Role::Button, SettingsActionState::Checked(false), true,
            div().w_full().min_w_0().min_h(px(d.control_height)).flex().items_center()
                .px(px(d.card_gap / 2.)).gap(px(d.card_gap / 2.))
                .rounded(px(ui_style::CornerRadii::new(&theme).row))
                .child(ui_style::glyph(Glyph::Sort, d.field, theme.muted))
                .child(self.settings_subtitle(rules_label, cx).flex_1())
                .child(ui_style::glyph(Glyph::ChevronRight, d.field, theme.muted)),
            |host, cx| host.open_filter_sort_settings(Section::SortItems, false, cx), cx,
        );
        let picker_width = 174.;
        div().w_full().min_w_0().flex().flex_col().gap(px(d.card_gap / 3.))
            .child(self.files_row(grouping_label, "", width, picker_width, group_picker, cx))
            .child(self.files_line(cx))
            .child(self.files_row(sort_label, "", width, picker_width, sort_picker, cx))
            .child(self.files_line(cx))
            .child(self.files_row(direction_label, "", width, picker_width, direction, cx))
            .child(self.files_line(cx))
            .child(configure_sort)
    }
}
