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

    fn lock_owner_control(
        &self,
        id: u64,
        runtime_id: u64,
        label: &str,
        help: Option<&str>,
        enabled: bool,
        checked: Option<bool>,
        body: Div,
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
        let mut body = body.id(("lock-owner-control", id)).track_focus(&focus).tab_stop(enabled)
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
        self.lock_owner_control(id, id, label, Some(label), enabled, Some(checked), row, action, cx)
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
        let bg = if matches!(tone, Tone::Danger) { t.danger } else { t.accent };
        let ink = if accent { t.on_accent } else if enabled { t.text } else { t.disabled };
        let body = div().h(px(height)).flex_none().flex().items_center().justify_center().gap(px(6.))
            .rounded(px(ui_style::CornerRadii::new(t).control))
            .text_size(px(t.font_size)).text_color(rgb(ink))
            .when(icon_only, |d| d.w(px(height)))
            .when(!icon_only, |d| d.px(px(9.)))
            .when(outline, |d| d.border_1().border_color(rgb(t.border))
                .bg(ui_style::surface(t, t.raised)))
            .when(accent, |d| d.bg(ui_style::surface(t, bg)).font_weight(FontWeight::SEMIBOLD))
            .when(enabled, |d| d.hover(|d| {
                let fill = if accent { ui_style::control_state::selected_hover_rgb(ink, bg) } else { t.hover };
                d.bg(ui_style::surface(t, fill))
            }))
            .when_some(icon, |d, glyph| d.child(ui_style::glyph(glyph, t.font_size, ink)))
            .when(!icon_only, |d| d.child(div().whitespace_nowrap().child(label.to_owned())));
        self.lock_owner_control(id, runtime_id, label, help.or(icon_only.then_some(label)), enabled, None, body, action, cx)
    }

    pub(crate) fn render_lock_owners(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.lock_owners.clone()?;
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
        let end_all = selected > 1 && selected == state.owners().len();
        let report = state.report.as_ref();
        let count = state.owners().len();
        // Reserve space for both the visible rows and confirmation controls
        // in a short window. The suspended controls return on cancellation.
        let show_toolbar = state.confirm_end.is_none() || available_height >= 320. * scale;
        let show_pathbar = state.confirm_end.is_none() || available_height >= 225. * scale;
        let resource_count: usize = state.owners().iter().filter(|owner| state.expanded.contains(&owner.key()))
            .map(|owner| owner.files.len() + owner.references.len() + owner.modules.len()).sum();
        let rows_height = if count == 0 { 68. * scale } else {
            count as f32 * (process_row_height(&t) + 2.) + resource_count.min(32) as f32 * resource_row_height(&t)
                + if resource_count > 0 { 7. } else { 0. }
        };
        let footer_height = if let Some(confirm) = &state.confirm_end {
            let lines = if confirm.owners.len() == 1 { 3. } else { 2. };
            control + line * lines + padding * 2. + gap * 3.
        } else if state.show_diagnostics || !state.action_note.is_empty() || !state.error.is_empty() || state.busy {
            line * 2. + gap * 2.
        } else { 0. };
        let toolbar_height = if !show_toolbar { 0. }
            else if width < 270. * scale { control * 2. + gap }
            else { control };
        let path_height = if show_pathbar { control + 4. } else { 0. };
        let preferred_height = padding * 2. + gap * 5. + control * 2. + path_height
            + toolbar_height + 4. + rows_height + footer_height;
        let height = preferred_height.min(available_height);
        let title = div().flex_shrink_0().w_full().flex().items_center().justify_between()
            .child(div().min_w_0().truncate().text_size(px(t.font_size * 1.14)).font_weight(FontWeight::SEMIBOLD)
                .child(tr("谁在占用")))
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
        let is_folder = state.drive.is_some() || report.is_none_or(|report| report.coverage.processes_seen > 0);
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
            .child(self.lock_owner_button(71608, 71608, tr("复制路径"), None, Some(Glyph::Copy), true, !full.is_empty(), Tone::Ghost,
                move |_, cx| cx.write_to_clipboard(ClipboardItem::new_string(full.clone())), cx))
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
        let commands = div().w_full().min_w_0().flex_shrink_0().flex().flex_wrap().items_center().gap(px(gap))
            .child(self.lock_owner_button(71604, 71604, tr("lock.owner.release"), Some(tr("lock.owner.release_help")), Some(Glyph::Unlock), false,
                enabled && selected != 0 && state.confirm_end.is_none(), Tone::Primary,
                move |host, cx| host.run_lock_owner_action(generation, process::Action::Release, None, cx), cx))
            .child(self.lock_owner_button(71605, 71605, tr(if end_all { "lock.owner.end_all" } else { "lock.owner.end_selected" }),
                Some(tr("lock.owner.end_help")), Some(Glyph::Close), false,
                enabled && selected != 0 && state.confirm_end.is_none(), Tone::Secondary,
                move |host, cx| host.request_lock_owner_end(generation, cx), cx))
            .when(report.is_some() || !state.error.is_empty(), |d| d.child(
                div().ml_auto().flex_none().child(self.lock_owner_button(71603, 71603,
                    tr("lock.owner.more_details"), None, Some(if state.show_diagnostics { Glyph::ChevronDown } else { Glyph::Info }),
                    compact, true, Tone::Ghost, |host, cx| {
                        if let Some(state) = host.lock_owners.as_mut() {
                            state.show_diagnostics = !state.show_diagnostics;
                            cx.notify();
                        }
                    }, cx))));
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
            .when_some(columns, |d, columns| d
                .child(div().flex_none().w(columns.pid).text_right().text_color(rgb(t.muted))
                    .text_size(px(t.details_font_size)).child("PID"))
                .child(div().flex_none().w(columns.items).text_right().text_color(rgb(t.muted))
                    .text_size(px(t.details_font_size)).truncate().child(tr("lock.owner.items_column"))));
        let mut rows = div().id("lock-owner-content").track_scroll(&state.scroll).overflow_y_scroll()
            .w_full().h_full().min_h_0().min_w_0().pr(px(list_gutter)).flex().flex_col().gap(px(2.));
        for (index, owner) in state.owners().iter().enumerate() {
            rows = rows.child(self.lock_owner_row(owner, index, &state, columns, &t, cx));
        }
        if count == 0 {
            let key = if state.busy { "正在检查占用…" }
                else if !state.error.is_empty() { "检查失败，请刷新重试" }
                else if report.is_some_and(|report| report.cancelled) { "查询已取消" }
                else if report.is_some_and(|report| report.partial) { "可检查范围内未发现占用进程" }
                else { "当前检查范围内未发现占用进程" };
            rows = rows.child(div().p(px(padding)).w_full().text_color(rgb(t.muted)).child(tr(key)));
        }
        let tree = div().relative().flex_1().min_h_0().w_full().child(rows)
            .child(owner_scrollbar(&state, t.muted));
        let mut panel = div().id("lock-owner-card").w(px(width)).h(px(height)).min_h_0().min_w_0().overflow_hidden()
            .p(px(padding)).rounded(px(radius.surface)).border_1().border_color(rgb(t.border))
            .bg(ui_style::role_surface(&t, ui_style::SurfaceRole::Floating)).shadow_md()
            .font(ui_style::font(&t)).text_size(px(t.font_size)).text_color(rgb(t.text))
            .flex().flex_col().gap(px(gap))
            .child(title).when(show_pathbar, |d| d.child(pathbar))
            .when(show_toolbar, |d| d.child(commands)).child(scope).child(tree);
        if let Some(confirm) = &state.confirm_end {
            panel = panel.child(self.lock_owner_confirmation(confirm, &state, &t, padding, enabled, cx));
        } else {
            let status = if !state.action_note.is_empty() { Some(state.action_note.clone()) }
                else if !state.error.is_empty() { Some(tr("检查失败，请刷新重试").to_owned()) }
                else if state.busy && report.is_some() { Some(tr("正在刷新…").to_owned()) }
                else { None };
            let details = state.show_diagnostics.then(|| {
                if !state.error.is_empty() {
                    return state.error.clone();
                }
                let Some(report) = report else { return String::new(); };
                let counts = if report.coverage.processes_seen > 0 {
                    fmt("lock.owner.scan_summary", &[("processes",report.coverage.processes_checked.to_string()),("owners",report.owners.len().to_string())])
                } else {
                    format!("{} {}",tr("已检查"),report.scanned)
                };
                let mut parts = vec![counts];
                if report.partial || report.coverage.references_limited { parts.push(tr("部分结果").to_owned()); }
                parts.extend(report.notices.iter().cloned());
                parts.join(" · ")
            });
            let footer = [status, details].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
            if !footer.is_empty() {
                panel = panel.child(div().id("lock-owner-status").w_full().flex_none().min_w_0().max_h(px(line * 2. + 7.))
                    .overflow_y_scroll().pt(px(4.)).px(px(4.)).border_t_1().border_color(rgb(t.border))
                    .text_color(rgb(t.muted)).text_size(px(t.details_font_size)).child(footer));
            }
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
        let info = div().w_full().min_w_0().flex().flex_col().gap(px(2.))
            .child(semantic::element(div().w_full().min_w_0().whitespace_normal().font_weight(FontWeight::SEMIBOLD)
                .child(title.clone()), 71609, 1, Role::Label, title, None, None, &frame).author_id("fm-71609".into()))
            .when_some(single_owner, |d, owner| {
                let text = format!("{} · PID {}", owner.name(), owner.pid);
                let hint = text.clone();
                let theme = t.clone();
                let body = div().id("lock-owner-confirm-target").w_full().min_w_0().h(px(line)).overflow_hidden()
                    .child(middle_ellipsis::render(text.clone(), t))
                    .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: theme.clone() }).into());
                d.child(semantic::element(body, 71611, 1, Role::Label, text, None, None, &frame)
                    .author_id("fm-71611".into()))
            })
            .child(semantic::element(div().w_full().min_w_0().whitespace_normal()
                .text_color(rgb(t.muted)).text_size(px(t.details_font_size)).child(warning),
                71610, 1, Role::Label, warning, None, None, &frame).author_id("fm-71610".into()));
        div().id("lock-owner-confirmation").w_full().min_w_0().flex_none().flex().flex_col().gap(px(7.))
            .p(px(padding)).rounded(px(radius.control)).bg(ui_style::surface(t, t.canvas))
            .border_1().border_color(rgb(t.border))
            .child(info)
            .child(div().w_full().min_w_0().flex_none().flex().items_center().justify_end().gap(px(6.))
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

fn owner_scrollbar(state: &State, ink: u32) -> impl IntoElement {
    let measure = Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
    let measured = measure.clone();
    let paint_scroll = state.scroll.clone();
    let press_scroll = state.scroll.clone();
    let wheel_scroll = state.scroll.clone();
    let paint_grab = state.scroll_grab.clone();
    let press_grab = state.scroll_grab.clone();
    div().id("lock-owner-scrollbar").absolute().right_0().top_0().bottom_0().w(px(9.)).occlude()
        .child(canvas(move |bounds, _, _| measured.set(bounds), move |bounds, _, window, _| {
            let height = f32::from(bounds.size.height);
            let total = height + f32::from(paint_scroll.max_offset().height);
            let geometry = scrollbar::Geometry::new(height, total);
            if geometry.max_scroll <= 0. { return; }
            let width = scrollbar::thumb_width(bounds.contains(&window.mouse_position()), paint_grab.get().is_some());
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
