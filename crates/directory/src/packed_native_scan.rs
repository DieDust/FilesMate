//! A complete local enumeration carried by an owned sequential file.
use super::{Result, err, raw, snapshot_stage_row::sort_key};
use fm_contracts::{Cancel, Entry, EntryDetails, EntryGrouping, EntryVerification, LocatedFile};
use fm_platform_windows::directory_snapshot::SnapshotMetadata;
use rusqlite::{Connection, ffi, types::{ToSql, ToSqlOutput}, vtab::{
    Context, Filters, IndexConstraintOp, IndexInfo, Module, VTab, VTabConfig, VTabConnection, VTabCursor,
}};
use std::{
    borrow::Cow, ffi::{CStr, c_int}, fs::File,
    io::{BufRead, BufReader, BufWriter, Read, Seek, Write},
    os::windows::ffi::OsStrExt, path::Path, rc::Rc,
};

const BUFFER_BYTES: usize = 64 * 1024;
const HEADER_BYTES: usize = 46;
const FORM_LIMIT: u64 = 256 * 1024 * 1024;
const SOURCE: &CStr = c"fm_native_scan_source";

pub(super) struct Writer {
    file: BufWriter<File>,
    record: Vec<u8>,
    rows: usize,
    bytes: u64,
    order: NameOrder,
    prior_key: String,
    prior_was_dir: bool,
    decoded_name: String,
}

impl Writer {
    pub(super) fn new(file: File) -> Self {
        Self { file: BufWriter::with_capacity(BUFFER_BYTES, file), record: Vec::new(), rows: 0, bytes: 0,
            order: NameOrder { mixed: true, folders_first: true, files_first: true, has_hidden: false },
            prior_key: String::new(), prior_was_dir: false, decoded_name: String::new() }
    }

    pub(super) fn push(&mut self, entry: &Entry) -> Result<()> {
        let name = entry.file.path.file_name().ok_or("missing native filename")?;
        let attributes = entry.details.attributes.ok_or("missing native attributes")?;
        self.write_record(name.encode_wide(), SnapshotMetadata {
            object: entry.file.id.object, attributes, size: entry.size, modified_ms: entry.modified_ms,
            created_ms: entry.details.created_ms, accessed_ms: entry.details.accessed_ms,
        }, Some(&entry.name))
    }

    pub(super) fn push_fields(&mut self, name: &[u16], row: SnapshotMetadata) -> Result<()> {
        self.write_record(name.iter().copied(), row, None)
    }

    fn write_record(
        &mut self, name: impl Iterator<Item = u16>, row: SnapshotMetadata, display_name: Option<&str>,
    ) -> Result<()> {
        self.record.clear();
        self.record.resize(2, 0);
        self.record.extend(row.attributes.to_le_bytes());
        for field in [row.object, row.size, row.modified_ms,
            row.created_ms.unwrap_or(u64::MAX), row.accessed_ms.unwrap_or(u64::MAX)]
        {
            self.record.extend(field.to_le_bytes());
        }
        self.record.extend(name.flat_map(u16::to_le_bytes));
        let name_bytes = u16::try_from(self.record.len() - HEADER_BYTES).map_err(err)?;
        self.record[..2].copy_from_slice(&name_bytes.to_le_bytes());
        self.bytes += self.record.len() as u64;
        if self.bytes > FORM_LIMIT { return Err("private native directory stream capacity exceeded".into()); }
        self.file.write_all(&self.record).map_err(err)?;
        self.order.has_hidden |= row.attributes & 2 != 0;
        if self.order.mixed || self.order.folders_first || self.order.files_first {
            let name = display_name.unwrap_or_else(|| {
                decode_name(&mut self.decoded_name, &self.record[HEADER_BYTES..]);
                &self.decoded_name
            });
            let key = sort_key(name);
            let is_dir = row.attributes & 16 != 0;
            if self.rows != 0 {
                let ascending = !super::natural(&self.prior_key, &key).is_gt();
                self.order.mixed &= ascending;
                if self.prior_was_dir == is_dir {
                    self.order.folders_first &= ascending;
                    self.order.files_first &= ascending;
                } else {
                    self.order.folders_first &= self.prior_was_dir;
                    self.order.files_first &= !self.prior_was_dir;
                }
            }
            self.prior_key.clear();
            self.prior_key.push_str(&key);
            self.prior_was_dir = is_dir;
        }
        self.rows += 1;
        Ok(())
    }

