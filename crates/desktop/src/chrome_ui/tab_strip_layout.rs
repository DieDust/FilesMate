//! Logical-pixel allocation only; live tab/runtime resource limits are unchanged.
pub(super) const ACTIVE_TAB_FOOT: f32 = 8.;
pub const CAPTION_DRAG_WIDTH: f32 = 48.;
const LEADING_WIDTH: f32 = 40.5;
const MIN_TAB_WIDTH: f32 = 76.;
const SHORT_TAB_WIDTH: f32 = 108.;
#[derive(Clone, Copy, Debug)]
pub struct TabStripPlan { pub scroll_width: f32 }
impl TabStripPlan {
    /// Give each title its measured width while it fits. With overflow, short
    /// titles keep their space and longer titles share the available width.
    #[cfg(test)]
    pub fn fit(self, captions: impl IntoIterator<Item = (f32, usize)>) -> Vec<f32> {
        self.fit_with_priority(captions, None)
    }

    pub fn fit_with_priority(self, captions: impl IntoIterator<Item = (f32, usize)>, priority: Option<usize>) -> Vec<f32> {
        let viewport = self.scroll_width.max(MIN_TAB_WIDTH);
        let mut priority_panes = 0;
        let mut widths: Vec<_> = captions.into_iter().enumerate().map(|(index, (natural, panes))| {
            let preferred = nonnegative(natural).clamp(MIN_TAB_WIDTH, viewport);
            let compact = if priority == Some(index) {
                priority_panes = panes;
                preferred
            } else if panes > 1 {
                64. + 26. * panes as f32
            } else {
                SHORT_TAB_WIDTH
            };
            (preferred.min(compact), preferred)
        }).collect();
        // Keep neighboring tabs reachable when a group contains several long
        // names. With a very crowded strip, scroll before losing short names.
        if let Some(index) = priority.filter(|_| priority_panes > 1) {
            let other_width = widths.iter().enumerate().filter(|(i, _)| *i != index)
                .map(|(_, (compact, _))| *compact).sum::<f32>();
            let readable = (100. * priority_panes as f32).max(280.);
            let room = (viewport - other_width).max(readable);
            widths[index].0 = widths[index].0.min(room);
        }
        fit_tab_widths(widths, self.scroll_width)
    }
}

/// Spend spare width on longer titles. If all compact tabs exceed the viewport,
/// the strip scrolls with those widths.
pub(crate) fn fit_tab_widths(
    widths: impl IntoIterator<Item = (f32, f32)>,
    available: f32,
) -> Vec<f32> {
    let widths: Vec<_> = widths.into_iter().collect();
    let (compact, preferred) = widths.iter().fold((0., 0.), |(compact, preferred), &(low, high)| {
        (compact + low, preferred + high)
    });
    if preferred <= available {
        return widths.into_iter().map(|(_, width)| width).collect();
    }
    if compact >= available {
        return widths.into_iter().map(|(width, _)| width).collect();
    }
    let share = (available - compact) / (preferred - compact);
    widths.into_iter().map(|(low, high)| low + (high - low) * share).collect()
}

