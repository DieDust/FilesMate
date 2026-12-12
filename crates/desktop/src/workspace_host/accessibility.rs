//! One native bridge for the workspace HWND. Panel node IDs and captured epochs
//! are translated at the boundary; actions retain the Browser's original gates.
use super::{host::Host,model::PanelId};
use crate::*;
use fm_platform_windows::accessibility::{Action,Node,NodeId,Role,TreeId,TreeInfo,TreeUpdate,Request};
use std::collections::BTreeMap;
#[derive(Clone)]
enum Target { Host(u64),Panel{panel:PanelId,local:NodeId,epoch:u64} }
pub(super) struct Accessibility {
 bridge:semantic::NativeBridge,
 wake_panel:Option<gpui::EntityId>,
 routes:BTreeMap<NodeId,Target>,
 ids:BTreeMap<(PanelId,NodeId),NodeId>,next:u64,
 epoch:u64,previous:Option<TreeUpdate>,panels:Vec<(PanelId,u64)>,active:Option<PanelId>,
 pending:Vec<Request>,
}
impl Accessibility {
 pub fn new(hwnd:isize)->Self {Self{wake_panel:None,bridge:std::rc::Rc::new(std::cell::RefCell::new(fm_platform_windows::accessibility::Bridge::workspace(hwnd))),routes:Default::default(),ids:Default::default(),next:1<<56,epoch:0,previous:None,panels:vec![],active:None,pending:vec![]}}
 fn id(&mut self,panel:PanelId,local:NodeId)->NodeId {*self.ids.entry((panel,local)).or_insert_with(||{self.next+=1;NodeId(self.next)})}
 pub fn poll(&mut self)->bool {
  let bridge=self.bridge.borrow();
  for _ in 0..fm_platform_windows::accessibility::ACTION_QUEUE {match bridge.rx.try_recv(){Ok(r)=>self.pending.push(r),Err(_)=>break}}
  !self.pending.is_empty()
 }
}
pub(crate) fn poll(binding:Option<&super::host::Binding>,cx:&mut App) {
 if let Some(host)=binding.and_then(|b|b.host.as_ref()) {let _=host.update(cx,|host,cx|{if host.accessibility.as_mut().is_some_and(|a|a.poll()){cx.notify();}});}
}
impl Host {
 fn accessible_panel(&self,id:PanelId,cx:&App)->Option<Entity<Browser>> {
  for panel in &self.topology.panels {
   if panel.id==id {return Some(panel.content.clone());}
   let browser=panel.content.read(cx);
   for peer in browser.tabs[browser.active].panes.model.visible() {
    if peer.read(cx).workspace.as_ref().is_some_and(|binding|binding.panel==id) {return Some(peer.clone());}
   }
  }None
 }

