use super::*;
use crate::chrome_ui as chrome;
use crate::insertion_policy::{Edge, Zone};
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::tr;
use std::rc::Rc;

const TAG_DRAG_SURFACE: u8 = 9;
const HIDDEN_TAGS: &str = "tag_sidebar_hidden";

pub(super) fn hidden_tags(preferences: &fm_settings::Preferences) -> BTreeSet<i64> {
    preferences.extensions.get(HIDDEN_TAGS).and_then(serde_json::Value::as_array)
        .into_iter().flatten().filter_map(serde_json::Value::as_i64).filter(|id| *id > 0).collect()
}

pub(crate) struct TagDrag {
    pub(crate) owner: u64,
    revision: u64,
    scope: Scope,
    label: String,
    icon: String,
    color: Option<u32>,
    theme: ThemeSnapshot,
}

impl TagDrag {
    pub(crate) fn scope_for(&self, source: &Browser) -> Option<Scope> {
        source.tags.catalog.as_ref()
            .filter(|catalog| catalog.revision == self.revision && catalog.contains_scope(self.scope))
            .map(|_| self.scope)
    }
}

struct TagDragView {
    label: String,
    icon: String,
    color: Option<u32>,
    theme: ThemeSnapshot,
}

impl Render for TagDragView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        div().flex().items_center().gap(px(t.gap)).px(px(t.gap)).h(px(chrome::sidebar_tool_height(t)))
            .max_w(px(220.)).rounded(px(ui_style::Metrics::new(t).row_radius))
            .border_1().border_color(rgb(t.accent)).bg(ui_style::surface(t, t.panel)).shadow_md()
            .font(ui_style::font(t)).text_color(rgb(t.text))
            .child(self.color.map_or_else(|| icons::glyph(&self.icon, 17., t.accent).into_any_element(), dot))
            .child(div().min_w_0().truncate().child(self.label.clone()))
    }
}

pub(super) fn dot(color: u32) -> AnyElement {
    div().size(px(8.)).flex_none().rounded_full().bg(rgb(color)).into_any_element()
}

fn node(scope: Scope) -> u64 {
    match scope {
        Scope::Tag(id) => 0x2100_0000_0000_0000 | id as u64,
        Scope::Type { id, color: None } => 0x2200_0000_0000_0000 | id.unwrap_or(0) as u64 * 2,
        Scope::Type { id, color: Some(color) } => 0x2300_0000_0000_0000 | (id.unwrap_or(0) as u64) << 25 | (color as u64) << 1,
    }
}

impl Browser {
    pub(crate) fn tag_sidebar_visible(&self, id: i64, cx: &App) -> bool {
        !hidden_tags(&self.preferences.read(cx).prefs).contains(&id)
    }

    pub(crate) fn set_tag_sidebar_visible(&mut self, id: i64, visible: bool, cx: &mut Context<Self>) {
        let Some(catalog) = self.tags.catalog.as_ref() else { return; };
        if !catalog.contains_scope(Scope::Tag(id)) { return; }
        self.preferences.update(cx, |state, cx| {
            if !state.sidebar_writable() { return; }
            let mut hidden = hidden_tags(&state.prefs);
            hidden.retain(|id| catalog.contains_scope(Scope::Tag(*id)));
            if visible { hidden.remove(&id); } else { hidden.insert(id); }
            state.change(|preferences| {
                if hidden.is_empty() {
                    preferences.extensions.remove(HIDDEN_TAGS);
                } else {
                    preferences.extensions.insert(HIDDEN_TAGS.into(), serde_json::json!(hidden));
                }
            }, cx);
        });
        self.accessibility_epoch += 1;
        cx.notify();
    }

