//! Shared file data behind the existing Inspector/card presentation.
//! No filesystem/tag writes or command execution are performed by this adapter.
use crate::*;
use fm_application::preview_model as model;
use std::{cell::RefCell, rc::Rc};

pub(crate) type Shared = Rc<RefCell<Controller>>;
#[cfg(test)]
#[path = "selected_file_r5_tests.rs"]
mod r5_tests;
struct InFlight { request: model::Request, ticket: Ticket, cancel: Cancel }
pub(crate) struct Controller {
    pub model: model::Host,
    pub(crate) inspector_images: crate::preview_window::markdown_view::ImageCache,
    pub(crate) markdown_navigation: crate::preview_window::markdown_view::Navigation,
    image_cleanup_owners: std::collections::BTreeSet<gpui::EntityId>,
    scope: u64,
    requests: Vec<InFlight>,
    native_wakes: std::collections::BTreeMap<u64, fm_application::RuntimeWakeHandle>,
    pub owner: Option<WeakEntity<Browser>>,
    tags: Option<fm_application::tag_commands::Service>,
    tag_context: Option<fm_application::tag_commands::Context>,
    tag_pending: Option<(Option<model::Request>, fm_application::tag_commands::Pending)>,
    tag_selection: Option<model::Selection>,
    tag_revision: Option<u64>,
    tag_epoch: u64,
    tag_checked: Instant,
    tag_failed: bool,
    tag_changed: bool,
}
impl Default for Controller {
    fn default() -> Self { Self { model: Default::default(), inspector_images: Default::default(), markdown_navigation: Default::default(), image_cleanup_owners: Default::default(), scope: next(), requests: Vec::new(), native_wakes: Default::default(), owner: None, tags: None, tag_context: None, tag_pending: None, tag_selection: None, tag_revision: None, tag_epoch: 0, tag_checked: Instant::now(), tag_failed: false, tag_changed: false } }
}
impl Drop for Controller {
    fn drop(&mut self) { for pending in &self.requests { pending.cancel.cancel(); } }
}
impl Controller {
    pub fn preview_budget(&self) -> (usize, usize) { (self.model.retained_bytes(), self.model.pinned_count()) }
    pub fn register_native_wake(&mut self, id: u64, wake: fm_application::RuntimeWakeHandle) { self.native_wakes.insert(id, wake); }
    fn wake_native_cards(&self) { for wake in self.native_wakes.values() { wake.notify(); } }
    pub fn retain_native(&mut self, id: u64, pinned: bool, bytes: usize) -> bool {
        let before = self.preview_budget();
        let accepted = self.model.retain_native(id, pinned, bytes).is_ok();
        if self.preview_budget() != before { self.wake_native_cards(); }
        accepted
    }
    pub fn release_native(&mut self, id: u64) {
        self.native_wakes.remove(&id);
        let before = self.preview_budget();
        self.model.release_native(id);
        if self.preview_budget() != before { self.wake_native_cards(); }
    }
    /// Read projection uses the existing bounded tag service and captured FileId.
    /// It never grants mutation permission or resolves a file from its path.
    fn poll_tag_projection(&mut self) {
        use fm_application::tag_commands::{self as commands, Command, Reply};
        let selection = self.current().map(|v| v.selection.clone());
        if selection != self.tag_selection {
            self.tag_pending = None; self.tag_revision = None; self.tag_failed = false;
            self.tag_epoch = self.tag_epoch.wrapping_add(1).max(1);
            self.tag_selection = selection.clone();
            self.tag_context = selection.as_ref().map(|_| commands::Context { owner: self.scope,
                ticket: Ticket { session: self.scope, lane: Lane::Query, generation: self.tag_epoch },
                view_revision: 0, selection_epoch: self.tag_epoch });
            if let Some(service) = &mut self.tags { let _ = service.bind(self.tag_context); }
        }
        let Some(selection) = selection else { return; };
        if self.tag_failed { return; }
        if self.tags.is_none() {
            match commands::Service::start(fm_application::data_directory()) {
                Ok(mut service) => { let _ = service.bind(self.tag_context); self.tags = Some(service); }
                Err(error) => { self.tag_error(error); return; }
            }
        }
        if let Some((request, pending)) = &mut self.tag_pending {
            match self.tags.as_mut().unwrap().poll(pending, self.tag_context) {
                Ok(Some(delivery)) => {
                    let request = request.clone(); self.tag_pending = None; self.tag_checked = Instant::now();
                    match delivery.result {
                        Ok(Reply::Tags { revision, items }) => {
                            let tags = items.into_iter().find(|(id, _)| id.volume == selection.file.volume && id.object == selection.file.object)
                                .map(|(_, tags)| tags.into_iter().map(|tag| model::Tag { id: tag.id, label: tag.name, color_rgb: Some(tag.color) }).collect()).unwrap_or_default();
                            if let Some(request) = request {
                                match self.model.complete(&request, model::Update::Tags(model::Field::Ready(tags))) {
                                    Ok(true) => { self.tag_revision = Some(revision); self.tag_changed = true; }
                                    Ok(false) => {}
                                    Err(error) => self.tag_error(format!("Tag projection rejected: {error:?}")),
                                }
                            }
                        }
                        Ok(Reply::Revision(revision)) => { if self.tag_revision != Some(revision) { self.tag_revision = None; } }
                        Ok(_) => self.tag_error("Unexpected tag projection reply".into()),
                        Err(error) => self.tag_error(error),
                    }
                }
                Ok(None) => return,
                Err(error) => { self.tag_pending = None; self.tag_error(error); return; }
            }
        }
        if self.tag_failed || self.tag_pending.is_some() { return; }
        let request = if self.tag_revision.is_none() { self.model.data.begin(model::DataLane::Tags).ok() } else { None };
        let command = if request.is_some() {
            Command::TagsFor { identities: vec![FileId { volume: selection.file.volume, object: selection.file.object }] }
        } else if self.tag_revision.is_some() && self.tag_checked.elapsed() >= Duration::from_secs(1) { Command::Revision } else { return; };
        match self.tags.as_mut().unwrap().submit(self.tag_context.unwrap(), 0, command) {
            Ok(pending) => self.tag_pending = Some((request, pending)),
            Err(error) => self.tag_error(error),
        }
    }
    fn tag_error(&mut self, mut error: String) {
        self.tag_pending = None; self.tag_failed = true; self.tag_changed = true;
        if error.len() > 4096 { let mut end = 4096; while !error.is_char_boundary(end) { end -= 1; } error.truncate(end); }
        if let Ok(request) = self.model.data.begin(model::DataLane::Tags) { let _ = self.model.complete(&request, model::Update::Tags(model::Field::Failed(error))); }
    }
    fn sweep(&mut self) {
        let cancelled: Vec<_> = self.requests.iter().filter(|p| p.cancel.is_cancelled() && self.model.data.accepts(&p.request)).map(|p| p.request.lane).collect();
        for lane in cancelled { self.model.data.cancel_lane(lane); }
        self.requests.retain(|pending| {
            if pending.request.cancel.cancelled() { pending.cancel.cancel(); false } else { true }
        });
    }
    pub fn begin(&mut self, ticket: Ticket, cancel: Cancel, lane: model::DataLane) -> bool {
        let Ok(request) = self.model.data.begin(lane) else { return false; };
        self.sweep(); self.requests.push(InFlight { request, ticket, cancel }); self.wake_native_cards(); true
    }
    pub fn suspend(&mut self, ticket: Ticket) {
        if let Some(index) = self.requests.iter().position(|p| p.ticket == ticket) {
            let pending = self.requests.remove(index); pending.cancel.cancel();
            if self.model.data.accepts(&pending.request) { self.model.data.cancel_lane(pending.request.lane); }
            self.wake_native_cards();
        }
    }
    /// A newly pinned card keeps its own worker; it no longer publishes to active data.
    pub fn detach(&mut self, ticket: Ticket) {
        if let Some(index) = self.requests.iter().position(|pending| pending.ticket == ticket) {
            let pending = self.requests.remove(index);
            // Revoke only the shared-model request; the independent native worker
            // remains owned by the pinned card's Session until close/retarget.
            if self.model.data.accepts(&pending.request) { self.model.data.cancel_lane(pending.request.lane); }
            self.wake_native_cards();
        }
    }
    fn complete(&mut self, ticket: Ticket, update: model::Update) -> bool {
        self.sweep();
        let Some(index) = self.requests.iter().position(|p| p.ticket == ticket) else { return false; };
        let pending = &self.requests[index];
        if pending.cancel.is_cancelled() { return false; }
        let accepted = self.model.complete(&pending.request, update).unwrap_or(false);
        if accepted { self.requests.remove(index); self.wake_native_cards(); }
        accepted
    }
    pub fn finish(&mut self, ticket: Ticket, value: model::Preview) -> bool {
        self.complete(ticket, model::Update::Preview(model::Field::Ready(value)))
    }
    pub fn finish_tags(&mut self, ticket: Ticket, value: model::Field<Vec<model::Tag>>) -> bool {
        self.complete(ticket, model::Update::Tags(value))
    }
    pub fn finish_metadata(&mut self, ticket: Ticket, value: model::Metadata) -> bool {
        self.complete(ticket, model::Update::Metadata(value))
    }
    pub fn current(&self) -> Option<std::sync::Arc<model::SelectedFile>> { self.model.data.current() }
    pub fn set_document_mode(&mut self, mode: model::markdown::Mode) {
        self.model.data.view.document.set_mode(mode);
    }
    pub fn document_mode(&self) -> model::markdown::Mode { self.model.data.view.document.mode }
    /// Capabilities come from the existing captured command/menu context.
    pub fn capabilities(&mut self, selection: &model::Selection, value: model::Capabilities) -> bool {
        let Some(current) = self.current().filter(|s| &s.selection == selection) else { return false; };
        let mut current = (*current).clone(); current.capabilities = value;
        self.model.select(Some(current)).is_ok()
    }
}

