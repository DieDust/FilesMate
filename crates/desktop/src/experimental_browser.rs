//! Original Browser's explicit experimental route. No second UI or settings owner.
//! Only one staged intent per pane. Default legacy entry points remain unchanged.
use crate::{Browser,TabKind,pane_commands::{PaneId,RegistryError},pane_dispatch,compact_owner};
use fm_application::{DirectoryCommand,SearchScope,compact_pane::{Intent,Event}};
use fm_contracts::*;
use gpui::{AppContext,Context};
use std::path::PathBuf;

pub(crate) enum Action {
    Reload,
    Search,
    SearchPage{saved:fm_query::suggestions::SavedSearch,scope:SearchScope},
    Navigate{path:PathBuf,saved:Option<fm_settings::SavedTab>,remember:bool,history:Option<HistoryCommit>,child:Option<LocatedFile>,reveal:bool},
}
pub(crate) struct HistoryCommit {
    pub before:Vec<u8>,pub back:Vec<fm_settings::SavedTab>,pub forward:Vec<fm_settings::SavedTab>,
}
pub(crate) struct Pending { intent:Intent, action:Action, input_child:Option<LocatedFile> }
impl Pending {
 fn attach_input(&mut self,target:&fm_application::input_path::Target)->bool{
  let Some(child)=&target.selected else{return false};
  if self.intent.path!=target.directory.path||self.intent.expected!=Some(target.directory.id)
   ||self.intent.options.query.is_some()||self.intent.options.search.is_some()
   ||child.path.parent()!=Some(target.directory.path.as_path()){return false}
  self.input_child=Some(child.clone());true
 }
}
pub(crate) struct TabRoute {
    pub pane:PaneId,
    pending:Option<Pending>,
    adopting:Option<Intent>,
    pub closing:bool,
    accepted:Option<Intent>,
    lifetime:Cancel,
}
impl Drop for TabRoute {fn drop(&mut self){self.lifetime.cancel();}}
impl TabRoute { pub(crate) fn proposed_ticket(&self)->Option<Ticket>{self.pending.as_ref().map(|p|p.intent.ticket)} pub(crate) fn busy(&self)->bool{self.pending.is_some()||self.adopting.is_some()||self.closing} }
impl Browser {
    pub(crate) fn experimental_active(&self,cx:&gpui::App)->bool{compact_owner::is_present(cx)}
    /// Bind to the already-admitted exact parent ticket. Never resubmit navigation.
    pub(crate) fn experimental_attach_input(&mut self,index:usize,target:&fm_application::input_path::Target)->bool{
        let Some(route)=self.tabs.get_mut(index).and_then(|t|t.experimental.as_mut())else{return false};
        if route.closing{return false}
        route.pending.as_mut().is_some_and(|p|p.attach_input(target))
    }
    fn experimental_stage(&mut self,index:usize,path:PathBuf,expected:Option<FileId>,options:ViewOptions,
        scope:SearchScope,query_generation:u64,action:Action,cx:&mut Context<Self>)->Result<(),String>{
        let handle=compact_owner::handle(cx).ok_or("experimental owner is not Ready; no legacy fallback")?;
        let tab=&self.tabs[index];
        if tab.experimental.as_ref().is_some_and(TabRoute::busy){return Err("pane has a pending navigation or is closing".into())}
        let ticket=tab.session.propose_next(Lane::Directory).map_err(str::to_owned)?;
        let scope=options.query.as_ref().map(|_|scope);
        let intent=Intent{ticket,path,expected,scope,options,query_generation};
        let pane=match tab.experimental.as_ref(){Some(route)=>route.pane,None=>{
            let lifetime=Cancel::default();
            let pane=pane_dispatch::create(cx.entity().downgrade(),handle,lifetime.clone(),cx)?;
            self.tabs[index].experimental=Some(TabRoute{pane,pending:None,adopting:None,closing:false,accepted:None,lifetime});pane
        }};
        // A synchronous refusal leaves the old Session, options, history and selection intact.
        pane_dispatch::navigate(pane,intent.clone(),cx)?;
        crate::interaction_timing::navigation(ticket);
        self.tabs[index].experimental.as_mut().unwrap().pending=Some(Pending{intent,action,input_child:None});
        cx.notify();Ok(())
    }
    pub(crate) fn experimental_navigate(&mut self,index:usize,path:PathBuf,expected:Option<FileId>,saved:Option<fm_settings::SavedTab>,remember:bool,cx:&mut Context<Self>){
        self.experimental_navigate_with(index,path,expected,saved,remember,None,None,cx);
    }
    pub(crate) fn experimental_navigate_with(&mut self,index:usize,path:PathBuf,expected:Option<FileId>,saved:Option<fm_settings::SavedTab>,remember:bool,history:Option<HistoryCommit>,child:Option<LocatedFile>,cx:&mut Context<Self>){
        self.experimental_navigate_with_reveal(index,path,expected,saved,remember,history,child,false,cx);
    }
    pub(crate) fn experimental_navigate_with_reveal(&mut self,index:usize,path:PathBuf,expected:Option<FileId>,saved:Option<fm_settings::SavedTab>,remember:bool,history:Option<HistoryCommit>,child:Option<LocatedFile>,reveal:bool,cx:&mut Context<Self>){
        let mut options=saved.as_ref().map(|s|s.options.clone()).unwrap_or_default();
        options.show_hidden=self.applied_preferences.view.show_hidden;
        let scope=saved.as_ref().map(|s|match s.scope{fm_settings::SearchScope::Directory=>SearchScope::Directory,fm_settings::SearchScope::Subtree=>SearchScope::Subtree,fm_settings::SearchScope::Global=>SearchScope::Global}).unwrap_or_else(||self.default_folder_search_scope(cx));
        let expected=expected.or_else(||saved.as_ref().and_then(|s|s.directory.id));
        if saved.as_ref().is_some_and(|s|s.sleeping||s.unavailable.is_some()){
            self.operation_error("Experimental navigation cannot adopt a sleeping or unavailable saved target; current pane retained".into(),cx);return
        }
        // Capture before commit replaces the verified old ticket.
        self.remember_return_viewport(index);
        let q=u64::from(options.query.is_some());
        let result=self.experimental_stage(index,path.clone(),expected,options,scope,q,Action::Navigate{path,saved,remember,history,child,reveal},cx);
        if let Err(e)=result{self.operation_error(e,cx)}
    }
    pub(crate) fn experimental_reload(&mut self,index:usize,cx:&mut Context<Self>){
        let tab=&self.tabs[index];if tab.sleeping||!matches!(tab.kind,TabKind::Directory|TabKind::Search){return}
        let result=self.experimental_stage(index,tab.session.directory.clone(),tab.navigation_expected.or_else(||tab.root_file.as_ref().map(|f|f.id)),tab.options.clone(),tab.search_scope,tab.query_generation,Action::Reload,cx);
        if let Err(e)=result{self.operation_error(e,cx)}
    }
    pub(crate) fn experimental_search(&mut self,offset:usize,cx:&mut Context<Self>){
        let index=self.active;let tab=&self.tabs[index];
        let mut options=tab.options.clone();let text=self.query_input.read(cx).buffer.text.clone();
        options.query=(!text.is_empty()||options.search.is_some()).then_some(text);options.query_offset=offset;
        let Some(q)=tab.query_generation.checked_add(1)else{self.operation_error("query generation exhausted".into(),cx);return};
        let result=self.experimental_stage(index,tab.session.directory.clone(),tab.navigation_expected.or_else(||tab.root_file.as_ref().map(|f|f.id)),options,tab.search_scope,q,Action::Search,cx);
        if let Err(e)=result{self.operation_error(e,cx)}
    }
    pub(crate) fn experimental_search_page_error(&mut self,index:usize,error:Option<String>,cx:&mut Context<Self>){
        if let Some(editor)=self.tabs[index].search_page.as_ref().map(|b|b.editor.clone()){
            editor.update(cx,|page,cx|page.admission_error(error,cx));
        }
    }
    pub(crate) fn experimental_submit_search_page(&mut self,index:usize,saved:fm_query::suggestions::SavedSearch,prepared:crate::host_search_page::PreparedQuery,cx:&mut Context<Self>){
        let tab=&self.tabs[index];
        let path=if saved.directory.is_empty(){tab.session.directory.clone()}else{PathBuf::from(&saved.directory)};
        let options=prepared.page_options(&saved,&tab.options);
        let scope=match prepared.scope{fm_settings::SearchScope::Directory=>SearchScope::Directory,fm_settings::SearchScope::Subtree=>SearchScope::Subtree,fm_settings::SearchScope::Global=>SearchScope::Global};
        self.experimental_stage_search_page(index,saved,options,path,scope,cx);
    }
    pub(crate) fn experimental_stage_search_page(&mut self,index:usize,saved:fm_query::suggestions::SavedSearch,options:ViewOptions,path:PathBuf,scope:SearchScope,cx:&mut Context<Self>){
        let tab=&self.tabs[index];
        let Some(q)=tab.query_generation.checked_add(1)else{self.experimental_search_page_error(index,Some("query generation exhausted".into()),cx);return};
        let expected=(path==tab.session.directory).then(||tab.navigation_expected.or_else(||tab.root_file.as_ref().map(|f|f.id))).flatten();
        // Preserve the requested DTO. Unsupported options are never silently stripped.
        let result=self.experimental_stage(index,path,expected,options,scope,q,Action::SearchPage{saved,scope},cx);
        self.experimental_search_page_error(index,result.err(),cx);
    }
    pub(crate) fn experimental_restart_search_page(&mut self,index:usize,offset:usize,cx:&mut Context<Self>){
        let tab=&self.tabs[index];let Some(saved)=tab.search_draft.clone()else{return};
        let mut options=tab.options.clone();options.query_offset=offset;
        self.experimental_stage_search_page(index,saved,options,tab.session.directory.clone(),tab.search_scope,cx);
    }
    pub(crate) fn experimental_cancel_search_page(&mut self,index:usize,cx:&mut Context<Self>){
        if let Some(route)=self.tabs[index].experimental.as_mut(){
            // Only explicit Cancel retires the owner-bound route and its completion credits.
            match pane_dispatch::begin_close(route.pane,cx){Ok(())=>route.closing=true,Err(e)=>{self.experimental_search_page_error(index,Some(e),cx);return}}
        }
        let tab=&mut self.tabs[index];tab.task.cancel();tab.session.cancel(Lane::Query);tab.session.cancel(Lane::Directory);
        tab.session.state=LoadState::Cancelled;
        self.experimental_search_page_error(index,None,cx);cx.notify();
    }
    pub(crate) fn experimental_adopting(&self,index:usize)->bool{self.tabs[index].experimental.as_ref().is_some_and(|p|p.adopting.is_some())}
    pub(crate) fn experimental_adopt_reload(&mut self,index:usize,cx:&mut Context<Self>)->bool{
        let Some(intent)=self.tabs[index].experimental.as_mut().and_then(|p|p.adopting.take())else{return false};
        self.experimental_install_intent(index,intent,cx);true
    }
    fn experimental_invalidate_preview(&mut self,index:usize,cx:&mut Context<Self>){
        let tab=&mut self.tabs[index];invalidate_preview_lane(&mut tab.session);
        tab.preview.clear();crate::preview_images::replace(&mut tab.image,None,cx);tab.media=None;
    }
    fn experimental_install_intent(&mut self,index:usize,intent:Intent,cx:&mut Context<Self>){
        self.experimental_invalidate_preview(index,cx);
        let tab=&mut self.tabs[index];
        tab.task.cancel();tab.task=Cancel::default();tab.directory_ticket=Some(intent.ticket);
        tab.session.directory=intent.path;tab.options=intent.options;tab.query_generation=intent.query_generation;
        tab.navigation_expected=intent.expected;tab.pending_directory_startup=None;
        tab.session.state=LoadState::Loading;tab.pending_pages.clear();tab.cache.clear();tab.view=None;tab.primary=None;
        tab.revoke_memory_restore(true,"experimental-accepted-route");
        if index==self.active{self.update_path(cx)}cx.notify();
    }
    pub(crate) fn apply_experimental_pane_event(&mut self,pane:PaneId,event:Result<Event,RegistryError>,cx:&mut Context<Self>){
        let Some(index)=self.tabs.iter().position(|t|t.experimental.as_ref().is_some_and(|p|p.pane==pane))else{
            // The Global still owns the pane and its direct completion relays.
            let _=pane_dispatch::begin_close(pane,cx);return
        };
        let event=match event{Ok(v)=>v,Err(e)=>{if !matches!(e,RegistryError::Busy){self.operation_error(e.to_string(),cx)}return}};
        match event{
            Event::Committed(intent)=>{
                let pending=self.tabs[index].experimental.as_mut().unwrap().pending.take();
                let valid=pending.as_ref().is_some_and(|p|p.intent.ticket==intent.ticket&&p.intent.path==intent.path&&p.intent.query_generation==intent.query_generation);
                let history_valid=pending.as_ref().is_none_or(|p|match &p.action{
                    Action::Navigate{history:Some(history),..}=>serde_json::to_vec(&(&self.tabs[index].back,&self.tabs[index].forward)).is_ok_and(|v|v==history.before),_=>true,
                });
                let closing=self.tabs[index].experimental.as_ref().unwrap().closing;
                if !valid||!history_valid||closing||self.tabs[index].session.commit_proposed(intent.ticket).is_err(){
                    // The destination may already have replaced the old backend. Never pretend rollback.
                    self.tabs[index].experimental.as_mut().unwrap().closing=true;
                    let _=pane_dispatch::begin_close(pane,cx);
                    self.tabs[index].session.cancel(Lane::Directory);
                    self.operation_error("Accepted experimental destination became stale or closing; retiring it, not restoring the old backend".into(),cx);return
                }
                self.tabs[index].experimental.as_mut().unwrap().accepted=Some(intent.clone());
                let pending=pending.unwrap();let input_child=pending.input_child;
                match pending.action{
                    Action::Navigate{path,saved,remember,history,child,reveal}=>{
                        let restore_history = history.is_some();
                        if let Some(history)=history{self.tabs[index].back=history.back;self.tabs[index].forward=history.forward;}
                        self.tabs[index].experimental.as_mut().unwrap().adopting=Some(intent);
                        self.navigate_configured(index,path,saved,remember,cx);
                        if reveal {self.restore_input_child(index,child);} else {self.restore_returned_child(index,child);}
                        if restore_history {self.queue_history_viewport(index);}
                    },
                    Action::SearchPage{saved,scope}=>{
                        let changed=self.tabs[index].session.directory!=intent.path;
                        self.experimental_install_intent(index,intent,cx);
                        let tab=&mut self.tabs[index];if changed{tab.root_file=None;}
                        tab.search_scope=scope;tab.search_draft=Some(saved);
                        self.experimental_search_page_error(index,None,cx);
                    },
                    Action::Reload|Action::Search=>self.experimental_install_intent(index,intent,cx),
                }
                // Only the validated committed ticket above can consume this child.
                // Refused, closed or superseded pending requests drop it instead.
                if input_child.is_some(){self.restore_input_child(index,input_child);}
            },
            Event::OptionsCommitted(intent)=>{
                if self.tabs[index].directory_ticket==Some(intent.ticket){
                    self.experimental_invalidate_preview(index,cx);
                    let tab=&mut self.tabs[index];if let Some(route)=&mut tab.experimental{route.accepted=Some(intent.clone());}
                    tab.options=intent.options;tab.query_generation=intent.query_generation;tab.pending_pages.clear();tab.cache.clear();tab.primary=None;cx.notify();
                }
            },
            Event::Update(update)=>{
                let key=if fm_contracts::pipeline_timing::enabled(){fm_contracts::pipeline_timing::update_key(&update)}else{None};
                if let Some(k)=key{fm_contracts::pipeline_timing::mark(fm_contracts::pipeline_timing::Phase::UiReceived,Some(k),0);}
                let dirty=self.apply_directory_events(std::iter::once(update),cx);
                if let Some(k)=key{fm_contracts::pipeline_timing::mark(fm_contracts::pipeline_timing::Phase::UiApplied,Some(k),0);}
                self.directory_adapter_dirty|=dirty;cx.notify();},
            Event::Completion{update,..}=>{
                // Dedicated memory terminal is not a new pane projection. Existing request bookkeeping decides applicability.
                let dirty=self.apply_directory_events(std::iter::once(update),cx);self.directory_adapter_dirty|=dirty;cx.notify();
            },
            Event::Refused(error)=>{
                self.tabs[index].experimental.as_mut().unwrap().pending=None;
                if self.tabs[index].kind==TabKind::Search{self.experimental_search_page_error(index,Some(error.to_string()),cx)}
                else{self.operation_error(error.to_string(),cx)}
            },
            Event::CommandRefused(error)=>self.operation_error(error.to_string(),cx),
            Event::CompletionUnknown{..}=>self.operation_error("Experimental command completion unknown; no automatic retry".into(),cx),
            Event::Closed=>{self.tabs[index].experimental=None;self.tabs[index].session.cancel(Lane::Directory);cx.notify();},
        }
    }
}

