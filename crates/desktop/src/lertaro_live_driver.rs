//! Application-owned real bootstrap driver. UI intent invokes an injected,
//! supported approval launcher; neither source selection nor poll launches it.
#[path="live_transport.rs"]pub(crate) mod transport;
#[path="live_envelope.rs"]mod envelope;
#[path="live_lifecycle.rs"]mod lifecycle;
#[path="live_startup_terminal.rs"]mod startup_terminal;
#[path="live_bootstrap_identity.rs"]mod bootstrap_identity;
#[path="compound_checkpoint_gate.rs"]mod compound_checkpoint_gate;
#[path="compound_source_selection.rs"]pub(crate) mod compound_source_selection;
#[path="live_failure_notice.rs"]pub(crate) mod failure_notice;
use crate::lertaro_live_ui::{Action,Snapshot,Driver,Telemetry};
use std::{path::PathBuf,sync::mpsc::Receiver,time::Duration,os::windows::io::AsRawHandle};
use crate::lertaro_approved_launcher::{ApprovalBatch, Process as Child};
use serde_json::Value;use sha2::{Digest,Sha256};
#[derive(Debug)]pub(crate) enum LaunchFailure{NotStarted(String),Cancelled,Unknown(String)}
pub(crate) trait ApprovalLauncher: Send + 'static {
    fn request(&mut self, helper: PathBuf, args: Vec<String>) -> Result<Receiver<Result<Child, LaunchFailure>>, LaunchFailure>;
    fn request_in_batch(&mut self, _helper: PathBuf, _args: Vec<String>, _batch: std::sync::Arc<ApprovalBatch>, _root: PathBuf)
        -> Result<Receiver<Result<Child, LaunchFailure>>, LaunchFailure>
    {
        Err(LaunchFailure::NotStarted("此索引启动器不支持批量授权".into()))
    }
}
#[derive(Clone)]pub(crate) struct CapturedPlan{pub bytes:Vec<u8>,pub source_id:String,pub allow_build:bool,pub allow_restore:bool,pub root:fm_contracts::LocatedFile}
struct Running{checkpoint_floor:Option<(u64,i64)>,published_snapshot_bytes:Option<u64>,ever_query_active:bool,startup_failure_cleanup:bool,telemetry:Telemetry,last_compound:Option<compound_checkpoint_gate::CompoundBinding>,child:Child,binding:lifecycle::Binding,closing:bool,connected:bool,handshake_attempted:bool,query_active:bool,published_attempt:Option<String>,publication_generation:Option<String>,publication_tries:u8,publication_retry_at:Option<std::time::Instant>,publication_error:Option<String>}
pub(crate) struct BootstrapDriver<L:ApprovalLauncher>{explicit_stop:bool,handoff:Option<crate::lertaro_startup::stop_handoff::Receipt>,fresh_rebuild:bool,fresh_compound_pointer:Option<PathBuf>,terminal_factory_failed:bool,terminal_telemetry:Option<Telemetry>,plan_consumed:bool,expected_compound:Option<compound_checkpoint_gate::Expected>,launcher:L,plan:CapturedPlan,pending:Option<Receiver<Result<Child,LaunchFailure>>>,identity:Option<bootstrap_identity::LaunchIdentity>,running:Option<Running>,unbound_child:Option<Child>,phase:String,stop_requested:bool,exit_requested:bool,incarnation:u64,interrupt:std::sync::Arc<std::sync::atomic::AtomicBool>,launch_unknown:bool,publication_warning:Option<String>,restoration_notice:Option<String>,budget_notice:Option<String>,status_diagnostic:Option<String>}
#[repr(C)]#[derive(Default)]struct Ft{lo:u32,hi:u32}
#[link(name="kernel32")]unsafe extern "system"{fn GetProcessTimes(h:*mut std::ffi::c_void,c:*mut Ft,e:*mut Ft,k:*mut Ft,u:*mut Ft)->i32;}
#[link(name="bcrypt")]unsafe extern "system"{fn BCryptGenRandom(h:*mut std::ffi::c_void,p:*mut u8,n:u32,flags:u32)->i32;}
fn guid()->Result<String,String>{let mut b=[0u8;16];if unsafe{BCryptGenRandom(std::ptr::null_mut(),b.as_mut_ptr(),16,2)}<0{return Err("无法生成索引会话身份".into())}Ok(b.iter().map(|n|format!("{n:02x}")).collect())}
impl<L:ApprovalLauncher> BootstrapDriver<L>{
 pub(crate) fn new(plan:CapturedPlan,launcher:L)->Result<Self,String>{if !(2..=65536).contains(&plan.bytes.len())||plan.source_id.is_empty(){return Err("缺少明确授权的来源计划".into())}let v:Value=serde_json::from_slice(&plan.bytes).map_err(|_|"来源计划格式错误")?;if v["SourceId"]!=plan.source_id||v["Root"].as_str().map(PathBuf::from).as_ref()!=Some(&plan.root.path){return Err("来源身份不匹配".into())}Ok(Self{explicit_stop:false,handoff:None,fresh_rebuild:false,fresh_compound_pointer:None,terminal_factory_failed:false,terminal_telemetry:None,plan_consumed:false,expected_compound:None,launcher,plan,pending:None,identity:None,running:None,unbound_child:None,phase:"snapshot".into(),stop_requested:false,exit_requested:false,incarnation:0,interrupt:Default::default(),launch_unknown:false,publication_warning:None,restoration_notice:None,budget_notice:None,status_diagnostic:None})}
 pub(crate) fn view(&self)->Snapshot{let idle=self.pending.is_none()&&self.running.is_none()&&self.unbound_child.is_none()&&!self.exit_requested&&!self.launch_unknown;let label=match self.phase.as_str(){"snapshot"=>crate::lertaro_live_ui::prepared_source_label(),"awaiting_permission"=>"等待系统授权；索引尚未启动","starting_authorized"=>"正在启动索引后台","connected"=>"已连接；索引尚未就绪","verifying"=>"正在校验来源","restoring"=>"正在恢复索引","building"=>"正在建立索引","persisting"=>"正在保存检查点","catching_up"=>"正在追赶变更","observing" if self.running.as_ref().is_some_and(|r|r.query_active)=>"实时索引正在观察变更","observing"=>"实时查询尚未接入","closing_pending"=>"正在关闭，等待后台实际退出","closed"=>"实时索引已停止",_=>"实时索引需要检查；未自动重建"};let label=if let Some(e)=self.running.as_ref().and_then(|r|r.publication_error.as_ref()).or(self.publication_warning.as_ref()){format!("{label}；{e}")}else{label.to_owned()};let label=if let Some(restored)=&self.restoration_notice{format!("{label}；{restored}")}else{label};let label=if let Some(budget)=&self.budget_notice{format!("{label}；{budget}")}else{label};let label=if let Some(detail)=&self.status_diagnostic{format!("{label}；{detail}")}else{label};let label=if idle&&self.plan_consumed{format!("{label}；这次更新会话已结束；恢复时将重新验证保存的索引")}else{label};Snapshot{telemetry:self.terminal_telemetry.clone().or_else(||self.running.as_ref().map(|r|r.telemetry.clone())).unwrap_or_default(),label,can_start:idle&&!self.plan_consumed&&self.plan.allow_restore,can_build:idle&&!self.plan_consumed&&self.plan.allow_build,can_cancel:self.pending.is_some()||self.running.as_ref().is_some_and(|r|!r.closing),can_stop:self.running.is_some()}}
 fn record_launch_failure(&mut self,stage:&str,failure:LaunchFailure){let(unknown,detail)=match failure{LaunchFailure::NotStarted(detail)=>(false,detail),LaunchFailure::Cancelled=>(false,failure_notice::shell_no_process_failure(false,Some(1223)).1),LaunchFailure::Unknown(detail)=>(true,detail)};self.launch_unknown|=unknown;self.phase="needs_attention".into();self.publication_warning=Some(failure_notice::launch_failure_notice(stage,unknown,&detail));}
 fn control(r:&mut Running,command:u8,cancel:&transport::Cancel)->Result<Value,String>{let response=transport::exchange(&r.binding,true,command,0,0,&[],cancel).map_err(|_|crate::lertaro_live_ui::CONTROL_READ_FAILED)?;if response.status!=0{return Err("实时控制请求被拒绝".into())}r.last_compound=compound_checkpoint_gate::decode_status_binding(&response.body)?;let v:Value=serde_json::from_slice(&response.body).map_err(|_|"实时状态格式错误")?;if v["source_id"]!=r.binding.source_id||v["incarnation"].as_u64()!=Some(r.binding.incarnation)||v["connected"]!=true{return Err("实时状态身份失效".into())}r.telemetry=decode_telemetry(&v);r.telemetry.published_snapshot_bytes=r.telemetry.published_snapshot_bytes.or(r.published_snapshot_bytes);Ok(v)}
 fn capture(&self,child:Child)->Result<Running,(Child,String)>{let identity=self.identity.as_ref().unwrap();let(mut c,mut e,mut k,mut u)=(Ft::default(),Ft::default(),Ft::default(),Ft::default());if unsafe{GetProcessTimes(child.as_raw_handle(),&mut c,&mut e,&mut k,&mut u)}==0{return Err((child,"无法确认后台进程身份".into()))}let binding=lifecycle::Binding{pid:child.id(),creation_time:(c.hi as u64)<<32|c.lo as u64,source_id:self.plan.source_id.clone(),incarnation:identity.incarnation,nonce:identity.nonce_bytes().unwrap(),query_pipe:format!("FilesMate-Lertaro-{}",identity.query),control_pipe:format!("FilesMate-Lertaro-{}",identity.control)};Ok(Running{checkpoint_floor:None,published_snapshot_bytes:None,ever_query_active:false,startup_failure_cleanup:false,telemetry:Telemetry::default(),last_compound:None,child,binding,closing:false,connected:false,handshake_attempted:false,query_active:false,published_attempt:None,publication_generation:None,publication_tries:0,publication_retry_at:None,publication_error:None})}
}
impl<L:ApprovalLauncher> Driver for BootstrapDriver<L>{
 fn preference_key(&self)->Option<(u8,String)>{
  let p:Value=serde_json::from_slice(&self.plan.bytes).ok()?;let root=&self.plan.root;
  if p["SourceId"].as_str()?!=self.plan.source_id||!p["Root"].as_str()?.eq_ignore_ascii_case(&root.path.to_string_lossy())||
    p["Serial32"].as_u64()?!=root.id.volume||p["RootId"].as_str()?.parse::<u128>().ok()?!=u128::from(root.id.object){return None}
  crate::lertaro_startup::remember_identity_parts(&root.path,&self.plan.source_id,p["VolumeGuid"].as_str()?,u32::try_from(root.id.volume).ok()?,u128::from(root.id.object))
 }
 fn action(&mut self,a:Action)->Result<Snapshot,String>{self.action_in_batch(a, None)}
 fn action_in_batch(&mut self,a:Action,batch:Option<std::sync::Arc<ApprovalBatch>>)->Result<Snapshot,String>{match a{
  Action::EnableLive|Action::Build=>{if self.plan_consumed{return Err("此来源计划已尝试启动，不能再次使用；请重新打开后恢复已保存索引".into())}if self.pending.is_some()||self.running.is_some()||self.unbound_child.is_some()||self.exit_requested||self.launch_unknown{return Ok(self.view())}let build=a==Action::Build;if (build&&!self.plan.allow_build)||(!build&&!self.plan.allow_restore){return Err("所选来源未授权此动作".into())}
   let mut value:Value=serde_json::from_slice(&self.plan.bytes).map_err(|_|"来源计划失效")?;value["Intent"]=if build{"build"}else{"restore"}.into();compound_checkpoint_gate::validate_request(&value).map_err(str::to_owned)?;self.expected_compound=compound_checkpoint_gate::prepare(&value)?;self.plan.bytes=serde_json::to_vec(&value).map_err(|_|"来源计划编码失败")?;
   self.incarnation=self.incarnation.checked_add(1).ok_or("会话身份已耗尽")?;let identity=bootstrap_identity::LaunchIdentity{ordinary_pid:std::process::id(),bootstrap:guid()?,query:guid()?,control:guid()?,nonce:guid()?,incarnation:self.incarnation};let(helper,args)=identity.command(&std::env::current_exe().map_err(|_|"应用位置不可用")?).map_err(str::to_owned)?;
   self.identity=Some(identity);self.budget_notice=None;self.publication_warning=None;self.stop_requested=false;self.phase=if batch.as_ref().is_some_and(|request|request.is_automatic()){"starting_authorized"}else{"awaiting_permission"}.into();if self.interrupt.load(std::sync::atomic::Ordering::Acquire){self.stop_requested=true;return Ok(self.view())}let receipt = match batch {
        Some(batch) => self.launcher.request_in_batch(helper, args, batch, self.plan.root.path.clone()),
        None => self.launcher.request(helper, args),
    };
    match receipt { Ok(rx) => self.pending=Some(rx), Err(failure) => self.record_launch_failure("request",failure) }
  },Action::Cancel|Action::Stop|Action::ParentExit=>{self.explicit_stop=a==Action::Stop&&self.running.as_ref().is_some_and(|r|r.ever_query_active&&r.connected&&!r.startup_failure_cleanup);self.exit_requested|=a==Action::ParentExit;self.stop_requested=true;if let Some(r)=self.running.as_mut(){let _=fm_application::lertaro_query::deactivate_live_source(&query_binding(&r.binding));r.query_active=false;r.closing=true;self.phase="closing_pending".into();if r.connected{Self::control(r,if a==Action::Cancel{4}else{3},&transport::Cancel::default())?;}}}
 }Ok(self.view())}
 fn poll(&mut self)->Result<Snapshot,String>{
  if let Some(rx)=&self.pending{match rx.try_recv(){Ok(Ok(child))=>{self.pending=None;match self.capture(child){Ok(r)=>self.running=Some(r),Err((child,e))=>{self.unbound_child=Some(child);self.phase="needs_attention".into();return Err(e)}}},Ok(Err(failure))=>{self.pending=None;self.record_launch_failure("receipt",failure);return Ok(self.view())},Err(std::sync::mpsc::TryRecvError::Disconnected)=>{self.pending=None;self.record_launch_failure("receipt",LaunchFailure::Unknown("launch_receipt_disconnected".into()));return Ok(self.view())},Err(std::sync::mpsc::TryRecvError::Empty)=>return Ok(self.view())}}
  if let Some(child)=self.unbound_child.as_mut(){if child.try_wait().map_err(|_|"无法确认后台退出")?.is_some(){self.unbound_child=None;self.phase="closed".into();}return Ok(self.view())}
  if self.interrupt.load(std::sync::atomic::Ordering::Acquire){self.stop_requested=true;}
  let request_cancel=transport::Cancel::from_signal(self.interrupt.clone());
  let Some(r)=self.running.as_mut()else{return Ok(self.view())};
  if let Some(exit)=r.child.try_wait().map_err(|_|"无法确认后台退出")?{let b=query_binding(&r.binding);let _=fm_application::lertaro_query::deactivate_live_source(&b);
    // The per-drive host uses this code only when startup catch-up cannot close
    // a read. Exact process exit releases the queue, with no live publication.
    if exit.code()==Some(38) && !r.ever_query_active {
        let sample=serde_json::json!({"phase":"needs_attention","failure":"journal_catchup_stalled","failure_stage":"catching_up"});
        self.status_diagnostic=failure_notice::status_diagnostic(&sample);
        self.terminal_factory_failed=true;
    }
      if self.exit_requested && exit.success() && r.ever_query_active && r.connected &&
       !r.startup_failure_cleanup && self.status_diagnostic.is_none() && self.expected_compound.is_some()
   {
       if let Ok(plan) = serde_json::from_slice::<Value>(&self.plan.bytes) {
           let result = crate::lertaro_startup::stop_handoff::save_exit_checkpoint(
               &self.plan.root, &r.binding.source_id, &plan, r.checkpoint_floor);
           if let Err(error) = result {
                crate::diagnostics::append(crate::diagnostics::Log::Index,
                    &format!("{} 的最后一次索引进度未保存。{error}", self.plan.root.path.display()));
               crate::record(serde_json::json!({"event":"index_exit_checkpoint_preserved_prior","error":error}));
           }
       }
   }
   if stable_stop_eligible(self.explicit_stop,self.exit_requested,exit.success(),r.ever_query_active,r.startup_failure_cleanup,self.status_diagnostic.is_some()){
    if let Ok(plan)=serde_json::from_slice::<Value>(&self.plan.bytes){if let Some(out)=plan["OutputPath"].as_str(){self.handoff=Some(crate::lertaro_startup::stop_handoff::Receipt{root:self.plan.root.clone(),source_id:self.plan.source_id.clone(),binding:b,output:PathBuf::from(out),compound:plan["CompoundCheckpointV2"]==true,plan:plan.clone(),floor:r.checkpoint_floor});}}
   }self.phase=if self.stop_requested||exit.success(){"closed"}else{"needs_attention"}.into();self.running=None;return Ok(self.view())}
  if self.stop_requested && r.connected && !r.closing {
   r.closing=true;self.phase="closing_pending".into();Self::control(r,3,&transport::Cancel::default())?;
  }
  if !r.connected{
   if self.stop_requested && !r.handshake_attempted {
    r.handshake_attempted=true;r.closing=true;self.phase="closing_pending".into();
    let identity=self.identity.as_ref().unwrap();
    transport::abort_bootstrap(&r.binding,&format!("FilesMate-Lertaro-{}",identity.bootstrap)).map_err(|_|"取消已请求，仍在等待后台实际退出")?;
    return Ok(self.view());
   }
   if r.handshake_attempted{return Ok(self.view())}r.handshake_attempted=true;self.phase="needs_attention".into();
   let identity=self.identity.as_ref().unwrap();let hash=format!("{:x}",Sha256::digest(&self.plan.bytes));transport::bootstrap(&r.binding,&format!("FilesMate-Lertaro-{}",identity.bootstrap),&self.plan.bytes,&request_cancel,|bytes|{
   let v:Value=serde_json::from_slice(bytes).map_err(std::io::Error::other)?;
   let captured:Value=serde_json::from_slice(&self.plan.bytes).map_err(std::io::Error::other)?;compound_checkpoint_gate::validate_connected(&captured,&v).map_err(std::io::Error::other)?;
   if v["phase"]!="connected"||v["pid"].as_u64()!=Some(r.binding.pid as u64)||v["source_id"]!=r.binding.source_id||v["incarnation"].as_u64()!=Some(r.binding.incarnation)||!v["plan_sha256"].as_str().is_some_and(|h|h.eq_ignore_ascii_case(&hash))||v["query_endpoint"]!=r.binding.query_pipe||v["control_endpoint"]!=r.binding.control_pipe{return Err(std::io::Error::other("后台握手身份失效"))}Ok(())
   }).map_err(|_|"实时后台握手失败")?;
   // Authenticated bootstrap and ACK completed: cleanup may now use Stop even
   // if cancellation interrupts the first Status request. Never send Start then.
   r.connected=true;Self::control(r,1,&request_cancel)?;
   if self.stop_requested||self.interrupt.load(std::sync::atomic::Ordering::Acquire){self.stop_requested=true;r.closing=true;Self::control(r,3,&transport::Cancel::default())?;}else{
    // Consume before the Start write: a lost acknowledgement cannot prove that
    // indexing never began. Neither Build nor Restore may reuse this plan.
    self.plan_consumed=true;Self::control(r,2,&request_cancel)?;}
  }
  let cleanup=transport::Cancel::default();let v=match Self::control(r,1,if self.stop_requested{&cleanup}else{&request_cancel}){Ok(v)=>v,Err(e)=>{let _=fm_application::lertaro_query::deactivate_live_source(&query_binding(&r.binding));r.query_active=false;return Err(e)}};self.phase=if self.stop_requested{"closing_pending".into()}else{match v["phase"].as_str(){Some("observing")if v["ready"]==true&&v["continuous_observer"]==true=>"observing".into(),Some("connected"|"verifying"|"restoring"|"building"|"persisting"|"catching_up"|"closing_pending")=>v["phase"].as_str().unwrap().into(),_=>"needs_attention".into()}};
  let diagnostic=failure_notice::status_diagnostic(&v);if !r.startup_failure_cleanup && diagnostic!=self.status_diagnostic{if let Some(detail)=&diagnostic{crate::record(serde_json::json!({"event":"live_status_diagnostic","pid":r.binding.pid,"incarnation":r.binding.incarnation,"diagnostic":detail}));}self.status_diagnostic=diagnostic;}
  if let Some(note)=snapshot_budget_failure_notice(v["failure"].as_str().unwrap_or("")){self.budget_notice=Some(note.into());}
  // The factory has already reported a terminal startup error, but its endpoint stays
  // alive to answer Status until the parent asks it to close. Hold the FIFO until
  // try_wait above confirms that *this exact child* exited, even after the Stop ACK.
  if self.plan_consumed && !self.stop_requested && !r.ever_query_active && !r.startup_failure_cleanup &&
    startup_terminal::failed_factory(v["phase"].as_str(),v["ready"].as_bool(),v["continuous_observer"].as_bool(),
                                    v["failure"].as_str(),v["failure_stage"].as_str()) {
    let mut final_sample=r.telemetry.clone();final_sample.stale=true;self.terminal_telemetry=Some(final_sample);r.startup_failure_cleanup=true;self.terminal_factory_failed=true;self.stop_requested=true;r.closing=true;self.phase="closing_pending".into();
    Self::control(r,3,&transport::Cancel::default())?;
    return Ok(self.view());
  }
  if self.phase=="observing"{if let Err(e)=compound_checkpoint_gate::validate_status(self.expected_compound.as_ref(),&v,r.last_compound.as_ref()){let _=fm_application::lertaro_query::deactivate_live_source(&query_binding(&r.binding));r.query_active=false;self.phase="needs_attention".into();return Err(e)}}
  if self.phase=="observing"&&self.expected_compound.is_some(){let v=r.last_compound.as_ref().ok_or("缺少已认证恢复游标")?;r.checkpoint_floor=crate::lertaro_startup::stop_handoff::final_checkpoint::raise_floor(r.checkpoint_floor,v.journal_id,v.applied_usn)?;}
  if self.phase=="observing"{match restore_status_notice(&self.plan.bytes,&v){Ok(note)=>self.restoration_notice=note,Err(e)=>{let _=fm_application::lertaro_query::deactivate_live_source(&query_binding(&r.binding));r.query_active=false;self.phase="needs_attention".into();return Err(e)}}}
  if !self.fresh_rebuild&&self.phase=="observing"&&!r.query_active&&!self.interrupt.load(std::sync::atomic::Ordering::Acquire){fm_application::lertaro_query::activate_live_source(&self.plan.root,query_binding(&r.binding))?;r.query_active=true;r.ever_query_active=true;}
  if !self.stop_requested&&!self.interrupt.load(std::sync::atomic::Ordering::Acquire)&&((!self.fresh_rebuild&&self.expected_compound.is_none())||self.phase=="observing"){if let(Some(path),Some(generation))=(v["published_source_record_path"].as_str(),v["persisted_generation"].as_str()){
   if r.publication_generation.as_deref()!=Some(generation){r.publication_generation=Some(generation.into());r.publication_tries=0;r.publication_retry_at=None;r.publication_error=None;}
   if !initial_restore_publication(&self.plan.bytes,path)&&r.published_attempt.as_deref()!=Some(generation)&&r.publication_tries<3&&r.publication_retry_at.is_none_or(|at|std::time::Instant::now()>=at){
    let saved=(||{let plan:Value=serde_json::from_slice(&self.plan.bytes).map_err(|_|"来源计划无效")?;let output=plan["OutputPath"].as_str().ok_or("来源输出未明确")?;if plan["CompoundCheckpointV2"]==true{let pointer=match &self.fresh_compound_pointer{Some(p)=>p.clone(),None=>crate::lertaro_startup::compound_selection_path_for(&self.plan.root.path)?};let (j,n)=compound_source_selection::observed_cursor(std::path::Path::new(path),&r.binding.source_id,generation)?;let floor=crate::lertaro_startup::stop_handoff::final_checkpoint::raise_floor(r.checkpoint_floor,j,n)?;compound_source_selection::save_verified_publication(&pointer,&plan,&r.binding.source_id,generation,std::path::Path::new(path))?;r.checkpoint_floor=floor;Ok(())}else{crate::lertaro_startup::stage_live_publication_for(&self.plan.root,&r.binding.source_id,generation,std::path::Path::new(output),std::path::Path::new(path),self.fresh_rebuild,plan["AllowAggregateTelemetry"].as_bool()==Some(true)&&matches!(v["telemetry_scope"].as_str(),Some("ordinary_visible_authorized_counts"|"owner_authorized_volume")) )}})();
    match saved{Ok(())=>{if self.expected_compound.is_none(){if let Ok(plan)=serde_json::from_slice::<Value>(&self.plan.bytes){r.published_snapshot_bytes=plan["OutputPath"].as_str().and_then(|dir|std::fs::metadata(std::path::Path::new(dir).join(format!("{generation}.idx"))).ok()).filter(|m|m.is_file()).map(|m|m.len());r.telemetry.published_snapshot_bytes=r.telemetry.published_snapshot_bytes.or(r.published_snapshot_bytes);}}r.published_attempt=Some(generation.into());r.publication_error=None;self.publication_warning=if self.expected_compound.is_some(){Some("增量来源指针已保存；请从增量入口恢复，普通快照选择未改动".into())}else{None};},Err(_)=>{r.publication_tries+=1;r.publication_retry_at=Some(std::time::Instant::now()+Duration::from_secs(1u64<<r.publication_tries.min(2)));r.publication_error=Some(if r.publication_tries<3{"重启恢复配置尚未保存，将有限重试；上一选择保留"}else{"重启恢复配置未保存，自动重试已停止；上一选择保留"}.into());self.publication_warning=r.publication_error.clone();}}
   }
  }}
  // Stage an authenticated, durable, identity-matching record before swapping the old query source.
  if self.fresh_rebuild && self.phase == "observing" && !self.stop_requested && !r.query_active
      && !self.interrupt.load(std::sync::atomic::Ordering::Acquire)
      && r.published_attempt.is_some() && r.published_attempt.as_deref() == v["persisted_generation"].as_str()
  {
      fm_application::lertaro_query::activate_live_source(&self.plan.root, query_binding(&r.binding))?;
      r.query_active = true;
      r.ever_query_active = true;
      let selection = (|| {
          let plan: Value = serde_json::from_slice(&self.plan.bytes).map_err(|_| "来源计划无效")?;
          let output = plan["OutputPath"].as_str().ok_or("来源输出未明确")?;
          let record = v["published_source_record_path"].as_str().ok_or("本次快照尚未发布")?;
          let generation = r.published_attempt.as_deref().ok_or("本次快照版本不可用")?;
          crate::lertaro_startup::select_serving_rebuild(
              &self.plan.root, &r.binding.source_id, generation,
              std::path::Path::new(output), std::path::Path::new(record),
          )
      })();
      match selection {
          Ok(()) => crate::record(serde_json::json!({"event":"index_rebuild_selected","root":self.plan.root.path})),
          Err(error) => {
              crate::record(serde_json::json!({"event":"index_rebuild_selection_deferred","error":error}));
              self.publication_warning = Some("实时更新已恢复。重新打开应用时会验证并接管新快照。".into());
          }
      }
  }
  if self.phase!="observing"&&r.query_active{fm_application::lertaro_query::deactivate_live_source(&query_binding(&r.binding))?;r.query_active=false;}
  Ok(self.view())
 }
 fn take_stopped(&mut self)->Option<crate::lertaro_startup::stop_handoff::Receipt>{self.handoff.take()}
 fn interrupt_handle(&self)->std::sync::Arc<std::sync::atomic::AtomicBool>{self.interrupt.clone()}
 fn released_failed_start(&self)->bool{self.plan_consumed && !self.exit_requested && self.actually_closed()}
 fn resume_established(&self) -> bool {
     if self.stop_requested || self.exit_requested || self.interrupt.load(std::sync::atomic::Ordering::Acquire) { return false; }
     self.running.as_ref().is_some_and(|active| active.query_active &&
         (self.expected_compound.is_some() || active.published_attempt.is_some()))
 }
 fn startup_complete(&self)->bool{self.actually_closed()||(self.phase=="observing"&&self.running.as_ref().is_some_and(|r|r.query_active)&&!self.stop_requested&&!self.interrupt.load(std::sync::atomic::Ordering::Acquire))}
 fn actually_closed(&self)->bool{self.running.is_none()&&self.pending.is_none()&&self.unbound_child.is_none()&&!self.launch_unknown}
}

