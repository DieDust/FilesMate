//! Pure policy: reference persistence may repaint, never change flow geometry.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(crate) enum SaveState { Idle, Pending, Failed }
pub(crate) fn save_state(target:Option<u64>,saved:u64,failure:Option<u64>)->SaveState {
    let Some(target)=target else{return SaveState::Idle};
    if saved>=target {return SaveState::Idle;}
    if failure.is_some_and(|revision|revision>saved) {SaveState::Failed} else {SaveState::Pending}
}
pub(crate) fn sidebar_reorder(sidebar:bool,before:&[u64],after:&[u64])->bool {
    if !sidebar || before==after || before.len()!=after.len(){return false;}
    let mut a=before.to_vec();let mut b=after.to_vec();a.sort_unstable();b.sort_unstable();
    a==b && a.windows(2).all(|pair|pair[0]!=pair[1])
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn acknowledgement_clears_pending_and_old_failure(){
        assert_eq!(save_state(Some(4),3,None),SaveState::Pending);
        assert_eq!(save_state(Some(4),4,Some(4)),SaveState::Idle);
    }
    #[test] fn genuine_failure_remains_until_ack(){
        assert_eq!(save_state(Some(4),3,Some(4)),SaveState::Failed);
        assert_eq!(save_state(Some(5),3,Some(4)),SaveState::Failed);
    }
    #[test] fn absent_reference_edit_and_stale_failure_do_not_warn(){
        assert_eq!(save_state(None,0,Some(4)),SaveState::Idle);
        assert_eq!(save_state(Some(5),4,Some(4)),SaveState::Pending);
    }
    #[test] fn only_real_sidebar_permutation_animates(){
        assert!(sidebar_reorder(true,&[1,2],&[2,1]));
        assert!(!sidebar_reorder(false,&[1,2],&[2,1]));
        assert!(!sidebar_reorder(true,&[1,2],&[1,2]));
        assert!(!sidebar_reorder(true,&[1],&[1,2]));
        assert!(!sidebar_reorder(true,&[1,2],&[2]));
        assert!(!sidebar_reorder(true,&[1,2],&[2,3]));
        assert!(!sidebar_reorder(true,&[1,1,2],&[1,2,1]));
    }
}

/// Separate stable text nodes for the two simultaneously visible save badges.
/// No action route: announcing a failed write must never retry a mutation.
pub(crate) fn status_node(surface:&str)->u64 {
    match surface {
        "pin-save-status"=>68715,
        "bookmark-save-status"=>68716,
        "bookmark-management-save"=>74202,
        _=>panic!("unknown reference save surface"),
    }
}
#[cfg(test)] mod status_node_tests {
    use super::*;
    #[test] fn both_save_badges_have_distinct_stable_nodes() {
        assert_eq!(status_node("pin-save-status"),68715);
        assert_eq!(status_node("bookmark-save-status"),68716);
        assert_ne!(status_node("pin-save-status"),status_node("bookmark-save-status"));
        assert_eq!(status_node("bookmark-management-save"),74202);
    }
}

/// Rendering may outlive the original local edit and observe shared preferences.
/// Never reapply a previous reorder offset to another committed membership/order.
pub(crate) fn sidebar_motion_matches(before:&[u64],expected:&[u64],current:&[u64])->bool {
    expected==current && sidebar_reorder(true,before,expected)
}
#[cfg(test)] mod motion_binding_tests {
 use super::*;
 #[test] fn original_committed_order_accepts_repaint_without_restart() {
  for _ in 0..100 {assert!(sidebar_motion_matches(&[1,2,3],&[2,1,3],&[2,1,3]));}
 }
 #[test] fn menu_add_remove_or_replace_during_motion_rejects_old_offset() {
  for order in [vec![2,1,3,4],vec![2,3],vec![2,1,4]] {assert!(!sidebar_motion_matches(&[1,2,3],&[2,1,3],&order));}
 }
 #[test] fn shared_window_reorder_or_return_to_original_is_not_previous_commit() {
  for order in [vec![3,2,1],vec![1,2,3]] {assert!(!sidebar_motion_matches(&[1,2,3],&[2,1,3],&order));}
 }
 #[test] fn unrelated_bookmark_save_with_same_sidebar_keeps_motion() {
  assert!(sidebar_motion_matches(&[1,2],&[2,1],&[2,1]));
 }
 #[test] fn no_op_or_invalid_duplicate_order_never_animates() {
  assert!(!sidebar_motion_matches(&[1,2],&[1,2],&[1,2]));
  assert!(!sidebar_motion_matches(&[1,1,2],&[1,2,1],&[1,2,1]));
 }
}

pub(crate) fn sidebar_motion_expiry_matches(current:Option<u64>,expiring:u64)->bool {
    current==Some(expiring)
}
#[cfg(test)] mod motion_expiry_tests {
 use super::*;
 #[test] fn normal_expiry_clears_only_original_motion() {
  assert!(sidebar_motion_expiry_matches(Some(7),7));
  assert!(!sidebar_motion_expiry_matches(None,7));
  assert!(!sidebar_motion_expiry_matches(Some(8),7));
 }
}
