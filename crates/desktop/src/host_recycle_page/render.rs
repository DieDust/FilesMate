//! Recycle projects the existing coordinator through the shared Details table.
use super::*;
#[path = "presentation.rs"]
mod presentation;

pub(super) fn deleted_unix_ms(value: Option<u64>) -> Option<u64> {
    presentation::deleted_unix_ms(value)
}

pub(super) fn row_height(t: &ThemeSnapshot) -> f32 {
    views::presentation::main_details_theme(t).row_height
}
pub(super) fn deleted_label(value: Option<u64>) -> String {
    deleted_unix_ms(value).map(columns::local_date::format_seconds).unwrap_or_else(|| "—".into())
}

fn receipt_text(report:&fm_recycle_bin::RestoreItemReport)->String {
    let status=match &report.result {
        OperationResult::Complete{destination,..}=>fm_settings::localization::format("已恢复至 {}", &[("0", format!("{}", destination.display()))]),
        OperationResult::Cancelled=>fm_settings::localization::tr("已取消").into(),
        OperationResult::Failed{message,source_retained,..}=>fm_settings::localization::format("失败：{message} · {}", &[("message", format!("{}", message)), ("0", format!("{}", if *source_retained {fm_settings::localization::tr("回收站源保留")} else {fm_settings::localization::tr("源状态须核验")}))]),
        OperationResult::OutcomeUnknown{message}=>fm_settings::localization::format("结果须人工核验：{message}", &[("message", format!("{}", message))]),
    };
    format!("{} · {status}{}",report.identity.original_path.display(),
        report.error.as_ref().map(|e|format!(" · {}",failure_text(e))).unwrap_or_default())
}

fn recycle_item_type(entry: &fm_recycle_bin::RecycleEntry) -> String {
    use fm_settings::localization::tr;
    match entry.directory {
        Some(true) => tr("文件夹").into(),
        None => tr("未提供").into(),
        Some(false) => std::path::Path::new(&entry.name).extension()
            .map(|extension| extension.to_string_lossy().to_uppercase())
            .filter(|extension| !extension.is_empty()).unwrap_or_else(|| tr("文件").into()),
    }
}

