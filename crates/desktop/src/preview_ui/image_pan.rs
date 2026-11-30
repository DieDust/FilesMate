//! Viewport-local static-image geometry. No decoder, OS input or clock.
#[derive(Clone,Copy,Debug,Default,PartialEq)]
pub struct Point {pub x:f32,pub y:f32}
#[derive(Clone,Copy,Debug,Default,PartialEq)]
pub struct Size {pub width:f32,pub height:f32}
#[derive(Clone,Copy,Debug,Default,PartialEq)]
pub struct Geometry {pub viewport:Size,pub image:Size,pub origin:Point}
#[derive(Clone,Copy,Debug)]
struct Drag {pointer:Point,origin:Point}
#[derive(Debug,Default)]
pub struct State {geometry:Option<Geometry>,zoom:f32,drag:Option<Drag>}
fn size_ok(s:Size)->bool{s.width.is_finite()&&s.height.is_finite()&&s.width>0.&&s.height>0.}
fn point_ok(p:Point)->bool{p.x.is_finite()&&p.y.is_finite()}
fn axis(value:f32,view:f32,image:f32)->f32{value.clamp((view-image).min(0.),(view-image).max(0.))}
fn clamp(point:Point,view:Size,image:Size)->Point{Point{x:axis(point.x,view.width,image.width),y:axis(point.y,view.height,image.height)}}
fn center(view:Size,image:Size)->Point{Point{x:(view.width-image.width)*0.5,y:(view.height-image.height)*0.5}}
fn fits(view:Size,image:Size)->bool{image.width<=view.width+0.01&&image.height<=view.height+0.01}
fn same(a:Size,b:Size)->bool{(a.width-b.width).abs()<0.01&&(a.height-b.height).abs()<0.01}
impl State {
 pub fn cancel_drag(&mut self){self.drag=None;}
 pub fn reset(&mut self){*self=Self::default();}
 pub fn dragging(&self)->bool{self.drag.is_some()}
 pub fn geometry(&self)->Option<Geometry>{self.geometry}
 /// Legacy animated/unsupported static formats retain the existing fit policy.
 pub fn layout(&mut self,viewport:Size,source:Size,zoom:f32)->Option<(Geometry,bool)>{
  if !size_ok(viewport)||!size_ok(source)||!zoom.is_finite()||zoom<=0.{self.cancel_drag();return None;}
  let fit=(viewport.width/source.width).min(viewport.height/source.height);
  self.layout_extent(viewport,Size{width:source.width*fit*zoom,height:source.height*fit*zoom},zoom)
 }
 /// One source pixel at 100% occupies one physical display pixel, including high DPI.
 pub fn layout_native(&mut self,viewport:Size,source:Size,zoom:f32,dpi:f32)->Option<(Geometry,bool)>{
  if !size_ok(viewport)||!size_ok(source)||!zoom.is_finite()||zoom<=0.||!dpi.is_finite()||dpi<=0.{self.cancel_drag();return None;}
  self.layout_extent(viewport,Size{width:source.width*zoom/dpi,height:source.height*zoom/dpi},zoom)
 }
 pub fn snap_origin(&mut self,origin:Point)->Option<Geometry>{
  if !point_ok(origin){return None;}let mut g=self.geometry?;g.origin=clamp(origin,g.viewport,g.image);self.geometry=Some(g);Some(g)
 }
 fn layout_extent(&mut self,viewport:Size,image:Size,zoom:f32)->Option<(Geometry,bool)>{
  if !size_ok(image){self.cancel_drag();return None;}
  let old=self.geometry;let zoom_changed=(self.zoom-zoom).abs()>0.0001;
  let origin=if let Some(old)=old{
   let viewport_changed=!same(old.viewport,viewport);
   if zoom_changed||viewport_changed{self.cancel_drag();}
   if fits(viewport,image)&&(zoom_changed||!fits(old.viewport,old.image)){center(viewport,image)}
   else if !zoom_changed&&!viewport_changed&&same(old.image,image){old.origin}
   else{
    let focus=Point{x:((old.viewport.width*0.5-old.origin.x)/old.image.width).clamp(0.,1.),y:((old.viewport.height*0.5-old.origin.y)/old.image.height).clamp(0.,1.)};
    clamp(Point{x:viewport.width*0.5-focus.x*image.width,y:viewport.height*0.5-focus.y*image.height},viewport,image)
   }
  }else{center(viewport,image)};
  let geometry=Geometry{viewport,image,origin};let changed=old!=Some(geometry);self.geometry=Some(geometry);self.zoom=zoom;Some((geometry,changed))
 }
 pub fn begin(&mut self,pointer:Point)->bool{
  let Some(g)=self.geometry else{return false;};
  if !point_ok(pointer)||pointer.x<0.||pointer.y<0.||pointer.x>g.viewport.width||pointer.y>g.viewport.height{return false;}
  self.drag=Some(Drag{pointer,origin:g.origin});true
 }
 pub fn move_to(&mut self,pointer:Point,left_pressed:bool)->bool{
  if !left_pressed||!point_ok(pointer){self.cancel_drag();return false;}
  let(Some(drag),Some(mut g))=(self.drag,self.geometry)else{return false;};
  let next=clamp(Point{x:drag.origin.x+pointer.x-drag.pointer.x,y:drag.origin.y+pointer.y-drag.pointer.y},g.viewport,g.image);
  let changed=next!=g.origin;g.origin=next;self.geometry=Some(g);changed
 }
}
#[cfg(test)]mod tests{
 use super::*;
 fn view()->Size{Size{width:1000.,height:800.}}
 fn source()->Size{Size{width:4000.,height:3000.}}
 fn close(a:f32,b:f32){assert!((a-b).abs()<0.02,"{a} != {b}");}
 #[test]fn shrunk_image_centers_in_whole_viewport_not_quarter_box(){let mut s=State::default();let(g,_)=s.layout(view(),source(),0.5).unwrap();assert_eq!(g.image,Size{width:500.,height:375.});assert_eq!(g.origin,Point{x:250.,y:212.5});}
 #[test]fn small_image_can_be_dragged_but_stays_fully_inside(){let mut s=State::default();s.layout(view(),source(),0.5);assert!(s.begin(Point{x:500.,y:400.}));assert!(s.move_to(Point{x:600.,y:500.},true));assert_eq!(s.geometry().unwrap().origin,Point{x:350.,y:312.5});s.move_to(Point{x:9999.,y:9999.},true);assert_eq!(s.geometry().unwrap().origin,Point{x:500.,y:425.});s.move_to(Point{x:-9999.,y:-9999.},true);assert_eq!(s.geometry().unwrap().origin,Point{x:0.,y:0.});}
 #[test]fn enlarged_pan_clamps_without_exposing_beyond_image(){let mut s=State::default();s.layout(view(),source(),4.);s.begin(Point{x:500.,y:400.});s.move_to(Point{x:9999.,y:9999.},true);assert_eq!(s.geometry().unwrap().origin,Point{x:0.,y:0.});s.move_to(Point{x:-9999.,y:-9999.},true);assert_eq!(s.geometry().unwrap().origin,Point{x:-3000.,y:-2200.});}
 #[test]fn zoom_preserves_source_at_viewport_center_while_large(){let mut s=State::default();s.layout(view(),source(),2.);s.begin(Point{x:500.,y:400.});s.move_to(Point{x:800.,y:400.},true);let before=s.geometry().unwrap();let focus=(500.-before.origin.x)/before.image.width;let(after,_)=s.layout(view(),source(),3.).unwrap();close((500.-after.origin.x)/after.image.width,focus);assert!(!s.dragging());}
 #[test]fn reducing_to_fit_recenters_even_after_panning(){let mut s=State::default();s.layout(view(),source(),4.);s.begin(Point{x:500.,y:400.});s.move_to(Point{x:9000.,y:9000.},true);let(g,_)=s.layout(view(),source(),0.5).unwrap();assert_eq!(g.origin,Point{x:250.,y:212.5});assert!(!s.dragging());}
 #[test]fn resize_preserves_focal_source_and_cancels_old_pointer_anchor(){let mut s=State::default();s.layout(view(),source(),3.);s.begin(Point{x:500.,y:400.});s.move_to(Point{x:600.,y:430.},true);let before=s.geometry().unwrap();let focus=(400.-before.origin.y)/before.image.height;let(after,_)=s.layout(Size{width:1400.,height:900.},source(),3.).unwrap();close((450.-after.origin.y)/after.image.height,focus);assert!(!s.dragging());}
 #[test]fn release_cancel_and_document_reset_stop_old_motion(){let mut s=State::default();s.layout(view(),source(),0.5);s.begin(Point{x:500.,y:400.});assert!(!s.move_to(Point{x:600.,y:400.},false));assert!(!s.dragging());assert!(!s.move_to(Point{x:700.,y:400.},true));s.begin(Point{x:500.,y:400.});s.cancel_drag();assert!(!s.move_to(Point{x:700.,y:400.},true));s.reset();assert!(s.geometry().is_none());}
 #[test]fn invalid_geometry_or_pointer_never_reaches_painter(){let mut s=State::default();assert!(s.layout(Size{width:f32::NAN,height:800.},source(),1.).is_none());assert!(!s.begin(Point{x:0.,y:0.}));s.layout(view(),source(),0.5);assert!(!s.begin(Point{x:-1.,y:10.}));s.begin(Point{x:100.,y:100.});assert!(!s.move_to(Point{x:f32::INFINITY,y:0.},true));assert!(!s.dragging());}
 #[test]fn quality_raster_replacement_preserves_visible_geometry(){let mut s=State::default();s.layout(view(),source(),2.);s.begin(Point{x:500.,y:400.});s.move_to(Point{x:600.,y:450.},true);let before=s.geometry();let(_,changed)=s.layout(view(),Size{width:2000.,height:1500.},2.).unwrap();assert!(!changed);assert_eq!(before,s.geometry());assert!(s.dragging());}
}

