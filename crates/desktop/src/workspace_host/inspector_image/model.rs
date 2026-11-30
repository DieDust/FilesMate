//! Fit-only Inspector geometry. No zoom controls, OS input, decoder or clock.
#[derive(Clone,Copy,Debug,PartialEq)]pub struct Layout{pub viewport:[f32;2],pub output:[u32;2],pub origin:[f32;2],pub zoom:f32,pub dpi:f32}
pub fn fit(source:[u32;2],viewport:[f32;2],dpi:f32)->Option<Layout>{
 if source.contains(&0)||!dpi.is_finite()||dpi<=0.||viewport.iter().any(|v|!v.is_finite()||*v<=0.){return None;}
 let zoom=(viewport[0]*dpi/source[0]as f32).min(viewport[1]*dpi/source[1]as f32).min(1.);
 if !zoom.is_finite()||zoom<=0.{return None;}
 let output=[(source[0]as f32*zoom).round().max(1.)as u32,(source[1]as f32*zoom).round().max(1.)as u32];
 Some(Layout{viewport,output,origin:[(viewport[0]-output[0]as f32/dpi)*0.5,(viewport[1]-output[1]as f32/dpi)*0.5],zoom,dpi})
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn high_dpi_uses_real_target_not_2000_cap(){let x=fit([4096,2304],[616.,700.],3.5).unwrap();assert_eq!(x.output[0],2156);assert!(x.output[1]>1200);}
 #[test]fn tall_and_wide_source_fit_whole_view(){for s in [[2400,300],[300,2400]]{let x=fit(s,[260.,500.],1.75).unwrap();assert!(x.origin[0]>=-0.3&&x.origin[1]>=-0.3);assert!(x.output[0]as f32<=260.*1.75+0.5&&x.output[1]as f32<=500.*1.75+0.5);}}
 #[test]fn small_transparent_and_black_images_never_get_fake_native_upscale(){let x=fit([128,128],[500.,600.],1.75).unwrap();assert_eq!(x.output,[128,128]);assert_eq!(x.zoom,1.);}
 #[test]fn resize_replans_and_centers_without_changing_source_aspect(){let a=fit([4096,2304],[260.,500.],1.75).unwrap();let b=fit([4096,2304],[616.,500.],1.75).unwrap();assert!(b.output[0]>a.output[0]);for x in[a,b]{assert!((x.output[0]as f32/x.output[1]as f32-4096./2304.).abs()<0.005);}}
 #[test]fn invalid_layout_never_queues_a_decoder(){for dpi in[0.,f32::NAN,f32::INFINITY]{assert!(fit([4096,2304],[260.,500.],dpi).is_none());}assert!(fit([4096,2304],[0.,500.],1.75).is_none());}
}
