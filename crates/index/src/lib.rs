//! Version-isolated index writer. Query syntax has no writer or file-operation capability.
#[cfg(all(test,windows))]
mod notification_regression_tests;
mod build_intent;
mod search_result_order;
pub use search_result_order::type_rank;
mod cursor_recovery;
mod path_storage;
mod storage_budget;
mod startup_quota;
mod startup_capacity;
#[cfg(all(test,windows))]
mod startup_capacity_tests;
mod guarded_sql;
mod capacity_space;
mod capacity_vfs;
mod capacity_runtime;
#[cfg(all(windows,any(test,feature="experimental-compact-index")))]
pub mod compact_persistent_store;
#[cfg(all(windows,any(test,feature="experimental-compact-index")))]
mod compact_read_session;
#[cfg(all(windows,any(test,feature="experimental-compact-index")))]
pub mod compact_runtime_router;
#[cfg(all(windows,any(test,feature="experimental-compact-index")))]
pub mod compact_registry_bridge;
#[cfg(all(windows,any(test,feature="experimental-compact-index")))]
pub mod compact_settings_handoff;
mod capacity_batches;
mod range_mutation;
#[cfg(all(test,windows))]
mod capacity_production_tests;
mod write_outcome;
#[cfg(test)]
mod write_admission_serial;
#[cfg(test)]
mod write_plan;
#[cfg(all(test,windows))]
mod storage_budget_legacy_install;
mod entry_ingest;
pub mod exclusions;
#[cfg(all(test, windows))]
mod exclusion_tests;
pub mod ipc;
pub mod read_scope;
pub mod fresh_generation;
use read_scope::ReadScope;
#[cfg(all(test, windows))]
mod private_read_tests;
#[cfg(all(test, windows))]
mod inspect_store_tests;
#[cfg(all(test, windows))]
mod m14_entry_tests;
#[cfg(all(test, windows))]
mod m14_root_tests;
pub mod management;
#[cfg(all(test, windows))]
mod management_ui_tests;
mod ntfs_backend;
#[cfg(all(windows, feature = "experimental-native-filename-index"))]
pub mod native_filename_index;
pub mod query_projection;
mod root_changes;
mod scan_lifecycle;
mod search_adapter;
mod tag_projection;
#[cfg(all(test, windows))]
mod search_consistency_tests;
pub mod search_features;
use fm_contracts::*;
use fm_directory::service::Command as DirectoryCommand;
use fm_directory::watch::WatchManager;
use fm_query::syntax::{Compare, Expr, Field, Numeric, Term};
use notify::RecursiveMode;
use crate::guarded_sql::{Connection};
use rusqlite::{params,types::Value};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};
pub const INDEX_SCHEMA: u32 = 5;
pub(crate) static WORKER_MODE: AtomicBool = AtomicBool::new(false);
pub const INDEX_ROOT_LIMIT: usize = 64;
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Scope {
    Directory,
    Subtree,
    Global,
}
#[derive(Clone, Debug)]
pub struct JournalCursor {
    pub volume: u64,
    pub journal_id: u64,
    pub next_usn: i64,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Recovery {
    Continue,
    Rescan(&'static str),
}
pub fn validate_cursor(
    saved: &JournalCursor,
    volume: u64,
    journal: u64,
    first: i64,
    next: i64,
) -> Recovery {
    if saved.volume != volume {
        Recovery::Rescan("volume identity changed")
    } else if saved.journal_id != journal {
        Recovery::Rescan("journal replaced")
    } else if saved.next_usn < first || saved.next_usn > next {
        Recovery::Rescan("journal gap")
    } else {
        Recovery::Continue
    }
}
#[derive(Clone, Debug)]
pub enum BackendCapability {
    Scan,
    NtfsMftUsn { available: bool, reason: String },
}
pub trait ChangeBackend {
    fn capability(&self) -> BackendCapability;
    fn recover(&self, cursor: &JournalCursor) -> Recovery;
}
pub struct ScanBackend;
impl ChangeBackend for ScanBackend {
    fn capability(&self) -> BackendCapability {
        BackendCapability::Scan
    }
    fn recover(&self, _: &JournalCursor) -> Recovery {
        Recovery::Rescan("scan backend has no journal continuity")
    }
}
pub enum Command {
    Search {
        ticket: Ticket,
        path: PathBuf,
        expected: Option<FileId>,
        scope: Scope,
        options: ViewOptions,
        query_generation: u64,
        cancel: Cancel,
        reply: SyncSender<DirectoryUpdate>,
    },
    Directory(DirectoryCommand),
    ReleaseReadPause {
        guard: PauseGuard,
        paths: Vec<PathBuf>,
        resume: Vec<(Ticket, Cancel)>,
    },
    Register(PathBuf),
    RegisterMany(Vec<PathBuf>),
    Manage {
        request: u64,
        action: management::Action,
        reply: SyncSender<management::Reply>,
    },
    RootChanges(Vec<(LocatedFile, Option<LocatedFile>)>),
    Relocate {
        previous: LocatedFile,
        bound: LocatedFile,
    },
    Invalidate,
    Changed(Vec<PathBuf>),
    NotificationGap,
    Resume {
        ticket: Ticket,
        cancel: Cancel,
    },
    ResumeIfRootMatches {
        ticket: Ticket,
        cancel: Cancel,
    },
}
#[derive(Clone)]
pub struct Client {
    tx: SyncSender<Command>,
    read_scope: ReadScope,
    capacity_recovery: Arc<AtomicBool>,
}
impl Client {
    pub fn start(cache: PathBuf) -> Result<Self, String> {
        Self::start_with_tag_catalog(cache,None)
    }
    pub fn start_with_tag_catalog(cache:PathBuf,tag_root:Option<PathBuf>)->Result<Self,String> {
        Self::start_with_read_scope(cache, tag_root, ReadScope::ordinary())
    }
    pub fn start_with_read_scope(cache:PathBuf,tag_root:Option<PathBuf>,read_scope:ReadScope)->Result<Self,String> {
        if !read_scope.volume_allowed() && tag_root.is_some() { return Err("Private index cannot attach a tag catalog".into()); }
        let actor_scope = read_scope.clone();
        if tag_root.as_ref().is_some_and(|p|!p.is_absolute()){return Err("Tag catalog root must be absolute".into());}
        let (tx, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let (ready, ready_rx) = mpsc::sync_channel(1);
        let capacity_recovery=Arc::new(AtomicBool::new(true));
        let worker_recovery=capacity_recovery.clone();
        thread::Builder::new().name("fm-index".into()).spawn(move|| {
            let outcome=std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                match StartupStorage::open(&cache,actor_scope) {
                    Ok(opening)=>startup_capacity::serve(opening,tag_root,rx,ready,worker_recovery),
                    Err(message)=>{let _=ready.send(Err(message));}
                }
            }));
            if outcome.is_err()&&WORKER_MODE.load(Ordering::Acquire){std::process::exit(2);}
        }).map_err(error)?;
        ready_rx.recv().map_err(error)??;
        Ok(Self{tx,read_scope,capacity_recovery})
    }
    pub fn send(&self, command: Command) -> Result<(), String> {
        if self.capacity_recovery.load(Ordering::Acquire) && !startup_capacity::allowed(&command) {
            return Err("索引升级等待容量确认；请在索引设置中读取状态并选择恢复方式".into());
        }
        let _scope_lease = self.read_scope.command(&command)?;
        self.tx.try_send(command).map_err(|e| match e {
            TrySendError::Full(_) => "索引命令队列已满；请稍后重试".into(),
            TrySendError::Disconnected(_) => "索引后台不可用".into(),
        })
    }
}
fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn scope_key(path: &Path) -> Vec<u8> {
    path_storage::key(path)
}
use fm_directory::entry_predicate::key;
fn raw(path: &Path) -> Vec<u8> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect()
    }
    #[cfg(not(windows))]
    {
        path.to_string_lossy().as_bytes().to_vec()
    }
}
fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}
fn predicate(e: &Expr, values: &mut Vec<Value>) -> Result<String, String> {
    Ok(match e {
        Expr::All => "1".into(),
        Expr::And(a, b) => format!("({} AND {})", predicate(a, values)?, predicate(b, values)?),
        Expr::Or(a, b) => format!("({} OR {})", predicate(a, values)?, predicate(b, values)?),
        Expr::Not(a) => format!("NOT ({})", predicate(a, values)?),
        Expr::Term(Term::Scope { value, recursive }) => {
            let p = PathBuf::from(if value.len() == 2 {
                format!("{value}\\")
            } else {
                value.clone()
            });
            if *recursive {
                let (low, high) = path_storage::subtree(&p);
                values.extend([Value::Blob(low), Value::Blob(high)]);
                "(scopepath>=? AND scopepath<?)".into()
            } else {
                values.push(Value::Blob(scope_key(&p)));
                "parent=?".into()
            }
        }
        Expr::Term(Term::Regex {
            field,
            pattern,
            case_sensitive,
        }) => {
            values.push(Value::Text(pattern.clone()));
            values.push(Value::Integer(i64::from(*case_sensitive)));
            format!(
                "fm_regex(?,?,{})",
                if *field == Field::Path {
                    "pathtext"
                } else {
                    "json_extract(json,'$.name')"
                }
            )
        }
        Expr::Term(Term::LocalModified { value }) => {
            let (y, m, d) = fm_platform_windows::local_today();
            let today = format!("{y:04}-{m:02}-{d:02}");
            let (start, end) = fm_query::syntax::local_window(value, &today)?;
            let (a, b, c) = fm_query::syntax::civil_date(start);
            let min = fm_platform_windows::local_midnight_utc(a, b, c).map_err(error)?;
            let (a, b, c) = fm_query::syntax::civil_date(end);
            let max = fm_platform_windows::local_midnight_utc(a, b, c).map_err(error)?;
            values.push(Value::Integer(min));
            values.push(Value::Integer(max));
            "modified>=? AND modified<?".into()
        }
        Expr::Term(Term::Kind(dir)) => {
            values.push(Value::Integer(i64::from(*dir)));
            "dir=?".into()
        }
        Expr::Term(Term::Number { field, op, value }) => {
            // A date is a UTC calendar day, rather than an exact midnight instant.
            if *field == Numeric::Modified {
                match op {
                    Compare::Eq => {
                        values.push(Value::Integer(*value));
                        values.push(Value::Integer(*value + 86_400_000));
                        return Ok("modified>=? AND modified<?".into());
                    }
                    Compare::Le => {
                        values.push(Value::Integer(*value + 86_400_000));
                        return Ok("modified<?".into());
                    }
                    Compare::Gt => {
                        values.push(Value::Integer(*value + 86_400_000));
                        return Ok("modified>=?".into());
                    }
                    _ => {}
                }
            }
            values.push(Value::Integer(*value));
            format!(
                "{}{} {} ?",
                if *field == Numeric::Size {
                    "dir=0 AND "
                } else {
                    ""
                },
                if *field == Numeric::Size {
                    "size"
                } else {
                    "modified"
                },
                match op {
                    Compare::Eq => "=",
                    Compare::Lt => "<",
                    Compare::Le => "<=",
                    Compare::Gt => ">",
                    Compare::Ge => ">=",
                }
            )
        }
        Expr::Term(Term::Text {
            field,
            value,
            wildcard,
            case_sensitive,
            ..
        }) => {
            let col = match field {
                Field::Name => {
                    if *case_sensitive {
                        "json_extract(json,'$.name')"
                    } else {
                        "namekey"
                    }
                }
                Field::Path => {
                    if *case_sensitive {
                        "pathtext"
                    } else {
                        "pathkey"
                    }
                }
                Field::Extension => "ext",
            };
            if *wildcard {
                let wildcard_column = match field {
                    Field::Name => "json_extract(json,'$.name')",
                    Field::Path => "pathtext",
                    Field::Extension => "ext",
                };
                values.push(Value::Text(value.clone()));
                values.push(Value::Integer(i64::from(*case_sensitive)));
                format!("fm_wildcard(?,?,{wildcard_column})")
            } else {
                values.push(Value::Text(value.clone()));
                if *field == Field::Extension {
                    format!("{col}=?")
                } else {
                    format!("instr({col},?)>0")
                }
            }
        }
    })
}
struct StartupStorage {
    db: Connection,
    capacity: Option<Arc<capacity_runtime::Policy>>,
    owner: Option<std::fs::File>,
    storage_lease: Option<read_scope::ReadLease>,
    read_scope: ReadScope,
    cache: PathBuf,
}
impl StartupStorage {
    fn open(cache:&Path,read_scope:ReadScope)->Result<Self,String> {
        let storage_lease=read_scope.store_lease(cache)?;
        let persistent=storage_lease.is_some();
        let (mut db, owner, capacity) = if persistent {
        std::fs::create_dir_all(cache).map_err(error)?;
        if std::fs::symlink_metadata(cache)
            .map_err(error)?
            .file_type()
            .is_symlink()
        {
            return Err("索引目录不允许链接".into());
        }
        let mut opts = std::fs::OpenOptions::new();
        opts.read(true).write(true).create(true).truncate(false);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.share_mode(0);
        }
        let owner = opts
            .open(cache.join("owner.lock"))
            .map_err(|e| format!("索引由另一实例使用：{e}"))?;
        let path = cache.join("index-v4.sqlite");
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            if !meta.is_file() || meta.file_type().is_symlink() {
                return Err("索引文件必须是普通文件".into());
            }
        }
        let opened = capacity_runtime::callers::open_planned_for_cache(cache,&path,capacity_runtime::Role::Main).map_err(error)?;
        (opened.db, Some(owner), Some(opened.policy))
        } else {
            // No on-disk DB, sidecars, owner file, saved roots or cursor admission.
            (Connection::open_in_memory().map_err(error)?, None, None)
        };
        // Install the existing one-second lock budget before the very first
        // schema read, not only after path_storage::install has begun migrating.
        db.busy_timeout(Duration::from_secs(1)).map_err(error)?;
        db.create_collation("FM_NATURAL", fm_directory::catalog::natural)
            .map_err(error)?;
        Ok(Self{db,capacity,owner,storage_lease,read_scope,cache:cache.to_path_buf()})
    }
    fn reopen(self)->Result<Self,String> {
        let StartupStorage{db,capacity,owner,storage_lease,read_scope,cache}=self;
        // Keep owner and identity lease throughout close/open. Drop only this
        // connection's TEMP state; no user table or file is deleted.
        drop(db);drop(capacity);
        let path=cache.join("index-v4.sqlite");
        let opened=capacity_runtime::callers::open_planned_for_cache(&cache,&path,capacity_runtime::Role::Main).map_err(error)?;
        opened.db.busy_timeout(Duration::from_secs(1)).map_err(error)?;
        opened.db.create_collation("FM_NATURAL",fm_directory::catalog::natural).map_err(error)?;
        Ok(Self{db:opened.db,capacity:Some(opened.policy),owner,storage_lease,read_scope,cache})
    }

}

