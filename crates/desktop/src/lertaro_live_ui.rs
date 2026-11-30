//! Normal settings control surface. An application-owned driver must be installed
//! with an explicitly selected/fresh-verified source plan. No hidden launcher here.
#[path="live_output_preference.rs"]pub(crate) mod output_preference;
use std::sync::{Arc,Mutex,OnceLock,mpsc::{self,SyncSender},atomic::{AtomicBool,Ordering}};
use crate::lertaro_approved_launcher::ApprovalBatch;
#[derive(Clone,Copy,Debug,PartialEq,Eq,serde::Serialize,serde::Deserialize)]pub(crate) enum Action{EnableLive,Build,Cancel,Stop,ParentExit}
#[derive(Clone,Debug,Default,PartialEq,Eq,serde::Serialize,serde::Deserialize)]pub(crate) struct Telemetry{
 /// Historical presentation only after a failed control read; never operation authority.
 pub stale:bool,
 pub operation_elapsed_ms:Option<u64>,pub scan_heartbeat_age_ms:Option<u64>,pub telemetry_scope:Option<String>,
 pub sync_progress_percent:Option<u64>,pub sync_idle_ms:Option<u64>,
 pub indexed_files:Option<u64>,pub indexed_directories:Option<u64>,
 pub scanned_files:Option<u64>,pub scanned_directories:Option<u64>,
 /// Initial loaded base plus delta, not total retained storage or current disk usage.
 pub published_snapshot_bytes:Option<u64>,pub loaded_index_bytes:Option<u64>,pub managed_memory_budget_bytes:Option<u64>,pub peak_managed_heap_sample_bytes:Option<u64>,pub last_post_gc_heap_bytes:Option<u64>,
}
#[derive(Clone,Debug,PartialEq,Eq,serde::Serialize,serde::Deserialize)]pub(crate) struct Snapshot{pub telemetry:Telemetry,pub label:String,pub can_start:bool,pub can_build:bool,pub can_cancel:bool,pub can_stop:bool}
impl Default for Snapshot{fn default()->Self{Self{telemetry:Telemetry::default(),label:"实时后台尚未配置，未请求系统授权".into(),can_start:false,can_build:false,can_cancel:false,can_stop:false}}}
pub(crate) const CONTROL_READ_FAILED:&str="实时控制连接失败";
fn refreshed_snapshot(previous:&Snapshot,result:Result<Snapshot,String>,closed:bool)->Snapshot{result.unwrap_or_else(|error|failed_snapshot(previous,&error,closed))}
// Previous belongs to this immutable Runtime/source/driver only. Successful responses
// always replace it completely, including explicit missing/restricted telemetry.
fn failed_snapshot(previous:&Snapshot,error:&str,closed:bool)->Snapshot{
 let mut telemetry=if error==CONTROL_READ_FAILED&&!closed{previous.telemetry.clone()}else{Telemetry::default()};
 if error==CONTROL_READ_FAILED&&!closed{telemetry.stale=true;}
 Snapshot{telemetry,label:crate::lertaro_live_driver::failure_notice::control_error_diagnostic(error),can_start:false,can_build:false,can_cancel:false,can_stop:!closed}
}
/// All methods execute off the GPUI thread. Driver must use separate bounded
/// control/query lanes and return promptly; action acceptance is not Ready.
pub(crate) trait Driver:Send+'static{fn preference_key(&self)->Option<(u8,String)>{None}fn action(&mut self,a:Action)->Result<Snapshot,String>;
 fn action_in_batch(&mut self, a:Action, batch:Option<Arc<ApprovalBatch>>)->Result<Snapshot,String>{
     if batch.is_some(){return Err("此索引控制器不支持批量授权".into())}
     self.action(a)
 }
 fn poll(&mut self)->Result<Snapshot,String>;fn actually_closed(&self)->bool;fn startup_complete(&self)->bool{self.actually_closed()}
 fn resume_established(&self) -> bool { false }fn released_failed_start(&self)->bool{false}fn take_stopped(&mut self)->Option<crate::lertaro_startup::stop_handoff::Receipt>{None}fn interrupt_handle(&self)->Arc<AtomicBool>;}
