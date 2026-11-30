//! Nonvisual settings model and async application API for index exclusions.
//! Cancelling a wait never claims to cancel an already queued SQLite transaction.
use crate::{DirectoryClient, IndexAction, IndexReply, IndexStatus};
pub use fm_index::exclusions::{
    Kind as IndexExclusionKind, NameTarget as IndexExclusionNameTarget,
    RULE_LIMIT as INDEX_EXCLUSION_RULE_LIMIT, Rule as IndexExclusionRule,
    Snapshot as IndexExclusionSnapshot,
};
use std::sync::mpsc::SyncSender;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Unloaded,
    Ready,
    Loading,
    Saving,
    Conflict,
    Unconfirmed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Validation,
    Busy,
    NotLoaded,
    Conflict,
    NeedsRefresh,
    RequestId,
    Transport,
    Backend,
    InvalidReply,
    Timeout,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorError {
    pub kind: ErrorKind,
    pub message: String,
}
impl std::fmt::Display for EditorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.message.fmt(f)
    }
}
impl std::error::Error for EditorError {}
fn err(kind: ErrorKind, message: impl Into<String>) -> EditorError {
    EditorError {
        kind,
        message: message.into(),
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    UseRemote,
    KeepDraft,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyOutcome {
    Ignored,
    Loaded,
    Saved,
    Conflict,
    Failed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelOutcome {
    NothingPending,
    ReadDetached,
    SaveUnconfirmed,
}
enum RequestKind {
    Inspect,
    Save {
        expected: u64,
        rules: Vec<IndexExclusionRule>,
    },
}
struct Pending {
    request: u64,
    kind: RequestKind,
}

#[derive(Default)]
pub struct Editor {
    base: Option<IndexExclusionSnapshot>,
    draft: Vec<IndexExclusionRule>,
    remote: Option<IndexExclusionSnapshot>,
    status: Option<IndexStatus>,
    pending: Option<Pending>,
    last_request: u64,
    last_rule_id: u64,
    needs_refresh: bool,
    unconfirmed: bool,
    last_error: Option<EditorError>,
}

fn normalized(mut rules: Vec<IndexExclusionRule>) -> Vec<IndexExclusionRule> {
    rules.sort_by_key(|r| r.id);
    rules
}
fn snapshot_valid(snapshot: &IndexExclusionSnapshot) -> Result<(), EditorError> {
    if snapshot.schema != fm_index::exclusions::RULE_SCHEMA || snapshot.revision > i64::MAX as u64 {
        return Err(err(
            ErrorKind::InvalidReply,
            "Unsupported exclusion snapshot schema or revision",
        ));
    }
    fm_index::exclusions::validate(&snapshot.rules).map_err(|e| err(ErrorKind::InvalidReply, e))
}
/// Same syntax validator as the worker, plus the actual management IPC frame budget.
pub fn validate_rules(expected_revision: u64, rules: &[IndexExclusionRule]) -> Result<(), String> {
    if expected_revision > i64::MAX as u64 {
        return Err("exclusions/invalid-snapshot: revision out of range".into());
    }
    fm_index::exclusions::validate(rules)?;
    fm_index::ipc::encode(&fm_index::ipc::Request::Manage {
        request: u64::MAX,
        action: IndexAction::ReplaceExclusions {
            expected_revision,
            rules: rules.to_vec(),
        },
    })
    .map(|_| ())
}

impl Editor {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn phase(&self) -> Phase {
        if let Some(p) = &self.pending {
            return match p.kind {
                RequestKind::Inspect => Phase::Loading,
                RequestKind::Save { .. } => Phase::Saving,
            };
        }
        if self.unconfirmed {
            Phase::Unconfirmed
        } else if self.needs_refresh || self.remote.is_some() {
            Phase::Conflict
        } else if self.base.is_some() {
            Phase::Ready
        } else {
            Phase::Unloaded
        }
    }
    pub fn draft(&self) -> &[IndexExclusionRule] {
        &self.draft
    }
    pub fn base(&self) -> Option<&IndexExclusionSnapshot> {
        self.base.as_ref()
    }
    pub fn remote(&self) -> Option<&IndexExclusionSnapshot> {
        self.remote.as_ref()
    }
    pub fn status(&self) -> Option<&IndexStatus> {
        self.status.as_ref()
    }
    pub fn last_error(&self) -> Option<&EditorError> {
        self.last_error.as_ref()
    }
    pub fn pending_request(&self) -> Option<u64> {
        self.pending.as_ref().map(|p| p.request)
    }
    pub fn is_dirty(&self) -> bool {
        self.base
            .as_ref()
            .is_some_and(|b| normalized(b.rules.clone()) != self.draft)
    }
    pub fn validation(&self) -> Result<(), EditorError> {
        let base = self
            .base
            .as_ref()
            .ok_or_else(|| err(ErrorKind::NotLoaded, "Read exclusion rules before editing"))?;
        validate_rules(base.revision, &self.draft).map_err(|e| err(ErrorKind::Validation, e))
    }
    fn editable(&self) -> Result<(), EditorError> {
        if self.pending.is_some() {
            return Err(err(
                ErrorKind::Busy,
                "Wait for the current exclusion request",
            ));
        }
        if self.base.is_none() {
            return Err(err(
                ErrorKind::NotLoaded,
                "Read exclusion rules before editing",
            ));
        }
        if self.unconfirmed {
            return Err(err(
                ErrorKind::NeedsRefresh,
                "Save outcome is unconfirmed; inspect before editing",
            ));
        }
        Ok(())
    }
    /// Invalid field values may remain in a local draft; validation/save reports them without sending.
    pub fn set_draft(&mut self, rules: Vec<IndexExclusionRule>) -> Result<(), EditorError> {
        self.editable()?;
        if rules.len() > INDEX_EXCLUSION_RULE_LIMIT {
            return Err(err(ErrorKind::Validation, "Exclusion rule limit is 128"));
        }
        self.last_rule_id = self
            .last_rule_id
            .max(rules.iter().map(|r| r.id).max().unwrap_or(0));
        self.draft = normalized(rules);
        self.last_error = None;
        Ok(())
    }
    pub fn add(
        &mut self,
        volume: Option<u64>,
        kind: IndexExclusionKind,
    ) -> Result<u64, EditorError> {
        self.editable()?;
        let id = self
            .last_rule_id
            .checked_add(1)
            .ok_or_else(|| err(ErrorKind::Validation, "Rule ID exhausted"))?;
        let mut rules = self.draft.clone();
        rules.push(IndexExclusionRule { id, volume, kind });
        self.set_draft(rules)?;
        Ok(id)
    }
    pub fn update(
        &mut self,
        id: u64,
        volume: Option<u64>,
        kind: IndexExclusionKind,
    ) -> Result<(), EditorError> {
        self.editable()?;
        let mut rules = self.draft.clone();
        let row = rules
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or_else(|| err(ErrorKind::Validation, "Rule no longer exists in this draft"))?;
        *row = IndexExclusionRule { id, volume, kind };
        self.set_draft(rules)
    }
    pub fn remove(&mut self, id: u64) -> Result<(), EditorError> {
        self.editable()?;
        let mut rules = self.draft.clone();
        let before = rules.len();
        rules.retain(|r| r.id != id);
        if rules.len() == before {
            return Err(err(
                ErrorKind::Validation,
                "Rule no longer exists in this draft",
            ));
        }
        self.set_draft(rules)
    }
    pub fn clear(&mut self) -> Result<(), EditorError> {
        self.set_draft(Vec::new())
    }
    pub fn discard(&mut self) -> Result<(), EditorError> {
        self.editable()?;
        if self.needs_refresh || self.remote.is_some() {
            return Err(err(
                ErrorKind::NeedsRefresh,
                "Inspect and resolve the remote change first",
            ));
        }
        self.draft = normalized(self.base.as_ref().unwrap().rules.clone());
        self.last_error = None;
        Ok(())
    }
    /// KeepDraft is an explicit full replacement against the newly inspected revision, not an automatic merge.
    pub fn resolve(&mut self, choice: Resolution) -> Result<(), EditorError> {
        self.editable()?;
        let remote = self.remote.take().ok_or_else(|| {
            err(
                ErrorKind::NeedsRefresh,
                "Inspect the conflicting version before resolving",
            )
        })?;
        if choice == Resolution::UseRemote {
            self.draft = normalized(remote.rules.clone());
        }
        self.base = Some(remote);
        self.needs_refresh = false;
        self.last_error = None;
        Ok(())
    }
    fn request(&mut self, request: u64, kind: RequestKind) -> Result<(), EditorError> {
        if self.pending.is_some() {
            return Err(err(
                ErrorKind::Busy,
                "One exclusion request is already pending",
            ));
        }
        if request == 0 || request <= self.last_request {
            return Err(err(
                ErrorKind::RequestId,
                "Request IDs must strictly increase for this editor",
            ));
        }
        self.last_request = request;
        self.pending = Some(Pending { request, kind });
        self.last_error = None;
        Ok(())
    }
    fn begin_load(&mut self, request: u64) -> Result<IndexAction, EditorError> {
        self.request(request, RequestKind::Inspect)?;
        Ok(IndexAction::Inspect)
    }
    fn begin_save(&mut self, request: u64) -> Result<IndexAction, EditorError> {
        self.editable()?;
        if self.needs_refresh || self.remote.is_some() {
            return Err(err(
                ErrorKind::NeedsRefresh,
                "Inspect and resolve the latest rules before saving",
            ));
        }
        if let Err(e) = self.validation() {
            self.last_error = Some(e.clone());
            return Err(e);
        }
        let expected = self.base.as_ref().unwrap().revision;
        let rules = self.draft.clone();
        self.request(
            request,
            RequestKind::Save {
                expected,
                rules: rules.clone(),
            },
        )?;
        Ok(IndexAction::ReplaceExclusions {
            expected_revision: expected,
            rules,
        })
    }
    fn enqueue_failed(&mut self, request: u64, message: String) -> EditorError {
        if self.pending_request() == Some(request) {
            self.pending = None;
        }
        let e = err(ErrorKind::Transport, message);
        self.last_error = Some(e.clone());
        e
    }
    pub fn cancel_pending(&mut self) -> CancelOutcome {
        let Some(p) = self.pending.take() else {
            return CancelOutcome::NothingPending;
        };
        match p.kind {
            RequestKind::Inspect => CancelOutcome::ReadDetached,
            RequestKind::Save { .. } => {
                self.unconfirmed = true;
                self.needs_refresh = true;
                CancelOutcome::SaveUnconfirmed
            }
        }
    }
    /// The caller supplies its own timeout clock. A timed-out save remains unconfirmed until Inspect.
    pub fn expire(&mut self, request: u64) -> bool {
        if self.pending_request() != Some(request) {
            return false;
        }
        self.cancel_pending();
        self.last_error = Some(err(
            ErrorKind::Timeout,
            "Request timed out; inspect before deciding whether to retry",
        ));
        true
    }
    pub fn receive(&mut self, reply: IndexReply) -> ReplyOutcome {
        if self.pending_request() != Some(reply.request) {
            return ReplyOutcome::Ignored;
        }
        let pending = self.pending.take().unwrap();
        let status = match reply.result {
            Err(message) => {
                let stale = message.starts_with("exclusions/stale-revision");
                let validation = message.starts_with("exclusions/invalid-")
                    || message.starts_with("exclusions/pattern-budget")
                    || message.starts_with("exclusions/revision-exhausted")
                    || message.starts_with("exclusions/root-epoch-exhausted");
                if matches!(pending.kind, RequestKind::Save { .. }) {
                    if stale {
                        self.needs_refresh = true;
                    } else if !validation {
                        self.unconfirmed = true;
                        self.needs_refresh = true;
                    }
                }
                self.last_error = Some(err(
                    if stale {
                        ErrorKind::Conflict
                    } else if validation {
                        ErrorKind::Validation
                    } else {
                        ErrorKind::Backend
                    },
                    message,
                ));
                return if stale {
                    ReplyOutcome::Conflict
                } else {
                    ReplyOutcome::Failed
                };
            }
            Ok(status) => status,
        };
        let mut incoming = status.exclusions.clone();
        incoming.rules = normalized(incoming.rules);
        let invalid = snapshot_valid(&incoming)
            .err()
            .or_else(|| {
                self.base
                    .as_ref()
                    .filter(|b| incoming.revision < b.revision)
                    .map(|_| {
                        err(
                            ErrorKind::InvalidReply,
                            "Exclusion revision moved backwards",
                        )
                    })
            })
            .or_else(|| match &pending.kind {
                RequestKind::Save { expected, rules }
                    if incoming.revision < *expected || incoming.rules != *rules =>
                {
                    Some(err(
                        ErrorKind::InvalidReply,
                        "Save reply does not confirm the submitted rule set",
                    ))
                }
                _ => None,
            });
        if let Some(e) = invalid {
            self.needs_refresh = true;
            if matches!(pending.kind, RequestKind::Save { .. }) {
                self.unconfirmed = true;
            }
            self.last_error = Some(e);
            return ReplyOutcome::Failed;
        }
        self.last_rule_id = self
            .last_rule_id
            .max(incoming.rules.iter().map(|r| r.id).max().unwrap_or(0));
        self.status = Some(status);
        self.last_error = None;
        let saved = matches!(pending.kind, RequestKind::Save { .. });
        if saved || self.base.is_none() || !self.is_dirty() || incoming.rules == self.draft {
            self.draft = incoming.rules.clone();
            self.base = Some(incoming);
            self.remote = None;
            self.needs_refresh = false;
            self.unconfirmed = false;
            return if saved {
                ReplyOutcome::Saved
            } else {
                ReplyOutcome::Loaded
            };
        }
        self.unconfirmed = false;
        if self.base.as_ref() == Some(&incoming) {
            self.remote = None;
            self.needs_refresh = false;
            ReplyOutcome::Loaded
        } else {
            self.remote = Some(incoming);
            self.needs_refresh = false;
            ReplyOutcome::Conflict
        }
    }
}

impl DirectoryClient {
    pub fn inspect_index_exclusions(
        &self,
        request: u64,
        reply: SyncSender<IndexReply>,
    ) -> Result<(), String> {
        self.manage_index(request, IndexAction::Inspect, reply)
    }
    pub fn replace_index_exclusions(
        &self,
        request: u64,
        expected_revision: u64,
        rules: Vec<IndexExclusionRule>,
        reply: SyncSender<IndexReply>,
    ) -> Result<(), String> {
        validate_rules(expected_revision, &rules)?;
        self.manage_index(
            request,
            IndexAction::ReplaceExclusions {
                expected_revision,
                rules,
            },
            reply,
        )
    }
    pub fn load_exclusion_editor(
        &self,
        editor: &mut Editor,
        request: u64,
        reply: SyncSender<IndexReply>,
    ) -> Result<(), EditorError> {
        let action = editor.begin_load(request)?;
        self.manage_index(request, action, reply)
            .map_err(|e| editor.enqueue_failed(request, e))
    }
    pub fn save_exclusion_editor(
        &self,
        editor: &mut Editor,
        request: u64,
        reply: SyncSender<IndexReply>,
    ) -> Result<(), EditorError> {
        let action = editor.begin_save(request)?;
        self.manage_index(request, action, reply)
            .map_err(|e| editor.enqueue_failed(request, e))
    }
}

#[cfg(test)]
#[path = "index_exclusions_tests.rs"]
mod tests;
