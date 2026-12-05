//! Pointer-only repair: exact final previous image + clipped replay.
//! All model, scene, window-size, device, animated-surface and unsupported cases use
//! the original full redraw. No swap-chain buffer persistence is assumed.
use super::*;
pub(super) struct Cache {
 pub(super) snap: ID3D11Texture2D, pub(super) scissor: ID3D11RasterizerState,
 pub(super) context:ID3D11DeviceContext1, epoch:u64, hot:Vec<bool>
}
pub(super) struct Observation {
    epoch: u64,
    hot: Vec<bool>,
}
fn enabled()->bool{static ON:OnceLock<bool>=OnceLock::new();*ON.get_or_init(||!std::env::var_os("FILESMATE_HOVER_DAMAGE").is_some_and(|v|v=="0"))}
impl Cache {
 fn new(d:&DirectXRendererDevices, back:&ID3D11Texture2D)->Option<Self>{
  let context=d.device_context.cast::<ID3D11DeviceContext1>().ok()?;
  let mut caps=D3D11_FEATURE_DATA_D3D11_OPTIONS::default();
  unsafe{d.device.CheckFeatureSupport(D3D11_FEATURE_D3D11_OPTIONS,(&mut caps as *mut D3D11_FEATURE_DATA_D3D11_OPTIONS).cast(),
      std::mem::size_of_val(&caps) as u32).ok()?;}
  if !caps.ClearView.as_bool(){return None;}
  let mut desc=D3D11_TEXTURE2D_DESC::default();unsafe{back.GetDesc(&mut desc);}
  if desc.Width as u64*desc.Height as u64>8_400_000 || desc.SampleDesc.Count!=1 {return None;}
  desc.BindFlags=0;desc.MiscFlags=0;desc.CPUAccessFlags=0;desc.Usage=D3D11_USAGE_DEFAULT;
  let mut snap=None;unsafe{d.device.CreateTexture2D(&desc,None,Some(&mut snap)).ok()?;}
  Some(Self{snap:snap?,scissor:make_rasterizer_state(&d.device,true).ok()?,context,epoch:0,hot:Vec::new()})
 }
}
pub(super) fn touches(b:Bounds<ScaledPixels>,r:RECT)->bool{
 b.left().0<r.right as f32+1. && b.top().0<r.bottom as f32+1. && b.right().0>r.left as f32-1. && b.bottom().0>r.top as f32-1.
}
impl DirectXRenderer{
 pub(super) fn hover_damage_prepare(&mut self,s:&Scene)->Option<RECT>{
  if !enabled() || !s.can_repair_hover() {
      self.hover_cache = None;
      self.previous_hover = None;
      return None;
  }
  if self.hover_cache.as_ref().is_some_and(|cache| cache.epoch != s.damage_epoch) {
      self.hover_cache = None;
  }
  if self.hover_cache_denied{return None;}
  let res=self.resources.as_ref()?;
  if self.hover_cache.is_none() {
      // Startup and structural redraws need no full-window copy. Allocate a
      // snapshot only once the same scene receives an actual hover repaint.
      if self.previous_hover.as_ref().is_some_and(|prior| {
          prior.epoch == s.damage_epoch && s.hover_damage(&prior.hot).is_some()
      }) {
          self.hover_cache = Cache::new(&self.devices, res.render_target.as_ref()?);
          self.hover_cache_denied = self.hover_cache.is_none();
          self.previous_hover = None;
      }
      // A new texture has no valid pixels until the full frame below finishes.
      return None;
  }
  let c=self.hover_cache.as_ref()?;if c.epoch!=s.damage_epoch{return None;}
  let b=s.hover_damage(&c.hot)?;let w=res.width as i32;let h=res.height as i32;
  // Expand outward for anti-aliasing, clamp to the actual render texture.
  let r=RECT{left:(b.left().0.floor() as i32-2).clamp(0,w),top:(b.top().0.floor() as i32-2).clamp(0,h),
   right:(b.right().0.ceil() as i32+2).clamp(0,w),bottom:(b.bottom().0.ceil() as i32+2).clamp(0,h)};
  if r.right<=r.left || r.bottom<=r.top || (r.right-r.left) as i64*(r.bottom-r.top) as i64>i64::from(w)*i64::from(h)*2/3{return None;}
  Some(r)
 }
 pub(super) fn remember_hover_frame(&mut self,s:&Scene,r:Option<RECT>){
  let Some(c)=self.hover_cache.as_mut() else {
      if enabled() && !self.hover_cache_denied && s.can_repair_hover() {
          self.previous_hover = Some(Observation { epoch: s.damage_epoch, hot: s.hover_state() });
      }
      return;
  };
  let Some(back)=self.resources.as_ref().and_then(|x|x.render_target.as_ref()) else{c.epoch=0;return;};
  let dc=&self.devices.device_context;
  unsafe {dc.OMSetRenderTargets(None,None);
   if let Some(r)=r{
    let b=D3D11_BOX{left:r.left as u32,top:r.top as u32,front:0,right:r.right as u32,bottom:r.bottom as u32,back:1};
    dc.CopySubresourceRegion(&c.snap,0,b.left,b.top,0,back,0,Some(&b));
   }else{dc.CopyResource(&c.snap,back);}
  }
  c.hot=s.hover_state();c.epoch=s.damage_epoch;
 }
}