struct Runtime{preference_key:Option<(u8,String)>,retry_closed:Arc<AtomicBool>,startup_stage:Arc<std::sync::atomic::AtomicU8>,root:Option<fm_contracts::LocatedFile>,source_id:String,command_gate:Arc<Mutex<()>>,exiting:Arc<AtomicBool>,interrupt:Arc<AtomicBool>,epoch:Arc<std::sync::atomic::AtomicU64>,tx:SyncSender<(Action,u64,Option<Arc<ApprovalBatch>>)>,state:Arc<Mutex<Snapshot>>,changed:Arc<AtomicBool>,closed:Mutex<mpsc::Receiver<()>>}
static RUNTIMES:OnceLock<Mutex<Vec<Arc<Runtime>>>>=OnceLock::new();
static HANDOFF_CHANGED:AtomicBool=AtomicBool::new(false);
static ESTABLISHED: Mutex<Vec<(u8, String)>> = Mutex::new(Vec::new());

pub(crate) fn take_established_intents() -> Vec<(u8, String)> {
    ESTABLISHED.lock().map(|mut keys| std::mem::take(&mut *keys)).unwrap_or_default()
}
pub(crate) fn discard_established_intent(key: &(u8, String)) {
    if let Ok(mut keys) = ESTABLISHED.lock() { keys.retain(|candidate| candidate != key); }
}
static INSTALL_GATE:Mutex<()>=Mutex::new(());static SHUTTING_DOWN:AtomicBool=AtomicBool::new(false);
fn registry()->&'static Mutex<Vec<Arc<Runtime>>>{RUNTIMES.get_or_init(||Mutex::new(Vec::new()))}
pub(super) fn roots() -> Vec<std::path::PathBuf> {
    registry().lock().map(|runtimes| runtimes.iter().filter_map(|runtime| runtime.root.as_ref().map(|root| root.path.clone())).collect()).unwrap_or_default()
}
fn same_root(a:&std::path::Path,b:&std::path::Path)->bool{a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())}
fn owner(root:&std::path::Path)->Option<Arc<Runtime>>{registry().lock().ok()?.iter().find(|r|r.root.as_ref().is_some_and(|r|same_root(&r.path,root))).cloned()}
fn sole()->Option<Arc<Runtime>>{let all=registry().lock().ok()?;(all.len()==1).then(||all[0].clone())}
pub(crate) fn install_for(root:fm_contracts::LocatedFile,source_id:String,driver:impl Driver,initial:Snapshot)->Result<(),String>{
 if source_id.is_empty(){return Err("缺少已验证的来源标识".into())}install_owned(Some(root),source_id,driver,initial)
}
#[cfg(test)]pub(crate) fn install(driver:impl Driver,initial:Snapshot)->Result<(),String>{install_owned(None,"test-single-owner".into(),driver,initial)}
fn install_owned(root:Option<fm_contracts::LocatedFile>,source_id:String,driver:impl Driver,initial:Snapshot)->Result<(),String>{
 let _gate=INSTALL_GATE.lock().map_err(|_|"实时控制器安装状态不可用")?;
 if SHUTTING_DOWN.load(Ordering::Acquire){return Err("应用正在退出".into())}
 let mut all=registry().lock().map_err(|_|"实时控制器登记状态不可用")?;
 if all.len()>=26 || all.iter().any(|r|r.source_id==source_id || match (&r.root,&root){(Some(a),Some(b))=>same_root(&a.path,&b.path)||a.id==b.id,(None,None)=>true,_=>false}){return Err("此磁盘已有实时控制器，未替换来源".into())}
 let(tx,rx)=mpsc::sync_channel::<(Action,u64,Option<Arc<ApprovalBatch>>)>(16);let(done,closed)=mpsc::sync_channel(1);
 let state=Arc::new(Mutex::new(initial));let changed=Arc::new(AtomicBool::new(true));let interrupt=driver.interrupt_handle();let exiting=Arc::new(AtomicBool::new(false));let epoch=Arc::new(std::sync::atomic::AtomicU64::new(0));
 let startup_stage=Arc::new(std::sync::atomic::AtomicU8::new(0));let worker_stage=startup_stage.clone();
 let command_gate=Arc::new(Mutex::new(()));
 let retry_closed=Arc::new(AtomicBool::new(false));let retry_worker=retry_closed.clone();let runtime=Arc::new(Runtime{preference_key:driver.preference_key(),retry_closed,startup_stage,root,source_id,command_gate:command_gate.clone(),exiting:exiting.clone(),interrupt:interrupt.clone(),epoch:epoch.clone(),tx,state:state.clone(),changed:changed.clone(),closed:Mutex::new(closed)});
 let weak=Arc::downgrade(&runtime);std::thread::Builder::new().name("fm-live-control".into()).spawn(move||{let mut driver=driver;let mut exit_sent=false;let mut remembered=false;let mut handoff_error:Option<String>=None;loop{
  let result=if exiting.load(Ordering::Acquire)&&!exit_sent{exit_sent=true;driver.action(Action::ParentExit)}else{
   match rx.recv_timeout(std::time::Duration::from_millis(250)){
    Ok((a,accepted_epoch,batch))=>{if matches!(a,Action::EnableLive|Action::Build){
     let Ok(_gate)=command_gate.lock()else{break};
     if accepted_epoch!=epoch.load(Ordering::Acquire)||exiting.load(Ordering::Acquire){worker_stage.store(if driver.startup_complete(){3}else{2},Ordering::Release);continue;}
     interrupt.store(false,Ordering::Release);worker_stage.store(2,Ordering::Release);drop(_gate);
     // The real driver rechecks interrupt before launch and keeps ownership of
     // any in-flight approval/child until confirmed close. Never hold the UI
     // command gate through filesystem validation or an approval request.
     driver.action_in_batch(a,batch)
    }else{driver.action(a)}},
    Err(mpsc::RecvTimeoutError::Timeout)=>driver.poll(),Err(mpsc::RecvTimeoutError::Disconnected)=>{exiting.store(true,Ordering::Release);continue;}
   }
  };
     if !remembered && driver.resume_established() {
       if let Some(key) = driver.preference_key() {
           if let Ok(mut keys) = ESTABLISHED.lock() { keys.push(key); }
       }
       remembered = true;
   }
   retry_worker.store(driver.released_failed_start(),Ordering::Release);
  if driver.startup_complete(){let _=worker_stage.compare_exchange(2,3,Ordering::AcqRel,Ordering::Acquire);}
  if let Err(error)=&result{let label=crate::lertaro_live_driver::failure_notice::control_error_diagnostic(error);if state.lock().ok().is_none_or(|s|s.label!=label){crate::record(serde_json::json!({"event":"live_control_diagnostic","diagnostic":label}));}}
  let previous=state.lock().ok().map(|s|s.clone()).unwrap_or_default();
  if let Some(stopped)=driver.take_stopped(){if driver.actually_closed()&&!exit_sent&&!exiting.load(Ordering::Acquire)&&!SHUTTING_DOWN.load(Ordering::Acquire){
   let mut loading=Snapshot::default();loading.label="正在验证可搜索快照".into();if let Ok(mut v)=state.lock(){*v=loading;changed.store(true,Ordering::Release);}
   let attempt=(||->Result<(),String>{
    let g=crate::lertaro_startup::stop_handoff::prepare(&stopped)?;
    let _install=INSTALL_GATE.lock().map_err(|_|"控制器登记不可用")?;if SHUTTING_DOWN.load(Ordering::Acquire)||exiting.load(Ordering::Acquire){return Err("应用正在退出".into())}
    let mine=weak.upgrade().ok_or("本次控制器已取消")?;
    let owned=registry().lock().map_err(|_|"控制器状态不可用")?.iter().any(|r|Arc::ptr_eq(r,&mine));if !owned||mine.root.as_ref()!=Some(&stopped.root)||mine.source_id!=stopped.source_id{return Err("本次静态查询接管未得到确认".into())}
    crate::lertaro_startup::stop_handoff::commit(&stopped,g)?;
    registry().lock().unwrap_or_else(|e|e.into_inner()).retain(|r|!Arc::ptr_eq(r,&mine));HANDOFF_CHANGED.store(true,Ordering::Release);Ok(())
   })();
   if attempt.is_ok(){crate::record(serde_json::json!({"event":"stopped_snapshot_handoff","outcome":"ready"}));let _=done.send(());break;}
   if let Err(e)=attempt{handoff_error=Some(format!("实时更新已停止；静态查询接管失败：{e}"));crate::record(serde_json::json!({"event":"stopped_snapshot_handoff","outcome":"unavailable"}));}
  }}
  let mut next=refreshed_snapshot(&previous,result,driver.actually_closed());if let Some(e)=&handoff_error{next.label=e.clone();}
  if let Ok(mut old)=state.lock(){if *old!=next{*old=next;changed.store(true,Ordering::Release);}}
  if exit_sent&&driver.actually_closed(){let _=done.send(());break;}
 }}).map_err(|e|e.to_string())?;
 all.push(runtime);Ok(())
}
fn read_snapshot(r:&Runtime)->Snapshot{r.state.lock().ok().map(|s|s.clone()).unwrap_or_default()}
pub(crate) fn snapshot_for(root:&std::path::Path)->Snapshot{
    if crate::search_process::manager() { return crate::search_process_index::drive(root).live; }
owner(root).map(|r|read_snapshot(&r)).unwrap_or_default()}
pub(crate) fn snapshot()->Snapshot{sole().map(|r|read_snapshot(&r)).unwrap_or_default()}
pub(crate) fn owner_matches(root:&fm_contracts::LocatedFile)->bool{owner(&root.path).is_some_and(|r|r.root.as_ref()==Some(root))}
pub(crate) fn startup_complete_for(root:&std::path::Path)->bool{owner(root).is_some_and(|r|r.startup_stage.load(Ordering::Acquire)==3)}
/// Repreparation can retire only a fully closed, identity-bound controller.
pub(crate) fn retry_closed_for(root:&std::path::Path)->bool{
    if crate::search_process::manager() { return crate::search_process_index::drive(root).retry_closed; }
owner(root).is_some_and(|r|r.retry_closed.load(Ordering::Acquire))}
pub(crate) fn retire_failed_for_rebuild(expected:&fm_contracts::LocatedFile,source_id:&str)->Result<(),String>{
 let _install=INSTALL_GATE.lock().map_err(|_|"控制器登记不可用")?;
 if SHUTTING_DOWN.load(Ordering::Acquire){return Err("应用正在退出".into())}
 let Some(r)=owner(&expected.path)else{return Ok(())};
 if r.root.as_ref()!=Some(expected)||r.source_id!=source_id||!r.retry_closed.load(Ordering::Acquire){return Err("已有任务尚未确认退出，未重新建立".into())}
 {let _gate=r.command_gate.lock().map_err(|_|"控制器不可用")?;r.exiting.store(true,Ordering::Release);r.interrupt.store(true,Ordering::Release);}
 // Only the app's inert control worker is retired. No live child is signalled or killed.
 let receipt=r.closed.lock().map_err(|_|"控制器退出回执不可用")?;
 match receipt.recv_timeout(std::time::Duration::from_secs(3)){Ok(())=>{},_=>return Err("控制器退出未确认，未重新建立".into())}drop(receipt);
 registry().lock().map_err(|_|"控制器登记不可用")?.retain(|x|!Arc::ptr_eq(x,&r));Ok(())
}
pub(crate) fn owner_intent_key(root:&std::path::Path)->Option<(u8,String)>{let r=owner(root)?;if r.exiting.load(Ordering::Acquire){None}else{r.preference_key.clone()}}
pub(crate) fn installed_for(root:&std::path::Path)->bool{
    if crate::search_process::manager() { return crate::search_process_index::drive(root).installed; }
owner(root).is_some()}
pub(crate) fn installed()->bool{
    if crate::search_process::manager() { return crate::search_process_index::observe(|view| view.drives.values().any(|drive| drive.installed)); }
registry().lock().map(|r|!r.is_empty()).unwrap_or(false)}
pub(crate) fn take_changed()->bool{
    if crate::search_process::manager() { return crate::search_process_index::changed(); }
crate::lertaro_approved_launcher::index_access::take_changed()|HANDOFF_CHANGED.swap(false,Ordering::AcqRel)|registry().lock().map(|all|all.iter().fold(false,|changed,r|r.changed.swap(false,Ordering::AcqRel)||changed)).unwrap_or(false)}
pub(crate) fn submit_for(root:&std::path::Path,a:Action)->Result<(),String>{submit_for_in_batch(root,a,None)}
pub(crate) fn submit_for_in_batch(root:&std::path::Path,a:Action,batch:Option<Arc<ApprovalBatch>>)->Result<(),String>{
 submit_owned(owner(root).ok_or("所选磁盘尚无已验证的控制器")?,a,batch)
}
pub(crate) fn submit(a:Action)->Result<(),String>{submit_owned(sole().ok_or("请先选择要操作的磁盘")?,a,None)}
fn submit_owned(r:Arc<Runtime>,a:Action,batch:Option<Arc<ApprovalBatch>>)->Result<(),String>{
 let _gate=r.command_gate.lock().map_err(|_|"实时控制状态不可用")?;
 if (r.exiting.load(Ordering::Acquire)||SHUTTING_DOWN.load(Ordering::Acquire))&&a!=Action::ParentExit{return Err("应用正在退出".into())}
 let s=read_snapshot(&r);let allowed=match a{Action::EnableLive=>s.can_start,Action::Build=>s.can_build,Action::Cancel|Action::Stop|Action::ParentExit=>true};
 if !allowed{return Err("此磁盘当前无法执行该操作".into())}
 if matches!(a,Action::Cancel|Action::Stop|Action::ParentExit){r.epoch.fetch_add(1,Ordering::AcqRel);r.interrupt.store(true,Ordering::Release);}
 if a==Action::ParentExit{r.exiting.store(true,Ordering::Release);return Ok(())}
 let epoch=r.epoch.load(Ordering::Acquire);
 let mut snapshot=r.state.lock().map_err(|_|"此盘状态不可用")?;
 let previous=snapshot.clone();let previous_stage=r.startup_stage.load(Ordering::Acquire);
 if matches!(a,Action::Build|Action::EnableLive){r.startup_stage.store(1,Ordering::Release);snapshot.can_start=false;snapshot.can_build=false;snapshot.can_cancel=true;snapshot.label="已提交此盘索引请求，等待后台确认".into();}
 match r.tx.try_send((a,epoch,batch)){Ok(())=>{r.changed.store(true,Ordering::Release);Ok(())},Err(_)=>{*snapshot=previous;r.startup_stage.store(previous_stage,Ordering::Release);Err("此磁盘控制队列繁忙，操作未提交".into())}}
}
pub(crate) fn shutdown(timeout:std::time::Duration)->Result<(),String>{
 let all={let _gate=INSTALL_GATE.lock().map_err(|_|"实时控制器退出状态不可用")?;SHUTTING_DOWN.store(true,Ordering::Release);registry().lock().map_err(|_|"实时控制器登记状态不可用")?.clone()};
 // Signal every owner before waiting. No registry/command gate is held while a
 // worker drains or publishes; a slow drive cannot prevent sibling shutdown.
 for r in &all{let _gate=r.command_gate.lock().map_err(|_|"此磁盘关闭状态不可用")?;r.epoch.fetch_add(1,Ordering::AcqRel);r.exiting.store(true,Ordering::Release);r.interrupt.store(true,Ordering::Release);}
 let deadline=std::time::Instant::now()+timeout;let mut failed=false;
 for r in &all{let remaining=deadline.saturating_duration_since(std::time::Instant::now());failed|=r.closed.lock().map_err(|_|"此磁盘关闭回执不可用")?.recv_timeout(remaining).is_err();}
 if failed{Err("部分磁盘后台尚未确认实际退出".into())}else{Ok(())}
}

