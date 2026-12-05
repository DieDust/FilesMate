//! Only SQLite I/O spellings change; caller paths and directory identities do not.
use std::path::{Path, PathBuf};
use rusqlite::{Connection, OpenFlags};

pub(crate) const PRIVATE_PAGE_SIZE: u64 = 16 * 1024;

/// Larger pages reduce B-tree and pager work in new directory caches. Keep the
/// same byte limit if SQLite opens an existing cache with a different page size.
pub(crate) fn configure_private_pages(db: &Connection, byte_limit: u64) -> rusqlite::Result<()> {
    db.pragma_update(None, "page_size", PRIVATE_PAGE_SIZE)?;
    let page_size: u64 = db.pragma_query_value(None, "page_size", |row| row.get(0))?;
    db.pragma_update(None, "max_page_count", byte_limit / page_size)
}

pub(crate) fn physical_path(path: &Path) -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        // Resolve with Windows, not a handcrafted DOS/UNC prefix. The database
        // need not exist, but its parent must already exist under its owner.
        if path.to_str().is_some_and(|p| p.starts_with("file:")) {
            return Err("SQLite URI is not a physical file path".into());
        }
        let leaf = path.file_name().ok_or("SQLite file path has no filename")?;
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::canonicalize(parent).map(|parent| parent.join(leaf))
            .map_err(|e| format!("SQLite resolve parent (path_units={}): {e}", path_units(path)))
    }
    #[cfg(not(windows))]
    { Ok(path.to_path_buf()) }
}

pub(crate) fn open(path: &Path, flags: OpenFlags) -> Result<Connection, String> {
    #[cfg(windows)]
    {
        // Preserve SQLite's established anonymous-store spellings. Choosing the
        // same VFS here is necessary for long-path ATTACH to memory catalogs.
        let resolved = if path == Path::new(":memory:") || path.as_os_str().is_empty() {
            path.to_path_buf()
        } else { physical_path(path)? };
        Connection::open_with_flags_and_vfs(&resolved, flags, "win32-longpath")
            .map_err(|e| error("open", path, &e))
    }
    #[cfg(not(windows))]
    { Connection::open_with_flags(path, flags).map_err(|e| error("open", path, &e)) }
}

fn path_units(path: &Path) -> usize {
    #[cfg(windows)]
    { use std::os::windows::ffi::OsStrExt; path.as_os_str().encode_wide().count() }
    #[cfg(not(windows))]
    { path.as_os_str().len() }
}
pub(crate) fn error(operation: &str, path: &Path, error: &rusqlite::Error) -> String {
    let extended = match error { rusqlite::Error::SqliteFailure(code, _) => Some(code.extended_code), _ => None };
    format!("SQLite {operation} (path_units={}, extended={extended:?}): {error}", path_units(path))
}
#[cfg(test)]
#[test]
fn cache_page_limit_is_in_bytes_for_new_and_existing_layouts() {
    const LIMIT: u64 = 256 * 1024 * 1024;
    for existing in [false, true] {
        let db = Connection::open_in_memory().unwrap();
        if existing {
            db.execute_batch("PRAGMA page_size=4096; CREATE TABLE witness(id);").unwrap();
        }
        configure_private_pages(&db, LIMIT).unwrap();
        let page: u64 = db.pragma_query_value(None, "page_size", |row| row.get(0)).unwrap();
        let max_pages: u64 = db.pragma_query_value(None, "max_page_count", |row| row.get(0)).unwrap();
        assert_eq!(page, if existing { 4096 } else { PRIVATE_PAGE_SIZE });
        assert_eq!(page * max_pages, LIMIT);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn directory_longpath_relative_parent_and_memory_keep_contract() {
        // Pure resolution of an existing parent; never creates a CWD file.
        let expected = std::fs::canonicalize(".").unwrap().join("not-created.sqlite");
        assert_eq!(physical_path(Path::new("not-created.sqlite")).unwrap(), expected);
        assert_eq!(physical_path(&expected).unwrap(), expected);
        let db = open(Path::new(":memory:"), OpenFlags::default()).unwrap();
        assert_eq!(db.query_row("SELECT 7", [], |r|r.get::<_,i64>(0)).unwrap(), 7);
        assert!(physical_path(Path::new(r"C:\")).is_err());
        assert!(physical_path(Path::new("file:unopened.sqlite?mode=ro")).is_err());
    }
}
