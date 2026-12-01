use super::*;
use crate::settings_tab::management::Action;
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::tr;
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

#[derive(Clone)]
pub(super) struct Marquee {
    start: Point<Pixels>,
    end: Point<Pixels>,
    base: BTreeSet<i64>,
    hit: BTreeSet<i64>,
}
impl Marquee {
    fn bounds(&self) -> Bounds<Pixels> {
        let min = point(self.start.x.min(self.end.x), self.start.y.min(self.end.y));
        let max = point(self.start.x.max(self.end.x), self.start.y.max(self.end.y));
        Bounds::from_corners(min, max)
    }
    fn moved(&self) -> bool {
        let bounds = self.bounds();
        bounds.size.width >= px(4.) || bounds.size.height >= px(4.)
    }
    fn update(&mut self, end: Point<Pixels>, chips: &BTreeMap<i64, Bounds<Pixels>>) {
        self.end = end;
        let selection = self.bounds();
        self.hit = chips.iter().filter(|(_, bounds)| selection.intersects(bounds))
            .map(|(id, _)| *id).chain(self.base.iter().copied()).collect();
    }
}

const ICONS_PER_PAGE: usize = 30;

impl Browser {
    pub(crate) fn render_tag_settings(&mut self, width: f32, frame: &semantic::Frame, window: &mut Window,
        cx: &mut Context<Self>) -> AnyElement {
        self.ensure_tag_settings(cx);
        if std::mem::take(&mut self.tags.focus_pending)
            && let Some(input) = &self.tags.input {
            window.focus(&input.read(cx).focus);
        }
        let t = self.theme.read(cx).clone();
        let design = self.settings_design(cx);
        let ready = self.tags.ready();
        let creating = Action::primary_when(!self.tags.show_definition
            && self.tags.type_editor.is_none() && self.tags.batch.is_none());
        let new_tag = tr("新建标签");
        let new_type = tr("新建类型");
        let refresh = tr("刷新");
        let controls = self.settings_management_flow(width, [
            (self.settings_management_button_width(new_tag, creating, window, cx),
                self.settings_management_button(71202, new_tag, creating, self.can_start_settings_tag_form(), |host, cx| {
                host.tags.batch = None;
                host.new_tag_definition(cx);
            }, cx)),
            (self.settings_management_button_width(new_type, Action::Secondary, window, cx),
                self.settings_management_button(71201, new_type, Action::Secondary, ready, |host, cx| {
                host.tags.batch = None;
                host.edit_tag_type(None, cx);
            }, cx)),
            (self.settings_management_button_width(refresh, Action::Secondary, window, cx),
                self.settings_management_button(70203, refresh, Action::Secondary,
                    self.tags.controller.as_ref().is_none_or(|c| !c.blocking()), |host, cx| host.retry_tags(cx), cx)),
        ], cx);
        let inner = design.panel(width).content;
        div().id("settings-tag-management").w_full().min_w_0().flex_none().flex().flex_col().gap(px(design.card_gap))
            .child(controls)
            .when(!self.tags.error.is_empty(), |body| body.child(div().text_color(rgb(t.danger)).child(self.tags.error.clone())))
            .when(!self.tags.notice.is_empty(), |body| body.child(div().text_color(rgb(t.muted)).child(self.tags.notice.clone())))
            .when_some(self.tags.batch.as_ref(), |body, batch| body.child(self.render_tag_batch(batch, inner, window, cx)))
            .when_some(self.tags.type_editor.as_ref(), |body, editor| body.child(self.render_type_editor(editor, inner, window, frame, cx)))
            .child(self.render_tag_groups(Some((inner, window)), frame, cx)).into_any_element()
    }

