//! One explicit fresh-Create preference mutation. No default/global ranking changes.
use fm_application::compact_desktop_owner::PreferencePort;
use fm_settings::{Loaded,Snapshot};
use std::sync::mpsc::{SyncSender,TrySendError,TryRecvError};
pub(super) struct CreateDefault{expected:Snapshot,pending:Option<Snapshot>,done:bool}
impl CreateDefault{
 pub(super) fn new(fresh_create:bool,loaded:&Loaded)->Result<Option<Self>,String>{
  if !fresh_create{return Ok(None)}
  if !loaded.writable||loaded.snapshot.schema!=fm_settings::SCHEMA||loaded.snapshot.revision!=1{return Err("fresh compact Create requires writable freshly initialized settings".into())}
  let mut expected=loaded.snapshot.clone();expected.revision=expected.revision.checked_add(1).ok_or("settings revision exhausted")?;
  expected.preferences.search.set_smart_ranking_enabled(false)?;
  expected.preferences.validate()?;
  Ok(Some(Self{pending:Some(expected.clone()),expected,done:false}))
 }
 /// Uses the supervisor PreferencePort, whose upstream consumes Owner.try_receipt.
 /// A queued send is not a successful save; Loaded changes only after exact Ok.
 pub(super) fn poll(&mut self,tx:&SyncSender<Snapshot>,port:&PreferencePort,loaded:&mut Loaded)->Result<bool,String>{
  if self.done{return Ok(true)}
  if let Some(s)=self.pending.take(){match tx.try_send(s){Ok(())=>{},Err(TrySendError::Full(s))=>{self.pending=Some(s);return Ok(false)},Err(TrySendError::Disconnected(_))=>return Err("Create defaults preference sender disconnected".into())}}
  match port.try_recv(){
   Err(TryRecvError::Empty)=>Ok(false),Err(TryRecvError::Disconnected)=>Err("Create defaults receipt disconnected".into()),
   Ok((snapshot,result))=>{
    // Preserve the real first save error, not a fabricated identity mismatch.
    result?;
    if serde_json::to_vec(&snapshot).map_err(|e|e.to_string())?!=serde_json::to_vec(&self.expected).map_err(|e|e.to_string())?{return Err("Create defaults receipt does not match submitted snapshot".into())}
    loaded.snapshot=snapshot;self.done=true;Ok(true)
   }
  }
 }
}
#[cfg(test)]mod tests{
 use super::*;
 use fm_application::{compact_desktop_owner as owner,compact_runtime::{Config,Capacity,Limits,Decision,RebuildPolicy},ReadScope};
 use std::{path::PathBuf,time::{Duration,Instant}};
 fn spin(mut f:impl FnMut()->bool){let end=Instant::now()+Duration::from_secs(45);while !f(){assert!(Instant::now()<end,"fresh Create persistence deadline");std::thread::sleep(Duration::from_millis(2));}}
 #[test]fn create_default_real_single_owner_receipt_persists_false_before_loaded_ready(){
  let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture parent")).join(format!("s9-create-default-{}",std::process::id()));assert!(!base.exists());std::fs::create_dir(&base).unwrap();for name in ["source","profile","namespace","directory"]{std::fs::create_dir(base.join(name)).unwrap();}
  let(store,mut loaded)=fm_settings::Store::open(base.join("profile"),None).unwrap();assert!(store.fresh_initialization());let original=loaded.snapshot.clone();assert!(original.preferences.search.ranking.smart_enabled);
  assert!(CreateDefault::new(false,&loaded).unwrap().is_none());assert_eq!(serde_json::to_vec(&loaded.snapshot).unwrap(),serde_json::to_vec(&original).unwrap());
  let mut bootstrap=CreateDefault::new(true,&loaded).unwrap().unwrap();assert_eq!(serde_json::to_vec(&loaded.snapshot).unwrap(),serde_json::to_vec(&original).unwrap());
  let config=Config{root:fm_platform_windows::locate(&base.join("source")).unwrap(),binding:fm_settings::compact_registry::Binding{profile:fm_platform_windows::locate(&base.join("profile")).unwrap(),namespace:fm_platform_windows::locate(&base.join("namespace")).unwrap()},authority:ReadScope::ordinary().binding(),directory_cache:base.join("directory"),new_child:"store-00000000000000000000000000000001".into(),decision:Decision::ExplicitRebuild,limits:Limits{capacity:Capacity::Automatic,max_batch_bytes:1024*1024},rebuild:RebuildPolicy{max_children:3,max_retained_bytes:1024*1024*1024,build_reserve_bytes:64*1024*1024,free_floor_bytes:64*1024*1024},exclusions:Default::default(),native_notifications:false};
  let(h,port)=owner::start(store,Some(config)).unwrap_or_else(|e|panic!("{}",e.error));
  struct Emergency(owner::Handle);impl Drop for Emergency{fn drop(&mut self){self.0.emergency_cancel();}}let _cleanup=Emergency(h.clone());
  spin(||match h.status(){owner::Status::Ready=>true,owner::Status::Failed(e)=>panic!("{e}"),_=>false});
  let tx=h.preferences().unwrap().unwrap();spin(||bootstrap.poll(&tx,&port,&mut loaded).unwrap());assert!(!loaded.snapshot.preferences.search.ranking.smart_enabled);assert_eq!(loaded.snapshot.revision,original.revision+1);
  // Read only after the exact successful receipt, never poll settings while saving.
  let disk:Snapshot=serde_json::from_slice(&std::fs::read(base.join("profile/settings.json")).unwrap()).unwrap();assert_eq!(serde_json::to_vec(&disk).unwrap(),serde_json::to_vec(&loaded.snapshot).unwrap());
  assert!(CreateDefault::new(false,&loaded).unwrap().is_none());assert!(CreateDefault::new(true,&loaded).is_err());
  drop(tx);let mut close=h.begin_close().unwrap();spin(||close.poll().unwrap().is_some());
  spin(||match h.status(){owner::Status::Clean=>true,owner::Status::Failed(e)=>panic!("{e}"),_=>false});
  let mut drain=h.begin_drain().unwrap();spin(||{while let Ok((_,r))=port.try_recv(){r.unwrap();}drain.poll().unwrap().is_some()});
  // Control acceptance is not native Clean or owner drain completion.
  spin(||{while let Ok((_,r))=port.try_recv(){r.unwrap();}match h.status(){owner::Status::Drained(_)=>true,owner::Status::Failed(e)=>panic!("{e}"),_=>false}});
  assert!(matches!(h.status(),owner::Status::Drained(_)));
 }
}
