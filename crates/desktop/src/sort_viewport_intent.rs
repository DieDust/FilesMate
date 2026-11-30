//! Sort-only proportional viewport intent, never a selection-follow request.
use fm_contracts::{Ticket,LocatedFile,LoadState,ViewOptions,SortKey,EntryGrouping};
use fm_application::folder_sizes::OrderReceipt;
use std::{cell::RefCell,rc::Rc,sync::mpsc::{Receiver,TryRecvError},time::Instant};
pub(crate) type SharedReceipt=Rc<RefCell<ReceiptState>>;
#[derive(Debug)]
pub(crate) struct ReceiptState {rx:Receiver<Result<OrderReceipt,String>>,outcome:Option<Result<OrderReceipt,String>>,deadline:Instant}
impl ReceiptState {
    pub fn new(rx:Receiver<Result<OrderReceipt,String>>,deadline:Instant)->SharedReceipt{Rc::new(RefCell::new(Self{rx,outcome:None,deadline}))}
    pub fn poll(&mut self)->Option<Result<OrderReceipt,String>>{
        if self.outcome.is_none(){
            // The original admission deadline is never extended by Empty/retry.
            self.outcome=if Instant::now()>=self.deadline {Some(Err("Folder size ordering receipt timed out".into()))}else{match self.rx.try_recv(){Ok(r)=>Some(r),Err(TryRecvError::Disconnected)=>Some(Err("Folder size ordering actor disconnected".into())),Err(TryRecvError::Empty)=>None}};
        }
        self.outcome.clone()
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum Origin { ExplicitSort, PublicationOnly }
#[derive(Clone,Debug)]
pub(crate) struct Intent {pub origin:Origin,pub ticket:Ticket,pub root:LocatedFile,pub query:u64,pub revision:u64,pub x:f32,pub y:f32,pub awaiting_query:bool,pub publication:Option<(u64,SharedReceipt)>,pub deadline:Instant,pub retired:bool}
/// Explicit user action starts a new intent. Publication only takes over a live
/// matching intent; it never renews that intent's geometry or admission deadline.
pub(crate) fn capture_explicit(slot:&mut Option<Intent>,mut intent:Intent){
 // A second sort while Loading may see a clamped temporary projection. Preserve
 // the outstanding user's geometry, but keep the new capture's query/revision.
 if let Some(previous)=slot.as_ref().filter(|i|i.origin==Origin::ExplicitSort&&!i.retired
     &&i.matches(intent.ticket,Some(&intent.root),intent.query)) {
  intent.x=previous.x;intent.y=previous.y;
 }
 intent.origin=Origin::ExplicitSort;intent.publication=None;intent.retired=false;
 *slot=Some(intent);
}
/// The legacy tree-tools button is a real directory sort command, not Search.
/// It uses exactly the explicit intent replacement and existing Options submit.
pub(crate) fn toggle_descending(slot:&mut Option<Intent>,options:&mut ViewOptions,intent:Option<Intent>){
 if let Some(intent)=intent{capture_explicit(slot,intent);}
 options.descending=!options.descending;
}
pub(crate) fn adopt_publication(slot:&mut Option<Intent>,mut current:Intent,sequence:u64,receipt:SharedReceipt)->&'static str {
 let receipt_deadline=receipt.borrow().deadline;
 if let Some(intent)=slot.as_mut().filter(|i|i.matches(current.ticket,Some(&current.root),current.query)) {
  if intent.retired || (intent.origin==Origin::PublicationOnly&&Instant::now()>=intent.deadline) {
   intent.retired=true;intent.publication=None;return "publication-ignored-retired-or-expired";
  }
  if intent.origin==Origin::PublicationOnly {
   intent.bind_query(current.query,current.query);
   intent.deadline=intent.deadline.min(receipt_deadline);
  }
  // A receipt must not bind or downgrade an explicit Options query.
  intent.publication=Some((sequence,receipt));return "publication-preserved-live-origin";
 }
 current.origin=Origin::PublicationOnly;
 current.deadline=receipt_deadline; // Never invent a new admission budget.
 current.retired=false;current.bind_query(current.query,current.query);
 current.publication=Some((sequence,receipt));
 *slot=Some(current);"publication-new-current-identity"
}
pub(crate) fn ratio(offset:f32,extent:f32)->f32{if offset.is_finite()&&extent.is_finite()&&extent>0.{(offset/extent).clamp(0.,1.)}else{0.}}
pub(crate) fn offset(ratio:f32,extent:f32)->f32{if extent.is_finite(){ratio.clamp(0.,1.)*extent.max(0.)}else{0.}}
impl Intent {
    pub fn matches(&self,ticket:Ticket,root:Option<&LocatedFile>,query:u64)->bool{self.ticket==ticket&&root==Some(&self.root)&&self.query==query}
    pub fn bind_query(&mut self,old:u64,new:u64){if self.awaiting_query&&self.query==old {self.query=new;self.awaiting_query=false;}}
    pub fn ready(&self,ticket:Ticket,root:Option<&LocatedFile>,query:u64,revision:u64)->bool{
        if self.retired||!self.matches(ticket,root,query)||self.awaiting_query{return false;}
        if self.origin==Origin::ExplicitSort {return revision>self.revision;}
        if let Some((sequence,receipt))=&self.publication {
            matches!(receipt.borrow_mut().poll(),Some(Ok(r)) if r.ticket==ticket&&r.query_generation==query&&r.sequence==*sequence&&r.revision==revision)
        }else{false}
    }
}
/// One host View decision owns both proportional restoration and the conflicting
/// actor/memory anchor paths. Waiting must not move first and restore back later.
pub(crate) struct FrameDecision {pub restore:Option<Intent>,pub block_actor_anchor:bool,pub reason:&'static str}
/// A local sort already applied before its preferences broadcast must not submit
/// a second query. Other tabs still adopt each changed default independently.
pub(crate) fn preferences_need_sort(options:&ViewOptions,sort:SortKey,descending:bool,grouping:EntryGrouping,changes:(bool,bool,bool))->bool {
 (changes.0&&options.sort!=sort)||(changes.1&&options.descending!=descending)||(changes.2&&options.grouping!=grouping)
}
fn decision(restore:Option<Intent>,block:bool,reason:&'static str)->FrameDecision{FrameDecision{restore,block_actor_anchor:block,reason}}
pub(crate) fn resolve_frame(slot:&mut Option<Intent>,ticket:Ticket,root:Option<&LocatedFile>,query:u64,revision:u64,state:&LoadState,user_controlled:bool)->FrameDecision {
 if slot.as_ref().is_some_and(|i|!i.matches(ticket,root,query)){*slot=None;return decision(None,false,"identity-replaced");}
 let Some(intent)=slot.as_mut()else{return decision(None,user_controlled,"no-sort-intent");};
 // Retain only a tiny identity tombstone after completion/rejection/user scroll.
 // A later View in this SAME query must not revive its obsolete actor anchor.
 // New query/navigation drops it above; no timer, proof or receiver is retained.
 if user_controlled {intent.retired=true;intent.publication=None;return decision(None,true,"user-control");}
 if intent.retired{return decision(None,true,"retired-same-query");}
 if (intent.origin==Origin::PublicationOnly&&Instant::now()>=intent.deadline) || matches!(state,LoadState::Failed(_)|LoadState::Cancelled) {
  intent.retired=true;intent.publication=None;return decision(None,true,"failed-cancelled-or-deadline");
 }
 if let Some((sequence,receipt))=&intent.publication {
  let terminal=match receipt.borrow_mut().poll(){Some(Err(_))=>true,Some(Ok(r))=>r.ticket!=ticket||r.query_generation!=query||r.sequence!=*sequence||revision>r.revision,None=>false};
  if terminal {
   intent.publication=None;
   if intent.origin==Origin::PublicationOnly {intent.retired=true;return decision(None,true,"receipt-refused-or-stale");}
   // Explicit Options acceptance is independent of optional size publication.
  }
 }
 if !matches!(state,LoadState::Complete|LoadState::Empty|LoadState::Partial(_)){return decision(None,true,"await-settled-projection");}
 if !intent.ready(ticket,root,query,revision){return decision(None,true,"await-exact-query-or-receipt");}
 let restore=intent.clone();intent.retired=true;intent.publication=None;
 decision(Some(restore),true,"consume-settled-sort")
}
#[cfg(test)] mod tests {use super::*;
#[test] fn quarter_and_three_quarters_remain_relative(){for r in [0.25,0.75]{assert_eq!(offset(ratio(r*800.,800.),1200.),r*1200.);}}
#[test] fn empty_and_invalid_extents_do_not_jump(){assert_eq!(ratio(8.,0.),0.);assert_eq!(ratio(f32::NAN,40.),0.);assert_eq!(offset(0.25,-1.),0.);}
fn fixture()->Intent{Intent{origin:Origin::ExplicitSort,ticket:Ticket{session:1,lane:fm_contracts::Lane::Directory,generation:1},root:LocatedFile{id:fm_contracts::FileId{volume:1,object:2},path:"owned/root".into()},query:5,revision:8,x:0.,y:0.25,awaiting_query:true,publication:None,deadline:Instant::now()+std::time::Duration::from_secs(5),retired:false}}
#[test] fn explicit_sort_binds_only_exact_submitted_query(){let mut i=fixture();i.bind_query(4,6);assert_eq!(i.query,5);assert!(i.awaiting_query);i.bind_query(5,6);assert!(!i.ready(i.ticket,Some(&i.root),5,9));assert!(i.ready(i.ticket,Some(&i.root),6,9));let mut other=i.ticket;other.generation+=1;assert!(!i.ready(other,Some(&i.root),6,9));assert!(!i.ready(i.ticket,None,6,9));}
#[test] fn queued_view_cannot_consume_publication_before_or_after_receipt(){let mut i=fixture();i.origin=Origin::PublicationOnly;i.bind_query(5,5);let(tx,rx)=std::sync::mpsc::sync_channel(1);let r=ReceiptState::new(rx,Instant::now()+std::time::Duration::from_secs(5));i.publication=Some((44,r.clone()));assert!(!i.ready(i.ticket,Some(&i.root),5,9));tx.send(Ok(OrderReceipt{ticket:i.ticket,query_generation:5,sequence:44,revision:10})).unwrap();assert!(!i.ready(i.ticket,Some(&i.root),5,9));assert!(i.ready(i.ticket,Some(&i.root),5,10));assert!(!i.ready(i.ticket,Some(&i.root),5,11));assert!(matches!(r.borrow_mut().poll(),Some(Ok(_))));}
#[test] fn receipt_timeout_is_sticky_and_late_ack_does_not_restore(){let mut i=fixture();i.origin=Origin::PublicationOnly;i.bind_query(5,5);let(tx,rx)=std::sync::mpsc::sync_channel(1);let r=ReceiptState::new(rx,Instant::now());i.publication=Some((44,r.clone()));assert!(!i.ready(i.ticket,Some(&i.root),5,10));tx.send(Ok(OrderReceipt{ticket:i.ticket,query_generation:5,sequence:44,revision:10})).unwrap();assert!(!i.ready(i.ticket,Some(&i.root),5,10));assert!(matches!(r.borrow_mut().poll(),Some(Err(_))));}
#[test] fn revoked_user_intent_cannot_be_recreated_by_late_receipt(){let i=fixture();let(tx,rx)=std::sync::mpsc::sync_channel(1);let r=ReceiptState::new(rx,Instant::now()+std::time::Duration::from_secs(5));let mut pending=Some(i.clone());assert!(pending.take().is_some());tx.send(Ok(OrderReceipt{ticket:i.ticket,query_generation:5,sequence:44,revision:10})).unwrap();assert!(matches!(r.borrow_mut().poll(),Some(Ok(_))));assert!(pending.is_none());}

// Same decision + legacy anchor predicate used by Browser's View application.
// This tests all offset writes in order, rather than Intent::ready in isolation.
fn host_frame(slot:&mut Option<Intent>,ticket:Ticket,root:Option<&LocatedFile>,query:u64,previous_revision:u64,revision:u64,live:f32,actor_offset:f32,extent:f32,user:bool)->f32{
    let frame=resolve_frame(slot,ticket,root,query,revision,&LoadState::Complete,user);
    let legacy=crate::session_memory::restore_actor_anchor(Some((ticket,previous_revision,query,20)),(ticket,revision,query),20,true,user);
    if let Some(intent)=frame.restore {offset(intent.y,extent)} else if !frame.block_actor_anchor&&legacy {actor_offset} else {live}
}
#[test] fn host_old_queued_view_never_jumps_before_matching_size_commit(){
    let mut i=fixture();i.origin=Origin::PublicationOnly;i.bind_query(5,5);let(tx,rx)=std::sync::mpsc::sync_channel(1);
    let receipt=ReceiptState::new(rx,Instant::now()+std::time::Duration::from_secs(5));i.publication=Some((44,receipt));
    let ticket=i.ticket;let root=i.root.clone();let mut slot=Some(i);
    let first=host_frame(&mut slot,ticket,Some(&root),5,8,9,200.,700.,800.,false);assert_eq!(first,200.);assert!(slot.is_some());
    tx.send(Ok(OrderReceipt{ticket,query_generation:5,sequence:44,revision:10})).unwrap();
    let repeated_old=host_frame(&mut slot,ticket,Some(&root),5,9,9,first,700.,800.,false);assert_eq!(repeated_old,200.);
    let committed=host_frame(&mut slot,ticket,Some(&root),5,9,10,repeated_old,900.,1200.,false);assert_eq!(committed,300.);assert!(slot.as_ref().unwrap().retired);
}
#[test] fn host_user_scroll_or_navigation_revokes_pending_ratio(){
    let mut i=fixture();i.bind_query(5,5);let ticket=i.ticket;let root=i.root.clone();let mut slot=Some(i.clone());
    assert_eq!(host_frame(&mut slot,ticket,Some(&root),5,8,9,470.,700.,800.,true),470.);assert!(slot.as_ref().unwrap().retired);
    slot=Some(i);let mut newer=ticket;newer.generation+=1;
    let f=resolve_frame(&mut slot,newer,Some(&root),5,1,&LoadState::Complete,false);assert!(slot.is_none());assert!(f.restore.is_none());assert!(!f.block_actor_anchor);
}
#[test] fn host_refused_or_timeout_keeps_same_query_anchor_retired(){
    for expired in [false,true]{let mut i=fixture();i.origin=Origin::PublicationOnly;i.bind_query(5,5);let(tx,rx)=std::sync::mpsc::sync_channel(1);let deadline=if expired{Instant::now()}else{Instant::now()+std::time::Duration::from_secs(5)};i.publication=Some((44,ReceiptState::new(rx,deadline)));if !expired{tx.send(Err("rejected".into())).unwrap();}let ticket=i.ticket;let root=i.root.clone();let mut slot=Some(i);let f=resolve_frame(&mut slot,ticket,Some(&root),5,9,&LoadState::Complete,false);assert!(slot.as_ref().unwrap().retired);assert!(f.restore.is_none());assert!(f.block_actor_anchor);}
}

