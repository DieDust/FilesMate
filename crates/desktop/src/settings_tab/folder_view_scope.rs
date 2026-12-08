use crate::{Browser, folder_view_memory::{self as memory, Scope}};
use fm_settings::localization::tr;
use gpui::{prelude::*, *};

impl Browser {
    fn set_folder_view_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        self.preferences.update(cx, |state, cx| {
            if !state.sidebar_writable() || memory::scope(&state.prefs) == Ok(scope) {
                return;
            }
            let mut proposed = state.prefs.clone();
            match memory::set_scope(&mut proposed, scope) {
                Ok(()) => state.change(|prefs| *prefs = proposed, cx),
                Err(error) => { state.notice = error; cx.notify(); }
            }
        });
    }

    pub(crate) fn folder_view_scope_row(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let state = self.preferences.read(cx);
        let scope = memory::scope(&state.prefs);
        let enabled = state.sidebar_writable() && scope.is_ok();
        let detail = if !state.sidebar_writable() {
            state.read_only_reason.clone().unwrap_or_else(|| tr("当前配置只读").into())
        } else if let Err(error) = &scope {
            fm_settings::localization::format("settings.folder_view_memory_unreadable", &[("error", error.clone())])
        } else {
            tr("排序、列宽、视图模式").into()
        };
        let selected = scope.unwrap_or(Scope::ThisFolder);
        let design = self.settings_design(cx);
        let t = self.theme.read(cx).clone();
        let selected_id = if selected == Scope::ThisFolder { 780061 } else { 780062 };
        let group = crate::ui_style::ChoiceGroup::new("settings-folder-view-scope", Some(selected_id), &t).segmented_track();
        let choices = [
            (780061, Scope::ThisFolder, tr("每个文件夹单独记忆")),
            (780062, Scope::AllFolders, tr("所有文件夹共用")),
        ];
        let buttons = div().flex().flex_wrap().items_center().p(px(3.)).gap(px(2.))
            .children(choices.into_iter().map(|(id, scope, label)| {
                group.item(id, self.settings_segment_radio_choice(id, label, selected == scope, enabled,
                    move |host, cx| host.set_folder_view_scope(scope, cx), cx))
            }));
        let actions = self.settings_keyboard_choices(
            vec![780061, 780062],
            div().w_full().flex().justify_end().child(group.finish(buttons)),
            cx,
        );
        self.settings_content_row(tr("文件夹视图记忆"), &detail,
            width, width.min(360. * design.text_scale), actions.into_any_element(), cx)
    }
}
