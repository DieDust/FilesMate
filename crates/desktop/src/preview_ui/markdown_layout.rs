//! Shared host-width policy. No document parsing, query or file-I/O behavior.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Navigation { pub compact: bool, pub reserve: f32, pub drawn: f32, pub overlay: bool }
pub(crate) fn navigation(width: f32, font: f32, gap: f32, open: bool, entries: bool) -> Navigation {
    let width = if width.is_finite() { width.max(0.) } else { 0. };
    let font = if font.is_finite() { font.max(10.) } else { 12. };
    let gap = if gap.is_finite() { gap.max(0.) } else { 8. };
    let rail = (font * 2. + gap).clamp(28., 40.).min(width);
    let side = (font * 15.).clamp(180., 260.);
    let compact = width < side + (font * 18.).clamp(180., 320.) + 12.;
    Navigation { compact, reserve: if !entries { 0. } else if !open || compact { rail } else { side },
        drawn: if !entries { 0. } else if open { side.min((width - rail).max(rail)).min(width) } else { rail },
        overlay: entries && compact && open }
}
pub(crate) fn indentation(depth: usize, width: f32, font: f32, gap: f32) -> f32 {
    (depth as f32 * 12.).min((width - gap * 2.5 - font * 4.5).max(0.))
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct Toolbar { pub font: f32, pub item: f32 }
pub(crate) fn toolbar(width: f32, font: f32, gap: f32) -> Toolbar {
    let font = font.min(((width - gap * 5.5) / 6.).max(10.));
    Toolbar { font, item: font * 2. + gap }
}
#[cfg(test)] mod tests {
 use super::*;
 #[test] fn left_navigation_and_narrow_overlay_keep_body_available() {
  let wide=navigation(800.,14.,8.,true,true);assert!(!wide.compact&&!wide.overlay);assert_eq!(wide.reserve,210.);
  let narrow=navigation(240.,14.,8.,false,true);assert!(narrow.compact);assert_eq!(narrow.reserve,36.);
  let drawer=navigation(240.,14.,8.,true,true);assert!(drawer.overlay);assert_eq!(drawer.reserve,narrow.reserve);assert_eq!(drawer.drawn,204.);
  assert_eq!(navigation(240.,14.,8.,true,false).reserve,0.);
 }
 #[test] fn deep_indentation_leaves_title_and_fold_space() {for depth in 0..100{let i=indentation(depth,180.,14.,8.);assert!(i+8.*2.5+14.*4.5<=180.);}}
 #[test] fn controls_fit_and_right_anchor_is_independent_of_wrap() {
  for width in [136.,216.,360.,800.] {for font in [12.,18.,24.,32.] {
   let t=toolbar(width,font,8.);assert!(t.item*3.+20.<=width+0.001);
   let right_start=width-2.*t.item;for wrap in [false,true]{let left=if wrap{t.item}else{0.};assert!(left+4.<=right_start);}
  }}
 }
 #[test] fn invalid_width_is_bounded() {for width in [f32::NAN,-1.,0.,20.] {let p=navigation(width,14.,8.,true,true);assert!(p.reserve>=0.&&p.drawn>=0.&&p.drawn<=width.max(0.));}}
}
