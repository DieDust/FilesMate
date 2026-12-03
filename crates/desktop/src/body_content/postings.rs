//! Local document text and a compact posting list of adjacent Unicode pairs.
use fm_contracts::{Entry, FileId};
use miniz_oxide::{deflate::compress_to_vec_zlib, inflate::decompress_to_vec_zlib_with_limit};
use rusqlite::{Connection, OptionalExtension, params, types::{ToSqlOutput, ValueRef}};
use std::{
    borrow::Cow,
    collections::HashSet,
    fmt::Write,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS documents (
    id INTEGER PRIMARY KEY,
    volume INTEGER NOT NULL,
    object INTEGER NOT NULL,
    path TEXT NOT NULL,
    size INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    changed INTEGER NOT NULL,
    body TEXT,
    retry_after INTEGER NOT NULL,
    UNIQUE(volume, object)
);
CREATE VIRTUAL TABLE IF NOT EXISTS body_pairs USING fts5(
    pairs, tokenize='ascii', content='', contentless_delete=1, detail=none
);";

const SCOPES: &str = "
CREATE TABLE IF NOT EXISTS document_scopes (
    query_key BLOB PRIMARY KEY,
    source_stamp BLOB NOT NULL,
    saved_at INTEGER NOT NULL,
    entries BLOB NOT NULL
);";
const SCOPE_ROWS: u32 = 4;
const SCOPE_BYTES: usize = 16 * 1024 * 1024;
const PACKED_SCOPE: &[u8] = b"FMZ\0";
const PACK_MIN: usize = 1024;

pub(super) struct Store(Connection);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CachedVersion {
    Indexed,
    Skipped,
}

fn cached_version(row: &rusqlite::Row<'_>, column: usize, entry: &Entry, at: i64)
    -> rusqlite::Result<Option<CachedVersion>> {
    let (Some(path), ValueRef::Text(stored)) = (entry.file.path.to_str(), row.get_ref(column)?) else {
        return Ok(None);
    };
    if path.as_bytes() != stored || row.get::<_, i64>(column + 1)? != entry.size as i64
        || row.get::<_, i64>(column + 2)? != entry.modified_ms as i64 {
        return Ok(None);
    }
    let retry: i64 = row.get(column + 3)?;
    Ok((retry == 0 || retry > at).then_some(if retry > 0 { CachedVersion::Skipped } else { CachedVersion::Indexed }))
}

pub(super) struct Extracted {
    pub entry: Entry,
    pub changed: u64,
    pub text: Option<String>,
}

pub(super) fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}

fn pairs(text: &str) -> String {
    let mut result = String::new();
    let mut grams = HashSet::new();
    let mut previous = None;
    for current in text.chars().map(|c| c.to_ascii_lowercase() as u64) {
        if let Some(left) = previous {
            let key = (left << 21) | current;
            if grams.insert(key) { write!(result, "g{key:x} ").expect("String writer"); }
        }
        previous = Some(current);
    }
    result
}

fn pack(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < PACK_MIN { return None; }
    let compressed = compress_to_vec_zlib(bytes, 1);
    (compressed.len() <= bytes.len() - bytes.len() / 8).then_some(compressed)
}

fn character_postings(grams: &mut String, text: &str) {
    let mut unique = HashSet::new();
    for c in text.chars().map(|c| c.to_ascii_lowercase() as u32) {
        if unique.insert(c) { write!(grams, "c{c:x} ").expect("String writer"); }
    }
}

impl Store {
    pub(super) fn open(path: &Path) -> rusqlite::Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(2))?;
        let mode: String = db.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
        if mode != "wal" && path != Path::new(":memory:") {
            db.pragma_update(None, "journal_mode", "WAL")?;
        }
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.pragma_update(None, "cache_size", -768)?;
        // Bound this derived index to 384 MiB at the default 4 KiB SQLite page size.
        let page: u64 = db.pragma_query_value(None, "page_size", |row| row.get(0))?;
        db.pragma_update(None, "max_page_count", (384 * 1024 * 1024) / page)?;
        let version = db.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?;
        if version < 2 {
            let schema = rusqlite::Transaction::new_unchecked(&db, rusqlite::TransactionBehavior::Immediate)?;
            if version == 0 {
                schema.execute_batch(SCHEMA)?;
            }
            schema.execute_batch(SCOPES)?;
            schema.pragma_update(None, "user_version", 2)?;
            schema.commit()?;
        }
        Ok(Self(db))
    }

    pub(super) fn data_version(&self) -> rusqlite::Result<i64> {
        self.0.pragma_query_value(None, "data_version", |row| row.get(0))
    }

    pub(super) fn materialized(&self, key: &[u8], stamp: &[u8]) -> rusqlite::Result<Option<(i64, Vec<u8>)>> {
        let row: Option<(i64, Vec<u8>)> = self.0.query_row(
            "SELECT saved_at,entries FROM document_scopes
             WHERE query_key=?1 AND source_stamp=?2 AND length(entries)<=?3",
            params![key, stamp, SCOPE_BYTES], |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?;
        Ok(row.and_then(|(saved, payload)| {
            let payload = if let Some(compressed) = payload.strip_prefix(PACKED_SCOPE) {
                decompress_to_vec_zlib_with_limit(compressed, SCOPE_BYTES).ok()?
            } else {
                payload
            };
            Some((saved, payload))
        }))
    }

    pub(super) fn remember_scope(&mut self, key: &[u8], stamp: &[u8], entries: &[u8])
        -> rusqlite::Result<bool>
    {
        if entries.len() > SCOPE_BYTES {
            return Ok(false);
        }
        let compressed = pack(entries).map(|compressed| [PACKED_SCOPE, &compressed].concat());
        let payload = compressed.as_deref().unwrap_or(entries);
        let transaction = self.0.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        transaction.execute(
            "INSERT INTO document_scopes(query_key,source_stamp,saved_at,entries) VALUES(?1,?2,?3,?4)
             ON CONFLICT(query_key) DO UPDATE SET source_stamp=excluded.source_stamp,
                 saved_at=excluded.saved_at,entries=excluded.entries",
            params![key, stamp, now(), payload],
        )?;
        transaction.execute(
            "DELETE FROM document_scopes WHERE query_key IN
                 (SELECT query_key FROM document_scopes WHERE query_key<>?1
                  ORDER BY saved_at DESC, rowid DESC LIMIT -1 OFFSET ?2)",
            params![key, SCOPE_ROWS - 1],
        )?;
        transaction.commit()?;
        Ok(true)
    }

    pub(super) fn visit_versions<'a>(&self, entries: &'a [Entry], now: i64,
        mut visit: impl FnMut(&'a Entry, Option<CachedVersion>)) -> rusqlite::Result<()> {
        if entries.is_empty() { return Ok(()); }
        let read = self.0.unchecked_transaction()?;
        // Random lookups keep small scopes independent of historical index
        // size. When candidates cover most of the store, a single sequential
        // scan is faster and retains only compact candidate positions in RAM.
        let cutoff = i64::try_from(entries.len().saturating_mul(2)).unwrap_or(i64::MAX);
        let sparse: bool = read.query_row(
            "SELECT EXISTS(SELECT 1 FROM documents LIMIT 1 OFFSET ?1)", [cutoff], |row| row.get(0),
        )?;
        if sparse {
            let mut statement = read.prepare(
                "SELECT path,size,modified,retry_after FROM documents WHERE volume=?1 AND object=?2",
            )?;
            for entry in entries {
                let id = entry.file.id;
                let version = statement.query_row(params![id.volume as i64, id.object as i64],
                    |row| cached_version(row, 0, entry, now)).optional()?.flatten();
                visit(entry, version);
            }
        } else {
            let pair = |entry: &Entry| (entry.file.id.volume as i64, entry.file.id.object as i64);
            let mut positions: Vec<_> = entries.iter().enumerate().map(|(index, entry)| (pair(entry), index)).collect();
            positions.sort_unstable();
            let mut versions = vec![None; entries.len()];
            let mut statement = read.prepare("SELECT volume,object,path,size,modified,retry_after FROM documents")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let id = (row.get(0)?, row.get(1)?);
                let start = positions.partition_point(|(other, _)| *other < id);
                for &(_, index) in positions[start..].iter().take_while(|(other, _)| *other == id) {
                    versions[index] = cached_version(row, 2, &entries[index], now)?;
                }
            }
            for (entry, version) in entries.iter().zip(versions) {
                visit(entry, version);
            }
        }
        read.commit()
    }

    pub(super) fn write(&mut self, docs: &[Extracted]) -> rusqlite::Result<()> {
        // Compute postings outside the write transaction, so another process can
        // keep reading and publish its own changes in short transactions.
        let postings: Vec<_> = docs.iter().map(|doc| doc.text.as_deref().map(|text| {
            let compressed = pack(text.as_bytes());
            let mut grams = pairs(text);
            if compressed.is_some() { character_postings(&mut grams, text); }
            (compressed, grams)
        })).collect();
        let tx = self.0.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        {
            let mut previous = tx.prepare("SELECT id, changed FROM documents WHERE volume=?1 AND object=?2")?;
            let mut remove = tx.prepare("DELETE FROM body_pairs WHERE rowid=?1")?;
            let mut insert = tx.prepare(
                "INSERT INTO documents(volume,object,path,size,modified,changed,body,retry_after)
                VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
                ON CONFLICT(volume,object) DO UPDATE SET path=excluded.path,size=excluded.size,
                    modified=excluded.modified,changed=excluded.changed,body=excluded.body,retry_after=excluded.retry_after
                RETURNING id",
            )?;
            let mut add = tx.prepare("INSERT INTO body_pairs(rowid,pairs) VALUES(?1,?2)")?;
            let retry_at = now() + 120;
            for (doc, indexed) in docs.iter().zip(postings.iter()) {
                let entry = &doc.entry;
                let Some(path) = entry.file.path.to_str() else { continue; };
                let vol = entry.file.id.volume as i64;
                let obj = entry.file.id.object as i64;
                if let Some((id, changed)) = previous.query_row(params![vol, obj], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)? as u64))
                }).optional()? {
                    // A different process may already have indexed a newer version.
                    if changed > doc.changed { continue; }
                    remove.execute([id])?;
                }
                let payload = match (doc.text.as_deref(), indexed.as_ref()) {
                    (_, Some((Some(compressed), _))) => ValueRef::Blob(compressed),
                    (Some(text), _) => ValueRef::Text(text.as_bytes()),
                    _ => ValueRef::Null,
                };
                let id: i64 = insert.query_row(params![vol, obj, path, entry.size as i64,
                    entry.modified_ms as i64, doc.changed as i64, ToSqlOutput::Borrowed(payload), if doc.text.is_some() { 0 } else { retry_at }],
                    |row| row.get(0))?;
                if let Some((_, grams)) = indexed.as_ref().filter(|(_, grams)| !grams.is_empty()) {
                    add.execute(params![id, grams])?;
                }
            }
        }
        tx.commit()
    }

    pub(super) fn visit(&self, term: &str, mut visit: impl FnMut(Match<'_>) -> bool) -> rusqlite::Result<()> {
        const SELECT: &str = "SELECT volume,object,path,size,modified,changed,body FROM documents";
        let grams = pairs(term);
        // Legacy raw text still uses SQLite's ASCII-only lower(). Packed text
        // carries character postings so a one-character search does not inflate the corpus.
        let (sql, value) = if grams.is_empty() {
            let Some(c) = term.chars().next() else { return Ok(()); };
            let value = term.to_ascii_lowercase();
            let posted = format!("c{:x}", c.to_ascii_lowercase() as u32);
            let sql = format!("{SELECT} JOIN body_pairs ON body_pairs.rowid=documents.id WHERE body_pairs MATCH ?1");
            if !self.visit_sql(&sql, &posted, &mut visit)? { return Ok(()); }
            (format!("{SELECT} WHERE typeof(body)='text' AND instr(lower(body),?1)>0"), value)
        } else {
            (format!("{SELECT} JOIN body_pairs ON body_pairs.rowid=documents.id WHERE body_pairs MATCH ?1"), grams)
        };
        self.visit_sql(&sql, &value, &mut visit).map(|_| ())
    }

    fn visit_sql(&self, sql: &str, value: &str, visit: &mut impl FnMut(Match<'_>) -> bool) -> rusqlite::Result<bool> {
        let mut statement = self.0.prepare(sql)?;
        let mut rows = statement.query([value])?;
        while let Some(row) = rows.next()? {
            let doc = Match {
                id: FileId { volume: row.get::<_, i64>(0)? as u64, object: row.get::<_, i64>(1)? as u64 },
                path: row.get_ref(2)?.as_str().map_err(|error| rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, error.into()))?,
                size: row.get::<_, i64>(3)? as u64,
                modified: row.get::<_, i64>(4)? as u64,
                changed: row.get::<_, i64>(5)? as u64,
                body: row.get_ref(6)?,
            };
            if !visit(doc) { return Ok(false); }
        }
        Ok(true)
    }
}

