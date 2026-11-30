//! Recyclable in-process panel admission. No historical session tombstones.
//! Retirement acknowledges logical panel removal, NOT native handle release.
use super::*;
use std::sync::{Mutex,Weak};
const LIMIT:usize=32;
#[derive(Default)]
pub(super) struct Admissions { state:Mutex<State> }
#[derive(Default)]
struct State { next:u64, active:HashMap<u64,Weak<Admission>> }
pub(super) struct Admission { owner:Weak<Admissions>, ticket:Ticket, pub(super) epoch:u64, revoked:AtomicBool, submitted:AtomicBool, reply:Mutex<Option<SyncSender<DirectoryUpdate>>> }
/// Non-cloneable, non-serializable authority for one admitted panel lifetime.
pub struct SessionCap { inner:Arc<Admission> }
impl SessionCap { pub fn ticket(&self)->Ticket{self.inner.ticket} pub fn epoch(&self)->u64{self.inner.epoch} }
#[derive(Debug,PartialEq,Eq)]
pub struct RetireAck {pub ticket:Ticket,pub nonce:u64,pub epoch:u64}
#[derive(Debug,PartialEq,Eq)]
pub enum RetireError { Full, Rejected(String), Disconnected }
pub(super) struct Envelope { admission:Arc<Admission>, command:Command }
pub(super) struct Retirement { admission:Arc<Admission>,nonce:u64,reply:SyncSender<Result<RetireAck,String>> }
impl Admissions {
 fn valid(&self,cap:&SessionCap)->Result<(),String>{
  if !cap.inner.owner.upgrade().is_some_and(|o|std::ptr::eq(Arc::as_ptr(&o),self)) {return Err("Foreign compact session capability".into())}
  if cap.inner.revoked.load(Ordering::Acquire){return Err("Compact session capability retired".into())} Ok(())
 }
 fn allocate(self:&Arc<Self>,ticket:Ticket)->Result<SessionCap,String>{
  let mut s=self.state.lock().map_err(error)?;s.active.retain(|_,w|w.strong_count()!=0);
  if s.active.len()>=LIMIT{return Err("Compact current/retiring capability budget exhausted".into())}
  s.next=s.next.checked_add(1).ok_or("Compact capability epoch exhausted")?;
  let inner=Arc::new(Admission{owner:Arc::downgrade(self),ticket,epoch:s.next,revoked:AtomicBool::new(false),submitted:AtomicBool::new(false),reply:Mutex::new(None)});
  s.active.insert(inner.epoch,Arc::downgrade(&inner));Ok(SessionCap{inner})
 }
}
fn command_ticket(command:&Command)->Option<Ticket>{match command{
 Command::Search{ticket,..}=>Some(*ticket),
 Command::Directory(c)=>match c {
  DirectoryCommand::Page{ticket,..}|DirectoryCommand::Options{ticket,..}|DirectoryCommand::Refresh{ticket,..}
  |DirectoryCommand::Select{ticket,..}|DirectoryCommand::Anchor{ticket,..}|DirectoryCommand::Capture{ticket,..}
  |DirectoryCommand::CaptureSelection{ticket,..}|DirectoryCommand::Details{ticket,..}
  |DirectoryCommand::CaptureMemory{ticket,..}|DirectoryCommand::RestoreSelectionMemory{ticket,..}|DirectoryCommand::RestoreMemory{ticket,..}=>Some(*ticket),_=>None},_=>None}}
