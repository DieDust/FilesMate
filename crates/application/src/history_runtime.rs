use super::*;
use fm_operations::coordinator::{
    Coordinator,
    history::{HistorySnapshot, RecoveryReview},
};
use std::path::{Path, PathBuf};
pub fn owned_history_directory() -> PathBuf {
    data_directory().join("operations-v1")
}
fn owned_journal(directory: &Path, path: &Path) -> Result<PathBuf, String> {
    let parent = directory.canonicalize().map_err(|e| e.to_string())?;
    if std::fs::symlink_metadata(path)
        .map_err(|e| e.to_string())?
        .file_type()
        .is_symlink()
    {
        return Err("Journal link is not owned".into());
    }
    let file = path.canonicalize().map_err(|e| e.to_string())?;
    if file.parent() != Some(parent.as_path()) || file.extension().is_none_or(|e| e != "jsonl") {
        return Err("Journal is outside the owned history directory".into());
    }
    Ok(file)
}

pub(crate) fn read_history_directory(
    directory: &Path,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<(PathBuf, RecoveryReview)>, String> {
    let mut newest = std::collections::BTreeSet::new();
    if directory.try_exists().map_err(|error| error.to_string())? {
        for (index, entry) in std::fs::read_dir(directory).map_err(|error| error.to_string())?.enumerate() {
            if cancelled() {
                return Err("Journal review cancelled".into());
            }
            if index >= 4096 {
                return Err("Journal enumeration budget exceeded; no partial review".into());
            }
            let path = entry.map_err(|error| error.to_string())?.path();
            if path.extension().is_some_and(|extension| extension == "jsonl") {
                newest.insert(path);
                if newest.len() > 32 {
                    newest.pop_first();
                }
            }
        }
    }
    let mut reviews = Vec::new();
    for path in newest.into_iter().rev() {
        if cancelled() {
            return Err("Journal review cancelled".into());
        }
        let path = owned_journal(directory, &path)?;
        let review = Coordinator::review_journal(&path).unwrap_or_else(|error| RecoveryReview {
            status: fm_operations::coordinator::history::RecoveryStatus::OutcomeUnknown,
            notice: error.to_string(),
            snapshot: None,
        });
        reviews.push((path, review));
    }
    Ok(reviews)
}
impl Runtime {
    /// Capture only the writer for this history session, before the UAC wait.
    /// The blocking journal commit is performed by the worker, never the UI.
    pub fn permission_history_writer(&self) -> impl FnOnce(&fm_operations::coordinator::permission_history::PermissionUpdate) -> bool + Send + 'static {
        let current = self.coordinator.clone();
        move |result| {
            current.is_some_and(|writer| writer.lock().is_ok_and(|mut c| c.record_permission_update(result).is_ok()))
        }
    }

    pub fn review_owned_history(&mut self, generation: u64) -> Result<(), String> {
        if self.operation.is_some() {
            return Err("Operation gate is busy".into());
        }
        let permit = self.permit().ok_or("History workers are busy")?;
        let cancel = Cancel::default();
        self.operation = Some(cancel.clone());
        let tx = self.tx.clone();
        let spawned = std::thread::Builder::new()
            .name("fm-history".into())
            .spawn(move || {
                let _permit = permit;
                let result = read_history_directory(&owned_history_directory(), || cancel.is_cancelled());
                let _ = tx.send(Event::HistoryReviewed { generation, result });
            });
        if let Err(e) = spawned {
            self.operation_finished();
            return Err(e.to_string());
        }
        Ok(())
    }
    pub fn resume_owned_history(
        &mut self,
        generation: u64,
        roots: Vec<PathBuf>,
        path: PathBuf,
    ) -> Result<(), String> {
        if self.operation.is_some() {
            return Err("Operation gate is busy".into());
        }
        if let Some(current) = &self.coordinator {
            let history = current
                .lock()
                .map_err(|_| "Coordinator poisoned")?
                .history_snapshot();
            if history.outcome_unknown
                || !history.undo.is_empty()
                || !history.redo.is_empty()
                || !history.preserved.is_empty()
            {
                return Err(
                    "Current history is active or unresolved; it cannot be replaced".into(),
                );
            }
        }
        let path = owned_journal(&owned_history_directory(), &path)?;
        let scope = self.operation_scope(roots);
        let permit = self.permit().ok_or("History workers are busy")?;
        let cancel = Cancel::default();
        self.operation = Some(cancel.clone());
        let tx = self.tx.clone();
        let spawned = std::thread::Builder::new()
            .name("fm-history".into())
            .spawn(move || {
                let _permit = permit;
                let result = (|| {
                    if cancel.is_cancelled() {
                        return Err("Resume cancelled before validation".into());
                    }
                    let coordinator =
                        Coordinator::resume_for_scope(scope, &path).map_err(|e| e.to_string())?;
                    let bound = coordinator.history_snapshot().next_operation_id;
                    if bound.is_none_or(|n| n >= i64::MAX as u64) {
                        return Err("Operation identifier budget exhausted; no resume".into());
                    }
                    if cancel.is_cancelled() {
                        return Err("Resume cancelled after validation".into());
                    }
                    Ok(Arc::new(std::sync::Mutex::new(coordinator)))
                })();
                let _ = tx.send(Event::HistoryResumed { generation, result, continuing: false });
            });
        if let Err(e) = spawned {
            self.operation_finished();
            return Err(e.to_string());
        }
        Ok(())
    }

    pub fn continue_file_operations(&mut self, generation: u64) -> Result<(), String> {
        if self.is_shutting_down() || self.operation.is_some() {
            return Err("Operation gate is busy or shutting down".into());
        }
        let current = self.coordinator.clone().ok_or("History coordinator is missing")?;
        let permit = self.permit().ok_or("History workers are busy")?;
        let cancel = Cancel::default();
        self.operation = Some(cancel.clone());
        let tx = self.tx.clone();
        if let Err(error) = thread::Builder::new().name("fm-history-continue".into()).spawn(move || {
            let _permit = permit;
            let result = (|| {
                if cancel.is_cancelled() {
                    return Err("Starting a new operation history was cancelled".into());
                }
                let coordinator = current.lock().map_err(|_| "History lock failed")?
                    .continue_with_new_journal().map_err(|e| e.to_string())?;
                Ok(Arc::new(std::sync::Mutex::new(coordinator)))
            })();
            let _ = tx.send(Event::HistoryResumed { generation, result, continuing: true });
        }) {
            self.operation_finished();
            return Err(error.to_string());
        }
        Ok(())
    }
    pub fn install_history(
        &mut self,
        coordinator: Arc<std::sync::Mutex<Coordinator>>,
    ) -> Result<HistorySnapshot, String> {
        if self.operation.is_none() {
            return Err("Resume gate is no longer active".into());
        }
        if self.operation.as_ref().is_some_and(Cancel::is_cancelled) {
            return Err("Cancelled resume cannot be installed".into());
        }
        let snapshot = coordinator
            .lock()
            .map_err(|_| "Coordinator poisoned")?
            .history_snapshot();
        self.invalidate_history_checks();
        self.coordinator = Some(coordinator);
        self.operation_finished();
        Ok(snapshot)
    }
}
