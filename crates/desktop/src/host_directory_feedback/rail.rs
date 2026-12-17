//! Same real scrollbar interaction as history, with persistent drag state and request binding.
use super::*;
use std::{cell::Cell,rc::Rc};
pub(super) fn render(host:&Browser,request:u64,frame:&semantic::Frame,t:&ThemeSnapshot,cx:&mut Context<Browser>)->AnyElement{
    let state=&host.directory_feedback;let Some(focus)=state.scroll_focus.clone()else{return div().into_any_element();};let handle=state.scroll.clone();
    let maximum=f32::from(handle.max_offset().height).max(0.);let value=(-f32::from(handle.offset().y)).clamp(0.,maximum);
    let bounds=Rc::new(Cell::new(Bounds::<Pixels>::default()));let measured=bounds.clone();let pressed=bounds.clone();
    let paint_grab=state.scroll_grab.clone();let press_grab=state.scroll_grab.clone();
    let paint_handle=handle.clone();let press_handle=handle.clone();let key_handle=handle.clone();
    let paint_owner=cx.entity().downgrade();let press_owner=cx.entity().downgrade();let key_owner=cx.entity().downgrade();let route_owner=cx.entity().downgrade();
    let key_focus=focus.clone();let mouse_focus=focus.clone();let theme=t.clone();
    let rail=div().id("diagnostic-vertical-scrollbar").absolute().right_0().top_0().bottom_0().w(px(10.)).track_focus(&focus).tab_stop(true)
        .child(canvas(move|b,_,_|measured.set(b),move|b,_,w,cx|{
            let max=f32::from(paint_handle.max_offset().height).max(0.);
            if (max-maximum).abs()>0.5{let owner=paint_owner.clone();cx.defer(move|cx|{let _=owner.update(cx,|_,cx|cx.notify());});}
            let height=f32::from(b.size.height);let geometry=crate::scrollbar::Geometry::new(height,height+max);let top=geometry.thumb_top(-f32::from(paint_handle.offset().y));let width=crate::scrollbar::thumb_width(b.contains(&w.mouse_position()),paint_grab.get().is_some());
            let alpha=crate::scrollbar::opacity("diagnostic-rail-fade",b,f32::from(paint_handle.offset().y),max,paint_grab.get().is_some(),theme.reduce_motion,w,cx);
            if max>0.{w.paint_quad(fill(Bounds::new(point(b.left()+(b.size.width-px(width))/2.,b.top()+px(top)),size(px(width),px(geometry.thumb))),crate::scrollbar::ink(theme.muted,alpha)).corner_radii(px(width/2.)));}
            let drag=paint_grab.clone();let scroll=paint_handle.clone();let target=paint_owner.clone();
            w.on_mouse_event(move|e:&MouseMoveEvent,phase,_,cx|{
                if phase!=DispatchPhase::Capture{return;}let Some(offset)=drag.get()else{return;};if e.pressed_button!=Some(MouseButton::Left){drag.set(None);return;}
                let max=f32::from(scroll.max_offset().height).max(0.);let g=crate::scrollbar::Geometry::new(height,height+max);let value=g.scroll_at(f32::from(e.position.y-b.top())-offset);
                let _=target.update(cx,|host,cx|host.set_diagnostic_scroll(request,value as f64,cx));cx.stop_propagation();
            });let drag=paint_grab.clone();w.on_mouse_event(move|_:&MouseUpEvent,phase,_,_|{if phase==DispatchPhase::Capture{drag.set(None);}});
        }).size_full())
        .on_mouse_down(MouseButton::Left,move|e,w,cx|{
            let b=pressed.get();let max=f32::from(press_handle.max_offset().height).max(0.);let height=f32::from(b.size.height);let g=crate::scrollbar::Geometry::new(height,height+max);let position=f32::from(e.position.y-b.top());let top=g.thumb_top(-f32::from(press_handle.offset().y));let offset=if position>=top&&position<=top+g.thumb{position-top}else{g.thumb/2.};press_grab.set(Some(offset));
            let _=press_owner.update(cx,|host,cx|host.set_diagnostic_scroll(request,g.scroll_at(position-offset)as f64,cx));w.focus(&mouse_focus);cx.stop_propagation();
        })
        .on_key_down(move|e:&KeyDownEvent,w,cx|{
            if !key_focus.is_focused(w){return;}let old=-f32::from(key_handle.offset().y);let max=f32::from(key_handle.max_offset().height);let value=match e.keystroke.key.as_str(){"up"=>old-32.,"down"=>old+32.,"home"=>0.,"end"=>max,_=>return};let _=key_owner.update(cx,|host,cx|host.set_diagnostic_scroll(request,value as f64,cx));cx.stop_propagation();
        });
    semantic::element(rail,69620,69611,fm_platform_windows::accessibility::Role::Slider,fm_settings::localization::tr("读取详情垂直滚动条"),Some(semantic::Route::DiagnosticScroll{request,owner:route_owner}),Some(focus),frame).numeric(value as f64,0.,maximum as f64).into_any_element()
}
