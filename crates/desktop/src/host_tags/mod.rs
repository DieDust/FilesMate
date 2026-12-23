//! Desktop adapter for the tested tag workflow. Files come only from actor captures
//! or verified tag search pages; all database and identity I/O stays on workers.
mod render;
mod layout;
mod manage;
mod sidebar;
pub(crate) use sidebar::TagDrag;
pub(crate) mod icons;
mod row_labels;
pub(crate) mod keyboard;
use crate::*;
use fm_application::{context_menu as menu, tag_commands as commands,
    tag_metadata as metadata, tag_search as search, tag_workflow as workflow};
use metadata::Scope;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode { #[default] Closed, Manage, Selection, Results(Scope) }
struct Capture { model: menu::MenuModel, context: menu::Context, files: Vec<LocatedFile> }
#[derive(Clone)]
struct TaggedFileDrag {
    owner: u64,
    epoch: u64,
    scope: Scope,
    revision: u64,
    files: Vec<LocatedFile>,
    label: String,
    theme: Entity<ThemeSnapshot>,
}
impl Render for TaggedFileDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.read(cx);
        div().flex().items_center().gap(px(7.)).px(px(10.)).py(px(5.))
            .rounded(px(t.radius)).border_1().border_color(rgb(t.border))
            .bg(ui_style::surface(t, t.panel)).text_color(rgb(t.text))
            .child(ui_style::glyph(ui_catalog::Glyph::Tag, 16., t.accent))
            .child(self.label.clone())
    }
}
struct TypeEditor {
    id: Option<i64>,
    icon: String,
    query: Entity<input::Input>,
    page: usize,
}
#[derive(Default)]
struct BatchEdit {
    selected: BTreeSet<i64>,
    type_change: Option<Option<i64>>,
    color: Option<u32>,
}
pub struct State {
    controller: Option<workflow::Controller>,
    pub mode: Mode,
    pub(crate) inline_definition: bool,
    context: Option<workflow::Context>,
    capture: Option<Capture>,
    pending_capture: bool,
    catalog: Option<metadata::Snapshot>,
    row_labels: row_labels::RowLabels,
    entries: Vec<fm_contracts::Entry>,
    result_selected: std::collections::HashSet<FileId>,
    result_anchor: Option<usize>,
    result_edit: Option<Vec<LocatedFile>>,
    result_nodes: std::collections::HashMap<FileId,u64>,
    unavailable: Vec<search::Unavailable>,
    cursor: Option<search::Cursor>,
    search_pending: bool,
    search_needed: bool,
    append: bool,
    input: Option<Entity<input::Input>>,
    editing: Option<i64>,
    show_definition: bool,
    definition_type: Option<i64>,
    type_editor: Option<TypeEditor>,
    batch: Option<BatchEdit>,
    marquee: Option<manage::Marquee>,
    collapsed_types: BTreeSet<Option<i64>>,
    preview_order: Option<Vec<i64>>,
    drag_marker: Option<(Scope, bool)>,
    color: u32,
    error: String,
    notice: String,
    mutation: Option<&'static str>,
    assign_created_tag: Option<String>,
    last_probe: Instant,
    seen_locations: u64,
    locations: Vec<LocatedFile>,
    observed: usize,
    receipt_retry: bool,
    page_session: Option<u64>,
    page_directory: Option<PathBuf>,
    epoch: u64,
    focus_pending: bool,
}
impl State {
    pub(crate) fn selected_result_count(&self) -> usize {
        self.result_selected.len()
    }
    pub(crate) fn selected_result_files(&self) -> Vec<LocatedFile> {
        self.entries
            .iter()
            .filter(|e| self.result_selected.contains(&e.file.id))
            .map(|e| e.file.clone())
            .collect()
    }
}
impl Default for State {
    fn default() -> Self {
        Self { controller: None, mode: Mode::Closed, inline_definition: false, context: None, capture: None,
            pending_capture: false, catalog: None, row_labels: Default::default(), entries: Vec::new(), result_selected: Default::default(), result_anchor: None, result_edit: None, result_nodes: Default::default(), unavailable: Vec::new(),
            cursor: None, search_pending: false, search_needed: false, append: false,
            input: None, editing: None, show_definition: false, definition_type: None, type_editor: None,
            batch: None, marquee: None, collapsed_types: BTreeSet::new(),
            preview_order: None, drag_marker: None, color: 0x50ae91,
            error: String::new(), notice: String::new(), mutation: None, assign_created_tag: None,
            last_probe: Instant::now(), seen_locations: 0, locations: Vec::new(), observed: 0, receipt_retry: false,
            page_session: None, page_directory: None, epoch: 0, focus_pending: false }
    }
}
// Definitions are a new editing session, not an in-place text-only overwrite.
// In particular, no old IME range/original or cursor anchor belongs to this name.
fn definition_buffer(text: String) -> TextBuffer {
    let end = text.len();
    TextBuffer { text, selection: 0..end, anchor: 0, ..Default::default() }
}
fn active_input_event(mode: Mode, current: Option<u64>, source: u64) -> bool {
    mode != Mode::Closed && current == Some(source)
}
impl State {
    fn dismiss(&mut self) -> Option<Entity<input::Input>> {
        self.mode = Mode::Closed;
        self.inline_definition = false;
        self.capture = None; self.pending_capture = false;
        self.result_selected.clear();
        self.result_anchor = None;
        self.result_edit = None;
        self.page_session = None; self.page_directory = None;
        self.search_pending = false; self.search_needed = false;
        self.show_definition = false; self.type_editor = None; self.batch = None; self.marquee = None;
        self.mutation = None; self.assign_created_tag = None; self.epoch = next(); self.focus_pending = false;
        self.input.take()
    }
    fn ready(&self) -> bool {
        self.error.is_empty() && self.controller.as_ref().is_some_and(|c| !c.blocking() && c.catalog().is_some())
    }
}
fn captured_context(c: menu::Context) -> workflow::Context {
    workflow::Context { command: commands::Context { owner: c.binding.owner, ticket: c.binding.ticket,
        view_revision: c.binding.revision, selection_epoch: c.binding.selection_epoch },
        query_generation: c.binding.query_generation }
}
fn same_identity_destinations(changes: &[fm_application::LocationChange]) -> Vec<LocatedFile> {
    changes.iter().filter_map(|change| change.destination.as_ref()
        .filter(|destination| destination.id == change.source.id).cloned()).collect()
}
impl Browser {
    fn tag_context(&self, cx: &Context<Self>) -> workflow::Context {
        if let Some(capture) = &self.tags.capture { return captured_context(capture.context); }
        workflow::Context { command: commands::Context { owner: cx.entity_id().as_u64(),
            ticket: Ticket { session: self.tabs[self.active].session.id, lane: Lane::Query, generation: self.tags.epoch },
            view_revision: 0, selection_epoch: self.tags.epoch }, query_generation: 0 }
    }
    fn tag_capture_current(&self, cx: &Context<Self>) -> bool {
        self.tags.capture.as_ref().is_none_or(|capture|
            self.context_menu_binding_matches(capture.context, cx)
            && !self.operations.read(cx).busy && self.operations.read(cx).shell_available())
    }
    pub(crate) fn tag_selection_visible(&self) -> bool {
        self.tags.mode == Mode::Selection || self.tags.result_edit.is_some()
    }
    pub(crate) fn close_tag_page(&mut self, cx: &mut Context<Self>) {
        if self.tags.mode == Mode::Closed { return; }
        self.accessibility_epoch += 1;
        if let Some(field) = self.tags.dismiss() {
            field.update(cx, |input, cx| input.retire(cx));
        }
        self.restore_list_focus = true;
        cx.notify();
    }
    fn prepare_inline_tag_definition(&mut self, cx: &mut Context<Self>) {
        if self.tags.inline_definition { self.close_tag_page(cx); return; }
        self.prepare_tag_page(Mode::Manage,cx);
        self.tags.inline_definition=true;
        self.tags.show_definition=true;
        self.tags.focus_pending=true;
        cx.notify();
    }
    fn prepare_tag_page(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.close_tag_page(cx);
        self.close_file_context(cx);
        self.close_chrome_menu();
        self.collection.set_open(false, false);
        self.accessibility_epoch += 1;
        self.tags.result_nodes.clear();
        self.tags.mode = mode; self.tags.epoch = next();
        self.tags.page_session = Some(self.tabs[self.active].session.id);
        self.tags.page_directory = Some(self.tabs[self.active].session.directory.clone());
        self.tags.editing = None;
        self.tags.definition_type = None;
        self.tags.show_definition = mode == Mode::Selection;
        self.tags.error.clear(); self.tags.notice.clear();
        self.tags.entries.clear(); self.tags.unavailable.clear(); self.tags.cursor = None;
        self.replace_tag_input(TextBuffer::default(), cx);
        self.tags.search_needed = matches!(mode, Mode::Results(_));
        cx.notify();
    }
    fn replace_tag_input(&mut self, buffer: TextBuffer, cx: &mut Context<Self>) {
        // The previous frame/semantic route may still retain the old entity.
        // Retire it before creating the new native-input owner; do not mutate a
        // live composition's text while leaving its old marked ranges behind.
        if let Some(field) = self.tags.input.take() {
            field.update(cx, |input, cx| input.retire(cx));
        }
        self.accessibility_epoch += 1;
        let mode = self.tags.mode;
        let field = cx.new(|cx| {
            let mut field = input::Input::new(
                if matches!(mode, Mode::Results(_)) { fm_settings::localization::tr("按文件名筛选标签结果") }
                else if self.tags.type_editor.is_some() { fm_settings::localization::tr("类别名称") }
                else { fm_settings::localization::tr("标签名称") }, self.theme.clone(), cx);
            if matches!(mode, Mode::Results(_)) { field.role=input::InputRole::ChromeField; }
            field.buffer = buffer;
            field
        });
        cx.subscribe(&field, |s, source, _: &input::Submitted, cx| {
            if !active_input_event(s.tags.mode, s.tags.input.as_ref().map(|i| i.entity_id().as_u64()), source.entity_id().as_u64()) { return; }
            if matches!(s.tags.mode, Mode::Results(_)) { s.search_tag_first(cx); }
            else if s.tags.type_editor.is_some() { s.save_tag_type(cx); }
            else { s.save_tag_definition(cx); }
        }).detach();
        cx.observe(&field, |s, source, cx| {
            if active_input_event(s.tags.mode, s.tags.input.as_ref().map(|i| i.entity_id().as_u64()), source.entity_id().as_u64()) { cx.notify(); }
        }).detach();
        self.tags.input = Some(field); self.tags.focus_pending = true;
    }
    pub(crate) fn open_tag_selection(&mut self, model: &menu::MenuModel, current: menu::Context,
        files: Vec<LocatedFile>, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.context_menu_binding_matches(current, cx) { return Err(fm_settings::localization::tr("文件选择已变化，请重新打开标签菜单").into()); }
        model.admit(fm_contracts::context_menu::MenuCommand::Tags, current, menu::ShellBridge::default(), true)
            .map_err(|e| fm_settings::localization::format("标签不可用：{e:?}", &[("e:?", format!("{:?}", e))]))?;
        if files.len() != current.selected || files.is_empty() { return Err(fm_settings::localization::tr("尚未取得完整的文件选择").into()); }
        self.prepare_tag_page(Mode::Selection, cx);
        self.tags.capture = Some(Capture { model: model.clone(), context: current, files });
        self.tags.pending_capture = true;
        record(serde_json::json!({"event":"tag_editor_open","selected":current.selected,"revision":current.binding.revision}));
        Ok(())
    }
    pub(crate) fn open_tag_manager(&mut self, edit: Option<i64>, cx: &mut Context<Self>) {
        if workspace_host::route_outer_page(self, cx, move |host, cx| host.open_tag_manager(edit, cx)) {
            return;
        }
        if !self.is_primary {
            if let Some(handle) = app_lifecycle::primary_window(cx) {
                let _ = handle.update(cx, |host, w, cx| {
                    host.open_tag_manager(edit, cx);
                    w.activate_window();
                });
            }
            return;
        }
        let category = crate::settings_tab::category::Category::Tags.index();
        self.open_settings_category(category, cx);
        if self.tabs[self.active].kind != TabKind::Settings || self.settings_category(cx) != category { return; }
        self.ensure_tag_settings(cx);
        if let Some(id) = edit {
            self.tags.batch = None;
            self.edit_tag_definition(id, cx);
        }
    }

