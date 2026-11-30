//! Fail-closed SQLite owner. No raw connection or raw statement escape.
//! Admission is mandatory for disk databases; default policy denies ALL SQL.
//! Pin rusqlite 0.40.2: parameter binding uses its hidden Params::__bind_in.
use std::{any::Any,cell::{Cell,RefCell},path::{Path,PathBuf},sync::{Arc,Mutex,MutexGuard,OnceLock,atomic::{AtomicBool,AtomicU8,Ordering}},time::Duration};
use rusqlite::{Params,Result,Error,Row,TransactionBehavior,OpenFlags};
use rusqlite::hooks::{AuthAction,AuthContext,Authorization};

#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub enum Phase { Admission,Prepare,Begin,Dml,Commit,Rollback,Configuration }
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub enum End { NotStarted,PendingRollback,RolledBack,Unknown }
#[derive(Clone,Debug)] pub struct Failure {pub phase:Phase,pub end:End,pub extended_code:Option<i32>,pub message:String,pub rollback:Option<String>}
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub enum OperationKind { Prepare,Begin,Statement,Configuration,Script }
#[derive(Clone,Debug)] pub struct DbState {pub page_count:u64,pub page_size:u64,pub freelist_count:u64,pub max_page_count:u64,pub journal_mode:String}
pub struct WriteRequest<'a> {pub database:Option<&'a Path>,pub sql:&'a str,pub expanded_sql:Option<&'a str>,pub kind:OperationKind,pub transaction_active:bool,pub readonly:Option<bool>,pub state:DbState}
/// Explicit targets measured by trusted callers inside the owning transaction.
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub enum WorkTarget { MainEntries,TempPrograms }
#[derive(Clone,Debug,PartialEq,Eq)] pub struct PlannedMutation {pub sql:String,pub expanded_sql:String}
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub struct MeasuredDbState {pub page_count:u64,pub page_size:u64,pub freelist_count:u64}
#[derive(Clone,Debug,PartialEq,Eq)] pub struct MeasuredWork {pub target:WorkTarget,pub rows:u64,pub old_bytes:u64,pub new_bytes:u64,pub mutations:Vec<PlannedMutation>,pub temp_state:Option<MeasuredDbState>}
/// Only InsufficientSpace is retryable by shrinking a measured chunk. No
/// parsing of messages or conversion of native SQL/identity errors to retries.
#[derive(Debug)]pub enum MeasuredPreflightError{
 InsufficientSpace{volume:String,available:u64,required:u64},
 Rejected(String),Sqlite(rusqlite::Error),
}
impl std::fmt::Display for MeasuredPreflightError{fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{match self{
 Self::InsufficientSpace{volume,available,required}=>write!(f,"insufficient measured capacity on {volume}: available={available}, required={required}"),
 Self::Rejected(s)=>f.write_str(s),Self::Sqlite(e)=>std::fmt::Display::fmt(e,f),}}}
impl std::error::Error for MeasuredPreflightError{}
impl MeasuredPreflightError{pub fn into_sqlite(self)->rusqlite::Error{match self{
 Self::Sqlite(e)=>e,Self::Rejected(s)=>denied(s),s@Self::InsufficientSpace{..}=>Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_FULL),Some(s.to_string())),}}}
pub trait Admission:Send+Sync {
 /// Side-effect-free capacity preflight under the already-owned explicit TX.
 /// Default is rejected, never a permissive or string-classified fallback.
 fn preflight_measured_work(&self,_work:MeasuredWork,_database:Option<&Path>,_state:DbState)->std::result::Result<Box<dyn Any>,MeasuredPreflightError>{Err(MeasuredPreflightError::Rejected("Measured preflight is not implemented".into()))}

 /// Return an owned lease; dropping it clears the policy's measured scope.
 /// There is no permissive fallback for unimplemented measured admission.
 fn measured_work(&self,_work:MeasuredWork)->std::result::Result<Box<dyn Any>,String>{Err("Measured mutation admission is not implemented".into())}

