//! Query-local SQL pushdown. No persistent duplicate paths or result table.
//! AST semantics are supplied by the integration layer, not approximated here.
use super::*;
#[path="query_resolver.rs"] mod resolver;
pub use resolver::{Selector,LocatedIdentity,ResolveBudget,Resolved,ResolvedEntry,RESOLVE_BUDGET_EXCEEDED,MAX_RESOLVE_ENTRIES,MAX_RESOLVE_BYTES,is_budget_error,SymbolicSelection,ResolvedSelection,MAX_SYMBOLIC_PARTS};
use resolver::{Selection,SymbolicPrepared};
enum Output{Page,Resolve{selection:Selection,budget:ResolveBudget},Symbolic{selection:SymbolicPrepared,budget:Option<ResolveBudget>}}
use std::sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}};
#[cfg(test)] const PROGRESS_OPS:i32=1;
#[cfg(test)] thread_local!{static TEST_PROJECTED:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};}
#[cfg(not(test))] const PROGRESS_OPS:i32=1000;
pub type Cancellation=Arc<dyn Fn()->bool+Send+Sync>;
struct ProgressDisarm(Arc<AtomicBool>);
impl Drop for ProgressDisarm{fn drop(&mut self){self.0.store(false,Ordering::Release);}}
fn checkpoint(cancel:&Option<Cancellation>)->Result<()>{if cancel.as_ref().is_some_and(|c|c()){Err(Error::Cancelled(None))}else{Ok(())}}
// SQLite may overwrite a UDF failure with SQLITE_INTERRUPT. Keep the first
// original error for this query, including decoding/path/budget UDF errors.
type UdfFailure=Arc<Mutex<Option<rusqlite::Error>>>;
fn tracked<T>(failure:&UdfFailure,f:impl FnOnce()->rusqlite::Result<T>)->rusqlite::Result<T>{
 match f(){Ok(value)=>Ok(value),Err(error)=>{
  let message=error.to_string();let mut first=failure.lock().unwrap_or_else(|e|e.into_inner());
  if first.is_none(){*first=Some(error)}
  Err(rusqlite::Error::UserFunctionError(message.into()))
 }}
}
fn finish<T>(outcome:Result<T>,fired:bool,failure:&UdfFailure)->Result<T>{
 match outcome {
  Err(Error::Sql(e)) if matches!(&e,rusqlite::Error::SqliteFailure(code,_) if code.code==rusqlite::ErrorCode::OperationInterrupted)=>{
   if let Some(original)=failure.lock().unwrap_or_else(|e|e.into_inner()).take(){Err(Error::Sql(original))}
   else if fired{Err(Error::Cancelled(Some(e)))}else{Err(Error::Sql(e))}
  },
  other=>other, // In particular, never replace an I/O or rollback failure.
 }
}
use rusqlite::functions::FunctionFlags;
#[derive(Clone,Debug)]
pub struct Candidate {pub name:String,pub raw_name:Vec<u16>,pub file_id:[u8;16],pub is_dir:bool,pub size:u64,pub modified:u64,pub attributes:Option<u32>}
pub struct HiddenPlan {pub range:Arc<dyn Fn(&[u16])->Option<(Vec<u8>,Vec<u8>)>+Send+Sync>,pub key:Arc<dyn Fn(&[u16])->Vec<u8>+Send+Sync>}
pub struct Plan {
 pub cancellation:Option<Cancellation>,
 /// Full-path matcher; Candidate.raw_name remains the leaf.
 pub located_candidate:Option<Arc<dyn Fn(&Candidate,&[u16])->std::result::Result<bool,String>+Send+Sync>>,
 pub candidate:Arc<dyn Fn(&Candidate)->std::result::Result<bool,String>+Send+Sync>,
 pub path:Arc<dyn Fn(&[u16],usize,Option<usize>)->bool+Send+Sync>,
 pub hidden_ancestor:Option<HiddenPlan>,
 pub path_key:Arc<dyn Fn(&[u16])->Vec<u8>+Send+Sync>,
 pub natural:Arc<dyn Fn(&str,&str)->std::cmp::Ordering+Send+Sync>,
 pub column:Column,pub descending:bool,pub grouping:Grouping,pub offset:usize,pub limit:usize,
}
#[derive(Clone)]pub enum Column{Name,Size,Modified,Created,Accessed,Attributes,
 /// Bounded integration rank before grouping/primary, used identically for pages and captures.
 Ranked{primary:Box<Column>,key:Arc<dyn Fn(&str,bool,&[u8;16])->Vec<u8>+Send+Sync>},
 /// Integration-supplied text semantics; the core still owns SQL ordering.
 Text(Arc<dyn Fn(&[u16],&str)->String+Send+Sync>)}