struct Store {
    storage_failed: bool,
    db: Connection,
    capacity: Option<Arc<capacity_runtime::Policy>>,
    exclusions: Arc<exclusions::Compiled>,
    _owner: Option<std::fs::File>,
    _storage_lease: Option<read_scope::ReadLease>,
    read_scope: ReadScope,
    cache: PathBuf,
    programs: search_features::programs::Worker,
    tags:std::cell::RefCell<tag_projection::Catalog>,
}
impl Store {
    fn open(cache: &Path) -> Result<Self, String> {
        Self::open_with_scope(cache, ReadScope::ordinary())
    }
    fn open_with_scope(cache: &Path, read_scope: ReadScope) -> Result<Self, String> {
        let opening=StartupStorage::open(cache,read_scope)?;
        Self::initialize(opening).map_err(|(_,message)|message)
    }
    fn initialize(mut opening:StartupStorage)->Result<Self,(StartupStorage,String)> {
        let result=(||->Result<Arc<exclusions::Compiled>,String> {
        let db=&mut opening.db;
        let persistent=opening.storage_lease.is_some();
        path_storage::install(db, persistent)?;
        search_features::register_functions(&db)?;
        let regexes = Arc::new(std::sync::Mutex::new(HashMap::<
            (String, bool),
            Arc<regex::Regex>,
        >::new()));
        db.create_scalar_function(
            "fm_regex",
            3,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8
                | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
            move |ctx| {
                let pattern = ctx.get::<String>(0)?;
                let case = ctx.get::<i64>(1)? != 0;
                let text = ctx.get::<String>(2)?;
                let mut cache = regexes.lock().map_err(|_| {
                    rusqlite::Error::UserFunctionError("regex cache poisoned".into())
                })?;
                let k = (pattern.clone(), case);
                let compiled = if let Some(r) = cache.get(&k) {
                    r.clone()
                } else {
                    if cache.len() >= 32 {
                        cache.clear();
                    }
                    let r = Arc::new(
                        regex::RegexBuilder::new(&pattern)
                            .case_insensitive(!case)
                            .size_limit(2 * 1024 * 1024)
                            .dfa_size_limit(1024 * 1024)
                            .build()
                            .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?,
                    );
                    cache.insert(k, r.clone());
                    r
                };
                drop(cache);
                Ok(compiled.is_match(&text))
            },
        )
        .map_err(error)?;
        build_intent::install(&db)?;
        search_features::programs::install(&db)?;
        exclusions::load(db)
        })();
        let exclusions=match result {Ok(value)=>value,Err(message)=>return Err((opening,message))};
        let StartupStorage{db,capacity,owner,storage_lease,read_scope,cache}=opening;
        Ok(Self{db,capacity,exclusions,_owner:owner,_storage_lease:storage_lease,
            storage_failed:false,read_scope,cache,programs:Default::default(),tags:Default::default()})
    }
    fn into_startup(self)->StartupStorage {
        let Self{db,capacity,_owner:owner,_storage_lease:storage_lease,read_scope,cache,..}=self;
        StartupStorage{db,capacity,owner,storage_lease,read_scope,cache}
    }
    fn entry(&self, id: RowId) -> Result<Entry, String> {
        let text: String = self
            .db
            .query_row("SELECT json FROM search_entry WHERE id=?", [id.0], |r| r.get(0))
            .map_err(error)?;
        serde_json::from_str(&text).map_err(error)
    }
    fn capture_memory(&self, p: &Panel, fractional_ratio: f32) -> Result<ViewMemory, String> {
        let memory = ViewMemory {
            schema: VIEW_MEMORY_SCHEMA,
            root: p.bound_root.clone().ok_or("Rootless global search has no directory view memory")?,
            options: p.options.clone(),
            query_scope: Some(match p.scope {
                Scope::Directory => 0,
                Scope::Subtree => 1,
                Scope::Global => 2,
            }),
            selected: vec![],
            expanded: vec![],
            parents: vec![],
            primary: p
                .primary
                .and_then(|row| self.entry(row).ok().map(|e| e.file)),
            anchor: p
                .anchor_row
                .and_then(|row| self.entry(row).ok().map(|e| e.file)),
            anchor_index: p.anchor,
            fractional_ratio,
            state: if p.cancel.is_cancelled() {
                LoadState::Cancelled
            } else {
                LoadState::Complete
            },
        };
        let mut builder = ViewMemoryBuilder::new(memory)?;
        let oversized: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM selected WHERE session=? LIMIT 1 OFFSET ?)",
            params![p.ticket.session as i64, fm_contracts::VIEW_MEMORY_ITEMS], |row| row.get(0),
        ).map_err(error)?;
        if oversized { return Err(fm_contracts::VIEW_MEMORY_CAPACITY.into()); }
        let mut q = self.db.prepare("SELECT e.json,e.refresh FROM selected s JOIN search_entry e ON e.id=s.id WHERE s.session=? ORDER BY e.id").map_err(error)?;
        let rows = q
            .query_map([p.ticket.session as i64], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(error)?;
        for row in rows {
            let (json, refresh) = row.map_err(error)?;
            if refresh == -1 {
                return Err("索引位置同步中，会话状态尚未保存".into());
            }
            let entry: Entry = serde_json::from_str(&json).map_err(error)?;
            builder.push(MemoryItems::Selected, entry.file)?;
        }
        builder.finish()
    }
    fn memory_row(&self, p: &Panel, file: &LocatedFile) -> Result<Option<RowId>, String> {
        let identity = format!("{}:{}", file.id.volume, file.id.object);
        let mut q = self.db.prepare("SELECT e.id,e.json FROM search_entry e WHERE e.identity=?2 AND EXISTS(SELECT 1 FROM results r WHERE r.session=?1 AND r.id=e.id)").map_err(error)?;
        let rows = q
            .query_map(params![p.ticket.session as i64, identity], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(error)?;
        let wanted = path_key(&file.path);
        for row in rows {
            let (id, json) = row.map_err(error)?;
            let e: Entry = serde_json::from_str(&json).map_err(error)?;
            if path_key(&e.file.path) == wanted {
                return Ok(Some(RowId(id)));
            }
        }
        Ok(None)
    }
    fn restore_memory(
        &mut self,
        p: &mut Panel,
        memory: &ViewMemory,
    ) -> Result<MemoryRestoreSummary, String> {
        memory.validate()?;
        let bound_root = p.bound_root.as_ref().ok_or("Rootless global search has no directory view memory")?;
        if p.cancel.is_cancelled()
            || bound_root.id != memory.root.id
            || path_key(&bound_root.path) != path_key(&memory.root.path)
            || p.options != memory.options
            || memory.query_scope
                != Some(match p.scope {
                    Scope::Directory => 0,
                    Scope::Subtree => 1,
                    Scope::Global => 2,
                })
        {
            return Err("查询会话的根身份/位置/条件已变化或仍休眠".into());
        }
        let _read = file_reads().enter(&bound_root.path, false, &p.cancel)?;
        let _scope_lease=self.read_scope.authorize(&bound_root.path)?;
        _scope_lease.verify(bound_root).map_err(error)?;
        if !self.read_scope.volume_allowed() {
            for file in memory.selected.iter().chain(&memory.expanded).chain(&memory.parents)
                .chain(memory.primary.iter()).chain(memory.anchor.iter()) {
                self.read_scope.verify(file).map_err(error)?;
            }
        }
        self.build(p, false)?;
        let mut selected = Vec::new();
        for file in &memory.selected {
            if p.cancel.is_cancelled() {
                return Err("查询会话恢复已取消".into());
            }
            if let Some(id) = self.memory_row(p, file)? {
                selected.push(id);
            }
        }
        let primary = match &memory.primary {
            Some(f) => self.memory_row(p, f)?,
            None => None,
        };
        let anchor = match &memory.anchor {
            Some(f) => self.memory_row(p, f)?,
            None => None,
        };
        let tx = self.db.transaction().map_err(error)?;
        tx.execute(
            "DELETE FROM selected WHERE session=?",
            [p.ticket.session as i64],
        )
        .map_err(error)?;
        for row in &selected {
            tx.execute(
                "INSERT OR IGNORE INTO selected VALUES(?,?)",
                params![p.ticket.session as i64, row.0],
            )
            .map_err(error)?;
        }
        tx.commit().map_err(error)?;
        p.selection_revision = p.selection_revision.wrapping_add(1);
        p.primary = primary;
        p.anchor_row = anchor;
        p.anchor = memory.anchor_index;
        p.dirty = true;
        p.preview_changed = true;
        let missing = memory.selected.len() - selected.len();
        Ok(MemoryRestoreSummary {
            selected: selected.len(),
            wanted_selected: memory.selected.len(),
            expanded: 0,
            wanted_expanded: 0,
            notice: if missing == 0 {
                "查询会话身份状态已恢复".into()
            } else {
                format!("查询会话恢复完成；{missing}项消失或身份/条件变化，未恢复这些选择")
            },
        })
    }
    fn build(&self, p: &mut Panel, complete: bool) -> Result<(), String> {
        struct ProgressReset<'a>(&'a Connection);
        impl Drop for ProgressReset<'_> {
            fn drop(&mut self) {
                let _ = self.0.progress_handler(0, None::<fn() -> bool>);
            }
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        if tag_projection::used(&p.options) {self.tags.borrow_mut().current(&self.db)?;}
        let projection = search_adapter::compile(&p.options, p.scope, &p.path)?;
        let values = projection.bound_values(p.ticket.session)?;
        let revision = p
            .revision
            .checked_add(1)
            .ok_or("Search revision exhausted")?;
        let check_budget = || {
            if p.cancel.is_cancelled() {
                Err("Search result rebuild cancelled".to_string())
            } else if Instant::now() > deadline {
                Err("Search result rebuild timed out".to_string())
            } else {
                Ok(())
            }
        };
        check_budget()?;
        // Declare the transaction before its progress guard: even unwinding must
        // remove the cancellation hook before attempting rollback.
        let tx = self.db.unchecked_transaction().map_err(error)?;
        let cancel = p.cancel.clone();
        self.db
            .progress_handler(
                1000,
                Some(move || cancel.is_cancelled() || Instant::now() > deadline),
            )
            .map_err(error)?;
        let reset = ProgressReset(&self.db);
        // Keep both SQL and panel changes private until the whole rebuild commits.
        let staged = (|| -> Result<_, String> {
            tx.execute(
                "DELETE FROM results WHERE session=?",
                [p.ticket.session as i64],
            )
            .map_err(error)?;
            tx.execute(&projection.insert_sql(), rusqlite::params_from_iter(values))
                .map_err(error)?;
            let total: usize = tx
                .query_row(
                    "SELECT count(*) FROM results WHERE session=?",
                    [p.ticket.session as i64],
                    |r| r.get(0),
                )
                .map_err(error)?;
            let mut primary = p.primary;
            let mut removed = 0;
            if complete {
                removed = tx.execute("DELETE FROM selected WHERE session=? AND id NOT IN(SELECT id FROM results WHERE session=?)",params![p.ticket.session as i64,p.ticket.session as i64]).map_err(error)?;
                if let Some(id) = primary {
                    let exists: bool = tx
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM results WHERE session=? AND id=?)",
                            params![p.ticket.session as i64, id.0],
                            |r| r.get(0),
                        )
                        .map_err(error)?;
                    if !exists {
                        primary = None;
                    }
                }
            }
            Ok((total, primary, removed))
        })();
        // A cancelled/expired progress callback must never interrupt cleanup.
        drop(reset);
        // Cancellation is a body failure: require explicit rollback. COMMIT
        // errors are a different boundary; never infer their result from idle.
        let staged=staged.and_then(|state|{check_budget()?;Ok(state)});
        let (total,primary,removed)=match staged {
            Err(message)=>{
                tx.rollback().map_err(|rollback|format!("{message}; explicit rollback failed: {rollback}"))?;
                return Err(message);
            }
            Ok(state)=>{
                tx.commit().map_err(|commit|format!("search projection commit failed; consult the retained transaction outcome: {commit}"))?;
                state
            }
        };
        if removed > 0 { p.selection_revision = p.selection_revision.wrapping_add(1); }
        p.total = total;
        if p.primary != primary {
            p.primary = primary;
            p.preview_changed = true;
        }
        p.revision = revision;
        p.dirty = false;
        if removed > 0 && fm_contracts::diagnostic_env("FM_INDEX_DIAGNOSTICS").is_some() {
            eprintln!(
                "index selection-pruned session={} generation={} total={} removed={}",
                p.ticket.session, p.ticket.generation, p.total, removed
            );
        }
        Ok(())
    }
    fn rows(&self, p: &Panel, start: usize) -> Result<Vec<DirectoryRow>, String> {
        let offset = p.options.query_offset.saturating_add(start);
        let mut q=self.db.prepare("SELECT e.id,e.json,EXISTS(SELECT 1 FROM selected s WHERE s.session=?1 AND s.id=e.id) FROM results r JOIN search_entry e ON e.id=r.id WHERE r.session=?1 ORDER BY r.ordinal LIMIT ?2 OFFSET ?3").map_err(error)?;
        let iter = q
            .query_map(
                params![
                    p.ticket.session as i64,
                    DIRECTORY_PAGE.min(MAX_PAGE.saturating_sub(start)) as i64,
                    offset as i64
                ],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, bool>(2)?,
                    ))
                },
            )
            .map_err(error)?;
        let mut out = vec![];
        let mut bytes = 1024usize;
        for row in iter {
            let (id, text, selected) = row.map_err(error)?;
            let size = text.len() + 256;
            if size > MAX_FRAME_BYTES - 1024 {
                return Err("单条搜索显示数据超过 1 MiB".into());
            }
            if bytes + size > MAX_FRAME_BYTES {
                break;
            }
            bytes += size;
            out.push(DirectoryRow {
                tree_lines: None,
                id: RowId(id),
                entry: serde_json::from_str(&text).map_err(error)?,
                depth: 0,
                expanded: false,
                selected,
                available: true,
                state: LoadState::Complete,
            });
        }
        Ok(out)
    }
}
struct Panel {
    bound_root: Option<LocatedFile>,
    preview_signature: Option<(LocatedFile, u64, u64)>,
    ticket: Ticket,
    path: PathBuf,
    scope: Scope,
    options: ViewOptions,
    query_generation: u64,
    cancel: Cancel,
    reply: SyncSender<DirectoryUpdate>,
    revision: u64,
    selection_revision: u64,
    total: usize,
    primary: Option<RowId>,
    preview_changed: bool,
    dirty: bool,
    anchor: usize,
    anchor_row: Option<RowId>,
    last: Instant,
    cancelled: bool,
    restore: Option<(u64, ViewMemory)>,
}
struct Root {
    awaiting_receipt: bool,
    scan_cancel: Cancel,
    build_paused: bool,
    recovery: Option<cursor_recovery::Checkpoint>,
    backend: Option<(String, String, String)>,
    cursor: Option<ntfs_backend::Cursor>,
    journal: Option<ntfs_backend::Cursor>,
    last_journal: Instant,
    file: LocatedFile,
    epoch: i64,
    state: LoadState,
    queued: bool,
    issues: usize,
}
enum Scan {
    #[cfg(all(windows, any(test, feature="experimental-compact-index")))]
    ObservedEnd { root: PathBuf, epoch: i64, issues: usize, proof: compact_ordinary_observation::Exhausted },
    Backend {
        root: PathBuf,
        epoch: i64,
        mode: String,
        reason: String,
        volume: String,
        cursor: Option<ntfs_backend::Cursor>,
    },
    NormalBaseline {
        root: PathBuf,
        epoch: i64,
    },
    Remove {
        root: PathBuf,
        epoch: i64,
        paths: Vec<PathBuf>,
    },
    Batch {
        root: PathBuf,
        epoch: i64,
        entries: Vec<Entry>,
    },
    End {
        root: PathBuf,
        epoch: i64,
        state: LoadState,
        issues: usize,
    },
}
// Responsiveness target for encoded column work, not a capacity or time limit.
// Old-row deletion and commit/checkpoint work still use the original admission guards.
const SCAN_BATCH_WORK_BYTES: usize = 512 * 1024;
fn scan_push(
    entry: Entry,
    batch: &mut Vec<Entry>,
    bytes: &mut usize,
    root: &Path,
    epoch: i64,
    tx: &SyncSender<Scan>,
) -> Result<(), String> {
    #[cfg(all(test,windows))] let _scan_timing=crate::compact_runtime_router::diagnostics::scan_timing::span(3);
    let json_bytes = serde_json::to_vec(&entry).map_err(error)?.len();
    let size = json_bytes.checked_add(128).ok_or("Index entry frame size overflow")?;
    let limit = MAX_FRAME_BYTES.saturating_sub(raw(root).len() * 3 + 1024);
    if size > limit {
        return Err("单个索引条目超过消息预算".into());
    }
    // The wire bound above stays hard. A legal row larger than the work target
    // is retained as a singleton; scheduling never truncates or rejects its path.
    let encoded = usize::try_from(capacity_batches::encoded_entry_bytes(&entry, root, json_bytes)?)
        .map_err(error)?;
    let work = encoded.checked_add(128).ok_or("Index entry work size overflow")?.max(size);
    let work_limit = SCAN_BATCH_WORK_BYTES.min(limit);
    let mut next_bytes = (*bytes).checked_add(work).ok_or("Index batch work size overflow")?;
    if !batch.is_empty() && next_bytes > work_limit {
        tx.send(Scan::Batch {
            root: root.to_path_buf(),
            epoch,
            entries: std::mem::replace(batch, Vec::with_capacity(128)),
        })
        .map_err(error)?;
        *bytes = 0;
        next_bytes = work;
    }
    batch.push(entry);
    *bytes = next_bytes;
    if batch.len() == 128 || *bytes >= work_limit {
        tx.send(Scan::Batch {
            root: root.to_path_buf(),
            epoch,
            entries: std::mem::replace(batch, Vec::with_capacity(128)),
        })
        .map_err(error)?;
        *bytes = 0;
    }
    Ok(())
}
fn scan(
    root: LocatedFile,
    epoch: i64,
    paths: Option<Vec<PathBuf>>,
    tx: SyncSender<Scan>,
    cache: PathBuf,
    cancel: Cancel,
    exclusions: Arc<exclusions::Compiled>,
    read_scope: ReadScope,
) {
    scan_inner(root, epoch, paths, tx, cache, cancel, exclusions, read_scope, &mut |_,_| false);
}
mod scan_diagnostics;
fn scan_inner(
    root: LocatedFile,
    epoch: i64,
    paths: Option<Vec<PathBuf>>,
    tx: SyncSender<Scan>,
    cache: PathBuf,
    cancel: Cancel,
    exclusions: Arc<exclusions::Compiled>,
    read_scope: ReadScope,
    exhausted: &mut dyn FnMut(usize, scan_diagnostics::Summary) -> bool,
) {
    let _root_scope = match read_scope.authorize(&root.path) {
        Ok(lease)=>lease,
        Err(message)=>{
            let _=tx.send(Scan::End{root:root.path,epoch,state:LoadState::Failed(message),issues:1});
            return;
        }
    };
    let read = match file_reads().enter(&root.path, true, &cancel) {
        Ok(read) => read,
        Err(_) => {
            let _ = tx.send(Scan::End {
                root: root.path,
                epoch,
                state: LoadState::Cancelled,
                issues: 0,
            });
            return;
        }
    };
    let full_ordinary = paths.is_none() && !read_scope.volume_allowed() && !read_scope.inspect_only();
    let mut root_iteration_failed = false;
    let mut issues = 0usize;
    let mut diagnostics=scan_diagnostics::Summary::default();
    #[cfg(all(test,windows))]
    management_ui_tests::wait_for_test_pause(&root.path,&read.cancel);
    #[cfg(all(test,windows))]
    notification_regression_tests::hold_owned_scan(&root.path,&read.cancel);
    #[cfg(all(test,windows))]
    management_ui_tests::wait_for_overflow_scan(&root.path,epoch,&read.cancel);
    let mut batch = Vec::with_capacity(128);
    let mut batch_bytes = 0usize;
    let mut stack = Vec::new();
    let mut state = LoadState::Complete;
    if let Err(e) = _root_scope.verify(&root) {
        let _ = tx.send(Scan::End {
            root: root.path,
            epoch,
            state: LoadState::Failed(e.to_string()),
            issues: 1,
        });
        return;
    }
    if exclusions.excludes(&root.path, root.id.volume, true) {
        let _ = tx.send(Scan::End { root: root.path, epoch, state: LoadState::Complete, issues: 0 });
        return;
    }
    if paths.is_none() && !read_scope.volume_allowed() {
        if tx.send(Scan::Backend{root:root.path.clone(),epoch,mode:"Private enumeration".into(),
            reason:"Explicit roots only; no disk cache, MFT, USN or cursor recovery".into(),
            volume:String::new(),cursor:None}).is_err(){return;}
    }
    if paths.is_none() && read_scope.volume_allowed() {
        #[cfg(windows)]
        {
            #[cfg(all(test, windows))]
            private_read_tests::volume_probe(&root.path);
            let volume = fm_platform_windows::ntfs::volume(&root.path);
            let mut cursor = None;
            let (mode, reason, volume_label) = match volume {
                Ok(v) if v.filesystem.eq_ignore_ascii_case("NTFS") => {
                    let label = format!("{} · {}", v.guid, v.serial);
                    let whole_volume = path_key(&v.mount) == path_key(&root.path);
                    let result = if whole_volume {
                        ntfs_backend::bootstrap(&root, &cache, &read.cancel, |e| {
                            if exclusions.excludes(&e.file.path, root.id.volume, e.is_dir) { return Ok(()); }
                            scan_push(e, &mut batch, &mut batch_bytes, &root.path, epoch, &tx)
                        })
                    } else {
                        (|| {
                            let reader = fm_platform_windows::ntfs::Reader::open(&root.path)
                                .map_err(error)?;
                            let j = reader.journal().map_err(error)?;
                            Ok(ntfs_backend::Cursor {
                                volume: reader.volume.clone(),
                                journal_id: j.id,
                                next_usn: j.next,
                            })
                        })()
                    };
                    match result {
                        Ok(c) => {
                            cursor = Some(c);
                            (
                                if whole_volume {
                                    "NTFS MFT+枚举补齐"
                                } else {
                                    "枚举+NTFS日志"
                                }
                                .to_string(),
                                "真实元数据和硬链接别名通过枚举补齐；游标在索引提交后保存".into(),
                                label,
                            )
                        }
                        Err(e) => (
                            "普通枚举".into(),
                            format!("NTFS只读后端不可用：{e}；未改变权限，安全枚举回退"),
                            label,
                        ),
                    }
                }
                Ok(v) => (
                    "普通枚举".into(),
                    format!("{}卷采用普通枚举", v.filesystem),
                    format!("{} · {}", v.guid, v.serial),
                ),
                Err(e) => (
                    "普通枚举".into(),
                    format!("卷能力不可用：{e}；目录枚举回退"),
                    String::new(),
                ),
            };
            if !batch.is_empty() {
                if tx
                    .send(Scan::Batch {
                        root: root.path.clone(),
                        epoch,
                        entries: std::mem::replace(&mut batch, Vec::with_capacity(128)),
                    })
                    .is_err()
                {
                    return;
                }
                batch_bytes = 0;
            }
            if tx
                .send(Scan::Backend {
                    root: root.path.clone(),
                    epoch,
                    mode,
                    reason,
                    volume: volume_label,
                    cursor,
                })
                .is_err()
            {
                return;
            }
            // MFT candidates are provisional until normal metadata/alias enumeration.
            if tx
                .send(Scan::NormalBaseline {
                    root: root.path.clone(),
                    epoch,
                })
                .is_err()
            {
                return;
            }
        }
    }
    if let Some(paths) = paths {
        if tx
            .send(Scan::Remove {
                root: root.path.clone(),
                epoch,
                paths: paths.clone(),
            })
            .is_err()
        {
            return;
        }
        for path in paths {
            // Remove stale rows above, but never re-ingest our own index outputs.
            if key(&path)==key(&cache)||key(&path).starts_with(&(key(&cache)+"\\")){continue;}
            if read.cancel.is_cancelled() {
                state = LoadState::Cancelled;
                break;
            }
            let scope_lease=match read_scope.authorize_io(&path) {
                Ok(lease)=>lease,
                Err(error)=>{if error.kind()!=std::io::ErrorKind::NotFound {diagnostics.error(scan_diagnostics::Stage::Admission,&error);issues+=1;}continue;}
            };
            match scope_lease.inspect(&path) {
                Ok(entry) => {
                    if exclusions.excludes(&entry.file.path, root.id.volume, entry.is_dir) { diagnostics.excluded();continue; }
                    if entry.is_dir && !entry.is_link {
                        match read_scope.read_dir(&path) {
                            Ok(d) => stack.push((d, scope_lease)),
                            Err(e) => {diagnostics.error(scan_diagnostics::Stage::Directory,&e);issues += 1;},
                        }
                    }
                    if let Err(e) =
                        scan_push(entry, &mut batch, &mut batch_bytes, &root.path, epoch, &tx)
                    {
                        let _ = tx.send(Scan::End {
                            root: root.path.clone(),
                            epoch,
                            state: LoadState::Failed(e),
                            issues: issues + 1,
                        });
                        return;
                    }
                }
                Err(e) => {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        diagnostics.error(scan_diagnostics::Stage::Metadata,&e);issues += 1;
                    }
                }
            }
        }
    } else {
        let scope_lease=match read_scope.authorize(&root.path) {
            Ok(lease)=>lease,Err(message)=>{let _=tx.send(Scan::End{root:root.path,epoch,state:LoadState::Failed(message),issues:1});return;}
        };
        match read_scope.read_dir(&root.path) {
            Ok(d) => stack.push((d, scope_lease)),
            Err(e) => {
                let _ = tx.send(Scan::End {
                    root: root.path,
                    epoch,
                    state: LoadState::Failed(e.to_string()),
                    issues: 1,
                });
                return;
            }
        }
    }
    while !stack.is_empty() {
        let root_level = stack.len() == 1;
        #[cfg(all(test,windows))]
        if root_level && compact_ordinary_observation::test_fault(&root.path,&root.path,2) {
            // Private ReadDir Err terminates its native iterator without a real
            // NO_MORE_FILES. Simulate that aborted root stream, not a child miss.
            root_iteration_failed=true;diagnostics.error(scan_diagnostics::Stage::Iteration,&std::io::Error::other("owned test seam"));issues+=1;break;
        }
        let (dir, _scope_lease) = stack.last_mut().unwrap();
        if read.cancel.is_cancelled() {
            state = LoadState::Cancelled;
            break;
        }
        let next_item={
            #[cfg(all(test,windows))] let _timing=crate::compact_runtime_router::diagnostics::scan_timing::span(0);
            dir.next()
        };
        match next_item {
            None => {
                stack.pop();
            }
            Some(Err(e)) => { diagnostics.error(scan_diagnostics::Stage::Iteration,&e);issues += 1; if root_level { root_iteration_failed = true; } },
            Some(Ok(item))
                if key(&item.path()) == key(&cache)
                    || key(&item.path()).starts_with(&(key(&cache) + "\\")) => { diagnostics.excluded(); }
            Some(Ok(item)) => {
                // App-owned outputs are excluded before any native handle open.
                // Directory rules apply to the whole subtree regardless of file type.
                if exclusions.excludes_directory(&item.path(), root.id.volume) { diagnostics.excluded();continue; }
                let authorization={
                    #[cfg(all(test,windows))] let _timing=crate::compact_runtime_router::diagnostics::scan_timing::span(1);
                    read_scope.authorize_direct_child(_scope_lease,&item.path())
                };
                let scope_lease=match authorization {
                    Ok(lease)=>lease,Err(e)=>{diagnostics.error(scan_diagnostics::Stage::Admission,&e);issues+=1;continue;}
                };
                #[cfg(all(test,windows))]
                let denied=compact_ordinary_observation::test_fault(&root.path,&item.path(),1);
                #[cfg(not(all(test,windows)))]
                let denied=false;
                let inspected={
                    #[cfg(all(test,windows))] let _timing=crate::compact_runtime_router::diagnostics::scan_timing::span(2);
                    if denied{Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied,"R16 owned metadata seam"))}else{scope_lease.inspect()}
                };
                drop(scope_lease); // End borrowed child admission before mutating traversal stack.
                match inspected {
                Err(e) => {diagnostics.error(scan_diagnostics::Stage::Metadata,&e);issues += 1;},
                Ok(entry) => {
                    if exclusions.excludes(&entry.file.path, root.id.volume, entry.is_dir) { diagnostics.excluded();continue; }
                    if entry.is_dir && !entry.is_link {
                        if stack.len() >= 256 {
                            diagnostics.depth();issues += 1;
                        } else {
                            // Child metadata was observed under a borrowed pin. Reacquire
                            // the exact identity before allowing any directory enumeration.
                            let scope_lease=match read_scope.authorize_enumerated_directory(&entry){
                                Ok(lease)=>lease,
                                Err(e)=>{diagnostics.error(scan_diagnostics::Stage::Admission,&e);issues+=1;continue;}
                            };
                            #[cfg(all(test, windows))]
                            let denied = compact_ordinary_observation::test_deny_child(&root.path, &entry.file.path);
                            #[cfg(not(all(test, windows)))]
                            let denied = false;
                            let directory = if denied { Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "R16 owned child enumeration seam")) } else { read_scope.read_dir(&entry.file.path) };
                            match directory {
                                Ok(d) => stack.push((d, scope_lease)),
                                Err(e) => {diagnostics.error(scan_diagnostics::Stage::Directory,&e);issues += 1;},
                            }
                        }
                    }
                    if let Err(e) =
                        scan_push(entry, &mut batch, &mut batch_bytes, &root.path, epoch, &tx)
                    {
                        let _ = tx.send(Scan::End {
                            root: root.path.clone(),
                            epoch,
                            state: LoadState::Failed(e),
                            issues: issues + 1,
                        });
                        return;
                    }
                }
                }
            },
        }
    }
    #[cfg(all(test,windows))] let _eof_timing=crate::compact_runtime_router::diagnostics::scan_timing::span(5);
    drop(stack); // Close all native ReadDir handles before publishing the terminal.
    if read.cancel.is_cancelled() {
        state = LoadState::Cancelled;
        batch.clear();
    }
    if !batch.is_empty()
        && tx
            .send(Scan::Batch {
                root: root.path.clone(),
                epoch,
                entries: batch,
            })
            .is_err()
    {
        return;
    }
    // A blocking final batch send may have crossed a cancellation request.
    // The normal scanner alone attests exhaustion, never an End state string.
    if read.cancel.is_cancelled() { state = LoadState::Cancelled; }
    if full_ordinary && !root_iteration_failed && !matches!(state, LoadState::Cancelled) {
        if exhausted(issues,diagnostics) { return; }
    }
    if issues > 0 && !matches!(state, LoadState::Cancelled) {
        state = LoadState::Partial(format!("{}; {issues} 个路径无法读取或超过安全深度；未静默截断", diagnostics.describe()));
    }
    let _ = tx.send(Scan::End {
        root: root.path,
        epoch,
        state,
        issues,
    });
}

