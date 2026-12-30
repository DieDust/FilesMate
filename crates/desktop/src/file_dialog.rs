//! Unified FilesMate native File / Folder / Save picker built directly on FilesMate's full native Browser.
//! Gives both internal pickers and third-party Windows dialog handoffs the complete FilesMate experience:
//! native sidebar (all pinned bookmarks, drives, tags, cloud), marquee box-selection, Details/Icons/Tiles/List
//! view switcher, resizable window & columns, breadcrumbs, live search, Preview Sidebar, Space Quick Preview,
//! live Windows file-type filter matching (always keeping folders visible), and bottom main-window tab teleport.
use crate::{Browser, CapturedAction, DirectoryCommand, input, semantic, ui_catalog::Glyph, ui_icons, ui_style};
use fm_contracts::{LocatedFile, ThemeSnapshot};
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::{format as localize, tr};
use fm_platform_windows::dialog_companion as win_companion;
use fm_platform_windows::dialog_companion::DialogFileFilter;
use gpui::{prelude::*, *};
use std::{
    collections::HashSet,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context as TaskContext, Poll, Waker},
    time::Duration,
};

#[cfg(windows)]
pub(crate) fn use_client_caption(hwnd: isize) -> Option<async_channel::Receiver<()>> {
    use windows::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                IsZoomed, NCCALCSIZE_PARAMS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
                SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_NCCALCSIZE, WM_NCDESTROY,
            },
        },
    };

    const PICKER_CAPTION: usize = 0x464d5043;

    unsafe extern "system" fn caption_frame(
        hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, id: usize, data: usize,
    ) -> LRESULT {
        let raw = hwnd.0 as isize;
        let finished = data as *mut async_channel::Sender<()>;
        match message {
            WM_ENTERSIZEMOVE => win_companion::set_picker_move_size(raw, true),
            WM_EXITSIZEMOVE => {
                win_companion::set_picker_move_size(raw, false);
                let _ = unsafe { (*finished).try_send(()) };
            }
            WM_NCDESTROY => {
                win_companion::set_picker_move_size(raw, false);
                let _ = unsafe { RemoveWindowSubclass(hwnd, Some(caption_frame), id) };
                drop(unsafe { Box::from_raw(finished) });
            }
            _ => {}
        }
        // The picker hosts native preview windows, so its renderer retains a
        // redirected HWND. Let GPUI handle its resize edges and let the custom
        // caption paint the one Win11 non-client strip above the content.
        if message == WM_NCCALCSIZE && wparam.0 != 0 && lparam.0 != 0 && !unsafe { IsZoomed(hwnd) }.as_bool() {
            let params = lparam.0 as *mut NCCALCSIZE_PARAMS;
            let top = unsafe { (*params).rgrc[0].top };
            let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
            if result.0 == 0 {
                unsafe { (*params).rgrc[0].top = top; }
            }
            return result;
        }
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }

    if hwnd == 0 { return None; }
    let hwnd = HWND(hwnd as *mut _);
    let (send, receive) = async_channel::bounded(1);
    let finished = Box::into_raw(Box::new(send));
    // The subclass owns the sender until WM_NCDESTROY.
    unsafe {
        if !SetWindowSubclass(hwnd, Some(caption_frame), PICKER_CAPTION, finished as usize).as_bool() {
            drop(Box::from_raw(finished));
            return None;
        }
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0,
            SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER);
    }
    Some(receive)
}

#[derive(Clone, Debug)]
pub(crate) struct Canceled;

impl std::fmt::Display for Canceled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr("已取消选择"))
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
    source: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
}

impl Global for OpenTabsRegistry {}

/// Keep a live, deduplicated snapshot of directories currently open in FilesMate main Browser tabs.
/// Used by both the native-Browser File Picker header pills and the external Companion Dock Bar.
pub(crate) fn sync_open_tab_directories<'a>(
    dirs: impl Iterator<Item = &'a std::path::Path> + Clone, cx: &mut App,
) {
    if cx.try_global::<OpenTabsRegistry>().is_some_and(|registry| {
        dirs.clone().map(|dir| dir.as_os_str()).eq(registry.source.iter().map(|p| p.as_os_str()))
    }) { return; }
    let source: Vec<_> = dirs.map(std::path::Path::to_owned).collect();
    let mut seen = HashSet::new();
    let dirs = source.iter().filter(|dir| seen.insert(dir.to_string_lossy().to_ascii_lowercase()))
        .cloned().collect();
    cx.set_global(OpenTabsRegistry { source, dirs });
}

pub(crate) fn open_tab_directories(cx: &App) -> Vec<PathBuf> {
    cx.try_global::<OpenTabsRegistry>()
        .map(|g| g.dirs.clone())
        .unwrap_or_default()
}

#[derive(Clone, Debug)]
pub(crate) enum DialogMode {
    PickFolder,
    OpenFiles { multiple: bool, allow_directories: bool },
    SaveFile { suggested_name: String },
}

impl DialogMode {
    fn file_patterns(&self, filter: Option<&DialogFileFilter>) -> Vec<String> {
        // A separator cannot match a basename. Both the SQL and native search
        // projections retain directories regardless of the filename glob.
        if matches!(self, Self::PickFolder) { return vec!["/".into()]; }
        filter.map(|f| f.patterns.clone()).unwrap_or_default()
    }
}

#[derive(Clone, Debug)]
pub(crate) enum HandoffOutcome {
    Selected { paths: Vec<PathBuf>, native_index: Option<usize> },
    Save { path: PathBuf, file_type: win_companion::SaveDialogType },
    SwitchToSystem { native_index: Option<usize>, filename: Option<String> },
    Canceled,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ExternalHandoff {
    pub target_hwnd: isize,
    pub target_pid: u32,
    pub target_rect: fm_platform_windows::dialog_companion::DialogRect,
}

pub(crate) enum ReplySlot {
    Paths(Option<DialogSender<Vec<PathBuf>>>),
    SinglePath(Option<DialogSender<PathBuf>>),
    Handoff(Option<DialogSender<HandoffOutcome>>),
}

impl ReplySlot {
    fn resolve_paths(&mut self, paths: Option<Vec<PathBuf>>, native_index: Option<usize>) {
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
                        Some(paths) if !paths.is_empty() => HandoffOutcome::Selected { paths, native_index },
                        _ => HandoffOutcome::Canceled,
                    };
                    tx.send(Ok(Some(outcome)));
                }
            }
        }
    }

    fn resolve_save(&mut self, path: PathBuf, file_type: win_companion::SaveDialogType) {
        match self {
            Self::Handoff(slot) => {
                if let Some(tx) = slot.take() {
                    tx.send(Ok(Some(HandoffOutcome::Save { path, file_type })));
                }
            }
            _ => self.resolve_paths(Some(vec![path]), None),
        }
    }

    fn switch_to_system(&mut self, native_index: Option<usize>, filename: Option<String>) {
        if let Self::Handoff(slot) = self
            && let Some(tx) = slot.take()
        {
            tx.send(Ok(Some(HandoffOutcome::SwitchToSystem { native_index, filename })));
        }
    }

    pub(crate) fn cancel(&mut self) {
        self.resolve_paths(None, None);
    }
}

