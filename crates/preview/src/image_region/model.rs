//! Checked image-region arithmetic; source dimensions never allocate a full raster.
use std::io;
pub const MAX_SOURCE_PIXELS:u64=512*1024*1024;
pub const MAX_OUTPUT_PIXELS:u64=8*1024*1024;
pub const MAX_OUTPUT_EDGE:u32=4096;
pub const MAX_OUTPUT_BYTES:usize=MAX_OUTPUT_PIXELS as usize*4;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Rect{pub x:u32,pub y:u32,pub width:u32,pub height:u32}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Plan{pub rect:Rect,pub width:u32,pub height:u32}
fn bad(s:&str)->io::Error{io::Error::new(io::ErrorKind::InvalidInput,s)}
pub fn source(width:u32,height:u32)->io::Result<()>{
 if width==0||height==0||width>i32::MAX as u32||height>i32::MAX as u32||u64::from(width)*u64::from(height)>MAX_SOURCE_PIXELS{return Err(bad("图片尺寸超过受控解码预算"));}Ok(())
}
pub fn output_bytes(width:u32,height:u32)->io::Result<usize>{
 if width==0||height==0||width>MAX_OUTPUT_EDGE||height>MAX_OUTPUT_EDGE||u64::from(width)*u64::from(height)>MAX_OUTPUT_PIXELS{return Err(bad("当前可见区域超过单次细节输出预算"));}
 Ok(width as usize*height as usize*4)
}
pub fn region(r:Rect,width:u32,height:u32)->io::Result<()>{
 source(width,height)?;
 if r.width==0||r.height==0||r.x.checked_add(r.width).is_none_or(|right|right>width)||r.y.checked_add(r.height).is_none_or(|bottom|bottom>height){return Err(bad("图片源区域超出原图边界"));}Ok(())
}
pub fn fit(width:u32,height:u32,edge:u32)->io::Result<Plan>{
 source(width,height)?;if edge==0||edge>MAX_OUTPUT_EDGE{return Err(bad("invalid image fit edge"));}
 let longest=width.max(height);let (w,h)=if longest<=edge{(width,height)}else{(((u64::from(width)*u64::from(edge))/u64::from(longest)).max(1)as u32,((u64::from(height)*u64::from(edge))/u64::from(longest)).max(1)as u32)};
 output_bytes(w,h)?;Ok(Plan{rect:Rect{x:0,y:0,width,height},width:w,height:h})
}
/// viewport/origin are DIPs; zoom is physical output pixels per source pixel.
pub fn visible(width:u32,height:u32,viewport:[f32;2],origin:[f32;2],zoom:f32,dpi:f32)->io::Result<Plan>{
 source(width,height)?;
 if !viewport.iter().chain(origin.iter()).all(|v|v.is_finite())||!zoom.is_finite()||!dpi.is_finite()||viewport.iter().any(|v|*v<=0.)||zoom<=0.||dpi<=0.{return Err(bad("invalid image viewport transform"));}
 let ratio=f64::from(dpi)/f64::from(zoom);
 let left=(-f64::from(origin[0])*ratio).floor().clamp(0.,f64::from(width));
 let top=(-f64::from(origin[1])*ratio).floor().clamp(0.,f64::from(height));
 let right=((f64::from(viewport[0])-f64::from(origin[0]))*ratio).ceil().clamp(0.,f64::from(width));
 let bottom=((f64::from(viewport[1])-f64::from(origin[1]))*ratio).ceil().clamp(0.,f64::from(height));
 if right<=left||bottom<=top{return Err(bad("图片可见区域为空"));}
 let rect=Rect{x:left as u32,y:top as u32,width:(right-left)as u32,height:(bottom-top)as u32};region(rect,width,height)?;
 let out_w=(f64::from(rect.width)*f64::from(zoom)).round().max(1.);
 let out_h=(f64::from(rect.height)*f64::from(zoom)).round().max(1.);
 if out_w>f64::from(MAX_OUTPUT_EDGE)||out_h>f64::from(MAX_OUTPUT_EDGE){return Err(bad("当前可见区域超过单次细节输出预算"));}
 let plan=Plan{rect,width:out_w as u32,height:out_h as u32};output_bytes(plan.width,plan.height)?;Ok(plan)
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn fit_of_large_source_only_allocates_requested_output(){let p=fit(12000,8000,1400).unwrap();assert_eq!((p.width,p.height),(1400,933));assert!(output_bytes(p.width,p.height).unwrap()<8*1024*1024);}
 #[test]fn true_100_percent_roi_is_source_pixels_not_2000_raster(){let p=visible(8000,6000,[1000.,700.],[-3500.,-2650.],1.,1.).unwrap();assert_eq!(p.rect,Rect{x:3500,y:2650,width:1000,height:700});assert_eq!((p.width,p.height),(1000,700));}
 #[test]fn mixed_dpi_100_maps_one_source_pixel_per_physical_pixel(){let p=visible(8000,6000,[600.,400.],[-1000.,-800.],1.,1.75).unwrap();assert_eq!(p.rect,Rect{x:1750,y:1400,width:1050,height:700});assert_eq!((p.width,p.height),(1050,700));}
 #[test]fn higher_zoom_reads_a_smaller_source_region(){let p=visible(8000,6000,[1000.,700.],[-500.,-400.],2.,1.).unwrap();assert_eq!(p.rect,Rect{x:250,y:200,width:500,height:350});assert_eq!((p.width,p.height),(1000,700));}
 #[test]fn fully_visible_small_image_keeps_exact_source_extent(){let p=visible(100,80,[1000.,700.],[450.,310.],1.,1.).unwrap();assert_eq!(p.rect,Rect{x:0,y:0,width:100,height:80});assert_eq!((p.width,p.height),(100,80));}
 #[test]fn clip_rounding_covers_last_source_row(){let p=visible(4096,2048,[777.,500.],[-3.1,-2.2],1.,1.).unwrap();assert_eq!(p.rect.x,3);assert_eq!(p.rect.y,2);assert!(p.rect.width>=777&&p.rect.height>=500);}
 #[test]fn invalid_overflow_and_empty_regions_never_reach_wic(){assert!(region(Rect{x:u32::MAX,y:0,width:2,height:2},100,100).is_err());assert!(region(Rect{x:0,y:0,width:0,height:1},100,100).is_err());assert!(source(0,20).is_err());assert!(source(1_000_000,1_000_000).is_err());}
 #[test]fn output_memory_and_texture_edge_limits_are_independent_of_source_bytes(){assert_eq!(output_bytes(4096,2048).unwrap(),32*1024*1024);assert!(output_bytes(4096,2049).is_err());assert!(output_bytes(4097,100).is_err());assert!(output_bytes(0,100).is_err());}
 #[test]fn invalid_transforms_do_not_allocate_or_cast_nan(){for value in [0.,-1.,f32::NAN,f32::INFINITY]{assert!(visible(8000,6000,[1000.,700.],[0.,0.],value,1.).is_err());}assert!(visible(8000,6000,[0.,700.],[0.,0.],1.,1.).is_err());}
}
