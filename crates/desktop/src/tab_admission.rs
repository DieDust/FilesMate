//! Pending new-page admission. Authority comes only from the matching actor View.
//! No path-only fallback, filesystem access or mutation of another page.
use fm_contracts::{Cancel,LocatedFile,Ticket};
use std::time::{Instant,Duration};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum Decision { Wait,Commit{activate:bool},Rollback,Ignore }
pub(crate) struct Pending {
 pub failure:Option<String>,pub activation_session:u64,
 pub request:u64,pub source_session:u64,pub source_ticket:Ticket,pub ticket:Ticket,pub query:u64,
 pub root:LocatedFile,pub owner:(u64,u64),source_cancel:Cancel,pub cancel_requested:bool,
 activate:bool,terminal:bool,
}
pub(crate) fn preferences_revoke_pending(sort:bool,order:bool,grouping:bool,depth:bool,hidden:bool)->bool {
 sort||order||grouping||depth||hidden
}
impl Pending {
 /// The marker is the uncommitted request's ownership capability. Explicit
 /// user navigation removes it before taking over the page.
 pub fn owned_session(&self,session:u64)->Option<u64>{(session==self.ticket.session).then_some(session)}
 pub fn target_current(&self,ticket:Option<Ticket>,query:u64)->bool{ticket==Some(self.ticket)&&query==self.query}