pub(crate) struct PickerInit {
    pub title: String,
    pub mode: DialogMode,
    pub handoff: Option<ExternalHandoff>,
    pub filters: Vec<DialogFileFilter>,
    pub active_filter: usize,
    pub reply: ReplySlot,
}

mod app_options;

pub(crate) struct PickerSession {
    options: app_options::Panel,
    pub title: String,
    pub mode: DialogMode,
    pub handoff: Option<ExternalHandoff>,
    pub filters: Vec<DialogFileFilter>,
    pub active_filter: usize,
    pub filter_menu_open: bool,
    pub filter_user_changed: bool,
    pub user_navigated: bool,
    late_directory: Option<PathBuf>,
    pub tabs_scroll: ScrollHandle,
    pub save_input: Entity<input::Input>,
    pub reply: ReplySlot,
    pub notice: Option<String>,
    pub last_synced_primary: Option<PathBuf>,
    pub pending_save_focus: bool,
    checked_overwrite: Option<(PathBuf, u64, bool)>,
    overwrite_task: Option<Task<()>>,
    _save_sub: Subscription,
    _save_observe: Subscription,
}

impl PickerSession {
    pub(crate) fn new(
        init: PickerInit,
        theme: Entity<ThemeSnapshot>,
        cx: &mut Context<Browser>,
    ) -> Self {
        let suggested = match &init.mode {
            DialogMode::SaveFile { suggested_name } => sanitize_filename(suggested_name),
            _ => String::new(),
        };
        let is_save = matches!(init.mode, DialogMode::SaveFile { .. });
        let save_input = cx.new(|cx| {
            let mut inp = input::Input::new(tr("输入保存文件名…"), theme, cx);
            inp.chrome = false;
            inp.role = input::InputRole::ChromeField;
            if !suggested.is_empty() {
                let len = suggested.len();
                inp.buffer.text = suggested;
                inp.buffer.selection = 0..len;
                inp.buffer.anchor = 0;
            }
            inp
        });
        let save_sub = cx.subscribe(&save_input, |browser, _, _: &input::Submitted, cx| {
            browser.picker_submit_save(None, cx);
        });
        let save_observe = cx.observe(&save_input, |browser, _, cx| {
            if let Some(session) = browser.picker_session.as_mut() {
                session.notice = None;
            }
            cx.notify();
        });
        let active_filter = if init.filters.is_empty() {
            0
        } else {
            init.active_filter.min(init.filters.len() - 1)
        };
        Self {
            title: init.title,
            options: app_options::Panel::start(init.handoff, cx),
            mode: init.mode,
            handoff: init.handoff,
            filters: init.filters,
            active_filter,
            filter_menu_open: false,
            filter_user_changed: false,
            user_navigated: false,
            late_directory: None,
            tabs_scroll: ScrollHandle::new(),
            save_input,
            reply: init.reply,
            notice: None,
            last_synced_primary: None,
            pending_save_focus: is_save,
            checked_overwrite: None,
            overwrite_task: None,
            _save_sub: save_sub,
            _save_observe: save_observe,
        }
    }

    pub(crate) fn active_patterns(&self) -> Vec<String> {
        self.mode.file_patterns(self.filters.get(self.active_filter))
    }

    fn resolve_paths(&mut self, paths: Vec<PathBuf>) {
        let native_index = self.changed_native_filter();
        self.reply.resolve_paths(Some(paths), native_index);
    }

    fn changed_native_filter(&self) -> Option<usize> {
        self.filters.get(self.active_filter)
            .filter(|_| self.filter_user_changed)
            .and_then(|filter| filter.native_index)
    }

    fn overwrite_exists(
        &mut self,
        target: PathBuf,
        revision: u64,
        moving: bool,
        cx: &mut Context<Browser>,
    ) -> bool {
        if let Some((path, checked_revision, exists)) = &self.checked_overwrite
            && path == &target
            && *checked_revision == revision
        {
            return *exists;
        }
        if !moving && self.overwrite_task.is_none() {
            let executor = cx.background_executor().clone();
            let timer = executor.timer(Duration::from_millis(125));
            let result = executor.spawn(async move {
                timer.await;
                let exists = target.is_file();
                (target, revision, exists)
            });
            self.overwrite_task = Some(cx.spawn(async move |browser, cx| {
                let result = result.await;
                let _ = browser.update(cx, |browser, cx| {
                    if let Some(session) = browser.picker_session.as_mut() {
                        session.checked_overwrite = Some(result);
                        session.overwrite_task = None;
                        cx.notify();
                    }
                });
            }));
        }
        false
    }
}

fn default_start_directory(cx: &App) -> PathBuf {
    if let Some(tab_dir) = open_tab_directories(cx).into_iter().find(|p| p.is_dir()) {
        return tab_dir;
    }
    if let Some(home) = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
    {
        return home;
    }
    PathBuf::from("C:\\")
}

pub(crate) fn sanitize_filename(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|&c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
        .collect::<String>()
        .trim()
        .to_owned()
}

fn save_filename(raw: &str) -> String {
    let name = sanitize_filename(raw);
    if matches!(name.as_str(), "." | "..") { String::new() } else { name }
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
            DialogMode::PickFolder => tr("选择文件夹").to_owned(),
            DialogMode::OpenFiles { .. } => tr("打开文件").to_owned(),
            DialogMode::SaveFile { .. } => tr("另存为").to_owned(),
        });
    open_dialog_window(title, mode, initial_dir, Vec::new(), 0, ReplySlot::Paths(Some(tx)), None, cx);
    rx
}

