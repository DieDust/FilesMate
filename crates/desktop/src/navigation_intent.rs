//! Open results belong to an explicit session intent, not whichever folder is current later.
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NewTabDestination {
    TopLevel,
    Pane(crate::workspace_host::FolderTabTarget),
}

#[derive(Default)]
pub(super) struct NavigationIntents(HashMap<u64, Option<u64>>,HashMap<u64,NewTabTarget>);
struct NewTabTarget {
    request: u64,
    file: fm_contracts::LocatedFile,
    owner: (u64, u64),
    source: fm_contracts::Cancel,
    task: fm_contracts::Cancel,
    destination: NewTabDestination,
}

impl NavigationIntents {
    pub fn begin(&mut self, session: u64, request: u64) {
        // Selection capture and system dispatch register the same Open request.
        // Keep its explicit destination until a different request supersedes it.
        if self.current(session, request) {
            return;
        }
        self.1.remove(&session);
        self.0.insert(session, Some(request));
    }
    pub fn current(&self, session: u64, request: u64) -> bool { self.0.get(&session) == Some(&Some(request)) }
    pub fn blocked(&self, session: u64) -> bool { self.0.contains_key(&session) }
    pub fn cancel(&mut self, session: u64) { if self.blocked(session) { self.0.insert(session, None); } }
    pub fn navigated(&mut self, session: u64) { self.0.remove(&session);self.1.remove(&session); }
    pub fn mark_new_tab(&mut self,session:u64,request:u64,file:fm_contracts::LocatedFile,owner:(u64,u64),
        source:fm_contracts::Cancel,task:fm_contracts::Cancel,destination:NewTabDestination){
        if self.current(session,request){self.1.insert(session,NewTabTarget{request,file,owner,source,task,destination});}
    }
    pub fn cancel_new_tab(&mut self,session:u64){if self.1.contains_key(&session){self.navigated(session);}}
    pub fn failed_new_tab(&mut self,session:u64,request:u64){if self.1.get(&session).is_some_and(|target|target.request==request){self.navigated(session);}}
    pub fn new_tab_destination(&self,session:u64,request:u64,file:&fm_contracts::LocatedFile,owner:Option<(u64,u64)>)->Result<Option<NewTabDestination>,()> {
        let Some(target)=self.1.get(&session)else{return Ok(None);};
        if !self.current(session,request)||target.request!=request||target.file!=*file||Some(target.owner)!=owner||target.source.is_cancelled()||target.task.is_cancelled(){return Err(());}
        Ok(Some(target.destination))
    }
    pub fn submitted(&mut self, session: u64, request: u64) {
        if self.current(session, request) { self.navigated(session); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_native_open_does_not_unlock_previous_directory() {
        let mut intents=NavigationIntents::default();
        intents.begin(1,10);
        // Failure deliberately has no release transition.
        assert!(intents.blocked(1));
        intents.navigated(1);
        assert!(!intents.blocked(1));
        assert!(!intents.current(1,10));
    }
    #[test]
    fn latest_open_wins_in_either_completion_order() {
        for completions in [[10,11],[11,10]] {
            let mut intents=NavigationIntents::default();
            intents.begin(1,10); intents.begin(1,11);
            let mut applied=Vec::new();
            for id in completions {
                if intents.current(1,id) { applied.push(id); intents.navigated(1); }
            }
            assert_eq!(applied,vec![11]);
        }
    }
    #[test]
    fn back_forward_or_address_navigation_revokes_late_open() {
        let mut intents=NavigationIntents::default();
        intents.begin(1,10); intents.navigated(1);
        assert!(!intents.current(1,10));
    }
    #[test]
    fn cancel_rejects_even_already_queued_success_until_explicit_navigation() {
        let mut intents=NavigationIntents::default();
        intents.begin(1,10); intents.cancel(1);
        assert!(intents.blocked(1)); assert!(!intents.current(1,10));
        intents.submitted(1,10); assert!(intents.blocked(1));
        intents.begin(1,11); assert!(intents.current(1,11));
    }
    #[test]
    fn split_sessions_do_not_release_each_other() {
        let mut intents=NavigationIntents::default();
        intents.begin(1,10); intents.begin(2,11); intents.navigated(2);
        assert!(intents.blocked(1)); assert!(!intents.blocked(2));
    }
}

#[cfg(test)] mod new_tab_tests {
 use super::*;use fm_contracts::{Cancel,FileId,LocatedFile};
 fn file()->LocatedFile{LocatedFile{id:FileId{volume:1,object:2},path:"C:/owned/folder".into()}}
 #[test]
 fn purpose_is_bound_to_request_full_object_and_owner() {
     let mut intents = NavigationIntents::default();
     intents.begin(1, 9);
     intents.mark_new_tab(1, 9, file(), (2, 3), Cancel::default(), Cancel::default(), NewTabDestination::TopLevel);
     assert_eq!(intents.new_tab_destination(1, 9, &file(), Some((2, 3))), Ok(Some(NewTabDestination::TopLevel)));
     assert!(intents.new_tab_destination(1, 8, &file(), Some((2, 3))).is_err());
     assert!(intents.new_tab_destination(1, 9, &file(), Some((2, 4))).is_err());
     let mut replaced = file();
     replaced.path = "C:/other".into();
     assert!(intents.new_tab_destination(1, 9, &replaced, Some((2, 3))).is_err());
 }

 #[test]
 fn system_dispatch_keeps_the_new_tab_destination_bound_during_capture() {
     let owner = (2, 3);
     let pane = crate::workspace_host::FolderTabTarget { session: 5, slot: 1 };
     for destination in [NewTabDestination::TopLevel, NewTabDestination::Pane(pane)] {
         let mut intents = NavigationIntents::default();
         intents.begin(1, 9);
         intents.mark_new_tab(1, 9, file(), owner, Cancel::default(), Cancel::default(), destination);
         intents.begin(1, 9);
         assert_eq!(intents.new_tab_destination(1, 9, &file(), Some(owner)), Ok(Some(destination)));

         intents.begin(1, 10);
         assert!(!intents.current(1, 9));
         assert_eq!(intents.new_tab_destination(1, 10, &file(), Some(owner)), Ok(None));
     }
 }

 #[test]
 fn new_click_cancel_and_navigation_reject_late_destination() {
     let mut intents = NavigationIntents::default();
     let token = Cancel::default();
     intents.begin(1, 9);
     intents.mark_new_tab(1, 9, file(), (2, 3), token.clone(), Cancel::default(), NewTabDestination::TopLevel);
     token.cancel();
     assert!(intents.new_tab_destination(1, 9, &file(), Some((2, 3))).is_err());
     intents.cancel_new_tab(1);
     assert!(!intents.current(1, 9));
     intents.navigated(1);
     assert!(!intents.blocked(1));
 }

 #[test]
 fn a_new_tab_uses_its_original_logical_slot_and_isolated_source() {
     use crate::workspace_host::FolderTabTarget;
     let mut intents = NavigationIntents::default();
     let destination = NewTabDestination::Pane(FolderTabTarget { session: 3, slot: 2 });
     intents.begin(1, 9);
     intents.mark_new_tab(1, 9, file(), (2, 3), Cancel::default(), Cancel::default(), destination);
     intents.begin(2, 8);
     assert_eq!(intents.new_tab_destination(1, 9, &file(), Some((2, 3))), Ok(Some(destination)));
     assert_eq!(intents.new_tab_destination(2, 8, &file(), Some((2, 3))), Ok(None));
     intents.begin(1, 10);
     assert_eq!(intents.new_tab_destination(1, 10, &file(), Some((2, 3))), Ok(None));
 }
}
