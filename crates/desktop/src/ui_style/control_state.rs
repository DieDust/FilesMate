//! Shared state math only; the GPUI adapters retain events, focus handles and layout.
pub const CONTROL_HOVER_ALPHA: f32 = 0.055;
pub const CHOICE_IDLE_HOVER_ALPHA: f32 = 0.07;
pub const FOCUS_WIDTH: f32 = 2.;
pub const FOCUS_GAP: f32 = 2.;
pub const CHOICE_BORDER: f32 = 1.;
const SELECTED_LIGHT_ALPHA: f32 = 0.12;
const SELECTED_DARK_ALPHA: f32 = 0.24;
const SELECTED_HOVER_GAIN: f32 = 1.25;

pub fn selected_alpha(light: bool, background_alpha: f32) -> f32 {
    (if light { SELECTED_LIGHT_ALPHA } else { SELECTED_DARK_ALPHA })
        * background_alpha.clamp(0., 1.)
}
pub fn hovered_selected_alpha(selected_alpha: f32) -> f32 {
    (selected_alpha * SELECTED_HOVER_GAIN).clamp(0., 1.)
}
/// Derive the foreground overlay from the final target, avoiding double tint in a group.
pub fn overlay_alpha(base: f32, target: f32) -> f32 {
    if base >= 1. { 0. } else { ((target - base) / (1. - base)).clamp(0., 1.) }
}
/// Inset paint only. The original layout and hitbox keep exactly the same bounds.
pub fn focus_rect(bounds: [f32; 4]) -> Option<[f32; 4]> {
    let inset = CHOICE_BORDER + FOCUS_GAP;
    if bounds.iter().any(|v| !v.is_finite())
        || bounds[2] <= inset * 2. + FOCUS_WIDTH * 2.
        || bounds[3] <= inset * 2. + FOCUS_WIDTH * 2. {
        return None;
    }
    Some([bounds[0] + inset, bounds[1] + inset,
          bounds[2] - inset * 2., bounds[3] - inset * 2.])
}

/// Compact sidebar controls have no choice-card selection border. Keep the ring
/// around the entire row, leaving enough interior space for its 18-DIP icon.
pub fn sidebar_focus_rect(bounds:[f32;4])->Option<[f32;4]> {
    if bounds.iter().any(|value|!value.is_finite()) || bounds[2]<=4. || bounds[3]<=4. {return None;}
    Some([bounds[0]+1.,bounds[1]+1.,bounds[2]-2.,bounds[3]-2.])
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grouped_hover_matches_single_card_after_composition_in_all_backgrounds() {
        for light in [true, false] {
            for opacity in [0., 0.01, 0.73, 1.] {
                let base = selected_alpha(light, opacity);
                let target = hovered_selected_alpha(base);
                let top = overlay_alpha(base, target);
                let composed = base + top * (1. - base);
                assert!((composed - target).abs() < 0.000001);
                assert!(target >= base && top >= 0. && top <= 1.);
            }
        }
    }
    #[test]
    fn existing_single_card_strength_is_preserved() {
        assert!((selected_alpha(true, 1.) - 0.12).abs() < 0.000001);
        assert!((hovered_selected_alpha(selected_alpha(true, 1.)) - 0.15).abs() < 0.000001);
        assert!((selected_alpha(false, 1.) - 0.24).abs() < 0.000001);
        assert!((hovered_selected_alpha(selected_alpha(false, 1.)) - 0.30).abs() < 0.000001);
    }
    #[test]
    fn saturated_or_missing_background_never_creates_nonfinite_overlays() {
        assert_eq!(overlay_alpha(1., 1.), 0.);
        assert_eq!(overlay_alpha(0., 0.), 0.);
        assert_eq!(overlay_alpha(0.4, 0.2), 0.);
    }
    #[test]
    fn focus_paint_stays_inside_original_bounds_with_a_separate_selection_edge() {
        let original = [10., 20., 80., 32.];
        let focus = focus_rect(original).unwrap();
        assert_eq!(focus, [13., 23., 74., 26.]);
        assert_eq!(focus[0] - original[0] - CHOICE_BORDER, FOCUS_GAP);
        assert!(focus[0] + focus[2] < original[0] + original[2]);
        assert_eq!(original, [10., 20., 80., 32.]);
    }
    #[test]
    fn sidebar_focus_encloses_icon_and_text_in_the_complete_control_row() {
        let focus=sidebar_focus_rect([10.,20.,140.,24.]).unwrap();
        assert_eq!(focus,[11.,21.,138.,22.]);
        // 1.5 DIP stroke leaves the centered 18-DIP icon fully inside the ring.
        assert!(focus[1]+1.5<=23. && focus[1]+focus[3]-1.5>=41.);
        for bounds in [[0.,0.,140.,0.],[0.,0.,f32::NAN,24.]] {assert!(sidebar_focus_rect(bounds).is_none());}
    }
    #[test]
    fn tiny_clipped_or_invalid_controls_skip_focus_paint() {
        for bounds in [[0.,0.,0.,32.], [0.,0.,6.,32.], [0.,0.,32.,6.],
                       [0.,0.,f32::NAN,32.], [f32::INFINITY,0.,32.,32.]] {
            assert!(focus_rect(bounds).is_none());
        }
    }
}

