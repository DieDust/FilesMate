use super::*;
use fm_settings::{context_menu::tree::MAX_DEPTH, Preferences};

pub(crate) const LABELS: &str = "context_menu_labels_v1";

pub(crate) fn alias<'a>(prefs: &'a Preferences, key: &str) -> Option<&'a str> {
    prefs.extensions.get(LABELS)?.get(key)?.as_str().filter(|value| valid_name(value))
}

pub(super) fn valid_name(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

pub(super) fn caption(node: &Node, prefs: &Preferences) -> String {
    if let Kind::Command(key) = &node.kind {
        if let Some(title) = alias(prefs, key) { return title.to_owned(); }
    }
    if let Kind::Group(name) = &node.kind {
        return prefs.context_menu.group_caption(name).to_owned();
    }
    label(node)
}

#[derive(Clone, Copy)]
pub(crate) enum Edit { Name(u64), Wrap(u64), Group { parent: Option<u64>, before: Option<u64> } }

#[derive(Clone, Copy)]
pub(crate) enum Target { Row(u64), Slot(u64), Column(Option<u64>) }

pub(super) fn group_path(tree: &MenuTree, id: u64) -> Vec<u64> {
    let mut path = Vec::new();
    let mut parent = Some(id);
    while let Some(key) = parent {
        let Some(row) = tree.nodes.iter().find(|n| n.id == key) else { break; };
        path.push(key);
        parent = row.parent;
    }
    path.reverse();
    path.truncate(MAX_DEPTH - 1);
    path
}

fn can_delete(node: &Node, catalog: &BTreeSet<String>) -> bool {
    match node.kind {
        Kind::Separator => true,
        Kind::Group(_) => node.id > 2 && !fm_settings::context_menu::tree::default_tree(catalog)
            .is_ok_and(|default| default.nodes.iter().any(|item| item.id == node.id && matches!(item.kind, Kind::Group(_)))),
        Kind::Command(_) => false,
    }
}

fn delete_layout_item(tree: &mut MenuTree, id: u64, catalog: &BTreeSet<String>) -> Result<(), Error> {
    let index = tree.nodes.iter().position(|item| item.id == id).ok_or(Error::MissingNode)?;
    let node = tree.nodes[index].clone();
    if !can_delete(&node, catalog) { return Err(Error::InvalidTarget); }
    let children: Vec<_> = tree.nodes.iter().filter(|item| item.parent == Some(id)).cloned().collect();
    let new_index = tree.nodes[..index].iter().filter(|item| item.parent != Some(id)).count();
    tree.nodes.retain(|item| item.id != id && item.parent != Some(id));
    tree.nodes.splice(new_index..new_index, children.into_iter().map(|mut item| {
        item.parent = node.parent;
        item.hidden |= node.hidden;
        item
    }));
    tree.validate(catalog)
}

impl Browser {
    pub(super) fn menu_popup_target(&mut self, ui: &Entity<SettingsUi>, target: Target, at: Point<Pixels>, cx: &mut Context<Self>) {
        ui.update(cx, |u, cx| { u.menu_popup = Some((target, at)); cx.notify(); });
        cx.notify();
    }

    pub(super) fn begin_menu_edit(&mut self, ui: &Entity<SettingsUi>, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        let prefs = &self.preferences.read(cx).prefs;
        let value = match edit {
            Edit::Name(id) | Edit::Wrap(id) => prefs.context_menu.effective_tree().ok()
                .and_then(|tree| tree.nodes.iter().find(|n| n.id == id).map(|n| caption(n, prefs))).unwrap_or_default(),
            Edit::Group { .. } => "新分组".into(),
        };
        let input = ui.read(cx).menu_label.clone();
        ui.update(cx, |u, cx| { u.menu_popup = None; u.menu_edit = Some(edit); u.menu_feedback = None; cx.notify(); });
        input.update(cx, |i, cx| {
            i.buffer = fm_contracts::TextBuffer::default();
            i.buffer.text = value;
            i.buffer.selection = 0..i.buffer.text.len();
            i.buffer.anchor = 0;
            cx.notify();
        });
        window.focus(&input.read(cx).focus);
        cx.notify();
    }

    pub(super) fn finish_menu_edit(&mut self, ui: &Entity<SettingsUi>, cx: &mut Context<Self>) {
        let Some(edit) = ui.read(cx).menu_edit else { return; };
        if !self.preferences.read(cx).sidebar_writable() { return; }
        let input = ui.read(cx).menu_label.read(cx);
        if input.buffer.marked.is_some() { return; }
        let name = input.buffer.text.trim().to_owned();
        let mut prefs = self.preferences.read(cx).prefs.clone();
        let result = (|| {
            if !valid_name(&name) { return Err("请输入有效的菜单名称".to_owned()); }
            let menu = &mut prefs.context_menu;
            let mut tree = menu.effective_tree()?;
            let catalog = menu.command_catalog();
            let find = |id| tree.nodes.iter().find(|n| n.id == id).cloned().ok_or_else(|| "菜单项目已变化".to_owned());
            let translate = |error| menu_edit_error(error).to_owned();
            let (selected, parent) = match edit {
                Edit::Name(id) => {
                    let node = find(id)?;
                    match &node.kind {
                        Kind::Group(_) => tree.rename_group(id, name, &catalog).map_err(translate)?,
                        Kind::Command(key) => {
                            let labels = prefs.extensions.entry(LABELS.into()).or_insert_with(|| serde_json::json!({}));
                            if !labels.is_object() { *labels = serde_json::json!({}); }
                            // The command key, capture and dispatch remain identical.
                            if name == label(&node) { labels.as_object_mut().unwrap().remove(key); }
                            else { labels.as_object_mut().unwrap().insert(key.clone(), name.into()); }
                        }
                        Kind::Separator => return Err(tr("分隔线的名称仅用于编辑").into()),
                    }
                    (id, node.kind.is_group().then_some(id))
                }
                Edit::Wrap(id) => {
                    let node = find(id)?;
                    if locked(&node) || node.hidden { return Err(menu_edit_error(Error::ProtectedEscape).into()); }
                    let group = tree.add(Kind::Group(name), node.parent, &catalog).map_err(translate)?;
                    tree.move_node(group, node.parent, Some(id), &catalog).map_err(translate)?;
                    tree.move_node(id, Some(group), None, &catalog).map_err(translate)?;
                    if let Kind::Command(key) = node.kind {
                        let mut quick = menu.quick_keys();
                        quick.retain(|k| k != &key);
                        menu.quick_commands = Some(quick);
                    }
                    (group, Some(group))
                }
                Edit::Group { parent, before } => {
                    let id = tree.add(Kind::Group(name), parent, &catalog).map_err(translate)?;
                    if let Some(before) = before {
                        tree.move_node(id, parent, Some(before), &catalog).map_err(translate)?;
                    }
                    (id, Some(id))
                }
            };
            let path = parent.map(|id| group_path(&tree, id));
            menu.save_tree(tree)?;
            Ok((selected, path))
        })();
        match result {
            Ok((selected, path)) => {
                self.preferences.update(cx, |s, cx| s.change(|p| {
                    p.context_menu = prefs.context_menu;
                    p.extensions = prefs.extensions;
                }, cx));
                ui.update(cx, |u, cx| {
                    u.menu_edit = None;
                    u.menu_selected = Some(selected);
                    u.menu_feedback = None;
                    if let Some(path) = path { u.menu_path = path; }
                    cx.notify();
                });
                self.restore_list_focus = true;
            }
            Err(error) => ui.update(cx, |u, cx| { u.menu_feedback = Some(error); cx.notify(); }),
        }
        cx.notify();
    }

    pub(super) fn render_menu_name(&self, ui: &Entity<SettingsUi>, cx: &mut Context<Self>) -> AnyElement {
        let Some(edit) = ui.read(cx).menu_edit else { return div().into_any_element(); };
        let (title, action) = match edit {
            Edit::Name(_) => ("重命名", "保存"),
            Edit::Wrap(_) | Edit::Group { .. } => ("分组名称", "建分组"),
        };
        let input = ui.read(cx).menu_label.clone();
        let action_ui = ui.clone();
        let cancel_ui = ui.clone();
        let keyboard_ui = ui.clone();
        let t = self.theme.read(cx).clone();
        div().w_full().min_w_0().flex().items_center().flex_wrap().gap(px(t.gap)).p_2()
            .rounded(px(ui_style::CornerRadii::new(&t).surface))
            .bg(ui_style::role_surface(&t, ui_style::SurfaceRole::ControlHover))
            .child(self.settings_subtitle(tr(title), cx))
            .child(div().min_w(px(160.)).flex_1().child(input))
            .child(self.settings_primary_button(74992, tr(action), true, move |s,cx| s.finish_menu_edit(&action_ui, cx), cx))
            .child(self.settings_button(74990, tr("取消"), true, move |s,cx| {
                s.restore_list_focus = true;
                cancel_ui.update(cx, |u,cx| { u.menu_edit = None; u.menu_feedback = None; cx.notify(); });
            }, cx))
            .capture_key_down(cx.listener(move |host, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "enter" && keyboard_ui.read(cx).menu_label.read(cx).buffer.marked.is_none() {
                    host.finish_menu_edit(&keyboard_ui, cx);
                    cx.stop_propagation();
                } else if e.keystroke.key == "escape" {
                    host.restore_list_focus = true;
                    keyboard_ui.update(cx, |u,cx| {u.menu_edit = None; u.menu_feedback = None; cx.notify();});
                    cx.stop_propagation();
                }
            })).into_any_element()
    }

    fn open_more_menu(&mut self, ui: &Entity<SettingsUi>, parent: Option<u64>, cx: &mut Context<Self>) {
        let mut selected = None;
        self.change_menu_tree(ui, |tree, catalog| {
            let existing = tree.nodes.iter().find(|n| n.parent == parent
                && matches!(&n.kind, Kind::Group(name) if name == "更多操作")).map(|n| (n.id,n.hidden));
            let id = if let Some((id, hidden)) = existing {
                if hidden { tree.move_node(id,parent,None,catalog)?; }
                id
            } else { tree.add(Kind::Group("更多操作".into()),parent,catalog)? };
            selected = Some((id,group_path(tree,id)));
            Ok(())
        }, cx);
        ui.update(cx, |u,cx| {
            u.menu_popup = None;
            if let Some((id,path)) = selected { u.menu_selected = Some(id); u.menu_path = path; }
            cx.notify();
        });
    }

    pub(super) fn render_editor_actions(&self, tree: &MenuTree, ui: Entity<SettingsUi>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (target, at) = ui.read(cx).menu_popup?;
        let quick_count = self.preferences.read(cx).prefs.context_menu.quick_keys().len();
        let writable = self.preferences.read(cx).sidebar_writable();
        let t = self.theme.read(cx).clone();
        let dismiss = ui.clone();
        let escape = ui.clone();
        let mut body = crate::notification_card::popover(&t, "menu-editor-actions", 232.).p_1().gap_1()
            .on_mouse_down_out(cx.listener(move |_,_,_,cx| dismiss.update(cx, |u,cx| { u.menu_popup = None; cx.notify(); })))
            .on_key_down(cx.listener(move |_,e: &KeyDownEvent,_,cx| {
                if e.keystroke.key == "escape" { escape.update(cx, |u,cx| {u.menu_popup = None; cx.notify();}); cx.stop_propagation(); }
            }));
        let button = |host: &Self, id, text, glyph, enabled, action: Box<dyn Fn(&mut Self, &mut Context<Self>)>, cx: &mut Context<Self>| {
            let text = tr(text);
            host.settings_visual_action(id, text, fm_platform_windows::accessibility::Role::Button,
                crate::settings_tab::appearance::SettingsActionState::Checked(false), writable && enabled,
                div().w_full().h(px(30.)).px_2().flex().items_center().gap_2()
                    .child(ui_style::glyph(glyph, 15., t.muted)).child(text.to_owned()), action, cx)
        };
        match target {
            Target::Column(parent) => {
                let can_group = parent.is_none_or(|p| group_path(tree, p).len() == 1);
                let add_group = ui.clone();
                body = body.child(editor_action(self, 75081, "新建分组", Glyph::Folder, writable && can_group,&t,
                    move |s,w,cx| s.begin_menu_edit(&add_group,Edit::Group { parent, before: None },w,cx),cx));
                let more = ui.clone();
                body = body.child(button(self,75082,"更多操作",Glyph::More,can_group,Box::new(move |s,cx| {
                    s.open_more_menu(&more,parent,cx);
                }),cx));
                if parent.is_none() {
                    let reset = ui.clone();
                    body = body.child(button(self, 75084, "恢复默认右键菜单", Glyph::History, true, Box::new(move |s, cx| {
                        s.reset_context_menu_layout(&reset, cx);
                    }), cx));
                }
            }
            Target::Row(id) | Target::Slot(id) => {
                let node = tree.nodes.iter().find(|n| n.id == id)?;
                if matches!(target, Target::Row(_)) && !node.hidden {
                    let add = ui.clone();
                    let parent = node.parent;
                    body = body.child(editor_action(self, 75083, "新建分组", Glyph::Folder,
                        writable && parent.is_none_or(|p| group_path(tree, p).len() < MAX_DEPTH - 1), &t,
                        move |host,w,cx| host.begin_menu_edit(&add, Edit::Group { parent, before: Some(id) }, w, cx), cx));
                }
                if !matches!(node.kind, Kind::Separator) {
                    let edit = ui.clone();
                    body = body.child(editor_action(self, 75085, "重命名", Glyph::Rename, writable, &t,
                        move |s,w,cx| s.begin_menu_edit(&edit, Edit::Name(id), w,cx), cx));
                }
                if !locked(node) && !node.hidden && !matches!(node.kind, Kind::Separator) {
                    let wrap = ui.clone();
                    body = body.child(editor_action(self, 75086, "用此项建立分组", Glyph::Folder, writable
                        && node.parent.is_none_or(|p| group_path(tree, p).len() == 1), &t,
                        move |s,w,cx| s.begin_menu_edit(&wrap, Edit::Wrap(id), w,cx), cx));
                }
                if let (Target::Slot(_), Kind::Command(key)) = (target, &node.kind) {
                    let key = key.clone();
                    let remove = ui.clone();
                    body = body.child(button(self, 75087, "移到主菜单", Glyph::ContextMenu, true, Box::new(move |s,cx| {
                        s.change_menu_quick(&remove, key.clone(), None, true, cx);
                        remove.update(cx, |u,cx| {u.menu_popup = None; cx.notify();});
                    }), cx));
                } else if let Kind::Command(key) = &node.kind {
                    let key = key.clone();
                    if fm_settings::context_menu::quick::leaf(&key) && quick_count < 5 && !node.hidden {
                        let add = ui.clone();
                        body = body.child(button(self, 75088, "移到快捷顶栏", Glyph::Toolbar, true, Box::new(move |s,cx| {
                            s.change_menu_quick(&add, key.clone(), None, false, cx);
                            add.update(cx, |u,cx| {u.menu_popup = None;cx.notify();});
                        }), cx));
                    }
                }
                if can_delete(node, &self.preferences.read(cx).prefs.context_menu.command_catalog()) {
                    let delete = ui.clone();
                    let caption = if matches!(node.kind, Kind::Separator) { "删除分割线" } else { "删除分组" };
                    body = body.child(button(self, 75090, caption, Glyph::Recycle, true, Box::new(move |host, cx| {
                        host.change_menu_tree(&delete, |tree, catalog| delete_layout_item(tree, id, catalog), cx);
                        delete.update(cx, |u,cx| {
                            u.menu_popup = None;
                            if u.menu_selected == Some(id) { u.menu_selected = None; }
                            if let Some(level) = u.menu_path.iter().position(|entry| *entry == id) { u.menu_path.truncate(level); }
                            cx.notify();
                        });
                    }), cx));
                }
                if !locked(node) && !matches!(node.kind, Kind::Separator) {
                    let visibility = ui.clone();
                    let hidden = node.hidden;
                    body = body.child(button(self, 75089,
                        if hidden { "恢复到主菜单" } else { "隐藏" }, Glyph::More, true, Box::new(move |s,cx| {
                            s.change_menu_tree(&visibility, |tree,catalog| {
                                if hidden { tree.move_node(id,None,None,catalog) } else { tree.hide(id,catalog) }
                            }, cx);
                            visibility.update(cx, |u,cx| {u.menu_popup = None;cx.notify();});
                        }), cx));
                }
            }
        }
        Some(deferred(anchored().position_mode(AnchoredPositionMode::Window)
            .position(at).snap_to_window_with_margin(px(8.)).child(body)).with_priority(88).into_any_element())
    }
}

