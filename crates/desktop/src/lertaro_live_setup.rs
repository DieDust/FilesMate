//! Explicit ordinary source preparation. Lifetime is the application, not a tab.
#[path="compound_source_selection.rs"]mod compound_source_selection;
#[path="live_source_selection_policy.rs"]mod source_selection_policy;
#[path="live_drive_choices.rs"]pub(crate) mod drive_choices;
#[path="live_batch_queue.rs"]mod batch_queue;
#[path="selected_output_identity.rs"]mod selected_output_identity;
use selected_output_identity::SelectedOutput;
use crate::lertaro_approved_launcher::ApprovalBatch;
#[path="index_output_container.rs"]mod index_output_container;
#[path="output_volume_lease.rs"]mod output_volume_lease;
static START_QUEUE:OnceLock<Mutex<batch_queue::Queue>>=OnceLock::new();
fn start_queue()->&'static Mutex<batch_queue::Queue>{START_QUEUE.get_or_init(||Mutex::new(batch_queue::Queue::default()))}
use std::{path::PathBuf,sync::{Arc,Mutex,OnceLock,atomic::{AtomicBool,Ordering},mpsc},time::Duration};
static SELECTED_ROOT:OnceLock<Mutex<Option<PathBuf>>>=OnceLock::new();
pub(crate) fn selected_root()->Option<PathBuf>{SELECTED_ROOT.get().and_then(|r|r.lock().ok().and_then(|v|v.clone()))}
static EXITING:AtomicBool=AtomicBool::new(false);static CHANGED:AtomicBool=AtomicBool::new(false);
struct Preparation{root:PathBuf,queued:AtomicBool,output:Mutex<Option<PathBuf>>,gate:Mutex<()>,active:AtomicBool,cancel:Arc<AtomicBool>,message:Mutex<String>,closed:Mutex<Option<mpsc::Receiver<()>>>}
static PREPARATIONS:OnceLock<Mutex<Vec<Arc<Preparation>>>>=OnceLock::new();
fn preparations()->&'static Mutex<Vec<Arc<Preparation>>>{PREPARATIONS.get_or_init(||Mutex::new(Vec::new()))}
pub(super) fn roots() -> Vec<PathBuf> {
    preparations().lock().map(|items| items.iter().map(|preparation| preparation.root.clone()).collect()).unwrap_or_default()
}
fn same_root(a:&std::path::Path,b:&std::path::Path)->bool{a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())}
fn activate_preparation(p:&Preparation)->Result<(),String>{
 let _gate=p.gate.lock().map_err(|_|"来源准备状态不可用")?;
 if p.active.load(Ordering::Acquire){return Err("此盘正在准备".into())}
 if EXITING.load(Ordering::Acquire){return Err("应用正在退出".into())}
 p.cancel.store(false,Ordering::Release);p.queued.store(false,Ordering::Release);p.active.store(true,Ordering::Release);Ok(())
}
fn preparation(root:&std::path::Path)->Option<Arc<Preparation>>{preparations().lock().ok()?.iter().find(|p|same_root(&p.root,root)).cloned()}
fn note_for(p:&Preparation,s:impl Into<String>){*p.message.lock().unwrap_or_else(|e|e.into_inner())=s.into();CHANGED.store(true,Ordering::Release);}
pub(crate) fn output_path_for(root:&std::path::Path)->Option<PathBuf>{
    if crate::search_process::manager() { return crate::search_process_index::drive(root).output; }
let p=preparation(root)?;let output=p.output.lock().ok()?.clone();output}
pub fn message_for(root:&std::path::Path)->String{
    if crate::search_process::manager() { return crate::search_process_index::drive(root).prepare_message; }
preparation(root).and_then(|p|p.message.lock().ok().map(|m|m.clone())).unwrap_or_default()}
pub fn message()->String{let all=preparations().lock().unwrap_or_else(|e|e.into_inner());if all.len()==1{all[0].message.lock().unwrap_or_else(|e|e.into_inner()).clone()}else{String::new()}}
pub(crate) fn queued_for(root:&std::path::Path)->bool{
    if crate::search_process::manager() { return crate::search_process_index::drive(root).queued; }
preparation(root).is_some_and(|p|p.active.load(Ordering::Acquire)&&p.queued.load(Ordering::Acquire)&&!p.cancel.load(Ordering::Acquire))}
pub fn busy_for(root:&std::path::Path)->bool{
    if crate::search_process::manager() { return crate::search_process_index::drive(root).busy; }
preparation(root).is_some_and(|p|p.active.load(Ordering::Acquire))}
pub fn busy()->bool{
    if crate::search_process::manager() { return crate::search_process_index::observe(|view| view.drives.values().any(|drive| drive.busy)); }
preparations().lock().map(|all|all.iter().any(|p|p.active.load(Ordering::Acquire))).unwrap_or(true)}
pub fn changed()->bool{CHANGED.swap(false,Ordering::AcqRel)||drive_choices::take_changed()}
pub fn payload_available()->bool{!crate::trusted_live_payload::FILES.is_empty()}
pub fn cancel_for(root:&std::path::Path){if let Some(p)=preparation(root){let _gate=p.gate.lock().unwrap_or_else(|e|e.into_inner());p.cancel.store(true,Ordering::Release);let _=crate::lertaro_live_ui::submit_for(root,crate::lertaro_live_ui::Action::Cancel);note_for(&p,"正在取消此盘准备，等待后台实际退出");}}
fn claim_queued(queue:&batch_queue::Queue,id:u64,p:&Preparation)->Result<bool,String>{let _gate=p.gate.lock().map_err(|_|"排队状态不可用")?;if p.cancel.load(Ordering::Acquire)||EXITING.load(Ordering::Acquire){return Err("已取消排队，未启动此磁盘".into())}if !queue.ready(id){return Ok(false)}p.queued.store(false,Ordering::Release);Ok(true)}
fn cancel_queued_preparation(p:&Preparation)->bool{let _gate=p.gate.lock().unwrap_or_else(|e|e.into_inner());if !p.active.load(Ordering::Acquire)||!p.queued.load(Ordering::Acquire)||p.cancel.load(Ordering::Acquire){return false}p.cancel.store(true,Ordering::Release);note_for(p,"已取消排队，未启动此磁盘");true}
/// Atomically cancels only entries that have not claimed their startup slot.
/// Existing preparation, UAC, scanning and observation are NOT stopped here.
pub(crate) fn cancel_queued_for(root:&std::path::Path)->bool{let _queue=start_queue().lock().unwrap_or_else(|e|e.into_inner());preparation(root).is_some_and(|p|cancel_queued_preparation(&p))}
pub(crate) fn cancel_queued_all()->usize{let _queue=start_queue().lock().unwrap_or_else(|e|e.into_inner());let all=preparations().lock().unwrap_or_else(|e|e.into_inner()).clone();all.iter().filter(|p|cancel_queued_preparation(p)).count()}
pub fn cancel(){let all=preparations().lock().map(|all|all.iter().map(|p|p.root.clone()).collect::<Vec<_>>()).unwrap_or_default();for root in all{cancel_for(&root);}}
#[repr(C)]struct Memory{length:u32,load:u32,total_phys:u64,avail_phys:u64,total_page:u64,avail_page:u64,total_virtual:u64,avail_virtual:u64,avail_extended:u64}
#[link(name="kernel32")]unsafe extern "system"{fn GlobalMemoryStatusEx(m:*mut Memory)->i32;}
#[link(name="bcrypt")]unsafe extern "system"{fn BCryptGenRandom(h:*mut std::ffi::c_void,p:*mut u8,n:u32,flags:u32)->i32;}
pub(crate) fn guid()->Result<String,String>{let mut b=[0u8;16];if unsafe{BCryptGenRandom(std::ptr::null_mut(),b.as_mut_ptr(),16,2)}<0{return Err("无法建立新的来源身份".into())}Ok(b.iter().map(|v|format!("{v:02x}")).collect())}
const GIB: u64 = 1 << 30;
fn managed_build_budget(available_physical: u64, available_commit: u64) -> Option<i64> {
    let available = available_physical.min(available_commit);
    // Starts are queued one drive at a time. Leave 2 GiB of headroom for
    // other processes and native allocations before a larger heap is admitted.
    let increased = available.saturating_sub(2 * GIB)
        .min(available.saturating_mul(2) / 3).min(4 * GIB);
    let budget = (available / 4).max(increased).min(4 * GIB);
    (budget >= 16 * 1024 * 1024).then_some(budget as i64)
}
fn budget() -> Result<i64, String> {
    let mut m: Memory = unsafe { std::mem::zeroed() };
    m.length = std::mem::size_of::<Memory>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return Err("无法确认当前可用内存，未开始建库".into());
    }
    managed_build_budget(m.avail_phys, m.avail_page)
        .ok_or_else(|| "当前可用内存不足，未开始建库".into())
}