pub(super) struct Match<'a> {
    pub id: FileId,
    pub path: &'a str,
    pub size: u64,
    pub modified: u64,
    pub changed: u64,
    body: ValueRef<'a>,
}

impl Match<'_> {
    pub(super) fn text(&self) -> rusqlite::Result<Cow<'_, str>> {
        let error = |error: std::io::Error| rusqlite::Error::FromSqlConversionFailure(6, self.body.data_type(), Box::new(error));
        match self.body {
            ValueRef::Blob(bytes) => {
                let plain = decompress_to_vec_zlib_with_limit(bytes, super::MAX_BYTES)
                    .map_err(|_| error(std::io::Error::other("Invalid compressed document")))?;
                String::from_utf8(plain).map(Cow::Owned).map_err(|e| error(std::io::Error::other(e)))
            }
            value => value.as_str().map(Cow::Borrowed).map_err(|e| error(std::io::Error::other(e))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_version_lookup_preserves_identity_metadata_and_retry_time() -> rusqlite::Result<()> {
        let db = Store::open(Path::new(":memory:"))?;
        let mut entry = Entry {
            file: fm_contracts::LocatedFile { id: FileId { volume: 1, object: u64::MAX }, path: r"C:\test\note.txt".into() },
            name: "note.txt".into(), is_dir: false, size: 100, modified_ms: 5,
            is_link: false, details: Default::default(),
        };
        let mut candidates = Vec::new();
        db.0.execute(r"INSERT INTO documents VALUES(1,1,-1,'C:\test\note.txt',100,5,5,'indexed',0)", [])?;
        candidates.push(entry.clone());
        db.0.execute(r"INSERT INTO documents VALUES(2,1,2,'C:\test\note.txt',100,5,5,NULL,60)", [])?;
        entry.file.id.object = 2;
        candidates.push(entry.clone());
        db.0.execute(r"INSERT INTO documents VALUES(3,1,3,'C:\test\note.txt',100,5,5,NULL,50)", [])?;
        entry.file.id.object = 3;
        candidates.push(entry.clone());
        entry.file.id.object = u64::MAX;
        entry.size += 1;
        candidates.push(entry.clone());
        entry.size -= 1;
        entry.modified_ms += 1;
        candidates.push(entry.clone());
        entry.modified_ms -= 1;
        entry.file.path = r"C:\test\moved.txt".into();
        candidates.push(entry);
        let verify = || -> rusqlite::Result<()> {
            let mut versions = Vec::new();
            db.visit_versions(&candidates, 50, |_, version| versions.push(version))?;
            assert_eq!(versions, [Some(CachedVersion::Indexed), Some(CachedVersion::Skipped), None, None, None, None]);
            Ok(())
        };
        verify()?;
        for id in 4..20 {
            db.0.execute("INSERT INTO documents VALUES(?1,2,?1,'unused',0,0,0,NULL,0)", [id])?;
        }
        verify()?;
        Ok(())
    }

    #[test]
    fn a_materialized_scope_requires_the_exact_stamp_and_keeps_a_bounded_history() -> rusqlite::Result<()> {
        let mut db = Store::open(Path::new(":memory:"))?;
        db.remember_scope(b"one-scope", b"original-revision", b"one exact scope")?;
        assert!(db.materialized(b"one-scope", b"different-revision")?.is_none());
        assert!(db.materialized(b"other-scope", b"original-revision")?.is_none());
        assert_eq!(db.materialized(b"one-scope", b"original-revision")?.unwrap().1, b"one exact scope");
        for key in 0..SCOPE_ROWS {
            db.remember_scope(&key.to_le_bytes(), b"verified", b"other")?;
        }
        assert!(db.materialized(b"one-scope", b"original-revision")?.is_none());
        Ok(())
    }

    #[test]
    fn compressed_payloads_keep_literal_and_single_character_queries() -> rusqlite::Result<()> {
        let mut db = Store::open(Path::new(":memory:"))?;
        let legacy = "日本 legacy";
        let body = "記録 日本 ABC\n".repeat(256) + "📚";
        let entry = Entry {
            file: fm_contracts::LocatedFile { id: FileId { volume: 1, object: 2 }, path: r"C:\test\packed.txt".into() },
            name: "packed.txt".into(), is_dir: false, size: body.len() as u64, modified_ms: 5,
            is_link: false, details: Default::default(),
        };
        db.write(&[Extracted { entry, changed: 5, text: Some(body.clone()) }])?;
        db.0.execute(r"INSERT INTO documents VALUES(9,1,1,'C:\test\legacy.txt',18,5,5,?1,0)", [legacy])?;
        let packed: usize = db.0.query_row(
            "SELECT length(body) FROM documents WHERE object=2 AND typeof(body)='blob'", [], |row| row.get(0))?;
        assert!(packed < body.len() / 4);
        for (term, expected) in [("日本", 1), ("日", 2), ("📚", 1), ("abC", 1), ("語", 0)] {
            let mut count = 0;
            db.visit(term, |hit| {
                assert_eq!(hit.text().unwrap().as_ref(), if hit.id.object == 2 { body.as_str() } else { legacy });
                count += 1;
                true
            })?;
            assert_eq!(count, expected, "{term}");
        }
        let scope = "[123,{\"id\":456}]".repeat(4000);
        db.remember_scope(b"saved", b"revision", scope.as_bytes())?;
        let size: usize = db.0.query_row("SELECT length(entries) FROM document_scopes", [], |row| row.get(0))?;
        assert!(size < scope.len() / 4);
        assert_eq!(db.materialized(b"saved", b"revision")?.unwrap().1, scope.as_bytes());
        Ok(())
    }

    #[test]
    fn indexes_two_character_terms_and_replaces_postings_as_one_transaction() -> rusqlite::Result<()> {
        let mut db = Store::open(Path::new(":memory:"))?;
        let entry = Entry {
            file: fm_contracts::LocatedFile { id: FileId { volume: 1, object: u64::MAX }, path: r"C:\test\note.txt".into() },
            name: "note.txt".into(), is_dir: false, size: 100, modified_ms: 5,
            is_link: false, details: Default::default(),
        };
        let count = |db: &Store, term| {
            let mut hits = 0;
            db.visit(term, |_| { hits += 1; true })?;
            Ok::<_, rusqlite::Error>(hits)
        };
        db.write(&[Extracted { entry: entry.clone(), changed: 5, text: Some("日本 日本 测试 ABC 📚册子".into()) }])?;
        assert_eq!(count(&db, "日本")?, 1);
        assert_eq!(count(&db, "日")?, 1);
        assert_eq!(count(&db, "abC")?, 1);
        assert_eq!(count(&db, "📚册")?, 1);
        assert_eq!(count(&db, "日测")?, 0);
        db.write(&[Extracted { entry: entry.clone(), changed: 6, text: Some("韩国".into()) }])?;
        db.write(&[Extracted { entry, changed: 5, text: Some("日本".into()) }])?;
        assert_eq!(count(&db, "日本")?, 0);
        assert_eq!(count(&db, "韩国")?, 1);
        Ok(())
    }
}
