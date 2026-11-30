//! Only explicit ExpandAll after its first growing snapshot receives a budget.
//! No catalog ordering, membership, cancellation or snapshot semantics live here.
#[derive(Default,Debug)]
pub(crate) struct Budget {enabled:bool,first_growth:bool,base_total:usize,last_build_ms:u64,pub(crate) completed:u64}
impl Budget {
 pub(crate) fn start(&mut self,total:usize){*self=Self{enabled:true,base_total:total,..Self::default()};}
 pub(crate) fn reset(&mut self){*self=Self::default();}
 pub(crate) fn enabled(&self)->bool{self.enabled}
 pub(crate) fn scanned(&mut self){if self.enabled{self.completed=self.completed.saturating_add(1);}}
 pub(crate) fn published(&mut self,total:usize,cost_ms:u64){if self.enabled{self.first_growth|=total>self.base_total;self.last_build_ms=cost_ms;}}
 pub(crate) fn delay_ms(&self,total:usize)->u64{
  let original=if total>=4096{500}else{200};
  if !self.enabled||!self.first_growth||total<4096{return original}
  // Large-tree measurements showed repeated structural projections dominating
  // enumeration. Leave useful time between expensive rebuilds. First content,
  // explicit interaction and terminal publication bypass this delay in service;
  // the lightweight processed-directory counter still updates every 250 ms.
  self.last_build_ms.saturating_mul(4).clamp(original,4000)
 }
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn first_growing_snapshot_keeps_original_deadline(){let mut b=Budget::default();b.start(600);b.published(600,900);assert_eq!(b.delay_ms(600),200);assert_eq!(b.delay_ms(5000),500);b.published(3800,30);assert_eq!(b.delay_ms(3800),200);}
 #[test]fn large_expensive_progress_has_finite_deadline(){let mut b=Budget::default();b.start(600);b.published(5000,400);assert_eq!(b.delay_ms(5000),1600);b.published(80000,900);assert_eq!(b.delay_ms(80000),3600);b.published(120600,u64::MAX);assert_eq!(b.delay_ms(120600),4000);}
 #[test]fn new_operation_and_explicit_edit_drop_previous_budget(){let mut b=Budget::default();b.start(600);b.scanned();b.published(80000,800);b.reset();assert_eq!(b.delay_ms(80000),500);assert_eq!(b.completed,0);b.start(120600);b.published(120600,800);assert_eq!(b.delay_ms(120600),500);assert!(!b.first_growth);}
 #[test]fn small_or_cheap_snapshots_are_not_slowed(){let mut b=Budget::default();b.start(0);b.published(100,900);assert_eq!(b.delay_ms(100),200);b.published(10000,20);assert_eq!(b.delay_ms(10000),500);}
 #[test]fn processing_counter_does_not_claim_visible_rows(){let mut b=Budget::default();b.scanned();assert_eq!(b.completed,0);b.start(600);for _ in 0..23{b.scanned();}assert_eq!(b.completed,23);b.published(600,20);assert_eq!(b.completed,23);}
}