pub(crate) fn install_captured(plan:CapturedPlan,launcher:impl ApprovalLauncher)->Result<(),String>{
 install_captured_with_lineage(plan,launcher,false,None)
}
pub(crate) fn install_captured_with_lineage(plan:CapturedPlan,launcher:impl ApprovalLauncher,fresh:bool,pointer:Option<PathBuf>)->Result<(),String>{
 #[cfg(test)]let receipt=plan.bytes.clone();
 let root=plan.root.clone();let source_id=plan.source_id.clone();let mut driver=BootstrapDriver::new(plan,launcher)?;driver.fresh_rebuild=fresh;driver.fresh_compound_pointer=pointer;let initial=driver.view();crate::lertaro_live_ui::install_for(root,source_id,driver,initial)?;
 #[cfg(test)]{let _=TEST_INSTALLED_PLAN.set(receipt);}
 Ok(())
}
#[cfg(test)]static TEST_INSTALLED_PLAN:std::sync::OnceLock<Vec<u8>>=std::sync::OnceLock::new();
/// Observation only, written after the real driver installation succeeds.
#[cfg(test)]pub(crate) fn test_installed_plan()->Option<serde_json::Value>{TEST_INSTALLED_PLAN.get().and_then(|v|serde_json::from_slice(v).ok())}


