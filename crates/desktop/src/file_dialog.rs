//! Unified FilesMate native File / Folder / Save picker dialog.
//! Replaces Windows common dialogs inside FilesMate with a fast, theme-matched GPUI dialog
//! featuring live open-tab shortcuts, pinned bookmarks, drives, breadcrumbs, live filter,
//! inline folder creation, and keyboard navigation.
use crate::{input, ui_catalog::Glyph, ui_icons, ui_style};
use fm_contracts::ThemeSnapshot;
use fm_platform_windows::dialog_companion::{DriveInfo, list_drives};
use gpui::{prelude::*, *};
use std::{
    collections::HashSet,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context as TaskContext, Poll, Waker},
    time::UNIX_EPOCH,
};

#[derive(Clone, Debug)]
pub(crate) struct Canceled;

impl std::fmt::Display for Canceled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("已取消选择")
    }
}

struct ReplyState<T> {
    value: Option<Result<Option<T>, String>>,
    closed: bool,
    waker: Option<Waker>,
}

/// Drop-in async reply channel compatible with `match picker.await { Ok(Ok(Some(v))) => ... }`.
pub(crate) struct DialogReply<T> {
    state: Arc<Mutex<ReplyState<T>>>,
}

struct DialogSender<T> {
    state: Arc<Mutex<ReplyState<T>>>,
}

impl<T> DialogSender<T> {
    fn send(self, value: Result<Option<T>, String>) {
        if let Ok(mut guard) = self.state.lock() {
            guard.value = Some(value);
            if let Some(waker) = guard.waker.take() {
                waker.wake();
            }
        }
    }
}

impl<T> Drop for DialogSender<T> {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.state.lock() {
            if guard.value.is_none() {
                guard.closed = true;
                if let Some(waker) = guard.waker.take() {
                    waker.wake();
                }
            }
        }
    }
}

impl<T> Future for DialogReply<T> {
    type Output = Result<Result<Option<T>, String>, Canceled>;
    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        let Ok(mut guard) = self.state.lock() else {
            return Poll::Ready(Err(Canceled));
        };
        if let Some(value) = guard.value.take() {
            return Poll::Ready(Ok(value));
        }
        if guard.closed {
            return Poll::Ready(Err(Canceled));
        }
        guard.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

fn reply_pair<T>() -> (DialogSender<T>, DialogReply<T>) {
    let state = Arc::new(Mutex::new(ReplyState {
        value: None,
        closed: false,
        waker: None,
    }));
    (DialogSender { state: state.clone() }, DialogReply { state })
}

#[derive(Clone, Default)]
struct OpenTabsRegistry {
    dirs: Vec<PathBuf>,
}

impl Global for OpenTabsRegistry {}

/// Keep a live, deduplicated snapshot of directories currently open in FilesMate Browser tabs.
/// Used by both the unified File Dialog and the external System Dialog Companion bar.
pub(crate) fn sync_open_tab_directories(dirs: Vec<PathBuf>, cx: &mut App) {
    let mut seen = HashSet::new();
    let mut dedup = Vec::new();
    for dir in dirs {
        let key = dir.to_string_lossy().to_ascii_lowercase();
        if seen.insert(key) {
            dedup.push(dir);
        }
    }
    if cx.has_global::<OpenTabsRegistry>() {
        cx.global_mut::<OpenTabsRegistry>().dirs = dedup;
    } else {
        cx.set_global(OpenTabsRegistry { dirs: dedup });
    }
}

pub(crate) fn open_tab_directories(cx: &App) -> Vec<PathBuf> {
    cx.try_global::<OpenTabsRegistry>()
        .map(|g| g.dirs.clone())
        .unwrap_or_default()
}

#[derive(Clone, Debug)]
enum DialogMode {
    PickFolder,
    OpenFiles { multiple: bool, allow_directories: bool },
    SaveFile { suggested_name: String },
}

#[derive(Clone, Debug)]
pub(crate) enum HandoffOutcome {
    Selected(Vec<PathBuf>),
    SwitchToSystem,
    Canceled,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ExternalHandoff {
    pub target_hwnd: isize,
    pub target_rect: fm_platform_windows::dialog_companion::DialogRect,
}

enum ReplySlot {
    Paths(Option<DialogSender<Vec<PathBuf>>>),
    SinglePath(Option<DialogSender<PathBuf>>),
    Handoff(Option<DialogSender<HandoffOutcome>>),
}

impl ReplySlot {
    fn resolve_paths(&mut self, paths: Option<Vec<PathBuf>>) {
        match self {
            Self::Paths(slot) => {
                if let Some(tx) = slot.take() {
                    tx.send(Ok(paths));
                }
            }
            Self::SinglePath(slot) => {
                if let Some(tx) = slot.take() {
                    let single = paths.and_then(|mut v| v.drain(..).next());
                    tx.send(Ok(single));
                }
            }
            Self::Handoff(slot) => {
                if let Some(tx) = slot.take() {
                    let outcome = match paths {
                        Some(v) if !v.is_empty() => HandoffOutcome::Selected(v),
                        _ => HandoffOutcome::Canceled,
                    };
                    tx.send(Ok(Some(outcome)));
                }
            }
        }
    }

    fn switch_to_system(&mut self) {
        if let Self::Handoff(slot) = self {
            if let Some(tx) = slot.take() {
                tx.send(Ok(Some(HandoffOutcome::SwitchToSystem)));
            }
        }
    }

    fn cancel(&mut self) {
        self.resolve_paths(None);
    }
}

#[derive(Clone, Debug)]
struct PickerRow {
    path: PathBuf,
    name: String,
    is_dir: bool,
    size: u64,
    modified_ms: u64,
}

#[derive(Clone, Debug)]
struct QuickPlace {
    label: String,
    path: PathBuf,
    glyph: Glyph,
}

fn default_start_directory(initial: Option<PathBuf>, cx: &App) -> PathBuf {
    if let Some(dir) = initial.filter(|p| p.is_dir()) {
        return dir;
    }
    if let Some(tab_dir) = open_tab_directories(cx).into_iter().find(|p| p.is_dir()) {
        return tab_dir;
    }
    if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from).filter(|p| p.is_dir()) {
        return home;
    }
    PathBuf::from("C:\\")
}

fn collect_quick_places(cx: &App) -> (Vec<QuickPlace>, Vec<QuickPlace>, Vec<QuickPlace>) {
    let tabs: Vec<QuickPlace> = open_tab_directories(cx)
        .into_iter()
        .filter(|p| p.is_dir())
        .take(6)
        .map(|path| {
            let label = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| path.display().to_string());
            QuickPlace { label, path, glyph: Glyph::Folder }
        })
        .collect();

