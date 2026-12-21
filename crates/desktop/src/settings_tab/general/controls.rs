use super::super::appearance::{SettingsActionState, SettingsUi};
use super::super::design::Design;
use crate::{Browser, input, semantic, ui_catalog::Glyph, ui_style};
use fm_contracts::{TextBuffer, ThemeSnapshot};
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::tr;
use fm_settings::workspace_policy::{AfterClose, OpenTarget, WorkspaceCommand, TAB_TITLE_MAX, RECENT_CLOSED_MAX};
use gpui::{prelude::*, *};

#[derive(Clone, Copy)]
enum Choice { Open(OpenTarget), Close(AfterClose), Limit(usize) }

fn title_limit_value(text: &str) -> Option<Option<u8>> {
    let number = text.trim().parse::<u8>().ok()?;
    (number <= TAB_TITLE_MAX).then(|| (number != 0).then_some(number))
}

pub(in crate::settings_tab) struct TabTitleLimit {
    pub(in crate::settings_tab) input: Entity<input::Input>,
    applied: Option<u8>,
    command: fn(Option<u8>) -> WorkspaceCommand,
}

impl TabTitleLimit {
    pub(in crate::settings_tab) fn new(applied: Option<u8>, command: fn(Option<u8>) -> WorkspaceCommand,
        theme: Entity<ThemeSnapshot>, cx: &mut Context<SettingsUi>) -> Self {
        let input = cx.new(|cx| {
            let mut field = input::Input::new("0", theme, cx);
            field.role = input::InputRole::SettingsOverviewControl;
            field.buffer.text = applied.unwrap_or(0).to_string();
            field
        });
        Self { input, applied, command }
    }

    pub(in crate::settings_tab) fn sync(&mut self, value: Option<u8>, cx: &mut Context<SettingsUi>) {
        if self.applied != value {
            self.applied = value;
            self.input.update(cx, |field, cx| {
                let text = value.unwrap_or(0).to_string();
                let end = text.len();
                field.buffer = TextBuffer { text, selection: end..end, anchor: end, ..Default::default() };
                cx.notify();
            });
            cx.notify();
        }
    }