pub(crate) fn prompt_for_executable(cx: &mut App) -> DialogReply<Vec<PathBuf>> {
    let (tx, rx) = reply_pair::<Vec<PathBuf>>();
    open_dialog_window(
        tr("compat.browse").to_owned(),
        DialogMode::OpenFiles { multiple: false, allow_directories: false },
        None,
        vec![DialogFileFilter {
            label: tr("compat.exe").to_owned(),
            patterns: vec!["*.exe".into()],
            native_index: None,
        }],
        0, ReplySlot::Paths(Some(tx)), None, cx,
    );
    rx
}

pub(crate) fn prompt_for_new_path(
    directory: &Path,
    suggested_name: Option<&str>,
    cx: &mut App,
) -> DialogReply<PathBuf> {
    let (tx, rx) = reply_pair::<PathBuf>();
    let suggested = suggested_name.unwrap_or(tr("未命名文件")).to_owned();
    let initial = if directory.is_dir() {
        Some(directory.to_path_buf())
    } else {
        None
    };
    open_dialog_window(
        tr("另存为").to_owned(),
        DialogMode::SaveFile {
            suggested_name: suggested,
        },
        initial,
        Vec::new(),
        0,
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
    filters: Vec<DialogFileFilter>,
    active_filter: usize,
    handoff: ExternalHandoff,
    cx: &mut App,
) -> (DialogReply<HandoffOutcome>, Option<WindowHandle<Browser>>) {
    let (tx, rx) = reply_pair::<HandoffOutcome>();
    let mode = if pick_folder {
        DialogMode::PickFolder
    } else {
        DialogMode::OpenFiles {
            multiple,
            allow_directories: false,
        }
    };
    let handle = open_dialog_window(
        title,
        mode,
        initial_dir,
        filters,
        active_filter,
        ReplySlot::Handoff(Some(tx)),
        Some(handoff),
        cx,
    );
    (rx, handle)
}

pub(crate) fn prompt_handoff_save(
    title: String,
    initial_dir: Option<PathBuf>,
    suggested_name: Option<String>,
    filters: Vec<DialogFileFilter>,
    active_filter: usize,
    handoff: ExternalHandoff,
    cx: &mut App,
) -> (DialogReply<HandoffOutcome>, Option<WindowHandle<Browser>>) {
    let (tx, rx) = reply_pair::<HandoffOutcome>();
    let suggested = suggested_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| tr("未命名文件").to_owned());
    let handle = open_dialog_window(
        title,
        DialogMode::SaveFile {
            suggested_name: suggested,
        },
        initial_dir,
        filters,
        active_filter,
        ReplySlot::Handoff(Some(tx)),
        Some(handoff),
        cx,
    );
    (rx, handle)
}

fn open_dialog_window(
    title: String,
    mode: DialogMode,
    initial_dir: Option<PathBuf>,
    filters: Vec<DialogFileFilter>,
    active_filter: usize,
    mut reply: ReplySlot,
    handoff: Option<ExternalHandoff>,
    cx: &mut App,
) -> Option<WindowHandle<Browser>> {
    let start_dir = initial_dir
        .filter(|dir| handoff.is_some() && dir.is_absolute() || handoff.is_none() && dir.is_dir())
        .unwrap_or_else(|| default_start_directory(cx));
    let init = PickerInit {
        title,
        mode,
        handoff,
        filters,
        active_filter,
        reply: std::mem::replace(&mut reply, ReplySlot::Handoff(None)),
    };
    crate::open_picker_browser(start_dir, init, cx)
}

impl Browser {
    pub(crate) fn is_picker(&self) -> bool {
        self.picker_session.is_some()
    }

    pub(crate) fn picker_active_file_patterns(&self) -> Vec<String> {
        self.picker_session
            .as_ref()
            .map(PickerSession::active_patterns)
            .unwrap_or_default()
    }

    pub(crate) fn picker_dismiss_filter_menu(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(session) = self.picker_session.as_mut() {
            if session.filter_menu_open {
                session.filter_menu_open = false;
                cx.notify();
                return true;
            }
        }
        false
    }

