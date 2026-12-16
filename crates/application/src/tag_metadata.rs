//! Durable file tags, independent of the disposable search index and legacy DB.
//! Blocking API: open/use on an owned worker, never from render. No startup or UI
//! hook is installed by this module. Paths returned by find() are hints: the
//! existing captured-identity gate must still verify them before navigation.
use fm_contracts::{Cancel, FileId, LocatedFile};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

mod deletion_history;
#[cfg(all(windows, feature = "experimental-native-filename-index"))]
mod search_order;
#[cfg(all(windows, feature = "experimental-native-filename-index"))]
pub(crate) use search_order::search_tag_keys;
pub(crate) mod profile_backup;
pub use deletion_history::TagDeletion;

const APPLICATION_ID: i64 = 0x464d5447;
pub const TAG_LIMIT: usize = 256;
pub const TYPE_LIMIT: usize = 64;
pub const FILE_BATCH_LIMIT: usize = 512;
pub const FILE_TAG_LIMIT: usize = 64;
pub const PAGE_LIMIT: usize = 256;
const FILE_LIMIT: i64 = 100_000;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Tag {
    pub id: i64,
    pub name: String,
    pub color: u32,
    pub position: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TagType {
    pub id: i64,
    pub name: String,
    pub icon: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Tag(i64),
    Type { id: Option<i64>, color: Option<u32> },
}
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub revision: u64,
    pub tags: Vec<Tag>,
    pub types: Vec<TagType>,
    pub type_by_tag: BTreeMap<i64, i64>,
    pub deletions: Vec<TagDeletion>,
}
impl Snapshot {
    pub fn tag_type(&self, tag: i64) -> Option<i64> {
        self.type_by_tag.get(&tag).copied()
    }

    pub fn contains_scope(&self, scope: Scope) -> bool {
        match scope {
            Scope::Tag(id) => self.tags.iter().any(|tag| tag.id == id),
            Scope::Type { id, .. } => id.is_none_or(|id| self.types.iter().any(|item| item.id == id)),
        }
    }
}
#[derive(Clone, Debug)]
pub struct Page {
    pub revision: u64,
    pub files: Vec<LocatedFile>,
    pub next: Option<FileId>,
}
#[derive(Clone, Copy, Debug)]
pub enum Assignment {
    Add,
    Remove,
    Replace,
    MoveFrom(i64),
}
#[derive(Debug)]
pub struct Change<T> {
    pub revision: u64,
    pub value: T,
}
pub struct Store {
    db: Connection,
    path: PathBuf,
}
type Result<T> = std::result::Result<T, String>;
const STORAGE_ACCESS: &str = "Tag database access failed";

pub fn storage_access_failed(message: &str) -> bool {
    message.starts_with(STORAGE_ACCESS)
}

fn file_error(stage: &str, error: std::io::Error) -> String {
    format!("{STORAGE_ACCESS} ({stage}): {error}")
}