impl Client {
 pub fn new_session(&self,ticket:Ticket)->Result<SessionCap,String>{
  if !self.scoped{return Err("SessionCap requires scoped compact client".into())}
  if self.stop.load(Ordering::Acquire){return Err("Compact actor stopped".into())}self.admissions.allocate(ticket)
 }
 pub fn send_for(&self,cap:&SessionCap,command:Command)->Result<(),String>{
  let _lock=self.admissions.state.lock().map_err(error)?;self.admissions.valid(cap)?;
  if command_ticket(&command)!=Some(cap.ticket()){return Err("Compact command/capability Ticket mismatch or unsupported command".into())}
  let search=matches!(&command,Command::Search{..});
  if search==cap.inner.submitted.load(Ordering::Acquire){return Err("Compact capability requires exactly one initial Search".into())}
  if self.stop.load(Ordering::Acquire){return Err("Compact actor stopped".into())}
  let output=if let Command::Search{reply,..}=&command{Some(reply.clone())}else{None};
  self.tx.try_send(Input::Admitted(Envelope{admission:cap.inner.clone(),command})).map_err(error)?;
  if search{*cap.inner.reply.lock().map_err(error)?=output;cap.inner.submitted.store(true,Ordering::Release)}Ok(())
 }
 pub fn try_retire(&self,cap:&SessionCap,nonce:u64)->Result<Receiver<Result<RetireAck,String>>,RetireError>{
  let _lock=self.admissions.state.lock().map_err(|e|RetireError::Rejected(error(e)))?;self.admissions.valid(cap).map_err(RetireError::Rejected)?;
  if self.stop.load(Ordering::Acquire){return Err(RetireError::Disconnected)}
  let(tx,rx)=mpsc::sync_channel(1);
  self.retire.try_send(Retirement{admission:cap.inner.clone(),nonce,reply:tx}).map_err(|e|match e{mpsc::TrySendError::Full(_)=>RetireError::Full,mpsc::TrySendError::Disconnected(_)=>RetireError::Disconnected})?;
  cap.inner.revoked.store(true,Ordering::Release);Ok(rx)
 }
}
// Reply-bearing commands receive an explicit failure if their queued capability
// was revoked. A disconnected/full caller mailbox is never synchronously waited on.
fn rejected(command:Command,admission:&Admission,pending:&mut Pending){
 let message="Compact panel capability retired or replaced".to_owned();
 let output=match command{
 Command::Search{ticket,reply,..}=>Some((reply,DirectoryUpdate::Error{ticket,message})),
 Command::Directory(DirectoryCommand::Capture{ticket,request,reply,..}|DirectoryCommand::CaptureSelection{ticket,request,reply,..})=>Some((reply,DirectoryUpdate::Captured{ticket,request,result:Err(message)})),
 Command::Directory(DirectoryCommand::CaptureMemory{ticket,request,reply,..})=>Some((reply,DirectoryUpdate::MemoryCaptured{ticket,revision:0,request,result:Err(message)})),
 Command::Directory(DirectoryCommand::RestoreMemory{ticket,request,..}|DirectoryCommand::RestoreSelectionMemory{ticket,request,..})=>admission.reply.lock().ok().and_then(|r|r.clone()).map(|reply|(reply,DirectoryUpdate::MemoryRestored{ticket,request,result:Err(message)})),
 _=>None};
 if let Some((reply,event))=output{pending.terminal(reply,event)}
}
impl Actor {
 pub(super) fn admitted(&mut self,envelope:Envelope){
  let Envelope{admission,command}=envelope;
  if admission.revoked.load(Ordering::Acquire){rejected(command,&admission,&mut self.pending);return}
  let search=matches!(&command,Command::Search{..});
  if !search&&!self.panels.get(&admission.ticket.session).is_some_and(|p|p.ticket==admission.ticket&&p.admission_epoch==Some(admission.epoch)){rejected(command,&admission,&mut self.pending);return}
  self.pending.context=Some(admission.clone());
  self.command_inner(command,Some(admission));
  self.pending.context=None;
 }
 pub(super) fn retire_panel(&mut self,r:Retirement){
  // Serialize with successful enqueue + revoke: the consumer may run immediately
  // after try_send but must not ACK before its producer publishes revocation.
  if let Some(owner)=r.admission.owner.upgrade(){
   match owner.state.lock(){Ok(_lock)=>{},Err(_)=>{let _=r.reply.try_send(Err("Compact admission lock poisoned".into()));return}}
  }
  self.prepared_panels.remove(&r.admission.epoch); // Drop native target before retirement ACK.
  let a=&r.admission;let mut result=Ok(());let mut terminal_pending=self.retired_replies.iter().any(|x|x.admission.epoch==a.epoch);
  self.pending.retire(a);
  if self.panels.get(&a.ticket.session).is_some_and(|p|p.ticket==a.ticket&&p.admission_epoch==Some(a.epoch)){
   if let Some(mut p)=self.panels.remove(&a.ticket.session){
    p.cancel.cancel();
    terminal_pending|=self.complete_retired_restore(&mut p);
    if p.selection.cap.is_some(){match self.drop_panel_selection(a.ticket.session){
     Ok(())=>{self.closed_selections.remove(&a.ticket.session);},
     Err(QueryFailure::Paused)=>{self.closed_selections.insert(a.ticket.session);},
     Err(QueryFailure::Failure(e))=>{self.closed_selections.insert(a.ticket.session);self.fail(e.clone());result=Err(e);},
    }}
   }
  }
  if !terminal_pending {if let Some(owner)=a.owner.upgrade(){match owner.state.lock(){Ok(mut s)=>{s.active.remove(&a.epoch);},Err(_)=>{result=Err("Compact admission lock poisoned".into());}}}}
  let _=r.reply.try_send(result.map(|()|RetireAck{ticket:a.ticket,nonce:r.nonce,epoch:a.epoch}));
 }
}