fn query_binding(b:&lifecycle::Binding)->fm_application::lertaro_query::LiveBinding{fm_application::lertaro_query::LiveBinding{pid:b.pid,creation_time:b.creation_time,source_id:b.source_id.clone(),incarnation:b.incarnation,nonce:b.nonce,query_pipe:b.query_pipe.clone(),control_pipe:b.control_pipe.clone()}}

// Imported, already-verified cold record is not a new publication into this run's output.
// Only skip that exact explicit restore input; all other paths keep normal validation.
fn initial_restore_publication(bytes:&[u8],path:&str)->bool{let Ok(v)=serde_json::from_slice::<Value>(bytes)else{return false};if v["Intent"]!="restore"{return false}let(Some(record),Some(output))=(v["RecordPath"].as_str(),v["OutputPath"].as_str())else{return false};let path=std::path::Path::new(path);path==std::path::Path::new(record)&&path.parent()!=Some(std::path::Path::new(output))}
#[cfg(test)]mod restore_publication_tests{use super::*;fn plan(intent:&str)->Vec<u8>{serde_json::to_vec(&serde_json::json!({"Intent":intent,"RecordPath":r"C:\old\source.json","OutputPath":r"C:\new"})).unwrap()}
#[test]fn imported_cold_record_is_not_pending_or_warning(){assert!(initial_restore_publication(&plan("restore"),r"C:\old\source.json"));}
#[test]fn new_generation_and_unexpected_paths_still_require_validation(){assert!(!initial_restore_publication(&plan("restore"),r"C:\new\abc.idx.source.json"));assert!(!initial_restore_publication(&plan("restore"),r"C:\other\source.json"));assert!(!initial_restore_publication(&plan("build"),r"C:\old\source.json"));assert!(!initial_restore_publication(b"invalid",r"C:\old\source.json"));}}

