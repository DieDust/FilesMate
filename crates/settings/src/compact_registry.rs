//! Candidate: trusted per-user settings integrity, not hostile same-user authentication.
//! Never adopts/deletes DBs. Desktop/OwnedStore adapter remains to be integrated.
use super::Store;
use fm_contracts::LocatedFile;
use serde::{Serialize,Deserialize};
use std::{fs::{self,File,OpenOptions},io::{Read,Write}};
const FILE:&str="compact-startup-v1.json";
const TEMP:&str="compact-startup-v1.pending";
const MAX:usize=256*1024;
const MAX_SOURCE:usize=64*1024;
type Result<T>=std::result::Result<T,String>;
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding{pub profile:LocatedFile,pub namespace:LocatedFile}
/// Data-only stamp. Construction validates format/budget, NOT filesystem authority.
/// fm-index must derive it from a live admitted source and the complete compiled policy.
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceStamp{version:u32,ordinary_version:u32,root:LocatedFile,policy:Vec<u8>}
impl SourceStamp{
 pub fn new(root:LocatedFile,policy:Vec<u8>)->Result<Self>{
  let s=Self{version:1,ordinary_version:1,root,policy};s.supported()?;Ok(s)
 }
 fn bounded(&self)->Result<()>{
  if !self.root.path.is_absolute()||self.policy.is_empty()||self.policy.len()>MAX_SOURCE
   ||serde_json::to_vec(self).map_err(|e|e.to_string())?.len()>MAX_SOURCE{return Err("source stamp format/serialized budget exceeded".into())}Ok(())
 }
 fn supported(&self)->Result<()>{
  self.bounded()?;
  if self.version!=1||self.ordinary_version!=1{return Err("unsupported source stamp version; explicit rebuild required".into())}Ok(())
 }
}

#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="state",deny_unknown_fields)]
enum State{Dirty,Clean{receipt:Vec<u8>}}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Active{name:String,identity:Option<LocatedFile>,state:State,#[serde(default,skip_serializing_if="Option::is_none")]source:Option<SourceStamp>}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Record{version:u32,revision:u64,binding:Binding,active:Option<Active>,retained:Vec<RegisteredChild>}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisteredChild{pub name:String,pub identity:Option<LocatedFile>}
// Decode legacy v1 with its original exact field set. A source:null field is
// not silently accepted as a legacy record and cannot imply current policy.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyActive{name:String,identity:Option<LocatedFile>,state:State}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyRecord{version:u32,revision:u64,binding:Binding,active:Option<LegacyActive>,retained:Vec<RegisteredChild>}
fn decode_record(bytes:&[u8])->Result<Record>{
 let value:serde_json::Value=serde_json::from_slice(bytes).map_err(|e|format!("invalid registry; retained unchanged: {e}"))?;
 match value.get("version").and_then(serde_json::Value::as_u64){
  Some(1)=>{let old:LegacyRecord=serde_json::from_slice(bytes).map_err(|e|format!("invalid legacy registry: {e}"))?;
   Ok(Record{version:old.version,revision:old.revision,binding:old.binding,active:old.active.map(|a|Active{name:a.name,identity:a.identity,state:a.state,source:None}),retained:old.retained})},
  Some(2)=>serde_json::from_slice(bytes).map_err(|e|format!("invalid registry; retained unchanged: {e}")),
  _=>Err("unsupported registry version; retained unchanged".into()),
 }
}

fn child(s:&str)->bool{s.starts_with("store-")&&s.len()==38&&s[6..].bytes().all(|c|c.is_ascii_hexdigit()&&!c.is_ascii_uppercase())}
fn validate(r:&Record,b:&Binding)->Result<()>{
 if !matches!(r.version,1|2)||&r.binding!=b{return Err("registry binding/version mismatch".into())}
 if let Some(active)=&r.active{
  match (r.version,&active.source){
   (1,None)=>{},(2,Some(source))=>source.bounded()?,
   _=>return Err("registry source/version shape mismatch".into()),
  }
 }
 if r.retained.len()+usize::from(r.active.is_some())>32{return Err("registry entry budget exceeded".into())}
 let mut seen=std::collections::HashSet::new();
 for n in r.retained.iter().map(|a|&a.name).chain(r.active.iter().map(|a|&a.name)){if !child(n)||!seen.insert(n){return Err("invalid/duplicate child".into())}}
 for (name,identity) in r.retained.iter().map(|a|(&a.name,&a.identity)).chain(r.active.iter().map(|a|(&a.name,&a.identity))){
  if identity.as_ref().is_some_and(|f|f.path!=b.namespace.path.join(name)||f.id.volume!=b.namespace.id.volume){return Err("registered child identity/layout mismatch".into())}
 }
 if let Some(Active{identity,state:State::Clean{receipt},..})=&r.active{if identity.is_none()||receipt.is_empty()||receipt.len()>MAX/2{return Err("invalid clean identity/receipt".into())}}
 Ok(())
}
pub struct Registry<'a>{store:&'a mut Store,binding:Binding,record:Record,expected:Option<Vec<u8>>,poisoned:bool}
fn read_optional(p:&std::path::Path)->Result<Option<Vec<u8>>>{match fs::symlink_metadata(p){
 Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(None),Err(e)=>Err(e.to_string()),Ok(m)=>{
 if !m.is_file()||m.len()>MAX as u64{return Err("not a bounded regular registry".into())}
 let mut file=fm_platform_windows::source_lease(p,false).map_err(|e|e.to_string())?;
 regular_single_link(&file)?;let mut b=Vec::new();Read::by_ref(&mut file).take(MAX as u64+1).read_to_end(&mut b).map_err(|e|e.to_string())?;if b.len()>MAX{return Err("registry too large".into())}Ok(Some(b))}}}
