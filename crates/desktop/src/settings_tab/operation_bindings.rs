//! Operation preferences and the read-only backup ledger.
use super::appearance::SettingsUi;
use super::file_pages::controls::FilesChoice;
use crate::{Browser, input, semantic};
use fm_contracts::{TextBuffer, operation_preferences::{ConflictPolicy, DeletePolicy}};
use fm_operations::coordinator::backup;
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::tr;
use gpui::{prelude::*, *};

const HISTORY_LIMIT_LABEL: &str = "操作记录数量";
const HISTORY_LIMIT_INVALID: &str = "请输入 1–32 之间的整数。";

fn history_limit_value(text: &str) -> Option<usize> {
    text.trim().parse::<usize>().ok().filter(|value| (1..=32).contains(value))
}

pub(super) struct OperationHistoryLimit {
    pub(super) input: Entity<input::Input>,
    applied: usize,
    feedback: Option<(String, &'static str)>,
}

impl OperationHistoryLimit {
    pub(super) fn new(
        applied: usize,
        theme: Entity<fm_contracts::ThemeSnapshot>,
        cx: &mut Context<SettingsUi>,
    ) -> Self {
        let input = cx.new(|cx| {
            let mut field = input::Input::new("1–32", theme, cx);
            field.role = input::InputRole::SettingsOverviewControl;
            field.buffer.text = applied.to_string();
            field
        });
        Self { input, applied, feedback: None }
    }

    pub(super) fn reset(&mut self, applied: usize, cx: &mut Context<SettingsUi>) {
        self.applied = applied;
        self.feedback = None;
        self.input.update(cx, |field, cx| {
            field.buffer = TextBuffer::default();
            field.buffer.text = applied.to_string();
            let end = field.buffer.text.len();
            field.buffer.selection = end..end;
            field.buffer.anchor = end;
            cx.notify();
        });
        cx.notify();
    }

    pub(super) fn sync(&mut self, applied: usize, cx: &mut Context<SettingsUi>) {
        if applied != self.applied {
            self.reset(applied, cx);
        }
    }

