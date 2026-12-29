//! The last verified Windows icon for a type and size. No individual file icons are stored.
use fm_platform_windows::system_icons::{IconKey, Pixels};
use rusqlite::{Connection, params};
use std::{
    fs::{self, File},
    io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, SystemTime},
};

const NAME: &str = "types.sqlite3";
const MAX_PAGES: u64 = 2048;
const MAX_BYTES: u64 = MAX_PAGES * 4096;
const PRIME_ENTRIES: usize = 64;
const PRIME_BYTES: usize = 1024 * 1024;
const KEEP: i64 = 14 * 24 * 60 * 60;
/// Windows file-type associations rarely change mid-session; a 24-hour TTL avoids
/// respawning `--fm-system-icon-v1` every 3 minutes for identical extensions.
pub(super) const FRESH: Duration = Duration::from_secs(24 * 60 * 60);

struct CachedConn {
    profile: PathBuf,
    db: Connection,
    _lease: File,
    writes_since_prune: u32,
}

static CONN: OnceLock<Mutex<Option<CachedConn>>> = OnceLock::new();

fn now() -> i64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |time| time.as_secs() as i64)
}

fn open_conn(profile: &Path, create: bool) -> io::Result<CachedConn> {
    if !fm_platform_windows::source_snapshot::local_fixed_path(profile) {
        return Err(io::Error::other("Icon cache requires local storage"));
    }
    let directory = profile.join("windows-icon-cache-v1");
    if create && !directory.try_exists()? {
        match fm_platform_windows::private_directory::create(&directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    let lease = fm_platform_windows::directory_lease(&directory)?;
    fm_platform_windows::private_directory::verify(&directory)?;
    let path = directory.join(NAME);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() && meta.file_attributes() & 0x400 == 0 && meta.len() <= MAX_BYTES => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound && create => {}
        Err(error) => return Err(error),
        _ => return Err(io::Error::other("Invalid Windows icon cache file")),
    }
    let access = if create {
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
    } else {
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    let db = Connection::open_with_flags(&path, access).or_else(|_| {
        if create {
            Err(rusqlite::Error::InvalidQuery)
        } else {
            Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        }
    }).map_err(io::Error::other)?;
    db.busy_timeout(Duration::from_millis(20)).map_err(io::Error::other)?;
    db.pragma_update(None, "trusted_schema", false).map_err(io::Error::other)?;
    let _ = db.execute_batch("PRAGMA cache_size=-512; PRAGMA temp_store=MEMORY;");
    if create {
        db.execute_batch("PRAGMA page_size=4096; PRAGMA max_page_count=2048;
            PRAGMA journal_mode=MEMORY; PRAGMA synchronous=OFF;
            CREATE TABLE IF NOT EXISTS icons (
                folder INT NOT NULL, extension TEXT NOT NULL, edge INT NOT NULL,
                saved INT NOT NULL, bgra BLOB NOT NULL,
                PRIMARY KEY (folder, extension, edge)
            ) WITHOUT ROWID;").map_err(io::Error::other)?;
    }
    Ok(CachedConn {
        profile: profile.to_path_buf(),
        db,
        _lease: lease,
        writes_since_prune: 0,
    })
}

fn with_conn<T>(
    profile: &Path,
    create: bool,
    mut run: impl FnMut(&mut CachedConn) -> rusqlite::Result<T>,
) -> io::Result<T> {
    let lock = CONN.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().map_err(|_| io::Error::other("icon cache lock poisoned"))?;
    let need_open = match guard.as_ref() {
        Some(existing) => existing.profile != profile,
        None => true,
    };
    if need_open {
        *guard = Some(open_conn(profile, create)?);
    }
    let result = {
        let conn = guard.as_mut().unwrap();
        run(conn)
    };
    match result {
        Ok(val) => Ok(val),
        Err(first_err) => {
            // Reopen once on transient table-missing/readonly transitions.
            *guard = None;
            if create {
                let mut reopened = open_conn(profile, true)?;
                let retried = run(&mut reopened).map_err(io::Error::other)?;
                *guard = Some(reopened);
                Ok(retried)
            } else {
                Err(io::Error::other(first_err))
            }
        }
    }
}

pub(super) fn close_connection() {
    if let Some(lock) = CONN.get()
        && let Ok(mut guard) = lock.lock()
    {
        *guard = None;
    }
}

// A previous version persisted generic white documents as CAD associations.
// Re-check those few associations once per session, keeping the in-memory broker.
fn persistent(key: &IconKey) -> bool {
    !key.is_resource() && fm_platform_windows::thumbnail_preview::cad_kind(&key.extension).is_none()
}

pub(super) fn load(profile: &Path, key: &IconKey) -> Option<(Pixels, Duration)> {
    if !persistent(key) { return None; }
    let time = now();
    let length = i64::from(key.pixels).pow(2) * 4;
    let (saved, bgra) = with_conn(profile, false, |conn| conn.db.query_row(
        "SELECT saved, bgra FROM icons WHERE folder=?1 AND extension=?2 AND edge=?3
         AND saved BETWEEN ?4 AND ?5 AND length(bgra)=?6",
        params![key.directory, key.extension, key.pixels, time - KEEP, time, length],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?)),
    )).ok()?;
    let fresh_for = FRESH.saturating_sub(Duration::from_secs((time - saved) as u64));
    let pixels = Pixels { edge: key.pixels, bgra };
    (!pixels.has_jumbo_padding()).then_some((pixels, fresh_for))
}

/// Read a bounded set of last verified icons before the directory asks for them.
pub(super) fn recent(profile: &Path) -> Vec<(IconKey, Pixels, Duration)> {
    let time = now();
    with_conn(profile, false, |conn| {
        let mut query = conn.db.prepare(
            "SELECT folder, extension, edge, saved, bgra FROM icons
             WHERE saved BETWEEN ?1 AND ?2 AND edge BETWEEN 16 AND ?3
             AND length(extension) <= 32 AND length(bgra) = edge * edge * 4
             ORDER BY saved DESC, edge, folder, extension LIMIT ?4",
        )?;
        let mut rows = query.query(params![
            time - KEEP, time, fm_platform_windows::system_icons::MAX_EDGE, PRIME_ENTRIES
        ])?;
        let mut result = Vec::new();
        let mut bytes = 0;
        while let Some(row) = rows.next()? {
            let directory: bool = row.get(0)?;
            let extension: String = row.get(1)?;
            let edge: u16 = row.get(2)?;
            let saved: i64 = row.get(3)?;
            let name = format!("file.{extension}");
            let key = IconKey::for_name(&name, directory, f32::from(edge), 1.);
            if key.extension != extension || key.pixels != edge || !persistent(&key) {
                continue;
            }
            let cost = usize::from(edge).pow(2) * 4;
            if bytes + cost > PRIME_BYTES {
                continue;
            }
            bytes += cost;
            let bgra = row.get(4)?;
            let fresh_for = FRESH.saturating_sub(Duration::from_secs((time - saved) as u64));
            let pixels = Pixels { edge, bgra };
            if !pixels.has_jumbo_padding() { result.push((key, pixels, fresh_for)); }
        }
        Ok(result)
    }).unwrap_or_default()
}

pub(super) fn save(profile: &Path, key: &IconKey, pixels: &Pixels) {
    if !persistent(key) || pixels.edge != key.pixels { return; }
    let _ = with_conn(profile, true, |conn| {
        let tx = conn.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let time = now();
        conn.writes_since_prune = conn.writes_since_prune.saturating_add(1);
        if conn.writes_since_prune >= 32 {
            conn.writes_since_prune = 0;
            // Bound both the number and total size of saved icons periodically.
            tx.execute("DELETE FROM icons WHERE (folder, extension, edge) IN (
                SELECT folder, extension, edge FROM (
                    SELECT folder, extension, edge, saved,
                        row_number() OVER recent AS number, sum(length(bgra)) OVER recent AS bytes
                    FROM icons WINDOW recent AS (ORDER BY saved DESC, folder, extension, edge)
                ) WHERE saved < ?1 OR number >= 192 OR bytes > 4194304
            )", [time - KEEP])?;
        }
        tx.execute("INSERT OR REPLACE INTO icons VALUES (?1,?2,?3,?4,?5)",
            params![key.directory, key.extension, key.pixels, time, pixels.bgra])?;
        tx.commit()
    });
}
