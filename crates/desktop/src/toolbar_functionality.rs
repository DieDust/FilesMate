//! Measured overflow uses the same commands, enabled state and shared settings as the main row.
use crate::*;
use crate::chrome_ui::toolbar_plan::{RECYCLE_ACTIONS, overflow_key, toolbar_item};
use fm_settings::{ToolbarAction, toolbar_layout::Item};
#[path="toolbar_editor.rs"]
mod editor;
pub(crate) use editor::{EditorBounds, EditorDrag};

fn toolbar_popup_anchor(key: &str, bounds: Bounds<Pixels>) -> Point<Pixels> {
    match key {
        "toolbar-new-folder" => point(bounds.left(), bounds.bottom() + px(4.)),
        "filter-menu" | "folder-size-menu" | "recycle-empty" => bounds.bottom_left(),
        _ => bounds.bottom_right(),
    }
}

impl Browser {
    pub(super) fn permanent_toolbar_delete(&self, cx: &App) -> bool {
        self.preferences.read(cx).prefs.operations.permanent_delete
            && self.remote_drawer_active_capabilities(cx).is_none()
    }

    /// Applied filters and an open popup are independent. In particular global
    /// results remain filtered after dismissing the popup or clearing the text.
    pub(crate) fn search_filter_applied(&self) -> bool {
        let tab = &self.tabs[self.active];
        matches!(tab.kind, TabKind::Directory | TabKind::Search)
            && tab.options.search.as_ref().is_some_and(|s|
                s.category.id != "All" || s.conditions != Default::default())
    }
    pub(crate) fn toolbar_menu_expanded(&self, key: &str, cx: &App) -> Option<bool> {
        if !self.is_primary { return None; }
        let current = self.approved_chrome.current_main == Some(key)
            && self.current_chrome_menu().is_some();
        let search = self.tabs[self.active].kind == TabKind::Search;
        match key {
            "filter-menu" if search => Some(self.active_search_panel(cx).read(cx)
                .popup_trigger_open(search_ui::Flyout::Matching)),
            "sort-menu" if search => Some(self.active_search_panel(cx).read(cx)
                .popup_trigger_open(search_ui::Flyout::Sort)),
            "filter-menu" => Some(self.listing_filter_active(cx) && self.search_panel.read(cx).folder_popup_open()),
            "view-menu" => Some(current || self.view_menu.open),
            "collection" => Some(self.collection.open && self.operations.read(cx).conflict.is_none()),
            "menu" => Some(current || self.menu),
            "toolbar-new-folder" | "sort-menu" | "split-workspace" => Some(current),
            _ => None,
        }
    }

