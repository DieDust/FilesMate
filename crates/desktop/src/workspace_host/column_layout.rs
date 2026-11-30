//! Shared arithmetic for direct header/sidebar resizing and column reordering.
pub fn resized(origin: f32, initial: f32, pointer: f32, minimum: f32, maximum: f32) -> f32 {
    if !pointer.is_finite() || !origin.is_finite() {
        return initial;
    }
    (initial + pointer - origin).clamp(minimum, maximum.max(minimum))
}
/// Stable displayed widths from pointer down survive the switch from auto-fit
/// to a saved layout. Only the left column of the grabbed separator changes.
pub fn with_target_width<T:Copy+Eq>(initial:&[(T,f32)],target:T,width:f32)->Vec<(T,f32)> {
    initial.iter().map(|&(column,old)|(column,if column==target {width}else{old})).collect()
}
pub fn reordered<T: Copy + Eq>(columns: &[T], source: T, target: T) -> Option<Vec<T>> {
    if source == target || !columns.contains(&source) || !columns.contains(&target) {
        return None;
    }
    let mut next = columns.to_vec();
    let from = next.iter().position(|v| *v == source)?;
    let to = next.iter().position(|v| *v == target)?;
    let moved = next.remove(from);
    next.insert(to, moved);
    Some(next)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_moves_keep_every_column_in_both_directions() {
        assert_eq!(reordered(&[1, 2, 3, 4], 1, 3), Some(vec![2, 3, 1, 4]));
        assert_eq!(reordered(&[1, 2, 3, 4], 4, 2), Some(vec![1, 4, 2, 3]));
        assert_eq!(reordered(&[1, 2], 9, 1), None);
        assert_eq!(reordered(&[1, 2], 1, 1), None);
    }
    #[test]
    fn both_metadata_dividers_follow_drag_without_reallocating_name() {
        let original=[("name",380.),("type",78.),("size",72.),("date",140.)];
        for selected in [1usize,2] {for delta in [-7.,23.] {
            let column=original[selected].0;
            let edge: f32=original[..=selected].iter().map(|(_,w)|*w).sum();
            let start=edge-3.;
            let new_width=resized(start,original[selected].1,start+delta,64.,1200.);
            let changed=with_target_width(&original,column,new_width);
            assert_eq!(changed[..selected],original[..selected]);
            assert_eq!(changed[selected+1..],original[selected+1..]);
            assert_eq!(changed[..=selected].iter().map(|(_,w)|*w).sum::<f32>(),edge+delta);
        }}
    }
    #[test]
    fn resizing_uses_pointer_delta_and_never_invalidates_bounds() {
        assert_eq!(resized(600., 240., 620., 96., 1200.), 260.);
        assert_eq!(resized(600., 240., 0., 96., 1200.), 96.);
        assert_eq!(resized(600., 240., 9000., 96., 1200.), 1200.);
        assert_eq!(resized(600., 240., f32::NAN, 96., 1200.), 240.);
        assert_eq!(resized(0., 200., 200., 52., 30.), 52.);
    }
}