    let mut common = Vec::new();
    let known = [
        (fm_settings::DefaultPinnedFolder::Desktop, "桌面", Glyph::View),
        (fm_settings::DefaultPinnedFolder::Downloads, "下载", Glyph::Down),
        (fm_settings::DefaultPinnedFolder::Documents, "文档", Glyph::Document),
        (fm_settings::DefaultPinnedFolder::Pictures, "图片", Glyph::Picture),
    ];
    for (folder, label, glyph) in known {
        if let Ok(path) = crate::known_folder_labels::current_path(folder) {
            if path.is_dir() {
                common.push(QuickPlace { label: label.to_owned(), path, glyph });
            }
        }
    }

    let mut pinned = Vec::new();
    if cx.has_global::<crate::shared_preferences::Shared>() {
        let prefs = &crate::shared_preferences::entity(cx).read(cx).prefs;
        let mut seen = HashSet::new();
        for pin in &prefs.navigation.pins {
            if pin.directory.path.is_dir() {
                let key = pin.directory.path.to_string_lossy().to_ascii_lowercase();
                if seen.insert(key) {
                    let label = crate::known_folder_labels::pin_caption(pin).to_owned();
                    pinned.push(QuickPlace {
                        label,
                        path: pin.directory.path.clone(),
                        glyph: Glyph::Pin,
                    });
                }
            }
        }
    }

    (tabs, common, pinned)
}

fn read_directory_entries(dir: &Path, folders_only: bool) -> Result<Vec<PickerRow>, String> {
    let iter = std::fs::read_dir(dir).map_err(|e| format!("无法打开文件夹：{e}"))?;
    let mut rows = Vec::new();
    for item in iter {
        let Ok(entry) = item else { continue };
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let is_dir = meta.is_dir();
        if folders_only && !is_dir {
            continue;
        }
        let size = if is_dir { 0 } else { meta.len() };
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
            .unwrap_or(0);
        rows.push(PickerRow {
            path,
            name,
            is_dir,
            size,
            modified_ms,
        });
    }
    rows.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    Ok(rows)
}

fn format_short_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn breadcrumb_segments(path: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut acc = PathBuf::new();
    for comp in path.components() {
        acc.push(comp.as_os_str());
        let label = comp.as_os_str().to_string_lossy().into_owned();
        if label == "\\" || label == "/" {
            continue;
        }
        out.push((label, acc.clone()));
    }
    if out.is_empty() {
        out.push((path.display().to_string(), path.to_path_buf()));
    }
    out
}

pub(crate) fn prompt_for_paths(options: PathPromptOptions, cx: &mut App) -> DialogReply<Vec<PathBuf>> {
    prompt_for_paths_with_dir(options, None, cx)
}

pub(crate) fn prompt_for_paths_with_dir(
    options: PathPromptOptions,
    initial_dir: Option<PathBuf>,
    cx: &mut App,
) -> DialogReply<Vec<PathBuf>> {
    let (tx, rx) = reply_pair::<Vec<PathBuf>>();
    let mode = if options.directories && !options.files {
        DialogMode::PickFolder
    } else {
        DialogMode::OpenFiles {
            multiple: options.multiple,
            allow_directories: options.directories,
        }
    };
    let title = options
        .prompt
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| match mode {
            DialogMode::PickFolder => "选择文件夹".to_owned(),
            DialogMode::OpenFiles { .. } => "打开文件".to_owned(),
            DialogMode::SaveFile { .. } => "保存文件".to_owned(),
        });
    open_dialog_window(title, mode, initial_dir, ReplySlot::Paths(Some(tx)), None, cx);
    rx
}

pub(crate) fn prompt_for_new_path(
    directory: &Path,
    suggested_name: Option<&str>,
    cx: &mut App,
) -> DialogReply<PathBuf> {
    let (tx, rx) = reply_pair::<PathBuf>();
    let suggested = suggested_name.unwrap_or("未命名文件").to_owned();
    let initial = if directory.is_dir() {
        Some(directory.to_path_buf())
    } else {
        None
    };
    open_dialog_window(
        "保存文件".to_owned(),
        DialogMode::SaveFile {
            suggested_name: suggested,
        },
        initial,
        ReplySlot::SinglePath(Some(tx)),
        None,
        cx,
    );
    rx
}

pub(crate) fn prompt_handoff_paths(
    title: String,
    pick_folder: bool,
    multiple: bool,
    initial_dir: Option<PathBuf>,
    handoff: ExternalHandoff,
    cx: &mut App,
) -> DialogReply<HandoffOutcome> {
    let (tx, rx) = reply_pair::<HandoffOutcome>();
    let mode = if pick_folder {
        DialogMode::PickFolder
    } else {
        DialogMode::OpenFiles {
            multiple,
            allow_directories: false,
        }
    };
    open_dialog_window(
        title,
        mode,
        initial_dir,
        ReplySlot::Handoff(Some(tx)),
        Some(handoff),
        cx,
    );
    rx
}

pub(crate) fn prompt_handoff_save(
    title: String,
    initial_dir: Option<PathBuf>,
    suggested_name: Option<String>,
    handoff: ExternalHandoff,
    cx: &mut App,
) -> DialogReply<HandoffOutcome> {
    let (tx, rx) = reply_pair::<HandoffOutcome>();
    let suggested = suggested_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "未命名文件".to_owned());
    open_dialog_window(
        title,
        DialogMode::SaveFile {
            suggested_name: suggested,
        },
        initial_dir,
        ReplySlot::Handoff(Some(tx)),
        Some(handoff),
        cx,
    );
    rx
}

