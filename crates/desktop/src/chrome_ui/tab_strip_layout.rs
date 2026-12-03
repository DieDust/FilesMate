//! Logical-pixel allocation only; live tab/runtime resource limits are unchanged.
pub(super) const ACTIVE_TAB_FOOT: f32 = 8.;
pub const CAPTION_DRAG_WIDTH: f32 = 48.;
const LEADING_WIDTH: f32 = 40.5;
const MIN_TAB_WIDTH: f32 = 96.;
const MAX_TAB_WIDTH: f32 = 192.;
#[derive(Clone, Copy, Debug)]
pub struct TabStripPlan { pub tab_width: f32, pub scroll_width: f32 }
impl TabStripPlan {
    pub fn grouped_width(self, tabs: usize, groups: usize, panes: usize) -> f32 {
        if panes < 2 { return self.tab_width; }
        let spare = (self.scroll_width - tabs as f32 * self.tab_width).max(0.);
        let ideal = 64. + 62. * panes as f32;
        (self.tab_width + spare / groups.max(1) as f32).min(ideal.max(self.tab_width))
    }
}
fn nonnegative(v: f32) -> f32 { if v.is_finite() { v.max(0.) } else { 0. } }
pub fn adaptive_tab_plan(width: f32, count: usize, controls: f32, add: f32) -> TabStripPlan {
    let scroll_width = (nonnegative(width) - LEADING_WIDTH - nonnegative(controls)
        - CAPTION_DRAG_WIDTH - nonnegative(add) - ACTIVE_TAB_FOOT).max(0.);
    let tab_width = if count == 0 { MAX_TAB_WIDTH } else {
        (scroll_width / count as f32).clamp(MIN_TAB_WIDTH, MAX_TAB_WIDTH)
    };
    TabStripPlan { tab_width, scroll_width }
}
pub fn adaptive_tab_input_width(face_width: f32, active: bool) -> f32 {
    face_width + if active { 0. } else { 6.75 }
}
#[cfg(test)] mod tests {
 use super::*;
 #[test] fn one_tab_does_not_expand_to_window_width() { assert_eq!(adaptive_tab_plan(1920.,1,108.,34.).tab_width,192.); }
 #[test] fn eight_compress_before_scroll() { let p=adaptive_tab_plan(1120.,8,108.,34.); assert!(p.tab_width<192. && p.tab_width>96.); assert!((8.*p.tab_width-p.scroll_width).abs()<0.01); }
 #[test] fn minimum_is_readable_then_scrolls() { let p=adaptive_tab_plan(640.,8,108.,34.); assert_eq!(p.tab_width,96.); assert!(8.*p.tab_width>p.scroll_width); }
 #[test] fn many_tabs_never_eat_caption_or_controls() { for n in [8,16,32,64] {let p=adaptive_tab_plan(640.,n,108.,34.);assert_eq!(p.scroll_width,401.5);assert!(n as f32*p.tab_width>p.scroll_width);} }
 #[test] fn threshold_is_exact() { let width=40.5+108.+48.+34.+ACTIVE_TAB_FOOT+8.*96.;let fit=adaptive_tab_plan(width,8,108.,34.);let clipped=adaptive_tab_plan(width-1.,8,108.,34.);assert_eq!(8.*fit.tab_width,fit.scroll_width);assert!(8.*clipped.tab_width>clipped.scroll_width); }
 #[test] fn inactive_compensation_preserves_equal_faces_and_preview() { for width in [96.,120.,170.] { assert_eq!(adaptive_tab_input_width(width,false)-6.75,adaptive_tab_input_width(width,true)); } }
 #[test] fn embedded_controls_not_double_reserved() { assert_eq!(adaptive_tab_plan(1120.,8,0.,34.).scroll_width-adaptive_tab_plan(1120.,8,108.,34.).scroll_width,108.); }
 #[test] fn tiny_invalid_and_zero_count_stay_finite() { for w in [0.,100.,f32::NAN,f32::INFINITY] {for n in [0,1,64] {let p=adaptive_tab_plan(w,n,108.,34.);assert!(p.tab_width.is_finite()&&p.scroll_width>=0.);}} }
}

