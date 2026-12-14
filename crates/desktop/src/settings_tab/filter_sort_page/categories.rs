use super::presentation::{DragItem, DragKind};
use super::*;
impl Browser {
    pub(super) fn filter_sort_categories(
        &self,
        width: f32,
        page: Entity<SettingsUi>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        let state = page.read(cx).filter_sort.as_ref().unwrap();
        let expanded=state.presets_expanded;
        let session = state.session.as_ref().unwrap();
        let categories = session.draft().categories().to_vec();
        let row_ids: Vec<_> = categories
            .iter()
            .map(|c| state.row_id("category", &c.id))
            .collect();
        let suffix_ids: Vec<_> = categories
            .iter()
            .flat_map(|c| {
                c.extensions.iter().map(|e| {
                    (
                        (c.id.clone(), e.clone()),
                        state.row_id(&format!("suffix:{}", c.id), e),
                    )
                })
            })
            .collect();
        let selected = session.selected_category.clone();
        let query = state.query.read(cx).buffer.text.to_lowercase();
        let blocked = state.blocked() || !self.preferences.read(cx).sidebar_writable();
        let selectable = !state.blocked();
        let creating = state.creating;
        let query_input = state.query.clone();
        let name = state.name.clone();
        let suffixes = state.suffixes.clone();
        let selected_value = categories
            .iter()
            .find(|c| Some(&c.id) == selected.as_ref())
            .cloned();
        let editable =
            !blocked && (creating || selected_value.as_ref().is_some_and(|c| c.builtin.is_none()));
        let mut left = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(d.card_gap / 2.))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(d.card_gap))
                    .child(self.filter_sort_input(789001, tr("搜索类别"), query_input, true, cx)),
            );
        let mut rows = div().w_full().min_w_0().flex().flex_col();
        let mut shown = 0;
        for (index, category) in categories.iter().enumerate() {
            if !category.name.to_lowercase().contains(&query) {
                continue;
            }
            shown += 1;
            let id = category.id.clone();
            let label = category.name.clone();
            let chosen = !creating && selected.as_ref() == Some(&id);
            let base = row_ids[index];
            let select = page.clone();
            let select_id = id.clone();
            let toggle = page.clone();
            let toggle_id = id.clone();
            let visible = category.visible;
            let up = page.clone();
            let up_id = id.clone();
            let down = page.clone();
            let down_id = id.clone();
            let row = ui_style::choice_card(
                &t,
                ui_style::ChoiceCardState {
                    selected: chosen,
                    enabled: !blocked,
                },
            )
            .w_full()
            .min_w_0()
            .min_h(px(d.control_height + d.card_gap / 2.))
            .flex()
            .items_center()
            .gap(px(d.card_gap / 3.))
            .child(self.filter_sort_grip(
                page.clone(),
                DragKind::Categories,
                id.clone(),
                label.clone(),
                !blocked,
                cx,
            ))
            .child(ui_style::glyph(
                super::presentation::item_icon(&id),
                ui_style::Typography::ICON,
                t.accent,
            ))
            .child(div().flex_1().min_w_0().child(self.filter_sort_row_label(
                base,
                &label,
                chosen,
                true,
                selectable,
                move |host, cx| host.filter_sort_select(&select, select_id.clone(), cx),
                cx,
            )))
            .child(self.filter_sort_icon_button(
                base + 1,
                tr("上移类别"),
                Glyph::SortAscending,
                !blocked && query.is_empty() && index > 0,
                move |host, cx| {
                    host.filter_sort_edit(
                        &up,
                        Edit::MoveCategory {
                            id: up_id.clone(),
                            to: index - 1,
                        },
                        cx,
                    )
                },
                cx,
            ))
            .child(self.filter_sort_icon_button(
                base + 2,
                tr("下移类别"),
                Glyph::SortDescending,
                !blocked && query.is_empty() && index + 1 < categories.len(),
                move |host, cx| {
                    host.filter_sort_edit(
                        &down,
                        Edit::MoveCategory {
                            id: down_id.clone(),
                            to: index + 1,
                        },
                        cx,
                    )
                },
                cx,
            ))
            .child(self.settings_toggle_available(
                base + 3,
                &fm_settings::localization::format("显示{label}", &[("label", label.to_string())]),
                visible,
                !blocked,
                move |host, cx| {
                    host.filter_sort_edit(
                        &toggle,
                        Edit::SetCategoryVisible {
                            id: toggle_id.clone(),
                            visible: !visible,
                        },
                        cx,
                    )
                },
                cx,
            ));
            rows = rows.child(self.filter_sort_drop_row(
                row,
                page.clone(),
                DragKind::Categories,
                id,
                cx,
            ));
        }
        if shown == 0 {
            rows = rows.child(self.settings_note(tr("没有匹配的类别"), cx));
        }
        left = left.child(self.filter_sort_scroll(page.clone(), 0, shown, rows, cx));

        let missing: Vec<_> = presets::CATEGORIES
            .iter()
            .enumerate().filter(|(_,preset)| !categories.iter().any(|c| c.id == preset.id))
            .collect();
        // Custom creation and preset additions share one reflowing action row.
        // Keep it outside the category list's fixed-height scroll viewport.
        let new = page.clone();
        let mut additions = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .gap(px(d.card_gap / 2.))
            .child(self.settings_button(
                780030,
                tr("新建类别"),
                !blocked,
                move |host, cx| host.filter_sort_new(&new, cx),
                cx,
            ));
        if !missing.is_empty() {
            let owner=page.clone();
            additions=additions.child(self.settings_button(780098, if expanded {tr("filter.presets.hide")}else{tr("filter.presets.add")}, true, move |_,cx|{
                owner.update(cx,|ui,cx|{if let Some(state)=ui.filter_sort.as_mut(){state.presets_expanded=!state.presets_expanded;cx.notify();}});
                cx.notify();
            },cx));
        }
        left=left.child(additions);
        let mut choices=div().w_full().min_w_0().flex().flex_wrap().gap(px(d.card_gap/2.));
        let show_choices=expanded && !missing.is_empty();
        for (index, preset) in missing.into_iter().filter(|_|show_choices) {
            let target = page.clone();
            let edit = preset.edit();
            choices = choices.child(self.settings_button(
                784000 + index as u64,
                &fm_settings::localization::format("添加{}", &[("0", (preset.name).to_string())]),
                !blocked && categories.len() < 32,
                move |host, cx| host.filter_sort_edit(&target, edit.clone(), cx),
                cx,
            ));
        }
        if show_choices{left=left.child(choices);}
        let mut right = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(d.card_gap));
        if creating || selected_value.is_some() {
            right = right
                .child(self.settings_subtitle(tr("名称"), cx))
                .child(self.filter_sort_input(789002, tr("类别名称"), name, editable, cx))
                .child(self.settings_subtitle(tr("扩展名"), cx))
                .child(self.filter_sort_input(789003, tr("类别扩展名"), suffixes, editable, cx));
            if editable {
                right = right.child(
                    self.settings_note(tr(fm_settings::filter_sort_settings::EXTENSION_HELP), cx),
                );
            } else if selected_value.as_ref().is_some_and(|c| c.builtin.is_some()) {
                right = right.child(self.settings_note(
                    if selected_value.as_ref().is_some_and(|c| c.builtin.as_deref() == Some("Apps")) {
                        tr("来源：已注册应用目录（只读）")
                    } else {
                        tr("来源：内置类别筛选规则（只读）")
                    }, cx));
                right = right.child(self.settings_note(tr("内置类别可调整显示和顺序"), cx));
            }
            if let Some(category) = selected_value.filter(|_| !creating) {
                let mut chips = div().flex().flex_wrap().gap(px(d.card_gap / 2.));
                for extension in &category.extensions {
                    let target = page.clone();
                    let id = category.id.clone();
                    let suffix = extension.clone();
                    let chip = div()
                        .flex()
                        .items_center()
                        .child(self.filter_sort_grip(
                            page.clone(),
                            DragKind::CategoryExtensions,
                            extension.clone(),
                            format!(".{extension}"),
                            editable,
                            cx,
                        ))
                        .child(
                            self.settings_button(
                                suffix_ids
                                    .iter()
                                    .find(|((id, suffix), _)| {
                                        id == &category.id && suffix == extension
                                    })
                                    .unwrap()
                                    .1,
                                &format!(".{extension} ×"),
                                editable,
                                move |host, cx| {
                                    host.filter_sort_remove_suffix(
                                        &target,
                                        id.clone(),
                                        suffix.clone(),
                                        cx,
                                    )
                                },
                                cx,
                            ),
                        );
                    chips = chips.child(self.filter_sort_drop_row(
                        chip,
                        page.clone(),
                        DragKind::CategoryExtensions,
                        extension.clone(),
                        cx,
                    ));
                }
                let suffix_end = page.clone();
                right = right.child(chips.id("filter-sort-category-suffixes").on_drop(
                    cx.listener(move |host, drag: &DragItem, _, cx| {
                        host.filter_sort_drop(
                            &suffix_end,
                            DragKind::CategoryExtensions,
                            None,
                            drag,
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                ));
                if category.builtin.is_none() {
                    let remove = page.clone();
                    let id = category.id.clone();
                    right = right.child(self.settings_button(
                        780031,
                        tr("删除类别"),
                        editable,
                        move |host, cx| host.filter_sort_remove_category(&remove, id.clone(), cx),
                        cx,
                    ));
                }
            }
        } else {
            right = right.child(self.settings_note(tr("选择类别，或新建自定义类别"), cx));
        }
        let end_drop = page.clone();
        self.settings_stack(cx)
            .child(self.settings_card("filter-sort-categories", tr("类别"), width, left, cx))
            .child(
                self.settings_card(
                    "filter-sort-category-editor",
                    if creating {
                        tr("新建类别")
                    } else {
                        tr("编辑类别")
                    },
                    width,
                    right,
                    cx,
                )
                .on_drop(cx.listener(move |host, drag: &DragItem, _, cx| {
                    host.filter_sort_drop(&end_drop, DragKind::Categories, None, drag, cx);
                    cx.stop_propagation();
                })),
            )
            .into_any_element()
    }
}
