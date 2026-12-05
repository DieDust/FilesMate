//! One plain-click intent per tab, acknowledged by its own actor receiver.
//! A provisional member is retried once, only after the final scan projection.
#[path="tree_restore_gate.rs"]
mod tree_restore_gate;
use crate::{TabKind, navigation_intent::NewTabDestination};
use fm_contracts::*;
use std::sync::mpsc::{Receiver,TryRecvError};
use std::time::{Duration,Instant};

struct ClickedOpen {
    destination: Option<NewTabDestination>,
    deadline: Instant,
    source: Cancel,
    task: Cancel,
    owner: Option<(u64, u64)>,
}
impl ClickedOpen {
    fn live(&self,now:Instant)->bool {now<self.deadline&&!self.source.is_cancelled()&&!self.task.is_cancelled()}
}

type Reply=Result<Option<(u64,RowId)>,String>;
pub(crate) struct Pending {
    pub ticket:Ticket,pub query:u64,pub row:RowId,pub entry:Entry,
    provisional_epoch:Option<u64>,
    open:Option<ClickedOpen>,open_requested:bool,
    reply:Receiver<Reply>,ack:Option<(u64,RowId)>,deferred:bool,retried:bool,failed:bool,
}
impl Pending {
    pub fn new(ticket:Ticket,query:u64,row:RowId,entry:Entry,provisional_epoch:Option<u64>,reply:Receiver<Reply>)->Self {
        Self{ticket,query,row,entry,provisional_epoch,open:None,open_requested:false,reply,ack:None,deferred:false,retried:false,failed:false}
    }
    /// Real row-handler admission: only a still-live, unmodified continuation
    /// can preserve a queued Open. Every new modified intent cancels it first.
    fn admit_repeat(&mut self,key:fm_contracts::item_interaction::ItemKey,file:&LocatedFile,count:usize,
        modifiers:fm_contracts::item_interaction::SelectionModifiers,owner:Option<(u64,u64)>,now:Instant)->bool {
        let same=self.matches_scope(key.ticket,key.query_generation)&&self.row==key.row
            &&self.entry.file==*file&&key.file==file.id;
        let live=self.open.as_ref().is_some_and(|open|open.live(now)&&open.owner.is_some()&&open.owner==owner);
        if count==1 {self.open=None;self.open_requested=false;return false;}
        if modifiers.any()||!same||!live {self.open=None;return false;}
        count>2
    }
    fn arm_open(&mut self,key:fm_contracts::item_interaction::ItemKey,file:&LocatedFile,source:Cancel,task:Cancel,now:Instant)->bool {
        if !self.matches_scope(key.ticket,key.query_generation)||self.row!=key.row||self.entry.file!=*file||key.file!=file.id {return false;}
        if !self.open_requested {
            self.open_requested=true;
            self.open=Some(ClickedOpen{destination:None,deadline:now+Duration::from_secs(5),source,task,owner:None});
        }
        true
    }
    fn take_open(&mut self,v:&ViewSummary,now:Instant)->Option<(RowId,LocatedFile)> {
        if !self.open.as_ref().is_some_and(|open|open.live(now)) {self.open=None;return None;}
        if self.failed||!self.matches(v)||matches!(v.state,LoadState::Cancelled|LoadState::Failed(_)) {self.open=None;return None;}
        if !self.acknowledged(v.selection_revision) {return None;}
        let (_,row)=self.ack?;
        // The ACK row may replace a provisional RowId, but never its identity.
        let exact=v.selected==1&&v.primary.as_ref().is_some_and(|(id,e)|*id==row&&e.file==self.entry.file);
        self.open=None;
        exact.then(||(row,self.entry.file.clone()))
    }
    fn matches_scope(&self,ticket:Ticket,query:u64)->bool {self.ticket==ticket&&self.query==query}
    pub fn matches(&self,v:&ViewSummary)->bool {self.matches_scope(v.ticket,v.query_generation)}
    fn acknowledged(&self,selection_revision:u64)->bool {
        self.ack.is_some_and(|(ack,_)|selection_revision.wrapping_sub(ack)<=u64::MAX/2)
    }
    fn receive(&mut self){
        if self.ack.is_some()||self.deferred||self.failed{return;}
        match self.reply.try_recv(){
            Ok(Ok(Some(ack)))=>self.ack=Some(ack),Ok(Ok(None))=>self.deferred=true,
            Ok(Err(_))|Err(TryRecvError::Disconnected)=>self.failed=true,Err(TryRecvError::Empty)=>{},
        }
    }
    pub fn paint(&self,v:&ViewSummary,file:&LocatedFile)->Option<bool>{
        self.matches(v).then_some(self.entry.file==*file)
    }
}
impl crate::Browser {
    pub(crate) fn selection_intent_started(&mut self) {
        // Revoke Properties immediately on intent, before actor selection ACK.
        self.properties_requests.revoke();
        if self.properties.take().is_some() {self.properties_focus_return=true;}
        self.directory_marquee.selection_intent();
        let tab=&mut self.tabs[self.active];
        tab.source_intent.cancel();tab.source_intent=fm_contracts::Cancel::default();
        tab.sibling_reveal=None;
        tab.click_intent=None;tab.sibling_restore=None;tab.sibling_restore_ack=None;tab.sibling_restore_wait_view=false;
    }

