//! Private, disposable directory catalog. Only bounded pages leave this module.
pub use projection_reuse::PendingTargetValidity;
use fm_contracts::*;
#[path="catalog_alphabet_jump.rs"] mod alphabet_jump;
#[path = "catalog_comparison.rs"] mod comparison;
#[path = "catalog_tree_lines.rs"] mod tree_lines;
#[path="metadata_reads.rs"]
mod metadata_reads;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    cmp::Ordering,
    path::{Path, PathBuf},
};
#[path="snapshot_scan.rs"] mod snapshot_scan;
#[path = "snapshot_stage_row.rs"] mod snapshot_stage_row;
#[path="inline_scan231.rs"]mod inline_scan231;
#[cfg(windows)]
#[path="packed_native_scan.rs"]mod packed_native_scan;
#[cfg(test)]#[path="inline231_tests.rs"]mod inline231_tests;
#[cfg(test)]#[path="inline232_owner_tests.rs"]mod inline232_owner_tests;
#[path="navigation_cache_policy.rs"] mod navigation_cache_policy;
#[cfg(test)] #[path="open_tree_source_tests.rs"] mod open_tree_source_tests;
#[path="navigation_cache.rs"] mod navigation_cache;
#[path="foreground_retirement.rs"] mod foreground_retirement;
#[cfg(test)] #[path="foreground_retirement_tests.rs"] mod foreground_retirement_tests;
#[cfg(test)]#[path="navigation_cache_tests.rs"]mod navigation_cache_tests;
#[path="catalog_metadata.rs"] mod metadata;
#[path="catalog_diagnostics.rs"] mod diagnostics;
#[path="catalog_pristine229.rs"]mod pristine229;
#[path = "catalog_snapshot_refresh.rs"] mod snapshot_refresh;
#[cfg(test)]#[path="pristine229_tests.rs"]mod pristine229_tests;
#[path="catalog_sort_metadata.rs"] mod sort_metadata;
#[cfg(test)] #[path="sort_metadata_tests.rs"] pub(crate) mod sort_metadata_tests;
#[path="tag_projection.rs"] mod tag_projection;
#[path="projection_control.rs"] pub(crate) mod projection_control;
#[path="projection_reuse.rs"] pub(crate) mod projection_reuse;
#[path="resident_projection.rs"] mod resident_projection;
#[path="expanded_projection.rs"] mod expanded_projection;
#[path="branch_projection.rs"] pub(crate) mod branch_projection;
#[path="folder_size_candidates.rs"] mod folder_size_candidates;
#[cfg(test)] #[path="tree101_projection_tests.rs"] mod tree101_tests;
#[cfg(test)] #[path="nav175_flat_tests.rs"] mod nav175_flat_tests;
#[path="expansion_work.rs"] mod expansion_work;
#[cfg(test)] #[path="contains_tests.rs"] mod contains_tests;
#[cfg(test)] #[path="stage_atomicity_tests.rs"] mod stage_atomicity_tests;
#[cfg(test)] #[path="strict_noop_tests.rs"] mod strict_noop_tests;
#[cfg(test)] #[path="scale_aggregation_tests.rs"] mod scale_aggregation_tests;
#[cfg(test)] #[path="tree_scale_projection_tests.rs"] mod tree_scale_projection_tests;
#[cfg(test)] #[path="projection_reuse_tests.rs"] mod projection_reuse_tests;
pub fn prepare_scan_for_view(entry:Entry,file:PathBuf,cancel:&Cancel,allow_snapshot:bool)->Result<ScanStage> {
    snapshot_scan::prepare(entry,file,cancel,allow_snapshot)
}
pub(crate) fn prepare_scan_pooled(entry:Entry,file:PathBuf,cancel:&Cancel,allow_snapshot:bool,loan:Option<crate::stage_pool::Loan>)->Result<ScanStage>{snapshot_scan::prepare_pooled(entry,file,cancel,allow_snapshot,loan)}
pub(crate) use snapshot_scan::{Progress as ScanProgress, prepare_pooled_with_progress as prepare_scan_pooled_with_progress};
type Result<T> = std::result::Result<T, String>;
const ROW_CHANGED: &str = "n.path IS NOT s.path OR n.name IS NOT s.name
    OR n.key IS NOT s.key OR n.kind IS NOT s.kind OR n.volume IS NOT s.volume
    OR n.object IS NOT s.object OR n.dir IS NOT s.dir OR n.link IS NOT s.link
    OR n.size IS NOT s.size OR n.modified IS NOT s.modified OR n.details IS NOT s.details
    OR n.available IS NOT 1";
/// Internal publication disposition. Real I/O/SQL errors stay in Result::Err.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum ScanPublication {Applied(bool),Cancelled,Superseded}
/// Keep commit disposition even if a post-commit DETACH reports a genuine error.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum FrontierPublication {Separate,AtomicPending,Committed}
impl ScanPublication {pub(crate) fn kind(self)->&'static str {match self{Self::Applied(_)=>"applied",Self::Cancelled=>"cancelled",Self::Superseded=>"superseded"}}}

use crate::read_failure;
#[cfg(test)]
use std::fs;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn state_text(s: &LoadState) -> String {
    serde_json::to_string(s).unwrap()
}
fn state_read(s: String) -> LoadState {
    serde_json::from_str(&s).unwrap_or(LoadState::Failed("cache state invalid".into()))
}
pub(crate) fn raw(path: &Path) -> Vec<u8> {
    let mut bytes = Vec::new();
    encode_path(path, &mut bytes);
    bytes
}

fn relocate_cached_descendants(
    tx: &rusqlite::Transaction<'_>,
    root: RowId,
    old_root: &Path,
    new_root: &Path,
    cancel: &Cancel,
) -> Result<()> {
    let old_prefix = raw(&old_root.join(""));
    let new_prefix = raw(&new_root.join(""));
    let mut lookup = tx.prepare(
        "WITH RECURSIVE descendants(id) AS (
             SELECT id FROM node WHERE parent=?1
             UNION ALL SELECT n.id FROM node n JOIN descendants d ON n.parent=d.id
         ) SELECT id,path FROM node WHERE id IN (SELECT id FROM descendants)",
    ).map_err(err)?;
    let children = lookup.query_map([root.0], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
    }).map_err(err)?.collect::<std::result::Result<Vec<_>, _>>().map_err(err)?;
    let mut update = tx.prepare("UPDATE node SET path=? WHERE id=?").map_err(err)?;
    for (id, old) in children {
        if cancel.is_cancelled() {
            return Err("root relocation cancelled".into());
        }
        let suffix = old.strip_prefix(old_prefix.as_slice()).ok_or("cached descendant outside relocation root")?;
        let mut path = new_prefix.clone();
        path.extend_from_slice(suffix);
        update.execute(params![path, id]).map_err(err)?;
    }
    Ok(())
}
#[cfg(windows)]
fn encode_path(path: &Path, bytes: &mut Vec<u8>) {
    use std::os::windows::ffi::OsStrExt;
    bytes.clear();
    bytes.extend(path.as_os_str().encode_wide().flat_map(u16::to_le_bytes));
}
#[cfg(windows)]
pub(crate) fn path(bytes: Vec<u8>) -> PathBuf {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    PathBuf::from(OsString::from_wide(
        &bytes
            .chunks_exact(2)
            .map(|x| u16::from_le_bytes([x[0], x[1]]))
            .collect::<Vec<_>>(),
    ))
}
#[cfg(not(windows))]
fn encode_path(path: &Path, bytes: &mut Vec<u8>) {
    bytes.clear();
    bytes.extend_from_slice(path.to_string_lossy().as_bytes());
}
#[cfg(not(windows))]
pub(crate) fn path(bytes: Vec<u8>) -> PathBuf {
    String::from_utf8_lossy(&bytes).into_owned().into()
}
/// Natural ordering without integer parsing/overflow, including arbitrarily long digit runs.
pub fn natural(a: &str, b: &str) -> Ordering {
    fn digits(bytes: &[u8]) -> (&[u8], usize) {
        let length = bytes.iter().take_while(|byte| byte.is_ascii_digit()).count();
        let run = &bytes[..length];
        let zeroes = run.iter().take_while(|&&byte| byte == b'0').count();
        (&run[zeroes..], length)
    }

    let (a, b) = (a.as_bytes(), b.as_bytes());
    let shared = a.iter().zip(b).take_while(|(left, right)| left == right).count();
    let (Some(left), Some(right)) = (a.get(shared), b.get(shared)) else {
        return a.len().cmp(&b.len());
    };
    let (left_digit, right_digit) = (left.is_ascii_digit(), right.is_ascii_digit());
    // The first difference can be inside a shared digit run, as in 12a and 123.
    if !(left_digit && right_digit
        || (left_digit || right_digit) && shared > 0 && a[shared - 1].is_ascii_digit())
    {
        return left.cmp(right);
    }
    let start = a[..shared]
        .iter()
        .rposition(|byte| !byte.is_ascii_digit())
        .map_or(0, |index| index + 1);
    let ((left, left_count), (right, right_count)) = (digits(&a[start..]), digits(&b[start..]));
    left.len().cmp(&right.len()).then_with(|| left.cmp(right)).then(left_count.cmp(&right_count))
}
/// Four bounded stages. Complete native membership can use the inline carrier
/// within its row and byte limits. The remaining scans stream to disk stages.
pub struct ScanStage {
    pub entry: Entry,
    file: PathBuf,
    inline:Option<inline_scan231::Payload>,
    #[cfg(windows)]
    packed: Option<packed_native_scan::Stage>,
    terminal: Option<LoadState>,
    unknown: Vec<String>,
    unknown_count: usize,
    // Prevent removal/rename of the directory itself until the stage is consumed.
    _lease: Option<std::fs::File>,
    pub(crate) _pool: Option<crate::stage_pool::Loan>,
    pub(crate) _keep_file: bool,
}
impl Drop for ScanStage {
    fn drop(&mut self) {
        let _timing=fm_contracts::directory_timing::Span::new("stage_discard",&self.entry.file.path);
        if self._keep_file {return;}
        let _ = std::fs::remove_file(&self.file);
        let _ = std::fs::remove_file(self.file.with_extension("sqlite-journal"));
    }
}
pub fn prepare_scan(entry: Entry,file: PathBuf,cancel: &Cancel,observed: impl FnMut()) -> Result<ScanStage> {
    prepare_scan_with_workers(entry,file,cancel,1,observed)
}
pub fn prepare_scan_with_workers(entry: Entry,file: PathBuf,cancel: &Cancel,workers: usize,mut observed: impl FnMut()) -> Result<ScanStage> {
    let mut no_progress = |_: &Entry| {};
    prepare_scan_with_workers_progress(entry,file,cancel,workers,&mut observed,&mut no_progress)
}
pub(crate) fn prepare_scan_with_workers_progress(entry: Entry,file: PathBuf,cancel: &Cancel,workers: usize,observed: &mut dyn FnMut(),progress: &mut dyn FnMut(&Entry)) -> Result<ScanStage> {
    let workers=workers.clamp(1,2);
    let diagnostic=fm_contracts::directory_timing::enabled();
    if diagnostic {fm_contracts::directory_timing::emit("scan_started",&entry.file.path,serde_json::json!({"workers":workers}));}
    let _timing=fm_contracts::directory_timing::Span::new("scan",&entry.file.path);
    let mut stage = ScanStage {
        entry,
        file,
        terminal: None,
        unknown: vec![],
        unknown_count: 0,
        _lease: None,
        _pool: None, _keep_file: false, inline:None,
        #[cfg(windows)]
        packed: None,
    };
    if cancel.is_cancelled() {
        return Err(read_failure::cancelled("scan.before_read",&stage.entry.file.path,"directory read cancelled"));
    }
    if stage.entry.is_link {
        stage.terminal = Some(LoadState::Partial(
            "link/reparse directory not followed; cycle-safe policy".into(),
        ));
        return Ok(stage);
    }
    stage._lease = Some(fm_platform_windows::directory_lease(&stage.entry.file.path)
        .map_err(|e|read_failure::native("scan.directory_lease",&stage.entry.file.path,e))?);
    if fm_platform_windows::identity(stage._lease.as_ref().unwrap())
        .map_err(|e|read_failure::native("scan.lease_identity",&stage.entry.file.path,e))?
        != stage.entry.file.id
    {
        return Err(read_failure::product("scan.lease_identity",&stage.entry.file.path,"directory identity changed before read"));
    }
    let mut iter = std::fs::read_dir(&stage.entry.file.path)
        .map_err(|e|read_failure::native("scan.read_dir",&stage.entry.file.path,e))?;
    let mut db = crate::sqlite_paths::open(&stage.file, rusqlite::OpenFlags::default())
        .map_err(|e|read_failure::product("scan.stage_open",&stage.file,e))?;
    // Private stage/catalog files are discarded on process restart. Keep rollback
    // journaling for runtime atomicity, without durable fsync for disposable data.
    crate::stage_pool::configure_file(&db)?;
    let tx = db.transaction().map_err(err)?;
    // Keep schema and membership in one private, unpublished transaction.
    tx.execute_batch("CREATE TABLE stage(base BLOB PRIMARY KEY,path BLOB,name TEXT,key TEXT,kind TEXT,volume INTEGER,object INTEGER,dir INTEGER,link INTEGER,size INTEGER,modified INTEGER,details TEXT); CREATE TABLE bad(base BLOB PRIMARY KEY,name TEXT,message TEXT);").map_err(err)?;
    let mut unknown = Vec::new();
    let mut unknown_count = 0usize;
    let mut metadata=None;
    let (mut enumerating_ms,mut native_wait_ms,mut inserting_ms,mut count)=(0.,0.,0.,0usize);
    loop {
        let began=std::time::Instant::now();
        let mut batch=Vec::new();
        while batch.len()<if workers>1 {metadata_reads::BATCH}else{1} {
            if cancel.is_cancelled(){return Err(read_failure::cancelled("scan.enumerate",&stage.entry.file.path,"directory read cancelled"));}
            match iter.next() {
                Some(Ok(item))=>batch.push(item),
                Some(Err(error))=>{unknown_count+=1;let message=read_failure::native("scan.enumerate_entry",&stage.entry.file.path,error);if unknown.len()<32 {unknown.push(message);}},
                None=>break,
            }
        }
        if diagnostic {enumerating_ms+=began.elapsed().as_secs_f64()*1000.;}
        if batch.is_empty(){break;}
        let paths=batch.iter().map(|item|item.path()).collect::<Vec<_>>();
        let began=std::time::Instant::now();
        let entries=if workers>1 && (batch.len()==metadata_reads::BATCH || metadata.is_some()) {
            if metadata.is_none(){metadata=Some(metadata_reads::MetadataReads::new(workers,cancel.clone())
                .map_err(|e|read_failure::native("scan.metadata_workers",&stage.entry.file.path,e))?);}
            metadata.as_ref().unwrap().read(&paths)
                .map_err(|e|read_failure::native("scan.metadata_batch",&stage.entry.file.path,e))?
        }else{
            let mut entries=Vec::new();
            for path in &paths {if cancel.is_cancelled(){return Err(read_failure::cancelled("scan.metadata",&stage.entry.file.path,"directory read cancelled"));}entries.push(fm_platform_windows::inspect(path));}
            entries
        };
        if diagnostic {native_wait_ms+=began.elapsed().as_secs_f64()*1000.;}
        let began=std::time::Instant::now();
        for (item,entry) in batch.into_iter().zip(entries) {
            if cancel.is_cancelled(){return Err(read_failure::cancelled("scan.before_insert",&stage.entry.file.path,"directory read cancelled"));}
        let p = item.path();
        let base = raw(Path::new(&item.file_name()));
        let name = item.file_name().to_string_lossy().into_owned();
        let read = entry.map(|e| {
            read_failure::scan_progress();
            progress(&e);
            (
                e.file,
                e.is_dir,
                e.is_link,
                e.size.min(i64::MAX as u64) as i64,
                e.modified_ms as i64,
                serde_json::to_string(&e.details).unwrap(),
            )
        });
        match read {
            Ok((f, dir, link, size, modified, details)) => {
                let kind = if dir {
                    String::new()
                } else {
                    p.extension()
                        .map(|s| s.to_string_lossy().to_lowercase())
                        .unwrap_or_default()
                };
                tx.execute(
                    "INSERT INTO stage VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
                    params![
                        base,
                        raw(&p),
                        name,
                        name.to_lowercase(),
                        kind,
                        f.id.volume as i64,
                        f.id.object as i64,
                        dir,
                        link,
                        size,
                        modified,
                        details
                    ],
                )
                .map_err(err)?;
            }
            Err(e) => {
                tx.execute("INSERT INTO bad VALUES(?,?,?)", params![base, name, read_failure::native("scan.inspect_entry",&p,e)])
                    .map_err(err)?;
            }
        }
        count+=1;
        observed();
        }
        if diagnostic {inserting_ms+=began.elapsed().as_secs_f64()*1000.;}
    }
    drop(metadata); // Join all readers before the scan relinquishes its IO reservation.
    if diagnostic {fm_contracts::directory_timing::emit("scan_loop_complete",&stage.entry.file.path,serde_json::json!({"entries":count,"workers":workers,"enumerating_ms":enumerating_ms,"native_wait_ms":native_wait_ms,"inserting_ms":inserting_ms}));}
    if cancel.is_cancelled() {
        return Err(read_failure::cancelled("scan.before_verify",&stage.entry.file.path,"directory read cancelled"));
    }
    fm_platform_windows::verify(&stage.entry.file)
        .map_err(|e|read_failure::native("scan.verify_root",&stage.entry.file.path,e))?;
    if cancel.is_cancelled() {
        return Err(read_failure::cancelled("scan.before_commit",&stage.entry.file.path,"directory read cancelled"));
    }
    tx.commit().map_err(err)?;
    if diagnostic {fm_contracts::directory_timing::emit("scan_stage_committed",&stage.entry.file.path,serde_json::json!({"entries":count,"workers":workers}));}
    stage.unknown = unknown;
    stage.unknown_count = unknown_count;
    drop(db);
    Ok(stage)
}

