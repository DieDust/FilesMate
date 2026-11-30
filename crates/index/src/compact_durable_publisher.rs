//! Default-disabled, normal private enumeration into guarded durable generations.
//! No native journal, incremental removal, arbitrary cold-open, or default route.
use super::*;
use crate::compact_persistent_store::{OwnedStore,Failure};
use crate::compact_store_bridge::{Limits,metadata,verification,relative_parts,object_id,project_entry};
use crate::compact_contract_adapter::{CandidatePage,CandidateRow,QueryRequest,evaluate};
use crate::compact_scan_publisher::{Budgets,Outcome,Mode};
use filesmate_compact_index_slice::{self as core,durable::{Namespace,DurableState,GenerationToken,PublishedToken,Terminal,State}};
use std::os::windows::ffi::OsStrExt;
pub(super) use filesmate_compact_index_slice::durable::Start;
/// Only verified cooperative cancellation is Paused-worthy; retain all other failures.
#[derive(Debug)]
pub(super) enum PushedQueryFailure { Cancelled, Failure(String) }
/// Exact transaction outcome, never inferred from error text or cancellation.
#[derive(Debug)]
pub(super) enum MaintenanceFailure { NotStarted(String), RolledBack(String), Failed(String), Stopped(String) }
#[derive(Debug)]
pub(super) enum MaintenanceStep { Idle, Busy, Paused, Progress(core::durable::reclaim::Progress) }
impl std::fmt::Display for PushedQueryFailure{fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{match self{Self::Cancelled=>f.write_str("Compact query cancelled"),Self::Failure(s)=>f.write_str(s)}}}
struct Stage {cap:GenerationToken,rows:usize,bytes:usize,cancel:Cancel,observation:crate::compact_ordinary_observation::Receipt}
pub(super) struct Publisher {
 #[cfg(feature="experimental-compact-hot-display")] grant:generation_grant::GrantIssuer,
 selections:session_resolver::SelectionBook,read_owner:Arc<()>,store:OwnedStore,id:i64,scope:ReadScope,root:Entry,exclusions:Arc<exclusions::Compiled>,budgets:Budgets,
 durable:DurableState,state:LoadState,stage:Option<Stage>,closed:bool,
 #[cfg(feature="experimental-compact-hot-display")] issue_generation:Option<PublishedToken>,
 #[cfg(test)] before_publish:Option<Box<dyn FnOnce()>>,
}
fn load_state(s:&DurableState)->LoadState{match s.state {
 State::Unknown=>LoadState::Unknown,State::Building=>LoadState::Loading,
 State::Complete=>LoadState::Complete,State::Empty=>LoadState::Empty,
 State::Failed=>LoadState::Failed(s.failure.clone().unwrap_or_else(||"Persistent generation failed".into())),
 State::Cancelled=>LoadState::Cancelled,State::Partial=>LoadState::Partial(s.failure.clone().unwrap_or_else(||"Incomplete generation".into())),
}}
impl Publisher {
 pub(super) fn disk_footprint(&self)->Result<u64,String>{
 let grant_checked_result=(||{self.store.footprint().map_err(|e|e.to_string())
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 pub(super) fn new(mut store:OwnedStore,id:i64,scope:ReadScope,root:Entry,exclusions:Arc<exclusions::Compiled>,budgets:Budgets)->Result<Self,String>{
  if scope.volume_allowed()||scope.inspect_only(){return Err("Durable publisher requires explicit private scan scope".into())}
  if [budgets.batch_rows,budgets.batch_bytes].contains(&0)||budgets.generation_rows==Some(0)||budgets.generation_bytes==Some(0){return Err("Nonzero publisher budgets required".into())}
  scope.authorize(&root.file.path)?.verify(&root.file).map_err(error)?;
  if !root.is_dir||root.is_link{return Err("Captured traversable root required".into())}
  let durable=store.register_namespace(id,Namespace{anchor:root.file.path.as_os_str().encode_wide().collect(),volume:root.file.id.volume,file_id:object_id(root.file.id.object)}).map_err(error)?;
  let state=load_state(&durable);
  let selection_owner=store.new_selection_owner().map_err(error)?;
  // Existing Building is diagnostic only: no GenerationToken is reconstructed.
  Ok(Self{#[cfg(feature="experimental-compact-hot-display")] grant:Default::default(),#[cfg(feature="experimental-compact-hot-display")] issue_generation:None,selections:session_resolver::SelectionBook{owner:Some(selection_owner),sets:Default::default()},read_owner:Arc::new(()),store,id,scope,root,exclusions,budgets,durable,state,stage:None,closed:false,#[cfg(test)] before_publish:None})
 }
 pub(super) fn state(&self)->&LoadState{&self.state}
 pub(super) fn last_epoch(&self)->i64{self.durable.last_epoch}
 pub(super) fn issues(&self)->Result<usize,String>{
 let grant_checked_result=(||{usize::try_from(self.durable.issues).map_err(|_|"Invalid durable issue count".into())
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}


 pub(super) fn closed(&self)->bool{self.closed}
 pub(super) fn token(&self)->Option<PublishedToken>{self.durable.published.clone()}
 pub(super) fn cancel(&self)->Option<Cancel>{self.stage.as_ref().map(|s|s.cancel.clone())}
 pub(super) fn observation_producer(&mut self)->Option<crate::compact_ordinary_observation::Producer>{self.stage.as_mut().and_then(|s|s.observation.producer())}
 pub(super) fn into_store(mut self)->OwnedStore{
 self.revoke_display_grant();
if let Some(s)=self.stage.take(){s.cancel.cancel()}self.store}
 fn maintenance_failure(&mut self,e:Failure)->MaintenanceFailure{
 self.revoke_display_grant();

  let message=e.to_string();
  if self.store.stopped()||matches!(&e,Failure::Core(e) if e.must_close()){
   self.closed=true;if let Some(stage)=self.stage.take(){stage.cancel.cancel()}
   if !matches!(self.state,LoadState::Failed(_)){self.state=LoadState::Failed(message.clone())}
   return MaintenanceFailure::Stopped(message)
  }
  if matches!(&e,Failure::Core(core::Error::Transaction(f)) if f.phase==core::TransactionPhase::Begin&&f.end==core::TransactionEnd::NotStarted){
   return MaintenanceFailure::NotStarted(message)
  }
  let rolled_back=matches!(&e,Failure::Core(core::Error::Transaction(f)) if f.end==core::TransactionEnd::RolledBack);
  // Maintenance must not finish a generation or clear a prior scan failure.
  if !matches!(self.state,LoadState::Failed(_)){self.state=LoadState::Failed(message.clone())}
  if rolled_back{MaintenanceFailure::RolledBack(message)}else{MaintenanceFailure::Failed(message)}
 }
 /// One bounded transaction at most. The owning actor checks source/cache
 /// admission and retains both guards until an already-started step finishes.
 /// No current active/published reference is reclaimed; core rechecks in TX.
 pub(super) fn maintenance_step(&mut self,cancelled:impl Fn()->bool)->Result<MaintenanceStep,MaintenanceFailure>{
 self.revoke_display_grant();

 let grant_checked_result=(||{
  if self.closed{return Err(MaintenanceFailure::Stopped(match &self.state{LoadState::Failed(s)=>s.clone(),_=>"Compact owner stopped".into()}))}
  if cancelled(){return Ok(MaintenanceStep::Paused)}
  if self.stage.is_some(){return Ok(MaintenanceStep::Busy)}
  // Cold-owner rows are reclamation keys only, never restored authority. A live
  // transfer is consumed before this actor is admitted to any maintenance tick.
  if let Some(owner)=self.selections.owner.clone(){
   let orphan=match self.store.selection_orphan(&owner){Ok(o)=>o,Err(e)=>return Err(self.maintenance_failure(e))};
   if cancelled(){return Ok(MaintenanceStep::Paused)}
   if let Some(orphan)=orphan{match self.store.reclaim_selection_orphan(&owner,&orphan){Ok(p)=>{debug_assert!(p.removed<=128);return Ok(MaintenanceStep::Busy)},Err(e)=>return Err(self.maintenance_failure(e))}}
  }
  let candidate=match self.store.reclaim_candidate(self.id){Ok(c)=>c,Err(e)=>return Err(self.maintenance_failure(e))};
  if cancelled(){return Ok(MaintenanceStep::Paused)}
  let Some(candidate)=candidate else{return Ok(MaintenanceStep::Idle)};
  match self.store.reclaim_step(&candidate,128){Ok(p)=>Ok(MaintenanceStep::Progress(p)),Err(e)=>Err(self.maintenance_failure(e))}
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 /// The actor calls this only after maintenance reported no remaining history.
 /// A pre-BEGIN refusal preserves its requested epoch and previous publication.
 pub(super) fn begin_after_maintenance(&mut self,epoch:i64,start:Start,parent:&Cancel)->Result<(),MaintenanceFailure>{
 self.revoke_display_grant();

 let grant_checked_result=(||{
  if self.closed{return Err(MaintenanceFailure::Stopped("Durable publisher stopped".into()))}
  if self.stage.is_some()||epoch<=0||epoch<=self.durable.last_epoch{return Err(MaintenanceFailure::Failed("New scan requires idle publisher and newer epoch".into()))}
  if matches!(start,Start::Automatic)&&matches!(self.state,LoadState::Failed(_)){return Err(MaintenanceFailure::Failed("Automatic scan cannot replace failed generation".into()))}
  if let Err(e)=self.verify(){self.closed=true;self.state=LoadState::Failed(e.clone());return Err(MaintenanceFailure::Stopped(e))}
  let cap=match self.store.begin_generation(self.id,epoch,metadata(&self.root),verification(&self.root.details.verification),start){Ok(c)=>c,Err(e)=>return Err(self.maintenance_failure(e))};
  self.durable.last_epoch=epoch;self.durable.state=State::Building;self.state=LoadState::Loading;
  let cancel=parent.child();
  let observation=crate::compact_ordinary_observation::Receipt::new(self.root.file.clone(),epoch,cancel.clone(),self.exclusions.clone());
  self.stage=Some(Stage{cap,rows:0,bytes:0,cancel,observation});Ok(())
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 #[cfg(test)]
 pub(super) fn maintenance_test_available(&self,n:u64)->crate::capacity_runtime::compact::TestAvailableCap{self.store.test_available_cap(n).unwrap()}
 #[cfg(test)]
 pub(super) fn maintenance_test_delete_after(&self,n:usize)->crate::capacity_runtime::compact::TestReclaimDeleteFault{self.store.test_reclaim_delete_after(n).unwrap()}
 #[cfg(test)]
 pub(super) fn maintenance_test_candidate(&mut self)->Option<core::durable::reclaim::Candidate>{self.store.reclaim_candidate(self.id).unwrap()}
 fn verify(&self)->Result<(),String>{
 let grant_checked_result=(||{self.scope.authorize(&self.root.file.path)?.verify(&self.root.file).map_err(error)
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 pub(super) fn begin(&mut self,epoch:i64,start:Start,mode:Mode)->Result<(),String>{
 let grant_checked_result=(||{
  self.begin_with_parent(epoch,start,mode,&Cancel::default())
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 /// The actor's recursive read-pause cancellation participates in the final
 /// publication check, not only in scanner cancellation on the next actor tick.
 pub(super) fn begin_with_parent(&mut self,epoch:i64,start:Start,mode:Mode,parent:&Cancel)->Result<(),String>{
 self.revoke_display_grant();

 let grant_checked_result=(||{
  if self.closed{return Err("Durable publisher stopped".into())}
  if !matches!(mode,Mode::Normal){return Err("Unsupported: MFT/provisional enumeration".into())}
  if epoch<=0||epoch<=self.durable.last_epoch{return Err("New scan requires strictly newer epoch".into())}
  if matches!(start,Start::Automatic)&&(self.stage.is_some()||matches!(self.state,LoadState::Failed(_))){return Err("Automatic scan cannot replace active/failed generation".into())}
  if let Err(e)=self.verify(){self.closed=true;return Err(e)}
  let cap=match self.store.begin_generation(self.id,epoch,metadata(&self.root),verification(&self.root.details.verification),start){Ok(c)=>c,Err(e)=>{let message=e.to_string();self.storage_failure(e);return Err(message)}};
  if let Some(s)=self.stage.take(){s.cancel.cancel()}
  self.durable.last_epoch=epoch;self.durable.state=State::Building;self.state=LoadState::Loading;
  let cancel=parent.child();
  let observation=crate::compact_ordinary_observation::Receipt::new(self.root.file.clone(),epoch,cancel.clone(),self.exclusions.clone());
  self.stage=Some(Stage{cap,rows:0,bytes:0,cancel,observation});Ok(())
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 #[cfg(test)]
 pub(super) fn set_before_publish(&mut self,hook:Box<dyn FnOnce()>){self.before_publish=Some(hook);}
 #[cfg(test)]
 pub(super) fn stop_store_for_read_test(&mut self){
 self.revoke_display_grant();
self.store.stop_for_read_test();}
 #[cfg(test)]
 pub(super) fn has_observed_for_test(&mut self)->bool{self.store.observed_token(self.id).unwrap().is_some()}
 fn storage_failure(&mut self,e:Failure)->Outcome{
 self.revoke_display_grant();

  let stop=self.store.stopped()||matches!(&e,Failure::Core(e) if e.must_close());
  if stop {self.closed=true;if let Some(s)=self.stage.take(){s.cancel.cancel()}self.state=LoadState::Failed(e.to_string());Outcome::Failed}
  else {self.reject(&e.to_string())}
 }
 fn finish(&mut self,terminal:Terminal,issues:usize)->Outcome{
 self.revoke_display_grant();

  #[cfg(test)] let _diagnostic=crate::compact_runtime_router::diagnostics::span("publisher-finish");
  let Some(s)=self.stage.take() else{return Outcome::Ignored};
  let published=matches!(&terminal,Terminal::Complete|Terminal::Empty)&&issues==0;
  let failed=matches!(&terminal,Terminal::Failed(_));
  let result=self.finish_selected_generation(&s.cap,terminal,issues,s.cancel.clone());s.cancel.cancel();
  match result{
   Ok(state)=>{self.state=load_state(&state);self.durable=state;#[cfg(feature="experimental-compact-hot-display")] if published{self.issue_generation=self.durable.published.clone();}if failed{Outcome::Failed}else if published{Outcome::Published}else{Outcome::Deferred}},
   Err(e)=>{
    // Only a known-safe refusal/rollback permits a separate bounded failure latch.
    // Unknown storage outcomes never trigger another SQL statement here.
    let message=format!("Terminal write failed: {e}");
    if !self.store.stopped()&&!matches!(&e,Failure::Core(e) if e.must_close()) {
     if let Ok(state)=self.store.finish_generation(&s.cap,Terminal::Failed(message.chars().take(4096).collect()),1){
      self.state=load_state(&state);self.durable=state;return Outcome::Failed
     }
    }
    self.closed=true;self.state=LoadState::Failed(message);Outcome::Failed
   }
  }
 }
 /// Consumes real EOF before the final post-check readiness decision. Ordinary
 /// changes are diagnostics, not fabricated scanner read failures. A native gap
 /// or cancellation cannot mint a sealed observation.
 pub(super) fn accept_observed(&mut self,event:Scan,ready:&mut dyn FnMut()->crate::compact_runtime_router::convergence::Readiness)->Outcome{
 self.revoke_display_grant();

  use crate::compact_runtime_router::convergence::Readiness;
  let Scan::ObservedEnd{root,epoch,issues,proof}=event else {
   if matches!(&event,Scan::End{state:LoadState::Complete|LoadState::Empty,..}) {
    // The compact runtime always installs its real producer. Bare success is
    // never its EOF proof; only independently verified policy-empty is allowed.
    let valid=match &event{Scan::End{root,epoch,..}=>*epoch==self.durable.last_epoch&&raw(root)==raw(&self.root.file.path),_=>false};
    if self.closed||!valid||self.stage.is_none(){return Outcome::Ignored}
    // Separate policy-empty proof: the immutable bound policy excludes the
    // entire root. This is NOT enumeration EOF and never seals Observed.
    let policy_empty=matches!(&event,Scan::End{state:LoadState::Complete,issues:0,..})
      &&self.stage.as_ref().is_some_and(|s|s.rows==0)
      &&self.exclusions.excludes(&self.root.file.path,self.root.file.id.volume,true);
    if !policy_empty{return self.reject("Ordinary completion requires typed exhaustion proof")}
    if self.cancelled(){return self.cancel_current()}
    if let Err(e)=self.verify(){self.closed=true;if let Some(s)=self.stage.take(){s.cancel.cancel()}self.state=LoadState::Failed(e);return Outcome::Failed}
    if let Err(e)={
   #[cfg(test)] let _diagnostic=crate::compact_runtime_router::diagnostics::span("store-check");
   self.store.check()
  }{return self.storage_failure(e)}
    #[cfg(test)] if let Some(h)=self.before_publish.take(){h()}
    let decision=ready();
    if self.cancelled()||!matches!(decision,Readiness::Clean){return self.cancel_current()}
    return self.finish(Terminal::Complete,0);
   }
   return self.accept_checked(event,&mut || !matches!(ready(),Readiness::Stop));
  };
  if self.closed||self.stage.is_none()||epoch!=self.durable.last_epoch||raw(&root)!=raw(&self.root.file.path){return Outcome::Ignored}
  if self.cancelled(){return self.cancel_current()}
  if let Err(e)=self.verify(){self.closed=true;if let Some(s)=self.stage.take(){s.cancel.cancel()}self.state=LoadState::Failed(e);return Outcome::Failed}
  let diagnostics=proof.diagnostics();
  if !self.stage.as_mut().unwrap().observation.take(proof,&self.root.file,epoch,issues){return self.reject("Foreign or stale ordinary exhaustion proof")}
  if let Err(e)={
   #[cfg(test)] let _diagnostic=crate::compact_runtime_router::diagnostics::span("store-check");
   self.store.check()
  }{return self.storage_failure(e)}
  #[cfg(test)] if let Some(h)=self.before_publish.take(){h()}
  let decision=ready();
  if self.cancelled()||matches!(decision,Readiness::Stop){return self.cancel_current()}
  let changed=matches!(decision,Readiness::Changed);
  if issues==0&&!changed{return self.finish(Terminal::Complete,0)}
  let total=match issues.checked_add(usize::from(changed)){Some(n)=>n,None=>return self.reject("Observation diagnostic count overflow")};
  let reason=format!("read_issues={issues}; changed_during_enumeration={changed}; totals cover observed entries only, not a current filesystem snapshot; {}",diagnostics.describe());
  let Some(stage)=self.stage.take()else{return Outcome::Ignored};
  if stage.cancel.is_cancelled(){self.stage=Some(stage);return self.cancel_current()}
  let result=self.finish_selected_observed(&stage.cap,reason,total,stage.cancel.clone());stage.cancel.cancel();
  match result{
   Ok(state)=>{self.state=load_state(&state);self.durable=state;Outcome::Deferred},
   Err(e)=>{
    let message=format!("Observation terminal write failed: {e}");
    if !self.store.stopped()&&!matches!(&e,Failure::Core(e) if e.must_close()){
     if let Ok(state)=self.store.finish_generation(&stage.cap,Terminal::Failed(message.chars().take(4096).collect()),1){self.state=load_state(&state);self.durable=state;return Outcome::Failed}
    }
    self.closed=true;self.state=LoadState::Failed(message);Outcome::Failed
   }
  }
 }
 fn reject(&mut self,message:&str)->Outcome{self.finish(Terminal::Failed(message.chars().take(4096).collect()),1)}
 pub(super) fn cancel_current(&mut self)->Outcome{
 self.revoke_display_grant();
self.finish(Terminal::Cancelled,0)}
 fn cancelled(&self)->bool{self.stage.as_ref().is_some_and(|s|s.cancel.is_cancelled())}
 pub(super) fn accept(&mut self,event:Scan)->Outcome{self.accept_checked(event,&mut ||true)}
 fn accept_checked(&mut self,event:Scan,ready:&mut dyn FnMut()->bool)->Outcome{
 self.revoke_display_grant();

  if matches!(&event,Scan::ObservedEnd{..}){return Outcome::Ignored}
  let(root,epoch)=match &event{Scan::Backend{root,epoch,..}|Scan::NormalBaseline{root,epoch}|Scan::Remove{root,epoch,..}|Scan::Batch{root,epoch,..}|Scan::End{root,epoch,..}|Scan::ObservedEnd{root,epoch,..}=>(root,*epoch)};
  if self.closed||self.stage.is_none()||epoch!=self.durable.last_epoch||raw(root)!=raw(&self.root.file.path){return Outcome::Ignored}
  if self.cancelled(){return self.cancel_current()}
  if let Err(e)=self.verify(){self.closed=true;if let Some(s)=self.stage.take(){s.cancel.cancel()}self.state=LoadState::Failed(e);return Outcome::Failed}
  match event {
   Scan::ObservedEnd{..}=>Outcome::Ignored,
   Scan::Backend{cursor,mode,..}=>{if cursor.is_some()||mode.to_ascii_lowercase().contains("mft"){self.reject("Unsupported native journal/MFT input")}else{Outcome::Staged}},
   Scan::NormalBaseline{..}=>Outcome::Ignored, // never reset accepted normal rows
   Scan::Remove{..}=>self.reject("Unsupported incremental removal; explicit normal rebuild required"),
   Scan::Batch{entries,..}=>{
    let bytes=entries.iter().try_fold(0usize,|n,e|n.checked_add(raw(&e.file.path).len())?.checked_add(e.name.len())?.checked_add(match &e.details.verification{EntryVerification::Failed(s)=>s.len(),_=>0})?.checked_add(std::mem::size_of::<Entry>()));
    if entries.len()>self.budgets.batch_rows||bytes.is_none_or(|n|n>self.budgets.batch_bytes){return self.reject("Scan batch logical payload budget exceeded")}
    let s=self.stage.as_ref().unwrap();let rows=s.rows.checked_add(entries.len());let total=s.bytes.checked_add(bytes.unwrap());
    if rows.is_none_or(|n|self.budgets.generation_rows.is_some_and(|limit|n>limit))||total.is_none_or(|n|self.budgets.generation_bytes.is_some_and(|limit|n>limit)){return self.reject("Scan generation observation budget exceeded")}
    let mut inputs=Vec::new();
    for e in entries {
     if self.exclusions.excludes(&e.file.path,self.root.file.id.volume,e.is_dir){continue}
     if e.file.id.volume!=self.root.file.id.volume{return self.reject("Snapshot input volume mismatch")}
     let components=match relative_parts(&self.root.file.path,&e.file.path){Ok(p)=>p,Err(e)=>return self.reject(&e.message)};
     inputs.push(core::SnapshotEntry{components,display_name:e.name.clone(),file_id:object_id(e.file.id.object),metadata:metadata(&e),verification:verification(&e.details.verification)});
    }
    inputs.sort_by_key(|e|e.components.len());
    for chunk in inputs.chunks(128){
     if self.cancelled(){return self.cancel_current()}
     let cap=match self.store.append_generation(&self.stage.as_ref().unwrap().cap,chunk){Ok(c)=>c,Err(e)=>return self.storage_failure(e)};
     self.stage.as_mut().unwrap().cap=cap;
    }
    let s=self.stage.as_mut().unwrap();s.rows=rows.unwrap();s.bytes=total.unwrap();Outcome::Staged
   },
   Scan::End{state,issues,..}=>{

    let terminal=match state{LoadState::Complete=>Terminal::Complete,LoadState::Empty=>Terminal::Empty,LoadState::Cancelled=>Terminal::Cancelled,LoadState::Partial(s)=>Terminal::Partial(s),LoadState::Failed(s)=>return self.reject(&s),_=>return self.reject("Nonterminal state in Scan::End")};
    if matches!(&terminal,Terminal::Complete|Terminal::Empty)&&issues==0{
     if let Err(e)={
   #[cfg(test)] let _diagnostic=crate::compact_runtime_router::diagnostics::span("store-check");
   self.store.check()
  }{return self.storage_failure(e)}
     #[cfg(test)] if let Some(h)=self.before_publish.take(){h()}
     // Runtime continuity/cache admission also covers Complete/Empty, not
     // merely the new Observed terminal; default isolated tests use true.
     if self.cancelled()||!ready(){return self.cancel_current()}
    }
    self.finish(terminal,issues)
   }
  }
 }
 /// Complete remains preferred. Otherwise only a sealed current observation is
 /// queryable; total is the observed set's matches, never whole-root coverage.
 pub(super) fn query_available_cancellable(&mut self,request:&QueryRequest,cancel:core::sorted_query::Cancellation)->Result<CandidatePage,PushedQueryFailure>{
 let grant_checked_result=(||{
  if let Some(token)=self.token(){return self.query_pushed_cancellable(&token,request,cancel)}
  if self.closed{return Err(PushedQueryFailure::Failure(match &self.state{LoadState::Failed(m)=>m.clone(),_=>"Durable publisher stopped".into()}))}
  if cancel(){return Err(PushedQueryFailure::Cancelled)}
  self.verify().map_err(PushedQueryFailure::Failure)?;
  let token=match self.store.observed_token(self.id){Ok(t)=>t,Err(e)=>return Err(self.pushed_query_failure(e))};
  let Some(token)=token else{return Ok(CandidatePage{total:0,ids:vec![],entries:vec![]})};
  if token.logical_id()!=self.id{return Err(PushedQueryFailure::Failure("Foreign observation token".into()))}
  let mut plan=crate::compact_contract_adapter::pushed_plan(request,&self.root.file.path,self.root.file.id.volume).map_err(PushedQueryFailure::Failure)?;
  plan.cancellation=Some(cancel);
  let page=match self.store.observed_sorted(&token,plan){Ok(p)=>p,Err(e)=>return Err(self.pushed_query_failure(e))};
  let ids=page.entries.iter().map(|e|e.location).collect();
  let entries=page.entries.into_iter().map(|e|project_entry(e,self.root.file.id.volume)).collect::<Result<Vec<_>,_>>().map_err(PushedQueryFailure::Failure)?;
  Ok(CandidatePage{total:page.total,ids,entries})
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 pub(super) fn query_pushed(&mut self,token:&PublishedToken,request:&QueryRequest)->Result<CandidatePage,String>{
 let grant_checked_result=(||{
  self.query_pushed_with_cancel(token,request,None).map_err(error)
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 pub(super) fn query_pushed_cancellable(&mut self,token:&PublishedToken,request:&QueryRequest,cancel:core::sorted_query::Cancellation)->Result<CandidatePage,PushedQueryFailure>{
 let grant_checked_result=(||{
  self.query_pushed_with_cancel(token,request,Some(cancel))
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 fn pushed_query_failure(&mut self,e:Failure)->PushedQueryFailure{
 self.revoke_display_grant();

  let terminal=self.store.stopped()||matches!(&e,Failure::Core(core) if core.must_close());
  if terminal{
   // Pure in-memory revocation. Never use storage_failure/reject here: those
   // may finish a recoverable generation, which is forbidden after stop/Unknown.
   let message=e.to_string();self.closed=true;
   if let Some(stage)=self.stage.take(){stage.cancel.cancel()}
   if !matches!(self.state,LoadState::Failed(_)){self.state=LoadState::Failed(message.clone())}
   return PushedQueryFailure::Failure(message)
  }
  match e{Failure::Core(core) if core.is_cancelled()&&!core.must_close()=>PushedQueryFailure::Cancelled,
   other=>PushedQueryFailure::Failure(other.to_string())}
 }
 fn query_pushed_with_cancel(&mut self,token:&PublishedToken,request:&QueryRequest,cancel:Option<core::sorted_query::Cancellation>)->Result<CandidatePage,PushedQueryFailure>{
 let grant_checked_result=(||{
  if self.closed{return Err(PushedQueryFailure::Failure(match &self.state{LoadState::Failed(message)=>message.clone(),_=>"Durable publisher stopped; no further reads".into()}))}
  if token.logical_id!=self.id{return Err(PushedQueryFailure::Failure("Foreign logical root token".into()))}
  if cancel.as_ref().is_some_and(|c|c()){return Err(PushedQueryFailure::Cancelled)}
  self.verify().map_err(PushedQueryFailure::Failure)?;
  let mut plan=crate::compact_contract_adapter::pushed_plan(request,&self.root.file.path,self.root.file.id.volume).map_err(PushedQueryFailure::Failure)?;plan.cancellation=cancel;
  let page=match self.store.published_sorted(token,plan){Ok(page)=>page,Err(e)=>return Err(self.pushed_query_failure(e))};
  let ids=page.entries.iter().map(|e|e.location).collect();
  let entries=page.entries.into_iter().map(|e|project_entry(e,self.root.file.id.volume)).collect::<Result<Vec<_>,_>>().map_err(PushedQueryFailure::Failure)?;
  Ok(CandidatePage{total:page.total,ids,entries})
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
 pub(super) fn query(&mut self,token:&PublishedToken,request:&QueryRequest,limits:Limits)->Result<CandidatePage,String>{
 let grant_checked_result=(||{
  if self.closed{return Err("Durable publisher stopped; no further reads".into())}
  // Namespace registration bound this logical ID to the captured root at construction.
  // Reject foreign capabilities BEFORE any foreign generation is read/projected.
  if token.logical_id!=self.id{return Err("Foreign logical root token".into())}
  self.verify()?;
  if self.store.durable_state(self.id).map_err(error)?.published.as_ref()!=Some(token){return Err("Publication token is not current for this logical root".into())}
  let _=evaluate(&[],&[],request)?;
  if limits.rows==0||limits.logical_bytes==0{return Err("Nonzero snapshot budgets required".into())}
  let mut rows=Vec::new();let mut bytes=0usize;let mut after=0;
  loop {
   let page=self.store.published_page(token,after,128).map_err(error)?;
   if page.token!=token.token{return Err("Mixed compact page token".into())}
   for e in page.entries {
    if rows.len()==limits.rows{return Err("Snapshot row budget exceeded".into())}
    let id=e.location;let entry=project_entry(e,self.root.file.id.volume)?;
    bytes=bytes.checked_add(raw(&entry.file.path).len()+raw(&self.root.file.path).len()+entry.name.len()+match &entry.details.verification{EntryVerification::Failed(s)=>s.len(),_=>0}+std::mem::size_of::<CandidateRow>()).ok_or("Snapshot bytes overflow")?;
    if bytes>limits.logical_bytes{return Err("Snapshot payload budget exceeded".into())}
    rows.push(CandidateRow{id,entry,root:self.root.file.path.clone(),epoch:token.token.epoch,refresh:0});
   }
   if page.done{break}if page.after_id<=after{return Err("Nonadvancing compact page".into())}after=page.after_id;
  }
  if self.store.durable_state(self.id).map_err(error)?.published.as_ref()!=Some(token){return Err("Publication changed during complete read".into())}
  evaluate(&rows,&[(self.root.file.path.clone(),token.token.epoch)],request)
 
 })();
 if grant_checked_result.is_err(){self.revoke_display_grant();}
 grant_checked_result
}
}
#[cfg(test)]
#[path="compact_durable_publisher_tests.rs"]
mod tests;

#[path="compact_session_resolver.rs"] mod session_resolver;
pub(super) use session_resolver::{QueryToken,ResolvedMembers,SelectedMembers,Member,LiveSelection};

#[cfg(feature="experimental-compact-shadow")]
#[path="compact_generation_shadow.rs"] mod generation_shadow;

#[cfg(feature="experimental-compact-hot-display")]
#[path="compact_generation_grant.rs"] pub(crate) mod generation_grant;
impl Publisher { pub(crate) fn revoke_display_grant(&self){ #[cfg(feature="experimental-compact-hot-display")] self.grant.revoke(); } }
