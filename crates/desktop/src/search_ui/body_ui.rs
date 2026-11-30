use super::page::SearchPage;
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
use std::{collections::HashSet, path::PathBuf, rc::Rc, sync::atomic::Ordering, time::Duration};

#[path="body_scroll.rs"]
pub(crate) mod body_scroll;
#[derive(Clone)]
pub(crate) struct IndexedVisibility {
    pub hidden: HashSet<fm_contracts::FileId>,
    pub show_hidden: bool,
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
    hits: Vec<body::Hit>,
    selected: Option<fm_contracts::FileId>,
    status: String,
    _subscriptions: Vec<Subscription>,
    _events: Option<Task<()>>,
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
                s.submit(term, cx);
            }
        });
        let submit = cx.subscribe(&query, |s, q, _: &Submitted, cx| {
            if q.read(cx).buffer.marked.is_none() {
                s.submit(q.read(cx).buffer.text.trim().to_string(), cx);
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
            hits: vec![],
            selected: None,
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
        self.submit(term,cx);
    }
    pub(super) fn revoke(&mut self) {
        match &mut self.scope {
            Scope::Folder { worker, .. } => worker.revoke(),
            Scope::Indexed { pending, .. } => {
                if let Some(cancel) = pending.take() { cancel.cancel(); }
            }
        }
        self.hits.clear();
        self.ticket += 1;
    }
    pub(super) fn result_counts(&self) -> (usize, usize) {
        (self.hits().len(), usize::from(self.selected_index().is_some()))
    }

    fn return_to_filename(page:&WeakEntity<SearchPage>, owner:&WeakEntity<Self>, cx:&mut App) {
        let Some(view)=owner.upgrade() else{return};
        let _=page.update(cx,|p,cx| {
            if p.body_view().as_ref()==Some(&view){
                p.revoke_body(cx);
                p.request_query_focus(cx);
            }
        });
    }
    pub(crate) fn is_indexed(&self) -> bool { matches!(&self.scope, Scope::Indexed { .. }) }
    pub(crate) fn mode(&self) -> Mode { self.mode }
    pub(super) fn choose_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.request_input_focus(cx);
        if self.mode == mode || self.query.read(cx).buffer.marked.is_some() { return; }
        self.mode = mode;
        let label = query_label(self.is_indexed(), mode);
        self.query.update(cx, |input, cx| {
            input.set_placeholder(label);
            cx.notify();
        });
        self.submit_visible(cx);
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
        let selected = self.selected.as_ref()?;
        self.hits().iter().position(|hit| &hit.file.id == selected)
    }
    pub(crate) fn choose_row(&mut self, ticket: u64, hit: &body::Hit, cx: &mut Context<Self>) -> bool {
        if self.ticket != ticket || self.epoch() != hit.epoch ||
            !self.hits.iter().any(|row| row.file == hit.file) { return false; }
        self.selected = Some(hit.file.id.clone());
        cx.notify();
        true
    }

    fn submit(&mut self, term: String, cx: &mut Context<Self>) {
        self.ticket += 1;
        self.term = term;
        self.scroll.reset();
        self.hits.clear();
        self.selected = None;
        self.status = if self.term.is_empty(){String::new()}else{"正在查询…".into()};
        match &mut self.scope {
            Scope::Folder { worker, .. } => {
                if !worker.query(self.ticket,self.term.clone()) {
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
                    term, ticket: self.ticket, scope: None,
                    hidden: visibility.hidden.clone(), show_hidden: visibility.show_hidden,
                };
                let cancel = fm_contracts::Cancel::default();
                *pending = Some(cancel.clone());
                Self::search_indexed(query, cancel, self.mode == Mode::Both, cx);
            }
        }
        cx.notify();
    }

    fn search_indexed(query: body::indexed::Query, cancel: fm_contracts::Cancel, include_names: bool,
        cx: &mut Context<Self>) {
        let background = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            Timer::after(Duration::from_millis(180)).await;
            if cancel.is_cancelled() { return; }
            let ticket = query.ticket;
            if include_names {
                let (name_query, name_cancel) = (query.clone(), cancel.clone());
                let names = background.spawn(async move { body::indexed::names(&name_query, &name_cancel) }).await;
                if cancel.is_cancelled() { return; }
                let _ = view.update(cx, |view, cx| {
                    if view.ticket == ticket {
                        view.hits = names.unwrap_or_default();
                        view.status = "正在搜索正文…".into();
                        cx.notify();
                    }
                });
            }
            let content_cancel = cancel.clone();
            let result = background.spawn(async move { body::indexed::search(query,&content_cancel) }).await;
            if cancel.is_cancelled() { return; }
            let _ = view.update(cx, |view, cx| {
                if view.ticket != ticket { return; }
                let Scope::Indexed { pending, .. } = &mut view.scope else { return; };
                pending.take();
                match result {
                    Ok(result) => {
                        let mut positions: std::collections::HashMap<_,_> = view.hits.iter().enumerate()
                            .map(|(i, hit)| (hit.file.id, i)).collect();
                        for hit in result.hits {
                            let count = view.hits.len();
                            match positions.entry(hit.file.id) {
                                std::collections::hash_map::Entry::Occupied(index) => view.hits[*index.get()] = hit,
                                std::collections::hash_map::Entry::Vacant(slot) => { slot.insert(count); view.hits.push(hit); }
                            }
                        }
                        view.status = result.notice;
                    }
                    Err(error) => view.status = error,
                }
                cx.notify();
            });
        }).detach();
    }
    fn drain(&mut self, cx: &mut Context<Self>) {
        let Scope::Folder { worker, .. } = &self.scope else { return; };
        while let Ok(msg) = worker.rx.try_recv() {
            match msg {
                body::Update::Changed => {
                    self.hits.clear();
                    self.selected = None;
                    self.status = "目录已变更，按回车重新检索".into();
                }
                body::Update::Ready(..) => {}
                body::Update::Rows(t, rows) if t == self.ticket => {
                    let epoch = self.epoch();
                    self.hits = rows.into_iter().filter(|h| h.epoch == epoch
                        && (self.mode == Mode::Both || !h.snippet_matches.is_empty())).collect();
                    // Count and selection are already in the owning browser's normal results footer.
                    self.status.clear();
                }
                body::Update::Rows(..) => continue,
                body::Update::Error(e) => {
                    self.hits.clear();
                    self.selected = None;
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
            if cmd == SystemCommand::Reveal {
                // Keep the search tab open. The ordinary file-location route selects the same child in its parent.
                let Ok(target) = fm_application::input_path::resolve_normalized(&file.path) else {
                    return;
                };
                if target.selected.as_ref() == Some(&file) {
                    reveal_body_result(host, target, file.clone(), cx);
                }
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
    pub(super) fn query_notice(&self, cx: &App) -> Option<AnyElement> {
        if self.status.is_empty() { return None; }
        let t=self.theme.read(cx);
        Some(div().min_w_0().px(px(t.gap)).text_color(rgb(t.muted)).child(self.status.clone()).into_any_element())
    }
    pub(crate) fn query_input(&self) -> Entity<Input> {self.query.clone()}
    pub(crate) fn request_input_focus(&mut self,cx:&mut Context<Self>) {self.focus_once=true;cx.notify();}
    pub(crate) fn submit_visible(&mut self,cx:&mut Context<Self>) {
        if self.query.read(cx).buffer.marked.is_none() {
            let term=self.query.read(cx).buffer.text.trim().to_owned();
            self.submit(term,cx);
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
            Scope::Indexed { .. } => None,
        };
        let input=semantic::element(query.clone(),54102,54100,fm_platform_windows::accessibility::Role::TextInput,
            label,Some(semantic::Route::InputEntity(query.clone())),
            Some(query.read(cx).focus.clone()),frame)
            .value(query.read(cx).buffer.text.clone()).description(description);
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
        (true, _) => "搜索已索引磁盘的文件名或正文",
        (false, _) => "在所选目录中搜索文件名或正文",
    }
}

/// Locate a body hit through the normal directory actor. A user selection or a tab
/// change cancels the pending action. No directory enumeration is performed here.
fn reveal_body_result(
    host: &mut Browser,
    target: fm_application::input_path::Target,
    file: fm_contracts::LocatedFile,
    cx: &mut Context<Browser>,
) {
    use fm_contracts::LoadState;
    let folder = target.directory;
    // A search tab opens the verified parent in a directory tab.
    host.navigate_input_target(
        host.active,
        fm_application::input_path::Target {
            directory: folder.clone(),
            selected: None,
        },
        cx,
    );
    let tab = &host.tabs[host.active];
    if tab.kind != crate::TabKind::Directory || tab.session.directory != folder.path {
        return;
    }
    let session = tab.session.id;
    let intent = tab.source_intent.clone();
    let now = std::time::Instant::now();
    cx.spawn(async move |owner, cx| {
        let mut cursor = 0usize;
        let mut projection = None;
        let mut selection = None;
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(25))
                .await;
            let waiting = owner.update(cx, |host, cx| {
                let tab = &host.tabs[host.active];
                if tab.session.id != session
                    || tab.session.directory != folder.path
                    || intent.is_cancelled()
                {
                    return false;
                }
                if now.elapsed() > Duration::from_secs(15) {
                    host.operation_error("定位超时，请重新搜索并重试".into(), cx);
                    return false;
                }
                let Some(ticket) = tab.directory_ticket else {
                    return true;
                };
                if !host.directory_projection_current() {
                    return true;
                }
                let Some(v) = tab.view.as_ref() else {
                    return true;
                };
                if !matches!(
                    v.state,
                    LoadState::Complete | LoadState::Partial(_) | LoadState::Empty
                ) || v.root_file.as_ref() != Some(&folder)
                {
                    return true;
                }
                if let Some(rx) = &selection {
                    if let Some(index) = v
                        .primary_index
                        .filter(|_| v.primary.as_ref().is_some_and(|(_, e)| e.file == file))
                    {
                        host.reveal_view_source(index);
                        cx.notify();
                        return false;
                    }
                    let rx: &std::sync::mpsc::Receiver<
                        Result<Option<(u64, fm_contracts::RowId)>, String>,
                    > = rx;
                    if let Ok(Err(error)) = rx.try_recv() {
                        host.operation_error(error, cx);
                        return false;
                    }
                    return true;
                }
                let identity = (ticket, v.revision);
                if projection.is_some_and(|previous| previous != identity) {
                    return false;
                }
                projection = Some(identity);
                if let Some((_, row)) = tab
                    .cache
                    .iter()
                    .find(|(_, row)| row.available && row.entry.file == file)
                {
                    let (reply, rx) = std::sync::mpsc::sync_channel(1);
                    let command = crate::DirectoryCommand::SelectVisibleRow {
                        ticket,
                        query_generation: v.query_generation,
                        row: row.id,
                        expected: file.clone(),
                        provisional_epoch: None,
                        reply,
                    };
                    match host.send_directory_command(command, cx) {
                        Ok(()) => selection = Some(rx),
                        Err(e) => {
                            host.operation_error(e, cx);
                            return false;
                        }
                    }
                    return true;
                }
                while cursor < v.rows && tab.cache.contains_key(&cursor) {
                    cursor += 1;
                }
                if cursor >= v.rows || cursor >= 4096 {
                    host.operation_error("当前文件夹视图中找不到该文件".into(), cx);
                    return false;
                }
                host.request_range(cursor..cursor + 1, cx);
                true
            });
            if !matches!(waiting, Ok(true)) {
                break;
            }
        }
    })
    .detach();
}
