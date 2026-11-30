//! Experimental compact-only admission on the existing capacity VFS.
//!
//! This is not the wide-schema policy or a durable-generation selector. The
//! caller must retain its storage identity/path leases and keep each work lease
//! alive through COMMIT. Estimates gate bounded application work; the registered
//! VFS still samples every actual growth and preserves the normal/recovery floors.
use super::{err, length, side, sqlerr, Factory, SharedSampler, FLOOR, RECOVERY_FLOOR, UNIT};
use crate::{capacity_space as space, guarded_sql::{Admission, Connection, OperationKind, WriteRequest}};
use filesmate_compact_index_slice::{SCHEMA, SETTINGS, TEMP_SCHEMA};
use filesmate_compact_index_slice::durable::{
    REGISTER_NAMESPACE, INSERT_GENERATION, ACTIVATE_GENERATION, SUPERSEDE_GENERATION,
    FINISH_GENERATION, PUBLISH_GENERATION, DEFER_GENERATION,
};
use filesmate_compact_index_slice::durable_journal::{INSERT_JOURNAL_BINDING,
    UPDATE_JOURNAL_METADATA,UPDATE_JOURNAL_PROVENANCE,ADVANCE_JOURNAL_CURSOR,SEAL_JOURNAL_REVISION,DEFER_PUBLISHED_JOURNAL};
use filesmate_compact_index_slice::durable::reclaim::{DELETE_LOCATION,DELETE_OBJECT,DELETE_JOURNAL,DELETE_GENERATION,DELETE_ROOT};
use filesmate_compact_index_slice::durable::observed::{FINISH_OBSERVED,OBSERVE_GENERATION};
use filesmate_compact_index_slice::selection::{self, SelectionBudget};
use rusqlite::{hooks::{AuthAction as A, AuthContext, Authorization as Auth}, OpenFlags};
use space::{Allocation, Journal, Kind, Sampler, TempPlan};
use std::{marker::PhantomData, path::{Path, PathBuf}, rc::Rc, sync::{Arc, Mutex}, thread::ThreadId};

pub const MAX_ROWS: u64 = 128;
pub const MAX_BATCH_BYTES: u64 = 1024 * 1024;
// Schema-bound old payload, not an estimate borrowed from entry/FTS storage.
const MAX_OLD_ROW_BYTES: u64 = 65534 + 131068 + 16384 + 512;
const MAX_FAILURE_BYTES: u64 = 16384;
const MAX_LOGICAL_ROW_BYTES: u64 = 65534 + MAX_FAILURE_BYTES + 272;
const MAX_GENERATION_ROW_BYTES: u64 = MAX_FAILURE_BYTES + 136;
const MAX_JOURNAL_BINDING_BYTES: u64 = 65536 + 1024 + 128;
// A provenance rewrite retains the existing raw/display names in its page
// image, even though its input only contains a name identity check. Budget both
// old and new row images, including any prior failure text, plus metadata.
const MAX_JOURNAL_RETAINED_ROW_BYTES: u64 = 65534 + 131068 + 256;
const ROOT_INSERT: &str = "INSERT INTO roots(id,root_location,anchor,volume,epoch,journal,usn) VALUES(?,?,?,?,?,?,?)";
const ROOT_LOCATION_INSERT: &str = "INSERT INTO locations(id,root,parent,object,name,display_name,verification,failure) VALUES(?,?,NULL,?,X'','',?,?)";
const OBJECT_UPSERT: &str = "INSERT INTO objects(root,file_id,is_dir,is_link,size,modified,created,accessed,attributes) VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(root,file_id) DO UPDATE SET is_dir=excluded.is_dir,is_link=excluded.is_link,size=excluded.size,modified=excluded.modified,created=excluded.created,accessed=excluded.accessed,attributes=excluded.attributes WHERE objects.is_dir IS NOT excluded.is_dir OR objects.is_link IS NOT excluded.is_link OR objects.size IS NOT excluded.size OR objects.modified IS NOT excluded.modified OR objects.created IS NOT excluded.created OR objects.accessed IS NOT excluded.accessed OR objects.attributes IS NOT excluded.attributes";
const LOCATION_UPSERT: &str = "INSERT INTO locations(id,root,parent,object,name,display_name,verification,failure) VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET parent=excluded.parent,name=excluded.name,display_name=excluded.display_name,verification=excluded.verification,failure=excluded.failure WHERE locations.root=excluded.root AND locations.object=excluded.object AND (locations.parent IS NOT excluded.parent OR locations.name IS NOT excluded.name OR locations.display_name IS NOT excluded.display_name OR locations.verification IS NOT excluded.verification OR locations.failure IS NOT excluded.failure)";
const REVISION_UPDATE: &str = "UPDATE roots SET revision=revision+1 WHERE id=?";
const CHECKPOINT: &str = "PRAGMA wal_checkpoint(TRUNCATE)";
const MUTATIONS: [&str;25] = [ROOT_INSERT, OBJECT_UPSERT, ROOT_LOCATION_INSERT, LOCATION_UPSERT, REVISION_UPDATE,
    REGISTER_NAMESPACE, INSERT_GENERATION, ACTIVATE_GENERATION, SUPERSEDE_GENERATION,
    FINISH_GENERATION, PUBLISH_GENERATION, DEFER_GENERATION,INSERT_JOURNAL_BINDING,
    UPDATE_JOURNAL_METADATA,UPDATE_JOURNAL_PROVENANCE,ADVANCE_JOURNAL_CURSOR,SEAL_JOURNAL_REVISION,DEFER_PUBLISHED_JOURNAL,DELETE_LOCATION,DELETE_OBJECT,DELETE_JOURNAL,DELETE_GENERATION,DELETE_ROOT,FINISH_OBSERVED,OBSERVE_GENERATION];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenMode { ReservedEmpty, Existing, Recovery }

/// Supplied by the owner from a trusted creation receipt and retained identity
/// pins. This callback neither discovers ownership nor creates/deletes sidecars.
pub trait RecoveryAuthorization: Send + Sync {
    fn verify_before_open(&self, path: &Path) -> Result<(), String>;
}
fn sidecars_absent(path: &Path) -> Result<(), String> {
    for suffix in ["-wal", "-shm", "-journal"] {
        match std::fs::symlink_metadata(side(path, suffix)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {},
            Err(e) => return Err(format!("cannot establish compact sidecar absence: {e}")),
            Ok(_) => return Err("clean compact open refuses residual sidecars".into()),
        }
    }
    Ok(())
}