#[derive(Clone,Copy)]pub enum Grouping{Mixed,FoldersFirst,FilesFirst}
#[derive(Debug)]pub struct SortedPage{pub total:usize,pub entries:Vec<Entry>}
fn udf(e:impl std::error::Error+Send+Sync+'static)->rusqlite::Error{rusqlite::Error::UserFunctionError(Box::new(e))}
fn words(v:Vec<u8>)->rusqlite::Result<Vec<u16>>{unpack(v).map_err(udf)}
pub(crate) const CTE:&str=r#"WITH RECURSIVE
 candidates AS MATERIALIZED (
  SELECT l.id,l.parent,l.name,l.display_name,o.file_id,o.is_dir,o.size,o.modified,o.created,o.accessed,o.attributes
  FROM locations l JOIN objects o ON o.id=l.object AND o.root=l.root
  WHERE l.root=?1 AND l.parent IS NOT NULL
    AND cq_match(l.display_name,l.name,o.file_id,o.is_dir,o.size,o.modified,o.attributes)
 ),
 paths(id,cursor,path,depth) AS (
  SELECT id,parent,name,0 FROM candidates
  UNION ALL
  SELECT b.id,p.parent,cq_join(CASE WHEN p.parent IS NULL THEN r.anchor ELSE p.name END,b.path,b.depth+1),b.depth+1
  FROM paths b CROSS JOIN locations p ON p.root=?1 AND p.id=b.cursor
  JOIN objects o ON o.root=p.root AND o.id=p.object JOIN roots r ON r.id=p.root
 ),
 matched AS (
  SELECT c.id,c.display_name,c.file_id,c.is_dir,c.size,c.modified,c.created,c.accessed,c.attributes,p.path
  FROM paths p JOIN candidates c ON c.id=p.id
  WHERE p.cursor IS NULL AND cq_path(p.path,p.depth,-1) AND cq_blocks_any(p.path)=0
    AND cq_located_match(c.display_name,c.name,c.file_id,c.is_dir,c.size,c.modified,c.attributes,p.path)
 ) "#;
impl Store{
 /// Published pointer, candidate/count/order/page and final projection share ONE
 /// read transaction. The caller cannot provide arbitrary SQL fragments.
 pub fn published_sorted(&mut self,token:&durable::PublishedToken,plan:Plan)->Result<SortedPage>{
  self.sorted_validated(token.generation,plan,Output::Page,|db|durable::current(db,token)).map(|r|SortedPage{total:r.total,entries:r.entries.into_iter().map(|r|r.entry).collect()})
 }
 pub fn observed_sorted(&mut self,token:&durable::observed::ObservedToken,plan:Plan)->Result<SortedPage>{
  let owner=self.session.clone();self.sorted_validated(token.generation(),plan,Output::Page,|db|durable::observed::current_observed(db,token,&owner)).map(|r|SortedPage{total:r.total,entries:r.entries.into_iter().map(|r|r.entry).collect()})
 }
 /// Resolves against the entire query in sort order, ignoring Plan offset/limit.
 /// Missing IDs/identities return a subset; the caller decides if that is acceptable.
 /// The current published/observed capability is revalidated in the same read TX.
 pub fn published_resolve(&mut self,token:&durable::PublishedToken,plan:Plan,selector:Selector,budget:ResolveBudget)->Result<Resolved>{
  let selection=Selection::new(selector,budget)?;
  self.sorted_validated(token.generation,plan,Output::Resolve{selection,budget},|db|durable::current(db,token)).map(|r|Resolved{total:r.total,entries:r.entries})
 }
 pub fn observed_resolve(&mut self,token:&durable::observed::ObservedToken,plan:Plan,selector:Selector,budget:ResolveBudget)->Result<Resolved>{
  let selection=Selection::new(selector,budget)?;let owner=self.session.clone();
  self.sorted_validated(token.generation(),plan,Output::Resolve{selection,budget},|db|durable::observed::current_observed(db,token,&owner)).map(|r|Resolved{total:r.total,entries:r.entries})
 }
 /// None counts only, with no Entry projection. Some bounds capture and rejects
 /// row overflow before projecting any Entry. No selection table is created.
 pub fn published_selection(&mut self,token:&durable::PublishedToken,plan:Plan,selection:SymbolicSelection,budget:Option<ResolveBudget>)->Result<ResolvedSelection>{
  let selection=SymbolicPrepared::new(selection,budget)?;
  self.sorted_validated(token.generation,plan,Output::Symbolic{selection,budget},|db|durable::current(db,token))
 }
 pub fn observed_selection(&mut self,token:&durable::observed::ObservedToken,plan:Plan,selection:SymbolicSelection,budget:Option<ResolveBudget>)->Result<ResolvedSelection>{
  let selection=SymbolicPrepared::new(selection,budget)?;let owner=self.session.clone();
  self.sorted_validated(token.generation(),plan,Output::Symbolic{selection,budget},|db|durable::observed::current_observed(db,token,&owner))
 }
 fn sorted_validated(&mut self,generation:i64,plan:Plan,output:Output,validate:impl FnOnce(&Connection)->Result<()>)->Result<ResolvedSelection>{
  if matches!(&output,Output::Page)&&(plan.limit==0||plan.limit>MAX_PAGE||plan.offset>i64::MAX as usize){return Err(Error::Invalid("sorted page bounds"))}
  let cancellation=plan.cancellation.clone();checkpoint(&cancellation)?;
  let flags=FunctionFlags::SQLITE_UTF8|FunctionFlags::SQLITE_DETERMINISTIC;
  let udf_failure:UdfFailure=Arc::new(Mutex::new(None));
  let errors=udf_failure.clone();
  let pred=plan.candidate;
  self.db.create_scalar_function("cq_match",7,flags,move|c|tracked(&errors,||{
   let id:Vec<u8>=c.get(2)?;
   let row=Candidate{name:c.get(0)?,raw_name:words(c.get(1)?)?,file_id:id.try_into().map_err(|_|udf(Error::Invalid("candidate identity length")))?,is_dir:c.get(3)?,size:number(c.get(4)?).map_err(udf)?,modified:number(c.get(5)?).map_err(udf)?,attributes:c.get(6)?};
   pred(&row).map_err(|s|rusqlite::Error::UserFunctionError(s.into()))
  }))?;
  let errors=udf_failure.clone();
  let located=plan.located_candidate;
  self.db.create_scalar_function("cq_located_match",8,flags,move|c|tracked(&errors,||{
   let Some(pred)=&located else{return Ok(true)};
   let id:Vec<u8>=c.get(2)?;
   let row=Candidate{name:c.get(0)?,raw_name:words(c.get(1)?)?,file_id:id.try_into().map_err(|_|udf(Error::Invalid("located candidate identity length")))?,is_dir:c.get(3)?,size:number(c.get(4)?).map_err(udf)?,modified:number(c.get(5)?).map_err(udf)?,attributes:c.get(6)?};
   pred(&row,&words(c.get(7)?)?).map_err(|s|rusqlite::Error::UserFunctionError(s.into()))
  }))?;
  let errors=udf_failure.clone();
  self.db.create_scalar_function("cq_join",3,flags,move|c|tracked(&errors,||{
   let mut a=words(c.get(0)?)?;let b=words(c.get(1)?)?;let depth:i64=c.get(2)?;
   if depth>MAX_DEPTH as i64{return Err(udf(Error::Invalid("query path depth")))}
   if a.last()!=Some(&92){a.push(92)}a.extend(b);
   if a.len()>MAX_PATH_UNITS{return Err(udf(Error::Invalid("query path length")))}Ok(pack(&a))
  }))?;
  let errors=udf_failure.clone();
  let path=plan.path;
  self.db.create_scalar_function("cq_path",3,flags,move|c|tracked(&errors,||{let p=words(c.get(0)?)?;let d:i64=c.get(1)?;let h:i64=c.get(2)?;Ok(path(&p,d as usize,(h>=0).then_some(h as usize)))}))?;
  let hidden=plan.hidden_ancestor;
  let path_key=plan.path_key;
  let errors=udf_failure.clone();
  self.db.create_scalar_function("cq_key",1,flags,move|c|tracked(&errors,||Ok(path_key(&words(c.get(0)?)?))))?;
  let errors=udf_failure.clone();
  self.db.create_scalar_function("cq_lower",1,flags,move|c|tracked(&errors,||Ok(c.get::<String>(0)?.to_lowercase())))?;
  let errors=udf_failure.clone();
  self.db.create_scalar_function("cq_number",1,flags,move|c|tracked(&errors,||Ok(number(c.get(0)?).map_err(udf)?.min(i64::MAX as u64) as i64)))?;
  let errors=udf_failure.clone();
  // Match SQLite json_extract's integer/real values for optional u64 details,
  // unlike size/modified which the existing wide schema clamps to i64.
  self.db.create_scalar_function("cq_optional_number",1,flags,move|c|tracked(&errors,||{
   use rusqlite::types::Value;
   Ok(match c.get::<Option<Vec<u8>>>(0)? {
    None=>Value::Null,
    Some(bytes)=>{let n=number(bytes).map_err(udf)?;if n<=i64::MAX as u64{Value::Integer(n as i64)}else{Value::Real(n as f64)}}
   })
  }))?;
  let errors=udf_failure.clone();
  let (column,rank)=match plan.column {Column::Ranked{primary,key}=>(*primary,Some(key)),column=>(column,None)};
  let has_rank=rank.is_some();
  let rank_errors=udf_failure.clone();
  self.db.create_scalar_function("cq_rank",3,flags,move|c|tracked(&rank_errors,||{
   let id:Vec<u8>=c.get(2)?;let id:[u8;16]=id.try_into().map_err(|_|udf(Error::Invalid("rank identity length")))?;
   let name:String=c.get(0)?;let is_dir:bool=c.get(1)?;
   Ok(rank.as_ref().map_or_else(Vec::new,|key|key(&name,is_dir,&id)))
  }))?;
  let text_key=match &column{Column::Text(key)=>Some(key.clone()),_=>None};
  self.db.create_scalar_function("cq_sort_text",2,flags,move|c|tracked(&errors,||{
   Ok(match &text_key{Some(key)=>key(&words(c.get(0)?)?,&c.get::<String>(1)?),None=>String::new()})
  }))?;
  let natural=plan.natural;self.db.create_collation("CQ_NATURAL",move|a,b|natural(a,b))?;
  let group=match plan.grouping{Grouping::Mixed=>"",Grouping::FoldersFirst=>"is_dir DESC,",Grouping::FilesFirst=>"is_dir ASC,"};
  let (primary,nullable)=match column{
   Column::Name=>("cq_lower(display_name) COLLATE CQ_NATURAL",false),Column::Size=>("cq_number(size)",false),Column::Modified=>("cq_number(modified)",false),
   Column::Created=>("cq_optional_number(created)",true),Column::Accessed=>("cq_optional_number(accessed)",true),Column::Attributes=>("attributes",true),
   Column::Ranked{..}=>return Err(Error::Invalid("nested rank column")),
   Column::Text(_)=>("cq_sort_text(path,display_name) COLLATE CQ_NATURAL",false),
  };
  let nulls=if nullable{format!("{primary} IS NULL ASC,")}else{String::new()};
  let direction=if plan.descending{"DESC"}else{"ASC"};
  let rank=if has_rank{"cq_rank(display_name,is_dir,file_id) ASC,"}else{""};
  let count=format!("{CTE} SELECT count(*) FROM matched");
  let page=format!("{CTE} SELECT id FROM matched ORDER BY {rank}{group}{nulls}{primary} {direction},cq_lower(display_name) COLLATE CQ_NATURAL,cq_key(path),id LIMIT ?2 OFFSET ?3");
  let resolve=format!("{CTE} SELECT id,path FROM matched ORDER BY {rank}{group}{nulls}{primary} {direction},cq_lower(display_name) COLLATE CQ_NATURAL,cq_key(path),id");
  run(&mut self.db,false,|db|{
   // Body-local RAII disarms before run() commits/rolls back, even on unwind.
   // This drop does not issue SQL or reset a guard after Unknown.
   let armed=Arc::new(AtomicBool::new(true));let fired=Arc::new(AtomicBool::new(false));
   let disarm=ProgressDisarm(armed.clone());
   if let Some(cancel)=cancellation.clone(){let seen=fired.clone();let errors=udf_failure.clone();db.progress_handler(PROGRESS_OPS,Some(move||{
    if !armed.load(Ordering::Acquire)||errors.lock().unwrap_or_else(|e|e.into_inner()).is_some(){return false}
    if cancel(){seen.store(true,Ordering::Release);true}else{false}
   }))?;}
   let outcome=(||->Result<ResolvedSelection>{
   checkpoint(&cancellation)?;validate(db)?;
   // Build only hidden paths once, in this same published snapshot. Bound the
   // aggregate allocation; this is not an unbounded full-Entry projection.
   let mut hidden_paths:Vec<(Vec<u8>,Vec<u8>)>=Vec::new();let mut hidden_bytes=0usize;
   if let Some(hidden_plan)=&hidden{
    let sql="WITH RECURSIVE h(cursor,path,depth) AS (SELECT l.parent,l.name,0 FROM locations l JOIN objects o ON o.id=l.object AND o.root=l.root WHERE l.root=?1 AND l.parent IS NOT NULL AND (coalesce(o.attributes,0)&2)!=0 UNION ALL SELECT p.parent,cq_join(CASE WHEN p.parent IS NULL THEN r.anchor ELSE p.name END,h.path,h.depth+1),h.depth+1 FROM h CROSS JOIN locations p ON p.root=?1 AND p.id=h.cursor JOIN roots r ON r.id=p.root) SELECT path FROM h WHERE cursor IS NULL";
    let mut q=db.prepare(sql)?;let mut rows=q.query([generation])?;
    while let Some(row)=rows.next()?{checkpoint(&cancellation)?;let value=unpack(row.get(0)?)?;if let Some((lo,hi))=(hidden_plan.range)(&value){hidden_bytes=hidden_bytes.checked_add(lo.len()+hi.len()+std::mem::size_of::<(Vec<u8>,Vec<u8>)>()).ok_or(Error::Invalid("hidden query budget overflow"))?;if hidden_bytes>MAX_PAGE_BYTES{return Err(Error::Invalid("hidden query key budget exceeded"))}hidden_paths.push((lo,hi))}}
   }
   let errors=udf_failure.clone();
   db.create_scalar_function("cq_blocks_any",1,flags,move|c|tracked(&errors,||{if hidden_paths.is_empty(){return Ok(false)}let path=words(c.get(0)?)?;let key=(hidden.as_ref().unwrap().key)(&path);Ok(hidden_paths.iter().any(|(lo,hi)|key>=*lo&&key<*hi))}))?;
   checkpoint(&cancellation)?;
   let total:i64=db.query_row(&count,[generation],|r|r.get(0))?;
   checkpoint(&cancellation)?;
   let total=usize::try_from(total).map_err(|_|Error::Invalid("query count overflow"))?;
   // Keep only bounded selected IDs/ordinals. The ordered stream itself is not
   // materialized in Rust. SQLite sorting/TEMP and full-query work remain governed
   // by the existing admission/cancellation policy, not this payload budget.
   let mut selected_count=None;
   let ids=match &output{
    Output::Page=>{let mut q=db.prepare(&page)?;let mut rows=q.query(params![generation,plan.limit as i64,plan.offset as i64])?;let mut ids=Vec::new();while let Some(r)=rows.next()?{checkpoint(&cancellation)?;ids.push((plan.offset+ids.len(),r.get::<_,i64>(0)?))}ids},
    Output::Resolve{selection:Selection::Ordinals{start,end},..}=>{
     // Ordinal ranges use the existing ordered LIMIT/OFFSET SQL. SQLite may
     // still sort the full query, but Rust never streams the discarded rows.
     let mut q=db.prepare(&page)?;let mut rows=q.query(params![generation,(end-start) as i64,*start as i64])?;let mut ids=Vec::new();
     while let Some(r)=rows.next()?{checkpoint(&cancellation)?;ids.push((*start+ids.len(),r.get::<_,i64>(0)?))}ids
    },
    Output::Symbolic{selection,budget}=>{
     let mut q=db.prepare(&resolve)?;let mut rows=q.query([generation])?;let mut ids=Vec::new();let mut ordinal=0usize;let mut selected=0usize;
     while let Some(r)=rows.next()?{
      checkpoint(&cancellation)?;let id=r.get::<_,i64>(0)?;
      if selection.wants(ordinal,id){
       selected=selected.checked_add(1).ok_or_else(resolver::budget_error)?;
       if let Some(b)=budget{if selected>b.max_entries{return Err(resolver::budget_error())}ids.push((ordinal,id));}
      }
      ordinal=ordinal.checked_add(1).ok_or(Error::Invalid("query ordinal overflow"))?;
     }
     if ordinal!=total{return Err(Error::Invalid("query membership changed within selection"))}selected_count=Some(selected);ids
    },
    Output::Resolve{selection,budget}=>{
     let mut q=db.prepare(&resolve)?;let mut rows=q.query([generation])?;let mut ids=Vec::new();let mut ordinal=0usize;
     while let Some(r)=rows.next()?{
      checkpoint(&cancellation)?;let id=r.get::<_,i64>(0)?;
      if selection.wants(ordinal,id,||unpack(r.get(1)?))?{
       if ids.len()>=budget.max_entries{return Err(resolver::budget_error())}ids.push((ordinal,id));
      }
      ordinal=ordinal.checked_add(1).ok_or(Error::Invalid("query ordinal overflow"))?;
     }
     if ordinal!=total{return Err(Error::Invalid("query membership changed within resolver"))}ids
    }
   };
   // No nested SQL with active Rows under guarded connection.
   let mut entries=Vec::with_capacity(ids.len());let mut bytes=0usize;
   for (ordinal,id) in ids{
    #[cfg(test)] TEST_PROJECTED.with(|count|count.set(count.get()+1));
    let e=project_checked(db,generation,id,&||checkpoint(&cancellation))?;
    if let Output::Resolve{selection,..}=&output{if !selection.accepts(&e){continue}}
    let size=e.path.len()*2+e.name.len()*2+e.display_name.len()+match &e.verification{Verification::Failed(s)=>s.len(),_=>0}+std::mem::size_of::<Entry>();
    match &output{
     Output::Page=>{bytes=bytes.checked_add(size).ok_or(Error::Invalid("sorted page overflow"))?;if bytes>MAX_PAGE_BYTES{return Err(Error::Invalid("sorted page payload budget"))}},
     Output::Resolve{budget,..}|Output::Symbolic{budget:Some(budget),..}=>{bytes=bytes.checked_add(size+std::mem::size_of::<usize>()).ok_or_else(resolver::budget_error)?;if bytes>budget.max_bytes{return Err(resolver::budget_error())}},
     Output::Symbolic{budget:None,..}=>return Err(Error::Invalid("count-only selection unexpectedly projected")),
    }
    entries.push(ResolvedEntry{ordinal,entry:e});
   }
   checkpoint(&cancellation)?;
   Ok(ResolvedSelection{total,selected:selected_count.unwrap_or(entries.len()),entries})
   })();
   drop(disarm); // precedes transaction cleanup, including known cancellation
   finish(outcome,fired.load(Ordering::Acquire),&udf_failure)
  })
 }
}

#[cfg(test)]
mod failure_priority_tests {
 use super::*;
 #[test]
 fn q2_udf_original_wins_over_sqlite_interrupt_but_not_io(){
  let failure:UdfFailure=Arc::new(Mutex::new(None));
  let _:rusqlite::Result<()>=tracked(&failure,||Err(rusqlite::Error::UserFunctionError("original decoding failure".into())));
  let interrupt=rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_INTERRUPT),Some("overwritten".into()));
  let e=finish::<()>(Err(Error::Sql(interrupt)),true,&failure).unwrap_err();
  assert!(!e.is_cancelled());assert!(matches!(e,Error::Sql(rusqlite::Error::UserFunctionError(_))));
  let _:rusqlite::Result<()>=tracked(&failure,||Err(rusqlite::Error::InvalidQuery));
  let io=rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_IOERR),None);
  let e=finish::<()>(Err(Error::Sql(io)),true,&failure).unwrap_err();
  assert!(matches!(e,Error::Sql(rusqlite::Error::SqliteFailure(code,_)) if code.code==rusqlite::ErrorCode::SystemIoFailure));
 }
 #[test]
 fn q2_udf_latch_retains_first_failure_and_success_does_not_clear_it(){
  let failure:UdfFailure=Arc::new(Mutex::new(None));
  let _:rusqlite::Result<()>=tracked(&failure,||Err(rusqlite::Error::UserFunctionError("first".into())));
  let _:rusqlite::Result<()>=tracked(&failure,||Err(rusqlite::Error::UserFunctionError("second".into())));
  assert_eq!(tracked(&failure,||Ok(7)).unwrap(),7);
  assert_eq!(failure.lock().unwrap().as_ref().unwrap().to_string(),"first");
 }
}