fn next_root_epoch(floor:i64)->Result<i64,String> {
    static LAST_EPOCH: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(error)?.as_millis() as i64;
    let mut previous=LAST_EPOCH.load(Ordering::SeqCst);
    loop {
        let assigned=now.max(floor.checked_add(1).ok_or("索引构建版本已耗尽")?)
            .max(previous.checked_add(1).ok_or("索引构建版本已耗尽")?);
        match LAST_EPOCH.compare_exchange(previous,assigned,Ordering::SeqCst,Ordering::SeqCst) {
            Ok(_)=>return Ok(assigned), Err(current)=>previous=current,
        }
    }
}
fn register(
    store: &Store,
    roots: &mut HashMap<PathBuf, Root>,
    path: PathBuf,
) -> Result<(), String> {
    register_replacing(store, roots, path, None)
}
fn register_replacing(store: &Store, roots: &mut HashMap<PathBuf, Root>, path: PathBuf,
    replacing: Option<&LocatedFile>) -> Result<(), String> {
    let _scope_lease=store.read_scope.authorize(&path)?;
    if let Some(old) = replacing {
        if !roots.get(&old.path).is_some_and(|root| root.file == *old) {
            return Err("索引修改目标身份或位置已过期".into());
        }
    }
    let _read = file_reads().enter(&path, false, &Cancel::default())?;
    let inspected = _scope_lease.inspect(&path).map_err(error)?;
    let file = inspected.file.clone();
    if !inspected.is_dir || inspected.is_link {
        return Err("索引根必须是普通目录；不遍历链接根".into());
    }
    if let Some(old)=replacing {
        let k=key(&file.path);
        if k==key(&old.path)&&file.id!=old.id {
            return Err("原位置的目录身份已改变，未替换；请读取状态核对".into());
        }
        if roots.iter().any(|(path,root)| *path!=old.path &&
            (root.file.id==file.id || k==key(path) || k.starts_with(&(key(path)+"\\")) || key(path).starts_with(&(k.clone()+"\\")))) {
            return Err("新位置与另一个索引范围重叠，未合并或改变任何范围".into());
        }
        // A case-only alias of the captured root is the same location. A rename
        // with the same FileId and a different path is an explicit replacement.
        if file.id==old.id && k==key(&old.path){return Ok(());}
    }
    let moved = roots.iter()
        .filter(|(path, r)| r.file.id == file.id && **path != file.path)
        .map(|(path, _)| path.clone()).collect::<Vec<_>>();
    let moved_pause = moved.iter().find_map(|path| roots.get(path).map(|r| r.build_paused));
    let replaced = roots.get(&file.path).is_some_and(|r| r.file.id != file.id);
    let k = key(&file.path);
    if roots.keys().any(|path| !replacing.is_some_and(|old| old.path == **path) && !moved.contains(path) && !(replaced && **path == file.path)
        && (k == key(path) || k.starts_with(&(key(path) + "\\")))) {
        if replacing.is_some() { return Err("新位置已被另一个索引范围覆盖，原位置保留".into()); }
        return Ok(());
    }
    let mut removed = moved;
    if let Some(old) = replacing { if !removed.contains(&old.path) { removed.push(old.path.clone()); } }
    if replaced { removed.push(file.path.clone()); }
    removed.extend(roots.keys().filter(|path| key(path).starts_with(&(k.clone() + "\\")))
        .filter(|path| !removed.contains(path)).cloned().collect::<Vec<_>>());
    if roots.len().saturating_sub(removed.len()) >= INDEX_ROOT_LIMIT {
        return Err("登记根超过 64 个".into());
    }
    let build_paused = moved_pause.unwrap_or(if replaced { false } else {
        build_intent::paused(&store.db, &file.path)?
    });
    let recovery = if build_paused || !store.read_scope.volume_allowed() { None } else { cursor_recovery::load(store, &file).unwrap_or(None) };
    // A remove/re-add in the same millisecond must not admit the old scan's messages.
    let floor = roots.values().map(|r|r.epoch).max().unwrap_or(0)
        .max(recovery.as_ref().map_or(0,|c|c.epoch));
    let epoch=next_root_epoch(floor)?;
    // Registration/replacement must not discard saved stop intent on a rejected write.
    let tx = store.db.unchecked_transaction().map_err(error)?;
    for path in &removed {
        management::invalidate_root_rows(&tx,path)?;
        build_intent::remove(&tx, path)?;
        tx.execute("DELETE FROM roots WHERE path=?", [raw(path)]).map_err(error)?;
        range_mutation::apply(&tx,range_mutation::Selection::Root(raw(path)),range_mutation::Change::Refresh(-1)).map_err(error)?;
    }
    tx.execute("INSERT OR REPLACE INTO roots VALUES(?,?,?,?)", params![
        raw(&file.path), serde_json::to_string(&file).map_err(error)?, epoch,
        if build_paused { "Cancelled" } else { "pending" }
    ]).map_err(error)?;
    build_intent::set(&tx, &file.path, build_paused)?;
    tx.commit().map_err(error)?;
    for path in removed {
        if let Some(root) = roots.remove(&path) { root.scan_cancel.cancel(); }
    }
    roots.insert(
        file.path.clone(),
        Root {
            awaiting_receipt: false,
            scan_cancel: Cancel::default(),
            build_paused,
            queued: !build_paused && recovery.is_none(),
            recovery,
            file,
            epoch,
            state: if build_paused { LoadState::Cancelled } else { LoadState::Loading },
            backend: None,
            cursor: None,
            journal: None,
            last_journal: Instant::now(),
            issues: 0,
        },
    );
    Ok(())
}
fn state_for(p: &Panel, roots: &HashMap<PathBuf, Root>) -> (LoadState, usize) {
    if p.cancel.is_cancelled() {
        return (LoadState::Cancelled, 0);
    }
    let relevant = roots
        .iter()
        .filter(|(path, _)| {
            p.scope == Scope::Global
                || key(&p.path) == key(path)
                || key(&p.path).starts_with(&(key(path) + "\\"))
        })
        .map(|(_, r)| r)
        .collect::<Vec<_>>();
    if relevant.is_empty() {
        return (LoadState::Failed("范围没有可用的登记根".into()), 1);
    }
    let issues = relevant.iter().map(|r| r.issues).sum();
    if relevant
        .iter()
        .any(|r| matches!(r.state, LoadState::Loading | LoadState::Unknown))
    {
        return (
            LoadState::Partial("索引扫描/重新同步中；计数是已发现的结果".into()),
            issues,
        );
    }
    if let Some(r) = relevant.iter().find(|r| {
        matches!(
            r.state,
            LoadState::Failed(_) | LoadState::Partial(_) | LoadState::Cancelled
        )
    }) {
        return (r.state.clone(), issues);
    }
    (
        if p.total == 0 {
            LoadState::Empty
        } else {
            LoadState::Complete
        },
        issues,
    )
}
fn state_with_programs(store:&Store,p:&Panel,roots:&HashMap<PathBuf,Root>)->(LoadState,usize) {
    let (state,issues)=state_for(p,roots);
    if p.scope!=Scope::Global || !search_adapter::uses_program_catalog(&p.options) {return(state,issues);}
    let apps=p.options.search.as_ref().is_some_and(|search|search.category.builtin.as_deref()==Some("Apps"));
    store.programs.state(state,if apps {0}else{issues},apps || roots.is_empty(),p.total)
}
/// A global query searches registered scopes, not the incidental UI page directory.
/// An explicit captured identity remains a binding contract for existing callers.
fn bind_query_root(scope: Scope, path: &Path, expected: Option<FileId>, cancel: &Cancel) -> Result<Option<LocatedFile>, String> {
    bind_query_root_scoped(&ReadScope::ordinary(),scope,path,expected,cancel)
}
fn bind_query_root_scoped(read_scope:&ReadScope, scope: Scope, path: &Path, expected: Option<FileId>, cancel: &Cancel) -> Result<Option<LocatedFile>, String> {
    if scope == Scope::Global && expected.is_none() { return Ok(None); }
    let _read = file_reads().enter(path, false, cancel)?;
    let bound = read_scope.locate(path).map_err(error)?;
    if expected.is_some_and(|id| id != bound.id) {
        return Err("保存的查询根身份已变化，未登记替换目录".into());
    }
    Ok(Some(bound))
}
fn summary(
    store: &Store,
    p: &mut Panel,
    roots: &HashMap<PathBuf, Root>,
) -> Result<DirectoryUpdate, String> {
    let _read = if p.scope == Scope::Global || p.cancel.is_cancelled() {
        None
    } else {
        Some(file_reads().enter(&p.bound_root.as_ref().ok_or("Directory query root missing")?.path, false, &p.cancel)?)
    };
    let _scope_lease=if p.scope==Scope::Global||p.cancel.is_cancelled(){None}else{
        Some(store.read_scope.authorize(&p.bound_root.as_ref().ok_or("Directory query root missing")?.path)?)
    };
    // A suspended panel cannot invalidate private selection from a transient old
    // location. Known relocation metadata follows separately; wake revalidates.
    let root_error = if p.scope == Scope::Global || p.cancel.is_cancelled() {
        None
    } else {
        _scope_lease.as_ref().ok_or("Directory query root lease missing")?.verify(p.bound_root.as_ref().ok_or("Directory query root missing")?).err()
    };
    if root_error.is_some() {
        if fm_contracts::diagnostic_env("FM_INDEX_DIAGNOSTICS").is_some() {
            eprintln!(
                "index root-unavailable session={} generation={}",
                p.ticket.session, p.ticket.generation
            );
        }
        store
            .db
            .execute(
                "DELETE FROM results WHERE session=?",
                [p.ticket.session as i64],
            )
            .map_err(error)?;
        let removed = store
            .db
            .execute(
                "DELETE FROM selected WHERE session=?",
                [p.ticket.session as i64],
            )
            .map_err(error)?;
        if removed > 0 { p.selection_revision = p.selection_revision.wrapping_add(1); }
        p.total = 0;
        p.primary = None;
        p.preview_changed = true;
    } else if p.dirty && !p.cancel.is_cancelled() {
        store.build(
            p,
            matches!(
                state_with_programs(store,p,roots).0,
                LoadState::Complete | LoadState::Empty
            ),
        )?;
    }
    let selected = store
        .db
        .query_row(
            "SELECT count(*) FROM selected WHERE session=?",
            [p.ticket.session as i64],
            |r| r.get(0),
        )
        .map_err(error)?;
    let primary = p
        .primary
        .and_then(|id| store.entry(id).ok().map(|e| (id, e)));
    let signature = primary
        .as_ref()
        .map(|(_, e)| (e.file.clone(), e.size, e.modified_ms));
    if p.preview_signature != signature {
        p.preview_changed = true;
        p.preview_signature = signature;
    }
    let primary_index = p
        .primary
        .and_then(|id| {
            store
                .db
                .query_row(
                    "SELECT ordinal FROM results WHERE session=? AND id=?",
                    params![p.ticket.session as i64, id.0],
                    |r| r.get::<_, usize>(0),
                )
                .ok()
        })
        .and_then(|i| i.checked_sub(p.options.query_offset));
    if let Some(row) = p.anchor_row {
        if let Ok(ordinal) = store.db.query_row(
            "SELECT ordinal FROM results WHERE session=? AND id=?",
            params![p.ticket.session as i64, row.0],
            |r| r.get::<_, usize>(0),
        ) {
            if let Some(index) = ordinal.checked_sub(p.options.query_offset) {
                if index < MAX_PAGE {
                    p.anchor = index;
                }
            }
        }
    }
    p.anchor = p.anchor.min(
        MAX_PAGE
            .min(p.total.saturating_sub(p.options.query_offset))
            .saturating_sub(1),
    );
    let (mut state, mut issues) = state_with_programs(store,p,roots);
    if let Some(e) = root_error {
        state = LoadState::Failed(format!("查询目录身份失效：{e}；拒绝同位置的新对象"));
        issues += 1;
    }
    p.last = Instant::now();
    p.dirty = false;
    Ok(DirectoryUpdate::View(ViewSummary {
            cache_epoch: 0, selection_revision: p.selection_revision, memory_revision: 0, cached_rows: Vec::new(),
        metadata:Default::default(),
        selection_size: SelectionSize::unknown(selected),
        ticket: p.ticket,
        revision: p.revision,
        query_generation: p.query_generation,
        root: RowId(0),
        rows: MAX_PAGE.min(p.total.saturating_sub(p.options.query_offset)),
        total: p.total,
        selected,
        state,
        issues,
        unknown: 0,
        anchor_index: p.anchor,
        preview_changed: std::mem::take(&mut p.preview_changed),
        primary,
        primary_index,
        root_file: p.bound_root.clone(),
    }))
}
fn emit(
    reply: &SyncSender<DirectoryUpdate>,
    event: DirectoryUpdate,
    pending: &mut VecDeque<(SyncSender<DirectoryUpdate>, DirectoryUpdate)>,
) {
    match reply.try_send(event) {
        Ok(()) => {}
        Err(TrySendError::Full(e)) => {
            if matches!(
                &e,
                DirectoryUpdate::View(_) | DirectoryUpdate::IndexBackend { .. }
            ) {
                if let Some((_, old)) = pending.iter_mut().rev().find(|(_, old)| {
                    crate::ipc::event_ticket(old) == crate::ipc::event_ticket(&e)
                        && std::mem::discriminant(old) == std::mem::discriminant(&e)
                }) {
                    *old = e;
                    return;
                }
            }
            assert!(
                pending.len() < 128,
                "index actor reply budget exceeded (128)"
            );
            pending.push_back((reply.clone(), e));
        }
        Err(TrySendError::Disconnected(_)) => {}
    }
}
struct JournalReady {
    recovery_epoch: Option<i64>,
    root: PathBuf,
    epoch: i64,
    result: Result<(ntfs_backend::Cursor, Vec<fm_platform_windows::ntfs::Record>), String>,
}
// Shared by the actor and deterministic fault tests. Stop at the first unknown
// outcome; do not invoke the callback for another root or publish its journal.
fn checkpoint_ready(roots:&mut HashMap<PathBuf,Root>,mut persist:impl FnMut(&Path,&ntfs_backend::Cursor)->Result<(),cursor_recovery::ProofFailure>)->Result<(),cursor_recovery::ProofFailure>{
    for (root,r) in roots.iter_mut(){
        if matches!(r.state,LoadState::Complete|LoadState::Empty){
            if let Some(cursor)=r.cursor.take(){
                match persist(root,&cursor){
                    Ok(())=>r.journal=Some(cursor),
                    Err(failure) if failure.must_close()=>return Err(failure),
                    Err(failure)=>scan_lifecycle::fail(r,format!("游标证明未更新：{failure}")),
                }
            }
        }
    }
    Ok(())
}
fn persist_cursor(store: &mut Store, root: &Path, c: &ntfs_backend::Cursor) -> Result<(), cursor_recovery::ProofFailure> {
    cursor_recovery::persist(store, root, c)
}
fn journal_paths(
    store: &Store,
    root: &LocatedFile,
    records: &[fm_platform_windows::ntfs::Record],
) -> Result<Option<Vec<PathBuf>>, String> {
    let mut paths = std::collections::HashSet::<PathBuf>::new();
    let entries = |frn: u64, dirs: bool| -> Result<Vec<Entry>, String> {
        let mut q = store
            .db
            .prepare("SELECT json FROM entry WHERE root=? AND identity=? AND (?=0 OR dir=1)")
            .map_err(error)?;
        let items = q
            .query_map(
                params![raw(&root.path), format!("{}:{}", root.id.volume, frn), dirs],
                |r| r.get::<_, String>(0),
            )
            .map_err(error)?;
        items
            .map(|j| serde_json::from_str::<Entry>(&j.map_err(error)?).map_err(error))
            .collect()
    };
    for record in records {
        let known = entries(record.file, false)?;
        let parents = if record.parent == root.id.object {
            vec![root.path.clone()]
        } else {
            entries(record.parent, true)?
                .into_iter()
                .map(|e| e.file.path)
                .collect()
        };
        let relevant = !known.is_empty() || !parents.is_empty();
        if relevant
            && ((record.attributes & 0x10 != 0 && record.reason & 0x3700 != 0)
                || record.reason & 0x10000 != 0)
        {
            return Ok(None);
        }
        for e in known {
            paths.insert(e.file.path);
        }
        for parent in parents {
            paths.insert(parent.join(&record.name));
        }
        paths.retain(|path| {
            key(path) != key(&store.cache) && !key(path).starts_with(&(key(&store.cache) + "\\"))
        });
        if paths.len() > 1024 {
            return Ok(None);
        }
    }
    Ok(Some(paths.into_iter().collect()))
}

// Reauthorize the retained actor path at the last boundary before metadata IO.
// The named lease lives through verify; authorization errors never call verify.
fn verify_released_root(store: &Store, file: &LocatedFile) -> Result<(), String> {
    let _scope_lease = store.read_scope.authorize(&file.path)?;
    #[cfg(all(test, windows))]
    private_read_tests::release_verify_probe(&file.path);
    _scope_lease.verify(file).map_err(error)
}

// The same FIFO barrier used by the actor, extracted only for focused regression.
fn release_read_pause(
    store: &Store,
    roots: &mut HashMap<PathBuf, Root>,
    panels: &mut HashMap<u64, Panel>,
    guard: PauseGuard,
    paths: Vec<PathBuf>,
    resume: Vec<(Ticket, Cancel)>,
) {
    // The coordinator has completed and released its mutation handles.
    // This FIFO barrier owns the pause until root identity checks finish.
    // A vanished/moved root keeps private row identities for its receipt.
    for r in roots.values_mut() {
        if paths.iter().any(|p| {
            let a = path_key(&r.file.path);
            let b = path_key(p);
            a == b
                || a.starts_with(&(b.clone() + "005c"))
                || b.starts_with(&(a + "005c"))
        }) && verify_released_root(store, &r.file).is_err()
        {
            r.awaiting_receipt = true;
            r.epoch += 1;
            r.queued = false;
            r.cursor = None;
            r.journal = None;
            r.recovery = None;
            r.state = LoadState::Partial(
                "已捕获操作后根位置失效；保留私有身份，等待位置回执".into(),
            );
            let _=store.db.execute("UPDATE roots SET epoch=?,state='awaiting captured receipt' WHERE path=?",params![r.epoch,raw(&r.file.path)]);
        }
    }
    drop(guard);
    for (ticket, cancel) in resume {
        if let Some(p) = panels
            .get_mut(&ticket.session)
            .filter(|p| p.ticket == ticket)
        {
            let valid = p.scope == Scope::Global
                || p.bound_root.as_ref().is_some_and(|root| store.read_scope.authorize(&root.path).ok().is_some_and(|_scope_lease| file_reads().enter(&root.path, false, &cancel).ok().is_some_and(|_lease| _scope_lease.verify(root).is_ok())));
            if valid {
                p.cancel = cancel;
                p.cancelled = false;
                p.dirty = true;
            }
        }
    }
}