 pub(super) fn queue_accessibility(&mut self,w:&mut Window,cx:&mut Context<Self>) {
  let requests=self.accessibility.as_mut().map(|a|std::mem::take(&mut a.pending)).unwrap_or_default();
  if requests.is_empty(){return}let host=cx.weak_entity();
  w.defer(cx,move|w,cx|{let _=host.update(cx,|host,cx|{for mut request in requests {
   let Some(a)=&host.accessibility else{continue};
   let current_epoch = request.epoch == a.epoch;
   match a.routes.get(&request.request.target_node).cloned() {
    Some(Target::Host(id))=>{
     if !current_epoch { continue; }
     if request.request.action==Action::Focus {if let Some(f)=host.accessibility_focus.get(&id){w.focus(f)}}
     else if request.request.action==Action::Click {host.accessible_command(id,w,cx);}
    },
    Some(Target::Panel{panel,local,epoch})=>{
     if let Some(content)=host.accessible_panel(panel,cx) {
      if !current_epoch && !content.read(cx).accepts_file_menu_click(local, request.request.action) {
       record(serde_json::json!({"event":"workspace_accessibility_stale"}));
       continue;
      }
      request.epoch=epoch;request.request.target_node=local;
      content.update(cx,|browser,cx|{browser.accessibility_pending.push(request);browser.accessibility_actions(w,cx);});
     }
    },None=>{}
   }
  }});});
 }
 pub(super) fn publish_accessibility(&mut self,frame:&semantic::Frame,cx:&mut Context<Self>)->Option<Box<dyn FnOnce()>> {
  let a=self.accessibility.as_mut()?;let f=frame.borrow();
  let mut nodes:Vec<_>=f.nodes.iter().map(|(id,(n,_))|(*id,n.clone())).collect();
  let mut routes:BTreeMap<NodeId,Target>=f.nodes.iter().filter(|(_, (node,_))|node.supports_action(Action::Click)).map(|(id,_)|(*id,Target::Host(id.0))).collect();
  let mut focus=f.focus;let mut panel_roots=vec![];let mut epochs=vec![];let mut keep=std::collections::BTreeSet::new();
  let panels:Vec<_>=self.topology.panels.iter().flat_map(|panel|{
   let browser=panel.content.read(cx);
   let mut panes=vec![(panel.id,panel.content.clone())];
   panes.extend(browser.tabs[browser.active].panes.model.visible().filter_map(|peer|{
    peer.read(cx).workspace.as_ref().map(|binding|(binding.panel,peer.clone()))
   }));panes
  }).collect();
  // Any live panel can drain the host bridge. Rebind after a pane move.
  if let Some((_, content)) = panels.first()
      && a.wake_panel != Some(content.entity_id()) {
   let wake = content.read(cx).directories.wake_handle();
   a.bridge.borrow_mut().set_wake_callback(std::sync::Arc::new(move || wake.notify()));
   a.wake_panel = Some(content.entity_id());
  }
  for (index,(panel,content)) in panels.iter().enumerate() {
   let Some(frame)=content.read(cx).accessibility_frame.clone() else{continue};let panel_frame=frame.borrow();
   epochs.push((*panel,panel_frame.epoch));
   // Preserve frame order and resolve each parent edge once.
   let mut children = BTreeMap::<NodeId, Vec<NodeId>>::new();
   for (child, (_, parent)) in &panel_frame.nodes {
    if child != parent { children.entry(*parent).or_default().push(a.id(*panel, *child)); }
   }
   for (local,(node,_)) in &panel_frame.nodes {
    keep.insert((*panel,*local));let id=a.id(*panel,*local);
    let mut n=if *local==NodeId(1) {let mut group=Node::new(Role::Group);group.set_label(fm_settings::localization::format("第 {} 栏", &[("0", format!("{}", index+1))]));if let Some(bounds)=node.bounds(){group.set_bounds(bounds)}group} else {node.clone()};
    n.set_children(children.remove(local).unwrap_or_default());
    let author=crate::preview_window::markdown_view::outline_a11y::scoped_author(&format!("fm-panel-{}",panel.0),n.author_id(),local.0);
    n.set_author_id(author);
    if *local==NodeId(1){panel_roots.push(id);}
    if panel_frame.routes.contains_key(local){routes.insert(id,Target::Panel{panel:*panel,local:*local,epoch:panel_frame.epoch});}
    if f.focus==NodeId(1)&&panel_frame.focus!=NodeId(1)&&panel_frame.focus==*local{focus=id;}
    nodes.push((id,n));
   }
  }
  a.ids.retain(|key,_|keep.contains(key));
  for (id,node) in &mut nodes {if *id==NodeId(1){let mut children=node.children().to_vec();children.extend(panel_roots);node.set_children(children);break}}
  let tree=TreeUpdate{nodes,tree:Some(TreeInfo::new(NodeId(1))),tree_id:TreeId::ROOT,focus};
  let changed=super::action_epoch::changed(a.previous.as_ref(),&tree,
      a.panels!=epochs || a.active!=Some(self.topology.active));
  if changed {a.epoch+=1;}
  else if a.previous.as_ref().is_some_and(|previous|previous.focus!=tree.focus) {
   record(serde_json::json!({"event":"workspace_accessibility_focus_same_epoch","epoch":a.epoch,"focus":tree.focus.0}));
  }
  a.previous=Some(tree.clone());a.panels=epochs;a.active=Some(self.topology.active);
  a.routes=routes;
  let events=a.bridge.borrow_mut().publish(a.epoch,tree);
  match events {Ok(events)=>Some(Box::new(move||{if let Some(events)=events{events.raise();}})),Err(error)=>{record(serde_json::json!({"event":"workspace_accessibility_error","error":error}));None}}
 }
 pub(super) fn accessible_command(&mut self,id:u64,w:&mut Window,cx:&mut Context<Self>) {
  match id {69001=>self.new_window(cx),69002=>self.split(cx),69003=>self.collapse(cx),69004=>self.move_active(cx),69005=>w.minimize_window(),69006=>w.zoom_window(),69007=>{if self.request_window_close(w,cx){w.remove_window();}},_=>{}}
 }
 pub(super) fn accessible_control(&mut self,id:u64,label:&str,wide:bool,frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement {
  let focus=self.accessibility_focus.entry(id).or_insert_with(||cx.focus_handle().tab_stop(true)).clone();let key_focus=focus.clone();let click_focus=focus.clone();
  let control=div().id(("workspace-control",id)).occlude().cursor_pointer().when(wide,|d|d.px_3()).when(!wide,|d|d.px_2()) .track_focus(&focus)
   .when(id==69007, |d|d.relative().child(div().opacity(0.).child(label.to_owned()))
       .child(div().absolute().inset_0().flex().items_center().justify_center()
           .child(ui_style::glyph_inherited(ui_catalog::Glyph::Close, 14.))))
   .when(id!=69007, |d|d.child(label.to_owned()))
   .on_click(cx.listener(move|s,e:&ClickEvent,w,cx|{cx.stop_propagation();if !e.is_keyboard(){w.focus(&click_focus);s.accessible_command(id,w,cx);}}))
   .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{if key_focus.is_focused(w)&&matches!(e.keystroke.key.as_str(),"enter"|"space"){cx.stop_propagation();if !e.is_held{s.accessible_command(id,w,cx);}}}));
  semantic::element(control,id,1,Role::Button,label,None,Some(focus),frame).actions(&[Action::Focus,Action::Click]).into_any_element()
 }
}