pub(crate) fn selected(entry: &Entry, owner: model::Owner, capabilities: model::Capabilities) -> model::SelectedFile {
    let metadata = model::Metadata {
        name: entry.name.clone(), size: (!entry.is_dir && (!matches!(entry.details.verification, EntryVerification::Failed(_)) || crate::directory_read_status::retained_metadata_fields(&entry.details.verification,entry.details.attributes))).then_some(entry.size),
        modified_ms: Some(entry.modified_ms), created_ms: entry.details.created_ms,
        accessed_ms: entry.details.accessed_ms, attributes: entry.details.attributes,
        dimensions: None,
        verification: match &entry.details.verification {
            EntryVerification::HandleVerified => model::Verification::HandleVerified,
            EntryVerification::DirectorySnapshot => model::Verification::DirectorySnapshot,
            EntryVerification::Failed(_) => model::Verification::Failed,
        },
        notice: crate::directory_read_status::notice(&entry.details.verification),
    };
    model::SelectedFile::captured(model::Selection {
        owner,
        file: model::FileKey { volume: entry.file.id.volume, object: entry.file.id.object, path: entry.file.path.clone() },
        version: model::Version { size: entry.size, modified_ms: entry.modified_ms, is_dir: entry.is_dir, is_link: entry.is_link },
    }, metadata, capabilities)
}