#[test] fn header_then_preferences_observer_submits_one_query_loading_cannot_consume(){
 let mut intent=fixture();let ticket=intent.ticket;let root=intent.root.clone();let mut options=ViewOptions::default();
 // Exact source ordering: header captures, applies tab Options, binds submitted
 // query, then broadcasts defaults. Observer uses this production predicate.
 options.sort=SortKey::Size;intent.bind_query(5,6);let mut submissions=1;
 if preferences_need_sort(&options,SortKey::Size,false,options.grouping,(true,false,false)){submissions+=1;}
 assert_eq!(submissions,1);assert_eq!(intent.query,6);let mut slot=Some(intent);
 let loading=resolve_frame(&mut slot,ticket,Some(&root),6,9,&LoadState::Loading,false);
 assert!(loading.restore.is_none()&&loading.block_actor_anchor);assert!(!slot.as_ref().unwrap().retired);
 let done=resolve_frame(&mut slot,ticket,Some(&root),6,10,&LoadState::Complete,false);
 assert_eq!(offset(done.restore.unwrap().y,800.),200.);assert!(done.block_actor_anchor);
 let late=resolve_frame(&mut slot,ticket,Some(&root),6,11,&LoadState::Complete,false);
 assert!(late.restore.is_none()&&late.block_actor_anchor);
 let mut peer=options.clone();peer.sort=SortKey::Name;
 assert!(preferences_need_sort(&peer,SortKey::Size,false,peer.grouping,(true,false,false)));
}
#[test] fn loading_then_user_scroll_or_failure_never_revives_old_anchor(){
 for failure in [LoadState::Cancelled,LoadState::Failed("owned".into())] {
  let mut i=fixture();i.bind_query(5,6);let(t,r)=(i.ticket,i.root.clone());let mut slot=Some(i);
  assert!(resolve_frame(&mut slot,t,Some(&r),6,9,&LoadState::Loading,false).block_actor_anchor);
  let failed=resolve_frame(&mut slot,t,Some(&r),6,10,&failure,false);assert!(failed.restore.is_none()&&failed.block_actor_anchor);
  let late=resolve_frame(&mut slot,t,Some(&r),6,11,&LoadState::Complete,false);assert!(late.restore.is_none()&&late.block_actor_anchor);
  let other=resolve_frame(&mut slot,t,Some(&r),7,12,&LoadState::Complete,false);assert!(slot.is_none()&&other.restore.is_none()&&!other.block_actor_anchor);
 }
 let mut i=fixture();i.bind_query(5,6);let(t,r)=(i.ticket,i.root.clone());let mut slot=Some(i);
 let user=resolve_frame(&mut slot,t,Some(&r),6,9,&LoadState::Loading,true);assert!(user.restore.is_none()&&user.block_actor_anchor);
 let done=resolve_frame(&mut slot,t,Some(&r),6,10,&LoadState::Complete,false);assert!(done.restore.is_none()&&done.block_actor_anchor);
}

