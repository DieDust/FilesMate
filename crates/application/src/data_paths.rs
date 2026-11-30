use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};
static DATA_DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
/// Called once by the standalone preview host before any store or worker starts.
pub fn configure_data_directory(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("Application data directory must be absolute".into());
    }
    DATA_DIRECTORY
        .set(path.to_path_buf())
        .map_err(|_| "Application data directory was already configured".into())
}
pub fn data_directory() -> PathBuf {
    DATA_DIRECTORY
        .get()
        .cloned()
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../cache"))
}

pub(super) fn configured_directory() -> Option<PathBuf> {
    DATA_DIRECTORY.get().cloned()
}
