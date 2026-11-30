//! Composable bodies for the approved non-command popovers. Hosts supply real
//! controls (existing input/select/choice components with semantic routes).
use crate::ui_style;
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};

/// Recompose already-rendered native menu rows. Their semantic decorators,
/// captured bounds, disabled gates and callbacks remain the host's originals.
pub(crate) fn compose_rows(
    layout: &super::model::RootLayout,
    items: &[super::model::Item],
    rendered: Vec<AnyElement>,
    t: &ThemeSnapshot,
) -> Vec<AnyElement> {
    use super::model::RootLayout;
    if matches!(layout, RootLayout::Commands) {
        return rendered;
    }
    let mut rows: std::collections::BTreeMap<_, _> = items
        .iter()
        .zip(rendered)
        .map(|(item, row)| (item.id, row))
        .collect();
    let mut take = |id| rows.remove(&id).expect("validated root layout binding");
    let body = match layout {
        RootLayout::Commands => unreachable!(),
        RootLayout::Sort {
            methods,
            directions,
            order,
        } => {
            let methods = methods.iter().map(|id| take(*id)).collect();
            let directions = directions.map(&mut take);
            let order = order.iter().map(|id| take(*id)).collect();
            sort(methods, directions, order, t)
        }
        RootLayout::SortSettings { choices, footer } => div()
            .flex().flex_col().flex_shrink_0().min_w_0()
            .child(div().grid().grid_cols(super::model::SORT_SETTINGS_COLUMNS as u16)
                .min_w_0().gap(px(super::metrics(t).gap))
                .children(choices.iter().map(|id| div().min_w_0().child(take(*id)))))
            .child(divider(t))
            .child(take(*footer)),
        RootLayout::View {
            modes,
            panes,
            additional,
        } => {
            let modes = modes.iter().map(|(id, _)| take(*id)).collect();
            let panes = panes.iter().map(|id| take(*id)).collect();
            let additional = additional.iter().map(|id| take(*id)).collect();
            view(modes, panes, additional, t)
        }
        RootLayout::Filter {
            fields,
            chips,
            reset,
            apply,
        } => {
            let fields = fields
                .iter()
                .map(|(label, id)| (*label, take(*id)))
                .collect();
            let chips = chips
                .iter()
                .map(|label| {
                    div()
                        .min_h(px(super::metrics(t).menu_height))
                        .min_w_0().max_w(relative(1.)).truncate()
                        .px(px(t.gap))
                        .flex()
                        .items_center()
                        .rounded(px(super::metrics(t).control_radius))
                        .bg(ui_style::role_surface(
                            t,
                            ui_style::SurfaceRole::FileSelected,
                        ))
                        .text_size(px(super::MenuRoles::SECONDARY))
                        .child(label.clone())
                        .into_any_element()
                })
                .collect();
            filter(fields, chips, take(*reset), take(*apply), t)
        }
    };
    vec![body.into_any_element()]
}

pub fn surface(
    id: impl Into<ElementId>,
    width: f32,
    max_height: f32,
    t: &ThemeSnapshot,
) -> Stateful<Div> {
    let m = super::metrics(t);
    div()
        .id(id)
        .w(px(width))
        .max_h(px(max_height))
        .min_w_0()
        .min_h_0()
        .occlude()
        .flex()
        .flex_col()
        .p(px(super::metrics::popup_padding(t)))
        .border_1()
        .border_color(rgb(t.border))
        .rounded(px(m.card_radius))
        .bg(ui_style::role_surface(t, ui_style::SurfaceRole::Floating))
        .font(ui_style::font(t))
        .text_size(px(super::MenuRoles::LABEL))
        .text_color(rgb(t.text))
        .shadow_md()
}

pub fn divider(t: &ThemeSnapshot) -> Div {
    div()
        .h(px(1.))
        .flex_shrink_0()
        .my(px(t.gap))
        .bg(rgb(t.border))
}

pub fn heading(label: impl Into<SharedString>, t: &ThemeSnapshot) -> Div {
    div()
        .h(px(super::MenuRoles::SECONDARY * 1.5 + t.gap))
        .flex_shrink_0()
        .flex()
        .items_center()
        .px(px(super::metrics::popup_row_padding(t)))
        .text_size(px(super::MenuRoles::SECONDARY))
        .text_color(rgb(t.muted))
        .child(label.into())
}

pub fn choice(
    id: impl Into<ElementId>,
    selected: bool,
    enabled: bool,
    t: &ThemeSnapshot,
) -> Stateful<Div> {
    let m = super::metrics(t);
    div()
        .id(id)
        .min_h(px(m.menu_height))
        .min_w_0()
        .px(px(m.gap))
        .rounded(px(m.row_radius))
        .flex()
        .items_center()
        .gap(px(m.gap))
        .text_color(rgb(if enabled { t.text } else { t.muted }))
        .when(selected, |d| {
            d.bg(ui_style::role_surface(
                t,
                ui_style::SurfaceRole::FileSelected,
            ))
        })
        .when(enabled, |d| {
            d.cursor_pointer().hover(|d| {
                d.bg(ui_style::role_surface(
                    t,
                    ui_style::SurfaceRole::ControlHover,
                ))
            })
        })
}

