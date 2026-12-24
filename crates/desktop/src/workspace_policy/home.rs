//! Home is a normal host page using shared theme/semantic controls and existing navigation.
//! No second collection store, file writer, drive watcher or directory actor.
#[path = "home_capacity.rs"]
mod capacity;
#[path = "home_sections.rs"]
mod sections;
#[path = "home_interactions.rs"]
mod interactions;
#[path = "home_recent.rs"]
mod recent;
#[path = "home_receipts.rs"]
pub(crate) mod receipts;
#[path = "home_network.rs"]
pub(crate) mod network;
use crate::*;
use std::path::Path;
use fm_platform_windows::shell_commands::features::home as locations;
use fm_settings::{single_instance::activation_reply::Reply, workspace_policy::OpenTarget};
use fm_settings::workspace_policy::home::Component;

pub(crate) fn home_components() -> impl Iterator<Item = (usize, Component)> {
    Component::ALL.into_iter().enumerate()
}

const HOME_NODE: u64 = 62000;
const REFRESH_NODE: u64 = 62001;
const MAP_NETWORK_NODE: u64 = 62002;
const DRIVE_NODE: u64 = 62010;

#[derive(Default)]
pub(crate) struct State {
    capacities: capacity::Snapshot,
    generation: u64,
    load: Option<Task<()>>,
    network_load: Option<Task<()>>,
    reconnect_timer: Option<Task<()>>,
    reconnect_attempts: usize,
    last_reconnect: Option<Instant>,
    ejecting: bool,
    open: Option<HomeOpen>,
    message: String,
    customize_pending: bool,
    recent_view: sections::layout::RecentView,
    recent_scroll: recent::State,
}

#[derive(Clone, Copy)]
enum HomeTarget {
    Drive(Option<OpenTarget>),
    FrequentFolder,
}

struct HomeOpen {
    path: PathBuf,
    owner: u64,
    request: u64,
    target: HomeTarget,
    _read: Task<()>,
    _deadline: Task<()>,
}

pub(crate) fn route(host: &mut Browser, cx: &mut Context<Browser>) -> Result<(), String> {
    if let Some(index) = host.tabs.iter().position(|tab| tab.kind == TabKind::Home) {
        host.active = index;
    } else {
        if host.tabs.len() >= fm_settings::TAB_LIMIT {
            return Err(fm_settings::localization::tr("标签已达上限，请先关闭一个标签。").into());
        }
        host.active=host.add_tab_content(PathBuf::new(),TabKind::Home,cx)?;
    }
    host.refresh_home(cx);
    Ok(())
}

impl Browser {
    pub(crate) fn open_home_page(&mut self, cx: &mut Context<Self>) {
        self.open_home_page_reason(cx);
    }

    pub(super) fn open_home_page_reason(&mut self, cx: &mut Context<Self>) -> Reply {
        if self.tabs.is_empty() {
            return if route(self, cx).is_ok() { Reply::Accepted } else { Reply::TabLimit };
        }
        let session = self.tabs[self.active].session.id;
        self.operations.update(cx, |h, _| h.navigation_intents.navigated(session));
        if self.tabs[self.active].kind == TabKind::Home {
            self.refresh_home(cx);
            return Reply::Accepted;
        }
        let source = self.active;
        let split = self.tabs[source].panes.model.geometry.layout != workspace_host::pane_geometry::Layout::Single;
        if split {
            return self.open_home_with_panes(source, cx);
        }
        let previous = self.active;
        self.stash_search_draft(cx);
        match route(self, cx) {
            Ok(()) => {
                let owner = self.tabs[self.active].session.id;
                self.active = previous;
                if self.activate_page_host(owner, cx) { Reply::Accepted } else { Reply::TabActivation }
            }
            Err(error) => {
                self.operation_error(error, cx);
                Reply::TabLimit
            }
        }
    }

    fn open_home_with_panes(&mut self, source: usize, cx: &mut Context<Self>) -> Reply {
        self.stash_search_draft(cx);
        let source_session = self.tabs[source].session.id;
        let target = self.tabs.iter().enumerate().find_map(|(index, tab)| {
            (index != source && tab.kind == TabKind::Home
                && workspace_host::can_move_layout_to_page(self, source, index))
                .then_some(index)
        });
        let target = match target {
            Some(index) => index,
            None => {
                if self.tabs.len() >= fm_settings::TAB_LIMIT {
                    self.operation_error(fm_settings::localization::tr(
                        "标签已达上限，请先关闭一个标签。").into(), cx);
                    return Reply::TabLimit;
                }
                match self.add_tab_content(PathBuf::new(),TabKind::Home,cx){Ok(i)=>i,Err(e)=>{self.operation_error(e,cx);return Reply::TabLimit;}}
            }
        };
        if !workspace_host::move_layout_to_page(self, source, target, cx) {
            self.operation_error(fm_settings::localization::tr("无法保留当前分栏布局，暂时无法打开主页。").into(), cx);
            return Reply::TabActivation;
        }
        self.tabs[target].home_pane_return_session = Some(source_session);
        let owner = self.tabs[target].session.id;
        if self.activate_page_host(owner, cx) {
            // Make the new primary pane own focus after the old visible peer group is rehosted.
            self.restore_list_focus = true;
            self.refresh_home(cx);
            Reply::Accepted
        } else {
            Reply::TabActivation
        }
    }
    pub(crate) fn refresh_initialized_drives(&mut self, cx: &mut Context<Self>) {
        if self.workspace_policy.home.generation != 0 { self.refresh_home(cx); }
    }

