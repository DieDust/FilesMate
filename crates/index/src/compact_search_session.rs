//! Compact actor-owned, bounded selection. Every resolver call binds an exact
//! publication/observation and full query; RowId alone is never authority.
use super::*;
use crate::compact_durable_publisher::{Member,ResolvedMembers};
use filesmate_compact_index_slice::sorted_query::{Selector,ResolveBudget,LocatedIdentity};
use std::collections::BTreeMap;
use std::os::windows::ffi::OsStrExt;
// A Search with no query text still has a query scope; encode it as an empty query.
// Do not mutate panel options or reinterpret this as ordinary directory memory.
fn search_memory_options(options:&ViewOptions)->ViewOptions{let mut saved=options.clone();if saved.query.is_none(){saved.query=Some(String::new());}saved}
const MAX_SELECTED:usize=fm_contracts::VIEW_MEMORY_ITEMS;
const MEMBER_BYTES:usize=MAX_FRAME_BYTES-4096;
#[derive(Default)]
pub(super) struct SelectionState{
 pub cap:Option<filesmate_compact_index_slice::selection::SelectionCap>,pub count:usize,pub aggregate:SelectionSize,
 pub members:BTreeMap<i64,Member>,pub primary:Option<Member>,pub anchor:Option<Member>,pub anchor_index:usize,
 pub revision:u64,pub memory_revision:u64,
}
impl SelectionState{
 pub fn clear(&mut self){self.cap=None;self.count=0;self.aggregate=SelectionSize::default();self.members.clear();self.primary=None;self.anchor=None;self.anchor_index=0;self.changed();}
 pub fn size(&self)->SelectionSize{SelectionSize::unknown(self.count)}
 fn changed(&mut self){self.revision=self.revision.saturating_add(1);self.memory_revision=self.memory_revision.saturating_add(1);}
}
fn budget(n:usize)->ResolveBudget{ResolveBudget{max_entries:n,max_bytes:MEMBER_BYTES}}
fn failure(e:QueryFailure)->String{match e{QueryFailure::Paused=>"Compact session cancelled or paused".into(),QueryFailure::Failure(s)=>s}}
fn located(file:&LocatedFile)->LocatedIdentity{
 let mut id=[0u8;16];id[..8].copy_from_slice(&file.id.object.to_le_bytes());
 LocatedIdentity{path:file.path.as_os_str().encode_wide().collect(),volume:file.id.volume,file_id:id}
}
fn members_fit(members:&BTreeMap<i64,Member>)->Result<(),String>{
 if members.len()>MAX_SELECTED{return Err("Selection budget exceeded; no selection changed".into())}
 let mut bytes=0usize;for member in members.values(){bytes=bytes.checked_add(serde_json::to_vec(&member.entry).map_err(error)?.len()+128).ok_or("Selection byte overflow")?;}
 if bytes>MEMBER_BYTES{return Err("Selection payload budget exceeded; no selection changed".into())}Ok(())
}
fn state_fit(members:&BTreeMap<i64,Member>,primary:&Option<Member>,anchor:&Option<Member>)->Result<(),String>{
 members_fit(members)?;let mut bytes=0usize;
 for m in members.values().chain(primary.iter()).chain(anchor.iter()){bytes=bytes.checked_add(serde_json::to_vec(&m.entry).map_err(error)?.len()+128).ok_or("Selection byte overflow")?;}
 if bytes>MEMBER_BYTES{return Err("Selection state payload budget exceeded; no mutation".into())}Ok(())
}
pub(super) fn reject_restore(p:&mut SearchPanel,message:&str,pending:&mut panel_admission::Pending){
 if let Some((ticket,request,_))=p.restore.take(){emit(&p.reply,DirectoryUpdate::MemoryRestored{ticket,request,result:Err(message.into())},pending)}
}
pub(super) fn supported(c:&DirectoryCommand)->bool{matches!(c,DirectoryCommand::Select{..}|DirectoryCommand::Anchor{..}|DirectoryCommand::Capture{..}|DirectoryCommand::CaptureSelection{..}|DirectoryCommand::Details{..}|DirectoryCommand::CaptureMemory{..}|DirectoryCommand::RestoreSelectionMemory{..}|DirectoryCommand::RestoreMemory{..})}
impl Actor{
 pub(super) fn prepared_selection_request(&mut self,p:&SearchPanel)->Result<QueryRequest,QueryFailure>{
  let panel=p.ticket.session;
  if let Some(saved)=self.disk_call(p,|publisher,_|publisher.saved_selection(panel))?{return Ok(saved.request)}
  if p.selection.cap.is_some(){return Err(QueryFailure::Failure("Selection owner transfer missing; old binding retained".into()))}
  let mut request=p.request.clone();request.capture_calendar().map_err(QueryFailure::Failure)?;Ok(request)
 }
 pub(super) fn selection_binding(&mut self,p:&mut SearchPanel)->Result<(),QueryFailure>{
  let panel=p.ticket.session;
  if let Some(saved)=self.disk_call(p,|publisher,_|publisher.saved_selection(panel))?{
   p.request=saved.request;p.selection.count=usize::try_from(saved.cap.count()).map_err(|_|QueryFailure::Failure("Selection count overflow".into()))?;p.selection.cap=Some(saved.cap);
  }else if p.selection.cap.is_some(){return Err(QueryFailure::Failure("Selection owner transfer missing; old set not silently cleared".into()))}
  Ok(())
 }
 pub(super) fn reconcile_selection(&mut self,p:&mut SearchPanel)->Result<(),QueryFailure>{
  // Membership was already remapped atomically with Complete publication. Partial
  // preserves disk refs and count. Only bounded display focus is re-resolved here.
  self.selection_binding(p)?;
  let primary=p.selection.primary.as_ref().map(|m|m.entry.file.clone());let anchor=p.selection.anchor.as_ref().map(|m|m.entry.file.clone());
  let mut files=Vec::new();for f in [&primary,&anchor].into_iter().flatten(){if !files.contains(f){files.push(f.clone())}}
  p.selection.primary=None;p.selection.anchor=None;p.selection.members.clear();p.selection.revision=p.selection.revision.saturating_add(1);p.revision=p.revision.saturating_add(1);
  if !files.is_empty(){let found=self.resolve_members(p,Selector::Located(files.iter().map(located).collect()),2,false)?.entries;let lookup=|f:&LocatedFile|found.iter().find(|m|&m.entry.file==f).cloned();p.selection.primary=primary.as_ref().and_then(lookup);p.selection.anchor=anchor.as_ref().and_then(lookup);}
  p.selection.anchor_index=p.selection.anchor.as_ref().and_then(|m|m.ordinal.checked_sub(p.request.offset)).unwrap_or(p.selection.anchor_index);
  self.refresh_selection_stats(p).map_err(QueryFailure::Failure)?;
  if p.selection.count<=MAX_SELECTED{if let Some(token)=p.token.clone(){let request=p.request.clone();let panel=p.ticket.session;
   if let Ok(found)=self.disk_call(p,|publisher,cancel|publisher.capture_disk_selection(panel,&token,&request,budget(MAX_SELECTED),cancel,false,true)){p.selection.members=found.entries.into_iter().map(|m|(m.id.0,m)).collect();}
  }}
  Ok(())
 }
 pub(super) fn selected_page_ids(&mut self,p:&SearchPanel,ids:Vec<i64>)->Result<Vec<i64>,QueryFailure>{
  let token=p.token.clone().ok_or_else(||QueryFailure::Failure("No sealed query publication".into()))?;let request=p.request.clone();let panel=p.ticket.session;
  self.disk_call(p,|publisher,cancel|publisher.selected_membership(panel,&token,&request,ids,cancel))
 }
 pub(super) fn change_selection_query(&mut self,p:&mut SearchPanel,mut next:QueryRequest,changed:bool)->Result<QueryRequest,QueryFailure>{
  let panel=p.ticket.session;
  if changed{self.disk_call(p,|publisher,_|publisher.drop_selection_session(panel))?;p.selection.clear();}
  else{next.calendar=p.request.calendar.clone();let update=next.clone();self.disk_call(p,|publisher,cancel|publisher.rebind_selection_query(panel,update,cancel))?;}
  Ok(next)
 }
 pub(super) fn drop_panel_selection(&mut self,panel:u64)->Result<(),QueryFailure>{
  if self.stopped{return Err(QueryFailure::Failure("Compact owner stopped".into()))}
  let cap=self.session.capability().ok_or(QueryFailure::Paused)?;
  let(result,closed)=self.session.with_source(&cap,|source,cancel|{
   if cancel.is_cancelled()||source.cache_guard.cancel.is_cancelled(){return Ok((Err(PushedQueryFailure::Cancelled),source.publisher.closed()))}
   let result=source.publisher.drop_selection_session(panel);Ok((result,source.publisher.closed()))
  }).map_err(|_|QueryFailure::Paused)?;
  if closed{self.stopped=true;self.fail("Selection release owner stopped".into());self.session.request_release();}
  result.map_err(|e|match e{PushedQueryFailure::Cancelled=>QueryFailure::Paused,PushedQueryFailure::Failure(e)=>QueryFailure::Failure(e)})
 }
 pub(super) fn current_query_token(&mut self)->Result<Option<QueryToken>,QueryFailure>{
  let cap=self.session.capability().ok_or(QueryFailure::Paused)?;
  let (r,closed)=self.session.with_source(&cap,|s,_|Ok((s.publisher.session_token(),s.publisher.closed()))).map_err(|_|QueryFailure::Paused)?;
  if closed{let message=match &r{Err(PushedQueryFailure::Failure(m))=>m.clone(),_=>"Compact token owner stopped".into()};self.stopped=true;self.fail(message);self.session.request_release();}
  r.map_err(|e|match e{PushedQueryFailure::Cancelled=>QueryFailure::Paused,PushedQueryFailure::Failure(s)=>QueryFailure::Failure(s)})
 }
 pub(super) fn resolve_members(&mut self,p:&SearchPanel,selector:Selector,max:usize,verify:bool)->Result<ResolvedMembers,QueryFailure>{
  #[cfg(test)] let _phase_timing=crate::compact_runtime_router::diagnostics::scan_timing::span(14);
  if self.stopped{return Err(QueryFailure::Failure("Compact owner stopped".into()))}
  let token=p.token.as_ref().ok_or_else(||QueryFailure::Failure("No sealed query publication".into()))?;
  let cap=self.session.capability().ok_or(QueryFailure::Paused)?;
  let panel_cancel=p.cancel.clone();let request=p.request.clone();
  #[cfg(test)] let before_return=self.before_query_return.take();
  #[cfg(test)] let probe=self.query_cancel_probe.clone();
  let (result,closed)=self.session.with_source(&cap,|s,cancel|{
   let a=cancel.clone();let b=panel_cancel.clone();let c=s.cache_guard.cancel.clone();
   let cancelled:filesmate_compact_index_slice::sorted_query::Cancellation=Arc::new(move||{#[cfg(test)] if let Some(p)=&probe{p();} a.is_cancelled()||b.is_cancelled()||c.is_cancelled()});
   if cancelled(){return Ok((Err(QueryFailure::Paused),s.publisher.closed()))}
   let result=s.publisher.resolve_session(token,&request,selector,budget(max),cancelled.clone(),verify)
    .map_err(|e|match e{PushedQueryFailure::Cancelled=>QueryFailure::Paused,PushedQueryFailure::Failure(s)=>QueryFailure::Failure(s)});
   #[cfg(test)] if let Some(h)=before_return{h();}
   // Original storage failure wins over cancellation observed after the read.
   let result=match result{Ok(_) if cancelled()=>Err(QueryFailure::Paused),other=>other};
   Ok((result,s.publisher.closed()))
  }).map_err(|_|QueryFailure::Paused)?;
  if closed{let message=match &result{Err(QueryFailure::Failure(m))=>m.clone(),_=>"Compact resolver stopped".into()};self.stopped=true;self.fail(message);self.session.request_release();}
  result
 }
 fn exact_members(&mut self,p:&SearchPanel,ids:Vec<i64>,max:usize,verify:bool)->Result<Vec<Member>,String>{
  let wanted=ids.len();let r=self.resolve_members(p,Selector::Locations(ids),max,verify).map_err(failure)?;
  if r.entries.len()!=wanted{return Err("Selected row left current query; no operation captured".into())}Ok(r.entries)
 }
 fn one_member(&mut self,p:&SearchPanel,id:RowId)->Result<Member,String>{
  self.exact_members(p,vec![id.0],1,false)?.pop().ok_or_else(||"Missing query member".into())
 }
 fn disk_call<T>(&mut self,p:&SearchPanel,f:impl FnOnce(&mut Publisher,filesmate_compact_index_slice::sorted_query::Cancellation)->Result<T,PushedQueryFailure>)->Result<T,QueryFailure>{
  if self.stopped{return Err(QueryFailure::Failure("Compact owner stopped".into()))}
  let cap=self.session.capability().ok_or(QueryFailure::Paused)?;let panel=p.cancel.clone();
  let (result,closed)=self.session.with_source(&cap,|s,cancel|{
   let a=cancel.clone();let b=s.cache_guard.cancel.clone();let cancelled:filesmate_compact_index_slice::sorted_query::Cancellation=Arc::new(move||a.is_cancelled()||b.is_cancelled()||panel.is_cancelled());
   if cancelled(){return Ok((Err(PushedQueryFailure::Cancelled),s.publisher.closed()))}
   let result=f(&mut s.publisher,cancelled);Ok((result,s.publisher.closed()))
  }).map_err(|_|QueryFailure::Paused)?;
  if closed{let message=match &result{Err(e)=>e.to_string(),_=>"Compact selection owner stopped".into()};self.stopped=true;self.fail(message);self.session.request_release();}
  result.map_err(|e|match e{PushedQueryFailure::Cancelled=>QueryFailure::Paused,PushedQueryFailure::Failure(e)=>QueryFailure::Failure(e)})
 }
 fn refresh_selection_stats(&mut self,p:&mut SearchPanel)->Result<(),String>{
  let panel=p.ticket.session;let result=self.disk_call(p,|publisher,cancel|publisher.selected_summary(panel,cancel)).map_err(failure)?;
  let mut size=SelectionSize::default();
  if let Some(s)=result{
   size.files=usize::try_from(s.files).map_err(|_|"Selected file count overflow")?;
   size.folders=usize::try_from(s.folders).map_err(|_|"Selected folder count overflow")?;
   size.bytes=s.bytes;size.overflow=s.overflow;
   for (volume,id) in s.folder_ids{if id[8..]!=[0;8]{return Err("Selected FileId exceeds production width".into())}size.folder_ids.push(FileId{volume,object:u64::from_le_bytes(id[..8].try_into().unwrap())});}
  }
  p.selection.aggregate=size;Ok(())
 }
 fn select_members(&mut self,p:&mut SearchPanel,selection:SelectionCommand,primary:Option<RowId>)->Result<(),String>{
  #[cfg(test)] let _phase_timing=crate::compact_runtime_router::diagnostics::scan_timing::span(11);
  use filesmate_compact_index_slice::{selection::SelectionAction as Action,sorted_query::SymbolicSelection as Set};
  let base=p.request.offset;let mut one=None;
  let (selector,action)=match selection{
   SelectionCommand::Clear=>(Set::default(),Action::Replace),
   SelectionCommand::All=>(Set{default_selected:true,..Default::default()},Action::Replace),
   SelectionCommand::One{row,toggle}=>{one=Some(self.one_member(p,row)?);(Set{overrides:vec![(row.0,true)],..Default::default()},if toggle{Action::Toggle}else{Action::Replace})},
   SelectionCommand::Index{index,toggle}=>{let n=base.checked_add(index).ok_or("Selection ordinal overflow")?;if n>=p.total{return Err("Selection index left query".into())}one=self.resolve_members(p,Selector::Ordinals{start:n,end:n+1},1,false).map_err(failure)?.entries.pop();(Set{ranges:vec![(n,n+1)],..Default::default()},if toggle{Action::Toggle}else{Action::Replace})},
   SelectionCommand::Range{start,end,additive}=>{let a=base.checked_add(start.min(end)).ok_or("Selection ordinal overflow")?;let b=base.checked_add(start.max(end)).and_then(|n|n.checked_add(1)).ok_or("Selection ordinal overflow")?;if b>p.total{return Err("Selection ordinal budget exceeds current query".into())}(Set{ranges:vec![(a,b)],..Default::default()},if additive{Action::Union}else{Action::Replace})},
   SelectionCommand::RangeFrom{anchor,end,additive}=>{let a=self.one_member(p,anchor)?.ordinal;let b=base.checked_add(end).ok_or("Selection ordinal overflow")?;if b>=p.total{return Err("Selection ordinal budget exceeds current query".into())}(Set{ranges:vec![(a.min(b),a.max(b)+1)],..Default::default()},if additive{Action::Union}else{Action::Replace})},
   SelectionCommand::Indices{..}=>return Err("Rectangle selection requires directory projection".into()),
  };
  let primary=match primary{Some(id)=>Some(self.one_member(p,id)?),None=>one};
  let token=p.token.clone().ok_or("No sealed query publication")?;let request=p.request.clone();let panel=p.ticket.session;
  let cap=self.disk_call(p,|publisher,cancel|publisher.mutate_selection_session(panel,&token,&request,selector,action,cancel)).map_err(failure)?;
  p.selection.count=usize::try_from(cap.count()).map_err(|_|"Selected count overflow")?;p.selection.cap=Some(cap);p.selection.members.clear();p.selection.primary=primary;p.selection.changed();self.dirty=true;
  self.refresh_selection_stats(p)?;
  // Optional inert memory cache, never membership authority. Large sets remain on disk.
  if p.selection.count<=MAX_SELECTED{
   if let Ok(found)=self.disk_call(p,|publisher,cancel|publisher.capture_disk_selection(panel,&token,&request,budget(MAX_SELECTED),cancel,false,true)){
    p.selection.members=found.entries.into_iter().map(|m|(m.id.0,m)).collect();
   }
  }
  Ok(())
 }
 fn capture_members(&mut self,p:&SearchPanel,one:Option<RowId>)->Result<Vec<LocatedFile>,String>{
  if one.is_none()&&p.selection.count>DIRECTORY_OPERATION_LIMIT{return Err("Capture exceeds 1024 items; no partial operation".into())}
  let members=if let Some(id)=one{self.exact_members(p,vec![id.0],1,true)?}else{
   let token=p.token.clone().ok_or("No sealed query publication")?;let request=p.request.clone();let panel=p.ticket.session;
   self.disk_call(p,|publisher,cancel|publisher.capture_disk_selection(panel,&token,&request,budget(DIRECTORY_OPERATION_LIMIT),cancel,true,false)).map_err(failure)?.entries
  };
  let files:Vec<_>=members.into_iter().map(|m|m.entry.file).collect();
  if serde_json::to_vec(&files).map_err(error)?.len()+1024>MAX_FRAME_BYTES{return Err("Capture exceeds 1 MiB; no partial operation".into())}Ok(files)
 }
 fn capture_memory_state(&mut self,p:&SearchPanel,fractional_ratio:f32,suspended:bool)->Result<ViewMemory,String>{
  if p.selection.count>MAX_SELECTED{return Err(fm_contracts::VIEW_MEMORY_CAPACITY.into())}
  let members=if suspended{
   if p.selection.members.len()!=p.selection.count{return Err("Complete inert selection memory unavailable after release".into())}p.selection.members.values().cloned().collect::<Vec<_>>()
  }else{
   let token=p.token.clone().ok_or("No sealed query publication")?;let request=p.request.clone();let panel=p.ticket.session;
   self.disk_call(p,|publisher,cancel|publisher.capture_disk_selection(panel,&token,&request,budget(MAX_SELECTED),cancel,false,true)).map_err(failure)?.entries
  };
  let memory=ViewMemory{schema:VIEW_MEMORY_SCHEMA,root:self.root.clone(),options:search_memory_options(&p.options),query_scope:Some(match p.request.scope{Scope::Directory=>0,Scope::Subtree=>1,Scope::Global=>2}),selected:vec![],expanded:vec![],parents:vec![],primary:p.selection.primary.as_ref().map(|m|m.entry.file.clone()),anchor:p.selection.anchor.as_ref().map(|m|m.entry.file.clone()),anchor_index:p.selection.anchor_index,fractional_ratio,state:if suspended{LoadState::Cancelled}else{self.state.clone()}};
  let mut b=ViewMemoryBuilder::new(memory)?;for m in members{b.push(MemoryItems::Selected,m.entry.file)?}b.finish()
 }
 fn restore_memory_state(&mut self,p:&mut SearchPanel,memory:&ViewMemory)->Result<MemoryRestoreSummary,String>{
  memory.validate()?;
  if memory.root!=self.root||memory.options!=search_memory_options(&p.options)||memory.query_scope!=Some(match p.request.scope{Scope::Directory=>0,Scope::Subtree=>1,Scope::Global=>2})||!memory.expanded.is_empty()||!memory.parents.is_empty(){return Err("Saved search root/query/scope changed or directory-only state supplied".into())}
  let mut files=memory.selected.clone();for f in [&memory.primary,&memory.anchor].into_iter().flatten(){if !files.contains(f){files.push(f.clone())}}
  let found=self.resolve_members(p,Selector::Located(files.iter().map(located).collect()),MAX_SELECTED+2,true).map_err(failure)?.entries;
  let lookup=|f:&LocatedFile|found.iter().find(|m|&m.entry.file==f).cloned();
  let mut next=BTreeMap::new();for f in &memory.selected{if let Some(m)=lookup(f){next.insert(m.id.0,m);}}
  members_fit(&next)?;
  let primary=memory.primary.as_ref().and_then(lookup);let anchor=memory.anchor.as_ref().and_then(lookup);state_fit(&next,&primary,&anchor)?;
  let selected=next.len();let token=p.token.clone().ok_or("No sealed query publication")?;let request=p.request.clone();let panel=p.ticket.session;
  let selector=filesmate_compact_index_slice::sorted_query::SymbolicSelection{overrides:next.keys().map(|id|(*id,true)).collect(),..Default::default()};
  let cap=self.disk_call(p,|publisher,cancel|publisher.mutate_selection_session(panel,&token,&request,selector,filesmate_compact_index_slice::selection::SelectionAction::Replace,cancel)).map_err(failure)?;
  p.selection.count=selected;p.selection.cap=Some(cap);p.selection.members=next;p.selection.primary=primary;p.selection.anchor=anchor;p.selection.anchor_index=memory.anchor_index;p.selection.changed();self.dirty=true;self.refresh_selection_stats(p)?;
  Ok(MemoryRestoreSummary{selected,wanted_selected:memory.selected.len(),expanded:0,wanted_expanded:0,notice:if selected==memory.selected.len(){"Search state restored".into()}else{"Some saved identities are absent from current query".into()}})
 }
 pub(super) fn finish_restores(&mut self){
  let ids:Vec<_>=self.panels.iter().filter(|(_,p)|p.restore.is_some()).map(|(id,_)|*id).collect();
  for id in ids{if self.pending.len()>=NORMAL_PENDING_HIGH_WATER{self.dirty=true;break}let mut p=self.panels.remove(&id).unwrap();
   if p.restore.as_ref().is_some_and(|(ticket,_,_)|*ticket!=p.ticket){reject_restore(&mut p,"Search ticket changed before memory restore",&mut self.pending);}
   else if p.cancel.is_cancelled()||self.stopped||self.session.release_requested(){reject_restore(&mut p,"Search restore cancelled or source stopped",&mut self.pending);}
   else if p.token.is_some(){let(_,request,memory)=p.restore.take().unwrap();let result=self.restore_memory_state(&mut p,&memory);emit(&p.reply,DirectoryUpdate::MemoryRestored{ticket:p.ticket,request,result},&mut self.pending);}
   else if !matches!(self.state,LoadState::Unknown|LoadState::Loading){reject_restore(&mut p,"No sealed snapshot for memory restore",&mut self.pending);}
   self.panels.insert(id,p);
  }
 }
 pub(super) fn session_command(&mut self,command:DirectoryCommand){
  let ticket=match &command{DirectoryCommand::Select{ticket,..}|DirectoryCommand::Anchor{ticket,..}|DirectoryCommand::Capture{ticket,..}|DirectoryCommand::CaptureSelection{ticket,..}|DirectoryCommand::Details{ticket,..}|DirectoryCommand::CaptureMemory{ticket,..}|DirectoryCommand::RestoreSelectionMemory{ticket,..}|DirectoryCommand::RestoreMemory{ticket,..}=>*ticket,_=>return};
  let Some(mut p)=self.panels.remove(&ticket.session) else{
   match command{
    DirectoryCommand::Capture{request,reply,..}|DirectoryCommand::CaptureSelection{request,reply,..}=>emit(&reply,DirectoryUpdate::Captured{ticket,request,result:Err("Search session closed".into())},&mut self.pending),
    DirectoryCommand::CaptureMemory{request,reply,..}=>emit(&reply,DirectoryUpdate::MemoryCaptured{ticket,revision:0,request,result:Err("Search session closed".into())},&mut self.pending),_=>{}}
   return
  };
  let active=p.ticket==ticket&&!p.cancel.is_cancelled()&&!self.stopped;
  let mut command_error=None;
  if active&&matches!(&command,DirectoryCommand::Select{..}|DirectoryCommand::Anchor{..}){reject_restore(&mut p,"New user action replaced pending memory restore",&mut self.pending);}
  match command{
   DirectoryCommand::Select{revision,selection,primary,..}=>{
    if !active||revision!=p.revision{emit(&p.reply,DirectoryUpdate::Rejected{ticket,revision:p.revision,query_generation:p.query_generation,message:"Search selection revision expired; no mutation".into()},&mut self.pending);self.dirty=true;}
    else if let Err(e)=self.select_members(&mut p,selection,primary){command_error=Some(e)}
   },
   DirectoryCommand::Anchor{row,index,..}=>{if active{let result=match row{Some(id)=>self.one_member(&p,id).map(Some),None=>Ok(None)};match result{Ok(m)=>{if let Err(e)=state_fit(&p.selection.members,&p.selection.primary,&m){command_error=Some(e)}else{p.selection.anchor=m;p.selection.anchor_index=index;p.selection.memory_revision=p.selection.memory_revision.saturating_add(1);}},Err(e)=>command_error=Some(e)}}},
   DirectoryCommand::Capture{revision,request,one,reply,..}=>{let result=if active&&revision==p.revision{self.capture_members(&p,one)}else{Err("Captured search session/revision expired; no mutation".into())};if result.is_err(){p.total_binding=None;}emit(&reply,DirectoryUpdate::Captured{ticket,request,result},&mut self.pending)},
   DirectoryCommand::CaptureSelection{revision,expected_selection_revision,request,one,reply,..}=>{let result=if !active||revision!=p.revision{Err("captured search session/revision expired; no mutation".into())}else if expected_selection_revision!=p.selection.revision{Err("captured search selection changed; no mutation".into())}else{self.capture_members(&p,one)};if result.is_err(){p.total_binding=None;}emit(&reply,DirectoryUpdate::Captured{ticket,request,result},&mut self.pending)},
   DirectoryCommand::Details{preview,row,..}=>{if active{match self.one_member(&p,row){Ok(m)=>emit(&p.reply,DirectoryUpdate::Details{ticket:preview,text:format!("{}\n{}\n{} bytes\nModified UTC ms: {}",m.entry.name,m.entry.file.path.display(),m.entry.size,m.entry.modified_ms)},&mut self.pending),Err(e)=>command_error=Some(e)}}},
   DirectoryCommand::CaptureMemory{revision,request,fractional_ratio,reply,..}=>{let suspended=p.ticket==ticket&&revision.is_none()&&(p.cancel.is_cancelled()||self.session.release_requested());let result=if (active&&revision==Some(p.revision))||suspended{self.capture_memory_state(&p,fractional_ratio,suspended)}else{Err("Search memory session/revision expired".into())};if result.is_err(){p.total_binding=None;}emit(&reply,DirectoryUpdate::MemoryCaptured{ticket,revision:p.revision,request,result},&mut self.pending)},
   DirectoryCommand::RestoreSelectionMemory{request,..}=>emit(&p.reply,DirectoryUpdate::MemoryRestored{ticket,request,result:Err("Navigation selection belongs to a live directory, not search".into())},&mut self.pending),
   DirectoryCommand::RestoreMemory{request,memory,..}=>{
    let validity=memory.validate();
    if active&&validity.is_ok()&&p.token.is_none(){reject_restore(&mut p,"New restore replaced prior request",&mut self.pending);p.restore=Some((ticket,request,memory));self.dirty=true;}
    else{let result=if !active{Err("Search restore session expired".into())}else{validity.and_then(|_|self.restore_memory_state(&mut p,&memory))};if result.is_err(){p.total_binding=None;}emit(&p.reply,DirectoryUpdate::MemoryRestored{ticket,request,result},&mut self.pending)}
   },_=>{}
  }
  if let Some(message)=command_error{p.total_binding=None;emit(&p.reply,DirectoryUpdate::Error{ticket,message},&mut self.pending)}
  self.panels.insert(ticket.session,p);
 }
}