fn run(mut store: Store, rx: Receiver<Command>) {
    let mut roots = HashMap::<PathBuf, Root>::new();
    let mut panels = HashMap::<u64, Panel>::new();
    let mut journal_job: Option<(Instant, Cancel, std::thread::JoinHandle<()>)> = None;
    // Independent handles allow shutdown while a root/panel iterator is borrowed.
    let mut root_shutdown = Vec::<Cancel>::new();
    let mut panel_shutdown = Vec::<(Cancel, Ticket, SyncSender<DirectoryUpdate>)>::new();
    // Error strings never authorize continuation: the connection owns the typed
    // terminal latch. Cancel producers before any later root SQL or publication.
    macro_rules! stop_on_storage_failure {
        () => { if store.storage_failed || store.db.must_close() {
            for cancel in &root_shutdown { cancel.cancel(); }
            if let Some((_, cancel, _)) = &journal_job { cancel.cancel(); }
            let message = format!("索引写入器已停止；重新打开后核验恢复状态：{:?}", store.db.last_failure());
            for (cancel, ticket, reply) in &panel_shutdown {
                cancel.cancel();
                let _ = reply.try_send(DirectoryUpdate::Error { ticket: *ticket, message: message.clone() });
            }
            return;
        }};
    }
    let (mut pending, mut active) = (
        VecDeque::<(SyncSender<DirectoryUpdate>, DirectoryUpdate)>::new(),
        None::<(PathBuf, i64)>,
    );
    let (stx, srx) = mpsc::sync_channel(4);
    let (wtx, wrx) = mpsc::sync_channel::<notify::Result<notify::Event>>(32);
    let overflow = Arc::new(AtomicBool::new(false));
    #[cfg(all(test,windows))]
    let notification_probe=notification_regression_tests::capture(&store.cache,wtx.clone(),stx.clone());
    #[cfg(all(test,windows))]
    management_ui_tests::capture_actor_overflow(&store.cache,overflow.clone());
    #[cfg(all(test,windows))]
    notification_regression_tests::monitor_contract_tests::capture_overflow(&store.cache,overflow.clone());
    // Recursive OS notifications can cross reparse boundaries. Private fixtures
    // use bounded explicit enumeration/refresh, not recursive native monitors.
    let mut watcher = if store.read_scope.volume_allowed() { WatchManager::start_with_cache(wtx, overflow.clone(), Some(store.cache.clone())) } else { None };
    let mut monitor_paths = std::collections::HashSet::<PathBuf>::new();
    // Reopen registered roots, but every root starts a new epoch: no unverified persisted freshness.
    let saved = store
        .db
        .prepare("SELECT roots.entry,COALESCE(root_build_intent.stopped,0) FROM roots LEFT JOIN root_build_intent ON root_build_intent.path=roots.path")
        .ok()
        .and_then(|mut s| {
            s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))
                .ok()
                .map(|r| r.filter_map(Result::ok).collect::<Vec<_>>())
        })
        .unwrap_or_default();
    stop_on_storage_failure!();
    for (text, build_paused) in saved {
        stop_on_storage_failure!();
        if !store.read_scope.volume_allowed() { break; }
        if let Ok(file) = serde_json::from_str::<LocatedFile>(&text) {
            if fm_platform_windows::verify(&file).is_ok() {
                let _ = register(&store, &mut roots, file.path.clone());
                stop_on_storage_failure!();
                if let Some(w) = &mut watcher {
                    let _ = w.watch(&file.path, RecursiveMode::Recursive);
                }
            } else {
                let epoch = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as i64;
                let _ = store.db.execute(
                    "UPDATE roots SET epoch=?,state='unavailable' WHERE path=?",
                    params![epoch, raw(&file.path)],
                );
                stop_on_storage_failure!();
                roots.insert(
                    file.path.clone(),
                    Root {
                        awaiting_receipt: false,
                        scan_cancel: Cancel::default(),
                        build_paused,
                        recovery: None,
                        file,
                        epoch,
                        state: LoadState::Failed(
                            "登记根身份不可用；未读取旧索引作为当前结果".into(),
                        ),
                        queued: false,
                        backend: None,
                        cursor: None,
                        journal: None,
                        last_journal: Instant::now(),
                        issues: 1,
                    },
                );
            }
        }
    }
    let (jtx, jrx) = mpsc::sync_channel::<JournalReady>(1);
    let mut resync_at = None;
    let mut delta_at = None;
    let mut changed = Vec::<PathBuf>::new();
    let mut disconnected = false;
    let mut monitoring_error = if watcher.is_none() && store.read_scope.volume_allowed() {
        Some("原生通知后端不可用；索引需手动刷新".to_string())
    } else {
        None
    };
    loop {
        root_shutdown = roots.values().map(|r|r.scan_cancel.clone()).collect();
        panel_shutdown = panels.values().map(|p|(p.cancel.clone(),p.ticket,p.reply.clone())).collect();
        stop_on_storage_failure!();
        let tags_changed = store.read_scope.volume_allowed() && panels.values().any(|p|!p.cancel.is_cancelled()&&tag_projection::used(&p.options)) && store.tags.borrow_mut().poll(&store.db);
        stop_on_storage_failure!();
        if tags_changed {
            for p in panels.values_mut().filter(|p|tag_projection::used(&p.options)){p.dirty=true;}
        }
        #[cfg(all(test,windows))]
        notification_regression_tests::inspect(&notification_probe,&store,panels.len(),&active);
        let programs_active=panels.values().any(|p|p.scope==Scope::Global && !p.cancel.is_cancelled());
        let programs_changed = store.read_scope.volume_allowed() && store.programs.tick(&store.db,programs_active);
        stop_on_storage_failure!();
        if programs_changed {
            for p in panels.values_mut().filter(|p|p.scope==Scope::Global) {p.dirty=true;}
        }
        if let Some(w) = &mut watcher {
            for path in monitor_paths.clone() {
                if !roots.contains_key(&path) {
                    let _ = w.unwatch(&path);
                    monitor_paths.remove(&path);
                }
            }
            for path in roots.keys() {
                if monitor_paths.insert(path.clone()) {
                    let _ = w.watch(path, RecursiveMode::Recursive);
                }
            }
            let was_unhealthy = monitoring_error.is_some();
            let unhealthy = w.poll();
            monitoring_error = unhealthy.then(|| "native monitors are registering or paused; synchronization resumes after captured operations".into());
            if was_unhealthy != unhealthy {
                for p in panels.values_mut() {
                    p.dirty = true;
                }
            }
        }
        while let Some((reply, event)) = pending.pop_front() {
            match reply.try_send(event) {
                Ok(()) => {}
                Err(TrySendError::Full(e)) => {
                    pending.push_front((reply, e));
                    break;
                }
                Err(TrySendError::Disconnected(_)) => {}
            }
        }
        // At most one queue-capacity batch: a continuous producer cannot starve scans or commands.
        for _ in 0..32 {
            let Ok(event)=wrx.try_recv() else {break;};
            match event {
                Ok(e) => {
                    if !e.paths.is_empty() {
                        for path in e.paths {
                            if key(&path)==key(&store.cache)||key(&path).starts_with(&(key(&store.cache)+"\\")){continue;}
                            if !changed.iter().any(|old|key(old)==key(&path)){changed.push(path);}
                        }
                        if !changed.is_empty(){delta_at.get_or_insert_with(||Instant::now()+Duration::from_millis(150));}
                        if changed.len() > 1024 {
                            changed.clear();
                            delta_at = None;
                            resync_at = Some(Instant::now());
                        }
                    }
                }
                Err(e) => {
                    monitoring_error = Some(format!("通知异常：{e}；需要重新同步"));
                    resync_at = Some(Instant::now());
                }
            }
        }
        if overflow.swap(false, Ordering::AcqRel) {
            for r in roots.values_mut().filter(|r|scan_lifecycle::automatic(r)) {
                r.state = LoadState::Partial("通知队列溢出；正在重新同步".into());
            }
            for p in panels.values_mut() {
                p.dirty = true;
            }
            resync_at = Some(Instant::now());
        }
        if let Some(when) = resync_at {
            if Instant::now() >= when && active.is_none() {
                if let Err(e)=scan_lifecycle::resync(&mut store.db,&mut roots) {
                    for r in roots.values_mut().filter(|r|scan_lifecycle::automatic(r)) {
                        scan_lifecycle::fail(r,format!("索引重同步未提交：{e}"));
                    }
                }
                stop_on_storage_failure!();
                for p in panels.values_mut() {
                    p.dirty = true;
                }
                resync_at = None;
            }
        }
        if let Some(when) = delta_at {
            if Instant::now() >= when
                && active.is_none()
                && resync_at.is_none()
                && journal_job.is_none()
                && !roots.values().any(|r| r.recovery.is_some())
                && !changed.iter().any(|p| file_reads().paused(p, false))
            {
                let mut paths = std::mem::take(&mut changed);
                paths.sort_by_key(|p| key(p).len());
                paths.dedup();
                let mut chosen = Vec::<PathBuf>::new();
                for path in paths {
                    if !chosen
                        .iter()
                        .any(|p| key(&path) == key(p) || key(&path).starts_with(&(key(p) + "\\")))
                    {
                        chosen.push(path);
                    }
                }
                let mut groups = HashMap::<PathBuf, Vec<PathBuf>>::new();
                for path in chosen {
                    if let Some((root, _)) = roots.iter().find(|(root, _)| {
                        key(&path) == key(root) || key(&path).starts_with(&(key(root) + "\\"))
                    }) {
                        if roots.get(root).is_some_and(|r|scan_lifecycle::automatic(r)) {
                            groups.entry(root.clone()).or_default().push(path);
                        }
                    }
                }
                // Mark every source/target group before the first scan. Otherwise a target-first
                // cross-root move creates a new RowId before its old location is marked.
                for (root, paths) in &groups {
                    if let Some(r) = roots.get_mut(root) {
                        r.state = LoadState::Loading;
                    }
                    for path in paths {
                        let k = key(path);
                        if let Err(e)=range_mutation::apply(&store.db,range_mutation::Selection::PathRange{root:raw(root),key:k,pattern:format!("{}\\\\%", escape_like(&key(path)))},range_mutation::Change::Refresh(-1)) {
                            scan_lifecycle::fail(roots.get_mut(root).unwrap(),format!("索引变更标记未提交：{e}"));
                            break;
                        }
                    }
                    stop_on_storage_failure!();
                }
                stop_on_storage_failure!();
                if let Some(root) = groups.keys().next().cloned() {
                    let paths = groups.remove(&root).unwrap();
                    if let Some(r) = roots.get_mut(&root).filter(|r|scan_lifecycle::automatic(r)) {
                        r.state = LoadState::Loading;
                        let file = r.file.clone();
                        let epoch = r.epoch;
                        let tx = stx.clone();
                        let scan_cache = store.cache.clone();
                        let scan_cancel = r.scan_cancel.clone();
                        root_shutdown.push(scan_cancel.clone());
                        let scan_exclusions = store.exclusions.clone();
                        let scan_scope = store.read_scope.clone();
                        active = Some((root, epoch));
                        if let Err(e) = thread::Builder::new()
                            .name("fm-index-delta".into())
                            .spawn(move || {
                                scan(file, epoch, Some(paths), tx, scan_cache, scan_cancel, scan_exclusions, scan_scope)
                            }) {
                            active = None;
                            scan_lifecycle::fail(r,format!("索引扫描线程未启动：{e}"));
                        }
                    }
                }
                for (_, paths) in groups {
                    changed.extend(paths);
                }
                delta_at = if changed.is_empty() {
                    None
                } else {
                    Some(Instant::now())
                };
                for p in panels.values_mut() {
                    p.dirty = true;
                }
            }
        }
        if let Some((started, cancel, thread)) = &journal_job {
            if started.elapsed() > Duration::from_secs(8) && !cancel.is_cancelled() {
                cancel.cancel();
                let _ = fm_platform_windows::cancel_thread_io(thread);
            }
        }
        if let Ok(done) = jrx.try_recv() {
            if let Some((_, _, thread)) = journal_job.take() {
                let _ = thread.join();
            }
            if roots.get(&done.root).is_some_and(|r| r.epoch == done.epoch && scan_lifecycle::automatic(r)) {
                let result = done.result.map_err(cursor_recovery::ProofFailure::NotStarted).and_then(|(cursor, records)| {
                    let file = &roots[&done.root].file;
                    let paths = journal_paths(&store, file, &records).map_err(cursor_recovery::ProofFailure::NotStarted)?;
                    if let (Some(previous), Some(paths)) = (done.recovery_epoch, &paths) {
                        cursor_recovery::promote(&mut store, file, previous, done.epoch, paths)?;
                    }
                    Ok((cursor, paths))
                });
                stop_on_storage_failure!();
                if result.as_ref().err().is_some_and(|failure|failure.must_close()) {
                    let message=format!("USN恢复事务结果未知；写入器停止：{}",result.as_ref().err().unwrap());
                    for r in roots.values_mut(){scan_lifecycle::fail(r,message.clone());}
                    for p in panels.values(){let _=p.reply.try_send(DirectoryUpdate::Error{ticket:p.ticket,message:message.clone()});}
                    return;
                }
                if let Some(r) = roots.get_mut(&done.root) {
                    r.recovery = None;
                }
                match result {
                    Ok((cursor, Some(paths))) => {
                        if let Some(r) = roots.get_mut(&done.root) {
                            r.cursor = Some(cursor);
                            if done.recovery_epoch.is_some() {
                                r.state = if paths.is_empty() {
                                    LoadState::Complete
                                } else {
                                    LoadState::Loading
                                };
                                r.backend = Some((
                                    "USN游标恢复".into(),
                                    "根身份、卷和日志连续性已验证；变更元数据提交后推进游标".into(),
                                    String::new(),
                                ));
                            }
                        }
                        if !paths.is_empty() {
                            changed.extend(paths);
                            delta_at = Some(Instant::now());
                        }
                    }
                    Ok((_, None)) => {
                        if let Some(r) = roots.get_mut(&done.root) {
                            r.epoch += 1;
                            r.queued = true;
                            r.state =
                                LoadState::Partial("USN结构/别名或预算需重新枚举，未截断".into());
                            r.cursor = None;
                        }
                        let r = &roots[&done.root];
                        let rebuild_epoch=r.epoch;
                        if let Err(failure)=write_outcome::batch(&mut store.db,|tx|{
                            tx.execute("DELETE FROM volume_cursor WHERE root=?",[raw(&done.root)])?;
                            tx.execute("DELETE FROM cursor_checkpoint WHERE root=?",[raw(&done.root)])?;
                            tx.execute("INSERT OR IGNORE INTO index_dirty(root) VALUES(?)",[raw(&done.root)])?;
                            tx.execute("UPDATE roots SET epoch=?,state='USN rebuild' WHERE path=?",params![rebuild_epoch,raw(&done.root)])?;
                            Ok(())
                        }){
                            let message=format!("USN重建标记未提交；写入器停止：{failure}");
                            for r in roots.values_mut(){scan_lifecycle::fail(r,message.clone());}
                            for p in panels.values(){let _=p.reply.try_send(DirectoryUpdate::Error{ticket:p.ticket,message:message.clone()});}
                            return;
                        }
                    }
                    Err(reason) => {
                        let reason=reason.to_string();
                        if let Some(r) = roots.get_mut(&done.root) {
                            r.journal = None;
                            r.cursor = None;
                            r.epoch += 1;
                            r.queued = true;
                            r.state =
                                LoadState::Partial(format!("USN失效/读取受限：{reason}；重新枚举"));
                            r.backend = Some(("普通枚举".into(), reason, String::new()));
                        }
                        let r = &roots[&done.root];
                        let recovery_epoch=r.epoch;
                        if let Err(failure)=write_outcome::batch(&mut store.db,|tx|{
                            tx.execute("DELETE FROM volume_cursor WHERE root=?",[raw(&done.root)])?;
                            tx.execute("DELETE FROM cursor_checkpoint WHERE root=?",[raw(&done.root)])?;
                            tx.execute("INSERT OR IGNORE INTO index_dirty(root) VALUES(?)",[raw(&done.root)])?;
                            tx.execute("UPDATE roots SET epoch=?,state='USN recovery' WHERE path=?",params![recovery_epoch,raw(&done.root)])?;
                            Ok(())
                        }) {
                            // Even confirmed rollback cannot safely run the queued
                            // scan: its required invalidation did not commit.
                            let message=format!("USN失效标记未提交；写入器停止：{failure}");
                            for r in roots.values_mut(){scan_lifecycle::fail(r,message.clone());}
                            for p in panels.values(){let _=p.reply.try_send(DirectoryUpdate::Error{ticket:p.ticket,message:message.clone()});}
                            return;
                        }
                    }
                }
                for p in panels.values_mut() {
                    p.dirty = true;
                }
            }
        }
        #[cfg(windows)]
        if store.read_scope.volume_allowed() && journal_job.is_none() && active.is_none() && changed.is_empty() && !panels.is_empty() {
            if let Some((root, r)) = roots.iter_mut().find(|(_, r)| {
                !r.queued
                    && (r.recovery.is_some()
                        || (r.journal.is_some()
                            && matches!(r.state, LoadState::Complete | LoadState::Empty)
                            && r.last_journal.elapsed() > Duration::from_secs(1)))
            }) {
                r.last_journal = Instant::now();
                let file = r.file.clone();
                let epoch = r.epoch;
                let root = root.clone();
                let recovery_epoch = r.recovery.as_ref().map(|c| c.epoch);
                let saved = r
                    .recovery
                    .as_ref()
                    .map(|c| c.cursor.clone())
                    .or_else(|| r.journal.clone())
                    .unwrap();
                let tx = jtx.clone();
                let cancel = Cancel::default();
                let token = cancel.clone();
                if let Ok(thread) =
                    thread::Builder::new()
                        .name("fm-index-usn".into())
                        .spawn(move || {
                            #[cfg(all(test, windows))]
                            private_read_tests::volume_probe(&file.path);
                            let result = ntfs_backend::changes(&file, &saved, &token);
                            let _ = tx.send(JournalReady {
                                recovery_epoch,
                                root,
                                epoch,
                                result,
                            });
                        })
                {
                    journal_job = Some((Instant::now(), cancel, thread));
                }
            }
        }
        // Do not advance past metadata that has not yet committed, including watcher deltas.
        if store.read_scope.volume_allowed() && active.is_none()
            && changed.is_empty()
            && !roots
                .values()
                .any(|r| r.queued || matches!(r.state, LoadState::Loading | LoadState::Unknown))
        {
            if let Err(failure)=checkpoint_ready(&mut roots,|root,cursor|persist_cursor(&mut store,root,cursor)) {
                // Unknown checkpoint commit is actor-fatal, just like a batch:
                // no next root, Scan::End, cleanup, or cursor publication runs.
                let message=format!("游标证明提交结果未知；写入器停止，重新打开后核验：{failure}");
                for r in roots.values_mut(){scan_lifecycle::fail(r,message.clone());}
                if let Some((_,cancel,_))=&journal_job{cancel.cancel();}
                for p in panels.values(){let _=p.reply.try_send(DirectoryUpdate::Error{ticket:p.ticket,message:message.clone()});}
                return;
            }
        }

        stop_on_storage_failure!();
        for _ in 0..4 {
            stop_on_storage_failure!();
            let Ok(event) = srx.try_recv() else {
                break;
            };
            match event {
                #[cfg(all(windows, any(test, feature="experimental-compact-index")))]
                Scan::ObservedEnd { .. } => continue, // compact-only typed terminal, never legacy ingress
                Scan::Backend {
                    root,
                    epoch,
                    mode,
                    reason,
                    volume,
                    cursor,
                } => {
                    if let Some(r) = roots.get_mut(&root).filter(|r| r.epoch == epoch && !matches!(r.state,LoadState::Failed(_))) {
                        let reason = reason.chars().take(512).collect::<String>();
                        if let Err(e) = store.db.execute(
                            "INSERT OR REPLACE INTO backend VALUES(?,?,?,?)",
                            params![raw(&root), mode, reason, volume],
                        ) {
                            scan_lifecycle::fail(r,format!("索引后端状态未提交：{e}"));
                            stop_on_storage_failure!();
                            continue;
                        }
                        stop_on_storage_failure!();
                        r.backend = Some((mode.clone(), reason.clone(), volume.clone()));
                        r.cursor = if store.read_scope.volume_allowed() { cursor } else { None };
                        for p in panels.values() {
                            if p.scope == Scope::Global
                                || key(&p.path) == key(&root)
                                || key(&p.path).starts_with(&(key(&root) + "\\"))
                            {
                                emit(
                                    &p.reply,
                                    DirectoryUpdate::IndexBackend {
                                        ticket: p.ticket,
                                        mode: mode.clone(),
                                        reason: reason.clone(),
                                        volume: volume.clone(),
                                    },
                                    &mut pending,
                                );
                            }
                        }
                    }
                }
                Scan::NormalBaseline { root, epoch } => {
                    if let Some(r)=roots.get_mut(&root).filter(|r|r.epoch==epoch && !matches!(r.state,LoadState::Failed(_))) {
                        if let Err(e)=range_mutation::apply(&store.db,range_mutation::Selection::RootEpoch{root:raw(&root),epoch},range_mutation::Change::Refresh(1)) {
                            scan_lifecycle::fail(r,format!("索引基线未提交：{e}"));
                        }
                    }
                }
                Scan::Remove { root, epoch, paths } => {
                    if !roots.get(&root).is_some_and(|r|r.epoch==epoch && !matches!(r.state,LoadState::Failed(_))) {
                        continue;
                    }
                    for path in paths {
                        let k = key(&path);
                        if let Err(e)=range_mutation::apply(&store.db,range_mutation::Selection::PathRange{root:raw(&root),key:k,pattern:format!("{}\\\\%",escape_like(&key(&path)))},range_mutation::Change::Refresh(-1)) {
                            scan_lifecycle::fail(roots.get_mut(&root).unwrap(),format!("索引变更标记未提交：{e}"));
                            break;
                        }
                    }
                    for p in panels.values_mut() {
                        p.dirty = true;
                    }
                }
                Scan::Batch {
                    root,
                    epoch,
                    entries,
                } => {
                    if !roots.get(&root).is_some_and(|r| r.epoch == epoch && !matches!(r.state,LoadState::Failed(_))) {
                        continue;
                    }
                    #[cfg(all(test,windows))]
                    notification_regression_tests::hold_owned_batch(&root);
                    let mut batch_end=write_outcome::End::NotStarted;
                    let mut write_failure=None;
                    let result = (|| {
                        #[cfg(all(test,windows))]
                        if let Some((space,temp_available))=notification_regression_tests::injected_low_space(&store.cache) {
                            let budget=storage_budget::inspect(&store.db).map_err(error)?;
                            storage_budget::admit_batch_samples(budget.revision.effective_pages,budget.revision.page_size,space,temp_available).map_err(error)?;
                        }
                        if store._storage_lease.is_some() {storage_budget::admit_batch(&store.db,&store.cache).map_err(error)?;}
                        let _capacity_work = capacity_batches::entries(store.capacity.as_ref(), &store.db, &entries, &root)?;
                        let exclusions=store.exclusions.clone();
                        let volume=roots[&root].file.id.volume;
                        match write_outcome::batch(&mut store.db, |tx| {
                            for e in entries {
                                if !exclusions.excludes(&e.file.path,volume,e.is_dir) {
                                    entry_ingest::entry_sql(tx,&e,&root,epoch)?;
                                }
                            }
                            Ok(())
                        }) {
                            Ok(end)=>{batch_end=end;Ok(())},
                            Err(failure)=>{
                                batch_end=failure.end;
                                let message=failure.to_string();
                                write_failure=Some(failure); // Retain phase and native SQLite error.
                                Err(message)
                            }
                        }
                    })();
                    if let Err(e) = result {
                        if write_failure.as_ref().is_some_and(|failure|failure.must_close()) {
                            // Do not attempt to persist failure on an uncertain writer.
                            // Cancel producers before Store/connection/lease are dropped.
                            let message = format!("本批提交结果未知；禁止继续写入、发布完成状态或推进游标。请重启FilesMate并核验恢复状态；{e}");
                            for r in roots.values_mut() {
                                scan_lifecycle::fail(r, message.clone());
                            }
                            if let Some((_, cancel, _)) = &journal_job { cancel.cancel(); }
                            for p in panels.values() {
                                let _ = p.reply.try_send(DirectoryUpdate::Error {
                                    ticket: p.ticket, message: message.clone(),
                                });
                            }
                            // Channel disconnect is also observable if an error queue
                            // was full. No later End/cleanup may write on this connection.
                            return;
                        }
                        if let Some(r) = roots.get_mut(&root) {
                            let context=if batch_end==write_outcome::End::NotStarted {"索引批次未开始"} else {"索引批次已确认回滚"};
                            scan_lifecycle::fail(r,storage_commit_failure(&store,context,&e));
                        }
                    }
                    for p in panels.values_mut() {
                        p.dirty = true;
                    }
                    // A completed batch yields at the existing command boundary.
                    // Keep lightweight Scan events bounded, but never chain writes
                    // ahead of an already queued Inspect/Rebuild/Cancel command.
                    break;
                }
                Scan::End {
                    root,
                    epoch,
                    state,
                    issues,
                } => {
                    // An End may settle exactly the scan that still owns active.
                    // Duplicate/late terminals cannot perform cleanup or state writes.
                    if active.as_ref() != Some(&(root.clone(), epoch)) {continue;}
                    active = None;
                    if !roots.get(&root).is_some_and(|r|r.epoch==epoch) {continue;}
                    if let Some(r) = roots.get_mut(&root) {
                        if r.epoch == epoch {
                            if !matches!(r.state, LoadState::Failed(_)) {
                                r.state = state;
                                r.issues = issues;
                            }
                            if matches!(r.state, LoadState::Cancelled) {
                                r.queued = true;
                                r.state = LoadState::Partial("owned scan interrupted for a captured operation; restarting after release".into());
                            }
                            let settled = write_outcome::batch(&mut store.db, |tx| {
                                if !r.queued && !matches!(r.state,LoadState::Failed(_)) {
                                    range_mutation::apply(&tx,range_mutation::Selection::OldEpoch{root:raw(&root),epoch},range_mutation::Change::Delete)?;
                                }
                                if matches!(r.state, LoadState::Complete | LoadState::Empty) {
                                    range_mutation::apply(&tx,range_mutation::Selection::RootRefresh{root:raw(&root),refresh:1},range_mutation::Change::Delete)
                                    ?;
                                }
                                tx.execute(
                                    "UPDATE roots SET state=? WHERE path=? AND epoch=?",
                                    params![format!("{:?}", r.state), raw(&root), epoch],
                                )
                                ?;
                                Ok(())
                            });
                            if let Err(e) = settled {
                                let must_close=e.must_close();
                                let message=format!("索引收尾未提交：{e}");
                                scan_lifecycle::fail(r,message.clone());
                                if must_close {
                                    for r in roots.values_mut(){scan_lifecycle::fail(r,message.clone());}
                                    if let Some((_,cancel,_))=&journal_job{cancel.cancel();}
                                    for p in panels.values(){let _=p.reply.try_send(DirectoryUpdate::Error{ticket:p.ticket,message:message.clone()});}
                                    return;
                                }
                            }
                            if matches!(r.state, LoadState::Failed(_)) {
                                r.scan_cancel.cancel();
                                r.queued = false;
                                r.cursor = None;
                                r.journal = None;
                                r.recovery = None;
                                // Keep the committed epoch; the one owned End persisted state above.
                            }
                        }
                    }
                    if changed.is_empty()
                        && !roots.get(&root).is_some_and(|r|matches!(r.state,LoadState::Failed(_)))
                        && !roots.values().any(|r| r.awaiting_receipt)
                        && !roots.values().any(|r| {
                            matches!(r.state, LoadState::Loading | LoadState::Unknown) || r.queued
                        })
                    {
                        if let Err(failure)=write_outcome::batch(&mut store.db,|tx|{
                            range_mutation::apply(&tx,range_mutation::Selection::Refresh(-1),range_mutation::Change::Delete)?;Ok(())
                        }) {
                            let message=format!("索引失效条目清理未完成；写入器停止：{failure}");
                            for r in roots.values_mut(){scan_lifecycle::fail(r,message.clone());}
                            if let Some((_,cancel,_))=&journal_job{cancel.cancel();}
                            for p in panels.values(){let _=p.reply.try_send(DirectoryUpdate::Error{ticket:p.ticket,message:message.clone()});}
                            return;
                        }
                    }
                    for p in panels.values_mut() {
                        p.dirty = true;
                    }
                }
            }
        }
        stop_on_storage_failure!();
        if active.is_none()
            && (!panels.is_empty() || roots.values().any(|r| r.queued && !r.build_paused))
        {
            if let Some((path, r)) = roots.iter_mut().find(|(path, r)| {
                r.queued && scan_lifecycle::automatic(r) && !file_reads().paused(path, true)
            }) {
                r.queued = false;
                r.state = LoadState::Loading;
                let file = r.file.clone();
                let epoch = r.epoch;
                let tx = stx.clone();
                let scan_cache = store.cache.clone();
                let scan_cancel = r.scan_cancel.clone();
                        root_shutdown.push(scan_cancel.clone());
                let scan_exclusions = store.exclusions.clone();
                let scan_scope = store.read_scope.clone();
                active = Some((path.clone(), epoch));
                if let Err(e) = thread::Builder::new()
                    .name("fm-index-scan".into())
                    .spawn(move || scan(file, epoch, None, tx, scan_cache, scan_cancel, scan_exclusions, scan_scope)) {
                    active = None;
                    scan_lifecycle::fail(r,format!("索引扫描线程未启动：{e}"));
                }
            }
        }
        if pending.is_empty() {
            match rx.recv_timeout(Duration::from_millis(10)) {
                Ok(command) => {
                    stop_on_storage_failure!();
                    // Recheck after queue delay, before the actor reads any path.
                    let _command_scope=match store.read_scope.command(&command) {
                        Ok(lease)=>lease,
                        Err(message)=>{
                            match &command {
                                Command::Search{ticket,reply,..}=>{let _=reply.try_send(DirectoryUpdate::Error{ticket:*ticket,message});},
                                Command::Manage{request,reply,..}=>{let _=reply.try_send(management::Reply{request:*request,result:Err(message)});},
                                Command::Directory(DirectoryCommand::Open{ticket,reply,..})=>{
                                    emit(reply,DirectoryUpdate::Error{ticket:*ticket,message},&mut pending);
                                },
                                Command::Directory(DirectoryCommand::Rebind{ticket,..})=>{
                                    if let Some(p)=panels.get(&ticket.session){
                                        emit(&p.reply,DirectoryUpdate::Error{ticket:*ticket,message},&mut pending);
                                    }
                                },
                                Command::Directory(DirectoryCommand::RestoreMemory{ticket,request,..}|DirectoryCommand::RestoreSelectionMemory{ticket,request,..})=>{
                                    // Admission failed before this request could own p.restore.
                                    // Leave other requests and stale generations untouched.
                                    if let Some(p)=panels.get(&ticket.session).filter(|p|p.ticket==*ticket){
                                        emit(&p.reply,DirectoryUpdate::MemoryRestored{ticket:*ticket,request:*request,result:Err(message)},&mut pending);
                                    }
                                },
                                _=>{}
                            }
                            continue;
                        }
                    };
                    match command {
                    Command::ReleaseReadPause {
                        guard,
                        paths,
                        resume,
                    } => {
                        release_read_pause(&store, &mut roots, &mut panels, guard, paths, resume);
                        stop_on_storage_failure!();
                    }

                    Command::RootChanges(changes) => {
                        store.programs.refresh();
                        let changed_roots = root_changes::apply(&store, &mut roots, &changes);
                        stop_on_storage_failure!();
                        match changed_roots {
                            Ok(true) => {
                                resync_at = Some(Instant::now());
                                for panel in panels.values_mut() {
                                    panel.dirty = true;
                                }
                            }
                            Ok(false) => {}
                            Err(e) => {
                                // Stop unknown metadata recovery; a deliberate new query/manage action can recover.
                                resync_at = None;
                                for root in roots.values_mut() {
                                    root.scan_cancel.cancel();
                                    root.queued = false;
                                    root.awaiting_receipt = false;
                                    root.recovery = None;
                                    root.cursor = None;
                                    root.journal = None;
                                    root.epoch += 1;
                                    root.state =
                                        LoadState::Failed(format!("索引位置回执未提交：{e}"));
                                }
                                for panel in panels.values_mut() {
                                    panel.dirty = true;
                                }
                            }
                        }
                    }
                    Command::Relocate { previous, bound } => {
                        let result = (|| -> Result<(), String> {
                            let _read =
                                file_reads().enter(&bound.path, false, &Cancel::default())?;
                            let _scope_lease=store.read_scope.authorize(&bound.path)?;
                            _scope_lease.verify(&bound).map_err(error)?;
                            if previous == bound {
                                return Ok(());
                            }
                            let old = roots
                                .iter()
                                .filter(|(_, r)| r.file == previous)
                                .map(|(p, _)| p.clone())
                                .collect::<Vec<_>>();
                            for path in old {
                                roots.remove(&path);
                                store
                                    .db
                                    .execute("DELETE FROM roots WHERE path=?", [raw(&path)])
                                    .map_err(error)?;
                                range_mutation::apply(&store.db,range_mutation::Selection::Root(raw(&path)),range_mutation::Change::Refresh(-1))
                                    .map_err(error)?;
                            }
                            register(&store, &mut roots, bound.path)?;
                            resync_at = Some(Instant::now());
                            Ok(())
                        })();
                        stop_on_storage_failure!();
                        if result.is_err() {
                            resync_at = Some(Instant::now());
                        }
                        for p in panels.values_mut() {
                            p.dirty = true;
                        }
                    }
                    Command::Manage {
                        request,
                        action,
                        reply,
                    } => {
                        let exclusion_revision = store.exclusions.snapshot.revision;
                        let mutating = !matches!(&action, management::Action::Inspect);
                        let result = management::perform_with_work(&mut store, &mut roots, action, active.as_ref(), resync_at.is_some());
                        if result.is_ok() && !store.db.must_close() && !store.storage_failed && (mutating || store.exclusions.snapshot.revision != exclusion_revision) {
                            for p in panels.values_mut() {
                                // Reject commands captured before a policy change, including paused queries.
                                p.revision = p.revision.saturating_add(1);
                                p.selection_revision = p.selection_revision.wrapping_add(1);
                                p.primary = p.primary.filter(|id| store.db.query_row(
                                    "SELECT EXISTS(SELECT 1 FROM results WHERE session=? AND id=?)",
                                    params![p.ticket.session as i64,id.0],|r|r.get::<_,bool>(0)).unwrap_or(false));
                                p.preview_changed = true;
                                // Paused global queries keep rows belonging to unaffected roots.
                                // Count retained rows without rerunning a cancelled query.
                                p.total = store.db.query_row(
                                    "SELECT count(*) FROM results WHERE session=?",
                                    [p.ticket.session as i64], |r| r.get(0),
                                ).unwrap_or(0);
                                p.last = Instant::now() - Duration::from_secs(1);
                            }
                        }
                        #[cfg(all(test,windows))]
                        notification_regression_tests::inject_fatal_outcome(&mut store,request,&roots);
                        let succeeded=result.is_ok();
                        let _ = reply.try_send(management::Reply { request, result });
                    if store.storage_failed || store.db.must_close() {
                        for root in roots.values(){root.scan_cancel.cancel();}
                        if let Some((_,cancel,_))=&journal_job {cancel.cancel();}
                        #[cfg(all(test,windows))]
                        notification_regression_tests::observe_fatal_exit(&store);
                        return; // No further writes after uncertain budget persistence/cap restoration.
                    }
                        if mutating && succeeded { for p in panels.values_mut() { p.dirty=true; } }
                    }
                    Command::RegisterMany(paths) => {
                        if paths.len() <= INDEX_ROOT_LIMIT {
                            for path in paths {
                                let _ = register(&store, &mut roots, path);
                                stop_on_storage_failure!();
                            }
                        }
                    }
                    Command::Register(path) => {
                        let _ = register(&store, &mut roots, path);
                        stop_on_storage_failure!();
                        // Only the reconciler owns monitors for actual registered roots.
                    }
                    Command::Invalidate => {
                        changed.clear();
                        delta_at = None;
                        resync_at = Some(Instant::now());
                    }
                    Command::Changed(paths) => {
                        changed.extend(paths);
                        delta_at = Some(Instant::now() + Duration::from_millis(150));
                        if changed.len() > 1024 {
                            changed.clear();
                            delta_at = None;
                            resync_at = Some(Instant::now());
                        }
                    }
                    Command::ResumeIfRootMatches { ticket, cancel } => {
                        if let Some(p) = panels
                            .get_mut(&ticket.session)
                            .filter(|p| p.ticket == ticket)
                        {
                            // Operation control suspended the panel before mutation. A moved
                            // root keeps its private state until the captured location receipt.
                            let valid = p.scope == Scope::Global
                                || p.bound_root.as_ref().is_some_and(|root| store.read_scope.authorize(&root.path).ok().is_some_and(|_scope_lease| file_reads().enter(&root.path, false, &cancel).ok().is_some_and(|_lease| _scope_lease.verify(root).is_ok())));
                            if valid {
                                p.cancel = cancel;
                                p.cancelled = false;
                                p.dirty = true;
                            }
                        }
                    }
                    Command::Resume { ticket, cancel } => {
                        if let Some(p) = panels.get_mut(&ticket.session) {
                            if ticket.generation > p.ticket.generation {
                                p.cancel.cancel();
                                p.cancel = cancel;
                                p.cancelled = false;
                                p.ticket = ticket;
                                p.dirty = true;
                                p.preview_changed = true;
                            }
                        }
                    }
                    Command::NotificationGap => {
                        for r in roots.values_mut() {
                            r.state = LoadState::Partial("通知连续性中断；重新同步".into());
                        }
                        for p in panels.values_mut() {
                            p.dirty = true;
                        }
                        resync_at = Some(Instant::now());
                    }
                    Command::Search {
                        ticket,
                        path,
                        expected,
                        scope,
                        options,
                        query_generation,
                        cancel,
                        reply,
                    } => {
                        let result = (|| {
                            fm_query::syntax::parse_with(
                                options.query.as_deref().unwrap_or(""),
                                query_flags(&options),
                            )?;
                            if panels.len() >= DIRECTORY_PANELS
                                && !panels.contains_key(&ticket.session)
                            {
                                return Err("搜索会话达到上限".into());
                            }
                            if scope==Scope::Global && !store.read_scope.volume_allowed(){return Err("Private Global query refused".into());}
                            let _scope_lease=store.read_scope.authorize(&path)?;
                            let bound = bind_query_root_scoped(&store.read_scope,scope, &path, expected, &cancel)?;
                            if scope != Scope::Global {
                                register(&store, &mut roots, path.clone())?;
                            }
                            Ok::<_, String>(bound)
                        })();
                        match result {
                            Err(message) => emit(
                                &reply,
                                DirectoryUpdate::Error { ticket, message },
                                &mut pending,
                            ),
                            Ok(bound_root) => {
                                if fm_contracts::diagnostic_env("FM_INDEX_DIAGNOSTICS").is_some() {
                                    eprintln!(
                                        "index new-search session={} generation={}",
                                        ticket.session, ticket.generation
                                    );
                                }
                                if let Some(old) = panels.remove(&ticket.session) {
                                    old.cancel.cancel();
                                }
                                let clear = store
                                    .db
                                    .execute(
                                        "DELETE FROM selected WHERE session=?",
                                        [ticket.session as i64],
                                    )
                                    .and_then(|_| {
                                        store.db.execute(
                                            "DELETE FROM results WHERE session=?",
                                            [ticket.session as i64],
                                        )
                                    });
                                if let Err(e) = clear {
                                    stop_on_storage_failure!();
                                    emit(
                                        &reply,
                                        DirectoryUpdate::Error {
                                            ticket,
                                            message: error(e),
                                        },
                                        &mut pending,
                                    );
                                    continue;
                                }
                                panels.insert(
                                    ticket.session,
                                    Panel {
                                        bound_root,
                                        preview_signature: None,
                                        ticket,
                                        path,
                                        scope,
                                        options,
                                        query_generation,
                                        cancel,
                                        reply,
                                        revision: 0,
                                        selection_revision: 0,
                                        total: 0,
                                        primary: None,
                                        preview_changed: true,
                                        dirty: true,
                                        anchor: 0,
                                        anchor_row: None,
                                        last: Instant::now() - Duration::from_secs(1),
                                        cancelled: false,
                                        restore: None,
                                    },
                                );
                            }
                        }
                    }
                    Command::Directory(command) => {
                        // Read-only drag capture must retain its source selection version.
                        // Normalize only after all three source versions have matched on
                        // this actor; the existing Capture body still freezes/validates files.
                        let command = match command {
                            DirectoryCommand::Compare { .. } => continue,
                            DirectoryCommand::FolderSizeOrder {reply,..} => {let _=reply.try_send(Err("Folder-size ordering belongs to a directory panel".into()));continue;}
DirectoryCommand::FolderSizeValidatePending{reply,..}=>{let _=reply.try_send(Err("Folder-size pending validation belongs to directory".into()));continue;}
DirectoryCommand::FolderSizeCandidates {reply,..} => {
                                let _=reply.try_send(Err("Folder-size discovery belongs to a directory panel".into()));continue;
                            }
                            DirectoryCommand::ExpandObserved { reply, .. } => {
                                // Directory-only feedback: reject before touching any search panel.
                                // Dropping the owned sender is this request's terminal, never a fake ACK.
                                drop(reply);
                                continue;
                            }
                            DirectoryCommand::SelectVisibleRow{reply,..}=>{
                                let _=reply.try_send(Err("Bound selection intent belongs to a directory panel".into()));continue;
                            }
                            DirectoryCommand::ToggleVisibleRow{ticket,revision,query_generation,..}=>{
                                if let Some(p)=panels.get(&ticket.session){emit(&p.reply,DirectoryUpdate::Rejected{ticket,revision,query_generation,message:"Bound checkbox intent belongs to a directory panel".into()},&mut pending);}
                                continue;
                            }
                            DirectoryCommand::CaptureOpenDirectory {ticket,request,reply,..} => {
                                emit(&reply,DirectoryUpdate::Captured{ticket,request,result:Err("Bound folder navigation belongs to a live directory panel, not a search session".into())},&mut pending);
                                continue;
                            }
                            DirectoryCommand::CaptureSelection { ticket, revision,
                                expected_selection_revision, request, one, reply } => {
                                let current = panels.get(&ticket.session).filter(|p|
                                    p.ticket == ticket && p.revision == revision && !p.cancel.is_cancelled());
                                let message = match current {
                                    None => Some("captured search session/revision expired; no mutation"),
                                    Some(p) if p.selection_revision != expected_selection_revision =>
                                        Some("captured search selection changed; no mutation"),
                                    Some(_) => None,
                                };
                                if let Some(message) = message {
                                    emit(&reply, DirectoryUpdate::Captured { ticket, request,
                                        result: Err(message.into()) }, &mut pending);
                                    continue;
                                }
                                DirectoryCommand::Capture { ticket, revision, request, one, reply }
                            }
                            command => command,
                        };
                        let session = match &command {
                            DirectoryCommand::Close(s) => *s,
                            DirectoryCommand::FolderSizeOrder {publication,..} => publication.binding.ticket.session,
DirectoryCommand::FolderSizeValidatePending {binding,..} | DirectoryCommand::FolderSizeCandidates {binding,..} => binding.ticket.session,
                            DirectoryCommand::FileOperationChanged { .. } => continue,
                            DirectoryCommand::Open { ticket, .. }
                            | DirectoryCommand::Rebind { ticket, .. }
                            | DirectoryCommand::Refresh { ticket, .. }
                            | DirectoryCommand::Options { ticket, .. }
                            | DirectoryCommand::Expand { ticket, .. }
                            | DirectoryCommand::ExpandObserved { ticket, .. }
                            | DirectoryCommand::Page { ticket, .. }
                            | DirectoryCommand::Anchor { ticket, .. }
                            | DirectoryCommand::Select { ticket, .. }
                            | DirectoryCommand::FocusFile { ticket, .. }
                            | DirectoryCommand::AlphabetJump { ticket, .. } | DirectoryCommand::Diagnostics { ticket, .. }
                            | DirectoryCommand::Details { ticket, .. }
                            | DirectoryCommand::Capture { ticket, .. }
                            | DirectoryCommand::CaptureSelection { ticket, .. }
                            | DirectoryCommand::ToggleVisibleRow { ticket, .. }
                            | DirectoryCommand::SelectVisibleRow { ticket, .. }
                            | DirectoryCommand::CaptureOpenDirectory { ticket, .. }
                            | DirectoryCommand::CaptureMemory { ticket, .. }
                            | DirectoryCommand::RestoreSelectionMemory { ticket, .. }
                            | DirectoryCommand::RestoreMemory { ticket, .. }
                            | DirectoryCommand::Compare { ticket, .. } => ticket.session,
                        };
                        if let DirectoryCommand::Close(_) = command {
                            if let Some(p) = panels.remove(&session) {
                                p.cancel.cancel();
                            }
                            let _ = store
                                .db
                                .execute("DELETE FROM selected WHERE session=?", [session as i64]);
                            stop_on_storage_failure!();
                            let _ = store
                                .db
                                .execute("DELETE FROM results WHERE session=?", [session as i64]);
                            stop_on_storage_failure!();
                            continue;
                        }
                        if let DirectoryCommand::CaptureMemory {
                            ticket,
                            revision,
                            request,
                            fractional_ratio,
                            reply,
                        } = &command
                        {
                            let result = if let Some(p) = panels.get(&session) {
                                if p.ticket != *ticket
                                    || revision.is_some_and(|r| r != p.revision)
                                    || (revision.is_none() && !p.cancel.is_cancelled())
                                    || p.restore.is_some()
                                {
                                    Err("查询会话捕获代次/修订已过期或恢复中".into())
                                } else {
                                    store.capture_memory(p, *fractional_ratio)
                                }
                            } else {
                                Err("查询会话尚未就绪".into())
                            };
                            emit(
                                reply,
                                DirectoryUpdate::MemoryCaptured {
                                    ticket: *ticket,
                                    revision: panels.get(&session).map(|p| p.revision).unwrap_or(0),
                                    request: *request,
                                    result,
                                },
                                &mut pending,
                            );
                            continue;
                        }
                        if let DirectoryCommand::Capture {
                            ticket,
                            revision,
                            request,
                            reply,
                            ..
                        } = &command
                        {
                            if !panels
                                .get(&session)
                                .is_some_and(|p| p.ticket == *ticket && p.revision == *revision)
                            {
                                emit(
                                    reply,
                                    DirectoryUpdate::Captured {
                                        ticket: *ticket,
                                        request: *request,
                                        result: Err(
                                            "captured search session/revision expired; no mutation"
                                                .into(),
                                        ),
                                    },
                                    &mut pending,
                                );
                                continue;
                            }
                        }
                        let Some(p) = panels.get_mut(&session) else {
                            continue;
                        };
                        let incoming = match &command {
                            DirectoryCommand::Refresh { ticket, .. }
                            | DirectoryCommand::Options { ticket, .. }
                            | DirectoryCommand::Expand { ticket, .. }
                            | DirectoryCommand::Page { ticket, .. }
                            | DirectoryCommand::Anchor { ticket, .. }
                            | DirectoryCommand::Select { ticket, .. }
                            | DirectoryCommand::AlphabetJump { ticket, .. } | DirectoryCommand::Diagnostics { ticket, .. }
                            | DirectoryCommand::Details { ticket, .. }
                            | DirectoryCommand::Capture { ticket, .. }
                            | DirectoryCommand::CaptureSelection { ticket, .. }
                            | DirectoryCommand::Open { ticket, .. }
                            | DirectoryCommand::RestoreSelectionMemory { ticket, .. }
                            | DirectoryCommand::RestoreMemory { ticket, .. } => *ticket,
                            _ => p.ticket,
                        };
                        if incoming.generation >= p.ticket.generation
                            && matches!(
                                &command,
                                DirectoryCommand::Select { .. }
                                    | DirectoryCommand::Options { .. }
                                    | DirectoryCommand::Refresh { .. }
                                    | DirectoryCommand::Rebind { .. }
                            )
                        {
                            if let Some((request, _)) = p.restore.take() {
                                emit(
                                    &p.reply,
                                    DirectoryUpdate::MemoryRestored {
                                        ticket: p.ticket,
                                        request,
                                        result: Err("查询恢复被更新的用户命令或根变更取消".into()),
                                    },
                                    &mut pending,
                                );
                            }
                        }
                        if let DirectoryCommand::Rebind {
                            ticket,
                            previous,
                            bound,
                            cancel,
                        } = &command
                        {
                            let result = (|| -> Result<(), String> {
                                if ticket.generation <= p.ticket.generation {
                                    return Err("expired relocation generation".into());
                                }
                                if p.bound_root.as_ref() != Some(previous) && p.bound_root.as_ref() != Some(bound) {
                                    return Err("search root relocation receipt expired".into());
                                }
                                // Root relocation is validated metadata, independent of suspended
                                // query work. A cancelled query still follows its captured identity;
                                // its replacement cancel token continues to prevent scans and results.
                                let metadata_cancel = Cancel::default();
                                let _read =
                                    file_reads().enter(&bound.path, false, &metadata_cancel)?;
                                let _scope_lease=store.read_scope.authorize(&bound.path)?;
                                _scope_lease.verify(bound).map_err(error)?;
                                if p.scope != Scope::Global {
                                    register(&store, &mut roots, bound.path.clone())?;
                                }
                                p.cancel.cancel();
                                p.cancel = cancel.clone();
                                p.ticket = *ticket;
                                p.cancelled = false;
                                p.path = bound.path.clone();
                                p.bound_root = Some(bound.clone());
                                p.dirty = true;
                                p.preview_changed = true;
                                if previous != bound {
                                    resync_at = Some(Instant::now());
                                }
                                Ok(())
                            })();
                            if let Err(message) = result {
                                emit(
                                    &p.reply,
                                    DirectoryUpdate::Error {
                                        ticket: *ticket,
                                        message,
                                    },
                                    &mut pending,
                                );
                            }
                            continue;
                        }
                        if incoming != p.ticket {
                            if let DirectoryCommand::Refresh { cancel, .. } = command {
                                if incoming.generation > p.ticket.generation {
                                    p.cancel.cancel();
                                    p.cancel = cancel;
                                    p.cancelled = false;
                                    p.ticket = incoming;
                                    p.dirty = true;
                                    if p.scope==Scope::Global {store.programs.refresh();}
                                    resync_at = Some(Instant::now());
                                }
                            }
                            continue;
                        }
                        let result = (|| -> Result<(), String> {
                            match command {
                                DirectoryCommand::RestoreSelectionMemory{request,..}=>emit(&p.reply,
                                    DirectoryUpdate::MemoryRestored{ticket:p.ticket,request,result:Err("Navigation selection belongs to a live directory, not search".into())},&mut pending),
                                DirectoryCommand::RestoreMemory {
                                    request, memory, ..
                                } => match memory.validate() {
                                    Ok(()) => p.restore = Some((request, memory)),
                                    Err(e) => emit(
                                        &p.reply,
                                        DirectoryUpdate::MemoryRestored {
                                            ticket: p.ticket,
                                            request,
                                            result: Err(e),
                                        },
                                        &mut pending,
                                    ),
                                },

                                DirectoryCommand::Options {
                                    query_generation,
                                    options,
                                    ..
                                } => {
                                    if query_generation < p.query_generation {
                                        return Ok(());
                                    }
                                    fm_query::syntax::parse_with(
                                        options.query.as_deref().unwrap_or(""),
                                        query_flags(&options),
                                    )?;
                                    p.query_generation = query_generation;
                                    let changed = p.options.show_hidden != options.show_hidden
                                        || p.options.query != options.query
                                        || p.options.filter != options.filter
                                        || p.options.query_case != options.query_case
                                        || p.options.query_path != options.query_path
                                        || p.options.query_regex != options.query_regex
                                        || p.options.query_extended != options.query_extended;
                                    p.options = options;
                                    p.dirty = true;
                                    if changed {
                                        if fm_contracts::diagnostic_env("FM_INDEX_DIAGNOSTICS").is_some() {
                                            eprintln!(
                                                "index query-changed session={} generation={}",
                                                session, p.ticket.generation
                                            );
                                        }
                                        p.primary = None;
                                        p.preview_changed = true;
                                        p.selection_revision = p.selection_revision.wrapping_add(1);
                                        store
                                            .db
                                            .execute(
                                                "DELETE FROM selected WHERE session=?",
                                                [session as i64],
                                            )
                                            .map_err(error)?;
                                    }
                                }
                                DirectoryCommand::Refresh { cancel, .. } => {
                                    if p.scope==Scope::Global {store.programs.refresh();}
                                    p.cancel = cancel;
                                    p.cancelled = false;
                                    p.dirty = true;
                                    resync_at = Some(Instant::now());
                                }
                                DirectoryCommand::Page {
                                    revision, start, ..
                                } => {
                                    if revision == p.revision && !p.cancel.is_cancelled() {
                                        emit(
                                            &p.reply,
                                            DirectoryUpdate::Page {
                                                ticket: p.ticket,
                                                revision,
                                                query_generation: p.query_generation,
                                                start,
                                                rows: store.rows(p, start)?,
                                            },
                                            &mut pending,
                                        );
                                    }
                                }
                                DirectoryCommand::Anchor { row, index, .. } => {
                                    p.anchor = index;
                                    p.anchor_row = row;
                                }
                                DirectoryCommand::Select {
                                    revision,
                                    selection,
                                    primary,
                                    ..
                                } => {
                                    if revision != p.revision {
                                        // Reject the old action without making the live panel fail.
                                        // Refresh authoritative selection/preview as well as rows.
                                        p.preview_changed = true;
                                        let current = summary(&store, p, &roots)?;
                                        emit(
                                            &p.reply,
                                            DirectoryUpdate::Rejected {
                                                ticket: p.ticket,
                                                revision: p.revision,
                                                query_generation: p.query_generation,
                                                message:
                                                    "搜索结果已更新，过期选择未执行；请重新选择"
                                                        .into(),
                                            },
                                            &mut pending,
                                        );
                                        emit(&p.reply, current, &mut pending);
                                        return Ok(());
                                    }
                                    let base = p.options.query_offset;
                                    let (all, range, one, toggle, clear) = match selection {
                                        SelectionCommand::Indices {..} => return Err("rectangle selection requires a directory projection".into()),
                                        SelectionCommand::All => (true, None, None, false, true),
                                        SelectionCommand::Clear => (false, None, None, false, true),
                                        SelectionCommand::One { row, toggle } => {
                                            (false, None, Some(row), toggle, !toggle)
                                        }
                                        SelectionCommand::Index { index, toggle } => {
                                            let id=store.db.query_row("SELECT id FROM results WHERE session=? AND ordinal=?",params![session as i64,(base+index)as i64],|r|r.get::<_,i64>(0)).map_err(error)?;
                                            (false, None, Some(RowId(id)), toggle, !toggle)
                                        }
                                        SelectionCommand::Range {
                                            start,
                                            end,
                                            additive,
                                        } => (
                                            false,
                                            Some((base + start.min(end), base + start.max(end))),
                                            None,
                                            false,
                                            !additive,
                                        ),
                                        SelectionCommand::RangeFrom {
                                            anchor,
                                            end,
                                            additive,
                                        } => {
                                            let start=store.db.query_row("SELECT ordinal FROM results WHERE session=? AND id=?",params![session as i64,anchor.0],|r|r.get::<_,usize>(0)).map_err(error)?;
                                            let end = base + end;
                                            (
                                                false,
                                                Some((start.min(end), start.max(end))),
                                                None,
                                                false,
                                                !additive,
                                            )
                                        }
                                    };
                                    p.selection_revision = p.selection_revision.wrapping_add(1);
                                    if clear {
                                        store
                                            .db
                                            .execute(
                                                "DELETE FROM selected WHERE session=?",
                                                [session as i64],
                                            )
                                            .map_err(error)?;
                                    }
                                    if all {
                                        store.db.execute("INSERT OR IGNORE INTO selected SELECT session,id FROM results WHERE session=?",[session as i64]).map_err(error)?;
                                    }
                                    if let Some((start, end)) = range {
                                        store.db.execute("INSERT OR IGNORE INTO selected SELECT session,id FROM results WHERE session=? AND ordinal BETWEEN ? AND ?",params![session as i64,start as i64,end as i64]).map_err(error)?;
                                    }
                                    if let Some(id) = one {
                                        let valid:bool=store.db.query_row("SELECT EXISTS(SELECT 1 FROM results WHERE session=? AND id=?)",params![session as i64,id.0],|r|r.get(0)).map_err(error)?;
                                        if !valid {
                                            return Err("结果已离开当前范围".into());
                                        }
                                        let removed = if toggle {
                                            store
                                                .db
                                                .execute(
                                                    "DELETE FROM selected WHERE session=? AND id=?",
                                                    params![session as i64, id.0],
                                                )
                                                .map_err(error)?
                                        } else {
                                            0
                                        };
                                        if removed == 0 {
                                            store
                                                .db
                                                .execute(
                                                    "INSERT OR IGNORE INTO selected VALUES(?,?)",
                                                    params![session as i64, id.0],
                                                )
                                                .map_err(error)?;
                                        }
                                    }
                                    p.primary = primary.or(one);
                                    p.preview_changed = true;
                                    p.dirty = true;
                                }
                                DirectoryCommand::Capture {
                                    revision,
                                    request,
                                    one,
                                    reply,
                                    ..
                                } => {
                                    let result = (|| {
                                        if revision != p.revision {
                                            return Err("搜索快照已过期；执行前需重新捕获".into());
                                        }
                                        let mut out = Vec::new();
                                        let mut bytes = 1024usize;
                                        if let Some(id) = one {
                                            let valid:bool=store.db.query_row("SELECT EXISTS(SELECT 1 FROM results WHERE session=? AND id=?)",params![session as i64,id.0],|r|r.get(0)).map_err(error)?;
                                            if !valid {
                                                return Err("拖动结果已失效".into());
                                            }
                                            out.push(store.entry(id)?.file);
                                        } else {
                                            if p.scope==Scope::Global {search_features::programs::validate_selection(&store.db,session as i64)?;}
                                            let count: usize = store
                                                .db
                                                .query_row(
                                                    "SELECT count(*) FROM selected WHERE session=?",
                                                    [session as i64],
                                                    |r| r.get(0),
                                                )
                                                .map_err(error)?;
                                            if count > DIRECTORY_OPERATION_LIMIT {
                                                return Err("操作最多 1024 项；请缩小选择".into());
                                            }
                                            let mut q = store
                                                .db
                                                .prepare("SELECT id FROM selected WHERE session=? LIMIT 4097")
                                                .map_err(error)?;
                                            let ids = q
                                                .query_map([session as i64], |r| r.get::<_, i64>(0))
                                                .map_err(error)?
                                                .collect::<rusqlite::Result<Vec<_>>>().map_err(error)?;
                                            for id in ids {
                                                let file = store.entry(RowId(id))?.file;
                                                bytes += raw(&file.path).len() * 3 + 256;
                                                if bytes > MAX_FRAME_BYTES {
                                                    return Err(
                                                        "选择身份数据超过 1 MiB；请缩小选择".into(),
                                                    );
                                                }
                                                out.push(file);
                                            }
                                        }
                                        for file in &out {
                                            let _read =
                                                file_reads().enter(&file.path, false, &p.cancel)?;
                                            let _scope_lease=store.read_scope.authorize(&file.path)?;
                                            _scope_lease.verify(file).map_err(error)?;
                                        }
                                        Ok(out)
                                    })();
                                    emit(
                                        &reply,
                                        DirectoryUpdate::Captured {
                                            ticket: p.ticket,
                                            request,
                                            result,
                                        },
                                        &mut pending,
                                    );
                                }
                                DirectoryCommand::Diagnostics { revision, query_generation, request, .. } => {
                                    emit(&p.reply, DirectoryUpdate::Diagnostics { ticket: incoming, revision, query_generation, request, report: Err("目录读取详情仅适用于目录视图".into()) }, &mut pending);
                                }
                                DirectoryCommand::Details { preview, row, .. } => {
                                    let e = store.entry(row)?;
                                    let text = format!(
                                        "{}\n类型：文件夹\n路径：{}\n修改（UTC 毫秒）：{}",
                                        e.name,
                                        e.file.path.display(),
                                        e.modified_ms
                                    );
                                    emit(
                                        &p.reply,
                                        DirectoryUpdate::Details {
                                            ticket: preview,
                                            text,
                                        },
                                        &mut pending,
                                    );
                                }
                                DirectoryCommand::Expand { .. } => {
                                    return Err(
                                        "搜索结果为平面列表；双击文件夹进入目录后展开".into()
                                    );
                                }
                                _ => {}
                            }
                            Ok(())
                        })();
                        stop_on_storage_failure!();
                        if let Err(message) = result {
                            emit(
                                &p.reply,
                                DirectoryUpdate::Error {
                                    ticket: p.ticket,
                                    message,
                                },
                                &mut pending,
                            );
                        }
                    }
                    }
                },
                Err(mpsc::RecvTimeoutError::Disconnected) => disconnected = true,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        panel_shutdown = panels.values().map(|p|(p.cancel.clone(),p.ticket,p.reply.clone())).collect();
        stop_on_storage_failure!();
        for p in panels.values_mut() {
            if p.restore.is_none() {
                continue;
            }
            let scanning = roots.iter().any(|(path, r)| {
                (p.scope == Scope::Global
                    || key(&p.path) == key(path)
                    || key(&p.path).starts_with(&(key(path) + "\\")))
                    && (r.queued || matches!(r.state, LoadState::Loading | LoadState::Unknown))
            });
            if scanning && !p.cancel.is_cancelled() {
                continue;
            }
            if let Some((request, memory)) = p.restore.take() {
                let result = store.restore_memory(p, &memory);
                stop_on_storage_failure!();
                emit(
                    &p.reply,
                    DirectoryUpdate::MemoryRestored {
                        ticket: p.ticket,
                        request,
                        result,
                    },
                    &mut pending,
                );
            }
        }
        for p in panels.values_mut() {
            if p.cancel.is_cancelled()
                && p.last.elapsed() >= Duration::from_millis(100)
                && !matches!(p.cancelled, true)
            {
                p.dirty = true;
                p.cancelled = true;
            }
        }
        if pending.is_empty() {
            for p in panels.values_mut() {
                if p.dirty
                    && p.last.elapsed() >= Duration::from_millis(100)
                    && (p.scope == Scope::Global || p.bound_root.as_ref().is_some_and(|root| !file_reads().paused(&root.path, false)))
                {
                    let event = summary(&store, p, &roots)
                        .map(|event| match event {
                            DirectoryUpdate::View(mut v) => {
                                if let Some(reason) = &monitoring_error {
                                    if matches!(v.state, LoadState::Complete | LoadState::Empty) {
                                        v.state = LoadState::Partial(reason.clone());
                                        v.issues += 1;
                                    }
                                }
                                DirectoryUpdate::View(v)
                            }
                            e => e,
                        })
                        .unwrap_or_else(|message| {
                            p.dirty = false;
                            DirectoryUpdate::Error {
                                ticket: p.ticket,
                                message,
                            }
                        });
                    stop_on_storage_failure!();
                    if let Some((mode, reason, volume)) = roots
                        .iter()
                        .filter(|(path, _)| {
                            p.scope == Scope::Global
                                || key(&p.path) == key(path)
                                || key(&p.path).starts_with(&(key(path) + "\\"))
                        })
                        .find_map(|(_, r)| r.backend.as_ref())
                    {
                        emit(
                            &p.reply,
                            DirectoryUpdate::IndexBackend {
                                ticket: p.ticket,
                                mode: mode.clone(),
                                reason: reason.clone(),
                                volume: volume.clone(),
                            },
                            &mut pending,
                        );
                    }
                    emit(&p.reply, event, &mut pending);
                    if !pending.is_empty() {
                        break;
                    }
                }
            }
        }
        if disconnected {
            break;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn journal_recovery_rejects_gap() {
        let c = JournalCursor {
            volume: 1,
            journal_id: 2,
            next_usn: 30,
        };
        assert_eq!(validate_cursor(&c, 1, 2, 20, 40), Recovery::Continue);
        assert!(matches!(
            validate_cursor(&c, 1, 3, 20, 40),
            Recovery::Rescan(_)
        ));
        assert!(matches!(
            validate_cursor(&c, 1, 2, 31, 40),
            Recovery::Rescan(_)
        ));
    }
    #[test]
    fn sql_values_never_interpolate_user_text() {
        let e = fm_query::syntax::parse("name:\"x' OR 1=1 --\" OR (ext:txt size:>1KiB)").unwrap();
        let mut v = vec![];
        let sql = predicate(&e, &mut v).unwrap();
        assert!(!sql.contains("--"));
        assert_eq!(v.len(), 4);
        assert_eq!(v[3], Value::Integer(1024));
        let ast = fm_query::syntax::parse("date:2026-10-11").unwrap();
        let mut days = vec![];
        assert_eq!(
            predicate(&ast, &mut days).unwrap(),
            "modified>=? AND modified<?"
        );
        assert_eq!(days.len(), 2);
        use std::os::windows::ffi::OsStringExt;
        let a = std::ffi::OsString::from_wide(&[69, 58, 92, 0xd800]);
        let b = std::ffi::OsString::from_wide(&[69, 58, 92, 0xd801]);
        assert_ne!(scope_key(Path::new(&a)), scope_key(Path::new(&b)));
        assert_eq!(
            scope_key(Path::new(r"E:\Folder")),
            scope_key(Path::new(r"\\?\e:\folder"))
        );
    }
}

#[cfg(test)]
mod acceptance {
    use super::*;
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!(
                "fm-m4-index-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(p.join("root/sub")).unwrap();
            Self(p)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let p = self.0.canonicalize().unwrap();
            let t = std::env::temp_dir().canonicalize().unwrap();
            assert!(
                p.starts_with(t)
                    && p.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with("fm-m4-index-")
            );
            let _ = std::fs::remove_dir_all(p);
        }
    }
    fn wait(
        rx: &Receiver<DirectoryUpdate>,
        test: impl Fn(&DirectoryUpdate) -> bool,
    ) -> DirectoryUpdate {
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            assert!(Instant::now() < until, "index response deadline");
            let e = rx
                .recv_timeout(Duration::from_secs(2))
                .expect("bounded actor response");
            if test(&e) {
                return e;
            }
        }
    }

    #[test]
    fn stale_selection_republishes_snapshot_without_failing_or_executing_capture() {
        let f = Fixture::new();
        let root = f.0.join("root");
        let path = root.join("stale-report.txt");
        std::fs::write(&path, b"snapshot identity").unwrap();
        let id = fm_platform_windows::locate(&path).unwrap().id;
        let client = Client::start(f.0.join("cache")).unwrap();
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let ticket = Ticket {
            session: 91,
            lane: Lane::Directory,
            generation: 1,
        };
        let options = ViewOptions {
            query: Some("stale-report".into()),
            ..Default::default()
        };
        client
            .send(Command::Search {
                expected: None,
                ticket,
                path: root,
                scope: Scope::Directory,
                options: options.clone(),
                query_generation: 1,
                cancel: Cancel::default(),
                reply: reply.clone(),
            })
            .unwrap();
        let DirectoryUpdate::View(before) = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v) if v.total==1&&matches!(v.state,LoadState::Complete)),
        ) else {
            unreachable!()
        };
        client
            .send(Command::Directory(DirectoryCommand::Options {
                ticket,
                query_generation: 2,
                options,
            }))
            .unwrap();
        let DirectoryUpdate::View(newer) = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v) if v.query_generation==2&&v.revision>before.revision),
        ) else {
            unreachable!()
        };
        client
            .send(Command::Directory(DirectoryCommand::Select {
                ticket,
                revision: before.revision,
                selection: SelectionCommand::One {
                    row: RowId(0),
                    toggle: false,
                },
                primary: Some(RowId(0)),
            }))
            .unwrap();
        let DirectoryUpdate::Rejected { revision, .. } =
            wait(&rx, |e| matches!(e, DirectoryUpdate::Rejected { .. }))
        else {
            unreachable!()
        };
        assert!(revision >= newer.revision);
        let DirectoryUpdate::View(current) = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v) if v.revision==revision),
        ) else {
            unreachable!()
        };
        assert_eq!(current.total, 1);
        assert_eq!(current.selected, 0);
        assert!(matches!(current.state, LoadState::Complete));
        assert!(current.preview_changed);
        client
            .send(Command::Directory(DirectoryCommand::Page {
                ticket,
                revision: current.revision,
                start: 0,
            }))
            .unwrap();
        let DirectoryUpdate::Page { rows, .. } =
            wait(&rx, |e| matches!(e, DirectoryUpdate::Page { .. }))
        else {
            unreachable!()
        };
        let row = rows[0].id;
        assert_eq!(rows[0].entry.file.id, id);
        client
            .send(Command::Directory(DirectoryCommand::Select {
                ticket,
                revision: current.revision,
                selection: SelectionCommand::One { row, toggle: false },
                primary: Some(row),
            }))
            .unwrap();
        let DirectoryUpdate::View(selected) = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v) if v.selected==1),
        ) else {
            unreachable!()
        };
        assert_eq!(selected.primary.unwrap().1.file.id, id);
        client
            .send(Command::Directory(DirectoryCommand::Capture {
                ticket,
                revision: before.revision,
                request: 19,
                one: Some(row),
                reply: reply.clone(),
            }))
            .unwrap();
        assert!(matches!(
            wait(&rx, |e| matches!(
                e,
                DirectoryUpdate::Captured { request: 19, .. }
            )),
            DirectoryUpdate::Captured { result: Err(_), .. }
        ));
        assert_eq!(fm_platform_windows::locate(&path).unwrap().id, id);
        client
            .send(Command::Directory(DirectoryCommand::Close(91)))
            .unwrap();
        drop(client);
        drop(reply);
    }

    #[test]
    fn session_query_restart_restores_selected_identity_with_new_row_id() {
        let f = Fixture::new();
        let root = f.0.join("root");
        let item = root.join("session-memo.txt");
        std::fs::write(&item, b"query session source").unwrap();
        let file = fm_platform_windows::locate(&item).unwrap();
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let first = Client::start(f.0.join("cache-one")).unwrap();
        let options = ViewOptions {
            query: Some("session-memo".into()),
            ..Default::default()
        };
        let ticket = Ticket {
            session: 701,
            lane: Lane::Directory,
            generation: 1,
        };
        first
            .send(Command::Search {
                ticket,
                path: root.clone(),
                expected: Some(fm_platform_windows::locate(&root).unwrap().id),
                scope: Scope::Subtree,
                options: options.clone(),
                query_generation: 1,
                cancel: Cancel::default(),
                reply: reply.clone(),
            })
            .unwrap();
        let DirectoryUpdate::View(v) = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v)if v.ticket==ticket&&v.total==1&&matches!(v.state,LoadState::Complete)),
        ) else {
            panic!()
        };
        first
            .send(Command::Directory(DirectoryCommand::Page {
                ticket,
                revision: v.revision,
                start: 0,
            }))
            .unwrap();
        let DirectoryUpdate::Page { rows, .. } = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::Page{ticket:t,..}if *t==ticket),
        ) else {
            panic!()
        };
        let old = rows[0].id;
        first
            .send(Command::Directory(DirectoryCommand::Select {
                ticket,
                revision: v.revision,
                selection: SelectionCommand::One {
                    row: old,
                    toggle: false,
                },
                primary: Some(old),
            }))
            .unwrap();
        let DirectoryUpdate::View(v) = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v)if v.ticket==ticket&&v.selected==1),
        ) else {
            panic!()
        };
        first
            .send(Command::Directory(DirectoryCommand::CaptureMemory {
                ticket,
                revision: Some(v.revision),
                request: 801,
                fractional_ratio: 0.,
                reply: reply.clone(),
            }))
            .unwrap();
        let DirectoryUpdate::MemoryCaptured {
            result: Ok(memory), ..
        } = wait(&rx, |e| {
            matches!(e, DirectoryUpdate::MemoryCaptured { request: 801, .. })
        })
        else {
            panic!()
        };
        first
            .send(Command::Directory(DirectoryCommand::Close(701)))
            .unwrap();
        drop(first);
        let warm = f.0.join("warmup");
        std::fs::create_dir(&warm).unwrap();
        for i in 0..9 {
            std::fs::write(warm.join(format!("warm-{i}.txt")), b"warmup").unwrap();
        }
        let second = Client::start(f.0.join("cache-two")).unwrap();
        let warm_ticket = Ticket {
            session: 702,
            ..ticket
        };
        second
            .send(Command::Search {
                ticket: warm_ticket,
                path: warm,
                expected: None,
                scope: Scope::Directory,
                options: ViewOptions {
                    query: Some("warm-".into()),
                    ..Default::default()
                },
                query_generation: 1,
                cancel: Cancel::default(),
                reply: reply.clone(),
            })
            .unwrap();
        wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v)if v.ticket==warm_ticket&&v.total==9&&matches!(v.state,LoadState::Complete)),
        );
        second
            .send(Command::Directory(DirectoryCommand::Close(702)))
            .unwrap();
        let new_ticket = Ticket {
            session: 703,
            ..ticket
        };
        second
            .send(Command::Search {
                ticket: new_ticket,
                path: root,
                expected: Some(memory.root.id),
                scope: Scope::Subtree,
                options,
                query_generation: 1,
                cancel: Cancel::default(),
                reply: reply.clone(),
            })
            .unwrap();
        wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v)if v.ticket==new_ticket&&v.total==1&&matches!(v.state,LoadState::Complete)),
        );
        second
            .send(Command::Directory(DirectoryCommand::RestoreMemory {
                ticket: new_ticket,
                request: 802,
                memory,
            }))
            .unwrap();
        let DirectoryUpdate::MemoryRestored {
            result: Ok(summary),
            ..
        } = wait(&rx, |e| {
            matches!(e, DirectoryUpdate::MemoryRestored { request: 802, .. })
        })
        else {
            panic!()
        };
        assert_eq!((summary.selected, summary.wanted_selected), (1, 1));
        let DirectoryUpdate::View(v) = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v)if v.ticket==new_ticket&&v.selected==1),
        ) else {
            panic!()
        };
        let (new, entry) = v.primary.unwrap();
        assert_ne!(new, old);
        assert_eq!(entry.file, file);
        assert_eq!(std::fs::read(item).unwrap(), b"query session source");
        second
            .send(Command::Directory(DirectoryCommand::Close(703)))
            .unwrap();
    }

    #[test]
    fn session_query_expected_root_replacement_does_not_register_foreign_root() {
        let f = Fixture::new();
        let root = f.0.join("root");
        let captured = fm_platform_windows::locate(&root).unwrap();
        std::fs::rename(&root, f.0.join("retained-root")).unwrap();
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("foreign.txt"), b"replacement").unwrap();
        let client = Client::start(f.0.join("cache")).unwrap();
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let ticket = Ticket {
            session: 704,
            lane: Lane::Directory,
            generation: 1,
        };
        client
            .send(Command::Search {
                ticket,
                path: root.clone(),
                expected: Some(captured.id),
                scope: Scope::Global,
                options: ViewOptions {
                    query: Some("foreign".into()),
                    ..Default::default()
                },
                query_generation: 1,
                cancel: Cancel::default(),
                reply,
            })
            .unwrap();
        let DirectoryUpdate::Error { message, .. } = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::Error{ticket:t,..}if *t==ticket),
        ) else {
            panic!()
        };
        assert!(message.contains("未登记替换目录"));
        let db = Connection::open(f.0.join("cache/index-v4.sqlite")).unwrap();
        let roots: i64 = db
            .query_row(
                "SELECT count(*) FROM roots WHERE path=?",
                [raw(&root)],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(roots, 0);
        assert!(!rx.try_iter().any(|e| matches!(e, DirectoryUpdate::View(_))));
    }

    #[test]
    fn registered_root_relocation_and_undo_keep_selection_and_metadata() {
        let f = Fixture::new();
        let left = f.0.join("root");
        let right = f.0.join("other");
        std::fs::create_dir_all(&right).unwrap();
        let original = left.join("move-report.txt");
        std::fs::write(&original, b"identity survives a registered-root move").unwrap();
        let file_id = fm_platform_windows::locate(&original).unwrap().id;
        let client = Client::start(f.0.join("cache")).unwrap();
        client.send(Command::Register(left.clone())).unwrap();
        client.send(Command::Register(right.clone())).unwrap();
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let mut ticket = Ticket {
            session: 77,
            lane: Lane::Directory,
            generation: 1,
        };
        client
            .send(Command::Search {
                expected: None,
                ticket,
                path: left.clone(),
                scope: Scope::Global,
                options: ViewOptions {
                    query: Some("move-report".into()),
                    ..Default::default()
                },
                query_generation: 1,
                cancel: Cancel::default(),
                reply: reply.clone(),
            })
            .unwrap();
        let DirectoryUpdate::View(view) = wait(
            &rx,
            |e| matches!(e, DirectoryUpdate::View(v) if v.total == 1 && matches!(v.state, LoadState::Complete)),
        ) else {
            panic!()
        };
        client
            .send(Command::Directory(DirectoryCommand::Page {
                ticket,
                revision: view.revision,
                start: 0,
            }))
            .unwrap();
        let DirectoryUpdate::Page { rows, .. } =
            wait(&rx, |e| matches!(e, DirectoryUpdate::Page { .. }))
        else {
            panic!()
        };
        let row = rows[0].id;
        client
            .send(Command::Directory(DirectoryCommand::Select {
                ticket,
                revision: view.revision,
                selection: SelectionCommand::One { row, toggle: false },
                primary: Some(row),
            }))
            .unwrap();
        wait(
            &rx,
            |e| matches!(e, DirectoryUpdate::View(v) if v.selected == 1),
        );
        let moved = f.0.join("moved-root");
        for (from, to) in [(&left, &moved), (&moved, &left)] {
            let previous = fm_platform_windows::locate(from).unwrap();
            std::fs::rename(from, to).unwrap();
            let bound = fm_platform_windows::locate(to).unwrap();
            ticket.generation += 1;
            client
                .send(Command::Relocate {
                    previous: previous.clone(),
                    bound: bound.clone(),
                })
                .unwrap();
            client
                .send(Command::Directory(DirectoryCommand::Rebind {
                    ticket,
                    previous,
                    bound: bound.clone(),
                    cancel: Cancel::default(),
                }))
                .unwrap();
            let DirectoryUpdate::View(view) = wait(
                &rx,
                |e| matches!(e,DirectoryUpdate::View(v)if v.ticket==ticket&&v.total==1&&matches!(v.state,LoadState::Complete)&&v.primary.as_ref().is_some_and(|(_,e)|e.file.path==to.join("move-report.txt"))),
            ) else {
                panic!()
            };
            assert_eq!(view.selected, 1);
            let (after, entry) = view.primary.unwrap();
            assert_eq!(after, row);
            assert_eq!(entry.file.id, file_id);
            let db = Connection::open(f.0.join("cache/index-v4.sqlite")).unwrap();
            let old: usize = db
                .query_row(
                    "SELECT count(*) FROM roots WHERE path=?",
                    [raw(from)],
                    |r| r.get(0),
                )
                .unwrap();
            let new: usize = db
                .query_row("SELECT count(*) FROM roots WHERE path=?", [raw(to)], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!((old, new), (0, 1));
        }
        client
            .send(Command::Directory(DirectoryCommand::Close(ticket.session)))
            .unwrap();
    }
    #[test]
    fn dormant_subtree_query_follows_root_rename_undo_and_retains_selection() {
        let f = Fixture::new();
        let left = f.0.join("root");
        let right = f.0.join("other");
        std::fs::create_dir_all(&right).unwrap();
        let original = left.join("move-report.txt");
        std::fs::write(&original, b"identity survives a registered-root move").unwrap();
        let file_id = fm_platform_windows::locate(&original).unwrap().id;
        let client = Client::start(f.0.join("cache")).unwrap();
        client.send(Command::Register(left.clone())).unwrap();
        client.send(Command::Register(right.clone())).unwrap();
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let mut ticket = Ticket {
            session: 77,
            lane: Lane::Directory,
            generation: 1,
        };
        client
            .send(Command::Search {
                expected: None,
                ticket,
                path: left.clone(),
                scope: Scope::Subtree,
                options: ViewOptions {
                    query: Some("move-report".into()),
                    ..Default::default()
                },
                query_generation: 1,
                cancel: Cancel::default(),
                reply: reply.clone(),
            })
            .unwrap();
        let DirectoryUpdate::View(view) = wait(
            &rx,
            |e| matches!(e, DirectoryUpdate::View(v) if v.total == 1 && matches!(v.state, LoadState::Complete)),
        ) else {
            panic!()
        };
        client
            .send(Command::Directory(DirectoryCommand::Page {
                ticket,
                revision: view.revision,
                start: 0,
            }))
            .unwrap();
        let DirectoryUpdate::Page { rows, .. } =
            wait(&rx, |e| matches!(e, DirectoryUpdate::Page { .. }))
        else {
            panic!()
        };
        let row = rows[0].id;
        client
            .send(Command::Directory(DirectoryCommand::Select {
                ticket,
                revision: view.revision,
                selection: SelectionCommand::One { row, toggle: false },
                primary: Some(row),
            }))
            .unwrap();
        wait(
            &rx,
            |e| matches!(e, DirectoryUpdate::View(v) if v.selected == 1),
        );
        // Registering the parent mirrors another window browsing the root's parent.
        client.send(Command::Register(f.0.clone())).unwrap();
        let sleep = Cancel::default();
        ticket.generation += 1;
        client
            .send(Command::Resume {
                ticket,
                cancel: sleep.clone(),
            })
            .unwrap();
        wait(
            &rx,
            |e| matches!(e, DirectoryUpdate::View(v) if v.ticket == ticket),
        );
        sleep.cancel();
        let moved = f.0.join("moved-root");
        for (from, to) in [(&left, &moved), (&moved, &left)] {
            let previous = fm_platform_windows::locate(from).unwrap();
            std::fs::rename(from, to).unwrap();
            let bound = fm_platform_windows::locate(to).unwrap();
            // A watcher can reconcile while the frontend still holds the old location.
            // Its cancelled summary must retain selection, not treat relocation as loss.
            client.send(Command::Invalidate).unwrap();
            let DirectoryUpdate::View(suspended) = wait(
                &rx,
                |e| matches!(e, DirectoryUpdate::View(v) if v.ticket == ticket && matches!(v.state, LoadState::Cancelled)),
            ) else {
                panic!()
            };
            assert_eq!(suspended.selected, 1);
            ticket.generation += 1;
            client
                .send(Command::Relocate {
                    previous: previous.clone(),
                    bound: bound.clone(),
                })
                .unwrap();
            client
                .send(Command::Directory(DirectoryCommand::Rebind {
                    ticket,
                    previous,
                    bound: bound.clone(),
                    cancel: {
                        let c = Cancel::default();
                        c.cancel();
                        c
                    },
                }))
                .unwrap();
            // A suspended query publishes no directory result. Wake at this captured
            // root and require a fresh identity-validated result retaining its selection.
            ticket.generation += 1;
            client
                .send(Command::Directory(DirectoryCommand::Rebind {
                    ticket,
                    previous: bound.clone(),
                    bound: bound.clone(),
                    cancel: Cancel::default(),
                }))
                .unwrap();
            let DirectoryUpdate::View(view) = wait(&rx, |e| {
                matches!(e, DirectoryUpdate::View(v) if v.ticket == ticket && v.total == 1
                    && matches!(v.state, LoadState::Complete)
                    && v.primary.as_ref().is_some_and(|(_,e)| e.file.path == to.join("move-report.txt")))
            }) else {
                panic!()
            };
            assert_eq!(view.selected, 1);
            let (after, entry) = view.primary.unwrap();
            assert_eq!(after, row);
            assert_eq!(entry.file.id, file_id);
            // Suspend again before the next real rename (the undo direction).
            let suspended = Cancel::default();
            suspended.cancel();
            ticket.generation += 1;
            client
                .send(Command::Resume {
                    ticket,
                    cancel: suspended,
                })
                .unwrap();
        }
        client
            .send(Command::Directory(DirectoryCommand::Close(ticket.session)))
            .unwrap();
    }
    #[test]
    fn global_move_between_registered_roots_preserves_selected_row_identity() {
        let f = Fixture::new();
        let left = f.0.join("root");
        let right = f.0.join("other");
        std::fs::create_dir_all(&right).unwrap();
        let original = left.join("move-report.txt");
        let destination = right.join("move-report.txt");
        std::fs::write(&original, b"identity survives a registered-root move").unwrap();
        let file_id = fm_platform_windows::locate(&original).unwrap().id;
        let client = Client::start(f.0.join("cache")).unwrap();
        client.send(Command::Register(left.clone())).unwrap();
        client.send(Command::Register(right.clone())).unwrap();
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let ticket = Ticket {
            session: 77,
            lane: Lane::Directory,
            generation: 1,
        };
        client
            .send(Command::Search {
                expected: None,
                ticket,
                path: left.clone(),
                scope: Scope::Global,
                options: ViewOptions {
                    query: Some("move-report".into()),
                    ..Default::default()
                },
                query_generation: 1,
                cancel: Cancel::default(),
                reply: reply.clone(),
            })
            .unwrap();
        let DirectoryUpdate::View(view) = wait(
            &rx,
            |e| matches!(e, DirectoryUpdate::View(v) if v.total == 1 && matches!(v.state, LoadState::Complete)),
        ) else {
            panic!()
        };
        client
            .send(Command::Directory(DirectoryCommand::Page {
                ticket,
                revision: view.revision,
                start: 0,
            }))
            .unwrap();
        let DirectoryUpdate::Page { rows, .. } =
            wait(&rx, |e| matches!(e, DirectoryUpdate::Page { .. }))
        else {
            panic!()
        };
        let row = rows[0].id;
        client
            .send(Command::Directory(DirectoryCommand::Select {
                ticket,
                revision: view.revision,
                selection: SelectionCommand::One { row, toggle: false },
                primary: Some(row),
            }))
            .unwrap();
        wait(
            &rx,
            |e| matches!(e, DirectoryUpdate::View(v) if v.selected == 1),
        );
        for (from, to) in [(&original, &destination), (&destination, &original)] {
            std::fs::rename(from, to).unwrap();
            client
                .send(Command::Changed(vec![from.clone(), to.clone()]))
                .unwrap();
            let DirectoryUpdate::View(view) = wait(&rx, |e| {
                matches!(e, DirectoryUpdate::View(v) if v.total == 1
                && matches!(v.state, LoadState::Complete)
                && v.primary.as_ref().is_some_and(|(_, e)| path_key(&e.file.path) == path_key(to)))
            }) else {
                panic!()
            };
            assert_eq!(view.selected, 1);
            let (after, entry) = view.primary.unwrap();
            assert_eq!(after, row);
            assert_eq!(entry.file.id, file_id);
        }
        client
            .send(Command::Directory(DirectoryCommand::Close(ticket.session)))
            .unwrap();
    }
    #[test]
    fn scopes_paging_updates_cancel_capture_and_stale_generations() {
        let f = Fixture::new();
        let root = f.0.join("root");
        for i in 0..251 {
            std::fs::write(root.join(format!("report-{i:03}.txt")), vec![b'x'; i + 1]).unwrap();
        }
        std::fs::write(root.join("sub/中文-report.txt"), b"preview").unwrap();
        let client = Client::start(f.0.join("cache")).unwrap();
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let t = Ticket {
            session: 1,
            lane: Lane::Directory,
            generation: 1,
        };
        let options = ViewOptions {
            query: Some("report".into()),
            ..Default::default()
        };
        let cancel = Cancel::default();
        client
            .send(Command::Search {
                expected: None,
                ticket: t,
                path: root.clone(),
                scope: Scope::Directory,
                options: options.clone(),
                query_generation: 1,
                cancel: cancel.clone(),
                reply: reply.clone(),
            })
            .unwrap();
        let v = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v)if v.ticket==t&&matches!(v.state,LoadState::Complete)&&v.total==251),
        );
        let DirectoryUpdate::View(v) = v else {
            panic!()
        };
        assert_eq!(v.rows, MAX_PAGE);
        client
            .send(Command::Directory(DirectoryCommand::Page {
                ticket: t,
                revision: v.revision,
                start: 128,
            }))
            .unwrap();
        let page = wait(&rx, |e| {
            matches!(e, DirectoryUpdate::Page { start: 128, .. })
        });
        let DirectoryUpdate::Page { rows, .. } = page else {
            panic!()
        };
        assert_eq!(rows.len(), 72);
        assert_eq!(rows[0].entry.name, "report-128.txt");
        client
            .send(Command::Directory(DirectoryCommand::Select {
                ticket: t,
                revision: v.revision,
                selection: SelectionCommand::One {
                    row: rows[0].id,
                    toggle: false,
                },
                primary: Some(rows[0].id),
            }))
            .unwrap();
        let selected = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v)if v.selected==1),
        );
        let DirectoryUpdate::View(selected) = selected else {
            panic!()
        };
        client
            .send(Command::Directory(DirectoryCommand::Capture {
                ticket: t,
                revision: selected.revision,
                request: 1,
                one: None,
                reply: reply.clone(),
            }))
            .unwrap();
        let captured = wait(&rx, |e| {
            matches!(e, DirectoryUpdate::Captured { request: 1, .. })
        });
        assert!(
            matches!(captured,DirectoryUpdate::Captured{result:Ok(ref files),..}if files.len()==1&&files[0].path.file_name().unwrap()=="report-128.txt")
        );
        let t2 = Ticket { generation: 2, ..t };
        client
            .send(Command::Search {
                expected: None,
                ticket: t2,
                path: root.clone(),
                scope: Scope::Subtree,
                options: options.clone(),
                query_generation: 2,
                cancel: Cancel::default(),
                reply: reply.clone(),
            })
            .unwrap();
        let subtree = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v)if v.ticket==t2&&matches!(v.state,LoadState::Complete)),
        );
        assert!(
            matches!(subtree,DirectoryUpdate::View(v)if v.total==252&&v.selected==0&&v.primary.is_none())
        );
        client
            .send(Command::Directory(DirectoryCommand::Options {
                ticket: t2,
                query_generation: 3,
                options: ViewOptions {
                    query: Some("ext:txt size:>250B".into()),
                    sort: SortKey::Size,
                    descending: true,
                    ..Default::default()
                },
            }))
            .unwrap();
        let sorted = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v)if v.query_generation==3),
        );
        let DirectoryUpdate::View(sorted) = sorted else {
            panic!()
        };
        assert_eq!(sorted.total, 1);
        client
            .send(Command::Directory(DirectoryCommand::Options {
                ticket: t2,
                query_generation: 2,
                options: options.clone(),
            }))
            .unwrap();
        client
            .send(Command::Directory(DirectoryCommand::Capture {
                ticket: t2,
                revision: 0,
                request: 2,
                one: None,
                reply: reply.clone(),
            }))
            .unwrap();
        assert!(matches!(
            wait(&rx, |e| matches!(
                e,
                DirectoryUpdate::Captured { request: 2, .. }
            )),
            DirectoryUpdate::Captured { result: Err(_), .. }
        ));
        std::fs::write(root.join("new-report.txt"), b"new").unwrap();
        client.send(Command::Invalidate).unwrap();
        client
            .send(Command::Directory(DirectoryCommand::Options {
                ticket: t2,
                query_generation: 4,
                options: options.clone(),
            }))
            .unwrap();
        let updated = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v)if v.query_generation==4&&matches!(v.state,LoadState::Complete)&&v.total==253),
        );
        assert!(matches!(updated,DirectoryUpdate::View(v)if v.total==253));
        let t3 = Ticket { generation: 3, ..t };
        let stop = Cancel::default();
        client
            .send(Command::Search {
                expected: None,
                ticket: t3,
                path: root.clone(),
                scope: Scope::Global,
                options,
                query_generation: 5,
                cancel: stop.clone(),
                reply: reply.clone(),
            })
            .unwrap();
        wait(&rx, |e| matches!(e,DirectoryUpdate::View(v)if v.ticket==t3));
        stop.cancel();
        assert!(matches!(
            wait(
                &rx,
                |e| matches!(e,DirectoryUpdate::View(v)if v.ticket==t3&&matches!(v.state,LoadState::Cancelled))
            ),
            DirectoryUpdate::View(_)
        ));
        client
            .send(Command::Directory(DirectoryCommand::Close(1)))
            .unwrap();
        drop(client);
        drop(reply);
        while rx.recv_timeout(Duration::from_millis(200)).is_ok() {}
    }
    #[test]
    fn restart_never_publishes_unverified_stale_entries() {
        let f = Fixture::new();
        let root = f.0.join("root");
        let cache = f.0.join("cache");
        {
            let store = Store::open(&cache).unwrap();
            let file = fm_platform_windows::locate(&root).unwrap();
            store
                .db
                .execute(
                    "INSERT INTO roots VALUES(?,?,1,'complete')",
                    params![raw(&root), serde_json::to_string(&file).unwrap()],
                )
                .unwrap();
            store.db.execute("INSERT INTO entry(path,parent,root,epoch,json,namekey,pathkey,ext,dir,size,modified) VALUES(?,?,?,1,?,'ghost',?,'txt',0,1,0)",params![raw(&root.join("ghost.txt")),scope_key(&root),raw(&root),serde_json::to_string(&Entry{details:Default::default(),file:LocatedFile{id:FileId{volume:0,object:0},path:root.join("ghost.txt")},name:"ghost.txt".into(),is_dir:false,is_link:false,size:1,modified_ms:0}).unwrap(),key(&root.join("ghost.txt"))]).unwrap();
        }
        let client = Client::start(cache).unwrap();
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let t = Ticket {
            session: 4,
            lane: Lane::Directory,
            generation: 1,
        };
        client
            .send(Command::Search {
                expected: None,
                ticket: t,
                path: root,
                scope: Scope::Global,
                options: ViewOptions {
                    query: Some("ghost".into()),
                    ..Default::default()
                },
                query_generation: 1,
                cancel: Cancel::default(),
                reply: reply.clone(),
            })
            .unwrap();
        let v = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::View(v)if matches!(v.state,LoadState::Empty)),
        );
        assert!(matches!(v,DirectoryUpdate::View(v)if v.total==0));
        drop(client);
        drop(reply);
        while rx.recv_timeout(Duration::from_millis(200)).is_ok() {}
    }
}

