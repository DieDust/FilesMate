//! Test-only settled-snapshot seam. Does not admit live Scan/USN or authorize operations.
//! No per-row refresh, root publication lifecycle or incomplete scan state is invented.
use super::*;
use crate::compact_contract_adapter::{CandidatePage,CandidateRow,QueryRequest,evaluate};
use filesmate_compact_index_slice as core;
use std::{collections::{BTreeMap,HashSet},ffi::OsString,os::windows::ffi::{OsStrExt,OsStringExt}};

const ROOT_LOCATION:i64=i64::MAX;
#[derive(Clone,Copy)]
pub(super) struct Limits {pub rows:usize,pub logical_bytes:usize}
impl Default for Limits {fn default()->Self{Self{rows:10_000,logical_bytes:16*1024*1024}}}
pub(super) struct PublishedSnapshot {store:core::Store,token:core::Token,root:PathBuf,volume:u64}

pub(super) fn object_id(id:u64)->[u8;16]{let mut out=[0;16];out[..8].copy_from_slice(&id.to_le_bytes());out}
pub(super) fn metadata(e:&Entry)->core::Metadata{core::Metadata{is_dir:e.is_dir,is_link:e.is_link,size:e.size,modified:e.modified_ms,created:e.details.created_ms,accessed:e.details.accessed_ms,attributes:e.details.attributes}}
pub(super) fn verification(v:&EntryVerification)->core::Verification{match v{
 EntryVerification::HandleVerified=>core::Verification::HandleVerified,
 EntryVerification::DirectorySnapshot=>core::Verification::DirectorySnapshot,
 EntryVerification::Failed(s)=>core::Verification::Failed(s.clone()),
}}
fn verification_back(v:core::Verification)->EntryVerification{match v{
 core::Verification::HandleVerified=>EntryVerification::HandleVerified,
 core::Verification::DirectorySnapshot=>EntryVerification::DirectorySnapshot,
 core::Verification::Failed(s)=>EntryVerification::Failed(s),
}}
pub(super) fn project_entry(e:core::Entry,volume:u64)->Result<Entry,String>{
 if e.volume!=volume{return Err("Compact namespace volume mismatch".into())}
 if e.file_id[8..].iter().any(|b|*b!=0){return Err("Unsupported: compact object identity exceeds production u64".into())}
 let object=u64::from_le_bytes(e.file_id[..8].try_into().unwrap());
 Ok(Entry{file:LocatedFile{id:FileId{volume,object},path:PathBuf::from(OsString::from_wide(&e.path))},name:e.display_name,
  is_dir:e.metadata.is_dir,is_link:e.metadata.is_link,size:e.metadata.size,modified_ms:e.metadata.modified,
  details:EntryDetails{verification:verification_back(e.verification),created_ms:e.metadata.created,accessed_ms:e.metadata.accessed,attributes:e.metadata.attributes}})
}
fn native_join(parent:&Path,name:&[u16])->Vec<u16>{
 let mut path:Vec<_>=parent.as_os_str().encode_wide().collect();
 if path.last()!=Some(&92){path.push(92)}
 path.extend_from_slice(name);path
}
fn prepare(root:&Entry,epoch:i64,rows:&[CandidateRow])->Result<(core::Root,Vec<core::Change>),String>{
 if epoch<=0||!root.file.path.is_absolute(){return Err("Explicit published root and positive epoch required".into())}
 let mut ids=HashSet::new();let mut paths=BTreeMap::new();let mut objects=BTreeMap::new();
 objects.insert(root.file.id.object,metadata(root));
 for row in rows{
  let e=&row.entry;
  if row.epoch!=epoch||row.refresh!=0||raw(&row.root)!=raw(&root.file.path){return Err("Unsupported: input is not one settled published root snapshot".into())}
  if e.file.id.volume!=root.file.id.volume{return Err("Input volume differs from root namespace".into())}
  if row.id<=0||row.id==ROOT_LOCATION||!ids.insert(row.id){return Err("Invalid or duplicate location ID".into())}
  if raw(&e.file.path)==raw(&root.file.path)||paths.insert(raw(&e.file.path),row).is_some(){return Err("Duplicate/root entry is outside child snapshot contract".into())}
  let value=metadata(e);
  if let Some(prior)=objects.insert(e.file.id.object,value.clone()){
   if prior!=value{return Err("Conflicting hardlink metadata/provenance requires reconciliation before compact admission".into())}
  }
 }
 let mut ordered:Vec<_>=rows.iter().collect();ordered.sort_by_key(|r|r.entry.file.path.components().count());
 let mut admitted=HashSet::from([raw(&root.file.path)]);let mut changes=Vec::with_capacity(rows.len());
 for row in ordered{
  let e=&row.entry;let parent=e.file.path.parent().ok_or("Child entry has no parent")?;
  let parent_key=raw(parent);
  if !admitted.contains(&parent_key){return Err("Missing or out-of-root parent in published snapshot".into())}
  let parent_id=if parent_key==raw(&root.file.path){ROOT_LOCATION}else{paths.get(&parent_key).ok_or("Missing parent location")?.id};
  let name:Vec<_>=e.file.path.file_name().ok_or("Child entry has no native name")?.encode_wide().collect();
  if native_join(parent,&name)!=e.file.path.as_os_str().encode_wide().collect::<Vec<_>>(){return Err("Unsupported: raw path spelling does not round-trip through native parent/name separators".into())}
  changes.push(core::Change::Put(core::EntryInput{location:row.id,parent:parent_id,name,display_name:e.name.clone(),file_id:object_id(e.file.id.object),metadata:metadata(e),verification:verification(&e.details.verification)}));
  admitted.insert(raw(&e.file.path));
 }
 let descriptor=core::Root{id:1,root_location:ROOT_LOCATION,anchor:root.file.path.as_os_str().encode_wide().collect(),volume:root.file.id.volume,file_id:object_id(root.file.id.object),epoch,journal:0,next_usn:0,metadata:metadata(root),verification:verification(&root.details.verification)};
 Ok((descriptor,changes))
}
impl PublishedSnapshot{
 pub(super) fn memory(root:&Entry,epoch:i64,rows:&[CandidateRow])->Result<Self,String>{
  let (descriptor,changes)=prepare(root,epoch,rows)?;
  let mut store=core::Store::memory().map_err(error)?;let token=store.create_root(descriptor).map_err(error)?;
  // No native journal is attached. Cursor stays zero; revision is the snapshot CAS.
  let token=store.apply(&token,0,&changes).map_err(error)?;store.check().map_err(error)?;
  Ok(Self{store,token,root:root.file.path.clone(),volume:root.file.id.volume})
 }
 pub(super) fn token(&self)->core::Token{self.token.clone()}
 pub(super) fn counts(&self)->Result<(i64,i64),String>{self.store.counts(self.token.root).map_err(error)}
 pub(super) fn read(&mut self,expected:&core::Token,limits:Limits)->Result<Vec<CandidateRow>,String>{
  if *expected!=self.token{return Err("Snapshot binding mismatch".into())}
  if limits.rows==0||limits.logical_bytes==0{return Err("Explicit nonzero snapshot budget required".into())}
  let mut rows=Vec::new();let mut after=0;let mut bytes=0usize;
  loop{
   // Do not apply core hidden filtering here: production's explicit root boundary differs.
   let page=self.store.page(expected,core::Scope::All,after,256,8192,true,|_,_|true).map_err(error)?;
   if page.token!=*expected{return Err("Mixed compact page token".into())}
   let next=page.after_id;let done=page.done;
   for e in page.entries{
    if rows.len()==limits.rows{return Err("Snapshot row budget exceeded; no partial result published".into())}
    let id=e.location;let entry=project_entry(e,self.volume)?;
    let failure=match &entry.details.verification{EntryVerification::Failed(s)=>s.len(),_=>0};
    bytes=bytes.checked_add(raw(&entry.file.path).len()+raw(&self.root).len()+entry.name.len()+failure+std::mem::size_of::<CandidateRow>()).ok_or("Snapshot byte count overflow")?;
    if bytes>limits.logical_bytes{return Err("Snapshot logical payload budget exceeded; no partial result published".into())}
    rows.push(CandidateRow{id,entry,root:self.root.clone(),epoch:expected.epoch,refresh:0});
   }
   if done{break}
   if next<=after{return Err("Compact paging failed to advance".into())}
   after=next;
  }
  if self.store.token(expected.root).map_err(error)?!=*expected{return Err("Compact snapshot changed during complete read".into())}
  Ok(rows)
 }
 pub(super) fn query(&mut self,expected:&core::Token,request:&QueryRequest,limits:Limits)->Result<CandidatePage,String>{
  let _=evaluate(&[],&[],request)?; // Reject unsupported requests before reading compact rows.
  let rows=self.read(expected,limits)?;
  evaluate(&rows,&[(self.root.clone(),expected.epoch)],request)
 }
 // Test observation only: model a separate committed writer invalidating this snapshot.
 #[cfg(test)]
 pub(super) fn advance_revision_for_test(&mut self)->Result<(),String>{
  self.store.apply(&self.token,self.token.next_usn,&[]).map_err(error)?;Ok(())
 }
}
#[derive(Debug)]
pub(super) struct WriteFailure {pub message:String,pub stop_writer:bool}
impl From<core::Error> for WriteFailure {
 fn from(e:core::Error)->Self{Self{stop_writer:e.must_close(),message:e.to_string()}}
}
fn invalid_write(message:&str)->WriteFailure{WriteFailure{message:message.into(),stop_writer:false}}
pub(super) fn relative_parts(root:&Path,path:&Path)->Result<Vec<Vec<u16>>,WriteFailure>{
 let mut prefix:Vec<_>=root.as_os_str().encode_wide().collect();if prefix.last()!=Some(&92){prefix.push(92)}
 let full:Vec<_>=path.as_os_str().encode_wide().collect();
 if full.len()>32767||!full.starts_with(&prefix){return Err(invalid_write("Snapshot path outside exact root or over native length"))}
 let tail=&full[prefix.len()..];
 let parts:Vec<Vec<u16>>=tail.split(|c|*c==92).map(|p|p.to_vec()).collect();
 if parts.is_empty()||parts.iter().any(|p|p.is_empty()||p==&[46]||p==&[46,46]||p.iter().any(|c|[0,47].contains(c))){return Err(invalid_write("Snapshot path spelling is not reversible native components"))}
 Ok(parts)
}
impl PublishedSnapshot {
 pub(super) fn empty(root:&Entry,epoch:i64)->Result<Self,WriteFailure>{
  let (descriptor,_)=prepare(root,epoch,&[]).map_err(|s|invalid_write(&s))?;
  let mut store=core::Store::memory()?;let token=store.create_root(descriptor)?;
  Ok(Self{store,token,root:root.file.path.clone(),volume:root.file.id.volume})
 }
 pub(super) fn write_batch(&mut self,entries:&[Entry])->Result<(),WriteFailure>{
  let mut inputs=Vec::with_capacity(entries.len());
  for e in entries{
   if e.file.id.volume!=self.volume{return Err(invalid_write("Snapshot input volume mismatch"))}
   inputs.push(core::SnapshotEntry{components:relative_parts(&self.root,&e.file.path)?,display_name:e.name.clone(),file_id:object_id(e.file.id.object),metadata:metadata(e),verification:verification(&e.details.verification)});
  }
  inputs.sort_by_key(|e|e.components.len());
  self.token=self.store.append_snapshot(&self.token,&inputs)?;Ok(())
 }
 pub(super) fn remove_staged(&mut self,paths:&[PathBuf])->Result<(),WriteFailure>{
  let paths=paths.iter().map(|p|relative_parts(&self.root,p)).collect::<Result<Vec<_>,_>>()?;
  self.token=self.store.remove_snapshot_paths(&self.token,&paths)?;Ok(())
 }
 pub(super) fn seal(&self)->Result<(),WriteFailure>{self.store.check()?;Ok(())}
}