/// Called by only the active Browser, including while the Inspector is closed.
/// Peers share this controller and the quick-window handle with their native owner.
pub(crate) fn sync_active(s: &Browser, cx: &mut Context<Browser>) {
    let tab = &s.tabs[s.active];
    let entry = tab.panes.inspector_entry.as_ref().filter(|entry| !tab.sleeping && !tab.unavailable
        && tab.primary.as_ref().is_some_and(|(_, file)| *file == entry.file));
    let tags_changed = {
        let mut controller = s.selected_file.borrow_mut();
        let owner_id = cx.entity_id();
        if controller.image_cleanup_owners.insert(owner_id) {
            let weak = Rc::downgrade(&s.selected_file);
            cx.on_release(move |_, cx| {
                if let Some(shared) = weak.upgrade() {
                    let mut controller = shared.borrow_mut();
                    controller.inspector_images.clear(cx);
                    controller.image_cleanup_owners.remove(&owner_id);
                }
            }).detach();
        }
        let previous_budget = controller.preview_budget();
        let previous_selection = controller.current().map(|current| current.selection.clone());
        controller.owner = Some(cx.entity().downgrade());
        let owner = model::Owner { window: controller.scope, tab: super::tab_panes::owner_session(s), pane: tab.session.id };
        let captured = entry.map(|entry| {
            let mut captured = selected(entry, owner, Default::default());
            if let Some(current) = controller.current().filter(|c| c.selection == captured.selection) {
                captured.capabilities = current.capabilities.clone();
            }
            captured
        });
        if controller.model.select(captured).is_err() { controller.model.invalidate(); }
        if controller.current().map(|current| current.selection.clone()) != previous_selection {
            controller.inspector_images.clear(cx);
        }
        controller.sweep();
        controller.poll_tag_projection();
        if controller.preview_budget() != previous_budget { controller.wake_native_cards(); }
        std::mem::take(&mut controller.tag_changed)
    };
    if tags_changed { cx.notify(); }
    let handle = *s.quick_preview.borrow();
    if let Some(handle) = handle {
        let source = s.preview_selection.clone();
        let data = s.selected_file.clone();
        let return_focus = crate::preview_return_focus(s.session_window, cx.entity().downgrade());
        let _ = handle.update(cx, |card, _, cx| { card.bind_source(source, data, return_focus, cx); });
        // A changed selection invalidates the old card navigation in bind_source.
        // Rebind only after that invalidation, using the current view ticket/revision.
        s.sync_preview_navigation(cx);
    }
}