#[cfg(any(test,feature="experimental-compact-test-hooks"))]
pub struct DispatchHold { release:Arc<AtomicBool>,entered:Receiver<()> }
#[cfg(any(test,feature="experimental-compact-test-hooks"))]
impl DispatchHold {pub fn wait_entered(&self,timeout:Duration)->Result<(),String>{self.entered.recv_timeout(timeout).map_err(error)}}
#[cfg(any(test,feature="experimental-compact-test-hooks"))]
impl Drop for DispatchHold{fn drop(&mut self){self.release.store(true,Ordering::Release);}}
#[cfg(any(test,feature="experimental-compact-test-hooks"))]
pub(super) struct Hold {release:Arc<AtomicBool>,entered:SyncSender<()>}
#[cfg(any(test,feature="experimental-compact-test-hooks"))]
impl Hold {pub(super) fn run(self,stop:&AtomicBool){let _=self.entered.try_send(());let end=std::time::Instant::now()+Duration::from_secs(30);while !self.release.load(Ordering::Acquire)&&!stop.load(Ordering::Acquire)&&std::time::Instant::now()<end{thread::sleep(Duration::from_millis(1));}}}
#[cfg(any(test,feature="experimental-compact-test-hooks"))]
impl Client {
 /// Test-only bounded RAII hold. Never an operation-pause/handle-release receipt.
 pub fn test_hold_dispatch(&self)->Result<DispatchHold,String>{let release=Arc::new(AtomicBool::new(false));let(tx,entered)=mpsc::sync_channel(1);self.control.try_send(Control::Hold(Hold{release:release.clone(),entered:tx})).map_err(error)?;Ok(DispatchHold{release,entered})}
 pub fn test_panel_epoch(&self,ticket:Ticket)->Result<Receiver<Option<u64>>,String>{let(tx,rx)=mpsc::sync_channel(1);self.control.try_send(Control::PanelEpoch(ticket,tx)).map_err(error)?;Ok(rx)}
 pub fn test_dispatch_barrier(&self)->Result<Receiver<()>,String>{let(tx,rx)=mpsc::sync_channel(1);self.tx.try_send(Input::Barrier(tx)).map_err(error)?;Ok(rx)}
}

