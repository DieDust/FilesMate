//! Explicit shadow harness only. No production route calls these methods.
//! Export provenance is NOT a reader capability. Every comparison first uses SQL.
use super::*;
use crate::compact_generation_projection::{GenerationProjection,ProjectionBudgets,QueryShape,ProjectionError};
use filesmate_compact_index_slice::sorted_query::{Cancellation,ResolveBudget,Selector};

pub(crate) struct ShadowProjection {
 owner:Arc<()>, published:PublishedToken, session:QueryToken,
 projection:GenerationProjection,
}
#[derive(Debug)]
pub(crate) struct ShadowComparison {
 pub sql:CandidatePage,
 pub selected_ids:Vec<i64>,
}
fn projection_error(e:ProjectionError)->PushedQueryFailure{match e{ProjectionError::Cancelled=>PushedQueryFailure::Cancelled,ProjectionError::Rejected(s)=>PushedQueryFailure::Failure(s)}}
impl Publisher {
 fn shadow_current(&mut self,token:&PublishedToken,cancel:&Cancellation)->Result<(),PushedQueryFailure>{
  if self.closed{return Err(PushedQueryFailure::Failure("Shadow owner closed".into()))}
  if self.store.stopped(){return Err(self.pushed_query_failure(Failure::Admission("Shadow owner stopped".into())))}
  if cancel(){return Err(PushedQueryFailure::Cancelled)}
  self.verify().map_err(PushedQueryFailure::Failure)?;
  if token.logical_id!=self.id{return Err(PushedQueryFailure::Failure("Foreign shadow token".into()))}
  let state=match self.store.durable_state(self.id){Ok(s)=>s,Err(e)=>return Err(self.pushed_query_failure(e))};
  if state.published.as_ref()!=Some(token){return Err(PushedQueryFailure::Failure("Shadow publication changed".into()))}
  if cancel(){return Err(PushedQueryFailure::Cancelled)}Ok(())
 }
 /// Existing guarded Work::Read page export, bounded before accumulation. Each
 /// page and final current check retain original storage/error semantics.
 pub(crate) fn export_shadow(&mut self,token:&PublishedToken,budgets:ProjectionBudgets,cancel:Cancellation)->Result<ShadowProjection,PushedQueryFailure>{
  self.export_shadow_inner(token,budgets,cancel,|_,_|{})
 }
 pub(super) fn export_shadow_inner(&mut self,token:&PublishedToken,budgets:ProjectionBudgets,cancel:Cancellation,mut between:impl FnMut(&mut Publisher,usize))->Result<ShadowProjection,PushedQueryFailure>{
  self.shadow_current(token,&cancel)?;
  if budgets.max_rows==0||budgets.max_bytes==0{return Err(PushedQueryFailure::Failure("Nonzero shadow budgets required".into()))}
  let session=self.session_token()?.ok_or_else(||PushedQueryFailure::Failure("No published shadow session".into()))?;
  let mut rows=Vec::new();let mut bytes=0usize;let mut after=0;let mut chunks=0;
  loop{
   self.shadow_current(token,&cancel)?;
   let page=match self.store.published_page(token,after,128){Ok(p)=>p,Err(e)=>return Err(self.pushed_query_failure(e))};
   if page.token!=token.token{return Err(PushedQueryFailure::Failure("Mixed shadow page token".into()))}
   for e in page.entries{
    if cancel(){return Err(PushedQueryFailure::Cancelled)}
    if rows.len()>=budgets.max_rows{return Err(PushedQueryFailure::Failure("Shadow row budget exceeded".into()))}
    let id=e.location;let entry=project_entry(e,self.root.file.id.volume).map_err(PushedQueryFailure::Failure)?;
    bytes=budgets.check_row(rows.len(),bytes,&entry).map_err(projection_error)?;
    rows.push((id,entry));
   }
   chunks+=1;between(self,chunks);
   if page.done{break}
   if page.after_id<=after{return Err(PushedQueryFailure::Failure("Nonadvancing shadow page".into()))}after=page.after_id;
  }
  self.shadow_current(token,&cancel)?;
  if self.session_token()?.as_ref()!=Some(&session){return Err(PushedQueryFailure::Failure("Shadow owner/session changed".into()))}
  let projection=GenerationProjection::build(rows,self.root.file.path.clone(),budgets,&*cancel).map_err(projection_error)?;
  self.shadow_current(token,&cancel)?;
  Ok(ShadowProjection{owner:self.read_owner.clone(),published:token.clone(),session,projection})
 }
 /// Compare both production query routes, including exact ordinal/member IDs and
 /// selection membership. Only the original SQL CandidatePage is returned.
 pub(crate) fn compare_shadow(&mut self,shadow:&mut ShadowProjection,request:&QueryRequest,panel:u64,cancel:Cancellation)->Result<ShadowComparison,PushedQueryFailure>{
  if !Arc::ptr_eq(&shadow.owner,&self.read_owner){return Err(PushedQueryFailure::Failure("Foreign shadow owner".into()))}
  QueryShape::new(request).map_err(projection_error)?;
  let sql=self.query_pushed_cancellable(&shadow.published,request,cancel.clone())?;
  let end=request.offset.checked_add(request.limit).ok_or_else(||PushedQueryFailure::Failure("Shadow ordinal overflow".into()))?;
  let resolved=self.resolve_session(&shadow.session,request,Selector::Ordinals{start:request.offset.min(sql.total),end:end.min(sql.total)},ResolveBudget{max_entries:MAX_PAGE,max_bytes:8*1024*1024},cancel.clone(),false)?;
  let ids:Vec<_>=resolved.entries.iter().map(|m|m.id.0).collect();
  let entries:Vec<_>=resolved.entries.iter().map(|m|m.entry.clone()).collect();
  if resolved.total!=sql.total||ids!=sql.ids||entries!=sql.entries||resolved.entries.iter().enumerate().any(|(i,m)|m.ordinal!=request.offset+i){return Err(PushedQueryFailure::Failure("SQL query/ordinal shadow mismatch".into()))}
  let projected=shadow.projection.query(request,&*cancel).map_err(projection_error)?;
  if projected!=sql{return Err(PushedQueryFailure::Failure("Generation projection shadow mismatch".into()))}
  // This is the exact Publisher operation used by Actor::selected_page_ids;
  // selection remains SQL authority, never a Vec ordinal or local bitset.
  let selected_ids=self.selected_membership(panel,&shadow.session,request,sql.ids.clone(),cancel.clone())?;
  let projected_selected=self.selected_membership(panel,&shadow.session,request,projected.ids,cancel.clone())?;
  if selected_ids!=projected_selected{return Err(PushedQueryFailure::Failure("Shadow selection membership mismatch".into()))}
  self.shadow_current(&shadow.published,&cancel)?;
  Ok(ShadowComparison{sql,selected_ids})
 }
}
