//! One admitted visible-region raster; bounded worker requests never clear base.
use super::{PreviewWindow,PaneMode};
use fm_application::image_preview as service;
use fm_contracts::Cancel;
use gpui::{prelude::*,*};
use std::{cell::RefCell,rc::Rc,sync::Arc,time::Duration};
#[derive(Clone)]pub(super)struct Cached{pub view:service::View,pub image:Arc<RenderImage>,pub bytes:usize}
#[derive(Default)]pub(super)struct Layer{
 pub ready:Option<Cached>,pub base_covers_view:bool,pub wanted:Option<service::View>,pub viewport:Option<(f32,f32,f32)>,pub plan_error:Option<String>,
}
pub(super)struct Host{
 pub source:Option<service::Source>,pub fit:bool,pub layer:Rc<RefCell<Layer>>,pub force:bool,
 pending:Option<(u64,service::View,Cancel)>,task:Option<Task<()>>,next:u64,last_failure:Option<(service::View,String)>,
}
impl Default for Host{fn default()->Self{Self{source:None,fit:true,layer:Default::default(),force:false,pending:None,task:None,next:0,last_failure:None}}}
impl Host{
 pub fn cancel_pending(&mut self){if let Some((_,_,cancel))=self.pending.take(){cancel.cancel();}self.task=None;}
 pub fn cancel(&mut self){self.cancel_pending();self.layer.borrow_mut().wanted=None;}
 pub fn clear(&mut self,cx:&mut App){self.cancel();let old=self.layer.borrow_mut().ready.take();if let Some(old)=old{cx.drop_image(old.image,None);}*self.layer.borrow_mut()=Layer::default();self.source=None;self.fit=true;self.last_failure=None;self.force=false;}
 pub fn bytes(&self)->usize{self.layer.borrow().ready.as_ref().map_or(0,|r|r.bytes)}
 pub fn current(&self)->bool{let layer=self.layer.borrow();layer.base_covers_view || layer.wanted.as_ref().is_some_and(|view|layer.ready.as_ref().is_some_and(|r|&r.view==view))}
 pub fn status(&self)->Option<String>{if let Some(error)=self.layer.borrow().plan_error.clone(){Some(error)}else if let Some((_,error))=&self.last_failure{Some(fm_settings::localization::format("细节读取失败：{error}", &[("error", error.to_string())]))}else if self.pending.is_some(){Some(fm_settings::localization::tr("正在读取细节").into())}else{None}}
}
impl Drop for Host{fn drop(&mut self){self.cancel_pending();}}
impl PreviewWindow{
 pub(super)fn bind_image_source(&mut self,source:Option<service::Source>,cx:&mut Context<Self>){
  if self.image_detail.source==source{return;}
  self.image_detail.clear(cx);self.image_detail.source=source;self.image_zoom=1.;self.image_pan.borrow_mut().reset();
  if let Some(source)=&self.image_detail.source{super::record(serde_json::json!({"event":"image_source_bound","file":self.file,"source":source,"generation":self.load_generation}));}
 }
 pub(super)fn image_actual_zoom(&self)->f32{
  let Some((width_px, height_px)) = self.image_pixel_dimensions() else { return self.image_zoom; };
  if !self.image_detail.fit{return self.image_zoom;}
  let viewport=self.image_detail.layer.borrow().viewport.or_else(||self.pdf_viewport.map(|v|(v.width,v.height,v.scale)));
  viewport.map_or(1.,|(width,height,dpi)|((width*dpi/width_px as f32).min(height*dpi/height_px as f32)).min(1.).max(0.000001))
 }
 pub(super)fn image_min_zoom(&self)->f32{
  let Some((width_px, height_px)) = self.image_pixel_dimensions() else { return 0.25; };
  self.image_detail.layer.borrow().viewport.map_or(0.001,|(width,height,dpi)|((width*dpi/width_px as f32).min(height*dpi/height_px as f32)/16.).clamp(0.000001,0.01))
 }
 pub(super) fn image_pixel_dimensions(&self) -> Option<(u32, u32)> {
    if self.image_animated { return None; }
    if let Some(source) = &self.image_detail.source { return Some((source.width, source.height)); }
    let raster = self.image.as_ref()?.size(0);
    let dimensions = (raster.width.0 as u32, raster.height.0 as u32);
    (super::information_card::image_dimensions(&self.text)? == dimensions).then_some(dimensions)
 }
 pub(super)fn cancel_image_detail(&mut self){self.image_detail.cancel();}
 pub(super)fn clear_image_detail(&mut self,cx:&mut App){self.image_detail.clear(cx);}
 pub(super)fn image_source_caption(&self)->Option<(String,String)>{
  let source=self.image_detail.source.as_ref()?;
  let size=if source.bytes>=1024*1024{format!("{:.2} MiB",source.bytes as f64/(1024.*1024.))}else if source.bytes>=1024{format!("{:.1} KiB",source.bytes as f64/1024.)}else{format!("{} B",source.bytes)};
  let mut visible=format!("{} × {} · {size}",source.width,source.height);let mut accessible=format!("{} × {} · {} B · {size}",source.width,source.height,source.bytes);
  if let Some(status)=self.image_detail.status(){visible.push_str(" · ");visible.push_str(&status);accessible.push_str(" · ");accessible.push_str(&status);}
  Some((visible,accessible))
 }
 pub(super)fn request_image_detail(&mut self,view:service::View,cx:&mut Context<Self>){
  if self.mode!=PaneMode::Preview||!self.available||self.image_detail.source.as_ref()!=Some(&view.source)||self.file!=view.source.file{return;}
  let whole_image = view.region.x == 0 && view.region.y == 0
   && view.region.width == view.source.width && view.region.height == view.source.height;
  let base_covers_view = whole_image && self.image.as_ref().is_some_and(|image| {
   let raster = image.size(0);
   raster.width.0 as u32 >= view.width && raster.height.0 as u32 >= view.height
  });
  self.image_detail.layer.borrow_mut().base_covers_view = base_covers_view;
  if base_covers_view {
   self.image_detail.cancel_pending();
   self.image_detail.last_failure = None;
   self.image_detail.force = false;
   return;
  }
  if self.image_detail.pending.as_ref().is_some_and(|(_,old,_)|old==&view){return;}
  if !self.image_detail.force&&(self.image_detail.layer.borrow().ready.as_ref().is_some_and(|r|r.view==view)||self.image_detail.last_failure.as_ref().is_some_and(|(old,_)|old==&view)){return;}
  self.image_detail.cancel_pending();self.image_detail.next=self.image_detail.next.wrapping_add(1);let id=self.image_detail.next;let cancel=Cancel::default();
  self.image_detail.force=false;self.image_detail.last_failure=None;self.image_detail.pending=Some((id,view.clone(),cancel.clone()));
  let generation=self.load_generation;let file=self.file.clone();let executor=cx.background_executor().clone();
  super::record(serde_json::json!({"event":"image_region_queued","file":file,"generation":generation,"request":id,"view":view,"retained_pixel_bytes":self.image_detail.bytes()}));
  self.image_detail.task=Some(cx.spawn(async move|owner,cx|{
   Timer::after(Duration::from_millis(80)).await;
   let live=owner.update(cx,|s,_|s.available&&s.mode==PaneMode::Preview&&s.load_generation==generation&&s.file==file&&s.image_detail.pending.as_ref().is_some_and(|(request,_,_)|*request==id)).unwrap_or(false);
   if !live||cancel.is_cancelled(){return;}
   let worker_view=view.clone();let worker_file=file.clone();let worker_cancel=cancel.clone();
   let task=executor.spawn(async move{
    service::render(&worker_view,&worker_cancel,&mut|metrics|crate::record(serde_json::json!({"event":"decoder_resources","host":"image-region","file":worker_file,"generation":generation,"request":id,"view":worker_view,"metrics":metrics})))
   });
   let result=task.await;
   let _=owner.update(cx,|s,cx|{
    let live=s.available&&s.mode==PaneMode::Preview&&s.load_generation==generation&&s.file==file&&s.image_detail.pending.as_ref().is_some_and(|(request,_,_)|*request==id)&&s.image_detail.layer.borrow().wanted.as_ref()==Some(&view);
    if !live{super::record(serde_json::json!({"event":"image_region_result","file":file,"generation":generation,"request":id,"accepted":false,"reason":"obsolete binding or viewport"}));return;}
    s.image_detail.pending=None;
    match result{
     Ok(frame)=>{
      let bytes=frame.pixels.bgra.len();let base=s.image.as_ref().map_or(0,|image|{let size=image.size(0);(size.width.0 as usize).saturating_mul(size.height.0 as usize).saturating_mul(4)});let text=s.text.clone();
      if !s.retain_content(&text,None,base.saturating_add(bytes).saturating_add(view.source.file.path.as_os_str().len()*4)){
       s.image_detail.last_failure=Some((view.clone(),fm_settings::localization::tr("细节缓存预算不足").into()));super::record(serde_json::json!({"event":"image_region_result","file":file,"generation":generation,"request":id,"accepted":false,"reason":"retention budget","bytes":bytes}));cx.notify();return;
      }
      let image=super::render_image(frame.pixels);let cached=Cached{view:view.clone(),image,bytes};let old=s.image_detail.layer.borrow_mut().ready.replace(cached);if let Some(old)=old{cx.drop_image(old.image,None);}
      super::record(serde_json::json!({"event":"image_region_result","file":file,"generation":generation,"request":id,"accepted":true,"view":view,"retained_pixel_bytes":bytes,"base_pixel_bytes":base,"transient_pixel_byte_bound":service::model::MAX_OUTPUT_BYTES*2+base,"process_read_bytes_delta":frame.process_read_bytes}));
     }
     Err(error)=>{
      let changed=service::source_changed(&error);let message=error.to_string();s.image_detail.last_failure=Some((view.clone(),message.clone()));
      super::record(serde_json::json!({"event":"image_region_result","file":file,"generation":generation,"request":id,"accepted":false,"source_changed":changed,"error":message}));
      if changed{s.clear_image_detail(cx);s.clear_image(cx);s.capture(file.clone(),cx);}
     }
    }
    cx.notify();
   });
  }));cx.notify();
 }
}
