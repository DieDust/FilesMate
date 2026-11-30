//! Modal conflict presentation; choices remain bound to the exact pending item.
use super::*;
#[derive(Default)]pub(crate) struct State{shown:Option<FileConflict>}
const BUTTONS:[&str;4]=["conflict-cancel","conflict-keep","conflict-skip","conflict-replace"];
pub(crate) fn permits_route(route:&semantic::Route)->bool{matches!(route,semantic::Route::Button{key,..} if BUTTONS.contains(key))}
pub(crate) fn isolate_navigation(root:gpui::Div)->gpui::Div{root.capture_action(|_:&NewTab,_,cx|cx.stop_propagation()).capture_action(|_:&NewFileWindow,_,cx|cx.stop_propagation()).capture_action(|_:&SplitWorkspace,_,cx|cx.stop_propagation()).capture_action(|_:&ReopenClosedTab,_,cx|cx.stop_propagation()).capture_action(|_:&SleepTab,_,cx|cx.stop_propagation()).capture_action(|_:&BackDirectory,_,cx|cx.stop_propagation()).capture_action(|_:&ForwardDirectory,_,cx|cx.stop_propagation()).capture_action(|_:&ParentDirectory,_,cx|cx.stop_propagation()).capture_action(|_:&FocusAddress,_,cx|cx.stop_propagation()).capture_action(|_:&PinCurrent,_,cx|cx.stop_propagation()).capture_action(|_:&ShiftTabLeft,_,cx|cx.stop_propagation()).capture_action(|_:&ShiftTabRight,_,cx|cx.stop_propagation()).capture_action(|_:&OpenSettings,_,cx|cx.stop_propagation()).capture_action(|_:&CloseTab,_,cx|cx.stop_propagation()).capture_action(|_:&NewSearch,_,cx|cx.stop_propagation())}
fn same_pending(a:&FileConflict,b:&FileConflict)->bool{a.operation==b.operation&&a.item==b.item&&a.source==b.source&&a.existing==b.existing&&a.directory==b.directory}
impl Browser{
 pub(crate) fn decide_conflict_card(&mut self,expected:&FileConflict,choice:ConflictChoice,cx:&mut Context<Self>){
  self.operations.update(cx,|h,cx|{if h.conflict.as_ref().is_some_and(|now|same_pending(now,expected)){h.decide(choice,cx);}});
  self.restore_list_focus=true;cx.notify();
 }
 pub(crate) fn conflict_card_key(&mut self,e:&KeyDownEvent,w:&mut Window,cx:&mut Context<Self>)->bool{
  let Some(expected)=self.operations.read(cx).conflict.clone()else{return false};
  match e.keystroke.key.as_str(){
   "escape"=>self.decide_conflict_card(&expected,ConflictChoice::Cancel,cx),
   "tab"=>{let handles:Vec<_>=BUTTONS.iter().map(|id|self.semantic_focus(button_ids::node(id),cx)).collect();let current=handles.iter().position(|f|f.is_focused(w)).unwrap_or(0);let next=if e.keystroke.modifiers.shift{(current+handles.len()-1)%handles.len()}else{(current+1)%handles.len()};w.focus(&handles[next]);},
   _=>{}
  }cx.stop_propagation();true
 }
 pub(crate) fn render_conflict_card(&mut self,w:&mut Window,cx:&mut Context<Self>)->Option<AnyElement>{
  let Some(c)=self.operations.read(cx).conflict.clone()else{self.conflict_card.shown=None;return None};
  if self.conflict_card.shown.as_ref().is_none_or(|shown|!same_pending(shown,&c)){self.conflict_card.shown=Some(c.clone());w.focus(&self.semantic_focus(button_ids::node("conflict-cancel"),cx));}
  let t=self.theme.read(cx).clone();let width=(f32::from(w.viewport_size().width)-32.).clamp(1.,560.);let height=(f32::from(w.viewport_size().height)-32.).max(1.);
  let name=c.existing.path.file_name().unwrap_or(c.existing.path.as_os_str()).to_string_lossy().into_owned();
  let mut choices=div().flex().flex_col().gap(px(8.));
  for(id,label,choice)in[("conflict-cancel","取消剩余操作",ConflictChoice::Cancel),("conflict-keep","保留两者",ConflictChoice::KeepBoth),("conflict-skip","跳过",ConflictChoice::Skip),("conflict-replace","替换并保留撤销",ConflictChoice::Replace)]{
   let expected=c.clone();choices=choices.child(self.button(id,label,move|s,cx|s.decide_conflict_card(&expected,choice,cx),cx));
  }
  let panel=div().id("same-name-conflict-card").w(px(width)).max_h(px(height)).overflow_y_scroll().flex().flex_col().gap(px(12.)).p(px(20.))
   .rounded(px(crate::ui_style::Metrics::new(&t).card_radius)).border_1().border_color(rgb(t.border)).bg(crate::ui_style::surface(&t,t.panel)).shadow_md().occlude()
   .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).on_mouse_down(MouseButton::Right,|_,_,cx|cx.stop_propagation())
   .child(div().text_size(px(t.font_size+3.)).child("已存在同名对象"))
   .child(div().whitespace_normal().child(name))
   .child(div().text_size(px(t.details_font_size)).whitespace_normal().child(format!("来源：{}",c.source.path.display())))
   .child(div().text_size(px(t.details_font_size)).whitespace_normal().child(format!("已有对象：{}",c.existing.path.display())))
   .child(div().text_color(rgb(t.muted)).whitespace_normal().child("请选择如何处理此项。不会自动替换；按 Esc 可取消剩余操作。"))
   .child(choices);
  Some(div().absolute().inset_0().flex().items_center().justify_center().p(px(16.)).bg(rgba(0x00000055)).occlude()
   .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).on_mouse_down(MouseButton::Right,|_,_,cx|cx.stop_propagation()).child(panel).into_any_element())
 }
}
#[cfg(test)]mod tests{use super::*;
 fn conflict()->FileConflict{let f=fm_contracts::LocatedFile{path:r"C:\fixture\same".into(),id:fm_contracts::FileId{volume:1,object:2}};FileConflict{operation:10,item:0,source:f.clone(),existing:f,directory:true}}
 #[test]fn stale_card_never_resolves_another_item(){let a=conflict();let mut b=a.clone();assert!(same_pending(&a,&b));b.item+=1;assert!(!same_pending(&a,&b));b=a.clone();b.operation+=1;assert!(!same_pending(&a,&b));}
 #[test]fn replacement_or_path_change_invalidates_card(){let a=conflict();let mut b=a.clone();b.existing.path=r"C:\fixture\other".into();assert!(!same_pending(&a,&b));b=a.clone();b.existing.id.object+=1;assert!(!same_pending(&a,&b));}
 #[test]fn obscured_semantic_routes_are_blocked(){let run:semantic::Command=std::rc::Rc::new(|_,_|{});for key in BUTTONS{assert!(permits_route(&semantic::Route::Button{key,run:run.clone()}));}assert!(!permits_route(&semantic::Route::Button{key:"toolbar-new-folder",run}));assert!(!permits_route(&semantic::Route::Input(semantic::InputKind::Path)));}
 #[test]fn safe_default_and_no_implicit_replace(){assert_eq!(BUTTONS[0],"conflict-cancel");assert_eq!(BUTTONS[3],"conflict-replace");}
}