#[cfg(test)]mod late_install_tests{use super::*;
 struct Never;impl Driver for Never{fn action(&mut self,_:Action)->Result<Snapshot,String>{panic!("late driver must not run")}fn poll(&mut self)->Result<Snapshot,String>{panic!("late driver must not poll")}fn actually_closed(&self)->bool{true}fn interrupt_handle(&self)->Arc<AtomicBool>{Default::default()}}
 #[test]fn shutdown_before_install_blocks_late_worker_without_runtime(){shutdown(std::time::Duration::from_millis(1)).unwrap();assert!(install(Never,Snapshot::default()).is_err());assert!(!installed());}
}

/// Linearizes a small already-flushed pointer rename against accepted UI Cancel,
/// Stop and ParentExit. Heavy IO is completed before taking this admission gate.
pub(crate) fn commit_source_choice_for(source_id:&str,f:impl FnOnce()->Result<(),String>)->Result<(),String>{let r=registry().lock().map_err(|_|"来源登记状态不可用")?.iter().find(|r|r.source_id==source_id).cloned().ok_or("缺少已验证的来源控制器")?;commit_owned(r,f)}
pub(crate) fn commit_source_choice(f:impl FnOnce()->Result<(),String>)->Result<(),String>{commit_owned(sole().ok_or("需要明确指定来源控制器")?,f)}
fn commit_owned(r:Arc<Runtime>,f:impl FnOnce()->Result<(),String>)->Result<(),String>{let _gate=r.command_gate.lock().map_err(|_|"来源提交状态不可用")?;if r.exiting.load(Ordering::Acquire)||r.interrupt.load(Ordering::Acquire)||SHUTTING_DOWN.load(Ordering::Acquire){return Err("来源已停止，未提交迟到的恢复记录".into())}f()}