 pub fn new(request:u64,source_ticket:Ticket,ticket:Ticket,query:u64,root:LocatedFile,
     owner:(u64,u64),source_cancel:Cancel,_now:Instant)->Self {
  Self{failure:None,activation_session:source_ticket.session,request,source_session:source_ticket.session,source_ticket,ticket,query,root,owner,source_cancel,
      cancel_requested:false,activate:true,terminal:false}
 }
 /// Switching away even briefly must not later steal focus when admission completes.
 pub fn observed_active(&mut self,active:u64){if active!=self.activation_session{self.activate=false;}}
 fn newer_open_from(&mut self,active:u64){if active==self.activation_session{self.activate=false;}}
 pub fn live(&self,owner:(u64,u64),source_ticket:Option<Ticket>,_now:Instant)->bool {
  !self.terminal&&self.owner==owner&&source_ticket==Some(self.source_ticket)
   &&!self.source_cancel.is_cancelled()&&!self.cancel_requested
 }
 pub fn cancel(&mut self)->Decision {if self.terminal {Decision::Ignore}else{self.terminal=true;Decision::Rollback}}
 pub fn poll(&mut self,owner:(u64,u64),source_ticket:Option<Ticket>,now:Instant)->Decision {
  if self.terminal{return Decision::Ignore;}if !self.live(owner,source_ticket,now){return self.cancel();}Decision::Wait
 }
 pub fn view(&mut self,ticket:Ticket,query:u64,root:Option<&LocatedFile>,owner:(u64,u64),source_ticket:Option<Ticket>,now:Instant)->Decision {
  if self.terminal||ticket!=self.ticket||query!=self.query{return Decision::Ignore;}
  if !self.live(owner,source_ticket,now){return self.cancel();}
  let Some(root)=root else{return Decision::Wait;};
  if root!=&self.root{return self.cancel();}
  self.terminal=true;Decision::Commit{activate:self.activate}
 }
 pub fn error(&mut self,ticket:Ticket)->Decision {
  if ticket!=self.ticket{return Decision::Ignore;}self.cancel()
 }
 /// Rollback callers must prove the page is still precisely this uncommitted request.
 /// New user navigation or a confirmed page must never be removed.
 pub fn rollback_matches(&self,request:u64,ticket:Ticket,root:&LocatedFile,committed:bool)->bool {
  !committed&&self.request==request&&self.ticket==ticket&&self.root==*root
 }
}
#[cfg(test)] mod tests {
 use super::*;use fm_contracts::{FileId,Lane};
 fn ticket(session:u64,generation:u64)->Ticket{Ticket{session,generation,lane:Lane::Directory}}
 fn root()->LocatedFile{LocatedFile{id:FileId{volume:0,object:9},path:"C:/owned/中文".into()}}
 fn pending(now:Instant)->Pending{Pending::new(12,ticket(1,3),ticket(2,1),0,root(),(4,5),Cancel::default(),now)}
 #[test]fn rootless_view_cannot_confirm(){let n=Instant::now();let mut p=pending(n);assert_eq!(p.view(ticket(2,1),0,None,(4,5),Some(ticket(1,3)),n),Decision::Wait);}
 #[test]fn exact_first_view_commits_once_and_late_error_cannot_rollback(){let n=Instant::now();let mut p=pending(n);assert_eq!(p.view(ticket(2,1),0,Some(&root()),(4,5),Some(ticket(1,3)),n),Decision::Commit{activate:true});assert_eq!(p.error(ticket(2,1)),Decision::Ignore);}
 #[test]fn old_query_ticket_and_other_request_are_not_admission(){let n=Instant::now();let mut p=pending(n);assert_eq!(p.view(ticket(2,0),0,Some(&root()),(4,5),Some(ticket(1,3)),n),Decision::Ignore);assert_eq!(p.view(ticket(2,1),1,Some(&root()),(4,5),Some(ticket(1,3)),n),Decision::Ignore);assert!(!p.rollback_matches(99,ticket(2,1),&root(),false));}
 #[test]fn full_root_identity_and_path_must_match(){let n=Instant::now();for changed_path in [false,true]{let mut p=pending(n);let mut r=root();if changed_path{r.path="C:/owned/replacement".into();}else{r.id.object+=1;}assert_eq!(p.view(ticket(2,1),0,Some(&r),(4,5),Some(ticket(1,3)),n),Decision::Rollback);}}
 #[test]fn switch_away_and_back_does_not_rearm_autoactivation(){let n=Instant::now();let mut p=pending(n);p.observed_active(3);p.observed_active(1);assert_eq!(p.view(ticket(2,1),0,Some(&root()),(4,5),Some(ticket(1,3)),n),Decision::Commit{activate:false});}
 #[test]fn slow_tab_can_finish_without_stealing_the_later_click(){
  let n=Instant::now();let mut slow=pending(n);
  let source=ticket(1,3);let dest=ticket(3,1);
  let mut newer=Pending::new(13,source,dest,0,root(),(4,5),Cancel::default(),n);
  slow.newer_open_from(source.session);
  assert_eq!(newer.view(dest,0,Some(&root()),(4,5),Some(source),n),Decision::Commit{activate:true});
  assert_eq!(slow.view(ticket(2,1),0,Some(&root()),(4,5),Some(source),n),Decision::Commit{activate:false});
 }
 #[test]fn close_or_new_source_navigation_cancels(){let n=Instant::now();for source in [None,Some(ticket(1,4))]{let mut p=pending(n);assert_eq!(p.poll((4,5),source,n),Decision::Rollback);}}
 #[test]fn whole_entity_or_tab_window_transfer_cancels(){let n=Instant::now();for owner in [(4,6),(9,5)]{let mut p=pending(n);assert_eq!(p.poll(owner,Some(ticket(1,3)),n),Decision::Rollback);}}
 #[test]fn queue_wait_does_not_invent_a_shorter_deadline_and_cancel_is_terminal(){let n=Instant::now();let mut p=pending(n);assert_eq!(p.poll((4,5),Some(ticket(1,3)),n+Duration::from_secs(600)),Decision::Wait);assert_eq!(p.error(ticket(2,1)),Decision::Rollback);assert_eq!(p.error(ticket(2,1)),Decision::Ignore);let mut p=pending(n);p.source_cancel.cancel();assert_eq!(p.poll((4,5),Some(ticket(1,3)),n),Decision::Rollback);}
 #[test]fn new_navigation_or_committed_page_cannot_be_removed(){let n=Instant::now();let p=pending(n);assert!(!p.rollback_matches(12,ticket(2,2),&root(),false));assert!(!p.rollback_matches(12,ticket(2,1),&root(),true));assert!(p.rollback_matches(12,ticket(2,1),&root(),false));}
}

