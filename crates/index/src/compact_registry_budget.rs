//! Actual bounded no-follow inventory. Unknown children/layouts are refused,
//! never traversed, adopted or deleted. Proof holds sampled file leases to create.
use crate::{read_scope::{ReadScope,ReadLease},capacity_space::{Sampler,windows::WindowsSampler}};
use fm_settings::compact_registry::RegisteredChild;
use fm_contracts::{LocatedFile,Cancel};
type Result<T>=std::result::Result<T,String>;
#[derive(Clone,Copy,Debug)]
pub struct RebuildPolicy{pub max_children:usize,pub max_retained_bytes:u64,pub build_reserve_bytes:u64,pub free_floor_bytes:u64}
pub(crate) struct BudgetProof{_pins:Vec<ReadLease>}
#[cfg(test)]thread_local!{pub(super) static FREE_CEILING:std::cell::Cell<Option<u64>>=const{std::cell::Cell::new(None)};}
pub(crate) fn measure(scope:&ReadScope,namespace:&LocatedFile,registered:&[RegisteredChild],policy:RebuildPolicy,cancel:&Cancel)->Result<BudgetProof>{
 if policy.max_children==0||policy.max_children>32||registered.len()>=policy.max_children||policy.build_reserve_bytes==0||policy.free_floor_bytes<64*1024*1024{return Err("invalid/exhausted retained-child policy".into())}
 // Even an empty namespace needs its complete ancestor chain held through the
 // reservation and exclusive child create, not just the short directory iterator.
 let namespace_lease=scope.authorize(&namespace.path)?;
 namespace_lease.verify(namespace).map_err(|e|e.to_string())?;
 let mut pins=vec![namespace_lease];let mut count=0usize;let mut bytes=0u64;
 for item in scope.read_dir(&namespace.path).map_err(|e|e.to_string())?{
  if cancel.is_cancelled(){return Err("inventory cancelled".into())}
  let path=item.map_err(|e|e.to_string())?.path();count+=1;
  if count>32{return Err("namespace inventory exceeds bounded budget".into())}
  let expected=registered.iter().find(|r|path==namespace.path.join(&r.name)).ok_or("unknown namespace child; no rebuild permitted")?;
  let identity=expected.identity.as_ref().ok_or("unverified partial-create child; no traversal permitted")?;
  let lease=scope.authorize(&path)?;let entry=lease.inspect(&path).map_err(|e|e.to_string())?;
  if entry.file!=*identity||!entry.is_dir||entry.is_link{return Err("registered child identity/type changed".into())}pins.push(lease);
  for item in scope.read_dir(&path).map_err(|e|e.to_string())?{
   if cancel.is_cancelled(){return Err("inventory cancelled".into())}
   let p=item.map_err(|e|e.to_string())?.path();let name=p.file_name().and_then(|n|n.to_str()).ok_or("unknown child layout")?;
   if name=="temp"{
    let lease=scope.authorize(&p)?;let e=lease.inspect(&p).map_err(|e|e.to_string())?;
    if !e.is_dir||e.is_link{return Err("temp is not ordinary directory".into())}
    // Empty-only: do not expand authority to files left by an uncertain session.
    if scope.read_dir(&p).map_err(|e|e.to_string())?.next().is_some(){return Err("retained TEMP is nonempty/unknown; maintenance required".into())}pins.push(lease);continue
   }
   if !matches!(name,"owner.lock"|"compact-r6.sqlite"|"compact-r6.sqlite-wal"|"compact-r6.sqlite-shm"|"compact-r6.sqlite-journal"){return Err("unknown retained layout; no traversal".into())}
   let lease=scope.authorize(&p)?;let e=lease.inspect(&p).map_err(|e|e.to_string())?;
   if e.is_dir||e.is_link{return Err("retained file is not ordinary single-link file".into())}
   bytes=bytes.checked_add(e.size).ok_or("retained byte overflow")?;
   if bytes>policy.max_retained_bytes{return Err("retained byte budget exceeded".into())}pins.push(lease);
  }
 }
 // Missing reservations consume name budget, but are not adopted or recreated.
 if count>registered.len(){return Err("unknown namespace count".into())}
 let mut sampler=WindowsSampler;let binding=sampler.bind(&namespace.path).map_err(|e|format!("real allocation binding: {e:?}"))?;
 let mut available=sampler.available(&binding.volume).map_err(|e|format!("real available-space sample: {e:?}"))?;
 #[cfg(test)]{FREE_CEILING.with(|c|if let Some(limit)=c.get(){available=available.min(limit)});}
 let required=policy.build_reserve_bytes.checked_add(policy.free_floor_bytes).ok_or("required bytes overflow")?;
 if available<required{return Err("actual available space below rebuild reserve and recovery floor".into())}
 let again=sampler.bind(&namespace.path).map_err(|e|format!("rebind: {e:?}"))?;
 if again!=binding{return Err("allocation binding changed during inventory".into())}
 let root=scope.inspect(&namespace.path).map_err(|e|e.to_string())?;
 if root.file!=*namespace{return Err("namespace identity changed".into())}
 Ok(BudgetProof{_pins:pins})
}
