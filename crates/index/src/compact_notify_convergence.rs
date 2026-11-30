//! Constant-size ordinary-notification bookkeeping. No filesystem I/O, retained
//! child paths, journal cursor or filesystem snapshot claim.
use super::*;
use std::sync::atomic::AtomicU64;
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(super) enum Notice { Ignore, Change, Hard }
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) enum Readiness { Clean, Changed, Stop }
#[derive(Clone,Copy,Default,Debug)]
pub(super) struct Stamp { pub change:u64, pub gap:u64 }
pub(super) fn classify(root:&Path,event:&notify::Result<notify::Event>)->Notice {
 let Ok(e)=event else{return Notice::Hard};
 if e.need_rescan()||e.paths.len()>32||e.paths.iter().any(|p|p.as_os_str().len()>32768){return Notice::Hard}
 if matches!(e.kind,notify::EventKind::Access(_)|notify::EventKind::Modify(notify::event::ModifyKind::Metadata(notify::event::MetadataKind::AccessTime))){return Notice::Ignore}
 if e.paths.is_empty()||matches!(e.kind,notify::EventKind::Any|notify::EventKind::Other
  |notify::EventKind::Create(notify::event::CreateKind::Other)
  |notify::EventKind::Remove(notify::event::RemoveKind::Other)
  |notify::EventKind::Modify(notify::event::ModifyKind::Other)){return Notice::Hard}
 let r=path_key(root);let mut related=false;
 for path in &e.paths {
  // Unknown/relative spellings cannot be softened into an ordinary change.
  if !path.is_absolute()||path.components().any(|c|matches!(c,std::path::Component::ParentDir)){return Notice::Hard}
  let p=path_key(path);
  if p==r||r.starts_with(&(p.clone()+"005c")){return Notice::Hard}
  if p.starts_with(&(r.clone()+"005c")){related=true}
 }
 if related {Notice::Change}else{Notice::Ignore}
}
/// Diagnostic categories only. They never weaken Notice::Hard or reset Retry.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]#[repr(usize)]
pub(super) enum HardReason{WatchError,Rescan,EventBudget,PathInvalid,RootAncestor,Unknown,ObserverLoss,ActorOverflow,RegistrationLost}
const HARD_NAMES:[&str;9]=["watch_error","rescan","event_budget","path_invalid","root_ancestor","unknown","observer_loss","actor_overflow","registration_lost"];
fn hard_reason(root:&Path,event:&notify::Result<notify::Event>)->HardReason{
 let Ok(e)=event else{return HardReason::WatchError};
 if e.need_rescan(){return HardReason::Rescan}
 if e.paths.len()>32||e.paths.iter().any(|p|p.as_os_str().len()>32768){return HardReason::EventBudget}
 if e.paths.is_empty()||matches!(e.kind,notify::EventKind::Any|notify::EventKind::Other|notify::EventKind::Create(notify::event::CreateKind::Other)|notify::EventKind::Remove(notify::event::RemoveKind::Other)|notify::EventKind::Modify(notify::event::ModifyKind::Other)){return HardReason::Unknown}
 if e.paths.iter().any(|p|!p.is_absolute()||p.components().any(|c|matches!(c,std::path::Component::ParentDir))){return HardReason::PathInvalid}
 let r=path_key(root);if e.paths.iter().any(|p|{let p=path_key(p);p==r||r.starts_with(&(p+"005c"))}){return HardReason::RootAncestor}
 HardReason::Unknown
}
pub(super) struct Ingress {root:PathBuf,exclusions:Option<(Arc<exclusions::Compiled>,u64)>,change:AtomicU64,gap:AtomicU64,hard_counts:[AtomicU64;9],last_hard:AtomicU64}
impl Ingress {
 pub fn new(root:PathBuf)->Self{Self{root,exclusions:None,change:AtomicU64::new(0),gap:AtomicU64::new(0),hard_counts:std::array::from_fn(|_|AtomicU64::new(0)),last_hard:AtomicU64::new(9)}}
 pub fn with_exclusions(root:PathBuf,exclusions:Arc<exclusions::Compiled>,volume:u64)->Self{Self{root,exclusions:Some((exclusions,volume)),change:AtomicU64::new(0),gap:AtomicU64::new(0),hard_counts:std::array::from_fn(|_|AtomicU64::new(0)),last_hard:AtomicU64::new(9)}}
 /// Suppress only known ordinary changes wholly inside excluded directory trees.
 /// Gaps, malformed events, and ancestor/root events remain hard invalidations.
 pub fn classify(&self,event:&notify::Result<notify::Event>)->Notice{
  let notice=classify(&self.root,event);
  if notice!=Notice::Change{return notice}
  if let (Some((exclusions,volume)),Ok(event))=(&self.exclusions,event){
   if !event.paths.is_empty()&&event.paths.iter().all(|p|exclusions.excludes_directory(p,*volume)){return Notice::Ignore}
  }
  notice
 }
 fn bump(&self,value:&AtomicU64){if value.fetch_update(Ordering::SeqCst,Ordering::SeqCst,|n|n.checked_add(1)).is_err(){self.gap.store(u64::MAX,Ordering::SeqCst);}}
 pub fn record(&self,n:Notice){match n{Notice::Ignore=>{},Notice::Change=>self.bump(&self.change),Notice::Hard=>self.bump(&self.gap)}}
 pub fn note_hard(&self,reason:HardReason){let n=reason as usize;let _=self.hard_counts[n].fetch_update(Ordering::Relaxed,Ordering::Relaxed,|v|Some(v.saturating_add(1)));self.last_hard.store(n as u64,Ordering::Relaxed);}
 pub fn hard_summary(&self)->String{let values=HARD_NAMES.iter().enumerate().map(|(i,name)|format!("{name}={}",self.hard_counts[i].load(Ordering::Relaxed))).collect::<Vec<_>>().join(",");let last=self.last_hard.load(Ordering::Relaxed) as usize;format!("native_hard_boundary_counts({values}); last_native_hard={}",HARD_NAMES.get(last).copied().unwrap_or("none"))}
 pub fn observe(&self,event:&notify::Result<notify::Event>,loss:bool){let n=if loss{Notice::Hard}else{self.classify(event)};if n==Notice::Hard{self.note_hard(if loss{HardReason::ObserverLoss}else{hard_reason(&self.root,event)})}self.record(n)}
 pub fn changed_paths(&self,paths:&[PathBuf]){
  if paths.is_empty()||paths.len()>1024{self.record(Notice::Hard);return}
  for path in paths{self.observe(&Ok(notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Any)).add_path(path.clone())),false);}
 }
 pub fn stamp(&self)->Stamp{Stamp{change:self.change.load(Ordering::SeqCst),gap:self.gap.load(Ordering::SeqCst)}}
}
/// One automatic follow-up per unstable episode. Quiet genuine EOF or explicit reset
/// starts a new episode; ordinary events never
/// reset this quota or move an already chosen deadline. Exhaustion is visible.
pub(super) struct Retry {left:u8,pending:Option<Instant>,pub suspended:bool,cooldown:Option<Instant>,quiet_since:Option<Instant>,quiet_stamp:Option<Stamp>,backoff:u8}
impl Default for Retry{fn default()->Self{Self{left:1,pending:None,suspended:false,cooldown:None,quiet_since:None,quiet_stamp:None,backoff:0}}}
impl Retry {
 pub fn remaining(&self)->u8{self.left}
 pub fn explicit(&mut self){*self=Self::default()}
 /// Only a consumed real EOF whose final readiness was Clean ends the unstable
 /// episode. Read issues may remain Partial; this is not a completeness claim.
 pub fn settled(&mut self){*self=Self::default()}
 pub fn schedule(&mut self,now:Instant)->Option<Instant>{
  if let Some(at)=self.pending{return Some(at)}
  if self.left==0{self.suspended=true;if self.cooldown.is_none(){let seconds=[30u64,60,120,300][usize::from(self.backoff.min(3))];self.backoff=self.backoff.saturating_add(1).min(4);self.cooldown=Some(now+Duration::from_secs(seconds));self.quiet_since=Some(now);self.quiet_stamp=None;}return None}
  self.left-=1;let at=now+Duration::from_secs(5);self.pending=Some(at);Some(at)
 }
 /// A timer is permission to try a full scan, never evidence of continuity.
 /// While parked the watcher may be absent; the next attempt revalidates it.
 pub fn recover_after_quiet(&mut self,now:Instant,stamp:Stamp)->bool{
  if !self.suspended{return false}
  let changed=self.quiet_stamp.is_some_and(|s|s.gap!=stamp.gap);
  self.quiet_stamp=Some(stamp);if changed{self.quiet_since=Some(now)}
  if self.cooldown.is_none_or(|at|now<at)||self.quiet_since.is_none_or(|at|now.saturating_duration_since(at)<Duration::from_secs(5)){return false}
  self.suspended=false;self.left=1;self.pending=None;self.cooldown=None;self.quiet_since=None;self.quiet_stamp=None;true
 }
 pub fn started(&mut self){self.pending=None}
}
pub(super) const SUSPENDED:&str="Source kept changing; automatic full-scan follow-up exhausted; observed/previous results retained. Waiting for bounded backoff and an observed hard-gap-free window before another full scan; no completeness or live incremental guarantee.";