impl Store{
 /// Caller supplies an approved, no-follow namespace identity, NOT an arbitrary path.
 /// The index bridge holds a short ReadInterlock guard and complete relative
 /// profile lease around this low-level cooperative settings-file transaction.
 /// Registry itself retains no profile handle or source/storage authority.
 pub fn compact_registry(&mut self,binding:Binding)->Result<Registry<'_>>{
 if self.compact_registry_poisoned{return Err("compact registry stopped for this settings owner after uncertain write".into())}
 if self.blocked||self.directory!=binding.profile.path{return Err("settings blocked/profile mismatch".into())}
 let pin=fm_platform_windows::directory_lease(&self.directory).map_err(|e|e.to_string())?;
 if fm_platform_windows::identity(&pin).map_err(|e|e.to_string())?!=binding.profile.id{return Err("profile identity mismatch".into())}
 let expected=read_optional(&self.directory.join(FILE))?;
 let record=match &expected{Some(b)=>decode_record(b)?,None=>Record{version:2,revision:0,binding:binding.clone(),active:None,retained:vec![]}};
 validate(&record,&binding)?;Ok(Registry{store:self,binding,record,expected,poisoned:false})
 }}
impl Registry<'_>{
 fn check_owner(&self)->Result<()>{
  if self.poisoned||self.store.compact_registry_poisoned{return Err("compact registry stopped for this settings owner after uncertain write".into())}Ok(())
 }
 pub fn revision(&self)->u64{self.record.revision}
 pub fn namespace(&self)->&LocatedFile{&self.binding.namespace}
 pub fn active_name(&self)->Option<&str>{self.record.active.as_ref().map(|a|a.name.as_str())}
 pub fn registered_children(&self)->Vec<RegisteredChild>{self.record.retained.iter().cloned().chain(self.record.active.iter().map(|a|RegisteredChild{name:a.name.clone(),identity:a.identity.clone()})).collect()}
 pub fn binding(&self)->&Binding{&self.binding}
 /// Read-only source gate. Missing/unknown/mismatched stamps never expose receipts.
 pub fn active_source_matches(&self,source:&SourceStamp)->Result<()>{
 self.check_owner()?;source.supported()?;
 let actual=self.record.active.as_ref().and_then(|a|a.source.as_ref()).ok_or("NeedExplicitRebuild: missing source stamp")?;
 actual.supported()?;
 if actual!=source{return Err("NeedExplicitRebuild: source stamp mismatch".into())}Ok(())
 }
 /// Persist dirty BEFORE returning receipt to strict fm-index decode/recover.
 pub fn mark_dirty(&mut self,source:&SourceStamp)->Result<Option<Vec<u8>>>{
 self.active_source_matches(source)?;
 let Some(Active{state:State::Clean{receipt},..})=&self.record.active else{return Ok(None)};
 let receipt=receipt.clone();let mut next=self.record.clone();next.active.as_mut().unwrap().state=State::Dirty;
 self.commit(next)?;Ok(Some(receipt))}
 /// Explicit replacement only: persist reservation BEFORE create_new. Retire old clean/dirty identity without recovering its database or copying its source stamp.
 pub fn reserve_new(&mut self,name:String,source:SourceStamp)->Result<()>{
 self.check_owner()?;source.supported()?;
 if !child(&name)||self.record.retained.iter().any(|a|a.name==name)||self.record.active.as_ref().is_some_and(|a|a.name==name){return Err("invalid/already registered child".into())}
 if self.registered_children().len()>=32{return Err("retained registration limit".into())}
 let mut next=self.record.clone();if let Some(a)=next.active.take(){next.retained.push(RegisteredChild{name:a.name,identity:a.identity})}
 next.version=2;next.active=Some(Active{name,identity:None,state:State::Dirty,source:Some(source)});self.commit(next)}
 /// Record exact successful create identity before any scan/publication. Partial creates without it stay unknown.
 pub fn confirm_created(&mut self,file:LocatedFile)->Result<()>{
 self.check_owner()?;
 let a=self.record.active.as_ref().ok_or("no active reservation")?;
 if !matches!(a.state,State::Dirty)||a.identity.is_some()||file.path!=self.binding.namespace.path.join(&a.name){return Err("created identity/reservation mismatch".into())}
 let mut next=self.record.clone();next.active.as_mut().unwrap().identity=Some(file);self.commit(next)
 }
 /// Only after actual OwnedStore::close_with_receipt; index adapter verifies receipt.
 pub fn publish_clean(&mut self,revision:u64,name:&str,source:&SourceStamp,receipt:Vec<u8>)->Result<()>{
 self.active_source_matches(source)?;
 if self.revision()!=revision||self.active_name()!=Some(name)||!matches!(self.record.active.as_ref().map(|a|&a.state),Some(State::Dirty)){return Err("stale clean publication".into())}
 let mut next=self.record.clone();next.active.as_mut().unwrap().state=State::Clean{receipt};self.commit(next)}
 fn commit(&mut self,mut next:Record)->Result<()>{
 self.check_owner()?;
 next.revision=self.revision().checked_add(1).ok_or("revision exhausted")?;validate(&next,&self.binding)?;
 let bytes=serde_json::to_vec(&next).map_err(|e|e.to_string())?;if bytes.len()>MAX{return Err("registry too large".into())}
 self.poisoned=true;self.store.compact_registry_poisoned=true;
 // Cooperation-only compare-before-replace under Store owner, not external-writer atomic CAS.
 let pin=fm_platform_windows::directory_lease(&self.store.directory).map_err(|e|e.to_string())?;
 if fm_platform_windows::identity(&pin).map_err(|e|e.to_string())?!=self.binding.profile.id||read_optional(&self.store.directory.join(FILE))?!=self.expected{return Err("cooperative registry revision mismatch".into())}
 #[cfg(test)]fault(FaultPoint::AfterCompare)?;
 let target=self.store.directory.join(FILE);let pending=self.store.directory.join(TEMP);
 // No cleanup of unknown/abandoned pending files; preserve and report blockage.
 let mut options=OpenOptions::new();options.write(true).create_new(true);
 #[cfg(windows)]{use std::os::windows::fs::OpenOptionsExt;options.share_mode(0).custom_flags(0x00200000);}
 let mut file=options.open(&pending).map_err(|e|format!("registry pending write blocked: {e}"))?;
 file.write_all(&bytes).map_err(|e|e.to_string())?;
 #[cfg(test)]fault(FaultPoint::BeforeSync)?;
 file.sync_all().map_err(|e|e.to_string())?;
 #[cfg(test)]fault(FaultPoint::AfterSync)?;
 drop(file);
 #[cfg(test)]fault(FaultPoint::BeforeReplace)?;
 fm_platform_windows::replace_owned_file(&pending,&target).map_err(|e|e.to_string())?;
 // Simulates an uncertain completion after replacement actually took effect.
 // Do not publish the in-memory revision or return the withheld receipt.
 #[cfg(test)]fault(FaultPoint::AfterReplace)?;
 self.expected=Some(bytes);self.record=next;self.poisoned=false;self.store.compact_registry_poisoned=false;Ok(())}
}
#[cfg(test)]
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum FaultPoint{AfterCompare,BeforeSync,AfterSync,BeforeReplace,AfterReplace}
#[cfg(test)]
thread_local!{static FAULT:std::cell::Cell<Option<FaultPoint>>=const{std::cell::Cell::new(None)};}
#[cfg(test)]
fn fault(point:FaultPoint)->Result<()>{
 if FAULT.with(|f|if f.get()==Some(point){f.set(None);true}else{false}){return Err(format!("injected registry fault: {point:?}"))}Ok(())
}
#[cfg(all(test,windows))]
#[path="compact_registry_tests.rs"]
mod tests;
#[cfg(windows)]
fn regular_single_link(file:&File)->Result<()>{
 use std::os::windows::io::AsRawHandle;
 #[repr(C)]struct Info{attrs:u32,created:[u32;2],accessed:[u32;2],written:[u32;2],volume:u32,size_hi:u32,size_lo:u32,links:u32,index_hi:u32,index_lo:u32}
 #[link(name="kernel32")]unsafe extern "system"{fn GetFileInformationByHandle(handle:*mut std::ffi::c_void,info:*mut Info)->i32;}
 let mut info=std::mem::MaybeUninit::<Info>::uninit();
 if unsafe{GetFileInformationByHandle(file.as_raw_handle(),info.as_mut_ptr())}==0{return Err(std::io::Error::last_os_error().to_string())}
 let info=unsafe{info.assume_init()};
 if info.attrs&(0x10|0x400)!=0||info.links!=1{return Err("registry must be ordinary single-link file".into())}Ok(())
}
#[cfg(not(windows))]
fn regular_single_link(_: &File)->Result<()>{Err("registry Windows admission unavailable".into())}