fn restore_status_notice(plan:&[u8],status:&Value)->Result<Option<String>,String>{
 let plan:Value=serde_json::from_slice(plan).map_err(|_|"来源恢复计划无效")?;
 if plan["OwnedCommit"]!=true||plan["Intent"]!="restore"{return Ok(None)}
 let fallback=status["verified_previous_fallback"].as_bool().ok_or("实际恢复代凭据缺失")?;
 if fallback&&plan["AllowVerifiedPrevious"]!=true{return Err("后台未经允许选用了上一代，未接入查询".into())}
 let generation=status["restored_generation"].as_str().filter(|x|x.len()==32&&x.bytes().all(|b|b.is_ascii_hexdigit())).ok_or("实际恢复代无效")?;
 let cursor=status["restored_applied_usn"].as_i64().filter(|x|*x>=0).ok_or("实际恢复起始水位无效")?;
 Ok(Some(format!("{}；实际恢复代 {generation}；起始日志水位 {cursor}（不是当前持久化水位）",if fallback{"已按明确选择使用验证通过的上一代"}else{"已使用验证通过的当前代"})))
}
#[cfg(test)]mod actual_restore_receipt_tests{use super::*;
 fn plan(allow:bool)->Vec<u8>{serde_json::to_vec(&serde_json::json!({"OwnedCommit":true,"Intent":"restore","AllowVerifiedPrevious":allow})).unwrap()}
 #[test]fn fallback_requires_explicit_policy_and_actual_receipt(){let v=serde_json::json!({"verified_previous_fallback":true,"restored_generation":"1".repeat(32),"restored_applied_usn":42,"persisted_cursor":999});assert!(restore_status_notice(&plan(false),&v).is_err());let message=restore_status_notice(&plan(true),&v).unwrap().unwrap();assert!(message.contains("42"));assert!(!message.contains("999"));}
 #[test]fn missing_selected_watermark_not_replaced_by_current_commit(){let v=serde_json::json!({"verified_previous_fallback":false,"restored_generation":"1".repeat(32),"persisted_cursor":999});assert!(restore_status_notice(&plan(false),&v).is_err());}
}

