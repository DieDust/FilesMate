//! A cursor is usable only with the completed metadata epoch it proves.
use super::*;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Checkpoint {
    version: u32,
    pub root: LocatedFile,
    pub epoch: i64,
    pub cursor: ntfs_backend::Cursor,
}
const CHECKPOINT_BYTES: usize = 256 * 1024;
pub fn load(store: &Store, root: &LocatedFile) -> Result<Option<Checkpoint>, String> {
    if !store.read_scope.volume_allowed() { return Ok(None); }
    // Materialize owned values and close the result stream before further SQL.
    let (checkpoint_json, saved_json, epoch, state) = {
        let mut q = store.db.prepare("SELECT c.json,r.entry,r.epoch,r.state FROM cursor_checkpoint c JOIN roots r ON r.path=c.root WHERE c.root=? AND length(c.json)<=? AND NOT EXISTS(SELECT 1 FROM index_dirty d WHERE d.root=c.root)").map_err(error)?;
        let mut rows = q
            .query(params![raw(&root.path), CHECKPOINT_BYTES])
            .map_err(error)?;
        let Some(row) = rows.next().map_err(error)? else {
            return Ok(None);
        };
        (
            row.get::<_, String>(0).map_err(error)?,
            row.get::<_, String>(1).map_err(error)?,
            row.get::<_, i64>(2).map_err(error)?,
            row.get::<_, String>(3).map_err(error)?,
        )
    };
    let c: Checkpoint = serde_json::from_str(&checkpoint_json).map_err(error)?;
    let saved: LocatedFile = serde_json::from_str(&saved_json).map_err(error)?;
    if c.version != 1
        || c.root != *root
        || saved != *root
        || c.epoch != epoch
        || !matches!(state.as_str(), "Complete" | "Empty")
        || c.cursor.next_usn < 0
        || c.cursor.volume.filesystem != "NTFS"
        || c.cursor.volume.guid.is_empty()
    {
        return Ok(None);
    }
    let invalid: usize = store
        .db
        .query_row(
            "SELECT count(*) FROM entry WHERE root=? AND (epoch!=? OR refresh!=0)",
            params![raw(&root.path), epoch],
            |r| r.get(0),
        )
        .map_err(error)?;
    if invalid != 0 {
        return Ok(None);
    }
    Ok(Some(c))
}
#[derive(Debug)]
pub enum ProofFailure { NotStarted(String), Write(write_outcome::Failure) }
impl ProofFailure {
    pub fn must_close(&self)->bool {matches!(self,Self::Write(f) if f.must_close())}
}
impl std::fmt::Display for ProofFailure {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {
        match self {Self::NotStarted(message)=>write!(f,"{message}"),Self::Write(error)=>write!(f,"{error}")}
    }
}
pub fn persist(store:&mut Store,root:&Path,cursor:&ntfs_backend::Cursor)->Result<(),ProofFailure>{
    persist_with_commit(store,root,cursor,|tx|tx.commit())
}
fn persist_with_commit<'c>(store:&'c mut Store,root:&Path,cursor:&ntfs_backend::Cursor,commit:impl FnOnce(crate::guarded_sql::Transaction<'c>)->rusqlite::Result<()>)->Result<(),ProofFailure>{
    if !store.read_scope.volume_allowed(){return Err(ProofFailure::NotStarted("Private index cannot persist a volume cursor".into()));}
    if cursor.next_usn<0{return Err(ProofFailure::NotStarted("USN游标不能为负数".into()));}
    write_outcome::batch_with_commit(&mut store.db,|tx| {
    let (text, epoch, state): (String, i64, String) = tx
        .query_row(
            "SELECT entry,epoch,state FROM roots WHERE path=?",
            [raw(root)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        ?;
    if !matches!(state.as_str(), "Complete" | "Empty") {
        return Err(rusqlite::Error::ToSqlConversionFailure("未完成的元数据不能提交USN恢复证明".into()));
    }
    let file: LocatedFile = serde_json::from_str(&text).map_err(|e|rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    if file.path != root {
        return Err(rusqlite::Error::ToSqlConversionFailure("游标根位置与元数据不符".into()));
    }
    let invalid: usize = tx
        .query_row(
            "SELECT count(*) FROM entry WHERE root=? AND (epoch!=? OR refresh!=0)",
            params![raw(root), epoch],
            |r| r.get(0),
        )
        ?;
    if invalid != 0 {
        return Err(rusqlite::Error::ToSqlConversionFailure("尚有未提交元数据；游标未前移".into()));
    }
    let checkpoint = Checkpoint {
        version: 1,
        root: file,
        epoch,
        cursor: cursor.clone(),
    };
    let json = serde_json::to_string(&checkpoint).map_err(|e|rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    if json.len() > CHECKPOINT_BYTES {
        return Err(rusqlite::Error::ToSqlConversionFailure("游标恢复证明超过预算，未截断".into()));
    }
    let volume = serde_json::to_string(&cursor.volume).map_err(|e|rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    tx.execute(
        "INSERT OR REPLACE INTO volume_cursor VALUES(?,?,?,?)",
        params![
            raw(root),
            volume,
            cursor.journal_id.to_string(),
            cursor.next_usn
        ],
    )
    ?;
    tx.execute(
        "INSERT OR REPLACE INTO cursor_checkpoint VALUES(?,?)",
        params![raw(root), json],
    )
    ?;
    // Only the transaction that validates completed metadata and writes both
    // cursor records may retire the persistent dirty barrier. FULL/IOERR rolls
    // this deletion back together with the proof; a later entry write re-arms it.
    tx.execute("DELETE FROM index_dirty WHERE root=?", [raw(root)])?;
        Ok(())
    },commit).map(|_|()).map_err(ProofFailure::Write)
}

/// Called only after a native identity/journal continuity proof, never for cached rows alone.
pub fn promote(
    store: &mut Store,
    root: &LocatedFile,
    previous: i64,
    current: i64,
    changed: &[PathBuf],
) -> Result<(), ProofFailure> {
    if !store.read_scope.volume_allowed() { return Err(ProofFailure::NotStarted("Private index cannot promote journal recovery".into())); }
    if current <= previous || changed.len() > 1024 {
        return Err(ProofFailure::NotStarted("恢复代次/增量范围无效".into()));
    }
    write_outcome::batch(&mut store.db, |tx| {
    let invalid: usize = tx
        .query_row(
            "SELECT count(*) FROM entry WHERE root=? AND (epoch!=? OR refresh!=0)",
            params![raw(&root.path), previous],
            |r| r.get(0),
        )
        ?;
    if invalid != 0 {
        return Err(rusqlite::Error::ToSqlConversionFailure("恢复期间元数据已变，重新枚举".into()));
    }
    for path in changed {
        let k = key(path);
        if k != key(&root.path) && !k.starts_with(&(key(&root.path) + "\\")) {
            return Err(rusqlite::Error::ToSqlConversionFailure("增量路径超出已验证根".into()));
        }
        range_mutation::apply(&tx,range_mutation::Selection::PathRange{root:raw(&root.path),key:k,pattern:format!("{}\\\\%",escape_like(&key(path)))},range_mutation::Change::Refresh(-1))?;
    }
    range_mutation::apply(&tx,range_mutation::Selection::CleanEpoch{root:raw(&root.path),epoch:previous},range_mutation::Change::Epoch(current))
    ?;
    tx.execute(
        "UPDATE roots SET state=? WHERE path=? AND epoch=?",
        params![
            if changed.is_empty() {
                "Complete"
            } else {
                "Loading"
            },
            raw(&root.path),
            current
        ],
    )
    ?;
    // Even an empty root has no entry triggers. Explicitly invalidate BOTH
    // proof rows and arm dirty in this same promotion transaction.
    tx.execute("INSERT OR IGNORE INTO index_dirty(root) VALUES(?)",[raw(&root.path)])?;
    tx.execute("DELETE FROM volume_cursor WHERE root=?",[raw(&root.path)])?;
    // A crash before all delta metadata commits cannot reuse the old proof.
    tx.execute(
        "DELETE FROM cursor_checkpoint WHERE root=?",
        [raw(&root.path)],
    )
    ?;
        Ok(())
    }).map(|_|()).map_err(ProofFailure::Write)
}

#[cfg(all(test,windows))]
mod checkpoint_boundary_tests {
    use super::*;
    fn injected_error()->rusqlite::Error {
        rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(10),Some("injected checkpoint COMMIT result".into()))
    }
    fn case(commit_before_error:bool){
        let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root required"));
        let fixture=base.join(format!("checkpoint-boundary-{}-{}-{}",std::process::id(),commit_before_error,std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&fixture).unwrap();
        let cache=fixture.join("cache");std::fs::create_dir(&cache).unwrap();
        let mut store=Store::open(&cache).unwrap();
        let mut roots=HashMap::new();
        for name in ["one","two"]{
            let path=fixture.join(name);std::fs::create_dir(&path).unwrap();
            register(&store,&mut roots,path.clone()).unwrap();
            let r=roots.values_mut().find(|r|r.file.path.file_name()==path.file_name()).unwrap();
            let path=r.file.path.clone();
            r.state=LoadState::Complete;r.queued=false;
            r.cursor=Some(ntfs_backend::Cursor{
                volume:fm_platform_windows::ntfs::Volume{mount:path.clone(),guid:"owned-proof-format-fixture".into(),serial:r.file.id.volume as u64,filesystem:"NTFS".into()},
                journal_id:7,next_usn:10,
            });
            store.db.execute("UPDATE roots SET state='Complete' WHERE path=?",[raw(&path)]).unwrap();
            store.db.execute("INSERT OR IGNORE INTO index_dirty(root) VALUES(?)",[raw(&path)]).unwrap();
        }
        let mut called=Vec::new();
        // This is the SAME multi-root dispatcher used by the actor. A second
        // root callback cannot run after the first ambiguous checkpoint commit.
        let result=checkpoint_ready(&mut roots,|path,cursor|{
            called.push(path.to_path_buf());
            persist_with_commit(&mut store,path,cursor,|tx|{
                if commit_before_error{tx.commit()?;}else{tx.rollback()?;}
                Err(injected_error())
            })
        });
        let failure=result.unwrap_err();assert!(failure.must_close());
        let ProofFailure::Write(failure)=failure else{panic!("typed write failure required")};
        assert_eq!(failure.phase,write_outcome::Phase::Commit);assert_eq!(failure.sqlite_extended_code(),Some(10));
        assert_eq!(called.len(),1);assert!(roots.values().all(|r|r.journal.is_none()));
        let first=roots[&called[0]].file.clone();
        let other=roots.values().find(|r|r.file.path!=first.path).unwrap().file.clone();
        assert!(roots[&other.path].cursor.is_some(),"second root callback must not consume its cursor");
        drop(store); // No additional writer SQL on the uncertain connection.
        let store=Store::open(&cache).unwrap();
        let count=|table:&str,path:&Path|->i64{store.db.query_row(&format!("SELECT count(*) FROM {table} WHERE root=?"),[raw(path)],|r|r.get(0)).unwrap()};
        assert_eq!(count("cursor_checkpoint",&first.path),i64::from(commit_before_error));
        assert_eq!(count("volume_cursor",&first.path),i64::from(commit_before_error));
        assert_eq!(count("index_dirty",&first.path),i64::from(!commit_before_error));
        assert_eq!(count("cursor_checkpoint",&other.path),0);assert_eq!(count("volume_cursor",&other.path),0);assert_eq!(count("index_dirty",&other.path),1);
        assert_eq!(load(&store,&first).unwrap().is_some(),commit_before_error);
        assert_eq!(store.db.query_row("PRAGMA quick_check",[],|r|r.get::<_,String>(0)).unwrap(),"ok");
        // Real registration path: dirty means rescan allowed, not permanent pause.
        // A structurally valid proof is only queued for native continuity checking;
        // the synthetic journal identity here does not assert native USN validity.
        let mut reopened=HashMap::new();register(&store,&mut reopened,first.path.clone()).unwrap();
        let registered=&reopened[&first.path];
        assert_eq!(registered.recovery.is_some(),commit_before_error);
        assert_eq!(registered.queued,!commit_before_error);
        assert!(matches!(registered.state,LoadState::Loading));
        assert!(registered.cursor.is_none()&&registered.journal.is_none());
        // Empty-root registration changes root epoch/state without entry triggers.
        // The epoch/state checks still reject the old checkpoint after registration.
        assert!(load(&store,&first).unwrap().is_none());
        println!("CHECKPOINT_BOUNDARY fixture={} commit_before_error={} callbacks=1 root_state=Loading native_continuity_tested=false",fixture.display(),commit_before_error);
    }
    #[test]
    fn committed_checkpoint_error_stops_next_root_and_reopens_matching_proofs(){case(true);}
    #[test]
    fn uncommitted_checkpoint_error_stops_next_root_and_reopens_dirty_rescan(){case(false);}
}
