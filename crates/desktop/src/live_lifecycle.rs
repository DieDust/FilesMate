//! Ordinary application lifecycle, independent of page/query lifetime.
//! No OS launch implementation in this contract. Only the injected launcher may
//! request the supported approval flow; SourceRecord never supplies a command.
use std::path::{Path,PathBuf};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum Phase{Snapshot,AwaitingPermission,Connected,Verifying,Restoring,Building,Persisting,CatchingUp,Observing,NeedsAttention,Closing,Closed}
impl Phase{pub fn label(self)->&'static str{match self{Self::Snapshot=>"快照可搜索，尚未启用实时更新",Self::AwaitingPermission=>"等待启用实时索引的授权",Self::Connected=>"已连接，索引尚未就绪",Self::Verifying=>"正在校验来源",Self::Restoring=>"正在恢复索引",Self::Building=>"正在建立索引",Self::Persisting=>"正在保存检查点",Self::CatchingUp=>"正在追赶文件变更",Self::Observing=>"实时索引可查询",Self::NeedsAttention=>"索引需要检查，未自动重建",Self::Closing=>"正在关闭，等待后台实际退出",Self::Closed=>"实时索引已停止"}}}
#[derive(Clone,Copy,Debug)]pub enum Action{SelectRecord,OpenFolder,OpenSearch,CloseSearch,EnableLive,Build,Cancel,Stop,ParentExit}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum Control{Status=1,Start=2,Stop=3,Cancel=4}
#[derive(Clone,Debug,PartialEq,Eq)]pub struct Binding{pub pid:u32,pub creation_time:u64,pub source_id:String,pub incarnation:u64,pub nonce:[u8;16],pub query_pipe:String,pub control_pipe:String}
pub struct LaunchRequest{pub helper:PathBuf,pub record:PathBuf,pub build:bool,pub incarnation:u64}
pub trait Launcher{fn request(&mut self,request:LaunchRequest)->Result<(),String>;}
pub struct Broker{pub phase:Phase,pub binding:Option<Binding>,next:u64,expected:u64,start_sent:bool,stop_requested:bool,parent_exiting:bool,pub failure:Option<String>}
impl Default for Broker{fn default()->Self{Self{phase:Phase::Snapshot,binding:None,next:0,expected:0,start_sent:false,stop_requested:false,parent_exiting:false,failure:None}}}
impl Broker{
 pub fn action(&mut self,action:Action,launcher:&mut impl Launcher,application:&Path,record:&Path)->Result<Option<Control>,String>{
  match action{
   Action::SelectRecord|Action::OpenFolder|Action::OpenSearch|Action::CloseSearch=>Ok(None),
   Action::EnableLive|Action::Build=>{
    if self.parent_exiting||!matches!(self.phase,Phase::Snapshot|Phase::Closed){return Ok(None)}
    if !application.is_absolute()||!record.is_absolute(){return Err("来源路径必须为绝对路径".into())}
    let helper=application.parent().ok_or("应用目录不可用")?.join("companions").join("lertaro-live").join("FilesMate.Lertaro.LiveHost.exe");
    self.next=self.next.checked_add(1).ok_or("索引会话已耗尽")?;self.expected=self.next;self.phase=Phase::AwaitingPermission;self.stop_requested=false;self.start_sent=false;self.failure=None;
    if let Err(e)=launcher.request(LaunchRequest{helper,record:record.into(),build:matches!(action,Action::Build),incarnation:self.expected}){self.failure=Some(e);self.stop_requested=true;self.phase=Phase::NeedsAttention;}
    Ok(None)
   },
   Action::Cancel|Action::Stop|Action::ParentExit=>{
    if matches!(action,Action::ParentExit){self.parent_exiting=true;}
    if matches!(self.phase,Phase::Snapshot|Phase::Closed){return Ok(None)}
    self.stop_requested=true;self.phase=Phase::Closing;
    Ok(self.binding.as_ref().map(|_|if matches!(action,Action::Cancel){Control::Cancel}else{Control::Stop}))
   }
  }
 }
 /// Only after live control Status authenticates PID/creation-time, nonce, incarnation and source ID.
 /// Stdout ready alone is insufficient. Control handshake is bounded separately from restore.
 pub fn connected(&mut self,binding:Binding)->Result<Control,String>{
  if binding.pid==0||binding.creation_time==0||binding.source_id.is_empty()||binding.query_pipe==binding.control_pipe||binding.incarnation!=self.expected||self.binding.is_some()||!matches!(self.phase,Phase::AwaitingPermission|Phase::Closing|Phase::NeedsAttention){return Err("过期或不匹配的索引连接".into())}
  self.binding=Some(binding);if self.stop_requested{self.phase=Phase::Closing;return Ok(Control::Stop)}
  self.phase=Phase::Connected;self.start_sent=true;Ok(Control::Start)
 }
 pub fn status(&mut self,incarnation:u64,phase:Phase,can_query:bool)->Result<(),String>{
  if !self.binding.as_ref().is_some_and(|b|b.incarnation==incarnation){return Err("旧索引状态已丢弃".into())}
  if self.stop_requested{self.phase=Phase::Closing;return Ok(())}
  if phase==Phase::Observing&&!can_query{self.phase=Phase::NeedsAttention;return Ok(())}
  if matches!(phase,Phase::Snapshot|Phase::AwaitingPermission){return Err("无效后台阶段".into())}
  // Endpoint Closed does not prove helper process exited.
  self.phase=if phase==Phase::Closed{Phase::Closing}else{phase};Ok(())
 }
 pub fn can_query(&self)->bool{self.phase==Phase::Observing&&!self.stop_requested}
 pub fn actual_exit(&mut self,pid:u32,creation_time:u64,incarnation:u64)->Result<(),String>{if self.binding.as_ref().map(|b|(b.pid,b.creation_time,b.incarnation))!=Some((pid,creation_time,incarnation)){return Err("旧进程退出事件已丢弃".into())}self.binding=None;self.phase=Phase::Closed;Ok(())}
 pub fn permission_declined(&mut self,inc:u64)->Result<(),String>{if inc!=self.expected||self.binding.is_some(){return Err("旧授权结果已丢弃".into())}self.phase=Phase::Closed;Ok(())}
}
#[cfg(test)]mod tests{
 use super::*;#[derive(Default)]struct Mock{calls:Vec<LaunchRequest>}impl Launcher for Mock{fn request(&mut self,r:LaunchRequest)->Result<(),String>{self.calls.push(r);Ok(())}}
 fn act(b:&mut Broker,m:&mut Mock,a:Action)->Option<Control>{b.action(a,m,&std::env::temp_dir().join("owned-app.exe"),&std::env::temp_dir().join("owned-source.json")).unwrap()}
 fn binding()->Binding{Binding{pid:9,creation_time:77,source_id:"owned-source".into(),incarnation:1,nonce:[7;16],query_pipe:"query".into(),control_pipe:"control".into()}}
 #[test]fn browsing_selection_and_page_close_never_launch(){let(mut b,mut m)=(Broker::default(),Mock::default());for a in[Action::SelectRecord,Action::OpenFolder,Action::OpenSearch,Action::CloseSearch]{assert_eq!(act(&mut b,&mut m,a),None)}assert!(m.calls.is_empty());}
 #[test]fn explicit_start_once_connected_not_ready(){let(mut b,mut m)=(Broker::default(),Mock::default());act(&mut b,&mut m,Action::EnableLive);act(&mut b,&mut m,Action::Build);assert_eq!(m.calls.len(),1);assert_eq!(b.connected(binding()).unwrap(),Control::Start);assert!(!b.can_query());assert!(b.connected(binding()).is_err());b.status(1,Phase::Restoring,false).unwrap();assert!(!b.can_query());b.status(1,Phase::Observing,true).unwrap();assert!(b.can_query());assert_eq!(act(&mut b,&mut m,Action::CloseSearch),None);assert!(b.can_query());}
 #[test]fn pending_cancel_stops_late_connection_not_start(){let(mut b,mut m)=(Broker::default(),Mock::default());act(&mut b,&mut m,Action::Build);act(&mut b,&mut m,Action::Cancel);assert_eq!(b.connected(binding()).unwrap(),Control::Stop);b.status(1,Phase::Observing,true).unwrap();assert!(!b.can_query());b.status(1,Phase::Closed,false).unwrap();assert_eq!(b.phase,Phase::Closing);b.actual_exit(9,77,1).unwrap();assert_eq!(b.phase,Phase::Closed);}
 #[test]fn parent_exit_never_restarts_and_old_exit_rejected(){let(mut b,mut m)=(Broker::default(),Mock::default());act(&mut b,&mut m,Action::Build);b.connected(binding()).unwrap();assert_eq!(act(&mut b,&mut m,Action::ParentExit),Some(Control::Stop));assert!(b.actual_exit(8,77,1).is_err());assert!(b.actual_exit(9,76,1).is_err());assert!(b.actual_exit(9,77,0).is_err());b.actual_exit(9,77,1).unwrap();act(&mut b,&mut m,Action::EnableLive);assert_eq!(m.calls.len(),1);}
 #[test]fn failure_never_automatically_rebuilds(){let(mut b,mut m)=(Broker::default(),Mock::default());act(&mut b,&mut m,Action::Build);b.connected(binding()).unwrap();b.status(1,Phase::NeedsAttention,false).unwrap();act(&mut b,&mut m,Action::OpenSearch);act(&mut b,&mut m,Action::Build);assert_eq!(m.calls.len(),1);assert!(!b.can_query());}
}