    pub(crate) fn selection_intent_pending(&self)->bool {
        let tab=&self.tabs[self.active];
        tab.click_intent.is_some() || tab.sibling_restore.is_some() || tab.sibling_restore_ack.is_some() || tab.sibling_restore_wait_view
    }
    pub(crate) fn directory_source_claim(&self)->crate::host_collection::bridge::DropClaim {
        let intent=if self.selection_intent_pending(){let cancelled=fm_contracts::Cancel::default();cancelled.cancel();cancelled}else{self.tabs[self.active].source_intent.clone()};
        crate::host_collection::bridge::DropClaim::bound(self.tabs[self.active].task.clone(),intent)
    }
    pub(crate) fn cancel_deferred_clicked_open(&mut self,cx:&mut gpui::Context<Self>) {
        let sessions=self.tabs.iter().map(|tab|tab.session.id).collect::<Vec<_>>();
        self.operations.update(cx,|hub,_|{for session in sessions {hub.navigation_intents.cancel_new_tab(session);}});
        for tab in &mut self.tabs {if let Some(intent)=&mut tab.click_intent {intent.open=None;}}
    }
    pub(crate) fn repeated_deferred_open(&mut self,key:fm_contracts::item_interaction::ItemKey,file:&LocatedFile,
        count:usize,modifiers:fm_contracts::item_interaction::SelectionModifiers,cx:&gpui::Context<Self>)->bool {
        let owner=self.session_window.map(|window|(cx.entity_id().as_u64(),window.window_id().as_u64()));
        self.tabs[self.active].click_intent.as_mut().is_some_and(|p|p.admit_repeat(key,file,count,modifiers,owner,Instant::now()))
    }
    pub(crate) fn opens_directory_in_place(&self, row: &fm_contracts::DirectoryRow, cx: &gpui::App) -> bool {
        let tab = &self.tabs[self.active];
        let policy = self.preferences.read(cx).prefs.workspace.navigation;
        self.is_primary && row.available && row.id.0 > 0 && row.entry.is_dir && !row.entry.is_link
            && row.entry.file.id.volume != 0 && row.entry.file.id.object != 0
            && tab.kind == crate::TabKind::Directory && tab.options.query.is_none() && tab.options.search.is_none()
            && policy.open_destination(None, true) == fm_settings::workspace_policy::OpenTarget::CurrentTab
    }

    pub(crate) fn open_clicked_item(&mut self,index:usize,key:fm_contracts::item_interaction::ItemKey,double_click:bool,cx:&mut gpui::Context<Self>) {
        if self.interaction_key(index)!=Some(key) {return;}
        let Some(row)=self.row(index).filter(|row|row.available).cloned() else{return;};
        if !self.is_primary {
            self.open_quick_result(row.id,row.entry.file,cx);
            return;
        }
        if double_click && self.opens_directory_in_place(&row, cx) {
            // The destination's directory open checks the captured ID while opening it.
            // Its navigation is independent of the first click's selection receipt.
            self.route_verified_directory(self.active, row.entry.file,
                Some(fm_settings::workspace_policy::OpenTarget::CurrentTab), cx);
            return;
        }
        let owner=self.session_window.map(|window|(cx.entity_id().as_u64(),window.window_id().as_u64()));
        let tab=&mut self.tabs[self.active];
        if let Some(intent)=&mut tab.click_intent {
            let Some(owner)=owner else {return;};
            // Only this explicit clicked object can wait. Selection-wide actions
            // continue through capture_action's unchanged fail-closed gate.
            if intent.arm_open(key,&row.entry.file,tab.source_intent.clone(),tab.task.clone(),Instant::now()) {
                if let Some(open)=&mut intent.open {open.owner.get_or_insert(owner);}
            }
            return;
        }
        self.system_command(SystemCommand::Open,CommandOrigin::List,Some(row.id),cx);
    }
    pub(crate) fn queue_clicked_new_tab(&mut self,index:usize,key:fm_contracts::item_interaction::ItemKey,cx:&mut gpui::Context<Self>){
        if self.interaction_key(index)!=Some(key){return;}
        let Some(row)=self.row(index).filter(|r|r.available&&r.entry.is_dir&&!r.entry.is_link).cloned()else{return;};
        let Some(owner)=self.session_window.map(|w|(cx.entity_id().as_u64(),w.window_id().as_u64()))else{return;};
        let destination = self.clicked_new_tab_destination(cx);
        let tab=&mut self.tabs[self.active];
        if let Some(pending)=&mut tab.click_intent {
            if pending.arm_open(key,&row.entry.file,tab.source_intent.clone(),tab.task.clone(),Instant::now()){
                if let Some(open)=&mut pending.open {
                    open.owner = Some(owner);
                    open.destination = Some(destination);
                }
            }
        }else{self.operation_error("Directory selection could not be confirmed; no new tab was created".into(),cx);}
    }
    pub(crate) fn clicked_new_tab_destination(&self, cx: &gpui::App) -> NewTabDestination {
        crate::workspace_host::clicked_folder_tab_target(self, cx)
            .map_or(NewTabDestination::TopLevel, NewTabDestination::Pane)
    }

