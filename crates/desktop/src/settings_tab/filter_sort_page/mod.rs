//! Native page inside the existing Settings TAB. No window or shell is created.
mod actions;
mod categories;
mod extensions;
mod navigation;
mod presentation;
mod presets;
mod sort;
mod sort_motion;
mod state;
use super::{
    appearance::{SettingsActionState, SettingsUi},
    filter_sort_binding::{SaveState, Section, Session},
};
use crate::{Browser, input, semantic, ui_catalog::Glyph, ui_style};
use fm_contracts::ThemeSnapshot;
use fm_settings::filter_sort_settings::Edit;
use fm_settings::localization::tr;
use gpui::{prelude::*, *};
pub(crate) use state::State;
pub(super) use presentation::six_dots;

/// Match filter-menu category symbols to the existing Settings category rows.
pub(crate) fn category_icon(id: &str) -> Glyph { presentation::item_icon(id) }

impl Browser {
    pub(crate) fn render_settings_filter_sort_page(
        &self,
        width: f32,
        page: Entity<SettingsUi>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.ensure_filter_sort_state(&page, cx);
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        let state = page.read(cx).filter_sort.as_ref().unwrap();
        let section = state
            .session
            .as_ref()
            .map_or(Section::Categories, |s| s.section);
        let tabs = [
            (Section::SortItems, tr("排序规则")),
            (Section::Categories, tr("文件类别")),
            (Section::Extensions, tr("扩展名")),
        ];
        let active_tab_id = tabs
            .iter()
            .enumerate()
            .find_map(|(i, (value, _))| (*value == section).then_some(780001 + i as u64));
        let group = ui_style::ChoiceGroup::new("settings-filter-sort-tabs", active_tab_id, &t);
        let mut choices = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(d.card_gap / 2.));
        for (i, (value, label)) in tabs.into_iter().enumerate() {
            let target = page.clone();
            let id = 780001 + i as u64;
            choices = choices.child(group.item(
                id,
                self.settings_group_radio_choice(
                    id,
                    label,
                    section == value,
                    move |host, cx| {
                        host.filter_sort_section(&target, value, cx);
                    },
                    cx,
                ),
            ));
        }
        let mut body = div()
            .w(px(width))
            .min_w_0()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(d.card_gap))
            .child(self.settings_keyboard_choices(vec![780001, 780002, 780003], group.finish(choices), cx))
            ;
        if page
            .read(cx)
            .filter_sort
            .as_ref()
            .unwrap()
            .session
            .is_some()
        {
            // Only one state is mounted. The reference's lower area depicts another tab.
            body = body
                .child(match section {
                    Section::Categories => div().w_full().flex().flex_col().gap(px(d.card_gap))
                        .child(self.settings_note(tr("拖动可调整搜索类别菜单的显示顺序。"),cx))
                        .child(self.filter_sort_categories(width,page.clone(),cx)).into_any_element(),
                    Section::Extensions => self.filter_sort_extensions(width, page.clone(), cx),
                    Section::SortItems => self.filter_sort_sort_items(width,page.clone(),window,cx),
                });
        }
        let state = page.read(cx).filter_sort.as_ref().unwrap();
        if let Some(error) = &state.error
            && (section != Section::SortItems || state.session.is_none()) {
            body = body.child(
                div()
                    .text_size(px(d.description))
                    .text_color(rgb(t.danger))
                    .child(fm_settings::localization::validation_error(error)),
            );
        }
        if state.session.is_none() {
            body = body.child(self.settings_button_default(
                780099,
                tr("重新加载"),
                move |host, cx| host.filter_sort_reset(&page, cx),
                cx,
            ));
        }
        body.into_any_element()
    }
    pub(super) fn ensure_filter_sort_state(
        &self,
        page: &Entity<SettingsUi>,
        cx: &mut Context<Self>,
    ) {
        if page.read(cx).filter_sort.is_some() {
            page.update(cx, |ui, _| {
                ui.filter_sort.as_mut().unwrap().sync_identifiers()
            });
            return;
        }
        let preferences = self.preferences.read(cx).prefs.clone();
        let theme = self.theme.clone();
        let shared = self.preferences.clone();
        page.update(cx, |ui, cx| {
            ui.filter_sort = Some(State::new(&preferences, shared, theme, cx))
        });
    }
    pub(crate) fn filter_sort_footer_available(&self, page: &Entity<SettingsUi>, cx: &App) -> bool {
        page.read(cx).filter_sort.as_ref().and_then(|state| state.session.as_ref())
            .is_some_and(|session| session.section != Section::SortItems)
    }
    pub(crate) fn filter_sort_footer(&self, page: Entity<SettingsUi>, cx: &mut Context<Self>) -> AnyElement {
        let state = page.read(cx).filter_sort.as_ref().unwrap();
        let session = state.session.as_ref().unwrap();
        let save_state = session.state.clone();
        let raw = state.raw_dirty(cx);
        let dirty = session.draft().is_dirty().unwrap_or(false) || raw;
        let blocked = state.blocked();
        let writable = self.preferences.read(cx).sidebar_writable();
        let status = match &save_state {
            _ if !writable => tr("当前配置只读").to_owned(),
            SaveState::Saving(_) => tr("正在保存").to_owned(),
            SaveState::Failed(error) => fm_settings::localization::format("尚未保存：{e}", &[("e", fm_settings::localization::validation_error(error))]),
            SaveState::ChangedElsewhere => tr("设置已在其他位置更改，请重新加载").into(),
            _ if dirty => tr("未保存").into(),
            SaveState::Saved => tr("已保存").into(),
            _ => "".into(),
        };
        let reset = page.clone();
        let save = page.clone();
        let d = self.settings_design(cx);
        let saving = matches!(save_state, SaveState::Saving(_));
        div()
            .w_full()
            .min_w_0()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(d.card_gap))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.settings_note(&status, cx)),
            )
            .child(self.settings_button(
                780020,
                if matches!(save_state, SaveState::ChangedElsewhere) {
                    tr("重新加载")
                } else {
                    tr("取消")
                },
                !saving,
                move |host, cx| host.filter_sort_reset(&reset, cx),
                cx,
            ))
            .child(self.filter_sort_primary_button(
                780021,
                if matches!(save_state, SaveState::Failed(_)) {
                    tr("重试保存")
                } else {
                    tr("保存")
                },
                writable && !blocked && (dirty || matches!(save_state, SaveState::Failed(_))),
                move |host, cx| host.filter_sort_save(&save, cx),
                cx,
            ))
            .into_any_element()
    }
}
