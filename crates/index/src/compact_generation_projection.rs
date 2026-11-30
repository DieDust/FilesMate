//! Bounded, authority-free shadow projection for one exported generation.
//! Owns Entry snapshots plus normalized index columns, NOT a compact persistent
//! column store. Budgets charge logical payload/indices, not allocator overhead or RSS.
//! No Store, source lease, capability, filesystem read, or persistence exists here.
use super::*;
use crate::compact_contract_adapter::{CandidatePage, QueryRequest, validate_shadow_request};
use fm_query::ordering::SortColumn;
use std::os::windows::ffi::OsStrExt;
use std::{collections::{BTreeMap, HashSet}, mem::size_of};

#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) enum ProjectionError { Cancelled, Rejected(String) }
impl std::fmt::Display for ProjectionError {
 fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {
  match self {Self::Cancelled=>f.write_str("shadow projection cancelled"),Self::Rejected(message)=>f.write_str(message)}
 }
}
impl From<String> for ProjectionError {fn from(message:String)->Self{Self::Rejected(message)}}
impl From<&str> for ProjectionError {fn from(message:&str)->Self{Self::Rejected(message.into())}}
#[derive(Clone, Copy, Debug)]
pub(super) struct ProjectionBudgets {
 pub max_rows: usize, pub max_bytes: usize,
 pub max_ordered_rows: usize, pub max_ordered_bytes: usize,
}
impl Default for ProjectionBudgets {
 fn default()->Self{Self{max_rows:200_000,max_bytes:256*1024*1024,max_ordered_rows:200_000,max_ordered_bytes:8*1024*1024}}
}
impl ProjectionBudgets {
 pub(super) fn check_row(&self,count:usize,charged:usize,entry:&Entry)->Result<usize,ProjectionError>{
  if count>=self.max_rows{return Err("shadow projection row budget".into())}
  let next=charged.checked_add(Self::entry_charge(entry)?).ok_or("shadow projection byte overflow")?;
  if next>self.max_bytes{return Err("shadow projection byte budget".into())}Ok(next)
 }
 /// Conservative logical charge for wide Entry and all normalized columns/map keys.
 /// Not a peak allocation guarantee; exporter must bound rows before materialization.
 pub(super) fn entry_charge(entry:&Entry)->Result<usize,ProjectionError>{
  let path=entry.file.path.as_os_str().encode_wide().count();
  let name=entry.name.len();
  let failure=match &entry.details.verification{EntryVerification::Failed(message)=>message.len(),_=>0};
  size_of::<Entry>().checked_add(256)
   .and_then(|v|path.checked_mul(24).and_then(|p|v.checked_add(p)))
   .and_then(|v|name.checked_mul(8).and_then(|n|v.checked_add(n)))
   .and_then(|v|v.checked_add(failure))
   .ok_or_else(||"shadow projection byte overflow".into())
 }
}
#[derive(Clone,Debug)]
pub(super) struct QueryShape(QueryRequest);
impl QueryShape {
 pub(super) fn new(request:&QueryRequest)->Result<Self,ProjectionError>{
  validate_shadow_request(request)?;
  if !matches!(request.sort.column,SortColumn::Name|SortColumn::Size|SortColumn::Modified){return Err("unsupported shadow sort".into())}
  let mut r=request.clone();r.offset=0;r.limit=MAX_PAGE;Ok(Self(r))
 }
 pub(super) fn matches(&self,request:&QueryRequest)->bool{
  let mut r=request.clone();r.offset=0;r.limit=MAX_PAGE;self.0.same_total_request(&r)
 }
}
struct IndexedRow {id:i64,entry:Entry,lower:String,text_key:String,scope:Vec<u8>,parent:Vec<u8>,executable:bool}
struct Ordered {shape:QueryShape,indices:Vec<usize>}
pub(super) struct GenerationProjection {
 rows:Vec<IndexedRow>,ancestry:BTreeMap<Vec<u8>,Vec<usize>>,root:PathBuf,
 budgets:ProjectionBudgets,charged_bytes:usize,ordered:Option<Ordered>,
}
impl GenerationProjection {
 pub(super) fn build(input:Vec<(i64,Entry)>,root:PathBuf,budgets:ProjectionBudgets,cancel:&dyn Fn()->bool)->Result<Self,ProjectionError>{
  if cancel(){return Err(ProjectionError::Cancelled)}
  if root.as_os_str().is_empty()||!root.is_absolute(){return Err("shadow root must be absolute".into())}
  if input.len()>budgets.max_rows{return Err("shadow projection row budget".into())}
  let mut rows=Vec::new();let mut ancestry:BTreeMap<Vec<u8>,Vec<usize>>=BTreeMap::new();
  let mut ids=HashSet::new();let mut charged=0;let root_key=scope_key(&root);let (lo,hi)=path_storage::subtree(&root);
  for(id,entry)in input{
   if cancel(){return Err(ProjectionError::Cancelled)}
   if id<=0||!ids.insert(id){return Err("shadow invalid or duplicate location id".into())}
   charged=budgets.check_row(rows.len(),charged,&entry)?;
   let scope=scope_key(&entry.file.path);
   if scope!=root_key&&!(scope>=lo&&scope<hi){return Err("shadow exported row outside generation root".into())}
   let parent=scope_key(entry.file.path.parent().unwrap_or(Path::new("")));
   let lower=entry.name.to_lowercase();let text_key=key(&entry.file.path);
   let extension=entry.file.path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
   let i=rows.len();ancestry.entry(scope.clone()).or_default().push(i);
   rows.push(IndexedRow{id,entry,lower,text_key,scope,parent,executable:matches!(extension.as_str(),"exe"|"com")});
  }
  if cancel(){return Err(ProjectionError::Cancelled)}
  Ok(Self{rows,ancestry,root,budgets,charged_bytes:charged,ordered:None})
 }
 pub(super) fn clear_ordered(&mut self){self.ordered=None;}
 pub(super) fn charged_bytes(&self)->usize{self.charged_bytes}
 pub(super) fn row_count(&self)->usize{self.rows.len()}
 fn ancestor_hidden(&self,row:usize,boundary:&[u8],cancel:&dyn Fn()->bool)->Result<bool,ProjectionError>{
  let mut pending=vec![self.rows[row].parent.clone()];let mut seen=HashSet::new();
  while let Some(parent)=pending.pop(){
   if cancel(){return Err(ProjectionError::Cancelled)}
   if parent==boundary||!seen.insert(parent.clone()){continue}
   if let Some(indices)=self.ancestry.get(&parent){for &i in indices{
    if self.rows[i].entry.details.attributes.unwrap_or(0)&2!=0{return Ok(true)}
    pending.push(self.rows[i].parent.clone());
   }}
  }Ok(false)
 }
 pub(super) fn query(&mut self,request:&QueryRequest,cancel:&dyn Fn()->bool)->Result<CandidatePage,ProjectionError>{
  let result=self.query_inner(request,cancel);if result.is_err(){self.clear_ordered()}result
 }
 fn query_inner(&mut self,request:&QueryRequest,cancel:&dyn Fn()->bool)->Result<CandidatePage,ProjectionError>{
  if cancel(){return Err(ProjectionError::Cancelled)}
  let shape=QueryShape::new(request)?;
  // Identity/scope admission belongs to the caller; this only rejects lexical escape.
  let dir=scope_key(&request.directory);let rk=scope_key(&self.root);let(lo,hi)=path_storage::subtree(&self.root);
  if dir!=rk&&!(dir>=lo&&dir<hi){return Err("shadow query directory outside generation root".into())}
  if !self.ordered.as_ref().is_some_and(|o|o.shape.matches(request)){
   self.clear_ordered();let filter=request.filter.to_lowercase();let (low,high)=path_storage::subtree(&request.directory);
   let mut selected=Vec::new();
   for(i,row)in self.rows.iter().enumerate(){
    if cancel(){return Err(ProjectionError::Cancelled)}
    let inside=match request.scope{Scope::Subtree=>row.scope>=low&&row.scope<high,Scope::Directory=>row.parent==dir,Scope::Global=>false};
    if !inside||!row.lower.contains(&filter)||request.hidden.contains(&row.entry.file.id)
     ||(!request.include_executables&&!row.entry.is_dir&&row.executable){continue}
    if !request.show_hidden&&(row.entry.details.attributes.unwrap_or(0)&2!=0
     ||(request.scope==Scope::Subtree&&self.ancestor_hidden(i,&dir,cancel)?)){continue}
    if selected.len()>=self.budgets.max_ordered_rows
     ||selected.len().checked_add(1).and_then(|n|n.checked_mul(size_of::<usize>())).is_none_or(|n|n>self.budgets.max_ordered_bytes){return Err("shadow ordered result budget".into())}
    selected.push(i);
   }
   let mut was_cancelled=false;let mut comparisons=0usize;
   selected.sort_unstable_by(|&a,&b|{
    comparisons=comparisons.wrapping_add(1);if comparisons&1023==0&&cancel(){was_cancelled=true;}
    // Continue a consistent comparator even after cancellation; reject entire result.
    let(a,b)=(&self.rows[a],&self.rows[b]);
    let group=match request.grouping{EntryGrouping::FoldersFirst=>b.entry.is_dir.cmp(&a.entry.is_dir),EntryGrouping::FilesFirst=>a.entry.is_dir.cmp(&b.entry.is_dir),EntryGrouping::Mixed=>std::cmp::Ordering::Equal};
    let primary=match request.sort.column{SortColumn::Size=>a.entry.size.min(i64::MAX as u64).cmp(&b.entry.size.min(i64::MAX as u64)),SortColumn::Modified=>a.entry.modified_ms.min(i64::MAX as u64).cmp(&b.entry.modified_ms.min(i64::MAX as u64)),_=>fm_directory::catalog::natural(&a.lower,&b.lower)};
    let primary=if request.sort.descending{primary.reverse()}else{primary};
    group.then(primary).then_with(||fm_directory::catalog::natural(&a.lower,&b.lower)).then_with(||a.text_key.cmp(&b.text_key)).then(a.id.cmp(&b.id))
   });
   if was_cancelled||cancel(){return Err(ProjectionError::Cancelled)}
   self.ordered=Some(Ordered{shape,indices:selected});
  }
  let order=self.ordered.as_ref().ok_or("shadow missing ordered result")?;
  let mut ids=Vec::new();let mut entries=Vec::new();
  for &i in order.indices.iter().skip(request.offset).take(request.limit){if cancel(){return Err(ProjectionError::Cancelled)}ids.push(self.rows[i].id);entries.push(self.rows[i].entry.clone());}
  if cancel(){return Err(ProjectionError::Cancelled)}Ok(CandidatePage{total:order.indices.len(),ids,entries})
 }
}

