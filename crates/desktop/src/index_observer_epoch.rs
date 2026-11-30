//! Bridge process-global edge-triggered workers to independent observing views.
use std::sync::atomic::{AtomicU64,Ordering};
pub(super) struct Epoch(AtomicU64);
pub(super) static INDEX:Epoch=Epoch(AtomicU64::new(1));
impl Epoch {
 pub(super) fn observe(&self,changed:bool,interested:bool,seen:&mut u64)->bool {
  let current=if changed{self.0.fetch_add(1,Ordering::AcqRel).wrapping_add(1)}else{self.0.load(Ordering::Acquire)};
  if !interested || *seen==current{return false}
  *seen=current;true
 }
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn hidden_window_cannot_consume_settings_final_transition(){
  let e=Epoch(AtomicU64::new(1));let(mut quick,mut settings,mut second)=(0,0,0);
  assert!(e.observe(false,true,&mut settings)); assert!(e.observe(false,true,&mut second));
  assert!(!e.observe(true,false,&mut quick)); // first observer took the final worker edge
  assert!(e.observe(false,true,&mut settings)); assert!(e.observe(false,true,&mut second));
  assert!(!e.observe(false,true,&mut settings)); assert!(e.observe(false,true,&mut quick));
 }
 #[test]fn repeated_inactive_polls_do_not_redraw_and_hidden_to_visible_catches_up(){
  let e=Epoch(AtomicU64::new(1));let mut seen=0;
  for _ in 0..3{assert!(!e.observe(true,false,&mut seen));}
  assert!(e.observe(false,true,&mut seen));assert!(!e.observe(false,true,&mut seen));
 }
}
