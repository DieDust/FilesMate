//! Stable captured targets; removal affects private SQLite metadata only.
use super::*;
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum Action {
    Inspect,
    SetStorageBudget { expected_budget_bytes: u64, budget_bytes: u64 },
    UseAutomaticCapacity { expected_budget_bytes: u64 },
    KeepQuotaAndRetry { expected_budget_bytes: u64 },
    ReplaceExclusions { expected_revision: u64, rules: Vec<exclusions::Rule> },
    Register(LocatedFile),
    Replace { old: LocatedFile, new: LocatedFile },
    Rebuild(LocatedFile),
    Remove(LocatedFile),
    CancelBuild(LocatedFile),
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScanProgress {
    pub epoch: i64,
    /// Rows accepted by the current scan writer; excludes unreadable/skipped entries.
    pub accepted_entries: usize,
    /// UTC wall clock of the last accepted nonempty batch, never inspect/poll time.
    pub last_progress_unix_ms: Option<u64>,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RootStatus {
    /// Accepted scan batches, not a complete or searchable result count.
    #[serde(default)]
    pub scan_progress: Option<ScanProgress>,
    pub root: LocatedFile,
    pub state: LoadState,
    pub entries: usize,
    pub backend: String,
    pub reason: String,
    pub cursor_committed: bool,
    pub paused: bool,
    /// Queued, running, recovering, or awaiting a captured operation receipt.
    pub work_pending: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiskUsage {
    pub main_file_bytes: u64,
    pub wal_bytes: u64,
    pub shm_bytes: u64,
    pub available_bytes: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Status {
    pub schema: u32,
    pub database_bytes: u64,
    /// Legacy effective engine ceiling and compare-and-swap token. This is NOT
    /// a user-configured quota when automatic_capacity is true.
    pub budget_bytes: u64,
    /// Active automatic mode: verified native protection and no saved quota.
    #[serde(default)]
    pub automatic_capacity: bool,
    /// Explicit persisted user quota, regardless of its numeric value.
    #[serde(default)]
    pub configured_budget_bytes: Option<u64>,
    /// Pre-schema capacity review; no root completeness is implied.
    #[serde(default)]
    pub startup_recovery: Option<String>,
    #[serde(default)]
    pub storage: Option<DiskUsage>,
    pub roots: Vec<RootStatus>,
    #[serde(default)]
    pub exclusions: exclusions::Snapshot,
}
impl Status {
    /// New UI display limit. None means automatic, not the SQLite engine maximum.
    /// Old payloads default to legacy manual/default display without guessing.
    pub fn capacity_limit_bytes(&self)->Option<u64>{
        self.configured_budget_bytes.or_else(||(!self.automatic_capacity).then_some(self.budget_bytes))
    }
    pub fn work_pending(&self)->bool {self.roots.iter().any(|root|root.work_pending)}
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Reply {
    pub request: u64,
    pub result: Result<Status, String>,
}
pub(super) fn invalidate_root_rows(db: &Connection, path: &Path) -> Result<(), String> {
    for table in ["results", "selected"] {
        db.execute(&format!("DELETE FROM {table} WHERE id IN (SELECT id FROM entry WHERE root=?)"),[raw(path)]).map_err(error)?;
    }
    Ok(())
}
#[cfg(test)]
pub(crate) fn perform(
    store: &mut Store,
    roots: &mut HashMap<PathBuf, Root>,
    action: Action,
) -> Result<Status, String> {
    perform_with_work(store, roots, action, None, false)
}
/// The actor supplies its real job ownership after each management mutation;
/// presentation state alone cannot tell whether a Partial root is still busy.
pub(crate) fn perform_with_work(
    store: &mut Store,
    roots: &mut HashMap<PathBuf, Root>,
    action: Action,
    active: Option<&(PathBuf, i64)>,
    resync_pending: bool,
) -> Result<Status, String> {
    let _scope_lease=store.read_scope.management(&action)?;
    let rebuild = matches!(&action, Action::Rebuild(_));
    let remove = matches!(&action, Action::Remove(_));
    match action {
        Action::Inspect => {}
        Action::UseAutomaticCapacity { expected_budget_bytes } => {
            if store._storage_lease.is_none(){return Err("Private in-memory index cannot change persistent capacity policy".into());}
            if let Err(failure)=storage_budget::use_automatic(&mut store.db,expected_budget_bytes) {
                if failure.close_writer {store.storage_failed=true;}
                return Err(error(failure));
            }
        }
        Action::KeepQuotaAndRetry { .. } => return Err("索引已启动，无需执行升级恢复".into()),
        Action::SetStorageBudget { expected_budget_bytes, budget_bytes } => {
            if store._storage_lease.is_none(){return Err("Private in-memory index cannot change a persistent disk budget".into());}
            if let Err(failure)=storage_budget::set_budget(&mut store.db,&store.cache,expected_budget_bytes,budget_bytes) {
                if failure.close_writer {store.storage_failed=true;}
                return Err(failure.to_string());
            }
        }
        Action::ReplaceExclusions { expected_revision, rules } => {
            exclusions::replace(store, roots, expected_revision, rules)?;
        }
        Action::Register(file) => {
            let _read = file_reads().enter(&file.path, false, &Cancel::default())?;
            store.read_scope.verify(&file).map_err(error)?;
            register(store, roots, file.path)?;
        }
        Action::Replace { old, new } => {
            store.read_scope.verify(&new).map_err(error)?;
            register_replacing(store, roots, new.path, Some(&old))?;
        }
        Action::Rebuild(file) | Action::CancelBuild(file) | Action::Remove(file) => {
            let r = roots
                .get(&file.path)
                .filter(|r| r.file == file)
                .ok_or("索引管理目标身份或位置已过期")?;
            if rebuild {
                let _read = file_reads().enter(&file.path, false, &Cancel::default())?;
                store.read_scope.verify(&file).map_err(error)?;
            }
            // Only revoke the running scan after the metadata transaction commits.
            // A rejected management request must not poison the live cancellation token.
            // Reserve a generation even on removal: the root may have been
            // rehydrated at startup before this process allocated any epoch.
            let next_epoch = next_root_epoch(r.epoch)?;
            let tx = store.db.transaction().map_err(error)?;
            invalidate_root_rows(&tx,&file.path)?;
            tx.execute(
                "DELETE FROM cursor_checkpoint WHERE root=?",
                [raw(&file.path)],
            )
            .map_err(error)?;
            tx.execute("DELETE FROM volume_cursor WHERE root=?", [raw(&file.path)])
                .map_err(error)?;
            if remove {
                build_intent::remove(&tx, &file.path)?;
                crate::range_mutation::apply(&tx,crate::range_mutation::Selection::Root(raw(&file.path)),crate::range_mutation::Change::Delete)
                    .map_err(error)?;
                tx.execute("DELETE FROM backend WHERE root=?", [raw(&file.path)])
                    .map_err(error)?;
                tx.execute("DELETE FROM roots WHERE path=?", [raw(&file.path)])
                    .map_err(error)?;
                tx.commit().map_err(error)?;
                r.scan_cancel.cancel();
                roots.remove(&file.path);
            } else {
                let epoch = next_epoch;
                build_intent::set(&tx, &file.path, !rebuild)?;
                tx.execute(
                    "UPDATE roots SET epoch=?,state=? WHERE path=?",
                    params![
                        epoch,
                        if rebuild { "pending" } else { "Cancelled" },
                        raw(&file.path)
                    ],
                )
                .map_err(error)?;
                tx.commit().map_err(error)?;
                let r = roots.get_mut(&file.path).unwrap();
                r.scan_cancel.cancel();
                r.epoch = epoch;
                r.awaiting_receipt = false;
                r.recovery = None;
                r.cursor = None;
                r.journal = None;
                r.queued = rebuild;
                r.build_paused = !rebuild;
                r.scan_cancel = Cancel::default();
                r.state = if rebuild {
                    LoadState::Loading
                } else {
                    LoadState::Cancelled
                };
            }
        }
    }
    inspect_with_work(store, roots, active, resync_pending)
}
#[cfg(test)]
pub(crate) fn inspect(store: &Store, roots: &HashMap<PathBuf, Root>) -> Result<Status, String> {
    inspect_with_work(store, roots, None, false)
}
pub(crate) fn inspect_with_work(store: &Store, roots: &HashMap<PathBuf, Root>,
    active: Option<&(PathBuf, i64)>, resync_pending: bool) -> Result<Status, String> {
    let budget=storage_budget::inspect(&store.db).map_err(error)?;
    let pages=budget.page_count;
    let size=budget.revision.page_size;
    let max_pages=budget.revision.effective_pages;
    let configured_budget_bytes=budget.revision.configured_pages.map(|pages|pages.checked_mul(size).ok_or("Configured storage budget overflow")).transpose()?;
    let automatic_capacity=store._storage_lease.is_some()&&store.db.automatic_growth_ready()&&configured_budget_bytes.is_none();
    let mut list = Vec::with_capacity(roots.len());
    for r in roots.values() {
        let running=active.is_some_and(|(path,epoch)|path==&r.file.path && *epoch==r.epoch);
        let entries = store
            .db
            .query_row(
                "SELECT count(*) FROM entry WHERE root=? AND epoch=? AND refresh>=0",
                params![raw(&r.file.path), r.epoch],
                |row| row.get(0),
            )
            .map_err(error)?;
        let committed = store
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM cursor_checkpoint WHERE root=?)",
                [raw(&r.file.path)],
                |row| row.get(0),
            )
            .map_err(error)?;
        let (backend, reason, _) = r.backend.clone().unwrap_or((
            "尚未运行".into(),
            "索引元数据正在等待根验证/构建".into(),
            String::new(),
        ));
        list.push(RootStatus {
            scan_progress: None,
            root: r.file.clone(),
            state: r.state.clone(),
            entries,
            backend,
            reason,
            cursor_committed: committed,
            paused: r.build_paused,
            // A scheduled resync also owns work during the brief End -> next
            // actor iteration gap. Neither signal makes idle Partial roots busy.
            work_pending: !r.build_paused && (running || (resync_pending && scan_lifecycle::automatic(r)) || r.queued || r.awaiting_receipt || r.recovery.is_some() || matches!(r.state,LoadState::Loading)),
        });
    }
    list.sort_by_key(|r| path_key(&r.root.path));
    Ok(Status {
        schema: INDEX_SCHEMA,
        database_bytes: pages * size,
        // SQLite may retain a different page size, or a pre-existing DB larger
        // than the requested cap. Report its effective main-DB limit, not a
        // fixed MiB label. WAL/SHM are not included in either main-DB metric.
        budget_bytes: max_pages * size,
        automatic_capacity,
        startup_recovery:None,
        configured_budget_bytes,
        storage: if store._storage_lease.is_some() {storage_budget::sample_space(&store.cache).ok().map(|s|DiskUsage{main_file_bytes:s.main_bytes,wal_bytes:s.wal_bytes,shm_bytes:s.shm_bytes,available_bytes:s.available_bytes})} else {None},
        roots: list,
        exclusions: store.exclusions.snapshot.clone(),
    })
}

#[cfg(test)]
#[test]
fn legacy_status_without_storage_metrics_still_decodes() {
    let old=r#"{"schema":5,"database_bytes":4096,"budget_bytes":536870912,"roots":[],"exclusions":{"schema":1,"revision":0,"rules":[]}}"#;
    let status:Status=serde_json::from_str(old).unwrap();assert!(status.storage.is_none());assert_eq!(status.budget_bytes,536870912);assert!(!status.automatic_capacity);assert_eq!(status.configured_budget_bytes,None);assert_eq!(status.capacity_limit_bytes(),Some(536870912));
    let action=Action::SetStorageBudget{expected_budget_bytes:536870912,budget_bytes:1073741824};
    assert!(matches!(serde_json::from_value::<Action>(serde_json::to_value(action).unwrap()).unwrap(),Action::SetStorageBudget{budget_bytes:1073741824,..}));
}

#[cfg(all(test,windows))]
#[test]
fn explicit_budget_action_uses_owned_persistent_store_without_actor_or_roots() {
    let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required"));
    let cache=base.join("budget-action-owned");assert!(!cache.exists());
    let mut store=Store::open_with_scope(&cache,ReadScope::ordinary()).unwrap();let mut roots=HashMap::new();
    // No Client/actor, watcher, scan, root registration, MFT or USN exists in this test.
    assert_eq!(store.db.query_row("SELECT count(*) FROM roots",[],|r|r.get::<_,u64>(0)).unwrap(),0);
    let initial=perform(&mut store,&mut roots,Action::Inspect).unwrap();assert!(initial.automatic_capacity);assert_eq!(initial.configured_budget_bytes,None);assert_eq!(initial.capacity_limit_bytes(),None);assert!(initial.storage.is_some());
    let updated=perform(&mut store,&mut roots,Action::SetStorageBudget{expected_budget_bytes:initial.budget_bytes,budget_bytes:768*1024*1024}).unwrap();
    assert_eq!(updated.budget_bytes,768*1024*1024);assert!(!updated.automatic_capacity);assert_eq!(updated.configured_budget_bytes,Some(768*1024*1024));assert_eq!(updated.capacity_limit_bytes(),Some(768*1024*1024));assert!(updated.roots.is_empty());assert!(!updated.work_pending());assert!(!store.storage_failed);
    assert!(perform(&mut store,&mut roots,Action::SetStorageBudget{expected_budget_bytes:initial.budget_bytes,budget_bytes:1024*1024*1024}).is_err());
    assert_eq!(perform(&mut store,&mut roots,Action::Inspect).unwrap().budget_bytes,updated.budget_bytes);
    assert_eq!(store.db.query_row("SELECT value FROM metadata WHERE key='main_budget_pages'",[],|r|r.get::<_,u64>(0)).unwrap(),196608);
    drop(store);let mut reopened=Store::open_with_scope(&cache,ReadScope::ordinary()).unwrap();
    assert_eq!(perform(&mut reopened,&mut HashMap::new(),Action::Inspect).unwrap().budget_bytes,updated.budget_bytes);
    println!("BUDGET_ACTION isolated_cache={} roots=0 actor=false watcher=false scan=false persisted_bytes={} stale_refused=true",cache.display(),updated.budget_bytes);
}
#[cfg(all(test,windows))]
#[test]
fn private_budget_action_is_refused_without_opening_persistent_cache() {
    let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required"));let root=base.join("budget-private-boundary");let cache=root.join("cache");std::fs::create_dir_all(&cache).unwrap();
    let marker=cache.join("index-v4.sqlite");std::fs::write(&marker,b"owned marker must stay untouched").unwrap();
    let mut store=Store::open_with_scope(&cache,ReadScope::private(vec![root]).unwrap()).unwrap();assert!(store._storage_lease.is_none());
    let error=perform(&mut store,&mut HashMap::new(),Action::SetStorageBudget{expected_budget_bytes:512*1024*1024,budget_bytes:768*1024*1024}).unwrap_err();
    assert!(error.contains("Private in-memory"));assert_eq!(std::fs::read(&marker).unwrap(),b"owned marker must stay untouched");
    assert_eq!(std::fs::read_dir(&cache).unwrap().count(),1);assert_eq!(store.db.query_row("SELECT count(*) FROM metadata WHERE key='main_budget_pages'",[],|r|r.get::<_,u64>(0)).unwrap(),0);
}

#[cfg(test)]
#[test]
fn capacity_status_and_explicit_opt_in_roundtrip_without_engine_ceiling_label(){
 let legacy=r#"{"schema":5,"database_bytes":4096,"budget_bytes":536870912,"roots":[],"exclusions":{"schema":1,"revision":0,"rules":[]}}"#;
 let mut status:Status=serde_json::from_str(legacy).unwrap();
 status.budget_bytes=4_294_967_294u64*4096;status.automatic_capacity=true;
 assert_eq!(status.capacity_limit_bytes(),None);
 let decoded:Status=serde_json::from_value(serde_json::to_value(&status).unwrap()).unwrap();assert_eq!(decoded,status);
 status.automatic_capacity=false;status.configured_budget_bytes=Some(536870912);assert_eq!(status.capacity_limit_bytes(),Some(536870912));
 let action=Action::UseAutomaticCapacity{expected_budget_bytes:status.budget_bytes};
 assert!(matches!(serde_json::from_value::<Action>(serde_json::to_value(action).unwrap()).unwrap(),Action::UseAutomaticCapacity{..}));
}
