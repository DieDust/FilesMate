//! The same bounded list offset is shared by wheel, pointer rail, keyboard and public UIA.
use super::*;
use std::{rc::Rc,cell::Cell};
impl Browser{
 pub(crate) fn collection_set_scroll(&mut self,epoch:u64,revision:u64,value:f64,cx:&mut Context<Self>){
  if !value.is_finite()||!self.collection_current(epoch,revision,cx){return;}
  self.collection_dismiss_menu();let h=self.collection.scroll.0.borrow().base_handle.clone();let maximum=f32::from(h.max_offset().height).max(0.);let value=(value as f32).clamp(0.,maximum);
  h.set_offset(point(h.offset().x,px(-value)));record(serde_json::json!({"event":"collection_scroll","epoch":epoch,"revision":revision,"value":value,"maximum":maximum}));cx.notify();
 }
 pub(super) fn collection_scrollbar(&self,epoch:u64,revision:u64,t:&ThemeSnapshot,frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement{
  let h=self.collection.scroll.0.borrow().base_handle.clone();let maximum=f32::from(h.max_offset().height).max(0.);let value=(-f32::from(h.offset().y)).clamp(0.,maximum);let focus=self.semantic_focus(57003,cx);
  let measured=self.collection.rail_bounds.clone();let pressed=measured.clone();let grab=self.collection.rail_grab.clone();let paint_grab=grab.clone();let press_grab=grab.clone();
  let paint_h=h.clone();let press_h=h.clone();let key_h=h.clone();let target=cx.entity().downgrade();let paint_target=target.clone();let press_target=target.clone();let key_target=target;let key_focus=focus.clone();let mouse_focus=focus.clone();let theme=t.clone();
  let rail=div().id("collection-vertical-scrollbar").absolute().right(px(2.)).top_0().bottom_0().w(px(8.)).track_focus(&focus).tab_stop(true)
   .child(canvas(move|b,_,_|measured.set(b),move|b,_,w,cx|{
    let max=f32::from(paint_h.max_offset().height).max(0.);
    if(max-maximum).abs()>0.5{let owner=paint_target.clone();cx.defer(move|cx|{let _=owner.update(cx,|_,cx|cx.notify());});}
    let height=f32::from(b.size.height);let g=crate::scrollbar::Geometry::new(height,height+max);let top=g.thumb_top(-f32::from(paint_h.offset().y));let width=crate::scrollbar::thumb_width(b.contains(&w.mouse_position()),paint_grab.get().is_some());
    let alpha=crate::scrollbar::opacity("collection-rail-fade",b,f32::from(paint_h.offset().y),max,paint_grab.get().is_some(),theme.reduce_motion,w,cx);
    if max>0.{w.paint_quad(fill(Bounds::new(point(b.left()+(b.size.width-px(width))/2.,b.top()+px(top)),size(px(width),px(g.thumb))),crate::scrollbar::ink(theme.muted,alpha)).corner_radii(px(width/2.)));}
    let drag=paint_grab.clone();let scroll=paint_h.clone();let owner=paint_target.clone();
    w.on_mouse_event(move|e:&MouseMoveEvent,phase,_,cx|{if phase!=DispatchPhase::Capture{return;}let Some(offset)=drag.get()else{return;};if e.pressed_button!=Some(MouseButton::Left){drag.set(None);return;}
     let max=f32::from(scroll.max_offset().height).max(0.);let g=crate::scrollbar::Geometry::new(height,height+max);let value=g.scroll_at(f32::from(e.position.y-b.top())-offset);
     let _=owner.update(cx,|s,cx|s.collection_set_scroll(epoch,revision,value as f64,cx));cx.stop_propagation();
    });let drag=paint_grab.clone();w.on_mouse_event(move|_:&MouseUpEvent,phase,_,_|{if phase==DispatchPhase::Capture{drag.set(None);}});
   }).size_full())
   .on_mouse_down(MouseButton::Left,move|e,w,cx|{let b=pressed.get();let max=f32::from(press_h.max_offset().height).max(0.);let height=f32::from(b.size.height);let g=crate::scrollbar::Geometry::new(height,height+max);let position=f32::from(e.position.y-b.top());let top=g.thumb_top(-f32::from(press_h.offset().y));let offset=if position>=top&&position<=top+g.thumb{position-top}else{g.thumb/2.};press_grab.set(Some(offset));let _=press_target.update(cx,|s,cx|s.collection_set_scroll(epoch,revision,g.scroll_at(position-offset)as f64,cx));w.focus(&mouse_focus);cx.stop_propagation();})
   .on_key_down(move|e:&KeyDownEvent,w,cx|{if !key_focus.is_focused(w){return;}let old=-f32::from(key_h.offset().y);let max=f32::from(key_h.max_offset().height);let page=f32::from(key_h.bounds().size.height);let value=match e.keystroke.key.as_str(){"up"=>old-32.,"down"=>old+32.,"pageup"=>old-page,"pagedown"=>old+page,"home"=>0.,"end"=>max,_=>return};let _=key_target.update(cx,|s,cx|s.collection_set_scroll(epoch,revision,value as f64,cx));cx.stop_propagation();});
  semantic::element(rail,57003,57001,fm_platform_windows::accessibility::Role::Slider,fm_settings::localization::tr("收纳列表滚动"),Some(semantic::Route::CollectionScroll{epoch,revision}),Some(focus),frame).numeric(value as f64,0.,maximum as f64).into_any_element()
 }
}
