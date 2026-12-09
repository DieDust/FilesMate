//! One coalesced refresh with explicit loss origins. Causes never authorize skipping.
use fm_contracts::RowId;
use std::{collections::HashSet,time::{Duration,Instant}};
const DEBOUNCE:Duration=Duration::from_millis(120);
const COOLDOWN:Duration=Duration::from_secs(1);
const LIMIT:usize=128;
#[derive(Clone,Copy,Debug)]pub(super)enum Cause{Unspecified,ModeGap(u64),NativeOverflow,UnscopedLoss,LeaseGap(u64),AbandonedLease,NativeEvent,CoverageInvalidated}
#[derive(Clone,Copy,Default,Debug)]pub(super)struct Causes{
 unspecified:bool,mode_gap:Option<u64>,native_overflow:bool,unscoped_loss:bool,
 lease_gap:Option<u64>,abandoned_lease:bool,native_event:bool,coverage_invalidated:bool,generation_conflict:bool,
}
impl Causes{
 pub fn json(self)->serde_json::Value{serde_json::json!({"unspecified":self.unspecified,"mode_gap":self.mode_gap,"native_overflow":self.native_overflow,"unscoped_loss":self.unscoped_loss,"lease_gap":self.lease_gap,"abandoned_lease":self.abandoned_lease,"native_event":self.native_event,"coverage_invalidated":self.coverage_invalidated,"generation_conflict":self.generation_conflict})}
 fn add(&mut self,cause:Cause){match cause{
  Cause::Unspecified=>self.unspecified=true,Cause::NativeOverflow=>self.native_overflow=true,Cause::UnscopedLoss=>self.unscoped_loss=true,
  Cause::AbandonedLease=>self.abandoned_lease=true,Cause::NativeEvent=>self.native_event=true,Cause::CoverageInvalidated=>self.coverage_invalidated=true,
  Cause::ModeGap(g)=>{self.generation_conflict|=self.mode_gap.is_some_and(|old|old!=g);self.mode_gap=Some(g);},
  Cause::LeaseGap(g)=>{self.generation_conflict|=self.lease_gap.is_some_and(|old|old!=g);self.lease_gap=Some(g);},
 }}
}
#[derive(Default)]pub(super)struct Refresh{rows:HashSet<RowId>,all:bool,first:Option<Instant>,last:Option<Instant>,causes:Causes}
impl Refresh{
 pub fn pending(&self)->bool{self.first.is_some()}
 pub fn request(&mut self,row:Option<RowId>,now:Instant){self.request_from(row,now,Cause::Unspecified);}
 pub fn request_native(&mut self, row: RowId, now: Instant) -> bool {
    if self.all || self.rows.contains(&row) {
        self.causes.add(Cause::NativeEvent);
        return false;
    }
    self.request_from(Some(row), now, Cause::NativeEvent);
    true
 }
 pub fn request_from(&mut self,row:Option<RowId>,now:Instant,cause:Cause){
  self.first.get_or_insert(now);self.causes.add(cause);
  match row{Some(row)if !self.all&&self.rows.len()<LIMIT=>{self.rows.insert(row);},_=>{self.all=true;self.rows.clear();}}
 }
 pub fn take(&mut self,now:Instant,running:bool)->Option<(bool,HashSet<RowId>)>{self.take_with_causes(now,running).map(|(all,rows,_)|(all,rows))}
 pub fn take_with_causes(&mut self,now:Instant,running:bool)->Option<(bool,HashSet<RowId>,Causes)>{
  let first=self.first?;
  if running||now.duration_since(first)<DEBOUNCE||self.last.is_some_and(|last|now.duration_since(last)<COOLDOWN){return None;}
  self.first=None;self.last=Some(now);
  Some((std::mem::take(&mut self.all),std::mem::take(&mut self.rows),std::mem::take(&mut self.causes)))
 }
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]
 fn duplicate_native_notifications_share_one_projection_invalidation() {
    let now = Instant::now();
    let mut refresh = Refresh::default();
    assert!(refresh.request_native(RowId(7), now));
    assert!(!refresh.request_native(RowId(7), now + Duration::from_millis(10)));
    assert!(refresh.request_native(RowId(8), now + Duration::from_millis(15)));
    let (all, rows, causes) = refresh.take_with_causes(now + DEBOUNCE, false).unwrap();
    assert!(!all && causes.native_event);
    assert_eq!(rows, HashSet::from([RowId(7), RowId(8)]));
    assert!(refresh.request_native(RowId(7), now + DEBOUNCE));
 }
 #[test]
 fn a_duplicate_at_capacity_keeps_the_pending_rows_scoped() {
    let now = Instant::now();
    let mut refresh = Refresh::default();
    for row in 0..LIMIT as i64 {
        assert!(refresh.request_native(RowId(row), now));
    }
    assert!(!refresh.request_native(RowId(0), now));
    let (all, rows, _) = refresh.take_with_causes(now + DEBOUNCE, false).unwrap();
    assert!(!all);
    assert_eq!(rows.len(), LIMIT);
 }
 #[test]fn burst_is_single_pending_and_preserves_real_overflow_with_mode_gap(){let t=Instant::now();let mut r=Refresh::default();for _ in 0..1000{r.request_from(Some(RowId(7)),t,Cause::NativeEvent);}r.request_from(None,t,Cause::ModeGap(2));r.request_from(None,t,Cause::NativeOverflow);assert!(r.take_with_causes(t+DEBOUNCE,true).is_none());let(all,_,c)=r.take_with_causes(t+DEBOUNCE,false).unwrap();assert!(all&&c.native_event&&c.native_overflow&&c.mode_gap==Some(2));assert!(!r.pending());assert!(r.take(t+COOLDOWN,false).is_none());}
 #[test]fn late_generation_and_lease_gap_are_not_erased(){let t=Instant::now();let mut r=Refresh::default();r.request_from(None,t,Cause::ModeGap(2));r.request_from(None,t,Cause::ModeGap(3));r.request_from(None,t,Cause::LeaseGap(5));r.request_from(None,t,Cause::CoverageInvalidated);let(_,_,c)=r.take_with_causes(t+DEBOUNCE,false).unwrap();assert!(c.generation_conflict&&c.mode_gap==Some(3)&&c.lease_gap==Some(5)&&c.coverage_invalidated);}
 #[test]fn old_unspecified_requests_and_row_cap_stay_conservative(){let t=Instant::now();let mut r=Refresh::default();for n in 0..1000{r.request(Some(RowId(n)),t);}assert!(r.rows.len()<=LIMIT);let(all,_,c)=r.take_with_causes(t+DEBOUNCE,false).unwrap();assert!(all&&c.unspecified);r.request_from(None,t+DEBOUNCE,Cause::UnscopedLoss);assert!(r.take(t+DEBOUNCE*2,false).is_none());let(all,_,c)=r.take_with_causes(t+DEBOUNCE+COOLDOWN,false).unwrap();assert!(all&&c.unscoped_loss&&!c.unspecified);}
}
