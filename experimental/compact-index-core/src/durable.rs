//! Durable generation protocol. No filesystem ownership or native recovery claims.
use super::*;
use std::sync::{Arc,Weak};
#[path="durable_journal.rs"]
pub mod journal;
pub const MAX_GENERATIONS_PER_LOGICAL:i64=16;
pub const MAX_LOGICAL_ROOTS:i64=64;
pub const DURABLE_SCHEMA:&str=include_str!("durable_schema.sql");
pub const REGISTER_NAMESPACE:&str="INSERT INTO logical_roots(id,anchor,volume,file_id) VALUES(?,?,?,?)";
pub const INSERT_GENERATION:&str="INSERT INTO generations(root,logical_id,epoch,state) VALUES(?,?,?,1)";
pub const ACTIVATE_GENERATION:&str="UPDATE logical_roots SET last_epoch=?,active_root=?,state=1,failure=NULL,issues=0,state_revision=state_revision+1 WHERE id=?";
pub const SUPERSEDE_GENERATION:&str="UPDATE generations SET state=5,failure=NULL WHERE root=? AND state=1";
pub const FINISH_GENERATION:&str="UPDATE generations SET state=?,failure=?,sealed_revision=? WHERE root=? AND state=1";
pub const PUBLISH_GENERATION:&str="UPDATE logical_roots SET active_root=NULL,published_root=?,observed_root=NULL,state=?,failure=NULL,issues=0,state_revision=state_revision+1,publication_revision=publication_revision+1 WHERE id=?";
pub const DEFER_GENERATION:&str="UPDATE logical_roots SET active_root=NULL,state=?,failure=?,issues=?,state_revision=state_revision+1 WHERE id=?";
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Namespace {pub anchor:Vec<u16>,pub volume:u64,pub file_id:[u8;16]}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Start {Automatic,ExplicitRebuild}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum State {Unknown,Building,Complete,Empty,Failed,Cancelled,Partial}
impl State {fn number(self)->i64{match self{Self::Unknown=>0,Self::Building=>1,Self::Complete=>2,Self::Empty=>3,Self::Failed=>4,Self::Cancelled=>5,Self::Partial=>6}}
 fn read(n:i64)->Result<Self>{Ok(match n{0=>Self::Unknown,1=>Self::Building,2=>Self::Complete,3=>Self::Empty,4=>Self::Failed,5=>Self::Cancelled,6=>Self::Partial,_=>return Err(Error::Invalid("invalid durable state"))})}}
#[derive(Clone,Debug)]
pub enum Terminal {Complete,Empty,Failed(String),Cancelled,Partial(String)}
/// A connection-local write capability. It cannot be reconstructed from persisted
/// diagnostics; reopening a Store invalidates all previously issued capabilities.
#[derive(Clone,Debug)]
pub struct GenerationToken {logical_id:i64,token:Token,owner:Weak<()>,journal:Option<journal::JournalSeed>,journal_namespace:Option<Namespace>}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct PublishedToken {pub logical_id:i64,pub generation:i64,pub publication_revision:i64,pub token:Token}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct DurableState {
 pub logical_id:i64,pub last_epoch:i64,pub state:State,pub failure:Option<String>,pub issues:i64,
 pub state_revision:i64,pub publication_revision:i64,
 /// Persisted diagnostic only, not a resumed write capability.
 pub active:Option<Token>,pub published:Option<PublishedToken>,
}

