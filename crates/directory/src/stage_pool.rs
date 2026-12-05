//! Four service-owned SQLite stages. A loan moves worker -> Ready -> actor.
//! The pool never reuses a file until actual DETACH, or retirement before ATTACH.
use crate::io_pool::JobMeta;
use fm_contracts::*;
use rusqlite::{Connection,Transaction,params};
use std::{path::{Path,PathBuf},sync::{Arc,Mutex},fs::{File,OpenOptions}};
const LIMIT:usize=4;
pub(super) fn configure_file(db: &Connection) -> Result<()> {
    crate::sqlite_paths::configure_private_pages(db, 256 * 1024 * 1024).map_err(err)?;
    db.execute_batch("PRAGMA cache_size=-1024; PRAGMA journal_mode=DELETE; PRAGMA synchronous=OFF;").map_err(err)
}
const SCHEMA:&str="CREATE TABLE stage(base BLOB PRIMARY KEY,path BLOB,name TEXT,key TEXT,kind TEXT,volume INTEGER,object INTEGER,dir INTEGER,link INTEGER,size INTEGER,modified INTEGER,details TEXT); CREATE TABLE bad(base BLOB PRIMARY KEY,name TEXT,message TEXT);";
const CONTEXT:&str="CREATE TABLE context(serial INTEGER,owner TEXT);";
type Result<T>=std::result::Result<T,String>;
fn err(e:impl std::fmt::Display)->String{e.to_string()}
struct Core{file:PathBuf,db:Option<Connection>,reservation:Option<File>,serial:i64,rebuild:bool}
impl Core{
 fn initialise(&mut self)->Result<()>{
  if self.db.is_none(){
   let mut o=OpenOptions::new();o.read(true).write(true).create_new(true);
   #[cfg(windows)]{use std::os::windows::fs::OpenOptionsExt;o.share_mode(1|2);}
   self.reservation=Some(o.open(&self.file).map_err(err)?);
   let mut db=crate::sqlite_paths::open(&self.file, rusqlite::OpenFlags::default())?;configure_file(&db)?;
   {let tx=db.transaction().map_err(err)?;tx.execute_batch(SCHEMA).map_err(err)?;tx.execute_batch(CONTEXT).map_err(err)?;tx.commit().map_err(err)?;}
   self.db=Some(db);self.rebuild=false;
  }else if self.rebuild{
   let tx=self.db.as_mut().unwrap().transaction().map_err(err)?;
   tx.execute_batch("DROP TABLE IF EXISTS stage;DROP TABLE IF EXISTS bad;DROP TABLE IF EXISTS context;").map_err(err)?;
   tx.execute_batch(SCHEMA).map_err(err)?;tx.execute_batch(CONTEXT).map_err(err)?;tx.commit().map_err(err)?;self.rebuild=false;
  }
  Ok(())
 }
}
impl Drop for Core{fn drop(&mut self){
 // The create_new reservation is the ownership receipt. Inline-only slots
 // never created a file and must not remove an independently created path.
 let owned=self.reservation.is_some();self.db.take();self.reservation.take();
 if !owned{return;}
 for p in [&self.file,&self.file.with_extension("sqlite-journal")]{if let Err(e)=std::fs::remove_file(p){if e.kind()!=std::io::ErrorKind::NotFound{fm_contracts::directory_timing::emit("stage_pool_cleanup_failed",p,serde_json::json!({"error":e.to_string()}));}}}
}}
struct State{idle:Vec<Core>,quarantine:Vec<Core>,created:usize,closed:bool,_keep_cache:Box<dyn Send>}
struct Shared{state:Mutex<State>,root:PathBuf,init:std::sync::OnceLock<Result<()>>}
impl Drop for Shared{fn drop(&mut self){
 let s=self.state.get_mut().unwrap_or_else(|e|e.into_inner());s.idle.clear();s.quarantine.clear();
 // A successful create_dir receipt is required, even for an empty directory.
 if !self.init.get().is_some_and(|r|r.is_ok()){return;}
 // Nonrecursive removal of exactly this unique, owned pool directory.
 if let Err(e)=std::fs::remove_dir(&self.root){if e.kind()!=std::io::ErrorKind::NotFound{fm_contracts::directory_timing::emit("stage_pool_directory_cleanup_failed",&self.root,serde_json::json!({"error":e.to_string()}));}}
}}
#[derive(Clone)]pub(crate) struct Pool{shared:Arc<Shared>}
impl Pool{
 pub(crate) fn new(cache:PathBuf,keep:impl Send+'static)->Self{
  static NEXT:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(0);
  let n=NEXT.fetch_add(1,std::sync::atomic::Ordering::Relaxed);let t=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
  Self{shared:Arc::new(Shared{root:cache.join(format!("stage-pool-{}-{t}-{n}",std::process::id())),init:Default::default(),state:Mutex::new(State{idle:vec![],quarantine:vec![],created:0,closed:false,_keep_cache:Box::new(keep)})})}
 }
 pub(crate) fn available(&self)->bool{
  // A permanently failed pool must surface an error, not leave work Loading forever.
  self.shared.state.lock().map_or(true,|s|s.closed||!s.idle.is_empty()||s.created<LIMIT||s.quarantine.len()==LIMIT)
 }
 pub(crate) fn take(&self)->Result<Loan>{
  let mut s=self.shared.state.lock().map_err(|_|"stage pool state poisoned")?;
  if s.closed{return Err("stage pool closed".into())}
  let mut core=if let Some(c)=s.idle.pop(){c}else if s.created<LIMIT{
   let id=s.created;s.created+=1;Core{file:self.shared.root.join(format!("slot-{id}.sqlite")),db:None,reservation:None,serial:0,rebuild:false}
  }else{return Err(if s.quarantine.len()==LIMIT{"all private stage slots quarantined"}else{"private stage capacity occupied"}.into())};
  let Some(serial)=core.serial.checked_add(1)else{s.quarantine.push(core);return Err("private stage serial exhausted".into())};core.serial=serial;
  Ok(Loan{shared:self.shared.clone(),core:Some(core),state:Phase::Reserved,owner:None,bound:None,inline:false})
 }
 pub(crate) fn close(&self){if let Ok(mut s)=self.shared.state.lock(){s.closed=true;s.idle.clear();s.quarantine.clear();}}
 #[cfg(test)]pub(crate) fn counts(&self)->(usize,usize,usize){let s=self.shared.state.lock().unwrap();(s.created,s.idle.len(),s.quarantine.len())}
 #[cfg(test)]pub(crate) fn root(&self)->&Path{&self.shared.root}
}
#[derive(PartialEq,Eq)]enum Phase{Reserved,Writing,Ready,Reading,Idle,Poisoned}
pub(crate) struct Loan{shared:Arc<Shared>,core:Option<Core>,state:Phase,owner:Option<String>,bound:Option<LocatedFile>,inline:bool}
fn context(meta:JobMeta,entry:&Entry)->String{
 #[cfg(windows)]let path={use std::os::windows::ffi::OsStrExt;entry.file.path.as_os_str().encode_wide().flat_map(u16::to_le_bytes).collect::<Vec<_>>()};
 #[cfg(not(windows))]let path=entry.file.path.to_string_lossy().as_bytes().to_vec();
 serde_json::json!({"ticket":meta.ticket,"job":meta.id,"work":meta.work,"volume":entry.file.id.volume,"object":entry.file.id.object,"path":path}).to_string()
}
impl Loan{
 pub(crate) fn path(&self)->&Path{&self.core.as_ref().unwrap().file}
 #[cfg(windows)]
 pub(crate) fn open_native_stream(&self) -> Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    if self.state != Phase::Reserved || self.owner.is_none() {
        return Err("native directory stream requires a bound stage loan".into());
    }
    self.shared.init.get_or_init(||std::fs::create_dir(&self.shared.root).map_err(err)).clone()?;
    const DELETE_ON_CLOSE: u32 = 0x04000000;
    OpenOptions::new().read(true).write(true).create_new(true).share_mode(0)
        .custom_flags(DELETE_ON_CLOSE).open(self.path().with_extension("native")).map_err(err)
 }
 pub(crate) fn bind(&mut self,meta:JobMeta,entry:&Entry){self.owner=Some(context(meta,entry));self.bound=Some(entry.file.clone());}
 pub(crate) fn begin_read(&mut self,expected:&Entry)->Result<()>{
  if self.inline{self.state=Phase::Poisoned;return Err("inline stage cannot use file admission".into());}
  if self.state!=Phase::Ready{return Err("private stage is not Ready".into())}
  let core=self.core.as_ref().unwrap();let db=core.db.as_ref().ok_or("private stage connection missing")?;
  let stored=db.query_row("SELECT count(*),serial,owner FROM context",[],|r|Ok((r.get::<_,usize>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?))).map_err(err);
  let valid=stored.as_ref().is_ok_and(|(n,serial,owner)|*n==1&&*serial==core.serial&&Some(owner)==self.owner.as_ref());
  // Compare the immutable producer entry too; actor separately validates current catalog identity.
  let entry_ok=self.bound.as_ref().is_some_and(|f|f.id==expected.file.id&&f.path==expected.file.path);
  if !valid||!entry_ok{self.state=Phase::Poisoned;return Err(stored.err().unwrap_or_else(||"private stage owner/context mismatch".into()));}
  self.state=Phase::Reading;Ok(())
 }
 pub(crate) fn finish_read(&mut self,detached:bool,import_ok:bool){
  if self.inline||self.state!=Phase::Reading||!detached{self.state=Phase::Poisoned;return}
  self.core.as_mut().unwrap().rebuild|=!import_ok;self.state=Phase::Idle;
 }
}
impl Drop for Loan{fn drop(&mut self){
 let Some(mut core)=self.core.take()else{return};let good=matches!(self.state,Phase::Reserved|Phase::Ready|Phase::Idle)&&!std::thread::panicking();
 if good {
  if let Some(db) = core.db.as_ref() {
   // The returned stage has already finished its transaction and detached.
   let _ = db.execute_batch("PRAGMA shrink_memory;");
  }
 } else {
  // Quarantined slots retain the path reservation, with their SQLite pages released.
  core.db = None;
 }
 if let Ok(mut s)=self.shared.state.lock(){if !s.closed{if good{s.idle.push(core)}else{s.quarantine.push(core)};return}}
 drop(core);
}}
pub(crate) struct Writer{db:Option<Connection>,loan:Option<Loan>,file:PathBuf,published:bool}
impl Writer{
 pub(crate) fn open(file:PathBuf,mut loan:Option<Loan>)->Result<Self>{
  let db=if let Some(l)=&mut loan{
   l.shared.init.get_or_init(||std::fs::create_dir(&l.shared.root).map_err(err)).clone()?;
   if l.owner.is_none(){l.state=Phase::Poisoned;return Err("unbound private stage loan".into())}
   // Any partial initialisation is quarantined, never accepted as an idle valid schema.
   l.state=Phase::Poisoned;l.core.as_mut().unwrap().initialise()?;l.state=Phase::Writing;l.core.as_mut().unwrap().db.take().unwrap()
  }else{let db=crate::sqlite_paths::open(&file, rusqlite::OpenFlags::default())?;configure_file(&db)?;db};
  Ok(Self{db:Some(db),loan,file,published:false})
 }
 pub(crate) fn begin(&mut self)->Result<Transaction<'_>>{
  let tx=self.db.as_mut().unwrap().transaction().map_err(err)?;
  if let Some(l)=&self.loan{let c=l.core.as_ref().unwrap();tx.execute_batch("DELETE FROM stage;DELETE FROM bad;DELETE FROM context;").map_err(err)?;tx.execute("INSERT INTO context VALUES(?,?)",params![c.serial,l.owner.as_ref().unwrap()]).map_err(err)?;}
  else{tx.execute_batch(SCHEMA).map_err(err)?;}
  Ok(tx)
 }
 pub(crate) fn publish(mut self)->Result<Option<Loan>>{
  if !self.db.as_ref().unwrap().is_autocommit(){return Err("private stage transaction not committed".into())}
  if let Some(mut l)=self.loan.take(){l.core.as_mut().unwrap().db=self.db.take();l.state=Phase::Ready;self.published=true;Ok(Some(l))}else{self.published=true;Ok(None)}
 }
}
impl Drop for Writer{fn drop(&mut self){
 if let Some(l)=&mut self.loan{
  if let Some(db)=self.db.take(){let valid=db.is_autocommit()&&!std::thread::panicking();let c=l.core.as_mut().unwrap();c.db=Some(db);c.rebuild=true;l.state=if valid{Phase::Idle}else{Phase::Poisoned};}
 }
}}

