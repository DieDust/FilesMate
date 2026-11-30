//! Isolated compact namespace storage slice, NOT the FilesMate production backend.
//! No filesystem access, permissions, USN parsing, query-language interpretation,
//! migration, or live database deletion. An integrator must retain production gates.
use rusqlite::{OptionalExtension, TransactionBehavior, params};
#[cfg(not(feature="guarded"))]
use rusqlite::{Connection, OpenFlags};
#[cfg(feature="guarded")]
use fm_guarded_sql::Connection;
mod transaction;
use transaction::run;
#[cfg(feature="guarded")]
pub use transaction::{TransactionFailure, TransactionEnd, TransactionPhase};
use std::{collections::HashSet, fmt, path::Path};

const APP_ID: i64 = 1179472723;
const MAX_DEPTH: usize = 4096;
const MAX_PATH_UNITS: usize = 32767;
const MAX_DISPLAY_BYTES: usize = 131068;
const MAX_FAILURE_BYTES: usize = 16384;
const MAX_PAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_PAGE: usize = 256;
const MAX_SCAN: usize = 8192;
pub const SCHEMA: &str = include_str!("schema.sql");
pub const SETTINGS: &str = "PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA busy_timeout=1000; PRAGMA cache_size=-8192; PRAGMA temp_store=FILE;";
pub const GUARDED: bool = cfg!(feature="guarded");
pub const TEMP_SCHEMA: &str = "CREATE TEMP TABLE gc(object INTEGER PRIMARY KEY);";
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Sql(rusqlite::Error),
    #[cfg(feature="guarded")]
    Transaction(Box<TransactionFailure>),
    Io(std::io::Error),
    Invalid(&'static str),
    /// Cooperative read cancellation; Some preserves native SQLITE_INTERRUPT.
    Cancelled(Option<rusqlite::Error>),
    Conflict,
    NotFound,
}
impl Error {
    pub fn is_cancelled(&self)->bool {
        match self {
            Self::Cancelled(_)=>true,
            #[cfg(feature="guarded")]
            Self::Transaction(f)=>f.phase==TransactionPhase::Body && f.end==TransactionEnd::RolledBack && f.primary.is_cancelled(),
            _=>false,
        }
    }
    /// Unknown native outcomes and unclassified I/O errors require closing.
    pub fn must_close(&self) -> bool {
        match self {
            Self::Sql(_) | Self::Io(_) => true,
            #[cfg(feature="guarded")]
            Self::Transaction(f) => f.end == TransactionEnd::Unknown,
            _ => false,
        }
    }
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sql(e)
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verification {
    HandleVerified,
    DirectorySnapshot,
    Failed(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub modified: u64,
    pub created: Option<u64>,
    pub accessed: Option<u64>,
    pub attributes: Option<u32>,
}
impl Metadata {
    fn traversable(&self) -> bool {
        self.is_dir && !self.is_link && self.attributes.unwrap_or(0) & 0x400 == 0
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub store_identity: [u8; 16],
    pub root: i64,
    pub epoch: i64,
    pub journal: u64,
    pub next_usn: i64,
    pub revision: i64,
}
#[derive(Clone, Debug)]
pub struct Root {
    pub id: i64,
    pub root_location: i64,
    pub anchor: Vec<u16>,
    pub volume: u64,
    pub file_id: [u8; 16],
    pub epoch: i64,
    pub journal: u64,
    pub next_usn: i64,
    pub metadata: Metadata,
    pub verification: Verification,
}
#[derive(Clone, Debug)]
pub struct EntryInput {
    pub location: i64,
    pub parent: i64,
    pub name: Vec<u16>,
    pub display_name: String,
    pub file_id: [u8; 16],
    pub metadata: Metadata,
    pub verification: Verification,
}
#[derive(Clone, Debug)]
pub enum Change {
    Put(EntryInput),
    Move {
        location: i64,
        parent: i64,
        name: Vec<u16>,
        display_name: String,
    },
    Metadata {
        file_id: [u8; 16],
        metadata: Metadata,
    },
    Remove {
        location: i64,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub location: i64,
    pub parent: Option<i64>,
    pub volume: u64,
    pub file_id: [u8; 16],
    pub name: Vec<u16>,
    pub display_name: String,
    pub path: Vec<u16>,
    pub metadata: Metadata,
    pub verification: Verification,
    pub ancestor_hidden: bool,
}
#[derive(Clone, Debug)]
pub enum Scope {
    All,
    Children(i64),
    Subtree(i64),
}
#[derive(Clone, Debug)]
pub struct Page {
    pub token: Token,
    pub entries: Vec<Entry>,
    pub after_id: i64,
    /// True only if this snapshot's entire remaining candidate sequence was consumed.
    pub done: bool,
    pub scanned: usize,
}
/// One SQLite connection. Callers serialize writers; separate readers are supported.
pub struct Store {
    db: Connection,
    session: std::sync::Arc<()>,
    selection_owner: Option<(std::sync::Weak<()>,[u8;16])>,
}
fn pack(s: &[u16]) -> Vec<u8> {
    s.iter().flat_map(|x| x.to_le_bytes()).collect()
}
fn unpack(b: Vec<u8>) -> Result<Vec<u16>> {
    if !b.len().is_multiple_of(2) {
        return Err(Error::Invalid("odd UTF-16 blob"));
    }
    Ok(b.as_chunks::<2>()
        .0
        .iter()
        .map(|p| u16::from_le_bytes([p[0], p[1]]))
        .collect())
}
fn u64blob(n: u64) -> [u8; 8] {
    n.to_be_bytes()
}
fn number(b: Vec<u8>) -> Result<u64> {
    Ok(u64::from_be_bytes(
        b.try_into()
            .map_err(|_| Error::Invalid("invalid u64 blob"))?,
    ))
}
fn optional_number(b: Option<Vec<u8>>) -> Result<Option<u64>> {
    b.map(number).transpose()
}
fn valid_name(n: &[u16]) -> Result<()> {
    if n.is_empty() || n == [46] || n == [46, 46] || n.iter().any(|c| [0, 47, 92].contains(c)) {
        return Err(Error::Invalid("not a single native component"));
    }
    if n.len() > 32767 {
        return Err(Error::Invalid("component exceeds native UTF-16 bound"));
    }
    Ok(())
}
fn valid_payload(display: &str, verification: &Verification) -> Result<()> {
    if display.len() > MAX_DISPLAY_BYTES {
        return Err(Error::Invalid("display name byte budget"));
    }
    if matches!(verification,Verification::Failed(s) if s.len()>MAX_FAILURE_BYTES) {
        return Err(Error::Invalid("verification text byte budget"));
    }
    Ok(())
}
fn entry_bytes(e: &Entry) -> usize {
    e.path.len() * 2
        + e.name.len() * 2
        + e.display_name.len()
        + std::mem::size_of::<Entry>()
        + match &e.verification {
            Verification::Failed(s) => s.len(),
            _ => 0,
        }
}
fn settings(db: &Connection) -> Result<()> {
    db.execute_batch(SETTINGS)?;
    db.execute_batch(TEMP_SCHEMA)?;
    Ok(())
}
impl Store {
    /// Reserves a new path exclusively. Existing files are never overwritten or migrated.
    #[cfg(not(feature="guarded"))]
    pub fn create(path: &Path) -> Result<Self> {
        let reserved = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?;
        drop(reserved);
        let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        settings(&db)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(include_str!("schema.sql"))?;
        tx.commit()?;
        Ok(Self { db, session:Default::default(),selection_owner:None })
    }
    /// Reject incompatible stores before setting WAL or any schema writes.
    #[cfg(not(feature="guarded"))]
    pub fn open(path: &Path) -> Result<Self> {
        let read = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        validate_header(&read)?;
        drop(read);
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        validate_header(&db)?;
        settings(&db)?;
        Ok(Self { db, session:Default::default(),selection_owner:None })
    }
    /// Guarded builds cannot bypass the owned, capacity-admitted opener.
    #[cfg(feature="guarded")]
    pub fn create(_path: &Path) -> Result<Self> {
        Err(Error::Invalid("guarded store requires an admitted owner"))
    }
    #[cfg(feature="guarded")]
    pub fn open(_path: &Path) -> Result<Self> {
        Err(Error::Invalid("guarded store requires an admitted owner"))
    }
    #[cfg(feature="guarded")]
    pub fn create_admitted(mut db: Connection) -> Result<Self> {
        if !db.automatic_growth_ready() || db.path().is_none() {
            return Err(Error::Invalid("persistent native growth admission required"));
        }
        let count:i64=db.query_row("SELECT count(*) FROM sqlite_schema",[],|r|r.get(0))?;
        if count!=0 {return Err(Error::Invalid("new compact store must be empty"));}
        settings(&db)?;
        run(&mut db,true,|tx| {tx.execute_batch(SCHEMA)?;Ok(())})?;
        Ok(Self{db,session:Default::default(),selection_owner:None})
    }
    #[cfg(feature="guarded")]
    pub fn open_admitted(db: Connection) -> Result<Self> {
        Self::open_admitted_inner(db,None)
    }
    /// Retained-owner reopen: compare the original identity before WAL/TEMP setup.
    #[cfg(feature="guarded")]
    pub fn open_admitted_with_identity(db: Connection,expected:[u8;16]) -> Result<Self> {
        Self::open_admitted_inner(db,Some(expected))
    }
    #[cfg(feature="guarded")]
    fn open_admitted_inner(db: Connection,expected:Option<[u8;16]>) -> Result<Self> {
        if !db.automatic_growth_ready() || db.path().is_none() {
            return Err(Error::Invalid("persistent native growth admission required"));
        }
        validate_header(&db)?;
        let store=Self{db,session:Default::default(),selection_owner:None};
        if let Some(id)=expected {if store.identity()?!=id{return Err(Error::Invalid("retained compact store identity changed"));}}
        settings(&store.db)?;
        Ok(store)
    }
    pub fn close(self) -> Result<()> {
        self.db.close().map_err(|(db,e)| {drop(db);Error::Sql(e)})
    }
    pub fn must_close(&self)->bool {
        #[cfg(feature="guarded")] {self.db.must_close()}
        #[cfg(not(feature="guarded"))] {false}
    }
    pub fn memory() -> Result<Self> {
        let db = Connection::open_in_memory()?;
        db.execute_batch("PRAGMA foreign_keys=ON;")?;
        db.execute_batch(TEMP_SCHEMA)?;
        db.execute_batch(include_str!("schema.sql"))?;
        Ok(Self { db, session:Default::default(),selection_owner:None })
    }
    pub fn create_root(&mut self, r: Root) -> Result<Token> {
        validate_root(&r)?;
        run(&mut self.db,true,|tx|create_root_in_tx(tx,&r))
    }
    /// Exact unique persistent identity, available before any root exists.
    pub fn identity(&self) -> Result<[u8;16]> {
        let mut statement=self.db.prepare("SELECT identity,typeof(identity),length(identity) FROM store_identity")?;
        let mut rows=statement.query([])?;
        let row=rows.next()?.ok_or(Error::Invalid("missing store identity"))?;
        let kind:String=row.get(1)?;
        let length:i64=row.get(2)?;
        if kind!="blob" || length!=16 {return Err(Error::Invalid("invalid store identity"));}
        let value:Vec<u8>=row.get(0)?;
        let identity=value.try_into().map_err(|_|Error::Invalid("invalid store identity"))?;
        if rows.next()?.is_some() {return Err(Error::Invalid("multiple store identities"));}
        Ok(identity)
    }
    pub fn token(&self, root: i64) -> Result<Token> {
        token(&self.db, root)
    }
    /// CAS compares journal, epoch, cursor AND revision. next_usn is the actual next
    /// position returned by the journal reader, never a guessed per-record +1.
    /// Stale/replayed batches fail without mutation; replay success is not invented.
    pub fn apply(&mut self, expected: &Token, next_usn: i64, changes: &[Change]) -> Result<Token> {
        if next_usn < expected.next_usn {
            return Err(Error::Invalid("cursor moved backwards"));
        }
        run(&mut self.db, true, |tx| {
        durable::reject_durable_root(tx,expected.root)?;
        if token(&tx, expected.root)? != *expected {
            return Err(Error::Conflict);
        }
        for c in changes {
            match c {
                Change::Put(e) => put_entry(&tx, expected.root, e)?,
                Change::Move {
                    location,
                    parent,
                    name,
                    display_name,
                } => move_entry(&tx, expected.root, *location, *parent, name, display_name)?,
                Change::Metadata { file_id, metadata } => {
                    let old = object(&tx, expected.root, file_id)?.ok_or(Error::NotFound)?;
                    if old.1.is_dir != metadata.is_dir
                        || old.1.is_link != metadata.is_link
                        || old.1.traversable() != metadata.traversable()
                    {
                        return Err(Error::Invalid("object kind changed; revalidate namespace"));
                    }
                    put_object(&tx, expected.root, file_id, metadata)?;
                }
                Change::Remove { location } => remove_entry(&tx, expected.root, *location)?,
            }
        }
        tx.execute(
            "UPDATE roots SET usn=?,revision=revision+1 WHERE id=?",
            params![next_usn, expected.root],
        )?;
        let next = token(&tx, expected.root)?;
        Ok(next)
        })
    }
    pub fn get(&mut self, expected: &Token, id: i64) -> Result<Entry> {
        run(&mut self.db, false, |tx| {
        durable::reject_durable_root(tx,expected.root)?;
        if token(&tx, expected.root)? != *expected {
            return Err(Error::Conflict);
        }
        let e = project(&tx, expected.root, id)?;
        Ok(e)
        })
    }
    /// Bounded returned-row scan, NOT a global CPU or recursive-CTE work bound.
    /// Predicate receives exact stored display name and raw UTF-16, so integration
    /// can retain AST/Ordinal/regex behavior. Not ranked search or an FTS accelerator.
    /// Only matches get paths. Changed namespaces invalidate old pagination tokens.
    #[allow(clippy::too_many_arguments)] // Explicit experimental paging budgets.
    pub fn page<F: FnMut(&str, &[u16]) -> bool>(
        &mut self,
        expected: &Token,
        scope: Scope,
        after: i64,
        limit: usize,
        scan_budget: usize,
        show_hidden: bool,
        mut predicate: F,
    ) -> Result<Page> {
        if after < 0 || limit == 0 || limit > MAX_PAGE || scan_budget == 0 || scan_budget > MAX_SCAN
        {
            return Err(Error::Invalid("page budget out of bounds"));
        }
        run(&mut self.db,false,|tx|{
            durable::reject_durable_root(tx,expected.root)?;
            page_in_tx(tx,expected,scope,after,limit,scan_budget,show_hidden,&mut predicate)
        })
    }
    pub fn counts(&self, root: i64) -> Result<(i64, i64)> {
        // One SQL statement pins both scalar subqueries to one read snapshot.
        Ok(self.db.query_row("SELECT (SELECT count(*) FROM objects WHERE root=?1),(SELECT count(*) FROM locations WHERE root=?1)",[root],|r|Ok((r.get(0)?,r.get(1)?)))?)
    }
    pub fn check(&self) -> Result<()> {
        let answer: String = self.db.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        if answer != "ok" {
            return Err(Error::Invalid("SQLite quick_check failed"));
        }
        let mut f = self.db.prepare("PRAGMA foreign_key_check")?;
        if f.query([])?.next()?.is_some() {
            return Err(Error::Invalid("foreign key violation"));
        }
        Ok(())
    }
    pub fn changed_rows_since_open(&self) -> u64 {
        self.db.total_changes()
    }
    pub fn checkpoint(&self) -> Result<()> {
        let busy: i64 = self
            .db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        if busy != 0 {
            return Err(Error::Invalid("checkpoint busy; WAL retained"));
        }
        Ok(())
    }
}
fn validate_header(db: &Connection) -> Result<()> {
    if db.query_row("PRAGMA application_id", [], |r| r.get::<_, i64>(0))? != APP_ID
        || db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? != 6
    {
        return Err(Error::Invalid("unsupported store; retained unchanged"));
    }
    let (identities,valid):(i64,i64)=db.query_row("SELECT count(*),COALESCE(sum(CASE WHEN typeof(identity)='blob' AND length(identity)=16 THEN 1 ELSE 0 END),0) FROM store_identity",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
    if identities != 1 || valid != 1 {
        return Err(Error::Invalid(
            "incomplete store identity; retained unchanged",
        ));
    }
    db.prepare(
        "SELECT id,anchor,volume,journal,epoch,usn,revision,root_location FROM roots LIMIT 0",
    )?;
    db.prepare("SELECT id,root,parent,object,name,display_name,verification,failure FROM locations LIMIT 0")?;
    db.prepare("SELECT id,root,file_id,is_dir,is_link,size,modified,created,accessed,attributes FROM objects LIMIT 0")?;
    durable::validate_format(db)?;
    Ok(())
}
fn token(db: &Connection, root: i64) -> Result<Token> {
    let t=db.query_row("SELECT epoch,journal,usn,revision,(SELECT identity FROM store_identity) FROM roots WHERE id=?",[root],|r|Ok((r.get(0)?,r.get::<_,Vec<u8>>(1)?,r.get(2)?,r.get(3)?,r.get::<_,Vec<u8>>(4)?))).optional()?.ok_or(Error::NotFound)?;
    Ok(Token {
        store_identity: t
            .4
            .try_into()
            .map_err(|_| Error::Invalid("invalid store identity"))?,
        root,
        epoch: t.0,
        journal: number(t.1)?,
        next_usn: t.2,
        revision: t.3,
    })
}
fn verification_values(v: &Verification) -> (i64, Option<&str>) {
    match v {
        Verification::HandleVerified => (0, None),
        Verification::DirectorySnapshot => (1, None),
        Verification::Failed(s) => (2, Some(s.as_str())),
    }
}
fn verification(v: i64, f: Option<String>) -> Result<Verification> {
    match (v, f) {
        (0, None) => Ok(Verification::HandleVerified),
        (1, None) => Ok(Verification::DirectorySnapshot),
        (2, Some(s)) => Ok(Verification::Failed(s)),
        _ => Err(Error::Invalid("invalid verification")),
    }
}
fn read_meta(row: &rusqlite::Row<'_>, offset: usize) -> Result<Metadata> {
    Ok(Metadata {
        is_dir: row.get(offset)?,
        is_link: row.get(offset + 1)?,
        size: number(row.get(offset + 2)?)?,
        modified: number(row.get(offset + 3)?)?,
        created: optional_number(row.get(offset + 4)?)?,
        accessed: optional_number(row.get(offset + 5)?)?,
        attributes: row.get(offset + 6)?,
    })
}
fn object(db: &Connection, root: i64, fid: &[u8; 16]) -> Result<Option<(i64, Metadata)>> {
    let mut q=db.prepare("SELECT id,is_dir,is_link,size,modified,created,accessed,attributes FROM objects WHERE root=? AND file_id=?")?;
    let mut rs = q.query(params![root, fid.as_slice()])?;
    match rs.next()? {
        Some(r) => Ok(Some((r.get(0)?, read_meta(r, 1)?))),
        None => Ok(None),
    }
}
fn put_object(db: &Connection, root: i64, fid: &[u8; 16], m: &Metadata) -> Result<i64> {
    db.execute("INSERT INTO objects(root,file_id,is_dir,is_link,size,modified,created,accessed,attributes) VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(root,file_id) DO UPDATE SET is_dir=excluded.is_dir,is_link=excluded.is_link,size=excluded.size,modified=excluded.modified,created=excluded.created,accessed=excluded.accessed,attributes=excluded.attributes WHERE objects.is_dir IS NOT excluded.is_dir OR objects.is_link IS NOT excluded.is_link OR objects.size IS NOT excluded.size OR objects.modified IS NOT excluded.modified OR objects.created IS NOT excluded.created OR objects.accessed IS NOT excluded.accessed OR objects.attributes IS NOT excluded.attributes",params![root,fid.as_slice(),m.is_dir,m.is_link,u64blob(m.size).as_slice(),u64blob(m.modified).as_slice(),m.created.map(u64blob).as_ref().map(|b|b.as_slice()),m.accessed.map(u64blob).as_ref().map(|b|b.as_slice()),m.attributes])?;
    Ok(db.query_row(
        "SELECT id FROM objects WHERE root=? AND file_id=?",
        params![root, fid.as_slice()],
        |r| r.get(0),
    )?)
}
fn require_parent(db: &Connection, root: i64, id: i64) -> Result<()> {
    let m=db.query_row("SELECT o.is_dir,o.is_link,o.attributes FROM locations l JOIN objects o ON o.id=l.object WHERE l.root=? AND l.id=?",params![root,id],|r|Ok((r.get::<_,bool>(0)?,r.get::<_,bool>(1)?,r.get::<_,Option<u32>>(2)?))).optional()?.ok_or(Error::NotFound)?;
    if !m.0 || m.1 || m.2.unwrap_or(0) & 0x400 != 0 {
        return Err(Error::Invalid("parent not an ordinary directory"));
    }
    Ok(())
}
fn root_location(db: &Connection, root: i64) -> Result<i64> {
    Ok(
        db.query_row("SELECT root_location FROM roots WHERE id=?", [root], |r| {
            r.get(0)
        })?,
    )
}
fn put_entry(db: &Connection, root: i64, e: &EntryInput) -> Result<()> {
    valid_name(&e.name)?;
    valid_payload(&e.display_name, &e.verification)?;
    if e.location <= 0 || e.location == root_location(db, root)? {
        return Err(Error::Invalid("invalid/root location"));
    }
    require_parent(db, root, e.parent)?;
    let existing = db
        .query_row(
            "SELECT object,parent FROM locations WHERE root=? AND id=?",
            params![root, e.location],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?)),
        )
        .optional()?;
    if let Some((oid, old)) = object(db, root, &e.file_id)? {
        if old.is_dir != e.metadata.is_dir
            || old.is_link != e.metadata.is_link
            || old.traversable() != e.metadata.traversable()
        {
            return Err(Error::Invalid("object kind changed"));
        }
        if let Some((existing_oid, _)) = existing
            && existing_oid != oid
        {
            return Err(Error::Invalid("occupied location identity changed"));
        }
        if e.metadata.is_dir {
            let others: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM locations WHERE object=? AND id!=?)",
                params![oid, e.location],
                |r| r.get(0),
            )?;
            if others {
                return Err(Error::Invalid("directory aliases require reconciliation"));
            }
        }
    } else if existing.is_some() {
        return Err(Error::Invalid("occupied location identity changed"));
    }
    check_move(db, root, e.location, e.parent, &e.name)?;
    let oid = put_object(db, root, &e.file_id, &e.metadata)?;
    let (v, f) = verification_values(&e.verification);
    db.execute("INSERT INTO locations(id,root,parent,object,name,display_name,verification,failure) VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET parent=excluded.parent,name=excluded.name,display_name=excluded.display_name,verification=excluded.verification,failure=excluded.failure WHERE locations.root=excluded.root AND locations.object=excluded.object AND (locations.parent IS NOT excluded.parent OR locations.name IS NOT excluded.name OR locations.display_name IS NOT excluded.display_name OR locations.verification IS NOT excluded.verification OR locations.failure IS NOT excluded.failure)",params![e.location,root,e.parent,oid,pack(&e.name),e.display_name,v,f])?;
    let actual: i64 = db.query_row("SELECT root FROM locations WHERE id=?", [e.location], |r| {
        r.get(0)
    })?;
    if actual != root {
        return Err(Error::Invalid("location id belongs to another root"));
    }
    Ok(())
}
fn check_move(db: &Connection, root: i64, id: i64, parent: i64, name: &[u16]) -> Result<()> {
    if id == root_location(db, root)? {
        return Err(Error::Invalid("root relocation requires rebuild"));
    }
    let existing: Option<(Option<i64>, i64)> = db
        .query_row(
            "SELECT parent,length(name)/2 FROM locations WHERE root=? AND id=?",
            params![root, id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if matches!(existing,Some((Some(old_parent),old_units)) if old_parent==parent && name.len()<=old_units as usize)
    {
        return Ok(());
    }
    let mut cursor = Some(parent);
    let mut seen = HashSet::new();
    while let Some(p) = cursor {
        if p == id || !seen.insert(p) {
            return Err(Error::Invalid("namespace cycle"));
        }
        if seen.len() >= MAX_DEPTH {
            return Err(Error::Invalid("namespace depth bound"));
        }
        cursor = db
            .query_row(
                "SELECT parent FROM locations WHERE root=? AND id=?",
                params![root, p],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
    }
    // A parent's new depth alone is insufficient: preserve room for descendants.
    // This reads the moved subtree but does not rewrite any descendant row.
    let (height, suffix_units):(i64,i64) = db.query_row(
        "WITH RECURSIVE d(id,depth,units) AS (SELECT id,1,0 FROM locations WHERE root=?1 AND id=?2 UNION ALL SELECT l.id,d.depth+1,d.units+1+length(l.name)/2 FROM d CROSS JOIN locations l ON l.parent=d.id WHERE l.root=?1 AND d.depth<=?3) SELECT COALESCE(MAX(depth),1),COALESCE(MAX(units),0) FROM d",
        params![root,id,MAX_DEPTH as i64], |r|Ok((r.get(0)?,r.get(1)?)))?;
    if seen.len().saturating_add(height as usize) > MAX_DEPTH {
        return Err(Error::Invalid("subtree exceeds namespace depth bound"));
    }
    let parent_path = project(db, root, parent)?.path;
    let separator = usize::from(parent_path.last() != Some(&92));
    if parent_path.len() + separator + name.len() + suffix_units as usize > MAX_PATH_UNITS {
        return Err(Error::Invalid("subtree exceeds UTF-16 path budget"));
    }
    Ok(())
}
fn move_entry(
    db: &Connection,
    root: i64,
    id: i64,
    parent: i64,
    name: &[u16],
    display: &str,
) -> Result<()> {
    valid_name(name)?;
    valid_payload(display, &Verification::DirectorySnapshot)?;
    require_parent(db, root, parent)?;
    check_move(db, root, id, parent, name)?;
    if db.execute(
        "UPDATE locations SET parent=?,name=?,display_name=? WHERE root=? AND id=?",
        params![parent, pack(name), display, root, id],
    )? != 1
    {
        return Err(Error::NotFound);
    }
    Ok(())
}
fn remove_entry(db: &Connection, root: i64, id: i64) -> Result<()> {
    if id == root_location(db, root)? {
        return Err(Error::Invalid("root removal requires rebuild"));
    }
    // Limit orphan work to objects in this removed subtree, not the entire index.
    db.execute("DELETE FROM temp.gc", [])?;
    db.execute("WITH RECURSIVE d(id) AS (SELECT id FROM locations WHERE root=?1 AND id=?2 UNION ALL SELECT l.id FROM d CROSS JOIN locations l ON l.parent=d.id WHERE l.root=?1) INSERT OR IGNORE INTO temp.gc SELECT object FROM locations WHERE root=?1 AND id IN(SELECT id FROM d)",params![root,id])?;
    let n=db.execute("WITH RECURSIVE d(id) AS (SELECT id FROM locations WHERE root=?1 AND id=?2 UNION ALL SELECT l.id FROM d CROSS JOIN locations l ON l.parent=d.id WHERE l.root=?1) DELETE FROM locations WHERE root=?1 AND id IN(SELECT id FROM d)",params![root,id])?;
    if n == 0 {
        return Err(Error::NotFound);
    }
    db.execute("DELETE FROM objects WHERE id IN(SELECT object FROM temp.gc) AND NOT EXISTS(SELECT 1 FROM locations WHERE locations.object=objects.id)",[])?;
    db.execute("DELETE FROM temp.gc", [])?;
    Ok(())
}

fn project(db: &Connection, root: i64, id: i64) -> Result<Entry> {
    project_checked(db,root,id,&||Ok(()))
}
fn project_checked(db:&Connection,root:i64,id:i64,check:&dyn Fn()->Result<()>)->Result<Entry>{
    check()?;
    let mut q=db.prepare("SELECT l.parent,l.name,l.display_name,l.verification,l.failure,o.file_id,o.is_dir,o.is_link,o.size,o.modified,o.created,o.accessed,o.attributes,length(l.name),length(CAST(l.display_name AS BLOB)),COALESCE(length(CAST(l.failure AS BLOB)),0) FROM locations l JOIN objects o ON l.object=o.id WHERE l.root=? AND l.id=?")?;
    let mut rows = q.query(params![root, id])?;
    let row = rows.next()?.ok_or(Error::NotFound)?;
    let raw_bytes: i64 = row.get(13)?;
    let display_bytes: i64 = row.get(14)?;
    let failure_bytes: i64 = row.get(15)?;
    if !(0..=(MAX_PATH_UNITS * 2) as i64).contains(&raw_bytes)
        || !(0..=MAX_DISPLAY_BYTES as i64).contains(&display_bytes)
        || !(0..=MAX_FAILURE_BYTES as i64).contains(&failure_bytes)
    {
        return Err(Error::Invalid("stored entry byte budget"));
    }
    let parent: Option<i64> = row.get(0)?;
    let name = unpack(row.get(1)?)?;
    let mut e = Entry {
        location: id,
        parent,
        volume: 0,
        file_id: row
            .get::<_, Vec<u8>>(5)?
            .try_into()
            .map_err(|_| Error::Invalid("bad file id"))?,
        name: name.clone(),
        display_name: row.get(2)?,
        path: Vec::new(),
        metadata: read_meta(row, 6)?,
        verification: verification(row.get(3)?, row.get(4)?)?,
        ancestor_hidden: false,
    };
    drop(rows);
    drop(q);
    let anchor_bytes: i64 =
        db.query_row("SELECT length(anchor) FROM roots WHERE id=?", [root], |r| {
            r.get(0)
        })?;
    if !(1..=(MAX_PATH_UNITS * 2) as i64).contains(&anchor_bytes) {
        return Err(Error::Invalid("stored anchor byte budget"));
    }
    let (anchor, volume, root_id): (Vec<u8>, Vec<u8>, i64) = db.query_row(
        "SELECT anchor,volume,root_location FROM roots WHERE id=?",
        [root],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    e.volume = number(volume)?;
    let mut piece_units = name.len();
    let mut pieces = vec![name];
    let mut seen = HashSet::from([id]);
    let mut cursor = parent;
    let mut terminal = id;
    while let Some(p) = cursor {
        check()?;
        if !seen.insert(p) || seen.len() > MAX_DEPTH {
            return Err(Error::Invalid("invalid namespace ancestry"));
        }
        let name_bytes: i64 = db.query_row(
            "SELECT length(name) FROM locations WHERE root=? AND id=?",
            params![root, p],
            |r| r.get(0),
        )?;
        if !(0..=(MAX_PATH_UNITS * 2) as i64).contains(&name_bytes)
            || piece_units.saturating_add(name_bytes as usize / 2) > MAX_PATH_UNITS
        {
            return Err(Error::Invalid("ancestry byte budget"));
        }
        piece_units += name_bytes as usize / 2;
        let (parent,name,attr):(Option<i64>,Vec<u8>,Option<u32>)=db.query_row("SELECT l.parent,l.name,o.attributes FROM locations l JOIN objects o ON o.id=l.object WHERE l.root=? AND l.id=?",params![root,p],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?.ok_or(Error::NotFound)?;
        e.ancestor_hidden |= attr.unwrap_or(0) & 2 != 0;
        pieces.push(unpack(name)?);
        terminal = p;
        cursor = parent;
    }
    if terminal != root_id {
        return Err(Error::Invalid("detached namespace"));
    }
    e.path = unpack(anchor)?;
    if e.path.len() > MAX_PATH_UNITS {
        return Err(Error::Invalid("anchor path budget"));
    }
    for part in pieces.into_iter().rev().filter(|p| !p.is_empty()) {
        let separator = usize::from(e.path.last() != Some(&92));
        if e.path.len() + separator + part.len() > MAX_PATH_UNITS {
            return Err(Error::Invalid("path projection byte budget"));
        }
        if separator != 0 {
            e.path.push(92)
        }
        e.path.extend(part);
    }
    Ok(e)
}

#[cfg(all(test,not(feature="guarded")))]
mod plan_tests {
    use super::*;
    #[test]
    fn recursive_subtree_plan_is_parent_index_driven_and_linear() {
        for n in [1000, 10000] {
            let s = Store::memory().unwrap();
            s.db.execute_batch("INSERT INTO roots VALUES(1,X'43003A005C00',zeroblob(8),zeroblob(8),0,1,0,1); INSERT INTO objects VALUES(1,1,zeroblob(16),1,0,zeroblob(8),zeroblob(8),NULL,NULL,16); INSERT INTO locations VALUES(1,1,NULL,1,X'','',1,NULL);").unwrap();
            s.db.execute("WITH RECURSIVE seq(n) AS (VALUES(2) UNION ALL SELECT n+1 FROM seq WHERE n<?) INSERT INTO objects SELECT n,1,CAST(printf('%016x',n) AS BLOB),0,0,zeroblob(8),zeroblob(8),NULL,NULL,32 FROM seq",[n+1]).unwrap();
            s.db.execute("INSERT INTO locations SELECT id,1,1,id,CAST(printf('%016x',id) AS BLOB),printf('%d',id),1,NULL FROM objects WHERE id>1",[]).unwrap();
            let sql = "WITH RECURSIVE d(id) AS (SELECT id FROM locations WHERE root=?1 AND parent=?2 UNION ALL SELECT l.id FROM d CROSS JOIN locations l ON l.parent=d.id WHERE l.root=?1) SELECT count(*) FROM d";
            let mut statement = s.db.prepare(sql).unwrap();
            let count: i64 = statement.query_row(params![1, 1], |r| r.get(0)).unwrap();
            assert_eq!(count, n);
            let steps = statement.get_status(rusqlite::StatementStatus::VmStep);
            assert!(
                steps < 100 * n as i32 + 1000,
                "{n} entries used {steps} VM steps"
            );
            let mut explain = s.db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let plan = explain
                .query_map(params![1, 1], |r| r.get::<_, String>(3))
                .unwrap()
                .collect::<std::result::Result<Vec<_>, _>>()
                .unwrap();
            assert!(
                plan.iter().any(|p| p.contains("root=? AND parent=?")),
                "{plan:?}"
            );
            println!(
                "bundled SQLite {}: entries={n}, recursive_vm_steps={steps}, plan={plan:?}",
                rusqlite::version()
            );
        }
    }
}

mod snapshot_ingest;
pub use snapshot_ingest::SnapshotEntry;

#[cfg(all(test,feature="guarded"))]
mod guarded_tests;

pub mod durable;
pub use durable::{Namespace,GenerationToken,PublishedToken,DurableState};
pub use durable::journal as durable_journal;
pub use durable_journal::{NativeVolumeBinding,JournalSeed,PublishedJournalToken,JournalWriteToken,MetadataRefresh,JournalAdvance,JournalLocation};

fn validate_root(r:&Root)->Result<()> {
        if r.id <= 0
            || r.root_location <= 0
            || r.epoch <= 0
            || r.next_usn < 0
            || r.anchor.is_empty()
            || r.anchor.len() > MAX_PATH_UNITS
            || r.anchor.contains(&0)
            || !r.metadata.traversable()
        {
            return Err(Error::Invalid("invalid root"));
        }
        valid_payload("", &r.verification)?;
    Ok(())
}

fn create_root_in_tx(tx:&Connection,r:&Root)->Result<Token> {
        tx.execute("INSERT INTO roots(id,root_location,anchor,volume,epoch,journal,usn) VALUES(?,?,?,?,?,?,?)",params![r.id,r.root_location,pack(&r.anchor),u64blob(r.volume).as_slice(),r.epoch,u64blob(r.journal).as_slice(),r.next_usn])?;
        let oid = put_object(&tx, r.id, &r.file_id, &r.metadata)?;
        let (v, f) = verification_values(&r.verification);
        tx.execute("INSERT INTO locations(id,root,parent,object,name,display_name,verification,failure) VALUES(?,?,NULL,?,X'','',?,?)",params![r.root_location,r.id,oid,v,f])?;
        token(tx,r.id)

}

#[allow(clippy::too_many_arguments)]
fn page_in_tx<F:FnMut(&str,&[u16])->bool>(tx:&Connection,expected:&Token,scope:Scope,after:i64,limit:usize,scan_budget:usize,show_hidden:bool,predicate:&mut F)->Result<Page>{
    if after<0||limit==0||limit>MAX_PAGE||scan_budget==0||scan_budget>MAX_SCAN{return Err(Error::Invalid("page budget out of bounds"));}
        if token(&tx, expected.root)? != *expected {
            return Err(Error::Conflict);
        }
        let (where_sql, scope_id) = match scope {
            Scope::All => ("l.parent IS NOT NULL".to_string(), 0),
            Scope::Children(id) => {
                require_parent(&tx, expected.root, id)?;
                ("l.parent=?3".to_string(), id)
            }
            Scope::Subtree(id) => {
                require_parent(&tx, expected.root, id)?;
                ("l.id IN (WITH RECURSIVE d(id) AS (SELECT id FROM locations WHERE root=?1 AND parent=?3 UNION ALL SELECT l2.id FROM d CROSS JOIN locations l2 ON l2.parent=d.id WHERE l2.root=?1) SELECT id FROM d)".to_string(),id)
            }
        };
        let sql = format!(
            "SELECT l.id,l.name,l.display_name,length(l.name),length(CAST(l.display_name AS BLOB)) FROM locations l WHERE l.root=?1 AND l.id>?2 AND {where_sql} AND ?3=?3 ORDER BY l.id LIMIT ?4"
        );
        let mut entries = Vec::new();
        let mut projected_bytes = 0;
        let mut after_id = after;
        let mut scanned = 0;
        let mut done = true;
        'chunks: loop {
            // Materialize only a bounded chunk, then release the active stream.
            // The same explicit read transaction pins all chunks and projections.
            let requested = 32usize.min(scan_budget.saturating_sub(scanned)+1);
            let mut q=tx.prepare(&sql)?;
            let mut rows=q.query(params![expected.root,after_id,scope_id,requested as i64])?;
            let mut candidates=Vec::new();
            let mut buffered=0usize;
            let mut exhausted=false;
            let mut byte_limited=false;
            loop {
                let Some(row)=rows.next()? else {exhausted=true;break;};
                let raw_bytes:i64=row.get(3)?;
                let display_bytes:i64=row.get(4)?;
                if !(0..=(MAX_PATH_UNITS*2) as i64).contains(&raw_bytes)
                    || !(0..=MAX_DISPLAY_BYTES as i64).contains(&display_bytes) {
                    return Err(Error::Invalid("stored name byte budget"));
                }
                let bytes=raw_bytes as usize+display_bytes as usize+64;
                if buffered+bytes>512*1024 && !candidates.is_empty() {byte_limited=true;break;}
                buffered+=bytes;
                candidates.push((row.get::<_,i64>(0)?,unpack(row.get(1)?)?,row.get::<_,String>(2)?));
            }
            drop(rows);drop(q);
            let count=candidates.len();
            for (id,name,display) in candidates {
                if scanned==scan_budget || entries.len()==limit {done=false;break 'chunks;}
                scanned+=1;
                let previous_after=after_id;
                after_id=id;
                if predicate(&display,&name) {
                    let entry=project(tx,expected.root,id)?;
                    if show_hidden || (!entry.ancestor_hidden && entry.metadata.attributes.unwrap_or(0)&2==0) {
                        let bytes=entry_bytes(&entry);
                        if projected_bytes+bytes>MAX_PAGE_BYTES {
                            if entries.is_empty() {return Err(Error::Invalid("single projection exceeds page byte budget"));}
                            after_id=previous_after;done=false;break 'chunks;
                        }
                        projected_bytes+=bytes;entries.push(entry);
                    }
                }
            }
            // Reaching a SQL LIMIT is not global exhaustion; fetch a peek chunk.
            if exhausted && !byte_limited && count<requested {break;}
        }
        Ok(Page {
            token: expected.clone(),
            entries,
            after_id,
            done,
            scanned,
        })

}

#[cfg(feature="fault-injection")]
pub mod fault_injection;

#[cfg(test)]
mod durable_tests;

pub mod sorted_query;

pub mod selection;
