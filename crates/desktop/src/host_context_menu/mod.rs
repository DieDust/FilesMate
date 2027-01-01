//! Actual file context menu host. The actor owns selection; chrome_ui owns presentation.
mod hub;
mod policy;
mod lifecycle;
mod extension_policy;
mod compact;
mod customization;
mod pinned;
mod warm;
mod transfer;
pub(crate) use customization::LayoutCache;
pub(crate) use warm::WarmMenu;
pub use hub::Hub;
use crate::*;
use crate::ui_catalog::Glyph;
use crate::chrome_ui::{menu::{MenuView,MenuEvent},model::{Item,Model}};
use fm_application::context_menu::{Binding,Context as MenuContext,MenuModel,ShellBridge,ShellShape};
use fm_application::native_shell_menu::Phase;
use fm_contracts::context_menu::{MenuCommand,MENU_COMMANDS};
use fm_platform_windows::shell_menu::{self, Mode as ShellMode, Target as ShellTarget};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc, sync::mpsc};
pub const ID_BASE:u64=55000;
const REVEAL_ID:u64=56800; const PREVIEW_ID:u64=56801;
const COPY_UNAVAILABLE_PATH_ID:u64=56802;
const SEARCH_MENU_ID: u64 = 56803;
const COMPRESS_ID: u64 = 56804;
const SEND_TO_DEVICE_MENU_ID: u64 = 56805;
const SEND_QUICK_PANEL_ID: u64 = 56806;
const SEND_QR_WEB_ID: u64 = 56807;
const EXTRACT_SUBFOLDER_ID: u64 = 56808;
const EXTRACT_CURRENT_ID: u64 = 56809;
const FILE_HASH_ID: u64 = 56810;
const SPACE_MAP_ID: u64 = 56811;
const CANCEL_WINDOWS_MENU_ID: u64 = 56812;
const SEND_TARGET_SLOTS: u64 = 4; // +0 default inbox, +1 recent[0], +2 recent[1], +3 open Hub folder picker
const SEND_TARGET_MAX: u64 = 16;
const SEND_PEER_BASE_ID: u64 = 56820; // 56820..56884
const SEND_PEER_SUB_BASE_ID: u64 = 56884; // 56884..56900
const SEND_WEBDAV_BASE_ID: u64 = 56900; // 56900..56964
const SEND_WEBDAV_SUB_BASE_ID: u64 = 56964; // 56964..56980
const SEND_SFTP_BASE_ID: u64 = 56980; // 56980..57044
const SEND_SFTP_SUB_BASE_ID: u64 = 57044; // 57044..57060
const SEND_MENU_ID_END: u64 = 57060;
const WINDOWS_EXTENSIONS_ID: u64 = 73203;
const RETRY_EXTENSIONS_ID: u64 = 73204;
const CATALOG_ROW_UNAVAILABLE:&str="selected entry unavailable; refresh required";
const EXTENSION_WAIT: Duration = Duration::from_secs(3);
const FULL_MENU_WAIT: Duration = Duration::from_millis(2500);
const LOCAL_HANDOFF_WAIT: Duration = Duration::from_millis(750);
const NATIVE_ITEM_LIMIT: usize = 64;

const MENU_CLOSING: &str = "上一个系统菜单正在关闭，请稍后重开";

fn menu_is_closing(error: &str) -> bool {
    matches!(error, shell_menu::CLEANUP_PENDING | shell_menu::MENU_BUSY)
}

// Use a different command ID so a late click on Cancel cannot reopen a menu.
fn offer_cancel(items: &mut [Item], full_menu_id: u64) {
    for item in items {
        if item.id == full_menu_id {
            *item = Item::command(CANCEL_WINDOWS_MENU_ID,
                fm_settings::localization::tr("context.cancel_windows_menu"));
        } else if let crate::chrome_ui::model::Kind::Submenu(children) = &mut item.kind {
            offer_cancel(children, full_menu_id);
        }
    }
}

// Keep diagnostics in the trace. Raw helper errors are not translated menu text.
fn full_menu_failure_key(error: &str) -> &'static str {
    if menu_is_closing(error) {
        MENU_CLOSING
    } else if error.contains("Reparse") || error.contains("重解析") || error.contains("链接") {
        "无法打开 Windows 完整菜单（目标位于链接目录）"
    } else if error.contains("Mixed-parent") {
        "无法打开 Windows 完整菜单（跨目录多选不支持）"
    } else if error.contains("timeout") || error.contains("timed out") || error.contains("超时")
        || error == fm_settings::localization::tr("context.reason.windows_timeout")
    {
        "无法打开 Windows 完整菜单（系统响应超时）"
    } else if error.contains("Access") || error.contains("拒绝访问") || error.contains("os error 5") {
        "无法打开 Windows 完整菜单（权限受限）"
    } else {
        "context.compact.full_menu_failed"
    }
}