#[cfg(test)]mod publication_shutdown_tests{use super::*;
 struct CommitAtExit{signal:Arc<AtomicBool>,closed:bool}
 impl Driver for CommitAtExit{fn action(&mut self,a:Action)->Result<Snapshot,String>{if a==Action::ParentExit{assert!(commit_source_choice(||panic!("commit after exit must be refused")).is_err());self.closed=true;}Ok(Snapshot::default())}fn poll(&mut self)->Result<Snapshot,String>{Ok(Snapshot::default())}fn actually_closed(&self)->bool{self.closed}fn interrupt_handle(&self)->Arc<AtomicBool>{self.signal.clone()}}
 #[test]fn shutdown_releases_commit_gate_before_waiting_for_worker(){install(CommitAtExit{signal:Default::default(),closed:false},Snapshot::default()).unwrap();shutdown(std::time::Duration::from_secs(1)).unwrap();}
}

/// Source preparation alone does not establish a searchable snapshot.
pub(crate) fn prepared_source_label()->&'static str{"来源已准备；实时索引尚未启动"}
#[cfg(test)]mod readiness_copy_tests{use super::*;
#[test]fn unconfigured_does_not_claim_search_ready(){let s=Snapshot::default();assert!(!s.label.contains("可搜索"));assert!(!s.can_start&&!s.can_build&&!s.can_cancel&&!s.can_stop);}
#[test]fn prepared_does_not_claim_snapshot_exists(){assert_eq!(prepared_source_label(),"来源已准备；实时索引尚未启动");assert!(!prepared_source_label().contains("快照"));assert!(!prepared_source_label().contains("可搜索"));}
}

