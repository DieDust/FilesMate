//! A queued actor summary must not take ownership from a newer local scroll.
pub fn restore_actor_anchor<T: Copy + PartialEq>(
    previous: Option<(T, u64, u64, usize)>,
    next: (T, u64, u64),
    live_top: usize,
    saved_restore: bool,
    user_controlled: bool,
) -> bool {
    if user_controlled { return false; }
    if saved_restore { return true; }
    let Some((ticket, revision, query, actor_top)) = previous else { return true; };
    if ticket != next.0 || query != next.2 { return true; }
    // Selection/progress summaries do not change placement. Keyboard navigation
    // already reveals its target through the local scroll handle.
    revision != next.1 && live_top == actor_top
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_selection_and_progress_summaries_preserve_live_scroll() {
        let previous=Some((7u64, 5, 0, 128));
        for live_top in [128, 129, 1024, 45000, 59999] {
            assert!(!restore_actor_anchor(previous,(7,5,0),live_top,false,false));
        }
    }
    #[test]
    fn a_structural_projection_restores_only_while_the_actor_still_owns_the_anchor() {
        let previous=Some((7u64, 5, 0, 128));
        assert!(restore_actor_anchor(previous,(7,6,0),128,false,false));
        assert!(!restore_actor_anchor(previous,(7,6,0),45000,false,false));
        assert!(!restore_actor_anchor(previous,(7,6,0),0,false,false));
    }
    #[test]
    fn navigation_queries_and_acknowledged_memory_restore_keep_their_explicit_anchor() {
        let previous=Some((7u64, 5, 0, 128));
        assert!(restore_actor_anchor(previous,(8,1,0),45000,false,false));
        assert!(restore_actor_anchor(previous,(7,6,1),45000,false,false));
        assert!(restore_actor_anchor(previous,(7,5,0),45000,true,false));
        assert!(restore_actor_anchor(None,(7u64,5,0),45000,false,false));
    }
    #[test]
    fn active_user_control_blocks_even_a_saved_restore_or_matching_actor_top() {
        let previous=Some((7u64, 5, 0, 128));
        assert!(!restore_actor_anchor(previous,(7,6,0),128,false,true));
        assert!(!restore_actor_anchor(previous,(7,6,0),128,true,true));
        assert!(!restore_actor_anchor(None,(7u64,6,0),0,true,true));
        assert!(restore_actor_anchor(previous,(8,1,0),0,true,false));
    }
}