fn open_dialog_window(
    title: String,
    mode: DialogMode,
    initial_dir: Option<PathBuf>,
    reply: ReplySlot,
    handoff: Option<ExternalHandoff>,
    cx: &mut App,
) {
    let theme = if cx.has_global::<crate::shared_preferences::Shared>() {
        crate::shared_preferences::entity(cx).read(cx).theme()
    } else {
        cx.new(|_| ThemeSnapshot::new(fm_contracts::Skin::Light, 0))
    };
    let start_dir = default_start_directory(initial_dir, cx);
    let (tabs, common, pinned) = collect_quick_places(cx);
    let drives = list_drives();
    let initial_size = size(px(840.), px(560.));
    let window_title = format!("FilesMate · {title}");
    let reply_slot = Arc::new(Mutex::new(Some(reply)));
    let reply_on_err = reply_slot.clone();

    let opened = cx.open_window(
        WindowOptions {
            #[cfg(windows)]
            clip_composition_corners: true,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                initial_size,
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some(window_title.into()),
                appears_transparent: true,
                ..Default::default()
            }),
            show: true,
            focus: true,
            is_minimizable: false,
            window_min_size: Some(size(px(620.), px(420.))),
            ..Default::default()
        },
        move |window, cx| {
            let reply = reply_slot.lock().ok().and_then(|mut g| g.take());
            if let Some(h) = handoff {
                let hwnd = crate::host_search::native_window_handle(window);
                fm_platform_windows::dialog_companion::center_topmost_over(
                    hwnd,
                    h.target_rect,
                    840.0,
                    560.0,
                );
                let rect = h.target_rect;
                cx.defer(move |_| {
                    fm_platform_windows::dialog_companion::center_topmost_over(
                        hwnd,
                        rect,
                        840.0,
                        560.0,
                    );
                });
            }
            cx.new(|cx| {
                FileDialogView::new(
                    title,
                    mode,
                    start_dir,
                    tabs,
                    common,
                    pinned,
                    drives,
                    theme,
                    reply,
                    handoff,
                    window,
                    cx,
                )
            })
        },
    );
    if opened.is_err() {
        if let Ok(mut guard) = reply_on_err.lock() {
            if let Some(mut slot) = guard.take() {
                slot.cancel();
            }
        }
    }
}

struct FileDialogView {
    title: String,
    mode: DialogMode,
    theme: Entity<ThemeSnapshot>,
    focus: FocusHandle,
    current_dir: PathBuf,
    history: Vec<PathBuf>,
    history_index: usize,
    rows: Vec<PickerRow>,
    filtered_indices: Vec<usize>,
    selected_indices: Vec<usize>,
    loading: bool,
    load_gen: u64,
    error: Option<String>,
    status_hint: Option<String>,
    tabs: Vec<QuickPlace>,
    common: Vec<QuickPlace>,
    pinned: Vec<QuickPlace>,
    drives: Vec<DriveInfo>,
    address_editing: bool,
    address_input: Entity<input::Input>,
    filter_input: Entity<input::Input>,
    filename_input: Entity<input::Input>,
    new_folder_open: bool,
    new_folder_input: Entity<input::Input>,
    scroll_handle: ScrollHandle,
    reply: Option<ReplySlot>,
    handoff: Option<ExternalHandoff>,
    _subs: Vec<Subscription>,
}

impl FileDialogView {
    #[allow(clippy::too_many_arguments)]
    fn new(
        title: String,
        mode: DialogMode,
        start_dir: PathBuf,
        tabs: Vec<QuickPlace>,
        common: Vec<QuickPlace>,
        pinned: Vec<QuickPlace>,
        drives: Vec<DriveInfo>,
        theme: Entity<ThemeSnapshot>,
        reply: Option<ReplySlot>,
        handoff: Option<ExternalHandoff>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let address_input = cx.new(|cx| {
            let mut i = input::Input::new("输入路径并按回车...", theme.clone(), cx);
            i.role = input::InputRole::ChromeField;
            i
        });
        let filter_input = cx.new(|cx| {
            let mut i = input::Input::new("筛选当前目录...", theme.clone(), cx);
            i.role = input::InputRole::LocalQuery;
            i
        });
        let filename_input = cx.new(|cx| {
            let mut i = input::Input::new("输入文件名...", theme.clone(), cx);
            if let DialogMode::SaveFile { suggested_name } = &mode {
                let len = suggested_name.len();
                i.buffer.text = suggested_name.clone();
                i.buffer.selection = len..len;
                i.buffer.anchor = len;
            }
            i
        });
        let new_folder_input = cx.new(|cx| {
            let mut i = input::Input::new("输入新文件夹名称，回车创建...", theme.clone(), cx);
            i.role = input::InputRole::Standard;
            i
        });

        let mut subs = Vec::new();
        subs.push(cx.observe(&filter_input, |this, _, cx| {
            this.rebuild_filter();
            cx.notify();
        }));
        subs.push(cx.observe(&filename_input, |_, _, cx| {
            cx.notify();
        }));
        subs.push(cx.subscribe_in(&address_input, window, |this, _, _: &input::Submitted, window, cx| {
            let raw = this.address_input.read(cx).buffer.text.trim().to_owned();
            this.address_editing = false;
            if !raw.is_empty() {
                let target = PathBuf::from(&raw);
                if target.is_dir() {
                    this.navigate_to(target, true, cx);
                } else {
                    this.status_hint = Some(format!("路径不存在或不是文件夹：{raw}"));
                }
            }
            window.focus(&this.focus);
            cx.notify();
        }));
        subs.push(cx.subscribe_in(&address_input, window, |this, _, _: &input::Cancelled, window, cx| {
            this.address_editing = false;
            window.focus(&this.focus);
            cx.notify();
        }));
        subs.push(cx.subscribe_in(&new_folder_input, window, |this, _, _: &input::Submitted, window, cx| {
            this.create_new_folder(window, cx);
        }));
        subs.push(cx.subscribe_in(&new_folder_input, window, |this, _, _: &input::Cancelled, window, cx| {
            this.new_folder_open = false;
            window.focus(&this.focus);
            cx.notify();
        }));
        subs.push(cx.subscribe_in(&filename_input, window, |this, _, _: &input::Submitted, window, cx| {
            this.confirm(window, cx);
        }));

        let focus = cx.focus_handle();
        if matches!(mode, DialogMode::SaveFile { .. }) {
            let fn_focus = filename_input.read(cx).focus.clone();
            window.focus(&fn_focus);
        } else {
            window.focus(&focus);
        }

        let mut view = Self {
            title,
            mode,
            theme,
            focus,
            current_dir: start_dir.clone(),
            history: vec![start_dir.clone()],
            history_index: 0,
            rows: Vec::new(),
            filtered_indices: Vec::new(),
            selected_indices: Vec::new(),
            loading: true,
            load_gen: 0,
            error: None,
            status_hint: None,
            tabs,
            common,
            pinned,
            drives,
            address_editing: false,
            address_input,
            filter_input,
            filename_input,
            new_folder_open: false,
            new_folder_input,
            scroll_handle: ScrollHandle::new(),
            reply,
            handoff,
            _subs: subs,
        };
        if let Some(h) = handoff {
            let target_hwnd = h.target_hwnd;
            let win_handle = window.window_handle();
            cx.spawn(async move |this, cx| {
                loop {
                    Timer::after(std::time::Duration::from_millis(250)).await;
                    if !fm_platform_windows::dialog_companion::is_dialog_alive(target_hwnd) {
                        let _ = this.update(cx, |this, _| {
                            // External dialog closed on its own; drop reply without re-cancelling it.
                            let _ = this.reply.take();
                        });
                        let _ = win_handle.update(cx, |_, window, _| window.remove_window());
                        break;
                    }
                    let alive = this.upgrade().is_some();
                    if !alive {
                        break;
                    }
                }
            })
            .detach();
        }
        view.load_current_dir(cx);
        view
    }

