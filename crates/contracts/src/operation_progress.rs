//! Read-only operation telemetry. Paths describe captured/planned locations;
//! only FileReport and the durable coordinator receipts establish completion.
use crate::{FileCommand, ItemReceipt, LocatedFile, NewFileFormat, OperationKind};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const FILE_PROGRESS_SCHEMA: u16 = 1;

/// Typed work avoids treating the legacy batch/Undo step counters as bytes.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OperationProgressDetail {
    ItemStarted {
        index: usize,
        total: usize,
    },
    ItemFinished {
        receipt: ItemReceipt,
    },
    /// A completed chunk/tree boundary where only a Copy worker may wait.
    CopyCheckpoint {
        completed: u64,
        total: Option<u64>,
    },
    /// Leaves the pause window before verification, publication or cleanup.
    CopyPhaseEnded,
    Bytes {
        completed: u64,
        total: Option<u64>,
    },
    Steps {
        completed: u64,
        total: u64,
        source: Option<LocatedFile>,
    },
    Destination {
        #[serde(with = "crate::platform_path")]
        path: PathBuf,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileOperationKind {
    Copy,
    Move,
    Recycle,
    Delete,
    Rename,
    BatchRename,
    CreateFile,
    CreateFolder,
    Undo,
    Redo,
}
impl FileOperationKind {
    pub fn for_command(command: &FileCommand) -> Self {
        match command {
            FileCommand::Transfer(OperationKind::Copy) => Self::Copy,
            FileCommand::Transfer(OperationKind::Move) => Self::Move,
            FileCommand::Recycle | FileCommand::RestoreRecycleBin | FileCommand::EmptyRecycleBin => Self::Recycle,
            FileCommand::DeleteNetwork { .. } | FileCommand::DeletePermanent => Self::Delete,
            FileCommand::Rename { .. } => Self::Rename,
            FileCommand::BatchRename { .. } => Self::BatchRename,
            FileCommand::Create {
                directory: true, ..
            }
            | FileCommand::CreateFromTemplate {
                format: NewFileFormat::Folder,
                ..
            } => Self::CreateFolder,
            FileCommand::Create { .. } | FileCommand::CreateFromTemplate { .. } => Self::CreateFile,
            FileCommand::Undo => Self::Undo,
            FileCommand::Redo => Self::Redo,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileProgressStatus {
    Preparing,
    Running,
    WaitingForConflict,
    CancelRequested,
    PauseRequested,
    Paused,
    ResumeRequested,
    Succeeded,
    CompletedWithIssues,
    Cancelled,
    Failed,
    OutcomeUnknown,
}
impl FileProgressStatus {
    pub fn terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded
                | Self::CompletedWithIssues
                | Self::Cancelled
                | Self::Failed
                | Self::OutcomeUnknown
        )
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressTargetKind {
    Directory,
    SystemRecycleBin,
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressBasis {
    Bytes,
    Items,
    Steps,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressPercentage {
    pub value: u8,
    pub basis: ProgressBasis,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressCounter {
    pub completed: u64,
    /// None is unknown. Some(0) is a known empty workload.
    pub total: Option<u64>,
    pub overflowed: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressItems {
    pub completed: u64,
    pub total: Option<u64>,
    pub skipped: u64,
    pub cancelled: u64,
    pub failed: u64,
    pub outcome_unknown: u64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressPause {
    pub requested: bool,
    pub acknowledged: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressCancellation {
    pub requested: bool,
    pub acknowledged: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressControlUnavailable {
    Terminal,
    CancellationPending,
    NoResumableCheckpoint,
    OutsideCopyPhase,
    PausePending,
    AlreadyPaused,
    NotPaused,
    ResumePending,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressControl {
    pub supported: bool,
    pub reason: Option<ProgressControlUnavailable>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressControls {
    pub cancel: ProgressControl,
    pub pause: ProgressControl,
    pub resume: ProgressControl,
}
impl ProgressControls {
    pub fn for_status(status: FileProgressStatus) -> Self {
        let reason = if status.terminal() {
            Some(ProgressControlUnavailable::Terminal)
        } else if status == FileProgressStatus::CancelRequested {
            Some(ProgressControlUnavailable::CancellationPending)
        } else {
            None
        };
        let unsupported = ProgressControl {
            supported: false,
            reason: Some(ProgressControlUnavailable::NoResumableCheckpoint),
        };
        Self {
            cancel: ProgressControl {
                supported: reason.is_none(),
                reason,
            },
            pause: unsupported,
            resume: unsupported,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileOperationProgress {
    pub schema: u16,
    pub operation: u64,
    pub revision: u64,
    pub kind: FileOperationKind,
    pub status: FileProgressStatus,
    /// Diagnostic execution phase; UI should localize kind/status instead.
    pub phase: String,
    pub source_count: u64,
    pub current_index: Option<usize>,
    pub source: Option<LocatedFile>,
    pub target_kind: ProgressTargetKind,
    pub target: Option<LocatedFile>,
    /// A planned/observed path, not proof of publication or permission to act.
    #[serde(with = "crate::platform_path::optional")]
    pub current_destination: Option<PathBuf>,
    pub items: ProgressItems,
    /// Whole-operation bytes. Total stays unknown until every item total is known.
    pub bytes: Option<ProgressCounter>,
    pub current_bytes: Option<ProgressCounter>,
    pub steps: Option<ProgressCounter>,
    pub percentage: Option<ProgressPercentage>,
    /// Ongoing work with no reliable whole-operation fraction; never a zero substitute.
    pub indeterminate: bool,
    pub counters_reliable: bool,
    pub cancellation: ProgressCancellation,
    #[serde(default)]
    pub pause: ProgressPause,
    pub controls: ProgressControls,
    pub errors: Vec<String>,
}