fn nonnegative(v: f32) -> f32 { if v.is_finite() { v.max(0.) } else { 0. } }
pub fn adaptive_tab_plan(width: f32, controls: f32, add: f32) -> TabStripPlan {
    let scroll_width = (nonnegative(width) - LEADING_WIDTH - nonnegative(controls)
        - CAPTION_DRAG_WIDTH - nonnegative(add) - 2. * ACTIVE_TAB_FOOT).max(0.);
    TabStripPlan { scroll_width }
}
pub fn adaptive_tab_input_width(face_width: f32, active: bool) -> f32 {
    face_width + if active { 0. } else { 6.75 }
}
#[cfg(test)] mod tests {
 use super::*;
 #[test] fn one_tab_does_not_expand_to_window_width() { assert_eq!(adaptive_tab_plan(1920.,108.,34.).fit([(107.,0)]),vec![107.]); }
 #[test] fn spare_space_goes_to_the_title_that_needs_it() {
     let plan = TabStripPlan { scroll_width: 600. };
     assert_eq!(plan.fit([(105.,0),(102.,0),(216.,0),(104.,0),(82.,0)]), vec![105.,102.,207.,104.,82.]);
     assert_eq!(TabStripPlan { scroll_width: 609. }.fit([(105.,0),(102.,0),(216.,0),(104.,0),(82.,0)]), vec![105.,102.,216.,104.,82.]);
 }
 #[test] fn long_tabs_compress_before_scroll() { let p=adaptive_tab_plan(1120.,108.,34.); let widths=p.fit([(192.,0);8]); assert!(widths[0]<192. && widths[0]>108.); assert!((widths.iter().sum::<f32>()-p.scroll_width).abs()<0.01); }
 #[test] fn minimum_is_readable_then_scrolls() { let p=adaptive_tab_plan(640.,108.,34.); let widths=p.fit([(101.,0);8]); assert_eq!(widths,vec![101.;8]); assert!(widths.iter().sum::<f32>()>p.scroll_width); }
 #[test] fn many_tabs_never_eat_caption_or_controls() { for n in [8,16,32,64] {let p=adaptive_tab_plan(640.,108.,34.);assert_eq!(p.scroll_width,393.5);assert!(p.fit(vec![(125.,0);n]).iter().sum::<f32>()>p.scroll_width);} }
 #[test] fn threshold_is_exact() { let width=40.5+108.+48.+34.+2.*ACTIVE_TAB_FOOT+8.*108.;let fit=adaptive_tab_plan(width,108.,34.);let clipped=adaptive_tab_plan(width-1.,108.,34.);assert_eq!(fit.fit([(200.,0);8]).iter().sum::<f32>(),fit.scroll_width);assert!(clipped.fit([(200.,0);8]).iter().sum::<f32>()>clipped.scroll_width); }
 #[test] fn inactive_compensation_preserves_equal_faces_and_preview() { for width in [96.,120.,170.] { assert_eq!(adaptive_tab_input_width(width,false)-6.75,adaptive_tab_input_width(width,true)); } }
 #[test] fn embedded_controls_not_double_reserved() { assert_eq!(adaptive_tab_plan(1120.,0.,34.).scroll_width-adaptive_tab_plan(1120.,108.,34.).scroll_width,108.); }
 #[test] fn tiny_invalid_and_zero_count_stay_finite() { for w in [0.,100.,f32::NAN,f32::INFINITY] {for n in [0,1,64] {let p=adaptive_tab_plan(w,108.,34.);assert!(p.fit(vec![(121.,0);n]).iter().all(|width| width.is_finite())&&p.scroll_width>=0.);}} }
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
 #[test] fn editing_a_group_keeps_the_editor_inside_the_scroll_view_and_does_not_collapse_its_siblings() {
     let plan = TabStripPlan { scroll_width: 520. };
     let widths = plan.fit_with_priority([(160., 0), (300., 3), (210., 0)], Some(1));
     assert_eq!(widths[1], 300.);
     assert!((widths.iter().sum::<f32>() - 520.).abs() < 0.01);
     let narrow = TabStripPlan { scroll_width: 200. };
     assert_eq!(narrow.fit_with_priority([(160., 0), (300., 3)], Some(1)), vec![108., 200.]);
 }
 #[test] fn long_group_can_share_a_narrow_strip_with_a_short_neighbor() {
     for panes in 2..=4 {
         let plan = TabStripPlan { scroll_width: 660. };
         assert_eq!(plan.fit_with_priority([(1340., panes), (102., 0)], Some(0)), vec![558., 102.]);
         assert_eq!(plan.fit_with_priority([(1340., panes)], Some(0)), vec![660.]);
     }
 }
 #[test] fn active_group_keeps_each_caption_readable_with_nine_tabs() {
     let mut tabs = vec![(150., 0); 8];
     tabs.push((278., 3));
     let widths = adaptive_tab_plan(760., 108., 34.).fit_with_priority(tabs, Some(8));
     assert_eq!(widths[8], 278.);
     assert_eq!(&widths[..8], &[108.; 8]);
 }
 #[test] fn wider_preference_keeps_unbounded_count_and_caption_reserve() {
  for count in [1,7,8,16,64,256,1024] {let p=adaptive_tab_plan(1120.,108.,34.);let widths=p.fit(vec![(600.,0);count]);assert!(widths.iter().all(|width| (108. ..=600.).contains(width)));assert_eq!(p.scroll_width,889.5-2.*ACTIVE_TAB_FOOT);}
 }
 #[test] fn crowded_minimum_still_fits_icons_close_and_label() {
  // Logical DIP slots: L/R padding, 18 icon,24 close,two6 gaps,at least20 text.
  assert!(SHORT_TAB_WIDTH >= 12.+8.+18.+24.+12.+26.);
 }
 #[test] fn grouped_tabs_use_spare_width_without_crowding_other_tabs() {
  let roomy=adaptive_tab_plan(1120.,108.,34.);
  assert_eq!(roomy.fit([(370.,4),(101.,0)]),vec![370.,101.]);
  let crowded=adaptive_tab_plan(320.,108.,34.);
  assert_eq!(crowded.fit([(370.,4),(101.,0)]),vec![76.,76.]);
 }
 #[test]
 fn long_titles_can_use_the_full_measured_width_with_short_neighbors() {
     let plan = TabStripPlan { scroll_width: 1060. };
     assert_eq!(plan.fit([(108., 0), (92., 0), (550., 0), (106., 0)]),
         vec![108., 92., 550., 106.]);
     assert_eq!(plan.fit([(108., 0), (760., 2), (106., 0)]),
         vec![108., 760., 106.]);
     assert_eq!(plan.fit([(1200., 0)]), vec![1060.]);
 }

 #[test]
 fn pane_strip_gives_long_titles_space_left_by_short_titles() {
     let titles = [(58., 58.), (104., 495.), (76., 76.)];
     assert_eq!(fit_tab_widths(titles, 650.), vec![58., 495., 76.]);
     assert_eq!(fit_tab_widths(titles, 410.), vec![58., 276., 76.]);
     assert_eq!(fit_tab_widths(titles, 210.), vec![58., 104., 76.]);
 }
}

