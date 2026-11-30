use super::presentation::DragKind;
use super::sort_motion::Targets;
use super::*;
use crate::directory_sort;
use fm_settings::Column;
impl Browser {
    pub(super) fn filter_sort_sort_items(
        &self,
        width: f32,
        page: Entity<SettingsUi>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let d = self.settings_design(cx);
        let t = self.theme.read(cx).clone();
        let state = page.read(cx).filter_sort.as_ref().unwrap();
        let sort_motion = state.sort_motion.clone();
        let scroll = state.scrolls[2].clone();
        let preferences = self.preferences.read(cx);
        let shown = preferences.prefs.directory_columns(false).to_vec();
        let blocked = !preferences.sidebar_writable();
        let query_input = state.sort_query.clone();
        let query = query_input.read(cx).buffer.text.trim().to_lowercase();
        let matches = |column: Column| {
            query.is_empty() || directory_sort::label(column).to_lowercase().contains(&query)
                || column.id().contains(&query)
        };
        let shown_rows: Vec<_> = shown.iter().copied().enumerate()
            .filter(|(_, column)| matches(*column))
            .map(|(index, column)| (index, column, state.row_id("sort", column.id())))
            .collect();
        let available_rows: Vec<_> = Column::ALL.into_iter()
            .filter(|column| !shown.contains(column) && matches(*column))
            .map(|column| (column, state.row_id("sort", column.id())))
            .collect();
        let format = fm_settings::localization::format;
        let row_height = d.control_height + d.card_gap / 2.;
        let now = std::time::Instant::now();
        let shown_order: std::rc::Rc<[Column]> = shown_rows.iter().map(|&(_, column, _)| column).collect();
        let reduced = t.reduce_motion || t.animation_ms == 0;
        sort_motion.borrow_mut().tick(cx.has_active_drag() && window.is_window_active(), &shown_order, row_height, now);
        let target = sort_motion.borrow().space(&shown_order);
        let added_slot = target.is_some_and(|(_, crosses_lists)| crosses_lists);
        let over_available = sort_motion.borrow().over_available();
        let targets = Targets { page: page.clone(), motion: sort_motion.clone(), shown: shown_order, scroll, row_height };
        let mut visible = div().relative().w_full().min_w_0().flex().flex_col()
            .when_some(target, |list, (slot, _)| {
                list.child(div().absolute().left(px(4.)).right(px(14.))
                    .top(px(slot as f32 * row_height + 2.)).h(px(row_height - 4.))
                    .rounded(px(crate::ui_style::CornerRadii::new(&t).row))
                    .border_1().border_color(rgb(t.accent)).bg(ui_style::choice_tint(&t, true)))
            });
        for &(index, column, base) in &shown_rows {
            let id = column.id();
            let label = directory_sort::label(column);
            let hide = page.clone();
            let up = page.clone();
            let down = page.clone();
            let row = div()
                .w_full()
                .min_w_0()
                .h(px(row_height))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(d.card_gap / 3.))
                .child(self.filter_sort_grip(
                    page.clone(),
                    DragKind::SortShown,
                    id.into(),
                    label.into(),
                    !blocked,
                    cx,
                ))
                .child(ui_style::glyph(
                    super::presentation::item_icon(id),
                    ui_style::Typography::ICON,
                    t.text,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(d.field))
                        .font_weight(FontWeight::MEDIUM)
                        .child(label),
                )
                .child(self.filter_sort_icon_button(
                    base,
                    tr("上移排序项"),
                    Glyph::SortAscending,
                    !blocked && index > 0,
                    move |host, cx| {
                        host.filter_sort_edit(
                            &up,
                            Edit::MoveSort {
                                id: id.into(),
                                to: index - 1,
                            },
                            cx,
                        )
                    },
                    cx,
                ))
                .child(self.filter_sort_icon_button(
                    base + 1,
                    tr("下移排序项"),
                    Glyph::SortDescending,
                    !blocked && index + 1 < shown.len(),
                    move |host, cx| {
                        host.filter_sort_edit(
                            &down,
                            Edit::MoveSort {
                                id: id.into(),
                                to: index + 1,
                            },
                            cx,
                        )
                    },
                    cx,
                ))
                .child(self.filter_sort_icon_button(
                    base + 2,
                    &format("隐藏{label}", &[("label", label.to_owned())]),
                    Glyph::Hidden,
                    !blocked && column != Column::Name,
                    move |host, cx| {
                        host.filter_sort_edit(
                            &hide,
                            Edit::SetSortVisible {
                                id: id.into(),
                                visible: false,
                            },
                            cx,
                        )
                    },
                    cx,
                ));
            let (offset, moving) = sort_motion.borrow_mut().offset(column, now, reduced);
            if moving { cx.notify(); window.request_animation_frame(); }
            let lifted = sort_motion.borrow().lifted(column, false);
            visible = visible.child(div().relative().flex_none().w_full().h(px(row_height))
                .child(row.relative().top(px(offset)).when(lifted, |row| row.opacity(0.))));
        }
        let mut available = div().w_full().min_w_0().flex().flex_col();
        for &(column, base) in &available_rows {
            let target = page.clone();
            let id = column.id();
            let label = directory_sort::label(column);
            let row = div()
                .w_full()
                .min_w_0()
                .h(px(row_height))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(d.card_gap / 3.))
                .child(self.filter_sort_grip(
                    page.clone(),
                    DragKind::SortHidden,
                    id.into(),
                    label.into(),
                    !blocked,
                    cx,
                ))
                .child(ui_style::glyph(
                    super::presentation::item_icon(id),
                    ui_style::Typography::ICON,
                    t.text,
                ))
                .child(div().flex_1().min_w_0().truncate().text_size(px(d.field)).child(label))
                .child(self.filter_sort_icon_button(
                    base,
                    &format("添加{label}", &[("label", label.to_owned())]),
                    Glyph::Add,
                    !blocked,
                    move |host, cx| {
                        host.filter_sort_edit(
                            &target,
                            Edit::SetSortVisible {
                                id: id.into(),
                                visible: true,
                            },
                            cx,
                        )
                    },
                    cx,
                ));
            available = available.child(row.when(sort_motion.borrow().lifted(column, true), |row| row.opacity(0.4)));
        }
        if shown_rows.is_empty() && !added_slot {
            visible = visible.child(self.settings_note(tr("没有匹配的排序项"), cx));
        }
        if available_rows.is_empty() {
            let empty = if query.is_empty() { "全部排序项已显示" } else { "没有匹配的排序项" };
            available = available.child(self.settings_note(tr(empty), cx));
        }
        if added_slot {
            visible = visible.child(div().h(px(row_height)).flex_none());
        }
        let left = div().w_full().min_w_0().child(self.filter_sort_scroll(
            page.clone(),
            2,
            shown_rows.len() + usize::from(added_slot),
            visible,
            cx,
        ));
        let right = div().w_full().min_w_0().child(self.filter_sort_scroll(
            page.clone(),
            3,
            available_rows.len(),
            available,
            cx,
        ));
        let mut preview_columns = shown;
        sort_motion.borrow().arrange_preview(&mut preview_columns);
        let last = preview_columns.len().saturating_sub(1);
        let preview = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(d.card_gap / 2.))
            .child(self.settings_subtitle(tr("列预览"), cx))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .py(px(4.))
                    .rounded(px(ui_style::CornerRadii::new(&t).surface))
                    .border_1()
                    .border_color(rgb(t.border))
                    .bg(rgb(t.panel))
                    .children(preview_columns.into_iter().enumerate().map(|(index, column)| {
                        div()
                            .max_w_full()
                            .min_w_0()
                            .px(px(d.card_gap))
                            .py(px(4.))
                            .text_size(px(d.field))
                            .text_color(rgb(t.text))
                            .truncate()
                            .when(index < last, |cell| cell.border_r_1().border_color(rgb(t.border)))
                            .child(directory_sort::label(column))
                    })),
            );
        let reset = page.clone();
        self.settings_stack(cx)
            .child(preview)
            .child(self.filter_sort_input(789005, tr("搜索排序项"), query_input, true, cx))
            .child(
                targets.bind(self.settings_card("filter-sort-shown", tr("已显示"), width, left, cx),
                    DragKind::SortShown, cx),
            )
            .child(
                targets.bind(self.settings_card("filter-sort-available", tr("可添加"), width, right, cx)
                    .when(over_available, |card| card.border_color(rgb(t.accent))), DragKind::SortHidden, cx),
            )
            .child(self.settings_button(
                780050,
                tr("恢复默认顺序"),
                !blocked,
                move |host, cx| host.filter_sort_edit(&reset, Edit::ResetSortOrder, cx),
                cx,
            ))
            .into_any_element()
    }
}
