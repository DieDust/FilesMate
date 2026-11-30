//! Transport-independent bounded refresh policy. No engine, threads, scans or I/O.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub struct Authority{pub incarnation:u64,pub source:u64,pub policy:u64}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum Observation{Unchanged,Scheduled,Revoke}
#[derive(Debug)]pub struct Refresh{authority:Authority,accepted:u64,latest:u64,due:Option<u64>,flight:Option<(u64,u64)>,serial:u64,failures:u8,stopped:bool}
impl Refresh{
 pub fn new(authority:Authority,revision:u64)->Self{Self{authority,accepted:revision,latest:revision,due:None,flight:None,serial:0,failures:0,stopped:false}}
 pub fn observe(&mut self,a:Authority,revision:u64,now:u64)->Observation{if self.stopped{return Observation::Unchanged}if a!=self.authority||revision<self.latest{self.stop();return Observation::Revoke}if revision==self.latest{return Observation::Unchanged}self.latest=revision;if self.due.is_none()&&self.flight.is_none(){self.due=Some(now.saturating_add(250));}Observation::Scheduled}
 pub fn begin(&mut self,now:u64)->Option<(u64,u64)>{if self.stopped||self.flight.is_some()||self.due.is_none_or(|d|now<d){return None}self.serial+=1;let token=(self.serial,self.latest);self.flight=Some(token);self.due=None;Some(token)}
 /// A completed finite result may publish although newer content exists: every displayed
 /// row must have passed ordinary fresh inspection. Never authorize operations from this token.
 pub fn finish(&mut self,token:(u64,u64),success:bool,now:u64)->bool{if self.stopped||self.flight!=Some(token){return false}self.flight=None;if success{self.accepted=token.1;self.failures=0;if self.latest>self.accepted{self.due=Some(now.saturating_add(500));}true}else{self.failures=self.failures.saturating_add(1);let delay=1000u64<<self.failures.saturating_sub(1).min(2);self.due=Some(now.saturating_add(delay));false}}
 pub fn finish_revision(&mut self,token:(u64,u64),revision:u64,now:u64)->bool{if revision<token.1{return self.finish(token,false,now)}if !self.finish(token,true,now){return false}self.accepted=revision;self.latest=self.latest.max(revision);self.due=if self.latest>revision{Some(now.saturating_add(500))}else{None};true}
 pub fn stop(&mut self){self.stopped=true;self.flight=None;self.due=None;self.serial=self.serial.saturating_add(1);}
 pub fn pending(&self)->bool{!self.stopped&&(self.latest!=self.accepted||self.flight.is_some())}
}
#[cfg(test)]mod tests{use super::*;fn a()->Authority{Authority{incarnation:1,source:1,policy:1}}
 #[test]fn ten_hz_changes_do_not_postpone_forever_or_spawn_parallel(){let mut s=Refresh::new(a(),1);for i in 1..=3{s.observe(a(),i+1,i*100);}let t=s.begin(350).unwrap();assert!(s.begin(350).is_none());for i in 4..=20{s.observe(a(),i+1,i*100);}assert!(s.finish(t,true,2000));assert!(s.pending());assert!(s.begin(2499).is_none());let next=s.begin(2500).unwrap();assert_eq!(next.1,21);assert!(s.finish_revision(next,22,2600));assert!(!s.pending());}
 #[test]fn no_change_no_work(){let mut s=Refresh::new(a(),1);for n in 0..1000{assert_eq!(s.observe(a(),1,n),Observation::Unchanged);assert!(s.begin(n).is_none());}}
 #[test]fn source_policy_or_incarnation_revokes_and_late_reply_cannot_publish(){for a2 in [Authority{incarnation:2,..a()},Authority{source:2,..a()},Authority{policy:2,..a()}]{let mut s=Refresh::new(a(),1);s.observe(a(),2,0);let t=s.begin(250).unwrap();assert_eq!(s.observe(a2,2,300),Observation::Revoke);assert!(!s.finish(t,true,400));assert!(s.begin(9999).is_none());}}
 #[test]fn cancel_edit_or_leave_stops_and_late_success_is_rejected(){let mut s=Refresh::new(a(),1);s.observe(a(),2,0);let t=s.begin(250).unwrap();s.stop();assert!(!s.finish(t,true,300));assert!(s.begin(9999).is_none());}
 #[test]fn failure_backoff_is_one_two_four_seconds_bounded(){let mut s=Refresh::new(a(),1);s.observe(a(),2,0);let mut now=250;for delay in [1000,2000,4000,4000]{let t=s.begin(now).unwrap();assert!(!s.finish(t,false,now));assert!(s.begin(now+delay-1).is_none());now+=delay;}}
 #[test]fn superseded_token_never_replaces_new_batch(){let mut s=Refresh::new(a(),1);s.observe(a(),2,0);let old=s.begin(250).unwrap();s.finish(old,false,300);let new=s.begin(1300).unwrap();assert!(!s.finish(old,true,1350));assert!(s.finish(new,true,1400));}
}
