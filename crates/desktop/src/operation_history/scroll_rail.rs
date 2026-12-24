//! A real vertical scrollbar for the bounded popup, shared by pointer, keyboard and UIA.
use super::*;
use std::{cell::Cell,rc::Rc};
// At fractional DPI a fully visible body may report a fractional scroll
// range after the viewport and content are rounded to physical pixels.
const SCROLL_EPSILON: f32 = 1.0;

impl HistoryPanel{
    pub(crate) fn popup_open_for(&self,generation:u64)->bool{self.popup_open&&self.time_generation==generation}
    pub(crate) fn set_scroll(&self,value:f64,cx:&mut Context<Self>){
        if !value.is_finite(){return;}let max=f32::from(self.scroll.max_offset().height).max(0.);
        self.scroll.set_offset(point(self.scroll.offset().x,px(-(value as f32).clamp(0.,max))));cx.notify();
    }
}
pub(crate) fn render(panel:Entity<HistoryPanel>,frame:&crate::semantic::Frame,t:&ThemeSnapshot,cx:&mut App)->AnyElement{
    let p=panel.read(cx);let handle=p.scroll.clone();let generation=p.time_generation;let focus=p.scroll_focus.clone();
    let maximum=f32::from(handle.max_offset().height).max(0.);let value=(-f32::from(handle.offset().y)).clamp(0.,maximum);
    if maximum <= SCROLL_EPSILON {
        let owner = panel.downgrade();
        return canvas(|_, _, _| {}, move |_, _, _, cx| {
            if handle.max_offset().height > px(SCROLL_EPSILON) {
                let owner = owner.clone();
                cx.defer(move |cx| { let _ = owner.update(cx, |_, cx| cx.notify()); });
            }
        }).absolute().size_full().into_any_element();
    }
    let bounds=Rc::new(Cell::new(Bounds::<Pixels>::default()));let measured=bounds.clone();let pressed=bounds.clone();
    let grab=p.scroll_grab.clone();let paint_grab=grab.clone();let press_grab=grab.clone();
    let paint_handle=handle.clone();let press_handle=handle.clone();let key_handle=handle.clone();
    let paint_panel=panel.downgrade();let press_panel=panel.downgrade();let key_panel=panel.downgrade();let route_panel=panel.downgrade();
    let key_focus=focus.clone();let mouse_focus=focus.clone();let theme=t.clone();
    let rail=div().id("history-vertical-scrollbar").absolute().right(px(-10.)).top_0().bottom_0().w(px(10.)).track_focus(&focus).tab_stop(true)
        .child(canvas(move|b,_,_|measured.set(b),move|b,_,w,cx|{
            let max=f32::from(paint_handle.max_offset().height).max(0.);
            if (max-maximum).abs()>0.5{let p=paint_panel.clone();cx.defer(move|cx|{let _=p.update(cx,|_,cx|cx.notify());});}
            let height=f32::from(b.size.height);let geometry=crate::scrollbar::Geometry::new(height,height+max);let top=geometry.thumb_top(-f32::from(paint_handle.offset().y));
            let width=crate::scrollbar::thumb_width(b.contains(&w.mouse_position()),paint_grab.get().is_some());
            let alpha=crate::scrollbar::opacity("history-rail-fade",b,f32::from(paint_handle.offset().y),max,paint_grab.get().is_some(),theme.reduce_motion,w,cx);
            if max>0.{w.paint_quad(fill(Bounds::new(point(b.left()+(b.size.width-px(width))/2.,b.top()+px(top)),size(px(width),px(geometry.thumb))),crate::scrollbar::ink(theme.muted,alpha)).corner_radii(px(width/2.)));}
            let drag=paint_grab.clone();let scroll=paint_handle.clone();let target=paint_panel.clone();
            w.on_mouse_event(move|e:&MouseMoveEvent,phase,_,cx|{
                if phase!=DispatchPhase::Capture{return;}let Some(offset)=drag.get()else{return;};
                if e.pressed_button!=Some(MouseButton::Left){drag.set(None);return;}
                let max=f32::from(scroll.max_offset().height).max(0.);let g=crate::scrollbar::Geometry::new(height,height+max);
                let value=g.scroll_at(f32::from(e.position.y-b.top())-offset);
                let _=target.update(cx,|p,cx|{if p.popup_open_for(generation){p.set_scroll(value as f64,cx);}});cx.stop_propagation();
            });
            let drag=paint_grab.clone();w.on_mouse_event(move|_:&MouseUpEvent,phase,_,_|{if phase==DispatchPhase::Capture{drag.set(None);}});
        }).size_full())
        .on_mouse_down(MouseButton::Left,move|e,w,cx|{
            let b=pressed.get();let max=f32::from(press_handle.max_offset().height).max(0.);let height=f32::from(b.size.height);let g=crate::scrollbar::Geometry::new(height,height+max);
            let position=f32::from(e.position.y-b.top());let top=g.thumb_top(-f32::from(press_handle.offset().y));let offset=if position>=top&&position<=top+g.thumb{position-top}else{g.thumb/2.};press_grab.set(Some(offset));
            let _=press_panel.update(cx,|p,cx|{if p.popup_open_for(generation){p.set_scroll(g.scroll_at(position-offset)as f64,cx);}});w.focus(&mouse_focus);cx.stop_propagation();
        })
        .on_key_down(move|e:&KeyDownEvent,w,cx|{
            if !key_focus.is_focused(w){return;}let old=-f32::from(key_handle.offset().y);let max=f32::from(key_handle.max_offset().height);
            let value=match e.keystroke.key.as_str(){"up"=>old-32.,"down"=>old+32.,"home"=>0.,"end"=>max,_=>return};
            let _=key_panel.update(cx,|p,cx|{if p.popup_open_for(generation){p.set_scroll(value as f64,cx);}});cx.stop_propagation();
        });
    crate::semantic::element(rail,9_200_070,1,fm_platform_windows::accessibility::Role::Slider,
        fm_settings::localization::tr("history.card.scrollbar"),Some(crate::semantic::Route::HistoryScroll{generation,panel:route_panel}),Some(focus),frame)
        .numeric(value as f64,0.,maximum as f64).into_any_element()
}