    pub(super) fn submit(
        &mut self,
        preferences: &Entity<crate::shared_preferences::State>,
        cx: &mut Context<SettingsUi>,
    ) {
        let field = self.input.read(cx);
        if field.buffer.marked.is_some() {
            return;
        }
        let text = field.buffer.text.clone();
        let Some(limit) = history_limit_value(&text) else {
            self.feedback = Some((text, HISTORY_LIMIT_INVALID));
            cx.notify();
            return;
        };
        let accepted = preferences.update(cx, |state, cx| {
            state.change(|prefs| prefs.operations.history_limit = limit, cx);
            state.prefs.operations.history_limit == limit
        });
        if accepted {
            self.reset(limit, cx);
            self.feedback = Some((limit.to_string(), "已应用"));
        } else {
            self.feedback = Some((text, "暂时无法修改设置"));
        }
        cx.notify();
    }
}

impl Browser {
    pub(super) fn settings_operation_rows(
        &self,
        width: f32,
        page: Entity<SettingsUi>,
        cx: &mut Context<Self>,
    ) -> Div {
        let prefs = self.preferences.read(cx).prefs.operations.clone();
        let d = self.settings_design(cx);
        let conflicts = [
            (53432, ConflictPolicy::Ask, tr("每次询问")),
            (53470, ConflictPolicy::Skip, tr("跳过")),
            (53471, ConflictPolicy::KeepBoth, tr("保留两者")),
            (53472, ConflictPolicy::Replace, tr("operation.auto_replace")),
        ];
        let current = conflicts.iter().find(|(_, value, _)| *value == prefs.conflict).unwrap().2;
        let conflict_label = tr("operation.conflict_policy");
        let conflicts = self.files_picker(54700, conflict_label, current,
            conflicts.into_iter().map(|(id, value, label)| {
                (id, label.to_owned(), value == prefs.conflict, FilesChoice::Conflict(value))
            }).collect(), page.clone(), cx);
        let confirm_label = tr("operation.confirm_recycle");
        let confirm_recycle = self.settings_toggle(54701, confirm_label, prefs.delete == DeletePolicy::ConfirmRecycle,
            |host, cx| host.preferences.update(cx, |state, cx| state.change(|prefs| {
                prefs.operations.delete = match prefs.operations.delete {
                    DeletePolicy::Recycle => DeletePolicy::ConfirmRecycle,
                    DeletePolicy::ConfirmRecycle => DeletePolicy::Recycle,
                };
            }, cx)), cx);
        let permanent_label = tr("operation.direct_permanent_delete");
        let permanent_delete = self.settings_toggle(54705, permanent_label, prefs.permanent_delete,
            |host, cx| host.preferences.update(cx, |state, cx| state.change(|prefs| {
                prefs.operations.permanent_delete = !prefs.operations.permanent_delete;
            }, cx)), cx);
        let confirm_permanent_label = tr("operation.confirm_permanent_delete");
        let confirm_permanent = self.settings_toggle(54706, confirm_permanent_label, prefs.confirm_permanent_delete,
            |host, cx| host.preferences.update(cx, |state, cx| state.change(|prefs| {
                prefs.operations.confirm_permanent_delete = !prefs.operations.confirm_permanent_delete;
            }, cx)), cx);
        let progress = self.settings_toggle(53434, tr("显示操作进度"), prefs.show_progress,
            |host, cx| host.preferences.update(cx, |state, cx|
                state.change(|p| p.operations.show_progress = !p.operations.show_progress, cx)), cx);
        let notifications_label = tr("history.card.show_notifications");
        let notifications = self.settings_toggle(54707, notifications_label, prefs.show_notification_cards,
            |host, cx| host.preferences.update(cx, |state, cx|
                state.change(|p| p.operations.show_notification_cards = !p.operations.show_notification_cards, cx)), cx);
        let history_help = if self.operations.read(cx).user_operations {
            tr("1–32 笔；较早记录归档后不可撤销。")
        } else {
            tr("1–32 项；满额时阻止新操作。")
        };

        let editor = &page.read(cx).operation_history_limit;
        let input = editor.input.clone();
        let text = input.read(cx).buffer.text.clone();
        let composing = input.read(cx).buffer.marked.is_some();
        let value = history_limit_value(&text);
        let feedback = editor.feedback.as_ref()
            .filter(|(attempt, _)| attempt == &text)
            .map(|(_, message)| *message);
        let error = if composing {
            None
        } else if feedback == Some("暂时无法修改设置") {
            feedback
        } else if value.is_none() && (!text.trim().is_empty() || feedback.is_some()) {
            Some(HISTORY_LIMIT_INVALID)
        } else {
            None
        };
        input.update(cx, |field, _| {
            field.settings_overview_metrics = Some((d.field, d.control_height));
        });
        let field = semantic::element(
            input.clone(), 54704, 1, Role::TextInput, tr(HISTORY_LIMIT_LABEL),
            Some(semantic::Route::InputEntity(input.clone())), Some(input.read(cx).focus.clone()),
            self.accessibility_frame.as_ref().expect("settings frame"),
        ).value(text);
        let preference_state = self.preferences.clone();
        let apply = self.settings_button(53474,
            tr(if feedback == Some("已应用") { "已应用" } else { "应用" }),
            !composing && value.is_some_and(|limit| limit != prefs.history_limit),
            move |_, cx| page.update(cx, |ui, cx| ui.operation_history_limit.submit(&preference_state, cx)),
            cx,
        );
        let editor_width = 160.;
        let actions = div().w(px(width.min(editor_width))).max_w_full().min_w_0()
            .flex().items_center().justify_end()
            .gap(px(d.card_gap / 2.))
            .child(div().w(px(76.)).max_w(px(76.)).min_w_0().child(field))
            .child(div().flex_none().child(apply));
        let control_width = 174.;
        let danger = self.theme.read(cx).danger;
        div().w_full().min_w_0().flex().flex_col().gap(px(d.card_gap / 3.))
            .when(crate::TRACE.get().is_some(), |body| body.on_children_prepainted(|bounds, _, _|
                super::view_page::view_layout_trace("file-operation-rows", bounds)))
            .child(self.files_row(conflict_label, "", width, control_width, conflicts, cx))
            .child(self.files_line(cx))
            .child(self.files_row(permanent_label, tr("operation.direct_permanent_delete_help"),
                width, d.toggle_width, permanent_delete, cx))
            .child(self.files_line(cx))
            .when(prefs.permanent_delete, |group| group.child(self.files_row(confirm_permanent_label,
                tr("operation.confirm_permanent_delete_help"), width, d.toggle_width, confirm_permanent, cx)))
            .when(!prefs.permanent_delete, |group| group.child(self.files_row(confirm_label, "",
                width, d.toggle_width, confirm_recycle, cx)))
            .child(self.files_line(cx))
            .child(self.files_row(notifications_label, "",
                width, d.toggle_width, notifications, cx))
            .child(self.files_line(cx))
            .child(self.files_row(tr("显示操作进度"), "", width, d.toggle_width, progress, cx))
            .child(self.files_line(cx))
            .child(self.files_row(tr(HISTORY_LIMIT_LABEL), history_help,
                width, editor_width, actions.into_any_element(), cx))
            .when_some(error, |group, message| {
                group.child(self.settings_note(tr(message), cx).text_color(rgb(danger)))
            })
    }