fn snapshot_budget_failure_notice(code:&str)->Option<&'static str>{if let Some(note)=failure_notice::checkpoint_failure_notice(code){return Some(note)}match code{"snapshot_write_budget_exceeded"=>Some("累计快照写入预算已用尽，已停止实时更新；已显示结果可能过时，最后保存索引仍保留。新的实时查询不可用；未自动清除旧索引，也不会自动恢复。"),"snapshot_volume_free_reserve"=>Some("卷空闲空间已达到保留阈值，已停止实时更新；已显示结果可能过时，最后保存索引仍保留。新的实时查询不可用；未自动清除旧索引，也不会自动恢复。"),"snapshot_budget_unknown"|"snapshot_budget_policy_changed"|"snapshot_budget_witness_mismatch"=>Some("快照预算状态无法确认，已停止实时更新；已显示结果可能过时，最后保存索引仍保留。新的实时查询不可用，需检查后另行恢复；不会自动清除旧索引。"),_=>None}}
#[cfg(test)]mod snapshot_budget_status_tests{use super::*;
 #[test]fn exact_budget_failures_explain_stop_without_claiming_reclamation(){for code in ["snapshot_write_budget_exceeded","snapshot_volume_free_reserve","snapshot_budget_unknown"]{let note=snapshot_budget_failure_notice(code).unwrap();assert!(note.contains("停止实时更新"));assert!(note.contains("过时"));assert!(!note.contains("回收完成"));}}
 #[test]fn unrelated_failures_are_not_mislabelled_as_budget(){assert!(snapshot_budget_failure_notice("checkpoint_failure").is_none());assert!(snapshot_budget_failure_notice("").is_none());}
}

