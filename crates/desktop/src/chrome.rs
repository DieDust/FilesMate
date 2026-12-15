use crate::*;
impl Browser {
    pub(super) fn chrome_action_state(&self, key: &str, cx: &App) -> ui_catalog::CommandState {
        let tab = &self.tabs[self.active];
        if let Some((perm, has_sel, has_entries, can_upload, can_back, can_fwd, can_up)) =
            self.remote_drawer_active_capabilities(cx)
        {
            match key {
                "toolbar-new-folder" => {
                    return ui_catalog::CommandState::enabled(can_upload);
                }
                "toolbar-rename" => {
                    return ui_catalog::CommandState::enabled(has_sel && perm.can_write());
                }
                "toolbar-recycle" => {
                    return ui_catalog::CommandState::enabled(has_entries && perm.can_recycle());
                }
                "back" => {
                    return ui_catalog::CommandState::enabled(can_back);
                }
                "forward" => {
                    return ui_catalog::CommandState::enabled(can_fwd);
                }
                "parent" | "up" => {
                    return ui_catalog::CommandState::enabled(can_up);
                }
                "toolbar-copy" => return ui_catalog::CommandState::enabled(has_entries && perm.can_browse()),
                "toolbar-cut" => return ui_catalog::CommandState::enabled(false),
                "toolbar-paste" => return ui_catalog::CommandState::enabled(can_upload),
                "refresh" => {
                    return ui_catalog::CommandState::enabled(true);
                }
                _ => {}
            }
        }
        if key == "toolbar-paste" && crate::transfer_ui::remote_clipboard_available(cx) {
            return ui_catalog::CommandState::enabled(self.ready_paste_target(cx).is_some());
        }
        if let Some(page) = &tab.space_page
            && matches!(key, "back" | "forward" | "up" | "parent" | "refresh")
        {
            return ui_catalog::CommandState::enabled(!tab.sleeping && page.read(cx).navigation_enabled(key));
        }
        // These pages have no filesystem parent or directory history.
        // Keep the shared navigation controls and let each page own Refresh.
        if matches!(tab.kind, TabKind::Home | TabKind::Search | TabKind::Recycle)
            && matches!(key, "back" | "forward" | "up" | "refresh") {
            return ui_catalog::CommandState::enabled(key == "refresh" && !tab.sleeping
                && match tab.kind {
                    TabKind::Home => true,
                    TabKind::Search => tab.search_page.is_some(),
                    TabKind::Recycle => self.recycle_action_state("recycle-refresh", cx).enabled,
                    _ => false,
                });
        }
        if matches!(key,"new-file-window"|"split-workspace") {
            return ui_catalog::CommandState::enabled(if key=="split-workspace" {self.workspace_split_enabled()}else{self.workspace_tools_enabled()});
        }
        if key=="folder-size-menu" {
            return ui_catalog::CommandState::enabled(self.functionality.auto_sizes || self.tabs[self.active].kind==TabKind::Directory)
                .checked(self.functionality.auto_sizes);
        }
        if tab.kind == TabKind::Recycle {
            match key {
                "view-menu" | "preview-pane" | "menu" => return ui_catalog::CommandState::enabled(false),
                "filter-menu" | "sort-menu" => return ui_catalog::CommandState::enabled(self.active_recycle_session(cx).is_some()),
                _ => {}
            }
        }
        if key=="filter-menu" {
            let tab=&self.tabs[self.active];
            return ui_catalog::CommandState::enabled((tab.kind==TabKind::Directory || key=="filter-menu" && tab.kind==TabKind::Search)
                && !tab.sleeping && !tab.unavailable);
        }
        if key=="show-hidden-files" {
            let tab=&self.tabs[self.active];
            return ui_catalog::CommandState::enabled(matches!(tab.kind,TabKind::Directory|TabKind::Search) && !tab.sleeping && !tab.unavailable)
                .checked(self.preferences.read(cx).prefs.view.show_hidden);
        }
        if key=="collect-selection" { return self.collection_action_state("collection-add",cx); }
        if key=="collection" || key.starts_with("collection-") {return self.collection_action_state(key,cx);}
        if key == "open-recycle-bin" || key.starts_with("recycle-") {
            return self.recycle_action_state(key,cx);
        }
        if key.starts_with("index-") {
            return self.index_command_state(key, cx);
        }
        let Some(id) = ui_catalog::from_action_key(key) else {
            return ui_catalog::CommandState::enabled(true);
        };
        let hub = self.operations.read(cx);
        let tab = &self.tabs[self.active];
        let capabilities = ui_catalog::HostCapabilities {
            selection_count: if tab.navigation_frame.is_some() { 0 } else { tab.view.as_ref().map_or(0, |view| view.selected as u64) },
            has_root: if matches!(id, ui_catalog::CommandId::NewFile | ui_catalog::CommandId::NewFolder) {
                self.new_file_destination().is_some()
            } else {
                tab.navigation_frame.is_none() && tab.root_file.is_some()
            },
            busy: hub.busy,
            mutation_blocked: hub.operation_ids_exhausted
                || hub.history.as_ref().is_some_and(|h| h.outcome_unknown),
            can_undo: self.recent_undo_action(cx).is_some(),
            can_redo: hub.history.as_ref().and_then(|h| operation_history::redo_target(h,hub.busy)).is_some(),
            can_back: !tab.back.is_empty(),
            can_forward: !tab.forward.is_empty(),
            can_previous_result: tab.offset > 0,
            can_next_result: tab.offset + MAX_PAGE < tab.total,
        };
        let mut state = ui_catalog::host_state(id, capabilities);
        state.checked = match id {
            ui_catalog::CommandId::Settings => tab.kind == TabKind::Settings,
            ui_catalog::CommandId::AdvancedSearch => self.advanced_search,
            ui_catalog::CommandId::PreviewPane => self.preview_sidebar,
            ui_catalog::CommandId::ViewMenu => self.view_menu.open,
            ui_catalog::CommandId::SortMenu => self.tree_tools,
            ui_catalog::CommandId::Menu => self.menu || self.approved_chrome.current_main == Some("menu") && self.current_chrome_menu().is_some(),
            ui_catalog::CommandId::OperationHistory => self.show_history,
            ui_catalog::CommandId::ScopeDirectory => self.effective_search_scope(cx) == SearchScope::Directory,
            ui_catalog::CommandId::ScopeSubtree => self.effective_search_scope(cx) == SearchScope::Subtree,
            ui_catalog::CommandId::ScopeGlobal => self.effective_search_scope(cx) == SearchScope::Global,
            ui_catalog::CommandId::SearchCase => tab.options.query_case,
            ui_catalog::CommandId::SearchPath => tab.options.query_path,
            ui_catalog::CommandId::SearchRegex => tab.options.query_regex,
            ui_catalog::CommandId::SearchGrammar => tab.options.query_extended,
            _ => false,
        };
        state
    }
    pub(super) fn chrome_action_enabled(&self, key: &str, cx: &App) -> bool {
        self.chrome_action_state(key, cx).enabled
    }
    pub(super) fn render_tab_commands(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_wrap()
            .gap(px(self.theme.read(cx).gap))
            .child(self.button(
                "reopen-tab",
                fm_settings::localization::tr("重开标签"),
                |s, cx| s.reopen_closed_tab(cx),
                cx,
            ))
            .child(self.button("sleep-tab", fm_settings::localization::tr("休眠标签"), |s, cx| s.sleep_active_tab(cx), cx))
            .child(self.button(
                "transfer-tab",
                fm_settings::localization::tr("移到另一窗口"),
                |s, cx| s.transfer_active_to_other_window(cx),
                cx,
            ))
            .child(self.button("tab-left", fm_settings::localization::tr("标签左移"), |s, cx| s.shift_tab(false, cx), cx))
            .child(self.button("tab-right", fm_settings::localization::tr("标签右移"), |s, cx| s.shift_tab(true, cx), cx))
            .child(self.button("close-tab", fm_settings::localization::tr("关闭标签"), |s, cx| s.close_active_tab(cx), cx))
            .into_any_element()
    }
}