#[cfg(test)]mod multi_owner_tests {
 use super::*;
 struct Fake{signal:Arc<AtomicBool>,closed:bool,actions:Arc<Mutex<Vec<Action>>>}
 impl Driver for Fake {
  fn action(&mut self,a:Action)->Result<Snapshot,String>{self.actions.lock().unwrap().push(a);if a==Action::ParentExit{self.closed=true;}Ok(Snapshot{can_build:true,can_start:true,..Snapshot::default()})}
  fn poll(&mut self)->Result<Snapshot,String>{Ok(Snapshot{can_build:true,can_start:true,..Snapshot::default()})}
  fn actually_closed(&self)->bool{self.closed}fn interrupt_handle(&self)->Arc<AtomicBool>{self.signal.clone()}
 }
 #[test]fn independent_owners_scope_cancel_publication_and_shutdown_all(){
  let a=fm_contracts::LocatedFile{id:fm_contracts::FileId{volume:1,object:5},path:"C:/".into()};
  let b=fm_contracts::LocatedFile{id:fm_contracts::FileId{volume:2,object:5},path:"D:/".into()};
  let sa=Arc::new(AtomicBool::new(false));let sb=Arc::new(AtomicBool::new(false));
  let aa=Arc::new(Mutex::new(Vec::new()));let ab=Arc::new(Mutex::new(Vec::new()));
  let initial=Snapshot{can_build:true,can_start:true,..Snapshot::default()};
  install_for(a.clone(),"a".into(),Fake{signal:sa.clone(),closed:false,actions:aa.clone()},initial.clone()).unwrap();
  install_for(b.clone(),"b".into(),Fake{signal:sb.clone(),closed:false,actions:ab.clone()},initial).unwrap();
  assert!(submit(Action::Build).is_err(),"ambiguous legacy action must not select first drive");
  submit_for(&a.path,Action::Cancel).unwrap();assert!(sa.load(Ordering::Acquire));assert!(!sb.load(Ordering::Acquire));
  assert!(commit_source_choice_for("a",||panic!("cancelled source cannot commit")).is_err());
  assert!(commit_source_choice_for("b",||Ok(())).is_ok());
  shutdown(std::time::Duration::from_secs(2)).unwrap();
  assert!(aa.lock().unwrap().contains(&Action::ParentExit));assert!(ab.lock().unwrap().contains(&Action::ParentExit));
 }
}

