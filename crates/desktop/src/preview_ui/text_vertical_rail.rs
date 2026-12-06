//! Visible vertical rail for the reader's actual internal scroll handle.
use super::{Shared,Binding,find_ui::Kind};
use gpui::{prelude::*,*};
use fm_contracts::ThemeSnapshot;
use std::{rc::Rc,cell::Cell};
pub(crate) fn render(state:Shared,binding:&Binding,theme:&ThemeSnapshot,cx:&App)->crate::semantic::Semantic{
 let s=state.borrow();let handle=s.vertical.clone();let grab=s.vertical_grab.clone();let generation=s.generation;let focus=s.vertical_focus.as_ref().unwrap().clone();drop(s);
 let maximum=f32::from(handle.max_offset().height).max(0.);let value=(-f32::from(handle.offset().y)).clamp(0.,maximum);
 let bounds=Rc::new(Cell::new(Bounds::<Pixels>::default()));let measure=bounds.clone();let press=bounds.clone();let paint_state=state.clone();let press_state=state.clone();let key_state=state.clone();let paint_grab=grab.clone();let press_grab=grab.clone();let pointer_focus=focus.clone();let key_focus=focus.clone();let theme=theme.clone();
 let rail=div().id(("text-reader-vertical-rail",state.borrow().node_base)).w(px(super::find_model::RAIL_WIDTH)).h_full().flex_shrink_0().track_focus(&focus).tab_stop(maximum>0.)
  .child(canvas(move|b,_,_|measure.set(b),move|b,_,w,cx|{
   let s=paint_state.borrow();if !s.active||s.generation!=generation{paint_grab.set(None);return;}
   let maximum_now=f32::from(s.vertical.max_offset().height).max(0.);let height=f32::from(b.size.height);let g=crate::scrollbar::Geometry::new(height,height+maximum_now);
   if (maximum_now-maximum).abs()>0.5{cx.defer(|cx|cx.refresh_windows());}
   let alpha=crate::scrollbar::opacity("reader-vertical-fade",b,f32::from(s.vertical.offset().y),maximum_now,paint_grab.get().is_some(),theme.reduce_motion,w,cx);
   if maximum_now>0.{let width=crate::scrollbar::animated_width("text-rail-width",b,paint_grab.get().is_some(),theme.animation_ms,theme.reduce_motion,w);let top=g.thumb_top(-f32::from(s.vertical.offset().y));w.paint_quad(fill(Bounds::new(point(b.left()+(b.size.width-px(width))/2.,b.top()+px(top)),size(px(width),px(g.thumb))),crate::scrollbar::ink(theme.muted,alpha)).corner_radii(px(width/2.)));}
   let drag=paint_grab.clone();let shared=paint_state.clone();w.on_mouse_event(move|e:&MouseMoveEvent,phase,w,cx|{if phase!=DispatchPhase::Capture{return;}let Some(offset)=drag.get()else{return;};let s=shared.borrow();if e.pressed_button!=Some(MouseButton::Left)||!s.active||s.generation!=generation{drag.set(None);return;}let max=f32::from(s.vertical.max_offset().height).max(0.);let g=crate::scrollbar::Geometry::new(height,height+max);s.set_y(g.scroll_at(f32::from(e.position.y-b.top())-offset)as f64);w.refresh();cx.stop_propagation();});
   let drag=paint_grab.clone();w.on_mouse_event(move|_:&MouseUpEvent,phase,_,_|{if phase==DispatchPhase::Capture{drag.set(None);}});
  }).size_full())
  .on_mouse_down(MouseButton::Left,move|e,w,cx|{let s=press_state.borrow();if !s.active||s.generation!=generation{return;}let b=press.get();let max=f32::from(s.vertical.max_offset().height).max(0.);if max<=0.{return;}let g=crate::scrollbar::Geometry::new(f32::from(b.size.height),f32::from(b.size.height)+max);let point=f32::from(e.position.y-b.top());let top=g.thumb_top(-f32::from(s.vertical.offset().y));let offset=if point>=top&&point<=top+g.thumb{point-top}else{g.thumb/2.};press_grab.set(Some(offset));s.set_y(g.scroll_at(point-offset)as f64);w.focus(&pointer_focus);w.refresh();cx.stop_propagation();})
  .on_key_down(move|e,w,cx|{if !key_focus.is_focused(w){return;}let s=key_state.borrow();if !s.active||s.generation!=generation{return;}let old=-f32::from(s.vertical.offset().y);let page=f32::from(s.vertical.bounds().size.height);let target=match e.keystroke.key.as_str(){"up"=>old-40.,"down"=>old+40.,"pageup"=>old-page,"pagedown"=>old+page,"home"=>0.,"end"=>f32::from(s.vertical.max_offset().height),_=>return};s.set_y(target as f64);w.refresh();cx.stop_propagation();});
 super::semantic(rail,Kind::Vertical,"文本垂直滚动条",focus,binding,&state).numeric(value as f64,0.,maximum as f64)
}