fn error(e: impl std::error::Error + 'static) -> String {
    if let Some(rusqlite::Error::SqliteFailure(code, _)) =
        (&e as &dyn std::error::Error).downcast_ref::<rusqlite::Error>()
        && matches!(code.code,
            rusqlite::ErrorCode::SystemIoFailure
            | rusqlite::ErrorCode::CannotOpen
            | rusqlite::ErrorCode::DiskFull
            | rusqlite::ErrorCode::ReadOnly
        )
    {
        return format!("{STORAGE_ACCESS} (SQLite {}): {e}", code.extended_code);
    }
    e.to_string()
}
fn cancelled(cancel: &Cancel) -> Result<()> {
    if cancel.is_cancelled() {
        Err("Tag operation cancelled".into())
    } else {
        Ok(())
    }
}
fn key(id: FileId) -> String {
    format!("{:016x}:{:016x}", id.volume, id.object)
}
fn tag(row: &rusqlite::Row<'_>) -> rusqlite::Result<Tag> {
    Ok(Tag {
        id: row.get(0)?,
        name: row.get(1)?,
        color: row.get(2)?,
        position: row.get(3)?,
    })
}
fn revision(db: &Connection) -> Result<u64> {
    db.query_row("SELECT revision FROM state WHERE singleton=1", [], |r| {
        r.get(0)
    })
    .map_err(error)
}
fn name(value: &str, color: u32) -> Result<(String, String)> {
    let clean = value.trim();
    if clean.is_empty()
        || clean.chars().count() > 64
        || clean.len() > 256
        || clean.chars().any(char::is_control)
        || color > 0xffffff
    {
        return Err("Invalid tag name or RGB color".into());
    }
    Ok((clean.to_owned(), clean.to_lowercase()))
}
fn require_type(tx: &Transaction<'_>, type_id: Option<i64>) -> Result<()> {
    if let Some(id) = type_id {
        let exists = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM tag_type WHERE id=?1)", [id], |r| r.get::<_, bool>(0)
        ).map_err(error)?;
        if !exists { return Err("Unknown tag type".into()); }
    }
    Ok(())
}
fn bind_type(tx: &Transaction<'_>, tag_id: i64, type_id: Option<i64>) -> Result<bool> {
    let changed = match type_id {
        Some(id) => tx.execute(
            "INSERT INTO tag_type_binding VALUES(?1,?2) ON CONFLICT(tag_id) DO UPDATE SET type_id=excluded.type_id WHERE tag_type_binding.type_id!=excluded.type_id",
            params![tag_id, id],
        ),
        None => tx.execute("DELETE FROM tag_type_binding WHERE tag_id=?1", [tag_id]),
    }.map_err(error)?;
    Ok(changed > 0)
}
fn validate_tag_ids(ids: &[i64]) -> Result<()> {
    if ids.is_empty() || ids.len() > TAG_LIMIT || ids.iter().any(|id| *id <= 0)
        || ids.iter().copied().collect::<HashSet<_>>().len() != ids.len()
    {
        return Err("Invalid tag selection".into());
    }
    Ok(())
}
fn verify_files(files: &[LocatedFile], cancel: &Cancel) -> Result<()> {
    if files.is_empty() || files.len() > FILE_BATCH_LIMIT {
        return Err("Tag file batch limit".into());
    }
    let mut seen = HashSet::new();
    for file in files {
        cancelled(cancel)?;
        if !file.path.is_absolute() || !seen.insert(file.id) {
            return Err("Invalid or duplicate captured file".into());
        }
        // Reuse the same demand-resolution adapter used by real file commands.
        fm_platform_windows::resolve(file, cancel).map_err(error)?;
    }
    cancelled(cancel)
}
fn initialize_catalog(directory: &Path, path: &Path) -> Result<()> {
    // Publish only after SQLite has committed and closed the new database.
    // A failed initialization must leave the live name available for retry.
    let staging = tempfile::Builder::new().prefix(".tags-init-").tempdir_in(directory)
        .map_err(|error| file_error("create staging directory", error))?;
    let candidate = staging.path().join("tags.sqlite3");
    let mut db = Connection::open(&candidate).map_err(error)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(error)?;
    tx.execute_batch("CREATE TABLE state(singleton INTEGER PRIMARY KEY CHECK(singleton=1),revision INTEGER NOT NULL CHECK(revision>=0));
                INSERT INTO state VALUES(1,0);
                CREATE TABLE tag(id INTEGER PRIMARY KEY AUTOINCREMENT,name TEXT NOT NULL,name_key TEXT NOT NULL UNIQUE,color INTEGER NOT NULL CHECK(color BETWEEN 0 AND 16777215),position INTEGER NOT NULL CHECK(position>=0));
                CREATE TABLE file(identity TEXT PRIMARY KEY,located TEXT NOT NULL);
                CREATE TABLE assignment(file_key TEXT NOT NULL REFERENCES file(identity) ON DELETE CASCADE,tag_id INTEGER NOT NULL REFERENCES tag(id) ON DELETE CASCADE,PRIMARY KEY(file_key,tag_id));
                CREATE INDEX assignment_tag ON assignment(tag_id,file_key);
                PRAGMA application_id=1179472967; PRAGMA user_version=1;").map_err(error)?;
    tx.commit().map_err(error)?;
    drop(db);
    match fm_platform_windows::publish_no_replace(&candidate, path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(file_error("publish catalog", error)),
    }
}

fn verify_catalog(db: &Connection) -> Result<()> {
    let app: i64 = db.pragma_query_value(None, "application_id", |r| r.get(0)).map_err(error)?;
    let schema: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0)).map_err(error)?;
    if app != APPLICATION_ID || schema != 1 {
        return Err("Unknown tag database; no migration or reset was attempted".into());
    }
    Ok(())
}

