use super::model::{PageKind, PanelId, TabId, TabIdentity, WindowId, WindowRole, WindowState};
use crate::*;
use std::collections::BTreeMap;

#[derive(Clone)]
pub(crate) struct Binding {
    pub window: WindowId,
    pub panel: PanelId,
    pub host: Option<WeakEntity<Host>>,
    pub embedded: Option<super::tab_panes::Embedded>,
    pub viewport_width: f32,
    pub ordinary_chrome: bool,
    _capacity: std::sync::Arc<super::policy::PanelLease>,
}
impl Binding {
    pub(super) fn embedded(panel:PanelId,embedded:super::tab_panes::Embedded,
        capacity:std::sync::Arc<super::policy::PanelLease>)->Self {
        Self {window:WindowId(0),panel,host:None,embedded:Some(embedded),viewport_width:560.,ordinary_chrome:false,_capacity:capacity}
    }
}
struct Registry {
    windows: BTreeMap<WindowId, WeakEntity<Host>>,
    // Keep the shared coordinator alive even when an initiating window closes.
    _operations: Entity<OperationHub>,
}
impl Global for Registry {}

pub(crate) struct Host {
    window_title: crate::window_title::State,
    pub topology: WindowState<Entity<Browser>>,
    theme: Entity<ThemeSnapshot>,
    operations: Entity<OperationHub>,
    root: PathBuf,
    target: PathBuf,
    display: Option<DisplayId>,
    pub closing: bool,
    ordinary_chrome: bool,
    transfer_staged: bool,
    handle: Option<WindowHandle<Host>>,
    notice: String,
    native_handle: isize,
    pub(super) accessibility: Option<super::accessibility::Accessibility>,
    pub(super) accessibility_focus: BTreeMap<u64, FocusHandle>,
}
fn configure_panel(panel: &Entity<Browser>, handle: AnyWindowHandle, hwnd: isize, cx: &mut App) {
    panel.update(cx, |s, _| {
        s.session_window = Some(handle);
        s.native_handle = hwnd;
        // A native accessibility root belongs to the host; do not register two bridges for one HWND.
        s.accessibility = None;
    });
}
pub(crate) fn open(
    path: PathBuf, root: PathBuf, target: PathBuf, theme: Entity<ThemeSnapshot>,
    operations: Entity<OperationHub>, display: Option<DisplayId>, cx: &mut App,
) -> Result<WindowHandle<Host>, String> {
    open_inner(path, root, target, theme, operations, display, None, true, false, cx)
}
pub(crate) fn open_verified(
    file: LocatedFile, root: PathBuf, target: PathBuf, theme: Entity<ThemeSnapshot>,
    operations: Entity<OperationHub>, display: Option<DisplayId>, cx: &mut App,
) -> Result<WindowHandle<Host>, String> {
    open_inner(file.path.clone(), root, target, theme, operations, display, Some(file), true, false, cx)
}
fn open_inner(
    path: PathBuf,
    root: PathBuf,
    target: PathBuf,
    theme: Entity<ThemeSnapshot>,
    operations: Entity<OperationHub>,
    display: Option<DisplayId>,
    bound: Option<LocatedFile>,
    ordinary_chrome: bool,
    transfer_staged: bool,
    cx: &mut App,
) -> Result<WindowHandle<Host>, String> {
    #[cfg(all(test,windows))] crate::real_gpui_tab_tests::reject_unisolated_host();
    // Allocate before publishing topology. A full mailbox is an ordinary error, never a panic.
    let capacity = super::policy::PanelLease::acquire()?;
    let directories = DirectoryRuntime::new()?;
    let window_id = WindowId(next());
    let panel_id = PanelId(next());
    let handle = cx
        .open_window(
            WindowOptions {
                #[cfg(windows)]
                clip_composition_corners: true,
                display_id: display,
                kind: WindowKind::Normal,
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    display,
                    size(px(1120.), px(700.)),
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some("FilesMate".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                window_min_size: Some(size(px(640.), px(420.))),
                focus: false,
                show: false,
                ..Default::default()
            },
            move |w, cx| {
                crate::ui_scale::observe(w, cx);
                let host = cx.new(|cx| {
                    let binding = Binding {
                        window: window_id,
                        panel: panel_id,
                        host: Some(cx.entity().downgrade()),
                        embedded: None,
                        viewport_width: 1120.,
                        ordinary_chrome,
                        _capacity: capacity,
                    };
                    let browser = cx.new(|cx| {
                        Browser::new(
                            path,
                            root.clone(),
                            target.clone(),
                            theme.clone(),
                            operations.clone(),
                            display,
                            true,
                            Some(binding),
                            Some(directories),
                            bound,
                            cx,
                        )
                    });
                    cx.observe(&theme, |_, _, cx| cx.notify()).detach();
                    cx.observe(&operations, |_, _, cx| cx.notify()).detach();
                    cx.observe(&browser, |_, _, cx| cx.notify()).detach();
                    let mut state = Host {
                        window_title: Default::default(),
                        topology: WindowState::new(window_id, WindowRole::Files, panel_id, browser),
                        theme,
                        operations,
                        root,
                        target,
                        display,
                        closing: false,
                        ordinary_chrome,
                        transfer_staged,
                        handle: None,
                        notice: String::new(),
                        native_handle: 0,
                        accessibility: None,
                        accessibility_focus: BTreeMap::new(),
                    };
                    state.sync_tabs(cx);
                    state
                });
                let weak = host.downgrade();
                w.on_window_should_close(cx, move |window, cx| {
                    weak.update(cx, |s, cx| s.request_window_close(window,cx)).unwrap_or(true)
                });
                host
            },
        )
        .map_err(|e| e.to_string())?;
    let (weak, ops) = handle
        .update(cx, |s, w, cx| {
            s.handle = Some(w.window_handle().downcast::<Host>().unwrap());
            if let Ok(h) = raw_window_handle::HasWindowHandle::window_handle(w) {
                if let raw_window_handle::RawWindowHandle::Win32(h) = h.as_raw() {
                    s.native_handle = h.hwnd.get();
                }
            }
            for p in &s.topology.panels {
                configure_panel(&p.content, w.window_handle(), s.native_handle, cx);
            }
            if !s.transfer_staged { app_lifecycle::register(w.window_handle(),s.native_handle,cx); }
            s.accessibility=Some(super::accessibility::Accessibility::new(s.native_handle));
            if !s.transfer_staged {
                #[cfg(windows)]
                w.hold_initial_visibility();
                fm_platform_windows::show_without_activation(s.native_handle);
            }
            w.refresh();
            (cx.entity().downgrade(), s.operations.clone())
        })
        .map_err(|e| e.to_string())?;
    if cx.try_global::<Registry>().is_none() {
        cx.set_global(Registry {
            windows: BTreeMap::new(),
            _operations: ops,
        });
    }
    cx.global_mut::<Registry>()
        .windows
        .retain(|_, h| h.upgrade().is_some());
    cx.global_mut::<Registry>().windows.insert(window_id, weak);
    record(
        serde_json::json!({"event":"workspace_window_opened","window":window_id.0,"panel":panel_id.0}),
    );
    Ok(handle)
}
/// Only a newly-created, unpublished Home shell owns this cleanup capability.
/// Reused regular destinations never receive a TransferShell.
pub(super) struct TransferShell {
    handle: WindowHandle<Host>,
    pub panel: WeakEntity<Browser>,
    pub home: u64,
    _alive: std::rc::Rc<()>,
    committed: std::rc::Rc<std::cell::Cell<bool>>,
    handoff_started: std::rc::Rc<std::cell::Cell<bool>>,
}
impl TransferShell {
    pub fn begin_handoff(&self) {self.handoff_started.set(true);}
    pub fn reject_handoff(&self) {self.handoff_started.set(false);}
    pub fn commit(&self, cx: &mut App) {
        self.committed.set(true); // Ownership moved: cleanup must never remove it.
        let hwnd = self.handle.update(cx, |h,w,cx| {
            h.transfer_staged=false;
            app_lifecycle::register(w.window_handle(),h.native_handle,cx);
            h.native_handle
        });
        if let Ok(hwnd) = hwnd {
            let _ = AnyWindowHandle::from(self.handle).update(cx, |_, w, cx| {
                // Prepare the moved tab before Windows can present the new window.
                w.draw(cx).clear();
                fm_platform_windows::show_without_activation(hwnd);
            });
        }
    }
}

pub(super) fn close_merged_window(s: &Browser, recovery_home: u64, cx: &mut Context<Browser>) {
    let Some(binding) = s.workspace.as_ref().filter(|b| b.ordinary_chrome && b.embedded.is_none())
        else { return; };
    let Some(owner) = binding.host.clone() else { return; };
    let entity = cx.entity_id();
    cx.defer(move |cx| {
        let Some(host) = owner.upgrade() else { return; };
        let Some(handle) = host.read(cx).handle else { return; };
        let _ = handle.update(cx, |host, w, cx| {
            if host.closing || host.transfer_staged || host.topology.panels.len() != 1 { return; }
            let panel = &host.topology.panels[0].content;
            if panel.entity_id() != entity { return; }
            let s = panel.read(cx);
            let pristine = s.tabs.len() == 1 && s.tabs[0].session.id == recovery_home
                && s.tabs[0].kind == TabKind::Home && s.tabs[0].panes.model.peers.is_empty();
            if pristine && host.can_close(cx) { w.remove_window(); }
        });
    });
}

pub(super) fn open_transfer(root:PathBuf,target:PathBuf,theme:Entity<ThemeSnapshot>,
    operations:Entity<OperationHub>,display:Option<DisplayId>,drop_point:Option<crate::tab_detach::ScreenPoint>,
    cx:&mut App)->Result<TransferShell,String> {
    let handle=open_inner(PathBuf::new(),root,target,theme,operations,display,None,true,true,cx)?;
    let (panel,home)=handle.update(cx,|h,w,cx| {
        #[cfg(windows)]
        if let Some(point) = drop_point {
            if let Err(error) = crate::tab_drag_overlay::place_window(h.native_handle, point) {
                w.remove_window();
                return Err(error.to_string());
            }
        }
        let panel=h.topology.panels[0].content.clone();
        let home=panel.read(cx).tabs[0].session.id;
        Ok((panel,home))
    }).map_err(|e|e.to_string())??;
    let alive=std::rc::Rc::new(());
    let weak=std::rc::Rc::downgrade(&alive);
    let committed=std::rc::Rc::new(std::cell::Cell::new(false));
    let done=committed.clone();
    let handoff_started=std::rc::Rc::new(std::cell::Cell::new(false));
    let may_own=handoff_started.clone();
    cx.spawn(async move |cx| loop {
        Timer::after(Duration::from_millis(100)).await;
        if done.get() {break;}
        if weak.upgrade().is_some() {continue;}
        let _=handle.update(cx,|h,w,cx| {
            // Never close a shell that another route exposed or changed.
            let pristine=h.topology.panels.len()==1 && {
                    let s=h.topology.panels[0].content.read(cx);
                    s.tabs.len()==1 && s.tabs[0].session.id==home
                        && s.tabs[0].kind==TabKind::Home && s.tabs[0].back.is_empty()
                        && s.tabs[0].forward.is_empty() && s.tabs[0].panes.model.peers.is_empty()
                        && super::transfer::locally_idle(s)
                };
            if disposable_transfer_shell(h.transfer_staged,may_own.get(),w.is_window_active(),pristine) {w.remove_window();}
            else if h.transfer_staged {
                h.transfer_staged=false;
                app_lifecycle::register(w.window_handle(),h.native_handle,cx);
                fm_platform_windows::show_without_activation(h.native_handle);
            }
        });
        break;
    }).detach();
    Ok(TransferShell{handle,panel:panel.downgrade(),home,_alive:alive,committed,handoff_started})
}
pub(crate) fn open_from_browser(s: &mut Browser, dual: bool, cx: &mut Context<Browser>) {
    if dual { request_split(s,cx); return; }
    let path = s.tabs[s.active].session.directory.clone();
    match open(
        path,
        s.root.clone(),
        s.target.clone(),
        s.theme.clone(),
        s.operations.clone(),
        s.display,
        cx,
    ) {
        Ok(_) => {}
        Err(e) => s.operation_error(e, cx),
    }
}
pub(crate) fn request_split(s: &mut Browser, cx: &mut Context<Browser>) {
    super::tab_panes::cycle_layout(s,cx);
}
pub(crate) fn request_single(s: &mut Browser, cx: &mut Context<Browser>) {
    super::tab_panes::request_layout(s, super::pane_geometry::Layout::Single, cx);
}
pub(crate) fn regular_destination(source: &Browser, cx: &mut App) -> Option<Entity<Browser>> {
    if let Some(peer)=super::tab_panes::destination(source,cx) {return Some(peer);}
    let binding = source.workspace.as_ref();
    let registry = cx.try_global::<Registry>()?;
    let hosts: Vec<_> = registry
        .windows
        .values()
        .filter_map(WeakEntity::upgrade)
        .collect();
    for host in &hosts {
        let h = host.read(cx);
        if h.closing || h.transfer_staged {
            continue;
        }
        if binding.is_some_and(|b| b.window == h.topology.id) {
            if let Some(peer) = h
                .topology
                .panels
                .iter()
                .find(|p| binding.is_none_or(|b| p.id != b.panel))
            {
                return Some(peer.content.clone());
            }
        }
    }
    hosts.iter().find_map(|host| {
        let h = host.read(cx);
        if h.closing || h.transfer_staged || binding.is_some_and(|b| b.window == h.topology.id) {
            return None;
        }
        h.topology
            .panel(h.topology.active)
            .map(|p| p.content.clone())
    })
}
impl Host {
    pub(crate) fn sync_tabs(&mut self, cx: &App) {
        // Tabs remain owned by Browser. Only stable identity and page type are projected into topology.
        for panel in &mut self.topology.panels {
            let s = panel.content.read(cx);
            panel.tabs = s
                .tabs
                .iter()
                .map(|t| TabIdentity {
                    id: TabId(t.session.id),
                    kind: match t.kind {
                        TabKind::Home => PageKind::Home,
                        TabKind::Directory => PageKind::Directory,
                        TabKind::Search => PageKind::Search,
                        TabKind::Settings => PageKind::Settings,
                        TabKind::Recycle => PageKind::Recycle,
                        TabKind::Space => PageKind::Space,
                    },
                })
                .collect();
            panel.active = s.tabs.get(s.active).map(|t| TabId(t.session.id));
        }
    }
    pub(crate) fn split(&mut self, cx: &mut Context<Self>) {
        if self.closing { return; }
        if let Some(panel)=self.topology.panel(self.topology.active) {
            panel.content.update(cx,|s,cx|request_split(s,cx));
        }
    }
    pub(crate) fn request_window_close(&mut self, _window:&mut Window, cx:&mut Context<Self>)->bool {
        if app_lifecycle::compact_owns_window_close(cx){return false;}
        self.can_close(cx)
    }
    pub(crate) fn cancel_for_app_exit(&mut self,cx:&mut Context<Self>) {
        for panel in &self.topology.panels {panel.content.update(cx,|s,cx|s.cancel_for_app_exit(cx));}
    }
    pub(crate) fn prepare_app_exit(&mut self,cx:&mut Context<Self>)->bool {
        // Hosted windows intentionally have no keyed session-memory persistence yet.
        // Browser::memory_tick skips hosted panels, so awaiting its standalone close
        // handshake here would never finish. Use the existing shared-operation and
        // local-capture close gates; committed preferences flush once at app finish.
        self.can_close(cx)
    }
    pub(super) fn can_close(&mut self, cx: &mut Context<Self>) -> bool {
        self.closing = true;
        let idle = self
            .topology
            .panels
            .iter()
            .all(|p| super::transfer::locally_idle(p.content.read(cx)) && super::tab_panes::idle(p.content.read(cx),cx));
        let hub = self.operations.read(cx);
        let hosts = cx
            .windows()
            .into_iter()
            .filter(|h| h.downcast::<Host>().is_some() || h.downcast::<Browser>().is_some())
            .count();
        if let Err(e) = super::policy::close_window(hosts, hub.busy || hub.system_pending > 0, idle)
        {
            self.closing = false;
            self.notice = e.into();
            cx.notify();
            return false;
        }
        // Captured FileRequests belong to the shared hub and survive a non-final window closing.
        true
    }
    pub(super) fn collapse(&mut self, cx: &mut Context<Self>) {
        self.sync_tabs(cx);
        if self.topology.panels.len() < 2 {
            if let Some(panel)=self.topology.panel(self.topology.active) {
                panel.content.update(cx,|s,cx|request_single(s,cx));
            }
            return;
        }
        let id = self.topology.active;
        let Some(source) = self.topology.panel(id).map(|p| p.content.clone()) else {
            return;
        };
        let destination = self
            .topology
            .panels
            .iter()
            .find(|p| p.id != id)
            .unwrap()
            .content
            .clone();
        match super::transfer::merge_panel(&source, &destination, cx) {
            Ok(()) => {
                self.sync_tabs(cx);
                if let Err(e) = self.topology.remove_empty_panel(id) {
                    self.notice = e.into();
                }
                self.notice = "Panel tabs were moved to the remaining panel".into();
            }
            Err(e) => self.notice = e,
        }
        cx.notify();
    }
    pub(super) fn move_active(&mut self, cx: &mut Context<Self>) {
        let source = self
            .topology
            .panel(self.topology.active)
            .unwrap()
            .content
            .clone();
        let peer = self
            .topology
            .panels
            .iter()
            .find(|p| p.id != self.topology.active)
            .map(|p| p.content.clone());
        if let Some(peer) = peer {
            source.update(cx, |s, cx| {
                super::transfer::request_to(s, peer.downgrade(), cx)
            });
        } else {
            cx.defer(move |cx| {
                source.update(cx, |s, cx| super::transfer::transfer_to_file_window(s, cx))
            });
        }
    }
    pub(super) fn new_window(&mut self, cx: &mut Context<Self>) {
        let source = self
            .topology
            .panel(self.topology.active)
            .unwrap()
            .content
            .clone();
        source.update(cx, |s, cx| open_from_browser(s, false, cx));
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        lifecycle::forget(self.native_handle);
    }
}
impl Render for Host {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.queue_accessibility(w,cx);
        self.sync_tabs(cx);
        for panel in &self.topology.panels {
            if panel.content.read(cx).focus.contains_focused(w, cx) {
                self.topology.active = panel.id;
            }
        }
        // The native window follows this Host's active top-level page, not a hidden peer.
        let title = self.topology.panel(self.topology.active)
            .map(|panel| panel.content.read(cx).page_window_title(cx))
            .unwrap_or_else(|| "FilesMate".into());
        self.window_title.sync(title, w);
        let hub = self.operations.read(cx);
        lifecycle::workspace_update(
            self.native_handle,
            self.topology.id.0,
            self.topology.panels.iter().map(|p| p.id.0).collect(),
            hub.busy || hub.system_pending > 0,
            self.topology
                .panels
                .iter()
                .any(|p| !(super::transfer::locally_idle(p.content.read(cx)) && super::tab_panes::idle(p.content.read(cx),cx))),
        );
        let theme = self.theme.read(cx).clone();
        let width = f32::from(w.viewport_size().width) / self.topology.panels.len() as f32;
        for panel in &self.topology.panels {
            panel.content.update(cx, |s, _| {
                if let Some(binding) = &mut s.workspace {
                    binding.viewport_width = width;
                }
            });
        }
        let frame=semantic::frame(0,theme.clone());
        let title = div()
            .h(px(ui_style::Metrics::new(&theme).title_height))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .bg(ui_style::surface(&theme, theme.raised))
            .window_control_area(WindowControlArea::Drag)
            .child(ui_icons::brand(20.))
            .child("FilesMate")
            .child(self.accessible_control(69001,fm_settings::localization::tr("新窗口"),false,&frame,cx))
            .child(self.accessible_control(69002,fm_settings::localization::tr("双栏"),false,&frame,cx))
            .child(self.accessible_control(69003,fm_settings::localization::tr("合并当前栏"),false,&frame,cx))
            .child(self.accessible_control(69004,fm_settings::localization::tr("移动当前标签"),false,&frame,cx))
            .child(div().flex_1())
            .child(self.accessible_control(69005,"−",true,&frame,cx))
            .child(self.accessible_control(69006,"□",true,&frame,cx))
            .child(self.accessible_control(69007,"×",true,&frame,cx));
        let panels = div()
            .flex()
            .flex_1()
            .min_h_0()
            .children(self.topology.panels.iter().map(|panel| {
                let id = panel.id;
                let focus = panel.content.read(cx).focus.clone();
                div()
                    .id(("workspace-panel", id.0))
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .when(!self.ordinary_chrome, |d| d.border_1())
                    .border_color(rgb(if self.topology.active == id {
                        theme.accent
                    } else {
                        theme.border
                    }))
                    // Set only the outer fallback during Capture. Nested pane,
                    // row and input handlers must own the final focus. Doing
                    // this in Bubble steals embedded-peer focus back to the
                    // primary Browser and makes its next render activate pane 0.
                    .capture_any_mouse_down(
                        cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                            if e.button != MouseButton::Left { return; }
                            let _ = s.topology.focus(id);
                            if !focus.contains_focused(w, cx) {
                                w.focus(&focus);
                            }
                            cx.notify();
                        }),
                    )
                    .child(panel.content.clone())
            }));
        let publish_frame=frame.clone();
        let host=cx.weak_entity();
        let (material, window_opacity, hardware_rendering) = cx
            .try_global::<crate::shared_preferences::Shared>()
            .map(|shared| {
                let p = &shared.0.read(cx).prefs;
                (p.window_material(), p.background_opacity, p.runtime.hardware_rendering)
            })
            .unwrap_or_else(|| (Default::default(), 100, true));
        crate::window_material::sync_window_backdrop(
            w,
            cx,
            &material,
            window_opacity,
            &theme,
            hardware_rendering,
            true,
        );
        let backdrop_layers =
            crate::window_material::render_backdrop_layers(&material, window_opacity, &theme, cx);
        let host_bg: Hsla = if backdrop_layers.is_some()
            || window_opacity < 100
            || material.style != fm_settings::runtime_preferences::WindowMaterialStyle::Solid
        {
            gpui::transparent_black()
        } else {
            ui_style::surface(&theme, theme.canvas)
        };
        let root=div().relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(host_bg)
            .text_color(rgb(theme.text))
            .font_family(theme.font.clone())
            .text_size(px(theme.font_size))
            .children(backdrop_layers)
            .when(!self.ordinary_chrome, |d| d.child(title))
            .child(panels)
            .when(!self.notice.is_empty(), |d| {
                d.child(div().px_2().child(self.notice.clone()))
            })
            .on_key_down(cx.listener(|s,e,w,cx| {if s.accessibility_focus.values().any(|h|h.is_focused(w)){chrome_ui::route_tab(e,w,cx);}}))
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, _, cx| {
                let forward = match e.keystroke.key.as_str() {
                    "back" => false,
                    "forward" => true,
                    _ => return,
                };
                if !e.is_held
                    && let Some(panel) = s.topology.panel(s.topology.active)
                {
                    let browser = panel.content.clone();
                    browser.update(cx, |host, cx| host.navigate_with_browser_button(forward, cx));
                }
                cx.stop_propagation();
            }))
            .child(canvas(|_,_,_|{},move|_,_,w,cx|{
                let nav_host = host.clone();
                w.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let MouseButton::Navigate(direction) = event.button else {
                        return;
                    };
                    let _ = nav_host.update(cx, |s, cx| {
                        if let Some(panel) = s.topology.panel(s.topology.active) {
                            let browser = panel.content.clone();
                            browser.update(cx, |host, cx| {
                                host.navigate_with_browser_button(
                                    direction == NavigationDirection::Forward,
                                    cx,
                                );
                            });
                        }
                    });
                    cx.stop_propagation();
                });
                let host=host.clone();let frame=publish_frame.clone();w.defer(cx,move|_,cx|{let events=host.update(cx,|host,cx|host.publish_accessibility(&frame,cx)).ok().flatten();if let Some(raise)=events{raise();}});
            }).absolute().size_full());
        semantic::element(root,1,1,fm_platform_windows::accessibility::Role::Window,fm_settings::localization::tr("FilesMate 工作区"),None,None,&frame).root(None)
    }
}