pub(crate) fn begin(s: &Browser, ticket: Ticket, cancel: Cancel, lane: model::DataLane) {
    let _ = s.selected_file.borrow_mut().begin(ticket, cancel, lane);
}
pub(crate) fn is_active(s: &Browser) -> bool { super::shared_inspector::active(s) }
pub(crate) fn document_mode(s: &Browser, cx: &App) -> model::markdown::Mode {
    if let Some((_, file)) = s.tabs[s.active].primary.as_ref() {
        if preview_window::is_epub(&file.path) || crate::office_native::eligible(&file.path) {
            return model::markdown::Mode::Rendered;
        }
        if preview_window::json_reader::is_json(&file.path) {
            return preview_window::json_reader::preferred_mode(cx);
        }
        if let Some(mode) = preview_window::markdown_view::preferred_mode(&file.path, cx) {
            return mode;
        }
    }
    s.selected_file.borrow().document_mode()
}

/// Bind the approved host control to this route; the floating card uses the same state.
pub(crate) fn set_document_mode(s: &Browser, mode: model::markdown::Mode, cx: &mut Context<Browser>) {
    let Some(current) = s.selected_file.borrow().current() else { return; };
    if !matches!(current.preview, model::Field::Ready(model::Preview::Markdown(_))) { return; }
    if preview_window::json_reader::is_json(&current.selection.file.path) {
        if s.selected_file.borrow().markdown_navigation.json.available() {
            preview_window::json_reader::save_mode(mode, cx);
            cx.notify();
        }
        return;
    }
    if preview_window::markdown_view::save_mode(&current.selection.file.path, mode, cx) {
        cx.notify();
        return;
    }
    s.selected_file.borrow_mut().set_document_mode(mode);
    let handle = *s.quick_preview.borrow();
    if let Some(handle) = handle { let _ = handle.update(cx, |card, _, cx| card.set_document_mode(mode, cx)); }
    cx.notify();
}

pub(crate) fn result(
    shared: &Shared, ticket: Ticket, text: &UiText,
    document: Option<std::sync::Arc<model::markdown::Document>>,
    dimensions: Option<(u32, u32)>, pages: Option<u32>, page: u32,
) -> bool {
    let value = if let Some(document) = document { model::Preview::Markdown(document) }
        else if let Some(pages) = pages { model::Preview::Pdf { pages, page } }
        else if let Some((width, height)) = dimensions { model::Preview::Raster { width, height } }
        else {
            let mut text = fm_settings::localization::render(text);
            if text.len() > model::markdown::MAX_SOURCE_BYTES {
                let mut end = model::markdown::MAX_SOURCE_BYTES;
                while !text.is_char_boundary(end) { end -= 1; }
                text.truncate(end);
            }
            model::Preview::Text(text.into())
        };
    shared.borrow_mut().finish(ticket, value)
}
