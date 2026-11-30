//! Static image wheel policy, independent of OS input, clocks and decoding.
#[derive(Clone,Copy,Default)]pub(crate) struct Modifiers{pub control:bool,pub alt:bool,pub shift:bool,pub platform:bool}
/// GPUI Windows uses positive wheel Y for up; pixel_delta(40) maps its usual
/// three lines per notch to120 pixels. Pixel input remains continuous.
pub(crate) fn target(current:f32,minimum:f32,maximum:f32,delta:[f32;2],modifiers:Modifiers)->Option<f32>{
 if modifiers.alt||modifiers.shift||modifiers.platform||delta.iter().any(|v|!v.is_finite())||delta[1].abs()<0.001||delta[0].abs()>delta[1].abs(){return None;}
 if !current.is_finite()||!minimum.is_finite()||!maximum.is_finite()||minimum<=0.||maximum<minimum||current<=0.{return None;}
 // Plain and Ctrl+wheel deliberately share the same user-requested route.
 let _=modifiers.control;
 let exponent=(f64::from(delta[1])/120.).clamp(-4.,4.);
 Some((f64::from(current)*1.25f64.powf(exponent)).clamp(f64::from(minimum),f64::from(maximum))as f32)
}
pub(crate) fn minimum(source:[u32;2],viewport:[f32;2],dpi:f32)->Option<f32>{
 if source.contains(&0)||!dpi.is_finite()||dpi<=0.||viewport.iter().any(|v|!v.is_finite()||*v<=0.){return None;}
 Some(((viewport[0]*dpi/source[0]as f32).min(viewport[1]*dpi/source[1]as f32)/16.).clamp(0.000001,0.01))
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn plain_and_control_wheel_both_zoom_in_and_out(){for control in[false,true]{let m=Modifiers{control,..Default::default()};assert_eq!(target(1.,0.01,16.,[0.,120.],m),Some(1.25));assert_eq!(target(1.25,0.01,16.,[0.,-120.],m),Some(1.));}}
 #[test]fn touchpad_substeps_accumulate_without_discrete_jump(){let mut zoom=1.;for _ in 0..8{zoom=target(zoom,0.01,16.,[0.,15.],Modifiers::default()).unwrap();}assert!((zoom-1.25).abs()<0.00001);}
 #[test]fn clamps_native_scale_and_large_input_without_overflow(){assert_eq!(target(16.,0.01,16.,[0.,1e30],Modifiers::default()),Some(16.));assert_eq!(target(0.01,0.01,16.,[0.,-1e30],Modifiers::default()),Some(0.01));assert!(target(1.,0.01,16.,[0.,12000.],Modifiers::default()).unwrap()<2.45);}
 #[test]fn horizontal_modified_and_invalid_input_are_not_stolen(){for m in[Modifiers{shift:true,..Default::default()},Modifiers{alt:true,..Default::default()},Modifiers{platform:true,..Default::default()}]{assert!(target(1.,0.01,16.,[0.,120.],m).is_none());}for delta in[[120.,0.],[100.,20.],[0.,0.],[f32::NAN,120.],[0.,f32::INFINITY]]{assert!(target(1.,0.01,16.,delta,Modifiers::default()).is_none());}assert!(target(f32::NAN,0.01,16.,[0.,120.],Modifiers::default()).is_none());}
 #[test]fn source_and_viewport_limits_match_native_pipeline(){assert_eq!(minimum([640,597],[640.,597.],1.),Some(0.01));assert!(minimum([0,597],[640.,597.],1.).is_none());assert!(minimum([640,597],[0.,597.],1.).is_none());assert!(minimum([640,597],[640.,597.],0.).is_none());let tiny=minimum([100000,100000],[136.,120.],1.).unwrap();assert!(tiny>0.&&tiny<0.001);}
}
