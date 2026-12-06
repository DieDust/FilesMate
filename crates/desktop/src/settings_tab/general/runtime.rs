use crate::{Browser, app_lifecycle, shared_preferences};
use super::super::{appearance::SettingsUi, components::SettingsPickerOption};
use fm_settings::{localization::tr, runtime_preferences::TrayLeftAction};
use gpui::{prelude::*, *};

pub(crate) const KEEP_BACKGROUND_LABEL: &str = "关闭窗口后继续后台运行";
pub(crate) const KEEP_BACKGROUND_HELP: &str = "关闭所有文件窗口后继续更新索引。";
pub(crate) const SHOW_TRAY_ICON_CONTROL: u64 = 53517;

impl Browser {
    pub(super) fn general_runtime_controls(
        &self, width: f32, page: Entity<SettingsUi>, window: &Window, cx: &mut Context<Self>,
    ) -> (Div, Div, Div) {
        let prefs = &shared_preferences::entity(cx).read(cx).prefs;
        let show_tray_icon = prefs.runtime.show_tray_icon;
        let keep_background = prefs.keep_background_after_close();
        let tray_action = prefs.tray_left_action();
        let launcher_available = prefs.search_launcher_enabled();
        let d = self.settings_design(cx);
        let background = if app_lifecycle::background_available(cx) {
            let toggle = self.settings_toggle(53405, tr(KEEP_BACKGROUND_LABEL), keep_background,
                Self::toggle_background_after_close, cx);
            self.general_row(tr(KEEP_BACKGROUND_LABEL), tr(KEEP_BACKGROUND_HELP), width, d.toggle_width, toggle, cx)
        } else {
            self.general_unavailable(53405, tr(KEEP_BACKGROUND_LABEL), tr("托盘暂不可用；关闭窗口会正常退出。"),
                tr("暂不可用"), width, false, window, cx)
        };
        let visibility_label = tr("显示托盘图标");
        let visibility = self.settings_toggle(SHOW_TRAY_ICON_CONTROL, visibility_label,
            show_tray_icon, |host, cx| {
                host.preferences.update(cx, |state, cx| {
                    state.change(|prefs| prefs.runtime.show_tray_icon = !prefs.runtime.show_tray_icon, cx);
                });
            }, cx);
        let visibility_help = if show_tray_icon { "" } else { tr("重新打开 FilesMate 可恢复窗口。") };
        let visibility = self.general_row(visibility_label, visibility_help, width, d.toggle_width, visibility, cx);
        let options = [
            (53600, TrayLeftAction::RestoreWindow, tr("打开主程序")),
            (53602, TrayLeftAction::OpenLauncher, tr("打开启动器")),
        ];
        let current = options.iter().find(|(_, value, _)| *value == tray_action).unwrap().2;
        let action_label = tr("点击托盘图标时");
        if !show_tray_icon || !app_lifecycle::tray_ready(cx) {
            let label = if show_tray_icon { tr("暂不可用") } else { current };
            let action = self.general_unavailable(53409, action_label, "", label, width, true, window, cx);
            return (background, visibility, action);
        }
        let picker=self.settings_picker(53409,action_label,current,options.into_iter().map(|(id,value,title)|SettingsPickerOption {
            id,title:title.into(),selected:value==tray_action,
            enabled: value != TrayLeftAction::OpenLauncher || launcher_available,
            run:std::rc::Rc::new(move|host,cx|host.preferences.update(cx,|s,cx|s.change(|p|p.runtime.tray_left_action=value,cx))),
        }).collect(),page,cx);
        let action_width = d.control_height * (200. / 38.);
        let tray = self.general_row(action_label,"",width,action_width,picker,cx);
        (background, visibility, tray)
    }

    pub(in crate::settings_tab) fn toggle_background_after_close(&mut self, cx: &mut Context<Self>) {
        self.preferences.update(cx, |state, cx| {
            state.change(|prefs| {
                prefs.runtime.keep_background_after_close = Some(!prefs.keep_background_after_close());
            }, cx);
        });
    }
}