    pub(super) fn settings_completion_notice_toggle(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let enabled = self.preferences.read(cx).prefs.operations.notify;
        let toggle = self.settings_toggle(53410, fm_settings::localization::tr("操作完成提示"), enabled, |host, cx| {
            host.preferences.update(cx, |state, cx| state.change(|p| p.operations.notify = !p.operations.notify, cx));
            if !host.preferences.read(cx).prefs.operations.notify {
                host.operations.update(cx, |hub, cx| { hub.take_operation_notification(); cx.notify(); });
            }
        }, cx);
        self.settings_inline_row(fm_settings::localization::tr("操作完成提示"), fm_settings::localization::tr("在窗口内显示可关闭的完成提醒；关闭后仍显示失败和不确定结果。"), width, toggle, cx)
    }

    pub(super) fn settings_refresh_backup(&mut self, page: Entity<SettingsUi>, cx: &mut Context<Self>) {
        if page.read(cx).backup_task.is_some() { return; }
        let ledger = fm_application::owned_history_directory().join(backup::LEDGER_DIRECTORY);
        let read = cx.background_executor().spawn(async move { backup::inspect_budget(&ledger).map_err(|e| e.to_string()) });
        let weak_page = page.downgrade();
        let task = cx.spawn(async move |_, cx| {
            let result = read.await;
            let Some(page) = weak_page.upgrade() else { return; };
            let _ = page.update(cx, |page, cx| { page.backup_status = Some(result); page.backup_task = None; cx.notify(); });
        });
        page.update(cx, |page, cx| { page.backup_task = Some(task); cx.notify(); });
    }