#[cfg(test)]
mod managed_build_budget_tests {
    use super::*;
    #[test]
    fn uses_both_windows_limits_and_leaves_headroom() {
        assert_eq!(managed_build_budget(6 * GIB, 9 * GIB), Some((4 * GIB) as i64));
        assert_eq!(managed_build_budget(9 * GIB, 6 * GIB), Some((4 * GIB) as i64));
        assert_eq!(managed_build_budget(6 * GIB, GIB), Some((GIB / 4) as i64));
        assert_eq!(managed_build_budget(48 << 20, 6 * GIB), None);
    }
}
/// This first entry deliberately prepares a new source. Selecting a source alone
/// never invokes the elevation launcher; a later explicit Build action is required.
pub fn prepare_new(root:PathBuf,protection:SnapshotProtection)->Result<(),String>{prepare_mode(root,protection,None,None)}
/// Explicit opt-in entry; not selected by ordinary preparation or source polling.
pub(crate) fn prepare_compound(seed:crate::lertaro_startup::VerifiedSeed,protection:SnapshotProtection)->Result<(),String>{crate::lertaro_startup::validate_verified_seed(&seed)?;prepare_mode(seed.root(),protection,Some(seed),None)}
pub(crate) fn build_selected(root:PathBuf,protection:SnapshotProtection)->Result<(),String>{prepare_mode(root,protection,None,Some(crate::lertaro_live_ui::Action::Build))}
pub(crate) fn resume_selected(seed:crate::lertaro_startup::VerifiedSeed,protection:SnapshotProtection)->Result<(),String>{crate::lertaro_startup::validate_verified_seed(&seed)?;prepare_mode(seed.root(),protection,Some(seed),Some(crate::lertaro_live_ui::Action::EnableLive))}