impl Browser {
    fn recycle_table_context(&mut self, session: u64, ticket: fm_recycle_bin::RecycleTicket,
        allow_restore: bool, original: Option<PathBuf>, anchor: Point<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        if self.tabs[self.active].kind != TabKind::Recycle || self.tabs[self.active].session.id != session
            || self.operations.read(cx).recycle.page(session).and_then(|p| p.ticket) != Some(ticket) { return; }
        let Some(stamp) = self.recycle_projection(cx).map(|p| p.stamp).filter(|stamp| self.recycle_projection_current(*stamp, cx)) else { return; };
        use crate::chrome_ui::{Icon, model::{Item, Model}};
        use std::{collections::BTreeMap, rc::Rc};
        let restore = allow_restore && self.chrome_action_enabled("recycle-restore", cx);
        let refresh = self.chrome_action_enabled("recycle-refresh", cx);
        let captured_selection = self.operations.read(cx).recycle.page(session).map(|p|
            p.entries.iter().filter_map(|e| e.identity.as_ref()).filter(|id| p.is_selected(id)).cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        let mut commands = BTreeMap::<u64, semantic::Command>::new();
        commands.insert(56520, Rc::new(move |s, cx| {
            let current = s.recycle_projection_current(stamp, cx) && s.operations.read(cx).recycle.page(session).is_some_and(|p| p.ticket == Some(ticket)
                && p.entries.iter().filter_map(|e| e.identity.as_ref()).filter(|id| p.is_selected(id))
                    .eq(captured_selection.iter()));
            if allow_restore && current { s.restore_recycle_if_current(session, ticket, cx); }
        }));
        commands.insert(56521, Rc::new(move |s, cx| {
            if s.recycle_projection_current(stamp, cx)
                && s.operations.read(cx).recycle.page(session).and_then(|p| p.ticket) == Some(ticket)
                && s.chrome_action_enabled("recycle-refresh", cx) { s.recycle_command(session, false, cx); }
        }));
        let copy_available = original.is_some();
        commands.insert(56522, Rc::new(move |s, cx| {
            if s.recycle_projection_current(stamp, cx)
                && s.operations.read(cx).recycle.page(session).is_some_and(|p| p.ticket == Some(ticket)) {
                if let Some(path) = &original { cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string())); }
            }
        }));
        let icons = BTreeMap::from([(56520, Icon::from(ui_catalog::Glyph::Open)),
            (56521, Icon::from(ui_catalog::Glyph::Refresh))]);
        self.open_chrome_menu(Model::plain(vec![
            Item::command(56520, fm_settings::localization::tr("恢复所选")).enabled(restore),
            Item::command(56521, fm_settings::localization::tr("刷新")).enabled(refresh),
            Item::command(56522, fm_settings::localization::tr("复制原位置")).enabled(copy_available),
        ]), icons, commands, anchor, w, cx);
    }

    pub(crate) fn render_recycle_page(&mut self, toolbar: AnyElement, frame: &semantic::Frame,
        w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.cancel_stale_recycle_marquee(w, cx);
        self.clear_recycle_hits();
        let theme = self.theme.read(cx).clone();
        let t = self.view_presentation_theme(cx);
        let m = ui_style::Metrics::new(&theme);
        let session = self.tabs[self.active].session.id;
        let (total, ticket, selected, status, error, refresh_required, empty_feedback, load_state) = {
            let hub = self.operations.read(cx);
            let page = hub.recycle.page(session);
            let feedback = hub.recycle.empty_feedback(session).cloned();
            let status = page.map(|p| {
                if p.running {
                    if let Some(progress) = &p.progress { return super::progress_label(progress); }
                    if hub.recycle.emptying(session) {return fm_settings::localization::tr("正在清空回收站…").into();}
                    return fm_settings::localization::tr(if matches!(p.load, LoadState::Loading) {
                        "正在读取回收站…"
                    } else { "正在恢复所选项目…" }).into();
                }
                match &p.load {
                    LoadState::Unknown => fm_settings::localization::tr("尚未读取").into(),
                    LoadState::Loading => fm_settings::localization::tr("正在读取回收站…").into(),
                    LoadState::Complete => String::new(),
                    LoadState::Empty => fm_settings::localization::tr("回收站为空").into(),
                    LoadState::Cancelled => fm_settings::localization::tr("已取消").into(),
                    LoadState::Partial(e) => fm_settings::localization::format("部分结果：{e}", &[("e", e.to_string())]),
                    LoadState::Failed(e) => fm_settings::localization::format("读取失败：{e}", &[("e", e.to_string())]),
                }
            }).unwrap_or_else(|| fm_settings::localization::tr("回收站页已关闭").into());
            (page.map_or(0, |p| p.entries.len()), page.and_then(|p| p.ticket),
                page.map_or(0, |p| p.selected_count()), status, page.and_then(|p| p.error.clone()),
                hub.recycle.refresh_required(session), feedback,
                page.map(|p| p.load.clone()).unwrap_or(LoadState::Unknown))
        };
        let projection = self.recycle_projection(cx);
        let count = projection.as_ref().map_or(0, |p| p.sources.len());
        let count_label = if count == total { count.to_string() } else { format!("{count}/{total}") };
        let chrome_width = workspace_host::pane_chrome_width(self, w);
        let density = crate::chrome_ui::Density::for_width(chrome_width);
        let shared_chrome = workspace_host::panel_mode(self);
        let chrome_sidebar_width = self.main_sidebar_width(chrome_width, density, cx);
        let sidebar_width = if shared_chrome { 0. } else { chrome_sidebar_width };
        let viewport = (workspace_host::pane_viewport_width(self, w, cx) - sidebar_width - 12. - t.gap * 2.).max(1.);
        let column_view = workspace_host::column_view(self, &self.preferences.read(cx).prefs.view);
        use fm_settings::Column;
        let layout = columns::Layout::new(&[Column::Name, Column::Type, Column::Size, Column::Modified, Column::Location],
            &column_view, viewport, t.gap);
        let header = self.render_recycle_details_header(&layout, frame, cx);
        let extent = layout.content_width;
        let list_frame = frame.clone();
        let row_layout = layout.clone();
        let list_projection = projection.clone();
        let list = uniform_list(("recycle-items", session), count,
            cx.processor(move |s, range: std::ops::Range<usize>, _w, cx| {
                if s.tabs[s.active].kind != TabKind::Recycle || s.tabs[s.active].session.id != session { return Vec::new(); }
                let visible = {
                    let hub = s.operations.read(cx);
                    let Some(page) = hub.recycle.page(session) else { return Vec::new(); };
                    let Some(current) = page.ticket.filter(|current| Some(*current) == ticket) else { return Vec::new(); };
                    let Some(projection) = list_projection.as_ref().filter(|p| p.stamp.revision == hub.recycle.revision()
                        && p.stamp.presentation == s.recycle_input.presentation && p.stamp.ticket == current) else { return Vec::new(); };
                    range.filter_map(|index| projection.source(projection.stamp, index, &page.entries, None)
                        .and_then(|source| page.entries.get(source)).map(|entry| (index, current, entry.clone(),
                        entry.identity.as_ref().is_some_and(|id| page.is_selected(id)), page.running, projection.stamp))).collect::<Vec<_>>()
                };
                let t = s.view_presentation_theme(cx);
                let details = views::presentation::DetailsMetrics::main(&t);
                visible.into_iter().map(|(index, ticket, entry, selected, running, stamp)| {
                    let node = semantic::ROW_NODE_BASE + (1u64 << 40) + index as u64;
                    let identity = entry.identity.clone();
                    let target = identity.clone();
                    let context_target = identity.clone();
                    let context_original = entry.original_path.as_ref().and_then(|p| p.parent()).map(|p| p.to_owned());
                    let name_hit = item_interaction::NameHit::default();
                    let icon_hit = item_interaction::NameHit::default();
                    let press_name = name_hit.clone();
                    let press_icon = icon_hit.clone();
                    s.register_recycle_hits(index, identity.clone(), name_hit.clone(), icon_hit.clone());
                    let display_selected = s.recycle_marquee_selected(index, selected);
                    let path = entry.original_path.as_ref().and_then(|p| p.parent())
                        .map(|p| p.display().to_string()).filter(|p| !p.is_empty())
                        .unwrap_or_else(|| fm_settings::localization::tr("未提供").into());
                    let size = if entry.directory == Some(true) { Some("—".into()) } else { entry.size.map(columns::format_size) }
                        .unwrap_or_else(|| fm_settings::localization::tr("未提供").into());
                    let kind = recycle_item_type(&entry);
                    let deleted = deleted_label(entry.deleted_filetime);
                    let diagnostics = entry.errors.iter().map(failure_text).collect::<Vec<_>>().join(" · ");
                    let name = if diagnostics.is_empty() { entry.name.clone() }
                        else { format!("{} · {}", entry.name, fm_settings::localization::tr("信息不完整")) };
                    let accessible = format!("{} · {kind} · {} · {size} · {deleted}{}", entry.name,
                        entry.original_path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| path.clone()),
                        if diagnostics.is_empty() { String::new() } else { format!(" · {diagnostics}") });
                    let hint = accessible.clone();
                    let hint_theme = t.clone();
                    let g = views::Geometry {kind: views::LayoutKind::Details, band_height: t.row_height,
                        highlight_height: (t.row_height - 2.).max(1.), item_width: row_layout.content_width,
                        viewport_width: viewport, ..Default::default()};
                    let values = [name, kind, size, deleted, path];
                    let icon_owner = cx.weak_entity();
                    let icon_target = identity.clone();
                    let icon = views::item_surface::selection_icon(
                        ui_icons::file_icon(&entry.name, entry.directory.unwrap_or(false), details.icon_size).into_any_element(),
                        details.icon_size, display_selected, !running && identity.is_some(), &t,
                        move |event, w, cx| {
                            if let Some(identity) = &icon_target {
                                let _ = icon_owner.update(cx, |s, cx| {
                                    if !event.is_keyboard() && !s.recycle_pointer_click(stamp, index, cx) { return; }
                                    s.recycle_icon_toggle(stamp, index, identity, cx);
                                    w.focus(&s.focus);
                                });
                            }
                            cx.stop_propagation();
                        });
                    let mut icon = Some(icon);
                    let content = div().relative().h_full().w(px(row_layout.content_width))
                        .flex().items_center().pl(px(row_layout.left)).pr(px(row_layout.right)).gap(px(row_layout.gap))
                        .children(row_layout.cells.iter().map(|(column, width)| {
                            let value = values[match column {
                                fm_settings::Column::Name => 0, fm_settings::Column::Type => 1,
                                fm_settings::Column::Size => 2, fm_settings::Column::Modified => 3,
                                fm_settings::Column::Location => 4, _ => unreachable!("Recycle Details column"),
                            }].clone();
                            let cell = views::presentation::table_parts::cell(*column, *width, &t).h_full().flex().items_center();
                            if *column == fm_settings::Column::Name {
                                let icon = div().relative().size(px(details.icon_size))
                                    .child(icon.take().expect("one name column"))
                                    .child(crate::drag_visuals::record_hit(icon_hit.clone())).into_any_element();
                                let inset = views::presentation::table_parts::name_inset(&row_layout, &t, &details);
                                cell.child(views::presentation::table_parts::name_content(*width, inset, icon,
                                    ui_elided_label::label(value, t.font_size, ui_elided_label::Elide::Middle)
                                        .with_name_hit(name_hit.clone(), entry.name.len()).into_any_element(), &details))
                            } else if *column == fm_settings::Column::Type {
                                views::presentation::table_parts::type_cell(cell, *width, &details).child(views::presentation::table_parts::type_badge(value,
                                    &entry.name, entry.directory.unwrap_or(false), display_selected, 1., &t, &details))
                            } else {
                                views::presentation::table_parts::metadata_cell(cell, *column, value, &t, &details)
                            }
                        }));
                    let row = views::presentation::row_frame(g, &row_layout).id(("recycle-row", index))
                        .group("directory-row").cursor_pointer()
                        .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {text: hint.clone(), theme: hint_theme.clone()}).into())
                        .child(views::presentation::row_highlight_with_region(index, display_selected, false,
                            g, &row_layout, &t, views::presentation::item_regions(g, &row_layout, &t, &details, 0)))
                        .child(content)
                        .capture_any_mouse_down(cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                            if e.button != MouseButton::Left { return; }
                            if item_interaction::name_contains(&press_name, Some(e.position))
                                || item_interaction::name_contains(&press_icon, Some(e.position)) {
                                if !running { s.recycle_pointer_item(stamp, index); }
                            } else if s.recycle_marquee_begin(e, w, cx) { cx.stop_propagation(); }
                            else { cx.stop_propagation(); }
                        }))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                            let _ = e;
                            w.focus(&s.focus); cx.stop_propagation();
                        }))
                        .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                            if !e.is_keyboard() && s.recycle_pointer_click(stamp, index, cx) {
                                if let Some(identity) = &target { s.recycle_row_click(stamp, index, identity, e.modifiers(), cx); }
                            }
                            w.focus(&s.focus); cx.stop_propagation();
                        }))
                        .on_mouse_down(MouseButton::Right, cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                            let current = s.recycle_projection_current(stamp, cx)
                                && s.recycle_projection(cx).is_some_and(|projection|
                                    s.operations.read(cx).recycle.page(session).is_some_and(|p|
                                        projection.source(stamp, index, &p.entries, context_target.as_ref()).is_some()));
                            if current {
                                if let Some(identity) = &context_target {
                                    let selected = s.operations.read(cx).recycle.page(session).is_some_and(|p| p.is_selected(identity));
                                    if !selected { s.recycle_select(session, ticket, identity.clone(), false, cx); }
                                }
                                w.focus(&s.focus);
                                s.recycle_table_context(session, ticket, context_target.is_some(), context_original.clone(), e.position, w, cx);
                            }
                            cx.stop_propagation();
                        }));
                    let item = semantic::element(row, node, 56501, fm_platform_windows::accessibility::Role::ListBoxOption,
                        accessible, identity.map(|identity| semantic::Route::RecycleRow {session, ticket, identity, revision: stamp.revision, presentation: stamp.presentation}), None, &list_frame)
                        .selected(selected).disabled(running || entry.identity.is_none()).into_any_element();
                    views::presentation::details_band(div().child(item), index, column_view.alternating_rows, &t).into_any_element()
                }).collect()
            })).track_scroll(self.tabs[self.active].scroll.clone()).w(px(extent)).h_full();
        let list = semantic::element(list, 56501, 1, fm_platform_windows::accessibility::Role::ListBox,
            fm_settings::localization::tr("回收站项目"), Some(semantic::Route::RecycleList {session}), None, frame);
        let emptying_now = empty_feedback.as_ref().is_some_and(empty_motion::EmptyFeedback::is_emptying);
        let motion_ok = empty_motion::motion_enabled(&theme);
        let list_view = if emptying_now {
            if let Some(empty_motion::EmptyFeedback::Emptying { operation, .. }) = &empty_feedback {
                if motion_ok {
                    div().size_full().child(list).with_animation(
                        ("recycle-list-dim", *operation),
                        Animation::new(std::time::Duration::from_millis(160))
                            .with_easing(ui_style::motion::ease_out),
                        |el, delta| el.opacity(1.0 - 0.72 * delta),
                    ).into_any_element()
                } else {
                    div().size_full().opacity(0.32).child(list).into_any_element()
                }
            } else {
                list.into_any_element()
            }
        } else {
            list.into_any_element()
        };
        // One horizontal viewport contains both header and virtual list. Vertical
        // scrolling stays on the existing tab handle used by keyboard selection.
        let pointer_owner = cx.weak_entity();
        let viewport_owner = cx.weak_entity();
        let marquee = self.render_recycle_marquee(cx);
        let selection_surface = div().id("recycle-selection-surface").relative().flex_1().min_h_0().w(px(extent))
            .capture_any_mouse_down(cx.listener(|s, e: &MouseDownEvent, _, cx| {
                if e.button == MouseButton::Left { s.recycle_pointer_down(cx); }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, e: &MouseDownEvent, w, cx| {
                if s.recycle_marquee_begin(e, w, cx) { cx.stop_propagation(); }
            }))
            .capture_any_mouse_up(cx.listener(|s, e: &MouseUpEvent, w, cx| s.recycle_pointer_up(e, w, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|s, e: &MouseUpEvent, w, cx| {
                if s.recycle_marquee_finish(e, w, cx) { cx.stop_propagation(); }
            }))
            .child(canvas(move |bounds, w, cx| {
                let clipped = bounds.intersect(&w.content_mask().bounds);
                let _ = viewport_owner.update(cx, |s, _| {
                    s.recycle_input.viewport.set(Some(clipped));
                    s.recycle_input.origin.set(Some(bounds.origin));
                });
            }, move |_, _, w, _| {
                let owner = pointer_owner.clone();
                w.on_mouse_event(move |event: &MouseMoveEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture && owner.update(cx, |s, cx| s.recycle_marquee_update(event, w, cx)).unwrap_or(false) { cx.stop_propagation(); }
                });
            }).absolute().size_full()).child(list_view).child(marquee);
        let mut table = div().id("recycle-table-scroll").flex_1().min_w_0().min_h_0()
            .track_scroll(&self.tabs[self.active].horizontal)
            .overflow_x_scroll()
            .child(div().w(px(extent)).min_w_full().h_full().flex().flex_col()
                .child(header).child(selection_surface));
        table.style().restrict_scroll_to_axis = Some(true);
        let table = table.on_mouse_down(MouseButton::Right, cx.listener(move |s, e: &MouseDownEvent, w, cx| {
            if let Some(stamp) = projection.as_ref().map(|p| p.stamp).filter(|stamp| s.recycle_projection_current(*stamp, cx)) {
                s.recycle_table_context(session, stamp.ticket, true, None, e.position, w, cx);
            }
            cx.stop_propagation();
        }));
        let geometry = views::Geometry {kind: views::LayoutKind::Details, band_height: t.row_height,
            highlight_height: (t.row_height - 2.).max(1.), item_width: extent, viewport_width: viewport, ..Default::default()};
        let bar = self.list_scrollbar_for(count, geometry,
            ticket.map(|ticket| crate::ListScrollSource::Recycle {session, ticket}), &t, frame, None, cx);
        let header_height = views::presentation::header_height(&t);
        let bar = div().w(px(12.)).h_full().flex_shrink_0().flex().flex_col()
            .child(div().h(px(header_height)).flex_shrink_0())
            .child(div().flex_1().min_h_0().child(bar));
        let empty_completed = matches!(&empty_feedback, Some(empty_motion::EmptyFeedback::Completed { .. }));
        let empty_hint = (!emptying_now && !empty_completed && count == 0 && error.is_none()).then(|| {
            if status.is_empty() {
                fm_settings::localization::tr("没有匹配项").to_owned()
            } else {
                status.clone()
            }
        });
        let horizontal = self.render_horizontal_scrollbar(geometry, extent, frame, cx);
        let table = views::presentation::details_surface(
            div().relative().flex_1().min_w_0().min_h_0().flex().flex_col()
                .child(div().flex_1().min_w_0().min_h_0().flex().child(table).child(bar))
                .child(horizontal), &theme)
            .when_some(empty_feedback.as_ref().filter(|f| f.is_emptying()), |table, feedback| {
                table.child(self.render_recycle_emptying_overlay(feedback, header_height, &theme, frame))
            })
            .when_some(
                empty_feedback.as_ref().filter(|f| f.is_completed() && count == 0 && error.is_none()),
                |table, feedback| {
                    table.child(self.render_recycle_completed_overlay(feedback, header_height, &theme, frame))
                },
            )
            .when_some(empty_hint.as_ref(), |table, label| {
                let steady_empty = matches!(load_state, LoadState::Empty);
                let text = div().absolute().inset_0().top(px(header_height))
                    .flex().flex_col().items_center().justify_center().gap(px(10.)).px(px(m.gap))
                    .when(steady_empty, |d| {
                        d.child(
                            div().size(px(44.)).rounded_full().flex().items_center().justify_center()
                                .bg(rgba((theme.muted << 8) | 0x16))
                                .border_1().border_color(rgba((theme.border << 8) | 0x60))
                                .child(ui_style::glyph(ui_catalog::Glyph::Recycle, 19., theme.muted)),
                        )
                    })
                    .child(div().text_color(rgb(theme.muted)).child(label.clone()));
                table.child(semantic::element(text, 56504, 1,
                    fm_platform_windows::accessibility::Role::Label, label.clone(), None, None, frame))
            });
        let summary = fm_settings::localization::format(
            if selected == 0 { "{count} 项" } else { "{count} 项 · 已选 {selected} 项" },
            &[("count", count_label), ("selected", selected.to_string())],
        );
        let footer_text = if status.is_empty() || empty_hint.is_some() || empty_completed { summary } else { format!("{status} · {summary}") };
        let status_actions = div().flex().items_center().gap(px(m.gap))
            .when(self.chrome_action_enabled("recycle-cancel", cx), |actions| {
                actions.child(self.command_button("recycle-cancel", "", |s, cx| {
                    s.recycle_toolbar_command("recycle-cancel", cx);
                }, true, cx))
            })
            .child(self.render_main_recent(frame, cx));
        let footer = crate::chrome_ui::status(footer_text, status_actions.into_any_element(), &theme);
        // Fixed-position notice stack anchored inside recycle-body so notices never reflow
        // or push the Details table header and item list.
        let fixed_notices = self.render_recycle_fixed_notices(
            session,
            refresh_required,
            error.as_ref(),
            empty_feedback.as_ref(),
            &theme,
            frame,
            cx,
        );
        let body = div().id("recycle-body").relative().flex_1().min_w_0().min_h_0().flex().flex_col()
            .child(table)
            .when_some(fixed_notices, |body, notices| body.child(notices));
        let body = self.recycle_file_drop_target(body, CommandOrigin::List, 2, cx);
        let sidebar = self.render_main_sidebar(density, chrome_width, frame, cx);
        let sidebar = if shared_chrome { sidebar } else {
            workspace_host::resizable_sidebar(self, sidebar, chrome_sidebar_width, frame, cx)
        };
        let navigation = self.render_global_page_navigation(chrome_width, frame, w, cx);
        let bookmarks = self.render_bookmark_bar(chrome_width, chrome_sidebar_width, w, cx);
        let collection = self.render_collection_panel(w, frame, cx);
        let preview = self.render_remote_drawer_or_inspector(None, w, cx);
        let shell = workspace_host::page_shell(self, crate::chrome_ui::ShellSlots {
            tabs: div().h(px(0.)).into_any_element(), navigation, sidebar,
            bookmarks, toolbar, collection: Some(collection),
            content: body.into_any_element(), preview, status: footer.into_any_element(),
        }, &theme, w, cx);
        let root = crate::main_chrome::workspace_actions(div(), cx).size_full().min_w_0().flex().flex_col()
            .text_color(rgb(theme.text))
            .font(ui_style::font(&theme)).text_size(px(theme.font_size)).track_focus(&self.focus).key_context("Browser")
            .on_action(cx.listener(|s, _: &CloseTab, _, cx| s.close_active_tab(cx)))
            .on_action(cx.listener(|s, _: &NewTab, _, cx| s.new_navigation_tab(cx)))
            .on_action(cx.listener(|s, _: &OpenSettings, _, cx| s.open_settings(cx)))
            .on_action(cx.listener(|s, _: &Refresh, _, cx| s.refresh_active(cx)))
            .on_action(cx.listener(|s, _: &NewSearch, w, cx| s.focus_page_global_search(w, cx)))
            .on_action(cx.listener(|s, _: &FocusAddress, w, cx| s.focus_address(w, cx)))
            .on_action(cx.listener(|s, _: &CancelTask, w, cx| {
                if !s.dismiss_transfer_popups(cx) && !cx.stop_active_drag(w) && !s.cancel_collection_drop(cx)
                    && !s.cancel_address_edit(w, cx) && !s.dismiss_context_popup(cx) {
                    s.cancel_recycle(cx);
                }
                cx.stop_propagation();
            }))
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                if e.pressed_button == Some(MouseButton::Left) {s.drag_scroll(e.position.y, cx);} else {s.scroll_drag = None;}
            }))
            .capture_any_mouse_up(cx.listener(|s, e: &MouseUpEvent, _, _| {if e.button == MouseButton::Left {s.scroll_drag = None;}}))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|s, _, _, _| s.scroll_drag = None))
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if s.operation_decision_open(cx) { return; }
                if s.page_global_search_focused(w, cx) || s.path_input.read(cx).focus.is_focused(w) { return; }
                if e.keystroke.modifiers.control && e.keystroke.key == "enter" {
                    let session = s.tabs[s.active].session.id;
                    let ticket = s.operations.read(cx).recycle.page(session).and_then(|p| p.ticket);
                    if let Some(ticket) = ticket { s.restore_recycle_if_current(session, ticket, cx); }
                    cx.stop_propagation();
                } else if s.recycle_key(&e.keystroke.key, e.keystroke.modifiers, cx) { cx.stop_propagation(); }
            })).child(shell).children(self.render_listing_filter(frame, cx));
        let root = self.with_operation_decision(root, w, frame, cx);
        semantic::element(root, 1, 1, fm_platform_windows::accessibility::Role::Window,
            "FilesMate", None, None, frame).root(workspace_host::pane_native_bridge(self)).into_any_element()
    }

    fn render_recycle_emptying_overlay(
        &self,
        feedback: &empty_motion::EmptyFeedback,
        header_height: f32,
        theme: &ThemeSnapshot,
        frame: &semantic::Frame,
    ) -> AnyElement {
        let empty_motion::EmptyFeedback::Emptying {
            operation,
            started_at,
            initial_items,
            initial_bytes,
            partial,
            progress,
            ..
        } = feedback
        else {
            return div().into_any_element();
        };
        let op = *operation;
        let animate = empty_motion::motion_enabled(theme);
        let accent = theme.accent;
        let elapsed = started_at.elapsed();
        let (subtitle, elapsed_hint) = empty_motion::emptying_texts(
            *initial_items,
            *initial_bytes,
            *partial,
            *progress,
            elapsed,
            columns::format_size,
        );
        let ratio = empty_motion::progress_ratio(*initial_items, *initial_bytes, *progress);
        let title_str = fm_settings::localization::tr("正在清空回收站…");
        let accessible = match &elapsed_hint {
            Some(hint) => format!("{title_str} · {subtitle} · {hint}"),
            None => format!("{title_str} · {subtitle}"),
        };

        let icon_core = div()
            .size(px(36.))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba((accent << 8) | 0x1a))
            .border_1()
            .border_color(rgba((accent << 8) | 0x38))
            .child(ui_style::glyph(ui_catalog::Glyph::Recycle, 16., accent));

        let badge = if animate {
            let halo = div()
                .size(px(44.))
                .flex_none()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .border_1()
                .child(icon_core);
            halo.with_animation(
                ("recycle-empty-halo", op),
                Animation::new(std::time::Duration::from_millis(1400)).repeat(),
                move |el, delta| {
                    let alpha = empty_motion::halo_alpha(delta);
                    el.bg(rgba((accent << 8) | (alpha / 2)))
                        .border_color(rgba((accent << 8) | alpha))
                },
            )
            .into_any_element()
        } else {
            div()
                .size(px(44.))
                .flex_none()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba((accent << 8) | 0x0e))
                .border_1()
                .border_color(rgba((accent << 8) | 0x24))
                .child(icon_core)
                .into_any_element()
        };

        let track_bg = rgba((theme.border << 8) | 0x7a);
        let bar = if let Some(fill_ratio) = ratio {
            let fill = div()
                .relative()
                .h_full()
                .w(relative(fill_ratio))
                .rounded_full()
                .overflow_hidden()
                .bg(rgb(accent));
            let fill = if animate {
                let on_accent = theme.on_accent;
                fill.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .w(relative(0.32))
                        .rounded_full()
                        .bg(rgba((on_accent << 8) | 0x42))
                        .with_animation(
                            ("recycle-empty-sheen", op),
                            Animation::new(std::time::Duration::from_millis(1150)).repeat(),
                            |el, delta| {
                                let left = -0.35 + 1.4 * delta;
                                el.left(relative(left))
                            },
                        ),
                )
                .into_any_element()
            } else {
                fill.into_any_element()
            };
            div()
                .id("recycle-empty-progress-track")
                .w_full()
                .h(px(6.))
                .rounded_full()
                .overflow_hidden()
                .bg(track_bg)
                .child(fill)
        } else {
            let capsule = if animate {
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .rounded_full()
                    .bg(rgb(accent))
                    .with_animation(
                        ("recycle-empty-indeterminate", op),
                        Animation::new(std::time::Duration::from_millis(1350)).repeat(),
                        |el, delta| {
                            let (left, width) = empty_motion::indeterminate_capsule(delta);
                            el.left(relative(left)).w(relative(width))
                        },
                    )
                    .into_any_element()
            } else {
                div()
                    .h_full()
                    .w(relative(0.38))
                    .rounded_full()
                    .opacity(0.68)
                    .bg(rgb(accent))
                    .into_any_element()
            };
            div()
                .id("recycle-empty-progress-track")
                .relative()
                .w_full()
                .h(px(6.))
                .rounded_full()
                .overflow_hidden()
                .bg(track_bg)
                .child(capsule)
        };

        let percent_tag = ratio.map(|r| format!("{}%", (r * 100.0).round() as u32));
        let card = crate::notification_card::surface(theme, "recycle-empty-progress-card", 360.)
            .p(px(16.))
            .gap(px(12.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(badge)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(theme.text))
                                            .child(title_str),
                                    )
                                    .when_some(percent_tag, |row, pct| {
                                        row.child(
                                            div()
                                                .font_family("Consolas")
                                                .text_size(px(theme.details_font_size))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(accent))
                                                .child(pct),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(theme.details_font_size))
                                    .text_color(rgb(theme.muted))
                                    .whitespace_normal()
                                    .child(subtitle),
                            )
                            .when_some(elapsed_hint, |col, hint| {
                                col.child(
                                    div()
                                        .font_family("Consolas")
                                        .text_size(px((theme.details_font_size - 0.5).max(11.)))
                                        .text_color(rgb(theme.muted))
                                        .child(hint),
                                )
                            }),
                    ),
            )
            .child(bar);

        let card_el = if animate {
            ui_style::appear(("recycle-empty-progress-appear", op), card, theme)
        } else {
            card.into_any_element()
        };

        let container = div()
            .id("recycle-empty-progress-overlay")
            .absolute()
            .inset_0()
            .top(px(header_height))
            .flex()
            .items_center()
            .justify_center()
            .px(px(16.))
            .child(card_el);

        semantic::element(
            container,
            56505,
            1,
            fm_platform_windows::accessibility::Role::Label,
            accessible,
            None,
            None,
            frame,
        )
        .into_any_element()
    }

    fn render_recycle_completed_overlay(
        &self,
        feedback: &empty_motion::EmptyFeedback,
        header_height: f32,
        theme: &ThemeSnapshot,
        frame: &semantic::Frame,
    ) -> AnyElement {
        let empty_motion::EmptyFeedback::Completed {
            operation,
            removed_items,
            removed_bytes,
            partial,
            ..
        } = feedback
        else {
            return div().into_any_element();
        };
        let op = *operation;
        let animate = empty_motion::motion_enabled(theme);
        let accent = theme.accent;
        let title_str = fm_settings::localization::tr("回收站已清空");
        let subtitle_str = empty_motion::completed_subtitle(
            *removed_items,
            *removed_bytes,
            *partial,
            columns::format_size,
        );
        let accessible = format!("{title_str} · {subtitle_str}");

        let content = div()
            .id("recycle-empty-completed-card")
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .px(px(18.))
            .py(px(14.))
            .child(
                div()
                    .size(px(44.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgba((accent << 8) | 0x18))
                    .border_1()
                    .border_color(rgba((accent << 8) | 0x36))
                    .child(ui_style::glyph(ui_catalog::Glyph::Check, 19., accent)),
            )
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme.text))
                    .child(title_str),
            )
            .child(
                div()
                    .text_size(px(theme.details_font_size))
                    .text_color(rgb(theme.muted))
                    .child(subtitle_str),
            )
            .child(
                div()
                    .mt(px(2.))
                    .w(px(132.))
                    .h(px(3.))
                    .rounded_full()
                    .bg(rgb(accent)),
            );

        let animated = if animate {
            content
                .with_animation(
                    ("recycle-empty-complete-enter", op),
                    Animation::new(std::time::Duration::from_millis(200))
                        .with_easing(ui_style::motion::ease_out),
                    |el, delta| el.opacity(0.35 + 0.65 * delta).mt(px((1.0 - delta) * 6.0)),
                )
                .into_any_element()
        } else {
            content.into_any_element()
        };

        let container = div()
            .id("recycle-empty-completed-overlay")
            .absolute()
            .inset_0()
            .top(px(header_height))
            .flex()
            .items_center()
            .justify_center()
            .child(animated);

        semantic::element(
            container,
            56504,
            1,
            fm_platform_windows::accessibility::Role::Label,
            accessible,
            None,
            None,
            frame,
        )
        .into_any_element()
    }

    fn render_recycle_fixed_notices(
        &self,
        session: u64,
        refresh_required: bool,
        page_error: Option<&Failure>,
        empty_feedback: Option<&empty_motion::EmptyFeedback>,
        theme: &ThemeSnapshot,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let empty_failure = empty_feedback.and_then(empty_motion::EmptyFeedback::failure);
        let cancel_notice = empty_feedback
            .is_some_and(empty_motion::EmptyFeedback::is_confirmation_cancelled);
        // Avoid duplicating the exact same failure when page.error equals empty_failure.
        let list_error = page_error.filter(|err| empty_failure != Some(*err));
        if empty_failure.is_none() && !cancel_notice && list_error.is_none() && !refresh_required {
            return None;
        }
        let can_refresh = self.chrome_action_enabled("recycle-refresh", cx);
        let radii = ui_style::CornerRadii::new(theme);
        let mut stack = div()
            .id("recycle-notices")
            .absolute()
            .right(px(14.))
            .bottom(px(16.))
            .w(px(372.))
            .max_w(px(372.))
            .flex()
            .flex_col()
            .gap(px(8.));

        if let Some(failure) = empty_failure {
            let title = empty_motion::failure_title(failure);
            let detail = failure_text(failure);
            let hint = fm_settings::localization::tr(
                "删除可能已部分生效，列表已同步或可手动刷新核对。",
            );
            let accent = theme.danger;
            let dismiss = div()
                .id("recycle-empty-error-dismiss")
                .size(px(24.))
                .flex_none()
                .rounded(px(radii.control))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|d| d.bg(ui_style::surface(theme, theme.hover)))
                .child(ui_style::glyph(ui_catalog::Glyph::Close, 11., theme.muted))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.operations.update(cx, |hub, cx| {
                        hub.recycle.dismiss_empty_feedback(session);
                        cx.notify();
                    });
                    cx.stop_propagation();
                }));
            let refresh_btn = div()
                .id("recycle-empty-error-refresh")
                .px(px(10.))
                .py(px(4.))
                .rounded(px(radii.control))
                .border_1()
                .border_color(rgb(theme.border))
                .bg(ui_style::surface(theme, theme.panel))
                .text_size(px(theme.details_font_size))
                .text_color(rgb(if can_refresh { theme.text } else { theme.disabled }))
                .when(can_refresh, |d| {
                    d.cursor_pointer()
                        .hover(|d| d.bg(ui_style::surface(theme, theme.hover)))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.recycle_command(session, false, cx);
                            cx.stop_propagation();
                        }))
                })
                .child(fm_settings::localization::tr("刷新"));
            let card = crate::notification_card::surface(theme, "recycle-empty-error-card", 372.)
                .p(px(12.))
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .size(px(30.))
                                .flex_none()
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(rgba((accent << 8) | 0x1a))
                                .border_1()
                                .border_color(rgba((accent << 8) | 0x30))
                                .child(ui_style::glyph(ui_catalog::Glyph::Info, 14., accent)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(theme.text))
                                .child(title),
                        )
                        .child(dismiss),
                )
                .child(
                    div()
                        .pl(px(40.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(theme.details_font_size))
                                .text_color(rgb(theme.danger))
                                .whitespace_normal()
                                .child(detail.clone()),
                        )
                        .child(
                            div()
                                .text_size(px((theme.details_font_size - 0.5).max(11.)))
                                .text_color(rgb(theme.muted))
                                .whitespace_normal()
                                .child(hint),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .pt(px(6.))
                        .border_t_1()
                        .border_color(rgba((theme.border << 8) | 0x52))
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(8.))
                        .child(refresh_btn),
                );
            let card = semantic::element(
                card,
                56506,
                1,
                fm_platform_windows::accessibility::Role::Label,
                format!("{title} · {detail}"),
                None,
                None,
                frame,
            );
            stack = stack.child(card);
        }

        if cancel_notice {
            let msg = fm_settings::localization::tr("已取消清空回收站，未执行删除。");
            let dismiss = div()
                .id("recycle-empty-cancel-dismiss")
                .size(px(22.))
                .flex_none()
                .rounded(px(radii.control))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|d| d.bg(ui_style::surface(theme, theme.hover)))
                .child(ui_style::glyph(ui_catalog::Glyph::Close, 10., theme.muted))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.operations.update(cx, |hub, cx| {
                        hub.recycle.dismiss_empty_feedback(session);
                        cx.notify();
                    });
                    cx.stop_propagation();
                }));
            let card = crate::notification_card::surface(theme, "recycle-empty-cancel-card", 372.)
                .px(px(12.))
                .py(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .size(px(26.))
                                .flex_none()
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(rgba((theme.muted << 8) | 0x18))
                                .child(ui_style::glyph(ui_catalog::Glyph::Info, 13., theme.muted)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(theme.details_font_size))
                                .text_color(rgb(theme.text))
                                .whitespace_normal()
                                .child(msg),
                        )
                        .child(dismiss),
                );
            let card = semantic::element(
                card,
                56507,
                1,
                fm_platform_windows::accessibility::Role::Label,
                msg,
                None,
                None,
                frame,
            );
            stack = stack.child(card);
        }

        if let Some(err) = list_error {
            let detail = failure_text(err);
            let card = crate::notification_card::surface(theme, "recycle-list-error-card", 372.)
                .px(px(12.))
                .py(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .size(px(26.))
                                .flex_none()
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(rgba((theme.danger << 8) | 0x1a))
                                .child(ui_style::glyph(ui_catalog::Glyph::Info, 13., theme.danger)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(theme.details_font_size))
                                .text_color(rgb(theme.danger))
                                .whitespace_normal()
                                .child(detail.clone()),
                        ),
                );
            stack = stack.child(card);
        }

        if refresh_required {
            let msg = fm_settings::localization::tr("数据可能已变化，请刷新后再恢复。");
            let refresh_btn = div()
                .id("recycle-refresh-notice-action")
                .px(px(8.))
                .py(px(3.))
                .rounded(px(radii.control))
                .border_1()
                .border_color(rgb(theme.border))
                .bg(ui_style::surface(theme, theme.panel))
                .text_size(px(theme.details_font_size))
                .text_color(rgb(if can_refresh { theme.accent } else { theme.disabled }))
                .when(can_refresh, |d| {
                    d.cursor_pointer()
                        .hover(|d| d.bg(ui_style::surface(theme, theme.hover)))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.recycle_command(session, false, cx);
                            cx.stop_propagation();
                        }))
                })
                .child(fm_settings::localization::tr("刷新"));
            let card = crate::notification_card::surface(theme, "recycle-refresh-notice-card", 372.)
                .px(px(12.))
                .py(px(9.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .size(px(26.))
                                .flex_none()
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(rgba((theme.accent << 8) | 0x16))
                                .child(ui_style::glyph(ui_catalog::Glyph::Refresh, 13., theme.accent)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(theme.details_font_size))
                                .text_color(rgb(theme.muted))
                                .whitespace_normal()
                                .child(msg),
                        )
                        .child(refresh_btn),
                );
            stack = stack.child(card);
        }

        Some(stack.into_any_element())
    }
}
