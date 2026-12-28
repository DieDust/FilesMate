//! Interactive diagnostics with per-session opt-in recording.
//!
//! Enabling Detailed Debug Mode records up to 1,500 recent events in memory and
//! writes rolling JSONL under `%LOCALAPPDATA%\FilesMate\diagnostics\`.
//! - Live state snapshot collector across all open FilesMate windows/panes/tabs
//!   (directory path, rows, cache_len, pending_pages, relocating, ticket, revision, state).
//! - One-click export of a self-contained report folder (`SUMMARY.md` + `events.jsonl`
//!   + `live-state.json`) with optional deterministic privacy path masking (ideal when
//!   sharing logs involving confidential drawings or work folders).

use fm_settings::localization::{format as localize, tr};
use crate::{Browser, input, ui_catalog::Glyph, ui_style};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_MEMORY_EVENTS: usize = 1_500;
const MAX_LOG_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LOG_FILES: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Category {
    Action,
    Directory,
    Shell,
    Window,
    Anomaly,
}

impl Category {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Action => tr("用户操作"),
            Self::Directory => tr("目录状态"),
            Self::Shell => tr("系统/右键"),
            Self::Window => tr("窗口/焦点"),
            Self::Anomaly => tr("异常告警"),
        }
    }

    fn badge_colors(self, dark: bool) -> (u32, u32) {
        match (self, dark) {
            (Self::Anomaly, false) => (0xfee2e2, 0xb91c1c),
            (Self::Anomaly, true) => (0x451a1a, 0xfca5a5),
            (Self::Action, false) => (0xdcfce7, 0x15803d),
            (Self::Action, true) => (0x143322, 0x86efac),
            (Self::Directory, false) => (0xdbeafe, 0x1d4ed8),
            (Self::Directory, true) => (0x172554, 0x93c5fd),
            (Self::Shell, false) => (0xfef3c7, 0xb45309),
            (Self::Shell, true) => (0x451a03, 0xfcd34d),
            (Self::Window, false) => (0xf3e8ff, 0x7e22ce),
            (Self::Window, true) => (0x3b0764, 0xd8b4fe),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct DiagEvent {
    pub seq: u64,
    pub ts_ms: u64,
    pub uptime_ms: u64,
    pub time_label: String,
    pub category: Category,
    pub event: String,
    pub summary: String,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct TabSnapshot {
    pub index: usize,
    pub active: bool,
    pub session_id: u64,
    pub kind: String,
    pub directory: String,
    pub load_state: String,
    pub relocating: bool,
    pub unavailable: bool,
    pub sleeping: bool,
    pub projection_current: bool,
    pub directory_ticket: Option<String>,
    pub query_generation: u64,
    pub view_ticket: Option<String>,
    pub view_revision: Option<u64>,
    pub view_rows: usize,
    pub view_total: usize,
    pub view_selected: usize,
    pub view_state: Option<String>,
    pub cache_len: usize,
    pub pending_pages: Vec<usize>,
    pub pending_pages_age_ms: Option<u64>,
    pub filter: String,
    pub query: Option<String>,
    pub sort: String,
    pub blank_cache_anomaly: bool,
    pub stale_search_anomaly: bool,
    pub search: Option<SearchState>,
}

/// Keep the visible draft separate from the accepted query. Event history
/// stores counts only. Text below participates in the report's privacy switch.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct SearchState {
    pub scope: String,
    pub descending: bool,
    pub extensions: String,
    pub category: String,
    pub size_filter: bool,
    pub date_filter: bool,
    pub editor_query: Option<String>,
    pub editor_extensions: Option<String>,
    pub filter_phase: Option<&'static str>,
}

pub(crate) fn stale_search(active_query:bool,current:bool,stopped:bool,rows:usize)->bool {
    active_query && !current && stopped && rows>0
}

impl TabSnapshot {
    fn anomalous(&self)->bool {self.blank_cache_anomaly || self.stale_search_anomaly}
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct WindowSnapshot {
    pub hwnd: isize,
    pub role: String,
    pub active_tab: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_item_disabled_reason: Option<String>,
    pub tabs: Vec<TabSnapshot>,
}

struct Recorder {
    recycle: VecDeque<serde_json::Value>,
    started: Instant,
    next_seq: u64,
    events: VecDeque<DiagEvent>,
    snapshots: BTreeMap<u64, WindowSnapshot>,
    log_path: Option<PathBuf>,
    log_bytes: u64,
}

impl Recorder {
    fn new() -> Self {
        Self {
            started: APP_STARTED.get().copied().unwrap_or_else(Instant::now),
            next_seq: 1,
            events: VecDeque::with_capacity(512),
            recycle: VecDeque::new(),
            snapshots: BTreeMap::new(),
            log_path: None,
            log_bytes: 0,
        }
    }
}

static RECORDER: OnceLock<Mutex<Recorder>> = OnceLock::new();
static APP_STARTED: OnceLock<Instant> = OnceLock::new();
static DEBUG_MODE: AtomicBool = AtomicBool::new(false);
static REVISION: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
struct BrowserRegistry {
    console: Option<WindowHandle<DiagnosticsView>>,
}

impl Global for BrowserRegistry {}

fn recorder() -> &'static Mutex<Recorder> {
    RECORDER.get_or_init(|| Mutex::new(Recorder::new()))
}

pub(crate) fn diagnostics_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("FilesMate").join("diagnostics")
}

pub(crate) fn init() {
    let _ = APP_STARTED.set(Instant::now());
    fm_platform_windows::mutations::recycle_diagnostics::register(is_debug_mode, recycle_trace);
}

// Only generated records from the typed recycle instrumentation reach this
// channel. Do not copy generic traces, raw failures or request payloads.
fn recycle_trace(detail: serde_json::Value) {
    if !is_debug_mode() { return; }
    let text = detail.to_string();
    {
        let mut rec = recorder().lock().unwrap_or_else(|e| e.into_inner());
        if !is_debug_mode() { return; }
        if rec.recycle.len() == 128 { rec.recycle.pop_front(); }
        rec.recycle.push_back(detail);
    }
    emit(Category::Shell, "recycle_diagnostic", tr("debug.recycle.event"), text, None);
}

pub(crate) fn recycle_gate(id: u64, reason: &'static str) {
    if is_debug_mode() {
        recycle_trace(serde_json::json!({"operation":id,"status":"blocked","reason":reason,"attempted":false}));
    }
}

fn recycle_report() -> serde_json::Value {
    let rec = recorder().lock().unwrap_or_else(|e| e.into_inner());
    serde_json::json!({
        "schema":1, "version":crate::diagnostics::VERSION,
        "elevated":is_elevated_safe(), "debug_enabled_at_export":is_debug_mode(),
        "records":rec.recycle
    })
}

fn is_elevated_safe() -> bool {
    #[cfg(windows)]
    {
        fm_platform_windows::elevation::is_elevated()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[inline]
pub(crate) fn is_debug_mode() -> bool {
    DEBUG_MODE.load(Ordering::Relaxed)
}

#[inline]
pub(crate) fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

pub(crate) fn set_debug_mode(enabled: bool) {
    let mut rec = recorder().lock().unwrap_or_else(|e| e.into_inner());
    let prev = DEBUG_MODE.swap(enabled, Ordering::AcqRel);
    if enabled {
        if rec.log_path.is_none() {
            open_fresh_log_locked(&mut rec);
        }
    } else {
        rec.log_path = None;
        rec.log_bytes = 0;
    }
    drop(rec);
    if enabled && !prev {
        emit(
            Category::Action,
            "diagnostics.debug_mode",
            tr("已开启详细调试模式（实时落盘 JSONL 日志）"),
            format!("dir={}", diagnostics_dir().display()),
            None,
        );
    }
    REVISION.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn toggle_debug_mode() -> bool {
    let next = !is_debug_mode();
    set_debug_mode(next);
    next
}

pub(crate) fn register_browser(_browser: WeakEntity<Browser>, cx: &mut App) {
    if !cx.has_global::<BrowserRegistry>() {
        cx.set_global(BrowserRegistry::default());
    }
}

pub(crate) fn publish_window_snapshot(entity_id: u64, snapshot: WindowSnapshot) {
    let mut rec = recorder().lock().unwrap_or_else(|e| e.into_inner());
    rec.snapshots.insert(entity_id, snapshot);
}

pub(crate) fn unregister_window_snapshot(entity_id: u64) {
    let mut rec = recorder().lock().unwrap_or_else(|e| e.into_inner());
    rec.snapshots.remove(&entity_id);
}

pub(crate) fn collect_workspace_snapshot(_cx: &App) -> Vec<WindowSnapshot> {
    let rec = recorder().lock().unwrap_or_else(|e| e.into_inner());
    rec.snapshots.values().cloned().collect()
}

fn format_local_hms_ms() -> (u64, String) {
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    #[cfg(windows)]
    {
        #[repr(C)]
        struct SystemTimeWin {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            milliseconds: u16,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetLocalTime(lp: *mut SystemTimeWin);
        }
        let mut st = SystemTimeWin {
            year: 0,
            month: 0,
            day_of_week: 0,
            day: 0,
            hour: 0,
            minute: 0,
            second: 0,
            milliseconds: 0,
        };
        unsafe { GetLocalTime(&mut st) };
        let label = format!(
            "{:02}:{:02}:{:02}.{:03}",
            st.hour, st.minute, st.second, st.milliseconds
        );
        return (ts_ms, label);
    }
    #[cfg(not(windows))]
    {
        let secs = (ts_ms / 1000) % 86400;
        let ms = ts_ms % 1000;
        (
            ts_ms,
            format!(
                "{:02}:{:02}:{:02}.{:03}",
                secs / 3600,
                (secs % 3600) / 60,
                secs % 60,
                ms
            ),
        )
    }
}

fn format_local_filename_stamp() -> String {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct SystemTimeWin {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            milliseconds: u16,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetLocalTime(lp: *mut SystemTimeWin);
        }
        let mut st = SystemTimeWin {
            year: 0,
            month: 0,
            day_of_week: 0,
            day: 0,
            hour: 0,
            minute: 0,
            second: 0,
            milliseconds: 0,
        };
        unsafe { GetLocalTime(&mut st) };
        return format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            st.year, st.month, st.day, st.hour, st.minute, st.second
        );
    }
    #[cfg(not(windows))]
    {
        let s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format!("{s}")
    }
}

fn prune_old_session_logs(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, SystemTime)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = p.file_name()?.to_str()?;
            if name.starts_with("session-") && name.ends_with(".jsonl") {
                let mtime = e.metadata().ok()?.modified().ok().unwrap_or(UNIX_EPOCH);
                Some((p, mtime))
            } else {
                None
            }
        })
        .collect();
    if files.len() <= MAX_LOG_FILES {
        return;
    }
    files.sort_by_key(|(_, t)| *t);
    let drop_count = files.len().saturating_sub(MAX_LOG_FILES);
    for (p, _) in files.into_iter().take(drop_count) {
        let _ = fs::remove_file(p);
    }
}

