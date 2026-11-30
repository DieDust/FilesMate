//! One bounded, source-owned image shared by GPUI and the Shell helper.
//! No file reads, shell icon providers, font enumeration, or background workers.
use std::ffi::c_void;
type Raw=*mut c_void;
#[derive(Clone,Debug)]
pub struct Preview {pub width:u32,pub height:u32,pub dpi:u32,pub total:usize,pub bgra:Vec<u8>,pub hotspot:(i32,i32)}
impl Preview {
    pub fn logical_size(&self)->(f32,f32){let s=self.dpi as f32/96.;(self.width as f32/s,self.height as f32/s)}
    pub fn validate(&self,total:usize)->bool {
        let scale=self.dpi as f32/96.;let extent=total.min(3).saturating_sub(1)as f32*4.;
        self.width==((160.+extent)*scale).ceil()as u32&&self.height==((32.+extent)*scale).ceil()as u32
        &&self.hotspot==((12.*scale).round()as i32,(10.*scale).round()as i32)
        &&self.total==total&&(1..=1024).contains(&total)&&(96..=288).contains(&self.dpi)
        &&self.width<=504&&self.height<=120&&self.width>0&&self.height>0
        &&self.bgra.len()==self.width as usize*self.height as usize*4
        &&self.hotspot.0>=0&&self.hotspot.1>=0&&self.hotspot.0<self.width as i32&&self.hotspot.1<self.height as i32
    }
}
#[repr(C)]struct Header{size:u32,width:i32,height:i32,planes:u16,bits:u16,compression:u32,image_size:u32,x:i32,y:i32,used:u32,important:u32}
#[repr(C)]struct Info{header:Header,colors:[u32;1]}
#[repr(C)]struct Rect{left:i32,top:i32,right:i32,bottom:i32}
#[repr(C)]struct Size{x:i32,y:i32}
#[link(name="gdi32")]
unsafe extern "system" {
 fn CreateCompatibleDC(dc:Raw)->Raw;fn DeleteDC(dc:Raw)->i32;fn DeleteObject(o:Raw)->i32;
 fn CreateDIBSection(dc:Raw,info:*const Info,usage:u32,bits:*mut Raw,section:Raw,offset:u32)->Raw;
 fn SelectObject(dc:Raw,o:Raw)->Raw;
 fn CreateFontW(height:i32,width:i32,esc:i32,orientation:i32,weight:i32,italic:u32,underline:u32,strike:u32,charset:u32,out:u32,clip:u32,quality:u32,family:u32,face:*const u16)->Raw;
 fn SetTextColor(dc:Raw,color:u32)->u32;fn SetBkMode(dc:Raw,mode:i32)->i32;
 fn GetTextExtentPoint32W(dc:Raw,text:*const u16,len:i32,size:*mut Size)->i32;
 fn GdiFlush()->i32;
}
#[link(name="user32")]
unsafe extern "system"{fn DrawTextW(dc:Raw,text:*const u16,len:i32,rect:*mut Rect,format:u32)->i32;}
struct Dc(Raw);impl Drop for Dc{fn drop(&mut self){unsafe{DeleteDC(self.0);}}}
struct Object(Raw);impl Drop for Object{fn drop(&mut self){unsafe{DeleteObject(self.0);}}}
struct Selected{dc:Raw,old:Raw}impl Drop for Selected{fn drop(&mut self){unsafe{SelectObject(self.dc,self.old);}}}
fn select(dc:Raw,obj:Raw)->Result<Selected,String>{let old=unsafe{SelectObject(dc,obj)};if old.is_null()||old as isize == -1 {Err("Cannot select drag image object".into())}else{Ok(Selected{dc,old})}}
fn color(rgb:u32)->[u8;3]{[(rgb&255)as u8,((rgb>>8)&255)as u8,((rgb>>16)&255)as u8]}
fn blend(p:&mut[u8],c:[u8;3],a:u32){let da=p[3]as u32;let oa=a+(da*(255-a)+127)/255;for i in 0..3{let n=c[i]as u32*a+(p[i]as u32*da*(255-a)+127)/255;p[i]=if oa==0{0}else{((n+oa/2)/oa).min(255)as u8};}p[3]=oa as u8;}
fn rounded(out:&mut Preview,x:f32,y:f32,w:f32,h:f32,r:f32,c:[u8;3]){
 let s=out.dpi as f32/96.;let (x,y,w,h,r)=(x*s,y*s,w*s,h*s,r*s);
 for py in 0..out.height{for px in 0..out.width{
  let qx=(px as f32+0.5-x-w/2.).abs()-(w/2.-r);let qy=(py as f32+0.5-y-h/2.).abs()-(h/2.-r);
  let d=qx.max(0.).hypot(qy.max(0.))+qx.max(qy).min(0.)-r;
  let a=((0.5-d).clamp(0.,1.)*255.).round()as u32;if a>0{let at=((py*out.width+px)*4)as usize;blend(&mut out.bgra[at..at+4],c,a);}
 }}
}
fn text(out:&mut Preview,name:&str,rgb:u32)->Result<(),String>{
 let scale=out.dpi as f32/96.;let at=|x:f32|(x*scale).round()as i32;
 let info=Info{header:Header{size:40,width:out.width as i32,height:-(out.height as i32),planes:1,bits:32,compression:0,image_size:out.bgra.len()as u32,x:0,y:0,used:0,important:0},colors:[0]};
 let dc=Dc(unsafe{CreateCompatibleDC(std::ptr::null_mut())});if dc.0.is_null(){return Err("Cannot create drag text DC".into());}
 let mut pixels=std::ptr::null_mut();let bitmap=Object(unsafe{CreateDIBSection(dc.0,&info,0,&mut pixels,std::ptr::null_mut(),0)});
 if bitmap.0.is_null()||pixels.is_null(){return Err("Cannot create drag text bitmap".into());}
 let _bitmap_selected=select(dc.0,bitmap.0)?;
 let face:Vec<u16>="Segoe UI\0".encode_utf16().collect();
 let font=Object(unsafe{CreateFontW(-at(12.),0,0,0,400,0,0,0,1,0,0,4,0,face.as_ptr())});
 if font.0.is_null(){return Err("Cannot create drag text font".into());}let _font_selected=select(dc.0,font.0)?;
 let name:Vec<u16>=name.chars().take(1024).map(|c|if c.is_control(){' '}else{c}).collect::<String>().encode_utf16().collect();
 unsafe{std::ptr::copy_nonoverlapping(out.bgra.as_ptr(),pixels as *mut u8,out.bgra.len());SetBkMode(dc.0,1);SetTextColor(dc.0,((rgb&255)<<16)|(rgb&0xff00)|((rgb>>16)&255));}
 let mut right=at(150.);
 if out.total>1{
  let count:Vec<u16>=out.total.to_string().encode_utf16().collect();let mut size=Size{x:0,y:0};
  if unsafe{GetTextExtentPoint32W(dc.0,count.as_ptr(),count.len()as i32,&mut size)}==0{return Err("Cannot measure drag count".into());}
  let mut rect=Rect{left:right-size.x,top:0,right,bottom:at(32.)};
  if unsafe{DrawTextW(dc.0,count.as_ptr(),count.len()as i32,&mut rect,0x20|0x4|0x800)}==0{return Err("Cannot draw drag count".into());}
  right-=size.x+at(7.);
 }
 let mut rect=Rect{left:at(47.),top:0,right,bottom:at(32.)};
 if !name.is_empty()&&unsafe{DrawTextW(dc.0,name.as_ptr(),name.len()as i32,&mut rect,0x20|0x4|0x800|0x8000)}==0{return Err("Cannot draw drag filename".into());}
 unsafe{GdiFlush();}
 let drawn=unsafe{std::slice::from_raw_parts(pixels as *const u8,out.bgra.len())};
 // GDI does not preserve alpha. Text is confined to the opaque foreground;
 // retain the rasterizer's original alpha, including every antialiased edge.
 for (dst,src) in out.bgra.chunks_exact_mut(4).zip(drawn.chunks_exact(4)){dst[..3].copy_from_slice(&src[..3]);}
 Ok(())
}
/// Icon input is an existing embedded SVG's premultiplied RGBA, never foreign data.
pub fn compose(name:&str,total:usize,dpi:u32,panel:u32,border:u32,foreground:u32,icon:Option<(u32,u32,&[u8])>)->Result<Preview,String>{
 if !(1..=1024).contains(&total){return Err("Invalid preview item count".into());}
 let dpi=dpi.clamp(96,288);let s=dpi as f32/96.;let extent=(total.min(3)-1)as f32*4.;
 let width=((160.+extent)*s).ceil()as u32;let height=((32.+extent)*s).ceil()as u32;
 let mut image=Preview{width,height,dpi,total,bgra:vec![0;width as usize*height as usize*4],hotspot:((12.*s).round()as i32,(10.*s).round()as i32)};
 for layer in (0..total.min(3)).rev(){let d=layer as f32*4.;rounded(&mut image,d,d,160.,32.,16.,color(border));rounded(&mut image,d+1.,d+1.,158.,30.,15.,color(panel));}
 // Reserve the pointer side for a small grip; never hide the real icon/name.
 for x in [10.,14.] { for y in [10.,15.,20.] {
  rounded(&mut image,x-1.,y-1.,2.,2.,1.,color(foreground));
 }}
 text(&mut image,name,foreground)?;
 if let Some((w,h,pixels))=icon{
  if w==0||h==0||w>48||h>48||pixels.len()!=w as usize*h as usize*4{return Err("Invalid bounded preview icon".into());}
  let ox=(24.*s).round()as u32;let oy=(8.*s).round()as u32;
  for y in 0..h{for x in 0..w{if ox+x>=width||oy+y>=height{continue;}let si=((y*w+x)*4)as usize;let a=pixels[si+3]as u32;if a==0{continue;}
   let straight=|v:u8|((v as u32*255+a/2)/a).min(255)as u8;let c=[straight(pixels[si+2]),straight(pixels[si+1]),straight(pixels[si])];let di=(((oy+y)*width+ox+x)*4)as usize;blend(&mut image.bgra[di..di+4],c,a);
  }}
 }
 debug_assert!(image.validate(total));Ok(image)
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn layers_dimensions_hotspot_alpha_and_dpi_are_bounded(){for n in [1,2,3,4,1024]{for dpi in [96,120,144,192,288,960]{let p=compose("test.txt",n,dpi,0xffffff,0xd9e0e9,0x172238,None).unwrap();assert!(p.validate(n));let s=dpi.clamp(96,288)as f32/96.;assert_eq!(p.width,((160.+(n.min(3)-1)as f32*4.)*s).ceil()as u32);assert_eq!(&p.bgra[..4],&[0,0,0,0]);assert!(p.bgra.chunks_exact(4).any(|c|c[3]>0&&c[3]<255&&c[0]>c[3]));}}}
 #[test]fn unicode_long_names_and_count_change_pixels_without_changing_geometry(){let a=compose("中文报告😀非常长的文件名重复重复重复.txt",4,144,0xffffff,0xd9e0e9,0x172238,None).unwrap();let b=compose("ALL11-drag-1.txt",4,144,0xffffff,0xd9e0e9,0x172238,None).unwrap();assert_eq!((a.width,a.height),(b.width,b.height));assert_ne!(a.bgra,b.bgra);let c=compose("ALL11-drag-1.txt",99,144,0xffffff,0xd9e0e9,0x172238,None).unwrap();assert_ne!(b.bgra,c.bgra);}
 #[test]fn construction_latency_is_recorded_without_per_frame_work(){let mut durations=Vec::new();for _ in 0..30{let start=std::time::Instant::now();let p=compose("中文文件名-ALL11.txt",4,144,0xffffff,0xd9e0e9,0x172238,None).unwrap();assert!(p.validate(4));durations.push(start.elapsed().as_micros());}let cold=durations[0];durations.sort();println!("preview_compose_us first={cold} median={} p95={} max={}",durations[15],durations[28],durations[29]);}
 #[test]fn altered_dimensions_hotspot_and_count_are_rejected(){let p=compose("file.txt",4,144,0xffffff,0xd9e0e9,0x172238,None).unwrap();let mut q=p.clone();q.hotspot.0+=1;assert!(!q.validate(4));let mut q=p.clone();q.width-=1;assert!(!q.validate(4));assert!(!p.validate(3));}
 #[test]fn malformed_input_is_rejected(){assert!(compose("",0,96,0,0,0,None).is_err());assert!(compose("",1025,96,0,0,0,None).is_err());assert!(compose("",1,96,0,0,0,Some((49,1,&[0;196]))).is_err());assert!(compose("",1,96,0,0,0,Some((1,1,&[]))).is_err());}
}