/// Explicit batch admission. Every root is independently identified; queued work
/// never inherits another drive's source, permission, output or cancellation.
pub(crate) fn enqueue_selected(root:PathBuf,protection:SnapshotProtection)->Result<(),String>{enqueue_selected_at(root,protection,None)}
pub(crate) fn default_output_parent()->Result<PathBuf,String>{
 // E is the user's explicitly requested default. Missing E is an error at
 // admission, never a reason to silently write to the system drive.
 let path=std::env::var_os("FM_LERTARO_SOURCE_OUTPUT_ROOT").map(PathBuf::from).unwrap_or_else(||PathBuf::from(r"E:\"));validate_selected_output_path(&path)?;Ok(path)
}
/// An explicitly selected existing parent is identity-bound while queued. Only a
/// new random private child is created; existing indexes and parent ACLs stay intact.
pub(crate) fn enqueue_selected_at(root:PathBuf,protection:SnapshotProtection,output_parent:Option<PathBuf>)->Result<(),String>{
 enqueue_mode(root,protection,output_parent,false,false,None,None)
}
pub(crate) fn enqueue_rebuild_at(root: PathBuf, protection: SnapshotProtection, output_parent: PathBuf,
    batch: Option<Arc<ApprovalBatch>>) -> Result<(), String> {
    enqueue_mode(root, protection, Some(output_parent), true, false, None, batch)
}
pub(crate) fn enqueue_resume_at(root:PathBuf,protection:SnapshotProtection,output_parent:Option<PathBuf>)->Result<(),String>{
 enqueue_mode(root,protection,output_parent,false,true,None,None)
}
pub(crate) fn enqueue_batch_at(root:PathBuf,protection:SnapshotProtection,output_parent:Option<PathBuf>,
                               resume:bool,remembered:Option<String>,batch:Option<Arc<ApprovalBatch>>)->Result<(),String>{
 enqueue_mode(root,protection,output_parent,false,resume,remembered,batch)
}
fn enqueue_mode(root:PathBuf,protection:SnapshotProtection,output_parent:Option<PathBuf>,fresh:bool,resume_only:bool,remembered:Option<String>,batch:Option<Arc<ApprovalBatch>>)->Result<(),String>{
 protection.validate()?;
 if busy_for(&root)||queued_for(&root){return Err("此盘已有任务，未重复加入队列".into())}
 let installed=crate::lertaro_live_ui::installed_for(&root);
 if !fresh&&installed{
    let state=crate::lertaro_live_ui::snapshot_for(&root);
    if !(state.can_start || resume_only && crate::lertaro_live_ui::retry_closed_for(&root))
         && (resume_only || !state.can_build) { return Err("此盘已运行或不能启动，未加入队列".into()) }
 }
 let exact_resume=if resume_only{
    let t=crate::lertaro_startup::active_verified_v1_seed_for(&root).ok_or("原快照已失效，未建立新索引")?;
    if !crate::lertaro_startup::serving_static_for(&root){return Err("普通查询尚未接入此盘快照，未恢复或重建".into())}
    if let Some(id)=remembered.as_deref(){if !crate::lertaro_startup::live_remember_key(&t).is_some_and(|(_,v)|v==id){return Err("磁盘或来源已替换，未恢复或重建".into())}}
    Some(t)
 }else{None};
 if !fresh&&!resume_only&&crate::lertaro_startup::active_verified_v1_seed_for(&root).is_some(){return Err("已有快照：未将建立索引请求改作恢复或重建".into())}
 let rebuild_seed=if fresh{Some(crate::lertaro_startup::active_verified_v1_seed_for(&root).ok_or("此盘没有已验证旧快照，请使用开始索引")?)}else{None};
 if fresh&&crate::lertaro_live_ui::installed_for(&root)&&!crate::lertaro_live_ui::retry_closed_for(&root){return Err("当前计划尚未结束，未重建".into())}
 let path=match output_parent{Some(p)=>p,None=>if crate::lertaro_live_ui::installed_for(&root){output_path_for(&root).and_then(|p|p.parent().map(std::path::Path::to_path_buf)).ok_or("既有计划输出位置尚未核实，未更改位置")?}else{default_output_parent()?}};validate_selected_output_path(&path)?;
 let selected_output=Some(SelectedOutput::capture(&path)?);
 if !fresh&&crate::lertaro_live_ui::installed_for(&root)&&!crate::lertaro_live_ui::retry_closed_for(&root)&&!output_path_for(&root).as_ref().and_then(|p|p.parent()).is_some_and(|p|same_root(p,&path)){return Err("此磁盘已有准备好的计划；新位置不会改动现有索引。请重新打开后为新计划选择位置".into())}
 let text=root.to_string_lossy();if text.len()!=3||!text.as_bytes()[0].is_ascii_alphabetic()||&text[1..]!=":\\"{return Err("请选择明确的盘符根目录".into())}
 let expected=fm_platform_windows::locate(&root).map_err(|_|"无法核实所选磁盘身份，未加入队列")?;
 let(tx,rx)=mpsc::channel();
 let prep={let mut all=preparations().lock().map_err(|_|"准备状态不可用")?;
  if EXITING.load(Ordering::Acquire){return Err("应用正在退出".into())}
  let p=if let Some(p)=all.iter().find(|p|same_root(&p.root,&root)){p.clone()}else{if all.len()>=26{return Err("磁盘准备记录已满".into())}let p=Arc::new(Preparation{queued:AtomicBool::new(false),output:Mutex::new(None),root:root.clone(),gate:Mutex::new(()),active:AtomicBool::new(false),cancel:Arc::new(AtomicBool::new(false)),message:Mutex::new(String::new()),closed:Mutex::new(None)});all.push(p.clone());p};activate_preparation(&p)?;p.queued.store(true,Ordering::Release);*p.closed.lock().unwrap_or_else(|e|e.into_inner())=Some(rx);p
 };
 let id=match start_queue().lock().map_err(|_|"启动队列不可用".to_string()).and_then(|mut q|q.enqueue()){Ok(id)=>id,Err(e)=>{prep.active.store(false,Ordering::Release);return Err(e)}};
 note_for(&prep, if batch.is_some() {
      "已排队：本批共用一次系统授权，逐盘建立或恢复索引"
  } else { "已排队：逐盘建立或恢复索引；轮到此盘时可能需要系统授权" });
 let worker=prep.clone();let spawn=std::thread::Builder::new().name("fm-index-start-queue".into()).spawn(move||{
  let result:Result<String,String>=(||{
   loop{if worker.cancel.load(Ordering::Acquire)||EXITING.load(Ordering::Acquire){return Err("已取消排队，未启动此磁盘".into())}if claim_queued(&*start_queue().lock().map_err(|_|"启动队列不可用")?,id,&worker)?{break}std::thread::sleep(Duration::from_millis(50));}
   if fm_platform_windows::locate(&root).ok().as_ref()!=Some(&expected){return Err("磁盘身份已变化，请重新选择；未启动".into())}
   note_for(&worker,"轮到此磁盘：正在核验并准备索引");
   if let Some(t)=exact_resume.as_ref(){
    if !crate::lertaro_startup::serving_static_for(&root){return Err("普通快照会话已关闭，未恢复或重建".into())}
    crate::lertaro_startup::validate_verified_seed(t)?;
     if crate::lertaro_live_ui::retry_closed_for(&root) {
         crate::lertaro_live_ui::retire_failed_for_rebuild(&expected, &t.record.source_id)?;
     }
   }
   if let Some(ticket)=rebuild_seed.as_ref(){
    crate::lertaro_startup::validate_verified_seed(ticket)?;
    crate::lertaro_live_ui::retire_failed_for_rebuild(&expected,&ticket.record.source_id)?;
     prepare_worker(root.clone(),worker.clone(),protection,None,Some(crate::lertaro_live_ui::Action::Build),Some(&expected),selected_output.as_ref(),Some(ticket),batch.clone())?;
   }else if crate::lertaro_live_ui::installed_for(&root){
    if !crate::lertaro_live_ui::owner_matches(&expected){return Err("磁盘与既有控制器身份不符，未启动".into())}
    let _gate=worker.gate.lock().map_err(|_|"取消状态不可用")?;if worker.cancel.load(Ordering::Acquire)||EXITING.load(Ordering::Acquire){return Err("已取消，未启动索引".into())}
    let state=crate::lertaro_live_ui::snapshot_for(&root);let action=if resume_only&&state.can_start{crate::lertaro_live_ui::Action::EnableLive}else if !resume_only&&state.can_build{if crate::lertaro_startup::active_verified_v1_seed_for(&root).is_some(){return Err("已有保存的索引，请重新打开应用后恢复；未自动重建".into())}crate::lertaro_live_ui::Action::Build}else{return Err("此磁盘已运行或需要检查，未重复启动".into())};crate::lertaro_live_ui::submit_for_in_batch(&root,action,batch.clone())?;
   }else{
    let seed=if resume_only{let exact=exact_resume.ok_or("原恢复计划已关闭，未建立新索引")?;crate::lertaro_startup::validate_verified_seed(&exact)?;Some(exact)}else{if crate::lertaro_startup::active_verified_v1_seed_for(&root).is_some(){return Err("快照已变更，未将建立索引改作恢复或重建".into())}None};let action=if seed.is_some(){crate::lertaro_live_ui::Action::EnableLive}else{crate::lertaro_live_ui::Action::Build};
    prepare_worker(root.clone(),worker.clone(),protection,seed,Some(action),Some(&expected),selected_output.as_ref(),None,batch.clone())?;
   }
   note_for(&worker,"此磁盘正在启动或建立索引；后续磁盘等待当前初次索引完成");
   let mut cancel_sent=false;loop{
    // Keep the FIFO slot until a trusted Ready state or exact child closure.
    // Cancel only signals this owner; it never frees a still-running scanner.
    if !cancel_sent&&(worker.cancel.load(Ordering::Acquire)||EXITING.load(Ordering::Acquire)){let _=crate::lertaro_live_ui::submit_for(&root,crate::lertaro_live_ui::Action::Cancel);cancel_sent=true;}
    if crate::lertaro_live_ui::startup_complete_for(&root){break}
    std::thread::sleep(Duration::from_millis(100));
   }
   Ok("本次启动阶段已结束，请查看此磁盘实时状态；后续排队磁盘可继续".to_string())
  })();
  match result{Ok(s)=>note_for(&worker,s),Err(e)=>note_for(&worker,e)}
  start_queue().lock().unwrap_or_else(|e|e.into_inner()).finish(id);worker.active.store(false,Ordering::Release);CHANGED.store(true,Ordering::Release);let _=tx.send(());
 });
 if spawn.is_err(){start_queue().lock().unwrap_or_else(|e|e.into_inner()).finish(id);prep.active.store(false,Ordering::Release);return Err("无法启动排队任务".into())}Ok(())
}

fn prepare_mode(root:PathBuf,protection:SnapshotProtection,verified_seed:Option<crate::lertaro_startup::VerifiedSeed>,intent:Option<crate::lertaro_live_ui::Action>)->Result<(),String>{
 protection.validate()?;
 if EXITING.load(Ordering::Acquire){return Err("应用正在退出，未启动来源准备".into())}let text=root.to_string_lossy();if text.len()!=3||!text.as_bytes()[0].is_ascii_alphabetic()||&text[1..]!=":\\"{return Err("当前请选择一个明确的盘根，例如 C:\\；不会自动扫描其他盘".into())}
 if crate::lertaro_live_ui::installed_for(&root){return Err("本次运行已准备过实时来源。本版停止后也需重启，再从增量入口准备；不会自动切换。".into())}
 if !payload_available(){return Err("实时后台组件尚未完整安装或验证，未请求系统授权".into())}
 let prep={let mut all=preparations().lock().map_err(|_|"来源准备登记状态不可用")?;
  if EXITING.load(Ordering::Acquire){return Err("应用正在退出".into())}
  if all.iter().filter(|p|p.active.load(Ordering::Acquire)).count()>=2{return Err("请等待正在准备的磁盘完成；最多同时准备两个盘".into())}
  let p=if let Some(p)=all.iter().find(|p|same_root(&p.root,&root)){p.clone()}else{let p=Arc::new(Preparation{queued:AtomicBool::new(false),output:Mutex::new(None),root:root.clone(),gate:Mutex::new(()),active:AtomicBool::new(false),cancel:Arc::new(AtomicBool::new(false)),message:Mutex::new(String::new()),closed:Mutex::new(None)});all.push(p.clone());p};
  activate_preparation(&p)?;p
 };
 let(tx,rx)=mpsc::channel();*prep.closed.lock().map_err(|_|"来源准备回执不可用")?=Some(rx);
 note_for(&prep,"正在核验所选磁盘，尚未建立索引");
 let worker=prep.clone();let spawn=std::thread::Builder::new().name("fm-source-prepare".into()).spawn(move||{let result=prepare_worker(root,worker.clone(),protection,verified_seed,intent,None,None,None,None);match result{Ok(message)=>note_for(&worker,message),Err(e)=>note_for(&worker,e)}worker.active.store(false,Ordering::Release);CHANGED.store(true,Ordering::Release);let _=tx.send(());});
 if spawn.is_err(){prep.active.store(false,Ordering::Release);return Err("无法启动此盘准备任务".into())}Ok(())
}
fn prepare_worker(root:PathBuf,prep:Arc<Preparation>,protection:SnapshotProtection,verified_seed:Option<crate::lertaro_startup::VerifiedSeed>,intent:Option<crate::lertaro_live_ui::Action>,expected_root:Option<&fm_contracts::LocatedFile>,selected_output:Option<&SelectedOutput>,rebuild_from:Option<&crate::lertaro_startup::VerifiedSeed>,batch:Option<Arc<ApprovalBatch>>)->Result<String,String>{
 let cancel=prep.cancel.clone();let compound_checkpoint_v2=verified_seed.is_some();
 if let Some(t)=rebuild_from{crate::lertaro_startup::validate_verified_seed(t)?;if !same_root(&t.root(),&root)||verified_seed.is_some()||expected_root.is_none()||selected_output.is_none()||intent!=Some(crate::lertaro_live_ui::Action::Build){return Err("重建来源或动作不匹配".into())}}
 let fresh_pointer=verified_seed.as_ref().map(crate::lertaro_startup::fresh_compound_for_seed).transpose()?.flatten();
 if rebuild_from.is_none()&&!compound_checkpoint_v2 && crate::lertaro_startup::active_verified_v1_seed_for(&root).is_some(){return Err("此盘已有已验证来源，请恢复已有索引而不是覆盖".into())}
 protection.validate()?;let memory_budget=budget()?;let(write_budget,free_reserve)=(Some(protection.write_bytes),Some(protection.reserve_bytes));
 let hashes=crate::trusted_live_payload::FILES.iter().map(|(p,h)|(PathBuf::from(p),h.to_string())).collect::<Vec<_>>();
 let launcher=crate::lertaro_approved_launcher::WindowsApprovalLauncher::from_compiled_payload(hashes.clone())?;
 let _pins=crate::lertaro_approved_launcher::verify_installed_payload(&hashes).map_err(|error| {
    crate::diagnostics::append(crate::diagnostics::Log::Index, &format!("实时后台版本校验失败：{error:?}"));
    "实时后台版本校验失败，请在设置中复制索引诊断日志"
 })?;
 if cancel.load(Ordering::Acquire){return Err("来源准备已取消".into())}
 let mut seed=if let Some(ticket)=verified_seed.as_ref(){crate::lertaro_startup::validate_verified_seed(ticket)?;Some((ticket.record_path.clone(),ticket.record.source_id.clone()))}else{None};if compound_checkpoint_v2&&seed.is_none(){return Err("增量恢复必须先选择已有来源，未创建输出或启动后台".into())}if compound_checkpoint_v2{let(path,id)=seed.as_ref().unwrap();let pointer=match &fresh_pointer{Some(p)=>p.clone(),None=>crate::lertaro_startup::compound_selection_path_for(&root)?};if let Some(chosen)=compound_source_selection::prefer_saved(&pointer,path,id,&root)?{seed=Some((chosen,id.clone()));}}let id=match &seed{Some((_,id))=>id.clone(),None=>match rebuild_from{Some(t)=>t.record.source_id.clone(),None=>guid()?}};
 let _storage_pins=selected_output.map(|s|pin_output_root(&s.path)).transpose()?;let container_binding=selected_output.map(|s|index_output_container::get_or_create(s,&cancel)).transpose()?;let selected_output=container_binding.as_ref().map(|c|&c.parent);let local=std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p|p.is_absolute()).ok_or("当前用户 LocalAppData 不可用")?;let override_value=std::env::var_os("FM_LERTARO_SOURCE_OUTPUT_ROOT");let (parent,explicit)=if let Some(selected)=selected_output{validate_selected_output_path(&selected.path)?;selected.revalidate()?;(selected.path.clone(),true)}else{output_root(override_value.as_deref(),&local)?};if !explicit{std::fs::create_dir_all(&parent).map_err(|_|"无法准备独立来源目录")?;}let _output_pins=pin_output_root(&parent)?;if let Some(selected)=selected_output{selected.revalidate()?;}
 let reuse=seed.as_ref().and_then(|(path,_)|reusable_compound_output(&parent,path,protection));
 let (output,nonce,create_private_output)=match reuse {
  Some((output,nonce))=>(output,nonce,false),
  None=>(parent.join(guid()?),guid()?,true),
 };
 let prepared_output=output.clone(); if let Some(ticket)=verified_seed.as_ref(){crate::lertaro_startup::validate_verified_seed(ticket)?;}if cancel.load(Ordering::Acquire){return Err("已取消，未捕获或启动来源计划".into())}let(lease_owner_pid,lease_owner_creation)=output_volume_lease::owner_identity()?;let mut task=crate::lertaro_source_capture_client::CaptureTask::start(crate::lertaro_source_capture_client::Request{allow_aggregate_telemetry:expected_root.is_some(),output_lease_owner_pid:Some(lease_owner_pid),output_lease_owner_creation_time:Some(lease_owner_creation),output_parent_is_index_container:container_binding.is_some(),output_parent_nonce:container_binding.as_ref().map(|c|c.nonce.clone()),selected_output_parent:selected_output.map(|s|s.path.clone()),selected_output_parent_serial64:selected_output.map(|s|s.serial64),selected_output_parent_id:selected_output.map(|s|s.id.clone()),compound_checkpoint_v2,source_id:id,root,output_path:output,output_nonce:nonce,record_path:seed.as_ref().map(|(path,_)|path.clone()),owned_commit:seed.as_ref().is_some_and(|(p,_)|matches!(p.file_name().and_then(|x|x.to_str()),Some("current.source.json"|"current.compound.source.json"))),allow_verified_previous:false,intent:if seed.is_some(){"restore"}else{"build"}.into(),visibility:"ordinary_visible".into(),memory_budget_bytes:memory_budget,create_private_output,snapshot_write_budget_bytes:write_budget,volume_free_reserve_bytes:free_reserve})?;
 loop{if cancel.load(Ordering::Acquire){task.cancel();}match task.poll(){Ok(Some(result))=>{let plan=result?;if expected_root.is_some_and(|expected|expected!=&plan.root){return Err("磁盘身份已变化，未安装或启动索引".into())}if let Some(ticket)=verified_seed.as_ref().or(rebuild_from){crate::lertaro_startup::validate_verified_seed(ticket)?;}if cancel.load(Ordering::Acquire){return Err("来源准备已取消，后台已实际退出；可能保留新建空目录，不会删除或重用".into())}*prep.output.lock().unwrap_or_else(|e|e.into_inner())=Some(prepared_output.clone());let selected_root=plan.root.path.clone();let action_root=selected_root.clone();let preview_plan=plan.bytes.clone();return crate::lertaro_live_driver::install_captured_with_lineage(plan,launcher,rebuild_from.is_some(),fresh_pointer).and_then(|_|{*SELECTED_ROOT.get_or_init(||Mutex::new(None)).lock().unwrap_or_else(|e|e.into_inner())=Some(selected_root);crate::lertaro_retired_preview::bind(&preview_plan);if let Some(action)=intent{let _gate=prep.gate.lock().map_err(|_|"来源准备操作状态不可用")?;if cancel.load(Ordering::Acquire)||EXITING.load(Ordering::Acquire){return Err("已取消；未启动索引".into())}crate::lertaro_live_ui::submit_for_in_batch(&action_root,action,batch)?;}Ok(snapshot_budget_note(write_budget,free_reserve))})},Ok(None)=>{},Err(e)=>{task.cancel();note_for(&prep,format!("{e}；等待普通检查后台实际退出"));if task.actually_exited(){return Err(e)}}}std::thread::sleep(Duration::from_millis(25));}
}
pub fn shutdown(wait:Duration)->Result<(),String>{EXITING.store(true,Ordering::Release);let all=preparations().lock().map_err(|_|"来源准备登记状态不可用")?.clone();for p in &all{let _gate=p.gate.lock().map_err(|_|"来源准备状态不可用")?;p.cancel.store(true,Ordering::Release);}let end=std::time::Instant::now()+wait;let mut failed=false;for p in &all{if p.active.load(Ordering::Acquire){let receipts=p.closed.lock().map_err(|_|"来源准备回执不可用")?;failed|=receipts.as_ref().is_none_or(|r|r.recv_timeout(end.saturating_duration_since(std::time::Instant::now())).is_err());}}if failed{Err("部分磁盘准备任务尚未确认退出".into())}else{Ok(())}}

// Data-only, per-process explicit output configuration. Never changes command,
// authority, LOCALAPPDATA, or whether an explicit Build/Enable action is required.
fn reusable_compound_output(parent:&std::path::Path,head:&std::path::Path,protection:SnapshotProtection)->Option<(PathBuf,String)> {
 use std::{io::Read,os::windows::fs::{MetadataExt,OpenOptionsExt}};
 let output=head.parent()?;
 if !output.parent().is_some_and(|p|same_root(p,parent)) ||
    head.file_name()?.to_str()?!="current.compound.source.json" {
  return None;
 }
 let name=output.file_name()?.to_str()?;
 if name.len()!=32||!name.bytes().all(|v|v.is_ascii_digit()||(b'a'..=b'f').contains(&v)) {return None;}
 let _pins=pin_output_root(output).ok()?;
 if !fm_platform_windows::private_directory::owned_index_output(output).ok()? {return None;}
 let read=|name:&str,limit:u64|{
  let file=std::fs::OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(output.join(name)).ok()?;
  let metadata=file.metadata().ok()?;
  if !metadata.is_file()||metadata.file_attributes()&0x400!=0||metadata.len()>limit{return None;}
  let mut bytes=Vec::new();
  file.take(limit+1).read_to_end(&mut bytes).ok()?;
  (bytes.len()as u64<=limit).then_some(bytes)
 };
 let policy:serde_json::Value=serde_json::from_slice(&read("snapshot-write-policy.json",4096)?).ok()?;
 if policy["LimitBytes"].as_i64()!=Some(protection.write_bytes)||policy["FreeReserveBytes"].as_i64()!=Some(protection.reserve_bytes){return None;}
 let nonce=String::from_utf8(read("OUTPUT-NONCE",32)?).ok()?;
 if nonce.len()!=32||!nonce.bytes().all(|v|v.is_ascii_hexdigit()) {return None;}
 Some((output.to_owned(),nonce))
}
fn validate_selected_output_path(path:&std::path::Path)->Result<(),String>{
 let text=path.to_str().ok_or("输出位置包含无效字符")?;let bytes=text.as_bytes();
 if bytes.len()<3||bytes.len()>240||!bytes[0].is_ascii_alphabetic()||bytes[1]!=b':'||bytes[2]!=b'\\'||text[3..].contains(['/',':','*','?','"','<','>','|'])||text.chars().any(|c|c.is_control()){return Err("请选择本机盘符下的现有目录；不支持网络、设备或相对路径".into())}
 if text.len()>3{for component in text[3..].split('\\'){if component.is_empty()||component=="."||component==".."||component.ends_with(['.',' ']){return Err("输出位置含不支持的路径部分".into())}let stem=component.split('.').next().unwrap_or("").to_ascii_uppercase();if ["CON","PRN","AUX","NUL","COM1","COM2","COM3","COM4","COM5","COM6","COM7","COM8","COM9","LPT1","LPT2","LPT3","LPT4","LPT5","LPT6","LPT7","LPT8","LPT9"].contains(&stem.as_str()){return Err("输出位置不能含设备名称".into())}}}
 Ok(())
}
#[cfg(test)]mod selected_output_tests{use super::*;
 #[test]fn explicit_local_volume_or_directory_is_lexically_admitted(){for p in [r"E:\",r"E:\FilesMate索引",r"D:\Owned\Index"]{assert!(validate_selected_output_path(std::path::Path::new(p)).is_ok());}}
 #[test]fn network_device_traversal_and_stream_paths_fail_before_capture(){for p in [r"\\server\share",r"\\?\E:\owned",r"E:relative",r"E:\..\owned",r"E:\owned:stream",r"E:\CON",r"E:\bad.",r"E:\double\\child"]{assert!(validate_selected_output_path(std::path::Path::new(p)).is_err());}}
}
fn output_root(value:Option<&std::ffi::OsStr>,local:&std::path::Path)->Result<(PathBuf,bool),String>{
 let Some(value)=value else{return Ok((local.join("FilesMateRust").join("lertaro-sources"),false))};
 let text=value.to_str().ok_or("索引输出根路径编码无效")?;let bytes=text.as_bytes();
 if bytes.len()<4||bytes.len()>240||!bytes[0].is_ascii_alphabetic()||bytes[1]!=b':'||bytes[2]!=b'\\'||text[3..].contains(['/',':','*','?','"','<','>','|'])||text.chars().any(|c|c.is_control()){return Err("输出根必须是绝对本地子目录，不支持网络、设备或盘根路径".into())}
 for component in text[3..].split('\\'){if component.is_empty()||component=="."||component==".."||component.ends_with(['.',' ']){return Err("输出根包含不支持的路径部分".into())}let stem=component.split('.').next().unwrap_or("").to_ascii_uppercase();if ["CON","PRN","AUX","NUL","COM1","COM2","COM3","COM4","COM5","COM6","COM7","COM8","COM9","LPT1","LPT2","LPT3","LPT4","LPT5","LPT6","LPT7","LPT8","LPT9"].contains(&stem.as_str()){return Err("输出根不能包含设备名称".into())}}
 let path=PathBuf::from(text);if path==local||!path.starts_with(local){return Err("显式输出根须为当前用户 LocalAppData 下的独立目录；后台仍需核验实际位置及权限".into())}Ok((path,true))
}
fn pin_output_root(path:&std::path::Path)->Result<Vec<std::fs::File>,String>{use std::os::windows::fs::{OpenOptionsExt,MetadataExt};let mut ancestors:Vec<_>=path.ancestors().collect();ancestors.reverse();let mut pins=Vec::new();for ancestor in ancestors{let file=std::fs::OpenOptions::new().read(true).share_mode(3).custom_flags(0x02200000).open(ancestor).map_err(|_|"显式输出目录必须已存在且可核验；未修改目录权限")?;let metadata=file.metadata().map_err(|_|"输出目录身份读取失败")?;if !metadata.is_dir()||metadata.file_attributes()&0x400!=0{return Err("输出目录不支持重解析点或非目录路径".into())}pins.push(file);}Ok(pins)}
#[cfg(test)]mod output_root_tests{use super::*;fn local()->PathBuf{PathBuf::from(r"C:\Users\owned\AppData\Local")}
 #[test]fn absent_override_preserves_original_default(){let local=local();let(p,explicit)=output_root(None,&local).unwrap();assert_eq!(p,local.join("FilesMateRust").join("lertaro-sources"));assert!(!explicit);}
 #[test]fn explicit_root_is_data_only_local_subdirectory(){let local=local();let p=local.join("FilesMate-PrivateSource-owned");assert_eq!(output_root(Some(p.as_os_str()),&local).unwrap(),(p,true));}
 #[test]fn unsafe_or_outside_output_roots_rejected(){let local=local();for raw in [r"C:\",r"C:relative",r"\\server\share",r"\\?\C:\owned",r"C:\other",r"C:\Users\owned\AppData\Local",r"C:\Users\owned\AppData\Local\..\else",r"C:\Users\owned\AppData\Local\CON",r"C:\Users\owned\AppData\Local\bad:stream",r"C:\Users\owned\AppData\Local\trailing.",r"C:\Users\owned\AppData\Local\a\\b"]{assert!(output_root(Some(std::ffi::OsStr::new(raw)),&local).is_err(),"unsafe path accepted");}}
}

