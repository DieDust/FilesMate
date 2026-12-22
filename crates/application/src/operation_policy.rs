//! Shared operation-center admission state. No filesystem or independent mutation queue.
use fm_contracts::*;
pub use fm_operations::preferences::{
    CompletionNotice, DeleteApproval, DeletionPrompt, Effects, Preferences,
};

/// Only include known, pending pairs of the same kind. A file/folder mismatch
/// always needs its own decision, even when both kinds occur in a transfer.
pub fn remaining_conflicts(current: &FileConflict) -> impl Iterator<Item = &ConflictCandidate> {
    let kind = current.comparison.as_ref().and_then(|proof| {
        (proof.source.directory == proof.existing.directory).then_some(proof.source.directory)
    });
    current.roster.iter().filter(move |pair| {
        pair.item > current.item
            && kind == Some(pair.source_directory)
            && pair.source_directory == pair.existing_directory
    })
}

pub(super) struct ConflictReply {
    pub choice: ConflictChoice,
    pub apply_to_remaining: bool,
}

#[derive(Clone, Debug)]
pub struct PendingDelete {
    pub operation: u64,
    pub files: Vec<LocatedFile>,
    pub network_count: usize,
    pub permanent: bool,
}
pub struct Admitted {
    pub request: FileRequest,
    pub preferences: Preferences,
    pub approval: Option<DeleteApproval>,
}
struct Pending {
    request: FileRequest,
    preferences: Preferences,
    prompt: DeletionPrompt,
}
#[derive(Default)]
pub struct Gate {
    preferences: Preferences,
    pending: Option<Pending>,
}
impl Gate {
    pub fn apply(&mut self, preferences: Preferences) -> Result<(), String> {
        preferences.validate()?;
        if self.preferences != preferences {
            self.pending = None;
        }
        self.preferences = preferences;
        Ok(())
    }
    pub fn preferences(&self) -> &Preferences {
        &self.preferences
    }
    /// All directory, collection, keyboard, menu, paste and history requests use this entry.
    pub fn prepare(&mut self, mut request: FileRequest) -> Result<Option<Admitted>, String> {
        if self.pending.is_some() {
            return Err("Resolve or cancel the pending recycle confirmation first".into());
        }
        if matches!(request.command, FileCommand::Recycle) && self.preferences.operations.permanent_delete
            && matches!(request.captured.origin, CommandOrigin::Keyboard | CommandOrigin::Toolbar
                | CommandOrigin::Menu | CommandOrigin::Accessibility)
        {
            request.command = FileCommand::DeletePermanent;
        }
        #[cfg(windows)]
        if matches!(request.command, FileCommand::Recycle) {
            use fm_platform_windows::shell_commands::features::home::is_network_path;
            let permanent: Vec<_> = request.captured.sources.iter().enumerate()
                .filter_map(|(index, file)| is_network_path(&file.path).then_some(index))
                .collect();
            if !permanent.is_empty() {
                request.command = FileCommand::DeleteNetwork { permanent };
            }
        }
        if let Some(prompt) = self.preferences.deletion_prompt(&request)? {
            self.pending = Some(Pending {
                request,
                preferences: self.preferences.clone(),
                prompt,
            });
            return Ok(None);
        }
        Ok(Some(Admitted {
            request,
            preferences: self.preferences.clone(),
            approval: None,
        }))
    }
    pub fn pending_delete(&self) -> Option<PendingDelete> {
        self.pending.as_ref().map(|p| PendingDelete {
            operation: p.request.captured.id,
            files: p.request.captured.sources.clone(),
            network_count: match &p.request.command {
                FileCommand::DeleteNetwork { permanent } => permanent.len(),
                _ => 0,
            },
            permanent: matches!(p.request.command, FileCommand::DeletePermanent),
        })
    }
    pub fn pending_delete_operation(&self) -> Option<u64> {
        self.pending.as_ref().map(|p| p.request.captured.id)
    }
    /// Integration calls only from the affirmative action for this exact displayed operation.
    pub fn confirm_delete(&mut self, operation: u64) -> Result<Admitted, String> {
        if self
            .pending
            .as_ref()
            .is_none_or(|p| p.request.captured.id != operation)
        {
            return Err("Recycle confirmation is stale or closed".into());
        }
        let pending = self.pending.take().unwrap();
        let approval = pending.prompt.confirm();
        pending
            .preferences
            .admit(&pending.request, Some(&approval))?;
        Ok(Admitted {
            request: pending.request,
            preferences: pending.preferences,
            approval: Some(approval),
        })
    }
    /// Navigation, capture invalidation, dialog dismissal and owner close cancel pending intent.
    pub fn cancel_delete(&mut self) {
        self.pending = None;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use fm_operations::preferences::DeletePolicy;
    #[cfg(windows)]
    #[test]
    fn network_delete_always_confirms_and_only_marks_network_items_as_permanent() {
        let mut selection = request(41);
        let mut network = selection.captured.sources[0].clone();
        network.path = r"\\server\share\sample.txt".into();
        network.id.object += 1;
        selection.captured.sources.push(network);
        let mut gate = Gate::default();
        assert!(gate.prepare(selection).unwrap().is_none());
        let pending = gate.pending_delete().unwrap();
        assert_eq!((pending.files.len(), pending.network_count), (2, 1));
        let admitted = gate.confirm_delete(41).unwrap();
        assert!(matches!(&admitted.request.command, FileCommand::DeleteNetwork { permanent } if permanent == &[1]));
        assert!(admitted.preferences.admit(&admitted.request, None).is_err());
        assert!(admitted.preferences.admit(&admitted.request, admitted.approval.as_ref()).is_ok());
    }
    #[test]
    fn permanent_delete_setting_routes_before_the_recycle_or_network_path() {
        let mut gate = Gate::default();
        let mut prefs = Preferences::default();
        prefs.operations.delete = DeletePolicy::ConfirmRecycle;
        prefs.operations.permanent_delete = true;
        gate.apply(prefs.clone()).unwrap();
        assert!(gate.prepare(request(51)).unwrap().is_none());
        assert!(gate.pending_delete().unwrap().permanent);
        let admitted = gate.confirm_delete(51).unwrap();
        assert!(matches!(admitted.request.command, FileCommand::DeletePermanent));
        assert!(admitted.preferences.admit(&admitted.request, None).is_err());

        prefs.operations.confirm_permanent_delete = false;
        gate.apply(prefs.clone()).unwrap();
        let admitted = gate.prepare(request(52)).unwrap().unwrap();
        assert!(matches!(admitted.request.command, FileCommand::DeletePermanent));
        assert!(admitted.approval.is_none());
        assert!(admitted.preferences.admit(&admitted.request, None).is_ok());

        prefs.operations.permanent_delete = false;
        gate.apply(prefs).unwrap();
        assert!(gate.prepare(request(53)).unwrap().is_none());
        assert!(!gate.pending_delete().unwrap().permanent);
    }

    fn request(id: u64) -> FileRequest {
        FileRequest {
            schema: OPERATION_SCHEMA,
            command: FileCommand::Recycle,
            captured: OperationIntent {
                id,
                origin: CommandOrigin::Menu,
                kind: OperationKind::Copy,
                sources: vec![LocatedFile {
                    id: FileId {
                        volume: 1,
                        object: 2,
                    },
                    path: "C:/fixture/a".into(),
                }],
                target: LocatedFile {
                    id: FileId {
                        volume: 1,
                        object: 3,
                    },
                    path: "C:/fixture".into(),
                },
            },
        }
    }
    #[test]
    fn operation_policy_confirmation_is_capture_bound_and_invalidated_by_settings() {
        let mut gate = Gate::default();
        let mut prefs = Preferences::default();
        prefs.operations.delete = DeletePolicy::ConfirmRecycle;
        gate.apply(prefs.clone()).unwrap();
        assert!(gate.prepare(request(1)).unwrap().is_none());
        assert!(gate.confirm_delete(2).is_err());
        assert!(gate.prepare(request(2)).is_err());
        let approved = gate.confirm_delete(1).unwrap();
        assert!(
            prefs
                .admit(&approved.request, approved.approval.as_ref())
                .is_ok()
        );
        assert!(
            prefs
                .admit(&request(2), approved.approval.as_ref())
                .is_err()
        );
        assert!(gate.prepare(request(3)).unwrap().is_none());
        prefs.operations.notify = false;
        gate.apply(prefs).unwrap();
        assert!(gate.pending_delete().is_none());
        assert!(gate.confirm_delete(3).is_err());
    }
    #[test]
    fn operation_policy_invalid_settings_preserve_state_and_cancel_never_dispatches() {
        let mut gate = Gate::default();
        let mut prefs = Preferences::default();
        prefs.operations.delete = DeletePolicy::ConfirmRecycle;
        gate.apply(prefs.clone()).unwrap();
        gate.prepare(request(9)).unwrap();
        prefs.operations.history_limit = 0;
        assert!(gate.apply(prefs).is_err());
        assert!(gate.pending_delete().is_some());
        gate.cancel_delete();
        assert!(gate.confirm_delete(9).is_err());
    }
}
