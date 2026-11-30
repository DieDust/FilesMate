//! Actual I/O admission kernel for a VFS wrapper. It never calls SQLite and
//! never acquires the writer-transaction gate. A separate global I/O mutex spans
//! sample + delegated OS/VFS mutation across all connections and TEMP writers.
use super::*;
use std::sync::{Mutex,OnceLock};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum Phase{Normal,Commit,Rollback}
#[derive(Clone,Copy,Debug)]pub enum Mutation{
 Write{offset:u64,length:u64},Truncate{new_size:u64},
 ShmMap{region:u64,region_size:u64,extend:bool},
 /// SIZE_HINT may allocate without calling wrapper xWrite.
 SizeHint{new_size:u64},
}
#[derive(Debug)]pub enum Failure<E>{Admission(Error),Delegate(E)}
pub struct BoundFile{pub path:PathBuf,pub binding:Binding}
impl BoundFile{pub fn new(s:&mut impl Sampler,path:PathBuf)->Result<Self,Error>{let binding=s.bind(&path)?;Ok(Self{path,binding})}}
/// Caller must give the parent VFS's current xFileSize (for SHM: actual SHM
/// extent), not stale tracked length. Charge in-place writes too: sparse files,
/// compression and copy-on-write storage may allocate inside existing extents.
pub fn additional_allowance(current:u64,m:Mutation,allocation_unit:u64)->Result<u64,Error>{
 if allocation_unit==0||!allocation_unit.is_power_of_two(){return Err(Error::Invalid("invalid allocation unit"))}
 let bytes=match m{
 Mutation::Write{offset,length}=>if length==0{0}else{
  let end=add(offset,length)?;
  // Charge every allocation unit intersected by the write, not rounded length:
  // an unaligned two-byte write can touch two distinct allocation units.
  let touched=mul(ceil(end,allocation_unit)?.checked_sub(offset/allocation_unit).ok_or(Error::Overflow)?,allocation_unit)?;
  touched.max(end.saturating_sub(current))
 },
 Mutation::Truncate{new_size}|Mutation::SizeHint{new_size}=>new_size.saturating_sub(current),
 Mutation::ShmMap{region,region_size,extend}=>if extend{mul(add(region,1)?,region_size)?.saturating_sub(current)}else{0},
 };
 mul(ceil(bytes,allocation_unit)?,allocation_unit)
}
pub struct IoGate{lock:Mutex<()>}
impl IoGate{
 pub fn global()->&'static Self{static G:OnceLock<IoGate>=OnceLock::new();G.get_or_init(||Self{lock:Mutex::new(())})}
 /// Delegated closure must call only the original VFS mutation, not SQLite SQL
 /// or this wrapper again. Original extended I/O errors are returned unchanged.
 /// The recovery phase spends reserved headroom, retaining a smaller floor.
 /// It is NOT permission to resume normal work after uncertain COMMIT/rollback.
 pub fn run<T,E>(&self,s:&mut impl Sampler,file:&BoundFile,current:u64,mutation:Mutation,
    phase:Phase,normal_floor:u64,recovery_floor:u64,allocation_unit:u64,
    delegate:impl FnOnce()->Result<T,E>)->Result<T,Failure<E>>{
    self.run_measured(s,file,||Ok(current),mutation,phase,normal_floor,recovery_floor,allocation_unit,delegate)
 }
 /// Preferred VFS entrypoint: invoke original xFileSize under the I/O gate.
 /// Both closures call only original VFS methods and preserve native errors.
 pub fn run_measured<T,E>(&self,s:&mut impl Sampler,file:&BoundFile,
    measure:impl FnOnce()->Result<u64,E>,mutation:Mutation,
    phase:Phase,normal_floor:u64,recovery_floor:u64,allocation_unit:u64,
    delegate:impl FnOnce()->Result<T,E>)->Result<T,Failure<E>>{
    let a=Failure::Admission;
    let _lock=self.lock.lock().map_err(|_|a(Error::Invalid("I/O gate poisoned")))?;
    let current=measure().map_err(Failure::Delegate)?;
    if normal_floor<64*1024*1024||recovery_floor>=normal_floor{return Err(a(Error::Invalid("invalid recovery floors")))}
    if s.bind(&file.path).map_err(a)?!=file.binding{return Err(a(Error::IdentityChanged(file.path.clone())))}
    let extra=additional_allowance(current,mutation,allocation_unit).map_err(a)?;
    // Shrink/no-op must remain possible even when free space is below the floor.
    if extra!=0{
      let floor=if phase==Phase::Rollback{recovery_floor}else{normal_floor};
      let required=add(extra,floor).map_err(a)?;let available=s.available(&file.binding.volume).map_err(a)?;
      if available<required{return Err(a(Error::Space{volume:file.binding.volume.clone(),available,required}))}
    }
    delegate().map_err(Failure::Delegate)
 }
}
/// Secondary emergency main-file page cap. It neither replaces the VFS guard
/// nor reserves WAL/TEMP space. Only install at idle transaction boundaries and
/// verify SQLite's returned cap; restore on failed metadata/policy operation.
/// A legacy file already above a configured cap is never shrunk by this helper.
pub fn emergency_main_pages(pages:u64,page_size:u64,available:u64,floor:u64,
    other_known_growth:u64,user_limit:Option<u64>)->Result<u64,Error>{
 if page_size==0{return Err(Error::Invalid("zero page size"))}
 let remaining=available.saturating_sub(add(floor,other_known_growth)?);
 let dynamic=add(pages,remaining/page_size)?.min(4_294_967_294);
 if pages>dynamic{return Err(Error::Invalid("page count exceeds SQLite maximum"))}
 if user_limit.is_some_and(|cap|cap<pages){return Err(Error::Invalid("saved explicit budget below current allocation"))}
 Ok(user_limit.map_or(dynamic,|cap|dynamic.min(cap)))
}
#[cfg(test)]mod tests{
 use super::*;
 struct S(u64);impl Sampler for S{
 fn bind(&mut self,p:&Path)->Result<Binding,Error>{Ok(Binding{volume:Volume("v".into()),canonical:p.into()})}
 fn available(&mut self,_:&Volume)->Result<u64,Error>{Ok(self.0)}}
 fn file()->BoundFile{BoundFile::new(&mut S(0),PathBuf::from("db")).unwrap()}
 const F:u64=64*1024*1024;
 #[test]fn unaligned_write_touches_two_units(){assert_eq!(additional_allowance(131072,Mutation::Write{offset:65535,length:2},65536).unwrap(),131072);}
 #[test]fn aligned_single_byte_touches_one_unit(){assert_eq!(additional_allowance(131072,Mutation::Write{offset:65536,length:1},65536).unwrap(),65536);}
 #[test]fn write_interval_overflow_rejected(){assert!(additional_allowance(0,Mutation::Write{offset:u64::MAX,length:1},65536).is_err());}
 #[test]fn sparse_overwrite_charged(){assert_eq!(additional_allowance(1<<30,Mutation::Write{offset:0,length:4096},65536).unwrap(),65536);}
 #[test]fn hole_extension_charged(){assert_eq!(additional_allowance(0,Mutation::Write{offset:65536,length:4096},65536).unwrap(),131072);}
 #[test]fn shrink_allowed_under_floor(){let g=IoGate{lock:Mutex::new(())};assert!(g.run(&mut S(0),&file(),100,Mutation::Truncate{new_size:0},Phase::Normal,F,0,4096,||Ok::<_,()>(())).is_ok());}
 #[test]fn insufficient_never_calls_delegate(){let g=IoGate{lock:Mutex::new(())};let r=g.run(&mut S(F),&file(),0,Mutation::Write{offset:0,length:1},Phase::Normal,F,0,4096,||panic!("must not write"));assert!(matches!(r,Err::<(),Failure<()>>(Failure::Admission(Error::Space{..}))));}
 #[test]fn rollback_can_use_reserved_headroom(){let g=IoGate{lock:Mutex::new(())};assert!(g.run(&mut S(8192),&file(),0,Mutation::Write{offset:0,length:4096},Phase::Rollback,F,4096,4096,||Ok::<_,()>(())).is_ok());}
 #[test]fn native_error_preserved(){let g=IoGate{lock:Mutex::new(())};let r=g.run(&mut S(F+4096),&file(),0,Mutation::Write{offset:0,length:1},Phase::Commit,F,0,4096,||Err::<(),_>(778));assert!(matches!(r,Err(Failure::Delegate(778))));}
 #[test]fn shm_and_size_hint_accounted(){assert_eq!(additional_allowance(32768,Mutation::ShmMap{region:1,region_size:32768,extend:true},4096).unwrap(),32768);assert_eq!(additional_allowance(0,Mutation::SizeHint{new_size:8192},4096).unwrap(),8192);}
 #[test]fn cap_uses_current_available_and_preserves_user_limit(){assert_eq!(emergency_main_pages(100,4096,F+40960,F,0,None).unwrap(),110);assert_eq!(emergency_main_pages(100,4096,F+40960,F,0,Some(105)).unwrap(),105);}
}