/// One-shot deferred callbacks may act only on their original layout generation.
pub fn tab_reveal_is_current(current: Option<(u64, usize, usize, u32)>,
    expected: (u64, usize, usize, u32), current_epoch: u64, expected_epoch: u64,
    actual_window_width_bits: u32, expected_window_width_bits: u32) -> bool {
    current == Some(expected) && current_epoch == expected_epoch
        && actual_window_width_bits == expected_window_width_bits
}
#[cfg(test)]
mod reveal_tests {
    use super::*;
    #[test] fn same_layout_without_wheel_can_reveal() {
        let k=(7,2,8,900f32.to_bits()); assert!(tab_reveal_is_current(Some(k),k,5,5,1200,1200));
    }
    #[test] fn manual_scroll_cancels_pending_reveal() {
        let k=(7,2,8,900f32.to_bits()); assert!(!tab_reveal_is_current(Some(k),k,6,5,1200,1200));
    }
    #[test] fn stale_resize_tab_or_count_never_reveals() {
        let k=(7,2,8,900f32.to_bits());
        for newer in [(7,2,8,1200f32.to_bits()),(8,2,8,k.3),(7,3,8,k.3),(7,2,7,k.3)] {
            assert!(!tab_reveal_is_current(Some(newer),k,5,5,1200,1200));
        }
        assert!(!tab_reveal_is_current(None,k,5,5,1200,1200));
    }
}

#[cfg(test)]
mod live_viewport_tests {
    use super::*;
    #[test] fn resize_before_render_rejects_stale_cached_key() {
        let k=(7,2,8,900f32.to_bits());
        assert!(!tab_reveal_is_current(Some(k),k,5,5,800f32.to_bits(),1200f32.to_bits()));
    }
    #[test] fn same_viewport_with_wheel_still_rejects() {
        let k=(7,2,8,900f32.to_bits());
        assert!(!tab_reveal_is_current(Some(k),k,6,5,1200f32.to_bits(),1200f32.to_bits()));
    }
}

#[cfg(test)] mod comfort_tests {
 use super::*;
 #[test] fn wider_preference_keeps_unbounded_count_and_caption_reserve() {
  for count in [1,7,8,16,64,256,1024] {let p=adaptive_tab_plan(1120.,count,108.,34.);assert!((96. ..=192.).contains(&p.tab_width));assert_eq!(p.scroll_width,889.5-ACTIVE_TAB_FOOT);}
 }
 #[test] fn crowded_minimum_still_fits_icons_close_and_label() {
  // Logical DIP slots: L/R padding, 18 icon,24 close,two6 gaps,at least20 text.
  assert!(MIN_TAB_WIDTH >= 12.+8.+18.+24.+12.+20.);
 }
 #[test] fn grouped_tabs_use_spare_width_without_crowding_other_tabs() {
  let roomy=adaptive_tab_plan(1120.,2,108.,34.);
  assert_eq!(roomy.grouped_width(2,1,4),312.);
  assert_eq!(roomy.grouped_width(2,1,1),roomy.tab_width);
  let crowded=adaptive_tab_plan(640.,8,108.,34.);
  assert_eq!(crowded.grouped_width(8,2,4),crowded.tab_width);
 }
}

#[cfg(test)] mod dpi_budget_tests {
 use super::*;
 #[test] fn logical_1024_and_narrow_windows_keep_reserved_budget_for_1024_tabs() {
  for width in [320.,640.,1024.,1120.,1920.] {for count in [1,7,8,16,64,1024] {
   let p=adaptive_tab_plan(width,count,108.,34.);
   assert!((p.scroll_width+40.5+108.+48.+34.+ACTIVE_TAB_FOOT-width).abs()<0.01);
   assert!(p.tab_width>=96. && p.tab_width<=192.);
   if count as f32*96.>p.scroll_width {assert_eq!(p.tab_width,96.);}
  }}
 }
 #[test] fn physical_scaling_does_not_apply_dpi_twice_to_logical_budget() {
  // Same physical window gets fewer logical DIPs at higher scale. GPUI owns scale.
  for scale in [1.,1.25,1.5,2.] {for physical_width in [1024.,1920.] {
   let logical=physical_width/scale;let p=adaptive_tab_plan(logical,8,108.,34.);
   let physical_used=(p.scroll_width+40.5+108.+48.+34.+ACTIVE_TAB_FOOT)*scale;
   assert!((physical_used-physical_width).abs()<0.01);
   assert!(p.tab_width.is_finite());
  }}
 }
}
