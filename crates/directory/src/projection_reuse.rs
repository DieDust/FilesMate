//! One disposable, bounded projection. The original SQL remains the miss/fallback path.
use super::*;
use std::sync::{Arc, atomic::{AtomicU64, Ordering}};

pub(super) const MAX_ROWS: usize = 350_000;
const MAX_EXPANDED: usize = 4096;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Key {
    root: i64,
    revision: u64,
    data_version: i64,
    sort: SortKey,
    descending: bool,
    grouping: EntryGrouping,
    show_hidden: bool,
    expanded: Vec<i64>,
}
#[derive(Clone,Default)]
pub(crate) struct SizeClock {
    target_validity: Arc<std::sync::Mutex<std::collections::BTreeMap<i64,std::sync::Weak<std::sync::atomic::AtomicBool>>>>,
    next: Arc<AtomicU64>,
    roots: Arc<std::sync::Mutex<std::collections::BTreeMap<i64,u64>>>,
}
#[derive(Clone,Debug)]
pub struct PendingTargetValidity(Arc<std::sync::atomic::AtomicBool>);
impl PendingTargetValidity { pub fn valid(&self)->bool{self.0.load(Ordering::Acquire)} }
impl SizeClock {
    pub(crate) fn retain_target(&self,row:RowId)->Option<PendingTargetValidity>{
        let mut values=self.target_validity.lock().ok()?;
        values.retain(|_,v|v.strong_count()>0);
        if let Some(value)=values.get(&row.0).and_then(|v|v.upgrade()).filter(|v|v.load(Ordering::Acquire)){
            return Some(PendingTargetValidity(value));
        }
        if values.len()>=128{return None;}
        let value=Arc::new(std::sync::atomic::AtomicBool::new(true));
        values.insert(row.0,Arc::downgrade(&value));Some(PendingTargetValidity(value))
    }
    fn target_changed(&self,row:i64){
        if let Ok(mut values)=self.target_validity.lock(){
            if let Some(value)=values.remove(&row).and_then(|v|v.upgrade()){value.store(false,Ordering::Release);}
        }
    }