    fn navigate_to(&mut self, dir: PathBuf, push_history: bool, cx: &mut Context<Self>) {
        if !dir.is_dir() {
            self.status_hint = Some(format!("无法访问目录：{}", dir.display()));
            cx.notify();
            return;
        }
        if push_history && self.current_dir != dir {
            self.history.truncate(self.history_index + 1);
            self.history.push(dir.clone());
            self.history_index = self.history.len() - 1;
        }
        self.current_dir = dir;
        self.selected_indices.clear();
        self.status_hint = None;
        self.address_editing = false;
        self.new_folder_open = false;
        self.filter_input.update(cx, |i, cx| {
            i.buffer.text.clear();
            i.buffer.selection = 0..0;
            i.buffer.anchor = 0;
            cx.notify();
        });
        self.load_current_dir(cx);
    }

    fn load_current_dir(&mut self, cx: &mut Context<Self>) {
        self.load_gen += 1;
        let generation = self.load_gen;
        let dir = self.current_dir.clone();
        let folders_only = matches!(self.mode, DialogMode::PickFolder);
        self.loading = true;
        self.error = None;
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { read_directory_entries(&dir, folders_only) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.load_gen != generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(rows) => {
                        this.rows = rows;
                        this.error = None;
                        this.rebuild_filter();
                    }
                    Err(err) => {
                        this.rows.clear();
                        this.filtered_indices.clear();
                        this.error = Some(err);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn rebuild_filter(&mut self) {
        self.selected_indices.clear();
        self.filtered_indices = (0..self.rows.len()).collect();
    }

    fn current_filter_query(&self, cx: &App) -> String {
        self.filter_input.read(cx).buffer.text.trim().to_ascii_lowercase()
    }

    fn visible_rows(&self, cx: &App) -> Vec<usize> {
        let query = self.current_filter_query(cx);
        if query.is_empty() {
            return (0..self.rows.len()).collect();
        }
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.name.to_ascii_lowercase().contains(&query))
            .map(|(i, _)| i)
            .collect()
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.history_index > 0 {
            self.history_index -= 1;
            let dir = self.history[self.history_index].clone();
            self.navigate_to(dir, false, cx);
        }
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        if self.history_index + 1 < self.history.len() {
            self.history_index += 1;
            let dir = self.history[self.history_index].clone();
            self.navigate_to(dir, false, cx);
        }
    }

    fn go_up(&mut self, cx: &mut Context<Self>) {
        if let Some(parent) = self.current_dir.parent().map(Path::to_path_buf) {
            if parent != self.current_dir {
                self.navigate_to(parent, true, cx);
            }
        }
    }

    fn begin_address_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.current_dir.display().to_string();
        self.address_editing = true;
        self.address_input.update(cx, |i, cx| {
            i.buffer.text = text;
            i.select_all();
            cx.notify();
        });
        let focus = self.address_input.read(cx).focus.clone();
        window.focus(&focus);
        cx.notify();
    }

    fn begin_new_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_folder_open = true;
        self.status_hint = None;
        self.new_folder_input.update(cx, |i, cx| {
            i.buffer.text = "新建文件夹".to_owned();
            i.select_all();
            cx.notify();
        });
        let focus = self.new_folder_input.read(cx).focus.clone();
        window.focus(&focus);
        cx.notify();
    }

