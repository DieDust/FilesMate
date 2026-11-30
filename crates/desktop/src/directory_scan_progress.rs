//! Version-bound progress only. The display projection remains authoritative.
use fm_contracts::{DirectoryScanProgress,ViewSummary,LoadState};
#[derive(Default)]pub(crate) struct State {minimum_memory_revision:u64,value:Option<DirectoryScanProgress>}
impl State {
 pub(crate) fn begin(&mut self,last_memory_revision:u64){self.minimum_memory_revision=last_memory_revision.checked_add(1).unwrap_or(u64::MAX);self.value=None;}
 pub(crate) fn view(&mut self,v:&ViewSummary){
  if !matches!(v.state,LoadState::Loading)||self.value.as_ref().is_some_and(|p|p.ticket!=v.ticket||p.query_generation!=v.query_generation||p.memory_revision!=v.memory_revision){self.value=None;}
 }
 pub(crate) fn accept(&mut self,p:DirectoryScanProgress,v:Option<&ViewSummary>)->bool{
  let Some(v)=v else{return false};
  if !p.matches(v)||p.memory_revision<self.minimum_memory_revision{return false}
  if self.value.as_ref().is_some_and(|old|old.ticket==p.ticket&&old.memory_revision==p.memory_revision&&(p.scan_epoch<old.scan_epoch||p.completed_directories<old.completed_directories)){return false}
  self.value=Some(p);true
 }
 pub(crate) fn completed(&self,v:&ViewSummary)->Option<u64>{self.value.as_ref().filter(|p|p.ticket==v.ticket&&p.query_generation==v.query_generation&&p.memory_revision==v.memory_revision&&matches!(v.state,LoadState::Loading)).map(|p|p.completed_directories)}
}
