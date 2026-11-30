//! Multi-source filename search. Bounded k-way ordinal merge; captures always
//! return to the originating actor and verify the exact displayed identity.
use fm_contracts::*;
use fm_index::{Command,Scope};
use fm_directory::service::Command as D;
use std::{collections::{BTreeMap,VecDeque},sync::{atomic::{AtomicU64,Ordering},mpsc::{self,Receiver,SyncSender,TrySendError}},time::{Instant,Duration}};
static VIEWS:AtomicU64=AtomicU64::new(1);
static WIRES:AtomicU64=AtomicU64::new(1u64<<63);
pub(super) enum Dispatch{Command{source:String,command:Command},Page{source:String,ticket:Ticket,revision:u64,start:usize}}
#[derive(Default)]pub(super) struct Manager{panels:BTreeMap<u64,Panel>}
struct Child{source:String,root:LocatedFile,ticket:Ticket,rx:Receiver<DirectoryUpdate>,cancel:Cancel,view:Option<ViewSummary>,queue:VecDeque<DirectoryRow>,next:usize,waiting:bool,refresh_requested:bool,loading:Option<ViewSummary>,deferred_loading:bool}
#[derive(Clone)]struct Member{source:String,ticket:Ticket,revision:u64,row:RowId,entry:Entry}
struct Capture{ticket:Ticket,request:u64,reply:SyncSender<DirectoryUpdate>,members:Vec<(Member,Receiver<DirectoryUpdate>)>,files:Vec<LocatedFile>,deadline:Instant}
struct Panel{sources:Vec<(String,LocatedFile)>,omitted:BTreeMap<String,String>,ticket:Ticket,query_generation:u64,options:ViewOptions,cancel:Cancel,reply:SyncSender<DirectoryUpdate>,children:Vec<Child>,revision:u64,selection_revision:u64,primary:Option<i64>,selected:BTreeMap<i64,Member>,members:BTreeMap<i64,Member>,rows:Vec<DirectoryRow>,consumed:usize,total:usize,ready:bool,failed:bool,restart_requested:bool,external_refresh:bool,deadline:Instant,pending:VecDeque<(SyncSender<DirectoryUpdate>,DirectoryUpdate)>,capture:Option<Capture>}
impl Manager{
 pub fn contains(&self,session:u64)->bool{self.panels.contains_key(&session)}
 pub(super) fn stale_search(&self,ticket:Ticket,q:u64)->bool{self.panels.get(&ticket.session).is_some_and(|p|p.ticket.lane==ticket.lane&&(ticket.generation,q)<(p.ticket.generation,p.query_generation))}
 pub(super) fn source_opening(&mut self,source:&str,ticket:Ticket)->Result<(),String>{
  for p in self.panels.values_mut(){if let Some(c)=p.children.iter_mut().find(|c|c.source==source&&c.ticket==ticket){
   if p.cancel.is_cancelled(){return Err("Global query was cancelled".into())}
   c.deferred_loading=true;c.loading=None;
   c.view=Some(ViewSummary{cache_epoch:0,selection_revision:0,memory_revision:0,cached_rows:vec![],metadata:Default::default(),selection_size:SelectionSize::unknown(0),ticket,revision:0,query_generation:p.query_generation,root:RowId(0),root_file:None,rows:0,total:0,selected:0,state:LoadState::Partial("来源正在初始化，尚未校验；当前结果和总数未包含此来源，就绪后自动更新".into()),issues:0,unknown:0,anchor_index:0,preview_changed:false,primary:None,primary_index:None});return Ok(())
  }}Err("Retired global child cannot wait for source opening".into())
 }
 pub(super) fn current_child(&self,source:&str,ticket:Ticket)->bool{self.panels.values().any(|p|!p.cancel.is_cancelled()&&p.children.iter().any(|c|c.source==source&&c.ticket==ticket&&!c.cancel.is_cancelled()))}
 pub fn report_error(&mut self,session:u64,message:String){if let Some(p)=self.panels.get_mut(&session){p.emit(p.reply.clone(),DirectoryUpdate::Error{ticket:p.ticket,message});}}
 pub fn start(&mut self,command:Command,sources:Vec<(String,LocatedFile)>)->Result<Vec<Dispatch>,String>{
  self.start_with_coverage(command,sources,BTreeMap::new())
 }
 fn start_with_coverage(&mut self,command:Command,sources:Vec<(String,LocatedFile)>,omitted:BTreeMap<String,String>)->Result<Vec<Dispatch>,String>{
  let Command::Search{ticket,options,query_generation,cancel,reply,..}=command else{return Err("Global owner expected a search".into())};
  if ticket.session>=1u64<<63{return Err("Reserved global child session".into())}
  if !self.panels.contains_key(&ticket.session)&&self.panels.len()>=128{return Err("同时搜索会话超过128个资源预算；未继续排队".into())}
  if self.panels.get(&ticket.session).is_some_and(|old|old.ticket.lane==ticket.lane&&(ticket.generation,query_generation)<(old.ticket.generation,old.query_generation)){return Err("Stale global search request; current query retained".into())}

  if sources.len()>64{return Err("Too many global sources".into())}
  for (i,(_,a)) in sources.iter().enumerate(){for(_,b)in sources.iter().skip(i+1){let a=path_key(&a.path);let b=path_key(&b.path);if a==b||a.starts_with(&(b.clone()+"005c"))||b.starts_with(&(a.clone()+"005c")){return Err("Global sources overlap; remove the redundant nested registration first".into())}}}
  let mut out=self.close(ticket.session);
  let mut children=Vec::new();let mut child_options=options.clone();child_options.query_offset=0;
  let all_sources=sources.clone();
  for(source,root)in sources{
   if omitted.contains_key(&source){continue;}
   let session=WIRES.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|v|v.checked_add(1)).map_err(|_|"Global session identities exhausted")?;
   let wire=Ticket{session,..ticket};let child_cancel=Cancel::default();let(tx,rx)=mpsc::sync_channel(16);
   out.push(Dispatch::Command{source:source.clone(),command:Command::Search{ticket:wire,path:root.path.clone(),expected:Some(root.id),scope:Scope::Subtree,options:child_options.clone(),query_generation,cancel:child_cancel.clone(),reply:tx}});
   children.push(Child{source,root,ticket:wire,rx,cancel:child_cancel,view:None,queue:VecDeque::new(),next:0,waiting:false,refresh_requested:false,loading:None,deferred_loading:false});
  }
  self.panels.insert(ticket.session,Panel{sources:all_sources,omitted,ticket,query_generation,options,cancel,reply,children,revision:VIEWS.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|v|v.checked_add(1)).map_err(|_|"Global view identities exhausted")?,selection_revision:0,primary:None,selected:BTreeMap::new(),members:BTreeMap::new(),rows:vec![],consumed:0,total:0,ready:false,failed:false,restart_requested:false,external_refresh:false,deadline:Instant::now()+Duration::from_secs(30),pending:VecDeque::new(),capture:None});Ok(out)
 }
 fn close(&mut self,session:u64)->Vec<Dispatch>{self.panels.remove(&session).map(|mut p|{p.fail_capture("Global search closed");p.close_children()}).unwrap_or_default()}
 pub fn close_all(&mut self)->Vec<Dispatch>{let ids=self.panels.keys().copied().collect::<Vec<_>>();ids.into_iter().flat_map(|id|self.close(id)).collect()}
 pub fn invalidate_source(&mut self,source:&str)->Vec<Dispatch>{let mut out=vec![];for p in self.panels.values_mut(){if p.children.iter().any(|c|c.source==source){p.fail("An indexed source changed; refresh global search".into());out.extend(p.close_children());}}out}
 pub fn dispatch_failed(&mut self,source:&str,ticket:Ticket,message:String)->Vec<Dispatch>{let mut out=vec![];for p in self.panels.values_mut(){if p.children.iter().any(|c|c.source==source&&c.ticket==ticket){out.extend(p.exclude_source(source,format!("Source dispatch failed: {message}")));}}out}

 /// Explicit operation/invalidation boundary, not a recurring retry timer.
 pub fn external_invalidated(&mut self){for p in self.panels.values_mut(){if !p.cancel.is_cancelled(){p.external_refresh=true;}}}
 pub fn poll(&mut self)->Vec<Dispatch>{
  let mut out=vec![];let mut restarts=vec![];
  for p in self.panels.values_mut(){
   if p.external_refresh&&!p.cancel.is_cancelled()&&!p.sources.iter().any(|(_,r)|file_reads().paused(&r.path,true)){
    p.external_refresh=false;p.omitted.retain(|_,reason|reason!="Cancelled");p.failed=false;p.restart_requested=true;
   }
   out.extend(p.poll());if p.restart_requested{
   restarts.push((Command::Search{ticket:p.ticket,path:Default::default(),expected:None,scope:Scope::Global,options:p.options.clone(),query_generation:p.query_generation,cancel:p.cancel.clone(),reply:p.reply.clone()},p.sources.clone(),p.omitted.clone()));
  }}
  for(command,sources,omitted)in restarts{
   let session=match &command{Command::Search{ticket,..}=>ticket.session,_=>unreachable!()};
   // Captures have their own request/reply channel. A verified completion (or
   // explicit cancellation reply) must survive internal view replacement,
   // including backpressure. Old view/page payloads must not cross revisions.
   let mut terminals=VecDeque::new();
   if let Some(old)=self.panels.get_mut(&session){
    old.fail_capture("Global query is refreshing; capture must be retried");
    while let Some((tx,event))=old.pending.pop_front(){if matches!(event,DirectoryUpdate::Captured{..}){terminals.push_back((tx,event));}}
   }
   match self.start_with_coverage(command,sources,omitted){
    Ok(work)=>out.extend(work),Err(e)=>self.report_error(session,e)
   }
   if let Some(current)=self.panels.get_mut(&session){terminals.append(&mut current.pending);current.pending=terminals;}
  }out
 }
 pub fn command(&mut self,command:D)->Result<Vec<Dispatch>,String>{
  if let D::Close(session)=command{return Ok(self.close(session))}
  let ticket=match &command{D::Page{ticket,..}|D::Select{ticket,..}|D::Anchor{ticket,..}|D::Options{ticket,..}|D::Refresh{ticket,..}|D::Capture{ticket,..}|D::CaptureSelection{ticket,..}|D::Details{ticket,..}|D::CaptureMemory{ticket,..}|D::RestoreMemory{ticket,..}|D::RestoreSelectionMemory{ticket,..}=>*ticket,_=>return Err("Unsupported global directory command".into())};
  if matches!(&command,D::Options{..}|D::Refresh{..}){
   let old=self.panels.get(&ticket.session).ok_or("Global session closed")?;
   if old.ticket!=ticket{return Err("Stale global ticket".into())}
   let command_marker=matches!(&command,D::Refresh{..});
   let(options,q,cancel)=match command{D::Options{options,query_generation,..}=>(options,query_generation,old.cancel.clone()),D::Refresh{cancel,..}=>(old.options.clone(),old.query_generation,cancel),_=>unreachable!()};
   let sources=old.sources.clone();let reply=old.reply.clone();
   let explicit_refresh=command_marker;
   let out=self.start(Command::Search{ticket,path:Default::default(),expected:None,scope:Scope::Global,options,query_generation:q,cancel,reply},sources)?;
   if explicit_refresh {for child in &mut self.panels.get_mut(&ticket.session).unwrap().children{child.refresh_requested=true;}}
   return Ok(out)
  }
  let p=self.panels.get_mut(&ticket.session).ok_or("Global session closed")?;
  if p.ticket!=ticket{return Err("Stale global ticket".into())}
  if p.pending.len()>=64{return Err("Global reply backpressure; retry after pending replies drain".into())}
  let mut out=vec![];
  match command{
   D::Page{revision,start,..}=>{if p.ready&&revision==p.revision{p.emit(p.reply.clone(),DirectoryUpdate::Page{ticket,revision,query_generation:p.query_generation,start,rows:p.rows.iter().skip(start).take(DIRECTORY_PAGE).cloned().collect()})}},
   D::Select{revision,selection,primary,..}=>{if !p.ready||p.failed||revision!=p.revision{return Err("Global selection revision expired".into())}p.select(selection,primary)?;p.publish();},
   D::Anchor{..}=>{},
   D::Capture{revision,request,one,reply,..}=>out.extend(p.capture(revision,None,request,one,reply)),
   D::CaptureSelection{revision,expected_selection_revision,request,one,reply,..}=>out.extend(p.capture(revision,Some(expected_selection_revision),request,one,reply)),
   D::Details{preview,row,..}=>{if let Some(m)=p.members.get(&row.0){let text=format!("{}\n{}\n{} bytes",m.entry.name,m.entry.file.path.display(),m.entry.size);p.emit(p.reply.clone(),DirectoryUpdate::Details{ticket:preview,text});}},
   D::CaptureMemory{request,reply,..}=>p.emit(reply,DirectoryUpdate::MemoryCaptured{ticket,revision:p.revision,request,result:Err("Global search memory is not yet restorable".into())}),
   D::RestoreMemory{request,..}|D::RestoreSelectionMemory{request,..}=>p.emit(p.reply.clone(),DirectoryUpdate::MemoryRestored{ticket,request,result:Err("Refresh the global search instead of restoring a stale cross-source selection".into())}),
   _=>return Err("Unsupported global command".into()),
  }Ok(out)
 }
}
impl Panel{
 fn emit(&mut self,reply:SyncSender<DirectoryUpdate>,event:DirectoryUpdate){self.pending.push_back((reply,event));}
 fn flush(&mut self){for _ in 0..16{let Some((tx,event))=self.pending.pop_front()else{break};match tx.try_send(event){Ok(())=>{},Err(TrySendError::Full(event))=>{self.pending.push_front((tx,event));break},Err(TrySendError::Disconnected(_))=>{self.cancel.cancel();}}}}
 fn fail_capture(&mut self,message:&str){if let Some(c)=self.capture.take(){self.emit(c.reply,DirectoryUpdate::Captured{ticket:c.ticket,request:c.request,result:Err(message.into())});self.flush();}}
 fn fail(&mut self,message:String){if self.failed{return}self.failed=true;self.ready=false;self.fail_capture(&message);self.emit(self.reply.clone(),DirectoryUpdate::Error{ticket:self.ticket,message});}
 fn close_children(&mut self)->Vec<Dispatch>{self.children.iter_mut().map(|c|{c.cancel.cancel();Dispatch::Command{source:c.source.clone(),command:Command::Directory(D::Close(c.ticket.session))}}).collect()}
 fn exclude_source(&mut self,source:&str,message:String)->Vec<Dispatch>{
  if self.failed||self.omitted.contains_key(source){return vec![]}
  let Some(child)=self.children.iter_mut().find(|c|c.source==source)else{return vec![]};
  child.cancel.cancel();let ticket=child.ticket;
  self.omitted.insert(source.to_owned(),message);self.restart_requested=true;self.ready=false;
  self.selected.clear();self.primary=None;self.fail_capture("Source coverage changed; selection must be reconfirmed");
  vec![Dispatch::Command{source:source.to_owned(),command:Command::Directory(D::Close(ticket.session))}]
 }
 fn coverage(&self)->(Vec<String>,usize){
  let mut reasons=vec![];let mut issues=0usize;
  for(source,root)in &self.sources{if let Some(reason)=self.omitted.get(source){reasons.push(format!("{}: unavailable: {reason}",root.path.display()));issues=issues.saturating_add(1);}}
  for child in &self.children{if let Some(view)=&child.view{
   issues=issues.saturating_add(view.issues);
   match &view.state{LoadState::Partial(reason)=>reasons.push(format!("{}: {reason}",child.root.path.display())),LoadState::Complete|LoadState::Empty=>{},other=>reasons.push(format!("{}: {other:?}",child.root.path.display()))}
  }}
  (reasons,issues)
 }
 fn publish(&mut self){
  for r in &mut self.rows{r.selected=self.selected.contains_key(&r.id.0)}
  let(reasons,issues)=self.coverage();let partial=!reasons.is_empty();
  let primary=self.primary.and_then(|id|self.selected.get(&id).map(|m|(RowId(id),m.entry.clone())));
  let view=ViewSummary{cache_epoch:0,selection_revision:self.selection_revision,memory_revision:self.selection_revision,cached_rows:self.rows.iter().cloned().enumerate().collect(),metadata:Default::default(),selection_size:SelectionSize::unknown(self.selected.len()),ticket:self.ticket,revision:self.revision,query_generation:self.query_generation,root:RowId(0),root_file:None,rows:self.rows.len(),total:self.total,selected:self.selected.len(),state:if partial{LoadState::Partial(format!("Results and total cover available observed entries only, not complete current filesystem coverage. {}",reasons.join("; ")))}else if self.total==0{LoadState::Empty}else{LoadState::Complete},issues,unknown:0,anchor_index:0,preview_changed:true,primary,primary_index:None};
  self.emit(self.reply.clone(),DirectoryUpdate::View(view));
 }
 fn select(&mut self,selection:SelectionCommand,primary:Option<RowId>)->Result<(),String>{
  let mut next=self.selected.clone();let row_at=|i:usize|self.rows.get(i).map(|r|r.id.0).ok_or("Global selection index is outside the current page");

  match selection{
   SelectionCommand::One{row,toggle}=>{if !toggle{next.clear()}let m=self.members.get(&row.0).ok_or("Global row identity expired")?;if toggle&&next.remove(&row.0).is_some(){}else{next.insert(row.0,m.clone());}},
   SelectionCommand::Index{index,toggle}=>{let id=row_at(index)?;if !toggle{next.clear()}let m=self.members.get(&id).ok_or("Global row identity expired")?;if toggle&&next.remove(&id).is_some(){}else{next.insert(id,m.clone());}},
   SelectionCommand::Clear=>next.clear(),SelectionCommand::All=>{if self.total>self.rows.len(){return Err("Select-all across global result pages is not yet supported; no partial selection was applied".into())}next=self.members.clone()},
   SelectionCommand::Range{start,end,additive}=>{if !additive{next.clear()}for i in start.min(end)..=start.max(end){let id=row_at(i)?;next.insert(id,self.members[&id].clone());}},
   SelectionCommand::RangeFrom{anchor,end,additive}=>{let start=self.rows.iter().position(|r|r.id==anchor).ok_or("Global anchor expired")?;if !additive{next.clear()}for i in start.min(end)..=start.max(end){let id=row_at(i)?;next.insert(id,self.members[&id].clone());}},
   SelectionCommand::Indices{indices,mode,expected_selection_revision}=>{if expected_selection_revision!=self.selection_revision{return Err("Global selection changed".into())}if mode==SelectionMode::Replace{next.clear()}for i in indices{let id=row_at(i)?;if mode==SelectionMode::Toggle&&next.remove(&id).is_some(){}else{next.insert(id,self.members[&id].clone());}}},
  }
  self.selected=next;self.primary=primary.map(|r|r.0).filter(|id|self.selected.contains_key(id)).or_else(||self.primary.filter(|id|self.selected.contains_key(id))).or_else(||self.selected.keys().next().copied());self.selection_revision=self.selection_revision.checked_add(1).ok_or("Global selection identity exhausted")?;Ok(())
 }
 fn capture(&mut self,revision:u64,selection:Option<u64>,request:u64,one:Option<RowId>,reply:SyncSender<DirectoryUpdate>)->Vec<Dispatch>{
  let result=(||{if self.failed||!self.ready||revision!=self.revision||selection.is_some_and(|s|s!=self.selection_revision){return Err("Global capture revision expired")}
   if self.capture.is_some(){return Err("Another global capture is pending")}
   let selected=match one{Some(id)=>vec![self.members.get(&id.0).ok_or("Global capture row expired")?.clone()],None=>self.selected.values().cloned().collect()};Ok(selected)})();
  let members=match result{Ok(v)=>v,Err(e)=>{self.emit(reply,DirectoryUpdate::Captured{ticket:self.ticket,request,result:Err(e.into())});return vec![]}};
  let mut out=vec![];let mut pending=vec![];
  for m in members{let(tx,rx)=mpsc::sync_channel(1);out.push(Dispatch::Command{source:m.source.clone(),command:Command::Directory(D::Capture{ticket:m.ticket,revision:m.revision,request,one:Some(m.row),reply:tx})});pending.push((m,rx));}
  self.capture=Some(Capture{ticket:self.ticket,request,reply,members:pending,files:vec![],deadline:Instant::now()+Duration::from_secs(10)});out
 }
 fn poll_capture(&mut self){let Some(mut c)=self.capture.take()else{return};let mut error=None;let mut pending=vec![];for(m,rx)in c.members.drain(..){match rx.try_recv(){Ok(DirectoryUpdate::Captured{ticket,request,result})if ticket==m.ticket&&request==c.request=>match result{Ok(files)if files.len()==1&&files[0]==m.entry.file=>c.files.extend(files),Ok(_)=>error=Some("Global capture identity changed".into()),Err(e)=>error=Some(e)},Ok(_)=>error=Some("Unexpected global capture response".into()),Err(mpsc::TryRecvError::Empty)=>pending.push((m,rx)),Err(_)=>error=Some("Global capture source disconnected".into())}}
  c.members=pending;if Instant::now()>=c.deadline{error=Some("Global capture timed out".into())}
  if let Some(e)=error{self.emit(c.reply,DirectoryUpdate::Captured{ticket:c.ticket,request:c.request,result:Err(e)});}else if c.members.is_empty(){self.emit(c.reply,DirectoryUpdate::Captured{ticket:c.ticket,request:c.request,result:Ok(c.files)});}else{self.capture=Some(c)}
 }
 fn poll(&mut self)->Vec<Dispatch>{
  self.flush();let mut out=vec![];
  if self.cancel.is_cancelled(){if !self.failed{self.fail("Global query cancelled".into());out.extend(self.close_children());}return out}
  if self.failed{return out}
  if self.restart_requested{return out}
  if self.children.is_empty()&&!self.omitted.is_empty(){let(reasons,_)=self.coverage();self.fail(format!("No registered source can serve this query. {}",reasons.join("; ")));return out}
  self.poll_capture();
  let mut failures=vec![];
  for c in &mut self.children{for _ in 0..16{match c.rx.try_recv(){
   Ok(DirectoryUpdate::View(v))=>{if v.ticket!=c.ticket{continue}if c.refresh_requested {c.refresh_requested=false;c.view=None;c.queue.clear();c.next=0;c.waiting=false;out.push(Dispatch::Command{source:c.source.clone(),command:Command::Directory(D::Refresh{ticket:c.ticket,cancel:c.cancel.clone()})});continue}
    if matches!(v.state,LoadState::Loading){
     if !c.deferred_loading&&c.view.as_ref().is_some_and(|old|old.revision!=v.revision){self.restart_requested=true;break}
     // Keep no rows, identities or selection from a non-queryable progress view.
     let mut notice=v;notice.cached_rows.clear();notice.rows=0;notice.total=0;notice.selected=0;notice.primary=None;notice.primary_index=None;notice.selection_size=SelectionSize::default();
     c.loading=Some(notice);continue;
    }
    if matches!(v.state,LoadState::Unknown){continue}
    if matches!(v.state,LoadState::Failed(_)|LoadState::Cancelled){failures.push((c.source.clone(),format!("{:?}",v.state)));break}
    if c.deferred_loading{self.restart_requested=true;break}
    if let Some(old)=&c.view{if old.revision!=v.revision{self.restart_requested=true;break}}
    c.loading=None;c.view=Some(v);},
   Ok(DirectoryUpdate::Page{ticket,revision,start,rows,..})=>{if ticket==c.ticket&&c.view.as_ref().is_some_and(|v|v.revision==revision)&&c.waiting&&start==c.next{c.waiting=false;c.next+=rows.len();if rows.is_empty()&&c.view.as_ref().is_some_and(|v|c.next<v.total){failures.push((c.source.clone(),"Source returned an incomplete global ordinal page".into()));break}c.queue.extend(rows);}},
   Ok(DirectoryUpdate::Error{ticket,message})=>{if ticket!=c.ticket{continue}failures.push((c.source.clone(),message));break},Ok(_)=>{},Err(mpsc::TryRecvError::Empty)=>break,Err(_)=>{failures.push((c.source.clone(),"Global source closed".into()));break}
  }}}
  for(source,message)in failures{out.extend(self.exclude_source(&source,message));}
  if self.restart_requested{self.ready=false;self.selected.clear();self.primary=None;self.fail_capture("Indexed contents changed; query is refreshing");return out}
  if self.ready{return out}
  if Instant::now()>=self.deadline{
   let mut deferred=false;
   for child in &mut self.children{
    if child.view.is_none(){if let Some(mut progress)=child.loading.take(){
     // A bounded incomplete snapshot, never a claim this source is empty or
     // currently healthy. Keep the child subscription for its real result.
     progress.state=LoadState::Partial("此来源曾报告正在加载，尚未提供查询结果；当前条目和总数未包含此来源，结果到达后会自动更新".into());
     child.view=Some(progress);child.deferred_loading=true;deferred=true;
    }}
   }
   let stalled=self.children.iter().filter(|c|c.view.is_none()||c.waiting).map(|c|c.source.clone()).collect::<Vec<_>>();
   if !stalled.is_empty(){for source in stalled{out.extend(self.exclude_source(&source,"Source query timed out; retry or inspect source status".into()));}return out}
   if deferred{self.deadline=Instant::now()+Duration::from_secs(30);}
   else{self.fail("Global merge timed out".into());out.extend(self.close_children());return out}
  }
  if self.children.iter().any(|c|c.view.is_none()){return out}
  self.total=match self.children.iter().try_fold(0usize,|n,c|n.checked_add(c.view.as_ref().unwrap().total)){Some(n)=>n,None=>{self.fail("Global result count overflow".into());return out}};
  for _ in 0..4096{
   let mut waiting=false;for c in &mut self.children{if c.queue.is_empty()&&c.next<c.view.as_ref().unwrap().total{waiting=true;if !c.waiting{c.waiting=true;out.push(Dispatch::Page{source:c.source.clone(),ticket:c.ticket,revision:c.view.as_ref().unwrap().revision,start:c.next});}}}
   if waiting{break}
   let mut best:Option<usize>=None;
   for(i,c)in self.children.iter().enumerate(){let Some(row)=c.queue.front()else{continue};if let Some(b)=best{let other: &Child=&self.children[b];let right=other.queue.front().unwrap();let order=match fm_index::compact_runtime_router::compare_global_entries(&row.entry,&right.entry,&self.options){Ok(o)=>o,Err(e)=>{self.fail(e);return out}}.then(row.id.0.cmp(&right.id.0)).then(c.source.cmp(&other.source));if order.is_lt(){best=Some(i)}}else{best=Some(i)}}
   let Some(i)=best else{self.ready=true;self.publish();break};let c=&mut self.children[i];let mut row=c.queue.pop_front().unwrap();
   if self.consumed>=self.options.query_offset{let id=(self.rows.len()+1)as i64;let m=Member{source:c.source.clone(),ticket:c.ticket,revision:c.view.as_ref().unwrap().revision,row:row.id,entry:row.entry.clone()};row.id=RowId(id);row.selected=false;self.members.insert(id,m);self.rows.push(row);}
   self.consumed+=1;if self.rows.len()==MAX_PAGE{self.ready=true;self.publish();break}
  }out
 }
}

