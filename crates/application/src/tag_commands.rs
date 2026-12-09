//! Non-UI tag application commands. Each service owns one bounded worker and an
//! explicit data directory. Hosts bind the current owner on every session/view/
//! selection change and poll with that same current context before presentation.
//! Cancellation cannot revoke a transaction already committed before it arrives.
use crate::tag_metadata::{self as metadata, Assignment, Change, Page, Snapshot, Store, Tag};
use fm_contracts::{Cancel, FileId, LocatedFile, Ticket};
use std::{
    path::PathBuf,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    thread::{self, JoinHandle},
};

pub const QUEUE_LIMIT: usize = 8;
pub const WORKER_LIMIT: usize = 4;
const PAYLOAD_LIMIT: usize = 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Context {
    pub owner: u64,
    pub ticket: Ticket,
    pub view_revision: u64,
    pub selection_epoch: u64,
}
#[derive(Debug)]
pub enum Command {
    Snapshot,
    Search { request: crate::tag_search::Request },
    Revision,
    Create {
        name: String,
        color: u32,
    },
    Update {
        id: i64,
        name: String,
        color: u32,
    },
    SaveDefinition {
        id: Option<i64>,
        name: String,
        color: u32,
        type_id: Option<i64>,
    },
    SaveType { id: Option<i64>, name: String, icon: String },
    MoveTags { ids: Vec<i64>, type_change: Option<Option<i64>>, color: Option<u32> },
    DeleteTags { ids: Vec<i64> },
    RestoreDeletedTags { event: i64 },
    Delete {
        id: i64,
    },
    Reorder {
        ids: Vec<i64>,
    },
    Assign {
        files: Vec<LocatedFile>,
        ids: Vec<i64>,
        mode: Assignment,
    },
    Observe {
        files: Vec<LocatedFile>,
    },
    TagsFor {
        identities: Vec<FileId>,
    },
    Find {
        id: i64,
        after: Option<FileId>,
        limit: usize,
    },
}
#[derive(Debug)]
pub enum Reply {
    Snapshot(Snapshot),
    Search(crate::tag_search::Page),
    Revision(u64),
    Created(Change<Tag>),
    Changed(Change<()>),
    Tags {
        revision: u64,
        items: Vec<(FileId, Vec<Tag>)>,
    },
    /// A read-only projection crossed a real metadata revision. No partial
    /// values are usable; callers may refresh the catalog and retry the read.
    TagsChanged { revision: u64 },
    Page(Page),
}
#[derive(Debug)]
pub struct Delivery {
    pub request: u64,
    pub context: Context,
    pub result: Result<Reply, String>,
}
struct Work {
    command: Command,
    expected_revision: u64,
    cancel: Cancel,
    reply: SyncSender<Result<Reply, String>>,
}
pub struct Pending {
    origin: Arc<()>,
    request: u64,
    context: Context,
    epoch: u64,
    cancel: Cancel,
    incoming: Receiver<Result<Reply, String>>,
    finished: bool,
}
impl Pending {
    pub fn request(&self) -> u64 {
        self.request
    }
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct Gate {
    active: AtomicUsize,
    limit: usize,
}
struct Permit(Arc<Gate>);
impl Gate {
    fn acquire(self: &Arc<Self>) -> Result<Permit, String> {
        self.active
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < self.limit).then_some(n + 1)
            })
            .map(|_| Permit(self.clone()))
            .map_err(|_| "Tag worker capacity reached".into())
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::AcqRel);
    }
}
trait Backend: Send {
    fn execute(
        &mut self,
        command: Command,
        revision: u64,
        cancel: &Cancel,
    ) -> Result<Reply, String>;
}
struct Native {
    root: PathBuf,
    store: Option<Store>,
}
impl Backend for Native {
    fn execute(
        &mut self,
        command: Command,
        revision: u64,
        cancel: &Cancel,
    ) -> Result<Reply, String> {
        if cancel.is_cancelled() {
            return Err("Tag command cancelled".into());
        }
        if self.store.is_none() {
            self.store = Some(Store::open(&self.root)?);
        }
        if cancel.is_cancelled() {
            return Err("Tag command cancelled".into());
        }
        let store = self.store.as_mut().expect("store initialized");
        let result = (|| match command {
            Command::Search { request } => crate::tag_search::search(store, request, revision, cancel).map(Reply::Search),
            Command::Snapshot => store.snapshot().map(Reply::Snapshot),
            Command::Revision => store.revision().map(Reply::Revision),
            Command::Create { name, color } => store
                .create(&name, color, revision, cancel)
                .map(Reply::Created),
            Command::Update { id, name, color } => store
                .update(id, &name, color, revision, cancel)
                .map(Reply::Changed),
            Command::SaveDefinition { id, name, color, type_id } => match id {
                Some(id) => store.update_in_type(id, &name, color, type_id, revision, cancel).map(Reply::Changed),
                None => store.create_in_type(&name, color, type_id, revision, cancel).map(Reply::Created),
            },
            Command::SaveType { id, name, icon } => store.save_type(id, &name, &icon, revision, cancel).map(Reply::Changed),
            Command::MoveTags { ids, type_change, color } => store.move_tags(&ids, type_change, color, revision, cancel).map(Reply::Changed),
            Command::DeleteTags { ids } => store.delete_tags(&ids, revision, cancel).map(Reply::Changed),
            Command::RestoreDeletedTags { event } => store.restore_deleted_tags(event, revision, cancel).map(Reply::Changed),
            Command::Delete { id } => store.delete(id, revision, cancel).map(Reply::Changed),
            Command::Reorder { ids } => store.reorder(&ids, revision, cancel).map(Reply::Changed),
            Command::Assign { files, ids, mode } => store
                .assign(&files, &ids, mode, revision, cancel)
                .map(Reply::Changed),
            Command::Observe { files } => {
                store.observe(&files, revision, cancel).map(Reply::Changed)
            }
            Command::Find { id, after, limit } => store.find(id, after, limit).map(Reply::Page),
            Command::TagsFor { identities } => {
                let revision = store.revision()?;
                let mut items = Vec::with_capacity(identities.len());
                for id in identities {
                    if cancel.is_cancelled() {
                        return Err("Tag command cancelled".into());
                    }
                    items.push((id, store.tags_for(id)?));
                }
                let after = store.revision()?;
                if revision != after {
                    return Ok(Reply::TagsChanged { revision: after });
                }
                Ok(Reply::Tags { revision, items })
            }
        })();
        if result.as_ref().is_err_and(|error| metadata::storage_access_failed(error)) {
            // Refresh will reopen the catalog. A failed mutation is reported
            // once because its commit result might not be known.
            self.store = None;
        }
        result
    }
}
fn validate(command: &Command) -> Result<(), String> {
    let mut bytes = 0;
    match command {
        Command::Search { request } => request.validate()?,
        Command::Create { name, .. } | Command::Update { name, .. } | Command::SaveDefinition { name, .. } => {
            if name.len() > 256 {
                return Err("Tag name payload limit".into());
            }
        }
        Command::SaveType { name, icon, .. } => {
            if name.len() > 256 || icon.len() > 64 {
                return Err("Tag type payload limit".into());
            }
        }
        Command::Reorder { ids } | Command::MoveTags { ids, .. } | Command::DeleteTags { ids } => {
            if ids.len() > metadata::TAG_LIMIT {
                return Err("Tag order payload limit".into());
            }
        }
        Command::Assign { files, ids, .. } => {
            if ids.len() > metadata::FILE_TAG_LIMIT {
                return Err("Tag assignment payload limit".into());
            }
            validate_files(files, &mut bytes)?;
        }
        Command::Observe { files } => validate_files(files, &mut bytes)?,
        Command::TagsFor { identities } => {
            if identities.len() > metadata::FILE_BATCH_LIMIT {
                return Err("Tag projection payload limit".into());
            }
        }
        Command::Find { limit, .. } => {
            if *limit == 0 || *limit > metadata::PAGE_LIMIT {
                return Err("Tag page payload limit".into());
            }
        }
        _ => {}
    }
    Ok(())
}
fn validate_files(files: &[LocatedFile], bytes: &mut usize) -> Result<(), String> {
    if files.is_empty() || files.len() > metadata::FILE_BATCH_LIMIT {
        return Err("Tag file payload limit".into());
    }
    for file in files {
        // Bound before queueing/serializing. Windows OsStr encoding preserves
        // unpaired UTF-16, which must not be converted through lossy strings.
        #[cfg(windows)]
        let units = {
            use std::os::windows::ffi::OsStrExt;
            file.path.as_os_str().encode_wide().count()
        };
        #[cfg(not(windows))]
        let units = file.path.as_os_str().len();
        *bytes = bytes.saturating_add(units.saturating_mul(6) + 128);
        if !file.path.is_absolute() || units > 32768 || *bytes > PAYLOAD_LIMIT {
            return Err("Tag captured path payload limit".into());
        }
    }
    Ok(())
}

