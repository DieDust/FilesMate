//! Small per-view state; every open/refresh has a new source ticket, no cross-open cache.
use crate::*;
use fm_application::{preview_folder_size::{Job,Key},folder_sizes::{Measurement,Status}};
#[derive(Default)]pub(crate)struct State{
 pub key:Option<Key>,pub id:u64,pub task:Option<Task<()>>,job:Option<Job>,pub measurement:Option<Measurement>,pub running:bool,pub cancelling:bool,error:Option<String>,
}
impl State{
 pub fn clear(&mut self){if let Some(j)=self.job.take(){j.cancel();}self.task=None;self.key=None;self.measurement=None;self.running=false;self.cancelling=false;self.error=None;}
 pub fn begin(&mut self,file:LocatedFile,ticket:Ticket,revision:u64)->bool{
  let key=Key{file,ticket,revision};if self.key.as_ref()==Some(&key){return false;}self.clear();self.id=next();self.key=Some(key.clone());
  let root=fm_contracts::path_key(&key.file.path);let excluded=fm_application::preview_folder_size::protected_paths(&key.file).into_iter().filter(|p|{let p=fm_contracts::path_key(p);p==root||p.starts_with(&(root.clone()+"005c"))||root.starts_with(&(p+"005c"))}).collect();
  let observed_key=key.clone();let id=self.id;
  let terminal:fm_application::preview_folder_size::TerminalObserver=std::sync::Arc::new(move|response|{
   let bound=response.id==id&&response.binding.ticket==observed_key.ticket&&response.binding.revision==observed_key.revision&&response.measurements.len()==1&&response.measurements[0].directory==observed_key.file;
   if !bound{return;}let m=&response.measurements[0];
   record(serde_json::json!({"event":"folder_preview_worker_terminal","id":id,"file":m.directory,"ticket":observed_key.ticket,"revision":observed_key.revision,"bytes":m.bytes,"files":m.files,"directories":m.directories,"status":format!("{:?}",m.status),"read_scope_ended":true}));
  });
  match Job::start_with_terminal(self.id,key.clone(),excluded,Some(terminal)){
   Ok(job)=>{self.job=Some(job);self.running=true;},Err(e)=>self.error=Some(e.to_string()),
  }
  record(serde_json::json!({"event":"folder_preview_started","id":self.id,"file":key.file,"ticket":key.ticket,"revision":key.revision,"queued":self.running,"error":self.error}));self.running
 }
 pub fn cancel(&mut self){if let Some(job)=&self.job{job.cancel();self.cancelling=true;record(serde_json::json!({"event":"folder_preview_cancel_requested","id":self.id,"key":self.key.as_ref().map(|k|(&k.file,k.ticket,k.revision))}));}}
 pub fn step(&mut self)->bool{
  let Some(job)=&mut self.job else{return false;};match job.poll(){
   Ok(Some(update))=>{let m=update.measurement;record(serde_json::json!({"event":"folder_preview_progress","id":self.id,"file":m.directory,"ticket":self.key.as_ref().map(|k|k.ticket),"revision":self.key.as_ref().map(|k|k.revision),"bytes":m.bytes,"files":m.files,"directories":m.directories,"links_skipped":m.skipped_links,"issues":m.issues,"status":format!("{:?}",m.status),"terminal":update.terminal,"problems":m.problems.iter().map(|p|serde_json::json!({"kind":format!("{:?}",p.kind),"stage":format!("{:?}",p.stage),"path":p.path,"raw_os_error":p.os_code,"message":p.message})).collect::<Vec<_>>()}));self.measurement=Some(m);if update.terminal{self.running=false;self.job=None;}true},
   Ok(None)=>false,Err(e)=>{self.error=Some(e.to_string());self.running=false;self.job=None;true}
  }
 }