#[cfg(test)]mod tests{
 use super::*;
 pub(super) fn ticket()->Ticket{Ticket{session:501,lane:Lane::Query,generation:1}}
 pub(super) fn file(root:&str,id:u64)->LocatedFile{LocatedFile{path:root.into(),id:FileId{volume:id,object:1}}}
 pub(super) fn summary(t:Ticket,total:usize)->ViewSummary{ViewSummary{cache_epoch:0,selection_revision:0,memory_revision:0,cached_rows:vec![],metadata:Default::default(),selection_size:Default::default(),ticket:t,revision:7,query_generation:1,root:RowId(0),root_file:None,rows:total.min(MAX_PAGE),total,selected:0,state:LoadState::Complete,issues:0,unknown:0,anchor_index:0,preview_changed:false,primary:None,primary_index:None}}
 fn row(source:&str,i:usize)->DirectoryRow{let n=2*i+usize::from(source=="b");DirectoryRow{tree_lines: None,id:RowId(i as i64+1),entry:Entry{file:file(&format!("{}:\\item{n}.txt",if source=="a"{"C"}else{"D"}),if source=="a"{1}else{2}),name:format!("item{n}.txt"),is_dir:false,is_link:false,size:n as u64,modified_ms:0,details:Default::default()},depth:0,expanded:false,selected:false,available:true,state:LoadState::Complete}}
 pub(super) fn run(offset:usize)->(Manager,Receiver<DirectoryUpdate>,BTreeMap<String,(Ticket,SyncSender<DirectoryUpdate>)>){
  let(tx,rx)=mpsc::sync_channel(64);let mut m=Manager::default();let mut options=ViewOptions::default();options.query_offset=offset;let starts=m.start(Command::Search{ticket:ticket(),path:Default::default(),expected:None,scope:Scope::Global,options,query_generation:1,cancel:Cancel::default(),reply:tx},vec![("a".into(),file("C:\\",1)),("b".into(),file("D:\\",2))]).unwrap();
  let mut child=BTreeMap::new();for d in starts{if let Dispatch::Command{source,command:Command::Search{ticket,reply,..}}=d{reply.send(DirectoryUpdate::View(summary(ticket,400))).unwrap();child.insert(source,(ticket,reply));}}
  for _ in 0..100{let work=m.poll();for d in work{if let Dispatch::Page{source,ticket,revision,start}=d{child[&source].1.send(DirectoryUpdate::Page{ticket,revision,query_generation:1,start,rows:(start..(start+DIRECTORY_PAGE).min(400)).map(|i|row(&source,i)).collect()}).unwrap();}}if m.panels[&501].ready{m.poll();break}}
  assert!(m.panels[&501].ready);(m,rx,child)
 }
 #[test]fn global_merge_sorts_before_offset_and_pages_beyond_each_source_first_window(){let(m,_,_)=run(350);let p=&m.panels[&501];assert_eq!(p.total,800);assert_eq!(p.rows.len(),MAX_PAGE);assert_eq!(p.rows.first().unwrap().entry.name,"item350.txt");assert_eq!(p.rows.last().unwrap().entry.name,"item549.txt");assert!(p.members.values().all(|m|m.row.0>1));}
 #[test]fn colliding_child_rows_capture_only_the_selected_source(){let(mut m,_,_)=run(0);let revision=m.panels[&501].revision;let(tx,rx)=mpsc::sync_channel(1);let d=m.command(D::Capture{ticket:ticket(),revision,request:9,one:Some(RowId(2)),reply:tx}).unwrap();assert_eq!(d.len(),1);for d in d{if let Dispatch::Command{source,command:Command::Directory(D::Capture{ticket,request,one,reply,..})}=d{assert_eq!(source,"b");assert_eq!(one,Some(RowId(1)));reply.send(DirectoryUpdate::Captured{ticket,request,result:Ok(vec![row("b",0).entry.file])}).unwrap();}else{panic!("capture must return to original actor")}}m.poll();m.poll();assert!(matches!(rx.try_recv(),Ok(DirectoryUpdate::Captured{result:Ok(files),..})if files.len()==1&&files[0]==row("b",0).entry.file));}
 #[test]fn late_source_revision_invalidates_global_capture(){let(mut m,_,child)=run(0);let old=m.panels[&501].revision;let(t,tx)=&child["a"];let mut v=summary(*t,400);v.revision=8;tx.send(DirectoryUpdate::View(v)).unwrap();m.poll();let(tx,rx)=mpsc::sync_channel(1);m.command(D::Capture{ticket:ticket(),revision:old,request:10,one:Some(RowId(1)),reply:tx}).unwrap();m.poll();assert!(matches!(rx.try_recv(),Ok(DirectoryUpdate::Captured{result:Err(_),..})));}
 #[test]fn query_restart_never_reuses_global_view_identity(){let(mut m,_,_)=run(0);let old=m.panels[&501].revision;m.command(D::Options{ticket:ticket(),query_generation:2,options:Default::default()}).unwrap();assert_ne!(m.panels[&501].revision,old);}
}

