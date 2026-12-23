use crate::*;
use std::{
    collections::BTreeMap,
    sync::{Mutex, OnceLock},
};
#[path = "lifecycle_writer.rs"]
mod writer;
static STATUS: OnceLock<Mutex<State>> = OnceLock::new();
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
struct State {
    writer: writer::Writer,
    data: PathBuf,
    windows: BTreeMap<isize, serde_json::Value>,
    last: Instant,
    last_publication: Option<(Instant, serde_json::Value)>,
}
pub(super) fn start(data: PathBuf) -> Result<(), String> {
    let directory = data.join("lifecycle");
    std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    STATUS
        .set(Mutex::new(State {
            writer: writer::Writer::start(directory.join(format!("process-{}.json", std::process::id()))).map_err(|e|e.to_string())?,
            data,
            windows: BTreeMap::new(),
            last: Instant::now() - Duration::from_secs(1),
            last_publication: None,
        }))
        .map_err(|_| "Lifecycle already configured".to_string())
}
fn write(state: &mut State, phase: &str) {
    let safe = !state.windows.is_empty()
        && state
            .windows
            .values()
            .all(|v| v["safe_to_request_close"] == true);
    for (hwnd,value) in &mut state.windows {value["visible"]=serde_json::json!(fm_platform_windows::tray::visible_owned_window(*hwnd));}
    let phase=if phase=="running"&&app_lifecycle::exiting() {"exiting"} else if phase=="running"&&(app_lifecycle::launcher_only() || !state.windows.is_empty()&&state.windows.values().all(|v|v["visible"]==false)) {"background"} else {phase};
    state.last = Instant::now();
    let mut value = serde_json::json!({"schema":1,"pid":std::process::id(),"executable":std::env::current_exe().ok(),"version":env!("CARGO_PKG_VERSION"),"application_id":"FilesMate.Rust.Preview","data_directory":state.data,"phase":phase,"launcher_only":app_lifecycle::launcher_only(),"tray":app_lifecycle::native_snapshot(),"quick_hotkey":quick_hotkey::snapshot(),"system_icons":ui_icons::system::snapshot(),"exit_requested":app_lifecycle::exiting(),"safe_to_request_close":safe,"windows":state.windows.values().collect::<Vec<_>>()});
    #[cfg(all(windows, feature = "experimental-native-filename-index"))]
    { value["role"] = serde_json::json!("combined"); }
    if state.last_publication.as_ref().is_some_and(|(when, previous)| {
        state.last.duration_since(*when) < HEARTBEAT_INTERVAL && previous == &value
    }) {
        return;
    }
    state.last_publication = Some((state.last, value.clone()));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    value["updated_ms"] = serde_json::json!(now);
    state.writer.submit(value.to_string());
}
pub(super) fn refresh_runtime() {
    if let Some(status)=STATUS.get() {if let Ok(mut state)=status.lock(){write(&mut state,"running");}}
}
pub(super) fn update(s: &Browser, cx: &App) {
    if s.workspace.is_some() { return; }
    let Some(status) = STATUS.get() else {
        return;
    };
    let Ok(mut state) = status.lock() else {
        return;
    };
    let hub = s.operations.read(cx);
    let safe = !hub.busy
        && hub.shell.controller.is_stopped()
        && hub.system_pending == 0
        && s.native_drags.is_empty()
        && s.pending_operations.is_empty()
        && s.pending_tab_transfer.is_none();
    state
        .windows
        .retain(|hwnd, _| *hwnd != 0 || s.native_handle == 0);
    state.windows.insert(s.native_handle,serde_json::json!({"hwnd":s.native_handle,"file_operation_active":hub.busy,"system_commands_active":hub.system_pending,"native_drag_active":s.native_drags.dragging(),"native_drag_waiting":s.native_drags.waiting(),"captures_pending":s.pending_operations.len(),"session_save_pending":s.session_closing.is_some(),"safe_to_request_close":safe}));
    if state.last.elapsed() >= Duration::from_millis(500) {
        write(&mut state, "running");
    }
}
pub(super) fn stopped() {
    if let Some(status) = STATUS.get() {
        if let Ok(mut state) = status.lock() {
            state.windows.clear();
            write(&mut state, "exited");
            state.writer.finish();
        }
    }
}

pub(super) fn forget(hwnd: isize) {
    if let Some(status) = STATUS.get() {
        if let Ok(mut state) = status.lock() {
            state.windows.remove(&hwnd);
            write(&mut state, "running");
        }
    }
}

/// One native record for all embedded panels.
pub(super) fn workspace_update(hwnd: isize, window: u64, panels: Vec<u64>, busy: bool, captures: bool) {
    let Some(status) = STATUS.get() else { return; };
    let Ok(mut state) = status.lock() else { return; };
    state.windows.insert(hwnd, serde_json::json!({"hwnd":hwnd,"workspace_window":window,"panels":panels,"file_operation_active":busy,"captures_pending":captures,"safe_to_request_close":!busy&&!captures}));
    if state.last.elapsed() >= Duration::from_millis(500) { write(&mut state,"running"); }
}