// Pure policy seam only; the GPUI/actor lifecycle still needs integration tests.
fn disposable_transfer_shell(staged:bool,handoff_started:bool,active:bool,pristine:bool)->bool {
    staged && !handoff_started && !active && pristine
}
#[cfg(test)]
mod transfer_shell_tests {
    use super::disposable_transfer_shell;
    #[test]
    fn only_unpublished_untouched_pre_handoff_shell_can_be_disposed() {
        for bits in 0..16 {
            assert_eq!(disposable_transfer_shell(bits&1!=0,bits&2!=0,bits&4!=0,bits&8!=0),bits==9);
        }
    }
    #[test]
    fn unknown_or_committed_handoff_never_disposes_even_a_home_shell() {
        assert!(!disposable_transfer_shell(true,true,false,true));
        assert!(!disposable_transfer_shell(false,true,false,true));
    }
}

impl Host {
    pub(crate) fn accepts_external_directory(&self)->bool {!self.closing && !self.transfer_staged && !app_lifecycle::exiting()}
    /// IPC fallback is bound to this registered Host's explicit active top-level panel.
    pub(crate) fn open_external_target_active(&mut self,target:workspace_policy::ExternalTarget,cx:&mut Context<Self>)->fm_settings::single_instance::activation_reply::Reply {
        use fm_settings::single_instance::activation_reply::Reply;
        if !self.accepts_external_directory(){return Reply::WindowUnavailable;}
        let Some(panel)=self.topology.panel(self.topology.active) else{return Reply::WindowUnavailable;};
        let browser=panel.content.clone();
        if !super::transfer::locally_idle(browser.read(cx)) || !super::tab_panes::idle(browser.read(cx),cx){return Reply::TabActivation;}
        browser.update(cx,|s,cx|s.open_external_target(target,cx))
    }
    pub(crate) fn open_external_directory_active(&mut self,file:LocatedFile,cx:&mut Context<Self>)->fm_settings::single_instance::activation_reply::Reply {
        use fm_settings::single_instance::activation_reply::Reply;
        if !self.accepts_external_directory(){return Reply::WindowUnavailable;}
        let Some(panel)=self.topology.panel(self.topology.active) else{return Reply::WindowUnavailable;};
        let browser=panel.content.clone();
        if !super::transfer::locally_idle(browser.read(cx)) || !super::tab_panes::idle(browser.read(cx),cx){return Reply::TabActivation;}
        browser.update(cx,|s,cx|s.open_external_directory_reason(file,cx))
    }
}
