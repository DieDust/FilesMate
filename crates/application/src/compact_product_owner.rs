//! Product multi-source compact owner. It never opens the user's settings Store.
//! Each source generation owns a separate registry Store and compact actor.
//! Catalog snapshots are immutable; old index generations are never deleted here.
use fm_contracts::*;
use crate::DirectoryCommand;
use fm_index::{Command,Scope,management::{self,Action,Status,RootStatus},exclusions,read_scope::{ReadScope,ReadBinding}};
use fm_index::compact_runtime_router::{Client as Actor,FreshOptions};
use fm_index::compact_settings_handoff::{self as handoff,source::{Source,State}};
use fm_index::compact_registry_bridge::{Decision,Limits,Capacity,RebuildPolicy};
use fm_settings::{Store,compact_registry::Binding};
use serde::{Serialize,Deserialize};
use sha2::{Digest,Sha256};
use std::{collections::{BTreeMap,HashMap,VecDeque},path::{Path,PathBuf},fs::{self,OpenOptions},io::Write,sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU64,Ordering},mpsc::{self,SyncSender,Receiver}},thread,time::{Duration,Instant}};
#[path="compact_product_search.rs"] mod search;
#[path="compact_product_storage.rs"] mod storage_usage;
pub fn storage_summary()->Option<String>{storage_usage::summary()}
pub const DIRECTORY:&str="compact-product-v1";
const MAX_SOURCES:usize=64;
type Result<T>=std::result::Result<T,String>;
#[derive(Clone)]
pub struct Config{pub data_directory:PathBuf,pub protected_directories:Vec<PathBuf>}
#[derive(Clone)]
pub struct Client{tx:SyncSender<Input>,closing:Arc<AtomicBool>,startup:Arc<Mutex<StartupState>>,external_only:bool}
/// Readable independently of the owner queue, including while native opens block.
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum StartupState{Opening,Ready,Failed(String),Closed}
struct StartupGuard(Arc<Mutex<StartupState>>);
impl Drop for StartupGuard{fn drop(&mut self){let mut state=self.0.lock().unwrap_or_else(|e|e.into_inner());if !matches!(*state,StartupState::Failed(_)){*state=if thread::panicking(){StartupState::Failed("索引后台启动或运行异常退出".into())}else{StartupState::Closed};}}}
enum Input{Command(Command),Close(SyncSender<Result<()>>),Abort}
impl Client{
 pub fn start(config:Config)->Result<Self>{Self::start_with(config,None)}
 fn start_with(config:Config,before_open:Option<Box<dyn FnOnce()+Send>>)->Result<Self>{Self::start_internal(config,before_open,None)}
 fn start_internal(config:Config,before_open:Option<Box<dyn FnOnce()+Send>>,open_hook:OpenHook)->Result<Self>{
  if !config.data_directory.is_absolute()||config.protected_directories.iter().any(|p|!p.is_absolute()){return Err("索引数据和保护目录必须使用绝对路径".into())}
  if crate::INDEX_READ_SCOPE.get().is_some_and(|s|!s.volume_allowed()){return Err("受限浏览模式不能启动全磁盘索引".into())}
  let(tx,rx)=mpsc::sync_channel(128);let closing=Arc::new(AtomicBool::new(false));let stopped=closing.clone();
  let startup=Arc::new(Mutex::new(StartupState::Opening));let shared=startup.clone();
  thread::Builder::new().name("fm-product-compact-owner".into()).spawn(move||{
   let _guard=StartupGuard(shared.clone());
   if let Some(before_open)=before_open{before_open();}
   let mut worker=Worker::new_deferred(config,open_hook);
   loop{ worker.poll_startup();worker.flush_opening_queries();
    *shared.lock().unwrap_or_else(|e|e.into_inner())=match &worker.startup_error{Some(e)=>StartupState::Failed(e.clone()),None if worker.initializing()=>StartupState::Opening,None=>StartupState::Ready};
    worker.flush_replies();worker.poll_global(); if worker.replies.len()>=128{thread::sleep(Duration::from_millis(2));continue} let input=match rx.recv_timeout(Duration::from_millis(10)){Ok(i)=>i,Err(mpsc::RecvTimeoutError::Timeout)=>continue,Err(mpsc::RecvTimeoutError::Disconnected)=>break};match input{
    Input::Command(c)=>worker.command(c),Input::Abort=>worker.abort(),
    Input::Close(reply)=>{stopped.store(true,Ordering::Release);let result=worker.close_all();drop(worker);drop(_guard);let _=reply.send(result);return}
   }}
   // Last sender loss still performs the normal close protocol, not bare Drop.
   stopped.store(true,Ordering::Release);let _=worker.close_all();
  }).map_err(|e|e.to_string())?;
  Ok(Self{tx,closing,startup,external_only:false})
 }
 /// Preserve the ordinary DirectoryClient facade without opening any compact catalog,
 /// actor, watcher or storage. Chosen only when the external source route is selected.
 /// Unavailable external search fails explicitly; this object cannot fall back or scan.
 pub fn start_external_search_only()->Result<Self>{
  let(tx,rx)=mpsc::sync_channel(8);let closing=Arc::new(AtomicBool::new(false));
  let startup=Arc::new(Mutex::new(StartupState::Ready));let shared=startup.clone();
  thread::Builder::new().name("fm-external-search-lifecycle".into()).spawn(move||{
   let _guard=StartupGuard(shared);while let Ok(input)=rx.recv(){match input{
    Input::Close(reply)=>{drop(_guard);let _=reply.send(Ok(()));return},
    Input::Abort=>{},Input::Command(_)=>unreachable!("external-only send is denied before admission")
   }}
  }).map_err(|e|e.to_string())?;
  Ok(Self{tx,closing,startup,external_only:true})
 }
 pub fn startup_state(&self)->StartupState{self.startup.lock().unwrap_or_else(|e|e.into_inner()).clone()}
 pub fn opening(&self)->bool{matches!(self.startup_state(),StartupState::Opening)}
 pub(crate) fn is_external_only(&self)->bool{self.external_only}
 pub fn send(&self,c:Command)->Result<()>{
  if self.external_only{return Err("第三方搜索源尚未就绪或此操作尚未接入；旧索引保持暂停，未回落旧引擎".into())}
  match self.startup_state(){
   StartupState::Opening if matches!(&c,Command::Manage{action,..} if !matches!(action,Action::Inspect))=>return Err("索引后台仍在初始化；本次更改尚未提交，请就绪后重试".into()),
   StartupState::Failed(e)=>return Err(e),StartupState::Closed=>return Err("索引后台已关闭".into()),_=>{}
  }
if self.closing.load(Ordering::Acquire){return Err("索引正在关闭".into())}self.tx.try_send(Input::Command(c)).map_err(|e|e.to_string())}
 pub fn manage_index(&self,request:u64,action:Action,reply:SyncSender<management::Reply>)->Result<()>{self.send(Command::Manage{request,action,reply})}
 pub fn pid(&self)->Option<u32>{None}
 pub fn abort_background(&self)->Result<()>{self.tx.try_send(Input::Abort).map_err(|e|e.to_string())}
 pub fn begin_close(&self)->Result<Receiver<Result<()>>>{
  if self.closing.swap(true,Ordering::AcqRel){return Err("索引关闭已请求".into())}
  let(tx,rx)=mpsc::sync_channel(1);
  if let Err(e)=self.tx.try_send(Input::Close(tx)){self.closing.store(false,Ordering::Release);return Err(e.to_string())}Ok(rx)
 }
 pub fn shutdown(&self,timeout:Duration)->Result<()>{self.begin_close()?.recv_timeout(timeout).map_err(|e|format!("等待索引安全关闭失败：{e}"))?}
}
#[derive(Clone,Serialize,Deserialize)]
struct Registration{id:String,root:LocatedFile,generation:u64}
#[derive(Clone,Serialize,Deserialize)]
struct Catalog{version:u32,revision:u64,sources:Vec<Registration>}
impl Default for Catalog{fn default()->Self{Self{version:1,revision:0,sources:vec![]}}}
struct Live{actor:Actor,owner:handoff::Owner}
impl Live{
 fn close(self)->Result<()>{close_lives(vec![(String::new(),self)])}
 fn close_for_rebuild(self)->Result<()>{close_lives_mode(vec![(String::new(),self)],true)}
}
// All actors receive close intent before any wait. One shared deadline applies
// to native close plus all registry drains, independent of the source count.
fn close_lives(lives:Vec<(String,Live)>)->Result<()>{close_lives_mode(lives,false)}
fn close_lives_mode(lives:Vec<(String,Live)>,rebuild:bool)->Result<()>{
 let deadline=Instant::now()+Duration::from_secs(25);let mut errors=vec![];
 let mut closing=vec![];let mut draining=vec![];
 for(name,live)in lives{match if rebuild{live.actor.close_for_rebuild()}else{live.actor.close_normal()}{Ok(rx)=>closing.push((name,live,rx)),Err(e)=>errors.push(format!("{name}: {e}"))}}
 while !closing.is_empty()||!draining.is_empty(){
  if Instant::now()>=deadline{return Err(format!("多来源安全关闭超过总时限；未确认来源保留为待恢复状态：{}",errors.join("; ")))}
  let mut i=0;
  while i<closing.len(){match closing[i].2.try_recv(){
   Ok(result)=>{let(name,live,_)=closing.swap_remove(i);match result{
    Ok(())=>{drop(live.actor);let mut owner=live.owner;while owner.receipts.try_recv().is_ok(){}match owner.begin_drain(){Ok(())=>draining.push((name,owner)),Err(e)=>errors.push(format!("{name}: {e}"))}},
    Err(e)=>errors.push(format!("{name}: {e}")),
   }},Err(mpsc::TryRecvError::Empty)=>i+=1,Err(mpsc::TryRecvError::Disconnected)=>{let(name,_,_)=closing.swap_remove(i);errors.push(format!("{name}: 关闭响应中断"));}
  }}
  let mut i=0;while i<draining.len(){while draining[i].1.receipts.try_recv().is_ok(){}match draining[i].1.poll_drain(){
   Ok(Some(_))=>{let(name,mut owner)=draining.swap_remove(i);if let Err(e)=owner.join_drained(){errors.push(format!("{name}: {e}"))}},
   Ok(None)=>i+=1,Err(e)=>{let(name,_)=draining.swap_remove(i);errors.push(format!("{name}: {e}"));}
  }}thread::sleep(Duration::from_millis(2));
 }
 if errors.is_empty(){Ok(())}else{Err(errors.join("\n"))}
}struct Slot{incarnation:Arc<()>,registration:Registration,live:Option<Live>,error:Option<String>,retirement_error:Option<String>}
type OpenHook=Option<Arc<dyn Fn()+Send+Sync>>;
struct Opening{incarnation:Arc<()>,registration:Registration,reply:Receiver<Result<Live>>,job:Option<thread::JoinHandle<()>>}
impl Opening{
 fn finish(&mut self)->Result<Live>{
  if let Some(job)=self.job.take(){if job.join().is_err(){return Err("索引源初始化线程异常退出；未启用此源".into())}}
  self.reply.recv().map_err(|_|"索引源初始化结果丢失；未启用此源".to_owned())?
 }
}
impl Drop for Opening{fn drop(&mut self){if self.job.is_some(){if let Ok(live)=self.finish(){let _=live.close();}}}}
// A read-only intent, never a granted source/search capability. At most one per
// session. Close, cancellation and a newer search retire it before any dispatch.
#[cfg(test)]
struct WaitingSearch{command:Command,notice:u8}
#[cfg(test)]
impl WaitingSearch{
 fn flush_notice(&mut self){
  let Command::Search{ticket,query_generation,reply,..}=&self.command else{return};
  while self.notice<2{
   let event=if self.notice==0{DirectoryUpdate::IndexBackend{ticket:*ticket,mode:"索引正在初始化".into(),reason:"等待已登记来源初始化，完成后自动继续搜索；当前不是零条搜索结果".into(),volume:String::new()}}
   else{DirectoryUpdate::View(ViewSummary{cache_epoch:0,selection_revision:0,memory_revision:0,cached_rows:vec![],metadata:Default::default(),selection_size:SelectionSize::unknown(0),ticket:*ticket,revision:0,query_generation:*query_generation,root:RowId(0),root_file:None,rows:0,total:0,selected:0,state:LoadState::Loading,issues:0,unknown:0,anchor_index:0,preview_changed:true,primary:None,primary_index:None})};
   match reply.try_send(event){Ok(())=>self.notice+=1,Err(mpsc::TrySendError::Full(_))=>break,Err(mpsc::TrySendError::Disconnected(_))=>{self.notice=2;break}}
  }
 }
 fn update(&mut self,c:&DirectoryCommand){
  let Command::Search{ticket,options,query_generation,cancel,..}=&mut self.command else{return};
  match c{
   DirectoryCommand::Options{ticket:t,options:o,query_generation:q,..} if t==ticket&&*q>=*query_generation=>{*options=o.clone();*query_generation=*q;self.notice=0;},
   DirectoryCommand::Refresh{ticket:t,cancel:new,..} if t==ticket=>{*cancel=new.clone();self.notice=0;},
   DirectoryCommand::Capture{ticket:t,request,reply,..}|DirectoryCommand::CaptureSelection{ticket:t,request,reply,..}=>{let _=reply.try_send(DirectoryUpdate::Captured{ticket:*t,request:*request,result:Err("索引仍在初始化，尚无可操作的搜索结果".into())});},
   DirectoryCommand::CaptureMemory{ticket:t,request,reply,..}=>{let _=reply.try_send(DirectoryUpdate::MemoryCaptured{ticket:*t,revision:0,request:*request,result:Err("索引仍在初始化，暂无搜索视图可保存".into())});},
   DirectoryCommand::RestoreMemory{ticket:t,request,..}|DirectoryCommand::RestoreSelectionMemory{ticket:t,request,..}=>{let Command::Search{reply,..}=&self.command else{return};let _=reply.try_send(DirectoryUpdate::MemoryRestored{ticket:*t,request:*request,result:Err("全局搜索暂不支持恢复跨来源选择；初始化后将自动继续查询".into())});},
   _=>{}, // No rows/selection/capture capability exists during this interval.
  }
 }
}
// Exact serialized pending payload, not a cloned unbounded query object graph.
// 8 MiB charged payload+512B/item allowance and at most 8192 children (128x64).
const OPENING_QUERY_BYTES:usize=8*1024*1024;
struct OpeningPayload(Vec<u8>);
impl std::io::Write for OpeningPayload{
 fn write(&mut self,bytes:&[u8])->std::io::Result<usize>{if self.0.len().checked_add(bytes.len()).is_none_or(|n|n>OPENING_QUERY_BYTES-512){return Err(std::io::Error::other("等待查询超过序列化字节预算"))}self.0.extend_from_slice(bytes);Ok(bytes.len())}
 fn flush(&mut self)->std::io::Result<()>{Ok(())}
}