fn open_fresh_log_locked(rec: &mut Recorder) {
    let dir = diagnostics_dir();
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    prune_old_session_logs(&dir);
    let stamp = format_local_filename_stamp();
    let path = dir.join(format!("session-{stamp}-pid{}.jsonl", std::process::id()));
    rec.log_path = Some(path);
    rec.log_bytes = 0;
}

/// Record a structured diagnostic event while Detailed Debug Mode is enabled.
pub(crate) fn emit(
    category: Category,
    event: impl Into<String>,
    summary: impl Into<String>,
    detail: impl Into<String>,
    path: Option<String>,
) {
    if !is_debug_mode() {
        return;
    }
    let mut rec = recorder().lock().unwrap_or_else(|e| e.into_inner());
    if !is_debug_mode() {
        return;
    }
    let (ts_ms, time_label) = format_local_hms_ms();
    let seq = rec.next_seq;
    rec.next_seq = rec.next_seq.wrapping_add(1);
    let uptime_ms = rec.started.elapsed().as_millis() as u64;
    let entry = DiagEvent {
        seq,
        ts_ms,
        uptime_ms,
        time_label,
        category,
        event: event.into(),
        summary: summary.into(),
        detail: detail.into(),
        path,
    };
    if rec.log_path.is_none() || rec.log_bytes >= MAX_LOG_FILE_BYTES {
        open_fresh_log_locked(&mut rec);
    }
    if let Some(log_path) = rec.log_path.clone() {
        if let Ok(mut bytes) = serde_json::to_vec(&entry) {
            bytes.push(b'\n');
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
                if f.write_all(&bytes).is_ok() {
                    rec.log_bytes = rec.log_bytes.saturating_add(bytes.len() as u64);
                }
            }
        }
    }
    if rec.events.len() >= MAX_MEMORY_EVENTS {
        rec.events.pop_front();
    }
    rec.events.push_back(entry);
    REVISION.fetch_add(1, Ordering::Relaxed);
}

fn operation_failure(value: &serde_json::Value) -> Option<&str> {
    value.pointer("/report/items")?.as_array()?.iter().find_map(|item| {
        let state = item.get("state")?;
        state.get("Failed").or_else(|| state.get("OutcomeUnknown"))?.as_str()
    })
}

