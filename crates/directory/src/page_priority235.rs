//! A Page may yield one disposable projection; its retry must finish.
//! This does not touch the IO foreground epoch, native cancellation or cache bounds.
use fm_contracts::Ticket;
use std::sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}};
pub(crate) struct Manager { active:Mutex<Option<Active>> }
struct Active {ticket:Ticket,revision:u64,spent:Arc<AtomicBool>,flag:Arc<AtomicBool>}
pub(crate) struct Lease {owner:Arc<Manager>,pub flag:Arc<AtomicBool>,ticket:Ticket,revision:u64}
impl Manager {
 pub fn new()->Arc<Self>{Arc::new(Self{active:Mutex::new(None)})}
 pub fn enter(self:&Arc<Self>,ticket:Ticket,revision:u64,spent:Arc<AtomicBool>)->Lease{
  let flag=Arc::new(AtomicBool::new(false));
  if let Ok(mut active)=self.active.lock(){*active=Some(Active{ticket,revision,spent,flag:flag.clone()});}
  record("begin",ticket,revision,false,false);
  Lease{owner:self.clone(),flag,ticket,revision}
 }
 pub fn demand(&self,ticket:Ticket,revision:u64){
  let (matching,preempt)=self.active.lock().ok().and_then(|active|active.as_ref().map(|active|{
   let matching=active.ticket==ticket&&active.revision==revision;
   let preempt=matching&&enabled()&&active.spent.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_ok();
   if preempt{active.flag.store(true,Ordering::Release);}(matching,preempt)
  })).unwrap_or((false,false));
  record("page",ticket,revision,matching,preempt);
 }
 pub fn published(&self,ticket:Ticket,revision:u64,spent:&AtomicBool){spent.store(false,Ordering::Release);record("published",ticket,revision,false,false);}
}
impl Drop for Lease {
 fn drop(&mut self){
  if let Ok(mut active)=self.owner.active.lock(){if active.as_ref().is_some_and(|v|Arc::ptr_eq(&v.flag,&self.flag)){*active=None;}}
  record("end",self.ticket,self.revision,false,self.flag.load(Ordering::Acquire));
 }
}
#[cfg(not(feature="page235-diagnostic"))]fn enabled()->bool{true}
#[cfg(feature="page235-diagnostic")]fn enabled()->bool{DIAG_ENABLED.load(Ordering::Acquire)}
#[cfg(feature="page235-diagnostic")]static DIAG_ENABLED:AtomicBool=AtomicBool::new(false);
#[cfg(feature="page235-diagnostic")]static DIAG:std::sync::OnceLock<Mutex<(std::time::Instant,Vec<serde_json::Value>,usize)>>=std::sync::OnceLock::new();
#[cfg(feature="page235-diagnostic")]pub fn configure(value:bool){DIAG_ENABLED.store(value,Ordering::Release);}
#[cfg(feature="page235-diagnostic")]pub fn diagnostics()->serde_json::Value{
 let d=DIAG.get_or_init(||Mutex::new((std::time::Instant::now(),Vec::new(),0))).lock().unwrap();
 serde_json::json!({"enabled":enabled(),"events":d.1,"dropped":d.2,"capacity":512})
}
fn record(kind:&str,ticket:Ticket,revision:u64,matching:bool,preempt:bool){
 #[cfg(feature="page235-diagnostic")]if let Ok(mut d)=DIAG.get_or_init(||Mutex::new((std::time::Instant::now(),Vec::new(),0))).lock(){
  if d.1.len()<512 {let ms=d.0.elapsed().as_secs_f64()*1000.;d.1.push(serde_json::json!({"ms":ms,"kind":kind,"ticket":ticket,"revision":revision,"matching":matching,"preempt":preempt}));}else{d.2+=1;}
 }
 #[cfg(not(feature="page235-diagnostic"))]let _=(kind,ticket,revision,matching,preempt);
}
#[cfg(test)]mod tests{
 use super::*;
 fn ticket(session:u64,generation:u64)->Ticket{Ticket{session,generation,lane:fm_contracts::Lane::Directory}}
 #[test]fn one_yield_then_retry_protected_until_real_publish(){
  let m=Manager::new();let spent=Arc::new(AtomicBool::new(false));let t=ticket(1,1);
  let a=m.enter(t,4,spent.clone());m.demand(t,4);assert!(a.flag.load(Ordering::Acquire));drop(a);
  let b=m.enter(t,4,spent.clone());for _ in 0..80{m.demand(t,4);}assert!(!b.flag.load(Ordering::Acquire));drop(b);
  m.published(t,5,&spent);let c=m.enter(t,5,spent);m.demand(t,5);assert!(c.flag.load(Ordering::Acquire));
 }
 #[test]fn old_page_other_panel_or_generation_never_yields(){
  let m=Manager::new();let spent=Arc::new(AtomicBool::new(false));let t=ticket(1,2);let a=m.enter(t,4,spent.clone());
  for (other,r) in [(ticket(2,2),4),(ticket(1,1),4),(t,3),(t,5)]{m.demand(other,r);}assert!(!a.flag.load(Ordering::Acquire));assert!(!spent.load(Ordering::Acquire));
 }
 #[test]fn finished_query_cannot_be_interrupted_and_old_drop_cannot_clear_new(){
  let m=Manager::new();let spent=Arc::new(AtomicBool::new(false));let t=ticket(1,2);let a=m.enter(t,4,spent.clone());let b=m.enter(t,5,spent.clone());drop(a);m.demand(t,5);assert!(b.flag.load(Ordering::Acquire));drop(b);spent.store(false,Ordering::Release);m.demand(t,5);assert!(!spent.load(Ordering::Acquire));
 }
 #[test]fn panels_have_separate_fairness_permits(){
  let m=Manager::new();let a_spent=Arc::new(AtomicBool::new(false));let b_spent=Arc::new(AtomicBool::new(false));let a=m.enter(ticket(1,1),4,a_spent.clone());m.demand(ticket(1,1),4);drop(a);let b=m.enter(ticket(2,1),4,b_spent.clone());m.demand(ticket(2,1),4);assert!(b.flag.load(Ordering::Acquire));assert!(a_spent.load(Ordering::Acquire));
 }
}