    pub(crate) fn open_middle_clicked_folder(
        &mut self, index: usize, key: fm_contracts::item_interaction::ItemKey,
        event: &gpui::MouseDownEvent, cx: &mut gpui::Context<Self>,
    ) -> bool {
        if !self.is_primary || event.modifiers.modified() || cx.has_active_drag()
            || self.operation_decision_open(cx) || self.file_context_requested()
            || self.view_menu.open || self.approved_chrome.has_popup()
            || self.interaction_key(index) != Some(key)
        {
            return false;
        }
        let tab = &self.tabs[self.active];
        if !matches!(tab.kind, TabKind::Directory | TabKind::Search) {
            return false;
        }
        let Some(row) = self.row(index).filter(|r| r.available && r.entry.is_dir && !r.entry.is_link) else {
            return false;
        };
        let (id, file) = (row.id, row.entry.file.clone());
        let ordinary_directory = tab.kind == TabKind::Directory
            && tab.options.query.is_none() && tab.options.search.is_none()
            && file.id.volume != 0 && file.id.object != 0;
        self.item_interaction.cancel_context();
        if ordinary_directory {
            self.select_model(index, gpui::Modifiers::default(), cx);
            self.queue_clicked_new_tab(index, key, cx);
        } else {
            self.capture_clicked_new_tab(id, file, self.clicked_new_tab_destination(cx), cx);
        }
        true
    }
    fn capture_clicked_new_tab(&mut self,row:RowId,file:LocatedFile,destination:NewTabDestination,cx:&mut gpui::Context<Self>){
        let Some(owner)=self.session_window.map(|w|(cx.entity_id().as_u64(),w.window_id().as_u64()))else{return;};
        let tab=&self.tabs[self.active];let session=tab.session.id;
        let source=tab.source_intent.clone();let task=tab.task.clone();let request=crate::next();
        self.capture_action(crate::CapturedAction::System(SystemRequest{schema:SYSTEM_COMMAND_SCHEMA,id:request,origin:CommandOrigin::List,session,command:SystemCommand::Open,files:vec![]},Some(row),None),cx);
        self.operations.update(cx,|hub,_|hub.navigation_intents.mark_new_tab(session,request,file,owner,source,task,destination));
    }
    pub(crate) fn open_verified_clicked_tab(
        &mut self, session: u64, file: LocatedFile, destination: NewTabDestination, cx: &mut gpui::Context<Self>,
    ) {
        let tab = &self.tabs[self.active];
        if tab.session.id != session {
            return;
        }
        match destination {
            NewTabDestination::Pane(target) => crate::workspace_host::open_verified_folder_tab(
                self, target, fm_application::input_path::Target { directory: file, selected: None }, cx,
            ),
            NewTabDestination::TopLevel => {
                let task = tab.task.clone();
                let selection = tab.source_intent.clone();
                let directory = file.clone();
                if crate::workspace_host::route_outer_page(self, cx, move |owner, cx| {
                    if !task.is_cancelled() && !selection.is_cancelled() {
                        owner.route_verified_directory(owner.active, directory,
                            Some(fm_settings::workspace_policy::OpenTarget::NewTab), cx);
                    }
                }) {
                    return;
                }
                self.begin_verified_new_tab(session, fm_application::input_path::Target { directory: file, selected: None }, cx);
            }
        }
    }
    pub(crate) fn poll_click_intents(&mut self,cx:&mut gpui::Context<Self>)->bool {
        let mut changed=false;
        let mut ready=None;
        let owner=self.session_window.map(|window|(cx.entity_id().as_u64(),window.window_id().as_u64()));
        for index in 0..self.tabs.len() {
            let tab=&mut self.tabs[index];
            let Some(mut intent)=tab.click_intent.take() else {continue;};
            intent.receive();
            if index!=self.active || intent.open.as_ref().is_some_and(|open|open.owner.is_none()||open.owner!=owner) {intent.open=None;}
            if intent.open.as_ref().is_some_and(|open|!open.live(Instant::now())) {intent.open=None;}
            let valid=tab.primary.as_ref().is_some_and(|(_,file)|*file==intent.entry.file)&&tab.directory_projection_current()&&tab.view.as_ref().is_some_and(|v|intent.matches(v));
            let terminal=tab.view.as_ref().is_some_and(|v|matches!(v.state,LoadState::Complete|LoadState::Empty|LoadState::Partial(_)));
            if valid&&intent.deferred&&terminal&&!intent.retried {
                let(reply,rx)=std::sync::mpsc::sync_channel(1);
                let command=crate::DirectoryCommand::SelectVisibleRow{
                    ticket:intent.ticket,query_generation:intent.query,row:intent.row,expected:intent.entry.file.clone(),provisional_epoch:intent.provisional_epoch,reply};
                let result=self.send_directory_command(command,cx);
                intent.retried=true;intent.deferred=false;intent.reply=rx;
                if result.is_err(){intent.failed=true;}
            }
            let tab=&mut self.tabs[index];
            let settled=tab.view.as_ref().is_some_and(|v|intent.acknowledged(v.selection_revision));
            let failed_state=tab.view.as_ref().is_some_and(|v|matches!(v.state,LoadState::Cancelled|LoadState::Failed(_)));
            if valid&&!intent.failed&&!failed_state&&settled&&index==self.active {
                if let Some(v)=&tab.view {let destination=intent.open.as_ref().and_then(|open|open.destination);
                    ready=intent.take_open(v,Instant::now()).map(|(row,file)|(tab.session.id,v.ticket,v.query_generation,row,file,destination));}
            }
            if !valid||intent.failed||settled||failed_state||(intent.retried&&intent.deferred) {
                if let Some(v)=&tab.view {
                    tab.primary=v.primary.as_ref().map(|(id,e)|(*id,e.file.clone()));
                    tab.panes.inspector_entry=v.primary.as_ref().map(|(_,e)|e.clone());
                    if !tab.keep_anchor {tab.anchor=tab.primary.as_ref().map(|(id,_)|*id);}
                }
                changed=true;
            } else {tab.click_intent=Some(intent);}
        }
        if let Some((session,ticket,query,row,file,destination))=ready {
            let tab=&self.tabs[self.active];
            let exact=tab.session.id==session&&tab.directory_projection_current()
                &&tab.view.as_ref().is_some_and(|v|v.ticket==ticket&&v.query_generation==query)
                &&tab.view.as_ref().is_some_and(|v|v.primary.as_ref().is_some_and(|(id,e)|*id==row&&e.file==file));
            if exact {if let Some(destination)=destination {self.capture_clicked_new_tab(row,file,destination,cx);}else{self.system_command(SystemCommand::Open,CommandOrigin::List,Some(row),cx);}}
        }
        changed
    }
}

