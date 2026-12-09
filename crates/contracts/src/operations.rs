//! Versioned mutation contract. Query code has no coordinator reference.
use crate::*;
#[path = "new_file.rs"]
mod new_file;
pub use new_file::{CustomFileExtension, NewFileFormat};

pub const OPERATION_SCHEMA: u16 = 1;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum FileCommand {
    Transfer(OperationKind),
    Rename {
        name: String,
    },
    BatchRename {
        rule: RenameRule,
        targets: Vec<RenameTarget>,
    },
    Create {
        name: String,
        directory: bool,
    },
    /// The coordinator stages and publishes the payload for the selected format.
    CreateFromTemplate {
        name: String,
        format: NewFileFormat,
    },
    Recycle,
    /// Only these source indices bypass the Windows Recycle Bin. Other items recycle normally.
    DeleteNetwork { permanent: Vec<usize> },
    /// Recorded results from the Recycle Bin service. These commands cannot run as FileRequests.
    RestoreRecycleBin,
    EmptyRecycleBin,
    Undo,
    Redo,
    /// A separately confirmed request to delete the captured items without recycling.
    DeletePermanent,
}
impl FileCommand {
    pub fn is_recycle_receipt(&self) -> bool {
        matches!(self, Self::RestoreRecycleBin | Self::EmptyRecycleBin)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RenameCase {
    #[default]
    Preserve,
    Upper,
    Lower,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RenameNumberPosition {
    Prefix,
    #[default]
    Suffix,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameRule {
    pub base_name: Option<String>,
    pub find: String,
    pub replace: String,
    pub case_sensitive: bool,
    pub prefix: String,
    pub suffix: String,
    pub regex: Option<String>,
    pub regex_replacement: String,
    pub number_start: Option<u64>,
    pub number_width: u8,
    #[serde(default)]
    pub number_position: RenameNumberPosition,
    #[serde(default)]
    pub number_separator: String,
    pub include_extension: bool,
    pub case: RenameCase,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RenameTarget {
    pub source: LocatedFile,
    pub parent: LocatedFile,
    pub name: String,
    pub unchanged: bool,
    pub error: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RenamePlan {
    pub schema: u16,
    pub rule: RenameRule,
    pub targets: Vec<RenameTarget>,
}
impl RenamePlan {
    pub fn valid(&self) -> bool {
        self.schema == 1
            && !self.targets.is_empty()
            && self.targets.len() <= DIRECTORY_OPERATION_LIMIT
            && self.targets.iter().all(|t| t.error.is_none())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileRequest {
    pub schema: u16,
    pub captured: OperationIntent,
    pub command: FileCommand,
}
impl From<OperationIntent> for FileRequest {
    fn from(captured: OperationIntent) -> Self {
        let command = FileCommand::Transfer(captured.kind);
        Self {
            schema: OPERATION_SCHEMA,
            captured,
            command,
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ConflictChoice {
    Skip,
    KeepBoth,
    Replace,
    Cancel,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileConflict {
    pub operation: u64,
    pub item: usize,
    pub source: LocatedFile,
    pub existing: LocatedFile,
    pub directory: bool,
    /// Transient comparison of the source and destination proofs for this decision.
    #[serde(skip)]
    pub comparison: Option<std::sync::Arc<ConflictComparison>>,
    /// Same-name objects discovered for this transfer. Retained only during the decision.
    #[serde(skip)]
    pub roster: std::sync::Arc<[ConflictCandidate]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictCandidate {
    pub item: usize,
    pub source: LocatedFile,
    pub existing: LocatedFile,
    pub source_directory: bool,
    pub existing_directory: bool,
}

impl FileConflict {
    pub fn candidate(&self) -> ConflictCandidate {
        ConflictCandidate {
            item: self.item,
            source: self.source.clone(),
            existing: self.existing.clone(),
            source_directory: self
                .comparison
                .as_ref()
                .is_some_and(|proof| proof.source.directory),
            existing_directory: self.directory,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ConflictComparison {
    pub source: ConflictObject,
    pub generated_source: bool,
    pub existing: ConflictObject,
    pub added: usize,
    pub modified: usize,
    pub removed: usize,
    /// Ordered by effect, then relative path. An empty path refers to the root.
    pub changes: Vec<ConflictChange>,
}

#[derive(Clone, Copy, Debug)]
pub struct ConflictObject {
    pub directory: bool,
    pub bytes: u64,
    pub modified_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictEffect {
    Added,
    Content,
    Timestamp,
    KindChanged,
    Removed,
}

#[derive(Clone, Debug)]
pub struct ConflictChange {
    pub path: PathBuf,
    pub effect: ConflictEffect,
    /// Incoming type for added and modified items, existing type for removals.
    pub directory: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ItemState {
    Complete,
    Skipped,
    Cancelled,
    Failed(String),
    /// A visible mutation may have happened. Never repeat it automatically.
    OutcomeUnknown(String),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ItemReceipt {
    pub item: usize,
    pub source: Option<LocatedFile>,
    pub destination: Option<LocatedFile>,
    pub state: ItemState,
    pub source_removed: bool,
    pub undoable: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileReport {
    pub operation: u64,
    pub command: FileCommand,
    pub items: Vec<ItemReceipt>,
    pub undo_depth: usize,
    /// Successful and uncertain locations invalidate directory/search views.
    pub changed: Vec<LocatedFile>,
}
