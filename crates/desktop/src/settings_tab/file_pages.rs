//! Complete Files and Folders page; existing models and operation services remain the owners.
pub(super) mod controls;
mod new_types;
use crate::{Browser, ui_catalog::Glyph, ui_style};
use fm_contracts::item_interaction::ItemOpeningMode;
use gpui::{prelude::*, *};
use super::appearance::SettingsUi;

impl Browser {
    pub(super) fn toggle_blank_parent(&mut self, cx: &mut Context<Self>) {
        self.preferences.update(cx, |state, cx| state.change(|p| {
            p.opening.double_click_blank_parent = !p.opening.double_click_blank_parent;
        }, cx));
    }

    fn files_card(&self, id: &'static str, title: &str, icon: Glyph, width: f32, body: impl IntoElement, cx: &App) -> Stateful<Div> {
        self.settings_card_with_icon(id, title, Some(icon), width, body, cx)
            .when(crate::TRACE.get().is_some(), |d| d.child(canvas(
                move |bounds, _, _| super::view_page::view_layout_trace(id, vec![bounds]), |_, _, _, _| {},
            ).absolute().left(px(0.)).top(px(0.)).size_full()))
    }
    fn settings_opening_row(&self, directory: bool, width: f32, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        let selected = self.preferences.read(cx).prefs.opening.mode(directory);
        let base = if directory { 52990 } else { 52980 };
        let group = ui_style::ChoiceGroup::new(
            if directory { "folder-opening" } else { "file-opening" },
            Some(base + ItemOpeningMode::ALL.into_iter().position(|mode| mode == selected).unwrap_or(0) as u64),
            &t,
        );
        let labels = ItemOpeningMode::ALL.map(|mode| fm_settings::localization::tr(mode.label()));
        let actions_width = self.settings_choice_row_width(&labels, window, cx);
        let inline = !d.content_row(width, actions_width).stacked;
        let choices = div().w_full().min_w_0().flex().gap(px(d.card_gap / 2.))
            .when(inline, |row| row.justify_end())
            .when(!inline, |row| row.flex_wrap())
            .children(
                ItemOpeningMode::ALL.into_iter().zip(labels).enumerate().map(|(index, (mode, label))| {
                    let id = base + index as u64;
                    group.item(id, self.settings_radio_choice(
                        id, label, selected == mode,
                        move |host, cx| {
                            host.item_interaction.cancel_context();
                            host.workspace_policy.cancel_rename();
                            host.preferences.update(cx, |state, cx| state.change(|p| {
                                if directory { p.opening.folders = mode; } else { p.opening.files = mode; }
                            }, cx));
                        }, cx,
                    ))
                }),
            );
        let actions = self.settings_keyboard_choices((base..base + 3).collect(), group.finish(choices), cx);
        let title = fm_settings::localization::tr(if directory { "文件夹打开方式" } else { "文件打开方式" });
        self.settings_content_row(title, "", width, actions_width, actions.into_any_element(), cx)
    }
    pub(crate) fn render_settings_files_page(&self, width: f32, page: Entity<SettingsUi>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let d = self.settings_design(cx);
        let inner = (width - d.card_padding * 2. - 2.).max(0.);
        let toggle_width = d.toggle_width;
        let p = self.preferences.read(cx).prefs.clone();
        let rename_available = p.opening.files == ItemOpeningMode::DoubleClick || p.opening.folders == ItemOpeningMode::DoubleClick;
        let slow_rename = self.settings_toggle_available(53430, fm_settings::localization::tr("再次单击名称重命名"), p.opening.slow_rename, rename_available, |host, cx| {
            host.item_interaction.cancel_context(); host.workspace_policy.cancel_rename();
            host.preferences.update(cx, |state, cx| state.change(|p| p.opening.slow_rename = !p.opening.slow_rename, cx));
        }, cx);
        let preserve = self.settings_toggle(53431, fm_settings::localization::tr("保留文件扩展名"), p.opening.preserve_extension, |host, cx| {
            host.workspace_policy.cancel_rename();
            host.preferences.update(cx, |state, cx| state.change(|p| p.opening.preserve_extension = !p.opening.preserve_extension, cx));
        }, cx);
        let blank_title = fm_settings::localization::tr("opening.blank_parent");
        let blank_parent = self.settings_toggle(53438, blank_title, p.opening.double_click_blank_parent,
            Browser::toggle_blank_parent, cx);
        let blank_row = self.files_row(blank_title, fm_settings::localization::tr("opening.blank_parent_hint"),
            inner, toggle_width, blank_parent, cx).id("settings-blank-parent");
        let hover_path_title = fm_settings::localization::tr("悬停时显示文件完整路径");
        let hover_path = self.settings_toggle(52155, hover_path_title, p.show_file_path_tooltip, |host, cx| {
            host.preferences.update(cx, |state, cx| state.change(|p| {
                p.show_file_path_tooltip = !p.show_file_path_tooltip;
            }, cx));
        }, cx);
        let hover_path_row = self.files_row(hover_path_title, "", inner, toggle_width, hover_path, cx)
            .id("settings-full-path-hover");
        let opening = div().w_full().min_w_0().flex_none().flex().flex_col().gap(px(d.card_gap / 3.))
            .child(self.settings_opening_row(false, inner, window, cx))
            .child(self.files_line(cx))
            .child(self.settings_opening_row(true, inner, window, cx))
            .child(self.files_line(cx))
            .child(self.settings_search_reveal("settings-blank-parent", blank_row, cx))
            .child(self.files_line(cx))
            .child(self.files_row(fm_settings::localization::tr("再次单击名称重命名"), if rename_available { "" } else { fm_settings::localization::tr("当前打开方式不使用此规则；保留原设置。") }, inner, toggle_width, slow_rename, cx))
            .child(self.files_line(cx))
            .child(self.files_row(fm_settings::localization::tr("保留文件扩展名"), fm_settings::localization::tr("重命名先选中名称主体，仍可修改后缀。"), inner, toggle_width, preserve, cx))
            .child(self.files_line(cx))
            .child(self.settings_search_reveal("settings-full-path-hover", hover_path_row, cx));
        let new_types = self.render_new_file_types(inner, page.clone(), window, cx);
        let operations = self.settings_operation_rows(inner, page.clone(), cx);
        let backup = self.settings_backup_rows(inner, page.clone(), cx);
        let sorting = self.files_sorting_group(inner, page.clone(), cx);
        let reset = self.settings_button(53439, fm_settings::localization::tr("恢复本页默认设置"), true, move |host, cx| {
            let defaults = fm_settings::Preferences::default();
            host.item_interaction.cancel_context(); host.workspace_policy.cancel_rename();
            host.close_settings_picker(page.clone(), cx);
            host.preferences.update(cx, |state, cx| state.change(|p| {
                p.opening = defaults.opening; p.new_file_types = defaults.new_file_types;
                p.backup = defaults.backup; p.sort = defaults.sort; p.descending = defaults.descending;
                p.view.grouping = defaults.view.grouping;
                p.show_file_path_tooltip = defaults.show_file_path_tooltip;
                p.operations.conflict = defaults.operations.conflict; p.operations.delete = defaults.operations.delete;
                p.operations.show_progress = defaults.operations.show_progress; p.operations.history_limit = defaults.operations.history_limit;
                p.operations.show_notification_cards = defaults.operations.show_notification_cards;
                p.file_backup = defaults.file_backup;
            }, cx));
            let limit = host.preferences.read(cx).prefs.operations.history_limit;
            page.update(cx, |ui, cx| ui.operation_history_limit.reset(limit, cx));
        }, cx);
        self.settings_sections(cx)
            .child(self.files_card("settings-opening", fm_settings::localization::tr("打开与重命名"), Glyph::Folder, width, opening, cx))
            .child(self.files_card("settings-file-order", fm_settings::localization::tr("排列与排序"), Glyph::Sort, width, sorting, cx))
            .child(self.files_card("settings-file-operations", fm_settings::localization::tr("文件操作"), Glyph::Copy, width, operations, cx))
            .child(self.files_card("settings-new-types", fm_settings::localization::tr("新建类型"), Glyph::Open, width, new_types, cx))
            .child(self.files_card("settings-config-backup", fm_settings::localization::tr("备份与安全"), Glyph::Undo, width, backup, cx))
            .child(div().w_full().min_w_0().flex().justify_end().child(reset)).into_any_element()
    }
}
