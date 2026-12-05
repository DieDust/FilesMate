//! Reusable encodings for sequential native directory rows.
use super::{Result, encode_path, err, state_text};
use fm_contracts::{Entry, EntryDetails, LoadState, RowId};
use rusqlite::{Connection, Statement, ToSql};
use std::{borrow::Cow, path::Path};

const ROW_COLUMNS: usize = 12;
const BATCH_ROWS: usize = 32;

pub(super) struct StageWriter<'a> {
    statement: Statement<'a>,
    encoded: StageRow,
    pending: usize,
}

impl<'a> StageWriter<'a> {
    pub(super) fn new(db: &'a Connection) -> Result<Self> {
        Self::prepare(db, "stage", "*")
    }

    pub(super) fn children(db: &'a Connection, parent: RowId) -> Result<Self> {
        // The numeric parent and serialized enum are internal catalog values.
        let select = format!("{}, batch.*, '{}'", parent.0, state_text(&LoadState::Unknown));
        Self::prepare(db,
            "node(parent,base,path,name,key,kind,volume,object,dir,link,size,modified,details,state)",
            &select)
    }

    fn prepare(db: &'a Connection, target: &str, select: &str) -> Result<Self> {
        // Unused rows in the final batch have a NULL name blob.
        let rows = ["(?,?,?,?,?,?,?,?,?,?,?,?)"; BATCH_ROWS].join(",");
        let sql = format!("INSERT INTO {target} SELECT {select} FROM (VALUES {rows}) AS batch WHERE column1 IS NOT NULL");
        Ok(Self { statement: db.prepare(&sql).map_err(err)?, encoded: StageRow::default(), pending: 0 })
    }

    pub(super) fn insert(&mut self, entry: &Entry, key: &str) -> Result<()> {
        self.encoded.bind(&mut self.statement, self.pending * ROW_COLUMNS, entry, key)?;
        self.pending += 1;
        if self.pending == BATCH_ROWS { self.flush()?; }
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<()> {
        if self.pending != 0 { self.flush()?; }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        let inserted = self.statement.raw_execute().map_err(err)?;
        self.statement.clear_bindings();
        if inserted != self.pending { return Err("native stage batch size changed".into()); }
        self.pending = 0;
        Ok(())
    }
}

#[derive(Default)]
struct StageRow {
    base: Vec<u8>,
    path: Vec<u8>,
    details: Vec<u8>,
    last_details: Option<EntryDetails>,
}

pub(super) fn sort_key(name: &str) -> Cow<'_, str> {
    if name.bytes().all(|b| b.is_ascii() && !b.is_ascii_uppercase()) {
        Cow::Borrowed(name)
    } else {
        Cow::Owned(name.to_lowercase())
    }
}

impl StageRow {
    fn bind(&mut self, statement: &mut Statement<'_>, offset: usize, entry: &Entry, key: &str) -> Result<()> {
        let path = &entry.file.path;
        let base = path.file_name().ok_or("missing native filename")?;
        encode_path(Path::new(base), &mut self.base);
        encode_path(path, &mut self.path);
        if self.last_details.as_ref() != Some(&entry.details) {
            self.details.clear();
            serde_json::to_writer(&mut self.details, &entry.details).map_err(err)?;
            self.last_details = Some(entry.details.clone());
        }
        let details = std::str::from_utf8(&self.details).map_err(err)?;
        let extension = if entry.is_dir {
            Cow::Borrowed("")
        } else {
            path.extension().unwrap_or_default().to_string_lossy()
        };
        let kind = sort_key(&extension);
        let values: [&dyn ToSql; ROW_COLUMNS] = [
            &self.base, &self.path, &entry.name, &key, &kind,
            &(entry.file.id.volume as i64), &(entry.file.id.object as i64),
            &entry.is_dir, &entry.is_link, &(entry.size.min(i64::MAX as u64) as i64),
            &(entry.modified_ms as i64), &details,
        ];
        for (index, value) in values.into_iter().enumerate() {
            statement.raw_bind_parameter(offset + index + 1, value).map_err(err)?;
        }
        Ok(())
    }
}
