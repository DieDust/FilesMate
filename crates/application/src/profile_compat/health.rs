//! Read-only compatibility admission. SQLite sees only a bounded owned scratch copy.
use super::{Reference, Repository, Result, State, error, lease};
use fm_settings::Preferences;
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const BYTE_LIMIT: u64 = 64 * 1024 * 1024;
const APPLICATION_ID: i64 = 0x464d5447;
static SCRATCH_ID: AtomicU64 = AtomicU64::new(1);

struct Source {
    name: &'static str,
    file: File,
    bytes: u64,
    digest: String,
}
fn source(directory: &Path, name: &'static str, required: bool) -> Result<Option<Source>> {
    let path = directory.join(name);
    let file = match OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(0x00200000)
        .open(&path)
    {
        Ok(file) => file,
        Err(value) if !required && value.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(value) => {
            return Err(format!(
                "Existing native tag {name} is unavailable: {value}"
            ));
        }
    };
    lease::ordinary_file(&file)?;
    let bytes = file.metadata().map_err(error)?.len();
    if bytes > BYTE_LIMIT {
        return Err("Native tag admission exceeds the 64 MiB copy budget".into());
    }
    Ok(Some(Source {
        name,
        file,
        bytes,
        digest: String::new(),
    }))
}
fn transfer(file: &mut File, mut destination: Option<&mut File>) -> Result<(u64, String)> {
    file.seek(SeekFrom::Start(0)).map_err(error)?;
    let mut hasher = Sha256::new();
    let mut bytes = 0u64;
    let mut buffer = [0u8; 32 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(error)?;
        if count == 0 {
            break;
        }
        bytes = bytes
            .checked_add(count as u64)
            .ok_or("Native tag size overflow")?;
        if bytes > BYTE_LIMIT {
            return Err("Native tag grew beyond admission budget".into());
        }
        hasher.update(&buffer[..count]);
        if let Some(output) = destination.as_mut() {
            output.write_all(&buffer[..count]).map_err(error)?;
        }
    }
    Ok((bytes, format!("{:x}", hasher.finalize())))
}
struct Scratch {
    directory: PathBuf,
}
impl Scratch {
    fn new() -> Result<Self> {
        let parent = std::env::temp_dir();
        let _leases = lease::directories(&parent)?;
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(error)?
            .as_nanos();
        for _ in 0..32 {
            let id = SCRATCH_ID.fetch_add(1, Ordering::Relaxed);
            let directory = parent.join(format!(
                "fm-compat-health-{}-{nonce}-{id}",
                std::process::id()
            ));
            match fs::create_dir(&directory) {
                Ok(()) => return Ok(Self { directory }),
                Err(value) if value.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(value) => return Err(error(value)),
            }
        }
        Err("Native tag health scratch-name budget exhausted".into())
    }
    fn remove(&self) -> Result<()> {
        // Every path is an exact name inside this uniquely created directory.
        // Never recursively remove a profile or discover additional files to delete.
        for name in [
            "tags.sqlite3",
            "tags.sqlite3-wal",
            "tags.sqlite3-shm",
            "tags.sqlite3-journal",
        ] {
            match fs::remove_file(self.directory.join(name)) {
                Ok(()) => {}
                Err(value) if value.kind() == std::io::ErrorKind::NotFound => {}
                Err(value) => return Err(error(value)),
            }
        }
        fs::remove_dir(&self.directory).map_err(error)
    }
}
fn inspect(database: &Path) -> Result<()> {
    // READ_ONLY cannot create an empty main database. WAL/SHM activity is confined
    // to the scratch directory; immutable=1 must not hide committed WAL frames.
    let connection =
        Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(error)?;
    connection
        .busy_timeout(Duration::from_millis(250))
        .map_err(error)?;
    connection
        .execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")
        .map_err(error)?;
    let transaction = connection.unchecked_transaction().map_err(error)?;
    let application: i64 = transaction
        .pragma_query_value(None, "application_id", |row| row.get(0))
        .map_err(error)?;
    let schema: i64 = transaction
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(error)?;
    if application != APPLICATION_ID || schema != 1 {
        return Err("Unknown native tag database; no initialization or migration attempted".into());
    }
    for table in ["state", "tag", "file", "assignment"] {
        let kind: String = transaction
            .query_row(
                "SELECT type FROM sqlite_schema WHERE name=?1",
                [table],
                |row| row.get(0),
            )
            .map_err(error)?;
        if kind != "table" {
            return Err("Native tag schema contains a non-table data source".into());
        }
    }
    let (singletons, revision): (u64, u64) = transaction
        .query_row(
            "SELECT count(*),revision FROM state WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(error)?;
    if singletons != 1 {
        return Err("Native tag state singleton is missing or duplicated".into());
    }
    let _ = revision;
    transaction.prepare("SELECT t.id,t.name,t.name_key,t.color,t.position,f.identity,f.located FROM assignment a JOIN tag t ON t.id=a.tag_id JOIN file f ON f.identity=a.file_key LIMIT 0").map_err(error)?;
    let check: String = transaction
        .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))
        .map_err(error)?;
    if check != "ok" {
        return Err("Native tag integrity check failed; original retained".into());
    }
    {
        let mut statement = transaction
            .prepare("PRAGMA foreign_key_check")
            .map_err(error)?;
        if statement
            .query([])
            .map_err(error)?
            .next()
            .map_err(error)?
            .is_some()
        {
            return Err("Native tag foreign-key check failed; original retained".into());
        }
    }
    let mut statement = transaction
        .prepare("SELECT id,name,name_key,color,position FROM tag ORDER BY position,id LIMIT 257")
        .map_err(error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, u32>(3)?,
                row.get::<_, u32>(4)?,
            ))
        })
        .map_err(error)?;
    let mut count = 0usize;
    for row in rows {
        let (id, name, name_key, color, _position) = row.map_err(error)?;
        count += 1;
        if count > crate::tag_metadata::TAG_LIMIT
            || id <= 0
            || name.trim().is_empty()
            || name != name.trim()
            || name.chars().count() > 64
            || name.len() > 256
            || name.chars().any(char::is_control)
            || name_key != name.to_lowercase()
            || color > 0xffffff
        {
            return Err("Native tag catalog contains invalid definitions".into());
        }
    }
    drop(statement);
    let files: u64 = transaction
        .query_row("SELECT count(*) FROM file", [], |row| row.get(0))
        .map_err(error)?;
    if files > 100_000 {
        return Err("Native tag file count exceeds the existing budget".into());
    }
    transaction.commit().map_err(error)
}
pub(super) fn inspect_existing_tags(profile_root: &Path) -> Result<()> {
    let directory = profile_root.join("metadata-v1");
    let _leases = lease::directories(&directory)?;
    let mut sources = Vec::new();
    for (name, required) in [
        ("tags.sqlite3", true),
        ("tags.sqlite3-wal", false),
        ("tags.sqlite3-shm", false),
        ("tags.sqlite3-journal", false),
    ] {
        if let Some(source) = source(&directory, name, required)? {
            sources.push(source);
        }
    }
    if sources
        .iter()
        .find(|source| source.name == "tags.sqlite3-journal")
        .is_some_and(|source| source.bytes != 0)
    {
        return Err(
            "Native tag rollback journal needs separate recovery-aware review; original retained"
                .into(),
        );
    }
    if sources.iter().map(|source| source.bytes).sum::<u64>() > BYTE_LIMIT {
        return Err("Native tag tuple exceeds the 64 MiB admission budget".into());
    }
    let scratch = Scratch::new()?;
    let result = (|| {
        for source in &mut sources {
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(scratch.directory.join(source.name))
                .map_err(error)?;
            let (bytes, digest) = transfer(&mut source.file, Some(&mut output))?;
            output.sync_all().map_err(error)?;
            if bytes != source.bytes {
                return Err("Native tag tuple changed while copied".into());
            }
            source.digest = digest;
            drop(output);
            let mut copied = File::open(scratch.directory.join(source.name)).map_err(error)?;
            if transfer(&mut copied, None)? != (source.bytes, source.digest.clone()) {
                return Err("Native tag scratch bytes failed verification".into());
            }
        }
        let validation = inspect(&scratch.directory.join("tags.sqlite3"));
        for source in &mut sources {
            if source.file.metadata().map_err(error)?.len() != source.bytes
                || transfer(&mut source.file, None)? != (source.bytes, source.digest.clone())
            {
                return Err("Native tag source changed during health inspection".into());
            }
        }
        validation
    })();
    let cleanup = scratch.remove();
    match (result, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(value), _) => Err(value),
        (Ok(()), Err(value)) => Err(format!("Native tag health scratch cleanup failed: {value}")),
    }
}

/// Validate an explicitly routed profile before any tag worker may initialize it.
/// No compatibility reference performs no filesystem I/O. This does not authorize
/// live upgrade, automatically confirm identities, or change any source bytes.
pub fn admit(profile_root: &Path, preferences: &Preferences) -> Result<Option<State>> {
    if Reference::from_preferences(preferences)?.is_none() {
        return Ok(None);
    }
    let state = Repository::new(profile_root.to_owned())?
        .load(preferences)?
        .ok_or("Compatibility reference disappeared during admission")?;
    if state.origin.metadata_sha256.is_some()
        || !state.legacy_tag_catalog.is_empty()
        || !state.pending_tags.is_empty()
    {
        inspect_existing_tags(profile_root)?;
    }
    Ok(Some(state))
}