/// Both file and folder selections resolve to their containing directory.
/// Root/same-level and out-of-root paths do not initiate a new navigation.
pub(crate) fn sibling_scope(root:&std::path::Path,selected:&std::path::Path)->Option<std::path::PathBuf>{
    let parent=selected.parent()?;
    (parent!=root&&parent.starts_with(root)).then(||parent.to_path_buf())
}
#[cfg(test)] mod tests {
    use super::*;use std::path::Path;
    #[test] fn file_and_folder_switch_to_siblings_not_selected_folder_contents(){
        let root=Path::new("C:/owned/root");
        for selected in ["C:/owned/root/parent/picture.png","C:/owned/root/parent/folder"] {
            assert_eq!(sibling_scope(root,Path::new(selected)),Some("C:/owned/root/parent".into()));
        }
    }
    #[test] fn same_level_root_and_foreign_selection_do_not_navigate(){
        let root=Path::new("C:/owned/root");
        for selected in ["C:/owned/root/image.png","C:/owned/root","C:/elsewhere/image.png"] {assert_eq!(sibling_scope(root,Path::new(selected)),None);}
    }
}

#[cfg(test)] mod acknowledgement_tests {
 use super::*;
 fn ticket()->Ticket{Ticket{session:7,lane:Lane::Directory,generation:3}}
 fn entry()->Entry{Entry{file:LocatedFile{id:FileId{volume:1,object:2},path:"C:/owned/picture.png".into()},name:"picture.png".into(),is_dir:false,is_link:false,size:1,modified_ms:1,details:EntryDetails{verification:EntryVerification::HandleVerified,created_ms:None,accessed_ms:None,attributes:None}}}
 fn pending()->(std::sync::mpsc::SyncSender<Reply>,Pending){let(tx,rx)=std::sync::mpsc::sync_channel(1);(tx,Pending::new(ticket(),0,RowId(5),entry(),None,rx))}
 #[test]fn queued_old_view_cannot_complete_a_click_without_its_own_ack(){let(tx,mut p)=pending();p.receive();assert!(!p.acknowledged(99));tx.send(Ok(Some((11,RowId(5))))).unwrap();p.receive();assert!(!p.acknowledged(10));assert!(p.acknowledged(11));assert!(p.acknowledged(12));}
 #[test]fn successive_clicks_never_consume_previous_click_ack(){let(old_tx,old)=pending();let(tx,mut newest)=pending();drop(old);assert!(old_tx.send(Ok(Some((8,RowId(5))))).is_err());newest.receive();assert!(!newest.acknowledged(8));tx.send(Ok(Some((9,RowId(6))))).unwrap();newest.receive();assert!(!newest.acknowledged(8));assert!(newest.acknowledged(9));}
 #[test]fn cancellation_disconnect_and_navigation_revoke_feedback(){let(tx,mut p)=pending();assert!(!p.matches_scope(Ticket{generation:4,..ticket()},0));assert!(!p.matches_scope(ticket(),1));drop(tx);p.receive();assert!(p.failed);let(tx,p)=pending();drop(p);assert!(tx.send(Ok(Some((4,RowId(5))))).is_err());}
 #[test]fn explicit_deferred_is_not_an_ack_or_a_polling_retry(){let(tx,mut p)=pending();tx.send(Ok(None)).unwrap();p.receive();assert!(p.deferred);assert!(!p.acknowledged(100));for _ in 0..100{p.receive();}assert!(p.deferred&&!p.retried&&!p.failed);}
 #[test]fn wrapped_ack_requires_the_matching_or_newer_view(){let(tx,mut p)=pending();tx.send(Ok(Some((u64::MAX,RowId(5))))).unwrap();p.receive();assert!(!p.acknowledged(u64::MAX-1));assert!(p.acknowledged(u64::MAX));assert!(p.acknowledged(0));}
}

