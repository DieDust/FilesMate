pub(crate) mod appearance;
pub(crate) mod category;
pub(crate) mod filter_sort_binding;
pub(crate) mod filter_sort_page;
pub(crate) mod design;
mod components;
pub(crate) use components::SettingsPickerOption;
pub(crate) mod management;
pub(crate) mod list_selection;
mod picker;
mod general;
pub(crate) mod quick_setup;
pub(crate) mod bookmarks;
mod bookmark_folders;
mod history;
mod system_integration;
mod toggle_ui;
mod workspace_bindings;
mod operation_bindings;
pub(crate) mod operation_feedback;
mod card;
mod font_card;
mod fonts;
mod files;
mod skins_entry;
mod appearance_page;
mod material_studio;
mod wallpaper_editor;
mod file_pages;
mod search_page;
pub(crate) mod settings_search;
mod shortcuts;
mod search_ranking;
mod view_page;
mod external_tools;
mod folder_view_scope;
mod depth_controls;
mod thumbnail_settings;
mod preview;
pub(crate) mod transfer_page;
pub(crate) mod folder_presenter;
pub mod layout;
// Existing preference models are the only source of view values.
use crate::Browser;
use category::Category;
use fm_settings::{
    Column,
    view_preferences::{IconSize, minimum_width, move_column},
};
use gpui::{prelude::*, *};
impl Browser {
    pub(super) fn render_view_preferences(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        div()
            .child(self.render_settings_file_preferences(width, cx))
            .child(self.render_view_preferences_inner(width, None, cx))
            .into_any_element()
    }
    pub(super) fn render_settings_view_preferences(
        &self,
        width: f32,
        state: Entity<appearance::SettingsUi>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_settings_view_page(width, state, window, cx)
    }
    fn render_view_preferences_inner(
        &self,
        width: f32,
        ui: Option<Entity<appearance::SettingsUi>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use fm_settings::localization::tr;
        let design = self.settings_design(cx);
        let inner = design.panel(width).content;
        let p = self.preferences.read(cx).prefs.clone();
        let displayed_columns = p.directory_columns(false);
        let wrap = || div().w_full().min_w_0().flex().flex_row().flex_wrap().gap(px(design.card_gap / 2.));
        let selector = |id, title: &str, value: &str, options: Vec<SettingsPickerOption>, cx: &mut Context<Self>| {
            if let Some(page) = ui.as_ref() {
                return self.settings_picker(id, title, value, options, page.clone(), cx);
            }
            let ids = options.iter().map(|option| option.id).collect();
            let body = wrap().children(options.into_iter().map(|option| {
                self.settings_available_radio_choice(option.id, &option.title, option.selected, option.enabled,
                    move |host, cx| (option.run)(host, cx), cx)
            }));
            self.settings_keyboard_choices(ids, body, cx).into_any_element()
        };
        let icon_size = tr("图标大小");
        let sizes = selector(52127, icon_size, tr(p.view.icon_size.label()),
            IconSize::ALL.into_iter().enumerate().map(|(i, size)| SettingsPickerOption {
                id: 52120 + i as u64, title: tr(size.label()).into(), selected: p.view.icon_size == size, enabled: true,
                run: std::rc::Rc::new(move |host, cx| host.preferences.update(cx, |state, cx| {
                    state.change(|p| p.view.icon_size = size, cx);
                })),
            }).collect(), cx);
        let list_size = tr("列表大小");
        let zoom = selector(52135, list_size, &format!("{}%", p.view.list_zoom),
            [80, 100, 120, 140, 160].into_iter().enumerate().map(|(i, zoom)| SettingsPickerOption {
                id: 52130 + i as u64, title: format!("{zoom}%"), selected: p.view.list_zoom == zoom, enabled: true,
                run: std::rc::Rc::new(move |host, cx| host.preferences.update(cx, |state, cx| {
                    state.change(|p| p.view.list_zoom = zoom, cx);
                })),
            }).collect(), cx);
        let action_width = if ui.is_some() { 172. } else { inner.min(440.) };
        let file_list = self.settings_stack(cx)
            .child(self.settings_content_row(icon_size, "", inner, action_width, sizes, cx))
            .child(self.settings_divider(cx))
            .child(self.settings_content_row(list_size, "", inner, action_width, zoom, cx));
        let content = self.settings_stack(cx)
            .child(self.settings_card("settings-view-options", tr("文件列表"), width, file_list, cx));
        let columns_open = ui.as_ref().is_none_or(|ui| ui.read(cx).columns_open);
        let reveal_ui = ui.clone();
        let content = if let Some(ui) = ui {
            content.child(self.settings_disclosure(
                52369,
                tr("高级：详情与搜索结果列"),
                &fm_settings::localization::format("{} 列 · {}", &[("0", displayed_columns.len().to_string()),
                    ("1", tr(if p.view.auto_name_width { "自动列宽" } else { "手动列宽" }).to_owned())]),
                columns_open,
                move |s, cx| {
                    let offset = s.settings_scroll(Category::ViewPreview.index(), cx).offset();
                    let open = ui.update(cx, |ui, cx| {
                        ui.columns_open = !ui.columns_open;
                        ui.request_reveal(52369, ui.columns_open, offset);
                        cx.notify();
                        ui.columns_open
                    });
                    crate::record(serde_json::json!({"event":"settings_disclosure", "id":52369, "category":Category::ViewPreview.index(), "expanded":open}));
                    s.accessibility_epoch += 1;
                    cx.notify();
                },
                cx,
            ))
        } else { content };
        if !columns_open {
            return content.into_any_element();
        }
        let auto = self.settings_toggle(
            52140,
            fm_settings::localization::tr("自动名称列宽"),
            p.view.auto_name_width,
            |s, cx| {
                s.preferences.update(cx, |state, cx| {
                    state.change(|p| p.view.auto_name_width = !p.view.auto_name_width, cx)
                })
            },
            cx,
        );
        let visibility = wrap().children(Column::ALL.into_iter().map(|column| {
            self.settings_available_choice(
                52300 + column as u64,
                column.label(),
                displayed_columns.contains(&column),
                column != Column::Name,
                move |s, cx| {
                    s.edit_directory_columns(false, |columns| {
                        let show = !columns.contains(&column);
                        crate::directory_sort::set_visible(columns, column, show);
                    }, cx);
                },
                cx,
            )
        }));
        let column_rows = displayed_columns
            .iter()
            .copied()
            .enumerate()
            .map(|(index, column)| {
                let base = if (column as u64) < 11 { 52200 } else { 7_189_000 } + column as u64 * 8;
                let value = p.view.width(column);
                let controls = wrap().justify_end()
                    .child(self.settings_button(
                        base,
                        fm_settings::localization::tr("前移"),
                        index > 0,
                        move |s, cx| {
                            s.edit_directory_columns(false, |columns| move_column(columns, column, false), cx);
                        },
                        cx,
                    ))
                    .child(self.settings_button(
                        base + 1,
                        fm_settings::localization::tr("后移"),
                        index + 1 < displayed_columns.len(),
                        move |s, cx| {
                            s.edit_directory_columns(false, |columns| move_column(columns, column, true), cx);
                        },
                        cx,
                    ))
                    .child(self.settings_button(
                        base + 2,
                        fm_settings::localization::tr("缩窄"),
                        value > minimum_width(column),
                        move |s, cx| {
                            s.preferences.update(cx, |state, cx| {
                                state.change(
                                    |p| {
                                        let width = p.view.width(column) - 16.;
                                        p.view.set_width(column, width);
                                        if column == Column::Name {
                                            p.view.auto_name_width = false;
                                        }
                                    },
                                    cx,
                                )
                            })
                        },
                        cx,
                    ))
                    .child(self.settings_button(
                        base + 3,
                        fm_settings::localization::tr("加宽"),
                        value < 1200.,
                        move |s, cx| {
                            s.preferences.update(cx, |state, cx| {
                                state.change(
                                    |p| {
                                        let width = p.view.width(column) + 16.;
                                        p.view.set_width(column, width);
                                        if column == Column::Name {
                                            p.view.auto_name_width = false;
                                        }
                                    },
                                    cx,
                                )
                            })
                        },
                        cx,
                    ));
                self.settings_content_row(
                    tr(column.label()),
                    &fm_settings::localization::format("当前宽度 {} DIP", &[("0", format!("{}", value as u16))]),
                    inner,
                    inner.min(304.),
                    controls.into_any_element(),
                    cx,
                )
            })
            .collect::<Vec<_>>();
        let visibility_body = self.settings_stack(cx)
            .child(visibility)
            .child(self.settings_note(tr("名称始终保留。超出窗口的列可横向滚动。"), cx))
            .child(self.settings_divider(cx))
            .child(self.settings_content_row(tr("自动名称列宽"), "", inner, design.toggle_width, auto, cx));
        let visibility_group = self.settings_card_with_icon("settings-column-visibility", tr("显示列"), Some(crate::ui_catalog::Glyph::View), width, visibility_body, cx);
        let visibility_group = if let Some(ui) = reveal_ui {
            self.settings_reveal_on_expand(52369, Category::ViewPreview.index(), ui, visibility_group, cx)
                .into_any_element()
        } else {
            visibility_group.into_any_element()
        };
        let column_order = self.settings_stack(cx)
            .children(column_rows.into_iter().enumerate().map(|(index, row)| {
                div().w_full().min_w_0().flex_none()
                    .when(index > 0, |body| body.child(self.settings_divider(cx)))
                    .child(row)
            }))
            .child(self.settings_divider(cx))
            .child(div().w_full().min_w_0().flex_none().flex().justify_end()
                .child(self.settings_button_default(52141, tr("恢复默认列宽"), |host, cx| {
                    host.preferences.update(cx, |state, cx| {
                        state.change(|p| {
                            p.view.column_widths.clear();
                            p.view.auto_name_width = true;
                        }, cx);
                    });
                }, cx)));
        content
            .child(visibility_group)
            .child(self.settings_card_with_icon("settings-column-order", tr("详情与搜索结果列"), Some(crate::ui_catalog::Glyph::Sort), width, column_order, cx))
            .into_any_element()
    }
}
