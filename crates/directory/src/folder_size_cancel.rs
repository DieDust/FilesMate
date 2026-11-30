//! Independent candidate; not integrated with the product yet.
//! One controller/monitor per dedicated worker, never per request.
use std::{sync::{Arc,Mutex,Condvar},time::{Duration,Instant},thread};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub struct Key{pub request:u64,pub generation:u64,pub context:[u64;3]}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum Reason{User,TimeBudget,Shutdown}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum Attempt{Requested,NotFound,Failed(u32)}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub struct Pending{pub key:Key,pub reason:Reason,pub attempt:Attempt,pub attempts:u8,pub budget_expired:bool}
trait Backend:Send+Sync+'static{fn cancel(&self)->Attempt;}
struct Active{key:Key,started:Instant,budget:Duration,cancelled:Arc<dyn Fn()->bool+Send+Sync>,pending:Option<Pending>,retry_at:Option<Instant>,regular_attempts:u8,budget_chance_used:bool}
struct State{alive:bool,next:u64,active:Option<Active>}
struct Shared{state:Mutex<State>,wake:Condvar,backend:Arc<dyn Backend>,shutdown:std::sync::atomic::AtomicBool}
pub struct Controller{shared:Arc<Shared>,monitor:Option<thread::JoinHandle<()>>,_owner:std::marker::PhantomData<std::rc::Rc<()>>}
#[derive(Clone)]pub struct Observer{shared:Arc<Shared>}
pub struct Scope<'a>{shared:Arc<Shared>,key:Key,_worker:std::marker::PhantomData<&'a Controller>}
impl Observer{
 

