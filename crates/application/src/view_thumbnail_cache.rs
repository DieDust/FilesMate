use super::Key;
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use fm_contracts::Entry;
use fm_preview::Pixels;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const PAGE_BYTES: u64 = 4096;
const MAX_PAGES: u64 = 32_768;
const PIXEL_BUDGET: i64 = 32 * 1024 * 1024;
const MAX_ITEMS: i64 = 1024;
const LIFETIME: i64 = 30 * 24 * 3600;
const NAME: &str = "thumbnails.sqlite3";
const COMPRESSED_MAGIC: &[u8; 4] = b"FMZ1";

fn encode_pixels(bgra: &[u8]) -> Vec<u8> {
    if bgra.len() < 256 {
        return bgra.to_vec();
    }
    let mut out = Vec::with_capacity(COMPRESSED_MAGIC.len() + bgra.len() / 2);
    out.extend_from_slice(COMPRESSED_MAGIC);
    let mut encoder = DeflateEncoder::new(&mut out, Compression::fast());
    if encoder.write_all(bgra).is_ok() && encoder.finish().is_ok() && out.len() < bgra.len() {
        return out;
    }
    bgra.to_vec()
}

fn decode_pixels(stored: Vec<u8>, expected_len: usize) -> Option<Vec<u8>> {
    if stored.len() == expected_len {
        return Some(stored);
    }
    let payload = stored.strip_prefix(COMPRESSED_MAGIC)?;
    let mut out = Vec::with_capacity(expected_len);
    let mut decoder = DeflateDecoder::new(payload).take((expected_len as u64) + 1);
    decoder.read_to_end(&mut out).ok()?;
    (out.len() == expected_len).then_some(out)
}

pub(super) struct Cache {
    database: Connection,
    _directory: File,
    total_bytes: i64,
    item_count: i64,
}

pub(super) fn eligible(entry: &Entry) -> bool {
    const EXCLUDED: u32 = 0x400 | 0x1000 | 0x4000 | 0x4_0000 | 0x40_0000;
    !entry.is_dir && !entry.is_link &&
        entry.details.attributes.is_some_and(|value| value & EXCLUDED == 0) &&
        fm_platform_windows::source_snapshot::local_fixed_path(&entry.file.path)
}

fn key(value: &Key) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(value.id.volume.to_le_bytes());
    hash.update(value.id.object.to_le_bytes());
    hash.update(value.size.to_le_bytes());
    hash.update(value.stamp.to_le_bytes());
    hash.update(value.edge.to_le_bytes());
    hash.update(fm_contracts::path_key(&value.path));
    hash.finalize().into()
}

fn time() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_secs() as i64)
}

fn private_dir(parent: &Path, create: bool) -> io::Result<(PathBuf, File)> {
    if !fm_platform_windows::source_snapshot::local_fixed_path(parent) {
        return Err(io::Error::other("thumbnail cache requires local storage"));
    }
    let path = parent.join("thumbnail-cache-v1");
    if create && !path.try_exists()? {
        match fm_platform_windows::private_directory::create(&path) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error),
        }
    }
    let held = fm_platform_windows::directory_lease(&path)?;
    fm_platform_windows::private_directory::verify(&path)?;
    Ok((path, held))
}

