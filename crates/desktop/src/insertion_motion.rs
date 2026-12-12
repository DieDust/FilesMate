//! Actual flow-space drag gaps. No drag_over size refinement is used as layout.
use crate::*;
use crate::insertion_policy::{Edge,Zone};
use crate::navigation_drop::ReferenceDropPreview;
pub(crate) type Motion=std::rc::Rc<std::cell::RefCell<crate::insertion_policy::Layout>>;
pub(crate) fn tab_insertion_marker(accent: u32) -> Div {
    div().absolute().top(px(5.)).bottom(px(5.)).w(px(2.)).rounded(px(1.)).bg(rgb(accent))
}

/// Both tab strips retain their hit targets while the tab faces slide.
pub(crate) fn tab_motion_slot(
    state: &Motion,
    id: Option<u64>,
    item: AnyElement,
    theme: &ThemeSnapshot,
    fill_height: bool,
    window: &Window,
    cx: &mut Context<Browser>,
) -> Stateful<Div> {
    let session = id.unwrap_or(0);
    let reduced = theme.reduce_motion || theme.animation_ms == 0;
    let (offset, moving, indicator) = {
        let mut layout = state.borrow_mut();
        let now = Instant::now();
        let (commit, committing) = layout.offset(session, now, reduced);
        let (drag, dragging) = layout.reorder_offset(2, session, now, reduced);
        (commit + drag, committing || dragging, layout.tab_indicator(session))
    };
    if moving {
        cx.notify();
        window.request_animation_frame();
    }
    let measured = state.clone();
    let face = div().relative().flex_none()
        .when(id.is_none(), |d| d.flex_1().min_w_0())
        .when(fill_height, |d| d.h_full())
        .child(div().relative().left(px(offset)).when(fill_height, |d| d.h_full()).child(item))
        .child(canvas(move |bounds, _, _| {
            measured.borrow_mut().measure_tab(session, f32::from(bounds.left()), f32::from(bounds.size.width));
        }, |_, _, _, _| {}).absolute().top_0().left_0().size_full());
    div().id(("tab-insertion", session)).relative().flex().items_end().flex_none()
        .when(id.is_none(), |d| d.w_full().h_full().flex_1().min_w_0())
        .when(fill_height, |d| d.h_full().items_center())
        .child(face)
        .when_some(indicator, |d, edge| d.child(tab_insertion_marker(theme.accent)
            .when(edge == Edge::Before, |d| d.left_0()).when(edge == Edge::After, |d| d.right_0())))
}