#[cfg(test)]mod snapshot_budget_view_tests{use super::*;
 struct NeverLaunch;impl ApprovalLauncher for NeverLaunch{fn request(&mut self,_:PathBuf,_:Vec<String>)->Result<Receiver<Result<Child,LaunchFailure>>,LaunchFailure>{panic!("ordinary label test must never elevate")}}
 #[test]fn actual_driver_snapshot_displays_stop_and_retention_without_fallback(){let root=fm_platform_windows::locate(&std::env::temp_dir()).unwrap();let bytes=serde_json::to_vec(&serde_json::json!({"SourceId":"owned","Root":root.path})).unwrap();let mut driver=BootstrapDriver::new(CapturedPlan{bytes,source_id:"owned".into(),allow_build:false,allow_restore:false,root},NeverLaunch).unwrap();driver.phase="needs_attention".into();driver.budget_notice=snapshot_budget_failure_notice("snapshot_write_budget_exceeded").map(str::to_owned);let view=driver.view();assert!(view.label.contains("停止实时更新"));assert!(view.label.contains("已显示结果可能过时"));assert!(view.label.contains("最后保存索引仍保留"));assert!(view.label.contains("新的实时查询不可用"));assert!(view.label.contains("不会自动恢复"));assert!(!view.can_start&&!view.can_build);eprintln!("BUDGET_ACTUAL_VIEW {}",view.label);}
}