/// Embedded peers do not render their own tab strip. An owner bridge must
/// preserve the peer's source authority before they can request a new tab.
pub(crate) fn new_tab_host_supported(embedded:bool)->bool{!embedded}
impl crate::Browser {
 pub(crate) fn reject_embedded_new_tab(&mut self,cx:&mut gpui::Context<Self>)->bool {
  let embedded=self.workspace.as_ref().is_some_and(|binding|binding.embedded.is_some());
  if new_tab_host_supported(embedded){return false;}
  self.operation_error(fm_settings::localization::tr("副栏暂不支持打开新标签；请在主栏打开。未创建新标签").into(),cx);
  true
 }

 pub(crate) fn cancel_tab_admissions_for_preferences(&mut self,sort:bool,order:bool,grouping:bool,depth:bool,hidden:bool,cx:&mut gpui::Context<Self>){
  if !preferences_revoke_pending(sort,order,grouping,depth,hidden){return;}
  let mut any=false;
  for tab in &mut self.tabs {if let Some(pending)=&mut tab.pending_tab_admission {
   pending.cancel_requested=true;any=true;
  }}
  if any {self.poll_tab_admissions(cx);}
 }

 pub(crate) fn observe_admission_focus(&mut self){
  let active=self.tabs[self.active].session.id;
  for tab in &mut self.tabs {if let Some(pending)=&mut tab.pending_tab_admission{pending.observed_active(active);}}
 }
 pub(crate) fn begin_verified_new_tab(&mut self,source:u64,input:fm_application::input_path::Target,cx:&mut gpui::Context<Self>){
  let file=&input.directory;
  let p=&self.preferences.read(cx).prefs;
  let options=crate::folder_view_memory::options(p,Some(file.path.as_path()));
  let saved=fm_settings::SavedTab{page_kind:fm_settings::SavedPageKind::Directory,pinned:false,custom_title:None,panes:None,
   directory:fm_contracts::SavedRoot{id:Some(file.id),path:file.path.clone()},
   options,
   scope:p.search_scope,depth:p.recursive_depth,recursive:Some(p.view.default_recursive),sleeping:false,view:None,unavailable:None,back:vec![],forward:vec![]};
  if let Some(index)=self.begin_tab_admission(source,saved,cx){
   self.restore_admitted_input(index,input);
  }
 }
 pub(crate) fn begin_tab_admission(&mut self,source:u64,saved:fm_settings::SavedTab,cx:&mut gpui::Context<Self>)->Option<usize>{
  // Final allocation gate also covers clone and late native-verified NewTab.
  // The navigation dispatcher has already released its exact request intent.
  if self.reject_embedded_new_tab(cx){return None;}
  if self.tabs.len()>=fm_settings::TAB_LIMIT{
   self.operation_error(fm_settings::localization::tr("标签已达上限，未替换当前页面。").into(),cx);return None;
  }
  let source_tab=self.tabs.iter().find(|tab|tab.session.id==source)?;
  let source_ticket=source_tab.directory_ticket?;
  let root=saved.directory.located()?;
  let owner=self.session_window.map(|w|(cx.entity_id().as_u64(),w.window_id().as_u64()))?;
  let source_cancel=source_tab.task.clone();let activation=self.tabs[self.active].session.id;
  self.stash_search_draft(cx);
  let index=match self.add_tab_saved(root.path.clone(),crate::TabKind::Directory,Some(&saved),cx){Ok(i)=>i,Err(e)=>{self.operation_error(e,cx);return None;}};
  #[cfg(feature="experimental-compact-index")]
  let target_ticket=self.tabs[index].directory_ticket.or_else(||self.tabs[index].experimental.as_ref().and_then(|p|p.proposed_ticket()));
  #[cfg(not(feature="experimental-compact-index"))]
  let target_ticket=self.tabs[index].directory_ticket;
  let Some(ticket)=target_ticket else {
   let mut rejected=self.tabs.remove(index);rejected.task.cancel();
   let _=self.directories.client.send(crate::DirectoryCommand::Close(rejected.session.id));
   self.operation_error(fm_settings::localization::tr("新标签未能开始加载，原页面已保留").into(),cx);return None;
  };
  let mut pending=Pending::new(crate::next(),source_ticket,ticket,self.tabs[index].query_generation,root,owner,source_cancel,Instant::now());
  pending.activation_session=activation;
  // The latest accepted request owns focus. A slower request can still finish in its own tab.
  for earlier in self.tabs.iter_mut().filter_map(|tab| tab.pending_tab_admission.as_mut()) {
   earlier.newer_open_from(activation);
  }
  self.tabs[index].pending_tab_admission=Some(pending);
  // No activation or successful persistence until the actor confirms this exact root.
  cx.notify();
  Some(index)
 }
 pub(crate) fn poll_tab_admissions(&mut self,cx:&mut gpui::Context<Self>){
  self.observe_admission_focus();
  let owner=self.session_window.map(|w|(cx.entity_id().as_u64(),w.window_id().as_u64()));
  let mut outcomes=Vec::new();
  for index in 0..self.tabs.len(){
   let Some(mut pending)=self.tabs[index].pending_tab_admission.take()else{continue;};
   let source=self.tabs.iter().find(|tab|tab.session.id==pending.source_session).and_then(|tab|tab.directory_ticket);
   // A stale queued View is harmless; a changed CURRENT page generation is
   // not: the still-owned transaction must terminate rather than await forever.
   #[cfg(feature="experimental-compact-index")]
   let target_ticket=self.tabs[index].directory_ticket.or_else(||self.tabs[index].experimental.as_ref().and_then(|p|p.proposed_ticket()));
   #[cfg(not(feature="experimental-compact-index"))]
   let target_ticket=self.tabs[index].directory_ticket;
   if !pending.target_current(target_ticket,self.tabs[index].query_generation) {
    pending.failure.get_or_insert_with(||"Pending new tab identity changed; request cancelled".into());
   }
   let decision=if pending.failure.is_some(){pending.error(pending.ticket)}else if let Some(owner)=owner {
    let check=pending.poll(owner,source,Instant::now());
    if check!=Decision::Wait {check}else if let Some(view)=&self.tabs[index].view {
     pending.view(view.ticket,view.query_generation,view.root_file.as_ref(),owner,source,Instant::now())
    }else{Decision::Wait}
   }else{pending.cancel()};
   match decision {
    Decision::Commit{activate}=>outcomes.push((self.tabs[index].session.id,pending,activate,true)),
    Decision::Rollback=>outcomes.push((self.tabs[index].session.id,pending,false,false)),
    _=>self.tabs[index].pending_tab_admission=Some(pending),
   }
  }
  for (session,pending,activate,committed) in outcomes {
   let Some(index)=self.tabs.iter().position(|tab|tab.session.id==session)else{continue;};
   if committed {
    if activate&&self.tabs[self.active].session.id==pending.activation_session {self.activate_page_host(session,cx);}
    self.persist_workspace(cx);cx.notify();continue;
   }
   // No event/callback intervenes between take and this exact request rollback.
   // If an explicit new navigation took over the page it would already have cleared its marker.
   let Some(owned_session)=pending.owned_session(self.tabs[index].session.id) else {
    // Never discard the capability silently or close a different page.
    self.tabs[index].pending_tab_admission=Some(pending);
    self.operation_error("Pending new tab ownership mismatch; no other page was closed".into(),cx);
    continue;
   };
   let active=self.tabs[self.active].session.id;
   if self.tabs.len()==1 {if let Err(e)=self.ensure_recovery_home(cx){self.tabs[index].pending_tab_admission=Some(pending);self.operation_error(e,cx);continue;}}
   let mut tab=self.tabs.remove(index);tab.task.cancel();
   crate::workspace_host::release_inspector(&mut tab,cx);
   let _=self.directories.client.send(crate::DirectoryCommand::Close(owned_session));
   let next=if active==session{pending.activation_session}else{active};
   self.active=self.tabs.iter().position(|tab|tab.session.id==next).unwrap_or(index.min(self.tabs.len()-1));
   if active==session {self.update_path(cx);self.after_page_activation(cx);}
   let error=pending.failure.as_deref().map(crate::directory_read_status::directory_message)
      .unwrap_or_else(||fm_settings::localization::tr("新标签请求已取消，原页面已保留").into());
   self.operation_error(error,cx);self.persist_workspace(cx);cx.notify();
  }
 }
}