/// Move-only live settings-owner authority, never serialized or reconstructed
/// from Dirty JSON. Only a successful clean recovery/creation transition mints it.
#[derive(Debug)]
pub struct LivePermit{owner:std::sync::Weak<()>,binding:Binding,source:SourceStamp,name:String,identity:LocatedFile,revision:u64}
impl Registry<'_>{
 fn live_permit(&self,source:&SourceStamp)->Result<LivePermit>{
  self.active_source_matches(source)?;let a=self.record.active.as_ref().ok_or("live active absent")?;
  if !matches!(a.state,State::Dirty){return Err("live permit requires owned Dirty transition".into())}
  Ok(LivePermit{owner:std::sync::Arc::downgrade(&self.store.compact_registry_session),binding:self.binding.clone(),source:source.clone(),name:a.name.clone(),identity:a.identity.clone().ok_or("live creation identity absent")?,revision:self.revision()})
 }
 pub fn mark_dirty_with_live(&mut self,source:&SourceStamp)->Result<Option<(Vec<u8>,LivePermit)>>{
  let Some(receipt)=self.mark_dirty(source)?else{return Ok(None)};Ok(Some((receipt,self.live_permit(source)?)))
 }
 pub fn confirm_created_with_live(&mut self,file:LocatedFile,source:&SourceStamp)->Result<LivePermit>{
  self.active_source_matches(source)?;self.confirm_created(file)?;self.live_permit(source)
 }
 /// Same surviving settings owner only. This consumes authority even on failure.
 /// A successful CAS remains Dirty, and therefore never grants cold recovery.
 pub fn resume_live(&mut self,permit:LivePermit,source:&SourceStamp,name:&str,identity:&LocatedFile,revision:u64)->Result<LivePermit>{
  self.check_owner()?;self.active_source_matches(source)?;
  if permit.owner.upgrade().is_none()||!std::sync::Weak::ptr_eq(&permit.owner,&std::sync::Arc::downgrade(&self.store.compact_registry_session))||permit.binding!=self.binding||permit.source!=*source||permit.name!=name||permit.identity!=*identity||permit.revision!=revision||self.revision()!=revision{return Err("foreign/stale live registry authority".into())}
  let a=self.record.active.as_ref().ok_or("live active absent")?;
  if a.name!=name||a.identity.as_ref()!=Some(identity)||!matches!(a.state,State::Dirty){return Err("live registry child/state changed".into())}
  self.commit(self.record.clone())?;self.live_permit(source)
 }
}