// Count before Manager clones ViewOptions for each source; no payload allocation.
struct OpeningPreflight{bytes:usize,limit:usize}
impl std::io::Write for OpeningPreflight{
 fn write(&mut self,b:&[u8])->std::io::Result<usize>{let n=self.bytes.checked_add(b.len()).ok_or_else(||std::io::Error::other("query size overflow"))?;if n>self.limit{return Err(std::io::Error::other("初始化期间查询复制预算不足；未派发"))}self.bytes=n;Ok(b.len())}
 fn flush(&mut self)->std::io::Result<()>{Ok(())}
}
fn preflight_opening_options(options:&ViewOptions,sources:usize)->Result<()>{
 let mut count=OpeningPreflight{bytes:0,limit:OPENING_QUERY_BYTES/sources.max(1)};serde_json::to_writer(&mut count,options).map_err(|e|e.to_string())
}
struct OpeningQuery{incarnation:Arc<()>,generation:u64,ticket:Ticket,cancel:Cancel,reply:SyncSender<DirectoryUpdate>,payload:Box<[u8]>}
impl OpeningQuery{fn cost(&self)->usize{self.payload.len()+512}}
struct Worker{opening_queries:BTreeMap<(String,u64),OpeningQuery>,opening_query_bytes:usize,opening:Vec<Opening>,opening_queue:VecDeque<(Registration,Arc<()>)>,open_hook:OpenHook,global:search::Manager,config:Config,base:PathBuf,storage:Option<storage_usage::Monitor>,catalog:Catalog,slots:BTreeMap<String,Slot>,panels:HashMap<u64,String>,startup_error:Option<String>,last_error:Option<String>,lock:Option<fs::File>,replies:VecDeque<(SyncSender<management::Reply>,management::Reply)>}
impl Worker{
 fn new(config:Config)->Self{Self::initialize(config,false,None)}
 fn new_deferred(config:Config,hook:OpenHook)->Self{Self::initialize(config,true,hook)}
 fn initialize(config:Config,deferred:bool,open_hook:OpenHook)->Self{
  let base=config.data_directory.join(DIRECTORY);
  let mut w=Self{opening_queries:BTreeMap::new(),opening_query_bytes:0,opening:Vec::new(),opening_queue:VecDeque::new(),open_hook,global:search::Manager::default(),config,base,storage:None,catalog:Catalog::default(),slots:BTreeMap::new(),panels:HashMap::new(),startup_error:None,last_error:None,lock:None,replies:VecDeque::new()};
  let initialized:Result<Catalog>=(||{ensure_dir(&w.base)?;w.lock=Some(catalog_lock(&w.base)?);let c=load_catalog(&w.base)?;validate_catalog(&c)?;Ok(c)})();
  match initialized{Err(e)=>w.startup_error=Some(e),Ok(c)=>{w.catalog=c;w.storage=storage_usage::Monitor::start(w.base.clone()).ok();for r in w.catalog.sources.clone(){if deferred{let incarnation=Arc::new(());w.slots.insert(r.id.clone(),Slot{incarnation:incarnation.clone(),registration:r.clone(),live:None,error:None,retirement_error:None});w.opening_queue.push_back((r,incarnation));}else{w.open_slot(r);}}}}w
 }
 fn initializing(&self)->bool{!self.opening.is_empty()||!self.opening_queue.is_empty()}
 fn install_open_result(&mut self,registration:&Registration,incarnation:&Arc<()>,result:Result<Live>)->Result<()>{
  if let Some(slot)=self.slots.get_mut(&registration.id).filter(|slot|slot.live.is_none()&&Arc::ptr_eq(&slot.incarnation,incarnation)&&slot.registration.generation==registration.generation&&slot.registration.root.id==registration.root.id&&same_path(&slot.registration.root.path,&registration.root.path)){
   match result{Ok(live)=>slot.live=Some(live),Err(e)=>slot.error=Some(e)}Ok(())
  }else{match result{Ok(live)=>live.close(),Err(_)=>Ok(())}}
 }
 fn poll_startup(&mut self){
  let mut i=0;while i<self.opening.len(){
   if !self.opening[i].job.as_ref().is_some_and(|j|j.is_finished()){i+=1;continue}
   let mut opening=self.opening.remove(i);let result=opening.finish().map_err(startup_recovery_message);
   if let Err(e)=self.install_open_result(&opening.registration,&opening.incarnation,result){self.last_error=Some(e)}
  }
  let mut examined=self.opening_queue.len();while self.opening.len()<2&&examined>0{examined-=1;let Some((registration,incarnation))=self.opening_queue.pop_front()else{break};
   if !self.slots.get(&registration.id).is_some_and(|slot|Arc::ptr_eq(&slot.incarnation,&incarnation)&&slot.live.is_none()&&slot.error.is_none()&&slot.registration.generation==registration.generation&&slot.registration.root==registration.root){continue}
   // Never concurrently reopen the same on-disk namespace while its retired job owns it.
   if self.opening.iter().any(|o|o.registration.id==registration.id){self.opening_queue.push_back((registration,incarnation));continue}
   let config=self.config.clone();let base=self.base.clone();let source=registration.clone();let hook=self.open_hook.clone();let(tx,reply)=mpsc::sync_channel(1);
   match thread::Builder::new().name("fm-product-source-open".into()).spawn(move||{
    if let Some(hook)=hook{hook();}
    let result=open_source(&config,&base,&source);
    if let Err(error)=tx.send(result){if let Ok(live)=error.0{let _=live.close();}}
   }){Ok(job)=>self.opening.push(Opening{incarnation:incarnation.clone(),registration,reply,job:Some(job)}),Err(e)=>{let _=self.install_open_result(&registration,&incarnation,Err(format!("索引源初始化任务未启动：{e}")));}}
  }
 }
 fn open_slot(&mut self,r:Registration){
  let incarnation=Arc::new(());
  if self.initializing(){self.slots.insert(r.id.clone(),Slot{incarnation:incarnation.clone(),registration:r.clone(),live:None,error:None,retirement_error:None});self.opening_queue.push_back((r,incarnation));return}
  let result=open_source(&self.config,&self.base,&r).map_err(startup_recovery_message);
  let(live,error)=match result{Ok(l)=>(Some(l),None),Err(e)=>(None,Some(e))};
  self.slots.insert(r.id.clone(),Slot{incarnation,registration:r,live,error,retirement_error:None});
 }
 fn publish(&mut self,mut next:Catalog)->Result<()>{
  next.revision=self.catalog.revision.checked_add(1).ok_or("索引配置版本溢出")?;validate_catalog(&next)?;
  publish_catalog(&self.base,&next)?;self.catalog=next;Ok(())
 }
 fn register(&mut self,root:LocatedFile)->Result<()>{
  if self.initializing(){return Err("索引源仍在初始化；登记尚未提交".into())}
  verify_root(&root)?;
  if self.catalog.sources.iter().any(|r|r.root==root){return Ok(())}
  if self.catalog.sources.iter().any(|r|r.root.id==root.id||same_path(&r.root.path,&root.path)){return Err("已有索引根的身份或路径已改变，请先移除旧来源".into())}
  if self.catalog.sources.iter().any(|r|overlaps(&r.root.path,&root.path)){return Err("该位置与已登记索引来源相互覆盖，请保留一个来源；未自动删除或替换已有来源".into())}
  if self.catalog.sources.len()>=MAX_SOURCES{return Err("索引来源超过支持数量".into())}
  let r=Registration{id:source_id(&root)?,root,generation:1};
  let mut next=self.catalog.clone();next.sources.push(r.clone());self.publish(next)?;self.open_slot(r);Ok(())
 }
 fn remove(&mut self,root:&LocatedFile)->Result<()>{
  let id=self.exact(root)?;self.invalidate_global(&id);
  if let Some(live)=self.slots.get_mut(&id).unwrap().live.take(){if let Err(e)=live.close(){self.slots.get_mut(&id).unwrap().error=Some(e.clone());return Err(e)}}
  let mut next=self.catalog.clone();next.sources.retain(|r|r.id!=id);
  if let Err(e)=self.publish(next){self.slots.get_mut(&id).unwrap().error=Some(e.clone());return Err(e)}
  self.slots.remove(&id);self.panels.retain(|_,v|v!=&id);Ok(())
 }
 fn replace(&mut self,old:&LocatedFile,new:LocatedFile)->Result<()>{
  verify_root(&new)?;let old_id=self.exact(old)?;self.invalidate_global(&old_id);
  if *old==new{return self.rebuild(old)}
  if self.catalog.sources.iter().any(|r|r.id!=old_id&&(r.root.id==new.id||overlaps(&r.root.path,&new.path))){return Err("替换目标已由其他来源登记".into())}
  let r=Registration{id:source_id(&new)?,root:new,generation:1};
  if let Some(live)=self.slots.get_mut(&old_id).unwrap().live.take(){if let Err(e)=live.close(){self.slots.get_mut(&old_id).unwrap().error=Some(e.clone());return Err(e)}}
  let mut next=self.catalog.clone();*next.sources.iter_mut().find(|r|r.id==old_id).unwrap()=r.clone();
  if let Err(e)=self.publish(next){self.slots.get_mut(&old_id).unwrap().error=Some(e.clone());return Err(e)}
  self.slots.remove(&old_id);self.panels.retain(|_,v|v!=&old_id);self.open_slot(r);Ok(())
 } fn exact(&self,root:&LocatedFile)->Result<String>{self.slots.iter().find(|(_,s)|s.registration.root==*root).map(|(id,_)|id.clone()).ok_or_else(||"索引来源身份已改变或未登记".into())}
 fn rebuild(&mut self,root:&LocatedFile)->Result<()>{
  verify_root(root)?;let id=self.exact(root)?;
  if let Some(error)=self.slots[&id].retirement_error.as_ref(){return Err(error.clone());}
  self.invalidate_global(&id);
  if let Some(live)=self.slots.get_mut(&id).unwrap().live.take(){if let Err(e)=live.close_for_rebuild(){
   let slot=self.slots.get_mut(&id).unwrap();slot.error=Some(e.clone());slot.retirement_error=Some(e.clone());return Err(e)
  }}
  let mut next=self.catalog.clone();let r=next.sources.iter_mut().find(|r|r.id==id).unwrap();
  r.generation=r.generation.checked_add(1).ok_or("索引代次溢出")?;let r=r.clone();
  self.publish(next)?;self.panels.retain(|_,v|v!=&id);self.open_slot(r);Ok(())
 }
 fn manage(&mut self,action:Action)->Result<Status>{
  if self.initializing()&&!matches!(&action,Action::Inspect){return Err("索引源仍在初始化；更改尚未提交".into())}
  if let Some(e)=&self.startup_error{return Err(e.clone())}
  match action{
   Action::Inspect=>{},Action::Register(root)=>self.register(root)?,
   Action::Remove(root)=>self.remove(&root)?,Action::Rebuild(root)=>self.rebuild(&root)?,
   Action::Replace{old,new}=>self.replace(&old,new)?,
   Action::CancelBuild(root)=>{let id=self.exact(&root)?;let live=self.slots[&id].live.as_ref().ok_or("来源尚未启动，可重建后重试")?;actor_status(&live.actor,Action::CancelBuild(root))?;},
   Action::UseAutomaticCapacity{..}=>{},
   Action::SetStorageBudget{..}|Action::KeepQuotaAndRetry{..}=>return Err("新索引采用自动容量，不设置固定总大小上限".into()),
   Action::ReplaceExclusions{..}=>return Err("修改排除策略需要逐来源安全重建，当前操作未提交".into()),
  }self.status()
 }
 fn status(&self)->Result<Status>{
  if let Some(m)=&self.storage{m.request(self.catalog.sources.iter().map(|r|self.base.join(format!("source-{}",r.id)).join(format!("generation-{:020}",r.generation))).collect());}
  if let Some(e)=&self.startup_error{return Err(e.clone())}
  let mut status=empty_status();
  for slot in self.slots.values(){
   // Never block Inspect on an actor/SQL gate while another native open is pending.
   let initializing=self.initializing()&&slot.error.is_none();
   let live_opened=slot.live.is_some();
   let current=if initializing{Err(String::new())}else{match &slot.live{Some(l)=>actor_status(&l.actor,Action::Inspect),None=>Err(slot.error.clone().unwrap_or_else(||"索引来源未启动".into()))}};
   match current{Ok(s)=>{status.database_bytes=status.database_bytes.checked_add(s.database_bytes).ok_or("索引统计溢出")?;status.roots.extend(s.roots)},Err(reason)=>status.roots.push(RootStatus{scan_progress:None,root:slot.registration.root.clone(),state:if initializing{LoadState::Loading}else{LoadState::Failed(reason.clone())},entries:0,backend:"Compact".into(),reason:if initializing{if live_opened{"此源已打开，等待其他源初始化；当前状态未采样，条目数暂未知（显示0不表示空）".into()}else{"此源正在校验并初始化；尚不可搜索，条目数暂未知（显示0不表示空）".into()}}else{reason},cursor_committed:false,paused:false,work_pending:initializing})}
  }Ok(status)
 }
 fn abort(&mut self){for slot in self.slots.values_mut(){if let Some(l)=&slot.live{if let Err(e)=actor_status(&l.actor,Action::CancelBuild(slot.registration.root.clone())){slot.error=Some(e)}}}}
 fn close_all(&mut self)->Result<()>{
  self.opening_queries.clear();self.opening_query_bytes=0;
  self.opening_queue.clear();let mut opening_error=None;
  for mut opening in std::mem::take(&mut self.opening){match opening.finish(){Ok(live)=>{if let Err(e)=self.install_open_result(&opening.registration,&opening.incarnation,Ok(live)){opening_error=Some(e)}},Err(e)=>opening_error=Some(e)}}
  let outgoing=self.global.close_all();self.dispatch_global(outgoing);
  let lives=self.slots.values_mut().filter_map(|slot|slot.live.take().map(|l|(slot.registration.root.path.display().to_string(),l))).collect();
  self.panels.clear();let result=close_lives(lives);match(opening_error,result){(None,r)=>r,(Some(e),Ok(()))=>Err(e),(Some(e),Err(close))=>Err(format!("{e}; {close}"))}
 }
 fn poll_global(&mut self){let outgoing=self.global.poll();self.dispatch_global(outgoing);}
 fn hold_opening_query(&mut self,source:String,command:Command)->Result<()>{
  let Command::Search{ticket,path,expected,scope:Scope::Subtree,options,query_generation,cancel,reply}=command else{return Err("Only an exact global child Search may await initialization".into())};
  let slot=self.slots.get(&source).ok_or("Unknown source")?;
  if slot.live.is_some()||slot.error.is_some(){return Err("Source is not awaiting initialization".into())}
  if cancel.is_cancelled(){return Ok(())}
  let mut payload=OpeningPayload(Vec::new());serde_json::to_writer(&mut payload,&(path,expected,options,query_generation)).map_err(|e|e.to_string())?;let payload=payload.0.into_boxed_slice();
  let pending=OpeningQuery{incarnation:slot.incarnation.clone(),generation:slot.registration.generation,ticket,cancel,reply,payload};let key=(source.clone(),ticket.session);
  let old_cost=self.opening_queries.get(&key).map_or(0,OpeningQuery::cost);
  let next=self.opening_query_bytes.saturating_sub(old_cost).checked_add(pending.cost()).ok_or("Pending search budget overflow")?;
  if next>OPENING_QUERY_BYTES||(!self.opening_queries.contains_key(&key)&&self.opening_queries.len()>=8192){return Err("等待初始化的查询超过有界资源预算；未继续排队，请减少同时进行的搜索后重试".into())}
  self.global.source_opening(&source,ticket)?;self.opening_queries.insert(key,pending);self.opening_query_bytes=next;Ok(())
 }
 fn forget_opening_query(&mut self,source:&str,session:u64){if let Some(q)=self.opening_queries.remove(&(source.to_owned(),session)){self.opening_query_bytes=self.opening_query_bytes.saturating_sub(q.cost());}}
 fn flush_opening_queries(&mut self){
  let ready=self.opening_queries.iter().filter(|((source,_),q)|q.cancel.is_cancelled()||!self.global.current_child(source,q.ticket)||self.slots.get(source).is_none_or(|s|s.live.is_some()||s.error.is_some()||!Arc::ptr_eq(&s.incarnation,&q.incarnation)||s.registration.generation!=q.generation)).map(|(k,_)|k.clone()).collect::<Vec<_>>();
  for key in ready{let Some(q)=self.opening_queries.remove(&key)else{continue};self.opening_query_bytes=self.opening_query_bytes.saturating_sub(q.cost());
   if q.cancel.is_cancelled()||!self.global.current_child(&key.0,q.ticket){continue}
   let result=(||{
    let slot=self.slots.get(&key.0).ok_or("来源已移除")?;if !Arc::ptr_eq(&slot.incarnation,&q.incarnation)||slot.registration.generation!=q.generation{return Err("来源代次已改变，旧查询未派发".into())}if let Some(error)=&slot.error{return Err(error.clone())}
    let(path,expected,options,query_generation):(PathBuf,Option<FileId>,ViewOptions,u64)=serde_json::from_slice(&q.payload).map_err(|e|e.to_string())?;
    let live=slot.live.as_ref().ok_or("来源尚未就绪")?;live.actor.send(Command::Search{ticket:q.ticket,path,expected,scope:Scope::Subtree,options,query_generation,cancel:q.cancel,reply:q.reply})
   })();if let Err(e)=result{let work=self.global.dispatch_failed(&key.0,q.ticket,e);self.dispatch_global(work);}
  }
 }
 fn dispatch_global(&mut self,outgoing:Vec<search::Dispatch>){
  let mut queue:VecDeque<_>=outgoing.into();let mut failed=std::collections::HashSet::new();
  while let Some(dispatch)=queue.pop_front(){
   let source=match &dispatch{search::Dispatch::Command{source,..}|search::Dispatch::Page{source,..}=>source.clone()};
   let wire=match &dispatch{
    search::Dispatch::Page{ticket,..}|search::Dispatch::Command{command:Command::Search{ticket,..},..}=>Some(*ticket),
    search::Dispatch::Command{command:Command::Directory(DirectoryCommand::Capture{ticket,..}|DirectoryCommand::CaptureSelection{ticket,..}|DirectoryCommand::Refresh{ticket,..}),..}=>Some(*ticket),
    _=>None, // Old child Close is not a failure of the replacement child query.
   };
   if let search::Dispatch::Command{command:Command::Directory(DirectoryCommand::Close(session)),..}=&dispatch{self.forget_opening_query(&source,*session);}
   let awaiting=self.slots.get(&source).is_some_and(|s|s.live.is_none()&&s.error.is_none())&&self.initializing();
   let result=if awaiting&&matches!(&dispatch,search::Dispatch::Command{command:Command::Search{..},..}){
    match dispatch{search::Dispatch::Command{command,..}=>self.hold_opening_query(source.clone(),command),_=>unreachable!()}
   }else{match self.slots.get(&source).and_then(|s|s.live.as_ref()){
    None=>Err(self.slots.get(&source).and_then(|s|s.error.clone()).unwrap_or_else(||"索引来源已经关闭或未启动".into())),
    Some(live)=>match dispatch{search::Dispatch::Command{command,..}=>live.actor.send(command),search::Dispatch::Page{ticket,revision,start,..}=>live.actor.global_page(ticket,revision,start)},
   }};
   if let Err(e)=result{if let Some(wire)=wire{if failed.insert((source.clone(),wire.session)){queue.extend(self.global.dispatch_failed(&source,wire,e));}}}
  }
 }
 fn invalidate_global(&mut self,id:&str){let outgoing=self.global.invalidate_source(id);self.dispatch_global(outgoing);}
 fn command(&mut self,command:Command){
  if self.initializing(){
   match &command{
    Command::Search{ticket,scope:Scope::Global,options,reply,..}=>{if let Err(message)=preflight_opening_options(options,self.slots.len()){let _=reply.try_send(DirectoryUpdate::Error{ticket:*ticket,message});return}},
    Command::Directory(DirectoryCommand::Options{ticket,options,..})if self.global.contains(ticket.session)=>{if let Err(message)=preflight_opening_options(options,self.slots.len()){self.global.report_error(ticket.session,message);return}},
    _=>{}
   }
  }
  if matches!(&command,Command::Search{cancel,..}if cancel.is_cancelled()){return}
  if matches!(&command,Command::Search{ticket,query_generation,scope:Scope::Global,..}if self.global.stale_search(*ticket,*query_generation)){return}
  match command{
   Command::Manage{request,action,reply}=>{let result=self.manage(action);self.deliver(reply,management::Reply{request,result});},
   Command::Register(path)=>{let result=locate(&path).and_then(|r|self.register(r));if let Err(e)=result{self.last_error=Some(e)}},
   Command::RegisterMany(paths)=>{for path in paths{if let Err(e)=locate(&path).and_then(|r|self.register(r)){self.last_error=Some(e);break}}},
   command @ Command::Search{scope:Scope::Global,..}=>{
    let(ticket,reply)=match &command{Command::Search{ticket,reply,..}=>(*ticket,reply.clone()),_=>unreachable!()};
    if let Some(id)=self.panels.remove(&ticket.session){if let Some(live)=self.slots.get(&id).and_then(|s|s.live.as_ref()){let _=live.actor.send(Command::Directory(DirectoryCommand::Close(ticket.session)));}}
    let result=if ticket.session>=1u64<<63{Err("会话编号保留给跨源搜索".into())}
     else if let Some(e)=&self.startup_error{Err(e.clone())}
     else{let sources=self.slots.iter().map(|(id,s)|(id.clone(),s.registration.root.clone())).collect();self.global.start(command,sources)};
    match result{Ok(outgoing)=>self.dispatch_global(outgoing),Err(message)=>{let _=reply.try_send(DirectoryUpdate::Error{ticket,message});}}
   },
   Command::Search{ticket,path,expected,scope,options,query_generation,cancel,reply}=>{
    if ticket.session>=1u64<<63{let _=reply.try_send(DirectoryUpdate::Error{ticket,message:"会话编号保留给跨源搜索".into()});return}
    if self.global.contains(ticket.session){match self.global.command(DirectoryCommand::Close(ticket.session)){Ok(outgoing)=>self.dispatch_global(outgoing),Err(e)=>{let _=reply.try_send(DirectoryUpdate::Error{ticket,message:e});return}}}
    let id=self.slots.iter().filter(|(_,s)|contains_path(&s.registration.root.path,&path)).max_by_key(|(_,s)|fm_contracts::path_key(&s.registration.root.path).len()).map(|(id,_)|id.clone());
    let result=(||{
     if let Some(e)=&self.startup_error{return Err(e.clone())}
     if scope==Scope::Global{return Err("跨磁盘全局排序与分页尚未接入，请选择已登记磁盘进行搜索".into())}
     let id=id.ok_or("请选择已登记的磁盘或目录根进行搜索；不扩大查询范围")?;
     let slot=&self.slots[&id];let actual=locate(&path)?;if expected.is_some_and(|e|e!=actual.id){return Err("搜索目录身份已变化".into())}
     let live=slot.live.as_ref().ok_or_else(||slot.error.clone().unwrap_or_else(||"索引正在初始化".into()))?;
     if let Some(previous)=self.panels.get(&ticket.session){if previous!=&id{if let Some(old)=self.slots.get(previous).and_then(|s|s.live.as_ref()){old.actor.send(Command::Directory(DirectoryCommand::Close(ticket.session)))?;}}}
     live.actor.send(Command::Search{ticket,path,expected,scope,options,query_generation,cancel,reply:reply.clone()})?;
     self.panels.insert(ticket.session,id);Ok(())
    })();if let Err(message)=result{let _=reply.try_send(DirectoryUpdate::Error{ticket,message});}
   },
   Command::Directory(c)=>{let session=directory_session(&c);if session.is_some_and(|s|self.global.contains(s)){match self.global.command(c){Ok(outgoing)=>self.dispatch_global(outgoing),Err(e)=>{self.global.report_error(session.unwrap(),e.clone());self.last_error=Some(e)}}return}if let Some(id)=session.and_then(|s|self.panels.get(&s)){if let Some(l)=self.slots.get(id).and_then(|s|s.live.as_ref()){let _=l.actor.send(Command::Directory(c));}}},
   Command::Changed(paths)=>self.broadcast(|_|Command::Changed(paths.clone())),
   Command::Invalidate=>{self.broadcast(|_|Command::Invalidate);self.global.external_invalidated();},
   Command::NotificationGap=>self.broadcast(|_|Command::NotificationGap),
   Command::Resume{ticket,cancel}=>{if !self.resume_global(ticket,cancel.clone()){self.for_panel(ticket,Command::Resume{ticket,cancel})}},
   Command::ResumeIfRootMatches{ticket,cancel}=>{if !self.resume_global(ticket,cancel.clone()){self.for_panel(ticket,Command::ResumeIfRootMatches{ticket,cancel})}},
   Command::ReleaseReadPause{guard,paths,resume}=>{
    // One guard cannot be duplicated among actors. Release it once; notify each
    // actor through its own ingress and resume only its existing panel tickets.
    drop(guard);self.broadcast(|_|Command::Changed(paths.clone()));self.global.external_invalidated();
    for(ticket,cancel)in resume{if !self.resume_global(ticket,cancel.clone()){self.for_panel(ticket,Command::ResumeIfRootMatches{ticket,cancel})}}
   },
   Command::RootChanges(changes)=>{for(old,new)in changes{if self.exact(&old).is_ok(){let result=match new{Some(new)=>self.replace(&old,new),None=>self.remove(&old)};if let Err(e)=result{self.last_error=Some(e);break}}}},
   Command::Relocate{previous,bound}=>{if self.exact(&previous).is_ok(){if let Err(e)=self.replace(&previous,bound){self.last_error=Some(e)}}},
  }
 }
 fn deliver(&mut self,tx:SyncSender<management::Reply>,reply:management::Reply){match tx.try_send(reply){Err(mpsc::TrySendError::Full(reply))=>self.replies.push_back((tx,reply)),_=>{}}}
 fn flush_replies(&mut self){for _ in 0..self.replies.len(){let(tx,reply)=self.replies.pop_front().unwrap();self.deliver(tx,reply);}} fn resume_global(&mut self,ticket:Ticket,cancel:Cancel)->bool{
  if !self.global.contains(ticket.session){return false}
  match self.global.command(DirectoryCommand::Refresh{ticket,cancel}){Ok(outgoing)=>self.dispatch_global(outgoing),Err(e)=>{self.global.report_error(ticket.session,e.clone());self.last_error=Some(e)}}true
 }
 fn for_panel(&self,ticket:Ticket,c:Command){if let Some(l)=self.panels.get(&ticket.session).and_then(|id|self.slots.get(id)).and_then(|s|s.live.as_ref()){let _=l.actor.send(c);}}
 fn broadcast(&mut self,make:impl Fn(&LocatedFile)->Command){for slot in self.slots.values_mut(){if let Some(l)=&slot.live{if let Err(e)=l.actor.send(make(&slot.registration.root)){slot.error=Some(e)}}}}
}
fn empty_status()->Status{Status{schema:6,database_bytes:0,budget_bytes:0,automatic_capacity:true,configured_budget_bytes:None,startup_recovery:None,storage:None,roots:vec![],exclusions:Default::default()}}
fn actor_status(actor:&Actor,action:Action)->Result<Status>{let(tx,rx)=mpsc::sync_channel(1);actor.send(Command::Manage{request:1,action,reply:tx})?;let r=rx.recv_timeout(Duration::from_secs(3)).map_err(|e|e.to_string())?;if r.request!=1{return Err("索引状态响应编号不符".into())}r.result}
fn source_id(root:&LocatedFile)->Result<String>{let bytes=serde_json::to_vec(root).map_err(|e|e.to_string())?;Ok(format!("{:x}",Sha256::digest(bytes)))}
fn same_path(a:&Path,b:&Path)->bool{fm_contracts::path_key(a)==fm_contracts::path_key(b)}
fn locate(path:&Path)->Result<LocatedFile>{let e=ReadScope::ordinary().inspect(path).map_err(|e|e.to_string())?;if !e.is_dir||e.is_link||e.details.attributes.unwrap_or(0)&0x400!=0{return Err("索引根必须是真实文件夹，不能是链接或重解析点".into())}Ok(e.file)}
fn verify_root(root:&LocatedFile)->Result<()>{if locate(&root.path)?!=*root{return Err("索引根的文件标识已变化".into())}Ok(())}
fn ensure_dir(path:&Path)->Result<()>{
 if !path.is_absolute(){return Err("索引目录必须为绝对路径".into())}
 for p in path.ancestors().collect::<Vec<_>>().into_iter().rev(){
  if p.as_os_str().is_empty(){continue}
  match fs::symlink_metadata(p){Ok(m)=>{if !m.is_dir()||m.file_type().is_symlink(){return Err("索引目录链包含链接或非目录".into())}
   #[cfg(windows)]{use std::os::windows::fs::MetadataExt;if m.file_attributes()&0x400!=0{return Err("索引目录链包含重解析点".into())}}
  },Err(e)if e.kind()==std::io::ErrorKind::NotFound=>fs::create_dir(p).map_err(|e|e.to_string())?,Err(e)=>return Err(e.to_string())}
 }Ok(())
}
fn open_source(config:&Config,base:&Path,r:&Registration)->Result<Live>{
 verify_root(&r.root)?;
 let generation=base.join(format!("source-{}",r.id)).join(format!("generation-{:020}",r.generation));
 let profile=generation.join("profile");let namespace=generation.join("namespace");ensure_dir(&profile)?;ensure_dir(&namespace)?;
 let profile_id=locate(&profile)?;let namespace_id=locate(&namespace)?;
 let mut protected=config.protected_directories.clone();protected.push(config.data_directory.clone());
 let rules=protected.into_iter().enumerate().map(|(i,path)|exclusions::Rule{id:(i+1)as u64,volume:None,kind:exclusions::Kind::Directory{path}}).collect::<Vec<_>>();
 exclusions::validate(&rules)?;let exclusions=exclusions::Snapshot{schema:exclusions::RULE_SCHEMA,revision:1,rules};
 let decision=if profile.join("compact-startup-v1.json").exists(){Decision::RecoverOnly}else{Decision::ExplicitRebuild};
 let(store,_)=Store::open(profile,None)?;let owner=handoff::start(store,file_reads().clone())?;
 let parent=Cancel::default();let limits=Limits{capacity:Capacity::Automatic,max_batch_bytes:1024*1024};
 let rebuild=RebuildPolicy{max_children:32,max_retained_bytes:u64::MAX,build_reserve_bytes:64*1024*1024,free_floor_bytes:256*1024*1024};
 let mut source=Source::start(&owner.registry,Binding{profile:profile_id,namespace:namespace_id},file_reads(),&parent,decision,limits,"store-00000000000000000000000000000001".into(),rebuild,ReadBinding::Ordinary,r.root.clone(),exclusions.clone())?;
 let end=Instant::now()+Duration::from_secs(30);
 loop{match source.poll()?{State::Ready=>break,State::Failed|State::Closed|State::Cancelled=>return Err("索引来源初始化终止".into()),_=>{}}
  if Instant::now()>=end{return Err("索引来源初始化超时，保留原数据并等待重试".into())}thread::sleep(Duration::from_millis(2));
 }
 let cache=source.ready_cache_path()?;
 let mut options=FreshOptions::new(ReadBinding::Ordinary,r.root.clone(),cache.parent().ok_or("索引路径无父目录")?.to_owned(),cache.file_name().ok_or("索引路径无名称")?.to_owned());
 options.capacity=Capacity::Automatic;options.exclusions=exclusions;options.native_notifications=true;
 let actor=Actor::start_registered(options,&mut source)?;Ok(Live{actor,owner})
}
fn validate_catalog(c:&Catalog)->Result<()>{
 if c.version!=1||c.sources.len()>MAX_SOURCES{return Err("索引来源清单格式或数量无效".into())}
 let mut ids=std::collections::HashSet::new();let mut paths=std::collections::HashSet::new();
 for r in &c.sources{if r.generation==0||!r.root.path.is_absolute()||r.id!=source_id(&r.root)?||!ids.insert(r.id.clone())||!paths.insert(fm_contracts::path_key(&r.root.path)){return Err("索引来源清单身份或路径重复/无效".into())}}Ok(())
}
fn load_catalog(base:&Path)->Result<Catalog>{
 let mut latest=None;
 for e in fs::read_dir(base).map_err(|e|e.to_string())?{let e=e.map_err(|e|e.to_string())?;let name=e.file_name();let Some(name)=name.to_str()else{continue};
  if let Some(n)=name.strip_prefix("catalog-").and_then(|s|s.strip_suffix(".json")){
   if n.len()!=20||!n.bytes().all(|c|c.is_ascii_digit()){return Err("索引来源清单名称无效".into())}
   let revision=n.parse::<u64>().map_err(|e|e.to_string())?;if latest.as_ref().is_none_or(|(old,_)|revision>*old){latest=Some((revision,e.path()))}
  }
 }
 let Some((revision,path))=latest else{return Ok(Catalog::default())};
 let meta=fs::symlink_metadata(&path).map_err(|e|e.to_string())?;
 if !meta.is_file()||meta.file_type().is_symlink()||meta.len()>1024*1024{return Err("索引清单不是受支持的普通文件".into())}
 let catalog:Catalog=serde_json::from_slice(&fs::read(path).map_err(|e|e.to_string())?).map_err(|e|format!("索引来源清单损坏；未覆盖旧数据：{e}"))?;
 if catalog.revision!=revision{return Err("索引来源清单版本不符".into())}validate_catalog(&catalog)?;Ok(catalog)
}
fn publish_catalog(base:&Path,c:&Catalog)->Result<()>{
 let bytes=serde_json::to_vec(c).map_err(|e|e.to_string())?;if bytes.len()>1024*1024{return Err("索引清单过大".into())}
 static ATTEMPT:AtomicU64=AtomicU64::new(1);let nonce=ATTEMPT.fetch_add(1,Ordering::Relaxed);let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos();let pending=base.join(format!("catalog-{:020}.{}-{now}-{nonce}.pending",c.revision,std::process::id()));let published=base.join(format!("catalog-{:020}.json",c.revision));
 let mut f=OpenOptions::new().write(true).create_new(true).open(&pending).map_err(|e|format!("创建索引清单失败（保留待确认文件）：{e}"))?;
 f.write_all(&bytes).and_then(|_|f.sync_all()).map_err(|e|e.to_string())?;drop(f);
 if published.exists(){return Err("索引清单版本已存在，不覆盖".into())}fs::rename(pending,published).map_err(|e|e.to_string())
}
fn directory_session(c:&DirectoryCommand)->Option<u64>{match c{
 DirectoryCommand::Close(s)=>Some(*s),
 DirectoryCommand::Page{ticket,..}|DirectoryCommand::Options{ticket,..}|DirectoryCommand::Refresh{ticket,..}|DirectoryCommand::Select{ticket,..}|DirectoryCommand::Anchor{ticket,..}|DirectoryCommand::Capture{ticket,..}|DirectoryCommand::CaptureSelection{ticket,..}|DirectoryCommand::Details{ticket,..}|DirectoryCommand::CaptureMemory{ticket,..}|DirectoryCommand::RestoreSelectionMemory{ticket,..}|DirectoryCommand::RestoreMemory{ticket,..}=>Some(ticket.session),_=>None,
}}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn empty_is_valid_and_has_no_quota(){validate_catalog(&Catalog::default()).unwrap();let s=empty_status();assert!(s.roots.is_empty());assert!(s.automatic_capacity);assert_eq!(s.capacity_limit_bytes(),None);assert!(s.startup_recovery.is_none());}
 #[test]fn invalid_schema_is_not_adopted(){let mut c=Catalog::default();c.version=2;assert!(validate_catalog(&c).is_err());}
 #[test]fn revision_publication_preserves_previous(){let p=std::env::temp_dir().join(format!("fm-product-catalog-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));ensure_dir(&p).unwrap();fs::write(p.join("catalog-00000000000000000001.pending"),b"interrupted").unwrap();let mut c=Catalog::default();c.revision=1;publish_catalog(&p,&c).unwrap();c.revision=2;publish_catalog(&p,&c).unwrap();assert_eq!(load_catalog(&p).unwrap().revision,2);assert!(p.join("catalog-00000000000000000001.json").exists());assert!(publish_catalog(&p,&c).is_err());}
}
fn contains_path(root:&Path,path:&Path)->bool{let a=fm_contracts::path_key(root);let b=fm_contracts::path_key(path);a==b||b.strip_prefix(&a).is_some_and(|tail|tail.starts_with("005c"))}
fn catalog_lock(base:&Path)->Result<fs::File>{
 let path=base.join("catalog-owner.lock");
 if let Ok(m)=fs::symlink_metadata(&path){if !m.is_file()||m.file_type().is_symlink(){return Err("索引清单锁不是普通文件".into())}}
 let mut options=OpenOptions::new();options.read(true).write(true).create(true);
 #[cfg(windows)]{use std::os::windows::fs::OpenOptionsExt;options.share_mode(0);}
 options.open(path).map_err(|e|format!("索引已由其他窗口持有或无法锁定：{e}"))
}