fn query_flags(o: &ViewOptions) -> fm_query::syntax::Flags {
    fm_query::syntax::Flags {
        match_case: o.query_case,
        match_path: o.query_path,
        regex: o.query_regex,
        extended: o.query_extended,
    }
}

#[cfg(test)]
mod m12_acceptance;

#[cfg(all(test,windows))]
mod tag_sort_consistency_tests;

#[cfg(test)]
#[path="capture_selection_tests.rs"]
mod r30_capture_selection_tests;


#[cfg(all(test, windows))]
mod disclosure_route_r2_tests {
    use super::*;
    #[test]
    fn real_search_actor_refuses_observed_for_live_or_missing_session_and_stays_usable() {
        let base=PathBuf::from(std::env::var_os("FM_CURRENT146_TEST_ROOT").expect("explicit owned fixture root required"));
        assert!(base.is_absolute());
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base=base.join(format!("disclosure-search-r2-{}-{nonce}",std::process::id()));assert!(!base.exists());
        let root=base.join("root");std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("owned-r2.txt"),b"owned R2").unwrap();
        let scope=ReadScope::private(vec![root.clone()]).unwrap();
        let client=Client::start_with_read_scope(base.join("cache"),None,scope).unwrap();
        let t=Ticket{session:28111,lane:Lane::Directory,generation:1};
        struct Close(Client,u64);impl Drop for Close{fn drop(&mut self){let _=self.0.send(Command::Directory(DirectoryCommand::Close(self.1)));}}
        let _close=Close(client.clone(),t.session);let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
        client.send(Command::Search{ticket:t,path:root,expected:None,scope:Scope::Directory,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply}).unwrap();
        let until=Instant::now()+Duration::from_secs(10);
        let initial=loop {
            let left=until.saturating_duration_since(Instant::now());assert!(!left.is_zero());
            match rx.recv_timeout(left).expect("search View") {
                DirectoryUpdate::View(v) if v.ticket==t&&v.total==1&&v.state==LoadState::Complete=>break v,
                DirectoryUpdate::Error{message,..}=>panic!("search error: {message}"),_=>{}
            }
        };
        for ticket in [t,Ticket{session:t.session+1,..t}] {
            let(reply,done)=mpsc::sync_channel(0);let cancel=Cancel::default();
            client.send(Command::Directory(DirectoryCommand::ExpandObserved{ticket,row:RowId(9),how:Expansion::One,cancel:cancel.clone(),reply})).unwrap();
            assert_eq!(done.recv_timeout(Duration::from_secs(2)),Err(mpsc::RecvTimeoutError::Disconnected));
            assert!(!cancel.is_cancelled());
        }
        client.send(Command::Directory(DirectoryCommand::Page{ticket:t,revision:initial.revision,start:0})).unwrap();
        let until=Instant::now()+Duration::from_secs(2);
        loop {
            let left=until.saturating_duration_since(Instant::now());assert!(!left.is_zero());
            match rx.recv_timeout(left).expect("search remains usable") {
                DirectoryUpdate::Page{ticket,revision,rows,..} if ticket==t=>{
                    assert_eq!(revision,initial.revision);assert_eq!(rows.len(),1);assert_eq!(rows[0].entry.name,"owned-r2.txt");break;
                }
                DirectoryUpdate::Error{message,..}=>panic!("unrelated search failed: {message}"),_=>{}
            }
        }
    }
}