#[cfg(test)]mod live_refresh_tests{
 use super::*;
 #[test]fn explicit_refresh_reaches_each_real_child_after_search_admission(){
  let(mut m,_,_)=super::tests::run(0);
  let out=m.command(D::Refresh{ticket:super::tests::ticket(),cancel:Cancel::default()}).unwrap();
  let mut count=0;let mut senders=vec![];for d in out{if let Dispatch::Command{command:Command::Search{ticket,reply,..},..}=d{reply.send(DirectoryUpdate::View(super::tests::summary(ticket,1))).unwrap();senders.push(reply);count+=1;}}
  assert_eq!(count,2);
  let out=m.poll();assert_eq!(out.iter().filter(|d|matches!(d,Dispatch::Command{command:Command::Directory(D::Refresh{..}),..})).count(),2);
 }
}

// Append as a sibling #[cfg(test)] module in compact_product_search.rs.
#[cfg(test)]
mod smart_cross_page_tests {
 use super::*;
 fn row(source:usize,n:usize)->DirectoryRow {
  let name=match n/200 {0=>"needle.txt".to_string(),1=>format!("needle-{n}.txt"),_=>format!("x-needle-{n}.txt")};
  DirectoryRow{tree_lines: None,id:RowId(n as i64+1),entry:Entry{
   file:LocatedFile{id:FileId{volume:source as u64+1,object:n as u64+1},path:format!("{}:\\folder{n}\\{name}",if source==0{"C"}else{"D"}).into()},
   name,is_dir:false,is_link:false,size:(n*2+source) as u64,modified_ms:0,details:Default::default()},
   depth:0,expanded:false,selected:false,available:true,state:LoadState::Complete}
 }
 #[test]
 fn smart_two_sources_sort_before_cross_page_offset_without_losing_rows() {
  // Independent oracle: exact stem before prefix before contains; within each
  // tier the selected size-descending order applies. Never use the production
  // comparator to sort fixture streams or compute expected output.
  let oracle=|a:&DirectoryRow,b:&DirectoryRow| ((a.id.0-1)/200).cmp(&((b.id.0-1)/200))
   .then(b.entry.size.cmp(&a.entry.size));
  let mut streams=[(0..600).map(|n|row(0,n)).collect::<Vec<_>>(),(0..600).map(|n|row(1,n)).collect::<Vec<_>>()];
  for rows in &mut streams {rows.sort_by(oracle)}
  let mut expected=streams.iter().flatten().cloned().collect::<Vec<_>>();expected.sort_by(oracle);
  for offset in [0,190,390,790,1010] {
   let mut snapshot=SearchSnapshot::default();snapshot.ranking.smart_enabled=true;snapshot.sort="size".into();snapshot.descending=true;
   let options=ViewOptions{query:Some("needle".into()),query_offset:offset,search:Some(snapshot),grouping:EntryGrouping::Mixed,..Default::default()};
   let(tx,rx)=mpsc::sync_channel(64);let mut manager=Manager::default();let ticket=tests::ticket();
   let starts=manager.start(Command::Search{ticket,path:Default::default(),expected:None,scope:Scope::Global,options:options.clone(),query_generation:1,cancel:Cancel::default(),reply:tx},
    vec![("a".into(),tests::file("C:\\",1)),("b".into(),tests::file("D:\\",2))]).unwrap();
   let mut children=BTreeMap::new();let mut requested=BTreeMap::<String,Vec<usize>>::new();
   for dispatch in starts {if let Dispatch::Command{source,command:Command::Search{ticket,options:child,reply,..}}=dispatch {
    assert_eq!(child.query_offset,0);assert_eq!(child.search,options.search);assert_eq!(child.query,options.query);
    reply.send(DirectoryUpdate::View(tests::summary(ticket,600))).unwrap();children.insert(source,(ticket,reply));
   }else{panic!("unexpected initial dispatch")}}
   for _ in 0..200 {
    for dispatch in manager.poll() {if let Dispatch::Page{source,ticket,revision,start}=dispatch {
     requested.entry(source.clone()).or_default().push(start);let index=usize::from(source=="b");
     children[&source].1.send(DirectoryUpdate::Page{ticket,revision,query_generation:1,start,rows:streams[index].iter().skip(start).take(DIRECTORY_PAGE).cloned().collect()}).unwrap();
    }else{panic!("unexpected dispatch during stable merge")}}
    while let Ok(update)=rx.try_recv(){if let DirectoryUpdate::Error{message,..}=update{panic!("smart request rejected: {message}")}}
    if manager.panels[&ticket.session].ready {break}
   }
   let panel=&manager.panels[&ticket.session];assert!(panel.ready);assert!(!panel.failed);assert_eq!(panel.total,1200);
   let actual=panel.rows.iter().map(|r|r.entry.file.clone()).collect::<Vec<_>>();
   let want=expected.iter().skip(offset).take(MAX_PAGE).map(|r|r.entry.file.clone()).collect::<Vec<_>>();
   assert_eq!(actual,want,"global rank/order/offset mismatch at {offset}");
   let unique=actual.iter().map(|f|(f.id.volume,f.id.object)).collect::<std::collections::BTreeSet<_>>();assert_eq!(unique.len(),actual.len());
   if offset>=790 {assert!(requested.values().all(|pages|pages.iter().any(|start|*start>=200)),"must read beyond both source first windows")}
  }
 }
}