#[cfg(test)]mod product_regressions{
 use super::*;
 fn isolated(label:&str)->PathBuf{std::env::temp_dir().join(format!("fm-product-{label}-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()))}
 #[test]fn empty_owner_preserves_main_settings_and_drains(){
  let base=isolated("empty");let profile=base.join("main-profile");let data=base.join("data");ensure_dir(&profile).unwrap();ensure_dir(&data).unwrap();
  let original=b"user settings and bookmarks must not be parsed or rewritten by index owner";fs::write(profile.join("settings.json"),original).unwrap();
  let mut w=Worker::new(Config{data_directory:data,protected_directories:vec![profile.clone()]});assert!(w.startup_error.is_none());assert!(w.status().unwrap().roots.is_empty());w.close_all().unwrap();assert_eq!(fs::read(profile.join("settings.json")).unwrap(),original);
 }
 #[test]fn damaged_latest_catalog_does_not_roll_back_or_overwrite(){
  let data=isolated("damaged");let base=data.join(DIRECTORY);ensure_dir(&base).unwrap();let mut catalog=Catalog::default();catalog.revision=1;publish_catalog(&base,&catalog).unwrap();
  let damaged=base.join("catalog-00000000000000000002.json");fs::write(&damaged,b"broken").unwrap();
  let mut w=Worker::new(Config{data_directory:data,protected_directories:vec![]});assert!(w.startup_error.is_some());assert!(w.manage(Action::Inspect).is_err());assert_eq!(fs::read(damaged).unwrap(),b"broken");assert!(base.join("catalog-00000000000000000001.json").exists());
 }
 #[cfg(windows)]#[test]fn volume_contains_children_not_prefix_siblings(){assert!(contains_path(Path::new(r"C:\"),Path::new(r"C:\Documents")));assert!(contains_path(Path::new(r"C:\Documents"),Path::new(r"c:\documents\child")));assert!(!contains_path(Path::new(r"C:\Documents"),Path::new(r"C:\DocumentsOther")));}
}

