//! Floating, zero-focus-stealing FilesMate Companion Dock & Auto-Handoff for third-party Windows Open/Save/Folder dialogs.
//! Supports two modes:
//! 1. Auto-Handoff (default): automatically pops up FilesMate's unified file dialog centered topmost
//!    over Chrome/Edge/third-party Windows dialogs, pre-filling the target directory and filename,
//!    and hands the chosen path(s) right back (with a 1-click "切回系统框" fallback).
//! 2. Companion Dock Bar: docks a sleek FilesMate quick-jump bar cleanly to the native dialog edge.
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
    sync::mpsc::{Receiver, TryRecvError},
    time::Duration,
};

pub(crate) const SETTING_ID: &str = "settings-dialog-companion";
pub(crate) const SETTING_CONTROL: u64 = 53531;
pub(crate) const SETTING_LABEL: &str = "系统文件对话框助手";
pub(crate) const SETTING_DETAIL: &str =
    "在其他软件（如浏览器、办公软件）打开或保存文件时联动 FilesMate，一键跳转标签页或使用 FilesMate 统一文件选择器。";

pub(crate) const AUTO_HANDOFF_SETTING_ID: &str = "settings-dialog-companion-auto";
pub(crate) const AUTO_HANDOFF_SETTING_CONTROL: u64 = 53532;
pub(crate) const AUTO_HANDOFF_LABEL: &str = "自动切换 FilesMate 文件选择器";
pub(crate) const AUTO_HANDOFF_DETAIL: &str =
    "开启后，第三方软件弹出系统打开/保存框时自动弹出 FilesMate 统一对话框（右上角可随时切回系统框）；关闭后仅在系统对话框边缘停靠快捷跳转栏。";

const BAR_HEIGHT: f32 = 44.0;

struct CompanionRuntime {
    enabled: bool,
    auto_handoff: bool,
    watcher: Option<Watcher>,
    rx: Option<Receiver<CompanionEvent>>,
    popup: Option<WindowHandle<CompanionBarView>>,
    dismissed_hwnd: isize,
    handoff_handled_hwnd: isize,
    handoff_active_hwnd: isize,
    poll_running: bool,
}

impl Default for CompanionRuntime {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_handoff: true,
            watcher: None,
            rx: None,
            popup: None,
            dismissed_hwnd: 0,
            handoff_handled_hwnd: 0,
            handoff_active_hwnd: 0,
            poll_running: false,
        }
    }
}

impl Global for CompanionRuntime {}

/// Enable/disable the third-party System Dialog Companion and update Auto-Handoff mode dynamically.
pub(crate) fn configure(enabled: bool, auto_handoff: bool, cx: &mut App) {
    if !cx.has_global::<CompanionRuntime>() {
        cx.set_global(CompanionRuntime::default());
    }
    cx.global_mut::<CompanionRuntime>().auto_handoff = auto_handoff;
    let already = cx.global::<CompanionRuntime>().enabled;
    if already == enabled {
        return;
    }
    if enabled {
        match Watcher::start() {
            Ok((watcher, rx)) => {
                let rt = cx.global_mut::<CompanionRuntime>();
                rt.enabled = true;
                rt.watcher = Some(watcher);
                rt.rx = Some(rx);
                rt.dismissed_hwnd = 0;
                rt.handoff_handled_hwnd = 0;
                rt.handoff_active_hwnd = 0;
                if !rt.poll_running {
                    rt.poll_running = true;
                    start_poll_loop(cx);
                }
            }
            Err(_) => {
                cx.global_mut::<CompanionRuntime>().enabled = false;
            }
        }
    } else {
        shutdown(cx);
    }
}

