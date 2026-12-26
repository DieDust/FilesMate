//! Read-only inventory with explicit actions delegated to the existing file manager. Each analysis tab owns its inventory, including while moving between panes.
pub(crate) mod drag;
mod interaction;
mod layout;
mod motion;
mod render;

pub(crate) fn example_tint(extension: &str, t: &fm_contracts::ThemeSnapshot) -> u32 {
    render::tint(view::extension_color(extension), t)
}
use layout::{Arrangement, Divider, Layout};
pub(crate) mod scan;
mod view;
use super::Browser;
use fm_contracts::{Cancel, ThemeSnapshot};
use fm_settings::localization::tr;
use gpui::{prelude::*, *};
use scan::{Progress, Tree};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use view::{Mode, Rows, Scope};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FileAction {
    Reveal,
    Collect,
    Preview,
    Open,
    OpenInTab,
    Tag,
    CopyFile,
    CutFile,
    LockOwners,
    QuickSend,
    Checksum,
    ExtractZip,
    Terminal,
    Properties,
    Recycle,
}

#[derive(Clone, Debug)]
pub(super) struct DriveChoice {
    pub(super) path: PathBuf,
    pub(super) letter: Option<char>,
    pub(super) used: u64,
    pub(super) free: u64,
    pub(super) total: u64,
    pub(super) available: bool,
}

#[derive(Clone, Debug)]
pub(super) struct QuickFolderChoice {
    pub(super) label: &'static str,
    pub(super) path: PathBuf,
}

fn load_picker_targets() -> (Vec<DriveChoice>, Vec<QuickFolderChoice>) {
    use fm_platform_windows::shell_commands::features::{
        home::{capacity, logical_drives},
        known_locations::Folder,
    };
    let mut drives = Vec::new();
    if let Ok(paths) = logical_drives() {
        for path in paths {
            let letter = crate::chrome_ui::drive_identity::root_letter(&path);
            let (used, free, total, available) = match capacity::read(&path) {
                Ok(cap) => (cap.used_bytes, cap.free_bytes, cap.total_bytes, true),
                Err(_) => (0, 0, 0, false),
            };
            drives.push(DriveChoice {
                path,
                letter,
                used,
                free,
                total,
                available,
            });
        }
    }
    let mut quick = Vec::new();
    for (folder, label) in [
        (Folder::Desktop, "桌面"),
        (Folder::Downloads, "下载"),
        (Folder::Documents, "文档"),
        (Folder::Pictures, "图片"),
        (Folder::Videos, "视频"),
    ] {
        if let Ok(path) = folder.resolve()
            && path.is_dir()
        {
            quick.push(QuickFolderChoice { label, path });
        }
    }
    (drives, quick)
}

pub(crate) fn title(path: &std::path::Path) -> String {
    if path.as_os_str().is_empty() {
        return tr("磁盘空间分析").to_owned();
    }
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    format!("{} · {}", tr("空间分析"), name)
}

