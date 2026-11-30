//! Sealed ordinary-enumeration observations, NEVER a Complete publication.
//! Core cannot prove scanner exhaustion. The integration MUST invoke this separate
//! endpoint only with typed normal-exhaustion evidence; gaps, cancellation and root
//! failures must use existing deferred terminals, not this endpoint. Non-journal only.
use super::*;
pub const FINISH_OBSERVED:&str="UPDATE generations SET state=6,failure=?,sealed_revision=?,observed_issues=? WHERE root=? AND state=1";
pub const OBSERVE_GENERATION:&str="UPDATE logical_roots SET active_root=NULL,observed_root=?,observation_revision=?,state=6,failure=?,issues=?,state_revision=state_revision+1 WHERE id=?";
/// Private fields: no persisted write authority and no conversion to PublishedToken.
#[derive(Clone,Debug)]
pub struct ObservedToken{pub(super) logical_id:i64,pub(super) generation:i64,pub(super) observation_revision:i64,pub(super) token:Token,issues:i64,owner:Weak<()>}
impl ObservedToken{pub fn logical_id(&self)->i64{self.logical_id}pub fn generation(&self)->i64{self.generation}pub fn observation_revision(&self)->i64{self.observation_revision}pub fn token(&self)->&Token{&self.token}pub fn issues(&self)->i64{self.issues}}
pub(super) fn validate_observed(db:&Connection,id:i64,l:&Logical)->Result<Option<(Token,i64)>>{
 let Some(root)=l.observed else{return Ok(None)};
 if l.published.is_some(){return Err(Error::Invalid("observed and complete pointers overlap"))}
 let (logical,epoch,state,sealed)=generation(db,root)?;let t=token(db,root)?;
 let (issues,failed):(Option<i64>,Option<String>)=db.query_row("SELECT observed_issues,failure FROM generations WHERE root=?",[root],|r|Ok((r.get(0)?,r.get(1)?)))?;
 let journal:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM generation_journal WHERE root=?)",[root],|r|r.get(0))?;
 if logical!=id||epoch!=t.epoch||epoch>l.last_epoch||state!=State::Partial||sealed!=Some(t.revision)||journal||t.journal!=0||t.next_usn!=0||issues.is_none_or(|n|n<=0)||failed.as_ref().is_none_or(|s|s.is_empty()||s.len()>MAX_FAILURE_BYTES){return Err(Error::Invalid("invalid sealed ordinary observation"))}
 let (anchor,volume,file):(Vec<u8>,Vec<u8>,Vec<u8>)=db.query_row("SELECT r.anchor,r.volume,o.file_id FROM roots r JOIN locations p ON p.root=r.id AND p.id=r.root_location JOIN objects o ON o.root=r.id AND o.id=p.object WHERE r.id=? AND p.parent IS NULL AND length(p.name)=0 AND o.is_dir=1 AND o.is_link=0 AND (coalesce(o.attributes,0)&1024)=0",[root],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
 if unpack(anchor)?!=l.ns.anchor||number(volume)?!=l.ns.volume||file.as_slice()!=l.ns.file_id.as_slice(){return Err(Error::Invalid("observed namespace identity mismatch"))}
 Ok(Some((t,issues.unwrap())))
}
fn issue(db:&Connection,id:i64,owner:&Arc<()>)->Result<Option<ObservedToken>>{
 let l=logical(db,id)?;Ok(validate_observed(db,id,&l)?.map(|(t,issues)|ObservedToken{logical_id:id,generation:t.root,observation_revision:l.observation_revision,token:t,issues,owner:Arc::downgrade(owner)}))
}
pub(crate) fn current_observed(db:&Connection,expected:&ObservedToken,owner:&Arc<()>)->Result<()>{
 if expected.owner.upgrade().is_none()||!Weak::ptr_eq(&expected.owner,&Arc::downgrade(owner)){return Err(Error::Invalid("observed token belongs to another store session"))}
 let actual=issue(db,expected.logical_id,owner)?.ok_or(Error::Conflict)?;
 if actual.generation!=expected.generation||actual.observation_revision!=expected.observation_revision||actual.token!=expected.token||actual.issues!=expected.issues{return Err(Error::Conflict)}Ok(())
}
impl Store{
 /// A reopened Store may issue a NEW read capability from persisted sealed state
 /// in this read transaction. It cannot resume the old writer or old read session.
 pub fn observed_token(&mut self,id:i64)->Result<Option<ObservedToken>>{let owner=self.session.clone();run(&mut self.db,false,|db|issue(db,id,&owner))}
 pub fn finish_observed_partial(&mut self,cap:&GenerationToken,reason:String,issues:usize)->Result<DurableState>{
  self.finish_observed_partial_with_selections(cap,reason,issues,Vec::new(),crate::selection::SelectionBudget::none()).map(|(state,_)|state)
 }
 /// A Partial observation cannot prove an old selected identity disappeared.
 /// Validate all live capabilities atomically, but retain their old generation
 /// references and return the original caps. Only Complete may prune/remap them.
 pub fn finish_observed_partial_with_selections(&mut self,cap:&GenerationToken,reason:String,issues:usize,plans:Vec<crate::selection::RebasePlan>,budget:crate::selection::SelectionBudget)->Result<(DurableState,Vec<crate::selection::SelectionCap>)>{
  check_owner(&self.session,cap)?;
  if cap.journal.is_some()||issues==0||reason.is_empty()||reason.len()>MAX_FAILURE_BYTES{return Err(Error::Invalid("ordinary exhausted Partial requires nonzero issues and bounded reason"))}
  let issues=i64::try_from(issues).map_err(|_|Error::Invalid("observation issue overflow"))?;
  let session=self.session.clone();
  run(&mut self.db,true,|db|{
   let l=active(db,cap)?;
   if l.state_revision==i64::MAX{return Err(Error::Invalid("durable state revision exhausted"))}
   let observe=l.published.is_none();
   if observe&&l.observation_revision==i64::MAX{return Err(Error::Invalid("observation revision exhausted"))}
   let (selections,cancellations)=if observe{
    let caps=plans.iter().map(|p|p.cap.clone()).collect::<Vec<_>>();
    let cancellations=plans.iter().filter_map(|p|p.plan.cancellation.clone()).collect::<Vec<_>>();
    for cancel in &cancellations{if cancel(){return Err(Error::Cancelled(None))}}
    let _validated=crate::selection::prepare_rebase_in_tx(db,&session,cap.logical_id,plans,budget)?;
    (caps,cancellations)
   }else{(Vec::new(),Vec::new())};
   let revision=if observe{l.observation_revision+1}else{l.observation_revision};
   if db.execute(FINISH_OBSERVED,params![reason,observe.then_some(cap.token.revision),observe.then_some(issues),cap.token.root])?!=1{return Err(Error::Conflict)}
   if db.execute(OBSERVE_GENERATION,params![observe.then_some(cap.token.root),revision,reason,issues,cap.logical_id])?!=1{return Err(Error::Conflict)}
   // Last cooperative check is the observation publication linearization boundary.
   for cancel in &cancellations{if cancel(){return Err(Error::Cancelled(None))}}
   Ok((state_in_tx(db,cap.logical_id)?,selections))
  })
 }
 pub fn observed_get(&mut self,expected:&ObservedToken,id:i64)->Result<Entry>{let owner=self.session.clone();run(&mut self.db,false,|db|{current_observed(db,expected,&owner)?;project(db,expected.generation,id)})}
 #[allow(clippy::too_many_arguments)]
 pub fn observed_page<F:FnMut(&str,&[u16])->bool>(&mut self,expected:&ObservedToken,scope:Scope,after:i64,limit:usize,scan_budget:usize,show_hidden:bool,mut predicate:F)->Result<Page>{
  if after<0||limit==0||limit>MAX_PAGE||scan_budget==0||scan_budget>MAX_SCAN{return Err(Error::Invalid("page budget out of bounds"))}
  let owner=self.session.clone();run(&mut self.db,false,|db|{current_observed(db,expected,&owner)?;page_in_tx(db,&expected.token,scope,after,limit,scan_budget,show_hidden,&mut predicate)})
 }
}
#[cfg(test)]
#[path="observed_tests.rs"]mod tests;