#[cfg(test)]mod native_tests{
 use super::*;
 #[test]fn native_100_is_physical_not_fit(){let mut s=State::default();let(g,_)=s.layout_native(Size{width:800.,height:600.},Size{width:4096.,height:2304.},1.,1.75).unwrap();assert!((g.image.width*1.75-4096.).abs()<0.001);assert!((g.image.height*1.75-2304.).abs()<0.001);}
 #[test]fn native_resize_preserves_source_center(){let mut s=State::default();s.layout_native(Size{width:800.,height:600.},Size{width:4096.,height:2304.},1.,1.75);s.begin(Point{x:400.,y:300.});s.move_to(Point{x:430.,y:320.},true);let old=s.geometry().unwrap();let f=(400.-old.origin.x)/old.image.width;let(g,_)=s.layout_native(Size{width:1000.,height:700.},Size{width:4096.,height:2304.},1.,1.75).unwrap();assert!(((500.-g.origin.x)/g.image.width-f).abs()<0.0001);assert!(!s.dragging());}
 #[test]fn small_native_does_not_automatically_upscale(){let mut s=State::default();let(g,_)=s.layout_native(Size{width:800.,height:600.},Size{width:1.,height:1.},1.,2.).unwrap();assert_eq!(g.image,Size{width:0.5,height:0.5});assert_eq!(g.origin,Point{x:399.75,y:299.75});}
 #[test]fn snap_is_clamped_and_invalid_dpi_rejected(){let mut s=State::default();s.layout_native(Size{width:800.,height:600.},Size{width:4096.,height:2304.},1.,1.75);assert_eq!(s.snap_origin(Point{x:10000.,y:10000.}).unwrap().origin,Point{x:0.,y:0.});assert!(s.snap_origin(Point{x:f32::NAN,y:0.}).is_none());assert!(s.layout_native(Size{width:800.,height:600.},Size{width:4096.,height:2304.},1.,0.).is_none());}
}