    pub(super) fn settings_backup_rows(
        &self,
        width: f32,
        page: Entity<SettingsUi>,
        cx: &mut Context<Self>,
    ) -> Div {
        let prefs = self.preferences.read(cx).prefs.clone();
        let d = self.settings_design(cx);
        let enabled = self.settings_toggle(53436, tr("保留本地替换副本"), prefs.file_backup.enabled,
            |host, cx| host.preferences.update(cx, |state, cx|
                state.change(|p| p.file_backup.enabled = !p.file_backup.enabled, cx)), cx);
        let config = self.settings_toggle(52380, tr("自动备份配置"), prefs.backup,
            |host, cx| host.preferences.update(cx, |state, cx|
                state.change(|p| p.backup = !p.backup, cx)), cx);
        let open = page.read(cx).backup_open;
        let loading = page.read(cx).backup_task.is_some();
        let state = page.clone();
        let manage = self.settings_disclosure(53437, tr("管理备份…"), "", open, move |host, cx| {
            let open = state.update(cx, |ui, cx| {
                ui.backup_open = !ui.backup_open;
                cx.notify();
                ui.backup_open
            });
            if open {
                host.settings_refresh_backup(state.clone(), cx);
            }
        }, cx);

        let body = div().w_full().min_w_0().flex().flex_col().gap(px(d.card_gap / 3.))
            .child(self.files_row(tr("保留本地替换副本"), if prefs.file_backup.enabled {
                tr("覆盖同名普通文件时保留副本。")
            } else {
                tr("已关闭；已有副本仍保留。")
            }, width, d.toggle_width, enabled, cx))
            .child(self.files_line(cx))
            .child(self.files_row(tr("自动备份配置"), "", width, d.toggle_width, config, cx))
            .child(div().w_full().min_w_0().flex().items_start()
                .pt(px(d.card_gap / 2.)).gap(px(d.card_gap))
                .when(width < 460., |row| row.flex_col())
                .children(self.configuration_backup_controls(false, cx).map(|controls| {
                    controls.when(width >= 460., |c| c.flex_1())
                }))
                .child(div().min_w_0()
                    .when(width < 460., |c| c.w_full())
                    .when(width >= 460., |c| c.flex_1())
                    .child(manage)));
        if !open {
            return body;
        }

        let refresh_page = page.clone();
        let mut details = div().w_full().min_w_0().flex().flex_col().items_start()
            .gap(px(d.card_gap / 2.)).px(px(d.card_gap)).py(px(d.card_gap / 2.))
            .child(self.settings_note(&fm_settings::localization::format(
                "保留位置：原文件同级目录的 {}。",
                &[("0", backup::DIRECTORY.to_owned())],
            ), cx))
            .child(self.settings_note(&fm_settings::localization::format(
                "固定预算：总计 {} MiB · 单项 {} MiB · 最多 {} 项。",
                &[
                    ("0", (backup::MAX_TOTAL_BYTES / 1048576).to_string()),
                    ("1", (backup::MAX_FILE_BYTES / 1048576).to_string()),
                    ("2", backup::MAX_RETAINED_FILES.to_string()),
                ],
            ), cx))
            .child(self.settings_button(
                53475, if loading { tr("读取中…") } else { tr("刷新用量") }, !loading,
                move |host, cx| host.settings_refresh_backup(refresh_page.clone(), cx), cx,
            ));
        let status = page.read(cx).backup_status.clone();
        match &status {
            Some(Ok(usage)) => {
                details = details.child(self.settings_note(&fm_settings::localization::format(
                    "上次读取：预留 {:.1} / {} MiB · {} / {} 项{}",
                    &[
                        ("0:.1", format!("{:.1}", usage.reserved_bytes as f64 / 1048576.)),
                        ("1", (backup::MAX_TOTAL_BYTES / 1048576).to_string()),
                        ("2", usage.retained_files.to_string()),
                        ("3", backup::MAX_RETAINED_FILES.to_string()),
                        ("4", if usage.at_capacity { tr(" · 已达到预算上限") } else { "" }.to_owned()),
                    ],
                ), cx));
                for (index, location) in usage.locations.iter().enumerate() {
                    let target = location.clone();
                    details = details.child(self.settings_button(
                        55200 + index as u64,
                        &fm_settings::localization::format(
                            "打开保留位置：{}", &[("0", target.path.display().to_string())],
                        ),
                        true,
                        move |host, cx| host.route_verified_directory(host.active, target.clone(),
                            Some(fm_settings::workspace_policy::OpenTarget::NewTab), cx),
                        cx,
                    ));
                }
            }
            Some(Err(error)) => {
                details = details.child(self.settings_note(&fm_settings::localization::format(
                    "无法读取备份用量：{error}", &[("error", error.clone())],
                ), cx));
            }
            None => {
                details = details.child(self.settings_note(if loading { tr("正在读取真实账本。") }
                    else { tr("尚未读取备份账本。") }, cx));
            }
        }
        body.child(details)
    }
}

#[cfg(test)]
mod history_limit_tests {
    use super::history_limit_value;

    #[test]
    fn accepts_only_operation_limits_in_range() {
        assert_eq!(history_limit_value("1"), Some(1));
        assert_eq!(history_limit_value(" 17 "), Some(17));
        assert_eq!(history_limit_value("32"), Some(32));
        for invalid in ["", "0", "33", "-1", "3.5", "abc", "999999999999999999999999"] {
            assert_eq!(history_limit_value(invalid), None, "{invalid}");
        }
    }
}
