//! S13 candidate: private grant and inert, revalidated result fences.
//! One contained issuer per Publisher, one generation projection, one shape cache.
//! This is not a native lease; callers MUST enter SourceSession::with_source each time.
use super::*;
use crate::compact_generation_projection::{GenerationProjection,ProjectionBudgets,ProjectionError,QueryShape};
use crate::compact_read_session::SessionIdentity;
use filesmate_compact_index_slice::sorted_query::{Cancellation,ResolveBudget,MAX_RESOLVE_ENTRIES,MAX_RESOLVE_BYTES};
use fm_query::ordering::SortColumn;
use std::sync::atomic::{AtomicBool,AtomicU64,Ordering};

#[derive(Debug)]
pub(crate) enum Availability<T>{Ready(T),NotReady,Unsupported,BudgetDeclined}
/// Construct only inside a successfully admitted with_source closure. Identity is
/// inert; the borrowed Actor state is the current call's display eligibility gate.
pub(crate) struct DisplayAdmission<'a>{
 identity:SessionIdentity,source:Cancel,cache:Cancel,panel:Cancel,actor_state:&'a LoadState,
}
impl<'a> DisplayAdmission<'a>{
 pub(crate) fn new(identity:SessionIdentity,source:Cancel,cache:Cancel,panel:Cancel,actor_state:&'a LoadState)->Self{Self{identity,source,cache,panel,actor_state}}
 fn complete(&self)->bool{matches!(self.actor_state,LoadState::Complete|LoadState::Empty)}
 fn cancelled(&self)->bool{self.source.is_cancelled()||self.cache.is_cancelled()||self.panel.is_cancelled()}
 fn cancellation(&self)->Cancellation{let(source,cache,panel)=(self.source.clone(),self.cache.clone(),self.panel.clone());Arc::new(move||source.is_cancelled()||cache.is_cancelled()||panel.is_cancelled())}
}
struct EpochState{nonce:AtomicU64,disabled:AtomicBool,dead:AtomicBool}
impl EpochState{
 fn next(&self)->Option<u64>{
  if self.disabled.load(Ordering::Acquire)||self.dead.load(Ordering::Acquire){return None}
  match self.nonce.fetch_update(Ordering::AcqRel,Ordering::Acquire,|n|n.checked_add(1)){
   Ok(old)=>Some(old+1),Err(_)=>{self.disabled.store(true,Ordering::Release);None}
  }
 }
 fn current(&self,nonce:u64)->bool{!self.dead.load(Ordering::Acquire)&&!self.disabled.load(Ordering::Acquire)&&self.nonce.load(Ordering::Acquire)==nonce}
}
#[derive(Clone)]
struct LeaseSeal{epoch:Arc<EpochState>,nonce:u64,owner:Arc<()>,published:PublishedToken,root:LocatedFile,source:SessionIdentity,source_cancel:Cancel,cache_cancel:Cancel}
struct GenerationLease{seal:LeaseSeal,projection:GenerationProjection,budgets:ProjectionBudgets}
pub(super) struct GrantIssuer{epoch:Arc<EpochState>,slot:Option<GenerationLease>,source:Option<SessionIdentity>,#[cfg(test)] current_sql_calls:usize,#[cfg(test)] before_return:Option<Box<dyn FnOnce()+Send>>}
impl Default for GrantIssuer{fn default()->Self{Self{epoch:Arc::new(EpochState{nonce:AtomicU64::new(0),disabled:AtomicBool::new(false),dead:AtomicBool::new(false)}),slot:None,source:None,#[cfg(test)] current_sql_calls:0,#[cfg(test)] before_return:None}}}
impl GrantIssuer{
 pub(super) fn revoke(&self){let _=self.epoch.next();}
}
impl Drop for GrantIssuer{fn drop(&mut self){self.epoch.dead.store(true,Ordering::Release);self.revoke();}}
fn failure(message:impl Into<String>)->PushedQueryFailure{PushedQueryFailure::Failure(message.into())}
fn projection_failure(error:ProjectionError)->PushedQueryFailure{match error{ProjectionError::Cancelled=>PushedQueryFailure::Cancelled,ProjectionError::Rejected(message)=>failure(message)}}

impl Publisher{
 pub(super) fn grant_revoke_error<T>(&self,a:&DisplayAdmission<'_>,result:&Result<T,PushedQueryFailure>){
  match result {Err(PushedQueryFailure::Failure(_))=>self.grant.revoke(),Err(PushedQueryFailure::Cancelled) if a.source.is_cancelled()||a.cache.is_cancelled()=>self.grant.revoke(),_=>{}}
 }
 /// Existing terminal/storage failure wins over a simultaneous cancellation.
 /// No SQL is performed by this common per-read guard.
 pub(super) fn grant_guard(&mut self,a:&DisplayAdmission<'_>)->Result<(),PushedQueryFailure>{
  let result=(||{
   if let LoadState::Failed(message)=&self.state{return Err(failure(message.clone()))}
   if self.closed{return Err(failure("Display grant owner closed"))}
   if self.store.stopped(){return Err(self.pushed_query_failure(Failure::Admission("Display grant owner stopped".into())))}
   if a.cancelled(){return Err(PushedQueryFailure::Cancelled)}
   self.verify().map_err(PushedQueryFailure::Failure)?;
   if a.cancelled(){return Err(PushedQueryFailure::Cancelled)}Ok(())
  })();self.grant_revoke_error(a,&result);result
 }
 fn grant_eligible(&self,a:&DisplayAdmission<'_>,token:&PublishedToken)->bool{
  a.complete()&&matches!(self.state,LoadState::Complete|LoadState::Empty)&&self.stage.is_none()
   &&token.logical_id==self.id&&self.issue_generation.as_ref()==Some(token)&&self.durable.published.as_ref()==Some(token)
 }
 /// Issuance alone verifies actual current durable state through original SQL.
 fn grant_current_sql(&mut self,a:&DisplayAdmission<'_>,token:&PublishedToken)->Result<(),PushedQueryFailure>{
  #[cfg(test)] {self.grant.current_sql_calls+=1;}
  self.grant_guard(a)?;
  if !self.grant_eligible(a,token){self.grant.revoke();return Err(failure("Display grant publication no longer eligible"))}
  let state=match self.store.durable_state(self.id){Ok(state)=>state,Err(e)=>return Err(self.pushed_query_failure(e))};
  if state.published.as_ref()!=Some(token)||!matches!(state.state,State::Complete|State::Empty){self.grant.revoke();return Err(failure("Display grant SQL publication changed"))}
  self.grant_guard(a)
 }
 fn grant_seal(&self,a:&DisplayAdmission<'_>,token:&PublishedToken)->Result<(),PushedQueryFailure>{
  let lease=self.grant.slot.as_ref().ok_or_else(||failure("Display grant absent"))?;let seal=&lease.seal;
  if !Arc::ptr_eq(&seal.epoch,&self.grant.epoch)||!seal.epoch.current(seal.nonce){return Err(failure("Display grant revoked"))}
  if !Arc::ptr_eq(&seal.owner,&self.read_owner)||&seal.published!=token||seal.root!=self.root.file
   ||!seal.source.same_instance(&a.identity)||!self.grant_eligible(a,token){return Err(failure("Display grant owner/source/root/token mismatch"))}
  if seal.source_cancel.is_cancelled()||seal.cache_cancel.is_cancelled()||a.cancelled(){return Err(PushedQueryFailure::Cancelled)}Ok(())
 }
 pub(crate) fn try_prepare_display_grant(&mut self,a:&DisplayAdmission<'_>,budgets:ProjectionBudgets)->Result<Availability<()>,PushedQueryFailure>{
  let result=self.prepare_display_grant_inner(a,budgets,|_,_|{});self.grant_revoke_error(a,&result);result
 }
 fn prepare_display_grant_inner(&mut self,a:&DisplayAdmission<'_>,budgets:ProjectionBudgets,mut between:impl FnMut(&mut Publisher,usize))->Result<Availability<()>,PushedQueryFailure>{
  self.grant_guard(a)?;
  if self.grant.source.as_ref().is_some_and(|source|!source.same_instance(&a.identity)){return Err(failure("Foreign display grant source instance"))}
  let Some(token)=self.issue_generation.clone()else{return Ok(Availability::NotReady)};
  if !self.grant_eligible(a,&token){return Ok(Availability::NotReady)}
  if self.grant.slot.as_ref().is_some_and(|s|s.seal.epoch.current(s.seal.nonce)){
   self.grant_seal(a,&token)?;
   // A live issuer fixes its complete logical budget contract. Do not silently
   // reuse a projection issued under different limits (including zero limits).
   let b=self.grant.slot.as_ref().expect("live slot").budgets;
   if (b.max_rows,b.max_bytes,b.max_ordered_rows,b.max_ordered_bytes)!=(budgets.max_rows,budgets.max_bytes,budgets.max_ordered_rows,budgets.max_ordered_bytes){return Ok(Availability::BudgetDeclined)}
   return Ok(Availability::Ready(()))
  }
  self.grant_current_sql(a,&token)?;
  if [budgets.max_rows,budgets.max_bytes,budgets.max_ordered_rows,budgets.max_ordered_bytes].contains(&0){return Ok(Availability::BudgetDeclined)}
  let Some(nonce)=self.grant.epoch.next()else{return Ok(Availability::NotReady)};
  self.grant.slot=None;
  let owner=self.read_owner.clone();let root=self.root.file.clone();let epoch=self.grant.epoch.clone();
  let mut rows=Vec::new();let mut charged=0usize;let mut after=0;let mut chunks=0usize;let cancel=a.cancellation();
  loop{
   self.grant_current_sql(a,&token)?;
   if !epoch.current(nonce){return Err(failure("Display grant revoked during export"))}
   let page=match self.store.published_page(&token,after,128){Ok(page)=>page,Err(e)=>return Err(self.pushed_query_failure(e))};
   if page.token!=token.token{return Err(failure("Display grant export token mismatch"))}
   for e in page.entries{
    if cancel(){return Err(PushedQueryFailure::Cancelled)}
    let id=e.location;let entry=project_entry(e,self.root.file.id.volume).map_err(PushedQueryFailure::Failure)?;
    let charge=ProjectionBudgets::entry_charge(&entry).map_err(projection_failure)?;
    let Some(next)=charged.checked_add(charge)else{return Err(failure("Display grant byte overflow"))};
    if rows.len()>=budgets.max_rows||next>budgets.max_bytes{
     self.grant_current_sql(a,&token)?;if !epoch.current(nonce){return Err(failure("Display grant revoked before budget decline"))}return Ok(Availability::BudgetDeclined)
    }
    charged=next;rows.push((id,entry));
   }
   chunks+=1;between(self,chunks);
   if page.done{break}if page.after_id<=after{return Err(failure("Display grant export did not advance"))}after=page.after_id;
  }
  self.grant_current_sql(a,&token)?;
  let projection=GenerationProjection::build(rows,root.path.clone(),budgets,&*cancel).map_err(projection_failure)?;
  self.grant_current_sql(a,&token)?;
  if !Arc::ptr_eq(&owner,&self.read_owner)||root!=self.root.file||!epoch.current(nonce){return Err(failure("Display grant issuance identity changed"))}
  self.grant.source=Some(a.identity.clone());
  self.grant.slot=Some(GenerationLease{seal:LeaseSeal{epoch,nonce,owner,published:token,root,source:a.identity.clone(),source_cancel:a.source.clone(),cache_cancel:a.cache.clone()},projection,budgets});
  Ok(Availability::Ready(()))
 }
 fn grant_request_supported(&self,request:&QueryRequest)->Result<bool,PushedQueryFailure>{
  // Validate original calendar/AST/page/feature contracts before deciding fallback.
  let _=crate::compact_contract_adapter::pushed_plan(request,&self.root.file.path,self.root.file.id.volume).map_err(PushedQueryFailure::Failure)?;
  let expr=request.query.compile().map_err(PushedQueryFailure::Failure)?;
  Ok(matches!(expr,Expr::All)&&matches!(request.sort.column,SortColumn::Name|SortColumn::Size|SortColumn::Modified))
 }
 pub(crate) fn read_grant_page(&mut self,a:&DisplayAdmission<'_>,token:&PublishedToken,request:&QueryRequest)->Result<Availability<CandidatePage>,PushedQueryFailure>{
  let result=self.read_grant_page_inner(a,token,request);self.grant_revoke_error(a,&result);result
 }
 fn read_grant_page_inner(&mut self,a:&DisplayAdmission<'_>,token:&PublishedToken,request:&QueryRequest)->Result<Availability<CandidatePage>,PushedQueryFailure>{
  self.grant_guard(a)?;
  if token.logical_id!=self.id{return Err(failure("Foreign display grant logical root"))}
  if self.grant.slot.is_none(){return Ok(Availability::NotReady)}
  self.grant_seal(a,token)?;
  if !self.grant_request_supported(request)?{self.grant_guard(a)?;self.grant_seal(a,token)?;return Ok(Availability::Unsupported)}
  let slot=self.grant.slot.as_ref().expect("checked slot");let count=slot.projection.row_count();
  if count>slot.budgets.max_ordered_rows||count.checked_mul(std::mem::size_of::<usize>()).is_none_or(|n|n>slot.budgets.max_ordered_bytes){
   // Conservative decline may use SQL. Never truncate candidate ordering.
   self.grant_guard(a)?;self.grant_seal(a,token)?;return Ok(Availability::BudgetDeclined)
  }
  let cancel=a.cancellation();
  let page=self.grant.slot.as_mut().expect("checked slot").projection.query(request,&*cancel).map_err(projection_failure)?;
  #[cfg(test)] if let Some(hook)=self.grant.before_return.take(){hook()}
  self.grant_guard(a)?;self.grant_seal(a,token)?;Ok(Availability::Ready(page))
 }
 pub(crate) fn read_grant_ordinals(&mut self,a:&DisplayAdmission<'_>,token:&PublishedToken,request:&QueryRequest,start:usize,end:usize,budget:ResolveBudget)->Result<Availability<CandidatePage>,PushedQueryFailure>{
  let result=(||{
   self.grant_guard(a)?;
   let n=end.checked_sub(start).ok_or_else(||failure("Display grant invalid ordinal range"))?;
   if end>i64::MAX as usize||budget.max_entries==0||budget.max_entries>MAX_RESOLVE_ENTRIES||budget.max_bytes==0||budget.max_bytes>MAX_RESOLVE_BYTES{return Err(failure("Display grant invalid ordinal budget"))}
   if n>budget.max_entries{self.grant_seal(a,token)?;return Ok(Availability::BudgetDeclined)}
   // QueryRequest's page fields are validated independently; Ordinals is absolute.
   let _=self.grant_request_supported(request)?;
   if n>MAX_PAGE{self.grant_seal(a,token)?;return Ok(Availability::Unsupported)}
   let mut query=request.clone();query.offset=start;query.limit=n.max(1);
   match self.read_grant_page(a,token,&query)?{
    Availability::Ready(mut page)=>{
     if n==0{page.ids.clear();page.entries.clear();}
     let mut bytes=0usize;for e in &page.entries{bytes=bytes.checked_add(ProjectionBudgets::entry_charge(e).map_err(projection_failure)?).ok_or_else(||failure("Display grant ordinal byte overflow"))?;}
     self.grant_guard(a)?;self.grant_seal(a,token)?;
     if bytes>budget.max_bytes{return Ok(Availability::BudgetDeclined)}Ok(Availability::Ready(page))
    },Availability::NotReady=>Ok(Availability::NotReady),Availability::Unsupported=>Ok(Availability::Unsupported),Availability::BudgetDeclined=>Ok(Availability::BudgetDeclined),
   }
  })();self.grant_revoke_error(a,&result);result
 }
}

#[cfg(test)]
#[derive(Clone)]
pub(crate) struct GrantTestSnapshot{epoch:Arc<EpochState>,nonce:u64}
#[cfg(test)]
impl GrantTestSnapshot{pub(crate) fn is_current(&self)->bool{self.epoch.current(self.nonce)}}
#[cfg(test)]
impl Publisher{
 pub(crate) fn grant_test_current_sql_calls(&self)->usize{self.grant.current_sql_calls}
 pub(crate) fn grant_test_before_return(&mut self,hook:Box<dyn FnOnce()+Send>){self.grant.before_return=Some(hook);}
 pub(crate) fn grant_test_snapshot(&self)->Option<GrantTestSnapshot>{self.grant.slot.as_ref().map(|s|GrantTestSnapshot{epoch:s.seal.epoch.clone(),nonce:s.seal.nonce})}
 pub(crate) fn grant_test_force_nonce(&self,value:u64){self.grant.epoch.nonce.store(value,Ordering::Release);}
 pub(crate) fn grant_test_prepare_between(&mut self,a:&DisplayAdmission<'_>,budgets:ProjectionBudgets,between:impl FnMut(&mut Publisher,usize))->Result<Availability<()>,PushedQueryFailure>{let result=self.prepare_display_grant_inner(a,budgets,between);self.grant_revoke_error(a,&result);result}
}

/// Inert pending-output provenance, not a native lease or query capability.
/// Clones share only the issuer epoch; validation MUST use the live Publisher
/// under the Actor's newly admitted source scope on every send attempt.
#[derive(Clone)]
pub(crate) struct GrantResultFence {
 seal:LeaseSeal, shape:QueryShape, offset:usize, limit:usize, panel_cancel:Cancel,
}
impl GrantResultFence {
 /// In-memory prefilter only, never a substitute for validate_grant_result.
 /// Separate atomics cannot promise a global transaction with cancellation/send.
 pub(crate) fn check_cancelled_or_revoked(&self)->Result<(),PushedQueryFailure>{
  if !self.seal.epoch.current(self.seal.nonce){return Err(failure("Display result issuer revoked"))}
  if self.seal.source_cancel.is_cancelled()||self.seal.cache_cancel.is_cancelled()||self.panel_cancel.is_cancelled(){return Err(PushedQueryFailure::Cancelled)}
  if !self.seal.epoch.current(self.seal.nonce){return Err(failure("Display result issuer revoked"))}Ok(())
 }
}
impl Publisher {
 pub(crate) fn grant_result_fence(&mut self,a:&DisplayAdmission<'_>,token:&PublishedToken,request:&QueryRequest)->Result<GrantResultFence,PushedQueryFailure>{
  let result=(||{
   self.grant_guard(a)?;self.grant_seal(a,token)?;
   if !self.grant_request_supported(request)?{return Err(failure("Cannot fence unsupported display request"))}
   let shape=QueryShape::new(request).map_err(projection_failure)?;
   let fence=GrantResultFence{seal:self.grant.slot.as_ref().expect("checked seal").seal.clone(),shape,offset:request.offset,limit:request.limit,panel_cancel:a.panel.clone()};
   self.grant_guard(a)?;self.grant_seal(a,token)?;fence.check_cancelled_or_revoked()?;Ok(fence)
  })();self.grant_revoke_error(a,&result);result
 }
 pub(crate) fn validate_grant_result(&mut self,a:&DisplayAdmission<'_>,query_token:&QueryToken,request:&QueryRequest,fence:&GrantResultFence)->Result<(),PushedQueryFailure>{
  let result=(||{
   // Terminal/native owner failures take precedence over cancellation/prefilter.
   self.grant_guard(a)?;
   let token=match self.grant_published_token(a,query_token)?{Availability::Ready(t)=>t,_=>return Err(failure("Display result requires same-owner published token"))};
   self.grant_seal(a,&token)?;
   let seal=&fence.seal;
   if !Arc::ptr_eq(&seal.epoch,&self.grant.epoch)||!Arc::ptr_eq(&seal.owner,&self.read_owner)
    ||seal.published!=token||seal.root!=self.root.file||!seal.source.same_instance(&a.identity)
    ||!fence.shape.matches(request)||fence.offset!=request.offset||fence.limit!=request.limit{
    return Err(failure("Display result owner/token/root/source/request mismatch"))
   }
   fence.check_cancelled_or_revoked()?;
   self.grant_guard(a)?;self.grant_seal(a,&token)?;fence.check_cancelled_or_revoked()
  })();self.grant_revoke_error(a,&result);result
 }
}