#[cfg(test)]mod coverage_tests{
 use super::*;
 fn options()->ViewOptions{let mut s=SearchSnapshot::default();s.ranking.smart_enabled=true;ViewOptions{query:Some("needle".into()),search:Some(s),..Default::default()}}
 fn row(source:&str)->DirectoryRow{DirectoryRow{tree_lines: None,id:RowId(1),entry:Entry{file:tests::file(&format!("{}:\\needle.txt",if source=="a"{"C"}else{"D"}),if source=="a"{1}else{2}),name:"needle.txt".into(),is_dir:false,is_link:false,size:1,modified_ms:0,details:Default::default()},depth:0,expanded:false,selected:false,available:true,state:LoadState::Complete}}
 fn start(sources:&[&str])->(Manager,Receiver<DirectoryUpdate>,Vec<Dispatch>){let(tx,rx)=mpsc::sync_channel(64);let mut m=Manager::default();let out=m.start(Command::Search{ticket:tests::ticket(),path:Default::default(),expected:None,scope:Scope::Global,options:options(),query_generation:9,cancel:Cancel::default(),reply:tx},sources.iter().map(|s|((*s).into(),tests::file(if *s=="a"{"C:\\"}else{"D:\\"},if *s=="a"{1}else{2}))).collect()).unwrap();(m,rx,out)}
 fn drive(m:&mut Manager,mut work:Vec<Dispatch>,states:&BTreeMap<String,LoadState>)->BTreeMap<String,(Ticket,SyncSender<DirectoryUpdate>)>{
  let mut peers=BTreeMap::new();
  for _ in 0..50{
   for dispatch in work{match dispatch{
    Dispatch::Command{source,command:Command::Search{ticket,options:child,reply,..}}=>{assert_eq!(child,options());let mut v=tests::summary(ticket,1);v.state=states[&source].clone();v.issues=if matches!(v.state,LoadState::Partial(_)){7}else{0};reply.send(DirectoryUpdate::View(v)).unwrap();peers.insert(source,(ticket,reply));},
    Dispatch::Page{source,ticket,revision,start}=>{peers[&source].1.send(DirectoryUpdate::Page{ticket,revision,query_generation:9,start,rows:if start==0{vec![row(&source)]}else{vec![]}}).unwrap();},_=>{}
   }}
   work=m.poll();if m.panels[&501].ready||m.panels[&501].failed{m.poll();return peers}
  }panic!("global coverage did not settle")
 }
 fn states(a:LoadState,b:Option<LoadState>)->BTreeMap<String,LoadState>{let mut s=BTreeMap::from([("a".into(),a)]);if let Some(b)=b{s.insert("b".into(),b);}s}
 fn latest(rx:&Receiver<DirectoryUpdate>)->ViewSummary{rx.try_iter().filter_map(|e|if let DirectoryUpdate::View(v)=e{Some(v)}else{None}).last().expect("published view")}
 #[test]fn normal_dto_single_observed_retains_reason_and_issue_count(){
  let(mut m,rx,work)=start(&["a"]);let _peers=drive(&mut m,work,&states(LoadState::Partial("read_issues=7; observed only".into()),None));let v=latest(&rx);assert_eq!(v.total,1);assert_eq!(v.issues,7);assert!(matches!(v.state,LoadState::Partial(s)if s.contains("read_issues=7")&&s.contains("not complete")));
 }
 #[test]fn normal_dto_global_partial_preserves_source_coverage(){
  let(mut m,rx,work)=start(&["a","b"]);let _peers=drive(&mut m,work,&states(LoadState::Partial("observed-not-live".into()),Some(LoadState::Complete)));let v=latest(&rx);assert_eq!(v.total,2);assert_eq!(v.issues,7);assert!(matches!(v.state,LoadState::Partial(s)if s.contains("observed-not-live")));
 }
 #[test]fn failed_source_keeps_healthy_results_and_capture_routes_only_to_participant(){
  let(mut m,rx,work)=start(&["a","b"]);let _peers=drive(&mut m,work,&states(LoadState::Complete,Some(LoadState::Failed("Dirty: needs explicit rebuild".into()))));let v=latest(&rx);assert_eq!(v.total,1);assert_eq!(v.issues,1);assert!(matches!(v.state,LoadState::Partial(s)if s.contains("Dirty")&&s.contains("D:")));assert!(m.panels[&501].members.values().all(|m|m.source=="a"));
  let(tx,crx)=mpsc::sync_channel(1);let work=m.command(D::Capture{ticket:tests::ticket(),revision:v.revision,request:81,one:Some(RowId(1)),reply:tx}).unwrap();assert_eq!(work.len(),1);for d in work{if let Dispatch::Command{source,command:Command::Directory(D::Capture{ticket,request,reply,..})}=d{assert_eq!(source,"a");reply.send(DirectoryUpdate::Captured{ticket,request,result:Ok(vec![row("a").entry.file])}).unwrap();}else{panic!("wrong capture route")}}
  m.poll();m.poll();assert!(matches!(crx.try_recv(),Ok(DirectoryUpdate::Captured{result:Ok(files),..})if files.len()==1));
 }
 #[test]fn failure_after_publication_restarts_healthy_merge_and_revokes_old_capture(){
  let(mut m,rx,work)=start(&["a","b"]);let peers=drive(&mut m,work,&states(LoadState::Complete,Some(LoadState::Complete)));let old=latest(&rx);
  let(t,tx)=&peers["b"];tx.send(DirectoryUpdate::Error{ticket:*t,message:"source became unavailable".into()}).unwrap();let work=m.poll();
  assert_ne!(m.panels[&501].revision,old.revision);let _new_peers=drive(&mut m,work,&states(LoadState::Complete,None));let new=latest(&rx);assert_eq!(new.total,1);assert!(matches!(new.state,LoadState::Partial(_)));
  let(tx,crx)=mpsc::sync_channel(1);let out=m.command(D::Capture{ticket:tests::ticket(),revision:old.revision,request:99,one:Some(RowId(2)),reply:tx}).unwrap();assert!(out.is_empty());m.poll();assert!(matches!(crx.try_recv(),Ok(DirectoryUpdate::Captured{result:Err(_),..})));
  let refresh=m.command(D::Refresh{ticket:tests::ticket(),cancel:Cancel::default()}).unwrap();assert_eq!(refresh.iter().filter(|d|matches!(d,Dispatch::Command{command:Command::Search{..},..})).count(),2);
 }
 #[test]fn all_failed_is_explicit_failure_not_empty_complete(){let(mut m,rx,work)=start(&["a","b"]);let _peers=drive(&mut m,work,&states(LoadState::Failed("dirty-a".into()),Some(LoadState::Failed("denied-b".into()))));assert!(m.panels[&501].failed);assert!(rx.try_iter().any(|e|matches!(e,DirectoryUpdate::Error{message,..}if message.contains("dirty-a")&&message.contains("denied-b"))));}
 #[test]fn stale_error_and_parent_ticket_cannot_replace_current_query(){
  let(mut m,rx,work)=start(&["a"]);let peers=drive(&mut m,work,&states(LoadState::Complete,None));let v=latest(&rx);let(t,tx)=&peers["a"];let stale=Ticket{generation:t.generation+1,..*t};assert!(m.dispatch_failed("a",stale,"old dispatch".into()).is_empty());tx.send(DirectoryUpdate::Error{ticket:stale,message:"stale failure".into()}).unwrap();m.poll();assert!(m.panels[&501].ready);assert_eq!(m.panels[&501].revision,v.revision);
  let stale=Ticket{generation:2,..tests::ticket()};assert!(m.command(D::Options{ticket:stale,query_generation:10,options:options()}).is_err());assert!(m.command(D::Refresh{ticket:stale,cancel:Cancel::default()}).is_err());assert_eq!(m.panels[&501].revision,v.revision);
  m.panels[&501].cancel.cancel();m.poll();m.poll();assert!(m.panels[&501].failed);
 }
}