    pub(crate) fn render_tag_sidebar(&mut self, density: chrome::Density,
        frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme.read(cx).clone();
        let collapsed = self.sidebar_collapsed(fm_settings::sidebar::Group::Tags, cx);
        if !cx.has_active_drag() { self.tags.drag_marker = None; }
        let mut rows = Vec::new();
        if !collapsed {
            if let Some(catalog) = self.tags.catalog.as_ref() {
                let hidden = hidden_tags(&self.preferences.read(cx).prefs);
                let groups = layout::groups(catalog, self.tags.preview_order.as_deref(), false);
                for mut group in groups {
                    group.tags.retain(|tag| !hidden.contains(&tag.id));
                    if group.tags.is_empty() { continue; }
                    let type_scope = Scope::Type { id: group.id, color: None };
                    let folded = self.tags.collapsed_types.contains(&group.id);
                    rows.push(self.tag_sidebar_row(type_scope, group.title, group.icon, None, Some(folded), 0.,
                        Rc::new(Vec::new()), density, frame, &theme, cx));
                    if folded { continue; }
                    let siblings: Rc<Vec<u64>> = Rc::new(group.tags.iter().map(|tag| node(Scope::Tag(tag.id))).collect());
                    for tag in group.tags {
                        rows.push(self.tag_sidebar_row(Scope::Tag(tag.id), &tag.name, "tag", Some(tag.color),
                            None, 15., siblings.clone(), density, frame, &theme, cx));
                    }
                }
            }
            if rows.is_empty() && density.sidebar_labels() {
                let label = if self.tags.catalog.is_some() { tr("暂无标签") }
                    else if self.tags.error.is_empty() { tr("正在读取标签") } else { tr("标签暂不可用") };
                rows.push(div().px(px(12.)).text_color(rgb(theme.muted))
                    .text_size(px(chrome::ChromeRoles::SECONDARY)).child(label).into_any_element());
            }
        }
        let focus = self.semantic_focus(70200, cx);
        let key_focus = focus.clone();
        let add = semantic::element(chrome::sidebar_heading_action("tag-group-add", ui_catalog::Glyph::Add,
            tr("新建标签"), &theme)
            .track_focus(&focus).tab_stop(true)
            .on_click(cx.listener(|s, e: &ClickEvent, _, cx| {
                if !e.is_keyboard() { s.prepare_inline_tag_definition(cx); } cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                if key_focus.is_focused(w) && matches!(e.keystroke.key.as_str(), "enter" | "space") {
                    if !e.is_held { s.prepare_inline_tag_definition(cx); } cx.stop_propagation();
                }
            })), 70200, 1, Role::Button, tr("新建标签"),
            Some(semantic::Route::Button { key: "tag-add", run: Rc::new(|s,cx|s.prepare_inline_tag_definition(cx)) }),
            Some(focus), frame).into_any_element();
        let header = self.sidebar_group_heading(fm_settings::sidebar::Group::Tags, tr("标签"), chrome::Icon::Tag,
            Some(add), density, frame, cx);
        if self.tags.inline_definition { rows.insert(0, self.render_inline_tag_definition(frame, cx)); }
        chrome::sidebar_group(div().child(header)
            .on_mouse_down(MouseButton::Right, cx.listener(|s, e: &MouseDownEvent, w, cx| {
                s.tag_sidebar_context(true, None, e.position, w, cx);
                cx.stop_propagation();
            })).into_any_element(), rows, false, &theme).into_any_element()
    }