/// GPUI floors device origins and ceils device extents. Compensate only float
/// roundoff at native100 so an integer source extent cannot acquire an extra
/// display pixel. These values are inputs to that public painting contract.
pub fn device_origin(value:f32,dpi:f32)->f32{
 let target=(value*dpi).round();let mut logical=target/dpi;
 for _ in 0..4{let device=logical*dpi;if device<target{logical=logical.next_up();}else if device>=target+1.{logical=logical.next_down();}else{return logical;}}
 logical
}
pub fn device_extent(pixels:u32,dpi:f32)->f32{
 let target=pixels as f32;let mut logical=target/dpi;
 for _ in 0..4{let device=logical*dpi;if device>target{logical=logical.next_down();}else if device<=target-1.{logical=logical.next_up();}else{return logical;}}
 logical
}
#[cfg(test)]mod device_tests{
 use super::*;
 #[test]fn old_reciprocal_formula_adds_one_pixel_at175dpi(){let old=1072f32*(1f32/1.75);assert_eq!((old*1.75).ceil(),1073.);assert_eq!((device_extent(1072,1.75)*1.75).ceil(),1072.);}
 #[test]fn native_extents_survive_renderer_ceil_for_mixed_dpi(){for dpi in [1.,1.25,1.5,1.75,2.,2.25,2.5,3.]{for n in [1,2,7,128,512,647,787,1072,1400,2000,2561,4096,10000]{assert_eq!((device_extent(n,dpi)*dpi).ceil(),n as f32,"n={n} dpi={dpi}");}}}
 #[test]fn native_origins_survive_renderer_floor_for_negative_and_positive_coordinates(){for dpi in [1.,1.25,1.5,1.75,2.,2.25,2.5,3.]{for n in [-20000f32,-1512.,-768.,-1.,0.,1.,2.,257.,1064.,10000.]{let input=n/dpi;assert_eq!((device_origin(input,dpi)*dpi).floor(),n,"n={n} dpi={dpi}");}}}
}