impl GenerationToken {
 pub fn logical_id(&self)->i64{self.logical_id}
 pub fn token(&self)->&Token{&self.token}
 pub fn journal_seed(&self)->Option<&journal::JournalSeed>{self.journal.as_ref()}
}
#[derive(Clone)]
struct Logical {
 ns:Namespace,last_epoch:i64,active:Option<i64>,published:Option<i64>,observed:Option<i64>,observation_revision:i64,state:State,
 failure:Option<String>,issues:i64,state_revision:i64,publication_revision:i64,
}
fn valid_namespace(ns:&Namespace)->Result<()> {
 if ns.anchor.is_empty()||ns.anchor.len()>MAX_PATH_UNITS||ns.anchor.contains(&0){return Err(Error::Invalid("invalid durable namespace"));}
 Ok(())
}
pub(super) fn validate_format(db:&Connection)->Result<()>{
 let (count,valid):(i64,i64)=db.query_row("SELECT count(*),coalesce(sum(CASE WHEN typeof(version)='integer' AND version=4 THEN 1 ELSE 0 END),0) FROM durable_format",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
 if count!=1||valid!=1{return Err(Error::Invalid("unsupported durable format; retained unchanged"));}
 db.prepare("SELECT id,anchor,volume,file_id,last_epoch,active_root,published_root,state,failure,issues,state_revision,publication_revision,observed_root,observation_revision FROM logical_roots LIMIT 0")?;
 db.prepare("SELECT root,logical_id,epoch,state,failure,sealed_revision,observed_issues FROM generations LIMIT 0")?;
 db.prepare("SELECT root,volume_guid,filesystem,scan_start_usn,source_policy FROM generation_journal LIMIT 0")?;
 crate::selection::validate_format(db)?;
 // Recovery admission validates persisted observed scope, seal and coverage before
 // issuing any new session token. Bounded IDs buffer: no SQL while Rows are live.
 let ids={let mut q=db.prepare("SELECT id FROM logical_roots ORDER BY id LIMIT 65")?;let rows=q.query_map([],|r|r.get::<_,i64>(0))?;rows.collect::<std::result::Result<Vec<_>,_>>()?};
 if ids.len()>MAX_LOGICAL_ROOTS as usize{return Err(Error::Invalid("logical root recovery budget"))}
 for id in ids{state_in_tx(db,id)?;}
 Ok(())
}
fn logical(db:&Connection,id:i64)->Result<Logical>{
 let row=db.query_row("SELECT anchor,volume,file_id,last_epoch,active_root,published_root,state,failure,issues,state_revision,publication_revision,observed_root,observation_revision FROM logical_roots WHERE id=?",[id],|r|Ok((
  r.get::<_,Vec<u8>>(0)?,r.get::<_,Vec<u8>>(1)?,r.get::<_,Vec<u8>>(2)?,
  r.get::<_,i64>(3)?,r.get::<_,Option<i64>>(4)?,r.get::<_,Option<i64>>(5)?,r.get::<_,i64>(6)?,
  r.get::<_,Option<String>>(7)?,r.get::<_,i64>(8)?,r.get::<_,i64>(9)?,r.get::<_,i64>(10)?,r.get::<_,Option<i64>>(11)?,r.get::<_,i64>(12)?
 ))).optional()?.ok_or(Error::NotFound)?;
 let ns=Namespace{anchor:unpack(row.0)?,volume:number(row.1)?,file_id:row.2.try_into().map_err(|_|Error::Invalid("durable namespace identity length"))?};
 valid_namespace(&ns)?;
 let state=State::read(row.6)?;
 if row.12<0 || row.11.is_some() && (row.12==0 || row.5.is_some()) || row.3<0||row.8<0||row.9<0||row.10<0||row.7.as_ref().is_some_and(|s|s.len()>MAX_FAILURE_BYTES)
  || (state==State::Building)!=row.4.is_some() || state==State::Failed && row.7.is_none()
  || (row.5.is_none() && row.10!=0) || (row.5.is_some() && row.10==0) {
  return Err(Error::Invalid("inconsistent logical root state"));
 }
 Ok(Logical{ns,last_epoch:row.3,active:row.4,published:row.5,observed:row.11,observation_revision:row.12,state,failure:row.7,issues:row.8,state_revision:row.9,publication_revision:row.10})
}
fn generation(db:&Connection,root:i64)->Result<(i64,i64,State,Option<i64>)>{
 let (logical,epoch,state,sealed):(i64,i64,i64,Option<i64>)=db.query_row("SELECT logical_id,epoch,state,sealed_revision FROM generations WHERE root=?",[root],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?.ok_or(Error::NotFound)?;
 Ok((logical,epoch,State::read(state)?,sealed))
}
fn published(db:&Connection,id:i64,l:&Logical)->Result<Option<PublishedToken>>{
 let Some(root)=l.published else{return Ok(None)};
 let (logical,epoch,state,sealed)=generation(db,root)?;
 let token=token(db,root)?;
 if logical!=id||epoch!=token.epoch||!matches!(state,State::Complete|State::Empty)||sealed!=Some(token.revision) {
  return Err(Error::Invalid("published generation is not sealed"));
 }
 Ok(Some(PublishedToken{logical_id:id,generation:root,publication_revision:l.publication_revision,token}))
}
fn state_in_tx(db:&Connection,id:i64)->Result<DurableState>{
 let l=logical(db,id)?;
 let active=if let Some(root)=l.active{
  let (logical,epoch,state,sealed)=generation(db,root)?;
  let token=token(db,root)?;
  if logical!=id||epoch!=l.last_epoch||epoch!=token.epoch||state!=State::Building||sealed.is_some(){return Err(Error::Invalid("inconsistent active generation"));}
  Some(token)
 }else{None};
 let published=published(db,id,&l)?;
 observed::validate_observed(db,id,&l)?;
 Ok(DurableState{logical_id:id,last_epoch:l.last_epoch,state:l.state,failure:l.failure,issues:l.issues,state_revision:l.state_revision,publication_revision:l.publication_revision,active,published})
}
pub(super) fn reject_durable_root(db:&Connection,root:i64)->Result<()>{
 let owned:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM generations WHERE root=?)",[root],|r|r.get(0))?;
 if owned{return Err(Error::Invalid("durable root requires generation/publication capability"));}Ok(())
}
fn active(db:&Connection,cap:&GenerationToken)->Result<Logical>{
 let l=logical(db,cap.logical_id)?;
 let (id,epoch,state,sealed)=generation(db,cap.token.root)?;
 if l.state!=State::Building||l.active!=Some(cap.token.root)||l.last_epoch!=cap.token.epoch
  ||id!=cap.logical_id||epoch!=cap.token.epoch||state!=State::Building||sealed.is_some()
  ||token(db,cap.token.root)?!=cap.token{return Err(Error::Conflict);}
 journal::validate_generation_binding(db,cap,&l.ns)?;
 Ok(l)
}
fn check_owner(owner:&Arc<()>,cap:&GenerationToken)->Result<()>{
 if cap.owner.upgrade().is_none()||!Weak::ptr_eq(&cap.owner,&Arc::downgrade(owner)){return Err(Error::Invalid("generation capability belongs to another store session"));}
 Ok(())
}
pub(super) fn current(db:&Connection,expected:&PublishedToken)->Result<()>{
 let l=logical(db,expected.logical_id)?;
 if published(db,expected.logical_id,&l)?.as_ref()!=Some(expected){return Err(Error::Conflict);}Ok(())
}
impl Store {
 pub fn register_namespace(&mut self,id:i64,ns:Namespace)->Result<DurableState>{
  if id<=0{return Err(Error::Invalid("logical root ID must be positive"));}valid_namespace(&ns)?;
  run(&mut self.db,true,|db|{
   let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM logical_roots WHERE id=?)",[id],|r|r.get(0))?;
   if exists {if logical(db,id)?.ns!=ns{return Err(Error::Invalid("logical namespace identity changed"));}return state_in_tx(db,id);}
   let count:i64=db.query_row("SELECT count(*) FROM logical_roots",[],|r|r.get(0))?;
   if count>=MAX_LOGICAL_ROOTS{return Err(Error::Invalid("logical root count budget"));}
   db.execute(REGISTER_NAMESPACE,params![id,pack(&ns.anchor),u64blob(ns.volume).as_slice(),ns.file_id.as_slice()])?;
   state_in_tx(db,id)
  })
 }
 pub fn durable_state(&mut self,id:i64)->Result<DurableState>{run(&mut self.db,false,|db|state_in_tx(db,id))}
 pub fn begin_generation(&mut self,id:i64,epoch:i64,metadata:Metadata,verification:Verification,start:Start)->Result<GenerationToken>{
  if epoch<=0||!metadata.traversable(){return Err(Error::Invalid("invalid generation root/epoch"));}
  valid_payload("",&verification)?;
  let owner=Arc::downgrade(&self.session);
  let token=run(&mut self.db,true,|db|{
   let l=logical(db,id)?;
   if epoch<=l.last_epoch{return Err(Error::Conflict);}
   if start==Start::Automatic && matches!(l.state,State::Building|State::Failed){return Err(Error::Invalid("automatic rebuild refuses active or failed generation"));}
   if l.state_revision==i64::MAX{return Err(Error::Invalid("durable state revision exhausted"));}
   let count:i64=db.query_row("SELECT count(*) FROM generations WHERE logical_id=?",[id],|r|r.get(0))?;
   if count>=MAX_GENERATIONS_PER_LOGICAL{return Err(Error::Invalid("generation count budget; history retained"));}
   let max:i64=db.query_row("SELECT coalesce(max(id),0) FROM roots",[],|r|r.get(0))?;
   let root=max.checked_add(1).ok_or(Error::Invalid("root IDs exhausted"))?;
   let mut root_location=i64::MAX.checked_sub(root).ok_or(Error::Invalid("root location IDs exhausted"))?;
   loop {
    if root_location<=0{return Err(Error::Invalid("root location IDs exhausted"));}
    let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM locations WHERE id=?)",[root_location],|r|r.get(0))?;
    if !exists{break;}root_location-=1;
   }
   let r=Root{id:root,root_location,anchor:l.ns.anchor,volume:l.ns.volume,file_id:l.ns.file_id,epoch,journal:0,next_usn:0,metadata,verification};
   validate_root(&r)?;let token=create_root_in_tx(db,&r)?;
   db.execute(INSERT_GENERATION,params![root,id,epoch])?;
   if let Some(old)=l.active {
    if db.execute(SUPERSEDE_GENERATION,[old])?!=1{return Err(Error::Conflict);}
   }
   if db.execute(ACTIVATE_GENERATION,params![epoch,root,id])?!=1{return Err(Error::Conflict);}
   Ok(token)
  })?;
  Ok(GenerationToken{logical_id:id,token,owner,journal:None,journal_namespace:None})
 }
 pub fn append_generation(&mut self,cap:&GenerationToken,entries:&[SnapshotEntry])->Result<GenerationToken>{
  check_owner(&self.session,cap)?;
  snapshot_ingest::validate_snapshot_entries(entries)?;
  let token=run(&mut self.db,true,|db|{
   active(db,cap)?;
   if cap.token.revision==i64::MAX{return Err(Error::Invalid("generation revision exhausted"));}
   let next=snapshot_ingest::append_snapshot_in_tx(db,&cap.token,entries)?;
   #[cfg(feature="fault-injection")] fault_injection::fire(fault_injection::Point::AppendBeforeCommit);
   Ok(next)
  })?;
  Ok(GenerationToken{logical_id:cap.logical_id,token,owner:cap.owner.clone(),journal:cap.journal.clone(),journal_namespace:cap.journal_namespace.clone()})
 }
 /// An append rollback alone does not latch Failed. A caller may explicitly
 /// finish Failed only after a known rollback, never after Unknown.
 pub fn finish_generation(&mut self,cap:&GenerationToken,terminal:Terminal,issues:usize)->Result<DurableState>{
  self.finish_generation_with_selections(cap,terminal,issues,Vec::new(),crate::selection::SelectionBudget::none()).map(|(state,_)|state)
 }
 /// Complete publication and every live panel selection move in one transaction.
 /// Deferred terminals leave selections unchanged and return no replacement caps.
 pub fn finish_generation_with_selections(&mut self,cap:&GenerationToken,terminal:Terminal,issues:usize,plans:Vec<crate::selection::RebasePlan>,budget:crate::selection::SelectionBudget)->Result<(DurableState,Vec<crate::selection::SelectionCap>)>{
  check_owner(&self.session,cap)?;
  if cap.journal.is_some(){return Err(Error::Invalid("journal generation requires atomic journal finish"));}
  let issues=i64::try_from(issues).map_err(|_|Error::Invalid("issue count overflow"))?;
  let (state,failure)=match terminal{
   Terminal::Complete if issues==0=>(State::Complete,None),
   Terminal::Empty if issues==0=>(State::Empty,None),
   Terminal::Complete|Terminal::Empty=>(State::Partial,Some("Terminal had unresolved issues; previous snapshot retained".to_string())),
   Terminal::Failed(s)=>(State::Failed,Some(s)),Terminal::Partial(s)=>(State::Partial,Some(s)),Terminal::Cancelled=>(State::Cancelled,None),
  };
  if failure.as_ref().is_some_and(|s|s.len()>MAX_FAILURE_BYTES){return Err(Error::Invalid("durable failure text budget"));}
  let session=self.session.clone();
  let result=run(&mut self.db,true,|db|{
   let l=active(db,cap)?;
   if l.state_revision==i64::MAX{return Err(Error::Invalid("durable state revision exhausted"));}
   let publish=matches!(state,State::Complete|State::Empty);
   if publish&&l.publication_revision==i64::MAX{return Err(Error::Invalid("publication revision exhausted"));}
   if state==State::Empty{
    let count:i64=db.query_row("SELECT count(*) FROM locations WHERE root=? AND parent IS NOT NULL",[cap.token.root],|r|r.get(0))?;
    if count!=0{return Err(Error::Invalid("Empty terminal has staged entries"));}
   }
   let prepared=if publish{Some(crate::selection::prepare_rebase_in_tx(db,&session,cap.logical_id,plans,budget)?)}else{None};
   let sealed=publish.then_some(cap.token.revision);
   if db.execute(FINISH_GENERATION,params![state.number(),failure,sealed,cap.token.root])?!=1{return Err(Error::Conflict);}
   let selections=match prepared{Some(p)=>crate::selection::rebase_in_tx(db,&session,&cap.token,p)?,None=>Vec::new()};
   if publish {
    if db.execute(PUBLISH_GENERATION,params![cap.token.root,state.number(),cap.logical_id])?!=1{return Err(Error::Conflict);}
   }else if db.execute(DEFER_GENERATION,params![state.number(),failure,issues,cap.logical_id])?!=1{return Err(Error::Conflict);}
   let result=state_in_tx(db,cap.logical_id)?;
   #[cfg(feature="fault-injection")] if publish {fault_injection::fire(fault_injection::Point::PublishBeforeCommit);}
   Ok((result,selections))
  })?;
  #[cfg(feature="fault-injection")] if matches!(state,State::Complete|State::Empty){fault_injection::fire(fault_injection::Point::PublishAfterCommit);}
  Ok(result)
 }
 pub fn published_get(&mut self,expected:&PublishedToken,id:i64)->Result<Entry>{
  run(&mut self.db,false,|db|{current(db,expected)?;project(db,expected.generation,id)})
 }
 #[allow(clippy::too_many_arguments)]
 pub fn published_page<F:FnMut(&str,&[u16])->bool>(&mut self,expected:&PublishedToken,scope:Scope,after:i64,limit:usize,scan_budget:usize,show_hidden:bool,mut predicate:F)->Result<Page>{
  if after<0||limit==0||limit>MAX_PAGE||scan_budget==0||scan_budget>MAX_SCAN{return Err(Error::Invalid("page budget out of bounds"));}
  run(&mut self.db,false,|db|{
   current(db,expected)?;
   page_in_tx(db,&expected.token,scope,after,limit,scan_budget,show_hidden,&mut predicate)
  })
 }
}

#[path="reclaim.rs"]
pub mod reclaim;

#[path="observed.rs"]
pub mod observed;

#[cfg(test)]
#[path="publication_selection_tests.rs"]
mod publication_selection_tests;