#[cfg(test)] mod grip_tests {
 use super::*;
 fn pixel(p:&Preview,x:u32,y:u32)->&[u8]{let at=((y*p.width+x)*4)as usize;&p.bgra[at..at+4]}
 #[test] fn grip_reserves_pointer_side_and_icon_moves_right_at_every_dpi(){
  for dpi in [96,120,144,192,288] {
   let scale=dpi as f32/96.;
   let p=compose("",1,dpi,0xffffff,0xd9e0e9,0x172238,Some((1,1,&[255,0,0,255]))).unwrap();
   assert!(p.validate(1));
   assert_eq!(pixel(&p,(24.*scale).round()as u32,(8.*scale).round()as u32),&[0,0,255,255]);
   assert_ne!(&pixel(&p,(10.*scale).floor()as u32,(10.*scale).floor()as u32)[..3],&[255,255,255]);
   assert_eq!(p.hotspot,((12.*scale).round()as i32,(10.*scale).round()as i32));
  }
 }
 #[test] fn grip_does_not_change_layer_cap_or_foreground_opacity(){
  for total in [1,2,3,4,1024] {
   let p=compose("",total,96,0xffffff,0xd9e0e9,0x172238,None).unwrap();
   assert_eq!((p.width,p.height),(160+4*(total.min(3)-1)as u32,32+4*(total.min(3)-1)as u32));
   assert_eq!(pixel(&p,80,16)[3],255);
  }
 }
}
