//! Opt-in single settings owner: preferences and typed compact registry requests.
//! Not installed in desktop startup. No arbitrary Store closure or handle crosses channels.
use fm_settings::{Store,Snapshot,compact_registry::{Binding,SourceStamp,RegisteredChild}};
use fm_contracts::{Cancel,ReadInterlock,LocatedFile};
use std::{sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU64,Ordering},mpsc::{self,SyncSender,Receiver,TryRecvError,TrySendError}},thread,time::Duration};
type Result<T>=std::result::Result<T,String>;
pub type PreferenceReceipt=(Snapshot,Result<Option<String>>);
const QUEUE:usize=8;
const MAX_IDLE_MS:u64=64;
static SESSION:AtomicU64=AtomicU64::new(1);
#[derive(Debug)]
pub(crate) enum Operation{
 Probe,
 Recover{revision:u64},
 Reserve{revision:u64,name:String},
 Confirm{revision:u64,name:String,identity:LocatedFile},
 Clean{revision:u64,name:String,receipt:Vec<u8>},
 LiveResume{revision:u64,name:String,receipt:Vec<u8>,permit:Mutex<Option<fm_settings::compact_registry::LivePermit>>},
}
#[derive(Debug)]
pub(crate) enum Response{
 Inventory{revision:u64,active:Option<String>,registered:Vec<RegisteredChild>},
 Recovery{revision:u64,name:String,receipt:Vec<u8>},
 LiveResumed{revision:u64,name:String},
 Reserved{revision:u64,name:String},Confirmed{revision:u64,name:String},Cleaned{revision:u64,name:String},
}
struct Sequence{next:u64,inflight:Option<u64>}
#[cfg(test)] #[derive(Clone,Copy,Debug,PartialEq,Eq)] enum CleanPoint{BeforeFinalCheck,AfterFinalCheck}
struct SessionState{id:u64,binding:Binding,source:SourceStamp,cancel:Cancel,sequence:Mutex<Sequence>,live:Mutex<Option<fm_settings::compact_registry::LivePermit>>,
 #[cfg(test)] clean_hook:Mutex<Option<Arc<dyn Fn(CleanPoint)+Send+Sync>>>,
}
#[cfg(test)] fn clean_point(state:&SessionState,point:CleanPoint){let hook=state.clean_hook.lock().unwrap().clone();if let Some(hook)=hook{hook(point)}}
#[derive(Debug)]
struct Reply{session:u64,nonce:u64,result:Result<Response>}
struct Request{state:Arc<SessionState>,nonce:u64,operation:Operation,reply:SyncSender<Reply>}
#[derive(Clone)]
pub struct RegistryClient{tx:SyncSender<Request>,stop:Arc<AtomicBool>,wake:thread::Thread,drain:Arc<DrainShared>}
pub(crate) struct RegistrySession{client:RegistryClient,state:Arc<SessionState>}
pub(crate) struct Pending{rx:Receiver<Reply>,state:Arc<SessionState>,stop:Arc<AtomicBool>,nonce:u64,done:bool,drain:Arc<DrainShared>,wake:thread::Thread}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct DrainReport{
 pub preference_receipts:u64,pub registry_receipts:u64,pub save_errors:u64,
}
struct RegistryAdmission{open:bool,accepted:u64,consumed:u64,lost:u64}
struct DrainShared{
 registry:Mutex<RegistryAdmission>,preference_consumed:AtomicU64,preference_closed:AtomicBool,
 result:Mutex<Option<Result<DrainReport>>>,
 #[cfg(test)] enqueue_hook:Mutex<Option<Arc<dyn Fn()+Send+Sync>>>,
}
impl DrainShared{
 fn new()->Self{Self{registry:Mutex::new(RegistryAdmission{open:true,accepted:0,consumed:0,lost:0}),
  preference_consumed:AtomicU64::new(0),preference_closed:AtomicBool::new(false),result:Mutex::new(None),
  #[cfg(test)] enqueue_hook:Mutex::new(None)}}
}
/// Counts actual receipt consumption, not successful insertion into the ACK queue.
/// Closing/dropping this consumer is observable as delivery failure during drain.
pub struct PreferenceReceipts{rx:Option<Receiver<PreferenceReceipt>>,drain:Arc<DrainShared>,wake:thread::Thread}
impl PreferenceReceipts{
 fn consumed(&self){self.drain.preference_consumed.fetch_add(1,Ordering::AcqRel);self.wake.unpark()}
 pub fn try_recv(&self)->std::result::Result<PreferenceReceipt,TryRecvError>{
  let value=self.rx.as_ref().ok_or(TryRecvError::Disconnected)?.try_recv()?;
  self.consumed();Ok(value)
 }
 pub fn recv_timeout(&self,timeout:Duration)->std::result::Result<PreferenceReceipt,mpsc::RecvTimeoutError>{
  let value=self.rx.as_ref().ok_or(mpsc::RecvTimeoutError::Disconnected)?.recv_timeout(timeout)?;
  self.consumed();Ok(value)
 }
 pub fn close(&mut self){
  self.drain.preference_closed.store(true,Ordering::Release);drop(self.rx.take());self.wake.unpark()
 }
}
impl Drop for PreferenceReceipts{fn drop(&mut self){self.close()}}

impl RegistryClient{
 pub(crate) fn session(&self,binding:Binding,source:SourceStamp,cancel:Cancel)->Result<RegistrySession>{
  if self.stop.load(Ordering::Acquire)||cancel.is_cancelled(){return Err("settings owner stopped/cancelled".into())}
  if !self.drain.registry.lock().map_err(|_|"registry admission poisoned")?.open{return Err("registry admission closed for normal drain".into())}
  if serde_json::to_vec(&(&binding,&source)).map_err(|e|e.to_string())?.len()>128*1024{return Err("handoff binding budget".into())}
  let id=SESSION.fetch_update(Ordering::SeqCst,Ordering::SeqCst,|v|v.checked_add(1)).map_err(|_|"handoff session exhausted")?;
  Ok(RegistrySession{client:self.clone(),state:Arc::new(SessionState{id,binding,source,cancel:cancel.child(),sequence:Mutex::new(Sequence{next:0,inflight:None}),live:Mutex::new(None),#[cfg(test)] clean_hook:Mutex::new(None)})})
 }
}
impl RegistrySession{
 pub fn cancel(&self){self.state.cancel.cancel();self.client.wake.unpark()}
 pub fn request(&mut self,operation:Operation)->Result<Pending>{
  if self.state.cancel.is_cancelled()||self.client.stop.load(Ordering::Acquire){return Err("handoff cancelled/stopped".into())}
  match &operation{
   Operation::Reserve{name,..}|Operation::Confirm{name,..}|Operation::Clean{name,..}|Operation::LiveResume{name,..} if name.len()!=38=>return Err("handoff child length".into()),
   Operation::Clean{receipt,..}|Operation::LiveResume{receipt,..} if receipt.len()>128*1024=>return Err("handoff receipt budget".into()),
   Operation::Confirm{identity,..} if serde_json::to_vec(identity).map_err(|e|e.to_string())?.len()>64*1024=>return Err("handoff identity budget".into()),
   _=>{},
  }
  let mut admission=self.client.drain.registry.lock().map_err(|_|"registry admission poisoned")?;
  if !admission.open||self.client.stop.load(Ordering::Acquire){return Err("registry admission closed/stopped".into())}
  let accepted=admission.accepted.checked_add(1).ok_or("registry admission sequence exhausted")?;
  #[cfg(test)] {let hook=self.client.drain.enqueue_hook.lock().unwrap().clone();if let Some(hook)=hook{hook()}}
  let mut seq=self.state.sequence.lock().map_err(|_|"handoff sequence poisoned")?;
  if seq.inflight.is_some(){return Err("handoff already pending".into())}
  seq.next=seq.next.checked_add(1).ok_or("handoff nonce exhausted")?;let nonce=seq.next;
  let(tx,rx)=mpsc::sync_channel(1);seq.inflight=Some(nonce);
  let request=Request{state:self.state.clone(),nonce,operation,reply:tx};
  if let Err(e)=self.client.tx.try_send(request){seq.inflight=None;return Err(format!("bounded registry queue unavailable: {e}"))}
  admission.accepted=accepted;drop(admission);
  self.client.wake.unpark();
  Ok(Pending{rx,state:self.state.clone(),stop:self.client.stop.clone(),nonce,done:false,drain:self.client.drain.clone(),wake:self.client.wake.clone()})
 }
}
impl Drop for RegistrySession{fn drop(&mut self){self.cancel()}}
impl Pending{
 fn finish_delivery(&mut self,consumed:bool){
  if self.done{return}
  self.done=true;
  let mut admission=self.drain.registry.lock().unwrap();
  if consumed{admission.consumed+=1}else{admission.lost+=1}
  drop(admission);self.wake.unpark();
 }
 pub fn poll(&mut self)->Result<Option<Response>>{
  if self.done{return Err("handoff reply already consumed".into())}
  if self.stop.load(Ordering::Acquire)||self.state.cancel.is_cancelled(){self.finish_delivery(false);return Err("handoff cancelled/stopped; late reply discarded".into())}
  let reply=match self.rx.try_recv(){Ok(r)=>r,Err(TryRecvError::Empty)=>return Ok(None),Err(TryRecvError::Disconnected)=>{self.state.cancel.cancel();self.finish_delivery(false);return Err("settings reply disconnected".into())}};
  let mut seq=self.state.sequence.lock().map_err(|_|"handoff sequence poisoned")?;
  if reply.session!=self.state.id||reply.nonce!=self.nonce||seq.inflight!=Some(self.nonce){
   self.state.cancel.cancel();drop(seq);self.finish_delivery(false);return Err("stale handoff nonce/session".into())
  }
  seq.inflight=None;drop(seq);
  let cancelled=self.state.cancel.is_cancelled();self.finish_delivery(!cancelled);
  if cancelled{return Err("handoff cancelled after reply".into())}
  reply.result.map(Some)
 }
}
impl Drop for Pending{fn drop(&mut self){if !self.done{self.state.cancel.cancel();self.finish_delivery(false)}}}
fn current(request:&Request)->bool{
 !request.state.cancel.is_cancelled()&&request.state.sequence.lock().is_ok_and(|s|s.inflight==Some(request.nonce))
}
fn dispatch(store:&mut Store,interlock:&Arc<ReadInterlock>,request:&Request)->Result<Response>{
 if !current(request){return Err("stale/cancelled registry request".into())}
 let state=&request.state;
 crate::compact_registry_bridge::registry_io(store,&state.binding,interlock,&state.cancel,|r|{
  if !current(request){return Err("registry request cancelled before operation".into())}
  let check=|actual:u64,expected:u64|if actual==expected{Ok(())}else{Err("stale registry handoff revision".to_string())};
  match &request.operation{
   Operation::Probe=>Ok(Response::Inventory{revision:r.revision(),active:r.active_name().map(str::to_owned),registered:r.registered_children()}),
   Operation::Recover{revision}=>{
    check(r.revision(),*revision)?;r.active_source_matches(&state.source)?;
    let name=r.active_name().ok_or("missing active child")?.to_owned();
    let (receipt,permit)=r.mark_dirty_with_live(&state.source)?.ok_or("NeedExplicitRebuild: registered index is dirty")?;
    *state.live.lock().map_err(|_|"live permit poisoned")?=Some(permit);
    Ok(Response::Recovery{revision:r.revision(),name,receipt})
   },
   Operation::Reserve{revision,name}=>{check(r.revision(),*revision)?;r.reserve_new(name.clone(),state.source.clone())?;Ok(Response::Reserved{revision:r.revision(),name:name.clone()})},
   Operation::Confirm{revision,name,identity}=>{check(r.revision(),*revision)?;r.active_source_matches(&state.source)?;if r.active_name()!=Some(name.as_str()){return Err("confirmation child mismatch".into())}*state.live.lock().map_err(|_|"live permit poisoned")?=Some(r.confirm_created_with_live(identity.clone(),&state.source)?);Ok(Response::Confirmed{revision:r.revision(),name:name.clone()})},
   Operation::LiveResume{revision,name,receipt,permit}=>{
    let proof:crate::compact_persistent_store::RecoveryReceipt=serde_json::from_slice(receipt).map_err(|e|e.to_string())?;
    proof.clean_registry_binding(&state.binding.namespace,name).map_err(|e|e.to_string())?;
    let permit=permit.lock().map_err(|_|"live request permit poisoned")?.take().ok_or("live request already consumed")?;
    #[cfg(test)] clean_point(state,CleanPoint::BeforeFinalCheck);
    if !current(request){return Err("live resume cancelled before registry CAS".into())}
    #[cfg(test)] clean_point(state,CleanPoint::AfterFinalCheck);
    let next=r.resume_live(permit,&state.source,name,proof.registered_cache(),*revision)?;
    // Cancellation after this boundary may leave a newer Dirty revision. It can
    // never publish Clean or grant a late source reply permission to reopen.
    *state.live.lock().map_err(|_|"live result permit poisoned")?=Some(next);
    Ok(Response::LiveResumed{revision:r.revision(),name:name.clone()})
   },
   Operation::Clean{revision,name,receipt}=>{
    // Only source adapter may construct this after native close. The owner still
    // validates real receipt structure/namespace/registered creation identity.
    let proof:crate::compact_persistent_store::RecoveryReceipt=serde_json::from_slice(receipt).map_err(|e|e.to_string())?;
    proof.clean_registry_binding(&state.binding.namespace,name).map_err(|e|e.to_string())?;
    let registered=r.registered_children();let known=registered.iter().find(|x|x.name==*name).and_then(|x|x.identity.as_ref()).ok_or("clean missing created identity")?;
    if proof.registered_cache()!=known{return Err("clean created identity mismatch".into())}
    // Last cancellable boundary. After this check persistence may complete
    // despite cancellation; do not relabel that committed record as Dirty.
    #[cfg(test)] clean_point(state,CleanPoint::BeforeFinalCheck);
    if !current(request){return Err("clean cancelled before final persistence admission".into())}
    #[cfg(test)] clean_point(state,CleanPoint::AfterFinalCheck);
    r.publish_clean(*revision,name,&state.source,receipt.clone())?;Ok(Response::Cleaned{revision:r.revision(),name:name.clone()})
   },
  }
 })
}

/// Owns the one Store and both bounded service lanes. Emergency stop/join/Drop
/// retain their old meaning. Normal shutdown is a separate, polled protocol.
pub struct Owner{
 pub preferences:SyncSender<Snapshot>,pub receipts:PreferenceReceipts,pub registry:RegistryClient,
 stop:Arc<AtomicBool>,worker:Option<thread::JoinHandle<()>>,drain:Arc<DrainShared>,
 #[cfg(any(test,feature="experimental-compact-test-hooks"))] successful_save_revision:Arc<AtomicU64>,
 #[cfg(test)] saved:Arc<AtomicU64>,
 #[cfg(test)] max_idle:Arc<AtomicU64>,
}
impl Owner{
 #[cfg(any(test,feature="experimental-compact-test-hooks"))]
 pub fn test_successful_save_revision(&self)->u64{self.successful_save_revision.load(Ordering::Acquire)}
 pub fn stop(&self){self.stop.store(true,Ordering::Release);self.registry.wake.unpark()}
 pub fn join(mut self)->Result<()>{self.stop();self.worker.take().unwrap().join().map_err(|_|"settings owner panicked".into())}
 /// The caller must stop preference producers and drop ALL their old SyncSender
 /// clones. We remove our own sender; Empty is never mistaken for Disconnected.
 /// Pre-existing raw clones cannot be revoked: until dropped, they keep drain open.
 /// Registry cutoff and enqueue share one mutex, so an accepted request is either
 /// wholly before this cutoff or refused. This never waits for Store I/O or ACKs.
 pub fn begin_drain(&mut self)->Result<()>{
  if self.stop.load(Ordering::Acquire){return Err("settings owner emergency-stopped".into())}
  {
   let mut admission=self.drain.registry.lock().map_err(|_|"registry admission poisoned")?;
   if !admission.open{return Ok(())}
   admission.open=false;
  }
  let(dead,rx)=mpsc::sync_channel(0);drop(rx);
  drop(std::mem::replace(&mut self.preferences,dead));
  self.registry.wake.unpark();Ok(())
 }
 /// Nonblocking. Success means actual consumption of every generated preference
 /// receipt and every accepted registry request's receipt, not merely ACK enqueue.
 /// Store/owner.lock have also been dropped: a result is exposed only after exit.
 /// Loss accounting spans this owner lifetime: even intentional pre-drain
 /// cancellation/abandonment of an accepted Pending remains delivery failure.
 pub fn poll_drain(&self)->Result<Option<DrainReport>>{
  if self.drain.registry.lock().map_err(|_|"registry admission poisoned")?.open{return Err("normal drain not requested".into())}
  if self.worker.as_ref().is_some_and(|w|!w.is_finished()){return Ok(None)}
  self.drain.result.lock().map_err(|_|"drain receipt poisoned")?.clone()
   .ok_or_else(||"settings owner ended without normal drain completion".to_string())?.map(Some)
 }
 /// Only joins an already finished worker. Calling too early leaves it running,
 /// unlike consuming Owner and accidentally triggering emergency Drop.
 pub fn join_drained(&mut self)->Result<DrainReport>{
  if self.worker.as_ref().is_some_and(|w|!w.is_finished()){return Err("normal drain still pending".into())}
  let result=self.poll_drain();
  if let Some(worker)=self.worker.take(){worker.join().map_err(|_|"settings owner panicked".to_string())?}
  result?.ok_or_else(||"normal drain still pending".into())
 }
}
impl Drop for Owner{fn drop(&mut self){self.stop()}}
pub fn start(store:Store,interlock:Arc<ReadInterlock>)->Result<Owner>{start_inner(store,interlock,#[cfg(test)] None)}
fn start_inner(mut store:Store,interlock:Arc<ReadInterlock>,#[cfg(test)] gate:Option<Arc<AtomicBool>>)->Result<Owner>{
 let(ptx,prx)=mpsc::sync_channel::<Snapshot>(QUEUE);let(atx,arx)=mpsc::sync_channel::<PreferenceReceipt>(QUEUE);
 let(rtx,rrx)=mpsc::sync_channel::<Request>(QUEUE);let stop=Arc::new(AtomicBool::new(false));let worker_stop=stop.clone();
 let drain=Arc::new(DrainShared::new());let worker_drain=drain.clone();
 #[cfg(any(test,feature="experimental-compact-test-hooks"))] let successful_save_revision=Arc::new(AtomicU64::new(0));
 #[cfg(any(test,feature="experimental-compact-test-hooks"))] let worker_successful_save_revision=successful_save_revision.clone();
 #[cfg(test)] let saved=Arc::new(AtomicU64::new(0));
 #[cfg(test)] let worker_saved=saved.clone();
 #[cfg(test)] let max_idle=Arc::new(AtomicU64::new(0));
 #[cfg(test)] let worker_idle=max_idle.clone();
 let worker=thread::Builder::new().name("fm-settings-compact".into()).spawn(move||{
  #[cfg(test)] if let Some(gate)=gate{while gate.load(Ordering::Acquire)&&!worker_stop.load(Ordering::Acquire){thread::park_timeout(Duration::from_millis(1));}}
  let mut pending_ack=None;let mut idle_ms=1;let mut preferences_closed=false;
  let mut produced=0u64;let mut save_errors=0u64;let mut registry_processed=0u64;
  while !worker_stop.load(Ordering::Acquire){
   let mut progressed=false;
   // One bounded preference batch and one registry request per turn. Neither
   // lane blocks on an ACK, and normal drain does not change emergency behavior.
   if let Some(ack)=pending_ack.take(){
    if worker_drain.preference_closed.load(Ordering::Acquire){progressed=true;}
    else{match atx.try_send(ack){Ok(())=>{progressed=true;},Err(TrySendError::Full(ack))=>pending_ack=Some(ack),Err(TrySendError::Disconnected(_))=>{progressed=true;}}}
   }
   if pending_ack.is_none()&&!preferences_closed{
    match prx.try_recv(){
     Ok(mut snapshot)=>{
      progressed=true;
      for _ in 1..QUEUE{match prx.try_recv(){
       Ok(new) if new.revision>snapshot.revision=>snapshot=new,Ok(_)=>{},
       Err(TryRecvError::Empty)=>break,Err(TryRecvError::Disconnected)=>{preferences_closed=true;break}
      }}
      let timing=fm_contracts::directory_timing::Span::new("settings_background_save",std::path::Path::new(""));
      let result=store.save_snapshot_receipt(&snapshot);drop(timing);
      // Test observation only: publish only after the actual Store returned success.
      #[cfg(any(test,feature="experimental-compact-test-hooks"))]
      if result.is_ok(){worker_successful_save_revision.store(snapshot.revision,Ordering::Release);}
      if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("settings_background_saved",std::path::Path::new(""),serde_json::json!({"revision":snapshot.revision,"ok":result.is_ok()}));}
      #[cfg(test)] worker_saved.fetch_add(1,Ordering::Release);
      let Some(next)=produced.checked_add(1) else{
       *worker_drain.result.lock().unwrap()=Some(Err("preference receipt sequence exhausted".into()));break
      };produced=next;if result.is_err(){save_errors+=1;}
      let ack=(snapshot,result);
      if !worker_drain.preference_closed.load(Ordering::Acquire){
       match atx.try_send(ack){Ok(())=>{},Err(TrySendError::Full(ack))=>pending_ack=Some(ack),Err(TrySendError::Disconnected(_))=>{}}
      }
     },
     Err(TryRecvError::Empty)=>{},
     Err(TryRecvError::Disconnected)=>{preferences_closed=true;progressed=true},
    }
   }
   if worker_stop.load(Ordering::Acquire){break}
   let registry_empty=match rrx.try_recv(){
    Ok(request)=>{
     progressed=true;registry_processed+=1;
     let result=dispatch(&mut store,&interlock,&request);
     if current(&request)&&!worker_stop.load(Ordering::Acquire){let _=request.reply.try_send(Reply{session:request.state.id,nonce:request.nonce,result});}
     false
    },
    Err(TryRecvError::Empty|TryRecvError::Disconnected)=>true,
   };
   // Empty was sampled before this lock: processed==accepted additionally
   // proves no accepted (even cancelled) frame arrived before cutoff unnoticed.
   let admission=worker_drain.registry.lock().unwrap();
   let consumed=worker_drain.preference_consumed.load(Ordering::Acquire);
   let consumer_gone=worker_drain.preference_closed.load(Ordering::Acquire);
   if !admission.open&&preferences_closed&&registry_empty&&pending_ack.is_none()
       &&registry_processed==admission.accepted
       &&admission.consumed+admission.lost==admission.accepted
       &&(consumed==produced||consumer_gone){
    let missing=produced-consumed;
    let result=if missing!=0||admission.lost!=0{
     Err(format!("normal drain receipt delivery failed: preferences={missing}, registry={}",admission.lost))
    }else{Ok(DrainReport{preference_receipts:consumed,registry_receipts:admission.consumed,save_errors})};
    *worker_drain.result.lock().unwrap()=Some(result);break
   }
   drop(admission);
   if progressed{idle_ms=1;}else{
    // Raw preference SyncSender remains compatible: idle pickup is bounded by
    // this polling backoff plus scheduling/I/O. Receipt consumption unparks us.
    #[cfg(test)] worker_idle.fetch_max(idle_ms,Ordering::Relaxed);
    thread::park_timeout(Duration::from_millis(idle_ms));idle_ms=(idle_ms*2).min(MAX_IDLE_MS);
   }
  }
 }).map_err(|e|e.to_string())?;
 let wake=worker.thread().clone();
 Ok(Owner{preferences:ptx,receipts:PreferenceReceipts{rx:Some(arx),drain:drain.clone(),wake:wake.clone()},
  registry:RegistryClient{tx:rtx,stop:stop.clone(),wake,drain:drain.clone()},stop,worker:Some(worker),drain,
  #[cfg(any(test,feature="experimental-compact-test-hooks"))] successful_save_revision,
  #[cfg(test)] saved,#[cfg(test)] max_idle})
}
#[path="compact_handoff_source.rs"]pub mod source;
#[cfg(test)]#[path="compact_settings_handoff_tests.rs"]mod tests;

impl RegistrySession{
 /// Only a confirmed source retains this session. Cancellation of its old read
 /// guards does not mint new authority: the move-only permit came from the same
 /// still-running settings owner and is consumed by a new monotonic session.
 fn resume_live(self,binding:Binding,source:SourceStamp,cancel:Cancel,revision:u64,name:String,receipt:Vec<u8>)->Result<(RegistrySession,Pending)>{
  if self.client.stop.load(Ordering::Acquire)||self.state.binding!=binding||self.state.source!=source{return Err("live supervisor/binding/source changed".into())}
  if self.state.sequence.lock().map_err(|_|"old registry sequence poisoned")?.inflight.is_some(){return Err("old registry request still pending".into())}
  let permit=self.state.live.lock().map_err(|_|"old live permit poisoned")?.take().ok_or("no confirmed live registry authority")?;
  let mut next=self.client.session(binding,source,cancel)?;
  #[cfg(test)] {*next.state.clean_hook.lock().unwrap()=self.state.clean_hook.lock().unwrap().clone();}
  let pending=next.request(Operation::LiveResume{revision,name,receipt,permit:Mutex::new(Some(permit))})?;
  self.cancel();Ok((next,pending))
 }
}
