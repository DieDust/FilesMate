//! Explicit, default-off process-global installation and one-way desktop shutdown.
//! The ordinary main constructor is unchanged. Call install INSTEAD of State::new,
//! before any Shared preferences entity exists; never after creating a legacy writer.
use fm_application::{compact_desktop_owner::{self as owner,Handle,PreferencePort,Status,Pending},compact_runtime::Config};
use fm_contracts::ThemeSnapshot;
use fm_settings::{Store,Loaded,SessionRepository};
use gpui::{App,AppContext,Entity,Global};
use crate::shared_preferences::{self,Shared};
#[path="compact_create_default.rs"] mod create_default;

pub(crate) struct InstallRejected{pub error:String,pub store:Store,pub loaded:Loaded}
struct Installation{loaded:Loaded,sessions:SessionRepository,theme:Entity<ThemeSnapshot>,port:PreferencePort,create_default:Option<create_default::CreateDefault>}
struct DesktopOwner{
    handle:Handle,installation:Option<Installation>,installed:bool,
    pane_sealed:bool,closing:bool,close_ack:Option<Pending<()>>,drain_ack:Option<Pending<()>>,drain_sent:bool,
    error:Option<ExitFailure>,exit_deadline:Option<std::time::Instant>,admitted_deadline:Option<std::time::Instant>,
}
impl Global for DesktopOwner{}
impl Drop for DesktopOwner{fn drop(&mut self){if !matches!(self.handle.status(),Status::Drained(_)){self.handle.emergency_cancel();}}}
fn admission(existing_owner:bool,existing_settings:bool)->Result<(),String>{
    if existing_owner||existing_settings{Err("settings owner already installed; cannot replace the live owner".into())}else{Ok(())}
}
/// Pre-transfer refusal returns the original Store/Loaded. Native failures after
/// spawning are terminal in status; they cannot be silently retried as legacy.
/// This does no native initialization on the UI thread. The worker does it once.
pub(crate) fn install(cx:&mut App,store:Store,loaded:Loaded,theme:Entity<ThemeSnapshot>,config:Option<Config>)->Result<u64,InstallRejected>{
    install_with_create_default(cx,store,loaded,theme,config,false)
}
/// fresh_create is supplied only by the explicit Create branch after fresh-profile admission.
pub(crate) fn install_with_create_default(cx:&mut App,store:Store,loaded:Loaded,theme:Entity<ThemeSnapshot>,config:Option<Config>,fresh_create:bool)->Result<u64,InstallRejected>{
    if let Err(error)=admission(cx.try_global::<DesktopOwner>().is_some(),cx.try_global::<Shared>().is_some()){
        return Err(InstallRejected{error,store,loaded})
    }
    if let Err(e)=owner::validate_config(&config){return Err(InstallRejected{error:e.to_string(),store,loaded})}
    let create_default=match create_default::CreateDefault::new(fresh_create && store.fresh_initialization(),&loaded){Ok(v)=>v,Err(error)=>return Err(InstallRejected{error,store,loaded})};
    let sessions=store.sessions();
    let(handle,port)=match owner::start(store,config){Ok(v)=>v,Err(e)=>return Err(InstallRejected{error:e.error.to_string(),store:e.store,loaded})};
    let id=handle.instance_id();
    cx.set_global(DesktopOwner{handle,installation:Some(Installation{loaded,sessions,theme,port,create_default}),installed:false,
        pane_sealed:false,closing:false,close_ack:None,drain_ack:None,drain_sent:false,error:None,exit_deadline:None,admitted_deadline:None});
    Ok(id)
}
/// Each window clones only this inert handle. No Store or raw ACK receiver escapes.
pub(crate) fn handle(cx:&App)->Option<Handle>{cx.try_global::<DesktopOwner>().filter(|g|g.installed&&!g.pane_sealed&&!g.closing&&g.error.is_none()).map(|g|g.handle.clone())}
pub(crate) fn status(cx:&App)->Option<Status>{cx.try_global::<DesktopOwner>().map(|g|g.handle.status())}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) enum ExitFailure{Owner(owner::Error),Desktop(String),StartingCancelled,MissingDeadline,BoundaryDeadline,Boundary(String)}
impl std::fmt::Display for ExitFailure{fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{write!(f,"{self:?}")}}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) enum ExitStatus{Starting,Ready,Closing,Clean,Draining,Drained,Failed(ExitFailure)}
fn exit_phase(installed:bool,closing:bool,error:Option<&ExitFailure>,status:Status)->ExitStatus{
 if let Some(error)=error{return ExitStatus::Failed(error.clone())}
 match status{Status::Failed(e)=>ExitStatus::Failed(ExitFailure::Owner(e)),Status::Drained(_)=>ExitStatus::Drained,
 Status::Clean=>ExitStatus::Clean,Status::Draining=>ExitStatus::Draining,Status::Closing=>ExitStatus::Closing,
 _ if closing=>ExitStatus::Closing,_ if !installed=>ExitStatus::Starting,_=>ExitStatus::Ready}
}
/// Presence includes Starting/Failed after the Store has transferred. Never use
/// absence of Shared/Ready as authority to construct a fallback settings owner.
pub(crate) fn is_present(cx:&App)->bool{cx.try_global::<DesktopOwner>().is_some()}
pub(crate) fn is_installed(cx:&App)->bool{cx.try_global::<DesktopOwner>().is_some_and(|g|g.installed)}
pub(crate) fn starting(cx:&App)->bool{matches!(exit_status(cx),Some(ExitStatus::Starting))}
pub(crate) fn exit_status(cx:&App)->Option<ExitStatus>{cx.try_global::<DesktopOwner>().map(|g|exit_phase(g.installed,g.closing||g.pane_sealed,g.error.as_ref(),g.handle.status()))}
pub(crate) fn shutdown_deadline(cx:&App)->Option<std::time::Instant>{cx.try_global::<DesktopOwner>().and_then(|g|g.exit_deadline)}
pub(crate) fn arm_shutdown_deadline(cx:&mut App,deadline:std::time::Instant)->Result<(),String>{
 let g=cx.try_global::<DesktopOwner>().ok_or("no compact settings owner")?;
 let deadline=g.exit_deadline.map_or(deadline,|old|old.min(deadline));cx.global_mut::<DesktopOwner>().exit_deadline=Some(deadline);Ok(())
}
pub(crate) fn failure(cx:&App)->Option<String>{cx.try_global::<DesktopOwner>().and_then(|g|g.error.as_ref().map(ToString::to_string))}
pub(crate) fn reject_exit(cx:&mut App,error:ExitFailure){fail_as(cx,error)}
fn fail_as(cx:&mut App,error:ExitFailure){
 let g=cx.global_mut::<DesktopOwner>();if g.error.is_some(){return}g.error=Some(error.clone());g.handle.emergency_cancel();
 if let Some(shared)=cx.try_global::<Shared>().map(|s|s.0.clone()){shared.update(cx,|s,cx|{s.notice=error.to_string();cx.notify();});}
}