fn overlaps(a:&Path,b:&Path)->bool{contains_path(a,b)||contains_path(b,a)}
#[cfg(all(test,windows))]mod overlap_regressions{
 use super::*;
 #[test]fn overlap_blocks_nested_sources_but_not_prefix_siblings(){
  assert!(overlaps(Path::new(r"C:\"),Path::new(r"C:\foo")));
  assert!(overlaps(Path::new(r"C:\foo"),Path::new(r"C:\")));
  assert!(overlaps(Path::new(r"C:\foo"),Path::new(r"c:\FOO\child")));
  assert!(!overlaps(Path::new(r"C:\foo"),Path::new(r"C:\foobar")));
  assert!(!overlaps(Path::new(r"C:\foo"),Path::new(r"D:\foo")));
 }
}

#[cfg(all(test,windows))]
#[path="compact_product_owner_e2e_tests.rs"] mod product_e2e_tests;

fn startup_recovery_message(error:String)->String{
 if error.starts_with("NeedExplicitRebuild:"){
  format!("旧索引没有可信的完整关闭记录，已保留且未继续使用。请在索引管理中对该位置点击“重建”；将创建新索引，不删除原文件或旧索引。原因：{error}")
 }else{error}
}
#[cfg(test)] mod rebuild_guidance_tests{
 use super::*;
 #[test]fn dirty_startup_has_actionable_non_destructive_guidance(){
  let e=startup_recovery_message("NeedExplicitRebuild: registered index is not clean".into());
  assert!(e.contains("重建")&&e.contains("不删除原文件或旧索引")&&e.contains("NeedExplicitRebuild:"));
 }
 #[test]fn unrelated_storage_error_is_not_disguised_as_dirty_rebuild(){
  let e="checkpoint failed: disk I/O error".to_string();assert_eq!(startup_recovery_message(e.clone()),e);
 }
}

#[cfg(test)] mod startup_state_tests{
 use super::*;
 fn config(label:&str)->Config{let p=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root")).join(format!("fm-owner-startup-{label}-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));fs::create_dir_all(&p).unwrap();Config{data_directory:p,protected_directories:vec![]}}
 #[test]
 fn initialization_past_inspect_deadline_is_observable_and_reinspect_succeeds(){
  let config=config("slow");let(release,wait)=mpsc::sync_channel(1);
  let c=Client::start_with(config,Some(Box::new(move||{wait.recv().unwrap();}))).unwrap();
  assert!(c.opening());let(tx,rx)=mpsc::sync_channel(1);c.manage_index(1,Action::Inspect,tx).unwrap();
  assert!(rx.recv_timeout(Duration::from_millis(10050)).is_err());assert_eq!(c.startup_state(),StartupState::Opening);
  let(tx,_)=mpsc::sync_channel(1);assert!(c.manage_index(2,Action::UseAutomaticCapacity{expected_budget_bytes:0},tx).is_err());
  release.send(()).unwrap();assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap().result.is_ok());assert_eq!(c.startup_state(),StartupState::Ready);
  let(tx,rx)=mpsc::sync_channel(1);c.manage_index(3,Action::Inspect,tx).unwrap();assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap().result.is_ok());
  c.shutdown(Duration::from_secs(5)).unwrap();assert_eq!(c.startup_state(),StartupState::Closed);
 }
 #[test]
 fn corrupt_catalog_exits_opening_and_preserves_terminal_error(){
  let config=config("corrupt");let base=config.data_directory.join(DIRECTORY);fs::create_dir(&base).unwrap();fs::write(base.join("catalog-00000000000000000001.json"),b"broken").unwrap();
  let c=Client::start(config).unwrap();let deadline=Instant::now()+Duration::from_secs(5);while c.opening()&&Instant::now()<deadline{thread::sleep(Duration::from_millis(2));}
  let StartupState::Failed(error)=c.startup_state()else{panic!("expected terminal startup failure")};assert!(!error.is_empty());
  let(tx,_)=mpsc::sync_channel(1);assert_eq!(c.manage_index(4,Action::Inspect,tx).unwrap_err(),error);
  let _=c.shutdown(Duration::from_secs(5));assert_eq!(c.startup_state(),StartupState::Failed(error));
 }
 #[test]
 fn initialization_panic_cannot_leave_opening_latched(){
  let c=Client::start_with(config("panic"),Some(Box::new(||panic!("controlled initialization failure")))).unwrap();
  let deadline=Instant::now()+Duration::from_secs(5);while c.opening()&&Instant::now()<deadline{thread::sleep(Duration::from_millis(2));}
  assert!(matches!(c.startup_state(),StartupState::Failed(_)));assert!(!c.opening());
  let(tx,_)=mpsc::sync_channel(1);assert!(c.manage_index(5,Action::Inspect,tx).is_err());
 }

}

