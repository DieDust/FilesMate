//! Search preferences and transient presentation; no index work during rendering.
use crate::{Browser, semantic, ui_style};
use fm_application::IndexAction;
use fm_settings::SearchScope;
use gpui::{prelude::*, *};

#[derive(Clone, Default)]
pub(crate) struct SearchIndexPageState {
    pub query_open: bool,
    pub live_advanced_open: bool,
    pub live_selected_drive: Option<std::path::PathBuf>,
    pub live_output_parent: Option<std::path::PathBuf>,
    pub live_checked_drives: Vec<std::path::PathBuf>,
    pub live_batch_results: Vec<(std::path::PathBuf,String)>,
    pub maintenance_open: bool,
    pub diagnostics_open: bool,
    pub maintenance_action: Option<IndexAction>,
}

impl Browser {
    pub(crate) fn settings_search_command(&self,key:&'static str,label:&str,
        action:impl Fn(&mut Self,&mut Context<Self>)+'static,cx:&mut Context<Self>)->AnyElement {
        let enabled=self.chrome_action_state(key,cx).enabled;
        self.settings_button(crate::button_ids::node(key),label,enabled,move|s,cx| {
            if s.chrome_action_state(key,cx).enabled {action(s,cx);}
        },cx)
    }
    pub(crate) fn settings_search_index_state(&self, cx: &mut Context<Self>) -> SearchIndexPageState {
        self.active_settings_presentation().map(|page| page.read(cx).search_index.clone()).unwrap_or_default()
    }
    pub(crate) fn settings_search_index_update(&self, change: impl FnOnce(&mut SearchIndexPageState), cx: &mut Context<Self>) {
        if let Some(page) = self.active_settings_presentation() { page.update(cx, |ui, cx| { change(&mut ui.search_index); cx.notify(); }); }
        cx.notify();
    }

    pub(crate) fn render_settings_search_page(
        &mut self,
        width: f32,
        frame: &semantic::Frame,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        let p = self.preferences.read(cx).prefs.clone();
        let presentation = self.settings_search_index_state(cx);
        let inner = d.panel(width).content;
        let selected = match p.search_scope {
            SearchScope::Directory => 52370,
            SearchScope::Subtree => 52371,
            SearchScope::Global => 52372,
        };
        let scope_group = ui_style::ChoiceGroup::new("settings-search-scope", Some(selected), &t).segmented_track();
        let scope = div().id("settings-scope")
            .flex()
            .flex_wrap()
            .items_center()
            .p(px(3.))
            .gap(px(2.))
            .children(
                [
                    (
                        SearchScope::Directory,
                        52370,
                        fm_settings::localization::tr("当前文件夹"),
                        fm_settings::localization::tr("只搜索当前文件夹中的项目。"),
                    ),
                    (SearchScope::Subtree,52371,
                        fm_settings::localization::tr("当前文件夹及子文件夹"),
                        fm_settings::localization::tr("搜索当前文件夹及子文件夹")),
                    (
                        SearchScope::Global,
                        52372,
                        fm_settings::localization::tr("全局搜索"),
                        fm_settings::localization::tr("搜索已登记的索引位置，范围由下方登记列表决定。"),
                    ),
                ]
                .into_iter()
                .map(|(scope, id, label, detail)| {
                    let hint = detail.to_owned(); let hint_theme = t.clone();
                    let pill = ui_style::choice_segment_item(&t, ui_style::ChoiceCardState { selected: p.search_scope == scope, enabled: true })
                        .min_w_0().max_w_full().min_h(px((d.control_height - 4.).max(28.))).px(px((d.card_padding - 2.).max(12.)))
                        .flex().items_center().gap(px(d.card_gap / 2.))
                        .child(div().id(("settings-scope-hint", id)).min_w_0().text_size(px(d.field))
                            .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into())
                            .child(label));
                    scope_group.item(
                        id,
                        self.settings_visual_action(
                            id,
                            label,
                            fm_platform_windows::accessibility::Role::RadioButton,
                            super::appearance::SettingsActionState::Checked(p.search_scope == scope),
                            true,
                            pill,
                            move |s, cx| {
                                s.preferences
                                    .update(cx, |state, cx| state.change(|p| p.search_scope = scope, cx));
                            },
                            cx,
                        ),
                    )
                }),
            );
        let scope = self.settings_keyboard_choices(
            vec![52370, 52371, 52372],
            div().flex().items_center().child(scope_group.finish(scope)),
            cx,
        );
        let scope = self.settings_search_reveal(super::settings_search::SEARCH_SCOPE,
            div().id(super::settings_search::SEARCH_SCOPE).min_w_0().w_full().flex().flex_col()
                .gap(px(d.card_gap / 2.))
                .child(self.settings_subtitle(fm_settings::localization::tr("搜索默认范围"), cx))
                .child(scope), cx);

