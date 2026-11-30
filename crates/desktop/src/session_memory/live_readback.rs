//! Strictly bounded retries only for an actor publication revision change.
#[derive(Clone,Copy)]
pub(super) struct Budget {revision:u64,remaining:u8}
impl Budget {
    pub(super) fn new(revision:u64)->Self {Self{revision,remaining:2}}
    pub(super) fn revision(self)->u64 {self.revision}
    pub(super) fn remaining(self)->u8 {self.remaining}
    pub(super) fn retry(&mut self,actual:u64)->bool {
        if actual==0 || actual==self.revision || self.remaining==0 {return false;}
        self.revision=actual;self.remaining-=1;true
    }
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn changed_revision_has_two_retries_and_no_reset() {
        let mut b=Budget::new(3);assert!(b.retry(4));assert!(b.retry(5));assert!(!b.retry(6));
    }
    #[test] fn same_or_unknown_revision_is_a_real_failure() {
        let mut b=Budget::new(3);assert!(!b.retry(3));assert!(!b.retry(0));assert_eq!(b.remaining(),2);
    }
}