#[cfg(test)] mod dpi_budget_tests {
 use super::*;
 #[test] fn logical_1024_and_narrow_windows_keep_reserved_budget_for_1024_tabs() {
  for width in [320.,640.,1024.,1120.,1920.] {for count in [1,7,8,16,64,1024] {
   let p=adaptive_tab_plan(width,108.,34.);
   assert!((p.scroll_width+40.5+108.+48.+34.+2.*ACTIVE_TAB_FOOT-width).abs()<0.01);
   let widths = p.fit(vec![(175.,0);count]);
   let largest = p.scroll_width.clamp(MIN_TAB_WIDTH, 175.);
   let compact = largest.min(SHORT_TAB_WIDTH);
   assert!(widths.iter().all(|width| (compact..=largest).contains(width)));
   if count as f32*compact>p.scroll_width {assert_eq!(widths,vec![compact;count]);}
  }}
 }
 #[test] fn physical_scaling_does_not_apply_dpi_twice_to_logical_budget() {
  // Same physical window gets fewer logical DIPs at higher scale. GPUI owns scale.
  for scale in [1.,1.25,1.5,2.] {for physical_width in [1024.,1920.] {
   let logical=physical_width/scale;let p=adaptive_tab_plan(logical,108.,34.);
   let physical_used=(p.scroll_width+40.5+108.+48.+34.+2.*ACTIVE_TAB_FOOT)*scale;
   assert!((physical_used-physical_width).abs()<0.01);
   assert!(p.fit([(195.,0);8]).iter().all(|width| width.is_finite()));
  }}
 }
}
