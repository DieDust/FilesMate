//! One bounded first-All coverage plan and unpaid registration debt per panel.
use fm_contracts::{Ticket,RowId,LocatedFile};
pub(crate) const FRESH_DISCOVERY_ENABLED:bool=true;
#[derive(Clone,Copy)]
pub(super) struct Owner {pub ticket:Ticket,pub memory_revision:u64}
impl Owner {fn matches(self,other:Self)->bool {self.ticket==other.ticket && self.memory_revision==other.memory_revision}}
#[derive(Clone,Copy)]
struct Debt {owner:Owner,generation:Option<u64>}
#[derive(Clone,Copy)]
struct Plan {owner:Owner,generation:Option<u64>,ready:bool,clean:bool,fresh_discovery:bool,known_subtree:bool,held_gap:bool}
#[derive(Default)]
pub(super) struct Coverage {plan:Option<Plan>,debt:Option<Debt>,repair_needed:bool,target:Option<(RowId,LocatedFile)>}
impl Coverage {
    pub fn has_debt(&self)->bool {self.debt.is_some()}
    pub fn active(&self)->bool {self.plan.is_some()}
    pub fn begin(&mut self,owner:Owner) {
        self.target=None;
        // Freshness is owed even when no old lease existed and no mode-gap
        // token will ever arrive. Only a completed fresh baseline can repay it.
        self.debt=Some(Debt {owner,generation:None});
        self.plan=Some(Plan {owner,generation:None,ready:false,clean:true,fresh_discovery:false,known_subtree:false,held_gap:false});
    }
    pub fn begin_discovery(&mut self,owner:Owner){self.begin(owner);self.plan.as_mut().unwrap().fresh_discovery=true;}
    pub fn fresh_discovery(&self)->bool{self.plan.is_some_and(|p|p.fresh_discovery)}
    pub fn begin_subtree(&mut self,owner:Owner,row:RowId,file:LocatedFile){self.begin(owner);self.plan.as_mut().unwrap().known_subtree=true;self.target=Some((row,file));}
    pub fn bounded_scope(&self)->bool{self.plan.is_some_and(|p|p.fresh_discovery||p.known_subtree)}
    pub fn subtree_target(&self)->Option<(RowId,&LocatedFile)>{if self.plan.is_some_and(|p|p.known_subtree){self.target.as_ref().map(|(row,file)|(*row,file))}else{None}}

