use super::super::appearance::{SettingsActionState, SettingsUi};
use super::super::design::Design;
use crate::{Browser, ui_catalog::Glyph, ui_style};
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::tr;
use fm_settings::workspace_policy::{AfterClose, OpenTarget, WorkspaceCommand, RECENT_CLOSED_MAX};
use gpui::{prelude::*, *};

#[derive(Clone, Copy)]
enum Choice { Open(OpenTarget), Close(AfterClose), Limit(usize) }
impl Choice {
    fn command(self) -> WorkspaceCommand {
        match self { Self::Open(value) => WorkspaceCommand::SetOpenTarget(value),
            Self::Close(value) => WorkspaceCommand::SetAfterClose(value),
            Self::Limit(value) => WorkspaceCommand::SetRecentClosedLimit(value) }
    }
}

impl Browser {
    pub(crate) fn close_general_picker(&mut self, cx: &mut Context<Self>) -> bool {
        self.settings_category(cx) == crate::settings_tab::category::Category::General.index() && self.close_active_settings_picker(cx)
    }
    fn general_picker(&self, _key: u8, id: u64, label: &str, current: &str,
        choices: Vec<(u64, String, bool, Choice)>, page: Entity<SettingsUi>, cx: &mut Context<Self>) -> AnyElement {
        let options = choices.into_iter().map(|(id, title, selected, choice)| super::super::components::SettingsPickerOption {
            id, title, selected, enabled: true,
            run: std::rc::Rc::new(move |host, cx| host.settings_workspace_command(choice.command(), cx)),
        }).collect();
        self.settings_picker(id, label, current, options, page, cx)
    }

    pub(super) fn general_navigation_rows(&self, width: f32, page: Entity<SettingsUi>, cx: &mut Context<Self>) -> Div {
        let d = self.settings_design(cx);
        let action_width = d.control_height * (200. / 38.);
        let policy = self.preferences.read(cx).prefs.workspace.navigation;
        let open = [(53506, OpenTarget::CurrentTab, fm_settings::localization::tr("当前标签页")), (53460, OpenTarget::NewTab, fm_settings::localization::tr("新标签页")), (53461, OpenTarget::NewWindow, fm_settings::localization::tr("新窗口"))];
        let value = open.iter().find(|(_, v, _)| *v == policy.open_target).unwrap().2;
        let picker = self.general_picker(0, 53406, fm_settings::localization::tr("打开文件夹的位置"), value,
            open.into_iter().map(|(id, v, label)| (id, label.to_owned(), policy.open_target == v, Choice::Open(v))).collect(), page.clone(), cx);
        let close = [(53507, AfterClose::Right, fm_settings::localization::tr("右侧标签页")), (53462, AfterClose::Left, fm_settings::localization::tr("左侧标签页")), (53463, AfterClose::LastActive, fm_settings::localization::tr("最近使用的标签页"))];
        let value = close.iter().find(|(_, v, _)| *v == policy.after_close).unwrap().2;
        let after = self.general_picker(1, 53407, fm_settings::localization::tr("关闭标签页后"), value,
            close.into_iter().map(|(id, v, label)| (id, label.to_owned(), policy.after_close == v, Choice::Close(v))).collect(), page.clone(), cx);
        let limit = self.general_picker(2, 53408, fm_settings::localization::tr("最近关闭记录"), &fm_settings::localization::format("{} 项", &[("0", format!("{}", policy.recent_closed_limit))]),
            (0..=RECENT_CLOSED_MAX).map(|value| (53580 + value as u64, fm_settings::localization::format("{value} 项", &[("value", format!("{}", value))]), value == policy.recent_closed_limit, Choice::Limit(value))).collect(), page, cx);
        let title = tr("高级标签页");
        let enabled = self.preferences.read(cx).prefs.workspace.advanced_tabs;
        let toggle = self.settings_toggle(53414, title, enabled, |host, cx| {
            let enabled = host.preferences.read(cx).prefs.workspace.advanced_tabs;
            host.settings_workspace_command(WorkspaceCommand::SetAdvancedTabs(!enabled), cx);
        }, cx);
        let advanced = self.general_row(title,
            tr("固定标签页、手动清理闲置标签页，并为各分栏使用独立标签页。"),
            width, d.toggle_width, toggle, cx).id("settings-advanced-tabs");
        let advanced = self.settings_search_reveal("settings-advanced-tabs", advanced, cx);
        div().w(px(width)).min_w_0().flex_none().flex().flex_col().gap(px(d.card_gap / 3.))
            .child(self.general_row(fm_settings::localization::tr("打开文件夹的位置"), "", width, action_width, picker, cx))
            .child(self.general_line(cx))
            .child(self.general_row(fm_settings::localization::tr("关闭标签页后"), "", width, action_width, after, cx))
            .child(self.general_line(cx))
            .child(self.general_row(fm_settings::localization::tr("最近关闭记录"), &fm_settings::localization::format("最多 {RECENT_CLOSED_MAX} 项；设为 0 清空最近关闭记录。", &[("RECENT_CLOSED_MAX", format!("{}", RECENT_CLOSED_MAX))]), width, action_width, limit, cx))
            .child(self.general_line(cx))
            .child(advanced)
    }
}