#[cfg(test)]mod capture_restart_delivery_tests{
 use super::*;
 #[test]fn inflight_capture_is_cancelled_once_not_rebound_to_replacement_selection(){
  let(mut m,_view_rx,children)=tests::run(0);let old=m.panels[&501].revision;let(tx,rx)=mpsc::sync_channel(1);
  tx.send(DirectoryUpdate::Captured{ticket:tests::ticket(),request:900,result:Err("owned full channel".into())}).unwrap();
  let work=m.command(D::Capture{ticket:tests::ticket(),revision:old,request:901,one:Some(RowId(2)),reply:tx}).unwrap();
  // Keep the actor's capture sender alive with no completion yet.
  let sender=work.into_iter().find_map(|d|if let Dispatch::Command{command:Command::Directory(D::Capture{ticket,request,reply,..}),..}=d{Some((ticket,request,reply))}else{None}).unwrap();
  drop(children);m.poll();assert_ne!(m.panels[&501].revision,old);assert!(m.panels[&501].capture.is_none());
  assert!(matches!(rx.try_recv(),Ok(DirectoryUpdate::Captured{request:900,..})));
  m.poll();m.poll();assert!(matches!(rx.try_recv(),Ok(DirectoryUpdate::Captured{request:901,result:Err(_),..})));
  assert!(sender.2.try_send(DirectoryUpdate::Captured{ticket:sender.0,request:sender.1,result:Ok(vec![])}).is_err(),"old completion receiver must be revoked");
  m.poll();assert!(rx.try_recv().is_err(),"no duplicate or success rebound to a new selection");
 }
 #[test]fn verified_capture_survives_remerge_with_full_reply_channel(){
  let(mut m,_view_rx,children)=tests::run(0);let old=m.panels[&501].revision;
  let(tx,rx)=mpsc::sync_channel(1);
  // Fill exactly the capture reply channel to force the real pending queue path.
  tx.send(DirectoryUpdate::Captured{ticket:tests::ticket(),request:998,result:Err("owned backpressure marker".into())}).unwrap();
  let work=m.command(D::Capture{ticket:tests::ticket(),revision:old,request:999,one:Some(RowId(2)),reply:tx}).unwrap();
  let expected=m.panels[&501].members[&2].entry.file.clone();
  for work in work{if let Dispatch::Command{source,command:Command::Directory(D::Capture{ticket,request,one,reply,..})}=work{
   assert_eq!(source,"b");assert_eq!(one,Some(RowId(1)));reply.send(DirectoryUpdate::Captured{ticket,request,result:Ok(vec![expected.clone()])}).unwrap();
  }else{panic!("capture must route to displayed source")}}
  // Real receiver disconnection triggers the same remerge as the old regression.
  drop(children);m.poll();assert_ne!(m.panels[&501].revision,old);
  assert!(matches!(rx.try_recv(),Ok(DirectoryUpdate::Captured{request:998,..})));
  m.poll();m.poll();assert!(matches!(rx.try_recv(),Ok(DirectoryUpdate::Captured{request:999,result:Ok(files),..})if files==vec![expected]));m.poll();assert!(rx.try_recv().is_err(),"capture completion must be exactly once");
 }
}