    pub(crate) fn current(&self,root:RowId)->Option<u64> {
        self.roots.lock().ok()?.get(&root.0).copied().filter(|n|*n<u64::MAX)
    }
    pub(crate) fn changed(&self,root:i64) {
        if root<=0 {return;}
        let n=self.next.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|n|Some(n.saturating_add(1))).unwrap_or(u64::MAX).saturating_add(1);
        if let Ok(mut roots)=self.roots.lock(){roots.insert(root,n);}
    }
    fn retired(&self,root:i64) {if let Ok(mut roots)=self.roots.lock(){roots.remove(&root);}}
}
pub(super) struct Reuse {
    pub(super) resident: Option<super::resident_projection::Resident>,
    revision: Arc<AtomicU64>,
    size_revision: SizeClock,
    pub key: Option<Key>,
    // One bounded successful complete input. A first observation never pays
    // for a speculative full copy; ordinary flat projections preserve it.
    pub seen: Option<Key>,
    #[cfg(test)] pub enabled: bool,
    #[cfg(test)] pub hits: usize,
}
impl Reuse {
    /// Semantic writer clock; provenance-only metadata/selection/sort do not expire totals.
    pub fn folder_size_epoch(&self) -> SizeClock { self.size_revision.clone() }
    pub fn install(db: &Connection) -> Result<Self> {
        db.execute_batch("CREATE TEMP TABLE projection_reuse(seq INTEGER PRIMARY KEY,node INTEGER NOT NULL,depth INTEGER NOT NULL);")
            .map_err(err)?;
        db.execute_batch(super::folder_size_candidates::EPOCH_SCHEMA).map_err(err)?;
        db.execute_batch(super::folder_size_candidates::SIZE_INSERT_TRIGGER).map_err(err)?;
        let size_revision = SizeClock::default();
        let sizes = size_revision.clone();
        let revision = Arc::new(AtomicU64::new(0));
        let observed = revision.clone();
        // Includes every node writer, cascades and rolled-back writes (conservative).
        // Never wrap a dependency revision and accidentally accept stale rows.
        db.update_hook(Some(move |action: rusqlite::hooks::Action, database: &str, table: &str, row: i64| {
            if database == "temp" && table == "folder_size_epoch" {
                sizes.changed(row);
            }
            if database == "temp" && table == "folder_size_retired" {sizes.retired(row);}
            if database == "temp" && table == "folder_size_policy_change" {sizes.target_changed(-row);}
            if database == "main" && table == "node" {
                if !matches!(action,rusqlite::hooks::Action::SQLITE_UPDATE){sizes.target_changed(-row);}
                sizes.target_changed(row);
                let _ = observed.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| Some(n.saturating_add(1)));
            }
        })).map_err(err)?;
        Ok(Self {revision, size_revision, resident: None, key: None, seen: None, #[cfg(test)] enabled: true, #[cfg(test)] hits: 0})
    }
    pub(super) fn node_revision(&self) -> u64 {
        self.revision.load(Ordering::Relaxed)
    }

    pub fn candidate(&self, db: &Connection, panel: u64, root: RowId, options: &ViewOptions) -> rusqlite::Result<Option<Key>> {
        #[cfg(test)] if !self.enabled {return Ok(None);}
        if options.query.is_some() || !options.filter.is_empty() || !options.allowed_file_patterns.is_empty()
            || !matches!(options.sort, SortKey::Name | SortKey::Type | SortKey::Extension | SortKey::Location | SortKey::FullPath) {
            // Metadata display provenance and the separate tag catalog have additional
            // dependencies. Keep their full existing path, including its live functions.
            return Ok(None);
        }
        let revision = self.node_revision();
        if revision == u64::MAX {return Ok(None);}
        // Already-known expansion is still published in bounded batches. Do not
        // replace the retained final tree with each transient expanded prefix.
        if db.query_row("SELECT EXISTS(SELECT 1 FROM work WHERE panel=?)",[panel as i64],|r|r.get::<_,bool>(0))? {return Ok(None);}
        let mut stmt = db.prepare("SELECT e.node,n.state FROM expanded e JOIN node n ON n.id=e.node WHERE e.panel=? ORDER BY e.node LIMIT 4097")?;
        let mut rows = stmt.query([panel as i64])?;
        let mut expanded = Vec::new();
        while let Some(row) = rows.next()? {
            let state: String = row.get(1)?;
            // Only retain a settled tree. Growing scans use the original SQL and do
            // not repeatedly write a throwaway copy of their intermediate projections.
            if !matches!(state_read(state), LoadState::Complete | LoadState::Empty) {return Ok(None);}
            expanded.push(row.get(0)?);
            if expanded.len() > MAX_EXPANDED {return Ok(None);}
        }
        if !expanded.iter().any(|id| *id != root.0) {return Ok(None);}
        let data_version = db.query_row("PRAGMA main.data_version", [], |r| r.get(0))?;
        Ok(Some(Key {root: root.0, revision, data_version, sort: options.sort,
            descending: options.descending, grouping: options.grouping, show_hidden: options.show_hidden, expanded}))
    }
}

#[cfg(test)]
mod pending_validity_tests {
    use super::*;
    fn setup()->(Connection,Reuse){
        let db=Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE node(id INTEGER PRIMARY KEY,parent INTEGER,path BLOB,volume INTEGER,object INTEGER,dir INTEGER,link INTEGER,size INTEGER,modified INTEGER,available INTEGER,state TEXT,details TEXT);INSERT INTO node VALUES(1,NULL,x'6100',7,1,1,0,0,1,1,'null','{}'),(2,1,x'6200',7,2,1,0,0,1,1,'null','{}'),(3,1,x'6300',7,3,1,0,0,1,1,'null','{}');").unwrap();
        let reuse=Reuse::install(&db).unwrap();(db,reuse)
    }
    #[test]
    fn delayed_receipt_survives_sibling_and_root_timestamp_but_not_root_policy(){
        let(db,r)=setup();let c=r.folder_size_epoch();let target=c.retain_target(RowId(2)).unwrap();let root=c.retain_target(RowId(-1)).unwrap();
        for n in 0..20 {db.execute("UPDATE node SET modified=?1 WHERE id=3",[n]).unwrap();db.execute("UPDATE node SET modified=?1 WHERE id=1",[n]).unwrap();}
        assert!(target.valid()&&root.valid());
        db.execute_batch("UPDATE node SET available=0 WHERE id=1;").unwrap();assert!(!root.valid());assert!(target.valid());
        assert_eq!(db.query_row("SELECT count(*) FROM folder_size_policy_change",[],|r|r.get::<_,usize>(0)).unwrap(),0);
    }
    #[test]
    fn target_delete_reinsert_same_row_cannot_revive_receipt(){
        let(db,r)=setup();let c=r.folder_size_epoch();let target=c.retain_target(RowId(2)).unwrap();
        db.execute_batch("DELETE FROM node WHERE id=2;INSERT INTO node VALUES(2,1,x'6200',7,22,1,0,0,1,1,'null','{}');").unwrap();
        assert!(!target.valid());assert!(c.retain_target(RowId(2)).unwrap().valid());assert!(!target.valid());
    }
    #[test]
    fn target_policy_and_rollback_invalidate_conservatively(){
        for sql in ["UPDATE node SET link=1 WHERE id=2","UPDATE node SET available=0 WHERE id=2","UPDATE node SET parent=3 WHERE id=2","BEGIN;UPDATE node SET object=22 WHERE id=2;ROLLBACK"]{
            let(db,r)=setup();let token=r.folder_size_epoch().retain_target(RowId(2)).unwrap();db.execute_batch(sql).unwrap();assert!(!token.valid(),"{sql}");
        }
    }
    #[test]
    fn receipt_slots_are_bounded_and_weakly_reclaimed(){
        let c=SizeClock::default();let mut keep=Vec::new();for n in 1..=128{keep.push(c.retain_target(RowId(n)).unwrap());}
        assert!(c.retain_target(RowId(129)).is_none());drop(keep);assert!(c.retain_target(RowId(129)).is_some());
    }
}
