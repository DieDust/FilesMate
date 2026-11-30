//! Concrete candidate integration of guarded SQLite, actual-allocation VFS and
//! FilesMate schema policy. No production files/caps are modified by this crate.
use std::{collections::{BTreeSet,BTreeMap},path::{Path,PathBuf},sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU64,Ordering}},thread::ThreadId};
use crate::guarded_sql::{Admission,Connection,OperationKind,WriteRequest,MeasuredWork,WorkTarget,MeasuredPreflightError};
use crate::capacity_space as space;
use space::{Sampler,Binding,Volume,Error as SpaceError,DbState,Journal,Kind,TempPlan,Allocation};
use rusqlite::{OpenFlags,hooks::{AuthAction as A,AuthContext,Authorization as Auth}};
pub mod bundled;
pub mod callers;
#[cfg(any(test,feature="experimental-compact-index"))]
pub mod compact;
pub use callers::{open_for_cache,register_bundled};
#[cfg(windows)]pub use callers::open_planned_for_cache;
pub const FLOOR:u64=64*1024*1024;
pub const RECOVERY_FLOOR:u64=4*1024*1024;
pub const UNIT:u64=64*1024;
pub const MAIN_SCHEMA:&str=include_str!("../storage_schema.sql");
pub const TEMP_SCHEMA:&str="CREATE TEMP TABLE results(session INTEGER,ordinal INTEGER,id INTEGER,PRIMARY KEY(session,ordinal)); CREATE TEMP TABLE selected(session INTEGER,id INTEGER,PRIMARY KEY(session,id)); CREATE INDEX temp.results_identity ON results(session,id);";
pub const MFT_SCHEMA:&str="CREATE TABLE node(id INTEGER PRIMARY KEY,parent INTEGER NOT NULL,name BLOB NOT NULL,attrs INTEGER NOT NULL);CREATE INDEX node_parent ON node(parent);CREATE TABLE resolved(id INTEGER PRIMARY KEY,path BLOB NOT NULL,traverse INTEGER NOT NULL)";
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum Role{Main,Mft,ReadOnlyCatalog}
#[derive(Clone,Copy,Debug)]pub enum Work{
 Entries{encoded:space::known_schema::EncodedWork,fts_pages:u64},
 Mft{encoded:space::known_schema::EncodedWork,resolving:bool},
 Maintenance{old_encoded_bytes:u64},
}
#[derive(Clone)]struct SharedSampler(Arc<Mutex<Box<dyn Sampler+Send>>>);
impl Sampler for SharedSampler{
 fn bind(&mut self,p:&Path)->Result<Binding,SpaceError>{self.0.lock().map_err(|_|SpaceError::Invalid("sampler poisoned"))?.bind(p)}
 fn available(&mut self,v:&Volume)->Result<u64,SpaceError>{self.0.lock().map_err(|_|SpaceError::Invalid("sampler poisoned"))?.available(v)}
}
fn err(e:impl std::fmt::Debug)->String{format!("{e:?}")}
fn sqlerr(e:impl Into<String>)->rusqlite::Error{rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ABORT),Some(e.into()))}
fn length(p:&Path)->Result<u64,String>{match std::fs::metadata(p){Ok(m)if m.is_file()=>Ok(m.len()),Ok(_)=>Err("not an ordinary file".into()),Err(e)if e.kind()==std::io::ErrorKind::NotFound=>Ok(0),Err(e)=>Err(e.to_string())}}
fn side(p:&Path,s:&str)->PathBuf{let mut n=p.as_os_str().to_os_string();n.push(s);n.into()}
/// Uses the actual VFS registration, not a boolean claiming protection exists.
pub struct Factory{vfs:String,temp:PathBuf,sampler:SharedSampler,native_capacity:bool}
impl Factory{
 #[cfg(windows)]pub fn windows(owned_temp:&Path)->Result<Self,String>{Self::build(owned_temp,Box::new(space::windows::WindowsSampler),true)}
 /// Also usable for deterministic Linux fixtures. Supplying fake space samples
 /// is test injection, never evidence of actual Windows capacity.
 #[cfg(any(test,feature="test-sampler"))]
 pub fn with_sampler(owned_temp:&Path,sampler:Box<dyn Sampler+Send>)->Result<Self,String>{Self::build(owned_temp,sampler,false)}
 #[cfg_attr(not(any(windows,test,feature="test-sampler")),allow(dead_code))]
 fn build(owned_temp:&Path,sampler:Box<dyn Sampler+Send>,native_capacity:bool)->Result<Self,String>{
  static NEXT:AtomicU64=AtomicU64::new(0);
  let temp=owned_temp.canonicalize().map_err(|e|e.to_string())?;
  let sampler=SharedSampler(Arc::new(Mutex::new(sampler)));
  let vfs=format!("filesmate-capacity-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::SeqCst));
  crate::capacity_vfs::register(&vfs,&temp,Box::new(sampler.clone()),FLOOR,RECOVERY_FLOOR,UNIT)?;
  Ok(Self{vfs,temp,sampler,native_capacity})
 }
 pub fn open_index(&self,path:&Path,role:Role)->rusqlite::Result<Opened>{
  if !path.is_absolute(){return Err(sqlerr("absolute bound index path required"))}
  let policy=Arc::new(Policy::new(path.to_path_buf(),role,self.vfs.clone(),self.temp.clone(),self.sampler.clone(),self.native_capacity));
  let flags=if role==Role::ReadOnlyCatalog{OpenFlags::SQLITE_OPEN_READ_ONLY}else{OpenFlags::SQLITE_OPEN_READ_WRITE|OpenFlags::SQLITE_OPEN_CREATE};
  let db=Connection::open_with_flags_and_vfs_and_admission(path,flags,&self.vfs,policy.clone())?;
  if role==Role::ReadOnlyCatalog{db.execute_batch("PRAGMA temp_store=MEMORY")?;}
  // Persistent configuration follows the existing schema/identity admission.
  Ok(Opened{db,policy})
 }
 /// Private mode never registers/opens a disk database or samples disk capacity.
 pub fn private_memory()->rusqlite::Result<Connection>{Connection::open_in_memory()}
}
pub struct Opened{pub db:Connection,pub policy:Arc<Policy>}
impl Opened{
 /// Scope the aggregate measured work over prepare, BEGIN and all statements.
 /// Drop restores the policy even on panic. The connection remains actor-owned.
 pub fn with_work<T>(&self,work:Work,f:impl FnOnce(&Connection)->rusqlite::Result<T>)->rusqlite::Result<T>{
  let _scope=self.policy.scope_work(work).map_err(sqlerr)?;f(&self.db)
 }
 /// Explicit deployment hook: obtain suggested emergency cap without changing
 /// PRAGMA or metadata. Caller performs existing storage_budget revision/update
 /// protocol. None saved policy means automatic legacy default; Some always wins.
 pub fn suggested_main_cap(&self,saved_user_pages:Option<u64>)->rusqlite::Result<u64>{
  let pages=self.db.query_row("PRAGMA main.page_count",[],|r|r.get::<_,u64>(0))?;
  let size=self.db.query_row("PRAGMA main.page_size",[],|r|r.get::<_,u64>(0))?;
  let mut sample=self.policy.sampler.clone();let b=sample.bind(&self.policy.path).map_err(|e|sqlerr(err(e)))?;
  let available=sample.available(&b.volume).map_err(|e|sqlerr(err(e)))?;
  // WAL/checkpoint/TEMP all still guarded; retain one current-footprint pass as
  // secondary emergency-cap headroom rather than grant all free bytes to main.
  let others=pages.checked_mul(size).ok_or_else(||sqlerr("cap overflow"))?;
  space::io_guard::emergency_main_pages(pages,size,available,FLOOR,others,saved_user_pages).map_err(|e|sqlerr(err(e)))
 }
}
pub struct Policy{path:PathBuf,role:Role,vfs:String,temp:PathBuf,sampler:SharedSampler,
 scripts:Mutex<BTreeSet<String>>,tables:Mutex<BTreeSet<String>>,schema:AtomicBool,native_capacity:bool,
 work:Mutex<Option<(ThreadId,Work,bool,u64)>>,
 measured:Arc<Mutex<Option<MeasuredScope>>>,current:Mutex<Option<(String,OperationKind)>>,range_sql:Mutex<BTreeMap<String,u8>>}
struct MeasuredScope{owner:ThreadId,work:MeasuredWork,remaining:BTreeSet<(String,String)>,admitted:bool}
struct MeasuredLease(Arc<Mutex<Option<MeasuredScope>>>);
impl Drop for MeasuredLease{fn drop(&mut self){if let Ok(mut slot)=self.0.lock(){*slot=None;}}}
pub struct WorkScope{policy:Arc<Policy>}
impl Drop for WorkScope{fn drop(&mut self){if let Ok(mut p)=self.policy.work.lock(){*p=None;}}}
impl Policy{
 pub fn scope_work(self:&Arc<Self>,work:Work)->Result<WorkScope,String>{
  let mut slot=self.work.lock().map_err(|_|"work plan poisoned")?;
  if slot.is_some(){return Err("nested work plan".into())}let calls=match work{Work::Entries{encoded,..} if encoded.rows>0&&encoded.rows<=128=>encoded.rows*3,Work::Entries{..}=>return Err("entry work requires 1..128 measured rows".into()),_=>0};
  *slot=Some((std::thread::current().id(),work,false,calls));
  Ok(WorkScope{policy:self.clone()})
 }
 fn new(path:PathBuf,role:Role,vfs:String,temp:PathBuf,sampler:SharedSampler,native_capacity:bool)->Self{
  let scripts=[MAIN_SCHEMA,TEMP_SCHEMA,MFT_SCHEMA,
  "PRAGMA temp_store=MEMORY",
  "PRAGMA journal_mode=WAL;PRAGMA synchronous=NORMAL;PRAGMA temp_store=FILE;PRAGMA cache_size=-8192",
  "PRAGMA journal_mode=WAL;PRAGMA synchronous=NORMAL;PRAGMA temp_store=FILE;PRAGMA cache_size=-8192"].into_iter().map(str::to_string).collect();
  let tables=["sqlite_master","sqlite_schema","sqlite_temp_master","sqlite_temp_schema","sqlite_sequence","pragma_page_count","pragma_page_size","pragma_max_page_count","pragma_freelist_count","pragma_table_info","pragma_table_xinfo","pragma_index_list","pragma_index_info","json_each","json_tree","dbstat","entry","entry_fts","entry_fts_data","entry_fts_idx","entry_fts_docsize","entry_fts_config","metadata","roots","volume_cursor","cursor_checkpoint","backend","index_dirty","index_exclusions","root_build_intent","results","selected","fm_tag_sort","node","resolved"].into_iter().map(str::to_string).collect();
  Self{path,role,vfs,temp,sampler,scripts:Mutex::new(scripts),tables:Mutex::new(tables),schema:AtomicBool::new(false),native_capacity,work:Mutex::new(None),measured:Arc::new(Mutex::new(None)),current:Mutex::new(None),range_sql:Mutex::new(BTreeMap::new())}
 }
 /// Trusted application setup only. Register exact bundled migration/projection
 /// script and its tables, not strings supplied by users or database contents.
 pub fn register_schema_script(&self,sql:&str,tables:&[&str])->Result<(),String>{
  self.scripts.lock().map_err(|_|"script catalog poisoned")?.insert(sql.into());
  self.tables.lock().map_err(|_|"table catalog poisoned")?.extend(tables.iter().map(|s|s.to_string()));Ok(())
 }
 fn known(&self,t:&str)->bool{self.tables.lock().is_ok_and(|s|s.contains(t))}
 fn authorize_action(&self,ctx:AuthContext<'_>)->Auth{
  let external=ctx.database_name.is_some_and(|s|s!="main"&&s!="temp");
  if let A::Update{table_name,..}|A::Delete{table_name}|A::Insert{table_name}=ctx.action{
   let target=match table_name{"entry"=>1,"program_entry"=>2,_=>0};
   let required=matches!(ctx.action,A::Update{..}|A::Delete{..})||target==2;
   let bit=target|if target!=0&&required{4}else{0};
   if bit!=0&&!external{
    let current=self.current.lock().ok().and_then(|v|v.clone());
    if let Some((sql,kind))=current{
     if kind==OperationKind::Script&&required{return Auth::Deny}
     if let Ok(mut seen)=self.range_sql.lock(){*seen.entry(sql).or_default()|=bit;}else{return Auth::Deny}
    }else{return Auth::Deny}
   }
  }
  match ctx.action{
   A::Read{table_name,..}=>if external||self.role==Role::ReadOnlyCatalog||self.known(table_name){Auth::Allow}else{Auth::Deny},
   A::Insert{table_name}|A::Delete{table_name}|A::Update{table_name,..}=>if self.role!=Role::ReadOnlyCatalog&&!external&&(self.known(table_name)||self.schema.load(Ordering::SeqCst)){Auth::Allow}else{Auth::Deny},
   A::Select|A::Recursive=>Auth::Allow,
   A::Function{function_name}=>if function_name.eq_ignore_ascii_case("load_extension"){Auth::Deny}else{Auth::Allow},
   A::Pragma{pragma_name,pragma_value}=>if pragma_allowed(pragma_name,pragma_value,self.role){Auth::Allow}else{Auth::Deny},
   A::Transaction{..}|A::Savepoint{..}|A::Attach{..}|A::Detach{..}=>Auth::Deny,
   A::Unknown{..}=>Auth::Deny,
   _=>if self.role!=Role::ReadOnlyCatalog&&!external&&self.schema.load(Ordering::SeqCst){Auth::Allow}else{Auth::Deny},
  }
 }
 fn state(&self,r:&WriteRequest<'_>)->Result<DbState,String>{self.state_values(&r.state)}
 fn state_values(&self,r:&crate::guarded_sql::DbState)->Result<DbState,String>{
  let journal=match r.journal_mode.to_lowercase().as_str(){"wal"=>Journal::Wal,"delete"|"persist"|"truncate"=>Journal::Rollback,_=>return Err("unprotected persistent journal mode".into())};
  Ok(DbState{page_size:r.page_size,pages:r.page_count,freelist:r.freelist_count,
   main_file_bytes:length(&self.path)?,wal_file_bytes:length(&side(&self.path,"-wal"))?,shm_file_bytes:length(&side(&self.path,"-shm"))?,journal_file_bytes:length(&side(&self.path,"-journal"))?,journal})
 }
 fn preflight_measured_plan(&self,w:&MeasuredWork,state:&crate::guarded_sql::DbState)->Result<(),MeasuredPreflightError>{
  let encoded=space::known_schema::EncodedWork{rows:w.rows,old_bytes:w.old_bytes,new_bytes:w.new_bytes};
   let mut sample=self.sampler.clone();
   let (files,temp)=match w.target{
    WorkTarget::MainEntries=>{
     let state=self.state_values(state).map_err(MeasuredPreflightError::Rejected)?;
     let batch=space::known_schema::measured_range(state,encoded,false).map_err(measured_space_error)?.ok_or_else(||MeasuredPreflightError::Rejected("empty mutation scope".into()))?;
     let estimate=space::estimate(state,batch).map_err(measured_space_error)?;
     let files=space::db_allocations(&self.path,Kind::Main,estimate,state.journal);
     let allowance=estimate.dirty_pages.checked_mul(state.page_size).and_then(|n|n.checked_add(UNIT)).ok_or_else(||MeasuredPreflightError::Rejected("measured TEMP overflow".into()))?;
     (files,TempPlan::Verified(vec![Allocation{path:self.temp.clone(),kind:Kind::Temp,additional_peak:allowance}]))
    },
    WorkTarget::TempPrograms=>{
     let t=w.temp_state.ok_or_else(||MeasuredPreflightError::Rejected("TEMP page measurements required".into()))?;
     let current=t.page_count.checked_mul(t.page_size).ok_or_else(||MeasuredPreflightError::Rejected("TEMP size overflow".into()))?;
     let state=DbState{page_size:t.page_size,pages:t.page_count,freelist:t.freelist_count,main_file_bytes:current,wal_file_bytes:0,shm_file_bytes:0,journal_file_bytes:0,journal:Journal::Rollback};
     let batch=space::known_schema::measured_range(state,encoded,true).map_err(measured_space_error)?.ok_or_else(||MeasuredPreflightError::Rejected("empty mutation scope".into()))?;
     let e=space::estimate(state,batch).map_err(measured_space_error)?;
     // TEMP DB and its journal both live under the controlled VFS directory.
     // Do not bill main DB/WAL for replacement of temporary program rows.
     let allowance=e.main_growth.checked_add(e.journal_growth).and_then(|n|n.checked_add(UNIT)).ok_or_else(||MeasuredPreflightError::Rejected("TEMP range growth overflow".into()))?;
     (vec![],TempPlan::Verified(vec![Allocation{path:self.temp.clone(),kind:Kind::Temp,additional_peak:allowance}]))
    },
   };
   let plan=space::plan(&mut sample,files,temp,FLOOR).map_err(measured_space_error)?;
   plan.revalidate_and_sample(&mut sample).map_err(measured_space_error)?;
  Ok(())
 }
 fn admit_measured(&self,r:&WriteRequest<'_>)->Result<(),String>{
  if !r.transaction_active||r.kind!=OperationKind::Statement||r.readonly!=Some(false){return Err("measured scope only authorizes its exact mutating statements in the active transaction".into())}
  let key=(r.sql.to_owned(),r.expanded_sql.ok_or("expanded mutation required")?.to_owned());
  let mut slot=self.measured.lock().map_err(|_|"measured plan poisoned")?;
  let scope=slot.as_mut().ok_or("missing measured scope")?;
  if scope.owner!=std::thread::current().id()||!scope.remaining.contains(&key){return Err("unplanned or already-consumed mutation in measured scope".into())}
  if !scope.admitted{
   self.preflight_measured_plan(&scope.work,&r.state).map_err(|e|e.to_string())?;
   scope.admitted=true;
  }
  // Consumption happens only after successful aggregate preflight. SQLite/VFS
  // errors then force the owning transaction's rollback/unknown-outcome path.
  scope.remaining.remove(&key);Ok(())
 }
 fn admit_space(&self,r:&WriteRequest<'_>)->Result<(),String>{
  let s=self.state(r)?;
  let work=self.work.lock().map_err(|_|"work plan poisoned")?.as_ref().filter(|(thread,_,_,_)|*thread==std::thread::current().id()).map(|(_,w,_,_)|*w);
  let batch=match work{
   Some(Work::Entries{encoded,fts_pages})=>space::known_schema::entry_batch(s,encoded,fts_pages),
   Some(Work::Mft{encoded,resolving})=>space::known_schema::mft_batch(s,encoded,resolving),
   Some(Work::Maintenance{old_encoded_bytes})=>space::known_schema::range_maintenance(s,old_encoded_bytes),
   // Conservative known-schema fallback for cursor/metadata/range/config work.
   // Expanded SQL covers bound new literals (hex expansion overcounts blobs).
   // Current whole footprint covers unknown removed values/FTS merge cost.
   None=>{
    let sql=r.expanded_sql.unwrap_or(r.sql);let words=r.sql.split_whitespace().map(|w|w.to_ascii_uppercase()).collect::<Vec<_>>();
    let first=words.first().map(String::as_str).unwrap_or("");
    {
     // Small known-schema work uses encoded bound values and tree depth. FTS
     // merge/spill beyond this estimate is checked at actual VFS allocations.
     let bounded_table=words.iter().take(6).any(|w|matches!(w.trim_matches(['"','`','[',']']),"ENTRY"|"MAIN.ENTRY"|"NODE"|"RESOLVED"|"PROGRAM_ENTRY"));
     let rows=if matches!(first,"INSERT"|"REPLACE")&&bounded_table{128}else{1};
     Ok(space::Batch{rows,encoded_new_bytes:sql.len() as u64,encoded_old_bytes:0,index_trees:8,
      btree_height:u64::from(64-s.pages.max(1).leading_zeros())+2,overflow_pages:0,fts_extra_pages:0,wal_passes:2})
    }
   },
  }.map_err(err)?;
  let estimate=space::estimate(s,batch).map_err(err)?;
  let allocations=space::db_allocations(&self.path,if self.role==Role::Mft{Kind::MftStage}else{Kind::Main},estimate,s.journal);
  // Wrapper selects actual TEMP names under this directory and guards every
  // allocation; this allowance is a policy estimate for concurrent temp files.
  let temp_bytes=estimate.dirty_pages.checked_mul(s.page_size).and_then(|n|n.checked_add(UNIT)).ok_or("TEMP allowance overflow")?;
  let temp=TempPlan::Verified(vec![Allocation{path:self.temp.clone(),kind:Kind::Temp,additional_peak:temp_bytes}]);
  let mut sample=self.sampler.clone();let p=space::plan(&mut sample,allocations,temp,FLOOR).map_err(err)?;
  p.revalidate_and_sample(&mut sample).map_err(err)?;
  // Only a successful aggregate preflight immediately before explicit BEGIN
  // admits a scope. Standalone statements and scopes created inside a running
  // transaction never acquire this marker.
  if r.kind==OperationKind::Begin&&!r.transaction_active{
   if let Some((owner,_,admitted,_))=self.work.lock().map_err(|_|"work plan poisoned")?.as_mut(){
    if *owner==std::thread::current().id(){*admitted=true;}
   }
  }
  Ok(())
 }
}
fn measured_space_error(e:SpaceError)->MeasuredPreflightError{match e{
 SpaceError::Space{volume,available,required}=>MeasuredPreflightError::InsufficientSpace{volume:volume.0,available,required},
 other=>MeasuredPreflightError::Rejected(format!("{other:?}")),
}}
fn pragma_allowed(name:&str,value:Option<&str>,role:Role)->bool{
 let name=name.to_ascii_lowercase();
 if matches!(name.as_str(),"table_info"|"table_xinfo"|"index_info"|"index_xinfo"|"index_list"|"foreign_key_list"|"quick_check"|"integrity_check"){return true}
 let reads=["page_count","page_size","freelist_count","max_page_count","journal_mode","database_list","table_info","index_list","index_info","quick_check","integrity_check","user_version","application_id","compile_options","data_version","temp_store","cache_size","synchronous","wal_autocheckpoint","query_only"];
 if value.is_none(){return reads.contains(&name.as_str())}
 let v=value.unwrap().trim_matches(['\'','"']).to_ascii_lowercase();
 if role==Role::ReadOnlyCatalog{return name=="temp_store"&&matches!(v.as_str(),"memory"|"2")}
 match name.as_str(){"journal_mode"=>v=="wal","temp_store"=>matches!(v.as_str(),"file"|"memory"|"1"|"2"),"synchronous"=>matches!(v.as_str(),"normal"|"full"|"extra"|"1"|"2"|"3"),"wal_checkpoint"=>matches!(v.as_str(),"passive"|"full"|"restart"|"truncate"),"max_page_count"|"page_size"|"cache_size"|"busy_timeout"|"wal_autocheckpoint"|"user_version"|"application_id"=>v.parse::<i64>().is_ok(),_=>false}
}
impl Admission for Policy{
 fn preflight_measured_work(&self,work:MeasuredWork,database:Option<&Path>,state:crate::guarded_sql::DbState)->Result<Box<dyn std::any::Any>,MeasuredPreflightError>{
  if database!=Some(self.path.as_path()){return Err(MeasuredPreflightError::Rejected("connection path changed".into()))}
  if !state.journal_mode.eq_ignore_ascii_case("wal"){return Err(MeasuredPreflightError::Rejected("persistent measured writes require WAL".into()))}
  let wanted=match work.target{WorkTarget::MainEntries=>1,WorkTarget::TempPrograms=>2};
  let targets=self.range_sql.lock().map_err(|_|MeasuredPreflightError::Rejected("mutation target registry poisoned".into()))?;
  if work.mutations.iter().any(|m|targets.get(&m.sql).copied().unwrap_or(0)&3!=wanted){return Err(MeasuredPreflightError::Rejected("measurements must name prepared mutations of exactly the selected target".into()))}drop(targets);
  if self.measured.lock().map_err(|_|MeasuredPreflightError::Rejected("measured scope poisoned".into()))?.is_some(){return Err(MeasuredPreflightError::Rejected("nested measured scope".into()))}
  self.preflight_measured_plan(&work,&state)?;
  // Install only after the entire multi-volume plan passes. Keep admitted=false:
  // the first actual mutating step takes a fresh preflight before consumption.
  self.measured_work(work).map_err(MeasuredPreflightError::Rejected)
 }
 fn measured_work(&self,work:MeasuredWork)->Result<Box<dyn std::any::Any>,String>{
  let wanted=match work.target{WorkTarget::MainEntries=>1,WorkTarget::TempPrograms=>2};
  let targets=self.range_sql.lock().map_err(|_|"mutation target registry poisoned")?;
  if work.mutations.iter().any(|m|targets.get(&m.sql).copied().unwrap_or(0)&3!=wanted){
   return Err("measurements must name prepared mutations of exactly the selected target".into())
  }
  let mut slot=self.measured.lock().map_err(|_|"measured scope poisoned")?;
  if slot.is_some(){return Err("nested measured scope".into())}
  let remaining=work.mutations.iter().map(|m|(m.sql.clone(),m.expanded_sql.clone())).collect();
  *slot=Some(MeasuredScope{owner:std::thread::current().id(),work,remaining,admitted:false});
  Ok(Box::new(MeasuredLease(self.measured.clone())))
 }
 fn authorize(&self,ctx:AuthContext<'_>)->Auth{self.authorize_action(ctx)}
 fn automatic_growth_ready(&self)->bool{self.native_capacity&&matches!(self.role,Role::Main|Role::Mft)}
 fn before_open(&self,path:&Path,vfs:Option<&str>)->Result<(),String>{
  if path!=self.path||vfs!=Some(self.vfs.as_str()){return Err("wrong allocation path/VFS".into())}
  let mut sample=self.sampler.clone();let b=sample.bind(path).map_err(err)?;
  if self.role!=Role::ReadOnlyCatalog{
   let free=sample.available(&b.volume).map_err(err)?;
   let floor=if path.is_file(){RECOVERY_FLOOR}else{FLOOR};
   if free<floor+UNIT{return Err("insufficient open/recovery headroom".into())}
  }
  Ok(())
 }
 fn before(&self,r:&WriteRequest<'_>)->Result<(),String>{
  if r.database!=Some(self.path.as_path()){return Err("connection path changed".into())}
  *self.current.lock().map_err(|_|"statement tracking poisoned")?=Some((r.sql.to_owned(),r.kind));
  if r.kind==OperationKind::Begin{
   // A reused scope still requires a fresh preflight for every new transaction.
   if let Some((owner,_,admitted,_))=self.work.lock().map_err(|_|"work plan poisoned")?.as_mut(){
    if *owner==std::thread::current().id(){*admitted=false;}
   }
  }
  let registered=self.scripts.lock().map_err(|_|"script catalog poisoned")?.contains(r.sql);
  self.schema.store(registered,Ordering::SeqCst);
  let first=r.sql.trim_start().split(|c:char|!c.is_ascii_alphabetic()).next().unwrap_or("").to_ascii_uppercase();
  if first=="ATTACH"{
   if self.role==Role::ReadOnlyCatalog||r.kind!=OperationKind::Configuration||!r.expanded_sql.is_some_and(|s|s.starts_with("file:")&&s.ends_with("?mode=ro")){return Err("only verified readonly URI attach permitted".into())}
   return self.admit_space(r)
  }
  if first=="DETACH"&&r.kind==OperationKind::Configuration{return Ok(())}
  if r.kind==OperationKind::Script&&!registered{return Err("unregistered script: register exact bundled schema/config script first".into())}
  if !registered&&!matches!(first.as_str(),"SELECT"|"WITH"|"EXPLAIN"|"INSERT"|"UPDATE"|"DELETE"|"REPLACE"|"PRAGMA"|"BEGIN"){return Err("statement has no controlled-schema plan".into())}
  if self.role==Role::ReadOnlyCatalog{
   if r.readonly==Some(false){return Err("catalog is readonly".into())}
   if first=="PRAGMA"&&!registered&&r.sql.contains('='){return Err("catalog configuration denied".into())}
   return Ok(())
  }
  if !r.state.journal_mode.eq_ignore_ascii_case("wal"){
   // Fixed startup recovery has already run in the guard's lower-floor native
   // boundary. Legacy DELETE state may be inspected, but app writes wait for
   // a confirmed WAL transition; no normal DELETE-mode rollback exposure.
   let compact=r.sql.split_whitespace().collect::<String>().to_ascii_lowercase();
   let journal_transition=matches!(compact.as_str(),"pragmajournal_mode=wal"|"pragmamain.journal_mode=wal"|"pragmajournal_mode='wal'"|"pragmamain.journal_mode='wal'")
    ||r.kind==OperationKind::Configuration&&matches!(compact.as_str(),"pragmajournal_mode"|"pragmamain.journal_mode");
   let bootstrap=registered&&[
    "PRAGMA journal_mode=WAL;PRAGMA synchronous=NORMAL;PRAGMA temp_store=FILE;PRAGMA cache_size=-8192".to_owned(),
    bundled::SETTINGS.to_owned(),bundled::SETTINGS.replace("PRAGMA temp.max_page_count=131072; ",""),
    bundled::MFT_SETTINGS_SCHEMA.to_owned(),bundled::MFT_SETTINGS_SCHEMA.replace("PRAGMA max_page_count=65536;","")
   ].iter().any(|sql|sql==r.sql);
   let expanded=r.expanded_sql.unwrap_or(r.sql);
   let read_pragma=first=="PRAGMA"&&(!expanded.contains('=')&&!expanded.contains('(')
    ||["pragmatable_info(","pragmamain.table_info(","pragmatable_xinfo(","pragmamain.table_xinfo(","pragmaindex_list(","pragmaindex_info("].iter().any(|prefix|compact.starts_with(prefix)));
   let could_write=r.readonly==Some(false)||matches!(r.kind,OperationKind::Begin|OperationKind::Script|OperationKind::Configuration)
    ||r.kind==OperationKind::Prepare&&first=="PRAGMA"&&!read_pragma;
   if could_write&&!read_pragma&&!journal_transition&&!bootstrap{return Err("persistent application writes require WAL; legacy DELETE mode is recovery/read-only until transition".into())}
  }
  // Prepare runs no ordinary DML, but PRAGMAs may act during compilation.
  if r.kind==OperationKind::Prepare&&first!="PRAGMA"&&!registered{return Ok(())}
  // Retained committed index remains readable under low space. Actual TEMP
  // growth, if a read query spills, is still refused by the mandatory VFS.
  if r.readonly==Some(true)&&first!="PRAGMA"{return Ok(())}
  let expanded=r.expanded_sql.unwrap_or(r.sql);
  if first=="PRAGMA"&&!expanded.contains('=')&&!expanded.contains('(')&&!registered{return Ok(())}
  if self.measured.lock().map_err(|_|"measured plan poisoned")?.is_some(){return self.admit_measured(r)}
  let requires_measured=r.readonly==Some(false)&&self.range_sql.lock().map_err(|_|"range tracking poisoned")?.get(r.sql).is_some_and(|bit|bit&4!=0);
  let ingest=requires_measured&&bundled::ENTRY_INGEST.contains(&r.sql)&&self.work.lock().map_err(|_|"work plan poisoned")?.as_ref().is_some_and(|(owner,work,_,calls)|*owner==std::thread::current().id()&&matches!(work,Work::Entries{..})&&*calls>0);
  if requires_measured&&!ingest{return Err("entry/program range mutation requires measured exact-statement scope (or exact bounded ingest contract)".into())}
  let admitted=self.work.lock().map_err(|_|"work plan poisoned")?.as_ref()
   .is_some_and(|(owner,_,admitted,_)|*owner==std::thread::current().id()&&*admitted);
  if r.transaction_active&&admitted{
   // Earlier allocations already reduced real available bytes. Do not charge
   // the original aggregate estimate again; mandatory VFS freshly samples each
   // actual allocation. Policy/authorizer checks above still apply.
   if ingest{if let Some((_,_,_,calls))=self.work.lock().map_err(|_|"work plan poisoned")?.as_mut(){*calls-=1;}}
   return Ok(())
  }
  self.admit_space(r)?;
  if ingest{if let Some((_,_,_,calls))=self.work.lock().map_err(|_|"work plan poisoned")?.as_mut(){*calls-=1;}}
  Ok(())
 }
}
#[cfg(test)]mod tests{
 use super::*;
 use std::sync::atomic::AtomicUsize;
 struct Sample(Arc<AtomicU64>);impl Sampler for Sample{
 fn bind(&mut self,p:&Path)->Result<Binding,SpaceError>{let canonical=if p.exists(){p.canonicalize()}else{p.parent().ok_or(SpaceError::Invalid("parent"))?.canonicalize().map(|p2|p2.join(p.file_name().unwrap()))}.map_err(|e|SpaceError::Io(e.to_string()))?;Ok(Binding{canonical,volume:Volume("fixture".into())})}
 fn available(&mut self,_:&Volume)->Result<u64,SpaceError>{Ok(self.0.load(Ordering::SeqCst))}}
 #[test]fn real_guard_vfs_factory_fts_mft_private_and_readonly_catalog(){
  static N:AtomicUsize=AtomicUsize::new(0);let dir=std::env::current_dir().unwrap().join(format!(".integration-{}-{}",std::process::id(),N.fetch_add(1,Ordering::SeqCst)));
  std::fs::create_dir(&dir).unwrap();struct Cleanup{path:PathBuf,complete:bool}
 impl Cleanup{fn finish(&mut self){std::fs::remove_dir_all(&self.path).unwrap();self.complete=true;}}
 impl Drop for Cleanup{fn drop(&mut self){if !self.complete{use std::io::Write;let _=writeln!(std::io::stderr(),"COMPONENT_FIXTURE_RETAINED path={} panicking={}",self.path.display(),std::thread::panicking());}}}let mut cleanup=Cleanup{path:dir.clone(),complete:false};
  let free=Arc::new(AtomicU64::new(64*1024*1024*1024));let factory=Factory::with_sampler(&dir,Box::new(Sample(free.clone()))).unwrap();
  let catalog_path=dir.join("tags space.sqlite");{let db=rusqlite::Connection::open(&catalog_path).unwrap();db.execute_batch("CREATE TABLE tag(name);INSERT INTO tag VALUES('test')").unwrap();}
  let main=factory.open_index(&dir.join("index.sqlite"),Role::Main).unwrap();
  main.db.execute_batch("PRAGMA journal_mode=WAL;PRAGMA synchronous=NORMAL;PRAGMA temp_store=FILE;PRAGMA cache_size=-8192").unwrap();
  assert!(!main.db.automatic_growth_ready(),"injected sampler must not activate auto capacity");
  callers::register_bundled(&main.policy).unwrap();
  main.db.execute_batch(MAIN_SCHEMA).unwrap();main.db.execute_batch(TEMP_SCHEMA).unwrap();
  main.db.execute_batch(bundled::PROGRAM_SCHEMA).unwrap();main.db.execute_batch(bundled::BUILD_INTENT).unwrap();main.db.execute_batch(bundled::EXCLUSIONS).unwrap();
  let _: (u64,u64)=main.db.query_row("SELECT page_count*page_size,max_page_count*page_size FROM pragma_page_count(),pragma_page_size(),pragma_max_page_count()",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
  let work=Work::Entries{encoded:space::known_schema::EncodedWork{rows:1,new_bytes:1000,old_bytes:0},fts_pages:0};
  main.with_work(work,|db|{let tx=db.unchecked_transaction()?;tx.execute("INSERT INTO entry(path,parent,root,epoch,json,namekey,pathkey,ext,dir,size,modified) VALUES(X'0100',X'5200',X'5200',1,'{}','document','document','txt',0,12,0)",[])?;tx.commit()}).unwrap();
  assert_eq!(main.db.query_row("SELECT count(*) FROM entry",[],|r|r.get::<_,u64>(0)).unwrap(),1);
  assert_eq!(main.db.query_row("SELECT count(*) FROM entry_fts WHERE entry_fts MATCH 'document'",[],|r|r.get::<_,u64>(0)).unwrap(),1);
  assert_eq!(main.db.query_row("SELECT count(*) FROM index_dirty",[],|r|r.get::<_,u64>(0)).unwrap(),1);
  let cap=main.suggested_main_cap(Some(131072)).unwrap();assert_eq!(cap,131072);
  {let tx=main.db.unchecked_transaction().unwrap();tx.execute("INSERT INTO metadata VALUES('rollback-fixture',1)",[]).unwrap();free.store(FLOOR,Ordering::SeqCst);assert!(tx.execute("INSERT INTO metadata VALUES('denied-fixture',2)",[]).is_err());tx.rollback().unwrap();}
  assert_eq!(main.db.query_row("SELECT count(*) FROM metadata WHERE key='rollback-fixture'",[],|r|r.get::<_,u64>(0)).unwrap(),0);assert!(!main.db.must_close());free.store(64*1024*1024*1024,Ordering::SeqCst);
  // A preflighted batch is not charged again after its first allocation.
  main.db.pragma_update(None,"cache_size",-64_i64).unwrap();
  let scope=main.policy.scope_work(Work::Entries{encoded:space::known_schema::EncodedWork{rows:2,new_bytes:2*1024*1024,old_bytes:0},fts_pages:0}).unwrap();
  let tx=main.db.unchecked_transaction().unwrap();
  let before_wal=length(&side(&main.policy.path,"-wal")).unwrap();
  tx.execute("INSERT INTO metadata VALUES('scope-grown',zeroblob(1048576))",[]).unwrap();
  let after_wal=length(&side(&main.policy.path,"-wal")).unwrap();assert!(after_wal>before_wal,"first write must actually grow WAL");
  free.store(FLOOR+2*UNIT,Ordering::SeqCst);
  let state=crate::guarded_sql::DbState{page_count:tx.query_row("PRAGMA page_count",[],|r|r.get(0)).unwrap(),page_size:4096,freelist_count:0,max_page_count:4294967294,journal_mode:"wal".into()};
  let hypothetical=WriteRequest{database:Some(&main.policy.path),sql:"INSERT INTO metadata VALUES('scope-remaining',2)",expanded_sql:None,kind:OperationKind::Statement,transaction_active:true,state,readonly:Some(false)};
  assert!(main.policy.admit_space(&hypothetical).is_err(),"charging original aggregate again would refuse");
  tx.execute(hypothetical.sql,[]).unwrap();tx.commit().unwrap();drop(scope);
  assert_eq!(main.db.query_row("SELECT count(*) FROM metadata WHERE key IN ('scope-grown','scope-remaining')",[],|r|r.get::<_,u64>(0)).unwrap(),2);
  // Dropping the scope resets admission; standalone growth cannot reuse it.
  let unadmitted=main.policy.scope_work(Work::Entries{encoded:space::known_schema::EncodedWork{rows:2,new_bytes:2*1024*1024,old_bytes:0},fts_pages:0}).unwrap();
  assert!(main.policy.before(&hypothetical).is_err());drop(unadmitted);
  free.store(64*1024*1024*1024,Ordering::SeqCst);
  let cat=factory.open_index(&catalog_path,Role::ReadOnlyCatalog).unwrap();assert_eq!(cat.db.query_row("SELECT name FROM tag",[],|r|r.get::<_,String>(0)).unwrap(),"test");drop(cat);
  let uri=format!("file:{}?mode=ro",catalog_path.to_str().unwrap().replace(' ',"%20"));main.db.attach_readonly_uri(&uri,"fm_tag_catalog").unwrap();assert_eq!(main.db.query_row("SELECT name FROM fm_tag_catalog.tag",[],|r|r.get::<_,String>(0)).unwrap(),"test");main.db.detach("fm_tag_catalog").unwrap();
  // Authorizer-derived range requirement catches normal and prepared writes.
  {let tx=main.db.unchecked_transaction().unwrap();assert!(tx.execute("UPDATE entry SET refresh=-1 WHERE id=1",[]).is_err());tx.rollback().unwrap();}
  main.db.execute("INSERT INTO entry(path,parent,root,epoch,json,namekey,pathkey,ext,dir,size,modified) VALUES(X'0200',X'5200',X'5200',1,'{}','other','other','txt',0,12,0)",[]).unwrap();
  let update="UPDATE entry SET refresh=?1 WHERE id=?2";
  free.store(128*1024*1024,Ordering::SeqCst);
  {let tx=main.db.unchecked_transaction().unwrap();let mut statement=tx.prepare(update).unwrap();
   let mutations=[1_i64,2].into_iter().map(|id|crate::guarded_sql::PlannedMutation{sql:update.into(),expanded_sql:statement.expanded_for(rusqlite::params![-1_i64,id]).unwrap()}).collect();
   let scope=tx.scope_measured_work(MeasuredWork{target:WorkTarget::MainEntries,rows:2,old_bytes:512,new_bytes:512,mutations,temp_state:None}).unwrap();
   statement.execute(rusqlite::params![-1_i64,1_i64]).unwrap();free.store(FLOOR+2*UNIT,Ordering::SeqCst);
   statement.execute(rusqlite::params![-1_i64,2_i64]).unwrap();drop(statement);drop(scope);tx.commit().unwrap();
  }
  assert_eq!(main.db.query_row("SELECT count(*) FROM entry WHERE refresh=-1",[],|r|r.get::<_,u64>(0)).unwrap(),2);
  free.store(128*1024*1024,Ordering::SeqCst);
  {let tx=main.db.unchecked_transaction().unwrap();let mut statement=tx.prepare(update).unwrap();
   let expanded_sql=statement.expanded_for(rusqlite::params![0_i64,1_i64]).unwrap();
   let scope=tx.scope_measured_work(MeasuredWork{target:WorkTarget::MainEntries,rows:1,old_bytes:256,new_bytes:256,mutations:vec![crate::guarded_sql::PlannedMutation{sql:update.into(),expanded_sql}],temp_state:None}).unwrap();
   statement.execute(rusqlite::params![0_i64,1_i64]).unwrap();
   assert!(statement.execute(rusqlite::params![0_i64,1_i64]).is_err(),"exact row authorization is one-use");drop(statement);drop(scope);tx.rollback().unwrap();
  }
  assert_eq!(main.db.query_row("SELECT count(*) FROM entry WHERE refresh=-1",[],|r|r.get::<_,u64>(0)).unwrap(),2);
  {let tx=main.db.unchecked_transaction().unwrap();let mut statement=tx.prepare(update).unwrap();let expanded_sql=statement.expanded_for(rusqlite::params![0_i64,1_i64]).unwrap();drop(statement);
   let scope=tx.scope_measured_work(MeasuredWork{target:WorkTarget::MainEntries,rows:1,old_bytes:256,new_bytes:256,mutations:vec![crate::guarded_sql::PlannedMutation{sql:update.into(),expanded_sql}],temp_state:None}).unwrap();
   assert!(tx.execute("UPDATE metadata SET value=3 WHERE key='schema'",[]).is_err(),"scope cannot authorize unrelated mutation");drop(scope);tx.rollback().unwrap();
  }
  // Safe typed preflight can be retried before any SQLite mutation. Oversized
  // initial estimate fails, then the same TX accepts a smaller measured chunk.
  {let tx=main.db.unchecked_transaction().unwrap();let mut statement=tx.prepare(update).unwrap();
   let first=crate::guarded_sql::PlannedMutation{sql:update.into(),expanded_sql:statement.expanded_for(rusqlite::params![0_i64,1_i64]).unwrap()};
   let second=crate::guarded_sql::PlannedMutation{sql:update.into(),expanded_sql:statement.expanded_for(rusqlite::params![0_i64,2_i64]).unwrap()};
   let prior=format!("{:?}",tx.last_failure());
   let refused=tx.try_scope_measured_work(MeasuredWork{target:WorkTarget::MainEntries,rows:2,old_bytes:64*1024*1024,new_bytes:64*1024*1024,mutations:vec![first.clone(),second],temp_state:None});
   assert!(matches!(refused,Err(MeasuredPreflightError::InsufficientSpace{..})));assert!(!tx.is_autocommit());assert!(!tx.must_close());assert_eq!(format!("{:?}",tx.last_failure()),prior);
   assert_eq!(tx.query_row("SELECT count(*) FROM entry",[],|r|r.get::<_,u64>(0)).unwrap(),2);
   let wrong=tx.try_scope_measured_work(MeasuredWork{target:WorkTarget::TempPrograms,rows:1,old_bytes:256,new_bytes:256,mutations:vec![first.clone()],temp_state:Some(crate::guarded_sql::MeasuredDbState{page_count:1,page_size:4096,freelist_count:0})});assert!(matches!(wrong,Err(MeasuredPreflightError::Rejected(_))));
   let scope=tx.try_scope_measured_work(MeasuredWork{target:WorkTarget::MainEntries,rows:1,old_bytes:256,new_bytes:256,mutations:vec![first],temp_state:None}).unwrap();
   statement.execute(rusqlite::params![0_i64,1_i64]).unwrap();drop(scope);drop(statement);tx.rollback().unwrap();
  }
  // A capacity loss after successful safe preflight still fails the actual
  // mutation and requires rollback; preflight is not a transferable permit.
  {let tx=main.db.unchecked_transaction().unwrap();let mut statement=tx.prepare(update).unwrap();let expanded_sql=statement.expanded_for(rusqlite::params![0_i64,1_i64]).unwrap();
   let scope=tx.try_scope_measured_work(MeasuredWork{target:WorkTarget::MainEntries,rows:1,old_bytes:256,new_bytes:256,mutations:vec![crate::guarded_sql::PlannedMutation{sql:update.into(),expanded_sql}],temp_state:None}).unwrap();
   free.store(FLOOR+UNIT,Ordering::SeqCst);assert!(statement.execute(rusqlite::params![0_i64,1_i64]).is_err());drop(scope);drop(statement);tx.rollback().unwrap();free.store(128*1024*1024,Ordering::SeqCst);
  }
  // Bounded ingest exemption is exact and exhausted after 3*measured rows.
  {let scope=main.policy.scope_work(Work::Entries{encoded:space::known_schema::EncodedWork{rows:1,new_bytes:64,old_bytes:64},fts_pages:0}).unwrap();let tx=main.db.unchecked_transaction().unwrap();
   for _ in 0..3{tx.execute(bundled::ENTRY_INGEST_0,rusqlite::params![vec![0_u8,99],"missing"]).unwrap();}
   assert!(tx.execute(bundled::ENTRY_INGEST_0,rusqlite::params![vec![0_u8,99],"missing"]).is_err());tx.rollback().unwrap();drop(scope);
  }
  free.store(64*1024*1024*1024,Ordering::SeqCst);
  let stage_path=dir.join("stage.sqlite");let mft=factory.open_index(&stage_path,Role::Mft).unwrap();callers::register_bundled(&mft.policy).unwrap();
  assert!(mft.db.execute_batch(MFT_SCHEMA).is_err(),"normal app DDL is refused before WAL transition");
  mft.db.execute_batch(bundled::MFT_SETTINGS_SCHEMA).unwrap();
  assert_eq!(mft.db.query_row("PRAGMA journal_mode",[],|r|r.get::<_,String>(0)).unwrap(),"wal");
  mft.with_work(Work::Mft{encoded:space::known_schema::EncodedWork{rows:1,new_bytes:64,old_bytes:0},resolving:false},|db|db.execute("INSERT INTO node VALUES(1,0,X'4100',0)",[])).unwrap();
  assert!(length(&side(&stage_path,"-wal")).unwrap()>0,"MFT writes allocate actual WAL");
  let estimate=space::estimate(DbState{page_size:4096,pages:3,freelist:0,main_file_bytes:4096,wal_file_bytes:0,shm_file_bytes:0,journal_file_bytes:0,journal:Journal::Wal},space::Batch{rows:1,encoded_new_bytes:64,encoded_old_bytes:0,index_trees:2,btree_height:4,overflow_pages:0,fts_extra_pages:0,wal_passes:1}).unwrap();assert!(estimate.wal_growth>0&&estimate.shm_growth>0);
  drop(mft);assert!(!side(&stage_path,"-wal").exists()&&!side(&stage_path,"-shm").exists(),"normal native close removes MFT WAL/SHM");
  assert!(pragma_allowed("journal_mode",Some("WAL"),Role::Mft));assert!(!pragma_allowed("journal_mode",Some("DELETE"),Role::Mft));assert!(!pragma_allowed("journal_mode",Some("TRUNCATE"),Role::Main));
  let memory=Factory::private_memory().unwrap();memory.execute_batch("CREATE TABLE private(x);INSERT INTO private VALUES(1)").unwrap();drop(memory);
  // Unregistered scripts fail at admission, preserving the live connection.
  assert!(main.db.execute_batch("CREATE TABLE unapproved(x)").is_err());assert!(!main.db.must_close());
  drop(main);cleanup.finish();
 }
}
