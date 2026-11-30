use super::markdown;
use std::{collections::BTreeMap, path::PathBuf, sync::{Arc, atomic::{AtomicBool, Ordering}}};

pub const MAX_TAGS: usize = 128;
pub const MAX_LABEL_BYTES: usize = 256;
pub const MAX_DETAIL_BYTES: usize = 32 * 1024;
// One host retains at most 32 MiB of decoded content, including bounded PDF pages.
pub const MAX_HOST_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Owner { pub window: u64, pub tab: u64, pub pane: u64 }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileKey { pub volume: u64, pub object: u64, pub path: PathBuf }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Version { pub size: u64, pub modified_ms: u64, pub is_dir: bool, pub is_link: bool }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection { pub owner: Owner, pub file: FileKey, pub version: Version }
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Field<T> { #[default] Unknown, Loading, Ready(T), Failed(String) }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Verification { #[default] DirectorySnapshot, HandleVerified, Failed }
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Metadata {
    pub name: String,
    pub size: Option<u64>,
    pub modified_ms: Option<u64>,
    pub created_ms: Option<u64>,
    pub accessed_ms: Option<u64>,
    pub attributes: Option<u32>,
    pub dimensions: Option<(u32, u32)>,
    pub verification: Verification,
    pub notice: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag { pub id: i64, pub label: String, pub color_rgb: Option<u32> }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Action { Open, OpenInTab, CopyPath, More, EditTags, Properties, QuickPreview }
pub const ACTIONS: [Action; 7] = [Action::Open, Action::OpenInTab, Action::CopyPath, Action::More, Action::EditTags, Action::Properties, Action::QuickPreview];
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Availability { Enabled, Busy, Unverified, Unsupported, #[default] NotProvided }
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// The existing command/menu actor's capture revision, not a new authorization.
    pub revision: u64,
    pub actions: [Availability; 7],
}
impl Capabilities {
    pub fn available(&self, action: Action) -> bool { self.actions[action as usize] == Availability::Enabled }
}
#[derive(Clone, Debug)]
pub enum Preview {
    Text(Arc<str>), Markdown(Arc<markdown::Document>),
    Raster { width: u32, height: u32 },
    Media, Pdf { pages: u32, page: u32 }, Unsupported,
}
#[derive(Clone, Debug)]
pub struct SelectedFile {
    pub selection: Selection,
    pub metadata: Metadata,
    pub capabilities: Capabilities,
    pub tags: Field<Vec<Tag>>,
    pub preview: Field<Preview>,
}
impl SelectedFile {
    pub(crate) fn rebind_metadata(&mut self, new: Self) {
        let dimensions = self.metadata.dimensions;
        if self.metadata.verification != Verification::HandleVerified || new.metadata.verification != Verification::DirectorySnapshot {
            self.metadata = new.metadata;
            if self.metadata.dimensions.is_none() { self.metadata.dimensions = dimensions; }
        }
        self.capabilities = new.capabilities;
    }
    pub fn captured(selection: Selection, metadata: Metadata, capabilities: Capabilities) -> Self {
        Self { selection, metadata, capabilities, tags: Field::Unknown, preview: Field::Unknown }
    }
    pub fn retained_bytes(&self) -> usize {
        self.selection.file.path.as_os_str().len() * 2 + self.metadata.name.capacity()
            + self.metadata.notice.as_ref().map_or(0, String::capacity)
            + tag_bytes(&self.tags) + preview_bytes(&self.preview)
    }
    pub(crate) fn rebound_bytes(&self, new: &Self) -> usize {
        if self.metadata.verification != Verification::HandleVerified || new.metadata.verification != Verification::DirectorySnapshot {
            self.retained_bytes() - metadata_bytes(&self.metadata) + metadata_bytes(&new.metadata)
        } else { self.retained_bytes() }
    }
    pub(crate) fn updated_bytes(&self, update: &Update) -> usize {
        // Clone can shrink String/Vec capacity. Check the incoming owned allocation
        // itself before Store::complete moves it into the current snapshot.
        let (old, new) = match update {
            Update::Preview(value) => (preview_bytes(&self.preview), preview_bytes(value)),
            Update::Metadata(value) => (metadata_bytes(&self.metadata), metadata_bytes(value)),
            Update::Tags(value) => (tag_bytes(&self.tags), tag_bytes(value)),
        };
        self.retained_bytes() - old + new
    }
    fn valid(&self) -> bool {
        self.metadata.name.len() <= 4096 && self.metadata.notice.as_ref().is_none_or(|s| s.len() <= 4096)
            && self.retained_bytes() <= MAX_HOST_BYTES
            && valid_tags(&self.tags) && valid_preview(&self.preview)
    }
}
fn metadata_bytes(value: &Metadata) -> usize { value.name.capacity() + value.notice.as_ref().map_or(0, String::capacity) }
fn tag_bytes(value: &Field<Vec<Tag>>) -> usize {
    match value { Field::Ready(tags) => tags.capacity() * std::mem::size_of::<Tag>() + tags.iter().map(|tag| tag.label.capacity()).sum::<usize>(), Field::Failed(value) => value.capacity(), _ => 0 }
}
fn preview_bytes(value: &Field<Preview>) -> usize {
    match value { Field::Ready(Preview::Markdown(document)) => document.retained_bytes(), Field::Ready(Preview::Text(value)) => value.len(), Field::Failed(value) => value.capacity(), _ => 0 }
}
fn valid_tags(tags: &Field<Vec<Tag>>) -> bool {
    match tags {
        Field::Ready(tags) => tags.len() <= MAX_TAGS && tags.iter().all(|t| !t.label.is_empty() && t.label.len() <= MAX_LABEL_BYTES
            && !t.label.chars().any(char::is_control) && t.color_rgb.is_none_or(|c| c <= 0xff_ffff))
            && tags.iter().map(|t| t.label.len()).sum::<usize>() <= MAX_DETAIL_BYTES,
        Field::Failed(s) => s.len() <= 4096, _ => true,
    }
}
fn valid_preview(preview: &Field<Preview>) -> bool {
    match preview {
        Field::Ready(Preview::Markdown(d)) => d.source.len() <= markdown::MAX_SOURCE_BYTES && d.retained_bytes() <= markdown::MAX_MODEL_BYTES,
        Field::Ready(Preview::Text(s)) => s.len() <= markdown::MAX_SOURCE_BYTES,
        Field::Ready(Preview::Raster { width, height }) => *width > 0 && *height > 0 && (*width as u64) * (*height as u64) <= 8 * 1024 * 1024,
        Field::Ready(Preview::Pdf { pages, page }) => *pages > 0 && *page < *pages,
        Field::Failed(s) => s.len() <= 4096, _ => true,
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group { Basic, Tags, Properties }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetailsState { expanded: [bool; 3], pub document: markdown::ViewState }
impl Default for DetailsState {
    fn default() -> Self { Self { expanded: [true, true, false], document: Default::default() } }
}
impl DetailsState {
    pub fn expanded(&self, group: Group) -> bool { self.expanded[group as usize] }
    pub fn toggle(&mut self, group: Group) { self.expanded[group as usize] = !self.expanded[group as usize]; }
    pub fn reset_document(&mut self) { self.document = Default::default(); }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DataLane { Preview, CardPreview, Metadata, Tags }
#[derive(Clone, Debug)]
pub struct Cancellation(Arc<AtomicBool>);
impl Cancellation {
    pub fn cancelled(&self) -> bool { self.0.load(Ordering::Acquire) }
    fn cancel(&self) { self.0.store(true, Ordering::Release); }
}
#[derive(Clone, Debug)]
pub struct Request {
    pub generation: u64,
    pub selection: Selection,
    pub lane: DataLane,
    pub cancel: Cancellation,
}
#[derive(Clone, Debug)]
pub enum Update { Preview(Field<Preview>), Metadata(Metadata), Tags(Field<Vec<Tag>>) }
impl Update {
    fn lane(&self) -> DataLane { match self { Self::Preview(_) => DataLane::Preview, Self::Metadata(_) => DataLane::Metadata, Self::Tags(_) => DataLane::Tags } }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error { Budget, NoSelection, Hidden, Exhausted, WrongLane }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionIntent { pub selection: Selection, pub action: Action, pub capability_revision: u64 }

/// One host-level source of truth for both unpinned quick preview and details.
/// There is no cross-file cache; at most one current document is retained here.
pub struct Store {
    current: Option<Arc<SelectedFile>>,
    pending: BTreeMap<DataLane, Request>,
    next_generation: u64,
    live: bool,
    pub view: DetailsState,
}
impl Default for Store {
    fn default() -> Self { Self { current: None, pending: BTreeMap::new(), next_generation: 0, live: true, view: Default::default() } }
}
impl Drop for Store { fn drop(&mut self) { self.cancel_all(); } }
impl Store {
    pub fn current(&self) -> Option<Arc<SelectedFile>> { self.current.clone() }
    pub fn bind(&mut self, captured: Option<SelectedFile>) -> Result<bool, Error> {
        if captured.as_ref().is_some_and(|s| !s.valid()) { return Err(Error::Budget); }
        let same = self.current.as_ref().map(|s| &s.selection) == captured.as_ref().map(|s| &s.selection);
        if same {
            if let (Some(old), Some(new)) = (&mut self.current, captured) {
                let old = Arc::make_mut(old);
                old.rebind_metadata(new);
            }
            return Ok(false);
        }
        self.cancel_all(); self.view.reset_document(); self.current = captured.map(Arc::new); Ok(true)
    }
    pub fn set_live(&mut self, live: bool) {
        self.live = live;
        if !live { self.cancel_all(); }
    }
    pub fn begin(&mut self, lane: DataLane) -> Result<Request, Error> {
        if !self.live { return Err(Error::Hidden); }
        let selected = self.current.as_ref().ok_or(Error::NoSelection)?;
        let generation = self.next_generation.checked_add(1).ok_or(Error::Exhausted)?;
        self.next_generation = generation;
        let request = Request { generation, selection: selected.selection.clone(), lane, cancel: Cancellation(Arc::new(AtomicBool::new(false))) };
        if let Some(old) = self.pending.insert(lane, request.clone()) { old.cancel.cancel(); }
        let selected = Arc::make_mut(self.current.as_mut().unwrap());
        match lane { DataLane::Preview | DataLane::CardPreview => selected.preview = Field::Loading, DataLane::Tags => selected.tags = Field::Loading, DataLane::Metadata => {} }
        Ok(request)
    }
    pub fn accepts(&self, request: &Request) -> bool {
        self.live && !request.cancel.cancelled()
            && self.current.as_ref().is_some_and(|s| s.selection == request.selection)
            && self.pending.get(&request.lane).is_some_and(|r| r.generation == request.generation && r.selection == request.selection
                && Arc::ptr_eq(&r.cancel.0, &request.cancel.0))
    }
    pub fn complete(&mut self, request: &Request, update: Update) -> Result<bool, Error> {
        if !self.accepts(request) { return Ok(false); }
        if request.lane != update.lane() && !(request.lane == DataLane::CardPreview && matches!(update, Update::Preview(_))) { return Err(Error::WrongLane); }
        let mut candidate = (**self.current.as_ref().unwrap()).clone();
        match update { Update::Preview(value) => candidate.preview = value,
            Update::Metadata(value) => candidate.metadata = value, Update::Tags(value) => candidate.tags = value }
        if !candidate.valid() { return Err(Error::Budget); }
        self.pending.remove(&request.lane); self.current = Some(Arc::new(candidate)); Ok(true)
    }
    pub fn cancel_all(&mut self) {
        for request in self.pending.values() { request.cancel.cancel(); }
        self.pending.clear();
        if let Some(selected) = &mut self.current {
            let selected = Arc::make_mut(selected);
            if matches!(selected.preview, Field::Loading) { selected.preview = Field::Unknown; }
            if matches!(selected.tags, Field::Loading) { selected.tags = Field::Unknown; }
        }
    }
    pub fn cancel_lane(&mut self, lane: DataLane) {
        if let Some(request) = self.pending.remove(&lane) { request.cancel.cancel(); }
        if let Some(current) = &mut self.current {
            let current = Arc::make_mut(current);
            match lane {
                DataLane::Preview | DataLane::CardPreview if matches!(current.preview, Field::Loading) => current.preview = Field::Unknown,
                DataLane::Tags if matches!(current.tags, Field::Loading) => current.tags = Field::Unknown,
                _ => {},
            }
        }
    }
    pub fn intent(&self, action: Action) -> Option<ActionIntent> {
        let selected = self.current.as_ref()?;
        (self.live && selected.capabilities.available(action)).then(|| ActionIntent { selection: selected.selection.clone(), action, capability_revision: selected.capabilities.revision })
    }
    /// Must be followed by the existing command actor's own capture/permission check.
    pub fn admit(&self, intent: &ActionIntent) -> bool {
        self.live && self.current.as_ref().is_some_and(|s| s.selection == intent.selection
            && s.capabilities.revision == intent.capability_revision && s.capabilities.available(intent.action))
    }
}