pub(crate) fn command_ticket(command:&DirectoryCommand)->Option<Ticket>{match command{
 DirectoryCommand::AlphabetJump{ticket,..}|DirectoryCommand::Diagnostics{ticket,..}|DirectoryCommand::Refresh{ticket,..}|DirectoryCommand::Options{ticket,..}
 |DirectoryCommand::Compare{ticket,..}
 |DirectoryCommand::ExpandObserved{ticket,..}|DirectoryCommand::Expand{ticket,..}|DirectoryCommand::Page{ticket,..}
 |DirectoryCommand::Anchor{ticket,..}|DirectoryCommand::Select{ticket,..}|DirectoryCommand::SelectVisibleRow{ticket,..}
 |DirectoryCommand::ToggleVisibleRow{ticket,..}|DirectoryCommand::Details{ticket,..}|DirectoryCommand::CaptureMemory{ticket,..}
 |DirectoryCommand::RestoreMemory{ticket,..}|DirectoryCommand::RestoreSelectionMemory{ticket,..}|DirectoryCommand::Capture{ticket,..}
 |DirectoryCommand::CaptureOpenDirectory{ticket,..}|DirectoryCommand::CaptureSelection{ticket,..}=>Some(*ticket),
 _=>None,
}}

impl crate::Tab {
    pub(crate) fn submit_experimental_options(&mut self,cx:&mut gpui::App)->Result<(),String>{
        let desired=self.options.clone();
        let route=self.experimental.as_ref().ok_or("experimental options have no admitted pane")?;
        let current=route.accepted.as_ref().ok_or("experimental options have no committed projection")?;
        // Existing controls edit a draft in options. Restore the published UI
        // value before submitting; only OptionsCommitted replaces it.
        self.options=current.options.clone();self.query_generation=current.query_generation;
        if route.busy(){return Err("experimental navigation pending or closing".into())}
        let query_generation=current.query_generation.checked_add(1).ok_or("query generation exhausted")?;
        pane_dispatch::send(route.pane,DirectoryCommand::Options{ticket:current.ticket,query_generation,options:desired},cx)
    }
}

