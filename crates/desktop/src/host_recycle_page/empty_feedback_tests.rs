//! Synthetic service only; never constructs WindowsProvider or touches Shell/files.
use super::*;
use fm_contracts::FileId;
use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};
use std::time::{Duration,Instant};
struct Mock{calls:Arc<AtomicUsize>,error:Option<Failure>,partial:bool}
impl Provider for Mock{
 fn enumerate(&mut self,_:&Cancel,emit:&mut dyn FnMut(RecycleEntry)->bool)->Result<(),Failure>{
  let id=RecycleIdentity{parsing_name:vec![65],file_id:FileId{volume:1,object:10},deleted_filetime:1,original_path:r"C:\owned-mock\file.txt".into()};
  emit(RecycleEntry{identity:Some(id.clone()),name:"file.txt".into(),original_path:Some(id.original_path),deleted_filetime:Some(1),size:Some(4),directory:Some(false),errors:if self.partial{vec![Failure::new(ErrorKind::Metadata,"synthetic unavailable metadata")]}else{vec![]}});Ok(())
 }
 fn restore(&mut self,_:&RecycleIdentity,_:&Cancel,_:&mut dyn FnMut())->RestoreItemReport{panic!("not a restore test")}
 fn empty_confirmed(&mut self,scope:EmptyScope,_:&Cancel)->Result<(),Failure>{assert!(matches!(scope,EmptyScope::CurrentUserAllDrives));self.calls.fetch_add(1,Ordering::SeqCst);self.error.clone().map_or(Ok(()),Err)}
}
fn drain(c:&mut Coordinator)->Pump{let deadline=Instant::now()+Duration::from_secs(5);loop{let p=c.pump();if p.terminal{return p}assert!(Instant::now()<deadline);std::thread::sleep(Duration::from_millis(1));}}
fn exercise_mode(error:Option<Failure>,partial:bool){
 let calls=Arc::new(AtomicUsize::new(0));let probe=calls.clone();let expected=error.clone();
 let mut c=Coordinator::new(RecycleService::with_provider(move||Ok(Box::new(Mock{calls:probe.clone(),error:error.clone(),partial})),||{}));
 c.open(1).unwrap();let ticket=c.list(1,false,1).unwrap();drain(&mut c);assert!(!c.refresh_required(1));
 if partial{assert!(matches!(c.page(1).unwrap().load,fm_contracts::LoadState::Partial(_)));}
 let token=||EmptyConfirmation::after_explicit_user_confirmation(EmptyScope::CurrentUserAllDrives,true).unwrap();
 c.empty(1,ticket,false,2,token()).unwrap();assert!(c.emptying(1));assert!(c.is_busy());assert!(!c.refresh_required(1));
 assert!(c.empty(1,ticket,false,3,token()).is_err());
 let result=drain(&mut c);assert!(result.empty_terminal);assert!(!c.is_busy());assert!(!c.emptying(1));
 assert_eq!(calls.load(Ordering::SeqCst),1);
 match expected{
  None=>{
   assert!(result.errors.is_empty());assert!(!result.outcome_unknown);
   // Current page already transitioned to LoadState::Empty; do not mark it dirty.
   assert!(!c.refresh_required(1));
   assert!(matches!(c.page(1).unwrap().load,fm_contracts::LoadState::Empty));
   assert!(c.page(1).unwrap().entries.is_empty());
   assert!(c.empty_feedback(1).is_some_and(|f|f.is_completed()));
  }
  Some(e)=>{
   assert!(c.refresh_required(1));
   assert!(result.errors.iter().any(|actual|actual.kind==e.kind&&actual.hresult==e.hresult));assert!(result.outcome_unknown);
   assert!(c.empty_feedback(1).is_some_and(|f|f.is_failed()));
  }
 }
 for _ in 0..10{c.pump();}assert_eq!(calls.load(Ordering::SeqCst),1);
}
#[test] fn mock_success_transitions_to_stable_empty_without_marking_current_page_dirty(){exercise(None)}
#[test] fn mock_success_still_invalidates_other_open_recycle_pages(){
 let calls=Arc::new(AtomicUsize::new(0));let probe=calls.clone();
 let mut c=Coordinator::new(RecycleService::with_provider(move||Ok(Box::new(Mock{calls:probe.clone(),error:None,partial:false})),||{}));
 c.open(1).unwrap();c.open(2).unwrap();
 let ticket=c.list(1,false,1).unwrap();drain(&mut c);
 let _=c.list(2,false,2).unwrap();drain(&mut c);
 assert!(!c.refresh_required(1));assert!(!c.refresh_required(2));
 let token=EmptyConfirmation::after_explicit_user_confirmation(EmptyScope::CurrentUserAllDrives,true).unwrap();
 c.empty(1,ticket,false,3,token).unwrap();
 let result=drain(&mut c);
 assert!(result.empty_terminal && result.errors.is_empty());
 assert!(!c.refresh_required(1));
 assert!(c.refresh_required(2));
}
#[test] fn mock_failure_preserves_error_across_automatic_refresh_until_dismissed(){
 let calls=Arc::new(AtomicUsize::new(0));let probe=calls.clone();
 let mut err=Failure::new(ErrorKind::Permission,"synthetic access denied");
 err.hresult=Some(0x80070005u32 as i32);
 let mut c=Coordinator::new(RecycleService::with_provider(move||Ok(Box::new(Mock{calls:probe.clone(),error:Some(err.clone()),partial:false})),||{}));
 c.open(1).unwrap();let ticket=c.list(1,false,1).unwrap();drain(&mut c);
 let token=EmptyConfirmation::after_explicit_user_confirmation(EmptyScope::CurrentUserAllDrives,true).unwrap();
 c.empty(1,ticket,false,2,token).unwrap();
 let result=drain(&mut c);
 assert!(result.empty_terminal && c.refresh_required(1));
 assert!(c.empty_feedback(1).and_then(|f|f.failure()).is_some_and(|f|f.hresult==Some(0x80070005u32 as i32)));
 // Automatic refresh syncs the remaining entries while preserving the empty failure feedback.
 c.list(1,false,3).unwrap();drain(&mut c);
 assert!(!c.refresh_required(1));
 assert!(c.empty_feedback(1).and_then(|f|f.failure()).is_some_and(|f|f.hresult==Some(0x80070005u32 as i32)));
 c.dismiss_empty_feedback(1);
 assert!(c.empty_feedback(1).is_none());
}
#[test] fn mock_cancel_preserves_cancelled_outcome_and_refreshes(){exercise(Some(Failure::new(ErrorKind::Cancelled,"synthetic cancel")))}
#[test] fn mock_hresult_failure_preserves_error_and_does_not_retry(){let mut e=Failure::new(ErrorKind::Permission,"synthetic access denied");e.hresult=Some(0x80070005u32 as i32);exercise(Some(e))}