pub fn sort(
    methods: Vec<AnyElement>,
    directions: [AnyElement; 2],
    item_order: Vec<AnyElement>,
    t: &ThemeSnapshot,
) -> Div {
    let has_order=!item_order.is_empty();
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .child(heading(fm_settings::localization::tr("排序方式"), t))
        .children(methods)
        .child(divider(t))
        .child(heading(fm_settings::localization::tr("排序方向"), t))
        .child(
            div()
                .flex()
                .min_w_0()
                .border_1()
                .border_color(rgb(t.border))
                .rounded(px(super::metrics(t).control_radius))
                .children(
                    directions
                        .into_iter()
                        .map(|item| div().flex_1().min_w_0().child(item)),
                ),
        )
        .when(has_order,|d|d.child(divider(t)).child(heading(fm_settings::localization::tr("项目顺序"),t)).children(item_order))
}

pub fn view(
    views: Vec<AnyElement>,
    layouts: Vec<AnyElement>,
    additional: Vec<AnyElement>,
    t: &ThemeSnapshot,
) -> Div {
    let has_additional = !additional.is_empty();
    let mut layouts = layouts.into_iter();
    let mut rows = Vec::new();
    loop {
        let row: Vec<_> = layouts.by_ref().take(3).collect();
        if row.is_empty() { break; }
        rows.push(div().flex().min_w_0().gap(px(t.gap))
            .children(row.into_iter().map(|item| div().flex_1().min_w_0().child(item))));
    }
    div()
        .flex()
        .flex_col()
        .child(div().flex().flex_col().gap(px(t.gap * 0.5)).children(views))
        .child(divider(t))
        .child(heading(fm_settings::localization::tr("分栏布局"), t))
        .child(div().flex().flex_col().min_w_0().gap(px(t.gap)).children(rows))
        .when(has_additional, |d| d.child(divider(t)).children(additional))
}

pub fn filter(
    rows: Vec<(&'static str, AnyElement)>,
    chips: Vec<AnyElement>,
    reset: AnyElement,
    apply: AnyElement,
    t: &ThemeSnapshot,
) -> Div {
    let m = super::metrics(t);
    let has_chips = !chips.is_empty();
    div().flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(m.gap*0.5))
        .children(rows.into_iter().map(|(_,control)|div().flex_shrink_0().child(control)))
        .when(has_chips, |d| {
            d.child(divider(t)).child(
                div()
                    .min_h(px(m.control_height))
                    .flex()
                    .flex_wrap()
                    .gap(px(m.gap))
                    .children(chips),
            )
        })
        .child(divider(t))
        .child(
            div()
                .flex()
                .gap(px(m.gap))
                .child(div().flex_1().child(reset))
                .child(div().flex_1().child(apply)),
        )
}

pub fn collection(
    actions: [AnyElement; 4],
    files: Vec<AnyElement>,
    summary: impl Into<SharedString>,
    t: &ThemeSnapshot,
) -> Div {
    div()
        .flex()
        .flex_col()
        .min_h_0()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .children(actions),
        )
        .child(divider(t))
        .child(
            div()
                .id("collection-popover-scroll")
                .min_h_0()
                .max_h(px(320.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(t.gap * 0.5))
                .children(files),
        )
        .child(divider(t))
        .child(
            div()
                .px(px(super::metrics::popup_row_padding(t)))
                .text_size(px(super::MenuRoles::SECONDARY))
                .child(summary.into()),
        )
}

pub fn tab_search(
    query: AnyElement,
    opened: Vec<AnyElement>,
    recent: Vec<AnyElement>,
    t: &ThemeSnapshot,
) -> Div {
    div()
        .flex()
        .flex_col()
        .min_h_0()
        .child(query)
        .child(heading(fm_settings::localization::tr("已打开"), t))
        .children(opened)
        .child(divider(t))
        .child(heading(fm_settings::localization::tr("最近关闭"), t))
        .children(recent)
}

pub fn history(rows: Vec<AnyElement>, history_limit: usize, t: &ThemeSnapshot) -> Div {
    div()
        .flex()
        .flex_col()
        .min_h_0()
        .child(
            div()
                .id("history-popover-scroll")
                .max_h(px(420.))
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(rows),
        )
        .child(divider(t))
        .child(
            div()
                .text_size(px(super::MenuRoles::SECONDARY))
                .text_color(rgb(t.muted))
                .child(fm_settings::localization::format("Ctrl+Z 按顺序撤销 · 最近 {history_limit} 步", &[("history_limit", format!("{}", history_limit))])),
        )
}
