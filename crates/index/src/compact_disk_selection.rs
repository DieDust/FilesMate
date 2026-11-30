//! Publisher-owned bounded capability directory, never a cache of selected Entries.
//! The disk set is authoritative; caps cannot be recovered from persisted nonces.
use super::*;
use filesmate_compact_index_slice::selection::{Owner,SelectionCap,SelectionAction};
use filesmate_compact_index_slice::sorted_query::{SymbolicSelection,Cancellation};
use std::collections::BTreeMap;
#[derive(Clone)]
pub(crate) struct SavedSelection{pub cap:SelectionCap,pub request:QueryRequest}
#[derive(Default)]
pub(crate) struct SelectionBook{pub owner:Option<Owner>,pub sets:BTreeMap<u64,SavedSelection>}
fn panel_key(panel:u64)->[u8;16]{let mut key=[0;16];key[..8].copy_from_slice(&panel.to_le_bytes());key[8..].copy_from_slice(b"FMSELECT");key}
impl Publisher{
 fn selection_read_ready(&mut self,token:&QueryToken)->Result<(),PushedQueryFailure>{
 let grant_checked_result=(||{
  if self.closed{return Err(PushedQueryFailure::Failure("Compact owner stopped".into()))}
  if self.store.stopped(){return Err(self.pushed_query_failure(Failure::Admission("Compact selection owner stopped".into())))}
  self.verify().map_err(PushedQueryFailure::Failure)?;
  if !Arc::ptr_eq(&token.owner,&self.read_owner){return Err(PushedQueryFailure::Failure("Foreign selection read session".into()))}
  Ok(())
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 fn selection_plan(&self,request:&QueryRequest,cancel:Cancellation)->Result<core::sorted_query::Plan,PushedQueryFailure>{
 let grant_checked_result=(||{
  let mut plan=crate::compact_contract_adapter::pushed_plan(request,&self.root.file.path,self.root.file.id.volume).map_err(PushedQueryFailure::Failure)?;
  plan.cancellation=Some(cancel);Ok(plan)
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 pub(crate) fn saved_selection(&mut self,panel:u64)->Result<Option<SavedSelection>,PushedQueryFailure>{
 let grant_checked_result=(||{
  if self.store.stopped(){return Err(self.pushed_query_failure(Failure::Admission("Compact selection owner stopped".into())))}
  if self.closed{return Err(PushedQueryFailure::Failure("Compact owner stopped".into()))}
  Ok(self.selections.sets.get(&panel).cloned())
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 pub(crate) fn mutate_selection_session(&mut self,panel:u64,token:&QueryToken,request:&QueryRequest,selector:SymbolicSelection,action:SelectionAction,cancel:Cancellation)->Result<SelectionCap,PushedQueryFailure>{
  #[cfg(test)] let _phase_timing=crate::compact_runtime_router::diagnostics::scan_timing::span(12);
 let grant_checked_result=(||{
  self.selection_read_ready(token)?;
  if cancel(){return Err(PushedQueryFailure::Cancelled)}
  if self.selections.owner.is_none(){let owner=match self.store.new_selection_owner(){Ok(o)=>o,Err(e)=>return Err(self.pushed_query_failure(e))};self.selections.owner=Some(owner);}
  let owner=self.selections.owner.as_ref().unwrap().clone();let old=self.selections.sets.get(&panel).map(|s|s.cap.clone());
  let plan=self.selection_plan(request,cancel.clone())?;
  let estimate=match &token.kind{
   QueryKind::Complete(t)=>self.store.estimate_mutation_published_selection(&owner,panel_key(panel),old.as_ref(),t,plan,selector.clone(),action),
   QueryKind::Observed(t)=>self.store.estimate_mutation_observed_selection(&owner,panel_key(panel),old.as_ref(),t,plan,selector.clone(),action),
  };
  let budget=match estimate{Ok(b)=>b,Err(e)=>return Err(self.pushed_query_failure(e))};
  let plan=self.selection_plan(request,cancel)?;
  let result=match &token.kind{
   QueryKind::Complete(t)=>self.store.mutate_published_selection(&owner,panel_key(panel),old.as_ref(),t,plan,selector,action,budget),
   QueryKind::Observed(t)=>self.store.mutate_observed_selection(&owner,panel_key(panel),old.as_ref(),t,plan,selector,action,budget),
  };
  let cap=match result{Ok(c)=>c,Err(e)=>return Err(self.pushed_query_failure(e))};
  // A successful transaction is not undone by cancellation observed afterwards.
  // Keep its new cap even if the UI later discards its response.
  self.selections.sets.insert(panel,SavedSelection{cap:cap.clone(),request:request.clone()});Ok(cap)
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
}

impl Publisher{
 fn rebase_plans(&self,requests:&BTreeMap<u64,QueryRequest>,cancel:Cancellation)->Result<Vec<core::selection::RebasePlan>,Failure>{
 let grant_checked_result=(||{
  let mut plans=Vec::with_capacity(self.selections.sets.len());
  for (panel,saved) in &self.selections.sets{
   let request=requests.get(panel).ok_or_else(||Failure::Admission("Missing selection query binding".into()))?;
   let plan=self.selection_plan(request,cancel.clone()).map_err(|e|Failure::Admission(e.to_string()))?;
   plans.push(core::selection::RebasePlan{cap:saved.cap.clone(),plan});
  }Ok(plans)
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 pub(crate) fn finish_selected_generation(&mut self,token:&GenerationToken,terminal:Terminal,issues:usize,cancel:Cancel)->Result<DurableState,Failure>{
 self.revoke_display_grant();

 let grant_checked_result=(||{
  if !matches!(&terminal,Terminal::Complete|Terminal::Empty)||issues!=0{return self.store.finish_generation(token,terminal,issues)}
  let mut requests=BTreeMap::new();
  for (panel,saved) in &self.selections.sets{let mut request=saved.request.clone();request.capture_calendar().map_err(Failure::Admission)?;requests.insert(*panel,request);}
  let cancelled:Cancellation=Arc::new(move||cancel.is_cancelled());
  let estimate=self.rebase_plans(&requests,cancelled.clone())?;
  let budget={
   #[cfg(test)] let _diagnostic=crate::compact_runtime_router::diagnostics::span("selection-estimate");
   self.store.estimate_selection_rebase(self.id,token.token(),estimate)?
  };
  let plans=self.rebase_plans(&requests,cancelled)?;
  let (state,caps)={
   #[cfg(test)] let _diagnostic=crate::compact_runtime_router::diagnostics::span("selection-rebase-commit");
   self.store.finish_generation_with_selections(token,terminal,issues,plans,budget)?
  };
  // Core checked the complete live-cap directory in the same publication TX.
  // Commit all new query/calendar bindings with its capabilities, never before.
  for cap in caps{let panel=u64::from_le_bytes(cap.panel()[..8].try_into().unwrap());
   let request=requests.remove(&panel).expect("core returned only validated panel caps");
   self.selections.sets.insert(panel,SavedSelection{cap,request});
  }Ok(state)
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 pub(crate) fn finish_selected_observed(&mut self,token:&GenerationToken,reason:String,issues:usize,cancel:Cancel)->Result<DurableState,Failure>{
 self.revoke_display_grant();

 let grant_checked_result=(||{
  let requests=self.selections.sets.iter().map(|(p,s)|(*p,s.request.clone())).collect();
  let cancelled:Cancellation=Arc::new(move||cancel.is_cancelled());
  let plans=self.rebase_plans(&requests,cancelled)?;
  let old=self.selections.sets.values().try_fold(0u64,|n,s|n.checked_add(s.cap.count())).ok_or_else(||Failure::Admission("Selection count overflow".into()))?;
  let budget=core::selection::SelectionBudget{max_new_members:0,max_old_members:old,max_sets:plans.len(),max_aux_bytes:0};
  let (state,_)=self.store.finish_observed_partial_with_selections(token,reason,issues,plans,budget)?;
  // Partial changes neither old membership nor its captured calendar.
  Ok(state)
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
}

impl Publisher{
 pub(crate) fn drop_selection_session(&mut self,panel:u64)->Result<(),PushedQueryFailure>{
 let grant_checked_result=(||{
  if self.store.stopped(){return Err(self.pushed_query_failure(Failure::Admission("Compact selection owner stopped".into())))}
  let Some(saved)=self.selections.sets.get(&panel).cloned()else{return Ok(())};
  let budget=core::selection::SelectionBudget{max_new_members:0,max_old_members:saved.cap.count(),max_sets:1,max_aux_bytes:0};
  if let Err(e)=self.store.drop_selection(&saved.cap,budget){return Err(self.pushed_query_failure(e))}
  self.selections.sets.remove(&panel);Ok(())
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 pub(crate) fn selected_membership(&mut self,panel:u64,token:&QueryToken,request:&QueryRequest,ids:Vec<i64>,cancel:Cancellation)->Result<Vec<i64>,PushedQueryFailure>{
 let grant_checked_result=(||{
  self.selection_read_ready(token)?;
  let Some(cap)=self.selections.sets.get(&panel).map(|s|s.cap.clone())else{return Ok(vec![])};
  let plan=self.selection_plan(request,cancel)?;
  let result=match &token.kind{QueryKind::Complete(t)=>self.store.selection_membership_published(&cap,t,plan,ids),QueryKind::Observed(t)=>self.store.selection_membership_observed(&cap,t,plan,ids)};
  result.map_err(|e|self.pushed_query_failure(e))
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 pub(crate) fn selected_summary(&mut self,panel:u64,cancel:Cancellation)->Result<Option<core::selection::Summary>,PushedQueryFailure>{
 let grant_checked_result=(||{
  if self.store.stopped(){return Err(self.pushed_query_failure(Failure::Admission("Compact selection owner stopped".into())))}
  let Some(cap)=self.selections.sets.get(&panel).map(|s|s.cap.clone())else{return Ok(None)};
  self.store.selection_summary(&cap,Some(cancel)).map(Some).map_err(|e|self.pushed_query_failure(e))
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 pub(crate) fn capture_disk_selection(&mut self,panel:u64,token:&QueryToken,request:&QueryRequest,budget:ResolveBudget,cancel:Cancellation,verify_files:bool,memory:bool)->Result<SelectedMembers,PushedQueryFailure>{
  #[cfg(test)] let _phase_timing=crate::compact_runtime_router::diagnostics::scan_timing::span(13);
 let grant_checked_result=(||{
  self.selection_read_ready(token)?;
  let Some(cap)=self.selections.sets.get(&panel).map(|s|s.cap.clone())else{return Ok(SelectedMembers{total:0,selected:0,entries:vec![]})};
  let plan=self.selection_plan(request,cancel.clone())?;
  let result=if memory{self.store.selection_memory(&cap,plan,budget)}else{match &token.kind{QueryKind::Complete(t)=>self.store.capture_current_published_selection(&cap,t,plan,budget),QueryKind::Observed(t)=>self.store.capture_current_observed_selection(&cap,t,plan,budget)}};
  let resolved=match result{Ok(r)=>r,Err(e)=>return Err(self.pushed_query_failure(e))};
  let mut entries=Vec::with_capacity(resolved.entries.len());
  for row in resolved.entries{
   if cancel(){return Err(PushedQueryFailure::Cancelled)}
   let id=RowId(row.entry.location);let entry=project_entry(row.entry,self.root.file.id.volume).map_err(PushedQueryFailure::Failure)?;
   if verify_files{
    let parent=Cancel::default();let read=file_reads().enter(&entry.file.path,false,&parent).map_err(PushedQueryFailure::Failure)?;
    let lease=self.scope.authorize(&entry.file.path).map_err(PushedQueryFailure::Failure)?;
    lease.verify(&entry.file).map_err(|e|PushedQueryFailure::Failure(e.to_string()))?;
    if read.cancel.is_cancelled()||cancel(){return Err(PushedQueryFailure::Cancelled)}
   }
   entries.push(Member{ordinal:row.ordinal,id,entry});
  }
  if cancel(){return Err(PushedQueryFailure::Cancelled)}
  Ok(SelectedMembers{total:resolved.total,selected:resolved.selected,entries})
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
}

impl Publisher{
 pub(crate) fn rebind_selection_query(&mut self,panel:u64,request:QueryRequest,cancel:Cancellation)->Result<(),PushedQueryFailure>{
 let grant_checked_result=(||{
  // Called only for non-membership options. Check old cap before replacing its
  // pure sort/page binding; never materialize new members from changed metadata.
  let _=self.selected_summary(panel,cancel)?;
  if let Some(saved)=self.selections.sets.get_mut(&panel){saved.request=request;}Ok(())
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
}

/// Private, one-use, handle-free same-owner transfer. No Deserialize/Clone.
pub(crate) struct LiveSelection{root:LocatedFile,transfer:core::selection::SelectionTransfer,requests:BTreeMap<u64,QueryRequest>}
impl Publisher{
 pub(crate) fn close_with_live_selection(mut self)->Result<(crate::compact_persistent_store::RecoveryReceipt,Option<LiveSelection>),String>{
 self.revoke_display_grant();

  if self.closed||self.store.stopped(){return Err("Stopped publisher cannot issue live selection transfer".into())}
  if let Some(stage)=self.stage.take(){stage.cancel.cancel()}
  if self.selections.sets.is_empty(){return self.store.close_with_receipt().map(|r|(r,None)).map_err(error)}
  let owner=self.selections.owner.take().ok_or("Missing live selection owner")?;
  let requests=self.selections.sets.into_iter().map(|(p,s)|(p,s.request)).collect();
  let (receipt,transfer)=self.store.close_with_selection_receipt(&owner).map_err(error)?;
  Ok((receipt,Some(LiveSelection{root:self.root.file,transfer,requests})))
 }
 pub(crate) fn resume_live_selection(&mut self,live:LiveSelection,cancel:Cancellation)->Result<(),String>{
 self.revoke_display_grant();

 let grant_checked_result=(||{
  if self.closed||self.store.stopped()||live.root!=self.root.file||!self.selections.sets.is_empty(){return Err("Live selection source/owner changed".into())}
  self.verify()?;
  let owner=self.selections.owner.clone().ok_or("Missing newly admitted selection owner")?;
  let caps=match self.store.consume_selection_transfer(live.transfer,&owner,Some(cancel)){Ok(c)=>c,Err(e)=>{let message=e.to_string();self.pushed_query_failure(e);return Err(message)}};
  let mut requests=live.requests;let mut next=BTreeMap::new();
  for cap in caps{let panel=u64::from_le_bytes(cap.panel()[..8].try_into().unwrap());
   let Some(request)=requests.remove(&panel)else{self.closed=true;self.state=LoadState::Failed("Committed live selection panel binding mismatch".into());return Err("Live selection panel binding changed; owner stopped".into())};
   next.insert(panel,SavedSelection{cap,request});
  }
  if !requests.is_empty(){self.closed=true;self.state=LoadState::Failed("Committed live selection transfer incomplete".into());return Err("Live selection transfer incomplete; owner stopped".into())}
  self.selections.sets=next;self.selections.owner=Some(owner);Ok(())
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
}
