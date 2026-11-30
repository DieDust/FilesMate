//! A persistence-only permit, independent of ordinary result delivery.
#[derive(Clone)]
pub(crate) struct Readback<T,R,S> {ticket:T, generation:u64, root:R, intent:S}
impl<T:PartialEq,R:PartialEq,S:PartialEq> Readback<T,R,S> {
    pub fn new(ticket:T,generation:u64,root:R,intent:S)->Self {Self{ticket,generation,root,intent}}
    pub fn matches(&self,ticket:Option<&T>,generation:u64,root:&R,intent:Option<&S>)->bool {
        ticket==Some(&self.ticket) && generation==self.generation && root==&self.root && intent==Some(&self.intent)
    }
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn cancelled_draft_retains_exact_legal_binding_without_result_delivery() {
        let permit=Readback::new((1,2),10,(7,"owned-root"),(3,"legal-options",4));
        assert!(permit.matches(Some(&(1,2)),10,&(7,"owned-root"),Some(&(3,"legal-options",4))));
        // An invalid raw editor string is intentionally absent from this binding.
        for _raw in ["1.","bad",""] {assert!(permit.matches(Some(&(1,2)),10,&(7,"owned-root"),Some(&(3,"legal-options",4))));}
    }
    #[test] fn late_capture_and_save_cannot_cross_query_aba_owner_root_or_intent() {
        let permit=Readback::new((1,2),10,(7,"owned-root"),(3,"legal-options",4));
        assert!(!permit.matches(Some(&(1,2)),12,&(7,"owned-root"),Some(&(3,"legal-options",4))));
        assert!(!permit.matches(Some(&(2,2)),10,&(7,"owned-root"),Some(&(3,"legal-options",4))));
        assert!(!permit.matches(Some(&(1,3)),10,&(7,"owned-root"),Some(&(3,"legal-options",4))));
        assert!(!permit.matches(Some(&(1,2)),10,&(8,"owned-root"),Some(&(3,"legal-options",4))));
        assert!(!permit.matches(Some(&(1,2)),10,&(7,"renamed-root"),Some(&(3,"legal-options",4))));
        assert!(!permit.matches(Some(&(1,2)),10,&(7,"owned-root"),Some(&(3,"other-options",4))));
        assert!(!permit.matches(Some(&(1,2)),10,&(7,"owned-root"),Some(&(3,"legal-options",5))));
        assert!(!permit.matches(None,10,&(7,"owned-root"),None));
    }
    #[test] fn two_tabs_keep_independent_permits() {
        let left=Readback::new((1,2),10,7,3);let right=Readback::new((2,5),20,8,4);
        assert!(left.matches(Some(&(1,2)),10,&7,Some(&3)));
        assert!(right.matches(Some(&(2,5)),20,&8,Some(&4)));
        assert!(!left.matches(Some(&(2,5)),20,&8,Some(&4)));
    }
}
