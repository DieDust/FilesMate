//! Replays only the original pending collapse after the real selection ACK.
use crate::{Browser,tree_left234_policy::{Pending,Decision}};
use gpui::*;
use fm_contracts::*;
impl Browser{
 pub(crate)fn defer_tree_left234(&mut self,key:&str,cx:&mut Context<Self>)->bool{
  if key!="left"{return false;}
  let t=&self.tabs[self.active];let Some(v)=t.view.as_ref()else{return false;};let Some((id,file))=t.primary.as_ref()else{return false;};
  let Some(row)=t.cache.values().find(|r|r.id==*id&&r.entry.file==*file)else{return false;};
  let accepted=v.primary.as_ref().is_some_and(|(rid,e)|*rid==*id&&e.file==*file)&&v.primary_index.and_then(|i|t.cache.get(&i)).is_some_and(|r|r.id==*id&&r.entry.file==*file);
  if accepted{return false;}
  if self.pending_tree_left234.as_ref().is_some_and(|p|p.ticket==v.ticket&&p.query==v.query_generation&&p.row==*id&&p.expected==*file){return true;}
  let Some(pending)=Pending::capture(v,row,std::time::Instant::now())else{return false;};
  crate::record(serde_json::json!({"event":"tree_left_waiting_selection","ticket":pending.ticket,"query_generation":pending.query,"row":pending.row,"selection_revision":pending.selection}));
  self.pending_tree_left234=Some(pending);cx.notify();true
 }
 pub(crate)fn drain_tree_left234(&mut self,cx:&mut Context<Self>){
  let Some(pending)=self.pending_tree_left234.as_ref()else{return;};let t=&self.tabs[self.active];
  if matches!(t.session.state,LoadState::Cancelled|LoadState::Failed(_)){self.pending_tree_left234=None;return;}
  let Some(view)=t.view.as_ref()else{self.pending_tree_left234=None;return;};
  let row=view.primary_index.and_then(|i|t.cache.get(&i));
  match pending.inspect(t.session.id,view,self.directory_projection_current(),row,std::time::Instant::now()){
   Decision::Wait=>{},Decision::Drop=>{crate::record(serde_json::json!({"event":"tree_left_intent_dropped","ticket":pending.ticket,"row":pending.row}));self.pending_tree_left234=None;},
   Decision::Replay=>{let p=self.pending_tree_left234.take().unwrap();crate::record(serde_json::json!({"event":"tree_left_selection_ack","ticket":p.ticket,"row":p.row,"selection_revision":view.selection_revision}));self.view_tree_key("left",Modifiers::default(),cx);}
  }
 }
}
