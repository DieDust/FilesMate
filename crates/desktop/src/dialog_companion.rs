//! Floating, zero-focus-stealing FilesMate Companion Dock & Auto-Handoff for third-party Windows Open/Save/Folder dialogs.
//! Supports two seamless modes:
//! 1. Auto-Handoff (default): visually cloaks the native Windows `#32770` dialog (`WS_EX_LAYERED` alpha=0)
//!    and opens FilesMate's full native Browser-powered file picker (complete with sidebar, marquee box-selection,
//!    Details/Icons/Tiles/List view switcher, live search, and Space Quick Preview), with a 1-click "切回系统框" fallback.
//! 2. System Dialog + Companion Dock Bar: restores the native dialog cleanly (zero bounce-back!) and docks
//!    a clearly labeled quick-jump bar showing open FilesMate tabs and ALL user pinned bookmarks.
use crate::{
    file_dialog::{self, ExternalHandoff, HandoffOutcome},
    host_search,
    ui_catalog::Glyph,
    ui_style,
};
use fm_contracts::ThemeSnapshot;
use fm_platform_windows::dialog_companion::{
    self as win_companion, CompanionEvent, ExternalDialog, ExternalDialogKind, Watcher,
};
use gpui::{prelude::*, *};
use std::{
    collections::HashSet,
    path::PathBuf,
    thread,
};

pub(crate) const SETTING_ID: &str = "settings-dialog-companion";
pub(crate) const SETTING_CONTROL: u64 = 53531;
pub(crate) const SETTING_LABEL: &str = "系统文件对话框助手";
pub(crate) const SETTING_DETAIL: &str =
    "在其他软件（如浏览器、办公软件）打开或保存文件时联动 FilesMate，使用完整的文件浏览器视图或快捷跳转辅助栏。";

pub(crate) const AUTO_HANDOFF_SETTING_ID: &str = "settings-dialog-companion-auto";
pub(crate) const AUTO_HANDOFF_SETTING_CONTROL: u64 = 53532;
pub(crate) const AUTO_HANDOFF_LABEL: &str = "自动切换 FilesMate 文件选择器";
pub(crate) const AUTO_HANDOFF_DETAIL: &str =
    "开启后，第三方软件弹出系统打开/保存框时自动切换为 FilesMate 文件选择器（右上角可随时切回系统框）；关闭后仅在系统对话框边缘停靠快捷跳转栏。";

const BAR_HEIGHT: f32 = 48.0;

struct CompanionRuntime {
    enabled: bool,
    auto_handoff: bool,
    watcher: Option<Watcher>,
    popup: Option<WindowHandle<CompanionBarView>>,
    active_picker: Option<WindowHandle<crate::Browser>>,
    /// Per-HWND sets — ONLY pruned when `!win_companion::is_dialog_alive(h)` so transient focus
    /// transitions can NEVER spawn duplicate pickers or bounce back out of "切回系统框"!
    dismissed_hwnds: HashSet<isize>,
    handled_hwnds: HashSet<isize>,
    system_mode_hwnds: HashSet<isize>,
    active_handoff_hwnd: isize,
    poll_generation: u64,
}

impl Default for CompanionRuntime {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_handoff: true,
            watcher: None,
            popup: None,
            active_picker: None,
            dismissed_hwnds: HashSet::new(),
            handled_hwnds: HashSet::new(),
            system_mode_hwnds: HashSet::new(),
            active_handoff_hwnd: 0,
            poll_generation: 0,
        }
    }
}

impl Global for CompanionRuntime {}

impl CompanionRuntime {
    fn prune_dead(&mut self) {
        self.dismissed_hwnds.retain(|&h| win_companion::is_dialog_alive(h));
        self.handled_hwnds.retain(|&h| win_companion::is_dialog_alive(h));
        self.system_mode_hwnds.retain(|&h| win_companion::is_dialog_alive(h));
        if self.active_handoff_hwnd != 0 && !win_companion::is_dialog_alive(self.active_handoff_hwnd) {
            self.active_handoff_hwnd = 0;
            self.active_picker = None;
            win_companion::set_active_picker_hwnd(0);
        }
    }
}

