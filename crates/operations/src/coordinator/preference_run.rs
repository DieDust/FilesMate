use super::*;
use crate::preferences::{DeleteApproval, Effects, Outcome, Preferences};
impl Coordinator {
    /// This is the same coordinator and durable journal; no parallel mutation queue.
    pub fn run_with_preferences(
        &mut self,
        request: &FileRequest,
        prefs: &Preferences,
        approval: Option<&DeleteApproval>,
        cancel: &Cancel,
        progress: impl FnMut(OperationProgress),
        ask: impl FnMut(FileConflict) -> ConflictChoice,
    ) -> Outcome {
        self.run_with_preferences_observed(request, prefs, approval, cancel, progress, |_| {}, ask)
    }
    /// Observe typed work independently of the UI visibility preference.
    pub fn run_with_preferences_observed(
        &mut self, request: &FileRequest, prefs: &Preferences, approval: Option<&DeleteApproval>,
        cancel: &Cancel, progress: impl FnMut(OperationProgress),
        observe: impl FnMut(&OperationProgress), ask: impl FnMut(FileConflict) -> ConflictChoice,
    ) -> Outcome {
        self.run_with_preferences_controlled(request,prefs,approval,cancel,None,progress,observe,ask)
    }
    /// Only Copy uses the cooperative staging checkpoints. Other commands retain
    /// their existing atomic/noninterruptible execution and unsupported controls.
    pub fn run_with_preferences_controlled(
        &mut self, request: &FileRequest, prefs: &Preferences, approval: Option<&DeleteApproval>,
        cancel: &Cancel, control: Option<&crate::copy_control::CopyControl>,
        progress: impl FnMut(OperationProgress), observe: impl FnMut(&OperationProgress),
        ask: impl FnMut(FileConflict) -> ConflictChoice,
    ) -> Outcome {
        self.run_with_preferences_and_content(request, prefs, approval, cancel, control, None, progress, observe, ask)
    }

    /// Clipboard bytes travel with the worker only. History records the existing Create command.
    pub fn run_with_preferences_and_content(
        &mut self, request: &FileRequest, prefs: &Preferences, approval: Option<&DeleteApproval>,
        cancel: &Cancel, control: Option<&crate::copy_control::CopyControl>, content: Option<&[u8]>,
        mut progress: impl FnMut(OperationProgress), mut observe: impl FnMut(&OperationProgress),
        mut ask: impl FnMut(FileConflict) -> ConflictChoice,
    ) -> Outcome {
        let control=control.filter(|_|matches!(request.command,FileCommand::Transfer(OperationKind::Copy)));
        let history_action = matches!(request.command, FileCommand::Undo | FileCommand::Redo);
        let admission=prefs.admit(request,approval).and_then(|()| {
            if !self.user_captured && !history_action && self.undo.len()+self.redo.len()+self.preserved.len() >= prefs.operations.history_limit {
                return Err("Configured history admission limit reached; undo/redo and retained data remain available, no eviction".into());
            }
            if self.backup_run.is_some() { return Err("A preference-scoped operation is already active".into()); }
            Ok(())
        });
        if let Err(message) = admission {
            let report = self.admission_failure(request, error(message));
            let effects = Effects::from_report(&report, &prefs.operations, vec![]);
            if let Some(control)=control {control.finish();}
            return Outcome {
                report,
                history: self.history_snapshot(),
                effects,
            };
        }
        if !history_action && prefs.file_backup.enabled {
            self.backup_run = Some(backup::Run {
                operation: request.captured.id,
                artifacts: vec![],
            });
        }
        let previous_limit = self.active_history_limit;
        self.active_history_limit = prefs.operations.history_limit;
        let mut report = self.run_with_content(
            request,
            content,
            cancel,
            |p| {
                if matches!(&p.detail,Some(OperationProgressDetail::ItemStarted { .. })) {
                    if let Some(control)=control {control.prepare_item();}
                }
                observe(&p);
                if let Some(control)=control {
                    match &p.detail {
                        Some(OperationProgressDetail::CopyCheckpoint { .. })=>control.checkpoint(cancel),
                        Some(OperationProgressDetail::CopyPhaseEnded)=>control.leave_copy_phase(),
                        _=>{},
                    }
                }
                if prefs.operations.show_progress && !matches!(&p.detail,
                    Some(OperationProgressDetail::ItemFinished { .. } | OperationProgressDetail::Destination { .. } | OperationProgressDetail::CopyPhaseEnded)) {
                    progress(p)
                }
            },
            |c| prefs.resolve_conflict(c, &mut ask),
        );
        if let Some(control)=control {control.finish();}
        self.active_history_limit = previous_limit;
        let artifacts = self
            .backup_run
            .take()
            .map(|b| b.artifacts)
            .unwrap_or_default();
        for artifact in &artifacts {
            if !report.changed.contains(&artifact.container) {
                report.changed.push(artifact.container.clone());
            }
        }
        let mut effects = Effects::from_report(&report, &prefs.operations, artifacts);
        if let Some(notice) = self.history_notice.take() { effects.attention.push(notice); }
        Outcome {
            report,
            history: self.history_snapshot(),
            effects,
        }
    }
}