fn storage_commit_failure(store:&Store,context:&str,error:&str)->String {
    if !error.contains("database or disk is full") {return format!("{context}：{error}");}
    let sizes=store.db.query_row("SELECT page_count*page_size,max_page_count*page_size FROM pragma_page_count(),pragma_page_size(),pragma_max_page_count()",[],|r|Ok((r.get::<_,u64>(0)?,r.get::<_,u64>(1)?))).ok();
    let usage=sizes.map(|(used,limit)|format!("；主数据库 {:.2} / {:.0} MiB（不含 WAL 和临时文件）",used as f64/1048576.,limit as f64/1048576.)).unwrap_or_default();
    format!("{context}：{error}{usage}；已提交记录保留，自动构建已停止。请检查磁盘可用空间和主库上限后重建。")
}


#[cfg(all(test, windows))]
mod scan_work_batch_tests {
    use super::*;
    use std::os::windows::ffi::OsStrExt;

    // Pure batching fixtures: no filesystem reads, Store, SQL, or scanner thread.
    fn entry(root: &Path, object: u64) -> Entry {
        let name = format!("item-{object:04}.txt");
        Entry { details: EntryDetails::default(),
            file: LocatedFile { id: FileId { volume: 1, object }, path: root.join(&name) },
            name, is_dir: false, is_link: false, size: 1, modified_ms: 1 }
    }
    fn work(e: &Entry, root: &Path) -> usize {
        let json = serde_json::to_vec(e).unwrap().len();
        (usize::try_from(capacity_batches::encoded_entry_bytes(e, root, json).unwrap()).unwrap() + 128)
            .max(json + 128)
    }
    fn batches(root: &Path, entries: Vec<Entry>) -> Vec<Vec<Entry>> {
        let expected = entries.iter().map(|e| e.file.id.object).collect::<Vec<_>>();
        let (tx, rx) = mpsc::sync_channel(entries.len() + 2);
        let mut batch = Vec::with_capacity(128); let mut bytes = 0;
        for e in entries { scan_push(e, &mut batch, &mut bytes, root, 7, &tx).unwrap(); }
        if !batch.is_empty() { tx.send(Scan::Batch { root: root.to_path_buf(), epoch: 7, entries: batch }).unwrap(); }
        tx.send(Scan::End { root: root.to_path_buf(), epoch: 7, state: LoadState::Complete, issues: 0 }).unwrap();
        drop(tx);
        let mut chunks = Vec::new(); let mut ended = false;
        let frame_limit = MAX_FRAME_BYTES.saturating_sub(raw(root).len() * 3 + 1024);
        for event in rx {
            assert!(!ended, "End must follow every retained row");
            match event {
                Scan::Batch { root: got, epoch, entries } => {
                    assert_eq!(got, root); assert_eq!(epoch, 7);
                    assert!(!entries.is_empty() && entries.len() <= 128);
                    let encoded = entries.iter().map(|e| work(e, root)).sum::<usize>();
                    assert!(encoded <= SCAN_BATCH_WORK_BYTES.min(frame_limit) || entries.len() == 1);
                    let wire = entries.iter().map(|e| serde_json::to_vec(e).unwrap().len() + 128).sum::<usize>();
                    assert!(wire <= frame_limit, "the original frame bound remains hard");
                    chunks.push(entries);
                }
                Scan::End { epoch: 7, state: LoadState::Complete, issues: 0, .. } => ended = true,
                _ => panic!("unexpected scan event"),
            }
        }
        assert!(ended);
        assert_eq!(chunks.iter().flatten().map(|e| e.file.id.object).collect::<Vec<_>>(), expected);
        chunks
    }
    #[test]
    fn encoded_work_splits_short_and_long_rows_without_losing_fifo_tail() {
        let root = PathBuf::from(r"C:\owned-scan-work");
        let short = batches(&root, (1000..1129).map(|id| entry(&root, id)).collect());
        assert_eq!(short.iter().map(Vec::len).collect::<Vec<_>>(), vec![128, 1]);
        let mut deep = root.clone();
        for _ in 0..80 { deep.push("x".repeat(200)); }
        let rows = (1000..1011).map(|id| entry(&deep, id)).collect::<Vec<_>>();
        let weight = work(&rows[0], &root);
        assert!(rows.iter().all(|e| work(e, &root) == weight));
        let per_chunk = SCAN_BATCH_WORK_BYTES / weight;
        assert!((1..11).contains(&per_chunk));
        let chunks = batches(&root, rows);
        assert!(chunks[..chunks.len()-1].iter().all(|chunk| chunk.len() == per_chunk));
        assert_eq!(chunks.last().unwrap().len(), (11 - 1) % per_chunk + 1);
    }
    #[test]
    fn legal_oversoft_rows_are_singletons_and_hard_frame_failure_keeps_pending() {
        let mut root = PathBuf::from(r"\\?\C:\owned-scan-work");
        for _ in 0..160 { root.push("\u{754c}".repeat(200)); }
        let first = entry(&root, 1000);
        assert!(first.file.path.as_os_str().encode_wide().count() < 32767);
        assert!(work(&first, &root) > SCAN_BATCH_WORK_BYTES);
        let chunks = batches(&root, vec![first, entry(&root, 1001)]);
        assert_eq!(chunks.iter().map(Vec::len).collect::<Vec<_>>(), vec![1, 1]);

        let root = PathBuf::from(r"C:\owned-scan-work");
        let (tx, rx) = mpsc::sync_channel(2); let mut batch = Vec::new(); let mut bytes = 0;
        scan_push(entry(&root, 1000), &mut batch, &mut bytes, &root, 8, &tx).unwrap();
        let saved = bytes;
        let mut invalid = entry(&root, 1001); invalid.name = "z".repeat(MAX_FRAME_BYTES);
        assert!(scan_push(invalid, &mut batch, &mut bytes, &root, 8, &tx).is_err());
        assert_eq!(bytes, saved); assert_eq!(batch.len(), 1); assert_eq!(batch[0].file.id.object, 1000);
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }
}

