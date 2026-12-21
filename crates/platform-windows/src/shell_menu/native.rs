use super::{
    Item, Mode, Request, Snapshot, Target,
    packaged, prepare::{Prepared, prepare, wide_path},
    protocol::{ID_FIRST, ID_LAST, MENU_ICON_BYTES},
};
use std::{
    cell::RefCell,
    ops::Range,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        System::{
            Com::IBindCtx,
            Ole::{OleInitialize, OleUninitialize},
        },
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{Interface, PCSTR, PCWSTR, PWSTR, w},
};
pub(super) const WAKE: u32 = WM_APP + 31;
pub(super) const CLOSE: u32 = WM_APP + 32;
#[link(name = "user32")]
unsafe extern "system" {
    fn SetThreadDpiAwarenessContext(context: isize) -> isize;
    fn AttachThreadInput(id_attach: u32, id_attach_to: u32, attach: i32) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
    fn GetUserDefaultUILanguage() -> u16;
}
pub(super) struct Apartment {
    previous_dpi: isize,
}
impl Apartment {
    pub fn new() -> Result<Self, String> {
        // Match physical screen coordinates supplied by the GPUI window; do this
        // before creating the hidden owner. Restore only after its window is gone.
        let previous_dpi = unsafe { SetThreadDpiAwarenessContext(-4) }; // PER_MONITOR_AWARE_V2
        if previous_dpi == 0 {
            return Err("Per-monitor DPI context is unavailable for the native menu helper".into());
        }
        if let Err(error) = unsafe { OleInitialize(None) } {
            unsafe { SetThreadDpiAwarenessContext(previous_dpi) };
            return Err(error.to_string());
        }
        Ok(Self { previous_dpi })
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { OleUninitialize() };
        unsafe { SetThreadDpiAwarenessContext(self.previous_dpi) };
    }
}
pub(super) struct Pidl(pub(super) *mut Common::ITEMIDLIST);
impl Pidl {
    pub(super) fn parse(path: &std::path::Path) -> Result<Self, String> {
        let name = wide_path(path)?;
        let mut ptr = std::ptr::null_mut();
        unsafe { SHParseDisplayName(PCWSTR(name.as_ptr()), None::<&IBindCtx>, &mut ptr, 0, None) }
            .map_err(|error| error.to_string())?;
        Ok(Self(ptr))
    }
}
impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe { ILFree(Some(self.0)) };
    }
}
struct Menu(HMENU);
impl Drop for Menu {
    fn drop(&mut self) {
        let _ = unsafe { DestroyMenu(self.0) };
    }
}
struct Window(HWND);
impl Drop for Window {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}
struct ForwardState {
    cm2: Option<IContextMenu2>,
    cm3: Option<IContextMenu3>,
    closed: Arc<AtomicBool>,
    static_submenus: RefCell<std::collections::BTreeSet<usize>>,
}
thread_local! {static FORWARD:RefCell<Option<Rc<ForwardState>>>=const{RefCell::new(None)};}
thread_local! {
    static POPUP_LOOP_ENTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static POPUP_NEW_SUBMENU_LABELS: RefCell<std::collections::HashMap<u32, String>> = RefCell::new(std::collections::HashMap::new());
    static POPUP_ROOT_MENU: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn menu_is_under_new_submenu(root: HMENU, target: HMENU) -> bool {
    if root.0.is_null() || target.0.is_null() {
        return false;
    }
    let mut stack = vec![(root, 0usize, false)];
    let mut seen = std::collections::HashSet::new();
    while let Some((menu, depth, in_new)) = stack.pop() {
        if depth > 12 || !seen.insert(menu.0 as usize) {
            continue;
        }
        if menu.0 == target.0 {
            return in_new;
        }
        let count = unsafe { GetMenuItemCount(Some(menu)) };
        if count <= 0 {
            continue;
        }
        for index in 0..count as u32 {
            let Ok((item, submenu)) = menu_item(menu, index) else {
                continue;
            };
            if item.submenu && !submenu.0.is_null() {
                let child_in_new = in_new || is_new_submenu_label(&item.label);
                if submenu.0 == target.0 {
                    return child_in_new;
                }
                stack.push((submenu, depth + 1, child_in_new));
            }
        }
    }
    false
}

fn capture_new_submenu_items(submenu: HMENU) {
    let root = POPUP_ROOT_MENU.with(|slot| HMENU(slot.get() as *mut _));
    if !menu_is_under_new_submenu(root, submenu) {
        return;
    }
    let count = unsafe { GetMenuItemCount(Some(submenu)) };
    if count <= 0 {
        return;
    }
    POPUP_NEW_SUBMENU_LABELS.with(|map| {
        let mut map = map.borrow_mut();
        for index in 0..count as u32 {
            if let Ok((item, _)) = menu_item(submenu, index)
                && !item.separator
                && !item.submenu
                && item.id >= ID_FIRST
            {
                map.insert(item.id, item.label);
            }
        }
    });
}
// A projected top-level Shell submenu is tracked as a popup root by Windows.
// Preserve its position in the original COM-owned parent for dynamic initialization.
thread_local! {static PROJECTED_POPUP:std::cell::Cell<Option<(usize,u16)>>=const{std::cell::Cell::new(None)};}
struct ProjectedPopup(Option<(usize,u16)>);
impl ProjectedPopup{
 fn enter(menu:HMENU,index:u32)->Result<Self,String>{
  let index=u16::try_from(index).map_err(|_|"Projected submenu index exceeds native message range")?;
  Ok(Self(PROJECTED_POPUP.with(|slot|slot.replace(Some((menu.0 as usize,index))))))
 }
}
impl Drop for ProjectedPopup{fn drop(&mut self){PROJECTED_POPUP.with(|slot|slot.set(self.0));}}
fn forwarded_popup_position(message:u32,wparam:WPARAM,lparam:LPARAM)->LPARAM{
 if message!=WM_INITMENUPOPUP{return lparam}
 PROJECTED_POPUP.with(|slot|match slot.get(){
  Some((menu,index)) if menu==wparam.0=>LPARAM((lparam.0&!0xffff)|(index as isize)),
  _=>lparam,
 })
}


pub(super) fn is_menu_message(message: u32) -> bool {
    matches!(
        message,
        WM_INITMENUPOPUP | WM_UNINITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR
    )
}
unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // No RefCell borrow or Rust mutable reference survives a reentrant COM call.
    let result = std::panic::catch_unwind(|| {
        if message == WM_ENTERMENULOOP {
            POPUP_LOOP_ENTERED.with(|entered| entered.set(true));
        }
        let state = FORWARD.with(|slot| slot.borrow().clone());
        if message == CLOSE || message == WM_CLOSE {
            if let Some(state) = state {
                state.closed.store(true, Ordering::Release);
            }
            let _ = unsafe { EndMenu() };
            return Some(LRESULT(0));
        }
        if is_menu_message(message) {
            let lparam=forwarded_popup_position(message,wparam,lparam);
            if let Some(state) = state {
                if matches!(message, WM_INITMENUPOPUP | WM_UNINITMENUPOPUP)
                    && state.static_submenus.borrow().contains(&wparam.0) {
                    return None;
                }
                if let Some(cm3) = &state.cm3 {
                    let mut result = LRESULT(0);
                    if unsafe { cm3.HandleMenuMsg2(message, wparam, lparam, Some(&mut result)) }
                        .is_ok()
                    {
                        if message == WM_INITMENUPOPUP {
                            capture_new_submenu_items(HMENU(wparam.0 as *mut _));
                        }
                        return Some(result);
                    }
                }
                if message != WM_MENUCHAR {
                    if let Some(cm2) = &state.cm2 {
                        if unsafe { cm2.HandleMenuMsg(message, wparam, lparam) }.is_ok() {
                            if message == WM_INITMENUPOPUP {
                                capture_new_submenu_items(HMENU(wparam.0 as *mut _));
                            }
                            return Some(LRESULT(
                                if matches!(message, WM_DRAWITEM | WM_MEASUREITEM) {
                                    1
                                } else {
                                    0
                                },
                            ));
                        }
                    }
                }
                if message == WM_INITMENUPOPUP {
                    capture_new_submenu_items(HMENU(wparam.0 as *mut _));
                }
            }
        }
        None
    });
    if let Ok(Some(result)) = result {
        result
    } else {
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }
}
fn owner_window(request: &Request) -> Result<Window, String> {
    validate_owner(request)?;
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        lpszClassName: w!("FilesMateIsolatedShellMenuV1"),
        ..Default::default()
    };
    let atom = unsafe { RegisterClassW(&class) };
    if atom == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
        return Err(windows::core::Error::from_win32().to_string());
    }
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            class.lpszClassName,
            w!("FilesMate Shell menu"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            if request.owner == 0 {
                None
            } else {
                Some(HWND(request.owner as *mut _))
            },
            None,
            None,
            None,
        )
    }
    .map_err(|e| e.to_string())?;
    let window = Window(hwnd);
    unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA) }
        .map_err(|e| e.to_string())?;
    Ok(window)
}
pub(super) fn validate_owner(request: &Request) -> Result<(), String> {
    if request.mode == Mode::Audit {
        return Ok(());
    }
    let hwnd = HWND(request.owner as *mut _);
    let mut pid = 0;
    let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if thread == 0 || pid != request.parent_pid || !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return Err("Shell menu owner closed or does not belong to the requesting process".into());
    }
    Ok(())
}
#[derive(Clone, Debug)]
struct SelectedCommandHint {
    id: u32,
    verb: Option<String>,
    is_new_folder: bool,
}

