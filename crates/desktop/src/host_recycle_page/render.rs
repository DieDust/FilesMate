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
        let (total, ticket, selected, status, error, refresh_required) = {
            let hub = self.operations.read(cx);
            let page = hub.recycle.page(session);
            let status = page.map(|p| {
                if p.running {
                    if let Some(progress) = &p.progress { return super::progress_text(&progress.phase); }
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
                hub.recycle.refresh_required(session))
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
            }).absolute().size_full()).child(list).child(marquee);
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
        let empty_hint = (count == 0 && error.is_none()).then(|| {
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
            .when_some(empty_hint.as_ref(), |table, label| {
                let text = div().absolute().inset_0().top(px(header_height))
                    .flex().items_center().justify_center().px(px(m.gap))
                    .text_color(rgb(theme.muted)).child(label.clone());
                table.child(semantic::element(text, 56504, 1,
                    fm_platform_windows::accessibility::Role::Label, label.clone(), None, None, frame))
            });
        let summary = fm_settings::localization::format(
            if selected == 0 { "{count} 项" } else { "{count} 项 · 已选 {selected} 项" },
            &[("count", count_label), ("selected", selected.to_string())],
        );
        let footer_text = if status.is_empty() || empty_hint.is_some() { summary } else { format!("{status} · {summary}") };
        let status_actions = div().flex().items_center().gap(px(m.gap))
            .when(self.chrome_action_enabled("recycle-cancel", cx), |actions| {
                actions.child(self.command_button("recycle-cancel", "", |s, cx| {
                    s.recycle_toolbar_command("recycle-cancel", cx);
                }, true, cx))
            })
            .child(self.render_main_recent(frame, cx));
        let footer = crate::chrome_ui::status(footer_text, status_actions.into_any_element(), &theme);
        let notices = div().id("recycle-notices").min_h_0().max_h(px(row_height(&theme) * 3.))
            .overflow_y_scroll()
            .when(refresh_required, |d| d.child(div().px(px(m.gap)).text_color(rgb(theme.muted))
                .child(fm_settings::localization::tr("数据可能已变化，请刷新后再恢复。"))))
            .when_some(error, |d, e| d.child(div().px(px(m.gap)).text_color(rgb(theme.danger)).child(failure_text(&e))));
        let body = div().id("recycle-body").flex_1().min_w_0().min_h_0().flex().flex_col()
            .child(notices)
            .child(table)
            ;
        let body = self.recycle_file_drop_target(body, CommandOrigin::List, 2, cx);
        let sidebar = self.render_main_sidebar(density, chrome_width, frame, cx);
        let sidebar = if shared_chrome { sidebar } else {
            workspace_host::resizable_sidebar(self, sidebar, chrome_sidebar_width, frame, cx)
        };
        let navigation = self.render_global_page_navigation(chrome_width, frame, w, cx);
        let bookmarks = self.render_bookmark_bar(chrome_width, chrome_sidebar_width, w, cx);
        let collection = self.render_collection_panel(w, frame, cx);
        let shell = workspace_host::page_shell(self, crate::chrome_ui::ShellSlots {
            tabs: div().h(px(0.)).into_any_element(), navigation, sidebar,
            bookmarks, toolbar, collection: Some(collection),
            content: body.into_any_element(), preview: None, status: footer.into_any_element(),
        }, &theme, w, cx);
        let root = crate::main_chrome::workspace_actions(div(), cx).size_full().min_w_0().flex().flex_col()
            .bg(ui_style::surface(&theme, theme.canvas)).text_color(rgb(theme.text))
            .font(ui_style::font(&theme)).text_size(px(theme.font_size)).track_focus(&self.focus).key_context("Browser")
            .on_action(cx.listener(|s, _: &CloseTab, _, cx| s.close_active_tab(cx)))
            .on_action(cx.listener(|s, _: &NewTab, _, cx| s.new_navigation_tab(cx)))
            .on_action(cx.listener(|s, _: &OpenSettings, _, cx| s.open_settings(cx)))
            .on_action(cx.listener(|s, _: &Refresh, _, cx| s.refresh_active(cx)))
            .on_action(cx.listener(|s, _: &NewSearch, w, cx| s.focus_page_global_search(w, cx)))
            .on_action(cx.listener(|s, _: &FocusAddress, w, cx| s.focus_address(w, cx)))
            .on_action(cx.listener(|s, _: &CancelTask, w, cx| {
                if !cx.stop_active_drag(w) && !s.cancel_collection_drop(cx)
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
}
