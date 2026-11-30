//! Actual file context menu host. The actor owns selection; chrome_ui owns presentation.
mod hub;
mod policy;
mod lifecycle;
mod extension_policy;
mod compact;
mod customization;
mod pinned;
pub use hub::Hub;
use crate::*;
use crate::ui_catalog::Glyph;
use crate::chrome_ui::{menu::{MenuView,MenuEvent},model::{Item,Model}};
use fm_application::context_menu::{Binding,Context as MenuContext,MenuModel,ShellBridge,ShellShape};
use fm_application::native_shell_menu::Phase;
use fm_contracts::context_menu::{MenuCommand,MENU_COMMANDS};
use std::{rc::Rc,sync::mpsc};
pub const ID_BASE:u64=55000;
const REVEAL_ID:u64=56800; const PREVIEW_ID:u64=56801;
const COPY_UNAVAILABLE_PATH_ID:u64=56802;
const CATALOG_ROW_UNAVAILABLE:&str="selected entry unavailable; refresh required";
#[derive(Clone,PartialEq,Eq)]
struct DisplayedTarget {
    index:usize,
    key:fm_contracts::item_interaction::ItemKey,
    path:PathBuf,
}
struct CopyOnly {
    target:DisplayedTarget,
    stamp:lifecycle::SelectionStamp,
}
// A stale/busy/cancelled capture never gains a fallback. The exact catalog
// error applies to the whole selection, so allow a fallback only for the
// single clicked item confirmed as primary.
fn unavailable_single_capture(error:&str,selected:usize,clicked_is_primary:bool)->bool {
    error==CATALOG_ROW_UNAVAILABLE && selected==1 && clicked_is_primary
}
#[derive(Clone,Copy)]enum TargetAction {Reveal,Preview}
struct PendingTarget {binding:Binding,row:RowId,file:LocatedFile,action:TargetAction}
struct PendingSelection { ticket:Ticket, query:u64, selection:u64, row:RowId, file:FileId, deadline:Instant }
#[derive(Default)]
pub struct State {
    generation:u64,
    pinned: pinned::Pinned,
    reference: Option<(crate::main_menu::reference_context::Capture, (i32,i32))>,
    pending:Option<PendingSelection>,
    capture_pending:bool,
    capture_deadline:Option<Instant>,
    capture_retry:Option<Binding>,
    displayed_target:Option<DisplayedTarget>,
    copy_only:Option<CopyOnly>,
    selection:Option<lifecycle::SelectionStamp>,
    authorization_capture:Option<Binding>,
    authorization_verified:Option<Binding>,
    pub binding:Option<Binding>,
    files:Vec<LocatedFile>,
    roots:Option<mpsc::Receiver<Result<Vec<LocatedFile>,String>>>,
    properties_pending:Option<mpsc::Receiver<Result<(),String>>>,
    native_error:Option<String>,
    properties:Option<Result<(),String>>,
    pub menu:Option<Entity<MenuView>>,
    model:Option<MenuModel>,
    pending_command:Option<(Binding,MenuCommand)>,
    pending_target:Option<PendingTarget>,
    signature:String,
    anchor:Point<Pixels>,
    screen:Option<(i32,i32)>,
    focus_pending:bool,
    recursive_folder:Option<(RowId,FileId)>,
}
pub fn helper_path()->Result<PathBuf,String> {
    let exe=std::env::current_exe().map_err(|e|e.to_string())?;
    Ok(exe.parent().ok_or("Executable directory missing")?.join("fm-shell-menu-host.exe"))
}
pub(crate) fn physical_point(hwnd:isize,p:Point<Pixels>,scale:f32)->Option<(i32,i32)> {
    #[repr(C)] struct P {x:i32,y:i32}
    #[link(name="user32")] unsafe extern "system" {fn ClientToScreen(hwnd:isize,p:*mut P)->i32;}
    let mut p=P{x:(f32::from(p.x)*scale).round() as i32,y:(f32::from(p.y)*scale).round() as i32};
    (unsafe{ClientToScreen(hwnd,&mut p)}!=0).then_some((p.x,p.y))
}
impl Browser {
    pub(crate) fn file_context_requested(&self)->bool { self.file_context.generation!=0 }
    pub(crate) fn captured_tag_files(&self) -> Vec<LocatedFile> { self.file_context.files.clone() }
    fn file_context(&self,cx:&Context<Self>)->Option<MenuContext> {
        let tab=self.tabs.get(self.active)?;
        if !matches!(tab.kind,TabKind::Directory|TabKind::Search){return None;}
        let v=tab.view.as_ref()?;
        let h=self.operations.read(cx);
        Some(MenuContext{
            binding:Binding{owner:cx.entity_id().as_u64(),ticket:v.ticket,revision:v.revision,
                query_generation:v.query_generation,selection_epoch:v.selection_revision,menu_generation:self.file_context.generation},
            selected:v.selected,selected_directories:usize::from(v.selected==1 && v.primary.as_ref().is_some_and(|(_,e)|e.is_dir)),
            // A background scan may still publish Loading after these selected FileIds resolved.
            selected_unavailable:matches!(v.state,LoadState::Failed(_)|LoadState::Cancelled)
                || (matches!(v.state,LoadState::Loading) && !lifecycle::can_use_capture(
                    v.selected,self.file_context.files.len(),self.file_context.capture_pending,
                    self.file_context.selection.as_ref().is_some_and(|stamp|stamp.matches(v)))) ,
            selection_pending:self.file_context.pending.is_some() || self.file_context.capture_pending,
            destination_ready:v.root_file.is_some(),
            clipboard_available:fm_platform_windows::file_clipboard::paste_available(),
            mutation_blocked:!h.shell_available(),
        })
    }
    pub(crate) fn open_file_context(&mut self,index:usize,expected:fm_contracts::item_interaction::ItemKey,
        anchor:Point<Pixels>,window:&mut Window,cx:&mut Context<Self>) {
        if self.interaction_key(index)!=Some(expected) {return;}
        let Some(row)=self.row(index).cloned() else{return;};
        self.close_file_context(cx);
        self.close_chrome_menu();
        self.close_view_menu(cx);self.menu=false;self.item_interaction.cancel_context();
        self.file_context.generation=next();
        self.file_context.pinned = pinned::Pinned::new(&self.preferences.read(cx).prefs.context_menu);
        self.file_context.capture_deadline=Some(Instant::now()+Duration::from_secs(3));
        self.file_context.recursive_folder=(self.recursive_view() && row.entry.is_dir && !row.entry.is_link)
            .then_some((row.id,row.entry.file.id));
        self.file_context.anchor=anchor;
        self.file_context.screen=physical_point(self.native_handle,anchor,window.scale_factor());
        self.file_context.displayed_target=Some(DisplayedTarget{
            index,key:expected,path:row.entry.file.path.clone(),
        });
        if !row.available {
            // No selection/FS probe is needed to copy already rendered text;
            // never open a Shell helper or obtain mutation authority here.
            self.show_copy_only_file_context(cx);
            return;
        }
        if !row.selected {
            let Some(v)=self.tabs[self.active].view.as_ref() else{return;};
            self.file_context.pending=Some(PendingSelection{ticket:v.ticket,query:v.query_generation,
                selection:v.selection_revision,row:row.id,file:row.entry.file.id,deadline:Instant::now()+Duration::from_secs(3)});
            self.select_model(index,Modifiers::default(),cx);
        } else {self.capture_file_context(cx);}
        self.refresh_file_context(cx);
        self.file_context.focus_pending=true;
        cx.notify();
    }
    pub(crate) fn keyboard_file_context(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let Some(index)=self.tabs[self.active].view.as_ref().and_then(|v|v.primary_index) else{return;};
        let Some(key)=self.interaction_key(index) else{return;};
        self.open_file_context(index,key,point(px(120.),px(150.)),window,cx);
    }
    fn capture_file_context(&mut self,cx:&mut Context<Self>) {
        if self.pending_operations.len()>=4 {self.close_file_context(cx);self.operation_error(fm_settings::localization::tr("选择捕获队列已满").into(),cx);return;}
        let Some(current)=self.file_context(cx) else{return;};
        self.file_context.selection=self.tabs[self.active].view.as_ref().map(lifecycle::SelectionStamp::from_view);
        self.file_context.binding=Some(current.binding);
        self.file_context.capture_pending=true;
        self.capture_action(CapturedAction::ContextMenu(current.binding),cx);
    }
    pub(crate) fn captured_file_context(&mut self,binding:Binding,files:Vec<LocatedFile>,cx:&mut Context<Self>) {
        if self.file_context.copy_only.is_some() || self.file_context.binding!=Some(binding)
            || !self.file_context_selection_matches(cx)
            || self.file_context(cx).is_none_or(|c|!lifecycle::same_selection(binding,c.binding) || c.selected!=files.len())
            || self.tabs[self.active].view.as_ref().and_then(|v|v.primary.as_ref())
                .is_some_and(|(_,entry)|!files.iter().any(|file|file.id==entry.file.id)) {return;}
        self.file_context.capture_pending=false;
        self.file_context.capture_deadline=None;
        self.file_context.capture_retry=None;
        self.file_context.files=files;
        self.file_context.pinned.prefetch();
        let hub=self.operations.read(cx);
        let roots=hub.roots.clone();
        let scope=hub.runtime.system_scope(roots.clone());
        let probe_files=self.file_context.files.clone();
        let (roots_tx,roots_rx)=mpsc::sync_channel(1);
        let (properties_tx,properties_rx)=mpsc::sync_channel(1);
        self.file_context.roots=Some(roots_rx);
        self.file_context.properties_pending=Some(properties_rx);
        if let Err(e)=std::thread::Builder::new().name("fm-menu-capture-roots".into()).spawn(move||{
            let roots=fm_platform_windows::shell_menu::capture_roots_scoped(&probe_files,&scope,&Cancel::default());
            if roots_tx.send(roots).is_ok() {
                let properties=fm_platform_windows::shell_commands::properties_available_scoped(&probe_files,&scope,&Cancel::default());
                let _=properties_tx.send(properties);
            }
        }) {
            self.file_context.roots=None;
            self.file_context.properties_pending=None;
            self.operation_error(e.to_string(),cx);
        }
        record(serde_json::json!({"event":"file_context_captured","owner":binding.owner,"revision":binding.revision,"count":self.file_context.files.len()}));
        self.refresh_file_context(cx);cx.notify();
    }
    fn file_context_selection_matches(&self,cx:&Context<Self>)->bool {
        self.file_context.selection.as_ref().is_some_and(|stamp|
            self.tabs.get(self.active).and_then(|tab|tab.view.as_ref())
                .is_some_and(|view|stamp.matches(view)))
            && self.file_context.binding.zip(self.file_context(cx).map(|c|c.binding))
                .is_some_and(|(captured,current)|lifecycle::same_selection(captured,current))
    }
    pub(crate) fn failed_file_context_capture(&mut self,binding:Binding,error:String,cx:&mut Context<Self>) {
        if self.file_context.binding!=Some(binding) {return;}
        // Only the actor's explicit stale-projection refusal may be retried. No permission fallback.
        if error=="captured source session/revision changed; no partial operation"
            && self.file_context_selection_matches(cx)
            && self.file_context.capture_deadline.is_some_and(|until|Instant::now()<until) {
            self.file_context.capture_retry=Some(binding);
            cx.notify();
            return;
        }
        if let (Some(target),Some(view))=(self.file_context.displayed_target.as_ref(),
            self.tabs.get(self.active).and_then(|tab|tab.view.as_ref()))
        {
            let clicked_is_primary=view.primary.as_ref().is_some_and(|(row,entry)|
                *row==target.key.row && entry.file.id==target.key.file && entry.file.path==target.path);
            if self.file_context_selection_matches(cx)
                && unavailable_single_capture(&error,view.selected,clicked_is_primary)
                && self.show_copy_only_file_context(cx)
            {
                return;
            }
        }
        self.close_file_context(cx);self.operation_error(error,cx);
    }
    fn displayed_target_matches(&self,target:&DisplayedTarget)->bool {
        self.interaction_key(target.index)==Some(target.key)
            && self.row(target.index).is_some_and(|row|row.entry.file.path==target.path)
    }
    fn show_copy_only_file_context(&mut self,cx:&mut Context<Self>)->bool {
        let Some(target)=self.file_context.displayed_target.clone() else{return false;};
        if !self.displayed_target_matches(&target){return false;}
        let Some(stamp)=self.tabs.get(self.active).and_then(|tab|tab.view.as_ref())
            .map(lifecycle::SelectionStamp::from_view) else{return false;};
        self.file_context.capture_pending=false;
        self.file_context.capture_deadline=None;
        self.file_context.capture_retry=None;
        self.file_context.copy_only=Some(CopyOnly{target,stamp});
        self.file_context.model=None; // never publish mutation-capable state
        self.file_context.files.clear();
        self.file_context.roots=None;
        let model=Model::plain(vec![
            Item::heading(fm_settings::localization::tr("context.reason.unavailable")),
            Item::command(COPY_UNAVAILABLE_PATH_ID,fm_settings::localization::tr("复制路径")),
        ]);
        let icons=std::collections::BTreeMap::from([
            (COPY_UNAVAILABLE_PATH_ID,chrome_ui::Icon::Shared(Glyph::Link)),
        ]);
        if let Some(menu)=&self.file_context.menu {
            menu.update(cx,|m,cx|{
                m.replace_context_commands(model,icons,cx);
                m.lazy_commands.clear();
            });
        } else {
            let theme=self.theme.read(cx).clone();let anchor=self.file_context.anchor;
            let menu=cx.new(|cx|{
                let mut menu=MenuView::new(theme,model,anchor,cx);
                menu.stable_root_position=true;menu.animate_entry=false;menu.icons=icons;menu
            });
            cx.subscribe(&menu,|s,_,event:&MenuEvent,cx|match event {
                MenuEvent::Invoke(id)=>s.invoke_file_context(*id,cx),
                MenuEvent::Dismissed=>s.close_file_context(cx),
                MenuEvent::TextSubmit{..}=>{},
            }).detach();
            self.file_context.menu=Some(menu);
            self.file_context.focus_pending=true;
        }
        cx.notify();
        true
    }
    fn copy_only_target_current(&self,copy:&CopyOnly)->bool {
        self.tabs.get(self.active).and_then(|tab|tab.view.as_ref())
            .is_some_and(|view|copy.stamp.matches(view))
            && self.displayed_target_matches(&copy.target)
    }
    // This actor capture MUST finish before the external reservation pauses readers.
    // Reserving first deadlocks Capture in resolution::dispatch's paused-root queue.
    pub(crate) fn authorize_captured_file_context(&mut self,original:Binding,current:Binding,files:Vec<LocatedFile>,cx:&mut Context<Self>) {
        let valid=self.file_context.binding==Some(original)
            && self.file_context.authorization_capture==Some(current)
            && self.file_context(cx).is_some_and(|c|c.binding==current && c.selected==files.len())
            && self.file_context_selection_matches(cx)
            && !files.is_empty() && files==self.file_context.files
            && self.operations.read(cx).shell.reservation.is_none()
            && *self.operations.read(cx).shell.controller.phase()==Phase::AwaitingAuthorization;
        self.file_context.authorization_capture=None;
        record(serde_json::json!({"event":"native_authority_recaptured","accepted":valid,"count":files.len()}));
        if !valid {self.close_file_context(cx);return;}
        self.file_context.authorization_verified=Some(current);
        if let Err(e)=self.operations.update(cx,|h,cx|h.reserve_shell(original,cx)) {
            self.close_file_context(cx);self.operation_error(e,cx);
        }
    }
    #[track_caller]
    pub(crate) fn close_file_context(&mut self,cx:&mut Context<Self>) {
        let site=std::panic::Location::caller();
        record(serde_json::json!({"event":"file_context_closed_at","line":site.line(),"file":site.file(),"phase":format!("{:?}",self.operations.read(cx).shell.controller.phase())}));
        let owner=cx.entity_id().as_u64();
        self.operations.update(cx,|h,cx|h.close_shell_owner(owner,cx));
        self.pending_operations.retain(|_,a|!matches!(a,CapturedAction::ContextMenu(_)|CapturedAction::ContextMenuAuthorize{..}));
        self.file_context=State::default();
        self.accessibility_epoch=self.accessibility_epoch.wrapping_add(1);
        self.restore_list_focus=true;
        cx.notify();
    }
    pub(crate) fn open_reference_shell(&mut self, capture: crate::main_menu::reference_context::Capture,
        screen: (i32,i32), cx: &mut Context<Self>) {
        if !self.reference_capture_matches(&capture, cx) || !self.operations.read(cx).shell_available() {
            self.operation_error("引用已变化或文件操作正在进行。".into(),cx);
            return;
        }
        self.close_file_context(cx);
        let hub=self.operations.read(cx);
        let scope=hub.runtime.system_scope(hub.roots.clone());
        let file=capture.pin.directory.clone();
        let probe=file.clone();
        let task=cx.background_executor().spawn(async move {
            fm_platform_windows::shell_menu::capture_roots_scoped(&[probe],&scope,&Cancel::default())
        });
        cx.spawn(async move|host,cx| {
            let roots=task.await;
            let _=host.update(cx,|s,cx| {
                if !s.reference_capture_matches(&capture,cx) || s.file_context.binding.is_some(){return;}
                let result=(||{
                    let roots=roots?;
                    let helper=helper_path()?;
                    let owner=cx.weak_entity();
                    let binding=Binding{
                        owner:cx.entity_id().as_u64(),
                        ticket:Ticket{session:capture.session,lane:Lane::Query,generation:capture.generation},
                        revision:0, query_generation:0, selection_epoch:capture.generation, menu_generation:capture.generation,
                    };
                    s.operations.update(cx,|hub,cx|{
                        if !hub.shell_available()||!hub.shell.controller.is_stopped()||hub.shell.reservation.is_some(){
                            return Err("Windows 菜单仍在关闭，请稍后再试。".into());
                        }
                        hub.shell=Hub::default();
                        hub.shell.controller.open(&helper,binding,fm_platform_windows::shell_menu::Request{
                            version:fm_platform_windows::shell_menu::VERSION,token:1,parent_pid:std::process::id(),
                            owner:s.native_handle as i64,mode:fm_platform_windows::shell_menu::Mode::Interactive,
                            target:fm_platform_windows::shell_menu::Target::Items,
                            files:vec![file.clone()],roots,extended:false,
                        })?;
                        hub.shell.files=vec![file];
                        hub.shell.owner=Some(owner);
                        cx.notify();
                        Ok::<_,String>(())
                    })?;
                    s.file_context.binding=Some(binding);
                    s.file_context.reference=Some((capture,screen));
                    Ok::<_,String>(())
                })();
                if let Err(error)=result{s.operation_error(error,cx);}
                cx.notify();
            });
        }).detach();
    }
    fn poll_reference_shell(&mut self,cx:&mut Context<Self>)->bool {
        let Some((capture,screen))=self.file_context.reference.clone() else{return false;};
        let Some(binding)=self.file_context.binding else{return false;};
        let hub=self.operations.read(cx);
        if !self.reference_capture_matches(&capture,cx) || hub.shell.controller.binding()!=Some(binding)
            || hub.shell.files.as_slice()!=std::slice::from_ref(&capture.pin.directory) {
            self.close_file_context(cx);return true;
        }
        let phase=hub.shell.controller.phase().clone();
        let reservation=hub.shell.reservation;
        let result=match phase {
            Phase::Ready=>self.operations.update(cx,|hub,cx|{
                if !hub.shell_available(){return Err("文件操作正在进行，未打开系统菜单。".into());}
                hub.shell.controller.show(binding,screen.0,screen.1)?;
                hub.shell.requested();cx.notify();Ok(())
            }),
            Phase::AwaitingAuthorization=>match reservation {
                None=>self.operations.update(cx,|hub,cx|hub.reserve_shell(binding,cx)),
                Some(hub::Reservation::Ready(id))=>self.operations.update(cx,|hub,cx|{
                    hub.shell.controller.authorize(binding,true)?;
                    hub.shell.reservation=Some(hub::Reservation::Invoking(id));cx.notify();Ok(())
                }),
                _=>Ok(()),
            },
            Phase::Failed(message)=>Err(message),
            Phase::Closed|Phase::Submitted=>{self.file_context=State::default();Ok(())},
            _=>Ok(()),
        };
        if let Err(error)=result {
            self.close_file_context(cx);
            self.operation_error(error,cx);
        }
        true
    }
    pub(crate) fn poll_file_context(&mut self,cx:&mut Context<Self>) {
        if self.poll_reference_shell(cx){return;}
        if let Some(copy)=self.file_context.copy_only.as_ref() {
            if !self.copy_only_target_current(copy){self.close_file_context(cx);}
            return;
        }
        if let Some(p)=&self.file_context.pending {
            if Instant::now()>p.deadline {self.close_file_context(cx);self.operation_error(fm_settings::localization::tr("选择确认超时，菜单未执行命令").into(),cx);return;}
            let Some(v)=self.tabs[self.active].view.as_ref() else {self.close_file_context(cx);return;};
            if v.ticket!=p.ticket || v.query_generation!=p.query {self.close_file_context(cx);return;}
            if v.selection_revision>p.selection {
                if v.selected==1 && v.primary.as_ref().is_some_and(|(id,e)|*id==p.row && e.file.id==p.file) {
                    self.file_context.pending=None;self.capture_file_context(cx);
                } else {self.close_file_context(cx);return;}
            }
        }
        let Some(current)=self.file_context(cx) else{
            if self.file_context.binding.is_some() || self.file_context.menu.is_some() {self.close_file_context(cx);}
            return;
        };
        if self.file_context.capture_pending {
            if self.file_context.capture_deadline.is_some_and(|until|Instant::now()>until) {
                self.close_file_context(cx);self.operation_error(fm_settings::localization::tr("选择确认超时，菜单未执行命令").into(),cx);return;
            }
            if self.file_context.capture_retry.is_some_and(|old|current.binding.revision>old.revision) {
                if !self.file_context_selection_matches(cx) {self.close_file_context(cx);return;}
                self.file_context.capture_retry=None;self.capture_file_context(cx);return;
            }
        }
        let reservation=self.operations.read(cx).shell.reservation;
        if let Some(binding)=self.file_context.binding {
            let mut same_context=binding;same_context.revision=current.binding.revision;
            let recapturing=matches!(reservation,Some(hub::Reservation::Preparing(_)|hub::Reservation::Ready(_)))
                && same_context==current.binding && current.binding.revision>=binding.revision;
            if binding!=current.binding && !recapturing
                && !(lifecycle::same_selection(binding,current.binding) && self.file_context_selection_matches(cx)) {
                self.close_file_context(cx);return;
            }
        }
        if self.file_context.pending_target.is_some() {
            if self.operations.read(cx).shell.controller.is_stopped() {
                let pending=self.file_context.pending_target.take().unwrap();
                let valid=lifecycle::same_selection(pending.binding,current.binding)
                    && self.context_single_target(cx).is_some_and(|(row,file)|row==pending.row&&file==pending.file);
                if !valid {self.close_file_context(cx);return;}
                self.close_file_context(cx);
                match pending.action {
                    TargetAction::Reveal=>self.system_command(SystemCommand::Reveal,CommandOrigin::Menu,Some(pending.row),cx),
                    TargetAction::Preview=>self.preview_popup(cx),
                }
            }
            return;
        }
        if self.file_context.pending_command.is_some() {
            if self.operations.read(cx).shell.controller.is_stopped() {
                let (previous,command)=self.file_context.pending_command.take().unwrap();
                if !self.file_context_selection_matches(cx)
                    || !lifecycle::same_selection(previous,current.binding) {
                    self.close_file_context(cx);return;
                }
                // Same actor selection; local routes still recapture current revision before execution.
                let model=MenuModel::new(current,self.preferences.read(cx).prefs.context_menu.third_party,
                    ShellBridge::default(),ShellShape::NeedsNative).with_tag_editor()
                    .with_organization(self.tabs[self.active].kind==TabKind::Directory).with_lock_owners();
                let result=self.dispatch_file_context_command(&model,command,current,cx);
                record(serde_json::json!({"event":"file_context_dispatch","key":command.spec().key,"accepted":result.is_ok(),"error":result.as_ref().err().map(|e|format!("{e:?}"))}));
                self.close_file_context(cx);
                if let Err(e)=result {self.operation_error(fm_settings::localization::format("菜单命令未执行：{e:?}", &[("e:?", format!("{:?}", e))]),cx);}
            }
            return;
        }
        let properties=self.file_context.properties_pending.as_ref().and_then(|rx|match rx.try_recv(){
            Ok(value)=>Some(value),Err(mpsc::TryRecvError::Disconnected)=>Some(Err("Property capture stopped".into())),
            Err(mpsc::TryRecvError::Empty)=>None,
        });
        if let Some(properties)=properties {
            self.file_context.properties_pending=None;
            self.file_context.properties=Some(properties);
        }
        let roots = if self.file_context.pinned.can_prepare() {
            self.file_context.roots.as_ref().and_then(|rx| match rx.try_recv() {
                Ok(value) => Some(value),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err("Root capture stopped".into())),
                Err(mpsc::TryRecvError::Empty) => None,
            })
        } else { None };
        if let Some(roots)=roots {
            self.file_context.roots=None;
            let result=roots.and_then(|roots|{
                let helper=helper_path()?;
                let files=self.file_context.files.clone();
                if files.is_empty() || files.len()>64 {return Err(fm_settings::localization::tr("原生菜单支持 1–64 个所选项目").into());}
                let owner=cx.entity().downgrade();
                self.operations.update(cx,|h,cx|{
                    if !h.shell.controller.is_stopped() || h.shell.reservation.is_some() {return Err(fm_settings::localization::tr("上一个系统菜单正在关闭，请稍后重开").into());}
                    h.shell=Hub::default(); // New controller/session resets explicit-request feedback.
                    h.shell.files=files.clone();h.shell.owner=Some(owner);
                    h.shell.controller.open(&helper,self.file_context.binding.unwrap(),fm_platform_windows::shell_menu::Request{
                        version:fm_platform_windows::shell_menu::VERSION,token:1,parent_pid:std::process::id(),owner:self.native_handle as i64,
                        mode:fm_platform_windows::shell_menu::Mode::Interactive,target:fm_platform_windows::shell_menu::Target::Items,
                        files,roots,extended:false})?;
                    cx.notify();Ok(())
                })
            });
            if let Err(e)=result {
                // Preparation has not dispatched a user command. Keep this
                // reason on the disabled context entries rather than replacing
                // the shared file-operation result shown by unrelated pages.
                record(serde_json::json!({"event":"file_context_native_prepare_failed","error":e}));
                self.file_context.native_error=Some(e);cx.notify();
            }
        }
        let phase=self.operations.read(cx).shell.controller.phase().clone();
        let matches=self.operations.read(cx).shell.controller.binding()==self.file_context.binding;
        if matches && phase==Phase::AwaitingAuthorization {
            let reservation=self.operations.read(cx).shell.reservation;
            match reservation {
                None=>{
                    if current.selection_pending || current.selected_unavailable || current.mutation_blocked {
                        self.close_file_context(cx);
                    } else if self.file_context.authorization_capture.is_none() && self.file_context.authorization_verified.is_none() {
                        if self.pending_operations.len()>=4 {self.close_file_context(cx);return;}
                        let original=self.file_context.binding.unwrap();
                        self.file_context.authorization_capture=Some(current.binding);
                        self.capture_action(CapturedAction::ContextMenuAuthorize{original,current:current.binding},cx);
                        if !self.pending_operations.values().any(|a|matches!(a,CapturedAction::ContextMenuAuthorize{original:o,current:c} if *o==original&&*c==current.binding)) {
                            self.close_file_context(cx);self.operation_error("未能核实菜单对象，操作未执行".into(),cx);
                        }
                    }
                }
                Some(hub::Reservation::Ready(id))=>{
                    // Reader pause may publish Loading but cannot alter actor selection.
                    // The coordinator has freshly sampled every exact file under this pause;
                    // the helper repeats handle/path verification immediately before Invoke.
                    let valid=lifecycle::external_ready(self.file_context.authorization_verified,current.binding,
                        self.file_context_selection_matches(cx),current.selected,self.file_context.files.len(),
                        current.selection_pending,current.selected_unavailable);
                    if !valid {self.close_file_context(cx);return;}
                    let original=self.file_context.binding.unwrap();
                    let result=self.operations.update(cx,|h,cx|{
                        h.shell.controller.rebind_recaptured(original,current.binding)?;
                        h.shell.controller.authorize(current.binding,true)?;
                        h.shell.reservation=Some(hub::Reservation::Invoking(id));cx.notify();Ok::<_,String>(())
                    });
                    match result {Ok(())=>{self.file_context.binding=Some(current.binding);self.file_context.authorization_verified=None;},
                        Err(e)=>{self.close_file_context(cx);self.operation_error(e,cx);}}
                },
                _=>{}
            }
        }
        if self.file_context.menu.is_some() {
            self.refresh_file_context(cx);
        }
        if self.file_context.pinned.settled {
            match self.file_context.pinned.pending.take() {
                Some(pinned::Request::Pin(id)) => {
                    let still_open = self.file_context.menu.as_ref().is_some_and(|menu| {
                        let menu = menu.read(cx);
                        menu.open && menu.navigation.branch.first()
                            .and_then(|&index| menu.model.items.get(index))
                            .is_some_and(|row| row.id == id)
                    });
                    if still_open {
                        if let Some(&pinned::Route::Expand(native)) = self.file_context.pinned.routes.get(&id) {
                            self.invoke_file_context(native, cx);
                        }
                    }
                }
                Some(pinned::Request::Full(id)) => self.invoke_file_context(id, cx),
                None => self.warm_pinned_submenus(cx),
            }
        }
    }
    fn warm_pinned_submenus(&mut self, cx: &mut Context<Self>) {
        if !self.file_context.pinned.warmed.is_empty() { return; }
        let Some(binding) = self.file_context.binding else { return; };
        let hub = self.operations.read(cx);
        if hub.shell.controller.binding() != Some(binding)
            || hub.shell.controller.phase() != &Phase::Ready || !self.file_context_selection_matches(cx) {
            return;
        }
        let nodes = self.file_context.pinned.routes.values().filter_map(|route| match route {
            pinned::Route::Expand(id) => u32::try_from(id.checked_sub(7_970_000)?).ok(),
            _ => None,
        }).filter(|node| hub.shell.controller.projected_item(*node)
            .is_some_and(|item| item.enabled && item.submenu && !item.owner_drawn));
        // Several native expansions would serialize ahead of the user's next hover.
        let Some(node) = pinned::uncontended_preload(nodes) else { return; };
        let result = self.operations.update(cx, |hub, _| hub.shell.controller.expand(binding, node));
        if result.is_ok() { self.file_context.pinned.warmed.insert(node); }
    }
    fn recursive_context_folder(&self,cx:&Context<Self>)->Option<(RowId,bool)> {
        let current=self.file_context(cx)?;
        if !self.recursive_view() || current.selected!=1 || current.selection_pending || current.selected_unavailable
            || !self.file_context_selection_matches(cx) {return None;}
        let (id,file)=self.file_context.recursive_folder?;
        let tab=&self.tabs[self.active];
        if tab.kind!=TabKind::Directory || !tab.memory_loaded {return None;}
        let view=tab.view.as_ref()?;
        if !view.primary.as_ref().is_some_and(|(row,entry)|*row==id && entry.file.id==file) {return None;}
        let row=tab.cache.values().find(|row|row.id==id && row.entry.file.id==file)?;
        (row.available && row.entry.is_dir && !row.entry.is_link).then_some((id,row.expanded))
    }
    fn publish_preview_capabilities(&self, model: &MenuModel, current: MenuContext, bridge: ShellBridge, cx: &Context<Self>) {
        use fm_application::preview_model::{Action, Availability, Capabilities};
        if !self.file_context_selection_matches(cx) || self.file_context.files.len() != 1 { return; }
        let file = &self.file_context.files[0];
        let Some(selected) = self.selected_file.borrow().current().filter(|value|
            value.selection.file.volume == file.id.volume && value.selection.file.object == file.id.object && value.selection.file.path == file.path) else { return; };
        let mut caps = Capabilities { revision: current.binding.menu_generation, ..Default::default() };
        for (action, command) in [(Action::Open, MenuCommand::Open), (Action::CopyPath, MenuCommand::CopyPath),
            (Action::More, MenuCommand::MoreOptions), (Action::EditTags, MenuCommand::Tags), (Action::Properties, MenuCommand::Properties)] {
            let accepted = model.admit(command, current, bridge, true).is_ok()
                && self.chrome_action_enabled(command.spec().key, cx)
                && (command != MenuCommand::Properties || matches!(self.file_context.properties, Some(Ok(()))));
            caps.actions[action as usize] = if accepted { Availability::Enabled } else { Availability::Unverified };
        }
        let _ = self.selected_file.borrow_mut().capabilities(&selected.selection, caps);
    }
    // A supplemental command is tied to the actor-confirmed single target, never a path guessed from the menu label.
    fn context_single_target(&self,cx:&Context<Self>)->Option<(RowId,LocatedFile)> {
        let current=self.file_context(cx)?;
        let captured=self.file_context.files.first()?;
        let (row,entry)=self.tabs[self.active].view.as_ref()?.primary.as_ref()?;
        if !lifecycle::single_target_ready(current.selected,self.file_context.files.len(),current.selection_pending,current.selected_unavailable,self.file_context_selection_matches(cx),entry.file==*captured){return None;}
        if !self.tabs[self.active].primary.as_ref().is_some_and(|(id,file)|id==row&&file==captured){return None;}
        Some((*row,captured.clone()))
    }
    fn refresh_file_context(&mut self,cx:&mut Context<Self>) {
        if self.file_context.copy_only.is_some(){return;}
        // Publish the initial menu only after the actor confirms the clicked
        // selection. Otherwise its empty-selection skeleton gets retained by
        // incremental menu reconciliation, appending Open after Properties.
        // Capture/capability checks still disable commands until authorized.
        if self.file_context.pending.is_some() { return; }
        let Some(current)=self.file_context(cx) else{return;};
        let h=self.operations.read(cx);
        let bridge=if h.shell.controller.binding()==self.file_context.binding && self.file_context_selection_matches(cx) {h.shell.controller.capability()} else {ShellBridge::default()};
        let shell_snapshot=h.shell.controller.snapshot().filter(|_|
            h.shell.controller.binding()==self.file_context.binding && self.file_context_selection_matches(cx)).cloned();
        let shell_branches=h.shell.controller.branches().clone();
        let shell_failure = if self.file_context.binding.is_some() && h.shell.controller.binding() == self.file_context.binding {
            match h.shell.controller.phase() { Phase::Failed(error) => Some(error.clone()), _ => None }
        } else { None }.or_else(|| self.file_context.native_error.clone());
        let model=MenuModel::new(current,self.preferences.read(cx).prefs.context_menu.third_party,bridge,ShellShape::NeedsNative).with_tag_editor().with_organization(self.tabs[self.active].kind==TabKind::Directory).with_lock_owners();
        let recursive=self.recursive_context_folder(cx);
        if let Some(snapshot)=&shell_snapshot {
            let labels=snapshot.items.iter().filter(|i|!i.separator&&!i.label.trim().is_empty()).map(|i|i.label.clone()).collect::<Vec<_>>();
            if self.preferences.read(cx).prefs.context_menu.known_entries.len()<128 && labels.iter().any(|k|!self.preferences.read(cx).prefs.context_menu.known_entries.contains(k)) {
                self.preferences.update(cx,|s,cx|s.change(|p|p.context_menu.remember(labels),cx));
            }
        }
        let presentation=self.preferences.read(cx).prefs.context_menu.clone();
        let signature=format!("{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}",current,bridge,presentation,recursive,self.file_context.properties,shell_snapshot,shell_failure,shell_branches,self.file_context.pinned.requested);
        if signature==self.file_context.signature {return;}
        self.file_context.signature=signature;
        let item=|row:&fm_application::context_menu::Row| {
            let index=MENU_COMMANDS.iter().position(|s|s.command==row.spec.command).unwrap();
            let host_enabled=self.chrome_action_enabled(row.spec.key,cx);
            let mut reason=row.disabled.map(|why|fm_settings::localization::tr(policy::reason_key(why)).to_owned());
            if reason.is_none() && !host_enabled {reason=Some(fm_settings::localization::tr("context.reason.host_rejected").into());}
            if row.spec.command==MenuCommand::Properties && reason.is_none() {
                reason=match &self.file_context.properties {
                    Some(Ok(()))=>None,
                    Some(Err(error))=>Some(fm_settings::localization::format("context.reason.windows_denied",&[("reason",error.clone())])),
                    None=>Some(fm_settings::localization::tr("context.reason.windows_checking").into()),
                };
            }
            if row.spec.command==MenuCommand::MoreOptions && reason.is_some() {
                if let Some(error)=&shell_failure {
                    reason=Some(fm_settings::localization::format("context.reason.windows_denied",&[("reason",error.clone())]));
                }
            }
            let label = if row.spec.command == MenuCommand::Rename && current.selected > 1 {
                "批量重命名"
            } else {
                row.spec.label
            };
            Item::command(ID_BASE+index as u64,fm_settings::localization::tr(label))
                .enabled(reason.is_none()).disabled_reason(reason)
        };
        let quick: [Item;5]=std::array::from_fn(|i|{
            let mut command=item(&model.rows[i]);
            command.shortcut=Some(["Ctrl+X","Ctrl+C","Ctrl+V","Delete","F2"][i].into());
            if i==3 {command.label=fm_settings::localization::tr("移入回收站").into();}
            command
        });
        let primary=compact::primary(model.rows.iter().skip(5).filter(|r| policy::visible(r.spec.key,
            r.implementation == fm_application::context_menu::Implementation::ExistingRoute,
            current.selected, current.selected_directories)).map(|row|(row.spec.key,item(row))).collect(),
            fm_settings::localization::tr("context.compact.more_file_actions"));
        let properties=item(model.rows.iter().find(|r|r.spec.command==MenuCommand::Properties).unwrap());
        let mut more=item(model.rows.iter().find(|r|r.spec.command==MenuCommand::MoreOptions).unwrap());
        let mut shell_lazy=std::collections::BTreeSet::new();
        let mut shell_seen=std::collections::BTreeSet::new();
        let mut shell_rows = shell_snapshot.as_ref().map(|snapshot| {
            let entries = snapshot.items.iter().enumerate()
                .filter(|(_, entry)| !entry.separator && !entry.label.trim().is_empty()
                    && presentation.visible(&entry.label))
                .filter(|(_, entry)| !(current.selected == 1 && !entry.submenu &&
                    entry.canonical_verb.as_deref().is_some_and(|verb| verb.eq_ignore_ascii_case("open"))))
                .filter(|(_, entry)| extension_policy::include(
                    entry.id, entry.submenu, entry.canonical_verb.as_deref(), &mut shell_seen))
                .map(|(index, entry)| (index as u32, entry));
            extension_policy::projected_rows(entries, None, !current.mutation_blocked, &shell_branches, &mut shell_lazy)
        }).unwrap_or_default();
        // Keep the existing bottom command. Local fallbacks use this same action.
        more.label=fm_settings::localization::tr("显示完整 Windows 菜单").into();
        // Keep the action label stable while native preparation completes.
        // Loading/failure details live in disabled_reason, never in measured text.
        // Grouped mode must not discard projected extension commands. Preserve
        // their captured snapshot indexes; only the chrome hierarchy changes.
        // Dynamic native submenus still route through the retained Shell helper.
        let mut native_keys = shell_snapshot.as_ref().map(|snapshot| snapshot.items.iter().enumerate()
            .map(|(index, entry)| (7_970_000 + index as u64, format!("shell:{}", entry.label))).collect())
            .unwrap_or_default();
        self.file_context.pinned.project(&mut shell_rows, &mut native_keys, &mut shell_lazy,
            shell_snapshot.is_some(), shell_failure.is_some());
        self.file_context.pinned.defer_full_menu(&mut more, &mut shell_lazy,
            current.selected != 0 && !current.selection_pending && !current.selected_unavailable);
        let direct=compact::extensions(
            presentation.third_party==fm_contracts::context_menu::ThirdPartyMode::Direct,
            shell_rows,
            fm_settings::localization::tr("context.compact.windows_extensions"),
            fm_settings::localization::tr(if shell_failure.is_some(){"context.compact.extensions_failed"}
                else if shell_snapshot.is_some(){"context.compact.extensions_empty"}
                else {"context.compact.extensions_loading"}),
        );

        let recursive=recursive.map(|(_,expanded)|chrome_ui::model::RecursiveFolder {
            expanded,depth:chrome_ui::model::Depth::Levels(self.tabs[self.active].depth.min(255) as u8),
            expand_id:56700,collapse_id:56701,depth_menu_id:56702,depth_ids:[56710,56711,56712,56713,56714,56715],
        });
        let mut captured_model=Model::context(quick,primary,recursive,direct,Some(more),properties);
        let target_ready=self.context_single_target(cx).is_some();
        for (id,label) in [(REVEAL_ID,"在文件夹中定位"),(PREVIEW_ID,"预览")] {
            captured_model.items.push(Item::command(id,label).enabled(target_ready)
                .disabled_reason((!target_ready).then(||"请选择一个可访问的文件或文件夹".into())));
        }
        let view_model=customization::apply(captured_model,&presentation,policy::indexed_scene(self.is_primary,self.tabs[self.active].kind==TabKind::Directory),current.selected > 1,&native_keys,Some(&self.preferences.read(cx).prefs));
        let mut icons=std::collections::BTreeMap::new();
        for (command,icon) in [
            (MenuCommand::Cut,chrome_ui::Icon::Shared(Glyph::Cut)),
            (MenuCommand::Copy,chrome_ui::Icon::Shared(Glyph::Copy)),
            (MenuCommand::Paste,chrome_ui::Icon::Shared(Glyph::Paste)),
            (MenuCommand::Rename,chrome_ui::Icon::Shared(Glyph::Rename)),
            (MenuCommand::Recycle,chrome_ui::Icon::Shared(Glyph::Recycle)),
            (MenuCommand::Open,chrome_ui::Icon::Shared(Glyph::Open)),
            (MenuCommand::OpenWith,chrome_ui::Icon::Shared(Glyph::OpenWith)),
            (MenuCommand::CopyPath,chrome_ui::Icon::Shared(Glyph::Link)),
            (MenuCommand::Tags,chrome_ui::Icon::Tag),
            (MenuCommand::Bookmark,chrome_ui::Icon::Bookmark),
            (MenuCommand::Collect,chrome_ui::Icon::Collection),
            (MenuCommand::MoveTo,chrome_ui::Icon::Shared(Glyph::Move)),
            (MenuCommand::Terminal,chrome_ui::Icon::Terminal),
            (MenuCommand::LockOwners,chrome_ui::Icon::Shared(Glyph::Info)),
            (MenuCommand::Properties,chrome_ui::Icon::Shared(Glyph::Info)),
            (MenuCommand::MoreOptions,chrome_ui::Icon::Shared(Glyph::More)),
        ] {
            let index=MENU_COMMANDS.iter().position(|spec|spec.command==command).unwrap();
            icons.insert(ID_BASE+index as u64,icon);
        }
        icons.insert(REVEAL_ID,chrome_ui::Icon::Shared(Glyph::Folder));
        icons.insert(PREVIEW_ID,chrome_ui::Icon::Shared(Glyph::Info));
        icons.insert(56700,chrome_ui::Icon::Shared(Glyph::ChevronDown));
        icons.insert(56701,chrome_ui::Icon::Shared(Glyph::ChevronRight));
        icons.insert(56702,chrome_ui::Icon::Tree);
        self.publish_preview_capabilities(&model, current, bridge, cx);
        self.file_context.model=Some(model);
        if let Some(menu)=&self.file_context.menu {
            menu.update(cx,|m,cx|{compact::clear_status(&mut m.model.items,presentation.third_party==fm_contracts::context_menu::ThirdPartyMode::Direct && shell_snapshot.is_some());extension_policy::clear_loading(&mut m.model.items,&shell_branches);m.replace_context_commands(view_model,icons,cx);m.lazy_commands=shell_lazy;});
        } else {
            let theme=self.theme.read(cx).clone();let anchor=self.file_context.anchor;
            let menu=cx.new(|cx|{let mut menu=MenuView::new(theme,view_model,anchor,cx);menu.stable_root_position=true;menu.animate_entry=false;menu.icons=icons;menu.lazy_commands=shell_lazy;menu});
            cx.subscribe(&menu,|s,source,event:&MenuEvent,cx|{
                if !s.file_context.menu.as_ref().is_some_and(|current| current.entity_id() == source.entity_id()) {
                    return;
                }
                match event {
                    MenuEvent::Invoke(id)=>s.invoke_file_context(*id,cx),
                    MenuEvent::Dismissed=>s.close_file_context(cx),
                    MenuEvent::TextSubmit { .. } => {},
                }
            }).detach();
            self.file_context.menu=Some(menu);
        }
        cx.notify();
    }
    fn invoke_file_context(&mut self,id:u64,cx:&mut Context<Self>) {
        if let Some(copy)=self.file_context.copy_only.as_ref() {
            if id==COPY_UNAVAILABLE_PATH_ID && self.copy_only_target_current(copy) {
                // Pure presentation: copy the bound displayed path, not a
                // shell/operation payload and not a new filesystem lookup.
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.target.path.to_string_lossy().into_owned()));
            }
            self.close_file_context(cx);
            return;
        }
        let id = match self.file_context.pinned.routes.get(&id).copied() {
            Some(pinned::Route::Prepare(request)) => {
                let Some(current) = self.file_context(cx) else { return; };
                if current.selection_pending || current.selected_unavailable
                    || !self.file_context_selection_matches(cx) { return; }
                self.file_context.pinned.requested = true;
                self.file_context.pinned.pending = Some(request);
                self.poll_file_context(cx);
                return;
            }
            Some(pinned::Route::Expand(native) | pinned::Route::Command(native)) => native,
            None => id,
        };
        if matches!(id,REVEAL_ID|PREVIEW_ID) {
            let Some((row,file))=self.context_single_target(cx)else{self.close_file_context(cx);return;};
            let Some(current)=self.file_context(cx)else{return;};
            self.file_context.pending_target=Some(PendingTarget{binding:current.binding,row,file,action:if id==REVEAL_ID{TargetAction::Reveal}else{TargetAction::Preview}});
            self.file_context.menu=None;self.file_context.model=None;self.file_context.roots=None;
            self.operations.update(cx,|h,cx|h.close_shell_owner(current.binding.owner,cx));cx.notify();return;
        }
        let id = if extension_policy::is_native_menu_fallback(id) {
            if !self.file_context.menu.as_ref().is_some_and(|menu|
                extension_policy::enabled_native_menu_fallback(&menu.read(cx).model, id))
            {
                return;
            }
            let index = MENU_COMMANDS.iter().position(|spec| spec.command == MenuCommand::MoreOptions).unwrap();
            ID_BASE + index as u64
        } else { id };
        if (7_970_000..7_974_224).contains(&id){
            let node=(id-7_970_000)as u32;
            let Some(current)=self.file_context(cx)else{return};
            let Some(binding)=self.file_context.binding else{return};
            let entry=self.operations.read(cx).shell.controller.projected_item(node).cloned();
            let allowed=self.file_context_selection_matches(cx)&&!current.selection_pending&&!current.selected_unavailable
                &&self.operations.read(cx).shell_available()&&self.operations.read(cx).shell.controller.binding()==Some(binding)
                &&entry.as_ref().is_some_and(|entry|
                    (if entry.submenu { entry.enabled && !entry.owner_drawn } else { entry.projected_command_enabled() })
                    && self.preferences.read(cx).prefs.context_menu.visible(&entry.label));
            record(serde_json::json!({"event":"file_context_projected_admission","node":node,"allowed":allowed,
                "selection_matches":self.file_context_selection_matches(cx),"pending":current.selection_pending,"unavailable":current.selected_unavailable,
                "shell_available":self.operations.read(cx).shell_available(),"binding_matches":self.operations.read(cx).shell.controller.binding()==Some(binding),
                "entry":entry,"phase":format!("{:?}",self.operations.read(cx).shell.controller.phase())}));
            if !allowed{self.close_file_context(cx);self.operation_error("菜单对象已变化，操作未执行，请重新打开菜单".into(),cx);return;}
            let submenu=entry.as_ref().is_some_and(|e|e.submenu);
            let result=self.operations.update(cx,|h,cx|{
                let result=if submenu{h.shell.controller.expand(binding,node)}else{h.shell.controller.choose_projected(binding,node)};
                if result.is_ok()&&!submenu{h.shell.requested();}cx.notify();result
            });
            record(serde_json::json!({"event":"file_context_projected_choice","node":node,"submenu":submenu,"accepted":result.is_ok(),"error":result.as_ref().err()}));
            match result{Ok(())=>{if !submenu{self.file_context.menu=None;self.file_context.model=None;}cx.notify();},Err(e)=>{self.close_file_context(cx);self.operation_error(e,cx);}}
            return;
        }

        if (73000..73128).contains(&id) {
            let Some(current)=self.file_context(cx)else{return};
            let Some((x,y))=self.file_context.screen else{return};let index=(id-73000)as u32;
            let allowed=self.file_context_selection_matches(cx)&&!current.selection_pending&&!current.selected_unavailable
                &&self.operations.read(cx).shell_available()
                &&self.operations.read(cx).shell.controller.binding()==self.file_context.binding
                &&self.operations.read(cx).shell.controller.snapshot().and_then(|s|s.items.get(index as usize))
                    .is_some_and(|entry|self.preferences.read(cx).prefs.context_menu.visible(&entry.label));
            if !allowed {self.close_file_context(cx);return}
            let result=self.operations.update(cx,|h,cx|{let result=h.shell.controller.choose(self.file_context.binding.unwrap(),index,x,y);if result.is_ok(){h.shell.requested();h.message="正在打开 Windows 菜单扩展…".into();}cx.notify();result});
            record(serde_json::json!({"event":"file_context_native_choice","index":index,"accepted":result.is_ok()}));
            match result {Ok(())=>{self.file_context.menu=None;self.file_context.model=None;cx.notify();},Err(e)=>{self.close_file_context(cx);self.operation_error(e,cx);}}
            return;
        }
        if matches!(id,56700|56701|56710..=56715) {
            let Some((row,_))=self.recursive_context_folder(cx) else {self.close_file_context(cx);return;};
            let how=match id {
                56701=>Expansion::Collapse,56715=>Expansion::All,
                56710..=56714=>Expansion::Depth((id-56709) as u16),
                _=>Expansion::Depth(self.tabs[self.active].depth),
            };
            self.close_file_context(cx);self.expand(Some(row),how,cx);return;
        }
        let Some(spec)=id.checked_sub(ID_BASE).and_then(|v|MENU_COMMANDS.get(v as usize)) else{return;};
        if !self.file_context_selection_matches(cx) {self.close_file_context(cx);return;}
        self.refresh_file_context(cx);
        let (Some(model),Some(current))=(self.file_context.model.clone(),self.file_context(cx)) else{return;};
        if !model.rows.iter().any(|row|row.spec.command==spec.command && row.disabled.is_none()) {return;}
        if spec.command==MenuCommand::Properties && !matches!(self.file_context.properties,Some(Ok(()))) {return;}
        if spec.command!=MenuCommand::MoreOptions {
            self.file_context.menu=None;self.file_context.model=None;self.file_context.roots=None;
            self.file_context.pending_command=Some((current.binding,spec.command));
            self.operations.update(cx,|h,cx|h.close_shell_owner(current.binding.owner,cx));
            cx.notify();return;
        }
        let result=if spec.command==MenuCommand::MoreOptions {
            let h=self.operations.read(cx);
            let admitted=h.shell_available() && self.file_context_selection_matches(cx);
            let capability=h.shell.controller.capability();
            model.admit(spec.command,current,capability,admitted).map_err(|e|format!("{e:?}"))
                .and_then(|_|{
                    let (x,y)=self.file_context.screen.ok_or(fm_settings::localization::tr("菜单坐标已失效"))?;
                    self.operations.update(cx,|h,cx|{
                        h.shell.controller.show(self.file_context.binding.unwrap(),x,y)?;
                        h.shell.requested();
                        h.message="正在打开 Windows 完整菜单…".into();
                        cx.notify();Ok::<_,String>(())
                    })
                })
        } else {
            self.dispatch_file_context_command(&model,spec.command,current,cx).map_err(|e|format!("{e:?}"))
        };
        record(serde_json::json!({"event":"file_context_dispatch","key":spec.key,"accepted":result.is_ok(),"error":result.as_ref().err()}));
        if spec.command==MenuCommand::MoreOptions && result.is_ok() {
            // Keep actor capture/controller alive while native popup replaces chrome.
            self.file_context.menu=None;self.file_context.model=None;
            cx.notify();
        } else {
            self.close_file_context(cx);
            if let Err(e)=result {self.operation_error(fm_settings::localization::format("菜单命令未执行：{e}", &[("e", format!("{}", e))]),cx);}
        }
    }
    pub(crate) fn render_file_context(&mut self,w:&mut Window,frame:&semantic::Frame,cx:&mut Context<Self>)->Option<AnyElement> {
        let menu=self.file_context.menu.clone()?;
        if self.file_context.focus_pending {
            self.file_context.focus_pending=false;self.restore_list_focus=false;
            w.focus(&menu.focus_handle(cx));
        }
        let weak=menu.downgrade();
        let frame=frame.clone();
        let theme=self.theme.read(cx).clone();
        menu.update(cx,|m,_|{
            m.theme=theme;
            m.decorator=Some(Rc::new(move |row,a|{
                let target=weak.clone();let id=a.id;
                let route=semantic::Route::Button{key:"file-context-command",run:Rc::new(move|_,cx|{
                    if let Some(menu)=target.upgrade(){menu.update(cx,|m,cx|m.activate_id(id,cx));}
                })};
                semantic::element(row,a.id,1,fm_platform_windows::accessibility::Role::MenuItem,a.label,Some(route),Some(a.focus),&frame)
                    .disabled(!a.enabled).description(a.description).into_any_element()
            }));
        });
        Some(menu.into_any_element())
    }
}

#[cfg(test)]
mod unavailable_context_tests {
    use super::*;

    #[test]
    fn only_exact_unavailable_single_clicked_target_can_downgrade() {
        assert!(unavailable_single_capture(CATALOG_ROW_UNAVAILABLE,1,true));
        assert!(!unavailable_single_capture(CATALOG_ROW_UNAVAILABLE,0,true));
        assert!(!unavailable_single_capture(CATALOG_ROW_UNAVAILABLE,2,true));
        assert!(!unavailable_single_capture(CATALOG_ROW_UNAVAILABLE,1,false));
        assert!(!unavailable_single_capture("captured source session/revision changed; no partial operation",1,true));
        assert!(!unavailable_single_capture("captured selection changed; no partial execution",1,true));
        assert!(!unavailable_single_capture("Access denied",1,true));
    }
}
