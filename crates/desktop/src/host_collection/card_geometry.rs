//! Fixed header/footer; only the reference rows scroll.
pub(super) const ACTION_HEIGHT: f32 = 30.;
pub(super) struct Geometry{pub width:f32,pub max_height:f32,pub list_height:f32,pub header:f32,pub footer:f32,pub footer_action:bool}
impl Geometry{
 pub fn new(width:f32,height:f32,scale:f32,gap:f32,row:f32,count:usize,details:f32)->Self{
  let finite=|x:f32|if x.is_finite(){x.max(0.)}else{0.};let scale=if scale.is_finite(){scale.clamp(1.,4.)}else{1.};
  let gap = finite(gap);
  // Detail text may be much larger than the name. Keep the panel width
  // stable between empty and populated states without enlarging controls.
  let width_scale = scale.max((finite(details) / 14.).min(4.));
  let width = (finite(width) - gap * 2.).max(0.).min(400. * width_scale);
  let max_height = finite(height);
  let header=(50.*scale).min(max_height);
  let footer=if count==0 {0.} else {(44.*scale).min((max_height-header).max(0.))};
  let room=(max_height-header-footer).max(0.);let row=finite(row).max(1.);
  let list_height=if count==0{(132.*scale).min(room)}else{(row*count.min(7)as f32).min(room)};
  let action_size = ACTION_HEIGHT * scale;
  let footer_action = footer >= action_size + 3. && width >= action_size + 24. * scale + gap + 2.;
  Self{width,max_height,list_height,header,footer,footer_action}
 }
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn compact_rows_stay_inside_content_and_footer_is_fixed(){for w in [0.,80.,240.,640.,1600.]{for h in [0.,30.,80.,160.,480.,1080.]{for count in [0,1,3,40,256]{let g=Geometry::new(w,h,1.,8.,50.,count, 12.);assert!(g.width<=w&&g.width<=400.);assert!(g.list_height+g.header+g.footer<=h+0.001);assert!(g.list_height<=350.);}}}}
 #[test]fn empty_body_remains_visible_and_long_list_has_bounded_scroll_surface(){let e=Geometry::new(800.,500.,1.,8.,50.,0, 12.);assert_eq!(e.list_height,132.);assert_eq!(e.footer,0.);let g=Geometry::new(800.,500.,1.,8.,50.,256, 12.);assert_eq!(g.list_height,350.);assert_eq!(g.header,50.);assert_eq!(g.footer,44.);}
 #[test]
 fn direct_action_requires_room_for_its_hit_target() {
  assert!(Geometry::new(240., 100., 1., 8., 50., 1, 12.).footer_action);
  assert!(!Geometry::new(240., 70., 1., 8., 50., 1, 12.).footer_action);
  assert!(!Geometry::new(76., 100., 1., 8., 50., 1, 12.).footer_action);
  assert!(Geometry::new(300., 180., 2., 8., 100., 1, 12.).footer_action);
 }
 #[test]
 fn large_details_have_room_without_moving_the_header_or_hiding_actions() {
    let panel = |width, count, details| Geometry::new(width, 600., 1., 8., 64., count, details);
    let normal = panel(1000., 1, 12.);
    let larger = panel(1000., 1, 20.);
    assert!(larger.width >= 18. * 20. + 144.);
    assert_eq!(larger.width, panel(1000., 0, 20.).width);
    assert_eq!((larger.header, larger.footer), (normal.header, normal.footer));
    assert!(larger.footer_action);
    assert_eq!(panel(320., 1, 20.).width, 304.);
 }
 #[test]fn nonfinite_geometry_does_not_escape(){let g=Geometry::new(f32::NAN,f32::INFINITY,f32::NAN,f32::NAN,f32::NAN,256, 12.);assert_eq!((g.width,g.max_height,g.list_height),(0.,0.,0.));}
}

#[cfg(test)]
#[test]
fn tray_keeps_controls_and_rows_within_bounds_at_large_fonts() {
    for scale in [1.,1.5,2.,3.,4.] {
        for w in [120.,280.,480.,1024.] {
            for h in [0.,140.,320.,720.] {
                let grid = Geometry::new(w,h,scale,8.,58.*scale,256, 12.);
                assert!(grid.width <= w && grid.header + grid.list_height + grid.footer <= h + 0.01);
                assert!(!grid.footer_action || grid.footer >= ACTION_HEIGHT * scale + 3.);
                assert_eq!(Geometry::new(w,h,scale,8.,58.*scale,0, 12.).footer, 0.);
            }
        }
    }
}
