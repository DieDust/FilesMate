#[derive(Default)]
pub(crate) struct RequestGate{next:u64,pending:Option<u64>}
impl RequestGate{
 pub(crate) fn issue(&mut self)->Option<u64>{
  self.pending=None;
  self.next=self.next.checked_add(1)?;
  self.pending=Some(self.next);Some(self.next)
 }
 pub(crate) fn pending(&self)->bool{self.pending.is_some()}
 pub(crate) fn revoke(&mut self)->bool{self.pending.take().is_some()}
 pub(crate) fn finish(&mut self,generation:u64)->bool{
  if self.pending!=Some(generation){return false}
  self.pending=None;true
 }
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn repeated_requests_reverse_replies(){let mut gate=RequestGate::default();let old=gate.issue().unwrap();let new=gate.issue().unwrap();assert!(!gate.finish(old));assert!(gate.finish(new));assert!(!gate.finish(old));}
 #[test]fn close_before_reply(){let mut gate=RequestGate::default();let request=gate.issue().unwrap();assert!(gate.revoke());assert!(!gate.finish(request));assert!(!gate.pending());}
 #[test]fn close_reopen_rejects_old_reply(){let mut gate=RequestGate::default();let old=gate.issue().unwrap();gate.revoke();let new=gate.issue().unwrap();assert!(!gate.finish(old));assert!(gate.pending());assert!(gate.finish(new));}
 #[test]fn reply_is_admitted_once(){let mut gate=RequestGate::default();let request=gate.issue().unwrap();assert!(gate.finish(request));assert!(!gate.finish(request));}
 #[test]fn generation_exhaustion_revokes_without_reuse(){let mut gate=RequestGate{next:u64::MAX,pending:Some(1)};assert_eq!(gate.issue(),None);assert!(!gate.pending());assert!(!gate.finish(1));}
}
