//! Source-side nonblocking settings handoff. No profile Store or profile pins.
//! poll may perform bounded local inventory/native storage work, but never waits
//! for the settings owner. A retired reply never reconstitutes source authority.
use super::{RegistryClient,RegistrySession,Pending,Operation,Response};
use crate::{compact_persistent_store::{OwnedStore,RecoveryReceipt},
 compact_registry_bridge::{Decision,RebuildPolicy,budget::{self,BudgetProof}},
 capacity_runtime::compact::Limits,read_scope::{ReadBinding,ReadScope,ReadLease}};
use fm_contracts::{Cancel,ReadGuard,ReadInterlock,LocatedFile};
use fm_settings::compact_registry::{Binding,SourceStamp};
use std::{ffi::OsStr,sync::Arc};
type Result<T>=std::result::Result<T,String>;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum State{LiveResuming,Probing,Recovering,Reserving,Confirming,Ready,Transferred,Closing,Closed,Cancelled,Failed}
/// Store and all filesystem proof objects close BEFORE read-pause admission is
/// released. Settings requests/replies contain inert values only.
pub struct Source{
 store:Option<OwnedStore>,budget:Option<BudgetProof>,scope:Option<ReadScope>,source_lease:Option<ReadLease>,source_scope:Option<ReadScope>,
 storage_guard:Option<ReadGuard>,source_guard:Option<ReadGuard>,
 registry:Option<RegistrySession>,pending:Option<Pending>,cancel:Cancel,source:SourceStamp,recover_identity:Option<LocatedFile>,recover_name:Option<String>,
 interlock:Arc<ReadInterlock>,binding:Binding,decision:Decision,limits:Limits,rebuild:RebuildPolicy,
 name:String,revision:u64,state:State,error:Option<String>,resume_receipt:Option<RecoveryReceipt>,
}
impl Source{
 pub fn start(client:&RegistryClient,binding:Binding,interlock:&Arc<ReadInterlock>,parent:&Cancel,
  decision:Decision,limits:Limits,new_name:String,rebuild:RebuildPolicy,
  authority:ReadBinding,root:LocatedFile,exclusions:crate::exclusions::Snapshot)->Result<Self>{
  if parent.is_cancelled(){return Err("source start cancelled".into())}
  crate::compact_registry_bridge::validate_registry_layout(&binding,&root,&exclusions)?;
  if !matches!(authority,ReadBinding::Ordinary){return Err("original Ordinary source authority required".into())}
  let cancel=parent.child();let source_guard=interlock.enter(&root.path,true,&cancel)?;
  let source_scope=ReadScope::compact_source(root.path.clone())?;
  let lease=source_scope.authorize(&root.path)?;let actual=lease.inspect(&root.path).map_err(|e|e.to_string())?;
  if actual.file!=root||!actual.is_dir||actual.is_link||actual.details.attributes.unwrap_or(0)&0x400!=0{return Err("source identity/path/type mismatch".into())}
  let compiled=crate::exclusions::Compiled::new(exclusions)?;
  let source=SourceStamp::new(root,serde_json::to_vec(&compiled.snapshot).map_err(|e|e.to_string())?)?;
  let storage_guard=interlock.enter(&binding.namespace.path,true,&source_guard.cancel)?;
  let scope=ReadScope::from_binding(ReadBinding::Private{version:1,roots:vec![binding.namespace.clone()]})?;
  if storage_guard.cancel.is_cancelled(){return Err("source/storage admission cancelled".into())}
  let mut registry=client.session(binding.clone(),source.clone(),storage_guard.cancel.clone())?;
  let pending=registry.request(Operation::Probe)?;
  // Preserve full source identity/name chain across asynchronous admission.
  // Ready drops these initialization pins; a later actor owns its own scope.
  Ok(Self{store:None,budget:None,scope:Some(scope),source_lease:Some(lease),source_scope:Some(source_scope),storage_guard:Some(storage_guard),source_guard:Some(source_guard),
   registry:Some(registry),pending:Some(pending),cancel,source,recover_identity:None,recover_name:None,interlock:interlock.clone(),binding,decision,limits,rebuild,name:new_name,revision:0,state:State::Probing,error:None,resume_receipt:None})
 }
 pub fn state(&self)->State{self.state}
 fn cancelled(&self)->bool{self.cancel.is_cancelled()||self.storage_guard.as_ref().is_some_and(|g|g.cancel.is_cancelled())||self.source_guard.as_ref().is_some_and(|g|g.cancel.is_cancelled())}
 fn release(&mut self){
  if let Some(registry)=self.registry.take(){registry.cancel();}self.pending.take();self.store.take();self.budget.take();self.scope.take();self.source_lease.take();self.source_scope.take();
  self.storage_guard.take();self.source_guard.take();
 }
 pub fn cancel(&mut self){if self.state==State::Transferred{return}self.cancel.cancel();self.release();self.state=State::Cancelled;}
 fn fail(&mut self,error:String)->String{self.release();self.state=State::Failed;self.error=Some(error.clone());error}
 fn send(&mut self,op:Operation,state:State)->Result<()>{
  if self.cancelled(){return Err("source/storage paused before settings request".into())}
  self.pending=Some(self.registry.as_mut().ok_or("registry ownership transferred")?.request(op)?);self.state=state;Ok(())
 }
 /// Every call consumes at most one reply. Pending and all terminal states are
 /// immediately observable; no recv(), sleep(), settings join or retry occurs.
 pub fn poll(&mut self)->Result<State>{
  if matches!(self.state,State::Transferred|State::Closed|State::Cancelled){return Ok(self.state)}
  if self.state==State::Failed{return Err(self.error.clone().unwrap_or_else(||"source failed".into()))}
  if self.cancelled(){self.cancel();return Ok(State::Cancelled)}
  if self.state==State::Ready{return Ok(State::Ready)}
  let result=self.advance();match result{Ok(())=>Ok(self.state),Err(e)=>Err(self.fail(e))}
 }
 fn advance(&mut self)->Result<()>{
  let Some(reply)=self.pending.as_mut().ok_or("missing settings request")?.poll()? else{return Ok(())};
  self.pending.take();
  if self.cancelled(){self.cancel();return Ok(())}
  match (self.state,reply){
   (State::Probing,Response::Inventory{revision,active,registered})=>{
    self.revision=revision;
    if self.decision==Decision::RecoverOnly{
     let name=active.ok_or("NeedExplicitRebuild: no active child")?;
     self.recover_identity=Some(registered.iter().find(|c|c.name==name).and_then(|c|c.identity.clone()).ok_or("NeedExplicitRebuild: active child identity missing")?);
     self.recover_name=Some(name);self.send(Operation::Recover{revision},State::Recovering)?;
    }
    else{
     self.budget=Some(budget::measure(self.scope.as_ref().ok_or("namespace scope released")?,&self.binding.namespace,&registered,self.rebuild,
      &self.storage_guard.as_ref().ok_or("storage admission released")?.cancel)?);
     self.send(Operation::Reserve{revision,name:self.name.clone()},State::Reserving)?;
    }
   },
   (State::Recovering,Response::Recovery{revision,name,receipt})=>{
    if self.recover_name.as_deref()!=Some(name.as_str()){return Err("recovery child changed".into())}
    let receipt:RecoveryReceipt=serde_json::from_slice(&receipt).map_err(|e|e.to_string())?;
    receipt.clean_registry_binding(&self.binding.namespace,&name).map_err(|e|e.to_string())?;
    if Some(receipt.registered_cache())!=self.recover_identity.as_ref(){return Err("recovery creation identity mismatch".into())}
    self.store=Some(OwnedStore::recover(receipt,self.limits).map_err(|e|e.to_string())?);
    if self.cancelled(){self.cancel();return Ok(())}
    self.name=name;self.revision=revision;self.scope.take();self.source_lease.take();self.source_scope.take();self.state=State::Ready;
   },
   (State::Reserving,Response::Reserved{revision,name})=>{
    if name!=self.name{return Err("reservation child changed".into())}
    self.revision=revision;
    self.store=Some(OwnedStore::create(&self.binding.namespace.path,OsStr::new(&name),self.limits).map_err(|e|e.to_string())?);
    let identity=self.scope.as_ref().ok_or("namespace scope released")?.inspect(self.store.as_ref().unwrap().path()).map_err(|e|e.to_string())?.file;
    self.budget.take();
    self.send(Operation::Confirm{revision,name,identity},State::Confirming)?;
   },
   (State::Confirming,Response::Confirmed{revision,name})=>{
    if name!=self.name{return Err("confirmed child changed".into())}
    self.revision=revision;self.scope.take();self.source_lease.take();self.source_scope.take();self.state=State::Ready;
   },
   (State::LiveResuming,Response::LiveResumed{revision,name})=>{
    if name!=self.name||self.revision.checked_add(1)!=Some(revision){return Err("live registry response identity/revision mismatch".into())}
    let receipt=self.resume_receipt.take().ok_or("live close receipt absent")?;
    receipt.clean_registry_binding(&self.binding.namespace,&name).map_err(|e|e.to_string())?;
    if Some(receipt.registered_cache())!=self.recover_identity.as_ref(){return Err("live cache identity changed".into())}
    if self.cancelled(){self.cancel();return Ok(())}
    self.store=Some(OwnedStore::recover(receipt,self.limits).map_err(|e|e.to_string())?);
    if self.cancelled(){self.cancel();return Ok(())}
    self.revision=revision;self.scope.take();self.source_lease.take();self.source_scope.take();self.state=State::Ready;
   },
   (State::Closing,Response::Cleaned{revision,name})=>{
    if name!=self.name{return Err("clean child changed".into())}
    self.revision=revision;self.release();self.state=State::Closed;
   },
   _=>return Err("unexpected settings reply for source phase".into()),
  }
  Ok(())
 }
 /// No Store escapes this wrapper. Future actor integration must separately
 /// bind its source scope/publisher; successful storage open is not Complete.
 pub fn identity(&mut self)->Result<[u8;16]>{
  if self.cancelled(){self.cancel();return Err("source/storage paused".into())}
  if self.state!=State::Ready{return Err("confirmed ready source required".into())}
  let result=self.store.as_mut().ok_or("store absent")?.identity().map_err(|e|e.to_string());
  result.map_err(|e|self.fail(e))
 }
 /// Inert path of the confirmed/recovered Store, not filesystem authority.
 /// Admission and exact path matching remain mandatory at actor handoff.
 pub fn ready_cache_path(&self)->Result<std::path::PathBuf>{
  if self.state!=State::Ready{return Err("confirmed Ready source required for cache path".into())}
  if self.cancelled(){return Err("cancelled source has no ready cache path".into())}
  Ok(self.store.as_ref().ok_or("store absent")?.path().to_path_buf())
 }
 /// Once-only crate-internal ownership handoff. The emptied Source becomes
 /// inert: drop/cancel/late polls cannot cancel or recreate the new owner.
 pub(crate) fn take_ready(&mut self)->Result<OwnedParts>{
  if self.state!=State::Ready{return Err("confirmed Ready source required for transfer".into())}
  if self.cancelled(){self.cancel();return Err("cancelled source cannot transfer".into())}
  if self.pending.is_some()||self.budget.is_some()||self.scope.is_some()||self.source_lease.is_some()||self.source_scope.is_some()
   ||self.store.is_none()||self.registry.is_none()||self.storage_guard.is_none()||self.source_guard.is_none(){return Err("incomplete Ready ownership".into())}
  let store_identity=self.store.as_mut().unwrap().identity().map_err(|e|e.to_string())?;
  let store=self.store.take().unwrap();
  let lifetime=RegisteredLifetime{limits:self.limits,rebuild:self.rebuild,store_identity,registry:self.registry.take(),storage_guard:self.storage_guard.take(),source_guard:self.source_guard.take(),
   cancel:self.cancel.clone(),interlock:self.interlock.clone(),binding:self.binding.clone(),source:self.source.clone(),name:self.name.clone(),revision:self.revision};
  self.state=State::Transferred;Ok(OwnedParts{store,lifetime})
 }
 pub fn begin_clean(&mut self)->Result<()>{
  if self.cancelled(){self.cancel();return Err("cancelled close remains dirty".into())}
  if self.state!=State::Ready{return Err("confirmed ready source required before clean close".into())}
  let result=(||{
   let receipt=self.store.take().ok_or("store absent")?.close_with_receipt().map_err(|e|e.to_string())?;
   receipt.clean_registry_binding(&self.binding.namespace,&self.name).map_err(|e|e.to_string())?;
   let receipt=serde_json::to_vec(&receipt).map_err(|e|e.to_string())?;
   self.send(Operation::Clean{revision:self.revision,name:self.name.clone(),receipt},State::Closing)
  })();result.map_err(|e|self.fail(e))
 }
}
impl Drop for Source{fn drop(&mut self){self.release();}}