    pub(super) fn finish(self) -> Result<Rows> {
        Ok(Rows { file: self.file.into_inner().map_err(err)?, count: self.rows, order: self.order })
    }
}

fn wide_chars(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
    bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
}

fn decode_name(text: &mut String, bytes: &[u8]) {
    text.clear();
    text.extend(char::decode_utf16(wide_chars(bytes)).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)));
}

/// The insertion sequence can be used as the flat natural-name order.
#[derive(Clone, Copy)]
pub(super) struct NameOrder {
    mixed: bool,
    folders_first: bool,
    files_first: bool,
    pub(super) has_hidden: bool,
}

impl NameOrder {
    pub(super) fn matches(self, grouping: EntryGrouping) -> bool {
        match grouping {
            EntryGrouping::FoldersFirst => self.folders_first,
            EntryGrouping::FilesFirst => self.files_first,
            EntryGrouping::Mixed => self.mixed,
        }
    }
}

pub(super) struct Stage {
    pub(super) rows: Rows,
    pub(super) proof: crate::stage_pool::InlineProof,
}

pub(super) struct Rows {
    file: File,
    pub(super) count: usize,
    pub(super) order: NameOrder,
}

impl Rows {
    fn bind(&self, root: &LocatedFile, cancel: &Cancel) -> Result<Binding> {
        let source = Source {
            file: self.file.try_clone().map_err(err)?,
            count: self.count,
            volume: root.id.volume as i64,
            prefix: raw(&root.path.join("")),
            cancel: cancel.clone(),
        };
        Ok(Binding(Rc::new(source)))
    }

    /// Fast path only for an exact re-enumeration. A matching row count is
    /// insufficient (a concurrent rename can repeat a name and omit another).
    /// Every *distinct* old row must have the same raw name and all fields,
    /// including verification, under the same parent in this transaction.
    /// The normal staging path can rewind and reconcile any difference.
    pub(super) fn unchanged(
        &self, db: &Connection, root: &LocatedFile, cancel: &Cancel,
        parent: fm_contracts::RowId, before: i64,
    ) -> Result<bool> {
        if before != self.count as i64 { return Ok(false); }
        let sql = format!(
            "SELECT count(DISTINCT n.id) FROM fm_native_scan(?1) s
             LEFT JOIN node n ON n.parent=?2 AND n.base=s.base
             WHERE n.id IS NOT NULL AND NOT ({})", super::ROW_CHANGED,
        );
        let matching: i64 = db.query_row(&sql, rusqlite::params![self.bind(root, cancel)?, parent.0],
            |row| row.get(0)).map_err(err)?;
        Ok(matching == before)
    }

    pub(super) fn select_into(
        &self, db: &Connection, root: &LocatedFile, cancel: &Cancel,
        parent: Option<fm_contracts::RowId>,
    ) -> Result<usize> {
        let binding = self.bind(root, cancel)?;
        let count = match parent {
            Some(parent) => db.execute(
                "INSERT INTO node(parent,base,path,name,key,kind,volume,object,dir,link,size,modified,details,state)
                 SELECT ?2,base,path,name,key,kind,volume,object,dir,link,size,modified,details,?3
                 FROM fm_native_scan(?1) ORDER BY rowid", rusqlite::params![binding, parent.0, super::state_text(&fm_contracts::LoadState::Unknown)],
            ),
            None => db.execute(
                "INSERT INTO stage SELECT base,path,name,key,kind,volume,object,dir,link,size,modified,details
                 FROM fm_native_scan(?1)", [binding],
            ),
        }.map_err(err)?;
        if count != self.count { return Err("native directory stream row count changed".into()); }
        Ok(count)
    }
}

struct Source {
    file: File,
    count: usize,
    volume: i64,
    prefix: Vec<u8>,
    cancel: Cancel,
}

struct Binding(Rc<Source>);
impl ToSql for Binding {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::from_rc(self.0.clone(), SOURCE))
    }
}