#[cfg(test)]mod queue_cancel_tests {
 use super::*;
 #[test]fn rejected_start_never_clears_cancel_or_reenables_publication(){
  let(tx,_rx)=mpsc::sync_channel(1);tx.try_send((Action::Cancel,1,None)).unwrap();let(_done,closed)=mpsc::channel();
  let signal=Arc::new(AtomicBool::new(true));let r=Arc::new(Runtime{preference_key:None,retry_closed:Default::default(),startup_stage:Default::default(),root:None,source_id:"local-only".into(),command_gate:Arc::new(Mutex::new(())),exiting:Arc::new(AtomicBool::new(false)),interrupt:signal.clone(),epoch:Arc::new(std::sync::atomic::AtomicU64::new(1)),tx,state:Arc::new(Mutex::new(Snapshot{can_build:true,..Snapshot::default()})),changed:Arc::new(AtomicBool::new(false)),closed:Mutex::new(closed)});
  assert!(submit_owned(r.clone(),Action::Build,None).is_err());assert!(signal.load(Ordering::Acquire));assert!(commit_owned(r,||panic!("cancel must stay sticky")).is_err());
 }
}

#[cfg(test)]mod queued_start_tests {
 use super::*;
 struct BlockFirstPoll{signal:Arc<AtomicBool>,entered:Option<mpsc::Sender<()>>,release:Option<mpsc::Receiver<()>>,actions:mpsc::Sender<Action>,closed:bool}
 impl Driver for BlockFirstPoll{
  fn action(&mut self,a:Action)->Result<Snapshot,String>{self.actions.send(a).unwrap();if a==Action::ParentExit{self.closed=true;}Ok(Snapshot::default())}
  fn poll(&mut self)->Result<Snapshot,String>{if let Some(tx)=self.entered.take(){tx.send(()).unwrap();self.release.take().unwrap().recv_timeout(std::time::Duration::from_secs(3)).unwrap();}Ok(Snapshot{can_build:true,..Snapshot::default()})}
  fn actually_closed(&self)->bool{self.closed}fn interrupt_handle(&self)->Arc<AtomicBool>{self.signal.clone()}
 }
 #[test]fn accepted_cancel_skips_already_queued_start_before_driver_invocation(){
  let(tx_enter,rx_enter)=mpsc::channel();let(tx_release,rx_release)=mpsc::channel();let(tx_action,rx_action)=mpsc::channel();
  let root=fm_contracts::LocatedFile{id:fm_contracts::FileId{volume:77,object:5},path:"Q:/".into()};
  install_for(root.clone(),"queued-test".into(),BlockFirstPoll{signal:Default::default(),entered:Some(tx_enter),release:Some(rx_release),actions:tx_action,closed:false},Snapshot{can_build:true,..Snapshot::default()}).unwrap();
  rx_enter.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
  submit_for(&root.path,Action::Build).unwrap();submit_for(&root.path,Action::Cancel).unwrap();tx_release.send(()).unwrap();
  assert_eq!(rx_action.recv_timeout(std::time::Duration::from_secs(2)).unwrap(),Action::Cancel);
  shutdown(std::time::Duration::from_secs(2)).unwrap();
  assert_eq!(rx_action.recv_timeout(std::time::Duration::from_secs(1)).unwrap(),Action::ParentExit);
  assert!(rx_action.try_recv().is_err());
 }
}