fn check_leaf(path: &Path) -> io::Result<Option<u64>> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && m.file_attributes() & 0x400 == 0 => Ok(Some(m.len())),
        Ok(_) => Err(io::Error::other("invalid thumbnail cache file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn remove(parent: &Path) -> io::Result<()> {
    let (dir, _held) = private_dir(parent, false)?;
    let path = dir.join(NAME);
    if check_leaf(&path)?.is_some() { fs::remove_file(path)?; }
    Ok(())
}

impl Cache {
    pub(super) fn release_page_cache(&self) {
        let _ = self.database.execute_batch("PRAGMA shrink_memory;");
    }

    pub(super) fn open(parent: &Path) -> io::Result<Self> {
        let (dir, held) = private_dir(parent, true)?;
        let path = dir.join(NAME);
        if check_leaf(&path)?.is_some_and(|bytes| bytes > PAGE_BYTES * MAX_PAGES) {
            return Err(io::Error::other("thumbnail cache exceeds its page limit"));
        }
        let database = Connection::open(path).map_err(io::Error::other)?;
        Self::configure(&database).map_err(io::Error::other)?;
        let (total_bytes, item_count): (i64, i64) = database
            .query_row(
                "SELECT coalesce(sum(length(pixels)),0),count(*) FROM thumbnail",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(io::Error::other)?;
        Ok(Self {
            database,
            _directory: held,
            total_bytes,
            item_count,
        })
    }

    fn configure(database: &Connection) -> rusqlite::Result<()> {
        database.busy_timeout(Duration::from_millis(15))?;
        database.execute_batch(
            "PRAGMA page_size=4096; PRAGMA journal_mode=MEMORY; PRAGMA temp_store=MEMORY;
             PRAGMA cache_size=-1024; PRAGMA synchronous=OFF;
             PRAGMA trusted_schema=OFF;",
        )?;
        let page: u64 = database.pragma_query_value(None, "page_size", |row| row.get(0))?;
        let pages: u64 = database.query_row("PRAGMA max_page_count=32768", [], |row| row.get(0))?;
        if page != PAGE_BYTES || pages != MAX_PAGES { return Err(rusqlite::Error::InvalidQuery); }
        database.execute_batch(
            "CREATE TABLE IF NOT EXISTS thumbnail (
                 key BLOB PRIMARY KEY, width INT NOT NULL, height INT NOT NULL,
                 pixels BLOB NOT NULL, used INT NOT NULL
             ) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS thumbnail_age ON thumbnail(used);",
        )?;
        Ok(())
    }

    pub(super) fn get(&self, wanted: &Key) -> Option<Pixels> {
        let id = key(wanted);
        let now = time();
        let (width, height, stored, used): (u32, u32, Vec<u8>, i64) = self.database.query_row(
            "SELECT width,height,pixels,used FROM thumbnail
             WHERE key=?1 AND used>=?2 AND width BETWEEN 1 AND ?3 AND height BETWEEN 1 AND ?3
             AND (length(pixels)=width*height*4 OR substr(pixels,1,4)=?4)",
            params![id.as_slice(), now - LIFETIME, wanted.edge, COMPRESSED_MAGIC.as_slice()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        ).optional().ok()??;
        let expected_len = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        let bgra = decode_pixels(stored, expected_len)?;
        if used < now - 3600 {
            let _ = self.database.execute("UPDATE thumbnail SET used=?1 WHERE key=?2", params![now, id.as_slice()]);
        }
        Some(Pixels { width, height, bgra })
    }

    pub(super) fn put(&mut self, value: &Key, pixels: &Pixels) -> rusqlite::Result<()> {
        let id = key(value);
        let now = time();
        let stored = encode_pixels(&pixels.bgra);
        let transaction = self.database.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut removed_bytes = 0i64;
        let mut removed_count = 0i64;
        {
            let mut stmt = transaction.prepare(
                "DELETE FROM thumbnail WHERE key=?2 OR key IN
                 (SELECT key FROM thumbnail WHERE used<?1 ORDER BY used LIMIT 8)
                 RETURNING length(pixels)",
            )?;
            let mut rows = stmt.query(params![now - LIFETIME, id.as_slice()])?;
            while let Some(row) = rows.next()? {
                removed_bytes += row.get::<_, i64>(0)?;
                removed_count += 1;
            }
        }
        let mut bytes = (self.total_bytes - removed_bytes).max(0);
        let mut items = (self.item_count - removed_count).max(0);
        while (bytes + stored.len() as i64 > PIXEL_BUDGET || items >= MAX_ITEMS) && items > 0 {
            let Some(removed): Option<i64> = transaction
                .query_row(
                    "DELETE FROM thumbnail WHERE key=(SELECT key FROM thumbnail ORDER BY used,key LIMIT 1)
                     RETURNING length(pixels)",
                    [],
                    |row| row.get(0),
                )
                .optional()?
            else {
                bytes = 0;
                items = 0;
                break;
            };
            bytes = (bytes - removed).max(0);
            items = (items - 1).max(0);
        }
        transaction.execute(
            "INSERT INTO thumbnail (key,width,height,pixels,used) VALUES (?1,?2,?3,?4,?5)",
            params![id.as_slice(), pixels.width, pixels.height, stored, now],
        )?;
        transaction.commit()?;
        self.total_bytes = bytes + stored.len() as i64;
        self.item_count = items + 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::FileId;

    #[test]
    fn thumbnails_survive_reopen_and_changed_content_misses() {
        let root = std::env::temp_dir().join(format!("filesmate-thumbs-{}-{}", std::process::id(), time()));
        fs::create_dir(&root).unwrap();
        let key = Key {
            id: FileId { volume: 3, object: 4 },
            path: PathBuf::from(r"C:\fixture\frame.mp4"),
            size: 100,
            modified_ms: 17,
            stamp: 17_000_100,
            edge: 96,
        };
        let pixels = Pixels { width: 2, height: 1, bgra: vec![0, 0, 255, 255, 128, 0, 0, 255] };
        {
            let mut cache = Cache::open(&root).unwrap();
            assert!(cache.get(&key).is_none());
            cache.put(&key, &pixels).unwrap();
        }
        {
            let cache = Cache::open(&root).unwrap();
            let restored = cache.get(&key).unwrap();
            assert_eq!((restored.width, restored.height, restored.bgra), (2, 1, pixels.bgra));
            assert!(cache.get(&Key { stamp: key.stamp + 100, ..key.clone() }).is_none());
            assert!(cache.get(&Key { edge: key.edge * 2, ..key.clone() }).is_none());
            assert!(fs::metadata(root.join("thumbnail-cache-v1").join(NAME)).unwrap().len() <= PAGE_BYTES * MAX_PAGES);
        }
        remove(&root).unwrap();
        assert!(!root.join("thumbnail-cache-v1").join(NAME).exists());
        fs::remove_dir(root.join("thumbnail-cache-v1")).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