#[cfg(test)]mod hard_reason_tests{
 use super::*;
 #[test]fn fixed_hard_categories_do_not_change_decisions_or_retain_paths(){
  let root=PathBuf::from(r"C:\owned-hard-fixture");let ingress=Ingress::new(root.clone());
  let events=[Err(notify::Error::generic("private secret filename")),Ok(notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Any)).add_path(root.clone())),Ok(notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Any)).add_path(PathBuf::from("relative-private"))),Ok(notify::Event::new(notify::EventKind::Any))];
  for event in &events{assert_eq!(classify(&root,event),Notice::Hard);ingress.observe(event,false);}assert_eq!(ingress.stamp().gap,4);let text=ingress.hard_summary();assert!(text.contains("watch_error=1"));assert!(text.contains("root_ancestor=1"));assert!(text.contains("path_invalid=1"));assert!(text.contains("unknown=1"));assert!(!text.contains("secret"));assert!(!text.contains("private"));assert!(!text.contains("owned-hard"));
 }
 #[test]fn observer_loss_and_actor_boundaries_are_separate_saturating_diagnostics(){
  let ingress=Ingress::new(PathBuf::from(r"C:\owned-hard-fixture"));let event=Ok(notify::Event::new(notify::EventKind::Access(notify::event::AccessKind::Any)));assert_eq!(ingress.classify(&event),Notice::Ignore);ingress.observe(&event,true);assert_eq!(ingress.stamp().gap,1);
  ingress.note_hard(HardReason::ActorOverflow);ingress.note_hard(HardReason::RegistrationLost);assert_eq!(ingress.stamp().gap,1,"diagnostic note never changes safety stamp");ingress.hard_counts[8].store(u64::MAX,Ordering::Relaxed);ingress.note_hard(HardReason::RegistrationLost);assert_eq!(ingress.hard_counts[8].load(Ordering::Relaxed),u64::MAX);assert!(ingress.hard_summary().len()<512);
 }
}

