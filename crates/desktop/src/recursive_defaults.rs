//! One initial expansion after a fresh directory has a valid root; saved views win.
use crate::*;
pub(crate) fn initial(default:bool,saved:Option<bool>,has_memory:bool,depth:u16)->(Option<bool>,Option<u16>) {
    if has_memory {return(saved,None);}
    let recursive=saved.unwrap_or(default);
    (Some(recursive),recursive.then_some(depth.max(1)))
}
/// Navigation retains an explicit per-tab presentation; a new tab still uses
/// initial(), and explicit saved history is installed after this policy.
pub(crate) fn navigation(primary:bool,current:Option<bool>,default:bool,depth:u16)->(Option<bool>,Option<u16>) {
    initial(primary && default, if primary { current } else { Some(false) }, false, depth)
}
impl Browser {
    pub(super) fn apply_initial_recursive(&mut self,cx:&mut Context<Self>) {
        for tab in &mut self.tabs {
            let Some(depth)=tab.initial_recursive_depth else {continue};
            if tab.kind!=TabKind::Directory || tab.sleeping || !tab.memory_loaded || tab.task.is_cancelled()
                || tab.options.query.is_some() || tab.options.search.is_some() {continue;}
            // A retained old directory can still be painted while the next
            // generation is opening. Never consume its pending recursive
            // intent or cancel the new Open token using that obsolete View.
            if !tab.directory_projection_current() {continue;}
            let Some(view)=tab.view.as_ref().filter(|v|matches!(v.state,LoadState::Complete|LoadState::Empty|LoadState::Partial(_))) else {continue};
            let(ticket,row)=(view.ticket,view.root);
            tab.initial_recursive_depth=None;
            tab.task.cancel();tab.task=Cancel::default();
            match tab.send_directory_command(&self.directories.client,DirectoryCommand::Expand{ticket,row,how:Expansion::Depth(depth),cancel:tab.task.clone()},cx) {
                Ok(())=>{tab.session.state=LoadState::Loading;record(serde_json::json!({"event":"default_recursive_applied","ticket":ticket,"depth":depth}));cx.notify();},
                Err(reason)=>{tab.preview=reason.into();cx.notify();}
            }
        }
    }
}
#[cfg(test)] mod tests {
    use super::{initial,navigation};
    #[::core::prelude::v1::test] fn navigation_preserves_tree_after_global_default_is_off() {
        assert_eq!(navigation(true,Some(true),false,3),(Some(true),Some(3)));
        assert_eq!(navigation(true,Some(true),false,0),(Some(true),Some(1)));
    }
    #[::core::prelude::v1::test] fn navigation_preserves_explicit_ordinary_with_tree_default() {
        assert_eq!(navigation(true,Some(false),true,3),(Some(false),None));
    }
    #[::core::prelude::v1::test] fn undecided_navigation_uses_default_but_quick_search_never_inherits_tree() {
        assert_eq!(navigation(true,None,true,2),(Some(true),Some(2)));
        assert_eq!(navigation(true,None,false,2),(Some(false),None));
        assert_eq!(navigation(false,Some(true),true,2),(Some(false),None));
    }
    #[::core::prelude::v1::test] fn default_recursive_only_initializes_unsaved_directory_views() {
        assert_eq!(initial(true,None,false,3),(Some(true),Some(3)));
        assert_eq!(initial(false,None,false,3),(Some(false),None));
        assert_eq!(initial(true,Some(false),false,3),(Some(false),None));
        assert_eq!(initial(false,Some(true),false,0),(Some(true),Some(1)));
    }
    #[::core::prelude::v1::test] fn default_recursive_preserves_saved_memory_and_legacy_inference() {
        assert_eq!(initial(true,None,true,3),(None,None));
        assert_eq!(initial(false,Some(true),true,3),(Some(true),None));
        assert_eq!(initial(true,Some(false),true,3),(Some(false),None));
    }
}
