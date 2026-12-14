//! Search editor and cancellation lifecycle; the hosts own file/session gates.
use super::{Shared,Binding,find_model as model};
use gpui::{prelude::*,*};
use crate::ui_catalog::Glyph;
use std::{rc::Weak,sync::{Arc,atomic::{AtomicBool,Ordering}},time::Duration,ops::Range};
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub(crate) enum Kind {Vertical=0,Open=1,Query=2,Previous=3,Next=4,Close=5}
#[derive(Default)] pub(super) struct Search {
 pub open:bool,pub busy:bool,pub needs_restart:bool,pub revision:u64,pub hits:std::rc::Rc<[Range<usize>]>,pub active:Option<usize>,pub status:String,
 pub controls:Option<Entity<FindView>>,pub token:Option<Arc<AtomicBool>>,pub jump:Option<usize>,
}
impl Drop for Search {fn drop(&mut self){if let Some(token)=&self.token{token.store(true,Ordering::Release);}}}
pub(crate) struct FindView {reader:Weak<std::cell::RefCell<super::State>>,document:u64,theme:Entity<fm_contracts::ThemeSnapshot>,input:Entity<crate::input::Input>,focus:[FocusHandle;3],worker:model::Worker,observed:Option<model::EditKey>,task:Option<Task<()>>,_observe:Subscription,_submit:Subscription}
impl FindView {
 pub(super) fn new(reader:&Shared,theme:&fm_contracts::ThemeSnapshot,cx:&mut Context<Self>)->Self {
  let theme = cx.new(|_| theme.clone());
  let input = cx.new(|cx| {
      let mut input = crate::input::Input::preview_find("preview.find.placeholder", theme.clone(), cx);
      input.chrome = false;
      input
  });
  let observe=cx.observe(&input,|s,_,cx|s.changed(cx));
  let submit=cx.subscribe(&input,|s,_,_:&crate::input::Submitted,cx|{s.navigate(true);cx.notify();cx.refresh_windows();});
  Self{reader:std::rc::Rc::downgrade(reader),document:reader.borrow().document,theme,input,focus:std::array::from_fn(|_|cx.focus_handle()),worker:model::Worker::new(),observed:None,task:None,_observe:observe,_submit:submit}
 }
 fn shared(&self)->Option<Shared>{self.reader.upgrade().filter(|s|s.borrow().document==self.document)}
 fn changed(&mut self,cx:&mut Context<Self>){
  let Some(shared)=self.shared()else{return;};
  let input=self.input.read(cx);let edit=model::edit_key(&input.buffer.text,input.buffer.marked.is_some());
  let restart=shared.borrow().find.needs_restart;if self.observed.as_ref()==Some(&edit)&&!restart{return;}self.observed=Some(edit.clone());
  let query=edit.prefix.clone();let composing=edit.composing;self.task=None;self.worker.cancel();
  let repaint_body=!shared.borrow().find.hits.is_empty();
  let request={let mut s=shared.borrow_mut();if let Some(token)=s.find.token.take(){token.store(true,Ordering::Release);}s.find.revision=s.find.revision.wrapping_add(1);s.find.hits=Default::default();s.find.active=None;s.find.jump=None;s.find.busy=false;s.find.needs_restart=false;s.find.status.clear();
   if !s.active||!s.find.open{return;}if composing{s.find.status=fm_settings::localization::tr("输入中").into();None}
   else if edit.bytes>model::MAX_QUERY_BYTES||query.chars().take(257).count()>256{s.find.status=fm_settings::localization::tr("查询过长，最多256字").into();None}
   else if query.is_empty(){None}else{let token=Arc::new(AtomicBool::new(false));s.find.token=Some(token.clone());s.find.busy=true;s.find.status=fm_settings::localization::tr("正在查找…").into();Some(model::Request{document:s.document,revision:s.find.revision,text:s.source.clone(),query:query.clone(),cancel:token})}
  };
  cx.notify();if repaint_body{cx.refresh_windows();}let Some(request)=request else{return;};
  let document=request.document;let revision=request.revision;
  self.task=Some(cx.spawn(async move|owner,cx|{
   cx.background_executor().timer(Duration::from_millis(120)).await;
   if !owner.update(cx,|s,cx|s.start(request,cx)).unwrap_or(false){return;}
   loop{cx.background_executor().timer(Duration::from_millis(16)).await;if owner.update(cx,|s,cx|s.poll(document,revision,cx)).unwrap_or(true){break;}}
  }));
 }
 fn edit_current(&self,cx:&App)->bool{let input=self.input.read(cx);self.observed.as_ref()==Some(&model::edit_key(&input.buffer.text,input.buffer.marked.is_some()))}
 fn start(&mut self,request:model::Request,cx:&mut Context<Self>)->bool{
  if !self.edit_current(cx){if let Some(s)=self.shared(){s.borrow_mut().find.needs_restart=true;}return false;}
  let Some(shared)=self.shared()else{return false;};let mut s=shared.borrow_mut();if !s.active||!s.find.open||s.find.revision!=request.revision{if s.find.revision==request.revision{s.find.busy=false;s.find.needs_restart=s.find.open;}return false;}
  if self.worker.submit(request).is_err(){s.find.busy=false;s.find.status=fm_settings::localization::tr("无法启动查找").into();cx.notify();cx.refresh_windows();return false;}true
 }
 fn poll(&mut self,document:u64,revision:u64,cx:&mut Context<Self>)->bool{
  if !self.edit_current(cx){self.worker.cancel();if let Some(s)=self.shared(){s.borrow_mut().find.needs_restart=true;}return true;}
  let Some(shared)=self.shared()else{self.worker.cancel();return true;};let mut s=shared.borrow_mut();
  if !s.active||!s.find.open||s.document!=document||s.find.revision!=revision{if s.find.revision==revision{s.find.busy=false;s.find.needs_restart=s.find.open;}self.worker.cancel();return true;}
  let Some(result)=self.worker.take()else{if self.worker.finished(){s.find.busy=false;s.find.status=fm_settings::localization::tr("查找已停止，请重新查找").into();cx.notify();cx.refresh_windows();return true;}return false;};if !model::accepts(&result,document,revision){return false;}
  s.find.busy=false;s.find.status=match result.limited {None=>String::new(),Some(model::Limit::Bytes)=>fm_settings::localization::format("仅查找前{} MiB", &[("0", (model::MAX_BYTES/1024/1024).to_string())]),Some(model::Limit::Matches)=>fm_settings::localization::format("最多显示{}处", &[("0", (model::MAX_MATCHES).to_string())]),Some(model::Limit::Time)=>fm_settings::localization::format("部分结果，已查找{} KiB", &[("0", (result.scanned/1024).to_string())])};
  s.find.hits=result.hits.into();s.find.active=(!s.find.hits.is_empty()).then_some(0);s.find.jump=s.find.hits.first().map(|r|r.start);drop(s);cx.notify();cx.refresh_windows();true
 }
 pub(super) fn open(&mut self,w:&mut Window,cx:&mut Context<Self>){let Some(s)=self.shared()else{return;};if !s.borrow().active{return;}s.borrow_mut().find.open=true;self.observed=None;self.changed(cx);let focus=self.input.read(cx).focus.clone();w.focus(&focus);cx.notify();cx.refresh_windows();}
 fn close(&mut self,w:&mut Window,cx:&mut Context<Self>){self.task=None;self.worker.cancel();if let Some(s)=self.shared(){let mut s=s.borrow_mut();if let Some(token)=s.find.token.take(){token.store(true,Ordering::Release);}s.find.open=false;s.find.busy=false;s.find.hits=Default::default();s.find.active=None;s.find.jump=None;s.find.revision=s.find.revision.wrapping_add(1);if let Some(focus)=&s.body_focus{w.focus(focus);}}cx.notify();cx.refresh_windows();}
 fn navigate(&mut self,forward:bool){if let Some(s)=self.shared(){let mut s=s.borrow_mut();if s.find.busy{return;}s.find.active=model::next(s.find.active,s.find.hits.len(),forward);s.find.jump=s.find.active.and_then(|i|s.find.hits.get(i)).map(|r|r.start);}}
 fn jump_to(&mut self,one_based:usize){if let Some(s)=self.shared(){let mut s=s.borrow_mut();if s.find.busy||s.find.hits.is_empty()||one_based==0{return;}let idx=(one_based-1).min(s.find.hits.len()-1);s.find.active=Some(idx);s.find.jump=s.find.hits.get(idx).map(|r|r.start);}}
 pub(crate) fn query_input(&self)->Entity<crate::input::Input>{self.input.clone()}
 fn focus(&self,kind:Kind,cx:&App)->FocusHandle{match kind{Kind::Query=>self.input.read(cx).focus.clone(),Kind::Previous=>self.focus[0].clone(),Kind::Next=>self.focus[1].clone(),_=>self.focus[2].clone()}}
 fn button(&self,kind:Kind,label:&str,icon:Glyph,binding:&Binding,state:&Shared,enabled:bool,cx:&mut Context<Self>)->AnyElement{
  let focus=self.focus(kind,cx);let keyboard=focus.clone();let pointer=focus.clone();let label_owned=label.to_owned();
  let theme = self.theme.read(cx).clone();
  let face = crate::ui_style::button::Face::new(&theme, crate::ui_style::button::Tone::Quiet, enabled);
  let row=face.feedback(div().id(("reader-find-control",state.borrow().node_base+kind as u64)).size(px(26.)).flex_shrink_0().flex().items_center().justify_center().rounded(px(crate::ui_style::CornerRadii::new(&theme).control))
   .text_color(rgb(if enabled{face.ink}else{theme.disabled})).track_focus(&focus).tab_stop(enabled))
   .when(enabled,|d|d.on_mouse_down(MouseButton::Left,move|_,w,_|w.focus(&pointer))
    .on_click(cx.listener(move|s,e:&ClickEvent,w,cx|{if e.is_keyboard(){return;}match kind{Kind::Previous=>s.navigate(false),Kind::Next=>s.navigate(true),_=>s.close(w,cx)}cx.notify();cx.refresh_windows();cx.stop_propagation();}))
    .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{if keyboard.is_focused(w)&&!e.is_held&&!e.keystroke.modifiers.modified()&&matches!(e.keystroke.key.as_str(),"enter"|"space"){match kind{Kind::Previous=>s.navigate(false),Kind::Next=>s.navigate(true),_=>s.close(w,cx)}cx.notify();cx.refresh_windows();cx.stop_propagation();}})))
   .child(crate::ui_style::glyph_inherited(icon, 14.));
  super::semantic(row,kind,&label_owned,focus,binding,state).disabled(!enabled).into_any_element()
 }
}
impl Render for FindView {
 fn render(&mut self,w:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
  let Some(state)=self.shared()else{return div();};let s=state.borrow();let Some(binding)=s.binding.as_ref().and_then(|binding|binding.upgrade())else{return div();};if !s.find.open{return div();}
  let caption=format!("{}/{}",s.find.active.map_or(0,|i|i+1),s.find.hits.len());let status=s.find.status.clone();let enabled=!s.find.busy&&!s.find.hits.is_empty();
  drop(s);
  let theme=self.theme.read(cx).clone();let focus=self.input.read(cx).focus.clone();
  let border = if focus.is_focused(w) { rgb(theme.accent) }
      else { super::super::common_header::divider_color(&theme) };
  let query=super::semantic(self.input.clone(),Kind::Query,fm_settings::localization::tr("preview.find.label"),focus,&binding,&state).focus_outline(false).value(self.input.read(cx).buffer.text.clone());
  let pill = div().w_full().max_w(px(380.)).min_w_0()
      .h(px(crate::input::PREVIEW_FIND_HEIGHT + 6.)).px(px(6.))
      .flex().items_center().gap(px(3.))
      .rounded(px(crate::ui_style::CornerRadii::new(&theme).control)).border_1().border_color(border)
      .bg(crate::ui_style::surface(&theme, theme.panel))
      .child(div().flex_none().pl(px(2.)).child(crate::ui_style::glyph(Glyph::Search, 14., theme.muted)))
      .child(div().min_w_0().flex_1().h(px(crate::input::PREVIEW_FIND_HEIGHT)).child(query))
      .child(crate::semantic::element(div().flex_none().min_w(px(36.)).max_w(px(64.)).truncate().font_family("Consolas").text_size(px(12.)).text_center().text_color(rgb(theme.muted)).child(caption.clone()),state.borrow().node_base+6,binding.parent,fm_platform_windows::accessibility::Role::Label,fm_settings::localization::format("preview.find.matches", &[("count", caption)]),None,None,&binding.frame))
      .child(self.button(Kind::Previous,fm_settings::localization::tr("preview.find.previous"),Glyph::Up,&binding,&state,enabled,cx))
      .child(self.button(Kind::Next,fm_settings::localization::tr("preview.find.next"),Glyph::Down,&binding,&state,enabled,cx))
      .child(div().flex_none().w(px(1.)).h(px(14.)).mx(px(2.)).bg(super::super::common_header::divider_color(&theme)))
      .child(self.button(Kind::Close,fm_settings::localization::tr("preview.find.close"),Glyph::Close,&binding,&state,true,cx));
  let status_label = || crate::semantic::element(div().min_w_0().truncate().text_size(px(12.)).text_color(rgb(theme.muted)).child(status.clone()),state.borrow().node_base+7,binding.parent,fm_platform_windows::accessibility::Role::Label,status.clone(),None,None,&binding.frame);
  div().w_full().min_w_0().flex_shrink_0().flex().flex_col().gap(px(4.)).font(crate::ui_style::font(&theme)).text_size(px(super::super::common_header::metrics(&theme).mode_font))
   .child(div().w_full().min_w_0().flex().items_center().justify_end().child(pill))
   .when(!status.is_empty(),|d|d.child(div().w_full().flex().justify_end().child(status_label())))
 }
}
pub(crate) fn native(state:&Shared,kind:Kind,action:fm_platform_windows::accessibility::Action,data:Option<&fm_platform_windows::accessibility::ActionData>,w:&mut Window,cx:&mut App)->bool{
 use fm_platform_windows::accessibility::{Action,ActionData};
 if !state.borrow().active{return false;}
 if !matches!(kind,Kind::Open|Kind::Vertical)&&!state.borrow().find.open{return false;}
 if kind==Kind::Vertical {return match action{Action::Focus=>{if let Some(focus)=&state.borrow().vertical_focus{w.focus(focus);true}else{false}},Action::SetValue=>if let Some(ActionData::NumericValue(value))=data{let changed=state.borrow().set_y(*value);if changed{cx.refresh_windows();}changed}else{false},_=>false};}
 let Some(view)=state.borrow().find.controls.clone()else{return false;};
 view.update(cx,|view,cx|match action{
  Action::Focus=>{let focus=if kind==Kind::Open{state.borrow().open_focus.as_ref().unwrap().clone()}else{view.focus(kind,cx)};w.focus(&focus);true},
  Action::SetValue if kind==Kind::Query=>if let Some(ActionData::Value(value))=data{view.input.update(cx,|input,cx|{let text=value.replace(['\r','\n']," ");let end=text.len();input.buffer=fm_contracts::TextBuffer{text,selection:end..end,anchor:end,..Default::default()};cx.notify();});true}else{false},
  Action::Click=>{match kind{Kind::Open=>view.open(w,cx),Kind::Previous=>{view.navigate(false);cx.notify();cx.refresh_windows();},Kind::Next=>{view.navigate(true);cx.notify();cx.refresh_windows();},Kind::Close=>view.close(w,cx),_=>return false,}true},_=>false
 })
}
// A popup toolbar and its body are siblings in the focus path. Route the
// reader shortcut from their common owner, without activating an inactive
// document or consuming an action which the reader cannot actually handle.
pub(crate) fn host_key(state:&Shared,e:&KeyDownEvent,w:&mut Window,cx:&mut App)->bool{
 if !state.borrow().active{return false;}
 let kind=if (e.keystroke.modifiers.control||e.keystroke.modifiers.platform)&&e.keystroke.key=="f"&&!e.is_held{Some(Kind::Open)}
  else if e.keystroke.key=="f3"&&state.borrow().find.open&&!e.is_held&&!e.keystroke.modifiers.control&&!e.keystroke.modifiers.platform&&!e.keystroke.modifiers.alt {Some(if e.keystroke.modifiers.shift{Kind::Previous}else{Kind::Next})}
  else if e.keystroke.key=="escape"&&state.borrow().find.open{Some(Kind::Close)}else{None};
 let Some(kind)=kind else{return false;};
 let handled=native(state,kind,fm_platform_windows::accessibility::Action::Click,None,w,cx);
 if handled{cx.stop_propagation();}handled
}
pub(crate) fn key(state:&Shared,e:&KeyDownEvent,w:&mut Window,cx:&mut App){let _=host_key(state,e,w,cx);}
pub(crate) fn flyout_parts(state: &Shared, cx: &App) -> Option<(Entity<crate::input::Input>, usize, usize, bool, String)> {
 let s = state.borrow();
 if !s.find.open { return None; }
 let controls = s.find.controls.clone()?;
 let current = s.find.active.map_or(0, |i| i + 1);
 let total = s.find.hits.len();
 let can_nav = !s.find.busy && total > 0;
 let status = s.find.status.clone();
 drop(s);
 Some((controls.read(cx).query_input(), current, total, can_nav, status))
}
pub(crate) fn jump_to_hit(state: &Shared, one_based: usize, cx: &mut App) {
 let Some(view) = state.borrow().find.controls.clone() else { return; };
 view.update(cx, |v, cx| { v.jump_to(one_based); cx.notify(); cx.refresh_windows(); });
}
pub(crate) fn toggle(state: &Shared, w: &mut Window, cx: &mut App) {
 let open = state.borrow().find.open;
 let kind = if open { Kind::Close } else { Kind::Open };
 native(state, kind, fm_platform_windows::accessibility::Action::Click, None, w, cx);
}
pub(super) fn ensure(state:&Shared,theme:&fm_contracts::ThemeSnapshot,cx:&mut App){
 let view=state.borrow().find.controls.clone();
 if let Some(view)=view{view.update(cx,|s,cx|{
  let current=s.theme.read(cx);
  if current.canvas!=theme.canvas||current.text!=theme.text||current.muted!=theme.muted||current.raised!=theme.raised||current.border!=theme.border||current.accent!=theme.accent||current.details_font_size!=theme.details_font_size||current.font_size!=theme.font_size{
   s.theme.update(cx,|t,cx|{*t=theme.clone();cx.notify();});
  }
  let restart=state.borrow().find.needs_restart;if restart{s.changed(cx);}
 });}else{let view=cx.new(|cx|FindView::new(state,theme,cx));state.borrow_mut().find.controls=Some(view);}
}