#[cfg(test)] mod late_cancel_tests {
 use super::*;use fm_contracts::{FileId,Lane};
 #[test]fn explicit_cancel_rejects_late_view_error_and_return_to_source(){
  let n=Instant::now();let source=Ticket{session:1,generation:1,lane:Lane::Directory};let target=Ticket{session:2,..source};
  let root=LocatedFile{id:FileId{volume:1,object:2},path:"C:/owned".into()};
  let mut p=Pending::new(9,source,target,0,root.clone(),(3,4),Cancel::default(),n);
  p.observed_active(8);p.cancel_requested=true;p.observed_active(1);
  assert_eq!(p.poll((3,4),Some(source),n),Decision::Rollback);
  assert_eq!(p.view(target,0,Some(&root),(3,4),Some(source),n),Decision::Ignore);
  assert_eq!(p.error(target),Decision::Ignore);
 }
}

#[cfg(test)] mod options_cancellation_tests {
 use super::*;use fm_contracts::{FileId,Lane};
 fn pending()->Pending{let source=Ticket{session:1,generation:1,lane:Lane::Directory};Pending::new(7,source,Ticket{session:2,..source},0,LocatedFile{id:FileId{volume:0,object:1},path:"C:/owned".into()},(3,4),Cancel::default(),Instant::now())}
 #[test]fn observer_preference_changes_revoke_only_when_options_change(){
  assert!(!preferences_revoke_pending(false,false,false,false,false));
  for i in 0..5 {let mut flags=[false;5];flags[i]=true;assert!(preferences_revoke_pending(flags[0],flags[1],flags[2],flags[3],flags[4]));}
 }
 #[test]fn drift_terminates_owned_request_and_close_identity_is_original_session(){
  for (ticket,query) in [(None,0),(Some(Ticket{session:2,generation:2,lane:Lane::Directory}),0),(Some(Ticket{session:2,generation:1,lane:Lane::Directory}),1)] {
   let mut p=pending();assert!(!p.target_current(ticket,query));
   assert_eq!(p.error(p.ticket),Decision::Rollback);assert_eq!(p.owned_session(2),Some(2));assert_eq!(p.owned_session(9),None);
   assert_eq!(p.view(p.ticket,p.query,Some(&p.root.clone()),p.owner,Some(p.source_ticket),Instant::now()),Decision::Ignore);
  }
 }
 #[test]fn options_cancel_cannot_late_commit_and_no_change_preserves_current_admission(){
  let mut p=pending();assert!(p.target_current(Some(p.ticket),p.query));
  p.cancel_requested=preferences_revoke_pending(false,false,false,true,false);
  assert_eq!(p.poll(p.owner,Some(p.source_ticket),Instant::now()),Decision::Rollback);
  assert_eq!(p.error(p.ticket),Decision::Ignore);
 }
}

#[cfg(test)] mod embedded_host_tests {
 #[test] fn embedded_peer_cannot_admit_hidden_new_tab(){assert!(!super::new_tab_host_supported(true));}
 #[test] fn ordinary_and_top_level_workspace_hosts_remain_supported(){assert!(super::new_tab_host_supported(false));}
}
