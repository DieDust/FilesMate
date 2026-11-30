//! One stable clean-rebuild generation, not a schema version or migration.
//! The legacy cache locator is never opened. Explicit fixture APIs bypass this.
use crate::read_scope::{ReadLease, ReadScope};
use std::{fs, io::{Read, Write}, path::{Path, PathBuf}};

pub const DIRECTORY: &str = "search-v4-fresh-r08";
pub const CUSTOM_SUFFIX: &str = ".filesmate-fresh-r08";
const MARKER: &str = ".filesmate-index-generation";
const GENERATION: &str = "FilesMate clean index generation r08";
#[cfg(windows)]
#[path = "fresh_generation_native.rs"]
mod native;

/// Pure path selection. A custom locator P chooses a sibling, never P or P/child.
/// The custom parent must already exist. There is no fallback on admission failure.
pub fn select(cache: &Path, configured: Option<&Path>, custom: Option<&Path>) -> Result<PathBuf, String> {
    let root = match configured {
        Some(root) => root.to_path_buf(),
        None => {
            if !cache.is_absolute() { return Err("Directory cache must be absolute".into()); }
            // The built-in development cache contains manifest/../../cache.
            // Resolve that internal spelling lexically, without reading a cache.
            let root = cache.parent().and_then(Path::parent)
                .ok_or("Directory cache has no application data ancestor")?;
            std::path::absolute(root).map_err(|e| e.to_string())?
        }
    };
    shape(&root)?;
    let selected = if let Some(old) = custom {
        shape(old)?;
        let parent = old.parent().ok_or("Custom index locator needs a parent")?;
        // A root-level sibling cannot reuse the existing non-volume capability.
        shape(parent)?;
        let mut name = old.file_name().ok_or("Custom index locator needs a directory name")?.to_os_string();
        name.push(CUSTOM_SUFFIX);
        parent.join(name)
    } else {
        root.join(DIRECTORY)
    };
    shape(&selected)?;
    let legacy = root.join("search-v4");
    if within(&selected, &legacy) || custom.is_some_and(|old| within(&selected, old)) {
        return Err("Fresh index must be separate from the legacy index directory".into());
    }
    Ok(selected)
}
fn shape(path: &Path) -> Result<(), String> {
    crate::read_scope::path_shape(path).map_err(|e| format!("Fresh index path: {e}"))?;
    for part in path.components() {
        if let std::path::Component::Normal(name) = part {
            let name = name.to_str().ok_or("Fresh index path must be Unicode")?;
            if name.chars().any(|c| c < ' ' || "*?\"<>|".contains(c)) {
                return Err("Fresh index path has an invalid name component".into());
            }
        }
    }
    Ok(())
}
fn within(path: &Path, ancestor: &Path) -> bool {
    let key = |p: &Path| p.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_lowercase();
    let p = key(path); let a = key(ancestor);
    p == a || p.starts_with(&(a + "/"))
}