const ENTRY_LOOKUP_SQL:&str="SELECT path,name,volume,object,dir,link,size,modified,details FROM node WHERE id=?";

// Compiled query only: each call binds and rereads the full original Entry.
// The Statement borrows the actor Catalog and never leaves this admission pass.
pub(crate) struct AdmissionBindingReader<'conn>{statement:rusqlite::Statement<'conn>}
impl AdmissionBindingReader<'_>{
    fn entry(&mut self,id:RowId)->Result<Entry>{self.statement.query_row([id.0],entry_row).map_err(err)}
    pub(crate) fn matches(&mut self,id:RowId,file:&LocatedFile)->bool{
        self.entry(id).is_ok_and(|entry|entry.file==*file&&entry.is_dir&&!entry.is_link)
    }
}

#[cfg(windows)]
struct FreshNameOrder {
    root: RowId,
    revision: u64,
    data_version: i64,
    count: usize,
    order: packed_native_scan::NameOrder,
}

fn insert_flat_rows(db: &Connection, root: RowId, panel: u64, show_hidden: bool, order: &str) -> rusqlite::Result<usize> {
    db.execute(&format!("INSERT INTO visible SELECT ?2,row_number() OVER(ORDER BY {order})-1,id,0
        FROM node WHERE parent=?1 AND (?3 OR (coalesce(json_extract(details,'$.attributes'),0)&2)=0)"),
        params![root.0, panel as i64, show_hidden])
}

fn insert_flat_rows_filtered(
    db: &Connection,
    root: RowId,
    panel: u64,
    show_hidden: bool,
    patterns: &str,
    order: &str,
) -> rusqlite::Result<usize> {
    db.execute(&format!("INSERT INTO visible SELECT ?2,row_number() OVER(ORDER BY {order})-1,id,0
        FROM node WHERE parent=?1
          AND (?3 OR (coalesce(json_extract(details,'$.attributes'),0)&2)=0)
          AND fm_matches_patterns(dir,key,?4)"),
        params![root.0, panel as i64, show_hidden, patterns])
}

pub struct Catalog {
    pub(crate) native_date_display: bool,
    #[cfg(windows)]
    fresh_name_order: Option<FreshNameOrder>,
    db: Connection,
    projection_reuse: projection_reuse::Reuse,
    folder_sizes: std::cell::RefCell<crate::folder_size_order::Store>,
    tags: std::cell::RefCell<tag_projection::Catalog>,
    navigation_roots: std::cell::RefCell<navigation_cache_policy::Roots>,
    foreground_retirement: std::cell::RefCell<foreground_retirement::State>,
}
impl Catalog {
    pub(crate) fn release_page_cache(&self) -> rusqlite::Result<()> {
        self.db.execute_batch("PRAGMA shrink_memory;")
    }

    pub fn open(file: &Path) -> Result<Self> { Self::open_with_tag_catalog(file, None) }
    pub fn open_with_tag_catalog(file: &Path, tag_root: Option<PathBuf>) -> Result<Self> {
        if tag_root.as_ref().is_some_and(|p| !p.is_absolute()) {
            return Err("Tag catalog root must be absolute".into());
        }
        let db = crate::sqlite_paths::open(file, rusqlite::OpenFlags::default())?;
        db.create_collation("FM_NATURAL", natural).map_err(err)?;
        #[cfg(windows)] packed_native_scan::install(&db).map_err(err)?;
        // Keep the rollback journal between this private cache's small commits.
        // Deleting/recreating it for every discovered directory is costly on Windows.
        // PERSIST retains transaction rollback; cap the retained file at 4 MiB.
        crate::sqlite_paths::configure_private_pages(&db, 512 * 1024 * 1024).map_err(err)?;
        db.execute_batch("PRAGMA foreign_keys=ON;
            PRAGMA cache_size=-8192; PRAGMA temp_store=MEMORY; PRAGMA journal_mode=PERSIST; PRAGMA journal_size_limit=4194304; PRAGMA synchronous=OFF;
            CREATE TABLE IF NOT EXISTS node(id INTEGER PRIMARY KEY AUTOINCREMENT,parent INTEGER REFERENCES node ON DELETE CASCADE,
                path BLOB NOT NULL,base BLOB NOT NULL,name TEXT NOT NULL,key TEXT NOT NULL,kind TEXT NOT NULL,
                volume INTEGER NOT NULL,object INTEGER NOT NULL,dir INTEGER NOT NULL,link INTEGER NOT NULL,
                size INTEGER NOT NULL,modified INTEGER NOT NULL,details TEXT NOT NULL DEFAULT '{}',available INTEGER NOT NULL DEFAULT 1,
                state TEXT NOT NULL,UNIQUE(parent,base));
            CREATE INDEX IF NOT EXISTS node_parent ON node(parent);
            CREATE INDEX IF NOT EXISTS node_directory_parent ON node(parent) WHERE dir=1;
            CREATE INDEX IF NOT EXISTS node_directory_event_path ON node(path) WHERE dir=1;
            CREATE TABLE IF NOT EXISTS stale_access(node INTEGER PRIMARY KEY REFERENCES node ON DELETE CASCADE);
            DROP INDEX IF EXISTS node_file_identity;
            DROP INDEX IF EXISTS node_identity;
            CREATE INDEX IF NOT EXISTS node_object_parent ON node(volume,object,parent);
            CREATE TABLE IF NOT EXISTS panel(id INTEGER PRIMARY KEY,root INTEGER REFERENCES node ON DELETE CASCADE);
            CREATE TABLE IF NOT EXISTS expanded(panel INTEGER REFERENCES panel ON DELETE CASCADE,node INTEGER REFERENCES node ON DELETE CASCADE,PRIMARY KEY(panel,node));
            CREATE TABLE IF NOT EXISTS selection(panel INTEGER REFERENCES panel ON DELETE CASCADE,node INTEGER REFERENCES node ON DELETE CASCADE,PRIMARY KEY(panel,node));
            CREATE TABLE IF NOT EXISTS visible(panel INTEGER REFERENCES panel ON DELETE CASCADE,seq INTEGER,node INTEGER REFERENCES node ON DELETE CASCADE,depth INTEGER,PRIMARY KEY(panel,seq)) WITHOUT ROWID;
            DROP INDEX IF EXISTS visible_node;
            CREATE INDEX IF NOT EXISTS visible_node_panel ON visible(node,panel);
            CREATE TABLE IF NOT EXISTS issue(parent INTEGER REFERENCES node ON DELETE CASCADE,name TEXT,message TEXT);
            CREATE TABLE IF NOT EXISTS work(panel INTEGER REFERENCES panel ON DELETE CASCADE,node INTEGER REFERENCES node ON DELETE CASCADE,depth INTEGER,PRIMARY KEY(panel,node));
            -- Cascades look up children by node alone. Panel-first keys force a
            -- full scan of every other pane's selection/work for each retired row.
            CREATE INDEX IF NOT EXISTS expanded_node ON expanded(node);
            CREATE INDEX IF NOT EXISTS selection_node ON selection(node);
            CREATE INDEX IF NOT EXISTS issue_parent ON issue(parent);
            CREATE INDEX IF NOT EXISTS work_node ON work(node);
            CREATE TEMP TABLE stage(base BLOB PRIMARY KEY,path BLOB,name TEXT,key TEXT,kind TEXT,volume INTEGER,object INTEGER,dir INTEGER,link INTEGER,size INTEGER,modified INTEGER,details TEXT);
            CREATE INDEX stage_identity ON stage(volume,object);
            CREATE TEMP TABLE bad(base BLOB PRIMARY KEY,name TEXT,message TEXT);
            PRAGMA user_version=2;").map_err(err)?;
        db.execute_batch(navigation_cache::SCHEMA).map_err(err)?;
        db.execute_batch(foreground_retirement::SCHEMA).map_err(err)?;
        // Disposable process cache: never trust a previous process's watcher gap or selection.
        // Build metadata indexes after discarding old process cache, not before.
        db.execute_batch("DELETE FROM panel; DELETE FROM node;
            CREATE INDEX IF NOT EXISTS node_metadata_pending ON node(id) WHERE json_extract(details,'$.verification')='DirectorySnapshot' AND json_extract(details,'$.attributes') IS NULL;
            CREATE INDEX IF NOT EXISTS node_metadata_failed ON node(id) WHERE json_type(details,'$.verification.Failed') IS NOT NULL;
            CREATE INDEX IF NOT EXISTS node_verified_parent ON node(parent) WHERE coalesce(json_extract(details,'$.verification'),'HandleVerified')='HandleVerified' AND json_type(details)='object';")
            .map_err(err)?;
        // temp_store must be configured before installing TEMP tag tables/views.
        db.execute_batch(crate::folder_size_order::SCHEMA).map_err(err)?;
        sort_metadata::install(&db)?;
        tag_projection::install(&db)?;
        db.create_scalar_function(
            "fm_matches_patterns",
            3,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8
                | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
            |ctx| {
                let dir = ctx.get::<i64>(0)?;
                if dir != 0 {
                    return Ok(1i64);
                }
                let patterns = ctx.get::<String>(2)?;
                if patterns.is_empty() {
                    return Ok(1i64);
                }
                let key = ctx.get::<String>(1)?;
                let matched = patterns
                    .split(';')
                    .any(|pat| fm_contracts::glob_match_ci(&key, pat));
                Ok(i64::from(matched))
            },
        )
        .map_err(err)?;
        let projection_reuse=projection_reuse::Reuse::install(&db)?;
        Ok(Self { db, native_date_display: false, #[cfg(windows)] fresh_name_order: None,
            projection_reuse, folder_sizes:Default::default(), tags: std::cell::RefCell::new(tag_projection::Catalog::new(tag_root)), navigation_roots:Default::default(), foreground_retirement:Default::default() })
    }
    pub(crate) fn folder_size_order_context(&self,ticket:Ticket,query:u64){self.folder_sizes.borrow_mut().context(ticket,query);}
    pub(crate) fn rebind_folder_size_order_query(&self,ticket:Ticket,from:u64,to:u64) {
        self.folder_sizes.borrow_mut().rebind_query(ticket,from,to);
    }
    pub(crate) fn clear_folder_size_order(&self,panel:u64){self.folder_sizes.borrow_mut().close(panel);}
    pub(crate) fn await_folder_size_projection(&self,panel:u64,sequence:u64,reply:std::sync::mpsc::SyncSender<Result<crate::folder_size_order::Receipt>>){self.folder_sizes.borrow_mut().await_projection(panel,sequence,reply);}
    pub(crate) fn folder_size_projection_committed(&self,ticket:Ticket,query:u64,revision:u64){self.folder_sizes.borrow_mut().projected(ticket,query,revision);}
    pub(crate) fn publish_folder_size_order(&self,value:crate::folder_size_order::Publication)->Result<()> {self.folder_sizes.borrow_mut().replace(value)}
    pub fn open_panel(&self, panel: u64, root: &Path) -> Result<RowId> {
        self.open_panel_entry(panel, &fm_platform_windows::inspect(root).map_err(err)?)
    }
    pub fn open_panel_entry(&self, panel: u64, entry: &Entry) -> Result<RowId> {
        self.install_panel_entry(panel, entry, None)
    }

    /// Only the replacement Open that displaced this panel carries its predecessor.
    /// Native root inspection has completed. The old panel, options, selections,
    /// expanded paths and work queue are gone even when membership can be reused.
    pub(crate) fn install_panel_entry(
        &self, panel: u64, entry: &Entry, predecessor: Option<RowId>,
    ) -> Result<RowId> {
        if !entry.is_dir {
            return Err("panel root is not a directory".into());
        }
        let root = &entry.file.path;
        let file = &entry.file;
        // Publish the root, panel and initial expansion together. Separate
        // autocommit writes repeat journal work on the path to the first scan.
        let tx = self.db.unchecked_transaction().map_err(err)?;
        let id = tx
            .query_row(
                "SELECT id FROM node WHERE parent IS NULL AND path=? AND volume=? AND object=? AND NOT EXISTS(SELECT 1 FROM navigation_retiring r WHERE r.root=node.id)",
                params![raw(root), file.id.volume as i64, file.id.object as i64],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(err)?;
        let mut handoff = None;
        if id.is_none() && !entry.is_link
            && let Some(old) = predecessor
            && self.untouched(old, file)
        {
            // Recheck identity and ownership in the panel transaction. Abort
            // leaves both the marker and the original retirement job intact.
            let took = tx.execute(
                "DELETE FROM navigation_retiring WHERE root=?1
                 AND NOT EXISTS(SELECT 1 FROM panel WHERE root=?1)
                 AND EXISTS(SELECT 1 FROM node WHERE id=?1 AND parent IS NULL
                    AND path=?2 AND volume=?3 AND object=?4 AND dir=1 AND link=0
                    AND state IN (?5, ?6))",
                params![old.0, raw(root), file.id.volume as i64, file.id.object as i64,
                    state_text(&LoadState::Complete), state_text(&LoadState::Empty)],
            ).map_err(err)?;
            if took == 1 {
                Self::prepare_navigation_refresh(&tx, old)?;
                handoff = Some(old);
            }
        }
        let (id, retired_at_path) = if let Some(id) = id.or_else(|| handoff.map(|old| old.0)) {
            (id, Vec::new())
        } else {
            // Stale identity is not reused. Preserve roots owned by other live panels;
            // path equality does not authorize deleting another panel or its subtree.
            let retired_at_path=tx.prepare("SELECT id FROM node WHERE parent IS NULL AND path=? AND NOT EXISTS(SELECT 1 FROM panel WHERE panel.root=node.id) AND NOT EXISTS(SELECT 1 FROM navigation_retiring r WHERE r.root=node.id)").map_err(err)?
                .query_map([raw(root)],|r|r.get::<_,i64>(0)).map_err(err)?
                .collect::<std::result::Result<Vec<_>,_>>().map_err(err)?;
            tx
                .execute(
                    "DELETE FROM node WHERE parent IS NULL AND path=? AND NOT EXISTS(SELECT 1 FROM panel WHERE panel.root=node.id) AND NOT EXISTS(SELECT 1 FROM navigation_retiring r WHERE r.root=node.id)",
                    [raw(root)],
                )
                .map_err(err)?;
            tx.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,state) VALUES(NULL,?,?,?,'','',?,?,1,?,0,0,?)",params![raw(root),raw(root),root.display().to_string(),file.id.volume as i64,file.id.object as i64,entry.is_link,state_text(&LoadState::Unknown)]).map_err(err)?;
            (tx.last_insert_rowid(), retired_at_path)
        };
        tx
            .execute("DELETE FROM panel WHERE id=?", [panel as i64])
            .map_err(err)?;
        tx
            .execute("INSERT INTO panel VALUES(?,?)", params![panel as i64, id])
            .map_err(err)?;
        tx
            .execute(
                "INSERT INTO expanded VALUES(?,?)",
                params![panel as i64, id],
            )
            .map_err(err)?;
        tx.commit().map_err(err)?;
        if let Some(old) = handoff {
            self.finish_handoff(old);
            if fm_contracts::directory_timing::enabled() {
                fm_contracts::directory_timing::emit("directory_membership_handoff", root,
                    serde_json::json!({"panel":panel,"root":old.0}));
            }
        }
        for retired in retired_at_path {
            self.navigation_roots.borrow_mut().activate(retired);
        }
        self.revive_navigation_root(RowId(id))?;
        Ok(RowId(id))
    }
    /// Called only with an application-verified operation receipt. A scan subsequently
    /// verifies the bound root under a native lease before publishing fresh metadata.
    pub fn rebind_panel(
        &mut self,
        panel: u64,
        previous: &LocatedFile,
        bound: &LocatedFile,
        cancel: &Cancel,
    ) -> Result<()> {
        let root = self.root(panel)?;
        let current = self.entry(root)?.file;
        if current == *bound {
            return Ok(());
        } // shared root already followed by another panel
        if current != *previous {
            return Err("root relocation receipt expired".into());
        }
        let tx = self.db.transaction().map_err(err)?;
        if previous.id != bound.id {
            // Cross-volume copy has new physical identities. Do not inherit selected children.
            tx.execute("DELETE FROM node WHERE parent=?", [root.0])
                .map_err(err)?;
        } else {
            relocate_cached_descendants(&tx, root, &previous.path, &bound.path, cancel)?;
        }
        tx.execute(
            "UPDATE node SET path=?,base=?,name=?,volume=?,object=?,available=1 WHERE id=?",
            params![
                raw(&bound.path),
                raw(&bound.path),
                bound.path.display().to_string(),
                bound.id.volume as i64,
                bound.id.object as i64,
                root.0
            ],
        )
        .map_err(err)?;
        tx.commit().map_err(err)
    }

    pub(crate) fn apply_completed_rename(
        &mut self,
        source: &LocatedFile,
        destination: &LocatedFile,
    ) -> Result<Vec<RowId>> {
        let Some((old_name, new_name)) = source.path.file_name().zip(destination.path.file_name()) else {
            return Ok(Vec::new());
        };
        if source.id.volume != destination.id.volume || source.path.parent() != destination.path.parent()
            || old_name == new_name
        {
            return Ok(Vec::new());
        }
        let old_path = raw(&source.path);
        let new_path = raw(&destination.path);
        let new_base = raw(Path::new(new_name));
        let name = new_name.to_string_lossy();
        let key = snapshot_stage_row::sort_key(&name);
        let extension = destination.path.extension().unwrap_or_default().to_string_lossy();
        let kind = snapshot_stage_row::sort_key(&extension);
        let tx = self.db.transaction().map_err(err)?;
        let rows = {
            let mut lookup = tx.prepare(
                "SELECT n.id,n.parent,n.dir FROM node n
                 WHERE n.volume=?1 AND n.object=?2 AND n.path=?3 AND n.available=1
                 AND n.parent IS NOT NULL
                 AND NOT EXISTS(SELECT 1 FROM node other WHERE other.parent=n.parent AND other.base=?4)"
            ).map_err(err)?;
            lookup.query_map(
                params![source.id.volume as i64, source.id.object as i64, old_path, new_base],
                |row| Ok((RowId(row.get(0)?), RowId(row.get(1)?), row.get::<_, bool>(2)?)),
            ).map_err(err)?.collect::<std::result::Result<Vec<_>, _>>().map_err(err)?
        };
        for (row, _, directory) in &rows {
            if *directory {
                relocate_cached_descendants(&tx, *row, &source.path, &destination.path, &Cancel::default())?;
            }
            tx.execute(
                "UPDATE node SET path=?1,base=?2,name=?3,key=?4,
                 kind=CASE WHEN dir=1 THEN '' ELSE ?5 END,object=?6 WHERE id=?7",
                params![new_path, new_base, name, key, kind, destination.id.object as i64, row.0],
            ).map_err(err)?;
        }
        tx.commit().map_err(err)?;
        Ok(rows.into_iter().map(|(_, parent, _)| parent).collect())
    }
    pub fn close_panel(&self, panel:u64)->Result<()> {
        let root=self.db.query_row("SELECT root FROM panel WHERE id=?",[panel as i64],|r|r.get::<_,i64>(0)).optional().map_err(err)?;
        // Close is committed independently of optional cache bookkeeping. Never
        // restore a ghost panel when an optional retention measurement fails.
        let delete_timer=fm_contracts::directory_timing::enabled().then(std::time::Instant::now);
        // A bulk range delete avoids SQLite collecting and looking up each
        // visible composite key again during the panel cascade. Both deletes
        // must roll back together if the panel cannot be released.
        let deletion = (|| -> rusqlite::Result<()> {
            let tx = self.db.unchecked_transaction()?;
            tx.execute("DELETE FROM visible WHERE panel=?", [panel as i64])?;
            tx.execute("DELETE FROM panel WHERE id=?", [panel as i64])?;
            tx.commit()
        })();
        if let Some(t)=delete_timer {fm_contracts::directory_timing::emit("retirement_panel_delete",Path::new(""),serde_json::json!({"panel":panel,"root":root,"ok":deletion.is_ok(),"duration_ms":t.elapsed().as_secs_f64()*1000.}));}
        deletion.map_err(err)?;
        self.folder_sizes.borrow_mut().close(panel);
        if let Some(root)=root {self.retire_navigation_root(RowId(root))?;}
        Ok(())
    }
    pub fn root(&self, panel: u64) -> Result<RowId> {
        self.db
            .query_row("SELECT root FROM panel WHERE id=?", [panel as i64], |r| {
                r.get(0)
            })
            .map(RowId)
            .map_err(err)
    }
    pub(crate) fn admission_binding_reader(&self)->Result<AdmissionBindingReader<'_>>{
        Ok(AdmissionBindingReader{statement:self.db.prepare(ENTRY_LOOKUP_SQL).map_err(err)?})
    }
    pub fn entry(&self, id: RowId) -> Result<Entry> {
        self.db
            .query_row(
                ENTRY_LOOKUP_SQL,
                [id.0],
                entry_row,
            )
            .map_err(err)
    }
    pub fn capture_memory(
        &self,
        panel: u64,
        root: RowId,
        options: &ViewOptions,
        primary: Option<RowId>,
        anchor: Option<RowId>,
        anchor_index: usize,
        fractional_ratio: f32,
        state: LoadState,
    ) -> Result<ViewMemory> {
        let memory = ViewMemory {
            schema: VIEW_MEMORY_SCHEMA,
            root: self.entry(root)?.file,
            options: options.clone(),
            query_scope: options.query.as_ref().map(|_| if options.query_subtree {1}else{0}),
            selected: vec![],
            expanded: vec![],
            parents: vec![],
            primary: primary.and_then(|row| self.entry(row).ok().map(|e| e.file)),
            anchor: anchor.and_then(|row| self.entry(row).ok().map(|e| e.file)),
            anchor_index,
            fractional_ratio,
            state,
        };
        let mut builder = ViewMemoryBuilder::new(memory)?;
        // Probe indexed identities only. A guaranteed overflow must not
        // decode and serialize thousands of paths on the directory actor.
        let oversized: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM selection WHERE panel=?1 LIMIT 1 OFFSET ?2)
                 OR EXISTS(SELECT 1 FROM expanded WHERE panel=?1 LIMIT 1 OFFSET ?2)",
            params![panel as i64, fm_contracts::VIEW_MEMORY_ITEMS], |row| row.get(0),
        ).map_err(err)?;
        if oversized { return Err(fm_contracts::VIEW_MEMORY_CAPACITY.into()); }
        for (sql, kind) in [
            (
                "SELECT node FROM selection WHERE panel=? ORDER BY node",
                MemoryItems::Selected,
            ),
            (
                "SELECT node FROM expanded WHERE panel=? ORDER BY node",
                MemoryItems::Expanded,
            ),
            (
                "WITH RECURSIVE needed(id) AS(SELECT n.parent FROM node n JOIN selection s ON n.id=s.node WHERE s.panel=?1 AND n.parent IS NOT NULL UNION SELECT node FROM expanded WHERE panel=?1 UNION SELECT n.parent FROM node n JOIN needed d ON n.id=d.id WHERE n.parent IS NOT NULL) SELECT id FROM needed ORDER BY id",
                MemoryItems::Parents,
            ),
        ] {
            let mut statement = self.db.prepare(sql).map_err(err)?;
            let rows = statement
                .query_map([panel as i64], |r| r.get::<_, i64>(0))
                .map_err(err)?;
            for row in rows {
                let file = self.entry(RowId(row.map_err(err)?))?.file;
                builder.push(
                    match kind {
                        MemoryItems::Selected => MemoryItems::Selected,
                        MemoryItems::Expanded => MemoryItems::Expanded,
                        MemoryItems::Parents => MemoryItems::Parents,
                    },
                    file,
                )?;
            }
        }
        builder.finish()
    }
    pub fn restore_expand_cached(&self, panel: u64, row: RowId) -> Result<()> {
        self.db
            .execute(
                "INSERT OR IGNORE INTO expanded VALUES(?,?)",
                params![panel as i64, row.0],
            )
            .map_err(err)?;
        Ok(())
    }
    pub fn memory_node(&self, root: RowId, file: &LocatedFile) -> Result<Option<RowId>> {
        let mut q = self
            .db
            .prepare("SELECT id,path FROM node WHERE volume=? AND object=? AND available=1 ORDER BY id")
            .map_err(err)?;
        let rows = q
            .query_map(params![file.id.volume as i64, file.id.object as i64], |r| {
                Ok((RowId(r.get::<_, i64>(0)?), path(r.get::<_, Vec<u8>>(1)?)))
            })
            .map_err(err)?;
        let wanted = path_key(&file.path);
        for row in rows {
            let (id, location) = row.map_err(err)?;
            if path_key(&location) == wanted && self.contains(root, id)? {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }
    fn memory_selectable_node(&self,root:RowId,file:&LocatedFile)->Result<Option<RowId>> {
        let Some(row)=self.memory_node(root,file)? else {return Ok(None)};
        Ok(self.entry(row)?.details.verification.verified().then_some(row))
    }
    pub fn restore_memory_state(
        &mut self,
        panel: u64,
        root: RowId,
        memory: &ViewMemory,
        selection_only: bool,
    ) -> Result<(Option<RowId>, Option<RowId>, MemoryRestoreSummary)> {
        let mut selected = Vec::new();
        for file in &memory.selected {
            if let Some(row) = self.memory_selectable_node(root, file)? {
                selected.push(row);
            }
        }
        let mut expanded = Vec::new();
        for file in &memory.expanded {
            if let Some(row) = self.memory_node(root, file)? {
                expanded.push(row);
            }
        }
        let primary = memory
            .primary
            .as_ref()
            .and_then(|file| self.memory_selectable_node(root, file).ok().flatten());
        let anchor = memory
            .anchor
            .as_ref()
            .and_then(|file| self.memory_node(root, file).ok().flatten());
        let tx = self.db.transaction().map_err(err)?;
        tx.execute("DELETE FROM selection WHERE panel=?", [panel as i64])
            .map_err(err)?;
        if !selection_only {
            tx.execute("DELETE FROM expanded WHERE panel=?", [panel as i64]).map_err(err)?;
        }
        for row in &selected {
            tx.execute(
                "INSERT INTO selection VALUES(?,?)",
                params![panel as i64, row.0],
            )
            .map_err(err)?;
        }
        for row in expanded.iter().filter(|_| !selection_only) {
            tx.execute(
                "INSERT INTO expanded VALUES(?,?)",
                params![panel as i64, row.0],
            )
            .map_err(err)?;
        }
        tx.commit().map_err(err)?;
        let missing =
            memory.selected.len() - selected.len() + memory.expanded.len() - expanded.len();
        let notice = if missing == 0 {
            "会话身份状态已恢复".into()
        } else {
            format!("会话恢复完成；{missing}项消失或身份变化，未恢复这些选择/展开")
        };
        Ok((
            primary,
            anchor,
            MemoryRestoreSummary {
                selected: selected.len(),
                wanted_selected: memory.selected.len(),
                expanded: expanded.len(),
                wanted_expanded: memory.expanded.len(),
                notice,
            },
        ))
    }
    pub fn state(&self, id: RowId) -> Result<LoadState> {
        self.db
            .query_row("SELECT state FROM node WHERE id=?", [id.0], |r| r.get(0))
            .map(state_read)
            .map_err(err)
    }
    pub fn set_state(&self, id: RowId, s: LoadState) -> Result<()> {
        self.ensure_not_retiring(id)?;
        self.db
            .execute(
                "UPDATE node SET state=? WHERE id=?",
                params![state_text(&s), id.0],
            )
            .map(|_| ())
            .map_err(err)
    }
    pub fn issue_count(&self, root: RowId) -> Result<usize> {
        self.db.query_row("WITH RECURSIVE t(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN t ON n.parent=t.id WHERE n.dir=1) SELECT
            (SELECT count(*) FROM issue WHERE parent IN(SELECT id FROM t))+
            (SELECT count(*) FROM node WHERE id IN(SELECT id FROM t) AND dir=1 AND state NOT IN(?2,?3,?4,?5))",params![root.0,state_text(&LoadState::Unknown),state_text(&LoadState::Loading),state_text(&LoadState::Complete),state_text(&LoadState::Empty)],|r|r.get::<_,usize>(0)).map_err(err)
    }
    /// Test/reference wrapper; production dispatches prepare_scan on bounded I/O threads.
    #[cfg(test)]
    pub fn scan(&mut self, id: RowId, cancel: &Cancel) -> Result<bool> {
        self.scan_observed(id, cancel, || {})
    }
    #[cfg(test)]
    fn scan_observed(
        &mut self,
        id: RowId,
        cancel: &Cancel,
        observed: impl FnMut(),
    ) -> Result<bool> {
        if cancel.is_cancelled() {
            self.set_state(id, LoadState::Cancelled)?;
            return Ok(false);
        }
        let entry = self.entry(id)?;
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let file = Path::new(self.db.path().unwrap())
            .parent()
            .unwrap()
            .join(format!(
                "scan-{}.sqlite",
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
        match prepare_scan(entry, file, cancel, observed) {
            Ok(stage) => self.apply_scan(id, stage, cancel),
            Err(_) if cancel.is_cancelled() => {
                self.set_state(id, LoadState::Cancelled)?;
                Ok(false)
            }
            Err(e) => {
                self.set_state(id, LoadState::Failed(e))?;
                Ok(false)
            }
        }
    }
    /// Imports only a completed private stage. No filesystem calls occur during publication.
    pub fn apply_scan(&mut self, id: RowId, stage: ScanStage, cancel: &Cancel) -> Result<bool> {
        self.apply_scan_with_access(id,stage,cancel,true)
    }
    pub(crate) fn apply_scan_with_access(&mut self,id:RowId,stage:ScanStage,cancel:&Cancel,track_access:bool)->Result<bool>{
        // Preserve the old public/internal convenience API for existing callers.
        match self.apply_scan_publication(id,stage,cancel,track_access)? {
            ScanPublication::Applied(changed)=>Ok(changed),
            ScanPublication::Cancelled=>Err("staged publication cancelled".into()),
            ScanPublication::Superseded=>Err("staged directory identity/location expired".into()),
        }
    }
    pub(crate) fn apply_scan_publication(&mut self, id:RowId, stage:ScanStage, cancel:&Cancel, track_access:bool)->Result<ScanPublication> {
        self.apply_scan_inner(id,stage,cancel,track_access,None,&mut FrontierPublication::Separate)
    }
    pub(crate) fn apply_scan_and_frontier(&mut self,id:RowId,stage:ScanStage,cancel:&Cancel,track_access:bool,panel:u64,depth:i64)->(Result<ScanPublication>,FrontierPublication) {
        let mut frontier=FrontierPublication::Separate;
        let result=self.apply_scan_inner(id,stage,cancel,track_access,Some((panel,depth)),&mut frontier);
        (result,frontier)
    }
    fn apply_scan_inner(&mut self,id:RowId,mut stage:ScanStage,cancel:&Cancel,track_access:bool,work:Option<(u64,i64)>,frontier:&mut FrontierPublication)->Result<ScanPublication> {
        self.ensure_not_retiring(id)?;
        let _timing=fm_contracts::directory_timing::Span::new("apply_scan",&stage.entry.file.path);
        let mut steps=diagnostics::ScanApplyTiming::new(&stage.entry.file.path);
        #[cfg(test)] crate::commit_test_gate::hit(&stage.entry.file.path,&stage.file,crate::commit_test_gate::Point::BeforeApply,!self.db.is_autocommit());
        if cancel.is_cancelled() {
            return Ok(ScanPublication::Cancelled);
        }
        let current=self.db.query_row(
            "SELECT path,name,volume,object,dir,link,size,modified,details FROM node WHERE id=?",
            [id.0],entry_row).optional().map_err(err)?;
        let Some(current)=current else{return Ok(ScanPublication::Superseded)};
        if current.file.id != stage.entry.file.id || current.file.path != stage.entry.file.path {
            return Ok(ScanPublication::Superseded);
        }
        if let Some(state) = &stage.terminal {
            if matches!(state,LoadState::Failed(_)){self.discard_failed_navigation_refresh(id)?;}
            let changed = self.state(id)? != *state;
            self.set_state(id, state.clone())?;
            return Ok(ScanPublication::Applied(changed));
        }
        if work.is_some(){*frontier=FrontierPublication::AtomicPending;}
        let proof = stage.inline.as_ref().map(|payload| &payload.proof);
        #[cfg(windows)]
        let proof = proof.or_else(|| stage.packed.as_ref().map(|payload| &payload.proof));
        let inline = proof.is_some();
        if let Some(proof) = proof {
            stage._pool.as_mut().ok_or("native stage lacks exclusive loan")?.begin_inline_read(&stage.entry, proof)?;
        } else if let Some(loan) = &mut stage._pool { loan.begin_read(&stage.entry)?; }
        steps.mark(0);
        if !inline {
            let incoming = crate::sqlite_paths::physical_path(&stage.file)?;
            self.db.execute("ATTACH DATABASE ? AS incoming",
                [incoming.to_str().ok_or("invalid private stage path")?])
                .map_err(|e|crate::sqlite_paths::error("attach stage", &stage.file, &e))?;
        }
        steps.mark(1);
        #[cfg(windows)]
        let mut fresh_name_order = None;
        let result = (|| {
            let unknown = &stage.unknown;
            let unknown_count = stage.unknown_count;
            let tx = self.db.transaction().map_err(err)?;
            if let Some((panel,depth))=work {
                // The actor checks Ticket/job/cancel first; bind the queue intent as well.
                let matches=tx.query_row("SELECT EXISTS(SELECT 1 FROM work WHERE panel=?1 AND node=?2 AND depth=?3)",params![panel as i64,id.0,depth],|r|r.get::<_,bool>(0)).map_err(err)?;
                if !matches {tx.rollback().map_err(err)?;return Ok(ScanPublication::Superseded);}
            }
            let before: i64 = tx
                .query_row("SELECT count(*) FROM node WHERE parent=?", [id.0], |r| {
                    r.get(0)
                })
                .map_err(err)?;
            // A proven empty parent can bulk import without reconciling old rows.
            if pristine229::eligible(&tx,before,first_import_enabled(),unknown_count,unknown.is_empty(),inline)?{
                let outcome=pristine229::publish(tx,id,&stage,current.is_link,cancel,work,frontier,&mut steps)?;
                #[cfg(windows)]
                if matches!(outcome, ScanPublication::Applied(_))
                    && let Some(payload) = &stage.packed
                    && let Ok(data_version) = self.db.pragma_query_value(None, "data_version", |r| r.get(0))
                {
                    fresh_name_order = Some(FreshNameOrder {
                        root: id, revision: self.projection_reuse.node_revision(), data_version,
                        count: payload.rows.count, order: payload.rows.order,
                    });
                }
                #[cfg(test)]if matches!(outcome,ScanPublication::Applied(_)){crate::commit_test_gate::hit(&stage.entry.file.path,&stage.file,crate::commit_test_gate::Point::AfterCommit,!self.db.is_autocommit());}
                return Ok(outcome);
            }
            let refresh = if before > 0 && unknown_count == 0 && unknown.is_empty() && !current.is_link {
                if !inline {
                    snapshot_refresh::apply(&tx, id, before)?
                } else {
                    #[cfg(windows)]
                    if let Some(payload) = &stage.packed {
                        match payload.rows.unchanged(&tx, &stage.entry.file, cancel, id, before) {
                            Ok(true) => Some(0),
                            Ok(false) => None,
                            Err(_) if cancel.is_cancelled() => {
                                tx.rollback().map_err(err)?;
                                return Ok(ScanPublication::Cancelled);
                            }
                            Err(error) => return Err(error),
                        }
                    } else { None }
                    #[cfg(not(windows))]
                    { None }
                }
            } else { None };
            if let Some(changed) = refresh {
                steps.mark(4);
                steps.membership_noop(changed == 0);
                if fm_contracts::directory_timing::enabled() {
                    fm_contracts::directory_timing::emit("catalog_snapshot_refresh", &stage.entry.file.path,
                        serde_json::json!({"entries":before,"updated":changed}));
                }
                let revision_before = self.projection_reuse.node_revision();
                let outcome = pristine229::finish_complete(tx, id, &stage, false, cancel,
                    work, frontier, &mut steps, before as usize, changed != 0)?;
                #[cfg(windows)]
                if changed == 0 && stage.packed.is_some() && matches!(outcome, ScanPublication::Applied(_)) {
                    let revision = self.projection_reuse.node_revision();
                    if let Some(proof) = &mut self.projection_reuse.resident {
                        proof.confirm(id, revision_before, revision);
                    }
                }
                #[cfg(test)]if matches!(outcome,ScanPublication::Applied(_)){crate::commit_test_gate::hit(&stage.entry.file.path,&stage.file,crate::commit_test_gate::Point::AfterCommit,!self.db.is_autocommit());}
                return Ok(outcome);
            }
            #[cfg(windows)]
            let copied_packed = if let Some(payload) = &stage.packed {
                tx.execute_batch("DELETE FROM stage; DELETE FROM bad;").map_err(err)?;
                if let Err(error) = payload.rows.select_into(&tx, &stage.entry.file, cancel, None) {
                    if cancel.is_cancelled() {
                        tx.rollback().map_err(err)?;
                        return Ok(ScanPublication::Cancelled);
                    }
                    return Err(error);
                }
                true
            } else { false };
            #[cfg(not(windows))]
            let copied_packed = false;
            if !copied_packed {
                if let Some(payload) = &stage.inline {
                    payload.copy_into(&tx)?;
                } else {
                    tx.execute_batch("DELETE FROM stage; DELETE FROM bad; INSERT INTO stage SELECT * FROM incoming.stage; INSERT INTO bad SELECT * FROM incoming.bad;").map_err(err)?;
                }
            }
            steps.mark(2);

            // This transaction's first membership read sees no old child rows.
            // All following reconciliation statements are scoped to this parent;
            // there is nothing to retain, rename, replace, or mark unavailable.
            let first_import=first_import_enabled() && before==0;
            if !first_import {
            tx.execute("DELETE FROM stale_access WHERE node IN(SELECT n.id FROM node n JOIN stage s ON n.parent=?1 AND n.base=s.base WHERE n.volume!=s.volume OR n.object!=s.object OR n.dir!=s.dir OR n.link!=s.link OR (n.size!=s.size AND NOT(n.dir=1 AND n.link=0)) OR n.modified!=s.modified OR n.available=0 OR json_extract(n.details,'$.attributes') IS NOT json_extract(s.details,'$.attributes') OR json_extract(n.details,'$.created_ms') IS NOT json_extract(s.details,'$.created_ms'))",[id.0]).map_err(err)?;
            // Private, disk-backed marks occupy the existing bounded catalog. A
            // fresh native metadata observation clears a prior ignored access time.
            tx.execute("DELETE FROM stale_access WHERE node IN(SELECT n.id FROM node n JOIN stage s ON n.parent=?1 AND n.volume=s.volume AND n.object=s.object WHERE json_extract(s.details,'$.verification')='HandleVerified')",[id.0]).map_err(err)?;
            if !track_access {
                tx.execute("INSERT OR IGNORE INTO stale_access SELECT n.id FROM node n JOIN stage s ON n.parent=?1 AND n.base=s.base WHERE json_extract(s.details,'$.verification')='DirectorySnapshot' AND json_extract(n.details,'$.verification')='HandleVerified' AND n.volume=s.volume AND n.object=s.object AND n.dir=s.dir AND n.link=s.link AND (n.size=s.size OR (n.dir=1 AND n.link=0)) AND n.modified=s.modified AND n.available=1 AND json_extract(n.details,'$.attributes') IS json_extract(s.details,'$.attributes') AND json_extract(n.details,'$.created_ms') IS json_extract(s.details,'$.created_ms') AND json_extract(n.details,'$.accessed_ms') IS NOT json_extract(s.details,'$.accessed_ms')",[id.0]).map_err(err)?;
            }
            // A repeated directory observation of the same file version must not
            // erase a completed metadata result (including a terminal access error).
            // Access-sensitive views require the new observation. Ordinary root
            // views retain the old verified details instead of relabelling a fresh
            // directory record as handle-verified just because atime advanced.
            // Terminal metadata failures are retained until the existing explicit retry.
            // NTFS directory records report zero size while handle metadata can report
            // allocation bytes. Keep the prior directory size with the same verified
            // identity/version; ordinary files and links still require exact size.
            tx.execute("UPDATE stage SET details=n.details,size=n.size FROM node n WHERE json_extract(stage.details,'$.verification')='DirectorySnapshot' AND n.parent=?1 AND n.base=stage.base AND n.volume=stage.volume AND n.object=stage.object AND n.dir=stage.dir AND n.link=stage.link AND (n.size=stage.size OR (n.dir=1 AND n.link=0)) AND n.modified=stage.modified AND n.available=1 AND json_extract(n.details,'$.attributes') IS json_extract(stage.details,'$.attributes') AND json_extract(n.details,'$.created_ms') IS json_extract(stage.details,'$.created_ms') AND (json_type(n.details,'$.verification.Failed') IS NOT NULL OR ?2=0 OR json_extract(n.details,'$.accessed_ms') IS json_extract(stage.details,'$.accessed_ms')) AND (stage.details IS NOT n.details OR stage.size IS NOT n.size)",params![id.0,track_access]).map_err(err)?;
            }
            steps.mark(3);
            let metadata_changed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM stage s LEFT JOIN node n ON n.parent=?1 AND n.base=s.base WHERE n.id IS NULL OR n.volume!=s.volume OR n.object!=s.object OR n.dir!=s.dir OR n.link!=s.link OR n.size!=s.size OR n.modified!=s.modified OR n.details!=s.details OR n.available=0)",[id.0],|r|r.get(0)).map_err(err)?;
            let diagnostic = fm_contracts::directory_timing::enabled();
            let first_difference = if diagnostic && metadata_changed && !read_failure::compact_diagnostics() {
                tx.query_row("SELECT s.name,n.details,s.details,n.size,s.size,n.modified,s.modified,n.available FROM stage s LEFT JOIN node n ON n.parent=?1 AND n.base=s.base WHERE n.id IS NULL OR n.volume!=s.volume OR n.object!=s.object OR n.dir!=s.dir OR n.link!=s.link OR n.size!=s.size OR n.modified!=s.modified OR n.details!=s.details OR n.available=0 LIMIT 1",[id.0],|r|Ok(serde_json::json!({"name":r.get::<_,String>(0)?,"details_before":r.get::<_,Option<String>>(1)?,"details_after":r.get::<_,String>(2)?,"size_before":r.get::<_,Option<i64>>(3)?,"size_after":r.get::<_,i64>(4)?,"modified_before":r.get::<_,Option<i64>>(5)?,"modified_after":r.get::<_,i64>(6)?,"available_before":r.get::<_,Option<bool>>(7)?}))).optional().ok().flatten()
            } else { None };
            // Skip membership writes only after the existing metadata/access
            // normalization, with every persisted value equal (including NULLs).
            // Incomplete reads and invalid stages keep the full original path.
            let membership_noop = !metadata_changed && unknown_count==0 && unknown.is_empty()
                && tx.query_row(&format!("SELECT ?2=(SELECT count(*) FROM stage)
                    AND NOT EXISTS(SELECT 1 FROM bad)
                    AND NOT EXISTS(SELECT 1 FROM stage s LEFT JOIN node n ON n.parent=?1 AND n.base=s.base
                        WHERE n.id IS NULL OR {ROW_CHANGED})"),params![id.0,before],|r|r.get::<_,bool>(0)).map_err(err)?;
            steps.membership_noop(membership_noop);
            steps.mark(4);
            if !membership_noop {
            if !first_import {
            // Same-name replaced objects must obtain a fresh RowId, never inherit selection.
            tx.execute("DELETE FROM node WHERE parent=? AND EXISTS(SELECT 1 FROM stage s WHERE s.base=node.base AND (s.volume!=node.volume OR s.object!=node.object))",[id.0]).map_err(err)?;
            steps.mark(5);
            // Unique same-parent rename is safe; hard-link ambiguity deliberately creates a new RowId.
            tx.execute("UPDATE node SET base=(SELECT base FROM stage s WHERE s.volume=node.volume AND s.object=node.object) WHERE parent=? AND base NOT IN(SELECT base FROM stage) AND
            (SELECT count(*) FROM stage s WHERE s.volume=node.volume AND s.object=node.object)=1 AND
            (SELECT count(*) FROM node n WHERE n.parent=node.parent AND n.volume=node.volume AND n.object=node.object)=1 AND
            NOT EXISTS(SELECT 1 FROM node n JOIN stage s ON n.base=s.base WHERE n.parent=node.parent AND s.volume=node.volume AND s.object=node.object)",[id.0]).map_err(err)?;
            steps.mark(6);
            // Directory rename changes locations, not descendant identities or selection.
            // Stream descendants from disk; never collect the whole subtree in RAM.
            let mut rename_cursor = 0;
            loop {
                let renamed=tx.query_row("SELECT n.id,n.path,s.path FROM node n JOIN stage s ON n.base=s.base WHERE n.parent=? AND n.path!=s.path AND n.dir=1 AND n.id>? ORDER BY n.id LIMIT 1",params![id.0,rename_cursor],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,Vec<u8>>(1)?,r.get::<_,Vec<u8>>(2)?))).optional().map_err(err)?;
                let Some((directory, old, new)) = renamed else {
                    break;
                };
                rename_cursor = directory;
                let old_prefix = raw(&path(old).join(""));
                let new_prefix = raw(&path(new).join(""));
                let mut cursor = 0;
                loop {
                    let descendant=tx.query_row("WITH RECURSIVE t(id) AS(SELECT id FROM node WHERE parent=?1 UNION ALL SELECT n.id FROM node n JOIN t ON n.parent=t.id) SELECT id,path FROM node WHERE id IN(SELECT id FROM t) AND id>?2 ORDER BY id LIMIT 1",params![directory,cursor],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,Vec<u8>>(1)?))).optional().map_err(err)?;
                    let Some((child, old_path)) = descendant else {
                        break;
                    };
                    cursor = child;
                    if cancel.is_cancelled() {
                        drop(tx);
                        return Err("staged publication cancelled".into());
                    }
                    if !old_path.starts_with(&old_prefix) {
                        return Err("cached descendant path does not match renamed parent".into());
                    }
                    let mut new_path = new_prefix.clone();
                    new_path.extend_from_slice(&old_path[old_prefix.len()..]);
                    tx.execute(
                        "UPDATE node SET path=? WHERE id=?",
                        params![new_path, child],
                    )
                    .map_err(err)?;
                }
            }
            steps.mark(7);
            }
            if first_import {
                tx.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,details,state)
                SELECT ?,path,base,name,key,kind,volume,object,dir,link,size,modified,details,? FROM stage WHERE true",
                    params![id.0,state_text(&LoadState::Unknown)]).map_err(err)?;
            } else {
            tx.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,details,state)
            SELECT ?1,path,base,name,key,kind,volume,object,dir,link,size,modified,details,?2 FROM stage WHERE true
            ON CONFLICT(parent,base) DO UPDATE SET path=excluded.path,name=excluded.name,key=excluded.key,kind=excluded.kind,
            volume=excluded.volume,object=excluded.object,dir=excluded.dir,link=excluded.link,size=excluded.size,modified=excluded.modified,details=excluded.details,available=1",params![id.0,state_text(&LoadState::Unknown)]).map_err(err)?;
            }
            steps.mark(8);
            if !first_import {
            if unknown.is_empty() {
                tx.execute("DELETE FROM node WHERE parent=? AND base NOT IN(SELECT base FROM stage) AND base NOT IN(SELECT base FROM bad)",[id.0]).map_err(err)?;
            }
            tx.execute("UPDATE node SET available=0 WHERE parent=? AND (base IN(SELECT base FROM bad) OR base NOT IN(SELECT base FROM stage))",[id.0]).map_err(err)?;
            }
            }
            steps.mark(9);
            tx.execute("DELETE FROM issue WHERE parent=?", [id.0])
                .map_err(err)?;
            tx.execute("INSERT INTO issue SELECT ?,name,message FROM bad", [id.0])
                .map_err(err)?;
            for message in unknown {
                tx.execute("INSERT INTO issue VALUES(?,NULL,?)", params![id.0, message])
                    .map_err(err)?;
            }
            let failures: usize = tx
                .query_row("SELECT count(*) FROM bad", [], |r| r.get::<_, usize>(0))
                .map_err(err)?
                + unknown_count;
            steps.mark(10);
            let count: i64 = tx
                .query_row("SELECT count(*) FROM stage", [], |r| r.get(0))
                .map_err(err)?;
            let s = if failures > 0 {
                LoadState::Partial(format!(
                    "{failures} read errors; unavailable entries retained; details in private issue records"
                ))
            } else if count == 0 {
                LoadState::Empty
            } else {
                LoadState::Complete
            };
            let previous_state = tx
                .query_row("SELECT state FROM node WHERE id=?", [id.0], |r| r.get(0))
                .map(state_read)
                .map_err(err)?;
            tx.execute(
                "UPDATE node SET state=? WHERE id=?",
                params![state_text(&s), id.0],
            )
            .map_err(err)?;
            let changed =
                before != count || metadata_changed || failures > 0 || previous_state != s;
            steps.mark(11);
            if diagnostic && changed && !read_failure::compact_diagnostics() {
                fm_contracts::directory_timing::emit("scan_change_reason", &stage.entry.file.path,
                    serde_json::json!({"node":id,"before":before,"count":count,"metadata_changed":metadata_changed,"failures":failures,"previous_state":previous_state,"state":s,"first_difference":first_difference}));
            }
            if let Some((panel,depth))=work {
                let descend=matches!(s,LoadState::Complete|LoadState::Empty|LoadState::Partial(_)) && !current.is_link;
                expansion_work::finish_work_in(&tx,panel,id,depth,descend)?;
            }
            #[cfg(test)] crate::commit_test_gate::hit(&stage.entry.file.path,&stage.file,crate::commit_test_gate::Point::BeforeCommit,!tx.is_autocommit());
            if cancel.is_cancelled() {
                // Explicit rollback errors are real failures; never suppress them.
                tx.rollback().map_err(err)?;
                return Ok(ScanPublication::Cancelled);
            }
            steps.mark(12);
            // Fresh direct membership removes only this directory's cached
            // display basis. Unread descendants remain unverified until scanned.
            tx.execute("DELETE FROM navigation_cached_fields WHERE node IN(SELECT id FROM node WHERE parent=?)",[id.0]).map_err(err)?;
            tx.execute("DELETE FROM navigation_refresh WHERE node=?",[id.0]).map_err(err)?;
            tx.execute_batch("DELETE FROM stage; DELETE FROM bad;")
                .map_err(err)?;
            steps.mark(13);
            // A terminal supplemental read failure retains directory membership.
            // Native operation capture still resolves the current identity independently.
            tx.commit().map_err(err)?;
            if work.is_some(){*frontier=FrontierPublication::Committed;}
            steps.mark(14);
            #[cfg(test)] crate::commit_test_gate::hit(&stage.entry.file.path,&stage.file,crate::commit_test_gate::Point::AfterCommit,!self.db.is_autocommit());
            Ok(ScanPublication::Applied(changed))
        })();
        #[cfg(windows)]
        if fresh_name_order.is_some() { self.fresh_name_order = fresh_name_order; }
        // Typed native stages have no SQLite attachment to detach.
        let detached=if inline{Ok(())}else{self.db.execute_batch("DETACH DATABASE incoming").map_err(err)};
        if let Some(loan)=&mut stage._pool {if inline{loan.finish_inline_read(result.is_ok());}else{loan.finish_read(detached.is_ok(),result.is_ok());}}
        steps.mark(15);
        steps.complete(matches!(&result,Ok(ScanPublication::Applied(_))) && detached.is_ok());
        result.and_then(|changed| detached.map(|_| changed))
    }

    // Materialized membership can belong only to directories. Walk every
    // directory, even if hidden, collapsed, unavailable or linked. Apply
    // the original eligibility checks only when producing the watch list.
    // Bounded monitor optimization, never a read admission/identity proof.
    // Include cached collapsed memberships so later expansion cannot reuse stale
    // children after their notifications were silently omitted.
    pub(crate) fn watch_interest_paths(&self,root:RowId)->Result<Vec<PathBuf>>{
        let mut statement=self.db.prepare("WITH RECURSIVE scope(id) AS(VALUES(?1) UNION SELECT n.id FROM node n JOIN scope s ON n.parent=s.id WHERE n.dir=1) SELECT n.path FROM scope s JOIN node n ON n.id=s.id WHERE n.dir=1 AND n.link=0 AND(n.state!=?2 OR EXISTS(SELECT 1 FROM node child WHERE child.parent=n.id)) LIMIT 8193").map_err(err)?;
        let rows=statement.query_map(params![root.0,state_text(&LoadState::Unknown)],|r|r.get::<_,Vec<u8>>(0)).map_err(err)?;
        let(mut out,mut bytes)=(Vec::new(),0usize);
        for row in rows{let raw=row.map_err(err)?;bytes+=raw.len();if out.len()>=8192||bytes>4*1024*1024{return Err("watch interest snapshot budget; retain native coverage".into());}out.push(path(raw));}
        Ok(out)
    }

    pub fn expanded(&self, panel: u64, id: RowId) -> Result<bool> {
        self.db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM expanded WHERE panel=? AND node=?)",
                params![panel as i64, id.0],
                |r| r.get(0),
            )
            .map_err(err)
    }
    pub fn enqueue_expansion(&self, panel: u64, id: RowId, how: Expansion) -> Result<()> {
        let root = self.root(panel)?;
        // Validate only the requested directory's lineage. Ordinary root scans
        // and disclosure gestures must not enumerate unrelated cached file leaves.
        let valid:bool=self.db.query_row("WITH RECURSIVE lineage(id) AS(SELECT id FROM node WHERE id=?2 AND dir=1 UNION SELECT n.parent FROM node n JOIN lineage l ON n.id=l.id WHERE n.parent IS NOT NULL) SELECT EXISTS(SELECT 1 FROM lineage WHERE id=?1)",params![root.0,id.0],|r|r.get(0)).map_err(err)?;
        if !valid {
            return Err("stale expansion target".into());
        }
        self.db
            .execute("DELETE FROM work WHERE panel=?", [panel as i64])
            .map_err(err)?;
        if how == Expansion::Collapse {
            self.db.execute("WITH RECURSIVE t(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN t ON n.parent=t.id WHERE n.dir=1) DELETE FROM expanded WHERE panel=?2 AND node IN(SELECT id FROM t) AND node!=?3",params![id.0,panel as i64,root.0]).map_err(err)?;
        } else {
            let depth = match how {
                Expansion::One => 1,
                Expansion::Depth(d) => d.max(1) as i64,
                Expansion::All => -1,
                _ => 0,
            };
            self.db
                .execute(
                    "INSERT INTO work VALUES(?,?,?)",
                    params![panel as i64, id.0, depth],
                )
                .map_err(err)?;
        }
        Ok(())
    }
    pub fn next_work(&self, panel: u64) -> Result<Option<(RowId, i64)>> {
        let _timing=fm_contracts::directory_timing::Span::new("next_work",std::path::Path::new(""));
        self.next_ordered_work(panel)
    }

    pub fn finish_work(&self,panel:u64,id:RowId,depth:i64,descend:bool)->Result<()> {
        expansion_work::finish_work_in(&self.db,panel,id,depth,descend)
    }
    pub fn stop_work(&self, panel: u64) -> Result<()> {
        self.db
            .execute("DELETE FROM work WHERE panel=?", [panel as i64])
            .map(|_| ())
            .map_err(err)
    }
    pub fn refresh_queue(&self, panel: u64) -> Result<()> {
        self.db
            .execute(
                "INSERT OR IGNORE INTO work SELECT ?,node,0 FROM expanded WHERE panel=?",
                params![panel as i64, panel as i64],
            )
            .map_err(err)?;
        Ok(())
    }
    pub fn resync_queue(&self, panel: u64) -> Result<()> {
        let root = self.root(panel)?;
        self.db.execute("WITH RECURSIVE t(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN t ON n.parent=t.id WHERE n.dir=1) INSERT OR IGNORE INTO work SELECT ?2,n.id,0 FROM node n WHERE n.id IN(SELECT id FROM t) AND n.dir=1 AND (n.state!=?3 OR EXISTS(SELECT 1 FROM node child WHERE child.parent=n.id))",params![root.0,panel as i64,state_text(&LoadState::Unknown)]).map(|_|()).map_err(err)
    }
    /// Fresh-root-only proof: no descendant directory membership was ever
    /// reusable or materialized, including unavailable cached children. Metadata alone
    /// does not establish membership. No recursive enumeration occurs here.
    /// A descendant-All frontier owns every directory inside target. Enqueue
    /// only the other previously materialized memberships for gap reconciliation.
    /// Pre-enqueueing target descendants with depth0 would shadow inherited All.
    pub(crate) fn reconcile_outside_subtree(&self,panel:u64,target:RowId)->Result<()> {
        let root=self.root(panel)?;
        if root==target || !self.contains(root,target)? {return Err("invalid descendant coverage target".into());}
        self.db.execute("WITH RECURSIVE scope(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN scope s ON n.parent=s.id WHERE n.dir=1), excluded(id) AS(VALUES(?2) UNION ALL SELECT n.id FROM node n JOIN excluded x ON n.parent=x.id WHERE n.dir=1) INSERT OR IGNORE INTO work SELECT ?3,n.id,0 FROM node n WHERE n.id IN(SELECT id FROM scope) AND n.id NOT IN(SELECT id FROM excluded) AND n.dir=1 AND (n.state!=?4 OR EXISTS(SELECT 1 FROM node child WHERE child.parent=n.id))",params![root.0,target.0,panel as i64,state_text(&LoadState::Unknown)]).map(|_|()).map_err(err)
    }
    pub(crate) fn fresh_discovery_root(&self,root:RowId)->Result<bool>{
        self.db.query_row("SELECT NOT EXISTS(SELECT 1 FROM node c WHERE c.parent=?1 AND ((c.dir=1 AND c.state!=?2) OR EXISTS(SELECT 1 FROM node g WHERE g.parent=c.id)))",params![root.0,state_text(&LoadState::Unknown)],|r|r.get(0)).map_err(err)
    }
    pub fn unknown_count(&self, root: RowId) -> Result<usize> {
        self.db.query_row("WITH RECURSIVE t(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN t ON n.parent=t.id WHERE n.dir=1) SELECT count(*) FROM node WHERE id IN(SELECT id FROM t) AND dir=1 AND state=?2",params![root.0,state_text(&LoadState::Unknown)],|r|r.get(0)).map_err(err)
    }
    pub fn db_enqueue_refresh(&self, panel: u64, id: RowId) -> Result<()> {
        self.db
            .execute(
                "INSERT OR IGNORE INTO work VALUES(?,?,0)",
                params![panel as i64, id.0],
            )
            .map(|_| ())
            .map_err(err)
    }
    pub fn project(&mut self,panel:u64,options:&ViewOptions,anchor:Option<RowId>,fallback:usize)->Result<(usize,usize,usize,usize)>{
        self.project_interruptible(panel,options,anchor,fallback,None)?.ok_or_else(||"unexpected projection yield without control".into())
    }
    pub(crate) fn native_page_order(&self, options: &ViewOptions) -> Option<crate::date_first_page::Order> {
        self.native_date_display.then_some(()).and_then(|()| crate::date_first_page::Order::for_options(options))
    }
    pub(crate) fn native_date_order(&self, options: &ViewOptions) -> Option<crate::date_first_page::Order> {
        self.native_page_order(options).filter(|_| options.sort != SortKey::Name)
    }
    pub(crate) fn project_interruptible(&mut self,panel:u64,options:&ViewOptions,anchor:Option<RowId>,fallback:usize,control:Option<projection_control::Control>)->Result<Option<(usize,usize,usize,usize)>> {
        self.project_with_branch(panel, options, anchor, fallback, control, None)
    }
    pub(crate) fn project_with_branch(
        &mut self, panel: u64, options: &ViewOptions, anchor: Option<RowId>, fallback: usize,
        control: Option<projection_control::Control>, branch: Option<&branch_projection::BranchProjection>,
    ) -> Result<Option<(usize, usize, usize, usize)>> {
        let root = self.root(panel)?;
        if options.sort == SortKey::Tags { self.tags.borrow_mut().current(&self.db)?; }
        let _timing=fm_contracts::directory_timing::Span::new("project_sort",std::path::Path::new(""));
        let root_file=self.entry(root)?.file;
        let size_epoch=self.folder_size_clock().current(root);
        let size_values=if options.sort==SortKey::Size {size_epoch.map(|e|self.folder_sizes.borrow_mut().snapshot(panel,&root_file,e)).unwrap_or_default()}else{Vec::new()};
        let order = crate::view_projection::order_clause_with_folder_sizes(
            options.sort,
            options.descending,
            options.grouping,
        );
        let native_date_order = self.native_date_order(options).map(|_| {
            crate::view_projection::native_date_order(options.sort, options.descending, options.grouping)
        });
        let tx = self.db.transaction().map_err(err)?;
        let yielded=std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut retained=None;
        let mut observed=None;
        let mut reused=false;
        let mut resident = None;
        let previous = self.projection_reuse.resident.take();
        let revision = self.projection_reuse.node_revision();
        let filter = crate::local_filter::bind(&tx, options)?;
        let result:rusqlite::Result<(usize,usize,usize,usize)> = {
        let _progress=projection_control::Guard::install(&tx,control,yielded.clone()).map_err(err)?;
        (|| {
        if let Some(branch) = branch {
            if let Some(total) = branch.apply(&tx, panel, options, self.projection_reuse.node_revision())? {
                return Self::summarize_selection(&tx, panel, anchor, fallback, total);
            }
        }
        if let Some(mut current) = previous
            && let Some((rows, total)) = current.counts_if_current(&tx, panel, root, revision, options)?
        {
            let _phase = fm_contracts::directory_timing::Span::new("project_confirmed", Path::new(""));
            resident = Some(current);
            return Self::summarize_visible(&tx, panel, anchor, fallback, total, rows);
        }
        let candidate=if options.sort==SortKey::Size {None}else{self.projection_reuse.candidate(&tx,panel,root,options)?};
        reused=candidate.is_some() && candidate==self.projection_reuse.key;
        // A flat unfiltered projection can never compare a cached descendant.
        // Resolve this once inside the guarded transaction, for keys and rows alike.
        let direct_children=!reused && options.query.is_none() && options.filter.is_empty()
            && !tx.query_row("SELECT EXISTS(SELECT 1 FROM expanded WHERE panel=?1 AND node!=?2)",
                params![panel as i64,root.0],|r|r.get::<_,bool>(0))?;
        if options.sort==SortKey::Size {crate::folder_size_order::prepare(&tx,root,&size_values,direct_children)?;}
        {let _phase=fm_contracts::directory_timing::Span::new("project_clear_visible",Path::new(""));
        tx.execute("DELETE FROM visible WHERE panel=?", [panel as i64])?;}
        let fill=fm_contracts::directory_timing::Span::new("project_fill_visible",Path::new(""));
        let patterns_arg: String = options.allowed_file_patterns.join(";");
        let has_patterns = !patterns_arg.is_empty();
        let (total, rows): (usize, usize);
        if reused {
            rows = tx.execute("INSERT INTO visible SELECT ?1,seq,node,depth FROM projection_reuse ORDER BY seq",[panel as i64])?;
            total = rows;
        } else if let Some(text) = &options.query {
            // Apply every constraint before counting, sorting or paging. Never
            // traverse reparse points. Both depths share the very same WHERE.
            let (cte, source) = if options.query_subtree {
                // Only directories can own children. Keep the recursive set
                // small even on an unfiltered search with many thousands of
                // files. Links themselves may match, their targets never do.
                ("WITH RECURSIVE folders(folder_id) AS (
                    VALUES(?1) UNION SELECT n.id FROM node n
                    JOIN folders f ON n.parent=f.folder_id WHERE n.dir=1 AND n.link=0
                ) ", "WHERE n.parent IN (SELECT folder_id FROM folders)")
            } else { ("", "WHERE n.parent=?1") };
            let literal = if filter.is_none() || crate::local_filter::literal(options) {text.to_lowercase()} else {String::new()};
            let extra = if filter.is_some() {
                " AND fm_folder_result(n.name,n.dir,n.size,n.modified,n.volume,n.object,n.path)"
            } else {""};
            let selected = format!("FROM node n {source}
                AND (?2='' OR instr(n.key,?2)>0) AND (?3 OR (coalesce(json_extract(n.details,'$.attributes'),0)&2)=0)
                AND (?4='' OR fm_matches_patterns(n.dir,n.key,?4)){extra}");
            // temp_store is MEMORY. Bound the transient ID list, not the
            // results. A larger source uses the same exact WHERE twice.
            let large_source = if options.query_subtree {
                tx.query_row("SELECT EXISTS(SELECT 1 FROM node LIMIT 1 OFFSET 65536)",
                    [], |r| r.get::<_,bool>(0))?
            } else {
                tx.query_row("SELECT EXISTS(SELECT 1 FROM node WHERE parent=? LIMIT 1 OFFSET 65536)",
                    [root.0], |r| r.get::<_,bool>(0))?
            };
            if large_source {
                total=tx.query_row(&format!("{cte}SELECT count(*) {selected}"),params![root.0,literal,options.show_hidden,&patterns_arg],|r|r.get(0))?;
                rows = if total <= options.query_offset { 0 } else {
                    tx.execute(&format!("{cte}INSERT INTO visible SELECT ?5,row_number() OVER(ORDER BY {order})-1,id,0 FROM
                        (SELECT n.* {selected} ORDER BY {order} LIMIT ?6 OFFSET ?7)"),
                        params![root.0,literal,options.show_hidden,&patterns_arg,panel as i64,MAX_PAGE as i64,options.query_offset as i64])?
                };
            } else {
                // Keep only the matched IDs for this transaction. Counting and
                // paging must agree even if the requested offset is past the end.
                // Re-evaluating an extension or regex predicate on every file costs
                // more than sorting the page itself.
                let prefix = if cte.is_empty() { "WITH " } else { ", " };
                let sql = format!("{cte}{prefix} hits(hit) AS MATERIALIZED (SELECT n.id {selected}),
                    page AS (SELECT id,row_number() OVER(ORDER BY {order})-1 AS seq FROM
                      (SELECT * FROM node WHERE id IN (SELECT hit FROM hits) ORDER BY {order} LIMIT ?5 OFFSET ?6))
                    SELECT c.total, page.id FROM (SELECT count(*) AS total FROM hits) c
                    LEFT JOIN page ON 1 ORDER BY page.seq");
                let mut stmt = tx.prepare(&sql)?;
                let mut found = stmt.query(params![root.0, literal, options.show_hidden, &patterns_arg,
                    MAX_PAGE as i64,options.query_offset as i64])?;
                let first = found.next()?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                total = first.get(0)?;
                let mut count = 0usize;
                if let Some(first_id) = first.get::<_,Option<i64>>(1)? {
                    let mut insert = tx.prepare("INSERT INTO visible VALUES(?1,?2,?3,0)")?;
                    insert.execute(params![panel as i64, 0_i64, first_id])?;
                    count += 1;
                    while let Some(row) = found.next()? {
                        insert.execute(params![panel as i64, count as i64, row.get::<_, i64>(1)?])?;
                        count += 1;
                    }
                }
                rows = count;
            }
        } else if direct_children {
            // An ordinary directory has no visible descendants. Do not visit,
            // rank or construct recursive ord strings for its cached subtrees.
            // The exact existing comparator, hidden predicate and stable RowId
            // tie-break still order the complete direct membership before paging.
            let order = native_date_order.as_deref().unwrap_or(&order);
            if has_patterns {
                rows = insert_flat_rows_filtered(&tx, root, panel, options.show_hidden, &patterns_arg, order)?;
            } else {
                #[cfg(windows)]
                let ordered = if options.sort == SortKey::Name && !options.descending {
                    self.fresh_name_order.as_ref().filter(|proof|
                        proof.root == root && proof.revision != u64::MAX
                        && proof.revision == self.projection_reuse.node_revision()
                        && proof.order.matches(options.grouping))
                        .filter(|proof| tx.pragma_query_value(None, "data_version", |r| r.get::<_, i64>(0)).is_ok_and(|v| v == proof.data_version))
                } else { None };
                #[cfg(windows)]
                if let Some(proof) = ordered {
                    let first = if options.show_hidden || !proof.order.has_hidden {
                        let (first, last) = tx.query_row("SELECT
                            (SELECT id FROM node WHERE parent=?1 ORDER BY id LIMIT 1),
                            (SELECT id FROM node WHERE parent=?1 ORDER BY id DESC LIMIT 1)",
                            [root.0], |row| Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, Option<i64>>(1)?)))?;
                        first.zip(last).filter(|(first, last)| last - first + 1 == proof.count as i64)
                            .map(|(first, _)| first)
                    } else { None };
                    if let Some(first) = first {
                        rows = tx.execute("INSERT INTO visible SELECT ?2,id-?3,id,0 FROM node WHERE parent=?1 ORDER BY id",
                            params![root.0, panel as i64, first])?;
                    } else {
                        rows = tx.execute("INSERT INTO visible SELECT ?2,row_number() OVER(ORDER BY id)-1,id,0
                            FROM node WHERE parent=?1 AND (?3 OR (coalesce(json_extract(details,'$.attributes'),0)&2)=0)",
                            params![root.0,panel as i64,options.show_hidden])?;
                    }
                } else {
                    rows = insert_flat_rows(&tx, root, panel, options.show_hidden, order)?;
                }
                #[cfg(not(windows))]
                { rows = insert_flat_rows(&tx, root, panel, options.show_hidden, order)?; }
            }
            total = rows;
        } else if options.filter.is_empty() {
            let append = || expanded_projection::append(&tx, panel, root, options, &patterns_arg, &order, _progress.as_ref());
            #[cfg(test)]
            let tree_rows = if self.projection_reuse.enabled { append()? } else { None };
            #[cfg(not(test))]
            let tree_rows = append()?;
            if let Some(count) = tree_rows {
                rows = count;
            } else {
                // Build the hierarchy from expanded directories, not every file leaf.
                // Rank direct children with the unchanged comparator; directory prefixes
                // produce exactly the existing depth-first order without per-file
                // recursive traversal or expanded-membership probes.
                let sql=format!("WITH RECURSIVE parents(id) AS(VALUES(?1) UNION ALL
                    SELECT n.id FROM node n JOIN parents p ON n.parent=p.id
                    WHERE n.dir=1 AND EXISTS(SELECT 1 FROM expanded WHERE panel=?2 AND node=n.id)
                      AND (?3 OR (coalesce(json_extract(n.details,'$.attributes'),0)&2)=0)),
                    ranked AS(SELECT id,parent,dir,row_number() OVER(PARTITION BY parent ORDER BY {order}) rn
                    FROM node WHERE parent IN(SELECT id FROM parents)
                      AND (?3 OR (coalesce(json_extract(details,'$.attributes'),0)&2)=0)
                      AND (?4='' OR fm_matches_patterns(dir,key,?4))),
                    dirs(id,depth,ord) AS(SELECT ?1,-1,'' UNION ALL
                    SELECT n.id,d.depth+1,d.ord||printf('%012d',n.rn)||'/' FROM ranked n JOIN dirs d ON n.parent=d.id
                    WHERE n.dir=1 AND EXISTS(SELECT 1 FROM expanded WHERE panel=?2 AND node=n.id))
                    INSERT INTO visible SELECT ?2,row_number() OVER(ORDER BY d.ord||printf('%012d',n.rn))-1,n.id,d.depth+1
                    FROM ranked n JOIN dirs d ON n.parent=d.id");
                rows = tx.execute(&sql,params![root.0,panel as i64,options.show_hidden,&patterns_arg])?;
            }
            total = rows;
        } else {
            // Without a filter, only expanded parents contribute visible rows.
            // Do not sort cached descendants of collapsed siblings. Filtering
            // still searches the full cached scope and keeps matching ancestors.
            let sql=format!("WITH RECURSIVE scope(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN scope s ON n.parent=s.id WHERE (?4 OR (coalesce(json_extract(n.details,'$.attributes'),0)&2)=0) AND (?5='' OR fm_matches_patterns(n.dir,n.key,?5)) AND (s.id=?1 OR ?3!='' OR EXISTS(SELECT 1 FROM expanded WHERE panel=?2 AND node=s.id))),
                keep(id) AS(SELECT id FROM node WHERE id IN(SELECT id FROM scope) AND instr(key,?3)>0 UNION SELECT n.parent FROM node n JOIN keep k ON n.id=k.id WHERE n.parent IS NOT NULL),
                ranked AS(SELECT n.id,n.parent,row_number() OVER(PARTITION BY parent ORDER BY {order}) rn FROM node n WHERE id IN(SELECT id FROM scope)),
                tree(id,depth,ord) AS(SELECT id,0,printf('%012d',rn) FROM ranked WHERE parent=?1 AND (?3='' OR id IN(SELECT id FROM keep))
                UNION ALL SELECT n.id,t.depth+1,t.ord||'/'||printf('%012d',n.rn) FROM ranked n JOIN tree t ON n.parent=t.id
                WHERE (EXISTS(SELECT 1 FROM expanded WHERE panel=?2 AND node=t.id) OR ?3!='') AND (?3='' OR n.id IN(SELECT id FROM keep)))
                INSERT INTO visible SELECT ?2,row_number() OVER(ORDER BY ord)-1,id,depth FROM tree");
            rows = tx.execute(
                &sql,
                params![root.0, panel as i64, options.filter.to_lowercase(), options.show_hidden, &patterns_arg],
            )
            ?;
            total = rows;
        }
        drop(fill);
        if !reused && candidate.is_some() && candidate==self.projection_reuse.seen && total<=projection_reuse::MAX_ROWS {
            let _retain=fm_contracts::directory_timing::Span::new("project_retain",Path::new(""));
            tx.execute("DELETE FROM projection_reuse",[])?;
            tx.execute("INSERT INTO projection_reuse SELECT seq,node,depth FROM visible WHERE panel=? ORDER BY seq",[panel as i64])?;
            retained=candidate.clone();
        }
        // Neither an intermediate/fallback projection nor a failed transaction
        // may admit a complete input. Record only after summary and commit succeed.
        if total<=projection_reuse::MAX_ROWS {observed=candidate;}
        resident = resident_projection::Resident::remember(&tx, root, panel, revision, options, rows, total)?;
        let _summary=fm_contracts::directory_timing::Span::new("project_summary",Path::new(""));
        Self::summarize_visible(&tx, panel, anchor, fallback, total, rows)
        })()
        }; // unregister callback before commit or rollback, including errors
        drop(filter);
        match result {
            Ok(value)=>{
                if options.sort==SortKey::Size && !crate::folder_size_order::still_valid(&size_values) {drop(tx);return Ok(None);}
                tx.commit().map_err(err)?;
                self.projection_reuse.resident = resident;
                if let Some(key)=observed {self.projection_reuse.seen=Some(key);}
                if let Some(key)=retained {self.projection_reuse.key=Some(key);}
                #[cfg(test)] if reused {self.projection_reuse.hits+=1;}
                if fm_contracts::directory_timing::enabled() {fm_contracts::directory_timing::emit("project_reuse",Path::new(""),serde_json::json!({"hit":reused,"rows":value.0}));}
                Ok(Some(value))},
            Err(error)=>{
                let interrupted=yielded.load(std::sync::atomic::Ordering::Acquire)
                    && matches!(&error,rusqlite::Error::SqliteFailure(code,_) if code.code==rusqlite::ErrorCode::OperationInterrupted);
                // SQLite can auto-rollback interrupted writes. finish() also
                // rolls back read/prepare interruptions; never swallow failure.
                tx.finish().map_err(err)?;
                if interrupted {Ok(None)} else {Err(err(error))}
            }
        }
    }
    pub fn page(&self, panel: u64, start: usize) -> Result<Vec<DirectoryRow>> {
        let mut s=self.db.prepare("SELECT n.path,n.name,n.volume,n.object,n.dir,n.link,n.size,n.modified,n.id,v.depth,
            EXISTS(SELECT 1 FROM expanded WHERE panel=?1 AND node=n.id),EXISTS(SELECT 1 FROM selection WHERE panel=?1 AND node=n.id),n.available,n.state,n.details
            FROM visible v JOIN node n ON n.id=v.node WHERE v.panel=?1 AND v.seq>=?2 ORDER BY v.seq LIMIT ?3").map_err(err)?;
        let mapped = s
            .query_map(
                params![panel as i64, start as i64, (DIRECTORY_PAGE + 1) as i64],
                |r| {
                    Ok(DirectoryRow {
                        tree_lines: None,
                        id: RowId(r.get(8)?),
                        entry: entry_row(r)?,
                        depth: r.get(9)?,
                        expanded: r.get(10)?,
                        selected: r.get(11)?,
                        available: r.get(12)?,
                        state: state_read(r.get(13)?),
                    })
                },
            )
            .map_err(err)?;
        let mut rows = Vec::new();
        let mut bytes = 0;
        let mut next_depth = None;
        for r in mapped {
            let row = r.map_err(err)?;
            if rows.len() == DIRECTORY_PAGE {
                next_depth = Some(row.depth);
                break;
            }
            let size = raw(&row.entry.file.path).len() * 3
                + row.entry.name.len() * 6
                + state_text(&row.state).len() * 6
                + row.entry.details.verification.notice().map_or(0,|s|s.len()*6)
                + 512;
            if size > MAX_FRAME_BYTES {
                return Err("one directory display row exceeds message limit".into());
            }
            if bytes + size > MAX_FRAME_BYTES {
                next_depth = Some(row.depth);
                break;
            }
            bytes += size;
            rows.push(row);
        }
        // Optional visual metadata must never withhold an otherwise valid page.
        let _ = tree_lines::annotate(&self.db, panel as i64, start, &mut rows, next_depth);
        Ok(rows)
    }
    /// Selection changes do not change ordering, filtering or membership. Reuse the
    /// accepted projection instead of sorting/reinserting every directory row.
    pub fn selection_summary(
        &self,
        panel: u64,
        anchor: Option<RowId>,
        fallback: usize,
        total: usize,
    ) -> Result<(usize, usize, usize, usize)> {
        Self::summarize_selection(&self.db, panel, anchor, fallback, total).map_err(err)
    }
    fn summarize_selection(
        db: &Connection, panel: u64, anchor: Option<RowId>, fallback: usize, total: usize,
    ) -> rusqlite::Result<(usize, usize, usize, usize)> {
        let rows: usize = db
            .query_row(
                "SELECT count(*) FROM visible WHERE panel=?",
                [panel as i64],
                |r| r.get(0),
            )?;
        Self::summarize_visible(db, panel, anchor, fallback, total, rows)
    }
    fn summarize_visible(
        db: &Connection, panel: u64, anchor: Option<RowId>, fallback: usize, total: usize, rows: usize,
    ) -> rusqlite::Result<(usize, usize, usize, usize)> {
        let selected: usize = db
            .query_row(
                "SELECT count(*) FROM selection WHERE panel=?",
                [panel as i64],
                |r| r.get(0),
            )?;
        let index=match anchor {
            Some(id)=>db.query_row("WITH RECURSIVE ancestors(id,level) AS(VALUES(?,0) UNION ALL SELECT n.parent,a.level+1 FROM node n JOIN ancestors a ON n.id=a.id WHERE n.parent IS NOT NULL) SELECT v.seq FROM ancestors a CROSS JOIN visible v ON a.id=v.node WHERE v.panel=? ORDER BY a.level LIMIT 1",params![id.0,panel as i64],|r|r.get(0)).optional()?,
            None=>None,
        };
        Ok((
            rows,
            total,
            selected,
            index.unwrap_or(fallback.min(rows.saturating_sub(1))),
        ))
    }
    /// Read the selected catalog rows only. No enumeration, metadata demand or
    /// filesystem work is started by footer presentation, including Select All.
    pub fn selection_size(&self, panel: u64) -> Result<SelectionSize> {
        let mut statement = self.db.prepare(
            "SELECT n.size,n.dir,n.link,n.available,n.details,n.volume,n.object
             FROM selection s JOIN node n ON n.id=s.node WHERE s.panel=?",
        ).map_err(err)?;
        let mut rows = statement.query([panel as i64]).map_err(err)?;
        let mut total = SelectionSize::default();
        while let Some(row) = rows.next().map_err(err)? {
            let directory: bool = row.get(1).map_err(err)?;
            let link: bool = row.get(2).map_err(err)?;
            let available: bool = row.get(3).map_err(err)?;
            let raw = row.get_ref(4).map_err(err)?.as_str().map_err(err)?;
            let details = raw.trim_start().starts_with('{')
                .then(|| serde_json::from_str::<EntryDetails>(raw).ok()).flatten();
            if directory {
                total.folders += 1;
                // Automatic folder measurements still require a verified identity.
                if total.folder_ids.len() < 64 && available && !link
                    && details.is_some_and(|d| d.verification.verified())
                {
                    total.folder_ids.push(FileId {
                        volume: row.get::<_, i64>(5).map_err(err)? as u64,
                        object: row.get::<_, i64>(6).map_err(err)? as u64,
                    });
                }
            } else if details.as_ref().is_some_and(|d| SelectionSize::has_display_size(d, available, link)) {
                total.files += 1;
                let bytes = row.get::<_, i64>(0).map_err(err)? as u64;
                if let Some(sum) = total.bytes.checked_add(bytes) {
                    total.bytes = sum;
                } else {
                    total.overflow = true;
                }
            } else {
                total.unknown_files += 1;
            }
        }
        Ok(total)
    }
    pub fn select(&mut self, panel: u64, command: SelectionCommand) -> Result<()> {
        let command = match command {
            SelectionCommand::Index { index, toggle } => SelectionCommand::One {
                row: self.row_at(panel, index)?,
                toggle,
            },
            SelectionCommand::RangeFrom {
                anchor,
                end,
                additive,
            } => SelectionCommand::Range {
                start: self.index_of(panel, anchor)?.unwrap_or(end),
                end,
                additive,
            },
            other => other,
        };
        let tx = self.db.transaction().map_err(err)?;
        match command {
            SelectionCommand::Clear => {
                tx.execute("DELETE FROM selection WHERE panel=?", [panel as i64])
                    .map_err(err)?;
            }
            SelectionCommand::All => {
                tx.execute("DELETE FROM selection WHERE panel=?", [panel as i64])
                    .map_err(err)?;
                tx.execute(
                    "INSERT INTO selection SELECT panel,node FROM visible WHERE panel=?",
                    [panel as i64],
                )
                .map_err(err)?;
            }
            SelectionCommand::One { row, toggle } => {
                let visible: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM visible WHERE panel=? AND node=?)",
                        params![panel as i64, row.0],
                        |r| r.get(0),
                    )
                    .map_err(err)?;
                if !visible {
                    return Err("selection row no longer visible".into());
                }
                let selected: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM selection WHERE panel=? AND node=?)",
                        params![panel as i64, row.0],
                        |r| r.get(0),
                    )
                    .map_err(err)?;
                if !toggle {
                    tx.execute("DELETE FROM selection WHERE panel=?", [panel as i64])
                        .map_err(err)?;
                }
                if toggle && selected {
                    tx.execute(
                        "DELETE FROM selection WHERE panel=? AND node=?",
                        params![panel as i64, row.0],
                    )
                    .map_err(err)?;
                } else {
                    tx.execute(
                        "INSERT OR IGNORE INTO selection VALUES(?,?)",
                        params![panel as i64, row.0],
                    )
                    .map_err(err)?;
                }
            }
            SelectionCommand::Range {
                start,
                end,
                additive,
            } => {
                if !additive {
                    tx.execute("DELETE FROM selection WHERE panel=?", [panel as i64])
                        .map_err(err)?;
                }
                tx.execute("INSERT OR IGNORE INTO selection SELECT panel,node FROM visible WHERE panel=? AND seq BETWEEN ? AND ?",params![panel as i64,start.min(end) as i64,start.max(end) as i64]).map_err(err)?;
            }
            SelectionCommand::Indices {indices,mode,..} => {
                if indices.len()>DIRECTORY_MARQUEE_LIMIT {return Err("rectangle selection exceeds viewport budget".into());}
                let mut nodes=std::collections::BTreeSet::new();
                for index in indices {
                    let index=i64::try_from(index).map_err(|_|"rectangle index exceeds range".to_string())?;
                    let row:i64=tx.query_row("SELECT node FROM visible WHERE panel=? AND seq=?",params![panel as i64,index],|r|r.get(0)).map_err(err)?;
                    nodes.insert(row);
                }
                if mode==SelectionMode::Replace {tx.execute("DELETE FROM selection WHERE panel=?",[panel as i64]).map_err(err)?;}
                for row in nodes {
                    let removed=if mode==SelectionMode::Toggle {tx.execute("DELETE FROM selection WHERE panel=? AND node=?",params![panel as i64,row]).map_err(err)?}else{0};
                    if removed==0 {tx.execute("INSERT OR IGNORE INTO selection VALUES(?,?)",params![panel as i64,row]).map_err(err)?;}
                }
            }
            SelectionCommand::Index { .. } | SelectionCommand::RangeFrom { .. } => unreachable!(),
        }
        tx.commit().map_err(err)
    }
    pub fn row_at(&self, panel: u64, index: usize) -> Result<RowId> {
        self.db
            .query_row(
                "SELECT node FROM visible WHERE panel=? AND seq=?",
                params![panel as i64, index as i64],
                |r| r.get(0),
            )
            .map(RowId)
            .map_err(err)
    }
    pub fn index_of(&self, panel: u64, row: RowId) -> Result<Option<usize>> {
        self.db
            .query_row(
                "SELECT seq FROM visible WHERE panel=? AND node=?",
                params![panel as i64, row.0],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)
    }
    pub fn capture(&self, panel: u64, one: Option<RowId>) -> Result<Vec<LocatedFile>> {
        let count: usize = if one.is_some() {
            1
        } else {
            self.db
                .query_row(
                    "SELECT count(*) FROM selection WHERE panel=?",
                    [panel as i64],
                    |r| r.get(0),
                )
                .map_err(err)?
        };
        if count > DIRECTORY_OPERATION_LIMIT {
            return Err(format!(
                "{count} selected; operation limit {DIRECTORY_OPERATION_LIMIT}; no partial execution"
            ));
        }
        let mut s=self.db.prepare("SELECT n.path,n.volume,n.object,n.available FROM node n WHERE (?2 IS NULL AND id IN(SELECT node FROM selection WHERE panel=?1)) OR (id=?2 AND id IN(SELECT node FROM visible WHERE panel=?1)) ORDER BY n.id").map_err(err)?;
        let rows = s
            .query_map(params![panel as i64, one.map(|i| i.0)], |r| {
                Ok((
                    LocatedFile {
                        path: path(r.get(0)?),
                        id: FileId {
                            volume: r.get::<_, i64>(1)? as u64,
                            object: r.get::<_, i64>(2)? as u64,
                        },
                    },
                    r.get::<_, bool>(3)?,
                ))
            })
            .map_err(err)?;
        let mut files = Vec::with_capacity(count);
        let mut bytes = 0;
        for r in rows {
            let (f, available) = r.map_err(err)?;
            if !available {
                return Err("selected entry unavailable; refresh required".into());
            }
            bytes += raw(&f.path).len() * 3 + 128;
            if bytes > MAX_FRAME_BYTES {
                return Err("captured sources exceed bounded message; no partial execution".into());
            }
            files.push(f);
        }
        if files.len() != count {
            return Err("captured selection changed; no partial execution".into());
        }
        Ok(files)
    }
    pub fn affected(&self, changed: &Path) -> Result<Vec<RowId>> {
        let mut s = self
            .db
            .prepare("SELECT id FROM node WHERE dir=1 AND (path=?1 OR path=?2)")
            .map_err(err)?;
        s.query_map(
            params![raw(changed), raw(changed.parent().unwrap_or(changed))],
            |r| Ok(RowId(r.get(0)?)),
        )
        .map_err(err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(err)
    }
    pub(crate) fn directories_at(&self, path: &Path) -> Result<Vec<RowId>> {
        let mut stmt = self.db.prepare("SELECT id FROM node WHERE dir=1 AND path=?").map_err(err)?;
        stmt.query_map([raw(path)], |row| Ok(RowId(row.get(0)?))).map_err(err)?
            .collect::<std::result::Result<Vec<_>, _>>().map_err(err)
    }
    pub fn contains(&self, root: RowId, id: RowId) -> Result<bool> {
        // Completed recursive scans ask this for each affected panel. Walk the
        // one parent lineage rather than enumerating every known descendant.
        // UNION also terminates safely if a corrupt cache contains a parent cycle.
        self.db.query_row("WITH RECURSIVE lineage(id) AS(VALUES(?2) UNION SELECT n.parent FROM node n JOIN lineage l ON n.id=l.id WHERE n.parent IS NOT NULL) SELECT EXISTS(SELECT 1 FROM lineage WHERE id=?1)",params![root.0,id.0],|r|r.get(0)).map_err(err)
    }
    pub fn cache_bytes(&self) -> Result<u64> {
        self.db.query_row("SELECT page_count * page_size FROM pragma_page_count, pragma_page_size",
            [], |row| row.get(0)).map_err(err)
    }
    pub fn details(&self, id: RowId) -> Result<String> {
        let entry = self.entry(id)?;
        let state = self.state(id)?;
        let heading = format!("文件夹\n{}", entry.file.path.display());
        match state {
            LoadState::Complete | LoadState::Empty | LoadState::Partial(_) => {
                let (files, folders): (usize, usize) = self.db.query_row(
                    "SELECT coalesce(sum(dir=0),0),coalesce(sum(dir=1),0) FROM node WHERE parent=? AND available=1",
                    [id.0], |row| Ok((row.get(0)?, row.get(1)?)),
                ).map_err(err)?;
                let suffix = if matches!(state, LoadState::Partial(_)) { "\n部分内容未能读取，可在读取详情中查看原因。" } else { "" };
                Ok(format!("{heading}\n当前记录：{files} 个文件，{folders} 个文件夹{suffix}"))
            }
            LoadState::Loading => Ok(format!("{heading}\n正在读取文件夹内容…")),
            LoadState::Failed(_) => Ok(format!("{heading}\n无法读取文件夹内容，可在读取详情中查看原因。")),
            LoadState::Cancelled => Ok(format!("{heading}\n读取已取消。")),
            LoadState::Unknown => Ok(format!("{heading}\n打开此文件夹以查看内容。")),
        }
    }
}
fn entry_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        // Older object records can omit fields. Serde also accepts sequences
        // for structs, so [] would otherwise default to HandleVerified.
        details: {
            let json: String = r.get("details")?;
            json.trim_start().starts_with('{').then(|| serde_json::from_str(&json).ok())
                .flatten().unwrap_or_else(|| EntryDetails {
                    verification: EntryVerification::Failed("缓存信息损坏，请刷新".into()),
                    ..Default::default()
                })
        },
        file: LocatedFile {
            path: path(r.get(0)?),
            id: FileId {
                volume: r.get::<_, i64>(2)? as u64,
                object: r.get::<_, i64>(3)? as u64,
            },
        },
        name: r.get(1)?,
        is_dir: r.get(4)?,
        is_link: r.get(5)?,
        size: r.get::<_, i64>(6)? as u64,
        modified_ms: r.get::<_, i64>(7)? as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
    static NONCE: AtomicU64 = AtomicU64::new(0);
    pub(super) struct Sample(pub(super) PathBuf);
    impl Sample {
        pub(super) fn new() -> Self {
            let p = std::env::temp_dir().join(format!(
                "fm-m2-catalog-{}-{}",
                std::process::id(),
                NONCE.fetch_add(1, AtomicOrdering::Relaxed)
            ));
            fs::create_dir(&p).unwrap();
            Self(p)
        }
        pub(super) fn catalog(&self) -> Catalog {
            Catalog::open(&self.0.join("cache.sqlite")).unwrap()
        }
        pub(super) fn root(&self) -> PathBuf {
            let p = self.0.join("root");
            fs::create_dir(&p).unwrap();
            p
        }
    }
    impl Drop for Sample {
        fn drop(&mut self) {
            assert_eq!(self.0.parent(), Some(std::env::temp_dir().as_path()));
            assert!(
                self.0
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("fm-m2-catalog-")
            );
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn list(c: &mut Catalog, p: u64) -> Vec<DirectoryRow> {
        c.project(p, &ViewOptions::default(), None, 0).unwrap();
        c.page(p, 0).unwrap()
    }
    fn expand(c: &mut Catalog, p: u64, id: RowId, how: Expansion) {
        c.enqueue_expansion(p, id, how).unwrap();
        while let Some((n, d)) = c.next_work(p).unwrap() {
            c.scan(n, &Cancel::default()).unwrap();
            let descend = !c.entry(n).unwrap().is_link
                && !matches!(
                    c.state(n).unwrap(),
                    LoadState::Failed(_) | LoadState::Cancelled
                );
            c.finish_work(p, n, d, descend).unwrap();
        }
    }

    #[test]
    fn marquee_atomic_modes_validate_every_index_before_mutation() {
        let sample=Sample::new();let root=sample.root();for n in 0..5 {fs::write(root.join(format!("{n}.txt")),b"owned").unwrap();}
        let mut c=sample.catalog();let node=c.open_panel(1,&root).unwrap();c.scan(node,&Cancel::default()).unwrap();let _=list(&mut c,1);
        let selected=|c:&Catalog|c.page(1,0).unwrap().into_iter().enumerate().filter(|(_,r)|r.selected).map(|(i,_)|i).collect::<Vec<_>>();
        c.select(1,SelectionCommand::Indices{indices:vec![0,2,4],mode:SelectionMode::Replace,expected_selection_revision:0}).unwrap();assert_eq!(selected(&c),vec![0,2,4]);
        c.select(1,SelectionCommand::Indices{indices:vec![2,3],mode:SelectionMode::Toggle,expected_selection_revision:1}).unwrap();assert_eq!(selected(&c),vec![0,3,4]);
        c.select(1,SelectionCommand::Indices{indices:vec![1],mode:SelectionMode::Add,expected_selection_revision:2}).unwrap();assert_eq!(selected(&c),vec![0,1,3,4]);
        assert!(c.select(1,SelectionCommand::Indices{indices:vec![0,99],mode:SelectionMode::Replace,expected_selection_revision:3}).is_err());assert_eq!(selected(&c),vec![0,1,3,4]);
        assert!(c.select(1,SelectionCommand::Indices{indices:vec![0;DIRECTORY_MARQUEE_LIMIT+1],mode:SelectionMode::Replace,expected_selection_revision:3}).is_err());assert_eq!(selected(&c),vec![0,1,3,4]);
        c.select(1,SelectionCommand::Indices{indices:vec![1,1],mode:SelectionMode::Toggle,expected_selection_revision:3}).unwrap();assert_eq!(selected(&c),vec![0,3,4]);
    }
    #[test]
    fn root_relocation_preserves_rows_selection_expansion_and_anchor() {
        let sample = Sample::new();
        let root = sample.root();
        fs::create_dir(root.join("child")).unwrap();
        fs::write(root.join("child/selected.txt"), b"selected").unwrap();
        let mut c = sample.catalog();
        let id = c.open_panel(1, &root).unwrap();
        expand(&mut c, 1, id, Expansion::All);
        let before = list(&mut c, 1);
        let child = before
            .iter()
            .find(|r| r.entry.name == "selected.txt")
            .unwrap()
            .clone();
        c.select(
            1,
            SelectionCommand::One {
                row: child.id,
                toggle: false,
            },
        )
        .unwrap();
        let previous = c.entry(id).unwrap().file;
        let new = sample.0.join("renamed");
        fs::rename(&root, &new).unwrap();
        let bound = fm_platform_windows::locate(&new).unwrap();
        c.rebind_panel(1, &previous, &bound, &Cancel::default())
            .unwrap();
        let (_, _, _, anchor) = c
            .project(1, &ViewOptions::default(), Some(child.id), 0)
            .unwrap();
        let after = c.page(1, 0).unwrap();
        let selected = after.iter().find(|r| r.id == child.id).unwrap();
        assert!(selected.selected);
        assert_eq!(selected.entry.file.id, child.entry.file.id);
        assert_eq!(selected.entry.file.path, new.join("child/selected.txt"));
        assert_eq!(anchor, 1);
        c.refresh_queue(1).unwrap();
        while let Some((n, d)) = c.next_work(1).unwrap() {
            c.scan(n, &Cancel::default()).unwrap();
            c.finish_work(1, n, d, true).unwrap();
        }
        assert!(
            list(&mut c, 1)
                .iter()
                .any(|r| r.id == child.id && r.selected)
        );
        fs::rename(&new, &root).unwrap();
        c.rebind_panel(1, &bound, &previous, &Cancel::default())
            .unwrap();
        assert_eq!(c.entry(child.id).unwrap().file, child.entry.file);
        let stale = LocatedFile {
            id: FileId {
                volume: 0,
                object: 0,
            },
            path: root,
        };
        assert!(
            c.rebind_panel(1, &stale, &bound, &Cancel::default())
                .is_err()
        );
    }
    #[test]
    fn atomic_cancel_failure_and_empty_are_distinct() {
        let sample = Sample::new();
        let root = sample.root();
        fs::write(root.join("old.txt"), b"old").unwrap();
        let mut c = sample.catalog();
        let id = c.open_panel(1, &root).unwrap();
        c.scan(id, &Cancel::default()).unwrap();
        let old = list(&mut c, 1)[0].id;
        fs::write(root.join("new.txt"), b"new").unwrap();
        let cancel = Cancel::default();
        c.scan_observed(id, &cancel, || cancel.cancel()).unwrap();
        assert_eq!(c.state(id).unwrap(), LoadState::Cancelled);
        assert_eq!(list(&mut c, 1).len(), 1);
        assert_eq!(list(&mut c, 1)[0].id, old);
        fs::rename(&root, sample.0.join("gone")).unwrap();
        c.scan(id, &Cancel::default()).unwrap();
        assert!(matches!(c.state(id).unwrap(), LoadState::Failed(_)));
        assert_eq!(list(&mut c, 1).len(), 1);
        let empty = sample.0.join("empty");
        fs::create_dir(&empty).unwrap();
        let empty_id = c.open_panel(2, &empty).unwrap();
        assert_eq!(c.state(empty_id).unwrap(), LoadState::Unknown);
        c.scan(empty_id, &Cancel::default()).unwrap();
        assert_eq!(c.state(empty_id).unwrap(), LoadState::Empty);
        assert!(list(&mut c, 2).is_empty());
    }
    #[test]
    fn selection_size_covers_offscreen_rows_and_keeps_unknowns_honest() {
        let sample=Sample::new();let root=sample.root();
        for i in 0..(DIRECTORY_PAGE+3) {fs::write(root.join(format!("file-{i:05}.txt")),b"safe").unwrap();}
        fs::create_dir(root.join("unmeasured-folder")).unwrap();
        let mut c=sample.catalog();let id=c.open_panel(1,&root).unwrap();c.scan(id,&Cancel::default()).unwrap();
        c.project(1,&ViewOptions::default(),None,0).unwrap();c.select(1,SelectionCommand::All).unwrap();
        // Model accepted exact metadata without starting any IO from selection_size.
        c.db.execute("UPDATE node SET details='{}' WHERE parent=?",[id.0]).unwrap();
        let total=c.selection_size(1).unwrap();assert_eq!(total.files,DIRECTORY_PAGE+3);assert_eq!(total.bytes,4*(DIRECTORY_PAGE+3) as u64);assert_eq!(total.folders,1);assert_eq!(total.folder_ids.len(),1);assert!(!total.overflow);
        c.db.execute("UPDATE node SET details=? WHERE id=(SELECT node FROM selection WHERE panel=1 AND node IN(SELECT id FROM node WHERE dir=0) LIMIT 1)",[r#"{"verification":"DirectorySnapshot"}"#]).unwrap();
        let total=c.selection_size(1).unwrap();assert_eq!(total.unknown_files,1);assert_eq!(total.files,DIRECTORY_PAGE+2);assert_eq!(total.bytes,4*(DIRECTORY_PAGE+2) as u64);
        c.select(1,SelectionCommand::Clear).unwrap();let total=c.selection_size(1).unwrap();assert_eq!(total.bytes,0);assert_eq!(total.files+total.folders+total.unknown_files,0);
    }
    #[test]
    fn selection_size_uses_displayable_snapshot_lengths_without_granting_authority() {
        let sample = Sample::new();
        let path = sample.root();
        for i in 0..(DIRECTORY_PAGE + 1) {
            fs::write(path.join(format!("item-{i}.txt")), b"view").unwrap();
        }
        fs::create_dir(path.join("folder")).unwrap();
        let mut c = sample.catalog();
        let id = c.open_panel(1, &path).unwrap();
        c.scan(id, &Cancel::default()).unwrap();
        c.project(1, &ViewOptions::default(), None, 0).unwrap();
        c.select(1, SelectionCommand::All).unwrap();
        let snapshot = r#"{"verification":"DirectorySnapshot","attributes":32}"#;
        c.db.execute("UPDATE node SET details=? WHERE parent=?", params![snapshot,id.0]).unwrap();
        let total = c.selection_size(1).unwrap();
        assert_eq!(total.bytes, 4 * (DIRECTORY_PAGE + 1) as u64);
        assert_eq!((total.files, total.unknown_files, total.folders), (DIRECTORY_PAGE + 1, 0, 1));
        assert!(total.folder_ids.is_empty());
        c.db.execute("UPDATE node SET link=1 WHERE name='item-0.txt'",[]).unwrap();
        c.db.execute("UPDATE node SET available=0 WHERE name='item-1.txt'",[]).unwrap();
        c.db.execute("UPDATE node SET details=? WHERE name='item-2.txt'",
            [r#"{"verification":{"Failed":"offline"},"attributes":32}"#]).unwrap();
        c.db.execute("UPDATE node SET details='[]' WHERE name='item-3.txt'",[]).unwrap();
        let total = c.selection_size(1).unwrap();
        assert_eq!(total.unknown_files, 4);
        assert_eq!(total.files, DIRECTORY_PAGE-3);
        assert_eq!(total.bytes, 4 * (DIRECTORY_PAGE-3) as u64);
    }
    #[test]
    fn selection_size_overflow_never_wraps_and_folder_payload_is_bounded() {
        let sample=Sample::new();let root=sample.root();fs::write(root.join("a"),b"a").unwrap();fs::write(root.join("b"),b"b").unwrap();
        for i in 0..70 {fs::create_dir(root.join(format!("dir-{i}"))).unwrap();}
        let mut c=sample.catalog();let id=c.open_panel(1,&root).unwrap();c.scan(id,&Cancel::default()).unwrap();c.project(1,&ViewOptions::default(),None,0).unwrap();c.select(1,SelectionCommand::All).unwrap();
        c.db.execute("UPDATE node SET details='{}',size=-1 WHERE parent=?",[id.0]).unwrap();let total=c.selection_size(1).unwrap();assert!(total.overflow);assert_eq!(total.files,2);assert_eq!(total.folders,70);assert_eq!(total.folder_ids.len(),64);
    }
    #[test]
    fn selection_summary_preserves_filtered_order_and_query_total() {
        let sample = Sample::new();
        let root = sample.root();
        for i in 0..48 {
            fs::write(root.join(format!("file-{i}.txt")), b"safe").unwrap();
        }
        let mut c = sample.catalog();
        let id = c.open_panel(1, &root).unwrap();
        c.scan(id, &Cancel::default()).unwrap();
        let options = ViewOptions {
            filter: "file-1".into(),
            ..Default::default()
        };
        let (count, total, _, _) = c.project(1, &options, None, 0).unwrap();
        let before = c.page(1, 0).unwrap();
        assert_eq!(count, 11);
        c.select(
            1,
            SelectionCommand::Range {
                start: 2,
                end: 5,
                additive: false,
            },
        )
        .unwrap();
        let anchor = before[5].id;
        let (after_count, after_total, selected, index) =
            c.selection_summary(1, Some(anchor), 0, total).unwrap();
        assert_eq!(
            (after_count, after_total, selected, index),
            (count, total, 4, 5)
        );
        let after = c.page(1, 0).unwrap();
        assert_eq!(
            before.iter().map(|r| r.id).collect::<Vec<_>>(),
            after.iter().map(|r| r.id).collect::<Vec<_>>()
        );
        assert_eq!(after.iter().filter(|r| r.selected).count(), 4);
        // Reuse a paged query's total, which is distinct from visible page count.
        assert_eq!(
            c.selection_summary(1, None, 999, 9999).unwrap(),
            (count, 9999, 4, count - 1)
        );
    }
    #[test]
    fn entry_identity_hard_links_rename_replacement_and_anchor() {
        let sample = Sample::new();
        let root = sample.root();
        fs::write(root.join("a.txt"), b"A").unwrap();
        fs::hard_link(root.join("a.txt"), root.join("b.txt")).unwrap();
        let mut c = sample.catalog();
        let id = c.open_panel(1, &root).unwrap();
        c.scan(id, &Cancel::default()).unwrap();
        let rows = list(&mut c, 1);
        assert_eq!(rows[0].entry.file.id, rows[1].entry.file.id);
        assert_ne!(rows[0].id, rows[1].id);
        fs::write(root.join("unique.txt"), b"U").unwrap();
        c.scan(id, &Cancel::default()).unwrap();
        let unique = list(&mut c, 1)
            .into_iter()
            .find(|r| r.entry.name == "unique.txt")
            .unwrap();
        c.select(
            1,
            SelectionCommand::One {
                row: unique.id,
                toggle: false,
            },
        )
        .unwrap();
        fs::rename(root.join("unique.txt"), root.join("0-renamed.txt")).unwrap();
        c.scan(id, &Cancel::default()).unwrap();
        let (_, _, selected, anchor) = c
            .project(1, &ViewOptions::default(), Some(unique.id), 2)
            .unwrap();
        assert_eq!(selected, 1);
        assert_eq!(anchor, 0);
        assert_eq!(c.page(1, 0).unwrap()[0].id, unique.id);
        assert!(
            c.capture(1, None).unwrap()[0]
                .path
                .ends_with("0-renamed.txt")
        );
        fs::write(root.join("replacement.tmp"), b"X").unwrap();
        fs::remove_file(root.join("0-renamed.txt")).unwrap();
        fs::rename(root.join("replacement.tmp"), root.join("0-renamed.txt")).unwrap();
        c.scan(id, &Cancel::default()).unwrap();
        assert_ne!(list(&mut c, 1)[0].id, unique.id);
        assert!(c.capture(1, None).unwrap().is_empty());
    }
    #[test]
    fn recursive_depth_parent_order_filter_and_panel_independence() {
        let sample = Sample::new();
        let root = sample.root();
        fs::create_dir_all(root.join("parent/child/grandchild")).unwrap();
        fs::write(root.join("parent/child/中文-match10.txt"), b"10").unwrap();
        fs::write(root.join("parent/child/中文-match2.txt"), b"2").unwrap();
        fs::write(root.join("parent/own.txt"), b"own").unwrap();
        let mut c = sample.catalog();
        let id = c.open_panel(1, &root).unwrap();
        c.open_panel(2, &root).unwrap();
        expand(&mut c, 1, id, Expansion::Depth(2));
        let shallow = list(&mut c, 1);
        assert_eq!(
            shallow
                .iter()
                .map(|r| r.entry.name.as_str())
                .collect::<Vec<_>>(),
            ["parent", "child", "own.txt"]
        );
        assert_eq!(list(&mut c, 2).len(), 1);
        expand(&mut c, 1, id, Expansion::All);
        let rows = list(&mut c, 1);
        assert_eq!(
            rows.iter()
                .map(|r| r.entry.name.as_str())
                .collect::<Vec<_>>(),
            [
                "parent",
                "child",
                "grandchild",
                "中文-match2.txt",
                "中文-match10.txt",
                "own.txt"
            ]
        );
        assert_eq!(rows[3].depth, 2);
        assert_eq!(rows[5].depth, 1);
        let options = ViewOptions {
            filter: "match".into(),
            ..Default::default()
        };
        let (n, _, _, _) = c.project(1, &options, None, 0).unwrap();
        assert_eq!(n, 4);
        assert_eq!(
            c.page(1, 0)
                .unwrap()
                .iter()
                .map(|r| r.entry.name.as_str())
                .collect::<Vec<_>>(),
            ["parent", "child", "中文-match2.txt", "中文-match10.txt"]
        );
        let child = rows[1].id;
        let child_file = rows[3].id;
        c.enqueue_expansion(1, child, Expansion::Collapse).unwrap();
        let (_, _, _, anchor) = c
            .project(1, &ViewOptions::default(), Some(child_file), 3)
            .unwrap();
        assert_eq!(anchor, 1);
        assert_eq!(list(&mut c, 2).len(), 1);
    }
    #[test]
    fn full_data_sort_query_selection_and_page_bounds() {
        let sample = Sample::new();
        let root = sample.root();
        let mut c = sample.catalog();
        let id = c.open_panel(1, &root).unwrap();
        // 1100 catalog entries, deliberately inserted out of display order; no disk benchmark.
        let tx = c.db.transaction().unwrap();
        for n in (0..1100).rev() {
            let name = format!("中文-{n}.txt");
            tx.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,state) VALUES(?,?,?,?,?,'txt',1,?,0,0,?,?,?)",params![id.0,raw(&root.join(&name)),raw(Path::new(&name)),name,name.to_lowercase(),n as i64,n as i64,n as i64,state_text(&LoadState::Unknown)]).unwrap();
        }
        tx.commit().unwrap();
        let options = ViewOptions {
            sort: SortKey::Size,
            descending: true,
            ..Default::default()
        };
        let (n, total, _, _) = c.project(1, &options, None, 0).unwrap();
        assert_eq!((n, total), (1100, 1100));
        let page = c.page(1, 1000).unwrap();
        assert_eq!(page.len(), 100);
        assert_eq!(page[0].entry.size, 99);
        c.select(1, SelectionCommand::All).unwrap();
        assert!(c.capture(1, None).unwrap_err().contains("no partial"));
        c.select(
            1,
            SelectionCommand::Range {
                start: 1095,
                end: 1099,
                additive: false,
            },
        )
        .unwrap();
        assert_eq!(c.capture(1, None).unwrap().len(), 5);
        let query = ViewOptions {
            query: Some("中文".into()),
            query_offset: 1000,
            ..Default::default()
        };
        let (n, total, _, _) = c.project(1, &query, None, 0).unwrap();
        assert_eq!((n, total), (100, 1100));
        assert_eq!(c.page(1, 0).unwrap()[0].entry.name, "中文-1000.txt");
        assert!(c.page(1, 0).unwrap().len() <= DIRECTORY_PAGE);
        assert!(c.cache_bytes().unwrap() < DIRECTORY_CACHE_BYTES);
    }
    #[test]
    fn original_utf16_path_round_trip() {
        #[cfg(windows)]
        {
            use std::{ffi::OsString, os::windows::ffi::OsStringExt};
            let p = PathBuf::from(OsString::from_wide(&[0x4e2d, 0xd800, 0x0061]));
            assert_eq!(path(raw(&p)), p);
        }
    }
    #[test]
    fn renamed_parent_preserves_descendant_identity_and_selection() {
        let sample = Sample::new();
        let root = sample.root();
        fs::create_dir_all(root.join("parent/child")).unwrap();
        fs::write(root.join("parent/child/leaf.txt"), b"leaf").unwrap();
        let mut c = sample.catalog();
        let id = c.open_panel(1, &root).unwrap();
        expand(&mut c, 1, id, Expansion::All);
        let before = list(&mut c, 1);
        let leaf = before[2].id;
        c.select(
            1,
            SelectionCommand::One {
                row: leaf,
                toggle: false,
            },
        )
        .unwrap();
        fs::rename(root.join("parent"), root.join("renamed")).unwrap();
        c.scan(id, &Cancel::default()).unwrap();
        let after = list(&mut c, 1);
        assert_eq!(
            before.iter().map(|r| r.id).collect::<Vec<_>>(),
            after.iter().map(|r| r.id).collect::<Vec<_>>()
        );
        assert!(after[2].entry.file.path.ends_with("renamed/child/leaf.txt"));
        assert_eq!(
            c.capture(1, None).unwrap()[0].path,
            after[2].entry.file.path
        );
    }
    #[cfg(windows)]
    #[test]
    fn real_junction_cycle_is_explicit_and_not_traversed() {
        use std::os::windows::process::CommandExt;
        let sample = Sample::new();
        let root = sample.root();
        fs::create_dir(root.join("parent")).unwrap();
        fs::write(root.join("parent/leaf.txt"), b"leaf").unwrap();
        let link = root.join("parent/cycle");
        assert!(link.starts_with(&root));
        let output = std::process::Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(link.to_string_lossy().replace('/', "\\"))
            .arg(root.to_string_lossy().replace('/', "\\"))
            .creation_flags(0x08000000)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "junction sample creation: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let mut c = sample.catalog();
        let id = c.open_panel(1, &root).unwrap();
        expand(&mut c, 1, id, Expansion::All);
        let rows = list(&mut c, 1);
        assert_eq!(rows.len(), 3);
        let link = rows.iter().find(|r| r.entry.name == "cycle").unwrap();
        assert!(link.entry.is_link && link.entry.is_dir);
        assert!(matches!(link.state, LoadState::Partial(_)));
        assert!(c.issue_count(id).unwrap() > 0);
        let diagnostics = c.diagnostics(1, id).unwrap();
        assert!(diagnostics.problems.iter().any(|problem|
            problem.path == link.entry.file.path
                && matches!(problem.kind, DirectoryProblemKind::Enumeration)
                && problem.reason.contains("cycle-safe")), "cycle policy belongs to structured read details");
    }

    #[test]
    fn system_hidden_projection_prunes_recursive_branches_without_touching_attributes() {
        let sample=Sample::new();let mut c=sample.catalog();let root_path=sample.root();
        let root=Entry{file:LocatedFile{id:FileId{volume:1,object:1},path:root_path.clone()},
            name:"explicit-hidden-root".into(),is_dir:true,is_link:false,size:0,modified_ms:0,
            details:EntryDetails{attributes:Some(0x12),..Default::default()}};
        let root_id=c.open_panel_entry(1,&root).unwrap();
        let add=|parent:RowId,id:u64,name:&str,dir:bool,attributes:Option<u32>| {
            let details=serde_json::to_string(&EntryDetails{attributes,..Default::default()}).unwrap();
            c.db.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,details,state) VALUES(?,?,?,?,?,?,1,?,?,0,1,0,?,?)",
                params![parent.0,raw(&root_path.join(name)),raw(Path::new(name)),name,name.to_lowercase(),"sample",id,dir,details,state_text(&LoadState::Complete)]).unwrap();
            RowId(c.db.last_insert_rowid())
        };
        add(root_id,2,"regular.txt",false,Some(0));
        add(root_id,3,"hidden.txt",false,Some(2));
        add(root_id,4,"system.txt",false,Some(4));
        add(root_id,5,"unknown.txt",false,None);
        add(root_id,6,".dot.txt",false,Some(0));
        let folder=add(root_id,7,"secret",true,Some(0x12));
        add(folder,8,"inside.txt",false,Some(0));
        c.db.execute("INSERT INTO expanded VALUES(1,?)",[folder.0]).unwrap();
        let original:Vec<String>=c.db.prepare("SELECT details FROM node ORDER BY id").unwrap().query_map([],|r|r.get(0)).unwrap().map(std::result::Result::unwrap).collect();
        assert_eq!(c.project(1,&ViewOptions::default(),None,0).unwrap().0,7);
        let mut options=ViewOptions{show_hidden:false,..Default::default()};
        assert_eq!(c.project(1,&options,None,0).unwrap().0,4);
        let names:Vec<_>=c.page(1,0).unwrap().into_iter().map(|r|r.entry.name).collect();
        assert!(names.contains(&"system.txt".into())&&names.contains(&"unknown.txt".into())&&names.contains(&".dot.txt".into()));
        options.filter="inside".into();assert_eq!(c.project(1,&options,None,0).unwrap().0,0);
        options.show_hidden=true;assert_eq!(c.project(1,&options,None,0).unwrap().0,2);
        options.filter.clear();options.query=Some(String::new());options.show_hidden=false;
        assert_eq!(c.project(1,&options,None,0).unwrap().1,4);
        options.show_hidden=true;assert_eq!(c.project(1,&options,None,0).unwrap().1,6);
        let after:Vec<String>=c.db.prepare("SELECT details FROM node ORDER BY id").unwrap().query_map([],|r|r.get(0)).unwrap().map(std::result::Result::unwrap).collect();
        assert_eq!(original,after);
    }
}

#[cfg(test)]
#[path = "refresh_snapshot_tests.rs"]
mod refresh_snapshot_tests;

#[cfg(test)]#[path="stage_identity_index_tests.rs"]mod stage_identity_index_tests;

#[cfg(test)]#[path="atomic_frontier_tests.rs"]mod atomic_frontier_tests;

#[cfg(test)]#[path="stage_pool_tests.rs"]mod stage_pool_tests;

#[cfg(test)]mod fresh_discovery_guard_tests{
 use super::*;
 #[test]fn cached_empty_or_unknown_with_materialized_children_is_never_fresh(){
  let root=std::path::PathBuf::from(std::env::var_os("FM_WATCH196_TEST_ROOT").unwrap()).join(format!("guard-{}",std::process::id()));assert!(!root.exists());std::fs::create_dir_all(root.join("data/empty")).unwrap();std::fs::create_dir_all(root.join("data/populated")).unwrap();std::fs::write(root.join("data/populated/file.txt"),b"x").unwrap();let mut c=Catalog::open(&root.join("cache.sqlite")).unwrap();let id=c.open_panel(1,&root.join("data")).unwrap();c.scan(id,&Cancel::default()).unwrap();assert!(c.fresh_discovery_root(id).unwrap());let child:RowId=c.db.query_row("SELECT id FROM node WHERE parent=? AND name='empty'",[id.0],|r|Ok(RowId(r.get(0)?))).unwrap();c.scan(child,&Cancel::default()).unwrap();assert!(!c.fresh_discovery_root(id).unwrap());c.set_state(child,LoadState::Unknown).unwrap();assert!(c.fresh_discovery_root(id).unwrap());let child:RowId=c.db.query_row("SELECT id FROM node WHERE parent=? AND name='populated'",[id.0],|r|Ok(RowId(r.get(0)?))).unwrap();c.scan(child,&Cancel::default()).unwrap();c.set_state(child,LoadState::Unknown).unwrap();assert!(!c.fresh_discovery_root(id).unwrap(),"unknown state cannot hide old materialized grandchildren");
 }
}