/// Enable/disable the third-party System Dialog Companion and update Auto-Handoff mode dynamically.
pub(crate) fn configure(enabled: bool, auto_handoff: bool, cx: &mut App) {
    if !cx.has_global::<CompanionRuntime>() {
        cx.set_global(CompanionRuntime::default());
    }
    cx.global_mut::<CompanionRuntime>().auto_handoff = auto_handoff;
    win_companion::set_auto_handoff(enabled && auto_handoff);
    let already = cx.global::<CompanionRuntime>().enabled;
    if already == enabled {
        return;
    }
    if enabled {
        match Watcher::start() {
            Ok((watcher, rx)) => {
                let (async_tx, async_rx) = async_channel::unbounded::<CompanionEvent>();
                let _ = thread::Builder::new()
                    .name("fm-dialog-relay".into())
                    .spawn(move || {
                        while let Ok(ev) = rx.recv() {
                            if async_tx.send_blocking(ev).is_err() {
                                break;
                            }
                        }
                    });
                let generation = {
                    let rt = cx.global_mut::<CompanionRuntime>();
                    rt.enabled = true;
                    rt.watcher = Some(watcher);
                    rt.dismissed_hwnds.clear();
                    rt.handled_hwnds.clear();
                    rt.system_mode_hwnds.clear();
                    rt.active_handoff_hwnd = 0;
                    rt.active_picker = None;
                    rt.poll_generation = rt.poll_generation.wrapping_add(1);
                    rt.poll_generation
                };
                win_companion::clear_all_system_mode();
                win_companion::set_active_picker_hwnd(0);
                start_event_loop(generation, async_rx, cx);
            }
            Err(_) => {
                cx.global_mut::<CompanionRuntime>().enabled = false;
                win_companion::set_auto_handoff(false);
            }
        }
    } else {
        shutdown(cx);
    }
}

