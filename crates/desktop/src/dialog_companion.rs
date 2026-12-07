//! Floating, zero-focus-stealing FilesMate Companion Dock for third-party Windows Open/Save/Folder dialogs.
//! Lets users jump any app's file dialog straight to their open FilesMate tabs & bookmarks,
//! or open FilesMate's full unified file dialog and hand the chosen path straight back.
use crate::{file_dialog, host_search, ui_catalog::Glyph, ui_style};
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
    "在其他软件打开或保存文件时，自动停靠 FilesMate 快捷跳转栏，一键切到已打开标签页或改用 FilesMate 选择文件。";

const BAR_HEIGHT: f32 = 44.0;

struct CompanionRuntime {
    enabled: bool,
    watcher: Option<Watcher>,
    rx: Option<Receiver<CompanionEvent>>,
    popup: Option<WindowHandle<CompanionBarView>>,
    dismissed_hwnd: isize,
    poll_running: bool,
}

impl Default for CompanionRuntime {
    fn default() -> Self {
        Self {
            enabled: false,
            watcher: None,
            rx: None,
            popup: None,
            dismissed_hwnd: 0,
            poll_running: false,
        }
    }
}

impl Global for CompanionRuntime {}

/// Enable or disable the third-party System Dialog Companion dynamically (e.g. startup or Settings toggle).
pub(crate) fn configure(enabled: bool, cx: &mut App) {
    if !cx.has_global::<CompanionRuntime>() {
        cx.set_global(CompanionRuntime::default());
    }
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
            Timer::after(Duration::from_millis(80)).await;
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

fn handle_event(event: CompanionEvent, cx: &mut App) {
    match event {
        CompanionEvent::Attached(dialog) | CompanionEvent::Updated(dialog) => {
            if cx.global::<CompanionRuntime>().dismissed_hwnd == dialog.hwnd {
                return;
            }
            show_or_update_bar(dialog, cx);
        }
        CompanionEvent::Detached(hwnd) => {
            let popup = {
                let rt = cx.global_mut::<CompanionRuntime>();
                if rt.dismissed_hwnd == hwnd {
                    rt.dismissed_hwnd = 0;
                }
                rt.popup.take()
            };
            win_companion::set_own_companion_hwnd(0);
            if let Some(handle) = popup {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            }
        }
    }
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
    let width_logical = ((dialog.rect.width() as f32) / scale).clamp(460.0, 880.0);
    let initial_bounds = Bounds {
        origin: point(px((dialog.rect.left as f32) / scale), px((dialog.rect.bottom as f32) / scale + 6.0)),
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
        let target_hwnd = self.dialog.hwnd;
        let initial_dir = self.dialog.current_dir.clone();
        match self.dialog.kind {
            ExternalDialogKind::Save => {
                let start = initial_dir.unwrap_or_else(|| {
                    std::env::var_os("USERPROFILE")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| PathBuf::from("C:\\"))
                });
                let reply = file_dialog::prompt_for_new_path(&start, Some("未命名文件"), cx);
                cx.spawn(async move |this, cx| {
                    if let Ok(Ok(Some(path))) = reply.await {
                        let res = cx
                            .background_executor()
                            .spawn(async move { win_companion::submit_path_to_dialog(target_hwnd, &path) })
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            this.feedback = res.err();
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
            ExternalDialogKind::SelectFolder | ExternalDialogKind::Open => {
                let pick_folder = self.dialog.kind == ExternalDialogKind::SelectFolder;
                let opts = PathPromptOptions {
                    files: !pick_folder,
                    directories: pick_folder,
                    multiple: false,
                    prompt: Some(
                        if pick_folder {
                            "用 FilesMate 选择文件夹"
                        } else {
                            "用 FilesMate 选择文件"
                        }
                        .into(),
                    ),
                };
                let reply = file_dialog::prompt_for_paths_with_dir(opts, initial_dir, cx);
                cx.spawn(async move |this, cx| {
                    if let Ok(Ok(Some(paths))) = reply.await {
                        if let Some(first) = paths.into_iter().next() {
                            let res = cx
                                .background_executor()
                                .spawn(async move {
                                    win_companion::submit_path_to_dialog(target_hwnd, &first)
                                })
                                .await;
                            let _ = this.update(cx, |this, cx| {
                                this.feedback = res.err();
                                cx.notify();
                            });
                        }
                    }
                })
                .detach();
            }
        }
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
        let border = ui_style::blend(t.border, t.panel, 0.72);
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
            let tip_text = path.display().to_string();
            let tip_theme = t.clone();
            chips = chips.child(
                div()
                    .id(("companion-chip", idx))
                    .h(px(28.))
                    .max_w(px(136.))
                    .px(px(8.))
                    .rounded(px(radii.control.max(6.)))
                    .border_1()
                    .border_color(rgb(if *is_tab {
                        ui_style::blend(t.accent, t.border, 0.35)
                    } else {
                        border
                    }))
                    .bg(rgb(if *is_tab {
                        ui_style::blend(t.accent, t.panel, 0.08)
                    } else {
                        t.raised
                    }))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(5.))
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
                    .child(ui_style::glyph(
                        if *is_tab { Glyph::Folder } else { Glyph::Pin },
                        12.,
                        if *is_tab { t.accent } else { t.muted },
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px((t.font_size - 1.0).max(11.5)))
                            .text_color(rgb(t.text))
                            .child(label.clone()),
                    ),
            );
        }

        div()
            .id("filesmate-dialog-companion-bar")
            .size_full()
            .px(px(10.))
            .rounded(px(radii.surface.max(10.)))
            .border_1()
            .border_color(rgb(border))
            .bg(ui_style::role_surface(&t, ui_style::SurfaceRole::Floating))
            .font(ui_style::font(&t))
            .text_size(px((t.font_size - 1.0).max(11.5)))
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
                    .child(
                        div()
                            .size(px(22.))
                            .rounded(px(6.))
                            .bg(rgba((t.accent << 8) | 0x22))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(ui_style::glyph(Glyph::Folder, 12., t.accent)),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text))
                            .child("FilesMate"),
                    ),
            )
            .child(chips)
            .when_some(self.feedback.clone(), |d, err| {
                d.child(
                    div()
                        .max_w(px(140.))
                        .truncate()
                        .text_color(rgb(0xd13438))
                        .child(err),
                )
            })
            .child(
                div()
                    .id("companion-open-filesmate-picker")
                    .flex_none()
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(radii.control.max(6.)))
                    .bg(rgb(t.accent))
                    .text_color(rgb(0xffffff))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .font_weight(FontWeight::MEDIUM)
                    .hover(|s| s.opacity(0.92))
                    .on_click(cx.listener(|this, _, _, cx| this.pick_with_filesmate(cx)))
                    .child(ui_style::glyph(Glyph::Open, 12., 0xffffff))
                    .child("用 FilesMate 选择"),
            )
            .child(
                div()
                    .id("companion-dismiss")
                    .flex_none()
                    .size(px(24.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(rgba(0xe8112328)))
                    .on_click(cx.listener(|this, _, window, cx| this.dismiss(window, cx)))
                    .child(ui_style::glyph(Glyph::Close, 11., t.muted)),
            )
    }
}