    pub(super) fn toolbar_item_command(&mut self, key: &'static str, overflow: bool, cx: &mut Context<Self>) {
        if self.is_primary && overflow && matches!(key,"toolbar-new-folder"|"sort-menu"|"view-menu"|"filter-menu"|"folder-size-menu"|"split-workspace"|"recycle-empty") {
            // The original trigger may be hidden after reflow. Anchor its native
            // popup to the currently visible fixed More slot instead.
            if let Some(bounds)=self.approved_chrome.trigger_bounds.get("menu").copied() {
                self.approved_chrome.trigger_bounds.insert(key,bounds);
                self.approved_chrome.anchors.insert(key, toolbar_popup_anchor(key, bounds));
            }
        }
        if RECYCLE_ACTIONS.contains(&key) {
            self.recycle_toolbar_command(key, cx);
            return;
        }
        if key=="folder-size-menu" {
            if self.chrome_action_enabled(key,cx){
                self.menu=false;self.close_chrome_menu();self.discard_main_filter_draft();
                self.measure_folder_size_default(cx);self.accessibility_epoch+=1;cx.notify();
            }
            return;
        }
        if key=="menu" && !self.is_primary {self.begin_toolbar_edit(cx);return;}
        if self.is_primary&&self.tabs[self.active].kind==TabKind::Search&&matches!(key,"sort-menu"|"filter-menu"){
            self.close_chrome_menu();
            let kind=if key=="sort-menu"{search_ui::Flyout::Sort}else{search_ui::Flyout::Matching};
            let bounds=self.approved_chrome.trigger_bounds.get(key).copied();
            let focus = self.semantic_focus(button_ids::node(if overflow { "menu" } else { key }), cx);
            self.active_search_panel(cx).update(cx, |panel, cx| {
                panel.bind_host_popup_focus(kind, focus);
                panel.toggle_host_popup(kind, bounds, cx);
            });
            return;
        }
        if key=="filter-menu" {if self.chrome_action_enabled(key,cx){self.begin_main_filter(cx);}return;}
        if key=="split-workspace" {
            if self.workspace_split_enabled() {self.queue_main_menu(key,cx);}
            return;
        }
        if key=="new-file-window" {
            if self.workspace_tools_enabled(){workspace_host::open_from_browser(self,false,cx)}
            return;
        }
        if self.remote_drawer_is_active(cx) {
            match key {
                "toolbar-copy" => {
                    self.with_remote_drawer_owner(cx, |root, cx| root.copy_remote_selection(cx));
                    return;
                }
                "toolbar-paste" => {
                    self.with_remote_drawer_owner(cx, |root, cx| root.paste_local_files_into_remote(cx));
                    return;
                }
                "toolbar-cut" => return,
                "toolbar-new-folder" => {
                    self.with_remote_drawer_owner(cx, |root, cx| root.remote_drawer_begin_new_folder(cx));
                    return;
                }
                "toolbar-rename" => {
                    self.with_remote_drawer_owner(cx, |root, cx| root.remote_drawer_begin_rename(cx));
                    return;
                }
                "toolbar-recycle" => {
                    self.with_remote_drawer_owner(cx, |root, cx| root.remote_drawer_recycle_selected(cx));
                    return;
                }
                _ => {}
            }
        }
        if key=="back" || key=="forward" {self.focused_history(key=="forward",cx);return;}
        if self.is_primary && matches!(key, "toolbar-new-folder" | "sort-menu" | "view-menu" | "folder-size-menu" | "menu") {
            self.queue_main_menu(key,cx);
            return;
        }
        if let Some(action) = ToolbarAction::ALL.into_iter().find(|a| a.key(false) == key) {
            self.toolbar_command(action, overflow, cx);
            return;
        }
        let origin = if overflow {
            CommandOrigin::Menu
        } else {
            CommandOrigin::Toolbar
        };
        if overflow {
            self.menu = false;
        }
        match key {
            "toolbar-new-folder" => self.new_item(true, cx),
            "toolbar-cut" => self.capture_action(CapturedAction::Clipboard(true), cx),
            "toolbar-copy" => self.capture_action(CapturedAction::Clipboard(false), cx),
            "toolbar-paste" => self.paste_files(cx),
            "toolbar-rename" => self.request_item_rename(origin, cx),
            "toolbar-recycle" => self.selected_command(FileCommand::Recycle, origin, cx),
            "sort-menu" => self.tree_tools = !self.tree_tools,
            "view-menu" => {
                self.toggle_view_menu(cx);
                return;
            }
            "preview-pane" => self.route_preview_trigger(fm_contracts::item_interaction::PreviewTrigger::DetailsButton, cx),
            "menu" => self.menu = !self.menu,
            "collection" => self.toggle_collection(cx),
            "show-hidden-files" => self.toggle_hidden_files(cx),
            "pin-current" => self.bookmark_current(cx),
            _ => return,
        }
        self.accessibility_epoch += 1;
        cx.notify();
    }
    pub(super) fn effective_toolbar_item(&self,key:&str,cx:&App)->Item {
        toolbar_item(&self.preview_toolbar(cx), key, self.is_primary)
    }
    fn configured_toolbar_button(
        &self,
        key: &'static str,
        overflow: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = self.effective_toolbar_item(key,cx);
        // The overflow preserves labels for readability; main-row labels are configured independently.
        let button = self.command_button(
            key,
            "",
            move |s, cx| s.toolbar_item_command(key, overflow, cx),
            overflow || item.text_visible(),
            cx,
        );
        if self.is_primary && key=="collection" {
            return div().id("collection-drop-button").flex().child(button)
                .on_drop(cx.listener(|s,files:&FileDrag,_,cx|{s.collection_drop_internal(files,cx);cx.stop_propagation();}))
                .on_drop(cx.listener(|s,paths:&ExternalPaths,_,cx|{s.collection_drop_external(paths,cx);cx.stop_propagation();}))
                .into_any_element();
        }
        if (!self.is_primary && key!="view-menu") || !matches!(key,"toolbar-new-folder"|"sort-menu"|"view-menu"|"filter-menu"|"folder-size-menu"|"split-workspace"|"menu"|"recycle-empty") {
            return button;
        }
        let weak = cx.entity().downgrade();
        let measured_popup=self.current_chrome_menu().map(|popup|popup.entity_id());
        div()
            .relative()
            .flex()
            .items_center()
            .child(button)
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let anchor = toolbar_popup_anchor(key, bounds);
                        let weak = weak.clone();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |s, cx| {
                                s.update_main_popup_trigger(key,bounds,anchor,measured_popup,cx);
                                if s.tabs[s.active].kind==TabKind::Search&&matches!(key,"sort-menu"|"filter-menu"){
                                    let kind=if key=="sort-menu"{search_ui::Flyout::Sort}else{search_ui::Flyout::Matching};
                                    s.active_search_panel(cx).update(cx,|panel,_|panel.update_host_popup_anchor(kind,bounds));
                                }
                                // The shared updater also retains the measured base anchor.
                            });
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .into_any_element()
    }
    pub(super) fn render_configured_toolbar(
        &self,
        _compact: bool,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.functionality.toolbar_inline_edit {
            return self.render_inline_toolbar_editor(width, window, cx);
        }
        let t = self.theme.read(cx).clone();
        let metrics = crate::chrome_ui::metrics(&t);
        let mut toolbar = self.preview_toolbar(cx);
        // This page already owns the right-header query. Suppress the second
        // search-window launcher in both primary and overflow presentations,
        // without changing the user's stored toolbar or the global hotkey.
        if self.tabs[self.active].kind == TabKind::Search {
            let mut search = toolbar.item("search-window");
            search.visible = false;
            toolbar.items.retain(|item|item.key != "search-window");
            toolbar.items.push(search);
        }
        let recycle = self.tabs[self.active].kind == TabKind::Recycle;
        let (keys, plan, more_visible, toolbar) = crate::chrome_ui::toolbar_plan::measured_plan(
            toolbar, width, &t, window, self.is_primary, self.alphabet_toolbar_visible(cx),
            recycle, self.permanent_toolbar_delete(cx));
        *self.functionality.toolbar.borrow_mut() = plan.clone();
        let mut left = Vec::new();
        let mut right = Vec::new();
        for key in plan.primary.iter().filter_map(|key|keys.iter().copied().find(|candidate|candidate==key)) {
            let button = if key == crate::alphabet_rail::TOOLBAR_KEY { self.render_alphabet_toolbar_button(cx) }
                else { self.configured_toolbar_button(key,false,cx) };
            let right_group = if recycle { !RECYCLE_ACTIONS.contains(&key) } else { toolbar.group_for(key) == Some(1) };
            if right_group { right.push(button); } else { left.push(button); }
        }
        let more=more_visible.then(||self.configured_toolbar_button("menu",false,cx));
        crate::chrome_ui::toolbar_with_overflow(left, right, more, &t).id("configurable-toolbar")
            .when(self.is_picker() && !t.explorer, |row| row.bg(rgb(t.canvas)).border_b_1().border_color(rgb(t.border)))
            // The directory columns can be wider than the viewport. Keep chrome
            // at the width used by the command overflow plan.
            .w(px(width.max(0.))).min_w_0().max_w(px(width.max(0.)))
            .on_mouse_down(MouseButton::Right,cx.listener(|s,e:&MouseDownEvent,w,cx|{s.toolbar_context(e.position,w,cx);cx.stop_propagation();}))
            .into_any_element()
    }

    pub(super) fn render_configured_overflow(&self, cx: &mut Context<Self>) -> AnyElement {
        let toolbar = self.preview_toolbar(cx);
        let plan = self.functionality.toolbar.borrow();
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(
                plan.overflow
                    .iter()
                    .filter_map(|key| overflow_key(key))
                    .filter(|key| toolbar.item(key).visible)
                    .map(|key| self.configured_toolbar_button(key, true, cx)),
            )
            .into_any_element()
    }
    pub(super) fn change_toolbar_item(
        &mut self,
        key: &'static str,
        change: impl FnOnce(&mut Item),
        cx: &mut Context<Self>,
    ) {
        let toolbar=self.preview_toolbar(cx);
        let default_menu_only=self.is_primary && toolbar.item("menu").visible
            && matches!(key,"copy"|"move"|"search-window"|"theme")
            && !toolbar.items.iter().any(|item|item.key==key);
        let mut item = self.effective_toolbar_item(key,cx);
        change(&mut item);
        let visibility_changed =
            item.visible != toolbar.item(key).visible;
        if let Err(error) = item.validate() {
            self.operation_error(error, cx);
            return;
        }
        self.edit_toolbar_config(|toolbar| {
            if default_menu_only && !visibility_changed {
                if let Some(action)=ToolbarAction::ALL.into_iter().find(|action|action.key(false)==key) {
                    if !toolbar.hidden.contains(&action){toolbar.hidden.push(action);}
                }
            }
            if visibility_changed {toolbar.hidden.retain(|action|action.key(false)!=key);}
            toolbar.set_item(item).expect("validated item");
        },cx);
    }
}