impl crate::Browser {
    /// Reuse the existing native-verified memory restore and scroll ownership path.
    /// This one-shot intent is bound to the destination ticket, not a future folder.
    pub(crate) fn poll_sibling_restore(&mut self,cx:&mut gpui::Context<Self>) {
        for index in 0..self.tabs.len() {
            let tab=&mut self.tabs[index];
            let Some((ticket,selected))=tab.sibling_restore.take() else {continue;};
            if tab.directory_ticket!=Some(ticket)||tab.query_generation!=0||tab.options.query.is_some()||tab.options.search.is_some(){continue;}
            // Do not race saved expansion/viewport restore. User interaction can
            // cancel this pending intent through the existing sibling gate.
            // Navigation selection must follow the automatic initial tree expansion.
            // tick polls this before apply_initial_recursive; the old complete View
            // can still be visible while the submitted expansion is Loading.
            if tree_restore_gate::wait(tab.initial_recursive_depth.is_some(),matches!(tab.session.state,LoadState::Loading))
                || !tab.memory_loaded || tab.memory_pending.is_some() || tab.scroll_restore.is_some() {
                tab.sibling_restore=Some((ticket,selected));continue;
            }
            let Some(view)=&tab.view else {tab.sibling_restore=Some((ticket,selected));continue;};
            if view.ticket!=ticket {tab.sibling_restore=Some((ticket,selected));continue;}
            if view.primary.as_ref().is_some_and(|(_, entry)| entry.file == selected) { continue; }
            if matches!(view.state,LoadState::Loading) {tab.sibling_restore=Some((ticket,selected));continue;}
            if !matches!(view.state,LoadState::Complete|LoadState::Empty|LoadState::Partial(_)){continue;}
            let Some(root)=view.root_file.as_ref().filter(|root|selected.path.parent()==Some(root.path.as_path()))else{continue;};
            // Selection and scroll anchor are independent. Prefer the exact
            // live viewport captured before entering the child, not an older
            // asynchronously saved session snapshot and never child-at-top.
            let snapshot=tab.return_viewports.iter().rev().find(|saved|saved.root==*root);
            let top=snapshot.map_or(tab.top,|saved|saved.top);
            let anchor=snapshot.and_then(|saved|saved.anchor.clone())
                .or_else(||tab.cache.get(&top).map(|row|row.entry.file.clone()));
            let ratio=snapshot.map_or_else(||(tab.fractional_offset/tab.geometry.band_height).clamp(0.,0.999999),|saved|saved.ratio);
            let memory=returned_child_memory(root.clone(),tab.options.clone(),selected,anchor,top,ratio);
            let request=crate::next();
            if self.send_directory_command(crate::DirectoryCommand::RestoreSelectionMemory{ticket,request,memory},cx).is_ok(){
                let tab=&mut self.tabs[index];
                let projection=crate::session_memory::Projection::new(ticket,tab.query_generation);
                tab.scroll_restore=Some(crate::session_memory::ScrollRestore::new(projection,request,ratio,tab.viewport_control));
                tab.sibling_restore_ack=Some((ticket,request));
            }
        }
    }
}

impl crate::Browser {
    pub(crate) fn sibling_memory_restored(&mut self,ticket:Ticket,request:u64,result:&Result<MemoryRestoreSummary,String>)->bool {
        let Some(tab)=self.tabs.iter_mut().find(|tab|tab.sibling_restore_ack==Some((ticket,request)))else{return false;};
        tab.sibling_restore_ack=None;
        if tab.directory_ticket!=Some(ticket)||tab.query_generation!=0{return true;}
        if result.is_ok(){
            tab.sibling_restore_wait_view=true;
            let projection=crate::session_memory::Projection::new(ticket,tab.query_generation);
            if let Some(scroll)=&mut tab.scroll_restore {scroll.acknowledge(projection,request);}
        }else{tab.scroll_restore=None;tab.sibling_reveal=None;}
        true
    }
}