// Kept outside the range leased to IContextMenu. This is never an InvokeCommand offset.
const HOST_PASTE_ID: u32 = 0x7ff0;
pub(super) enum PopupChoice { Shell(u32), Host(super::HostAction) }

fn is_properties_command(verb: Option<&str>, label: Option<&str>) -> bool {
    if let Some(verb) = verb { return verb.eq_ignore_ascii_case("properties"); }
    let label = strip_accelerator(label.unwrap_or_default().split('\t').next().unwrap_or_default());
    matches!(label.to_ascii_lowercase().as_str(), "properties" | "属性" | "內容" | "內容與屬性" | "プロパティ")
}

pub(super) struct NativeMenu {
    pub request: Request,
    menu: Menu,
    context: IContextMenu,
    prepared: Option<Prepared>,
    directory_selection: bool,
    allocated: u32,
    packaged: packaged::Commands,
    closed: Arc<AtomicBool>,
    _pidls: Vec<Pidl>,
    _folder: IShellFolder,
    window: Window,
    projection: RefCell<Option<super::projection::Projection>>,
    selected_receipt: std::cell::Cell<ProjectedSelectionState>,
    selected_hint: RefCell<Option<SelectedCommandHint>>,
}
impl Drop for NativeMenu {
    fn drop(&mut self) {
        self.close_projection();
        FORWARD.with(|slot| {
            slot.borrow_mut().take();
        });
    }
}
impl NativeMenu {
    #[cfg(test)]
    pub(super) fn build_classic(request: Request, closed: Arc<AtomicBool>) -> Result<(Self, Option<packaged::Probe>), String> {
        Self::build_with_progress(request,closed,None)
    }
    pub(super) fn build_with_progress(request: Request, closed: Arc<AtomicBool>, progress:Option<(u64,super::early::PreviewSender)>) -> Result<(Self, Option<packaged::Probe>), String> {
        use fm_contracts::directory_timing::Span;
        let trace_path = request.files.first().ok_or("Empty Shell selection")?.path.clone();
        let lease_span = Span::new("shell_menu_verify_selection", &trace_path);
        let prepared = prepare(&request)?;
        let directory_selection = prepared.paths.iter().all(|path| {
            prepared.leases.get(path).and_then(|file| file.metadata().ok())
                .is_some_and(|metadata| metadata.is_dir())
        });
        let window = owner_window(&request)?;
        let packaged = (request.mode != Mode::Audit)
            .then(|| packaged::Probe::start(&prepared, request.target, closed.clone(),progress)).flatten();
        drop(lease_span);
        let bind_span = Span::new("shell_menu_bind", &trace_path);
        let pidls = prepared.paths.iter().map(|path| Pidl::parse(path)).collect::<Result<Vec<_>, _>>()?;
        let (folder, context) = if request.target == Target::DirectoryBackground {
            let desktop = unsafe { SHGetDesktopFolder() }.map_err(|e| e.to_string())?;
            let folder: IShellFolder =
                unsafe { desktop.BindToObject(pidls[0].0, None::<&IBindCtx>) }
                    .map_err(|e| e.to_string())?;
            let context: IContextMenu =
                unsafe { folder.CreateViewObject(window.0) }.map_err(|e| e.to_string())?;
            (folder, context)
        } else {
            let mut parent = None;
            let mut children = Vec::new();
            for pidl in &pidls {
                let mut child = std::ptr::null_mut();
                let folder: IShellFolder = unsafe { SHBindToParent(pidl.0, Some(&mut child)) }
                    .map_err(|e| e.to_string())?;
                if parent.is_none() {
                    parent = Some(folder);
                }
                children.push(child as *const Common::ITEMIDLIST);
            }
            let folder = parent.ok_or("Empty selection")?;
            let context: IContextMenu = unsafe { folder.GetUIObjectOf(window.0, &children, None) }
                .map_err(|e| e.to_string())?;
            (folder, context)
        };
        drop(bind_span);
        let menu = Menu(unsafe { CreatePopupMenu() }.map_err(|e| e.to_string())?);
        let mut native = Self {
            request,
            context,
            menu,
            window,
            prepared: Some(prepared),
            directory_selection,
            allocated: 0,
            packaged: packaged::Commands::default(),
            projection: RefCell::new(None),
            selected_receipt: std::cell::Cell::new(ProjectedSelectionState::Legacy),
            selected_hint: RefCell::new(None),
            closed: closed.clone(),
            _pidls: pidls,
            _folder: folder,
        };
        FORWARD.with(|slot| {
            *slot.borrow_mut() = Some(Rc::new(ForwardState {
                cm2: native.context.cast().ok(),
                cm3: native.context.cast().ok(),
                closed,
                static_submenus: RefCell::default(),
            }))
        });
        let flags = if native.request.extended {
            CMF_EXTENDEDVERBS
        } else {
            CMF_NORMAL
        };
        let query_span = Span::new("shell_menu_classic_query", &trace_path);
        let result = unsafe {
            native
                .context
                .QueryContextMenu(native.menu.0, 0, ID_FIRST, ID_LAST, flags)
        };
        drop(query_span);
        result.ok().map_err(|e| e.to_string())?;
        native.allocated = result.0 as u32 & 0xffff;
        if native.allocated > ID_LAST {
            return Err("Shell handler returned command IDs outside its allocation".into());
        }
        Ok((native, packaged))
    }
    pub(super) fn promote(
        &mut self,
        probe:&mut packaged::Probe,
        rows:&[super::early::Header],
    ) -> Result<super::projection::RootOrder,String> {
        let count = || u32::try_from(unsafe { GetMenuItemCount(Some(self.menu.0)) })
            .map_err(|_| "Cannot read native menu size");
        let start = count()?;
        probe.promote(rows,self.menu.0,&mut self.allocated,&mut self.packaged)?;
        if count()? != start + rows.len() as u32 {return Err("Incomplete native package list".into());}
        self.register_static_submenus();
        super::projection::RootOrder::prioritize(start,rows.len() as u32)
    }
    pub(super) fn populate_packaged(&mut self, probe: packaged::Probe) {
        probe.populate(self.menu.0, &mut self.allocated, &mut self.packaged);
        self.register_static_submenus();
    }
    fn register_static_submenus(&self) {
        FORWARD.with(|slot| {
            if let Some(state) = &*slot.borrow() {
                *state.static_submenus.borrow_mut() = self.packaged.submenus.keys().copied().collect();
            }
        });
    }
    pub fn hwnd(&self) -> HWND {
        self.window.0
    }
    /// The projected inventory can wait for the user without holding filesystem leases.
    pub(super) fn release_projection_leases(&mut self) {
        if let Some(prepared) = &mut self.prepared {
            prepared.leases.clear();
        }
    }
    pub(super) fn resume_projection(&mut self) -> Result<(), String> {
        let prepared = self.prepared.as_ref().ok_or("Shell selection is no longer prepared")?;
        if prepared.leases.is_empty() {
            validate_owner(&self.request)?;
            let checked = prepare(&self.request)?;
            if prepared.paths != checked.paths {
                return Err("Shell paths changed since construction".into());
            }
            self.prepared = Some(checked);
        }
        Ok(())
    }
    pub fn begin_projection(&self, snapshot:&Snapshot,order:super::projection::RootOrder)->Result<(),String>{
        let p=super::projection::Projection::ordered(self.menu.0.0 as usize,&snapshot.items,&ProjectionDriver{window:self.window.0,closed:&self.closed},order)?;
        *self.projection.borrow_mut()=Some(p);Ok(())
    }
    fn close_projection(&self){
        let previous=self.projection.borrow_mut().take();
        if let Some(mut p)=previous{p.close(&ProjectionDriver{window:self.window.0,closed:&self.closed});}
    }
    pub fn expand_projected(&self,node:u32)->Result<super::projection::Branch,String>{
        validate_owner(&self.request)?;
        if self.closed.load(Ordering::Acquire){return Err("Menu closed".into());}
        // Drop the RefCell guard before a reentrant COM callback.
        let mut p=self.projection.borrow_mut().take().ok_or("Projection unavailable")?;
        let driver = ProjectionDriver { window: self.window.0, closed: &self.closed };
        let result = p.expand(node, ID_FIRST, self.allocated, &driver);
        *self.projection.borrow_mut()=Some(p);result
    }
    pub fn choose_projected(&self, node: u32) -> Result<u32, String> {
        validate_owner(&self.request)?;
        if self.request.mode != Mode::Interactive || self.closed.load(Ordering::Acquire)
            || self.selected_receipt.get() != ProjectedSelectionState::Legacy
        {
            return Err("Projected choice is not admitted".into());
        }
        let projection = self.projection.borrow_mut().take().ok_or("Projection unavailable")?;
        let driver = ProjectionDriver { window: self.window.0, closed: &self.closed };
        let result = projection.select(node, self.allocated, ID_FIRST, &driver);
        *self.projection.borrow_mut() = Some(projection);
        let selected = result?;
        self.selected_receipt.set(ProjectedSelectionState::Selected(ProjectedSelection {
            token: self.request.token, offset: selected.offset, allocated: self.allocated,
            live_node: selected.live_node,
        }));
        // Submenu and owner-drawn commands are rechecked while their native menu is live.
        if selected.live_node.is_none() {
            self.close_projection();
        }
        Ok(selected.offset)
    }
    pub fn popup_snapshot(&self) -> Snapshot {
        Snapshot {
            token: self.request.token,
            items: Vec::new(),
            application_names: Default::default(),
            registered_verbs: Default::default(),
            total_top_level: 0,
            truncated: false,
            allocated_commands: self.allocated,
            context_menu2: false,
            context_menu3: false,
            native_required: true,
        }
    }
    pub(super) fn append_packaged_snapshot(&self, snapshot: &mut Snapshot) -> Result<(), String> {
        let icon_bytes = snapshot.items.iter().filter_map(|item| item.icon.as_ref()).map(|icon| icon.bgra.len()).sum();
        let addition = self.snapshot_from(snapshot.items.len(), MENU_ICON_BYTES.saturating_sub(icon_bytes),Default::default())?;
        let mut projection = self.projection.borrow_mut().take().ok_or("Projection unavailable")?;
        let driver = ProjectionDriver { window: self.window.0, closed: &self.closed };
        let result = projection.append_root_items(&addition.items, &driver);
        *self.projection.borrow_mut() = Some(projection);
        result?;
        snapshot.items.extend(addition.items);
        snapshot.application_names.extend(addition.application_names);
        snapshot.registered_verbs.extend(addition.registered_verbs);
        snapshot.allocated_commands = addition.allocated_commands;
        snapshot.total_top_level = addition.total_top_level;
        snapshot.truncated = addition.truncated;
        Ok(())
    }
    pub(super) fn snapshot_from(&self, start: usize, mut bytes_left: usize,order:super::projection::RootOrder) -> Result<Snapshot, String> {
        use fm_contracts::directory_timing::Span;
        let trace_path = self.request.files.first().map(|file| file.path.as_path()).unwrap_or(std::path::Path::new(""));
        let item_span = Span::new("shell_menu_read_items", trace_path);
        let count = unsafe { GetMenuItemCount(Some(self.menu.0)) };
        if count < 0 {
            return Err("Cannot enumerate the constructed native menu".into());
        }
        let mut items = Vec::new();
        for index in start as u32..(count as u32).min(128) {
            let (mut item, submenu) = menu_item(self.menu.0, order.position(index))?;
            if item.submenu && let Some((class, verb)) = self.packaged.submenu_identity(submenu) {
                item.canonical_verb = Some(verb);
                item.package_class = Some(class.to_be_bytes());
            }
            // Skip submenu handles and other IDs outside the Shell command allocation.
            if item.canonical_verb.is_none() && !item.separator && item.id >= ID_FIRST
                && item.id - ID_FIRST < self.allocated {
                if let Some(command) = self.packaged.get(item.id) {
                    item.canonical_verb = command.verb();
                    item.package_class = Some(command.class().to_be_bytes());
                } else {
                    let mut verb = [0u16; 256];
                    if unsafe { self.context.GetCommandString((item.id - ID_FIRST) as usize,
                    GCS_VERBW, None, windows::core::PSTR(verb.as_mut_ptr().cast()), verb.len() as u32) }.is_ok() {
                        if let Some(end) = verb.iter().position(|c| *c == 0).filter(|end| *end > 0) {
                            item.canonical_verb = String::from_utf16(&verb[..end]).ok();
                        }
                    }
                }
            }
            items.push(item);
        }
        super::projection::admit_owner_drawn_text(
            self.menu.0.0 as usize, &mut items, ID_FIRST, self.allocated,
            &ProjectionDriver { window: self.window.0, closed: &self.closed },
        );
        drop(item_span);
        let artwork_span = Span::new("shell_menu_read_artwork", trace_path);
        let target = match self.request.target {
            Target::DirectoryBackground => crate::shell_inventory::Target::DirectoryBackground,
            Target::Items if self.directory_selection => crate::shell_inventory::Target::Directory,
            Target::Items => crate::shell_inventory::Target::Files {
                extensions: self.request.files.iter()
                    .filter_map(|file| file.path.extension()?.to_str())
                    .filter(|extension| extension.len() < 63 && extension.chars().all(char::is_alphanumeric))
                    .map(|extension| format!(".{extension}")).collect::<std::collections::BTreeSet<_>>()
                    .into_iter().take(16).collect(),
            },
        };
        let sources = crate::shell_inventory::command_sources(&target, items.iter()
            .filter(|item| !item.separator)
            .map(|item| (item.label.clone(), item.canonical_verb.clone())));
        let mut registry_icons = std::collections::BTreeMap::new();
        for (position, item) in items.iter_mut().enumerate().filter(|(_, item)| !item.separator) {
            if bytes_left < 256 { break; }
            let icon = super::menu_icon::bitmap(self.window.0, self.menu.0, order.position((start + position) as u32))
                .or_else(|| {
                    let location = sources.get(&item.label)?.icon.as_ref()?;
                    registry_icons.entry(location).or_insert_with(|| {
                        let icon = crate::system_icons::registered_menu_icon(location)?;
                        Some(super::menu_icon::compact(super::MenuIcon {
                            width: u32::from(icon.edge), height: u32::from(icon.edge), bgra: icon.bgra,
                        }))
                    }).clone()
                });
            if let Some(icon) = icon.filter(|icon| icon.bgra.len() <= bytes_left) {
                bytes_left -= icon.bgra.len();
                item.icon = Some(icon);
            }
        }
        let application_names = sources.iter().map(|(label, source)| (label.clone(), source.name.clone())).collect();
        let registered_verbs = sources.into_iter().map(|(label, source)| (label, source.verb)).collect();
        drop(artwork_span);
        Ok(Snapshot {
            token: self.request.token,
            items,
            application_names,
            registered_verbs,
            total_top_level: count as usize,
            truncated: count > 128,
            allocated_commands: self.allocated,
            context_menu2: self.context.cast::<IContextMenu2>().is_ok(),
            context_menu3: self.context.cast::<IContextMenu3>().is_ok(),
            native_required: true,
        })
    }
    /// Never called by Audit. This preserves COM-owned dynamic/owner-drawn submenus.
    pub fn choose(&self,index:u32,expected:&Item,x:i32,y:i32)->Result<Option<u32>,String>{
        if self.request.mode!=Mode::Interactive {return Err("Audit cannot choose native entries".into())}
        validate_owner(&self.request)?;
        let (current,submenu)=menu_item(self.menu.0,index)?;
        if self.closed.load(Ordering::Acquire)||current.id!=expected.id||current.label!=expected.label
            ||current.submenu!=expected.submenu||!current.enabled||current.separator||current.label.trim().is_empty(){
            return Err("Native menu entry changed or is unavailable".into())
        }
        if current.submenu {
            let _projection=ProjectedPopup::enter(submenu,index)?;
            self.track_menu(submenu,x,y)?.map(|id| self.shell_offset(id)).transpose()
        }else{self.validate_id(current.id)?;Ok(Some(current.id-ID_FIRST))}
    }
    fn add_background_paste(&self, label: &str) -> Option<u32> {
        if self.request.target != Target::DirectoryBackground || self.request.mode == Mode::Audit
            || label.trim().is_empty() || label.len() > 96 || label.chars().any(char::is_control) {
            return None;
        }
        let sequence = crate::file_clipboard::offered_file_sequence()?;
        let menu = self.menu.0;
        let count = u32::try_from(unsafe { GetMenuItemCount(Some(menu)) }).ok()?;
        for index in 0..count {
            let Ok((item, _)) = menu_item(menu, index) else { continue; };
            if item.id == HOST_PASTE_ID { return None; }
            if !item.separator && !item.submenu && (strip_accelerator(&item.label).eq_ignore_ascii_case(label)
                || item.id.checked_sub(ID_FIRST).filter(|&offset| offset < self.allocated)
                    .and_then(|offset| query_command_verb(&self.context, offset))
                    .is_some_and(|verb| verb.eq_ignore_ascii_case("paste"))) {
                return None;
            }
        }
        // Append instead of shifting the original indices used by dynamic submenus.
        let text: Vec<u16> = format!("{label}\tCtrl+V").encode_utf16().chain([0]).collect();
        unsafe {
            InsertMenuW(menu, count, MF_BYPOSITION | MF_STRING, HOST_PASTE_ID as usize, PCWSTR(text.as_ptr())).ok()?;
            if count != 0 {
                let _ = InsertMenuW(menu, count, MF_BYPOSITION | MF_SEPARATOR, 0, PCWSTR::null());
            }
        }
        Some(sequence)
    }
    pub fn popup(&self, x: i32, y: i32, paste_label: Option<&str>) -> Result<Option<PopupChoice>, String> {
        self.close_projection();
        let paste = paste_label.and_then(|label| self.add_background_paste(label));
        let Some(id) = self.track_menu(self.menu.0, x, y)? else { return Ok(None); };
        if id == HOST_PASTE_ID && let Some(sequence) = paste {
            return Ok(Some(PopupChoice::Host(super::HostAction::Paste { sequence })));
        }
        let offset = self.shell_offset(id)?;
        // The transient context-menu process cannot own a long-lived property
        // sheet. Let the owner re-check the captured target before handoff.
        if self.request.files.len() == 1 && self.selected_hint.borrow().as_ref().is_some_and(|hint| {
            hint.id == id && is_properties_command(hint.verb.as_deref(),
                find_menu_leaf_info(self.menu.0, id).as_ref().map(|(label, _)| label.as_str()))
        }) {
            return Ok(Some(PopupChoice::Host(super::HostAction::Properties)));
        }
        Ok(Some(PopupChoice::Shell(offset)))
    }
    fn track_menu(&self,menu:HMENU,x:i32,y:i32)->Result<Option<u32>,String>{
        if self.request.mode == Mode::Audit {
            return Err("Audit cannot display or invoke menus".into());
        }
        validate_owner(&self.request)?;
        if self.closed.load(Ordering::Acquire) {
            return Ok(None);
        }
        unsafe {
            SetWindowPos(
                self.window.0,
                None,
                x,
                y,
                1,
                1,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
            .map_err(|e| e.to_string())?;
            let _ = ShowWindow(self.window.0, SW_SHOWNOACTIVATE);
            if !SetForegroundWindow(self.window.0).as_bool() {
                // Retry foreground activation by briefly joining the originating
                // FilesMate window's input queue (or the current foreground thread).
                // Never abort early before TrackPopupMenuEx; let TrackPopupMenuEx
                // itself report any genuine Win32 popup failure.
                let me = GetCurrentThreadId();
                let owner_tid = GetWindowThreadProcessId(HWND(self.request.owner as *mut _), None);
                let fg_tid = GetWindowThreadProcessId(GetForegroundWindow(), None);
                let attach_tid = if owner_tid != 0 && owner_tid != me {
                    owner_tid
                } else if fg_tid != 0 && fg_tid != me {
                    fg_tid
                } else {
                    0
                };
                if attach_tid != 0 && AttachThreadInput(me, attach_tid, 1) != 0 {
                    let _ = BringWindowToTop(self.window.0);
                    let _ = SetForegroundWindow(self.window.0);
                    let _ = AttachThreadInput(me, attach_tid, 0);
                }
            }
        }
        POPUP_NEW_SUBMENU_LABELS.with(|map| map.borrow_mut().clear());
        POPUP_ROOT_MENU.with(|slot| slot.set(self.menu.0.0 as usize));
        let selected = track_popup_command(menu, self.window.0, x, y);
        POPUP_ROOT_MENU.with(|slot| slot.set(0));
        unsafe {
            let _ = PostMessageW(Some(self.window.0), WM_NULL, WPARAM(0), LPARAM(0));
            let restore = GetForegroundWindow() == self.window.0;
            let _ = ShowWindow(self.window.0, SW_HIDE);
            if restore && validate_owner(&self.request).is_ok() {
                let _ = SetForegroundWindow(HWND(self.request.owner as *mut _));
            }
        }
        if self.closed.load(Ordering::Acquire) {
            return Ok(None);
        }
        selected
    }
    fn shell_offset(&self, selected: u32) -> Result<u32, String> {
        if selected >= ID_FIRST && selected < ID_FIRST + self.allocated {
            let offset = selected - ID_FIRST;
            let verb = query_command_verb(&self.context, offset);
            let label_info = find_menu_leaf_info(self.menu.0, selected).or_else(|| {
                POPUP_NEW_SUBMENU_LABELS.with(|map| {
                    map.borrow()
                        .get(&selected)
                        .cloned()
                        .map(|label| (label, true))
                })
            });
            let is_new_folder = is_new_folder_command(
                verb.as_deref(),
                label_info.as_ref().map(|(l, n)| (l.as_str(), *n)),
            );
            *self.selected_hint.borrow_mut() = Some(SelectedCommandHint {
                id: selected,
                verb,
                is_new_folder,
            });
        }
        self.validate_id(selected)?;
        Ok(selected - ID_FIRST)
    }
    pub fn selected_is_new_folder(&self, offset: u32) -> bool {
        if self.request.target != Target::DirectoryBackground {
            return false;
        }
        let Some(command_id) = offset.checked_add(ID_FIRST) else {
            return false;
        };
        self.selected_hint
            .borrow()
            .as_ref()
            .is_some_and(|hint| hint.id == command_id && hint.is_new_folder)
    }
    fn validate_id(&self, id: u32) -> Result<(), String> {
        if id < ID_FIRST || id >= ID_FIRST + self.allocated {
            return Err("Selected command is outside this menu instance".into());
        }
        if let Err(err) = validate_leaf(self.menu.0, id) {
            // Dynamic Shell submenus (such as Windows "New -> Folder") may purge
            // their submenu entries on WM_UNINITMENUPOPUP right after TrackPopupMenuEx
            // returns the selected ID. Admit if the exact captured popup selection
            // carries a verified Shell verb or New Folder leaf hint.
            let admitted = self.selected_hint.borrow().as_ref().is_some_and(|hint| {
                hint.id == id && (hint.verb.is_some() || hint.is_new_folder)
            });
            if !admitted {
                return Err(err);
            }
        }
        Ok(())
    }
    /// Only the helper's second-phase authorization path calls this. Never tested
    /// against real verbs. Third-party changes are external, not coordinator receipts.
    pub fn invoke(&mut self, offset: u32) -> Result<(), String> {
        if self.request.mode == Mode::Audit || self.closed.load(Ordering::Acquire) {
            return Err("Menu invocation is not admitted".into());
        }
        validate_owner(&self.request)?;
        let command_id = offset.checked_add(ID_FIRST).ok_or("Command overflow")?;
        let live_node = admit_projected_selection(
            &self.selected_receipt,
            self.request.token,
            self.allocated,
            offset,
            || self.validate_id(command_id),
        )?;
        let checked = prepare(&self.request)?;
        if self
            .prepared
            .as_ref()
            .is_none_or(|old| old.paths != checked.paths)
        {
            return Err("Shell paths changed since construction".into());
        }
        if let Some(node) = live_node {
            let projection = self.projection.borrow();
            let driver = ProjectionDriver { window: self.window.0, closed: &self.closed };
            projection.as_ref().ok_or("The selected native menu is no longer open")?
                .revalidate_live_selection(node, offset, self.allocated, ID_FIRST, &driver)?;
            if self.closed.load(Ordering::Acquire) {
                return Err("The selected native menu closed before invocation".into());
            }
        }
        let target_dir = if self.request.target == Target::DirectoryBackground {
            checked.paths.first().cloned()
        } else {
            checked.paths.first().and_then(|p| p.parent().map(|d| d.to_path_buf()))
        };
        let is_new_folder = self.request.target == Target::DirectoryBackground && {
            let hinted = self
                .selected_hint
                .borrow()
                .as_ref()
                .filter(|h| h.id == command_id)
                .map(|h| h.is_new_folder);
            hinted.unwrap_or_else(|| {
                let verb = query_command_verb(&self.context, offset);
                let label_info = find_menu_leaf_info(self.menu.0, command_id);
                is_new_folder_command(
                    verb.as_deref(),
                    label_info.as_ref().map(|(l, n)| (l.as_str(), *n)),
                )
            })
        };
        let before_entries = if is_new_folder {
            target_dir.as_deref().and_then(snapshot_directory_entries)
        } else {
            None
        };
        // Delete/rename verbs require releasing deny-delete leases. Shell is an
        // external API: it cannot provide our transactional identity/undo guarantee.
        self.prepared.take();
        drop(checked.leases);
        if let Some(command) = self.packaged.get(command_id) {
            return command.invoke(&checked.paths);
        }
        let dir_wide = target_dir.as_deref().and_then(|dir| wide_path(dir).ok());
        let dir_ansi = target_dir.as_deref().and_then(|dir| {
            let text = strip_verbatim_prefix(dir);
            if text.is_ascii() && !text.as_bytes().contains(&0) {
                let mut bytes = text.into_bytes();
                bytes.push(0);
                Some(bytes)
            } else {
                None
            }
        });
        let info = CMINVOKECOMMANDINFOEX {
            cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
            fMask: 0x00004000 | 0x00000100, // UNICODE | NOASYNC; no ASYNCOK and no command string.
            hwnd: self.window.0,
            lpVerb: PCSTR(offset as usize as *const u8),
            lpVerbW: PCWSTR(offset as usize as *const u16),
            lpDirectory: dir_ansi
                .as_ref()
                .map_or(PCSTR::null(), |b| PCSTR(b.as_ptr())),
            lpDirectoryW: dir_wide
                .as_ref()
                .map_or(PCWSTR::null(), |w| PCWSTR(w.as_ptr())),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let invoke_result = unsafe {
            self.context
                .InvokeCommand((&info as *const CMINVOKECOMMANDINFOEX).cast())
        }
        .map_err(|e| e.to_string());
        if self.request.target == Target::DirectoryBackground {
            // Give COM/Shell handlers a brief STA pump before the isolated helper exits.
            pump_sta_briefly(Duration::from_millis(120));
        }
        if is_new_folder
            && let Some(dir) = target_dir.as_deref()
        {
            let created_on_disk = before_entries
                .as_ref()
                .and_then(|before| {
                    snapshot_directory_entries(dir)
                        .map(|after| after.iter().any(|name| !before.contains(name)))
                })
                .unwrap_or(false);
            if invoke_result.is_err() || !created_on_disk {
                // Some Windows builds/configurations require an Explorer IFolderView site
                // for CNewMenu::NewFolder. Guarantee creation directly and notify Shell.
                create_fallback_new_folder(dir)?;
                return Ok(());
            }
        }
        invoke_result
    }
}

fn strip_verbatim_prefix(path: &std::path::Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.into_owned()
    }
}

fn query_command_verb(context: &IContextMenu, offset: u32) -> Option<String> {
    let mut verb = [0u16; 256];
    unsafe {
        context.GetCommandString(
            offset as usize,
            GCS_VERBW,
            None,
            windows::core::PSTR(verb.as_mut_ptr().cast()),
            verb.len() as u32,
        )
    }
    .ok()?;
    let end = verb.iter().position(|&c| c == 0)?;
    let text = String::from_utf16(&verb[..end]).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn strip_accelerator(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '&' {
            if let Some(&next) = chars.peek() {
                out.push(next);
                chars.next();
            }
            continue;
        }
        if ch == '(' || ch == '（' {
            // Strip CJK accelerator suffixes like "(&W)" or "(&F)".
            let rest: String = chars.clone().collect();
            if rest.starts_with('&') && rest.contains(')') {
                while let Some(c) = chars.next() {
                    if c == ')' {
                        break;
                    }
                }
                continue;
            }
        }
        out.push(ch);
    }
    out.trim().to_owned()
}

fn is_new_submenu_label(label: &str) -> bool {
    let clean = strip_accelerator(label);
    let lower = clean.to_ascii_lowercase();
    clean == "新建" || clean == "新增" || clean == "新規作成" || lower == "new"
}

fn is_new_folder_command(verb: Option<&str>, label_info: Option<(&str, bool)>) -> bool {
    if verb.is_some_and(|v| v.eq_ignore_ascii_case("NewFolder")) {
        return true;
    }
    let Some((raw_label, in_new_submenu)) = label_info else {
        return false;
    };
    let clean = strip_accelerator(raw_label);
    let lower = clean.to_ascii_lowercase();
    if clean.contains("新建文件夹")
        || clean.contains("新增資料夾")
        || lower.contains("new folder")
    {
        return true;
    }
    in_new_submenu
        && (clean == "文件夹"
            || clean == "資料夾"
            || clean == "フォルダー"
            || lower == "folder")
}

fn find_menu_leaf_info(root: HMENU, target_id: u32) -> Option<(String, bool)> {
    let mut stack = vec![(root, 0usize, false)];
    let mut seen = std::collections::HashSet::new();
    let mut total = 0usize;
    while let Some((menu, depth, in_new)) = stack.pop() {
        if depth > 16 || !seen.insert(menu.0 as usize) {
            continue;
        }
        let count = unsafe { GetMenuItemCount(Some(menu)) };
        if count <= 0 {
            continue;
        }
        for index in 0..count as u32 {
            total += 1;
            if total > 4096 {
                return None;
            }
            let Ok((item, submenu)) = menu_item(menu, index) else {
                continue;
            };
            if item.separator {
                continue;
            }
            if item.submenu {
                let child_in_new = in_new || is_new_submenu_label(&item.label);
                stack.push((submenu, depth + 1, child_in_new));
            } else if item.id == target_id {
                return Some((item.label, in_new));
            }
        }
    }
    None
}

fn snapshot_directory_entries(dir: &std::path::Path) -> Option<std::collections::HashSet<String>> {
    let mut set = std::collections::HashSet::new();
    for entry in std::fs::read_dir(dir).ok()? {
        if let Ok(entry) = entry {
            set.insert(entry.file_name().to_string_lossy().to_ascii_lowercase());
        }
    }
    Some(set)
}

fn pump_sta_briefly(duration: Duration) {
    let deadline = Instant::now() + duration;
    let mut msg = MSG::default();
    while Instant::now() < deadline {
        let mut drained = false;
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            drained = true;
            if msg.message == WM_QUIT {
                return;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if !drained {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn create_fallback_new_folder(dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let lang = unsafe { GetUserDefaultUILanguage() };
    let base = match lang & 0x03ff {
        0x04 => {
            // Primary language Chinese: distinguish Simplified (0x0804/0x1004) vs Traditional.
            if matches!(lang, 0x0404 | 0x0c04 | 0x1404) {
                "新增資料夾"
            } else {
                "新建文件夹"
            }
        }
        0x11 => "新しいフォルダー",
        _ => "New folder",
    };
    for idx in 1..=1000u32 {
        let name = if idx == 1 {
            base.to_owned()
        } else {
            format!("{base} ({idx})")
        };
        let candidate = dir.join(&name);
        if candidate.exists() {
            continue;
        }
        match std::fs::create_dir(&candidate) {
            Ok(()) => {
                if let Ok(wide) = wide_path(&candidate) {
                    unsafe {
                        SHChangeNotify(
                            SHCNE_MKDIR,
                            SHCNF_PATHW | SHCNF_FLUSHNOWAIT,
                            Some(wide.as_ptr().cast()),
                            None,
                        );
                    }
                }
                return Ok(candidate);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(format!("Failed to create new folder: {err}")),
        }
    }
    Err("Could not allocate a unique name for the new folder".into())
}
fn track_popup_command(menu: HMENU, owner: HWND, x: i32, y: i32) -> Result<Option<u32>, String> {
    POPUP_LOOP_ENTERED.with(|entered| {
        let previous = entered.replace(false);
        let (selected, error) = unsafe {
            SetLastError(ERROR_SUCCESS);
            let selected = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, x, y, owner, None);
            (selected.0 as u32, GetLastError())
        };
        popup_result(selected, error, entered.replace(previous))
    })
}

fn popup_result(selected: u32, error: WIN32_ERROR, loop_entered: bool) -> Result<Option<u32>, String> {
    // Once the menu loop has run, its callbacks may have set the thread's last error.
    // Report errors before the loop, and keep a dismissal after it as a cancellation.
    match selected {
        0 if !loop_entered && error != ERROR_SUCCESS => {
            Err(format!("Windows could not open the menu (Win32 error {})", error.0))
        }
        0 => Ok(None),
        id => Ok(Some(id)),
    }
}

#[cfg(test)]
mod popup_failure_tests {
    use super::*;

    #[test]
    fn popup_open_failure_reports_the_actual_win32_rejection() {
        // Invalid handles are rejected before any menu or user input is involved.
        let error = track_popup_command(HMENU::default(), HWND::default(), 0, 0).unwrap_err();
        assert!(error.contains(&format!("Win32 error {}", ERROR_INVALID_MENU_HANDLE.0)), "{error}");
        println!("{error}");
    }

    #[test]
    fn popup_open_failure_keeps_a_dismissal_without_a_definite_open_error() {
        assert_eq!(popup_result(0, ERROR_SUCCESS, false), Ok(None));
        assert_eq!(popup_result(0, ERROR_INVALID_MENU_HANDLE, true), Ok(None));
    }
}

fn menu_item(menu: HMENU, index: u32) -> Result<(Item, HMENU), String> {
    let mut text = [0u16; 1025];
    let mut info = MENUITEMINFOW {
        cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_ID | MIIM_FTYPE | MIIM_STATE | MIIM_SUBMENU | MIIM_STRING,
        dwTypeData: PWSTR(text.as_mut_ptr()),
        cch: 1024,
        ..Default::default()
    };
    unsafe { GetMenuItemInfoW(menu, index, true, &mut info) }.map_err(|e| e.to_string())?;
    let end = text.iter().position(|c| *c == 0).unwrap_or(1024).min(1024);
    let item = Item {
        id: info.wID,
        label: String::from_utf16_lossy(&text[..end]),
        enabled: info.fState.0 & 3 == 0,
        checked: info.fState.contains(MFS_CHECKED),
        separator: info.fType.contains(MFT_SEPARATOR),
        owner_drawn: info.fType.contains(MFT_OWNERDRAW),
        owner_drawn_text: false,
        canonical_verb: None,
        package_class: None,
        icon: None,
        submenu: !info.hSubMenu.0.is_null(),
    };
    Ok((item, info.hSubMenu))
}
pub(super) fn validate_leaf(root: HMENU, id: u32) -> Result<(), String> {
    let mut stack = vec![(root, 0)];
    let mut seen = std::collections::HashSet::new();
    let mut total = 0;
    while let Some((menu, depth)) = stack.pop() {
        if depth > 16 || !seen.insert(menu.0 as usize) {
            return Err("Native submenu graph exceeds budget or contains a cycle".into());
        }
        let count = unsafe { GetMenuItemCount(Some(menu)) };
        if count < 0 {
            return Err("Invalid native submenu".into());
        }
        for index in 0..count as u32 {
            total += 1;
            if total > 4096 {
                return Err("Native menu validation budget exceeded".into());
            }
            let (item, submenu) = menu_item(menu, index)?;
            if !item.enabled || item.separator {
                continue;
            }
            if item.submenu {
                stack.push((submenu, depth + 1));
            } else if item.id == id {
                return Ok(());
            }
        }
    }
    Err("Selected command is no longer an enabled menu leaf".into())
}

#[cfg(test)]
mod forwarding_tests {
    use super::*;
    use std::sync::Mutex;
    use windows::core::{HRESULT, PSTR, implement};
    #[implement(IContextMenu3)]
    struct Probe {
        calls: Arc<Mutex<Vec<(u8, u32)>>>,
        positions:Arc<Mutex<Vec<isize>>>,
    }
    impl IContextMenu_Impl for Probe_Impl {
        fn QueryContextMenu(&self, _: HMENU, _: u32, _: u32, _: u32, _: u32) -> HRESULT {
            HRESULT(0)
        }
        fn InvokeCommand(&self, _: *const CMINVOKECOMMANDINFO) -> windows::core::Result<()> {
            self.calls.lock().unwrap().push((9, 0));
            Err(E_NOTIMPL.into())
        }
        fn GetCommandString(
            &self,
            _: usize,
            _: u32,
            _: *const u32,
            _: PSTR,
            _: u32,
        ) -> windows::core::Result<()> {
            Err(E_NOTIMPL.into())
        }
    }
    impl IContextMenu2_Impl for Probe_Impl {
        fn HandleMenuMsg(&self, message: u32, _: WPARAM, lparam: LPARAM) -> windows::core::Result<()> {
            self.calls.lock().unwrap().push((2, message));
            if message==WM_INITMENUPOPUP{self.positions.lock().unwrap().push(lparam.0);}
            Ok(())
        }
    }
    impl IContextMenu3_Impl for Probe_Impl {
        fn HandleMenuMsg2(
            &self,
            message: u32,
            _: WPARAM,
            lparam: LPARAM,
            result: *mut LRESULT,
        ) -> windows::core::Result<()> {
            self.calls.lock().unwrap().push((3, message));
            if message==WM_INITMENUPOPUP{self.positions.lock().unwrap().push(lparam.0);}
            if message == WM_MEASUREITEM || (message==WM_INITMENUPOPUP && (lparam.0&0xffff)==9) {
                return Err(E_NOTIMPL.into());
            }
            if !result.is_null() {
                unsafe { *result = LRESULT(0x20001) };
            }
            Ok(())
        }
    }
    #[test]
    fn projected_popup_nested_guards_restore_outer_and_previous_slots() {
        assert_eq!(PROJECTED_POPUP.with(|slot|slot.get()),None);
        let c=HMENU(0x1111usize as *mut _);
        let a=HMENU(0x2222usize as *mut _);
        let b=HMENU(0x3333usize as *mut _);
        {
            let _previous=ProjectedPopup::enter(c,3).unwrap();
            {
                let _outer=ProjectedPopup::enter(a,7).unwrap();
                {
                    let _inner=ProjectedPopup::enter(b,11).unwrap();
                    assert_eq!(PROJECTED_POPUP.with(|slot|slot.get()),Some((0x3333,11)));
                    assert_eq!(forwarded_popup_position(WM_INITMENUPOPUP,WPARAM(0x3333),LPARAM(0x10000)).0,0x1000b);
                    assert_eq!(forwarded_popup_position(WM_INITMENUPOPUP,WPARAM(0x2222),LPARAM(5)).0,5);
                }
                assert_eq!(PROJECTED_POPUP.with(|slot|slot.get()),Some((0x2222,7)));
                assert_eq!(forwarded_popup_position(WM_INITMENUPOPUP,WPARAM(0x2222),LPARAM(0x10000)).0,0x10007);
                assert_eq!(forwarded_popup_position(WM_INITMENUPOPUP,WPARAM(0x3333),LPARAM(5)).0,5);
            }
            assert_eq!(PROJECTED_POPUP.with(|slot|slot.get()),Some((0x1111,3)));
        }
        assert_eq!(PROJECTED_POPUP.with(|slot|slot.get()),None);
        assert_eq!(forwarded_popup_position(WM_INITMENUPOPUP,WPARAM(0x1111),LPARAM(5)).0,5);
    }

    #[test]
    fn shell_menu_forwards_native_messages_and_preserves_v3_result_with_v2_fallback() {
        let _apartment = Apartment::new().unwrap();
        let request = Request {
            version: crate::shell_menu::VERSION,
            token: 1,
            parent_pid: std::process::id(),
            owner: 0,
            mode: Mode::Audit,
            target: Target::Items,
            files: Vec::new(),
            roots: Vec::new(),
            extended: false,
        };
        let window = owner_window(&request).unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let positions=Arc::new(Mutex::new(Vec::new()));
        let cm3: IContextMenu3 = Probe {
            calls: calls.clone(),
            positions:positions.clone(),
        }
        .into();
        FORWARD.with(|slot| {
            *slot.borrow_mut() = Some(Rc::new(ForwardState {
                cm2: cm3.cast().ok(),
                cm3: Some(cm3),
                closed: Arc::new(AtomicBool::new(false)),
                static_submenus: RefCell::default(),
            }))
        });
        for message in [
            WM_INITMENUPOPUP,
            WM_DRAWITEM,
            WM_MENUCHAR,
            WM_UNINITMENUPOPUP,
        ] {
            assert_eq!(
                unsafe { SendMessageW(window.0, message, Some(WPARAM(0)), Some(LPARAM(0))) }.0,
                0x20001
            );
        }
        assert_eq!(
            unsafe { SendMessageW(window.0, WM_MEASUREITEM, Some(WPARAM(0)), Some(LPARAM(0))) }.0,
            1
        );
        let observed = calls.lock().unwrap().clone();
        assert_eq!(observed.iter().filter(|(v, _)| *v == 3).count(), 5);
        assert!(observed.contains(&(2, WM_MEASUREITEM)));
        assert!(!observed.iter().any(|(v, _)| *v == 9));
        let projected=HMENU(0x1234usize as *mut _);
        {
            let _projection=ProjectedPopup::enter(projected,7).unwrap();
            unsafe{SendMessageW(window.0,WM_INITMENUPOPUP,Some(WPARAM(0x1234)),Some(LPARAM(0x10000)))};
            assert_eq!(positions.lock().unwrap().last(),Some(&0x10007));
            unsafe{SendMessageW(window.0,WM_INITMENUPOPUP,Some(WPARAM(0x5678)),Some(LPARAM(3)))};
            assert_eq!(positions.lock().unwrap().last(),Some(&3));
            assert_eq!(forwarded_popup_position(WM_MENUCHAR,WPARAM(0x1234),LPARAM(11)).0,11);
        }
        unsafe{SendMessageW(window.0,WM_INITMENUPOPUP,Some(WPARAM(0x1234)),Some(LPARAM(2)))};
        assert_eq!(positions.lock().unwrap().last(),Some(&2));
        assert!(ProjectedPopup::enter(projected,u16::MAX as u32+1).is_err());
        {
            let _projection=ProjectedPopup::enter(projected,9).unwrap();
            unsafe{SendMessageW(window.0,WM_INITMENUPOPUP,Some(WPARAM(0x1234)),Some(LPARAM(0)))};
            assert_eq!(calls.lock().unwrap().last(),Some(&(2,WM_INITMENUPOPUP)));
            assert_eq!(positions.lock().unwrap().last(),Some(&9));
        }
        FORWARD.with(|slot| {
            slot.borrow_mut().take();
        });
    }
}

// This exact, single-use receipt stays inside the helper. Ordinary projected
// commands may outlive UNINIT; an owner-drawn command also needs its live node.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct ProjectedSelection{token:u64,offset:u32,allocated:u32,live_node:Option<u32>}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum ProjectedSelectionState{Legacy,Selected(ProjectedSelection),Consumed}
fn admit_projected_selection(receipt:&std::cell::Cell<ProjectedSelectionState>,token:u64,allocated:u32,offset:u32,legacy:impl FnOnce()->Result<(),String>)->Result<Option<u32>,String>{
    match receipt.replace(ProjectedSelectionState::Consumed){
      ProjectedSelectionState::Selected(selected)=>{
        if selected.token!=token||selected.allocated!=allocated||selected.offset!=offset||offset>=allocated{
            return Err("Projected selection receipt mismatch".into());
        }
        Ok(selected.live_node)
      }
      ProjectedSelectionState::Legacy=>legacy().map(|()|None),
      ProjectedSelectionState::Consumed=>Err("Selection receipt already consumed".into()),
    }
}

struct ProjectionDriver<'a>{window:HWND,closed:&'a AtomicBool}
impl super::projection::Driver for ProjectionDriver<'_>{
 fn icon(&self, menu: usize, position: u32) -> Option<super::MenuIcon> {
  super::menu_icon::bitmap(self.window, HMENU(menu as *mut _), position)
 }
 fn read(&self,menu:usize,position:u32)->Result<(Item,usize),String>{
  let (item,child)=menu_item(HMENU(menu as *mut _),position)?;Ok((item,child.0 as usize))
 }
 fn count(&self,menu:usize)->Result<usize,String>{let n=unsafe{GetMenuItemCount(Some(HMENU(menu as *mut _)))};if n<0{Err("Submenu enumeration failed".into())}else{Ok(n as usize)}}
    fn init(&self, menu: usize, position: u32, command_ids: Range<u32>) -> Result<(), String> {
        // These submenus were built from the package response. They cannot
        // receive WM_INITMENUPOPUP from classic handlers, and disabled children
        // are final. Do not pump a speculative 80 ms update for each branch.
        if FORWARD.with(|slot| slot.borrow().as_ref()
            .is_some_and(|state| state.static_submenus.borrow().contains(&menu)))
        {
            return Ok(());
        }
        let position = u16::try_from(position)
            .map_err(|_| "Submenu position exceeds native message range")?;
        unsafe {
            SendMessageW(self.window, WM_INITMENUPOPUP, Some(WPARAM(menu)), Some(LPARAM(position as isize)));
        }

        // Some handlers resolve an initially disabled command by posting to this STA.
        // Keep this submenu initialized and read only its actual native state.
        let deadline = Instant::now() + Duration::from_millis(80);
        loop {
            if self.closed.load(Ordering::Acquire) {
                return Err("Menu closed during initialization".into());
            }
            if !self.has_disabled_command(menu, &command_ids)? {
                return Ok(());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(());
            }
            let result = unsafe {
                MsgWaitForMultipleObjectsEx(
                    None, remaining.as_millis().clamp(1, 15) as u32, QS_ALLINPUT, MWMO_INPUTAVAILABLE,
                )
            };
            if result != WAIT_OBJECT_0 && result != WAIT_TIMEOUT {
                return Err("Cannot wait for native submenu state".into());
            }
            let mut message = MSG::default();
            while !self.closed.load(Ordering::Acquire)
                && Instant::now() < deadline
                && unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() }
            {
                if message.message == WM_QUIT {
                    self.closed.store(true, Ordering::Release);
                    unsafe { PostQuitMessage(message.wParam.0 as i32) };
                    return Err("Menu closed during initialization".into());
                }
                unsafe {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }
    }
 fn uninit(&self,menu:usize){unsafe{SendMessageW(self.window,WM_UNINITMENUPOPUP,Some(WPARAM(menu)),Some(LPARAM(0)))};}
}

impl ProjectionDriver<'_> {
    fn has_disabled_command(&self, menu: usize, command_ids: &Range<u32>) -> Result<bool, String> {
        use super::projection::{Driver, MAX_ROWS};

        for position in 0..self.count(menu)?.min(MAX_ROWS) {
            let (item, _) = self.read(menu, position as u32)?;
            if !item.enabled && !item.separator && !item.submenu && command_ids.contains(&item.id) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod p97_lazy_com_tests{
 use super::*;
 use super::super::projection::{Driver,Projection};
 use std::sync::Mutex;
 use windows::core::{HRESULT,PSTR,implement};
 #[implement(IContextMenu3)]
 struct LazyProbe{child:usize,grandchild:usize,log:Arc<Mutex<Vec<(u8,u32,usize,isize)>>>,invoke:Arc<AtomicBool>}
 impl LazyProbe_Impl{
  fn populate(&self,message:u32,w:WPARAM,l:LPARAM)->windows::core::Result<()>{
   if message==WM_UNINITMENUPOPUP{
    let menu=HMENU(w.0 as *mut _);
    while unsafe{GetMenuItemCount(Some(menu))}>0{unsafe{DeleteMenu(menu,0,MF_BYPOSITION)?;}}
    return Ok(());
   }
   if message!=WM_INITMENUPOPUP{return Ok(());}
   let menu=HMENU(w.0 as *mut _);
   if unsafe{GetMenuItemCount(Some(menu))}!=0{return Ok(());}
   if w.0==self.child{
    unsafe{AppendMenuW(menu,MF_STRING,2,w!("static leaf"))?;AppendMenuW(menu,MF_POPUP,self.grandchild,w!("dynamic nested"))?;}
   }else if w.0==self.grandchild{
    unsafe{AppendMenuW(menu,MF_STRING,7,w!("dynamic leaf"))?;}
   }
   if l.0!=1{return Err(E_NOTIMPL.into());}Ok(())
  }
 }
 impl IContextMenu_Impl for LazyProbe_Impl{
  fn QueryContextMenu(&self,_:HMENU,_:u32,_:u32,_:u32,_:u32)->HRESULT{HRESULT(0)}
  fn InvokeCommand(&self,_:*const CMINVOKECOMMANDINFO)->windows::core::Result<()>{self.invoke.store(true,Ordering::Release);Err(E_NOTIMPL.into())}
  fn GetCommandString(&self,_:usize,_:u32,_:*const u32,_:PSTR,_:u32)->windows::core::Result<()>{Err(E_NOTIMPL.into())}
 }
 impl IContextMenu2_Impl for LazyProbe_Impl{
  fn HandleMenuMsg(&self,m:u32,w:WPARAM,l:LPARAM)->windows::core::Result<()>{self.log.lock().unwrap().push((2,m,w.0,l.0));self.populate(m,w,l)}
 }
 impl IContextMenu3_Impl for LazyProbe_Impl{
  fn HandleMenuMsg2(&self,m:u32,w:WPARAM,l:LPARAM,r:*mut LRESULT)->windows::core::Result<()>{
   self.log.lock().unwrap().push((3,m,w.0,l.0));
   if m==WM_INITMENUPOPUP&&w.0==self.grandchild{return Err(E_NOTIMPL.into());}
   self.populate(m,w,l)?;if !r.is_null(){unsafe{*r=LRESULT(0);}}Ok(())
  }
 }
 #[test]
 fn p97_lazy_native_driver_projects_dynamic_grandchild_v3_v2_and_releases_without_invoking(){
  let _apartment=Apartment::new().unwrap();
  let request=Request{version:crate::shell_menu::VERSION,token:1,parent_pid:std::process::id(),owner:0,mode:Mode::Audit,target:Target::Items,files:Vec::new(),roots:Vec::new(),extended:false};
  let window=owner_window(&request).unwrap();
  let root=Menu(unsafe{CreatePopupMenu()}.unwrap());let child=unsafe{CreatePopupMenu()}.unwrap();let grandchild=unsafe{CreatePopupMenu()}.unwrap();
  unsafe{AppendMenuW(root.0,MF_STRING,1,w!("root leaf")).unwrap();AppendMenuW(root.0,MF_POPUP,child.0 as usize,w!("lazy child")).unwrap();}
  let log=Arc::new(Mutex::new(Vec::new()));let invoked=Arc::new(AtomicBool::new(false));
  let cm3:IContextMenu3=LazyProbe{child:child.0 as usize,grandchild:grandchild.0 as usize,log:log.clone(),invoke:invoked.clone()}.into();
  let closed=Arc::new(AtomicBool::new(false));
  FORWARD.with(|slot|*slot.borrow_mut()=Some(Rc::new(ForwardState{cm2:cm3.cast().ok(),cm3:Some(cm3),closed:closed.clone(),static_submenus:RefCell::default()})));
  struct Reset;impl Drop for Reset{fn drop(&mut self){FORWARD.with(|s|{s.borrow_mut().take();});}}
  let _reset=Reset;
  let d=ProjectionDriver{window:window.0,closed:&closed};
  let roots=(0..2).map(|i|d.read(root.0.0 as usize,i).unwrap().0).collect::<Vec<_>>();
  let mut projection=Projection::new(root.0.0 as usize,&roots,&d).unwrap();
  assert_eq!(d.count(child.0 as usize).unwrap(),0);
  let children=projection.expand(1,ID_FIRST,10,&d).unwrap();assert_eq!(children.items.len(),2);
  let nested=children.items[1].0;let leaf=projection.expand(nested,ID_FIRST,10,&d).unwrap();assert_eq!(leaf.items.len(),1);
  let leaf = leaf.items[0].0;
  let selection = projection.select(leaf, 10, 1, &d).unwrap();
  assert_eq!((selection.offset, selection.live_node), (6, Some(leaf)));
  let receipt=std::cell::Cell::new(ProjectedSelectionState::Selected(ProjectedSelection{token:1,offset:6,allocated:10,live_node:Some(leaf)}));
  let selected = admit_projected_selection(&receipt,1,10,6,||validate_leaf(root.0,7)).unwrap();
  assert_eq!(selected, Some(leaf));
  assert!(projection.revalidate_live_selection(leaf, 6, 10, 1, &d).is_ok());
  assert!(admit_projected_selection(&receipt,1,10,6,||validate_leaf(root.0,7)).is_err());
  projection.close(&d);
  assert!(projection.revalidate_live_selection(leaf, 6, 10, 1, &d).is_err());
  assert!(validate_leaf(root.0,7).is_err());
  let events=log.lock().unwrap();assert!(events.contains(&(3,WM_INITMENUPOPUP,child.0 as usize,1)));
  assert!(events.contains(&(2,WM_INITMENUPOPUP,grandchild.0 as usize,1)));
  let uninit=events.iter().filter(|e|e.1==WM_UNINITMENUPOPUP).map(|e|e.2).collect::<Vec<_>>();
  assert_eq!(uninit,vec![grandchild.0 as usize,child.0 as usize]);assert!(!invoked.load(Ordering::Acquire));
 }
}

#[cfg(test)]mod p97_receipt_tests{
 use super::*;
 #[test]fn p97_projected_receipt_exact_scope_and_once_only(){
  for (token,allocation,offset) in [(2,10,6),(1,11,6),(1,10,7),(1,6,6)]{
   let receipt=std::cell::Cell::new(ProjectedSelectionState::Selected(ProjectedSelection{token:1,offset:6,allocated:10,live_node:None}));
   assert!(admit_projected_selection(&receipt,token,allocation,offset,||panic!("receipt must not use stale menu")).is_err());
   assert_eq!(receipt.get(),ProjectedSelectionState::Consumed);
  }
  let receipt=std::cell::Cell::new(ProjectedSelectionState::Selected(ProjectedSelection{token:1,offset:6,allocated:10,live_node:None}));
  assert!(admit_projected_selection(&receipt,1,10,6,||panic!("dynamic menu already removed")).is_ok());
  assert_eq!(receipt.get(),ProjectedSelectionState::Consumed);
 }
}

#[cfg(test)]
mod directory_background_new_folder_tests {
    use super::*;
    use crate::locate;
    use std::path::PathBuf;

    #[test]
    fn host_properties_only_recognizes_the_standard_command() {
        assert!(is_properties_command(Some("Properties"), None));
        for label in ["属性(&R)", "內容(&R)", "&Properties\tAlt+Enter", "プロパティ(&R)"] {
            assert!(is_properties_command(None, Some(label)));
        }
        assert!(!is_properties_command(Some("other"), Some("Properties")));
        assert!(!is_properties_command(None, Some("Extension Properties")));
        assert!(HOST_PASTE_ID >= ID_FIRST + ID_LAST);
    }

    #[test]
    fn new_folder_command_detection_matches_native_and_localized_entries() {
        assert!(is_new_folder_command(Some("NewFolder"), None));
        assert!(is_new_folder_command(Some("newfolder"), None));
        assert!(is_new_folder_command(None, Some(("新建文件夹(&N)", false))));
        assert!(is_new_folder_command(None, Some(("New Folder", false))));
        assert!(is_new_folder_command(None, Some(("文件夹(&F)", true))));
        assert!(is_new_folder_command(None, Some(("Folder", true))));
        assert!(!is_new_folder_command(None, Some(("文本文档", true))));
        assert!(!is_new_folder_command(Some(".txt"), Some(("文本文档", true))));
        assert!(!is_new_folder_command(Some("properties"), Some(("属性(&R)", false))));
        assert!(!is_new_folder_command(None, Some(("文件夹(&F)", false))));
    }

    #[test]
    fn fallback_new_folder_creates_unique_directories_sequentially() {
        let dir = std::env::temp_dir().join(format!("fm-fallback-newfolder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let first = create_fallback_new_folder(&dir).unwrap();
        let second = create_fallback_new_folder(&dir).unwrap();
        assert!(first.is_dir());
        assert!(second.is_dir());
        assert_ne!(first, second);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn directory_background_menu_builds_on_volume_root_and_normal_directory() {
        let _apartment = Apartment::new().unwrap();
        let dir = std::env::temp_dir().join(format!("fm-bg-menu-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let located = locate(&dir).unwrap();
        let req = Request {
            version: crate::shell_menu::VERSION,
            token: 77,
            parent_pid: std::process::id(),
            owner: 0,
            mode: Mode::Audit,
            target: Target::DirectoryBackground,
            files: vec![located.clone()],
            roots: vec![located],
            extended: false,
        };
        let closed = Arc::new(AtomicBool::new(false));
        let (native, _) = NativeMenu::build_classic(req, closed).unwrap();
        let count = unsafe { GetMenuItemCount(Some(native.menu.0)) };
        assert!(count > 0, "DirectoryBackground menu must contain entries");
        // Find the "New" submenu and verify it exposes a NewFolder entry after WM_INITMENUPOPUP.
        let mut found_new_folder = false;
        for i in 0..count as u32 {
            let (item, sub) = menu_item(native.menu.0, i).unwrap();
            if item.submenu && is_new_submenu_label(&item.label) {
                unsafe {
                    SendMessageW(
                        native.window.0,
                        WM_INITMENUPOPUP,
                        Some(WPARAM(sub.0 as usize)),
                        Some(LPARAM(i as isize)),
                    );
                }
                let sc = unsafe { GetMenuItemCount(Some(sub)) };
                for j in 0..sc as u32 {
                    let (sub_item, _) = menu_item(sub, j).unwrap();
                    let verb = (sub_item.id >= ID_FIRST && sub_item.id - ID_FIRST < native.allocated)
                        .then(|| query_command_verb(&native.context, sub_item.id - ID_FIRST))
                        .flatten();
                    if is_new_folder_command(verb.as_deref(), Some((&sub_item.label, true))) {
                        found_new_folder = true;
                        break;
                    }
                }
                unsafe {
                    SendMessageW(
                        native.window.0,
                        WM_UNINITMENUPOPUP,
                        Some(WPARAM(sub.0 as usize)),
                        Some(LPARAM(0)),
                    );
                }
            }
        }
        assert!(found_new_folder, "Windows background menu should expose New -> Folder");
        drop(native);

        // Also verify building a DirectoryBackground menu on volume root C:\ succeeds.
        let root_path = PathBuf::from(r"C:\");
        if let Ok(root_located) = locate(&root_path) {
            let root_req = Request {
                version: crate::shell_menu::VERSION,
                token: 78,
                parent_pid: std::process::id(),
                owner: 0,
                mode: Mode::Audit,
                target: Target::DirectoryBackground,
                files: vec![root_located.clone()],
                roots: vec![root_located],
                extended: false,
            };
            let closed_root = Arc::new(AtomicBool::new(false));
            let (root_native, _) = NativeMenu::build_classic(root_req, closed_root).unwrap();
            assert!(unsafe { GetMenuItemCount(Some(root_native.menu.0)) } > 0);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