impl Browser {
    pub(crate) fn open_space_picker(&mut self, cx: &mut Context<Self>) {
        if crate::workspace_host::route_outer_page(self, cx, |s, cx| s.open_space_picker(cx)) {
            return;
        }
        if let Err(e) = self.open_space_page(PathBuf::new(), cx) {
            self.operation_error(e, cx)
        }
    }
    pub(crate) fn analyze_space(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let root = path.clone();
        if crate::workspace_host::route_outer_page(self, cx, move |s, cx| s.analyze_space(root, cx)) {
            return;
        }
        if let Err(e) = self.open_space_page(path, cx) {
            self.operation_error(e, cx)
        }
    }
    pub(crate) fn open_space_page(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Result<usize, String> {
        if self.is_picker() || !self.is_primary || self.session_closing.is_some() {
            return Err(tr("无法打开磁盘空间分析").into());
        }
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.kind == crate::TabKind::Space && tab.session.directory == path)
        {
            if path.as_os_str().is_empty()
                && let Some(page) = self.tabs[index].space_page.clone()
            {
                page.update(cx, |s, cx| s.refresh_drives(cx));
            }
            return self
                .activate_page_host(self.tabs[index].session.id, cx)
                .then_some(index)
                .ok_or_else(|| tr("无法打开磁盘空间分析").to_owned());
        }
        if self.tabs.len() >= fm_settings::TAB_LIMIT {
            return Err(tr("标签已满，请先关闭一个标签").into());
        }
        let owner = cx.weak_entity();
        let theme = self.theme.clone();
        let layout = self
            .preferences
            .read(cx)
            .prefs
            .extensions
            .get(layout::KEY)
            .and_then(|value| serde_json::from_value::<Layout>(value.clone()).ok())
            .unwrap_or_default()
            .bounded();
        let page = cx.new(|cx| Analyzer::new(path, owner, theme, layout, cx));
        self.attach_space_page(page, cx)
    }
    pub(crate) fn attach_space_page(
        &mut self,
        page: Entity<Analyzer>,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        if self.is_picker() || self.session_closing.is_some() {
            return Err(tr("无法打开磁盘空间分析").into());
        }
        let path = page.read(cx).path.clone();
        let index = self.add_tab_content(path, crate::TabKind::Space, cx)?;
        self.tabs[index].space_page = Some(page);
        if !self.activate_page_host(self.tabs[index].session.id, cx) {
            self.tabs.remove(index).task.cancel();
            return Err(tr("无法打开磁盘空间分析").into());
        }
        cx.notify();
        Ok(index)
    }
    pub(crate) fn space_content(&self, cx: &mut Context<Self>) -> Option<Entity<Analyzer>> {
        let page = self.tabs.get(self.active)?.space_page.clone()?;
        let owner = cx.weak_entity();
        if page.read(cx).owner.entity_id() != owner.entity_id() {
            page.update(cx, |s, cx| {
                s.owner = owner;
                s.drag = None;
                s.hovered = None;
                s.peek = None;
                s.settings_open = false;
                s.switcher_open = false;
                s.motion.borrow_mut().snap();
                cx.notify()
            })
        }
        Some(page)
    }
    /// A file operation must not queue another full disk walk. Keep the view
    /// usable, mark the snapshot and revalidate individual items before use.
    pub(crate) fn space_changes(&self, paths: &[PathBuf], cx: &mut Context<Self>) {
        for page in self.tabs.iter().filter_map(|tab| tab.space_page.as_ref()) {
            let state = page.read(cx);
            if !state.stale && paths.iter().any(|p| overlaps(&state.path, p)) {
                page.update(cx, |s, cx| {
                    s.stale = true;
                    cx.notify()
                });
            }
        }
    }
    pub(crate) fn refresh_space(&self, cx: &mut Context<Self>) {
        if let Some(page) = self.space_content(cx) {
            page.update(cx, |s, cx| s.start(cx))
        }
    }
}

fn overlaps(root: &std::path::Path, path: &std::path::Path) -> bool {
    root.is_absolute()
        && path.is_absolute()
        && root
            .components()
            .zip(path.components())
            .all(|(a, b)| a.as_os_str().eq_ignore_ascii_case(b.as_os_str()))
}

pub(crate) struct Analyzer {
    stale: bool,
    choosing: bool,
    path: PathBuf,
    owner: WeakEntity<Browser>,
    theme: Entity<ThemeSnapshot>,
    pub(crate) focus: FocusHandle,
    _theme_sub: Subscription,
    progress: Arc<Progress>,
    scan_started: Instant,
    service_pending: bool,
    cancel: Cancel,
    epoch: u64,
    error: Option<&'static str>,
    tree: Option<Arc<Tree>>,
    scope: Scope,
    history: interaction::History,
    clicks: fm_contracts::item_interaction::ItemClickTracker,
    click_clock: Instant,
    rows: Option<Rows>,
    selected: Option<usize>,
    hovered: Option<usize>,
    nested: Option<u32>,
    peek: Option<u32>,
    layout: Layout,
    visible_depth: Cell<u8>,
    compact_list: bool,
    filter_open: bool,
    filter_input: Option<Entity<crate::input::Input>>,
    settings_open: bool,
    switcher_open: bool,
    menu_entry: crate::ui_style::PopupAnimation,
    switcher_entry: crate::ui_style::PopupAnimation,
    menu_anchor: Rc<Cell<Option<Bounds<Pixels>>>>,
    switcher_anchor: Rc<Cell<Option<Bounds<Pixels>>>>,
    more_anchor: Rc<Cell<Option<Bounds<Pixels>>>>,
    drives: Vec<DriveChoice>,
    quick_folders: Vec<QuickFolderChoice>,
    drives_loading: bool,
    folder_picker: Option<Task<()>>,
    motion: RefCell<motion::State>,
    drag: Option<Divider>,
    region: Option<Size<Pixels>>,
    viewport: Option<Size<Pixels>>,
    notice: Option<&'static str>,
    scroll: UniformListScrollHandle,
}

impl Drop for Analyzer {
    fn drop(&mut self) {
        self.cancel.cancel()
    }
}