    pub(in crate::settings_tab) fn submit(&self, preferences: &Entity<crate::shared_preferences::State>, cx: &mut Context<SettingsUi>) {
        let field = self.input.read(cx);
        if field.buffer.marked.is_some() {
            return;
        }
        let Some(limit) = title_limit_value(&field.buffer.text) else { return };
        preferences.update(cx, |state, cx| {
            let mut workspace = state.prefs.workspace.clone();
            if limit != self.applied && workspace.apply((self.command)(limit)).is_ok() {
                state.change(|prefs| prefs.workspace = workspace, cx);
            }
        });
    }
}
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
            (0..=RECENT_CLOSED_MAX).map(|value| (53580 + value as u64, fm_settings::localization::format("{value} 项", &[("value", format!("{}", value))]), value == policy.recent_closed_limit, Choice::Limit(value))).collect(), page.clone(), cx);
        let title = tr("高级标签页");
        let enabled = self.preferences.read(cx).prefs.workspace.advanced_tabs;
        let toggle = self.settings_toggle(53414, title, enabled, |host, cx| {
            let enabled = host.preferences.read(cx).prefs.workspace.advanced_tabs;
            host.settings_workspace_command(WorkspaceCommand::SetAdvancedTabs(!enabled), cx);
        }, cx);
        let advanced = self.general_row(title,
            tr("workspace.advanced_tabs_hint"),
            width, d.toggle_width, toggle, cx).id("settings-advanced-tabs");
        let advanced = self.settings_search_reveal("settings-advanced-tabs", advanced, cx);
        let icons_label = tr("workspace.tabs.show_icons");
        let icons = self.settings_toggle(53422, icons_label,
            self.preferences.read(cx).prefs.workspace.show_tab_icons, |host, cx| {
                let visible = host.preferences.read(cx).prefs.workspace.show_tab_icons;
                host.settings_workspace_command(WorkspaceCommand::SetShowTabIcons(!visible), cx);
            }, cx);
        let icons_row = self.general_row(icons_label, tr("workspace.tabs.show_icons_hint"),
            width, d.toggle_width, icons, cx).id("settings-tab-icons");
        let tab_title_limit = self.tab_title_limit_row(false, width, page.clone(), cx);
        let pane_title_limit = self.tab_title_limit_row(true, width, page, cx);
        let wheel_label = tr("workspace.tabs.wheel_switch");
        let wheel = self.settings_toggle(53418, wheel_label,
            self.preferences.read(cx).prefs.workspace.wheel_switches_tabs, |host, cx| {
                let enabled = host.preferences.read(cx).prefs.workspace.wheel_switches_tabs;
                host.settings_workspace_command(WorkspaceCommand::SetWheelSwitchesTabs(!enabled), cx);
            }, cx);
        let wheel_row = self.general_row(wheel_label, tr("workspace.tabs.wheel_switch_hint"),
            width, d.toggle_width, wheel, cx).id("settings-tab-wheel");
        div().w(px(width)).min_w_0().flex_none().flex().flex_col().gap(px(d.card_gap / 3.))
            .child(self.general_row(fm_settings::localization::tr("打开文件夹的位置"), "", width, action_width, picker, cx))
            .child(self.general_line(cx))
            .child(self.general_row(fm_settings::localization::tr("关闭标签页后"), "", width, action_width, after, cx))
            .child(self.general_line(cx))
            .child(self.general_row(fm_settings::localization::tr("最近关闭记录"), &fm_settings::localization::format("最多 {RECENT_CLOSED_MAX} 项；设为 0 清空最近关闭记录。", &[("RECENT_CLOSED_MAX", format!("{}", RECENT_CLOSED_MAX))]), width, action_width, limit, cx))
            .child(self.general_line(cx))
            .child(self.settings_search_reveal("settings-tab-icons", icons_row, cx))
            .child(self.general_line(cx))
            .child(tab_title_limit)
            .child(self.general_line(cx))
            .child(advanced)
            .child(self.general_line(cx))
            .child(pane_title_limit)
            .child(self.general_line(cx))
            .child(self.settings_search_reveal("settings-tab-wheel", wheel_row, cx))
    }

    fn tab_title_limit_row(&self, pane: bool, width: f32, page: Entity<SettingsUi>, cx: &mut Context<Self>) -> AnyElement {
        let d = self.settings_design(cx);
        let (id, anchor, label_key) = if pane {
            (53416, "settings-pane-tab-title-limit", "workspace.pane_title.limit")
        } else {
            (53419, "settings-tab-title-limit", "workspace.tab_title.limit")
        };
        let control = page.read(cx).tab_title_limit(pane);
        let field = control.input.clone();
        let input = field.read(cx);
        let text = input.buffer.text.clone();
        let focus = input.focus.clone();
        let changed = input.buffer.marked.is_none() && title_limit_value(&text)
            .is_some_and(|value| value != control.applied);
        let label = tr(label_key);
        field.update(cx, |input, _| input.settings_overview_metrics = Some((d.field, d.control_height)));
        let frame = self.accessibility_frame.as_ref().expect("settings frame");
        let editor = semantic::element(field.clone(), id, 1, Role::TextInput, label,
            Some(semantic::Route::InputEntity(field)), Some(focus), frame).value(text);
        let preferences = self.preferences.clone();
        let button = self.settings_button(id + 1, tr("应用"), changed && preferences.read(cx).sidebar_writable(),
            move |_, cx| page.update(cx, |ui, cx| ui.tab_title_limit(pane).submit(&preferences, cx)), cx);
        let actions = div().flex().items_center().justify_end().gap(px(d.card_gap / 2.))
            .child(div().w(px(72.)).min_w_0().child(editor)).child(button);
        let row = self.general_row(label, tr("workspace.pane_title.limit_hint"), width, 158.,
            actions.into_any_element(), cx).id(anchor);
        self.settings_search_reveal(anchor, row, cx).into_any_element()
    }
}