pub(crate) fn reference_mover<T:'static>(state:Motion,owner:WeakEntity<Browser>,zone:Zone,
 admit:std::rc::Rc<dyn Fn(&dyn std::any::Any,&App)->ReferenceDropPreview>,theme:ThemeSnapshot)
 ->impl Fn(&DragMoveEvent<T>,&mut Window,&mut App)+'static {
 move|event,w,cx|{
  let (allowed,extent)={let value=event.drag(cx);(admit(value,cx)!=ReferenceDropPreview::Rejected,reference_extent(value,zone.surface,&state,&theme,w))};
  if state.borrow_mut().hover(zone,event.bounds.contains(&event.event.position),allowed,Edge::Before,extent,Instant::now()){
   // Mouse dispatch has no rendered view. notify schedules the first redraw;
   // insertion_tick requests subsequent animation frames from render context.
   let _=owner.update(cx,|_,cx|cx.notify());
  }
 }
}
fn bookmark_extent(label:&str,t:&ThemeSnapshot,w:&Window)->f32{
 let text:SharedString=label.to_owned().into();let run=TextRun{len:text.len(),font:ui_style::font(t),color:rgb(t.text).into(),background_color:None,underline:None,strikethrough:None};
 let m=chrome_ui::metrics(t);
 f32::from(w.text_system().shape_line(text,px(chrome_ui::ChromeRoles::LABEL),&[run],None).width)+chrome_ui::ChromeRoles::SIDEBAR_ICON+m.gap*3.+2.
}
fn reference_extent(value:&dyn std::any::Any,surface:u8,state:&Motion,t:&ThemeSnapshot,w:&Window)->f32{
 if let Some(pin)=value.downcast_ref::<navigation::PinDrag>(){
  let source=if pin.surface==fm_settings::bookmarks::Surface::Bar{0}else{1};
  if source==surface{if let Some(actual)=state.borrow().reference_extent(source,pin.id){return actual;}}
  return if surface==0{bookmark_extent(&pin.label,t,w)}else{chrome_ui::sidebar_tool_height(t)};
 }
 if surface==1{return chrome_ui::sidebar_tool_height(t);}
 if let Some(file)=value.downcast_ref::<FileDrag>(){
  if file.count<=file.icons.len(){return file.icons.iter().take(file.count).map(|i|bookmark_extent(&i.name,t,w)).sum();}
 }
 160.
}
impl Browser{
 pub(crate) fn insertion_tick(&self,w:&mut Window,cx:&mut Context<Self>){
  if !cx.has_active_drag()||!w.is_window_active(){if self.functionality.insertion.borrow_mut().cancel(Instant::now()){cx.notify();w.request_animation_frame();}}
  if self.functionality.insertion.borrow().moving(Instant::now()){cx.notify();w.request_animation_frame();}
 }
 pub(crate) fn insertion_gap(&self,surface:u8,id:u64,after:bool,cx:&mut Context<Self>)->AnyElement{
  let t=self.theme.read(cx).clone();let(a,b,moving)=self.functionality.insertion.borrow_mut().sample(surface,id,Instant::now(),t.reduce_motion || t.animation_ms == 0);
  if moving{cx.notify();}
  let extent=if after{b}else{a};let horizontal=surface!=1;
  div().flex_none().overflow_hidden().when(horizontal,|d|d.w(px(extent)).h(px(chrome_ui::metrics(&t).control_height)))
   .when(!horizontal,|d|d.h(px(extent)).w_full())
   // Keep only real flow space. A second capsule looked like a clipped
   // bookmark underneath the real drag ghost, especially at scroll boundaries.
   .into_any_element()
 }
 pub(crate) fn motion_tab_target(&self,id:Option<u64>,item:AnyElement,w:&mut Window,cx:&mut Context<Self>)->AnyElement{
  let t=self.theme.read(cx).clone();let owner=cx.weak_entity();let state=self.functionality.insertion.clone();let session=id.unwrap_or(0);
  tab_motion_slot(&state, id, item, &t, false, w, cx)
   .on_drag_move::<navigation::TabDrag>(move|event,w,cx|{
    let (drag_session, drag_handled, drag_source_id) = {
        let drag = event.drag(cx);
        (drag.session, drag.handled.get(), drag.source.entity_id())
    };
    let width = tab_detach::preview_width(event.drag(cx), cx);
    let mut edge = Edge::Before;
    let mut allowed = false;
    let mut same = false;
    let mut order = Vec::new();
    if let Some(browser) = owner.upgrade() {
        let host = browser.read(cx);
        let target = id.and_then(|id| host.tabs.iter().position(|tab| tab.session.id == id));
        same = drag_source_id == browser.entity_id();
        let origin = same.then(|| host.tabs.iter().position(|tab| tab.session.id == drag_session)).flatten();
        edge = crate::insertion_policy::tab_edge(origin,target);
        allowed = width.is_some() && !drag_handled && (!same || id != Some(drag_session))
            && (id.is_none() || target.is_some()) && host.session_closing.is_none();
        #[cfg(windows)]
        if !same && tab_detach::native_mouse_down() { allowed = false; }
        if same { order.extend(host.tabs.iter().map(|tab| tab.session.id)); }
    }
    let inside = event.bounds.contains(&event.event.position);
    if let Some(target_session) = id
        && !drag_handled
        && let Some(browser) = owner.upgrade()
    {
        let src_session = same.then_some(drag_session);
        let bounds = event.bounds;
        let position = event.event.position;
        browser.update(cx, |host, cx| {
            host.tab_drag_hover_move(target_session, src_session, bounds, position, w, cx);
        });
    }
    let changed = {
        let mut layout = state.borrow_mut();
        let extent = layout.tab_extent(drag_session).or(width).unwrap_or(0.);
        layout.hover_tab(session, drag_session, same.then_some(order.as_slice()), edge, extent, inside, allowed)
    };
    if changed {
     let _=owner.update(cx,|_,cx|cx.notify());
     #[cfg(all(test,windows))] crate::real_gpui_tab_tests::motion_stage("event_frame_before",session,w);
     #[cfg(all(test,windows))] crate::real_gpui_tab_tests::motion_stage("event_frame_after",session,w);
    }
   })
   .on_drop(cx.listener(move|s,d:&navigation::TabDrag,w,cx|s.motion_tab_drop(d,id,w,cx)))
   .into_any_element()
 }
 pub(crate) fn motion_tab_drop(&mut self,drag:&navigation::TabDrag,before:Option<u64>,w:&mut Window,cx:&mut Context<Self>){
  if drag.handled.get() { return; }
  if drag.source.entity_id()==cx.entity_id(){let offset=tab_detach::preview_pick_x(drag,cx).unwrap_or(0.);self.functionality.insertion.borrow_mut().prepare_tab_drop(drag.session,f32::from(w.mouse_position().x)-offset);}
  else{self.functionality.insertion.borrow_mut().commit(2);}
  if let Some(before)=before{self.drop_tab(drag,before,cx);}else{self.drop_tab_end(drag,cx);}
 }
}