    fn create_new_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.new_folder_input.read(cx).buffer.text.trim().to_owned();
        if name.is_empty() || name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
            self.status_hint = Some("文件夹名称无效，不能包含特殊路径字符".to_owned());
            cx.notify();
            return;
        }
        let target = self.current_dir.join(&name);
        match std::fs::create_dir(&target) {
            Ok(()) => {
                self.new_folder_open = false;
                self.navigate_to(target, true, cx);
                window.focus(&self.focus);
            }
            Err(err) => {
                self.status_hint = Some(format!("创建文件夹失败：{err}"));
                cx.notify();
            }
        }
    }

    fn select_row(&mut self, row_idx: usize, ctrl: bool, cx: &mut Context<Self>) {
        let multi = matches!(self.mode, DialogMode::OpenFiles { multiple: true, .. });
        if ctrl && multi {
            if let Some(pos) = self.selected_indices.iter().position(|&i| i == row_idx) {
                self.selected_indices.remove(pos);
            } else {
                self.selected_indices.push(row_idx);
            }
        } else {
            self.selected_indices.clear();
            self.selected_indices.push(row_idx);
        }
        if matches!(self.mode, DialogMode::SaveFile { .. }) {
            if let Some(row) = self.rows.get(row_idx).filter(|r| !r.is_dir) {
                let name = row.name.clone();
                self.filename_input.update(cx, |i, cx| {
                    let len = name.len();
                    i.buffer.text = name;
                    i.buffer.selection = len..len;
                    i.buffer.anchor = len;
                    cx.notify();
                });
            }
        }
        self.status_hint = None;
        cx.notify();
    }

    fn activate_row(&mut self, row_idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(row_idx).cloned() else {
            return;
        };
        if row.is_dir {
            self.navigate_to(row.path, true, cx);
        } else {
            self.selected_indices = vec![row_idx];
            if matches!(self.mode, DialogMode::SaveFile { .. }) {
                self.filename_input.update(cx, |i, cx| {
                    let len = row.name.len();
                    i.buffer.text = row.name.clone();
                    i.buffer.selection = len..len;
                    i.buffer.anchor = len;
                    cx.notify();
                });
            }
            self.confirm(window, cx);
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen: Option<Vec<PathBuf>> = match &self.mode {
            DialogMode::PickFolder => {
                if let Some(&idx) = self.selected_indices.first() {
                    if let Some(row) = self.rows.get(idx).filter(|r| r.is_dir) {
                        Some(vec![row.path.clone()])
                    } else {
                        Some(vec![self.current_dir.clone()])
                    }
                } else {
                    Some(vec![self.current_dir.clone()])
                }
            }
            DialogMode::OpenFiles { allow_directories, .. } => {
                let picked: Vec<PathBuf> = self
                    .selected_indices
                    .iter()
                    .filter_map(|&idx| self.rows.get(idx))
                    .filter(|r| !r.is_dir || *allow_directories)
                    .map(|r| r.path.clone())
                    .collect();
                if !picked.is_empty() {
                    Some(picked)
                } else if let Some(&idx) = self.selected_indices.first() {
                    if let Some(row) = self.rows.get(idx).filter(|r| r.is_dir) {
                        let next = row.path.clone();
                        self.navigate_to(next, true, cx);
                        return;
                    }
                    None
                } else {
                    self.status_hint = Some("请先选择目标项目".to_owned());
                    cx.notify();
                    return;
                }
            }
            DialogMode::SaveFile { .. } => {
                let name = self.filename_input.read(cx).buffer.text.trim().to_owned();
                if name.is_empty() || name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
                    self.status_hint = Some("请输入有效的文件名".to_owned());
                    cx.notify();
                    return;
                }
                Some(vec![self.current_dir.join(name)])
            }
        };
        if let Some(mut slot) = self.reply.take() {
            slot.resolve_paths(chosen);
        }
        window.remove_window();
    }

    fn cancel(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        if let Some(mut slot) = self.reply.take() {
            slot.cancel();
        }
        window.remove_window();
    }

    fn switch_to_system_dialog(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        if let Some(mut slot) = self.reply.take() {
            slot.switch_to_system();
        }
        window.remove_window();
    }

    fn move_selection(&mut self, delta: i32, cx: &mut Context<Self>) {
        let visible = self.visible_rows(cx);
        if visible.is_empty() {
            return;
        }
        let current_pos = self
            .selected_indices
            .first()
            .and_then(|sel| visible.iter().position(|idx| idx == sel));
        let next_pos = match current_pos {
            Some(pos) => (pos as i32 + delta).clamp(0, visible.len() as i32 - 1) as usize,
            None => {
                if delta >= 0 {
                    0
                } else {
                    visible.len() - 1
                }
            }
        };
        self.select_row(visible[next_pos], false, cx);
    }

    fn save_target_exists(&self, cx: &App) -> bool {
        if !matches!(self.mode, DialogMode::SaveFile { .. }) {
            return false;
        }
        let name = self.filename_input.read(cx).buffer.text.trim();
        !name.is_empty() && self.current_dir.join(name).exists()
    }
}

impl Drop for FileDialogView {
    fn drop(&mut self) {
        if let Some(mut slot) = self.reply.take() {
            slot.cancel();
        }
    }
}

