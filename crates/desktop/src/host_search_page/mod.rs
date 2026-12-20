//! Dedicated search adapters over workspace-owned tabs and the existing directory/index actor.
mod query;
mod routing;
use crate::*;
use fm_query::suggestions::SavedSearch;
use fm_settings::search_preferences::SearchPreferences;
pub(crate) use query::{PreparedQuery, result_ranking};
use search_ui::{
    PageOpenPlan, PageOpenRequest, PageStatus, ResultIdentity, SearchPage, SearchPageAction,
    SearchPageEvent,
};

/// Window-local UI binding, not another tab/window registry or result cache.
pub(crate) struct SearchBinding {
    pub editor: Entity<SearchPage>,
    subscription: Option<Subscription>,
    recorded_generation: Option<u64>,
    pub(super) retaining_order: bool,
}
/// Portable UI state. Workspace transfers Session/options/cache/selection/scroll separately.
#[derive(Clone)]
pub(crate) struct RehostSnapshot {
    pub session: u64,
    draft: SavedSearch,
    accepted: Option<(ResultIdentity, SavedSearch)>,
    query_buffer: TextBuffer,
    column_order: Option<fm_query::ordering::SearchSort>,
    #[cfg(feature="experimental-compact-index")]
    admission_error: Option<String>,
    recorded_generation: Option<u64>,
}
impl SearchBinding {
    fn new(
        session: u64,
        saved: SavedSearch,
        theme: Entity<ThemeSnapshot>,
        prefs: &SearchPreferences,
        commands: Option<search_ui::FilterCommands>,
        cx: &mut Context<Browser>,
    ) -> Result<Self, String> {
        let editor = cx.new(|cx| SearchPage::new(session, saved, theme, cx));
        editor.update(cx, |page, cx| page.preferences(prefs, commands, cx))?;
        let subscription = cx.subscribe(&editor, |host, _, event: &SearchPageEvent, cx| {
            host.search_page_event(event.clone(), cx);
        });
        editor.update(cx, |page, cx| page.set_active(false, cx));
        Ok(Self {
            editor,
            subscription: Some(subscription),
            recorded_generation: None,
            retaining_order: false,
        })
    }
    pub fn prepare_rehost(&self, cx: &App) -> Result<RehostSnapshot, String> {
        let page = self.editor.read(cx);
        let panel = page.panel();
        if !panel.read(cx).can_rehost(cx) {
            return Err(fm_settings::localization::tr("请先完成搜索输入或关闭筛选弹层，再移动标签").into());
        }
        Ok(RehostSnapshot {
            session: page.session(),
            draft: panel.read(cx).persisted_draft(cx),
            accepted: page.accepted_query(cx),
            query_buffer: page.query().read(cx).buffer.clone(),
            #[cfg(feature="experimental-compact-index")]
            admission_error: page.admission_error_value(),
            recorded_generation: self.recorded_generation,
            column_order: panel.read(cx).page_order(),
        })
    }
    /// Call only when workspace ownership moves; the old window cannot keep receiving events.
    pub fn detach_owner(&mut self) {
        self.subscription = None;
    }
}
fn actor_scope(scope: fm_settings::SearchScope) -> SearchScope {
    match scope {
        fm_settings::SearchScope::Directory => SearchScope::Directory,
        fm_settings::SearchScope::Subtree => SearchScope::Subtree,
        fm_settings::SearchScope::Global => SearchScope::Global,
    }
}
pub(super) fn status(tab: &Tab) -> PageStatus<'_> {
    PageStatus {
        session: tab.session.id,
        query_generation: tab.query_generation,
        ticket: tab.directory_ticket,
        state: &tab.session.state,
        view: tab.view.as_ref(),
        offset: tab.offset,
    }
}
/// A draft edit retires delivery lanes but retains the displayed accepted projection.
/// Explicit sorting may restart that projection; replacement queries must still fail identity checks.
fn search_sort_source_current(tab: &Tab, source: ResultIdentity) -> bool {
    tab.session.id == source.ticket.session
        && tab.directory_ticket == Some(source.ticket)
        && tab.view.as_ref().is_some_and(|view| source.matches(view, tab.query_generation))
        && (tab.session.accepts(source.ticket)
            || (tab.kind == TabKind::Search && matches!(tab.session.state, LoadState::Cancelled)))
}
impl Browser {
    fn search_target(&self, session: u64, cx: &App) -> Option<usize> {
        routing::target_index(
            self.tabs.iter().map(|tab| routing::Target {
                session: tab.session.id,
                search: tab.kind == TabKind::Search,
                editor_session: tab
                    .search_page
                    .as_ref()
                    .map(|binding| binding.editor.read(cx).session()),
            }),
            session,
        )
    }
    pub(super) fn active_search_panel(&self, cx: &App) -> Entity<search_ui::SearchPanel> {
        self.tabs[self.active]
            .search_page
            .as_ref()
            .filter(|_| self.tabs[self.active].kind == TabKind::Search)
            .map(|binding| binding.editor.read(cx).panel())
            .unwrap_or_else(|| self.search_panel.clone())
    }
    pub(super) fn before_page_activation(&mut self, cx: &mut Context<Self>) {
        self.cancel_home_open(cx);
        if let Some(page) = self.active_settings_presentation().filter(|page| page.read(cx).wallpaper_editor.is_some()) {
            self.finish_wallpaper_edit(&page, false, cx);
        }
        self.cancel_deferred_clicked_open(cx);
        self.index_management.cancel_cold_reconciliation();
        self.flush_memory_anchors(cx);
        self.close_tag_page(cx);
        self.suspend_operation_details(cx);
        self.close_chrome_menu();
        self.close_file_context(cx);
        self.close_settings_skin_editors(cx);
        self.suspend_view_thumbnails(cx);
        if let Some(binding) = self.tabs[self.active].search_page.as_ref() {
            binding
                .editor
                .update(cx, |page, cx| page.set_active(false, cx));
        }
    }
    pub(super) fn after_page_activation(&mut self, cx: &mut Context<Self>) {
        self.after_page_activation_with_focus(true, cx);
    }
    pub(super) fn after_page_activation_with_focus(&mut self, focus_page: bool, cx: &mut Context<Self>) {
        // Activation cannot reopen a file-history popup from the source page.
        if self.tabs[self.active].kind == TabKind::Search { self.suspend_operation_details(cx); }
        self.resume_search_editor_host(focus_page, cx);
    }
    /// A source panel may resume its remaining page without stealing the destination's focus.
    pub(crate) fn resume_search_editor_host(&mut self, focus: bool, cx: &mut Context<Self>) {
        if let Some(binding) = self.tabs[self.active].search_page.as_ref() {
            binding.editor.update(cx, |page, cx| {
                page.set_active(true, cx);
                if focus {
                    page.request_query_focus(cx);
                }
            });
        }
    }
    /// Restore the accepted query through the existing owner factory/binding.
    /// Directory history remains a directory; only an explicit persisted page kind reaches here.
    pub(crate) fn restore_search_page_binding(&mut self,index:usize,saved:&fm_settings::SavedTab,cx:&mut Context<Self>)->Result<(),String> {
        let search=query::restored_search(saved)?;
        let prefs=self.preferences.read(cx).prefs.search.clone();
        let commands=self.search_panel.read(cx).filter_commands();
        let binding=SearchBinding::new(self.tabs[index].session.id,search.clone(),self.theme.clone(),&prefs,commands,cx)?;
        self.tabs[index].search_page=Some(binding);
        self.tabs[index].search_draft=Some(search.clone());
        let prepared=PreparedQuery::new(&search,&prefs)?;
        let tab=&mut self.tabs[index];
        prepared.release_global_context_root(&mut tab.root_file, &mut tab.navigation_expected);
        if search.scope_id=="global" {tab.unavailable=false;}
        record(serde_json::json!({"event":"search_page_restored","session":self.tabs[index].session.id,"scope":search.scope_id,"sort":search.sort.column.id()}));
        Ok(())
    }
    pub(crate) fn indexed_body_visibility(&self, cx: &App) -> search_ui::body_ui::IndexedVisibility {
        let preferences = &self.preferences.read(cx).prefs;
        search_ui::body_ui::IndexedVisibility {
            hidden: preferences.search.hidden.iter().copied().collect(),
            show_hidden: preferences.view.show_hidden,
            directory: self.tabs[self.active].options.index_directory.clone(),
        }
    }
    pub(super) fn open_global_search_page(&mut self, cx: &mut Context<Self>) {
        let directory = self.tabs[self.active].session.directory.to_string_lossy().into_owned();
        if crate::workspace_host::route_outer_page(self, cx, move |owner, cx| {
            owner.open_search_page(PageOpenRequest::Global { directory }, cx);
        }) {
            return;
        }
        self.open_search_page(
            PageOpenRequest::Global {
                directory: self.tabs[self.active].session.directory.to_string_lossy().into_owned(),
            },
            cx,
        );
    }
    pub(crate) fn open_global_search_pane(&mut self, directory: &std::path::Path, cx: &mut Context<Self>) -> bool {
        self.open_search_page_with_body(
            PageOpenRequest::Global { directory: directory.to_string_lossy().into_owned() },
            None, None, cx,
        ).is_some()
    }
    pub(super) fn open_search_page(&mut self, request: PageOpenRequest, cx: &mut Context<Self>) {
        self.open_search_page_with_body(request, None, None, cx);
    }
    pub(crate) fn open_search_pane(&mut self, saved: &fm_settings::SavedTab, cx: &mut Context<Self>) -> bool {
        let mut saved = saved.clone();
        saved.page_kind = fm_settings::SavedPageKind::Search;
        let request = query::restored_search(&saved).ok().filter(|search| !search.query.text.trim().is_empty())
            .map(PageOpenRequest::Query).unwrap_or_else(|| PageOpenRequest::Global {
                directory: saved.directory.path.to_string_lossy().into_owned(),
            });
        self.open_search_page_with_body(request, None, saved.options.index_directory, cx).is_some()
    }
    pub(crate) fn open_document_search_entry(&mut self,root:Option<PathBuf>,term:String,cx:&mut Context<Self>){
        let captured=root.clone();let seed=term.clone();
        if crate::workspace_host::route_outer_page(self,cx,move|outer,cx|outer.open_document_search_entry(captured,seed,cx)){return;}
        let directory=root.as_deref().map(|p|p.to_string_lossy().into_owned()).unwrap_or_default();
        self.open_search_page_with_body(PageOpenRequest::Global{directory}, Some((root,term)), None, cx);
    }
    pub(crate) fn open_search_page_with_body(&mut self, request: PageOpenRequest,
        body: Option<(Option<PathBuf>, String)>, index_directory: Option<fm_contracts::IndexDirectoryScope>,
        cx: &mut Context<Self>) -> Option<u64> {
        if !self.is_primary {
            if let Some(handle) = app_lifecycle::primary_window(cx) {
                return handle.update(cx, move |host, window, cx| {
                    let result = host.open_search_page_with_body(request, body, index_directory, cx);
                    if result.is_some() { window.activate_window(); }
                    result
                }).ok().flatten();
            } else {
                self.operation_error(fm_settings::localization::tr("主窗口不可用，未打开搜索页").into(), cx);
            }
            return None;
        }
        let order =
            std::iter::once(self.active).chain((0..self.tabs.len()).filter(|i| *i != self.active));
        let candidates = order
            .filter_map(|i| {
                if self.tabs[i].options.index_directory != index_directory { return None; }
                self.tabs[i].search_page
                    .as_ref()
                    .map(|binding| binding.editor.read(cx).candidate(status(&self.tabs[i]), cx))
            })
            .collect::<Vec<_>>();
        let plan = match search_ui::plan_page_open(&request, &candidates) {
            Ok(plan) => plan,
            Err(error) => {
                self.operation_error(fm_settings::localization::validation_error(&error), cx);
                return None;
            }
        };
        let (owner, submit) = match plan {
            PageOpenPlan::Focus { session } => (session, false),
            PageOpenPlan::Create { mut search, submit } => {
                let prefs = self.preferences.read(cx).prefs.search.clone();
                if !submit {
                    search.query.flags = prefs.default_matching.flags();
                    search.sort = match prefs.sort_value() {
                        Ok(sort) => sort,
                        Err(error) => {
                            self.operation_error(fm_settings::localization::validation_error(&error), cx);
                            return None;
                        }
                    };
                }
                let prepared = match PreparedQuery::new(&search, &prefs) {
                    Ok(value) => value,
                    Err(error) => {
                        self.operation_error(fm_settings::localization::validation_error(&error), cx);
                        return None;
                    }
                };
                let path = if search.directory.is_empty() {
                    self.root.clone()
                } else {
                    PathBuf::from(&search.directory)
                };
                // The existing/workspace factory is the only creator of tab/session records.
                let mut record = prepared.new_page_record(&search, path, &self.preferences.read(cx).prefs);
                record.options.index_directory = index_directory;
                let owner = match self.create_search_tab_host(&record, cx) {
                    Ok(owner) => owner,
                    Err(error) => {
                        self.operation_error(fm_settings::localization::validation_error(&error), cx);
                        return None;
                    }
                };
                let commands = self.search_panel.read(cx).filter_commands();
                let binding = match SearchBinding::new(
                    owner,
                    search.clone(),
                    self.theme.clone(),
                    &prefs,
                    commands,
                    cx,
                ) {
                    Ok(binding) => binding,
                    Err(error) => {
                        self.discard_unstarted_search_tab_host(owner, cx);
                        self.operation_error(fm_settings::localization::validation_error(&error), cx);
                        return None;
                    }
                };
                let index = self
                    .tabs
                    .iter()
                    .position(|tab| tab.session.id == owner)
                    .expect("factory returns an installed session");
                let tab = &mut self.tabs[index];
                tab.search_scope = actor_scope(prepared.scope);
                tab.search_draft = Some(search.clone());
                tab.options = prepared.page_options(&search, &tab.options);
                tab.search_page = Some(binding);
                (owner, submit)
            }
        };
        if !self.activate_page_host(owner, cx) {
            return None;
        }
        if let Some(index) = self.search_target(owner, cx) {
            let page = self.tabs[index]
                .search_page
                .as_ref()
                .unwrap()
                .editor
                .clone();
            let host=cx.weak_entity();
            let visibility = self.indexed_body_visibility(cx);
            page.update(cx, |page, cx| {
                if let Some((root,term))=body {
                    page.body_host=Some(host);
                    if let Some(root) = root { page.start_body_entry(Some(root),term,cx); }
                    else { page.choose_indexed_body(visibility,
                        fm_settings::search_preferences::GlobalSearchMode::Both,Some(term),cx); }
                    return;
                }
                if submit {
                    page.submit(cx);
                }
                // Submission closes transient editors and clears their pending
                // focus. Focus this owner only after that lifecycle completes.
                page.request_query_focus(cx);
            });
        }
        Some(owner)
    }
    pub(crate) fn clear_search_index_directory(&mut self, cx: &mut Context<Self>) {
        let index = self.active;
        if self.tabs[index].options.index_directory.take().is_none() { return; }
        if let Some(binding) = &self.tabs[index].search_page {
            let editor = binding.editor.clone();
            let body = editor.read(cx).body_view();
            if let Some(view) = body.filter(|view| view.read(cx).is_indexed()) {
                let mode = view.read(cx).mode();
                let visibility = self.indexed_body_visibility(cx);
                editor.update(cx, |page, cx| page.choose_indexed_body(visibility, mode, None, cx));
                return;
            }
        }
        if let Some(search) = self.tabs[index].search_draft.clone() { self.submit_search_page_at(index, search, cx); }
    }
    pub(super) fn search_page_event(&mut self, event: SearchPageEvent, cx: &mut Context<Self>) {
        let Some(index) = self.search_target(event.session, cx) else {
            return;
        };
        match &event.action {
            SearchPageAction::Search(search_ui::SearchEvent::Cancel)
                if self.tabs[index].keep_listing_on_escape() => return,
            SearchPageAction::Search(search_ui::SearchEvent::Edited) => self.trace_search_stop(index,"draft_changed"),
            SearchPageAction::Search(search_ui::SearchEvent::Cancel) => self.trace_search_stop(index,"cancel"),
            _ => {}
        }
        #[cfg(feature="experimental-compact-index")]
        if self.experimental_active(cx) {
            match &event.action {
                SearchPageAction::Search(search_ui::SearchEvent::Edited) => { cx.notify(); return; }
                SearchPageAction::Search(search_ui::SearchEvent::Cancel) => {
                    self.experimental_cancel_search_page(index, cx); return;
                }
                _ => {}
            }
        }
        match event.action {
            SearchPageAction::Search(search_ui::SearchEvent::Submit(saved) | search_ui::SearchEvent::Preview(saved)) => {
                self.submit_search_page_at(index, saved, cx)
            }
            SearchPageAction::Search(search_ui::SearchEvent::Sort(saved)) => {
                self.submit_search_sort(index, saved, cx);
            }
            SearchPageAction::Search(search_ui::SearchEvent::Cancel | search_ui::SearchEvent::Edited) => {
                let saved = self.tabs[index].search_page.as_ref().unwrap().editor.read(cx).panel().read(cx).snapshot(cx);
                if search_ui::quick_scope::idle(true, &saved) {
                    self.submit_search_page_at(index, saved, cx);
                    return;
                }
                let tab = &mut self.tabs[index];
                tab.task.cancel();
                tab.session.cancel(Lane::Query);
                // Directory mailbox replies may already be queued when the worker is cancelled.
                tab.session.cancel(Lane::Directory);
                tab.session.state = LoadState::Cancelled;
                cx.notify();
            }
            SearchPageAction::Search(search_ui::SearchEvent::ClearHistory) => {
                self.preferences.update(cx, |state, cx| {
                    state.change(|p| p.search.clear_history(), cx);
                })
            }
            SearchPageAction::Page { source, offset } => {
                let tab = &self.tabs[index];
                if !tab.session.accepts(source.ticket)
                    || !routing::accepts_page(status(tab), source, offset)
                {
                    return;
                }
                // Paging keeps the accepted DTO/options; it never reads a live editor or shared input.
                self.restart_search_page_at(index, offset, cx);
            }
        }
    }
    fn submit_search_page_at(&mut self, index: usize, saved: SavedSearch, cx: &mut Context<Self>) {
        self.trace_search_request(index, &saved);
        let prefs = self.preferences.read(cx).prefs.search.clone();
        let prepared = match PreparedQuery::new(&saved, &prefs) {
            Ok(value) => value,
            Err(error) => {
                record(serde_json::json!({"event":"folder_filter_rejected","session":self.tabs[index].session.id,
                    "scope":saved.scope_id,"reason":"validation"}));
                #[cfg(feature="experimental-compact-index")]
                if self.experimental_active(cx) {
                    self.experimental_search_page_error(index,Some(error),cx); return;
                }
                self.operation_error(fm_settings::localization::validation_error(&error), cx);
                return;
            }
        };
        #[cfg(feature="experimental-compact-index")]
        if self.experimental_active(cx) {
            self.experimental_submit_search_page(index, saved, prepared, cx); return;
        }
        let tab = &mut self.tabs[index];
        if !saved.directory.is_empty() && PathBuf::from(&saved.directory) != tab.session.directory {
            tab.session.directory = PathBuf::from(&saved.directory);
            tab.root_file = None;
            tab.navigation_expected = None;
        }
        tab.options = prepared.page_options(&saved, &tab.options);
        tab.search_scope = actor_scope(prepared.scope);
        prepared.release_global_context_root(&mut tab.root_file, &mut tab.navigation_expected);
        tab.search_draft = Some(saved);
        self.restart_search_page_at(index, 0, cx);
    }
    pub(super) fn restart_search_page_at(&mut self, index: usize, offset: usize, cx: &mut Context<Self>) {
        self.restart_search_page(index, offset, false, cx);
    }