#[cfg(test)]mod deferred_open_tests{
 use super::*;
 struct Release(Arc<AtomicBool>);impl Drop for Release{fn drop(&mut self){self.0.store(true,Ordering::Release)}}
 fn setup()->(Config,LocatedFile){
  let parent=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root"));let base=parent.join(format!("deferred-open-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
  let path=base.join("source");ensure_dir(&path).unwrap();fs::write(path.join("owned.txt"),b"fixture").unwrap();let root=locate(&path).unwrap();let config=Config{data_directory:base.join("data"),protected_directories:vec![]};let catalog_base=config.data_directory.join(DIRECTORY);ensure_dir(&catalog_base).unwrap();
  publish_catalog(&catalog_base,&Catalog{version:1,revision:1,sources:vec![Registration{id:source_id(&root).unwrap(),root:root.clone(),generation:1}]}).unwrap();(config,root)
 }
 fn blocked(config:Config)->(Client,Arc<AtomicBool>,Arc<AtomicBool>){let release=Arc::new(AtomicBool::new(false));let entered=Arc::new(AtomicBool::new(false));let r=release.clone();let e=entered.clone();let hook:Arc<dyn Fn()+Send+Sync>=Arc::new(move||{e.store(true,Ordering::Release);while !r.load(Ordering::Acquire){thread::sleep(Duration::from_millis(2));}});let c=Client::start_internal(config,None,Some(hook)).unwrap();(c,release,entered)}
 fn wait(flag:&AtomicBool){let end=Instant::now()+Duration::from_secs(5);while !flag.load(Ordering::Acquire){assert!(Instant::now()<end,"controlled open did not enter");thread::sleep(Duration::from_millis(2));}}
 #[test]fn latest_global_query_wins_and_waiting_does_not_block_inspect_or_close(){
  let(config,_)=setup();let mut w=Worker::new_deferred(config,None);let(tx,_rx)=mpsc::sync_channel(16);
  let request=|generation,q,reply|Command::Search{ticket:Ticket{session:714,lane:Lane::Query,generation},path:PathBuf::new(),expected:None,scope:Scope::Global,options:ViewOptions::default(),query_generation:q,cancel:Cancel::default(),reply};
  w.command(request(2,4,tx.clone()));assert_eq!(w.opening_queries.len(),1);let first=w.opening_queries.values().next().unwrap().ticket;
  w.command(request(1,9,tx.clone()));w.command(request(2,3,tx.clone()));assert_eq!(w.opening_queries.values().next().unwrap().ticket,first);
  w.command(request(2,5,tx));assert_eq!(w.opening_queries.len(),1);assert_ne!(w.opening_queries.values().next().unwrap().ticket,first);
  assert!(w.manage(Action::Inspect).is_ok());w.command(Command::Directory(DirectoryCommand::Close(714)));assert!(w.opening_queries.is_empty());assert_eq!(w.opening_query_bytes,0);w.close_all().unwrap();
 }
 #[test]fn restored_search_waits_then_runs_once_without_manual_refresh(){
  let(config,_)=setup();let(c,release,entered)=blocked(config);let _unblock=Release(release.clone());wait(&entered);
  let(tx,rx)=mpsc::sync_channel(32);let ticket=Ticket{session:710,lane:Lane::Query,generation:1};
  c.send(Command::Search{ticket,path:PathBuf::new(),expected:None,scope:Scope::Global,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply:tx}).unwrap();
  let end=Instant::now()+Duration::from_secs(2);let mut loading=false;while Instant::now()<end&&!loading{match rx.recv_timeout(Duration::from_millis(100)){Ok(DirectoryUpdate::View(v))=>{assert!(matches!(v.state,LoadState::Loading|LoadState::Partial(_)));loading=true},Ok(DirectoryUpdate::Error{message,..})=>panic!("initializing search failed: {message}"),_=>{}}}assert!(loading);
  release.store(true,Ordering::Release);let end=Instant::now()+Duration::from_secs(40);let mut found=false;
  while Instant::now()<end&&!found{match rx.recv_timeout(Duration::from_millis(100)){Ok(DirectoryUpdate::View(v))=>{assert_eq!(v.ticket,ticket);if let LoadState::Partial(reason)=&v.state{assert!(!reason.contains("Source dispatch failed"));}found=v.total==1},Ok(DirectoryUpdate::Error{message,..})=>panic!("ready search failed: {message}"),_=>{}}}
  assert!(found,"search must resume automatically, without another Search or Rebuild");c.shutdown(Duration::from_secs(35)).unwrap();
 }
 #[test]fn startup_search_close_and_cancel_prevent_late_dispatch(){
  let(config,_)=setup();let(c,release,entered)=blocked(config);let _unblock=Release(release.clone());wait(&entered);
  let mut receivers=vec![];
  for session in [711,712]{let(tx,rx)=mpsc::sync_channel(8);let cancel=Cancel::default();c.send(Command::Search{ticket:Ticket{session,lane:Lane::Query,generation:1},path:PathBuf::new(),expected:None,scope:Scope::Global,options:ViewOptions::default(),query_generation:1,cancel:cancel.clone(),reply:tx}).unwrap();if session==711{c.send(Command::Directory(DirectoryCommand::Close(session))).unwrap()}else{cancel.cancel()}receivers.push(rx);}
  // Queue barrier ensures Close was handled before the ready transition.
  let(tx,rx)=mpsc::sync_channel(1);c.manage_index(713,Action::Inspect,tx).unwrap();rx.recv_timeout(Duration::from_secs(2)).unwrap().result.unwrap();
  release.store(true,Ordering::Release);let end=Instant::now()+Duration::from_secs(30);while c.opening(){assert!(Instant::now()<end);thread::sleep(Duration::from_millis(5));}
  c.shutdown(Duration::from_secs(35)).unwrap();for rx in receivers{assert!(!rx.try_iter().any(|e|matches!(e,DirectoryUpdate::View(v) if v.total>0)));}
 }
 #[test]fn waiting_global_search_opens_healthy_source_and_reports_panicked_source_partial(){
  let(config,first)=setup();let b=first.path.parent().unwrap().join("source-b");ensure_dir(&b).unwrap();fs::write(b.join("second.txt"),b"fixture").unwrap();let second=locate(&b).unwrap();let base=config.data_directory.join(DIRECTORY);
  publish_catalog(&base,&Catalog{version:1,revision:2,sources:vec![Registration{id:source_id(&first).unwrap(),root:first,generation:1},Registration{id:source_id(&second).unwrap(),root:second,generation:1}]}).unwrap();
  let release=Arc::new(AtomicBool::new(false));let _unblock=Release(release.clone());let entered=Arc::new(AtomicBool::new(false));let calls=Arc::new(AtomicU64::new(0));let r=release.clone();let e=entered.clone();
  let hook:Arc<dyn Fn()+Send+Sync>=Arc::new(move||{if calls.fetch_add(1,Ordering::SeqCst)==1{e.store(true,Ordering::Release);while !r.load(Ordering::Acquire){thread::sleep(Duration::from_millis(2));}panic!("controlled second source startup failure");}});
  let c=Client::start_internal(config,None,Some(hook)).unwrap();let end=Instant::now()+Duration::from_secs(30);while !entered.load(Ordering::Acquire){assert!(Instant::now()<end);thread::sleep(Duration::from_millis(5));}
  let(tx,rx)=mpsc::sync_channel(32);c.send(Command::Search{ticket:Ticket{session:717,lane:Lane::Query,generation:1},path:PathBuf::new(),expected:None,scope:Scope::Global,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply:tx}).unwrap();
  let end=Instant::now()+Duration::from_secs(2);let mut loading=false;while Instant::now()<end&&!loading{if let Ok(DirectoryUpdate::View(v))=rx.recv_timeout(Duration::from_millis(50)){loading=matches!(v.state,LoadState::Loading|LoadState::Partial(_));}}assert!(loading);
  let(tx,irx)=mpsc::sync_channel(1);c.manage_index(718,Action::Inspect,tx).unwrap();assert!(irx.recv_timeout(Duration::from_secs(2)).unwrap().result.unwrap().roots.iter().all(|r|matches!(r.state,LoadState::Loading)));
  release.store(true,Ordering::Release);let end=Instant::now()+Duration::from_secs(40);let mut partial=false;while Instant::now()<end&&!partial{match rx.recv_timeout(Duration::from_millis(100)){Ok(DirectoryUpdate::View(v))=>partial=v.total==1&&matches!(v.state,LoadState::Partial(_)),Ok(DirectoryUpdate::Error{message,..})=>panic!("healthy source should remain searchable: {message}"),_=>{}}}
  assert!(partial,"must settle without manual Search and retain healthy rows");assert!(!c.opening());c.shutdown(Duration::from_secs(35)).unwrap();
 }
 #[test]fn healthy_source_is_visible_while_other_native_open_is_blocked_then_rejoins(){
  let(config,first)=setup();let path=first.path.parent().unwrap().join("source-b");ensure_dir(&path).unwrap();fs::write(path.join("second.txt"),b"fixture").unwrap();let second=locate(&path).unwrap();let base=config.data_directory.join(DIRECTORY);
  publish_catalog(&base,&Catalog{version:1,revision:2,sources:vec![Registration{id:source_id(&first).unwrap(),root:first,generation:1},Registration{id:source_id(&second).unwrap(),root:second,generation:1}]}).unwrap();
  let release=Arc::new(AtomicBool::new(false));let _unblock=Release(release.clone());let entered=Arc::new(AtomicBool::new(false));let calls=Arc::new(AtomicU64::new(0));let r=release.clone();let e=entered.clone();
  let hook:Arc<dyn Fn()+Send+Sync>=Arc::new(move||{if calls.fetch_add(1,Ordering::SeqCst)==1{e.store(true,Ordering::Release);while !r.load(Ordering::Acquire){thread::sleep(Duration::from_millis(2));}}});let c=Client::start_internal(config,None,Some(hook)).unwrap();let end=Instant::now()+Duration::from_secs(30);while !entered.load(Ordering::Acquire){assert!(Instant::now()<end);thread::sleep(Duration::from_millis(5));}
  let(tx,rx)=mpsc::sync_channel(32);c.send(Command::Search{ticket:Ticket{session:719,lane:Lane::Query,generation:1},path:PathBuf::new(),expected:None,scope:Scope::Global,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply:tx}).unwrap();
  let end=Instant::now()+Duration::from_secs(5);let mut visible=false;while Instant::now()<end&&!visible{if let Ok(DirectoryUpdate::View(v))=rx.recv_timeout(Duration::from_millis(50)){visible=v.total==1&&matches!(v.state,LoadState::Partial(_));}}assert!(visible,"healthy source must appear before releasing second source, not after 30s");assert!(c.opening());
  let(tx,irx)=mpsc::sync_channel(1);c.manage_index(720,Action::Inspect,tx).unwrap();assert!(irx.recv_timeout(Duration::from_secs(2)).unwrap().result.is_ok());
  release.store(true,Ordering::Release);let end=Instant::now()+Duration::from_secs(40);let mut both=false;while Instant::now()<end&&!both{if let Ok(DirectoryUpdate::View(v))=rx.recv_timeout(Duration::from_millis(100)){both=v.total==2;}}assert!(both,"second source must join without another Search");c.shutdown(Duration::from_secs(35)).unwrap();
 }
 #[test]fn two_slots_allow_healthy_results_while_first_open_call_stays_blocked(){
  let(config,first)=setup();let path=first.path.parent().unwrap().join("source-b");ensure_dir(&path).unwrap();fs::write(path.join("second.txt"),b"fixture").unwrap();let second=locate(&path).unwrap();let base=config.data_directory.join(DIRECTORY);
  publish_catalog(&base,&Catalog{version:1,revision:2,sources:vec![Registration{id:source_id(&first).unwrap(),root:first,generation:1},Registration{id:source_id(&second).unwrap(),root:second,generation:1}]}).unwrap();
  let release=Arc::new(AtomicBool::new(false));let _unblock=Release(release.clone());let entered=Arc::new(AtomicBool::new(false));let calls=Arc::new(AtomicU64::new(0));let r=release.clone();let e=entered.clone();
  let hook:Arc<dyn Fn()+Send+Sync>=Arc::new(move||{if calls.fetch_add(1,Ordering::SeqCst)==0{e.store(true,Ordering::Release);while !r.load(Ordering::Acquire){thread::sleep(Duration::from_millis(2));}}});let c=Client::start_internal(config,None,Some(hook)).unwrap();let end=Instant::now()+Duration::from_secs(30);while !entered.load(Ordering::Acquire){assert!(Instant::now()<end);thread::sleep(Duration::from_millis(5));}
  let(tx,rx)=mpsc::sync_channel(32);c.send(Command::Search{ticket:Ticket{session:719,lane:Lane::Query,generation:1},path:PathBuf::new(),expected:None,scope:Scope::Global,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply:tx}).unwrap();
  let end=Instant::now()+Duration::from_secs(5);let mut visible=false;while Instant::now()<end&&!visible{if let Ok(DirectoryUpdate::View(v))=rx.recv_timeout(Duration::from_millis(50)){visible=v.total==1&&matches!(v.state,LoadState::Partial(_));}}assert!(visible,"healthy source must appear before releasing first blocked open call, not after 30s");assert!(c.opening());
  let(tx,irx)=mpsc::sync_channel(1);c.manage_index(720,Action::Inspect,tx).unwrap();assert!(irx.recv_timeout(Duration::from_secs(2)).unwrap().result.is_ok());
  release.store(true,Ordering::Release);let end=Instant::now()+Duration::from_secs(40);let mut both=false;while Instant::now()<end&&!both{if let Ok(DirectoryUpdate::View(v))=rx.recv_timeout(Duration::from_millis(100)){both=v.total==2;}}assert!(both,"second source must join without another Search");c.shutdown(Duration::from_secs(35)).unwrap();
 }
 #[test]fn opening_query_cancel_and_generation_change_never_dispatch_old_payload(){
  let(config,_)=setup();let mut w=Worker::new_deferred(config,None);let(tx,_rx)=mpsc::sync_channel(32);let command=|reply|Command::Search{ticket:Ticket{session:721,lane:Lane::Query,generation:1},path:PathBuf::new(),expected:None,scope:Scope::Global,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply};
  w.command(command(tx.clone()));assert_eq!(w.opening_queries.len(),1);w.opening_queries.values().next().unwrap().cancel.cancel();w.flush_opening_queries();assert!(w.opening_queries.is_empty());assert_eq!(w.opening_query_bytes,0);
  w.command(command(tx));assert_eq!(w.opening_queries.len(),1);for s in w.slots.values_mut(){s.registration.generation+=1;}w.flush_opening_queries();assert!(w.opening_queries.is_empty());assert_eq!(w.opening_query_bytes,0);assert!(w.global.contains(721));w.close_all().unwrap();
 }

 #[test]fn opening_session_overflow_is_explicit_and_close_refunds_capacity(){
  let(config,_)=setup();let mut w=Worker::new_deferred(config,None);let(tx,rx)=mpsc::sync_channel(512);
  let request=|session,reply|Command::Search{ticket:Ticket{session,lane:Lane::Query,generation:1},path:PathBuf::new(),expected:None,scope:Scope::Global,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply};
  for session in 1000..1128{w.command(request(session,tx.clone()));}assert_eq!(w.opening_queries.len(),128);let charged=w.opening_query_bytes;assert!(charged>0);
  w.command(request(1128,tx.clone()));assert_eq!(w.opening_queries.len(),128);assert_eq!(w.opening_query_bytes,charged);assert!(rx.try_iter().any(|e|matches!(e,DirectoryUpdate::Error{message,..}if message.contains("128"))));
  w.command(Command::Directory(DirectoryCommand::Close(1000)));assert_eq!(w.opening_queries.len(),127);assert!(w.opening_query_bytes<charged);
  w.command(request(1128,tx));assert_eq!(w.opening_queries.len(),128);
  for session in 1001..1129{w.command(Command::Directory(DirectoryCommand::Close(session)));}assert!(w.opening_queries.is_empty());assert_eq!(w.opening_query_bytes,0);w.close_all().unwrap();
 }
 #[test]fn opening_options_replace_payload_and_close_cannot_reanimate_old_ticket(){
  let(config,_)=setup();let mut w=Worker::new_deferred(config,None);let(tx,_rx)=mpsc::sync_channel(32);let ticket=Ticket{session:729,lane:Lane::Query,generation:1};
  w.command(Command::Search{ticket,path:PathBuf::new(),expected:None,scope:Scope::Global,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply:tx});
  let old=w.opening_queries.values().next().unwrap().ticket;let old_cancel=w.opening_queries.values().next().unwrap().cancel.clone();let options=ViewOptions{query:Some("latest".into()),..Default::default()};
  w.command(Command::Directory(DirectoryCommand::Options{ticket,query_generation:2,options}));assert_eq!(w.opening_queries.len(),1);let q=w.opening_queries.values().next().unwrap();assert_ne!(q.ticket,old);assert!(old_cancel.is_cancelled());
  let(_,_,o,g):(PathBuf,Option<FileId>,ViewOptions,u64)=serde_json::from_slice(&q.payload).unwrap();assert_eq!(g,2);assert_eq!(o.query.as_deref(),Some("latest"));let current=q.ticket;
  w.command(Command::Directory(DirectoryCommand::Options{ticket,query_generation:1,options:Default::default()}));assert_eq!(w.opening_queries.values().next().unwrap().ticket,current);
  w.command(Command::Directory(DirectoryCommand::Close(729)));assert!(w.opening_queries.is_empty());assert_eq!(w.opening_query_bytes,0);assert!(!w.global.current_child("not-a-source",old));
  w.flush_opening_queries();assert!(w.opening_queries.is_empty());assert!(!w.global.contains(729));w.close_all().unwrap();
 }

 #[test]fn two_slot_bound_and_shutdown_join_do_not_detach_open_jobs(){
  let(config,_)=setup();let mut w=Worker::new_deferred(config,None);let(r,incarnation)=w.opening_queue.front().unwrap().clone();w.opening_queue.clear();let release=Arc::new(AtomicBool::new(false));let done=Arc::new(AtomicU64::new(0));
  for _ in 0..2{let(tx,reply)=mpsc::sync_channel(1);let gate=release.clone();let count=done.clone();let job=thread::spawn(move||{while !gate.load(Ordering::Acquire){thread::sleep(Duration::from_millis(2));}count.fetch_add(1,Ordering::SeqCst);let _=tx.send(Err("controlled failure".into()));});w.opening.push(Opening{incarnation:incarnation.clone(),registration:r.clone(),reply,job:Some(job)});}
  w.opening_queue.push_back((r,incarnation));w.poll_startup();assert_eq!(w.opening.len(),2);assert_eq!(w.opening_queue.len(),1);
  let signal=release.clone();let release_job=thread::spawn(move||{thread::sleep(Duration::from_millis(20));signal.store(true,Ordering::Release);});assert!(w.close_all().is_err());release_job.join().unwrap();assert_eq!(done.load(Ordering::SeqCst),2);assert!(w.opening.is_empty());assert!(w.opening_queue.is_empty());
 }
 #[test]fn stale_open_generation_cannot_install_failure_into_current_slot(){
  let(config,_)=setup();let mut w=Worker::new_deferred(config,None);let(old,incarnation)=w.opening_queue.front().unwrap().clone();w.slots.get_mut(&old.id).unwrap().registration.generation+=1;
  w.install_open_result(&old,&incarnation,Err("stale failure".into())).unwrap();assert!(w.slots[&old.id].error.is_none());assert!(w.slots[&old.id].live.is_none());w.close_all().unwrap();
 }

 #[test]fn root_changes_remove_and_same_registration_readd_rejects_old_incarnation(){
  let(config,_)=setup();let mut w=Worker::new_deferred(config,None);let(old,token)=w.opening_queue.front().unwrap().clone();
  w.command(Command::RootChanges(vec![(old.root.clone(),None)]));assert!(!w.slots.contains_key(&old.id));
  w.open_slot(old.clone());let current=w.slots[&old.id].incarnation.clone();assert!(!Arc::ptr_eq(&token,&current));
  w.install_open_result(&old,&token,Err("retired failure".into())).unwrap();assert!(w.slots[&old.id].error.is_none());
  // Stale queued task must be discarded, not opened against the replacement slot.
  assert!(w.opening_queue.iter().any(|(_,t)|Arc::ptr_eq(t,&token)));
  w.opening_queue.retain(|(_,t)|Arc::ptr_eq(t,&token));w.poll_startup();assert!(w.opening.is_empty());assert!(w.opening_queue.is_empty());w.close_all().unwrap();
 }

 #[test]fn relocate_aba_stale_success_is_closed_without_replacing_current_incarnation(){
  let(config,first)=setup();let mut w=Worker::new_deferred(config.clone(),None);let(old,token)=w.opening_queue.front().unwrap().clone();let live=open_source(&config,&w.base,&old).unwrap();
  let b=first.path.parent().unwrap().join("source-relocate");ensure_dir(&b).unwrap();let second=locate(&b).unwrap();
  w.command(Command::Relocate{previous:first.clone(),bound:second.clone()});w.command(Command::Relocate{previous:second,bound:first});
  assert_eq!(w.slots[&old.id].registration.generation,old.generation);assert!(!Arc::ptr_eq(&w.slots[&old.id].incarnation,&token));
  w.install_open_result(&old,&token,Ok(live)).unwrap();assert!(w.slots[&old.id].live.is_none());assert!(w.slots[&old.id].error.is_none());
  // Reacquiring the owned namespace proves stale success used Live::close, not leaked Drop.
  let reopened=open_source(&config,&w.base,&old).unwrap();reopened.close().unwrap();w.close_all().unwrap();
 }
 #[test]fn pending_query_cannot_cross_same_generation_incarnation(){
  let(config,_)=setup();let mut w=Worker::new_deferred(config,None);let(tx,_rx)=mpsc::sync_channel(32);
  w.command(Command::Search{ticket:Ticket{session:733,lane:Lane::Query,generation:1},path:PathBuf::new(),expected:None,scope:Scope::Global,options:Default::default(),query_generation:1,cancel:Cancel::default(),reply:tx});assert_eq!(w.opening_queries.len(),1);
  let old=w.opening_queries.values().next().unwrap().incarnation.clone();for slot in w.slots.values_mut(){slot.incarnation=Arc::new(());assert!(!Arc::ptr_eq(&old,&slot.incarnation));}
  w.flush_opening_queries();assert!(w.opening_queries.is_empty());assert_eq!(w.opening_query_bytes,0);assert!(w.slots.values().all(|s|s.live.is_none()));w.close_all().unwrap();
 }
 #[test]fn opening_preflight_bounds_fanout_without_allocating_copies(){
  let options=ViewOptions{query:Some("x".repeat(OPENING_QUERY_BYTES/64)),..Default::default()};assert!(preflight_opening_options(&options,64).is_err());assert!(preflight_opening_options(&options,1).is_ok());
  let mut writer=OpeningPreflight{bytes:0,limit:1};assert!(std::io::Write::write_all(&mut writer,b"too big").is_err());assert_eq!(writer.bytes,0);
 }
 #[test]fn pending_payload_writer_refuses_oversize_without_growing(){use std::io::Write;let mut p=OpeningPayload(Vec::new());let bytes=vec![0u8;OPENING_QUERY_BYTES-512];p.write_all(&bytes).unwrap();assert!(p.write_all(&[1]).is_err());assert_eq!(p.0.len(),OPENING_QUERY_BYTES-512);}
 #[test]fn initializing_source_inspect_is_live_and_mutation_not_queued(){
  let(config,root)=setup();let(c,release,entered)=blocked(config);let _unblock=Release(release.clone());wait(&entered);
  let(tx,rx)=mpsc::sync_channel(1);c.manage_index(81,Action::Inspect,tx).unwrap();let status=rx.recv_timeout(Duration::from_secs(2)).expect("Inspect must not wait for source open").result.unwrap();
  assert_eq!(status.roots.len(),1);assert!(matches!(status.roots[0].state,LoadState::Loading));assert!(status.roots[0].work_pending);assert!(c.opening());
  let(tx,_)=mpsc::sync_channel(1);assert!(c.manage_index(82,Action::Rebuild(root),tx).is_err());
  release.store(true,Ordering::Release);let end=Instant::now()+Duration::from_secs(30);while c.opening(){assert!(Instant::now()<end);thread::sleep(Duration::from_millis(10));}assert_eq!(c.startup_state(),StartupState::Ready);c.shutdown(Duration::from_secs(30)).unwrap();
 }
 #[test]fn close_waits_for_owned_open_result_and_releases_catalog_lock(){
  let(config,_)=setup();let(c,release,entered)=blocked(config.clone());let _unblock=Release(release.clone());wait(&entered);let closed=c.begin_close().unwrap();assert!(matches!(closed.recv_timeout(Duration::from_millis(100)),Err(mpsc::RecvTimeoutError::Timeout)));release.store(true,Ordering::Release);closed.recv_timeout(Duration::from_secs(35)).unwrap().unwrap();assert_eq!(c.startup_state(),StartupState::Closed);
  let reopened=Client::start(config).unwrap();let(tx,rx)=mpsc::sync_channel(1);reopened.manage_index(83,Action::Inspect,tx).unwrap();assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap().result.is_ok());reopened.shutdown(Duration::from_secs(35)).unwrap();
 }
 #[test]fn second_source_blocked_inspect_does_not_sample_first_live_actor(){
  let(config,first)=setup();let second_path=first.path.parent().unwrap().join("source-two");ensure_dir(&second_path).unwrap();fs::write(second_path.join("two.txt"),b"fixture").unwrap();let second=locate(&second_path).unwrap();let base=config.data_directory.join(DIRECTORY);
  publish_catalog(&base,&Catalog{version:1,revision:2,sources:vec![Registration{id:source_id(&first).unwrap(),root:first,generation:1},Registration{id:source_id(&second).unwrap(),root:second,generation:1}]}).unwrap();
  let release=Arc::new(AtomicBool::new(false));let _unblock=Release(release.clone());let entered=Arc::new(AtomicBool::new(false));let calls=Arc::new(AtomicU64::new(0));let r=release.clone();let e=entered.clone();let count=calls.clone();let hook:Arc<dyn Fn()+Send+Sync>=Arc::new(move||{if count.fetch_add(1,Ordering::SeqCst)==1{e.store(true,Ordering::Release);while !r.load(Ordering::Acquire){thread::sleep(Duration::from_millis(2));}}});
  let c=Client::start_internal(config,None,Some(hook)).unwrap();let deadline=Instant::now()+Duration::from_secs(30);while !entered.load(Ordering::Acquire){assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(5));}
  // Two native slots can enter the second hook before the first Live installs.
  // Keep the second blocked; bound every Inspect and explicitly await first Live.
  let first_ready_deadline=Instant::now()+Duration::from_secs(30);
  loop {
  let(tx,rx)=mpsc::sync_channel(1);c.manage_index(91,Action::Inspect,tx).unwrap();let status=rx.recv_timeout(Duration::from_secs(2)).expect("blocked second open must not block first status").result.unwrap();assert_eq!(status.roots.len(),2);assert!(status.roots.iter().all(|r|matches!(r.state,LoadState::Loading)));assert!(status.roots.iter().all(|r|r.reason.contains("暂未知")));
   if status.roots.iter().any(|r|r.reason.contains("此源已打开")){break}
   assert!(Instant::now()<first_ready_deadline,"first source did not become Live while second remained blocked");
   thread::sleep(Duration::from_millis(5));
  }
  release.store(true,Ordering::Release);let end=Instant::now()+Duration::from_secs(40);loop{let(tx,rx)=mpsc::sync_channel(1);c.manage_index(92,Action::Inspect,tx).unwrap();let status=rx.recv_timeout(Duration::from_secs(10)).unwrap().result.unwrap();if !c.opening()&&status.roots.iter().all(|r|r.entries==1){break}assert!(Instant::now()<end);thread::sleep(Duration::from_millis(10));}c.shutdown(Duration::from_secs(35)).unwrap();
 }
 #[test]fn opening_task_panic_settles_as_failed_source_and_releases_catalog(){
  let(config,_)=setup();let hook:Arc<dyn Fn()+Send+Sync>=Arc::new(||panic!("controlled per-source open panic"));let c=Client::start_internal(config.clone(),None,Some(hook)).unwrap();let end=Instant::now()+Duration::from_secs(5);while c.opening(){assert!(Instant::now()<end);thread::sleep(Duration::from_millis(2));}
  assert_eq!(c.startup_state(),StartupState::Ready);let(tx,rx)=mpsc::sync_channel(1);c.manage_index(93,Action::Inspect,tx).unwrap();let s=rx.recv_timeout(Duration::from_secs(2)).unwrap().result.unwrap();assert!(matches!(s.roots[0].state,LoadState::Failed(_)));assert!(!s.roots[0].work_pending);c.shutdown(Duration::from_secs(5)).unwrap();
  let next=Client::start(config).unwrap();let(tx,rx)=mpsc::sync_channel(1);next.manage_index(94,Action::Inspect,tx).unwrap();assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap().result.is_ok());next.shutdown(Duration::from_secs(35)).unwrap();
 }

}