/// Bridge low-level JSON trace payloads into the flight recorder when Detailed Debug Mode is ON.
pub(crate) fn ingest_verbose_json(value: &serde_json::Value) {
    if !is_debug_mode() {
        return;
    }
    let event_name = value
        .get("event")
        .and_then(|v| v.as_str())
        .unwrap_or("trace");
    // Skip high-frequency paint/input hover noise to keep logs crisp and readable.
    if matches!(
        event_name,
        "window_theme" | "input_drag_start" | "sort_viewport_frame"
    ) {
        return;
    }
    if event_name == "file_operation_terminal" && let Some(error) = operation_failure(value) {
        // Error may be on a late item, beyond the bounded trace preview.
        let operation = value.pointer("/report/operation").and_then(|v| v.as_u64()).unwrap_or_default();
        let detail = format!("operation={operation} · {}", error.chars().take(512).collect::<String>());
        emit(Category::Anomaly, event_name, fm_settings::localization::tr("文件操作失败"), detail, None);
        return;
    }
    let category = if event_name.contains("error")
        || event_name.contains("failed")
        || event_name.contains("unavailable")
        || event_name.contains("rejected")
        || event_name.contains("discarded")
    {
        Category::Anomaly
    } else if event_name.contains("shell") || event_name.contains("context") || event_name.contains("system_") {
        Category::Shell
    } else if event_name.contains("directory")
        || event_name.contains("root_")
        || event_name.contains("hidden_")
        || event_name.contains("tab_")
        || event_name.contains("index_")
    {
        Category::Directory
    } else {
        Category::Window
    };
    let label = match event_name {
        "folder_filter_edited" => Some("搜索条件已更改"),
        "folder_filter_requested" => Some("已收到搜索条件"),
        "folder_filter_capture_failed" => Some("无法恢复之前的选择，将继续筛选"),
        "folder_filter_deferred" => Some("正在等待输入完成"),
        "search_clear" => Some("已清除搜索词"),
        "folder_search_failed" => Some("搜索失败"),
        "folder_search_submitted" => Some("已提交搜索"),
        "folder_search_result" => Some("已收到搜索结果"),
        "folder_search_rejected" | "folder_filter_rejected" => Some("搜索未提交"),
        "folder_search_cancelled" => Some("已取消搜索"),
        _ => None,
    };
    let category=if category!=Category::Anomaly && (label.is_some() || event_name.starts_with("instant_filter_")) {
        Category::Directory
    } else {category};
    // Preferences include search roots and history. Never put them into a
    // truncated trace string, where export-time redaction cannot identify them.
    let mut detail = if event_name == "settings_changed" {
        format!("revision={}", value.get("revision").and_then(|n| n.as_u64()).unwrap_or_default())
    } else {
        serde_json::to_string(value).unwrap_or_default()
    };
    if let Some((end, _)) = detail.char_indices().nth(360) {
        detail.truncate(end);
        detail.push('…');
    }
    let target = (event_name == "file_operation_captured").then(||
        value.pointer("/request/captured/target/path").and_then(|p| p.as_str()).map(str::to_owned)).flatten();
    let summary = label.map(|key|tr(key).to_owned()).unwrap_or_else(||format!("[trace] {event_name}"));
    emit(category, event_name, summary, detail, target);
}

pub(crate) fn snapshot_events() -> Vec<DiagEvent> {
    let rec = recorder().lock().unwrap_or_else(|e| e.into_inner());
    rec.events.iter().cloned().collect()
}

pub(crate) fn clear_events() {
    let mut rec = recorder().lock().unwrap_or_else(|e| e.into_inner());
    rec.events.clear();
    rec.recycle.clear();
    REVISION.fetch_add(1, Ordering::Relaxed);
}

/// Deterministic privacy masking for paths when sharing diagnostic reports:
/// preserves drive letters and file extensions while replacing folder/file names
/// with stable short hashes (e.g. `D:\[dir#a1b2]\[file#c3d4].dwg`).
pub(crate) fn mask_path_string(raw: &str) -> String {
    if raw.trim().is_empty() {
        return String::new();
    }
    let sep = if raw.contains('\\') { '\\' } else { '/' };
    let mut parts = Vec::new();
    let segments: Vec<&str> = raw.split(['\\', '/']).collect();
    let last_idx = segments.len().saturating_sub(1);
    for (idx, seg) in segments.iter().enumerate() {
        if seg.is_empty() {
            parts.push(String::new());
            continue;
        }
        // Preserve Windows drive prefix (e.g. `C:`) and UNC/verbatim marker (`?`)
        if idx == 0 && seg.len() == 2 && seg.as_bytes()[1] == b':' {
            parts.push((*seg).to_owned());
            continue;
        }
        if *seg == "?" || *seg == "." || *seg == ".." {
            parts.push((*seg).to_owned());
            continue;
        }
        let lower = seg.to_lowercase();
        let digest = Sha256::digest(lower.as_bytes());
        let tag = format!("{:02x}{:02x}", digest[0], digest[1]);
        if idx == last_idx {
            if let Some((_, ext)) = seg.rsplit_once('.') {
                if !ext.is_empty() && ext.len() <= 12 && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
                    parts.push(format!("[item#{tag}].{ext}"));
                    continue;
                }
            }
            parts.push(format!("[item#{tag}]"));
        } else {
            parts.push(format!("[dir#{tag}]"));
        }
    }
    parts.join(&sep.to_string())
}

fn sanitize_event(ev: &DiagEvent, mask: bool) -> DiagEvent {
    if !mask {
        return ev.clone();
    }
    let mut out = ev.clone();
    if matches!(out.event.as_str(), "diagnostics.debug_mode" | "settings_changed") {
        out.detail.clear();
    }
    if let Some(p) = out.path.as_ref() {
        let masked = mask_path_string(p);
        out.summary = out.summary.replace(p, &masked);
        out.detail = out.detail.replace(p, &masked);
        out.path = Some(masked);
    }
    out
}

fn sanitize_windows(windows: &[WindowSnapshot], mask: bool) -> Vec<WindowSnapshot> {
    if !mask {
        return windows.to_vec();
    }
    windows
        .iter()
        .map(|w| WindowSnapshot {
            hwnd: w.hwnd,
            role: w.role.clone(),
            active_tab: w.active_tab,
            new_item_disabled_reason: w.new_item_disabled_reason.clone(),
            tabs: w
                .tabs
                .iter()
                .map(|t| {
                    let mut c = t.clone();
                    c.directory = mask_path_string(&c.directory);
                    if !c.filter.is_empty() {
                        c.filter = "[masked]".into();
                    }
                    if c.query.is_some() {
                        c.query = Some("[masked]".into());
                    }
                    if let Some(search)=&mut c.search {
                        for value in [Some(&mut search.extensions),Some(&mut search.category),
                            search.editor_query.as_mut(),search.editor_extensions.as_mut()].into_iter().flatten() {
                            if !value.is_empty() { *value="[masked]".into(); }
                        }
                    }
                    c
                })
                .collect(),
        })
        .collect()
}

/// Export a self-contained diagnostic bundle (`SUMMARY.md`, `events.jsonl`, `live-state.json`).
pub(crate) fn export_report(
    mask_paths: bool,
    live_windows: &[WindowSnapshot],
) -> Result<PathBuf, String> {
    export_report_to(&diagnostics_dir(), mask_paths, live_windows)
}