    fn tag_sidebar_row(&self, scope: Scope, label: &str, icon: &str, color: Option<u32>, folded: Option<bool>,
        indent: f32, siblings: Rc<Vec<u64>>, density: chrome::Density, frame: &semantic::Frame,
        theme: &ThemeSnapshot, cx: &mut Context<Self>) -> AnyElement {
        let node = node(scope);
        let focus = self.semantic_focus(node, cx);
        let key_focus = focus.clone();
        let active = self.tags.mode == Mode::Results(scope);
        let symbol = color.map_or_else(|| icons::glyph(icon, 17., if active { theme.accent } else { theme.text }).into_any_element(), dot);
        let data = TagDrag { owner: cx.entity_id().as_u64(), revision: self.tags.catalog.as_ref().unwrap().revision,
            scope, label: label.to_owned(), icon: icon.to_owned(), color, theme: theme.clone() };
        let can_drag = self.tags.ready() && self.tags.preview_order.is_none() && !self.tags.inline_definition;
        let row = chrome::sidebar_item(("tag-sidebar-row", node), label.to_owned(), symbol, active, density, theme)
            .track_focus(&focus).tab_stop(true)
            .on_click(cx.listener(move |host, e: &ClickEvent, _, cx| {
                if !e.is_keyboard() { host.open_tag_scope(scope, cx); }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |host, e: &KeyDownEvent, w, cx| {
                if key_focus.is_focused(w) && !e.is_held && matches!(e.keystroke.key.as_str(), "enter" | "space") {
                    host.open_tag_scope(scope, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |host, e: &MouseDownEvent, w, cx| {
                match scope {
                    Scope::Tag(id) => host.tag_sidebar_context(true, Some(id), e.position, w, cx),
                    Scope::Type { id, .. } => host.tag_type_context(id, e.position, w, cx),
                }
                cx.stop_propagation();
            }))
            .when(can_drag, |d| d.on_drag(data, |drag, _, _, cx| cx.new(|_| TagDragView {
                label: drag.label.clone(), icon: drag.icon.clone(), color: drag.color, theme: drag.theme.clone(),
            })));
        let button = semantic::element(row, node, 1, Role::Button, label,
            Some(semantic::Route::Button { key: "tag-sidebar", run: Rc::new(move |host, cx| host.open_tag_scope(scope, cx)) }),
            Some(focus), frame).into_any_element();
        let (offset, lifted) = {
            let mut motion = self.functionality.insertion.borrow_mut();
            let (offset, moving) = motion.reorder_offset(TAG_DRAG_SURFACE, node, Instant::now(), theme.reduce_motion || theme.animation_ms == 0);
            if moving { cx.notify(); }
            (offset, motion.source_lifted(TAG_DRAG_SURFACE, node))
        };
        let face = div().relative().top(px(offset)).min_w_0().w_full().flex().items_center().pl(px(if density.sidebar_labels() { indent } else { 0. }))
            .when(lifted, |d| d.opacity(0.))
            .child(div().flex_1().min_w_0().child(button))
            .when_some(folded.filter(|_| density.sidebar_labels()), |row, folded| {
                let title = if folded { tr("展开") } else { tr("折叠") };
                let fold = self.semantic_focus(node + 1, cx);
                let key = fold.clone();
                row.child(semantic::element(chrome::sidebar_heading_action(("tag-fold", node),
                    if folded { ui_catalog::Glyph::ChevronRight } else { ui_catalog::Glyph::ChevronDown }, title, theme)
                    .track_focus(&fold).tab_stop(true)
                    .on_click(cx.listener(move |host, event: &ClickEvent, _, cx| {
                        if !event.is_keyboard() { host.toggle_tag_group(scope, cx); }
                        cx.stop_propagation();
                    }))
                    .on_key_down(cx.listener(move |host, e: &KeyDownEvent, w, cx| {
                        if key.is_focused(w) && !e.is_held && matches!(e.keystroke.key.as_str(), "enter" | "space") {
                            host.toggle_tag_group(scope, cx); cx.stop_propagation();
                        }
                    })), node + 1, 1, Role::Button, format!("{title}{label}"),
                    Some(semantic::Route::Button { key: "tag-fold", run: Rc::new(move |host, cx| host.toggle_tag_group(scope, cx)) }),
                    Some(fold), frame).into_any_element())
            });
        let marker = self.tags.drag_marker.filter(|(target, _)| *target == scope);
        div().id(("tag-drop", node)).w_full().relative().flex_none().child(face)
            .when_some(marker.filter(|_| !matches!(scope, Scope::Tag(_))), |row, (_, after)| {
                row.child(div().absolute().left(px(indent + 6.)).right(px(4.)).h(px(2.))
                    .rounded_full().bg(rgb(theme.accent)).when(after, |d| d.bottom_0()).when(!after, |d| d.top_0()))
            })
            .when_some(match scope {
                Scope::Tag(id) if !active && self.tags.ready() => Some(id),
                _ => None,
            }, |row, tag| row
                .drag_over::<TaggedFileDrag>(|style, _, _, _| style.bg(rgba(0x5488cb28)))
                .on_drop(cx.listener(move |host, drag: &TaggedFileDrag, _, cx| {
                    host.drop_tagged_files(drag, tag, cx);
                    cx.stop_propagation();
                })))
            .on_drag_move(cx.listener(move |host, event: &DragMoveEvent<TagDrag>, _, cx| {
                let drag = event.drag(cx);
                let allowed = host.tags.catalog.as_ref().is_some_and(|catalog| catalog.revision == drag.revision
                    && drag.owner == cx.entity_id().as_u64() && drag.scope != scope
                    && layout::same_lane(catalog, drag.scope, scope));
                let (source, inside, after) = (drag.scope, event.bounds.contains(&event.event.position),
                    event.event.position.y >= event.bounds.center().y);
                let changed = if inside && allowed {
                    host.tags.drag_marker.replace((scope, after)) != Some((scope, after))
                } else if host.tags.drag_marker.is_some_and(|(row, _)| row == scope) {
                    host.tags.drag_marker = None;
                    true
                } else { false };
                let motion = if matches!(scope, Scope::Tag(_)) {
                    let pitch = f32::from(event.bounds.size.height) + 2.;
                    host.functionality.insertion.borrow_mut().hover_order(
                        Zone { surface: TAG_DRAG_SURFACE, id: node, slot: false }, super::sidebar::node(source),
                        &siblings, if after { Edge::After } else { Edge::Before }, pitch, inside && allowed, Instant::now())
                } else { false };
                if changed || motion { cx.notify(); }
            }))
            .on_drop(cx.listener(move |host, drag: &TagDrag, _, cx| {
                host.finish_tag_drag(drag, scope, cx);
                cx.stop_propagation();
            })).into_any_element()
    }

    fn toggle_tag_group(&mut self, scope: Scope, cx: &mut Context<Self>) {
        let Scope::Type { id, color: None } = scope else { return; };
        if !self.tags.collapsed_types.remove(&id) { self.tags.collapsed_types.insert(id); }
        self.accessibility_epoch += 1;
        cx.notify();
    }

    fn tag_type_context(&mut self, id: Option<i64>, position: Point<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        use crate::chrome_context::Menu;
        let mut menu = Menu::default();
        let mut colors = Menu::default();
        if let Some(catalog) = &self.tags.catalog {
            let unique = catalog.tags.iter().filter(|tag| catalog.tag_type(tag.id) == id)
                .map(|tag| tag.color).collect::<BTreeSet<_>>();
            for (index, color) in unique.into_iter().enumerate() {
                colors.add(71900 + index as u64, &layout::color_name(color), chrome::Icon::Dot(color), true,
                    move |host, cx| host.open_tag_scope(Scope::Type { id, color: Some(color) }, cx));
            }
        }
        menu.submenu(71898, tr("按颜色筛选"), chrome::Icon::Shared(ui_catalog::Glyph::Filter), colors);
        menu.add(71899, tr("管理标签"), chrome::Icon::Shared(ui_catalog::Glyph::Settings), true,
            |host, cx| host.open_tag_manager(None, cx));
        menu.sidebar_groups(self, Some(fm_settings::sidebar::Group::Tags), cx);
        menu.open(self, position, w, cx);
    }

    fn finish_tag_drag(&mut self, drag: &TagDrag, target: Scope, cx: &mut Context<Self>) {
        self.functionality.insertion.borrow_mut().commit(TAG_DRAG_SURFACE);
        let marker = self.tags.drag_marker.take();
        let Some((_, after)) = marker.filter(|(scope, _)| *scope == target) else { cx.notify(); return; };
        let Some(catalog) = self.tags.catalog.as_ref().filter(|c| c.revision == drag.revision) else { return; };
        if drag.owner != cx.entity_id().as_u64() { return; }
        if let Some(ids) = layout::reordered(catalog, drag.scope, target, after) {
            if self.queue_tag_catalog_edit(commands::Command::Reorder { ids: ids.clone() }, "reorder", cx) {
                self.tags.preview_order = Some(ids);
            }
        }
        cx.notify();
    }
}
