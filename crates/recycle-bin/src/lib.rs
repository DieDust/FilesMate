//! System Recycle Bin browsing and explicitly selected restoration.
//! No private recycle metadata parsing and no changes to the deletion coordinator.
mod model;
mod page_state;
mod recycle_bin_host;
mod selection_index;
mod service;
pub use selection_index::RestoreLookupStats;
#[cfg(test)]
mod selection_index_tests;
pub use model::*;
pub use page_state::*;
pub use recycle_bin_host::*;
pub use service::*;
#[cfg(windows)]
mod windows_provider;
#[cfg(windows)]
pub use windows_provider::{RestoreBatchInspection, WindowsProvider};
#[cfg(test)]
mod tests;
