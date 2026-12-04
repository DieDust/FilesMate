//! No UI/actor dependency. An unavailable target is not an empty selection.
use std::io::ErrorKind;
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) enum Availability { Checking, Ready{directory:bool}, Missing, Denied, Replaced, Failed(String) }
pub(crate) fn identity(same:bool,directory:bool)->Availability {
    if same {Availability::Ready{directory}} else {Availability::Replaced}
}
pub(crate) fn failure(kind:ErrorKind,raw:Option<i32>,message:String)->Availability {
    if kind==ErrorKind::NotFound || matches!(raw,Some(2|3)) {Availability::Missing}
    else if kind==ErrorKind::PermissionDenied || raw==Some(5) {Availability::Denied}
    else {Availability::Failed(message)}
}
pub(crate) fn capture_valid(session:u64,current_session:u64,generation:u64,current_generation:u64,member_matches:bool)->bool {
    session==current_session && generation==current_generation && member_matches
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum Action { Open, OpenInTab, OpenWith, Copy, Cut, CopyPath, Terminal, LockOwners, Rename, Recycle, Properties, AdvancedProperties, WindowsMenu, Remove }
pub(crate) fn allowed(action:Action,state:&Availability)->bool {
    match action {
        Action::CopyPath|Action::Remove=>true,
        Action::Terminal|Action::OpenInTab=>matches!(state,Availability::Ready{directory:true}),
        Action::OpenWith=>matches!(state,Availability::Ready{directory:false}),
        _=>matches!(state,Availability::Ready{..}),
    }
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn missing_and_permission_are_distinct(){assert_eq!(failure(ErrorKind::NotFound,None,"x".into()),Availability::Missing);assert_eq!(failure(ErrorKind::PermissionDenied,None,"x".into()),Availability::Denied);}
 #[test]fn native_errors_preserve_distinction(){assert_eq!(failure(ErrorKind::Other,Some(3),"x".into()),Availability::Missing);assert_eq!(failure(ErrorKind::Other,Some(5),"x".into()),Availability::Denied);}
 #[test]fn error_text_is_not_classification(){assert_eq!(failure(ErrorKind::Other,None,"not found".into()),Availability::Failed("not found".into()));}
 #[test]fn same_path_different_id_is_replaced(){assert_eq!(identity(false,false),Availability::Replaced);assert_eq!(identity(true,true),Availability::Ready{directory:true});}
 #[test]fn unavailable_retains_only_reference_safe_actions(){for state in [Availability::Checking,Availability::Missing,Availability::Denied,Availability::Replaced,Availability::Failed("io".into())]{assert!(allowed(Action::Remove,&state));assert!(allowed(Action::CopyPath,&state));for action in [Action::Open,Action::Cut,Action::Copy,Action::Terminal,Action::LockOwners,Action::OpenWith,Action::Rename,Action::Recycle,Action::Properties,Action::AdvancedProperties,Action::WindowsMenu]{assert!(!allowed(action,&state));}}}
 #[test]fn applicability_is_not_current_selection(){assert!(allowed(Action::Terminal,&identity(true,true)));assert!(!allowed(Action::Terminal,&identity(true,false)));assert!(allowed(Action::OpenWith,&identity(true,false)));assert!(!allowed(Action::OpenWith,&identity(true,true)));}
 #[test]fn only_verified_directory_references_open_in_a_tab(){
    assert!(allowed(Action::OpenInTab,&identity(true,true)));
    assert!(!allowed(Action::OpenInTab,&identity(true,false)));
    assert!(!allowed(Action::OpenInTab,&Availability::Replaced));
 }
 #[test]fn stale_session_generation_or_member_reject(){assert!(capture_valid(1,1,2,2,true));assert!(!capture_valid(1,3,2,2,true));assert!(!capture_valid(1,1,2,3,true));assert!(!capture_valid(1,1,2,2,false));}
 #[test]fn mutation_requires_fresh_identity_but_remove_only_changes_reference(){for action in [Action::Rename,Action::Recycle,Action::Properties,Action::AdvancedProperties]{assert!(allowed(action,&identity(true,true)));assert!(allowed(action,&identity(true,false)));assert!(!allowed(action,&identity(false,false)));}assert!(allowed(Action::Remove,&Availability::Replaced));}

}
