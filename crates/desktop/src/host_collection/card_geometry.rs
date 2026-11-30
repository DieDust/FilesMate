//! Fixed header/footer; only the reference rows scroll.
pub(super) const ACTION_HEIGHT: f32 = 28.;
pub(super) struct Geometry{pub width:f32,pub max_height:f32,pub list_height:f32,pub header:f32,pub footer:f32,pub footer_action:bool}
impl Geometry{
 pub fn new(width:f32,height:f32,scale:f32,gap:f32,row:f32,count:usize)->Self{
  let finite=|x:f32|if x.is_finite(){x.max(0.)}else{0.};let scale=if scale.is_finite(){scale.clamp(1.,4.)}else{1.};
  let gap = finite(gap);
  let width=(finite(width)-gap*2.).max(0.).min(400.*scale);let max_height=finite(height);
  let header=(40.*scale).min(max_height);let footer=(38.*scale).min((max_height-header).max(0.));
  let room=(max_height-header-footer).max(0.);let row=finite(row).max(1.);
  let list_height=if count==0{(96.*scale).min(room)}else{(row*count.min(7)as f32).min(room)};
  let action_size = ACTION_HEIGHT * scale;
  let footer_action = footer >= action_size + 3. && width >= action_size + 24. * scale + gap + 2.;
  Self{width,max_height,list_height,header,footer,footer_action}
 }
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn compact_rows_stay_inside_content_and_footer_is_fixed(){for w in [0.,80.,240.,640.,1600.]{for h in [0.,30.,80.,160.,480.,1080.]{for count in [0,1,3,40,256]{let g=Geometry::new(w,h,1.,8.,50.,count);assert!(g.width<=w&&g.width<=400.);assert!(g.list_height+g.header+g.footer<=h+0.001);assert!(g.list_height<=350.);}}}}
 #[test]fn empty_body_remains_visible_and_long_list_has_bounded_scroll_surface(){let e=Geometry::new(800.,500.,1.,8.,50.,0);assert_eq!(e.list_height,96.);let g=Geometry::new(800.,500.,1.,8.,50.,256);assert_eq!(g.list_height,350.);assert_eq!(g.header,40.);assert_eq!(g.footer,38.);}
 #[test]
 fn direct_action_requires_room_for_its_hit_target() {
  assert!(Geometry::new(240., 100., 1., 8., 50., 1).footer_action);
  assert!(!Geometry::new(240., 70., 1., 8., 50., 1).footer_action);
  assert!(!Geometry::new(76., 100., 1., 8., 50., 1).footer_action);
  assert!(Geometry::new(300., 170., 2., 8., 100., 1).footer_action);
 }
 #[test]fn nonfinite_geometry_does_not_escape(){let g=Geometry::new(f32::NAN,f32::INFINITY,f32::NAN,f32::NAN,f32::NAN,256);assert_eq!((g.width,g.max_height,g.list_height),(0.,0.,0.));}
}