 // No worker exists in the bounded-channel unit test. Never capture a test thread handle.
 #[cfg(test)]
 pub(super) fn for_queue_test()->Self{
  struct NoIo; impl Backend for NoIo{fn cancel(&self)->Attempt{panic!("queue-only observer must never cancel native I/O")}}
  Self{shared:Arc::new(Shared{state:Mutex::new(State{alive:false,next:0,active:None}),wake:Condvar::new(),backend:Arc::new(NoIo),shutdown:std::sync::atomic::AtomicBool::new(false)})}
 }
 pub fn pending(&self,request:u64)->Option<Pending>{self.pending_bound([0;3],request)}
 pub fn pending_bound(&self,context:[u64;3],request:u64)->Option<Pending>{self.shared.state.try_lock().ok()?.active.as_ref().filter(|a|a.key.request==request&&a.key.context==context)?.pending}
 pub fn request_shutdown(&self){self.shared.shutdown.store(true,std::sync::atomic::Ordering::Release);self.shared.wake.notify_one();}
}
impl Controller{
 fn start(backend:Arc<dyn Backend>)->std::io::Result<Self>{
  let shared=Arc::new(Shared{state:Mutex::new(State{alive:true,next:0,active:None}),wake:Condvar::new(),backend,shutdown:std::sync::atomic::AtomicBool::new(false)});
  let s=shared.clone();let monitor=thread::Builder::new().name("fm-size-cancel-monitor".into()).spawn(move||{
   let mut g=s.state.lock().unwrap_or_else(|e|e.into_inner());
   loop{if !g.alive{break}
    let shutdown=s.shutdown.load(std::sync::atomic::Ordering::Acquire);
    if let Some(a)=g.active.as_mut(){
     let now=Instant::now();let expired=now.duration_since(a.started)>=a.budget;
     if let Some(p)=a.pending.as_mut(){p.budget_expired|=expired;}
     if a.pending.is_none(){
      let reason=if shutdown{Some(Reason::Shutdown)}else if (a.cancelled)(){Some(Reason::User)}else if expired{Some(Reason::TimeBudget)}else{None};
      if let Some(reason)=reason {
       // The worker cannot clear this active key or begin the next scope while this lock spans the API.
       let attempt=s.backend.cancel();a.regular_attempts=1;
       a.pending=Some(Pending{key:a.key,reason,attempt,attempts:1,budget_expired:expired});
       a.budget_chance_used=reason==Reason::TimeBudget;
       a.retry_at=(attempt==Attempt::NotFound).then(||Instant::now()+Duration::from_millis(25));
      }
     }else if a.pending.as_ref().is_some_and(|p|p.attempt==Attempt::NotFound){
      // A user/shutdown NotFound must not permanently mask the later elapsed budget.
      let final_chance=expired&&!a.budget_chance_used;
      let retry_due=a.regular_attempts<4&&a.retry_at.is_some_and(|at|now>=at);
      if final_chance||retry_due {
       let attempt=s.backend.cancel();let p=a.pending.as_mut().unwrap();
       debug_assert_eq!(p.key,a.key);p.attempt=attempt;p.attempts+=1;p.budget_expired|=expired;
       if final_chance {a.budget_chance_used=true;a.regular_attempts=4;a.retry_at=None;}
       else {a.regular_attempts+=1;let delay=match a.regular_attempts{2=>100,3=>250,_=>0};
        a.retry_at=(attempt==Attempt::NotFound&&a.regular_attempts<4).then(||Instant::now()+Duration::from_millis(delay));}
       if attempt!=Attempt::NotFound{a.retry_at=None;}
      }
     }
    }
    g=s.wake.wait_timeout(g,Duration::from_millis(25)).unwrap_or_else(|e|e.into_inner()).0;
   }
  })?;
  Ok(Self{shared,monitor:Some(monitor),_owner:std::marker::PhantomData})
 }
 pub fn observer(&self)->Observer{Observer{shared:self.shared.clone()}}
 pub fn begin(&self,request:u64,budget:Duration,cancelled:Arc<dyn Fn()->bool+Send+Sync>)->Result<Scope<'_>,&'static str>{
  self.begin_bound([0;3],request,budget,cancelled)
 }
 pub fn begin_bound(&self,context:[u64;3],request:u64,budget:Duration,cancelled:Arc<dyn Fn()->bool+Send+Sync>)->Result<Scope<'_>,&'static str>{
  if request==0||budget.is_zero(){return Err("invalid cancellation scope")}
  let mut g=self.shared.state.lock().map_err(|_|"cancellation state poisoned")?;
  if !g.alive||self.shared.shutdown.load(std::sync::atomic::Ordering::Acquire)||g.active.is_some(){return Err("worker cancellation scope unavailable")}
  let generation=g.next.checked_add(1).ok_or("cancellation generation exhausted")?;g.next=generation;let key=Key{request,generation,context};
  g.active=Some(Active{key,started:Instant::now(),budget,cancelled,pending:None,retry_at:None,regular_attempts:0,budget_chance_used:false});self.shared.wake.notify_one();Ok(Scope{shared:self.shared.clone(),key,_worker:std::marker::PhantomData})
 }
}
impl Scope<'_>{
 pub fn replace_cancel(&self,cancelled:Arc<dyn Fn()->bool+Send+Sync>)->Result<(),&'static str>{let mut g=self.shared.state.lock().map_err(|_|"cancellation state poisoned")?;let a=g.active.as_mut().filter(|a|a.key==self.key).ok_or("stale cancellation scope")?;a.cancelled=cancelled;self.shared.wake.notify_one();Ok(())}

 // Only call after measurement returned and its leases/read registration dropped.
 pub fn finish(self)->Option<Pending>{let mut g=self.shared.state.lock().unwrap_or_else(|e|e.into_inner());let result=g.active.as_ref().filter(|a|a.key==self.key).and_then(|a|a.pending);if g.active.as_ref().is_some_and(|a|a.key==self.key){g.active=None;}self.shared.wake.notify_one();drop(g);result}
}
impl Drop for Scope<'_>{fn drop(&mut self){let mut g=self.shared.state.lock().unwrap_or_else(|e|e.into_inner());if g.active.as_ref().is_some_and(|a|a.key==self.key){g.active=None;self.shared.wake.notify_one();}}}
impl Drop for Controller{fn drop(&mut self){if let Ok(mut g)=self.shared.state.lock(){g.alive=false;self.shared.wake.notify_one();}if let Some(t)=self.monitor.take(){let _=t.join();}}}
#[cfg(windows)]mod native{
 use super::*;use std::ffi::c_void;
 #[link(name="kernel32")]unsafe extern "system"{fn OpenThread(access:u32,inherit:i32,id:u32)->*mut c_void;fn GetCurrentThreadId()->u32;fn CancelSynchronousIo(h:*mut c_void)->i32;fn GetLastError()->u32;fn CloseHandle(h:*mut c_void)->i32;}
 struct OwnedThread(usize);
 impl Backend for OwnedThread{fn cancel(&self)->Attempt{let r=unsafe{CancelSynchronousIo(self.0 as *mut c_void)};if r!=0{Attempt::Requested}else{match unsafe{GetLastError()}{1168=>Attempt::NotFound,e=>Attempt::Failed(e)}}}}
 impl Drop for OwnedThread{fn drop(&mut self){unsafe{CloseHandle(self.0 as *mut c_void);}}}
 impl Controller{pub fn for_current_dedicated_worker()->std::io::Result<Self>{let h=unsafe{OpenThread(1,0,GetCurrentThreadId())};if h.is_null(){return Err(std::io::Error::last_os_error())}Self::start(Arc::new(OwnedThread(h as usize)))}}
}
#[cfg(test)]mod tests{
 use super::*;use std::sync::atomic::{AtomicUsize,AtomicBool,Ordering};
 struct Fake(Arc<AtomicUsize>,Attempt);impl Backend for Fake{fn cancel(&self)->Attempt{self.0.fetch_add(1,Ordering::SeqCst);self.1}}
 fn wait(f:impl Fn()->bool){let end=Instant::now()+Duration::from_secs(2);while !f(){assert!(Instant::now()<end);thread::sleep(Duration::from_millis(2));}}
 #[test]fn cancelled_then_healthy_next_request_no_old_recancel(){let calls=Arc::new(AtomicUsize::new(0));let c=Controller::start(Arc::new(Fake(calls.clone(),Attempt::Requested))).unwrap();let flag=Arc::new(AtomicBool::new(false));let f=flag.clone();let s=c.begin(1,Duration::from_secs(30),Arc::new(move||f.load(Ordering::SeqCst))).unwrap();flag.store(true,Ordering::SeqCst);wait(||c.observer().pending(1).is_some());assert_eq!(s.finish().unwrap().reason,Reason::User);let next=c.begin(2,Duration::from_secs(30),Arc::new(||false)).unwrap();thread::sleep(Duration::from_millis(80));assert_eq!(calls.load(Ordering::SeqCst),1);assert!(c.observer().pending(1).is_none());assert!(next.finish().is_none());}
 #[test]fn notfound_retries_are_bounded_until_actual_finish(){let calls=Arc::new(AtomicUsize::new(0));let c=Controller::start(Arc::new(Fake(calls.clone(),Attempt::NotFound))).unwrap();let s=c.begin(3,Duration::from_millis(10),Arc::new(||false)).unwrap();wait(||c.observer().pending(3).is_some());wait(||calls.load(Ordering::SeqCst)==4);thread::sleep(Duration::from_millis(80));assert_eq!(calls.load(Ordering::SeqCst),4);assert!(c.observer().pending(3).unwrap().budget_expired);assert!(c.begin(4,Duration::from_secs(30),Arc::new(||false)).is_err());assert_eq!(s.finish().unwrap().reason,Reason::TimeBudget);}
 #[test]fn shutdown_requests_once_and_refuses_new_work(){let calls=Arc::new(AtomicUsize::new(0));let c=Controller::start(Arc::new(Fake(calls.clone(),Attempt::Requested))).unwrap();let s=c.begin(5,Duration::from_secs(30),Arc::new(||false)).unwrap();c.observer().request_shutdown();wait(||c.observer().pending(5).is_some());assert_eq!(s.finish().unwrap().reason,Reason::Shutdown);assert!(c.begin(6,Duration::from_secs(30),Arc::new(||false)).is_err());assert_eq!(calls.load(Ordering::SeqCst),1);}
}

