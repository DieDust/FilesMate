use crate::*;
use fm_operations::copy_control::{CopyPausePhase, CopyPauseSnapshot};

pub(super) fn apply(value: &mut FileOperationProgress, copy: CopyPauseSnapshot) {
    value.revision = value.revision.saturating_add(copy.revision);
    if value.kind != FileOperationKind::Copy || value.status.terminal() {
        return;
    }
    value.pause = ProgressPause {
        requested: copy.requested,
        acknowledged: copy.acknowledged,
    };
    if value.cancellation.requested {
        return;
    }
    let available = matches!(
        copy.phase,
        CopyPausePhase::Preparing | CopyPausePhase::Copying
    );
    let conflict = value.status == FileProgressStatus::WaitingForConflict;
    if !conflict {
        value.status = if copy.resume_pending {
            FileProgressStatus::ResumeRequested
        } else if copy.acknowledged {
            FileProgressStatus::Paused
        } else if copy.requested {
            FileProgressStatus::PauseRequested
        } else {
            value.status
        };
    }
    if copy.acknowledged {
        value.indeterminate = false;
    }
    value.controls.pause = ProgressControl {
        supported: available
            && !copy.requested
            && !copy.acknowledged
            && !copy.resume_pending
            && !conflict,
        reason: if !available || conflict {
            Some(ProgressControlUnavailable::OutsideCopyPhase)
        } else if copy.resume_pending {
            Some(ProgressControlUnavailable::ResumePending)
        } else if copy.acknowledged {
            Some(ProgressControlUnavailable::AlreadyPaused)
        } else if copy.requested {
            Some(ProgressControlUnavailable::PausePending)
        } else {
            None
        },
    };
    value.controls.resume = ProgressControl {
        supported: copy.requested && !copy.resume_pending,
        reason: if copy.resume_pending {
            Some(ProgressControlUnavailable::ResumePending)
        } else if !copy.requested {
            Some(ProgressControlUnavailable::NotPaused)
        } else {
            None
        },
    };
}

impl Runtime {
    fn copy_control_for(
        &self,
        operation: u64,
    ) -> Result<&fm_operations::copy_control::CopyControl, String> {
        let progress = self
            .file_operation_progress()
            .ok_or("No file operation is active")?;
        if self.operation.is_none()
            || progress.operation != operation
            || progress.status.terminal()
            || progress.cancellation.requested
        {
            return Err("Operation is stale, terminal or cancelling".into());
        }
        self.copy_pause
            .as_ref()
            .ok_or_else(|| "Pause/resume is unsupported for this operation".into())
    }
    /// Nonblocking request. Paused is acknowledged only at a copy checkpoint.
    pub fn pause_operation(&self, operation: u64) -> Result<(), String> {
        let control = self.copy_control_for(operation)?;
        if !self
            .file_operation_progress()
            .is_some_and(|p| p.controls.pause.supported)
        {
            return Err("Pause is unavailable in the current phase".into());
        }
        control.request_pause().map_err(str::to_owned)?;
        self.tx.wake_handle().notify();
        Ok(())
    }
    /// Continue the same worker, handles, hash state and offset; never replay.
    pub fn resume_operation(&self, operation: u64) -> Result<(), String> {
        self.copy_control_for(operation)?
            .request_resume()
            .map_err(str::to_owned)?;
        self.tx.wake_handle().notify();
        Ok(())
    }
}

#[cfg(all(test, windows))]
#[path = "copy_pause_tests.rs"]
mod tests;
