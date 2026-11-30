//! Default-off paired display path. No selection or operation authority is derived here.
use super::*;
use crate::compact_durable_publisher::generation_grant::{Availability,DisplayAdmission,GrantResultFence};
use crate::compact_generation_projection::ProjectionBudgets;
use crate::compact_durable_publisher::{Member,ResolvedMembers};
use filesmate_compact_index_slice::sorted_query::{Selector,ResolveBudget};
#[derive(Clone)]
pub(super) struct OutputFence{
 ticket:Ticket,revision:u64,query_generation:u64,selection_revision:u64,
 token:QueryToken,request:QueryRequest,read_request:QueryRequest,page_coordinates:Option<(usize,usize,usize)>,page_ids:Vec<i64>,page_total:usize,grant:GrantResultFence,diagnostic:Option<super::hot_diagnostics::ReadMark>,
}
pub(super) struct DisplayResult{pub page:CandidatePage,token:QueryToken,read_request:QueryRequest,ordinals:Option<(usize,usize)>,grant:GrantResultFence,diagnostic:Option<super::hot_diagnostics::ReadMark>}
impl DisplayResult{
 pub(super) fn fence(self,p:&SearchPanel)->OutputFence{self.make_fence(p,None)}
 pub(super) fn fence_for_page(self,p:&SearchPanel,event_start:usize)->OutputFence{
  let coordinates=self.ordinals.map(|(start,end)|(event_start,start,end));self.make_fence(p,coordinates)
 }
 fn make_fence(mut self,p:&SearchPanel,page_coordinates:Option<(usize,usize,usize)>)->OutputFence{if let Some(d)=self.diagnostic.as_mut(){d.bind(p,page_coordinates.map(|c|c.0));}let page_ids=if page_coordinates.is_some(){self.page.ids}else{Vec::new()};OutputFence{ticket:p.ticket,revision:p.revision,query_generation:p.query_generation,selection_revision:p.selection.revision,token:self.token,request:p.request.clone(),read_request:self.read_request,page_coordinates,page_ids,page_total:self.page.total,grant:self.grant,diagnostic:self.diagnostic}}
}
impl OutputFence{
 pub(super) fn diagnostic(&self)->Option<super::hot_diagnostics::ReadMark>{self.diagnostic}
 pub(super) fn record(&self,kind:super::hot_diagnostics::Kind){if let Some(d)=self.diagnostic{d.emit(kind)}}
 pub(super) fn rejected(&self,why:&QueryFailure,kind:super::hot_diagnostics::Kind){if let Some(mut d)=self.diagnostic{d.reason(match why{QueryFailure::Paused=>super::hot_diagnostics::Reason::Paused,QueryFailure::Failure(_)=>super::hot_diagnostics::Reason::Failure});d.emit(kind)}}
 pub(super) fn validate_page_event(&self,event:&DirectoryUpdate)->Result<(),QueryFailure>{
  let Some((event_start,start,end))=self.page_coordinates else{return Err(QueryFailure::Failure("Page lacks exact ordinal fence".into()))};
  let expected_end=self.request.offset.checked_add(MAX_PAGE).ok_or_else(||QueryFailure::Failure("Display Page window overflow".into()))?.min(self.page_total);
  let expected_start=self.request.offset.checked_add(event_start).ok_or_else(||QueryFailure::Failure("Display Page start overflow".into()))?.min(expected_end);
  if event_start>=MAX_PAGE||start!=expected_start||end!=expected_end||self.read_request.offset!=start||self.read_request.limit!=end.saturating_sub(start).max(1){return Err(QueryFailure::Failure("Display ordinal range no longer matches Page window".into()))}
  match event{DirectoryUpdate::Page{ticket,revision,query_generation,start:actual,rows}if *ticket==self.ticket&&*revision==self.revision&&*query_generation==self.query_generation&&*actual==event_start&&rows.len()<=end.saturating_sub(start)&&rows.len()<=self.page_ids.len()&&rows.iter().zip(&self.page_ids).all(|(row,id)|row.id.0==*id)=>Ok(()),_=>Err(QueryFailure::Failure("Display Page coordinates changed before delivery".into()))}
 }
}

