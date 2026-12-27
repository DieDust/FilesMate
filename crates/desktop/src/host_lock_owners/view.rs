//! Path and actions stay in view while the process tree scrolls.
use super::*;
use crate::{operation_history::middle_ellipsis, scrollbar, scroll_drag, ui_catalog::Glyph};
use fm_platform_windows::accessibility::Role;

#[derive(Clone, Copy)]
enum Tone {
    Ghost,
    Primary,
    Secondary,
    Danger,
}

#[derive(Clone, Copy)]
pub(super) struct OwnerColumns {
    pub(super) pid: Pixels,
    pub(super) items: Pixels,
}

pub(super) fn detail_line(t: &ThemeSnapshot) -> f32 {
    (t.details_font_size * 1.45).max(17.)
}

pub(super) fn process_row_height(t: &ThemeSnapshot) -> f32 {
    (t.font_size * 1.42 + detail_line(t) + 9.).max(42.)
}

pub(super) fn resource_row_height(t: &ThemeSnapshot) -> f32 {
    (detail_line(t) + 5.).max(22.)
}

fn control_height(t: &ThemeSnapshot) -> f32 {
    ui_style::Metrics::new(t).control_height
}

fn query_error_key(error: &str) -> &'static str {
    if error == "Owner target changed" || error.contains("identity changed") {
        "lock.owner.target_changed"
    } else if error == "Owner access denied" {
        "lock.owner.access_denied"
    } else if error.contains("timed out") || error.contains("deadline") {
        "lock.owner.timeout"
    } else if error.contains("still ending") {
        "lock.owner.retry_later"
    } else if error.contains("local drive") || error.contains("Reparse paths") {
        "lock.owner.unsupported"
    } else {
        "lock.owner.unavailable"
    }
}

pub(super) fn report_details(report: &native::Report) -> String {
    let tr = fm_settings::localization::tr;
    let fmt = fm_settings::localization::format;
    let c = &report.coverage;
    let mut parts = vec![if c.processes_seen > 0 {
        fmt("lock.owner.scan_summary", &[("processes", c.processes_checked.to_string()), ("owners", report.owners.len().to_string())])
    } else {
        fmt("lock.owner.files_checked", &[("count", report.scanned.to_string())])
    }];
    for (key, n) in [("lock.owner.restricted_count", c.processes_restricted), ("lock.owner.unresolved", c.unresolved_handles)] {
        if n != 0 { parts.push(fmt(key, &[("count", n.to_string())])); }
    }
    if c.references_limited { parts.push(tr("lock.owner.paths_limited").to_owned()); }
    if c.truncated || c.processes_unavailable > 0 || !report.notices.is_empty()
        || report.partial && c.processes_restricted == 0 && c.unresolved_handles == 0 {
        parts.push(tr("lock.owner.limited").to_owned());
    }
    parts.join(" · ")
}

impl Browser {
    fn restore_lock_owner_focus(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = &self.lock_owners else {
            window.focus(&self.focus);
            return;
        };
        let next = match id {
            71605 if state.confirm_end.is_some() => 71607,
            71607 => 71605,
            _ => return,
        };
        window.focus(&self.semantic_focus(next, cx));
    }

