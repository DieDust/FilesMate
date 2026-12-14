//! Rules and results for the captured batch rename request.
use super::*;
use crate::operation_dialog as dialog;
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::{format as localize, tr};
use std::ops::Range;
use ui_catalog::Glyph;

const FILTER_ID: u64 = 7060;
const NOTICE_ID: u64 = 7190;
const RESULTS_ID: u64 = 7191;
const APPLY_SHORTCUT: &str = "Ctrl+Enter";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ResultFilter {
    #[default]
    All,
    Changed,
    Issues,
    Unchanged,
}

impl ResultFilter {
    const OPTIONS: [Self; 4] = [Self::All, Self::Changed, Self::Issues, Self::Unchanged];

    fn label(self) -> &'static str {
        tr(match self {
            Self::All => "全部",
            Self::Changed => "可以更名",
            Self::Issues => "batch.rename.issues",
            Self::Unchanged => "不变",
        })
    }

    fn of(target: &RenameTarget) -> Self {
        if target.error.is_some() {
            Self::Issues
        } else if target.unchanged {
            Self::Unchanged
        } else {
            Self::Changed
        }
    }
}

pub(super) struct Review {
    filter: ResultFilter,
    scroll: UniformListScrollHandle,
    rules_scroll: ScrollHandle,
    focus: FocusHandle,
    focus_pending: bool,
}

impl Review {
    pub(super) fn new(focus: FocusHandle) -> Self {
        Self {
            filter: ResultFilter::All,
            scroll: UniformListScrollHandle::new(),
            rules_scroll: ScrollHandle::new(),
            focus,
            focus_pending: true,
        }
    }

    fn set_filter(&mut self, filter: ResultFilter) -> bool {
        if self.filter == filter {
            return false;
        }
        self.filter = filter;
        self.scroll.0.borrow().base_handle.set_offset(point(px(0.), px(0.)));
        true
    }
}

#[derive(Clone, Copy)]
struct Layout {
    wide: bool,
    rules_width: f32,
    status_width: f32,
    status_label: bool,
    padding: f32,
    row_height: f32,
}

impl Layout {
    fn new(width: f32, has_issues: bool, theme: &ThemeSnapshot) -> Self {
        let padding = theme.gap.max(7.) * 1.5;
        let wide = width >= (710. + (theme.font_size - 13.).max(0.) * 12.);
        let rules_width = (width * 0.36).clamp(280., 400.);
        let review_width = width - padding * 2. - if wide { rules_width + padding } else { 0. };
        let status_label = review_width >= 470.;
        Self {
            wide,
            rules_width,
            status_width: if status_label {
                (theme.font_size * 8.).max(113.)
            } else {
                23.
            },
            status_label,
            padding,
            row_height: (theme.font_size * 1.45 + 18.)
                .max(38.) + if has_issues { theme.details_font_size * 1.4 } else { 0. },
        }
    }
}

#[derive(Clone, Copy)]
enum ButtonStyle {
    Plain,
    Primary,
    Check(bool),
    Filter { selected: bool, tab_stop: bool },
}

