use super::*;
use crate::preferences::{DeleteApproval, Effects, Outcome, Preferences};
use std::sync::Arc;

fn same_name_roster(
    request: &FileRequest,
    current: &FileConflict,
    cancel: &Cancel,
) -> Arc<[ConflictCandidate]> {
    let mut roster = vec![current.candidate()];
    if matches!(request.command, FileCommand::Transfer(_)) {
        for (item, source) in request.captured.sources.iter().enumerate().skip(current.item + 1) {
            if cancel.is_cancelled() {
                break;
            }
            let Some(name) = source.path.file_name() else { continue };
            let target = request.captured.target.path.join(name);
            let Ok(target_meta) = fs::symlink_metadata(&target) else { continue };
            let Ok(existing) = platform::locate(&target) else { continue };
            if existing.id == source.id {
                continue;
            }
            let Ok(source_meta) = fs::symlink_metadata(&source.path) else { continue };
            roster.push(ConflictCandidate {
                item,
                source: source.clone(),
                existing,
                source_directory: source_meta.is_dir(),
                existing_directory: target_meta.is_dir(),
            });
        }
    }
    roster.into()
}

fn with_current(roster: &mut Arc<[ConflictCandidate]>, current: &FileConflict) {
    let candidate = current.candidate();
    match roster.binary_search_by_key(&current.item, |entry| entry.item) {
        Ok(index) if roster[index] == candidate => {}
        Ok(index) => Arc::make_mut(roster)[index] = candidate,
        Err(index) => {
            let mut updated = roster.to_vec();
            updated.insert(index, candidate);
            *roster = updated.into();
        }
    }
}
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
        let mut roster = None;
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
            |mut conflict| {
                if prefs.operations.conflict == crate::preferences::ConflictPolicy::Ask {
                    let detected = roster.get_or_insert_with(|| same_name_roster(request, &conflict, cancel));
                    with_current(detected, &conflict);
                    conflict.roster = detected.clone();
                }
                prefs.resolve_conflict(conflict, &mut ask)
            },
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
