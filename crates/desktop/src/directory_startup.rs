use super::*;
/// Queue-only state. Never an actor admission/root identity receipt.
/// One value per live Tab, not a separate unbounded producer queue.
pub(super) struct Pending {pub ticket:Ticket,pub path:PathBuf,pub expected:Option<FileId>,cancel:Cancel}
impl Pending {
 pub(super) fn new(ticket:Ticket,path:PathBuf,expected:Option<FileId>,cancel:Cancel)->Self{Self{ticket,path,expected,cancel}}
 fn matches(&self,ticket:Option<Ticket>,path:&std::path::Path,expected:Option<FileId>,closing:bool)->bool{
  !closing&&!self.cancel.is_cancelled()&&ticket==Some(self.ticket)&&path==self.path&&expected==self.expected
 }
}
/// This is the actual Tab predicate used by capture_action and selected_operation.
/// It has read-only authority, no clipboard/operation hub or file-operation access.
pub(super) fn projection_current(session:&Session,ticket:Option<Ticket>,query:u64,
    view:Option<(Ticket,u64)>,pending:bool,transition:bool,blocked:bool)->bool {
 !pending&&!transition&&!blocked&&view.is_some_and(|(v,q)|ticket==Some(v)&&session.accepts(v)&&q==query)
}
/// Queue-only source cannot hand off an actor session that does not exist yet.
pub(super) fn transfer_pending(pending:Option<&Pending>)->bool{pending.is_some()}
/// Actual first accepted target-View reset, extracted unchanged for direct tests.
/// Saved viewport restoration remains in the existing View path AFTER this reset.
pub(super) fn commit_navigation_frame(frame:&mut Option<NavigationFrame>,top_row:&mut Option<RowId>,
    top:&mut usize,fractional:&mut f32,horizontal:&mut ScrollHandle,scroll:&mut UniformListScrollHandle)
    ->Option<NavigationFrame>{
 let committed=frame.take()?;
 *top_row=None;*top=0;*fractional=0.;*horizontal=ScrollHandle::new();*scroll=UniformListScrollHandle::new();
 Some(committed)
}
impl Browser {
 pub(super) fn poll_directory_startup(&mut self,cx:&mut Context<Self>){
  // Called only by the existing bounded UI drain; one enqueue attempt per drain.
  // No spin, worker, extra timer, renewed deadline, or enlarged command queue.
  let closing=self.session_closing.is_some();
  let Some(index)=self.tabs.iter().position(|t|t.pending_directory_startup.is_some()) else{return;};
  let pending=self.tabs[index].pending_directory_startup.take().unwrap();
  let t=&mut self.tabs[index];
  let expected=t.navigation_expected.or_else(||t.root_file.as_ref().map(|r|r.id));
  if !pending.matches(t.directory_ticket,&t.session.directory,expected,closing){
   // Never alter a newer generation. A still-own stale generation must not stay
   // Loading forever after its retry token is discarded.
   if t.directory_ticket==Some(pending.ticket)&&!closing{
    t.session.state=LoadState::Failed("Queued directory startup was cancelled or its identity changed; refresh to retry".into());
    t.retire_directory_generation();
    if t.navigation_frame.take().is_some() {t.cache.clear();t.view=None;}
    cx.notify();
   }
   return;
  }
  if t.options.query.is_some(){
   if t.pending_tab_admission.is_some(){
    t.session.state=LoadState::Failed("New-tab startup changed to search before admission".into());
    t.retire_directory_generation();cx.notify();return;
   }
   // Search has its own captured routing. Do not deliver an old plain Open into it.
   pending.cancel.cancel();t.directory_ticket=None;
   self.reload(index,cx);return;
  }
  match self.directories.client.open_configured(pending.ticket,pending.path.clone(),pending.expected,
    pending.cancel.clone(),self.directories.reply.clone(),t.query_generation,t.options.clone()){
   Ok(true)=>{cx.notify();},
   Ok(false)=>{t.pending_directory_startup=Some(pending);},
   Err(error)=>{
    t.session.state=LoadState::Failed(error);t.retire_directory_generation();
    if t.navigation_frame.take().is_some() {t.cache.clear();t.view=None;}
    cx.notify();
   },
  }
 }
}
#[cfg(test)]mod tests{
 use super::*;
 fn ticket(generation:u64)->Ticket{Ticket{session:17,lane:Lane::Directory,generation}}
 #[::core::prelude::v1::test]fn retry_requires_live_exact_generation_root_and_identity(){
  let cancel=Cancel::default();let p=Pending::new(ticket(1),"C:/own/A".into(),Some(FileId{volume:1,object:2}),cancel.clone());
  assert!(p.matches(Some(ticket(1)),std::path::Path::new("C:/own/A"),p.expected,false));
  assert!(!p.matches(Some(ticket(2)),std::path::Path::new("C:/own/A"),p.expected,false));
  assert!(!p.matches(Some(ticket(1)),std::path::Path::new("C:/own/B"),p.expected,false));
  assert!(!p.matches(Some(ticket(1)),std::path::Path::new("C:/own/A"),Some(FileId{volume:1,object:3}),false));
  assert!(!p.matches(Some(ticket(1)),std::path::Path::new("C:/own/A"),p.expected,true));
  cancel.cancel();assert!(!p.matches(Some(ticket(1)),std::path::Path::new("C:/own/A"),p.expected,false));
 }
 #[::core::prelude::v1::test]fn real_projection_gate_blocks_live_pending_task_old_view_and_query(){
  let mut session=Session::new(17,"C:/own/A".into());let(old,_)=session.begin(Lane::Directory);
  let(current,_)=session.begin(Lane::Directory);let task=Cancel::default();
  let pending=Pending::new(current,"C:/own/B".into(),None,task.clone());
  assert!(!task.is_cancelled());assert!(transfer_pending(Some(&pending)));
  assert!(!projection_current(&session,Some(current),4,Some((old,3)),true,false,false));
  // Even an accidentally matching queued View cannot authorize queue-only startup.
  assert!(!projection_current(&session,Some(current),4,Some((current,4)),true,false,false));
  assert!(!projection_current(&session,Some(current),4,Some((old,4)),false,false,false));
  assert!(!projection_current(&session,Some(current),4,Some((current,3)),false,false,false));
  assert!(!projection_current(&session,Some(current),4,Some((current,4)),false,true,false));
  assert!(projection_current(&session,Some(current),4,Some((current,4)),false,false,false));
  session.cancel(Lane::Directory);
  assert!(!projection_current(&session,Some(current),4,Some((current,4)),false,false,false));
  let(next,_)=session.begin(Lane::Directory);
  assert!(!pending.matches(Some(next),std::path::Path::new("C:/own/B"),None,false));
  assert!(!projection_current(&session,Some(next),4,Some((current,4)),false,false,false));
  task.cancel();assert!(!pending.matches(Some(current),std::path::Path::new("C:/own/B"),None,false));
  assert!(!transfer_pending(None));
 }
 #[::core::prelude::v1::test]fn real_commit_marker_resets_deep_scroll_once_and_leaves_later_restore_alone(){
  let mut frame=Some(NavigationFrame{source:"C:/own/A".into(),recursive:true,started:Instant::now(),pending_view:None});
  let mut top_row=Some(RowId(71));let mut top=700usize;let mut fractional=0.75f32;
  let mut horizontal=ScrollHandle::new();horizontal.set_offset(point(px(-80.),px(0.)));
  let mut scroll=UniformListScrollHandle::new();scroll.0.borrow().base_handle.set_offset(point(px(0.),px(-14000.)));
  // Loading/Full keeps this non-interactive marker; only accepted View calls commit.
  assert!(frame.is_some());assert_eq!(top,700);
  let result=commit_navigation_frame(&mut frame,&mut top_row,&mut top,&mut fractional,&mut horizontal,&mut scroll).unwrap();
  assert_eq!(result.source,PathBuf::from("C:/own/A"));assert!(result.recursive);
  assert!(frame.is_none());assert_eq!(top_row,None);assert_eq!(top,0);assert_eq!(fractional,0.);
  assert_eq!(horizontal.offset(),point(px(0.),px(0.)));assert_eq!(scroll.0.borrow().base_handle.offset(),point(px(0.),px(0.)));
  // Existing saved viewport application happens later; no second reset can erase it.
  top=23;fractional=0.25;
  assert!(commit_navigation_frame(&mut frame,&mut top_row,&mut top,&mut fractional,&mut horizontal,&mut scroll).is_none());
  assert_eq!(top,23);assert_eq!(fractional,0.25);
 }

}
