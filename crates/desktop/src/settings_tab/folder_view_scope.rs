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
        let selected = scope.unwrap_or(Scope::ThisFolder);
        let design = self.settings_design(cx);
        let choices = [
            (780061, Scope::ThisFolder, tr("每个文件夹单独记忆")),
            (780062, Scope::AllFolders, tr("所有文件夹共用")),
        ];
        let buttons = div().w_full().min_w_0().flex().flex_wrap().justify_end()
            .gap(px(design.card_gap / 2.))
            .children(choices.into_iter().map(|(id, scope, label)| {
                self.settings_available_radio_choice(id, label, selected == scope, enabled,
                    move |host, cx| host.set_folder_view_scope(scope, cx), cx)
            }));
        let actions = self.settings_keyboard_choices(vec![780061, 780062], buttons, cx);
        self.settings_content_row(tr("文件夹视图记忆"), tr("排序、列宽、视图模式"),
            width, width.min(360. * design.text_scale), actions.into_any_element(), cx)
    }
}