impl State{
 /// Preserve the source point under the wheel pointer. Reducing a large image
 /// to fit recenters it, matching the existing fit/drag policy.
 pub fn zoom_at(&mut self,pointer:Point,zoom:f32)->bool{
  let Some(mut g)=self.geometry else{return false;};
  if !point_ok(pointer)||pointer.x<0.||pointer.y<0.||pointer.x>g.viewport.width||pointer.y>g.viewport.height||!zoom.is_finite()||zoom<=0.||!self.zoom.is_finite()||self.zoom<=0.{return false;}
  let ratio=zoom/self.zoom;let image=Size{width:g.image.width*ratio,height:g.image.height*ratio};if !size_ok(image){return false;}
  let origin=if fits(g.viewport,image){center(g.viewport,image)}else{clamp(Point{x:pointer.x-(pointer.x-g.origin.x)*ratio,y:pointer.y-(pointer.y-g.origin.y)*ratio},g.viewport,image)};
  let changed=g.image!=image||g.origin!=origin;g.image=image;g.origin=origin;self.geometry=Some(g);self.zoom=zoom;self.cancel_drag();changed
 }
}
#[cfg(test)]mod wheel_anchor_tests{
 use super::*;
 #[test]fn pointer_source_stays_fixed_and_next_real_layout_keeps_anchor(){let mut s=State::default();let view=Size{width:640.,height:480.};let source=Size{width:4000.,height:3000.};s.layout_native(view,source,1.,1.75);let before=s.geometry().unwrap();let p=Point{x:170.,y:130.};let fraction=(p.x-before.origin.x)/before.image.width;assert!(s.zoom_at(p,1.25));let(g,_)=s.layout_native(view,source,1.25,1.75).unwrap();assert!(((p.x-g.origin.x)/g.image.width-fraction).abs()<0.00001);}
 #[test]fn zoom_out_to_fit_recenters_and_cancels_drag(){let mut s=State::default();let v=Size{width:640.,height:480.};let source=Size{width:4000.,height:3000.};s.layout_native(v,source,1.,1.);s.begin(Point{x:100.,y:100.});assert!(s.zoom_at(Point{x:100.,y:100.},0.1));let g=s.geometry().unwrap();assert_eq!(g.origin,Point{x:120.,y:90.});assert!(!s.dragging());}
 #[test]fn invalid_pointer_cannot_move_geometry(){let mut s=State::default();s.layout_native(Size{width:640.,height:480.},Size{width:4000.,height:3000.},1.,1.);let old=s.geometry();assert!(!s.zoom_at(Point{x:f32::NAN,y:1.},2.));assert!(!s.zoom_at(Point{x:-1.,y:1.},2.));assert_eq!(s.geometry(),old);}
}
