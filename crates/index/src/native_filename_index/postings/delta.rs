//! Keep recent changes to the filename postings in the same transaction as
//! the names and USN cursor. Queries read the delta and the packed blocks from
//! one SQLite read snapshot. Maintenance folds a limited prefix into the blocks.
use super::{LIVE_GRAM_BYTES, Result, Writer, packed_windows};
use rusqlite::{Connection, Statement, params};
use std::collections::HashSet;

const MERGE_ROWS: usize = 128;
const MERGE_GRAMS: usize = 96;
const MAX_ROWS: usize = 8192;

fn ensure(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS live_posting_delta (
            node INTEGER PRIMARY KEY,
            removed TEXT,
            added TEXT
        ) STRICT",
    )?;
    Ok(())
}

pub(in crate::native_filename_index) fn exists(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='live_posting_delta' AND type='table')",
        [],
        |row| row.get(0),
    )?)
}

pub(in crate::native_filename_index) fn count(db: &Connection) -> Result<usize> {
    if !exists(db)? {
        return Ok(0);
    }
    Ok(db.query_row("SELECT count(*) FROM live_posting_delta", [], |row| row.get(0))?)
}

pub(super) struct Recorder<'db> {
    insert: Statement<'db>,
    erase: Statement<'db>,
    cancel_addition: Statement<'db>,
    count: usize,
}

impl<'db> Recorder<'db> {
    pub(super) fn new(db: &'db Connection) -> Result<Self> {
        ensure(db)?;
        Ok(Self {
            insert: db.prepare("INSERT INTO live_posting_delta(node,added) VALUES(?1,?2)")?,
            erase: db.prepare("INSERT INTO live_posting_delta(node,removed) VALUES(?1,?2)")?,
            cancel_addition: db.prepare(
                "DELETE FROM live_posting_delta WHERE node=?1 AND added IS NOT NULL",
            )?,
            count: count(db)?,
        })
    }

    // Sustained bulk changes can use the packed writer once the delta is
    // full. This keeps the additional candidate scan bounded.
    pub(super) fn add(&mut self, node: u64, folded: &str) -> Result<bool> {
        if self.count >= MAX_ROWS {
            return Ok(false);
        }
        self.insert.execute(params![node, folded])?;
        self.count += 1;
        Ok(true)
    }

    pub(super) fn remove(&mut self, node: u64, folded: &str) -> Result<bool> {
        if self.cancel_addition.execute([node])? != 0 {
            self.count -= 1;
            return Ok(true);
        }
        if self.count >= MAX_ROWS {
            return Ok(false);
        }
        self.erase.execute(params![node, folded])?;
        self.count += 1;
        Ok(true)
    }
}

pub(in crate::native_filename_index) fn merge(db: &Connection, mut keep_going: impl FnMut() -> Result<()>) -> Result<usize> {
    let remaining = count(db)?;
    if remaining == 0 {
        return Ok(0);
    }
    let mut select = db.prepare(
        "SELECT node,removed,added FROM live_posting_delta ORDER BY node LIMIT ?1",
    )?;
    let mut rows = select.query([MERGE_ROWS])?;
    let mut batch = Vec::new();
    let mut blocks = HashSet::new();
    while let Some(row) = rows.next()? {
        let node: u64 = row.get(0)?;
        let removed: Option<String> = row.get(1)?;
        let added: Option<String> = row.get(2)?;
        let edits: Vec<_> = removed.iter().chain(&added)
            .flat_map(|name| packed_windows(name, LIVE_GRAM_BYTES, LIVE_GRAM_BYTES))
            .map(|gram| (gram, node / super::BLOCK_SIZE))
            .filter(|block| !blocks.contains(block))
            .collect();
        if !batch.is_empty() && blocks.len() + edits.len() > MERGE_GRAMS {
            break;
        }
        blocks.extend(edits);
        batch.push((node, removed, added));
    }
    drop(rows);
    let mut postings = Writer::new(db, false)?;
    let mut delete = db.prepare("DELETE FROM live_posting_delta WHERE node=?1")?;
    for (node, removed, added) in &batch {
        keep_going()?;
        if let Some(name) = removed {
            postings.remove(*node, name)?;
        }
        if let Some(name) = added {
            postings.add(*node, name)?;
        }
        delete.execute([node])?;
    }
    postings.finish()?;
    Ok(remaining - batch.len())
}