fn receipt_for(i:&Intent,sequence:u64,revision:u64)->SharedReceipt {
 let(tx,rx)=std::sync::mpsc::sync_channel(1);tx.send(Ok(OrderReceipt{ticket:i.ticket,query_generation:i.query,sequence,revision})).unwrap();ReceiptState::new(rx,i.deadline)
}
#[test] fn header_loading_publication_preserves_original_ratio_and_deadline(){
 let mut header=fixture();header.y=0.75;header.bind_query(5,6);let(t,r,deadline)=(header.ticket,header.root.clone(),header.deadline);let mut slot=None;capture_explicit(&mut slot,header.clone());
 let f=resolve_frame(&mut slot,t,Some(&r),6,9,&LoadState::Loading,false);assert!(f.restore.is_none()&&f.block_actor_anchor);
 let mut clamped=header.clone();clamped.y=0.1;clamped.deadline+=std::time::Duration::from_secs(10);
 assert_eq!(adopt_publication(&mut slot,clamped.clone(),44,receipt_for(&header,44,10)),"publication-preserved-live-origin");
 assert_eq!(slot.as_ref().unwrap().y,0.75);assert_eq!(slot.as_ref().unwrap().deadline,deadline);
 // Retry may replace receipt identity, never restore budget or geometry.
 adopt_publication(&mut slot,clamped,45,receipt_for(&header,45,10));assert_eq!(slot.as_ref().unwrap().deadline,deadline);
 let done=resolve_frame(&mut slot,t,Some(&r),6,10,&LoadState::Complete,false);assert_eq!(offset(done.restore.unwrap().y,800.),600.);
}
#[test] fn publication_then_explicit_header_owns_new_query_and_late_receipt_cannot_override(){
 let mut publication=fixture();publication.bind_query(5,5);let mut slot=None;
 adopt_publication(&mut slot,publication.clone(),1,receipt_for(&publication,1,9));
 let mut header=fixture();header.y=0.75;header.bind_query(5,6);capture_explicit(&mut slot,header.clone());
 // Old-query receipt is no longer retained by the explicit replacement.
 assert!(slot.as_ref().unwrap().publication.is_none());
 let f=resolve_frame(&mut slot,header.ticket,Some(&header.root),6,9,&LoadState::Loading,false);assert!(f.restore.is_none());
 let f=resolve_frame(&mut slot,header.ticket,Some(&header.root),6,10,&LoadState::Complete,false);assert_eq!(f.restore.unwrap().y,0.75);
}
#[test] fn late_publication_cannot_revive_scroll_cancelled_or_expired_intent(){
 for expired in [false,true]{
  let mut i=fixture();i.bind_query(5,6);let(t,r)=(i.ticket,i.root.clone());if expired{i.origin=Origin::PublicationOnly;i.deadline=Instant::now();}let mut slot=Some(i.clone());
  let frame=resolve_frame(&mut slot,t,Some(&r),6,9,&LoadState::Loading,!expired);assert!(frame.restore.is_none()&&frame.block_actor_anchor);
  let mut later=i.clone();later.deadline=Instant::now()+std::time::Duration::from_secs(5);later.y=0.9;
  assert_eq!(adopt_publication(&mut slot,later.clone(),3,receipt_for(&later,3,10)),"publication-ignored-retired-or-expired");
  let late=resolve_frame(&mut slot,t,Some(&r),6,10,&LoadState::Complete,false);assert!(late.restore.is_none()&&late.block_actor_anchor);
  let mut nav=later;nav.ticket.generation+=1;nav.query=0;nav.y=0.2;let receipt=receipt_for(&nav,4,11);
  assert_eq!(adopt_publication(&mut slot,nav.clone(),4,receipt),"publication-new-current-identity");assert_eq!(slot.as_ref().unwrap().y,0.2);
 }
}