pub(super) fn install(db: &Connection) -> rusqlite::Result<()> {
    const MODULE: Module<ScanTable> = Module::eponymous_only_module();
    db.create_module(c"fm_native_scan", &MODULE, None)
}

#[repr(C)]
struct ScanTable {
    base: ffi::sqlite3_vtab,
}

// SQLite requires sqlite3_vtab first. The module accepts only a statement-owned
// typed pointer, with no SQL-controlled path or data source.
unsafe impl<'vtab> VTab<'vtab> for ScanTable {
    type Aux = ();
    type Cursor = Cursor;

    fn connect(conn: &mut VTabConnection, _: Option<&()>, _: &[u8], _: &[u8], _: &[u8], _: &[&[u8]])
        -> rusqlite::Result<(Cow<'static, CStr>, Self)>
    {
        conn.config(VTabConfig::DirectOnly)?;
        Ok((Cow::Borrowed(c"CREATE TABLE x(base BLOB,path BLOB,name TEXT,key TEXT,kind TEXT,volume INTEGER,object INTEGER,dir INTEGER,link INTEGER,size INTEGER,modified INTEGER,details TEXT,source HIDDEN)"),
            Self { base: ffi::sqlite3_vtab::default() }))
    }

    fn best_index(&self, info: &mut IndexInfo) -> rusqlite::Result<bool> {
        let ascending_rowid = info.order_bys().all(|term| term.column() == -1 && !term.is_order_by_desc());
        info.set_order_by_consumed(ascending_rowid);
        for (constraint, mut usage) in info.constraints_and_usages() {
            if constraint.column() == 12 && constraint.is_usable()
                && constraint.operator() == IndexConstraintOp::SQLITE_INDEX_CONSTRAINT_EQ
            {
                usage.set_argv_index(1);
                usage.set_omit(true);
                info.set_idx_num(1);
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn open(&mut self) -> rusqlite::Result<Cursor> { Ok(Cursor::default()) }
}

struct ReadState {
    file: BufReader<File>,
    volume: i64,
    prefix: Vec<u8>,
    cancel: Cancel,
    remaining: usize,
}

#[derive(Default)]
#[repr(C)]
struct Cursor {
    base: ffi::sqlite3_vtab_cursor,
    input: Option<ReadState>,
    next_id: i64,
    done: bool,
    name_blob: Vec<u8>,
    path: Vec<u8>,
    name: String,
    kind: String,
    details: Vec<u8>,
    last_details: Option<EntryDetails>,
    attributes: u32,
    object: i64,
    size: i64,
    modified: i64,
}

fn sql_error(error: impl std::fmt::Display) -> rusqlite::Error {
    rusqlite::Error::ModuleError(error.to_string())
}

// SQLite owns the cursor, whose first field is sqlite3_vtab_cursor. The
// statement keeps Source alive while xFilter clones the owned file handle.
unsafe impl VTabCursor for Cursor {
    fn filter(&mut self, index: c_int, _: Option<&str>, args: &Filters<'_>) -> rusqlite::Result<()> {
        if index != 1 { return Err(sql_error("native directory stream requires a source")); }
        // Binding is the sole producer for this pointer tag.
        let source = unsafe { args.get_pointer::<Source>(0, SOURCE) }.ok_or_else(|| sql_error("missing native directory stream"))?;
        let mut file = source.file.try_clone().map_err(sql_error)?;
        file.rewind().map_err(sql_error)?;
        self.input = Some(ReadState { file: BufReader::with_capacity(BUFFER_BYTES, file),
            volume: source.volume, prefix: source.prefix.clone(), cancel: source.cancel.clone(), remaining: source.count });
        self.next_id = 0;
        self.next()
    }

    fn next(&mut self) -> rusqlite::Result<()> {
        let state = self.input.as_mut().ok_or_else(|| sql_error("native directory stream is not bound"))?;
        if state.cancel.is_cancelled() { return Err(sql_error("native directory stream cancelled")); }
        self.done = state.remaining == 0;
        if self.done {
            if !state.file.fill_buf().map_err(sql_error)?.is_empty() { return Err(sql_error("extra native directory rows")); }
            return Ok(());
        }
        let mut header = [0; HEADER_BYTES];
        state.file.read_exact(&mut header).map_err(sql_error)?;
        let length = u16::from_le_bytes([header[0], header[1]]) as usize;
        if length == 0 || length % 2 != 0 { return Err(sql_error("invalid native directory name length")); }
        self.name_blob.resize(length, 0);
        state.file.read_exact(&mut self.name_blob).map_err(sql_error)?;
        if self.name_blob == [46, 0] || self.name_blob == [46, 0, 46, 0]
            || wide_chars(&self.name_blob).any(|unit| matches!(unit, 0 | 47 | 58 | 92))
        {
            return Err(sql_error("invalid native directory filename"));
        }
        let word = |position| u64::from_le_bytes(header[position..position + 8].try_into().unwrap());
        self.attributes = u32::from_le_bytes(header[2..6].try_into().unwrap());
        self.object = word(6) as i64;
        self.size = i64::try_from(word(14)).map_err(sql_error)?;
        self.modified = word(22) as i64;
        let timestamp = |value| (value != u64::MAX).then_some(value);
        decode_name(&mut self.name, &self.name_blob);
        self.kind.clear();
        if self.attributes & 0x10 == 0
            && let Some(extension) = Path::new(&self.name).extension()
        {
            self.kind.push_str(&sort_key(&extension.to_string_lossy()));
        }
        self.path.clear();
        self.path.extend_from_slice(&state.prefix);
        self.path.extend_from_slice(&self.name_blob);
        let details = EntryDetails {
            verification: EntryVerification::DirectorySnapshot, attributes: Some(self.attributes),
            created_ms: timestamp(word(30)), accessed_ms: timestamp(word(38)),
        };
        if self.last_details.as_ref() != Some(&details) {
            self.details.clear();
            serde_json::to_writer(&mut self.details, &details).map_err(sql_error)?;
            self.last_details = Some(details);
        }
        self.next_id += 1;
        state.remaining -= 1;
        Ok(())
    }

    fn eof(&self) -> bool { self.done }

    fn column(&self, out: &mut Context, column: c_int) -> rusqlite::Result<()> {
        match column {
            0 => out.set_result(&self.name_blob),
            1 => out.set_result(&self.path),
            2 => out.set_result(&self.name),
            3 => out.set_result(&sort_key(&self.name)),
            4 => out.set_result(&self.kind),
            5 => out.set_result(&self.input.as_ref().ok_or_else(|| sql_error("unbound native stream"))?.volume),
            6 => out.set_result(&self.object),
            7 => out.set_result(&(self.attributes & 0x10 != 0)),
            8 => out.set_result(&(self.attributes & 0x400 != 0)),
            9 => out.set_result(&self.size),
            10 => out.set_result(&self.modified),
            11 => out.set_result(&std::str::from_utf8(&self.details).map_err(sql_error)?),
            _ => Err(sql_error("invalid native directory column")),
        }
    }

    fn rowid(&self) -> rusqlite::Result<i64> { Ok(self.next_id) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{Catalog, ScanStage, ViewOptions, inline231_tests::fixture};
    use crate::{io_pool::JobMeta, stage_pool::Pool};
    use fm_contracts::{Lane, RowId, Ticket};
    use std::{ffi::{OsStr, OsString}, os::windows::ffi::OsStringExt, path::PathBuf};

    fn fixture_entry(root: &LocatedFile, name: &OsStr, object: u64, attributes: u32) -> Entry {
        Entry {
            file: LocatedFile { id: fm_contracts::FileId { volume: root.id.volume, object }, path: root.path.join(name) },
            name: name.to_string_lossy().into_owned(),
            is_dir: attributes & 16 != 0,
            is_link: attributes & 1024 != 0,
            size: 12, modified_ms: 8,
            details: EntryDetails { verification: EntryVerification::DirectorySnapshot,
                created_ms: None, accessed_ms: Some(9), attributes: Some(attributes) },
        }
    }

    fn staged(pool: &Pool, entry: Entry, root: RowId, entries: &[Entry]) -> (ScanStage, PathBuf) {
        let mut loan = pool.take().unwrap();
        let ticket = Ticket { session: 231, lane: Lane::Directory, generation: 1 };
        loan.bind(JobMeta { id: 1, ticket, work: Some((root, 0)) }, &entry);
        let file = loan.path().to_owned();
        let transient = file.with_extension("native");
        let mut writer = Writer::new(loan.open_native_stream().unwrap());
        for row in entries { writer.push(row).unwrap(); }
        let rows = writer.finish().unwrap();
        let (loan, proof) = loan.publish_inline(&entry).unwrap();
        (ScanStage { entry, file, packed: Some(Stage { rows, proof }), inline: None,
            terminal: None, unknown: Vec::new(), unknown_count: 0,
            _lease: None, _pool: Some(loan), _keep_file: true }, transient)
    }

    fn visible_names(catalog: &Catalog) -> Vec<String> {
        catalog.db.prepare("SELECT name FROM visible JOIN node ON node.id=visible.node ORDER BY seq").unwrap()
            .query_map([], |row| row.get(0)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap()
    }

    #[test]
    fn raw_names_and_sparse_hidden_projection_match_catalog_order() {
        let (_sample, mut catalog, root, pool) = fixture();
        let root_entry = catalog.entry(root).unwrap();
        let unpaired = OsString::from_wide(&[0xd800, 0x2e, 0x74, 0x78, 0x74]);
        let entries = [
            fixture_entry(&root_entry.file, OsStr::new("item2.txt"), 900, 2),
            fixture_entry(&root_entry.file, OsStr::new("item10.TXT"), 901, 32),
            fixture_entry(&root_entry.file, &unpaired, 902, 1024),
        ];
        let epoch = catalog.folder_size_clock().current(root).unwrap();
        let (stage, transient) = staged(&pool, root_entry, root, &entries);
        catalog.apply_scan(root, stage, &Cancel::default()).unwrap();
        assert!(!transient.exists());
        assert_eq!(catalog.folder_size_clock().current(root), Some(epoch + 2));
        let ids = catalog.db.prepare("SELECT id FROM node WHERE parent=? ORDER BY id").unwrap()
            .query_map([root.0], |row| row.get::<_, i64>(0)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
        for (id, expected) in ids.iter().zip(&entries) {
            assert_eq!(&catalog.entry(RowId(*id)).unwrap(), expected);
        }
        let visible = ViewOptions { show_hidden: false, ..ViewOptions::default() };
        catalog.project(231, &visible, None, 0).unwrap();
        assert_eq!(visible_names(&catalog), [&entries[1].name, &entries[2].name].map(String::as_str));
        let visible = ViewOptions { show_hidden: true, ..visible };
        catalog.project(231, &visible, None, 0).unwrap();
        assert_eq!(visible_names(&catalog), entries.clone().map(|entry| entry.name));
        catalog.db.execute("UPDATE node SET key='a',name='a' WHERE id=?", [ids[2]]).unwrap();
        catalog.project(231, &visible, None, 0).unwrap();
        assert_eq!(visible_names(&catalog), ["a", "item2.txt", "item10.TXT"]);
    }

    #[test]
    fn packed_fallback_reconciles_and_cancel_preserves_existing_rows() {
        let (_sample, mut catalog, root, pool) = fixture();
        let root_entry = catalog.entry(root).unwrap();
        let mut row = fixture_entry(&root_entry.file, OsStr::new("item2.txt"), 900, 32);
        let (stage, _) = staged(&pool, root_entry.clone(), root, &[row.clone()]);
        catalog.apply_scan(root, stage, &Cancel::default()).unwrap();
        let id = catalog.db.query_row("SELECT id FROM node WHERE parent=?", [root.0],
            |r| r.get::<_, i64>(0)).unwrap();
        row.size += 1;
        let (stage, _) = staged(&pool, root_entry.clone(), root, &[row.clone()]);
        catalog.apply_scan(root, stage, &Cancel::default()).unwrap();
        assert_eq!(catalog.entry(RowId(id)).unwrap(), row);
        let (stage, transient) = staged(&pool, root_entry, root, &[]);
        let cancel = Cancel::default();
        let token = cancel.clone();
        let (entered, mut release) = crate::commit_test_gate::install(
            &stage.entry.file.path, crate::commit_test_gate::Point::BeforeCommit,
        );
        let task = std::thread::spawn(move || {
            let result = catalog.apply_scan(root, stage, &token);
            (catalog, result)
        });
        assert!(entered.recv_timeout(std::time::Duration::from_secs(5)).unwrap().in_transaction);
        cancel.cancel();
        release.release();
        let (catalog, outcome) = task.join().unwrap();
        assert!(outcome.is_err());
        assert_eq!(catalog.entry(RowId(id)).unwrap(), row);
        assert!(!transient.exists());
        assert_eq!(catalog.db.query_row(
            "SELECT count(*) FROM sqlite_temp_schema WHERE type='trigger' AND name='size_insert'",
            [], |r| r.get::<_, i64>(0),
        ).unwrap(), 1);
    }

    #[test]
    fn exact_refresh_skips_copy_but_repeated_name_cannot_hide_a_missing_row() {
        let (_sample, mut catalog, root, pool) = fixture();
        let owner = catalog.entry(root).unwrap();
        let a = fixture_entry(&owner.file, OsStr::new("甲.md"), 900, 32);
        // Two hard-link names can refer to the same file.
        let b = fixture_entry(&owner.file, OsStr::new("乙.md"), 900, 32);
        let fresh = |rows: &[Entry]| staged(&pool, owner.clone(), root, rows);
        let (initial, _) = fresh(&[a.clone(), b.clone()]);
        catalog.apply_scan(root, initial, &Cancel::default()).unwrap();
        catalog.db.execute_batch(
            "CREATE TEMP TRIGGER forbid_copy BEFORE INSERT ON stage
             BEGIN SELECT RAISE(ABORT, 'must not materialize an equal snapshot'); END;"
        ).unwrap();
        let (same, path) = fresh(&[b.clone(), a.clone()]);
        assert!(!catalog.apply_scan(root, same, &Cancel::default()).unwrap());
        assert!(!path.exists());
        catalog.db.execute_batch("DROP TRIGGER forbid_copy").unwrap();
        let (duplicate, path) = fresh(&[a.clone(), a]);
        assert!(catalog.apply_scan(root, duplicate, &Cancel::default()).is_err());
        assert!(!path.exists());
        let remaining: i64 = catalog.db.query_row(
            "SELECT count(DISTINCT base) FROM node WHERE parent=? AND available=1",
            [root.0], |r| r.get(0),
        ).unwrap();
        assert_eq!(remaining, 2);
        let (deleted, _) = fresh(&[b]);
        assert!(catalog.apply_scan(root, deleted, &Cancel::default()).unwrap());
    }

    #[test]
    fn identical_rescan_keeps_order_but_recomputes_selection_and_anchor() {
        let (_sample, mut c, root, pool) = fixture();
        let owner = c.entry(root).unwrap();
        let entries = (0..401).map(|i| fixture_entry(&owner.file,
            OsStr::new(&format!("试题{i}.md")), i+800, 32)).collect::<Vec<_>>();
        let fresh = || staged(&pool, owner.clone(), root, &entries).0;
        let options = ViewOptions::default();
        c.apply_scan(root, fresh(), &Cancel::default()).unwrap();
        let before = c.project(231, &options, None, 0).unwrap();
        assert_eq!(before.0, entries.len());
        let old = visible_names(&c);
        let anchor = c.row_at(231, 261).unwrap();
        c.db.execute_batch("CREATE TEMP TRIGGER forbid_rebuild BEFORE DELETE ON visible
            BEGIN SELECT RAISE(ABORT,'tried to rewrite a confirmed view'); END;").unwrap();
        for _ in 0..3 {
            c.apply_scan(root, fresh(), &Cancel::default()).unwrap();
            c.select(231, fm_contracts::SelectionCommand::One { row:anchor, toggle:false }).unwrap();
            assert_eq!(c.project(231, &options, Some(anchor), 1).unwrap(), (401,401,1,261));
            assert_eq!(visible_names(&c), old);
        }
        c.db.execute_batch("DROP TRIGGER forbid_rebuild").unwrap();
        c.apply_scan(root, fresh(), &Cancel::default()).unwrap();
        c.db.execute("DELETE FROM visible WHERE panel=231",[]).unwrap();
        c.project(231, &options, None, 0).unwrap();
        assert_eq!(visible_names(&c), old);

        c.apply_scan(root, fresh(), &Cancel::default()).unwrap();
        c.project(231, &ViewOptions { descending:true, ..options.clone() }, None, 0).unwrap();
        assert_eq!(visible_names(&c), old.iter().rev().cloned().collect::<Vec<_>>());
        c.project(231, &options, None, 0).unwrap();
        c.apply_scan(root, fresh(), &Cancel::default()).unwrap();
        let mut updated = entries.clone();
        updated.remove(2);
        updated[0] = fixture_entry(&owner.file, OsStr::new("新名称.png"), 800, 32);
        updated.push(fixture_entry(&owner.file, OsStr::new("新文件.pdf"), 3000, 32));
        c.apply_scan(root, staged(&pool, owner, root, &updated).0, &Cancel::default()).unwrap();
        c.project(231, &options, None, 0).unwrap();
        let new = visible_names(&c);
        assert_eq!(new.len(), 401);
        for name in ["新名称.png","新文件.pdf"] { assert!(new.iter().any(|s| s==name)); }
        for name in ["试题0.md","试题2.md"] { assert!(!new.iter().any(|s| s==name)); }
    }

    #[test]
    fn scoped_query_pages_keep_totals_and_discard_stale_extension_results() {
        let (_sample, mut c, root, pool) = fixture();
        let owner = c.entry(root).unwrap();
        let entries = (0..845).map(|i| {
            let ext=if i%2==0 {"md"}else{"pdf"};
            fixture_entry(&owner.file,OsStr::new(&format!("试卷{i}.{ext}")), i+810, 32)
        }).collect::<Vec<_>>();
        let fresh = || staged(&pool,owner.clone(),root,&entries).0;
        c.apply_scan(root, fresh(), &Cancel::default()).unwrap();
        let mut v=ViewOptions { query:Some("试卷".into()), query_subtree:true, ..Default::default() };
        v.search=Some(fm_contracts::SearchSnapshot::default());
        for (ext,offset,total) in [("md", 0,423_usize),("md",200,423),("pdf",200,422),("pdf",400,422),
            ("docx",0,0),("md",423,423),("md",1200,423),("md",0,423)] {
            v.search.as_mut().unwrap().conditions.extensions=ext.into();
            v.query_offset=offset;
            let (count,n,_,_)=c.project(231,&v,None,0).unwrap();
            assert_eq!(n,total);
            let expected=(0..845).filter(|i|i%2==if ext=="md" {0} else {1})
                .take(total).skip(offset).take(fm_contracts::MAX_PAGE)
                .map(|i|format!("试卷{i}.{ext}")).collect::<Vec<_>>();
            assert_eq!(count,expected.len());
            assert_eq!(visible_names(&c),expected);
            c.apply_scan(root, fresh(), &Cancel::default()).unwrap();
        }
    }

    #[test]
    fn failed_first_import_rolls_back_rows_and_restores_size_insert_trigger() {
        let (_sample, mut catalog, root, pool) = fixture();
        let root_entry = catalog.entry(root).unwrap();
        let row = fixture_entry(&root_entry.file, OsStr::new("duplicate.txt"), 900, 32);
        let (bad_stage, transient) = staged(&pool, root_entry.clone(), root, &[row.clone(), row.clone()]);
        assert!(catalog.apply_scan(root, bad_stage, &Cancel::default()).is_err());
        assert!(!transient.exists());
        let count: i64 = catalog.db.query_row("SELECT count(*) FROM node WHERE parent=?", [root.0],
            |row| row.get(0)).unwrap();
        assert_eq!(count, 0);
        let trigger: i64 = catalog.db.query_row(
            "SELECT count(*) FROM sqlite_temp_schema WHERE type='trigger' AND name='size_insert'",
            [], |row| row.get(0),
        ).unwrap();
        assert_eq!(trigger, 1);

        let (retry, _) = staged(&pool, root_entry, root, &[row]);
        assert!(catalog.apply_scan(root, retry, &Cancel::default()).unwrap());
    }
}
