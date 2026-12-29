//! Right Inspector fit raster over the same bounded/versioned region service.
use crate::*;
use fm_application::image_preview as service;
use preview_window::{image_pan as pan,image_wheel as wheel};
use std::{cell::RefCell,rc::Rc,sync::Arc};
mod model;
#[derive(Clone)]struct Cached{view:service::View,image:Arc<RenderImage>,bytes:usize}
#[derive(Default)]struct Plan{base_covers_view:bool,wanted:Option<service::View>,layout:Option<model::Layout>,error:Option<String>}
pub(super)struct State{
 pub source:Option<service::Source>,ticket:Option<Ticket>,epoch:u64,next:u64,zoom:Option<f32>,pan:Rc<RefCell<pan::State>>,
 plan:Rc<RefCell<Plan>>,ready:Option<Cached>,pending:Option<(u64,service::View,Cancel)>,task:Option<Task<()>>,failed:Option<service::View>,pub base_bytes:usize,
}
impl Default for State{fn default()->Self{Self{source:None,ticket:None,epoch:next(),next:0,zoom:None,pan:Default::default(),plan:Default::default(),ready:None,pending:None,task:None,failed:None,base_bytes:0}}}
impl State{
 fn cancel(&mut self){if let Some((_,_,c))=self.pending.take(){c.cancel();}self.task=None;}
 pub(super)fn clear(&mut self,cx:&mut App){self.cancel();if let Some(old)=self.ready.take(){cx.drop_image(old.image,None);}self.source=None;self.ticket=None;self.epoch=next();self.zoom=None;self.pan=Default::default();self.plan=Default::default();self.failed=None;self.base_bytes=0;}
 fn current(&self)->bool{let p=self.plan.borrow();p.base_covers_view||self.ready.as_ref().is_some_and(|r|p.wanted.as_ref()==Some(&r.view))}
}
impl Drop for State{fn drop(&mut self){self.cancel();}}
pub(super)fn bind(tab:&mut Tab,source:Option<service::Source>,ticket:Ticket,base_bytes:usize,cx:&mut App){
 let state=&mut tab.inspector_pdf.image;
 if state.source!=source||state.ticket!=Some(ticket){state.clear(cx);state.source=source;state.ticket=Some(ticket);}
 state.base_bytes=base_bytes;
}
fn live(s:&Browser,session:u64,ticket:Ticket,source:&service::Source)->bool{
 let tab=&s.tabs[s.active];super::shared_inspector::show(s)&&tab.preview_mode==preview_window::PaneMode::Preview&&!tab.sleeping&&!tab.unavailable&&tab.navigation_frame.is_none()
 &&tab.session.id==session&&tab.session.accepts(ticket)&&tab.panes.inspector_request.ticket()==Some(ticket)
 &&tab.primary.as_ref().is_some_and(|(_,file)|file==&source.file)
 &&tab.panes.inspector_request.entry.as_ref().is_some_and(|e|e.file==source.file)
 &&super::inspector_pdf::owner_matches(tab,&s.selected_file)&&tab.inspector_pdf.admitted
}
fn request(s:&mut Browser,session:u64,epoch:u64,ticket:Ticket,view:service::View,cx:&mut Context<Browser>){
 if !live(s,session,ticket,&view.source){return;}
 let covered = s.tabs[s.active].image.as_ref().is_some_and(|base| {
  let raster = base.size(0);
  view.covered_by_fit(raster.width.0 as u32, raster.height.0 as u32)
 });
 let state=&mut s.tabs[s.active].inspector_pdf.image;
 if state.epoch!=epoch||state.source.as_ref()!=Some(&view.source)||state.plan.borrow().wanted.as_ref()!=Some(&view){return;}
 state.plan.borrow_mut().base_covers_view = covered;
 if covered {
  state.cancel();
  state.failed = None;
  if let Some(old) = state.ready.take() { cx.drop_image(old.image,None); }
  record(serde_json::json!({"event":"inspector_image_reused","session":session,"ticket":ticket,"epoch":epoch,"view":view,"base_pixel_bytes":state.base_bytes}));
  cx.notify();
  return;
 }
 if state.pending.as_ref().is_some_and(|(_,old,_)|old==&view)||state.ready.as_ref().is_some_and(|r|r.view==view)||state.failed.as_ref()==Some(&view){return;}
 state.cancel();state.next=state.next.wrapping_add(1);let id=state.next;let cancel=Cancel::default();state.pending=Some((id,view.clone(),cancel.clone()));state.failed=None;state.plan.borrow_mut().error=None;let executor=cx.background_executor().clone();
 record(serde_json::json!({"event":"inspector_image_queued","session":session,"ticket":ticket,"epoch":epoch,"request":id,"view":view,"old_cache_bytes":state.ready.as_ref().map_or(0,|r|r.bytes)}));
 state.task=Some(cx.spawn(async move|owner,cx|{
  Timer::after(Duration::from_millis(80)).await;
  let valid=owner.update(cx,|s,_|live(s,session,ticket,&view.source)&&s.tabs[s.active].inspector_pdf.image.epoch==epoch&&s.tabs[s.active].inspector_pdf.image.pending.as_ref().is_some_and(|(old,_,_)|*old==id)).unwrap_or(false);
  if !valid||cancel.is_cancelled(){return;}
  let worker_view=view.clone();let worker_cancel=cancel.clone();
  let result=executor.spawn(async move{service::render(&worker_view,&worker_cancel,&mut|metrics|crate::record(serde_json::json!({"event":"decoder_resources","host":"inspector-image-region","session":session,"ticket":ticket,"epoch":epoch,"request":id,"view":worker_view,"metrics":metrics})))}).await;
  let _=owner.update(cx,|s,cx|{
   let valid=live(s,session,ticket,&view.source)&&s.tabs[s.active].inspector_pdf.image.epoch==epoch
    &&s.tabs[s.active].inspector_pdf.image.pending.as_ref().is_some_and(|(old,_,_)|*old==id)
    &&s.tabs[s.active].inspector_pdf.image.plan.borrow().wanted.as_ref()==Some(&view);
   if !valid{record(serde_json::json!({"event":"inspector_image_result","session":session,"ticket":ticket,"epoch":epoch,"request":id,"accepted":false,"reason":"obsolete source/ticket/view/owner"}));return;}
   s.tabs[s.active].inspector_pdf.image.pending=None;
   match result{
    Ok(frame)=>{
     let bytes=frame.pixels.bgra.len();if !super::inspector_pdf::retain_image_region(&mut s.tabs[s.active],bytes){
      let state=&mut s.tabs[s.active].inspector_pdf.image;state.failed=Some(view.clone());state.plan.borrow_mut().error=Some(fm_settings::localization::tr("preview.retention_budget").into());record(serde_json::json!({"event":"inspector_image_result","session":session,"request":id,"accepted":false,"reason":"retention budget","bytes":bytes}));cx.notify();return;
     }
     let image=preview_window::render_image(frame.pixels);let state=&mut s.tabs[s.active].inspector_pdf.image;let old=state.ready.replace(Cached{view:view.clone(),image,bytes});if let Some(old)=old{cx.drop_image(old.image,None);}state.plan.borrow_mut().error=None;
     record(serde_json::json!({"event":"inspector_image_result","session":session,"ticket":ticket,"epoch":epoch,"request":id,"accepted":true,"view":view,"retained_pixel_bytes":bytes,"base_pixel_bytes":state.base_bytes,"process_read_bytes_delta":frame.process_read_bytes,"mode":"viewport-zoom"}));
    }
    Err(error)=>{
     let changed=service::source_changed(&error);let message=error.to_string();let state=&mut s.tabs[s.active].inspector_pdf.image;state.failed=Some(view.clone());state.plan.borrow_mut().error=Some(message.clone());record(serde_json::json!({"event":"inspector_image_result","session":session,"ticket":ticket,"epoch":epoch,"request":id,"accepted":false,"source_changed":changed,"error":message}));
     if changed{super::inspector_pdf::reload_image(s,cx);}
    }
   }cx.notify();
  });
 }));cx.notify();
}
fn wheel_input(s:&mut Browser,session:u64,epoch:u64,ticket:Ticket,source:&service::Source,event:&ScrollWheelEvent,bounds:Bounds<Pixels>,cx:&mut Context<Browser>){
 if !live(s,session,ticket,source){return;}
 let state=&mut s.tabs[s.active].inspector_pdf.image;if state.epoch!=epoch{return;}
 let Some(layout)=state.plan.borrow().layout else{return;};let Some(minimum)=wheel::minimum([source.width,source.height],layout.viewport,layout.dpi)else{return;};
 let delta=event.delta.pixel_delta(px(40.));let m=event.modifiers;
 let Some(zoom)=wheel::target(layout.zoom,minimum,16.,[f32::from(delta.x),f32::from(delta.y)],wheel::Modifiers{control:m.control,alt:m.alt,shift:m.shift,platform:m.platform})else{return;};
 cx.stop_propagation();if (zoom-layout.zoom).abs()<f32::EPSILON{return;}
 state.pan.borrow_mut().zoom_at(pan::Point{x:f32::from(event.position.x-bounds.left()),y:f32::from(event.position.y-bounds.top())},zoom);
 state.zoom=Some(zoom);state.cancel();state.failed=None;state.plan.borrow_mut().wanted=None;cx.notify();
}
fn pan_move(s:&mut Browser,session:u64,epoch:u64,ticket:Ticket,source:&service::Source,point:pan::Point,left:bool,end:bool,cx:&mut Context<Browser>){
 if !live(s,session,ticket,source){return;}let state=&mut s.tabs[s.active].inspector_pdf.image;if state.epoch!=epoch{return;}
 let changed=state.pan.borrow_mut().move_to(point,left);if end{state.pan.borrow_mut().cancel_drag();}
 if changed{state.cancel();state.failed=None;state.plan.borrow_mut().wanted=None;cx.notify();}
}
pub(super)fn body(s:&mut Browser,frame:&semantic::Frame,cx:&mut Context<Browser>)->Option<AnyElement>{
 let tab=&s.tabs[s.active];let state=&tab.inspector_pdf.image;let source=state.source.clone()?;let ticket=state.ticket?;let session=tab.session.id;
 if !live(s,session,ticket,&source){return None;}let base=tab.image.clone()?;let epoch=state.epoch;let plan=state.plan.clone();let measure_plan=plan.clone();let owner=cx.entity().downgrade();let source_layout=source.clone();let t=s.theme.read(cx).clone();
 let error=plan.borrow().error.clone();let cached=state.ready.as_ref().filter(|r|r.view.source==source).cloned();let scale_label=state.zoom.map_or_else(||fm_settings::localization::tr("适应").to_owned(),|zoom|format!("{:.1}%",zoom*100.));
 let picture_label=fm_settings::localization::format("图片预览 · {scale_label} · {} × {} · {}", &[("scale_label", scale_label.to_string()), ("0", (source.width).to_string()), ("1", (source.height).to_string()), ("2", (if state.current(){fm_settings::localization::tr("细节已就绪")}else if error.is_some(){fm_settings::localization::tr("细节受限")}else{fm_settings::localization::tr("细节读取中")}).to_string())]);
 let bytes=if source.bytes>=1048576{format!("{:.2} MiB",source.bytes as f64/1048576.)}else if source.bytes>=1024{format!("{:.1} KiB",source.bytes as f64/1024.)}else{format!("{} B",source.bytes)};
 let metadata=format!("{scale_label} · {} × {} · {bytes}{}",source.width,source.height,if error.is_some(){format!(" · {}",fm_settings::localization::tr("细节受限"))}else{String::new()});let accessible=format!("{metadata} · {} B{}",source.bytes,error.as_ref().map_or_else(String::new,|e|format!(" · {e}")));
 let bounds=Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));let measure_bounds=bounds.clone();let wheel_bounds=bounds.clone();let down_bounds=bounds.clone();
 let wheel_source=source.clone();let down_source=source.clone();let paint_source=source.clone();let layout_pan=state.pan.clone();let paint_pan=state.pan.clone();let requested_zoom=state.zoom;
 let paint_owner=owner.clone();
 let content=div().id("inspector-image-viewport").relative().flex_1().min_w_0().min_h_0().w_full().overflow_hidden()
 .on_scroll_wheel(cx.listener(move|s,event:&ScrollWheelEvent,_,cx|wheel_input(s,session,epoch,ticket,&wheel_source,event,wheel_bounds.get(),cx)))
 .on_mouse_down(MouseButton::Left,cx.listener(move|s,event:&MouseDownEvent,_,cx|{
  if !live(s,session,ticket,&down_source){return;}let state=&mut s.tabs[s.active].inspector_pdf.image;if state.epoch!=epoch{return;}let b=down_bounds.get();
  if state.pan.borrow_mut().begin(pan::Point{x:f32::from(event.position.x-b.left()),y:f32::from(event.position.y-b.top())}){cx.stop_propagation();}
 }))
 .child(canvas(move|b,w,cx|{
  measure_bounds.set(b);let viewport=[f32::from(b.size.width),f32::from(b.size.height)];let dpi=w.scale_factor();let fit=model::fit([source_layout.width,source_layout.height],viewport,dpi)?;let zoom=requested_zoom.unwrap_or(fit.zoom);
  let(mut g,_)=layout_pan.borrow_mut().layout_native(pan::Size{width:viewport[0],height:viewport[1]},pan::Size{width:source_layout.width as f32,height:source_layout.height as f32},zoom,dpi)?;
  if (zoom-1.).abs()<0.00001{let origin=pan::Point{x:pan::device_origin(f32::from(b.left())+g.origin.x,dpi)-f32::from(b.left()),y:pan::device_origin(f32::from(b.top())+g.origin.y,dpi)-f32::from(b.top())};if let Some(snapped)=layout_pan.borrow_mut().snap_origin(origin){g=snapped;}}
  let layout=model::Layout{viewport,output:[(g.image.width*dpi).round().max(1.)as u32,(g.image.height*dpi).round().max(1.)as u32],origin:[g.origin.x,g.origin.y],zoom,dpi};
  let mut p=measure_plan.borrow_mut();let layout_changed=p.layout!=Some(layout);p.layout=Some(layout);
  if layout_changed{record(serde_json::json!({"event":"inspector_image_layout","session":session,"ticket":ticket,"epoch":epoch,"file":source_layout.file,"source_size":[source_layout.width,source_layout.height],"viewport":viewport,"dpi":dpi,"zoom_actual":zoom,"origin":layout.origin,"mode":"viewport-zoom"}));}
  match service::visible(&source_layout,viewport,layout.origin,zoom,dpi){
   Ok(view)=>{let changed=p.wanted.as_ref()!=Some(&view);if changed{p.wanted=Some(view.clone());}p.error=None;drop(p);if changed{let owner=owner.clone();cx.defer(move|cx|{let _=owner.update(cx,|s,cx|request(s,session,epoch,ticket,view,cx));});}}
   Err(error)=>{let message=error.to_string();let changed=p.error.as_ref()!=Some(&message);p.wanted=None;p.base_covers_view=false;p.error=Some(message);drop(p);if changed{let owner=owner.clone();cx.defer(move|cx|{let _=owner.update(cx,|_,cx|cx.notify());});}}
  }
  Some((b,g,zoom,dpi))
 },move|_,geometry,w,_|{
  let Some((b,g,zoom,dpi))=geometry.as_ref().copied()else{return;};
  let moving=paint_pan.clone();let moving_source=paint_source.clone();let moving_owner=paint_owner.clone();
  w.on_mouse_event(move|event:&MouseMoveEvent,phase,_,cx|{if phase!=DispatchPhase::Capture||!moving.borrow().dragging(){return;}let p=pan::Point{x:f32::from(event.position.x-b.left()),y:f32::from(event.position.y-b.top())};let _=moving_owner.update(cx,|s,cx|pan_move(s,session,epoch,ticket,&moving_source,p,event.pressed_button==Some(MouseButton::Left),false,cx));});
  let ending=paint_pan.clone();let ending_source=paint_source.clone();let ending_owner=paint_owner.clone();
  w.on_mouse_event(move|event:&MouseUpEvent,phase,_,cx|{if phase!=DispatchPhase::Capture||event.button!=MouseButton::Left||!ending.borrow().dragging(){return;}let p=pan::Point{x:f32::from(event.position.x-b.left()),y:f32::from(event.position.y-b.top())};let _=ending_owner.update(cx,|s,cx|pan_move(s,session,epoch,ticket,&ending_source,p,true,true,cx));});
  let painted=Bounds::new(point(b.left()+px(g.origin.x),b.top()+px(g.origin.y)),size(px(g.image.width),px(g.image.height)));
  if let Some(cached)=&cached{
   let region=cached.view.region;let scale=zoom/dpi;let mut tile=Bounds::new(point(painted.left()+px(region.x as f32*scale),painted.top()+px(region.y as f32*scale)),size(px(region.width as f32*scale),px(region.height as f32*scale)));
   if (zoom-1.).abs()<0.00001{tile=Bounds::new(point(px(pan::device_origin(f32::from(tile.left()),dpi)),px(pan::device_origin(f32::from(tile.top()),dpi))),size(px(pan::device_extent(region.width,dpi)),px(pan::device_extent(region.height,dpi))));}
   // Region and fallback never alpha-composite the same source area twice.
   let strips=[Bounds::new(painted.origin,size(painted.size.width,tile.top()-painted.top())),Bounds::new(point(painted.left(),tile.bottom()),size(painted.size.width,painted.bottom()-tile.bottom())),Bounds::new(point(painted.left(),tile.top()),size(tile.left()-painted.left(),tile.size.height)),Bounds::new(point(tile.right(),tile.top()),size(painted.right()-tile.right(),tile.size.height))];
   for strip in strips{if strip.size.width>px(0.)&&strip.size.height>px(0.){w.with_content_mask(Some(ContentMask{bounds:strip}),|w|{let _=w.paint_image(painted,Corners::default(),base.clone(),0,false);});}}
   let _=w.paint_image(tile,Corners::default(),cached.image.clone(),0,false);
  }else{let _=w.paint_image(painted,Corners::default(),base.clone(),0,false);}
 }).size_full());
 let muted = preview_window::markdown_view::colors::readable(t.muted, t.raised, 4.5);
 let zoom_step = |delta_factor: f32, source_z: service::Source| {
  cx.listener(move |s, _: &ClickEvent, _, cx| {
   if !live(s, session, ticket, &source_z) { return; }
   let state = &mut s.tabs[s.active].inspector_pdf.image;
   if state.epoch != epoch { return; }
   let Some(layout) = state.plan.borrow().layout else { return; };
   let Some(minimum) = wheel::minimum([source_z.width, source_z.height], layout.viewport, layout.dpi) else { return; };
   let next = (layout.zoom * delta_factor).clamp(minimum, 16.);
   state.pan.borrow_mut().zoom_at(
    pan::Point { x: layout.viewport[0] * 0.5, y: layout.viewport[1] * 0.5 },
    next,
   );
   state.zoom = Some(next);
   state.cancel();
   state.failed = None;
   state.plan.borrow_mut().wanted = None;
   cx.notify();
   cx.stop_propagation();
  })
 };
 let reset_source = source.clone();
 let zoom_out = div()
  .id("inspector-image-zoom-out")
  .size(px(22.)).rounded_full().flex().items_center().justify_center().cursor_pointer()
  .text_color(rgb(t.text)).hover(|s| s.bg(ui_style::role_surface(&t, ui_style::SurfaceRole::ControlHover)))
  .on_click(zoom_step(1. / 1.25, source.clone()))
  .child("−");
 let zoom_reset = div()
  .id("inspector-image-zoom-reset")
  .px(px(6.)).h(px(22.)).rounded_full().flex().items_center().justify_center().cursor_pointer()
  .text_color(rgb(t.text)).hover(|s| s.bg(ui_style::role_surface(&t, ui_style::SurfaceRole::ControlHover)))
  .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| {
   if !live(s, session, ticket, &reset_source) { return; }
   let state = &mut s.tabs[s.active].inspector_pdf.image;
   if state.epoch != epoch { return; }
   state.zoom = if state.zoom.is_some() { None } else { Some(1.0) };
   state.pan.borrow_mut().cancel_drag();
   state.cancel();
   state.failed = None;
   state.plan.borrow_mut().wanted = None;
   cx.notify();
   cx.stop_propagation();
  }))
  .child(scale_label.clone());
 let zoom_in = div()
  .id("inspector-image-zoom-in")
  .size(px(22.)).rounded_full().flex().items_center().justify_center().cursor_pointer()
  .text_color(rgb(t.text)).hover(|s| s.bg(ui_style::role_surface(&t, ui_style::SurfaceRole::ControlHover)))
  .on_click(zoom_step(1.25, source.clone()))
  .child("+");
 // The translated fit label and larger dimensions can exceed the inspector width.
 // Wrap at field boundaries, keeping the zoom controls and each value with its unit.
 let zoom_controls = div().flex().flex_none().items_center().gap(px(3.))
  .whitespace_nowrap().child(zoom_out).child(zoom_reset).child(zoom_in);
 let field = |label: String| div().flex_none().whitespace_nowrap().child(label);
 let pill = preview_window::floating_capsule::horizontal_shell(&t)
  .h_auto().min_h(px(32.)).rounded(px(16.)).px(px(8.))
  .flex_wrap().justify_center().gap_x(px(10.)).gap_y(px(2.))
  .font(ui_style::mono_font(&t)).text_size(px((t.details_font_size - 0.5).max(11.5))).text_color(rgb(muted))
  .child(zoom_controls)
  .child(field(format!("{}×{}", source.width, source.height)))
  .child(field(bytes))
  .when(error.is_some(), |pill| pill.child(field(fm_settings::localization::tr("细节受限").to_owned())));
 let body = div().relative().w_full().flex_1().min_w_0().min_h_0().flex().flex_col()
  .bg(rgb(t.canvas))
  .child(semantic::element(content,54024,1,fm_platform_windows::accessibility::Role::Image,picture_label,None,None,frame))
  .child(preview_window::common_header::bottom_center_hud(
      semantic::element(pill,54025,1,fm_platform_windows::accessibility::Role::Label,accessible,None,None,frame).into_any_element(),
      &t,
  ));
 Some(body.into_any_element())
}