#[cfg(test)]mod startup_slot_tests{
 use super::*;use std::time::{Duration,Instant};
 struct Mock{signal:Arc<AtomicBool>,ready:Arc<AtomicBool>,entered:Option<mpsc::Sender<()>>,release:Option<mpsc::Receiver<()>>,actions:mpsc::Sender<Action>,closed:bool}
 impl Driver for Mock{
  fn action(&mut self,a:Action)->Result<Snapshot,String>{if a==Action::Build{self.ready.store(false,Ordering::Release);}if a==Action::ParentExit{self.closed=true;}self.actions.send(a).unwrap();Ok(Snapshot::default())}
  fn poll(&mut self)->Result<Snapshot,String>{if let Some(tx)=self.entered.take(){tx.send(()).unwrap();self.release.take().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();}Ok(Snapshot::default())}
  fn actually_closed(&self)->bool{self.closed}fn startup_complete(&self)->bool{self.closed||self.ready.load(Ordering::Acquire)}fn interrupt_handle(&self)->Arc<AtomicBool>{self.signal.clone()}
 }
 #[test]fn accepted_start_holds_slot_across_stale_poll_until_acknowledged_ready(){
  let root=fm_platform_windows::locate(&std::env::temp_dir()).unwrap();let(tx_enter,rx_enter)=mpsc::channel();let(tx_release,rx_release)=mpsc::channel();let(tx_action,rx_action)=mpsc::channel();let ready=Arc::new(AtomicBool::new(true));
  install_for(root.clone(),"batch-slot-owned".into(),Mock{signal:Default::default(),ready:ready.clone(),entered:Some(tx_enter),release:Some(rx_release),actions:tx_action,closed:false},Snapshot{can_build:true,..Snapshot::default()}).unwrap();
  rx_enter.recv_timeout(Duration::from_secs(3)).unwrap();submit_for(&root.path,Action::Build).unwrap();assert!(!startup_complete_for(&root.path));tx_release.send(()).unwrap();assert_eq!(rx_action.recv_timeout(Duration::from_secs(3)).unwrap(),Action::Build);assert!(!startup_complete_for(&root.path));
  ready.store(true,Ordering::Release);let end=Instant::now()+Duration::from_secs(3);while !startup_complete_for(&root.path)&&Instant::now()<end{std::thread::sleep(Duration::from_millis(10));}assert!(startup_complete_for(&root.path));shutdown(Duration::from_secs(3)).unwrap();
 }
}