impl Browser {
    pub(crate) fn render_batch(
        &mut self,
        frame: &semantic::Frame,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = self.batch_rule_at(cx).ok();
        let form = self.batch_rename.as_mut().expect("rename form is open");
        if std::mem::take(&mut form.review.focus_pending) {
            window.focus(&form.inputs[0].read(cx).focus);
        }
        // Changes in an input invalidate the old visual plan immediately. The worker's
        // existing generation gate and apply-time validation remain authoritative.
        let plan = form.plan.clone().filter(|p| current.as_ref() == Some(&p.rule));
        let theme = self.theme.read(cx).clone();
        let form = self.batch_rename.as_ref().expect("rename form is open");
        let total = form.request.captured.sources.len();
        let mut counts = [total, 0, 0, 0];
        let mut rows = Vec::with_capacity(total);
        if let Some(plan) = &plan {
            for (i, row) in plan.targets.iter().enumerate() {
                let state = ResultFilter::of(row);
                counts[state as usize] += 1;
                if matches!(form.review.filter, ResultFilter::All) || form.review.filter == state {
                    rows.push(i);
                }
            }
        } else if matches!(form.review.filter, ResultFilter::All) {
            rows.extend(0..total);
        }
        let can_apply = !form.composing(cx)
            && plan.as_deref().zip(current.as_ref())
                .is_some_and(|(plan, rule)| plan_can_apply(plan, rule));
        let ready = plan.is_some();
        let has_issues = counts[ResultFilter::Issues as usize] > 0;
        let layout = Layout::new(width, has_issues, &theme);
        let title = tr("批量重命名");
        let subtitle = localize("preview.catalog.total", &[("total", total.to_string())]);
        let changed_count = counts[ResultFilter::Changed as usize];
        let issue_count = counts[ResultFilter::Issues as usize];
        let header_radii = ui_style::CornerRadii::new(&theme);
        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(layout.padding))
            .px(px(layout.padding))
            .py(px(theme.gap * 1.15))
            .bg(ui_style::surface(&theme, theme.panel))
            .border_b_1()
            .border_color(rgb(ui_style::blend(theme.border, theme.panel, 0.58)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .min_w_0()
                    .child(
                        div().size(px(36.)).flex_none().flex().items_center().justify_center()
                            .rounded(px(header_radii.control.max(9.)))
                            .border_1().border_color(rgba((theme.accent << 8) | 0x38))
                            .bg(rgba((theme.accent << 8) | 0x16))
                            .child(ui_style::glyph(Glyph::Rename, 18., theme.accent)),
                    )
                    .child(
                        div().flex().flex_col().gap(px(2.)).min_w_0()
                            .child(semantic::element(
                                div().truncate().text_size(px((theme.font_size + 3.5).max(16.5)))
                                    .font_weight(FontWeight::SEMIBOLD).child(title),
                                7192, 1, Role::Label, title, None, None, frame,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .px(px(7.))
                                            .py(px(1.))
                                            .rounded_full()
                                            .bg(ui_style::surface(&theme, theme.canvas))
                                            .border_1()
                                            .border_color(rgba((theme.border << 8) | 0x62))
                                            .text_size(px((theme.details_font_size - 0.5).max(11.)))
                                            .text_color(rgb(theme.muted))
                                            .child(subtitle),
                                    )
                                    .when(changed_count > 0, |row| {
                                        row.child(
                                            div()
                                                .px(px(7.))
                                                .py(px(1.))
                                                .rounded_full()
                                                .bg(rgba((theme.accent << 8) | 0x18))
                                                .border_1()
                                                .border_color(rgba((theme.accent << 8) | 0x44))
                                                .text_size(px((theme.details_font_size - 0.5).max(11.)))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(theme.accent))
                                                .child(fm_settings::localization::format("将更名 {changed_count} 项", &[("changed_count", changed_count.to_string())])),
                                        )
                                    })
                                    .when(issue_count > 0, |row| {
                                        row.child(
                                            div()
                                                .px(px(7.))
                                                .py(px(1.))
                                                .rounded_full()
                                                .bg(rgba((theme.danger << 8) | 0x18))
                                                .border_1()
                                                .border_color(rgba((theme.danger << 8) | 0x44))
                                                .text_size(px((theme.details_font_size - 0.5).max(11.)))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(theme.danger))
                                                .child(fm_settings::localization::format("待处理 {issue_count} 项", &[("issue_count", issue_count.to_string())])),
                                        )
                                    }),
                            ),
                    ),
            );
        let rules = self.batch_rule_panel(form, frame, &theme, layout, cx);
        let preview = self.batch_result_panel(form, frame, &theme, layout, plan, counts, rows, cx);
        let padding = px(layout.padding);
        let notice = if current.is_some() && current.as_ref() != form.last.as_ref() {
            tr("等待最新规则预览").to_owned()
        } else {
            form.notice.clone()
        };
        let notice_ink = if has_issues { theme.danger } else { theme.muted };
        let footer = div().flex_none().flex().flex_wrap().items_center().justify_between()
            .gap(px(theme.gap)).px(padding).py(px(theme.gap))
            .bg(ui_style::surface(&theme, ui_style::blend(theme.sidebar, theme.panel, 0.42)))
            .border_t_1().border_color(rgb(ui_style::blend(theme.border, theme.panel, 0.56)))
            .child(semantic::element(
                div().flex_1().min_w_0().text_size(px(theme.details_font_size)).text_color(rgb(notice_ink))
                    .child(notice.clone()),
                NOTICE_ID, 1, Role::Label, notice, None, None, frame,
            ))
            .child(div().flex().items_center().gap(px(theme.gap * 0.75))
                .child(self.batch_button(
                    frame, &theme, 7003, "batch-close", tr("取消"), ButtonStyle::Plain, true,
                    |host, cx| { host.cancel_batch_rename(); cx.notify(); }, cx,
                ))
                .child(self.batch_button(
                    frame, &theme, 7001, "batch-apply", tr("重命名"), ButtonStyle::Primary,
                    can_apply, |host, cx| host.apply_batch(cx), cx,
                )));

        let input_focus: Vec<_> = form.inputs.iter().map(|input| input.read(cx).focus.clone()).collect();
        let edit_numbering = form.number_position.is_some();
        let mut focus_order = vec![
            (self.semantic_focus(7002, cx), None),
            (self.semantic_focus(7010, cx), Some(0)),
            (self.semantic_focus(7011, cx), Some(0)),
        ];
        if edit_numbering {
            focus_order.extend((5..8).map(|index| (input_focus[index].clone(), Some(0))));
        }
        focus_order.extend([
            (input_focus[0].clone(), Some(1)),
            (input_focus[1].clone(), Some(1)),
            (self.semantic_focus(7004, cx), Some(1)),
            (self.semantic_focus(7005, cx), Some(1)),
            (input_focus[2].clone(), Some(2)),
            (input_focus[3].clone(), Some(2)),
            (input_focus[4].clone(), Some(2)),
            (self.semantic_focus(7006, cx), Some(3)),
            (self.semantic_focus(7007, cx), Some(3)),
        ]);
        let filter_count = if ready { ResultFilter::OPTIONS.len() } else { 1 };
        let filter_focus: Vec<_> = (0..ResultFilter::OPTIONS.len())
            .map(|offset| self.semantic_focus(FILTER_ID + offset as u64, cx)).collect();
        let selected_filter = if ready { form.review.filter as usize } else { 0 };
        let filter_slot = focus_order.len();
        focus_order.push((filter_focus[selected_filter].clone(), None));
        focus_order.push((form.review.focus.clone(), None));
        focus_order.push((self.semantic_focus(7003, cx), None));
        if can_apply {
            focus_order.push((self.semantic_focus(7001, cx), None));
        }
        let rules_scroll = form.review.rules_scroll.clone();

        div().id("batch-rename-workspace")
            .flex_1().min_h_0().min_w_0().flex().flex_col().overflow_hidden()
            .bg(ui_style::surface(&theme, theme.canvas))
            .font(ui_style::font(&theme)).text_size(px(theme.font_size)).text_color(rgb(theme.text))
            .on_action(cx.listener(|host, _: &CancelTask, window, cx| {
                if host.batch_rename.is_some() {
                    host.cancel_batch_rename();
                    window.focus(&host.focus);
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(cx.listener(|host, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                let m = key.modifiers;
                if key.key != "enter" || !m.control || m.alt || m.shift || m.platform || m.function {
                    return;
                }
                let Some(form) = host.batch_rename.as_ref() else { return; };
                if form.composing(cx) {
                    return;
                }
                cx.stop_propagation();
                if event.is_held || host.operations.read(cx).conflict.is_some() {
                    return;
                }
                let applicable = host.batch_rule_at(cx).ok().as_ref().zip(form.plan.as_deref())
                    .is_some_and(|(rule, plan)| plan_can_apply(plan, rule));
                if applicable {
                    host.apply_batch(cx);
                    if host.batch_rename.is_none() { window.focus(&host.focus); }
                }
            }))
            .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                let focused_filter = filter_focus.iter().position(|focus| focus.is_focused(window));
                if !key.modifiers.modified()
                    && let Some(index) = focused_filter
                    && let Some(next) = move_filter(&key.key, index, filter_count)
                {
                    if let Some(form) = &mut host.batch_rename
                        && form.review.set_filter(ResultFilter::OPTIONS[next])
                    {
                        cx.notify();
                    }
                    window.focus(&filter_focus[next]);
                    cx.stop_propagation();
                    return;
                }
                if key.key != "tab" || key.modifiers.control || key.modifiers.alt
                    || key.modifiers.platform || key.modifiers.function
                {
                    return;
                }
                let current = focused_filter.map(|_| filter_slot)
                    .or_else(|| focus_order.iter().position(|(focus, _)| focus.is_focused(window)));
                let Some(i) = current else {
                    return;
                };
                let count = focus_order.len();
                let next = if key.modifiers.shift { (i + count - 1) % count } else { (i + 1) % count };
                let (focus, rule_row) = &focus_order[next];
                if let Some(row) = rule_row {
                    rules_scroll.scroll_to_item(*row);
                }
                window.focus(focus);
                cx.stop_propagation();
            }))
            .child(header)
            .child(
                div().flex_1().min_h_0().min_w_0().p(padding).gap(padding).flex()
                    .when(!layout.wide, |body| body.flex_col())
                    .child(rules).child(preview),
            )
            .child(footer)
            .into_any_element()
    }

    fn batch_rule_panel(
        &self, form: &Form, frame: &semantic::Frame, theme: &ThemeSnapshot, layout: Layout,
        cx: &mut Context<Self>,
    ) -> Div {
        let field = |index: usize, label: &'static str, cx: &App| {
            let input = &form.inputs[index];
            let state = input.read(cx);
            div().flex_1().min_w_0().flex().flex_col().gap(px(4.))
                .child(div().text_size(px(theme.details_font_size)).text_color(rgb(theme.muted)).child(label))
                .child(semantic::element(
                    input.clone(), 7100 + index as u64, 1, Role::TextInput, label,
                    Some(semantic::Route::Input(semantic::InputKind::Batch(index as u8))),
                    Some(state.focus.clone()), frame,
                ).value(state.buffer.text.clone()))
        };
        let gap = px(theme.gap);
        let radii = ui_style::CornerRadii::new(theme);
        let panel_radius = radii.surface.max(10.);
        let inner_top = (panel_radius - 1.).max(0.);
        let fields = || div().w_full().min_w_0().flex_none().flex().items_end().gap(gap);
        let rule_card = |step: &'static str, heading: &'static str, active: bool| {
            let fill = if active {
                ui_style::blend(theme.accent, theme.canvas, 0.065)
            } else {
                theme.canvas
            };
            let border = if active {
                rgba((theme.accent << 8) | 0x52)
            } else {
                rgba((theme.border << 8) | 0x60)
            };
            div()
                .w_full()
                .min_w_0()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(10.))
                .rounded(px(radii.control.max(8.)))
                .border_1()
                .border_color(border)
                .bg(ui_style::surface(theme, fill))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .size(px(18.))
                                        .flex_none()
                                        .rounded_full()
                                        .bg(if active {
                                            rgba((theme.accent << 8) | 0x22)
                                        } else {
                                            rgba((theme.border << 8) | 0x55)
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .font_family("Consolas")
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(if active { theme.accent } else { theme.muted }))
                                        .child(step),
                                )
                                .child(
                                    div()
                                        .text_size(px(theme.details_font_size))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(if active { theme.text } else { ui_style::blend(theme.text, theme.muted, 0.78) }))
                                        .child(heading),
                                ),
                        )
                        .when(active, |row| {
                            row.child(
                                div()
                                    .px(px(6.))
                                    .py(px(1.))
                                    .rounded_full()
                                    .bg(rgba((theme.accent << 8) | 0x18))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(theme.accent))
                                    .child(fm_settings::localization::tr("已启用")),
                            )
                        }),
                )
        };
        use fm_contracts::RenameNumberPosition::{Prefix, Suffix};
        let numbering_active = form.number_position.is_some();
        let numbering = fields().flex_wrap().children([
            (7010, "batch-number-prefix", "前置编号", Prefix),
            (7011, "batch-number-suffix", "后置编号", Suffix),
        ].into_iter().map(|(id, key, label, position)| self.batch_button(
            frame, theme, id, key, tr(label), ButtonStyle::Check(form.number_position == Some(position)), true,
            move |host, cx| host.toggle_batch_numbering(position, cx), cx,
        )));
        let numbering = rule_card("1", fm_settings::localization::tr("编号规则"), numbering_active)
            .child(numbering)
            .when(numbering_active, |section| section.child(fields()
                .child(field(5, tr("编号起点"), cx))
                .child(field(6, tr("编号宽度"), cx))
                .child(field(7, tr("分隔符"), cx))));
        let replace_active = !form.inputs[0].read(cx).buffer.text.is_empty()
            || !form.inputs[1].read(cx).buffer.text.is_empty()
            || form.regex
            || form.match_case;
        let replacement = rule_card("2", fm_settings::localization::tr("查找与替换"), replace_active)
            .child(fields()
                .child(field(0, tr("查找/正则"), cx))
                .child(field(1, tr("替换"), cx)))
            .child(fields().flex_wrap()
                .child(self.batch_button(
                    frame, theme, 7004, "batch-regex", tr("正则"), ButtonStyle::Check(form.regex), true,
                    |host, cx| { if let Some(form) = &mut host.batch_rename { form.regex = !form.regex; cx.notify(); } }, cx,
                ))
                .child(self.batch_button(
                    frame, theme, 7005, "batch-case", tr("区分大小写"), ButtonStyle::Check(form.match_case), true,
                    |host, cx| { if let Some(form) = &mut host.batch_rename { form.match_case = !form.match_case; cx.notify(); } }, cx,
                )));
        let name_active = !form.inputs[2].read(cx).buffer.text.is_empty()
            || !form.inputs[3].read(cx).buffer.text.is_empty()
            || !form.inputs[4].read(cx).buffer.text.is_empty();
        let name = rule_card("3", fm_settings::localization::tr("统一名称与前后缀"), name_active)
            .child(field(2, tr("统一名称"), cx))
            .child(fields().child(field(3, tr("前缀"), cx)).child(field(4, tr("后缀"), cx)));
        let ext_active = form.extension || form.case != RenameCase::Preserve;
        let extension = rule_card("4", fm_settings::localization::tr("扩展名与大小写"), ext_active)
            .child(fields().flex_wrap()
                .child(self.batch_button(
                    frame, theme, 7006, "batch-extension", tr("同时处理扩展名"), ButtonStyle::Check(form.extension),
                    true, |host, cx| {
                        if let Some(form) = &mut host.batch_rename { form.extension = !form.extension; cx.notify(); }
                    }, cx,
                ))
                .child(self.batch_button(
                    frame, theme, 7007, "batch-letter",
                    tr(match form.case {
                        RenameCase::Preserve => "字母保持原样", RenameCase::Upper => "转为大写", RenameCase::Lower => "转为小写",
                    }), ButtonStyle::Plain, true, |host, cx| {
                        if let Some(form) = &mut host.batch_rename {
                            form.case = match form.case {
                                RenameCase::Preserve => RenameCase::Upper,
                                RenameCase::Upper => RenameCase::Lower,
                                RenameCase::Lower => RenameCase::Preserve,
                            };
                            cx.notify();
                        }
                    }, cx,
                )));
        let body = div().id("batch-rules-scroll").flex_1().min_h_0().overflow_y_scroll()
            .track_scroll(&form.review.rules_scroll).p(gap)
            .flex().flex_col().gap(px(9.))
            .child(numbering)
            .child(replacement)
            .child(name)
            .child(extension);
        div().flex_none().min_h_0().min_w_0().flex().flex_col().overflow_hidden()
            .when(layout.wide, |panel| panel.w(px(layout.rules_width)))
            .when(!layout.wide, |panel| panel.h(relative(0.44)))
            .border_1().border_color(rgb(ui_style::blend(theme.border, theme.panel, 0.58)))
            .rounded(px(panel_radius))
            .bg(ui_style::surface(theme, theme.panel))
            .shadow(vec![ui_style::elevation::control(theme)])
            .child(div().flex_none().flex().items_center().justify_between().gap(gap).px(px(12.)).py(px(9.))
                .rounded_t(px(inner_top))
                .bg(ui_style::surface(theme, ui_style::blend(theme.sidebar, theme.panel, 0.36)))
                .border_b_1().border_color(rgba((theme.border << 8) | 0x58))
                .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(tr("batch.rename.rules")))
                .child(self.batch_button(
                    frame, theme, 7002, "batch-reset", tr("重置规则"), ButtonStyle::Plain, true,
                    |host, cx| host.reset_batch(cx), cx,
                )))
            .child(body)
    }

    fn batch_result_panel(
        &self, form: &Form, frame: &semantic::Frame, theme: &ThemeSnapshot, layout: Layout,
        plan: Option<std::sync::Arc<RenamePlan>>, counts: [usize; 4], rows: Vec<usize>,
        cx: &mut Context<Self>,
    ) -> Div {
        let focus = &form.review.focus;
        let scroll = form.review.scroll.clone();
        let scroller = scroll.clone();
        let gap = px(theme.gap);
        let ready = plan.is_some();
        let filters = ResultFilter::OPTIONS.into_iter().enumerate().map(|(i, filter)| {
            let count = if ready || filter == ResultFilter::All { counts[i].to_string() } else { "—".into() };
            let selected = form.review.filter == filter;
            self.batch_button(
                frame, theme, FILTER_ID + i as u64, "batch-result-filter",
                &format!("{}  {}", filter.label(), count),
                ButtonStyle::Filter { selected, tab_stop: if ready { selected } else { filter == ResultFilter::All } },
                ready || filter == ResultFilter::All, move |host, cx| {
                    if let Some(form) = &mut host.batch_rename
                        && form.review.set_filter(filter)
                    {
                        cx.notify();
                    }
                }, cx,
            )
        }).collect::<Vec<_>>();
        let row_count = rows.len();
        let result_body = if row_count > 0 {
            let pending = plan.is_none().then(|| form.request.captured.sources.clone());
            let row_theme = theme.clone();
            let row_frame = frame.clone();
            uniform_list("batch-preview-list", row_count, cx.processor(move |_, range: Range<usize>, _, _| {
                range.filter_map(|visible| {
                    let index = *rows.get(visible)?;
                    let target = plan.as_ref().and_then(|p| p.targets.get(index));
                    let source = target.map(|target| &target.source)
                        .or_else(|| pending.as_ref().and_then(|sources| sources.get(index)))?;
                    Some(result_row(index, source, target, &row_theme, layout, &row_frame))
                }).collect()
            }))
                .track_scroll(scroll)
                .flex_1().min_h_0().w_full()
                .into_any_element()
        } else {
            div().flex_1().min_h_0().flex().items_center().justify_center()
                .px(gap).text_color(rgb(theme.muted)).text_size(px(theme.details_font_size))
                .child(if ready { tr("batch.rename.empty_filter") } else { tr("等待最新规则预览") })
                .into_any_element()
        };
        let radii = ui_style::CornerRadii::new(theme);
        let panel_radius = radii.surface.max(10.);
        let inner_top = (panel_radius - 1.).max(0.);
        let focus_mouse = focus.clone();
        let focus_key = focus.clone();
        let results = div().id("batch-results")
            .flex_1().min_h_0().min_w_0().flex().flex_col().overflow_hidden()
            .track_focus(focus).tab_stop(true)
            .on_mouse_down(MouseButton::Left, move |_, window, _| window.focus(&focus_mouse))
            .on_action(cx.listener(|_, _: &OpenSelected, _, cx| cx.stop_propagation()))
            .on_key_down(cx.listener(move |_, event: &KeyDownEvent, window, cx| {
                if !focus_key.is_focused(window) { return; }
                let base = &scroller.0.borrow().base_handle;
                let offset = base.offset();
                let page = base.bounds().size.height;
                let end = -base.max_offset().height.max(px(0.));
                let next = match event.keystroke.key.as_str() {
                    "up" => offset.y + px(layout.row_height),
                    "down" => offset.y - px(layout.row_height),
                    "pageup" => offset.y + page,
                    "pagedown" => offset.y - page,
                    "home" => px(0.),
                    "end" => end,
                    _ => return,
                };
                base.set_offset(point(offset.x, next.clamp(end, px(0.))));
                cx.stop_propagation();
                cx.notify();
            }))
            .child(div().flex_none().min_w_0().flex().items_center().gap(gap).px(px(12.)).py(px(7.))
                .bg(ui_style::surface(theme, theme.canvas))
                .border_b_1().border_color(rgba((theme.border << 8) | 0x62))
                .text_size(px((theme.details_font_size - 0.5).max(11.5)))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme.muted))
                .child(div().flex_1().min_w_0().truncate().px(px(4.)).child(tr("batch.rename.before")))
                .child(div().w(px(22.)).flex_none())
                .child(div().flex_1().min_w_0().truncate().px(px(4.)).text_color(rgb(theme.accent)).child(tr("batch.rename.after")))
                .child(div().w(px(layout.status_width)).flex_none().truncate()
                    .when(layout.status_label, |column| column.child(tr("preview.info.status")))))
            .child(result_body);

        let filter_track = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(radii.control + 2.))
            .border_1()
            .border_color(rgba((theme.border << 8) | 0x58))
            .bg(ui_style::surface(theme, theme.canvas))
            .children(filters);

        div().flex_1().min_w_0().min_h_0().flex().flex_col().overflow_hidden()
            .border_1().border_color(rgb(ui_style::blend(theme.border, theme.panel, 0.58)))
            .rounded(px(panel_radius))
            .bg(ui_style::surface(theme, theme.panel))
            .shadow(vec![ui_style::elevation::control(theme)])
            .child(div().flex_none().flex().items_center().flex_wrap().justify_between().gap(gap).px(px(12.)).py(px(7.))
                .rounded_t(px(inner_top))
                .bg(ui_style::surface(theme, ui_style::blend(theme.sidebar, theme.panel, 0.36)))
                .border_b_1().border_color(rgba((theme.border << 8) | 0x58))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(tr("预览")))
                .child(filter_track))
            .child(semantic::element(results, RESULTS_ID, 1, Role::List, tr("预览"), None, Some(focus.clone()), frame))
    }

    fn batch_button(
        &self, frame: &semantic::Frame, theme: &ThemeSnapshot, id: u64, key: &'static str,
        label: &str, style: ButtonStyle, enabled: bool,
        action: impl Fn(&mut Browser, &mut Context<Browser>) + 'static, cx: &mut Context<Self>,
    ) -> AnyElement {
        let focus = self.semantic_focus(id, cx);
        let mouse_focus = focus.clone();
        let key_focus = focus.clone();
        let run: semantic::Command = std::rc::Rc::new(move |host, cx| {
            if enabled { action(host, cx); }
        });
        let click = run.clone();
        let keyboard = run.clone();
        let is_filter = matches!(style, ButtonStyle::Filter { .. });
        let selected = matches!(style, ButtonStyle::Filter { selected: true, .. });
        let tab_stop = enabled && !matches!(style, ButtonStyle::Filter { tab_stop: false, .. });
        let check = if let ButtonStyle::Check(checked) = style { Some(checked) } else { None };
        let checked_on = check == Some(true);
        let radius = ui_style::CornerRadii::new(theme).control;
        let prominent = matches!(style, ButtonStyle::Primary);
        use ui_style::button::{Face, Tone};
        let tone = if prominent { Tone::Primary } else if selected || checked_on { Tone::Selected } else { Tone::Neutral };
        let face = Face::new(theme, tone, enabled);
        let fill = if is_filter {
            if selected { ui_style::surface(theme, theme.panel) } else { rgba(0).into() }
        } else if prominent {
            ui_style::surface(theme, face.fill)
        } else if checked_on {
            rgba((theme.accent << 8) | 0x18).into()
        } else {
            ui_style::surface(theme, theme.panel)
        };
        let border_col = if is_filter {
            if selected { rgba((theme.border << 8) | 0x72) } else { rgba(0) }
        } else if prominent {
            rgba(0)
        } else if checked_on {
            rgba((theme.accent << 8) | 0x58)
        } else {
            rgba((theme.border << 8) | 0x78)
        };
        let body = face.feedback(div().id(("batch-control", id)).track_focus(&focus).tab_stop(tab_stop)
            .min_w_0().flex_none().flex().items_center().justify_center().gap(px(6.))
            .h(px(if prominent { ui_style::Metrics::new(theme).control_height.max(34.) }
                else if is_filter { 25. }
                else { (theme.details_font_size * 1.45 + 10.).max(28.) }))
            .px(px(if prominent { 16. } else if is_filter { 9. } else { 9. }))
            .rounded(px(radius))
            .border_1().border_color(border_col)
            .bg(fill)
            .when(selected && is_filter, |d| d.shadow(vec![ui_style::elevation::control(theme)]))
            .when(!is_filter && !prominent && enabled, |d| d.shadow(vec![ui_style::elevation::control(theme)]))
            .text_color(rgb(if is_filter && selected { theme.accent } else { face.ink }))
            .text_size(px(if prominent { theme.font_size } else { theme.details_font_size }))
            .when(prominent || selected || checked_on, |button| button.font_weight(FontWeight::SEMIBOLD))
            .when_some(check, |button, checked| button.child(ui_style::checkbox(checked, theme)))
            .child(div().min_w_0().truncate().child(label.to_owned()))
            .when(prominent, |button| button.child(ui_style::keycap::on_accent(APPLY_SHORTCUT, theme, &face).ml(px(3.)))))
            .when(enabled, |button| button
                .on_click(cx.listener(move |host, event: &ClickEvent, window, cx| {
                    if !event.is_keyboard() {
                        window.focus(&mouse_focus);
                        click(host, cx);
                        if host.batch_rename.is_none() { window.focus(&host.focus); }
                    }
                    cx.stop_propagation();
                }))
                .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                    if !key_focus.is_focused(window) || !matches!(event.keystroke.key.as_str(), "enter" | "space") { return; }
                    if !event.is_held {
                        keyboard(host, cx);
                        if host.batch_rename.is_none() { window.focus(&host.focus); }
                    }
                    cx.stop_propagation();
                })));
        let role = match style {
            ButtonStyle::Filter { .. } => Role::RadioButton,
            ButtonStyle::Check(_) => Role::CheckBox,
            _ => Role::Button,
        };
        semantic::element(body, id, 1, role, label, Some(semantic::Route::Button { key, run }), Some(focus), frame)
            .when(matches!(style, ButtonStyle::Filter { .. }), |button| button.checked(selected))
            .when_some(check, |button, checked| button.checked(checked))
            .disabled(!enabled)
            .description(prominent.then(|| APPLY_SHORTCUT.to_owned()))
            .focus_on_accent(prominent && enabled)
            .into_any_element()
    }
}