/// Product total-footprint policy; Automatic has no configured size ceiling.
/// Both modes retain measured work admission and actual VFS free-space floors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capacity { Automatic, Explicit(u64) }
impl Capacity {
    pub fn configured(self)->Option<u64>{match self{Self::Automatic=>None,Self::Explicit(n)=>Some(n)}}
    fn exceeds(self,bytes:u64)->bool{self.configured().is_some_and(|n|bytes>n)}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits { pub capacity: Capacity, pub max_batch_bytes: u64 }
impl Limits {
    fn validate(self) -> Result<(), String> {
        if self.capacity==Capacity::Explicit(0) || self.max_batch_bytes == 0 || self.max_batch_bytes > MAX_BATCH_BYTES {
            return Err("invalid compact file/batch budget".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    Initialize,
    Reopen,
    CreateRoot { encoded_bytes: u64 },
    Append { rows: u64, encoded_bytes: u64 },
    RegisterLogical { encoded_bytes: u64 },
    BeginGeneration { encoded_bytes: u64 },
    AppendGeneration { rows: u64, encoded_bytes: u64 },
    /// Failure text is stored in both generation and logical-root rows.
    /// A publish lease cannot defer, and a defer lease cannot switch publication.
    FinishGeneration { publish: bool, failure_bytes: u64 },
    FinishObserved { failure_bytes: u64 },
    BeginJournalGeneration { encoded_bytes: u64 },
    /// Zero rows is an explicit cursor-only journal batch, not an append. A
    /// deferred terminal has no cursor/metadata rights and must have zero rows.
    FinishJournalGeneration { rows: u64, encoded_bytes: u64, publish: bool, failure_bytes: u64 },
    ApplyPublishedJournal { rows: u64, encoded_bytes: u64 },
    DeferPublishedJournal { failure_bytes: u64 },
    ReclaimGeneration { rows: u64 },
    TransferSelection { sets:u64 },
    Selection { budget: SelectionBudget },
    FinishGenerationSelection { publish: bool, failure_bytes: u64, budget: SelectionBudget },
    FinishObservedSelection { failure_bytes: u64, budget: SelectionBudget },
    FinishJournalGenerationSelection { rows: u64, encoded_bytes: u64, publish: bool, failure_bytes: u64, budget: SelectionBudget },
    ApplyPublishedJournalSelection { rows: u64, encoded_bytes: u64, budget: SelectionBudget },
    Read,
    Checkpoint,
}
impl Work {
    fn base(self)->Self { match self {
        Self::Selection{..}=>Self::Read,
        Self::FinishGenerationSelection{publish,failure_bytes,..}=>Self::FinishGeneration{publish,failure_bytes},
        Self::FinishObservedSelection{failure_bytes,..}=>Self::FinishObserved{failure_bytes},
        Self::FinishJournalGenerationSelection{rows,encoded_bytes,publish,failure_bytes,..}=>Self::FinishJournalGeneration{rows,encoded_bytes,publish,failure_bytes},
        Self::ApplyPublishedJournalSelection{rows,encoded_bytes,..}=>Self::ApplyPublishedJournal{rows,encoded_bytes},
        other=>other,
    }}
    fn selection(self)->Option<SelectionBudget> {match self {
        Self::Selection{budget}|Self::FinishGenerationSelection{budget,..}|Self::FinishObservedSelection{budget,..}
        |Self::FinishJournalGenerationSelection{budget,..}|Self::ApplyPublishedJournalSelection{budget,..}=>Some(budget),_=>None,
    }}
    fn payload(self) -> Option<(u64, u64)> {
        match self.base() {
            Self::CreateRoot { encoded_bytes } | Self::RegisterLogical { encoded_bytes }
                | Self::BeginGeneration { encoded_bytes } | Self::BeginJournalGeneration { encoded_bytes } => Some((1, encoded_bytes)),
            Self::Append { rows, encoded_bytes } | Self::AppendGeneration { rows, encoded_bytes }
                | Self::FinishJournalGeneration { rows, encoded_bytes, .. }
                | Self::ApplyPublishedJournal { rows, encoded_bytes } => Some((rows, encoded_bytes)),
            Self::FinishGeneration { failure_bytes, .. } | Self::FinishObserved { failure_bytes } => Some((1, failure_bytes.saturating_mul(2).saturating_add(512))),
            Self::DeferPublishedJournal { failure_bytes } => Some((1,failure_bytes.saturating_add(512))),
            Self::ReclaimGeneration {rows} => Some((rows,rows.saturating_mul(24).saturating_add(256))),
            _ => None,
        }
    }
    /// Bounded admission inputs, not a file quota or a process memory bound.
    /// Called only after scope_work validates row/byte limits.
    fn allocation_payload(self) -> Result<(u64,u64,u64,u64),String> {
        Ok(match self.base() {
            Self::Initialize => (48, SCHEMA.len() as u64 + TEMP_SCHEMA.len() as u64, 0, 23),
            Self::Reopen => (2, TEMP_SCHEMA.len() as u64, 0, 2),
            Self::CreateRoot { encoded_bytes } => (2, encoded_bytes, 0, 8),
            Self::Append { rows, encoded_bytes } | Self::AppendGeneration { rows, encoded_bytes } =>
                (rows + 1, encoded_bytes, rows.checked_mul(MAX_OLD_ROW_BYTES).ok_or("compact old payload overflow")?, 8),
            Self::RegisterLogical { encoded_bytes } => (1, encoded_bytes, 0, 2),
            Self::BeginGeneration { encoded_bytes } =>
                (6, encoded_bytes + 512, MAX_LOGICAL_ROW_BYTES + MAX_GENERATION_ROW_BYTES, 12),
            Self::FinishGeneration { failure_bytes, .. } | Self::FinishObserved { failure_bytes } =>
                (2, failure_bytes * 2 + 512, MAX_LOGICAL_ROW_BYTES + MAX_GENERATION_ROW_BYTES, 4),
            Self::BeginJournalGeneration { encoded_bytes } =>
                (7, encoded_bytes + 512, MAX_LOGICAL_ROW_BYTES + MAX_GENERATION_ROW_BYTES, 13),
            Self::FinishJournalGeneration { rows, encoded_bytes, publish:true, .. } =>
                (rows * 2 + 3, encoded_bytes + rows * MAX_JOURNAL_RETAINED_ROW_BYTES,
                    rows * MAX_OLD_ROW_BYTES + MAX_LOGICAL_ROW_BYTES + MAX_GENERATION_ROW_BYTES + MAX_JOURNAL_BINDING_BYTES, 8),
            Self::FinishJournalGeneration { encoded_bytes, publish:false, .. } =>
                (2, encoded_bytes, MAX_LOGICAL_ROW_BYTES + MAX_GENERATION_ROW_BYTES, 4),
            Self::ApplyPublishedJournal { rows, encoded_bytes } =>
                (rows * 2 + 2, encoded_bytes + rows * MAX_JOURNAL_RETAINED_ROW_BYTES,
                    rows * MAX_OLD_ROW_BYTES + MAX_GENERATION_ROW_BYTES + MAX_JOURNAL_BINDING_BYTES, 6),
            Self::DeferPublishedJournal { failure_bytes } => (1,failure_bytes+512,MAX_LOGICAL_ROW_BYTES,2),
            // DELETE still dirties old payload/index pages and grows WAL. No recovery-floor exception.
            Self::ReclaimGeneration {rows} => (rows+3,512,rows.checked_mul(MAX_OLD_ROW_BYTES).ok_or("reclaim old payload overflow")?+MAX_LOGICAL_ROW_BYTES+MAX_GENERATION_ROW_BYTES+MAX_JOURNAL_BINDING_BYTES,14),
            Self::TransferSelection{sets} => (sets.max(1),sets*512,sets*512,4),
            Self::Checkpoint => (1, 0, 0, 1),
            Self::Read if self.selection().is_some() => (1,0,0,1),
            Self::Read => return Err("read work cannot request mutation capacity".into()),
            _ => unreachable!("base strips selection variants"),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Context { Read, Settings, MainSchema, TempSchema, Root, Object, RootLocation, Location, Revision, Logical, Generation,
    JournalBinding,JournalMetadata,JournalProvenance,JournalCursor,JournalSeal,JournalDefer,ReclaimLocation,ReclaimObject,ReclaimJournal,ReclaimGeneration,ReclaimRoot,ObservedFinish,ObservedPointer,SelectionOwner,SelectionSet,SelectionActivate,SelectionRef,SelectionMembers,SelectionDeleteMembers,SelectionDeleteRefs,SelectionDeleteSet,SelectionCount,SelectionTransfer,Checkpoint }
struct Scope {
    id: u64,
    owner: ThreadId,
    work: Work,
    began: bool,
    admitted: bool,
    settings: bool,
    temp: bool,
    schema: bool,
    calls: [u64; 25],
    selection: Option<SelectionQuota>,
    transfer_left:u64,
    // Locations and objects share the single admitted old-row budget.
    reclaim_rows_left: u64,
    expanded_left: u64,
    checkpoint_prepared: bool,
    checkpoint_used: bool,
    context: Context,
}

// Independent per-statement AND aggregate row limits. The two member-delete
// constants are aliases and share one old-member counter (also for orphans).
struct SelectionQuota {
    calls:[u64;8], owner:u64, new_members:u64, old_members:u64,
    new_refs:u64, old_refs:u64, rows_left:u64, budget:SelectionBudget,
}
impl SelectionQuota {
    fn new(b:SelectionBudget)->Result<Self,String>{
        if b.max_sets>32||b.max_new_members>=i64::MAX as u64||b.max_old_members>i64::MAX as u64||b.max_aux_bytes>i64::MAX as u64
            ||b.max_sets==0&&(b.max_new_members!=0||b.max_old_members!=0||b.max_aux_bytes!=0){return Err("invalid selection capacity budget".into());}
        let sets=b.max_sets as u64;
        let new_members=b.max_new_members.checked_add(sets*2).ok_or("selection row overflow")?;
        let refs=sets*16;
        let rows_left=new_members.checked_add(b.max_old_members).and_then(|n|n.checked_add(refs*2+sets*4)).ok_or("selection row overflow")?;
        let q=Self{calls:[sets,sets,sets,refs,sets,sets,sets,sets*2],owner:1,new_members,old_members:b.max_old_members,new_refs:refs,old_refs:refs,rows_left,budget:b};
        q.payload()?; q.sql_bytes()?; Ok(q)
    }
    fn payload(&self)->Result<(u64,u64,u64),String>{
        // Record varints plus both member trees / both reference trees. No
        // strings, paths or Entry JSON are present in any of these rows.
        let new=self.new_members.checked_mul(96).and_then(|n|n.checked_add(self.new_refs*96+self.budget.max_sets as u64*1024)).ok_or("selection new bytes overflow")?;
        let old=self.old_members.checked_mul(96).and_then(|n|n.checked_add(self.old_refs*96+self.budget.max_sets as u64*1024)).ok_or("selection old bytes overflow")?;
        Ok((new,old,self.rows_left))
    }
    fn sql_bytes(&self)->Result<u64,String>{
        // Exact internally generated SQL has only scalar parameters. In
        // particular a million-member All does NOT serialize a million IDs.
        (self.budget.max_sets as u64).checked_mul(2*65536+40*1024).and_then(|n|n.checked_add(1024)).ok_or("selection SQL estimate overflow".into())
    }
    fn check(&self,index:usize)->Result<(),String>{
        if self.calls[index]==0||self.rows_left==0||match index{2=>self.old_members==0,3=>self.new_refs==0,4=>self.old_refs==0,7=>self.new_members==0,_=>false}{return Err("selection statement/row quota exhausted".into());}Ok(())
    }
    fn consume(&mut self,index:usize,rows:u64)->Result<(),String>{
        self.check(index)?;
        if rows==0||matches!(index,4)&&rows>16||!matches!(index,2|4|7)&&rows!=1{return Err("invalid selection statement row bound".into());}
        let available=match index{2=>self.old_members,3=>self.new_refs,4=>self.old_refs,7=>self.new_members,_=>self.rows_left};
        if rows>available||rows>self.rows_left{return Err("selection shared row budget exceeded".into());}
        match index{2=>self.old_members-=rows,3=>self.new_refs-=rows,4=>self.old_refs-=rows,7=>self.new_members-=rows,_=>{}}
        self.rows_left-=rows;self.calls[index]-=1;Ok(())
    }
}
fn selection_mutation(sql:&str)->Option<(usize,Context)>{
    match sql {
        selection::INSERT_SET=>Some((0,Context::SelectionSet)),
        selection::ACTIVATE_SET=>Some((1,Context::SelectionActivate)),
        selection::DELETE_MEMBERS=>Some((2,Context::SelectionDeleteMembers)),
        selection::INSERT_REF=>Some((3,Context::SelectionRef)),
        selection::DELETE_REFS=>Some((4,Context::SelectionDeleteRefs)),
        selection::DELETE_SET=>Some((5,Context::SelectionDeleteSet)),
        selection::UPDATE_ORPHAN_COUNT=>Some((6,Context::SelectionCount)),
        _ if sql.starts_with("WITH RECURSIVE") && sql.contains(" INSERT INTO selection_members(set_id,generation,location) ") && selection::is_materialize_sql(sql)=>Some((7,Context::SelectionMembers)),
        _=>None,
    }
}
fn selection_limit(expanded:&str)->Result<u64,String>{
    let (_,tail)=expanded.rsplit_once(" LIMIT ").ok_or("selection SQL missing bounded LIMIT")?;
    let tail=tail.strip_suffix(')').unwrap_or(tail);
    if tail.is_empty()||!tail.bytes().all(|c|c.is_ascii_digit()){return Err("selection LIMIT must be a bound nonnegative integer".into());}
    tail.parse().map_err(|_|"selection LIMIT overflow".into())
}

struct State { next: u64, startup_issued: bool, scope: Option<Scope> }

pub struct CompactPolicy {
    path: PathBuf,
    binding: space::Binding,
    vfs: String,
    temp: PathBuf,
    sampler: SharedSampler,
    native_capacity: bool,
    mode: OpenMode,
    recovery: Option<Arc<dyn RecoveryAuthorization>>,
    limits: Limits,
    state: Mutex<State>,
}
pub struct Opened { pub db: Connection, pub policy: Arc<CompactPolicy> }
/// Not Send: scope ownership and SQL must remain on the actor's current thread.
pub struct WorkScope { policy: Arc<CompactPolicy>, id: u64, _thread: PhantomData<Rc<()>> }
impl Drop for WorkScope {
    fn drop(&mut self) {
        if let Ok(mut state) = self.policy.state.lock() {
            if state.scope.as_ref().is_some_and(|scope| scope.id == self.id) {
                state.scope = None;
            }
        }
    }
}

impl Factory {
    /// Uses the SAME registered native VFS and global guard as the wide owner.
    /// The caller reserves new paths with create_new and retains identity leases.
    pub fn open_compact(&self, path: &Path, mode: OpenMode, limits: Limits) -> rusqlite::Result<Opened> {
        if mode == OpenMode::Recovery { return Err(sqlerr("recovery requires the dedicated trusted opener")); }
        self.open_compact_authorized(path, mode, limits, None)
    }
    pub fn open_compact_recovery(&self, path: &Path, limits: Limits, proof: Arc<dyn RecoveryAuthorization>) -> rusqlite::Result<Opened> {
        self.open_compact_authorized(path, OpenMode::Recovery, limits, Some(proof))
    }
    fn open_compact_authorized(&self, path: &Path, mode: OpenMode, limits: Limits, recovery: Option<Arc<dyn RecoveryAuthorization>>) -> rusqlite::Result<Opened> {
        limits.validate().map_err(sqlerr)?;
        if !path.is_absolute() || path.to_string_lossy().starts_with("file:") {
            return Err(sqlerr("compact open requires an absolute ordinary path, not a URI"));
        }
        let metadata = std::fs::symlink_metadata(path).map_err(|e| sqlerr(e.to_string()))?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(sqlerr("compact path must already be an ordinary file"));
        }
        let path = path.canonicalize().map_err(|e| sqlerr(e.to_string()))?;
        let mut sampler = self.sampler.clone();
        // WindowsSampler uses volume-GUID paths, whereas std canonicalize can
        // use a DOS drive prefix. Compare sampler bindings only to bindings.
        let binding = sampler.bind(&path).map_err(|e| sqlerr(err(e)))?;
        let policy = Arc::new(CompactPolicy {
            path, binding, vfs: self.vfs.clone(), temp: self.temp.clone(), sampler: self.sampler.clone(),
            native_capacity: self.native_capacity, mode, recovery, limits,
            state: Mutex::new(State { next: 0, startup_issued: false, scope: None }),
        });
        // Never CREATE: a lost/replaced reservation must fail, not become a new DB.
        let db = Connection::open_with_flags_and_vfs_and_admission(
            &policy.path, OpenFlags::SQLITE_OPEN_READ_WRITE, &self.vfs, policy.clone(),
        )?;
        let actual = db.path().map(Path::new).ok_or_else(|| sqlerr("SQLite compact filename is missing"))?;
        if actual.canonicalize().map_err(|e| sqlerr(e.to_string()))? != policy.path
            || sampler.bind(actual).map_err(|e| sqlerr(err(e)))? != policy.binding {
            return Err(sqlerr("SQLite compact filename differs from its bound path"));
        }
        Ok(Opened { db, policy })
    }
}

impl CompactPolicy {
    pub fn scope_work(self: &Arc<Self>, work: Work) -> Result<WorkScope, String> {
        if matches!(work,Work::TransferSelection{sets} if sets>32){return Err("selection transfer exceeds live panel bound".into());}
        let base=work.base();
        let mut selection=work.selection().map(SelectionQuota::new).transpose()?;
        // Partial keeps the exact old sets. Deferred terminals do not rebase.
        // They may validate all supplied caps, but receive no selection writes.
        if matches!(base,Work::FinishObserved{..}|Work::FinishGeneration{publish:false,..}|Work::FinishJournalGeneration{publish:false,..}){
            if let Some(q)=&mut selection{q.calls=[0;8];}
        }
        if matches!(base, Work::FinishGeneration { failure_bytes, .. } | Work::FinishObserved { failure_bytes } | Work::FinishJournalGeneration { failure_bytes, .. }
            | Work::DeferPublishedJournal { failure_bytes } if failure_bytes > MAX_FAILURE_BYTES) {
            return Err("durable failure text budget exceeded".into());
        }
        if matches!(base, Work::FinishJournalGeneration { rows, publish:false, .. } if rows!=0) {
            return Err("deferred journal finish cannot refresh metadata".into());
        }
        if let Some((rows, bytes)) = work.payload() {
            let cursor_only=matches!(base,Work::FinishJournalGeneration{..}|Work::ApplyPublishedJournal{..});
            if rows == 0 && !cursor_only || rows > MAX_ROWS || bytes == 0 || bytes > self.limits.max_batch_bytes {
                return Err("compact work requires bounded rows and nonzero encoded input; zero rows is journal-only".into());
            }
        }
        let mut state = self.state.lock().map_err(|_| "compact work state poisoned")?;
        if state.scope.is_some() { return Err("nested compact work lease".into()); }
        let startup = matches!(work, Work::Initialize | Work::Reopen);
        if startup {
            if state.startup_issued || !matches!((self.mode, work), (OpenMode::ReservedEmpty, Work::Initialize) | (OpenMode::Existing | OpenMode::Recovery, Work::Reopen)) {
                return Err("compact startup lease is wrong for this open or already consumed".into());
            }
        } else if !state.startup_issued && work != Work::Read {
            return Err("compact startup has not been scoped".into());
        }
        let calls = match base {
            Work::CreateRoot { .. } => [1,1,1,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0],
            Work::Append { rows, .. } | Work::AppendGeneration { rows, .. } => [0,rows,0,rows,1,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0],
            Work::RegisterLogical { .. } => [0,0,0,0,0,1,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0],
            Work::BeginGeneration { .. } => [1,1,1,0,0,0,1,1,1,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0],
            Work::FinishGeneration { publish:true, .. } => [0,0,0,0,0,0,0,0,0,1,1,0,0,0,0,0,0,0,0,0,0,0,0,0,0],
            Work::FinishGeneration { publish:false, .. } => [0,0,0,0,0,0,0,0,0,1,0,1,0,0,0,0,0,0,0,0,0,0,0,0,0],
            Work::BeginJournalGeneration { .. } => [1,1,1,0,0,0,1,1,1,0,0,0,1,0,0,0,0,0,0,0,0,0,0,0,0],
            Work::FinishJournalGeneration { rows,publish:true,.. } => [0,0,0,0,0,0,0,0,0,1,1,0,0,rows,rows,1,0,0,0,0,0,0,0,0,0],
            Work::FinishJournalGeneration { publish:false,.. } => [0,0,0,0,0,0,0,0,0,1,0,1,0,0,0,0,0,0,0,0,0,0,0,0,0],
            Work::ApplyPublishedJournal { rows,.. } => [0,0,0,0,0,0,0,0,0,0,0,0,0,rows,rows,1,1,0,0,0,0,0,0,0,0],
            Work::DeferPublishedJournal { .. } => [0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,0,0,0,0,0,0,0],
            Work::ReclaimGeneration {rows} => [0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,rows,rows,1,1,1,0,0],
            Work::FinishObserved { .. } => [0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,1],
            _ => [0; 25],
        };
        let mut expanded_left = work.payload().map_or(0, |(_, bytes)| bytes * 2);
        // Quote/hex expansion is <=2x payload. The rest is the exact static SQL
        // plus bounded scalar serialization/record overhead for these parameters.
        for (count, sql) in calls.iter().zip(MUTATIONS) {
            expanded_left = expanded_left.checked_add(count.checked_mul(sql.len() as u64 + 256).ok_or("compact SQL budget overflow")?).ok_or("compact SQL budget overflow")?;
        }
        if let Some(q)=&selection {expanded_left=expanded_left.checked_add(q.sql_bytes()?).ok_or("selection SQL budget overflow")?;}
        if let Work::TransferSelection{sets}=work{expanded_left=expanded_left.checked_add(sets*1024).ok_or("transfer SQL overflow")?;}
        state.next = state.next.checked_add(1).ok_or("compact scope ID overflow")?;
        let id = state.next;
        state.startup_issued |= startup;
        state.scope = Some(Scope { id, owner: std::thread::current().id(), work, began: false, admitted: false,
            settings: false, temp: false, schema: false, calls, selection, expanded_left,
            transfer_left:if let Work::TransferSelection{sets}=work{sets}else{0},
            reclaim_rows_left: if let Work::ReclaimGeneration{rows}=work{rows}else{0},
            checkpoint_prepared: false, checkpoint_used: false, context: Context::Read });
        Ok(WorkScope { policy: self.clone(), id, _thread: PhantomData })
    }

    pub(crate) fn footprint(&self) -> Result<u64, String> {
        [self.path.clone(), side(&self.path, "-wal"), side(&self.path, "-shm"), side(&self.path, "-journal")]
            .iter().try_fold(0_u64, |total, p| total.checked_add(length(p)?).ok_or_else(|| "compact footprint overflow".into()))
    }

    fn preflight(&self, request: &WriteRequest<'_>, work: Work) -> Result<(), String> {
        let s = &request.state;
        if !(512..=65536).contains(&s.page_size) || !s.page_size.is_power_of_two() || s.freelist_count > s.page_count {
            return Err("invalid compact SQLite page state".into());
        }
        let logical = s.page_count.checked_mul(s.page_size).ok_or("compact logical size overflow")?;
        let current = self.footprint()?;
        if self.limits.capacity.exceeds(current) || self.limits.capacity.exceeds(logical) {
            return Err("compact file budget exceeded".into());
        }
        // Startup can transition DELETE -> WAL. Budget the WAL destination even
        // before the transition; also retain a bounded rollback/header allowance.
        let db = space::DbState { page_size: s.page_size, pages: s.page_count, freelist: s.freelist_count,
            main_file_bytes: length(&self.path)?, wal_file_bytes: length(&side(&self.path, "-wal"))?,
            shm_file_bytes: length(&side(&self.path, "-shm"))?, journal_file_bytes: length(&side(&self.path, "-journal"))?, journal: Journal::Wal };
        let (rows, mut new_bytes, mut old_bytes, trees) = work.allocation_payload()?;
        let mut selection_pages=0;
        let mut auxiliary=0;
        if let Some(b)=work.selection(){
            let q=SelectionQuota::new(b)?;
            let (new,old,touches)=q.payload()?;
            new_bytes=new_bytes.checked_add(new).ok_or("selection payload overflow")?;
            old_bytes=old_bytes.checked_add(old).ok_or("selection payload overflow")?;
            let height=u64::from(64-db.pages.max(1).leading_zeros())+2;
            // Narrow ID tables: count existing UNIQUE pages at most once, rather
            // than charging full Entry payload or one whole path per member.
            // New payload includes both member indexes; half-page utilization,
            // explicit split/path slack, WAL passes and actual VFS checks remain.
            selection_pages=db.pages.min(touches.checked_mul(height).and_then(|n|n.checked_mul(8)).ok_or("selection page estimate overflow")?)
                .checked_add((b.max_sets as u64).checked_mul(height).and_then(|n|n.checked_mul(32)).ok_or("selection split estimate overflow")?).ok_or("selection page estimate overflow")?;
            auxiliary=b.max_aux_bytes;
        }
        let estimate = space::estimate(db, space::Batch { rows, encoded_new_bytes: new_bytes, encoded_old_bytes: old_bytes,
            index_trees: trees, btree_height: u64::from(64 - db.pages.max(1).leading_zeros()) + 2,
            overflow_pages: selection_pages, fts_extra_pages: 0, wal_passes: 2 }).map_err(err)?;
        let mut files = space::db_allocations(&self.path, Kind::Main, estimate, Journal::Wal);
        if matches!(work, Work::Initialize | Work::Reopen) {
            files.push(Allocation { path: side(&self.path, "-journal"), kind: Kind::Rollback, additional_peak: UNIT });
        }
        let peak = files.iter().try_fold(current, |n, a| n.checked_add(a.additional_peak).ok_or("compact file estimate overflow"))?;
        if self.limits.capacity.exceeds(peak) { return Err("compact file estimate exceeds budget".into()); }
        let temp_bytes = estimate.dirty_pages.checked_mul(s.page_size).and_then(|n| n.checked_add(UNIT)).and_then(|n|n.checked_add(auxiliary)).ok_or("compact TEMP estimate overflow")?;
        let mut sampler = self.sampler.clone();
        if sampler.bind(&self.path).map_err(err)? != self.binding { return Err("compact allocation binding changed before work".into()); }
        let plan = space::plan(&mut sampler, files, TempPlan::Verified(vec![Allocation { path: self.temp.clone(), kind: Kind::Temp, additional_peak: temp_bytes }]), FLOOR).map_err(err)?;
        plan.revalidate_and_sample(&mut sampler).map_err(err)
    }

    fn context(&self) -> Option<Context> {
        self.state.lock().ok()?.scope.as_ref().filter(|s| s.owner == std::thread::current().id()).map(|s| s.context)
    }

    fn authorize_action(&self, ctx: AuthContext<'_>) -> Auth {
        let context = self.context();
        // The fixed schema has no views/triggers. Existing-file validation must
        // not allow a compatible-looking trigger to broaden one planned write.
        // Read-only recursive CTEs can also report an accessor; their base-table
        // whitelist and prohibition on every mutation still apply below.
        if ctx.accessor.is_some_and(|name| context!=Some(Context::Read) && !(context==Some(Context::SelectionMembers)&&matches!(name,"binding"|"old_tree"|"old_complete"|"old_files"|"candidates"|"paths"|"matched"|"ranked"|"chosen"|"action_new"|"action_old")))
            || ctx.database_name.is_some_and(|db| db != "main" && db != "temp") { return Auth::Deny; }
        if ctx.accessor.is_some() && matches!(ctx.action,A::Insert{..}|A::Update{..}|A::Delete{..}) {return Auth::Deny;}
        let main = ctx.database_name == Some("main");
        let temp = ctx.database_name == Some("temp");
        let schema_table = |t: &str| matches!(t, "sqlite_master" | "sqlite_schema" | "sqlite_temp_master" | "sqlite_temp_schema");
        let known_main = |t: &str| matches!(t, "store_identity" | "roots" | "objects" | "locations" | "durable_format" | "logical_roots" | "generations" | "generation_journal" | "selection_sets" | "selection_roots" | "selection_members" | "sqlite_master" | "sqlite_schema");
        let allowed = match ctx.action {
            A::Read { table_name, column_name } => (main && known_main(table_name))
                || (temp && (table_name == "gc" || schema_table(table_name)))
                // SQLite count(*) emits a table-level read with empty column
                // and no database name. No attached schemas are admitted.
                || (matches!(context,Some(Context::Read|Context::SelectionMembers)) && ctx.database_name.is_none() && column_name.is_empty() && known_main(table_name)),
            A::Select | A::Recursive => context.is_some(),
            A::Function { function_name } => match function_name.to_ascii_lowercase().as_str() {
                "length" | "typeof" | "coalesce" | "sum" | "count" | "max" | "min" => context.is_some(),
                "cq_match" | "cq_join" | "cq_path" | "cq_blocks_any" | "cq_key" | "cq_lower" | "cq_number" | "cq_located_match" | "cq_optional_number" | "cq_sort_text" | "cq_rank" => matches!(context,Some(Context::Read|Context::SelectionMembers)),
                "cq_selected" => context==Some(Context::SelectionMembers)||context==Some(Context::Read),
                "row_number" => matches!(context,Some(Context::Read|Context::SelectionMembers)),
                "randomblob" => matches!(context,Some(Context::MainSchema|Context::SelectionOwner|Context::SelectionSet)),
                _ => false,
            },
            A::Pragma { pragma_name, pragma_value } => pragma_allowed(pragma_name, pragma_value, context),
            A::Insert{table_name} if matches!(context,Some(Context::SelectionSet|Context::SelectionRef|Context::SelectionMembers))=> main && match context {
                Some(Context::SelectionSet)=>table_name=="selection_sets",
                Some(Context::SelectionRef)=>table_name=="selection_roots",
                Some(Context::SelectionMembers)=>table_name=="selection_members",_=>false},
            A::Update{table_name,column_name} if matches!(context,Some(Context::SelectionActivate|Context::SelectionCount|Context::SelectionTransfer))=> main&&table_name=="selection_sets"&&match context{Some(Context::SelectionTransfer)=>matches!(column_name,"owner"|"revision"),Some(Context::SelectionActivate)=>column_name=="active",Some(Context::SelectionCount)=>column_name=="count",_=>false},
            A::Insert { table_name } if context==Some(Context::JournalBinding) => main&&table_name=="generation_journal",
            A::Update { table_name,column_name } if matches!(context,Some(Context::JournalMetadata|Context::JournalProvenance|Context::JournalCursor|Context::JournalSeal|Context::JournalDefer)) => main&&match context {
                Some(Context::JournalMetadata) => table_name=="objects"&&matches!(column_name,"size"|"modified"|"created"|"accessed"|"attributes"),
                Some(Context::JournalProvenance) => table_name=="locations"&&matches!(column_name,"verification"|"failure"),
                Some(Context::JournalCursor) => table_name=="roots"&&matches!(column_name,"usn"|"revision"),
                Some(Context::JournalSeal) => table_name=="generations"&&column_name=="sealed_revision",
                Some(Context::JournalDefer) => table_name=="logical_roots"&&matches!(column_name,"state"|"failure"|"issues"|"state_revision"),
                _ => false,
            },
            A::Update { table_name,column_name } if matches!(context,Some(Context::ObservedFinish|Context::ObservedPointer)) => main && match context {
                Some(Context::ObservedFinish)=>table_name=="generations"&&matches!(column_name,"state"|"failure"|"sealed_revision"|"observed_issues"),
                Some(Context::ObservedPointer)=>table_name=="logical_roots"&&matches!(column_name,"active_root"|"observed_root"|"observation_revision"|"state"|"failure"|"issues"|"state_revision"),
                _=>false,
            },
            A::Insert { table_name } | A::Update { table_name, .. } => match context {
                Some(Context::MainSchema) => main && (schema_table(table_name) || matches!(table_name,"store_identity" | "durable_format")),
                Some(Context::TempSchema) => temp && schema_table(table_name),
                Some(Context::Root | Context::Revision) => main && table_name == "roots",
                Some(Context::Object) => main && table_name == "objects",
                Some(Context::RootLocation | Context::Location) => main && table_name == "locations",
                Some(Context::Logical) => main && table_name == "logical_roots",
                Some(Context::Generation) => main && table_name == "generations",
                _ => false,
            },
            A::Delete {table_name} => main && match context {
                Some(Context::SelectionDeleteMembers)=>table_name=="selection_members",
                Some(Context::SelectionDeleteRefs)=>table_name=="selection_roots",
                Some(Context::SelectionDeleteSet)=>table_name=="selection_sets",
                Some(Context::ReclaimLocation)=>table_name=="locations",
                Some(Context::ReclaimObject)=>table_name=="objects",
                Some(Context::ReclaimJournal)=>table_name=="generation_journal",
                Some(Context::ReclaimGeneration)=>table_name=="generations",
                Some(Context::ReclaimRoot)=>table_name=="roots",
                _=>false,
            },
            A::CreateTable { table_name } => context == Some(Context::MainSchema) && main && matches!(table_name, "store_identity" | "roots" | "objects" | "locations" | "durable_format" | "logical_roots" | "generations" | "generation_journal" | "selection_sets" | "selection_roots" | "selection_members"),
            A::CreateTempTable { table_name } => context == Some(Context::TempSchema) && temp && table_name == "gc",
            A::CreateIndex { index_name, table_name } => context == Some(Context::MainSchema) && main && matches!((table_name, index_name),
                ("store_identity", "sqlite_autoindex_store_identity_1") | ("objects", "sqlite_autoindex_objects_1" | "sqlite_autoindex_objects_2") |
                ("locations", "sqlite_autoindex_locations_1" | "sqlite_autoindex_locations_2" | "location_object") | ("generations","sqlite_autoindex_generations_1") |
                ("selection_sets","sqlite_autoindex_selection_sets_1"|"sqlite_autoindex_selection_sets_2"|"selection_generation") |
                ("selection_roots","sqlite_autoindex_selection_roots_1"|"selection_root_generation") |
                ("selection_members","sqlite_autoindex_selection_members_1"|"selection_location")),
            A::Reindex { index_name } => context == Some(Context::MainSchema) && main && matches!(index_name,
                "sqlite_autoindex_store_identity_1" | "sqlite_autoindex_objects_1" | "sqlite_autoindex_objects_2" |
                "sqlite_autoindex_locations_1" | "sqlite_autoindex_locations_2" | "location_object" | "sqlite_autoindex_generations_1" | "sqlite_autoindex_selection_sets_1" | "sqlite_autoindex_selection_sets_2" | "selection_generation" | "sqlite_autoindex_selection_roots_1" | "selection_root_generation" | "sqlite_autoindex_selection_members_1" | "selection_location"),
            // No triggers, views, attached schemas, deletes, raw TX controls,
            // savepoints, virtual tables or application-defined configuration.
            _ => false,
        };
        if allowed { Auth::Allow } else {
            #[cfg(test)] eprintln!("COMPACT_AUTH_DENY context={context:?} action={:?} database={:?} accessor={:?}",ctx.action,ctx.database_name,ctx.accessor);
            Auth::Deny
        }
    }
}

fn pragma_allowed(name: &str, value: Option<&str>, context: Option<Context>) -> bool {
    let name = name.to_ascii_lowercase();
    if value.is_none() {
        // Required even without a work lease: guarded_sql snapshots these six
        // constant pragmas before calling Admission::before.
        return matches!(name.as_str(), "page_count" | "page_size" | "freelist_count" | "max_page_count" | "journal_mode")
            || context.is_some() && matches!(name.as_str(), "application_id" | "user_version" | "quick_check" | "foreign_key_check" | "foreign_keys" | "synchronous" | "busy_timeout" | "cache_size" | "temp_store");
    }
    let value = value.unwrap().to_ascii_lowercase();
    match context {
        Some(Context::Settings) => matches!((name.as_str(), value.as_str()), ("foreign_keys", "on") | ("journal_mode", "wal") | ("synchronous", "full") | ("busy_timeout", "1000") | ("cache_size", "-8192") | ("temp_store", "file")),
        Some(Context::MainSchema) => matches!((name.as_str(), value.as_str()), ("application_id", "1179472723") | ("user_version", "6")),
        Some(Context::Checkpoint) => name == "wal_checkpoint" && value == "truncate",
        Some(Context::Read) => matches!(name.as_str(), "table_info" | "table_xinfo" | "foreign_key_list" | "index_list") && matches!(value.as_str(), "store_identity" | "roots" | "objects" | "locations" | "durable_format" | "logical_roots" | "generations" | "generation_journal" | "selection_sets" | "selection_roots" | "selection_members"),
        _ => false,
    }
}

fn read_pragma(sql: &str) -> bool {
    let compact = sql.trim().trim_end_matches(';').trim().to_ascii_lowercase();
    let Some(body) = compact.strip_prefix("pragma ") else { return false; };
    let body = body.strip_prefix("main.").unwrap_or(body);
    if let Some((name, table)) = body.split_once('(') {
        return table.strip_suffix(')').is_some_and(|table| pragma_allowed(name, Some(table), Some(Context::Read)));
    }
    pragma_allowed(body, None, Some(Context::Read))
}

impl Admission for CompactPolicy {
    fn automatic_growth_ready(&self) -> bool { self.native_capacity }
    fn authorize(&self, ctx: AuthContext<'_>) -> Auth { self.authorize_action(ctx) }
    fn before_open(&self, path: &Path, vfs: Option<&str>) -> Result<(), String> {
        if path != self.path || vfs != Some(self.vfs.as_str()) || path.canonicalize().map_err(|e| e.to_string())? != self.path {
            return Err("wrong compact allocation path/VFS".into());
        }
        let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if !meta.is_file() || meta.file_type().is_symlink() { return Err("compact path is no longer an ordinary file".into()); }
        match self.mode {
            OpenMode::ReservedEmpty => {
                if meta.len() != 0 { return Err("reserved compact file must be empty".into()); }
                sidecars_absent(path)?;
            }
            OpenMode::Existing => {
                if meta.len() == 0 { return Err("existing compact file must not be empty".into()); }
                sidecars_absent(path)?;
            }
            OpenMode::Recovery => {
                if meta.len() == 0 { return Err("recovery compact file must not be empty".into()); }
                self.recovery.as_ref().ok_or("recovery ownership proof missing")?.verify_before_open(path)?;
            }
        }
        if self.limits.capacity.exceeds(self.footprint()?) { return Err("compact open exceeds file budget".into()); }
        let mut sampler = self.sampler.clone();
        let binding = sampler.bind(path).map_err(err)?;
        if binding != self.binding { return Err("compact sampler path/volume binding changed".into()); }
        let floor = if self.mode == OpenMode::ReservedEmpty { FLOOR } else { RECOVERY_FLOOR };
        if sampler.available(&binding.volume).map_err(err)? < floor + UNIT { return Err("insufficient compact open/recovery headroom".into()); }
        Ok(())
    }

    fn before(&self, r: &WriteRequest<'_>) -> Result<(), String> {
        if r.database != Some(self.path.as_path()) { return Err("compact connection path changed".into()); }
        let mut state = self.state.lock().map_err(|_| "compact work state poisoned")?;
        let scope = state.scope.as_mut().filter(|s| s.owner == std::thread::current().id()).ok_or("compact SQL requires its current-thread work lease")?;
        scope.context = Context::Read;
        if r.kind == OperationKind::Begin {
            if r.transaction_active || scope.began || !matches!(r.sql, "BEGIN DEFERRED" | "BEGIN IMMEDIATE") {
                return Err("compact work permits exactly one fresh controlled transaction".into());
            }
            match scope.work {
                Work::Selection{budget} if budget==SelectionBudget::none() && r.sql=="BEGIN DEFERRED"=>{},
                Work::Read if r.sql == "BEGIN DEFERRED" => {},
                Work::Initialize if scope.settings && scope.temp && r.sql == "BEGIN IMMEDIATE" && r.state.journal_mode.eq_ignore_ascii_case("wal") => self.preflight(r, scope.work)?,
                Work::CreateRoot { .. } | Work::Append { .. } | Work::RegisterLogical { .. }
                    | Work::BeginGeneration { .. } | Work::AppendGeneration { .. } | Work::FinishGeneration { .. }
                    | Work::BeginJournalGeneration { .. } | Work::FinishJournalGeneration { .. } | Work::ApplyPublishedJournal { .. }
                    | Work::FinishObserved { .. } | Work::DeferPublishedJournal { .. } | Work::ReclaimGeneration { .. }
                    | Work::Selection{..}|Work::FinishGenerationSelection{..}|Work::FinishObservedSelection{..}
                    |Work::FinishJournalGenerationSelection{..}|Work::ApplyPublishedJournalSelection{..}|Work::TransferSelection{..} => {
                    if r.sql != "BEGIN IMMEDIATE" || !r.state.journal_mode.eq_ignore_ascii_case("wal") { return Err("compact mutations require IMMEDIATE transaction and WAL".into()); }
                    self.preflight(r, scope.work)?;
                }
                _ => return Err("transaction kind does not match compact work".into()),
            }
            scope.began = true;
            scope.admitted = scope.work != Work::Read;
            return Ok(());
        }
        if r.kind == OperationKind::Script {
            match (scope.work, r.sql) {
                (Work::Initialize | Work::Reopen, SETTINGS) if !r.transaction_active && !scope.settings => {
                    self.preflight(r, scope.work)?; scope.settings = true; scope.context = Context::Settings;
                }
                (Work::Initialize | Work::Reopen, TEMP_SCHEMA) if !r.transaction_active && scope.settings && !scope.temp => {
                    self.preflight(r, scope.work)?; scope.temp = true; scope.context = Context::TempSchema;
                }
                (Work::Initialize, SCHEMA) if r.transaction_active && scope.began && scope.admitted && !scope.schema => {
                    scope.schema = true; scope.context = Context::MainSchema;
                }
                _ => return Err("unregistered, repeated or out-of-order compact script".into()),
            }
            return Ok(());
        }
        if r.sql == CHECKPOINT {
            if scope.work != Work::Checkpoint || r.transaction_active || scope.checkpoint_used { return Err("checkpoint requires its unused compact lease outside a transaction".into()); }
            if !r.state.journal_mode.eq_ignore_ascii_case("wal") { return Err("compact checkpoint requires WAL".into()); }
            self.preflight(r, scope.work)?;
            match r.kind {
                OperationKind::Prepare if !scope.checkpoint_prepared => scope.checkpoint_prepared = true,
                OperationKind::Configuration if scope.checkpoint_prepared => scope.checkpoint_used = true,
                _ => return Err("invalid compact checkpoint sequence".into()),
            }
            scope.context = Context::Checkpoint;
            return Ok(());
        }
        if r.sql==selection::UPDATE_OWNER {
            if !r.transaction_active||!scope.began||!scope.admitted||scope.transfer_left==0||!r.state.journal_mode.eq_ignore_ascii_case("wal"){return Err("unplanned selection transfer".into());}
            match r.kind{OperationKind::Prepare=>{},OperationKind::Statement if r.readonly==Some(false)=>{
                let bytes=r.expanded_sql.ok_or("transfer requires bound SQL")?.len() as u64;
                scope.expanded_left=scope.expanded_left.checked_sub(bytes).ok_or("transfer SQL budget exhausted")?;scope.transfer_left-=1;
            },_=>return Err("invalid selection transfer operation".into())}
            scope.context=Context::SelectionTransfer;return Ok(());
        }
        if r.sql==selection::NEW_OWNER {
            let q=scope.selection.as_mut().ok_or("selection owner requires exact selection work")?;
            if !matches!(scope.work,Work::Selection{budget} if budget==SelectionBudget::none())||!scope.began||!r.transaction_active||q.owner==0 {return Err("unplanned selection owner nonce".into());}
            match r.kind{OperationKind::Prepare=>{},OperationKind::Statement if r.readonly==Some(true)=>q.owner-=1,_=>return Err("invalid selection nonce operation".into())}
            scope.context=Context::SelectionOwner;return Ok(());
        }
        if let Some((index,context))=selection_mutation(r.sql){
            if !r.transaction_active||!scope.began||!scope.admitted||!r.state.journal_mode.eq_ignore_ascii_case("wal"){return Err("selection mutation outside admitted transaction".into());}
            let q=scope.selection.as_mut().ok_or("selection SQL in foreign work")?;
            q.check(index)?;
            match r.kind {
                OperationKind::Prepare=>{},
                OperationKind::Statement if r.readonly==Some(false)=>{
                    let expanded=r.expanded_sql.ok_or("selection mutation requires expanded SQL")?;
                    let charge=match index {2|4|7=>selection_limit(expanded)?,_=>1};
                    #[cfg(test)]
                    if index==1{test_reclaim_delete(&self.path,101)?;}
                    q.consume(index,charge)?;
                    scope.expanded_left=scope.expanded_left.checked_sub(expanded.len() as u64).ok_or("selection expanded SQL budget exhausted")?;
                },_=>return Err("invalid selection mutation operation".into()),
            }
            scope.context=context;return Ok(());
        }
        let mutation = match r.sql {
            ROOT_INSERT => Some((0, Context::Root)), OBJECT_UPSERT => Some((1, Context::Object)),
            ROOT_LOCATION_INSERT => Some((2, Context::RootLocation)), LOCATION_UPSERT => Some((3, Context::Location)),
            REVISION_UPDATE => Some((4, Context::Revision)),
            REGISTER_NAMESPACE => Some((5, Context::Logical)),
            INSERT_GENERATION => Some((6, Context::Generation)),
            ACTIVATE_GENERATION => Some((7, Context::Logical)),
            SUPERSEDE_GENERATION => Some((8, Context::Generation)),
            FINISH_GENERATION => Some((9, Context::Generation)),
            PUBLISH_GENERATION => Some((10, Context::Logical)),
            DEFER_GENERATION => Some((11, Context::Logical)),
            INSERT_JOURNAL_BINDING => Some((12,Context::JournalBinding)),
            UPDATE_JOURNAL_METADATA => Some((13,Context::JournalMetadata)),
            UPDATE_JOURNAL_PROVENANCE => Some((14,Context::JournalProvenance)),
            ADVANCE_JOURNAL_CURSOR => Some((15,Context::JournalCursor)),
            SEAL_JOURNAL_REVISION => Some((16,Context::JournalSeal)),
            DEFER_PUBLISHED_JOURNAL => Some((17,Context::JournalDefer)),
            DELETE_LOCATION=>Some((18,Context::ReclaimLocation)),DELETE_OBJECT=>Some((19,Context::ReclaimObject)),
            DELETE_JOURNAL=>Some((20,Context::ReclaimJournal)),DELETE_GENERATION=>Some((21,Context::ReclaimGeneration)),DELETE_ROOT=>Some((22,Context::ReclaimRoot)),
            FINISH_OBSERVED=>Some((23,Context::ObservedFinish)),OBSERVE_GENERATION=>Some((24,Context::ObservedPointer)), _ => None,
        };
        if let Some((index, context)) = mutation {
            if !r.transaction_active || !scope.began || !scope.admitted || scope.calls[index] == 0 || matches!(index,18|19) && scope.reclaim_rows_left==0 || !r.state.journal_mode.eq_ignore_ascii_case("wal") {
                return Err("unplanned or exhausted compact mutation".into());
            }
            match r.kind {
                OperationKind::Prepare => {},
                OperationKind::Statement if r.readonly == Some(false) => {
                    let bytes = r.expanded_sql.ok_or("compact mutation requires bound expanded SQL")?.len() as u64;
                    scope.expanded_left = scope.expanded_left.checked_sub(bytes).ok_or("compact encoded input budget exceeded")?;
                    #[cfg(test)]
                    if matches!(index,18|21) {test_reclaim_delete(&self.path,index)?;}
                    scope.calls[index] -= 1;
                    if matches!(index,18|19){scope.reclaim_rows_left-=1;}
                    // Aggregate estimate was sampled under this transaction's
                    // shared gate. Every actual growth remains VFS-checked.
                }
                _ => return Err("unexpected compact mutation operation kind".into()),
            }
            scope.context = context;
            return Ok(());
        }
        let first = r.sql.trim_start().split_whitespace().next().unwrap_or("").to_ascii_uppercase();
        if first == "PRAGMA" && read_pragma(r.sql) && matches!(r.kind, OperationKind::Prepare | OperationKind::Configuration) { return Ok(()); }
        if matches!(first.as_str(), "SELECT" | "WITH" | "EXPLAIN") {
            if r.kind == OperationKind::Prepare || r.kind == OperationKind::Statement && r.readonly == Some(true) { return Ok(()); }
        }
        Err("SQL is outside the compact schema/work contract".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct NoSample;
    impl Sampler for NoSample {
        fn bind(&mut self, _: &Path) -> Result<space::Binding, space::Error> { Err(space::Error::Invalid("test must not sample")) }
        fn available(&mut self, _: &space::Volume) -> Result<u64, space::Error> { Err(space::Error::Invalid("test must not sample")) }
    }
    fn policy(mode: OpenMode) -> Arc<CompactPolicy> {
        Arc::new(CompactPolicy {
            path: PathBuf::from("compact-policy-only.sqlite"),
            binding: space::Binding { canonical: PathBuf::from("compact-policy-only.sqlite"), volume: space::Volume("policy-only".into()) },
            vfs: "compact-policy-only".into(), temp: PathBuf::from("compact-policy-only-temp"),
            sampler: SharedSampler(Arc::new(Mutex::new(Box::new(NoSample)))), native_capacity: false, mode, recovery: None,
            limits: Limits { capacity:crate::capacity_runtime::compact::Capacity::Explicit(256 * 1024 * 1024), max_batch_bytes: MAX_BATCH_BYTES },
            state: Mutex::new(State { next: 0, startup_issued: false, scope: None }),
        })
    }
    fn request<'a>(policy: &'a CompactPolicy, sql: &'a str, expanded: Option<&'a str>, kind: OperationKind, active: bool, readonly: Option<bool>) -> WriteRequest<'a> {
        WriteRequest { database: Some(&policy.path), sql, expanded_sql: expanded, kind, transaction_active: active, readonly,
            state: crate::guarded_sql::DbState { page_count: 16, page_size: 4096, freelist_count: 0, max_page_count: 1024, journal_mode: "wal".into() } }
    }
    #[test]
    fn q3_query_functions_are_exactly_read_only_and_do_not_expand_mutations(){
        let p=policy(OpenMode::Existing);drop(p.scope_work(Work::Reopen).unwrap());
        for name in ["cq_located_match","cq_optional_number","cq_sort_text"]{
            assert_eq!(p.authorize_action(AuthContext{action:A::Function{function_name:name},database_name:None,accessor:None}),Auth::Deny);
        }
        let _read=p.scope_work(Work::Read).unwrap();
        for context in [Context::Read,Context::Settings,Context::MainSchema,Context::Object,Context::Location,Context::ObservedPointer,Context::Checkpoint]{
            p.state.lock().unwrap().scope.as_mut().unwrap().context=context;
            for name in ["cq_located_match","cq_optional_number","cq_sort_text"]{
                assert_eq!(p.authorize_action(AuthContext{action:A::Function{function_name:name},database_name:None,accessor:None}),if context==Context::Read{Auth::Allow}else{Auth::Deny});
            }
        }
        p.state.lock().unwrap().scope.as_mut().unwrap().context=Context::Read;
        for name in ["cq_located_match_extra","cq_sort_text_write","load_extension"]{assert_eq!(p.authorize_action(AuthContext{action:A::Function{function_name:name},database_name:None,accessor:None}),Auth::Deny);}
        for sql in MUTATIONS{assert!(p.before(&request(&p,sql,None,OperationKind::Prepare,true,None)).is_err());}
    }
    #[test]
    fn observed_finish_lease_grants_exactly_two_mutations_and_no_complete_or_journal_rights(){
        let p=policy(OpenMode::Existing);drop(p.scope_work(Work::Reopen).unwrap());
        assert!(p.scope_work(Work::FinishObserved{failure_bytes:MAX_FAILURE_BYTES+1}).is_err());
        let _lease=p.scope_work(Work::FinishObserved{failure_bytes:128}).unwrap();
        {let mut s=p.state.lock().unwrap();let scope=s.scope.as_mut().unwrap();scope.began=true;scope.admitted=true;}
        for sql in MUTATIONS{
            let admitted=p.before(&request(&p,sql,None,OperationKind::Prepare,true,None)).is_ok();
            assert_eq!(admitted,matches!(sql,FINISH_OBSERVED|OBSERVE_GENERATION),"{sql}");
        }
        for sql in [FINISH_OBSERVED,OBSERVE_GENERATION]{
            assert!(p.before(&request(&p,sql,Some(sql),OperationKind::Statement,true,Some(false))).is_ok());
            assert!(p.before(&request(&p,sql,Some(sql),OperationKind::Statement,true,Some(false))).is_err());
        }
        assert_eq!(Work::FinishObserved{failure_bytes:128}.allocation_payload().unwrap(),Work::FinishGeneration{publish:false,failure_bytes:128}.allocation_payload().unwrap());
    }
    #[test]
    fn observed_columns_are_narrow_and_old_leases_cannot_seal_partial(){
        let p=policy(OpenMode::Existing);drop(p.scope_work(Work::Reopen).unwrap());
        let lease=p.scope_work(Work::FinishGeneration{publish:false,failure_bytes:32}).unwrap();
        {let mut s=p.state.lock().unwrap();let scope=s.scope.as_mut().unwrap();scope.began=true;scope.admitted=true;}
        for sql in [FINISH_OBSERVED,OBSERVE_GENERATION]{assert!(p.before(&request(&p,sql,None,OperationKind::Prepare,true,None)).is_err());}drop(lease);
        let _lease=p.scope_work(Work::FinishObserved{failure_bytes:32}).unwrap();
        for (context,table,allowed,denied) in [(Context::ObservedFinish,"generations","observed_issues","logical_id"),(Context::ObservedPointer,"logical_roots","observed_root","published_root")]{
            p.state.lock().unwrap().scope.as_mut().unwrap().context=context;
            for (column,expected) in [(allowed,Auth::Allow),(denied,Auth::Deny)]{
                assert_eq!(p.authorize_action(AuthContext{action:A::Update{table_name:table,column_name:column},database_name:Some("main"),accessor:None}),expected);
                assert_eq!(p.authorize_action(AuthContext{action:A::Update{table_name:table,column_name:column},database_name:Some("main"),accessor:Some("trigger")}),Auth::Deny);
            }
        }
    }
    #[test]
    fn reclaim_is_bounded_exact_delete_only_and_not_available_to_append(){
        let p=policy(OpenMode::Existing);drop(p.scope_work(Work::Reopen).unwrap());
        assert!(p.scope_work(Work::ReclaimGeneration{rows:0}).is_err());
        assert!(p.scope_work(Work::ReclaimGeneration{rows:129}).is_err());
        let lease=p.scope_work(Work::ReclaimGeneration{rows:2}).unwrap();
        {let mut s=p.state.lock().unwrap();let scope=s.scope.as_mut().unwrap();scope.began=true;scope.admitted=true;}
        for sql in [DELETE_LOCATION,DELETE_OBJECT,DELETE_JOURNAL,DELETE_GENERATION,DELETE_ROOT]{
            assert!(p.before(&request(&p,sql,None,OperationKind::Prepare,true,None)).is_ok());
            assert!(p.before(&request(&p,sql,Some(sql),OperationKind::Statement,true,Some(false))).is_ok());
            if !matches!(sql,DELETE_LOCATION|DELETE_OBJECT){assert!(p.before(&request(&p,sql,Some(sql),OperationKind::Statement,true,Some(false))).is_err());}
        }
        assert!(p.before(&request(&p,DELETE_LOCATION,None,OperationKind::Prepare,true,None)).is_err());
        assert!(p.before(&request(&p,DELETE_OBJECT,None,OperationKind::Prepare,true,None)).is_err());
        for sql in [ROOT_INSERT,PUBLISH_GENERATION,ACTIVATE_GENERATION,"DELETE FROM locations","DELETE FROM logical_roots"]{
            assert!(p.before(&request(&p,sql,None,OperationKind::Prepare,true,None)).is_err());
        }
        drop(lease);
        let _lease=p.scope_work(Work::AppendGeneration{rows:1,encoded_bytes:256}).unwrap();
        {let mut s=p.state.lock().unwrap();let scope=s.scope.as_mut().unwrap();scope.began=true;scope.admitted=true;}
        assert!(p.before(&request(&p,DELETE_LOCATION,None,OperationKind::Prepare,true,None)).is_err());
    }
    #[test]
    fn reclaim_locations_and_objects_exhaust_one_shared_row_budget(){
        for sequence in [vec![DELETE_LOCATION,DELETE_OBJECT],vec![DELETE_OBJECT,DELETE_LOCATION],vec![DELETE_LOCATION,DELETE_LOCATION],vec![DELETE_OBJECT,DELETE_OBJECT]]{
            let p=policy(OpenMode::Existing);drop(p.scope_work(Work::Reopen).unwrap());let _lease=p.scope_work(Work::ReclaimGeneration{rows:2}).unwrap();
            {let mut state=p.state.lock().unwrap();let scope=state.scope.as_mut().unwrap();scope.began=true;scope.admitted=true;}
            // Both statements can be prepared before any consumption. An already
            // prepared statement must still be refused after the shared budget ends.
            for sql in [DELETE_LOCATION,DELETE_OBJECT]{assert!(p.before(&request(&p,sql,None,OperationKind::Prepare,true,None)).is_ok());}
            for sql in sequence {
                assert!(p.before(&request(&p,sql,None,OperationKind::Prepare,true,None)).is_ok());
                assert!(p.before(&request(&p,sql,Some(sql),OperationKind::Statement,true,Some(false))).is_ok());
            }
            for sql in [DELETE_LOCATION,DELETE_OBJECT]{
                assert!(p.before(&request(&p,sql,None,OperationKind::Prepare,true,None)).is_err());
                assert!(p.before(&request(&p,sql,Some(sql),OperationKind::Statement,true,Some(false))).is_err());
            }
            assert_eq!(p.state.lock().unwrap().scope.as_ref().unwrap().reclaim_rows_left,0);
            for sql in [DELETE_JOURNAL,DELETE_GENERATION,DELETE_ROOT]{
                assert!(p.before(&request(&p,sql,Some(sql),OperationKind::Statement,true,Some(false))).is_ok());
                assert!(p.before(&request(&p,sql,Some(sql),OperationKind::Statement,true,Some(false))).is_err());
            }
        }
    }
    #[test]
    fn reclaim_authorizer_restricts_each_delete_context_and_denies_triggers(){
        let p=policy(OpenMode::Existing);drop(p.scope_work(Work::Reopen).unwrap());let _lease=p.scope_work(Work::ReclaimGeneration{rows:1}).unwrap();
        for (context,table) in [(Context::ReclaimLocation,"locations"),(Context::ReclaimObject,"objects"),(Context::ReclaimJournal,"generation_journal"),(Context::ReclaimGeneration,"generations"),(Context::ReclaimRoot,"roots")]{
            p.state.lock().unwrap().scope.as_mut().unwrap().context=context;
            for candidate in ["locations","objects","generation_journal","generations","roots","logical_roots"]{
                assert_eq!(p.authorize(AuthContext{action:A::Delete{table_name:candidate},database_name:Some("main"),accessor:None}),if candidate==table{Auth::Allow}else{Auth::Deny});
            }
            assert_eq!(p.authorize(AuthContext{action:A::Delete{table_name:table},database_name:Some("main"),accessor:Some("unexpected_trigger")}),Auth::Deny);
            assert_eq!(p.authorize(AuthContext{action:A::Delete{table_name:table},database_name:Some("temp"),accessor:None}),Auth::Deny);
        }
    }
    #[test]
    fn sqlite_count_table_read_is_narrow_and_requires_read_context() {
        let p=policy(OpenMode::Existing);
        let action=|table_name,column_name,database_name| AuthContext{action:A::Read{table_name,column_name},database_name,accessor:None};
        assert_eq!(p.authorize(action("roots","",None)),Auth::Deny);
        let lease=p.scope_work(Work::Read).unwrap();
        for table in ["sqlite_schema","store_identity","roots","objects","locations"] {
            assert_eq!(p.authorize(action(table,"",None)),Auth::Allow);
        }
        for ctx in [action("foreign","",None),action("roots","id",None),action("roots","",Some("foreign"))] {
            assert_eq!(p.authorize(ctx),Auth::Deny);
        }
        drop(lease);
        let _startup=p.scope_work(Work::Reopen).unwrap();
        p.state.lock().unwrap().scope.as_mut().unwrap().context=Context::Settings;
        assert_eq!(p.authorize(action("roots","",None)),Auth::Deny);
    }
    #[test]
    fn read_configuration_is_closed_and_compact_specific() {
        for sql in ["PRAGMA application_id", "PRAGMA main.page_count", "PRAGMA table_info(locations)", "PRAGMA quick_check", "PRAGMA foreign_key_check"] { assert!(read_pragma(sql), "{sql}"); }
        for sql in ["PRAGMA user_version=2", "PRAGMA wal_checkpoint(TRUNCATE)", "PRAGMA table_info(entry)", "PRAGMA writable_schema=ON", "PRAGMA temp_store_directory='C:/tmp'", "PRAGMA page_size(4096)", "PRAGMA quick_check; DELETE FROM roots"] { assert!(!read_pragma(sql), "{sql}"); }
        assert!(!pragma_allowed("journal_mode", Some("wal"), Some(Context::Read)));
        assert!(!pragma_allowed("synchronous", Some("normal"), Some(Context::Settings)));
        assert!(!pragma_allowed("application_id", Some("1179472723"), Some(Context::Settings)));
        assert!(pragma_allowed("application_id", Some("1179472723"), Some(Context::MainSchema)));
    }
    #[test]
    fn limits_and_exact_compact_mutations_stay_bounded() {
        assert!(Limits { capacity:crate::capacity_runtime::compact::Capacity::Explicit(0), max_batch_bytes: 1 }.validate().is_err());
        assert!(Limits { capacity:crate::capacity_runtime::compact::Capacity::Explicit(1), max_batch_bytes: MAX_BATCH_BYTES + 1 }.validate().is_err());
        assert_ne!(REVISION_UPDATE, "UPDATE roots SET usn=?,revision=revision+1 WHERE id=?");
        assert!(![ROOT_INSERT, ROOT_LOCATION_INSERT, OBJECT_UPSERT, LOCATION_UPSERT, REVISION_UPDATE].iter().any(|sql| sql.starts_with("DELETE")));
    }
    #[test]
    fn work_leases_reject_nesting_wrong_startup_and_stale_transactions() {
        let p = policy(OpenMode::ReservedEmpty);
        assert!(p.scope_work(Work::Reopen).is_err());
        let initial = p.scope_work(Work::Initialize).unwrap();
        assert!(p.scope_work(Work::Read).is_err());
        drop(initial);
        assert!(p.scope_work(Work::Initialize).is_err());
        for work in [Work::Append { rows: 0, encoded_bytes: 1 }, Work::Append { rows: MAX_ROWS + 1, encoded_bytes: 1 }, Work::Append { rows: 1, encoded_bytes: MAX_BATCH_BYTES + 1 }] {
            assert!(p.scope_work(work).is_err());
        }
        let lease = p.scope_work(Work::Read).unwrap();
        assert!(p.before(&request(&p, "BEGIN DEFERRED", None, OperationKind::Begin, false, None)).is_ok());
        assert!(p.before(&request(&p, "BEGIN DEFERRED", None, OperationKind::Begin, false, None)).is_err());
        drop(lease);
        assert!(p.before(&request(&p, "SELECT count(*) FROM roots", None, OperationKind::Prepare, false, None)).is_err());
        let lease = p.scope_work(Work::Append { rows: 1, encoded_bytes: 256 }).unwrap();
        // A new scope cannot inherit the prior lease's BEGIN or preflight marker.
        assert!(p.before(&request(&p, OBJECT_UPSERT, Some(OBJECT_UPSERT), OperationKind::Statement, true, Some(false))).is_err());
        drop(lease);
    }
    #[test]
    fn reads_refuse_mutations_scripts_attach_and_raw_controls() {
        let p = policy(OpenMode::Existing);
        let _lease = p.scope_work(Work::Read).unwrap();
        assert!(p.before(&request(&p, "SELECT id FROM locations", None, OperationKind::Prepare, false, None)).is_ok());
        for (sql, kind) in [(SETTINGS, OperationKind::Script), (SCHEMA, OperationKind::Script), (TEMP_SCHEMA, OperationKind::Script),
            ("CREATE TABLE arbitrary(x)", OperationKind::Script), ("ATTACH DATABASE ?1 AS source", OperationKind::Configuration),
            ("COMMIT", OperationKind::Prepare), ("BEGIN", OperationKind::Prepare), (CHECKPOINT, OperationKind::Prepare),
            (ROOT_INSERT, OperationKind::Prepare), ("DELETE FROM objects", OperationKind::Prepare),
            ("PRAGMA journal_mode=DELETE", OperationKind::Prepare)] {
            assert!(p.before(&request(&p, sql, None, kind, false, None)).is_err(), "{sql}");
        }
    }
    #[test]
    fn append_consumes_only_its_exact_mutation_counts_and_bytes() {
        let p = policy(OpenMode::Existing);
        drop(p.scope_work(Work::Reopen).unwrap());
        let _lease = p.scope_work(Work::Append { rows: 1, encoded_bytes: 256 }).unwrap();
        // Admission wiring only: real transaction/VFS preflight belongs to the
        // owned integration fixture. This synthetic state is never production.
        { let mut state = p.state.lock().unwrap(); let scope = state.scope.as_mut().unwrap(); scope.began = true; scope.admitted = true; }
        assert!(p.before(&request(&p, OBJECT_UPSERT, None, OperationKind::Prepare, true, None)).is_ok());
        assert!(p.before(&request(&p, OBJECT_UPSERT, Some(OBJECT_UPSERT), OperationKind::Statement, true, Some(false))).is_ok());
        assert!(p.before(&request(&p, OBJECT_UPSERT, Some(OBJECT_UPSERT), OperationKind::Statement, true, Some(false))).is_err());
        assert!(p.before(&request(&p, ROOT_INSERT, Some(ROOT_INSERT), OperationKind::Statement, true, Some(false))).is_err());
        let oversized = "x".repeat(MAX_BATCH_BYTES as usize);
        assert!(p.before(&request(&p, LOCATION_UPSERT, Some(&oversized), OperationKind::Statement, true, Some(false))).is_err());
        assert!(p.before(&request(&p, "UPDATE roots SET usn=?,revision=revision+1 WHERE id=?", None, OperationKind::Prepare, true, None)).is_err());
    }
    #[test]
    fn durable_work_families_have_exact_non_interchangeable_counts() {
        let cases = [
            (Work::RegisterLogical { encoded_bytes: 256 }, vec![REGISTER_NAMESPACE]),
            (Work::BeginGeneration { encoded_bytes: 256 }, vec![ROOT_INSERT, OBJECT_UPSERT, ROOT_LOCATION_INSERT, INSERT_GENERATION, ACTIVATE_GENERATION, SUPERSEDE_GENERATION]),
            (Work::AppendGeneration { rows: 1, encoded_bytes: 256 }, vec![OBJECT_UPSERT, LOCATION_UPSERT, REVISION_UPDATE]),
            (Work::FinishGeneration { publish: true, failure_bytes: 0 }, vec![FINISH_GENERATION, PUBLISH_GENERATION]),
            (Work::FinishGeneration { publish: false, failure_bytes: 128 }, vec![FINISH_GENERATION, DEFER_GENERATION]),
        ];
        for (work, allowed) in cases {
            let p=policy(OpenMode::Existing);
            drop(p.scope_work(Work::Reopen).unwrap());
            let _lease=p.scope_work(work).unwrap();
            { let mut state=p.state.lock().unwrap(); let scope=state.scope.as_mut().unwrap(); scope.began=true; scope.admitted=true; }
            for sql in MUTATIONS {
                let r=request(&p,sql,Some(sql),OperationKind::Statement,true,Some(false));
                assert_eq!(p.before(&r).is_ok(),allowed.contains(&sql),"{work:?}: {sql}");
                assert!(p.before(&r).is_err(),"repeat {sql}");
            }
        }
    }
    #[test]
    fn durable_failure_budget_and_immediate_boundary_are_closed() {
        let p=policy(OpenMode::Existing);
        drop(p.scope_work(Work::Reopen).unwrap());
        assert!(p.scope_work(Work::FinishGeneration { publish:false,failure_bytes:MAX_FAILURE_BYTES+1 }).is_err());
        assert_eq!(Work::FinishGeneration { publish:false,failure_bytes:MAX_FAILURE_BYTES }.payload(),Some((1,2*MAX_FAILURE_BYTES+512)));
        let _lease=p.scope_work(Work::RegisterLogical { encoded_bytes:256 }).unwrap();
        // Rejected before any sampler or native allocation is reached.
        assert!(p.before(&request(&p,"BEGIN DEFERRED",None,OperationKind::Begin,false,None)).is_err());
    }
    #[test]
    fn durable_schema_rights_do_not_authorize_other_tables_or_old_format() {
        let p=policy(OpenMode::Existing);
        let _lease=p.scope_work(Work::Read).unwrap();
        for table in ["durable_format","logical_roots","generations","generation_journal"] {
            assert_eq!(p.authorize(AuthContext{action:A::Read{table_name:table,column_name:""},database_name:None,accessor:None}),Auth::Allow);
            assert!(read_pragma(&format!("PRAGMA table_info({table})")));
        }
        assert!(pragma_allowed("user_version",Some("6"),Some(Context::MainSchema)));
        assert!(!pragma_allowed("user_version",Some("3"),Some(Context::MainSchema)));
        assert!(!pragma_allowed("user_version",Some("2"),Some(Context::MainSchema)));
        p.state.lock().unwrap().scope.as_mut().unwrap().context=Context::Logical;
        for (table,expected) in [("logical_roots",Auth::Allow),("generations",Auth::Deny),("roots",Auth::Deny)] {
            assert_eq!(p.authorize(AuthContext{action:A::Insert{table_name:table},database_name:Some("main"),accessor:None}),expected);
        }
    }
    #[test]
    fn recovery_startup_is_reopen_only_and_does_not_grant_mutations() {
        let p=policy(OpenMode::Recovery);
        assert!(p.scope_work(Work::Initialize).is_err());
        let lease=p.scope_work(Work::Reopen).unwrap();
        assert!(p.before(&request(&p,PUBLISH_GENERATION,Some(PUBLISH_GENERATION),OperationKind::Statement,true,Some(false))).is_err());
        drop(lease);
        assert!(p.scope_work(Work::Reopen).is_err());
    }

    #[test]
    fn journal_zero_rows_and_input_limits_do_not_relax_append_or_defer() {
        let p=policy(OpenMode::Existing);drop(p.scope_work(Work::Reopen).unwrap());
        for work in [
            Work::ApplyPublishedJournal{rows:0,encoded_bytes:512},
            Work::FinishJournalGeneration{rows:0,encoded_bytes:512,publish:true,failure_bytes:0},
            Work::FinishJournalGeneration{rows:0,encoded_bytes:512,publish:false,failure_bytes:0},
            Work::ApplyPublishedJournal{rows:MAX_ROWS,encoded_bytes:MAX_BATCH_BYTES},
        ] {drop(p.scope_work(work).unwrap());}
        for work in [
            Work::Append{rows:0,encoded_bytes:512},Work::AppendGeneration{rows:0,encoded_bytes:512},
            Work::ApplyPublishedJournal{rows:MAX_ROWS+1,encoded_bytes:512},
            Work::ApplyPublishedJournal{rows:0,encoded_bytes:0},
            Work::ApplyPublishedJournal{rows:1,encoded_bytes:MAX_BATCH_BYTES+1},
            Work::BeginJournalGeneration{encoded_bytes:MAX_BATCH_BYTES+1},
            Work::FinishJournalGeneration{rows:1,encoded_bytes:512,publish:false,failure_bytes:0},
            Work::FinishJournalGeneration{rows:0,encoded_bytes:MAX_BATCH_BYTES,publish:false,failure_bytes:MAX_FAILURE_BYTES+1},
            Work::DeferPublishedJournal{failure_bytes:MAX_FAILURE_BYTES+1},
        ] {assert!(p.scope_work(work).is_err(),"{work:?}");}
    }
    #[test]
    fn journal_work_families_have_exact_non_interchangeable_quotas() {
        let cases=[
            (Work::BeginJournalGeneration{encoded_bytes:4096},vec![(ROOT_INSERT,1),(OBJECT_UPSERT,1),(ROOT_LOCATION_INSERT,1),
                (INSERT_GENERATION,1),(ACTIVATE_GENERATION,1),(SUPERSEDE_GENERATION,1),(INSERT_JOURNAL_BINDING,1)]),
            (Work::FinishJournalGeneration{rows:2,encoded_bytes:4096,publish:true,failure_bytes:0},
                vec![(UPDATE_JOURNAL_METADATA,2),(UPDATE_JOURNAL_PROVENANCE,2),(ADVANCE_JOURNAL_CURSOR,1),(FINISH_GENERATION,1),(PUBLISH_GENERATION,1)]),
            (Work::FinishJournalGeneration{rows:0,encoded_bytes:512,publish:false,failure_bytes:128},
                vec![(FINISH_GENERATION,1),(DEFER_GENERATION,1)]),
            (Work::ApplyPublishedJournal{rows:2,encoded_bytes:4096},
                vec![(UPDATE_JOURNAL_METADATA,2),(UPDATE_JOURNAL_PROVENANCE,2),(ADVANCE_JOURNAL_CURSOR,1),(SEAL_JOURNAL_REVISION,1)]),
            (Work::ApplyPublishedJournal{rows:0,encoded_bytes:512},vec![(ADVANCE_JOURNAL_CURSOR,1),(SEAL_JOURNAL_REVISION,1)]),
            (Work::DeferPublishedJournal{failure_bytes:128},vec![(DEFER_PUBLISHED_JOURNAL,1)]),
        ];
        for (work,allowed) in cases {
            let p=policy(OpenMode::Existing);drop(p.scope_work(Work::Reopen).unwrap());
            let _lease=p.scope_work(work).unwrap();
            {let mut state=p.state.lock().unwrap();let scope=state.scope.as_mut().unwrap();scope.began=true;scope.admitted=true;}
            for sql in MUTATIONS {
                let count=allowed.iter().find(|(s,_)|*s==sql).map_or(0,|(_,n)|*n);
                let r=request(&p,sql,Some(sql),OperationKind::Statement,true,Some(false));
                for _ in 0..count {assert!(p.before(&r).is_ok(),"{work:?}: {sql}");}
                assert!(p.before(&r).is_err(),"unplanned or repeat {work:?}: {sql}");
            }
            for sql in ["DELETE FROM locations","UPDATE locations SET parent=?,name=? WHERE id=?", "UPDATE objects SET is_dir=1", "UPDATE logical_roots SET publication_revision=publication_revision+1", "CREATE TABLE journal_side_door(x)", "PRAGMA user_version=4"] {
                assert!(p.before(&request(&p,sql,Some(sql),OperationKind::Statement,true,Some(false))).is_err(),"{sql}");
            }
        }
    }
    #[test]
    fn journal_mutations_require_transaction_admission_and_bounded_expansion() {
        let p=policy(OpenMode::Existing);drop(p.scope_work(Work::Reopen).unwrap());
        let _lease=p.scope_work(Work::ApplyPublishedJournal{rows:1,encoded_bytes:512}).unwrap();
        assert!(p.before(&request(&p,"BEGIN DEFERRED",None,OperationKind::Begin,false,None)).is_err());
        assert!(p.before(&request(&p,UPDATE_JOURNAL_METADATA,None,OperationKind::Prepare,true,None)).is_err());
        {let mut state=p.state.lock().unwrap();let scope=state.scope.as_mut().unwrap();scope.began=true;scope.admitted=true;}
        assert!(p.before(&request(&p,UPDATE_JOURNAL_METADATA,None,OperationKind::Prepare,false,None)).is_err());
        assert!(p.before(&request(&p,UPDATE_JOURNAL_METADATA,None,OperationKind::Prepare,true,None)).is_ok());
        let large="x".repeat(MAX_BATCH_BYTES as usize);
        assert!(p.before(&request(&p,UPDATE_JOURNAL_METADATA,Some(&large),OperationKind::Statement,true,Some(false))).is_err());
        assert!(p.before(&request(&p,SCHEMA,None,OperationKind::Script,true,None)).is_err());
    }
    #[test]
    fn journal_authorizer_limits_exact_metadata_provenance_cursor_and_seal_columns() {
        let p=policy(OpenMode::Existing);let _lease=p.scope_work(Work::Read).unwrap();
        for (context,table,columns) in [
            (Context::JournalMetadata,"objects",vec!["size","modified","created","accessed","attributes"]),
            (Context::JournalProvenance,"locations",vec!["verification","failure"]),
            (Context::JournalCursor,"roots",vec!["usn","revision"]),
            (Context::JournalSeal,"generations",vec!["sealed_revision"]),
            (Context::JournalDefer,"logical_roots",vec!["state","failure","issues","state_revision"]),
        ] {
            p.state.lock().unwrap().scope.as_mut().unwrap().context=context;
            for column in columns {
                assert_eq!(p.authorize(AuthContext{action:A::Update{table_name:table,column_name:column},database_name:Some("main"),accessor:None}),Auth::Allow);
            }
            for (table,column) in [("objects","is_dir"),("objects","is_link"),("objects","file_id"),("locations","parent"),("locations","name"),
                ("roots","journal"),("roots","epoch"),("generations","state"),("logical_roots","publication_revision")] {
                assert_eq!(p.authorize(AuthContext{action:A::Update{table_name:table,column_name:column},database_name:Some("main"),accessor:None}),Auth::Deny);
            }
            assert_eq!(p.authorize(AuthContext{action:A::Insert{table_name:table},database_name:Some("main"),accessor:None}),Auth::Deny);
            assert_eq!(p.authorize(AuthContext{action:A::Delete{table_name:table},database_name:Some("main"),accessor:None}),Auth::Deny);
        }
        p.state.lock().unwrap().scope.as_mut().unwrap().context=Context::JournalBinding;
        assert_eq!(p.authorize(AuthContext{action:A::Insert{table_name:"generation_journal"},database_name:Some("main"),accessor:None}),Auth::Allow);
        assert_eq!(p.authorize(AuthContext{action:A::Update{table_name:"generation_journal",column_name:"source_policy"},database_name:Some("main"),accessor:None}),Auth::Deny);
    }
    #[test]
    fn journal_estimate_accounts_for_old_failure_retained_names_and_new_metadata() {
        let (_,new,old,trees)=Work::ApplyPublishedJournal{rows:MAX_ROWS,encoded_bytes:MAX_BATCH_BYTES}.allocation_payload().unwrap();
        assert_eq!(new,MAX_BATCH_BYTES+MAX_ROWS*MAX_JOURNAL_RETAINED_ROW_BYTES);
        assert!(old>=MAX_ROWS*(65534+131068+MAX_FAILURE_BYTES+256));
        assert!(trees>=6);
        let (rows,new,old,_)=Work::ApplyPublishedJournal{rows:0,encoded_bytes:512}.allocation_payload().unwrap();
        assert_eq!((rows,new),(2,512));assert!(old>=MAX_GENERATION_ROW_BYTES);
        let (rows,_,_,trees)=Work::BeginJournalGeneration{encoded_bytes:MAX_JOURNAL_BINDING_BYTES+65534}.allocation_payload().unwrap();
        assert_eq!(rows,7);assert!(trees>=13);
        assert!(Work::Read.allocation_payload().is_err());
        // Native VFS normal/recovery floors remain owned by the shared runtime.
        assert!(RECOVERY_FLOOR<FLOOR);
    }

    #[test]
    fn resolver_reuses_read_lease_without_new_function_or_mutation_authority(){
        let p=policy(OpenMode::Existing);let _lease=p.scope_work(Work::Read).unwrap();
        assert!(p.before(&request(&p,"BEGIN DEFERRED",None,OperationKind::Begin,false,None)).is_ok());
        let sql="WITH matched AS (SELECT id,name FROM locations WHERE root=?1) SELECT id,name FROM matched ORDER BY id";
        assert!(p.before(&request(&p,sql,None,OperationKind::Prepare,true,None)).is_ok());
        assert!(p.before(&request(&p,sql,Some(sql),OperationKind::Statement,true,Some(true))).is_ok());
        assert!(p.before(&request(&p,sql,Some(sql),OperationKind::Statement,true,Some(false))).is_err());
        for sql in MUTATIONS{assert!(p.before(&request(&p,sql,None,OperationKind::Prepare,true,None)).is_err(),"{sql}");}
        for name in ["cq_resolve","row_number_extra","load_extension"]{assert_eq!(p.authorize(AuthContext{action:A::Function{function_name:name},database_name:None,accessor:None}),Auth::Deny);}
        assert_eq!(p.authorize(AuthContext{action:A::Function{function_name:"row_number"},database_name:None,accessor:None}),Auth::Allow);
        for table in ["selection","query_results"]{assert_eq!(p.authorize(AuthContext{action:A::Read{table_name:table,column_name:"id"},database_name:Some("main"),accessor:None}),Auth::Deny);}
        assert!(Work::Read.allocation_payload().is_err());
    }
    #[test]
    fn q1_query_functions_are_exact_read_context_only() {
        let p=policy(OpenMode::Existing);let _lease=p.scope_work(Work::Read).unwrap();
        let functions=["cq_match","cq_join","cq_path","cq_blocks_any","cq_key","cq_lower","cq_number"];
        for name in functions {assert_eq!(p.authorize(AuthContext{action:A::Function{function_name:name},database_name:None,accessor:None}),Auth::Allow);}
        for name in ["cq_unknown","cq_match_extra","load_extension"] {assert_eq!(p.authorize(AuthContext{action:A::Function{function_name:name},database_name:None,accessor:None}),Auth::Deny);}
        for context in [Context::MainSchema,Context::TempSchema,Context::Object,Context::Location,Context::Logical,Context::Generation,Context::JournalBinding,Context::JournalMetadata,Context::JournalProvenance,Context::JournalCursor,Context::JournalSeal,Context::JournalDefer] {
            p.state.lock().unwrap().scope.as_mut().unwrap().context=context;
            for name in functions {assert_eq!(p.authorize(AuthContext{action:A::Function{function_name:name},database_name:None,accessor:None}),Auth::Deny);}
        }
    }
}

#[cfg(test)]
mod reclaim_policy_tests {
 use super::*;
 #[test]
 fn reclaim_capacity_accounts_old_payload_and_does_not_borrow_recovery_floor(){
  let(rows,new,old,trees)=Work::ReclaimGeneration{rows:128}.allocation_payload().unwrap();
  assert_eq!(rows,131);assert!(new>0);assert!(old>=128*MAX_OLD_ROW_BYTES);assert!(trees>=8);
  assert_eq!(FLOOR,64*1024*1024);
 }
}

// Tests may only reduce capacity. Native path/volume binding is still delegated.
#[cfg(all(test,windows))]
pub struct TestAvailableCap(std::sync::Arc<std::sync::atomic::AtomicU64>);
#[cfg(all(test,windows))]
impl Drop for TestAvailableCap {fn drop(&mut self){self.0.store(u64::MAX,std::sync::atomic::Ordering::SeqCst);}}
#[cfg(all(test,windows))]
impl CompactPolicy {
 pub(crate) fn test_available_cap(&self,max:u64)->Result<TestAvailableCap,String>{
  use std::sync::atomic::{AtomicU64,Ordering};
  struct Reject;
  impl Sampler for Reject {fn bind(&mut self,_:&Path)->Result<space::Binding,space::Error>{Err(space::Error::Invalid("test sampler swapping"))}fn available(&mut self,_:&space::Volume)->Result<u64,space::Error>{Err(space::Error::Invalid("test sampler swapping"))}}
  struct Capped {inner:Box<dyn Sampler+Send>,max:Arc<AtomicU64>}
  impl Sampler for Capped {
   fn bind(&mut self,p:&Path)->Result<space::Binding,space::Error>{self.inner.bind(p)}
   fn available(&mut self,v:&space::Volume)->Result<u64,space::Error>{Ok(self.inner.available(v)?.min(self.max.load(Ordering::SeqCst)))}
  }
  let max=Arc::new(AtomicU64::new(max));let mut sampler=self.sampler.0.lock().map_err(|_|"test sampler poisoned")?;
  let inner=std::mem::replace(&mut *sampler,Box::new(Reject));*sampler=Box::new(Capped{inner,max:max.clone()});Ok(TestAvailableCap(max))
 }
}
#[cfg(test)]
thread_local! {static TEST_RECLAIM_DELETE:std::cell::RefCell<std::collections::HashMap<(PathBuf,usize),usize>>=std::cell::RefCell::new(std::collections::HashMap::new());}
#[cfg(test)]
pub struct TestReclaimDeleteFault {key:(PathBuf,usize),_thread:PhantomData<Rc<()>>}
#[cfg(test)]
impl Drop for TestReclaimDeleteFault {fn drop(&mut self){TEST_RECLAIM_DELETE.with(|m|{m.borrow_mut().remove(&self.key);});}}
#[cfg(test)]
impl CompactPolicy {
 pub(crate) fn test_selection_before_activate(&self)->Result<TestReclaimDeleteFault,String>{self.test_reclaim_at(101,0)}
 pub(crate) fn test_reclaim_delete_after(&self,completed:usize)->Result<TestReclaimDeleteFault,String>{self.test_reclaim_at(18,completed)}
 pub(crate) fn test_reclaim_header_after_journal(&self)->Result<TestReclaimDeleteFault,String>{self.test_reclaim_at(21,0)}
 fn test_reclaim_at(&self,index:usize,completed:usize)->Result<TestReclaimDeleteFault,String>{
  let key=(self.path.clone(),index);
  TEST_RECLAIM_DELETE.with(|m|{let mut m=m.borrow_mut();if m.contains_key(&key){return Err("nested reclaim fault".into());}m.insert(key.clone(),completed);Ok(TestReclaimDeleteFault{key,_thread:PhantomData})})
 }
}
#[cfg(test)]
fn test_reclaim_delete(path:&Path,index:usize)->Result<(),String>{TEST_RECLAIM_DELETE.with(|m|{let mut m=m.borrow_mut();if let Some(left)=m.get_mut(&(path.to_path_buf(),index)){if *left==0{return Err("test injected reclaim body admission failure".into());}*left-=1;}Ok(())})}

#[cfg(test)]
#[path="compact_selection_policy_tests.rs"]
mod selection_policy_tests;