/// Fill user groups and commands discovered after shell enumeration. The
/// renderer always prefers a real extension icon over this fallback.
fn fill_dynamic_icons(model: &Model, icons: &mut BTreeMap<u64, chrome_ui::Icon>) {
    use chrome_ui::model::Kind;
    fn visit(items: &[Item], icons: &mut BTreeMap<u64, chrome_ui::Icon>) {
        for item in items {
            let glyph = match &item.kind {
                Kind::Separator | Kind::Heading => continue,
                Kind::Submenu(children) => {
                    visit(children, icons);
                    if extension_policy::native_node(item.id).is_some() || pinned::is_pin(item.id) {
                        Glyph::ContextMenu
                    } else {
                        Glyph::MoreActions
                    }
                }
                Kind::Command if extension_policy::is_native_menu_fallback(item.id) => Glyph::More,
                Kind::Command => Glyph::ContextMenu,
            };
            icons.entry(item.id).or_insert_with(|| glyph.into());
        }
    }
    visit(&model.items, icons);
    if let Some(quick) = &model.quick {
        visit(quick, icons);
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn dynamic_groups_keep_known_icons_and_cover_nested_actions() {
    let mut model = Model::plain(vec![Item::heading("Status"), Item::separator(),
        Item::submenu(8_100_012, "A", vec![Item::command(101, "Open"),
            Item::submenu(7_970_013, "B", vec![Item::command(7_970_102, "Vendor").enabled(false)])])]);
    model.quick = Some(vec![Item::command(8_080_003, "Custom")]);
    let mut icons = BTreeMap::from([(101, chrome_ui::Icon::Shared(Glyph::Open))]);
    fill_dynamic_icons(&model, &mut icons);
    assert_eq!(icons.len(), 5);
    assert!(matches!(icons[&101], chrome_ui::Icon::Shared(Glyph::Open)));
    assert!(matches!(icons[&8_100_012], chrome_ui::Icon::Shared(Glyph::MoreActions)));
    for id in [7_970_013, 7_970_102, 8_080_003] {
        assert!(matches!(icons[&id], chrome_ui::Icon::Shared(Glyph::ContextMenu)));
    }
}

struct FullMenuRequest {
    deadline: Instant,
    started: bool,
}

#[derive(Clone)]
enum LocationMenuTarget {
    Reference(crate::main_menu::reference_context::Capture),
    Background { ticket: Ticket, directory: LocatedFile },
}

impl LocationMenuTarget {
    fn is_current(&self, browser: &Browser, cx: &App) -> bool {
        match self {
            Self::Reference(capture) => browser.reference_capture_matches(capture, cx),
            Self::Background { ticket, directory } => {
                let tab = &browser.tabs[browser.active];
                tab.kind == TabKind::Directory && !tab.unavailable && !tab.relocating
                    && tab.view.as_ref().is_some_and(|view|
                        view.ticket == *ticket && view.root_file.as_ref() == Some(directory))
            }
        }
    }

    fn file(&self) -> &LocatedFile {
        match self {
            Self::Reference(capture) => &capture.file,
            Self::Background { directory, .. } => directory,
        }
    }
}

#[derive(Clone)]
struct LocationMenu {
    target: LocationMenuTarget,
    screen: (i32, i32),
    deadline: Instant,
    shown: bool,
}
impl FullMenuRequest {
    fn new() -> Self {
        Self { deadline: Instant::now() + FULL_MENU_WAIT, started: false }
    }
}
#[derive(Clone,PartialEq,Eq)]
struct DisplayedTarget {
    index:usize,
    key:fm_contracts::item_interaction::ItemKey,
    path:PathBuf,
}
impl DisplayedTarget {
    fn matches_file(&self, row: RowId, file: &LocatedFile) -> bool {
        // A provisional scan row acquires its catalog RowId when the scan commits.
        (row == self.key.row || (self.key.row.0 < 0 && row.0 > 0))
            && file.id == self.key.file && file.path == self.path
    }

    fn is_primary(&self, view: &ViewSummary) -> bool {
        view.primary.as_ref().is_some_and(|(row, entry)|
            self.matches_file(*row, &entry.file))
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

#[derive(Debug, PartialEq, Eq)]
enum ContextSelection {
    Wait,
    Capture,
    Reselect,
    Cancel,
}

impl PendingSelection {
    fn next(&self, view: &ViewSummary, target: &DisplayedTarget, in_flight: bool) -> ContextSelection {
        if view.ticket != self.ticket || view.query_generation != self.query {
            return ContextSelection::Cancel;
        }
        // SelectVisibleRow can publish an intermediate clear while a provisional
        // row resolves, or publish a superseded click before this one's receipt.
        if in_flight {
            return ContextSelection::Wait;
        }
        let selection_changed = view.selection_revision != self.selection;
        if selection_changed && view.selected == 1 && target.is_primary(view) {
            ContextSelection::Capture
        } else if !self.sent || view.revision > self.revision || selection_changed {
            ContextSelection::Reselect
        } else {
            ContextSelection::Wait
        }
    }
}

#[derive(Clone, Copy)]
struct MenuSelectionShape {
    count: usize,
    directories: usize,
}

impl MenuSelectionShape {
    // Reserve a row before anchoring the menu, without probing the filesystem
    // or granting access to the file before the selection receipt.
    fn shows_compression(self, path: &std::path::Path) -> bool {
        self.count == 1 && self.directories == 0 && crate::file_compression::supported(path)
    }

    fn while_confirming(self, mut context: MenuContext) -> MenuContext {
        // This shape belongs to the clicked row (or the already selected group).
        // The action model still sees SelectionPending until the actor replies.
        context.selected = self.count;
        context.selected_directories = self.directories;
        context
    }
}

#[derive(PartialEq, Eq)]
struct PresentationStamp {
    context: MenuContext,
    shell_block: Option<&'static str>,
    bridge: ShellBridge,
    preferences_revision: u64,
    recursive: Option<(RowId, bool)>,
    properties: Option<Result<(), String>>,
    compression: Option<(bool, bool)>,
    native: Option<(u64, usize, usize, bool)>,
    package_preview: bool,
    native_error: Option<String>,
    full_menu_failed: bool,
}

#[derive(Default)]
pub struct State {
    generation:u64,
    pinned: pinned::Pinned,
    location_menu: Option<LocationMenu>,
    pending:Option<PendingSelection>,
    capture_pending:bool,
    capture_deadline:Option<Instant>,
    capture_retry:Option<Instant>,
    displayed_target:Option<DisplayedTarget>,
    displayed_selection:Option<MenuSelectionShape>,
    selection_failed:Option<lifecycle::SelectionStamp>,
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
    extension_deadline: Option<Instant>,
    extension_timed_out: bool,
    full_menu: Option<FullMenuRequest>,
    native_choice_pending: bool,
    full_menu_failed: bool,
    properties_pending:Option<mpsc::Receiver<Result<(),String>>>,
    probe_deadline: Option<Instant>,
    properties_cancel: Option<Cancel>,
    compression_probe: Option<mpsc::Receiver<bool>>,
    compression_supported: bool,
    compression_slot: bool,
    native_error:Option<String>,
    properties:Option<Result<(),String>>,
    pub menu:Option<Entity<MenuView>>,
    command_nodes: Rc<RefCell<BTreeMap<u64, u64>>>,
    model:Option<MenuModel>,
    pending_command:Option<(Binding,MenuCommand)>,
    pending_target:Option<PendingTarget>,
    custom_tools:Vec<fm_settings::external_tools::Tool>,
    pending_tool:Option<(Binding, fm_settings::external_tools::Tool, Vec<LocatedFile>)>,
    pending_compression:Option<Binding>,
    handoff_deadline: Option<Instant>,
    presentation_stamp: Option<PresentationStamp>,
    transfer_menu: Option<transfer::TransferMenu>,
    anchor:Point<Pixels>,
    screen:Option<(i32,i32)>,
    focus_pending:bool,
    recursive_folder:Option<(RowId,FileId)>,
}
impl State {
    fn cancel_roots(&mut self) {
        if let Some(cancel) = self.roots_cancel.take() {
            cancel.cancel();
        }
        self.roots = None;
    }

    fn awaiting_handoff(&self) -> bool {
        self.full_menu.is_some() || self.handoff_deadline.is_some()
            || self.location_menu.as_ref().is_some_and(|request| !request.shown)
    }

    fn native_choice_started(&mut self) {
        self.full_menu = None;
        self.menu = None;
        self.model = None;
        self.opened_at = None;
        self.native_choice_pending = true;
    }

    fn begin_extension_retry(&mut self, generation: u64) {
        self.cancel_roots();
        self.generation = generation;
        if let Some(binding) = self.binding.as_mut() {
            binding.menu_generation = generation;
        }
        self.native_error = None;
        self.native_probe_started = false;
        self.extension_deadline = None;
        self.extension_timed_out = false;
        self.pinned.settled = false;
        self.pinned.routes.clear();
        self.presentation_stamp = None;
        self.command_nodes = Default::default();
    }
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
    // The native-only path has no MenuView to receive Escape/outside clicks.
    pub(crate) fn dismiss_pending_shell_menu(&mut self, cx: &mut Context<Self>) -> bool {
        if self.file_context.menu.is_some() || !self.file_context.awaiting_handoff() { return false; }
        self.close_file_context(cx);
        true
    }

    // Idle windows may have no more input or helper replies to drive a timeout.
    fn wake_file_menu_at(&self, deadline: Instant, cx: &mut Context<Self>) {
        let generation = self.file_context.generation;
        cx.spawn(async move |owner, cx| {
            Timer::after(deadline.saturating_duration_since(Instant::now())).await;
            let _ = owner.update(cx, |s, cx| {
                if s.file_context.generation == generation { s.poll_file_context(cx); }
            });
        }).detach();
    }

    fn begin_full_menu(&mut self, cx: &mut Context<Self>) {
        let request = FullMenuRequest::new();
        self.wake_file_menu_at(request.deadline, cx);
        self.file_context.full_menu = Some(request);
    }
    pub(crate) fn toggle_windows_native_menu(&mut self, cx: &mut Context<Self>) {
        self.close_file_context(cx);
        self.file_context_warm.clear();
        self.preferences.update(cx, |state, cx| {
            state.change(|prefs| prefs.context_menu.windows_native_menu = !prefs.context_menu.windows_native_menu, cx);
        });
    }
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
    fn file_context_binding(&self, cx: &Context<Self>) -> Option<Binding> {
        let tab=self.tabs.get(self.active)?;
        if !matches!(tab.kind,TabKind::Directory|TabKind::Search){return None;}
        let v=tab.view.as_ref()?;
        Some(Binding{owner:cx.entity_id().as_u64(),ticket:v.ticket,revision:v.revision,
            query_generation:v.query_generation,selection_epoch:v.selection_revision,
            menu_generation:self.file_context.generation})
    }
    fn file_context(&self,cx:&Context<Self>)->Option<MenuContext> {
        let binding = self.file_context_binding(cx)?;
        let v = self.tabs[self.active].view.as_ref()?;
        let h=self.operations.read(cx);
        Some(MenuContext{
            binding,
            selected:v.selected,selected_directories:usize::from(v.selected==1 && v.primary.as_ref().is_some_and(|(_,e)|e.is_dir)),
            // A background scan may still publish Loading after these selected FileIds resolved.
            selected_unavailable:self.file_context.selection_failed.is_some()
                || matches!(v.state,LoadState::Failed(_)|LoadState::Cancelled)
                || (matches!(v.state,LoadState::Loading) && !lifecycle::can_use_capture(
                    v.selected,self.file_context.files.len(),self.file_context.capture_pending,
                    self.file_context.selection.as_ref().is_some_and(|stamp|stamp.matches(v)))) ,
            selection_pending:self.file_context.pending.is_some() || self.file_context.capture_pending,
            destination_ready:v.root_file.is_some(),
            clipboard_available:crate::transfer_ui::remote_clipboard_available(cx) || fm_platform_windows::file_clipboard::paste_available(),
            mutation_blocked:!h.shell_available(),
        })
    }
    pub(crate) fn open_file_context(&mut self, index: usize, expected: fm_contracts::item_interaction::ItemKey,
        painted_file: &LocatedFile, anchor: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>,
    ) -> bool {
        if painted_file.id != expected.file { return false; }
        let mut target = DisplayedTarget { index, key: expected, path: painted_file.path.clone() };
        // Input may still belong to a just-painted provisional row. Resolve
        // the same file in the current view if its row number or index shifted.
        let Some(index) = self.context_target_index(&target) else { return false; };
        let Some(row) = self.row(index).cloned() else { return false; };
        let Some(key) = self.interaction_key(index) else { return false; };
        target.index = index;
        target.key = key;
        let tab = &self.tabs[self.active];
        let Some(view) = &tab.view else { return false; };
        let already_selected = !self.selection_intent_pending() && if view.selected == 1 {
            target.is_primary(view)
        } else {
            view.selected > 1 && row.selected && self.directory_selection_is_fresh(index)
        };
        let count = if already_selected { view.selected } else { 1 };
        record(serde_json::json!({"event":"file_context_requested","count":count,
            "selected":already_selected,"folder":row.entry.is_dir}));
        let screen = physical_point(self.native_handle, anchor, window.scale_factor());
        let native = self.preferences.read(cx).prefs.context_menu.windows_native_menu
            && row.available && screen.is_some() && count <= NATIVE_ITEM_LIMIT;
        if !native {
            if already_selected {
                self.retain_dismissed_inventory(cx);
            }
            self.prepare_file_context_for_item(index, key, warm::Prepare::Menu, cx);
        }
        self.close_file_context(cx);
        self.close_chrome_menu();
        self.close_view_menu(cx);self.menu=false;self.item_interaction.cancel_context();
        self.file_context.generation=next();
        self.file_context.opened_at = Some(Instant::now());
        let layout = self.file_context_layout.get(&self.preferences.read(cx).prefs.context_menu);
        self.file_context.pinned = layout.pinned();
        self.file_context.recursive_folder=(self.recursive_view() && row.entry.is_dir && !row.entry.is_link)
            .then_some((row.id,row.entry.file.id));
        self.file_context.anchor=anchor;
        self.file_context.screen=screen;
        self.file_context.displayed_target = Some(target);
        self.file_context.displayed_selection = Some(MenuSelectionShape {
            count,
            directories: usize::from(count == 1 && row.entry.is_dir),
        });
        if !row.available {
            // No selection/FS probe is needed to copy already rendered text;
            // never open a Shell helper or obtain mutation authority here.
            self.file_context_warm.clear();
            return self.show_copy_only_file_context(cx);
        }
        if native {
            if !window.is_window_active() {
                window.activate_window();
            }
            self.file_context_warm.clear();
            self.begin_full_menu(cx);
        } else {
            self.file_context_warm.cancel_hover();
            self.poll_file_context_warmth(cx);
        }
        if !already_selected {
            let Some(v)=self.tabs[self.active].view.as_ref() else{return false;};
            self.file_context.pending=Some(PendingSelection{ticket:v.ticket,query:v.query_generation,revision:v.revision,
                selection:v.selection_revision,sent:true,deadline:Instant::now()+Duration::from_secs(3)});
            self.select_model(index,Modifiers::default(),cx);
        } else {self.capture_file_context(cx);}
        if !native {
            self.refresh_file_context(cx);
            self.file_context.focus_pending=true;
        }
        cx.notify();
        true
    }
    pub(crate) fn keyboard_file_context(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let Some(index)=self.tabs[self.active].view.as_ref().and_then(|v|v.primary_index) else{return;};
        let Some(key)=self.interaction_key(index) else{return;};
        let node = self.semantic_row_id(self.tabs[self.active].session.id, key.row);
        let anchor = self.accessibility_frame.as_ref().and_then(|frame| semantic::menu_anchor(frame, node, window))
            .unwrap_or(point(px(120.), px(150.)));
        let Some(painted_file) = self.row(index).map(|row| row.entry.file.clone()) else { return; };
        self.open_file_context(index, key, &painted_file, anchor, window, cx);
    }
    fn capture_file_context(&mut self,cx:&mut Context<Self>) {
        if self.pending_operations.len() >= 4 {
            self.file_context_capture_failed(fm_settings::localization::tr("选择捕获队列已满").into(), cx);
            return;
        }
        let Some(current)=self.file_context(cx) else{return;};
        self.file_context.capture_deadline.get_or_insert_with(|| Instant::now() + Duration::from_secs(3));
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
                .is_some_and(|(_,entry)|!files.contains(&entry.file)) {return;}
        self.file_context.capture_pending=false;
        self.file_context.capture_deadline=None;
        self.file_context.capture_retry=None;
        if self.file_context.full_menu.is_some() {
            let parent = files.first().and_then(|file| file.path.parent());
            if files.iter().all(|file| file.path.parent() == parent) {
                self.file_context.files = files;
                self.poll_file_context(cx);
                cx.notify();
                return;
            }
            // The Windows helper accepts one parent per item selection.
            self.file_context.full_menu = None;
            self.file_context.focus_pending = true;
        }
        self.finish_compact_file_context(binding, files, cx);
    }

    fn finish_compact_file_context(&mut self, binding: Binding, files: Vec<LocatedFile>, cx: &mut Context<Self>) {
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
            let wake = self.directories.wake_handle();
            if std::thread::Builder::new().name("fm-menu-file-types".into()).spawn(move || {
                let result = possible.iter().any(|path| std::fs::metadata(path).is_ok_and(|info| info.is_file()));
                if tx.send(result).is_ok() { wake.notify(); }
            }).is_ok() {
                self.file_context.compression_probe = Some(rx);
                self.file_context.compression_slot = true;
            }
        }
        self.file_context.files=files;
        // The saved layout supplies placement. Windows determines applicability.
        self.file_context.pinned.requested = !self.file_context.files.is_empty()
            && self.file_context_layout.get(&self.preferences.read(cx).prefs.context_menu).shows_shell_items;
        // The helper rejects oversized selections before reading a single row.
        // Keep all local commands and explain the native limit immediately.
        if self.file_context.pinned.requested && self.file_context.files.len() > NATIVE_ITEM_LIMIT {
            self.file_context.native_error = Some(fm_settings::localization::tr("原生菜单支持 1–64 个所选项目").into());
        }
        // The actor's selection reply can arrive between UI ticks. Use roots that
        // are already verified before transferring this request to the live menu.
        self.poll_file_context_warmth(cx);
        if let Some(prepared) = self.file_context_warm.take(binding, &self.file_context.files) {
            match prepared {
                warm::Prepared::Roots(roots, cancel) => {
                    self.file_context.roots = Some(roots);
                    self.file_context.roots_cancel = Some(cancel);
                    self.file_context.native_probe_started = true;
                }
                warm::Prepared::Native { controller, reopened } => {
                    let owner = cx.entity().downgrade();
                    let files = self.file_context.files.clone();
                    self.file_context.native_probe_started = self.operations.update(cx, |hub, cx| {
                        if !hub.shell.controller.is_stopped() || hub.shell.reservation.is_some() { return false; }
                        hub.shell = Hub { controller, owner: Some(owner), files, ..Hub::default() };
                        cx.notify();
                        true
                    });
                    if self.file_context.native_probe_started {
                        record(serde_json::json!({"event":"file_context_inventory_adopted",
                            "menu_generation":binding.menu_generation,"reopened":reopened}));
                    }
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
        let wake = self.directories.wake_handle();
        let cancel = Cancel::default();
        self.file_context.properties_cancel = Some(cancel.clone());
        let deadline = Instant::now() + EXTENSION_WAIT;
        self.file_context.probe_deadline = Some(deadline);
        self.wake_file_menu_at(deadline, cx);
        match std::thread::Builder::new().name("fm-menu-properties".into()).spawn(move || {
            let result = fm_platform_windows::shell_commands::properties_available_scoped(
                &files, &scope, &cancel);
            if tx.send(result).is_ok() { wake.notify(); }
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
        let wake = self.directories.wake_handle();
        match std::thread::Builder::new().name("fm-menu-capture-roots".into()).spawn(move || {
            let result = fm_platform_windows::shell_menu::capture_roots_scoped(
                &files, &scope, &cancel);
            let _ = tx.send(result);
            wake.notify();
        }) {
            Ok(_) => self.file_context.roots = Some(rx),
            Err(error) => self.file_context.native_error = Some(error.to_string()),
        }
        record(serde_json::json!({"event":"file_context_native_prepare",
            "menu_generation":self.file_context.generation,"launcher":!self.is_primary}));
    }
    fn take_file_context_roots(&mut self) -> Option<Result<Vec<LocatedFile>, String>> {
        let result = match self.file_context.roots.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Disconnected) => Err("Root capture stopped".into()),
            Err(mpsc::TryRecvError::Empty) => return None,
        };
        self.file_context.roots = None;
        self.file_context.roots_cancel = None;
        Some(result)
    }

    fn open_file_context_helper(&mut self, binding: Binding, roots: Vec<LocatedFile>,
        mode: ShellMode, target: ShellTarget, cx: &mut Context<Self>) -> Result<(), String> {
        let helper = helper_path()?;
        let files = self.file_context.files.clone();
        if files.is_empty() || files.len() > NATIVE_ITEM_LIMIT {
            return Err(fm_settings::localization::tr("原生菜单支持 1–64 个所选项目").into());
        }
        let owner = cx.weak_entity();
        self.operations.update(cx, |hub, cx| {
            if !hub.shell.controller.is_stopped() || hub.shell.reservation.is_some() {
                return Err(shell_menu::CLEANUP_PENDING.into());
            }
            hub.shell = Hub::default();
            let wake = hub.runtime.wake_handle();
            hub.shell.controller.open_notifying(&helper, binding, shell_menu::Request {
                version: shell_menu::VERSION,
                token: 1,
                parent_pid: std::process::id(),
                owner: self.native_handle as i64,
                mode, target, roots, extended: false,
                files: files.clone(),
            }, std::sync::Arc::new(move || wake.notify()))?;
            hub.shell.files = files;
            hub.shell.owner = Some(owner);
            cx.notify();
            Ok(())
        })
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
            // Scan epochs can advance without publishing a new view revision.
            // A bounded retry takes a fresh capture of the same UI selection.
            self.file_context.capture_retry=Some(Instant::now()+Duration::from_millis(75));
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
    pub(crate) fn file_context_capture_timed_out(&mut self, binding: Option<Binding>, cx: &mut Context<Self>) {
        if let Some(binding) = binding && self.file_context.binding != Some(binding) { return; }
        // A missing selection receipt leaves no commands to offer. Revoke the
        // old click so the next right-click starts with a fresh selection.
        self.close_file_context(cx);
        self.operation_error(fm_settings::localization::tr("目标核验超时，操作未执行").into(), cx);
    }
    fn file_context_capture_failed(&mut self, error: String, cx: &mut Context<Self>) {
        if self.file_context.full_menu.is_some() && self.file_context.menu.is_none() {
            self.close_file_context(cx);
            self.operation_error(error, cx);
            return;
        }
        if !self.is_primary && self.quick_projection_current() && self.show_copy_only_file_context(cx) {
            return;
        }
        let stamp = self.tabs[self.active].view.as_ref().map(lifecycle::SelectionStamp::from_view);
        if let Some(stamp) = stamp
            && self.file_context.displayed_target.as_ref().is_some_and(|target| self.context_target_index(target).is_some())
        {
            // Keep feedback at the click position while this exact target is
            // still visible, with no captured files or dispatch authority.
            self.pending_operations.retain(|_, action| !matches!(action, CapturedAction::ContextMenu(_)));
            self.file_context.pending = None;
            self.file_context.capture_pending = false;
            self.file_context.capture_deadline = None;
            self.file_context.capture_retry = None;
            self.file_context.binding = None;
            self.file_context.selection = None;
            self.file_context.selection_failed = Some(stamp);
            self.file_context.files.clear();
            self.file_context.cancel_roots();
            self.refresh_file_context(cx);
        } else {
            self.close_file_context(cx);
        }
        self.operation_error(error, cx);
    }
    fn context_target_index(&self, target: &DisplayedTarget) -> Option<usize> {
        if !self.directory_projection_current() || (!self.is_primary && !self.quick_projection_current()) {
            return None;
        }
        let tab = self.tabs.get(self.active)?;
        let view = tab.view.as_ref()?;
        if view.ticket != target.key.ticket || view.query_generation != target.key.query_generation { return None; }
        if tab.cache.get(&target.index).is_some_and(|row| target.matches_file(row.id, &row.entry.file)) {
            return Some(target.index);
        }
        tab.cache.iter().find_map(|(&index, row)| target.matches_file(row.id, &row.entry.file).then_some(index))
    }
    fn displayed_target_matches(&self,target:&DisplayedTarget)->bool {
        if !self.is_primary { return self.context_target_index(target).is_some(); }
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
        self.file_context.cancel_roots();
        let model=Model::plain(vec![
            Item::heading(fm_settings::localization::tr("context.reason.unavailable")),
            Item::command(COPY_UNAVAILABLE_PATH_ID,fm_settings::localization::tr("复制路径")),
        ]);
        let icons=std::collections::BTreeMap::from([
            (COPY_UNAVAILABLE_PATH_ID,chrome_ui::Icon::Shared(Glyph::CopyPath)),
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
        if !self.is_primary { return self.context_target_index(&copy.target).is_some(); }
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
    fn retain_dismissed_inventory(&mut self, cx: &mut Context<Self>) {
        let Some(binding) = self.file_context.binding else { return; };
        if self.file_context.menu.is_none() || self.file_context.files.is_empty()
            || self.file_context.full_menu.is_some() || self.file_context.native_error.is_some()
            || self.file_context_binding(cx) != Some(binding)
            || !self.file_context_selection_matches(cx)
        {
            return;
        }
        let retained = self.operations.update(cx, |hub, cx| {
            if !hub.shell_available() || hub.shell.reservation.is_some()
                || hub.shell.files != self.file_context.files || hub.shell.controller.inventory_pending()
            {
                return None;
            }
            let expires = hub.shell.controller.park_for_reopen(binding)?;
            let old = std::mem::take(&mut hub.shell);
            cx.notify();
            Some((old.controller, old.files, expires))
        });
        if let Some((controller, files, expires)) = retained {
            self.file_context_warm.retain(controller, files, expires);
        }
    }

    #[track_caller]
    pub(crate) fn close_file_context(&mut self,cx:&mut Context<Self>) {
        let site=std::panic::Location::caller();
        record(serde_json::json!({"event":"file_context_closed_at","line":site.line(),"file":site.file(),"phase":format!("{:?}",self.operations.read(cx).shell.controller.phase())}));
        let owner=cx.entity_id().as_u64();
        self.operations.update(cx,|h,cx|h.close_shell_owner(owner,cx));
        self.pending_operations.retain(|_,a|!matches!(a,CapturedAction::ContextMenu(_)|CapturedAction::ContextMenuAuthorize{..}));
        self.file_context.cancel_roots();
        if let Some(cancel) = self.file_context.properties_cancel.take() { cancel.cancel(); }
        self.file_context=State::default();
        self.accessibility_epoch=self.accessibility_epoch.wrapping_add(1);
        self.restore_list_focus=true;
        cx.notify();
    }

    pub(crate) fn open_reference_shell(&mut self, capture: crate::main_menu::reference_context::Capture,
        screen: (i32,i32), cx: &mut Context<Self>) {
        if !self.reference_capture_matches(&capture, cx) || !self.operations.read(cx).shell_available() {
            self.operation_error(fm_settings::localization::tr("引用已变化或文件操作正在进行。").into(),cx);
            return;
        }
        self.open_location_shell(LocationMenuTarget::Reference(capture), screen, cx);
    }

    pub(crate) fn open_directory_background_shell(&mut self, anchor: Point<Pixels>,
        window: &Window, cx: &mut Context<Self>) -> bool {
        let tab = &self.tabs[self.active];
        if !self.preferences.read(cx).prefs.context_menu.windows_native_menu
            || tab.kind != TabKind::Directory || tab.unavailable || tab.relocating
            || !tab.directory_projection_current() || !self.operations.read(cx).shell_available()
        {
            return false;
        }
        let Some(view) = tab.view.as_ref() else { return false; };
        let Some(directory) = view.root_file.clone() else { return false; };
        let Some(screen) = physical_point(self.native_handle, anchor, window.scale_factor()) else { return false; };
        let target = LocationMenuTarget::Background { ticket: view.ticket, directory };
        self.close_chrome_menu();
        self.close_view_menu(cx);
        self.menu = false;
        self.directory_marquee_cancel(cx);
        self.open_location_shell(target, screen, cx);
        self.file_context.anchor = anchor;
        true
    }

    fn open_location_shell(&mut self, target: LocationMenuTarget, screen: (i32, i32), cx: &mut Context<Self>) {
        self.close_file_context(cx);
        self.file_context.generation = next();
        self.file_context.files.push(target.file().clone());
        let deadline = Instant::now() + FULL_MENU_WAIT;
        self.file_context.location_menu = Some(LocationMenu { target, screen, deadline, shown: false });
        self.wake_file_menu_at(deadline, cx);
        self.start_file_context_native_probe(cx);
        cx.notify();
    }

    fn native_properties(&mut self, session: u64, file: LocatedFile, cx: &mut Context<Self>) {
        self.operations.update(cx, |hub, _| hub.shell.dismiss_feedback());
        self.close_file_context(cx);
        let request = SystemRequest {
            schema: SYSTEM_COMMAND_SCHEMA, id: next(), session, origin: CommandOrigin::Menu,
            command: SystemCommand::Properties, files: vec![file],
        };
        let owner = self.native_handle;
        self.operations.update(cx, |hub, cx| hub.system(request, owner, cx));
    }
    fn poll_location_shell(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(LocationMenu { target, screen, deadline, shown }) = self.file_context.location_menu.clone() else { return false; };
        if !target.is_current(self, cx) {
            self.close_file_context(cx);
            return true;
        }
        if !shown && Instant::now() >= deadline {
            self.fail_full_file_menu(shell_menu::MENU_TIMEOUT.into(), cx);
            return true;
        }
        let Some(binding) = self.file_context.binding else {
            let hub = self.operations.read(cx);
            if hub.shell_available() && hub.shell.controller.is_stopped() && hub.shell.reservation.is_none()
                && !shell_menu::helper_slot_busy()
                && let Some(roots) = self.take_file_context_roots()
            {
                let generation = self.file_context.generation;
                let (ticket, mode, kind) = match target {
                    LocationMenuTarget::Reference(capture) => (
                        Ticket { session: capture.session, lane: Lane::Query, generation: capture.generation },
                        ShellMode::Interactive, ShellTarget::Items),
                    LocationMenuTarget::Background { ticket, .. } => (ticket, ShellMode::PopupOnly, ShellTarget::DirectoryBackground),
                };
                let binding = Binding { owner: cx.entity_id().as_u64(), ticket, revision: 0,
                    query_generation: 0, selection_epoch: generation, menu_generation: generation };
                match roots.and_then(|roots| self.open_file_context_helper(binding, roots, mode, kind, cx)) {
                    Ok(()) => self.file_context.binding = Some(binding),
                    Err(error) => self.fail_full_file_menu(error, cx),
                }
            } else if let Some(error) = self.file_context.native_error.clone() {
                self.fail_full_file_menu(error, cx);
            }
            return true;
        };
        let hub=self.operations.read(cx);
        if hub.shell.controller.binding()!=Some(binding)
            || hub.shell.files.as_slice()!=std::slice::from_ref(target.file()) {
            self.close_file_context(cx);return true;
        }
        let phase=hub.shell.controller.phase().clone();
        if let Some(action) = hub.shell.controller.selected_host_action() {
            // Location and exact identity were re-checked above. Never reuse
            // this selection as a shell offset or paste into a newer tab.
            match action {
                shell_menu::HostAction::Properties => self.native_properties(binding.ticket.session, target.file().clone(), cx),
                shell_menu::HostAction::Paste { sequence } => {
                    self.operations.update(cx, |hub, _| hub.shell.dismiss_feedback());
                    self.close_file_context(cx);
                    if let LocationMenuTarget::Background { ticket, directory } = target
                        && self.ready_paste_target(cx) == Some((directory, ticket))
                    {
                        self.waiting_file_paste = None;
                        self.paste_files_sequence(Some(sequence), 0, cx);
                    }
                }
            }
            return true;
        }
        let selected_new_folder = hub.shell.controller.selected_is_new_folder();
        let reservation=hub.shell.reservation;
        if phase == Phase::AwaitingAuthorization
            && selected_new_folder
            && matches!(target, LocationMenuTarget::Background { .. })
            && reservation.is_none()
        {
            // Handle Windows native "New -> Folder" through FilesMate's own zero-flash
            // inline-create flow so it appears immediately focused in rename mode without
            // triggering an external read-pause/resync flash.
            self.operations.update(cx, |hub, _| hub.shell.dismiss_feedback());
            self.close_file_context(cx);
            self.new_file_format(fm_contracts::NewFileFormat::Folder, cx);
            self.workspace_policy.focus_inline_rename = true;
            if let Some(handle) = self.session_window {
                let entity = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        window.activate_window();
                        let _ = entity.update(cx, |browser, cx| {
                            if browser.workspace_policy.inline_create.is_some() {
                                let focus = browser.name_input.read(cx).focus.clone();
                                window.focus(&focus);
                            }
                        });
                    });
                });
            }
            return true;
        }
        let result=match phase {
            Phase::Ready if !shown =>self.operations.update(cx,|hub,cx|{
                if !hub.shell_available(){return Err(fm_settings::localization::tr("文件操作正在进行，未打开系统菜单。").into());}
                let label = matches!(target, LocationMenuTarget::Background { .. })
                    .then(|| fm_settings::localization::tr("粘贴").to_owned());
                hub.shell.controller.show_with_paste(binding, screen.0, screen.1, label)?;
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
            Phase::Failed(ref message)=>Err(message.clone()),
            Phase::Closed|Phase::Submitted=>{self.close_file_context(cx);Ok(())},
            _=>Ok(()),
        };
        if let Err(error)=result {
            if !shown || error == shell_menu::MENU_TIMEOUT {
                self.fail_full_file_menu(error, cx);
            } else {
                self.close_file_context(cx);
                self.operation_error(error,cx);
            }
        } else if phase == Phase::Ready && let Some(request) = &mut self.file_context.location_menu {
            request.shown = true;
        }
        true
    }
    fn retain_launcher_file_menu(&mut self, previous: Binding, current: Binding,
        cx: &mut Context<Self>) -> bool {
        let state = &self.file_context;
        if self.is_primary || !self.quick_projection_current() || state.menu.is_none()
            || state.authorization_capture.is_some() || state.authorization_verified.is_some()
            || state.pending_command.is_some() || state.pending_target.is_some() || state.pending_tool.is_some()
            || state.pending_compression.is_some()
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
        state.cancel_roots();
        if let Some(cancel) = state.properties_cancel.take() { cancel.cancel(); }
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
        let controller = &self.operations.read(cx).shell.controller;
        let bound = self.file_context.binding.is_some() && self.file_context.binding == controller.binding();
        let inventory_pending = self.file_context.pinned.requested && !self.file_context.pinned.settled;
        let expansion_pending = bound && controller.expansion_pending();
        let now = Instant::now();
        if inventory_pending || expansion_pending {
            let deadline = self.arm_extension_deadline(now, cx);
            if now >= deadline {
                self.file_context.extension_timed_out = true;
                self.file_context.native_error = Some(fm_settings::localization::tr("context.compact.extensions_timeout").into());
                self.file_context.cancel_roots();
                if bound {
                    self.operations.update(cx, |hub, cx| hub.close_shell_owner(current.binding.owner, cx));
                }
                self.refresh_file_context(cx);
                record(serde_json::json!({"event":"file_context_extension_timeout",
                    "menu_generation":self.file_context.generation}));
                return;
            }
        } else {
            self.file_context.extension_deadline = None;
        }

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
        let hub = self.operations.read(cx);
        let controller = &hub.shell.controller;
        if !bound || expansion_pending || controller.phase() != &Phase::Ready || controller.branches().contains_key(&node)
            || current.selection_pending || current.selected_unavailable || !hub.shell_available()
            || !self.file_context_selection_matches(cx)
            || !controller.projected_item(node).is_some_and(|entry| entry.enabled && entry.submenu && !entry.owner_drawn)
        {
            return;
        }
        self.arm_extension_deadline(now, cx);
        self.invoke_file_context(id, cx);
    }

    fn arm_extension_deadline(&mut self, now: Instant, cx: &mut Context<Self>) -> Instant {
        // Polling an open branch must never renew a stalled expansion.
        if let Some(deadline) = self.file_context.extension_deadline { return deadline; }
        let deadline = now + EXTENSION_WAIT;
        self.file_context.extension_deadline = Some(deadline);
        self.wake_file_menu_at(deadline, cx);
        deadline
    }

    // A retry only re-reads the current, verified selection. Never replay a
    // click, show a native popup, or interrupt an authorized Shell operation.
    fn retry_file_context_extensions(&mut self, cx: &mut Context<Self>) {
        let Some(current) = self.file_context(cx) else {
            return;
        };
        let state = &self.file_context;
        if !state.pinned.requested
            || !state.pinned.settled
            || state.full_menu.is_some()
            || state.full_menu_failed
            || state.native_choice_pending
            || state
                .presentation_stamp
                .as_ref()
                .is_none_or(|p| p.native_error.is_none())
            || state.authorization_capture.is_some()
            || state.authorization_verified.is_some()
            || state.pending_command.is_some()
            || state.pending_target.is_some() || state.pending_tool.is_some()
            || state.pending_compression.is_some()
            || state.menu.as_ref().is_none_or(|m| !m.read(cx).open)
        {
            return;
        }
        if current.selection_pending
            || current.selected_unavailable
            || current.selected != state.files.len()
            || state.files.is_empty()
            || state.files.len() > NATIVE_ITEM_LIMIT
            || self.selection_intent_pending()
            || !self.file_context_selection_matches(cx)
        {
            self.close_file_context(cx);
            return;
        }
        let hub = self.operations.read(cx);
        let bound = hub.shell.controller.binding() == state.binding;
        if hub.shell.reservation.is_some()
            || (bound
                && (hub.shell.controller.effects().files_may_have_changed
                    || matches!(
                        hub.shell.controller.phase(),
                        Phase::Showing
                            | Phase::Invoking
                            | Phase::AwaitingAuthorization
                            | Phase::Submitted
                    )))
        {
            return;
        }
        if bound {
            self.operations.update(cx, |hub, cx| {
                hub.close_shell_owner(current.binding.owner, cx)
            });
        }
        let generation = next();
        self.file_context.begin_extension_retry(generation);
        self.accessibility_epoch = self.accessibility_epoch.wrapping_add(1);
        record(serde_json::json!({"event":"file_context_extension_retry",
            "menu_generation":generation, "previous":current.binding.menu_generation}));
        self.poll_file_context(cx);
        cx.notify();
    }
    fn can_request_full_menu(&self, current: MenuContext, cx: &Context<Self>) -> bool {
        !current.selection_pending && !current.selected_unavailable
            && current.selected > 0 && current.selected == self.file_context.files.len()
            && current.selected <= NATIVE_ITEM_LIMIT
            && self.file_context.files.first().is_some_and(|first| {
                self.file_context.files.iter().all(|file| file.path.parent() == first.path.parent())
            })
            && self.file_context.screen.is_some() && self.file_context_selection_matches(cx)
    }

    fn request_full_file_menu(&mut self, cx: &mut Context<Self>) {
        let Some(current) = self.file_context(cx) else { return; };
        if self.file_context.full_menu.is_some() || !self.can_request_full_menu(current, cx) { return; }
        self.begin_full_menu(cx);
        self.file_context.native_error = None;
        self.file_context.full_menu_failed = false;
        self.file_context.presentation_stamp = None;
        self.file_context.extension_deadline = None;
        // An in-flight capture of the same roots can serve the explicit request.
        // Cancel the projection helper before opening a dedicated native popup.
        self.file_context.native_probe_started = self.file_context.roots.is_some();
        self.operations.update(cx, |hub, cx| hub.close_shell_owner(current.binding.owner, cx));
        // The selection is already verified. Only the old Shell rows lose
        // authority while their replacement is being built.
        self.refresh_file_context(cx);
        record(serde_json::json!({"event":"file_context_full_menu_requested",
            "menu_generation":self.file_context.generation}));
        self.poll_file_context(cx);
    }

    fn fail_full_file_menu(&mut self, error: String, cx: &mut Context<Self>) {
        if let Some(location) = self.file_context.location_menu.take() {
            let anchor = self.file_context.anchor;
            self.close_file_context(cx);
            record(serde_json::json!({"event":"location_menu_failed","error":error}));
            if location.target.is_current(self, cx) {
                match location.target {
                    LocationMenuTarget::Background { .. } if self.is_primary => {
                        self.approved_chrome.anchors.insert("directory-blank-menu", anchor);
                        self.refresh_main_menu("directory-blank-menu", cx);
                    }
                    LocationMenuTarget::Background { .. } => self.open_view_menu_at(anchor, cx),
                    LocationMenuTarget::Reference(capture) => self.restore_reference_menu(capture, cx),
                }
            }
            return;
        }
        let restore_compact = self.file_context.menu.is_none();
        let captured = self.file_context.binding.filter(|_| !self.file_context.files.is_empty()
            && self.file_context_selection_matches(cx));
        if restore_compact && captured.is_none() {
            self.close_file_context(cx);
            let message = fm_settings::localization::tr(full_menu_failure_key(&error)).into();
            self.operation_error(message, cx);
            return;
        }
        self.file_context.native_choice_pending = false;
        self.file_context.full_menu = None;
        self.file_context.full_menu_failed = true;
        self.file_context.native_error = Some(error.clone());
        self.file_context.cancel_roots();
        if let Some(binding) = self.file_context.binding {
            self.operations.update(cx, |hub, cx| hub.close_shell_owner(binding.owner, cx));
        }
        record(serde_json::json!({"event":"file_context_full_menu_failed","error":error}));
        if let Some(binding) = captured.filter(|_| restore_compact) {
            let files = std::mem::take(&mut self.file_context.files);
            self.file_context.focus_pending = true;
            self.finish_compact_file_context(binding, files, cx);
        } else {
            self.refresh_file_context(cx);
        }
    }

    fn poll_full_file_menu(&mut self, current: MenuContext, cx: &mut Context<Self>) {
        let Some(request) = &self.file_context.full_menu else { return; };
        if Instant::now() >= request.deadline {
            self.fail_full_file_menu(shell_menu::MENU_TIMEOUT.into(), cx);
            return;
        }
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
                            self.file_context.native_choice_started();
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
        if !request.started && let Some(error) = self.file_context.native_error.clone() {
            self.fail_full_file_menu(error, cx);
            return;
        }
        self.refresh_file_context(cx);
    }

    pub(crate) fn poll_file_context(&mut self,cx:&mut Context<Self>) {
        let warm_inventory_was_pending = self.file_context_warm.inventory_pending();
        self.poll_file_context_warmth(cx);
        if self.poll_location_shell(cx){return;}
        let controller = &self.operations.read(cx).shell.controller;
        if warm_inventory_was_pending || self.file_context_warm.inventory_pending()
            || (self.file_context.full_menu.is_none() && self.file_context.binding.is_some()
                && self.file_context.binding == controller.binding() && controller.inventory_pending())
        {
            fm_platform_windows::shell_menu::restore_query_cursor(self.native_handle);
        }
        if self.file_context.native_choice_pending && controller.binding() == self.file_context.binding
            && matches!(controller.phase(), Phase::Failed(e) if e == shell_menu::MENU_TIMEOUT)
            && !controller.effects().files_may_have_changed
        {
            self.fail_full_file_menu(shell_menu::MENU_TIMEOUT.into(), cx);
            return;
        }
        if self.file_context.native_choice_pending
            && (controller.binding() != self.file_context.binding
                || matches!(controller.phase(), Phase::Closed | Phase::Submitted | Phase::Failed(_)))
        {
            self.close_file_context(cx);
            return;
        }
        if let Some(copy)=self.file_context.copy_only.as_ref() {
            if !self.copy_only_target_current(copy){self.close_file_context(cx);}
            return;
        }
        if let Some(failed) = &self.file_context.selection_failed {
            let view = self.tabs[self.active].view.as_ref();
            if !view.is_some_and(|view| failed.matches(view)) {
                self.close_file_context(cx);
            }
            return;
        }
        if let Some(pending) = &self.file_context.pending {
            let (Some(view), Some(target)) = (
                self.tabs[self.active].view.as_ref(), self.file_context.displayed_target.as_ref()
            ) else {
                self.close_file_context(cx);
                return;
            };
            let next = pending.next(view, target, self.selection_intent_pending());
            if next != ContextSelection::Cancel && Instant::now() >= pending.deadline {
                self.file_context_capture_timed_out(None, cx);
                return;
            }
            match next {
                ContextSelection::Capture if self.directory_projection_current() => {
                    if let Some((row, _)) = &view.primary
                        && let Some((_, id)) = self.file_context.recursive_folder
                    {
                        self.file_context.recursive_folder = Some((*row, id));
                    }
                    self.file_context.pending = None;
                    self.capture_file_context(cx);
                    self.refresh_file_context(cx);
                }
                ContextSelection::Reselect => {
                    if let Some(index) = self.context_target_index(target) {
                        let (revision, selection) = (view.revision, view.selection_revision);
                        let pending = self.file_context.pending.as_mut().unwrap();
                        pending.revision = revision;
                        pending.selection = selection;
                        pending.sent = true;
                        self.select_model(index, Modifiers::default(), cx);
                    }
                }
                ContextSelection::Cancel => {
                    self.close_file_context(cx);
                    return;
                }
                ContextSelection::Wait | ContextSelection::Capture => {}
            }
        }
        let Some(current)=self.file_context(cx) else{
            if self.file_context.binding.is_some() || self.file_context.menu.is_some() {self.close_file_context(cx);}
            return;
        };
        if self.file_context.capture_pending {
            if self.file_context.capture_deadline.is_some_and(|until| Instant::now() > until) {
                self.file_context_capture_timed_out(self.file_context.binding, cx);
                return;
            }
            if self.file_context.capture_retry.is_some_and(|retry| Instant::now() >= retry)
                && self.directory_projection_current()
                && !self.selection_intent_pending()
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
        if self.file_context.handoff_deadline.is_some_and(|end| Instant::now() >= end) {
            // Never leave a user's click queued behind an unrelated or stuck
            // helper. Dropping this context also revokes the delayed action.
            self.close_file_context(cx);
            self.operation_error(fm_settings::localization::tr(MENU_CLOSING).into(), cx);
            return;
        }
        if self.file_context.pending_tool.is_some() {
            if self.operations.read(cx).shell.controller.is_stopped() {
                let (binding,tool,files)=self.file_context.pending_tool.take().unwrap();
                let valid=lifecycle::same_selection(binding,current.binding) && self.file_context_selection_matches(cx)
                    && !current.selection_pending && !current.selected_unavailable
                    && current.selected==files.len() && files==self.file_context.files;
                self.close_file_context(cx);
                if valid {self.run_tool(tool,files,cx);}
            }
            return;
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
                    .with_organization(matches!(self.tabs[self.active].kind, TabKind::Directory | TabKind::Search)).with_lock_owners();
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
            self.file_context.properties_cancel=None;
            self.file_context.properties=Some(properties);
        }
        if let Some(applicable) = self.file_context.compression_probe.as_ref().and_then(|probe| match probe.try_recv() {
            Ok(value) => Some(value),
            Err(mpsc::TryRecvError::Disconnected) => Some(false),
            Err(mpsc::TryRecvError::Empty) => None,
        }) {
            self.file_context.compression_probe = None;
            self.file_context.compression_supported = applicable;
        }
        if self.file_context.probe_deadline.is_some_and(|d| Instant::now() >= d) {
            self.file_context.probe_deadline = None;
            self.file_context.compression_probe = None;
            if self.file_context.properties_pending.take().is_some() {
                if let Some(cancel) = self.file_context.properties_cancel.take() { cancel.cancel(); }
                self.file_context.properties = Some(Err(fm_settings::localization::tr("目标响应超时，请重试").into()));
            }
        }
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
        // Changing the selection can cancel its unadopted helper. The
        // process-wide slot stays occupied until the supervisor reaps it.
        let roots = if may_prepare && !shell_menu::helper_slot_busy() {
            self.take_file_context_roots()
        } else { None };
        if let Some(roots) = roots {
            let mode = if popup_only { ShellMode::PopupOnly } else { ShellMode::Interactive };
            let binding = self.file_context.binding.unwrap();
            let result = roots.and_then(|roots| self.open_file_context_helper(binding, roots, mode, ShellTarget::Items, cx));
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
        let phase=self.operations.read(cx).shell.controller.phase().clone();
        let matches=self.operations.read(cx).shell.controller.binding()==self.file_context.binding;
        if matches && phase==Phase::AwaitingAuthorization {
            if let Some(action) = self.operations.read(cx).shell.controller.selected_host_action() {
                if action == shell_menu::HostAction::Properties && !current.selection_pending
                    && !current.selected_unavailable && current.selected == 1
                    && self.file_context_selection_matches(cx)
                    && let [file] = self.file_context.files.as_slice()
                    && self.operations.read(cx).shell.files.as_slice() == std::slice::from_ref(file)
                {
                    self.native_properties(current.binding.ticket.session, file.clone(), cx);
                } else {
                    self.close_file_context(cx);
                }
                return;
            }
            let reservation=self.operations.read(cx).shell.reservation;
            match reservation {
                None=>{
                    if current.selection_pending || current.selected_unavailable || current.mutation_blocked {
                        self.close_file_context(cx);
                        if current.mutation_blocked {
                            let reason = self.operations.read(cx).shell_block_reason().unwrap_or(fm_settings::localization::tr("请等待当前文件操作结束"));
                            self.operation_error(fm_settings::localization::tr(reason).into(), cx);
                        }
                    } else if self.file_context.authorization_capture.is_none() && self.file_context.authorization_verified.is_none() {
                        if self.pending_operations.len()>=4 {self.close_file_context(cx);return;}
                        let original=self.file_context.binding.unwrap();
                        self.file_context.authorization_capture=Some(current.binding);
                        self.capture_action(CapturedAction::ContextMenuAuthorize{original,current:current.binding},cx);
                        if !self.pending_operations.values().any(|a|matches!(a,CapturedAction::ContextMenuAuthorize{original:o,current:c} if *o==original&&*c==current.binding)) {
                            self.close_file_context(cx);self.operation_error(fm_settings::localization::tr("未能核实菜单对象，操作未执行").into(),cx);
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
        if self.file_context.menu.is_some() || self.file_context.opened_at.is_some() {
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
        let opening = self.file_context.full_menu.is_some();
        if self.file_context.copy_only.is_some() || (opening && self.file_context.menu.is_none()) { return; }
        let Some(mut current)=self.file_context(cx) else{return;};
        let selection_failed = self.file_context.selection_failed.is_some();
        if (current.selection_pending || selection_failed)
            && let Some(shape) = self.file_context.displayed_selection
        {
            current = shape.while_confirming(current);
        }
        let h = self.operations.read(cx);
        let shell_block = h.shell_block_reason();
        current.mutation_blocked = shell_block.is_some();
        let controller = &h.shell.controller;
        let native_matches = !opening && controller.binding() == self.file_context.binding && self.file_context_selection_matches(cx);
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
        let extensions_pending = !selection_failed && shell_failure.is_none()
            && (snapshot.is_none() || controller.inventory_pending());
        if let Some(opened_at) = self.file_context.opened_at.take() {
            record(serde_json::json!({"event":"file_context_first_presentation",
                "menu_generation":self.file_context.generation,"native_ready":snapshot.is_some(),
                "inventory_complete":snapshot.is_some() && !extensions_pending,
                "selection_pending":current.selection_pending,
                "elapsed_ms":opened_at.elapsed().as_millis()}));
        }
        let recursive = self.recursive_context_folder(cx);
        let compression_ready = self.context_compression_ready(current, cx);
        let confirming = current.selection_pending && !selection_failed;
        let reserve_compression = confirming && self.file_context.displayed_selection
            .zip(self.file_context.displayed_target.as_ref())
            .is_some_and(|(shape, target)| shape.shows_compression(&target.path));
        let compression = (compression_ready || reserve_compression || self.file_context.compression_slot)
            .then_some((compression_ready, reserve_compression || self.file_context.compression_probe.is_some()));
        let mut stamp = PresentationStamp {
            context: current,
            shell_block,
            bridge,
            preferences_revision: self.preferences.read(cx).revision,
            recursive,
            properties: self.file_context.properties.clone(),
            compression,
            // Verified roots can gain icons and native command IDs even
            // when the number of rows has not changed.
            package_preview: snapshot.is_some() && controller.package_preview(),
            native: snapshot.map(|value| (value.token, value.items.len(), controller.branches().len(), extensions_pending)),
            native_error: shell_failure.clone(),
            full_menu_failed: self.file_context.full_menu_failed,
        };
        if self.file_context.presentation_stamp.as_ref() == Some(&stamp) { return; }
        // Wake the existing, coalesced content paint on a new popup or a
        // changed inventory only. The normal frame pump can be sleeping
        // while Windows is idle. Never present from an input callback.
        #[cfg(windows)]
        let paint_content = self.file_context.presentation_stamp.as_ref().is_none_or(|old| {
            old.native != stamp.native || old.package_preview != stamp.package_preview
                || old.native_error != stamp.native_error
        });
        let build_started = record_enabled().then(std::time::Instant::now);
        let package_preview = stamp.package_preview;
        let native_inventory = stamp.native;
        if record_enabled() && !current.selection_pending && !current.selected_unavailable {
            let previous = self.file_context.presentation_stamp.as_ref();
            if previous.is_none_or(|s| s.context.selection_pending || s.context.selected_unavailable) {
                record(serde_json::json!({"event":"file_context_selection_confirmed",
                    "menu_generation":self.file_context.generation,"count":current.selected}));
            }
            if let Some(result) = &stamp.properties && previous.is_none_or(|s| s.properties.is_none()) {
                record(serde_json::json!({"event":"file_context_properties_ready",
                    "menu_generation":self.file_context.generation,"available":result.is_ok()}));
            }
        }
        if stamp.native.is_some()
            && self.file_context.presentation_stamp.as_ref().is_none_or(|previous| previous.native.is_none())
        {
            record(serde_json::json!({"event":"file_context_inventory_presented",
                "menu_generation":self.file_context.generation,"count":current.selected}));
        }
        if stamp.native.is_some_and(|(_, _, _, pending)| !pending)
            && self.file_context.presentation_stamp.as_ref().and_then(|prev| prev.native)
                .is_none_or(|(_, _, _, pending)| pending)
        {
            record(serde_json::json!({"event":"file_context_inventory_settled",
                "menu_generation":self.file_context.generation,"count":current.selected}));
        }
        let had_inventory = native_matches && controller.snapshot().is_some() && !controller.inventory_pending();
        let shell_snapshot = snapshot.cloned();
        let shell_branches = if shell_snapshot.is_some() { controller.branches().clone() } else { Default::default() };
        let model=MenuModel::new(current,self.preferences.read(cx).prefs.context_menu.third_party,bridge,ShellShape::NeedsNative).with_tag_editor().with_organization(matches!(self.tabs[self.active].kind, TabKind::Directory | TabKind::Search)).with_lock_owners();
        // Only verified native entries may update saved extension settings.
        if !package_preview && let Some(snapshot)=&shell_snapshot {
            use crate::shell_ui::context_menu::editor::{library_sources, library_icons};
            let candidates: Vec<_> = snapshot.items.iter()
                .filter(|item| !item.separator && !item.label.trim().is_empty() && item.label.len() <= 8192)
                .filter(|item| !library_sources::transient_caption(
                    &item.label,
                    self.file_context.files.iter().map(|file| file.path.as_path()),
                ))
                .collect();
            let preferences = &self.preferences.read(cx).prefs;
            let known = &preferences.context_menu.known_entries;
            let new_labels = known.len() < 128 && candidates.iter().any(|item| !known.contains(&item.label));
            let new_sources = snapshot.application_names.iter().any(|(label, name)|
                known.contains(label) && library_sources::recorded(preferences, label) != Some(name.as_str()));
            let artwork = if library_icons::has_space(preferences) {
                library_icons::observed(snapshot, preferences, &candidates)
            } else {
                std::collections::BTreeMap::new()
            };
            if new_labels || new_sources || !artwork.is_empty() {
                self.preferences.update(cx, |s, cx| s.change(|p| {
                    p.context_menu.remember(candidates.iter().map(|item| item.label.clone()).collect());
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
        use crate::shortcuts::{Command, current_label};
        use crate::ui_catalog::CommandId;
        // The application builds these rows in MENU_COMMANDS order, before
        // visibility, user layout and localized captions are applied.
        let item=|index: usize, row:&fm_application::context_menu::Row| {
            debug_assert_eq!(MENU_COMMANDS[index].command, row.spec.command);
            let host_enabled=self.chrome_action_enabled(row.spec.key,cx);
            let mut reason=row.disabled.map(|why|fm_settings::localization::tr(policy::reason_key(why, shell_block)).to_owned());
            if selection_failed {
                reason = Some(fm_settings::localization::tr("context.reason.unavailable").into());
            } else if reason.is_none() && !host_enabled {
                reason = Some(fm_settings::localization::tr("context.reason.host_rejected").into());
            }
            if row.spec.command==MenuCommand::Properties && reason.is_none() {
                reason=match &self.file_context.properties {
                    Some(Ok(()))=>None,
                    Some(Err(error))=>Some(fm_settings::localization::format("context.reason.windows_denied",&[("reason",error.clone())])),
                    None=>Some(fm_settings::localization::tr("context.reason.windows_checking").into()),
                };
            }
            if row.spec.command==MenuCommand::MoreOptions && reason.is_some() {
                if let Some(error)=&shell_failure {
                    reason=Some(if menu_is_closing(error) {
                        fm_settings::localization::tr(MENU_CLOSING).into()
                    } else {
                        fm_settings::localization::format("context.reason.windows_denied",&[("reason",error.clone())])
                    });
                }
            }
            let label = if row.spec.command == MenuCommand::Rename && current.selected > 1 {
                "批量重命名"
            } else {
                row.spec.label
            };
            let mut item = Item::command(ID_BASE+index as u64,fm_settings::localization::tr(label))
                .enabled(reason.is_none()).disabled_reason(reason);
            item.shortcut = match row.spec.command {
                MenuCommand::Cut => current_label(Command::Cut, cx),
                MenuCommand::Copy => current_label(Command::Copy, cx),
                MenuCommand::Paste => current_label(Command::Paste, cx),
                MenuCommand::Rename => current_label(Command::Rename, cx),
                MenuCommand::Recycle => Some("Delete".into()),
                MenuCommand::Open => Some(CommandId::Open.spec().shortcut.into()),
                MenuCommand::OpenWith => Some(CommandId::OpenWith.spec().shortcut.into()),
                MenuCommand::CopyPath => Some(CommandId::CopyPath.spec().shortcut.into()),
                MenuCommand::Properties => current_label(Command::Properties, cx),
                _ => None,
            };
            item
        };
        let quick: [Item;5]=std::array::from_fn(|i|{
            let mut command = item(i, &model.rows[i]);
            if i==3 {
                command.label=fm_settings::localization::tr(if prefs.prefs.operations.permanent_delete {
                    "operation.permanent_delete"
                } else { "移入回收站" }).into();
            }
            command
        });
        let primary=compact::primary(model.rows.iter().enumerate().skip(5).filter(|(_, r)| policy::visible(r.spec.key,
            r.implementation == fm_application::context_menu::Implementation::ExistingRoute,
            current.selected, current.selected_directories)).map(|(index, row)|(row.spec.key,item(index, row))).collect(),
            fm_settings::localization::tr("context.compact.more_file_actions"));
        let extra = |command| {
            let (index, row) = model.rows.iter().enumerate().find(|(_,r)|r.spec.command==command).unwrap();
            item(index, row)
        };
        let properties=extra(MenuCommand::Properties);
        let mut more=extra(MenuCommand::MoreOptions);
        let full_menu_id = more.id;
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
        let failure = shell_failure.as_ref().map(|error| fm_settings::localization::tr(
            if menu_is_closing(error) { MENU_CLOSING } else {
                extension_policy::failure_label(&self.file_context.files,
                    self.file_context.extension_timed_out,
                    had_inventory)
            }
        ));
        self.file_context.pinned.settled = !extensions_pending;
        self.file_context.pinned.project(&mut shell_rows, &mut native_keys, registered_verbs);
        let raster_icons = extension_policy::shell_row_icons(shell_snapshot.as_ref(), &shell_branches,
            &self.file_context.pinned, &self.file_context_icons);
        let recursive=recursive.map(|(_,expanded)|chrome_ui::model::RecursiveFolder {
            expanded,depth:chrome_ui::model::Depth::Levels(self.tabs[self.active].depth.min(255) as u8),
            expand_id:56700,collapse_id:56701,depth_menu_id:56702,depth_ids:[56710,56711,56712,56713,56714,56715],
        });
        let mut captured_model=Model::context(quick,primary,recursive,shell_rows,Some(more),properties);
        let status = if extensions_pending {
            pinned::loading_heading()
        } else {
            Item::heading(if selection_failed {
                fm_settings::localization::tr("context.reason.unavailable")
            } else {
                failure.unwrap_or_else(|| fm_settings::localization::tr("context.compact.extensions_empty"))
            })
        };
        let mut extension_items = vec![status.clone()];
        if failure.is_some() && !selection_failed && !self.file_context.full_menu_failed
            && self.file_context.pinned.requested
            && extension_policy::can_retry(&self.file_context.files) {
            shell_lazy.insert(RETRY_EXTENSIONS_ID);
            extension_items.push(Item::command(RETRY_EXTENSIONS_ID, fm_settings::localization::tr("重试")));
        }
        captured_model.items.push(Item::submenu(WINDOWS_EXTENSIONS_ID,
            fm_settings::localization::tr("context.compact.windows_extensions"), extension_items));
        let target_ready=self.context_single_target(cx).is_some();
        for (id, label, shortcut) in [
            (REVEAL_ID, "在文件夹中定位", Some(CommandId::Reveal.spec().shortcut.into())),
            (PREVIEW_ID, "预览", current_label(Command::QuickPreview, cx)),
        ] {
            let mut target = Item::command(id, fm_settings::localization::tr(label)).enabled(target_ready)
                .disabled_reason((!target_ready).then(||fm_settings::localization::tr("请选择一个可访问的文件或文件夹").into()));
            target.shortcut = shortcut;
            captured_model.items.push(target);
        }
        if current.selected > 0 {
            captured_model.items.push(Item::command(SEARCH_MENU_ID, fm_settings::localization::tr("commands.find_in_menu")));
            shell_lazy.insert(SEARCH_MENU_ID);
        }
        if let Some((enabled, checking)) = compression {
            let label = fm_settings::localization::tr(if current.selected > 1 {
                "compression.batch_command"
            } else { "compression.command" });
            let reason = if checking { "context.reason.windows_checking" } else { "context.reason.host_rejected" };
            captured_model.items.push(Item::command(COMPRESS_ID, label)
                .enabled(enabled).disabled_reason((!enabled).then(|| fm_settings::localization::tr(reason).into())));
        }
        // Reserve the same visible rows while the actor confirms the click.
        // The painted row only determines layout. Invocation needs the capture.
        let target_command = |id, label: &'static str| Item::command(id, label)
            .enabled(target_ready)
            .disabled_reason((!target_ready).then(|| fm_settings::localization::tr("context.reason.pending").into()));
        if (target_ready || confirming) && current.selected == 1 {
            if current.selected_directories == 1 {
                if self.is_primary && !self.is_picker() {
                    captured_model.items.push(target_command(SPACE_MAP_ID, fm_settings::localization::tr("磁盘空间分析")));
                }
            } else {
                let path = self.file_context.files.first().map(|f| &f.path)
                    .or_else(|| self.file_context.displayed_target.as_ref().map(|target| &target.path));
                if path.is_some_and(|p| crate::archive_extract::is_zip(p)) {
                    captured_model.items.push(target_command(EXTRACT_SUBFOLDER_ID,
                        crate::transfer_ui::l10n("解压到同名文件夹", "解壓到同名資料夾", "Extract to Subfolder", "同名フォルダーへ展開")));
                    captured_model.items.push(target_command(EXTRACT_CURRENT_ID,
                        crate::transfer_ui::l10n("解压到当前文件夹", "解壓到目前資料夾", "Extract Here", "ここに展開")));
                }
                captured_model.items.push(target_command(FILE_HASH_ID,
                    crate::transfer_ui::l10n("计算校验值 (MD5 / SHA)…", "計算校驗值 (MD5 / SHA)…", "Verify Checksum (MD5 / SHA)…", "チェックサムを計算 (MD5 / SHA)…")));
            }
        }
        let mut send_extra_icons = Vec::new();
        if current.selected > 0 && !self.is_picker() && prefs.prefs.transfer.enabled {
            let ready = self.file_transfer_ready(current, cx);
            let targets = self.file_context.transfer_menu.get_or_insert_with(|| {
                if self.transfer_ui.service.is_some() {
                    transfer::TransferMenu::new(&prefs.prefs.transfer, &self.transfer_ui.snapshot.peers)
                } else {
                    let peers = crate::transfer_ui::shared_transfer_handle().map(|h| h.snapshot().peers).unwrap_or_default();
                    transfer::TransferMenu::new(&prefs.prefs.transfer, &peers)
                }
            });
            send_extra_icons.clone_from(&targets.icons);
            captured_model.items.push(targets.item(ready, current.selection_pending));
        }
        let layout = self.file_context_layout.get(presentation);
        let mut view_model = customization::apply_layout(captured_model, layout, current.selected > 1,
            &native_keys, Some(&prefs.prefs), extensions_pending.then_some(&status));
        if opening {
            offer_cancel(&mut view_model.items, full_menu_id);
            if let Some(quick) = &mut view_model.quick { offer_cancel(quick, full_menu_id); }
            shell_lazy.remove(&full_menu_id);
            shell_lazy.insert(CANCEL_WINDOWS_MENU_ID);
        }
        if self.file_context.full_menu_failed && let Some(last) = view_model.items.len().checked_sub(1) {
            let key = full_menu_failure_key(self.file_context.native_error.as_deref().unwrap_or_default());
            view_model.items.insert(last, Item::heading(fm_settings::localization::tr(key)));
        }
        let mut icons = BTreeMap::from([
            (CANCEL_WINDOWS_MENU_ID, Glyph::Close.into()),
            (SEARCH_MENU_ID, Glyph::Search.into()),
            (COMPRESS_ID, Glyph::Compress.into()),
            (EXTRACT_SUBFOLDER_ID, Glyph::ExtractFolder.into()),
            (EXTRACT_CURRENT_ID, Glyph::ExtractHere.into()),
            (SPACE_MAP_ID, Glyph::SpaceMap.into()),
            (FILE_HASH_ID, Glyph::Checksum.into()),
            (SEND_TO_DEVICE_MENU_ID, Glyph::Devices.into()),
            (SEND_QR_WEB_ID, Glyph::QrCode.into()),
            (SEND_QUICK_PANEL_ID, Glyph::QuickSend.into()),
            (WINDOWS_EXTENSIONS_ID, Glyph::Extensions.into()),
            (RETRY_EXTENSIONS_ID, Glyph::Refresh.into()),
            (REVEAL_ID, Glyph::Locate.into()),
            (PREVIEW_ID, Glyph::Preview.into()),
            (56700, Glyph::ChevronDown.into()),
            (56701, Glyph::ChevronRight.into()),
            (56702, Glyph::Tree.into()),
            (73402, Glyph::Tree.into()),
        ]);
        icons.extend(MENU_COMMANDS.iter().enumerate().map(|(i, spec)|
            (ID_BASE + i as u64, Glyph::file_action(spec.command).into())));
        icons.extend(send_extra_icons);
        self.file_context.custom_tools=if !self.is_picker() && current.selected_directories==0
            && !current.selection_pending && !current.selected_unavailable
            && current.selected==self.file_context.files.len() && self.file_context_selection_matches(cx)
        {crate::external_tools::actions(&self.file_context.files,cx)}else{Vec::new()};
        if !self.file_context.custom_tools.is_empty(){
            let mut extra=Vec::new();
            for (i,tool) in self.file_context.custom_tools.iter().enumerate(){
                let id=crate::external_tools::FIRST+i as u64;
                let mut item=Item::command(id,tool.label());
                item.shortcut=crate::external_tools::shortcut(tool);
                icons.insert(id,crate::external_tools::glyph(tool).into());
                extra.push(item);
            }
            if extra.len()>4{
                let remaining=extra.split_off(1);
                icons.insert(crate::external_tools::GROUP,Glyph::Extensions.into());
                extra.push(Item::submenu(crate::external_tools::GROUP,fm_settings::localization::tr("tool.more"),remaining));
            }
            let position=view_model.items.iter().position(|it|it.id==PREVIEW_ID).map_or(1,|i|i+1).min(view_model.items.len());
            view_model.items.splice(position..position,extra);
        }
        for id in 56710..=56715 {
            icons.insert(id, Glyph::Tree.into());
        }
        fill_dynamic_icons(&view_model, &mut icons);
        self.publish_preview_capabilities(&model, current, bridge, cx);
        self.file_context.model=Some(model);
        if let Some(menu)=&self.file_context.menu {
            menu.update(cx,|m,cx|{m.replace_context_commands(view_model,icons,cx);m.lazy_commands=shell_lazy;m.row_icon=raster_icons;});
        } else {
            let theme=self.theme.read(cx).clone();let anchor=self.file_context.anchor;
            let menu=cx.new(|cx|{let mut menu=MenuView::new(theme,view_model,anchor,cx);menu.stable_root_position=true;menu.animate_entry=false;menu.icons=icons;menu.progressive_owner=extensions_pending.then_some(WINDOWS_EXTENSIONS_ID);menu.lazy_commands=shell_lazy;menu.row_icon=raster_icons;menu});
            cx.subscribe(&menu,|s,source,event:&MenuEvent,cx|{
                if !s.file_context.menu.as_ref().is_some_and(|current| current.entity_id() == source.entity_id()) {
                    return;
                }
                match event {
                    MenuEvent::Invoke(id)=>s.invoke_file_context(*id,cx),
                    MenuEvent::Dismissed=>{
                        s.retain_dismissed_inventory(cx);
                        s.close_file_context(cx);
                    },
                    MenuEvent::TextSubmit { .. } => {},
                }
            }).detach();
            self.file_context.menu=Some(menu);
        }
        #[cfg(windows)]
        if paint_content && let Some(handle) = self.session_window {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.request_paint());
            });
        }
        if let Some(started) = build_started {
            record(serde_json::json!({"event":"file_context_model_updated",
                "menu_generation":self.file_context.generation,
                "preview":package_preview,"waiting":extensions_pending,
                "roots":native_inventory.map(|v| v.1),"branches":native_inventory.map(|v| v.2),
                "build_us":started.elapsed().as_micros().min(u64::MAX as u128) as u64}));
        }
        cx.notify();
    }
    fn begin_local_handoff(&mut self, owner: u64, cx: &mut Context<Self>) {
        self.file_context.menu = None;
        self.file_context.model = None;
        self.file_context.cancel_roots();
        self.operations.update(cx, |hub, cx| hub.close_shell_owner(owner, cx));
        if self.operations.read(cx).shell.controller.is_stopped() {
            self.poll_file_context(cx);
        } else {
            let end = Instant::now() + LOCAL_HANDOFF_WAIT;
            self.file_context.handoff_deadline = Some(end);
            self.wake_file_menu_at(end, cx);
        }
        cx.notify();
    }

    fn invoke_file_context(&mut self,id:u64,cx:&mut Context<Self>) {
        if self.file_context.full_menu.is_some() {
            if self.file_context.menu.is_none() { return; }
            // A local choice supersedes the pending popup. Invalidate the
            // request before dispatch so a late Ready can never steal focus.
            let owner = cx.entity_id().as_u64();
            self.operations.update(cx, |hub, cx| hub.close_shell_owner(owner, cx));
            self.file_context.full_menu = None;
            self.file_context.cancel_roots();
            self.file_context.presentation_stamp = None;
            if matches!(id, CANCEL_WINDOWS_MENU_ID | SEARCH_MENU_ID) {
                self.file_context.begin_extension_retry(next());
                self.accessibility_epoch = self.accessibility_epoch.wrapping_add(1);
                self.poll_file_context(cx);
            }
        }
        if id == CANCEL_WINDOWS_MENU_ID { return; }
        if id == RETRY_EXTENSIONS_ID {
            self.retry_file_context_extensions(cx);
            return;
        }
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
        let id = match self.file_context.pinned.routes.get(&id).copied() {
            Some(pinned::Route::Command(native)) => native,
            Some(pinned::Route::Expand(_)) => return,
            None => id,
        };
        if id == SPACE_MAP_ID {
            let target = self.context_single_target(cx);
            self.close_file_context(cx);
            if let Some((_,file))=target { self.analyze_space(file.path,cx); }
            return;
        }
        if matches!(id, EXTRACT_SUBFOLDER_ID | EXTRACT_CURRENT_ID | FILE_HASH_ID) {
            let target = self.context_single_target(cx);
            self.close_file_context(cx);
            if let Some((_, file)) = target {
                let path = file.path;
                if !self.is_primary {
                    self.quick_dismiss(false, cx);
                }
                match id {
                    EXTRACT_SUBFOLDER_ID => self.run_zip_extract(path, crate::archive_extract::ExtractMode::IntoSubfolder, cx),
                    EXTRACT_CURRENT_ID => self.run_zip_extract(path, crate::archive_extract::ExtractMode::IntoCurrent, cx),
                    FILE_HASH_ID => {
                        let theme = self.theme.clone();
                        cx.defer(move |cx| crate::file_hash::open_dialog(path, theme, cx));
                    }
                    _ => {}
                }
            }
            return;
        }
        if matches!(id, SEND_QUICK_PANEL_ID | SEND_QR_WEB_ID)
            || (SEND_PEER_BASE_ID..SEND_MENU_ID_END).contains(&id)
        {
            self.invoke_transfer_command(id, cx);
            return;
        }
        if id == COMPRESS_ID {
            let Some(current) = self.file_context(cx) else { return; };
            if !self.context_compression_ready(current, cx) { return; }
            self.file_context.pending_compression = Some(current.binding);
            self.begin_local_handoff(current.binding.owner, cx);
            return;
        }
        if (crate::external_tools::FIRST..crate::external_tools::END).contains(&id){
            let Some(tool)=self.file_context.custom_tools.get((id-crate::external_tools::FIRST) as usize).cloned() else{return};
            let Some(current)=self.file_context(cx) else{return};
            if !self.file_context_selection_matches(cx)||current.selection_pending||current.selected_unavailable
                ||current.selected!=self.file_context.files.len(){ self.close_file_context(cx);return; }
            self.file_context.pending_tool=Some((current.binding,tool,self.file_context.files.clone()));
            self.begin_local_handoff(current.binding.owner,cx);
            return;
        }
        if matches!(id,REVEAL_ID|PREVIEW_ID) {
            let Some((row,file))=self.context_single_target(cx)else{self.close_file_context(cx);return;};
            let Some(current)=self.file_context(cx)else{return;};
            let action=if id == REVEAL_ID { TargetAction::Reveal } else { TargetAction::Preview };
            self.file_context.pending_target=Some(PendingTarget{binding:current.binding,row,file,action});
            self.begin_local_handoff(current.binding.owner,cx);
            return;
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
                    self.operation_error(fm_settings::localization::tr("菜单对象已变化，操作未执行，请重新打开菜单").into(), cx);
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
                    if !submenu { self.file_context.native_choice_started(); }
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
            let result=self.operations.update(cx,|h,cx|{let result=h.shell.controller.choose(self.file_context.binding.unwrap(),index,x,y);if result.is_ok(){h.shell.requested();h.message=fm_settings::localization::tr("正在打开 Windows 菜单扩展…").into();}cx.notify();result});
            record(serde_json::json!({"event":"file_context_native_choice","index":index,"accepted":result.is_ok()}));
            match result {Ok(())=>{self.file_context.native_choice_started();cx.notify();},Err(e)=>{self.close_file_context(cx);self.operation_error(e,cx);}}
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
        self.file_context.pending_command = Some((current.binding, spec.command));
        self.begin_local_handoff(current.binding.owner, cx);
    }
    pub(crate) fn file_menu_accessibility_current(&self, generation: u64) -> bool {
        self.file_context.generation == generation && self.file_context.menu.is_some()
    }

    pub(crate) fn accepts_file_menu_click(
        &self,
        target: fm_platform_windows::accessibility::NodeId,
        action: fm_platform_windows::accessibility::Action,
    ) -> bool {
        action == fm_platform_windows::accessibility::Action::Click && self.accessibility_frame.as_ref().is_some_and(|frame| {
            matches!(
                frame.borrow().routes.get(&target),
                Some(semantic::Route::FileContextCommand { generation, .. })
                    if self.file_menu_accessibility_current(*generation)
            )
        })
    }

    pub(crate) fn activate_accessible_file_context_command(&mut self, command: u64, cx: &mut Context<Self>) {
        if let Some(menu) = self.file_context.menu.clone() {
            menu.update(cx, |m, cx| m.activate_id(command, cx));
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
        let generation = self.file_context.generation;
        let command_nodes = self.file_context.command_nodes.clone();
        menu.update(cx,|m,_|{
            m.theme=theme;
            m.decorator=Some(Rc::new(move |row,a|{
                let command = a.id;
                let built_in = (ID_BASE..ID_BASE + MENU_COMMANDS.len() as u64).contains(&command)
                    || matches!(command, CANCEL_WINDOWS_MENU_ID | RETRY_EXTENSIONS_ID | REVEAL_ID | PREVIEW_ID | COPY_UNAVAILABLE_PATH_ID | SEARCH_MENU_ID | COMPRESS_ID | EXTRACT_SUBFOLDER_ID | EXTRACT_CURRENT_ID | FILE_HASH_ID | SPACE_MAP_ID | SEND_TO_DEVICE_MENU_ID | SEND_QUICK_PANEL_ID | SEND_QR_WEB_ID)
                    || (crate::external_tools::FIRST..crate::external_tools::END).contains(&command)
                    || (SEND_PEER_BASE_ID..SEND_MENU_ID_END).contains(&command);
                let (node, route) = if built_in {
                    // Directory publications can advance the accessibility epoch while the popup
                    // remains open. A node is issued once per command in this popup's lifetime.
                    let node = *command_nodes.borrow_mut().entry(command)
                        .or_insert_with(|| semantic::FILE_MENU_NODE_BASE | next());
                    (node, semantic::Route::FileContextCommand { generation, command })
                } else {
                    let target = weak.clone();
                    let run = Rc::new(move |browser: &mut Browser, cx: &mut Context<Browser>| {
                        if !browser.file_menu_accessibility_current(generation) { return; }
                        if let Some(menu) = target.upgrade() {
                            menu.update(cx, |m, cx| m.activate_id(command, cx));
                        }
                    });
                    // Projections reuse small numeric IDs across helpers. Never
                    // rebind an old accessibility handle to a new selection.
                    let node = *command_nodes.borrow_mut().entry(command)
                        .or_insert_with(|| semantic::FILE_MENU_NODE_BASE | next());
                    (node, semantic::Route::Button { key: "file-context-command", run })
                };
                semantic::element(row,node,1,fm_platform_windows::accessibility::Role::MenuItem,a.label,Some(route),Some(a.focus),&frame)
                    .disabled(!a.enabled).description(a.description).into_any_element()
            }));
        });
        Some(menu.into_any_element())
    }
}

#[cfg(test)]
mod context_selection_tests {
    use super::*;

    #[test]
    fn opening_windows_menu_preserves_local_commands_and_changes_cancel_identity() {
        let enabled = Item::command(1, "Copy");
        let disabled = Item::command(2, "Paste").enabled(false);
        let mut rows = [enabled.clone(), Item::submenu(3, "Custom", vec![disabled.clone(), Item::command(4, "More")])];
        offer_cancel(&mut rows, 4);
        assert_eq!(rows[0], enabled);
        let crate::chrome_ui::model::Kind::Submenu(children) = &rows[1].kind else { panic!() };
        assert_eq!(children[0], disabled);
        assert_eq!(children[1].id, CANCEL_WINDOWS_MENU_ID);
        assert!(children[1].enabled);
    }

    #[test]
    fn a_pending_popup_can_be_dismissed_without_a_visible_menu() {
        let mut state = State::default();
        assert!(!state.awaiting_handoff());
        let mut request = FullMenuRequest::new();
        request.started = true;
        state.full_menu = Some(request);
        assert!(state.awaiting_handoff());
        state.native_choice_started();
        assert!(state.native_choice_pending && !state.awaiting_handoff());
        let pending = State { handoff_deadline: Some(Instant::now()), ..State::default() };
        assert!(pending.awaiting_handoff());
    }

    #[test]
    fn full_menu_failure_headings_do_not_expose_helper_diagnostics() {
        for message in [shell_menu::CLEANUP_PENDING, shell_menu::MENU_BUSY] {
            assert_eq!(full_menu_failure_key(message), MENU_CLOSING);
        }
        for message in ["", "Previous owned helper could not be reaped", "Pipe closed (os error 109)"] {
            assert_eq!(full_menu_failure_key(message), "context.compact.full_menu_failed");
        }
        assert_eq!(full_menu_failure_key("Native Shell menu timed out"), "无法打开 Windows 完整菜单（系统响应超时）");
        assert_eq!(full_menu_failure_key("Access denied"), "无法打开 Windows 完整菜单（权限受限）");
        assert_eq!(full_menu_failure_key("Mixed-parent"), "无法打开 Windows 完整菜单（跨目录多选不支持）");
        assert_eq!(full_menu_failure_key("Reparse point"), "无法打开 Windows 完整菜单（目标位于链接目录）");
    }

    fn pending_and_view(row: RowId) -> (PendingSelection, DisplayedTarget, ViewSummary) {
        let ticket = Ticket { session: 1, lane: Lane::Directory, generation: 2 };
        let identity = FileId { volume: 3, object: 4 };
        let target = DisplayedTarget {
            index: 0,
            key: fm_contracts::item_interaction::ItemKey { ticket, query_generation: 0, row, file: identity },
            path: "C:/test/sample.txt".into(),
        };
        let pending = PendingSelection {
            ticket, query: 0, revision: 6, selection: 10, sent: true, deadline: Instant::now(),
        };
        let view = ViewSummary {
            cache_epoch: 1, selection_revision: 11, memory_revision: 1, cached_rows: vec![],
            metadata: Default::default(), selection_size: Default::default(), ticket, revision: 6,
            query_generation: 0, root: RowId(1), root_file: None, rows: 2, total: 2,
            selected: 0, state: LoadState::Loading, issues: 0, unknown: 0, anchor_index: 0,
            preview_changed: true, primary: None, primary_index: None,
        };
        (pending, target, view)
    }

    fn select_target(view: &mut ViewSummary, target: &DisplayedTarget, row: RowId) {
        view.selected = 1;
        view.primary = Some((row, Entry {
            file: LocatedFile { id: target.key.file, path: target.path.clone() },
            name: "sample.txt".to_owned(), is_dir: false, is_link: false, size: 0, modified_ms: 1,
            details: Default::default(),
        }));
    }

    #[test]
    fn expired_inventory_retry_drops_old_commands_without_replacing_the_target() {
        let (_, target, view) = pending_and_view(RowId(2));
        let binding = Binding {
            owner: 8,
            ticket: view.ticket,
            revision: view.revision,
            query_generation: view.query_generation,
            selection_epoch: view.selection_revision,
            menu_generation: 77,
        };
        let files = vec![LocatedFile {
            id: target.key.file,
            path: target.path,
        }];
        let cancel = Cancel::default();
        let mut state = State {
            generation: 77,
            binding: Some(binding),
            files: files.clone(),
            roots_cancel: Some(cancel.clone()),
            native_probe_started: true,
            extension_deadline: Some(Instant::now()),
            extension_timed_out: true,
            native_error: Some("old".into()),
            ..Default::default()
        };
        state.pinned.requested = true;
        state.pinned.settled = true;
        state.pinned.routes.insert(42, pinned::Route::Command(7));
        state.command_nodes.borrow_mut().insert(42, 6);
        let old = state.command_nodes.clone();
        state.begin_extension_retry(78);
        assert!(cancel.is_cancelled());
        assert_eq!(
            state.binding,
            Some(Binding {
                menu_generation: 78,
                ..binding
            })
        );
        assert_eq!(state.files, files);
        assert_eq!(state.generation, 78);
        assert!(!state.extension_timed_out && state.extension_deadline.is_none());
        assert!(!state.native_probe_started && state.native_error.is_none());
        assert!(state.pinned.requested && !state.pinned.settled && state.pinned.routes.is_empty());
        assert!(state.command_nodes.borrow().is_empty());
        assert_eq!(old.borrow().len(), 1);
    }

    #[test]
    fn unsupported_selection_is_not_offered_an_infinite_retry() {
        use extension_policy::{can_retry, failure_label};
        let (_, target, _) = pending_and_view(RowId(2));
        let file = LocatedFile {
            id: target.key.file,
            path: target.path,
        };
        let one = std::slice::from_ref(&file);
        assert!(!can_retry(&[]));
        assert!(can_retry(one));
        assert_eq!(
            failure_label(one, false, true),
            "context.compact.extensions_expired"
        );
        assert_eq!(
            failure_label(one, false, false),
            "context.compact.extension_failed"
        );
        assert_eq!(
            failure_label(one, true, true),
            "context.compact.extensions_timeout"
        );
        let many = vec![file.clone(); NATIVE_ITEM_LIMIT + 1];
        assert!(can_retry(&many[..NATIVE_ITEM_LIMIT]));
        assert!(!can_retry(&many));
        assert_eq!(
            failure_label(&many, false, false),
            "原生菜单支持 1–64 个所选项目"
        );
        let pair = [
            file.clone(),
            LocatedFile {
                path: "C:/other/second.txt".into(),
                ..file
            },
        ];
        assert!(!can_retry(&pair));
        assert_eq!(
            failure_label(&pair, false, false),
            "无法打开 Windows 完整菜单（跨目录多选不支持）"
        );
    }

    #[test]
    fn first_right_click_survives_clear_and_verifies_the_catalog_row() {
        let (pending, target, mut view) = pending_and_view(RowId(-1));
        assert_eq!(pending.next(&view, &target, true), ContextSelection::Wait);

        view.revision += 1;
        view.selection_revision += 1;
        view.state = LoadState::Complete;
        select_target(&mut view, &target, RowId(17));
        assert_eq!(pending.next(&view, &target, false), ContextSelection::Capture);

        view.primary.as_mut().unwrap().1.file.id.object += 1;
        assert_ne!(pending.next(&view, &target, false), ContextSelection::Capture);
    }

    #[test]
    fn previous_clicks_cannot_complete_the_latest_right_click() {
        let (pending, target, mut view) = pending_and_view(RowId(17));
        select_target(&mut view, &target, RowId(8));
        assert_eq!(pending.next(&view, &target, true), ContextSelection::Wait);
        select_target(&mut view, &target, RowId(17));
        view.selection_revision += 1;
        assert_eq!(pending.next(&view, &target, true), ContextSelection::Wait);
        assert_eq!(pending.next(&view, &target, false), ContextSelection::Capture);

        view.ticket.generation += 1;
        assert_eq!(pending.next(&view, &target, true), ContextSelection::Cancel);
    }

    #[test]
    fn a_late_selection_publication_reissues_the_same_right_click() {
        let (pending, target, mut view) = pending_and_view(RowId(17));
        select_target(&mut view, &target, RowId(8));
        assert_eq!(view.revision, pending.revision);
        assert_eq!(pending.next(&view, &target, false), ContextSelection::Reselect);
    }

    #[test]
    fn the_first_menu_reserves_compression_only_for_supported_single_files() {
        let shape = MenuSelectionShape { count: 1, directories: 0 };
        let path = std::path::Path::new("Dawn.PNG");
        assert!(shape.shows_compression(path));
        assert!(!shape.shows_compression(std::path::Path::new("Dawn.txt")));
        assert!(!MenuSelectionShape { directories: 1, ..shape }.shows_compression(path));
        assert!(!MenuSelectionShape { count: 2, ..shape }.shows_compression(path));
    }

    #[test]
    fn the_first_menu_has_the_clicked_files_shape_without_dispatch() {
        let (_, target, view) = pending_and_view(RowId(17));
        let current = MenuContext {
            binding: Binding { owner: 1, ticket: view.ticket, revision: view.revision,
                query_generation: view.query_generation, selection_epoch: view.selection_revision,
                menu_generation: 2 },
            selected: view.selected, selected_directories: 0, selected_unavailable: false,
            selection_pending: true, destination_ready: true, clipboard_available: false,
            mutation_blocked: false,
        };
        assert_eq!(current.binding.ticket, target.key.ticket);
        let visible = MenuSelectionShape { count: 1, directories: 0 }.while_confirming(current);
        assert_eq!(visible.binding, current.binding);
        assert!(policy::visible("system-open", true, visible.selected, visible.selected_directories));
        let model = MenuModel::new(visible, Default::default(), ShellBridge::default(), ShellShape::NotQueried);
        let open = model.rows.iter().find(|row| row.spec.command == MenuCommand::Open).unwrap();
        assert_eq!(open.disabled, Some(fm_application::context_menu::Disabled::SelectionPending));
    }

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