pub(crate) fn export_report_to(
    base_dir: &Path,
    mask_paths: bool,
    live_windows: &[WindowSnapshot],
) -> Result<PathBuf, String> {
    let stamp = format_local_filename_stamp();
    let dir = base_dir.join(format!("report-{stamp}-pid{}", std::process::id()));
    fs::create_dir_all(&dir).map_err(|e| localize("无法创建诊断报告目录：{e}", &[("e", e.to_string())]))?;

    let raw_events = snapshot_events();
    let events: Vec<DiagEvent> = raw_events
        .iter()
        .map(|e| sanitize_event(e, mask_paths))
        .collect();
    let windows = sanitize_windows(live_windows, mask_paths);
    let stale: Vec<_> = windows.iter().flat_map(|w|&w.tabs)
        .filter(|tab|tab.stale_search_anomaly).collect();
    let anomalies: Vec<&DiagEvent> = events
        .iter()
        .filter(|e| e.category == Category::Anomaly)
        .collect();

    // Independent of the general path-masking option. Even an unmasked
    // report can be shared by sending just this file.
    let recycle = recycle_report();
    let bytes = serde_json::to_vec_pretty(&recycle).map_err(|e| e.to_string())?;
    fs::write(dir.join("recycle-diagnostics.json"), bytes)
        .map_err(|e| localize("debug.recycle.export_failed", &[("err", e.to_string())]))?;

    // 1. events.jsonl
    let events_path = dir.join("events.jsonl");
    let mut ef = File::create(&events_path).map_err(|e| localize("写入 events.jsonl 失败：{e}", &[("e", e.to_string())]))?;
    for ev in &events {
        if let Ok(mut line) = serde_json::to_vec(ev) {
            line.push(b'\n');
            ef.write_all(&line)
                .map_err(|e| localize("写入事件行失败：{e}", &[("e", e.to_string())]))?;
        }
    }

    // 2. live-state.json
    let state_payload = serde_json::json!({
        "version": crate::diagnostics::VERSION,
        "pid": std::process::id(),
        "elevated": is_elevated_safe(),
        "debug_mode": is_debug_mode(),
        "masked_paths": mask_paths,
        "event_count": events.len(),
        "anomaly_count": anomalies.len()+stale.len(),
        "event_anomaly_count": anomalies.len(),
        "stale_search_count": stale.len(),
        "windows": windows,
    });
    let state_path = dir.join("live-state.json");
    let state_bytes = serde_json::to_vec_pretty(&state_payload)
        .map_err(|e| localize("序列化实时状态失败：{e}", &[("e", e.to_string())]))?;
    fs::write(&state_path, state_bytes).map_err(|e| localize("写入 live-state.json 失败：{e}", &[("e", e.to_string())]))?;

    // 3. SUMMARY.md (human-readable Chinese diagnostic digest)
    let mut md = String::new();
    md.push_str(tr("# FilesMate 诊断报告\n\n"));
    md.push_str(&localize("- **版本**：`{}`\n", &[("0", (crate::diagnostics::VERSION).to_string())]));
    md.push_str(&localize("- **进程 PID**：`{}`\n", &[("0", (std::process::id()).to_string())]));
    md.push_str(&localize("- **运行权限**：{}\n", &[("0", (if is_elevated_safe() { tr("管理员") } else { tr("标准用户") }).to_string())]));
    md.push_str(&localize("- **详细调试落盘**：{}\n", &[("0", (if is_debug_mode() { tr("已开启") } else { tr("已关闭") }).to_string())]));
    md.push_str(&localize("- **路径隐私脱敏**：{}\n", &[("0", (if mask_paths { tr("已脱敏") } else { tr("保留原始路径") }).to_string())]));
    md.push_str(&localize("- **已记录事件**：{} 条（异常告警 **{}** 条）\n\n", &[("0", (events.len()).to_string()), ("1", (anomalies.len()+stale.len()).to_string())]));

    md.push_str(tr(if recycle["records"].as_array().is_some_and(|r| !r.is_empty()) {
        "debug.recycle.share"
    } else {
        "debug.recycle.empty"
    }));
    md.push_str("\n\n");
    md.push_str(tr("## 1. 异常告警汇总\n\n"));
    for tab in &stale {
        let detail=localize("搜索已停止，列表仍保留上一次的 {rows} 项。请重新搜索。",
            &[("rows",tab.view_rows.to_string())]);
        md.push_str(&format!("- {} · {} (session={}, generation={})\n",
            tr("⚠ 搜索结果已失效"),detail,tab.session_id,tab.query_generation));
    }
    if anomalies.is_empty() && stale.is_empty() {
        md.push_str(tr("（本轮未检测到异常告警）\n\n"));
    } else {
        for a in anomalies.iter().rev().take(30) {
            md.push_str(&format!(
                "- `{}` **{}** — {} (`{}`)\n",
                a.time_label, a.event, a.summary, a.detail
            ));
        }
        md.push('\n');
    }

    md.push_str(tr("## 2. 窗口与标签页实时快照\n\n"));
    if windows.is_empty() {
        md.push_str(tr("（无活动窗口快照）\n\n"));
    } else {
        for (wi, w) in windows.iter().enumerate() {
            md.push_str(&localize("### 窗口 #{}（{}，HWND={}，当前标签={}）\n\n", &[("0", (wi + 1).to_string()), ("1", (w.role).to_string()), ("2", (w.hwnd).to_string()), ("3", (w.active_tab).to_string())]));
            if let Some(reason) = &w.new_item_disabled_reason {
                md.push_str(&localize("当前目录无法新建 · {reason}\n\n", &[("reason", reason.to_string())]));
            }
            md.push_str(tr("debug.report.tab_columns"));
            md.push_str("|---|---|---|---|---:|---:|---|---|---|---|\n");
            for t in &w.tabs {
                let mark = if t.active { "★" } else { "" };
                let anomaly_flag = if t.stale_search_anomaly { tr("⚠ 搜索结果已失效") }
                    else if t.blank_cache_anomaly { tr("⚠ 空白缓存") } else { tr("正常") };
                md.push_str(&format!(
                    "| {}{} | {} | `{}` | {} | {} | {} | {:?} | {} | {} | {} |\n",
                    mark,
                    t.index,
                    t.kind,
                    t.directory.replace('|', "/"),
                    t.load_state.replace('|', "/"),
                    t.view_rows,
                    t.cache_len,
                    t.pending_pages,
                    t.relocating,
                    t.projection_current,
                    anomaly_flag
                ));
            }
            md.push('\n');
        }
    }

    md.push_str(tr("## 3. 最近 80 条关键时间线\n\n"));
    md.push_str(tr("debug.report.event_columns"));
    md.push_str("|---|---|---|---|---|\n");
    for ev in events.iter().rev().take(80) {
        let det = ev.detail.replace('|', "/").replace('\n', " ");
        let sum = ev.summary.replace('|', "/").replace('\n', " ");
        md.push_str(&format!(
            "| `{}` | {} | `{}` | {} | `{}` |\n",
            ev.time_label,
            ev.category.label(),
            ev.event,
            sum,
            det
        ));
    }
    fs::write(dir.join("SUMMARY.md"), md).map_err(|e| localize("写入 SUMMARY.md 失败：{e}", &[("e", e.to_string())]))?;

    emit(
        Category::Action,
        "diagnostics.export",
        localize("已导出诊断报告（{} 条事件，{} 条异常）", &[("0", (events.len()).to_string()), ("1", (anomalies.len()+stale.len()).to_string())]),
        format!("path={} masked={mask_paths}", dir.display()),
        Some(dir.display().to_string()),
    );
    Ok(dir)
}