#[cfg(test)]mod startup_search_wait_tests{
 use super::*;
 fn search(session:u64,generation:u64)->(WaitingSearch,Receiver<DirectoryUpdate>){let(tx,rx)=mpsc::sync_channel(4);let ticket=Ticket{session,lane:Lane::Query,generation};(WaitingSearch{notice:0,command:Command::Search{ticket,path:PathBuf::new(),expected:None,scope:Scope::Global,options:ViewOptions::default(),query_generation:generation,cancel:Cancel::default(),reply:tx}},rx)}
 #[test]fn startup_notice_is_loading_not_empty_or_failure(){let(mut w,rx)=search(1,1);w.flush_notice();let events=rx.try_iter().collect::<Vec<_>>();assert_eq!(events.len(),2);assert!(events.iter().any(|e|matches!(e,DirectoryUpdate::View(v)if matches!(v.state,LoadState::Loading))));assert!(!events.iter().any(|e|matches!(e,DirectoryUpdate::Error{..})));w.flush_notice();assert!(rx.try_recv().is_err());}
 #[test]fn waiting_options_only_accept_exact_ticket(){let(mut w,_)=search(1,1);let mut options=ViewOptions::default();options.query_offset=200;w.update(&DirectoryCommand::Options{ticket:Ticket{session:1,lane:Lane::Query,generation:2},options:options.clone(),query_generation:9});assert!(matches!(&w.command,Command::Search{query_generation:1,..}));w.update(&DirectoryCommand::Options{ticket:Ticket{session:1,lane:Lane::Query,generation:1},options,query_generation:9});assert!(matches!(&w.command,Command::Search{query_generation:9,options,..}if options.query_offset==200));}
}

#[cfg(test)]mod external_startup_tests{
 use super::*;
 #[test]fn external_facade_never_opens_catalog_and_rejects_scan_commands(){
  let client=Client::start_external_search_only().unwrap();assert!(!client.opening());
  assert!(client.send(Command::Register(PathBuf::from(r"C:\"))).unwrap_err().contains("旧索引"));
  let(tx,rx)=mpsc::sync_channel(1);assert!(client.manage_index(1,Action::Inspect,tx).is_err());assert!(rx.try_recv().is_err());
  client.shutdown(Duration::from_secs(2)).unwrap();assert_eq!(client.startup_state(),StartupState::Closed);
 }
}
