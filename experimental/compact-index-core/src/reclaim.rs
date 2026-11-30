//! Bounded reclamation of unreachable, terminal generations only.
//! Committed row removal is resumable progress. Never promotes an old token.
use super::*;
pub const MAX_RECLAIM_ROWS:usize=128;
pub const SELECT_LOCATIONS:&str="SELECT id,object FROM locations INDEXED BY sqlite_autoindex_locations_1 WHERE root=?1 AND id<>?2 ORDER BY id DESC LIMIT ?3";
pub const DELETE_LOCATION:&str="DELETE FROM locations WHERE root=?1 AND id=?2 AND NOT EXISTS(SELECT 1 FROM locations child WHERE child.root=?1 AND child.parent=?2)";
pub const DELETE_OBJECT:&str="DELETE FROM objects WHERE root=?1 AND id=?2 AND NOT EXISTS(SELECT 1 FROM locations WHERE object=?2)";
pub const DELETE_JOURNAL:&str="DELETE FROM generation_journal WHERE root=?";
pub const DELETE_GENERATION:&str="DELETE FROM generations WHERE root=? AND logical_id=? AND epoch=?";
pub const DELETE_ROOT:&str="DELETE FROM roots WHERE id=?";
#[derive(Clone,Debug)]
pub struct Candidate {logical_id:i64,token:Token,state:State,sealed:Option<i64>}
impl Candidate {pub fn logical_id(&self)->i64{self.logical_id} pub fn generation(&self)->i64{self.token.root}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Phase {Locations,Objects,Finished}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Progress {pub phase:Phase,pub removed:usize,pub done:bool}
fn unreferenced(db:&Connection,root:i64)->Result<bool>{
 Ok(!db.query_row("SELECT EXISTS(SELECT 1 FROM logical_roots WHERE active_root=?1 OR published_root=?1 OR observed_root=?1) OR EXISTS(SELECT 1 FROM selection_sets WHERE generation=?1) OR EXISTS(SELECT 1 FROM selection_roots WHERE generation=?1)",[root],|r|r.get::<_,bool>(0))?)
}
fn validate(db:&Connection,c:&Candidate)->Result<()>{
 let (logical,epoch,state,sealed)=generation(db,c.token.root)?;
 if logical!=c.logical_id||epoch!=c.token.epoch||state!=c.state||sealed!=c.sealed
    ||state==State::Building||token(db,c.token.root)?!=c.token||!unreferenced(db,c.token.root)? {
  return Err(Error::Conflict);
 }
 // Validate the owning logical record without changing its failure/epoch state.
 logical_record(db,c.logical_id)?;Ok(())
}
fn logical_record(db:&Connection,id:i64)->Result<()> {logical(db,id).map(|_|())}
fn progress(value:Progress)->Result<Progress>{
 #[cfg(feature="fault-injection")] fault_injection::fire(fault_injection::Point::ReclaimBeforeCommit);
 Ok(value)
}
impl Store {
 #[cfg(feature="fault-injection")]
 pub fn reclaim_journal_rows_for_test(&self,root:i64)->Result<i64>{Ok(self.db.query_row("SELECT count(*) FROM generation_journal WHERE root=?",[root],|r|r.get(0))?)}

 /// No cursor is persisted outside SQLite: restarting chooses remaining rows.
 pub fn reclaim_candidate(&mut self,logical_id:i64)->Result<Option<Candidate>>{
  run(&mut self.db,false,|db|{
   logical_record(db,logical_id)?;
   let root:Option<i64>=db.query_row("SELECT g.root FROM generations g WHERE g.logical_id=?1 AND g.state<>1 AND NOT EXISTS(SELECT 1 FROM logical_roots l WHERE l.active_root=g.root OR l.published_root=g.root OR l.observed_root=g.root) AND NOT EXISTS(SELECT 1 FROM selection_sets s WHERE s.generation=g.root) AND NOT EXISTS(SELECT 1 FROM selection_roots s WHERE s.generation=g.root) ORDER BY g.epoch LIMIT 1",[logical_id],|r|r.get(0)).optional()?;
   let Some(root)=root else{return Ok(None)};
   let (_,_,state,sealed)=generation(db,root)?;
   let c=Candidate{logical_id,token:token(db,root)?,state,sealed};validate(db,&c)?;Ok(Some(c))
  })
 }
 pub fn reclaim_step(&mut self,c:&Candidate,limit:usize)->Result<Progress>{
  if limit==0||limit>MAX_RECLAIM_ROWS{return Err(Error::Invalid("reclaim row budget"));}
  let result=run(&mut self.db,true,|db|{
   validate(db,c)?;let root=c.token.root;let anchor=root_location(db,root)?;
   // Current durable ingestion only adds parent-before-child positions. DESC
   // walks its non-root IDs in postorder. The per-row leaf guard remains
   // mandatory: unexpected histories/corruption roll back rather than skip.
   let rows={let mut q=db.prepare(SELECT_LOCATIONS)?;let rs=q.query_map(params![root,anchor,limit as i64],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)))?;rs.collect::<std::result::Result<Vec<_>,_>>()?};
   if !rows.is_empty(){
    for (id,_) in &rows {if db.execute(DELETE_LOCATION,params![root,id])?!=1{return Err(Error::Invalid("reclaim postorder/leaf conflict"));}}
    return progress(Progress{phase:Phase::Locations,removed:rows.len(),done:false});
   }
   let has_anchor:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM locations WHERE root=? AND id=?)",params![root,anchor],|r|r.get(0))?;
   if has_anchor {
    if db.execute(DELETE_LOCATION,params![root,anchor])?!=1{return Err(Error::Invalid("reclaim root still has children"));}
    return progress(Progress{phase:Phase::Locations,removed:1,done:false});
   }
   let objects={let mut q=db.prepare("SELECT id FROM objects INDEXED BY sqlite_autoindex_objects_2 WHERE root=? ORDER BY id DESC LIMIT ?")?;let rs=q.query_map(params![root,limit as i64],|r|r.get::<_,i64>(0))?;rs.collect::<std::result::Result<Vec<_>,_>>()?};
   if !objects.is_empty(){
    for id in &objects {if db.execute(DELETE_OBJECT,params![root,id])?!=1{return Err(Error::Invalid("reclaim object still referenced"));}}
    return progress(Progress{phase:Phase::Objects,removed:objects.len(),done:false});
   }
   // FK-dependent header removal is one small atomic terminal phase.
   validate(db,c)?;
   let remains:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM locations WHERE root=?1) OR EXISTS(SELECT 1 FROM objects WHERE root=?1)",[root],|r|r.get(0))?;
   if remains{return Err(Error::Conflict);}
   db.execute(DELETE_JOURNAL,[root])?;
   #[cfg(feature="fault-injection")] fault_injection::fire(fault_injection::Point::ReclaimAfterJournalDelete);
   if db.execute(DELETE_GENERATION,params![root,c.logical_id,c.token.epoch])?!=1{return Err(Error::Conflict);}
   if db.execute(DELETE_ROOT,[root])?!=1{return Err(Error::Conflict);}
   progress(Progress{phase:Phase::Finished,removed:0,done:true})
  })?;
  #[cfg(feature="fault-injection")] fault_injection::fire(fault_injection::Point::ReclaimAfterCommit);
  Ok(result)
 }
}
#[cfg(test)]
#[path="reclaim_tests.rs"]
mod tests;
