//! Opt-in path-free pipeline boundaries; producer/UI never serialize or write.
use crate::{Ticket,DirectoryUpdate};
use std::{sync::{OnceLock,Arc,atomic::{AtomicU64,Ordering},mpsc::{self,SyncSender}},time::Instant};
#[derive(Clone,Copy,Debug)]
pub enum Phase { UiNavigate,UiExpand,UiPage,ActorOpen,ActorExpand,ActorPage,ScanApplied,ProjectionBegin,ViewBuilt,SendAttempt,Sent,SendFull,SendDisconnected,UiReceived,UiApplied,InteractivePoll,RegistryDrain,ExpansionAckConsumed,ExpansionAckSent,CpuPaint }
#[derive(Clone,Copy,Debug)]
pub struct Key {pub ticket:Ticket,pub revision:u64,pub offset:u64,pub count:u64,pub kind:u8}
impl Key {pub fn new(ticket:Ticket,revision:u64)->Self{Self{ticket,revision,offset:0,count:0,kind:0}}}
#[derive(Clone,Copy)]struct Record{phase:Phase,key:Option<Key>,at_us:u64,value:u64}
struct Output{tx:SyncSender<Record>,origin:Instant,dropped:Arc<AtomicU64>}
static OUTPUT:OnceLock<Option<Output>>=OnceLock::new();
fn output()->Option<&'static Output>{OUTPUT.get_or_init(||{
 if crate::diagnostic_env("FM_PIPELINE_DIAGNOSTICS").as_deref()!=Some(std::ffi::OsStr::new("1")){return None}
 let(tx,rx)=mpsc::sync_channel::<Record>(512);let dropped=Arc::new(AtomicU64::new(0));let lost=dropped.clone();
 let origin=Instant::now();let pid=std::process::id();
 std::thread::Builder::new().name("fm-pipeline-diagnostics".into()).spawn(move||{
  let mut sink=match crate::directory_timing::PipelineOutput::open_from_environment(){Ok(Some(s))=>s,_=>return};
  while let Ok(r)=rx.recv(){sink.write(value(r,pid,lost.load(Ordering::Relaxed)));if !sink.ready(){break}}
 }).ok()?;Some(Output{tx,origin,dropped})
}).as_ref()}
pub fn enabled()->bool{output().is_some()}
fn value(r:Record,pid:u32,dropped:u64)->serde_json::Value{serde_json::json!({"phase":format!("{:?}",r.phase),"pid":pid,"at_us":r.at_us,"clock":"process_monotonic_origin","ticket":r.key.map(|k|k.ticket),"revision":r.key.map(|k|k.revision),"offset":r.key.map(|k|k.offset),"count":r.key.map(|k|k.count),"kind":r.key.map(|k|k.kind),"value":r.value,"dropped_events":dropped,"presentation_complete":false})}
fn enqueue(tx:&SyncSender<Record>,dropped:&AtomicU64,r:Record){if tx.try_send(r).is_err(){dropped.fetch_add(1,Ordering::Relaxed);}}
pub fn mark(phase:Phase,key:Option<Key>,value:u64){if output().is_some(){mark_at(phase,key,value,Instant::now())}}
pub fn mark_at(phase:Phase,key:Option<Key>,value:u64,at:Instant){if let Some(o)=output(){enqueue(&o.tx,&o.dropped,Record{phase,key,at_us:at.saturating_duration_since(o.origin).as_micros().min(u64::MAX as u128)as u64,value});}}
pub fn update_key(update:&DirectoryUpdate)->Option<Key>{match update{
 DirectoryUpdate::View(v)=>Some(Key{ticket:v.ticket,revision:v.revision,offset:0,count:v.cached_rows.len()as u64,kind:1}),
 DirectoryUpdate::Page{ticket,revision,start,rows,..}=>Some(Key{ticket:*ticket,revision:*revision,offset:*start as u64,count:rows.len()as u64,kind:2}),
 DirectoryUpdate::ProvisionalRows{ticket,revision,rows,..}=>Some(Key{ticket:*ticket,revision:*revision,offset:0,count:rows.len()as u64,kind:3}),_=>None}}
pub fn update(phase:Phase,update:&DirectoryUpdate){if enabled(){if let Some(key)=update_key(update){mark(phase,Some(key),0)}}}
#[cfg(test)]mod tests{
 use super::*;use crate::Lane;
 fn record()->Record{Record{phase:Phase::Sent,key:Some(Key::new(Ticket{session:7,lane:Lane::Directory,generation:3},9)),at_us:10,value:0}}
 #[test]fn bounded_full_queue_never_waits_for_consumer(){let(tx,_rx)=mpsc::sync_channel(1);let n=AtomicU64::new(0);enqueue(&tx,&n,record());for _ in 0..1000{enqueue(&tx,&n,record())}assert_eq!(n.load(Ordering::Relaxed),1000);}
 #[test]fn disconnected_sink_is_nonfatal(){let(tx,rx)=mpsc::sync_channel(1);drop(rx);let n=AtomicU64::new(0);enqueue(&tx,&n,record());assert_eq!(n.load(Ordering::Relaxed),1);}
 #[test]fn record_has_only_numeric_identity_and_no_paths_or_contents(){let j=value(record(),99,0);assert_eq!(j["ticket"]["generation"],3);assert_eq!(j["revision"],9);assert_eq!(j["presentation_complete"],false);for k in ["path","root","name","contents","message"]{assert!(j.get(k).is_none());}}
 #[test]fn generation_and_revision_survive_without_stateful_rebinding(){let a=value(record(),99,0);let mut r=record();r.key.as_mut().unwrap().ticket.generation=4;r.key.as_mut().unwrap().revision=1;let b=value(r,99,0);assert_ne!(a["ticket"],b["ticket"]);assert_eq!(a["revision"],9);assert_eq!(b["revision"],1);}
}
