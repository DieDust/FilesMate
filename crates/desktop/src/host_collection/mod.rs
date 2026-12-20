//! Collection host adapters. Storage and file mutations stay in the existing shared owners.
pub mod bridge;
pub(super) mod drag;
mod render;
mod menu;
mod policy;
mod scroll;
use crate::*;
use std::{collections::BTreeMap,rc::Rc,cell::{RefCell,Cell}};
use fm_application::collection::{Collection,Controller,Key,Marquee};
use fm_settings::collection::Command;
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Target {
    ticket:Ticket,
    revision:u64,
    file:LocatedFile,
}
pub struct State {
    pub controller:Controller,
    pub open:bool,
    pub focus:FocusHandle,
    pub focus_pending:bool,
    entry: ui_style::PopupAnimation,
    pub scroll:UniformListScrollHandle,
    pub gesture:Option<(Marquee,Point<Pixels>)>,
    drag_plan: RefCell<Option<drag::DragPlan>>,
    pub bounds:Option<Bounds<Pixels>>,
    pub epoch:u64,
    pub pending:Option<u64>,
    visual:BTreeMap<u64,menu::Visual>,visual_revision:Option<u64>,visual_pending:Option<(u64,Cancel)>,
    menu_request:Option<menu::Request>,menu_bounds:Rc<RefCell<BTreeMap<u64,Bounds<Pixels>>>>,
    rail_bounds:Rc<Cell<Bounds<Pixels>>>,rail_grab:Rc<Cell<Option<f32>>>,
    menu_nonce:Option<u64>,menu_target:Option<u64>,menu_popup:Option<EntityId>,
    drop_pending:bool,
    session:Option<u64>,
}
impl Drop for State {fn drop(&mut self){if let Some((_,cancel))=&self.visual_pending{cancel.cancel();}}}
impl State {
    pub fn new(focus:FocusHandle)->Self {
        Self {controller:Controller::new(Collection::default()).expect("valid empty collection"),open:false,
            focus,focus_pending:false,entry:Default::default(),scroll:Default::default(),gesture:None,drag_plan:Default::default(),bounds:None,epoch:1,pending:None,drop_pending:false,session:None,visual:BTreeMap::new(),visual_revision:None,visual_pending:None,menu_request:None,menu_bounds:Default::default(),menu_nonce:None,menu_target:None,menu_popup:None,rail_bounds:Default::default(),rail_grab:Default::default()}
    }
    pub(crate) fn set_open(&mut self, open: bool, focus: bool) {
        if open && !self.open { self.entry.begin(); }
        self.open = open;
        self.focus_pending = focus;
    }
    pub fn order(&self)->Vec<u64>{self.controller.persisted().items.iter().map(|i|i.id).collect()}
    fn invalidate(&mut self){self.rail_grab.set(None);if let Some((_,cancel))=&self.visual_pending{cancel.cancel();}self.menu_nonce=None;self.menu_request=None;self.gesture=None;self.epoch=self.epoch.checked_add(1).expect("Collection host epoch exhausted");}
}
pub fn reconcile_receipts(changes:&[fm_application::LocationChange],cx:&mut App) {
    if changes.is_empty(){return;}
    let preferences=settings::entity(cx);
    let original=preferences.read(cx).prefs.collection.clone();
    if original.items.is_empty(){return;}
    match bridge::reconcile(&original,changes) {
        Ok(next) if next!=original=>{let _=preferences.update(cx,|s,cx|s.replace_collection(original.revision,next,cx));}
        Err(error)=>preferences.update(cx,|s,cx|{s.notice=format!("Collection receipt reconciliation failed: {error}");cx.notify();}),
        _=>{}
    }
}
impl Browser {
    fn collection_available(&self) -> bool {
        self.is_primary && matches!(self.tabs[self.active].kind, TabKind::Directory | TabKind::Search | TabKind::Recycle | TabKind::Space)
    }
    pub(super) fn sync_collection(&mut self,cx:&App) {
        let latest=&self.preferences.read(cx).prefs.collection;
        if self.collection.controller.persisted()!=latest {
            let latest = latest.clone();
            self.collection_dismiss_menu();self.collection.visual_revision=None;self.collection.visual.clear();
            self.collection.drag_plan.get_mut().take();
            self.collection.invalidate();
            if self.collection.controller.synchronize(&latest).is_err() {
                if let Ok(controller)=Controller::new(latest.clone()){self.collection.controller=controller;}
            }
        }
        let session=Some(self.tabs[self.active].session.id);
        if self.collection.session!=session {
            self.collection_dismiss_menu();
            self.collection.invalidate();self.collection.session=session;
        }
        if !self.collection_available() {self.collection_dismiss_menu();self.collection.set_open(false, false);self.collection.gesture=None;}
    }
    pub(super) fn toggle_collection(&mut self,cx:&mut Context<Self>) {
        self.sync_collection(cx);
        self.set_collection_popup(!self.collection.open, cx);
    }
    fn set_collection_popup(&mut self, open: bool, cx: &mut Context<Self>) {
        self.collection_dismiss_menu();
        self.collection.invalidate();
        self.collection.set_open(open, true);
        cx.notify();
    }
    fn collection_source(&self) -> Option<(Ticket, u64)> {
        let tab = &self.tabs[self.active];
        let view = tab.view.as_ref()?;
        if !matches!(tab.kind, TabKind::Directory | TabKind::Search)
            || tab.unavailable || tab.sleeping || tab.relocating
            || tab.directory_ticket != Some(view.ticket)
            || !tab.session.accepts(view.ticket)
        {
            return None;
        }
        Some((view.ticket, view.revision))
    }
    fn collection_target(&self)->Option<Target> {
        let tab=&self.tabs[self.active];let view=tab.view.as_ref()?;
        if tab.kind!=TabKind::Directory || tab.unavailable || tab.sleeping || tab.relocating
            || tab.directory_ticket!=Some(view.ticket) || !tab.session.accepts(view.ticket) {return None;}
        Some(Target{ticket:view.ticket,revision:view.revision,file:view.root_file.clone()?})
    }
    pub(super) fn collection_busy(&self,cx:&App)->bool {
        let hub=self.operations.read(cx);
        self.collection.pending.is_some() || hub.busy || hub.system_pending>0 || hub.recycle.is_busy()
            || hub.operation_ids_exhausted || hub.history.as_ref().is_some_and(|h|h.outcome_unknown)
            || fm_platform_windows::native_drag::is_active()
    }
    pub(super) fn collection_action_state(&self,key:&str,cx:&App)->ui_catalog::CommandState {
        let selected=!self.collection.controller.selection().selected.is_empty();
        let idle=self.collection.pending.is_none();
        let enabled=match key {
            "collection"=>self.collection_available(),
            "collection-add"=>idle && self.collection_source().is_some() && self.tabs[self.active].view.as_ref().is_some_and(|v|v.selected>0 && v.selected<=fm_settings::collection::ITEM_LIMIT),
            "collection-select-all"=>!self.collection.controller.persisted().items.is_empty(),
            "collection-remove"=>idle && selected,
            "collection-clear"=>idle && !self.collection.controller.persisted().items.is_empty(),
            "collection-copy"|"collection-move"=>selected && self.collection_target().is_some() && self.collection.controller.has_available_selection()
                && !self.collection_busy(cx),
            "collection-refresh"=>idle,
            "collection-close"=>true,
            "collection-more"=>self.collection.open && idle,
            _=>false,
        };
        ui_catalog::CommandState::enabled(enabled)
    }
    fn collection_commit(&mut self,expected:u64,next:Collection,cx:&mut Context<Self>)->bool {
        match self.preferences.update(cx,|s,cx|s.replace_collection(expected,next,cx)) {
            Ok(())=>{self.sync_collection(cx);cx.notify();true}
            Err(error)=>{self.operation_error(error,cx);false}
        }
    }
    pub(super) fn collect_selected(&mut self,cx:&mut Context<Self>) {
        if !self.chrome_action_enabled("collection-add",cx){return;}
        let Some((ticket, view_revision))=self.collection_source() else{return;};
        let revision=self.preferences.read(cx).prefs.collection.revision;
        self.capture_action(CapturedAction::Collection{ticket,view_revision,revision},cx);
    }
    pub(super) fn finish_collect(&mut self,ticket:Ticket,view_revision:u64,revision:u64,files:Vec<LocatedFile>,cx:&mut Context<Self>) {
        if !self.collection_source().is_some_and(|(t, rev)| t == ticket && rev == view_revision) {
            self.operation_error(fm_settings::localization::tr("目录选择已变化，未加入收纳").into(),cx);return;
        }
        self.add_collection_files(revision, files, cx);
    }
    pub(crate) fn collect_located_files(&mut self, files: Vec<LocatedFile>, cx: &mut Context<Self>) {
        if files.is_empty() || self.collection.pending.is_some() { return; }
        let revision = self.preferences.read(cx).prefs.collection.revision;
        self.add_collection_files(revision, files, cx);
    }
    fn add_collection_files(&mut self, revision: u64, files: Vec<LocatedFile>, cx: &mut Context<Self>) {
        let mut candidate = self.preferences.read(cx).prefs.collection.clone();
        match candidate.command(revision, Command::Add(files)) {
            Ok(change) => self.accept_collection_add(revision, candidate, change.ids.last().copied(), cx),
            Err(error) => self.operation_error(error, cx),
        }
    }
    fn accept_collection_add(&mut self, revision: u64, candidate: Collection, last: Option<u64>, cx: &mut Context<Self>) {
        let added = candidate.revision != revision;
        if !self.collection_commit(revision, candidate, cx) { return; }
        if self.collection_available() {
            self.collection.set_open(true, true);
            let items = &self.collection.controller.persisted().items;
            let index = if added { items.len().checked_sub(1) }
                else { last.and_then(|id| items.iter().position(|item| item.id == id)) };
            if let Some(index) = index {
                self.collection.scroll.scroll_to_item(index, ScrollStrategy::Bottom);
            }
        }
        let message = crate::operation_feedback_model::collection_confirmation(added);
        self.operation_notice(fm_settings::localization::tr(message).into(), cx);
        cx.notify();
    }
    // Keep the collection's selection separate from the active directory. The shared
    // system command handler checks file identities again before invoking the shell.
    fn collection_system(&mut self, command: SystemCommand, origin: CommandOrigin, cx: &mut Context<Self>) {
        self.sync_collection(cx);
        if !self.collection.open || self.collection.pending.is_some() { return; }
        let controller = &self.collection.controller;
        let selected = controller.selection().selected.len();
        if selected == 0 || (selected > 1 && command != SystemCommand::CopyPath) {
            let message = if selected == 0 { "请先选择文件" } else { "此操作只能选择一项" };
            self.operation_notice(fm_settings::localization::tr(message).into(), cx);
            return;
        }
        let Some(capture) = controller.capture(controller.persisted().revision)
            .ok().filter(|capture| capture.files.len() == selected) else {
            self.operation_notice(fm_settings::localization::tr("所选项目包含失效引用，请检查引用").into(), cx);
            return;
        };
        self.submit_captured_system(SystemRequest {
            schema: SYSTEM_COMMAND_SCHEMA, id: next(), origin, session: self.tabs[self.active].session.id,
            command, files: capture.files,
        }, cx);
    }
    fn remove_collection_references(&mut self,revision:u64,cx:&mut Context<Self>) {
        let ids=self.collection.controller.selection().selected.iter().copied().collect();
        self.apply_collection_reference_command(revision,Command::Remove(ids),cx);
    }
    fn apply_collection_reference_command(&mut self,revision:u64,command:Command,cx:&mut Context<Self>) {
        if self.collection.pending.is_some(){return;}
        let mut next=self.preferences.read(cx).prefs.collection.clone();
        match next.command(revision,command) {
            Ok(_)=>{self.collection_commit(revision,next,cx);}
            Err(error)=>self.operation_error(error,cx),
        }
    }
    fn clear_collection_selection(&mut self,cx:&mut Context<Self>) {
        if !self.collection.controller.selection().selected.is_empty() {
            self.collection_key(Key::Escape,Modifiers::default(),cx);
        }
    }
    pub(super) fn collection_click(&mut self,revision:u64,id:u64,modifiers:Modifiers,cx:&mut Context<Self>) {
        self.sync_collection(cx);
        let order=self.collection.order();
        let result=self.collection.controller.click(revision,&order,id,
            fm_application::collection::Modifiers{control:modifiers.control,shift:modifiers.shift});
        if let Err(error)=result {self.operation_error(error,cx);}
        self.collection.gesture=None;cx.notify();
    }
    fn collection_key(&mut self,key:Key,modifiers:Modifiers,cx:&mut Context<Self>) {
        self.sync_collection(cx);
        let order=self.collection.order();let revision=self.collection.controller.persisted().revision;
        if let Err(error)=self.collection.controller.key(revision,&order,key,
            fm_application::collection::Modifiers{control:modifiers.control,shift:modifiers.shift}) {
            self.operation_error(error,cx);
        }
        self.collection.gesture=None;
        if let Some(id)=self.collection.controller.selection().primary {
            if let Some(index)=order.iter().position(|value|*value==id) {
                let base=self.collection.scroll.0.borrow().base_handle.clone();
                let top=-f32::from(base.offset().y);let viewport=f32::from(base.bounds().size.height);
                let row=render::row_height(self.theme.read(cx));
                if index as f32*row<top {self.collection.scroll.scroll_to_item(index,ScrollStrategy::Top);}
                else if (index+1) as f32*row>top+viewport {self.collection.scroll.scroll_to_item(index,ScrollStrategy::Bottom);}
            }
        }
        cx.notify();
    }
    fn collection_start(&mut self,kind:OperationKind,clipboard:bool,origin:CommandOrigin,cx:&mut Context<Self>) {
        self.sync_collection(cx);
        if self.collection_busy(cx){self.operation_error(fm_settings::localization::tr("共享操作仍在运行，收纳操作未执行").into(),cx);return;}
        // Clipboard operations also work in a search tab, which has no transfer destination.
        let target = if clipboard { None } else {
            let Some(target) = self.collection_target() else { return; };
            Some(target)
        };
        let original=self.preferences.read(cx).prefs.collection.clone();
        let captured=match self.collection.controller.capture(original.revision) {
            Ok(value)=>value,Err(error)=>{self.operation_error(error,cx);return;}
        };
        let id=next();let epoch=self.collection.epoch;
        self.collection.pending=Some(id);
        let copy=original.clone();let capture=captured.clone();
        let destination=target.as_ref().map(|target|target.file.clone());
        let task=cx.background_executor().spawn(async move {
            if let Some(destination) = destination {
                bridge::prepare_transfer(&copy,&capture,&destination,kind,id,origin).map(Some)
            } else {
                Controller::new(copy)?.verify_capture(&capture)?;
                Ok(None)
            }
        });
        cx.spawn(async move |owner,cx| {
            let result:Result<Option<FileRequest>,String>=task.await;
            let _=owner.update(cx,|s,cx| {
                if s.collection.pending!=Some(id){return;}
                s.collection.pending=None;s.sync_collection(cx);
                if s.collection.epoch!=epoch || (!clipboard && s.collection_target()!=target)
                    || s.preferences.read(cx).prefs.collection!=original
                    || !bridge::unchanged_capture(&original,&captured) {
                    s.operation_error(fm_settings::localization::tr("收纳或目标视图已变化，操作未执行").into(),cx);return;
                }
                match result {
                    Err(error)=>s.operation_error(error,cx),
                    Ok(_) if s.collection_busy(cx)=>s.operation_error(fm_settings::localization::tr("共享操作仍在运行，收纳操作未执行").into(),cx),
                    Ok(Some(request))=>s.operations.update(cx,|hub,cx|hub.request(request,cx)),
                    Ok(None)=>s.write_captured_clipboard(captured.files,kind==OperationKind::Move,cx),
                }
                cx.notify();
            });
        }).detach();cx.notify();
    }
    fn refresh_collection(&mut self,cx:&mut Context<Self>) {
        self.collection.visual_revision=None;self.collection.visual.clear();if let Some((_,cancel))=&self.collection.visual_pending{cancel.cancel();}
        if self.collection.pending.is_some(){return;}
        let original=self.preferences.read(cx).prefs.collection.clone();
        let id=next();let copy=original.clone();self.collection.pending=Some(id);
        let task=cx.background_executor().spawn(async move {bridge::reconcile(&copy,&[])});
        cx.spawn(async move|owner,cx| {
            let result=task.await;
            let _=owner.update(cx,|s,cx| {
                if s.collection.pending!=Some(id){return;}s.collection.pending=None;
                if s.preferences.read(cx).prefs.collection!=original {cx.notify();return;}
                match result {
                    Ok(next) if next!=original=>{s.collection_commit(original.revision,next,cx);}
                    Ok(_)=>cx.notify(),Err(error)=>s.operation_error(error,cx),
                }
            });
        }).detach();cx.notify();
    }
    pub(super) fn write_captured_clipboard(&mut self,files:Vec<LocatedFile>,cut:bool,cx:&mut Context<Self>) {
        match fm_platform_windows::file_clipboard::write(self.native_handle,&files,cut) {
            Ok(seq)=>self.operations.update(cx,|hub,cx| {
                let count=files.len();
                hub.clipboard=Some(crate::clipboard_transfer::Published::new(seq,files,cut));
                hub.message=crate::operation_feedback_model::clipboard_prepared(count,cut);cx.notify();
            }),
            Err(error)=>self.operation_error(error.to_string(),cx),
        }
    }
}

pub(crate) mod inbound_move;