#[cfg(test)] mod clicked_open_tests {
 use super::*;
 use fm_contracts::item_interaction::ItemKey;
 fn entry()->Entry {Entry{file:LocatedFile{id:FileId{volume:1,object:2},path:"C:/owned/folder".into()},name:"folder".into(),is_dir:true,is_link:false,size:0,modified_ms:1,details:EntryDetails{verification:EntryVerification::HandleVerified,created_ms:None,accessed_ms:None,attributes:None}}}
 fn ticket()->Ticket {Ticket{session:7,lane:Lane::Directory,generation:3}}
 fn key(row:RowId)->ItemKey {ItemKey{ticket:ticket(),query_generation:0,row,file:entry().file.id}}
 fn view(row:RowId,revision:u64)->ViewSummary {ViewSummary{cache_epoch:1,selection_revision:revision,memory_revision:0,cached_rows:vec![],metadata:Default::default(),selection_size:Default::default(),ticket:ticket(),revision:9,query_generation:0,root:RowId(1),root_file:None,rows:1,total:1,selected:1,state:LoadState::Complete,issues:0,unknown:0,anchor_index:0,preview_changed:false,primary:Some((row,entry())),primary_index:Some(0)}}
 fn pending(row:RowId)->(std::sync::mpsc::SyncSender<Reply>,Pending,Cancel,Cancel,Instant) {
  let(tx,rx)=std::sync::mpsc::sync_channel(1);let now=Instant::now();let source=Cancel::default();let task=Cancel::default();
  let mut p=Pending::new(ticket(),0,row,entry(),Some(9),rx);assert!(p.arm_open(key(row),&entry().file,source.clone(),task.clone(),now));(tx,p,source,task,now)
 }
 #[test] fn clicked_open_ack_before_view_waits_then_consumes_once(){let(tx,mut p,_,_,now)=pending(RowId(5));tx.send(Ok(Some((11,RowId(5))))).unwrap();p.receive();assert!(p.take_open(&view(RowId(5),10),now).is_none());assert_eq!(p.take_open(&view(RowId(5),11),now).unwrap().0,RowId(5));assert!(p.take_open(&view(RowId(5),12),now).is_none());}
 #[test] fn clicked_open_view_before_ack_waits(){let(tx,mut p,_,_,now)=pending(RowId(5));assert!(p.take_open(&view(RowId(5),11),now).is_none());tx.send(Ok(Some((11,RowId(5))))).unwrap();p.receive();assert!(p.take_open(&view(RowId(5),11),now).is_some());}
 #[test] fn clicked_open_provisional_maps_only_same_complete_identity(){let(tx,mut p,_,_,now)=pending(RowId(-1));tx.send(Ok(Some((11,RowId(90))))).unwrap();p.receive();assert_eq!(p.take_open(&view(RowId(90),11),now).unwrap(),(RowId(90),entry().file));}
 #[test] fn clicked_open_rejects_same_row_replaced_id_or_path(){for path in [false,true]{let(tx,mut p,_,_,now)=pending(RowId(-1));tx.send(Ok(Some((11,RowId(90))))).unwrap();p.receive();let mut v=view(RowId(90),11);let file=&mut v.primary.as_mut().unwrap().1.file;if path {file.path="C:/owned/other".into();}else{file.id.object+=1;}assert!(p.take_open(&v,now).is_none());}}
 #[test] fn clicked_open_duplicate_arm_does_not_extend_deadline(){let(tx,mut p,source,task,now)=pending(RowId(5));assert!(p.arm_open(key(RowId(5)),&entry().file,source,task,now+Duration::from_secs(4)));tx.send(Ok(Some((11,RowId(5))))).unwrap();p.receive();assert!(p.take_open(&view(RowId(5),11),now+Duration::from_secs(5)).is_none());}
 #[test] fn clicked_open_source_or_closed_task_cancellation_is_final(){for close in [false,true]{let(tx,mut p,source,task,now)=pending(RowId(5));if close{task.cancel();}else{source.cancel();}tx.send(Ok(Some((11,RowId(5))))).unwrap();p.receive();assert!(p.take_open(&view(RowId(5),11),now).is_none());}}
 #[test] fn clicked_open_query_or_navigation_never_retargets(){for query in [false,true]{let(tx,mut p,_,_,now)=pending(RowId(5));tx.send(Ok(Some((11,RowId(5))))).unwrap();p.receive();let mut v=view(RowId(5),11);if query {v.query_generation=1;}else{v.ticket.generation+=1;}assert!(p.take_open(&v,now).is_none());}}
 #[test] fn clicked_open_error_and_disconnected_ack_never_open(){for error in [false,true]{let(tx,mut p,_,_,now)=pending(RowId(5));if error{tx.send(Err("replaced".into())).unwrap();}drop(tx);p.receive();assert!(p.take_open(&view(RowId(5),11),now).is_none());}}
 #[test] fn clicked_open_new_click_cannot_consume_old_ack(){let(tx,old,_,_,_)=pending(RowId(5));drop(old);assert!(tx.send(Ok(Some((11,RowId(5))))).is_err());let(_,mut new,_,_,now)=pending(RowId(6));assert!(new.take_open(&view(RowId(5),11),now).is_none());}
 #[test] fn clicked_open_leave_cancel_does_not_rearm_or_clear_selection_ack(){let(tx,mut p,source,task,now)=pending(RowId(5));p.open=None;assert!(p.arm_open(key(RowId(5)),&entry().file,source,task,now));tx.send(Ok(Some((11,RowId(5))))).unwrap();p.receive();assert!(p.acknowledged(11));assert!(p.take_open(&view(RowId(5),11),now).is_none());}
 #[test] fn clicked_open_wrong_key_cannot_arm(){let(tx,rx)=std::sync::mpsc::sync_channel(1);let mut p=Pending::new(ticket(),0,RowId(5),entry(),None,rx);assert!(!p.arm_open(key(RowId(6)),&entry().file,Cancel::default(),Cancel::default(),Instant::now()));drop(tx);assert!(!p.open_requested);}
 fn no_mods()->fm_contracts::item_interaction::SelectionModifiers {fm_contracts::item_interaction::SelectionModifiers{control:false,shift:false,alt:false,command:false}}
 #[test] fn repeat_handler_each_modifier_cancels_open_and_does_not_suppress_selection(){
  for which in 0..4 {let(tx,mut p,_,_,now)=pending(RowId(5));p.open.as_mut().unwrap().owner=Some((7,70));
   let mut mods=no_mods();match which{0=>mods.control=true,1=>mods.shift=true,2=>mods.alt=true,_=>mods.command=true};
   assert!(!p.admit_repeat(key(RowId(5)),&entry().file,3,mods,Some((7,70)),now));
   tx.send(Ok(Some((11,RowId(5))))).unwrap();p.receive();assert!(p.take_open(&view(RowId(5),11),now).is_none());
  }
 }
 #[test] fn repeat_handler_live_same_target_preserves_once_and_repeated_arm_has_no_new_budget(){
  let(tx,mut p,source,task,now)=pending(RowId(5));p.open.as_mut().unwrap().owner=Some((7,70));let deadline=p.open.as_ref().unwrap().deadline;
  for count in [3,4,5]{assert!(p.admit_repeat(key(RowId(5)),&entry().file,count,no_mods(),Some((7,70)),now));}
  assert!(p.arm_open(key(RowId(5)),&entry().file,source,task,now+Duration::from_secs(1)));assert_eq!(p.open.as_ref().unwrap().deadline,deadline);
  tx.send(Ok(Some((11,RowId(5))))).unwrap();p.receive();assert!(p.take_open(&view(RowId(5),11),now).is_some());assert!(p.take_open(&view(RowId(5),11),now).is_none());
 }
 #[test] fn repeat_handler_expired_cancelled_or_missing_open_never_swallows_click(){
  for state in 0..3 {let(_,mut p,source,_,now)=pending(RowId(5));p.open.as_mut().unwrap().owner=Some((7,70));
   let when=if state==0 {now+Duration::from_secs(5)}else{now};if state==1 {source.cancel();}if state==2 {p.open=None;}
   assert!(!p.admit_repeat(key(RowId(5)),&entry().file,3,no_mods(),Some((7,70)),when));assert!(p.open.is_none());
  }
 }
 #[test] fn repeat_handler_other_target_scope_or_owner_cancels_instead_of_suppressing(){
  for state in 0..6 {let(_,mut p,_,_,now)=pending(RowId(5));p.open.as_mut().unwrap().owner=Some((7,70));let mut k=key(RowId(5));let mut file=entry().file;let mut owner=Some((7,70));
   match state {0=>k.row=RowId(6),1=>k.ticket.session+=1,2=>k.query_generation+=1,3=>owner=Some((8,70)),4=>owner=Some((7,80)),_=>file.path="C:/owned/replaced".into()};
   assert!(!p.admit_repeat(k,&file,3,no_mods(),owner,now));assert!(p.open.is_none());
  }
 }
 #[test] fn repeat_handler_new_single_click_restarts_same_target_gesture_without_replaying_old_open(){
  let(_,mut p,source,task,now)=pending(RowId(5));p.open.as_mut().unwrap().owner=Some((7,70));
  assert!(!p.admit_repeat(key(RowId(5)),&entry().file,1,no_mods(),Some((7,70)),now));assert!(p.open.is_none());
  assert!(!p.admit_repeat(key(RowId(5)),&entry().file,2,no_mods(),Some((7,70)),now));
  assert!(p.arm_open(key(RowId(5)),&entry().file,source,task,now));assert!(p.open.is_some());
 }

}