impl Store {
    /// Explicit data root only. Never opens, imports or mutates metadata.db.
    pub fn open(data_root: &Path) -> Result<Self> { Self::open_inner(data_root,true) }
    /// Read an existing catalog without creating or migrating the user's database.
    pub fn open_read_only(data_root: &Path) -> Result<Option<Self>> {
        if !data_root.is_absolute() {
            return Err("Tag data root must be absolute".into());
        }
        let path = data_root.join("metadata-v1").join("tags.sqlite3");
        if !path.try_exists().map_err(|e| file_error("inspect catalog", e))? {
            return Ok(None);
        }
        let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(error)?;
        db.busy_timeout(Duration::from_millis(250)).map_err(error)?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;").map_err(error)?;
        verify_catalog(&db)?;
        Ok(Some(Self { db, path }))
    }
    /// Existing converted catalog only; never creates a missing native tag store.
    pub fn open_existing(data_root: &Path) -> Result<Self> { Self::open_inner(data_root,false) }
    fn open_inner(data_root: &Path, create:bool) -> Result<Self> {
        if !data_root.is_absolute() {
            return Err("Tag data root must be absolute".into());
        }
        let directory = data_root.join("metadata-v1");
        let path = directory.join("tags.sqlite3");
        if create {
            fs::create_dir_all(&directory).map_err(|error| file_error("create catalog directory", error))?;
            if !path.try_exists().map_err(|error| file_error("inspect catalog", error))? {
                initialize_catalog(&directory, &path)?;
            }
        }
        Self::open_read_only(data_root)?.ok_or("Tag catalog not found")?;
        // Validate the owned catalog before applying any writable pragmas.
        // This happens on the same connection used for subsequent writes.
        let mut db =
            Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(error)?;
        db.busy_timeout(Duration::from_millis(250)).map_err(error)?;
        verify_catalog(&db)?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA max_page_count=65536; PRAGMA cache_size=-512;").map_err(error)?;
        // Also validate required tables/revision before exposing a store.
        revision(&db)?;
        db.prepare("SELECT t.id,t.name,t.color,t.position,f.located FROM assignment a JOIN tag t ON t.id=a.tag_id JOIN file f ON f.identity=a.file_key LIMIT 0").map_err(error)?;
        let has_types = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='tag_type_binding')",
            [], |r| r.get::<_, bool>(0),
        ).map_err(error)?;
        if !has_types {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(error)?;
            // Additive schema extension. The tag, assignment and identity tables
            // keep their existing rows, IDs and queries.
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS tag_type(
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    name TEXT NOT NULL, name_key TEXT NOT NULL UNIQUE, icon TEXT NOT NULL);
                 CREATE TABLE IF NOT EXISTS tag_type_binding(
                    tag_id INTEGER PRIMARY KEY REFERENCES tag(id) ON DELETE CASCADE,
                    type_id INTEGER NOT NULL REFERENCES tag_type(id) ON DELETE RESTRICT);
                 INSERT OR IGNORE INTO tag_type(name,name_key,icon) VALUES
                    ('工作','工作','briefcase'),('学习','学习','graduation-cap'),('个人','个人','home');"
            ).map_err(error)?;
            tx.commit().map_err(error)?;
        }
        deletion_history::ensure_schema(&db)?;
        Ok(Self { db, path })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn revision(&self) -> Result<u64> {
        revision(&self.db)
    }
    fn write<T>(
        &mut self,
        expected: u64,
        cancel: &Cancel,
        action: impl FnOnce(&Transaction<'_>) -> Result<(T, bool)>,
    ) -> Result<Change<T>> {
        cancelled(cancel)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(error)?;
        let before = revision(&tx)?;
        if before != expected {
            return Err(format!(
                "Stale tag revision: expected {expected}, current {before}"
            ));
        }
        let (value, changed) = action(&tx)?;
        cancelled(cancel)?;
        if changed {
            tx.execute("UPDATE state SET revision=revision+1 WHERE singleton=1", [])
                .map_err(error)?;
        }
        let revision = revision(&tx)?;
        tx.commit().map_err(error)?;
        Ok(Change { revision, value })
    }
    pub fn snapshot(&self) -> Result<Snapshot> {
        let tx = self.db.unchecked_transaction().map_err(error)?;
        let revision = revision(&tx)?;
        let tags = tx
            .prepare("SELECT id,name,color,position FROM tag ORDER BY position,id LIMIT 257")
            .map_err(error)?
            .query_map([], tag)
            .map_err(error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(error)?;
        if tags.len() > TAG_LIMIT {
            return Err("Stored tag count exceeds limit".into());
        }
        let types = tx.prepare("SELECT id,name,icon FROM tag_type ORDER BY id LIMIT 65")
            .map_err(error)?
            .query_map([], |r| Ok(TagType { id: r.get(0)?, name: r.get(1)?, icon: r.get(2)? }))
            .map_err(error)?.collect::<rusqlite::Result<Vec<_>>>().map_err(error)?;
        if types.len() > TYPE_LIMIT { return Err("Stored tag type count exceeds limit".into()); }
        let type_by_tag = tx.prepare("SELECT tag_id,type_id FROM tag_type_binding")
            .map_err(error)?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(error)?.collect::<rusqlite::Result<BTreeMap<_, _>>>().map_err(error)?;
        let deletions = deletion_history::read(&tx)?;
        tx.commit().map_err(error)?;
        Ok(Snapshot { revision, tags, types, type_by_tag, deletions })
    }
    pub fn create(
        &mut self,
        title: &str,
        color: u32,
        expected: u64,
        cancel: &Cancel,
    ) -> Result<Change<Tag>> {
        self.create_in_type(title, color, None, expected, cancel)
    }
    pub fn create_in_type(
        &mut self,
        title: &str,
        color: u32,
        type_id: Option<i64>,
        expected: u64,
        cancel: &Cancel,
    ) -> Result<Change<Tag>> {
        let (name, name_key) = name(title, color)?;
        self.write(expected, cancel, |tx| {
            require_type(tx, type_id)?;
            let count: i64 = tx
                .query_row("SELECT count(*) FROM tag", [], |r| r.get(0))
                .map_err(error)?;
            if count >= TAG_LIMIT as i64 {
                return Err("Tag count limit".into());
            }
            let position: u32 = tx
                .query_row("SELECT COALESCE(MAX(position)+1,0) FROM tag", [], |r| {
                    r.get(0)
                })
                .map_err(error)?;
            tx.execute(
                "INSERT INTO tag(name,name_key,color,position) VALUES(?1,?2,?3,?4)",
                params![name, name_key, color, position],
            )
            .map_err(error)?;
            let id = tx.last_insert_rowid();
            bind_type(tx, id, type_id)?;
            Ok((
                Tag {
                    id,
                    name,
                    color,
                    position,
                },
                true,
            ))
        })
    }
    pub fn update(
        &mut self,
        id: i64,
        title: &str,
        color: u32,
        expected: u64,
        cancel: &Cancel,
    ) -> Result<Change<()>> {
        self.update_inner(id, title, color, None, expected, cancel)
    }
    pub fn update_in_type(
        &mut self,
        id: i64,
        title: &str,
        color: u32,
        type_id: Option<i64>,
        expected: u64,
        cancel: &Cancel,
    ) -> Result<Change<()>> {
        self.update_inner(id, title, color, Some(type_id), expected, cancel)
    }
    fn update_inner(
        &mut self,
        id: i64,
        title: &str,
        color: u32,
        type_change: Option<Option<i64>>,
        expected: u64,
        cancel: &Cancel,
    ) -> Result<Change<()>> {
        let (name, name_key) = name(title, color)?;
        self.write(expected, cancel, |tx| {
            let old = tx
                .query_row(
                    "SELECT id,name,color,position FROM tag WHERE id=?1",
                    [id],
                    tag,
                )
                .optional()
                .map_err(error)?
                .ok_or("Unknown tag")?;
            let mut changed = old.name != name || old.color != color;
            if changed {
                tx.execute(
                    "UPDATE tag SET name=?1,name_key=?2,color=?3 WHERE id=?4",
                    params![name, name_key, color, id],
                )
                .map_err(error)?;
            }
            if let Some(type_id) = type_change {
                require_type(tx, type_id)?;
                changed |= bind_type(tx, id, type_id)?;
            }
            Ok(((), changed))
        })
    }
    pub fn save_type(&mut self, id: Option<i64>, title: &str, icon: &str,
        expected: u64, cancel: &Cancel) -> Result<Change<()>> {
        let (title, name_key) = name(title, 0)?;
        if title == "未分类" || icon.is_empty() || icon.len() > 64
            || !icon.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        {
            return Err("Invalid tag type or icon".into());
        }
        self.write(expected, cancel, |tx| {
            let changed = match id {
                Some(id) => {
                    require_type(tx, Some(id))?;
                    tx.execute(
                        "UPDATE tag_type SET name=?1,name_key=?2,icon=?3 WHERE id=?4 AND (name!=?1 OR icon!=?3)",
                        params![title, name_key, icon, id],
                    ).map_err(error)?
                }
                None => {
                    let count = tx.query_row("SELECT count(*) FROM tag_type", [], |r| r.get::<_, usize>(0)).map_err(error)?;
                    if count >= TYPE_LIMIT { return Err("Tag type count limit".into()); }
                    tx.execute(
                        "INSERT INTO tag_type(name,name_key,icon) VALUES(?1,?2,?3)",
                        params![title, name_key, icon],
                    ).map_err(error)?
                }
            };
            Ok(((), changed > 0))
        })
    }
    pub fn move_tags(&mut self, ids: &[i64], type_change: Option<Option<i64>>, color: Option<u32>,
        expected: u64, cancel: &Cancel) -> Result<Change<()>> {
        validate_tag_ids(ids)?;
        if color.is_some_and(|color| color > 0xffffff) { return Err("Invalid tag color".into()); }
        self.write(expected, cancel, |tx| {
            if let Some(id) = type_change { require_type(tx, id)?; }
            let mut changed = false;
            for id in ids {
                cancelled(cancel)?;
                let previous = tx.query_row("SELECT color FROM tag WHERE id=?1", [id], |r| r.get::<_, u32>(0))
                    .optional().map_err(error)?.ok_or("Unknown tag")?;
                if let Some(color) = color.filter(|color| *color != previous) {
                    tx.execute("UPDATE tag SET color=?1 WHERE id=?2", params![color, id]).map_err(error)?;
                    changed = true;
                }
                if let Some(type_id) = type_change { changed |= bind_type(tx, *id, type_id)?; }
            }
            Ok(((), changed))
        })
    }
    pub fn delete(&mut self, id: i64, expected: u64, cancel: &Cancel) -> Result<Change<()>> {
        self.delete_tags(&[id], expected, cancel)
    }
    pub fn delete_tags(&mut self, ids: &[i64], expected: u64, cancel: &Cancel) -> Result<Change<()>> {
        validate_tag_ids(ids)?;
        self.write(expected, cancel, |tx| {
            deletion_history::archive(tx, ids, cancel).map(|changed| ((), changed))
        })
    }
    pub fn restore_deleted_tags(&mut self, id: i64, expected: u64, cancel: &Cancel) -> Result<Change<()>> {
        self.write(expected, cancel, |tx| deletion_history::restore(tx, id).map(|()| ((), true)))
    }
    pub fn reorder(&mut self, ids: &[i64], expected: u64, cancel: &Cancel) -> Result<Change<()>> {
        if ids.len() > TAG_LIMIT || ids.iter().collect::<HashSet<_>>().len() != ids.len() {
            return Err("Invalid tag order".into());
        }
        self.write(expected, cancel, |tx| {
            let count: usize = tx
                .query_row("SELECT count(*) FROM tag", [], |r| r.get(0))
                .map_err(error)?;
            if count != ids.len() {
                return Err("Tag order must be a complete permutation".into());
            }
            let mut changed = false;
            for (position, id) in ids.iter().enumerate() {
                let old: usize = tx
                    .query_row("SELECT position FROM tag WHERE id=?1", [id], |r| r.get(0))
                    .map_err(error)?;
                if old != position {
                    tx.execute(
                        "UPDATE tag SET position=?1 WHERE id=?2",
                        params![position, id],
                    )
                    .map_err(error)?;
                    changed = true;
                }
            }
            Ok(((), changed))
        })
    }
    pub fn assign(
        &mut self,
        files: &[LocatedFile],
        ids: &[i64],
        mode: Assignment,
        expected: u64,
        cancel: &Cancel,
    ) -> Result<Change<()>> {
        if ids.len() > FILE_TAG_LIMIT || ids.iter().collect::<HashSet<_>>().len() != ids.len() {
            return Err("Invalid assignment tag set".into());
        }
        if let Assignment::MoveFrom(source) = mode {
            if ids.len() != 1 || source <= 0 || ids[0] == source {
                return Err("Invalid tag move".into());
            }
        }
        verify_files(files, cancel)?;
        self.write(expected,cancel,|tx| {
            for id in ids { let found:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM tag WHERE id=?1)",[id],|r|r.get(0)).map_err(error)?;if !found {return Err("Unknown assignment tag".into());} }
            let mut changed=false;
            for file in files {
                cancelled(cancel)?;
                let identity=key(file.id);let located=serde_json::to_string(file).map_err(error)?;
                if !matches!(mode,Assignment::Remove) && !ids.is_empty() {
                    changed|=tx.execute("INSERT INTO file(identity,located) VALUES(?1,?2) ON CONFLICT(identity) DO UPDATE SET located=excluded.located WHERE file.located!=excluded.located",params![identity,located]).map_err(error)?>0;
                }
                if let Assignment::MoveFrom(source) = mode {
                    if tx.execute("DELETE FROM assignment WHERE file_key=?1 AND tag_id=?2",
                        params![identity, source]).map_err(error)? != 1 {
                        return Err("文件的原标签已变化，请刷新后重试".into());
                    }
                    changed = true;
                }
                if matches!(mode,Assignment::Replace) {
                    let old=tx.prepare("SELECT tag_id FROM assignment WHERE file_key=?1").map_err(error)?.query_map([&identity],|r|r.get::<_,i64>(0)).map_err(error)?.collect::<rusqlite::Result<Vec<_>>>().map_err(error)?;
                    for id in old {if !ids.contains(&id) {changed|=tx.execute("DELETE FROM assignment WHERE file_key=?1 AND tag_id=?2",params![identity,id]).map_err(error)?>0;}}
                }
                for id in ids {
                    let sql=if matches!(mode,Assignment::Remove) {"DELETE FROM assignment WHERE file_key=?1 AND tag_id=?2"} else {"INSERT OR IGNORE INTO assignment(file_key,tag_id) VALUES(?1,?2)"};
                    changed|=tx.execute(sql,params![identity,id]).map_err(error)?>0;
                }
                let count:usize=tx.query_row("SELECT count(*) FROM assignment WHERE file_key=?1",[&identity],|r|r.get(0)).map_err(error)?;
                if count>FILE_TAG_LIMIT { return Err("Tags per file limit".into()); }
            }
            tx.execute("DELETE FROM file WHERE NOT EXISTS(SELECT 1 FROM assignment WHERE file_key=file.identity)",[]).map_err(error)?;
            let count:i64=tx.query_row("SELECT count(*) FROM file",[],|r|r.get(0)).map_err(error)?;
            if count>FILE_LIMIT {return Err("Tagged file count limit".into());}
            Ok(((),changed))
        })
    }
    /// Refresh known identities after an observed rename/move. No assignment is
    /// inferred from a path, and unknown identities are never inserted here.
    pub fn observe(
        &mut self,
        files: &[LocatedFile],
        expected: u64,
        cancel: &Cancel,
    ) -> Result<Change<()>> {
        verify_files(files, cancel)?;
        self.write(expected, cancel, |tx| {
            let mut changed = false;
            for file in files {
                cancelled(cancel)?;
                let located = serde_json::to_string(file).map_err(error)?;
                changed |= tx
                    .execute(
                        "UPDATE file SET located=?1 WHERE identity=?2 AND located!=?1",
                        params![located, key(file.id)],
                    )
                    .map_err(error)?
                    > 0;
            }
            Ok(((), changed))
        })
    }
    pub fn tags_for(&self, id: FileId) -> Result<Vec<Tag>> {
        self.db.prepare("SELECT t.id,t.name,t.color,t.position FROM tag t JOIN assignment a ON a.tag_id=t.id WHERE a.file_key=?1 ORDER BY t.position,t.id LIMIT 65").map_err(error)?
            .query_map([key(id)],tag).map_err(error)?.collect::<rusqlite::Result<Vec<_>>>().map_err(error)
    }
    /// Keyset cursor plus revision lets a caller discard pages if the catalog
    /// changed. Returned locations are observations, not permission to open.
    pub fn find(&self, id: i64, after: Option<FileId>, limit: usize) -> Result<Page> {
        self.find_scope(Scope::Tag(id), after, limit)
    }
    pub fn find_scope(&self, scope: Scope, after: Option<FileId>, limit: usize) -> Result<Page> {
        if limit == 0 || limit > PAGE_LIMIT {
            return Err("Tag page limit".into());
        }
        let tx = self.db.unchecked_transaction().map_err(error)?;
        let revision = revision(&tx)?;
        let after = after.map(key).unwrap_or_default();
        let location = |row: &rusqlite::Row<'_>| row.get::<_, String>(0);
        let rows = match scope {
            Scope::Tag(id) => {
                let found = tx.query_row("SELECT EXISTS(SELECT 1 FROM tag WHERE id=?1)", [id], |r| r.get::<_, bool>(0))
                    .map_err(error)?;
                if !found { return Err("Unknown tag".into()); }
                tx.prepare("SELECT f.located FROM assignment a JOIN file f ON f.identity=a.file_key WHERE a.tag_id=?1 AND a.file_key>?2 ORDER BY a.file_key LIMIT ?3")
                    .map_err(error)?.query_map(params![id, after, limit+1], location)
                    .map_err(error)?.collect::<rusqlite::Result<Vec<_>>>()
            }
            Scope::Type { id, color } => {
                require_type(&tx, id)?;
                tx.prepare("SELECT f.located FROM (
                    SELECT DISTINCT a.file_key FROM assignment a
                    WHERE a.tag_id IN (
                        SELECT t.id FROM tag t LEFT JOIN tag_type_binding b ON t.id=b.tag_id
                        WHERE b.type_id IS ?1 AND (?2 IS NULL OR t.color=?2)
                    ) AND a.file_key>?3 ORDER BY a.file_key LIMIT ?4
                 ) matches JOIN file f ON f.identity=matches.file_key ORDER BY matches.file_key")
                    .map_err(error)?.query_map(params![id, color, after, limit+1], location)
                    .map_err(error)?.collect::<rusqlite::Result<Vec<_>>>()
            }
        }.map_err(error)?;
        let mut files = rows
            .into_iter()
            .map(|s| serde_json::from_str::<LocatedFile>(&s).map_err(error))
            .collect::<Result<Vec<_>>>()?;
        let more = files.len() > limit;
        files.truncate(limit);
        let next = if more {
            files.last().map(|f| f.id)
        } else {
            None
        };
        tx.commit().map_err(error)?;
        Ok(Page {
            revision,
            files,
            next,
        })
    }
}

#[cfg(all(test, windows))]
#[path = "tag_metadata_tests.rs"]
mod tests;
