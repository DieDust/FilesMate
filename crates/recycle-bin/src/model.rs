use fm_contracts::{FileId, LoadState, OperationProgress, OperationResult};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const SCHEMA: u16 = 1;
pub const MAX_SELECTION: usize = 256;
pub const MAX_ENTRIES: usize = 100_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RecycleTicket {
    pub session: u64,
    pub generation: u64,
    pub operation: u64,
}

/// Opaque Shell name plus filesystem identity and recycle generation evidence.
/// A filename or original path alone is never a selection identity.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct RecycleIdentity {
    pub parsing_name: Vec<u16>,
    pub file_id: FileId,
    pub deleted_filetime: u64,
    #[serde(with = "fm_contracts::platform_path")]
    pub original_path: PathBuf,
}
impl RecycleIdentity {
    pub fn validate(&self) -> Result<(), Failure> {
        if self.parsing_name.is_empty()
            || self.parsing_name.len() > 32767
            || self.parsing_name.contains(&0)
            || self.deleted_filetime == 0
            || !self.original_path.is_absolute()
            || self.original_path.file_name().is_none()
        {
            return Err(Failure::new(
                ErrorKind::InvalidRequest,
                "Invalid recycle identity",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ErrorKind {
    InvalidRequest,
    Busy,
    Cancelled,
    StaleIdentity,
    Conflict,
    Permission,
    Metadata,
    Provider,
    Limit,
    Unsupported,
    OutcomeUnknown,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Failure {
    pub kind: ErrorKind,
    pub message: String,
    pub hresult: Option<i32>,
}
impl Failure {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            hresult: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecycleEntry {
    pub identity: Option<RecycleIdentity>,
    pub name: String,
    #[serde(with = "fm_contracts::platform_path::optional")]
    pub original_path: Option<PathBuf>,
    /// UTC Windows FILETIME, 100ns since 1601. Never localize in the provider.
    pub deleted_filetime: Option<u64>,
    /// Shell-reported size; unknown is distinct from zero. No recursive walk.
    pub size: Option<u64>,
    pub directory: Option<bool>,
    pub errors: Vec<Failure>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RestoreRequest {
    pub schema: u16,
    pub selected: Vec<RecycleIdentity>,
}
impl RestoreRequest {
    pub fn validate(&self) -> Result<(), Failure> {
        if self.schema != SCHEMA || self.selected.is_empty() || self.selected.len() > MAX_SELECTION
        {
            return Err(Failure::new(
                ErrorKind::InvalidRequest,
                "Select between 1 and 256 recycle identities",
            ));
        }
        let mut seen = std::collections::HashSet::new();
        for id in &self.selected {
            id.validate()?;
            if !seen.insert(id) {
                return Err(Failure::new(
                    ErrorKind::InvalidRequest,
                    "Duplicate recycle identity",
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RestoreItemReport {
    pub identity: RecycleIdentity,
    pub result: OperationResult,
    pub error: Option<Failure>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct EmptyProgress {
    pub completed_items: u64,
    pub total_items: u64,
    pub completed_bytes: u64,
    pub total_bytes: u64,
}

impl EmptyProgress {
    pub fn to_detail(self) -> Option<fm_contracts::OperationProgressDetail> {
        (self.total_items > 0).then_some(fm_contracts::OperationProgressDetail::Steps {
            completed: self.completed_items.min(self.total_items),
            total: self.total_items,
            source: None,
        })
    }

    pub fn from_operation_progress(progress: &OperationProgress) -> Option<Self> {
        let (completed_items, total_items) = match &progress.detail {
            Some(fm_contracts::OperationProgressDetail::Steps {
                completed, total, ..
            }) => (*completed, *total),
            _ => (0, 0),
        };
        if total_items == 0 && progress.total_bytes == 0 {
            return None;
        }
        Some(Self {
            completed_items: completed_items.min(total_items),
            total_items,
            completed_bytes: progress.completed_bytes.min(progress.total_bytes),
            total_bytes: progress.total_bytes,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum EmptyScope {
    /// Current user's bin across all drives. Confirmation must say all drives.
    CurrentUserAllDrives,
}
/// Only the host's explicit permanent-deletion confirmation creates this token.
/// It cannot be deserialized, cloned, or reused after submission.
pub struct EmptyConfirmation {
    pub(crate) scope: EmptyScope,
}
impl EmptyConfirmation {
    pub fn after_explicit_user_confirmation(
        scope: EmptyScope,
        permanent: bool,
    ) -> Result<Self, Failure> {
        if !permanent {
            return Err(Failure::new(
                ErrorKind::InvalidRequest,
                "Permanent deletion requires explicit confirmation",
            ));
        }
        Ok(Self { scope })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum RecycleEvent {
    Entries {
        ticket: RecycleTicket,
        entries: Vec<RecycleEntry>,
    },
    Progress {
        ticket: RecycleTicket,
        progress: OperationProgress,
    },
    Listed {
        ticket: RecycleTicket,
        state: LoadState,
        count: usize,
        error: Option<Failure>,
    },
    Restored {
        ticket: RecycleTicket,
        items: Vec<RestoreItemReport>,
    },
    EmptyFinished {
        ticket: RecycleTicket,
        error: Option<Failure>,
    },
    Failed {
        ticket: RecycleTicket,
        error: Failure,
    },
}
impl RecycleEvent {
    pub fn ticket(&self) -> RecycleTicket {
        match self {
            Self::Entries { ticket, .. }
            | Self::Progress { ticket, .. }
            | Self::Listed { ticket, .. }
            | Self::Restored { ticket, .. }
            | Self::EmptyFinished { ticket, .. }
            | Self::Failed { ticket, .. } => *ticket,
        }
    }
    pub fn terminal(&self) -> bool {
        !matches!(self, Self::Entries { .. } | Self::Progress { .. })
    }
}
