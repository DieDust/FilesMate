//! Navigation only. Drop authority remains in the original payload and existing capture path.
//! Supports spring-loaded hover activation for both dragged files (`FileDrag`) and dragged tabs
//! (`TabDrag`, `FolderTabDrag`, `PaneTitleDrag`) so users can dwell on a background top tab to
//! enter it and seamlessly drop into its split-screen zones or folder-tab strip.
use crate::*;
const DWELL:Duration=Duration::from_millis(450);
#[derive(Default)]
pub(crate) struct State {
    pending:Option<Pending>,
    tab_drag:Option<TabDragPending>,
}
struct Pending {session:u64,target:LocatedFile,bounds:Bounds<Pixels>,claim:host_collection::bridge::DropClaim,since:Instant,tab_order:Vec<u64>}
struct TabDragPending {
    session:u64,
    source_session:Option<u64>,
    bounds:Bounds<Pixels>,
    since:Instant,
    tab_order:Vec<u64>,
}
fn ready(since:Instant,now:Instant,active_drag:bool,inside:bool,claim:bool,target:bool)->bool{
    active_drag&&inside&&claim&&target&&now.saturating_duration_since(since)>=DWELL
}
fn dwell_fraction(since:Instant,now:Instant)->f32{
    (now.saturating_duration_since(since).as_secs_f32() / DWELL.as_secs_f32()).clamp(0., 1.)
}
impl Browser {
 pub(crate) fn tab_hover_progress(&self,session:u64)->Option<f32>{
    let now=Instant::now();
    if let Some(p)=self.functionality.file_tab_hover.pending.as_ref().filter(|p|p.session==session){
        return Some(dwell_fraction(p.since,now));
    }
    if let Some(p)=self.functionality.file_tab_hover.tab_drag.as_ref().filter(|p|p.session==session){
        return Some(dwell_fraction(p.since,now));
    }
    None
 }
 pub(crate) fn file_tab_hover_move(&mut self,session:u64,event:&DragMoveEvent<FileDrag>,w:&mut Window,cx:&mut Context<Self>){
    let inside=event.bounds.contains(&event.event.position);
    if !inside {if self.functionality.file_tab_hover.pending.as_ref().is_some_and(|p|p.session==session){self.functionality.file_tab_hover.pending=None;}return;}
    let source=event.drag(cx);
    let target=self.tabs.iter().find(|t|t.session.id==session&&t.kind==TabKind::Directory&&t.pending_tab_admission.is_none()).and_then(|t|t.root_file.clone().filter(|f|f.path==t.session.directory));
    let allowed=self.tabs[self.active].session.id!=session&&source.claim.available()&&self.session_closing.is_none()&&w.is_window_active();
    let Some(target)=target.filter(|_|allowed)else{self.functionality.file_tab_hover.pending=None;return;};
    if let Some(p)=self.functionality.file_tab_hover.pending.as_mut(){
        if p.session==session&&p.target==target&&p.claim.same_gesture(&source.claim){p.bounds=event.bounds;return;}
    }
    self.functionality.file_tab_hover.pending=Some(Pending{session,target,bounds:event.bounds,claim:source.claim.clone(),since:Instant::now(),tab_order:self.tabs.iter().map(|t|t.session.id).collect()});
    cx.notify(); // first frame; animation requests only from render context
 }
 pub(crate) fn tab_drag_hover_move(
    &mut self,
    session:u64,
    source_session:Option<u64>,
    bounds:Bounds<Pixels>,
    position:Point<Pixels>,
    w:&mut Window,
    cx:&mut Context<Self>,
 ){
    let inside=bounds.contains(&position);
    if !inside {
        if self.functionality.file_tab_hover.tab_drag.as_ref().is_some_and(|p|p.session==session) {
            self.functionality.file_tab_hover.tab_drag=None;
            cx.notify();
        }
        return;
    }
    let valid_target=self.tabs.iter().any(|t| {
        t.session.id==session
            && t.pending_tab_admission.is_none()
            && t.kind!=TabKind::Settings
    });
    let allowed=valid_target
        && self.tabs[self.active].session.id!=session
        && source_session!=Some(session)
        && self.session_closing.is_none()
        && w.is_window_active();
    if !allowed {
        if self.functionality.file_tab_hover.tab_drag.as_ref().is_some_and(|p|p.session==session) {
            self.functionality.file_tab_hover.tab_drag=None;
            cx.notify();
        }
        return;
    }
    if let Some(p)=self.functionality.file_tab_hover.tab_drag.as_mut() {
        if p.session==session && p.source_session==source_session {
            p.bounds=bounds;
            return;
        }
    }
    self.functionality.file_tab_hover.tab_drag=Some(TabDragPending{
        session,
        source_session,
        bounds,
        since:Instant::now(),
        tab_order:self.tabs.iter().map(|t|t.session.id).collect(),
    });
    cx.notify();
 }
 pub(crate) fn file_tab_hover_tick(&mut self,w:&mut Window,cx:&mut Context<Self>){
    let dragging=cx.has_active_drag()&&w.is_window_active();
    if let Some(p)=self.functionality.file_tab_hover.pending.as_ref(){
        let inside=p.bounds.contains(&w.mouse_position());
        let target=p.tab_order.iter().copied().eq(self.tabs.iter().map(|t|t.session.id))&&self.session_closing.is_none()&&self.tabs[self.active].session.id!=p.session&&self.tabs.iter().any(|t|t.session.id==p.session&&t.kind==TabKind::Directory&&t.pending_tab_admission.is_none()&&t.session.directory==p.target.path&&t.root_file.as_ref()==Some(&p.target));
        let claim=p.claim.available();
        if !dragging||!inside||!claim||!target {
            self.functionality.file_tab_hover.pending=None;
        } else if ready(p.since,Instant::now(),dragging,inside,claim,target){
            let session=p.session;self.functionality.file_tab_hover.pending=None;
            // No selection mutation, source claim consumption or filesystem operation here.
            self.activate_page_host(session,cx);
        }else{w.request_animation_frame();}
    }
    if let Some(p)=self.functionality.file_tab_hover.tab_drag.as_ref(){
        let inside=p.bounds.contains(&w.mouse_position());
        let target=p.tab_order.iter().copied().eq(self.tabs.iter().map(|t|t.session.id))
            && self.session_closing.is_none()
            && self.tabs[self.active].session.id!=p.session
            && p.source_session!=Some(p.session)
            && self.tabs.iter().any(|t|t.session.id==p.session&&t.pending_tab_admission.is_none()&&t.kind!=TabKind::Settings);
        if !dragging||!inside||!target {
            self.functionality.file_tab_hover.tab_drag=None;
        } else if ready(p.since,Instant::now(),dragging,inside,true,target) {
            let session=p.session;
            self.functionality.file_tab_hover.tab_drag=None;
            // Clear any transient reorder indicator on the tab bar so the user can smoothly
            // drag straight down into the newly activated tab's split-screen drop zones.
            self.functionality.insertion.borrow_mut().cancel(Instant::now());
            crate::debug_console::emit(
                crate::debug_console::Category::Action,
                "tab.hover_switch",
                "拖拽标签页悬停自动切换进入目标标签",
                format!("target_session={session}"),
                self.tabs.iter().find(|t| t.session.id == session).map(|t| t.session.directory.display().to_string()),
            );
            self.activate_page_host(session,cx);
        } else {
            w.request_animation_frame();
        }
    }
 }
}
#[cfg(test)]mod tests {
 use super::*;
 #[test]fn stationary_hover_requires_full_dwell(){let n=Instant::now();assert!(!ready(n,n+Duration::from_millis(449),true,true,true,true));assert!(ready(n,n+DWELL,true,true,true,true));}
 #[test]fn leave_end_cancel_or_closed_target_never_activate(){let n=Instant::now();for i in 0..4{let mut flags=[true;4];flags[i]=false;assert!(!ready(n,n+DWELL,flags[0],flags[1],flags[2],flags[3]));}}
 #[test]fn hover_never_consumes_claim_but_source_change_or_drop_revokes(){let session=Cancel::default();let intent=Cancel::default();let c=host_collection::bridge::DropClaim::bound(session.clone(),intent.clone());let held=c.clone();assert!(held.same_gesture(&c));assert!(held.available());assert!(!held.same_gesture(&host_collection::bridge::DropClaim::default()));assert!(c.take());assert!(!held.available());let c=host_collection::bridge::DropClaim::bound(session,intent.clone());intent.cancel();assert!(!c.available());}
 #[test]fn dwell_progress_scales_smoothly_and_clamps(){
  let n=Instant::now();
  assert_eq!(dwell_fraction(n, n), 0.0);
  assert!((dwell_fraction(n, n + Duration::from_millis(225)) - 0.5).abs() < 0.01);
  assert_eq!(dwell_fraction(n, n + Duration::from_millis(900)), 1.0);
 }
}