        let history = self.settings_toggle(
            53600,
            fm_settings::localization::tr("记录搜索历史"),
            p.search.history_enabled,
            |s, cx| {
                s.preferences.update(cx, |state, cx| {
                    state.change(|p| p.search.set_history_enabled(!p.search.history_enabled), cx)
                });
            },
            cx,
        );
        let suggestions = self.settings_toggle(
            53601,
            fm_settings::localization::tr("搜索建议"),
            p.search.suggestions_enabled,
            |s, cx| {
                s.preferences.update(cx, |state, cx| {
                    state.change(|p| p.search.suggestions_enabled = !p.search.suggestions_enabled, cx)
                });
            },
            cx,
        );
        let executables = self.settings_toggle(
            53602,
            fm_settings::localization::tr("包含可执行文件"),
            p.search.include_executables,
            |s, cx| {
                s.preferences.update(cx, |state, cx| {
                    state.change(|p| p.search.include_executables = !p.search.include_executables, cx)
                });
            },
            cx,
        );
        let line_limit = p.search.body_snippet_lines;
        let snippet_setting = if let Some(page) = self.active_settings_presentation() {
            let options = (1u8..=10).map(|lines| super::components::SettingsPickerOption {
                id: 56880 + u64::from(lines),
                title: fm_settings::localization::format("{lines} 行", &[("lines", lines.to_string())]),
                selected: lines == line_limit,
                enabled: true,
                run: std::rc::Rc::new(move |host, cx| {
                    host.preferences.update(cx, |state, cx| state.change(|p| p.search.body_snippet_lines = lines, cx));
                }),
            }).collect();
            let picker = self.settings_picker(56871, fm_settings::localization::tr("正文命中行数"), &fm_settings::localization::format("{lines} 行", &[("lines", line_limit.to_string())]), options, page, cx);
            self.settings_inline_row_sized(fm_settings::localization::tr("正文命中行数"), "", inner,
                91., picker, cx)
        } else { div() };
        let snippet_setting = self.settings_search_reveal(super::settings_search::BODY_SNIPPETS,
            snippet_setting.id(super::settings_search::BODY_SNIPPETS), cx);
        // The process-owned registration reports conflicts in the shared feedback surface.
        let hotkey_settings = self.render_global_hotkey_settings(inner, frame, window, cx);
        let launcher = self.settings_card_with_icon(
            "settings-search-launcher",
            fm_settings::localization::tr("搜索快捷键"),
            Some(crate::ui_catalog::Glyph::Keyboard),
            width,
            hotkey_settings,
            cx,
        );
        let advanced = self.settings_disclosure(
            53640,
            fm_settings::localization::tr("高级查询选项"),
            "",
            presentation.query_open,
            |s, cx| s.settings_search_index_update(|ui| ui.query_open = !ui.query_open, cx),
            cx,
        );
        let mut query = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(d.card_gap / 2.))
            .child(scope)
            .child(self.settings_divider(cx))
            .child(self.settings_inline_row_sized(
                fm_settings::localization::tr("记录搜索历史"),
                fm_settings::localization::tr("关闭时会清除已保存的搜索历史。"),
                inner,
                d.toggle_width,
                history,
                cx,
            ))
            .child(self.settings_divider(cx))
            .child(self.settings_inline_row_sized(
                fm_settings::localization::tr("搜索建议"),
                "",
                inner,
                d.toggle_width,
                suggestions,
                cx,
            ))
            .child(self.settings_divider(cx))
            .child(self.settings_inline_row_sized(
                fm_settings::localization::tr("包含可执行文件"),
                "",
                inner,
                d.toggle_width,
                executables,
                cx,
            ))
            .child(self.settings_divider(cx))
            .child(snippet_setting)
            .child(self.settings_divider(cx))
            .child(advanced);
        if presentation.query_open {
            use fm_settings::localization::tr;
            use fm_settings::search_preferences::DefaultMatching;
            let controls: [(u64, &str, fn(&mut DefaultMatching) -> &mut bool); 4] = [
                (53671, tr("区分大小写"), |flags| &mut flags.match_case),
                (53672, tr("匹配完整路径"), |flags| &mut flags.match_path),
                (53673, tr("正则表达式"), |flags| &mut flags.regex),
                (53674, tr("增强语法"), |flags| &mut flags.extended),
            ];
            for (id, title, field) in controls {
                let mut matching = p.search.default_matching;
                let control = self.settings_toggle(id, title, *field(&mut matching), move |s, cx| {
                    s.preferences.update(cx, |state, cx| state.change(|p| {
                        let value = field(&mut p.search.default_matching);
                        *value = !*value;
                    }, cx));
                }, cx);
                query = query.child(self.settings_inline_row_sized(title, "", inner, d.toggle_width, control, cx));
            }
        }
        let locations = self.render_settings_index_locations(inner, frame, window, cx);
        let disk_index = false;
        #[cfg(all(windows, feature = "native-search-default"))]
        let disk_index = disk_index || crate::native_search_runtime::enabled();
        let management = (!disk_index).then(|| self.render_settings_index_status(width, frame, cx));
        let reset = self.settings_button(
            53630,
            fm_settings::localization::tr("恢复默认搜索行为"),
            true,
            |s, cx| {
                let defaults = fm_settings::Preferences::default();
                s.preferences.update(cx, |state, cx| {
                    state.change(
                        |p| {
                            p.search_scope = defaults.search_scope;

                            p.search.set_history_enabled(defaults.search.history_enabled);
                            p.search.suggestions_enabled = defaults.search.suggestions_enabled;
                            p.search.body_snippet_lines = defaults.search.body_snippet_lines;
                            p.search.include_executables = defaults.search.include_executables;
                            p.search.default_matching = defaults.search.default_matching;
                        },
                        cx,
                    )
                });
            },
            cx,
        );
        let query = query.child(
            div().w_full().min_w_0().flex_none().flex().justify_end().child(reset),
        );
        let rank = self.render_search_ranking(inner, cx);
        let order_card = super::settings_search::SEARCH_RESULT_ORDER;
        let ranking = self.settings_search_reveal(order_card,
            self.settings_card_with_icon(
                order_card,
                fm_settings::localization::tr("搜索结果排序"),
                Some(crate::ui_catalog::Glyph::Sort),
                width,
                rank,
                cx,
            ), cx);
        let locations_title = fm_settings::localization::tr(if disk_index { "磁盘索引" } else { "索引位置" });
        self.settings_sections(cx)
            .gap(px(d.card_gap * 1.5))
            .child(self.settings_card_with_icon("settings-index-locations", locations_title, Some(crate::ui_catalog::Glyph::Folder), width, locations, cx))
            .children(management)
            .child(launcher)
            .child(self.settings_card_with_icon("settings-query", fm_settings::localization::tr("搜索行为"), Some(crate::ui_catalog::Glyph::Search), width, query, cx))
            .child(ranking)
            .into_any_element()
    }
}