fn failure(e:PushedQueryFailure)->QueryFailure{match e{PushedQueryFailure::Cancelled=>QueryFailure::Paused,PushedQueryFailure::Failure(s)=>QueryFailure::Failure(s)}}
impl Actor{
 // Typed absence is the ONLY SQL fallback. All authority/terminal/cancel errors propagate.
 pub(super) fn try_display_read(&mut self,request:&QueryRequest,panel:Cancel,expected:Option<&QueryToken>,ordinals:Option<(usize,usize,usize)>)->Result<Option<DisplayResult>,QueryFailure>{self.try_display_read_for(request,panel,expected,ordinals,super::hot_diagnostics::Context::default())}
 pub(super) fn try_display_read_for(&mut self,request:&QueryRequest,panel:Cancel,expected:Option<&QueryToken>,ordinals:Option<(usize,usize,usize)>,context:super::hot_diagnostics::Context)->Result<Option<DisplayResult>,QueryFailure>{
  let mut diagnostic=super::hot_diagnostics::begin(context,request,if ordinals.is_some(){super::hot_diagnostics::ResultKind::Ordinals}else{super::hot_diagnostics::ResultKind::Total});
  if let Some(d)=diagnostic.as_mut(){if let Some(t)=expected{d.token(t)}d.range(ordinals.map(|(a,b,_)|(a,b)));}
  let mut reason=super::hot_diagnostics::Reason::None;
  let mut result=self.try_display_read_inner(request,panel,expected,ordinals,&mut reason);
  if let Some(d)=diagnostic.as_mut(){d.reason(reason);match &mut result{
   Ok(Some(display))=>{d.token(&display.token);d.emit(super::hot_diagnostics::Kind::ComputedHot);display.diagnostic=Some(*d);},
   Ok(None)=>d.emit(super::hot_diagnostics::Kind::Unavailable),Err(e)=>{d.reason(match e{QueryFailure::Paused=>super::hot_diagnostics::Reason::Paused,QueryFailure::Failure(_)=>super::hot_diagnostics::Reason::Failure});d.emit(super::hot_diagnostics::Kind::Rejected)},
  }}result
 }
 fn try_display_read_inner(&mut self,request:&QueryRequest,panel:Cancel,expected:Option<&QueryToken>,ordinals:Option<(usize,usize,usize)>,reason:&mut super::hot_diagnostics::Reason)->Result<Option<DisplayResult>,QueryFailure>{
  if let LoadState::Failed(message)=&self.state{return Err(QueryFailure::Failure(message.clone()))}
  if self.stopped{return Err(QueryFailure::Failure(match &self.state{LoadState::Failed(s)=>s.clone(),_=>"Compact owner stopped".into()}))}
  if !matches!(self.state,LoadState::Complete|LoadState::Empty){*reason=super::hot_diagnostics::Reason::NonComplete;return Ok(None)}
  let cap=self.session.capability().ok_or(QueryFailure::Paused)?;let identity=cap.identity_stamp();let state=self.state.clone();
  let (result,closed)=self.session.with_source(&cap,|s,cancel|{
   let a=DisplayAdmission::new(identity,cancel.clone(),s.cache_guard.cancel.clone(),panel,&state);
   let result=(||->Result<Option<DisplayResult>,PushedQueryFailure>{
    let token=match expected{Some(t)=>t.clone(),None=>match s.publisher.session_token()?{Some(t)=>t,None=>{*reason=super::hot_diagnostics::Reason::NoToken;return Ok(None)}}};
    let published=match s.publisher.grant_published_token(&a,&token)?{Availability::Ready(t)=>t,Availability::NotReady=>{*reason=super::hot_diagnostics::Reason::NotReady;return Ok(None)},Availability::Unsupported=>{*reason=super::hot_diagnostics::Reason::Unsupported;return Ok(None)},Availability::BudgetDeclined=>{*reason=super::hot_diagnostics::Reason::Budget;return Ok(None)}};
    match s.publisher.try_prepare_display_grant(&a,ProjectionBudgets::default())?{Availability::Ready(())=>{},Availability::NotReady=>{*reason=super::hot_diagnostics::Reason::NotReady;return Ok(None)},Availability::Unsupported=>{*reason=super::hot_diagnostics::Reason::Unsupported;return Ok(None)},Availability::BudgetDeclined=>{*reason=super::hot_diagnostics::Reason::Budget;return Ok(None)}}
    let result=match ordinals{Some((start,end,max))=>s.publisher.read_grant_ordinals(&a,&published,request,start,end,ResolveBudget{max_entries:max,max_bytes:MAX_FRAME_BYTES-4096}),None=>s.publisher.read_grant_page(&a,&published,request)}?;
    let page=match result{Availability::Ready(page)=>page,Availability::NotReady=>{*reason=super::hot_diagnostics::Reason::NotReady;return Ok(None)},Availability::Unsupported=>{*reason=super::hot_diagnostics::Reason::Unsupported;return Ok(None)},Availability::BudgetDeclined=>{*reason=super::hot_diagnostics::Reason::Budget;return Ok(None)}};
    let mut read_request=request.clone();
    if let Some((start,end,_))=ordinals{read_request.offset=start;read_request.limit=end.saturating_sub(start).max(1);}
    let grant=s.publisher.grant_result_fence(&a,&published,&read_request)?;
    Ok(Some(DisplayResult{page,token,read_request,ordinals:ordinals.map(|(start,end,_)|(start,end)),grant,diagnostic:None}))
   })();Ok((result,s.publisher.closed()))
  }).map_err(|_|QueryFailure::Paused)?;
  if closed{let message=match &result{Err(PushedQueryFailure::Failure(s))=>s.clone(),_=>"Compact display owner stopped".into()};self.stopped=true;self.fail(message);self.session.request_release();}
  result.map_err(failure)
 }
 pub(super) fn resolve_display_page(&mut self,p:&SearchPanel,start:usize,end:usize)->Result<(ResolvedMembers,Option<DisplayResult>),QueryFailure>{
  let token=p.token.as_ref().ok_or_else(||QueryFailure::Failure("No sealed query publication".into()))?;
  if let Some(display)=self.try_display_read_for(&p.request,p.cancel.clone(),Some(token),Some((start,end,MAX_PAGE)),super::hot_diagnostics::Context::panel(p))?{
   let entries=display.page.ids.iter().copied().zip(display.page.entries.iter().cloned()).enumerate().map(|(i,(id,entry))|Member{ordinal:start+i,id:RowId(id),entry}).collect();
   return Ok((ResolvedMembers{total:display.page.total,entries},Some(display)))
  }
  super::hot_diagnostics::decision(p,&p.request,Some(token),Some((start,end)),super::hot_diagnostics::Kind::SqlOrdinals);
  self.resolve_members(p,Selector::Ordinals{start,end},MAX_PAGE,false).map(|r|(r,None))
 }
 pub(super) fn check_display_output(&mut self,p:&SearchPanel,f:&OutputFence)->Result<(),QueryFailure>{
  if let LoadState::Failed(message)=&self.state{return Err(QueryFailure::Failure(message.clone()))}
  if self.stopped{return Err(QueryFailure::Failure(match &self.state{LoadState::Failed(s)=>s.clone(),_=>"Compact display owner stopped".into()}))}
  if p.ticket!=f.ticket||p.revision!=f.revision||p.query_generation!=f.query_generation||p.selection.revision!=f.selection_revision||p.token.as_ref()!=Some(&f.token)||!p.request.same_total_request(&f.request)||p.request.offset!=f.request.offset||p.request.limit!=f.request.limit{return Err(QueryFailure::Failure("Stale compact display result".into()))}
  if p.cancel.is_cancelled()||!matches!(self.state,LoadState::Complete|LoadState::Empty){return Err(QueryFailure::Paused)}
  let cap=self.session.capability().ok_or(QueryFailure::Paused)?;let identity=cap.identity_stamp();let state=self.state.clone();
  let(result,closed)=self.session.with_source(&cap,|s,cancel|{let a=DisplayAdmission::new(identity,cancel.clone(),s.cache_guard.cancel.clone(),p.cancel.clone(),&state);let result=s.publisher.validate_grant_result(&a,&f.token,&f.read_request,&f.grant);Ok((result,s.publisher.closed()))}).map_err(|_|QueryFailure::Paused)?;
  if closed{let message=match &result{Err(PushedQueryFailure::Failure(s))=>s.clone(),_=>"Compact display owner stopped".into()};self.stopped=true;self.fail(message);self.session.request_release();}
  result.map_err(failure)
 }
 pub(super) fn check_queued_display(&mut self,f:&OutputFence)->Result<(),QueryFailure>{
  let Some(p)=self.panels.remove(&f.ticket.session)else{return Err(QueryFailure::Failure("Compact display panel no longer exists".into()))};
  let result=self.check_display_output(&p,f);self.panels.insert(p.ticket.session,p);result
 }
}