#[cfg(test)]mod building_partial_tests{
 use super::*;
 fn setup()->(Manager,Receiver<DirectoryUpdate>,BTreeMap<String,(Ticket,SyncSender<DirectoryUpdate>)>){
  let(tx,rx)=mpsc::sync_channel(32);let mut m=Manager::default();let work=m.start(Command::Search{ticket:tests::ticket(),path:Default::default(),expected:None,scope:Scope::Global,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply:tx},vec![("a".into(),tests::file("C:\\",1)),("b".into(),tests::file("D:\\",2))]).unwrap();let mut peers=BTreeMap::new();
  for dispatch in work{if let Dispatch::Command{source,command:Command::Search{ticket,reply,..}}=dispatch{peers.insert(source,(ticket,reply));}}
  (m,rx,peers)
 }
 fn emit(peers:&BTreeMap<String,(Ticket,SyncSender<DirectoryUpdate>)>,source:&str,state:LoadState){let(ticket,reply)=&peers[source];let mut view=tests::summary(*ticket,0);view.state=state;reply.try_send(DirectoryUpdate::View(view)).unwrap();}
 #[test]fn reported_loading_becomes_partial_not_omitted_and_real_result_rejoins(){
  let(mut m,rx,mut peers)=setup();emit(&peers,"a",LoadState::Empty);emit(&peers,"b",LoadState::Loading);assert!(m.poll().is_empty());
  m.panels.get_mut(&501).unwrap().deadline=Instant::now()-Duration::from_millis(1);assert!(m.poll().is_empty());m.poll();
  let p=&m.panels[&501];assert!(p.ready);assert!(p.omitted.is_empty());assert!(p.children.iter().find(|c|c.source=="b").unwrap().deferred_loading);
  assert!(rx.try_iter().any(|e|matches!(e,DirectoryUpdate::View(v)if matches!(&v.state,LoadState::Partial(reason)if reason.contains("尚未提供查询结果")))));
  emit(&peers,"b",LoadState::Complete);let work=m.poll();let mut restarted=0;
  for dispatch in work{if let Dispatch::Command{source,command:Command::Search{ticket,reply,..}}=dispatch{restarted+=1;reply.try_send(DirectoryUpdate::View(tests::summary(ticket,0))).unwrap();peers.insert(source,(ticket,reply));}}
  assert_eq!(restarted,2,"real source terminal automatically restarts coverage without manual Search");m.poll();m.poll();assert!(m.panels[&501].omitted.is_empty());assert!(rx.try_iter().any(|e|matches!(e,DirectoryUpdate::View(v)if matches!(v.state,LoadState::Empty))));
 }
 #[test]fn silent_source_still_times_out_and_cancel_closes_deferred_children(){
  let(mut m,_rx,peers)=setup();emit(&peers,"a",LoadState::Empty);m.poll();m.panels.get_mut(&501).unwrap().deadline=Instant::now()-Duration::from_millis(1);m.poll();assert!(m.panels[&501].omitted.contains_key("b"));
  let(mut m,_rx,peers)=setup();emit(&peers,"a",LoadState::Empty);emit(&peers,"b",LoadState::Loading);m.poll();m.panels.get_mut(&501).unwrap().deadline=Instant::now()-Duration::from_millis(1);m.poll();
  let work=m.close_all();assert_eq!(work.len(),2);assert!(m.panels.is_empty());
 }
 #[test]fn failed_after_loading_is_not_reclassified_as_still_building(){let(mut m,_rx,peers)=setup();emit(&peers,"a",LoadState::Empty);emit(&peers,"b",LoadState::Loading);m.poll();emit(&peers,"b",LoadState::Failed("owned fixture failure".into()));m.poll();assert!(m.panels[&501].omitted.contains_key("b"));}
 fn defer_loading(m:&mut Manager,peers:&BTreeMap<String,(Ticket,SyncSender<DirectoryUpdate>)>){emit(peers,"a",LoadState::Empty);emit(peers,"b",LoadState::Loading);m.poll();m.panels.get_mut(&501).unwrap().deadline=Instant::now()-Duration::from_millis(1);m.poll();m.poll();assert!(m.panels[&501].ready);}
 #[test]fn repeated_loading_keeps_one_subscription_without_restart_storm(){
  let(mut m,rx,peers)=setup();defer_loading(&mut m,&peers);let revision=m.panels[&501].revision;let wires=m.panels[&501].children.iter().map(|c|c.ticket).collect::<Vec<_>>();rx.try_iter().for_each(drop);
  for sequence in 0..128{let(ticket,reply)=&peers["b"];let mut view=tests::summary(*ticket,0);view.revision=100+sequence;view.state=LoadState::Loading;reply.try_send(DirectoryUpdate::View(view)).unwrap();assert!(m.poll().is_empty());}
  let panel=&m.panels[&501];assert_eq!(panel.revision,revision);assert_eq!(panel.children.len(),2);assert_eq!(panel.children.iter().map(|c|c.ticket).collect::<Vec<_>>(),wires);assert!(panel.ready&&!panel.restart_requested&&panel.omitted.is_empty());assert!(panel.children.iter().find(|c|c.source=="b").unwrap().deferred_loading);assert!(rx.try_recv().is_err(),"repeat Loading must not republish or resubmit the query");
 }
 #[test]fn options_replace_deferred_query_and_old_child_terminal_cannot_revive_it(){
  let(mut m,rx,old)=setup();defer_loading(&mut m,&old);rx.try_iter().for_each(drop);let previous_revision=m.panels[&501].revision;
  let work=m.command(D::Options{ticket:tests::ticket(),query_generation:2,options:ViewOptions::default()}).unwrap();let mut peers=BTreeMap::new();let mut closes=0;
  for dispatch in work{match dispatch{Dispatch::Command{source,command:Command::Search{ticket,reply,..}}=>{assert_ne!(ticket,old[&source].0);peers.insert(source,(ticket,reply));},Dispatch::Command{command:Command::Directory(D::Close(_)),..}=>closes+=1,_=>{}}}
  assert_eq!(closes,2);assert_eq!(peers.len(),2);assert_ne!(m.panels[&501].revision,previous_revision);assert_eq!(m.panels[&501].query_generation,2);
  // Even if a retired payload is injected into the current receiver, its old
  // child ticket must be ignored, not restart or finish the replacement query.
  peers["b"].1.try_send(DirectoryUpdate::View(tests::summary(old["b"].0,0))).unwrap();assert!(m.poll().is_empty());assert!(m.panels[&501].children.iter().find(|c|c.source=="b").unwrap().view.is_none());
  assert!(old["b"].1.try_send(DirectoryUpdate::View(tests::summary(old["b"].0,0))).is_err());
  emit(&peers,"a",LoadState::Empty);emit(&peers,"b",LoadState::Empty);m.poll();m.poll();assert!(rx.try_iter().any(|e|matches!(e,DirectoryUpdate::View(v) if v.query_generation==2&&matches!(v.state,LoadState::Empty))));
  let old_parent=Ticket{generation:0,..tests::ticket()};assert!(m.command(D::Options{ticket:old_parent,query_generation:99,options:ViewOptions::default()}).is_err());assert_eq!(m.panels[&501].query_generation,2);
 }
 #[test]fn explicit_close_of_deferred_query_disconnects_late_terminals(){
  let(mut m,rx,peers)=setup();defer_loading(&mut m,&peers);rx.try_iter().for_each(drop);let work=m.command(D::Close(501)).unwrap();assert_eq!(work.len(),2);assert!(!m.contains(501));
  for(_, (ticket,reply))in peers{assert!(reply.try_send(DirectoryUpdate::View(tests::summary(ticket,0))).is_err());}assert!(m.poll().is_empty());assert!(!m.contains(501));assert!(rx.try_recv().is_err());
 }

}