#[cfg(test)]mod telemetry_refresh_tests{use super::*;
 fn good(n:u64)->Snapshot{Snapshot{telemetry:Telemetry{scanned_files:Some(n),scanned_directories:Some(7),operation_elapsed_ms:Some(1234),scan_heartbeat_age_ms:Some(90),telemetry_scope:Some("ordinary_visible_authorized_counts".into()),..Default::default()},..Default::default()}}
 #[test]fn transient_failure_retains_frozen_historical_values_not_authority(){let a=good(125);let b=failed_snapshot(&a,CONTROL_READ_FAILED,false);assert!(b.telemetry.stale);assert_eq!(b.telemetry.scanned_files,Some(125));assert_eq!(b.telemetry.operation_elapsed_ms,Some(1234));assert!(!b.can_start&&!b.can_build&&!b.can_cancel);assert_eq!(failed_snapshot(&b,CONTROL_READ_FAILED,false).telemetry,b.telemetry);}
 #[test]fn successful_missing_or_restricted_response_is_not_backfilled(){let old=failed_snapshot(&good(99),CONTROL_READ_FAILED,false);assert!(old.telemetry.stale);let mut current=Snapshot::default();current.telemetry.telemetry_scope=Some("ordinary_visible_unaggregated".into());let current=refreshed_snapshot(&old,Ok(current),false);assert_eq!(current.telemetry.scanned_files,None);assert!(!current.telemetry.stale);assert_eq!(failed_snapshot(&current,CONTROL_READ_FAILED,false).telemetry.scanned_files,None);}
 #[test]fn identity_rejection_and_closed_clear_history(){for e in ["实时状态身份失效","实时控制请求被拒绝","实时状态格式错误"]{assert_eq!(failed_snapshot(&good(99),e,false).telemetry,Telemetry::default());}assert_eq!(failed_snapshot(&good(99),CONTROL_READ_FAILED,true).telemetry,Telemetry::default());}
 #[test]fn another_runtime_has_no_history_and_success_recovers(){let a=failed_snapshot(&good(88),CONTROL_READ_FAILED,false);let b=failed_snapshot(&Snapshot::default(),CONTROL_READ_FAILED,false);assert_eq!(b.telemetry.scanned_files,None);let recovered=refreshed_snapshot(&a,Ok(good(101)),false);assert!(!recovered.telemetry.stale);assert_eq!(a.telemetry.scanned_files,Some(88));assert_eq!(recovered.telemetry.scanned_files,Some(101));}
}

#[cfg(test)]mod retry_receipt_tests{use super::*;
 struct Terminal(Arc<AtomicBool>);impl Driver for Terminal{fn action(&mut self,a:Action)->Result<Snapshot,String>{assert_eq!(a,Action::ParentExit);Ok(Snapshot::default())}fn poll(&mut self)->Result<Snapshot,String>{Ok(Snapshot::default())}fn actually_closed(&self)->bool{self.0.load(Ordering::Acquire)}fn released_failed_start(&self)->bool{self.actually_closed()}fn interrupt_handle(&self)->Arc<AtomicBool>{Default::default()}}
 #[test]fn old_controller_cannot_be_replaced_until_failure_exit_receipt_and_exact_identity(){
 let root=fm_contracts::LocatedFile{id:fm_contracts::FileId{volume:34,object:5},path:r"P:\".into()};let closed=Arc::new(AtomicBool::new(false));install_for(root.clone(),"fixture".into(),Terminal(closed.clone()),Snapshot::default()).unwrap();assert!(retire_failed_for_rebuild(&root,"fixture").is_err());assert!(installed_for(&root.path));closed.store(true,Ordering::Release);let wait=std::time::Instant::now();while !retry_closed_for(&root.path){assert!(wait.elapsed()<std::time::Duration::from_secs(3));std::thread::sleep(std::time::Duration::from_millis(20))}assert!(retire_failed_for_rebuild(&root,"other-source").is_err());let mut wrong=root.clone();wrong.id.volume+=1;assert!(retire_failed_for_rebuild(&wrong,"fixture").is_err());assert!(installed_for(&root.path));retire_failed_for_rebuild(&root,"fixture").unwrap();assert!(!installed_for(&root.path));
 }
}
