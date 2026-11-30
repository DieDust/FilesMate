//! Pure gesture decisions shared by the UI and the focused state checks.
pub(crate) fn preview(base: bool, hit: bool, mode: u8) -> bool {
    match mode { 1 => base || hit, 2 => base ^ hit, _ => hit }
}

/// A slot is in the original order with the source removed, so both directions agree.
pub(crate) fn insert<T: Copy + Eq>(order: &[T], source: T, slot: usize) -> Option<Vec<T>> {
    if order.iter().filter(|v| **v == source).count() != 1 { return None; }
    let mut next = order.iter().copied().filter(|v| *v != source).collect::<Vec<_>>();
    if slot > next.len() { return None; }
    next.insert(slot, source);
    Some(next)
}

pub(crate) fn detach_release(handled: bool, canceled: bool, distance: f32, other_app_window: bool) -> bool {
    !handled && !canceled && distance >= 24. && !other_app_window
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn preview_uses_the_starting_selection_without_toggle_accumulation() {
        for base in [false,true] { for hit in [false,true] {
            assert_eq!(preview(base,hit,0),hit);
            assert_eq!(preview(base,hit,1),base||hit);
            assert_eq!(preview(base,hit,2),base^hit);
            assert_eq!(preview(base,false,2),base); // dragging back out and cancellation
        }}
    }
    #[test] fn insertion_is_a_permutation_in_both_directions_and_at_edges() {
        let original=[0,1,2,3,4];
        for source in original { for slot in 0..5 {
            let result=insert(&original,source,slot).unwrap();
            assert_eq!(result[slot],source);
            let mut sorted=result.clone();sorted.sort();assert_eq!(sorted,original);
            assert_eq!(result.iter().filter(|v|**v!=source).copied().collect::<Vec<_>>(),original.iter().filter(|v|**v!=source).copied().collect::<Vec<_>>());
        }}
        assert_eq!(insert(&original,0,4).unwrap(),vec![1,2,3,4,0]);
        assert_eq!(insert(&original,4,0).unwrap(),vec![4,0,1,2,3]);
        assert!(insert(&[0,0,1],0,0).is_none());
        assert!(insert(&original,9,0).is_none());
        assert!(insert(&original,1,5).is_none());
    }
    #[test] fn handled_canceled_near_strip_and_other_window_releases_never_detach() {
        assert!(detach_release(false,false,25.,false));
        assert!(!detach_release(true,false,100.,false));
        assert!(!detach_release(false,true,100.,false));
        assert!(!detach_release(false,false,23.,false));
        assert!(!detach_release(false,false,100.,true));
    }
}