 pub fn label(&self)->String{
  if self.key.is_none(){return String::new();}
  if self.error.is_some(){return fm_settings::localization::tr("大小统计未完成").into();}
  let Some(m)=&self.measurement else{return if self.cancelling{fm_settings::localization::tr("正在取消统计…")}else{fm_settings::localization::tr("大小：等待后台统计…")}.into();};
  let size=crate::columns::format_size(m.bytes);let counts=fm_settings::localization::format("{} 个文件 · {} 个子文件夹", &[("0", (m.files).to_string()), ("1", (m.directories.saturating_sub(1)).to_string())]);
  if self.running{return fm_settings::localization::format("{}：已统计 {size} · {counts}", &[("0", (if self.cancelling{fm_settings::localization::tr("正在取消统计")}else{fm_settings::localization::tr("正在统计")}).to_string()), ("size", size.to_string()), ("counts", counts.to_string())]);}
  match &m.status{
   Status::Complete if m.issues==0&&m.skipped_links==0=>fm_settings::localization::format("总大小（含子目录）：{size} · {counts}", &[("size", size.to_string()), ("counts", counts.to_string())]),
   Status::Cancelled if m.files>0||m.bytes>0=>fm_settings::localization::format("统计已取消：已统计 {size}（未完成） · {counts}", &[("size", size.to_string()), ("counts", counts.to_string())]),
   Status::Cancelled=>fm_settings::localization::tr("统计已取消（未完成）").into(),
   Status::Failed(e) if e.os_code.is_some_and(|code|matches!(code,5|32))=>fm_settings::localization::tr("大小：无法访问").into(),
   Status::Failed(_)=>fm_settings::localization::tr("大小统计未完成").into(),
   _ if m.files>0||m.bytes>0=>fm_settings::localization::format("已统计 {size}（不完整） · {counts}", &[("size", size.to_string()), ("counts", counts.to_string())]),
   _=>fm_settings::localization::tr("大小未完整统计").into(),
  }
 }
 pub fn accessible_label(&self)->String{
  let label=self.label();self.measurement.as_ref().filter(|m|
   m.files>0||m.bytes>0||(matches!(m.status,Status::Complete)&&m.issues==0&&m.skipped_links==0))
   .map_or(label.clone(),|m|fm_settings::localization::format("{label} · 原始字节 {} B", &[("label", label.to_string()), ("0", (m.bytes).to_string())]))
 }

}
impl Drop for State{fn drop(&mut self){if let Some(j)=&self.job{j.cancel();}}}

#[cfg(test)]mod quiet169_tests{
 use super::*;use fm_application::folder_sizes::{Failure,Stage};
 fn state(status:Status,bytes:u64,files:u64)->State{
  let file=LocatedFile{id:FileId{volume:1,object:2},path:std::path::PathBuf::from("E:/owned")};
  let key=Key{file:file.clone(),ticket:Ticket{session:7,lane:Lane::Preview,generation:1},revision:1};
  let m=Measurement{directory:file,bytes,files,directories:1,skipped_links:0,issues:0,problems:vec![],status};
  let mut state=State::default();state.key=Some(key);state.measurement=Some(m);state
 }
 #[test]fn protected_skip_never_claims_zero_total_or_prints_policy_path(){
  let mut s=state(Status::Partial,0,0);let m=s.measurement.as_mut().unwrap();m.issues=1;
  m.problems.push(Failure::product(Stage::Request,Some(std::path::Path::new("C:/Recovery")),"按统计策略跳过此路径；未读取其内容"));
  assert_eq!(s.label(),"大小未完整统计");assert!(!s.accessible_label().contains("0 B"));assert!(!s.label().contains("Recovery"));
 }
 #[test]fn partial_data_keeps_accurate_observations_but_not_total(){
  let s=state(Status::Partial,1024,3);let text=s.label();assert!(text.contains("1 KB"));assert!(text.contains("不完整"));assert!(text.contains("3 个文件"));assert!(!text.contains("总大小"));assert!(s.accessible_label().contains("1024 B"));
 }
 #[test]fn truly_empty_complete_folder_keeps_known_zero(){let s=state(Status::Complete,0,0);assert!(s.label().contains("总大小"));assert!(s.label().contains("0 B"));}
 #[test]fn real_native_denial_is_distinct_from_product_or_unknown_failure(){
  let denied=Failure::native(Stage::Enumerate,None,std::io::Error::from_raw_os_error(5));assert_eq!(state(Status::Failed(denied),0,0).label(),"大小：无法访问");
  let product=Failure::product(Stage::Worker,None,"os error 5 in unrelated prose");assert_eq!(state(Status::Failed(product),0,0).label(),"大小统计未完成");
 }
 #[test]fn progress_and_cancellation_remain_explicit(){
  let mut s=state(Status::Complete,1024,1);s.running=true;assert!(s.label().starts_with("正在统计"));assert!(!s.label().contains("总大小"));s.cancelling=true;assert!(s.label().starts_with("正在取消统计"));
  s.running=false;s.measurement.as_mut().unwrap().status=Status::Cancelled;assert!(s.label().contains("已取消"));assert!(s.label().contains("未完成"));
 }
}
