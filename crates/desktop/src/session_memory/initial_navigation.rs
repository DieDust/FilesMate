//! Historical navigation only: no filesystem verification and no new ViewMemory.
use fm_contracts::{LocatedFile,Ticket,ViewOptions};
use fm_application::SearchScope;
use fm_settings::{SavedTab,ViewReference};
use std::path::Path;
#[derive(Clone)]
struct Retired {
    ticket:Option<Ticket>,generation:u64,options:ViewOptions,scope:SearchScope,
    published:Option<u64>,
}
pub(crate) struct InitialNavigation {
    session:u64,source:SavedTab,retired:Option<Retired>,
}
impl InitialNavigation {
    pub(crate) fn new(session:u64,path:&Path,saved:&SavedTab)->Option<Self> {
        if saved.page_kind!=fm_settings::SavedPageKind::Directory || saved.directory.id.is_none()
            || saved.directory.path!=path {return None;}
        let source=saved.navigation_only();
        fm_settings::Navigation{tabs:vec![source.clone()],..Default::default()}.validate().ok()?;
        Some(Self{session,source,retired:None})
    }
    fn origin(&self,session:u64,path:&Path,root:Option<&LocatedFile>,reference:&Option<ViewReference>)->bool {
        self.session==session && self.source.directory.path==path
            && self.source.directory.located().as_ref()==root && &self.source.view==reference
    }
    pub(crate) fn can_retire(&self,session:u64,path:&Path,root:Option<&LocatedFile>,
        reference:&Option<ViewReference>,options:&ViewOptions,scope:SearchScope)->bool {
        if !self.origin(session,path,root,reference) {return false;}
        // Current legal settings survive. The old view reference remains an opaque
        // original: Load still checks its own root/options before any future restore.
        let mut point=self.source.clone();point.options=options.clone();
        point.scope=match scope {SearchScope::Directory=>fm_settings::SearchScope::Directory,
            SearchScope::Subtree=>fm_settings::SearchScope::Subtree,SearchScope::Global=>fm_settings::SearchScope::Global};
        fm_settings::Navigation{tabs:vec![point],..Default::default()}.validate().is_ok()
    }
    pub(crate) fn retire(&mut self,ticket:Option<Ticket>,generation:u64,options:&ViewOptions,scope:SearchScope) {
        self.retired=Some(Retired{ticket,generation,options:options.clone(),scope,published:None});
    }
    pub(crate) fn reset(&mut self) {self.retired=None;}
    pub(crate) fn matches(&self,session:u64,path:&Path,root:Option<&LocatedFile>,reference:&Option<ViewReference>,
        ticket:Option<Ticket>,generation:u64,options:&ViewOptions,scope:SearchScope)->bool {
        self.origin(session,path,root,reference) && self.retired.as_ref().is_some_and(|r|
            r.ticket==ticket && r.generation==generation && &r.options==options && r.scope==scope)
    }
    pub(crate) fn published(&self)->Option<u64> {self.retired.as_ref().and_then(|r|r.published)}
    pub(crate) fn publish(&mut self,revision:u64) {
        if let Some(retired)=&mut self.retired {retired.published=Some(revision);}
    }
}
