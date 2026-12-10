//! Default-off, process-global desktop supervisor. No UI-thread native joins.
//! This owns exactly one Runtime and therefore one settings Store. A consumed
//! Store failure is terminal; this module never opens a replacement settings owner.
use crate::{compact_runtime::{self,Config,Runtime,PanelLease,Search,PreferenceReceipt,DrainReport},DirectoryCommand};
use fm_contracts::*;
use fm_settings::{Store,Snapshot};
use std::{path::PathBuf,sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU64,AtomicUsize,Ordering},mpsc::{self,Receiver,SyncSender,TryRecvError,RecvTimeoutError}},thread,time::{Duration,Instant}};
const MAIN:usize=32;
const CONTROL:usize=32;
// Successful transfer claims one process lifetime, including after Drained.
// Restarting requires a new process, not re-opening a second settings owner.
static CLAIMED:AtomicBool=AtomicBool::new(false);
static NEXT:AtomicU64=AtomicU64::new(1);
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum Error{Full,Disconnected,NotReady,Closing,Invalid(String),Runtime(compact_runtime::Error),UiReceiptLost,Emergency,ShutdownDeadline{native_closed:bool}}
impl std::fmt::Display for Error{fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{write!(f,"{self:?}")}}
impl std::error::Error for Error{}
type Result<T>=std::result::Result<T,Error>;
impl From<compact_runtime::Error> for Error{fn from(e:compact_runtime::Error)->Self{Self::Runtime(e)}}
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum Status{Starting,Ready,Closing,Clean,Draining,Drained(DrainReport),Failed(Error)}
pub struct StartRejected{pub error:Error,pub store:Store}
impl std::fmt::Debug for StartRejected{fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.debug_struct("StartRejected").field("error",&self.error).finish_non_exhaustive()}}
/// Static preflight only. Native identity, exclusions, registry and free-space
/// admission remain the existing Runtime/Source's authority on its worker.
pub fn validate_config(config:&Option<Config>)->Result<()>{
 let c=config.as_ref().ok_or_else(||Error::Invalid("explicit compact configuration missing".into()))?;
 if !matches!(&c.authority,fm_index::read_scope::ReadBinding::Ordinary){return Err(Error::Invalid("Ordinary source authority required".into()))}
 if crate::INDEX_READ_SCOPE.get().is_some_and(|s|!s.volume_allowed()){return Err(Error::Invalid("restricted application authority".into()))}
 if [&c.root.path,&c.binding.profile.path,&c.binding.namespace.path,&c.directory_cache].into_iter().any(|p|!p.is_absolute()){
  return Err(Error::Invalid("all compact paths must be absolute".into()))
 }
 if c.new_child.len()!=38||!c.new_child.starts_with("store-")||!c.new_child[6..].bytes().all(|b|b.is_ascii_hexdigit()&&!b.is_ascii_uppercase()){
  return Err(Error::Invalid("invalid fixed compact child name".into()))
 }
 if c.limits.max_batch_bytes!=1024*1024||c.limits.capacity==compact_runtime::Capacity::Explicit(0)
  ||c.rebuild.max_children==0||c.rebuild.max_children>32||c.rebuild.build_reserve_bytes==0||c.rebuild.free_floor_bytes<64*1024*1024
  ||c.rebuild.build_reserve_bytes.checked_add(c.rebuild.free_floor_bytes).is_none(){return Err(Error::Invalid("invalid compact capacity/rebuild configuration".into()))}
 Ok(())
}
struct Shared{
 id:u64,status:Mutex<Status>,emergency:AtomicBool,handles:AtomicUsize,
 // Serializes main/close admission. No native work while this lock is held.
 accepting:Mutex<bool>,preferences:Mutex<Option<SyncSender<Snapshot>>>,preference_sealed:AtomicBool,
 delivered:AtomicU64,ui_lost:AtomicBool,finished:AtomicBool,worker_returned:AtomicBool,ui_lifecycle:Mutex<()>,shutdown_deadline:Mutex<Option<Instant>>,
 ui_wake:Mutex<Option<Arc<dyn Fn()+Send+Sync>>>,
 #[cfg(test)] hold:Mutex<Option<Arc<TestGate>>>,
 #[cfg(feature="experimental-compact-test-hooks")] saved_revision:AtomicU64,
}
impl Shared{
 fn wake_ui(&self){
  let wake = self.ui_wake.lock().ok().and_then(|g| g.clone());
  if let Some(wake) = wake { wake(); }
 }
 fn status(&self,s:Status){*self.status.lock().expect("supervisor status")=s;}
 fn fail(&self,error:Error){let mut status=self.status.lock().expect("supervisor status");if !matches!(&*status,Status::Failed(Error::ShutdownDeadline{..})|Status::Drained(_)){*status=Status::Failed(error);}}
 fn tighten_deadline(&self,deadline:Option<Instant>){if let Some(deadline)=deadline{let mut current=self.shutdown_deadline.lock().expect("shutdown deadline");*current=Some(current.map_or(deadline,|old|old.min(deadline)));}}
 fn check_deadline(&self,native_closed:bool,main:&Receiver<Main>,control:&Receiver<Control>)->Result<()>{
  if self.finished.load(Ordering::Acquire){return Ok(())}
  let expired={let deadline=self.shutdown_deadline.lock().expect("shutdown deadline");deadline.is_some_and(|deadline|Instant::now()>=deadline)};
  if expired{
   let error=Error::ShutdownDeadline{native_closed};
   // Publish failure BEFORE Runtime::drop can enter synchronous native cleanup.
   self.seal();let mut accepting=self.accepting.lock().expect("admission");*accepting=false;self.fail(error.clone());
   // Finish every accepted private completion before potentially blocking Drop.
   // New main/control admissions serialize on this mutex and see typed failure.
   for _ in 0..MAIN{match main.try_recv(){Ok(command)=>refuse(command,error.clone()),Err(_)=>break}}
   for _ in 0..CONTROL{match control.try_recv(){Ok(Control::Close(_,reply)|Control::Drain(reply)|Control::ClosePanel(_,reply))=>{let _=reply.try_send(Err(error.clone()));},Err(_)=>break}}
   return Err(error)
  }Ok(())
 }
 fn seal(&self){let mut sender=self.preferences.lock().expect("preferences");self.preference_sealed.store(true,Ordering::Release);sender.take();}
}
/// UI clones always refer to the same supervisor. Last-handle loss is emergency,
/// never a hidden graceful close or a UI-thread join.
pub struct Handle{shared:Arc<Shared>,main:SyncSender<Main>,control:SyncSender<Control>,wake:thread::Thread}
impl Clone for Handle{fn clone(&self)->Self{self.shared.handles.fetch_add(1,Ordering::Relaxed);Self{shared:self.shared.clone(),main:self.main.clone(),control:self.control.clone(),wake:self.wake.clone()}}}
impl Drop for Handle{fn drop(&mut self){if self.shared.handles.fetch_sub(1,Ordering::AcqRel)==1&&!self.shared.finished.load(Ordering::Acquire){self.shared.emergency.store(true,Ordering::Release);self.wake.unpark();}}}
/// One per successfully admitted route. The original mailbox remains independent.
#[derive(Clone)]
pub struct Panel{instance:u64,lease:Arc<PanelLease>}
impl Panel{pub fn ticket(&self)->Ticket{self.lease.ticket()}}
pub struct OpenDirectory{pub ticket:Ticket,pub path:PathBuf,pub expected:Option<FileId>,pub cancel:Cancel,pub reply:SyncSender<DirectoryUpdate>,pub query_generation:u64,pub options:ViewOptions}
pub struct Pending<T>{rx:Receiver<Result<T>>,done:bool}
impl<T> Pending<T>{pub fn poll(&mut self)->Result<Option<T>>{if self.done{return Err(Error::Invalid("completion already consumed".into()))}match self.rx.try_recv(){Ok(r)=>{self.done=true;r.map(Some)},Err(TryRecvError::Empty)=>Ok(None),Err(TryRecvError::Disconnected)=>{self.done=true;Err(Error::Disconnected)}}}}
fn completion<T>()->(SyncSender<Result<T>>,Pending<T>){let(tx,rx)=mpsc::sync_channel(1);(tx,Pending{rx,done:false})}
fn queue_error<T>(e:mpsc::TrySendError<T>)->Error{match e{mpsc::TrySendError::Full(_)=>Error::Full,mpsc::TrySendError::Disconnected(_)=>Error::Disconnected}}
enum Main{Search(Search,SyncSender<Result<Panel>>),Open(OpenDirectory,SyncSender<Result<Option<Panel>>>),Send(Panel,DirectoryCommand,SyncSender<Result<()>>)}
enum Control{ClosePanel(Panel,SyncSender<Result<()>>),Close(Option<Instant>,SyncSender<Result<()>>),Drain(SyncSender<Result<()>>)}
impl Handle{
 #[cfg(feature="experimental-compact-test-hooks")]
 pub fn test_successful_save_revision(&self)->u64{self.shared.saved_revision.load(Ordering::Acquire)}
 /// Observes the supervisor run and Runtime destruction returning, including failure.
 /// Not a Clean receipt or a proof about unrelated process background tasks. No join.
 pub fn worker_returned(&self)->bool{self.shared.worker_returned.load(Ordering::Acquire)}
 pub fn instance_id(&self)->u64{self.shared.id}
 pub fn status(&self)->Status{self.shared.status.lock().expect("supervisor status").clone()}
 /// Original settings sender, not an added forwarding queue. Clones must all be
 /// dropped before the actual Owner can finish its normal drain.
 pub fn preferences(&self)->Result<Option<SyncSender<Snapshot>>>{
  if let Status::Failed(e)=self.status(){return Err(e)}
  let sender=self.shared.preferences.lock().map_err(|_|Error::Disconnected)?;
  if self.shared.preference_sealed.load(Ordering::Acquire){return Err(Error::Closing)}
  Ok(sender.clone())
 }
 fn terminal(&self)->Result<()>{match self.status(){Status::Failed(e)=>Err(e),Status::Drained(_)=>Err(Error::Closing),_=>Ok(())}}
 fn submit(&self,command:Main)->Result<()>{let accepting=self.shared.accepting.lock().map_err(|_|Error::Disconnected)?;self.terminal()?;if !*accepting{return Err(Error::Closing)}self.main.try_send(command).map_err(queue_error)?;self.wake.unpark();Ok(())}
 pub fn search(&self,search:Search)->Result<Pending<Panel>>{let(tx,rx)=completion();self.submit(Main::Search(search,tx))?;Ok(rx)}
 pub fn open_directory(&self,open:OpenDirectory)->Result<Pending<Option<Panel>>>{let(tx,rx)=completion();self.submit(Main::Open(open,tx))?;Ok(rx)}
 fn panel(&self,p:&Panel)->Result<()>{if p.instance!=self.shared.id{return Err(Error::Invalid("foreign supervisor panel".into()))}Ok(())}
 pub fn send(&self,panel:&Panel,command:DirectoryCommand)->Result<Pending<()>>{self.panel(panel)?;let(tx,rx)=completion();self.submit(Main::Send(panel.clone(),command,tx))?;Ok(rx)}
 pub fn close_panel(&self,panel:&Panel)->Result<Pending<()>>{self.panel(panel)?;let _admission=self.shared.accepting.lock().map_err(|_|Error::Disconnected)?;self.terminal()?;let(tx,rx)=completion();self.control.try_send(Control::ClosePanel(panel.clone(),tx)).map_err(queue_error)?;self.wake.unpark();Ok(rx)}
 /// Completion acknowledges intent only. Status::Clean is the real close receipt.
 pub fn begin_close(&self)->Result<Pending<()>>{self.request_close(None)}
 /// Absolute cooperative deadline; repeats only tighten it. Legacy begin_close
 /// cannot reset it. No native interruption or UI join is implied. false means
 /// Clean had not been confirmed at the expiry checkpoint, not proof of open handles.
 pub fn begin_close_until(&self,deadline:Instant)->Result<Pending<()>>{self.request_close(Some(deadline))}
 fn request_close(&self,deadline:Option<Instant>)->Result<Pending<()>>{
  let mut accepting=self.shared.accepting.lock().map_err(|_|Error::Disconnected)?;self.terminal()?;let(tx,rx)=completion();
  self.control.try_send(Control::Close(deadline,tx)).map_err(queue_error)?;
  self.shared.tighten_deadline(deadline);*accepting=false;self.wake.unpark();Ok(rx)
 }
 /// Requests eventual producer cutoff and drain, after native Clean. Status::Drained
 /// additionally proves every upstream preference receipt reached the unique UI port.
 pub fn begin_drain(&self)->Result<Pending<()>>{let mut accepting=self.shared.accepting.lock().map_err(|_|Error::Disconnected)?;self.terminal()?;let(tx,rx)=completion();self.control.try_send(Control::Drain(tx)).map_err(queue_error)?;*accepting=false;self.wake.unpark();Ok(rx)}
 pub fn set_ui_wake(&self, wake: impl Fn() + Send + Sync + 'static) {
  if let Ok(mut slot) = self.shared.ui_wake.lock() {
   *slot = Some(Arc::new(wake));
  }
 }
 pub fn emergency_cancel(&self){self.shared.emergency.store(true,Ordering::Release);self.wake.unpark();}
}
struct NumberedReceipt{sequence:u64,receipt:PreferenceReceipt}
/// Unique downstream receipt consumer. Receiving confirms delivery; no manual ACK
/// API and no cloning of the settings Owner's raw receiver.
pub struct PreferencePort{rx:Receiver<NumberedReceipt>,shared:Arc<Shared>,wake:thread::Thread,last:std::cell::Cell<u64>}
impl PreferencePort{
 fn receive(&self,r:NumberedReceipt)->std::result::Result<PreferenceReceipt,()>{
  if self.last.get().checked_add(1)!=Some(r.sequence){self.shared.ui_lost.store(true,Ordering::Release);self.wake.unpark();return Err(())}
  self.last.set(r.sequence);self.shared.delivered.store(r.sequence,Ordering::Release);self.wake.unpark();Ok(r.receipt)
 }
 pub fn try_recv(&self)->std::result::Result<PreferenceReceipt,TryRecvError>{let r=self.rx.try_recv()?;self.receive(r).map_err(|_|TryRecvError::Disconnected)}
 pub fn recv_timeout(&self,timeout:Duration)->std::result::Result<PreferenceReceipt,RecvTimeoutError>{let r=self.rx.recv_timeout(timeout)?;self.receive(r).map_err(|_|RecvTimeoutError::Disconnected)}
}
impl Drop for PreferencePort{fn drop(&mut self){let _boundary=self.shared.ui_lifecycle.lock().expect("UI delivery boundary");if !self.shared.finished.load(Ordering::Acquire){self.shared.ui_lost.store(true,Ordering::Release);self.wake.unpark();}}}
/// Validates before transferring Store. A failed OS thread spawn returns the same
/// Store from the private holder. Once Runtime::new starts, failure is terminal.
pub fn start(store:Store,config:Option<Config>)->std::result::Result<(Handle,PreferencePort),StartRejected>{start_with_claim(store,config,&CLAIMED)}
fn start_with_claim(store:Store,config:Option<Config>,claim:&AtomicBool)->std::result::Result<(Handle,PreferencePort),StartRejected>{
 if let Err(error)=validate_config(&config){return Err(StartRejected{error,store})}
 if claim.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_err(){return Err(StartRejected{error:Error::Invalid("desktop supervisor already started in this process".into()),store})}
 let Some(id)=NEXT.fetch_update(Ordering::AcqRel,Ordering::Acquire,|n|n.checked_add(1)).ok()else{claim.store(false,Ordering::Release);return Err(StartRejected{error:Error::Invalid("supervisor instance identity exhausted".into()),store})};
 let shared=Arc::new(Shared{id,status:Mutex::new(Status::Starting),emergency:AtomicBool::new(false),handles:AtomicUsize::new(1),accepting:Mutex::new(true),preferences:Mutex::new(None),preference_sealed:AtomicBool::new(false),delivered:AtomicU64::new(0),ui_lost:AtomicBool::new(false),finished:AtomicBool::new(false),worker_returned:AtomicBool::new(false),ui_lifecycle:Mutex::new(()),shutdown_deadline:Mutex::new(None),ui_wake:Mutex::new(None),#[cfg(test)]hold:Mutex::new(None),#[cfg(feature="experimental-compact-test-hooks")]saved_revision:AtomicU64::new(0)});
 let(main_tx,main_rx)=mpsc::sync_channel(MAIN);let(control_tx,control_rx)=mpsc::sync_channel(CONTROL);let(receipt_tx,receipt_rx)=mpsc::sync_channel(1);
 let holder=Arc::new(Mutex::new(Some((store,config.unwrap()))));let transferred=holder.clone();let worker_shared=shared.clone();
 let worker=match thread::Builder::new().name("fm-compact-desktop-owner".into()).spawn(move||{
  let(store,config)=transferred.lock().expect("startup transfer").take().expect("one Store transfer");
  let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||run(store,config,&worker_shared,main_rx,control_rx,receipt_tx)));
  match result{Ok(Ok(()))=>{},Ok(Err(e))=>worker_shared.fail(e),Err(_)=>worker_shared.fail(Error::Invalid("supervisor panicked after Store transfer; terminal".into()))}
  worker_shared.seal();*worker_shared.accepting.lock().expect("admission")=false;
  worker_shared.worker_returned.store(true,Ordering::Release);
 }){Ok(worker)=>worker,Err(e)=>{let(store,_)=holder.lock().expect("unstarted Store").take().expect("spawn failed before transfer");claim.store(false,Ordering::Release);return Err(StartRejected{error:Error::Invalid(format!("supervisor spawn: {e}")),store})}};
 let wake=worker.thread().clone();drop(worker); // detached; no UI handle can join native work.
 Ok((Handle{shared:shared.clone(),main:main_tx,control:control_tx,wake:wake.clone()},PreferencePort{rx:receipt_rx,shared,wake,last:std::cell::Cell::new(0)}))
}
fn refuse(command:Main,error:Error){match command{Main::Search(_,r)=>{let _=r.try_send(Err(error));},Main::Open(_,r)=>{let _=r.try_send(Err(error));},Main::Send(_,_,r)=>{let _=r.try_send(Err(error));}}}
enum NavigationReply{Search(SyncSender<Result<Panel>>),Open(SyncSender<Result<Option<Panel>>>)}
struct PendingNavigation{id:compact_runtime::NavigationId,reply:NavigationReply,result:Option<Result<Panel>>}
impl PendingNavigation{
 fn poll(&mut self,runtime:&mut Runtime,instance:u64)->Result<bool>{
  if self.result.is_none(){match runtime.poll_navigation(&self.id){Ok(None)=>return Ok(false),Ok(Some(lease))=>self.result=Some(Ok(Panel{instance,lease:Arc::new(lease)})),Err(e)=>self.result=Some(Err(Error::from(e)))}}
  let result=self.result.take().unwrap();let panel=result.as_ref().ok().cloned();
  let delivery=match &self.reply{
   NavigationReply::Search(tx)=>tx.try_send(result),
   NavigationReply::Open(tx)=>match tx.try_send(result.map(Some)){Ok(())=>Ok(()),Err(mpsc::TrySendError::Full(result))=>Err(mpsc::TrySendError::Full(result.map(|p|p.expect("promoted panel")))),Err(mpsc::TrySendError::Disconnected(result))=>Err(mpsc::TrySendError::Disconnected(result.map(|p|p.expect("promoted panel"))))},
  };
  match delivery{Ok(())=>{if let Some(panel)=panel{runtime.release_projection(&panel.lease)?;}Ok(true)},Err(mpsc::TrySendError::Full(result))=>{self.result=Some(result);Ok(false)},Err(mpsc::TrySendError::Disconnected(_))=>{if let Some(panel)=panel{runtime.close_panel(&panel.lease)?;}Ok(true)}}
 }
}
fn check_navigation_deadline(shared:&Shared,clean:bool,main:&Receiver<Main>,control:&Receiver<Control>,navigations:&mut std::collections::VecDeque<PendingNavigation>)->Result<()>{
 if let Err(error)=shared.check_deadline(clean,main,control){
  // Publish accepted completion failures before potentially blocking Runtime Drop.
  for n in navigations.drain(..){match n.reply{NavigationReply::Search(tx)=>{let _=tx.try_send(Err(error.clone()));},NavigationReply::Open(tx)=>{let _=tx.try_send(Err(error.clone()));}}}return Err(error)
 }Ok(())
}
fn run(store:Store,config:Config,shared:&Arc<Shared>,main:Receiver<Main>,control:Receiver<Control>,receipts:SyncSender<NumberedReceipt>)->Result<()>{
 let owner_thread=thread::current();
 let mut runtime=Runtime::new_with_wake(store,config,Arc::new(move || owner_thread.unpark()))?;
 *shared.preferences.lock().expect("preferences")=Some(runtime.preferences()?);
 let(mut ready,mut want_close,mut close_started,mut clean,mut want_drain,mut draining)=(false,false,false,false,false,false);
 let mut navigations=std::collections::VecDeque::<PendingNavigation>::new();
 let mut sequence=0u64;let mut pending_receipt=None;let mut idle_ms=2u64;
 loop{
  let mut progressed=false;
  let mut ui_delivered=false;
  #[cfg(test)] test_hold(shared);
  check_navigation_deadline(shared,clean,&main,&control,&mut navigations)?;
  if shared.emergency.load(Ordering::Acquire){return Err(Error::Emergency)}
  if shared.ui_lost.load(Ordering::Acquire){return Err(Error::UiReceiptLost)}
  #[cfg(feature="experimental-compact-test-hooks")]
  shared.saved_revision.store(runtime.test_successful_save_revision()?,Ordering::Release);
  // Controls precede normal queue work and never wait on UI reply mailboxes.
  for _ in 0..CONTROL{check_navigation_deadline(shared,clean,&main,&control,&mut navigations)?;let command=match control.try_recv(){Ok(c)=>{progressed=true;c},Err(TryRecvError::Empty)=>break,Err(TryRecvError::Disconnected)=>return Err(Error::Emergency)};
   match command{
    Control::Close(deadline,reply)=>{shared.tighten_deadline(deadline);want_close=true;let _=reply.try_send(Ok(()));},
    Control::Drain(reply)=>{want_drain=true;want_close=true;*shared.accepting.lock().expect("admission")=false;let _=reply.try_send(Ok(()));},
    Control::ClosePanel(panel,reply)=>{let r=if clean||close_started{Err(Error::Closing)}else if !ready{Err(Error::NotReady)}else{runtime.close_panel(&panel.lease).map_err(Error::from)};let _=reply.try_send(r);ui_delivered=true;},
   }
  }
  check_navigation_deadline(shared,clean,&main,&control,&mut navigations)?;
  if !ready{ready=runtime.poll_start()?;if ready{progressed=true;shared.status(Status::Ready)}}
  check_navigation_deadline(shared,clean,&main,&control,&mut navigations)?;
  // Consume upstream only when the last numbered receipt was actually taken by
  // UI. Putting it into the downstream channel does not advance delivered.
  if pending_receipt.is_none()&&shared.delivered.load(Ordering::Acquire)==sequence{
   if let Some(receipt)=runtime.try_receipt()?{progressed=true;sequence=sequence.checked_add(1).ok_or_else(||Error::Invalid("preference receipt sequence exhausted".into()))?;pending_receipt=Some(NumberedReceipt{sequence,receipt});}
  }
  if let Some(receipt)=pending_receipt.take(){match receipts.try_send(receipt){Ok(())=>{progressed=true;},Err(mpsc::TrySendError::Full(receipt))=>pending_receipt=Some(receipt),Err(mpsc::TrySendError::Disconnected(_))=>return Err(Error::UiReceiptLost)}}
  if ready{
   if want_close{runtime.cancel_navigations();}
   // Independent of UI mailboxes and main admission. One pass is bounded by 32.
   let count=navigations.len();for _ in 0..count{let mut n=navigations.pop_front().unwrap();if n.poll(&mut runtime,shared.id)?{progressed=true;ui_delivered=true;}else{navigations.push_back(n);}}
  }
  if ready{let(cleanup,delivered)=runtime.poll_cleanup_with_activity()?;if delivered{progressed=true;ui_delivered=true;}check_navigation_deadline(shared,clean,&main,&control,&mut navigations)?;if want_close&&!close_started&&cleanup&&navigations.is_empty(){runtime.begin_close()?;close_started=true;progressed=true;shared.status(Status::Closing)}}
  check_navigation_deadline(shared,clean,&main,&control,&mut navigations)?;
  if close_started&&!clean{clean=runtime.poll_close()?;if clean{progressed=true;shared.status(Status::Clean)}}
  check_navigation_deadline(shared,clean,&main,&control,&mut navigations)?;
  if clean&&want_drain&&!draining{shared.seal();runtime.begin_drain()?;draining=true;progressed=true;shared.status(Status::Draining)}
  check_navigation_deadline(shared,clean,&main,&control,&mut navigations)?;
  if draining&&pending_receipt.is_none()&&shared.delivered.load(Ordering::Acquire)==sequence&&runtime.outputs_settled(){
   // Verified success returned by this call wins over clock crossing during it.
   if let Some(report)=runtime.poll_drain()?{
    if report.preference_receipts!=sequence{return Err(Error::Invalid("Owner/UI preference receipt count mismatch".into()))}
    // UI port must still exist at the graceful-completion linearization boundary.
    let _boundary=shared.ui_lifecycle.lock().expect("UI delivery boundary");
    if shared.ui_lost.load(Ordering::Acquire){return Err(Error::UiReceiptLost)}
    // Main admission was sealed with close intent. Refuse any final accepted
    // envelopes explicitly rather than discarding their typed completions.
    for _ in 0..MAIN{match main.try_recv(){Ok(command)=>refuse(command,Error::Closing),Err(_)=>break}}
    shared.finished.store(true,Ordering::Release);shared.status(Status::Drained(report));return Ok(())
   }
  }
  check_navigation_deadline(shared,clean,&main,&control,&mut navigations)?;
  for _ in 0..4{check_navigation_deadline(shared,clean,&main,&control,&mut navigations)?;let command=match main.try_recv(){Ok(c)=>{progressed=true;c},Err(TryRecvError::Empty)=>break,Err(TryRecvError::Disconnected)=>return Err(Error::Emergency)};
   if want_close{refuse(command,Error::Closing);ui_delivered=true;continue}if !ready{refuse(command,Error::NotReady);ui_delivered=true;continue}
   match command{
    Main::Search(search,reply)=>{
     if navigations.len()>=MAIN{let _=reply.try_send(Err(Error::Full));ui_delivered=true;continue}
     match runtime.search(search){Ok(id)=>navigations.push_back(PendingNavigation{id,reply:NavigationReply::Search(reply),result:None}),Err(e)=>{let _=reply.try_send(Err(e.into()));ui_delivered=true;}}
    },
    Main::Open(open,reply)=>{
     if navigations.len()>=MAIN{let _=reply.try_send(Err(Error::Full));ui_delivered=true;continue}
     match runtime.open_directory(open.ticket,open.path,open.expected,open.cancel,open.reply,open.query_generation,open.options){Ok(Some(id))=>navigations.push_back(PendingNavigation{id,reply:NavigationReply::Open(reply),result:None}),Ok(None)=>{let _=reply.try_send(Ok(None));ui_delivered=true;},Err(e)=>{let _=reply.try_send(Err(e.into()));ui_delivered=true;}}
    },
    Main::Send(panel,command,reply)=>{let _=reply.try_send(runtime.send(&panel.lease,command).map_err(Error::from));ui_delivered=true;},
   }
  }
  if ui_delivered { shared.wake_ui(); }
  check_navigation_deadline(shared,clean,&main,&control,&mut navigations)?;
  // Stay responsive (1 ms fallback while unpark handles instant delivery) during in-flight
  // navigations; back off to 64 ms when idle so background CPU stays near zero.
  idle_ms=if progressed || !navigations.is_empty(){1}else{(idle_ms*2).min(64)};
  let wait=shared.shutdown_deadline.lock().expect("shutdown deadline").map_or(Duration::from_millis(idle_ms),|deadline|Duration::from_millis(idle_ms).min(deadline.saturating_duration_since(Instant::now())));
  thread::park_timeout(wait);
 }
}
#[cfg(all(test,windows))]
#[path="compact_desktop_owner_tests.rs"]mod tests;

// Private test gate holds only this owned supervisor; never a production API.
#[cfg(test)]struct TestGate{entered:AtomicBool,release:AtomicBool}
#[cfg(test)]fn test_hold(shared:&Shared){let gate=shared.hold.lock().unwrap().take();if let Some(gate)=gate{gate.entered.store(true,Ordering::Release);let deadline=std::time::Instant::now()+Duration::from_secs(30);while !gate.release.load(Ordering::Acquire)&&std::time::Instant::now()<deadline{thread::park_timeout(Duration::from_millis(1));}}}

#[cfg(test)]struct TestHold{gate:Arc<TestGate>,wake:thread::Thread}
#[cfg(test)]impl Drop for TestHold{fn drop(&mut self){self.gate.release.store(true,Ordering::Release);self.wake.unpark();}}
