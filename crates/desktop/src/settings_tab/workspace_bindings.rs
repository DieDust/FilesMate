//! Settings consumers of the workspace owner's commands; no parallel policy store.
use super::{appearance::SettingsUi, category::Category};
use crate::{Browser, TabKind, ui_style};
use fm_settings::workspace_policy::{AfterClose, OpenTarget, StartupTarget, WorkspaceCommand, RECENT_CLOSED_MAX};
use gpui::{prelude::*, *};

impl Browser {
    pub(super) fn settings_workspace_command(&mut self, command: WorkspaceCommand, cx: &mut Context<Self>) {
        if let Err(error) = self.apply_workspace_command(command, cx) {
            self.preferences.update(cx, |state, cx| { state.notice = error; cx.notify(); });
        }
    }

    pub(super) fn settings_pick_startup_directory(&mut self, page: Entity<SettingsUi>, cx: &mut Context<Self>) {
        if page.read(cx).startup_picker.is_some() { return; }
        let session = self.tabs[self.active].session.id;
        let before = self.preferences.read(cx).prefs.workspace.startup.clone();
        let response = crate::file_dialog::prompt_for_paths(PathPromptOptions {
            files: false, directories: true, multiple: false,
            prompt: Some(fm_settings::localization::tr("选择启动文件夹").into()),
        }, cx);
        let weak_page = page.downgrade();
        let task = cx.spawn(async move |host, cx| {
            let response = response.await;
            let _ = host.update(cx, |host, cx| {
                let Some(page) = weak_page.upgrade() else { return; };
                page.update(cx, |page, cx| { page.startup_picker = None; cx.notify(); });
                // A stale dialog must not overwrite another window's newer startup preference.
                if host.tabs.get(host.active).is_none_or(|tab| tab.kind != TabKind::Settings || tab.session.id != session)
                    || host.settings_category(cx) != Category::General.index()
                    || host.preferences.read(cx).prefs.workspace.startup != before { return; }
                let result = match response {
                    Ok(Ok(Some(paths))) if paths.len() == 1 => Ok(Some(paths[0].clone())),
                    Ok(Ok(None)) => Ok(None),
                    Ok(Ok(Some(_))) => Err(fm_settings::localization::tr("请选择一个启动文件夹。").to_owned()),
                    Ok(Err(error)) => Err(fm_settings::localization::format("无法选择启动文件夹：{error}", &[("error", format!("{}", error))])),
                    Err(error) => Err(fm_settings::localization::format("文件夹选择器未返回结果：{error}", &[("error", format!("{}", error))])),
                };
                match result {
                    Ok(Some(path)) => host.settings_workspace_command(WorkspaceCommand::SetStartup(StartupTarget::Directory(path)), cx),
                    Ok(None) => {},
                    Err(error) => host.preferences.update(cx, |state, cx| { state.notice = error; cx.notify(); }),
                }
            });
        });
        page.update(cx, |page, cx| { page.startup_picker = Some(task); cx.notify(); });
    }

    pub(super) fn settings_navigation_policy_rows(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let t = self.theme.read(cx).clone();
        let choice_width = 108. * super::design::Design::standard().text_scale;
        let policy = self.preferences.read(cx).prefs.workspace.navigation;
        let open = [(53406, OpenTarget::CurrentTab, fm_settings::localization::tr("当前标签")), (53460, OpenTarget::NewTab, fm_settings::localization::tr("新标签")), (53461, OpenTarget::NewWindow, fm_settings::localization::tr("新窗口"))];
        let group = ui_style::ChoiceGroup::new("settings-folder-destination", open.iter().find(|(_, value, _)| *value == policy.open_target).map(|(id, _, _)| *id), &t);
        let choices = div().w_full().min_w_0().flex().flex_wrap().gap(px(8.)).children(open.into_iter().map(|(id, value, label)| {
            group.item(id, self.settings_group_selection_tile(id, label, policy.open_target == value, true, choice_width, div(),
                move |host, cx| host.settings_workspace_command(WorkspaceCommand::SetOpenTarget(value), cx), cx))
        }));
        let open = self.settings_keyboard_choices(vec![53406, 53460, 53461], group.finish(choices), cx).into_any_element();
        let close = [(53407, AfterClose::Right, fm_settings::localization::tr("右侧标签")), (53462, AfterClose::Left, fm_settings::localization::tr("左侧标签")), (53463, AfterClose::LastActive, fm_settings::localization::tr("最近使用"))];
        let group = ui_style::ChoiceGroup::new("settings-tab-after-close", close.iter().find(|(_, value, _)| *value == policy.after_close).map(|(id, _, _)| *id), &t);
        let choices = div().w_full().min_w_0().flex().flex_wrap().gap(px(8.)).children(close.into_iter().map(|(id, value, label)| {
            group.item(id, self.settings_group_selection_tile(id, label, policy.after_close == value, true, choice_width, div(),
                move |host, cx| host.settings_workspace_command(WorkspaceCommand::SetAfterClose(value), cx), cx))
        }));
        let close = self.settings_keyboard_choices(vec![53407, 53462, 53463], group.finish(choices), cx).into_any_element();
        let limit = policy.recent_closed_limit;
        let minus = self.settings_button(53408, fm_settings::localization::tr("减少"), limit > 0,
            |host, cx| {
                let value = host.preferences.read(cx).prefs.workspace.navigation.recent_closed_limit.saturating_sub(1);
                host.settings_workspace_command(WorkspaceCommand::SetRecentClosedLimit(value), cx);
            }, cx);
        let plus = self.settings_button(53464, fm_settings::localization::tr("增加"), limit < RECENT_CLOSED_MAX,
            |host, cx| {
                let value = (host.preferences.read(cx).prefs.workspace.navigation.recent_closed_limit + 1).min(RECENT_CLOSED_MAX);
                host.settings_workspace_command(WorkspaceCommand::SetRecentClosedLimit(value), cx);
            }, cx);
        let limit = div().w_full().min_w_0().flex().flex_wrap().items_center().gap(px(8.))
            .child(minus).child(self.settings_note(&fm_settings::localization::format("{limit} 项", &[("limit", format!("{}", limit))]), cx)).child(plus).into_any_element();
        div().flex().flex_col().gap(px(8.))
            .child(self.settings_inline_row(fm_settings::localization::tr("打开文件夹的位置"), fm_settings::localization::tr("用于普通文件夹打开；明确的新标签、新窗口命令仍按命令执行。"), width, open, cx))
            .child(self.settings_inline_row(fm_settings::localization::tr("关闭标签页后"), fm_settings::localization::tr("关闭后台标签不改变当前页面；设置页优先返回进入前的标签。"), width, close, cx))
            .child(self.settings_inline_row(fm_settings::localization::tr("最近关闭记录"), fm_settings::localization::tr("0–16 项；设为 0 会清除记录并停止保留。已有淘汰记录不会随上限增加而恢复。"), width, limit, cx))
    }
}
