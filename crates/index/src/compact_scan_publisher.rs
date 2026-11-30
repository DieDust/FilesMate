//! Default-disabled, in-memory full-scan writer/publisher. This is not a disk,
//! incremental/USN, IPC, or default product route. Only explicit private scopes
//! are accepted; their captured root identity stays pinned for this lifetime.
use super::*;
use crate::compact_store_bridge::{Limits,PublishedSnapshot,WriteFailure};
use crate::compact_contract_adapter::{CandidatePage,QueryRequest};
use filesmate_compact_index_slice::Token;

#[derive(Clone,Copy,Debug)]
pub(super) enum Start { Automatic, ExplicitRebuild }
#[derive(Clone,Copy,Debug)]
pub(super) enum Mode { Normal, ProvisionalUntilNormalBaseline }
#[derive(Clone,Copy)]
pub(super) struct Budgets {pub batch_rows:usize,pub batch_bytes:usize,pub generation_rows:Option<usize>,pub generation_bytes:Option<usize>}
impl Default for Budgets {fn default()->Self{Self{batch_rows:1024,batch_bytes:MAX_FRAME_BYTES,generation_rows:None,generation_bytes:None}}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Outcome { Ignored, Staged, Published, Deferred, Failed }
struct Stage {snapshot:PublishedSnapshot,rows:usize,bytes:usize,normal:bool,baseline_seen:bool,cancel:Cancel}
pub(super) struct Publisher {
 scope:ReadScope,root:Entry,exclusions:Arc<exclusions::Compiled>,budgets:Budgets,
 epoch:i64,state:LoadState,issues:usize,stage:Option<Stage>,published:Option<PublishedSnapshot>,closed:bool,
 #[cfg(test)] before_publish:Option<Box<dyn FnOnce()>>,
}
impl Publisher {
 pub(super) fn new(scope:ReadScope,root:Entry,exclusions:Arc<exclusions::Compiled>,budgets:Budgets)->Result<Self,String>{
  // Unrouted in-memory prototype only: logical observation budgets, not an RSS cap.
  // Disk publishers keep the shared default None and do not call this constructor.
  let budgets=Budgets{generation_rows:budgets.generation_rows.or(Some(100_000)),generation_bytes:budgets.generation_bytes.or(Some(64*1024*1024)),..budgets};
  if scope.volume_allowed()||scope.inspect_only(){return Err("Experimental publisher requires a private explicit root; persistent storage/USN is not integrated".into())}
  if [budgets.batch_rows,budgets.batch_bytes].contains(&0)||budgets.generation_rows==Some(0)||budgets.generation_bytes==Some(0){return Err("Nonzero publisher budgets required".into())}
  scope.authorize(&root.file.path)?.verify(&root.file).map_err(error)?;
  if !root.is_dir||root.is_link{return Err("Captured traversable root required".into())}
  Ok(Self{scope,root,exclusions,budgets,epoch:0,state:LoadState::Unknown,issues:0,stage:None,published:None,closed:false,#[cfg(test)] before_publish:None})
 }
 pub(super) fn state(&self)->&LoadState{&self.state}
 pub(super) fn closed(&self)->bool{self.closed}
 pub(super) fn token(&self)->Option<Token>{self.published.as_ref().map(PublishedSnapshot::token)}
 pub(super) fn cancel(&self)->Option<Cancel>{self.stage.as_ref().map(|s|s.cancel.clone())}
 pub(super) fn begin(&mut self,epoch:i64,start:Start,mode:Mode)->Result<(),String>{
  if self.closed{return Err("Writer is closed; create a new verified instance".into())}
  if epoch<=self.epoch||epoch<=0{return Err("New scan requires a strictly newer epoch".into())}
  if matches!(start,Start::Automatic)&&(self.stage.is_some()||matches!(self.state,LoadState::Failed(_))){return Err("Automatic scan cannot replace an active or failed generation".into())}
  if let Err(e)=self.scope.authorize(&self.root.file.path).and_then(|l|l.verify(&self.root.file).map_err(error)){
   self.fail(WriteFailure{message:e.clone(),stop_writer:true});return Err(e)
  }
  let snapshot=match PublishedSnapshot::empty(&self.root,epoch){Ok(s)=>s,Err(e)=>{let msg=e.message.clone();self.fail(e);return Err(msg)}};
  if let Some(old)=self.stage.take(){old.cancel.cancel()}
  self.epoch=epoch;self.state=LoadState::Loading;self.issues=0;
  self.stage=Some(Stage{snapshot,rows:0,bytes:0,normal:matches!(mode,Mode::Normal),baseline_seen:matches!(mode,Mode::Normal),cancel:Cancel::default()});Ok(())
 }
 pub(super) fn cancel_current(&mut self)->Outcome{
  let Some(stage)=self.stage.take() else{return Outcome::Ignored};stage.cancel.cancel();self.state=LoadState::Cancelled;self.issues=0;Outcome::Deferred
 }
 fn cancelled(&self)->bool{self.stage.as_ref().is_some_and(|s|s.cancel.is_cancelled())}
 fn fail(&mut self,error:WriteFailure)->Outcome{
  if let Some(s)=self.stage.take(){s.cancel.cancel()}
  self.closed|=error.stop_writer;
  if !matches!(self.state,LoadState::Failed(_)){self.state=LoadState::Failed(error.message);self.issues=self.issues.saturating_add(1)}
  Outcome::Failed
 }
 fn reject(&mut self,message:&str)->Outcome{self.fail(WriteFailure{message:message.into(),stop_writer:false})}
 pub(super) fn accept(&mut self,event:Scan)->Outcome{
  let(root,epoch)=match &event{Scan::Backend{root,epoch,..}|Scan::NormalBaseline{root,epoch}|Scan::Remove{root,epoch,..}|Scan::Batch{root,epoch,..}|Scan::End{root,epoch,..}|Scan::ObservedEnd{root,epoch,..}=>(root,*epoch)};
  if raw(root)!=raw(&self.root.file.path)||epoch!=self.epoch||self.stage.is_none()||self.closed||matches!(self.state,LoadState::Failed(_)){return Outcome::Ignored}
  if self.cancelled(){return self.cancel_current()}
  if let Err(e)=self.scope.authorize(&self.root.file.path).and_then(|l|l.verify(&self.root.file).map_err(error)){return self.fail(WriteFailure{message:e,stop_writer:true})}
  match event{
            Scan::ObservedEnd { .. } => Outcome::Ignored,
   Scan::Backend{cursor,..}=>{
    if cursor.is_some(){return self.reject("Native journal cursor admission/publication is not integrated")}
    Outcome::Staged
   }
   Scan::NormalBaseline{..}=>{
    if self.stage.as_ref().unwrap().baseline_seen{return Outcome::Ignored}
    let snapshot=match PublishedSnapshot::empty(&self.root,self.epoch){Ok(s)=>s,Err(e)=>return self.fail(e)};
    let s=self.stage.as_mut().unwrap();s.snapshot=snapshot;s.rows=0;s.bytes=0;s.normal=true;s.baseline_seen=true;Outcome::Staged
   }
   Scan::Batch{entries,..}=>{
    let bytes=entries.iter().try_fold(0usize,|sum,e|{
     let failure=match &e.details.verification{EntryVerification::Failed(s)=>s.len(),_=>0};
     sum.checked_add(raw(&e.file.path).len())?.checked_add(e.name.len())?.checked_add(failure)?.checked_add(std::mem::size_of::<Entry>())
    });
    if entries.len()>self.budgets.batch_rows||bytes.is_none_or(|n|n>self.budgets.batch_bytes){return self.reject("Scan batch logical payload budget exceeded")}
    let s=self.stage.as_mut().unwrap();
    if !s.normal{return Outcome::Staged} // Provisional MFT data is never published as verified enumeration.
    let next_rows=s.rows.checked_add(entries.len());let next_bytes=s.bytes.checked_add(bytes.unwrap());
    if next_rows.is_none_or(|n|self.budgets.generation_rows.is_some_and(|limit|n>limit))||next_bytes.is_none_or(|n|self.budgets.generation_bytes.is_some_and(|limit|n>limit)){return self.reject("Scan generation observation budget exceeded")}
    let entries:Vec<_>=entries.into_iter().filter(|e|!self.exclusions.excludes(&e.file.path,self.root.file.id.volume,e.is_dir)).collect();
    if let Err(e)=s.snapshot.write_batch(&entries){return self.fail(e)}
    s.rows=next_rows.unwrap();s.bytes=next_bytes.unwrap();Outcome::Staged
   }
   Scan::Remove{paths,..}=>{
    if paths.len()>self.budgets.batch_rows{return self.reject("Staging remove row budget exceeded")}
    let bytes=paths.iter().try_fold(0usize,|n,p|n.checked_add(raw(p).len()));
    if bytes.is_none_or(|n|n>self.budgets.batch_bytes){return self.reject("Staging remove logical payload budget exceeded")}
    let s=self.stage.as_mut().unwrap();if !s.normal{return Outcome::Staged}
    if let Err(e)=s.snapshot.remove_staged(&paths){return self.fail(e)}Outcome::Staged
   }
   Scan::End{state,issues,..}=>{
    if let LoadState::Failed(message)=state{return self.fail(WriteFailure{message,stop_writer:false})}
    if matches!(state,LoadState::Unknown|LoadState::Loading){return self.reject("Nonterminal state in Scan::End")}
    if !matches!(state,LoadState::Complete|LoadState::Empty)||issues!=0{
     if let Some(s)=self.stage.take(){s.cancel.cancel()}
     self.state=if matches!(state,LoadState::Complete|LoadState::Empty){LoadState::Partial("Terminal had unresolved issues; previous snapshot retained".into())}else{state};
     self.issues=issues;return Outcome::Deferred
    }
    let s=self.stage.as_ref().unwrap();if !s.normal{return self.reject("Complete before normal enumeration baseline")}
    if matches!(state,LoadState::Empty){
     match s.snapshot.counts(){Ok((_,1))=>{},Ok(_)=>return self.reject("Empty terminal has staged entries"),Err(e)=>return self.fail(WriteFailure{message:e,stop_writer:true})}
    }
    if let Err(e)=s.snapshot.seal(){return self.fail(e)}
    #[cfg(test)] if let Some(hook)=self.before_publish.take(){hook()}
    // Publication linearizes at this final owned-cancel observation, after seal.
    // A cancellation already completed before this point cannot publish queued Complete.
    if self.cancelled(){return self.cancel_current()}
    // Single-owner publication boundary: old database remains untouched until the
    // entire new generation has committed and passed validation. No mixed rows.
    let stage=self.stage.take().unwrap();self.published=Some(stage.snapshot);self.state=state;self.issues=0;Outcome::Published
   }
  }
 }
 pub(super) fn query(&mut self,token:&Token,r:&QueryRequest,limits:Limits)->Result<CandidatePage,String>{
  self.scope.authorize(&self.root.file.path)?.verify(&self.root.file).map_err(error)?;
  self.published.as_mut().ok_or("No complete snapshot published")?.query(token,r,limits)
 }
 #[cfg(test)]
 pub(super) fn inject_unknown_write_for_test(&mut self)->Outcome{self.fail(WriteFailure{message:"Injected unknown write outcome; stopped".into(),stop_writer:true})}
}
#[cfg(test)]
#[path="compact_scan_publisher_tests.rs"]
mod tests;