/// Stop the WinEvent hook thread and close any floating companion bar cleanly on app exit or disable.
pub(crate) fn shutdown(cx: &mut App) {
    if !cx.has_global::<CompanionRuntime>() {
        return;
    }
    let (mut watcher, popup) = {
        let rt = cx.global_mut::<CompanionRuntime>();
        rt.enabled = false;
        rt.rx = None;
        rt.dismissed_hwnd = 0;
        rt.handoff_handled_hwnd = 0;
        rt.handoff_active_hwnd = 0;
        (rt.watcher.take(), rt.popup.take())
    };
    win_companion::set_own_companion_hwnd(0);
    if let Some(handle) = popup {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
    if let Some(w) = watcher.as_mut() {
        w.stop();
    }
}

fn start_poll_loop(cx: &mut App) {
    cx.spawn(async move |cx| {
        loop {
            Timer::after(Duration::from_millis(60)).await;
            let keep = cx
                .update(|cx| {
                    if !cx.has_global::<CompanionRuntime>() {
                        return false;
                    }
                    let enabled = cx.global::<CompanionRuntime>().enabled;
                    if !enabled {
                        cx.global_mut::<CompanionRuntime>().poll_running = false;
                        return false;
                    }
                    let mut events = Vec::new();
                    let mut disconnected = false;
                    if let Some(rx) = cx.global::<CompanionRuntime>().rx.as_ref() {
                        loop {
                            match rx.try_recv() {
                                Ok(ev) => events.push(ev),
                                Err(TryRecvError::Empty) => break,
                                Err(TryRecvError::Disconnected) => {
                                    disconnected = true;
                                    break;
                                }
                            }
                        }
                    }
                    for ev in events {
                        handle_event(ev, cx);
                    }
                    if disconnected {
                        shutdown(cx);
                        cx.global_mut::<CompanionRuntime>().poll_running = false;
                        return false;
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
            let (dismissed, auto_handoff, already_handled) = {
                let rt = cx.global::<CompanionRuntime>();
                (
                    rt.dismissed_hwnd == dialog.hwnd,
                    rt.auto_handoff,
                    rt.handoff_handled_hwnd == dialog.hwnd || rt.handoff_active_hwnd == dialog.hwnd,
                )
            };
            if dismissed {
                return;
            }
            if auto_handoff && !already_handled {
                launch_filesmate_handoff(dialog, true, cx);
            } else {
                show_or_update_bar(dialog, cx);
            }
        }
        CompanionEvent::Updated(dialog) => {
            let rt = cx.global::<CompanionRuntime>();
            if rt.dismissed_hwnd == dialog.hwnd || rt.handoff_active_hwnd == dialog.hwnd {
                return;
            }
            show_or_update_bar(dialog, cx);
        }
        CompanionEvent::Detached(hwnd) => {
            {
                let rt = cx.global_mut::<CompanionRuntime>();
                if rt.dismissed_hwnd == hwnd {
                    rt.dismissed_hwnd = 0;
                }
                if rt.handoff_handled_hwnd == hwnd {
                    rt.handoff_handled_hwnd = 0;
                }
                if rt.handoff_active_hwnd == hwnd {
                    rt.handoff_active_hwnd = 0;
                }
            }
            close_companion_bar(cx);
        }
    }
}

fn launch_filesmate_handoff(dialog: ExternalDialog, cancel_native_on_cancel: bool, cx: &mut App) {
    {
        let rt = cx.global_mut::<CompanionRuntime>();
        rt.handoff_handled_hwnd = dialog.hwnd;
        rt.handoff_active_hwnd = dialog.hwnd;
    }
    close_companion_bar(cx);

    let target_hwnd = dialog.hwnd;
    let handoff = ExternalHandoff {
        target_hwnd,
        target_rect: dialog.rect,
    };
    let initial_dir = dialog.current_dir.clone();
    let title = if dialog.title.trim().is_empty() {
        match dialog.kind {
            ExternalDialogKind::Open => "打开文件".to_owned(),
            ExternalDialogKind::Save => "保存文件".to_owned(),
            ExternalDialogKind::SelectFolder => "选择文件夹".to_owned(),
        }
    } else {
        dialog.title.clone()
    };

    let reply = match dialog.kind {
        ExternalDialogKind::Save => file_dialog::prompt_handoff_save(
            title,
            initial_dir,
            dialog.initial_filename.clone(),
            handoff,
            cx,
        ),
        ExternalDialogKind::SelectFolder => {
            file_dialog::prompt_handoff_paths(title, true, false, initial_dir, handoff, cx)
        }
        ExternalDialogKind::Open => {
            file_dialog::prompt_handoff_paths(title, false, true, initial_dir, handoff, cx)
        }
    };

    let fallback_dialog = dialog;
    cx.spawn(async move |cx| {
        let result = reply.await;
        let outcome = match result {
            Ok(Ok(Some(out))) => out,
            _ => HandoffOutcome::Canceled,
        };
        let _ = cx.update(|cx| {
            if cx.has_global::<CompanionRuntime>() {
                let rt = cx.global_mut::<CompanionRuntime>();
                if rt.handoff_active_hwnd == target_hwnd {
                    rt.handoff_active_hwnd = 0;
                }
            }
            match outcome {
                HandoffOutcome::Selected(paths) => {
                    cx.background_executor()
                        .spawn(async move {
                            let _ = win_companion::submit_paths_to_dialog(target_hwnd, &paths);
                        })
                        .detach();
                }
                HandoffOutcome::SwitchToSystem => {
                    win_companion::focus_dialog(target_hwnd);
                    if win_companion::is_dialog_alive(target_hwnd) {
                        let latest = win_companion::classify_dialog(target_hwnd)
                            .unwrap_or_else(|| fallback_dialog.clone());
                        show_or_update_bar(latest, cx);
                    }
                }
                HandoffOutcome::Canceled => {
                    if cancel_native_on_cancel && win_companion::is_dialog_alive(target_hwnd) {
                        win_companion::cancel_dialog(target_hwnd);
                    } else if win_companion::is_dialog_alive(target_hwnd) {
                        win_companion::focus_dialog(target_hwnd);
                        let latest = win_companion::classify_dialog(target_hwnd)
                            .unwrap_or_else(|| fallback_dialog.clone());
                        show_or_update_bar(latest, cx);
                    }
                }
            }
        });
    })
    .detach();
}

fn collect_companion_shortcuts(cx: &App) -> Vec<(String, PathBuf, bool)> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for dir in file_dialog::open_tab_directories(cx) {
        if dir.is_dir() {
            let key = dir.to_string_lossy().to_ascii_lowercase();
            if seen.insert(key) {
                let name = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| dir.display().to_string());
                out.push((name, dir, true));
                if out.len() >= 4 {
                    break;
                }
            }
        }
    }
    if cx.has_global::<crate::shared_preferences::Shared>() {
        let prefs = &crate::shared_preferences::entity(cx).read(cx).prefs;
        for pin in &prefs.navigation.pins {
            if out.len() >= 6 {
                break;
            }
            if pin.directory.path.is_dir() {
                let key = pin.directory.path.to_string_lossy().to_ascii_lowercase();
                if seen.insert(key) {
                    let label = crate::known_folder_labels::pin_caption(pin).to_owned();
                    out.push((label, pin.directory.path.clone(), false));
                }
            }
        }
    }
    for (folder, label) in [
        (fm_settings::DefaultPinnedFolder::Desktop, "桌面"),
        (fm_settings::DefaultPinnedFolder::Downloads, "下载"),
    ] {
        if out.len() >= 6 {
            break;
        }
        if let Ok(path) = crate::known_folder_labels::current_path(folder) {
            if path.is_dir() {
                let key = path.to_string_lossy().to_ascii_lowercase();
                if seen.insert(key) {
                    out.push((label.to_owned(), path, false));
                }
            }
        }
    }
    out
}

fn show_or_update_bar(dialog: ExternalDialog, cx: &mut App) {
    let shortcuts = collect_companion_shortcuts(cx);
    if let Some(handle) = cx.global::<CompanionRuntime>().popup {
        let updated = handle.update(cx, |view, window, cx| {
            view.dialog = dialog.clone();
            view.shortcuts = shortcuts.clone();
            let hwnd = host_search::native_window_handle(window);
            win_companion::set_own_companion_hwnd(hwnd);
            win_companion::position_companion_window(hwnd, dialog.rect, BAR_HEIGHT);
            cx.notify();
        });
        if updated.is_ok() {
            return;
        }
        cx.global_mut::<CompanionRuntime>().popup = None;
    }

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
            let hwnd = host_search::native_window_handle(window);
            win_companion::set_own_companion_hwnd(hwnd);
            win_companion::make_no_activate_topmost(hwnd);
            win_companion::position_companion_window(hwnd, target_rect, BAR_HEIGHT);
            // Re-apply topmost no-activate geometry on next tick after GPUI finishes initial ShowWindow.
            cx.defer(move |_| {
                win_companion::make_no_activate_topmost(hwnd);
                win_companion::position_companion_window(hwnd, target_rect, BAR_HEIGHT);
            });
            cx.new(|_| CompanionBarView {
                dialog,
                shortcuts,
                theme,
                feedback: None,
            })
        },
    );
    if let Ok(handle) = opened {
        cx.global_mut::<CompanionRuntime>().popup = Some(handle);
    }
}

struct CompanionBarView {
    dialog: ExternalDialog,
    shortcuts: Vec<(String, PathBuf, bool)>,
    theme: Entity<ThemeSnapshot>,
    feedback: Option<String>,
}

impl CompanionBarView {
    fn jump_folder(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let hwnd = self.dialog.hwnd;
        let preserve_name = self.dialog.kind == ExternalDialogKind::Save;
        let task = cx.background_executor().spawn(async move {
            win_companion::navigate_dialog(hwnd, &folder, preserve_name)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.feedback = result.err();
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_with_filesmate(&mut self, cx: &mut Context<Self>) {
        let dialog = win_companion::classify_dialog(self.dialog.hwnd)
            .unwrap_or_else(|| self.dialog.clone());
        cx.defer(move |cx| {
            launch_filesmate_handoff(dialog, false, cx);
        });
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hwnd = self.dialog.hwnd;
        if cx.has_global::<CompanionRuntime>() {
            let rt = cx.global_mut::<CompanionRuntime>();
            rt.dismissed_hwnd = hwnd;
            rt.popup = None;
        }
        win_companion::set_own_companion_hwnd(0);
        window.remove_window();
    }
}

impl Render for CompanionBarView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let border = ui_style::blend(t.accent, t.border, 0.42);
        let hover_bg = ui_style::blend(t.accent, t.panel, 0.14);

        let mut chips = div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(5.));

        for (idx, (label, path, is_tab)) in self.shortcuts.iter().enumerate() {
            let target = path.clone();
            let chip_bg = if *is_tab {
                rgba((t.accent << 8) | 0x18)
            } else {
                rgb(t.panel).into()
            };
            let chip_border = if *is_tab {
                rgba((t.accent << 8) | 0x45)
            } else {
                rgba((t.border << 8) | 0x80)
            };
            let chip_fg = if *is_tab { t.accent } else { t.text };
            chips = chips.child(
                div()
                    .id(("companion-chip", idx))
                    .h(px(28.))
                    .px(px(9.))
                    .rounded(px(radii.control.max(6.)))
                    .border_1()
                    .border_color(chip_border)
                    .bg(chip_bg)
                    .cursor_pointer()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(12.))
                    .font_weight(if *is_tab {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(chip_fg))
                    .hover(move |s| s.bg(rgb(hover_bg)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.jump_folder(target.clone(), cx);
                    }))
                    .child(ui_style::glyph(
                        if *is_tab { Glyph::Folder } else { Glyph::Pin },
                        12.,
                        if *is_tab { t.accent } else { t.muted },
                    ))
                    .child(label.clone()),
            );
        }

        let pick_label = match self.dialog.kind {
            ExternalDialogKind::Save => "用 FilesMate 保存",
            ExternalDialogKind::SelectFolder => "用 FilesMate 选文件夹",
            ExternalDialogKind::Open => "用 FilesMate 选文件",
        };

        div()
            .id("filesmate-dialog-companion-bar")
            .size_full()
            .px(px(10.))
            .rounded(px(8.))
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
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(crate::ui_icons::brand(18.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(t.accent))
                            .child("FilesMate"),
                    ),
            )
            .child(div().w(px(1.)).h(px(18.)).bg(rgba((t.border << 8) | 0x90)))
            .child(chips)
            .when_some(self.feedback.clone(), |d, msg| {
                d.child(
                    div()
                        .max_w(px(150.))
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(rgb(0xd13438))
                        .child(msg),
                )
            })
            .child(
                div()
                    .id("companion-pick-filesmate")
                    .h(px(28.))
                    .px(px(11.))
                    .rounded(px(radii.control.max(6.)))
                    .bg(rgb(t.accent))
                    .text_color(rgb(0xffffff))
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(12.))
                    .cursor_pointer()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .hover(move |s| s.opacity(0.92))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pick_with_filesmate(cx);
                    }))
                    .child(ui_style::glyph(Glyph::Open, 12., 0xffffff))
                    .child(pick_label),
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
