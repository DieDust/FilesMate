use super::*;
use crate::{scroll_drag, scrollbar};
use fm_settings::search_preferences::GlobalSearchMode;
use std::cell::Cell;

type Query = (Option<(u64, u64)>, GlobalSearchMode);

#[derive(Default)]
pub(super) struct Rail {
    query: Option<Query>,
    grab: Rc<Cell<Option<f32>>>,
}

impl Rail {
    pub(super) fn render(&mut self, scroll: &ScrollHandle, predicted: f32,
        query: Option<(u64, u64)>, mode: GlobalSearchMode, theme: &ThemeSnapshot,
        cx: &mut Context<SearchPanel>) -> Option<AnyElement> {
        if self.query != Some((query, mode)) || predicted <= 0. {
            self.grab.set(None);
            self.query = Some((query, mode));
        }
        if predicted <= 0. { return None; }
        let bounds=Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let measured=bounds.clone();
        let paint_scroll=scroll.clone();
        let press_scroll=scroll.clone();
        let paint_grab=self.grab.clone();
        let press_grab=self.grab.clone();
        let muted=theme.muted;
        let motion=theme.reduce_motion || theme.animation_ms == 0;
        let animation_ms=theme.animation_ms;
        Some(div().id("quick-result-scrollbar").absolute().right_0().top_0().bottom_0()
            .w(px(12.)).occlude()
            .child(canvas(move|b,_,_|measured.set(b),move|bounds,_,w,cx|{
                let height=f32::from(bounds.size.height);
                let maximum=f32::from(paint_scroll.max_offset().height).max(0.);
                let offset=f32::from(paint_scroll.offset().y);
                let dragging=paint_grab.get().is_some();
                let width=scrollbar::animated_width("quick-rail-width",bounds,dragging,animation_ms,motion,w);
                let alpha=scrollbar::opacity("quick-scrollbar-fade",bounds,offset,maximum,dragging,motion,w,cx);
                let geometry=scrollbar::Geometry::new(height,height+maximum);
                if maximum>0. {
                    let thumb=Bounds::new(
                        point(bounds.right()-px((12.+width)/2.), bounds.top()+px(geometry.thumb_top(-offset))),
                        size(px(width),px(geometry.thumb)));
                    w.paint_quad(fill(thumb,scrollbar::ink(muted,alpha)).corner_radii(px(width/2.)));
                }
                let move_grab=paint_grab.clone();
                let release=paint_grab.clone();
                let handle=paint_scroll.clone();
                let view=w.current_view();
                w.on_mouse_event(move|e:&MouseMoveEvent,phase,_,cx|{
                    if phase!=DispatchPhase::Capture{return;}
                    let Some(grab)=move_grab.get() else{return;};
                    if e.pressed_button!=Some(MouseButton::Left) {
                        move_grab.set(None);
                    }else{
                        let total=height+f32::from(handle.max_offset().height);
                        let offset=scroll_drag::offset(height,total,f32::from(e.position.y-bounds.top()),grab);
                        handle.set_offset(point(handle.offset().x,px(-offset)));
                        cx.stop_propagation();
                    }
                    cx.notify(view);
                });
                w.on_mouse_event(move|e:&MouseUpEvent,phase,_,cx|{
                    if phase==DispatchPhase::Capture && e.button==MouseButton::Left && release.take().is_some(){
                        cx.notify(view);
                    }
                });
            }).size_full())
            .on_scroll_wheel({
                let handle=scroll.clone();
                move|e:&ScrollWheelEvent,w,cx|{
                    let maximum=handle.max_offset().height;
                    let offset=handle.offset();
                    let y=(offset.y+e.delta.pixel_delta(px(40.)).y).clamp(-maximum,px(0.));
                    if y!=offset.y {handle.set_offset(point(offset.x,y));w.refresh();}
                    cx.stop_propagation();
                }
            })
            .on_mouse_down(MouseButton::Left,cx.listener(move|_,e:&MouseDownEvent,w,cx|{
                let b=bounds.get();
                let height=f32::from(b.size.height);
                let total=height+f32::from(press_scroll.max_offset().height);
                let geometry=scrollbar::Geometry::new(height,total);
                if geometry.max_scroll<=0.{return;}
                let pointer=f32::from(e.position.y-b.top());
                let grab=scroll_drag::grab_fraction(geometry,-f32::from(press_scroll.offset().y),pointer);
                press_grab.set(Some(grab));
                let offset=scroll_drag::offset(height,total,pointer,grab);
                press_scroll.set_offset(point(press_scroll.offset().x,px(-offset)));
                w.refresh();cx.stop_propagation();
            }))
            .into_any_element())
    }
}
