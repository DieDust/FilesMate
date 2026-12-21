use crate::*;
use fm_query::{
    conditions::{Conditions, SearchQuery},
    ordering::{SearchSort, SortColumn},
    suggestions::SavedSearch,
};
#[path = "search_lifecycle.rs"]
mod lifecycle;
impl Browser {
    pub(super) fn default_folder_search_scope(&self, cx: &App) -> SearchScope {
        if !self.is_primary { return SearchScope::Global; }
        let preferred = match self.preferences.read(cx).prefs.search_scope {
            fm_settings::SearchScope::Directory => lifecycle::Scope::Directory,
            fm_settings::SearchScope::Subtree => lifecycle::Scope::Subtree,
            fm_settings::SearchScope::Global => lifecycle::Scope::Global,
        };
        match lifecycle::folder_default(preferred) {
            lifecycle::Scope::Directory => SearchScope::Directory,
            lifecycle::Scope::Subtree => SearchScope::Subtree,
            lifecycle::Scope::Global => unreachable!("folder default is local"),
        }
    }
    pub(super) fn normalize_restored_folder_scope(&mut self, index: usize, cx: &App) {
        if !self.is_primary || self.tabs[index].kind != TabKind::Directory { return; }
        let preferred = match self.default_folder_search_scope(cx) {
            SearchScope::Directory => lifecycle::Scope::Directory,
            SearchScope::Subtree => lifecycle::Scope::Subtree,
            SearchScope::Global => unreachable!("folder default is local"),
        };
        let tab = &self.tabs[index];
        let restored = match tab.search_scope {
            SearchScope::Directory => lifecycle::Scope::Directory,
            SearchScope::Subtree => lifecycle::Scope::Subtree,
            SearchScope::Global => lifecycle::Scope::Global,
        };
        let scope = match lifecycle::restored_folder_scope(preferred, restored,
            tab.options.query.is_some() || tab.options.search.is_some()) {
            lifecycle::Scope::Directory => SearchScope::Directory,
            lifecycle::Scope::Subtree => SearchScope::Subtree,
            lifecycle::Scope::Global => SearchScope::Global,
        };
        if scope == tab.search_scope { return; }
        let tab = &mut self.tabs[index];
        tab.search_scope = scope;
        tab.search_draft = None;
        record(serde_json::json!({"event":"folder_search_default_restored","session":tab.session.id}));
    }
    pub(super) fn effective_search_scope(&self, cx: &App) -> SearchScope {
        let accepted = match self.tabs[self.active].search_scope {
            SearchScope::Directory => lifecycle::Scope::Directory,
            SearchScope::Subtree => lifecycle::Scope::Subtree,
            SearchScope::Global => lifecycle::Scope::Global,
        };
        let panel = self.active_search_panel(cx);
        match lifecycle::effective_scope(!self.is_primary, &panel.read(cx).draft.scope_id, accepted) {
            lifecycle::Scope::Directory => SearchScope::Directory,
            lifecycle::Scope::Subtree => SearchScope::Subtree,
            lifecycle::Scope::Global => SearchScope::Global,
        }
    }
    pub(super) fn search_requires_index_ordering(saved: &SavedSearch, prefs: &fm_settings::search_preferences::SearchPreferences) -> bool {
        saved.sort.column == SortColumn::Tags || prefs.ranking.secondary_sort.as_deref() == Some("tags")
    }
    pub(super) fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.clear_search_at(self.active, cx);
    }
    fn clear_search_at(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.is_primary || self.tabs[index].kind != TabKind::Directory { return; }
        if index == self.active { self.suspend_view_thumbnails(cx); }
        let folder_scope = self.default_folder_search_scope(cx);
        if index == self.active {
            self.reset_folder_filter_for_clear(cx);
        }
        let t = &mut self.tabs[index];
        let previous_scope = t.search_scope;
        t.task.cancel();
        t.query_generation = t.session.begin(Lane::Query).0.generation;
        t.session.begin(Lane::Preview);
        t.options.query = None;
        t.options.search = None;
        t.options.query_subtree = false;
        t.options.query_case = false;
        t.options.query_path = false;
        t.options.query_regex = false;
        t.options.query_extended = false;
        t.options.query_offset = 0;
        t.search_scope = folder_scope;
        t.search_draft = None;
        t.directory_ticket = None;
        t.view = None;
        t.cache.clear();
        t.pending_pages.clear();
        t.primary = None;
        t.panes.inspector_entry = None;
        t.anchor = None;
        t.keep_anchor = false;
        t.total = 0;
        t.offset = 0;
        t.top = 0;
        t.top_row = None;
        t.fractional_offset = 0.;
        t.scroll.0.borrow().base_handle.set_offset(point(px(0.), px(0.)));
        t.preview.clear();
        crate::preview_images::replace(&mut t.image, None, cx);
        let media = t.media.take();
        t.view_reference = None;
        t.memory_pending = None;
        t.memory_seen = None;
        t.memory_loaded = true;
        t.scroll_restore = None;
        t.memory_notice.clear();
        t.defer_restored_media = false;
        t.index_notice.clear();
        record(serde_json::json!({"event":"search_returned_to_directory","session":t.session.id,
            "previous_scope":format!("{previous_scope:?}"),"query_generation":t.query_generation}));
        if let Some(media) = media { media.update(cx, |media, cx| media.deactivate(cx)); }
        self.advanced_search = false;
        self.tree_tools = false;
        // Open routes the session back to the directory actor and closes its old
        // index panel. A new directory ticket rejects queued search responses.
        self.reload(index, cx);
        if index == self.active { self.update_path(cx); }
        cx.notify();
    }
    pub(super) fn cancel_search_only(&mut self, cx: &mut Context<Self>) {
        if self.is_primary && self.tabs[self.active].keep_listing_on_escape() { return; }
        self.stop_search_for_edit("cancel",cx);
    }
    pub(super) fn stop_search_for_edit(&mut self, reason: &'static str, cx: &mut Context<Self>) {
        self.trace_search_stop(self.active, reason);
        if !self.is_primary {self.quick_folder.cancel_intents();}
        let t = &mut self.tabs[self.active];
        t.task.cancel();
        t.session.cancel(Lane::Query);
        t.session.cancel(Lane::Directory);
        t.session.state = LoadState::Cancelled;
        cx.notify();
    }
    pub(super) fn trace_search_stop(&self, index: usize, reason: &'static str) {
        if !record_enabled() { return; }
        let tab=&self.tabs[index];
        record(serde_json::json!({"event":if reason=="draft_changed" {"folder_filter_edited"} else {"folder_search_cancelled"},
            "session":tab.session.id,"scope":format!("{:?}",tab.search_scope),
            "previous_generation":tab.query_generation,"reason":reason,
            "ticket":tab.directory_ticket,"rows":tab.view.as_ref().map(|v|v.rows)}));
    }
    pub(super) fn trace_search_request(&self, index: usize, saved: &SavedSearch) {
        if !record_enabled() { return; }
        let tab=&self.tabs[index];
        let conditions=&saved.query.conditions;
        record(serde_json::json!({"event":"folder_filter_requested","session":tab.session.id,
            "generation":tab.query_generation,"scope":saved.scope_id,"query_chars":saved.query.text.chars().count(),
            "extensions":conditions.extensions.split(';').filter(|s|!s.is_empty()).count(),
            "category":saved.category_id!="All","size":!conditions.size.is_empty(),"date":!conditions.modified.is_empty(),
            "selected":tab.view.as_ref().map(|v|v.selected)}));
    }
    pub(super) fn stash_search_draft(&mut self, cx: &mut Context<Self>) {
        if self.tabs[self.active].kind == TabKind::Directory {
            self.tabs[self.active].search_draft = Some(self.search_panel.read(cx).persisted_draft(cx));
        }
    }
    pub(super) fn restore_search_draft(&mut self, cx: &mut Context<Self>) {
        if self.tabs[self.active].kind != TabKind::Directory {
            return;
        }
        let t = &self.tabs[self.active];
        let prefs = self.preferences.read(cx).prefs.search.clone();
        let saved = t.search_draft.clone().unwrap_or_else(|| {
            let detail = t.options.search.clone();
            let flags = if t.options.query.is_none() && detail.is_none() {
                prefs.default_matching.flags()
            } else {
                fm_query::syntax::Flags {
                    match_case: t.options.query_case,
                    match_path: t.options.query_path,
                    regex: t.options.query_regex,
                    extended: t.options.query_extended,
                }
            };
            SavedSearch {
                query: SearchQuery {
                    text: t.options.query.clone().unwrap_or_default(),
                    flags,
                    conditions: detail
                        .as_ref()
                        .map(|s| Conditions {
                            folder: s.conditions.folder.clone(),
                            extensions: s.conditions.extensions.clone(),
                            size: s.conditions.size.clone(),
                            modified: s.conditions.modified.clone(),
                        })
                        .unwrap_or_default(),
                },
                category_id: detail
                    .as_ref()
                    .map(|s| s.category.id.clone())
                    .unwrap_or_else(|| "All".into()),
                sort: detail
                    .as_ref()
                    .map(|s| SearchSort {
                        column: SortColumn::from_id(&s.sort).unwrap_or_default(),
                        descending: s.descending,
                    })
                    .unwrap_or_else(|| {
                        if self.is_primary && t.search_scope != SearchScope::Global {
                            crate::directory_sort::folder_order(&t.options)
                        } else {
                            prefs.sort_value().unwrap_or_default()
                        }
                    }),
                scope_id: match t.search_scope {
                    SearchScope::Directory => "directory",
                    SearchScope::Subtree => "subtree",
                    SearchScope::Global => "global",
                }
                .into(),
                directory: t.session.directory.to_string_lossy().into(),
            }
        });
        // The editor is shared by the whole window. Only its original tab and
        // directory may keep the live filter transaction (even for identical paths).
        if self.search_panel.read(cx).is_folder_filter()
            && !self.search_panel.read(cx).preserves_folder_editor(t.session.id, &t.session.directory)
        {
            self.approved_chrome.filter.detach_editor();
            self.search_panel.update(cx, |panel, cx| panel.end_folder_filter(cx));
        }
        self.search_panel.update(cx, |panel, cx| {
            let _ = panel.preferences(&prefs, cx);
            panel.restore(search_ui::quick_scope::normalize(!self.is_primary, saved), cx);
        });
    }
    pub(super) fn submit_search_panel(&mut self, cx: &mut Context<Self>) {
        if self.tabs[self.active].kind == TabKind::Search {
            if let Some(body) = self.body_results(cx) {
                body.update(cx, |view,cx| view.submit_visible(cx));
            } else {
                self.active_search_panel(cx)
                .update(cx, |panel, cx| panel.submit(cx));
            }
            return;
        }
        let flags = self.tabs[self.active].options.clone();
        self.search_panel.update(cx, |panel, _| {
            if !self.advanced_search && (!panel.is_active() || panel.folder_preview_session().is_some()) {
                panel.draft.query.flags = fm_query::syntax::Flags {
                    match_case: flags.query_case,
                    match_path: flags.query_path,
                    regex: flags.query_regex,
                    extended: flags.query_extended,
                };
            }
        });
        // Enter/Search bypasses a pending preview and records the final keyword.
        self.search_panel.update(cx, |panel, cx| panel.submit(cx));
    }
    pub(super) fn submit_structured_search(&mut self, saved: SavedSearch, cx: &mut Context<Self>) {
        self.submit_search_request(saved, true, cx);
    }

    pub(super) fn submit_search_request(&mut self, saved: SavedSearch, remember: bool, cx: &mut Context<Self>) {
        let saved = search_ui::quick_scope::normalize(!self.is_primary, saved);
        if !self.is_primary || (saved.scope_id != "global" && !self.listing_filter_active(cx)) {
            self.trace_search_request(self.active, &saved);
        }
        // The main folder search box is a directory-name filter unless the user
        // supplies advanced conditions. Global ranking preferences are not an
        // explicit request to change that folder filter's matching or ordering.
        let plain_folder_filter = self.is_primary
            && !self.advanced_search
            && self.tabs[self.active].kind == TabKind::Directory
            && matches!(saved.scope_id.as_str(), "directory" | "subtree")
            && !saved.query.has_conditions()
            && saved.category_id == "All"
            && !saved.query.flags.match_case && !saved.query.flags.match_path
            && !saved.query.flags.regex && !saved.query.flags.extended
            && path_key(std::path::Path::new(&saved.directory))
                == path_key(&self.tabs[self.active].session.directory);
        let prefs = self.preferences.read(cx).prefs.search.clone();
        let prepared = match crate::host_search_page::PreparedQuery::new(&saved, &prefs) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.operation_error(error, cx);
                return;
            }
        };
        if lifecycle::returns_to_directory(
            self.is_primary && self.tabs[self.active].kind == TabKind::Directory,
            self.tabs[self.active].options.query.is_some(),
            &saved.query.text,
            saved.query.has_conditions() || saved.category_id != "All",
            !plain_folder_filter && Self::search_requires_index_ordering(&saved, &prefs),
            saved.scope_id == "global" && self.tabs[self.active].search_scope != SearchScope::Global,
        ) && path_key(std::path::Path::new(&saved.directory))
            == path_key(&self.tabs[self.active].session.directory) {
            self.clear_search(cx);
            return;
        }
        if self.is_primary
            && self.tabs[self.active].kind == TabKind::Directory
            && saved.scope_id == "global"
        {
            let source = self.tabs[self.active].session.id;
            self.open_search_page(search_ui::PageOpenRequest::Query(saved), cx);
            // Keep the source draft if page creation/focus fails (e.g. tab limit).
            // On success the request belongs to the dedicated page. Returning
            // to this folder reconstructs its editor from the accepted actor.
            if self.tabs[self.active].kind == TabKind::Search
                && self.tabs[self.active].session.id != source {
                if let Some(index) = self.tabs.iter().position(|tab| tab.session.id == source) {
                    if self.tabs[index].search_scope == SearchScope::Global {
                        self.clear_search_at(index, cx);
                    } else {
                        if self.tabs[index].options.query.is_none() && self.tabs[index].options.search.is_none() {
                            self.tabs[index].search_scope = self.default_folder_search_scope(cx);
                        }
                        self.tabs[index].search_draft = None;
                    }
                }
            }
            return;
        }
        if search_ui::quick_scope::idle(!self.is_primary, &saved) {
            self.quick_folder.reset();
            // Clearing Quick returns to idle instead of enumerating the whole global index.
            self.suspend_view_thumbnails(cx);
            let t = &mut self.tabs[self.active];
            let session = t.session.id;
            let had_query = t.directory_ticket.is_some();
            t.task.cancel();
            t.session.begin(Lane::Directory); // reject in-flight results from the old query
            t.query_generation = t.session.begin(Lane::Query).0.generation;
            t.session.begin(Lane::Preview);
            t.session.state = LoadState::Empty;
            t.directory_ticket = None;
            t.view = None;
            t.cache.clear();
            t.pending_pages.clear();
            t.primary = None;
            t.preview.clear();
            crate::preview_images::replace(&mut t.image, None, cx);
            t.media = None;
            t.total = 0;
            t.offset = 0;
            t.options.query = None;
            t.options.search = None;
            t.search_scope = SearchScope::Global;
            t.search_draft = Some(saved.clone());
            if had_query {
                if let Err(error) = self.directories.client.send(DirectoryCommand::Close(session)) {
                    self.operation_error(error, cx);
                }
            }
            self.search_panel.update(cx, |panel, cx| {
                panel.busy(false, cx);
                panel.accepted(saved, cx);
            });
            cx.notify();
            return;
        }
        let neutral = plain_folder_filter || prepared.neutral_directory(&saved);
        let requested = match prepared.scope {
            fm_settings::SearchScope::Directory => SearchScope::Directory,
            fm_settings::SearchScope::Subtree => SearchScope::Subtree,
            fm_settings::SearchScope::Global => SearchScope::Global,
        };
        if !self.is_primary && requested == SearchScope::Global {
            let tab=&mut self.tabs[self.active];
            prepared.release_global_context_root(&mut tab.root_file, &mut tab.navigation_expected);
            // A previous failed directory restore cannot force a global request through Refresh.
            tab.unavailable=false;
            tab.sleeping=false;
            tab.pending_directory_startup=None;
        }
        let snapshot = prepared.snapshot;
        let requested_directory = PathBuf::from(&saved.directory);
        if requested != SearchScope::Global
            && requested_directory != self.tabs[self.active].session.directory
        {
            let Some(mut point) = self.saved_tab(self.active) else {
                return;
            };
            point.directory = SavedRoot {
                id: None,
                path: requested_directory.clone(),
            };
            point.scope = match requested {
                SearchScope::Directory => fm_settings::SearchScope::Directory,
                SearchScope::Subtree => fm_settings::SearchScope::Subtree,
                SearchScope::Global => fm_settings::SearchScope::Global,
            };
            point.options.query = Some(saved.query.text.clone());
            point.options.query_case = saved.query.flags.match_case;
            point.options.query_path = saved.query.flags.match_path;
            point.options.query_regex = saved.query.flags.regex;
            point.options.query_extended = saved.query.flags.extended;
            point.options.search = (!neutral).then_some(snapshot);
            self.navigate_configured(self.active, requested_directory, Some(point), true, cx);
            self.tabs[self.active].search_draft = Some(saved.clone());
            self.update_path(cx);
        } else {
            let t = &mut self.tabs[self.active];
            t.options.query_case = saved.query.flags.match_case;
            t.options.query_path = saved.query.flags.match_path;
            t.options.query_regex = saved.query.flags.regex;
            t.options.query_extended = saved.query.flags.extended;
            if self.is_primary && t.kind == TabKind::Directory && requested != SearchScope::Global {
                t.options.sort = SortKey::from_id(&snapshot.sort).unwrap_or(t.options.sort);
                t.options.descending = snapshot.descending;
            }
            t.options.search = (!neutral).then_some(snapshot);
            if requested == SearchScope::Global {
                t.options.grouping = fm_contracts::EntryGrouping::Mixed;
            }
            t.search_scope = requested;
            t.search_draft = Some(saved.clone());
            self.query_input.update(cx, |input, cx| {
                // Reissuing the same query (including on Quick reopen) retains the
                // editor selection so the next keystroke can replace that query.
                if input.buffer.text != saved.query.text {
                    input.buffer.text = saved.query.text.clone();
                    let end = input.buffer.text.len();
                    input.buffer.selection = end..end;
                    input.buffer.anchor = end;
                    cx.notify();
                }
            });
            self.search(0, cx);
        }
        if !matches!(self.tabs[self.active].session.state, LoadState::Failed(_)) {
            self.search_panel
                .update(cx, |panel, cx| panel.accepted(saved.clone(), cx));
            if remember || !self.is_primary {
                self.remember_search(&saved, remember, cx);
            }
        }
    }

    pub(super) fn remember_search(&mut self, saved: &SavedSearch, remember: bool, cx: &mut Context<Self>) {
        let current = &self.preferences.read(cx).prefs.search;
        let sort = saved.sort.column.id();
        if !remember && current.sort == sort && current.descending == saved.sort.descending {
            return;
        }
        let mut next_preferences = current.clone();
        next_preferences.sort = sort.into();
        next_preferences.descending = saved.sort.descending;
        if remember {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default().as_millis().min(u64::MAX as u128) as u64;
            if let Err(e) = next_preferences.record(saved.clone(), now) {
                self.operation_error(e, cx);
                return;
            }
        }
        self.preferences.update(cx, |state, cx| state.change(|p| p.search = next_preferences, cx));
    }
}