#[cfg(test)]mod launch_failure_view_tests{use super::*;
 struct NeverLaunch;impl ApprovalLauncher for NeverLaunch{fn request(&mut self,_:PathBuf,_:Vec<String>)->Result<Receiver<Result<Child,LaunchFailure>>,LaunchFailure>{panic!("failure-state tests must never request elevation")}}
 fn driver()->BootstrapDriver<NeverLaunch>{let root=fm_platform_windows::locate(&std::env::temp_dir()).unwrap();let bytes=serde_json::to_vec(&serde_json::json!({"SourceId":"owned","Root":root.path})).unwrap();BootstrapDriver::new(CapturedPlan{bytes,source_id:"owned".into(),allow_build:false,allow_restore:true,root},NeverLaunch).unwrap()}
 #[test]fn actual_receipt_not_started_preserves_detail(){let mut d=driver();let(tx,rx)=std::sync::mpsc::channel();d.pending=Some(rx);assert!(tx.send(Err(LaunchFailure::NotStarted("Windows 1223".into()))).is_ok());let v=d.poll().unwrap();assert!(v.label.contains("Windows 1223"));assert!(v.label.contains("后台未启动"));assert!(!d.launch_unknown);assert!(d.pending.is_none());}
 #[test]fn unknown_receipt_blocks_new_start_without_launcher(){let mut d=driver();let(tx,rx)=std::sync::mpsc::channel();d.pending=Some(rx);assert!(tx.send(Err(LaunchFailure::Unknown("handle_unknown".into()))).is_ok());let v=d.poll().unwrap();assert!(v.label.contains("handle_unknown"));assert!(!v.can_start&&!v.can_build);assert!(!d.actually_closed());let again=d.action(Action::EnableLive).unwrap();assert!(!again.can_start);}
 #[test]fn disconnected_receipt_is_not_reported_as_cancelled(){let mut d=driver();let(tx,rx)=std::sync::mpsc::channel();d.pending=Some(rx);drop(tx);let v=d.poll().unwrap();assert!(v.label.contains("launch_receipt_disconnected"));assert!(v.label.contains("启动结果未知"));assert!(d.launch_unknown);}
 #[test]fn actual_view_explains_compaction_stop_without_claiming_reclaim(){let mut d=driver();d.phase="needs_attention".into();d.budget_notice=snapshot_budget_failure_notice("compaction_needed").map(str::to_owned);let v=d.view();assert!(v.label.contains("实时更新已停止"));assert!(v.label.contains("可能过时"));assert!(v.label.contains("未自动重试或回收"));}
}

// Optional additive fields: old hosts remain unknown, never represented as zero.
fn decode_telemetry(v:&Value)->Telemetry{let allowed=matches!(v["telemetry_scope"].as_str(),Some("ordinary_visible_authorized_counts"|"owner_authorized_volume"));let mem=|key:&str|if allowed{v[key].as_u64()}else{None};Telemetry{stale:false,published_snapshot_bytes:mem("published_snapshot_bytes").filter(|bytes| *bytes > 0),
 managed_memory_budget_bytes:mem("managed_memory_budget_bytes"),peak_managed_heap_sample_bytes:mem("peak_managed_heap_sample_bytes"),last_post_gc_heap_bytes:mem("last_post_gc_heap_bytes"),
 operation_elapsed_ms:if v["ready"]!=true{v["operation_elapsed_ms"].as_u64()}else{None},
 sync_progress_percent:if v["phase"]=="catching_up"{v["sync_progress_percent"].as_u64().filter(|percent|*percent<=100)}else{None},
 sync_idle_ms:if v["phase"]=="catching_up"{v["sync_idle_ms"].as_u64()}else{None},
 scan_heartbeat_age_ms:if v["ready"]!=true{v["scan_heartbeat_age_ms"].as_u64()}else{None},telemetry_scope:v["telemetry_scope"].as_str().filter(|s|matches!(*s,"ordinary_visible_unaggregated"|"ordinary_visible_authorized_counts"|"owner_authorized_volume")).map(str::to_owned),
 indexed_files:if v["ready"]==true{v["indexed_files"].as_u64()}else{None},
 indexed_directories:if v["ready"]==true{v["indexed_directories"].as_u64()}else{None},
 scanned_files:v["scanned_files"].as_u64(),scanned_directories:v["scanned_directories"].as_u64(),
 loaded_index_bytes:v["loaded_index_bytes"].as_u64(),
}}
#[cfg(test)]mod telemetry_tests{use super::*;
 #[test]fn authorized_aggregate_scope_retains_genuine_scan_counts(){let s=decode_telemetry(&serde_json::json!({"ready":false,"telemetry_scope":"ordinary_visible_authorized_counts","scanned_files":125,"scanned_directories":8}));assert_eq!(s.telemetry_scope.as_deref(),Some("ordinary_visible_authorized_counts"));assert_eq!(s.scanned_files,Some(125));assert_eq!(s.scanned_directories,Some(8));assert_eq!(s.indexed_files,None);}
 #[test]fn ordinary_activity_is_not_fabricated_as_counts(){let s=decode_telemetry(&serde_json::json!({"operation_elapsed_ms":1600,"scan_heartbeat_age_ms":24,"telemetry_scope":"ordinary_visible_unaggregated"}));assert_eq!(s.operation_elapsed_ms,Some(1600));assert_eq!(s.scan_heartbeat_age_ms,Some(24));assert_eq!(s.telemetry_scope.as_deref(),Some("ordinary_visible_unaggregated"));assert_eq!(s.scanned_files,None);assert_eq!(s.indexed_files,None);}
 #[test]fn invalid_activity_and_scope_remain_unknown(){let s=decode_telemetry(&serde_json::json!({"operation_elapsed_ms":-1,"scan_heartbeat_age_ms":"42","telemetry_scope":"unexpected"}));assert_eq!(s.operation_elapsed_ms,None);assert_eq!(s.scan_heartbeat_age_ms,None);assert_eq!(s.telemetry_scope,None);}

 #[test]fn absent_or_invalid_totals_are_unknown(){assert_eq!(decode_telemetry(&serde_json::json!({})),Telemetry::default());let s=decode_telemetry(&serde_json::json!({"ready":true,"indexed_files":-1,"scanned_files":"5"}));assert_eq!(s.indexed_files,None);assert_eq!(s.scanned_files,None);}
 #[test]fn zero_is_real_and_not_ready_hides_live_counts(){let s=decode_telemetry(&serde_json::json!({"ready":true,"indexed_files":0,"indexed_directories":3,"scanned_files":7,"scanned_directories":2,"loaded_index_bytes":1024}));assert_eq!(s.indexed_files,Some(0));assert_eq!(s.loaded_index_bytes,Some(1024));let n=decode_telemetry(&serde_json::json!({"ready":false,"indexed_files":5}));assert_eq!(n.indexed_files,None);}
}

