//! Bounded asynchronous pane for the explicit desktop experiment.
//! Supervisor admission is not backend completion. Each accepted reply-bearing
//! request retains one of 32 credits until its original destination is delivered
//! or disconnected. Retired routes retain only their completion mailbox.
use crate::{compact_desktop_owner::{Handle,Panel,Pending,OpenDirectory,Error},compact_runtime::{self,Search},DirectoryCommand};
use fm_contracts::*;
use std::{path::PathBuf,sync::mpsc::{self,Receiver,SyncSender,TryRecvError,TrySendError},collections::VecDeque};
const OUTPUT:usize=64;
const COMMANDS:usize=32;
#[derive(Clone,Debug)]
pub struct Intent{pub ticket:Ticket,pub path:PathBuf,pub expected:Option<FileId>,pub scope:Option<fm_index::Scope>,pub options:ViewOptions,pub query_generation:u64}
struct Route{id:u64,panel:Panel,intent:Intent,rx:Receiver<DirectoryUpdate>,cancel:Cancel,disconnected:bool,buffered:VecDeque<DirectoryUpdate>}
enum Admission{Search(Pending<Panel>),Directory(Pending<Option<Panel>>)}
struct Staged{id:u64,intent:Intent,rx:Receiver<DirectoryUpdate>,cancel:Cancel,admission:Admission}
#[derive(Clone,Copy)]
enum ReplyKind{Captured(Ticket,u64),Memory(Ticket,u64,u64),Restored(Ticket,u64),Visible(Ticket),Expanded(Ticket)}
enum Terminal{Update(DirectoryUpdate),Visible(Result<Option<(u64,RowId)>,String>),Expanded(Option<u64>)}
impl ReplyKind{
 fn ticket(self)->Ticket{match self{Self::Captured(t,_)|Self::Memory(t,_,_)|Self::Restored(t,_)|Self::Visible(t)|Self::Expanded(t)=>t}}
 fn request(self)->Option<u64>{match self{Self::Captured(_,r)|Self::Memory(_,_,r)|Self::Restored(_,r)=>Some(r),_=>None}}
 fn error(self,message:String)->Terminal{match self{
  Self::Captured(ticket,request)=>Terminal::Update(DirectoryUpdate::Captured{ticket,request,result:Err(message)}),
  Self::Memory(ticket,revision,request)=>Terminal::Update(DirectoryUpdate::MemoryCaptured{ticket,revision,request,result:Err(message)}),
  Self::Restored(ticket,request)=>Terminal::Update(DirectoryUpdate::MemoryRestored{ticket,request,result:Err(message)}),
  Self::Visible(_)=>Terminal::Visible(Err(message)),Self::Expanded(_)=>Terminal::Expanded(None),
 }}
 fn matches(self,event:&Terminal)->bool{match(self,event){
  (Self::Captured(t,r),Terminal::Update(DirectoryUpdate::Captured{ticket,request,..}))|(Self::Memory(t,_,r),Terminal::Update(DirectoryUpdate::MemoryCaptured{ticket,request,..}))|(Self::Restored(t,r),Terminal::Update(DirectoryUpdate::MemoryRestored{ticket,request,..}))=>t==*ticket&&r==*request,
  (Self::Visible(_),Terminal::Visible(_))|(Self::Expanded(_),Terminal::Expanded(_))=>true,_=>false,
 }}
}
enum Direct{
 Update{original:SyncSender<DirectoryUpdate>,rx:Receiver<DirectoryUpdate>},
 Visible{original:SyncSender<Result<Option<(u64,RowId)>,String>>,rx:Receiver<Result<Option<(u64,RowId)>,String>>},
 Expanded{original:Option<SyncSender<u64>>,rx:Receiver<u64>},
}
impl Direct{
 fn receive(&self)->Result<Terminal,TryRecvError>{match self{Self::Update{rx,..}=>rx.try_recv().map(Terminal::Update),Self::Visible{rx,..}=>rx.try_recv().map(Terminal::Visible),Self::Expanded{rx,..}=>rx.try_recv().map(|n|Terminal::Expanded(Some(n)))}}
 fn deliver(&mut self,event:Terminal)->Result<(),Terminal>{match(self,event){
  (Self::Update{original,..},Terminal::Update(e))=>match original.try_send(e){Ok(())|Err(TrySendError::Disconnected(_))=>Ok(()),Err(TrySendError::Full(e))=>Err(Terminal::Update(e))},
  (Self::Visible{original,..},Terminal::Visible(e))=>match original.try_send(e){Ok(())|Err(TrySendError::Disconnected(_))=>Ok(()),Err(TrySendError::Full(e))=>Err(Terminal::Visible(e))},
  (Self::Expanded{original,..},Terminal::Expanded(None))=>{original.take();Ok(())},
  (Self::Expanded{original,..},Terminal::Expanded(Some(n)))=>match original.as_ref().unwrap().try_send(n){Ok(())|Err(TrySendError::Disconnected(_))=>Ok(()),Err(TrySendError::Full(n))=>Err(Terminal::Expanded(Some(n)))},
  (_,other)=>Err(other),
 }}
}
struct Reply{kind:ReplyKind,direct:Option<Direct>}
impl Reply{
 fn prepare(command:&mut DirectoryCommand)->Option<Self>{
  match command{
   DirectoryCommand::SelectVisibleRow{ticket,reply,..}=>{let(tx,rx)=mpsc::sync_channel(1);let original=std::mem::replace(reply,tx);return Some(Self{kind:ReplyKind::Visible(*ticket),direct:Some(Direct::Visible{original,rx})})},
   DirectoryCommand::ExpandObserved{ticket,reply,..}=>{let(tx,rx)=mpsc::sync_channel(1);let original=Some(std::mem::replace(reply,tx));return Some(Self{kind:ReplyKind::Expanded(*ticket),direct:Some(Direct::Expanded{original,rx})})},_=>{}
  }
  let(kind,reply)=match command{
   DirectoryCommand::Capture{ticket,request,reply,..}|DirectoryCommand::CaptureSelection{ticket,request,reply,..}|DirectoryCommand::CaptureOpenDirectory{ticket,request,reply,..}=>(ReplyKind::Captured(*ticket,*request),reply),
   DirectoryCommand::CaptureMemory{ticket,revision,request,reply,..}=>(ReplyKind::Memory(*ticket,revision.unwrap_or(0),*request),reply),
   DirectoryCommand::RestoreMemory{ticket,request,..}|DirectoryCommand::RestoreSelectionMemory{ticket,request,..}=>return Some(Self{kind:ReplyKind::Restored(*ticket,*request),direct:None}),_=>return None,
  };
  let(tx,rx)=mpsc::sync_channel(1);let original=std::mem::replace(reply,tx);Some(Self{kind,direct:Some(Direct::Update{original,rx})})
 }
}
struct Completion{
 route:u64,pending:Option<Pending<()>>,reply:Option<Reply>,terminal:Option<Terminal>,
 admission_error:Option<Error>,admission_unknown:bool,source_disconnected:bool,
 options:Option<(u64,ViewOptions)>,
}
pub enum Event{
 Committed(Intent),OptionsCommitted(Intent),Update(DirectoryUpdate),
 /// Dedicated restore completion, never a current projection update.
 Completion{route:u64,ticket:Ticket,update:DirectoryUpdate},Refused(Error),CommandRefused(Error),
 /// The accepted request's outcome could not be recovered from either channel.
 /// This does not claim that it was unexecuted and must not trigger a blind retry.
 CompletionUnknown{ticket:Ticket,request:Option<u64>},Closed,
}
fn retryable_close(error:&Error)->bool{matches!(error,Error::Full|Error::Runtime(compact_runtime::Error::State("retirement capacity busy; poll_cleanup")))}
fn unsupported()->Error{Error::Runtime(compact_runtime::Error::Unsupported(compact_runtime::QuerySupportError::UnsupportedOptions("Pane command does not yet have a supported completion contract".into())))}
fn supported_ticket(command:&DirectoryCommand,ordinary:bool)->Result<Ticket,Error>{match command{
 DirectoryCommand::CaptureOpenDirectory{ticket,..}|DirectoryCommand::SelectVisibleRow{ticket,..}|DirectoryCommand::FocusFile{ticket,..}|DirectoryCommand::ExpandObserved{ticket,..}|DirectoryCommand::ToggleVisibleRow{ticket,..}|DirectoryCommand::Expand{ticket,..}|DirectoryCommand::AlphabetJump{ticket,..}|DirectoryCommand::Diagnostics{ticket,..}|DirectoryCommand::Compare{ticket,..} if ordinary=>Ok(*ticket),
 DirectoryCommand::Page{ticket,..}|DirectoryCommand::Select{ticket,..}|DirectoryCommand::Anchor{ticket,..}|DirectoryCommand::Options{ticket,..}|DirectoryCommand::Refresh{ticket,..}|DirectoryCommand::Details{ticket,..}
 |DirectoryCommand::Capture{ticket,..}|DirectoryCommand::CaptureSelection{ticket,..}|DirectoryCommand::CaptureMemory{ticket,..}|DirectoryCommand::RestoreMemory{ticket,..}|DirectoryCommand::RestoreSelectionMemory{ticket,..}=>Ok(*ticket),
 // Dedicated non-DirectoryUpdate replies and identity-sensitive navigation must
 // not be admitted until their typed completion adapters exist. No fake u64 ACK.
 _=>Err(unsupported()),
}}
/// Retain a closing Pane until Closed. Dropping it is emergency abandonment, not
/// a clean-close receipt. Full original reply mailboxes intentionally retain credit.
pub struct Pane{
 handle:Handle,current:Option<Route>,staged:Option<Staged>,retiring:Vec<Route>,commands:VecDeque<Completion>,
 next:u64,closing:bool,close:Option<Pending<()>>,close_failed:bool,closed:bool,
}
impl Pane{
 pub fn new(handle:Handle)->Self{Self{handle,current:None,staged:None,retiring:Vec::new(),commands:VecDeque::new(),next:0,closing:false,close:None,close_failed:false,closed:false}}
 pub fn instance_id(&self)->u64{self.handle.instance_id()}
 pub fn current(&self)->Option<&Intent>{self.current.as_ref().map(|r|&r.intent)}
 pub fn route_epoch(&self)->Option<u64>{self.current.as_ref().map(|r|r.id)}
 pub fn is_busy(&self)->bool{self.staged.is_some()||self.closing}
 pub fn is_closed(&self)->bool{self.closed}
 #[cfg(test)] pub(crate) fn test_completion_state(&self)->(usize,usize,usize){(self.commands.len(),self.commands.iter().filter(|c|c.pending.is_some()).count(),self.commands.iter().filter(|c|c.terminal.is_some()).count())}
 pub fn navigate(&mut self,intent:Intent)->Result<(),Error>{
  if self.closing||self.closed{return Err(Error::Closing)}
  if self.staged.is_some()||self.retiring.len()>=COMMANDS{return Err(Error::Full)}
  if let Some(current)=&self.current{if intent.ticket.session!=current.intent.ticket.session||intent.ticket.lane!=current.intent.ticket.lane||intent.ticket.generation<=current.intent.ticket.generation{return Err(Error::Invalid("pane navigation requires same session/lane and a fresh generation".into()))}}
  if intent.scope.is_none(){fm_directory::service::check_scoped_options(&intent.options).map_err(|e|Error::Runtime(compact_runtime::Error::Unsupported(compact_runtime::QuerySupportError::UnsupportedOptions(e))))?;}
  let id=self.next.checked_add(1).ok_or_else(||Error::Invalid("pane route identity exhausted".into()))?;
  let(reply,rx)=mpsc::sync_channel(OUTPUT);let cancel=Cancel::default();
  let admission=match intent.scope{
   Some(scope)=>Admission::Search(self.handle.search(Search{ticket:intent.ticket,path:intent.path.clone(),expected:intent.expected,scope,options:intent.options.clone(),query_generation:intent.query_generation,cancel:cancel.clone(),reply})?),
   None=>Admission::Directory(self.handle.open_directory(OpenDirectory{ticket:intent.ticket,path:intent.path.clone(),expected:intent.expected,options:intent.options.clone(),query_generation:intent.query_generation,cancel:cancel.clone(),reply})?),
  };
  self.next=id;self.staged=Some(Staged{id,intent,rx,cancel,admission});Ok(())
 }
 pub fn send(&mut self,mut command:DirectoryCommand)->Result<(),Error>{
  if self.closing||self.closed{return Err(Error::Closing)}
  if self.commands.len()>=COMMANDS{return Err(Error::Full)}
  let route=self.current.as_ref().ok_or(Error::NotReady)?;
  let ticket=supported_ticket(&command,route.intent.scope.is_none())?;
  if ticket!=route.intent.ticket{return Err(Error::Invalid("foreign or stale pane ticket".into()))}
  if route.intent.scope.is_none(){fm_directory::service::check_scoped_command(&command).map_err(|e|Error::Runtime(compact_runtime::Error::Unsupported(compact_runtime::QuerySupportError::UnsupportedOptions(e))))?;}
  let options=match &command{DirectoryCommand::Options{query_generation,options,..}=>{
   let admitted_max=self.commands.iter().filter(|c|c.route==route.id).filter_map(|c|c.options.as_ref().map(|(generation,_)|*generation)).max().unwrap_or(route.intent.query_generation).max(route.intent.query_generation);
   if *query_generation<=admitted_max{return Err(Error::Invalid("pane options require a newer query generation, including in-flight options".into()))}
   Some((*query_generation,options.clone()))},_=>None};
  // &mut self and the prechecked shared bound reserve one credit across submit.
  // Full/failed submit drops only the local private relay, never emits a terminal.
  let reply=Reply::prepare(&mut command);let pending=self.handle.send(&route.panel,command)?;
  self.commands.push_back(Completion{route:route.id,pending:Some(pending),reply,terminal:None,admission_error:None,admission_unknown:false,source_disconnected:false,options});Ok(())
 }
 pub fn begin_close(&mut self){self.closing=true;if let Some(s)=&self.staged{s.cancel.cancel();}}
 fn retire_current(&mut self){if let Some(old)=self.current.take(){old.cancel.cancel();self.retiring.push(old);}}
 fn receive_route(route:&mut Route,current:bool,commands:&mut VecDeque<Completion>,out:&mut Vec<Event>){
  if !current{route.buffered.clear();}
  if route.disconnected{return}
  // Do not attribute an untagged mailbox receipt until every earlier restore's
  // supervisor admission has settled. A known refusal consumes its own credit
  // before matching any actual backend result, including duplicate request IDs.
  // The backend admission reply is independent of this bounded output mailbox.
  if commands.iter().any(|c|c.route==route.id&&c.pending.is_some()&&c.reply.as_ref().is_some_and(|r|r.direct.is_none())){return}
  for _ in 0..OUTPUT{if current&&route.buffered.len()>=OUTPUT{break}match route.rx.try_recv(){
   Ok(event)=>{
    if matches!(&event,DirectoryUpdate::MemoryRestored{..}){
     // Each accepted call occupies a separate credit, even identical request IDs.
     let event=Terminal::Update(event);
     if let Some(c)=commands.iter_mut().find(|c|c.route==route.id&&c.pending.is_none()&&c.admission_error.is_none()&&c.terminal.is_none()&&c.reply.as_ref().is_some_and(|r|r.direct.is_none()&&r.kind.matches(&event))){c.terminal=Some(event);}
     // Unclaimed restore completions are never applied to the new lifetime.
    }else if current{route.buffered.push_back(event);}
   },
   Err(TryRecvError::Empty)=>break,
   Err(TryRecvError::Disconnected)=>{route.disconnected=true;for c in commands.iter_mut().filter(|c|c.route==route.id&&c.reply.as_ref().is_some_and(|r|r.direct.is_none())){c.source_disconnected=true;}if current{out.push(Event::CommandRefused(Error::Disconnected));}break},
  }}
 }
 fn poll_commands(&mut self,out:&mut Vec<Event>){
  let n=self.commands.len();for _ in 0..n{let mut c=self.commands.pop_front().unwrap();
   // A real backend result wins over an uncertain supervisor completion channel.
   if c.terminal.is_none(){if let Some(direct)=c.reply.as_ref().and_then(|r|r.direct.as_ref()){match direct.receive(){
    Ok(event)=>{if c.reply.as_ref().unwrap().kind.matches(&event){c.terminal=Some(event)}else{c.source_disconnected=true;c.admission_unknown=true;}},
    Err(TryRecvError::Empty)=>{},Err(TryRecvError::Disconnected)=>c.source_disconnected=true,
   }}}
   if let Some(mut pending)=c.pending.take(){match pending.poll(){
    Ok(None)=>c.pending=Some(pending),
    Ok(Some(()))=>{if let Some((generation,options))=c.options.take(){if let Some(route)=self.current.as_mut().filter(|r|r.id==c.route){if generation>route.intent.query_generation{route.intent.query_generation=generation;route.intent.options=options;out.push(Event::OptionsCommitted(route.intent.clone()));}}}},
    Err(Error::Disconnected)=>{c.admission_unknown=true;out.push(Event::CommandRefused(Error::Disconnected));},
    Err(e)=>{c.admission_error=Some(e.clone());out.push(Event::CommandRefused(e));},
   }}
   if c.terminal.is_none(){if let Some(reply)=&c.reply{
    if let Some(error)=&c.admission_error{c.terminal=Some(reply.kind.error(error.to_string()));}
    else if c.pending.is_none()&&c.source_disconnected{
     c.terminal=Some(reply.kind.error("accepted completion outcome unknown after backend reply channel disconnected; do not retry blindly".into()));
     out.push(Event::CompletionUnknown{ticket:reply.kind.ticket(),request:reply.kind.request()});
    }
   }}
   // Admission must settle before reclaiming its credit. Ok by itself is not a
   // terminal for reply-bearing commands, and Disconnected is not proof of refusal.
   if c.pending.is_some(){self.commands.push_back(c);continue}
   if c.reply.is_none(){continue}
   if let Some(event)=c.terminal.take(){
    if let Some(direct)=c.reply.as_mut().and_then(|r|r.direct.as_mut()){match direct.deliver(event){Ok(())=>continue,Err(event)=>c.terminal=Some(event)}}
    else if let Terminal::Update(event)=event{let ticket=c.reply.as_ref().unwrap().kind.ticket();out.push(Event::Completion{route:c.route,ticket,update:event});continue}
   }
   self.commands.push_back(c);
  }
 }
 pub fn poll(&mut self)->Vec<Event>{
  let mut out=Vec::new();
  if let Some(mut staged)=self.staged.take(){
   let result=match &mut staged.admission{Admission::Search(p)=>p.poll().map(|p|p.map(Some)),Admission::Directory(p)=>p.poll()};
   match result{
    Ok(None)=>self.staged=Some(staged),
    Ok(Some(Some(panel)))=>{self.retire_current();let intent=staged.intent.clone();self.current=Some(Route{id:staged.id,panel,intent:staged.intent,rx:staged.rx,cancel:staged.cancel,disconnected:false,buffered:VecDeque::new()});out.push(Event::Committed(intent));},
    Ok(Some(None))=>{staged.cancel.cancel();out.push(Event::Refused(Error::Full));},
    Err(e)=>{staged.cancel.cancel();if e==Error::Disconnected{self.closing=true;self.close_failed=true;if let Some(route)=&self.current{route.cancel.cancel();}}out.push(Event::Refused(e));},
   }
  }
  // Settle admission before assigning shared-mailbox Restore results.
  self.poll_commands(&mut out);
  // Drain terminal-bearing old mailboxes before issuing another Close. Views and
  // pages from them are suppressed, but accepted Restore receipts are retained.
  if let Some(route)=&mut self.current{Self::receive_route(route,!self.closing,&mut self.commands,&mut out);}
  for route in &mut self.retiring{Self::receive_route(route,false,&mut self.commands,&mut out);}
  self.poll_commands(&mut out);
  if let Some(route)=&mut self.current{
   // Preserve backend ACK-before-restored-View ordering even when the supervisor
   // completion has not arrived in this poll. Bounded 64 updates; no UI waiting.
   let held_restore=self.commands.iter().any(|c|c.route==route.id&&c.terminal.is_some()&&c.reply.as_ref().is_some_and(|r|matches!(r.kind,ReplyKind::Restored(..))));
   if !held_restore&&!self.closing{out.extend(route.buffered.drain(..).map(Event::Update));}
  }
  if self.closing&&self.staged.is_none()&&!self.close_failed{
   if self.close.is_none(){if let Some(route)=&self.current{match self.handle.close_panel(&route.panel){Ok(p)=>self.close=Some(p),Err(e) if retryable_close(&e)=>{},Err(e)=>{self.close_failed=true;out.push(Event::CommandRefused(e));}}}}
   if let Some(mut pending)=self.close.take(){match pending.poll(){
    Ok(None)=>self.close=Some(pending),Ok(Some(()))=>self.retire_current(),
    Err(e) if retryable_close(&e)=>{},
    Err(e)=>{self.close_failed=true;out.push(Event::CommandRefused(e));},
   }}
  }
  self.retiring.retain(|route|self.commands.iter().any(|c|c.route==route.id));
  if self.closing&&!self.closed&&!self.close_failed&&self.current.is_none()&&self.staged.is_none()&&self.close.is_none()&&self.commands.is_empty()&&self.retiring.is_empty(){self.closed=true;out.push(Event::Closed);}
  out
 }
}