fn invalidate_preview_lane(session:&mut fm_application::Session){session.begin(Lane::Preview);}
#[cfg(test)]mod preview_commit_tests{
 use super::*;
 #[test]fn staged_refusal_keeps_preview_but_success_commit_invalidates_old_ticket(){
  let mut session=fm_application::Session::new(93,PathBuf::from("owned-source"));
  let(old,cancel)=session.begin(Lane::Preview);
  let proposed=session.propose_next(Lane::Directory).unwrap();
  assert!(session.accepts(old));assert!(!cancel.is_cancelled());
  let mut foreign=proposed;foreign.session+=1;assert!(session.commit_proposed(foreign).is_err());
  assert!(session.accepts(old));assert!(!cancel.is_cancelled());
  session.commit_proposed(proposed).unwrap();invalidate_preview_lane(&mut session);
  assert!(!session.accepts(old));assert!(cancel.is_cancelled());
 }
}

#[cfg(test)]mod input_admission_tests{
 use super::*;
 fn fixture()->(Pending,fm_application::input_path::Target){
  let directory=LocatedFile{id:FileId{volume:1,object:2},path:PathBuf::from(r"C:\owned\parent")};let child=LocatedFile{id:FileId{volume:1,object:3},path:directory.path.join("file.txt")};
  let intent=Intent{ticket:Ticket{session:91,lane:Lane::Directory,generation:2},path:directory.path.clone(),expected:Some(directory.id),scope:None,options:ViewOptions::default(),query_generation:0};
  (Pending{intent,action:Action::Reload,input_child:None},fm_application::input_path::Target{directory,selected:Some(child)})
 }
 #[test]fn cold_or_warm_new_parent_pending_binds_file_without_second_navigation(){let(mut p,t)=fixture();let ticket=p.intent.ticket;assert!(p.attach_input(&t));assert_eq!(p.intent.ticket,ticket);assert_eq!(p.input_child,t.selected);assert!(matches!(p.action,Action::Reload));}
 #[test]fn other_parent_identity_or_search_never_inherits_file_selection(){let(mut p,t)=fixture();p.intent.expected=Some(FileId{volume:1,object:9});assert!(!p.attach_input(&t));p.intent.expected=Some(t.directory.id);p.intent.options.query=Some("old query".into());assert!(!p.attach_input(&t));assert!(p.input_child.is_none());}
 #[test]fn different_ticket_pending_does_not_inherit_retired_input(){let(mut old,t)=fixture();assert!(old.attach_input(&t));let(mut next,_)=fixture();next.intent.ticket.generation+=1;drop(old);assert!(next.input_child.is_none());let mut outside=t.clone();outside.selected.as_mut().unwrap().path=PathBuf::from(r"C:\other\file.txt");assert!(!next.attach_input(&outside));}
}