#[cfg(test)] mod clicked_open_owner_tests {
 use super::*;
 #[test] fn queued_open_owner_does_not_follow_transferred_tab(){
  let mut open=ClickedOpen{destination:None,deadline:Instant::now()+Duration::from_secs(5),source:Cancel::default(),task:Cancel::default(),owner:None};
  assert_ne!(open.owner,Some((7,70)));open.owner.get_or_insert((7,70));open.owner.get_or_insert((8,70));
  assert_eq!(open.owner,Some((7,70)));assert_ne!(open.owner,Some((8,70)));
  // Whole Browser/panel keeps entity but changes generational WindowId.
  assert_ne!(open.owner,Some((7,80)));
 }
}

#[cfg(test)] mod new_tab_destination_tests {
 use super::*;
 #[test]fn pending_new_tab_waits_for_own_ack_and_exact_view(){
  let (tx,rx)=std::sync::mpsc::sync_channel(1);let ticket=Ticket{session:7,lane:Lane::Directory,generation:3};
  let e=Entry{file:LocatedFile{id:FileId{volume:1,object:2},path:"C:/owned/folder".into()},name:"folder".into(),is_dir:true,is_link:false,size:0,modified_ms:1,details:EntryDetails{verification:EntryVerification::HandleVerified,created_ms:None,accessed_ms:None,attributes:None}};
  let mut p=Pending::new(ticket,0,RowId(5),e.clone(),None,rx);let key=fm_contracts::item_interaction::ItemKey{ticket,query_generation:0,row:RowId(5),file:e.file.id};
  let destination=NewTabDestination::Pane(crate::workspace_host::FolderTabTarget{session:3,slot:1});
  assert!(p.arm_open(key,&e.file,Cancel::default(),Cancel::default(),Instant::now()));p.open.as_mut().unwrap().destination=Some(destination);
  assert!(!p.acknowledged(100));tx.send(Ok(Some((9,RowId(5))))).unwrap();p.receive();assert!(p.acknowledged(9));assert_eq!(p.open.as_ref().unwrap().destination,Some(destination));
 }
}