fn snapshot_budget_note(limit:Option<i64>,reserve:Option<i64>)->String{match(limit,reserve){(Some(l),Some(r))=>format!("源已准备（已确认配置：累计快照写入预算 {l} 字节，卷空闲保留 {r} 字节）。达到限制会停止实时更新，已显示结果可能过时，最后保存索引仍保留；不会自动清除旧索引或恢复实时查询。仍需明确请求系统授权。"),_=>"源已准备；未启用快照写入预算，不提供空间上限保护。仍需明确请求系统授权。".into()}}
#[derive(Clone,Copy,Debug,PartialEq,Eq,serde::Serialize,serde::Deserialize)]
pub struct SnapshotProtection{write_bytes:i64,reserve_bytes:i64}
impl Default for SnapshotProtection {
    fn default() -> Self {
        Self { write_bytes: 8 << 30, reserve_bytes: 20 << 30 }
    }
}
impl SnapshotProtection{
 pub fn from_gib(write:&str,reserve:&str)->Result<Self,String>{
  let parse=|s:&str|->Option<i64>{if s.is_empty()||!s.bytes().all(|b|b.is_ascii_digit()){return None} s.parse::<i64>().ok()?.checked_mul(1<<30)};
  let bad=||"请填写两个正整数 GiB；数值不得为空、为零或溢出，尚未准备来源".to_string();
  let value=Self{write_bytes:parse(write).ok_or_else(bad)?,reserve_bytes:parse(reserve).ok_or_else(bad)?};value.validate()?;Ok(value)
 }
 fn validate(self)->Result<(),String>{if self.write_bytes<=0||self.reserve_bytes<=0{Err("保护配置无效，尚未准备来源".into())}else{Ok(())}}
}
#[cfg(test)]mod protection_form_tests{use super::*;
 #[test]fn suggested_values_are_exact(){assert_eq!(SnapshotProtection::from_gib("8","20").unwrap(),SnapshotProtection{write_bytes:8589934592,reserve_bytes:21474836480});}
 #[test]fn edits_are_exact(){let p=SnapshotProtection::from_gib("8","150").unwrap();assert_eq!(p.reserve_bytes,161061273600);}
 #[test]fn invalid_input_never_produces_configuration(){for s in ["","0","-1","+1"," 1","1.5","8589934592","9223372036854775808"]{assert!(SnapshotProtection::from_gib(s,"20").is_err());assert!(SnapshotProtection::from_gib("8",s).is_err());}}
}