#[cfg(all(windows, any(test, feature = "experimental-compact-index")))]
mod compact_contract_adapter;
#[cfg(windows)]
use fm_directory::entry_predicate;
#[cfg(windows)]
pub use entry_predicate::EntryPredicate;
#[cfg(all(windows, feature = "experimental-compact-index", feature = "experimental-native-filename-index"))]
pub use compact_contract_adapter::{
    NativeEntryOrder, NativeEntryPredicate, NativeStorageKey, native_entry_order, native_entry_order_with_tags, native_entry_plan, native_entry_plan_terms,
    native_entry_predicate,
};
#[cfg(all(test, windows))]
mod compact_contract_tests;

#[cfg(all(windows, any(test, feature = "experimental-compact-index")))]
mod compact_store_bridge;

#[cfg(all(windows, any(test, feature = "experimental-compact-index")))]
mod compact_scan_publisher;

#[cfg(all(windows, any(test, feature = "experimental-compact-index")))]
mod compact_durable_publisher;
#[cfg(all(test, windows))]
mod compact_durable_recovery_tests;

#[cfg(all(windows, any(test, feature = "experimental-compact-index")))]
mod compact_usn_reader;
#[cfg(all(windows, any(test, feature = "experimental-compact-index")))]
mod compact_usn_publisher;

#[cfg(all(test, windows))]
mod compact_usn_recovery_tests;

#[cfg(all(windows, any(test, feature = "experimental-compact-index")))]
mod compact_ordinary_observation;

#[cfg(all(windows, feature = "experimental-compact-shadow"))]
mod compact_generation_projection;
