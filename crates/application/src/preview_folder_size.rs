//! Preview binding over the existing bounded folder worker. No persistent size cache.
use fm_contracts::{Cancel,LocatedFile,Ticket};
pub use fm_directory::folder_size::TerminalObserver;
use fm_directory::folder_size::{self as sizes,Binding,Failure,Stage,Measurement,Observation,Response,Request,Mode,Limits};
use std::{path::PathBuf,sync::mpsc::{Receiver,TryRecvError}};
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Key{pub file:LocatedFile,pub ticket:Ticket,pub revision:u64}
pub struct Update{pub measurement:Measurement,pub terminal:bool}
pub struct Job{id:u64,pub key:Key,cancel:Cancel,reply:Receiver<Response>,progress:Observation,last:Option<(u64,u64,u64,u64,u64)>}
impl Job{
 pub fn start(id:u64,key:Key,excluded:Vec<PathBuf>)->Result<Self,Failure>{Self::start_with_terminal(id,key,excluded,None)}
 pub fn start_with_terminal(id:u64,key:Key,excluded:Vec<PathBuf>,terminal:Option<sizes::TerminalObserver>)->Result<Self,Failure>{
  let cancel=Cancel::default();let binding=Binding{ticket:key.ticket,revision:key.revision};
  let client=sizes::Client::shared()?;let request=Request{id,binding,mode:Mode::Single,directories:vec![key.file.clone()],limits:Limits::default(),cancel:cancel.clone()};
  let(reply,progress)=if let Some(terminal)=terminal{client.submit_observed_terminal(request,excluded,terminal)?}else{client.submit_observed(request,excluded)?};
  Ok(Self{id,key,cancel,reply,progress,last:None})
 }
 pub fn cancel(&self){self.cancel.cancel();}
 pub fn poll(&mut self)->Result<Option<Update>,Failure>{
  match self.reply.try_recv(){
   Ok(mut r)=>{
    if r.id!=self.id||r.binding!= (Binding{ticket:self.key.ticket,revision:self.key.revision})||r.measurements.len()!=1||r.measurements[0].directory!=self.key.file{return Err(Failure::product(Stage::Response,Some(&self.key.file.path),"预览统计结果的目录、版本或请求不匹配"));}
    return Ok(Some(Update{measurement:r.measurements.remove(0),terminal:true}));
   },
   Err(TryRecvError::Disconnected)=>return Err(Failure::product(Stage::Worker,Some(&self.key.file.path),"预览统计工作服务已停止")),
   Err(TryRecvError::Empty)=>{}
  }
  if let Some(m)=self.progress.latest(){
   if m.directory!=self.key.file{return Err(Failure::product(Stage::Response,Some(&self.key.file.path),"预览统计进度目录不匹配"));}
   let stamp=(m.bytes,m.files,m.directories,m.skipped_links,m.issues);if self.last!=Some(stamp){self.last=Some(stamp);return Ok(Some(Update{measurement:m,terminal:false}));}
  }Ok(None)
 }
}
impl Drop for Job{fn drop(&mut self){self.cancel();}}
/// Volume infrastructure is deliberately excluded, never explored to obtain a "total".
pub fn protected_paths(file:&LocatedFile)->Vec<PathBuf>{
 let Some(root)=file.path.ancestors().last()else{return vec![]};
 ["System Volume Information","$RECYCLE.BIN","Recovery","Config.Msi"].into_iter().map(|n|root.join(n)).collect()
}