// Selection and viewport identity must remain independent on parent return.
pub(super) fn returned_child_memory(root:LocatedFile,options:ViewOptions,selected:LocatedFile,
    anchor:Option<LocatedFile>,top:usize,ratio:f32)->ViewMemory {
    ViewMemory {schema:VIEW_MEMORY_SCHEMA,root,options,query_scope:None,
        selected:vec![selected.clone()],expanded:vec![],parents:vec![],primary:Some(selected),anchor,
        anchor_index:top,fractional_ratio:if ratio.is_finite(){ratio.clamp(0.,0.999999)}else{0.},state:LoadState::Complete}
}
#[cfg(test)] mod return_parent_viewport_tests {
    use super::*;
    fn file(n:u64)->LocatedFile {LocatedFile{id:FileId{volume:1,object:n},path:format!("C:/fixture/{n}").into()}}
    #[test] fn child_selection_does_not_replace_the_saved_viewport_anchor(){
        let child=file(8);let top=file(4);
        let m=returned_child_memory(file(1),ViewOptions::default(),child.clone(),Some(top.clone()),127,0.625);
        assert_eq!(m.selected,vec![child.clone()]);assert_eq!(m.primary,Some(child));
        assert_eq!(m.anchor,Some(top));assert_eq!(m.anchor_index,127);assert_eq!(m.fractional_ratio,0.625);
    }
    #[test] fn absent_cached_anchor_keeps_saved_index_instead_of_child_at_top(){
        let m=returned_child_memory(file(1),ViewOptions::default(),file(8),None,900,f32::NAN);
        assert!(m.anchor.is_none());assert_eq!(m.anchor_index,900);assert_eq!(m.fractional_ratio,0.);
    }
}

// Explicit file-location intent only; ordinary Up/Back never arms this path.
fn nearest_visible_offset(current:f32,start:f32,size:f32,viewport:f32)->f32 {
    if !current.is_finite()||!start.is_finite()||!size.is_finite()||!viewport.is_finite()||viewport<=0.||size<=0. {return current;}
    if start<current {start.max(0.)}
    else if start+size>current+viewport {(start+size-viewport).min(start).max(0.)}
    else {current}
}
impl crate::Browser {
    pub(crate) fn poll_sibling_reveal(&mut self,cx:&mut gpui::Context<Self>){
        let tab=&mut self.tabs[self.active];
        let Some((ticket,file))=tab.sibling_reveal.clone()else{return;};
        let projection=crate::session_memory::Projection::new(ticket,0);
        if tab.directory_ticket!=Some(ticket)||tab.query_generation!=0||tab.viewport_control==Some(projection){tab.sibling_reveal=None;return;}
        if tab.sibling_restore.is_some()||tab.sibling_restore_ack.is_some()||tab.sibling_restore_wait_view||tab.scroll_restore.is_some(){return;}
        let Some(view)=tab.view.as_ref().filter(|v|v.ticket==ticket)else{return;};
        if !view.primary.as_ref().is_some_and(|(_,entry)|entry.file==file){tab.sibling_reveal=None;return;}
        let Some(source)=view.primary_index else{tab.sibling_reveal=None;return;};
        // live_anchor also waits for deferred list geometry/viewport restoration.
        if tab.live_anchor().is_none(){return;}
        let rows=view.rows;let base=tab.scroll.0.borrow().base_handle.clone();
        let old=base.offset();let horizontal=tab.horizontal.offset();
        let height=f32::from(base.bounds().size.height);
        if height<=0.||tab.geometry.viewport_width<=0.{return;}
        let x=(-f32::from(horizontal.x)).max(0.);let y=(-f32::from(old.y)).max(0.);
        let next_y=nearest_visible_offset(y,tab.geometry.offset_for(source,0.),tab.geometry.band_height,height);
        let next_x=if tab.geometry.kind==crate::views::LayoutKind::List {tab.geometry.reveal_horizontal(x,source,rows)}else{x};
        tab.sibling_reveal=None;
        if (next_y-y).abs()>0.5||(next_x-x).abs()>0.5 {
            tab.take_viewport_control("explicit-input-nearest-reveal");
            base.set_offset(gpui::point(old.x,gpui::px(-next_y)));
            tab.horizontal.set_offset(gpui::point(gpui::px(-next_x),horizontal.y));
            tab.top=tab.geometry.source_at_offsets(next_x,next_y,rows);
            tab.fractional_offset=next_y.rem_euclid(tab.geometry.band_height);
            cx.notify();
        }
    }
}
#[cfg(test)] mod input_nearest_reveal_tests {
 use super::nearest_visible_offset as reveal;
 #[test]fn visible_input_target_does_not_move(){assert_eq!(reveal(200.,240.,32.,400.),200.);}
 #[test]fn below_viewport_moves_to_bottom_edge_not_top(){assert_eq!(reveal(200.,900.,32.,400.),532.);}
 #[test]fn above_viewport_moves_only_to_nearest_edge(){assert_eq!(reveal(500.,400.,32.,400.),400.);}
 #[test]fn invalid_geometry_does_not_jump(){assert_eq!(reveal(200.,900.,32.,0.),200.);}
}