fn move_filter(key: &str, current: usize, count: usize) -> Option<usize> {
    if count < 2 || current >= count {
        return None;
    }
    match key {
        "left" | "up" => Some((current + count - 1) % count),
        "right" | "down" => Some((current + 1) % count),
        "home" => Some(0),
        "end" => Some(count - 1),
        _ => None,
    }
}

fn result_row(
    index: usize, file: &LocatedFile, target: Option<&RenameTarget>, theme: &ThemeSnapshot,
    layout: Layout, frame: &semantic::Frame,
) -> AnyElement {
    let original = file.path.file_name().unwrap_or(file.path.as_os_str()).to_string_lossy().into_owned();
    let original_icon_name = original.clone();
    let proposed = target.map_or("—", |target| target.name.as_str());
    let state = target.map(ResultFilter::of);
    let error = target.and_then(|target| target.error.as_deref());
    let status = state.map_or("", ResultFilter::label);
    let (removed, added) = if matches!(state, Some(ResultFilter::Changed | ResultFilter::Issues)) {
        changed_spans(&original, proposed)
    } else {
        (0..0, 0..0)
    };
    let before = StyledText::new(original)
        .with_highlights((!removed.is_empty()).then(|| (removed, HighlightStyle {
            color: Some(rgb(theme.danger).into()),
            background_color: Some(rgb(ui_style::blend(theme.danger, theme.panel, 0.11)).into()),
            strikethrough: Some(StrikethroughStyle { thickness: px(1.), color: None }),
            ..Default::default()
        })));
    let after = StyledText::new(proposed.to_owned())
        .with_highlights((!added.is_empty()).then(|| (added, HighlightStyle {
            font_weight: Some(FontWeight::SEMIBOLD),
            background_color: Some(rgb(theme.selected).into()),
            ..Default::default()
        })));
    let state_ink = match state {
        Some(ResultFilter::Issues) => theme.danger,
        Some(ResultFilter::Changed) => theme.accent,
        _ => theme.muted,
    };
    let target_hint = match (target, error) {
        (Some(_), Some(error)) => format!("{}\n→ {}\n{}", file.path.display(), proposed, error),
        (Some(_), None) => format!("{}\n→ {}", file.path.display(), proposed),
        (None, _) => file.path.display().to_string(),
    };
    let a11y = target_hint.clone();
    let hints_theme = theme.clone();
    let gap = px(theme.gap);
    let background = if error.is_some() {
        ui_style::blend(theme.danger, theme.panel, 0.055)
    } else if index % 2 == 0 {
        theme.panel
    } else {
        ui_style::blend(theme.muted, theme.panel, 0.045)
    };
    let before_cell = div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(7.))
        .px(px(6.))
        .py(px(3.))
        .rounded(px(ui_style::CornerRadii::new(theme).control))
        .child(div().flex_none().child(crate::ui_icons::bundled_file_icon(&original_icon_name, false, 16.)))
        .child(div().flex_1().min_w_0().truncate().text_color(rgb(theme.muted)).child(before));
    let (after_fill, after_edge) = match state {
        Some(ResultFilter::Issues) => (
            ui_style::blend(theme.danger, background, 0.10),
            rgba((theme.danger << 8) | 0x44),
        ),
        Some(ResultFilter::Changed) => (
            ui_style::blend(theme.accent, background, 0.09),
            rgba((theme.accent << 8) | 0x42),
        ),
        _ => (
            ui_style::blend(theme.canvas, background, 0.72),
            rgba((theme.border << 8) | 0x48),
        ),
    };
    let after_cell = div()
        .flex_1()
        .min_w_0()
        .truncate()
        .px(px(8.))
        .py(px(3.))
        .rounded(px(ui_style::CornerRadii::new(theme).control))
        .border_1()
        .border_color(after_edge)
        .bg(ui_style::surface(theme, after_fill))
        .child(after);
    let arrow_ink = match state {
        Some(ResultFilter::Changed) => theme.accent,
        Some(ResultFilter::Issues) => theme.danger,
        _ => theme.muted,
    };
    let row = div().id(("batch-result", index)).h(px(layout.row_height)).w_full().min_w_0()
        .flex().flex_col().justify_center().px(px(12.)).bg(ui_style::surface(theme, background))
        .border_b_1().border_color(rgba((theme.border << 8) | 0x2e))
        .hover(|row| row.bg(ui_style::surface(theme, theme.hover)))
        .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {
            text: target_hint.clone(), theme: hints_theme.clone(),
        }).into())
        .child(div().flex().items_center().gap(gap).min_w_0()
            .child(before_cell)
            .child(div().w(px(22.)).flex_none().flex().justify_center()
                .child(ui_style::glyph(Glyph::Forward, 12., arrow_ink)))
            .child(after_cell)
            .child(div().w(px(layout.status_width)).flex_none().min_w_0().flex().items_center()
                .when_some(state, |column, _| column.child(
                    div().flex().items_center().gap(px(5.)).max_w_full().px(px(8.)).py(px(2.)).rounded_full()
                        .border_1().border_color(rgba((state_ink << 8) | 0x36))
                        .bg(ui_style::surface(theme, ui_style::blend(state_ink, background, 0.10)))
                        .child(div().size(px(5.)).rounded_full().bg(rgb(state_ink)).flex_none())
                        .when(layout.status_label, |pill| pill.child(div().min_w_0().truncate()
                            .text_size(px((theme.details_font_size - 0.5).max(11.)))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(state_ink)).child(status))),
                ))))
        .when_some(error, |row, error| row.child(div()
            .truncate().text_size(px(theme.details_font_size)).text_color(rgb(theme.danger)).child(error.to_owned())));
    semantic::element(row, 7200 + index as u64, RESULTS_ID, Role::ListItem, a11y, None, None, frame)
        .into_any_element()
}

