//! Selection identity is independent of background publication revisions.
use fm_application::context_menu::Binding;
use fm_contracts::{FileId, RowId, Ticket, ViewSummary};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SelectionStamp {
    ticket: Ticket,
    query: u64,
    selection: u64,
    count: usize,
    root: Option<FileId>,
    primary: Option<(RowId, FileId)>,
}
impl SelectionStamp {
    pub fn from_view(view: &ViewSummary) -> Self {
        Self { ticket:view.ticket, query:view.query_generation, selection:view.selection_revision,
            count:view.selected, root:view.root_file.as_ref().map(|file|file.id),
            primary:view.primary.as_ref().map(|(row,entry)|(*row,entry.file.id)) }
    }
    pub fn matches(&self, view: &ViewSummary) -> bool { *self == Self::from_view(view) }
}
pub(super) fn same_selection(captured: Binding, current: Binding) -> bool {
    let mut comparable = current;
    comparable.revision = captured.revision;
    captured == comparable && current.revision >= captured.revision
}

pub(super) fn capture_projection_changed(error: &str) -> bool {
    matches!(error,
        "captured source session/revision changed; no partial operation"
        | "捕获的目录/视图已变化，未执行操作"
        | "目录导航或排序已变化，未执行操作"
        | "captured search session/revision expired; no mutation"
        | "Captured search session/revision expired; no mutation"
        | "搜索快照已过期；执行前需重新捕获"
        | "请求已过期或结果正在更新；当前结果保持不变")
}

pub(super) fn can_use_capture(selected:usize,captured:usize,pending:bool,same_identity:bool)->bool {
    selected>0 && selected==captured && !pending && same_identity
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_forward_display_revisions_may_share_a_capture() {
        let before=Binding {owner:1,ticket:Ticket {session:2,lane:fm_contracts::Lane::Directory,generation:3},
            revision:10,query_generation:4,selection_epoch:5,menu_generation:6};
        let mut after=before;after.revision+=1;
        assert!(same_selection(before,after));
        after.revision=9;assert!(!same_selection(before,after));
        for field in 0..7 {
            let mut after=before;after.revision+=1;
            match field {0=>after.owner+=1,1=>after.ticket.session+=1,2=>after.ticket.generation+=1,
                3=>after.query_generation+=1,4=>after.selection_epoch+=1,5=>after.ticket.lane=fm_contracts::Lane::Query,
                _=>after.menu_generation+=1}
            assert!(!same_selection(before,after));
        }
    }
    #[test]
    fn native_and_compact_search_revisions_can_retry_without_granting_authority() {
        assert!(capture_projection_changed("captured search session/revision expired; no mutation"));
        assert!(capture_projection_changed("Captured search session/revision expired; no mutation"));
        assert!(capture_projection_changed("搜索快照已过期；执行前需重新捕获"));
        assert!(capture_projection_changed("捕获的目录/视图已变化，未执行操作"));
        assert!(capture_projection_changed("目录导航或排序已变化，未执行操作"));
        assert!(!capture_projection_changed("captured search selection changed; no mutation"));
        assert!(!capture_projection_changed("captured source selection changed; no partial operation"));
        assert!(!capture_projection_changed("Access denied"));
    }

    #[test]
    fn background_loading_needs_a_completed_capture_of_this_exact_selection() {
        assert!(can_use_capture(2,2,false,true));
        assert!(!can_use_capture(0,0,false,true));
        assert!(!can_use_capture(2,1,false,true));
        assert!(!can_use_capture(2,2,true,true));
        // Equal counts never prove that a reply belongs to the current selection.
        assert!(!can_use_capture(2,2,false,false));
    }
}

/// Supplemental preview/reveal shares the same actor capture guard.
pub(super) fn single_target_ready(selected:usize,captured:usize,pending:bool,unavailable:bool,same_selection:bool,same_file:bool)->bool {
 selected==1 && captured==1 && !pending && !unavailable && same_selection && same_file
}
#[cfg(test)]mod target_tests {
 use super::*;
 #[test]fn supplemental_action_requires_exact_single_captured_target(){
  assert!(single_target_ready(1,1,false,false,true,true));
  assert!(!single_target_ready(2,1,false,false,true,true));assert!(!single_target_ready(1,0,false,false,true,true));
  assert!(!single_target_ready(1,1,true,false,true,true));assert!(!single_target_ready(1,1,false,true,true,true));
  assert!(!single_target_ready(1,1,false,false,false,true));assert!(!single_target_ready(1,1,false,false,true,false));
 }
}

/// Paused-read authorization consumes a previously completed authoritative capture.
/// Never resolve new metadata from inside the mutation's reader pause.
pub(super) fn external_ready(verified:Option<Binding>,current:Binding,selection_matches:bool,selected:usize,captured:usize,pending:bool,unavailable:bool)->bool{
 verified.is_some_and(|v|same_selection(v,current))&&selection_matches&&selected>0&&selected==captured&&!pending&&!unavailable
}
#[cfg(test)]mod external_ready_tests {
 use super::*;
 fn binding()->Binding{Binding{owner:1,ticket:Ticket{session:2,lane:fm_contracts::Lane::Directory,generation:3},revision:4,query_generation:5,selection_epoch:6,menu_generation:7}}
 #[test]fn paused_publication_may_advance_revision_but_not_identity(){let b=binding();let mut c=b;c.revision+=1;assert!(external_ready(Some(b),c,true,1,1,false,false));c.selection_epoch+=1;assert!(!external_ready(Some(b),c,true,1,1,false,false));}
 #[test]fn absent_capture_or_changed_selection_never_authorizes(){let b=binding();assert!(!external_ready(None,b,true,1,1,false,false));assert!(!external_ready(Some(b),b,false,1,1,false,false));assert!(!external_ready(Some(b),b,true,0,0,false,false));assert!(!external_ready(Some(b),b,true,2,1,false,false));assert!(!external_ready(Some(b),b,true,1,1,true,false));assert!(!external_ready(Some(b),b,true,1,1,false,true));}
}