    pub(crate) fn refresh_home(&mut self, cx: &mut Context<Self>) {
        let home = &mut self.workspace_policy.home;
        match locations::logical_drives() {
            Ok(paths) => {
                // Drive letters come from a bitmask. Publish them before touching media.
                home.reconnect_timer = None;
                home.reconnect_attempts = 0;
                home.generation += 1;
                home.capacities.begin(home.generation, paths);
                home.message.clear();
                self.probe_home_capacity(cx);
                self.probe_home_network_names(cx);
            }
            Err(error) => {
                if home.generation == 0 { home.generation = 1; }
                home.message = fm_settings::localization::format("读取驱动器失败：{error}", &[("error", error)]);
            }
        }
        cx.notify();
    }

    fn probe_home_network_names(&mut self, cx: &mut Context<Self>) {
        let home = &mut self.workspace_policy.home;
        if home.network_load.is_some() {
            return;
        }
        let generation = home.generation;
        let probe = cx.background_executor().spawn(async { locations::network_drives() });
        home.network_load = Some(cx.spawn(async move |host, cx| {
            let mappings = probe.await;
            let _ = host.update(cx, |host, cx| {
                let home = &mut host.workspace_policy.home;
                home.network_load = None;
                if home.generation != generation {
                    host.probe_home_network_names(cx);
                } else if let Ok(mappings) = mappings {
                    home.capacities.apply_network_names(generation, mappings);
                    host.schedule_drive_reconnect(cx);
                    cx.notify();
                }
            });
        }));
    }

