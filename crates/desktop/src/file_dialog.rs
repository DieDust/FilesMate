//! Unified FilesMate native File / Folder / Save picker built directly on FilesMate's full native Browser.
//! Gives both internal pickers and third-party Windows dialog handoffs the complete FilesMate experience:
//! native sidebar (all pinned bookmarks, drives, tags, cloud), marquee box-selection, Details/Icons/Tiles/List
//! view switcher, resizable window & columns, breadcrumbs, live search, Preview Sidebar, and Space Quick Preview,
//! wrapped in a clean Picker Header Bar (with open-tab quick teleport & 1-click "切回系统框") and Action Footer.
use crate::{Browser, CapturedAction, input, semantic, ui_catalog::Glyph, ui_icons, ui_style};
use fm_contracts::{LocatedFile, ThemeSnapshot};
use gpui::{prelude::*, *};
use std::{
    collections::HashSet,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context as TaskContext, Poll, Waker},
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

/// Keep a live, deduplicated snapshot of directories currently open in FilesMate main Browser tabs.
/// Used by both the native-Browser File Picker header pills and the external Companion Dock Bar.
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
pub(crate) enum DialogMode {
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

pub(crate) enum ReplySlot {
    Paths(Option<DialogSender<Vec<PathBuf>>>),
    SinglePath(Option<DialogSender<PathBuf>>),
    Handoff(Option<DialogSender<HandoffOutcome>>),
}

impl ReplySlot {
    pub(crate) fn resolve_paths(&mut self, paths: Option<Vec<PathBuf>>) {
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

    pub(crate) fn switch_to_system(&mut self) {
        if let Self::Handoff(slot) = self {
            if let Some(tx) = slot.take() {
                tx.send(Ok(Some(HandoffOutcome::SwitchToSystem)));
            }
        }
    }

    pub(crate) fn cancel(&mut self) {
        self.resolve_paths(None);
    }
}

pub(crate) struct PickerInit {
    pub title: String,
    pub mode: DialogMode,
    pub handoff: Option<ExternalHandoff>,
    pub reply: ReplySlot,
}

pub(crate) struct PickerSession {
    pub title: String,
    pub mode: DialogMode,
    pub handoff: Option<ExternalHandoff>,
    pub save_input: Entity<input::Input>,
    pub reply: ReplySlot,
    pub notice: Option<String>,
    pub last_synced_primary: Option<PathBuf>,
    pub pending_save_focus: bool,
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
            let mut inp = input::Input::new("输入保存文件名…", theme, cx);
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
            browser.picker_submit_save_deferred(cx);
        });
        let save_observe = cx.observe(&save_input, |browser, _, cx| {
            if let Some(session) = browser.picker_session.as_mut() {
                session.notice = None;
            }
            cx.notify();
        });
        Self {
            title: init.title,
            mode: init.mode,
            handoff: init.handoff,
            save_input,
            reply: init.reply,
            notice: None,
            last_synced_primary: None,
            pending_save_focus: is_save,
            _save_sub: save_sub,
            _save_observe: save_observe,
        }
    }
}

fn default_start_directory(initial: Option<PathBuf>, cx: &App) -> PathBuf {
    if let Some(dir) = initial.filter(|p| p.is_dir()) {
        return dir;
    }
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
            DialogMode::SaveFile { .. } => "另存为".to_owned(),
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
        "另存为".to_owned(),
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
    mut reply: ReplySlot,
    handoff: Option<ExternalHandoff>,
    cx: &mut App,
) {
    let start_dir = default_start_directory(initial_dir, cx);
    let init = PickerInit {
        title,
        mode,
        handoff,
        reply: std::mem::replace(&mut reply, ReplySlot::Handoff(None)),
    };
    crate::open_picker_browser(start_dir, init, cx);
}

impl Browser {
    pub(crate) fn is_picker(&self) -> bool {
        self.picker_session.is_some()
    }