/// Router must install Publisher before lifetime in its owning struct, so
/// implicit drop closes SQLite before either read-pause guard is released.
/// No public Store getter and no Clone: destructuring is internal integration.
pub(crate) struct OwnedParts{pub(crate) store:OwnedStore,pub(crate) lifetime:RegisteredLifetime}
pub(crate) struct RegisteredLifetime{
 registry:Option<RegistrySession>,limits:Limits,rebuild:RebuildPolicy,store_identity:[u8;16],storage_guard:Option<ReadGuard>,source_guard:Option<ReadGuard>,
 cancel:Cancel,interlock:Arc<ReadInterlock>,binding:Binding,source:SourceStamp,name:String,revision:u64,
}
impl RegisteredLifetime{
 pub(crate) fn validate_handoff(&self,root:&LocatedFile,policy:&[u8],interlock:&Arc<ReadInterlock>)->Result<()>{
  if self.is_cancelled(){return Err("registered lifetime cancelled".into())}
  if !Arc::ptr_eq(&self.interlock,interlock){return Err("registered handoff interlock differs".into())}
  let source=SourceStamp::new(root.clone(),policy.to_vec())?;
  if source!=self.source{return Err("registered handoff source/policy differs".into())}Ok(())
 }

 pub(crate) fn is_cancelled(&self)->bool{self.cancel.is_cancelled()||self.storage_guard.as_ref().is_none_or(|g|g.cancel.is_cancelled())||self.source_guard.as_ref().is_none_or(|g|g.cancel.is_cancelled())}
 /// Stable parent: operation-pause cancels only child guards, not this token.
 pub(crate) fn stable_cancel(&self)->Cancel{self.cancel.clone()}
 pub(crate) fn operation_paused(&self)->bool{!self.cancel.is_cancelled()&&(self.source_guard.as_ref().is_some_and(|g|g.cancel.is_cancelled())||self.storage_guard.as_ref().is_some_and(|g|g.cancel.is_cancelled()))}
 pub(crate) fn cancellation(&self)->Cancel{self.storage_guard.as_ref().expect("live transferred guard").cancel.clone()}
 pub(crate) fn cancel(&self){self.cancel.cancel();if let Some(r)=&self.registry{r.cancel();}}
 pub(crate) fn release_dirty(self,store:OwnedStore){self.cancel();drop(store);drop(self);}
 /// Caller has already stopped/joined scanning and extracted Publisher's Store.
 /// Unknown/stopped owners only drop; they never checkpoint or publish Clean.
 pub(crate) fn close_clean(mut self,store:OwnedStore)->Result<CleanPending>{
  if self.is_cancelled()||store.stopped(){self.cancel();drop(store);return Err("cancelled/stopped owner remains dirty".into())}
  let receipt=store.close_with_receipt().map_err(|e|e.to_string())?;
  if self.is_cancelled(){return Err("pause during native close; retained dirty".into())}
  receipt.clean_registry_binding(&self.binding.namespace,&self.name).map_err(|e|e.to_string())?;
  let receipt=serde_json::to_vec(&receipt).map_err(|e|e.to_string())?;
  let pending=self.registry.as_mut().ok_or("registry lifetime consumed")?.request(Operation::Clean{revision:self.revision,name:self.name.clone(),receipt})?;
  Ok(CleanPending{pending:Some(pending),lifetime:Some(self),done:false})
 }
}
impl Drop for RegisteredLifetime{fn drop(&mut self){if let Some(r)=&self.registry{r.cancel();}self.storage_guard.take();self.source_guard.take();}}
/// Contains no native Store/pins. Drop or cancel never waits for settings.
pub(crate) struct CleanPending{pending:Option<Pending>,lifetime:Option<RegisteredLifetime>,done:bool}
impl CleanPending{
 pub(crate) fn is_cancelled(&self)->bool{self.lifetime.as_ref().is_none_or(RegisteredLifetime::is_cancelled)}
 pub(crate) fn cancel(&mut self){if let Some(l)=&self.lifetime{l.cancel()}self.pending.take();self.lifetime.take();self.done=true;}
 pub(crate) fn poll(&mut self)->Result<Option<()>>{
  if self.done{return Err("clean reply consumed/cancelled".into())}
  let result=(||{
   let lifetime=self.lifetime.as_ref().ok_or("clean lifetime absent")?;
   if lifetime.is_cancelled(){return Err("clean cancelled; late reply rejected".into())}
   let Some(response)=self.pending.as_mut().ok_or("clean pending absent")?.poll()? else{return Ok(None)};
   match response{Response::Cleaned{revision,name} if name==lifetime.name&&revision>lifetime.revision=>Ok(Some(())),_=>Err("unexpected clean response".into())}
  })();
  if result.is_err()||matches!(result,Ok(Some(()))){self.pending.take();self.lifetime.take();self.done=true;}
  result
 }
}
impl Drop for CleanPending{fn drop(&mut self){self.cancel()}}