fn exercise(error:Option<Failure>){exercise_mode(error,false)}
#[test] fn partial_explicit_all_drives_success_uses_same_scope(){exercise_mode(None,true)}
#[test] fn partial_explicit_all_drives_cancel_is_not_success(){exercise_mode(Some(Failure::new(ErrorKind::Cancelled,"synthetic cancellation")),true)}
#[test] fn partial_explicit_all_drives_failure_preserves_error(){exercise_mode(Some(Failure::new(ErrorKind::Permission,"synthetic denied")),true)}

#[test] fn partial_does_not_bypass_stale_busy_dirty_or_closed_page(){
 let calls=Arc::new(AtomicUsize::new(0));let probe=calls.clone();
 let mut c=Coordinator::new(RecycleService::with_provider(move||Ok(Box::new(Mock{calls:probe.clone(),error:None,partial:true})),||{}));
 c.open(7).unwrap();let ticket=c.list(7,false,1).unwrap();drain(&mut c);
 assert!(matches!(c.page(7).unwrap().load,fm_contracts::LoadState::Partial(_)));
 let token=||EmptyConfirmation::after_explicit_user_confirmation(EmptyScope::CurrentUserAllDrives,true).unwrap();
 assert!(c.empty(7,ticket,true,2,token()).is_err());
 assert!(c.empty(7,RecycleTicket{operation:999,..ticket},false,3,token()).is_err());
 c.invalidate();assert!(c.empty(7,ticket,false,4,token()).is_err());
 c.close(7);assert!(c.empty(7,ticket,false,5,token()).is_err());
 assert_eq!(calls.load(Ordering::SeqCst),0);
}