// Inserted only into the existing Loan implementation; no OS/identity cache.
pub(crate)struct InlineProof{serial:i64,owner:String,slot:PathBuf}
impl InlineProof{pub(crate)fn held_bytes(&self)->usize{std::mem::size_of::<Self>().saturating_add(self.owner.capacity()).saturating_add(self.slot.capacity().saturating_mul(4))}}
impl Loan{
 pub(crate)fn inline_proof_bytes(&self)->Option<usize>{self.owner.as_ref().and_then(|o|std::mem::size_of::<InlineProof>().checked_add(o.capacity())?.checked_add(self.core.as_ref()?.file.capacity().checked_mul(4)?))}
 pub(crate)fn publish_inline(mut self,expected:&Entry)->Result<(Self,InlineProof)>{
  if self.state!=Phase::Reserved||self.inline||self.bound.as_ref()!=Some(&expected.file){self.state=Phase::Poisoned;return Err("inline producer binding expired".into());}
  let owner=self.owner.as_ref().ok_or("unbound inline stage")?.clone();let core=self.core.as_ref().unwrap();let proof=InlineProof{serial:core.serial,owner,slot:core.file.clone()};self.inline=true;self.state=Phase::Ready;Ok((self,proof))
 }
 pub(crate)fn begin_inline_read(&mut self,expected:&Entry,proof:&InlineProof)->Result<()>{
  let valid=self.inline&&self.state==Phase::Ready&&self.core.as_ref().is_some_and(|c|c.serial==proof.serial&&c.file==proof.slot)&&self.owner.as_ref()==Some(&proof.owner)&&self.bound.as_ref()==Some(&expected.file);
  if !valid{self.state=Phase::Poisoned;return Err("inline stage owner/context mismatch".into());}self.state=Phase::Reading;Ok(())
 }
 pub(crate)fn finish_inline_read(&mut self,import_ok:bool){
  if !self.inline||self.state!=Phase::Reading{self.state=Phase::Poisoned;return;}self.core.as_mut().unwrap().rebuild|=!import_ok;self.state=Phase::Idle;
 }
}