    pub(crate) fn tag_settings_active(&self) -> bool {
        self.tags.mode == Mode::Manage && !self.tags.inline_definition
    }

    fn ensure_tag_settings(&mut self, cx: &mut Context<Self>) {
        if !self.tag_settings_active() {
            self.prepare_tag_page(Mode::Manage, cx);
            self.tags.focus_pending = false;
        }
    }

    pub(crate) fn open_tag_results(&mut self, id: i64, cx: &mut Context<Self>) {
        self.open_tag_scope(Scope::Tag(id), cx);
    }

    fn open_tag_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if !self.tags.catalog.as_ref().is_some_and(|c| c.contains_scope(scope)) { return; }
        self.open_tag_pane(scope, cx);
    }
    pub(crate) fn open_tag_pane(&mut self, scope: Scope, cx: &mut Context<Self>) -> bool {
        // A freshly embedded pane loads its own catalog. The normal catalog
        // refresh will dismiss the view if the captured scope was removed.
        if self.tags.catalog.as_ref().is_some_and(|c| !c.contains_scope(scope)) { return false; }
        self.prepare_tag_page(Mode::Results(scope), cx);
        self.tags.focus_pending = false;
        true
    }
    pub(crate) fn tag_result_scope(&self) -> Option<Scope> {
        match self.tags.mode {
            Mode::Results(scope) => Some(scope),
            _ => None,
        }
    }
    fn tag_failure(&mut self, error: String, cx: &mut Context<Self>) {
        use fm_settings::localization::tr;
        let restoring = self.tags.mutation == Some("restore-deletion");
        self.tags.notice.clear();
        self.tags.error = if metadata::storage_access_failed(&error) {
            tr("tag.storage_unavailable_refresh").into()
        } else if error == "A tag with the same name already exists" {
            tr("history.workspace.tag_name_taken").into()
        } else if error == "Restoring these tags would exceed the tag limits" {
            tr("history.workspace.tag_limit").into()
        } else if error == "Tag deletion is no longer undoable" {
            tr("history.workspace.tag_unavailable").into()
        } else if error.contains("UNIQUE constraint failed: tag.name_key") {
            fm_settings::localization::tr("已有同名标签。刷新后可直接选择它。").into()
        } else if error.contains("UNIQUE constraint failed: tag_type.name_key") {
            fm_settings::localization::tr("已有同名类型。").into()
        } else {
            fm_settings::localization::format("标签操作未完成：{error}", &[("error", error.clone())])
        };
        self.tags.mutation = None; self.tags.assign_created_tag = None; self.tags.search_pending = false;
        self.tags.preview_order = None;
        if restoring { self.operation_error(self.tags.error.clone(), cx); }
        record(serde_json::json!({"event":"tag_error","message":self.tags.error,"detail":error}));
        cx.notify();
    }
    pub(crate) fn tag_column_label(&self, row: &fm_contracts::DirectoryRow) -> (String,Option<u32>) {
        if !self.tabs[self.active].directory_projection_current() { return ("…".into(),None); }
        self.tag_entry_labels(&row.entry, row.available, None)
    }
    pub(crate) fn tag_result_labels(&self, entry: &Entry) -> (String, Option<u32>) {
        let fallback = if let Mode::Results(Scope::Tag(id)) = self.tags.mode {
            self.tags.catalog.as_ref().and_then(|catalog| catalog.tags.iter().find(|tag| tag.id == id))
        } else { None };
        self.tag_entry_labels(entry, true, fallback)
    }
    fn tag_entry_labels(&self, entry: &Entry, available: bool, fallback: Option<&metadata::Tag>) -> (String, Option<u32>) {
        let Some(identity) = row_labels::display_identity(entry, available)
            else { return (fm_settings::localization::tr("不可用").into(),None); };
        if !self.tags.error.is_empty() { return (fm_settings::localization::tr("不可用").into(),None); }
        let Some(catalog) = self.tags.controller.as_ref().and_then(|c| c.catalog())
            .filter(|catalog| self.tags.catalog.as_ref().map(|host| host.revision)==Some(catalog.revision))
            else { return ("…".into(),None); };
        // Controller clears its catalog immediately on typed version drift.
        if catalog.tags.is_empty() { return ("—".into(),None); }
        let labels = &self.tags.row_labels;
        if let Some(label) = labels.text(catalog.revision, identity) {
            return (label.to_owned(), labels.color(catalog.revision, identity));
        }
        fallback.map_or_else(|| ("…".into(),None), |tag| (tag.name.clone(),Some(tag.color)))
    }
    fn reconcile_tag_rows(&mut self, cx: &App) {
        let Some(catalog) = self.tags.catalog.as_ref() else { return; };
        let tab=&self.tabs[self.active];
        let preferences=&self.preferences.read(cx).prefs;
        let visible=tab.geometry.kind==views::LayoutKind::Details
            && preferences.columns.contains(&fm_settings::Column::Tags);
        let identities = if matches!(self.tags.mode, Mode::Results(_)) {
            self.tags.entries.iter().filter_map(|entry| row_labels::display_identity(entry, true))
                .take(row_labels::CACHE_LIMIT).collect()
        } else if visible && matches!(self.tags.mode, Mode::Closed | Mode::Selection)
            && tab.directory_projection_current() {
            tab.cache.range(tab.top..).chain(tab.cache.range(..tab.top))
                .filter_map(|(_,row)| row_labels::display_identity(&row.entry, row.available))
                .take(row_labels::CACHE_LIMIT).collect::<Vec<_>>()
        } else { Vec::new() };
        self.tags.row_labels.reconcile(catalog.revision, identities);
    }
    pub(crate) fn poll_tags(&mut self, cx: &mut Context<Self>) {
        if self.tags.controller.is_none() {
            if !self.tags.error.is_empty() { return; }
            match workflow::Controller::start(fm_application::data_directory()) {
                Ok(controller) => self.tags.controller = Some(controller),
                Err(error) => { self.tag_failure(error, cx); return; }
            }
        }
        if self.tags.page_session.is_some_and(|session| session != self.tabs[self.active].session.id)
            || self.tags.page_directory.as_ref().is_some_and(|path| *path != self.tabs[self.active].session.directory) {
            self.close_tag_page(cx);
        }
        if !self.tag_capture_current(cx) {
            // A stale selection dismisses its editor; it must not turn into
            // a full management page or retain authority over another file.
            self.close_tag_page(cx);
            self.operation_error(fm_settings::localization::tr("文件选择或目录已变化，请重新打开标签卡片").into(), cx);
        }
        self.reconcile_tag_rows(cx);
        let context = self.tag_context(cx);
        if self.tags.context != Some(context) {
            self.tags.context = Some(context);
            self.tags.observed = 0;
            let c = self.tags.controller.as_mut().unwrap();
            if let Err(error) = c.bind(Some(context)).and_then(|_| c.refresh()) { self.tag_failure(error, cx); return; }
        }
        // Controller::blocking excludes only read-only Revision/Rows requests. Its
        // poll bool still means completion, not a visible-state change.
        let c = self.tags.controller.as_ref().unwrap();
        let revision_before = c.catalog().map(|s| s.revision);
        let idle_revision = c.busy() && !c.blocking() && revision_before.is_some()
            && self.tags.catalog.as_ref().map(|s| s.revision) == revision_before
            && self.tags.error.is_empty() && self.tags.mutation.is_none()
            && !self.tags.search_pending && !self.tags.pending_capture && !self.tags.search_needed
            && self.tags.locations.is_empty() && self.tags.observed == 0 && !self.tags.receipt_retry
            && self.tags.seen_locations == self.operations.read(cx).revision;
        let completed = match self.tags.controller.as_mut().unwrap().poll(Some(context)) {
            Ok(completed) => completed,
            Err(error) => {
                let retry = self.tags.observed > 0 && !self.tags.receipt_retry;
                self.tags.observed = 0;
                if retry {
                    self.tags.receipt_retry = true;
                    if let Err(error) = self.tags.controller.as_mut().unwrap().refresh() { self.tag_failure(error, cx); }
                } else { self.tag_failure(error, cx); }
                return;
            }
        };
        let mut definition_saved = false;
        let mut type_saved = false;
        let mut result_removed = false;
        if completed {
            let c = self.tags.controller.as_ref().unwrap();
            if let Some(catalog) = c.catalog() {
                let changed = self.tags.catalog.as_ref().map(|s| s.revision) != Some(catalog.revision);
                self.tags.catalog = Some(catalog.clone());
                if changed {
                    // Revision invalidates all labels; requeue the current bounded page below.
                    self.tags.row_labels.reconcile(catalog.revision, std::iter::empty());
                    self.accessibility_epoch += 1;
                    record(serde_json::json!({"event":"tag_catalog","revision":catalog.revision,
                        "tags":catalog.tags.iter().map(|t|serde_json::json!({"id":t.id,"name":t.name,"color":t.color})).collect::<Vec<_>>()}));
                    if let Mode::Results(scope) = self.tags.mode {
                        result_removed = !catalog.contains_scope(scope);
                        self.tags.entries.clear(); self.tags.unavailable.clear(); self.tags.cursor = None;
                        self.tags.search_needed = true; self.tags.append = false;
                    }
                }
            }
            if let Some(rows)=c.rows() {
                if self.tags.row_labels.accept(rows) { self.accessibility_epoch += 1; cx.notify(); }
            }
            if !c.busy() {
                if let Some(action) = self.tags.mutation.take() {
                    self.tags.notice = fm_settings::localization::tr(
                        if action == "type" { "已保存" } else { "标签已保存" }
                    ).into();
                    definition_saved = action == "definition";
                    type_saved = action == "type";
                    if action == "reorder" { self.tags.preview_order = None; }
                    if action == "delete" {
                        if let Some(catalog) = &self.tags.catalog {
                            if let Some(batch) = self.tags.batch.as_mut() {
                                batch.selected.retain(|id| catalog.tags.iter().any(|tag| tag.id == *id));
                            }
                            if self.tags.editing.is_some_and(|id| !catalog.contains_scope(Scope::Tag(id))) {
                                self.tags.editing = None;
                                self.tags.show_definition = false;
                            }
                        }
                    }
                    record(serde_json::json!({"event":"tag_saved","action":action,"revision":self.tags.catalog.as_ref().map(|s|s.revision)}));
                    if self.tags.observed > 0 {
                        self.tags.locations.drain(..self.tags.observed.min(self.tags.locations.len()));
                        self.tags.observed = 0;
                        self.tags.receipt_retry = false;
                    }
                }
                if self.tags.search_pending {
                    if let Some(page) = c.results() {
                        self.accessibility_epoch += 1;
                        if !self.tags.append { self.tags.entries.clear(); self.tags.unavailable.clear(); }
                        self.tags.entries.extend(page.entries.clone());
                        self.tags.unavailable.extend(page.unavailable.clone());
                        self.tags.cursor = page.next.clone(); self.tags.search_pending = false;
                        self.tags.search_needed = false;
                        let tag = match page.scope { Scope::Tag(id) => Some(id), _ => None };
                        record(serde_json::json!({"event":"tag_results","tag":tag,"scope":format!("{:?}", page.scope),"revision":page.revision,
                            "available":self.tags.entries.len(),"unavailable":self.tags.unavailable.len(),"more":page.next.is_some(),
                            "files":self.tags.entries.iter().map(|e|e.file.clone()).collect::<Vec<_>>()}));
                    }
                }
            }
            // Always finish host bookkeeping above and queued work below.
            // Suppress only the no-work, successful unchanged Revision case.
            if !idle_revision || c.busy() || c.catalog().map(|s| s.revision) != revision_before {
                cx.notify();
            }
        }
        if result_removed {
            self.close_tag_page(cx);
        }
        if type_saved {
            self.tags.type_editor = None;
            self.tags.show_definition = false;
            self.tags.focus_pending = false;
            if let Some(field) = self.tags.input.take() { field.update(cx, |input, cx| input.retire(cx)); }
        }
        if definition_saved {
            if let Some(name) = self.tags.assign_created_tag.take() {
                let tag = self.tags.catalog.as_ref().and_then(|catalog| catalog.tags.iter().find(|tag| tag.name == name));
                if let Some(tag) = tag {
                    match self.tags.controller.as_mut().unwrap().assign(vec![tag.id], metadata::Assignment::Add) {
                        Ok(()) => {
                            self.tags.mutation = Some("assignment");
                            self.tags.notice = fm_settings::localization::tr("正在添加标签…").into();
                        }
                        Err(error) => { self.tag_failure(error, cx); return; },
                    }
                }
            }
            if self.tags.inline_definition {
                self.close_tag_page(cx);
            } else {
                self.tags.editing = None;
                self.replace_tag_input(TextBuffer::default(), cx);
                if self.tags.mode == Mode::Manage {
                    self.tags.show_definition = false;
                    self.tags.focus_pending = false;
                }
            }
        }
        // Every host follows confirmed receipts. Repeated observations are idempotent;
        // revision conflicts retain this queue for an explicit refresh/retry.
        let hub = self.operations.read(cx);
        if self.tags.observed == 0 {
        for (revision, changes) in &hub.locations {
            if *revision <= self.tags.seen_locations { continue; }
            for file in same_identity_destinations(changes) {
                self.tags.locations.retain(|f| f.id != file.id);
                self.tags.locations.push(file);
            }
        }
        self.tags.seen_locations = hub.revision;
        }
        self.reconcile_tag_rows(cx);
        if !self.tags.ready() { return; }
        let result = if self.tags.pending_capture {
            let capture = self.tags.capture.as_ref().unwrap();
            self.tags.pending_capture = false;
            self.tags.controller.as_mut().unwrap().capture_selection(&capture.model, capture.context, capture.files.clone())
        } else if !self.tags.locations.is_empty() && self.tags.mode != Mode::Selection {
            let files = self.tags.locations.iter().take(metadata::FILE_BATCH_LIMIT).cloned().collect::<Vec<_>>();
            self.tags.observed = files.len(); self.tags.mutation = Some("observe");
            self.tags.controller.as_mut().unwrap().observe_locations(files)
        } else if self.tags.search_needed {
            self.submit_tag_search(cx)
        } else if self.tags.last_probe.elapsed() >= Duration::from_secs(1) && !self.tags.controller.as_ref().unwrap().busy() {
            self.tags.last_probe = Instant::now();
            self.tags.controller.as_mut().unwrap().check_revision()
        } else if !self.tags.controller.as_ref().unwrap().busy()
            && self.tags.catalog.as_ref().is_some_and(|catalog| !catalog.tags.is_empty()) {
            let missing=self.tags.row_labels.missing();
            if missing.is_empty() { return; }
            self.tags.controller.as_mut().unwrap().project_rows(missing)
        } else { return; };
        if let Err(error) = result { self.tag_failure(error, cx); }
    }
    pub(crate) fn retry_tags(&mut self, cx: &mut Context<Self>) {
        if !self.tag_capture_current(cx) { return; }
        self.tags.error.clear(); self.tags.notice.clear(); self.tags.observed = 0;
        if let Some(c) = self.tags.controller.as_mut() {
            if !c.blocking() { if let Err(error) = c.refresh() { self.tag_failure(error, cx); } }
        }
        self.tags.search_needed = matches!(self.tags.mode, Mode::Results(_));
        self.tags.append = false;
        cx.notify();
    }
    fn save_tag_definition(&mut self, cx: &mut Context<Self>) {
        if !self.tags.show_definition || !self.tags.ready() || !self.tag_capture_current(cx) { return; }
        let Some(input) = &self.tags.input else { return; };
        let input = input.read(cx);
        if input.buffer.marked.is_some() { return; }
        let name = input.buffer.text.trim().to_owned();
        if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
            self.tags.notice = fm_settings::localization::tr("请输入 1–64 个字符的标签名称。").into();
            cx.notify();
            return;
        }
        let key = name.to_lowercase();
        if self.tags.catalog.as_ref().is_some_and(|catalog| catalog.tags.iter().any(|tag|
            Some(tag.id) != self.tags.editing && tag.name.trim().to_lowercase() == key)) {
            self.tags.notice = fm_settings::localization::tr("已有同名标签，可以直接选择它。").into();
            cx.notify();
            return;
        }
        let color = self.tags.color;
        let assign = self.tags.mode == Mode::Selection && self.tags.editing.is_none();
        if assign && self.tags.controller.as_ref().unwrap().selection().is_none() { return; }
        let created = assign.then(|| name.clone());
        let command = commands::Command::SaveDefinition {
            id: self.tags.editing, name, color, type_id: self.tags.definition_type,
        };
        match self.tags.controller.as_mut().unwrap().edit_catalog(command) {
            Ok(()) => { self.tags.mutation = Some("definition"); self.tags.assign_created_tag = created; self.tags.notice = fm_settings::localization::tr("正在保存…").into(); }
            Err(error) => self.tag_failure(error, cx),
        }
        cx.notify();
    }
    fn edit_tag_definition(&mut self, id: i64, cx: &mut Context<Self>) {
        if !self.tags.ready() || !self.tag_capture_current(cx) || matches!(self.tags.mode, Mode::Closed | Mode::Results(_)) { return; }
        let Some(tag) = self.tags.catalog.as_ref().and_then(|c|c.tags.iter().find(|t|t.id==id)).cloned() else { return; };
        self.tags.notice.clear();
        self.tags.type_editor = None;
        self.tags.show_definition = true;
        self.tags.definition_type = self.tags.catalog.as_ref().and_then(|c| c.tag_type(id));
        self.tags.editing = Some(id); self.tags.color = tag.color;
        self.replace_tag_input(definition_buffer(tag.name), cx);
        cx.notify();
    }
    fn can_start_settings_tag_form(&self) -> bool {
        self.tag_settings_active() && self.tags.error.is_empty() && self.tags.mutation.is_none()
    }

    fn new_tag_definition(&mut self, cx: &mut Context<Self>) {
        if !self.tag_capture_current(cx) || matches!(self.tags.mode, Mode::Closed | Mode::Results(_)) { return; }
        self.new_tag_for_type(None, cx);
    }

    fn new_tag_for_type(&mut self, id: Option<i64>, cx: &mut Context<Self>) {
        // The Settings form can open during a catalog refresh. Saving still
        // waits for the controller's accepted catalog and current context.
        if !self.tags.ready() && !(id.is_none() && self.can_start_settings_tag_form()) { return; }
        self.tags.notice.clear();
        self.tags.type_editor = None;
        self.tags.batch = None;
        self.tags.definition_type = id;
        self.tags.show_definition = true;
        self.tags.editing = None;
        self.replace_tag_input(TextBuffer::default(), cx);
        cx.notify();
    }
    fn delete_tag_definition(&mut self, cx: &mut Context<Self>) {
        if !self.tags.ready() { return; }
        let Some(id) = self.tags.editing else { return; };
        self.delete_catalog_tags(vec![id], self.tags.catalog.as_ref().unwrap().revision, cx);
    }
    pub(crate) fn tag_removal_revision(&self, id: i64) -> Option<u64> {
        let catalog = self.tags.catalog.as_ref().filter(|_| self.tags.ready())?;
        catalog.contains_scope(Scope::Tag(id)).then_some(catalog.revision)
    }
    pub(crate) fn tag_deletions(&self) -> &[metadata::TagDeletion] {
        self.tags.catalog.as_ref().map_or(&[], |catalog| &catalog.deletions)
    }
    pub(crate) fn tag_history_idle(&self) -> bool { self.tags.ready() }
    pub(crate) fn tag_deletion_pending(&self) -> bool {
        matches!(self.tags.mutation, Some("delete" | "restore-deletion"))
    }
    pub(crate) fn undo_tag_deletion(&mut self, event: i64, cx: &mut Context<Self>) {
        if self.tag_deletions().iter().any(|row| row.id == event && !row.restored) {
            self.queue_tag_catalog_edit(commands::Command::RestoreDeletedTags { event }, "restore-deletion", cx);
        }
    }
    pub(crate) fn delete_catalog_tags(&mut self, ids: Vec<i64>, revision: u64, cx: &mut Context<Self>) {
        if self.tags.catalog.as_ref().is_none_or(|c| c.revision != revision) {
            self.tag_failure("标签已变化，请刷新后重试".into(), cx);
            return;
        }
        self.queue_tag_catalog_edit(commands::Command::DeleteTags { ids }, "delete", cx);
    }
    fn queue_tag_catalog_edit(&mut self, command: commands::Command, action: &'static str, cx: &mut Context<Self>) -> bool {
        if !self.tags.ready() || !self.tag_capture_current(cx) { return false; }
        match self.tags.controller.as_mut().unwrap().edit_catalog(command) {
            Ok(()) => {
                self.tags.mutation = Some(action);
                self.tags.notice.clear();
                cx.notify();
                true
            }
            Err(error) => { self.tag_failure(error, cx); false }
        }
    }
    fn edit_tag_type(&mut self, id: Option<i64>, cx: &mut Context<Self>) {
        if !self.tags.ready() || self.tags.mode != Mode::Manage || self.tags.inline_definition { return; }
        let item = id.and_then(|id| self.tags.catalog.as_ref()?.types.iter().find(|item| item.id == id));
        let title = item.map_or_else(String::new, |item| item.name.clone());
        let icon = item.map_or_else(|| "tag".to_owned(), |item| item.icon.clone());
        let query = cx.new(|cx| {
            let mut field = input::Input::new("搜索图标", self.theme.clone(), cx);
            field.role = input::InputRole::MenuFilter;
            field.chrome = false;
            field
        });
        cx.observe(&query, |host, field, cx| {
            if let Some(editor) = host.tags.type_editor.as_mut().filter(|editor| editor.query == field) {
                editor.page = 0;
                cx.notify();
            }
        }).detach();
        self.tags.notice.clear();
        self.tags.show_definition = false;
        self.tags.type_editor = Some(TypeEditor { id, icon, page: 0, query });
        self.replace_tag_input(definition_buffer(title), cx);
        cx.notify();
    }
    fn save_tag_type(&mut self, cx: &mut Context<Self>) {
        let (Some(editor), Some(field), Some(catalog)) = (&self.tags.type_editor, &self.tags.input, &self.tags.catalog) else { return; };
        let buffer = &field.read(cx).buffer;
        if buffer.marked.is_some() { return; }
        let name = buffer.text.trim();
        let error = if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
            Some(fm_settings::localization::tr("请输入 1–64 个字符的类型名称。"))
        } else if name == "未分类" || catalog.types.iter().any(|item| Some(item.id) != editor.id && item.name.to_lowercase() == name.to_lowercase()) {
            Some(fm_settings::localization::tr("已有同名类型。"))
        } else { None };
        if let Some(error) = error {
            self.tags.notice = error.into();
            cx.notify();
            return;
        }
        let command = commands::Command::SaveType { id: editor.id, name: name.to_owned(), icon: editor.icon.clone() };
        self.queue_tag_catalog_edit(command, "type", cx);
    }
    fn close_catalog_form(&mut self, cx: &mut Context<Self>) {
        if self.tags.mutation.is_none() {
            self.tags.notice.clear();
        }
        self.tags.type_editor = None;
        self.tags.show_definition = false;
        self.tags.editing = None;
        self.tags.focus_pending = false;
        if let Some(field) = self.tags.input.take() { field.update(cx, |input, cx| input.retire(cx)); }
        cx.notify();
    }
    fn toggle_file_tag(&mut self, id: i64, revision: u64, cx: &mut Context<Self>) {
        if !self.tags.ready() || !self.tag_capture_current(cx) || !self.tag_selection_visible() { return; }
        let c = self.tags.controller.as_mut().unwrap();
        let Some(selection) = c.selection() else { return; };
        if selection.revision != revision { self.tag_failure(fm_settings::localization::tr("标签已变化，请刷新后重试").into(), cx); return; }
        let mode = if selection.assigned_count(id) == selection.files.len() { metadata::Assignment::Remove } else { metadata::Assignment::Add };
        match c.assign(vec![id], mode) {
            Ok(()) => { self.tags.mutation = Some("assignment"); self.tags.notice.clear(); }
            Err(error) => self.tag_failure(error, cx),
        }
        cx.notify();
    }
    fn search_tag_first(&mut self, cx: &mut Context<Self>) {
        if !self.tags.ready() || self.tags.result_edit.is_some() { return; }
        self.tags.result_selected.clear();
        self.tags.result_anchor = None;
        self.tags.append = false; self.tags.cursor = None; self.tags.search_needed = true;
        cx.notify();
    }
    fn submit_tag_search(&mut self, cx: &App) -> Result<(), String> {
        let Mode::Results(scope) = self.tags.mode else { self.tags.search_needed = false; return Ok(()); };
        let text = self.tags.input.as_ref().map(|input| input.read(cx).buffer.text.clone()).unwrap_or_default();
        // Input is copied by the host before this method; no file access occurs here.
        let request = search::Request { scope, text, after: if self.tags.append { self.tags.cursor.clone() } else { None }, limit: 128 };
        self.tags.controller.as_mut().unwrap().search(request)?;
        self.tags.search_pending = true; self.tags.search_needed = false;
        Ok(())
    }
    pub(crate) fn tag_result_files(&self, file: &LocatedFile) -> Vec<LocatedFile> {
        if !self.tags.result_selected.contains(&file.id) { return vec![file.clone()]; }
        self.tags.entries.iter().filter(|entry| self.tags.result_selected.contains(&entry.file.id))
            .map(|entry| entry.file.clone()).collect()
    }
    pub(crate) fn tag_catalog_entries(&self) -> Vec<(i64, String, u32)> {
        self.tags.catalog.as_ref().map(|c| {
            c.tags.iter().map(|t| (t.id, t.name.clone(), t.color)).collect()
        }).unwrap_or_default()
    }
    fn tag_result_capture_current(&self, scope: Scope, revision: u64, files: &[LocatedFile]) -> bool {
        self.tags.mode == Mode::Results(scope) && self.tags.result_edit.is_none() && self.tags.ready()
            && self.tags.catalog.as_ref().is_some_and(|catalog| catalog.revision == revision)
            && !files.is_empty() && files.len() <= metadata::FILE_BATCH_LIMIT
            && files.iter().all(|file| self.tags.entries.iter().any(|entry| entry.file == *file))
    }
    pub(crate) fn edit_tagged_files(&mut self, file: LocatedFile, revision: u64, cx: &mut Context<Self>) {
        let Mode::Results(scope) = self.tags.mode else { return; };
        let files = self.tag_result_files(&file);
        if !self.tag_result_capture_current(scope, revision, &files) { return; }
        match self.tags.controller.as_mut().unwrap().capture_result_selection(revision, files.clone()) {
            Ok(()) => {
                self.tags.result_edit = Some(files);
                self.tags.notice.clear();
                self.accessibility_epoch += 1;
                record(serde_json::json!({"event":"tag_editor_open","selected":self.tags.result_edit.as_ref().unwrap().len(),"revision":revision}));
                cx.notify();
            }
            Err(error) => self.tag_failure(error, cx),
        }
    }
    pub(crate) fn open_tag_for_located_files(&mut self, files: Vec<LocatedFile>, cx: &mut Context<Self>) {
        if files.is_empty() || files.len() > metadata::FILE_BATCH_LIMIT { return; }
        if self.tags.controller.is_none() { self.poll_tags(cx); }
        let Some(revision) = self.tags.catalog.as_ref().map(|c| c.revision) else {
            self.operation_notice(fm_settings::localization::tr("标签暂不可用").into(), cx);
            return;
        };
        if !self.tags.ready() {
            self.operation_notice(fm_settings::localization::tr("标签暂不可用").into(), cx);
            return;
        }
        self.close_chrome_menu();
        self.collection.set_open(false, false);
        self.tags.capture = None;
        self.tags.pending_capture = false;
        self.tags.show_definition = true;
        self.tags.editing = None;
        self.tags.error.clear();
        self.tags.notice.clear();
        self.replace_tag_input(TextBuffer::default(), cx);
        match self.tags.controller.as_mut().unwrap().capture_result_selection(revision, files.clone()) {
            Ok(()) => {
                self.tags.result_edit = Some(files);
                self.accessibility_epoch += 1;
                record(serde_json::json!({"event":"tag_editor_open","selected":self.tags.result_edit.as_ref().unwrap().len(),"revision":revision}));
                cx.notify();
            }
            Err(error) => self.tag_failure(error, cx),
        }
    }
    pub(crate) fn refresh_tag_catalog(&mut self, cx: &mut Context<Self>) {
        if let Some(controller) = self.tags.controller.as_mut() {
            let _ = controller.refresh();
            cx.notify();
        }
    }
    fn close_tag_card(&mut self, cx: &mut Context<Self>) {
        if self.tags.result_edit.take().is_some() {
            if let Some(controller) = self.tags.controller.as_mut() { controller.clear_selection(); }
            if self.tags.mode == Mode::Closed {
                if let Some(field) = self.tags.input.take() {
                    field.update(cx, |input, cx| input.retire(cx));
                }
                self.tags.show_definition = false;
            }
            self.accessibility_epoch += 1;
            cx.notify();
        } else { self.close_tag_page(cx); }
    }
    fn drop_tagged_files(&mut self, drag: &TaggedFileDrag, to: i64, cx: &mut Context<Self>) {
        if drag.owner != cx.entity_id().as_u64() || drag.epoch != self.tags.epoch
            || drag.scope == Scope::Tag(to) || !self.tag_result_capture_current(drag.scope, drag.revision, &drag.files)
        { return; }
        let from = match drag.scope { Scope::Tag(id) => Some(id), Scope::Type { .. } => None };
        match self.tags.controller.as_mut().unwrap().assign_result_tag(drag.revision, drag.files.clone(), from, to) {
            Ok(()) => {
                self.tags.mutation = Some("assignment");
                self.tags.result_selected.clear();
                cx.notify();
            }
            Err(error) => self.tag_failure(error, cx),
        }
    }
    fn open_tag_result(&mut self, file: LocatedFile, revision: u64, cx: &mut Context<Self>) {
        self.tag_result_action(file, revision, SystemCommand::Open, cx);
    }
    pub(crate) fn tag_result_action(&mut self, file: LocatedFile, revision: u64, command: SystemCommand, cx: &mut Context<Self>) {
        if !self.tags.ready() || self.tags.catalog.as_ref().map(|c|c.revision) != Some(revision)
            || !self.tags.entries.iter().any(|entry| entry.file == file) { return; }
        if !matches!(self.tags.mode, Mode::Results(_)) { return; }
        if command == SystemCommand::Open && self.tags.entries.iter().any(|entry| entry.file == file && entry.is_dir) {
            self.close_tag_page(cx);
        }
        let request = SystemRequest { schema: SYSTEM_COMMAND_SCHEMA, id: next(), origin: CommandOrigin::Sidebar,
            session: self.tabs[self.active].session.id, command, files: vec![file] };
        self.operations.update(cx, |hub, cx| hub.system(request, self.native_handle, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::same_identity_destinations;
    use fm_contracts::{FileId, LocatedFile};
    use std::path::PathBuf;
    #[test]
    fn rename_receipts_preserve_identity_but_replacements_and_copies_do_not_inherit() {
        let old = LocatedFile { id: FileId { volume: 1, object: 10 }, path: PathBuf::from("C:\\owned\\old.txt") };
        let renamed = LocatedFile { id: old.id, path: PathBuf::from("C:\\owned\\new.txt") };
        let replacement = LocatedFile { id: FileId { volume: 1, object: 11 }, path: old.path.clone() };
        let changes = vec![fm_application::LocationChange { source: old.clone(), destination: Some(renamed.clone()) },
            fm_application::LocationChange { source: old.clone(), destination: Some(replacement) },
            fm_application::LocationChange { source: old, destination: None }];
        assert_eq!(same_identity_destinations(&changes), vec![renamed]);
    }
}

#[cfg(test)]
mod input_lifecycle_tests;