#[cfg(test)]mod preparation_cancel_tests {
 use super::*;
 #[test]fn cancel_after_activation_is_not_cleared_by_duplicate_prepare(){
  let p=Preparation{queued:AtomicBool::new(false),output:Mutex::new(None),root:"Q:/".into(),gate:Mutex::new(()),active:AtomicBool::new(false),cancel:Arc::new(AtomicBool::new(false)),message:Mutex::new(String::new()),closed:Mutex::new(None)};
  activate_preparation(&p).unwrap();
  {let _gate=p.gate.lock().unwrap();assert!(p.active.load(Ordering::Acquire));p.cancel.store(true,Ordering::Release);}
  assert!(activate_preparation(&p).is_err());assert!(p.cancel.load(Ordering::Acquire));
 }
}

#[cfg(test)]mod queued_cancel_tests{use super::*;
 fn prep(root:&str)->Preparation{Preparation{root:root.into(),queued:AtomicBool::new(true),output:Mutex::new(None),gate:Mutex::new(()),active:AtomicBool::new(true),cancel:Arc::new(AtomicBool::new(false)),message:Mutex::new(String::new()),closed:Mutex::new(None)}}
 #[test]fn cancel_all_queued_preserves_active_disk_and_cancels_two_followers(){let mut q=batch_queue::Queue::default();let a=q.enqueue().unwrap();let b=q.enqueue().unwrap();let c=q.enqueue().unwrap();let pa=prep("C:/");let pb=prep("D:/");let pc=prep("E:/");assert!(claim_queued(&q,a,&pa).unwrap());assert!(!cancel_queued_preparation(&pa));assert!(cancel_queued_preparation(&pb));assert!(cancel_queued_preparation(&pc));assert!(!pa.cancel.load(Ordering::Acquire));q.finish(a);assert!(claim_queued(&q,b,&pb).is_err());q.finish(b);assert!(claim_queued(&q,c,&pc).is_err());}
 #[test]fn cancellation_before_slot_claim_never_admits_start_and_repeat_is_idempotent(){let mut q=batch_queue::Queue::default();let id=q.enqueue().unwrap();let p=prep("E:/");assert!(cancel_queued_preparation(&p));assert!(!cancel_queued_preparation(&p));assert!(claim_queued(&q,id,&p).is_err());assert!(p.active.load(Ordering::Acquire));}
}

pub(crate) fn saved_compound_for_cold(pointer:&std::path::Path,seed:&std::path::Path,id:&str,root:&std::path::Path)->Result<Option<std::path::PathBuf>,String>{compound_source_selection::prefer_saved(pointer,seed,id,root)}
