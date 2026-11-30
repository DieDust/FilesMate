use super::{IdentityLease, Result, State, TagDefinition, TagOutcome, Witness, digest, error};
use fm_contracts::{Cancel, LocatedFile};
use serde::Serialize;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "key", rename_all = "snake_case")]
pub enum Subject {
    Bookmark(String),
    Tag(String),
}
#[derive(Serialize)]
struct Summary<'a> {
    state_sha256: &'a str,
    subject: &'a Subject,
    target: &'a Witness,
    legacy_path: fm_contracts::SavedRoot,
    legacy_tags: Vec<TagDefinition>,
    current_tags: &'a [TagDefinition],
    tag_revision: u64,
    context_epoch: u64,
}
/// Intentionally not Serialize/Deserialize or Clone. A saved JSON flag is not consent.
pub struct Review {
    state_key: String,
    subject: Subject,
    lease: IdentityLease,
    tags: Vec<i64>,
    current_tags: Vec<TagDefinition>,
    tag_revision: u64,
    context_epoch: u64,
    created: Instant,
    summary: serde_json::Value,
    confirmation: String,
}
pub struct Confirmed(Review);
/// Constructed only after the existing durable tag Store acknowledges Add.
pub struct TagReceipt {
    key: String,
    state_key: String,
    target: Witness,
    confirmation: String,
    revision: u64,
}
impl Review {
    pub fn capture(
        state: &State,
        subject: Subject,
        selected: &LocatedFile,
        catalog: Option<&crate::tag_metadata::Snapshot>,
        context_epoch: u64,
    ) -> Result<Self> {
        let state_key = state.fingerprint()?;
        let lease = IdentityLease::capture(selected)?;
        let (legacy_path, tags) = match &subject {
            Subject::Bookmark(id) => {
                let node = state
                    .bookmarks
                    .iter()
                    .find(|node| &node.legacy_id == id)
                    .ok_or("Unknown migrated bookmark")?;
                let path = node
                    .path
                    .as_ref()
                    .ok_or("A group is browsed without a file identity")?;
                if node.is_directory != lease.captured().is_directory {
                    return Err("Chosen bookmark target has a different type".into());
                }
                (path.as_path(), vec![])
            }
            Subject::Tag(key) => {
                let pending = state
                    .remaining_tags()
                    .find(|item| &item.legacy_key == key)
                    .ok_or("Unknown or already-applied pending tag")?;
                (pending.path.as_path(), pending.tags.clone())
            }
        };
        let (tag_revision, current_tags) = if tags.is_empty() {
            (0, vec![])
        } else {
            let catalog =
                catalog.ok_or("Current native tag catalog is required for explicit review")?;
            let definitions: Vec<_> = tags
                .iter()
                .map(|id| {
                    catalog
                        .tags
                        .iter()
                        .find(|tag| tag.id == *id)
                        .map(TagDefinition::from)
                        .ok_or_else(|| {
                            "Legacy tag id is missing from current catalog; retain pending"
                                .to_owned()
                        })
                })
                .collect::<Result<_>>()?;
            (catalog.revision, definitions)
        };
        let legacy_tags = tags
            .iter()
            .map(|id| {
                state
                    .legacy_tag_catalog
                    .iter()
                    .find(|tag| tag.id == *id)
                    .unwrap()
                    .clone()
            })
            .collect();
        // Native platform paths are encoded separately to retain non-Unicode names.
        let summary = serde_json::to_value(Summary {
            state_sha256: &state_key,
            subject: &subject,
            target: lease.captured(),
            legacy_path: fm_contracts::SavedRoot {
                path: legacy_path.to_owned(),
                id: None,
            },
            legacy_tags,
            current_tags: &current_tags,
            tag_revision,
            context_epoch,
        })
        .map_err(error)?;
        let confirmation = digest(&serde_json::to_vec(&summary).map_err(error)?);
        Ok(Self {
            state_key,
            subject,
            lease,
            tags,
            current_tags,
            tag_revision,
            context_epoch,
            created: Instant::now(),
            summary,
            confirmation,
        })
    }
    /// Present the complete old path, chosen path/identity/time/type and tag set.
    pub fn summary(&self) -> &serde_json::Value {
        &self.summary
    }
    pub fn confirmation_digest(&self) -> &str {
        &self.confirmation
    }
    pub fn confirm(self, displayed_digest: &str, context_epoch: u64) -> Result<Confirmed> {
        if self.confirmation != displayed_digest || self.context_epoch != context_epoch {
            return Err("Confirmation does not match the displayed proposal/current owner".into());
        }
        self.check_time()?;
        self.lease.check()?;
        Ok(Confirmed(self))
    }
    fn check_time(&self) -> Result<()> {
        if self.created.elapsed() > Duration::from_secs(300) {
            return Err("Migration confirmation expired; select again".into());
        }
        Ok(())
    }
}
impl Confirmed {
    fn check(&self, state: &State, context_epoch: u64) -> Result<()> {
        if self.0.context_epoch != context_epoch || self.0.state_key != state.fingerprint()? {
            return Err("Migration state/owner changed; pending association retained".into());
        }
        self.0.check_time()?;
        self.0.lease.check()
    }
    pub fn bind_bookmark(self, state: &State, context_epoch: u64) -> Result<State> {
        self.check(state, context_epoch)?;
        let Subject::Bookmark(id) = &self.0.subject else {
            return Err("Not a bookmark confirmation".into());
        };
        let mut next = state.next()?;
        next.bookmarks
            .iter_mut()
            .find(|node| &node.legacy_id == id)
            .ok_or("Unknown bookmark")?
            .binding = Some(self.0.lease.captured().clone());
        next.validate()?;
        Ok(next)
    }
    pub fn apply_tags(
        self,
        state: &State,
        store: &mut crate::tag_metadata::Store,
        context_epoch: u64,
        cancel: &Cancel,
    ) -> Result<TagReceipt> {
        self.check(state, context_epoch)?;
        let Subject::Tag(key) = &self.0.subject else {
            return Err("Not a pending tag confirmation".into());
        };
        if !state.remaining_tags().any(|item| &item.legacy_key == key) {
            return Err("Pending tag state changed".into());
        }
        if store.revision()? != self.0.tag_revision {
            return Err("Tag catalog changed; refresh and confirm again".into());
        }
        let snapshot = store.snapshot()?;
        let current: Vec<_> = self
            .0
            .tags
            .iter()
            .map(|id| {
                snapshot
                    .tags
                    .iter()
                    .find(|tag| tag.id == *id)
                    .map(TagDefinition::from)
                    .ok_or_else(|| "Tag definition disappeared; retain pending".to_owned())
            })
            .collect::<Result<_>>()?;
        if current != self.0.current_tags {
            return Err("Tag definitions changed; retain pending".into());
        }
        let change = store.assign(
            &[self.0.lease.captured().file.clone()],
            &self.0.tags,
            crate::tag_metadata::Assignment::Add,
            self.0.tag_revision,
            cancel,
        )?;
        // No fallible post-commit check can disguise a completed durable write.
        // The metadata lease is still held; only the returned receipt may clear pending.
        Ok(TagReceipt {
            key: key.clone(),
            state_key: self.0.state_key.clone(),
            target: self.0.lease.captured().clone(),
            confirmation: self.0.confirmation.clone(),
            revision: change.revision,
        })
    }
}
impl TagReceipt {
    pub fn complete(self, state: &State) -> Result<State> {
        if self.state_key != state.fingerprint()? {
            return Err(
                "Tag write completed but migration state changed; keep pending and review receipt"
                    .into(),
            );
        }
        let mut next = state.next()?;
        let pending = next
            .pending_tags
            .iter_mut()
            .find(|item| item.legacy_key == self.key)
            .ok_or("Missing retained tag record")?;
        if !matches!(pending.outcome, TagOutcome::Pending) {
            return Err("Tag receipt already recorded".into());
        }
        pending.outcome = TagOutcome::Applied {
            target: self.target,
            confirmation_sha256: self.confirmation,
            tag_revision: self.revision,
        };
        next.validate()?;
        Ok(next)
    }
}