pub struct Service {
    identity: Arc<()>,
    outgoing: Option<SyncSender<Work>>,
    thread: Option<JoinHandle<()>>,
    lifetime: Cancel,
    context_cancel: Cancel,
    context: Option<Context>,
    epoch: u64,
    next: u64,
}
impl Service {
    /// Starts a worker, but does not create/open a database until the first live
    /// command. Never falls back to a user profile or a legacy metadata path.
    pub fn start(explicit_data_root: PathBuf) -> Result<Self, String> {
        if !explicit_data_root.is_absolute() {
            return Err("Tag data root must be absolute".into());
        }
        static GATE: OnceLock<Arc<Gate>> = OnceLock::new();
        let gate = GATE
            .get_or_init(|| {
                Arc::new(Gate {
                    active: AtomicUsize::new(0),
                    limit: WORKER_LIMIT,
                })
            })
            .clone();
        Self::start_backend(
            Box::new(Native {
                root: explicit_data_root,
                store: None,
            }),
            gate,
        )
    }
    fn start_backend(mut backend: Box<dyn Backend>, gate: Arc<Gate>) -> Result<Self, String> {
        let permit = gate.acquire()?;
        let lifetime = Cancel::default();
        let worker_cancel = lifetime.clone();
        let context_cancel = lifetime.child();
        let (outgoing, incoming) = mpsc::sync_channel::<Work>(QUEUE_LIMIT);
        let thread = thread::Builder::new()
            .name("filesmate-tags".into())
            .spawn(move || {
                let _permit = permit;
                while let Ok(work) = incoming.recv() {
                    if worker_cancel.is_cancelled() {
                        break;
                    }
                    let result = if work.cancel.is_cancelled() {
                        Err("Tag command cancelled".into())
                    } else {
                        backend.execute(work.command, work.expected_revision, &work.cancel)
                    };
                    // One terminal result per request, never blocks a worker because
                    // a window has stopped polling or dropped its pending receiver.
                    let _ = work.reply.try_send(result);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            identity: Arc::new(()),
            outgoing: Some(outgoing),
            thread: Some(thread),
            lifetime,
            context_cancel,
            context: None,
            epoch: 0,
            next: 0,
        })
    }
    /// Call at the actual context transition, not only when the UI next renders.
    pub fn bind(&mut self, current: Option<Context>) -> Result<(), String> {
        if current.is_some_and(|c| c.owner == 0 || c.ticket.session == 0) {
            return Err("Invalid tag command owner".into());
        }
        if self.context != current {
            self.context_cancel.cancel();
            self.epoch = self
                .epoch
                .checked_add(1)
                .ok_or("Tag context epoch exhausted")?;
            self.context_cancel = self.lifetime.child();
            self.context = current;
        }
        Ok(())
    }
    /// Mutations must pass the revision displayed by the caller; read commands
    /// ignore expected_revision except Search, whose cursor is revision-bound.
    /// Submission does no filesystem or database I/O.
    pub fn submit(
        &mut self,
        captured: Context,
        expected_revision: u64,
        command: Command,
    ) -> Result<Pending, String> {
        if self.context != Some(captured) {
            return Err("Stale tag command context".into());
        }
        validate(&command)?;
        let request = self
            .next
            .checked_add(1)
            .ok_or("Tag request counter exhausted")?;
        let cancel = self.context_cancel.child();
        let (reply, incoming) = mpsc::sync_channel(1);
        self.outgoing
            .as_ref()
            .ok_or("Tag service closed")?
            .try_send(Work {
                command,
                expected_revision,
                cancel: cancel.clone(),
                reply,
            })
            .map_err(|e| {
                match e {
                    mpsc::TrySendError::Full(_) => "Tag command queue full",
                    mpsc::TrySendError::Disconnected(_) => "Tag command worker stopped",
                }
                .to_owned()
            })?;
        self.next = request;
        Ok(Pending {
            origin: self.identity.clone(),
            request,
            context: captured,
            epoch: self.epoch,
            cancel,
            incoming,
            finished: false,
        })
    }
    /// A stale result is discarded and cannot become a current-row projection.
    /// A command already committed before invalidation remains durable; the next
    /// fresh snapshot observes its revision even if the old reply is discarded.
    pub fn poll(
        &mut self,
        pending: &mut Pending,
        current: Option<Context>,
    ) -> Result<Option<Delivery>, String> {
        if !Arc::ptr_eq(&self.identity, &pending.origin) {
            return Err("Tag reply belongs to a different service/profile".into());
        }
        self.bind(current)?;
        if pending.finished {
            return Ok(None);
        }
        if pending.epoch != self.epoch
            || Some(pending.context) != self.context
            || pending.cancel.is_cancelled()
        {
            pending.cancel.cancel();
            pending.finished = true;
            return Err("Stale or cancelled tag reply discarded".into());
        }
        match pending.incoming.try_recv() {
            Ok(result) => {
                pending.finished = true;
                Ok(Some(Delivery {
                    request: pending.request,
                    context: pending.context,
                    result,
                }))
            }
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => {
                pending.finished = true;
                Err("Tag command worker stopped".into())
            }
        }
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        self.lifetime.cancel();
        self.context_cancel.cancel();
        self.outgoing.take();
        // A blocked OS probe owns its permit until the real worker returns.
        if self.thread.as_ref().is_some_and(JoinHandle::is_finished) {
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

#[cfg(all(test, windows))]
#[path = "tag_commands_tests.rs"]
mod tests;