#[cfg(test)]mod quiet_recovery_tests{
 use super::*;
 fn exhaust(r:&mut Retry,t:Instant){assert!(r.schedule(t).is_some());r.started();assert!(r.schedule(t).is_none());}
 #[test]fn exhausted_waits_thirty_seconds_and_never_claims_clean(){let t=Instant::now();let mut r=Retry::default();exhaust(&mut r,t);assert!(!r.recover_after_quiet(t+Duration::from_secs(29),Stamp::default()));assert!(r.recover_after_quiet(t+Duration::from_secs(30),Stamp::default()));assert_eq!(r.remaining(),1);}
 #[test]fn continued_events_postpone_quiet_without_resetting_backoff(){let t=Instant::now();let mut r=Retry::default();exhaust(&mut r,t);assert!(!r.recover_after_quiet(t,Stamp::default()));assert!(!r.recover_after_quiet(t+Duration::from_secs(30),Stamp{change:1,gap:1}));assert!(!r.recover_after_quiet(t+Duration::from_secs(34),Stamp{change:1,gap:1}));assert!(r.recover_after_quiet(t+Duration::from_secs(35),Stamp{change:1,gap:1}));exhaust(&mut r,t+Duration::from_secs(35));assert!(!r.recover_after_quiet(t+Duration::from_secs(94),Stamp::default()));assert!(r.recover_after_quiet(t+Duration::from_secs(95),Stamp::default()));}
 #[test]fn settled_resets_backoff_but_timer_attempt_does_not(){let t=Instant::now();let mut r=Retry::default();for n in 0..8{let at=t+Duration::from_secs(n*1000);exhaust(&mut r,at);assert!(!r.recover_after_quiet(at,Stamp::default()));assert!(r.recover_after_quiet(at+Duration::from_secs(300),Stamp::default()));}assert_eq!(r.backoff,4);r.settled();assert_eq!(r.backoff,0);assert!(!r.suspended);}
}

#[cfg(test)]mod ordinary_change_recovery_tests{
 use super::*;
 #[test]fn continuous_known_changes_do_not_starve_hard_gap_recovery(){let t=Instant::now();let mut r=Retry::default();r.schedule(t);r.started();r.schedule(t);for n in 0..30{assert!(!r.recover_after_quiet(t+Duration::from_secs(n),Stamp{change:n,gap:0}));}assert!(r.recover_after_quiet(t+Duration::from_secs(30),Stamp{change:30,gap:0}));}
}
