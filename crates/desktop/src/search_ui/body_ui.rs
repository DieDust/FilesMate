use super::page::SearchPage;
use super::body_progress;
use crate::{
    Browser, body_content as body,
    input::{Input, Submitted},
    semantic, ui_style,
};
use fm_contracts::{
    CommandOrigin, SYSTEM_COMMAND_SCHEMA, SystemCommand, SystemRequest, ThemeSnapshot,
};
use fm_settings::search_preferences::GlobalSearchMode as Mode;
use gpui::{prelude::*, *};
use std::{collections::{HashMap, HashSet}, path::PathBuf, rc::Rc, sync::atomic::Ordering, time::{Duration, Instant}};

#[path="body_scroll.rs"]
pub(crate) mod body_scroll;
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct IndexedVisibility {
    pub hidden: HashSet<fm_contracts::FileId>,
    pub show_hidden: bool,
    pub directory: Option<fm_contracts::IndexDirectoryScope>,
}
impl IndexedVisibility {
    fn same_scope(&self, other: &Self) -> bool {
        self.show_hidden == other.show_hidden && self.hidden == other.hidden
            && body::indexed::same_directory_scope(self.directory.as_ref(), other.directory.as_ref())
    }
}
enum Scope {
    Folder { root: PathBuf, worker: body::Session },
    Indexed { visibility: IndexedVisibility, pending: Option<fm_contracts::Cancel> },
}