fn changed_spans(before: &str, after: &str) -> (Range<usize>, Range<usize>) {
    let prefix: usize = before.chars().zip(after.chars())
        .take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    let suffix: usize = before[prefix..].chars().rev().zip(after[prefix..].chars().rev())
        .take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    (prefix..before.len() - suffix, prefix..after.len() - suffix)
}

#[cfg(test)]
mod tests {
    use super::{changed_spans, move_filter};

    #[test]
    fn change_spans_keep_multibyte_names_on_character_boundaries() {
        let before = "方案_旧版🪴.md";
        let after = "方案_新版🪴.md";
        let (removed, added) = changed_spans(before, after);
        assert_eq!((&before[removed], &after[added]), ("旧", "新"));
    }

    #[test]
    fn change_spans_do_not_overlap_the_shared_prefix_and_suffix() {
        let (removed, added) = changed_spans("img 7.png", "img 007.png");
        assert!(removed.is_empty());
        assert_eq!(&"img 007.png"[added], "00");
        let (removed, added) = changed_spans("重复重复", "重复");
        assert_eq!(&"重复重复"[removed], "重复");
        assert!(added.is_empty());
    }

    #[test]
    fn filter_navigation_wraps_and_uses_only_enabled_filters() {
        assert_eq!(move_filter("left", 0, 4), Some(3));
        assert_eq!(move_filter("right", 3, 4), Some(0));
        assert_eq!(move_filter("home", 2, 4), Some(0));
        assert_eq!(move_filter("end", 1, 4), Some(3));
        assert_eq!(move_filter("right", 0, 1), None);
        assert_eq!(move_filter("left", 2, 1), None);
        assert_eq!(move_filter("tab", 0, 4), None);
    }
}