    fn probe_home_capacity(&mut self, cx: &mut Context<Self>) {
        let home = &mut self.workspace_policy.home;
        if home.load.is_some() { return; }
        let generation = home.generation;
        let paths = home.capacities.drives.iter().map(|drive| drive.path.clone()).collect();
        self.probe_drive_paths(generation, paths, cx);
    }
    fn schedule_drive_reconnect(&mut self, cx: &mut Context<Self>) {
        let home = &mut self.workspace_policy.home;
        // Bounded backoff, no permanent network polling. Focus, a successful
        // directory read and explicit refresh remain independent retry signals.
        let Some(&seconds) = [8u64, 25, 60].get(home.reconnect_attempts) else { return; };
        if home.load.is_some() || home.reconnect_timer.is_some()
            || home.capacities.reconnect_paths(None).is_empty() { return; }
        let generation = home.generation;
        home.reconnect_timer = Some(cx.spawn(async move |host, cx| {
            gpui::Timer::after(Duration::from_secs(seconds)).await;
            let _ = host.update(cx, |host, cx| {
                let home = &mut host.workspace_policy.home;
                if home.generation != generation { return; }
                home.reconnect_timer = None;
                home.reconnect_attempts += 1;
                host.retry_disconnected_drives(false, cx);
            });
        }));
    }
    pub(crate) fn retry_disconnected_drives(&mut self, current_dir: bool, cx: &mut Context<Self>) {
        let path = if current_dir { Some(self.tabs[self.active].session.directory.as_path()) } else { None };
        let home = &mut self.workspace_policy.home;
        if home.load.is_some() || !current_dir && home.last_reconnect.is_some_and(|at| at.elapsed() < Duration::from_secs(3)) { return; }
        let paths = home.capacities.reconnect_paths(path);
        if paths.is_empty() { return; }
        home.last_reconnect = Some(Instant::now());
        home.reconnect_timer = None;
        let generation = home.generation;
        self.probe_drive_paths(generation, paths, cx);
        self.probe_home_network_names(cx);
    }
    fn probe_drive_paths(&mut self, generation: u64, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let home = &mut self.workspace_policy.home;
        let revisions: std::collections::HashMap<_, _> = paths.iter().filter_map(|path|
            home.capacities.revision(path).map(|rev| (path.clone(), rev))).collect();
        let (sender, receiver) = async_channel::bounded(26);
        let probe = cx.background_executor().spawn(async move {
            locations::capacity::scan(paths, |path, result| {
                let eject = locations::eject::detect_available(&path);
                sender.try_send((path, result, eject)).is_ok()
            });
        });
        home.load = Some(cx.spawn(async move |host, cx| {
            while let Ok((path, result, eject)) = receiver.recv().await {
                if host.update(cx, |host, cx| {
                    let home = &mut host.workspace_policy.home;
                    if home.generation == generation && let Some(&revision) = revisions.get(&path) {
                        home.capacities.apply_probe(generation, &path, revision, result);
                        if let Some(drive) = home.capacities.drives.iter_mut().find(|drive| drive.path == path) {
                            drive.eject = eject;
                        }
                        cx.notify();
                    }
                }).is_err() { return; }
            }
            probe.await;
            let _ = host.update(cx, |host, cx| {
                let home = &mut host.workspace_policy.home;
                home.load = None;
                if home.generation == generation {
                    home.capacities.finish(generation);
                    host.schedule_drive_reconnect(cx);
                } else {
                    host.probe_home_capacity(cx);
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn drive_eject_target(&self, path: &std::path::Path) -> Option<locations::eject::Target> {
        let home = &self.workspace_policy.home;
        home.capacities.drives.iter().find(|drive| drive.path == path)?.eject.clone()
    }

    pub(crate) fn eject_drive(&mut self, path: PathBuf, target: locations::eject::Target, cx: &mut Context<Self>) {
        use locations::eject::Failure;
        if self.workspace_policy.home.ejecting { return; }
        self.workspace_policy.home.ejecting = true;
        let status = fm_settings::localization::tr("drive.eject.working").to_string();
        self.operations.update(cx, |hub, cx| { hub.message = status; cx.notify(); });
        let task = cx.background_executor().spawn(async move {
            locations::eject::request(&path, &target, fm_application::lertaro_query::release_native_readers_on)
        });
        cx.spawn(async move |host, cx| {
            let result = task.await;
            let _ = host.update(cx, |host, cx| {
                host.workspace_policy.home.ejecting = false;
                let message = match result {
                    Ok(()) => {
                        host.refresh_home(cx);
                        fm_settings::localization::tr("drive.eject.done").to_string()
                    }
                    Err(Failure::Changed) => {
                        host.refresh_home(cx);
                        fm_settings::localization::tr("drive.eject.changed").to_string()
                    }
                    Err(Failure::OwnedBusy(reason)) => {
                        record(serde_json::json!({"event":"drive_eject_local_busy","reason":reason}));
                        fm_settings::localization::tr("drive.eject.owned_busy").to_string()
                    }
                    Err(Failure::Busy(detail)) => {
                        record(serde_json::json!({"event":"drive_eject_windows_busy","detail":detail}));
                        fm_settings::localization::tr("drive.eject.busy").to_string()
                    }
                    Err(Failure::Refused { code, detail }) => fm_settings::localization::format(
                        "drive.eject.refused", &[("code", code.to_string()), ("detail", detail)]),
                };
                host.workspace_policy.home.message = message.clone();
                host.operations.update(cx, |hub, cx| { hub.message = message; cx.notify(); });
                cx.notify();
            });
        }).detach();
    }
    fn home_owner_current(&self, owner: u64) -> bool {
        self.tabs
            .get(self.active)
            .is_some_and(|tab| tab.kind == TabKind::Home && tab.session.id == owner)
    }

    fn home_current(&self, owner: u64, generation: u64) -> bool {
        self.home_owner_current(owner) && self.workspace_policy.home.generation == generation
    }
    fn drive_display(&self, drive: &capacity::Drive, cx: &App) -> (String, (u64, u64)) {
        let home = &self.workspace_policy.home;
        if drive.mapped && home.open.as_ref().is_some_and(|open| {
            open.path == drive.path && self.operations.read(cx).navigation_intents.current(open.owner, open.request)
        }) {
            return (fm_settings::localization::tr("正在连接").into(), (0, 0));
        }
        (drive.reading.compact_label(), drive.reading.bar())
    }

    fn set_drive_link(&mut self, path: &Path, result: Result<(), Option<i32>>, cx: &mut Context<Self>) -> bool {
        let home = &mut self.workspace_policy.home;
        let Some(link) = home.capacities.opened(path, result) else { return false };
        record(serde_json::json!({"event":"mapped_drive_open","drive":crate::chrome_ui::drive_identity::root_letter(path),
            "state":format!("{link:?}"), "code":result.err().flatten()}));
        home.reconnect_timer = None;
        home.reconnect_attempts = 0;
        self.schedule_drive_reconnect(cx);
        cx.notify();
        true
    }

    // Metadata may be cached by the redirector even when enumeration of the root fails.
    pub(crate) fn drive_directory_failed(&mut self, path: &Path, reason: &str, cx: &mut Context<Self>) {
        if let Some(code) = crate::directory_read_status::native_code(reason) {
            self.set_drive_link(path, Err(Some(code)), cx);
        }
    }

    fn request_home_open(
        &mut self,
        owner: u64,
        path: PathBuf,
        target: HomeTarget,
        cx: &mut Context<Self>,
    ) {
        let home = &self.workspace_policy.home;
        let timeout = match target {
            HomeTarget::Drive(_) => {
                let Some(drive) = home.capacities.drives.iter().find(|drive| drive.path == path) else { return };
                if drive.mapped { 3 } else { 8 }
            }
            HomeTarget::FrequentFolder => 8,
        };
        if self.session_closing.is_some() || self.tabs[self.active].session.id != owner
            || (!matches!(target, HomeTarget::Drive(Some(_))) && !self.home_owner_current(owner))
            || home.open.as_ref().is_some_and(|open| {
                open.path == path && self.operations.read(cx).navigation_intents.current(owner, open.request)
            })
        {
            return;
        }
        let request = next();
        self.operations.update(cx, |hub, _| hub.navigation_intents.begin(owner, request));
        self.workspace_policy.home.message = fm_settings::localization::format("正在打开 {}", &[("0", format!("{}", path.display()))]);
        let read_path = path.clone();
        let probe = cx
            .background_executor()
            .spawn(async move {
                // Retain the Win32 error code until the drive state has been updated.
                let entry = fm_platform_windows::inspect(&read_path)?;
                if !entry.is_dir { return Err(std::io::Error::from(std::io::ErrorKind::NotADirectory)); }
                Ok(entry.file)
            });
        let read = cx.spawn(async move |host, cx| {
            let result = probe.await;
            let _ = host.update(cx, |host, cx| {
                host.finish_home_open(owner, request, result.map_err(|error| (error.raw_os_error(), error.to_string())), cx);
            });
        });
        let timer = cx.background_executor().timer(Duration::from_secs(timeout));
        let deadline = cx.spawn(async move |host, cx| {
            timer.await;
            let _ = host.update(cx, |host, cx| {
                let error = fm_settings::localization::tr(match target {
                    HomeTarget::Drive(_) => "home.drive_read_timeout",
                    HomeTarget::FrequentFolder => "目标响应超时，请重试",
                });
                host.finish_home_open(owner, request, Err((Some(1460), error.to_owned())), cx);
            });
        });
        self.workspace_policy.home.open = Some(HomeOpen { path, owner, request, target, _read: read, _deadline: deadline });
        cx.notify();
    }

    fn finish_home_open(&mut self, owner: u64, request: u64, result: Result<LocatedFile, (Option<i32>, String)>, cx: &mut Context<Self>) {
        let home = &mut self.workspace_policy.home;
        let Some(open) = home.open.as_ref().filter(|open| open.request == request) else { return; };
        let available = matches!(open.target, HomeTarget::FrequentFolder)
            || home.capacities.drives.iter().any(|drive| drive.path == open.path);
        let path = open.path.clone();
        let target = open.target;
        home.open = None;
        home.message.clear();
        let current = self.operations.update(cx, |hub, _| {
            let current = hub.navigation_intents.current(owner, request);
            hub.navigation_intents.submitted(owner, request);
            current
        });
        if current && self.tabs.get(self.active).is_some_and(|tab| tab.session.id == owner)
            && available && self.session_closing.is_none() {
            match (target, result) {
                (HomeTarget::FrequentFolder, Ok(file)) => self.route_verified_directory(self.active, file, None, cx),
                (HomeTarget::FrequentFolder, Err((code, _))) => {
                    self.workspace_policy.home.message = fm_settings::localization::tr(if code == Some(1460) {
                        "目标响应超时，请重试"
                    } else { "home.frequent.unavailable" }).into();
                }
                (HomeTarget::Drive(target), Ok(file)) => {
                    self.set_drive_link(&path, Ok(()), cx);
                    self.route_verified_directory(self.active, file, target, cx);
                }
                (HomeTarget::Drive(_), Err((code, error))) => {
                    // A mapped drive owns its live, localized status in both views. A
                    // persistent operation error would outlive the next successful open.
                    if !self.set_drive_link(&path, Err(code), cx) && !matches!(code, Some(995 | 1223)) {
                        let message = fm_settings::localization::format("无法打开驱动器：{error}", &[("error", error)]);
                        if self.home_owner_current(owner) {
                            self.workspace_policy.home.message = message;
                        } else {
                            self.operation_error(message, cx);
                        }
                    }
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn cancel_home_open(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = self.workspace_policy.home.open.take() {
            self.workspace_policy.home.message.clear();
            self.operations.update(cx, |hub, _| hub.navigation_intents.submitted(open.owner, open.request));
        }
    }
    fn home_control(
        &self,
        node: u64,
        compact: bool,
        label: String,
        glyph: ui_catalog::Glyph,
        run: semantic::Command,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme.read(cx).clone();
        let focus = self.semantic_focus(node, cx);
        let keyboard_focus = focus.clone();
        let mouse = run.clone();
        let keyboard = run.clone();
        let row = if node == REFRESH_NODE {
            crate::chrome_ui::action(("home-control", node), label.clone(), glyph.into(),
                true, true, false, &theme).track_focus(&focus)
        } else {
            ui_style::choice_card(
            &theme,
            ui_style::ChoiceCardState {
                selected: false,
                enabled: true,
            },
        )
        .id(("home-control", node))
        .track_focus(&focus)
        .min_w_0()
        .min_h(px(ui_style::Metrics::new(&theme).control_height))
        .p(px(theme.gap))
        .cursor_pointer()
        .child(ui_style::sidebar_content(
            ui_style::glyph(
                glyph,
                ui_style::Metrics::new(&theme).details_icon_size,
                theme.muted,
            ),
            (!compact).then(||label.clone()),
            &theme,
        ))
        }
        .on_click(cx.listener(move |host, event: &ClickEvent, _, cx| {
            if !event.is_keyboard() {
                mouse(host, cx);
            }
            cx.stop_propagation();
        }))
        .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
            if keyboard_focus.is_focused(window)
                && !event.is_held
                && matches!(event.keystroke.key.as_str(), "enter" | "space")
            {
                keyboard(host, cx);
                cx.stop_propagation();
            }
        }));
        semantic::element(
            row,
            node,
            1,
            fm_platform_windows::accessibility::Role::Button,
            label,
            Some(semantic::Route::Button {
                key: "home-action",
                run,
            }),
            Some(focus),
            frame,
        )
        .into_any_element()
    }
    fn home_drive_card(
        &self,
        node: u64,
        owner: u64,
        drive: capacity::Drive,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme.read(cx).clone();
        let letter = crate::chrome_ui::drive_identity::root_letter(&drive.path);
        let label = drive.label(letter);
        let (usage, (used, total)) = self.drive_display(&drive, cx);
        let context_path = drive.path.clone();
        let context_label = label.clone();
        let run: semantic::Command = std::rc::Rc::new(move |host, cx| {
            host.request_home_open(owner, drive.path.clone(), HomeTarget::Drive(None), cx);
        });
        let focus = self.semantic_focus(node, cx);
        let keyboard_focus = focus.clone();
        let keyboard = run.clone();
        let context = run.clone();
        let fraction = crate::chrome_ui::capacity_fraction(used, total);
        let icon = if crate::ui_icons::locations::enabled(&theme) {
            crate::ui_icons::locations::drive(letter, drive.mapped, sections::TILE_ICON, theme.text)
        } else {
            crate::chrome_ui::Icon::Drive.render(&theme, sections::TILE_ICON, theme.text)
        };
        let lines = div()
            .child(div().w_full().min_w_0().flex().items_center().font_weight(FontWeight::MEDIUM)
                .child(crate::sidebar::presentation::drive_caption(label.clone().into(), letter, &usage, fraction, &theme)))
            .children(fraction.map(|used| {
                div().w_full().h(px((theme.details_font_size * 1.5).ceil())).flex().items_center()
                    .child(crate::sidebar::presentation::capacity_bar(used, &theme))
            }));
        let accessible = format!("{label}\n{usage}");
        let card = sections::tile(("home-drive", node), true, icon.into_any_element(), lines, None, &theme)
        .when(!self.approved_chrome.has_popup(), |card| {
            let hint = accessible.clone();
            let theme = theme.clone();
            card.tooltip(move |_, cx| cx.new(|_| ui_style::Hint {text: hint.clone(), theme: theme.clone()}).into())
        })
        .on_mouse_down(MouseButton::Right, cx.listener(move |host, e: &MouseDownEvent, w, cx| {
            host.sidebar_drive_context(false, &context_label, context_path.clone(), context.clone(), e.position, w, cx);
            cx.stop_propagation();
        }))
        .track_focus(&focus);
        let card = navigation::folder_navigation_button(card, run.clone(), None, cx)
        .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
            if keyboard_focus.is_focused(window)
                && !event.is_held
                && matches!(event.keystroke.key.as_str(), "enter" | "space")
            {
                keyboard(host, cx);
                cx.stop_propagation();
            }
        }));
        semantic::element(
            card,
            node,
            1,
            fm_platform_windows::accessibility::Role::Button,
            accessible,
            Some(semantic::Route::Button {
                key: "home-action",
                run,
            }),
            Some(focus),
            frame,
        )
        .into_any_element()
    }
    pub(crate) fn sidebar_drive_count(&self)->usize {self.workspace_policy.home.capacities.drives.len()}
    pub(crate) fn render_main_drives(&mut self,density:crate::chrome_ui::Density,
        frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement {
        // Share Home's bounded asynchronous cache; rendering does not query native capacity.
        if self.workspace_policy.home.generation==0 {self.refresh_home(cx);}
        let t = self.theme.read(cx).clone();
        let mut rows=Vec::new();
        let collapsed=self.sidebar_collapsed(fm_settings::sidebar::Group::Drives,cx);
        for (i,drive) in self.workspace_policy.home.capacities.drives.clone().into_iter().enumerate().filter(|_|!collapsed){
            let node=68800+i as u64;
            let letter=crate::chrome_ui::drive_identity::root_letter(&drive.path);
            let label = drive.label(letter);
            // In Explorer a pin denotes the exact folder. Highlight a drive only
            // at its root so a pinned subfolder never shows two selection bars.
            let current = &self.tabs[self.active].session.directory;
            let selected = self.tabs[self.active].kind == TabKind::Directory && letter.is_some()
                && if t.explorer {
                    crate::chrome_ui::drive_identity::root_letter(current) == letter
                } else {
                    crate::sidebar::drive_selection::directory_letter(current) == letter
                };
            let (usage, (used, total)) = self.drive_display(&drive, cx);
            let focus=self.semantic_focus(node,cx);let keyboard_focus=focus.clone();
            let owner=self.tabs[self.active].session.id;
            let context_path=drive.path.clone();
            let run:semantic::Command=std::rc::Rc::new(move|s,cx|{
                if s.tabs[s.active].session.id!=owner{return;}
                if drive.mapped {
                    let target = if s.tabs[s.active].kind == TabKind::Directory {
                        OpenTarget::CurrentTab
                    } else {
                        OpenTarget::NewTab
                    };
                    s.request_home_open(owner, drive.path.clone(), HomeTarget::Drive(Some(target)), cx);
                    return;
                }
                if s.tabs[s.active].kind==TabKind::Directory {s.navigate(drive.path.clone(),cx);}
                else if s.tabs.len()<fm_settings::TAB_LIMIT {
                    match s.add_tab(drive.path.clone(),cx){Ok(i)=>{let target=s.tabs[i].session.id;s.activate_page_host(target,cx);},Err(e)=>s.operation_error(e,cx)}
                } else {s.operation_error(fm_settings::localization::tr("标签已达上限，请先关闭一个标签。").into(),cx);}
            });
            let keyboard=run.clone();let context=run.clone();let context_label=label.clone();
            let row = crate::sidebar::presentation::drive(("sidebar-drive",node),label.clone(),usage.clone(),
                used,total,density,&t,letter,drive.mapped,selected,!self.approved_chrome.has_popup())
                .track_focus(&focus).tab_stop(true)
                .on_mouse_down(MouseButton::Right,cx.listener(move|s,e:&MouseDownEvent,w,cx|{
                    s.sidebar_drive_context(true,&context_label,context_path.clone(),context.clone(),e.position,w,cx);cx.stop_propagation();
                }));
            let row = navigation::folder_navigation_button(row, run.clone(), None, cx)
                .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{
                    if keyboard_focus.is_focused(w)&&matches!(e.keystroke.key.as_str(),"enter"|"space"){
                        if !e.is_held{keyboard(s,cx);}cx.stop_propagation();
                    }
                }));
            rows.push(semantic::element(row,node,1,fm_platform_windows::accessibility::Role::Button,format!("{label} {usage}"),
                Some(semantic::Route::Button{key:"sidebar-drive",run}),Some(focus),frame).sidebar_row_focus().into_any_element());
        }
        let label = fm_settings::localization::tr("刷新磁盘列表");
        let focus = self.semantic_focus(REFRESH_NODE, cx);
        let keyboard = focus.clone();
        let refresh = crate::chrome_ui::sidebar_heading_action("sidebar-drive-refresh", ui_catalog::Glyph::Refresh, label, &t)
            .track_focus(&focus).tab_stop(true)
            .on_click(cx.listener(|s, event: &ClickEvent, _, cx| {
                if !event.is_keyboard() { s.refresh_home(cx); }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
                if keyboard.is_focused(w) && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    if !event.is_held { s.refresh_home(cx); }
                    cx.stop_propagation();
                }
            }));
        let refresh = semantic::element(refresh, REFRESH_NODE, 1, fm_platform_windows::accessibility::Role::Button, label,
            Some(semantic::Route::Button { key: "sidebar-drive-refresh", run: std::rc::Rc::new(|s, cx| s.refresh_home(cx)) }),
            Some(focus), frame).into_any_element();
        let map_label = network::map_label();
        let map_focus = self.semantic_focus(MAP_NETWORK_NODE, cx);
        let map_keyboard = map_focus.clone();
        let map = crate::chrome_ui::sidebar_heading_action("sidebar-map-network-drive", ui_catalog::Glyph::Add, map_label, &t)
            .track_focus(&map_focus).tab_stop(true)
            .on_click(cx.listener(|_, event: &ClickEvent, window, cx| {
                if !event.is_keyboard() {
                    network::open_map_dialog(host_search::native_window_handle(window), cx.weak_entity(), cx);
                }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |_, event: &KeyDownEvent, window, cx| {
                if map_keyboard.is_focused(window) && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    if !event.is_held {
                        network::open_map_dialog(host_search::native_window_handle(window), cx.weak_entity(), cx);
                    }
                    cx.stop_propagation();
                }
            }));
        let map = semantic::element(map, MAP_NETWORK_NODE, 1,
            fm_platform_windows::accessibility::Role::Button, map_label,
            Some(semantic::Route::Button { key: "sidebar-map-network-drive", run: std::rc::Rc::new(|host, cx| {
                network::open_map_dialog(host.native_handle, cx.weak_entity(), cx);
            }) }), Some(map_focus), frame);
        let actions = div().flex().items_center().gap(px(2.)).child(map).child(refresh).into_any_element();
        crate::chrome_ui::sidebar_group(self.sidebar_group_heading(fm_settings::sidebar::Group::Drives,fm_settings::localization::tr("驱动器"),crate::chrome_ui::Icon::SidebarDrive(None),
            Some(actions),density,frame,cx),rows,false,&t).into_any_element()
    }
    pub(crate) fn home_launcher(
        &self,
        compact: bool,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.home_control(
            HOME_NODE,
            compact,
            fm_settings::localization::tr("主页").into(),
            ui_catalog::Glyph::Folder,
            std::rc::Rc::new(|host, cx| host.open_home_page(cx)),
            frame,
            cx,
        )
    }
    pub(crate) fn render_home_page(
        &mut self,
        tabs: impl IntoElement,
        frame: &semantic::Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme.read(cx).clone();
        let owner = self.tabs[self.active].session.id;
        let width = workspace_host::pane_chrome_width(self, window);
        let density = crate::chrome_ui::Density::for_width(width);
        let analysis = self.space_content(cx);
        let space = analysis.is_some();
        let content = if let Some(page)=analysis {
            let transition=self.approved_chrome.view_transition.observe(owner,
                &self.tabs[self.active].session.directory,std::time::Instant::now(),
                ui_style::content_duration(&theme),true);
            div().size_full().min_h_0().min_w_0().child(page)
                .when_some(transition,|body,sample|ui_style::appear_content_switch(body,sample,window))
                .into_any_element()
        } else {
            if self.workspace_policy.home.generation == 0 {
                self.refresh_home(cx);
            }
            let generation = self.workspace_policy.home.generation;
            if std::mem::take(&mut self.workspace_policy.home.customize_pending) {
                self.show_home_components(owner, generation, window, cx);
            }
            let available = (workspace_host::page_body_width(self, window, cx) - theme.gap * 6.).max(1.);
            let columns = sections::tile_columns(available, theme.font_size.max(theme.details_font_size), theme.gap * 2.);
            let show_drives = self.preferences.read(cx).prefs.workspace.home.show_drives;
            let mut drives = Vec::new();
            for (index, drive) in self
                .workspace_policy
                .home
                .capacities
                .drives
                .iter()
                .filter(|_| show_drives)
                .cloned()
                .enumerate()
            {
                drives.push(div().w_full().min_w_0().child(self.home_drive_card(
                    DRIVE_NODE + index as u64,
                    owner,
                    drive,
                    frame,
                    cx,
                )).into_any_element());
            }
            let empty_drives = if self.workspace_policy.home.load.is_none() { "没有可用的驱动器" } else { "" };
            let header = self.render_home_header(owner, generation, frame, cx);
            let (quick, lower) = self.render_home_sections(available, columns, owner, generation, frame, window, cx);
            let refresh = self.home_action(interactions::HOME_ACTION_BASE + 3, "刷新", ui_catalog::Glyph::Refresh.into(),
                self.workspace_policy.home.load.is_none(), false, std::rc::Rc::new(move |s, cx| {
                    if s.home_current(owner, generation) { s.refresh_home(cx); }
                }), frame, cx);
            let body = div().w_full().min_w_0().flex_grow().flex_shrink_0().flex().flex_col().gap(px(theme.gap * 2.)).children(quick)
                .when(show_drives, |d| d.child(sections::section(
                    "驱动器", columns, drives, empty_drives, Some(refresh), &theme)))
                .children(lower);
            let transition = self.approved_chrome.view_transition.observe(
                owner, std::path::Path::new(""), std::time::Instant::now(),
                ui_style::content_duration(&theme), true);
            let body = body.when_some(transition, |body, sample| {
                ui_style::appear_content_switch(body, sample, window)
            }).into_any_element();
            home_content(header, body, "", "", &theme).into_any_element()
        };
        let shared_chrome = workspace_host::panel_mode(self);
        let chrome_sidebar_width = self.main_sidebar_width(width, density, cx);
        let sidebar = self.render_main_sidebar(density, width, frame, cx);
        let sidebar = if shared_chrome { sidebar } else {
            workspace_host::resizable_sidebar(self, sidebar, chrome_sidebar_width, frame, cx)
        };
        let navigation = self.render_global_page_navigation(width, frame, window, cx);
        // Keep drop targets stationary when focus moves between the
        // analyzer and a directory in the same split workspace.
        let toolbar = if shared_chrome {
            self.render_toolbar(density != crate::chrome_ui::Density::Full,
                (width - chrome_sidebar_width).max(0.), window, cx)
        } else {
            div().into_any_element()
        };
        let bookmarks = self.render_bookmark_bar(width, chrome_sidebar_width, window, cx);
        let status = crate::chrome_ui::status(if space{String::new()}else{self.workspace_policy.home.message.clone()},
            self.render_main_recent(frame, cx), &theme);
        let root = crate::main_chrome::workspace_actions(div(), cx)
                .size_full()
                .flex()
                .flex_col()
                .text_color(rgb(theme.text))
                .font(ui_style::font(&theme))
                .text_size(px(theme.font_size))
                .track_focus(&self.focus)
                .key_context("Browser")
                .on_action(cx.listener(|s, _: &NewTab, _, cx| s.new_navigation_tab(cx)))
                .on_action(cx.listener(|s, _: &SplitWorkspace, _, cx| workspace_host::request_split(s,cx)))
                .on_action(cx.listener(|s, _: &CloseTab, _, cx| s.close_active_tab(cx)))
                .on_action(cx.listener(|s, _: &ReopenClosedTab, _, cx| s.reopen_closed_tab(cx)))
                .on_action(cx.listener(|s, _: &ShiftTabLeft, w, cx| s.shift_tab_from_focus(false, w, cx)))
                .on_action(cx.listener(|s, _: &ShiftTabRight, w, cx| s.shift_tab_from_focus(true, w, cx)))
                .on_action(cx.listener(|s, _: &OpenSettings, _, cx| s.open_settings(cx)))
                .when(space, |d| d
                    .on_action(cx.listener(|s, _: &BackDirectory, _, cx| s.focused_history(false, cx)))
                    .on_action(cx.listener(|s, _: &ForwardDirectory, _, cx| s.focused_history(true, cx)))
                    .on_action(cx.listener(|s, _: &ParentDirectory, w, cx| {
                        if let Some(page) = s.space_content(cx)
                            && !page.read(cx).filter_focused(w,cx)
                        {
                            s.navigate_parent(cx)
                        }
                    })))
                .on_action(cx.listener(|s, _: &Refresh, _, cx| {
                    if s.tabs[s.active].kind==TabKind::Space{s.refresh_space(cx)}else{s.refresh_home(cx)}
                }))
                .on_action(cx.listener(|s, _: &NewSearch, w, cx| {
                    if s.tabs[s.active].kind == TabKind::Space
                        && let Some(page) = s.space_content(cx)
                    {
                        page.update(cx, |p, cx| p.toggle_filter(true, w, cx));
                        return;
                    }
                    s.focus_page_global_search(w, cx)
                }))
                .on_action(cx.listener(|s, _: &FocusAddress, w, cx| s.focus_address(w, cx)))
                .on_action(cx.listener(|s, _: &CancelTask, w, cx| {
                    if s.dismiss_transfer_popups(cx) || s.dismiss_lock_owners(w,cx)
                        || s.cancel_address_edit(w, cx) || s.dismiss_context_popup(cx)
                        || s.space_content(cx).is_some_and(|page| page.update(cx, |p,cx| p.dismiss_transient(w,cx)))
                    {
                        cx.stop_propagation();
                    } else {
                        cx.propagate();
                    }
                }))
                .capture_key_down(cx.listener(|s, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" && !e.is_held && s.dismiss_transfer_popups(cx) {
                        cx.stop_propagation();
                    }
                }))
                .child({
                    let preview = self.render_remote_drawer_or_inspector(None, window, cx);
                    let collection = space.then(|| self.render_collection_panel(window, frame, cx).into_any_element());
                    workspace_host::page_shell(self,crate::chrome_ui::ShellSlots {
                        tabs: tabs.into_any_element(), navigation, sidebar,
                        bookmarks, toolbar, collection,
                        content: content.into_any_element(), preview, status: status.into_any_element(),
                    }, &theme, window, cx)
                });
        let root = self.with_operation_decision(root, window, frame, cx);
        semantic::element(
            root,
            1,
            1,
            fm_platform_windows::accessibility::Role::Window,
            "FilesMate",
            None,
            None,
            frame,
        )
        .root(workspace_host::pane_native_bridge(self))
        .into_any_element()
    }
}

/// Home paint only; no capacity query, directory actor or navigation binding.
pub(crate) fn home_content(header: impl IntoElement, drives: impl IntoElement,
    _message: &str, _operation: &str, theme: &fm_contracts::ThemeSnapshot) -> Stateful<Div> {
    div()
            .id("home-content")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(theme.gap * 3.)).pt(px(theme.gap * 2.)).pb(px(theme.gap * 4.))
            .flex()
            .flex_col()
            .gap(px(theme.gap * 2.))
            .child(header)
            .child(drives)
}