impl Analyzer {
    pub(crate) fn directory(&self) -> Option<fm_contracts::LocatedFile> {
        let tree = self.tree.as_ref()?;
        Some(tree.location(self.scope.dir))
    }
    fn new(
        path: PathBuf,
        owner: WeakEntity<Browser>,
        theme: Entity<ThemeSnapshot>,
        layout: Layout,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();

        let choosing = path.as_os_str().is_empty();
        let sub = cx.observe(&theme, |_, _, cx| cx.notify());
        let mut state = Self {
            choosing,
            path,
            owner,
            theme,
            focus,
            _theme_sub: sub,
            stale: false,
            progress: Arc::default(),
            scan_started: Instant::now(),
            service_pending: false,
            cancel: Cancel::default(),
            epoch: 0,
            error: None,
            tree: None,
            scope: Scope::root(true),
            history: Default::default(),
            clicks: Default::default(),
            click_clock: Instant::now(),
            rows: None,
            selected: None,
            hovered: None,
            nested: None,
            peek: None,
            layout,
            visible_depth: Cell::new(1),
            compact_list: false,
            filter_open: false,
            filter_input: None,
            settings_open: false,
            switcher_open: false,
            menu_entry: Default::default(),
            switcher_entry: Default::default(),
            menu_anchor: Default::default(),
            switcher_anchor: Default::default(),
            more_anchor: Default::default(),
            drives: Vec::new(),
            quick_folders: Vec::new(),
            drives_loading: false,
            folder_picker: None,
            motion: Default::default(),
            drag: None,
            region: None,
            viewport: None,
            notice: None,
            scroll: UniformListScrollHandle::new(),
        };
        state.start(cx);
        state
    }
    pub(super) fn refresh_drives(&mut self, cx: &mut Context<Self>) {
        if self.drives_loading { return; }
        self.drives_loading = true;
        let job = cx.background_executor().spawn(async { load_picker_targets() });
        cx.spawn(async move |this, cx| {
            let (drives, quick) = job.await;
            let _ = this.update(cx, |s, cx| {
                s.drives = drives;
                s.quick_folders = quick;
                s.drives_loading = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn sync_owner_directory(&self, cx: &mut Context<Self>) {
        let owner = self.owner.clone();
        let me = cx.entity_id();
        let path = self.path.clone();
        // Toolbar commands already hold the browser. Notify it after releasing
        // the current lease, keeping the tab key tied to the scan root.
        cx.defer(move |cx| {
            let _ = owner.update(cx, |browser, cx| {
                for tab in &mut browser.tabs {
                    if tab.space_page.as_ref().is_some_and(|p| p.entity_id() == me) {
                        tab.session.directory = path;
                        cx.notify();
                        break;
                    }
                }
            });
        });
    }
    pub(super) fn switch_target(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if path != self.path || self.scope.dir != 0 {
            self.record_visit();
        }
        self.load_target(path, None, cx);
    }
    pub(super) fn open_picker_hub(&mut self, cx: &mut Context<Self>) {
        self.switch_target(PathBuf::new(), cx);
    }
    fn load_target(&mut self, path: PathBuf, resume: Option<(fm_contracts::FileId, Scope)>, cx: &mut Context<Self>) {
        self.choosing = path.as_os_str().is_empty();
        self.switcher_open = false;
        self.settings_open = false;
        self.filter_open = false;
        if let Some(input) = self.filter_input.take() {
            input.update(cx, |f, cx| f.retire(cx));
        }
        self.path = path;
        self.tree = None;
        self.stale = false;
        self.scope = Scope::root(true);
        self.sync_owner_directory(cx);
        self.motion.borrow_mut().snap();
        if self.choosing {
            self.reset();
            self.refresh_drives(cx);
        } else {
            self.start_scan(resume, cx);
        }
    }
    pub(super) fn pick_custom_folder(&mut self, cx: &mut Context<Self>) {
        if self.folder_picker.is_some() {
            return;
        }
        self.switcher_open = false;
        self.settings_open = false;
        let response = crate::file_dialog::prompt_for_paths(
            PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some(tr("space.choose_folder").into()),
            },
            cx,
        );
        self.folder_picker = Some(cx.spawn(async move |this, cx| {
            let reply = response.await;
            let _ = this.update(cx, |s, cx| {
                s.folder_picker = None;
                if let Ok(Ok(Some(paths))) = reply
                    && let Some(dir) = paths.into_iter().next()
                {
                    s.switch_target(dir, cx);
                    return;
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn reset(&mut self) {
        self.cancel.cancel();
        self.cancel = Cancel::default();
        self.epoch += 1;
        self.clicks.cancel_context();
        self.selected = None;
        self.hovered = None;
        self.nested = None;
        self.peek = None;
        self.drag = None;
        self.rows = None;
        self.notice = None;
        self.error = None;
        self.scroll = UniformListScrollHandle::new();
        self.motion.borrow_mut().clear_targets();
    }
    fn scanning(&self) -> bool {
        !self.choosing && self.tree.is_none() && self.error.is_none()
    }

    #[cfg(feature = "native-search-default")]
    fn request_service(&mut self, cx: &mut Context<Self>) {
        use crate::native_search_runtime as runtime;
        if self.service_pending || self.progress.service_action().is_none() {return}
        let Some(host) = self.owner.upgrade() else {return};
        let hwnd = host.read(cx).native_handle;
        if runtime::enable_ntfs_service(hwnd).is_err() {
            self.notify("space.service_failed", cx);
            return;
        }
        self.service_pending = true;
        let epoch = self.epoch;
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                Timer::after(Duration::from_millis(200)).await;
                if let Some(success) = runtime::ntfs_control_complete() {
                    let _ = this.update(cx, |s,cx| {
                        s.service_pending = false;
                        if epoch != s.epoch { cx.notify();return; }
                        if success { s.start(cx) } else { s.notify("space.service_failed",cx); }
                    });
                    break;
                }
                if this.upgrade().is_none() {break}
            }
        }).detach();
    }

    fn stop_scan(&mut self, cx: &mut Context<Self>) {
        if !self.scanning() {
            return;
        }
        self.reset();
        self.switcher_open = false;
        self.settings_open = false;
        self.motion.borrow_mut().snap();
        self.error = Some(scan::Failure::Cancelled.label());
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.choosing || self.path.as_os_str().is_empty() {
            self.refresh_drives(cx);
            return;
        }
        let resume = self
            .tree
            .as_ref()
            .map(|tree| (tree.location(self.scope.dir).id, self.scope.clone()));
        self.start_scan(resume, cx);
    }
    fn start_scan(&mut self, resume: Option<(fm_contracts::FileId, Scope)>, cx: &mut Context<Self>) {
        self.reset();
        self.stale = false;
        self.tree = None;
        self.progress = Arc::default();
        self.scan_started = Instant::now();
        let epoch = self.epoch;
        let (path, stop, progress) = (self.path.clone(), self.cancel.clone(), self.progress.clone());
        let scan = cx.background_executor().spawn(async move {
            let tree = scan::run_for_ui(&path, &stop, &progress)?;
            let scope = match resume {
                Some((id, scope)) => scope.resume(&tree, id),
                None => Scope::root(tree.physical),
            };
            if stop.is_cancelled() {
                return Err(scan::Failure::Cancelled);
            }
            let rows = Rows::query(&tree, &scope, &stop);
            if stop.is_cancelled() {
                return Err(scan::Failure::Cancelled);
            }
            Ok::<_, scan::Failure>((Arc::new(tree), scope, rows))
        });
        cx.spawn(async move |this, cx| {
            loop {
                Timer::after(Duration::from_millis(200)).await;
                if !this
                    .update(cx, |s, cx| {
                        if s.epoch != epoch || s.error.is_some() || s.tree.is_some() {
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let result = scan.await;
            let _ = this.update(cx, |s, cx| {
                if s.epoch != epoch {
                    return;
                }
                match result {
                    Ok((tree, scope, rows)) => {
                        if tree.nodes.len() >= 4096 {
                            crate::app_lifecycle::schedule_heap_release(cx);
                        }
                        s.tree = Some(tree);
                        s.scope = scope;
                        s.rows = Some(rows);
                        s.sync_owner_directory(cx);
                        // A long scan can finish after typing in or dismissing the
                        // filter. Use the current field with the refreshed directory.
                        let filter = s.filter_input.as_ref()
                            .map(|input| input.read(cx).buffer.text.clone()).unwrap_or_default();
                        if s.scope.filter != filter {
                            s.query(Scope { filter, ..s.scope.clone() }, cx);
                        }
                    }
                    Err(e) => s.error = Some(e.label()),
                }
                cx.notify()
            });
        })
        .detach();
        cx.notify()
    }
    fn apply_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        let Some(tree) = self.tree.clone() else { return };
        if scope == self.scope && self.rows.is_some() {
            return;
        }
        let direction = if scope.extension.is_some() && self.scope.extension.is_none() {
            1
        } else if scope.extension.is_none() && self.scope.extension.is_some() {
            -1
        } else if scope.dir != self.scope.dir {
            let mut cur = scope.dir;
            let mut descendant = false;
            while cur != 0 {
                cur = tree.get(cur).parent;
                if cur == self.scope.dir {
                    descendant = true;
                    break;
                }
            }
            if descendant { 1 } else { -1 }
        } else {
            0
        };
        if scope.dir != self.scope.dir || scope.mode != self.scope.mode
            || scope.extension != self.scope.extension
        {
            self.sync_owner_directory(cx);
        }
        self.settings_open = false;
        self.switcher_open = false;
        self.reset();
        self.scope = scope.clone();
        self.motion.borrow_mut().begin_scope(direction, Instant::now());
        let epoch = self.epoch;
        if scope.mode == Mode::Folders
            && tree.counts(scope.dir).children().len() < 2048
            && tree.counts(scope.dir).files < 10000
            && tree.counts(scope.dir).folders < 4096
        {
            self.rows = Some(Rows::query(&tree, &scope, &self.cancel));
        } else {
            let stop = self.cancel.clone();
            let job = cx
                .background_executor()
                .spawn(async move { Rows::query(&tree, &scope, &stop) });
            cx.spawn(async move |this, cx| {
                let rows = job.await;
                let _ = this.update(cx, |s, cx| {
                    if s.epoch == epoch {
                        s.rows = Some(rows);
                        cx.notify()
                    }
                });
            })
            .detach()
        }
        cx.notify()
    }
    /// Escape is normally dispatched as Browser::CancelTask. The raw key
    /// path is still needed in hosts without that action binding.
    pub(crate) fn dismiss_transient(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(d) = self.drag.take() {
            self.layout = d.start;
            self.motion.borrow_mut().snap();
        } else if self.switcher_open {
            self.switcher_open = false;
        } else if self.settings_open {
            self.settings_open = false;
        } else if self.filter_open {
            self.toggle_filter(false, w, cx);
            return true;
        } else if self.scanning() {
            self.stop_scan(cx);
            return true;
        } else if self.selected.take().is_some() {
            self.nested = None;
            self.motion.borrow_mut().clear_targets();
        } else {
            return false;
        }
        cx.notify();
        true
    }
    pub(crate) fn toggle_filter(&mut self, open: bool, w: &mut Window, cx: &mut Context<Self>) {
        if open {
            self.filter_open = true;
            if self.filter_input.is_none() {
                let theme = self.theme.clone();
                let input = cx.new(|cx| {
                    let mut field = crate::input::Input::new(tr("space.filter_placeholder"), theme, cx);
                    field.role = crate::input::InputRole::ChromeField;
                    field
                });
                cx.observe(&input, |s, field, cx| {
                    if s.filter_input.as_ref() != Some(&field) {
                        return;
                    }
                    let text = field.read(cx).buffer.text.clone();
                    if text != s.scope.filter {
                        let next = Scope {
                            filter: text,
                            ..s.scope.clone()
                        };
                        s.query(next, cx);
                    }
                })
                .detach();
                self.filter_input = Some(input);
            }
            if let Some(input) = &self.filter_input {
                w.focus(&input.read(cx).focus);
            }
            cx.notify();
        } else {
            self.filter_open = false;
            if let Some(input) = self.filter_input.take() {
                input.update(cx, |f, cx| f.retire(cx));
            }
            if !self.scope.filter.is_empty() {
                let next = Scope {
                    filter: String::new(),
                    ..self.scope.clone()
                };
                self.query(next, cx);
            } else {
                cx.notify();
            }
            w.focus(&self.focus);
        }
    }
    fn target(&self) -> u32 {
        if let Some(id) = self.nested {
            return id;
        }
        self.selected
            .and_then(|i| self.rows.as_ref()?.id(i))
            .unwrap_or(self.scope.dir)
    }
    pub(crate) fn status_summary(&self) -> serde_json::Value {
        let mode = match self.scope.mode {
            Mode::Folders => "folders",
            Mode::Types => "types",
            Mode::Largest => "largest",
        };
        serde_json::json!({
            "choosing": self.choosing,
            "root": self.path.display().to_string(),
            "current_dir": self.tree.as_ref().map(|t| t.path(self.scope.dir).display().to_string()),
            "mode": mode,
            "metric": if self.scope.disk { "disk" } else { "size" },
            "extension_filter": self.scope.extension,
            "stale": self.stale,
            "scanning": self.tree.is_none() && self.error.is_none(),
            "total_bytes": self.rows.as_ref().map(|r| r.total),
            "item_count": self.rows.as_ref().map(|r| r.len()),
        })
    }
    fn submit(&mut self, collect: bool, cx: &mut Context<Self>) {
        let id = self.target();
        self.invoke_file_action(
            id,
            if collect {
                FileAction::Collect
            } else {
                FileAction::Reveal
            },
            cx,
        );
    }
    fn invoke_file_action(&mut self, id: u32, action: FileAction, cx: &mut Context<Self>) {
        let Some(tree) = self.tree.clone() else { return };
        if self.selected.is_some_and(|i| {
            self.nested.is_none()
                && id == self.scope.dir
                && self.rows.as_ref().is_some_and(|r| r.kind(i).is_some())
        }) {
            return;
        }
        let epoch = self.epoch;
        let is_folder = tree.get(id).folder();
        if action == FileAction::Recycle && tree.path(id).parent().is_none() {
            self.notify("磁盘根目录不能重命名或移入回收站", cx);
            return;
        }
        let deleting_current_dir = action == FileAction::Recycle && id == self.scope.dir && id != 0;
        let work = cx.background_executor().spawn(async move {
            let file = tree.checked_location(id)?;
            if action == FileAction::Recycle {
                let parent = file.path.parent()?;
                let captured = fm_application::Runtime::capture(
                    crate::next(),
                    fm_contracts::CommandOrigin::Menu,
                    fm_contracts::OperationKind::Copy,
                    vec![file.clone()],
                    parent,
                )
                .ok()?;
                Some((file, Some(captured)))
            } else {
                Some((file, None))
            }
        });
        cx.spawn(async move |this, cx| {
            let item = work.await;
            let _ = this.update(cx, |s, cx| {
                if s.epoch != epoch {
                    return;
                }
                let Some((file, recycle_capture)) = item else {
                    s.notify("文件已更改或不可用，请重新扫描", cx);
                    return;
                };
                let Some(host) = s.owner.upgrade() else {
                    s.notify("请从文件管理器重新打开分析", cx);
                    return;
                };
                let browser = host.read(cx);
                if !browser
                    .tabs
                    .get(browser.active)
                    .and_then(|t| t.space_page.as_ref())
                    .is_some_and(|page| page.entity_id() == cx.entity_id())
                {
                    return;
                }
                if deleting_current_dir {
                    s.up(cx);
                }
                let theme = s.theme.clone();
                host.update(cx, |browser, cx| {
                    let session = browser.tabs[browser.active].session.id;
                    let submit_system =
                        |browser: &mut Browser, command: fm_contracts::SystemCommand, cx: &mut Context<Browser>| {
                            let request = fm_contracts::SystemRequest {
                                schema: fm_contracts::SYSTEM_COMMAND_SCHEMA,
                                id: crate::next(),
                                origin: fm_contracts::CommandOrigin::Menu,
                                session,
                                command,
                                files: vec![file.clone()],
                            };
                            browser.submit_captured_system(request, cx);
                        };
                    match action {
                        FileAction::Reveal => crate::workspace_host::reveal_from_space(browser, file, cx),
                        FileAction::Collect => browser.collect_located_files(vec![file], cx),
                        FileAction::Preview => browser.preview_popup_for_file(file, false, cx),
                        FileAction::Open => submit_system(browser, fm_contracts::SystemCommand::Open, cx),
                        FileAction::OpenInTab if is_folder => {
                            let dest = browser.clicked_new_tab_destination(cx);
                            browser.open_verified_clicked_tab(session, file, dest, cx);
                        }
                        FileAction::OpenInTab => crate::workspace_host::reveal_from_space(browser, file, cx),
                        FileAction::Tag => browser.open_tag_for_located_files(vec![file], cx),
                        FileAction::CopyFile => browser.write_captured_clipboard(vec![file], false, cx),
                        FileAction::CutFile => browser.write_captured_clipboard(vec![file], true, cx),
                        FileAction::LockOwners => browser.open_lock_owners(vec![file], cx),
                        FileAction::QuickSend => browser.open_quick_send(vec![file.path], cx),
                        FileAction::Checksum if !is_folder => {
                            let path = file.path;
                            cx.defer(move |cx| crate::file_hash::open_dialog(path, theme, cx));
                        }
                        FileAction::ExtractZip if !is_folder => {
                            browser.run_zip_extract(
                                file.path,
                                crate::archive_extract::ExtractMode::IntoSubfolder,
                                cx,
                            );
                        }
                        FileAction::Terminal if is_folder => {
                            submit_system(browser, fm_contracts::SystemCommand::Terminal, cx);
                        }
                        FileAction::Properties => {
                            submit_system(browser, fm_contracts::SystemCommand::Properties, cx);
                        }
                        FileAction::Recycle => {
                            if let Some(captured) = recycle_capture {
                                let request = fm_contracts::FileRequest {
                                    schema: fm_contracts::OPERATION_SCHEMA,
                                    captured,
                                    command: fm_contracts::FileCommand::Recycle,
                                };
                                browser.operations.update(cx, |hub, cx| hub.request(request, cx));
                            }
                        }
                        _ => {}
                    }
                });
            });
        })
        .detach();
    }
    fn open_item_menu(&mut self, node: u32, anchor: Point<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tree) = self.tree.clone() else { return };
        let Some(host) = self.owner.upgrade() else { return };
        self.settings_open = false;
        self.hovered = None;
        self.peek = None;
        let epoch = self.epoch;
        let is_folder = tree.get(node).folder();
        let path = tree.path(node);
        let can_recycle = path.parent().is_some();
        let is_zip = !is_folder && crate::archive_extract::is_zip(&path);
        let transfer_enabled = host.read(cx).preferences.read(cx).prefs.transfer.enabled;
        let weak = cx.weak_entity();

        use crate::chrome_ui::{
            Icon,
            model::{Item, Model},
        };
        use crate::ui_catalog::Glyph;

        struct MenuBuilder {
            epoch: u64,
            weak: WeakEntity<Analyzer>,
            items: Vec<Item>,
            icons: BTreeMap<u64, Icon>,
            commands: BTreeMap<u64, crate::semantic::Command>,
        }
        impl MenuBuilder {
            fn cmd(
                &mut self,
                id: u64,
                label: &str,
                icon: Icon,
                run: impl Fn(&mut Analyzer, &mut Context<Analyzer>) + 'static,
            ) {
                self.items.push(Item::command(id, label));
                self.icons.insert(id, icon);
                let weak = self.weak.clone();
                let epoch = self.epoch;
                let run = Rc::new(run);
                self.commands.insert(
                    id,
                    Rc::new(move |_, cx| {
                        let run = run.clone();
                        let _ = weak.update(cx, |s, cx| {
                            if s.epoch == epoch {
                                run(s, cx);
                            }
                        });
                    }),
                );
            }
            fn sep(&mut self) {
                self.items.push(Item::separator());
            }
        }

        let mut menu = MenuBuilder {
            epoch,
            weak,
            items: Vec::new(),
            icons: BTreeMap::new(),
            commands: BTreeMap::new(),
        };

        if is_folder {
            menu.cmd(74101, tr("打开"), Glyph::Open.into(), move |s, cx| {
                s.query(
                    Scope {
                        dir: node,
                        ..s.scope.clone()
                    },
                    cx,
                );
            });
            menu.cmd(74102, tr("reference.open_in_tab"), Glyph::Add.into(), move |s, cx| {
                s.invoke_file_action(node, FileAction::OpenInTab, cx);
            });
            menu.cmd(
                74103,
                tr("在文件夹中定位"),
                Icon::Shared(Glyph::Folder),
                move |s, cx| s.invoke_file_action(node, FileAction::Reveal, cx),
            );
        } else {
            menu.cmd(74101, tr("打开"), Glyph::Open.into(), move |s, cx| {
                s.invoke_file_action(node, FileAction::Open, cx);
            });
            menu.cmd(74104, tr("预览"), Glyph::Preview.into(), move |s, cx| {
                s.invoke_file_action(node, FileAction::Preview, cx);
            });
            menu.cmd(
                74103,
                tr("在文件夹中定位"),
                Icon::Shared(Glyph::Folder),
                move |s, cx| s.invoke_file_action(node, FileAction::Reveal, cx),
            );
        }

        menu.sep();
        menu.cmd(74105, tr("加入收纳"), Glyph::Add.into(), move |s, cx| {
            s.invoke_file_action(node, FileAction::Collect, cx);
        });
        menu.cmd(74106, tr("标签"), Glyph::Tag.into(), move |s, cx| {
            s.invoke_file_action(node, FileAction::Tag, cx);
        });
        menu.cmd(74107, tr("复制"), Glyph::Copy.into(), move |s, cx| {
            s.invoke_file_action(node, FileAction::CopyFile, cx);
        });
        menu.cmd(74108, tr("剪切"), Glyph::Cut.into(), move |s, cx| {
            s.invoke_file_action(node, FileAction::CutFile, cx);
        });
        let path_copy = path.display().to_string();
        menu.cmd(74109, tr("复制路径"), Glyph::Link.into(), move |s, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(path_copy.clone()));
            s.notify("已复制路径", cx);
        });

        menu.sep();
        if transfer_enabled {
            menu.cmd(
                74110,
                crate::transfer_ui::l10n("快速传送…", "快速傳送…", "Quick Transfer…", "クイック転送…"),
                Glyph::QuickSend.into(),
                move |s, cx| s.invoke_file_action(node, FileAction::QuickSend, cx),
            );
        }
        if is_zip {
            menu.cmd(
                74111,
                crate::transfer_ui::l10n(
                    "解压到同名文件夹",
                    "解壓到同名資料夾",
                    "Extract to Subfolder",
                    "同名フォルダーへ展開",
                ),
                Glyph::ExtractFolder.into(),
                move |s, cx| s.invoke_file_action(node, FileAction::ExtractZip, cx),
            );
        }
        if !is_folder {
            menu.cmd(
                74112,
                crate::transfer_ui::l10n("计算校验值…", "計算校驗值…", "Verify Checksum…", "チェックサムを計算…"),
                Glyph::Checksum.into(),
                move |s, cx| s.invoke_file_action(node, FileAction::Checksum, cx),
            );
        } else {
            menu.cmd(74113, tr("在此处打开终端"), Icon::Terminal, move |s, cx| {
                s.invoke_file_action(node, FileAction::Terminal, cx);
            });
        }
        menu.cmd(74114, tr("谁在占用"), Glyph::LockOwners.into(), move |s, cx| {
            s.invoke_file_action(node, FileAction::LockOwners, cx);
        });
        menu.cmd(74115, tr("属性"), Glyph::Info.into(), move |s, cx| {
            s.invoke_file_action(node, FileAction::Properties, cx);
        });

        if can_recycle {
            menu.sep();
            menu.cmd(74116, tr("移入回收站"), Glyph::Recycle.into(), move |s, cx| {
                s.invoke_file_action(node, FileAction::Recycle, cx);
            });
        }

        host.update(cx, |browser, cx| {
            browser.open_chrome_menu(Model::plain(menu.items), menu.icons, menu.commands, anchor, w, cx);
        });
    }
    fn notify(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.notice = Some(key);
        cx.notify();
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_secs(3)).await;
            let _ = this.update(cx, |s, cx| {
                if s.notice == Some(key) {
                    s.notice = None;
                    cx.notify()
                }
            });
        })
        .detach()
    }
    fn copy(&mut self, summary: bool, cx: &mut Context<Self>) {
        let (Some(tree), Some(rows)) = (&self.tree, &self.rows) else {
            return;
        };
        if !summary && self.selected.is_some_and(|i| rows.kind(i).is_some()) {
            return;
        }
        let mut output = tree
            .path(if summary { self.scope.dir } else { self.target() })
            .display()
            .to_string();
        if summary {
            use std::fmt::Write;
            let _ = write!(
                output,
                "\r\n{} · {} · {} {}\r\n",
                tr(if self.scope.disk {
                    "磁盘占用"
                } else {
                    "文件大小"
                }),
                crate::columns::format_size(rows.total),
                tr("文件数"),
                rows.count
            );
            for i in 0..rows.len().min(20) {
                let name = if self.scope.mode != Mode::Folders
                    && let Some(id) = rows.id(i)
                {
                    tree.path(id).display().to_string()
                } else {
                    rows.name(tree, i)
                };
                let _ = write!(
                    output,
                    "{}\t{}\r\n",
                    crate::columns::format_size(rows.bytes(tree, &self.scope, i)),
                    name
                );
            }
            if rows.len() > 20 {
                let _ = write!(output, "… +{}", rows.len() - 20);
            }
        }
        cx.write_to_clipboard(ClipboardItem::new_string(output));
        self.notify(if summary { "已复制统计" } else { "已复制路径" }, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::overlaps;
    use std::path::Path;
    #[test]
    fn changes_respect_volumes_and_directory_boundaries() {
        let root = Path::new(r"C:\Images");
        assert!(overlaps(root, Path::new(r"c:\IMAGES\2026\a.png")));
        assert!(overlaps(root, Path::new(r"C:\")));
        assert!(overlaps(root, root));
        assert!(!overlaps(root, Path::new(r"C:\ImagesOld\a.png")));
        assert!(!overlaps(root, Path::new(r"D:\Images")));
        assert!(!overlaps(root, Path::new("")));
    }
}
