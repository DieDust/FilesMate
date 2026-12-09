//! Retire the previous live cache once, after verifying its source binding.

use super::*;
use fm_platform_windows::{delete_leased, directory_lease, identity, path_of_handle, source_lease};
use fm_platform_windows::source_snapshot::{Facts, read};
use std::{fs::{File, OpenOptions}, os::windows::fs::OpenOptionsExt};

const COMPANIONS: [&str; 3] = [
    "filenames.sqlite-wal",
    "filenames.sqlite-shm",
    "filenames.sqlite-journal",
];

pub(super) fn retire_if_needed(scope: &Scope, directory: FileId) -> Result<()> {
    let storage = &scope.root.storage;
    let path = storage.join(DATABASE);
    let source = directory_lease(&scope.root.root)?;
    let storage_lease = directory_lease(storage)?;
    let source_id = identity(&source)?;
    if (!scope.is_network() && source_id != directory)
        || key(&path_of_handle(&storage_lease)?) != key(storage)
    {
        return Err("The obsolete index source or storage moved before retirement".into());
    }

    // Pin the main file during SQLite ownership checks. The final deletion
    // uses a write-excluding handle for that same file, rather than its name.
    let main = pin_file(&path)?.ok_or("The obsolete database disappeared")?;
    let original = facts(&main, &path)?;
    for name in COMPANIONS {
        let sidecar = storage.join(name);
        if let Some(file) = pin_file(&sidecar)? {
            facts(&file, &sidecar)?;
        }
    }
    let db = open_file(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    configure(&db)?;
    verify_owned(&db, scope, directory)?;
    // Close out the old journal before deleting files. If retirement is
    // interrupted, the main file still contains the ownership record.
    let journal: String = db.query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))?;
    if journal != "delete" {
        return Err("The obsolete index is still in use".into());
    }
    drop(db);
    let checked = facts(&main, &path)?;
    if checked.id != original.id || scope.inspect_root()? != directory
        || (scope.is_network() && identity(&directory_lease(&scope.root.root)?)? != source_id)
    {
        return Err("The obsolete index or its source changed before retirement".into());
    }
    drop(main);

    let main = source_lease(&path, true)?;
    if facts(&main, &path)? != checked {
        return Err("The obsolete database changed before its deletion".into());
    }
    let mut sidecars = Vec::new();
    for name in COMPANIONS {
        let sidecar = storage.join(name);
        match source_lease(&sidecar, true) {
            Ok(file) => {
                facts(&file, &sidecar)?;
                sidecars.push(file);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    for file in sidecars {
        delete_leased(&file)?;
    }
    delete_leased(&main)?;
    Ok(())
}

fn verify_owned(db: &Connection, scope: &Scope, directory: FileId) -> Result<()> {
    let app: i32 = db.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let version: i32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let has_marker: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'live_format' AND type = 'table')",
        [],
        |row| row.get(0),
    )?;
    if app != APPLICATION_ID || !obsolete_live_format(version) || !has_marker {
        return Err("The index is not an obsolete FilesMate live cache".into());
    }
    let saved: Option<String> = db
        .query_row("SELECT state FROM snapshot WHERE id = 1", [], |row| row.get(0))
        .optional()?;
    if let Some(saved) = saved {
        let saved: State = serde_json::from_str(&saved)?;
        if saved.root_id != 1
            || key(&saved.root) != scope.root_key
            || !matches!(saved.source, Source::Live { directory: stored, network, .. }
                if stored == directory && network == scope.is_network())
        {
            return Err("The obsolete index belongs to a different source".into());
        }
    } else {
        // An interrupted first build published just its schema. A partially
        // populated store with no source binding cannot establish ownership.
        let tables: &[&str] = match version {
            FORMAT_VERSION => &["snapshot", "nodes", "postings", "gram_counts"],
            PACKED_V7_LIVE_FORMAT_VERSION | PACKED_V8_LIVE_FORMAT_VERSION => &[
                "snapshot", "packed_meta", "node_blocks", "block_grams",
                "block_bloom", "live_nodes", "live_tombstones",
            ],
            _ => &["snapshot", "nodes", "gram_blocks", "gram_counts"],
        };
        for table in tables {
            let populated: bool = db.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {table})"), [], |row| row.get(0),
            )?;
            if populated {
                return Err("The obsolete index has entries but no source binding".into());
            }
        }
    }
    Ok(())
}

fn pin_file(path: &Path) -> io::Result<Option<File>> {
    match OpenOptions::new()
        .read(true)
        .share_mode(3)
        .custom_flags(0x00200000) // FILE_FLAG_OPEN_REPARSE_POINT
        .open(path)
    {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn facts(file: &File, path: &Path) -> Result<Facts> {
    let facts = read(file)?;
    if facts.links != 1
        || facts.attributes & (DIRECTORY | REPARSE_POINT) != 0
        || key(&path_of_handle(file)?) != key(path)
    {
        return Err("Obsolete index files must be single-link physical files".into());
    }
    Ok(facts)
}
