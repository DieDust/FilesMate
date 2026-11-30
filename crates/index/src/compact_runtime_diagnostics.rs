//! Test-only, opt-in bounded observations; no file names, extra SQL or blocking actor locks.
use super::{Actor,Scan};
use std::{collections::VecDeque,sync::{Mutex,OnceLock,atomic::{AtomicBool,AtomicU64,Ordering}},time::{Instant,Duration}};
static ON:AtomicBool=AtomicBool::new(false);
static BATCHES:AtomicU64=AtomicU64::new(0);
static ROWS:AtomicU64=AtomicU64::new(0);
static EOF:AtomicU64=AtomicU64::new(0);
static DROPPED:AtomicU64=AtomicU64::new(0);
static EVICTED:AtomicU64=AtomicU64::new(0);
#[derive(Debug)]
struct Event{ms:u128,stage:&'static str,end:bool,epoch:i64,scan_active:bool,requested:bool,maintenance_ready:bool,stopped:bool}
struct Log{started:Instant,deadline:Instant,events:VecDeque<Event>}
static LOG:OnceLock<Mutex<Log>>=OnceLock::new();
pub(crate) struct Session;
impl Session{
 pub(crate) fn begin(_label:&'static str)->Self{
  assert_eq!(std::env::var("FM_COMPACT_RUNTIME_DIAGNOSTIC").as_deref(),Ok("1"),"explicit diagnostic gate required");
  assert!(ON.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_ok(),"one diagnostic per process");
  let now=Instant::now();let log=LOG.get_or_init(||Mutex::new(Log{started:now,deadline:now+Duration::from_secs(90),events:VecDeque::with_capacity(128)}));
  *log.lock().unwrap()=Log{started:now,deadline:now+Duration::from_secs(90),events:VecDeque::with_capacity(128)};
  for c in [&BATCHES,&ROWS,&EOF,&DROPPED,&EVICTED]{c.store(0,Ordering::Relaxed)}
  Self
 }
}
impl Drop for Session{
 fn drop(&mut self){eprintln!("COMPACT_FUNCTIONAL_DIAGNOSTIC {}",snapshot());ON.store(false,Ordering::Release);}
}
#[derive(Clone,Copy)]
struct State{epoch:i64,scan_active:bool,requested:bool,maintenance_ready:bool,stopped:bool}
const NONE:State=State{epoch:0,scan_active:false,requested:false,maintenance_ready:false,stopped:false};
fn note(stage:&'static str,end:bool,s:State){
 if !ON.load(Ordering::Relaxed){return}
 let Some(log)=LOG.get()else{return};
 let Ok(mut log)=log.try_lock()else{DROPPED.fetch_add(1,Ordering::Relaxed);return};
 let ms=log.started.elapsed().as_millis();
 if log.events.len()==128{log.events.pop_front();EVICTED.fetch_add(1,Ordering::Relaxed);}
 log.events.push_back(Event{ms,stage,end,epoch:s.epoch,scan_active:s.scan_active,requested:s.requested,maintenance_ready:s.maintenance_ready,stopped:s.stopped});
}
// State is captured on entry, not inferred at exit; accept-result is a separate post-state.
pub(crate) struct Span{stage:&'static str,state_at_entry:State,enabled:bool,_phase:Option<scan_timing::Span>}
impl Drop for Span{fn drop(&mut self){if self.enabled{note(self.stage,true,self.state_at_entry)}}}
pub(crate) fn span(stage:&'static str)->Span{make(stage,NONE)}
fn make(stage:&'static str,state:State)->Span{
 let enabled=ON.load(Ordering::Relaxed);if enabled{note(stage,false,state)}
 let phase=match stage{"store-check"=>Some(scan_timing::span(15)),"selection-estimate"=>Some(scan_timing::span(16)),"selection-rebase-commit"=>Some(scan_timing::span(17)),_=>None};
 Span{stage,state_at_entry:state,enabled,_phase:phase}
}
pub(super) fn actor(a:&Actor,stage:&'static str)->Span{
 make(stage,State{epoch:a.epoch,scan_active:a.scan_active,requested:a.requested.is_some(),maintenance_ready:a.maintenance_ready,stopped:a.stopped})
}
pub(super) fn accept(a:&Actor,event:&Scan)->Span{
 if ON.load(Ordering::Relaxed){
  match event{Scan::Batch{entries,..}=>{BATCHES.fetch_add(1,Ordering::Relaxed);ROWS.fetch_add(entries.len()as u64,Ordering::Relaxed);},
   Scan::ObservedEnd{..}=>{EOF.fetch_add(1,Ordering::Relaxed);note("observed-eof-arrived",false,NONE);},_=>{}}
 }
 actor(a,"accept")
}
pub(crate) fn deadline_or(default:Instant)->Instant{
 if !ON.load(Ordering::Acquire){return default}
 LOG.get().map(|l|l.lock().unwrap().deadline).unwrap_or(default)
}
pub(crate) fn snapshot()->String{
 if !ON.load(Ordering::Relaxed){return "diagnostic-disabled".into()}
 let Some(log)=LOG.get()else{return "diagnostic-not-initialized".into()};
 let Ok(log)=log.try_lock()else{return "diagnostic-log-busy".into()};
 format!("elapsed_ms={} received_batches={} received_rows={} observed_eof={} dropped_records={} evicted_records={} last128={:?}",
 log.started.elapsed().as_millis(),BATCHES.load(Ordering::Relaxed),ROWS.load(Ordering::Relaxed),EOF.load(Ordering::Relaxed),DROPPED.load(Ordering::Relaxed),EVICTED.load(Ordering::Relaxed),log.events)
}

pub(crate) fn timeout_or(default:Duration)->Duration{
 let now=Instant::now();deadline_or(now+default).saturating_duration_since(now).min(default)
}
pub(crate) fn check_complete(){
 let now=Instant::now();assert!(now<=deadline_or(now+Duration::from_secs(1)),"diagnostic exceeded shared 90s budget: {}",snapshot());
}

/// Test-only opt-in aggregate timings. Independent of diagnostic deadline overrides.
pub(crate) mod scan_timing {
 use std::sync::atomic::{AtomicBool,AtomicU64,Ordering};
 use std::time::Instant;
 static ON:AtomicBool=AtomicBool::new(false);
 const N:usize=18;
 const LABELS:[&str;N]=["iterator","authorize","inspect","scan_push_including_send","append_transaction","producer_eof","actor_eof","actor_accept","publish_views","query_total","total_admission","select_members","selection_transaction","selection_capture_verify","resolve_members","eof_store_check","eof_selection_estimate","eof_rebase_commit"];
 static COUNT:[AtomicU64;N]=[const{AtomicU64::new(0)};N];
 static NS:[AtomicU64;N]=[const{AtomicU64::new(0)};N];
 static MAX:[AtomicU64;N]=[const{AtomicU64::new(0)};N];
 static ACTIVE:[AtomicU64;N]=[const{AtomicU64::new(0)};N];
 pub(crate) struct Guard(bool);
 pub(crate) fn begin()->Guard {
  if std::env::var("FM_COMPACT_SCAN_TIMING").as_deref()!=Ok("1"){return Guard(false)}
  assert!(!ON.swap(true,Ordering::AcqRel),"single owned timing test required");
  for a in [&COUNT,&NS,&MAX,&ACTIVE]{for c in a{c.store(0,Ordering::Relaxed)}}
  Guard(true)
 }
 impl Drop for Guard{fn drop(&mut self){if self.0{dump("test-exit");ON.store(false,Ordering::Release)}}}
 pub(crate) struct Span{slot:usize,start:Option<Instant>}
 pub(crate) fn span(slot:usize)->Span {
  let start=if ON.load(Ordering::Relaxed){ACTIVE[slot].fetch_add(1,Ordering::Relaxed);Some(Instant::now())}else{None};
  Span{slot,start}
 }
 impl Drop for Span{fn drop(&mut self){if let Some(start)=self.start{
  let n=u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
  COUNT[self.slot].fetch_add(1,Ordering::Relaxed);NS[self.slot].fetch_add(n,Ordering::Relaxed);
  MAX[self.slot].fetch_max(n,Ordering::Relaxed);ACTIVE[self.slot].fetch_sub(1,Ordering::Relaxed);
 }}}
 pub(crate) fn dump(boundary:&'static str){if !ON.load(Ordering::Relaxed){return}
  for i in 0..N{eprintln!("SCAN_PHASE_TIMING boundary={} stage={} count={} total_ns={} max_ns={} active={}",boundary,LABELS[i],COUNT[i].load(Ordering::Relaxed),NS[i].load(Ordering::Relaxed),MAX[i].load(Ordering::Relaxed),ACTIVE[i].load(Ordering::Relaxed));}
 }
}
