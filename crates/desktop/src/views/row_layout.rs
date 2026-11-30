//! Shared row presentation measurements; no input routing or selection state.
pub fn name_slots(first: bool, outer_left: f32, name_inset: f32, arrow_width: f32, gap: f32) -> (f32,f32) {
    let arrow = if first { gap * 0.5 - outer_left } else { 0. };
    let content = (3. + name_inset + if first { 0. } else { arrow_width })
        .max(arrow + arrow_width + gap * 0.25);
    (arrow,content)
}

const DISCLOSURE_WIDTH: f32 = 24.;

/// Borrow available gutter space for the disclosure target while reserving the item icon's pixels.
pub(in crate::views) fn disclosure_span(arrow_left: f32, gutter_left: f32, icon_left: f32) -> (f32, f32) {
    if icon_left <= arrow_left { return (arrow_left, 0.); }
    let right = (arrow_left + DISCLOSURE_WIDTH).min(icon_left);
    let left = (right - DISCLOSURE_WIDTH).max(gutter_left);
    (left, (right - left).max(0.))
}

pub fn visible_span(left: f32, right: f32, clip_left: f32, clip_right: f32, inset: f32) -> (f32,f32) {
    visible_span_edges(left,right,clip_left,clip_right,inset,inset)
}
pub fn visible_span_edges(left: f32, right: f32, clip_left: f32, clip_right: f32, left_inset: f32, right_inset: f32) -> (f32,f32) {
    let start = left.max(clip_left) + left_inset;
    let end = right.min(clip_right) - right_inset;
    (start,(end-start).max(0.))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arrow_has_its_own_slot_in_first_and_reordered_columns() {
        for first in [false,true] { for gap in [1.,8.,16.,32.] {
            let (arrow,content)=name_slots(first,gap*1.5,gap*1.375,16.,gap);
            assert!(content >= arrow+16.+gap*0.25);
        }}
    }
    #[test]
    fn disclosure_expands_into_gutter_without_covering_adjacent_cells_or_icons() {
        assert_eq!(disclosure_span(-8., -12., 10.), (-12., 22.));
        assert_eq!(disclosure_span(6., -12., 24.), (0., 24.));
        assert_eq!(disclosure_span(0., 0., 26.), (0., 24.));
        assert_eq!(disclosure_span(0., 0., 9.), (0., 9.));
        assert_eq!(disclosure_span(160., 0., 140.), (160., 0.));
    }
    #[test]
    fn both_caps_follow_viewport_during_horizontal_scroll() {
        assert_eq!(visible_span(-100.,900.,0.,400.,6.),(6.,388.));
        assert_eq!(visible_span(0.,400.,0.,400.,6.),(6.,388.));
        assert_eq!(visible_span(0.,8.,0.,400.,6.),(6.,0.));
    }
    #[test]
    fn details_fill_starts_with_the_header_and_preserves_both_table_insets() {
        for gap in [1.,8.,16.,32.] {
            let left=gap*1.5;
            let right=gap*2.;
            for origin in [0.,320.] {
                let (start,width)=visible_span_edges(origin,origin+900.,origin,origin+400.,left,right);
                assert_eq!(start,origin+left);
                assert_eq!(start+width,origin+400.-right);
                assert_eq!(visible_span_edges(origin-100.,origin+900.,origin,origin+400.,left,right),(start,width));
            }
        }
        assert_eq!(visible_span_edges(0.,8.,0.,400.,12.,16.),(12.,0.));
    }
}