impl Admission {pub(super) fn is_revoked(&self)->bool{self.revoked.load(Ordering::Acquire)}}
struct PendingRow {
 tag:Option<Arc<Admission>>,reply:SyncSender<DirectoryUpdate>,event:DirectoryUpdate,
 #[cfg(feature="experimental-compact-hot-display")] fence:Option<super::display_hot::OutputFence>,
 // A rejected accepted display reply must survive admission retirement/Full.
 #[cfg(feature="experimental-compact-hot-display")] display_terminal:bool,
}
impl PendingRow {
 fn plain(tag:Option<Arc<Admission>>,reply:SyncSender<DirectoryUpdate>,event:DirectoryUpdate)->Self{Self{tag,reply,event,
  #[cfg(feature="experimental-compact-hot-display")] fence:None,
  #[cfg(feature="experimental-compact-hot-display")] display_terminal:false,
 }}
 fn retired(&mut self)->bool{
  #[cfg(feature="experimental-compact-hot-display")]
  if self.fence.is_some()||self.display_terminal {self.reject_display(QueryFailure::Paused);return true}
  cancel_completion(&mut self.event)
 }
 #[cfg(feature="experimental-compact-hot-display")]
 fn reject_display(&mut self,why:QueryFailure){
  if let Some(f)=&self.fence{f.rejected(&why,super::hot_diagnostics::Kind::RejectedPage);}
  // Never overwrite an earlier error/defer. Only undelivered successful Page
  // data is replaced, retaining the old receiver and exact request coordinates.
  if let DirectoryUpdate::Page{ticket,revision,start,..}=&self.event {
   self.event=match why{
    QueryFailure::Paused=>DirectoryUpdate::PageDeferred{ticket:*ticket,revision:*revision,start:*start},
    QueryFailure::Failure(message)=>DirectoryUpdate::Error{ticket:*ticket,message},
   };
  }
  self.fence=None;self.display_terminal=true;
 }
}
#[derive(Default)]
pub(super) struct Pending {
 rows:VecDeque<PendingRow>,
 bindings:HashMap<u64,(Ticket,Weak<Admission>)>,context:Option<Arc<Admission>>,
 #[cfg(test)] pub(super) before_reply_emit:Option<Hold>,
}
impl Pending {
 pub(super) fn len(&self)->usize{self.rows.len()}
 pub(super) fn iter(&self)->impl Iterator<Item=(&SyncSender<DirectoryUpdate>,&DirectoryUpdate)>{self.rows.iter().map(|row|(&row.reply,&row.event))}
 pub(super) fn retain(&mut self,mut f:impl FnMut((&SyncSender<DirectoryUpdate>,&DirectoryUpdate))->bool){self.rows.retain(|row|f((&row.reply,&row.event)))}
 pub(super) fn bind(&mut self,t:Ticket,a:Option<&Arc<Admission>>){if let Some(a)=a{self.bindings.insert(t.session,(t,Arc::downgrade(a)));}else{self.bindings.remove(&t.session);}}
 fn retire(&mut self,a:&Admission){self.rows.retain_mut(|row|!row.tag.as_ref().is_some_and(|x|x.epoch==a.epoch)||row.retired());if self.bindings.get(&a.ticket.session).is_some_and(|(_,w)|w.upgrade().is_some_and(|x|x.epoch==a.epoch)){self.bindings.remove(&a.ticket.session);}}
 fn tag(&self,e:&DirectoryUpdate)->Option<Arc<Admission>>{let t=ipc::event_ticket(e);self.context.clone().or_else(||self.bindings.get(&t.session).filter(|(ticket,_)|*ticket==t).and_then(|(_,w)|w.upgrade()))}
 pub(super) fn emit(&mut self,r:&SyncSender<DirectoryUpdate>,mut e:DirectoryUpdate){
  #[cfg(test)] if is_completion(&e){if let Some(hold)=self.before_reply_emit.take(){assert!(completion_success(&e),"synchronous completion test hook requires actual success");hold.run(&AtomicBool::new(false));}}
  let tag=self.tag(&e);
  if tag.as_ref().is_some_and(|a|a.is_revoked())&&!cancel_completion(&mut e){return}
  match r.try_send(e){Ok(())|Err(TrySendError::Disconnected(_))=>{},Err(TrySendError::Full(e))=>{
   if matches!(&e,DirectoryUpdate::View(_)|DirectoryUpdate::IndexBackend{..}){if let Some(old)=self.rows.iter_mut().rev().find(|old|old.tag.as_ref().map(|a|a.epoch)==tag.as_ref().map(|a|a.epoch)&&ipc::event_ticket(&old.event)==ipc::event_ticket(&e)&&std::mem::discriminant(&old.event)==std::mem::discriminant(&e)){old.event=e;return}}
   assert!(self.rows.len()<128);self.rows.push_back(PendingRow::plain(tag,r.clone(),e));}}
 }
 fn terminal(&mut self,r:SyncSender<DirectoryUpdate>,e:DirectoryUpdate){match r.try_send(e){Ok(())|Err(TrySendError::Disconnected(_))=>{},Err(TrySendError::Full(e))=>{assert!(self.rows.len()<NORMAL_PENDING_HIGH_WATER);self.rows.push_back(PendingRow::plain(None,r,e));}}}
 fn send_row(&mut self,mut row:PendingRow){
  if row.tag.as_ref().is_some_and(|a|a.is_revoked())&&!row.retired(){return}
  #[cfg(feature="experimental-compact-hot-display")] let diagnostic=row.fence.as_ref().and_then(|f|f.diagnostic());
  match row.reply.try_send(row.event){
   Ok(())=>{#[cfg(feature="experimental-compact-hot-display")] if let Some(d)=diagnostic{d.emit(super::hot_diagnostics::Kind::DeliveredPage);}},
   Err(TrySendError::Disconnected(_))=>{#[cfg(feature="experimental-compact-hot-display")] if let Some(d)=diagnostic{d.emit(super::hot_diagnostics::Kind::DisconnectedPage);}},
   Err(TrySendError::Full(event))=>{#[cfg(feature="experimental-compact-hot-display")] if let Some(d)=diagnostic{d.emit(super::hot_diagnostics::Kind::FullPage);}assert!(self.rows.len()<128);row.event=event;self.rows.push_back(row)},}
 }
 pub(super) fn flush_one(&mut self){if let Some(row)=self.rows.pop_front(){
  // Fail closed if an old caller has not adopted the live validation callback.
  // Only the display-aware method may send a fenced success.
  #[cfg(feature="experimental-compact-hot-display")]
  if row.fence.is_some(){self.rows.push_back(row);return}
  self.send_row(row);
 }}
 #[cfg(feature="experimental-compact-hot-display")]
 pub(super) fn emit_display(&mut self,r:&SyncSender<DirectoryUpdate>,e:DirectoryUpdate,fence:super::display_hot::OutputFence,mut check:impl FnMut(&super::display_hot::OutputFence)->Result<(),QueryFailure>){
  assert!(matches!(&e,DirectoryUpdate::Page{..}),"only Page success may carry a display fence");
  let mut row=PendingRow::plain(self.tag(&e),r.clone(),e);row.fence=Some(fence);
  self.check_display(&mut row,&mut check);
  // Same capacity contract as emit; Full stores this exact fence for recheck.
  self.send_row(row);
 }
 #[cfg(feature="experimental-compact-hot-display")]
 fn check_display(&mut self,row:&mut PendingRow,check:&mut impl FnMut(&super::display_hot::OutputFence)->Result<(),QueryFailure>){
  if let Some(fence)=row.fence.as_ref(){
   if row.tag.as_ref().is_some_and(|a|a.is_revoked()){row.reject_display(QueryFailure::Paused);return}
   if let Err(why)=fence.validate_page_event(&row.event){row.reject_display(why);return}
   if let Err(why)=check(fence){row.reject_display(why)}
  }
 }
 #[cfg(feature="experimental-compact-hot-display")]
 pub(super) fn flush_one_display(&mut self,mut check:impl FnMut(&super::display_hot::OutputFence)->Result<(),QueryFailure>){
  if let Some(mut row)=self.rows.pop_front(){self.check_display(&mut row,&mut check);self.send_row(row)}
 }
}

// Retired restore completion retains one admission slot until delivered or its
// original mailbox disconnects. Thus repeated ACK/new-session cycles cannot grow
// an unbounded completion queue; at most LIMIT active+retiring slots exist.
pub(super) struct RetiredReply{admission:Arc<Admission>,reply:SyncSender<DirectoryUpdate>,event:DirectoryUpdate}
impl Actor{
 pub(super) fn complete_retired_restore(&mut self,p:&mut SearchPanel)->bool{
  let Some(a)=p._admission_guard.as_ref()else{return false};
  if let Some((ticket,request,_))=p.restore.take(){let event=DirectoryUpdate::MemoryRestored{ticket,request,result:Err("Compact panel retired or replaced".into())};
   if let Err(TrySendError::Full(event))=p.reply.try_send(event){assert!(self.retired_replies.len()<LIMIT);self.retired_replies.push_back(RetiredReply{admission:a.clone(),reply:p.reply.clone(),event});return true}
  }false
 }
 pub(super) fn flush_retired_replies(&mut self){let n=self.retired_replies.len();for _ in 0..n{let Some(RetiredReply{admission,reply,event})=self.retired_replies.pop_front()else{break};match reply.try_send(event){
  Err(TrySendError::Full(event))=>self.retired_replies.push_back(RetiredReply{admission,reply,event}),
  Ok(())|Err(TrySendError::Disconnected(_))=>{if admission.is_revoked(){if let Some(owner)=admission.owner.upgrade(){if let Ok(mut s)=owner.state.lock(){s.active.remove(&admission.epoch);}}}}
 }}}
}

fn is_completion(e:&DirectoryUpdate)->bool{matches!(e,DirectoryUpdate::Captured{..}|DirectoryUpdate::MemoryCaptured{..}|DirectoryUpdate::MemoryRestored{..})}
// Only undelivered success data is revoked. An original storage/validation error
// remains the first error; completion type/request/old receiver are unchanged.
fn cancel_completion(e:&mut DirectoryUpdate)->bool{
 let message="Compact panel retired before reply delivery";
 match e{
 DirectoryUpdate::Captured{result,..}=>{if result.is_ok(){*result=Err(message.into())}true},
 DirectoryUpdate::MemoryCaptured{result,..}=>{if result.is_ok(){*result=Err(message.into())}true},
 DirectoryUpdate::MemoryRestored{result,..}=>{if result.is_ok(){*result=Err(message.into())}true},
 _=>false}
}
#[cfg(test)]
impl Client{pub(super) fn test_hold_next_completion(&self)->Result<DispatchHold,String>{let release=Arc::new(AtomicBool::new(false));let(tx,entered)=mpsc::sync_channel(1);self.control.try_send(Control::BeforeReplyEmit(Hold{release:release.clone(),entered:tx})).map_err(error)?;Ok(DispatchHold{release,entered})}}

#[cfg(test)]
fn completion_success(e:&DirectoryUpdate)->bool{match e{DirectoryUpdate::Captured{result,..}=>result.is_ok(),DirectoryUpdate::MemoryCaptured{result,..}=>result.is_ok(),DirectoryUpdate::MemoryRestored{result,..}=>result.is_ok(),_=>false}}

#[cfg(test)]
mod terminal_tests{
 use super::*;
 #[test]fn compact_cap_memory_restored_pending_success_becomes_error_not_new_epoch(){
  let admissions=Arc::new(Admissions::default());let ticket=Ticket{session:1,lane:Lane::Directory,generation:1};let old=admissions.allocate(ticket).unwrap();let new=admissions.allocate(ticket).unwrap();let mut pending=Pending::default();
  let(oldtx,oldrx)=mpsc::sync_channel(1);let(newtx,newrx)=mpsc::sync_channel(1);
  for tx in [&oldtx,&newtx]{tx.try_send(DirectoryUpdate::Error{ticket,message:"sentinel".into()}).unwrap();}
  let event=||DirectoryUpdate::MemoryRestored{ticket,request:7,result:Ok(fm_contracts::MemoryRestoreSummary{selected:0,wanted_selected:0,expanded:0,wanted_expanded:0,notice:String::new()})};
  pending.context=Some(old.inner.clone());pending.emit(&oldtx,event());pending.context=Some(new.inner.clone());pending.emit(&newtx,event());pending.context=None;
  old.inner.revoked.store(true,Ordering::Release);pending.retire(&old.inner);assert_eq!(pending.len(),2);
  oldrx.try_recv().unwrap();newrx.try_recv().unwrap();pending.flush_one();pending.flush_one();
  assert!(matches!(oldrx.try_recv().unwrap(),DirectoryUpdate::MemoryRestored{result:Err(_),..}));
  assert!(matches!(newrx.try_recv().unwrap(),DirectoryUpdate::MemoryRestored{result:Ok(_),..}));assert_eq!(pending.len(),0);
  let mut e=DirectoryUpdate::MemoryRestored{ticket,request:8,result:Err("original storage error".into())};assert!(cancel_completion(&mut e));assert!(matches!(e,DirectoryUpdate::MemoryRestored{result:Err(e),..}if e=="original storage error"));
 }
}

#[path="compact_prepared_panel.rs"] mod prepared;
pub use prepared::{PreparedReady,PreparedCommitAck};
pub(super) use prepared::{Prepare,Commit,Prepared};