pub(crate) struct ContentView {
    page: WeakEntity<SearchPage>,
    owner: WeakEntity<Browser>,
    session_id: u64,
    scope: Scope,
    mode: Mode,
    query: Entity<Input>,
    pub(crate) scroll: body_scroll::BodyScroll,
    pub(crate) results_focus: FocusHandle,
    theme: Entity<ThemeSnapshot>,
    term: String,
    focus_once: bool,
    ticket: u64,
    body_accepted: bool,
    authority: Option<u64>,
    names_request: Option<fm_contracts::Cancel>,
    hits: Vec<body::Hit>,
    hit_positions: HashMap<fm_contracts::FileId, usize>,
    folder_names: Vec<body::Hit>,
    pub(crate) selection: crate::views::body_selection::Selection,
    status: String,
    _subscriptions: Vec<Subscription>,
    _events: Option<Task<()>>,
}
impl Drop for ContentView {
    fn drop(&mut self) {
        self.cancel_names();
        if let Scope::Indexed { pending: Some(cancel), .. } = &self.scope {
            cancel.cancel();
        }
    }
}
impl ContentView {
    pub(super) fn new(
        root: PathBuf,
        mode: Mode,
        page: WeakEntity<SearchPage>,
        owner: WeakEntity<Browser>,
        session_id: u64,
        theme: Entity<ThemeSnapshot>,
        cx: &mut Context<Self>,
    ) -> Self {
        let worker = body::Session::start(root.clone());
        Self::with_scope(Scope::Folder { root, worker }, mode, page, owner, session_id, theme, cx)
    }
    pub(super) fn new_indexed(
        visibility: IndexedVisibility,
        mode: Mode,
        page: WeakEntity<SearchPage>,
        owner: WeakEntity<Browser>,
        session_id: u64,
        theme: Entity<ThemeSnapshot>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_scope(Scope::Indexed { visibility, pending: None }, mode, page, owner, session_id, theme, cx)
    }
    fn with_scope(scope: Scope, mode: Mode, page: WeakEntity<SearchPage>, owner: WeakEntity<Browser>,
        session_id: u64, theme: Entity<ThemeSnapshot>, cx: &mut Context<Self>) -> Self {
        let indexed = matches!(&scope, Scope::Indexed { .. });
        let label = query_label(indexed, mode);
        let query = cx.new(|cx| {
            let mut input=Input::new(label, theme.clone(), cx);
            input.role=crate::input::InputRole::ChromeField;
            input.search_context_menu=true;
            input
        });
        let edit = cx.observe(&query, |s, q, cx| {
            if q.read(cx).buffer.marked.is_some() { return; }
            let term = q.read(cx).buffer.text.trim().to_string();
            if term != s.term {
                s.submit(term, true, cx);
            }
        });
        let submit = cx.subscribe(&query, |s, q, _: &Submitted, cx| {
            if q.read(cx).buffer.marked.is_none() {
                s.submit_visible(cx);
            }
        });
        let events = (!indexed).then(|| cx.spawn(async move |v, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(30))
                    .await;
                if v.update(cx, |s, cx| s.drain(cx)).is_err() {
                    break;
                }
            }
        }));
        Self {
            page,
            session_id,
            scope,
            mode,
            query,
            owner,
            scroll: body_scroll::BodyScroll::new(),
            results_focus: cx.focus_handle(),
            theme,
            term: String::new(),
            focus_once: true,
            ticket: 0,
            body_accepted: false,
            authority: None,
            names_request: None,
            hits: vec![],
            hit_positions: HashMap::new(),
            folder_names: vec![],
            selection: Default::default(),
            status: String::new(),
            _subscriptions: vec![edit, submit],
            _events: events,
        }
    }
    pub(super) fn seed(&mut self,term:String,cx:&mut Context<Self>){
        self.query.update(cx,|i,cx|{
            i.buffer.text=term.clone();i.buffer.marked=None;i.buffer.selection=term.len()..term.len();
            i.buffer.anchor=term.len();cx.notify();
        });
        if !self.reuses(&term) { self.submit(term,false,cx); }
    }
    pub(super) fn revoke(&mut self) {
        self.cancel_names();
        match &mut self.scope {
            Scope::Folder { worker, .. } => worker.revoke(),
            Scope::Indexed { pending, .. } => {
                if let Some(cancel) = pending.take() { cancel.cancel(); }
            }
        }
        self.hits.clear();
        self.hit_positions.clear();
        self.folder_names.clear();
        self.body_accepted = false;
        self.selection.clear();
        self.ticket += 1;
    }
    pub(crate) fn result_counts(&self) -> (usize, usize) {
        let hits = self.hits();
        (hits.len(), hits.iter().filter(|hit| self.selection.contains(&hit.file.id)).count())
    }

    fn return_to_filename(page:&WeakEntity<SearchPage>, owner:&WeakEntity<Self>, cx:&mut App) {
        let Some(view)=owner.upgrade() else{return};
        let _=page.update(cx,|p,cx| {
            if p.body_view().as_ref()==Some(&view){
                p.choose_names(cx);
            }
        });
    }
    pub(crate) fn is_indexed(&self) -> bool { matches!(&self.scope, Scope::Indexed { .. }) }
    pub(crate) fn mode(&self) -> Mode { self.mode }
    pub(super) fn choose_mode(&mut self, mode: Mode, visibility: IndexedVisibility, cx: &mut Context<Self>) {
        if self.query.read(cx).buffer.marked.is_some() {
            return;
        }
        let changed_scope = match &mut self.scope {
            Scope::Indexed { visibility: current, .. } => {
                let changed = !current.same_scope(&visibility) || self.authority != body::indexed::source_epoch();
                *current = visibility;
                changed
            }
            _ => false,
        };
        if self.mode == mode && !changed_scope {
            return;
        }
        self.mode = mode;
        let label = query_label(self.is_indexed(), mode);
        self.query.update(cx, |input, cx| {
            input.set_placeholder(label);
            cx.notify();
        });
        if changed_scope {
            self.refresh_visible(cx);
        } else if mode == Mode::Both {
            if self.is_indexed() {
                self.request_indexed_names(false, cx);
            } else {
                self.merge_hits(self.folder_names.clone());
                cx.notify();
            }
        } else {
            self.cancel_names();
            self.hits.retain(|hit| !hit.snippet_matches.is_empty());
            self.hits.shrink_to_fit();
            self.reindex_hits();
            self.selection.retain(self.hits.iter().map(|hit| hit.file.id));
            cx.notify();
        }
    }
    fn reuses(&self, term: &str) -> bool {
        self.body_accepted && self.term == term
            && (!self.is_indexed() || self.authority == body::indexed::source_epoch())
    }

    fn reindex_hits(&mut self) {
        self.hit_positions = self.hits.iter().enumerate().map(|(index, hit)| (hit.file.id, index)).collect();
    }

    fn merge_hits(&mut self, rows: Vec<body::Hit>) {
        for hit in rows {
            match self.hit_positions.entry(hit.file.id) {
                std::collections::hash_map::Entry::Occupied(found) => {
                    let current = &mut self.hits[*found.get()];
                    if !hit.snippet_matches.is_empty() { *current = hit; }
                }
                std::collections::hash_map::Entry::Vacant(found) => {
                    found.insert(self.hits.len());
                    self.hits.push(hit);
                }
            }
        }
    }

    fn indexed_type_order(&self, cx: &App) -> fm_contracts::SearchRanking {
        let global = matches!(&self.scope, Scope::Indexed { visibility, .. } if visibility.directory.is_none());
        let preferences = crate::shared_preferences::entity(cx);
        let mut ranking = crate::host_search_page::result_ranking(&preferences.read(cx).prefs.search, global, true);
        // Body modes retain their existing tie order and only reuse the type rules.
        ranking.smart_enabled = false;
        ranking.secondary_sort = None;
        ranking.secondary_descending = false;
        ranking
    }

    fn merge_indexed_hits(&mut self, rows: Vec<body::Hit>, cx: &App) {
        self.merge_hits(rows);
        let ranking = self.indexed_type_order(cx);
        if ranking.priority_count() != 0 {
            self.hits.sort_by_cached_key(|hit| fm_index::type_rank(&hit.entry.name, hit.entry.is_dir, &ranking));
            self.reindex_hits();
        }
    }
    fn epoch(&self) -> u64 {
        match &self.scope {
            Scope::Folder { worker, .. } => worker.epoch.load(Ordering::Acquire),
            Scope::Indexed { .. } => self.ticket,
        }
    }
    pub(crate) fn ticket(&self) -> u64 { self.ticket }
    pub(crate) fn term(&self) -> &str { &self.term }
    pub(crate) fn hits(&self) -> &[body::Hit] {
        let epoch = self.epoch();
        // One accepted worker batch contains only a single epoch. A watcher may
        // invalidate that batch before the foreground loop receives Changed.
        if self.hits.first().is_some_and(|hit| hit.epoch != epoch) {
            return &[];
        }
        &self.hits
    }
    pub(crate) fn selected_index(&self) -> Option<usize> {
        let hits = self.hits();
        self.selection.primary().and_then(|id| hits.iter().position(|hit| hit.file.id == id))
            .or_else(|| hits.iter().position(|hit| self.selection.contains(&hit.file.id)))
    }
    pub(crate) fn choose_row(
        &mut self, ticket: u64, hit: &body::Hit, modifiers: Modifiers, cx: &mut Context<Self>,
    ) -> bool {
        if self.ticket != ticket || self.epoch() != hit.epoch
            || !self.hits.iter().any(|row| row.file == hit.file)
        {
            return false;
        }
        let order = if modifiers.shift || modifiers.control {
            self.hits().iter().map(|hit| hit.file.id).collect()
        } else {
            Vec::new()
        };
        self.selection.pick(hit.file.id, &order, modifiers);
        cx.notify();
        true
    }

    fn submit(&mut self, term: String, debounce: bool, cx: &mut Context<Self>) {
        self.cancel_names();
        self.ticket += 1;
        self.term = term;
        self.body_accepted = false;
        self.authority = self.is_indexed().then(body::indexed::source_epoch).flatten();
        self.scroll.reset();
        self.hits.clear();
        self.hit_positions.clear();
        self.folder_names.clear();
        self.selection.clear();
        self.status = if self.term.is_empty(){String::new()}else{"正在查询…".into()};
        match &mut self.scope {
            Scope::Folder { worker, .. } => {
                self.body_accepted = worker.query(self.ticket, self.term.clone());
                if !self.body_accepted {
                    self.status="当前搜索范围不可用，请重新选择目录".into();
                }
            }
            Scope::Indexed { visibility, pending } => {
                if let Some(cancel) = pending.take() { cancel.cancel(); }
                if self.term.is_empty() { cx.notify(); return; }
                let term = match body::literal(&self.term) {
                    Ok(term) => term,
                    Err(message) => { self.status=message; cx.notify(); return; }
                };
                let query = body::indexed::Query {
                    term, ticket: self.ticket, scope: visibility.directory.clone(),
                    hidden: visibility.hidden.clone(), show_hidden: visibility.show_hidden,
                };
                let cancel = fm_contracts::Cancel::default();
                *pending = Some(cancel.clone());
                self.body_accepted = true;
                Self::search_indexed(query, cancel, debounce, cx);
                if self.mode == Mode::Both {
                    self.request_indexed_names(debounce, cx);
                }
            }
        }
        cx.notify();
    }

    fn cancel_names(&mut self) {
        if let Some(cancel) = self.names_request.take() {
            cancel.cancel();
        }
    }

    fn request_indexed_names(&mut self, debounce: bool, cx: &mut Context<Self>) {
        let Scope::Indexed { visibility, .. } = &self.scope else { return; };
        let Ok(term) = body::literal(&self.term) else { return; };
        if term.is_empty() {
            return;
        }
        let query = body::indexed::Query {
            term, ticket: self.ticket, scope: visibility.directory.clone(),
            hidden: visibility.hidden.clone(), show_hidden: visibility.show_hidden,
        };
        let cancel = fm_contracts::Cancel::default();
        self.names_request = Some(cancel.clone());
        let ranking = self.indexed_type_order(cx);
        let background = cx.background_executor().clone();
        let started = Instant::now();
        cx.spawn(async move |view, cx| {
            if debounce { Timer::after(Duration::from_millis(180)).await; }
            if cancel.is_cancelled() { return; }
            let ticket = query.ticket;
            let batches = body_progress::start_names(query, ranking, cancel.clone(), &background);
            let mut first = true;
            while let Ok(rows) = batches.recv().await {
                if cancel.is_cancelled() { return; }
                let keep = view.update(cx, |page, cx| {
                    if page.ticket != ticket || page.mode != Mode::Both { return false; }
                    let count = rows.len();
                    page.merge_indexed_hits(rows, cx);
                    if std::mem::take(&mut first) {
                        body_progress::record_first_batch("main", "names", ticket, started, count);
                    }
                    cx.notify();
                    true
                }).unwrap_or(false);
                if !keep { return; }
            }
            if cancel.is_cancelled() { return; }
            let _ = view.update(cx, |page, cx| {
                if page.ticket == ticket { page.names_request.take(); }
            });
        }).detach();
    }

    fn search_indexed(query: body::indexed::Query, cancel: fm_contracts::Cancel,
        debounce: bool, cx: &mut Context<Self>) {
        let background = cx.background_executor().clone();
        let started = Instant::now();
        cx.spawn(async move |view, cx| {
            if debounce { Timer::after(Duration::from_millis(180)).await; }
            if cancel.is_cancelled() { return; }
            let ticket = query.ticket;
            let updates = body_progress::start(query, cancel.clone(), &background);
            let mut first = true;
            while let Ok(update) = updates.recv().await {
                if cancel.is_cancelled() { return; }
                let keep = view.update(cx, |view, cx| {
                    if view.ticket != ticket { return false; }
                    if !matches!(&view.scope, Scope::Indexed { pending: Some(_), .. }) { return false; }
                    match update {
                        body_progress::Update::Rows(rows) => {
                            let count = rows.len();
                            view.merge_indexed_hits(rows, cx);
                            if std::mem::take(&mut first) {
                                body_progress::record_first_batch("main", "body", ticket, started, count);
                            }
                        }
                        body_progress::Update::Progress(status) => view.status = status,
                        body_progress::Update::Finished(result) => {
                            if let Scope::Indexed { pending, .. } = &mut view.scope { pending.take(); }
                            view.body_accepted = result.is_ok();
                            view.status = result.unwrap_or_else(|error| error);
                            cx.notify();
                            return false;
                        }
                    }
                    cx.notify();
                    true
                }).unwrap_or(false);
                if !keep { return; }
            }
        }).detach();
    }
    fn drain(&mut self, cx: &mut Context<Self>) {
        loop {
            let Scope::Folder { worker, .. } = &self.scope else { return; };
            let Ok(msg) = worker.rx.try_recv() else { return; };
            match msg {
                body::Update::Changed => {
                    self.hits.clear();
                    self.hit_positions.clear();
                    self.folder_names.clear();
                    self.body_accepted = false;
                    self.selection.clear();
                    self.status = "目录已变更，按回车重新检索".into();
                }
                body::Update::Ready(..) => {}
                body::Update::Rows(t, rows) if t == self.ticket => {
                    let epoch = self.epoch();
                    self.folder_names = rows.iter().filter(|hit| hit.epoch == epoch && hit.snippet_matches.is_empty()).cloned().collect();
                    self.hits = rows.into_iter().filter(|h| h.epoch == epoch
                        && (self.mode == Mode::Both || !h.snippet_matches.is_empty())).collect();
                    self.reindex_hits();
                    self.body_accepted = true;
                    // Count and selection are already in the owning browser's normal results footer.
                    self.status.clear();
                }
                body::Update::Rows(..) => continue,
                body::Update::Error(e) => {
                    self.hits.clear();
                    self.hit_positions.clear();
                    self.folder_names.clear();
                    self.body_accepted = false;
                    self.selection.clear();
                    self.status = e;
                }
            }
            cx.notify();
        }
    }
    pub(crate) fn row_action(
        view: &Entity<Self>,
        hit: &body::Hit,
        cmd: SystemCommand,
        cx: &App,
    ) -> semantic::Command {
        Self::result_action(view, hit, cmd, false, cx)
    }

    pub(crate) fn folder_tab_action(
        view: &Entity<Self>, hit: &body::Hit, cx: &App,
    ) -> Option<semantic::Command> {
        (hit.entry.is_dir && !hit.entry.is_link)
            .then(|| Self::result_action(view, hit, SystemCommand::Open, true, cx))
    }

    fn result_action(
        view: &Entity<Self>, hit: &body::Hit, cmd: SystemCommand, new_folder_tab: bool, cx: &App,
    ) -> semantic::Command {
        let self_ref = view.downgrade();
        let state = view.read(cx);
        let ticket = state.ticket;
        let file = hit.file.clone();
        let epoch = hit.epoch;
        let entry = hit.entry.clone();
        let indexed = match &state.scope {
            Scope::Indexed { visibility, .. } => Some(visibility.show_hidden),
            Scope::Folder { .. } => None,
        };
        let tab = state.session_id;
        Rc::new(move |host, cx| {
            if host
                .tabs
                .get(host.active)
                .is_none_or(|t| t.session.id != tab)
            {
                return;
            }
            let valid = self_ref.upgrade().is_some_and(|v| {
                if host.body_results(cx).as_ref() != Some(&v) { return false; }
                let v = v.read(cx);
                v.ticket == ticket
                    && v.epoch() == epoch
                    && v.hits.iter().any(|h| h.file == file)
            });
            if !valid || !indexed.map_or_else(|| body::current(&file), |show| body::indexed::current(&entry, show)) {
                return;
            }
            if new_folder_tab {
                let destination = host.clicked_new_tab_destination(cx);
                host.open_verified_clicked_tab(tab, file.clone(), destination, cx);
                return;
            }
            if cmd == SystemCommand::Reveal {
                host.locate_captured_file(file.clone(), cx);
                return;
            }
            let request = SystemRequest {
                schema: SYSTEM_COMMAND_SCHEMA,
                id: crate::next(),
                origin: CommandOrigin::Menu,
                session: tab,
                command: cmd.clone(),
                files: vec![file.clone()],
            };
            let owner = host.native_handle;
            host.operations
                .update(cx, |h, cx| h.system(request, owner, cx));
        })
    }
}
impl ContentView {
    pub(crate) fn query_notice(&self) -> &str { &self.status }
    pub(crate) fn query_input(&self) -> Entity<Input> {self.query.clone()}
    pub(crate) fn request_input_focus(&mut self,cx:&mut Context<Self>) {self.focus_once=true;cx.notify();}
    pub(crate) fn submit_visible(&mut self,cx:&mut Context<Self>) {
        if self.query.read(cx).buffer.marked.is_none() {
            let term = self.query.read(cx).buffer.text.trim().to_owned();
            if !self.reuses(&term) { self.submit(term, false, cx); }
        }
    }
    pub(crate) fn refresh_visible(&mut self,cx:&mut Context<Self>) {
        if self.query.read(cx).buffer.marked.is_none() {
            let term=self.query.read(cx).buffer.text.trim().to_owned();
            self.submit(term,false,cx);
        }
    }
    pub(crate) fn leave(view:&Entity<Self>,cx:&mut App) {
        let page=view.read(cx).page.clone();
        Self::return_to_filename(&page,&view.downgrade(),cx);
    }
    pub(crate) fn navigation_query(&mut self,frame:&semantic::Frame,w:&mut Window,cx:&mut Context<Self>) -> AnyElement {
        let theme = self.theme.read(cx).clone();
        if std::mem::take(&mut self.focus_once) {w.focus(&self.query.read(cx).focus);}
        let escape_page=self.page.clone();let escape_owner=cx.weak_entity();
        let query=self.query.clone();let host=self.owner.clone();
        let label = fm_settings::localization::tr(query_label(self.is_indexed(), self.mode));
        let description = match &self.scope {
            Scope::Folder { root, .. } => Some(root.display().to_string()),
            Scope::Indexed { .. } => Some(fm_settings::localization::tr("索引位置").to_owned()),
        };
        let input=semantic::element(query.clone(),54102,54100,fm_platform_windows::accessibility::Role::TextInput,
            label,Some(semantic::Route::InputEntity(query.clone())),
            Some(query.read(cx).focus.clone()),frame)
            .value(query.read(cx).buffer.text.clone()).description(description).focus_outline(false);
        let edit=div().id("body-query-container").flex_1().min_w_0().h_full().flex().items_center().child(input)
            .capture_key_down(move|event:&KeyDownEvent,w,cx|{
                if query.read(cx).buffer.marked.is_some()||event.keystroke.modifiers.modified(){return;}
                match event.keystroke.key.as_str(){
                    "escape" if !event.is_held=>{Self::return_to_filename(&escape_page,&escape_owner,cx);cx.stop_propagation();}
                    "down" if host.update(cx,|h,cx|h.body_result_key("down",false,w,cx)).unwrap_or(false)=>cx.stop_propagation(),
                    _=>{}
                }
            });
        let header=div().id("body-address-query").w_full().min_w_0().h(px(crate::chrome_ui::metrics(&theme).input_height-2.))
            .flex().items_center().child(edit);
        semantic::element(header,54100,1,fm_platform_windows::accessibility::Role::Group,
             label,None,None,frame).into_any_element()
    }
}

fn query_label(indexed: bool, mode: Mode) -> &'static str {
    match (indexed, mode) {
        (true, Mode::Text) => "搜索已索引磁盘的正文",
        (false, Mode::Text) => "在所选目录中搜索正文",
        // The input description supplies the scope separately from the search mode.
        (_, _) => "搜索文件名与正文",
    }
}

#[cfg(test)]
mod query_label_tests {
    use super::{Mode, query_label};
    use fm_settings::localization::{Language, lookup};

    #[test]
    fn search_query_labels_have_translations_in_every_locale() {
        for language in Language::ALL {
            for indexed in [false, true] {
                for mode in [Mode::Text, Mode::Both] {
                    let key = query_label(indexed, mode);
                    assert!(lookup(language, key).is_some_and(|s| !s.is_empty()), "{language:?} {key}");
                }
            }
        }
    }
}