    fn picker_current_dir(&self) -> PathBuf {
        self.tabs
            .get(self.active)
            .map(|t| t.session.directory.clone())
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("C:\\"))
            })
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
            session.reply.switch_to_system();
        }
        self.picker_close_self(Some(window), cx);
    }

    /// Intercept double-click or Enter (`SystemCommand::Open`) inside Picker mode:
    /// folders navigate normally inside FilesMate; files confirm Open or prefill Save name.
    pub(crate) fn picker_handle_open(&mut self, files: Vec<LocatedFile>, cx: &mut Context<Self>) {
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
                if let Some(session) = self.picker_session.as_mut() {
                    session.reply.resolve_paths(Some(picked));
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
        let Some(mode) = self.picker_session.as_ref().map(|s| s.mode.clone()) else {
            return;
        };
        match mode {
            DialogMode::PickFolder => {
                let chosen = if files.len() == 1 && files[0].path.is_dir() {
                    files[0].path.clone()
                } else {
                    self.picker_current_dir()
                };
                if let Some(session) = self.picker_session.as_mut() {
                    session.reply.resolve_paths(Some(vec![chosen]));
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
                        session.notice = Some("当前仅选中了文件夹，请双击进入或勾选具体文件".into());
                    }
                    cx.notify();
                    return;
                }
                if !multiple {
                    picked.truncate(1);
                }
                if let Some(session) = self.picker_session.as_mut() {
                    session.reply.resolve_paths(Some(picked));
                }
                self.picker_close_self(None, cx);
            }
            DialogMode::SaveFile { .. } => {
                self.picker_submit_save_deferred(cx);
            }
        }
    }

    fn picker_submit_save_deferred(&mut self, cx: &mut Context<Self>) {
        let dir = self.picker_current_dir();
        let Some(inp) = self.picker_session.as_ref().map(|s| s.save_input.clone()) else {
            return;
        };
        let clean = sanitize_filename(&inp.read(cx).buffer.text);
        if clean.is_empty() {
            if let Some(session) = self.picker_session.as_mut() {
                session.notice = Some("请输入有效的文件名".into());
            }
            cx.notify();
            return;
        }
        let target = dir.join(clean);
        if let Some(session) = self.picker_session.as_mut() {
            session.reply.resolve_paths(Some(vec![target]));
        }
        self.picker_close_self(None, cx);
    }

    pub(crate) fn picker_trigger_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mode) = self.picker_session.as_ref().map(|s| s.mode.clone()) else {
            return;
        };
        if let Some(session) = self.picker_session.as_mut() {
            session.notice = None;
        }
        match mode {
            DialogMode::SaveFile { .. } => {
                let dir = self.picker_current_dir();
                let inp = self.picker_session.as_ref().unwrap().save_input.clone();
                let clean = sanitize_filename(&inp.read(cx).buffer.text);
                if clean.is_empty() {
                    if let Some(session) = self.picker_session.as_mut() {
                        session.notice = Some("请输入有效的文件名".into());
                    }
                    window.focus(&inp.read(cx).focus);
                    cx.notify();
                    return;
                }
                let target = dir.join(clean);
                if let Some(session) = self.picker_session.as_mut() {
                    session.reply.resolve_paths(Some(vec![target]));
                }
                self.picker_close_self(Some(window), cx);
            }
            DialogMode::PickFolder => {
                let selected_count = self
                    .tabs
                    .get(self.active)
                    .and_then(|t| t.view.as_ref())
                    .map(|v| v.selected)
                    .unwrap_or(0);
                if selected_count == 1 {
                    self.capture_action(CapturedAction::PickerConfirm, cx);
                } else {
                    let dir = self.picker_current_dir();
                    if let Some(session) = self.picker_session.as_mut() {
                        session.reply.resolve_paths(Some(vec![dir]));
                    }
                    self.picker_close_self(Some(window), cx);
                }
            }
            DialogMode::OpenFiles { .. } => {
                let selected_count = self
                    .tabs
                    .get(self.active)
                    .and_then(|t| t.view.as_ref())
                    .map(|v| v.selected)
                    .unwrap_or(0);
                if selected_count == 0 {
                    if let Some(session) = self.picker_session.as_mut() {
                        session.notice = Some("请先点击或框选要打开的文件".into());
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
            .map(|(_, entry)| entry.file.path.clone());
        let Some(path) = primary_path else {
            return;
        };
        if path.is_dir() {
            return;
        }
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
        let mode_badge = match session.mode {
            DialogMode::PickFolder => "选择文件夹",
            DialogMode::SaveFile { .. } => "保存文件",
            DialogMode::OpenFiles { multiple: true, .. } => "可框选多选",
            DialogMode::OpenFiles { multiple: false, .. } => "单选文件",
        };
        let open_tabs = open_tab_directories(cx);
        let current_dir = self.picker_current_dir();
        let current_key = current_dir.to_string_lossy().to_ascii_lowercase();
        let radii = ui_style::CornerRadii::new(t);
        let hover_bg = ui_style::blend(t.accent, t.panel, 0.14);
        let switch_bg = ui_style::blend(t.border, t.panel, 0.35);
        let switch_hover = ui_style::blend(t.accent, t.panel, 0.16);
        let controls = self.render_window_controls(frame, cx);

        let mut tab_pills = div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(5.));

        if !open_tabs.is_empty() {
            tab_pills = tab_pills.child(
                div()
                    .flex_none()
                    .text_size(px(11.))
                    .text_color(rgb(t.muted))
                    .child("主窗口标签："),
            );
            for (idx, dir) in open_tabs.into_iter().take(5).enumerate() {
                let key = dir.to_string_lossy().to_ascii_lowercase();
                let active = key == current_key;
                let name = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| dir.display().to_string());
                let tip_text = format!("跳转到主窗口标签目录：\n{}", dir.display());
                let tip_theme = t.clone();
                let target = dir.clone();
                tab_pills = tab_pills.child(
                    div()
                        .id(("picker-open-tab", idx))
                        .occlude()
                        .h(px(24.))
                        .px(px(8.))
                        .rounded(px(radii.control.max(6.)))
                        .border_1()
                        .border_color(if active {
                            rgba((t.accent << 8) | 0x60)
                        } else {
                            rgba((t.border << 8) | 0x80)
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
                        .gap(px(4.))
                        .text_size(px(11.5))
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
                            browser.navigate(target.clone(), cx);
                        }))
                        .child(ui_style::glyph(
                            Glyph::Folder,
                            11.,
                            if active { t.accent } else { t.muted },
                        ))
                        .child(name),
                );
            }
        }

        div()
            .id("filesmate-picker-header")
            .h(px(42.))
            .w_full()
            .flex_none()
            .pl(px(12.))
            .pr(px(4.))
            .bg(ui_style::browser_frame(t))
            .border_b_1()
            .border_color(rgb(t.border))
            .flex()
            .items_center()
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
                    )
                    .child(
                        div()
                            .px(px(7.))
                            .py(px(2.))
                            .rounded(px(999.))
                            .bg(rgba((t.accent << 8) | 0x1a))
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.accent))
                            .child(mode_badge),
                    ),
            )
            .child(div().w(px(1.)).h(px(16.)).flex_none().bg(rgba((t.border << 8) | 0x90)))
            .child(tab_pills)
            .when(has_handoff, |d| {
                let tip_theme = t.clone();
                d.child(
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
                                text: "切换回 Windows 原生系统对话框（并停靠目录快跳条）".into(),
                                theme: tip_theme.clone(),
                            })
                            .into()
                        })
                        .on_click(cx.listener(|browser, _, window, cx| {
                            browser.picker_switch_to_system(window, cx);
                        }))
                        .child(ui_style::glyph(Glyph::Refresh, 11.5, t.muted))
                        .child("切回系统框"),
                )
            })
            .child(controls)
            .into_any_element()
    }

    pub(crate) fn render_picker_footer(
        &mut self,
        t: &ThemeSnapshot,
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
        let current_dir = self.picker_current_dir();
        let selected_count = self
            .tabs
            .get(self.active)
            .and_then(|tab| tab.view.as_ref())
            .map(|v| v.selected)
            .unwrap_or(0);
        let primary_name = self
            .tabs
            .get(self.active)
            .and_then(|tab| tab.view.as_ref())
            .and_then(|v| v.primary.as_ref())
            .map(|(_, entry)| entry.name.clone());

        let radii = ui_style::CornerRadii::new(t);
        let hover_bg = ui_style::blend(t.accent, t.panel, 0.12);
        let border = rgb(t.border);

        let (confirm_label, confirm_enabled, left_content): (String, bool, AnyElement) = match mode {
            DialogMode::SaveFile { .. } => {
                let raw_name = save_input.read(cx).buffer.text.clone();
                let clean = sanitize_filename(&raw_name);
                let exists = !clean.is_empty() && current_dir.join(&clean).exists();
                let left = div()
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
                            .child("文件名"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(180.))
                            .max_w(px(440.))
                            .h(px(32.))
                            .px(px(10.))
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
                                .child("将覆盖同名文件"),
                        )
                    })
                    .when_some(notice.clone(), |d, msg| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(px(11.5))
                                .text_color(rgb(0xd13438))
                                .child(msg),
                        )
                    })
                    .into_any_element();
                ("保存".to_owned(), !clean.is_empty(), left)
            }
            DialogMode::PickFolder => {
                let summary = if selected_count == 1 {
                    primary_name
                        .as_ref()
                        .map(|n| format!("已选目录：{n}"))
                        .unwrap_or_else(|| format!("当前目录：{}", current_dir.display()))
                } else {
                    format!("当前目录：{}", current_dir.display())
                };
                let left = div()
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
                    .when_some(notice.clone(), |d, msg| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(px(11.5))
                                .text_color(rgb(0xd13438))
                                .child(msg),
                        )
                    })
                    .into_any_element();
                ("选择此文件夹".to_owned(), true, left)
            }
            DialogMode::OpenFiles { multiple, .. } => {
                let label = if selected_count > 1 && multiple {
                    format!("打开 ({selected_count})")
                } else {
                    "打开".to_owned()
                };
                let summary = if selected_count == 0 {
                    if multiple {
                        "可单击、框选多选文件 · 空格快速预览 · 双击立即打开".to_owned()
                    } else {
                        "单击选择文件 · 空格快速预览 · 双击立即打开".to_owned()
                    }
                } else if selected_count == 1 {
                    primary_name
                        .map(|n| format!("已选择：{n}"))
                        .unwrap_or_else(|| "已选择 1 项".to_owned())
                } else {
                    format!(
                        "已选择 {selected_count} 项{}",
                        primary_name
                            .map(|n| format!("（含 {n}）"))
                            .unwrap_or_default()
                    )
                };
                let left = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.5))
                            .text_color(rgb(if selected_count > 0 { t.text } else { t.muted }))
                            .child(summary),
                    )
                    .when_some(notice.clone(), |d, msg| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(px(11.5))
                                .text_color(rgb(0xd13438))
                                .child(msg),
                        )
                    })
                    .into_any_element();
                (label, selected_count > 0, left)
            }
        };

        div()
            .id("filesmate-picker-footer")
            .h(px(54.))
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
            .child(left_content)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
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
                            .child("取消"),
                    )
                    .child(
                        div()
                            .id("picker-confirm-btn")
                            .h(px(32.))
                            .px(px(20.))
                            .rounded(px(radii.control.max(6.)))
                            .bg(if confirm_enabled {
                                rgb(t.accent)
                            } else {
                                rgb(ui_style::blend(t.accent, t.panel, 0.35))
                            })
                            .text_color(rgb(0xffffff))
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(12.5))
                            .when(confirm_enabled, |d| {
                                d.cursor_pointer().hover(|s| s.opacity(0.92))
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|browser, _, window, cx| {
                                browser.picker_trigger_confirm(window, cx);
                            }))
                            .child(confirm_label),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        slot.switch_to_system();
        let guard = rx.state.lock().unwrap();
        assert!(matches!(
            guard.value,
            Some(Ok(Some(HandoffOutcome::SwitchToSystem)))
        ));
    }
}