#[cfg(test)]mod external_resume_tests{
 use super::*;
 #[test]fn explicit_operation_refresh_rejoins_cancelled_child_once(){
  let(mut m,_,_)=tests::run(0);let p=m.panels.get_mut(&501).unwrap();let _=p.exclude_source("a","Cancelled".into());assert!(p.omitted.contains_key("a"));
  m.external_invalidated();let work=m.poll();assert_eq!(work.iter().filter(|d|matches!(d,Dispatch::Command{command:Command::Search{..},..})).count(),2);assert!(!m.panels[&501].omitted.contains_key("a"));assert!(!m.panels[&501].external_refresh);
 }
 #[test]fn operation_refresh_does_not_retry_real_failure_or_closed_query(){
  let(mut m,_,_)=tests::run(0);let _=m.panels.get_mut(&501).unwrap().exclude_source("a","real disk failure".into());m.external_invalidated();let work=m.poll();assert_eq!(work.iter().filter(|d|matches!(d,Dispatch::Command{command:Command::Search{..},..})).count(),1);assert_eq!(m.panels[&501].omitted["a"],"real disk failure");
  let _=m.close_all();m.external_invalidated();assert!(m.poll().is_empty());
 }
}

#[cfg(test)]mod real_pause_resume_tests{
 use super::*;
 #[test]fn explicit_terminal_waits_for_real_pause_release_and_refreshes_once(){
  let(mut m,_rx,_children)=tests::run(0);let parent=std::path::PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root"));let root=parent.join(format!("pause-global-{}-{}",std::process::id(),VIEWS.fetch_add(1,Ordering::Relaxed)));
  let original=m.panels[&501].sources.clone();for (_,source) in &mut m.panels.get_mut(&501).unwrap().sources{source.path=root.clone();}
  // This interlock is metadata-only; no native file or Windows verb is invoked.
  let guard=file_reads().pause(&[root],&Cancel::default()).unwrap();m.external_invalidated();assert!(m.poll().is_empty());assert!(m.panels[&501].external_refresh);
  drop(guard);
  // Restore distinct fake roots required by the global overlap admission test.
  m.panels.get_mut(&501).unwrap().sources=original;
  let work=m.poll();assert_eq!(work.iter().filter(|d|matches!(d,Dispatch::Command{command:Command::Search{..},..})).count(),2);assert!(!m.panels[&501].external_refresh);
 }
}