#[cfg(test)]#[path="compact_handoff_source_tests.rs"]mod tests;

/// Private inert same-supervisor continuation. No native pins/guards/Store and no
/// Deserialize/Clone. A cold Dirty registration cannot construct this value.
pub(crate) struct ParkedRegistered{registry:RegistrySession,limits:Limits,rebuild:RebuildPolicy,interlock:Arc<ReadInterlock>,binding:Binding,source:SourceStamp,name:String,revision:u64,receipt:RecoveryReceipt}
impl RegisteredLifetime{
 /// Only after Publisher/OwnedStore actually closed successfully and issued its
 /// trusted receipt. It is valid for the old guards to be cancelled by Pause.
 /// Taking/dropping all guards here permits ACK without any settings round trip.
 pub(crate) fn park_after_close(mut self,receipt:RecoveryReceipt)->Result<ParkedRegistered>{
  if self.cancel.is_cancelled(){return Err("emergency-cancelled lifetime cannot park for resume".into())}
  receipt.clean_registry_binding(&self.binding.namespace,&self.name).map_err(|e|e.to_string())?;
  if receipt.store_identity()!=self.store_identity{return Err("live receipt Store identity changed".into())}
  let registry=self.registry.take().ok_or("registered lifetime already consumed")?;
  registry.cancel();self.storage_guard.take();self.source_guard.take();
  Ok(ParkedRegistered{registry,limits:self.limits,rebuild:self.rebuild,interlock:self.interlock.clone(),binding:self.binding.clone(),source:self.source.clone(),name:self.name.clone(),revision:self.revision,receipt})
 }
}
impl Source{
 pub(crate) fn resume_live(parked:ParkedRegistered,interlock:&Arc<ReadInterlock>,parent:&Cancel,limits:Limits,authority:ReadBinding,root:LocatedFile,exclusions:crate::exclusions::Snapshot)->Result<Self>{
  if limits!=parked.limits{return Err("live capacity policy changed; explicit new session required".into())}
  if parent.is_cancelled()||!Arc::ptr_eq(&parked.interlock,interlock){return Err("live parent/interlock changed or cancelled".into())}
  if !matches!(authority,ReadBinding::Ordinary){return Err("live resume requires fresh Ordinary source authority".into())}
  crate::compact_registry_bridge::validate_registry_layout(&parked.binding,&root,&exclusions)?;
  let cancel=parent.child();let source_guard=interlock.enter(&root.path,true,&cancel)?;
  let source_scope=ReadScope::compact_source(root.path.clone())?;let lease=source_scope.authorize(&root.path)?;let actual=lease.inspect(&root.path).map_err(|e|e.to_string())?;
  if actual.file!=root||!actual.is_dir||actual.is_link||actual.details.attributes.unwrap_or(0)&0x400!=0{return Err("live source identity/type changed".into())}
  let compiled=crate::exclusions::Compiled::new(exclusions)?;let source=SourceStamp::new(root,serde_json::to_vec(&compiled.snapshot).map_err(|e|e.to_string())?)?;
  if source!=parked.source{return Err("live source root/policy changed; explicit rebuild required".into())}
  let storage_guard=interlock.enter(&parked.binding.namespace.path,true,&source_guard.cancel)?;
  let scope=ReadScope::from_binding(ReadBinding::Private{version:1,roots:vec![parked.binding.namespace.clone()]})?;
  let namespace=scope.authorize(&parked.binding.namespace.path)?;namespace.verify(&parked.binding.namespace).map_err(|e|e.to_string())?;drop(namespace);
  parked.receipt.clean_registry_binding(&parked.binding.namespace,&parked.name).map_err(|e|e.to_string())?;
  if storage_guard.cancel.is_cancelled(){return Err("live storage admission cancelled".into())}
  let recover_identity=Some(parked.receipt.registered_cache().clone());let receipt=serde_json::to_vec(&parked.receipt).map_err(|e|e.to_string())?;
  let (registry,pending)=parked.registry.resume_live(parked.binding.clone(),source.clone(),storage_guard.cancel.clone(),parked.revision,parked.name.clone(),receipt)?;
  Ok(Self{store:None,budget:None,scope:Some(scope),source_lease:Some(lease),source_scope:Some(source_scope),storage_guard:Some(storage_guard),source_guard:Some(source_guard),registry:Some(registry),pending:Some(pending),cancel,source,recover_identity,recover_name:Some(parked.name.clone()),interlock:interlock.clone(),binding:parked.binding,decision:Decision::RecoverOnly,limits,rebuild:parked.rebuild,name:parked.name,revision:parked.revision,state:State::LiveResuming,error:None,resume_receipt:Some(parked.receipt)})
 }
}