impl Render for FileDialogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let divider = ui_style::blend(t.border, t.panel, 0.56);
        let sidebar_bg = ui_style::blend(t.sidebar, t.canvas, 0.35);
        let header_bg = ui_style::blend(t.sidebar, t.panel, 0.45);
        let footer_bg = ui_style::blend(t.sidebar, t.panel, 0.38);
        let hover_bg = ui_style::blend(t.accent, t.panel, 0.10);
        let selected_bg = ui_style::blend(t.accent, t.panel, 0.18);
        let visible = self.visible_rows(cx);

        let mode_badge = match &self.mode {
            DialogMode::PickFolder => "选择文件夹",
            DialogMode::OpenFiles { multiple: true, .. } => "打开多个文件",
            DialogMode::OpenFiles { multiple: false, .. } => "打开文件",
            DialogMode::SaveFile { .. } => "保存文件",
        };
        let confirm_label = match &self.mode {
            DialogMode::PickFolder => "选择文件夹",
            DialogMode::OpenFiles { .. } => "打开",
            DialogMode::SaveFile { .. } => "保存",
        };
        let can_back = self.history_index > 0;
        let can_forward = self.history_index + 1 < self.history.len();
        let can_up = self.current_dir.parent().is_some();

        let is_typing = self.address_input.read(cx).focus.is_focused(window)
            || self.filter_input.read(cx).focus.is_focused(window)
            || self.filename_input.read(cx).focus.is_focused(window)
            || self.new_folder_input.read(cx).focus.is_focused(window);

        let icon_btn = |id: &'static str, glyph: Glyph, enabled: bool, tip: &'static str| {
            let fg = if enabled { t.text } else { t.disabled };
            let tip_theme = t.clone();
            div()
                .id(id)
                .size(px(30.))
                .rounded(px(radii.control))
                .flex()
                .items_center()
                .justify_center()
                .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(rgb(hover_bg))))
                .child(ui_style::glyph(glyph, 14., fg))
                .tooltip(move |_, cx| {
                    cx.new(|_| ui_style::Hint {
                        text: tip.to_owned(),
                        theme: tip_theme.clone(),
                    })
                    .into()
                })
        };

        // Header bar (draggable titlebar)
        let header = div()
            .id("file-dialog-header")
            .w_full()
            .h(px(42.))
            .flex_none()
            .px(px(14.))
            .bg(rgb(header_bg))
            .border_b_1()
            .border_color(rgb(divider))
            .flex()
            .items_center()
            .gap(px(10.))
            .window_control_area(WindowControlArea::Drag)
            .child(
                div()
                    .size(px(24.))
                    .rounded(px(7.))
                    .bg(rgba((t.accent << 8) | 0x20))
                    .border_1()
                    .border_color(rgba((t.accent << 8) | 0x45))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui_style::glyph(Glyph::Folder, 13., t.accent)),
            )
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(t.font_size))
                    .text_color(rgb(t.text))
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .px(px(8.))
                    .py(px(2.))
                    .rounded(px(999.))
                    .bg(rgba((t.accent << 8) | 0x18))
                    .text_size(px((t.font_size - 2.0).max(11.)))
                    .text_color(rgb(t.accent))
                    .font_weight(FontWeight::MEDIUM)
                    .child(mode_badge),
            )
            .child(div().flex_1())
            .when(self.handoff.is_some(), |d| {
                d.child(
                    div()
                        .id("file-dialog-switch-system")
                        .h(px(26.))
                        .px(px(10.))
                        .rounded(px(radii.control))
                        .border_1()
                        .border_color(rgb(divider))
                        .bg(rgb(t.panel))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(px((t.font_size - 1.5).max(11.5)))
                        .text_color(rgb(t.muted))
                        .hover(move |s| s.bg(rgb(hover_bg)).text_color(rgb(t.text)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.switch_to_system_dialog(window, cx);
                        }))
                        .child("切回系统框"),
                )
            })
            .child(
                div()
                    .id("file-dialog-close")
                    .size(px(28.))
                    .rounded(px(radii.control))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(rgba(0xe8112328)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx)))
                    .child(ui_style::glyph(Glyph::Close, 12., t.muted)),
            );

        // Navigation + breadcrumbs + filter toolbar
        let segments = breadcrumb_segments(&self.current_dir);
        let breadcrumb_bar = if self.address_editing {
            div()
                .flex_1()
                .min_w_0()
                .h(px(30.))
                .child(self.address_input.clone())
                .into_any_element()
        } else {
            let mut crumbs = div()
                .id("file-dialog-breadcrumbs")
                .flex_1()
                .min_w_0()
                .h(px(30.))
                .px(px(8.))
                .rounded(px(radii.control))
                .border_1()
                .border_color(rgb(divider))
                .bg(rgb(t.canvas))
                .flex()
                .items_center()
                .gap(px(2.))
                .overflow_hidden()
                .cursor_text()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.begin_address_edit(window, cx);
                }));
            let total_seg = segments.len();
            let skip = total_seg.saturating_sub(5);
            if skip > 0 {
                crumbs = crumbs
                    .child(div().px(px(4.)).text_color(rgb(t.muted)).child("…"))
                    .child(ui_style::glyph(Glyph::ChevronRight, 10., t.muted));
            }
            for (idx, (label, path)) in segments.into_iter().skip(skip).enumerate() {
                if idx > 0 {
                    crumbs = crumbs.child(ui_style::glyph(Glyph::ChevronRight, 10., t.muted));
                }
                let target = path.clone();
                crumbs = crumbs.child(
                    div()
                        .id(("dialog-crumb", idx))
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .text_size(px((t.font_size - 0.5).max(12.)))
                        .text_color(rgb(t.text))
                        .hover(move |s| s.bg(rgb(hover_bg)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.navigate_to(target.clone(), true, cx);
                        }))
                        .child(label),
                );
            }
            crumbs.into_any_element()
        };

        let toolbar = div()
            .w_full()
            .h(px(44.))
            .flex_none()
            .px(px(12.))
            .bg(rgb(t.panel))
            .border_b_1()
            .border_color(rgb(divider))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                icon_btn("dialog-back", Glyph::Back, can_back, "后退")
                    .when(can_back, |d| d.on_click(cx.listener(|this, _, _, cx| this.go_back(cx)))),
            )
            .child(
                icon_btn("dialog-fwd", Glyph::Forward, can_forward, "前进")
                    .when(can_forward, |d| d.on_click(cx.listener(|this, _, _, cx| this.go_forward(cx)))),
            )
            .child(
                icon_btn("dialog-up", Glyph::Up, can_up, "上一级")
                    .when(can_up, |d| d.on_click(cx.listener(|this, _, _, cx| this.go_up(cx)))),
            )
            .child(
                icon_btn("dialog-refresh", Glyph::Refresh, true, "刷新")
                    .on_click(cx.listener(|this, _, _, cx| this.load_current_dir(cx))),
            )
            .child(breadcrumb_bar)
            .child(
                div()
                    .w(px(176.))
                    .flex_none()
                    .h(px(30.))
                    .child(self.filter_input.clone()),
            )
            .child(
                div()
                    .id("dialog-new-folder")
                    .h(px(30.))
                    .px(px(10.))
                    .rounded(px(radii.control))
                    .border_1()
                    .border_color(rgb(divider))
                    .bg(rgb(t.raised))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px((t.font_size - 1.0).max(11.5)))
                    .text_color(rgb(t.text))
                    .hover(move |s| s.bg(rgb(hover_bg)))
                    .on_click(cx.listener(|this, _, window, cx| this.begin_new_folder(window, cx)))
                    .child(ui_style::glyph(Glyph::NewFolder, 13., t.accent))
                    .child("新建"),
            );

        // Left quick-access rail
        let mut rail = div()
            .id("file-dialog-sidebar")
            .w(px(206.))
            .flex_none()
            .h_full()
            .min_h_0()
            .overflow_y_scroll()
            .bg(rgb(sidebar_bg))
            .border_r_1()
            .border_color(rgb(divider))
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(10.));

        let section_label = |label: &'static str| {
            div()
                .px(px(8.))
                .pb(px(3.))
                .text_size(px((t.font_size - 2.0).max(11.)))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(t.muted))
                .child(label)
        };

        let render_place_group = |title_lbl: &'static str,
                                  prefix: &'static str,
                                  items: &[QuickPlace],
                                  current_dir: &Path,
                                  cx: &mut Context<Self>| {
            let mut group = div().flex().flex_col().gap(px(2.)).child(section_label(title_lbl));
            for (idx, item) in items.iter().enumerate() {
                let active = current_dir
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&item.path.to_string_lossy());
                let target = item.path.clone();
                let icon_color = if active { t.accent } else { t.muted };
                group = group.child(
                    div()
                        .id((prefix, idx))
                        .w_full()
                        .h(px(30.))
                        .px(px(8.))
                        .rounded(px(radii.row.max(6.)))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .when(active, |d| d.bg(rgb(selected_bg)))
                        .when(!active, |d| d.hover(move |s| s.bg(rgb(hover_bg))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.navigate_to(target.clone(), true, cx);
                        }))
                        .child(ui_style::glyph(item.glyph, 13., icon_color))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px((t.font_size - 0.5).max(12.)))
                                .text_color(rgb(if active { t.accent } else { t.text }))
                                .font_weight(if active {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .child(item.label.clone()),
                        ),
                );
            }
            group
        };

        if !self.tabs.is_empty() {
            rail = rail.child(render_place_group(
                "当前打开的标签页",
                "dialog-tab",
                &self.tabs,
                &self.current_dir,
                cx,
            ));
        }
        if !self.common.is_empty() {
            rail = rail.child(render_place_group(
                "常用位置",
                "dialog-common",
                &self.common,
                &self.current_dir,
                cx,
            ));
        }
        if !self.pinned.is_empty() {
            rail = rail.child(render_place_group(
                "已固定文件夹",
                "dialog-pin",
                &self.pinned,
                &self.current_dir,
                cx,
            ));
        }
        if !self.drives.is_empty() {
            let mut drv_group = div().flex().flex_col().gap(px(3.)).child(section_label("此电脑"));
            for (idx, drv) in self.drives.iter().enumerate() {
                let active = self
                    .current_dir
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&drv.root.to_string_lossy());
                let target = drv.root.clone();
                let used_ratio = if drv.total_bytes > 0 {
                    ((drv.total_bytes.saturating_sub(drv.free_bytes)) as f32 / drv.total_bytes as f32)
                        .clamp(0.0, 1.0)
                } else {
                    0.0
                };
                drv_group = drv_group.child(
                    div()
                        .id(("dialog-drv", idx))
                        .w_full()
                        .px(px(8.))
                        .py(px(5.))
                        .rounded(px(radii.row.max(6.)))
                        .cursor_pointer()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .when(active, |d| d.bg(rgb(selected_bg)))
                        .when(!active, |d| d.hover(move |s| s.bg(rgb(hover_bg))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.navigate_to(target.clone(), true, cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .child(ui_style::glyph(Glyph::Files, 13., if active { t.accent } else { t.muted }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px((t.font_size - 0.5).max(12.)))
                                        .text_color(rgb(t.text))
                                        .child(drv.label.clone()),
                                ),
                        )
                        .when(drv.total_bytes > 0, |d| {
                            d.child(
                                div()
                                    .w_full()
                                    .h(px(3.))
                                    .rounded(px(2.))
                                    .bg(rgba((t.border << 8) | 0x90))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(used_ratio))
                                            .bg(rgb(if used_ratio > 0.9 { 0xd13438 } else { t.accent })),
                                    ),
                            )
                        }),
                );
            }
            rail = rail.child(drv_group);
        }

        // Right directory list
        let mut list_panel = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .bg(rgb(t.canvas))
            .flex()
            .flex_col();

        if self.new_folder_open {
            list_panel = list_panel.child(
                div()
                    .w_full()
                    .flex_none()
                    .px(px(12.))
                    .py(px(8.))
                    .bg(rgb(header_bg))
                    .border_b_1()
                    .border_color(rgb(divider))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(ui_style::glyph(Glyph::NewFolder, 14., t.accent))
                    .child(div().flex_1().h(px(30.)).child(self.new_folder_input.clone()))
                    .child(
                        div()
                            .id("dialog-nf-create")
                            .h(px(28.))
                            .px(px(12.))
                            .rounded(px(radii.control))
                            .bg(rgb(t.accent))
                            .text_color(rgb(0xffffff))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .text_size(px((t.font_size - 1.0).max(11.5)))
                            .on_click(cx.listener(|this, _, window, cx| this.create_new_folder(window, cx)))
                            .child("创建"),
                    )
                    .child(
                        div()
                            .id("dialog-nf-cancel")
                            .h(px(28.))
                            .px(px(10.))
                            .rounded(px(radii.control))
                            .border_1()
                            .border_color(rgb(divider))
                            .bg(rgb(t.raised))
                            .text_color(rgb(t.text))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .text_size(px((t.font_size - 1.0).max(11.5)))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.new_folder_open = false;
                                window.focus(&this.focus);
                                cx.notify();
                            }))
                            .child("取消"),
                    ),
            );
        }

        // Column header
        list_panel = list_panel.child(
            div()
                .w_full()
                .h(px(28.))
                .flex_none()
                .px(px(14.))
                .border_b_1()
                .border_color(rgb(divider))
                .bg(rgb(ui_style::blend(t.panel, t.canvas, 0.4)))
                .flex()
                .items_center()
                .text_size(px((t.font_size - 1.5).max(11.)))
                .text_color(rgb(t.muted))
                .child(div().flex_1().min_w_0().child("名称"))
                .child(div().w(px(130.)).flex_none().child("修改日期"))
                .child(div().w(px(76.)).flex_none().flex().justify_end().child("大小")),
        );

        let rows_view = if self.loading {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(t.muted))
                .child("正在读取目录…")
                .into_any_element()
        } else if let Some(err) = &self.error {
            div()
                .flex_1()
                .p(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(0xd13438))
                .child(err.clone())
                .into_any_element()
        } else if visible.is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(t.muted))
                .child(if matches!(self.mode, DialogMode::PickFolder) {
                    "当前位置没有子文件夹，可直接点击下方“选择文件夹”"
                } else {
                    "此文件夹为空，或没有匹配的筛选结果"
                })
                .into_any_element()
        } else {
            let mut scroll = div()
                .id("file-dialog-rows")
                .track_scroll(&self.scroll_handle)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(6.))
                .flex()
                .flex_col()
                .gap(px(2.));
            for row_idx in visible {
                let row = &self.rows[row_idx];
                let selected = self.selected_indices.contains(&row_idx);
                let size_text = if row.is_dir {
                    String::new()
                } else {
                    format_short_size(row.size)
                };
                let date_text = if row.modified_ms == 0 {
                    String::new()
                } else {
                    crate::columns::format_local_timestamp(row.modified_ms)
                };
                scroll = scroll.child(
                    div()
                        .id(("dialog-row", row_idx))
                        .w_full()
                        .h(px(32.))
                        .px(px(8.))
                        .rounded(px(radii.row.max(6.)))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .when(selected, |d| {
                            d.bg(rgb(selected_bg))
                                .border_1()
                                .border_color(rgba((t.accent << 8) | 0x55))
                        })
                        .when(!selected, |d| d.hover(move |s| s.bg(rgb(hover_bg))))
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.click_count() >= 2 {
                                this.activate_row(row_idx, window, cx);
                            } else {
                                this.select_row(row_idx, event.modifiers().control, cx);
                                window.focus(&this.focus);
                            }
                        }))
                        .child(ui_icons::bundled_file_icon(&row.name, row.is_dir, 18.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(t.font_size))
                                .text_color(rgb(t.text))
                                .font_weight(if selected {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .child(row.name.clone()),
                        )
                        .child(
                            div()
                                .w(px(130.))
                                .flex_none()
                                .truncate()
                                .text_size(px((t.font_size - 1.5).max(11.)))
                                .text_color(rgb(t.muted))
                                .child(date_text),
                        )
                        .child(
                            div()
                                .w(px(76.))
                                .flex_none()
                                .flex()
                                .justify_end()
                                .text_size(px((t.font_size - 1.5).max(11.)))
                                .text_color(rgb(t.muted))
                                .child(size_text),
                        ),
                );
            }
            scroll.into_any_element()
        };
        list_panel = list_panel.child(rows_view);

        // Footer bar
        let overwrite_warn = self.save_target_exists(cx);
        let summary_text = if let Some(hint) = &self.status_hint {
            hint.clone()
        } else {
            match &self.mode {
                DialogMode::PickFolder => {
                    let target = self
                        .selected_indices
                        .first()
                        .and_then(|&i| self.rows.get(i))
                        .filter(|r| r.is_dir)
                        .map(|r| r.path.as_path())
                        .unwrap_or(self.current_dir.as_path());
                    format!("目标：{}", target.display())
                }
                DialogMode::OpenFiles { .. } => {
                    let count = self
                        .selected_indices
                        .iter()
                        .filter(|&&i| self.rows.get(i).is_some_and(|r| !r.is_dir))
                        .count();
                    if count == 0 {
                        format!("当前目录：{}", self.current_dir.display())
                    } else if count == 1 {
                        let name = self.rows[self.selected_indices[0]].name.clone();
                        format!("已选择：{name}")
                    } else {
                        format!("已选择 {count} 个文件")
                    }
                }
                DialogMode::SaveFile { .. } => {
                    if overwrite_warn {
                        "提示：目标文件名已存在，确认后将覆盖原文件".to_owned()
                    } else {
                        format!("保存至：{}", self.current_dir.display())
                    }
                }
            }
        };

        let mut footer = div()
            .w_full()
            .flex_none()
            .px(px(14.))
            .py(px(10.))
            .bg(rgb(footer_bg))
            .border_t_1()
            .border_color(rgb(divider))
            .flex()
            .flex_col()
            .gap(px(8.));

        if matches!(self.mode, DialogMode::SaveFile { .. }) {
            footer = footer.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px((t.font_size - 0.5).max(12.)))
                            .text_color(rgb(t.muted))
                            .child("文件名："),
                    )
                    .child(div().flex_1().h(px(32.)).child(self.filename_input.clone())),
            );
        }

        footer = footer.child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px((t.font_size - 1.0).max(11.5)))
                        .text_color(rgb(if self.status_hint.is_some() || overwrite_warn {
                            0xc45a00
                        } else {
                            t.muted
                        }))
                        .child(summary_text),
                )
                .child(
                    div()
                        .id("dialog-cancel-btn")
                        .h(px(32.))
                        .px(px(16.))
                        .rounded(px(radii.control))
                        .border_1()
                        .border_color(rgb(divider))
                        .bg(rgb(t.raised))
                        .text_color(rgb(t.text))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .font_weight(FontWeight::MEDIUM)
                        .hover(move |s| s.bg(rgb(hover_bg)))
                        .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx)))
                        .child("取消"),
                )
                .child(
                    div()
                        .id("dialog-confirm-btn")
                        .h(px(32.))
                        .px(px(18.))
                        .rounded(px(radii.control))
                        .bg(rgb(t.accent))
                        .text_color(rgb(0xffffff))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .font_weight(FontWeight::SEMIBOLD)
                        .hover(|s| s.opacity(0.92))
                        .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx)))
                        .child(confirm_label),
                ),
        );

        div()
            .id("filesmate-file-dialog-root")
            .size_full()
            .bg(rgb(t.canvas))
            .text_color(rgb(t.text))
            .font(ui_style::font(&t))
            .text_size(px(t.font_size))
            .border_1()
            .border_color(rgb(divider))
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                let ctrl = event.keystroke.modifiers.control;
                let shift = event.keystroke.modifiers.shift;
                if key == "escape" {
                    if this.address_editing {
                        this.address_editing = false;
                        window.focus(&this.focus);
                        cx.notify();
                    } else if this.new_folder_open {
                        this.new_folder_open = false;
                        window.focus(&this.focus);
                        cx.notify();
                    } else {
                        this.cancel(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if ctrl && key == "l" {
                    this.begin_address_edit(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if ctrl && key == "f" {
                    let focus = this.filter_input.read(cx).focus.clone();
                    window.focus(&focus);
                    cx.stop_propagation();
                    return;
                }
                if ctrl && shift && key == "n" {
                    this.begin_new_folder(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if is_typing {
                    return;
                }
                match key {
                    "down" => {
                        this.move_selection(1, cx);
                        cx.stop_propagation();
                    }
                    "up" => {
                        this.move_selection(-1, cx);
                        cx.stop_propagation();
                    }
                    "backspace" => {
                        this.go_up(cx);
                        cx.stop_propagation();
                    }
                    "enter" => {
                        if let Some(&idx) = this.selected_indices.first() {
                            if this.rows.get(idx).is_some_and(|r| r.is_dir)
                                && !matches!(this.mode, DialogMode::PickFolder)
                            {
                                this.activate_row(idx, window, cx);
                            } else {
                                this.confirm(window, cx);
                            }
                        } else {
                            this.confirm(window, cx);
                        }
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }))
            .child(header)
            .child(toolbar)
            .child(div().flex_1().min_h_0().w_full().flex().child(rail).child(list_panel))
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn breadcrumb_segments_split_windows_paths_cleanly() {
        let segs = breadcrumb_segments(Path::new(r"C:\Users\6died\Projects"));
        assert_eq!(segs.len(), 4);
        assert_eq!(segs[0].0, "C:");
        assert_eq!(segs[3].0, "Projects");
        assert_eq!(segs[3].1, PathBuf::from(r"C:\Users\6died\Projects"));
    }

    #[::core::prelude::v1::test]
    fn formats_compact_human_sizes() {
        assert_eq!(format_short_size(512), "512 B");
        assert_eq!(format_short_size(2048), "2 KB");
        assert_eq!(format_short_size(3 * 1024 * 1024), "3.0 MB");
    }
}