    pub(super) fn render_type_choices(&self, selected: Option<Option<i64>>, batch: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(catalog) = self.tags.catalog.as_ref() else { return div().into_any_element(); };
        let t = self.theme.read(cx);
        let margin = ui_style::Metrics::new(t).gap * 0.5;
        div().min_w_0().flex().flex_wrap().items_center().gap(px(margin))
            .child(div().pr(px(margin)).text_color(rgb(t.muted)).child(tr("类型")))
            .children(std::iter::once(None).chain(catalog.types.iter().map(|item| Some(item.id))).enumerate().map(|(index, id)| {
                self.view_available_choice(if batch { 72100 } else { 72200 } + index as u64,
                    layout::type_name(catalog, id), selected == Some(id), self.tags.ready(),
                    move |host, cx| {
                        if batch {
                            if let Some(state) = host.tags.batch.as_mut() {
                                state.type_change = if state.type_change == Some(id) { None } else { Some(id) };
                                state.confirm_delete = false;
                            }
                        } else { host.tags.definition_type = id; }
                        cx.notify();
                    }, cx)
            })).into_any_element()
    }

    pub(super) fn render_tag_groups(&self, settings: Option<(f32, &Window)>, frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let selection = settings.is_none();
        let Some(catalog) = self.tags.catalog.as_ref() else { return div().child(tr("正在读取标签")).into_any_element(); };
        let t = self.theme.read(cx).clone();
        let m = ui_style::Metrics::new(&t);
        let design = self.settings_design(cx);
        let projection = self.tags.controller.as_ref().and_then(|c| c.selection());
        let hidden = sidebar::hidden_tags(&self.preferences.read(cx).prefs);
        let ready = self.tags.ready();
        let groups = layout::groups(catalog, self.tags.preview_order.as_deref(), !selection);
        let chip_bounds = Rc::new(RefCell::new(BTreeMap::new()));
        let mut tag_index = 0;
        let mut rows = Vec::with_capacity(groups.len());
        for (index, group) in groups.into_iter().enumerate() {
            let id = group.id;
            let icon_size = if selection { 18. } else { 16. };
            let heading = div().w_full().flex().flex_row().items_center()
                .gap(px(if selection { m.gap } else { 6. })).min_w_0()
                .child(div().size(px(icon_size)).flex_none().child(icons::glyph(group.icon, icon_size, t.accent)));
            let (card, heading) = if let Some((inner, window)) = settings {
                let title = heading.child(self.settings_management_title(group.title, cx).flex_1());
                let mut actions = Vec::new();
                if self.tags.batch.is_none() {
                    let label = tr("添加标签");
                    actions.push((self.settings_management_button_width(label, Action::Secondary, window, cx),
                        self.settings_management_button(72400 + index as u64, label,
                            Action::Secondary, ready, move |host, cx| host.new_tag_for_type(id, cx), cx)));
                    if let Some(id) = id {
                        let label = tr("编辑类型");
                        actions.push((self.settings_management_button_width(label, Action::Secondary, window, cx),
                            self.settings_management_button(72500 + index as u64, label,
                                Action::Secondary, ready, move |host, cx| host.edit_tag_type(Some(id), cx), cx)));
                    }
                }
                (self.settings_management_card(cx), self.settings_management_header(inner, title, actions, cx))
            } else {
                let card = div().flex().flex_col().gap(px(m.gap)).flex_none().p(px(m.gap))
                    .rounded(px(m.card_radius)).border_1().border_color(rgb(t.border))
                    .bg(ui_style::surface(&t, t.panel));
                let heading = heading.child(div().min_w_0().truncate()
                    .font_weight(FontWeight::SEMIBOLD).child(group.title.to_owned()));
                (card, heading)
            };
            let mut card = card.child(heading.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()));
            let chips = group.tags.into_iter().map(|tag| {
                    let id = tag.id;
                    let revision = catalog.revision;
                    let count = projection.map_or(0, |projection| projection.assigned_count(id));
                    let total = projection.map_or(0, |projection| projection.files.len());
                    let active = if selection { total != 0 && count == total }
                        else if let Some(drag) = self.tags.marquee.as_ref().filter(|drag| drag.moved()) { drag.hit.contains(&id) }
                        else if let Some(batch) = &self.tags.batch { batch.selected.contains(&id) }
                        else { self.tags.editing == Some(id) && self.tags.show_definition };
                    let label = if selection && count > 0 && count < total {
                        format!("{} · {}", tag.name, tr("部分已标记"))
                    } else { tag.name.clone() };
                    tag_index += 1;
                    let enabled = ready && (!selection || projection.is_some());
                    let hidden = !selection && hidden.contains(&id);
                    let span = settings.map_or(0., |(_, window)| {
                        self.settings_text_width(&label, design.field, FontWeight::NORMAL, window, cx)
                            + 34. + if hidden { 18. } else { 0. }
                    }).min(240.);
                    let face = ui_style::choice_card(&t, ui_style::ChoiceCardState { selected: active, enabled })
                        .min_h(px(if selection { m.control_height - 4. } else { design.control_height - 4. }))
                        .min_w_0().px(px(if selection { m.gap } else { 8. })).flex().items_center().gap(px(6.))
                        .when(!selection, |face| face.w_full().text_size(px(design.field)))
                        .child(sidebar::dot(tag.color))
                        .child(div().min_w_0().truncate().child(label.clone()))
                        .when(hidden, |face| face
                            .child(ui_style::glyph(ui_catalog::Glyph::Hidden, 12., t.muted)));
                    let choice = self.settings_action_with_modifiers(71300 + tag_index, &label, Role::RadioButton,
                        crate::settings_tab::appearance::SettingsActionState::Checked(active),
                        enabled, face, move |host, modifiers, cx| {
                            if selection {
                                host.toggle_file_tag(id, revision, cx);
                            } else if modifiers.control {
                                host.toggle_managed_tag(id, cx);
                            } else {
                                host.tags.batch = None;
                                host.edit_tag_definition(id, cx);
                            }
                        }, cx);
                    let positions = chip_bounds.clone();
                    let chip = div().id(("manage-tag", id as u64)).relative().min_w_0().max_w_full()
                        .when(!selection, |chip| chip
                            .child(canvas(move |bounds, _, _| { positions.borrow_mut().insert(id, bounds); }, |_, _, _, _| {})
                                .absolute().inset_0().size_full())
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Right, cx.listener(move |host, event: &MouseDownEvent, window, cx| {
                                host.tag_sidebar_context(Some(id), event.position, window, cx);
                                cx.stop_propagation();
                            }))).child(choice).into_any_element();
                    (span, chip)
                }).collect::<Vec<_>>();
            if let Some((inner, window)) = settings {
                if !chips.is_empty() {
                    card = card.child(self.settings_management_flow(inner, chips, cx));
                }
                if self.tags.show_definition && self.tags.definition_type == id {
                    card = card.child(self.settings_divider(cx))
                        .child(self.render_group_tag_editor(inner, window, frame, cx));
                }
            } else if !chips.is_empty() {
                card = card.child(div().w_full().min_w_0().flex().flex_wrap().items_center()
                    .gap(px(m.gap * 0.5)).children(chips.into_iter().map(|(_, chip)| chip)));
            }
            rows.push(card);
        }
        let surface = div().id("tag-groups").relative().w_full().min_w_0().flex_none().flex().flex_col()
            .gap(px(if selection { m.gap } else { design.card_gap })).children(rows);
        if selection { return surface.into_any_element(); }
        let moving = chip_bounds.clone();
        let releasing = chip_bounds.clone();
        let outside = chip_bounds;
        let draw = self.tags.marquee.clone().filter(|drag| drag.moved());
        let accent = t.accent;
        surface.on_mouse_down(MouseButton::Left, cx.listener(|host, event: &MouseDownEvent, _, _| {
            if !host.tags.ready() { return; }
            let mut base = BTreeSet::new();
            if event.modifiers.control {
                if let Some(batch) = &host.tags.batch { base.clone_from(&batch.selected); }
                base.extend(host.tags.editing);
            }
            host.tags.marquee = Some(Marquee { start: event.position, end: event.position,
                base, hit: BTreeSet::new() });
        })).on_mouse_move(cx.listener(move |host, event: &MouseMoveEvent, _, cx| {
            if let Some(drag) = host.tags.marquee.as_mut() {
                if event.pressed_button == Some(MouseButton::Left) {
                    drag.update(event.position, &moving.borrow());
                } else { host.tags.marquee = None; }
                cx.notify();
            }
        })).on_mouse_up(MouseButton::Left, cx.listener(move |host, event: &MouseUpEvent, _, cx| {
            host.finish_managed_tag_marquee(event.position, &releasing.borrow(), cx);
        })).on_mouse_up_out(MouseButton::Left, cx.listener(move |host, event: &MouseUpEvent, _, cx| {
            host.finish_managed_tag_marquee(event.position, &outside.borrow(), cx);
        })).when_some(draw, |body, drag| body.child(canvas(|_, _, _| (), move |_, _, w, _| {
            w.paint_quad(gpui::fill(drag.bounds(), rgba((accent << 8) | 0x26)));
        }).absolute().inset_0().size_full())).into_any_element()
    }

    fn toggle_managed_tag(&mut self, id: i64, cx: &mut Context<Self>) {
        let mut selected = self.tags.batch.take().map_or_else(
            || self.tags.editing.into_iter().collect(), |batch| batch.selected);
        if !selected.remove(&id) { selected.insert(id); }
        self.close_catalog_form(cx);
        self.tags.batch = (!selected.is_empty()).then_some(BatchEdit { selected, ..BatchEdit::default() });
        cx.notify();
    }

    fn finish_managed_tag_marquee(&mut self, end: Point<Pixels>, chips: &BTreeMap<i64, Bounds<Pixels>>, cx: &mut Context<Self>) {
        let Some(mut drag) = self.tags.marquee.take() else { return; };
        drag.update(end, chips);
        self.close_catalog_form(cx);
        self.tags.batch = (drag.moved() && !drag.hit.is_empty()).then_some(BatchEdit { selected: drag.hit, ..BatchEdit::default() });
        cx.notify();
    }

    fn render_group_tag_editor(&self, available: f32, window: &Window, frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let d = self.settings_design(cx);
        let save = tr("保存");
        let cancel = tr("取消");
        let fields = self.settings_management_flow(available, [
            (180., self.tag_input(frame, cx)),
            (5. * 24. + 4. * 6., self.render_tag_colors(frame, cx).w_full().min_w_0().into_any_element()),
            (self.settings_management_button_width(save, Action::Primary, window, cx),
                self.settings_management_button(70202, save, Action::Primary, self.tags.ready(),
                    |host, cx| host.save_tag_definition(cx), cx)),
            (self.settings_management_button_width(cancel, Action::Secondary, window, cx),
                self.settings_management_button(70206, cancel, Action::Secondary, true,
                    |host, cx| host.close_catalog_form(cx), cx)),
        ], cx);
        div().id("group-tag-editor").w_full().min_w_0().flex_none().flex().flex_col().gap(px(d.card_gap / 2.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|host, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" { host.close_catalog_form(cx); cx.stop_propagation(); }
            }))
            .child(fields)
            .when_some(self.tags.editing, |editor, id| {
                let visible = self.tag_sidebar_visible(id, cx);
                editor.child(div().flex().child(self.settings_labeled_toggle(
                    70207, tr("在侧栏显示"), visible, self.preferences.read(cx).sidebar_writable(),
                    move |host, cx| host.set_tag_sidebar_visible(id, !visible, cx), cx)))
            }).into_any_element()
    }

    fn render_tag_batch(&self, batch: &BatchEdit, width: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let m = ui_style::Metrics::new(&t);
        let count = batch.selected.len();
        let ready = self.tags.ready();
        let can_apply = ready && count != 0 && (batch.type_change.is_some() || batch.color.is_some());
        let revision = self.tags.catalog.as_ref().map_or(0, |catalog| catalog.revision);
        let count_label = format!("{} {count} {}", tr("已选"), tr("项"));
        let select = tr("全选");
        let clear = tr("清除选择");
        let delete = if batch.confirm_delete { tr("确认删除所选标签") } else { tr("批量删除") };
        let selection = self.settings_management_flow(width, [
            (self.settings_text_width(&count_label, self.settings_design(cx).field, FontWeight::SEMIBOLD, window, cx),
                self.settings_subtitle(&count_label, cx).into_any_element()),
            (self.settings_management_button_width(select, Action::Secondary, window, cx),
                self.settings_management_button(72000, select, Action::Secondary, ready, |host, cx| {
                    if let (Some(batch), Some(catalog)) = (host.tags.batch.as_mut(), host.tags.catalog.as_ref()) {
                        batch.selected = catalog.tags.iter().map(|tag| tag.id).collect();
                        batch.confirm_delete = false;
                        cx.notify();
                    }
                }, cx)),
            (self.settings_management_button_width(clear, Action::Secondary, window, cx),
                self.settings_management_button(72001, clear, Action::Secondary, ready && count != 0, |host, cx| {
                    host.tags.batch = None;
                    cx.notify();
                }, cx)),
            (self.settings_management_button_width(delete, Action::Destructive, window, cx),
                self.settings_management_button(72002, delete,
                    Action::Destructive, ready && count != 0, move |host, cx| {
                        if let Some(batch) = host.tags.batch.as_mut() {
                            if batch.confirm_delete {
                                let ids = batch.selected.iter().copied().collect();
                                host.delete_catalog_tags(ids, revision, cx);
                            } else {
                                batch.confirm_delete = true;
                                cx.notify();
                            }
                        }
                    }, cx)),
        ], cx);
        self.settings_management_card(cx)
            .child(selection)
            .child(div().w(px(width)).max_w_full().min_w_0().flex_none().child(self.render_type_choices(batch.type_change, true, cx)))
            .child(div().w(px(width)).max_w_full().min_w_0().flex_none().flex().flex_wrap().items_center().gap(px(m.gap * 0.5))
                .child(div().pr(px(m.gap * 0.5)).text_color(rgb(t.muted)).child(tr("颜色")))
                .children(layout::COLORS.into_iter().enumerate().map(|(index, (color, title))| {
                    self.view_available_choice(72010+index as u64, tr(title), batch.color == Some(color), ready, move |host, cx| {
                        if let Some(batch) = host.tags.batch.as_mut() {
                            batch.color = if batch.color == Some(color) { None } else { Some(color) };
                            batch.confirm_delete = false;
                            cx.notify();
                        }
                    }, cx)
                }))
                .child(self.settings_management_button(72005, tr("应用到所选"), Action::Primary, can_apply,
                    |host, cx| {
                        let Some(batch) = &host.tags.batch else { return; };
                        let command = commands::Command::MoveTags { ids: batch.selected.iter().copied().collect(),
                            type_change: batch.type_change, color: batch.color };
                        if host.queue_tag_catalog_edit(command, "bulk", cx) {
                            if let Some(batch) = host.tags.batch.as_mut() {
                                batch.color = None; batch.type_change = None; batch.confirm_delete = false;
                            }
                        }
                    }, cx)))
            .into_any_element()
    }

    fn render_type_editor(&self, editor: &TypeEditor, width: f32, window: &Window, frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let m = ui_style::Metrics::new(&t);
        let search = &editor.query.read(cx).buffer.text;
        let matches = icons::entries(search);
        let pages = matches.len().div_ceil(ICONS_PER_PAGE);
        let page = editor.page.min(pages.saturating_sub(1));
        let start = page * ICONS_PER_PAGE;
        let query = semantic::element(editor.query.clone(), 72603, 1, Role::TextInput, tr("搜索图标"),
            Some(semantic::Route::InputEntity(editor.query.clone())), Some(editor.query.read(cx).focus.clone()), frame)
            .value(search.clone()).into_any_element();
        let cells = matches.iter().skip(start).take(ICONS_PER_PAGE).enumerate().map(|(index, &icon)| {
            let node = 72620 + index as u64;
            let selected = editor.icon == icon;
            let focus = self.semantic_focus(node, cx);
            let key = focus.clone();
            let title = icons::label(icon).to_owned();
            let hint = title.clone();
            let theme = t.clone();
            let accent = theme.accent;
            let cell = div().id(("tag-icon", node)).size(px(32.)).flex().items_center().justify_center()
                .rounded(px(m.control_radius)).border_1().cursor_pointer().track_focus(&focus).tab_stop(true)
                .border_color(rgb(if selected { t.accent } else { t.border }))
                .bg(ui_style::surface(&t, if selected { t.selected } else { t.panel }))
                .hover(move |s| s.border_color(rgb(accent)))
                .child(icons::glyph(icon, 18., if selected { t.accent } else { t.text }))
                .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: theme.clone() }).into())
                .on_click(cx.listener(move |host, e: &ClickEvent, _, cx| {
                    if !e.is_keyboard() { host.select_tag_type_icon(icon, cx); }
                }))
                .on_key_down(cx.listener(move |host, e: &KeyDownEvent, w, cx| {
                    if key.is_focused(w) && !e.is_held && matches!(e.keystroke.key.as_str(),"enter"|"space") {
                        host.select_tag_type_icon(icon, cx); cx.stop_propagation();
                    }
                }));
            (32., semantic::element(cell, node, 1, Role::RadioButton, title, Some(semantic::Route::Button {
                key: "tag-type-icon", run: Rc::new(move |host, cx| host.select_tag_type_icon(icon, cx)),
            }), Some(focus), frame).into_any_element())
        }).collect::<Vec<_>>();
        let save = tr("保存类型");
        let cancel = tr("取消");
        let search_field = div().min_w_0().w_full().flex().items_center().pl(px(m.gap))
            .border_1().border_color(rgb(t.border)).rounded(px(m.control_radius))
            .child(div().size(px(16.)).flex_none().child(ui_style::glyph(ui_catalog::Glyph::Search, 16., t.muted)))
            .child(div().flex_1().min_w_0().child(query));
        let fields = self.settings_management_flow(width, [
            (220., div().w_full().min_w_0().flex().items_center().gap(px(6.))
                .child(div().size(px(18.)).flex_none().child(icons::glyph(&editor.icon, 18., t.accent)))
                .child(div().flex_1().min_w_0().child(self.tag_input(frame, cx))).into_any_element()),
            (self.settings_management_button_width(save, Action::Primary, window, cx),
                self.settings_management_button(72604, save, Action::Primary, self.tags.ready(), |host, cx| host.save_tag_type(cx), cx)),
            (self.settings_management_button_width(cancel, Action::Secondary, window, cx),
                self.settings_management_button(72605, cancel, Action::Secondary, true, |host, cx| host.close_catalog_form(cx), cx)),
            (220., search_field.into_any_element()),
        ], cx);
        let mut card = self.settings_management_card(cx)
            .child(self.settings_management_title(if editor.id.is_some() { tr("编辑类型") } else { tr("新建类型") }, cx))
            .child(fields)
            .when(!cells.is_empty(), |card| card.child(self.settings_management_flow(width, cells, cx)))
            .when(matches.is_empty(), |body| body.child(self.settings_note(tr("没有匹配的图标"), cx)));
        if pages > 1 {
            let previous = tr("上一页");
            let next = tr("下一页");
            let position = format!("{} / {pages}", page + 1);
            let paging = self.settings_management_flow(width, [
                (self.settings_management_button_width(previous, Action::Secondary, window, cx),
                    self.settings_management_button(72601, previous, Action::Secondary, page > 0,
                        move |host, cx| host.set_tag_icon_page(page.saturating_sub(1), cx), cx)),
                (self.settings_text_width(&position, self.settings_design(cx).description, FontWeight::NORMAL, window, cx),
                    self.settings_note(&position, cx).into_any_element()),
                (self.settings_management_button_width(next, Action::Secondary, window, cx),
                    self.settings_management_button(72602, next, Action::Secondary, page + 1 < pages,
                        move |host, cx| host.set_tag_icon_page(page + 1, cx), cx)),
            ], cx);
            card = card.child(paging);
        }
        card.into_any_element()
    }

    fn set_tag_icon_page(&mut self, page: usize, cx: &mut Context<Self>) {
        if let Some(editor) = self.tags.type_editor.as_mut() { editor.page = page; cx.notify(); }
    }

    fn select_tag_type_icon(&mut self, icon: &str, cx: &mut Context<Self>) {
        if let Some(editor) = self.tags.type_editor.as_mut() { editor.icon = icon.to_owned(); cx.notify(); }
    }
}
