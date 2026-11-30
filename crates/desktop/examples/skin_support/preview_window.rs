// Generated from src/preview_window.rs by Build-Host.ps1; never hand edit.
use fm_contracts::*;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInformation {
    pub attributes: Option<u32>,
    pub verification: EntryVerification,
    pub file: LocatedFile,
    pub name: String,
    pub is_dir: bool,
    pub size: Option<u64>,
    pub modified_ms: u64,
    pub created_ms: Option<u64>,
    pub accessed_ms: Option<u64>,
}
impl FileInformation {
    pub fn from_entry(entry: &Entry) -> Self {
        Self {
            attributes:entry.details.attributes,
            verification:entry.details.verification.clone(),
            file: entry.file.clone(),
            name: entry.name.clone(),
            is_dir: entry.is_dir,
            size: (!entry.is_dir).then_some(entry.size),
            modified_ms: entry.modified_ms,
            created_ms: entry.details.created_ms,
            accessed_ms: entry.details.accessed_ms,
        }
    }
}

#[path = "../../src/preview_ui/information.rs"]
mod information;
pub use information::{information_view, information_view_with_density, DetailsDensity};
