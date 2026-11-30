//! Token-bound query membership. No wide results/selection tables or authority cache.
use super::*;
use filesmate_compact_index_slice::sorted_query::{Selector,ResolveBudget};
#[derive(Clone,Debug)]
pub(crate) struct QueryToken{owner:Arc<()>,kind:QueryKind}
#[derive(Clone,Debug)]
enum QueryKind{Complete(PublishedToken),Observed(core::durable::observed::ObservedToken)}
impl PartialEq for QueryToken{fn eq(&self,other:&Self)->bool{Arc::ptr_eq(&self.owner,&other.owner)&&match(&self.kind,&other.kind){
 (QueryKind::Complete(a),QueryKind::Complete(b))=>a==b,
 (QueryKind::Observed(a),QueryKind::Observed(b))=>a.logical_id()==b.logical_id()&&a.generation()==b.generation()&&a.observation_revision()==b.observation_revision()&&a.token()==b.token(),_=>false}}}
#[derive(Clone,Debug)]pub(crate) struct Member{pub ordinal:usize,pub id:RowId,pub entry:Entry}
pub(crate) struct ResolvedMembers{pub total:usize,pub entries:Vec<Member>}
pub(crate) struct SelectedMembers{pub total:usize,pub selected:usize,pub entries:Vec<Member>}
impl Publisher{
 pub(crate) fn session_token(&mut self)->Result<Option<QueryToken>,PushedQueryFailure>{
 let grant_checked_result=(||{
  if self.closed{return Err(PushedQueryFailure::Failure("Compact owner stopped".into()))}
  if self.store.stopped(){return Err(self.pushed_query_failure(Failure::Admission("Compact session owner stopped before read".into())))}
  if let Some(t)=self.token(){return Ok(Some(QueryToken{owner:self.read_owner.clone(),kind:QueryKind::Complete(t)}))}
  let token=match self.store.observed_token(self.id){Ok(t)=>t,Err(e)=>return Err(self.pushed_query_failure(e))};
  Ok(token.map(|t|QueryToken{owner:self.read_owner.clone(),kind:QueryKind::Observed(t)}))
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 pub(crate) fn resolve_session(&mut self,token:&QueryToken,request:&QueryRequest,selector:Selector,budget:ResolveBudget,cancel:core::sorted_query::Cancellation,verify_files:bool)->Result<ResolvedMembers,PushedQueryFailure>{
 let grant_checked_result=(||{
  if self.closed{return Err(PushedQueryFailure::Failure("Compact owner stopped".into()))}
  if self.store.stopped(){return Err(self.pushed_query_failure(Failure::Admission("Compact session owner stopped before read".into())))}
  self.verify().map_err(PushedQueryFailure::Failure)?;
  if !Arc::ptr_eq(&token.owner,&self.read_owner){return Err(PushedQueryFailure::Failure("Foreign publisher read session".into()))}
  let id=match &token.kind{QueryKind::Complete(t)=>t.logical_id,QueryKind::Observed(t)=>t.logical_id()};
  if id!=self.id{return Err(PushedQueryFailure::Failure("Foreign query token".into()))}
  let mut plan=crate::compact_contract_adapter::pushed_plan(request,&self.root.file.path,self.root.file.id.volume).map_err(PushedQueryFailure::Failure)?;
  plan.cancellation=Some(cancel.clone());
  let result=match &token.kind{QueryKind::Complete(t)=>self.store.published_resolve(t,plan,selector,budget),QueryKind::Observed(t)=>self.store.observed_resolve(t,plan,selector,budget)};
  let resolved=match result{Ok(r)=>r,Err(e)=>return Err(self.pushed_query_failure(e))};
  let mut entries=Vec::with_capacity(resolved.entries.len());
  for m in resolved.entries{
   if cancel(){return Err(PushedQueryFailure::Cancelled)}
   let id=RowId(m.entry.location);let entry=project_entry(m.entry,self.root.file.id.volume).map_err(PushedQueryFailure::Failure)?;
   if verify_files{
    // Cached HandleVerified is provenance, not an opening capability. Current
    // physical identity is rechecked under the real global operation interlock.
    let parent=Cancel::default();let read=file_reads().enter(&entry.file.path,false,&parent).map_err(PushedQueryFailure::Failure)?;
    let lease=self.scope.authorize(&entry.file.path).map_err(PushedQueryFailure::Failure)?;
    lease.verify(&entry.file).map_err(|e|PushedQueryFailure::Failure(e.to_string()))?;
    if read.cancel.is_cancelled()||cancel(){return Err(PushedQueryFailure::Cancelled)}
   }
   entries.push(Member{ordinal:m.ordinal,id,entry});
  }
  if cancel(){return Err(PushedQueryFailure::Cancelled)}
  Ok(ResolvedMembers{total:resolved.total,entries})
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 /// Count-only returns no members and grants no capture authorization.
 pub(crate) fn selection_session(&mut self,token:&QueryToken,request:&QueryRequest,selection:core::sorted_query::SymbolicSelection,budget:Option<ResolveBudget>,cancel:core::sorted_query::Cancellation,verify_files:bool)->Result<SelectedMembers,PushedQueryFailure>{
 let grant_checked_result=(||{
  if self.closed{return Err(PushedQueryFailure::Failure("Compact owner stopped".into()))}
  if self.store.stopped(){return Err(self.pushed_query_failure(Failure::Admission("Compact session owner stopped before read".into())))}
  self.verify().map_err(PushedQueryFailure::Failure)?;
  if !Arc::ptr_eq(&token.owner,&self.read_owner){return Err(PushedQueryFailure::Failure("Foreign publisher read session".into()))}
  let id=match &token.kind{QueryKind::Complete(t)=>t.logical_id,QueryKind::Observed(t)=>t.logical_id()};
  if id!=self.id{return Err(PushedQueryFailure::Failure("Foreign query token".into()))}
  let mut plan=crate::compact_contract_adapter::pushed_plan(request,&self.root.file.path,self.root.file.id.volume).map_err(PushedQueryFailure::Failure)?;
  plan.cancellation=Some(cancel.clone());
  let result=match &token.kind{QueryKind::Complete(t)=>self.store.published_selection(t,plan,selection,budget),QueryKind::Observed(t)=>self.store.observed_selection(t,plan,selection,budget)};
  let resolved=match result{Ok(r)=>r,Err(e)=>return Err(self.pushed_query_failure(e))};
  let mut entries=Vec::with_capacity(resolved.entries.len());
  for m in resolved.entries{
   if cancel(){return Err(PushedQueryFailure::Cancelled)}
   let id=RowId(m.entry.location);let entry=project_entry(m.entry,self.root.file.id.volume).map_err(PushedQueryFailure::Failure)?;
   if verify_files{
    // Cached HandleVerified is provenance, not an opening capability. Current
    // physical identity is rechecked under the real global operation interlock.
    let parent=Cancel::default();let read=file_reads().enter(&entry.file.path,false,&parent).map_err(PushedQueryFailure::Failure)?;
    let lease=self.scope.authorize(&entry.file.path).map_err(PushedQueryFailure::Failure)?;
    lease.verify(&entry.file).map_err(|e|PushedQueryFailure::Failure(e.to_string()))?;
    if read.cancel.is_cancelled()||cancel(){return Err(PushedQueryFailure::Cancelled)}
   }
   entries.push(Member{ordinal:m.ordinal,id,entry});
  }
  if cancel(){return Err(PushedQueryFailure::Cancelled)}
  Ok(SelectedMembers{total:resolved.total,selected:resolved.selected,entries})
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
}

#[path="compact_disk_selection.rs"] mod disk_selection;
pub(crate) use disk_selection::{SelectionBook,SavedSelection,LiveSelection};

impl Publisher {
 /// Re-admit display of an already validated immutable summary. Not a new DB
 /// query, not corruption detection, and never an operation/capture capability.
 pub(crate) fn admit_cached_total(&mut self,expected:&QueryToken)->Result<(),PushedQueryFailure>{
 let grant_checked_result=(||{
  if !matches!(self.state,LoadState::Complete|LoadState::Empty){return Err(PushedQueryFailure::Failure("Cached total requires complete publisher".into()))}
  let current=self.session_token()?;
  self.verify().map_err(PushedQueryFailure::Failure)?;
  if !matches!(&expected.kind,QueryKind::Complete(_)) || current.as_ref()!=Some(expected){return Err(PushedQueryFailure::Failure("Cached total owner/token changed".into()))}
  Ok(())
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
}


#[cfg(feature="experimental-compact-hot-display")]
impl Publisher {
 /// No SQL or token upgrading. Observed remains in its original SQL lane.
 pub(crate) fn grant_published_token(&mut self,a:&generation_grant::DisplayAdmission<'_>,token:&QueryToken)->Result<generation_grant::Availability<PublishedToken>,PushedQueryFailure>{
  let result=(||{
   self.grant_guard(a)?;
   if !Arc::ptr_eq(&token.owner,&self.read_owner){return Err(PushedQueryFailure::Failure("Foreign publisher display session".into()))}
   match &token.kind{
    QueryKind::Complete(t)=>{
     if t.logical_id!=self.id||self.durable.published.as_ref()!=Some(t){return Err(PushedQueryFailure::Failure("Stale/foreign published display token".into()))}
     Ok(generation_grant::Availability::Ready(t.clone()))
    },
    QueryKind::Observed(t)=>{
     if t.logical_id()!=self.id{return Err(PushedQueryFailure::Failure("Foreign observed display token".into()))}
     Ok(generation_grant::Availability::Unsupported)
    }
   }
  })();self.grant_revoke_error(a,&result);result
 }
}
