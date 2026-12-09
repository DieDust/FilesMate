//! The last verified Windows icon for a type and size. No individual file icons are stored.
use fm_platform_windows::system_icons::{IconKey, Pixels};
use rusqlite::{Connection, params};
use std::{fs, io, os::windows::fs::MetadataExt, path::Path, time::{Duration, SystemTime}};

const NAME: &str = "types.sqlite3";
const MAX_PAGES: u64 = 2048;
const MAX_BYTES: u64 = MAX_PAGES * 4096;
const KEEP: i64 = 7 * 24 * 60 * 60;
pub(super) const FRESH: Duration = Duration::from_secs(180);

fn now() -> i64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |time| time.as_secs() as i64)
}

fn access<T>(profile: &Path, create: bool, run: impl FnOnce(&mut Connection) -> rusqlite::Result<T>) -> io::Result<T> {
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
    let _lease = fm_platform_windows::directory_lease(&directory)?;
    fm_platform_windows::private_directory::verify(&directory)?;
    let path = directory.join(NAME);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() && meta.file_attributes() & 0x400 == 0 && meta.len() <= MAX_BYTES => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound && create => {}
        Err(error) => return Err(error),
        _ => return Err(io::Error::other("Invalid Windows icon cache file")),
    }
    let access = if create { rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_CREATE }
        else { rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY };
    let mut db = Connection::open_with_flags(path, access).map_err(io::Error::other)?;
    db.busy_timeout(Duration::from_millis(20)).map_err(io::Error::other)?;
    db.pragma_update(None, "trusted_schema", false).map_err(io::Error::other)?;
    if create {
        db.execute_batch("PRAGMA page_size=4096; PRAGMA max_page_count=2048;
            PRAGMA journal_mode=MEMORY; PRAGMA synchronous=OFF;
            CREATE TABLE IF NOT EXISTS icons (
                folder INT NOT NULL, extension TEXT NOT NULL, edge INT NOT NULL,
                saved INT NOT NULL, bgra BLOB NOT NULL,
                PRIMARY KEY (folder, extension, edge)
            ) WITHOUT ROWID;").map_err(io::Error::other)?;
    }
    run(&mut db).map_err(io::Error::other)
}

pub(super) fn load(profile: &Path, key: &IconKey) -> Option<(Pixels, Duration)> {
    if key.is_resource() { return None; }
    let time = now();
    let length = i64::from(key.pixels).pow(2) * 4;
    let (saved, bgra) = access(profile, false, |db| db.query_row(
        "SELECT saved, bgra FROM icons WHERE folder=?1 AND extension=?2 AND edge=?3
         AND saved BETWEEN ?4 AND ?5 AND length(bgra)=?6",
        params![key.directory, key.extension, key.pixels, time - KEEP, time, length],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?)),
    )).ok()?;
    let fresh_for = FRESH.saturating_sub(Duration::from_secs((time - saved) as u64));
    Some((Pixels { edge: key.pixels, bgra }, fresh_for))
}

pub(super) fn save(profile: &Path, key: &IconKey, pixels: &Pixels) {
    if key.is_resource() || pixels.edge != key.pixels { return; }
    let _ = access(profile, true, |db| {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let time = now();
        // Leave room for the new image and bound both the number and total size of saved icons.
        tx.execute("DELETE FROM icons WHERE (folder, extension, edge) IN (
            SELECT folder, extension, edge FROM (
                SELECT folder, extension, edge, saved,
                    row_number() OVER recent AS number, sum(length(bgra)) OVER recent AS bytes
                FROM icons WINDOW recent AS (ORDER BY saved DESC, folder, extension, edge)
            ) WHERE saved < ?1 OR number >= 192 OR bytes > 4194304
        )", [time - KEEP])?;
        tx.execute("INSERT OR REPLACE INTO icons VALUES (?1,?2,?3,?4,?5)",
            params![key.directory, key.extension, key.pixels, time, pixels.bgra])?;
        tx.commit()
    });
}