/// Open (or focus existing) Live Diagnostic & Debug Console window.
pub(crate) fn open_console(theme: Entity<ThemeSnapshot>, cx: &mut App) {
    if !cx.has_global::<BrowserRegistry>() {
        cx.set_global(BrowserRegistry::default());
    }
    if let Some(existing) = cx.global::<BrowserRegistry>().console {
        let revived = existing
            .update(cx, |_, window, cx| {
                window.activate_window();
                cx.notify();
            })
            .is_ok();
        if revived {
            return;
        }
        cx.global_mut::<BrowserRegistry>().console = None;
    }

    let handle = cx.open_window(
        WindowOptions {
            #[cfg(windows)]
            clip_composition_corners: true,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(960.), px(640.)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some(tr("FilesMate · 诊断与调试台").into()),
                appears_transparent: true,
                ..Default::default()
            }),
            show: true,
            focus: true,
            is_resizable: true,
            is_minimizable: true,
            window_min_size: Some(size(px(720.), px(480.))),
            ..Default::default()
        },
        move |window, cx| {
            crate::ui_scale::observe(window, cx);
            cx.new(|cx| DiagnosticsView::new(theme, window, cx))
        },
    );
    if let Ok(win) = handle {
        cx.global_mut::<BrowserRegistry>().console = Some(win);
    }
}

fn reveal_folder_in_explorer(dir: &Path) {
    let _ = fs::create_dir_all(dir);
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
    }
}

struct DiagnosticsView {
    theme: Entity<ThemeSnapshot>,
    filter_input: Entity<input::Input>,
    category_filter: Option<Category>,
    newest_first: bool,
    mask_paths: bool,
    last_revision: u64,
    last_export: Option<Result<PathBuf, String>>,
    copied_seq: Option<u64>,
    copied_export: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _sub: Subscription,
}