#[cfg(test)]mod bounded_retry_tests {
 use super::*;use std::sync::atomic::{AtomicBool,AtomicUsize,Ordering};
 fn wait(f:impl Fn()->bool){let end=Instant::now()+Duration::from_secs(3);while !f(){assert!(Instant::now()<end,"bounded retry test deadline");thread::sleep(Duration::from_millis(2));}}
 struct LaterIo{io:Arc<AtomicBool>,calls:Arc<AtomicUsize>}
 impl Backend for LaterIo{fn cancel(&self)->Attempt{self.calls.fetch_add(1,Ordering::SeqCst);if self.io.load(Ordering::Acquire){Attempt::Requested}else{Attempt::NotFound}}}
 struct Fixed(Attempt,Arc<AtomicUsize>);impl Backend for Fixed{fn cancel(&self)->Attempt{self.1.fetch_add(1,Ordering::SeqCst);self.0}}
 #[test]fn notfound_then_later_same_request_io_receives_requested(){
  let io=Arc::new(AtomicBool::new(false));let calls=Arc::new(AtomicUsize::new(0));let c=Controller::start(Arc::new(LaterIo{io:io.clone(),calls:calls.clone()})).unwrap();
  let scope=c.begin_bound([86,1,1],8601,Duration::from_secs(2),Arc::new(||true)).unwrap();wait(||c.observer().pending_bound([86,1,1],8601).is_some());assert_eq!(c.observer().pending_bound([86,1,1],8601).unwrap().attempt,Attempt::NotFound);io.store(true,Ordering::Release);wait(||c.observer().pending_bound([86,1,1],8601).is_some_and(|p|p.attempt==Attempt::Requested));let count=calls.load(Ordering::SeqCst);assert!((2..=4).contains(&count));thread::sleep(Duration::from_millis(150));assert_eq!(calls.load(Ordering::SeqCst),count);let p=scope.finish().unwrap();assert_eq!(p.reason,Reason::User);assert_eq!(p.attempt,Attempt::Requested);println!("late IO cancellation requested after {count} attempts; controlled model only");
 }
 #[test]fn scope_finish_revokes_all_old_retries_before_next_request(){
  let calls=Arc::new(AtomicUsize::new(0));let c=Controller::start(Arc::new(Fixed(Attempt::NotFound,calls.clone()))).unwrap();let s=c.begin(8602,Duration::from_secs(2),Arc::new(||true)).unwrap();wait(||c.observer().pending(8602).is_some());let old=s.finish().unwrap();assert_eq!(old.attempt,Attempt::NotFound);let baseline=calls.load(Ordering::SeqCst);
  let next=c.begin(8603,Duration::from_secs(2),Arc::new(||false)).unwrap();thread::sleep(Duration::from_millis(550));assert_eq!(calls.load(Ordering::SeqCst),baseline);assert!(c.observer().pending(8602).is_none());assert!(next.finish().is_none());
 }
 #[test]fn exhausted_notfound_keeps_pending_and_budget_gets_one_final_attempt(){
  let calls=Arc::new(AtomicUsize::new(0));let c=Controller::start(Arc::new(Fixed(Attempt::NotFound,calls.clone()))).unwrap();let s=c.begin(8604,Duration::from_millis(800),Arc::new(||true)).unwrap();
  wait(||calls.load(Ordering::SeqCst)==4);let early=c.observer().pending(8604).unwrap();assert_eq!(early.reason,Reason::User);assert!(!early.budget_expired);
  wait(||calls.load(Ordering::SeqCst)==5);thread::sleep(Duration::from_millis(150));assert_eq!(calls.load(Ordering::SeqCst),5);let p=c.observer().pending(8604).unwrap();assert_eq!(p.attempts,5);assert!(p.budget_expired);assert_eq!(p.reason,Reason::User);assert_eq!(p.attempt,Attempt::NotFound);assert!(c.begin(8605,Duration::from_secs(1),Arc::new(||false)).is_err());assert_eq!(s.finish().unwrap(),p);
 }
 #[test]fn requested_and_failed_never_blind_retry_but_budget_state_updates(){
  for result in [Attempt::Requested,Attempt::Failed(5)]{let calls=Arc::new(AtomicUsize::new(0));let c=Controller::start(Arc::new(Fixed(result,calls.clone()))).unwrap();let s=c.begin(8606,Duration::from_millis(60),Arc::new(||true)).unwrap();wait(||c.observer().pending(8606).is_some_and(|p|p.budget_expired));thread::sleep(Duration::from_millis(120));assert_eq!(calls.load(Ordering::SeqCst),1);let p=s.finish().unwrap();assert_eq!(p.reason,Reason::User);assert_eq!(p.attempt,result);assert_eq!(p.attempts,1);assert!(p.budget_expired);}
 }
}
