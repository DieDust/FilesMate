//! One bounded admitted animation, owned by the existing Inspector ticket.
use crate::*;
use std::{cell::{Cell,RefCell},rc::Rc,sync::Arc,time::{Duration,Instant}};
use preview_window::{animation_playback::Playback,image_pan as pan,image_tools as tools};
const BASE:u64=(1<<41)+(243<<12);
pub(super)struct State{pub playback:Option<Playback>,pub epoch:u64,task:Option<Task<()>>,running:bool,reduced:bool,pub zoom:f32,pan:Rc<RefCell<pan::State>>,gesture:tools::TimelineGesture}
impl Default for State{fn default()->Self{Self{playback:None,epoch:next(),task:None,running:false,reduced:false,zoom:1.,pan:Default::default(),gesture:Default::default()}}}
impl State{pub(super)fn clear(&mut self){self.task=None;*self=Self::default();}}
pub(super)fn bind(tab:&mut Tab,playback:Option<Playback>){tab.inspector_pdf.animation.clear();tab.inspector_pdf.animation.playback=playback;}
fn live(s:&Browser,session:u64,epoch:u64)->bool{let t=&s.tabs[s.active];t.session.id==session&&t.inspector_pdf.animation.epoch==epoch&&t.inspector_pdf.animation.playback.is_some()&&t.inspector_pdf.admitted&&super::shared_inspector::show(s)&&t.preview_mode==preview_window::PaneMode::Preview&&!t.sleeping&&!t.unavailable&&t.navigation_frame.is_none()&&super::inspector_pdf::owner_matches(t,&s.selected_file)}
fn start(s:&mut Browser,cx:&mut Context<Browser>){
 let t=&s.tabs[s.active];let session=t.session.id;let epoch=t.inspector_pdf.animation.epoch;if !live(s,session,epoch){return;}
 let state=&mut s.tabs[s.active].inspector_pdf.animation;if state.running||!state.playback.as_ref().is_some_and(|p|p.playing){return;}state.running=true;
 state.task=Some(cx.spawn(async move|owner,cx|{let mut before=Instant::now();let mut was_visible=owner.update(cx,|s,_|preview_window::animation_visible::visible(s.native_handle)).unwrap_or(false);loop{
  let wait=owner.update(cx,|s,_|{if !live(s,session,epoch){return None;}s.tabs[s.active].inspector_pdf.animation.playback.as_ref().filter(|p|p.playing).map(|p|if preview_window::animation_visible::visible(s.native_handle){p.next_delay_ms()}else{250})}).ok().flatten();let Some(wait)=wait else{break;};
  Timer::after(Duration::from_millis(wait)).await;let now=Instant::now();let elapsed=now.duration_since(before).as_millis().min(u128::from(u64::MAX))as u64;before=now;
  let(keep,shown)=owner.update(cx,|s,cx|{if !live(s,session,epoch){return(false,false);}let visible=preview_window::animation_visible::visible(s.native_handle);let state=&mut s.tabs[s.active].inspector_pdf.animation;let Some(p)=state.playback.as_mut()else{return(false,false);};if !p.playing{return(false,false);}if visible&&was_visible{let frame=p.frame();let time=p.position_ms/250;p.advance(elapsed);if frame!=p.frame()||time!=p.position_ms/250||!p.playing{cx.notify();}}(p.playing,visible)}).unwrap_or((false,false));was_visible=shown;if !keep{break;}
 }let _=owner.update(cx,|s,_|{for t in &mut s.tabs{if t.session.id==session&&t.inspector_pdf.animation.epoch==epoch{t.inspector_pdf.animation.running=false;}}});}));
}
fn action(s:&mut Browser,session:u64,epoch:u64,a:tools::Action,cx:&mut Context<Browser>){
 if !live(s,session,epoch){return;}let state=&mut s.tabs[s.active].inspector_pdf.animation;let Some(p)=state.playback.as_mut()else{return;};
 match a{tools::Action::TogglePlaying=>p.toggle_playing(),tools::Action::ToggleLoop=>p.toggle_loop(),tools::Action::SeekTo(f)=>p.seek(f),tools::Action::ZoomOut=>state.zoom=(state.zoom/1.25).max(0.25),tools::Action::ResetZoom|tools::Action::Fit=>state.zoom=1.,tools::Action::ZoomIn=>state.zoom=(state.zoom*1.25).min(4.),tools::Action::StepFrame(forward)=>p.step_frame(forward)}
 if !p.playing{state.task=None;state.running=false;}start(s,cx);cx.notify();
}
pub(super)fn body(s:&mut Browser,width:f32,frame:&semantic::Frame,cx:&mut Context<Browser>)->Option<AnyElement>{
 let t=&s.tabs[s.active];let session=t.session.id;let epoch=t.inspector_pdf.animation.epoch;if !live(s,session,epoch){return None;}
 let image=t.image.clone()?;let theme=s.theme.read(cx).clone();let state=&mut s.tabs[s.active].inspector_pdf.animation;
 if state.reduced!=theme.reduce_motion{state.reduced=theme.reduce_motion;if state.reduced{state.playback.as_mut()?.playing=false;state.task=None;state.running=false;}}
 start(s,cx);let state=&s.tabs[s.active].inspector_pdf.animation;let p=state.playback.as_ref()?;let index=p.frame().min(image.frame_count().saturating_sub(1));let pan=state.pan.clone();let zoom=state.zoom;
 let weak=cx.entity().downgrade();let run:tools::OnAction=Rc::new(move|a,w,cx|{let _=weak.update(cx,|s,cx|{if !live(s,session,epoch){return;}let kind=match a{tools::Action::ZoomOut=>tools::Kind::ZoomOut,tools::Action::ResetZoom|tools::Action::Fit=>tools::Kind::Zoom,tools::Action::ZoomIn=>tools::Kind::ZoomIn,tools::Action::TogglePlaying=>tools::Kind::PlayPause,tools::Action::SeekTo(_)=>tools::Kind::Timeline,tools::Action::ToggleLoop=>tools::Kind::Loop,tools::Action::StepFrame(false)=>tools::Kind::PreviousFrame,tools::Action::StepFrame(true)=>tools::Kind::NextFrame};w.focus(&s.semantic_focus(BASE+kind as u64,cx));action(s,session,epoch,a,cx)});});
 let mut decorate=|v:Stateful<Div>,control:tools::ControlState|{
  let id=BASE+control.kind as u64;let interactive=control.action.is_some()||control.kind==tools::Kind::Timeline;let focus=interactive.then(||s.semantic_focus(id,cx));let mut v=v;
  if let Some(focus)=&focus{let key=focus.clone();let pointer=focus.clone();let a=control.action;let on=run.clone();v=v.track_focus(focus).tab_stop(true).on_mouse_down(MouseButton::Left,move|_,w,_|w.focus(&pointer)).on_key_down(move|e:&KeyDownEvent,w,cx|{if key.is_focused(w)&&!e.is_held&&!e.keystroke.modifiers.modified()&&matches!(e.keystroke.key.as_str(),"enter"|"space"){if let Some(a)=a{on(a,w,cx);cx.stop_propagation();}}});}
  let route=control.action.map(|a|semantic::Route::Button{key:"animation-control",run:Rc::new(move|s,cx|action(s,session,epoch,a,cx))});let mut out=semantic::element(v,id,1,if control.kind==tools::Kind::Timeline{fm_platform_windows::accessibility::Role::Slider}else if interactive{fm_platform_windows::accessibility::Role::Button}else{fm_platform_windows::accessibility::Role::Label},control.label,route,focus,frame).checked(control.selected);if control.kind==tools::Kind::Timeline{out=out.numeric(control.value.unwrap_or(0.),0.,1.);}out.into_any_element()
 };
 let tr=fm_settings::localization::tr;let transport=tools::animation_transport(&theme,tools::AnimationState{playing:p.playing,elapsed_ms:p.position_ms,duration_ms:Some(p.duration_ms),looping:p.looping,enabled:true,frame:p.frame(),frames:p.frame_count()},tools::AnimationLabels{play:tr("播放").into(),pause:tr("暂停").into(),timeline:tr("preview.animation.timeline").into(),loop_playback:tr("preview.animation.loop").into()},&state.gesture,width < 430.,run.clone(),&mut decorate);
 let toolbar=tools::image_toolbar(&theme,tools::ImageState{native_pixels:false,zoom,enabled:true,can_zoom_out:zoom>0.25,can_zoom_in:zoom<4.},tools::ImageLabels{zoom_out:tr("preview.image.zoom_out").into(),reset_zoom:tr("preview.image.reset_zoom").into(),zoom_in:tr("preview.image.zoom_in").into()},None,run.clone(),&mut decorate);
 let bounds=Rc::new(Cell::new(Bounds::<Pixels>::default()));let measured=bounds.clone();let down=bounds.clone();let wheel_bounds=bounds.clone();let down_pan=pan.clone();let wheel_pan=pan.clone();let layout_pan=pan.clone();let painted_pan=pan.clone();let draw_bounds=bounds.clone();let owner=cx.entity().downgrade();let layout_image=image.clone();
 let picture=div().id(("inspector-animation-viewport",epoch)).relative().flex_1().min_h_0().min_w_0().overflow_hidden().cursor(CursorStyle::OpenHand)
  .on_scroll_wheel(cx.listener(move|s,e:&ScrollWheelEvent,_,cx|{if !live(s,session,epoch){return;}let delta=e.delta.pixel_delta(px(40.));let m=e.modifiers;if let Some(next)=preview_window::image_wheel::target(s.tabs[s.active].inspector_pdf.animation.zoom,0.25,4.,[f32::from(delta.x),f32::from(delta.y)],preview_window::image_wheel::Modifiers{control:m.control,shift:m.shift,alt:m.alt,platform:m.platform}){let b=wheel_bounds.get();wheel_pan.borrow_mut().zoom_at(pan::Point{x:f32::from(e.position.x-b.left()),y:f32::from(e.position.y-b.top())},next);s.tabs[s.active].inspector_pdf.animation.zoom=next;cx.stop_propagation();cx.notify();}}))
  .on_mouse_down(MouseButton::Left,cx.listener(move|s,e:&MouseDownEvent,_,cx|{if !live(s,session,epoch){return;}let b=down.get();if down_pan.borrow_mut().begin(pan::Point{x:f32::from(e.position.x-b.left()),y:f32::from(e.position.y-b.top())}){cx.stop_propagation();}}))
  .child(canvas(move|b,_,_|{measured.set(b);let raster=layout_image.size(index);layout_pan.borrow_mut().layout(pan::Size{width:f32::from(b.size.width),height:f32::from(b.size.height)},pan::Size{width:raster.width.0 as f32,height:raster.height.0 as f32},zoom).map(|(g,_)|g)},move|b,g,w,_|{
   let moving=painted_pan.clone();let at=draw_bounds.clone();let target=owner.clone();w.on_mouse_event(move|e:&MouseMoveEvent,phase,_,cx|{if phase!=DispatchPhase::Capture||!moving.borrow().dragging(){return;}let b=at.get();if moving.borrow_mut().move_to(pan::Point{x:f32::from(e.position.x-b.left()),y:f32::from(e.position.y-b.top())},e.pressed_button==Some(MouseButton::Left)){let _=target.update(cx,|s,cx|if live(s,session,epoch){cx.notify()});}cx.stop_propagation();});
   let ending=painted_pan.clone();let at=draw_bounds.clone();let target=owner.clone();w.on_mouse_event(move|e:&MouseUpEvent,phase,_,cx|{if phase!=DispatchPhase::Capture||e.button!=MouseButton::Left||!ending.borrow().dragging(){return;}let b=at.get();let mut pan=ending.borrow_mut();pan.move_to(pan::Point{x:f32::from(e.position.x-b.left()),y:f32::from(e.position.y-b.top())},true);pan.cancel_drag();drop(pan);let _=target.update(cx,|s,cx|if live(s,session,epoch){cx.notify()});cx.stop_propagation();});
   if let Some(g)=g{let rect=Bounds::new(point(b.left()+px(g.origin.x),b.top()+px(g.origin.y)),size(px(g.image.width),px(g.image.height)));let _=w.paint_image(rect,Corners::default(),image.clone(),index,false);}
  }).size_full());
 let stage = div().relative().flex_1().min_h_0().min_w_0().w_full().flex().flex_col()
  .bg(rgb(theme.canvas))
  .child(semantic::element(picture,BASE+100,1,fm_platform_windows::accessibility::Role::Image,tr("动画预览"),None,None,frame))
  .child(preview_window::common_header::bottom_center_hud(toolbar.into_any_element(), &theme));
 Some(div().flex().flex_col().flex_1().min_h_0().min_w_0().bg(rgb(theme.canvas))
  .child(stage)
  .child(div().w_full().flex_none().p(px(theme.gap * 0.75)).child(transport))
  .into_any_element())
}
