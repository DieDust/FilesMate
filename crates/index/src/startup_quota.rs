//! Pre-migration explicit-policy review. Caller retains the exclusive owner and
//! storage identity lease. Never call mutation APIs for InspectStore/private scope.
use crate::{guarded_sql::Connection,storage_budget::{self,Budget,Failure}};
use rusqlite::{OptionalExtension,TransactionBehavior};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Reason {ExplicitReview,Exhausted,AutoMigrationPending}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Review {pub schema:u32,pub budget:Budget,pub reason:Reason}
#[derive(Debug)]
pub struct Permit {configured:Option<u64>,automatic:bool}
fn failure(db:&Connection,e:impl std::fmt::Display)->Failure {Failure{message:e.to_string(),close_writer:db.must_close()}}
fn healthy(db:&Connection)->Result<(),Failure>{
 if db.must_close(){return Err(failure(db,"Unknown writer outcome; startup policy SQL forbidden"))} Ok(())
}
fn writable(db:&Connection)->Result<(),Failure>{healthy(db)?;if !db.automatic_growth_ready(){return Err(failure(db,"Startup recovery requires verified storage protection"))}Ok(())}
fn marker(db:&Connection,key:&str)->Result<Option<u64>,Failure>{
 db.query_row("SELECT value FROM metadata WHERE key=?",[key],|r|r.get::<_,u64>(0)).optional().map_err(|e|failure(db,e))
}
fn schema(db:&Connection)->Result<Option<u32>,Failure>{
 healthy(db)?;
 let tables:u64=db.query_row("SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",[],|r|r.get(0)).map_err(|e|failure(db,e))?;
 if tables==0{return Ok(None)}
 let version=marker(db,"schema")?.ok_or_else(||failure(db,"Missing index schema; original database retained"))?;
 if version!=4&&version!=5{return Err(failure(db,"Unsupported index schema; original database retained"))}
 // Structural validation only: no migration, settings script, or schema writes.
 for sql in ["SELECT id,path,parent,root,epoch,json,namekey,pathkey,scopepath,ext,dir,size,modified,identity,refresh,pathtext FROM entry LIMIT 0","SELECT path,entry,epoch,state FROM roots LIMIT 0","SELECT root,volume,journal,next_usn FROM volume_cursor LIMIT 0","SELECT root,json FROM cursor_checkpoint LIMIT 0","SELECT root,mode,reason,volume FROM backend LIMIT 0","SELECT rowid,namekey FROM entry_fts LIMIT 0"] {db.prepare(sql).map_err(|e|failure(db,e))?;}
 Ok(Some(version as u32))
}
pub fn inspect(db:&Connection)->Result<Option<Review>,Failure>{
 let Some(schema)=schema(db)? else{return Ok(None)};
 let budget=storage_budget::inspect(db)?;
 let pending=marker(db,"startup_auto_pending")?;
 if pending.is_some_and(|v|v!=1){return Err(failure(db,"Invalid startup automatic pending marker"))}
 let reviewed=marker(db,"startup_quota_review_v1")?;
 if reviewed.is_some_and(|v|v==0||v>4_294_967_294){return Err(failure(db,"Invalid startup quota review marker"))}
 let reason=if pending==Some(1){Some(Reason::AutoMigrationPending)}else if let Some(pages)=budget.revision.configured_pages {
  if reviewed!=Some(pages){Some(Reason::ExplicitReview)}else if budget.page_count>=pages{Some(Reason::Exhausted)}else{None}
 }else{None};
 Ok(reason.map(|reason|Review{schema,budget,reason}))
}
/// Validation only. This is not proof that migration or marker commit succeeded.
pub fn keep_quota_and_retry(db:&Connection,expected_budget_bytes:u64)->Result<Permit,Failure>{
 writable(db)?;
 if !db.is_autocommit(){return Err(failure(db,"Startup policy requires an idle writer"))}
 let budget=storage_budget::inspect(db)?;
 if budget.budget_bytes()!=Some(expected_budget_bytes)||budget.revision.configured_pages.is_none(){return Err(failure(db,"Explicit quota changed; refresh recovery status"))}
 if budget.page_count>=budget.revision.configured_pages.unwrap(){return Err(failure(db,"Explicit quota is exhausted; choose automatic capacity before attempting schema growth"))}
 Ok(Permit{configured:budget.revision.configured_pages,automatic:false})
}
/// Explicit recovery action only: before any quota mutation, transition a legacy
/// journal through the existing guarded WAL bootstrap. No policy relaxation.
/// A read-only recovery status does not call this function.
pub fn prepare_automatic(db:&mut Connection,expected_budget_bytes:u64)->Result<Permit,Failure>{
 writable(db)?;
 let budget=storage_budget::inspect(db)?;
 if budget.budget_bytes()!=Some(expected_budget_bytes){return Err(failure(db,"Displayed recovery revision changed; refresh before mutation"))}
 let mode=db.query_row("PRAGMA journal_mode",[],|r|r.get::<_,String>(0)).map_err(|e|failure(db,e))?;
 if !mode.eq_ignore_ascii_case("wal") {
  let mode=db.query_row("PRAGMA journal_mode=WAL",[],|r|r.get::<_,String>(0)).map_err(|e|failure(db,e))?;
  if !mode.eq_ignore_ascii_case("wal"){return Err(failure(db,"Protected WAL bootstrap was not accepted"))}
 }
 use_automatic(db,expected_budget_bytes)
}
pub fn use_automatic(db:&mut Connection,expected_budget_bytes:u64)->Result<Permit,Failure>{
 writable(db)?;
 storage_budget::use_automatic_pending(db,expected_budget_bytes)?;
 Ok(Permit{configured:None,automatic:true})
}
/// Invoke only AFTER every normal Store initialization stage succeeded. Caller
/// must not publish Ready/run scans until this owned marker transaction commits.
pub fn finish(db:&mut Connection,permit:Permit)->Result<(),Failure>{
 writable(db)?;
 if schema(db)?!=Some(5){return Err(failure(db,"Initialization has not reached current schema"))}
 let budget=storage_budget::inspect(db)?;
 if budget.revision.configured_pages!=permit.configured{return Err(failure(db,"Policy changed during startup initialization"))}
 let result=(||->rusqlite::Result<()>{
  let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
  if let Some(pages)=permit.configured {tx.execute("INSERT INTO metadata(key,value) VALUES('startup_quota_review_v1',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[pages])?;}
  if permit.automatic||permit.configured.is_some(){tx.execute("DELETE FROM metadata WHERE key='startup_auto_pending'",[])?;}
  let pending=tx.query_row("SELECT value FROM metadata WHERE key='startup_auto_pending'",[],|r|r.get::<_,u64>(0)).optional()?;
  if pending.is_some(){return Err(rusqlite::Error::InvalidQuery)}
  if let Some(pages)=permit.configured {
   let reviewed=tx.query_row("SELECT value FROM metadata WHERE key='startup_quota_review_v1'",[],|r|r.get::<_,u64>(0)).optional()?;
   if reviewed!=Some(pages){return Err(rusqlite::Error::InvalidQuery)}
  }
  tx.commit()
 })();
 result.map_err(|e|failure(db,e))
}
#[cfg(test)]
#[path="startup_quota_tests.rs"]mod tests;