    pub(super) fn restart_search_page_order(&mut self, index: usize, cx: &mut Context<Self>) {
        let keep_rows = self.tabs[index].search_scope == SearchScope::Global
            && fm_application::lertaro_query::can_reorder_full_filename_results();
        self.restart_search_page(index, 0, keep_rows, cx);
    }

    fn restart_search_page(&mut self, index: usize, offset: usize, keep_rows: bool, cx: &mut Context<Self>) {
        #[cfg(feature="experimental-compact-index")]
        if self.experimental_active(cx) {
            self.experimental_restart_search_page(index, offset, cx); return;
        }
        let tab = &mut self.tabs[index];
        let idle = tab.search_draft.as_ref().is_some_and(|saved| search_ui::quick_scope::idle(true, saved));
        let had_query = tab.directory_ticket.is_some();
        let keep_rows = keep_rows && !idle && had_query && tab.offset == 0
            && tab.view.as_ref().is_some_and(|view| view.rows > 0
                && matches!(view.state, LoadState::Complete | LoadState::Partial(_)));
        if let Some(binding) = &mut tab.search_page { binding.retaining_order = keep_rows; }
        let media = tab.media.take();
        tab.task.cancel();
        tab.session.begin(Lane::Preview);
        let (query, _) = tab.session.begin(Lane::Query);
        tab.query_generation = query.generation;
        tab.options.query_offset = offset;
        if !keep_rows {
            tab.view = None;
            tab.total = 0;
            tab.cache.clear();
            tab.top = 0;
            tab.top_row = None;
            tab.fractional_offset = 0.;
            tab.scroll.0.borrow().base_handle.set_offset(point(px(0.), px(0.)));
        }
        tab.pending_pages.clear();
        tab.primary = None;
        tab.anchor = None;
        tab.keep_anchor = false;
        tab.preview.clear();
        crate::preview_images::replace(&mut tab.image, None, cx);
        tab.directory_ticket = None;
        tab.unavailable = false;
        if let Some(media) = media {
            media.update(cx, |media, cx| media.deactivate(cx));
        }
        if idle {
            tab.session.begin(Lane::Directory); // reject queued old rows
            tab.session.state = LoadState::Unknown;
            tab.offset = 0;
            // An idle search still owns its captured, empty editor request.
            // Only its directory actor is stopped. Navigation preflight and restore use the request.
            let session = tab.session.id;
            if had_query {
                if let Err(error) = self.directories.client.send(DirectoryCommand::Close(session)) {
                    self.operation_error(error, cx);
                }
            }
            record(serde_json::json!({"event":"search_page_idle","session":session}));
            cx.notify();
            return;
        }
        self.reload(index, cx);
    }
    pub(super) fn confirm_search_page_view(&mut self, owner: u64, cx: &mut Context<Self>) {
        let Some(index) = self.search_target(owner, cx) else {
            return;
        };
        let tab = &self.tabs[index];
        let Some(view) = status(tab).bound_view(owner) else {
            return;
        };
        if !tab.session.accepts(view.ticket) {
            return;
        }
        let Some(saved) = tab.search_draft.clone() else {
            return;
        };
        let identity = ResultIdentity::from_view(view);
        let binding = tab.search_page.as_ref().unwrap();
        let editor = binding.editor.clone();
        let record_history = tab.options.query_offset == 0
            && binding.recorded_generation != Some(identity.query_generation);
        if !editor.update(cx, |page, cx| page.accepted(identity, saved.clone(), cx)) {
            return;
        }
        if record_history {
            self.tabs[index]
                .search_page
                .as_mut()
                .unwrap()
                .recorded_generation = Some(identity.query_generation);
            let mut prefs = self.preferences.read(cx).prefs.search.clone();
            prefs.sort = saved.sort.column.id().into();
            prefs.descending = saved.sort.descending;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .min(u64::MAX as u128) as u64;
            if let Err(error) = prefs.record(saved, now) {
                self.operation_error(fm_settings::localization::validation_error(&error), cx);
                return;
            }
            self.preferences
                .update(cx, |state, cx| state.change(|p| p.search = prefs, cx));
        }
    }
    pub(super) fn update_search_page_preferences(
        &mut self,
        prefs: &SearchPreferences,
        cx: &mut Context<Self>,
    ) {
        let commands = self.search_panel.read(cx).filter_commands();
        let editors = self
            .tabs
            .iter()
            .filter_map(|tab| {
                tab.search_page
                    .as_ref()
                    .map(|binding| binding.editor.clone())
            })
            .collect::<Vec<_>>();
        for editor in editors {
            if let Err(error) = editor.update(cx, |page, cx| page.preferences(prefs, commands, cx))
            {
                self.operation_error(fm_settings::localization::validation_error(&error), cx);
            }
        }
    }
    /// Preflight in the destination BEFORE mailbox ownership changes or a Tab is removed.
    /// The returned editor is inactive and subscribes only to the destination Browser.
    pub(crate) fn prepare_search_rehost_host(
        &self,
        snapshot: RehostSnapshot,
        cx: &mut Context<Self>,
    ) -> Result<SearchBinding, String> {
        let prefs = self.preferences.read(cx).prefs.search.clone();
        let commands = self.search_panel.read(cx).filter_commands();
        let mut binding = SearchBinding::new(
            snapshot.session,
            snapshot.draft,
            self.theme.clone(),
            &prefs,
            commands,
            cx,
        )?;
        binding.recorded_generation = snapshot.recorded_generation;
        binding.editor.update(cx, |page, cx| {
            #[cfg(feature="experimental-compact-index")]
            page.admission_error(snapshot.admission_error,cx);
            if let Some(order) = snapshot.column_order {
                page.panel().update(cx, |panel, _| panel.set_page_order(order));
            }
            if let Some((identity, saved)) = snapshot.accepted {
                page.accepted(identity, saved, cx);
            }
            page.query().update(cx, |input, cx| {
                input.buffer = snapshot.query_buffer;
                cx.notify();
            });
        });
        Ok(binding)
    }
    pub(super) fn search_status_details_button(&self,frame:&semantic::Frame,cx:&mut Context<Self>)->Option<AnyElement> {
        let tab=&self.tabs[self.active];
        let binding=tab.search_page.as_ref().filter(|_|tab.kind==TabKind::Search)?;
        SearchPage::details_button(&binding.editor,frame,status(tab),cx)
    }
    pub(super) fn mount_search_page_body(
        &mut self,
        body: AnyElement,
        frame: &semantic::Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tab = &self.tabs[self.active];
        let Some(binding) = tab
            .search_page
            .as_ref()
            .filter(|_| tab.kind == TabKind::Search)
        else {
            return body;
        };
        let owner=cx.weak_entity();binding.editor.update(cx,|p,_|p.body_host=Some(owner));
        let empty_header=self.render_search_empty_header(cx);
        let mut presentation = status(tab);
        if binding.retaining_order && let Some(view) = tab.view.as_ref() {
            presentation.ticket = Some(view.ticket);
            presentation.query_generation = view.query_generation;
            presentation.state = &view.state;
        }
        let recovery = self.empty_filter_recovery(cx);
        SearchPage::render_in_frame(&binding.editor, frame, body, empty_header, presentation, recovery, window, cx)
            .into_any_element()
    }
    /// Apply only ordering to the live actor options. The shared query Input is also the
    /// editor buffer, so the ordinary submit path would overwrite an unsubmitted draft.
    pub(super) fn submit_search_sort(&mut self, index: usize, saved: SavedSearch, cx: &mut Context<Self>) {
        if index != self.active { return; }
        let tab = &self.tabs[index];
        let Some(view) = tab.view.as_ref() else { return; };
        if !search_sort_source_current(tab, ResultIdentity::from_view(view)) { return; }
        let panel = self.active_search_panel(cx);
        let Some(mut accepted) = panel.read(cx).committed_search() else { return; };
        accepted.sort = saved.sort;
        if accepted != saved { return; }
        if tab.options.search.as_ref().is_some_and(|search| {
            search.sort == saved.sort.column.id() && search.descending == saved.sort.descending
        }) { return; }
        #[cfg(feature="experimental-compact-index")]
        if self.experimental_active(cx) && self.tabs[index].kind == TabKind::Search {
            let mut options=self.tabs[index].options.clone();
            let Some(search)=options.search.as_mut() else{return};
            search.sort=saved.sort.column.id().into(); search.descending=saved.sort.descending;
            options.query_offset=0;
            self.experimental_stage_search_page(index,saved,options,self.tabs[index].session.directory.clone(),self.tabs[index].search_scope,cx);
            return;
        }
        let Some(search) = self.tabs[index].options.search.as_mut() else { return; };
        search.sort = saved.sort.column.id().into();
        search.descending = saved.sort.descending;
        self.tabs[index].search_draft = Some(saved.clone());
        if self.tabs[index].kind == TabKind::Search {
            self.restart_search_page_order(index, cx);
        } else {
            panel.update(cx, |panel, cx| panel.accepted(saved, cx));
            self.apply_options(cx);
        }
    }
    pub(super) fn sort_search_header(
        &mut self,
        owner: u64,
        source: ResultIdentity,
        column: fm_query::ordering::SortColumn,
        descending: bool,
        cx: &mut Context<Self>,
    ) {
        let tab = &self.tabs[self.active];
        if tab.session.id != owner || !search_sort_source_current(tab, source)
        { return; }
        if let Some(index) = self.search_target(owner, cx) {
            if self.tabs[index].search_page.as_ref().unwrap().editor.read(cx)
                .accepted_query(cx).is_none_or(|(identity, _)| identity != source)
            { return; }
            self.tabs[index]
                .search_page
                .as_ref()
                .unwrap()
                .editor
                .read(cx)
                .panel()
                .update(cx, |panel, cx| {
                    panel.apply_header_sort(column, descending, cx)
                });
        } else if self.tabs[self.active].session.id == owner
            && self.tabs[self.active].kind == TabKind::Directory
        {
            self.search_panel.update(cx, |panel, cx| {
                panel.apply_header_sort(column, descending, cx)
            });
        }
    }
    /// A stable entry that Home and the sidebar can mount without owning a second registry.
    pub(super) fn search_page_launcher(
        &self,
        compact: bool,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme.read(cx).clone();
        let metrics = ui_style::Metrics::new(&theme);
        let spec = ui_catalog::CommandId::SearchPageOpen.spec();
        let focus = self.semantic_focus(55004, cx);
        let mouse_focus = focus.clone();
        let keyboard_focus = focus.clone();
        let hover_theme = theme.clone();
        let mut button = ui_style::sidebar_row(div(), &theme)
            .id("global-search-page-launcher")
            .min_w_0()
            .min_h(px(metrics.control_height))
            .track_focus(&focus)
            .tab_stop(true)
            .text_color(rgb(theme.text))
            .cursor_pointer()
            .hover(move |style| {
                style.bg(ui_style::role_surface(
                    &hover_theme,
                    ui_style::SurfaceRole::ControlHover,
                ))
            })
            .on_click(cx.listener(move |host, event: &ClickEvent, window, cx| {
                if event.is_keyboard() {
                    cx.stop_propagation();
                    return;
                }
                window.focus(&mouse_focus);
                host.open_global_search_page(cx);
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                if keyboard_focus.is_focused(window)
                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                {
                    if !event.is_held {
                        host.open_global_search_page(cx);
                    }
                    cx.stop_propagation();
                }
            }));
        button = button.child(ui_style::sidebar_content(
            div().children(spec.icon.map(|icon| ui_style::glyph(icon, metrics.command_icon_size, theme.text))),
            (!compact).then(|| spec.label.to_owned()), &theme));
        semantic::element(
            button,
            55004,
            1,
            fm_platform_windows::accessibility::Role::Button,
            spec.label,
            Some(semantic::Route::Button {
                key: "search-page-open",
                run: std::rc::Rc::new(|host, cx| host.open_global_search_page(cx)),
            }),
            Some(focus),
            frame,
        )
        .into_any_element()
    }
}

#[cfg(all(test,feature="experimental-compact-index"))]
mod experimental_query_tests;

#[cfg(all(test,feature="experimental-compact-index"))]
mod experimental_search_gpui_tests;
