//! Explicit user budget, or automatic growth protected by the concrete VFS factory.
//! No VACUUM or deletion of retained records.
//! Call only with the Store's storage lease and exclusive writer connection retained.
use crate::guarded_sql::{Connection};
use rusqlite::{OptionalExtension,TransactionBehavior};
use std::path::Path;
pub const DEFAULT_PAGES:u64=131072;
const KEY:&str="main_budget_pages";
const MAX_PAGES:u64=4_294_967_294;
#[derive(Clone,Copy,Debug,PartialEq,Eq,serde::Serialize,serde::Deserialize)]
pub struct Revision { pub configured_pages:Option<u64>, pub effective_pages:u64, pub page_size:u64 }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Budget {pub revision:Revision,pub page_count:u64}
#[derive(Debug)]
pub struct Failure {pub message:String,/// True: stop this writer and reopen; do not retry scans.
 pub close_writer:bool}
impl std::fmt::Display for Failure {fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{write!(f,"{}",self.message)}}
impl std::error::Error for Failure {}
fn fail(e:impl std::fmt::Display)->Failure {Failure{message:e.to_string(),close_writer:false}}
fn fatal(e:impl std::fmt::Display)->Failure {Failure{message:e.to_string(),close_writer:true}}
fn pragma(db:&Connection,name:&str)->Result<u64,Failure>{db.query_row(&format!("PRAGMA {name}"),[],|r|r.get(0)).map_err(fail)}
fn saved(db:&Connection)->Result<Option<u64>,Failure>{
 let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='metadata')",[],|r|r.get(0)).map_err(fail)?;
 if !exists{return Ok(None)}
 let v=db.query_row("SELECT value FROM metadata WHERE key=?",[KEY],|r|r.get::<_,u64>(0)).optional().map_err(fail)?;
 if v.is_some_and(|p|p==0||p>MAX_PAGES){return Err(fail("Invalid saved main index budget; original database retained"))} Ok(v)
}
pub fn inspect(db:&Connection)->Result<Budget,Failure>{Ok(Budget{revision:Revision{configured_pages:saved(db)?,effective_pages:pragma(db,"max_page_count")?,page_size:pragma(db,"page_size")?},page_count:pragma(db,"page_count")?})}
fn set_cap(db:&Connection,pages:u64)->Result<u64,Failure>{
 if pages==0||pages>MAX_PAGES{return Err(fail("Main index page budget is out of range"))}
 db.query_row(&format!("PRAGMA main.max_page_count={pages}"),[],|r|r.get(0)).map_err(fail)
}
/// After schema admission, before migration/schema writes. Replace the hardcoded
/// main max_page_count setting; leave temp.max_page_count unchanged.
pub fn install(db:&Connection)->Result<Budget,Failure>{
 let configured=saved(db)?;let count=pragma(db,"page_count")?;
 // An inherited file can already exceed an explicit quota. Keep that quota
 // visible and cap at the current allocation (SQLite's minimum); do not grow,
 // erase, infer a historical default, or prevent the explicit management opt-in.
 // A migration needing new pages still requires explicit pre-schema recovery.
 let requested=configured.unwrap_or(if db.automatic_growth_ready(){MAX_PAGES}else{DEFAULT_PAGES});
 let actual=set_cap(db,requested)?;
 // SQLite cannot cap an already-larger legacy DB below its allocated pages.
 if actual!=requested.max(count){return Err(fatal("Main index budget restore was not confirmed"))}
 inspect(db)
}
/// Explicit user change only. Caller must pass the exact last displayed revision.
/// PRAGMA is connection state, not transactionally rolled back: restore it explicitly
/// after every failed metadata transaction. A fatal result forbids further writes.
pub fn change(db:&mut Connection,expected:Revision,bytes:u64)->Result<Budget,Failure>{
 if db.must_close(){return Err(fatal(format!("Writer outcome is unknown; no budget SQL permitted: {:?}",db.last_failure())))}
 if !db.is_autocommit(){return Err(fail("Budget change requires an idle writer transaction"))}
 let old=inspect(db)?;
 if old.revision!=expected{return Err(fail("Index budget changed; refresh before applying"))}
 if bytes==0||bytes%expected.page_size!=0{return Err(fail("Budget must be a nonzero whole number of database pages"))}
 let pages=bytes/expected.page_size;
 if pages<old.page_count{return Err(fail("Budget cannot be below current allocated database pages"))}
 if pages>MAX_PAGES{return Err(fail("Budget exceeds SQLite's page limit"))}
 let changed=(||->Result<(),Failure>{
  if set_cap(db,pages)?!=pages{return Err(fail("Requested main index budget was not accepted"))}
  let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(fail)?;
  tx.execute("INSERT INTO metadata(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",rusqlite::params![KEY,pages]).map_err(fail)?;
  tx.commit().map_err(fail)?;Ok(())
 })();
 if let Err(error)=changed {
  // The guarded transaction has already explicitly rolled back or quarantined
  // the writer. Never issue recovery SQL after Unknown or infer rollback from idle.
  if db.must_close(){return Err(fatal(format!("Budget outcome is unknown; close without restoration SQL: {error}; {:?}",db.last_failure())))}
  if !db.is_autocommit(){return Err(fatal(format!("Budget transaction still active; close writer: {error}")))}
  let persisted=saved(db);
  if db.must_close(){return Err(fatal(format!("Budget verification failed; close without restoration SQL: {error}; {:?}",db.last_failure())))}
  let restored=set_cap(db,old.revision.effective_pages);
  if db.must_close(){return Err(fatal(format!("Budget restoration outcome is unknown; close writer: {error}; {:?}",db.last_failure())))}
  if persisted.as_ref().ok()!=Some(&old.revision.configured_pages)||restored.ok()!=Some(old.revision.effective_pages){
   return Err(fatal(format!("Budget change failed and prior state could not be confirmed; close and reopen writer: {error}")))
  }
  return Err(error)
 }
 let now=inspect(db).map_err(|e|fatal(format!("Budget commit completed but verification failed: {e}")))?;
 if now.revision.configured_pages!=Some(pages)||now.revision.effective_pages!=pages{return Err(fatal("Budget commit/connection mismatch; close and reopen writer"))}
 Ok(now)
}
/// Explicit user opt-in only. Missing policy and every Some(pages) remain
/// distinct; in particular 131072 is never guessed to be an old default.
/// Preserve the previous explicit quota in metadata for inspection/rollback.
/// Automatic allocation safety must already be installed by the native factory.
pub fn use_automatic(db:&mut Connection,expected_budget_bytes:u64)->Result<Budget,Failure>{
 use_automatic_inner(db,expected_budget_bytes,false)
}
/// Startup recovery only: atomically retain a migration-pending marker with the policy change.
pub(crate) fn use_automatic_pending(db:&mut Connection,expected_budget_bytes:u64)->Result<Budget,Failure>{
 use_automatic_inner(db,expected_budget_bytes,true)
}
fn use_automatic_inner(db:&mut Connection,expected_budget_bytes:u64,pending:bool)->Result<Budget,Failure>{
 const PREVIOUS_KEY:&str="main_budget_pages_previous";
 if db.must_close(){return Err(fatal(format!("Unknown writer outcome; no policy SQL permitted: {:?}",db.last_failure())))}
 if !db.automatic_growth_ready(){return Err(fail("Automatic capacity requires verified native storage protection"))}
 if !db.is_autocommit(){return Err(fail("Capacity policy change requires an idle writer transaction"))}
 let old=inspect(db)?;
 if old.budget_bytes()!=Some(expected_budget_bytes){return Err(fail("Displayed storage capacity changed; refresh before opting into automatic capacity"))}
 if !pending&&old.revision.configured_pages.is_none()&&old.revision.effective_pages==MAX_PAGES{return Ok(old)}
 let changed=(||->Result<(),Failure>{
  if set_cap(db,MAX_PAGES)?!=MAX_PAGES{return Err(fail("Automatic engine ceiling was not accepted"))}
  let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(fail)?;
  if let Some(pages)=old.revision.configured_pages {
   tx.execute("INSERT INTO metadata(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",rusqlite::params![PREVIOUS_KEY,pages]).map_err(fail)?;
  }
  if pending {
   tx.execute("INSERT INTO metadata(key,value) VALUES('startup_auto_pending',1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[]).map_err(fail)?;
  }
  tx.execute("DELETE FROM metadata WHERE key=?",[KEY]).map_err(fail)?;
  if pending {
   let recorded=tx.query_row("SELECT value FROM metadata WHERE key='startup_auto_pending'",[],|r|r.get::<_,u64>(0)).optional().map_err(fail)?;
   if recorded!=Some(1){return Err(fail("Startup pending marker was not recorded; policy unchanged"))}
  }
  tx.commit().map_err(fail)?;Ok(())
 })();
 if let Err(primary)=changed {
  if db.must_close(){return Err(fatal(format!("Automatic policy outcome is unknown; close without restoration SQL: {primary}; {:?}",db.last_failure())))}
  if !db.is_autocommit(){return Err(fatal(format!("Policy transaction remains active; close writer: {primary}")))}
  let persisted=saved(db);
  if db.must_close(){return Err(fatal(format!("Policy verification failed; no restoration SQL: {primary}; {:?}",db.last_failure())))}
  let restored=set_cap(db,old.revision.effective_pages);
  if db.must_close()||persisted.as_ref().ok()!=Some(&old.revision.configured_pages)||restored.ok()!=Some(old.revision.effective_pages){return Err(fatal(format!("Prior explicit policy/cap could not be confirmed; close writer: {primary}")))}
  return Err(primary)
 }
 let now=inspect(db).map_err(|e|fatal(format!("Automatic policy committed but verification failed: {e}")))?;
 if now.revision.configured_pages.is_some()||now.revision.effective_pages!=MAX_PAGES{return Err(fatal("Automatic policy commit/connection mismatch; close writer"))}
 if let Some(previous)=old.revision.configured_pages {
  let retained=db.query_row("SELECT value FROM metadata WHERE key=?",[PREVIOUS_KEY],|r|r.get::<_,u64>(0)).map_err(|e|fatal(format!("Previous quota audit verification failed: {e}")))?;
  if retained!=previous{return Err(fatal("Previous quota audit does not match; close writer"))}
 }
 Ok(now)
}

/// Main-budget UI/API in bytes. Both persisted policy and live cap must match.
/// Cache must be the actor's already identity-bound directory, never user input.
pub fn set_budget(db:&mut Connection,cache:&Path,expected_budget_bytes:u64,new_budget_bytes:u64)->Result<Budget,Failure>{
 let old=inspect(db)?;let r=old.revision;
 if !displayed_revision_matches_with_mode(old,expected_budget_bytes,db.automatic_growth_ready()){return Err(fail("Saved/live index budget changed or disagrees; refresh before applying"))}
 // This policy leaves breathing room for metadata and SQLite recovery; it is
 // not a promised upper bound for WAL or unrelated writers on the cache volume.
 admit_budget_change(sample_space(cache)?,expected_budget_bytes,new_budget_bytes,r.page_size)?;
 change(db,r,new_budget_bytes)
}
/// A legacy database may already exceed the historical default. SQLite then
/// reports its allocated page count as the effective cap. Permit only this exact
/// displayed inherited state; an unexplained cap change is still stale/refused.
fn displayed_revision_matches(budget:Budget,expected_bytes:u64)->bool {displayed_revision_matches_with_mode(budget,expected_bytes,false)}
fn displayed_revision_matches_with_mode(budget:Budget,expected_bytes:u64,protected_automatic:bool)->bool {
 let r=budget.revision;
 if r.effective_pages.checked_mul(r.page_size)!=Some(expected_bytes){return false;}
 match r.configured_pages {
  Some(saved)=>saved==r.effective_pages,
  None=>r.effective_pages==(if protected_automatic{MAX_PAGES}else{DEFAULT_PAGES}).max(budget.page_count),
 }
}
/// Minimum free-space admission for an explicit capacity increase. Existing
/// main/WAL/SHM bytes are already reflected in available_bytes and are not
/// subtracted twice. This does not reserve disk space or guarantee future writes.
pub fn admit_budget_change(space:Space,old_budget_bytes:u64,new_budget_bytes:u64,page_size:u64)->Result<(),Failure>{
 let growth=new_budget_bytes.saturating_sub(old_budget_bytes);
 let metadata_allowance=page_size.checked_mul(8).ok_or_else(||fail("Budget metadata allowance overflow"))?;
 let allowance=growth.checked_add(metadata_allowance).ok_or_else(||fail("Budget growth reservation overflow"))?;
 admit_write(space,64*1024*1024,allowance)
}
impl Budget {
 pub fn main_bytes(&self)->Option<u64>{self.page_count.checked_mul(self.revision.page_size)}
 pub fn budget_bytes(&self)->Option<u64>{self.revision.effective_pages.checked_mul(self.revision.page_size)}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Space {pub available_bytes:u64,pub main_bytes:u64,pub wal_bytes:u64,pub shm_bytes:u64}
impl Space {pub fn allocated_files_bytes(&self)->Option<u64>{self.main_bytes.checked_add(self.wal_bytes)?.checked_add(self.shm_bytes)}}
/// Available space already excludes existing files: do not subtract WAL twice.
/// A reservation is a conservative admission policy, NOT a guarantee against
/// concurrent external disk use or SQLite write amplification. Enforce SQL errors
/// transactionally, latch terminal failure, and never loop automatic rescans.
pub fn admit_write(space:Space,reserve_bytes:u64,next_write_allowance:u64)->Result<(),Failure>{
 let need=reserve_bytes.checked_add(next_write_allowance).ok_or_else(||fail("Disk reservation overflow"))?;
 if space.allocated_files_bytes().is_none(){return Err(fail("Index file size accounting overflow"))}
 if space.available_bytes<need{return Err(fail(format!("Insufficient cache-volume free space: available={}, reserve={}, next_write_allowance={}, main={}, WAL={}, SHM={}; prior committed index retained",space.available_bytes,reserve_bytes,next_write_allowance,space.main_bytes,space.wal_bytes,space.shm_bytes)))} Ok(())
}
pub const MINIMUM_RESERVE_BYTES:u64=64*1024*1024;
pub const TEMP_ALLOWANCE_BYTES:u64=512*1024*1024;
/// Deliberately conservative admission, not a hard upper bound. Repeated WAL
/// spills, sorter temporary files and other processes can exceed this estimate.
/// The caller must still rollback SQL failures and latch a terminal scan failure.
pub fn batch_allowance(max_pages:u64,page_size:u64,main_file_bytes:u64)->Result<u64,Failure>{
 if max_pages==0||page_size==0{return Err(fail("Invalid batch storage budget"))}
 let main_budget=max_pages.checked_mul(page_size).ok_or_else(||fail("Main budget multiplication overflow"))?;
 let main_growth=main_budget.saturating_sub(main_file_bytes);
 let frame_size=page_size.checked_add(24).ok_or_else(||fail("WAL frame size overflow"))?;
 let wal_pass=max_pages.checked_mul(frame_size).and_then(|n|n.checked_add(32)).ok_or_else(||fail("WAL allowance overflow"))?;
 main_growth.checked_add(wal_pass).and_then(|n|n.checked_add(TEMP_ALLOWANCE_BYTES)).ok_or_else(||fail("Batch storage allowance overflow"))
}
/// Pure policy entrypoint also permits explicit test-only low-space samples.
/// Existing file bytes are included in available already, not subtracted again.
pub fn admit_batch_samples(max_pages:u64,page_size:u64,space:Space,temp_available_bytes:u64)->Result<(),Failure>{
 let allowance=batch_allowance(max_pages,page_size,space.main_bytes)?;
 admit_write(space,MINIMUM_RESERVE_BYTES,allowance)?;
 let temp_required=TEMP_ALLOWANCE_BYTES.checked_add(MINIMUM_RESERVE_BYTES).ok_or_else(||fail("Temporary storage reservation overflow"))?;
 if temp_available_bytes<temp_required{return Err(fail(format!("Insufficient temporary-volume free space: available={temp_available_bytes}, required={temp_required}; prior committed index retained")))} Ok(())
}
/// Invoke before the real Scan::Batch transaction only for persistent Stores.
/// Private in-memory actors MUST skip this disk policy. Query volume capacity
/// only for TEMP, never enumerate or read TEMP contents. When both directories
/// share a volume these are two predicates against free space, not two debits;
/// cache's allowance already includes one temporary allowance.
pub fn admit_batch(db:&Connection,cache:&Path)->Result<(),Failure>{
 // Only the concrete native factory can grant this capability. Per-batch
 // encoded-work admission and per-allocation VFS checks replace max-page
 // WAL estimation; an arbitrary connection cannot bypass the old policy.
 if db.automatic_growth_ready(){return Ok(())}
 let b=inspect(db)?;
 let space=sample_space(cache)?;
 let temp_available=available(&std::env::temp_dir())?;
 admit_batch_samples(b.revision.effective_pages,b.revision.page_size,space,temp_available)
}
/// Metadata only for the bound cache's three SQLite files. Never reads content.
pub fn sample_space(cache:&Path)->Result<Space,Failure>{
 fn length(path:&Path)->Result<u64,Failure>{match std::fs::symlink_metadata(path){
  Ok(m)=>{#[cfg(windows)] {use std::os::windows::fs::MetadataExt;if m.file_attributes()&0x400!=0{return Err(fail("Index sidecar is a reparse point"))}}
   if !m.is_file()||m.file_type().is_symlink(){return Err(fail("Index sidecar is not an ordinary file"))} Ok(m.len())},
  Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(0),Err(e)=>Err(fail(e))}}
 let available_bytes=available(cache)?;
 Ok(Space{available_bytes,main_bytes:length(&cache.join("index-v4.sqlite"))?,wal_bytes:length(&cache.join("index-v4.sqlite-wal"))?,shm_bytes:length(&cache.join("index-v4.sqlite-shm"))?})
}
#[cfg(windows)]
fn available(cache:&Path)->Result<u64,Failure>{
 use std::os::windows::ffi::OsStrExt;
 #[link(name="kernel32")] unsafe extern "system" {fn GetDiskFreeSpaceExW(path:*const u16,available:*mut u64,total:*mut u64,free:*mut u64)->i32;}
 let mut path=cache.as_os_str().encode_wide().collect::<Vec<_>>();if path.contains(&0){return Err(fail("NUL in cache path"))}path.push(0);
 let mut bytes=0;let ok=unsafe{GetDiskFreeSpaceExW(path.as_ptr(),&mut bytes,std::ptr::null_mut(),std::ptr::null_mut())};
 if ok==0{Err(fail(std::io::Error::last_os_error()))}else{Ok(bytes)}
}
#[cfg(not(windows))]
fn available(_cache:&Path)->Result<u64,Failure>{Err(fail("Cache-volume free-space query is unavailable"))}
#[cfg(test)]
#[path="storage_budget_tests.rs"] mod tests;

/// After a failed writer operation, confirm that no transaction survives.
/// This does not make an ambiguous commit successful or persist failure state.
/// A fatal return requires cancelling producers and dropping the writer before
/// any cleanup, metadata write or automatic retry can use the connection.
pub fn confirm_failed_transaction(db: &Connection) -> Result<(), Failure> {
    if db.must_close() {
        return Err(fatal(format!("Unknown writer outcome; close without recovery SQL: {:?}", db.last_failure())));
    }
    // Liveness check only, never transaction outcome evidence. The guarded
    // Transaction owner must perform rollback and preserve its native failure.
    if !db.is_autocommit() {
        return Err(fatal("An owned transaction remains active; its owner must roll back or close"));
    }
    Ok(())
}
fn confirm_failure_with(mut idle: impl FnMut() -> bool, mut rollback: impl FnMut() -> bool) -> Result<(), Failure> {
    if idle() { return Ok(()); }
    let rolled_back = rollback();
    if !rolled_back || !idle() {
        return Err(fatal("索引写入失败且无法确认回滚；写入器必须关闭。已提交记录保留，释放磁盘空间后重新打开索引并核验恢复状态"));
    }
    Ok(())
}

#[cfg(test)]
mod failure_boundary_tests {
    use super::*;
    #[test]
    fn failed_transaction_confirmation_keeps_committed_rows() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE p(x); INSERT INTO p VALUES(1);").unwrap();
        let tx=db.unchecked_transaction().unwrap();tx.execute("INSERT INTO p VALUES(2)",[]).unwrap();
        assert!(confirm_failed_transaction(&tx).unwrap_err().close_writer);
        tx.rollback().unwrap();
        confirm_failed_transaction(&db).unwrap();
        assert!(db.is_autocommit());
        assert_eq!(db.query_row("SELECT sum(x) FROM p", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    }
    #[test]
    fn confirmation_does_not_rewrite_completed_transaction() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE p(x); INSERT INTO p VALUES(7);").unwrap();
        confirm_failed_transaction(&db).unwrap();
        assert_eq!(db.query_row("SELECT x FROM p", [], |r| r.get::<_, i64>(0)).unwrap(), 7);
    }
    #[test]
    fn failed_rollback_requires_writer_close() {
        let failure = confirm_failure_with(|| false, || false).unwrap_err();
        assert!(failure.close_writer);
    }
    #[test]
    fn successful_rollback_without_idle_connection_requires_close() {
        let failure = confirm_failure_with(|| false, || true).unwrap_err();
        assert!(failure.close_writer);
    }
    #[test]
    fn idle_connection_does_not_issue_rollback() {
        confirm_failure_with(|| true, || panic!("must not rollback an idle connection")).unwrap();
    }
    #[test]
    fn sqlite_full_keeps_prior_rows_or_closes_on_unknown() {
        super::tests::isolated_case(concat!(module_path!(),"::sqlite_full_keeps_prior_rows_or_closes_on_unknown"),|| {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE p(x BLOB); CREATE TABLE c(x); INSERT INTO c VALUES(7); INSERT INTO p VALUES(zeroblob(32)); PRAGMA max_page_count=16;").unwrap();
        let tx=db.unchecked_transaction().unwrap();tx.execute("UPDATE c SET x=8",[]).unwrap();
        let error = tx.execute("INSERT INTO p VALUES(zeroblob(1048576))", []).unwrap_err();
        assert!(matches!(error, rusqlite::Error::SqliteFailure(ref e, _) if e.code == rusqlite::ErrorCode::DiskFull));
        assert_eq!(tx.last_failure().unwrap().end,crate::guarded_sql::End::PendingRollback);
        let rollback=tx.rollback();let failure=db.last_failure().unwrap();
        assert_eq!(failure.phase,crate::guarded_sql::Phase::Dml);assert_eq!(failure.extended_code,Some(rusqlite::ffi::SQLITE_FULL));
        if let Err(rollback_error)=rollback {
            assert_eq!(failure.end,crate::guarded_sql::End::Unknown);assert!(failure.rollback.is_some(),"{rollback_error}");assert!(db.must_close());
            assert!(confirm_failed_transaction(&db).unwrap_err().close_writer);
            assert!(db.query_row("SELECT x FROM c",[],|r|r.get::<_,i64>(0)).is_err());
            return;
        }
        assert_eq!(failure.end,crate::guarded_sql::End::RolledBack);assert!(!db.must_close());
        confirm_failed_transaction(&db).unwrap();
        assert_eq!(db.query_row("SELECT x FROM c", [], |r| r.get::<_, i64>(0)).unwrap(), 7);
        assert_eq!(db.query_row("SELECT count(*) FROM p", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_eq!(db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
        });
    }

}
