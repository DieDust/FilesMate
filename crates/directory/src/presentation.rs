//! Explicit directory presentation demand. Unknown consumers keep old behavior.
use fm_contracts::{Ticket,Lane,DIRECTORY_PANELS};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Presentations { states:HashMap<u64,(Ticket,bool)> }
impl Presentations {
    pub(super) fn report(&mut self,ticket:Ticket,visible:bool)->bool {
        if ticket.lane!=Lane::Directory {return false;}
        if let Some((previous,value))=self.states.get(&ticket.session) {
            if previous.generation>ticket.generation || (*previous==ticket && *value==visible) {return false;}
        } else if self.states.len()>=DIRECTORY_PANELS {return false;}
        self.states.insert(ticket.session,(ticket,visible));true
    }
    pub(super) fn visible(&self,ticket:Ticket)->bool {
        self.states.get(&ticket.session).filter(|(key,_)|*key==ticket).map_or(true,|(_,visible)|*visible)
    }
    pub(super) fn forget(&mut self,session:u64) {self.states.remove(&session);}
}

pub(super) fn coalesce(visible:bool,running:bool,structural:bool,first:bool,urgent:bool,restoring:bool,has_content:bool)->bool {
    !visible && running && structural && !first && !urgent && !restoring && has_content
}

#[cfg(test)]mod tests {
    use super::*;
    fn t(session:u64,generation:u64)->Ticket {Ticket{session,lane:Lane::Directory,generation}}
    #[test]fn unknown_and_new_generation_preserve_foreground_behavior(){
        let mut p=Presentations::default();assert!(p.visible(t(1,1)));
        assert!(p.report(t(1,1),false));assert!(!p.visible(t(1,1)));assert!(p.visible(t(1,2)));
        assert!(p.report(t(1,2),true));assert!(!p.report(t(1,1),false));assert!(p.visible(t(1,2)));
    }
    #[test]fn multiple_panes_windows_and_hidden_tabs_are_independent(){
        let mut p=Presentations::default();assert!(p.report(t(1,1),true));assert!(p.report(t(2,1),true));assert!(p.report(t(3,1),false));
        assert!(p.visible(t(1,1))&&p.visible(t(2,1))&&!p.visible(t(3,1)));
        assert!(p.report(t(1,1),false));assert!(p.visible(t(2,1)));assert!(p.report(t(3,1),true));assert!(p.visible(t(3,1)));
    }
    #[test]fn bounded_state_and_close_forget_never_hide_unknown_consumer(){
        let mut p=Presentations::default();for n in 0..DIRECTORY_PANELS{assert!(p.report(t(n as u64,1),false));}
        let next=t(DIRECTORY_PANELS as u64+1,1);assert!(!p.report(next,false));assert!(p.visible(next));
        p.forget(0);assert!(p.visible(t(0,1)));assert!(p.report(next,false));assert!(!p.visible(next));
    }
    #[test]fn duplicate_reports_do_not_repeat_wakes_and_wrong_lane_cannot_hide(){
        let mut p=Presentations::default();assert!(p.report(t(1,1),false));assert!(!p.report(t(1,1),false));
        assert!(p.report(t(1,1),true));assert!(!p.report(t(1,1),true));
        let other=Ticket{lane:Lane::Preview,..t(2,1)};assert!(!p.report(other,false));assert!(p.visible(other));
    }
    #[test]fn only_invisible_intermediate_structure_can_be_coalesced(){
        assert!(coalesce(false,true,true,false,false,false,true));
        assert!(!coalesce(true,true,true,false,false,false,true),"visible loading must keep updates");
        assert!(!coalesce(false,true,true,true,false,false,true),"first content is never deferred");
        assert!(!coalesce(false,true,true,false,false,false,false),"zero-row Loading is not first content");
        assert!(!coalesce(false,false,true,false,false,false,true),"terminal/cancel state is never deferred");
        assert!(!coalesce(false,true,true,false,true,false,true),"explicit user demand is never deferred");
        assert!(!coalesce(false,true,true,false,false,true,true),"restore acknowledgement is never deferred");
        assert!(!coalesce(false,true,false,false,false,false,true),"selection-only and status updates are kept");
    }
}