/// The marker fits the preview group's 2 DIP padding below its member bounds.
/// It is spatially separate from the selected capsule and never changes layout.
pub fn segment_focus_rect([x,y,w,h]:[f32;4])->Option<[f32;4]> {
    if [x,y,w,h].iter().any(|v|!v.is_finite()) || w<=0. || h<=0. {return None;}
    let inset=(w*0.2).min(8.);
    Some([x+inset,y+h+0.25,w-inset*2.,1.5])
}
#[cfg(test)] mod segment_focus_tests {
    use super::*;
    #[test] fn marker_is_below_selection_inside_group_inset_and_not_a_second_outline() {
        for (width,height) in [(48.,24.),(70.,24.),(100.,32.)] {
            let r=segment_focus_rect([20.,30.,width,height]).unwrap();
            assert!(r[0]>20. && r[0]+r[2]<20.+width);
            assert!(r[1]>30.+height && r[1]+r[3]<30.+height+2.);
            assert_eq!(r[3],1.5);
        }
    }
    #[test] fn nonfinite_or_empty_bounds_do_not_paint_focus() {
        for r in [[0.,0.,0.,24.],[0.,0.,48.,0.],[f32::NAN,0.,48.,24.],[0.,f32::INFINITY,48.,24.]] {
            assert!(segment_focus_rect(r).is_none());
        }
    }
}

/// Hover strengthens an already-selected row instead of averaging it with a
/// lighter idle-hover surface (which erased selection contrast in custom skins).
/// Keep 94% of the user's selection color; text ink supplies theme-aware contrast.
pub fn selected_hover_rgb(text:u32, selected:u32)->u32 {
 let mut color=0;
 for shift in [0,8,16] {
  let ink=(text>>shift)&255;let base=(selected>>shift)&255;
  color|=((ink*6+base*94+50)/100)<<shift;
 }
 color
}
#[cfg(test)]mod selected_hover_tests {
 use super::selected_hover_rgb;
 #[test]fn light_selected_hover_strengthens_instead_of_washing_out(){
  let base=0xe1f3ed;let hot=selected_hover_rgb(0x182333,base);
  for shift in [0,8,16]{assert!(((hot>>shift)&255)<((base>>shift)&255));}
 }
 #[test]fn dark_selected_hover_remains_visible_and_preserves_selection(){
  let base=0x304b40;let hot=selected_hover_rgb(0xf0f2f4,base);
  for shift in [0,8,16]{let a=(hot>>shift)&255;let b=(base>>shift)&255;assert!(a>b);assert!(a-b<=16);}
 }
 #[test]fn identical_ink_does_not_change_or_overflow_channels(){
  for color in [0x000000,0xffffff,0x123456,0xfedcba]{assert_eq!(selected_hover_rgb(color,color),color);}
 }
}