    pub(super) fn lock_owner_control(
        &self,
        id: u64,
        runtime_id: u64,
        label: &str,
        help: Option<&str>,
        enabled: bool,
        checked: Option<bool>,
        body: Stateful<Div>,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focus = self.semantic_focus(id, cx);
        let click_focus = focus.clone();
        let key_focus = focus.clone();
        let run: semantic::Command = Rc::new(move |host, cx| {
            if enabled { action(host, cx); }
        });
        let click = run.clone();
        let key = run.clone();
        let mut body = body.track_focus(&focus).tab_stop(enabled)
            .when(enabled, |d| d.cursor_pointer()
                .on_click(cx.listener(move |host, event: &ClickEvent, window, cx| {
                    if !event.is_keyboard() {
                        window.focus(&click_focus);
                        click(host, cx);
                        host.restore_lock_owner_focus(id, window, cx);
                    }
                    cx.stop_propagation();
                }))
                .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                    if key_focus.is_focused(window) && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        if !event.is_held {
                            key(host, cx);
                            host.restore_lock_owner_focus(id, window, cx);
                        }
                        cx.stop_propagation();
                    }
                })));
        if let Some(help) = help {
            let text = help.to_owned();
            let theme = self.theme.read(cx).clone();
            body = body.tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: text.clone(), theme: theme.clone() }).into());
        }
        semantic::element(body, runtime_id, 1, if checked.is_some() { Role::CheckBox } else { Role::Button },
            label, Some(semantic::Route::Button {key:"lock-owner-control",run}), Some(focus),
            self.accessibility_frame.as_ref().expect("frame before owner card"))
            .author_id(format!("fm-{id}")).disabled(!enabled)
            .when_some(checked, |item, checked| item.checked(checked))
            .description(help.map(str::to_owned)).into_any_element()
    }

    pub(super) fn lock_owner_checkbox(
        &self,
        id: u64,
        label: &str,
        checked: bool,
        enabled: bool,
        show_label: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx);
        let row = div().flex_none().h(px(control_height(t)))
            .flex().items_center().justify_center().px(px(4.)).gap(px(5.))
            .rounded(px(ui_style::CornerRadii::new(t).control))
            .text_size(px(t.details_font_size)).text_color(rgb(if enabled { t.muted } else { t.disabled }))
            .when(enabled, |d| d.hover(|d| d.bg(ui_style::command_hover_surface(t, false))))
            .child(ui_style::checkbox(checked, t))
            .when(show_label, |d| d.child(label.to_owned()));
        self.lock_owner_control(id, id, label, Some(label), enabled, Some(checked), row.id(("lock-owner-control", id)), action, cx)
    }

    fn lock_owner_button(
        &self,
        id: u64,
        runtime_id: u64,
        label: &str,
        help: Option<&str>,
        icon: Option<Glyph>,
        icon_only: bool,
        enabled: bool,
        tone: Tone,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx);
        let height = control_height(t);
        let accent = enabled && matches!(tone, Tone::Primary | Tone::Danger);
        let outline = matches!(tone, Tone::Secondary);
        use ui_style::button::{Face, Tone as FaceTone};
        let face = Face::new(t, match tone {
            Tone::Ghost => FaceTone::Quiet, Tone::Primary => FaceTone::Primary,
            Tone::Secondary => FaceTone::Neutral, Tone::Danger => FaceTone::DangerSolid,
        }, enabled);
        let ink = face.ink;
        let body = face.feedback(div().id(("lock-owner-control", id)).h(px(height)).flex_none().flex().items_center().justify_center().gap(px(6.))
            .rounded(px(ui_style::CornerRadii::new(t).control))
            .text_size(px(t.font_size)).text_color(rgb(ink))
            .when(icon_only, |d| d.w(px(height)))
            .when(!icon_only, |d| d.px(px(9.)))
            .when(outline, |d| d.border_1().border_color(rgb(t.border))
                .bg(ui_style::surface(t, t.raised)))
            .when(accent, |d| d.bg(ui_style::surface(t, face.fill)).font_weight(FontWeight::SEMIBOLD))
            .when_some(icon, |d, glyph| d.child(ui_style::glyph(glyph, t.font_size, ink)))
            .when(!icon_only, |d| d.child(div().whitespace_nowrap().child(label.to_owned()))));
        self.lock_owner_control(id, runtime_id, label, help.or(icon_only.then_some(label)), enabled, None, body, action, cx)
    }

    pub(crate) fn render_lock_owners(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.lock_owners.as_ref()?;
        let t = self.theme.read(cx).clone();
        let tr = fm_settings::localization::tr;
        let fmt = fm_settings::localization::format;
        let scale = (t.font_size / 14.).clamp(0.85, 1.8);
        let width = (f32::from(window.viewport_size().width) - 24.).clamp(1., 636. * scale);
        let available_height = (f32::from(window.viewport_size().height) - 24.).clamp(1., 560. * scale);
        let compact = width < 470. * scale;
        let columns = (!compact).then_some(OwnerColumns {
            pid: px(66. * scale),
            items: px(72. * scale),
        });
        let line = detail_line(&t);
        let padding = (10. * scale).max(7.);
        let gap = (5. * scale).max(4.);
        let control = control_height(&t);
        let list_gutter = 9.;
        let radius = ui_style::CornerRadii::new(&t);
        let generation = state.generation;
        let enabled = state.ready(generation);
        let selected = state.selected().count();
        let eligible = state.owners().iter().filter(|owner| owner.can_end).count();
        let recycle = state.recycle.is_some();
        let end_all = selected > 1 && selected == state.owners().len();
        let report = state.report.as_ref().filter(|_| state.error.is_empty());
        let count = state.owners().len();
        let partial = report.is_some_and(|r| r.partial || r.coverage.references_limited);
        let can_show_details = !state.busy && report.is_some_and(|r| !r.cancelled);
        // Reserve space for both the visible rows and confirmation controls
        // in a short window. The suspended controls return on cancellation.
        let show_toolbar = state.confirm_end.is_none() || available_height >= 320. * scale;
        let show_pathbar = state.confirm_end.is_none() || available_height >= 225. * scale;
        let resource_count: usize = state.owners().iter().zip(&state.resources)
            .filter(|(owner, _)| state.expanded.contains(&owner.key())).map(|(_, paths)| paths.len()).sum();
        let rows_height = if count == 0 {
            // The progress bar and longer status strings must fit below the badge.
            36. * scale + line * (if compact { 3. } else { 2. }) + gap * 2.
                + if state.busy { 28. } else { 10. }
        } else {
            count as f32 * (process_row_height(&t) + 2.) + resource_count.min(32) as f32 * resource_row_height(&t)
                + if resource_count > 0 { 7. } else { 0. }
        };
        let footer_height = if let Some(confirm) = &state.confirm_end {
            let lines = if confirm.owners.len() == 1 { 3. } else { 2. };
            control + line * lines + padding * 2. + gap * 3.
        } else if state.show_diagnostics && can_show_details || !state.action_note.is_empty() || state.busy && count > 0 {
            line * 2. + gap * 2.
        } else { 0. };
        let toolbar_height = if recycle {
            let buttons = if count > 0 && compact { 2. } else { 1. };
            let message = if count > 0 { line * if compact { 4. } else { 2. } + gap } else { 0. };
            message + (control + gap) * buttons
        } else if !show_toolbar { 0. }
            else if width < 270. * scale { control * 2. + gap }
            else { control };
        let path_height = if show_pathbar { control + 4. } else { 0. };
        let preferred_height = padding * 2. + gap * 5. + control * 2. + path_height
            + toolbar_height + 4. + rows_height + footer_height;
        let height = preferred_height.min(available_height);
        let caption = tr(if !recycle { "谁在占用" } else if count > 0 { "lock.recycle.title" } else { "未移到回收站" });
        let heading = div().min_w_0().flex_1().truncate().text_size(px(t.font_size * 1.14))
            .font_weight(FontWeight::SEMIBOLD).child(caption);
        let title = div().flex_shrink_0().w_full().flex().items_center().justify_between()
            .child(semantic::element(heading, 71619, 1, Role::Label, caption,
                None, None, self.accessibility_frame.as_ref().expect("frame before owner title")))
            .when(can_show_details && state.confirm_end.is_none() && !(recycle && compact), |d| {
                let copied = state.copied(71614);
                d.child(self.lock_owner_button(71614, 71614,
                    tr(if copied { "已复制" } else { "lock.owner.copy_report" }),
                    Some(tr("lock.owner.copy_report_tip")),
                    Some(if copied { Glyph::Check } else { Glyph::Copy }), compact, enabled, Tone::Ghost,
                    move |host, cx| {
                        if let Some(text) = host.lock_owners.as_ref().and_then(|s| s.report_text(generation)) {
                            host.copy_owner_text(generation, 71614, text, cx);
                        }
                    }, cx))
            })
            .child(self.lock_owner_button(71600, 71600, tr("关闭"), None, Some(Glyph::Close), true, true, Tone::Ghost,
                |host, cx| {
                    if let Some(state) = &host.lock_owners {
                        record(serde_json::json!({"event":"lock_owner_card_closed","generation":state.generation,"busy":state.busy}));
                    }
                    host.lock_owners = None;
                    cx.notify();
                }, cx));
        let location = state.files.first().map(|file| file.path.as_path()).or(state.drive.as_deref())
            .map(|path| path.to_string_lossy().into_owned()).unwrap_or_default();
        let full = if state.files.len() < 2 { location.clone() } else {
            state.files.iter().map(|file| file.path.to_string_lossy()).collect::<Vec<_>>().join("\n")
        };
        let for_tooltip = full.clone();
        let tooltip = t.clone();
        let is_folder = state.drive.is_some() || state.first_is_folder
            .unwrap_or_else(|| report.is_some_and(|report| report.coverage.processes_seen > 0));
        let path = div().id("lock-owner-path").flex_1().min_w_0().flex().items_center().gap(px(7.))
            .pl(px(padding))
            .child(crate::ui_icons::bundled_file_icon(&location, is_folder, (t.font_size * 1.30).max(17.)))
            .child(div().flex_1().min_w_0().h(px(line)).overflow_hidden().child(middle_ellipsis::render(location, &t)))
            .when(state.files.len() > 1, |d| d.child(div().flex_none().text_color(rgb(t.muted)).child(format!("+{}",state.files.len() - 1))))
            .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: for_tooltip.clone(), theme: tooltip.clone() }).into());
        let pathbar = div().flex_shrink_0().w_full().min_w_0().h(px(control + 4.)).flex().items_center().gap(px(3.))
            .pr(px(2.)).rounded(px(radius.control)).bg(ui_style::surface(&t, t.canvas))
            .border_1().border_color(rgb(t.border))
            .child(path)
            .child(self.lock_owner_button(71608, 71608, tr("复制路径"), None,
                Some(if state.copied(71608) { Glyph::Check } else { Glyph::CopyPath }),
                true, !full.is_empty(), Tone::Ghost,
                move |host, cx| host.copy_owner_text(generation, 71608, full.clone(), cx), cx))
            .child(if state.busy {
                let cancel_node = cancel_identity::node(generation);
                self.lock_owner_button(71602, cancel_node.unwrap_or(71602), tr("取消查询"), None, Some(Glyph::Stop), true,
                    !state.lifetime.0.is_cancelled() && cancel_node.is_some(), Tone::Ghost, move |host, cx| {
                        if let Some(state) = &host.lock_owners {
                            if cancel_identity::accepts(generation, state.generation, state.busy, state.lifetime.0.is_cancelled()) {
                                record(serde_json::json!({"event":"lock_owner_cancel_requested","generation":generation}));
                                state.lifetime.0.cancel();
                                cx.notify();
                            } else {
                                record(serde_json::json!({"event":"lock_owner_cancel_stale","captured_generation":generation,"current_generation":state.generation}));
                            }
                        }
                    }, cx)
            } else {
                self.lock_owner_button(71601, 71601, tr("刷新"), None, Some(Glyph::Refresh), true, !state.acting, Tone::Ghost,
                    |host, cx| host.refresh_lock_owners(cx), cx)
            });
        let mut details_button = can_show_details.then(|| self.lock_owner_button(71603, 71603,
            tr("lock.owner.more_details"), None, Some(if state.show_diagnostics { Glyph::ChevronDown } else { Glyph::Info }),
            compact && count > 0, true, Tone::Ghost, |host, cx| {
                if let Some(state) = host.lock_owners.as_mut() {
                    state.show_diagnostics = !state.show_diagnostics;
                    cx.notify();
                }
            }, cx));
        let commands = (!recycle && show_toolbar && count > 0).then(|| div().w_full().min_w_0().flex_shrink_0().flex().flex_wrap().items_center().gap(px(gap))
            .child(self.lock_owner_button(71604, 71604, tr("lock.owner.release"), Some(tr("lock.owner.release_help")), Some(Glyph::Unlock), false,
                enabled && selected != 0 && state.confirm_end.is_none(), Tone::Primary,
                move |host, cx| host.run_lock_owner_action(generation, process::Action::Release, None, cx), cx))
            .child(self.lock_owner_button(71605, 71605, tr(if end_all { "lock.owner.end_all" } else { "lock.owner.end_selected" }),
                Some(tr("lock.owner.end_help")), Some(Glyph::Close), false,
                enabled && selected != 0 && state.confirm_end.is_none(), Tone::Secondary,
                move |host, cx| host.request_lock_owner_end(generation, cx), cx))
            .when_some(details_button.take(), |d, button| d.child(div().ml_auto().flex_none().child(button))));
        let scope = div().flex_none().w_full().min_w_0().h(px(control)).flex().items_center()
            .pl(px(2.)).pr(px(list_gutter + 7.)).gap(px(gap))
            .rounded(px(radius.row)).bg(ui_style::surface(&t, t.canvas))
            .child(self.lock_owner_checkbox(71612, tr("全选"), selected > 0 && selected == eligible,
                eligible > 0 && enabled, false, move |host, cx| host.toggle_all_lock_owners(generation, cx), cx))
            .child(div().flex_1().min_w_0().flex().items_center().gap(px(gap * 1.5))
                .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD)
                    .child(fmt("lock.owner.process_count", &[("count", count.to_string())])))
                .when(selected != eligible && eligible > 0, |d| d.child(div().min_w_0().truncate()
                    .font_weight(FontWeight::NORMAL).text_size(px(t.details_font_size)).text_color(rgb(t.muted))
                    .child(fmt("lock.owner.selected_count", &[("count", selected.to_string())])))))
            .when(partial && !state.busy && count > 0 && !compact, |d| d.child(
                div().flex_none().rounded_full().px(px(7.)).py(px(2.)).bg(rgba((t.accent << 8) | 0x1c))
                    .text_size(px(t.details_font_size)).text_color(rgb(t.text)).child(tr("部分结果"))))
            .when_some(columns, |d, columns| d
                .child(div().flex_none().w(columns.pid).text_right().text_color(rgb(t.muted))
                    .text_size(px(t.details_font_size)).child("PID"))
                .child(div().flex_none().w(columns.items).text_right().text_color(rgb(t.muted))
                    .text_size(px(t.details_font_size)).truncate().child(tr("lock.owner.items_column"))));
        let mut rows = div().id("lock-owner-content").track_scroll(&state.scroll).overflow_y_scroll()
            .w_full().h_full().min_h_0().min_w_0().pr(px(list_gutter)).flex().flex_col().gap(px(2.));
        for (index, owner) in state.owners().iter().enumerate() {
            rows = rows.child(self.lock_owner_row(owner, index, state, columns, &t, cx));
        }
        if count == 0 {
            let key = if state.busy && state.lifetime.0.is_cancelled() { "lock.owner.stopping" }
                else if state.busy { "正在检查占用…" }
                else if !state.error.is_empty() { query_error_key(&state.error) }
                else if report.is_some_and(|report| report.cancelled) { "lock.owner.cancelled" }
                else if recycle && report.is_some_and(|r| live_recycle::released(r, &state.files)) { "lock.recycle.released" }
                else if partial { "可检查范围内未发现占用进程" }
                else { "当前检查范围内未发现占用进程" };
            let label = tr(key);
            let message = div().w_full().flex().flex_col().items_center().justify_center().gap(px(10.))
                .px(px(padding)).py(px(gap)).text_center().text_color(rgb(t.text))
                .child(crate::notification_card::status_badge(&t,
                    if state.busy { Glyph::Refresh } else if !state.error.is_empty() || partial { Glyph::Info } else { Glyph::Unlock },
                    t.accent, 36. * scale, state.busy.then_some(generation)))
                .child(label)
                .when(state.busy, |d| d.child(div().w(px(160. * scale)).max_w_full()
                    .child(crate::notification_card::progress_meter(generation, None, &t, t.accent))));
            rows = rows.justify_center().pr(px(0.)).child(semantic::element(message, 71613, 1, Role::Label, label,
                None, None, self.accessibility_frame.as_ref().expect("frame before owner card")));
        }
        let tree = div().relative().flex_1().min_h_0().w_full().child(rows)
            .child(owner_scrollbar(state, &t));
        let mut panel = div().id("lock-owner-card").w(px(width)).h(px(height)).min_h_0().min_w_0().overflow_hidden()
            .p(px(padding)).rounded(px(radius.surface)).border_1().border_color(rgb(t.border))
            .bg(ui_style::role_surface(&t, ui_style::SurfaceRole::Floating))
            .shadow(ui_style::elevation::shadows(&t, ui_style::elevation::Elevation::Modal))
            .font(ui_style::font(&t)).text_size(px(t.font_size)).text_color(rgb(t.text))
            .flex().flex_col().gap(px(gap))
            .child(title).when(show_pathbar, |d| d.child(pathbar))
            .children(commands)
            .when(count > 0, |d| d.child(scope)).child(tree)
            .when_some(details_button.filter(|_| count == 0 && !recycle), |d, button| {
                d.child(div().w_full().flex().justify_center().child(button))
            });
        if let Some(confirm) = &state.confirm_end {
            panel = panel.child(self.lock_owner_confirmation(confirm, state, &t, padding, enabled, cx));
        } else {
            let status = if !state.action_note.is_empty() { Some(state.action_note.clone()) }
                else if state.busy && count > 0 { Some(tr("正在刷新…").to_owned()) }
                else { None };
            let details = report.filter(|_| state.show_diagnostics && can_show_details).map(report_details);
            let footer = [status, details].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
            if !footer.is_empty() {
                let status = div().id("lock-owner-status").w_full().flex_none().min_w_0().max_h(px(line * 2. + 7.))
                    .overflow_y_scroll().pt(px(4.)).px(px(4.)).border_t_1().border_color(rgb(t.border))
                    .text_color(rgb(t.muted)).text_size(px(t.details_font_size)).child(footer.clone());
                panel = panel.child(semantic::element(status, 71620, 1, Role::Label, footer,
                    None, None, self.accessibility_frame.as_ref().expect("frame before owner status")));
            }
        }
        if recycle {
            let question = tr("lock.recycle.question");
            let close = self.lock_owner_button(71617, 71617, tr("取消"), None, None, false, true, Tone::Ghost,
                move |host, cx| {
                    if host.lock_owners.as_ref().is_some_and(|s| s.generation == generation) {
                        host.lock_owners = None;
                        cx.notify();
                    }
                }, cx);
            let retry = self.lock_owner_button(71616, 71616, tr("lock.recycle.retry"), None, None, false,
                !state.busy && !state.acting && query_error_key(&state.error) != "lock.owner.target_changed",
                if count == 0 { Tone::Primary } else { Tone::Secondary },
                move |host, cx| host.retry_locked_recycle(generation, cx), cx);
            let release = (count > 0 && eligible > 0).then(|| self.lock_owner_button(
                71615, 71615, tr("lock.recycle.release"), Some(question), Some(Glyph::Unlock), false,
                enabled && selected > 0, Tone::Primary,
                move |host, cx| host.run_lock_owner_action(generation, process::Action::Release, None, cx), cx));
            if release.is_some() {
                let hint = div().w_full().min_w_0().flex_none().whitespace_normal().text_color(rgb(t.muted))
                    .text_size(px(t.details_font_size)).line_height(px(line)).child(question);
                panel = panel.child(semantic::element(hint, 71618, 1, Role::Label, question,
                    None, None, self.accessibility_frame.as_ref().expect("frame before owner question")));
            }
            panel = panel.child(div().w_full().flex_none().flex().flex_wrap().items_center().justify_end()
                .gap(px(gap)).child(close).child(retry).children(release));
        }
        Some(div().absolute().inset_0().occlude().p(px(12.)).flex().items_center().justify_center().bg(rgba(0x00000045))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(panel).into_any_element())
    }

    fn lock_owner_confirmation(
        &self, request: &EndRequest, state: &State, t: &ThemeSnapshot, padding: f32,
        enabled: bool, cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tr = fm_settings::localization::tr;
        let fmt = fm_settings::localization::format;
        let line = detail_line(t);
        let generation = state.generation;
        let token = request.token;
        let runtime_id = (token < 1 << 48).then(|| (1 << 52) + token);
        let single_owner = (request.owners.len() == 1).then(|| request.owners.iter().next()).flatten()
            .and_then(|key| state.owners().iter().find(|owner| owner.key() == *key));
        let title = if single_owner.is_some() {
            tr("lock.owner.confirm_title").to_owned()
        } else {
            fmt("lock.owner.confirm_count", &[("count",request.owners.len().to_string())])
        };
        let warning = tr("lock.owner.unsaved_warning");
        let frame = self.accessibility_frame.as_ref().expect("frame before owner confirmation").clone();
        let radius = ui_style::CornerRadii::new(t);
        let info = div().w_full().min_w_0().flex().flex_col().gap(px(4.))
            .child(semantic::element(div().w_full().min_w_0().whitespace_normal().font_weight(FontWeight::SEMIBOLD)
                .child(title.clone()), 71609, 1, Role::Label, title, None, None, &frame).author_id("fm-71609".into()))
            .when_some(single_owner, |d, owner| {
                let text = format!("{} · PID {}", owner.name(), owner.pid);
                let body = crate::operation_dialog::line("lock-owner-confirm-target", text.clone(), t,
                    crate::ui_elided_label::Elide::Middle).h(px(line)).overflow_hidden();
                d.child(semantic::element(body, 71611, 1, Role::Label, text, None, None, &frame)
                    .author_id("fm-71611".into()))
            })
            .child(semantic::element(crate::operation_dialog::subtitle(warning, t),
                71610, 1, Role::Label, warning, None, None, &frame).author_id("fm-71610".into()));
        div().id("lock-owner-confirmation").w_full().min_w_0().flex_none().flex().flex_col().gap(px(7.))
            .p(px(padding)).rounded(px(radius.control)).bg(ui_style::surface(t, t.canvas))
            .border_1().border_color(rgb(t.border))
            .child(info)
            .child(crate::operation_dialog::actions().flex_none()
                .child(self.lock_owner_button(71607, 71607, tr("取消"), None, None, false, true, Tone::Secondary,
                    move |host, cx| {
                        if let Some(s) = host.lock_owners.as_mut().filter(|s| s.generation == generation) {
                            s.confirm_end = None;
                            cx.notify();
                        }
                    }, cx))
                .child(self.lock_owner_button(71606, runtime_id.unwrap_or(71606), tr("lock.owner.confirm_end"), None, None, false,
                    enabled && runtime_id.is_some(), Tone::Danger, move |host, cx|
                    host.run_lock_owner_action(generation, process::Action::End, Some(token), cx), cx)))
    }
}

