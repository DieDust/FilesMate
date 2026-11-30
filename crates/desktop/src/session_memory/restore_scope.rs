//! Loading and restoring belong to one directory/query projection, including query ABA.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Projection<T> {
    pub ticket:T,
    pub query_generation:u64,
}
impl<T> Projection<T> {
    pub fn new(ticket:T,query_generation:u64)->Self {Self{ticket,query_generation}}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RestoreIntent<T> {
    pub projection:Projection<T>,
    pub request:u64,
}
impl<T:Copy+PartialEq> RestoreIntent<T> {
    pub fn current(self,current:Option<Projection<T>>)->bool {current==Some(self.projection)}
    pub fn accepts_reply(self,current:Option<Projection<T>>,ticket:T,request:u64)->bool {
        self.current(current) && ticket==self.projection.ticket && request==self.request
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restore_scope_rejects_late_load_after_same_directory_ticket_query_aba() {
        let directory=(7u64,3u64);
        let original=Projection::new(directory,10);
        let load=RestoreIntent{projection:original,request:41};
        assert!(load.accepts_reply(Some(original),directory,41));
        for query_generation in [11,12] {
            // Returning to the same options cannot return to the old generation.
            let current=Projection::new(directory,query_generation);
            assert!(!load.current(Some(current)));
            assert!(!load.accepts_reply(Some(current),directory,41));
        }
    }
    #[test]
    fn restore_scope_refresh_retires_old_restore_and_rejects_relabelled_ack() {
        let old=Projection::new((7u64,3u64),10);
        let current=Projection::new((7u64,4u64),10);
        let restore=RestoreIntent{projection:old,request:42};
        assert!(!restore.current(Some(current)));
        assert!(!restore.accepts_reply(Some(current),old.ticket,42));
        assert!(!restore.accepts_reply(Some(current),current.ticket,42));
        let reloaded=RestoreIntent{projection:current,request:43};
        assert!(!reloaded.accepts_reply(Some(current),current.ticket,42));
        assert!(reloaded.accepts_reply(Some(current),current.ticket,43));
    }
    #[test]
    fn restore_scope_keeps_the_same_projection_and_rejects_retired_navigation() {
        let projection=Projection::new((7u64,3u64),10);
        let restore=RestoreIntent{projection,request:44};
        assert!(restore.current(Some(projection)));
        assert!(restore.accepts_reply(Some(projection),projection.ticket,44));
        assert!(!restore.current(None));
        assert!(!restore.accepts_reply(None,projection.ticket,44));
        assert!(!restore.accepts_reply(Some(projection),(8,3),44));
    }
    #[test]
    fn restore_scope_user_takeover_survives_release_but_cannot_cross_query_aba() {
        use super::super::scroll_restore::ScrollRestore;
        let first=Projection::new((7u64,3u64),10);
        let control=Some(first);
        // Mouse release only ends the drag. The current projection keeps control
        // when an in-flight Load completes and creates its ScrollRestore later.
        let mut late=Some(ScrollRestore::new(first,45,0.625,control));
        assert!(late.as_ref().unwrap().blocks_actor_anchor(first));
        assert_eq!(ScrollRestore::take_for(&mut late,first),None);
        late.as_mut().unwrap().acknowledge(first,45);
        let block_final_view=late.as_ref().unwrap().blocks_actor_anchor(first);
        assert_eq!(ScrollRestore::take_for(&mut late,first),None);
        assert!(block_final_view && late.is_none());
        // Same Directory ticket and same options are still a new query owner.
        let aba=Projection::new(first.ticket,12);
        let mut fresh=Some(ScrollRestore::new(aba,46,0.5,control));
        assert!(!fresh.as_ref().unwrap().blocks_actor_anchor(aba));
        fresh.as_mut().unwrap().acknowledge(first,46);
        assert_eq!(ScrollRestore::take_for(&mut fresh,aba),None);
        fresh.as_mut().unwrap().acknowledge(aba,46);
        assert_eq!(ScrollRestore::take_for(&mut fresh,aba),Some(0.5));
        assert!(fresh.is_none());
    }
}
