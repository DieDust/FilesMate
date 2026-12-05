use crate::{Browser, app_lifecycle, shared_preferences};
use super::super::{appearance::SettingsUi, components::SettingsPickerOption};
use fm_settings::runtime_preferences::TrayLeftAction;
use gpui::{prelude::*, *};

pub(crate) const KEEP_BACKGROUND_LABEL: &str = "关闭窗口后继续后台运行";
pub(crate) const KEEP_BACKGROUND_HELP: &str = "关闭所有文件窗口后释放界面并继续更新索引，可从托盘退出。";

impl Browser {
    pub(super) fn general_runtime_controls(&self, inner: f32, width: f32, page: Entity<SettingsUi>, window: &Window, cx: &mut Context<Self>) -> (Div, Div) {
        if !app_lifecycle::ready(cx) {
            return (
                self.general_unavailable(53405,fm_settings::localization::tr(KEEP_BACKGROUND_LABEL),fm_settings::localization::tr("托盘暂不可用；关闭窗口会正常退出。"),fm_settings::localization::tr("暂不可用"),width,false,window,cx),
                self.general_unavailable(53409,fm_settings::localization::tr("点击托盘图标时"),"",fm_settings::localization::tr("暂不可用"),inner,true,window,cx),
            );
        }
        let prefs = &shared_preferences::entity(cx).read(cx).prefs;
        let tray_action = prefs.tray_left_action();
        let launcher_available = prefs.search_launcher_enabled();
        let toggle = self.settings_toggle(53405, fm_settings::localization::tr(KEEP_BACKGROUND_LABEL),
            prefs.keep_background_after_close(), Self::toggle_background_after_close, cx);
        let d=self.settings_design(cx);
        let background=self.general_row(fm_settings::localization::tr(KEEP_BACKGROUND_LABEL),fm_settings::localization::tr(KEEP_BACKGROUND_HELP),width,d.toggle_width,toggle,cx);
        let options = [
            (53600, TrayLeftAction::RestoreWindow, fm_settings::localization::tr("打开主程序")),
            (53602, TrayLeftAction::OpenLauncher, fm_settings::localization::tr("打开启动器")),
        ];
        let current=options.iter().find(|(_,value,_)|*value==tray_action).unwrap().2;
        let picker=self.settings_picker(53409,fm_settings::localization::tr("点击托盘图标时"),current,options.into_iter().map(|(id,value,title)|SettingsPickerOption {
            id,title:title.into(),selected:value==tray_action,
            enabled: value != TrayLeftAction::OpenLauncher || launcher_available,
            run:std::rc::Rc::new(move|host,cx|host.preferences.update(cx,|s,cx|s.change(|p|p.runtime.tray_left_action=value,cx))),
        }).collect(),page,cx);
        let action_width = d.control_height * (200. / 38.);
        let tray = self.general_row(fm_settings::localization::tr("点击托盘图标时"),"",inner,action_width,picker,cx);
        (background,tray)
    }

    pub(in crate::settings_tab) fn toggle_background_after_close(&mut self, cx: &mut Context<Self>) {
        self.preferences.update(cx, |state, cx| {
            state.change(|prefs| {
                prefs.runtime.keep_background_after_close = Some(!prefs.keep_background_after_close());
            }, cx);
        });
    }
}