fn fail(cx:&mut App,error:String){fail_as(cx,ExitFailure::Desktop(error));}
/// Called by the existing desktop lifecycle tick, independently of input. Full
/// preference UI ACKs never stall the worker's controls or global read interlock.
pub(crate) fn poll(cx:&mut App){
    // Continue completion delivery/retirement even after the window vanished or
    // the supervisor failed. No UI-owned receiver is allowed to drop its Pane.
    crate::pane_dispatch::poll(cx);
    let Some(g)=cx.try_global::<DesktopOwner>()else{return};
    if g.error.is_some(){return}
    let handle=g.handle.clone();
    if let Status::Failed(e)=handle.status(){fail_as(cx,ExitFailure::Owner(e));return}
    if !g.installed && matches!(handle.status(),Status::Ready){
        if cx.try_global::<Shared>().is_some(){fail(cx,"another settings owner was installed during compact startup".into());return}
        let tx=match handle.preferences(){Ok(Some(tx))=>tx,Ok(None)=>return,Err(e)=>{fail(cx,e.to_string());return}};
        let bootstrap={let installation=cx.global_mut::<DesktopOwner>().installation.as_mut().expect("one pending installation");
            match installation.create_default.as_mut(){Some(p)=>p.poll(&tx,&installation.port,&mut installation.loaded),None=>Ok(true)}};
        match bootstrap{Ok(false)=>return,Err(error)=>{fail(cx,error);return},Ok(true)=>{}}
        let installation=cx.global_mut::<DesktopOwner>().installation.take().expect("one pending installation");
        let state=cx.new(|_|shared_preferences::State::from_compact(installation.sessions,installation.loaded,installation.theme,tx,installation.port));
        cx.set_global(Shared(state));cx.global_mut::<DesktopOwner>().installed=true;
    }
    let (installed,closing)={let g=cx.global::<DesktopOwner>();(g.installed,g.closing)};
    if !installed{return}
    let prefs=shared_preferences::entity(cx);
    prefs.update(cx,|s,cx|s.poll(cx));
    if !closing && cx.global::<DesktopOwner>().pane_sealed {
        if let Some(deadline)=cx.global::<DesktopOwner>().exit_deadline {let _=try_begin_shutdown(cx,deadline);}
        return;
    }
    if !closing{return}
    let tighten={let g=cx.global::<DesktopOwner>();g.exit_deadline.filter(|deadline|g.admitted_deadline.is_none_or(|old|*deadline<old))};
    if let Some(deadline)=tighten{match try_begin_shutdown(cx,deadline){Ok(_)=>{},Err(_)=>return}}
    let ack_result={let g=cx.global_mut::<DesktopOwner>();match g.close_ack.as_mut(){Some(p)=>p.poll(),None=>Ok(Some(()))}};
    match ack_result{Ok(Some(()))=>cx.global_mut::<DesktopOwner>().close_ack=None,Ok(None)=>{},Err(e)=>{fail(cx,e.to_string());return}}
    if matches!(handle.status(),Status::Clean)&&!cx.global::<DesktopOwner>().drain_sent{
        let final_saved=prefs.update(cx,|s,cx|s.poll_compact_shutdown(cx));
        match final_saved{Ok(false)=>return,Err(e)=>{fail(cx,e);return},Ok(true)=>{}}
        if let Err(e)=prefs.update(cx,|s,_|s.seal_compact_preferences()){fail(cx,e);return}
        match handle.begin_drain(){
            Ok(p)=>{let g=cx.global_mut::<DesktopOwner>();g.drain_ack=Some(p);g.drain_sent=true;},
            Err(owner::Error::Full)=>return,Err(e)=>{fail(cx,e.to_string());return},
        }
    }
    let result={let g=cx.global_mut::<DesktopOwner>();match g.drain_ack.as_mut(){Some(p)=>p.poll(),None=>Ok(Some(()))}};
    match result{Ok(Some(()))=>cx.global_mut::<DesktopOwner>().drain_ack=None,Ok(None)=>{},Err(e)=>fail(cx,e.to_string())}
}
/// Invoke only after existing desktop operation/capture shutdown has reached its
/// own boundary. This is not wired to default request_exit or native handle ACKs.
/// Accepted intent is NOT Clean. Poll status until Drained, or report failure.
/// Caller supplies the absolute cooperative cutoff: no product timeout is invented.
/// ShutdownDeadline.native_closed distinguishes completed native Clean from waiting
/// preferences; timeout does not undo Clean and cannot interrupt a blocked native call.
pub(crate) fn begin_shutdown(cx:&mut App,deadline:std::time::Instant)->Result<(),String>{
 if try_begin_shutdown(cx,deadline)?{Ok(())}else{Err("compact shutdown pending: panes are sealed; native close control may not yet be admitted".into())}
}
/// False means pane retirement or native close admission is still pending.
/// Pane sealing is already one-way; retry with the same absolute deadline, never
/// restore Ready. This is not evidence that native close was accepted or completed.
pub(crate) fn try_begin_shutdown(cx:&mut App,deadline:std::time::Instant)->Result<bool,String>{
 arm_shutdown_deadline(cx,deadline)?;
 let g=cx.global::<DesktopOwner>();let deadline=g.exit_deadline.unwrap();
 if let Some(e)=&g.error{return Err(e.to_string())}
 if matches!(g.handle.status(),Status::Drained(_)){return Ok(true)}
 if !g.installed{fail_as(cx,ExitFailure::StartingCancelled);return Err("startup cancelled; native release is not confirmed".into())}
 let handle=g.handle.clone();let already_closing=g.closing;
 if !already_closing {
  cx.global_mut::<DesktopOwner>().pane_sealed=true;
  let errors=crate::pane_dispatch::begin_close_all(cx);
  if !crate::pane_dispatch::is_empty(cx) {
   if std::time::Instant::now()>=deadline {fail_as(cx,ExitFailure::BoundaryDeadline);return Err("pane completion retirement deadline; native close not confirmed".into())}
   if !errors.is_empty() {return Err(format!("pane retirement pending: {errors:?}"))}
   return Ok(false);
  }
 }
 let pending=match handle.begin_close_until(deadline){Ok(p)=>p,Err(owner::Error::Full)=>return Ok(false),Err(e)=>{let message=e.to_string();fail_as(cx,ExitFailure::Owner(e));return Err(message)}};
 {let g=cx.global_mut::<DesktopOwner>();g.closing=true;g.close_ack=Some(pending);g.admitted_deadline=Some(deadline);}
 if !already_closing{
  let prefs=shared_preferences::entity(cx);
  if let Err(e)=prefs.update(cx,|s,_|s.begin_compact_shutdown()){fail(cx,e.clone());return Err(e)}
 }
 Ok(true)
}
/// Supervisor return is NOT proof that the settings worker or all native I/O exited.
/// This observation only permits an unclean process exit, never profile reuse.
pub(crate) fn worker_returned(cx:&App)->bool{cx.try_global::<DesktopOwner>().is_some_and(|g|g.handle.worker_returned())}
pub(crate) fn emergency_cancel(cx:&App){if let Some(g)=cx.try_global::<DesktopOwner>(){g.handle.emergency_cancel();}}

