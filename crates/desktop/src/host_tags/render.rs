use super::*;
use crate::chrome_ui as chrome;
use std::rc::Rc;

impl Browser {
    pub(super) fn render_inline_tag_definition(&mut self,frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement {
        let t=self.theme.read(cx).clone();let ready=self.tags.ready();
        let border = ui_style::blend(t.border, t.panel, 0.65);
        div().id("inline-tag-definition").w_full().min_w_0().p(px(12.)).rounded(px(ui_style::CornerRadii::new(&t).surface.max(10.)))
            .border_1().border_color(rgb(border)).bg(ui_style::surface(&t,t.panel))
            .shadow(vec![ui_style::elevation::control(&t)])
            .flex().flex_col().gap(px(8.)).key_context("TagPage TagSelectionCard")
            .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
            .on_mouse_down(MouseButton::Right,|_,_,cx|cx.stop_propagation())
            .on_key_down(cx.listener(|s,e:&KeyDownEvent,_,cx|{
                if e.keystroke.key=="escape" {s.close_tag_page(cx);cx.stop_propagation();}
            }))
            .child(div().flex().items_center().gap(px(7.))
                .child(div().size(px(22.)).flex_none().rounded(px(6.)).bg(rgba((t.accent << 8) | 0x16))
                    .flex().items_center().justify_center()
                    .child(ui_style::glyph(crate::ui_catalog::Glyph::Tag, 12., t.accent)))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(fm_settings::localization::tr("新建标签"))))
            .child(self.tag_input(frame,cx))
            .child(self.render_type_choices(Some(self.tags.definition_type), false, cx))
            .child(self.render_tag_colors(frame,cx))
            .when(!self.tags.error.is_empty(),|d|d.child(div().text_color(rgb(t.danger)).child(self.tags.error.clone())))
            .when(!self.tags.notice.is_empty(),|d|d.child(div().text_color(rgb(t.muted)).child(self.tags.notice.clone())))
            .child(div().flex().flex_wrap().gap(px(4.))
                .child(self.settings_primary_button(70202,fm_settings::localization::tr("保存标签"),ready,|s,cx|s.save_tag_definition(cx),cx))
                .child(self.view_available_control(70204,fm_settings::localization::tr("取消"),true,|s,cx|s.close_tag_page(cx),cx)))
            .into_any_element()
    }
    pub(super) fn render_tag_colors(&self, frame: &semantic::Frame, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.read(cx).clone();
        let ready = self.tags.ready();
        let colors = layout::COLORS;
        div().flex().flex_wrap().items_center().gap(px(layout::COLOR_GAP)).children(colors.into_iter().enumerate().map(|(i,(color,label))| {
            let node = 70210+i as u64;
            let focus = self.semantic_focus(node,cx);
            let key_focus = focus.clone();
            let active = self.tags.color == color;
            let hit = div().id(("tag-color",node)).size(px(layout::COLOR_SIZE)).flex().items_center().justify_center()
                .rounded_full().border_1()
                .border_color(if active { rgb(theme.focus) } else { rgba((theme.border << 8) | 0x70) })
                .bg(if active { rgba((color << 8) | 0x20) } else { rgba(0) })
                .child(div().size(px(17.)).rounded_full().bg(rgb(color)).flex().items_center().justify_center()
                    .when(active, |dot| dot.child(ui_style::glyph(crate::ui_catalog::Glyph::Check, 10., 0xffffff))))
                .track_focus(&focus).tab_stop(ready)
                .when(ready, |item| item.cursor_pointer().on_click(cx.listener(move |s,e:&ClickEvent,_,cx| {
                    if !e.is_keyboard() {s.tags.color=color;cx.notify();}
                })).on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx| {
                    if key_focus.is_focused(w) && matches!(e.keystroke.key.as_str(),"enter"|"space") {
                        if !e.is_held {s.tags.color=color;cx.notify();}
                        cx.stop_propagation();
                    }
                })));
            semantic::element(hit,node,1,fm_platform_windows::accessibility::Role::RadioButton,
                fm_settings::localization::tr(label),
                ready.then(||semantic::Route::Button{key:"tag-color",run:Rc::new(move|s,cx| {
                    s.tags.color=color;cx.notify();
                })}),Some(focus),frame).checked(active).disabled(!ready).into_any_element()
        }))
    }
    pub(super) fn tag_input(&self, frame: &semantic::Frame, cx: &App) -> AnyElement {
        let Some(input) = &self.tags.input else { return div().into_any_element(); };
        semantic::element(input.clone(),70201,1,fm_platform_windows::accessibility::Role::TextInput,
            if matches!(self.tags.mode, Mode::Results(_)) { fm_settings::localization::tr("按文件名筛选标签结果") }
            else if self.tags.type_editor.is_some() { fm_settings::localization::tr("类别名称") }
            else { fm_settings::localization::tr("标签名称") },
            Some(semantic::Route::InputEntity(input.clone())),Some(input.read(cx).focus.clone()),frame)
            .value(input.read(cx).buffer.text.clone()).into_any_element()
    }
    fn render_tag_editor(&mut self, frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let m = ui_style::Metrics::new(&t);
        div().w_full().min_h_0().flex().flex_col().gap(px(m.gap))
            .child(self.render_tag_groups(None, frame, cx))
            .when(self.tags.mode == Mode::Selection, |body| body.child(self.render_tag_definition(true, frame, cx)))
            .into_any_element()
    }

    pub(super) fn render_tag_definition(&self, selection: bool, frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        use fm_settings::localization::tr;
        let t = self.theme.read(cx).clone();
        let m = ui_style::Metrics::new(&t);
        let ready = self.tags.ready();
        let can_save = ready && (!selection || self.tags.controller.as_ref().is_some_and(|controller| controller.selection().is_some()));
        let border = ui_style::blend(t.border, t.panel, 0.65);
        div().w_full().min_w_0().flex_none().flex().flex_col().gap(px(m.gap))
            .p(px((m.gap * 1.35).max(12.))).rounded(px(m.card_radius.max(10.))).border_1().border_color(rgb(border))
            .bg(ui_style::surface(&t,t.panel))
            .shadow(vec![ui_style::elevation::control(&t)])
            .child(div().flex().items_center().gap(px(8.))
                .child(div().size(px(24.)).flex_none().rounded(px(6.)).bg(rgba((t.accent << 8) | 0x16))
                    .flex().items_center().justify_center()
                    .child(ui_style::glyph(crate::ui_catalog::Glyph::Tag, 13., t.accent)))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(if self.tags.editing.is_some() { tr("编辑标签") } else { tr("新建标签") })))
            .child(div().flex().flex_wrap().items_center().gap(px(m.gap))
                .child(div().w(px(220.)).max_w_full().child(self.tag_input(frame,cx)))
                .child(self.settings_primary_button(70202, tr(if selection { "创建并添加" } else { "保存标签" }),
                    can_save, |host, cx| host.save_tag_definition(cx), cx))
                .when(!selection, |row| row.child(self.view_available_control(70206, tr("取消"), true,
                    |host, cx| host.close_catalog_form(cx), cx))))
            .child(self.render_type_choices(Some(self.tags.definition_type), false, cx))
            .child(div().flex().items_center().gap(px(m.gap))
                .child(div().text_color(rgb(t.muted)).child(tr("颜色")))
                .child(self.render_tag_colors(frame,cx)))
            .when(self.tags.editing.is_some(), |card| card.child(div().flex().items_center()
                .child(self.view_available_control(70205, tr("删除标签"),
                    ready, |host, cx| host.delete_tag_definition(cx), cx))))
            .into_any_element()
    }

    pub(crate) fn render_tag_file_browser(&mut self, tabs: AnyElement, density: chrome::Density,
        width: f32, content_width: f32, sidebar_width: f32, frame: &semantic::Frame,
        w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        use fm_platform_windows::accessibility::Role;
        use fm_settings::localization::tr;
        let t = self.theme.read(cx).clone();
        let m = chrome::metrics(&t);
        let label = self.tag_page_title();
        let tag_color = match self.tags.mode {
            Mode::Results(Scope::Tag(id)) => self.tags.catalog.as_ref()
                .and_then(|catalog| catalog.tags.iter().find(|tag| tag.id == id)).map(|tag| tag.color),
            Mode::Results(Scope::Type { color, .. }) => color,
            _ => None,
        };
        if std::mem::take(&mut self.tags.focus_pending) {
            if let Some(input)=&self.tags.input { w.focus(&input.read(cx).focus); }
        }
        let prefix = div().flex().items_center().min_w_0().gap(px(m.gap * 0.5))
            .when_some(tag_color, |field, color| field.child(div().size(px(8.)).flex_none().rounded_full().bg(rgb(color))))
            .child(div().min_w_0().max_w(px(128.)).truncate().text_color(rgb(t.muted)).child(label.clone()))
            .child(div().w(px(1.)).h(px(m.input_height * 0.5)).flex_none().bg(rgb(t.border)))
            .into_any_element();
        let query = self.tag_input(frame,cx);
        let submit = self.icon_button("search",tr("查询"),|host,cx|host.search_tag_first(cx),cx);
        let controls = vec![
            self.configurable_toolbar_command("back", "", |host, cx| host.close_tag_page(cx), cx),
            self.configurable_toolbar_command("refresh", "", |host, cx| host.retry_tags(cx), cx),
        ];
        let editor = self.address_field(&t, &m, cx);
        let navigation = self.render_query_navigation(controls, sidebar_width, editor, Some(prefix), query, None, submit, &t);
        let sidebar = self.render_main_sidebar(density, width, frame, cx);
        let sidebar = workspace_host::resizable_sidebar(self, sidebar, sidebar_width, frame, cx);
        let toolbar = if self.tags.error.is_empty() { div().into_any_element() }
            else { div().px(px(t.gap)).text_color(rgb(t.danger)).child(self.tags.error.clone()).into_any_element() };
        let available = self.tags.entries.len();
        let unavailable = self.tags.unavailable.len();
        let status = if unavailable == 0 { format!("{available} {}", tr("项")) }
            else { format!("{available} {} · {unavailable} {}", tr("项"), tr("项已移动")) };
        let status = semantic::element(
            chrome::status_with_content(div().child(status.clone()).into_any_element(), div().into_any_element(), &t),
            69640, 1, Role::Label, status, None, None, frame).into_any_element();
        let presentation = self.view_presentation_theme(cx);
        let prefs = &self.preferences.read(cx).prefs;
        let geometry = views::Geometry::new(views::LayoutKind::Details, content_width, presentation.row_height,
            presentation.font_size, presentation.gap, prefs.view.icon_size.pixels(), prefs.view.list_zoom);
        let layout = self.view_columns(cx);
        let header = self.render_tag_result_header(&layout, frame, cx);
        let table_width = layout.content_width.max(content_width);
        let rows = self.render_tag_detail_rows(geometry, layout, frame, cx);
        let empty = available + unavailable == 0;
        let hint = if !self.tags.error.is_empty() {
            tr("标签暂不可用")
        } else if self.tags.search_pending || self.tags.search_needed || !self.tags.ready() {
            tr("正在读取标签")
        } else { tr("暂无匹配项。可在文件或文件夹的右键菜单中添加标签。") };
        let table = div().id("tag-file-table").flex_1().min_h_0().min_w_0().overflow_x_scroll()
            .when(true, |mut table| { table.style().restrict_scroll_to_axis = Some(true); table })
            .child(div().w(px(table_width)).min_w_full().h_full().flex().flex_col().child(header)
                .child(div().flex_1().min_h_0().relative().child(rows)
                    .when(empty, |pane| pane.child(div().absolute().inset_0().flex().items_center().justify_center()
                        .px(px(t.gap)).text_color(rgb(t.muted)).child(hint)))));
        let content = div().w_full().flex_1().min_h_0().min_w_0().flex().flex_col().overflow_hidden()
            .mx(px(t.gap)).mb(px(t.gap)).rounded(px(m.control_radius)).border_1()
            .border_color(rgba((t.border << 8) | 0x45)).bg(ui_style::surface(&t, t.panel)).child(table)
            .when(self.tags.cursor.is_some(), |root| root.child(div().flex_none().p(px(t.gap))
                .child(self.view_available_control(70221, tr("继续加载"), self.tags.ready(), |host, cx| {
                    if host.tags.ready() { host.tags.append = true; host.tags.search_needed = true; cx.notify(); }
                }, cx)))).into_any_element();
        let bookmarks = self.render_bookmark_bar(width, sidebar_width, w, cx);
        let shell = workspace_host::pane_shell(self, tabs, chrome::ShellSlots {
            tabs: div().into_any_element(), navigation, sidebar, bookmarks, toolbar,
            collection: None, content, preview: None, status,
        }, w, cx);
        let root = div().size_full().flex().flex_col().bg(ui_style::surface(&t, t.canvas))
            .font(ui_style::font(&t)).text_color(rgb(t.text)).text_size(px(t.font_size)).track_focus(&self.focus)
            .key_context("Browser TagPage")
            .on_key_down(cx.listener(|host, event: &KeyDownEvent, w, cx| {
                let input_focused = host.tags.input.as_ref().is_some_and(|i| i.read(cx).focus.is_focused(w));
                if input_focused || host.tag_selection_visible() { return; }
                let key = event.keystroke.key.as_str();
                let mods = event.keystroke.modifiers;
                if mods.control && !mods.alt && !mods.shift && key.eq_ignore_ascii_case("a") && !event.is_held {
                    host.tags.result_selected = host.tags.entries.iter().map(|e| e.file.id).collect();
                    cx.notify();
                    cx.stop_propagation();
                } else if key == "space" && !mods.modified() && !event.is_held {
                    if let Some(entry) = host.tags.entries.iter().find(|e| host.tags.result_selected.contains(&e.file.id)) {
                        let file = entry.file.clone();
                        host.preview_popup_for_file(file, false, cx);
                        cx.stop_propagation();
                    }
                }
            }))
            .on_action(cx.listener(|host, _: &CancelTask, _, cx| {
                if !host.dismiss_context_popup(cx) { host.close_tag_card(cx); }
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|host, _: &NewTab, _, cx| host.new_navigation_tab(cx)))
            .on_action(cx.listener(|host, _: &CloseTab, _, cx| host.close_active_tab(cx)))
            .on_action(cx.listener(|host, _: &OpenSettings, _, cx| host.open_settings(cx)))
            .child(shell).child(self.render_settings_operation_feedback(frame, w, cx))
            .children(self.render_tag_selection_card(frame, w, cx));
        let root = self.with_operation_decision(root, w, frame, cx);
        semantic::element(root,
            1, 1, Role::Window, label, None, None, frame).root(workspace_host::pane_native_bridge(self)).into_any_element()
    }

    fn render_tag_detail_rows(&mut self, geometry: views::Geometry, layout: columns::Layout,
        frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        use fm_platform_windows::accessibility::Role;
        let count = self.tags.entries.len() + self.tags.unavailable.len();
        let list_frame = frame.clone();
        let list = uniform_list("tag-results-list", count, cx.processor(move |host, range: std::ops::Range<usize>, _, cx| {
            let revision = host.tags.catalog.as_ref().map_or(0, |catalog| catalog.revision);
            range.map(|index| {
                let Some(entry) = host.tags.entries.get(index).cloned() else {
                    let unavailable = &host.tags.unavailable[index - host.tags.entries.len()];
                    let theme = host.theme.read(cx);
                    return div().h(px(geometry.band_height)).min_w_0().flex().items_center().gap(px(theme.gap))
                        .px(px(theme.gap)).text_color(rgb(theme.muted))
                        .child(div().min_w_0().truncate().child(unavailable.file.path.display().to_string()))
                        .child(fm_settings::localization::tr("失效 · 文件已移动或替换")).into_any_element();
                };
                let file = entry.file.clone();
                let mouse_file = file.clone();
                let context_file = file.clone();
                let node = *host.tags.result_nodes.entry(file.id).or_insert_with(|| semantic::ROW_NODE_BASE + (1u64 << 42) + next());
                let focus = host.semantic_focus(node, cx);
                let keyboard = focus.clone();
                let keyboard_file = file.clone();
                let name = entry.name.clone();
                let active = host.tags.result_selected.contains(&file.id);
                let drag = match host.tags.mode {
                    Mode::Results(scope) => {
                        let files = host.tag_result_files(&file);
                        let label = if files.len() == 1 { name.clone() } else { fm_settings::localization::format("{} 项", &[("0", (files.len()).to_string())]) };
                        Some(TaggedFileDrag { owner: cx.entity_id().as_u64(), epoch: host.tags.epoch,
                            scope, revision, files, label, theme: host.theme.clone() })
                    }
                    _ => None,
                };
                let highlight = ui_style::surface(host.theme.read(cx), host.theme.read(cx).selected);
                let row = host.reference_detail_row(index, node, entry, geometry, &layout, &list_frame, cx)
                    .id(("tag-result", index)).track_focus(&focus).tab_stop(true)
                    .when(active, |row| row.bg(highlight))
                    .when_some(drag, |row, drag| row.on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone())))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |host, event: &MouseDownEvent, w, cx| {
                        host.tag_file_context(context_file.clone(), revision, event.position, w, cx);
                        cx.stop_propagation();
                    }))
                    .on_click(cx.listener(move |host, event: &ClickEvent, w, cx| {
                        if !event.is_keyboard() {
                            if event.click_count() >= 2 { host.open_tag_result(mouse_file.clone(), revision, cx); }
                            else {
                                if event.modifiers().shift {
                                    let anchor = host.tags.result_anchor.unwrap_or(index).min(host.tags.entries.len().saturating_sub(1));
                                    let (start, end) = if anchor <= index { (anchor, index) } else { (index, anchor) };
                                    if !event.modifiers().control {
                                        host.tags.result_selected.clear();
                                    }
                                    for entry in host.tags.entries.get(start..=end).into_iter().flatten() {
                                        host.tags.result_selected.insert(entry.file.id);
                                    }
                                } else if event.modifiers().control {
                                    if !host.tags.result_selected.remove(&mouse_file.id) {
                                        host.tags.result_selected.insert(mouse_file.id);
                                    }
                                    host.tags.result_anchor = Some(index);
                                } else {
                                    host.tags.result_selected.clear();
                                    host.tags.result_selected.insert(mouse_file.id);
                                    host.tags.result_anchor = Some(index);
                                }
                                w.focus(&host.semantic_focus(node, cx));
                                cx.notify();
                            }
                        }
                        cx.stop_propagation();
                    }))
                    .on_key_down(cx.listener(move |host, event: &KeyDownEvent, w, cx| {
                        if !keyboard.is_focused(w) || event.is_held || event.keystroke.modifiers.modified() { return; }
                        match event.keystroke.key.as_str() {
                            "enter" => {
                                host.open_tag_result(keyboard_file.clone(), revision, cx);
                                cx.stop_propagation();
                            }
                            "space" => {
                                host.preview_popup_for_file(keyboard_file.clone(), false, cx);
                                cx.stop_propagation();
                            }
                            _ => {}
                        }
                    }));
                semantic::element(row, node, 70230, Role::Button, name,
                    Some(semantic::Route::Button { key: "tag-file-open", run: Rc::new(move |host, cx|
                        host.open_tag_result(file.clone(), revision, cx)) }), Some(focus), &list_frame).into_any_element()
            }).collect::<Vec<_>>()
        })).size_full();
        semantic::element(list, 70230, 1, Role::ListBox, fm_settings::localization::tr("标签文件结果"),
            None, None, frame).into_any_element()
    }
    /// Selection editing stays above the originating file list. Management and
    /// tag search remain explicit pages reached from the sidebar.
    pub(crate) fn render_tag_selection_card(&mut self, frame: &semantic::Frame,
        w: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.tags.focus_pending && (self.tags.inline_definition || self.tags.mode == Mode::Selection) {
            if let Some(input)=&self.tags.input { w.focus(&input.read(cx).focus); }
            self.tags.focus_pending=false;
        }
        if !self.tag_selection_visible() { return None; }
        let t=self.theme.read(cx).clone();let m=ui_style::Metrics::new(&t);
        let width = (f32::from(w.viewport_size().width) - 32.).clamp(1., 510.);
        let height = (f32::from(w.viewport_size().height) - 32.).clamp(1., 480.);
        let files = self.tags.result_edit.as_deref()
            .or_else(|| self.tags.capture.as_ref().map(|capture| capture.files.as_slice())).unwrap_or_default();
        let title=if files.len()==1 {
            files[0].path.file_name().unwrap_or(files[0].path.as_os_str()).to_string_lossy().into_owned()
        } else {fm_settings::localization::format("已选 {} 项", &[("0", (files.len()).to_string())])};
        let content=self.render_tag_editor(frame,cx);
        let card_border = ui_style::blend(t.border, t.panel, 0.72);
        let panel=div().id("file-tag-card").w(px(width)).max_w_full().max_h(px(height)).min_w_0().min_h_0()
            .flex().flex_col().gap(px(m.gap)).p(px((m.gap * 1.6).max(14.)))
            .rounded(px(m.card_radius)).border_1().border_color(rgb(card_border))
            .bg(ui_style::floating_material(&t))
            .shadow(ui_style::elevation::shadows(&t, ui_style::elevation::Elevation::Modal)).occlude().key_context("TagPage TagSelectionCard")
            .font(ui_style::font(&t)).text_size(px(t.font_size)).text_color(rgb(t.text))
            .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
            .on_mouse_down(MouseButton::Right,|_,_,cx|cx.stop_propagation())
            .on_action(cx.listener(|s,_:&CancelTask,_,cx|{s.close_tag_card(cx);cx.stop_propagation();}))
            .on_key_down(cx.listener(|s,e:&KeyDownEvent,_,cx|{
                if e.keystroke.key=="escape" {s.close_tag_card(cx);cx.stop_propagation();}
            }))
            .child(div().flex().items_center().gap(px(10.)).flex_shrink_0()
                .pb(px(8.)).border_b_1().border_color(rgba((t.border << 8) | 0x55))
                .child(div().size(px(32.)).flex_none().rounded(px(8.))
                    .bg(rgba((t.accent << 8) | 0x16))
                    .border_1().border_color(rgba((t.accent << 8) | 0x2a))
                    .flex().items_center().justify_center()
                    .child(ui_style::glyph(crate::ui_catalog::Glyph::Tag, 15., t.accent)))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
                    .child(div().text_size(px(ui_style::Typography::SECTION)).font_weight(FontWeight::SEMIBOLD).child(fm_settings::localization::tr("编辑标签")))
                    .child(div().w_full().min_w_0().text_color(rgb(t.muted)).child(
                         crate::ui_elided_label::label(title, t.details_font_size, crate::ui_elided_label::Elide::Middle))))
                .when(!self.tags.error.is_empty(), |row| row.child(self.view_available_control(70203,
                    fm_settings::localization::tr("重试"),true,|s,cx|s.retry_tags(cx),cx)))
                .child(self.view_available_control(70204,fm_settings::localization::tr("关闭"),true,|s,cx|s.close_tag_card(cx),cx)))
            .when(!self.tags.error.is_empty(),|d|d.child(div().text_color(rgb(t.danger)).child(self.tags.error.clone())))
            .when(!self.tags.notice.is_empty(),|d|d.child(div().text_color(rgb(t.muted)).child(self.tags.notice.clone())))
            .child(div().id("tag-selection-content").min_h_0().min_w_0().overflow_y_scroll().child(content));
        Some(div().absolute().inset_0().p(px(16.)).flex().items_center().justify_center().bg(rgba(0x00000045))
            .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
            .on_mouse_down(MouseButton::Right,|_,_,cx|cx.stop_propagation())
            .child(panel).into_any_element())
    }
    pub(crate) fn tag_page_title(&self) -> String {
        match self.tags.mode {
            Mode::Selection=>fm_settings::localization::format("文件标签 · 已选 {} 项", &[("0", format!("{}", self.tags.capture.as_ref().map_or(0,|c|c.files.len())))]),
            Mode::Results(Scope::Tag(id)) => {
                let Some(catalog) = self.tags.catalog.as_ref() else {
                    return fm_settings::localization::tr("标签").into();
                };
                let name = catalog.tags.iter().find(|tag| tag.id == id)
                    .map_or(fm_settings::localization::tr("已删除"), |tag| tag.name.as_str());
                format!("{} · {name}", fm_settings::localization::tr("标签"))
            }
            Mode::Results(Scope::Type { id, color }) => {
                let name = self.tags.catalog.as_ref().map_or_else(
                    || fm_settings::localization::tr(if id.is_none() { "未分类" } else { "标签" }),
                    |catalog| layout::type_name(catalog, id),
                );
                color.map_or_else(|| name.to_owned(), |color| format!("{name} · {}", layout::color_name(color)))
            }
            _=>fm_settings::localization::tr("管理标签").into(),
        }
    }
}