fn owner_scrollbar(state: &State, theme: &ThemeSnapshot) -> impl IntoElement + use<> {
    let measure = Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
    let measured = measure.clone();
    let paint_scroll = state.scroll.clone();
    let press_scroll = state.scroll.clone();
    let wheel_scroll = state.scroll.clone();
    let paint_grab = state.scroll_grab.clone();
    let press_grab = state.scroll_grab.clone();
    let (ink, animation_ms, reduce_motion) = (theme.muted, theme.animation_ms, theme.reduce_motion);
    div().id("lock-owner-scrollbar").absolute().right_0().top_0().bottom_0().w(px(9.)).occlude()
        .child(canvas(move |bounds, _, _| measured.set(bounds), move |bounds, _, window, _| {
            let height = f32::from(bounds.size.height);
            let total = height + f32::from(paint_scroll.max_offset().height);
            let geometry = scrollbar::Geometry::new(height, total);
            if geometry.max_scroll <= 0. { return; }
            let width = scrollbar::animated_width("lock-owner-rail-width", bounds, paint_grab.get().is_some(),
                animation_ms, reduce_motion, window);
            let thumb = Bounds::new(
                point(bounds.origin.x + px((9. - width) / 2.), bounds.top() + px(geometry.thumb_top(-f32::from(paint_scroll.offset().y)))),
                size(px(width), px(geometry.thumb)),
            );
            window.paint_quad(fill(thumb, scrollbar::ink(ink, 0.52)).corner_radii(px(width / 2.)));
            let drag = paint_grab.clone();
            let release = paint_grab.clone();
            let handle = paint_scroll.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                if phase != DispatchPhase::Capture { return; }
                let Some(grab) = drag.get() else { return; };
                if e.pressed_button != Some(MouseButton::Left) {
                    drag.set(None);
                } else {
                    let offset = scroll_drag::offset(height, total, f32::from(e.position.y - bounds.top()), grab);
                    handle.set_offset(point(px(0.), px(-offset)));
                    cx.stop_propagation();
                }
                w.refresh();
            });
            window.on_mouse_event(move |e: &MouseUpEvent, phase, w, _| {
                if phase == DispatchPhase::Capture && e.button == MouseButton::Left && release.take().is_some() {
                    w.refresh();
                }
            });
        }).size_full())
        .on_scroll_wheel(move |e: &ScrollWheelEvent, window, cx| {
            let y = (wheel_scroll.offset().y + e.delta.pixel_delta(px(36.)).y).clamp(-wheel_scroll.max_offset().height, px(0.));
            wheel_scroll.set_offset(point(px(0.), y));
            window.refresh();
            cx.stop_propagation();
        })
        .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, window, cx| {
            let bounds = measure.get();
            let height = f32::from(bounds.size.height);
            let total = height + f32::from(press_scroll.max_offset().height);
            let geometry = scrollbar::Geometry::new(height, total);
            if geometry.max_scroll <= 0. { return; }
            let y = f32::from(e.position.y - bounds.top());
            let grab = scroll_drag::grab_fraction(geometry, -f32::from(press_scroll.offset().y), y);
            press_grab.set(Some(grab));
            press_scroll.set_offset(point(px(0.), px(-scroll_drag::offset(height, total, y, grab))));
            window.refresh();
            cx.stop_propagation();
        })
}
