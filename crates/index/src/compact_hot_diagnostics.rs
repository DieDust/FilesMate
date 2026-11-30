//! Opt-in observation only. The producer never writes, waits for IO, or joins.
use super::{QueryToken,QueryRequest,SearchPanel};
use fm_contracts::Ticket;
use std::sync::{Arc,Mutex,OnceLock,atomic::{AtomicU64,Ordering},mpsc::{self,SyncSender,Receiver}};
use serde::Serialize;
const QUEUE:usize=256;
const MAX_EVENTS:u64=8192;
const MAX_TOKENS:usize=128;
const MAX_SHAPES:usize=128;
const MAX_SHAPE_DEBUG_BYTES:usize=16*1024;
#[derive(Clone,Copy,Debug,Serialize,PartialEq,Eq)]
pub(super) enum Kind{ComputedHot,Unavailable,Rejected,Bound,SqlTotal,CachedTotal,SqlOrdinals,DeliveredView,DeliveredPage,FullView,FullPage,DisconnectedView,DisconnectedPage,RejectedView,RejectedPage}
#[derive(Clone,Copy,Debug,Serialize,PartialEq,Eq)]
pub(super) enum ResultKind{Total,Ordinals}
#[derive(Clone,Copy,Debug,Default,Serialize,PartialEq,Eq)]
pub(super) enum Reason{#[default] None,NonComplete,NoToken,NotReady,Unsupported,Budget,Paused,Failure}
#[derive(Clone,Copy,Debug,Default,Serialize)]
pub(super) struct Context{ticket:Option<Ticket>,revision:u64,qg:u64,selection:u64,window_offset:usize,window_limit:usize,event_start:Option<usize>,ordinal_start:Option<usize>,ordinal_end:Option<usize>}
impl Context{pub(super) fn panel(p:&SearchPanel)->Self{Self{ticket:Some(p.ticket),revision:p.revision,qg:p.query_generation,selection:p.selection.revision,window_offset:p.request.offset,window_limit:p.request.limit,..Self::default()}}}
#[derive(Clone,Copy,Debug,Serialize)]
struct Event{read_id:u64,token_id:Option<u64>,shape_id:Option<u64>,result_kind:ResultKind,reason:Reason,read_offset:usize,read_limit:usize,kind:Kind,context:Context}
#[derive(Clone,Copy)]
pub(super) struct ReadMark{read_id:u64,token_id:Option<u64>,shape_id:Option<u64>,result_kind:ResultKind,reason:Reason,read_offset:usize,read_limit:usize,context:Context}
struct Sink{tx:SyncSender<Event>,sequence:AtomicU64,offered:AtomicU64,lost:AtomicU64,tokens:Mutex<Vec<QueryToken>>,shapes:Mutex<Vec<QueryRequest>>}
fn next(value:&AtomicU64,limit:u64)->Option<u64>{value.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|v|v.checked_add(1).filter(|n|*n<=limit)).ok().map(|v|v+1)}
fn remember<T:Clone>(rows:&mut Vec<T>,value:&T,limit:usize,equal:impl Fn(&T,&T)->bool)->Option<u64>{
 if let Some(i)=rows.iter().position(|old|equal(old,value)){return Some(i as u64+1)}
 if rows.len()>=limit{return None}rows.push(value.clone());Some(rows.len()as u64)
}
impl Sink{
 fn new(tx:SyncSender<Event>)->Self{Self{tx,sequence:AtomicU64::new(0),offered:AtomicU64::new(0),lost:AtomicU64::new(0),tokens:Mutex::new(Vec::new()),shapes:Mutex::new(Vec::new())}}
 fn lost(&self){let _=self.lost.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|v|v.checked_add(1));}
 fn token(&self,token:&QueryToken)->Option<u64>{
  // Equality covers the complete token and process owner. This never authorizes IO.
  let Ok(mut tokens)=self.tokens.try_lock()else{self.lost();return None};
  let id=remember(&mut tokens,token,MAX_TOKENS,|a,b|a==b);if id.is_none(){self.lost();}id
 }
 fn shape(&self,request:&QueryRequest)->Option<u64>{
  // Bounded diagnostic copy only. Whole shape equality is the production total
  // request contract after pagination normalization; never used for admission.
  struct Count(usize);impl std::fmt::Write for Count{fn write_str(&mut self,s:&str)->std::fmt::Result{self.0=self.0.checked_add(s.len()).filter(|n|*n<=MAX_SHAPE_DEBUG_BYTES).ok_or(std::fmt::Error)?;Ok(())}}
  if std::fmt::Write::write_fmt(&mut Count(0),format_args!("{request:?}")).is_err(){self.lost();return None}
  let Ok(mut shapes)=self.shapes.try_lock()else{self.lost();return None};
  let mut normalized=request.clone();normalized.offset=0;normalized.limit=super::MAX_PAGE;
  let id=remember(&mut shapes,&normalized,MAX_SHAPES,|a,b|a.same_total_request(b));if id.is_none(){self.lost();}id
 }
 fn send(&self,event:Event){if next(&self.offered,MAX_EVENTS).is_none(){self.lost();return}if self.tx.try_send(event).is_err(){self.lost();}}
}
static SINK:OnceLock<Option<Arc<Sink>>>=OnceLock::new();
fn enabled_request(value:Option<&std::ffi::OsStr>)->bool{value==Some(std::ffi::OsStr::new("1"))}
/// Call once at explicit host startup, before starting actors. Never lazy-init on reads.
pub fn initialize_hot_diagnostics(){SINK.get_or_init(||{
 if !enabled_request(fm_contracts::diagnostic_env("FM_COMPACT_HOT_DIAGNOSTICS").as_deref()){return None}
 let output=match fm_contracts::directory_timing::CompactHotOutput::open_from_environment(){Ok(Some(output))=>output,_=>return None};
 let(tx,rx)=mpsc::sync_channel(QUEUE);let sink=Arc::new(Sink::new(tx));let worker=sink.clone();
 if std::thread::Builder::new().name("compact-hot-diagnostics".into()).spawn(move||drain(worker,rx,output)).is_err(){return None}Some(sink)
 });}