#[cfg(test)]mod cancelled_bootstrap_tests {
 use std::os::windows::process::CommandExt;
 use super::*;
 struct NeverLaunch;
 impl ApprovalLauncher for NeverLaunch{fn request(&mut self,_:PathBuf,_:Vec<String>)->Result<Receiver<Result<Child,LaunchFailure>>,LaunchFailure>{panic!("no UAC")}}
 #[test]#[ignore="explicit bundled helper; ordinary bootstrap only, no plan or indexing"]
 fn cancel_before_receipt_aborts_exact_child_without_bootstrap_plan(){
  let helper=PathBuf::from(std::env::var_os("FM_LIVE_CANCEL_HELPER").expect("trusted helper path"));
  assert!(helper.starts_with(r"C:\FilesMate-QA\development\Lertaro-upstream-feasibility"));
  assert_eq!(helper.file_name().unwrap(),"FilesMate.Lertaro.LiveHost.exe");
  let identity=bootstrap_identity::LaunchIdentity{ordinary_pid:std::process::id(),bootstrap:guid().unwrap(),query:guid().unwrap(),control:guid().unwrap(),nonce:guid().unwrap(),incarnation:1};
  let(_,args)=identity.command(&std::env::current_exe().unwrap()).unwrap();
  let root=fm_contracts::LocatedFile{id:fm_contracts::FileId{volume:1,object:5},path:r"Q:\".into()};
  let bytes=serde_json::to_vec(&serde_json::json!({"SourceId":"a".repeat(32),"Root":root.path})).unwrap();
  let mut driver=BootstrapDriver::new(CapturedPlan{bytes,source_id:"a".repeat(32),allow_build:true,allow_restore:false,root},NeverLaunch).unwrap();
  let child=std::process::Command::new(helper).args(args).creation_flags(0x08000000).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
  driver.identity=Some(identity);let(tx,rx)=std::sync::mpsc::channel();driver.pending=Some(rx);
  driver.interrupt.store(true,std::sync::atomic::Ordering::Release);driver.action(Action::Cancel).unwrap();tx.send(Ok(child.into())).unwrap();
  let start=std::time::Instant::now();while !driver.actually_closed(){let _=driver.poll();assert!(start.elapsed()<Duration::from_secs(8),"exact child must close promptly");std::thread::sleep(Duration::from_millis(20));}
  assert!(driver.running.is_none());assert!(driver.stop_requested);assert!(!driver.launch_unknown);
 }
}

#[cfg(test)]mod consumed_plan_tests{
 use super::*;
 struct Never;impl ApprovalLauncher for Never{fn request(&mut self,_:PathBuf,_:Vec<String>)->Result<Receiver<Result<Child,LaunchFailure>>,LaunchFailure>{panic!("consumed plan must never launch")}}
 fn driver()->BootstrapDriver<Never>{let root=fm_platform_windows::locate(&std::env::temp_dir()).unwrap();let bytes=serde_json::to_vec(&serde_json::json!({"SourceId":"consumed-test","Root":root.path})).unwrap();BootstrapDriver::new(CapturedPlan{bytes,source_id:"consumed-test".into(),allow_build:true,allow_restore:true,root},Never).unwrap()}
 #[test]fn stopped_consumed_plan_rejects_build_and_restore_without_launch(){let mut d=driver();d.plan_consumed=true;d.phase="closed".into();let s=d.view();assert!(!s.can_build&&!s.can_start);assert!(s.label.contains("更新会话已结束"));assert!(d.action(Action::Build).is_err());assert!(d.action(Action::EnableLive).is_err());assert!(d.actually_closed());}
 #[test]fn cancel_before_any_start_keeps_unconsumed_plan_retryable(){let mut d=driver();d.action(Action::Cancel).unwrap();assert!(!d.plan_consumed);assert!(d.view().can_build&&d.view().can_start);assert!(d.actually_closed());}
 #[test]fn uncertain_start_is_consumed_even_without_saved_startup_seed(){let mut d=driver();d.plan_consumed=true;d.phase="needs_attention".into();d.publication_warning=Some("Start acknowledgement unknown".into());assert!(!d.view().can_build&&!d.view().can_start);assert!(d.action(Action::Build).is_err());}
}

#[cfg(test)]mod ux_memory_visibility{use super::*;#[test]fn unknown_or_unapproved_budget_never_means_zero(){let mut v=serde_json::json!({"managed_memory_budget_bytes":17,"last_post_gc_heap_bytes":0});assert_eq!(decode_telemetry(&v).managed_memory_budget_bytes,None);v["telemetry_scope"]="ordinary_visible_authorized_counts".into();let t=decode_telemetry(&v);assert_eq!(t.managed_memory_budget_bytes,Some(17));assert_eq!(t.peak_managed_heap_sample_bytes,None);assert_eq!(t.last_post_gc_heap_bytes,Some(0));}}

fn stable_stop_eligible(user_stop:bool,parent_exit:bool,success:bool,served:bool,factory_failed:bool,diagnostic:bool)->bool{
 user_stop && !parent_exit && success && served && !factory_failed && !diagnostic
}
#[cfg(test)]mod explicit_stop_handoff_tests{
 use super::stable_stop_eligible;
 #[test]fn only_explicit_successful_stop_after_query_readiness_is_handed_off(){
  for mask in 0..64 {let b=|i:usize|mask&(1i32<<i)!=0;let actual=stable_stop_eligible(b(0),b(1),b(2),b(3),b(4),b(5));assert_eq!(actual,mask==13,"{mask}");}
 }
}

#[cfg(test)]mod pending_query_display_tests{
 use super::*;
 struct NeverLaunch;
 impl ApprovalLauncher for NeverLaunch{fn request(&mut self,_:PathBuf,_:Vec<String>)->Result<Receiver<Result<Child,LaunchFailure>>,LaunchFailure>{panic!("display-only test")}}
 #[test]fn observed_without_a_query_route_is_not_reported_as_live(){
  let root=fm_contracts::LocatedFile{id:fm_contracts::FileId{volume:1,object:5},path:"C:/".into()};
  let bytes=serde_json::to_vec(&serde_json::json!({"SourceId":"fixture","Root":root.path})).unwrap();
  let mut driver=BootstrapDriver::new(CapturedPlan{bytes,source_id:"fixture".into(),allow_build:false,allow_restore:false,root},NeverLaunch).unwrap();
  driver.phase="observing".into();assert_eq!(driver.view().label,"实时查询尚未接入");
 }
}