/// Held by the supervisor, not a temporary UI/client clone. No new read authority
/// is passed to the worker: its original ReadScope is forwarded unchanged.
pub(crate) struct Guard {
    _scope: ReadScope,
    // The exact successful FILE_CREATE handle closes the mkdir-to-admit race.
    _created: Option<fs::File>,
    _directory: ReadLease,
    _marker: ReadLease,
}
fn marker_bytes(id: fm_contracts::FileId) -> Vec<u8> {
    format!("{GENERATION}\nvolume={}\nobject={}\n", id.volume, id.object).into_bytes()
}
pub(crate) fn prepare(path: &Path, scope: &ReadScope) -> Result<Option<Guard>, String> {
    // Private sample mode remains in-memory, without cache reads or writes.
    if !scope.volume_allowed() {
        if scope.inspect_only() { return Err("Fresh generation cannot replace an Inspect Store binding".into()); }
        return Ok(None);
    }
    shape(path)?;
    let parent = path.parent().ok_or("Fresh index directory needs a parent")?;
    // Existing no-follow, handle-relative admission rejects links, aliases and
    // non-local paths. Parent absence/unwritability is an error, never a reroute.
    let parent_scope = ReadScope::private(vec![parent.to_path_buf()])?;
    let parent_lease = parent_scope.authorize(parent)?;
    let parent_id = parent_lease.inspect(parent).map_err(|e| e.to_string())?.file.id;
    #[cfg(windows)]
    let created_handle = match native::create_directory(parent, parent_id,
        path.file_name().ok_or("Fresh index needs a directory name")?) {
        Ok(file) => Some(file),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => None,
        Err(error) => return Err(format!("Cannot create fresh index directory: {error}")),
    };
    #[cfg(not(windows))]
    let created_handle: Option<fs::File> = { let _ = parent_id; return Err("Fresh index storage requires Windows".into()); };
    let created = created_handle.is_some();
    let directory = parent_scope.authorize(path)?;
    let entry = directory.inspect(path).map_err(|e| e.to_string())?;
    if !entry.is_dir || entry.is_link { return Err("Fresh index target is not an ordinary directory".into()); }
    if let Some(handle) = &created_handle {
        if fm_platform_windows::identity(handle).map_err(|e| e.to_string())? != entry.file.id {
            return Err("Fresh index creation identity changed; directory not claimed".into());
        }
    }
    let expected = marker_bytes(entry.file.id);
    let marker_path = path.join(MARKER);
    let created_marker = if created {
        // Never adopt even an empty pre-existing directory. A crash before marker
        // publication leaves a refused directory, rather than guessed ownership.
        if fs::read_dir(path).map_err(|e| e.to_string())?.next().is_some() {
            return Err("New fresh index directory was occupied before ownership publication".into());
        }
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(windows)] {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0).custom_flags(0x00200000);
        }
        let mut marker = options.open(&marker_path).map_err(|e| format!("Cannot publish fresh index owner: {e}"))?;
        let id = fm_platform_windows::identity(&marker).map_err(|e| e.to_string())?;
        marker.write_all(&expected).and_then(|_| marker.sync_all()).map_err(|e| e.to_string())?;
        Some(id)
    } else { None };
    // A marker from another directory is invalid even if copied verbatim.
    let marker_lease = parent_scope.authorize(&marker_path)
        .map_err(|e| format!("Refusing unowned fresh index {}; left unchanged. If an interrupted first start left this new directory empty, manually remove only that empty directory and retry; otherwise choose a different FM_INDEX_CACHE_DIR locator. Details: {e}", path.display()))?;
    let marker_entry = marker_lease.inspect(&marker_path).map_err(|e| e.to_string())?;
    if marker_entry.is_dir || marker_entry.is_link || marker_entry.size != expected.len() as u64
        || created_marker.is_some_and(|id| id != marker_entry.file.id) {
        return Err("Fresh index ownership identity/size mismatch; directory left unchanged".into());
    }
    // Marker lease denies write/delete and rejects hard links before this read.
    let mut actual = Vec::new();
    fs::File::open(&marker_path).map_err(|e| e.to_string())?
        .take(expected.len() as u64 + 1).read_to_end(&mut actual).map_err(|e| e.to_string())?;
    if actual != expected { return Err("Fresh index ownership generation/directory mismatch; directory left unchanged".into()); }
    if created {
        for child in fs::read_dir(path).map_err(|e| e.to_string())? {
            if child.map_err(|e| e.to_string())?.file_name() != MARKER {
                return Err("New fresh index acquired foreign contents during publication; left unchanged".into());
            }
        }
    }
    Ok(Some(Guard { _scope: parent_scope, _created: created_handle, _directory: directory, _marker: marker_lease }))
}

#[cfg(all(test, windows))]
#[path = "fresh_generation_tests.rs"]
mod tests;
