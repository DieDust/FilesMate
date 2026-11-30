//! Validated snapshot-summary reuse, not a fresh DB read or source capability.
use super::*;
pub(super) struct TotalBinding{
 pub token:QueryToken,request:QueryRequest,pub total:usize,selection_revision:u64,
 #[cfg(test)] pub hits:Arc<std::sync::atomic::AtomicUsize>,
}
impl TotalBinding{
 pub fn new(token:QueryToken,request:QueryRequest,total:usize,selection_revision:u64,_old:Option<&Self>)->Self{
  Self{token,request,total,selection_revision,#[cfg(test)] hits:_old.map(|b|b.hits.clone()).unwrap_or_default()}
 }
 pub fn matches(&self,token:&Option<QueryToken>,request:&QueryRequest,p:&SearchPanel,a:&Actor)->bool{
  matches!(a.state,LoadState::Complete|LoadState::Empty)&&!a.stopped&&!a.session.release_requested()
   &&p.pending_error.is_none()&&self.selection_revision!=p.selection.revision
   &&token.as_ref()==Some(&self.token)&&self.request.same_total_request(request)
 }
}
impl Actor{
 pub(super) fn admit_total_with_cancel(&mut self,token:&QueryToken,panel:Cancel)->Result<(),QueryFailure>{
  #[cfg(test)] let _phase_timing=crate::compact_runtime_router::diagnostics::scan_timing::span(10);
  if self.stopped{return Err(QueryFailure::Failure("Compact owner stopped".into()))}
  let cap=self.session.capability().ok_or(QueryFailure::Paused)?;
  let(result,closed)=self.session.with_source(&cap,|s,cancel|{
   if cancel.is_cancelled()||panel.is_cancelled()||s.cache_guard.cancel.is_cancelled(){return Ok((Err(QueryFailure::Paused),s.publisher.closed()))}
   let result=s.publisher.admit_cached_total(token).map_err(|e|match e{PushedQueryFailure::Cancelled=>QueryFailure::Paused,PushedQueryFailure::Failure(e)=>QueryFailure::Failure(e)});
   let result=match result{Ok(()) if cancel.is_cancelled()||panel.is_cancelled()||s.cache_guard.cancel.is_cancelled()=>Err(QueryFailure::Paused),other=>other};
   Ok((result,s.publisher.closed()))
  }).map_err(|_|QueryFailure::Paused)?;
  if closed{let message=match &result{Err(QueryFailure::Failure(m))=>m.clone(),_=>"Compact cached-total owner stopped".into()};self.stopped=true;self.fail(message);self.session.request_release();}
  result
 }
}

#[cfg(test)] thread_local!{pub(super) static FULL_QUERIES:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};}

#[cfg(test)] thread_local!{
 pub(super) static RECONCILES:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};
 pub(super) static FAIL_RECONCILE:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
 pub(super) static AFTER_RECONCILE:std::cell::RefCell<Option<Box<dyn FnOnce()>>>=const{std::cell::RefCell::new(None)};
}
#[cfg(test)] pub(super) fn after_reconcile(result:Result<(),QueryFailure>)->Result<(),QueryFailure>{
 RECONCILES.with(|n|n.set(n.get()+1));
 let hook=AFTER_RECONCILE.with(|h|h.borrow_mut().take());
 let inject_failure=FAIL_RECONCILE.with(|f|f.replace(false));
 if hook.is_some()||inject_failure{assert!(result.is_ok(),"injection requires successful real reconciliation");}
 if let Some(hook)=hook{hook()}
 if inject_failure{return Err(QueryFailure::Failure("Injected post-reconcile failure".into()))}
 result
}
