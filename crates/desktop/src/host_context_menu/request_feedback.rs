//! Presentation feedback only. Invocation authorization stays in the controller.
//! Owner + captured menu generation + controller snapshot token identify one session;
//! recapturing a display revision must not change that session identity.
#[derive(Default)]
pub(super) struct Feedback { pending:Option<(u64,u64,u64)> }
impl Feedback {
 pub fn request(&mut self,key:(u64,u64,u64)){self.pending=Some(key);}
 pub fn consume(&mut self,key:(u64,u64,u64))->bool {
  if self.pending==Some(key){self.pending=None;true}else{false}
 }
}
#[cfg(test)]mod tests {
 use super::*;
 #[test]fn cancel_then_new_background_probe_has_no_global_feedback(){let mut f=Feedback::default();f.request((1,2,3));assert!(f.consume((1,2,3)));assert!(!f.consume((1,2,3)));f=Feedback::default();assert!(!f.consume((1,4,5)));}
 #[test]fn old_failure_does_not_consume_new_request(){let mut f=Feedback::default();f.request((1,2,3));f=Feedback::default();f.request((1,4,5));assert!(!f.consume((1,2,3)));assert!(f.consume((1,4,5)));assert!(!f.consume((1,4,5)));}
 #[test]fn each_identity_component_matters(){for stale in [(9,2,3),(1,9,3),(1,2,9)]{let mut f=Feedback::default();f.request((1,2,3));assert!(!f.consume(stale));assert!(f.consume((1,2,3)));}}
 #[test]fn new_probe_resets_unconsumed_request(){let mut f=Feedback::default();f.request((1,2,3));f=Feedback::default();assert!(!f.consume((1,2,3)));}
}
