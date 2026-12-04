//! Actual file context menu host. The actor owns selection; chrome_ui owns presentation.
mod hub;
mod policy;
mod lifecycle;
mod extension_policy;
mod compact;
mod customization;
mod pinned;
mod registered;
mod warm;
pub(crate) use customization::LayoutCache;
pub(crate) use warm::WarmMenu;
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
const SEARCH_MENU_ID: u64 = 56803;
const COMPRESS_ID: u64 = 56804;
const CATALOG_ROW_UNAVAILABLE:&str="selected entry unavailable; refresh required";
const FIRST_MENU_WAIT: Duration = Duration::from_millis(95);
const EXTENSION_WAIT: Duration = Duration::from_secs(6);
const FULL_MENU_WAIT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExtensionPlacement {
    Configured,
    DeferredGroup,
}

struct FullMenuRequest {
    deadline: Instant,
    started: bool,
}
#[derive(Clone,PartialEq,Eq)]
struct DisplayedTarget {
    index:usize,
    key:fm_contracts::item_interaction::ItemKey,
    path:PathBuf,
}
impl DisplayedTarget {
    fn is_primary(&self, view: &ViewSummary) -> bool {
        view.primary.as_ref().is_some_and(|(row, entry)|
            *row == self.key.row && entry.file.id == self.key.file && entry.file.path == self.path)
    }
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
struct PendingSelection { ticket:Ticket, query:u64, revision:u64, selection:u64, sent:bool, deadline:Instant }
#[derive(PartialEq, Eq)]
struct PresentationStamp {
    context: MenuContext,
    bridge: ShellBridge,
    preferences_revision: u64,
    recursive: Option<(RowId, bool)>,
    properties: Option<Result<(), String>>,
    native: Option<(u64, usize)>,
    native_error: Option<String>,
    full_menu_failed: bool,
}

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
    roots_cancel: Option<Cancel>,
    native_probe_started: bool,
    opened_at: Option<Instant>,
    first_menu_deadline: Option<Instant>,
    extension_placement: Option<ExtensionPlacement>,
    extension_deadline: Option<Instant>,
    extension_timed_out: bool,
    full_menu: Option<FullMenuRequest>,
    full_menu_failed: bool,
    properties_pending:Option<mpsc::Receiver<Result<(),String>>>,
    compression_probe: Option<mpsc::Receiver<bool>>,
    compression_supported: bool,
    registered_pins_probe: Option<registered::LayoutProbe>,
    registered_pin_selection: Option<registered::Selection>,
    native_error:Option<String>,
    properties:Option<Result<(),String>>,
    pub menu:Option<Entity<MenuView>>,
    model:Option<MenuModel>,
    pending_command:Option<(Binding,MenuCommand)>,
    pending_target:Option<PendingTarget>,
    pending_compression:Option<Binding>,
    presentation_stamp: Option<PresentationStamp>,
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
    pub(crate) fn palette_context(&self, cx: &Context<Self>) -> Option<MenuContext> {
        let mut current = self.file_context(cx)?;
        // The palette uses the accepted projection, rather than the popup's staged click.
        if !self.directory_projection_current() { return None; }
        let tab = &self.tabs[self.active];
        let view = tab.view.as_ref()?;
        current.binding.menu_generation = 0;
        current.selection_pending = false;
        current.selected_unavailable = view.selected > 0
            && matches!(view.state, LoadState::Unknown | LoadState::Loading | LoadState::Failed(_) | LoadState::Cancelled);
        Some(current)
    }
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
        self.prepare_file_context_for_pointer(index, expected, cx);
        self.close_file_context(cx);
        self.close_chrome_menu();
        self.close_view_menu(cx);self.menu=false;self.item_interaction.cancel_context();
        self.file_context.generation=next();
        let now = Instant::now();
        self.file_context.opened_at = Some(now);
        self.file_context.first_menu_deadline=Some(now+FIRST_MENU_WAIT);
        self.file_context.pinned = self.file_context_layout.get(
            &self.preferences.read(cx).prefs.context_menu).pinned();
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
            self.file_context_warm.clear();
            self.show_copy_only_file_context(cx);
            return;
        }
        self.file_context_warm.expedite();
        self.poll_file_context_warmth(cx);
        if !row.selected {
            let Some(v)=self.tabs[self.active].view.as_ref() else{return;};
            self.file_context.pending=Some(PendingSelection{ticket:v.ticket,query:v.query_generation,revision:v.revision,
                selection:v.selection_revision,sent:true,deadline:Instant::now()+Duration::from_secs(3)});
            self.select_model(index,Modifiers::default(),cx);
        } else {self.capture_file_context(cx);}
        self.refresh_file_context(cx);
        self.file_context.focus_pending=true;
        cx.notify();
    }
    pub(crate) fn keyboard_file_context(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let Some(index)=self.tabs[self.active].view.as_ref().and_then(|v|v.primary_index) else{return;};
        let Some(key)=self.interaction_key(index) else{return;};
        let node = self.semantic_row_id(self.tabs[self.active].session.id, key.row);
        let anchor = self.accessibility_frame.as_ref().and_then(|frame| semantic::menu_anchor(frame, node, window))
            .unwrap_or(point(px(120.), px(150.)));
        self.open_file_context(index, key, anchor, window, cx);
    }
    fn capture_file_context(&mut self,cx:&mut Context<Self>) {
        if self.pending_operations.len() >= 4 {
            self.file_context_capture_failed(fm_settings::localization::tr("选择捕获队列已满").into(), cx);
            return;
        }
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
        let mut possible = Vec::new();
        let tab = &self.tabs[self.active];
        let view = tab.view.as_ref().unwrap();
        self.file_context.compression_supported = files.iter().filter(|file|
            crate::file_compression::supported(&file.path)
        ).any(|file| {
            let entry = view.primary.as_ref().map(|(_, entry)| entry)
                .filter(|entry| &entry.file == file)
                .or_else(|| tab.cache.values().find(|row| row.available && row.selected && &row.entry.file == file)
                    .map(|row| &row.entry));
            match entry {
                Some(entry) => !entry.is_dir,
                None => { possible.push(file.path.clone()); false }
            }
        });
        if !self.file_context.compression_supported && !possible.is_empty() {
            let (tx, rx) = mpsc::sync_channel(1);
            if std::thread::Builder::new().name("fm-menu-file-types".into()).spawn(move || {
                let _ = tx.send(possible.iter().any(|path| std::fs::metadata(path).is_ok_and(|info| info.is_file())));
            }).is_ok() {
                self.file_context.compression_probe = Some(rx);
            }
        }
        self.file_context.files=files;
        self.prepare_registered_pins();
        // Saved menu placement supplies order only. Resolve native entries
        // asynchronously on the confirmed selection, even in grouped mode.
        self.file_context.pinned.requested = !self.file_context.files.is_empty();
        if let Some(prepared) = self.file_context_warm.take(binding, &self.file_context.files) {
            match prepared {
                warm::Prepared::Roots(roots, cancel) => {
                    self.file_context.roots = Some(roots);
                    self.file_context.roots_cancel = Some(cancel);
                    self.file_context.native_probe_started = true;
                }
                warm::Prepared::Native(controller) => {
                    let owner = cx.entity().downgrade();
                    let files = self.file_context.files.clone();
                    self.file_context.native_probe_started = self.operations.update(cx, |hub, cx| {
                        if !hub.shell.controller.is_stopped() || hub.shell.reservation.is_some() { return false; }
                        hub.shell = Hub { controller, owner: Some(owner), files, ..Hub::default() };
                        cx.notify();
                        true
                    });
                }
            }
        }
        if self.can_prepare_projected_menu(cx) {
            self.start_file_context_native_probe(cx);
        }
        let hub = self.operations.read(cx);
        let scope = hub.runtime.system_scope(hub.roots.clone());
        let files = self.file_context.files.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        match std::thread::Builder::new().name("fm-menu-properties".into()).spawn(move || {
            let result = fm_platform_windows::shell_commands::properties_available_scoped(
                &files, &scope, &Cancel::default());
            let _ = tx.send(result);
        }) {
            Ok(_) => self.file_context.properties_pending = Some(rx),
            Err(error) => self.file_context.properties = Some(Err(error.to_string())),
        }
        record(serde_json::json!({"event":"file_context_captured","owner":binding.owner,"revision":binding.revision,"count":self.file_context.files.len()}));
        self.refresh_file_context(cx);cx.notify();
    }
    fn start_file_context_native_probe(&mut self, cx: &Context<Self>) {
        self.file_context.native_probe_started = true;
        let hub = self.operations.read(cx);
        let scope = hub.runtime.system_scope(hub.roots.clone());
        let files = self.file_context.files.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let cancel = Cancel::default();
        self.file_context.roots_cancel = Some(cancel.clone());
        match std::thread::Builder::new().name("fm-menu-capture-roots".into()).spawn(move || {
            let result = fm_platform_windows::shell_menu::capture_roots_scoped(
                &files, &scope, &cancel);
            let _ = tx.send(result);
        }) {
            Ok(_) => self.file_context.roots = Some(rx),
            Err(error) => self.file_context.native_error = Some(error.to_string()),
        }
        record(serde_json::json!({"event":"file_context_native_prepare",
            "menu_generation":self.file_context.generation,"launcher":!self.is_primary}));
    }
    fn can_prepare_projected_menu(&self, cx: &Context<Self>) -> bool {
        self.file_context.pinned.requested && !self.file_context.native_probe_started
            && self.file_context.native_error.is_none()
            && self.file_context(cx).is_some_and(|current| !current.selection_pending && !current.selected_unavailable)
            && self.file_context_selection_matches(cx)
            && self.operations.read(cx).shell.controller.is_stopped()
            && self.operations.read(cx).shell.reservation.is_none()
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
        record(serde_json::json!({"event":"file_menu_capture_failed","launcher":!self.is_primary,
            "menu_generation":binding.menu_generation,"error":error}));
        if lifecycle::capture_projection_changed(&error)
            && self.file_context_selection_matches(cx)
            && self.file_context.capture_deadline.is_some_and(|until|Instant::now()<until) {
            self.file_context.capture_retry=Some(binding);
            cx.notify();
            return;
        }
        if let (Some(target),Some(view))=(self.file_context.displayed_target.as_ref(),
            self.tabs.get(self.active).and_then(|tab|tab.view.as_ref()))
        {
            let clicked_is_primary = target.is_primary(view);
            if self.file_context_selection_matches(cx)
                && unavailable_single_capture(&error,view.selected,clicked_is_primary)
                && self.show_copy_only_file_context(cx)
            {
                return;
            }
        }
        self.file_context_capture_failed(error, cx);
    }
    fn file_context_capture_failed(&mut self, error: String, cx: &mut Context<Self>) {
        if !self.is_primary && self.quick_projection_current() && self.show_copy_only_file_context(cx) {
            return;
        }
        self.close_file_context(cx);
        self.operation_error(error, cx);
    }
    fn launcher_target_index(&self, target: &DisplayedTarget) -> Option<usize> {
        if self.is_primary || !self.quick_projection_current() { return None; }
        let tab = self.tabs.get(self.active)?;
        let view = tab.view.as_ref()?;
        if view.ticket != target.key.ticket || view.query_generation != target.key.query_generation { return None; }
        tab.cache.iter().find_map(|(&index, row)| (row.id == target.key.row && row.entry.file.id == target.key.file
            && row.entry.file.path == target.path).then_some(index))
    }
    fn displayed_target_matches(&self,target:&DisplayedTarget)->bool {
        if !self.is_primary { return self.launcher_target_index(target).is_some(); }
        self.interaction_key(target.index)==Some(target.key)
            && self.row(target.index).is_some_and(|row|row.entry.file.path==target.path)
    }
    fn show_copy_only_file_context(&mut self,cx:&mut Context<Self>)->bool {
        let Some(target)=self.file_context.displayed_target.clone() else{return false;};
        if !self.displayed_target_matches(&target){return false;}
        let Some(stamp)=self.tabs.get(self.active).and_then(|tab|tab.view.as_ref())
            .map(lifecycle::SelectionStamp::from_view) else{return false;};
        self.pending_operations.retain(|_, action| !matches!(action, CapturedAction::ContextMenu(_)));
        self.file_context.pending = None;
        self.file_context.capture_pending = false;
        self.file_context.capture_deadline = None;
        self.file_context.capture_retry = None;
        self.file_context.copy_only = Some(CopyOnly{target,stamp});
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
            cx.subscribe(&menu,|s,source,event:&MenuEvent,cx|{
                if !s.file_context.menu.as_ref().is_some_and(|current| current.entity_id() == source.entity_id()) { return; }
                match event {
                    MenuEvent::Invoke(id)=>s.invoke_file_context(*id,cx),
                    MenuEvent::Dismissed=>s.close_file_context(cx),
                    MenuEvent::TextSubmit{..}=>{},
                }
            }).detach();
            self.file_context.menu=Some(menu);
            self.file_context.focus_pending=true;
        }
        cx.notify();
        true
    }
    fn copy_only_target_current(&self, copy: &CopyOnly) -> bool {
        if !self.is_primary { return self.launcher_target_index(&copy.target).is_some(); }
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
        if let Some(cancel) = self.file_context.roots_cancel.take() { cancel.cancel(); }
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
    fn retain_launcher_file_menu(&mut self, previous: Binding, current: Binding,
        cx: &mut Context<Self>) -> bool {
        let state = &self.file_context;
        if self.is_primary || !self.quick_projection_current() || state.menu.is_none()
            || state.authorization_capture.is_some() || state.authorization_verified.is_some()
            || state.pending_command.is_some() || state.pending_target.is_some()
            || state.pending_compression.is_some()
            || state.registered_pin_selection.is_some()
            || state.full_menu.is_some()
            || previous.ticket != current.ticket || previous.query_generation != current.query_generation
        {
            return false;
        }
        let Some(target) = state.displayed_target.as_ref() else { return false; };
        let Some(view) = self.tabs[self.active].view.as_ref() else { return false; };
        let deadline = state.capture_deadline.unwrap_or_else(|| Instant::now() + Duration::from_secs(3));
        let reselect = if view.selected == 1 && target.is_primary(view) {
            None
        } else if view.selected == 0 && view.revision > previous.revision {
            Some(PendingSelection { ticket: view.ticket, query: view.query_generation,
                revision: view.revision, selection: view.selection_revision, sent: false, deadline })
        } else {
            return false;
        };

        // Publishing a fresh search result set can clear the actor's selection.
        // Keep the visible menu and re-confirm the exact file clicked on that search.
        let owner = cx.entity_id().as_u64();
        self.operations.update(cx, |hub, cx| hub.close_shell_owner(owner, cx));
        self.pending_operations.retain(|_, action| !matches!(action, CapturedAction::ContextMenu(_)));
        let pinned = self.file_context_layout.get(&self.preferences.read(cx).prefs.context_menu).pinned();
        let state = &mut self.file_context;
        state.files.clear();
        state.roots = None;
        state.native_probe_started = false;
        state.properties_pending = None;
        state.properties = None;
        state.model = None;
        state.capture_retry = None;
        state.capture_deadline = Some(deadline);
        state.pinned = pinned;
        state.presentation_stamp = None;
        if let Some(pending) = reselect {
            state.pending = Some(pending);
            state.binding = None;
            state.selection = None;
            state.capture_pending = false;
            if let Some(menu) = &state.menu {
                menu.update(cx, |menu, cx| menu.suspend_context_commands(
                    fm_settings::localization::tr("context.reason.pending"), cx));
            }
            record(serde_json::json!({"event":"launcher_menu_selection_restarted",
                "revision":current.revision,"menu_generation":current.menu_generation}));
        } else {
            self.capture_file_context(cx);
            self.refresh_file_context(cx);
        }
        true
    }

    fn poll_file_context_extension(&mut self, current: MenuContext, cx: &mut Context<Self>) {
        if self.file_context.native_error.is_some() || self.file_context.menu.is_none() { return; }
        let hub = self.operations.read(cx);
        let controller = &hub.shell.controller;
        let bound = self.file_context.binding.is_some() && self.file_context.binding == controller.binding();
        let inventory_pending = self.file_context.pinned.requested && !self.file_context.pinned.settled;
        let expansion_pending = bound && controller.expansion_pending();
        let now = Instant::now();
        if inventory_pending || expansion_pending {
            let deadline = *self.file_context.extension_deadline.get_or_insert(now + EXTENSION_WAIT);
            if now >= deadline {
                self.file_context.extension_timed_out = true;
                self.file_context.native_error = Some(fm_settings::localization::tr("context.compact.extensions_timeout").into());
                self.file_context.roots = None;
                if bound {
                    self.operations.update(cx, |hub, cx| hub.close_shell_owner(current.binding.owner, cx));
                }
                self.refresh_file_context(cx);
                record(serde_json::json!({"event":"file_context_extension_timeout",
                    "menu_generation":self.file_context.generation}));
            }
            return;
        }
        self.file_context.extension_deadline = None;

        let loading = self.file_context.menu.as_ref().and_then(|menu| {
            let menu = menu.read(cx);
            if !menu.open { return None; }
            let (&last, parents) = menu.navigation.branch.split_last()?;
            let branch = menu.model.at(parents).get(last)?;
            pinned::awaits_extension(branch).then_some(branch.id)
        });
        let Some(branch) = loading else { return; };
        let id = match self.file_context.pinned.routes.get(&branch) {
            Some(pinned::Route::Expand(id)) => *id,
            _ => branch,
        };
        let Some(node) = extension_policy::native_node(id) else { return; };
        if !bound || controller.phase() != &Phase::Ready || controller.branches().contains_key(&node)
            || current.selection_pending || current.selected_unavailable || !hub.shell_available()
            || !self.file_context_selection_matches(cx)
            || !controller.projected_item(node).is_some_and(|entry| entry.enabled && entry.submenu && !entry.owner_drawn)
        {
            return;
        }
        self.file_context.extension_deadline = Some(now + EXTENSION_WAIT);
        self.invoke_file_context(id, cx);
    }

    fn can_request_full_menu(&self, current: MenuContext, cx: &Context<Self>) -> bool {
        !current.selection_pending && !current.selected_unavailable && !current.mutation_blocked
            && current.selected > 0 && current.selected == self.file_context.files.len()
            && self.file_context.screen.is_some() && self.file_context_selection_matches(cx)
    }

    fn request_full_file_menu(&mut self, cx: &mut Context<Self>) {
        let Some(current) = self.file_context(cx) else { return; };
        if self.file_context.full_menu.is_some() || !self.can_request_full_menu(current, cx) { return; }
        self.file_context.full_menu = Some(FullMenuRequest {
            deadline: Instant::now() + FULL_MENU_WAIT,
            started: false,
        });
        self.file_context.full_menu_failed = false;
        self.file_context.presentation_stamp = None;
        self.file_context.extension_deadline = None;
        // An in-flight capture of the same roots can serve the explicit request.
        // Cancel the projection helper before opening a dedicated native popup.
        self.file_context.native_probe_started = self.file_context.roots.is_some();
        self.operations.update(cx, |hub, cx| hub.close_shell_owner(current.binding.owner, cx));
        if let Some(menu) = &self.file_context.menu {
            menu.update(cx, |menu, cx| menu.suspend_context_commands(
                fm_settings::localization::tr("context.reason.windows_checking"), cx));
        }
        record(serde_json::json!({"event":"file_context_full_menu_requested",
            "menu_generation":self.file_context.generation}));
        self.poll_file_context(cx);
    }

    fn fail_full_file_menu(&mut self, error: String, cx: &mut Context<Self>) {
        self.file_context.full_menu = None;
        self.file_context.full_menu_failed = true;
        self.file_context.native_error = Some(error.clone());
        self.file_context.roots = None;
        if let Some(binding) = self.file_context.binding {
            self.operations.update(cx, |hub, cx| hub.close_shell_owner(binding.owner, cx));
        }
        record(serde_json::json!({"event":"file_context_full_menu_failed","error":error}));
        self.refresh_file_context(cx);
    }

    fn poll_full_file_menu(&mut self, current: MenuContext, cx: &mut Context<Self>) {
        let Some(request) = &self.file_context.full_menu else { return; };
        let controller = &self.operations.read(cx).shell.controller;
        if request.started && controller.binding() == self.file_context.binding {
            match controller.phase() {
                Phase::Ready if self.can_request_full_menu(current, cx) => {
                    let binding = self.file_context.binding.unwrap();
                    let (x, y) = self.file_context.screen.unwrap();
                    let result = self.operations.update(cx, |hub, cx| {
                        hub.shell.controller.show(binding, x, y)?;
                        hub.shell.requested();
                        cx.notify();
                        Ok::<_, String>(())
                    });
                    record(serde_json::json!({"event":"file_context_dispatch","key":"shell-more-options",
                        "accepted":result.is_ok(),"error":result.as_ref().err()}));
                    match result {
                        Ok(()) => {
                            self.file_context.full_menu = None;
                            self.file_context.menu = None;
                            self.file_context.model = None;
                            cx.notify();
                        }
                        Err(error) => self.fail_full_file_menu(error, cx),
                    }
                    return;
                }
                Phase::Failed(error) => {
                    self.fail_full_file_menu(error.clone(), cx);
                    return;
                }
                _ => {}
            }
        }
        if self.file_context.full_menu.as_ref().is_some_and(|request| Instant::now() >= request.deadline) {
            self.fail_full_file_menu(fm_settings::localization::tr("context.reason.windows_timeout").into(), cx);
        }
    }

    pub(crate) fn poll_file_context(&mut self,cx:&mut Context<Self>) {
        self.poll_file_context_warmth(cx);
        if self.poll_reference_shell(cx){return;}
        if let Some(copy)=self.file_context.copy_only.as_ref() {
            if !self.copy_only_target_current(copy){self.close_file_context(cx);}
            return;
        }
        if let Some(pending) = &self.file_context.pending {
            let Some(view) = self.tabs[self.active].view.as_ref() else {
                self.close_file_context(cx);
                return;
            };
            if view.ticket != pending.ticket || view.query_generation != pending.query {
                self.close_file_context(cx);
                return;
            }
            if Instant::now() > pending.deadline {
                self.file_context_capture_failed(fm_settings::localization::tr("选择确认超时，菜单未执行命令").into(), cx);
                return;
            }
            if view.selection_revision > pending.selection && (self.is_primary || view.selected > 0) {
                if view.selected == 1 && self.file_context.displayed_target.as_ref().is_some_and(|target| target.is_primary(view)) {
                    self.file_context.pending = None;
                    self.capture_file_context(cx);
                    self.refresh_file_context(cx);
                } else {
                    self.close_file_context(cx);
                    return;
                }
            } else if !pending.sent || view.revision > pending.revision {
                let (revision, selection) = (view.revision, view.selection_revision);
                let index = self.file_context.displayed_target.as_ref().and_then(|target| self.launcher_target_index(target));
                if let Some(index) = index {
                    let pending = self.file_context.pending.as_mut().unwrap();
                    pending.revision = revision;
                    pending.selection = selection;
                    pending.sent = true;
                    self.select_model(index, Modifiers::default(), cx);
                }
            }
        }
        let Some(current)=self.file_context(cx) else{
            if self.file_context.binding.is_some() || self.file_context.menu.is_some() {self.close_file_context(cx);}
            return;
        };
        if self.file_context.capture_pending {
            if self.file_context.capture_deadline.is_some_and(|until| Instant::now() > until) {
                self.file_context_capture_failed(fm_settings::localization::tr("选择确认超时，菜单未执行命令").into(), cx);
                return;
            }
            if self.file_context.capture_retry.is_some_and(|old| current.binding.revision > old.revision)
                && self.file_context_selection_matches(cx)
            {
                self.file_context.capture_retry = None;
                self.capture_file_context(cx);
                return;
            }
        }
        let reservation=self.operations.read(cx).shell.reservation;
        if let Some(binding)=self.file_context.binding {
            let mut same_context=binding;same_context.revision=current.binding.revision;
            let recapturing=matches!(reservation,Some(hub::Reservation::Preparing(_)|hub::Reservation::Ready(_)))
                && same_context==current.binding && current.binding.revision>=binding.revision;
            if binding!=current.binding && !recapturing
                && !(lifecycle::same_selection(binding,current.binding) && self.file_context_selection_matches(cx)) {
                if !self.retain_launcher_file_menu(binding, current.binding, cx) {
                    self.close_file_context(cx);
                }
                return;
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
        if let Some(binding) = self.file_context.pending_compression {
            if self.operations.read(cx).shell.controller.is_stopped() {
                if !lifecycle::same_selection(binding, current.binding) || !self.context_compression_ready(current, cx) {
                    self.close_file_context(cx);
                    return;
                }
                let files = std::mem::take(&mut self.file_context.files);
                self.close_file_context(cx);
                let Some(window) = self.session_window else { return; };
                let theme = self.theme.clone();
                App::defer(cx, move |cx| {
                    let _ = cx.update_window(window, |_, window, cx| crate::file_compression::start_batch(files, theme, window, cx));
                });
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
        if let Some(applicable) = self.file_context.compression_probe.as_ref().and_then(|probe| match probe.try_recv() {
            Ok(value) => Some(value),
            Err(mpsc::TryRecvError::Disconnected) => Some(false),
            Err(mpsc::TryRecvError::Empty) => None,
        }) {
            self.file_context.compression_probe = None;
            // The first root frame establishes the row positions under the pointer.
            if self.file_context.first_menu_deadline.is_some() {
                self.file_context.compression_supported = applicable;
            }
        }
        self.poll_registered_pins();
        let popup_only = self.file_context.full_menu.is_some();
        let preparing = self.file_context.full_menu.as_ref().map_or(
            self.file_context.pinned.requested && self.file_context.native_error.is_none(),
            |request| !request.started,
        );
        let may_prepare = preparing && !current.selection_pending && !current.selected_unavailable
            && !self.file_context.files.is_empty() && self.file_context_selection_matches(cx)
            && self.operations.read(cx).shell.controller.is_stopped()
            && self.operations.read(cx).shell.reservation.is_none();
        if may_prepare && !self.file_context.native_probe_started {
            self.start_file_context_native_probe(cx);
        }
        let roots = if may_prepare {
            self.file_context.roots.as_ref().and_then(|rx| match rx.try_recv() {
                Ok(value) => Some(value),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err("Root capture stopped".into())),
                Err(mpsc::TryRecvError::Empty) => None,
            })
        } else { None };
        if let Some(roots)=roots {
            self.file_context.roots=None;
            self.file_context.roots_cancel=None;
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
                        mode:if popup_only { fm_platform_windows::shell_menu::Mode::PopupOnly }
                            else { fm_platform_windows::shell_menu::Mode::Interactive },
                        target:fm_platform_windows::shell_menu::Target::Items,
                        files,roots,extended:false})?;
                    cx.notify();Ok(())
                })
            });
            match result {
                Ok(()) => {
                    if let Some(request) = &mut self.file_context.full_menu { request.started = true; }
                }
                Err(error) if popup_only => self.fail_full_file_menu(error, cx),
                Err(error) => {
                    record(serde_json::json!({"event":"file_context_native_prepare_failed","error":error}));
                    self.file_context.native_error = Some(error);
                    cx.notify();
                }
            }
        }
        if self.file_context.full_menu.is_some() {
            self.poll_full_file_menu(current, cx);
            return;
        }
        if self.file_context.registered_pin_selection.is_some() {
            self.poll_registered_pin_selection(current, cx);
            return;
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
        if self.file_context.menu.is_some() || self.file_context.first_menu_deadline.is_some() {
            self.refresh_file_context(cx);
        }
        self.poll_file_context_extension(current, cx);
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
    fn context_compression_ready(&self, current: MenuContext, cx: &Context<Self>) -> bool {
        !current.selection_pending && !current.selected_unavailable
            && current.selected == self.file_context.files.len()
            && self.file_context_selection_matches(cx)
            && self.file_context.compression_supported
            && (current.selected != 1 || self.context_single_target(cx).is_some())
    }
    fn refresh_file_context(&mut self,cx:&mut Context<Self>) {
        if self.file_context.copy_only.is_some() || self.file_context.full_menu.is_some() { return; }
        // Publish the initial menu only after the actor confirms the clicked
        // selection. Otherwise its empty-selection skeleton gets retained by
        // incremental menu reconciliation, appending Open after Properties.
        // Capture/capability checks still disable commands until authorized.
        if self.file_context.pending.is_some() || self.file_context.capture_pending { return; }
        let Some(current)=self.file_context(cx) else{return;};
        let h = self.operations.read(cx);
        let controller = &h.shell.controller;
        let native_matches = controller.binding() == self.file_context.binding && self.file_context_selection_matches(cx);
        let bridge = if native_matches { controller.capability() } else { ShellBridge::default() };
        let shell_failure = if native_matches {
            match controller.phase() {
                Phase::Failed(error) => Some(error.clone()),
                Phase::Closed if self.file_context.native_probe_started => {
                    Some(fm_settings::localization::tr("暂时无法读取 Windows 扩展").into())
                }
                _ => None,
            }
        } else {
            None
        }.or_else(|| self.file_context.native_error.clone());
        let snapshot = controller.snapshot().filter(|_| native_matches && shell_failure.is_none());
        let first_presentation = self.file_context.first_menu_deadline;
        if let Some(deadline) = first_presentation {
            if Instant::now() < deadline && (snapshot.is_none() && shell_failure.is_none()
                || self.file_context.compression_probe.is_some()
                || self.file_context.registered_pins_probe.is_some()) {
                return;
            }
            // The chosen placement stays fixed until this menu closes.
            self.file_context.extension_placement = Some(if snapshot.is_some() {
                ExtensionPlacement::Configured
            } else {
                ExtensionPlacement::DeferredGroup
            });
            self.file_context.first_menu_deadline = None;
            record(serde_json::json!({"event":"file_context_first_presentation",
                "menu_generation":self.file_context.generation,"native_ready":snapshot.is_some(),
                "elapsed_ms":self.file_context.opened_at.map(|start| start.elapsed().as_millis())}));
        }
        let deferred_extensions = self.file_context.extension_placement == Some(ExtensionPlacement::DeferredGroup);
        let recursive = self.recursive_context_folder(cx);
        let mut stamp = PresentationStamp {
            context: current,
            bridge,
            preferences_revision: self.preferences.read(cx).revision,
            recursive,
            properties: self.file_context.properties.clone(),
            // The token changes with every helper. Each branch is published once.
            native: snapshot.map(|value| (value.token, controller.branches().len())),
            native_error: shell_failure.clone(),
            full_menu_failed: self.file_context.full_menu_failed,
        };
        if self.file_context.presentation_stamp.as_ref() == Some(&stamp) { return; }
        let shell_snapshot = snapshot.cloned();
        let shell_branches = if shell_snapshot.is_some() { controller.branches().clone() } else { Default::default() };
        let model=MenuModel::new(current,self.preferences.read(cx).prefs.context_menu.third_party,bridge,ShellShape::NeedsNative).with_tag_editor().with_organization(self.tabs[self.active].kind==TabKind::Directory).with_lock_owners();
        if let Some(snapshot)=&shell_snapshot {
            use crate::shell_ui::context_menu::editor::{library_sources, library_icons};
            let labels=snapshot.items.iter().filter(|i|!i.separator&&!i.label.trim().is_empty()).map(|i|i.label.clone()).collect::<Vec<_>>();
            let preferences = &self.preferences.read(cx).prefs;
            let known = &preferences.context_menu.known_entries;
            let new_labels = known.len() < 128 && labels.iter().any(|label| label.len() <= 8192 && !known.contains(label));
            let new_sources = snapshot.application_names.iter().any(|(label, name)|
                known.contains(label) && library_sources::recorded(preferences, label) != Some(name.as_str()));
            let artwork = if library_icons::has_space(preferences) {
                library_icons::observed(snapshot, preferences)
            } else {
                std::collections::BTreeMap::new()
            };
            if new_labels || new_sources || !artwork.is_empty() {
                self.preferences.update(cx, |s, cx| s.change(|p| {
                    p.context_menu.remember(labels);
                    library_icons::remember(p, artwork);
                    if !snapshot.application_names.is_empty() {
                        library_sources::remember(p, &snapshot.application_names);
                    }
                }, cx));
            }
        }
        let prefs = self.preferences.read(cx);
        let presentation = &prefs.prefs.context_menu;
        stamp.preferences_revision = prefs.revision;
        self.file_context.presentation_stamp = Some(stamp);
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
            use crate::shortcuts::{Command, current_label};
            command.shortcut = match [Some(Command::Cut), Some(Command::Copy), Some(Command::Paste), None, Some(Command::Rename)][i] {
                Some(action) => current_label(action, cx),
                None => Some("Delete".into()),
            };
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
                .filter(|(_, entry)| entry.enabled && !entry.separator && !entry.label.trim().is_empty()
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
        if self.can_request_full_menu(current, cx) {
            more.enabled = true;
            more.disabled_reason = None;
            shell_lazy.insert(more.id);
        }
        let mut native_keys = shell_snapshot.as_ref().map(|snapshot| snapshot.items.iter().enumerate()
            .map(|(index, entry)| (7_970_000 + index as u64, format!("shell:{}", entry.label))).collect())
            .unwrap_or_default();
        let registered_verbs = shell_snapshot.as_ref().map(|snapshot| &snapshot.registered_verbs);
        let failure = shell_failure.as_ref().map(|_| fm_settings::localization::tr(if self.file_context.extension_timed_out {
            "context.compact.extensions_timeout"
        } else {
            "context.compact.extension_failed"
        }));
        self.file_context.pinned.project(&mut shell_rows, &mut native_keys, registered_verbs,
            shell_snapshot.is_some() || shell_failure.is_some(), !current.mutation_blocked);
        let raster_icons = extension_policy::shell_row_icons(shell_snapshot.as_ref(), &shell_branches, &shell_rows,
            &self.file_context.pinned, &native_keys, &prefs.prefs);
        let inline_extensions = presentation.third_party == fm_contracts::context_menu::ThirdPartyMode::Direct;
        let direct=compact::extensions(
            inline_extensions,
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
        if current.selected > 0 {
            captured_model.items.push(Item::command(SEARCH_MENU_ID, fm_settings::localization::tr("commands.find_in_menu")));
            shell_lazy.insert(SEARCH_MENU_ID);
        }
        if self.context_compression_ready(current, cx) {
            let label = fm_settings::localization::tr(if current.selected > 1 {
                "compression.batch_command"
            } else { "compression.command" });
            captured_model.items.push(Item::command(COMPRESS_ID, label));
        }
        let layout = self.file_context_layout.get(presentation);
        let extension_status = (shell_snapshot.is_none() && !deferred_extensions).then(|| {
            failure.map(Item::heading).unwrap_or_else(pinned::loading_heading)
        });
        let mut view_model = customization::apply_layout(captured_model, layout, current.selected > 1,
            &native_keys, Some(&prefs.prefs), extension_status.as_ref());
        if deferred_extensions {
            customization::place_deferred_extensions(&mut view_model, &native_keys, &self.file_context.pinned, if let Some(failure) = failure {
                Item::heading(failure)
            } else if shell_snapshot.is_some() {
                Item::heading(fm_settings::localization::tr("context.compact.extensions_empty"))
            } else {
                pinned::loading_heading()
            });
        }
        if self.file_context.full_menu_failed && let Some(last) = view_model.items.len().checked_sub(1) {
            view_model.items.insert(last, Item::heading(
                fm_settings::localization::tr("context.compact.full_menu_failed")));
        }
        let mut icons=std::collections::BTreeMap::new();
        icons.insert(SEARCH_MENU_ID, Glyph::Search.into());
        icons.insert(COMPRESS_ID, Glyph::Files.into());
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
            menu.update(cx,|m,cx|{m.replace_context_commands(view_model,icons,cx);m.lazy_commands=shell_lazy;m.row_icon=raster_icons;});
        } else {
            let theme=self.theme.read(cx).clone();let anchor=self.file_context.anchor;
            let menu=cx.new(|cx|{let mut menu=MenuView::new(theme,view_model,anchor,cx);menu.stable_root_position=true;menu.animate_entry=false;menu.icons=icons;menu.lazy_commands=shell_lazy;menu.row_icon=raster_icons;menu});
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
        if id == SEARCH_MENU_ID {
            if let Some(menu) = self.file_context.menu.clone() {
                let theme = self.theme.clone();
                menu.update(cx, |menu, cx| menu.enable_context_filter(theme, cx));
                self.file_context.focus_pending = true;
                cx.notify();
            }
            return;
        }
        if let Some(copy)=self.file_context.copy_only.as_ref() {
            if id==COPY_UNAVAILABLE_PATH_ID && self.copy_only_target_current(copy) {
                // Pure presentation: copy the bound displayed path, not a
                // shell/operation payload and not a new filesystem lookup.
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.target.path.to_string_lossy().into_owned()));
            }
            self.close_file_context(cx);
            return;
        }
        if self.select_registered_pin(id, cx) {
            return;
        }
        let id = match self.file_context.pinned.routes.get(&id).copied() {
            Some(pinned::Route::Command(native)) => native,
            Some(pinned::Route::Expand(_)) => return,
            None => id,
        };
        if id == COMPRESS_ID {
            let Some(current) = self.file_context(cx) else { return; };
            if !self.context_compression_ready(current, cx) { return; }
            self.file_context.pending_compression = Some(current.binding);
            self.file_context.menu = None;
            self.file_context.model = None;
            self.file_context.roots = None;
            self.operations.update(cx, |hub, cx| hub.close_shell_owner(current.binding.owner, cx));
            cx.notify();
            return;
        }
        if matches!(id,REVEAL_ID|PREVIEW_ID) {
            let Some((row,file))=self.context_single_target(cx)else{self.close_file_context(cx);return;};
            let Some(current)=self.file_context(cx)else{return;};
            let action=if id == REVEAL_ID { TargetAction::Reveal } else { TargetAction::Preview };
            self.file_context.pending_target=Some(PendingTarget{binding:current.binding,row,file,action});
            self.file_context.menu=None;self.file_context.model=None;self.file_context.roots=None;
            self.operations.update(cx,|h,cx|h.close_shell_owner(current.binding.owner,cx));cx.notify();return;
        }
        if extension_policy::is_native_menu_fallback(id) {
            if !self.file_context.menu.as_ref().is_some_and(|menu|
                extension_policy::enabled_native_menu_fallback(&menu.read(cx).model, id))
            {
                return;
            }
            self.request_full_file_menu(cx);
            return;
        }
        if let Some(node) = extension_policy::native_node(id) {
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
            let submenu = entry.as_ref().is_some_and(|entry| entry.submenu);
            if !allowed {
                if !submenu {
                    self.close_file_context(cx);
                    self.operation_error("菜单对象已变化，操作未执行，请重新打开菜单".into(), cx);
                }
                return;
            }
            let result=self.operations.update(cx,|h,cx|{
                let result=if submenu{h.shell.controller.expand(binding,node)}else{h.shell.controller.choose_projected(binding,node)};
                if result.is_ok()&&!submenu{h.shell.requested();}cx.notify();result
            });
            record(serde_json::json!({"event":"file_context_projected_choice","node":node,"submenu":submenu,"accepted":result.is_ok(),"error":result.as_ref().err()}));
            match result {
                Ok(()) => {
                    if !submenu { self.file_context.menu = None; self.file_context.model = None; }
                    cx.notify();
                }
                Err(error) if submenu => {
                    self.file_context.native_error = Some(error);
                    self.refresh_file_context(cx);
                }
                Err(error) => { self.close_file_context(cx); self.operation_error(error, cx); }
            }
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
        if spec.command == MenuCommand::MoreOptions {
            self.request_full_file_menu(cx);
            return;
        }
        if !self.file_context_selection_matches(cx) {self.close_file_context(cx);return;}
        self.refresh_file_context(cx);
        let (Some(model),Some(current))=(self.file_context.model.clone(),self.file_context(cx)) else{return;};
        if !model.rows.iter().any(|row|row.spec.command==spec.command && row.disabled.is_none()) {return;}
        if spec.command==MenuCommand::Properties && !matches!(self.file_context.properties,Some(Ok(()))) {return;}
        self.file_context.menu = None;
        self.file_context.model = None;
        self.file_context.roots = None;
        self.file_context.pending_command = Some((current.binding, spec.command));
        self.operations.update(cx, |hub, cx| hub.close_shell_owner(current.binding.owner, cx));
        cx.notify();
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