 /// True only when the concrete policy has installed mandatory native growth protection.
 fn automatic_growth_ready(&self)->bool {false}
 /// Permanent policy authorization; cannot be replaced by application hooks.
 fn authorize(&self,_context:AuthContext<'_>)->Authorization {Authorization::Allow}
 fn before_open(&self,_path:&Path,_vfs:Option<&str>)->std::result::Result<(),String>{Err("No open/recovery admission policy installed".into())} fn before(&self,request:&WriteRequest<'_>)->std::result::Result<(),String>; }
struct MemoryOnly;impl Admission for MemoryOnly {fn preflight_measured_work(&self,_work:MeasuredWork,_database:Option<&Path>,_state:DbState)->std::result::Result<Box<dyn Any>,MeasuredPreflightError>{Ok(Box::new(()))}fn measured_work(&self,_work:MeasuredWork)->std::result::Result<Box<dyn Any>,String>{Ok(Box::new(()))}fn before(&self,r:&WriteRequest<'_>)->std::result::Result<(),String>{if r.database.is_none(){Ok(())}else{Err("Memory policy cannot admit disk database".into())}}}
struct Deny; impl Admission for Deny {fn before(&self,_:&WriteRequest<'_>)->std::result::Result<(),String>{Err("No storage admission adapter installed".into())}}
/// One process-wide gate; quarantine has no public reset.
pub struct Gate {lock:Mutex<()>,stopped:AtomicBool}
impl Gate {pub fn global()->Arc<Self>{static G:OnceLock<Arc<Gate>>=OnceLock::new();G.get_or_init(||Arc::new(Self{lock:Mutex::new(()),stopped:AtomicBool::new(false)})).clone()}
#[cfg(test)] fn isolated()->Arc<Self>{Arc::new(Self{lock:Mutex::new(()),stopped:AtomicBool::new(false)})}}
thread_local! { static HELD_GATES:RefCell<Vec<usize>>=const {RefCell::new(Vec::new())}; }
struct HeldGuard<'a>{_guard:MutexGuard<'a,()>,id:usize}
impl Drop for HeldGuard<'_>{fn drop(&mut self){HELD_GATES.with(|v|{let mut v=v.borrow_mut();if let Some(n)=v.iter().position(|id|*id==self.id){v.remove(n);}});}}
impl Gate {
 fn held_here(&self)->bool{let id=self as *const Self as usize;HELD_GATES.with(|v|v.borrow().contains(&id))}
 fn acquire(&self)->Result<HeldGuard<'_>>{if self.held_here(){return Err(denied("Recursive writer gate acquisition is forbidden"))}let guard=self.lock.lock().map_err(|_|denied("Writer gate poisoned"))?;let id=self as *const Self as usize;HELD_GATES.with(|v|v.borrow_mut().push(id));Ok(HeldGuard{_guard:guard,id})}
}
type AuthHook=Box<dyn for<'a> FnMut(AuthContext<'a>)->Authorization+Send>;
#[derive(Clone,Copy,PartialEq)] enum TxState {Idle,Active,Failed,Finished}
pub struct Connection {raw:Option<rusqlite::Connection>,path:Option<PathBuf>,admission:Arc<dyn Admission>,gate:Arc<Gate>,terminal:Cell<bool>,failure:RefCell<Option<Failure>>,tx:Cell<TxState>,busy:Cell<bool>,internal:Arc<AtomicBool>,classification:Arc<AtomicU8>,user_auth:Arc<Mutex<Option<AuthHook>>>}
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub enum IoPhase { Normal,Commit,Rollback }
thread_local! { static IO_PHASE:Cell<IoPhase>=const {Cell::new(IoPhase::Normal)}; }
pub fn current_io_phase()->IoPhase {IO_PHASE.with(Cell::get)}
struct PhaseScope(IoPhase);impl Drop for PhaseScope {fn drop(&mut self){IO_PHASE.with(|p|p.set(self.0));}}
fn valid_name(s:&str)->Result<()>{if !s.is_empty()&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'){Ok(())}else{Err(denied("Invalid SQLite identifier"))}}
fn denied(s:impl Into<String>)->Error {Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ABORT),Some(s.into()))}
impl Connection {
 fn raw(&self)->&rusqlite::Connection{self.raw.as_ref().expect("connection present until Drop")}
 pub fn open<P:AsRef<Path>>(p:P)->Result<Self>{Self::open_with_admission(p,Arc::new(Deny))}
 pub fn open_with_admission<P:AsRef<Path>>(p:P,a:Arc<dyn Admission>)->Result<Self>{Self::open_with_flags_and_admission(p,OpenFlags::default(),a)}
 pub fn open_with_flags<P:AsRef<Path>>(p:P,f:OpenFlags)->Result<Self>{Self::open_with_flags_and_admission(p,f,Arc::new(Deny))}
 pub fn open_with_flags_and_admission<P:AsRef<Path>>(p:P,f:OpenFlags,a:Arc<dyn Admission>)->Result<Self>{Self::open_disk(p.as_ref(),f,None,a)}
 pub fn open_with_flags_and_vfs_and_admission<P:AsRef<Path>>(p:P,f:OpenFlags,v:&str,a:Arc<dyn Admission>)->Result<Self>{Self::open_disk(p.as_ref(),f,Some(v),a)}
 fn open_disk(path:&Path,flags:OpenFlags,vfs:Option<&str>,admission:Arc<dyn Admission>)->Result<Self>{
  let gate=Gate::global();let guard=gate.acquire()?;
  if gate.stopped.load(Ordering::SeqCst){return Err(denied("Writer quarantined before open"))}
  admission.before_open(path,vfs).map_err(denied)?;
  // Fixed native recovery boundary only. No caller closure or application DML
  // can run under the recovery reserve. Opening alone may defer hot-journal
  // playback, so force one schema-header read before exposing the connection.
  let recovery=PhaseScope(IO_PHASE.with(|p|p.replace(IoPhase::Rollback)));
  let raw=match vfs{Some(v)=>rusqlite::Connection::open_with_flags_and_vfs(path,flags,v),None=>rusqlite::Connection::open_with_flags(path,flags)};
  let raw=match raw{Ok(raw)=>raw,Err(e)=>{gate.stopped.store(true,Ordering::SeqCst);return Err(e)}};
  if let Err(e)=raw.query_row("PRAGMA main.schema_version",[],|r|r.get::<_,i64>(0)) {gate.stopped.store(true,Ordering::SeqCst);return Err(e)}
  drop(recovery);
  let result=Self::wrap(raw,Some(path.to_path_buf()),admission,gate.clone());drop(guard);result
 }
 pub fn open_in_memory()->Result<Self>{let raw=rusqlite::Connection::open_in_memory()?;raw.execute_batch("PRAGMA temp_store=MEMORY")?;Self::wrap(raw,None,Arc::new(MemoryOnly),Gate::global())}
 pub fn open_in_memory_with_admission(a:Arc<dyn Admission>)->Result<Self>{Self::wrap(rusqlite::Connection::open_in_memory()?,None,a,Gate::global())}
 fn wrap(raw:rusqlite::Connection,path:Option<PathBuf>,admission:Arc<dyn Admission>,gate:Arc<Gate>)->Result<Self>{
  if gate.stopped.load(Ordering::SeqCst){return Err(denied("Writer quarantined before connection setup"))}if path.is_none(){raw.execute_batch("PRAGMA temp_store=MEMORY")?;}
  let internal=Arc::new(AtomicBool::new(false));let classification=Arc::new(AtomicU8::new(0));let user_auth:Arc<Mutex<Option<AuthHook>>>=Arc::new(Mutex::new(None));
  let (i,c,u)=(internal.clone(),classification.clone(),user_auth.clone());let memory=path.is_none();let policy=admission.clone();
  raw.authorizer(Some(move|ctx:AuthContext<'_>| {
   if i.load(Ordering::SeqCst){return Authorization::Allow}
   match ctx.action {
    AuthAction::Transaction{..}|AuthAction::Savepoint{..}=>return Authorization::Deny,
    AuthAction::Pragma{pragma_name,pragma_value}=>{c.store(1,Ordering::SeqCst);
     if memory&&((pragma_name.eq_ignore_ascii_case("temp_store")&&pragma_value.is_some_and(|v|!v.eq_ignore_ascii_case("memory")&&v!="2"))||pragma_name.eq_ignore_ascii_case("temp_store_directory")){return Authorization::Deny}
     if pragma_name.eq_ignore_ascii_case("journal_mode")&&pragma_value.is_some_and(|v|v.eq_ignore_ascii_case("off")){return Authorization::Deny}},
    AuthAction::Attach{..}|AuthAction::Detach{..}=>{c.store(1,Ordering::SeqCst);return Authorization::Deny},
    _=>{}
   }
   let policy_auth=policy.authorize(ctx);
   if policy_auth==Authorization::Deny{return Authorization::Deny}
   let user_auth=match u.lock(){Ok(mut h)=>h.as_mut().map_or(Authorization::Allow,|h|h(ctx)),Err(_)=>Authorization::Deny};
   if user_auth==Authorization::Deny{Authorization::Deny}else if policy_auth==Authorization::Ignore||user_auth==Authorization::Ignore{Authorization::Ignore}else{Authorization::Allow}
  }))?;
  Ok(Self{raw:Some(raw),path,admission,gate,terminal:Cell::new(false),failure:RefCell::new(None),tx:Cell::new(TxState::Idle),busy:Cell::new(false),internal,classification,user_auth})
 }
 /// Called after bounded rows have been fully materialized under this same
 /// explicit transaction. No gate acquisition: the transaction already owns it.
 /// Keep the returned lease alive through preparation and mutation, then drop
 /// before selecting the next chunk. Policy validates bounds/target/SQL family.
 fn validate_measured_work(&self,work:&MeasuredWork)->Result<()> {
  self.check()?;
  if self.tx.get()!=TxState::Active {return Err(denied("Measured work requires an active explicit transaction"))}
  if self.busy.get(){return Err(denied("Materialize the active result stream before admitting measured work"))}
  if work.rows==0||work.rows>128||work.rows!=work.mutations.len() as u64{return Err(denied("Measured scope requires 1..128 exact row mutations"))}
  match (work.target,work.temp_state) {
   (WorkTarget::MainEntries,None)=>{},
   (WorkTarget::TempPrograms,Some(s)) if (512..=65536).contains(&s.page_size)&&s.page_size.is_power_of_two()&&s.freelist_count<=s.page_count=>{},
   _=>return Err(denied("Measured TEMP work requires actual TEMP page state; main work must not supply it")),
  }
  let mut expanded=std::collections::HashSet::new();
  if work.mutations.iter().any(|m|m.sql.is_empty()||m.expanded_sql.is_empty()||!expanded.insert(m.expanded_sql.as_str())){return Err(denied("Measured mutation descriptors must be nonempty and unique"))}
  Ok(())
 }
 pub fn scope_measured_work(&self,work:MeasuredWork)->Result<Box<dyn Any>> {
  self.validate_measured_work(&work)?;self.admission.measured_work(work).map_err(denied)
 }
 /// Retryable preflight performs no mutation and leaves TX state/failure latch
 /// unchanged for capacity/validation refusal. First actual step still rechecks.
 pub fn try_scope_measured_work(&self,work:MeasuredWork)->std::result::Result<Box<dyn Any>,MeasuredPreflightError>{
  self.validate_measured_work(&work).map_err(MeasuredPreflightError::Sqlite)?;
  let state=match self.snapshot(){Ok(s)=>s,Err(e)=>{
   self.record(Phase::Admission,End::PendingRollback,&e,None);self.tx.set(TxState::Failed);
   return Err(MeasuredPreflightError::Sqlite(e))
  }};
  self.admission.preflight_measured_work(work,self.path.as_deref(),state)
 }
 pub fn automatic_growth_ready(&self)->bool {!self.must_close()&&self.admission.automatic_growth_ready()}
 pub fn must_close(&self)->bool {self.terminal.get()||self.gate.stopped.load(Ordering::SeqCst)||self.gate.lock.is_poisoned()}
 pub fn last_failure(&self)->Option<Failure>{self.failure.borrow().clone()}
 fn check(&self)->Result<()>{if self.must_close(){Err(denied("Writer quarantined; close and recover before further SQL"))}else if self.tx.get()==TxState::Failed{Err(denied("Transaction failed; explicit rollback required"))}else if self.tx.get()==TxState::Finished{Err(denied("Transaction already finished; drop transaction owner"))}else{Ok(())}}
 fn record(&self,phase:Phase,end:End,e:&Error,rollback:Option<String>){let extended_code=match e{Error::SqliteFailure(c,_)=>Some(c.extended_code),_=>None};*self.failure.borrow_mut()=Some(Failure{phase,end,extended_code,message:e.to_string(),rollback});if end==End::Unknown{self.terminal.set(true);self.gate.stopped.store(true,Ordering::SeqCst)}}
 fn control(&self,sql:&str)->Result<()>{let _scope=PhaseScope(IO_PHASE.with(|p|p.replace(match sql {"COMMIT"=>IoPhase::Commit,"ROLLBACK"=>IoPhase::Rollback,_=>IoPhase::Normal})));self.internal.store(true,Ordering::SeqCst);let r=self.raw().execute_batch(sql);self.internal.store(false,Ordering::SeqCst);r}
 fn snapshot(&self)->Result<DbState>{
  // Constant introspection only. Never use this idle state as transaction evidence.
  let n=|s:&str|self.raw().query_row(s,[],|r|r.get(0));
  Ok(DbState{page_count:n("PRAGMA main.page_count")?,page_size:n("PRAGMA main.page_size")?,freelist_count:n("PRAGMA main.freelist_count")?,max_page_count:n("PRAGMA main.max_page_count")?,journal_mode:self.raw().query_row("PRAGMA main.journal_mode",[],|r|r.get(0))?})
 }
 fn admit(&self,sql:&str,expanded_sql:Option<&str>,kind:OperationKind,readonly:Option<bool>)->Result<()>{let state=self.snapshot()?;self.admission.before(&WriteRequest{database:self.path.as_deref(),sql,expanded_sql,kind,transaction_active:self.tx.get()==TxState::Active,readonly,state}).map_err(denied)}
 fn lock(&self)->Result<HeldGuard<'_>>{self.check()?;let g=self.gate.acquire()?;self.check()?;Ok(g)}
 pub fn unchecked_transaction(&self)->Result<Transaction<'_>>{self.begin(TransactionBehavior::Deferred)}
 pub fn unchecked_transaction_with_behavior(&self,b:TransactionBehavior)->Result<Transaction<'_>>{self.begin(b)}
 pub fn transaction(&mut self)->Result<Transaction<'_>>{self.begin(TransactionBehavior::Deferred)}
 pub fn transaction_with_behavior(&mut self,b:TransactionBehavior)->Result<Transaction<'_>>{self.begin(b)}
 fn begin(&self,b:TransactionBehavior)->Result<Transaction<'_>>{
  self.check()?;self.failure.borrow_mut().take();if self.tx.get()!=TxState::Idle||self.busy.get(){return Err(denied("Nested transaction or active result stream"))}
  let guard=self.lock()?;let sql=match b{TransactionBehavior::Deferred=>"BEGIN DEFERRED",TransactionBehavior::Immediate=>"BEGIN IMMEDIATE",TransactionBehavior::Exclusive=>"BEGIN EXCLUSIVE",_=>return Err(denied("Unsupported transaction behavior"))};
  if let Err(e)=self.admit(sql,None,OperationKind::Begin,None){self.record(Phase::Admission,End::NotStarted,&e,None);return Err(e)}
  if let Err(e)=self.control(sql){self.record(Phase::Begin,End::Unknown,&e,None);return Err(e)}
  self.tx.set(TxState::Active);Ok(Transaction{db:self,guard:Some(guard),done:false})
 }
 pub fn prepare(&self,sql:&str)->Result<Statement<'_>>{
  // PRAGMA can mutate during sqlite3_prepare: guard compilation as well as step.
  let mut op=Operation::start(self,sql,None,OperationKind::Prepare,false,true)?;
  self.classification.store(0,Ordering::SeqCst);
  let raw=match self.raw().prepare(sql){Ok(s)=>s,Err(e)=>{
   // Ordinary prepare failure executed no statement; only prepare-time config
   // can have changed connection state. Preserve that distinction.
   op.config=self.classification.load(Ordering::SeqCst)!=0;op.error(&e);
   if let Some(f)=self.failure.borrow_mut().as_mut(){f.phase=Phase::Prepare;}
   return Err(e)
  }};
  let config=self.classification.load(Ordering::SeqCst)!=0;op.finish(true)?;
  Ok(Statement{db:self,raw,sql:sql.into(),config})
 }
 pub fn prepare_cached(&self,sql:&str)->Result<Statement<'_>>{self.prepare(sql)}
 pub fn execute<P:Params>(&self,sql:&str,p:P)->Result<usize>{self.prepare(sql)?.execute(p)}
 pub fn query_row<T,P:Params,F:FnOnce(&Row<'_>)->Result<T>>(&self,sql:&str,p:P,f:F)->Result<T>{self.prepare(sql)?.query_row(p,f)}
 /// Script is one admitted operation. Outside explicit transactions an error is
 /// Unknown: configuration scripts can partially succeed and cannot be undone.
 /// Transaction controls and ATTACH are rejected by permanent authorizer.
 pub fn execute_batch(&self,sql:&str)->Result<()>{let mut op=Operation::start(self,sql,None,OperationKind::Script,false,true)?;let r=self.raw().execute_batch(sql);match r{Ok(())=>op.finish(true),Err(e)=>{op.error(&e);Err(e)}}}
 /// Read-only URI attachment only: no arbitrary writable attached database.
 pub fn attach_readonly_uri(&self,uri:&str,schema:&str)->Result<()> {
  valid_name(schema)?;if self.path.is_none(){return Err(denied("Private memory database cannot attach disk storage"))}if matches!(schema,"main"|"temp")||!uri.starts_with("file:")||!uri.ends_with("?mode=ro")||uri[..uri.len().saturating_sub(8)].contains(['?','&','\0']){return Err(denied("Expected encoded file: URI with sole mode=ro query"))}
  if self.tx.get()!=TxState::Idle{return Err(denied("Attach requires idle connection"))}
  let sql=format!("ATTACH DATABASE ?1 AS {schema}");let mut op=Operation::start(self,&sql,Some(uri),OperationKind::Configuration,false,true)?;
  self.internal.store(true,Ordering::SeqCst);let result=self.raw().execute(&sql,[uri]);self.internal.store(false,Ordering::SeqCst);
  let result=result.and_then(|_|self.raw().is_readonly(schema)).and_then(|ro|if ro{Ok(())}else{Err(denied("Attached database was not read-only"))});
  match result{Ok(())=>op.finish(true),Err(e)=>{op.error(&e);Err(e)}}
 }
 pub fn detach(&self,schema:&str)->Result<()> {valid_name(schema)?;if matches!(schema,"main"|"temp")||self.tx.get()!=TxState::Idle{return Err(denied("Detach requires idle user schema"))}let sql=format!("DETACH DATABASE {schema}");let mut op=Operation::start(self,&sql,None,OperationKind::Configuration,false,true)?;self.internal.store(true,Ordering::SeqCst);let result=self.raw().execute_batch(&sql);self.internal.store(false,Ordering::SeqCst);match result{Ok(())=>op.finish(true),Err(e)=>{op.error(&e);Err(e)}}}
 pub fn pragma_query_value<T,F:FnOnce(&Row<'_>)->Result<T>>(&self,schema:Option<&str>,name:&str,f:F)->Result<T>{valid_name(name)?;if let Some(s)=schema{valid_name(s)?}let sql=format!("PRAGMA {}{name}",schema.map(|s|format!("{s}.")).unwrap_or_default());self.query_row(&sql,[],f)}
 pub fn pragma_update<V:rusqlite::ToSql>(&self,schema:Option<&str>,name:&str,value:V)->Result<()> {valid_name(name)?;if let Some(s)=schema{valid_name(s)?}let sql=format!("PRAGMA {}{name}",schema.map(|s|format!("{s}.")).unwrap_or_default());let expanded=format!("{sql} = {:?}",value.to_sql()?);let mut op=Operation::start(self,&sql,Some(&expanded),OperationKind::Configuration,false,true)?;match self.raw().pragma_update(schema,name,value){Ok(())=>op.finish(true),Err(e)=>{op.error(&e);Err(e)}}}
 pub fn last_insert_rowid(&self)->i64{self.raw().last_insert_rowid()}
 pub fn total_changes(&self)->u64{self.raw().total_changes()}
 pub fn close(mut self)->std::result::Result<(),(Self,Error)>{
  let gate=self.gate.clone();let guard=if gate.held_here(){None}else{Some(gate.lock.lock().unwrap_or_else(|p|p.into_inner()))};
  let _scope=PhaseScope(IO_PHASE.with(|p|p.replace(IoPhase::Rollback)));
  let result=self.raw.take().expect("connection present until close").close();
  match result{Ok(())=>{drop(guard);Ok(())},Err((raw,e))=>{self.raw=Some(raw);self.record(Phase::Rollback,End::Unknown,&e,None);drop(guard);Err((self,e))}}
 }
 pub fn is_autocommit(&self)->bool{self.raw().is_autocommit()}
 pub fn path(&self)->Option<&str>{self.raw().path()}
 pub fn busy_timeout(&self,t:Duration)->Result<()>{self.check()?;self.raw().busy_timeout(t)}
 pub fn get_interrupt_handle(&self)->rusqlite::InterruptHandle{self.raw().get_interrupt_handle()}
 pub fn progress_handler<F:FnMut()->bool+Send+'static>(&self,n:i32,f:Option<F>)->Result<()>{self.raw().progress_handler(n,f)}
 pub fn authorizer<F:for<'a> FnMut(AuthContext<'a>)->Authorization+Send+'static>(&self,f:Option<F>)->Result<()>{*self.user_auth.lock().map_err(|_|denied("Authorizer poisoned"))?=f.map(|f|Box::new(f)as AuthHook);Ok(())}
 pub fn create_collation<C:Fn(&str,&str)->std::cmp::Ordering+Send+'static,N:rusqlite::Name>(&self,n:N,c:C)->Result<()>{self.check()?;self.raw().create_collation(n,c)}
 pub fn create_scalar_function<F,N:rusqlite::Name,T>(&self,n:N,a:i32,flags:rusqlite::functions::FunctionFlags,f:F)->Result<()> where F:Fn(&rusqlite::functions::Context<'_>)->Result<T>+Send+'static,T:rusqlite::functions::SqlFnOutput {self.check()?;self.raw().create_scalar_function(n,a,flags,f)}
}
impl std::fmt::Debug for Connection {fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.debug_struct("GuardedConnection").field("path",&self.path).field("must_close",&self.must_close()).finish()}}
impl Drop for Connection {fn drop(&mut self){
 if self.raw.is_none(){return;}
 // sqlite3_close can rollback/checkpoint. Keep native teardown under the same
 // gate, including after quarantine; no application SQL is issued here.
 let guard=if self.gate.held_here(){None}else{Some(self.gate.lock.lock().unwrap_or_else(|p|p.into_inner()))};
 let _scope=PhaseScope(IO_PHASE.with(|p|p.replace(IoPhase::Rollback)));
 drop(self.raw.take());drop(guard);
}}
pub struct Transaction<'a>{db:&'a Connection,guard:Option<HeldGuard<'a>>,done:bool}
impl std::ops::Deref for Transaction<'_>{type Target=Connection;fn deref(&self)->&Connection{self.db}}
impl Transaction<'_>{
 pub fn commit(mut self)->Result<()>{self.db.check()?;if self.db.busy.get(){return Err(denied("Active result stream at COMMIT"))}let r=self.db.control("COMMIT");match &r{Ok(())=>self.db.tx.set(TxState::Finished),Err(e)=>self.db.record(Phase::Commit,End::Unknown,e,None)}self.done=true;r}
 pub fn rollback(mut self)->Result<()>{let r=self.rollback_inner();self.done=true;r}
 fn rollback_inner(&self)->Result<()>{if self.db.must_close(){return Err(denied("Unknown outcome; no cleanup SQL"))}if self.db.busy.get(){let e=denied("Active result stream at ROLLBACK");self.db.record(Phase::Rollback,End::Unknown,&e,None);return Err(e)}let r=self.db.control("ROLLBACK");match &r{Ok(())=>{self.db.tx.set(TxState::Finished);if let Some(f)=self.db.failure.borrow_mut().as_mut(){f.end=End::RolledBack}},Err(e)=>{let pending=self.db.failure.borrow().clone();if let Some(f)=pending.filter(|f|f.end==End::PendingRollback){let mut f=f;f.end=End::Unknown;f.rollback=Some(e.to_string());*self.db.failure.borrow_mut()=Some(f);self.db.terminal.set(true);self.db.gate.stopped.store(true,Ordering::SeqCst);}else{self.db.record(Phase::Rollback,End::Unknown,e,None)}}}r}
}
impl Drop for Transaction<'_>{fn drop(&mut self){if !self.done&&!self.db.must_close(){let _=self.rollback_inner();}self.db.tx.set(TxState::Idle);self.guard.take();}}
struct Operation<'a>{db:&'a Connection,guard:Option<HeldGuard<'a>>,owned_tx:bool,writing:bool,config:bool,finished:bool}
impl<'a> Operation<'a>{
 fn start(db:&'a Connection,sql:&str,expanded:Option<&str>,kind:OperationKind,writing:bool,config:bool)->Result<Self>{
  db.check()?;if db.busy.get(){return Err(denied("Reentrant SQL while result stream active"))}
  let guard=if db.tx.get()==TxState::Idle{Some(db.lock()?)}else{None};
  if let Err(e)=db.admit(sql,expanded,kind,if kind==OperationKind::Statement{Some(!writing)}else{None}){if db.tx.get()==TxState::Active{db.tx.set(TxState::Failed)}db.record(Phase::Admission,End::NotStarted,&e,None);return Err(e)}
  let owned_tx=guard.is_some()&&writing&&!config;
  if owned_tx {if let Err(e)=db.control("BEGIN DEFERRED"){db.record(Phase::Begin,End::Unknown,&e,None);return Err(e)}}
  db.busy.set(true);Ok(Self{db,guard,owned_tx,writing,config,finished:false})
 }
 fn error(&mut self,e:&Error){if self.config{self.db.record(Phase::Configuration,End::Unknown,e,None)}else if self.owned_tx{match self.db.control("ROLLBACK"){Ok(())=>self.db.record(Phase::Dml,End::RolledBack,e,None),Err(r)=>self.db.record(Phase::Dml,End::Unknown,e,Some(r.to_string()))}}else if self.db.tx.get()==TxState::Active{self.db.record(Phase::Dml,End::PendingRollback,e,None);self.db.tx.set(TxState::Failed)}else{self.db.record(Phase::Dml,End::NotStarted,e,None)}self.finished=true;}
 fn finish(&mut self,complete:bool)->Result<()>{if self.finished{return Ok(())}if self.db.must_close(){self.finished=true;return Err(denied("Writer quarantined"))}if !complete&&self.writing {let e=denied("Writable result stream abandoned before SQLITE_DONE");self.error(&e);return Err(e)}if self.owned_tx{if let Err(e)=self.db.control("COMMIT"){self.db.record(Phase::Commit,End::Unknown,&e,None);self.finished=true;return Err(e)}}self.finished=true;Ok(())}
}
impl Drop for Operation<'_>{fn drop(&mut self){if !self.finished{let _=self.finish(false);}self.db.busy.set(false);self.guard.take();}}
pub struct Statement<'a>{db:&'a Connection,raw:rusqlite::Statement<'a>,sql:String,config:bool}
impl Statement<'_>{
 /// Bind only; do not step or expose the raw statement. Used to construct an
 /// exact one-use mutation allowlist before granting a measured scope.
 pub fn expanded_for<P:Params>(&mut self,p:P)->Result<String>{
  self.db.check()?;if self.db.busy.get(){return Err(denied("Cannot bind while a result stream is active"))}
  p.__bind_in(&mut self.raw)?;
  self.raw.expanded_sql().ok_or_else(||denied("SQLite could not expand the bound mutation"))
 }
 pub fn readonly(&self)->bool{self.raw.readonly()}
 pub fn execute<P:Params>(&mut self,p:P)->Result<usize>{self.db.check()?;p.__bind_in(&mut self.raw)?;let expanded=self.raw.expanded_sql();let mut op=Operation::start(self.db,&self.sql,expanded.as_deref(),if self.config{OperationKind::Configuration}else{OperationKind::Statement},!self.raw.readonly(),self.config)?;match self.raw.raw_execute(){Ok(n)=>{op.finish(true)?;Ok(n)},Err(e)=>{op.error(&e);Err(e)}}}
 pub fn query<P:Params>(&mut self,p:P)->Result<Rows<'_>>{self.db.check()?;p.__bind_in(&mut self.raw)?;let expanded=self.raw.expanded_sql();let op=Operation::start(self.db,&self.sql,expanded.as_deref(),if self.config{OperationKind::Configuration}else{OperationKind::Statement},!self.raw.readonly(),self.config)?;Ok(Rows{raw:Some(self.raw.raw_query()),op,done:false})}
 pub fn query_map<T,P:Params,F:FnMut(&Row<'_>)->Result<T>>(&mut self,p:P,f:F)->Result<MappedRows<'_,F>>{Ok(MappedRows{rows:self.query(p)?,f})}
 pub fn query_row<T,P:Params,F:FnOnce(&Row<'_>)->Result<T>>(&mut self,p:P,f:F)->Result<T>{let mut rows=self.query(p)?;let value=match rows.next()?{Some(row)=>f(row),None=>Err(Error::QueryReturnedNoRows)}?;while rows.next()?.is_some(){}Ok(value)}
 pub fn column_count(&self)->usize{self.raw.column_count()}
 pub fn parameter_count(&self)->usize{self.raw.parameter_count()}
}
pub struct Rows<'a>{raw:Option<rusqlite::Rows<'a>>,op:Operation<'a>,done:bool}
impl<'a> Rows<'a>{pub fn next(&mut self)->Result<Option<&Row<'a>>>{if self.done{return Ok(None)}self.op.db.check()?;match self.raw.as_mut().unwrap().next(){Ok(Some(r))=>Ok(Some(r)),Ok(None)=>{self.done=true;self.op.finish(true)?;Ok(None)},Err(e)=>{self.done=true;self.op.error(&e);Err(e)}}}}
impl Drop for Rows<'_>{fn drop(&mut self){drop(self.raw.take());if !self.done{let _=self.op.finish(false);}}}
pub struct MappedRows<'a,F>{rows:Rows<'a>,f:F}
impl<T,F:FnMut(&Row<'_>)->Result<T>> Iterator for MappedRows<'_,F>{type Item=Result<T>;fn next(&mut self)->Option<Self::Item>{match self.rows.next(){Ok(Some(r))=>Some((self.f)(r)),Ok(None)=>None,Err(e)=>Some(Err(e))}}}
#[cfg(test)] mod tests {
 use super::*;
 struct Fixture;
 impl Admission for Fixture {fn before(&self,_:&WriteRequest<'_>)->std::result::Result<(),String>{Ok(())}}
 fn db()->Connection{Connection::wrap(rusqlite::Connection::open_in_memory().unwrap(),None,Arc::new(Fixture),Gate::isolated()).unwrap()}
 fn refusing_begin_db()->(Connection,Arc<AtomicBool>){
  struct RefuseBegin(Arc<AtomicBool>);
  impl Admission for RefuseBegin {
   fn before(&self,r:&WriteRequest<'_>)->std::result::Result<(),String>{
    if r.kind==OperationKind::Begin {
     assert_eq!(r.sql,"BEGIN IMMEDIATE");
     if self.0.load(Ordering::SeqCst){return Err("BEGIN refused before SQL".into())}
    }
    Ok(())
   }
  }
  let refuse=Arc::new(AtomicBool::new(true));
  let d=Connection::wrap(rusqlite::Connection::open_in_memory().unwrap(),None,Arc::new(RefuseBegin(refuse.clone())),Gate::isolated()).unwrap();
  (d,refuse)
 }
 #[test] fn unchecked_behavior_admission_failure_records_not_started_and_releases_gate(){
  let (d,refuse)=refusing_begin_db();
  assert!(d.unchecked_transaction_with_behavior(TransactionBehavior::Immediate).is_err());
  let failure=d.last_failure().unwrap();
  assert_eq!(failure.phase,Phase::Admission);assert_eq!(failure.end,End::NotStarted);
  assert_eq!(failure.extended_code,Some(rusqlite::ffi::SQLITE_ABORT));assert_eq!(failure.rollback,None);
  assert!(failure.message.contains("BEGIN refused before SQL"));
  assert!(d.is_autocommit());assert!(d.tx.get()==TxState::Idle);assert!(!d.must_close());
  refuse.store(false,Ordering::SeqCst);
  let tx=d.unchecked_transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
  assert!(d.last_failure().is_none());assert!(!d.is_autocommit());tx.rollback().unwrap();
  assert_eq!(d.query_row("SELECT 1",[],|r|r.get::<_,i64>(0)).unwrap(),1);
 }
 #[test] fn unchecked_behavior_refuses_nested_transaction_without_stale_admission(){
  let (d,refuse)=refusing_begin_db();
  assert!(d.unchecked_transaction_with_behavior(TransactionBehavior::Immediate).is_err());
  assert_eq!(d.last_failure().unwrap().end,End::NotStarted);refuse.store(false,Ordering::SeqCst);
  let tx=d.unchecked_transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
  assert!(d.unchecked_transaction_with_behavior(TransactionBehavior::Exclusive).is_err());
  assert!(!d.is_autocommit());assert!(d.tx.get()==TxState::Active);assert!(!d.must_close());
  assert!(d.last_failure().is_none());tx.rollback().unwrap();
  assert_eq!(d.query_row("SELECT 1",[],|r|r.get::<_,i64>(0)).unwrap(),1);
 }
 #[test] fn unchecked_behavior_refuses_live_stream_without_stale_admission(){
  let (d,refuse)=refusing_begin_db();
  assert!(d.unchecked_transaction_with_behavior(TransactionBehavior::Immediate).is_err());
  let mut s=d.prepare("SELECT 1").unwrap();let mut rows=s.query([]).unwrap();
  assert!(rows.next().unwrap().is_some());assert_eq!(d.last_failure().unwrap().end,End::NotStarted);
  assert!(d.unchecked_transaction_with_behavior(TransactionBehavior::Immediate).is_err());
  assert!(d.is_autocommit());assert!(d.tx.get()==TxState::Idle);assert!(!d.must_close());
  assert!(d.last_failure().is_none());drop(rows);drop(s);refuse.store(false,Ordering::SeqCst);
  d.unchecked_transaction_with_behavior(TransactionBehavior::Immediate).unwrap().commit().unwrap();
  assert_eq!(d.query_row("SELECT 1",[],|r|r.get::<_,i64>(0)).unwrap(),1);
 }
 #[test] fn unchecked_behavior_preserves_terminal_failure_when_check_rejects(){
  let d=db();assert!(d.execute_batch("CREATE TABLE t(x); INVALID SQL").is_err());
  let before=d.last_failure().unwrap();assert_eq!(before.end,End::Unknown);assert!(d.must_close());
  assert!(d.unchecked_transaction_with_behavior(TransactionBehavior::Immediate).is_err());
  let after=d.last_failure().unwrap();
  assert_eq!(after.phase,before.phase);assert_eq!(after.end,before.end);
  assert_eq!(after.extended_code,before.extended_code);assert_eq!(after.message,before.message);
  assert_eq!(after.rollback,before.rollback);assert!(d.must_close());
 }
 #[test] fn transaction_commit_and_drop_rollback(){let mut d=db();d.execute_batch("CREATE TABLE t(x UNIQUE)").unwrap();{let t=d.transaction().unwrap();t.execute("INSERT INTO t VALUES(1)",[]).unwrap();t.commit().unwrap();}{let t=d.transaction().unwrap();t.execute("INSERT INTO t VALUES(2)",[]).unwrap();}assert_eq!(d.query_row("SELECT count(*) FROM t",[],|r|r.get::<_,i64>(0)).unwrap(),1);}
 #[test] fn dml_error_is_pending_until_explicit_rollback(){let mut d=db();d.execute_batch("CREATE TABLE t(x UNIQUE);INSERT INTO t VALUES(1)").unwrap();let t=d.transaction().unwrap();t.execute("INSERT INTO t VALUES(2)",[]).unwrap();assert!(t.execute("INSERT INTO t VALUES(1)",[]).is_err());assert_eq!(t.last_failure().unwrap().end,End::PendingRollback);assert!(t.execute("INSERT INTO t VALUES(3)",[]).is_err());t.rollback().unwrap();assert_eq!(d.last_failure().unwrap().end,End::RolledBack);assert_eq!(d.query_row("SELECT count(*) FROM t",[],|r|r.get::<_,i64>(0)).unwrap(),1);}
 #[test] fn standalone_unique_failure_rolls_back(){let d=db();d.execute_batch("CREATE TABLE t(x UNIQUE);INSERT INTO t VALUES(1)").unwrap();assert!(d.execute("INSERT INTO t VALUES(1)",[]).is_err());assert_eq!(d.last_failure().unwrap().end,End::RolledBack);assert!(!d.must_close());d.execute("INSERT INTO t VALUES(2)",[]).unwrap();}
 #[test] fn prepared_writes_returning_and_map(){let d=db();d.execute_batch("CREATE TABLE t(x)").unwrap();let mut s=d.prepare("INSERT INTO t VALUES(1),(2) RETURNING x").unwrap();assert_eq!(s.query_map([],|r|r.get::<_,i64>(0)).unwrap().collect::<Result<Vec<_>>>().unwrap(),vec![1,2]);drop(s);assert_eq!(d.query_row("SELECT sum(x) FROM t",[],|r|r.get::<_,i64>(0)).unwrap(),3);}
 #[test] fn abandoning_returning_rolls_back(){let d=db();d.execute_batch("CREATE TABLE t(x)").unwrap();{let mut s=d.prepare("INSERT INTO t VALUES(1),(2) RETURNING x").unwrap();let mut rows=s.query([]).unwrap();assert!(rows.next().unwrap().is_some());}assert_eq!(d.last_failure().unwrap().end,End::RolledBack);assert_eq!(d.query_row("SELECT count(*) FROM t",[],|r|r.get::<_,i64>(0)).unwrap(),0);}
 #[test] fn old_prepared_statement_rejected_after_terminal(){let d=db();d.execute_batch("CREATE TABLE t(x)").unwrap();let mut old=d.prepare("INSERT INTO t VALUES(9)").unwrap();assert!(d.execute_batch("INSERT INTO t VALUES(1); INVALID SQL").is_err());assert!(d.must_close());assert!(old.execute([]).is_err());assert!(d.query_row("SELECT 1",[],|r|r.get::<_,i64>(0)).is_err());}
 #[test] fn raw_transaction_control_cannot_escape_gate(){let d=db();assert!(d.execute_batch("BEGIN; CREATE TABLE t(x); COMMIT").is_err());assert!(d.must_close());}
 #[test] fn off_journal_is_rejected(){let d=db();assert!(d.execute_batch("PRAGMA journal_mode=OFF").is_err());assert!(d.must_close());}
 #[test] fn pragma_query_row_mutation_is_admitted(){let d=db();let n=d.query_row("PRAGMA main.max_page_count=100",[],|r|r.get::<_,u64>(0)).unwrap();assert_eq!(n,100);}
 #[test] fn default_policy_has_no_unguarded_fallback(){let d=Connection::wrap(rusqlite::Connection::open_in_memory().unwrap(),None,Arc::new(Deny),Gate::isolated()).unwrap();assert!(d.execute_batch("CREATE TABLE t(x)").is_err());assert!(!d.must_close());}
 #[test] fn two_connections_share_quarantine(){let g=Gate::isolated();let a=Connection::wrap(rusqlite::Connection::open_in_memory().unwrap(),None,Arc::new(Fixture),g.clone()).unwrap();let b=Connection::wrap(rusqlite::Connection::open_in_memory().unwrap(),None,Arc::new(Fixture),g).unwrap();let mut stale=b.prepare("SELECT 1").unwrap();assert!(a.execute_batch("CREATE TABLE t(x); INVALID SQL").is_err());assert!(b.must_close());assert!(stale.query([]).is_err());}
 #[test] fn admission_happens_before_pragma_prepare(){struct Refuse;impl Admission for Refuse {fn before(&self,_:&WriteRequest<'_>)->std::result::Result<(),String>{Err("denied".into())}}let d=Connection::wrap(rusqlite::Connection::open_in_memory().unwrap(),None,Arc::new(Refuse),Gate::isolated()).unwrap();let before=d.raw().query_row("PRAGMA foreign_keys",[],|r|r.get::<_,i64>(0)).unwrap();assert!(d.prepare(&format!("PRAGMA foreign_keys={}",1-before)).is_err());assert_eq!(d.raw().query_row("PRAGMA foreign_keys",[],|r|r.get::<_,i64>(0)).unwrap(),before);}
 #[test] fn admission_authorizer_survives_replacement_and_clear(){
  struct Policy;impl Admission for Policy {fn before(&self,_:&WriteRequest<'_>)->std::result::Result<(),String>{Ok(())}fn authorize(&self,c:AuthContext<'_>)->Authorization {if matches!(c.action,AuthAction::CreateTable{table_name:"forbidden"}){Authorization::Deny}else{Authorization::Allow}}}
  let d=Connection::wrap(rusqlite::Connection::open_in_memory().unwrap(),None,Arc::new(Policy),Gate::isolated()).unwrap();
  d.authorizer(Some(|_:AuthContext<'_>|Authorization::Allow)).unwrap();assert!(d.prepare("CREATE TABLE forbidden(x)").is_err());assert!(!d.must_close());
  d.authorizer(None::<fn(AuthContext<'_>)->Authorization>).unwrap();assert!(d.prepare("CREATE TABLE forbidden(x)").is_err());d.execute("CREATE TABLE permitted(x)",[]).unwrap();
 }
 #[test] fn capacity_capability_defaults_false_and_stops_on_quarantine(){
  assert!(!db().automatic_growth_ready());struct Ready;impl Admission for Ready {fn before(&self,_:&WriteRequest<'_>)->std::result::Result<(),String>{Ok(())}fn automatic_growth_ready(&self)->bool{true}}
  let d=Connection::wrap(rusqlite::Connection::open_in_memory().unwrap(),None,Arc::new(Ready),Gate::isolated()).unwrap();assert!(d.automatic_growth_ready());assert!(d.execute_batch("CREATE TABLE t(x); INVALID SQL").is_err());assert!(!d.automatic_growth_ready());
 }

 #[test] fn measured_scope_requires_active_transaction_and_default_refuses(){
  let d=db();let work=MeasuredWork{target:WorkTarget::MainEntries,rows:1,old_bytes:50,new_bytes:80,mutations:vec![PlannedMutation{sql:"UPDATE entry SET refresh=-1 WHERE id=?".into(),expanded_sql:"UPDATE entry SET refresh=-1 WHERE id=1".into()}],temp_state:None};
  assert!(d.scope_measured_work(work.clone()).is_err());let tx=d.unchecked_transaction().unwrap();
  assert!(tx.scope_measured_work(work).is_err());assert!(!tx.must_close());tx.rollback().unwrap();
 }
 #[test] fn measured_scope_lease_drops_without_reacquiring_gate(){
  struct Lease(Arc<AtomicU8>);impl Drop for Lease {fn drop(&mut self){self.0.fetch_add(1,Ordering::SeqCst);}}
  struct Policy(Arc<AtomicU8>);impl Admission for Policy {
   fn before(&self,_:&WriteRequest<'_>)->std::result::Result<(),String>{Ok(())}
   fn measured_work(&self,w:MeasuredWork)->std::result::Result<Box<dyn Any>,String>{
    if w.target!=WorkTarget::TempPrograms||w.rows!=2||w.old_bytes!=30||w.new_bytes!=90{return Err("unexpected measurement".into())}
    Ok(Box::new(Lease(self.0.clone())))
   }
  }
  let dropped=Arc::new(AtomicU8::new(0));let d=Connection::wrap(rusqlite::Connection::open_in_memory().unwrap(),None,Arc::new(Policy(dropped.clone())),Gate::isolated()).unwrap();
  let tx=d.unchecked_transaction().unwrap();let lease=tx.scope_measured_work(MeasuredWork{target:WorkTarget::TempPrograms,rows:2,old_bytes:30,new_bytes:90,mutations:vec![PlannedMutation{sql:"DELETE FROM program_entry WHERE id=?".into(),expanded_sql:"DELETE FROM program_entry WHERE id=-1".into()},PlannedMutation{sql:"DELETE FROM program_entry WHERE id=?".into(),expanded_sql:"DELETE FROM program_entry WHERE id=-2".into()}],temp_state:Some(MeasuredDbState{page_count:2,page_size:4096,freelist_count:0})}).unwrap();
  assert_eq!(dropped.load(Ordering::SeqCst),0);drop(lease);assert_eq!(dropped.load(Ordering::SeqCst),1);tx.rollback().unwrap();
 }
 #[test] fn measured_scope_refuses_live_rows_before_policy_call(){
  let d=db();let tx=d.unchecked_transaction().unwrap();let mut s=tx.prepare("SELECT 1").unwrap();let rows=s.query([]).unwrap();
  let error=tx.scope_measured_work(MeasuredWork{target:WorkTarget::MainEntries,rows:1,old_bytes:0,new_bytes:1,mutations:vec![],temp_state:None}).unwrap_err();
  assert!(error.to_string().contains("Materialize"));drop(rows);drop(s);tx.rollback().unwrap();
 }

 #[test] fn expanded_binding_never_steps_mutation(){
  let d=db();d.execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY,x); INSERT INTO t VALUES(1,2)").unwrap();
  let tx=d.unchecked_transaction().unwrap();let mut s=tx.prepare("UPDATE t SET x=? WHERE id=?").unwrap();
  assert_eq!(s.expanded_for(rusqlite::params![9,1]).unwrap(),"UPDATE t SET x=9 WHERE id=1");
  assert_eq!(tx.query_row("SELECT x FROM t WHERE id=1",[],|r|r.get::<_,i64>(0)).unwrap(),2);drop(s);tx.rollback().unwrap();
 }
 #[test] fn malformed_measured_descriptors_are_refused_before_policy(){
  let d=db();let tx=d.unchecked_transaction().unwrap();let mutation=PlannedMutation{sql:"DELETE FROM t WHERE id=?".into(),expanded_sql:"DELETE FROM t WHERE id=1".into()};
  let work=MeasuredWork{target:WorkTarget::MainEntries,rows:2,old_bytes:20,new_bytes:0,mutations:vec![mutation.clone(),mutation],temp_state:None};
  assert!(tx.scope_measured_work(work).unwrap_err().to_string().contains("unique"));tx.rollback().unwrap();
 }

 #[test] fn private_memory_measured_scope_remains_usable(){
  let d=Connection::wrap(rusqlite::Connection::open_in_memory().unwrap(),None,Arc::new(MemoryOnly),Gate::isolated()).unwrap();
  d.execute_batch("CREATE TABLE entry(id INTEGER PRIMARY KEY,refresh INTEGER);INSERT INTO entry VALUES(1,0)").unwrap();let tx=d.unchecked_transaction().unwrap();
  let sql="UPDATE entry SET refresh=-1 WHERE id=?";let mut stmt=tx.prepare(sql).unwrap();let expanded_sql=stmt.expanded_for([1]).unwrap();
  let lease=tx.scope_measured_work(MeasuredWork{target:WorkTarget::MainEntries,rows:1,old_bytes:20,new_bytes:20,mutations:vec![PlannedMutation{sql:sql.into(),expanded_sql}],temp_state:None}).unwrap();
  stmt.execute([1]).unwrap();drop(stmt);drop(lease);tx.commit().unwrap();
  assert_eq!(d.query_row("SELECT refresh FROM entry",[],|r|r.get::<_,i64>(0)).unwrap(),-1);
 }

}