    fn picker_push_options_to_active_tab(&mut self, patterns: Vec<String>, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            if tab.options.allowed_file_patterns == patterns {
                return;
            }
            tab.options.allowed_file_patterns = patterns;
            let options = tab.options.clone();
            if let Some(ticket) = tab.directory_ticket {
                tab.query_generation = tab.query_generation.wrapping_add(1);
                let query_generation = tab.query_generation;
                let _ = self.send_directory_command(
                    DirectoryCommand::Options {
                        ticket,
                        options,
                        query_generation,
                    },
                    cx,
                );
            }
        }
    }

    pub(crate) fn picker_select_filter(&mut self, index: usize, cx: &mut Context<Self>) {
        let patterns = {
            let Some(session) = self.picker_session.as_mut() else {
                return;
            };
            if index >= session.filters.len() {
                return;
            }
            session.filter_menu_open = false;
            if matches!(session.mode, DialogMode::SaveFile { .. }) {
                let input = session.save_input.clone();
                let name = save_filename(&input.read(cx).buffer.text);
                if let Some(name) = win_companion::filename_for_save_type(
                    &name, session.filters.get(session.active_filter), &session.filters[index],
                ) {
                    input.update(cx, |input, cx| {
                        let end = name.len();
                        input.buffer.text = name;
                        input.buffer.selection = end..end;
                        input.buffer.anchor = end;
                        cx.notify();
                    });
                }
            }
            if session.active_filter == index {
                cx.notify();
                return;
            }
            session.active_filter = index;
            session.filter_user_changed = true;
            session.notice = None;
            session.active_patterns()
        };
        self.picker_push_options_to_active_tab(patterns, cx);
        cx.notify();
    }

    /// Receive late-mounted COM filter ComboBox entries or initial directory right after pre-show attach.
    pub(crate) fn picker_apply_late_dialog_update(
        &mut self,
        filters: Vec<DialogFileFilter>,
        active_filter_index: usize,
        current_dir: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let mut new_patterns: Option<Vec<String>> = None;
        let mut late_dir: Option<PathBuf> = None;
        if let Some(session) = self.picker_session.as_mut() {
            if !session.filter_user_changed && session.filters.is_empty() && !filters.is_empty() {
                let idx = active_filter_index.min(filters.len() - 1);
                session.filters = filters;
                session.active_filter = idx;
                new_patterns = Some(session.active_patterns());
            }
            if !session.user_navigated
                && let Some(dir) = current_dir.filter(|path| path.is_absolute())
            {
                let cur = self.tabs.get(self.active).map(|t| &t.session.directory);
                if session.late_directory.as_ref() != Some(&dir)
                    && cur.is_some_and(|c| !c.to_string_lossy().eq_ignore_ascii_case(&dir.to_string_lossy()))
                {
                    session.late_directory = Some(dir.clone());
                    late_dir = Some(dir);
                }
            }
        }
        if let Some(patterns) = new_patterns {
            self.picker_push_options_to_active_tab(patterns, cx);
            cx.notify();
        }
        if let Some(dir) = late_dir {
            let readable = cx.background_executor().spawn(async move { dir.is_dir().then_some(dir) });
            cx.spawn(async move |browser, cx| {
                let Some(dir) = readable.await else { return; };
                let _ = browser.update(cx, |browser, cx| {
                    if browser.picker_session.as_ref().is_some_and(|session|
                        !session.user_navigated && session.late_directory.as_ref() == Some(&dir))
                    {
                        browser.navigate(dir, cx);
                    }
                });
            }).detach();
        }
    }

    // Never return a fallback (such as the user profile) for an empty,
    // virtual or stale view. Avoid synchronous directory probes during paint.
    fn picker_current_dir(&self) -> Option<&Path> {
        let tab = self.tabs.get(self.active)?;
        (tab.kind == crate::TabKind::Directory && tab.directory_projection_current()
            && !matches!(self.tags.mode, crate::host_tags::Mode::Results(_))
            && tab.session.directory.is_absolute()).then_some(tab.session.directory.as_path())
    }

    fn picker_notice(&mut self, message: &'static str, cx: &mut Context<Self>) {
        if let Some(session) = self.picker_session.as_mut() {
            session.notice = Some(tr(message).to_owned());
        }
        cx.notify();
    }

    fn picker_close_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(preview) = self.quick_preview.borrow_mut().take() {
            let _ = preview.update(cx, |_, window, _| {
                window.remove_window();
            });
        }
    }

    fn picker_close_self(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        self.picker_close_preview(cx);
        if let Some(handoff) = self.picker_session.as_ref().and_then(|session| session.handoff) {
            win_companion::mark_system_mode(handoff.target_hwnd);
            win_companion::return_picker_focus(
                self.native_handle,
                handoff.target_hwnd,
                handoff.target_pid,
            );
        }
        if let Some(w) = window {
            w.remove_window();
        } else if let Some(handle) = self.session_window {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
    }

    pub(crate) fn picker_cancel(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if let Some(session) = self.picker_session.as_mut() {
            session.reply.cancel();
        }
        self.picker_close_self(window, cx);
    }

    pub(crate) fn picker_switch_to_system(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.picker_session.as_mut() {
            let filename = matches!(session.mode, DialogMode::SaveFile { .. })
                .then(|| save_filename(&session.save_input.read(cx).buffer.text));
            let native_index = filename.as_ref()
                .and_then(|name| win_companion::save_dialog_type(&session.filters, session.active_filter, name).native_index)
                .or_else(|| session.changed_native_filter());
            session.reply.switch_to_system(native_index, filename);
        }
        self.picker_close_self(Some(window), cx);
    }

    /// Intercept double-click or Enter (`SystemCommand::Open`) inside Picker mode:
    /// folders navigate normally inside FilesMate; files confirm Open or prefill Save name.
    pub(crate) fn picker_handle_open(&mut self, files: Vec<LocatedFile>, cx: &mut Context<Self>) {
        if self.picker_options_unconfirmed() { return; }
        if files.is_empty() {
            return;
        }
        if files.len() == 1 && files[0].path.is_dir() {
            let dir = files[0].path.clone();
            self.navigate(dir, cx);
            return;
        }
        let Some(mode) = self.picker_session.as_ref().map(|s| s.mode.clone()) else {
            return;
        };
        match mode {
            DialogMode::PickFolder => {
                // Only folders navigate on double-click; clicking the CTA confirms the folder.
            }
            DialogMode::OpenFiles {
                multiple,
                allow_directories,
            } => {
                let mut picked: Vec<PathBuf> = files
                    .into_iter()
                    .map(|f| f.path)
                    .filter(|p| allow_directories || !p.is_dir())
                    .collect();
                if picked.is_empty() {
                    return;
                }
                if !multiple {
                    picked.truncate(1);
                }
                let is_handoff = self.picker_session.as_ref().is_some_and(|s| s.handoff.is_some());
                if is_handoff && picked.len() > 1 {
                    let first_parent = picked[0].parent();
                    if !picked.iter().all(|p| p.parent() == first_parent) {
                        if let Some(session) = self.picker_session.as_mut() {
                            session.notice = Some(tr("系统文件框一次仅支持多选同一文件夹内的文件，请取消跨目录选择").into());
                        }
                        cx.notify();
                        return;
                    }
                }
                if let Some(session) = self.picker_session.as_mut() {
                    session.resolve_paths(picked);
                }
                self.picker_close_self(None, cx);
            }
            DialogMode::SaveFile { .. } => {
                if let Some(name) = files[0]
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|n| !n.is_empty())
                {
                    if let Some(session) = self.picker_session.as_ref() {
                        let inp = session.save_input.clone();
                        inp.update(cx, |i, cx| {
                            let len = name.len();
                            i.buffer.text = name;
                            i.buffer.selection = 0..len;
                            i.buffer.anchor = 0;
                            cx.notify();
                        });
                    }
                }
            }
        }
    }

    /// Receive captured multi-selection (including marquee box-selection!) after clicking the Confirm CTA.
    pub(crate) fn picker_confirm_captured(&mut self, files: Vec<LocatedFile>, cx: &mut Context<Self>) {
        if self.picker_options_unconfirmed() { return; }
        let Some(mode) = self.picker_session.as_ref().map(|s| s.mode.clone()) else {
            return;
        };
        match mode {
            DialogMode::PickFolder => {
                let [chosen] = files.as_slice() else {
                    self.picker_notice("请选择一个文件夹", cx);
                    return;
                };
                if !chosen.path.is_dir() {
                    self.picker_notice("请选择一个可用的文件夹", cx);
                    return;
                }
                if let Some(session) = self.picker_session.as_mut() {
                    session.resolve_paths(vec![chosen.path.clone()]);
                }
                self.picker_close_self(None, cx);
            }
            DialogMode::OpenFiles {
                multiple,
                allow_directories,
            } => {
                if files.len() == 1 && files[0].path.is_dir() && !allow_directories {
                    let dir = files[0].path.clone();
                    self.navigate(dir, cx);
                    return;
                }
                let mut picked: Vec<PathBuf> = files
                    .into_iter()
                    .map(|f| f.path)
                    .filter(|p| allow_directories || !p.is_dir())
                    .collect();
                if picked.is_empty() {
                    if let Some(session) = self.picker_session.as_mut() {
                        session.notice = Some(tr("当前仅选中了文件夹，请双击进入或勾选具体文件").into());
                    }
                    cx.notify();
                    return;
                }
                if !multiple {
                    picked.truncate(1);
                }
                let is_handoff = self.picker_session.as_ref().is_some_and(|s| s.handoff.is_some());
                if is_handoff && picked.len() > 1 {
                    let first_parent = picked[0].parent();
                    if !picked.iter().all(|p| p.parent() == first_parent) {
                        if let Some(session) = self.picker_session.as_mut() {
                            session.notice = Some(tr("系统文件框一次仅支持多选同一文件夹内的文件，请取消跨目录选择").into());
                        }
                        cx.notify();
                        return;
                    }
                }
                if let Some(session) = self.picker_session.as_mut() {
                    session.resolve_paths(picked);
                }
                self.picker_close_self(None, cx);
            }
            DialogMode::SaveFile { .. } => {
                self.picker_submit_save(None, cx);
            }
        }
    }

    fn picker_submit_save(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if self.picker_options_unconfirmed() { return; }
        let Some(dir) = self.picker_current_dir().filter(|p| p.is_dir()).map(Path::to_owned) else {
            self.picker_notice("请选择一个可用的文件夹", cx);
            return;
        };
        let Some(session) = self.picker_session.as_mut() else {
            return;
        };
        let name = save_filename(&session.save_input.read(cx).buffer.text);
        if name.is_empty() {
            session.notice = Some(tr("请输入有效的文件名").into());
            if let Some(window) = window {
                window.focus(&session.save_input.read(cx).focus);
            }
            cx.notify();
            return;
        }
        let file_type = win_companion::save_dialog_type(&session.filters, session.active_filter, &name);
        session.reply.resolve_save(dir.join(name), file_type);
        self.picker_close_self(window, cx);
    }

    pub(crate) fn picker_trigger_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker_options_unconfirmed() { return; }
        let Some(mode) = self.picker_session.as_ref().map(|s| s.mode.clone()) else {
            return;
        };
        if let Some(session) = self.picker_session.as_mut() {
            session.notice = None;
        }
        match mode {
            DialogMode::SaveFile { .. } => {
                self.picker_submit_save(Some(window), cx);
            }
            DialogMode::PickFolder => {
                if matches!(self.tags.mode, crate::host_tags::Mode::Results(_)) {
                    self.picker_confirm_captured(self.tags.selected_result_files(), cx);
                    return;
                }
                let tab = &self.tabs[self.active];
                match tab.view.as_ref().filter(|_| tab.directory_projection_current()).map(|v| v.selected) {
                    Some(1) => self.capture_action(CapturedAction::PickerConfirm, cx),
                    Some(0) if !self.selection_intent_pending() => {
                        let Some(dir) = self.picker_current_dir().filter(|p| p.is_dir()).map(Path::to_owned) else {
                            self.picker_notice("请选择一个可用的文件夹", cx);
                            return;
                        };
                        if let Some(session) = self.picker_session.as_mut() {
                            session.resolve_paths(vec![dir]);
                        }
                        self.picker_close_self(Some(window), cx);
                    }
                    _ => self.picker_notice("请选择一个文件夹", cx),
                }
            }
            DialogMode::OpenFiles { .. } => {
                if matches!(self.tags.mode, crate::host_tags::Mode::Results(_)) {
                    let tag_files = self.tags.selected_result_files();
                    if tag_files.is_empty() {
                        if let Some(session) = self.picker_session.as_mut() {
                            session.notice = Some(tr("请先点击选择要打开的文件").into());
                        }
                        cx.notify();
                        return;
                    }
                    self.picker_confirm_captured(tag_files, cx);
                    return;
                }
                let selected_count = self
                    .tabs
                    .get(self.active)
                    .and_then(|t| t.view.as_ref())
                    .map(|v| v.selected)
                    .unwrap_or(0);
                if selected_count == 0 {
                    if let Some(session) = self.picker_session.as_mut() {
                        session.notice = Some(tr("请先点击或框选要打开的文件").into());
                    }
                    cx.notify();
                    return;
                }
                self.capture_action(CapturedAction::PickerConfirm, cx);
            }
        }
    }

    /// Auto-sync Save filename input when the user clicks an existing file in the directory list.
    pub(crate) fn picker_sync_selection(&mut self, cx: &mut Context<Self>) {
        let is_save = self
            .picker_session
            .as_ref()
            .is_some_and(|s| matches!(s.mode, DialogMode::SaveFile { .. }));
        if !is_save {
            return;
        }
        let primary_path = self
            .tabs
            .get(self.active)
            .and_then(|t| t.view.as_ref())
            .and_then(|v| v.primary.as_ref())
            .filter(|(_, entry)| !entry.is_dir)
            .map(|(_, entry)| entry.file.path.clone());
        let Some(path) = primary_path else {
            return;
        };
        let changed = self
            .picker_session
            .as_ref()
            .is_some_and(|s| s.last_synced_primary.as_ref() != Some(&path));
        if !changed {
            return;
        }
        if let Some(session) = self.picker_session.as_mut() {
            session.last_synced_primary = Some(path.clone());
            if let Some(name) = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.is_empty())
            {
                let inp = session.save_input.clone();
                inp.update(cx, |i, cx| {
                    let len = name.len();
                    i.buffer.text = name;
                    i.buffer.selection = len..len;
                    i.buffer.anchor = len;
                    cx.notify();
                });
            }
        }
    }

    pub(crate) fn render_picker_header(
        &mut self,
        t: &ThemeSnapshot,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(session) = self.picker_session.as_ref() else {
            return div().into_any_element();
        };
        let title = session.title.clone();
        let has_handoff = session.handoff.is_some();
        let radii = ui_style::CornerRadii::new(t);
        let switch_bg = ui_style::blend(t.border, t.panel, 0.35);
        let switch_hover = ui_style::blend(t.accent, t.panel, 0.16);
        let controls = self.render_window_controls(frame, cx);

        div()
            .id("filesmate-picker-header")
            .h(px(40.))
            .w_full()
            .flex_none()
            .pl(px(12.))
            .pr(px(4.))
            .bg(ui_style::browser_frame(t))
            .border_b_1()
            .border_color(rgb(t.border))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .window_control_area(WindowControlArea::Drag)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(ui_icons::brand(18.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(13.5))
                            .text_color(rgb(t.text))
                            .child(title),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(has_handoff, |d| {
                        let tip_theme = t.clone();
                        d.child(semantic::element(
                            div()
                                .id("picker-switch-system")
                                .occlude()
                                .h(px(26.))
                                .px(px(10.))
                                .rounded(px(radii.control.max(6.)))
                                .border_1()
                                .border_color(rgba((t.border << 8) | 0x99))
                                .bg(rgb(switch_bg))
                                .cursor_pointer()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(t.text))
                                .hover(move |s| s.bg(rgb(switch_hover)))
                                .tooltip(move |_, cx| {
                                    cx.new(|_| ui_style::Hint {
                                        text: tr("切换回 Windows 原生系统对话框（并停靠目录快跳条）").into(),
                                        theme: tip_theme.clone(),
                                    })
                                    .into()
                                })
                                .on_click(cx.listener(|browser, _, window, cx| {
                                    browser.picker_switch_to_system(window, cx);
                                }))
                                .child(ui_style::glyph(Glyph::Refresh, 11.5, t.muted))
                                .child(tr("切回系统框")),
                            9_410_003, 1, Role::Button, tr("切回系统框"),
                            Some(semantic::Route::PickerUseWindows), None, frame,
                        ))
                    })
                    .child(controls),
            )
            .into_any_element()
    }

    fn render_picker_tab_strip(
        &self,
        t: &ThemeSnapshot,
        scroll: ScrollHandle,
        open_tabs: Vec<PathBuf>,
        current_key: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if open_tabs.is_empty() {
            return div().flex_1().min_w_0().into_any_element();
        }
        let radii = ui_style::CornerRadii::new(t);
        let hover_bg = ui_style::blend(t.accent, t.panel, 0.14);
        let wheel_scroll = scroll.clone();

        let mut track = div()
            .id("picker-footer-tabs-track")
            .flex_1()
            .min_w_0()
            .h(px(30.))
            .overflow_x_scroll()
            .track_scroll(&scroll)
            .on_scroll_wheel(move |event, window, cx| {
                let delta = event.delta.pixel_delta(px(36.));
                let step = if f32::from(delta.x).abs() > 0.1 {
                    f32::from(delta.x)
                } else {
                    f32::from(delta.y)
                };
                let max_x = f32::from(wheel_scroll.max_offset().width).max(0.);
                if max_x > 0. {
                    let next = (-f32::from(wheel_scroll.offset().x) - step).clamp(0., max_x);
                    wheel_scroll.set_offset(point(px(-next), px(0.)));
                    window.refresh();
                    cx.stop_propagation();
                }
            })
            .flex()
            .items_center()
            .gap(px(5.));

        for (idx, dir) in open_tabs.into_iter().enumerate() {
            let key = dir.to_string_lossy().to_ascii_lowercase();
            let active = key == current_key;
            let name = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| dir.display().to_string());
            let tip_text = format!(
                "{}\n{}",
                tr("转到主窗口标签的文件夹"),
                dir.display()
            );
            let tip_theme = t.clone();
            let target = dir.clone();
            track = track.child(
                div()
                    .id(("picker-open-tab", idx))
                    .h(px(26.))
                    .px(px(9.))
                    .max_w(px(190.))
                    .rounded(px(radii.control.max(6.)))
                    .border_1()
                    .border_color(if active {
                        rgba((t.accent << 8) | 0x60)
                    } else {
                        rgba((t.border << 8) | 0x85)
                    })
                    .bg(if active {
                        rgba((t.accent << 8) | 0x1a)
                    } else {
                        rgb(t.panel).into()
                    })
                    .cursor_pointer()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(12.))
                    .font_weight(if active {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if active { t.accent } else { t.text }))
                    .hover(move |s| s.bg(rgb(hover_bg)))
                    .tooltip(move |_, cx| {
                        cx.new(|_| ui_style::Hint {
                            text: tip_text.clone(),
                            theme: tip_theme.clone(),
                        })
                        .into()
                    })
                    .on_click(cx.listener(move |browser, _, _, cx| {
                        if let Some(session) = browser.picker_session.as_mut() {
                            session.user_navigated = true;
                            session.filter_menu_open = false;
                        }
                        browser.navigate(target.clone(), cx);
                    }))
                    .child(ui_style::glyph(
                        Glyph::Folder,
                        11.5,
                        if active { t.accent } else { t.muted },
                    ))
                    .child(div().min_w_0().truncate().child(name)),
            );
        }

        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.5))
                    .text_color(rgb(t.muted))
                    .child(tr("主窗口标签")),
            )
            .child(track)
            .into_any_element()
    }

    fn render_picker_filter_control(
        &self,
        t: &ThemeSnapshot,
        filters: &[DialogFileFilter],
        active_filter: usize,
        menu_open: bool,
        is_save: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if filters.is_empty() {
            return None;
        }
        let radii = ui_style::CornerRadii::new(t);
        let hover_bg = ui_style::blend(t.accent, t.panel, 0.14);
        let border = rgb(t.border);
        let active_label = filters
            .get(active_filter)
            .map(|f| f.label.clone())
            .unwrap_or_else(|| tr("所有文件 (*.*)").to_owned());
        let tip_label = active_label.clone();
        let tip_theme = t.clone();
        let control_label = tr(if is_save { "保存类型" } else { "文件筛选" });

        let trigger = div()
            .id("picker-filter-trigger")
            .h(px(32.))
            .min_w(px(148.))
            .max_w(px(236.))
            .px(px(10.))
            .rounded(px(radii.control.max(6.)))
            .border_1()
            .border_color(if menu_open { rgb(t.accent) } else { border })
            .bg(rgb(t.panel))
            .cursor_pointer()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .text_size(px(12.))
            .text_color(rgb(t.text))
            .hover(move |s| s.bg(rgb(hover_bg)))
            .tooltip(move |_, cx| {
                cx.new(|_| ui_style::Hint {
                    text: format!("{control_label} · {tip_label}"),
                    theme: tip_theme.clone(),
                })
                .into()
            })
            .on_click(cx.listener(|browser, _, _, cx| {
                if let Some(session) = browser.picker_session.as_mut() {
                    session.filter_menu_open = !session.filter_menu_open;
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(div().flex_none().text_color(rgb(t.muted)).child(control_label))
                    .child(div().min_w_0().truncate().child(active_label)),
            )
            .child(ui_style::glyph(
                if menu_open {
                    Glyph::Up
                } else {
                    Glyph::ChevronDown
                },
                11.,
                t.muted,
            ));

        let popup = menu_open.then(|| {
            let mut list = div()
                .id("picker-filter-menu")
                .occlude()
                .on_mouse_down_out(cx.listener(|browser, _, _, cx| {
                    browser.picker_dismiss_filter_menu(cx);
                }))
                .absolute()
                .bottom(px(38.))
                .right_0()
                .min_w(px(220.))
                .max_w(px(340.))
                .max_h(px(260.))
                .overflow_y_scroll()
                .p(px(4.))
                .rounded(px(radii.surface.max(8.)))
                .border_1()
                .border_color(border)
                .bg(ui_style::role_surface(t, ui_style::SurfaceRole::Floating))
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(px(2.));

            for (idx, item) in filters.iter().enumerate() {
                let selected = idx == active_filter;
                let row_hover = ui_style::blend(t.accent, t.panel, 0.14);
                list = list.child(
                    div()
                        .id(("picker-filter-option", idx))
                        .w_full()
                        .min_h(px(30.))
                        .px(px(9.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .bg(if selected {
                            rgba((t.accent << 8) | 0x1a)
                        } else {
                            rgba(0x00000000)
                        })
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(rgb(if selected { t.accent } else { t.text }))
                        .hover(move |s| s.bg(rgb(row_hover)))
                        .on_click(cx.listener(move |browser, _, _, cx| {
                            browser.picker_select_filter(idx, cx);
                            cx.stop_propagation();
                        }))
                        .child(div().min_w_0().truncate().child(item.label.clone()))
                        .when(selected, |d| {
                            d.child(ui_style::glyph(Glyph::Check, 12., t.accent))
                        }),
                );
            }
            deferred(list).with_priority(130)
        });

        Some(
            div()
                .relative()
                .flex_none()
                .child(trigger)
                .when_some(popup, |d, menu| d.child(menu))
                .into_any_element(),
        )
    }

    pub(crate) fn render_picker_footer(&mut self, t: &ThemeSnapshot, frame: &semantic::Frame, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let footer = self.render_picker_controls(t, frame, w, cx);
        let Some(panel) = self.render_app_options(t, frame, cx) else { return footer; };
        div().w_full().flex_none().flex().flex_col().child(panel).child(footer).into_any_element()
    }

    fn render_picker_controls(
        &mut self,
        t: &ThemeSnapshot,
        frame: &semantic::Frame,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(session) = self.picker_session.as_mut() else {
            return div().into_any_element();
        };
        if std::mem::take(&mut session.pending_save_focus) {
            let focus = session.save_input.read(cx).focus.clone();
            w.focus(&focus);
        }
        let mode = session.mode.clone();
        let save_input = session.save_input.clone();
        let notice = session.notice.clone();
        let filters = session.filters.clone();
        let active_filter = session.active_filter;
        let is_save = matches!(mode, DialogMode::SaveFile { .. });
        let filter_menu_open = session.filter_menu_open;
        let tabs_scroll = session.tabs_scroll.clone();
        let open_tabs = open_tab_directories(cx);
        let current = self.picker_current_dir().map(Path::to_owned);
        let current_dir = current.as_deref().unwrap_or_else(|| Path::new(""));
        let can_use_current = current.is_some() && !self.selection_intent_pending();
        let current_key = current_dir.to_string_lossy().to_ascii_lowercase();
        let view = self.tabs.get(self.active).and_then(|tab| tab.view.as_ref());
        let view_revision = view.map_or(0, |view| view.revision);
        let selected_count = if matches!(self.tags.mode, crate::host_tags::Mode::Results(_)) {
            self.tags.selected_result_count()
        } else {
            view.map_or(0, |view| view.selected)
        };
        let primary_name = view.and_then(|view| view.primary.as_ref())
            .map(|(_, entry)| entry.name.clone());

        let radii = ui_style::CornerRadii::new(t);
        let hover_bg = ui_style::blend(t.accent, t.panel, 0.12);
        let border = rgb(t.border);
        let filter_control =
            self.render_picker_filter_control(t, &filters, active_filter, filter_menu_open, is_save, cx);

        let ready = !self.picker_options_unconfirmed();
        let action_buttons = |confirm_label: String, confirm_enabled: bool, cx: &mut Context<Self>| {
            let confirm_enabled = ready && confirm_enabled;
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(semantic::element(
                    div()
                        .id("picker-cancel-btn")
                        .h(px(32.))
                        .px(px(16.))
                        .rounded(px(radii.control.max(6.)))
                        .border_1()
                        .border_color(border)
                        .bg(rgb(t.panel))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.5))
                        .text_color(rgb(t.text))
                        .hover(move |s| s.bg(rgb(hover_bg)))
                        .on_click(cx.listener(|browser, _, window, cx| {
                            browser.picker_cancel(Some(window), cx);
                        }))
                        .child(tr("取消")),
                    9_410_001, 1, Role::Button, tr("取消"),
                    Some(semantic::Route::PickerCancel), None, frame,
                ))
                .child(semantic::element(
                    div()
                        .id("picker-confirm-btn")
                        .h(px(32.))
                        .px(px(20.))
                        .rounded(px(radii.control))
                        .bg(if confirm_enabled {
                            rgb(t.accent)
                        } else {
                            rgb(ui_style::blend(t.accent, t.panel, 0.35))
                        })
                        .text_color(rgb(t.on_accent))
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(12.5))
                        .when(confirm_enabled, |d| {
                            d.cursor_pointer().hover(|s| s.opacity(0.92))
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(confirm_enabled, |d| d.on_click(cx.listener(|browser, _, window, cx| {
                            browser.picker_trigger_confirm(window, cx);
                        })))
                        .child(confirm_label.clone()),
                    9_410_002, 1, Role::Button, confirm_label,
                    Some(semantic::Route::PickerConfirm), None, frame,
                ).disabled(!confirm_enabled))
        };

        match mode {
            DialogMode::SaveFile { .. } => {
                let clean = save_filename(&save_input.read(cx).buffer.text);
                let preview_name = if !clean.contains('.') {
                    filters.get(active_filter).and_then(DialogFileFilter::preferred_extension)
                        .map(|extension| format!("{clean}.{extension}"))
                } else {
                    None
                };
                let moving = win_companion::picker_move_size_active(self.native_handle);
                let exists = !clean.is_empty() && self.picker_session.as_mut().is_some_and(|session| {
                    let target = current_dir.join(preview_name.as_deref().unwrap_or(&clean));
                    session.overwrite_exists(target, view_revision, moving, cx)
                });
                let has_tabs = !open_tabs.is_empty();
                let tab_strip = has_tabs.then(|| {
                    self.render_picker_tab_strip(t, tabs_scroll, open_tabs, &current_key, cx)
                });
                let buttons = action_buttons(tr("保存").to_owned(), current.is_some() && !clean.is_empty(), cx);

                div()
                    .id("filesmate-picker-footer")
                    .w_full()
                    .flex_none()
                    .px(px(14.))
                    .py(px(9.))
                    .bg(ui_style::surface(t, t.raised))
                    .border_t_1()
                    .border_color(border)
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(t.text))
                                            .child(tr("文件名")),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(160.))
                                            .h(px(32.))
                                            .pr(px(10.))
                                            .rounded(px(radii.control.max(6.)))
                                            .border_1()
                                            .border_color(if save_input.read(cx).focus.is_focused(w) {
                                                rgb(t.accent)
                                            } else {
                                                border
                                            })
                                            .bg(rgb(t.panel))
                                            .flex()
                                            .items_center()
                                            .child(save_input),
                                    )
                                    .when(exists, |d| {
                                        d.child(
                                            div()
                                                .flex_none()
                                                .px(px(8.))
                                                .py(px(3.))
                                                .rounded(px(6.))
                                                .bg(rgba((0xd97706 << 8) | 0x1a))
                                                .text_size(px(11.5))
                                                .text_color(rgb(0xb45309))
                                                .child(tr("将覆盖同名文件")),
                                        )
                                    })
                                    .when_some(notice, |d, msg| {
                                        d.child(
                                            div()
                                                .flex_none()
                                                .text_size(px(11.5))
                                                .text_color(rgb(t.danger))
                                                .child(msg),
                                        )
                                    }),
                            )
                            .when_some(filter_control, |d, ctrl| d.child(ctrl))
                            .child(buttons),
                    )
                    .when_some(tab_strip, |d, strip| {
                        d.child(div().w_full().flex().items_center().child(strip))
                    })
                    .into_any_element()
            }
            DialogMode::PickFolder => {
                let has_tabs = !open_tabs.is_empty();
                let left = if has_tabs {
                    self.render_picker_tab_strip(t, tabs_scroll, open_tabs, &current_key, cx)
                } else {
                    let summary = if selected_count == 1 {
                        primary_name
                            .as_ref()
                            .map(|n| localize("已选目录：{name}", &[("name", n.clone())]))
                            .unwrap_or_else(|| localize("当前目录：{path}", &[("path", current_dir.display().to_string())]))
                    } else {
                        localize("当前目录：{path}", &[("path", current_dir.display().to_string())])
                    };
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(ui_style::glyph(Glyph::Folder, 14., t.accent))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.5))
                                .text_color(rgb(t.text))
                                .child(summary),
                        )
                        .into_any_element()
                };
                let enabled = match selected_count {
                    0 => can_use_current,
                    1 if matches!(self.tags.mode, crate::host_tags::Mode::Results(_)) => true,
                    1 => view.is_some_and(|v| v.primary.as_ref().is_none_or(|(_, entry)| entry.is_dir))
                        && self.directory_projection_current(),
                    _ => false,
                };
                let notice = notice.or_else(|| (selected_count > 1).then(|| tr("请选择一个文件夹").to_owned()));
                let buttons = action_buttons(tr("选择此文件夹").to_owned(), enabled, cx);

                div()
                    .id("filesmate-picker-footer")
                    .h(px(52.))
                    .w_full()
                    .flex_none()
                    .px(px(14.))
                    .bg(ui_style::surface(t, t.raised))
                    .border_t_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(left)
                            .when_some(notice, |d, msg| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.5))
                                        .text_color(rgb(t.danger))
                                        .child(msg),
                                )
                            }),
                    )
                    .child(buttons)
                    .into_any_element()
            }
            DialogMode::OpenFiles { multiple, .. } => {
                let open = tr("打开");
                let label = if selected_count > 1 && multiple {
                    format!("{open} ({selected_count})")
                } else {
                    open.to_owned()
                };
                let tab_strip =
                    self.render_picker_tab_strip(t, tabs_scroll, open_tabs, &current_key, cx);
                let buttons = action_buttons(label, selected_count > 0, cx);

                div()
                    .id("filesmate-picker-footer")
                    .h(px(52.))
                    .w_full()
                    .flex_none()
                    .px(px(14.))
                    .bg(ui_style::surface(t, t.raised))
                    .border_t_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(tab_strip)
                            .when_some(notice, |d, msg| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.5))
                                        .text_color(rgb(t.danger))
                                        .child(msg),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when_some(filter_control, |d, ctrl| d.child(ctrl))
                            .child(buttons),
                    )
                    .into_any_element()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn folder_mode_ignores_file_filters_and_keeps_dotted_folders() {
        use fm_contracts::matches_allowed_file_patterns as matches;
        let filter = win_companion::parse_dialog_filter_label("Images (*.png)", None);
        let patterns = DialogMode::PickFolder.file_patterns(Some(&filter));
        assert!(matches(true, "folder.png", &patterns));
        for name in ["notes", "file.png", ".hidden", "資料.txt"] {
            assert!(!matches(false, name, &patterns));
        }
        let open = DialogMode::OpenFiles { multiple: false, allow_directories: false };
        assert!(open.file_patterns(None).is_empty());
        assert_eq!(open.file_patterns(Some(&filter)), filter.patterns);
    }

    #[::core::prelude::v1::test]
    fn sanitize_filename_strips_invalid_chars() {
        assert_eq!(sanitize_filename("  report:2026*.txt  "), "report2026.txt");
        assert_eq!(sanitize_filename("a/b\\c?d"), "abcd");
        assert_eq!(sanitize_filename("   "), "");
    }

    #[::core::prelude::v1::test]
    fn reply_slot_resolves_and_switches_cleanly() {
        let (tx, rx) = reply_pair::<HandoffOutcome>();
        let mut slot = ReplySlot::Handoff(Some(tx));
        slot.switch_to_system(Some(1), Some("test.jpg".into()));
        slot.cancel();
        let guard = rx.state.lock().unwrap();
        assert!(matches!(
            &guard.value,
            Some(Ok(Some(HandoffOutcome::SwitchToSystem { native_index: Some(1), filename })))
                if filename.as_deref() == Some("test.jpg")
        ));
    }
}