fn drain(sink:Arc<Sink>,rx:Receiver<Event>,mut output:fm_contracts::directory_timing::CompactHotOutput){
 // No joins, authority handles, SourceSession or Owner references. Abrupt exit can
 // lose the tail; presence of records is evidence, absence is never a negative proof.
 let mut written=0u64;let mut last_lost=0u64;
 loop{match rx.recv_timeout(std::time::Duration::from_millis(250)){
  Ok(event)=>{output.write(serde_json::json!({"event":event,"lost":sink.lost.load(Ordering::Relaxed),"tail_complete":false}));written+=1;},
  Err(mpsc::RecvTimeoutError::Timeout)=>{
   let lost=sink.lost.load(Ordering::Relaxed);
   if lost!=last_lost {output.write(serde_json::json!({"lost":lost,"tail_complete":false}));last_lost=lost;written+=1;}
   if sink.offered.load(Ordering::Relaxed)>=MAX_EVENTS{break}
  },Err(mpsc::RecvTimeoutError::Disconnected)=>break}
  if written>=MAX_EVENTS||!output.ready(){break}
 }
}
#[cfg(test)]thread_local!{static LOCAL:std::cell::RefCell<Option<Arc<Sink>>>=const{std::cell::RefCell::new(None)};}
fn sink()->Option<Arc<Sink>>{
 #[cfg(test)] if let Some(s)=LOCAL.with(|s|s.borrow().clone()){return Some(s)}
 SINK.get().and_then(|s|s.clone())
}
pub(super) fn begin(context:Context,request:&QueryRequest,result_kind:ResultKind)->Option<ReadMark>{let s=sink()?;let Some(read_id)=next(&s.sequence,MAX_EVENTS)else{s.lost();return None};Some(ReadMark{read_id,token_id:None,shape_id:s.shape(request),result_kind,reason:Reason::None,read_offset:request.offset,read_limit:request.limit,context})}
impl ReadMark{
 pub(super) fn token(&mut self,t:&QueryToken){if let Some(s)=sink(){self.token_id=s.token(t)}}
 pub(super) fn range(&mut self,range:Option<(usize,usize)>){if let Some((a,b))=range{self.context.ordinal_start=Some(a);self.context.ordinal_end=Some(b);self.read_offset=a;self.read_limit=b.saturating_sub(a).max(1);}}
 pub(super) fn reason(&mut self,reason:Reason){self.reason=reason;}
 pub(super) fn bind(&mut self,p:&SearchPanel,start:Option<usize>){let range=(self.context.ordinal_start,self.context.ordinal_end);self.context=Context::panel(p);self.context.event_start=start;self.context.ordinal_start=range.0;self.context.ordinal_end=range.1;self.emit(Kind::Bound);}
 pub(super) fn emit(&self,kind:Kind){if let Some(s)=sink(){s.send(Event{read_id:self.read_id,token_id:self.token_id,shape_id:self.shape_id,result_kind:self.result_kind,reason:self.reason,read_offset:self.read_offset,read_limit:self.read_limit,kind,context:self.context});}}
}
pub(super) fn decision(p:&SearchPanel,request:&QueryRequest,token:Option<&QueryToken>,ordinals:Option<(usize,usize)>,kind:Kind){if let Some(mut m)=begin(Context::panel(p),request,if ordinals.is_some(){ResultKind::Ordinals}else{ResultKind::Total}){if let Some(t)=token{m.token(t)}m.range(ordinals);m.emit(kind)}}
#[cfg(test)]pub(super) struct Capture{rx:Receiver<Event>,previous:Option<Arc<Sink>>}
#[cfg(test)]pub(super) fn capture()->Capture{let(tx,rx)=mpsc::sync_channel(QUEUE);let s=Arc::new(Sink::new(tx));let previous=LOCAL.with(|v|v.replace(Some(s)));Capture{rx,previous}}
#[cfg(test)]impl Capture{pub(super) fn records(&self)->Vec<(Kind,u64)>{self.rx.try_iter().map(|e|(e.kind,e.read_id)).collect()} pub(super) fn kinds(&self)->Vec<Kind>{self.rx.try_iter().map(|e|e.kind).collect()}}
#[cfg(test)]impl Drop for Capture{fn drop(&mut self){LOCAL.with(|v|v.replace(self.previous.take()));}}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn hot_diagnostics_default_off_and_exact_opt_in(){assert!(!enabled_request(None));assert!(!enabled_request(Some(std::ffi::OsStr::new("true"))));assert!(enabled_request(Some(std::ffi::OsStr::new("1"))));}
 #[test]fn hot_diagnostics_queue_and_sequence_are_bounded(){let(tx,_rx)=mpsc::sync_channel(1);let s=Sink::new(tx);let e=Event{read_id:1,token_id:None,shape_id:None,result_kind:ResultKind::Total,reason:Reason::None,read_offset:0,read_limit:1,kind:Kind::ComputedHot,context:Context::default()};s.send(e);s.send(e);assert_eq!(s.lost.load(Ordering::Relaxed),1);s.sequence.store(u64::MAX,Ordering::Relaxed);assert!(next(&s.sequence,MAX_EVENTS).is_none());s.offered.store(MAX_EVENTS,Ordering::Relaxed);s.send(e);assert_eq!(s.lost.load(Ordering::Relaxed),2);}
 #[test]fn hot_diagnostics_identity_and_actual_shape_limits(){
  let mut identities=Vec::new();assert_eq!(remember(&mut identities,&7u64,2,|a,b|a==b),Some(1));assert_eq!(remember(&mut identities,&9,2,|a,b|a==b),Some(2));assert_eq!(remember(&mut identities,&7,2,|a,b|a==b),Some(1));assert_eq!(remember(&mut identities,&11,2,|a,b|a==b),None);assert_eq!(identities,vec![7,9]);
  let(tx,_rx)=mpsc::sync_channel(1);let s=Sink::new(tx);
  let mut q=QueryRequest{smart:None,query:fm_query::conditions::SearchQuery::default(),calendar:None,scope:crate::Scope::Subtree,directory:std::path::PathBuf::from(r"C:\owned"),filter:String::new(),sort:fm_query::ordering::SearchSort::default(),grouping:fm_contracts::EntryGrouping::Mixed,show_hidden:false,hidden:Vec::new(),include_executables:true,offset:0,limit:200};
  assert_eq!(s.shape(&q),Some(1));q.offset=17;q.limit=3;assert_eq!(s.shape(&q),Some(1));q.show_hidden=true;assert_eq!(s.shape(&q),Some(2));
  for i in 2..MAX_SHAPES{q.filter=i.to_string();assert_eq!(s.shape(&q),Some(i as u64+1));}
  q.filter="new-over-limit".into();assert_eq!(s.shape(&q),None);assert_eq!(s.shapes.lock().unwrap().len(),MAX_SHAPES);
  q.filter="x".repeat(MAX_SHAPE_DEBUG_BYTES+1);assert_eq!(s.shape(&q),None);
 }
 #[test]fn hot_diagnostics_fixed_record_has_no_content_or_pointer(){let e=Event{read_id:9,token_id:Some(2),shape_id:Some(3),result_kind:ResultKind::Ordinals,reason:Reason::None,read_offset:0,read_limit:1,kind:Kind::DeliveredPage,context:Context::default()};let value=serde_json::to_value(e).unwrap();let text=value.to_string();for forbidden in ["path","query_text","pointer","message"]{assert!(!text.contains(forbidden))}assert!(text.len()<1024);assert_eq!(value["kind"],"DeliveredPage");let mut keys=value.as_object().unwrap().keys().map(String::as_str).collect::<Vec<_>>();keys.sort();assert_eq!(keys,vec!["context","kind","read_id","read_limit","read_offset","reason","result_kind","shape_id","token_id"]);}
}