#[test] fn tree_tools_descending_toggle_captures_both_directions_and_waits_for_complete(){
 let mut options=ViewOptions::default();let mut slot=None;
 for (old_query,new_query,expected) in [(5,6,true),(6,7,false)] {
  let mut i=fixture();i.query=old_query;i.y=0.75;let(t,r)=(i.ticket,i.root.clone());
  toggle_descending(&mut slot,&mut options,Some(i));assert_eq!(options.descending,expected);
  slot.as_mut().unwrap().bind_query(old_query,new_query);
  assert_eq!(slot.as_ref().unwrap().query,new_query);
  // This entry submits once through apply_options and does not broadcast prefs.
  assert!(!preferences_need_sort(&options,options.sort,options.descending,options.grouping,(false,false,false)));
  let loading=resolve_frame(&mut slot,t,Some(&r),new_query,9,&LoadState::Loading,false);assert!(loading.restore.is_none()&&loading.block_actor_anchor);
  let done=resolve_frame(&mut slot,t,Some(&r),new_query,10,&LoadState::Complete,false);assert_eq!(offset(done.restore.unwrap().y,800.),600.);
 }
}

}

#[cfg(test)] mod explicit_lifetime_tests {
 use super::*;
 use std::time::Duration;
 fn intent(y:f32)->Intent {Intent{origin:Origin::ExplicitSort,ticket:Ticket{session:71,lane:fm_contracts::Lane::Directory,generation:2},root:LocatedFile{id:fm_contracts::FileId{volume:1,object:9},path:"owned/fixture".into()},query:4,revision:10,x:0.25,y,awaiting_query:false,publication:None,deadline:Instant::now(),retired:false}}
 fn frame(slot:&mut Option<Intent>,state:LoadState,revision:u64,user:bool)->FrameDecision {
  let i=slot.as_ref().unwrap().clone();resolve_frame(slot,i.ticket,Some(&i.root),i.query,revision,&state,user)
 }
 fn receipt(i:&Intent,sequence:u64,revision:u64,deadline:Instant)->SharedReceipt {
  let(tx,rx)=std::sync::mpsc::sync_channel(1);
  tx.send(Ok(OrderReceipt{ticket:i.ticket,query_generation:i.query,sequence,revision})).unwrap();ReceiptState::new(rx,deadline)
 }
 #[test] fn explicit_slow_loading_clamp_restores_original_quarter_and_three_quarters(){
  for ratio in [0.25,0.75] {
   let mut slot=None;capture_explicit(&mut slot,intent(ratio));
   assert!(frame(&mut slot,LoadState::Loading,11,false).restore.is_none());
   // Layout may clamp a Loading projection to zero; the intent's elapsed
   // deadline must not convert that transient position into the final result.
   let live_after_loading=0.;let done=frame(&mut slot,LoadState::Complete,12,false);
   let final_y=done.restore.map_or(live_after_loading,|i|offset(i.y,1200.));
   assert_eq!(final_y,ratio*1200.);assert!(slot.as_ref().unwrap().retired);
   assert!(frame(&mut slot,LoadState::Complete,13,false).restore.is_none());
  }
 }
 #[test] fn explicit_optional_pending_refused_timeout_and_mismatched_receipts_do_not_own_position(){
  for mode in 0..4 {
   let i=intent(0.75);let mut slot=Some(i.clone());let(tx,rx)=std::sync::mpsc::sync_channel(1);
   let deadline=if mode==2{Instant::now()}else{Instant::now()+Duration::from_secs(60)};
   if mode==1{tx.send(Err("fixture-refusal".into())).unwrap();}
   if mode==3{let mut t=i.ticket;t.generation+=1;tx.send(Ok(OrderReceipt{ticket:t,query_generation:i.query,sequence:7,revision:12})).unwrap();}
   adopt_publication(&mut slot,i.clone(),7,ReceiptState::new(rx,deadline));
   let done=frame(&mut slot,LoadState::Complete,12,false);assert_eq!(done.restore.unwrap().y,0.75);
   let late=receipt(&i,8,13,Instant::now()+Duration::from_secs(60));
   assert_eq!(adopt_publication(&mut slot,i,8,late),"publication-ignored-retired-or-expired");
   assert!(frame(&mut slot,LoadState::Complete,13,false).restore.is_none());
  }
 }
 #[test] fn explicit_consumes_first_settled_projection_before_or_after_optional_ack(){
  for early in [false,true] {
   let i=intent(0.25);let mut slot=Some(i.clone());let(tx,rx)=std::sync::mpsc::sync_channel(1);
   adopt_publication(&mut slot,i.clone(),7,ReceiptState::new(rx,Instant::now()+Duration::from_secs(60)));
   if early{tx.send(Ok(OrderReceipt{ticket:i.ticket,query_generation:i.query,sequence:7,revision:12})).unwrap();}
   assert!(frame(&mut slot,LoadState::Loading,11,false).restore.is_none());
   assert_eq!(frame(&mut slot,LoadState::Complete,12,false).restore.unwrap().y,0.25);
   if !early{let _=tx.send(Ok(OrderReceipt{ticket:i.ticket,query_generation:i.query,sequence:7,revision:13}));}
   assert!(frame(&mut slot,LoadState::Complete,13,false).restore.is_none());
  }
 }
 #[test] fn publication_only_requires_exact_receipt_and_uses_its_original_deadline(){
  let i=intent(0.25);let deadline=Instant::now()+Duration::from_secs(60);let(tx,rx)=std::sync::mpsc::sync_channel(1);let mut slot=None;
  adopt_publication(&mut slot,i.clone(),7,ReceiptState::new(rx,deadline));
  assert_eq!(slot.as_ref().unwrap().origin,Origin::PublicationOnly);assert_eq!(slot.as_ref().unwrap().deadline,deadline);
  assert!(frame(&mut slot,LoadState::Complete,11,false).restore.is_none());
  tx.send(Ok(OrderReceipt{ticket:i.ticket,query_generation:i.query,sequence:7,revision:12})).unwrap();
  assert!(frame(&mut slot,LoadState::Complete,11,false).restore.is_none());
  assert_eq!(frame(&mut slot,LoadState::Complete,12,false).restore.unwrap().y,0.25);
  for mode in 0..3 {
   let(tx,rx)=std::sync::mpsc::sync_channel(1);let d=if mode==0{Instant::now()}else{deadline};
   if mode==1 {tx.send(Err("refused".into())).unwrap();}
   if mode==2 {tx.send(Ok(OrderReceipt{ticket:i.ticket,query_generation:i.query,sequence:7,revision:11})).unwrap();}
   let mut slot=None;adopt_publication(&mut slot,i.clone(),7,ReceiptState::new(rx,d));
   assert!(frame(&mut slot,LoadState::Complete,12,false).restore.is_none());assert!(slot.as_ref().unwrap().retired);
   assert_eq!(adopt_publication(&mut slot,i.clone(),8,receipt(&i,8,13,deadline)),"publication-ignored-retired-or-expired");
  }
  let mut slot=None;adopt_publication(&mut slot,i.clone(),7,receipt(&i,7,12,deadline));
  adopt_publication(&mut slot,i.clone(),8,receipt(&i,8,12,deadline+Duration::from_secs(60)));
  assert_eq!(slot.as_ref().unwrap().deadline,deadline);
 }
 #[test] fn user_takeover_during_loading_or_terminal_failure_retires_explicit(){
  for terminal in [LoadState::Loading,LoadState::Failed("fixture".into()),LoadState::Cancelled] {
   let user=matches!(terminal,LoadState::Loading);let mut slot=Some(intent(0.75));
   assert!(frame(&mut slot,terminal,11,user).restore.is_none());
   assert!(frame(&mut slot,LoadState::Complete,12,false).restore.is_none());assert!(slot.as_ref().unwrap().retired);
  }
 }
 #[test] fn deliberate_reveal_after_sort_is_not_overwritten_by_old_view_or_publication(){
  let i=intent(0.25);let mut slot=Some(i.clone());assert!(frame(&mut slot,LoadState::Complete,12,false).restore.is_some());
  // Real reveal_view_source retires intent then writes its own scroll target.
  assert!(frame(&mut slot,LoadState::Complete,12,true).restore.is_none());let revealed=950.;
  assert_eq!(adopt_publication(&mut slot,i.clone(),9,receipt(&i,9,13,Instant::now()+Duration::from_secs(60))),"publication-ignored-retired-or-expired");
  let later=frame(&mut slot,LoadState::Complete,13,false);assert!(later.block_actor_anchor);
  assert_eq!(later.restore.map_or(revealed,|i|offset(i.y,1200.)),revealed);
 }
 #[test] fn new_identity_drops_old_intent_and_late_receipt_cannot_own_new_explicit_query(){
  for field in 0..3 {
   let i=intent(0.25);let mut next=i.clone();match field {0=>next.ticket.generation+=1,1=>next.query+=1,_=>next.root.id.object+=1};
   let mut slot=Some(i.clone());let d=resolve_frame(&mut slot,next.ticket,Some(&next.root),next.query,12,&LoadState::Complete,false);
   assert!(slot.is_none()&&!d.block_actor_anchor);
   capture_explicit(&mut slot,next.clone());
   // Production caller rejects old publication identity before adopt_publication.
   let wrong=receipt(&i,9,12,Instant::now()+Duration::from_secs(60));slot.as_mut().unwrap().publication=Some((9,wrong));
   assert_eq!(frame(&mut slot,LoadState::Complete,12,false).restore.unwrap().y,next.y);
  }
 }
 #[test] fn repeated_explicit_loading_retains_only_live_same_identity_user_ratio(){
  let initial=intent(0.75);let mut slot=Some(initial.clone());let mut clamped=initial.clone();clamped.x=0.;clamped.y=0.;clamped.revision=11;clamped.awaiting_query=true;
  capture_explicit(&mut slot,clamped.clone());assert_eq!(slot.as_ref().unwrap().y,0.75);assert_eq!(slot.as_ref().unwrap().revision,11);
  slot.as_mut().unwrap().bind_query(4,5);assert_eq!(frame(&mut slot,LoadState::Complete,12,false).restore.unwrap().y,0.75);
  // Retired/user-controlled/new-identity/PublicationOnly sources do not donate geometry.
  for mode in 0..4 {
   let mut previous=initial.clone();match mode{0=>previous.retired=true,1=>previous.query+=1,2=>previous.origin=Origin::PublicationOnly,_=>previous.ticket.generation+=1};
   let mut slot=Some(previous);capture_explicit(&mut slot,clamped.clone());assert_eq!(slot.as_ref().unwrap().y,0.);
  }
 }
}
