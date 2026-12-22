//! The existing operation worker with one immutable preference snapshot per request.
use crate::*;
use fm_operations::preferences::{DeleteApproval, Preferences};
impl Runtime {
    /// Configure only at application initialization. This grants no OS/sandbox permission.
    pub fn configure_operation_scope(&mut self, scope: fm_operations::coordinator::ExecutionScope) -> Result<(), String> {
        if self.coordinator.is_some() || self.operation.is_some() || self.operation_scope.is_some() {
            return Err("Operation scope is already bound".into());
        }
        self.operation_scope = Some(scope);
        Ok(())
    }
    /// The same immutable startup policy drives system execution and menu preflight.
    /// Unconfigured library/acceptance callers remain isolated, never permissive.
    pub fn system_scope(&self, roots: Vec<PathBuf>) -> fm_contracts::ExecutionScope {
        self.operation_scope(roots)
    }
    pub(super) fn operation_scope(&self, roots: Vec<PathBuf>) -> fm_operations::coordinator::ExecutionScope {
        self.operation_scope.clone().unwrap_or(fm_operations::coordinator::ExecutionScope::Isolated(roots))
    }
    fn operation_coordinator(
        &mut self,
        sample_roots: Vec<PathBuf>,
    ) -> Result<Arc<std::sync::Mutex<fm_operations::coordinator::Coordinator>>, String> {
        if self.coordinator.is_none() {
            let journal = owned_history_directory().join(format!(
                "process-{}-{}.jsonl",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            self.coordinator = Some(Arc::new(std::sync::Mutex::new(
                fm_operations::coordinator::Coordinator::new_for_scope(self.operation_scope(sample_roots), &journal)
                    .map_err(|e| e.to_string())?,
            )));
        }
        Ok(self.coordinator.as_ref().unwrap().clone())
    }

    pub fn begin_recycle_receipt(
        &mut self,
        operation: u64,
        command: FileCommand,
        sample_roots: Vec<PathBuf>,
    ) -> Result<fm_operations::coordinator::history::RecycleReceipt, String> {
        if self.is_shutting_down() || self.operation.is_some() {
            return Err("A shared operation is already active or shutting down".into());
        }
        self.invalidate_history_checks();
        let coordinator = self.operation_coordinator(sample_roots)?;
        let receipt = coordinator.lock().map_err(|_| "History lock failed")?
            .begin_recycle_receipt(operation, command).map_err(|error| error.to_string())?;
        self.file_progress = None;
        self.operation = Some(Cancel::default());
        Ok(receipt)
    }

    pub fn finish_recycle_receipt(
        &mut self,
        receipt: fm_operations::coordinator::history::RecycleReceipt,
        items: Vec<ItemReceipt>,
    ) -> Result<(FileReport, fm_operations::coordinator::history::HistorySnapshot), String> {
        let coordinator = self.coordinator.as_ref().ok_or("History coordinator missing")?;
        let mut coordinator = coordinator.lock().map_err(|_| "History lock failed")?;
        let report = coordinator.finish_recycle_receipt(receipt, items)
            .map_err(|error| error.to_string())?;
        Ok((report, coordinator.history_snapshot()))
    }

    pub fn operate_request_with_preferences(
        &mut self,
        request: FileRequest,
        sample_roots: Vec<PathBuf>,
        preferences: Preferences,
        approval: Option<DeleteApproval>,
    ) -> Result<(), String> {
        self.operate_request_with_content(request, sample_roots, preferences, approval, None)
    }

    pub fn operate_request_with_content(
        &mut self,
        request: FileRequest,
        sample_roots: Vec<PathBuf>,
        preferences: Preferences,
        approval: Option<DeleteApproval>,
        content: Option<Vec<u8>>,
    ) -> Result<(), String> {
        if self.is_shutting_down() {return Err("Application shutdown has stopped new operations".into());}
        preferences.admit(&request, approval.as_ref())?;
        if self.operation.is_some() {
            return Err("operation already active".into());
        }
        self.invalidate_history_checks();
        let coordinator = self.operation_coordinator(sample_roots)?;
        let progress_state=Arc::new(std::sync::Mutex::new(operation_progress::Tracker::new(&request)));
        self.file_progress=Some(progress_state.clone());
        let copy_pause=matches!(request.command,FileCommand::Transfer(OperationKind::Copy))
            .then(fm_operations::copy_control::CopyControl::new);
        self.copy_pause=copy_pause.clone();
        let cancel = Cancel::default();
        self.operation = Some(cancel.clone());
        let tx = self.tx.clone();
        let (decision, decision_rx) = mpsc::sync_channel(1);
        self.conflict_reply = Some(decision);
        let observed=progress_state.clone();let conflicts=progress_state.clone();let finished=progress_state.clone();
        let spawned = thread::Builder::new()
            .name("fm-operation-policy".into())
            .spawn(move || {
                let mut coordinator = coordinator.lock().unwrap();
                // Keep decisions local to this transfer. The coordinator still verifies,
                // backs up and journals each item through the normal conflict path.
                let mut confirmed = std::collections::HashMap::new();
                let outcome = coordinator.run_with_preferences_and_content(
                    &request,
                    &preferences,
                    approval.as_ref(),
                    &cancel,
                    copy_pause.as_ref(),
                    content.as_deref(),
                    |p| {
                        let _ = tx.try_send(Event::Progress(p));
                    },
                    |p| {observed.lock().unwrap_or_else(|e|e.into_inner()).observe(p);},
                    |conflict| {
                        if cancel.is_cancelled() {
                            return ConflictChoice::Cancel;
                        }
                        if let Some((expected, choice)) = confirmed.remove(&conflict.item)
                            && conflict.candidate() == expected
                        {
                            return choice;
                        }
                        conflicts.lock().unwrap_or_else(|e|e.into_inner()).conflict(&conflict);
                        if tx.send(Event::Conflict(conflict.clone())).is_err() {
                            return ConflictChoice::Cancel;
                        }
                        loop {
                            if cancel.is_cancelled() {
                                return ConflictChoice::Cancel;
                            }
                            match decision_rx.recv_timeout(std::time::Duration::from_millis(20)) {
                                Ok(reply) => {
                                    if reply.apply_to_remaining && reply.choice != ConflictChoice::Cancel {
                                        for pair in operation_policy::remaining_conflicts(&conflict) {
                                            confirmed.insert(pair.item, (pair.clone(), reply.choice));
                                        }
                                    }
                                    return reply.choice;
                                }
                                Err(mpsc::RecvTimeoutError::Disconnected) => {
                                    return ConflictChoice::Cancel;
                                }
                                Err(mpsc::RecvTimeoutError::Timeout) => {}
                            }
                        }
                    },
                );
                drop(coordinator);
                finished.lock().unwrap_or_else(|e|e.into_inner()).finish(&outcome.report);
                let report = outcome.report;
                let history = outcome.history;
                let _ = tx.send(Event::OperationEffects(outcome.effects));
                // Operation terminal cannot be dropped by cancellation or progress pressure.
                let _ = tx.send(Event::FileOperation { report, history });
            });
        if let Err(e) = spawned {
            if let Some(copy)=&self.copy_pause {copy.finish();}
            progress_state.lock().unwrap_or_else(|e|e.into_inner()).fail_start(e.to_string());
            self.operation_finished();
            return Err(e.to_string());
        }
        Ok(())
    }
}
