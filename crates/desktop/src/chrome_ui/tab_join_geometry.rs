//! Exclude the active tab and its feet from the strip's bottom separator.
pub(super) fn span(strip:(f32,f32),tab:(f32,f32),visible:(f32,f32),radius:f32)->Option<(f32,f32)>{
    if ![strip.0,strip.1,tab.0,tab.1,visible.0,visible.1,radius].iter().all(|v|v.is_finite())
        ||strip.1<=strip.0||tab.1<=tab.0||visible.1<=visible.0 {return None;}
    let radius=radius.clamp(0.,8.);
    let left=(visible.0-if tab.0>=visible.0{radius}else{0.}).max(strip.0);
    let right=(visible.1+if tab.1<=visible.1{radius}else{0.}).min(strip.1);
    (right>left).then_some((left,right))
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn active_tab_and_both_feet_are_excluded_from_the_page_separator(){
        assert_eq!(span((0.,900.),(200.,360.),(200.,360.),8.),Some((192.,368.)));
    }
    #[test]fn scrolling_clips_only_the_hidden_foot_without_drawing_under_the_active_tab(){
        assert_eq!(span((0.,900.),(-40.,120.),(0.,120.),8.),Some((0.,128.)));
        assert_eq!(span((0.,900.),(840.,1000.),(840.,900.),8.),Some((832.,900.)));
        assert_eq!(span((0.,900.),(-40.,1000.),(0.,900.),8.),Some((0.,900.)));
    }
    #[test]fn invalid_or_hidden_tabs_leave_no_negative_separator_segments(){
        assert_eq!(span((0.,900.),(20.,20.),(20.,20.),8.),None);
        assert_eq!(span((0.,900.),(20.,60.),(20.,60.),f32::NAN),None);
    }
}

#[cfg(test)] mod clipping_regression_tests {
 use super::span;
 #[test]fn fully_offscreen_tabs_request_full_separator_fallback(){
  assert_eq!(span((0.,900.),(1000.,1100.),(1000.,1100.),8.),None);
  assert_eq!(span((0.,900.),(-200.,-100.),(-200.,-100.),8.),None);
 }
 #[test]fn fractional_dpi_joins_still_cover_both_tangent_endpoints(){
  for scale in [1.,1.25,1.5,1.75,2.,2.5] {
   let left=211./scale;let right=437./scale;
   let (a,b)=span((0.,900.),(left,right),(left,right),8.).unwrap();
   assert!((a-(left-8.)).abs()<0.0001);assert!((b-(right+8.)).abs()<0.0001);
  }
 }
}