    pub fn take_repair(&mut self)->bool{std::mem::take(&mut self.repair_needed)}
    // Cancelling intent never certifies cached membership or spends unpaid debt.
    pub fn stop(&mut self) {self.repair_needed|=self.plan.is_some_and(|p|(p.fresh_discovery||p.known_subtree)&&p.held_gap);self.plan=None;}
    pub fn distrust(&mut self) {if let Some(p)=&mut self.plan {p.clean=false;}}
    pub fn admit(&mut self,owner:Owner,request:Option<(u64,Option<bool>)>,single:bool)->bool {
        let Some(p)=&mut self.plan else {
            // A notification can enqueue background work after Collapse while
            // the cancelled first-All registration is still pending. Keep that
            // work behind the same bounded receipt barrier; it cannot certify
            // the unpaid membership and would otherwise occupy an old IO slot.
            return !self.has_debt() || !matches!(request,Some((_,None)));
        };
        if !p.owner.matches(owner) || !single {p.clean=false;}
        let Some((generation,status))=request else {p.clean=false;return true};
        match p.generation {
            None=>{
                p.generation=Some(generation);
                // Explicit new full-root intent may own a fresh reconciliation of
                // unpaid debt; cancellation alone never performs this transfer.
                if let Some(d)=&mut self.debt {d.owner=owner;d.generation=Some(generation);}
            }
            Some(previous) if previous!=generation=>{p.clean=false;p.generation=Some(generation);}
            _=>{}
        }
        p.ready=status==Some(true);
        if status==Some(false) {p.clean=false;}
        // Pending is bounded by WatchManager's existing 8-second deadline.
        // Failure/unavailable keeps the original real-read + Partial fallback.
        status.is_some()
    }
    pub fn gap(&mut self,owner:Owner,generation:u64,single:bool)->bool {
        self.debt=Some(Debt {owner,generation:Some(generation)});
        let covered=self.plan.is_some_and(|p|p.clean && single && p.owner.matches(owner) && p.generation==Some(generation));
        if covered{self.plan.as_mut().unwrap().held_gap=true;}covered
    }
    pub fn finish(&mut self,owner:Owner,healthy_generation:Option<u64>,single:bool,successful:bool)->bool {
        let Some(p)=self.plan.take() else{return false};
        let matches=successful && single && p.clean && p.ready && p.owner.matches(owner)
            && p.generation.is_some() && p.generation==healthy_generation;
        if matches && self.debt.is_some_and(|d|d.owner.matches(owner) && d.generation==healthy_generation) {
            self.debt=None;return true;
        }
        self.repair_needed=(p.fresh_discovery||p.known_subtree) && p.held_gap;
        false
    }
}
#[cfg(test)] mod tests {
    use super::*;use fm_contracts::Lane;
    fn owner(n:u64)->Owner {Owner{ticket:Ticket{session:1,lane:Lane::Directory,generation:1},memory_revision:n}}
    #[test] fn pending_cancel_does_not_spend_debt_and_fresh_intent_can_reconcile() {
        let mut c=Coverage::default();c.begin(owner(1));assert!(!c.admit(owner(1),Some((2,None)),true));assert!(c.gap(owner(1),2,true));
        c.stop();assert!(c.has_debt());c.begin(owner(3));assert!(!c.admit(owner(3),Some((2,None)),true));
        assert!(c.admit(owner(3),Some((2,Some(true))),true));assert!(!c.finish(owner(1),Some(2),true,true));assert!(c.has_debt());
        c.begin(owner(4));assert!(c.admit(owner(4),Some((2,Some(true))),true));assert!(c.finish(owner(4),Some(2),true,true));assert!(!c.has_debt());
    }
    #[test] fn cancel_without_any_mode_gap_token_keeps_freshness_owed() {
        let mut c=Coverage::default();c.begin(owner(1));c.stop();assert!(c.has_debt());
        c.begin(owner(2));assert!(!c.admit(owner(2),Some((7,None)),true));assert!(c.has_debt());
        assert!(c.admit(owner(2),Some((7,Some(true))),true));assert!(c.finish(owner(2),Some(7),true,true));assert!(!c.has_debt());
    }
    #[test] fn failure_shared_root_and_real_loss_do_not_spend_debt() {
        for mode in 0..3 {let mut c=Coverage::default();c.begin(owner(1));c.admit(owner(1),Some((2,Some(true))),true);c.gap(owner(1),2,true);
            if mode==2 {c.distrust();}assert!(!c.finish(owner(1),Some(2),mode!=1,mode!=0));assert!(c.has_debt());}
    }
    #[test] fn changed_generation_and_memory_owner_cannot_settle() {
        for changed_owner in [false,true] {let mut c=Coverage::default();c.begin(owner(1));c.admit(owner(1),Some((2,None)),true);c.gap(owner(1),2,true);
            let current=if changed_owner {owner(2)}else{owner(1)};let generation=if changed_owner {2}else{3};
            c.admit(current,Some((generation,Some(true))),true);assert!(!c.finish(current,Some(generation),true,true));assert!(c.has_debt());}
    }

    #[test] fn cancelled_baseline_background_refresh_waits_for_pending_registration() {
        let mut c=Coverage::default();c.begin(owner(1));
        assert!(!c.admit(owner(1),Some((2,None)),true));c.stop();
        assert!(!c.admit(owner(2),Some((2,None)),true));assert!(c.has_debt());
        assert!(c.admit(owner(2),Some((2,Some(true))),true));assert!(c.has_debt());
        assert!(c.admit(owner(2),Some((2,Some(false))),true));assert!(c.has_debt());
        assert!(c.admit(owner(2),None,true));
    }
}

#[cfg(test)]mod discovery_tests{
 use super::*;use fm_contracts::Lane;
 fn o(n:u64)->Owner{Owner{ticket:Ticket{session:196,lane:Lane::Directory,generation:1},memory_revision:n}}
 #[test]fn fresh_plan_waits_for_ack_and_pays_only_matching_held_gap(){let mut c=Coverage::default();c.begin_discovery(o(1));assert!(!c.admit(o(1),Some((2,None)),true));assert!(c.gap(o(1),2,true));assert!(c.admit(o(1),Some((2,Some(true))),true));assert!(c.finish(o(1),Some(2),true,true));assert!(!c.has_debt()&&!c.take_repair());assert!(!c.gap(o(1),2,true),"late gap after completion still requests refresh");}
 #[test]fn real_loss_shared_catalog_failure_and_late_generation_need_repair(){for n in 0..4{let mut c=Coverage::default();c.begin_discovery(o(1));c.admit(o(1),Some((2,Some(true))),true);assert!(c.gap(o(1),2,true));if n==0{c.distrust();}if n==1{c.admit(o(1),Some((2,Some(true))),false);}if n==2{c.admit(o(1),Some((3,Some(true))),true);}assert!(!c.finish(o(1),Some(if n==2{3}else{2}),true,n!=3));assert!(c.has_debt()&&c.take_repair());assert!(!c.take_repair());}}
 #[test]fn cancellation_and_failed_registration_never_claim_covered(){let mut c=Coverage::default();c.begin_discovery(o(1));assert!(!c.admit(o(1),Some((2,None)),true));c.gap(o(1),2,true);c.stop();assert!(c.has_debt());assert!(!c.finish(o(1),Some(2),true,true));let mut c=Coverage::default();c.begin_discovery(o(2));assert!(c.admit(o(2),Some((3,Some(false))),true));assert!(!c.finish(o(2),Some(3),true,true));assert!(c.has_debt());}
}

#[cfg(test)]#[path="subtree201_coverage_tests.rs"]mod known_subtree_tests;
