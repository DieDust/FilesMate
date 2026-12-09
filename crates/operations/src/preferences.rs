//! Policy admission and presentation for the existing serialized coordinator.
use crate::coordinator::{backup::BackupArtifact, history::HistorySnapshot};
pub use fm_contracts::operation_preferences::*;
use fm_contracts::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub operations: OperationPreferences,
    pub file_backup: FileBackupPreferences,
}
impl Preferences {
    pub fn validate(&self) -> Result<(), String> {
        self.operations.validate()?;
        self.file_backup.validate()
    }
    pub fn deletion_prompt(&self, request: &FileRequest) -> Result<Option<DeletionPrompt>, String> {
        self.validate()?;
        if request.schema != OPERATION_SCHEMA
            || request.captured.sources.len() > DIRECTORY_OPERATION_LIMIT
        {
            return Err("Invalid operation capture".into());
        }
        if matches!(request.command, FileCommand::Recycle | FileCommand::DeleteNetwork { .. } | FileCommand::DeletePermanent)
            && request.captured.sources.is_empty()
        {
            return Err("Deletion capture is empty".into());
        }
        match &request.command {
            FileCommand::DeleteNetwork { permanent } => {
                if permanent.is_empty()
                    || permanent.windows(2).any(|pair| pair[0] >= pair[1])
                    || permanent.iter().any(|index| *index >= request.captured.sources.len()) {
                    return Err("Invalid network deletion capture".into());
                }
            }
            FileCommand::DeletePermanent
                if !self.operations.permanent_delete || self.operations.confirm_permanent_delete => {}
            FileCommand::Recycle if self.operations.delete == DeletePolicy::ConfirmRecycle => {}
            _ => return Ok(None),
        }
        Ok(Some(DeletionPrompt {
            binding: binding(self, request)?,
            operation: request.captured.id,
            files: request.captured.sources.clone(),
        }))
    }
    pub fn admit(
        &self,
        request: &FileRequest,
        approval: Option<&DeleteApproval>,
    ) -> Result<(), String> {
        self.validate()?;
        if let Some(prompt) = self.deletion_prompt(request)? {
            if !approval.is_some_and(|a| a.binding == prompt.binding) {
                return Err("Deletion confirmation is required for this exact capture and preference snapshot".into());
            }
        }
        Ok(())
    }
    pub fn resolve_conflict(
        &self,
        value: FileConflict,
        ask: &mut impl FnMut(FileConflict) -> ConflictChoice,
    ) -> ConflictChoice {
        match self.operations.conflict {
            ConflictPolicy::Ask => ask(value),
            ConflictPolicy::Skip => ConflictChoice::Skip,
            ConflictPolicy::KeepBoth => ConflictChoice::KeepBoth,
            ConflictPolicy::Replace => ConflictChoice::Replace,
        }
    }
}
fn binding(prefs: &Preferences, request: &FileRequest) -> Result<[u8; 32], String> {
    let data = serde_json::to_vec(&(prefs, request)).map_err(|e| e.to_string())?;
    if data.len() > MAX_FRAME_BYTES {
        return Err("Operation capture exceeds frame budget".into());
    }
    Ok(Sha256::digest(data).into())
}
#[derive(Clone, Debug)]
pub struct DeletionPrompt {
    binding: [u8; 32],
    pub operation: u64,
    pub files: Vec<LocatedFile>,
}
impl DeletionPrompt {
    /// Call only in the explicit affirmative action of the matching confirmation UI.
    pub fn confirm(self) -> DeleteApproval {
        DeleteApproval {
            binding: self.binding,
        }
    }
}
#[derive(Clone, Debug)]
pub struct DeleteApproval {
    binding: [u8; 32],
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CompletionNotice {
    pub operation: u64,
    pub complete: usize,
    pub skipped: usize,
    pub cancelled: usize,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Effects {
    pub operation: u64,
    pub backups: Vec<BackupArtifact>,
    pub notification: Option<CompletionNotice>,
    pub attention: Vec<String>,
}
impl Effects {
    pub fn from_report(
        report: &FileReport,
        prefs: &OperationPreferences,
        backups: Vec<BackupArtifact>,
    ) -> Self {
        let mut attention = report
            .items
            .iter()
            .filter_map(|i| match &i.state {
                ItemState::Failed(e) | ItemState::OutcomeUnknown(e) => Some(e.clone()),
                _ => None,
            })
            .take(16)
            .collect::<Vec<_>>();
        if backups.iter().any(|b| !b.complete) {
            attention.push(
                "An incomplete backup was retained for inspection; no automatic cleanup or replay"
                    .into(),
            );
        }
        let complete = report
            .items
            .iter()
            .filter(|i| matches!(i.state, ItemState::Complete))
            .count();
        let notification =
            (prefs.notify && attention.is_empty() && !report.items.is_empty()).then(|| {
                CompletionNotice {
                    operation: report.operation,
                    complete,
                    skipped: report
                        .items
                        .iter()
                        .filter(|i| matches!(i.state, ItemState::Skipped))
                        .count(),
                    cancelled: report
                        .items
                        .iter()
                        .filter(|i| matches!(i.state, ItemState::Cancelled))
                        .count(),
                }
            });
        Self {
            operation: report.operation,
            backups,
            notification,
            attention,
        }
    }
}
pub struct Outcome {
    pub report: FileReport,
    pub history: HistorySnapshot,
    pub effects: Effects,
}
/// A UI-only recent-list limit. Undo/redo/preserved stacks and uncertainty stay intact.
pub fn history_for_display(
    mut snapshot: HistorySnapshot,
    preferences: &OperationPreferences,
) -> Result<HistorySnapshot, String> {
    preferences.validate()?;
    let excess = snapshot
        .recent
        .len()
        .saturating_sub(preferences.history_limit);
    snapshot.recent.drain(..excess);
    Ok(snapshot)
}