// The differential-test selector is absent from release builds; callers cannot
// change this optimization through environment, IPC, or user settings.
#[cfg(not(test))]fn first_import_enabled()->bool{true}
#[cfg(test)]std::thread_local!{static FIRST_IMPORT_TEST_MODE:std::cell::Cell<bool>=const{std::cell::Cell::new(true)};}
#[cfg(test)]fn first_import_enabled()->bool{FIRST_IMPORT_TEST_MODE.with(|m|m.get())}
#[cfg(test)]#[path="first_import_tests.rs"]mod first_import_tests;

#[cfg(test)] #[path="event199_tests.rs"] mod event_path_index_tests;

#[cfg(test)]#[path="subtree202_frontier_tests.rs"]mod subtree_frontier_tests;

#[cfg(test)]#[path="admission_scope203_tests.rs"]mod admission_scope_tests;

#[cfg(all(test, windows))]
#[path = "sqlite_longpath_tests.rs"]
mod sqlite_longpath_tests;

#[cfg(test)]
#[path = "anchor_join_perf_tests.rs"]
mod anchor_join_perf_tests;

#[cfg(all(test,windows))]
mod parent_return_selection_tests {
 use super::*;
 #[test]
 fn n1_parent_selection_keeps_tree_expansion_and_rejects_replaced_identity(){
  let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
  let base=std::env::temp_dir().join(format!("fm-n1-parent-return-{}-{nonce}",std::process::id()));
  assert!(!base.exists());std::fs::create_dir_all(base.join("root/child/nested")).unwrap();
  std::fs::write(base.join("root/child/nested/file.txt"),b"owned navigation test").unwrap();
  let mut c=Catalog::open(&base.join("catalog.sqlite")).unwrap();let root=c.open_panel(1,&base.join("root")).unwrap();
  c.scan(root,&Cancel::default()).unwrap();
  let child:RowId=c.db.query_row("SELECT id FROM node WHERE parent=? AND name='child'",[root.0],|r|Ok(RowId(r.get(0)?))).unwrap();
  c.scan(child,&Cancel::default()).unwrap();
  c.db.execute("INSERT OR IGNORE INTO expanded VALUES(1,?)",[child.0]).unwrap();
  let options=ViewOptions::default();c.project(1,&options,None,0).unwrap();
  let target=c.entry(child).unwrap().file;
  let mut memory=ViewMemory{schema:VIEW_MEMORY_SCHEMA,root:c.entry(root).unwrap().file,options:options.clone(),query_scope:None,
   selected:vec![target.clone()],expanded:vec![],parents:vec![],primary:Some(target.clone()),anchor:Some(target),anchor_index:0,fractional_ratio:0.,state:LoadState::Complete};
  let(primary,anchor,summary)=c.restore_memory_state(1,root,&memory,true).unwrap();
  assert_eq!(primary,Some(child));assert_eq!(anchor,Some(child));assert_eq!(summary.selected,1);assert!(c.expanded(1,child).unwrap());
  memory.selected[0].id.object^=1;memory.primary=Some(memory.selected[0].clone());memory.anchor=Some(memory.selected[0].clone());
  let(primary,anchor,summary)=c.restore_memory_state(1,root,&memory,true).unwrap();
  assert!(primary.is_none()&&anchor.is_none());assert_eq!(summary.selected,0);assert!(c.expanded(1,child).unwrap());
  // Full session restore retains its prior semantics, unlike navigation selection.
  c.restore_memory_state(1,root,&memory,false).unwrap();assert!(!c.expanded(1,child).unwrap());
  assert_eq!(std::fs::read(base.join("root/child/nested/file.txt")).unwrap(),b"owned navigation test");
 }
}

#[cfg(all(test,windows,feature="experimental-compact-index"))]
pub(crate) fn foreground_retirement_seam_fixture()->(Catalog,RowId){
 let(c,root,_)=foreground_retirement_tests::setup(300);c.close_panel(1).unwrap();assert!(c.foreground_retirement_pending());(c,root)
}