fn editor_action(
    host: &Browser, id: u64, title: &'static str, glyph: Glyph, enabled: bool,
    t: &ThemeSnapshot, action: impl Fn(&mut Browser, &mut Window, &mut Context<Browser>) + 'static,
    cx: &mut Context<Browser>,
) -> AnyElement {
    let title = tr(title);
    let action = std::rc::Rc::new(action);
    let keyboard = action.clone();
    let focus = host.semantic_focus(id, cx);
    let key_focus = focus.clone();
    let row = div().id(("menu-edit-action",id)).w_full().h(px(30.)).px_2().flex().items_center().gap_2()
        .rounded(px(ui_style::CornerRadii::new(t).row))
        .child(ui_style::glyph(glyph, 15., if enabled { t.muted } else { t.disabled }))
        .text_color(rgb(if enabled { t.text } else { t.disabled })).child(title);
    if !enabled { return row.into_any_element(); }
    row.track_focus(&focus).tab_stop(true).cursor_pointer().hover(|b| b.bg(ui_style::role_surface(t, ui_style::SurfaceRole::ControlHover)))
        .on_click(cx.listener(move |host, _: &ClickEvent, window, cx| { action(host, window, cx); cx.stop_propagation(); }))
        .on_key_down(cx.listener(move |host, key: &KeyDownEvent, window, cx| {
            if key_focus.is_focused(window) && matches!(key.keystroke.key.as_str(), "enter" | "space") {
                if !key.is_held { keyboard(host,window,cx); }
                cx.stop_propagation();
            }
        })).into_any_element()
}
