//! Cancellation revokes an unfinished delivery without erasing a verified same-root snapshot.
use fm_contracts::LocatedFile;
use std::path::Path;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision { KeepCurrent, RetireKeepSnapshot, RetireClear }
#[derive(Clone, Copy)]
pub(crate) struct Snapshot<'a> {
    pub directory_page: bool,
    pub rows: usize,
    pub cached_rows: usize,
    pub directory: &'a Path,
    pub bound_root: Option<&'a LocatedFile>,
    pub view_root: Option<&'a LocatedFile>,
    pub query_generation: u64,
    pub view_query_generation: u64,
}
fn readable(snapshot: Snapshot<'_>) -> bool {
    snapshot.directory_page && snapshot.rows>0 && snapshot.cached_rows>0
        && snapshot.query_generation==snapshot.view_query_generation
        && snapshot.bound_root.is_some_and(|root|root.path.as_path()==snapshot.directory
            && snapshot.view_root==Some(root))
}
pub(crate) fn decide(navigating: bool, relocating: bool, pending_projection: bool,
    snapshot: Option<Snapshot<'_>>) -> Decision {
    if !navigating && !relocating && !pending_projection {Decision::KeepCurrent}
    else if !navigating && snapshot.is_some_and(readable) {Decision::RetireKeepSnapshot}
    else {Decision::RetireClear}
}
#[cfg(test)]
mod tests {
    use super::{decide,Decision,Snapshot};
    use fm_application::Session;
    use fm_contracts::{Cancel,FileId,Lane,LocatedFile};
    fn make_root(object:u64)->LocatedFile {LocatedFile {id:FileId {volume:1,object},path:std::path::PathBuf::from("C:/owned/root")}}
    fn snapshot(root:&LocatedFile)->Snapshot<'_> {Snapshot {directory_page:true,rows:3,cached_rows:3,
        directory:root.path.as_path(),bound_root:Some(root),view_root:Some(root),query_generation:7,view_query_generation:7}}
    fn retire(session:&Session,decision:Decision) {if decision!=Decision::KeepCurrent {session.cancel(Lane::Directory);}}
    #[test]
    fn cancel_before_root_binding_retires_the_new_lane_and_keeps_verified_rows() {
        let root=make_root(1);let mut session=Session::new(28,root.path.clone());
        let (old,_)=session.begin(Lane::Directory);let (pending,_)=session.begin(Lane::Directory);
        // directory_ticket/view still agree on old; relocating is the missing signal.
        let decision=decide(false,true,false,Some(snapshot(&root)));
        assert_eq!(decision,Decision::RetireKeepSnapshot);retire(&session,decision);
        assert!(!session.accepts(pending),"late RootBinding must not restart the cancelled refresh");
        assert!(!session.accepts(old),"retained old ticket must not admit UI delivery");
        let (refresh,_)=session.begin(Lane::Directory);
        assert!(session.accepts(refresh));assert!(!session.accepts(pending));
        // Current refresh RootBinding may reopen using the next generation.
        let (opened,_)=session.begin(Lane::Directory);assert!(session.accepts(opened));assert!(!session.accepts(refresh));
    }
    #[test]
    fn cancel_after_root_binding_keeps_the_same_snapshot_and_rejects_late_views() {
        let root=make_root(1);let mut session=Session::new(29,root.path.clone());let(old,_)=session.begin(Lane::Directory);
        let (pending,_)=session.begin(Lane::Directory);
        let decision=decide(false,false,true,Some(snapshot(&root)));
        assert_eq!(decision,Decision::RetireKeepSnapshot);retire(&session,decision);
        assert!(!session.accepts(pending));assert!(!session.accepts(old));
    }
    #[test]
    fn real_navigation_and_first_loading_empty_state_clear_instead_of_painting_old_rows() {
        let root=make_root(1);assert_eq!(decide(true,false,true,Some(snapshot(&root))),Decision::RetireClear);
        let mut empty=snapshot(&root);empty.rows=0;empty.cached_rows=0;
        assert_eq!(decide(false,false,true,Some(empty)),Decision::RetireClear);
        assert_eq!(decide(false,true,false,None),Decision::RetireClear);
    }
    #[test]
    fn mismatched_identity_path_query_or_uncached_rows_are_not_a_verified_snapshot() {
        let root=make_root(1);let replaced=make_root(2);let mut moved=root.clone();moved.path.push("other");
        let valid=snapshot(&root);
        for invalid in [Snapshot {view_root:Some(&replaced),..valid},Snapshot {directory:moved.path.as_path(),..valid},
            Snapshot {view_query_generation:6,..valid},Snapshot {cached_rows:0,..valid},Snapshot {directory_page:false,..valid}] {
            assert_eq!(decide(false,true,false,Some(invalid)),Decision::RetireClear);
        }
    }
    #[test]
    fn ordinary_traversal_cancel_keeps_delivery_for_the_actor_cancelled_snapshot() {
        let root=make_root(1);let mut session=Session::new(30,root.path.clone());let(ticket,_)=session.begin(Lane::Directory);
        let task=Cancel::default();task.cancel();
        let decision=decide(false,false,false,Some(snapshot(&root)));assert_eq!(decision,Decision::KeepCurrent);
        retire(&session,decision);assert!(session.accepts(ticket),"actor Cancelled View keeps its current ticket");
    }
}

/// A completed, current directory is not a cancellable read operation.
pub(crate) fn keep_idle_directory_live(directory: bool, current: bool, cancelled: bool,
    state: Option<&fm_contracts::LoadState>) -> bool {
    directory && current && !cancelled
        && matches!(state, Some(fm_contracts::LoadState::Complete | fm_contracts::LoadState::Empty))
}
#[cfg(test)] mod idle_escape_tests {
    use super::keep_idle_directory_live as keep;
    use fm_contracts::{Cancel,LoadState};
    #[test] fn complete_and_empty_are_live() {
        assert!(keep(true,true,false,Some(&LoadState::Complete)));
        assert!(keep(true,true,false,Some(&LoadState::Empty)));
    }
    #[test] fn unfinished_or_stale_directories_still_cancel() {
        for state in [LoadState::Unknown,LoadState::Loading,LoadState::Partial("x".into()),LoadState::Failed("x".into()),LoadState::Cancelled] {
            assert!(!keep(true,true,false,Some(&state)));
        }
        assert!(!keep(true,true,false,None));
        assert!(!keep(false,true,false,Some(&LoadState::Complete)));
        assert!(!keep(true,false,false,Some(&LoadState::Complete)));
        assert!(!keep(true,true,true,Some(&LoadState::Complete)));
    }
    #[test] fn idle_escape_revokes_old_gesture_but_allows_new_claim() {
        use crate::host_collection::bridge::DropClaim;
        let task=Cancel::default(); let mut intent=Cancel::default();
        let old=DropClaim::bound(task.clone(),intent.clone());
        if keep(true,true,task.is_cancelled(),Some(&LoadState::Complete)) {
            intent.cancel(); intent=Cancel::default();
        } else {task.cancel();}
        assert!(!old.valid());
        assert!(DropClaim::bound(task,intent).valid());
    }
}