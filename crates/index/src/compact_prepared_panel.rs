//! Private prepared compact panels. Ready and promotion are separate real results.
//! The target native instance remains held until promotion/cancellation, never reopened.
use super::*;
use crate::compact_read_session::SessionCapability;
use fm_platform_windows::prepared_directory::{prepare_directory,PreparedDirectory};

#[derive(Debug)]pub struct PreparedReady {pub ticket:Ticket,pub epoch:u64,pub nonce:u64,pub root:LocatedFile,_seal:()}
#[derive(Debug)]pub struct PreparedCommitAck {pub ticket:Ticket,pub epoch:u64,pub nonce:u64,pub root:LocatedFile,_seal:()}
pub(in crate::compact_runtime_router) struct Prepare {
 admission:Arc<Admission>,nonce:u64,path:PathBuf,expected:Option<FileId>,scope:Scope,
 cancel:Cancel,output:SyncSender<DirectoryUpdate>,query_generation:u64,options:ViewOptions,
 reply:SyncSender<Result<PreparedReady,String>>,
}
pub(in crate::compact_runtime_router) struct Commit {admission:Arc<Admission>,nonce:u64,reply:SyncSender<Result<PreparedCommitAck,String>>}
pub(in crate::compact_runtime_router) struct Prepared {
 // Native pins drop before their internal ReadGuard. No SourceSession scope escapes.
 target:PreparedDirectory,source:SessionCapability,cache_cancel:Cancel,
 admission:Arc<Admission>,nonce:u64,cancel:Cancel,output:SyncSender<DirectoryUpdate>,
 query_generation:u64,options:ViewOptions,request:QueryRequest,
}
impl Client {
 pub fn prepare_search_for(&self,cap:&SessionCap,nonce:u64,path:PathBuf,expected:Option<FileId>,scope:Scope,
  cancel:Cancel,reply:SyncSender<DirectoryUpdate>,query_generation:u64,options:ViewOptions)
  ->Result<Receiver<Result<PreparedReady,String>>,RetireError>{
  if !self.scoped||nonce==0{return Err(RetireError::Rejected("Prepared search requires scoped client and nonzero nonce".into()))}
  let _lock=self.admissions.state.lock().map_err(|e|RetireError::Rejected(error(e)))?;
  self.admissions.valid(cap).map_err(RetireError::Rejected)?;
  if cap.inner.submitted.load(Ordering::Acquire){return Err(RetireError::Rejected("Compact capability already submitted".into()))}
  if self.stop.load(Ordering::Acquire){return Err(RetireError::Disconnected)}
  let mut output_slot=cap.inner.reply.lock().map_err(|e|RetireError::Rejected(error(e)))?;
  let(tx,rx)=mpsc::sync_channel(1);let output=reply.clone();
  self.tx.try_send(Input::Prepare(Prepare{admission:cap.inner.clone(),nonce,path,expected,scope,cancel,
   output:reply,query_generation,options,reply:tx})).map_err(|e|match e{mpsc::TrySendError::Full(_)=>RetireError::Full,mpsc::TrySendError::Disconnected(_)=>RetireError::Disconnected})?;
  *output_slot=Some(output);
  cap.inner.submitted.store(true,Ordering::Release);Ok(rx)
 }
 pub fn try_commit_prepared(&self,cap:&SessionCap,nonce:u64)->Result<Receiver<Result<PreparedCommitAck,String>>,RetireError>{
  let _lock=self.admissions.state.lock().map_err(|e|RetireError::Rejected(error(e)))?;
  self.admissions.valid(cap).map_err(RetireError::Rejected)?;
  if self.stop.load(Ordering::Acquire){return Err(RetireError::Disconnected)}
  let(tx,rx)=mpsc::sync_channel(1);
  self.control.try_send(Control::CommitPrepared(Commit{admission:cap.inner.clone(),nonce,reply:tx})).map_err(|e|match e{mpsc::TrySendError::Full(_)=>RetireError::Full,mpsc::TrySendError::Disconnected(_)=>RetireError::Disconnected})?;Ok(rx)
 }
}
impl Prepared {
 fn valid(&self)->Result<(),String>{
  if self.admission.is_revoked()||self.cancel.is_cancelled()||self.source.is_cancelled()||self.cache_cancel.is_cancelled(){return Err("Prepared compact target cancelled".into())}
  self.target.verify().map_err(error)
 }
}
impl Actor {
 pub(in crate::compact_runtime_router) fn prepare_panel(&mut self,p:Prepare){
  // Serialize against submit/revoke before observing producer state.
  if let Some(owner)=p.admission.owner.upgrade(){if owner.state.lock().is_err(){let _=p.reply.try_send(Err("Compact admission lock poisoned".into()));return}}
  let result=(||->Result<Prepared,String>{
   if self.stopped||self.closing.is_some()||p.admission.is_revoked()||p.cancel.is_cancelled(){return Err("Prepared compact target unavailable or cancelled".into())}
   if self.prepared_panels.len()+self.panels.len()>=DIRECTORY_PANELS{return Err("Compact active/prepared panel capacity exhausted".into())}
   if self.panels.contains_key(&p.admission.ticket.session)||self.prepared_panels.values().any(|x|x.admission.ticket.session==p.admission.ticket.session){return Err("Prepared compact wire session already exists".into())}
   check_query_support(&self.root,&p.path,p.expected,p.scope,&p.options).map_err(|e|format!("{e:?}"))?;
   let request=request(&p.options,p.scope,&p.path)?; // captures calendar, compiles full plan even without a token
   let source=self.session.capability().ok_or("Prepared source is paused")?;
   let cache_cancel=self.session.with_source(&source,|s,cancel|{
    if cancel.is_cancelled()||s.cache_guard.cancel.is_cancelled(){return Err("Prepared source/cache cancelled".into())}
    Ok(s.cache_guard.cancel.clone())
   })?;
   // Actual target read authority and identity, not publisher-root metadata alone.
   let target=prepare_directory(&p.path,p.expected,&p.cancel).map_err(error)?;
   if !target.entry().is_dir||target.entry().is_link{return Err("Prepared search target is not a plain directory".into())}
   // Reuse the established source/cache cancellation and terminal-storage classification.
   self.query_with_cancel(&request,p.cancel.clone()).map_err(|e|match e{QueryFailure::Paused=>"Prepared query paused".into(),QueryFailure::Failure(e)=>e})?;
   let prepared=Prepared{target,source,cache_cancel,admission:p.admission.clone(),nonce:p.nonce,
    cancel:p.cancel.clone(),output:p.output.clone(),query_generation:p.query_generation,options:p.options.clone(),request};
   prepared.valid()?;Ok(prepared)
  })();
  match result{
   Err(e)=>{let _=p.reply.try_send(Err(e));},
   Ok(prepared)=>{
    let receipt=PreparedReady{ticket:p.admission.ticket,epoch:p.admission.epoch,nonce:p.nonce,root:prepared.target.entry().file.clone(),_seal:()};
    self.prepared_panels.insert(p.admission.epoch,prepared);
    if p.reply.try_send(Ok(receipt)).is_err(){self.prepared_panels.remove(&p.admission.epoch);}
   }
  }
 }
 pub(in crate::compact_runtime_router) fn commit_prepared_panel(&mut self,c:Commit){
  if let Some(owner)=c.admission.owner.upgrade(){if owner.state.lock().is_err(){let _=c.reply.try_send(Err("Compact admission lock poisoned".into()));return}}
  let result=(||->Result<PreparedCommitAck,String>{
   let p=self.prepared_panels.get(&c.admission.epoch).ok_or("Prepared target no longer exists")?;
   if !Arc::ptr_eq(&p.admission,&c.admission)||p.nonce!=c.nonce{return Err("Prepared target cap/nonce mismatch".into())}
   if self.stopped||self.closing.is_some()||self.session.release_requested(){return Err("Prepared owner is closing or released".into())}
   p.valid()?;
   // A SourceSession capability cannot survive a release/reactivation as authority.
   self.session.with_source(&p.source,|s,cancel|{
    if cancel.is_cancelled()||s.cache_guard.cancel.is_cancelled(){return Err("Prepared source/cache cancelled before commit".into())}Ok(())
   })?;
   if self.panels.contains_key(&c.admission.ticket.session){return Err("Prepared wire session already active".into())}
   let p=self.prepared_panels.remove(&c.admission.epoch).unwrap();p.valid()?;
   let root=p.target.entry().file.clone();let ticket=c.admission.ticket;
   self.pending.bind(ticket,Some(&p.admission));
   self.panels.insert(ticket.session,SearchPanel{admission_epoch:Some(c.admission.epoch),_admission_guard:Some(p.admission),
    total_binding:None,token:None,selection:SelectionState::default(),options:p.options,restore:None,ticket,
    query_generation:p.query_generation,request:p.request,cancel:p.cancel,reply:p.output,revision:0,total:0,pending_view:None,pending_error:None,
    #[cfg(feature="experimental-compact-hot-display")] pending_view_fence:None});
   // p.target drops here only after promotion; no second native open and no permanent lock.
   self.dirty=true;
   Ok(PreparedCommitAck{ticket,epoch:c.admission.epoch,nonce:c.nonce,root,_seal:()})
  })();
  // This receipt follows actual promotion, not acceptance of its control command.
  let _=c.reply.try_send(result);
 }
 pub(in crate::compact_runtime_router) fn release_cancelled_prepared(&mut self){
  let all=self.stopped||self.closing.is_some()||self.session.release_requested();
  self.prepared_panels.retain(|_,p|!all&&!p.admission.is_revoked()&&!p.cancel.is_cancelled()&&!p.source.is_cancelled()&&!p.cache_cancel.is_cancelled()&&!p.target.cancelled());
 }
}