/// Stop the WinEvent hook thread, uncloak any hidden native dialogs, and close any floating companion bar cleanly.
pub(crate) fn shutdown(cx: &mut App) {
    win_companion::set_auto_handoff(false);
    win_companion::set_active_picker_hwnd(0);
    win_companion::clear_all_system_mode();
    win_companion::uncloak_all();
    if !cx.has_global::<CompanionRuntime>() {
        return;
    }
    let (mut watcher, popup, picker) = {
        let rt = cx.global_mut::<CompanionRuntime>();
        rt.enabled = false;
        rt.poll_generation = rt.poll_generation.wrapping_add(1);
        rt.dismissed_hwnds.clear();
        rt.handled_hwnds.clear();
        rt.system_mode_hwnds.clear();
        rt.active_handoff_hwnd = 0;
        (rt.watcher.take(), rt.popup.take(), rt.active_picker.take())
    };
    win_companion::set_own_companion_hwnd(0);
    if let Some(handle) = popup {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
    if let Some(handle) = picker {
        let _ = handle.update(cx, |browser, window, cx| browser.picker_cancel(Some(window), cx));
    }
    if let Some(w) = watcher.as_mut() {
        w.stop();
        // A per-app automatic handoff may have been in flight while the UI
        // drained the first list. Nothing can hide a new window after join.
        win_companion::uncloak_all();
    }
}

fn start_event_loop(generation: u64, async_rx: async_channel::Receiver<CompanionEvent>, cx: &mut App) {
    cx.spawn(async move |cx| {
        while let Ok(first) = async_rx.recv().await {
            let mut batch = vec![first];
            while let Ok(more) = async_rx.try_recv() {
                batch.push(more);
            }
            let keep = cx
                .update(|cx| {
                    if !cx.has_global::<CompanionRuntime>() {
                        return false;
                    }
                    let (enabled, cur_gen) = {
                        let rt = cx.global::<CompanionRuntime>();
                        (rt.enabled, rt.poll_generation)
                    };
                    if !enabled || cur_gen != generation {
                        return false;
                    }
                    // Coalesce consecutive Updated events for the same HWND so a burst never replays stale moves.
                    let mut coalesced: Vec<CompanionEvent> = Vec::with_capacity(batch.len());
                    for ev in batch {
                        if let CompanionEvent::Updated(ref next) = ev {
                            if matches!(coalesced.last(), Some(CompanionEvent::Updated(prev)) if prev.hwnd == next.hwnd) {
                                *coalesced.last_mut().unwrap() = ev;
                                continue;
                            }
                        }
                        coalesced.push(ev);
                    }
                    for ev in coalesced {
                        handle_event(ev, cx);
                    }
                    true
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
        }
    })
    .detach();
}

fn close_companion_bar(cx: &mut App) {
    let popup = if cx.has_global::<CompanionRuntime>() {
        cx.global_mut::<CompanionRuntime>().popup.take()
    } else {
        None
    };
    win_companion::set_own_companion_hwnd(0);
    if let Some(handle) = popup {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

fn handle_event(event: CompanionEvent, cx: &mut App) {
    match event {
        CompanionEvent::Attached(dialog) => {
            let (dismissed, auto_handoff, already_handled, in_system_mode, busy_handoff) = {
                let rt = cx.global_mut::<CompanionRuntime>();
                rt.prune_dead();
                (
                    rt.dismissed_hwnds.contains(&dialog.hwnd),
                    rt.auto_handoff,
                    rt.handled_hwnds.contains(&dialog.hwnd),
                    rt.system_mode_hwnds.contains(&dialog.hwnd),
                    rt.active_handoff_hwnd != 0,
                )
            };
            if dismissed {
                return;
            }
            // Strict single-instance guard: never launch a second picker while one is active.
            if busy_handoff {
                return;
            }
            if dialog.mode.auto_pick(auto_handoff) && !already_handled && !in_system_mode {
                launch_filesmate_handoff(dialog, cx);
            } else {
                win_companion::uncloak_dialog(dialog.hwnd);
                show_or_update_bar(dialog, cx);
            }
        }
        CompanionEvent::Updated(dialog) => {
            let (dismissed, active_handoff, active_picker) = {
                let rt = cx.global::<CompanionRuntime>();
                (
                    rt.dismissed_hwnds.contains(&dialog.hwnd),
                    rt.active_handoff_hwnd,
                    rt.active_picker,
                )
            };
            if dismissed {
                return;
            }
            if active_handoff != 0 {
                if active_handoff == dialog.hwnd
                    && let Some(handle) = active_picker
                {
                    let filters = dialog.filters.clone();
                    let active_idx = dialog.active_filter_index;
                    let dir = dialog.current_dir.clone();
                    let _ = handle.update(cx, |browser, _, cx| {
                        browser.picker_apply_late_dialog_update(filters, active_idx, dir, cx);
                    });
                }
                return;
            }
            show_or_update_bar(dialog, cx);
        }
        CompanionEvent::Detached(hwnd) => {
            // Only clean up per-HWND memory if the native dialog was ACTUALLY closed/destroyed!
            // Never wipe `handled_hwnds` or `system_mode_hwnds` on transient focus shifts.
            let alive = win_companion::is_dialog_alive(hwnd);
            if !alive {
                let orphan_picker = {
                    let rt = cx.global_mut::<CompanionRuntime>();
                    rt.dismissed_hwnds.remove(&hwnd);
                    rt.handled_hwnds.remove(&hwnd);
                    rt.system_mode_hwnds.remove(&hwnd);
                    if rt.active_handoff_hwnd == hwnd {
                        rt.active_handoff_hwnd = 0;
                        win_companion::set_active_picker_hwnd(0);
                        rt.active_picker.take()
                    } else {
                        None
                    }
                };
                win_companion::clear_system_mode(hwnd);
                win_companion::uncloak_dialog(hwnd);
                if let Some(handle) = orphan_picker {
                    let _ = handle.update(cx, |browser, window, cx| {
                        browser.picker_cancel(Some(window), cx);
                    });
                }
            }
            // Hide the floating companion bar when focus leaves to an unrelated app or dialog closes.
            close_companion_bar(cx);
        }
    }
}

fn launch_filesmate_handoff(dialog: ExternalDialog, cx: &mut App) {
    if !win_companion::is_dialog_from_process(dialog.hwnd, dialog.pid) {
        return;
    }
    {
        let rt = cx.global_mut::<CompanionRuntime>();
        if rt.active_handoff_hwnd != 0 {
            return;
        }
        rt.handled_hwnds.insert(dialog.hwnd);
        rt.system_mode_hwnds.remove(&dialog.hwnd);
        rt.active_handoff_hwnd = dialog.hwnd;
    }
    close_companion_bar(cx);

    let target_hwnd = dialog.hwnd;
    win_companion::clear_system_mode(target_hwnd);
    // Visually cloak the native `#32770` dialog BEFORE opening FilesMate's picker so the user
    // only ever sees ONE crisp FilesMate window (never stacked over the native Windows dialog!).
    win_companion::cloak_dialog(target_hwnd);

    let handoff = ExternalHandoff {
        target_hwnd,
        target_pid: dialog.pid,
        target_rect: dialog.rect,
    };
    let initial_dir = dialog.current_dir.clone();
    let filters = dialog.filters.clone();
    let active_filter = dialog.active_filter_index;
    let title = if dialog.title.trim().is_empty() {
        match dialog.kind {
            ExternalDialogKind::Open => fm_settings::localization::tr("打开文件").to_owned(),
            ExternalDialogKind::Save => fm_settings::localization::tr("另存为").to_owned(),
            ExternalDialogKind::SelectFolder => fm_settings::localization::tr("选择文件夹").to_owned(),
        }
    } else {
        dialog.title.clone()
    };

    let (reply, picker_handle) = match dialog.kind {
        ExternalDialogKind::Save => file_dialog::prompt_handoff_save(
            title,
            initial_dir,
            dialog.initial_filename.clone(),
            filters,
            active_filter,
            handoff,
            cx,
        ),
        ExternalDialogKind::SelectFolder => file_dialog::prompt_handoff_paths(
            title,
            true,
            false,
            initial_dir,
            Vec::new(),
            0,
            handoff,
            cx,
        ),
        ExternalDialogKind::Open => file_dialog::prompt_handoff_paths(
            title,
            false,
            true,
            initial_dir,
            filters,
            active_filter,
            handoff,
            cx,
        ),
    };
    cx.global_mut::<CompanionRuntime>().active_picker = picker_handle;

    let target_pid = dialog.pid;
    let picker_opened = picker_handle.is_some();
    let executor = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let outcome = match reply.await {
            Ok(Ok(Some(out))) => out,
            _ => HandoffOutcome::Canceled,
        };
        let owns_dialog = cx.update(|cx| {
            let rt = cx.global_mut::<CompanionRuntime>();
            if rt.active_handoff_hwnd != target_hwnd {
                return false;
            }
            rt.active_picker = None;
            // A foreground notification from the original dialog can arrive as the picker closes.
            rt.system_mode_hwnds.insert(target_hwnd);
            win_companion::mark_system_mode(target_hwnd);
            win_companion::set_active_picker_hwnd(0);
            if picker_opened && matches!(outcome, HandoffOutcome::Canceled) {
                rt.dismissed_hwnds.insert(target_hwnd);
            }
            true
        }).unwrap_or(false);
        if !owns_dialog {
            return;
        }
        let show_system = executor.spawn(async move {
            if !win_companion::is_dialog_from_process(target_hwnd, target_pid) {
                return false;
            }
            if !picker_opened {
                return true;
            }
            match outcome {
                HandoffOutcome::Selected { paths, native_index } => {
                    win_companion::restore_dialog_fields(target_hwnd, native_index, None)
                        .and_then(|()| win_companion::submit_paths_to_dialog(target_hwnd, &paths))
                        .is_err()
                }
                HandoffOutcome::Save { path, file_type } => {
                    win_companion::submit_save_path_to_dialog(
                        target_hwnd, &path, file_type.native_index, file_type.quote_filename,
                    ).is_err()
                }
                HandoffOutcome::SwitchToSystem { native_index, filename } => {
                    let _ = win_companion::restore_dialog_fields(
                        target_hwnd, native_index, filename.as_deref(),
                    );
                    true
                }
                HandoffOutcome::Canceled => {
                    win_companion::cancel_dialog(target_hwnd);
                    false
                }
            }
        }).await;
        let _ = cx.update(|cx| {
            let rt = cx.global_mut::<CompanionRuntime>();
            if rt.active_handoff_hwnd != target_hwnd {
                return;
            }
            rt.active_handoff_hwnd = 0;
            if show_system && win_companion::is_dialog_from_process(target_hwnd, target_pid) {
                win_companion::focus_dialog(target_hwnd);
                show_or_update_bar(dialog, cx);
            }
        });
    })
    .detach();
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CompanionShortcuts {
    clipboard: Option<(String, PathBuf)>,
    tabs: Vec<(String, PathBuf)>,
    pins: Vec<(String, PathBuf)>,
    recent: Vec<(String, PathBuf)>,
    using_default_common: bool,
}

fn collect_companion_shortcuts(cx: &mut App) -> CompanionShortcuts {
    // Pure in-RAM shortcut collection (ZERO synchronous is_dir() I/O on the GPUI main thread,
    // so offline NAS shares or sleeping HDDs can never freeze dialog docking!).
    let mut seen_all = HashSet::new();

    let clipboard = cx
        .read_from_clipboard()
        .and_then(|item| item.text())
        .and_then(|text| crate::chrome_context::policy::clipboard_path(&text))
        .and_then(|path| {
            // If user copied a file path, jump to its parent directory unless it has no extension/leaf.
            let target = if path.extension().is_some() {
                path.parent().map(std::path::Path::to_path_buf).unwrap_or(path)
            } else {
                path
            };
            let key = target.to_string_lossy().to_ascii_lowercase();
            seen_all.insert(key).then(|| {
                let name = target
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| target.display().to_string());
                (name, target)
            })
        });

    let mut tabs = Vec::new();
    let mut seen_tabs = HashSet::new();
    for dir in file_dialog::open_tab_directories(cx) {
        if dir.is_absolute() {
            let key = dir.to_string_lossy().to_ascii_lowercase();
            if seen_tabs.insert(key.clone()) {
                seen_all.insert(key);
                let name = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| dir.display().to_string());
                tabs.push((name, dir));
            }
        }
    }

    // Collect ALL user pinned bookmarks without blocking on filesystem probes.
    let mut pins = Vec::new();
    let mut seen_pins = HashSet::new();
    if cx.has_global::<crate::shared_preferences::Shared>() {
        let prefs = &crate::shared_preferences::entity(cx).read(cx).prefs;
        for pin in &prefs.navigation.pins {
            if let Some(file) = pin.location().filter(|file| file.path.is_absolute()) {
                let key = file.path.to_string_lossy().to_ascii_lowercase();
                if seen_pins.insert(key.clone()) {
                    seen_all.insert(key);
                    let label = crate::known_folder_labels::pin_caption(pin).to_owned();
                    pins.push((label, file.path.clone()));
                }
            }
        }
    }

    let mut using_default_common = false;
    if pins.is_empty() {
        using_default_common = true;
        for (folder, label) in [
            (fm_settings::DefaultPinnedFolder::Desktop, fm_settings::localization::tr("桌面")),
            (fm_settings::DefaultPinnedFolder::Downloads, fm_settings::localization::tr("下载")),
            (fm_settings::DefaultPinnedFolder::Documents, fm_settings::localization::tr("文档")),
        ] {
            if let Ok(path) = crate::known_folder_labels::current_path(folder) {
                let key = path.to_string_lossy().to_ascii_lowercase();
                if seen_pins.insert(key.clone()) {
                    seen_all.insert(key);
                    pins.push((label.to_owned(), path));
                }
            }
        }
    }

    // Surface top Frecency recent folders not already listed in tabs/pins/clipboard.
    let mut recent = Vec::new();
    for dir in crate::command_palette::top_frecency_folders(8, cx) {
        if !dir.is_absolute() {
            continue;
        }
        let key = dir.to_string_lossy().to_ascii_lowercase();
        if seen_all.insert(key) {
            let name = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| dir.display().to_string());
            recent.push((name, dir));
            if recent.len() >= 5 {
                break;
            }
        }
    }

    CompanionShortcuts {
        clipboard,
        tabs,
        pins,
        recent,
        using_default_common,
    }
}

fn show_or_update_bar(dialog: ExternalDialog, cx: &mut App) {
    if let Some(handle) = cx.global::<CompanionRuntime>().popup {
        let same_dialog = handle
            .read_with(cx, |view, _| view.dialog.hwnd == dialog.hwnd)
            .unwrap_or(false);
        let shortcuts = (!same_dialog).then(|| collect_companion_shortcuts(cx));
        let updated = handle.update(cx, |view, window, cx| {
            let content_changed = view.dialog.hwnd != dialog.hwnd
                || view.dialog.kind != dialog.kind
                || view.dialog.title != dialog.title
                || shortcuts.as_ref().is_some_and(|s| *s != view.shortcuts);
            view.dialog = dialog.clone();
            if let Some(s) = shortcuts {
                view.shortcuts = s;
            }
            let hwnd = host_search::native_window_handle(window);
            win_companion::set_own_companion_hwnd(hwnd);
            win_companion::position_companion_window(hwnd, dialog.rect, BAR_HEIGHT);
            if content_changed {
                cx.notify();
            }
        });
        if updated.is_ok() {
            return;
        }
        cx.global_mut::<CompanionRuntime>().popup = None;
    }

    let shortcuts = collect_companion_shortcuts(cx);
    let theme = if cx.has_global::<crate::shared_preferences::Shared>() {
        crate::shared_preferences::entity(cx).read(cx).theme()
    } else {
        cx.new(|_| ThemeSnapshot::new(fm_contracts::Skin::Light, 0))
    };
    let scale = dialog.rect.scale();
    let width_logical = ((dialog.rect.width() as f32) / scale).clamp(480.0, 920.0);
    let initial_bounds = Bounds {
        origin: point(
            px((dialog.rect.left as f32) / scale),
            px((dialog.rect.bottom as f32) / scale + 6.0),
        ),
        size: size(px(width_logical), px(BAR_HEIGHT)),
    };
    let target_rect = dialog.rect;
    let opened = cx.open_window(
        WindowOptions {
            #[cfg(windows)]
            clip_composition_corners: true,
            kind: WindowKind::PopUp,
            window_bounds: Some(WindowBounds::Windowed(initial_bounds)),
            titlebar: None,
            show: true,
            focus: false,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        },
        move |window, cx| {
            crate::ui_scale::observe(window, cx);
            let hwnd = host_search::native_window_handle(window);
            win_companion::set_own_companion_hwnd(hwnd);
            win_companion::make_no_activate_topmost(hwnd);
            win_companion::position_companion_window(hwnd, target_rect, BAR_HEIGHT);
            cx.defer(move |_| {
                win_companion::make_no_activate_topmost(hwnd);
                win_companion::position_companion_window(hwnd, target_rect, BAR_HEIGHT);
            });
            cx.new(|_| CompanionBarView {
                dialog,
                shortcuts,
                theme,
                feedback: None,
                scroll: ScrollHandle::new(),
            })
        },
    );
    if let Ok(handle) = opened {
        cx.global_mut::<CompanionRuntime>().popup = Some(handle);
    }
}

struct CompanionBarView {
    dialog: ExternalDialog,
    shortcuts: CompanionShortcuts,
    theme: Entity<ThemeSnapshot>,
    feedback: Option<String>,
    scroll: ScrollHandle,
}

impl CompanionBarView {
    fn jump_folder(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let hwnd = self.dialog.hwnd;
        let pid = self.dialog.pid;
        let preserve_name = self.dialog.kind == ExternalDialogKind::Save;
        let task = cx.background_executor().spawn(async move {
            if !win_companion::is_dialog_from_process(hwnd, pid) { return Ok(()); }
            win_companion::navigate_dialog(hwnd, &folder, preserve_name)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.dialog.hwnd != hwnd || this.dialog.pid != pid { return; }
                this.feedback = result.err().map(|message| fm_settings::localization::placeholder(&message));
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_with_filesmate(&mut self, cx: &mut Context<Self>) {
        let hwnd = self.dialog.hwnd;
        let pid = self.dialog.pid;
        let fresh = cx.background_executor().spawn(async move {
            win_companion::classify_dialog(hwnd).filter(|dialog| dialog.pid == pid)
        });
        cx.spawn(async move |bar, cx| {
            let Some(dialog) = fresh.await else { return; };
            let _ = bar.update(cx, |bar, cx| {
                if bar.dialog.hwnd == hwnd {
                    cx.defer(move |cx| launch_filesmate_handoff(dialog, cx));
                }
            });
        }).detach();
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hwnd = self.dialog.hwnd;
        if cx.has_global::<CompanionRuntime>() {
            let rt = cx.global_mut::<CompanionRuntime>();
            rt.dismissed_hwnds.insert(hwnd);
            rt.popup = None;
        }
        win_companion::set_own_companion_hwnd(0);
        window.remove_window();
    }
}

impl Render for CompanionBarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let frame_radius = ui_style::sync_popup_corners(window, cx, radii.control.max(10.));
        let border = ui_style::blend(t.accent, t.border, 0.36);
        let hover_bg = ui_style::blend(t.accent, t.panel, 0.14);
        let badge_bg = ui_style::blend(t.border, t.panel, 0.28);
        let scroll = self.scroll.clone();

        let section_tag = |label: &str, count: usize| {
            let text = if count > 0 {
                format!("{label} {count}")
            } else {
                label.to_owned()
            };
            div()
                .flex_none()
                .h(px(20.))
                .px(px(6.))
                .rounded(px(5.))
                .bg(rgb(badge_bg))
                .flex()
                .items_center()
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(t.muted))
                .child(text)
        };

        let mut track = div()
            .id("companion-shortcuts-track")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_x_scroll()
            .track_scroll(&self.scroll)
            .on_scroll_wheel(move |event, window, cx| {
                let delta = event.delta.pixel_delta(px(36.));
                let step = if f32::from(delta.x).abs() > 0.1 {
                    f32::from(delta.x)
                } else {
                    f32::from(delta.y)
                };
                let max_x = f32::from(scroll.max_offset().width).max(0.);
                if max_x > 0. {
                    let next = (-f32::from(scroll.offset().x) - step).clamp(0., max_x);
                    scroll.set_offset(point(px(-next), px(0.)));
                    window.refresh();
                    cx.stop_propagation();
                }
            })
            .flex()
            .items_center()
            .gap(px(5.));

        if let Some((label, path)) = &self.shortcuts.clipboard {
            let target = path.clone();
            let tip_text = fm_settings::localization::format("打开剪贴板中的路径\n{path}", &[("path", path.display().to_string())]);
            let tip_theme = t.clone();
            track = track.child(section_tag(fm_settings::localization::tr("剪贴板"), 0)).child(
                div()
                    .id("companion-clipboard-chip")
                    .h(px(28.))
                    .px(px(9.))
                    .rounded(px(radii.control))
                    .border_1()
                    .border_color(rgba((t.accent << 8) | 0x58))
                    .bg(rgba((t.accent << 8) | 0x1a))
                    .cursor_pointer()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(t.accent))
                    .hover(move |s| s.bg(rgb(hover_bg)))
                    .tooltip(move |_, cx| {
                        cx.new(|_| ui_style::Hint {
                            text: tip_text.clone(),
                            theme: tip_theme.clone(),
                        })
                        .into()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.jump_folder(target.clone(), cx);
                    }))
                    .child(ui_style::glyph(Glyph::Paste, 11.5, t.accent))
                    .child(label.clone()),
            );
        }

        if !self.shortcuts.tabs.is_empty() {
            track = track.child(section_tag(fm_settings::localization::tr("标签"), self.shortcuts.tabs.len()));
            for (idx, (label, path)) in self.shortcuts.tabs.iter().enumerate() {
                let target = path.clone();
                let tip_text = fm_settings::localization::format("点击跳转至当前标签目录：\n{path}", &[("path", path.display().to_string())]);
                let tip_theme = t.clone();
                track = track.child(
                    div()
                        .id(("companion-tab-chip", idx))
                        .h(px(28.))
                        .px(px(9.))
                        .rounded(px(radii.control.max(6.)))
                        .border_1()
                        .border_color(rgba((t.accent << 8) | 0x48))
                        .bg(rgba((t.accent << 8) | 0x16))
                        .cursor_pointer()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(t.accent))
                        .hover(move |s| s.bg(rgb(hover_bg)))
                        .tooltip(move |_, cx| {
                            cx.new(|_| ui_style::Hint {
                                text: tip_text.clone(),
                                theme: tip_theme.clone(),
                            })
                            .into()
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.jump_folder(target.clone(), cx);
                        }))
                        .child(ui_style::glyph(Glyph::Folder, 12., t.accent))
                        .child(label.clone()),
                );
            }
        }

        if !self.shortcuts.tabs.is_empty() && !self.shortcuts.pins.is_empty() {
            track = track.child(
                div()
                    .w(px(1.))
                    .h(px(16.))
                    .mx(px(2.))
                    .flex_none()
                    .bg(rgba((t.border << 8) | 0x90)),
            );
        }

        if !self.shortcuts.pins.is_empty() {
            let group_name = if self.shortcuts.using_default_common {
                fm_settings::localization::tr("常用")
            } else {
                fm_settings::localization::tr("已固定")
            };
            track = track.child(section_tag(group_name, self.shortcuts.pins.len()));
            for (idx, (label, path)) in self.shortcuts.pins.iter().enumerate() {
                let target = path.clone();
                let tip_text = fm_settings::localization::format("跳转到{group}中的目录，滚轮可横向浏览\n{path}", &[("group", group_name.to_owned()), ("path", path.display().to_string())]);
                let tip_theme = t.clone();
                track = track.child(
                    div()
                        .id(("companion-pin-chip", idx))
                        .h(px(28.))
                        .px(px(9.))
                        .rounded(px(radii.control))
                        .border_1()
                        .border_color(rgba((t.border << 8) | 0x85))
                        .bg(rgb(t.panel))
                        .cursor_pointer()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(px(12.))
                        .text_color(rgb(t.text))
                        .hover(move |s| s.bg(rgb(hover_bg)))
                        .tooltip(move |_, cx| {
                            cx.new(|_| ui_style::Hint {
                                text: tip_text.clone(),
                                theme: tip_theme.clone(),
                            })
                            .into()
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.jump_folder(target.clone(), cx);
                        }))
                        .child(ui_style::glyph(Glyph::Pin, 11.5, t.muted))
                        .child(label.clone()),
                );
            }
        }

        if !self.shortcuts.recent.is_empty() {
            track = track
                .child(div().w(px(1.)).h(px(16.)).mx(px(2.)).flex_none().bg(rgba((t.border << 8) | 0x90)))
                .child(section_tag(fm_settings::localization::tr("最近"), self.shortcuts.recent.len()));
            for (idx, (label, path)) in self.shortcuts.recent.iter().enumerate() {
                let target = path.clone();
                let tip_text = fm_settings::localization::format("打开常访问的目录\n{path}", &[("path", path.display().to_string())]);
                let tip_theme = t.clone();
                track = track.child(
                    div()
                        .id(("companion-recent-chip", idx))
                        .h(px(28.))
                        .px(px(9.))
                        .rounded(px(radii.control))
                        .border_1()
                        .border_color(rgba((t.border << 8) | 0x85))
                        .bg(rgb(t.panel))
                        .cursor_pointer()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(px(12.))
                        .text_color(rgb(t.text))
                        .hover(move |s| s.bg(rgb(hover_bg)))
                        .tooltip(move |_, cx| {
                            cx.new(|_| ui_style::Hint {
                                text: tip_text.clone(),
                                theme: tip_theme.clone(),
                            })
                            .into()
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.jump_folder(target.clone(), cx);
                        }))
                        .child(ui_style::glyph(Glyph::History, 11.5, t.muted))
                        .child(label.clone()),
                );
            }
        }

        let pick_tip_theme = t.clone();
        let brand_tip_theme = t.clone();

        div()
            .id("filesmate-dialog-companion-bar")
            .size_full()
            .px(px(10.))
            .rounded(px(frame_radius))
            .overflow_hidden()
            .border_1()
            .border_color(rgb(border))
            .bg(ui_style::role_surface(&t, ui_style::SurfaceRole::Floating))
            .font(ui_style::font(&t))
            .text_size(px(12.5))
            .text_color(rgb(t.text))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .id("companion-brand-hint")
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .tooltip(move |_, cx| {
                        cx.new(|_| ui_style::Hint {
                            text: fm_settings::localization::tr("FilesMate 目录快跳条：点击任意目录可让当前系统对话框直接跳转（滚轮可横向查看全部固定书签）").into(),
                            theme: brand_tip_theme.clone(),
                        })
                        .into()
                    })
                    .child(crate::ui_icons::brand(18.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(12.))
                            .text_color(rgb(t.text))
                            .child(fm_settings::localization::tr("快跳")),
                    ),
            )
            .child(div().w(px(1.)).h(px(18.)).flex_none().bg(rgba((t.border << 8) | 0x90)))
            .child(track)
            .when_some(self.feedback.clone(), |d, msg| {
                d.child(
                    div()
                        .max_w(px(140.))
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(rgb(t.danger))
                        .child(msg),
                )
            })
            .child(
                div()
                    .id("companion-pick-filesmate")
                    .h(px(30.))
                    .px(px(11.))
                    .rounded(px(radii.control))
                    .bg(rgb(t.accent))
                    .text_color(rgb(t.on_accent))
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(12.))
                    .cursor_pointer()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .hover(move |s| s.opacity(0.92))
                    .tooltip(move |_, cx| {
                        cx.new(|_| ui_style::Hint {
                            text: fm_settings::localization::tr("切换为 FilesMate 完整文件选择器（支持框选、多视图、侧边栏与空格预览）").into(),
                            theme: pick_tip_theme.clone(),
                        })
                        .into()
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pick_with_filesmate(cx);
                    }))
                    .child(ui_style::glyph(Glyph::Open, 12., t.on_accent))
                    .child(fm_settings::localization::tr("切回 FilesMate")),
            )
            .child(
                div()
                    .id("companion-dismiss")
                    .size(px(26.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(move |s| s.bg(rgb(hover_bg)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.dismiss(window, cx);
                    }))
                    .child(ui_style::glyph(Glyph::Close, 12., t.muted)),
            )
    }
}