#[cfg(test)]mod tests{
    use super::*;
    #[test]fn desktop_owner_admission_never_replaces_existing_settings_or_global(){
        assert!(admission(false,false).is_ok());
        for pair in [(true,false),(false,true),(true,true)]{assert!(admission(pair.0,pair.1).is_err());}
    }
}

#[cfg(test)]mod exit_contract_tests{
 use super::*;
 #[test]fn consumed_startup_and_failed_owner_are_not_legacy_absence(){
  assert_eq!(exit_phase(false,false,None,Status::Starting),ExitStatus::Starting);
  assert_eq!(exit_phase(false,false,None,Status::Failed(owner::Error::Emergency)),ExitStatus::Failed(ExitFailure::Owner(owner::Error::Emergency)));
 }
 #[test]fn accepted_close_and_clean_are_not_drained_or_ready(){
  assert_eq!(exit_phase(true,true,None,Status::Ready),ExitStatus::Closing);
  assert_eq!(exit_phase(true,true,None,Status::Clean),ExitStatus::Clean);
  assert_eq!(exit_phase(true,true,None,Status::Draining),ExitStatus::Draining);
 }
 #[test]fn deadline_failure_keeps_native_closed_evidence(){
  for native_closed in [false,true]{let e=owner::Error::ShutdownDeadline{native_closed};assert_eq!(exit_phase(true,true,None,Status::Failed(e.clone())),ExitStatus::Failed(ExitFailure::Owner(e)));}
  assert_eq!(exit_phase(false,true,Some(&ExitFailure::StartingCancelled),Status::Starting),ExitStatus::Failed(ExitFailure::StartingCancelled));
 }
}