impl DiagnosticsView {
    fn new(
        theme: Entity<ThemeSnapshot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter_input = cx.new(|cx| {
            let mut i = input::Input::new(tr("筛选关键词（如 异常、右键、rebind、cache、.dwg）…"), theme.clone(), cx);
            i.chrome = false;
            i.role = input::InputRole::ChromeField;
            i
        });
        let sub = cx.observe(&filter_input, |_, _, cx| cx.notify());
        let focus = cx.focus_handle();
        window.focus(&focus);

        // Refresh live timeline smoothly every 400ms while this console window is open.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            let rev = revision();
            let alive = this.update(cx, |view, cx| {
                if view.last_revision != rev {
                    view.last_revision = rev;
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();

        Self {
            theme,
            filter_input,
            category_filter: None,
            newest_first: true,
            mask_paths: false,
            last_revision: revision(),
            last_export: None,
            copied_seq: None,
            copied_export: false,
            scroll: ScrollHandle::new(),
            focus,
            _sub: sub,
        }
    }

    fn trigger_mark_issue(&mut self, cx: &mut Context<Self>) {
        if !is_debug_mode() {
            return;
        }
        let snap = collect_workspace_snapshot(cx);
        let tab_count: usize = snap.iter().map(|w| w.tabs.len()).sum();
        let affected_tabs: usize = snap
            .iter()
            .flat_map(|w| &w.tabs)
            .filter(|t| t.anomalous())
            .count();
        let summary_bits: Vec<String> = snap
            .iter()
            .flat_map(|w| &w.tabs)
            .filter(|t| t.active)
            .map(|t| {
                format!(
                    "[{}] rows={} cache={} pending={:?} reloc={} cur={} state={}",
                    Path::new(&t.directory)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| t.directory.clone()),
                    t.view_rows,
                    t.cache_len,
                    t.pending_pages,
                    t.relocating,
                    t.projection_current,
                    t.load_state
                )
            })
            .collect();
        emit(
            if affected_tabs > 0 {
                Category::Anomaly
            } else {
                Category::Action
            },
            "user.mark_issue",
            localize("★ 用户标记问题时刻（{} 个窗口 / {} 个标签，异常标签 {}）", &[("0", (snap.len()).to_string()), ("1", (tab_count).to_string()), ("2", (affected_tabs).to_string())]),
            summary_bits.join(" | "),
            None,
        );
        self.last_revision = revision();
        cx.notify();
    }

    fn trigger_export(&mut self, cx: &mut Context<Self>) {
        let snap = collect_workspace_snapshot(cx);
        self.last_export = Some(export_report(self.mask_paths, &snap));
        self.copied_export = false;
        self.last_revision = revision();
        cx.notify();
    }
}

impl Render for DiagnosticsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.read(cx).clone();
        let dark = crate::ui_style::color_math::dark_surface(t.canvas);
        let border = rgb(ui_style::blend(t.border, t.panel, 0.72));
        let hover_bg = ui_style::blend(t.raised, t.text, if dark { 0.1 } else { 0.05 });
        let chip_bg = ui_style::blend(t.raised, t.panel, 0.5);
        let debug_on = is_debug_mode();
        let maximized = window.is_maximized();
        let frame_radius = ui_style::sync_popup_corners(
            window,
            cx,
            if maximized { 0. } else { ui_style::CornerRadii::new(&t).surface },
        );

        let all_events = snapshot_events();
        let total_events = all_events.len();
        let total_anomalies = all_events
            .iter()
            .filter(|e| e.category == Category::Anomaly)
            .count();

        let query = self.filter_input.read(cx).buffer.text.trim().to_lowercase();
        let mut filtered: Vec<DiagEvent> = all_events
            .into_iter()
            .filter(|e| self.category_filter.is_none_or(|c| e.category == c))
            .filter(|e| {
                if query.is_empty() {
                    return true;
                }
                e.summary.to_lowercase().contains(&query)
                    || e.detail.to_lowercase().contains(&query)
                    || e.event.to_lowercase().contains(&query)
                    || e.path
                        .as_ref()
                        .is_some_and(|p| p.to_lowercase().contains(&query))
            })
            .collect();
        if self.newest_first {
            filtered.reverse();
        }
        let filtered_count = filtered.len();
        // Bound painted rows in DOM for silky-smooth rendering even at 1,500 events.
        let display_rows: Vec<DiagEvent> = filtered.into_iter().take(250).collect();

        let live_windows = collect_workspace_snapshot(cx);
        let live_tab_count: usize = live_windows.iter().map(|w| w.tabs.len()).sum();
        let live_issue_count: usize = live_windows
            .iter()
            .flat_map(|w| &w.tabs)
            .filter(|tab| tab.anomalous())
            .count();

        let make_filter_pill = |id: &'static str, label: String, target: Option<Category>| {
            let active = self.category_filter == target;
            div()
                .id(id)
                .h(px(26.))
                .px(px(10.))
                .rounded(px(6.))
                .cursor_pointer()
                .flex()
                .items_center()
                .text_size(px(12.))
                .when(active, |d| {
                    d.bg(rgb(t.accent))
                        .text_color(rgb(t.on_accent))
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!active, |d| {
                    d.bg(rgb(chip_bg))
                        .text_color(rgb(t.text))
                        .hover(move |s| s.bg(rgb(hover_bg)))
                })
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.category_filter = target;
                    cx.notify();
                }))
                .child(label)
        };

        div()
            .id("filesmate-diagnostics-console")
            .relative()
            .track_focus(&self.focus)
            .size_full()
            .rounded(px(frame_radius))
            .overflow_hidden()
            .bg(rgb(t.panel))
            .text_color(rgb(t.text))
            .font(ui_style::font(&t))
            .text_size(px(12.5))
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|view, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape"
                    && view.filter_input.read(cx).buffer.text.trim().is_empty()
                {
                    window.remove_window();
                    cx.stop_propagation();
                }
            }))
            // Native-style draggable window titlebar with Minimize / Maximize / Close
            .child(
                div()
                    .w_full()
                    .h(px(34.))
                    .flex_none()
                    .pl(px(14.))
                    .pr(px(4.))
                    .bg(ui_style::surface(&t, t.sidebar))
                    .border_b_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .window_control_area(WindowControlArea::Drag)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(ui_style::glyph(Glyph::Info, 13., t.accent))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(t.text))
                                    .child(tr("FilesMate · 诊断与调试台")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                div()
                                    .id("diag-win-min")
                                    .w(px(34.))
                                    .h(px(26.))
                                    .rounded(px(5.))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(move |s| s.bg(rgb(hover_bg)))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(|_, window, _| window.minimize_window())
                                    .child(ui_style::glyph(Glyph::Minimize, 11., t.muted)),
                            )
                            .child(
                                div()
                                    .id("diag-win-max")
                                    .w(px(34.))
                                    .h(px(26.))
                                    .rounded(px(5.))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(move |s| s.bg(rgb(hover_bg)))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(|_, window, _| window.zoom_window())
                                    .child(ui_style::glyph(
                                        if maximized {
                                            Glyph::RestoreWindow
                                        } else {
                                            Glyph::Maximize
                                        },
                                        11.,
                                        t.muted,
                                    )),
                            )
                            .child(
                                div()
                                    .id("diag-win-close")
                                    .w(px(34.))
                                    .h(px(26.))
                                    .rounded(px(5.))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(|s| s.bg(rgba(0xe8112328)))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(|_, window, _| window.remove_window())
                                    .child(ui_style::glyph(Glyph::Close, 11., t.muted)),
                            ),
                    ),
            )
            // Primary diagnostic header & quick controls
            .child(
                div()
                    .w_full()
                    .py(px(12.))
                    .px(px(16.))
                    .bg(ui_style::surface(&t, t.raised))
                    .border_b_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .size(px(30.))
                                    .rounded(px(8.))
                                    .bg(rgba((t.accent << 8) | 0x22))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(ui_style::glyph(Glyph::Info, 15., t.accent)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .text_size(px(14.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child(tr("诊断与调试台")),
                                            )
                                            .child(
                                                div()
                                                    .px(px(7.))
                                                    .py(px(1.5))
                                                    .rounded(px(99.))
                                                    .bg(if debug_on {
                                                        rgba((0x10b981 << 8) | 0x24)
                                                    } else {
                                                        rgba((t.muted << 8) | 0x1e)
                                                    })
                                                    .text_size(px(11.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(rgb(if debug_on {
                                                        if dark { 0x6ee7b7 } else { 0x047857 }
                                                    } else {
                                                        t.muted
                                                    }))
                                                    .child(if debug_on {
                                                        tr("详细落盘记录中")
                                                    } else {
                                                        tr("详细调试已关闭")
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(rgb(t.muted))
                                            .child(localize("版本 {} · 窗口 {} · 标签 {} · 事件 {total_events} · 异常 {total_anomalies}", &[("0", (crate::diagnostics::VERSION).to_string()), ("1", (live_windows.len()).to_string()), ("2", (live_tab_count).to_string()), ("total_events", total_events.to_string()), ("total_anomalies", total_anomalies.to_string())])),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("diag-toggle-debug")
                                    .h(px(30.))
                                    .px(px(12.))
                                    .rounded(px(7.))
                                    .border_1()
                                    .border_color(if debug_on {
                                        rgb(0x10b981)
                                    } else {
                                        border
                                    })
                                    .bg(if debug_on {
                                        rgba((0x10b981 << 8) | 0x1c)
                                    } else {
                                        rgb(t.panel).into()
                                    })
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(if debug_on {
                                        if dark { 0x6ee7b7 } else { 0x047857 }
                                    } else {
                                        t.text
                                    }))
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        toggle_debug_mode();
                                        view.last_revision = revision();
                                        cx.notify();
                                    }))
                                    .child(if debug_on {
                                        tr("关闭详细调试")
                                    } else {
                                        tr("开启详细调试")
                                    }),
                            )
                            .child(
                                div()
                                    .id("diag-toggle-mask")
                                    .h(px(30.))
                                    .px(px(10.))
                                    .rounded(px(7.))
                                    .border_1()
                                    .border_color(if self.mask_paths {
                                        rgb(t.accent)
                                    } else {
                                        border
                                    })
                                    .bg(rgb(t.panel))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_size(px(12.))
                                    .text_color(rgb(if self.mask_paths { t.accent } else { t.muted }))
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.mask_paths = !view.mask_paths;
                                        cx.notify();
                                    }))
                                    .child(if self.mask_paths {
                                        tr("路径脱敏：开")
                                    } else {
                                        tr("路径脱敏：关")
                                    }),
                            )
                            .child(
                                div()
                                    .id("diag-export-btn")
                                    .h(px(30.))
                                    .px(px(14.))
                                    .rounded(px(7.))
                                    .bg(rgb(t.accent))
                                    .text_color(rgb(t.on_accent))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_size(px(12.))
                                    .cursor_pointer()
                                    .hover(|s| s.opacity(0.92))
                                    .flex()
                                    .items_center()
                                    .child(tr("一键导出诊断报告"))
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.trigger_export(cx);
                                    })),
                            ),
                    ),
            )
            // Export result banner (if exported)
            .when_some(self.last_export.clone(), |d, res| {
                d.child(match res {
                    Ok(path) => {
                        let open_path = path.clone();
                        let copy_path = path.display().to_string();
                        let copied = self.copied_export;
                        div()
                            .w_full()
                            .px(px(16.))
                            .py(px(8.))
                            .bg(rgba((0x10b981 << 8) | 0x18))
                            .border_b_1()
                            .border_color(rgba((0x10b981 << 8) | 0x55))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(rgb(if dark { 0x6ee7b7 } else { 0x065f46 }))
                                    .child(localize("诊断报告已生成（含 SUMMARY.md + events.jsonl + live-state.json）：{}", &[("0", (path.display()).to_string())])),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .id("diag-open-report")
                                            .px(px(10.))
                                            .py(px(4.))
                                            .rounded(px(6.))
                                            .bg(rgb(0x10b981))
                                            .text_color(rgb(0xffffff))
                                            .text_size(px(11.5))
                                            .cursor_pointer()
                                            .on_click(move |_, _, _| {
                                                reveal_folder_in_explorer(&open_path);
                                            })
                                            .child(tr("打开报告目录")),
                                    )
                                    .child(
                                        div()
                                            .id("diag-copy-report")
                                            .px(px(10.))
                                            .py(px(4.))
                                            .rounded(px(6.))
                                            .border_1()
                                            .border_color(border)
                                            .bg(rgb(t.panel))
                                            .text_size(px(11.5))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    copy_path.clone(),
                                                ));
                                                view.copied_export = true;
                                                cx.notify();
                                            }))
                                            .child(if copied { tr("已复制路径") } else { tr("复制路径") }),
                                    ),
                            )
                    }
                    Err(err) => div()
                        .w_full()
                        .px(px(16.))
                        .py(px(8.))
                        .bg(rgba((0xef4444 << 8) | 0x18))
                        .border_b_1()
                        .border_color(rgba((0xef4444 << 8) | 0x55))
                        .text_size(px(12.))
                        .text_color(rgb(if dark { 0xfca5a5 } else { 0xb91c1c }))
                        .child(localize("导出失败：{err}", &[("err", err.to_string())])),
                })
            })
            // Live active-tab health bar + quick actions
            .child(
                div()
                    .w_full()
                    .px(px(16.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(border)
                    .bg(rgb(t.panel))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(make_filter_pill(
                                "diag-cat-all",
                                localize("全部 ({total_events})", &[("total_events", total_events.to_string())]),
                                None,
                            ))
                            .child(make_filter_pill(
                                "diag-cat-anom",
                                localize("异常 ({total_anomalies})", &[("total_anomalies", total_anomalies.to_string())]),
                                Some(Category::Anomaly),
                            ))
                            .child(make_filter_pill(
                                "diag-cat-act",
                                tr("用户操作").into(),
                                Some(Category::Action),
                            ))
                            .child(make_filter_pill(
                                "diag-cat-dir",
                                tr("目录状态").into(),
                                Some(Category::Directory),
                            ))
                            .child(make_filter_pill(
                                "diag-cat-shell",
                                tr("系统/右键").into(),
                                Some(Category::Shell),
                            ))
                            .child(make_filter_pill(
                                "diag-cat-win",
                                tr("窗口").into(),
                                Some(Category::Window),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .when(live_issue_count > 0, |d| {
                                d.child(
                                    div()
                                        .px(px(8.))
                                        .py(px(3.))
                                        .rounded(px(6.))
                                        .bg(rgba((0xef4444 << 8) | 0x20))
                                        .text_size(px(11.5))
                                        .text_color(rgb(0xdc2626))
                                        .child(localize("检测到 {count} 个异常标签页", &[("count", live_issue_count.to_string())])),
                                )
                            })
                            .when(debug_on, |row| row.child(
                                div()
                                    .id("diag-mark-issue")
                                    .h(px(26.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(rgb(0xd97706))
                                    .bg(rgba((0xd97706 << 8) | 0x16))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(if dark { 0xfcd34d } else { 0xb45309 }))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.trigger_mark_issue(cx);
                                    }))
                                    .child(tr("★ 标记问题时刻")),
                            ))
                            .child(
                                div()
                                    .id("diag-open-log-dir")
                                    .h(px(26.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(border)
                                    .bg(rgb(t.panel))
                                    .text_size(px(11.5))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(rgb(hover_bg)))
                                    .flex()
                                    .items_center()
                                    .on_click(|_, _, _| {
                                        reveal_folder_in_explorer(&diagnostics_dir());
                                    })
                                    .child(tr("日志目录")),
                            )
                            .child(
                                div()
                                    .id("diag-clear-events")
                                    .h(px(26.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(border)
                                    .bg(rgb(t.panel))
                                    .text_size(px(11.5))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(rgb(hover_bg)))
                                    .flex()
                                    .items_center()
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        clear_events();
                                        view.last_revision = revision();
                                        cx.notify();
                                    }))
                                    .child(tr("清空")),
                            ),
                    ),
            )
            // Search filter row
            .child(
                div()
                    .w_full()
                    .h(px(38.))
                    .px(px(16.))
                    .border_b_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(ui_style::glyph(Glyph::Search, 14., t.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .child(self.filter_input.clone()),
                    )
                    .child(
                        div()
                            .id("diag-sort-order")
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(px(5.))
                            .bg(rgb(chip_bg))
                            .text_size(px(11.5))
                            .text_color(rgb(t.muted))
                            .cursor_pointer()
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.newest_first = !view.newest_first;
                                cx.notify();
                            }))
                            .child(if self.newest_first {
                                tr("排序：最新在前")
                            } else {
                                tr("排序：时间正序")
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(t.muted))
                            .child(localize("匹配 {filtered_count} 条", &[("filtered_count", filtered_count.to_string())])),
                    ),
            )
            // Scrollable timeline
            .child(
                div()
                    .id("diag-timeline-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(px(12.))
                    .py(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .when(display_rows.is_empty(), |d| {
                        d.child(
                            div()
                                .py(px(40.))
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(rgb(t.muted))
                                .child(if !debug_on && total_events == 0 {
                                    tr("开启详细调试后，这里会显示新记录")
                                } else {
                                    tr("暂无匹配的诊断事件")
                                }),
                        )
                    })
                    .children(display_rows.into_iter().map(|ev| {
                        let (bg_hex, fg_hex) = ev.category.badge_colors(dark);
                        let is_anomaly = ev.category == Category::Anomaly;
                        let copied_this = self.copied_seq == Some(ev.seq);
                        let json_copy = serde_json::to_string_pretty(&ev).unwrap_or_default();
                        let seq = ev.seq;
                        div()
                            .id(("diag-row", ev.seq))
                            .w_full()
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(7.))
                            .border_1()
                            .border_color(if is_anomaly {
                                rgba((0xef4444 << 8) | 0x55)
                            } else {
                                rgba((t.border << 8) | 0x44)
                            })
                            .bg(if is_anomaly {
                                Hsla::from(rgba((0xef4444 << 8) | if dark { 0x18 } else { 0x0c }))
                            } else {
                                ui_style::surface(&t, t.raised)
                            })
                            .cursor_pointer()
                            .hover(move |s| s.bg(rgb(hover_bg)))
                            .on_click(cx.listener(move |view, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(json_copy.clone()));
                                view.copied_seq = Some(seq);
                                cx.notify();
                            }))
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .flex_none()
                                            .font_family("Consolas")
                                            .text_size(px(11.))
                                            .text_color(rgb(t.muted))
                                            .child(ev.time_label),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .px(px(6.))
                                            .py(px(1.))
                                            .rounded(px(4.))
                                            .bg(rgb(bg_hex))
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(fg_hex))
                                            .child(ev.category.label()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(ev.summary),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .font_family("Consolas")
                                            .text_size(px(10.5))
                                            .text_color(rgb(if copied_this { t.accent } else { t.muted }))
                                            .child(if copied_this {
                                                tr("已复制 JSON").to_owned()
                                            } else {
                                                ev.event
                                            }),
                                    ),
                            )
                            .when(!ev.detail.is_empty(), |d| {
                                d.child(
                                    div()
                                        .w_full()
                                        .pl(px(82.))
                                        .font_family("Consolas")
                                        .text_size(px(11.))
                                        .text_color(rgb(t.muted))
                                        .truncate()
                                        .child(ev.detail),
                                )
                            })
                    })),
            )
            // Bottom helper tip
            .child(
                div()
                    .w_full()
                    .h(px(32.))
                    .px(px(16.))
                    .border_t_1()
                    .border_color(border)
                    .bg(ui_style::surface(&t, t.raised))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .text_size(px(11.5))
                    .text_color(rgb(t.muted))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(tr("开启详细调试后，复现问题并标记发生时刻，再导出诊断报告。")),
                    )
                    .child(
                        div()
                            .max_w(px(340.))
                            .min_w_0()
                            .flex_shrink_0()
                            .truncate()
                            .child(format!("{} · {}", tr("日志目录"), diagnostics_dir().display())),
                    ),
            )
            .when(frame_radius > 0., |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(frame_radius))
                        .border_1()
                        .border_color(border),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn cancelled_search_with_cached_rows_is_stale_only_when_detached() {
        // A full row cache can still belong to a previous query.
        assert!(stale_search(true, false, true, 31));
        assert!(!stale_search(true, true, true, 31));
        assert!(!stale_search(true, false, false, 31));
        assert!(!stale_search(true, false, true, 0));
        assert!(!stale_search(false, false, true, 31));
    }

    #[::core::prelude::v1::test]
    fn privacy_mask_preserves_drive_and_extension_deterministically() {
        let a = mask_path_string(r"D:\机密项目\2025.12.27 叶片\250919-063386_叶片及进口罩.dwg");
        let b = mask_path_string(r"D:\机密项目\2025.12.27 叶片\250919-063386_叶片及进口罩.dwg");
        assert_eq!(a, b);
        assert!(a.starts_with(r"D:\[dir#"));
        assert!(a.ends_with(".dwg"));
        assert!(!a.contains("叶片"));
        assert!(!a.contains("机密"));
    }

    #[::core::prelude::v1::test]
    fn reports_failure_even_after_a_long_success_and_does_not_count_cancellation_as_an_error() {
        let ok = serde_json::json!({"report":{"items":[{"state":"Complete"},{"state":"Cancelled"}]}});
        assert!(operation_failure(&ok).is_none());
        for kind in ["Failed", "OutcomeUnknown"] {
            let report = serde_json::json!({"report":{"items":[
                {"state":"Complete","source":"x".repeat(500)},{"state":{(kind):"os error 5"}}
            ]}});
            assert_eq!(operation_failure(&report), Some("os error 5"));
        }
    }

    #[::core::prelude::v1::test]
    fn export_report_writes_summary_events_and_live_state_with_masking() {
        let tmp = std::env::temp_dir().join(format!("fm-diag-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let was_enabled = DEBUG_MODE.swap(true, Ordering::AcqRel);
        emit(
            Category::Anomaly,
            "test.blank_cache",
            "测试空白缓存告警",
            "rows=4 cache=0 path=D:\\Secret\\drawing.dwg",
            Some(r"D:\Secret\drawing.dwg".into()),
        );
        ingest_verbose_json(&serde_json::json!({
            "event":"settings_changed","revision":7,
            "preferences":{"native_filename_roots_v1":["SecretSearchRoot"]}
        }));
        emit(Category::Directory,"diagnostics.debug_mode","test","dir=SecretDebugDir",None);
        DEBUG_MODE.store(was_enabled, Ordering::Release);
        let snap = vec![WindowSnapshot {
            hwnd: 12345,
            role: "主窗口".into(),
            active_tab: 0,
            new_item_disabled_reason: Some("目录尚未就绪".into()),
            tabs: vec![TabSnapshot {
                index: 0,
                active: true,
                session_id: 99,
                kind: "Directory".into(),
                directory: r"D:\Secret\CAD".into(),
                load_state: "Complete".into(),
                relocating: false,
                unavailable: false,
                sleeping: false,
                projection_current: true,
                directory_ticket: Some("99:2".into()),
                query_generation: 0,
                view_ticket: Some("99:2".into()),
                view_revision: Some(5),
                view_rows: 4,
                view_total: 4,
                view_selected: 1,
                view_state: Some("Complete".into()),
                cache_len: 0,
                pending_pages: vec![0],
                pending_pages_age_ms: Some(2100),
                filter: String::new(),
                query: None,
                sort: "Name".into(),
                blank_cache_anomaly: true,
                stale_search_anomaly:false,
                search:Some(SearchState {scope:"Subtree".into(),descending:true,extensions:"SecretExt".into(),
                    category:"SecretCategory".into(),size_filter:false,date_filter:true,
                    editor_query:Some("SecretKeyword".into()),editor_extensions:Some("SecretFilter".into()),
                    filter_phase:Some("capture")}),
            }],
        }];
        let out = export_report_to(&tmp, true, &snap).expect("export should succeed");
        let summary = fs::read_to_string(out.join("SUMMARY.md")).expect("SUMMARY.md");
        let events = fs::read_to_string(out.join("events.jsonl")).expect("events.jsonl");
        let state = fs::read_to_string(out.join("live-state.json")).expect("live-state.json");
        assert!(summary.contains(tr("⚠ 空白缓存")));
        assert!(state.contains("editor_query") && state.contains("[masked]"));
        assert!(!summary.contains("Secret"));
        assert!(!state.contains("Secret"));
        assert!(events.contains("test.blank_cache"));
        assert!(events.contains("settings_changed") && events.contains("diagnostics.debug_mode"));
        assert!(!events.contains("Secret"));
        let _ = fs::remove_dir_all(&tmp);
    }
}

#[cfg(test)]
#[path = "recycle_diagnostics_tests.rs"]
mod recycle_diagnostics_tests;
