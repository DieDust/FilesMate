//! Only an unchanged native lease's logical-generation gap can be covered here.
//! Native overflow/mode changes are independent and never discharged by this proof.
use fm_contracts::{Ticket,RowId,FileId};
use std::time::Instant;
#[derive(Clone,Copy,Debug)]
pub(crate) struct Gap {pub generation:u64,pub barrier:Instant}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct Owner {pub ticket:Ticket,pub memory_revision:u64,pub root:RowId,pub identity:FileId}
#[derive(Clone,Copy)]
struct Scan {owner:Owner,job:u64,generation:u64,started:Instant,clean:bool}
impl Scan {
 fn covers(self,owner:Owner,gap:Gap)->bool {
  self.clean && self.owner==owner && self.generation==gap.generation && self.started>=gap.barrier
 }
}
#[derive(Default)]
pub(crate) struct Coverage {active:Option<Scan>,receipt:Option<Scan>,debt:Option<Gap>}
impl Coverage {
 pub fn pending(&self)->bool {self.debt.is_some()}
 pub fn start(&mut self,owner:Owner,job:u64,generation:Option<u64>,started:Instant) {
  #[cfg(all(test,windows))]crate::nav182_actor_tests::event(format!("start {owner:?} job={job} generation={generation:?} at={started:?}"));
  self.receipt=None;
  self.active=generation.map(|generation|Scan{owner,job,generation,started,clean:true});
 }
 pub fn distrust(&mut self) {
  #[cfg(all(test,windows))]crate::nav182_actor_tests::event("distrust".into());
  self.receipt=None;if let Some(scan)=&mut self.active {scan.clean=false;}
 }
 /// true means enqueue the ordinary refresh; false means a proven receipt or
 /// the matching in-flight full-root scan owns the debt until its outcome.
 pub fn observe(&mut self,owner:Owner,gap:Gap,healthy_generation:Option<u64>,eligible:bool)->bool {
  #[cfg(all(test,windows))]crate::nav182_actor_tests::event(format!("observe {owner:?} gap={gap:?} healthy={healthy_generation:?} eligible={eligible} active_cover={} receipt_cover={}",self.active.is_some_and(|s|s.covers(owner,gap)),self.receipt.is_some_and(|s|s.covers(owner,gap))));
  if eligible && healthy_generation==Some(gap.generation)
    && self.receipt.is_some_and(|s|s.covers(owner,gap)) {self.debt=None;return false;}
  if eligible && self.active.is_some_and(|s|s.covers(owner,gap)) {
   self.debt=Some(gap);return false;
  }
  self.debt=None;true
 }
 pub fn finish(&mut self,owner:Owner,job:u64,successful:bool,healthy_generation:Option<u64>)->bool {
  #[cfg(all(test,windows))]crate::nav182_actor_tests::event(format!("finish {owner:?} job={job} success={successful} healthy={healthy_generation:?} active_job={:?}",self.active.map(|s|s.job)));
  let Some(scan)=self.active.filter(|s|s.job==job) else{return false};
  self.active=None;
  self.receipt=(successful && scan.clean && scan.owner==owner
    && healthy_generation==Some(scan.generation)).then_some(scan);
  let Some(gap)=self.debt.take() else{return false};
  !self.receipt.is_some_and(|s|s.covers(owner,gap))
 }
 pub fn abandon_missing(&mut self,owner:Owner,still_inflight:impl Fn(u64)->bool,cancelled:bool)->bool {
  if let Some(scan)=self.active {
   if cancelled || scan.owner!=owner || !still_inflight(scan.job) {
    #[cfg(all(test,windows))]crate::nav182_actor_tests::event(format!("abandon owner={owner:?} cancel={cancelled} still={}",still_inflight(scan.job)));
    self.active=None;self.receipt=None;return self.debt.take().is_some();
   }
  }
  false
 }
}
#[cfg(test)]mod tests {
 use super::*;use std::time::Duration;use fm_contracts::Lane;
 fn owner()->Owner {Owner{ticket:Ticket{session:1,lane:Lane::Directory,generation:2},memory_revision:3,root:RowId(4),identity:FileId{volume:5,object:6}}}
 fn setup()->(Coverage,Owner,Instant,Gap) {let t=Instant::now();(Coverage::default(),owner(),t,Gap{generation:7,barrier:t})}
 #[test]fn gap_before_scan_is_paid_only_on_successful_matching_acknowledged_completion(){
  let(mut c,o,t,g)=setup();c.start(o,10,Some(7),t+Duration::from_nanos(1));
  assert!(!c.observe(o,g,Some(7),true));assert!(c.pending());
  assert!(!c.finish(o,10,true,Some(7)));assert!(!c.pending());
 }
 #[test]fn receipt_can_cover_a_late_delivered_gap_but_not_a_newer_gap(){
  let(mut c,o,t,g)=setup();c.start(o,10,Some(7),t+Duration::from_nanos(1));c.finish(o,10,true,Some(7));
  assert!(!c.observe(o,g,Some(7),true));
  assert!(c.observe(o,Gap{barrier:t+Duration::from_nanos(2),..g},Some(7),true));
 }
 #[test]fn failure_cancel_pending_ack_and_new_generation_never_pay_debt(){
  for (success,ack) in [(false,Some(7)),(true,None),(true,Some(8))] {
   let(mut c,o,t,g)=setup();c.start(o,10,Some(7),t);assert!(!c.observe(o,g,ack,true));
   assert!(c.finish(o,10,success,ack));assert!(!c.pending());
  }
 }
 #[test]fn scan_started_before_barrier_requires_refresh(){
  let(mut c,o,t,g)=setup();c.start(o,10,Some(7),t);assert!(c.observe(o,Gap{barrier:t+Duration::from_nanos(1),..g},Some(7),true));
 }
 #[test]fn real_overflow_or_content_change_cannot_be_settled_by_the_receipt(){
  let(mut c,o,t,g)=setup();c.start(o,10,Some(7),t);assert!(!c.observe(o,g,Some(7),true));c.distrust();
  assert!(c.finish(o,10,true,Some(7)));
  assert!(c.observe(o,g,Some(7),true));
 }
 #[test]fn owner_identity_revision_and_new_gap_are_not_interchangeable(){
  let(mut c,o,t,g)=setup();c.start(o,10,Some(7),t);c.finish(o,10,true,Some(7));
  let variants=[Owner{ticket:Ticket{generation:9,..o.ticket},..o},Owner{memory_revision:9,..o},Owner{identity:FileId{object:9,..o.identity},..o},Owner{root:RowId(9),..o}];
  for other in variants {assert!(c.observe(other,g,Some(7),true));}
  assert!(c.observe(o,Gap{generation:8,..g},Some(8),true));assert!(c.observe(o,g,Some(7),false));
 }
 #[test]fn cancel_or_interrupted_read_cannot_leave_unpaid_debt_in_loading(){
  for cancel in [false,true] {let(mut c,o,t,g)=setup();c.start(o,10,Some(7),t);c.observe(o,g,Some(7),true);
   assert!(c.abandon_missing(o,|_|!cancel && false,cancel));assert!(!c.pending());}
 }
 #[test]fn old_job_completion_cannot_pay_a_new_job(){
  let(mut c,o,t,g)=setup();c.start(o,11,Some(7),t);c.observe(o,g,Some(7),true);
  assert!(!c.finish(o,10,true,Some(7)));assert!(c.pending());assert!(!c.finish(o,11,true,Some(7)));
 }
}
