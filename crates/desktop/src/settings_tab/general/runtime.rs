use crate::{Browser, app_lifecycle, shared_preferences};
use super::super::{appearance::SettingsUi, components::SettingsPickerOption};
use fm_settings::runtime_preferences::TrayLeftAction;
use gpui::{prelude::*, *};

impl Browser {
    pub(super) fn general_runtime_controls(&self, inner: f32, width: f32, page: Entity<SettingsUi>, window: &Window, cx: &mut Context<Self>) -> (Div, Div) {
        if !app_lifecycle::ready(cx) {
            return (
                self.general_unavailable(53405,fm_settings::localization::tr("关闭窗口后继续后台运行"),fm_settings::localization::tr("托盘暂不可用；关闭窗口会正常退出。"),fm_settings::localization::tr("暂不可用"),width,false,window,cx),
                self.general_unavailable(53409,fm_settings::localization::tr("点击托盘图标时"),fm_settings::localization::tr("托盘就绪后可选择恢复窗口或显示菜单。"),fm_settings::localization::tr("暂不可用"),inner,true,window,cx),
            );
        }
        let preferences=shared_preferences::entity(cx).read(cx).prefs.runtime;
        let toggle=self.settings_toggle(53405,fm_settings::localization::tr("关闭窗口后继续后台运行"),preferences.background_after_close,|host,cx| {
            host.preferences.update(cx,|s,cx|s.change(|p|p.runtime.background_after_close=!p.runtime.background_after_close,cx));
        },cx);
        let d=self.settings_design(cx);
        let background=self.general_row(fm_settings::localization::tr("关闭窗口后继续后台运行"),fm_settings::localization::tr("关闭时隐藏到托盘，后台任务继续；可从托盘明确退出。"),width,d.toggle_width,toggle,cx);
        let options=[(53600,TrayLeftAction::RestoreWindow,fm_settings::localization::tr("恢复窗口")),(53601,TrayLeftAction::ShowMenu,fm_settings::localization::tr("显示菜单"))];
        let current=options.iter().find(|(_,value,_)|*value==preferences.tray_left_action).unwrap().2;
        let picker=self.settings_picker(53409,fm_settings::localization::tr("点击托盘图标时"),current,options.into_iter().map(|(id,value,title)|SettingsPickerOption {
            id,title:title.into(),selected:value==preferences.tray_left_action,enabled:true,
            run:std::rc::Rc::new(move|host,cx|host.preferences.update(cx,|s,cx|s.change(|p|p.runtime.tray_left_action=value,cx))),
        }).collect(),page,cx);
        let action_width = d.control_height * (200. / 38.);
        let tray = self.general_row(fm_settings::localization::tr("点击托盘图标时"),"",inner,action_width,picker,cx);
        (background,tray)
    }
}
