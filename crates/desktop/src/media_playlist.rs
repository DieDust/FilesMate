//! Persistent audio/video playback state and sibling-folder playlist queue.
use crate::ui_style;
use fm_contracts::{LocatedFile, ThemeSnapshot};
use fm_settings::localization::{Language, current};
use gpui::{prelude::*, *};
use std::{
    cmp::Ordering,
    path::{Path, PathBuf},
    sync::Mutex,
};

const MAX_PLAYLIST_ITEMS: usize = 500;

pub(crate) fn l10n(zh: &'static str, tw: &'static str, en: &'static str, ja: &'static str) -> &'static str {
    match current() {
        Language::ZhCn => zh,
        Language::ZhTw => tw,
        Language::En => en,
        Language::Ja => ja,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PlayMode {
    #[default]
    ListLoop,
    SingleLoop,
    Shuffle,
}

impl PlayMode {
    pub(crate) fn from_str(raw: &str) -> Self {
        match raw {
            "single_loop" => Self::SingleLoop,
            "shuffle" => Self::Shuffle,
            _ => Self::ListLoop,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::ListLoop => "list_loop",
            Self::SingleLoop => "single_loop",
            Self::Shuffle => "shuffle",
        }
    }

    pub(crate) fn cycle(self) -> Self {
        match self {
            Self::ListLoop => Self::SingleLoop,
            Self::SingleLoop => Self::Shuffle,
            Self::Shuffle => Self::ListLoop,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::ListLoop => l10n("列表循环", "列表循環", "Repeat all", "全曲リピート"),
            Self::SingleLoop => l10n("单曲循环", "單曲循環", "Repeat one", "1曲リピート"),
            Self::Shuffle => l10n("随机播放", "隨機播放", "Shuffle", "シャッフル"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct LiveMediaPrefs {
    volume: f64,
    muted: bool,
    mode: PlayMode,
    revision: u64,
}

static LIVE_MEDIA_PREFS: Mutex<LiveMediaPrefs> = Mutex::new(LiveMediaPrefs {
    volume: 0.5,
    muted: false,
    mode: PlayMode::ListLoop,
    revision: 0,
});

pub(crate) fn load_media_prefs(cx: &App) -> (f64, bool, PlayMode, u64) {
    let mut guard = LIVE_MEDIA_PREFS.lock().unwrap_or_else(|e| e.into_inner());
    if guard.revision == 0
        && let Some(shared) = cx.try_global::<crate::shared_preferences::Shared>()
    {
        let p = &shared.0.read(cx).prefs;
        guard.volume = p.media_volume();
        guard.muted = p.media_muted();
        guard.mode = PlayMode::from_str(p.media_play_mode());
        guard.revision = 1;
    }
    (guard.volume, guard.muted, guard.mode, guard.revision)
}

pub(crate) fn live_media_prefs() -> (f64, bool, PlayMode, u64) {
    let guard = LIVE_MEDIA_PREFS.lock().unwrap_or_else(|e| e.into_inner());
    (guard.volume, guard.muted, guard.mode, guard.revision)
}

pub(crate) fn store_media_prefs(
    volume: f64,
    muted: bool,
    mode: PlayMode,
    persist_to_disk: bool,
    cx: &mut App,
) -> u64 {
    let volume = if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 0.5 };
    let rev = {
        let mut guard = LIVE_MEDIA_PREFS.lock().unwrap_or_else(|e| e.into_inner());
        guard.volume = volume;
        guard.muted = muted;
        guard.mode = mode;
        guard.revision = guard.revision.wrapping_add(1).max(1);
        guard.revision
    };
    if persist_to_disk
        && let Some(shared) = cx.try_global::<crate::shared_preferences::Shared>().map(|s| s.0.clone())
    {
        let current_prefs = &shared.read(cx).prefs;
        let changed = (current_prefs.media_volume() - volume).abs() >= 0.004
            || current_prefs.media_muted() != muted
            || current_prefs.media_play_mode() != mode.as_str();
        if changed {
            shared.update(cx, |state, cx| {
                state.change(
                    |p| {
                        p.extensions.insert(
                            fm_settings::runtime_preferences::MEDIA_VOLUME.into(),
                            serde_json::json!((volume * 1000.0).round() / 1000.0),
                        );
                        p.extensions.insert(
                            fm_settings::runtime_preferences::MEDIA_MUTED.into(),
                            serde_json::Value::Bool(muted),
                        );
                        p.extensions.insert(
                            fm_settings::runtime_preferences::MEDIA_PLAY_MODE.into(),
                            serde_json::Value::String(mode.as_str().into()),
                        );
                    },
                    cx,
                );
            });
        }
    }
    rev
}

#[derive(Clone, Debug)]
pub(crate) struct PlaylistItem {
    pub file: LocatedFile,
    pub title: String,
    pub ext: String,
}

impl PlaylistItem {
    pub(crate) fn from_file(file: LocatedFile) -> Self {
        let ext = file
            .path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_uppercase();
        let title = file
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                file.path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
        Self { file, title, ext }
    }
}

pub(crate) struct PlaylistState {
    pub entries: Vec<PlaylistItem>,
    pub current: Option<usize>,
    pub expanded: bool,
    pub loading: bool,
    pub scanned_dir: Option<PathBuf>,
    pub audio_only: bool,
    pub scroll: ScrollHandle,
    rng_state: u64,
}

impl Default for PlaylistState {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            current: None,
            expanded: false,
            loading: false,
            scanned_dir: None,
            audio_only: false,
            scroll: ScrollHandle::new(),
            rng_state: 0x9e37_79b9_7f4a_7c15,
        }
    }
}

impl PlaylistState {
    pub(crate) fn seed_with(&mut self, file: &LocatedFile, audio_only: bool) {
        self.audio_only = audio_only;
        if let Some(idx) = self.entries.iter().position(|e| same_path(&e.file.path, &file.path)) {
            self.current = Some(idx);
            return;
        }
        self.entries = vec![PlaylistItem::from_file(file.clone())];
        self.current = Some(0);
    }

    pub(crate) fn apply_scan(&mut self, dir: PathBuf, audio_only: bool, current: &LocatedFile, mut items: Vec<PlaylistItem>) {
        self.loading = false;
        self.scanned_dir = Some(dir);
        self.audio_only = audio_only;
        if !items.iter().any(|e| same_path(&e.file.path, &current.path)) {
            items.push(PlaylistItem::from_file(current.clone()));
            items.sort_by(|a, b| natural_cmp(&a.title, &b.title));
        }
        self.current = items.iter().position(|e| same_path(&e.file.path, &current.path));
        self.entries = items;
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn next_manual(&mut self, forward: bool, mode: PlayMode) -> Option<usize> {
        let len = self.entries.len();
        if len <= 1 {
            return None;
        }
        let cur = self.current.unwrap_or(0).min(len - 1);
        if mode == PlayMode::Shuffle && forward {
            return Some(self.pick_shuffle(cur, len));
        }
        let next = if forward {
            (cur + 1) % len
        } else {
            (cur + len - 1) % len
        };
        Some(next)
    }

    pub(crate) fn next_auto(&mut self, mode: PlayMode) -> Option<usize> {
        let len = self.entries.len();
        if len == 0 {
            return None;
        }
        let cur = self.current.unwrap_or(0).min(len - 1);
        match mode {
            PlayMode::SingleLoop => Some(cur),
            PlayMode::ListLoop => (len > 1).then_some((cur + 1) % len),
            PlayMode::Shuffle => (len > 1).then(|| self.pick_shuffle(cur, len)),
        }
    }

    fn pick_shuffle(&mut self, current: usize, len: usize) -> usize {
        // xorshift64* for deterministic, fast, allocation-free non-repeating shuffle steps
        self.rng_state ^= self.rng_state >> 12;
        self.rng_state ^= self.rng_state << 25;
        self.rng_state ^= self.rng_state >> 27;
        let candidate = (self.rng_state.wrapping_mul(0x2545_f491_4f6c_dd1d) as usize) % (len - 1);
        if candidate >= current { candidate + 1 } else { candidate }
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

/// Natural numeric sort (e.g. "02 Track" < "10 Track").
pub(crate) fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek(), bi.peek()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(&ac), Some(&bc)) if ac.is_ascii_digit() && bc.is_ascii_digit() => {
                let mut an = 0u128;
                let mut alen = 0usize;
                while let Some(&c) = ai.peek() {
                    if !c.is_ascii_digit() { break; }
                    an = an.saturating_mul(10).saturating_add((c as u8 - b'0') as u128);
                    alen += 1;
                    ai.next();
                }
                let mut bn = 0u128;
                let mut blen = 0usize;
                while let Some(&c) = bi.peek() {
                    if !c.is_ascii_digit() { break; }
                    bn = bn.saturating_mul(10).saturating_add((c as u8 - b'0') as u128);
                    blen += 1;
                    bi.next();
                }
                match an.cmp(&bn).then_with(|| alen.cmp(&blen)) {
                    Ordering::Equal => continue,
                    other => return other,
                }
            }
            (Some(&ac), Some(&bc)) => {
                let ord = ac.to_lowercase().cmp(bc.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                ai.next();
                bi.next();
            }
        }
    }
}

pub(crate) fn scan_sibling_media(current: &LocatedFile, audio_only: bool) -> (PathBuf, Vec<PlaylistItem>) {
    let Some(parent) = current.path.parent() else {
        return (PathBuf::new(), vec![PlaylistItem::from_file(current.clone())]);
    };
    let mut paths: Vec<PathBuf> = Vec::new();
    if let Ok(read) = std::fs::read_dir(parent) {
        for entry in read.flatten() {
            if paths.len() >= MAX_PLAYLIST_ITEMS {
                break;
            }
            let path = entry.path();
            if !fm_application::is_media(&path) {
                continue;
            }
            let is_audio = super::is_audio_file(&path);
            if is_audio != audio_only {
                continue;
            }
            if entry.file_type().is_ok_and(|ft| ft.is_file()) {
                paths.push(path);
            }
        }
    }
    paths.sort_by(|a, b| {
        let an = a.file_name().unwrap_or_default().to_string_lossy();
        let bn = b.file_name().unwrap_or_default().to_string_lossy();
        natural_cmp(&an, &bn)
    });
    let mut items = Vec::with_capacity(paths.len());
    for path in paths {
        let located = if same_path(&path, &current.path) {
            current.clone()
        } else {
            fm_platform_windows::locate(&path).unwrap_or_else(|_| LocatedFile {
                id: fm_contracts::FileId { volume: 0, object: 0 },
                path: path.clone(),
            })
        };
        items.push(PlaylistItem::from_file(located));
    }
    (parent.to_path_buf(), items)
}

pub(crate) fn track_step_icon(next: bool, ink: u32) -> impl IntoElement {
    canvas(|_, _, _| (), move |bounds, _, window, _| {
        let o = bounds.origin;
        if next {
            let mut tri = PathBuilder::fill();
            tri.move_to(o + point(px(3.0), px(3.0)));
            tri.line_to(o + point(px(10.5), px(8.0)));
            tri.line_to(o + point(px(3.0), px(13.0)));
            tri.close();
            if let Ok(p) = tri.build() {
                window.paint_path(p, rgb(ink));
            }
            window.paint_quad(
                fill(Bounds::new(o + point(px(11.5), px(3.2)), size(px(2.0), px(9.6))), rgb(ink))
                    .corner_radii(px(1.0)),
            );
        } else {
            window.paint_quad(
                fill(Bounds::new(o + point(px(2.5), px(3.2)), size(px(2.0), px(9.6))), rgb(ink))
                    .corner_radii(px(1.0)),
            );
            let mut tri = PathBuilder::fill();
            tri.move_to(o + point(px(13.0), px(3.0)));
            tri.line_to(o + point(px(5.5), px(8.0)));
            tri.line_to(o + point(px(13.0), px(13.0)));
            tri.close();
            if let Ok(p) = tri.build() {
                window.paint_path(p, rgb(ink));
            }
        }
    })
    .size(px(16.))
}

pub(crate) fn play_mode_icon(mode: PlayMode, ink: u32) -> impl IntoElement {
    canvas(|_, _, _| (), move |bounds, _, window, _| {
        let o = bounds.origin;
        match mode {
            PlayMode::ListLoop | PlayMode::SingleLoop => {
                let mut stroke = PathBuilder::stroke(px(1.5));
                stroke.move_to(o + point(px(3.0), px(6.0)));
                stroke.line_to(o + point(px(3.0), px(4.5)));
                stroke.line_to(o + point(px(12.5), px(4.5)));
                stroke.move_to(o + point(px(10.2), px(2.3)));
                stroke.line_to(o + point(px(12.8), px(4.5)));
                stroke.line_to(o + point(px(10.2), px(6.7)));
                stroke.move_to(o + point(px(13.0), px(10.0)));
                stroke.line_to(o + point(px(13.0), px(11.5)));
                stroke.line_to(o + point(px(3.5), px(11.5)));
                stroke.move_to(o + point(px(5.8), px(9.3)));
                stroke.line_to(o + point(px(3.2), px(11.5)));
                stroke.line_to(o + point(px(5.8), px(13.7)));
                if let Ok(p) = stroke.build() {
                    window.paint_path(p, rgb(ink));
                }
                if mode == PlayMode::SingleLoop {
                    window.paint_quad(
                        fill(Bounds::new(o + point(px(7.2), px(6.2)), size(px(1.7), px(3.8))), rgb(ink))
                            .corner_radii(px(0.8)),
                    );
                }
            }
            PlayMode::Shuffle => {
                let mut stroke = PathBuilder::stroke(px(1.5));
                stroke.move_to(o + point(px(2.5), px(4.5)));
                stroke.line_to(o + point(px(5.5), px(4.5)));
                stroke.line_to(o + point(px(10.5), px(11.5)));
                stroke.line_to(o + point(px(13.2), px(11.5)));
                stroke.move_to(o + point(px(11.2), px(9.5)));
                stroke.line_to(o + point(px(13.5), px(11.5)));
                stroke.line_to(o + point(px(11.2), px(13.5)));

                stroke.move_to(o + point(px(2.5), px(11.5)));
                stroke.line_to(o + point(px(5.5), px(11.5)));
                stroke.line_to(o + point(px(10.5), px(4.5)));
                stroke.line_to(o + point(px(13.2), px(4.5)));
                stroke.move_to(o + point(px(11.2), px(2.5)));
                stroke.line_to(o + point(px(13.5), px(4.5)));
                stroke.line_to(o + point(px(11.2), px(6.5)));
                if let Ok(p) = stroke.build() {
                    window.paint_path(p, rgb(ink));
                }
            }
        }
    })
    .size(px(16.))
}

pub(crate) fn playlist_icon(ink: u32) -> impl IntoElement {
    canvas(|_, _, _| (), move |bounds, _, window, _| {
        let o = bounds.origin;
        for (y, w) in [(3.5, 10.5), (7.5, 10.5), (11.5, 6.5)] {
            window.paint_quad(
                fill(Bounds::new(o + point(px(2.5), px(y)), size(px(w), px(1.6))), rgb(ink))
                    .corner_radii(px(0.8)),
            );
        }
        let mut tri = PathBuilder::fill();
        tri.move_to(o + point(px(10.6), px(9.8)));
        tri.line_to(o + point(px(14.0), px(12.2)));
        tri.line_to(o + point(px(10.6), px(14.5)));
        tri.close();
        if let Ok(p) = tri.build() {
            window.paint_path(p, rgb(ink));
        }
    })
    .size(px(16.))
}

pub(crate) fn render_playlist_drawer(
    state: &PlaylistState,
    play_mode: PlayMode,
    playing: bool,
    sidebar: bool,
    theme: &ThemeSnapshot,
    on_select: std::rc::Rc<dyn Fn(usize, &mut App)>,
    on_close: std::rc::Rc<dyn Fn(&mut Window, &mut App)>,
) -> Div {
    let radii = ui_style::CornerRadii::new(theme);
    let divider = rgb(ui_style::blend(theme.border, theme.panel, 0.56));
    let header_bg = ui_style::surface(theme, ui_style::blend(theme.sidebar, theme.raised, 0.45));
    let hover_bg = ui_style::command_hover_surface(theme, false);
    let active_bg = ui_style::surface(theme, theme.selected);
    let badge_bg = rgb(ui_style::blend(theme.text, theme.panel, 0.08));
    let count = state.entries.len();
    let unit = if state.audio_only {
        l10n("首", "首", "tracks", "曲")
    } else {
        l10n("个视频", "個影片", "videos", "本")
    };
    let heading = format!(
        "{} · {} {}",
        l10n("播放列表", "播放清單", "Playlist", "プレイリスト"),
        count,
        unit
    );
    let close_hint = l10n("收起播放列表", "收起播放清單", "Hide playlist", "プレイリストを閉じる");
    let close_theme = theme.clone();

    let mut rows = div()
        .id("media-playlist-scroll")
        .w_full()
        .min_w_0()
        .when(sidebar, |d| d.flex_1().min_h_0())
        .when(!sidebar, |d| d.max_h(px(188.)).min_h_0())
        .overflow_y_scroll()
        .overflow_x_hidden()
        .track_scroll(&state.scroll)
        // GPUI's built-in scroll listener runs first in bubble phase; stop propagation here
        // so wheel input over the playlist never leaks out to volume sliders or parent panes.
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
        .p(px(6.))
        .flex()
        .flex_col()
        .gap(px(2.));

    for (idx, item) in state.entries.iter().enumerate() {
        let is_current = state.current == Some(idx);
        let select_cb = on_select.clone();
        let row_bg = if is_current { active_bg } else { gpui::transparent_black() };
        let title_ink = if is_current { theme.accent } else { theme.text };
        let leading: AnyElement = if is_current {
            if playing {
                // Crisp 3-bar active equalizer badge
                div()
                    .w(px(20.))
                    .h(px(14.))
                    .flex_none()
                    .flex()
                    .items_end()
                    .justify_center()
                    .gap(px(2.))
                    .child(div().w(px(2.5)).h(px(7.)).rounded_full().bg(rgb(theme.accent)))
                    .child(div().w(px(2.5)).h(px(12.)).rounded_full().bg(rgb(theme.accent)))
                    .child(div().w(px(2.5)).h(px(9.)).rounded_full().bg(rgb(theme.accent)))
                    .into_any_element()
            } else {
                div()
                    .w(px(20.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(super::playback_icon(false, theme.accent))
                    .into_any_element()
            }
        } else {
            div()
                .w(px(20.))
                .flex_none()
                .text_center()
                .font_family("Consolas")
                .text_size(px((theme.details_font_size - 1.0).max(10.5)))
                .text_color(rgb(theme.muted))
                .child(format!("{:02}", idx + 1))
                .into_any_element()
        };

        rows = rows.child(
            div()
                .id(("media-playlist-row", idx))
                .relative()
                .w_full()
                .min_w_0()
                .h(px(30.))
                .flex_none()
                .px(px(8.))
                .rounded(px(radii.row))
                .bg(row_bg)
                .cursor_pointer()
                .when(!is_current, |d| d.hover(move |s| s.bg(hover_bg)))
                .flex()
                .items_center()
                .gap(px(7.))
                .when(is_current, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(2.))
                            .top(px(6.))
                            .bottom(px(6.))
                            .w(px(2.5))
                            .rounded_full()
                            .bg(rgb(theme.accent)),
                    )
                })
                .child(leading)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_color(rgb(title_ink))
                        .when(is_current, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(crate::ui_elided_label::label(
                            item.title.clone(),
                            (theme.details_font_size - 0.2).max(11.5),
                            crate::ui_elided_label::Elide::Tail,
                        )),
                )
                .when(!item.ext.is_empty(), |d| {
                    d.child(
                        div()
                            .flex_none()
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(badge_bg)
                            .font_family("Consolas")
                            .text_size(px(9.5))
                            .text_color(rgb(if is_current { theme.accent } else { theme.muted }))
                            .child(item.ext.clone()),
                    )
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    select_cb(idx, cx);
                    cx.stop_propagation();
                }),
        );
    }

    crate::preview_window::body_style::panel(div(), theme, theme.raised)
        .w_full()
        .min_w_0()
        .when(sidebar, |d| d.flex_1().min_h_0())
        .when(!sidebar, |d| d.flex_none())
        .overflow_hidden()
        .flex()
        .flex_col()
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
        .child(
            div()
                .w_full()
                .h(px(30.))
                .flex_none()
                .px(px(10.))
                .bg(header_bg)
                .border_b_1()
                .border_color(divider)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(playlist_icon(theme.accent))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px((theme.details_font_size - 0.5).max(11.5)))
                                .text_color(rgb(theme.text))
                                .child(heading),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded_full()
                                .bg(rgba((theme.accent << 8) | 0x1a))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(theme.accent))
                                .child(play_mode.label()),
                        )
                        .child(
                            div()
                                .id("media-playlist-close")
                                .size(px(22.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(move |s| s.bg(hover_bg))
                                .tooltip(move |_, cx| {
                                    cx.new(|_| ui_style::Hint {
                                        text: close_hint.to_owned(),
                                        theme: close_theme.clone(),
                                    })
                                    .into()
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, w, cx| {
                                    on_close(w, cx);
                                    cx.stop_propagation();
                                })
                                .child(ui_style::glyph(crate::ui_catalog::Glyph::Close, 11., theme.muted)),
                        ),
                ),
        )
        .child(rows)
}
