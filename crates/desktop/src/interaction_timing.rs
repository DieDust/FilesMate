//! Opt-in, path-free interaction evidence. UI never waits for diagnostic IO.
use fm_contracts::Ticket;
use std::{collections::VecDeque,sync::{OnceLock,Arc,atomic::{AtomicU64,Ordering},mpsc::{self,SyncSender}},time::Instant};
#[derive(Clone,Copy,Debug)]
enum Kind{Navigation,Expansion}
#[derive(Clone,Copy)]
enum Boundary{Begin(Kind),Commit(u64),Cancel,Paint{revision:u64,rows:bool,verified:bool}}
#[derive(Clone,Copy)]
struct Event{ticket:Ticket,at:Instant,boundary:Boundary}
struct Sender{tx:SyncSender<Event>,dropped:Arc<AtomicU64>}
static OUTPUT:OnceLock<Option<Sender>>=OnceLock::new();
fn output()->Option<&'static Sender>{OUTPUT.get_or_init(||{
 if fm_contracts::diagnostic_env("FM_INTERACTION_DIAGNOSTICS").as_deref()!=Some(std::ffi::OsStr::new("1")){return None}
 let(tx,rx)=mpsc::sync_channel::<Event>(128);let dropped=Arc::new(AtomicU64::new(0));let lost=dropped.clone();
 std::thread::Builder::new().name("fm-interaction-diagnostics".into()).spawn(move||{
  let mut sink=match fm_contracts::directory_timing::InteractionOutput::open_from_environment(){Ok(Some(s))=>s,_=>return};
  let mut state=Tracker::default();
  while let Ok(event)=rx.recv(){for record in state.accept(event){if record.phase=="visible_top_row_cpu_paint" {fm_contracts::pipeline_timing::mark_at(fm_contracts::pipeline_timing::Phase::CpuPaint,Some(fm_contracts::pipeline_timing::Key::new(record.ticket,record.revision.unwrap_or(0))),0,event.at);}sink.write(record.value(lost.load(Ordering::Relaxed)));}if !sink.ready(){break}}
 }).ok()?;Some(Sender{tx,dropped})
}).as_ref()}
pub(crate) fn enabled()->bool{output().is_some()}
fn send(ticket:Ticket,boundary:Boundary){if let Some(out)=output(){if out.tx.try_send(Event{ticket,at:Instant::now(),boundary}).is_err(){out.dropped.fetch_add(1,Ordering::Relaxed);}}}
pub(crate) fn navigation(ticket:Ticket){send(ticket,Boundary::Begin(Kind::Navigation))}
pub(crate) fn expansion(ticket:Ticket){send(ticket,Boundary::Begin(Kind::Expansion))}
pub(crate) fn commit(ticket:Ticket,revision:u64){fm_contracts::pipeline_timing::mark(fm_contracts::pipeline_timing::Phase::ExpansionAckConsumed,Some(fm_contracts::pipeline_timing::Key::new(ticket,revision)),0);send(ticket,Boundary::Commit(revision))}
pub(crate) fn cancel(ticket:Ticket){send(ticket,Boundary::Cancel)}
pub(crate) fn paint(ticket:Ticket,revision:u64,rows:bool,verified:bool){send(ticket,Boundary::Paint{revision,rows,verified})}
struct Pending{id:u64,ticket:Ticket,kind:Kind,start:Instant,commit:Option<u64>,flags:u8}
#[derive(Default)]struct Tracker{next:u64,pending:VecDeque<Pending>}
struct Record{id:u64,ticket:Ticket,kind:Kind,phase:&'static str,elapsed_ms:f64,revision:Option<u64>}
impl Record{fn value(self,dropped:u64)->serde_json::Value{serde_json::json!({"event":"interaction_boundary","interaction_id":self.id,"ticket":self.ticket,"kind":match self.kind{Kind::Navigation=>"navigation_dispatch",Kind::Expansion=>"expansion_dispatch"},"phase":self.phase,"elapsed_ms":self.elapsed_ms,"revision":self.revision,"dropped_events":dropped,"clock":"monotonic_wall","presentation_complete":false,"user_input_response_measured":false})}}
impl Pending{fn record(&self,phase:&'static str,at:Instant,revision:Option<u64>)->Record{Record{id:self.id,ticket:self.ticket,kind:self.kind,phase,elapsed_ms:at.saturating_duration_since(self.start).as_secs_f64()*1000.,revision}}}
impl Tracker{
 fn accept(&mut self,e:Event)->Vec<Record>{
  let mut out=vec![];
  if let Boundary::Begin(kind)=e.boundary{
   // Same-tab replacement retires old evidence; old-ticket paints cannot finish a new request.
   let mut i=0;while i<self.pending.len(){if self.pending[i].ticket.session==e.ticket.session{let p=self.pending.remove(i).unwrap();out.push(p.record("superseded",e.at,None));}else{i+=1}}
   if self.pending.len()==64{let p=self.pending.pop_front().unwrap();out.push(p.record("tracking_capacity",e.at,None));}
   self.next=self.next.saturating_add(1);let p=Pending{id:self.next,ticket:e.ticket,kind,start:e.at,commit:None,flags:0};out.push(p.record("dispatch",e.at,None));self.pending.push_back(p);return out;
  }
  let Some(i)=self.pending.iter().position(|p|p.ticket==e.ticket)else{return out};let p=&mut self.pending[i];
  match e.boundary{
   Boundary::Commit(revision)=>{p.commit=Some(revision);out.push(p.record("producer_commit_ack",e.at,Some(revision)));},
   Boundary::Cancel=>{out.push(p.record("cancelled_or_disconnected",e.at,None));self.pending.remove(i);},
   Boundary::Paint{revision,rows,verified}=>{
    if matches!(p.kind,Kind::Expansion)&&!p.commit.is_some_and(|ack|revision>=ack){return out}
    for (bit,yes,phase) in [(1,true,"projection_cpu_paint"),(2,rows,"visible_top_row_cpu_paint"),(4,rows&&verified,"verified_available_top_row_cpu_paint")]{if yes&&p.flags&bit==0{p.flags|=bit;out.push(p.record(phase,e.at,Some(revision)));}}
   },Boundary::Begin(_)=>unreachable!(),
  }out
 }
}
#[cfg(test)]mod tests{
 use super::*;use fm_contracts::Lane;use std::time::Duration;
 fn ticket(generation:u64)->Ticket{Ticket{session:71,lane:Lane::Directory,generation}}
 #[test]fn expansion_needs_commit_revision_before_paint_and_never_claims_present(){let mut t=Tracker::default();let at=Instant::now();let k=ticket(1);t.accept(Event{ticket:k,at,boundary:Boundary::Begin(Kind::Expansion)});assert!(t.accept(Event{ticket:k,at,boundary:Boundary::Paint{revision:2,rows:true,verified:true}}).is_empty());t.accept(Event{ticket:k,at,boundary:Boundary::Commit(3)});assert!(t.accept(Event{ticket:k,at,boundary:Boundary::Paint{revision:2,rows:true,verified:true}}).is_empty());let v=t.accept(Event{ticket:k,at:at+Duration::from_millis(7),boundary:Boundary::Paint{revision:3,rows:true,verified:true}});assert_eq!(v.len(),3);let j=v.into_iter().last().unwrap().value(2);assert_eq!(j["presentation_complete"],false);assert_eq!(j["dropped_events"],2);assert!(j.get("path").is_none());assert!(j.get("row_id").is_none());}
 #[test]fn superseded_ticket_and_cancel_cannot_complete_new_navigation(){let mut t=Tracker::default();let at=Instant::now();for generation in [1,2]{t.accept(Event{ticket:ticket(generation),at,boundary:Boundary::Begin(Kind::Navigation)});}assert!(t.accept(Event{ticket:ticket(1),at,boundary:Boundary::Paint{revision:9,rows:true,verified:true}}).is_empty());t.accept(Event{ticket:ticket(2),at,boundary:Boundary::Cancel});assert!(t.accept(Event{ticket:ticket(2),at,boundary:Boundary::Paint{revision:9,rows:true,verified:true}}).is_empty());}
 #[test]fn tracking_and_output_queue_are_bounded(){let mut t=Tracker::default();let at=Instant::now();for session in 0..100{let mut k=ticket(1);k.session=session;t.accept(Event{ticket:k,at,boundary:Boundary::Begin(Kind::Navigation)});}assert_eq!(t.pending.len(),64);let(tx,_rx)=mpsc::sync_channel(1);let e=Event{ticket:ticket(1),at,boundary:Boundary::Cancel};assert!(tx.try_send(e).is_ok());assert!(matches!(tx.try_send(e),Err(mpsc::TrySendError::Full(_))));}

}