#[cfg(test)]
mod tests {
 use super::*;
 use crate::compact_contract_adapter::{CandidateRow,evaluate};
 use fm_query::{conditions::SearchQuery,ordering::SearchSort};
 fn root()->PathBuf{PathBuf::from(r"C:\shadow-only")}
 fn row(id:i64,name:&str,object:u64,dir:bool,hidden:bool)->(i64,Entry){(id,Entry{file:fm_contracts::LocatedFile{id:FileId{volume:1,object},path:root().join(name)},name:Path::new(name).file_name().unwrap().to_string_lossy().into_owned(),is_dir:dir,is_link:false,size:if dir{0}else{10},modified_ms:20,details:fm_contracts::EntryDetails{verification:fm_contracts::EntryVerification::DirectorySnapshot,created_ms:None,accessed_ms:None,attributes:Some(if hidden{2}else{0})}})}
 fn request()->QueryRequest{QueryRequest{smart:None,query:SearchQuery::default(),calendar:None,scope:Scope::Subtree,directory:root(),filter:String::new(),sort:SearchSort::default(),grouping:EntryGrouping::Mixed,show_hidden:false,hidden:Vec::new(),include_executables:true,offset:0,limit:200}}
 #[test]fn shadow_projection_matches_wide_hidden_hardlinks_and_pages(){
  let data=vec![row(40,"folder",8,true,false),row(70,r"folder\报告2.txt",9,false,false),row(12,"报告2.txt",9,false,false),row(5,".hidden",11,true,true),row(6,r".hidden\report.txt",12,false,false),row(99,"item10.exe",13,false,false),row(2,"item2.txt",14,false,false)];
  let wide:Vec<_>=data.iter().map(|(id,e)|CandidateRow{id:*id,entry:e.clone(),root:root(),epoch:1,refresh:0}).collect();
  let mut projection=GenerationProjection::build(data,root(),ProjectionBudgets::default(),&||false).unwrap();
  for column in [SortColumn::Name,SortColumn::Size,SortColumn::Modified]{for descending in [false,true]{for grouping in [EntryGrouping::Mixed,EntryGrouping::FoldersFirst,EntryGrouping::FilesFirst]{for scope in [Scope::Directory,Scope::Subtree]{for offset in [0,1,5,7]{
   let mut q=request();q.sort=SearchSort{column,descending};q.grouping=grouping;q.scope=scope;q.offset=offset;q.limit=2;q.include_executables=false;
   assert_eq!(projection.query(&q,&||false).unwrap(),evaluate(&wide,&[(root(),1)],&q).unwrap());
  }}}}}
 }
 #[test]fn shadow_shape_binds_every_non_page_field(){
  let q=request();let shape=QueryShape::new(&q).unwrap();let mut page=q.clone();page.offset=7;page.limit=3;assert!(shape.matches(&page));
  let mut changed=q.clone();changed.show_hidden=true;assert!(!shape.matches(&changed));changed=q.clone();changed.hidden.push(FileId{volume:1,object:4});assert!(!shape.matches(&changed));
  changed=q.clone();changed.filter="x".into();assert!(!shape.matches(&changed));changed=q.clone();changed.include_executables=false;assert!(!shape.matches(&changed));
  changed=q.clone();changed.sort.descending=true;assert!(!shape.matches(&changed));changed=q.clone();changed.directory=root().join("folder");assert!(!shape.matches(&changed));
 }
 #[test]fn shadow_budget_and_cancel_never_publish_partial_order(){
  let data=vec![row(1,"a",1,false,false),row(2,"b",2,false,false)];let mut b=ProjectionBudgets::default();b.max_rows=1;assert!(GenerationProjection::build(data.clone(),root(),b,&||false).is_err());
  b=ProjectionBudgets::default();b.max_ordered_rows=1;let mut p=GenerationProjection::build(data.clone(),root(),b,&||false).unwrap();assert!(p.query(&request(),&||false).is_err());assert!(p.ordered.is_none());
  let mut p=GenerationProjection::build(data,root(),ProjectionBudgets::default(),&||false).unwrap();assert!(p.query(&request(),&||true).is_err());assert!(p.ordered.is_none());
  assert_eq!(p.query(&request(),&||false).unwrap().total,2);assert!(p.query(&request(),&||true).is_err());assert!(p.ordered.is_none());
 }
 #[test]fn shadow_rejects_unsupported_and_duplicate_location_not_hardlink(){
  assert!(GenerationProjection::build(vec![row(1,"a",1,false,false),row(1,"b",1,false,false)],root(),ProjectionBudgets::default(),&||false).is_err());
  let mut q=request();q.query.text="something".into();assert!(QueryShape::new(&q).is_err());q=request();q.sort.column=SortColumn::FullPath;assert!(QueryShape::new(&q).is_err());
 }
 #[test]fn shadow_failed_verification_message_is_charged_not_ignored(){
  let mut data=row(1,"a",1,false,false);data.1.details.verification=EntryVerification::Failed("x".repeat(16*1024));
  let mut small=ProjectionBudgets::default();small.max_bytes=4096;
  assert!(matches!(GenerationProjection::build(vec![data.clone()],root(),small,&||false),Err(ProjectionError::Rejected(_))));
  let mut enough=small;enough.max_bytes=64*1024;
  let p=GenerationProjection::build(vec![data],root(),enough,&||false).unwrap();
  assert_eq!(p.row_count(),1);assert!(p.charged_bytes()>=16*1024);assert!(p.charged_bytes()<=enough.max_bytes);
 }

}