#[cfg(test)]
#[path="query_resolver_tests.rs"] mod resolver_tests;

#[cfg(test)]
#[path="symbolic_selection_tests.rs"] mod symbolic_tests;

/// Internal fixed-query executor within the caller's already-owned transaction.
/// No BEGIN/COMMIT, no arbitrary public SQL, and progress disarms before cleanup.
pub(crate) struct QueryProgram{pub(crate) cte:String,pub(crate) order:String,pub(crate) count:String}
pub(crate) fn with_query_in_tx<T>(db:&Connection,generation:i64,plan:Plan,cte:Option<String>,validate:impl FnOnce(&Connection)->Result<()>,execute:impl FnOnce(&Connection,&QueryProgram,&Option<Cancellation>)->Result<T>)->Result<T>{
  let cancellation=plan.cancellation.clone();checkpoint(&cancellation)?;
  let flags=FunctionFlags::SQLITE_UTF8|FunctionFlags::SQLITE_DETERMINISTIC;
  let udf_failure:UdfFailure=Arc::new(Mutex::new(None));
  let errors=udf_failure.clone();
  let pred=plan.candidate;
  db.create_scalar_function("cq_match",7,flags,move|c|tracked(&errors,||{
   let id:Vec<u8>=c.get(2)?;
   let row=Candidate{name:c.get(0)?,raw_name:words(c.get(1)?)?,file_id:id.try_into().map_err(|_|udf(Error::Invalid("candidate identity length")))?,is_dir:c.get(3)?,size:number(c.get(4)?).map_err(udf)?,modified:number(c.get(5)?).map_err(udf)?,attributes:c.get(6)?};
   pred(&row).map_err(|s|rusqlite::Error::UserFunctionError(s.into()))
  }))?;
  let errors=udf_failure.clone();
  let located=plan.located_candidate;
  db.create_scalar_function("cq_located_match",8,flags,move|c|tracked(&errors,||{
   let Some(pred)=&located else{return Ok(true)};
   let id:Vec<u8>=c.get(2)?;
   let row=Candidate{name:c.get(0)?,raw_name:words(c.get(1)?)?,file_id:id.try_into().map_err(|_|udf(Error::Invalid("located candidate identity length")))?,is_dir:c.get(3)?,size:number(c.get(4)?).map_err(udf)?,modified:number(c.get(5)?).map_err(udf)?,attributes:c.get(6)?};
   pred(&row,&words(c.get(7)?)?).map_err(|s|rusqlite::Error::UserFunctionError(s.into()))
  }))?;
  let errors=udf_failure.clone();
  db.create_scalar_function("cq_join",3,flags,move|c|tracked(&errors,||{
   let mut a=words(c.get(0)?)?;let b=words(c.get(1)?)?;let depth:i64=c.get(2)?;
   if depth>MAX_DEPTH as i64{return Err(udf(Error::Invalid("query path depth")))}
   if a.last()!=Some(&92){a.push(92)}a.extend(b);
   if a.len()>MAX_PATH_UNITS{return Err(udf(Error::Invalid("query path length")))}Ok(pack(&a))
  }))?;
  let errors=udf_failure.clone();
  let path=plan.path;
  db.create_scalar_function("cq_path",3,flags,move|c|tracked(&errors,||{let p=words(c.get(0)?)?;let d:i64=c.get(1)?;let h:i64=c.get(2)?;Ok(path(&p,d as usize,(h>=0).then_some(h as usize)))}))?;
  let hidden=plan.hidden_ancestor;
  let path_key=plan.path_key;
  let errors=udf_failure.clone();
  db.create_scalar_function("cq_key",1,flags,move|c|tracked(&errors,||Ok(path_key(&words(c.get(0)?)?))))?;
  let errors=udf_failure.clone();
  db.create_scalar_function("cq_lower",1,flags,move|c|tracked(&errors,||Ok(c.get::<String>(0)?.to_lowercase())))?;
  let errors=udf_failure.clone();
  db.create_scalar_function("cq_number",1,flags,move|c|tracked(&errors,||Ok(number(c.get(0)?).map_err(udf)?.min(i64::MAX as u64) as i64)))?;
  let errors=udf_failure.clone();
  // Match SQLite json_extract's integer/real values for optional u64 details,
  // unlike size/modified which the existing wide schema clamps to i64.
  db.create_scalar_function("cq_optional_number",1,flags,move|c|tracked(&errors,||{
   use rusqlite::types::Value;
   Ok(match c.get::<Option<Vec<u8>>>(0)? {
    None=>Value::Null,
    Some(bytes)=>{let n=number(bytes).map_err(udf)?;if n<=i64::MAX as u64{Value::Integer(n as i64)}else{Value::Real(n as f64)}}
   })
  }))?;
  let errors=udf_failure.clone();
  let (column,rank)=match plan.column {Column::Ranked{primary,key}=>(*primary,Some(key)),column=>(column,None)};
  let has_rank=rank.is_some();
  let rank_errors=udf_failure.clone();
  db.create_scalar_function("cq_rank",3,flags,move|c|tracked(&rank_errors,||{
   let id:Vec<u8>=c.get(2)?;let id:[u8;16]=id.try_into().map_err(|_|udf(Error::Invalid("rank identity length")))?;
   let name:String=c.get(0)?;let is_dir:bool=c.get(1)?;
   Ok(rank.as_ref().map_or_else(Vec::new,|key|key(&name,is_dir,&id)))
  }))?;
  let text_key=match &column{Column::Text(key)=>Some(key.clone()),_=>None};
  db.create_scalar_function("cq_sort_text",2,flags,move|c|tracked(&errors,||{
   Ok(match &text_key{Some(key)=>key(&words(c.get(0)?)?,&c.get::<String>(1)?),None=>String::new()})
  }))?;
  let natural=plan.natural;db.create_collation("CQ_NATURAL",move|a,b|natural(a,b))?;
  let group=match plan.grouping{Grouping::Mixed=>"",Grouping::FoldersFirst=>"is_dir DESC,",Grouping::FilesFirst=>"is_dir ASC,"};
  let (primary,nullable)=match column{
   Column::Name=>("cq_lower(display_name) COLLATE CQ_NATURAL",false),Column::Size=>("cq_number(size)",false),Column::Modified=>("cq_number(modified)",false),
   Column::Created=>("cq_optional_number(created)",true),Column::Accessed=>("cq_optional_number(accessed)",true),Column::Attributes=>("attributes",true),
   Column::Ranked{..}=>return Err(Error::Invalid("nested rank column")),
   Column::Text(_)=>("cq_sort_text(path,display_name) COLLATE CQ_NATURAL",false),
  };
  let nulls=if nullable{format!("{primary} IS NULL ASC,")}else{String::new()};
  let direction=if plan.descending{"DESC"}else{"ASC"};
  let cte=cte.unwrap_or_else(||CTE.to_string());
  let rank=if has_rank{"cq_rank(display_name,is_dir,file_id) ASC,"}else{""};
  let count=format!("{cte} SELECT count(*) FROM matched");
  let page=format!("{cte} SELECT id FROM matched ORDER BY {rank}{group}{nulls}{primary} {direction},cq_lower(display_name) COLLATE CQ_NATURAL,cq_key(path),id LIMIT ?2 OFFSET ?3");
  let resolve=format!("{cte} SELECT id,path FROM matched ORDER BY {rank}{group}{nulls}{primary} {direction},cq_lower(display_name) COLLATE CQ_NATURAL,cq_key(path),id");
  let order=format!("{rank}{group}{nulls}{primary} {direction},cq_lower(display_name) COLLATE CQ_NATURAL,cq_key(path),id");
   // Body-local RAII disarms before run() commits/rolls back, even on unwind.
   // This drop does not issue SQL or reset a guard after Unknown.
   let armed=Arc::new(AtomicBool::new(true));let fired=Arc::new(AtomicBool::new(false));
   let disarm=ProgressDisarm(armed.clone());
   if let Some(cancel)=cancellation.clone(){let seen=fired.clone();let errors=udf_failure.clone();db.progress_handler(PROGRESS_OPS,Some(move||{
    if !armed.load(Ordering::Acquire)||errors.lock().unwrap_or_else(|e|e.into_inner()).is_some(){return false}
    if cancel(){seen.store(true,Ordering::Release);true}else{false}
   }))?;}
   let outcome=(||->Result<T>{
   checkpoint(&cancellation)?;validate(db)?;
   // Build only hidden paths once, in this same published snapshot. Bound the
   // aggregate allocation; this is not an unbounded full-Entry projection.
   let mut hidden_paths:Vec<(Vec<u8>,Vec<u8>)>=Vec::new();let mut hidden_bytes=0usize;
   if let Some(hidden_plan)=&hidden{
    let sql="WITH RECURSIVE h(cursor,path,depth) AS (SELECT l.parent,l.name,0 FROM locations l JOIN objects o ON o.id=l.object AND o.root=l.root WHERE l.root=?1 AND l.parent IS NOT NULL AND (coalesce(o.attributes,0)&2)!=0 UNION ALL SELECT p.parent,cq_join(CASE WHEN p.parent IS NULL THEN r.anchor ELSE p.name END,h.path,h.depth+1),h.depth+1 FROM h CROSS JOIN locations p ON p.root=?1 AND p.id=h.cursor JOIN roots r ON r.id=p.root) SELECT path FROM h WHERE cursor IS NULL";
    let mut q=db.prepare(sql)?;let mut rows=q.query([generation])?;
    while let Some(row)=rows.next()?{checkpoint(&cancellation)?;let value=unpack(row.get(0)?)?;if let Some((lo,hi))=(hidden_plan.range)(&value){hidden_bytes=hidden_bytes.checked_add(lo.len()+hi.len()+std::mem::size_of::<(Vec<u8>,Vec<u8>)>()).ok_or(Error::Invalid("hidden query budget overflow"))?;if hidden_bytes>MAX_PAGE_BYTES{return Err(Error::Invalid("hidden query key budget exceeded"))}hidden_paths.push((lo,hi))}}
   }
   let errors=udf_failure.clone();
   db.create_scalar_function("cq_blocks_any",1,flags,move|c|tracked(&errors,||{if hidden_paths.is_empty(){return Ok(false)}let path=words(c.get(0)?)?;let key=(hidden.as_ref().unwrap().key)(&path);Ok(hidden_paths.iter().any(|(lo,hi)|key>=*lo&&key<*hi))}))?;
   checkpoint(&cancellation)?;
   let result=execute(db,&QueryProgram{cte,order,count},&cancellation)?;
   checkpoint(&cancellation)?;Ok(result)
  })();
  drop(disarm);finish(outcome,fired.load(Ordering::Acquire),&udf_failure)
}

