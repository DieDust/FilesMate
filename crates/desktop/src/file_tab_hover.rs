//! Navigation only. Drop authority remains in the original payload and existing capture path.
use crate::*;
const DWELL:Duration=Duration::from_millis(450);
#[derive(Default)]
pub(crate) struct State { pending:Option<Pending> }
struct Pending {session:u64,target:LocatedFile,bounds:Bounds<Pixels>,claim:host_collection::bridge::DropClaim,since:Instant,tab_order:Vec<u64>}
fn ready(since:Instant,now:Instant,active_drag:bool,inside:bool,claim:bool,target:bool)->bool{
    active_drag&&inside&&claim&&target&&now.saturating_duration_since(since)>=DWELL
}
impl Browser {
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
 pub(crate) fn file_tab_hover_tick(&mut self,w:&mut Window,cx:&mut Context<Self>){
    let Some(p)=self.functionality.file_tab_hover.pending.as_ref()else{return;};
    let inside=p.bounds.contains(&w.mouse_position());
    let target=p.tab_order.iter().copied().eq(self.tabs.iter().map(|t|t.session.id))&&self.session_closing.is_none()&&self.tabs[self.active].session.id!=p.session&&self.tabs.iter().any(|t|t.session.id==p.session&&t.kind==TabKind::Directory&&t.pending_tab_admission.is_none()&&t.session.directory==p.target.path&&t.root_file.as_ref()==Some(&p.target));
    let dragging=cx.has_active_drag()&&w.is_window_active();let claim=p.claim.available();
    if !dragging||!inside||!claim||!target {self.functionality.file_tab_hover.pending=None;return;}
    if ready(p.since,Instant::now(),dragging,inside,claim,target){
        let session=p.session;self.functionality.file_tab_hover.pending=None;
        // No selection mutation, source claim consumption or filesystem operation here.
        self.activate_page_host(session,cx);
    }else{w.request_animation_frame();}
 }
}
#[cfg(test)]mod tests {
 use super::*;
 #[test]fn stationary_hover_requires_full_dwell(){let n=Instant::now();assert!(!ready(n,n+Duration::from_millis(449),true,true,true,true));assert!(ready(n,n+DWELL,true,true,true,true));}
 #[test]fn leave_end_cancel_or_closed_target_never_activate(){let n=Instant::now();for i in 0..4{let mut flags=[true;4];flags[i]=false;assert!(!ready(n,n+DWELL,flags[0],flags[1],flags[2],flags[3]));}}
 #[test]fn hover_never_consumes_claim_but_source_change_or_drop_revokes(){let session=Cancel::default();let intent=Cancel::default();let c=host_collection::bridge::DropClaim::bound(session.clone(),intent.clone());let held=c.clone();assert!(held.same_gesture(&c));assert!(held.available());assert!(!held.same_gesture(&host_collection::bridge::DropClaim::default()));assert!(c.take());assert!(!held.available());let c=host_collection::bridge::DropClaim::bound(session,intent.clone());intent.cancel();assert!(!c.available());}
}
