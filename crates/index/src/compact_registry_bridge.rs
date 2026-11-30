//! Experimental bridge: short profile I/O scopes, inert registry identity while running.
//! The actor must observe cancellation and release_dirty before read-pause ACK.
//! This adapter does not route desktop startup or run a scan/publisher by itself.
use crate::compact_persistent_store::{OwnedStore,RecoveryReceipt};
use crate::read_scope::{ReadScope,ReadBinding};
use fm_settings::{Store,compact_registry::{Binding,Registry,SourceStamp}};
use fm_contracts::{Cancel,ReadInterlock,ReadGuard};
use std::{ffi::OsStr,sync::Arc};
pub use crate::capacity_runtime::compact::{Limits,Capacity};
#[path="compact_registry_budget.rs"]pub(super) mod budget;
pub use budget::RebuildPolicy;

type Result<T>=std::result::Result<T,String>;
#[derive(Clone,Copy,PartialEq,Eq,Default)]
pub enum Decision{#[default]RecoverOnly,ExplicitRebuild}
/// Field order is intentional: OwnedStore closes ALL handles before ReadGuard
/// can release an operation's ACK. No Registry/ReceiptCapture/profile pin escapes.
pub struct Session{store:OwnedStore,storage_guard:ReadGuard,source_guard:ReadGuard,binding:Binding,revision:u64,name:String,source:SourceStamp,rebuild_reason:Option<String>}

/// A bounded settings transaction only. Never wrap inventory, SQLite open/close,
/// or scan work in this profile lease. Returned values must be handle-free.
pub(super) fn registry_io<T>(settings:&mut Store,binding:&Binding,interlock:&Arc<ReadInterlock>,cancel:&Cancel,
 operation:impl FnOnce(&mut Registry<'_>)->Result<T>)->Result<T>{
 if cancel.is_cancelled(){return Err("profile I/O cancelled before admission".into())}
 profile_disjoint(&binding.profile,&binding.namespace)?;
 let guard=interlock.enter(&binding.profile.path,true,cancel)?;
 if guard.cancel.is_cancelled(){return Err("profile I/O cancelled before opening handles".into())}
 let scope=ReadScope::from_binding(ReadBinding::Private{version:1,roots:vec![binding.profile.clone()]})?;
 let lease=scope.compact_registry_profile_lease(&binding.profile)?;
 lease.verify(&binding.profile).map_err(|e|e.to_string())?;
 let mut registry=settings.compact_registry(binding.clone())?;
 if guard.cancel.is_cancelled(){return Err("profile I/O paused/cancelled".into())}
 operation(&mut registry)
 // Reverse local drop order: registry, complete lease, root scope, then guard.
}
// Write-compatible profile pins cannot override another source/namespace
// reader's share-READ pin. Refuse overlapping layouts before any registry I/O.
fn profile_disjoint(profile:&fm_contracts::LocatedFile,other:&fm_contracts::LocatedFile)->Result<()>{
 crate::read_scope::path_shape(&profile.path)?;crate::read_scope::path_shape(&other.path)?;
 let a=fm_contracts::path_key(&profile.path);let b=fm_contracts::path_key(&other.path);
 if profile.id==other.id||a==b||a.starts_with(&(b.clone()+"005c"))||b.starts_with(&(a+"005c")){
  return Err("Registry profile must be disjoint from source and namespace".into());
 }Ok(())
}
/// A containing source requires stable exclusions for every app-owned output.
pub(super) fn validate_registry_layout(binding:&Binding,source:&fm_contracts::LocatedFile,exclusions:&crate::exclusions::Snapshot)->Result<()>{
 profile_disjoint(&binding.profile,&binding.namespace)?;
 crate::read_scope::source_path_shape(&source.path)?;
 let compiled=crate::exclusions::Compiled::new(exclusions.clone())?;
 let under=|path:&std::path::Path,base:&std::path::Path| {
  let a=fm_contracts::path_key(path);let b=fm_contracts::path_key(base);
  a==b||a.starts_with(&(b+"005c"))
 };
 for output in [&binding.profile,&binding.namespace] {
  if source.id==output.id||under(&source.path,&output.path){
   return Err("Index source must not equal or be inside its own output".into())
  }
  if under(&output.path,&source.path) {
   let covered=compiled.snapshot.rules.iter().any(|rule| {
    if rule.volume.is_some_and(|volume|volume!=source.id.volume){return false}
    match &rule.kind {
     crate::exclusions::Kind::Directory{path}=>under(&output.path,path),
     _=>false,
    }
   });
   if !covered{return Err("Containing source requires Directory exclusion for each app-owned output".into())}
  }
 }
 if compiled.excludes(&source.path,source.id.volume,true){return Err("Index source is entirely excluded".into())}
 Ok(())
}
impl Session{
 /// ExplicitRebuild must be an actual explicit rebuild decision, not every startup.
 /// RecoverOnly never replaces dirty/Failed/Interrupted or missing evidence.
 pub fn start(settings:&mut Store,binding:Binding,interlock:&Arc<ReadInterlock>,cancel:&Cancel,
 decision:Decision,limits:Limits,new_name:String,policy:RebuildPolicy,
 source_authority:ReadBinding,source_root:fm_contracts::LocatedFile,exclusions:crate::exclusions::Snapshot)->Result<Self>{
  if cancel.is_cancelled(){return Err("startup cancelled before admission".into())}
  validate_registry_layout(&binding,&source_root,&exclusions)?;
  // The stamp is generated from current no-follow source authority and the
  // actual normalized exclusion rules, never supplied as opaque caller bytes.
  if !matches!(&source_authority,ReadBinding::Ordinary){return Err("original Ordinary source authority required; restricted bindings are not upgraded".into())}
  let source_guard=interlock.enter(&source_root.path,true,cancel)?;
  // Admission precedes every source pin; no caller-owned scope can escape it.
  let source_scope=ReadScope::compact_source(source_root.path.clone())?;
  let source_lease=source_scope.authorize(&source_root.path)?;
  let actual=source_lease.inspect(&source_root.path).map_err(|e|e.to_string())?;
  if actual.file!=source_root||!actual.is_dir||actual.is_link||actual.details.attributes.unwrap_or(0)&0x400!=0{return Err("current source identity/path/type mismatch".into())}
  let compiled=crate::exclusions::Compiled::new(exclusions)?;
  let bytes=serde_json::to_vec(&compiled.snapshot).map_err(|e|e.to_string())?;
  let source=SourceStamp::new(source_root,bytes)?;
  if source_guard.cancel.is_cancelled(){return Err("source paused before registry admission".into())}
  let namespace=binding.namespace.clone();
  let storage_guard=interlock.enter(&namespace.path,true,&source_guard.cancel)?;
  if storage_guard.cancel.is_cancelled(){return Err("storage admission cancelled".into())}
  let scope=ReadScope::from_binding(ReadBinding::Private{version:1,roots:vec![namespace.clone()]})?;
  let (old_name,receipt,mut revision,registered)=registry_io(settings,&binding,interlock,&storage_guard.cancel,|r|{
   let name=r.active_name().map(str::to_owned);
   // Mismatch is read-only. Explicit rebuild never retrieves/opens old clean DB.
   let receipt=if decision==Decision::RecoverOnly {
    r.active_source_matches(&source)?;
    r.mark_dirty(&source)?
   }else{None}; // New reservation below atomically retires any previous Active.
   Ok((name,receipt,r.revision(),r.registered_children()))
  })?;
  let mut reason=None;
  if let Some(bytes)=receipt{
   let result=(||->Result<OwnedStore>{
    let r:RecoveryReceipt=serde_json::from_slice(&bytes).map_err(|e|e.to_string())?;
    r.clean_registry_binding(&namespace,old_name.as_deref().ok_or("clean entry missing child")?).map_err(|e|e.to_string())?;
    let known=registered.iter().find(|c|Some(c.name.as_str())==old_name.as_deref())
     .and_then(|c|c.identity.as_ref()).ok_or("clean child lacks creation identity")?;
    if r.registered_cache()!=known{return Err("clean creation identity mismatch".into())}
    if storage_guard.cancel.is_cancelled(){return Err("startup cancelled".into())}
    OwnedStore::recover(r,limits).map_err(|e|e.to_string())
   })();
   match result{
    Ok(store)=>return Ok(Self{store,storage_guard,source_guard,binding,revision,name:old_name.unwrap(),source,rebuild_reason:None}),
    Err(e)=>reason=Some(format!("previous clean index refused and retained: {e}")),
   }
  }
  if decision!=Decision::ExplicitRebuild{
   return Err(format!("NeedExplicitRebuild: {}; previous data and terminal state retained",reason.as_deref().unwrap_or("dirty/missing registration")))
  }
  if storage_guard.cancel.is_cancelled(){return Err("startup cancelled before rebuild".into())}
  let _budget=budget::measure(&scope,&namespace,&registered,policy,&storage_guard.cancel)?;
  // Reopen only the trusted settings transaction, not the old database. A
  // revision change refuses this attempt instead of re-reading/retrying intent.
  revision=registry_io(settings,&binding,interlock,&storage_guard.cancel,|r|{
   if r.revision()!=revision{return Err("registry revision changed before reservation".into())}
   r.reserve_new(new_name.clone(),source.clone())?;Ok(r.revision())
  })?;
  if storage_guard.cancel.is_cancelled(){return Err("cancelled after reservation; left dirty".into())}
  let store=OwnedStore::create(&namespace.path,OsStr::new(&new_name),limits).map_err(|e|e.to_string())?;
  let created=scope.inspect(store.path()).map_err(|e|e.to_string())?.file;
  revision=registry_io(settings,&binding,interlock,&storage_guard.cancel,|r|{
   if r.revision()!=revision||r.active_name()!=Some(new_name.as_str()){return Err("registry revision changed after create; retained dirty".into())}
   r.confirm_created(created)?;Ok(r.revision())
  })?;
  Ok(Self{store,storage_guard,source_guard,binding,revision,name:new_name,source,
   rebuild_reason:Some(reason.unwrap_or("explicit rebuild; previous files and terminal diagnostics retained".into()))})
 }
 pub fn rebuild_reason(&self)->Option<&str>{self.rebuild_reason.as_deref()}
 pub fn is_cancelled(&self)->bool{self.storage_guard.cancel.is_cancelled()||self.source_guard.cancel.is_cancelled()}
 /// Pause release: no profile reads, no new guard, no clean publication. Dropping
 /// OwnedStore can synchronously close SQLite; ACK cannot precede that close.
 pub fn release_dirty(self){drop(self)}
 pub fn clean_close(self,settings:&mut Store,interlock:&Arc<ReadInterlock>,cancel:&Cancel)->Result<()>{
  let Self{store,storage_guard,source_guard,binding,revision,name,source,..}=self;
  let _source_guard=source_guard; // Handle-free admission survives native close/publication.
  let receipt=store.close_with_receipt().map_err(|e|e.to_string())?;
  if storage_guard.cancel.is_cancelled()||cancel.is_cancelled(){return Err("cancelled close; registry remains dirty".into())}
  receipt.clean_registry_binding(&binding.namespace,&name).map_err(|e|e.to_string())?;
  let bytes=serde_json::to_vec(&receipt).map_err(|e|e.to_string())?;
  // Storage handles are closed, but keep admission through clean publication.
  // profile enter refuses immediately when paused; it never waits on a second
  // guard while a mutation is waiting for this storage guard.
  registry_io(settings,&binding,interlock,&storage_guard.cancel,|r|{
   if cancel.is_cancelled()||storage_guard.cancel.is_cancelled(){return Err("cancelled publication; registry remains dirty".into())}
   r.publish_clean(revision,&name,&source,bytes)
  })
 }
}
#[cfg(test)]
#[path="compact_registry_bridge_tests.rs"]mod tests;