pub(crate) fn install_selection_predicate(db:&Connection,input:SymbolicSelection)->Result<()>{
 let prepared=SymbolicPrepared::new(input,None)?;
 db.create_scalar_function("cq_selected",2,FunctionFlags::SQLITE_UTF8|FunctionFlags::SQLITE_DETERMINISTIC,move|c|{
  let ordinal:i64=c.get(0)?;let id:i64=c.get(1)?;
  Ok(ordinal>=0&&prepared.wants(ordinal as usize,id))
 })?;Ok(())
}

pub(crate) fn cancellable_in_tx<T>(db:&Connection,cancel:Option<Cancellation>,body:impl FnOnce()->Result<T>)->Result<T>{
 checkpoint(&cancel)?;let armed=Arc::new(AtomicBool::new(true));let fired=Arc::new(AtomicBool::new(false));let disarm=ProgressDisarm(armed.clone());let errors:UdfFailure=Arc::new(Mutex::new(None));
 if let Some(check)=cancel.clone(){let seen=fired.clone();db.progress_handler(PROGRESS_OPS,Some(move||{if !armed.load(Ordering::Acquire){return false}if check(){seen.store(true,Ordering::Release);true}else{false}}))?;}
 let outcome=(||{let value=body()?;checkpoint(&cancel)?;Ok(value)})();drop(disarm);finish(outcome,fired.load(Ordering::Acquire),&errors)
}
