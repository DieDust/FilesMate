#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
#[cfg(windows)]
mod native_search_launch;
#[cfg(all(windows, feature = "native-search-default"))]
mod native_search_runtime;
mod conflict_card;
mod conflict_text;
use std::time::Instant;
mod alphabet_rail;
mod footer_icon_zoom;
mod tab_record_admission;
mod directory_startup;
mod batch_rename;
mod startup_error;
mod chrome;
mod hidden_files;
mod hidden_visibility;
mod operation_feedback_model;
mod permission_retry;
mod permission_card;
mod operation_dialog;
mod delete_feedback;
mod notification_card;
mod operation_wake;
mod recursive_defaults;
mod tree_disclosure;
mod directory_click_intent;
mod directory_focus;
mod shell_reveal;
mod tab_admission;
mod columns;
mod file_compression;
mod file_dialog;
mod profile_backup_ui;
mod dialog_companion;
mod file_hash;
mod space_map;
mod mcp;
mod git_integration;
mod archive_extract;
mod command_palette;
mod directory_read_status;
mod directory_scan_progress;
mod external_drag;
mod external_tools;
mod navigation_drop;
mod file_tab_hover;
mod reference_surfaces;
mod insertion_policy;
mod insertion_motion;
mod quick_hotkey;
mod quick_presentation;
mod typed_navigation;
mod known_folder_labels;
mod directory_marquee;
mod directory_cancel_policy;
mod interaction_policy;
mod drag_visuals;
mod drag_destination;
mod folder_drop_selection;
mod diagnostic_trace;
mod debug_console;
mod diagnostics;
mod interaction_timing;
mod timer_wake_probe;
mod view_trace;
mod tab_detach;
mod window_material;
#[cfg(windows)]
mod tab_drag_overlay;
#[cfg(all(test, windows))]
mod real_gpui_tab_tests;
mod history_bridge;
mod operation_preferences_host;
mod host_chrome;
mod breadcrumb_navigation;
mod navigation_shortcuts;
mod clipboard_paste;
mod clipboard_transfer;
mod paste_destination;
mod navigation_intent;
mod chrome_ui;
mod chrome_host;
mod chrome_context;
mod main_menu;
mod directory_sort;
mod folder_view_memory;
mod browser_preferences;
mod sort_viewport_intent;
mod main_chrome;
mod sidebar;
mod host_context_menu;
mod host_tags;
mod host_profile_compat;
mod host_functionality;
mod folder_size_preview;
mod folder_size_hint;
mod folder_preview_policy;
mod host_collection;
mod host_lock_owners;
mod host_properties;
mod toolbar_functionality;
mod host_search;
mod item_interaction;
mod tree_left234_policy;
mod tree_left234_host;
mod host_search_page;
mod host_recycle_page;
mod index_management;
mod input;
mod lifecycle;
mod app_lifecycle;
mod updates;
mod transfer_ui;
#[cfg(feature = "m14-replay")]
mod m14_replay;
mod media_controls;
mod office_native;
mod navigation;
mod operation_history;
mod preview_window;
mod preview_images;
mod scrollbar;
mod scroll_drag;
mod search_bridge;
mod search_usage;
mod compat_order;
mod search_order_bridge;
mod search_ui;
mod instant_filter;
mod instant_filter_host;
mod semantic;
mod session_io;
mod session_memory;
mod new_file_formats;
mod settings;
mod ui_scale;
mod window_title;
mod tab_hint;
mod settings_tab;
mod shortcuts;
mod shared_preferences;
mod pane_commands;
mod pending_captures;
#[cfg(feature="experimental-compact-index")]
mod pane_dispatch;
#[cfg(feature="experimental-compact-index")]
mod experimental_browser;
#[cfg(feature="experimental-compact-index")]
mod compact_owner;
mod compact_launch_args;
#[cfg(feature="experimental-compact-index")]
mod compact_startup;
#[cfg(feature="experimental-compact-index")]
mod compact_launch_config;
#[cfg(feature="experimental-compact-index")]
mod compact_product_startup;
mod shell_ui;
mod tab_lifecycle;
mod tab_interaction;
mod tab_transfer;
mod workspace_host;
mod workspace_policy;
mod toolbar;
mod ui_catalog;
mod ui_icons;
mod ui_style;
mod ui_elided_label;
mod font_picker;
mod ui_calendar;
mod views;
mod button_ids;
mod host_directory_feedback;
mod view_thumbnail_source;
use fm_application::{DirectoryCommand, DirectoryRuntime, Event, Runtime, SearchScope, Session};
use fm_contracts::*;
use gpui::{prelude::*, *};
#[cfg(test)]
use ::core::prelude::v1::test;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
static IDS: AtomicU64 = AtomicU64::new(1000);
#[cfg(any(test, feature = "internal-diagnostics"))]
static TRACE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static TRACE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
#[cfg(any(test, feature = "internal-diagnostics"))]
pub(crate) fn record(mut value: serde_json::Value) {
    use std::io::Write;
    if let Some(p) = TRACE.get() {
        let _lock = TRACE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        diagnostic_trace::stamp(&mut value);
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
        {
            // Format in memory instead of issuing many tiny writes on the UI thread.
            if let Ok(mut line) = serde_json::to_vec(&value) { line.push(b'\n'); let _ = f.write_all(&line); }
        }
    }
}
#[cfg(not(any(test, feature = "internal-diagnostics")))]
#[inline]
pub(crate) fn record(value: serde_json::Value) {
    if debug_console::is_debug_mode() {
        debug_console::ingest_verbose_json(&value);
    }
}

#[inline]
pub(crate) fn record_enabled() -> bool {
    #[cfg(any(test, feature = "internal-diagnostics"))]
    { TRACE.get().is_some() }
    #[cfg(not(any(test, feature = "internal-diagnostics")))]
    { debug_console::is_debug_mode() }
}

fn next() -> u64 {
    IDS.fetch_add(1, Ordering::Relaxed)
}
actions!(
    filesmate,
    [
        ResetApplicationScale,
        Refresh,
        CancelTask,
        CopyTarget,
        MoveTarget,
        NewSearch,
        FindPreviewText,
        NewFileWindow,
        SplitWorkspace,
        ReopenClosedTab,
        SleepTab,
        CopyFiles,
        CutFiles,
        PasteFiles,
        RenameFile,
        RecycleFiles,
        NewFolder,
        UndoFiles,
        RedoFiles,
        OpenSettings,
        CloseTab,
        OpenSelected,
        OpenWithSelected,
        RevealSelected,
        PropertiesSelected,
        CopyPathSelected,
        NewTab,
        BackDirectory,
        ForwardDirectory,
        ParentDirectory,
        FocusAddress,
        FocusViewSearch,
        TogglePreviewSidebar,
        NextTopTab,
        PreviousTopTab,
        PinCurrent,
        ShiftTabLeft,
        ShiftTabRight
    ]
);

#[derive(Clone, Debug)]
pub(crate) struct PendingElevation {
    pub id: u64,
    pub op: std::sync::Arc<fm_platform_windows::elevation::ElevatedOp>,
    pub completed: usize,
    pub total: usize,
    cut: Option<(u32, isize)>,
    pub reason: String,
}

fn elevated_op_from_request(
    req: &FileRequest,
    report: Option<&FileReport>,
) -> Option<fm_platform_windows::elevation::ElevatedOp> {
    use fm_platform_windows::elevation::ElevatedOp;
    if matches!(req.command, FileCommand::Recycle | FileCommand::DeletePermanent | FileCommand::Transfer(_)) {
        return permission_retry::retry(req, report?);
    }
    let sources: Vec<PathBuf> = if let Some(report) = report {
        let mut denied = report.items.iter().filter(|item| {
            matches!(&item.state, ItemState::Failed(error)
                if fm_platform_windows::elevation::is_access_denied_error(error))
        }).peekable();
        denied.peek()?;
        denied.filter_map(|item| {
            item.source.as_ref().or_else(|| req.captured.sources.get(item.item))
                .map(|file| file.path.clone())
        }).collect()
    } else {
        // Admission failed before any item ran.
        req.captured.sources.iter().map(|file| file.path.clone()).collect()
    };
    match &req.command {
        FileCommand::Rename { name } if !sources.is_empty() => Some(ElevatedOp::Rename {
            source: sources[0].clone(),
            new_name: name.clone(),
        }),
        FileCommand::Create { name, directory } => Some(ElevatedOp::Create {
            parent_dir: req.captured.target.path.clone(),
            name: name.clone(),
            directory: *directory,
            contents: Vec::new(),
        }),
        FileCommand::CreateFromTemplate { name, format } => Some(ElevatedOp::Create {
            parent_dir: req.captured.target.path.clone(),
            name: name.clone(),
            directory: *format == fm_contracts::NewFileFormat::Folder,
            contents: fm_operations::new_file_templates::content(format).to_vec(),
        }),
        _ => None,
    }
}

struct OperationHub {
    settings_activity: std::collections::VecDeque<operation_history::SettingsActivity>,
    delete_feedback: delete_feedback::State,
    active_file_request: Option<FileRequest>,
    attachment_staging: Option<tempfile::TempDir>,
    pending_elevation: Option<PendingElevation>,
    elevation_running: Option<(
        std::sync::mpsc::Receiver<permission_retry::Completion>,
        PendingElevation,
    )>,
    inbound_moves: std::collections::HashMap<u64,host_collection::inbound_move::PendingMove>,
    inbound_receipts: std::collections::HashMap<u64,(gpui::ExternalMove,bool)>,
    operation_policy: fm_application::operation_policy::Gate,
    operation_effects: Option<fm_operations::preferences::Effects>,
    shell: host_context_menu::Hub,
    runtime: Runtime,
    recycle: host_recycle_page::Coordinator,
    mcp_recycle: Option<u64>,
    recycle_receipt: Option<(fm_operations::coordinator::history::RecycleReceipt, fm_contracts::operation_preferences::OperationPreferences)>,
    roots: Vec<PathBuf>,
    user_operations: bool,
    message: String,
    terminal_message: Option<String>,
    drop_message: Option<external_drag::DropMessage>,
    revision: u64,
    busy: bool,
    conflict: Option<FileConflict>,
    undo_depth: usize,
    history: Option<fm_operations::coordinator::history::HistorySnapshot>,
    operation_ids_exhausted: bool,
    progress: Option<OperationProgress>,
    file_progress: Option<FileOperationProgress>,
    history_generation: u64,
    history_ui_revision: u64,
    history_pending: Option<u64>,
    journals: Vec<operation_history::JournalReview>,
    clipboard: Option<clipboard_transfer::Published>,
    file_clipboard_transfer: clipboard_transfer::State,
    cut_paste: Option<(u64, u32, isize)>,
    locations: std::collections::VecDeque<(u64, Vec<fm_application::LocationChange>)>,
    changed_paths: Vec<PathBuf>,
    operation_completions: std::collections::VecDeque<clipboard_paste::Completion>,
    completed_installs: Option<(u64, directory_startup::InstalledRoots)>,
    resync_required: bool,
    search_usage: fm_query::ranking::OpenTracker,
    system_pending: usize,
    navigation_intents: navigation_intent::NavigationIntents,
    system_cancellations: std::collections::HashMap<u64, (u64, Cancel)>,
    native_property_sheets: std::collections::HashMap<u64,(isize,LocatedFile)>,
    system_navigations: std::collections::VecDeque<(u64, u64, LocatedFile, bool)>,
}
impl OperationHub {
    fn accept_file_report(
        &mut self,
        report: FileReport,
        history: fm_operations::coordinator::history::HistorySnapshot,
        cx: &mut Context<Self>,
    ) {
        self.progress=None;
        match history.next_operation_id {
            Some(next_id) if next_id < i64::MAX as u64 => { IDS.fetch_max(next_id, Ordering::Relaxed); },
            _ => self.operation_ids_exhausted = true,
        }
        if record_enabled() {
            record(serde_json::json!({"event":"file_operation_terminal","report":report}));
        }
        let from_mcp=self.mcp_recycle==Some(report.operation);
        if from_mcp{self.mcp_recycle=None;mcp::review::finished(&report);}
        self.finish_native_move(&report,&history);
        self.operation_completions.push_back(clipboard_paste::Completion::from_report(&report));
        while self.operation_completions.len()>16 {self.operation_completions.pop_front();}
        let cut_owner = self.cut_paste.filter(|(id, _, _)| *id == report.operation)
            .map(|(_, _, owner)| owner);
        self.finish_cut_paste(&report);
        self.busy=false;self.conflict=None;self.runtime.operation_finished();self.undo_depth=report.undo_depth;
        if operation_history::recycle_view_changed(&report) {
            self.recycle.invalidate();
        }
        if !report.changed.is_empty() {
            self.changed_paths = report.changed.iter().map(|f| f.path.clone()).collect();
            self.resync_required = report.items.iter().any(|r| matches!(r.state, ItemState::OutcomeUnknown(_)));
            fm_application::reconcile_directory_file_report(&report, !history.outcome_unknown && !self.resync_required);
            self.revision += 1;
            self.completed_installs = if history.outcome_unknown { None } else {
                directory_startup::InstalledRoots::from_report(&report).map(|roots| (self.revision, roots))
            };
            let changes = fm_application::history_location_changes(&report, &history);
            host_collection::reconcile_receipts(&changes, cx);
            self.locations.push_back((self.revision, changes));
            while self.locations.len() > 8 { self.locations.pop_front(); }
        }
        let complete=report.items.iter().filter(|r|matches!(r.state,ItemState::Complete)).count();
        let cancelled=report.items.iter().filter(|r|matches!(r.state,ItemState::Cancelled)).count();
        let skipped=report.items.iter().filter(|r|matches!(r.state,ItemState::Skipped)).count();
        let errors=if matches!(report.command,FileCommand::Recycle) {
            operation_feedback_model::recycle_error_details(&report).join(" · ")
        } else { report.items.iter().filter_map(|r|match &r.state {ItemState::Failed(e)|ItemState::OutcomeUnknown(e)=>Some(e.as_str()),_=>None}).take(3).collect::<Vec<_>>().join(" · ") };
        self.message=fm_settings::localization::format("完成 {complete} / {} · 跳过 {skipped} · 取消 {cancelled} · 可撤销 {}{}", &[("complete", format!("{}", complete)), ("0", format!("{}", report.items.len())), ("skipped", format!("{}", skipped)), ("cancelled", format!("{}", cancelled)), ("1", format!("{}", report.undo_depth)), ("2", format!("{}", if errors.is_empty(){String::new()}else{format!(" · {}", operation_feedback_model::display_file_errors(&errors))}))]);
        let attention=self.operation_effects.as_ref().filter(|e|e.operation==report.operation).map(|e|e.attention.iter().filter(|notice|!errors.contains(notice.as_str())
            && !operation_feedback_model::recycle_attention_is_localized(&report,notice)).cloned().collect::<Vec<_>>().join(" · ")).unwrap_or_default();
        // Admission failures can have no new durable history row.
        // Keep their exact error visible instead of substituting
        // an older history summary as if this operation completed.
        let submitted_request = self.active_file_request.take();
        let attachment_staging = self.attachment_staging.take();
        if attention.is_empty() && errors.is_empty() { self.terminal_message=Some(self.message.clone()); }
        else {
            if !attention.is_empty() { self.message=format!("{} · {attention}",self.message); }
            self.terminal_message=None;
            #[cfg(windows)]
            if !from_mcp && attachment_staging.is_none() && !fm_platform_windows::elevation::is_elevated()
                && !history.outcome_unknown
                && let Some(req) = &submitted_request
                && (matches!(req.command, FileCommand::Recycle | FileCommand::Transfer(_) | FileCommand::DeletePermanent)
                    || fm_platform_windows::elevation::is_access_denied_error(&errors))
                && let Some(op) = elevated_op_from_request(req, Some(&report))
            {
                self.pending_elevation = Some(PendingElevation {
                    id: report.operation,
                    completed: complete,
                    total: report.items.len(),
                    cut: cut_owner.and_then(|owner| self.clipboard.as_ref()
                        .filter(|p| p.is_cut()).map(|p| (p.sequence, owner))),
                    op: op.into(),
                    reason: errors.clone(),
                });
            }
        }
        self.delete_feedback.finish(&report, submitted_request.as_ref(),
            operation_preferences_host::snapshot(cx).operations.notify);
        self.history = Some(history);
        if !from_mcp && attachment_staging.is_none() && self.pending_elevation.is_none()
            && self.history.as_ref().is_some_and(|h| !h.outcome_unknown)
            && let Some(request) = &submitted_request
        {
            self.delete_feedback.locked_recycle = host_lock_owners::recycle::retry_request(request, &report);
            if self.delete_feedback.locked_recycle.is_some() && attention.is_empty() {
                self.delete_feedback.recycle_status = Some((report.operation, self.message.clone()));
            }
        }
        // Only a local interactive request can offer a separate irreversible action.
        // A recycle approval (especially one from MCP) never authorizes deletion.
        if !from_mcp && attachment_staging.is_none() && self.pending_elevation.is_none()
            && self.settings_delete_available()
            && self.operation_policy.pending_delete_operation().is_none()
            && let Some(request) = &submitted_request
            && let Some((mut alternative, reason)) = operation_feedback_model::permanent_delete_alternative(request, &report)
        {
            let confirmation = next();
            alternative.captured.id = confirmation;
            let gate = &mut self.operation_policy;
            if let Err(error) = gate.apply(operation_preferences_host::snapshot(cx))
                .and_then(|()| gate.offer_permanent_delete(alternative, reason))
            {
                record(serde_json::json!({"event":"permanent_delete_offer_rejected","error":error}));
            } else if let Some(history) = &self.history
                && self.delete_feedback.offered_delete(&report, confirmation, &history.recent)
            {
                self.message.clear();
                self.terminal_message = None;
                if self.operation_effects.as_ref().is_some_and(|effects| effects.operation == report.operation) {
                    self.take_operation_notification();
                }
            }
            self.history_ui_revision = self.history_ui_revision.wrapping_add(1);
            cx.notify();
        }
    }

    pub(crate) fn start_elevation_retry(&mut self, id: u64, owner_hwnd: isize, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_elevation.take() else { return; };
        if pending.id != id {
            self.pending_elevation = Some(pending);
            return;
        }
        if self.history.as_ref().is_some_and(|h| h.outcome_unknown) {
            self.message = fm_settings::localization::tr("history.file_operations_paused").into();
            cx.notify();
            return;
        }
        if !self.settings_delete_available() || self.elevation_running.is_some()
            || self.operation_policy.pending_delete_operation().is_some()
        {
            self.pending_elevation = Some(pending);
            self.message = fm_settings::localization::tr("请等待当前文件操作结束").into();
            cx.notify();
            return;
        }
        let op = pending.op.clone();
        let record = self.runtime.permission_history_writer();
        let label = fm_settings::localization::tr(op.action_label());
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        match std::thread::Builder::new()
            .name("fm-uac-elevation".into())
            .spawn(move || {
                let start = std::time::SystemTime::now();
                let result = fm_platform_windows::elevation::run_elevated_op(owner_hwnd, &op);
                let _ = tx.send(permission_retry::Completion::settle(id, &op, result, start, record));
            })
        {
            Ok(_) => {
                self.busy = true;
                self.elevation_running = Some((rx, pending));
                self.message = fm_settings::localization::format("正在请求管理员权限以{label}…", &[("label", label.to_string())]);
            }
            Err(e) => {
                self.message = fm_settings::localization::format("无法启动提权线程：{e}", &[("e", e.to_string())]);
            }
        }
        self.history_ui_revision = self.history_ui_revision.wrapping_add(1);
        cx.notify();
    }

    pub(crate) fn cancel_elevation_retry(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.pending_elevation.as_ref().is_some_and(|p| p.id == id) {
            if self.pending_elevation.as_ref().is_some_and(|p| p.op.batch().is_some()) {
                self.message = fm_settings::localization::tr("operation.permission.skipped").into();
                self.terminal_message = None;
                self.delete_feedback.permission_retry_result(id, &self.message, false);
            }
            self.pending_elevation = None;
            self.history_ui_revision = self.history_ui_revision.wrapping_add(1);
            cx.notify();
        }
    }

    fn poll_elevation(&mut self) -> bool {
        let Some((rx, ..)) = self.elevation_running.as_ref() else { return false; };
        let permission_retry::Completion { result, history, saved } = match rx.try_recv() {
            Ok(res) => res,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                permission_retry::Completion {
                    result: Err(fm_settings::localization::tr("管理员操作线程意外结束，请检查目标位置").into()),
                    history: None, saved: false,
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
        };
        let (_, pending) = self.elevation_running.take().unwrap();
        self.busy = false;
        let affected = pending.op.affected_paths();
        let label = fm_settings::localization::tr(pending.op.action_label());
        if let Some(sources) = pending.op.batch() {
            let (mut message, success, refresh) =
                permission_retry::feedback(pending.op.action_label(), sources.len(), &result);
            if let Some(update) = history {
                let displayed = self.history.as_mut().is_some_and(|snapshot| update.update_view(snapshot));
                if !success && !update.has_unconfirmed() && let Ok(receipt) = &result {
                    message = fm_settings::localization::format("operation.permission.completed_retained",
                        &[("done", receipt.succeeded.to_string()), ("kept", receipt.failed.len().to_string())]);
                }
                if !saved || !displayed {
                    message.push_str(" · ");
                    message.push_str(fm_settings::localization::tr("operation.permission.history_unsaved"));
                }
            }
            if refresh {
                // Even a missing receipt can mean a partial move. Refresh both
                // endpoints but never automatically resubmit a batch.
                self.recycle.invalidate();
                self.changed_paths = affected;
                self.resync_required = true;
                self.revision = self.revision.wrapping_add(1);
                if matches!(pending.op.as_ref(), fm_platform_windows::elevation::ElevatedOp::Move { .. })
                    && let Some((sequence, owner)) = pending.cut
                    && let Ok(receipt) = &result
                {
                    self.finish_permission_cut(sequence, owner, sources, receipt);
                }
            }
            self.delete_feedback.permission_retry_result(pending.id, &message, success);
            self.terminal_message = success.then(|| message.clone());
            self.message = message;
            self.history_ui_revision = self.history_ui_revision.wrapping_add(1);
            return true;
        }
        match result {
            Ok(outcome) => {
                if outcome.succeeded > 0 {
                    self.changed_paths = affected;
                    self.resync_required = true;
                    self.revision = self.revision.wrapping_add(1);
                }
                if outcome.failed.is_empty() {
                    self.message = fm_settings::localization::format("已以管理员权限完成{label}（{} 项）", &[("label", label.to_string()), ("0", (outcome.succeeded).to_string())]);
                    self.terminal_message = Some(self.message.clone());
                } else {
                    let err_preview = outcome.failed.iter().take(2).cloned().collect::<Vec<_>>().join(" · ");
                    self.message = fm_settings::localization::format("管理员{label}部分失败（成功 {} 项，失败 {} 项）：{err_preview}", &[("label", label.to_string()), ("0", (outcome.succeeded).to_string()), ("1", (outcome.failed.len()).to_string()), ("err_preview", err_preview.to_string())]);
                    self.terminal_message = None;
                }
            }
            Err(err) => {
                self.message = if err == "已取消管理员授权" {
                    fm_settings::localization::tr("已取消管理员授权").into()
                } else { err };
                self.terminal_message = None;
            }
        }
        true
    }

    fn new(roots: Vec<PathBuf>, user_operations: bool, cx: &mut Context<Self>) -> Self {
        let preferences = shared_preferences::entity(cx);
        cx.observe(&preferences, |s, _, cx| s.sync_operation_preferences(cx)).detach();
        let mut runtime = Runtime::new();
        runtime.configure_operation_scope(if user_operations {
            fm_operations::coordinator::ExecutionScope::UserCaptured
        } else { fm_operations::coordinator::ExecutionScope::Isolated(roots.clone()) }).expect("immutable application operation scope");
        let recycle_wake = runtime.wake_handle();
        let recycle = host_recycle_page::Coordinator::new(
            fm_recycle_bin::RecycleService::windows(move || recycle_wake.notify()),
        );
        // One owned cursor preserves notifications queued before registration
        // and across maintenance timeouts; Runtime itself remains in the hub.
        let mut operation_events = runtime.event_listener();
        cx.spawn(async move |s,cx| loop {
            let idle_launcher = app_lifecycle::launcher_only()
                && cx.update(|app| app.windows().is_empty()).unwrap_or(false);
        let maintenance_ms = if idle_launcher {
            250
        } else {
            let idle_hub = s
                .update(cx, |hub, _| {
                    !hub.busy
                        && hub.active_file_request.is_none()
                        && hub.system_pending == 0
                        && hub.elevation_running.is_none()
                })
                .unwrap_or(false);
            if idle_hub { 250 } else { 40 }
        };
            if operation_wake::wait(&mut operation_events,
                Timer::after(Duration::from_millis(maintenance_ms))).await == operation_wake::Wake::Closed { break; }
            if s.update(cx,|s,cx| {
                let mut dirty=s.delete_feedback.expire();
                s.poll_native_move_cancel(cx);
                while let Ok(e)=s.runtime.rx.try_recv() {
                    match e {
                        Event::System(report)=>{
                            if fm_contracts::directory_timing::enabled() {fm_contracts::directory_timing::emit("ui_system_received",std::path::Path::new(""),serde_json::json!({"request":report.request.id,"session":report.request.session}));}
                            let open = report.request.command == SystemCommand::Open;
                            let current = !open || s.navigation_intents.current(report.request.session, report.request.id);
                            if !current {
                                s.system_pending=s.system_pending.saturating_sub(1);
                                s.system_cancellations.remove(&report.request.id);
                                record(serde_json::json!({"event":"stale_system_open_discarded","request":report.request.id,"session":report.request.session}));
                                continue;
                            }
                            if open && matches!(&report.outcome, SystemOutcome::Submitted) {
                                s.navigation_intents.submitted(report.request.session, report.request.id);
                                host_search::report_quick_open_result(report.request.session, report.request.id, Ok(()), cx);
                            }
                            if open && matches!(&report.outcome,SystemOutcome::Failed(_)|SystemOutcome::Cancelled) {
                                s.navigation_intents.failed_new_tab(report.request.session,report.request.id);
                            }
                            if open {
                                let error = match &report.outcome {
                                    SystemOutcome::Failed(error) => Some(error.clone()),
                                    SystemOutcome::Cancelled => Some(fm_settings::localization::tr("已取消").into()),
                                    _ => None,
                                };
                                if let Some(error) = error {
                                    host_search::report_quick_open_result(report.request.session, report.request.id, Err(error), cx);
                                }
                            }
                            s.accept_search_open(&report, cx);
                            s.accept_home_open(&report, cx);
                            record(serde_json::json!({"event":"system_command_terminal","report":report}));
                            s.system_pending=s.system_pending.saturating_sub(1);
                            s.system_cancellations.remove(&report.request.id);
                            let label=fm_settings::localization::tr(report.request.command.label());
                            let first_path = report.request.files.first().map(|f| f.path.display().to_string());
                            match &report.outcome {
                                SystemOutcome::Submitted => {
                                    if matches!(report.request.command, SystemCommand::Open | SystemCommand::OpenWith) {
                                        debug_console::emit(
                                            debug_console::Category::Shell,
                                            "shell.system.open",
                                            fm_settings::localization::format("已通过系统执行「{label}」（{} 项）", &[("label", label.to_string()), ("0", (report.request.files.len()).to_string())]),
                                            format!("req={} session={}", report.request.id, report.request.session),
                                            first_path,
                                        );
                                    }
                                }
                                SystemOutcome::Failed(err) => {
                                    debug_console::emit(
                                        debug_console::Category::Anomaly,
                                        "anomaly.system_failed",
                                        fm_settings::localization::format("系统命令「{label}」失败：{err}", &[("label", label.to_string()), ("err", err.to_string())]),
                                        format!("req={} session={}", report.request.id, report.request.session),
                                        first_path,
                                    );
                                }
                                _ => {}
                            }
                            s.message=match report.outcome {
                                SystemOutcome::Submitted=>String::new(),
                                SystemOutcome::ClipboardWritten{..}=>{s.clipboard=None;String::new()},
                                SystemOutcome::Navigate(file)=>{s.system_navigations.push_back((report.request.id,report.request.session,file,matches!(report.request.origin,CommandOrigin::Sidebar)));while s.system_navigations.len()>8{s.system_navigations.pop_front();}String::new()},
                                SystemOutcome::Cancelled=>String::new(),
                                SystemOutcome::Failed(e)=>format!("{label} · {e}"),
                            };
                        }

                        Event::Progress(p)=>{s.message=format!("{} / {} B",p.completed_bytes,p.total_bytes);s.progress=Some(p);},
                        Event::Conflict(c)=>{record(serde_json::json!({"event":"file_conflict","conflict":c}));s.message=fm_settings::localization::format("同名冲突：{}", &[("0", format!("{}", c.existing.path.display()))]);s.conflict=Some(c);},
                        Event::ExternalPrepared {id,result}=>s.shell_prepared(id,result,cx),
                        Event::ExternalFinished {id,result}=>s.shell_finished(id,result,cx),
                        Event::HistoryReviewed { generation, result } => s.accept_history_review(generation, result),
                        Event::HistoryResumed { generation, result, continuing } => s.accept_history_resume(generation, result, continuing),
                        Event::HistoryChecked { epoch, checks } => {
                            if s.runtime.history_checks_current(epoch) {
                                if let Some(history)=&mut s.history {
                                    if history.next_operation_id==checks.next_operation_id && history.checks!=checks {
                                        history.checks=checks;dirty=true;
                                    } else {continue;}
                                } else {continue;}
                            } else {continue;}
                        },
                        Event::OperationEffects(effects) => s.accept_operation_effects(effects),
                        Event::FileOperation { report, history } => s.accept_file_report(report, history, cx),
                        _=>{}
                    }
                    dirty=true;
                }
                let file_progress=s.runtime.file_operation_progress();
                if file_progress!=s.file_progress {s.file_progress=file_progress;dirty=true;}
                s.runtime.poll_history_checks();
                s.pump_recycle(cx);
                s.poll_shell(cx);
                if s.poll_elevation() { dirty = true; }
                if dirty {s.history_ui_revision=s.history_ui_revision.wrapping_add(1);cx.notify();}
            }).is_err(){break;}
        }).detach();
        Self {
            settings_activity: Default::default(),
            delete_feedback: Default::default(),
            active_file_request: None,
            attachment_staging: None,
            pending_elevation: None,
            elevation_running: None,
            inbound_moves: Default::default(),
            inbound_receipts: Default::default(),
            operation_policy: Default::default(),
            operation_effects: None,
            shell: Default::default(),
            runtime,
            recycle,
            mcp_recycle: None,
            recycle_receipt: None,
            roots,
            user_operations,
            message: if user_operations { fm_settings::localization::tr("已就绪 · 操作仅针对您选择并确认的文件和目标") } else { fm_settings::localization::tr("隔离测试 · 仅允许显式样本根内操作") }.into(),
            terminal_message: None,
            drop_message: None,
            revision: 0,
            busy: false,
            conflict: None,
            undo_depth: 0,
            history: None,
            operation_ids_exhausted: false,
            progress: None,
            file_progress: None,
            history_generation: 0,
            history_ui_revision: 1,
            history_pending: None,
            journals: vec![],
            clipboard: None,
            file_clipboard_transfer: Default::default(),
            cut_paste: None,
            locations: Default::default(),
            changed_paths: Vec::new(),
            operation_completions: Default::default(),
            completed_installs: None,
            resync_required: false,
            search_usage: Default::default(),
            system_pending: 0,
            navigation_intents: Default::default(),
            system_cancellations: Default::default(),
            native_property_sheets: Default::default(),
            system_navigations: Default::default(),
        }
    }
    fn system(&mut self, request: SystemRequest, owner: isize, cx: &mut Context<Self>) {
        self.system_with_preflight(request, owner, None, cx);
    }

    fn system_with_preflight(
        &mut self,
        request: SystemRequest,
        owner: isize,
        preflight: Option<(Cancel, fm_application::SystemPreflight)>,
        cx: &mut Context<Self>,
    ) {
        let _timing=fm_contracts::directory_timing::Span::new("ui_system_dispatch",std::path::Path::new(""));
        if fm_contracts::directory_timing::enabled() {fm_contracts::directory_timing::emit("ui_system_queued",std::path::Path::new(""),serde_json::json!({"request":request.id,"session":request.session}));}
        if request.command == SystemCommand::Open {
            self.navigation_intents.begin(request.session, request.id);
        }
        if self.shell.reservation.is_some() {self.message=fm_settings::localization::tr("系统菜单操作仍在运行").into();cx.notify();return;}
        let open_reference_while_listing = request.command == SystemCommand::Open
            && matches!(request.origin, CommandOrigin::Sidebar) && self.recycle.is_listing();
        if self.recycle.is_busy() && !open_reference_while_listing {
            self.message=fm_settings::localization::tr("回收站任务仍在运行，系统命令未执行").into();cx.notify();return;
        }
        self.native_property_sheets.retain(|id,_|self.system_cancellations.contains_key(id));
        let property=if request.command==SystemCommand::Properties{
            request.files.first().map(|file|(owner,file.clone()))
        }else{None};
        if property.as_ref().is_some_and(|target|self.native_property_sheets.values().any(|current|current==target)){
            self.message=fm_settings::localization::tr("此项目的 Windows 属性已打开或正在打开").into();cx.notify();return;
        }
        record(serde_json::json!({"event":"system_command_captured","request":request}));
        let id = request.id;
        let session = request.session;
        let opening = request.command == SystemCommand::Open;
        let (cancel, preflight) = preflight.map(|(cancel, check)| (cancel, Some(check))).unwrap_or_default();
        match self
            .runtime
            .system_checked(request, self.roots.clone(), owner, cancel.clone(), preflight)
        {
            Ok(()) => {
                self.system_cancellations.insert(id, (session, cancel));
                if let Some(target)=property{self.native_property_sheets.insert(id,target);}
                self.system_pending += 1;
                self.message = if opening {fm_settings::localization::tr("正在打开，请稍候…").into()} else {String::new()};
            }
            Err(e) => self.message = e,
        }
        cx.notify();
    }
    fn dispatch(&mut self, intent: OperationIntent, cx: &mut Context<Self>) {
        self.request(intent.into(), cx);
    }
    /// Settings confirmation must recheck the current shared admission state.
    fn settings_delete_available(&self) -> bool {
        !self.busy && self.system_pending == 0 && !self.recycle.is_busy()
            && !self.operation_ids_exhausted
            && !self.history.as_ref().is_some_and(|h| h.outcome_unknown)
            && !fm_platform_windows::native_drag::is_active()
            && self.shell.controller.is_stopped()
    }
    fn request(&mut self, request: FileRequest, cx: &mut Context<Self>) {
        let id = request.captured.id;
        let recycle = matches!(request.command, FileCommand::Recycle);
        self.admit_file_request(request, None, cx);
        if recycle && self.delete_feedback.running_id() != Some(id) {
            if self.operation_policy.pending_delete().is_some_and(|p|p.operation==id) {
                self.delete_feedback.hide_preflight(id); // Existing confirmation remains authoritative.
            } else {
                self.delete_feedback.error(id, self.message.clone());
            }
            cx.notify();
        }
    }
    fn admit_file_request(&mut self, request: FileRequest, content: Option<Vec<u8>>, cx: &mut Context<Self>) -> bool {
        let blocked = if self.busy {
            Some(("running", "请等待当前文件操作结束"))
        } else if self.history.as_ref().is_some_and(|h| h.outcome_unknown) {
            Some(("unconfirmed_history", "history.file_operations_paused"))
        } else if !self.shell.controller.is_stopped() {
            Some(("shell_menu_active", "operation.waiting_for_shell_menu"))
        } else {
            None
        };
        if let Some((reason, message)) = blocked {
            if matches!(request.command, FileCommand::Recycle) {
                debug_console::recycle_gate(request.captured.id, reason);
            }
            record(serde_json::json!({
                "event": "file_operation_blocked", "id": request.captured.id, "reason": reason,
                "shell_phase": format!("{:?}", self.shell.controller.phase()),
                "shell_reservation": format!("{:?}", self.shell.reservation),
            }));
            self.message = fm_settings::localization::tr(message).into();
            cx.notify();
            return false;
        }
        if self.recycle.is_busy() { self.message=fm_settings::localization::tr("回收站任务仍在运行，文件操作未执行").into();cx.notify();return false; }
        if self.operation_ids_exhausted {
            self.message =
                "Operation identifiers exhausted; request rejected without execution".into();
            cx.notify();
            return false;
        }
        if record_enabled() {
            record(serde_json::json!({"event":"file_operation_captured","request":request}));
        }
        self.request_with_preferences(request, content, cx)
    }
    fn decide(&mut self, choice: ConflictChoice, apply_to_remaining: bool, cx: &mut Context<Self>) {
        if self.conflict.is_some() {
            if let Err(error) = self.runtime.resolve_conflict_with_scope(choice, apply_to_remaining) {
                record(serde_json::json!({"event":"file_conflict_decision_expired","error":error}));
                self.message = fm_settings::localization::tr("conflict.decision_expired").into();
            }
            self.conflict = None;
        }
        cx.notify();
    }
}
enum CapturedAction {
    Properties(host_properties::PendingCapture),
    PropertiesSystem(host_properties::SystemCapture),
    ContextMenu(fm_application::context_menu::Binding),
    ContextMenuAuthorize { original:fm_application::context_menu::Binding, current:fm_application::context_menu::Binding },
    Collection { ticket:Ticket, view_revision:u64, revision:u64 },
    NativeDrag(external_drag::CaptureBinding),
    Execute(FileRequest),
    Clipboard(bool),
    ClipboardCapture(clipboard_transfer::Capture),
    System(SystemRequest, Option<RowId>, Option<fm_query::ranking::OpenContext>),
    PickerConfirm,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum TabKind {
    Home,
    Directory,
    Search,
    Settings,
    Recycle,
    Space,
}
impl TabKind {
    fn has_address(self) -> bool {
        matches!(self, Self::Directory | Self::Home | Self::Recycle | Self::Settings | Self::Space)
    }
}
struct PrimaryWindow(WindowHandle<Browser>);
impl Global for PrimaryWindow {}
struct IndependentSearchWindow(WindowHandle<Browser>);
impl Global for IndependentSearchWindow {}
#[derive(Clone)]
struct PickerAppServices {
    root: PathBuf,
    target: PathBuf,
    theme: Entity<ThemeSnapshot>,
    operations: Entity<OperationHub>,
    display: Option<DisplayId>,
}
impl Global for PickerAppServices {}
// A previously accepted projection may stay on screen while a new Open is
// pending. It remains bound to its old ticket and cannot authorize interaction.
struct NavigationFrame {
    source: PathBuf,
    recursive: bool,
    started: Instant,
    pending_view: Option<fm_contracts::ViewSummary>,
}
const DIRECTORY_LOADING_DELAY: Duration = Duration::from_millis(200);
#[derive(Clone, Copy)]
struct LiveAnchor {
    ticket: Ticket,
    top: usize,
    row: Option<RowId>,
    fractional_offset: f32,
    offset_y: f32,
}
#[derive(Clone)]
struct ReturnViewport {
    root: LocatedFile,
    anchor: Option<LocatedFile>,
    top: usize,
    ratio: f32,
}
struct Tab {
    alphabet: std::rc::Rc<alphabet_rail::Rail>,
    #[cfg(feature="experimental-compact-index")]
    experimental: Option<experimental_browser::TabRoute>,
    pending_directory_startup: Option<directory_startup::Pending>,
    pending_tab_admission: Option<tab_admission::Pending>,
    top_pinned: bool,
    custom_title: Option<String>,
    last_top_activity: Instant,
    panes: workspace_host::PaneState,
    home_pane_return_session: Option<u64>,
    workspace_settings: Option<workspace_host::SettingsState>,
    legacy_settings_presentation: Option<Entity<settings_tab::appearance::SettingsUi>>,
    recycle_cursor: Option<fm_recycle_bin::RecycleIdentity>,
    recycle_anchor: Option<fm_recycle_bin::RecycleIdentity>,
    search_draft: Option<fm_query::suggestions::SavedSearch>,
    search_page: Option<host_search_page::SearchBinding>,
    space_page: Option<Entity<space_map::Analyzer>>,
    kind: TabKind,
    recursive: Option<bool>,
    initial_recursive_depth: Option<u16>,
    tree_disclosure: tree_disclosure::Pending,
    click_intent: Option<directory_click_intent::Pending>,
    source_intent: Cancel,
    provisional_epoch: Option<u64>,
    sibling_reveal: Option<(Ticket,LocatedFile)>,
    sibling_restore: Option<(Ticket,LocatedFile)>,
    sibling_restore_ack: Option<(Ticket,u64)>,
    sibling_restore_wait_view: bool,
    pending_file_reveal: Option<(Ticket, fm_application::FileFocus)>,
    sleeping: bool,
    view_reference: Option<fm_settings::ViewReference>,
    memory_pending: Option<session_memory::Pending>,
    scroll_restore: Option<session_memory::ScrollRestore<session_memory::Projection<Ticket>>>,
    viewport_control: Option<session_memory::Projection<Ticket>>,
    sort_viewport: Option<sort_viewport_intent::Intent>,
    restored_viewport: Option<session_memory::RestoredViewport>,
    memory_seen: Option<session_memory::Stamp>,
    cancelled_filter_memory: Option<session_memory::CancelledFilterMemory>,
    cancelled_filter_restoring: bool,
    cancelled_filter_live: bool,
    initial_navigation: Option<session_memory::InitialNavigation>,
    memory_selection_queued: Option<session_memory::Projection<Ticket>>,
    memory_loaded: bool,
    memory_notice: String,
    index_notice: String,
    memory_retry: Instant,
    defer_restored_media: bool,
    session: Session,
    preview: UiText,
    image: Option<std::sync::Arc<RenderImage>>,
    media: Option<Entity<media_controls::MediaView>>,
    preview_mode: preview_window::PaneMode,
    inspector_pdf: workspace_host::InspectorPdf,
    options: ViewOptions,
    hidden_visibility: hidden_visibility::Transition,
    query_generation: u64,
    search_scope: SearchScope,
    root_file: Option<LocatedFile>,
    navigation_expected: Option<FileId>,
    navigation_frame: Option<NavigationFrame>,
    // Logical history cursor until the requested directory publishes a View.
    pending_navigation: Option<fm_settings::SavedTab>,
    relocating: bool,
    unavailable: bool,
    view: Option<ViewSummary>,
    cache: std::collections::BTreeMap<usize, DirectoryRow>,
    pending_pages: std::collections::HashSet<usize>,
    pending_pages_since: Option<Instant>,
    selection_fresh: std::collections::HashSet<usize>,
    directory_ticket: Option<Ticket>,
    scan_progress:directory_scan_progress::State,
    task: Cancel,
    primary: Option<(RowId, LocatedFile)>,
    total: usize,
    offset: usize,
    anchor: Option<RowId>,
    keep_anchor: bool,
    top: usize,
    top_row: Option<RowId>,
    // Retry admission on the next viewport request, never replay old coordinates.
    anchor_retry: Option<Ticket>,
    fractional_offset: f32,
    depth: u16,
    scroll: UniformListScrollHandle,
    geometry: views::Geometry,
    horizontal: ScrollHandle,
    horizontal_grab: std::rc::Rc<std::cell::Cell<Option<f32>>>,
    return_viewports: Vec<ReturnViewport>,
    history_viewport: Option<(Ticket, ReturnViewport)>,
    back: Vec<fm_settings::SavedTab>,
    forward: Vec<fm_settings::SavedTab>,
}
impl Tab {
    /// Escape dismisses the current gesture. A committed listing must remain
    /// usable for paging, filtering and sorting, including on global tabs.
    fn keep_listing_on_escape(&self) -> bool {
        // The index can keep the last committed rows visible while staging the
        // next request. Escape must still reach that pending request.
        #[cfg(feature="experimental-compact-index")]
        if self.experimental.as_ref().is_some_and(|route| route.busy()) { return false; }
        let search_page = self.kind == TabKind::Search;
        if search_page && self.directory_ticket.is_none() && self.view.is_none()
            && self.search_draft.as_ref().is_some_and(|s| search_ui::quick_scope::idle(true, s)) {
            return true;
        }
        directory_cancel_policy::keep_idle_directory_live(
            self.kind == TabKind::Directory || search_page,
            self.directory_projection_current(), self.task.is_cancelled(),
            self.view.as_ref().map(|view| &view.state),
        )
    }
    fn folder_view_path(&self, primary: bool) -> Option<&std::path::Path> {
        (primary && self.kind == TabKind::Directory && self.options.query.is_none()
            && self.options.search.is_none() && self.session.directory.is_absolute())
            .then_some(self.session.directory.as_path())
    }
    fn send_directory_command(&self, client:&fm_application::DirectoryClient, command:DirectoryCommand, cx:&mut App)->Result<(),String>{
        #[cfg(feature="experimental-compact-index")]
        if compact_owner::is_present(cx){
            let ticket=experimental_browser::command_ticket(&command).ok_or("command requires explicit experimental navigation/close admission")?;
            if self.directory_ticket!=Some(ticket)||!self.session.accepts(ticket){return Err("stale experimental directory ticket".into())}
            let route=self.experimental.as_ref().ok_or("experimental pane is not admitted")?;
            if route.busy(){return Err("experimental navigation pending or closing".into())}
            return pane_dispatch::send(route.pane,command,cx);
        }
        client.send(command)
    }
    fn discard_stale_restored_viewport(&mut self) {
        let valid=self.directory_projection_current() && self.restored_viewport.as_ref().is_none_or(|restore|
            self.view.as_ref().is_some_and(|view|restore.matches(view,self.cache.get(&restore.index).map(|row|row.id))));
        if !valid {self.restored_viewport=None;}
    }
    fn restored_viewport_pending(&self) -> bool {
        self.restored_viewport.as_ref().is_some_and(|restore|!restore.confirmed())
    }
    fn committed_unpresented_restore(&self) -> bool {
        self.directory_projection_current() && self.memory_loaded && self.scroll_restore.is_none()
            && self.anchor_retry.is_none() && self.memory_pending.is_none()
            && self.view_reference.as_ref().is_some_and(|reference|reference.key.is_some())
            && self.restored_viewport.as_ref().is_some_and(|restore|restore.unpresented()
                && self.view.as_ref().is_some_and(|view|restore.matches(view,self.cache.get(&restore.index).map(|row|row.id))
                    && restore.unchanged_memory(view,&self.options,self.search_scope)))
    }
    fn new_sort_viewport_intent(&self)->Option<sort_viewport_intent::Intent> {
        let view=self.view.as_ref()?;let root=view.root_file.clone()?;
        if self.directory_ticket!=Some(view.ticket)||!self.session.accepts(view.ticket){return None;}
        let base=self.scroll.0.borrow().base_handle.clone();
        Some(sort_viewport_intent::Intent{origin:sort_viewport_intent::Origin::ExplicitSort,ticket:view.ticket,root,query:self.query_generation,revision:view.revision,awaiting_query:true,publication:None,
            x:sort_viewport_intent::ratio(-f32::from(self.horizontal.offset().x),f32::from(self.horizontal.max_offset().width)),
            y:sort_viewport_intent::ratio(-f32::from(base.offset().y),f32::from(base.max_offset().height)),deadline:Instant::now()+Duration::from_secs(5),retired:false})
    }
    fn record_sort_capture(&self,source:&'static str,reason:&'static str){
        let base=self.scroll.0.borrow().base_handle.clone();
        if let Some(i)=&self.sort_viewport {record(serde_json::json!({"event":"sort_viewport_capture","source":source,"reason":reason,"ticket":i.ticket,"query":i.query,"view_query":self.view.as_ref().map(|v|v.query_generation),"revision":i.revision,"ratio_y":i.y,"origin":format!("{:?}",i.origin),"retired":i.retired,"deadline_remaining_ms":i.deadline.saturating_duration_since(Instant::now()).as_millis(),"old_y":f32::from(base.offset().y),"max_y":f32::from(base.max_offset().height),"viewport_height":f32::from(base.bounds().size.height)}));}
    }
    fn capture_sort_viewport(&mut self) {
        let Some(intent)=self.new_sort_viewport_intent()else{return;};
        sort_viewport_intent::capture_explicit(&mut self.sort_viewport,intent);
        self.record_sort_capture("explicit-sort","new-user-intent");
    }
    fn capture_size_publication(&mut self,ticket:Ticket,query:u64,sequence:u64,receipt:sort_viewport_intent::SharedReceipt) {
        if self.directory_ticket!=Some(ticket)||self.query_generation!=query||self.view.as_ref().is_none_or(|v|v.ticket!=ticket||v.query_generation!=query){return;}
        let Some(current)=self.new_sort_viewport_intent()else{return;};
        let reason=sort_viewport_intent::adopt_publication(&mut self.sort_viewport,current,sequence,receipt);
        self.record_sort_capture("size-publication",reason);
    }
    fn take_viewport_control(&mut self, reason: &'static str) {
        self.history_viewport = None;
        self.pending_file_reveal = None;
        if let Some(intent)=&mut self.sort_viewport {intent.retired=true;intent.publication=None;}
        self.hidden_visibility.release_anchor();
        if self.directory_projection_current() {
            self.viewport_control = self.memory_projection();
            if let (Some(owner), Some(restore)) = (self.viewport_control, &mut self.scroll_restore) {
                restore.revoke(owner);
            }
        }
        if self.restored_viewport.take().is_some() {
            record(serde_json::json!({"event":"session_memory_viewport_user_control",
                "ticket":self.directory_ticket,"reason":reason}));
        }
    }
    /// Stale sort rows are paint only and belong to this exact directory ticket.
    fn retained_sort_frame(&self) -> bool {
        if self.search_page.as_ref().is_some_and(|page| page.retaining_order) { return true; }
        if self.kind!=TabKind::Directory
            || (self.search_scope==SearchScope::Global && self.options.query.is_some())
            || self.navigation_frame.is_some() || self.sleeping || self.unavailable || self.relocating {return false;}
        let (Some(v),Some(intent))=(&self.view,&self.sort_viewport) else{return false;};
        intent.origin==sort_viewport_intent::Origin::ExplicitSort
            && self.directory_ticket==Some(v.ticket) && self.session.accepts(v.ticket)
            && intent.matches(v.ticket,v.root_file.as_ref(),self.query_generation)
            && (intent.awaiting_query || v.query_generation!=self.query_generation)
            && matches!(v.state, LoadState::Complete|LoadState::Partial(_)|LoadState::Empty)
            && !self.cache.is_empty()
    }
    fn directory_projection_current(&self) -> bool {
        directory_startup::projection_current(&self.session,self.directory_ticket,self.query_generation,
            self.view.as_ref().map(|view|(view.ticket,view.query_generation)),
            self.pending_directory_startup.is_some(),self.navigation_frame.is_some(),
            self.relocating||self.unavailable||self.sleeping)
    }
    // Geometry and its scroll handles are a pair from the last actual layout.
    // Do not rebuild geometry from new preferences or use a measurement range.
    fn live_anchor(&self) -> Option<LiveAnchor> {
        if !self.directory_projection_current() {
            return None;
        }
        let view = self.view.as_ref()?;
        if let Some(restore)=self.restored_viewport.as_ref().filter(|restore|
            restore.matches(view,self.cache.get(&restore.index).map(|row|row.id))) {
            if !restore.confirmed() {return None;}
            return Some(LiveAnchor {ticket:view.ticket,top:restore.index,
                row:self.cache.get(&restore.index).map(|row|row.id),
                fractional_offset:if self.geometry.kind==views::LayoutKind::List {0.} else {restore.ratio*self.geometry.band_height},
                offset_y:f32::from(self.scroll.0.borrow().base_handle.offset().y)});
        }
        let g = self.geometry;
        let offset = self.scroll.0.borrow().base_handle.offset();
        let x = -f32::from(self.horizontal.offset().x);
        let y = -f32::from(offset.y);
        if !g.band_height.is_finite() || g.band_height <= 0. || g.columns == 0
            || g.list_rows == 0 || !x.is_finite() || !y.is_finite() { return None; }
        if g.kind == views::LayoutKind::List && (!g.item_width.is_finite()
            || !g.gap.is_finite() || g.item_width + g.gap <= 0.) { return None; }
        let y = y.max(0.);
        let top = g.source_at_offsets(x.max(0.), y, view.rows);
        Some(LiveAnchor {
            ticket: view.ticket,
            top,
            row: self.cache.get(&top).map(|row| row.id),
            fractional_offset: y.rem_euclid(g.band_height),
            offset_y: f32::from(offset.y),
        })
    }
    fn flush_live_anchor(
        &mut self,
        hwnd: isize,
        source: &'static str,
        send: impl FnOnce(DirectoryCommand) -> Result<(), String>,
    ) -> bool {
        self.discard_stale_restored_viewport();
        let Some(live) = self.live_anchor() else { return false; };
        self.anchor_retry = self.anchor_retry.filter(|ticket| *ticket == live.ticket);
        let retrying = self.anchor_retry.is_some();
        let changed = live.top != self.top || (live.row.is_some() && live.row != self.top_row);
        self.fractional_offset = live.fractional_offset;
        if retrying || changed {
            self.top = live.top;
            self.top_row = live.row;
            self.anchor_retry = Some(live.ticket);
            // Keep display/cache coordinates fresh while an explicit memory
            // restore owns the actor anchor; retry its resulting live position.
            if self.scroll_restore.is_some()
                || (self.kind == TabKind::Directory && !self.memory_loaded) { return false; }
            self.anchor_retry = send(DirectoryCommand::Anchor {
                ticket: live.ticket, row: live.row, index: live.top,
            }).err().map(|_| live.ticket);
            if changed || !retrying || self.anchor_retry.is_none() {
                record(serde_json::json!({"event":"list_anchor","hwnd":hwnd,
                    "session":self.session.id,"index":live.top,"row":live.row,
                    "offset_y":live.offset_y,"source":source,
                    "anchor_admitted":self.anchor_retry.is_none()}));
            }
        }
        self.anchor_retry.is_none()
    }
    // Terminal navigation outcomes revoke delivery as well as stopping work.
    // A View already queued before cancellation must not revive this generation.
    fn retire_directory_generation(&mut self) {
        self.pending_directory_startup=None;
        self.revoke_memory_restore(false,"directory-retired");
        self.task.cancel();
        self.tree_disclosure=Default::default();
        self.session.cancel(Lane::Directory);
        self.directory_ticket = None;
        self.anchor_retry = None;
        self.restored_viewport = None;
    }
    // Keep only a still-unadmitted live anchor across a verified unchanged
    // refresh. Navigation and explicit/scheduled memory restoration keep priority.
    fn preserve_unsent_refresh_anchor(&self, next: &ViewSummary) -> bool {
        self.navigation_frame.is_none() && self.scroll_restore.is_none() && self.memory_loaded
            && self.directory_ticket == Some(next.ticket) && self.session.accepts(next.ticket)
            && self.query_generation == next.query_generation
            && self.anchor_retry.is_some_and(|pending| self.view.as_ref().is_some_and(|previous| {
                pending == previous.ticket
                    && previous.ticket.session == next.ticket.session
                    && previous.ticket.lane == next.ticket.lane
                    && previous.ticket.generation < next.ticket.generation
                    && previous.cache_epoch != 0 && previous.cache_epoch == next.cache_epoch
                    && previous.root_file.is_some() && previous.root_file == next.root_file
                    && previous.query_generation == next.query_generation
                    && previous.revision == next.revision && previous.root == next.root
                    && previous.rows == next.rows
            }))
    }
}
#[derive(Clone)]
enum FileDragSource {
    Space(space_map::drag::Source),
    Directory { client:pane_commands::CapturePort, ticket:Ticket, revision:u64, selection_revision:u64, one:Option<RowId> },
    Collection(host_collection::drag::ReferenceDrag),
}
#[derive(Clone)]
struct FileDrag {
    // Weak visual only. The live drag ghost or pending handoff owns the immutable pixels.
    preview: drag_visuals::FrameSlot,
    destination: drag_destination::Hint,
    native_press: std::rc::Rc<std::cell::RefCell<Option<external_drag::BoundPress>>>,
    source:FileDragSource,
    claim:host_collection::bridge::DropClaim,
    count:usize,
    icons:Vec<drag_visuals::FileIcon>,
    theme:Entity<ThemeSnapshot>,
}
impl Render for FileDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        drag_visuals::file_icon_stack(&self.icons,self.count,self.theme.read(cx))
    }
}
struct Browser {
    window_title: window_title::State,
    workspace: Option<workspace_host::Binding>,
    workspace_transfer: Option<workspace_host::Pending>,
    search_panel: Entity<search_ui::SearchPanel>,
    advanced_search: bool,
    tree_tools: bool,
    view_menu: views::menu::MenuState,
    approved_chrome: chrome_host::State,
    file_context: host_context_menu::State,
    file_context_warm: host_context_menu::WarmMenu,
    file_context_layout: host_context_menu::LayoutCache,
    file_context_icons: shell_ui::context_menu::editor::library_icons::ArtworkCache,
    recent_actions_hover: Option<(u64, u64)>,
    directory_feedback: host_directory_feedback::State,
    tags: host_tags::State,
    profile_compat: host_profile_compat::Host,
    preview_sidebar: bool,
    sidebar_state: sidebar::State,
    preview_resize: Option<workspace_host::InspectorResize>,
    preview_body_height: std::rc::Rc<std::cell::Cell<f32>>,
    inspector_pdf_page: Entity<input::Input>,
    preview_mode_focus: [FocusHandle; 2],
    history_panel: Entity<operation_history::HistoryPanel>,
    show_history: bool,
    operation_notice: std::cell::Cell<notification_card::NotificationSlot>,
    restore_history_focus: bool,
    seen_history_revision: u64,
    pending_tab_transfer: Option<tab_transfer::Pending>,
    batch_rename: Option<batch_rename::Form>,
    index_management: index_management::State,
    transfer_ui: transfer_ui::State,
    is_primary: bool,
    session_io: Option<session_io::Client>,
    session_leases: Vec<(u64, Option<u64>)>,
    tab_checkpoint: Option<navigation::TabCheckpoint>,
    session_closing: Option<Instant>,
    session_close_ready: bool,
    session_close_failed: bool,
    session_close_hidden: bool,
    pending_tab_close: Option<(u64, Instant)>,
    failed_tab_close: Option<u64>,
    session_window: Option<AnyWindowHandle>,
    #[cfg(all(windows, feature = "experimental-native-filename-index"))]
    search_activation: Option<(AnyWindowHandle, gpui::Subscription)>,
    #[cfg(all(windows, feature = "experimental-native-filename-index"))]
    search_window_active: bool,
    quick_presentation: quick_presentation::State,
    quick_folder: host_search::QuickFolderState,
    quick_transition: Option<Task<()>>,
    quick_blur: Option<Task<()>>,
    quick_native_configured: bool,
    last_quick_trace: Option<serde_json::Value>,
    pin_name: Entity<input::Input>,
    settings_query: Entity<input::Input>,
    pin_edit: Option<u64>,
    selected_pin: Option<u64>,
    top_tab_rename: Option<(workspace_host::TabNameTarget, Entity<input::Input>)>,
    functionality: host_functionality::State,
    collection: host_collection::State,
    git: Option<Box<git_integration::State>>,
    lock_owners: Option<host_lock_owners::State>,
    properties: Option<host_properties::State>,
    properties_focus_return: bool,
    properties_requests: host_properties::RequestGate,
    command_palette: command_palette::PaletteState,
    nas_index_path: Entity<input::Input>,
    picker_session: Option<file_dialog::PickerSession>,
    pending_rebind_retry: Option<(Instant, u8)>,
    blank_projection_recovery: Option<(u64, Instant, bool)>,
    pending_pin_bindings: std::collections::HashMap<u64, (fm_settings::bookmarks::Surface, u64, LocatedFile)>,
    preferences: Entity<settings::State>,
    font_picker: font_picker::FontPickerState,
    pref_font: Entity<input::Input>,
    pref_name_size: Entity<input::Input>,
    pref_details_size: Entity<input::Input>,
    pref_depth: Entity<input::Input>,
    pref_hotkey: Entity<input::Input>,
    settings_revision: u64,
    last_row_height: f32,
    applied_preferences: std::rc::Rc<browser_preferences::AppliedPreferences>,
    settings_return_session: Option<u64>,
    tabs: Vec<Tab>,
    closed_tabs: std::collections::VecDeque<tab_lifecycle::ClosedTab>,
    pending_tree_left234: Option<tree_left234_policy::Pending>,
    active: usize,
    runtime: Runtime,
    directories: DirectoryRuntime,
    directory_adapter_dirty: bool,
    native_drags: fm_platform_windows::native_drag::Handoffs,
    drop_notice: external_drag::DropNotice,
    directory_marquee: directory_marquee::State,
    recycle_input: host_recycle_page::interaction::State,
    pending_operations: pending_captures::PendingCaptures,
    waiting_file_paste: Option<clipboard_transfer::WaitingPaste>,
    pending_drag_claims: std::collections::HashMap<u64,host_collection::bridge::DropClaim>,
    pending_folder_drop: Option<folder_drop_selection::Pending>,
    operation_target_picker: Option<Task<()>>,
    conflict_card: conflict_card::State,
    operation_dialog: Option<operation_dialog::Decision>,
    bookmark_editor: Option<settings_tab::bookmarks::Edit>,
    bookmark_editor_return_focus: Option<FocusHandle>,
    naming: Option<FileRequest>,
    restore_list_focus: bool,
    name_input: Entity<input::Input>,
    filter_input: Entity<input::Input>,
    depth_input: Entity<input::Input>,
    theme: Entity<ThemeSnapshot>,
    operations: Entity<OperationHub>,
    seen_revision: u64,
    query_input: Entity<input::Input>,
    path_input: Entity<input::Input>,
    focus: FocusHandle,
    target: PathBuf,
    root: PathBuf,
    menu: bool,
    display: Option<DisplayId>,
    native_observer: Option<fm_platform_windows::window_observer::Observer>,
    native_handle: isize,
    last_scale: Option<f32>,
    accessibility: Option<semantic::NativeBridge>,
    accessibility_frame: Option<semantic::Frame>,
    focus_visibility: semantic::FocusVisibility,
    directory_paint_timing: std::rc::Rc<std::cell::Cell<Option<Ticket>>>,
    directory_projection_timing: std::rc::Rc<std::cell::Cell<Option<(Ticket,u64,bool,bool,bool)>>>,
    directory_progress_paint: std::rc::Rc<std::cell::Cell<(Option<Ticket>,u8)>>,
    accessibility_pending: Vec<fm_platform_windows::accessibility::Request>,
    accessibility_scheduled: bool,
    accessibility_epoch: u64,
    accessibility_dispatch: bool,
    accessibility_ids: std::cell::RefCell<std::collections::HashMap<(u64, RowId), u64>>,
    accessibility_focus: std::cell::RefCell<std::collections::BTreeMap<u64, FocusHandle>>,
    scroll_drag: Option<ScrollDrag>,
    external_session: external_tools::Session,
    preview_selection: Entity<preview_window::Selection>,
    requested_preview: Option<WindowHandle<preview_window::PreviewWindow>>,
    quick_preview: std::rc::Rc<std::cell::RefCell<Option<WindowHandle<preview_window::PreviewWindow>>>>,
    selected_file: workspace_host::selected_file::Shared,
    item_interaction: item_interaction::State,
    workspace_policy: workspace_policy::State,
}
#[derive(Clone, Copy)]
pub(crate) enum ListScrollSource {
    Body { session:u64, ticket:u64, view:EntityId },
    Directory { owner: scroll_drag::DirectoryOwner, revision: u64 },
    Recycle { session: u64, ticket: fm_recycle_bin::RecycleTicket },
}
#[derive(Clone, Copy)]
struct ScrollDrag {
    source: ListScrollSource,
    bounds: Bounds<Pixels>,
    grab_fraction: f32,
}
impl Browser {
    // Every tab closes its independent backend panel when its owning window drops.
    fn new(
        path: PathBuf,
        root: PathBuf,
        target: PathBuf,
        theme: Entity<ThemeSnapshot>,
        operations: Entity<OperationHub>,
        display: Option<DisplayId>,
        primary: bool,
        workspace: Option<workspace_host::Binding>,
        directories: Option<DirectoryRuntime>,
        initial_file: Option<LocatedFile>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_picker(
            path,
            root,
            target,
            theme,
            operations,
            display,
            primary,
            workspace,
            directories,
            initial_file,
            None,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_with_picker(
        path: PathBuf,
        root: PathBuf,
        target: PathBuf,
        theme: Entity<ThemeSnapshot>,
        operations: Entity<OperationHub>,
        display: Option<DisplayId>,
        primary: bool,
        workspace: Option<workspace_host::Binding>,
        directories: Option<DirectoryRuntime>,
        initial_file: Option<LocatedFile>,
        picker_init: Option<file_dialog::PickerInit>,
        cx: &mut Context<Self>,
    ) -> Self {
        let preferences = settings::entity(cx);
        let history_owner = cx.entity_id().as_u64();
        cx.on_release(move |s, cx| {
            debug_console::unregister_window_snapshot(history_owner);
            s.file_context_icons.clear(cx);
            for tab in &mut s.tabs { workspace_host::release_inspector(tab,cx); }
            s.cancel_settings_delete(cx);
            s.operations.update(cx, |hub, _| hub.runtime.set_history_checks_visible(history_owner, false));
        }).detach();
        let inspector_pdf_page = cx.new(|cx| {
            let mut input = input::Input::pdf("1", theme.clone(), cx);
            input.set_pdf_page_alignment();
            input
        });
        cx.subscribe(&inspector_pdf_page, |s, _, _: &input::Submitted, cx| {
            workspace_host::submit_inspector_pdf(s, cx);
        }).detach();
        cx.observe(&inspector_pdf_page, |_, _, cx| cx.notify()).detach();
        let settings_query = cx.new(|cx| input::Input::new("搜索设置 · Ctrl+F", theme.clone(), cx));
        cx.observe(&settings_query, |_, _, cx| cx.notify()).detach();
        let pin_name = cx.new(|cx| input::Input::new("固定目录名称", theme.clone(), cx));
        cx.subscribe(&pin_name, |s, _, _: &input::Submitted, cx| {
            s.submit_pin_name(cx)
        })
        .detach();
        cx.observe(&pin_name, |_, _, cx| cx.notify()).detach();
        let pref_font = cx.new(|cx| input::Input::new("字体名称", theme.clone(), cx));
        let pref_name_size = cx.new(|cx| input::Input::new("名称字号 10–24", theme.clone(), cx));
        let pref_details_size = cx.new(|cx| input::Input::new("详情字号 10–20", theme.clone(), cx));
        let pref_depth = cx.new(|cx| input::Input::new("递归层数 1–65535", theme.clone(), cx));
        let pref_hotkey = cx.new(|cx| {
            let mut input=input::Input::new("Ctrl+Alt+Shift+F10",theme.clone(),cx);
            input.buffer.text=preferences.read(cx).prefs.search.global_hotkey.clone();input
        });
        cx.subscribe(&pref_hotkey,|s,_,_: &input::Submitted,cx|s.apply_global_hotkey(cx)).detach();
        cx.observe(&pref_hotkey,|_,_,cx|cx.notify()).detach();
        for input in [&pref_font, &pref_name_size, &pref_details_size] {
            cx.subscribe(input, |s, _, _: &input::Submitted, cx| {
                s.apply_font_settings(cx)
            })
            .detach();
            cx.observe(input, |_, _, cx| cx.notify()).detach();
        }
        cx.subscribe(&pref_depth, |s, _, _: &input::Submitted, cx| {
            s.apply_recursive_depth_settings(cx)
        })
        .detach();
        cx.observe(&pref_depth, |_, _, cx| cx.notify()).detach();
        cx.observe(&preferences, |s, entity, cx| {
            let state = entity.read(cx);
            let revision = state.revision;
            // The view policy below reads defaults, never restored tabs or cursors.
            if state.workspace_only_update_since(s.settings_revision) {
                s.settings_revision = revision;
                cx.notify();
                return;
            }
            if state.sidebar_only_update_since(s.settings_revision) {
                let folders = &state.prefs.sidebar.cloud_folders;
                let cloud_changed = s.applied_preferences.cloud_folders != *folders;
                if cloud_changed {
                    std::rc::Rc::make_mut(&mut s.applied_preferences).cloud_folders.clone_from(folders);
                }
                s.settings_revision = revision;
                if cloud_changed { s.sync_cloud_locations(cx); }
                cx.notify();
                return;
            }
            if s.settings_revision != revision {
                s.settings_revision = revision;
                let prefs = browser_preferences::AppliedPreferences::read(&entity.read(cx).prefs);
                let search = entity.read(cx).prefs.search.clone();
                let previous = std::mem::replace(&mut s.applied_preferences, prefs.clone());
                if previous.search.global_hotkey != prefs.search.global_hotkey {s.sync_hotkey_setting(cx);}
                if previous.use_system_file_icons != prefs.use_system_file_icons {
                    ui_icons::system::configure(prefs.use_system_file_icons, cx);
                }
                if previous.language != prefs.language {
                    s.close_file_context(cx);
                    s.close_chrome_menu();
                    s.close_view_menu(cx);
                    s.close_active_settings_picker(cx);
                    s.close_font_picker(cx);
                }
                if previous.cloud_folders != prefs.cloud_folders { s.sync_cloud_locations(cx); }
                let sort_changed = previous.sort.default.key != prefs.sort.default.key;
                let order_changed = previous.sort.default.descending != prefs.sort.default.descending;
                let grouping_changed = previous.sort.default.grouping != prefs.sort.default.grouping;
                let depth_changed = previous.recursive_depth != prefs.recursive_depth;
                let sort_scope_changed = previous.sort.scope != prefs.sort.scope;
                // A pending root has not been admitted yet. Cancel its own transaction
                // before a global Options broadcast can replace its query identity.
                s.cancel_tab_admissions_for_preferences(sort_changed,order_changed,grouping_changed,
                    depth_changed,previous.show_hidden != prefs.show_hidden,cx);
                // A changed default applies to new folder contexts. Existing
                // accepted queries and unsubmitted per-query scopes stay owned
                // by their tab instead of being rewritten by preferences.
                for t in &mut s.tabs {
                    if t.kind == TabKind::Directory {
                        let choice=prefs.sort.folder_sort(&t.session.directory);
                        let plain=t.options.search.is_none() && t.options.query.is_none();
                        let sync_scope=plain && t.pending_tab_admission.is_none()
                            && (sort_scope_changed || choice != previous.sort.folder_sort(&t.session.directory));
                        let changes=(sort_changed||sync_scope,order_changed||sync_scope,grouping_changed||sync_scope);
                        let submit_sort=sort_viewport_intent::preferences_need_sort(&t.options,choice.key,choice.descending,choice.grouping,changes);
                        if submit_sort {t.capture_sort_viewport();}
                        if changes.0 {t.options.sort=choice.key;}
                        if changes.1 {t.options.descending=choice.descending;}
                        if changes.2 {t.options.grouping=choice.grouping;}
                        if depth_changed {
                            t.depth = prefs.recursive_depth;
                        }
                        if submit_sort
                            && t.directory_ticket.is_some()
                        {
                            #[cfg(feature="experimental-compact-index")]
                            if compact_owner::is_present(cx){
                                if let Err(error)=t.submit_experimental_options(cx){t.preview=error.into();}
                                continue;
                            }
                            let ticket = t.directory_ticket.unwrap();
                            let (query,_)=t.session.begin(Lane::Query);
                            if let Some(intent)=&mut t.sort_viewport {intent.bind_query(t.query_generation,query.generation);record(serde_json::json!({"event":"sort_viewport_bind","ticket":intent.ticket,"old_query":t.query_generation,"submitted_query":query.generation,"intent_query":intent.query,"awaiting":intent.awaiting_query}));}
                            t.query_generation=query.generation;
                            t.source_intent.cancel();t.source_intent=Cancel::default();
                            let _ = t.send_directory_command(&s.directories.client, DirectoryCommand::Options {
                                ticket,
                                query_generation: t.query_generation,
                                options: t.options.clone(),
                            }, cx);
                        }
                    }
                }
                if previous.show_hidden != prefs.show_hidden {
                    s.sync_hidden_file_visibility(prefs.show_hidden,cx);
                }
                let app_order_update = (previous.app_order != prefs.app_order)
                    .then(|| prefs.app_order.clone());
                s.search_panel.update(cx, |panel, cx| {
                    let _ = panel.preferences(&search, cx);
                    if let Some(effective) = app_order_update {
                        panel.refresh_registered_app_order(effective, cx);
                    }
                });
                s.update_search_page_preferences(&search, cx);
                if search_usage::reproject_after_preferences(&previous.search, &prefs.search) {
                    s.sync_search_ranking(&search, previous.search.sort != prefs.search.sort || previous.search.descending != prefs.search.descending, cx);
                }
                if previous.font != prefs.font
                    || previous.name_size != prefs.name_size
                    || previous.details_size != prefs.details_size
                {
                    s.sync_font_settings(cx);
                }
                if depth_changed {
                    s.sync_depth_settings(cx);
                }
            }
            cx.notify();
        })
        .detach();
        let name_input = cx.new(|cx| input::Input::new("输入名称 · Enter 确认", theme.clone(), cx));
        cx.subscribe(&name_input, |s, _, _: &input::Submitted, cx| {
            s.submit_name(cx)
        })
        .detach();
        {
            let mut seen = (String::new(), 0usize..0usize, false);
            cx.observe(&name_input, move |_, input, cx| {
                let i = input.read(cx);
                let next = (i.buffer.text.clone(), i.buffer.selection.clone(), i.validation_error.is_some());
                if next != seen {
                    seen = next;
                    cx.notify();
                }
            })
            .detach();
        }
        cx.subscribe(&name_input, |s, _, _: &input::Cancelled, cx| {
            s.cancel_inline_rename("escape", true, cx);
        }).detach();
        cx.subscribe(&name_input, |s, _, _: &input::Blurred, cx| {
            s.cancel_inline_rename("blur", false, cx);
        }).detach();
        let q = cx.new(|cx| input::Input::new("当前文件夹名称搜索 · Enter", theme.clone(), cx));
        let search_panel = cx.new(|cx| search_ui::SearchPanel::new(q.clone(), theme.clone(), cx));
        // Establish the independent surface before startup/session restores or query callbacks.
        if !primary { search_panel.update(cx, |panel, cx| panel.configure_independent(cx)); }
        let initial_search = preferences.read(cx).prefs.search.clone();
        search_panel.update(cx, |panel, cx| {
            let _ = panel.preferences(&initial_search, cx);
            panel.configure_filter_commands(search_ui::FilterCommands {
                apply: ui_catalog::CommandId::SearchApply,
                clear_current: ui_catalog::CommandId::SearchClearCurrent,
                clear_all: ui_catalog::CommandId::SearchClearAll,
            }, cx);
        });
        // An unsubmitted edit must immediately redraw Quick's More capability.
        cx.observe(&search_panel, |_, _, cx| cx.notify()).detach();
        cx.subscribe(
            &search_panel,
            |s, _, event: &search_ui::SearchEvent, cx| match event {
                search_ui::SearchEvent::Submit(saved) | search_ui::SearchEvent::Preview(saved) => {
                    let remember = matches!(event, search_ui::SearchEvent::Submit(_));
                    if !s.is_primary {
                        if !s.quick_presentation.interactive() { return; }
                        s.submit_quick_content(saved, cx);
                        if s.quick_folder.content.mode==fm_settings::search_preferences::GlobalSearchMode::Text {
                            if remember { s.remember_search(saved, true, cx); }
                            s.search_panel.update(cx, |panel,_| panel.retire_app_query());
                            s.cancel_search_only(cx);cx.notify();return;
                        }
                        let p = &s.preferences.read(cx).prefs;
                        let include = p.search.include_executables;
                        let effective = crate::search_order_bridge::read_effective(p);
                        s.search_panel.update(cx, |panel,cx| panel.accept_app_query(saved, include, effective, cx));
                    }
                    if s.is_primary && !remember {
                        let tab = &s.tabs[s.active];
                        let panel = s.search_panel.read(cx);
                        if tab.kind != TabKind::Directory || tab.sleeping || tab.unavailable
                            || s.session_closing.is_some() || s.advanced_search
                            || panel.folder_preview_session() != Some(tab.session.id)
                            || std::path::Path::new(&saved.directory) != tab.session.directory
                            || panel.snapshot(cx) != *saved {
                            return;
                        }
                        if saved.query.text.trim().is_empty() && !saved.query.has_conditions()
                            && saved.category_id == "All" {
                            if tab.options.query.is_some() { s.clear_search(cx); }
                            return;
                        }
                    }
                    if s.is_primary && s.listing_filter_active(cx) {
                        s.request_instant_main_filter(saved.clone(),cx);
                    } else {
                        let started = (!s.is_primary).then(std::time::Instant::now);
                        s.submit_search_request(saved.clone(), remember, cx);
                        if let Some(started) = started {
                            s.quick_folder.content.start_names_trace(s.tabs[s.active].query_generation, started);
                        }
                    }
                }
                search_ui::SearchEvent::Sort(saved) => s.submit_search_sort(s.active, saved.clone(), cx),
                search_ui::SearchEvent::Cancel => {
                    if !s.is_primary {
                        s.quick_folder.content.edit();
                        s.search_panel.update(cx, |panel,_| panel.retire_app_query());
                    }
                    s.cancel_search_only(cx);
                }
                search_ui::SearchEvent::Edited => {
                    if !s.is_primary {
                        workspace_host::set_launcher_inspector(s, false, cx);
                        s.quick_folder.content.edit();
                        s.quick_folder.cancel_path();
                    }
                    if s.is_primary && s.search_panel.read(cx).is_folder_filter() {
                        if s.listing_filter_active(cx) { s.invalidate_instant_main_filter(cx); }
                    } else {s.stop_search_for_edit("draft_changed",cx);}
                }
                search_ui::SearchEvent::ClearHistory => s.clear_query_history(cx),
            },
        )
        .detach();
        let history_panel = cx.new(|cx| operation_history::HistoryPanel::new(theme.clone(), cx));
        cx.subscribe(
            &history_panel,
            |s, _, action: &operation_history::HistoryAction, cx| {
                s.history_action(action.clone(), cx)
            },
        )
        .detach();
        let p = cx.new(|cx| {
            let mut value = input::Input::new("地址栏", theme.clone(), cx);
            value.chrome = false;
            value.role = input::InputRole::ChromeField;
            value
        });
        let f = cx.new(|cx| input::Input::new("已读取树筛选 · Enter", theme.clone(), cx));
        cx.subscribe(&f, |s, _, _: &input::Submitted, cx| {
            s.tabs[s.active].options.filter = s.filter_input.read(cx).buffer.text.clone();
            s.apply_options(cx);
        })
        .detach();
        {
            let mut seen = String::new();
            cx.observe(&f, move |_, input, cx| {
                let text = &input.read(cx).buffer.text;
                if *text != seen {
                    seen.clone_from(text);
                    cx.notify();
                }
            })
            .detach();
        }
        let depth = cx.new(|cx| input::Input::new("层数 1–65535", theme.clone(), cx));
        depth.update(cx, |p, _| {
            p.buffer.text = "1".into();
            p.buffer.selection = 1..1;
        });
        cx.subscribe(&depth, |s, _, _: &input::Submitted, cx| s.expand_depth(cx))
            .detach();
        {
            let mut seen = String::from("1");
            cx.observe(&depth, move |_, input, cx| {
                let text = &input.read(cx).buffer.text;
                if *text != seen {
                    seen.clone_from(text);
                    cx.notify();
                }
            })
            .detach();
        }
        cx.subscribe(&q, |s, _, _: &input::Submitted, cx| {
            if !s.is_primary && s.quick_open_typed_path(cx) {
                return;
            }
            if !s.is_primary
                && s.tabs[s.active]
                    .view
                    .as_ref()
                    .is_some_and(|v| v.selected > 0)
            {
                s.system_command(SystemCommand::Open, CommandOrigin::Keyboard, None, cx);
            } else {
                s.submit_search_panel(cx)
            }
        })
        .detach();
        cx.subscribe(&p, |s, _, _: &input::Submitted, cx| {
            let path = s.path_input.read(cx).buffer.text.clone();
            s.submit_address_path(path, cx);
        })
        .detach();
        cx.observe(&theme, |s, theme, cx| {
            let skin = theme.read(cx).clone();
            // Session-memory persistence also republishes the theme. Geometry
            // belongs to prepare_view_geometry, which uses the calibrated Main
            // Details metrics and updates only when the layout actually changes.
            // Recomputing with raw theme row heights here transiently moved the
            // viewport and cancelled a newly opened inline rename before paint.
            s.last_row_height = skin.row_height;
            if s.is_primary && let Some(service) = &s.transfer_ui.service {
                service.set_web_drop_theme(&skin);
            }
            record(serde_json::json!({"event":"window_theme","hwnd":s.native_handle,"snapshot":theme.read(cx)}));cx.notify();
        }).detach();
        {
            let mut seen_q = (String::new(), 0usize..0usize);
            cx.observe(&q, move |_, input, cx| {
                let i = input.read(cx);
                let next = (i.buffer.text.clone(), i.buffer.selection.clone());
                if next != seen_q {
                    seen_q = next;
                    cx.notify();
                }
            })
            .detach();
        }
        {
            let mut seen_p = (String::new(), 0usize..0usize);
            cx.observe(&p, move |_, input, cx| {
                let i = input.read(cx);
                let next = (i.buffer.text.clone(), i.buffer.selection.clone());
                if next != seen_p {
                    seen_p = next;
                    cx.notify();
                }
            })
            .detach();
        }
        cx.observe_global::<app_lifecycle::DrivesChanged>(|s, cx| s.refresh_initialized_drives(cx)).detach();
        cx.observe(&operations, |s, hub, cx| {
            s.poll_operation_focus(cx);
            s.poll_folder_drop_selection(cx);
            // A history popup opened before manual release holds a copy of
            // the previous error. Retire only that copy, not a newer notice.
            if s.show_history && let Some((_, original)) = &hub.read(cx).delete_feedback.recycle_status
                && hub.read(cx).message == fm_settings::localization::tr("lock.recycle.released")
            {
                let original = original.clone();
                s.history_panel.update(cx, |panel, cx| panel.clear_matching_feedback(&original, cx));
            }
            let rev = hub.read(cx).revision;
            if rev != s.seen_revision {
                let installations = if rev == s.seen_revision.wrapping_add(1) && !hub.read(cx).resync_required {
                    hub.read(cx).completed_installs.as_ref()
                        .filter(|(revision, _)| *revision == rev)
                        .map(|(_, roots)| roots.clone())
                } else { None };
                let changes: Vec<fm_application::LocationChange> = hub
                    .read(cx)
                    .locations
                    .iter()
                    .filter(|(r, _)| *r > s.seen_revision)
                    .flat_map(|(_, c)| c.clone())
                    .collect();
                s.seen_revision = rev;
                let paths = changes
                    .iter()
                    .flat_map(|c: &fm_application::LocationChange| {
                        std::iter::once(c.source.path.clone())
                            .chain(c.destination.iter().map(|f| f.path.clone()))
                    })
                    .collect();
                let mut paths: Vec<PathBuf> = paths;
                paths.extend(hub.read(cx).changed_paths.clone());
                s.space_changes(&paths, cx);
                view_thumbnail_source::invalidate_changed_paths(&paths, cx);
                if hub.read(cx).resync_required {
                    let _ = s.directories.client.invalidate();
                } else {
                    let _ = s.directories.client.changed(paths);
                }
                if s.directories.client.locations(changes.clone()).is_err() {
                    let _ = s.directories.client.invalidate();
                }
                if let Some(installations) = &installations {
                    s.rebind_roots_matching(changes, None, Some(installations), cx);
                } else if !changes.is_empty() || hub.read(cx).resync_required
                    || !s.clipboard_selection_owns_create(hub.read(cx))
                {
                    s.rebind_roots(changes, cx);
                }
            }
            s.apply_system_navigations(cx);
            cx.notify();
        })
        .detach();
        let directories = directories.unwrap_or_else(|| DirectoryRuntime::new().expect("private directory catalog"));
        let mut directory_events = directories.event_listener();
        cx.spawn(async move |s, cx| {
            loop {
                let interval = {
                    let idle = s
                        .update(cx, |s, cx| {
                            #[cfg(feature = "experimental-compact-index")]
                            if pane_dispatch::is_interactive(cx) {
                                return false;
                            }
                            !s.native_drags.dragging()
                                && s.pending_operations.is_empty()
                                && s.tabs.iter().all(|t| {
                                    t.anchor_retry.is_none()
                                        && t.pending_pages.is_empty()
                                        && t.click_intent.is_none()
                                        && t.sibling_restore.is_none()
                                })
                        })
                        .unwrap_or(false);
                    Duration::from_millis(if idle { 250 } else { 25 })
                };
                let probe = fm_contracts::directory_timing::enabled()
                    .then(std::time::Instant::now);
                let mut wake_sample = None;
                let maintenance = async {
                    let wake_probe = timer_wake_probe::begin(interval);
                    let (_, sample) = timer_wake_probe::observe(Timer::after(interval), wake_probe).await;
                    wake_sample = sample;
                };
                let wake = operation_wake::wait(&mut directory_events, maintenance).await;
                if wake == operation_wake::Wake::Closed {
                    break;
                }
                // Compact pane Views/Pages/private ACKs otherwise wait for the
                // 100 ms application lifecycle tick. Deliver on this existing UI
                // wake, outside a Browser borrow because delivery updates owners.
                #[cfg(feature="experimental-compact-index")]
                if cx.update(|cx|pane_dispatch::poll_interactive(cx)).is_err() {break;}
                if s.update(cx, |s, cx| {
                    let closure_us = wake_sample.as_ref().map(|sample| sample.elapsed_us());
                    if let (operation_wake::Wake::Maintenance, Some(start), Some(tab)) = (wake, probe, s.tabs.get(s.active)) {
                        let elapsed = start.elapsed();
                        if timer_wake_probe::late_drain(interval, elapsed) {
                            fm_contracts::directory_timing::emit("ui_drain_timer_late",
                                &tab.session.directory, serde_json::json!({
                                    "ticket": tab.directory_ticket, "requested_ms": interval.as_secs_f64() * 1000.,
                                    "elapsed_ms": elapsed.as_secs_f64() * 1000.,
                                    "overrun_ms": elapsed.saturating_sub(interval).as_secs_f64() * 1000.,
                                    "clock": "monotonic_wall", "cause": "unclassified"}));
                        }
                    }
                    let identity = wake_sample.as_ref().and_then(|_| s.tabs.get(s.active))
                        .map(|tab| (tab.session.id, tab.directory_ticket.map(|t| t.generation)));
                    let drain_enter_us = wake_sample.as_ref().map(|sample| sample.elapsed_us());
                    s.drain(cx);
                    if let (Some(sample), Some(closure), Some(enter), Some((session, generation))) =
                        (wake_sample, closure_us, drain_enter_us, identity) {
                        timer_wake_probe::record(sample, s.native_handle, session, generation,
                            closure, enter);
                    }
                }).is_err() {
                    break;
                }
            }
        })
        .detach();
        host_recycle_page::track_browser(cx);
        let mut initial_quick_folder=host_search::QuickFolderState::default();
        initial_quick_folder.content.mode = preferences.read(cx).prefs.search.global_mode;
        let seen_revision = operations.read(cx).revision;
        let command_palette = command_palette::PaletteState::new(theme.clone(), cx);
        let nas_index_path = cx.new(|cx| input::Input::new(r"\\NAS\Share", theme.clone(), cx));
        let mut s = Self {
            window_title: Default::default(),
            workspace,
            workspace_transfer: None,
            search_panel,
            advanced_search: false,
            tree_tools: false,
            view_menu: Default::default(),
            approved_chrome: Default::default(),
            file_context: Default::default(),
            file_context_warm: Default::default(),
            file_context_layout: Default::default(),
            file_context_icons: Default::default(),
            recent_actions_hover: None,
            directory_feedback: Default::default(),
            tags: Default::default(),
            profile_compat: Default::default(),
            preview_sidebar: false,
            sidebar_state: Default::default(),
            preview_resize: None,
            preview_body_height: Default::default(),
            inspector_pdf_page,
            preview_mode_focus: [cx.focus_handle(), cx.focus_handle()],
            history_panel,
            show_history: false,
            operation_notice: Default::default(),
            restore_history_focus: false,
            seen_history_revision: 0,
            pending_tab_transfer: None,
            batch_rename: None,
            index_management: index_management::State::new(),
            transfer_ui: transfer_ui::State::new(&theme, cx),
            is_primary: primary,
            session_io: None,
            session_leases: vec![],
            tab_checkpoint: None,
            session_closing: None,
            session_close_ready: false,
            session_close_failed: false,
            session_close_hidden: false,
            pending_tab_close: None,
            failed_tab_close: None,
            session_window: None,
            #[cfg(all(windows, feature = "experimental-native-filename-index"))]
            search_activation: None,
            #[cfg(all(windows, feature = "experimental-native-filename-index"))]
            search_window_active: true,
            quick_presentation: Default::default(),
            quick_folder: initial_quick_folder,
            quick_transition: None,
            quick_blur: None,
            quick_native_configured: false,
            last_quick_trace: None,
            pin_name,
            settings_query,
            pin_edit: None,
            selected_pin: None,
            top_tab_rename: None,
            functionality: Default::default(),
            collection: host_collection::State::new(cx.focus_handle()),
            git: None,
            lock_owners: None,
            properties: None,
            properties_focus_return: false,
            properties_requests: Default::default(),
            command_palette,
            nas_index_path,
            picker_session: picker_init.map(|init| file_dialog::PickerSession::new(init, theme.clone(), cx)),
            pending_rebind_retry: None,
            blank_projection_recovery: None,
            pending_pin_bindings: Default::default(),
            preferences: preferences.clone(),
            font_picker: Default::default(),
            pref_font,
            pref_name_size,
            pref_details_size,
            pref_depth,
            pref_hotkey,
            settings_revision: preferences.read(cx).revision,
            last_row_height: theme.read(cx).row_height,
            applied_preferences: browser_preferences::AppliedPreferences::read(&preferences.read(cx).prefs),
            settings_return_session: None,
            tabs: vec![],
            closed_tabs: Default::default(),
            pending_tree_left234: None,
            active: 0,
            runtime: Runtime::new(),
            directories,
            directory_adapter_dirty: false,
            native_drags: Default::default(),
            drop_notice: Default::default(),
            directory_marquee: Default::default(),
            recycle_input: Default::default(),
            pending_operations: Default::default(),
            waiting_file_paste: None,
            pending_drag_claims: Default::default(),
            pending_folder_drop: None,
            operation_target_picker: None,
            conflict_card: Default::default(),
            operation_dialog: None,
            bookmark_editor: None,
            bookmark_editor_return_focus: None,
            naming: None,
            restore_list_focus: false,
            name_input,
            filter_input: f,
            depth_input: depth,
            theme,
            operations,
            seen_revision,
            query_input: q,
            path_input: p,
            focus: cx.focus_handle(),
            target,
            root,
            menu: false,
            display,
            native_observer: None,
            native_handle: 0,
            last_scale: None,
            accessibility: None,
            accessibility_frame: None,
            focus_visibility: Default::default(),
            directory_paint_timing: Default::default(),
            directory_projection_timing: Default::default(),
            directory_progress_paint: Default::default(),
            accessibility_pending: vec![],
            accessibility_scheduled: false,
            accessibility_epoch: 1,
            accessibility_dispatch: false,
            accessibility_ids: Default::default(),
            accessibility_focus: Default::default(),
            scroll_drag: None,
            preview_selection: cx.new(|_| preview_window::Selection::default()),
            requested_preview: None,
            external_session: Default::default(),
            quick_preview: Default::default(),
            selected_file: Default::default(),
            item_interaction: Default::default(),
            workspace_policy: Default::default(),
        };
        s.sync_font_settings(cx);
        s.sync_depth_settings(cx);
        if s.picker_session.is_some() {
            if let Err(error) = s.add_tab(path, cx) {
                s.ensure_recovery_home(cx).expect("initial Home allocation");
                s.operation_error(error, cx);
            }
        } else if primary && path.as_os_str().is_empty()
            && s.workspace.as_ref().is_some_and(|b| b.ordinary_chrome || b.embedded.is_some())
        {
            // A new tool pane or transfer seed does not need a directory actor.
            s.ensure_recovery_home(cx).expect("initial Home allocation");
        } else if primary {
            s.initialize_policy_startup(path, initial_file, cx);
        } else {
            // Quick owns one global query host, not the browser's saved directory tabs.
            // Shared query history remains available through SearchPreferences.
            if let Err(error)=s.add_tab(path,cx){s.ensure_recovery_home(cx).expect("initial Home allocation");s.operation_error(error,cx);}
        }
        s.update_path(cx);
        if !primary {
            // Establish idle/global state before this window is presented.
            // Empty input does not enumerate the index; filters alone remain searchable.
            let saved = s.search_panel.read(cx).snapshot(cx);
            s.submit_structured_search(saved, cx);
        }
        s.refresh_cloud_locations(cx);
        s.bind_transfer_inputs(cx);
        debug_console::register_browser(cx.weak_entity(), cx);
        s
    }
    fn add_tab(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Result<usize,String> {
        self.add_tab_content(path, TabKind::Directory, cx)
    }
    fn add_tab_content(&mut self, path: PathBuf, kind: TabKind, cx: &mut Context<Self>) -> Result<usize,String> {
        self.add_tab_saved(path, kind, None, cx)
    }
    fn add_tab_saved(&mut self,path:PathBuf,kind:TabKind,saved:Option<&fm_settings::SavedTab>,cx:&mut Context<Self>)->Result<usize,String>{
        self.add_tab_saved_expected(path,kind,saved,None,cx)
    }
    fn add_tab_saved_expected(&mut self,path:PathBuf,kind:TabKind,saved:Option<&fm_settings::SavedTab>,expected:Option<FileId>,cx:&mut Context<Self>)->Result<usize,String>{
        self.preflight_tab_record(&path,kind,saved,cx)?;
        self.tabs.try_reserve(1).map_err(|_|"Not enough memory for another tab")?;
        let inserted=self.insert_tab_saved_record(path,kind,saved,true,cx);
        // Validate the actual normalized record before Search binding or actor Open.
        if !matches!(kind,TabKind::Directory|TabKind::Search){return Ok(inserted);}
        let check=self.preflight_tab_snapshot(self.admission_records(),cx);
        if let Err(error)=check {let tab=self.tabs.pop().expect("new local record");tab.task.cancel();return Err(error);}
        // Bind captured identity before any native Open or experimental prepare.
        if let Some(expected)=expected { self.tabs[inserted].navigation_expected=Some(expected); }
        self.start_inserted_tab_io(inserted,saved,cx);
        Ok(inserted)
    }
    // Caller preflights and reserves before insertion; restore defers actor IO.
    fn insert_tab_saved_record(
        &mut self,path:PathBuf,kind:TabKind,saved:Option<&fm_settings::SavedTab>,defer_io:bool,
        cx: &mut Context<Self>,
    ) -> usize {
        let inserted=self.tabs.len();
        self.tabs.push(Tab {
            alphabet: Default::default(),
            #[cfg(feature="experimental-compact-index")]
            experimental: None,
            pending_directory_startup: None,
            pending_tab_admission: None,
            top_pinned: saved.is_some_and(|tab| tab.pinned),
            custom_title: saved.and_then(|tab| tab.custom_title.clone()),
            last_top_activity: Instant::now(),
            panes: Default::default(),
            home_pane_return_session: None,
            workspace_settings: None,
            legacy_settings_presentation: None,
            recycle_cursor: None,
            recycle_anchor: None,
            search_draft: None,
            search_page: None,
            space_page: None,
            kind,
            recursive: Some(self.is_primary && kind==TabKind::Directory && self.preferences.read(cx).prefs.view.default_recursive),
            initial_recursive_depth: (self.is_primary && kind==TabKind::Directory && self.preferences.read(cx).prefs.view.default_recursive)
                .then_some(self.preferences.read(cx).prefs.recursive_depth.max(1)),
            tree_disclosure: Default::default(),
            click_intent: None,
            source_intent: Cancel::default(),
            provisional_epoch: None,
            sibling_reveal: None,
            sibling_restore: None,
            sibling_restore_ack: None,
            sibling_restore_wait_view: false,
            pending_file_reveal: None,
            sleeping: false,
            view_reference: None,
            memory_pending: None,
            scroll_restore: None,
            viewport_control: None,
            sort_viewport: None,
            restored_viewport: None,
            memory_seen: None,
            cancelled_filter_memory: None,
            cancelled_filter_restoring: false,
            cancelled_filter_live: false,
            initial_navigation: None,
            memory_selection_queued: None,
            memory_loaded: true,
            memory_notice: String::new(),
            index_notice: String::new(),
            memory_retry: Instant::now(),
            defer_restored_media: false,
            session: Session::new(next(), path.clone()),
            preview: UiText::default(),
            image: None,
            media: None,
            preview_mode: preview_window::PaneMode::Preview,
            inspector_pdf: Default::default(),
            options: if kind == TabKind::Recycle {
                ViewOptions { sort: SortKey::Modified, descending: true, grouping: fm_contracts::EntryGrouping::Mixed,
                    ..ViewOptions::default() }
            } else {
                folder_view_memory::options(&self.preferences.read(cx).prefs,
                    (kind==TabKind::Directory && self.is_primary).then_some(path.as_path()))
            },
            hidden_visibility: hidden_visibility::Transition::default(),
            query_generation: 0,
            search_scope: if kind == TabKind::Directory { self.default_folder_search_scope(cx) } else { match search_ui::quick_scope::scope(!self.is_primary, self.preferences.read(cx).prefs.search_scope) {
                fm_settings::SearchScope::Directory => SearchScope::Directory,
                fm_settings::SearchScope::Subtree => SearchScope::Subtree,
                fm_settings::SearchScope::Global => SearchScope::Global,
            } },
            root_file: None,
            navigation_expected: None,
            navigation_frame: None,
            pending_navigation: None,
            relocating: false,
            unavailable: false,
            view: None,
            cache: Default::default(),
            pending_pages: Default::default(),
            pending_pages_since: None,
            selection_fresh: Default::default(),
            directory_ticket: None,
            scan_progress:Default::default(),
            task: Cancel::default(),
            primary: None,
            top: 0,
            top_row: None,
            anchor_retry: None,
            fractional_offset: 0.,
            geometry: Default::default(),
            depth: self.preferences.read(cx).prefs.recursive_depth,
            total: 0,
            offset: 0,
            anchor: None,
            keep_anchor: false,
            scroll: UniformListScrollHandle::new(),
            horizontal: ScrollHandle::new(),
            horizontal_grab: Default::default(),
            return_viewports: vec![],
            history_viewport: None,
            back: vec![],
            forward: vec![],
        });
        if matches!(kind,TabKind::Directory|TabKind::Search) {
            if let Some(saved) = saved {
                let i = self.tabs.len() - 1;
                self.install_saved(i, saved);
                self.tabs[i].back = saved
                    .back
                    .iter()
                    .cloned()
                    .map(fm_settings::SavedTab::from_point)
                    .collect();
                self.tabs[i].forward = saved
                    .forward
                    .iter()
                    .cloned()
                    .map(fm_settings::SavedTab::from_point)
                    .collect();
            }
            self.normalize_restored_folder_scope(self.tabs.len() - 1, cx);
            if saved.is_none() && self.is_picker() {
                self.tabs[inserted].options.allowed_file_patterns = self.picker_active_file_patterns();
            }
            if defer_io {return inserted;}
            if kind==TabKind::Search {
                if let Some(saved)=saved {
                    if let Err(error)=self.restore_search_page_binding(self.tabs.len()-1,saved,cx) {
                        self.tabs.last_mut().unwrap().session.state=LoadState::Failed(error);
                        self.tabs.last_mut().unwrap().unavailable=true;
                        return inserted;
                    }
                }
            }
            if self.is_primary && !self.tabs.last().unwrap().sleeping
                && (kind!=TabKind::Search || saved.is_some())
                && !saved.is_some_and(|s| s.directory.id.is_none() && !(kind==TabKind::Search && s.scope==fm_settings::SearchScope::Global))
            {
                self.reload(self.tabs.len() - 1, cx);
            }
        }
        inserted
    }
    fn start_inserted_tab_io(&mut self,index:usize,saved:Option<&fm_settings::SavedTab>,cx:&mut Context<Self>){
        let kind=self.tabs[index].kind;
        if kind==TabKind::Search {if let Some(saved)=saved {
            if let Err(error)=self.restore_search_page_binding(index,saved,cx){self.tabs[index].session.state=LoadState::Failed(error);self.tabs[index].unavailable=true;return;}
        }}
        if self.is_primary&&!self.tabs[index].sleeping
            &&(kind!=TabKind::Search||saved.is_some())
            &&!saved.is_some_and(|s|s.directory.id.is_none()&&!(kind==TabKind::Search&&s.scope==fm_settings::SearchScope::Global)) {
            self.reload(index,cx);
        }
    }
    // Workspace owns these three record operations; Search never creates a second registry.
    pub(crate) fn create_search_tab_host(&mut self, record:&fm_settings::SavedTab, cx:&mut Context<Self>)->Result<u64,String> {
        if record.page_kind!=fm_settings::SavedPageKind::Search || record.panes.is_some()
            || record.directory.id.is_some() || record.sleeping || record.view.is_some()
            || !record.back.is_empty() || !record.forward.is_empty() {
            return Err("New search page requires an unstarted captured request".into());
        }
        self.preflight_tab_record(&record.directory.path,TabKind::Search,Some(record),cx)?;
        self.tabs.try_reserve(1).map_err(|_|"Not enough memory for another tab")?;
        // Never pass a budget-only unknown-root reason through install_saved:
        // this is a new editor, not restoration of an unavailable saved page.
        let index=self.insert_tab_saved_record(record.directory.path.clone(),TabKind::Search,None,true,cx);
        self.tabs[index].options=record.options.clone();
        self.tabs[index].options.allowed_file_patterns = self.picker_active_file_patterns();
        self.tabs[index].search_scope=match record.scope {
            fm_settings::SearchScope::Directory=>SearchScope::Directory,
            fm_settings::SearchScope::Subtree=>SearchScope::Subtree,
            fm_settings::SearchScope::Global=>SearchScope::Global,
        };
        self.tabs[index].depth=record.depth;
        self.tabs[index].recursive=record.recursive;
        let check=self.preflight_tab_snapshot(self.admission_records(),cx);
        if let Err(error)=check {let tab=self.tabs.pop().expect("new search record");tab.task.cancel();return Err(error);}
        // SearchBinding is constructed by the caller before activation/submission.
        // No actor Open, restored binding or persistence occurs in this factory.
        Ok(self.tabs[index].session.id)
    }
    pub(crate) fn discard_unstarted_search_tab_host(&mut self, session: u64, cx: &mut Context<Self>) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.kind == TabKind::Search && tab.session.id == session
            && tab.directory_ticket.is_none() && tab.view.is_none()) {
            if index != self.active { self.tabs.remove(index); }
        }
        cx.notify();
    }
    pub(crate) fn activate_page_host(&mut self, session: u64, cx: &mut Context<Self>) -> bool {
        self.activate_page_host_with_focus(session, true, cx)
    }
    fn activate_page_host_with_focus(&mut self, session: u64, focus_page: bool, cx: &mut Context<Self>) -> bool {
        if self.tabs.get(self.active).map(|t|t.session.id)!=Some(session){self.pending_tree_left234=None;}
        let Some(index) = self.tabs.iter().position(|tab| tab.session.id == session) else { return false; };
        if self.tabs[index].pending_tab_admission.is_some(){
            self.operation_error(fm_settings::localization::tr("新标签正在确认，可关闭此暂存标签取消；原页面仍可使用").into(),cx);return false;
        }
        if index != self.active {
            let leaving = self.active;
            let return_group = self.tabs[leaving].kind == TabKind::Home
                && self.tabs[leaving].home_pane_return_session == Some(session)
                && workspace_host::can_move_layout_to_page(self, leaving, index);
            if return_group && workspace_host::move_layout_to_page(self, leaving, index, cx) {
                self.tabs[leaving].home_pane_return_session = None;
            }
            self.stash_search_draft(cx);
            self.before_page_activation(cx);
            self.search_panel.update(cx, |panel, cx| panel.set_active(false, cx));
            self.active = index;
            self.resume_tab(index, cx);
            self.update_path(cx);
            // Retire old navigation transients before the new page installs
            // its active editor and pending focus, not on its first render.
            self.sync_navigation_popups(cx);
            self.after_page_activation_with_focus(focus_page, cx);
            self.accessibility_epoch += 1;
        }
        self.restore_list_focus = focus_page && self.tabs[index].kind.has_address();
        cx.notify();
        true
    }
    fn update_path(&mut self, cx: &mut Context<Self>) {
        self.observe_admission_focus();
        self.cancel_deferred_clicked_open(cx);
        self.sync_directory_presentation();
        self.cancel_settings_delete(cx);
        self.record_policy_activation();
        let tab=&self.tabs[self.active];
        let preserve_filter_editor=tab.kind==TabKind::Directory
            && self.search_panel.read(cx).preserves_folder_editor(tab.session.id,&tab.session.directory);
        if !preserve_filter_editor {self.restore_search_draft(cx);}
        if self.tabs[self.active].kind.has_address() {
            self.reset_address_input(cx);
        }
        if self.tabs[self.active].kind != TabKind::Directory {
            return;
        }
        let query = self.tabs[self.active]
            .search_draft
            .as_ref()
            .map(|s| s.query.text.clone())
            .unwrap_or_else(|| {
                self.tabs[self.active]
                    .options
                    .query
                    .clone()
                    .unwrap_or_default()
            });
        let filter = self.tabs[self.active].options.filter.clone();
        if !preserve_filter_editor {self.query_input.update(cx, |p, cx| {
            p.buffer = TextBuffer {
                text: query,
                ..Default::default()
            };
            p.buffer.selection = p.buffer.text.len()..p.buffer.text.len();
            cx.notify();
        });}
        self.filter_input.update(cx, |p, cx| {
            p.buffer = TextBuffer {
                text: filter,
                ..Default::default()
            };
            p.buffer.selection = p.buffer.text.len()..p.buffer.text.len();
            cx.notify();
        });
        let depth = self.tabs[self.active].depth.to_string();
        self.depth_input.update(cx, |p, cx| {
            p.buffer = TextBuffer {
                text: depth,
                ..Default::default()
            };
            p.buffer.selection = p.buffer.text.len()..p.buffer.text.len();
            cx.notify();
        });
        let file = self.tabs[self.active]
            .primary
            .as_ref()
            .map(|(_, f)| f.clone());
        let count = self.tabs[self.active]
            .view
            .as_ref()
            .map(|v| v.selected)
            .unwrap_or(0);
        let sample = self.tabs[self.active]
            .cache
            .values()
            .filter(|r| r.selected)
            .map(|r| r.entry.file.clone())
            .take(8)
            .collect::<Vec<_>>();
        let information = self.tabs[self.active]
            .cache
            .values()
            .find(|row| row.available && Some(&row.entry.file) == file.as_ref())
            .map(|row| row.entry.clone());
        self.preview_selection.update(cx, |selection, cx| {
            let changed = selection.replace(file, count, sample.into_iter());
            let information_changed = selection.set_information(information.as_ref());
            if changed || information_changed {
                cx.notify();
            }
        });
        self.sync_preview_navigation(cx);
    }
    fn refresh_active(&mut self, cx: &mut Context<Self>) {
        if self.tabs[self.active].kind == TabKind::Directory {
            self.refresh_initialized_drives(cx);
        }
        if self.tabs[self.active].kind==TabKind::Space { self.refresh_space(cx);return; }
        if self.tabs[self.active].kind == TabKind::Search {
            if let Some(body) = self.body_results(cx) {
                body.update(cx, |view,cx| view.refresh_visible(cx));
            } else {
                self.active_search_panel(cx).update(cx, |panel,cx|panel.submit(cx));
            }
            return;
        }
        if self.tabs[self.active].kind == TabKind::Home {
            self.refresh_home(cx);
            return;
        }
        if self.tabs[self.active].kind == TabKind::Recycle {
            self.recycle_command(self.tabs[self.active].session.id,false,cx);return;
        }
        if self.tabs[self.active].root_file.is_some() {
            let dir = self.tabs[self.active].session.directory.display().to_string();
            debug_console::emit(
                debug_console::Category::Action,
                "user.refresh",
                fm_settings::localization::format("手动刷新当前目录：{dir}", &[("dir", dir.to_string())]),
                format!("rows={} cache={}", self.count(), self.tabs[self.active].cache.len()),
                Some(dir),
            );
            let _ = self.directories.client.invalidate();
            self.rebind_roots(Vec::new(), cx);
        } else {
            self.reload(self.active, cx);
        }
    }
    fn reload(&mut self, index: usize, cx: &mut Context<Self>) {
        self.reload_mode(index, true, cx);
    }
    fn reload_mode(&mut self, index: usize, rescan: bool, cx: &mut Context<Self>) {
        self.reload_with_focus(index, rescan, None, cx);
    }
    fn reload_with_focus(&mut self, index: usize, rescan: bool, child: Option<LocatedFile>, cx: &mut Context<Self>) {
        if self.tabs[index].kind == TabKind::Search && self.tabs[index].search_draft.as_ref()
            .is_some_and(|saved| search_ui::quick_scope::idle(true, saved)) {
            return;
        }
        #[cfg(feature="experimental-compact-index")]
        if self.experimental_active(cx) {
            if !self.experimental_adopt_reload(index,cx) {self.experimental_reload(index,cx);}
            return;
        }
        // Quick is only a global query host. Refresh, wake and relocation must not
        // start an ordinary scanner against the launch folder while Quick is idle.
        if !self.is_primary && self.tabs[index].options.query.is_none() {
            return;
        }
        if self.tabs[index].pending_tab_admission.is_some(){
            self.operation_error(fm_settings::localization::tr("新标签正在确认，请等待或关闭后重试").into(),cx);return;
        }
        let _timing=fm_contracts::directory_timing::Span::new("ui_reload_prepare",&self.tabs[index].session.directory);
        self.refresh_tab_search_ranking(index, cx);
        if !matches!(self.tabs[index].kind,TabKind::Directory|TabKind::Search) {return;}
        if self.tabs[index].sleeping {
            return;
        }
        self.flush_memory_anchors(cx);
        if index == self.active { self.suspend_view_thumbnails(cx); }
        self.accessibility_epoch += 1;
        let quick_folder = (!self.is_primary && index==self.active)
            .then(||self.quick_folder.active.clone()).flatten();
        let t = &mut self.tabs[index];
        // A legacy search-navigation record must not reopen a directory-scoped query.
        if !self.is_primary && t.search_scope != SearchScope::Global {
            t.search_scope = SearchScope::Global;
            t.directory_ticket = None;
        }
        // The local query actor derives this flag from the submitted scope. Keep
        // the tab's capture/restore options identical, including after clearing.
        t.options.query_subtree = t.options.query.is_some() && t.search_scope == SearchScope::Subtree;
        let was_open = t.directory_ticket.is_some() && t.pending_directory_startup.is_none();
        t.pending_directory_startup=None;
        let (ticket, _session_cancel) = t.session.begin(Lane::Directory);
        interaction_timing::navigation(ticket);
        t.revoke_memory_restore(true,"directory-ticket-replaced");
        if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("ui_open_requested",&t.session.directory,serde_json::json!({"ticket":ticket}));}
        t.task.cancel();
        // A traversal task can stop/restart within the same directory session.
        // Cancelling it must not invalidate reception of that session's snapshots.
        let cancel = Cancel::default();
        t.task = cancel.clone();
        t.directory_ticket = Some(ticket);
        if !t.search_page.as_ref().is_some_and(|page| page.retaining_order) {
            t.session.state = LoadState::Loading;
        }
        t.pending_pages.clear();
        if t.options.query.is_some() {
            // Global has no query-root guard, but a legacy Directory still owns
            // its captured navigation identity for save/reopen and Clear.
            if t.search_scope == SearchScope::Global {
                t.navigation_expected = None;
            }
            if was_open {
                let result = if rescan {
                    self.directories
                        .client
                        .send(DirectoryCommand::Refresh { ticket, cancel })
                } else {
                    self.directories.client.resume(ticket, cancel)
                };
                if let Err(e) = result {
                    t.session.state = LoadState::Failed(e);
                }
                cx.notify();
                return;
            }
            let expected=if t.search_scope==SearchScope::Global {None} else {
                t.navigation_expected.or_else(||t.root_file.as_ref().map(|r|r.id))
            };
            let mut options = t.options.clone();
            options.full_filename_results = t.kind == TabKind::Search && t.search_scope == SearchScope::Global;
            let submitted=if quick_folder.is_some() {
                self.directories.client.search_captured_in_index_directory(
                    ticket,t.session.directory.clone(),expected,t.search_scope,options,
                    t.query_generation,cancel,self.directories.reply.clone(),quick_folder)
            } else {
                self.directories.client.search_captured(
                    ticket,t.session.directory.clone(),expected,t.search_scope,options,
                    t.query_generation,cancel,self.directories.reply.clone())
            };
            if let Err(e)=submitted {
                record(serde_json::json!({"event":"folder_search_rejected","ticket":ticket,
                    "query_generation":t.query_generation,"scope":format!("{:?}", t.search_scope),
                    "filtered":t.options.search.is_some(),"error":e}));
                t.session.state=LoadState::Failed(e);
                t.directory_ticket=None;
                t.view=None;
                t.total=0;
                t.cache.clear();
            } else if record_enabled() {
                let filter=t.options.search.as_ref();
                record(serde_json::json!({"event":"folder_search_submitted","ticket":ticket,
                    "generation":t.query_generation,"scope":format!("{:?}",t.search_scope),
                    "query_chars":t.options.query.as_deref().unwrap_or_default().chars().count(),
                    "extension_filter":filter.is_some_and(|s|!s.conditions.extensions.is_empty()),
                    "category_filter":filter.is_some_and(|s|s.category.id!="All"),
                    "sort":format!("{:?}",t.options.sort),"descending":t.options.descending}));
            }
            cx.notify();
            return;
        }
        if !was_open {
            // The old projection remains paint-only while target admission is pending.
            if t.navigation_frame.is_none() {
                t.view = None;
                t.cache.clear();
            }
            t.primary = None;
        }
        let result = if was_open {
            self.directories.client.send(DirectoryCommand::Refresh {ticket,cancel})
        } else {
            let mut pending=directory_startup::Pending::new(ticket,t.session.directory.clone(),
                t.navigation_expected.or_else(||t.root_file.as_ref().map(|r|r.id)),cancel.clone());
            if let Some(child) = child.filter(|_| directory_focus::ordinary(t)) {
                let viewport = t.return_viewports.iter().rfind(|saved| saved.root.path == t.session.directory)
                    .map(|saved| fm_application::FocusViewport {
                        root: saved.root.clone(), anchor: saved.anchor.clone(), top: saved.top,
                    });
                let focus = fm_application::FileFocus::new(child.clone(), t.source_intent.clone(), viewport)
                    .for_projection(t.query_generation);
                t.pending_file_reveal = Some((ticket, focus.clone()));
                t.sibling_restore = Some((ticket, child));
                pending.focus = Some(focus);
            }
            match self.directories.client.open_focused(ticket,pending.path.clone(),pending.expected,
                cancel,self.directories.reply.clone(),t.query_generation,t.options.clone(),pending.focus.clone()) {
                Ok(true)=>Ok(()),
                Ok(false)=>{t.pending_directory_startup=Some(pending);Ok(())},
                Err(error)=>Err(error),
            }
        };
        if let Err(e) = result {
            t.session.state = LoadState::Failed(e);
            t.retire_directory_generation();
            if t.navigation_frame.take().is_some() {
                t.view = None;
                t.cache.clear();
            }
        }
        cx.notify();
    }
    fn rebind_roots(
        &mut self,
        changes: Vec<fm_application::LocationChange>,
        cx: &mut Context<Self>,
    ) {
        self.rebind_roots_for(changes,None,cx);
    }
    fn rebind_roots_for(&mut self,changes:Vec<fm_application::LocationChange>,only:Option<usize>,cx:&mut Context<Self>) {
        self.rebind_roots_matching(changes, only, None, cx);
    }
    fn rebind_roots_matching(
        &mut self,
        changes: Vec<fm_application::LocationChange>,
        only: Option<usize>,
        installations: Option<&directory_startup::InstalledRoots>,
        cx: &mut Context<Self>,
    ) {
        // Ordinary child changes are handled by the live directory watcher.
        // Keep explicit Refresh and unknown receipts conservative.
        let affected = |file: &LocatedFile| {
            installations.map_or(changes.is_empty(), |installs| installs.may_replace(file))
                || changes.iter().any(|change| change.source.id == file.id || {
                    let root = file.path.components().collect::<Vec<_>>();
                    let source = change.source.path.components().collect::<Vec<_>>();
                    root.len() >= source.len() && root.iter().zip(&source).all(|(a, b)| {
                        a.as_os_str().to_string_lossy().to_lowercase()
                            == b.as_os_str().to_string_lossy().to_lowercase()
                    })
                })
        };
        // A search actor or an unfinished/cancelled watcher can still require
        // the former refresh even when no root was replaced.
        let affected_tab = |tab: &Tab| tab.root_file.as_ref().is_some_and(|file| {
            affected(file) || installations.is_some() && changes.is_empty()
                && (tab.kind != TabKind::Directory
                    || tab.options.query.is_some()
                    || tab.options.search.is_some()
                    || !tab.directory_projection_current()
                    || tab.task.is_cancelled()
                    || !matches!(tab.session.state, LoadState::Complete | LoadState::Empty | LoadState::Loading))
        });
        if installations.is_some()
            && !self.tabs.iter().any(affected_tab)
            && !(self.is_primary
                && [fm_settings::bookmarks::Surface::Sidebar, fm_settings::bookmarks::Surface::Bar]
                    .into_iter().any(|surface| self.preferences.read(cx).prefs.navigation.references(surface)
                        .iter().any(|pin| pin.location().is_some_and(&affected))))
        {
            return;
        }
        // Retry unknown/offline object types when the user refreshes/rebinds.
        self.functionality.reference_kinds.borrow_mut().clear();
        self.flush_memory_anchors(cx);
        let preserve_refresh_rows = changes.is_empty();
        // A rebind temporarily has no executable binding. Capture display provenance
        // only for this explicit same-root refresh, before replacing its ticket.
        let size_refresh_before = if preserve_refresh_rows {
            self.tabs.iter().filter_map(|tab| self.size_binding(tab.session.id)
                .map(|binding|(tab.session.id,binding))).collect::<std::collections::BTreeMap<_,_>>()
        } else {std::collections::BTreeMap::new()};
        self.functionality.size_refresh_display.retain(|session,_|self.tabs.iter().any(|t|t.session.id==*session));
        if only.is_none_or(|index| index == self.active)
            && self.tabs.get(self.active).is_some_and(affected_tab) {
            self.suspend_view_thumbnails(cx);
        }
        let mut requests = Vec::new();
        if self.is_primary && only.is_none() {
            self.pending_pin_bindings.clear();
            let navigation=&self.preferences.read(cx).prefs.navigation;
            for (surface,pin) in [fm_settings::bookmarks::Surface::Sidebar,fm_settings::bookmarks::Surface::Bar]
                .into_iter().flat_map(|surface|navigation.references(surface).iter().map(move|pin|(surface,pin))) {
                let Some(file) = pin.location().filter(|file| affected(file)) else { continue; };
                let session = next();
                self.pending_pin_bindings
                    .insert(session, (surface, pin.id, file.clone()));
                requests.push((
                    Ticket {
                        session,
                        lane: Lane::Directory,
                        generation: 1,
                    },
                    file.clone(),
                    Cancel::default(),
                ));
            }
        }
        for (index,t) in self.tabs.iter_mut().enumerate().filter(|(index,_)|only.is_none_or(|target|target==*index)) {
            let _=index;
            if !affected_tab(t) { continue; }
            if let Some(file) = t.root_file.clone() {
                let (ticket, cancel) = t.session.begin(Lane::Directory);
                self.functionality.size_refresh_display.remove(&t.session.id);
                if let Some(binding)=size_refresh_before.get(&t.session.id) {
                    if t.view.as_ref().and_then(|v|v.root_file.as_ref())==Some(&file)
                        && t.session.directory==file.path {
                        self.functionality.size_refresh_display.insert(t.session.id,(ticket,file.clone(),*binding));
                    }
                }
                t.revoke_memory_restore(true,"directory-ticket-rebound");
                t.task.cancel();
                t.session.begin(Lane::Preview);
                t.preview.clear();
                crate::preview_images::replace(&mut t.image, None, cx);
                t.media = None;
                if !preserve_refresh_rows {
                    t.cache.clear();
                } else {
                    record(serde_json::json!({"event":"directory_refresh_retained_rows",
                        "session":t.session.id,"ticket":ticket,"cached_rows":t.cache.len()}));
                }
                // Keep virtual row extent while resolving the same logical root.
                // Clearing its extent lets UniformList discard the stored scroll offset.
                t.relocating = true;
                t.session.state = LoadState::Loading;
                requests.push((ticket, file, cancel));
            }
        }
        let requested=requests.iter().map(|(ticket,_,_)|ticket.session).collect::<std::collections::HashSet<_>>();
        if !requests.is_empty() {
            debug_console::emit(
                debug_console::Category::Directory,
                "dir.rebind.start",
                fm_settings::localization::format("开始目录身份复核（{} 项，保留旧行={}）", &[("0", (requests.len()).to_string()), ("1", (preserve_refresh_rows).to_string())]),
                format!("changes={} active_cache={}", changes.len(), self.tabs.get(self.active).map_or(0, |t| t.cache.len())),
                self.tabs.get(self.active).map(|t| t.session.directory.display().to_string()),
            );
        }
        if let Err(e) = self.runtime.rebind(requests, changes) {
            debug_console::emit(
                debug_console::Category::Anomaly,
                "anomaly.rebind_dispatch_failed",
                fm_settings::localization::format("目录身份复核派发暂忙，已保留当前列表并安排自动重试：{e}", &[("e", e.to_string())]),
                format!("preserve_refresh_rows={preserve_refresh_rows} tabs={}", requested.len()),
                self.tabs.get(self.active).map(|t| t.session.directory.display().to_string()),
            );
            for t in &mut self.tabs {
                if t.relocating && requested.contains(&t.session.id) {
                    t.relocating = false;
                    // Never clear cached rows into an orphaned blank-stripes zombie state
                    // when preserving refresh rows; keep visible rows and auto-retry!
                    if !preserve_refresh_rows {
                        t.cache.clear();
                        t.view = None;
                        t.session.state = LoadState::Failed(e.clone());
                    }
                    t.preview = e.clone().into();
                }
            }
            let next_attempt = self.pending_rebind_retry.map_or(1, |(_, n)| n.saturating_add(1));
            if next_attempt <= 4 {
                self.pending_rebind_retry = Some((Instant::now() + Duration::from_millis(250), next_attempt));
            }
        } else {
            self.pending_rebind_retry = None;
        }
        cx.notify();
    }
    pub(crate) fn begin_top_tab_rename(&mut self, target: workspace_host::TabNameTarget, cx: &mut Context<Self>) {
        let Some((default, custom)) = target.names(self, cx) else { return };
        let caption = custom.unwrap_or(default);
        let input = cx.new(|cx| {
            let mut field = input::Input::new(
                fm_settings::localization::tr("workspace.pane_tab.title"),
                self.theme.clone(),
                cx,
            );
            field.role = input::InputRole::InlineName;
            field.inline_name_size = Some(chrome_ui::TAB_TITLE_SIZE);
            field.chrome = false;
            field.buffer.text = caption;
            field.select_all();
            field
        });
        cx.subscribe(&input, |s, field, _: &input::Submitted, cx| {
            s.finish_top_tab_rename(field.entity_id(), true, cx);
        })
        .detach();
        cx.subscribe(&input, |s, field, _: &input::Cancelled, cx| {
            s.finish_top_tab_rename(field.entity_id(), false, cx);
        })
        .detach();
        cx.subscribe(&input, |s, field, _: &input::Blurred, cx| {
            s.finish_top_tab_rename(field.entity_id(), true, cx);
        })
        .detach();
        let focus = input.read(cx).focus.clone();
        self.top_tab_rename = Some((target, input));
        self.restore_list_focus = false;
        if let Some(handle) = self.session_window {
            cx.defer(move |cx| {
                let _ = cx.update_window(handle, |_, window, _| {
                    window.on_next_frame(move |window, _| window.focus(&focus));
                });
            });
        }
        cx.notify();
    }

    fn finish_top_tab_rename(&mut self, input_id: EntityId, save: bool, cx: &mut Context<Self>) {
        let Some((target, field)) = self.top_tab_rename.as_ref().cloned() else {
            return;
        };
        if field.entity_id() != input_id {
            return;
        }
        let Some((original, _)) = target.names(self, cx) else {
            self.top_tab_rename = None;
            cx.notify();
            return;
        };
        if save {
            let raw = field.read(cx).buffer.text.clone();
            match fm_settings::pane_tab_title(&raw) {
                Ok(title) => {
                    target.set(self, title.filter(|t| t != &original), cx);
                }
                Err(error) => {
                    field.update(cx, |f, cx| {
                        f.validation_error = Some((raw, error.into()));
                        cx.notify();
                    });
                    return;
                }
            }
        }
        self.top_tab_rename = None;
        cx.notify();
    }

    fn navigate(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.open_pinned_path(self.active, &path, None, cx) {
            self.navigate_at(self.active, path, cx);
        }
    }
    fn navigate_at(&mut self, index: usize, path: PathBuf, cx: &mut Context<Self>) {
        self.navigate_expected_at(index, path, None, cx);
    }
    fn navigate_expected_at(&mut self, index: usize, path: PathBuf, expected: Option<FileId>, cx: &mut Context<Self>) {
        if self.tabs[index].kind == TabKind::Recycle {self.operation_error(fm_settings::localization::tr("回收站页不是文件系统目录").into(),cx);return;}
        if self.tabs[index].kind == TabKind::Search {
            self.open_address_directory(path, expected, cx);
            return;
        }
        #[cfg(feature="experimental-compact-index")]
        if self.experimental_active(cx) {self.experimental_navigate(index,path,expected,None,true,cx);return;}
        self.navigate_configured_with_identity(index, path, None, true, expected, None, cx);
    }
    fn navigate_configured(
        &mut self,
        index: usize,
        path: PathBuf,
        saved: Option<fm_settings::SavedTab>,
        remember: bool,
        cx: &mut Context<Self>,
    ) {
        #[cfg(feature="experimental-compact-index")]
        if self.experimental_active(cx) && !self.experimental_adopting(index) {self.experimental_navigate(index,path,None,saved,remember,cx);return;}
        self.navigate_configured_with_identity(index,path,saved,remember,None,None,cx);
    }
    // A verified pin binds identity before constructing its pending history and before actor admission.
    fn navigate_configured_with_identity(&mut self,index:usize,path:PathBuf,saved:Option<fm_settings::SavedTab>,
        remember:bool,expected:Option<FileId>,child:Option<LocatedFile>,cx:&mut Context<Self>) {
        #[cfg(feature="experimental-compact-index")]
        let experimental_adopting=self.experimental_adopting(index);
        if debug_console::is_debug_mode() {
            debug_console::emit(
                debug_console::Category::Directory,
                "dir.navigate",
                fm_settings::localization::format("切换到目录：{}", &[("0", (path.display()).to_string())]),
                format!("tab={index} session={} remember={remember}", self.tabs[index].session.id),
                Some(path.display().to_string()),
            );
        }
        let _timing=fm_contracts::directory_timing::Span::new("ui_navigation_prepare",&path);
        self.operations.update(cx, |h, _| h.navigation_intents.navigated(self.tabs[index].session.id));
        if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("ui_navigation_event",&path,serde_json::json!({"session":self.tabs[index].session.id}));}
        if remember && self.tabs[index].session.directory != path {
            self.remember_navigation(index);
        }

        // Saved search/sleep/unavailable points have different restore ownership.
        // Their original loading path must not inherit a directory transition.
        let plain_target = saved.as_ref().is_none_or(|saved| !saved.sleeping
            && saved.options.query.is_none() && saved.options.search.is_none()
            && saved.unavailable.is_none() && saved.directory.id.is_some());
        if !plain_target { self.tabs[index].navigation_frame = None; }
        let tab = &self.tabs[index];
        let retain = plain_target && self.is_primary && tab.kind == TabKind::Directory
            && !tab.sleeping && !tab.unavailable && !tab.relocating
            && tab.options.query.is_none() && tab.options.search.is_none()
            && tab.view.as_ref().is_some_and(|view| tab.directory_ticket == Some(view.ticket)
                && tab.session.accepts(view.ticket) && view.root_file.is_some()
                && (tab.cache.contains_key(&tab.top) || view.state == LoadState::Empty));
        if tab.navigation_frame.is_none() && retain {
            let started = Instant::now();
            self.tabs[index].navigation_frame = Some(NavigationFrame {
                source: tab.view.as_ref().unwrap().root_file.as_ref().unwrap().path.clone(),
                recursive: tab.recursive == Some(true),
                started,
                pending_view: None,
            });
            let session = self.tabs[index].session.id;
            // Advanced tab selection can repaint while the previous list is retained.
            #[cfg(windows)]
            if index == self.active
                && !self.preferences.read(cx).prefs.workspace.advanced_tabs
                && let Some(handle) = self.session_window
            {
                let browser = cx.entity().downgrade();
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, _| {
                        // Paint the destination or the delayed loading message.
                        // Changing tabs releases the hold as well.
                        window.coalesce_paints_while(started + DIRECTORY_LOADING_DELAY, move |cx| {
                            browser.upgrade().is_some_and(|browser| {
                                let browser = browser.read(cx);
                                !browser.preferences.read(cx).prefs.workspace.advanced_tabs
                                    && browser.tabs.get(browser.active).is_some_and(|tab| {
                                        tab.session.id == session
                                            && tab.navigation_frame.as_ref().is_some_and(|frame| frame.started == started)
                                    })
                            })
                        });
                    });
                });
            }
            cx.spawn(async move |owner, cx| {
                Timer::after(DIRECTORY_LOADING_DELAY).await;
                let _ = owner.update(cx, |s, cx| {
                    let tab = &s.tabs[s.active];
                    if tab.session.id == session && tab.navigation_frame.as_ref().is_some_and(|frame| frame.started == started) {
                        cx.notify();
                    }
                });
            }).detach();
        }
        if let Some(frame) = &mut self.tabs[index].navigation_frame {
            frame.pending_view = None;
        }
        if record_enabled() && let Some(frame) = &self.tabs[index].navigation_frame {
            record(serde_json::json!({"event":"directory_navigation_retained","session":self.tabs[index].session.id,
                "source":frame.source,"target":path,"cached_rows":self.tabs[index].cache.len(),"interactive":false}));
        }
        let folder_scope = self.default_folder_search_scope(cx);
        self.scroll_drag = None;
        self.tabs[index].pending_tab_admission=None; // A new explicit navigation owns this page now.
        self.tabs[index].session.directory = path;
        let tab = &mut self.tabs[index];
        // Open atomically replaces this panel inside the actor. An out-of-band
        // Close here can arrive after Open and cancel the new generation.
        // Retire the previous request even if the target is sleeping and reload
        // returns early; queued results must not commit against the new cursor.
        tab.click_intent=None;
        tab.source_intent.cancel();
        tab.source_intent = Cancel::default();
        tab.pending_file_reveal = None;
        tab.sibling_reveal=None;
        tab.history_viewport = None;
        tab.sibling_restore=None;tab.sibling_restore_ack=None;tab.sibling_restore_wait_view=false;
        tab.sibling_restore_ack=None;
        tab.task.cancel();
        #[cfg(not(feature="experimental-compact-index"))]
        tab.session.cancel(Lane::Directory);
        #[cfg(feature="experimental-compact-index")]
        if !experimental_adopting {tab.session.cancel(Lane::Directory);}
        tab.directory_ticket = None;
        if tab.navigation_frame.is_none() {
            tab.view = None;
            tab.cache.clear();
        }
                tab.options = folder_view_memory::options(&self.preferences.read(cx).prefs,
            self.is_primary.then_some(tab.session.directory.as_path()));
        // A directory change is not a presentation change. Keep this tab's
        // explicit tree/ordinary choice; defaults only initialize undecided tabs.
        (tab.recursive, tab.initial_recursive_depth) = crate::recursive_defaults::navigation(
            self.is_primary, tab.recursive, self.preferences.read(cx).prefs.view.default_recursive, tab.depth);
        // install_saved below remains authoritative for Back/Forward/session restore.
        tab.search_draft = None;
        // Plain navigation starts a folder context; an explicitly saved search
        // point below may restore its own scope after this reset.
        tab.search_scope = folder_scope;
        tab.query_generation = 0;
        tab.primary = None;
        tab.root_file = None;
        tab.view_reference = None;
        tab.memory_pending = None;
        tab.scroll_restore = None;
        tab.viewport_control = None;
        tab.memory_seen = None;
        tab.cancelled_filter_memory = None;
        tab.cancelled_filter_restoring = false;
        tab.cancelled_filter_live = false;
        tab.initial_navigation = None;
        tab.memory_selection_queued = None;
        tab.memory_loaded = true;
        tab.memory_notice.clear();
        tab.index_notice.clear();
        tab.defer_restored_media = false;
        tab.navigation_expected = expected;
        tab.relocating = false;
        tab.unavailable = false;
        tab.preview.clear();
        crate::preview_images::replace(&mut tab.image, None, cx);
        tab.media = None;
        // Preserve the old viewport only for its passive transition frame.
        // The first accepted target View resets it before restoring target memory.
        if tab.navigation_frame.is_none() {
            tab.top_row = None;
            tab.top = 0;
            tab.fractional_offset = 0.;
            tab.horizontal = ScrollHandle::new();
            tab.scroll = UniformListScrollHandle::new();
        }
        if let Some(saved) = &saved {
            self.install_saved(index, saved);
        }
        self.normalize_restored_folder_scope(index, cx);
        if let Some(session) = self.picker_session.as_mut() {
            if saved.is_none() {
                self.tabs[index].options.allowed_file_patterns = session.active_patterns();
            }
            session.user_navigated = true;
            session.filter_menu_open = false;
            session.radio_menu_open = false;
        }
        self.tabs[index].pending_navigation = self.saved_tab(index).map(|point| {
            let mut point = point.navigation_only();
            // An unresolved new target is loading, not the previous root's
            // failure. Preserve explicit saved unavailability when supplied.
            point.unavailable = navigation::pending_root_notice(point.directory.id.is_some(), saved.as_ref().and_then(|saved|saved.unavailable.as_deref()));
            point
        });
        self.reload_with_focus(index, true, child, cx);
        if index == self.active {
            self.update_path(cx);
        }
    }
    fn apply_system_navigations(&mut self, cx: &mut Context<Self>) {
        if self.operations.read(cx).system_navigations.is_empty() {
            return;
        }
        let sessions = self
            .tabs
            .iter()
            .map(|t| t.session.id)
            .collect::<std::collections::HashSet<_>>();
        let navigations = self.operations.update(cx, |h, _| {
            let mut ready = Vec::new();
            h.system_navigations.retain(|(id, session, file, sidebar)| {
                if sessions.contains(session) {
                    ready.push((*id, *session, file.clone(),*sidebar));
                    false
                } else {
                    true
                }
            });
            ready
        });
        for (id, session, file, sidebar) in navigations {
            if !self.operations.read(cx).navigation_intents.current(session, id) { continue; }
            if let Some(index) = self.tabs.iter().position(|t| t.session.id == session) {
                let owner=self.session_window.map(|w|(cx.entity_id().as_u64(),w.window_id().as_u64()));
                let destination=self.operations.read(cx).navigation_intents.new_tab_destination(session,id,&file,owner);
                self.operations.update(cx, |h, _| h.navigation_intents.navigated(session));
                let Ok(destination)=destination else{continue;};
                if let Some(destination)=destination {
                    self.open_verified_clicked_tab(session,file,destination,cx);
                    continue;
                }
                record(
                    serde_json::json!({"event":"system_navigation_applied","request":id,"session":session,"file":file,"active_session":self.tabs[self.active].session.id}),
                );
                if !self.is_primary {
                    // A verified folder result belongs to a normal browser tab, never Quick's query host.
                    if let Some(handle) = app_lifecycle::primary_window(cx) {
                        let bound = file.clone();
                        if handle.update(cx, move |host, window, cx| {
                            host.route_verified_directory(host.active, bound,
                                Some(fm_settings::workspace_policy::OpenTarget::NewTab), cx);
                            window.activate_window();
                        }).is_ok() { continue; }
                    }
                    self.route_verified_directory(index, file,
                        Some(fm_settings::workspace_policy::OpenTarget::NewWindow), cx);
                } else {
                    let target = (sidebar && self.tabs[index].kind == TabKind::Settings)
                        .then_some(fm_settings::workspace_policy::OpenTarget::NewTab);
                    self.route_verified_directory(index, file, target, cx);
                }
            }
        }
    }

    pub(crate) fn open_diagnostics_console(&mut self, cx: &mut Context<Self>) {
        debug_console::publish_window_snapshot(
            cx.entity_id().as_u64(),
            self.diagnostic_window_snapshot(cx),
        );
        let theme = self.theme.clone();
        cx.defer(move |cx| debug_console::open_console(theme, cx));
    }

    pub(crate) fn export_diagnostics_report(&mut self, cx: &mut Context<Self>) {
        debug_console::publish_window_snapshot(
            cx.entity_id().as_u64(),
            self.diagnostic_window_snapshot(cx),
        );
        let windows = debug_console::collect_workspace_snapshot(cx);
        match debug_console::export_report(false, &windows) {
            Ok(dir) => {
                self.operation_notice(fm_settings::localization::format("诊断报告已导出至 {}", &[("0", (dir.display()).to_string())]), cx);
                #[cfg(windows)]
                {
                    let _ = std::process::Command::new("explorer.exe").arg(&dir).spawn();
                }
            }
            Err(err) => {
                self.operation_error(fm_settings::localization::format("导出诊断报告失败：{err}", &[("err", err.to_string())]), cx);
            }
        }
    }

    pub(crate) fn diagnostic_window_snapshot(&self, cx: &App) -> debug_console::WindowSnapshot {
        let role = if self.picker_session.is_some() {
            fm_settings::localization::tr("系统文件框").to_owned()
        } else if !self.is_primary {
            fm_settings::localization::tr("独立搜索框").to_owned()
        } else if let Some(binding) = &self.workspace {
            fm_settings::localization::format("分栏窗格({:?})", &[("0:?", format!("{:?}", binding.panel))])
        } else {
            fm_settings::localization::tr("主窗口").to_owned()
        };
        let tabs = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, t)| {
                let kind = match t.kind {
                    TabKind::Home => "Home",
                    TabKind::Directory => "Directory",
                    TabKind::Search => "Search",
                    TabKind::Settings => "Settings",
                    TabKind::Recycle => "Recycle",
                    TabKind::Space => "Space",
                }
                .to_owned();
                let projection_current = t.directory_projection_current();
                let view_rows = t.view.as_ref().map_or(0, |v| v.rows);
                let cache_len = t.cache.len();
                let blank_cache_anomaly = t.kind == TabKind::Directory
                    && view_rows > 0
                    && cache_len == 0
                    && !t.relocating
                    && !t.unavailable
                    && !t.sleeping
                    && t.navigation_frame.is_none();
                let mut pending_pages: Vec<usize> = t.pending_pages.iter().copied().collect();
                pending_pages.sort_unstable();
                debug_console::TabSnapshot {
                    index,
                    active: index == self.active,
                    session_id: t.session.id,
                    kind,
                    directory: t.session.directory.display().to_string(),
                    load_state: format!("{:?}", t.session.state),
                    relocating: t.relocating,
                    unavailable: t.unavailable,
                    sleeping: t.sleeping,
                    projection_current,
                    directory_ticket: t
                        .directory_ticket
                        .map(|tk| format!("{}:{}", tk.session, tk.generation)),
                    query_generation: t.query_generation,
                    view_ticket: t
                        .view
                        .as_ref()
                        .map(|v| format!("{}:{}", v.ticket.session, v.ticket.generation)),
                    view_revision: t.view.as_ref().map(|v| v.revision),
                    view_rows,
                    view_total: t.view.as_ref().map_or(0, |v| v.total),
                    view_selected: t.view.as_ref().map_or(0, |v| v.selected),
                    view_state: t.view.as_ref().map(|v| format!("{:?}", v.state)),
                    cache_len,
                    pending_pages,
                    pending_pages_age_ms: t
                        .pending_pages_since
                        .map(|since| since.elapsed().as_millis() as u64),
                    filter: t.options.filter.clone(),
                    query: t.options.query.clone(),
                    sort: format!("{:?}", t.options.sort),
                    blank_cache_anomaly,
                    stale_search_anomaly: debug_console::stale_search(
                        matches!(t.kind, TabKind::Directory | TabKind::Search) && t.options.query.is_some() && !t.sleeping
                            && !t.relocating && t.navigation_frame.is_none(),
                        projection_current, matches!(t.session.state,LoadState::Cancelled|LoadState::Failed(_)),view_rows),
                    search: (t.kind==TabKind::Directory || t.kind==TabKind::Search).then(|| {
                        let accepted=t.options.search.as_ref();
                        // A global tab owns a separate editor, including its visible text-search input.
                        let (editor_query,editor_extensions)=if t.kind==TabKind::Search {
                            t.search_page.as_ref().map(|binding| {
                                let page=binding.editor.read(cx);
                                (Some(page.visible_query(cx).read(cx).buffer.text.clone()),
                                 Some(page.panel().read(cx).draft_extensions(cx)))
                            }).unwrap_or_default()
                        } else if index==self.active {
                            (Some(self.query_input.read(cx).buffer.text.clone()),
                             Some(self.search_panel.read(cx).draft_extensions(cx)))
                        } else {(None,None)};
                        debug_console::SearchState {
                            scope:format!("{:?}",t.search_scope),descending:t.options.descending,
                            extensions:accepted.map(|s|s.conditions.extensions.clone()).unwrap_or_default(),
                            category:accepted.map(|s|s.category.id.clone()).unwrap_or_else(||"All".into()),
                            size_filter:accepted.is_some_and(|s|!s.conditions.size.is_empty()),
                            date_filter:accepted.is_some_and(|s|!s.conditions.modified.is_empty()),
                            editor_query,editor_extensions,
                            filter_phase:self.approved_chrome.filter.phase(t.session.id),
                        }
                    }),
                }
            })
            .collect();
        debug_console::WindowSnapshot {
            hwnd: self.native_handle,
            role,
            active_tab: self.active,
            new_item_disabled_reason: (self.tabs.get(self.active).is_some_and(|tab| tab.kind == TabKind::Directory))
                .then(|| self.chrome_action_state("toolbar-new-folder", cx).disabled_reason).flatten(),
            tabs,
        }
    }

    fn poll_rebind_retry_and_cache_health(&mut self, cx: &mut Context<Self>) {
        if debug_console::is_debug_mode() {
            debug_console::publish_window_snapshot(
                cx.entity_id().as_u64(),
                self.diagnostic_window_snapshot(cx),
            );
        }
        // 1. Bounded automatic retry if a previous rebind burst returned transient busy.
        if let Some((due, attempt)) = self.pending_rebind_retry {
            if Instant::now() >= due {
                self.pending_rebind_retry = None;
                debug_console::emit(
                    debug_console::Category::Directory,
                    "dir.rebind.auto_retry",
                    fm_settings::localization::format("自动重试目录身份复核（第 {attempt} 次）", &[("attempt", attempt.to_string())]),
                    String::new(),
                    self.tabs
                        .get(self.active)
                        .map(|t| t.session.directory.display().to_string()),
                );
                self.rebind_roots(Vec::new(), cx);
                if self.pending_rebind_retry.is_some() {
                    let next = attempt.saturating_add(1);
                    self.pending_rebind_retry = (next <= 4).then_some((
                        Instant::now() + Duration::from_millis(250 * u64::from(next)),
                        next,
                    ));
                }
            }
        }

        // 2. Self-healing watchdog for the active directory tab:
        //    if rows > 0 while cache is completely empty and no relocation/navigation
        //    transition is active, either re-fetch the visible page or trigger a clean rebind.
        let active = self.active;
        let Some(t) = self.tabs.get_mut(active) else {
            return;
        };
        if t.kind != TabKind::Directory
            || t.relocating
            || t.unavailable
            || t.sleeping
            || t.navigation_frame.is_some()
            || t.pending_directory_startup.is_some()
        {
            return;
        }
        let Some(v) = t.view.as_ref() else {
            return;
        };
        let projection_current = t.directory_projection_current();
        if projection_current {
            self.blank_projection_recovery = None;
        }
        if v.rows == 0 || !t.cache.is_empty() {
            return;
        }
        let dir_path = t.session.directory.display().to_string();
        let rows = v.rows;
        let top = t.top.min(rows.saturating_sub(1));
        if projection_current {
            let timed_out = t
                .pending_pages_since
                .is_some_and(|since| since.elapsed() >= Duration::from_millis(1500));
            if t.pending_pages.is_empty() || timed_out {
                let was_pending = !t.pending_pages.is_empty();
                t.pending_pages.clear();
                t.pending_pages_since = Some(Instant::now());
                let base = (top / DIRECTORY_PAGE) * DIRECTORY_PAGE;
                let end = (base + DIRECTORY_PAGE).min(rows);
                debug_console::emit(
                    debug_console::Category::Directory,
                    if was_pending {
                        "anomaly.page_timeout_self_heal"
                    } else {
                        "anomaly.empty_cache_self_heal"
                    },
                    fm_settings::localization::format("检测到可见列表缓存为空（{rows} 项），已自动补拉首屏数据", &[("rows", rows.to_string())]),
                    format!("top={top} range={base}..{end} was_pending={was_pending}"),
                    Some(dir_path),
                );
                self.request_range(base..end, cx);
            }
        } else if self.is_primary
            && t.root_file.is_some()
            && t.options.query.is_none()
            && t.options.search.is_none()
            && self.pending_rebind_retry.is_none()
        {
            // Give the replacement directory projection time to arrive. A search's
            // old view can also coexist with an empty cache while its query runs.
            // Recover a stalled directory once, even if the rebind changes its ticket.
            let session = t.session.id;
            if self.blank_projection_recovery.is_none_or(|(owner, _, _)| owner != session) {
                self.blank_projection_recovery = Some((session, Instant::now(), false));
            }
            let (_, since, attempted) = self.blank_projection_recovery.as_mut().unwrap();
            if *attempted || since.elapsed() < Duration::from_millis(1500) {
                return;
            }
            *attempted = true;
            debug_console::emit(
                debug_console::Category::Directory,
                "anomaly.desync_blank_self_heal",
                fm_settings::localization::format("检测到目录投影与行缓存失步（{rows} 项为空白行），自动触发恢复同步", &[("rows", rows.to_string())]),
                format!("top={top} dir_ticket={:?} view_ticket={:?} query_generation={} view_query_generation={} cache_epoch={}",
                    t.directory_ticket, v.ticket, t.query_generation, v.query_generation, v.cache_epoch),
                Some(dir_path),
            );
            self.rebind_roots_for(Vec::new(), Some(active), cx);
        }
    }

    fn drain(&mut self, cx: &mut Context<Self>) {
        self.expire_pending_captures(cx);
        let opening_directory = self.tabs.get(self.active)
            .is_some_and(|tab| tab.navigation_frame.is_some());
        self.poll_directory_startup(cx);
        self.poll_rebind_retry_and_cache_health(cx);
        self.poll_folder_size_invalidation(cx);
        self.refresh_visible_recycle(cx);
        let _ui_drain = self.tabs.get(self.active).map(|t|diagnostic_trace::SlowUiSpan::new("ui_slow_drain",&t.session.directory));
        workspace_host::poll_accessibility(self.workspace.as_ref(),cx);
        lifecycle::update(self, cx);
        self.sync_history_panel(cx);
        self.batch_tick(cx);
        self.poll_index_management(cx);
        self.preferences.update(cx, |s, cx| s.poll(cx));
        self.enforce_navigation_policy(cx);
        if let Some(bridge) = &self.accessibility {
            let bridge = bridge.borrow();
            for _ in 0..fm_platform_windows::accessibility::ACTION_QUEUE {
                let Ok(request) = bridge.rx.try_recv() else {
                    break;
                };
                self.accessibility_pending.push(request);
            }
            let rejected = bridge.rejected.swap(0, Ordering::Relaxed);
            if rejected > 0 {
                record(serde_json::json!({"event":"accessibility_rejected","count":rejected}));
            }
            if !self.accessibility_pending.is_empty() {
                cx.notify();
            }
        }
        if let Some(observer) = &self.native_observer {
            while let Ok(event) = observer.rx.try_recv() {
                record(
                    serde_json::json!({"event":"native_message","hwnd":self.native_handle,"message":event.message,"wparam":event.wparam,"lparam":event.lparam,"ime_open":event.ime_open,"composition_bytes":event.composition_bytes,"result_bytes":event.result_bytes,"timestamp_micros":event.timestamp_micros,"return_value":event.return_value,"composition":event.composition,"request_before":event.request_before,"request_after":event.request_after,"candidate":event.candidate.map(|p|serde_json::json!({"x":p.x,"y":p.y,"style":p.style,"index":p.index}))}),
                );
            }
            let dropped = observer.dropped.swap(0, Ordering::Relaxed);
            if dropped > 0 {
                record(serde_json::json!({"event":"native_observer_overflow","count":dropped}));
            }
        }
        let mut dirty = self.poll_native_drag(cx) | std::mem::take(&mut self.directory_adapter_dirty);
        for _ in 0..RESPONSE_QUEUE {
            let Ok(e) = self.runtime.rx.try_recv() else {
                break;
            };
            match e {
                Event::BatchPreview {
                    request,
                    generation,
                    result,
                } => self.accept_batch_preview(request, generation, result, cx),
                Event::RootBinding { ticket, result } => {
                    if let Some((surface, id, original)) = self.pending_pin_bindings.remove(&ticket.session)
                    {
                        // Refresh may return hundreds of unchanged bookmark bindings.
                        // Compare one pin before scheduling a validated preferences edit.
                        let nav = &self.preferences.read(cx).prefs.navigation;
                        let pins = match surface {
                            fm_settings::bookmarks::Surface::Sidebar => Some(&nav.pins),
                            // Legacy shared pins already get the Sidebar reply.
                            fm_settings::bookmarks::Surface::Bar => nav.bookmarks.as_ref(),
                        };
                        if let Some((index, pin)) = pins.and_then(|pins| pins.iter().enumerate()
                            .find(|(_, pin)| pin.id == id && pin.location() == Some(&original))) {
                            let mut rebound = pin.clone();
                            match result {
                                Ok(file) => rebound.rebind_local(file),
                                Err(e) => rebound.unavailable = Some(e.chars().take(512).collect()),
                            }
                            if rebound != *pin {
                                self.preferences.update(cx, |s, cx| s.change(|p| {
                                    match surface {
                                        fm_settings::bookmarks::Surface::Sidebar => p.navigation.pins[index] = rebound,
                                        fm_settings::bookmarks::Surface::Bar => {
                                            if let Some(bar) = &mut p.navigation.bookmarks { bar[index] = rebound; }
                                        }
                                    }
                                }, cx));
                                dirty = true;
                            }
                        }
                        record(serde_json::json!({"event":"pin_binding_terminal","id":id}));
                        continue;
                    }

                    if let Some(index) = self.tabs.iter().position(|t| t.session.accepts(ticket)) {
                        if let Some(pending)=&mut self.tabs[index].pending_tab_admission {
                            pending.failure=Some("The pending directory binding changed; original page retained".into());
                            self.poll_tab_admissions(cx);continue;
                        }
                        let t = &mut self.tabs[index];
                        t.relocating = false;
                        match result {
                            Ok(file) => {
                                record(
                                    serde_json::json!({"event":"root_followed","ticket":ticket,"file":file}),
                                );
                                debug_console::emit(
                                    debug_console::Category::Directory,
                                    "dir.rebind.ok",
                                    fm_settings::localization::format("目录身份复核成功：{}", &[("0", (file.path.display()).to_string())]),
                                    format!("ticket={}:{} cache={}", ticket.session, ticket.generation, t.cache.len()),
                                    Some(file.path.display().to_string()),
                                );
                                t.unavailable = false;
                                let previous = t.root_file.clone();
                                let previous_location = t.session.directory.display().to_string();
                                if previous.as_ref().is_none_or(|old| old != &file) {
                                    t.cache.clear();
                                }
                                t.session.directory = file.path.clone();
                                t.root_file = Some(file.clone());
                                if t.options.query.is_some() && t.search_scope == SearchScope::Global {
                                    // Follow Directory context metadata, but refresh the rootless
                                    // Global panel without a captured-root Rebind receipt.
                                    self.reload_mode(index, true, cx);
                                } else if let (Some(previous), Some(_)) = (previous, t.directory_ticket) {
                                    let cancel = Cancel::default();
                                    if t.sleeping {
                                        cancel.cancel();
                                    }
                                    t.task = cancel.clone();
                                    t.directory_ticket = Some(ticket);
                                    t.session.state = LoadState::Loading;
                                    t.pending_pages.clear();
                                    if let Err(e) =
                                        self.directories.client.send(DirectoryCommand::Rebind {
                                            ticket,
                                            previous,
                                            bound: file,
                                            cancel,
                                        })
                                    {
                                        t.session.state = LoadState::Failed(e);
                                    }
                                } else {
                                    self.reload_mode(index, false, cx);
                                }
                                if index == self.active {
                                    let location =
                                        self.tabs[index].session.directory.display().to_string();
                                    // Background identity checks preserve unsubmitted input and IME buffers.
                                    if location != previous_location {
                                        self.path_input.update(cx, |input, cx| {
                                            if input.buffer.text == previous_location {
                                                input.buffer = TextBuffer {
                                                    text: location,
                                                    ..Default::default()
                                                };
                                                input.buffer.selection = input.buffer.text.len()
                                                    ..input.buffer.text.len();
                                                cx.notify();
                                            }
                                        });
                                    }
                                }
                            }
                            Err(e) => {
                                record(
                                    serde_json::json!({"event":"root_unavailable","ticket":ticket,"reason":e,
                                        "directory":diagnostic_trace::path(&t.session.directory),
                                        "expected_root_id":t.root_file.as_ref().map(|file|file.id),
                                        "directory_ticket":t.directory_ticket,"query_generation":t.query_generation,
                                        "view_revision":t.view.as_ref().map(|view|view.revision),
                                        "source":"Binding result"}),
                                );
                                debug_console::emit(
                                    debug_console::Category::Anomaly,
                                    "anomaly.root_unavailable",
                                    fm_settings::localization::format("目录身份复核失败（已降级不可用）：{e}", &[("e", e.to_string())]),
                                    format!("ticket={}:{} prev_cache={}", ticket.session, ticket.generation, t.cache.len()),
                                    Some(t.session.directory.display().to_string()),
                                );
                                if t.options.query.is_some() && t.search_scope == SearchScope::Global {
                                    // An unavailable navigation context must not block Global.
                                    // Keep its captured identity so Clear still fails closed.
                                    self.reload_mode(index, true, cx);
                                    dirty = true;
                                    continue;
                                }
                                t.session.state = LoadState::Failed(e.clone());
                                t.retire_directory_generation();
                                t.cache.clear();
                                t.view = None;
                                t.navigation_frame = None;
                                t.pending_pages.clear();
                                t.primary = None;
                                t.unavailable = true;
                                t.directory_ticket = None;
                                crate::preview_images::replace(&mut t.image, None, cx);
                                t.media = None;
                                t.preview = e.into();
                            }
                        }
                        dirty = true;
                    }
                }
                Event::PdfContent{ticket,result}=>{
                    if workspace_host::inspector_text_result(self,ticket,result,cx){dirty=true;}
                }
                Event::DecoderMetrics(_) => {}
                Event::Preview {
                    ticket,
                    text,
                    pixels,
                    document, pages, page, pdf_page_size, animation, catalog, image_source,
                } => {
                    if let Some(t)=self.tabs.iter_mut().find(|t|workspace_host::inspector_reader_matches(t,ticket)) {
                        if workspace_host::inspector_reader_result(t,ticket,pixels,pages,page,pdf_page_size,cx){dirty=true;}
                    } else if let Some(t) = self
                        .tabs
                        .iter_mut()
                        .find(|t| !t.sleeping && t.session.accepts(ticket))
                    {
                        if workspace_host::inspector_result(t, &self.selected_file, &self.inspector_pdf_page, ticket,
                            text, pixels, document, pages, page, pdf_page_size, animation, image_source, catalog, cx) {
                            dirty = true;
                        }
                    }
                }
                _ => {}
            }
        }
        for _ in 0..RESPONSE_QUEUE {
            let Ok(event) = self.directories.rx.try_recv() else {
                break;
            };
            fm_contracts::pipeline_timing::update(fm_contracts::pipeline_timing::Phase::UiReceived, &event);
            dirty |= self.apply_directory_events(std::iter::once(event), cx);
        }
        for t in &mut self.tabs {dirty |= t.tree_disclosure.poll(t.directory_ticket);}
        dirty |= self.poll_click_intents(cx);
        self.poll_sibling_restore(cx);
        self.poll_history_viewport(cx);
        self.poll_sibling_reveal(cx);
        self.poll_clipboard_rename(cx);
        self.poll_operation_focus(cx);
        self.poll_folder_drop_selection(cx);
        self.poll_waiting_file_paste(cx);
        self.poll_tab_admissions(cx);
        if dirty {
            let file = self.tabs[self.active]
                .primary
                .as_ref()
                .map(|(_, f)| f.clone());
            let count = self.tabs[self.active]
                .view
                .as_ref()
                .map(|v| v.selected)
                .unwrap_or(0);
            let sample = self.tabs[self.active]
                .cache
                .values()
                .filter(|r| r.selected)
                .map(|r| r.entry.file.clone())
                .take(8)
                .collect::<Vec<_>>();
            let information = self.tabs[self.active]
                .cache
                .values()
                .find(|row| row.available && Some(&row.entry.file) == file.as_ref())
                .map(|row| row.entry.clone());
            if self.tabs[self.active].view.as_ref().is_some_and(|v| v.primary.as_ref().is_some_and(|(_,e)|!e.is_dir)) && count==1 {
                self.follow_tool(file.as_ref(),cx);
            } else { self.follow_tool(None,cx); }
            self.preview_selection.update(cx, |s, cx| {
                let changed = s.replace(file, count, sample.into_iter());
                let information_changed = s.set_information(information.as_ref());
                if changed || information_changed {
                    cx.notify();
                }
            });
            self.sync_preview_navigation(cx);
            if let Some(media) = self.tabs[self.active].media.clone() {
                let renderer = host_chrome::preview_command_renderer(self.theme.clone());
                media.update(cx, |media, cx| media.set_command_renderer(renderer, cx));
            }
            cx.notify();
        }
        self.drain_tree_left234(cx);
        self.memory_tick(cx);
        self.apply_initial_recursive(cx);
        self.tab_transfer_tick(cx);
        workspace_host::tick(self, cx);
        self.poll_file_context(cx);
        self.poll_profile_compat(cx);
        self.poll_tags(cx);
        // Keep the previous workspace snapshot until the destination has a
        // usable view. The following maintenance turn can persist that view.
        if !opening_directory {
            self.checkpoint_workspace(cx);
        }
    }
    // Shared original UI handler. Legacy still receives one event at a time;
    // experimental outputs enter directly after their Pane lifetime validation.
    fn apply_directory_events(&mut self, events: impl IntoIterator<Item=DirectoryUpdate>, cx: &mut Context<Self>) -> bool {
        let mut dirty = false;
        for event in events {
            match event {
                DirectoryUpdate::MemoryCaptured {
                    ticket,
                    revision,
                    request,
                    result,
                    ..
                } => {
                    self.captured_memory(ticket, revision, request, result, cx);
                    dirty = true;
                    continue;
                }
                DirectoryUpdate::MemoryRestored {
                    ticket,
                    request,
                    result,
                } => {
                    if !self.clipboard_selection_restored(ticket, request, &result)
                        && !self.sibling_memory_restored(ticket,request,&result)
                    {
                        self.restored_memory(ticket, request, result, cx);
                    }
                    dirty = true;
                    continue;
                }
                _ => {}
            }
            if let DirectoryUpdate::Captured {
                ticket, request, result
            } = event
            {
                if fm_contracts::directory_timing::enabled() {fm_contracts::directory_timing::emit("ui_capture_received",std::path::Path::new(""),serde_json::json!({"ticket":ticket,"request":request,"ok":result.is_ok()}));}
                let source_claim=self.pending_drag_claims.remove(&request);
                if let Some((action, expired)) = self.pending_operations.take_at(request, Instant::now()) {
                    if expired {
                        self.capture_timed_out(request, action, cx);
                        continue;
                    }
                    if source_claim.is_some_and(|claim|!claim.valid()) {
                        self.operation_error("Selection changed before drag handoff; no operation was started".into(),cx);continue;
                    }
                    match result {
                        Ok(files) => match action {
                            CapturedAction::Collection {ticket,view_revision,revision} => self.finish_collect(ticket,view_revision,revision,files,cx),
                            CapturedAction::ContextMenu(binding) => self.captured_file_context(binding,files,cx),
                            CapturedAction::ContextMenuAuthorize { original,current } => self.authorize_captured_file_context(original,current,files,cx),
                            CapturedAction::NativeDrag(binding) => self.begin_native_drag(ticket, binding, files, cx),
                            CapturedAction::Properties(capture) => self.captured_properties(capture,files,cx),
                            CapturedAction::PropertiesSystem(capture) => self.captured_properties_system(capture,files,cx),
                            CapturedAction::PickerConfirm => self.picker_confirm_captured(files, cx),
                            CapturedAction::System(mut request, _, context) => {
                                if request.command == SystemCommand::Open
                                    && !self.operations.read(cx).navigation_intents.current(request.session, request.id) {
                                    continue;
                                }
                                if self.is_picker() && request.command == SystemCommand::Open {
                                    self.picker_handle_open(files, cx);
                                    continue;
                                }
                                request.files = files;
                                if request.command == SystemCommand::Reveal {
                                    self.submit_captured_system(request, cx);
                                } else {
                                    self.operations.update(cx, |h, cx|
                                        h.system_with_search_usage(request, self.native_handle, context, cx));
                                }
                            }

                            CapturedAction::Execute(mut request) => {
                                if self.workspace.is_some() {
                                    if let FileCommand::Transfer(kind) = request.command {
                                        let captured = &request.captured;
                                        match workspace_host::model::captured_transfer(captured.id,captured.origin,kind,files.clone(),captured.target.clone()) {
                                            Ok(captured) => request=captured,
                                            Err(e) => { self.operation_error(e.into(),cx); continue; }
                                        }
                                    }
                                }
                                request.captured.sources = files;
                                if matches!(request.command, FileCommand::Rename { .. }) {
                                    if request.captured.sources.len() != 1 {
                                        self.open_batch_rename(request, cx);
                                    } else {
                                        self.begin_policy_rename(request, cx);
                                    }
                                } else if matches!(request.command, FileCommand::BatchRename { .. })
                                {
                                    self.open_batch_rename(request, cx);
                                } else {
                                    self.operations.update(cx, |h, cx| h.request(request, cx));
                                }
                            }
                            CapturedAction::ClipboardCapture(capture) => self.finish_file_clipboard(capture, Ok(files), cx),
                            CapturedAction::Clipboard(_) => {}
                        },
                        Err(e) => self.capture_failed(action, e, cx),
                    }
                }
                continue;
            }
            if let DirectoryUpdate::Details { ticket, text } = event {
                // Catalog diagnostics remain in trace, never enter the product Inspector.
                record(serde_json::json!({"event":"directory_details_diagnostic","ticket":ticket,"text":text}));
                continue;
            }
            let ticket = match &event {
                DirectoryUpdate::View(v) => v.ticket,
                DirectoryUpdate::ScanProgress(p) => p.ticket,
                DirectoryUpdate::Metadata { ticket, .. }
                | DirectoryUpdate::Diagnostics { ticket, .. }
                | DirectoryUpdate::PageDeferred { ticket, .. }
                | DirectoryUpdate::OrderingPending { ticket, .. }
                | DirectoryUpdate::Page { ticket, .. }
                | DirectoryUpdate::ProvisionalRows { ticket, .. }
                | DirectoryUpdate::Rejected { ticket, .. }
                | DirectoryUpdate::Error { ticket, .. }
                | DirectoryUpdate::IndexBackend { ticket, .. } => *ticket,
                _ => continue,
            };
            #[cfg(windows)]
            let active_session = self.tabs.get(self.active).map(|tab| tab.session.id);
            let Some(t) = self
                .tabs
                .iter_mut()
                .find(|t| !t.sleeping && t.session.accepts(ticket))
            else {
                if let DirectoryUpdate::Error {message,..}=&event {
                    record(serde_json::json!({"event":"directory_error_discarded","ticket":ticket,
                        "message":message,"reason":"no awake tab accepts this ticket"}));
                }
                continue;
            };
            let event = match event {
                DirectoryUpdate::ProvisionalRows { revision, query_generation, provisional_epoch, root, rows, total_seen, .. }
                    if t.navigation_frame.is_some() =>
                {
                    let frame = t.navigation_frame.as_mut().unwrap();
                    let Some(view) = frame.pending_view.as_ref() else { continue; };
                    if rows.is_empty() || query_generation != t.query_generation ||
                        view.ticket != ticket || view.revision != revision || view.query_generation != query_generation ||
                        view.root_file.as_ref() != Some(&root) { continue; }
                    let mut view = frame.pending_view.take().unwrap();
                    view.rows = total_seen;
                    view.total = total_seen;
                    view.cached_rows = rows.into_iter().enumerate().collect();
                    t.provisional_epoch = (provisional_epoch != 0).then_some(provisional_epoch);
                    DirectoryUpdate::View(view)
                }
                event => event,
            };
            match event {
                DirectoryUpdate::Diagnostics { revision, query_generation, request, report, .. } => {
                    if t.view.as_ref().is_some_and(|view| view.revision == revision && view.query_generation == query_generation) {
                        self.receive_directory_feedback(ticket, revision, query_generation, request, report, cx);
                        self.accessibility_epoch = self.accessibility_epoch.wrapping_add(1);
                        dirty = true;
                    }
                }
                DirectoryUpdate::Metadata{revision,query_generation,rows,status,selection_size,..} => {
                    let mut ui_perf=diagnostic_trace::UiApplySpan::new("metadata",self.native_handle,t.session.id,ticket,revision,query_generation,None,None,rows.len(),t.cache.len());
                    if query_generation!=t.query_generation || t.view.as_ref().map(|v|(v.ticket,v.revision))!=Some((ticket,revision)) {continue;}
                    ui_perf.apply();
                    let mut applied=0usize;
                    for patch in rows {
                        if t.primary.as_ref().is_some_and(|(row,file)|*row==patch.row && *file==patch.expected) {
                            t.primary=Some((patch.row,patch.entry.file.clone()));
                            t.panes.inspector_entry=Some(patch.entry.clone());
                        }
                        for row in t.cache.values_mut().filter(|row|row.id==patch.row && row.entry.file==patch.expected) {
                            row.entry=patch.entry.clone();row.available=patch.available;row.state=patch.state.clone();applied+=1;
                        }
                        if let Some(view)=t.view.as_mut() {
                            if let Some((row,entry))=view.primary.as_mut() {
                                if *row==patch.row && entry.file==patch.expected {*entry=patch.entry.clone();}
                            }
                        }
                    }
                    if let Some(view)=t.view.as_mut(){view.metadata=status;view.selection_size=selection_size;}
                    ui_perf.logging();
                    if record_enabled() {
                        record(serde_json::json!({"event":"directory_metadata","ticket":ticket,"revision":revision,"applied":applied,"pending":status.pending,"failed":status.failed,"cache_rows":t.cache.len()}));
                    }
                    if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("ui_metadata_received",&t.session.directory,serde_json::json!({"ticket":ticket,"applied":applied,"pending":status.pending,"failed":status.failed}));}
                    ui_perf.apply();
                    self.accessibility_epoch+=1;dirty=true;
                    ui_perf.complete(t.cache.len(),applied);
                }
                DirectoryUpdate::PageDeferred{revision,start,..} => {
                    if t.view.as_ref().map(|v|v.revision)==Some(revision){t.pending_pages.remove(&start);dirty=true;}
                }
                DirectoryUpdate::ScanProgress(progress) => {
                    if progress.query_generation==t.query_generation && t.navigation_frame.is_none() && t.scan_progress.accept(progress,t.view.as_ref()) {self.accessibility_epoch+=1;dirty=true;}
                }
                DirectoryUpdate::OrderingPending{query_generation,..} => {
                    if query_generation==t.query_generation {t.session.state=LoadState::Loading;t.preview=UiText::message("正在核实排序所需信息");dirty=true;}
                }
                DirectoryUpdate::ProvisionalRows{revision,query_generation,provisional_epoch,root,rows,total_seen,..} => {
                    if query_generation!=t.query_generation||rows.is_empty(){continue;}
                    if t.navigation_frame.is_some() && t.pending_file_reveal.as_ref()
                        .is_some_and(|(owner, focus)| *owner == ticket && focus.is_live())
                    {
                        continue;
                    }
                    let Some(view)=t.view.as_mut()else{continue;};
                    if view.ticket!=ticket||view.revision!=revision||view.query_generation!=query_generation
                        ||view.root_file.as_ref()!=Some(&root){continue;}
                    t.provisional_epoch=(provisional_epoch!=0).then_some(provisional_epoch);
                    t.cache.clear();
                    t.cache.extend(rows.into_iter().enumerate());
                    view.rows=total_seen;view.total=total_seen;
                    view.state=LoadState::Loading;
                    t.total=total_seen;t.pending_pages.clear();t.session.state=LoadState::Loading;
                    self.accessibility_epoch=self.accessibility_epoch.wrapping_add(1);dirty=true;
                }
                DirectoryUpdate::View(mut v) => {
                    let mut ui_perf=diagnostic_trace::UiApplySpan::new("view",self.native_handle,t.session.id,ticket,v.revision,v.query_generation,Some(v.selection_revision),Some(v.cache_epoch),v.cached_rows.len(),t.cache.len());
                    if v.query_generation != t.query_generation {
                        continue;
                    }
                    if t.navigation_expected.is_some_and(|expected| {
                        v.root_file.as_ref().is_none_or(|file| file.id != expected)
                    }) {
                        record(
                            serde_json::json!({"event":"navigation_identity_rejected","session":t.session.id,"expected":t.navigation_expected,"actual":v.root_file}),
                        );
                        t.retire_directory_generation();
                        t.navigation_frame = None;
                        t.unavailable = true;
                        t.cache.clear();
                        t.pending_pages.clear();
                        t.view = None;
                        t.primary = None;
                        t.media = None;
                        crate::preview_images::replace(&mut t.image, None, cx);
                        t.session.state =
                            LoadState::Failed(fm_settings::localization::tr("已捕获的目录身份已变化，请重新选择").into());
                        t.preview = UiText::message("目录打开未执行：目标已被替换或迁移");
                        dirty = true;
                        continue;
                    }
                    if let Some(frame) = &mut t.navigation_frame
                        && v.state == LoadState::Loading && v.cached_rows.is_empty()
                    {
                        // An identity-bearing startup view can precede the first paintable rows.
                        frame.pending_view = Some(v);
                        continue;
                    }
                    if v.state == LoadState::Loading && v.cached_rows.is_empty()
                        && t.view.as_ref().is_some_and(|shown| {
                            shown.root_file == v.root_file
                                && shown.query_generation == v.query_generation
                                && shown.rows > 0
                                && !t.cache.is_empty()
                                && (t.provisional_epoch.is_some()
                                    || (shown.ticket.session == v.ticket.session
                                        && shown.ticket.lane == v.ticket.lane
                                        && v.ticket.generation >= shown.ticket.generation))
                        })
                    {
                        // Never blank already-painted rows on an empty intermediate
                        // Loading summary for the exact same directory root.
                        continue;
                    }
                    ui_perf.apply();
                    if self.is_primary && t.kind == TabKind::Directory
                        && t.view.as_ref().and_then(|view| view.root_file.as_ref()) != v.root_file.as_ref()
                        && let Some(root) = &v.root_file
                    {
                        command_palette::record_directory_visit(root, cx);
                    }
                    if t.hidden_visibility.accept(&v) {
                        record(serde_json::json!({"event":"hidden_projection_committed","ticket":v.ticket,"query_generation":v.query_generation,"rows":v.rows,"selected":v.selected,"anchor_index":v.anchor_index,"primary_index":v.primary_index}));
                    }
                    // Ticket, query and root identity checks above admitted this
                    // destination. Future history now captures its live state.
                    t.pending_navigation = None;
                    // A real accepted View permanently ends initial-navigation permission.
                    t.initial_navigation=None;
                    let selection_epoch_changed=t.view.as_ref().is_none_or(|old|old.ticket!=v.ticket||old.revision!=v.revision||old.query_generation!=v.query_generation||old.selection_revision!=v.selection_revision||old.cache_epoch!=v.cache_epoch);
                    if matches!(v.state, LoadState::Complete | LoadState::Empty | LoadState::Partial(_))
                        && (v.rows >= 4096 || t.view.as_ref().is_some_and(|old| old.rows >= 4096))
                        && t.view.as_ref().is_none_or(|old| old.ticket != v.ticket
                            || old.revision != v.revision || matches!(old.state, LoadState::Loading | LoadState::Unknown))
                    {
                        app_lifecycle::schedule_heap_release(cx);
                    }
                    let preserve_unsent_anchor = t.preserve_unsent_refresh_anchor(&v);
                    let provisional_rows = t.cache.values().any(|row| row.id.0 < 0);
                    #[cfg(windows)]
                    let completed_first_page = v.state == LoadState::Complete
                        && t.provisional_epoch.is_some()
                        && t.view.as_ref().is_some_and(|shown| {
                            shown.ticket == v.ticket && shown.query_generation == v.query_generation
                                && shown.root_file == v.root_file && shown.state == LoadState::Loading
                                && provisional_rows
                        });
                    let frame = directory_startup::commit_navigation_frame(&mut t.navigation_frame,
                        &mut t.top_row, &mut t.top, &mut t.fractional_offset, &mut t.horizontal, &mut t.scroll);
                    #[cfg(windows)]
                    if active_session == Some(t.session.id)
                        && (frame.is_some() || completed_first_page)
                        && let Some(handle) = self.session_window
                    {
                        // Both the destination's first page and its accepted
                        // complete listing can use the next available frame.
                        cx.defer(move |cx| {
                            let _ = handle.update(cx, |_, window, _| window.request_paint());
                        });
                    }
                    if let Some(frame) = frame {
                        if t.pending_file_reveal.as_ref().is_some_and(|(owner, focus)| *owner == ticket
                            && v.primary.as_ref().is_some_and(|(_, entry)| entry.file == focus.file))
                            && let Some(saved) = t.return_viewports.iter().rfind(|saved| Some(&saved.root) == v.root_file.as_ref())
                        {
                            t.fractional_offset = saved.ratio * t.geometry.band_height;
                        }
                        if record_enabled() {
                            record(serde_json::json!({"event":"directory_navigation_committed","ticket":ticket,
                                "source":frame.source,"target":t.session.directory,"rows":v.rows,"state":v.state}));
                        }
                    }
                    t.navigation_expected = None;
                    t.unavailable = false;
                    self.accessibility_epoch += 1;
                    ui_perf.logging();
                    if TRACE.get().is_some() {
                        let summary=view_trace::summary(&v).unwrap_or_default();
                        record(
                            serde_json::json!({"event":"directory_view","hwnd":self.native_handle,"summary":summary,"cached_rows":v.cached_rows.len()}),
                        );
                    }
                    if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("ui_view_received",&t.session.directory,serde_json::json!({"ticket":ticket,"revision":v.revision,"state":v.state,"total":v.total,"cached_rows":v.cached_rows.len()}));}
                    ui_perf.apply();
                    t.tree_disclosure.observe(v.ticket,v.revision);
                    if t.search_page.as_mut().is_some_and(|page| std::mem::take(&mut page.retaining_order)) {
                        t.top = 0;
                        t.top_row = None;
                        t.fractional_offset = 0.;
                        t.scroll.0.borrow().base_handle.set_offset(point(px(0.), px(0.)));
                    }
                    if record_enabled() && t.options.query.is_some() && !matches!(v.state,LoadState::Loading|LoadState::Unknown)
                        && t.view.as_ref().is_none_or(|prev|prev.ticket!=ticket || prev.query_generation!=v.query_generation
                            || prev.state!=v.state || prev.total!=v.total) {
                        let state=match v.state {
                            LoadState::Complete=>"complete",LoadState::Empty=>"empty",LoadState::Partial(_)=>"partial",
                            LoadState::Failed(_)=>"failed",LoadState::Cancelled=>"cancelled",_=>"loading",
                        };
                        record(serde_json::json!({"event":if state=="failed" {"folder_search_failed"} else {"folder_search_result"},
                            "ticket":ticket,"generation":v.query_generation,"scope":format!("{:?}",t.search_scope),
                            "state":state,"rows":v.rows,"total":v.total}));
                    }
                    t.session.state = v.state.clone();
                    t.total = v.total;
                    t.offset = t.options.query_offset;
                    let prev_rows = t.view.as_ref().map_or(0, |old| old.rows);
                    let prev_cache = t.cache.len();
                    let next_rows = v.rows;
                    let next_incoming_cached = v.cached_rows.len();
                    let next_revision = v.revision;
                    if provisional_rows { t.cache.clear(); }
                    let (replaced, incoming) = v.take_cached_rows(t.view.as_ref(), &mut t.cache);
                    if provisional_rows || replaced {
                        t.pending_pages.clear();
                        t.pending_pages_since = None;
                    }
                    let after_cache = t.cache.len();
                    if debug_console::is_debug_mode() {
                        let next_state_str = format!("{:?}", v.state);
                        let dir_display = t.session.directory.display().to_string();
                        if next_rows > 0 && after_cache == 0 {
                            debug_console::emit(
                                debug_console::Category::Anomaly,
                                "anomaly.view_empty_cache",
                                fm_settings::localization::format("目录视图已更新但行缓存为空（{next_rows} 项），将自动补拉首屏", &[("next_rows", next_rows.to_string())]),
                                format!(
                                    "rev={next_revision} state={next_state_str} prev_rows={prev_rows} prev_cache={prev_cache} incoming_cached={next_incoming_cached}"
                                ),
                                Some(dir_display),
                            );
                        } else if prev_rows != next_rows
                            || t.view.as_ref().is_none_or(|old| old.state != v.state)
                            || (prev_cache > 0 && after_cache == 0)
                        {
                            debug_console::emit(
                                debug_console::Category::Directory,
                                "dir.view",
                                fm_settings::localization::format("目录视图更新：{} 项（缓存 {prev_cache}→{after_cache}，{next_state_str}）", &[("0", (next_rows).to_string()), ("prev_cache", prev_cache.to_string()), ("after_cache", after_cache.to_string()), ("next_state_str", next_state_str.to_string())]),
                                format!(
                                    "rev={next_revision} ticket={}:{} qgen={} incoming={next_incoming_cached}",
                                    v.ticket.session, v.ticket.generation, v.query_generation
                                ),
                                Some(dir_display),
                            );
                        }
                    }
                    if !self.is_primary {
                        self.quick_folder.content.names_applied(v.query_generation, next_incoming_cached);
                    }
                    if t.restored_viewport.as_ref().is_some_and(|restore|
                        !restore.matches(&v,t.cache.get(&restore.index).map(|row|row.id))) {t.restored_viewport=None;}
                    // Read the actual handle: input may have scrolled since the
                    // actor captured this queued summary or since the last paint.
                    let base = t.scroll.0.borrow().base_handle.clone();
                    let old = base.offset();
                    let live_y = (-f32::from(old.y)).max(0.);
                    let live_top = t.geometry.source_at_offsets(
                        -f32::from(t.horizontal.offset().x), live_y,
                        t.view.as_ref().map_or(v.rows, |previous| previous.rows));
                    let active_drag = self.scroll_drag.is_some_and(|drag| match drag.source {
                        ListScrollSource::Directory {owner, ..} => owner.accepts(t.session.id, &v,
                            t.directory_projection_current()),
                        _ => false,
                    });
                    let memory_projection=session_memory::Projection::new(v.ticket,v.query_generation);
                    let user_controlled = active_drag || t.scroll_restore.as_ref()
                        .is_some_and(|restore|restore.blocks_actor_anchor(memory_projection));
                    let order_frame=sort_viewport_intent::resolve_frame(&mut t.sort_viewport,v.ticket,v.root_file.as_ref(),v.query_generation,v.revision,&v.state,user_controlled);
                    record(serde_json::json!({"event":"sort_viewport_frame","ticket":v.ticket,"query":v.query_generation,"revision":v.revision,"state":v.state,"reason":order_frame.reason,"block_actor_anchor":order_frame.block_actor_anchor,"consume":order_frame.restore.is_some(),"old_y":f32::from(old.y),"max_y":f32::from(base.max_offset().height),"viewport_height":f32::from(base.bounds().size.height)}));
                    if order_frame.block_actor_anchor {t.restored_viewport=None;}
                    let saved = session_memory::ScrollRestore::take_for(&mut t.scroll_restore, memory_projection)
                        .filter(|_|!user_controlled && !order_frame.block_actor_anchor);
                    let sort_restore=order_frame.restore;
                    let restore = !order_frame.block_actor_anchor && !preserve_unsent_anchor && session_memory::restore_actor_anchor(
                        t.view.as_ref().map(|previous| (previous.ticket, previous.revision,
                            previous.query_generation, previous.anchor_index)),
                        (v.ticket, v.revision, v.query_generation), live_top, saved.is_some(), user_controlled);
                    if preserve_unsent_anchor { t.anchor_retry = Some(v.ticket); }
                    if let Some(ratio)=saved {
                        if self.picker_session.as_ref().map(|picker| picker.view.read(cx).mode)
                            .unwrap_or_else(|| folder_view_memory::view(&self.preferences.read(cx).prefs,
                                t.folder_view_path(self.is_primary)).mode) == fm_settings::view_preferences::ViewMode::List {
                            t.restored_viewport=session_memory::RestoredViewport::new(&v,ratio,t.cache.get(&v.anchor_index).map(|row|row.id),t.options.clone(),t.search_scope);
                        }
                    }
                    if restore {
                        if let Some(ratio) = saved { t.fractional_offset = ratio * t.geometry.band_height; }
                        if t.restored_viewport.is_none() {
                        let desired = -t.geometry.offset_for(v.anchor_index,
                            t.fractional_offset / t.geometry.band_height);
                        if (f32::from(old.y) - desired).abs() > 0.5 {
                            record(serde_json::json!({"event":"directory_anchor_restore",
                                "ticket":v.ticket,"revision":v.revision,"anchor_index":v.anchor_index,
                                "old_y":f32::from(old.y),"new_y":desired,"band_height":t.geometry.band_height}));
                            base.set_offset(point(old.x, px(desired)));
                        }
                        if t.geometry.kind == views::LayoutKind::List {
                            let horizontal = t.horizontal.offset();
                            let desired_x = -t.geometry.horizontal_offset_for(v.anchor_index);
                            if (f32::from(horizontal.x) - desired_x).abs() > 0.5 {
                                record(serde_json::json!({"event":"directory_horizontal_anchor_restore",
                                    "ticket":v.ticket,"revision":v.revision,"anchor_index":v.anchor_index,
                                    "old_x":f32::from(horizontal.x),"new_x":desired_x}));
                                t.horizontal.set_offset(point(px(desired_x), horizontal.y));
                            }
                        }
                        }
                        t.top = v.anchor_index;
                    } else {
                        t.fractional_offset = live_y.rem_euclid(t.geometry.band_height);
                        // Keep the last sent top/top_row until request_range runs;
                        // it must send the newer local anchor back to the actor.
                    }
                    if let Some(intent)=sort_restore {
                        t.restored_viewport=None;
                        let max_y=(t.geometry.bands(v.rows) as f32*t.geometry.band_height-f32::from(base.bounds().size.height)).max(0.);
                        let y=sort_viewport_intent::offset(intent.y,max_y);
                        let max_x=if t.geometry.kind==views::LayoutKind::List {(t.geometry.horizontal_extent(v.rows)-f32::from(t.horizontal.bounds().size.width)).max(0.)}else{f32::from(t.horizontal.max_offset().width)};
                        let x=sort_viewport_intent::offset(intent.x,max_x);
                        base.set_offset(point(old.x,px(-y)));
                        let h=t.horizontal.offset();t.horizontal.set_offset(point(px(-x),h.y));
                        t.top=t.geometry.source_at_offsets(x,y,v.rows);t.fractional_offset=y.rem_euclid(t.geometry.band_height);
                    }
                    // The actor sends MemoryRestored before its new View on the same channel.
                    t.sibling_restore_wait_view=false;
                    // A queued pre-click View is not this click's acknowledgement.
                    if !t.click_intent.as_ref().is_some_and(|intent|intent.matches(&v)) {
                        t.primary = v.primary.as_ref().map(|(id, e)| (*id, e.file.clone()));
                        if !t.keep_anchor { t.anchor = t.primary.as_ref().map(|(id, _)| *id); }
                        t.panes.inspector_entry = v.primary.as_ref().map(|(_,entry)|entry.clone());
                    }
                    if !t.relocating {
                        if let Some(file) = &v.root_file {
                            t.root_file = Some(file.clone());
                        }
                    }
                    directory_marquee::feedback::commit_fresh_rows(&mut t.selection_fresh,selection_epoch_changed,
                        directory_marquee::feedback::fresh_window(t.top,DIRECTORY_PAGE,DIRECTORY_UI_PAGES),
                        incoming,|index|t.cache.contains_key(&index));
                    t.scan_progress.view(&v);
                    let check_drive = active_session == Some(t.session.id) && t.kind == TabKind::Directory
                        && matches!(v.state, LoadState::Complete | LoadState::Empty)
                        && t.view.as_ref().is_none_or(|old| old.ticket != v.ticket || old.state != v.state);
                    let drive_error = match &v.state {
                        LoadState::Failed(reason) if active_session == Some(t.session.id) && t.kind == TabKind::Directory
                            && t.options.query.is_none() && t.options.filter.is_empty() =>
                            Some((t.session.directory.clone(), reason.clone())),
                        _ => None,
                    };
                    let prepare_menu = active_session == Some(t.session.id) && selection_epoch_changed;
                    t.view = Some(v);
                    let owner = t.session.id;
                    let cached_after=t.cache.len();
                    if let Some((path, reason)) = drive_error {
                        self.drive_directory_failed(&path, &reason, cx);
                    }
                    if check_drive { self.retry_disconnected_drives(true, cx); }
                    self.confirm_search_page_view(owner, cx);
                    if prepare_menu {
                        self.prepare_file_context_for_selection(cx);
                    }
                    dirty = true;
                    ui_perf.complete(cached_after,next_incoming_cached);
                }
                DirectoryUpdate::Page {
                    revision,
                    query_generation,
                    start,
                    rows,
                    ..
                } => {
                    let mut ui_perf=diagnostic_trace::UiApplySpan::new("page",self.native_handle,t.session.id,ticket,revision,query_generation,None,None,rows.len(),t.cache.len());
                    if query_generation != t.query_generation
                        || t.view.as_ref().map(|v| (v.ticket,v.revision)) != Some((ticket,revision))
                    {
                        continue;
                    }
                    ui_perf.logging();
                    if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("ui_page_received",&t.session.directory,serde_json::json!({"ticket":ticket,"start":start,"count":rows.len()}));}
                    ui_perf.apply();
                    t.pending_pages.remove(&start);
                    if t.pending_pages.is_empty() { t.pending_pages_since = None; }
                    let selection_page_end=start.saturating_add(rows.len());
                    for (offset, row) in rows.into_iter().enumerate() {
                        if t.primary.as_ref().is_some_and(|(id,file)|*id==row.id && *file==row.entry.file) {
                            t.panes.inspector_entry=Some(row.entry.clone());
                        }
                        t.cache.insert(start + offset, row);
                    }
                    let keep_start =
                        t.top.saturating_sub(DIRECTORY_PAGE) / DIRECTORY_PAGE * DIRECTORY_PAGE;
                    let keep_end = keep_start + DIRECTORY_PAGE * DIRECTORY_UI_PAGES;
                    t.cache.retain(|i, _| *i >= keep_start && *i < keep_end);
                    // Only this already accepted current ticket/data/query Page
                    // proves selected flags; late Metadata never marks freshness.
                    directory_marquee::feedback::commit_fresh_rows(&mut t.selection_fresh,false,keep_start..keep_end,
                        start..selection_page_end,|index|t.cache.contains_key(&index));
                    dirty = true;
                    ui_perf.complete(t.cache.len(),selection_page_end.saturating_sub(start));
                }
                DirectoryUpdate::Rejected {
                    revision,
                    query_generation,
                    message,
                    ..
                } => {
                    if query_generation == t.query_generation
                        && t.view.as_ref().is_none_or(|v| v.revision <= revision)
                    {
                        record(
                            serde_json::json!({"event":"directory_action_rejected","ticket":ticket,"revision":revision,"message":message}),
                        );
                        self.directory_marquee.reject_selection(ticket,revision,query_generation);
                        // A rejected clear cannot leave an invisible editor
                        // intercepting the next create/rename indefinitely.
                        if !self.workspace_policy.inline_create_ready
                            && self.workspace_policy.inline_create.as_ref().is_some_and(|(owner, path)|
                                *owner == ticket.session && *path == t.session.directory)
                        {
                            self.cancel_inline_rename("selection-rejected", false, cx);
                        }
                        let notice = match message.as_str() {
                            "selection projection changed; retry with current rows"
                            | "rectangle selection changed before release" => {
                                fm_settings::localization::tr("directory.selection_changed").to_owned()
                            }
                            _ => message,
                        };
                        self.operations.update(cx, |h, cx| {
                            h.message = notice;
                            cx.notify();
                        });
                        dirty = true;
                    }
                }
                DirectoryUpdate::IndexBackend {
                    mode,
                    reason,
                    volume,
                    ..
                } => {
                    record(
                        serde_json::json!({"event":"index_backend","ticket":ticket,"mode":mode,"reason":reason,"volume":volume}),
                    );
                    t.index_notice = fm_settings::localization::format("索引：{mode} · {reason}", &[("mode", format!("{}", mode)), ("reason", format!("{}", reason))]);
                    dirty = true;
                }
                DirectoryUpdate::Error { message, .. } => {
                    if let Some(page) = &mut t.search_page { page.retaining_order = false; }
                    if let Some(pending)=t.pending_tab_admission.as_mut().filter(|pending|pending.ticket==ticket) {pending.failure=Some(message.clone());}
                    record(
                        serde_json::json!({"event":"directory_error","message":message,"query":t.options.query,"ticket":ticket,
                            "directory":diagnostic_trace::path(&t.session.directory),
                            "root_id":t.root_file.as_ref().map(|file|file.id),"directory_ticket":t.directory_ticket,
                            "query_generation":t.query_generation,"view_revision":t.view.as_ref().map(|view|view.revision),
                            "source":"DirectoryUpdate::Error","unavailable_before":t.unavailable}),
                    );
                    t.retire_directory_generation();
                    t.session.cancel(Lane::Preview);
                    t.media = None;
                    crate::preview_images::replace(&mut t.image, None, cx);
                    t.session.state = LoadState::Failed(message.clone());
                    t.total = 0;
                    t.offset = 0;
                    t.unavailable = true;
                    t.navigation_frame = None;
                    t.directory_ticket = None;
                    t.scroll_restore = None;
                    t.view = None;
                    t.cache.clear();
                    t.primary = None;
                    t.preview = message.clone().into();
                    debug_console::emit(
                        debug_console::Category::Anomaly,
                        "dir.error",
                        fm_settings::localization::format("目录读取出错：{message}", &[("message", message.to_string())]),
                        format!("ticket={}:{} dir={}", ticket.session, ticket.generation, t.session.directory.display()),
                        Some(t.session.directory.display().to_string()),
                    );
                    t.pending_pages.clear();
                    t.pending_pages_since = None;
                    if active_session == Some(t.session.id) && t.kind == TabKind::Directory
                        && t.options.query.is_none() && t.options.filter.is_empty() {
                        let path = t.session.directory.clone();
                        self.drive_directory_failed(&path, &message, cx);
                    }
                    dirty = true;
                }
                _ => {}
            }
            self.poll_tab_admissions(cx);
        }
        dirty
    }
    // One command entry for original Browser code. Non-pane folder-size services
    // retain their dedicated API; no implicit fallback for an experimental pane.
    fn send_directory_command(&self, command: DirectoryCommand, cx: &mut App) -> Result<(),String> {
        #[cfg(feature="experimental-compact-index")]
        if compact_owner::is_present(cx) {
            let ticket=match &command {
                DirectoryCommand::FileOperationChanged { .. } => return Err("File operation receipts belong to the local directory actor".into()),
                DirectoryCommand::AlphabetJump{ticket,..}|DirectoryCommand::Diagnostics{ticket,..}|DirectoryCommand::Open{ticket,..}|DirectoryCommand::Rebind{ticket,..}
                |DirectoryCommand::Compare{ticket,..}
                |DirectoryCommand::Refresh{ticket,..}|DirectoryCommand::Options{ticket,..}|DirectoryCommand::ExpandObserved{ticket,..}
                |DirectoryCommand::Expand{ticket,..}|DirectoryCommand::Page{ticket,..}|DirectoryCommand::Anchor{ticket,..}
                |DirectoryCommand::Select{ticket,..}|DirectoryCommand::FocusFile{ticket,..}|DirectoryCommand::SelectVisibleRow{ticket,..}|DirectoryCommand::ToggleVisibleRow{ticket,..}
                |DirectoryCommand::Details{ticket,..}|DirectoryCommand::CaptureMemory{ticket,..}|DirectoryCommand::RestoreMemory{ticket,..}
                |DirectoryCommand::RestoreSelectionMemory{ticket,..}|DirectoryCommand::Capture{ticket,..}|DirectoryCommand::CaptureOpenDirectory{ticket,..}
                |DirectoryCommand::CaptureSelection{ticket,..}=>Some(*ticket),
                DirectoryCommand::Close(session)=>{
                    let pane=self.tabs.iter().find(|t|t.session.id==*session).and_then(|t|t.experimental.as_ref()).ok_or("no experimental pane for close")?.pane;
                    return pane_dispatch::begin_close(pane,cx);
                },
                DirectoryCommand::FolderSizeOrder{..}|DirectoryCommand::FolderSizeCandidates{..}|DirectoryCommand::FolderSizeValidatePending{..}=>return Err("folder-size service requires its dedicated directory binding; no experimental fallback".into()),
            };
            let ticket=ticket.unwrap();
            let tab=self.tabs.iter().find(|t|t.directory_ticket==Some(ticket)).ok_or("stale experimental directory ticket")?;
            let route=tab.experimental.as_ref().ok_or("experimental pane is not admitted")?;
            if route.busy(){return Err("experimental navigation pending or closing".into())}
            return pane_dispatch::send(route.pane,command,cx);
        }
        self.directories.client.send(command)
    }
    fn owns_directory_session_or_ticket(&self,session:u64,ticket:Option<Ticket>,cx:&App)->bool {
        #[cfg(feature="experimental-compact-index")]
        if compact_owner::is_present(cx){return ticket.is_some_and(|t|t.session==session&&self.owns_directory_ticket(t,cx));}
        self.directories.client.owns_session(session)
    }
    fn owns_directory_ticket(&self,ticket:Ticket,cx:&App)->bool {
        #[cfg(feature="experimental-compact-index")]
        if compact_owner::is_present(cx) {
            return self.tabs.iter().any(|t|t.directory_ticket==Some(ticket)&&t.session.accepts(ticket)&&t.experimental.as_ref().is_some_and(|p|!p.busy()));
        }
        self.directories.client.owns_session(ticket.session)
    }
    fn directory_capture_port(&self,ticket:Ticket,cx:&App)->pane_commands::CapturePort {
        #[cfg(feature="experimental-compact-index")]
        if compact_owner::is_present(cx) {
            let result=self.tabs.iter().find(|t|t.directory_ticket==Some(ticket)).and_then(|t|t.experimental.as_ref())
                .ok_or_else(||"experimental capture pane missing or stale".to_string())
                .and_then(|route|if route.busy(){Err("experimental capture pane pending or closing".into())}else{pane_dispatch::capture_port(route.pane,cx)});
            return result.unwrap_or_else(pane_commands::CapturePort::refused);
        }
        pane_commands::CapturePort::legacy(self.directories.client.clone())
    }
    fn sync_preview_navigation(&self, cx: &mut Context<Self>) {
        if !workspace_host::selected_file::is_active(self) { return; }
        let preview_handle = *self.quick_preview.borrow();
        let Some(handle) = preview_handle else {
            return;
        };
        let tab = &self.tabs[self.active];
        let Some((_, file)) = &tab.primary else {
            let _ = handle.update(cx, |card, _, cx| card.clear_navigation(cx));
            return;
        };
        let Some(view) = tab
            .view
            .as_ref()
            .filter(|_| !tab.sleeping && !tab.unavailable)
        else {
            let _ = handle.update(cx, |card, _, cx| card.clear_navigation(cx));
            return;
        };
        let Some(index) = view.primary_index else {
            let _ = handle.update(cx, |card, _, cx| card.clear_navigation(cx));
            return;
        };
        let source = file.clone();
        let selected_source = source.clone();
        let ticket = view.ticket;
        let revision = view.revision;
        let playlist_rows = if fm_application::is_media(&file.path) {
            tab.cache.iter()
                .filter(|(index, row)| **index < view.rows && row.available && fm_application::is_media(&row.entry.file.path))
                .map(|(&index, row)| (row.entry.file.clone(), index))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let image_rows = if preview_window::is_preview_image(&file.path) {
            let mut rows = tab.cache.iter()
                .filter(|(row_idx, row)| **row_idx < view.rows && row.available && !row.entry.is_dir && preview_window::is_preview_image(&row.entry.file.path))
                .map(|(&row_idx, row)| (row.entry.file.clone(), row_idx))
                .collect::<Vec<_>>();
            if !rows.iter().any(|(_, row_idx)| *row_idx == index) {
                rows.push((file.clone(), index));
                rows.sort_by_key(|(_, row_idx)| *row_idx);
            }
            rows
        } else {
            Vec::new()
        };
        let owner = cx.entity().downgrade();
        let select = std::rc::Rc::new(move |target: usize, app: &mut App| {
            let _ = owner.update(app, |s, cx| {
                if s.is_primary && !s.directory_projection_current() { return; }
                let tab = &mut s.tabs[s.active];
                if tab
                    .primary
                    .as_ref()
                    .is_none_or(|(_, current)| current != &selected_source)
                {
                    return;
                }
                let Some(view) = tab
                    .view
                    .as_ref()
                    .filter(|view| view.ticket == ticket && view.revision == revision && target < view.rows)
                else {
                    return;
                };
                let request = DirectoryCommand::Select {
                    ticket: view.ticket,
                    revision: view.revision,
                    selection: SelectionCommand::Index {
                        index: target,
                        toggle: false,
                    },
                    primary: None,
                };
                // Keep the source-tab borrow: revoke its intent before queuing Select.
                s.directory_marquee.selection_intent();
                tab.source_intent.cancel();tab.source_intent=Cancel::default();
                tab.click_intent=None;tab.sibling_restore=None;
                tab.sibling_restore_ack=None;tab.sibling_restore_wait_view=false;
                if let Err(error) = tab.send_directory_command(&s.directories.client, request, cx) {
                    tab.preview = error.into();
                } else {
                    tab.note_memory_selection_queued();
                    tab.selection_fresh.clear();
                    s.reveal_view_source(target);
                }
                cx.notify();
            });
        });
        let _ = handle.update(cx, |card, _, cx| {
            card.set_navigation(
                preview_window::FileNavigation {
                    file: source,
                    index,
                    total: view.rows,
                    playlist_rows: playlist_rows.into(),
                    image_rows: image_rows.into(),
                    select,
                },
                cx,
            )
        });
    }
    fn preview_popup(&mut self, cx: &mut Context<Self>) {
        self.preview_popup_mode(false, cx);
    }
    pub(crate) fn preview_popup_mode(&mut self, fullscreen: bool, cx: &mut Context<Self>) {
        if !self.is_primary && !self.quick_projection_current() { return; }
        let Some((_, file)) = &self.tabs[self.active].primary else {
            return;
        };
        if !fullscreen && !self.is_picker() && self.quick_preview.borrow().is_none()
            && self.tabs[self.active].view.as_ref().is_some_and(|v|v.selected==1 && v.primary.as_ref().is_some_and(|(_,e)|!e.is_dir && &e.file==file))
            && let Some(tool)=fm_settings::external_tools::preferred(&self.preferences.read(cx).prefs.external_tools,&file.path,fm_settings::external_tools::Kind::Preview).cloned()
            && external_tools::available(&tool,std::slice::from_ref(file))
        {
            self.external_preview(tool,file.clone(),cx);
            return;
        }
        self.external_session=Default::default();
        self.show_preview_card(file.clone(), fullscreen, true, cx);
    }
    pub(crate) fn preview_popup_for_file(&mut self, file: LocatedFile, fullscreen: bool, cx: &mut Context<Self>) {
        self.show_preview_card(file, fullscreen, false, cx);
    }
    fn show_preview_card(&mut self, file: LocatedFile, fullscreen: bool, follow: bool, cx: &mut Context<Self>) -> bool {
        self.release_file_context_warmth();
        let preview_handle = if follow { *self.quick_preview.borrow() } else { self.requested_preview };
        let return_focus = preview_return_focus(self.session_window, cx.entity().downgrade());
        if let Some(handle) = preview_handle {
            if handle
                .update(cx, |s, w, cx| {
                    if !follow {
                        if !s.present_requested(file.clone(), w, cx) { return false; }
                        s.set_return_focus(return_focus.clone());
                        if fullscreen { s.enter_pdf_fullscreen(w, cx); }
                        return true;
                    }
                    if fullscreen {
                        if s.present(file.clone(), w, cx) {
                            s.set_return_focus(return_focus.clone());
                            s.enter_pdf_fullscreen(w, cx);
                            true
                        } else { false }
                    } else { s.toggle(file.clone(), return_focus.clone(), w, cx) }
                })
                .is_ok_and(|handled| handled)
            {
                return true;
            }
        }
        let selection = if follow {
            self.preview_selection.clone()
        } else {
            cx.new(|_| preview_window::Selection {
                file: Some(file.clone()), count: 1, sample: vec![file.clone()], ..Default::default()
            })
        };
        let preview_handle = preview_window::open_on_display(
            file,
            selection,
            self.theme.clone(),
            self.operations.clone(),
            self.display,
            follow.then(|| (self.selected_file.clone(), return_focus.clone())),
            cx,
        );
        if follow { *self.quick_preview.borrow_mut() = preview_handle; }
        else { self.requested_preview = preview_handle; }
        if let Some(handle) = preview_handle {
            let renderer = host_chrome::preview_command_renderer(self.theme.clone());
            let quick_owner = (!self.is_primary).then(||cx.entity().downgrade());
            let raise_topmost = self.is_picker();
            let _ = handle.update(cx, |card, window, cx| {
                if !follow {
                    card.attach_owner(self.selected_file.clone());
                    card.set_return_focus(return_focus);
                }
                card.set_command_renderer(renderer, cx);
                card.register_following(self.quick_preview.clone(), handle);
                if raise_topmost {
                    let preview_hwnd = host_search::native_window_handle(window);
                    fm_platform_windows::dialog_companion::set_window_topmost(preview_hwnd, true);
                }
                if fullscreen { card.enter_pdf_fullscreen(window, cx); }
                if let Some(owner) = quick_owner {
                    cx.observe_window_activation(window, move |_, window, cx| {
                        if !window.is_window_active() {
                            let _ = owner.update(cx, |browser, cx| browser.schedule_quick_blur(cx));
                        }
                    }).detach();
                }
            });
        }
        if follow { self.sync_preview_navigation(cx); }
        preview_handle.is_some()
    }
    /// Retained refresh rows may paint while a new root ticket is verified.
    /// Actions become available only after that ticket's authoritative view arrives.
    fn directory_projection_current(&self) -> bool {
        self.tabs[self.active].directory_projection_current()
    }
    fn row(&self, index: usize) -> Option<&DirectoryRow> {
        self.tabs[self.active].cache.get(&index)
    }
    fn count(&self) -> usize {
        self.tabs[self.active]
            .view
            .as_ref()
            .map(|v| v.rows)
            .unwrap_or(0)
    }
    fn apply_options(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature="experimental-compact-index")]
        if self.experimental_active(cx){
            if let Err(error)=self.tabs[self.active].submit_experimental_options(cx){self.operation_error(error,cx);}
            cx.notify();return;
        }
        self.selection_intent_started();
        self.refresh_tab_search_ranking(self.active, cx);
        self.accessibility_epoch += 1;
        let t = &mut self.tabs[self.active];
        let retry_local = t.kind == TabKind::Directory && t.options.query.is_some()
            && (t.directory_ticket.is_none_or(|ticket| !t.session.accepts(ticket))
                || matches!(t.session.state, LoadState::Cancelled | LoadState::Failed(_)));
        let (query, _) = t.session.begin(Lane::Query);
        if let Some(intent)=&mut t.sort_viewport {intent.bind_query(t.query_generation,query.generation);record(serde_json::json!({"event":"sort_viewport_bind","ticket":intent.ticket,"old_query":t.query_generation,"submitted_query":query.generation,"intent_query":intent.query,"awaiting":intent.awaiting_query}));}
        t.query_generation = query.generation;
        t.revoke_memory_restore(false,"query-replaced");
        if !t.retained_sort_frame() {t.cache.clear();}
        t.selection_fresh.clear();
        t.pending_pages.clear();
        t.primary = None;
        t.session.begin(Lane::Preview);
        t.preview.clear();
        crate::preview_images::replace(&mut t.image, None, cx);
        t.media = None;
        if retry_local {
            // Never send an order change into a cancelled or unadmitted search.
            t.directory_ticket = None;
            t.view = None;
            t.total = 0;
            self.reload(self.active, cx);
            return;
        }
        if let Some(ticket) = t.directory_ticket {
            let query_generation=t.query_generation; let options=t.options.clone();
            let preseed=self.send_size_sort_from_existing_proof(ticket,query_generation,&options,cx);
            let t=&mut self.tabs[self.active];
            let submitted=preseed.unwrap_or_else(||t.send_directory_command(&self.directories.client, DirectoryCommand::Options {
                ticket,query_generation,options,
            }, cx));
            if let Err(e) = submitted {
                t.preview = e.clone().into();
                t.sort_viewport=None;t.cache.clear();
                if t.kind == TabKind::Directory && t.options.query.is_some() {
                    t.view = None;
                    t.total = 0;
                    t.session.state = LoadState::Failed(e);
                }
            }
        }
        cx.notify();
    }
    fn search(&mut self, offset: usize, cx: &mut Context<Self>) {
        #[cfg(feature="experimental-compact-index")]
        if self.experimental_active(cx) {self.experimental_search(offset,cx);return;}
        self.suspend_view_thumbnails(cx);
        if self.tabs[self.active].unavailable {
            self.refresh_active(cx);
            return;
        }
        let text = self.query_input.read(cx).buffer.text.clone();
        if self.is_primary && self.tabs[self.active].kind == TabKind::Directory
            && self.tabs[self.active].options.query.is_some()
            && text.trim().is_empty() && self.tabs[self.active].options.search.is_none() {
            self.clear_search(cx);
            return;
        }
        let t = &mut self.tabs[self.active];
        let was_search = t.options.query.is_some();
        t.options.query = (!text.is_empty() || t.options.search.is_some()).then_some(text);
        t.options.query_offset = offset;
        if self.is_primary && t.kind == TabKind::Directory {
            t.view = None;
            t.total = 0;
        }
        t.cache.clear();
        t.pending_pages.clear();
        t.primary = None;
        t.preview.clear();
        crate::preview_images::replace(&mut t.image, None, cx);
        t.media = None;
        t.session.begin(Lane::Preview);
        let (query, _) = t.session.begin(Lane::Query);
        t.query_generation = query.generation;
        t.revoke_memory_restore(false,"search-replaced");
        if t.options.query.is_some() {
            t.directory_ticket = None;
            self.reload(self.active, cx);
        } else if was_search {
            t.directory_ticket = None;
            self.reload(self.active, cx);
        } else {
            self.apply_options(cx);
        }
    }
    fn scope(&mut self, scope: SearchScope, cx: &mut Context<Self>) {
        if !self.is_primary { return; }
        if self.tabs[self.active].kind == TabKind::Search {
            let path = self.tabs[self.active].session.directory.clone();
            let scope = match scope { SearchScope::Directory => fm_settings::SearchScope::Directory,
                SearchScope::Subtree => fm_settings::SearchScope::Subtree, SearchScope::Global => fm_settings::SearchScope::Global };
            self.active_search_panel(cx).update(cx, |panel, cx| panel.context(scope, &path, cx));
            return;
        }
        if self.is_primary && self.tabs[self.active].kind == TabKind::Directory {
            let path = self.tabs[self.active].session.directory.clone();
            let preference_scope = match scope {
                SearchScope::Directory => fm_settings::SearchScope::Directory,
                SearchScope::Subtree => fm_settings::SearchScope::Subtree,
                SearchScope::Global => fm_settings::SearchScope::Global,
            };
            // Local scopes preview in place. Opening a global tab remains explicit.
            self.search_panel.update(cx, |panel, cx| panel.context(preference_scope, &path, cx));
            self.stash_search_draft(cx);
            cx.notify();
            return;
        }

        // Non-search surfaces do not acquire a query by changing an editor scope.
    }

    fn recursive_view(&self) -> bool {
        let t = &self.tabs[self.active];
        t.kind == TabKind::Directory && t.navigation_frame.as_ref().map_or(t.recursive == Some(true), |frame| frame.recursive)
            && t.options.query.is_none() && t.options.search.is_none()
    }
    fn ordinary_view(&mut self, cx: &mut Context<Self>) -> bool {
        let t = &self.tabs[self.active];
        if t.kind != TabKind::Directory || t.options.query.is_some() || t.options.search.is_some() {
            self.tree_tools = false;
            cx.notify();
            return true;
        }
        if self.recursive_view() {
            let tab=&self.tabs[self.active];
            let parent=tab.primary.as_ref().and_then(|(_,file)|
                directory_click_intent::sibling_scope(&tab.session.directory,&file.path));
            if let Some(parent)=parent {
                let selected=tab.primary.as_ref().map(|(_,file)|file.clone());
                self.navigate_at(self.active,parent,cx);
                let tab=&mut self.tabs[self.active];
                tab.sibling_restore=tab.directory_ticket.zip(selected);
            } else if !self.request_expansion(None,Expansion::Collapse,cx) {return false;}
        }
        self.tabs[self.active].recursive = Some(false);
        self.tabs[self.active].initial_recursive_depth=None;
        self.tree_tools = false;
        self.persist_workspace(cx);
        record(serde_json::json!({"event":"directory_presentation","session":self.tabs[self.active].session.id,"recursive":false}));
        cx.notify();
        true
    }
    fn expand(&mut self, row: Option<RowId>, how: Expansion, cx: &mut Context<Self>) {
        self.request_expansion(row, how, cx);
    }
    fn request_expansion(&mut self, row: Option<RowId>, how: Expansion, cx: &mut Context<Self>) -> bool {
        if !self.directory_projection_current() { return false; }
        self.pending_tree_left234=None;
        let t = &mut self.tabs[self.active];
        if !t.memory_loaded { return false; }
        let Some(v) = &t.view else {
            return false;
        };
        let ticket = v.ticket;
        let disclosure_revision=v.revision;
        let row = row.unwrap_or(v.root);
        t.scan_progress.begin(v.memory_revision);
        record(serde_json::json!({"event":"directory_expand","ticket":ticket,"row":row,"how":how}));
        if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("ui_expand_requested",&t.session.directory,serde_json::json!({"ticket":ticket,"row":row,"how":how}));}
        t.initial_recursive_depth=None;
        t.task.cancel();
        t.task = Cancel::default();
        let (reply,completion)=std::sync::mpsc::sync_channel(1);
        if let Err(e) = t.send_directory_command(&self.directories.client, DirectoryCommand::ExpandObserved {
            ticket,
            row,
            how,
            cancel: t.task.clone(),
            reply,
        }, cx) {
            t.tree_disclosure=Default::default();
            t.preview = e.into();
            cx.notify();
            return false;
        }
        interaction_timing::expansion(ticket);
        t.tree_disclosure.queued(ticket,disclosure_revision,row,how!=Expansion::Collapse,t.task.clone(),completion);
        if how != Expansion::Collapse && t.kind == TabKind::Directory
            && t.options.query.is_none() && t.options.search.is_none() {
            t.recursive = Some(true);
            record(serde_json::json!({"event":"directory_presentation","session":t.session.id,"recursive":true}));
            self.persist_workspace(cx);
        }
        cx.notify();
        true
    }
    fn expand_depth(&mut self, cx: &mut Context<Self>) {
        match self.depth_input.read(cx).buffer.text.trim().parse::<u16>() {
            Ok(depth) if depth > 0 => {
                self.tabs[self.active].depth = depth;
                self.expand(None, Expansion::Depth(depth), cx);
            }
            _ => {
                self.tabs[self.active].preview = UiText::message("展开层数请输入 1–65535");
                cx.notify();
            }
        }
    }
    fn flush_memory_anchors(&mut self,cx:&mut Context<Self>) {
        let client = &self.directories.client;
        let hwnd = self.native_handle;
        for tab in &mut self.tabs {
            #[cfg(feature="experimental-compact-index")]
            let scoped=compact_owner::is_present(cx);
            #[cfg(feature="experimental-compact-index")]
            let pane=tab.experimental.as_ref().filter(|p|!p.busy()).map(|p|p.pane);
            #[cfg(feature="experimental-compact-index")]
            let owned=if scoped{pane.is_some()&&tab.directory_ticket.is_some_and(|t|tab.session.accepts(t))}else{client.owns_session(tab.session.id)};
            #[cfg(not(feature="experimental-compact-index"))]
            let owned=client.owns_session(tab.session.id);
            if tab.kind == TabKind::Directory && owned
                && tab.root_file.is_some()
                && tab.view.as_ref().is_some_and(|view| view.root_file == tab.root_file) {
                tab.flush_live_anchor(hwnd, "memory", |command| {
                    #[cfg(feature="experimental-compact-index")]
                    if scoped{return pane_dispatch::send(pane.ok_or("experimental anchor pane not admitted")?,command,cx)}
                    client.send(command)
                });
            }
        }
    }
    fn request_range(&mut self, range: std::ops::Range<usize>, cx: &mut Context<Self>) {
        // Never request pages/anchors from a retained projection's obsolete ticket.
        if !self.directory_projection_current() { return; }
        let client = &self.directories.client;
        let t = &mut self.tabs[self.active];
        #[cfg(feature="experimental-compact-index")]
        let scoped=compact_owner::is_present(cx);
        #[cfg(feature="experimental-compact-index")]
        let pane=t.experimental.as_ref().filter(|p|!p.busy()).map(|p|p.pane);
        t.flush_live_anchor(self.native_handle, "viewport", |command| {
            #[cfg(feature="experimental-compact-index")]
            if scoped{return pane_dispatch::send(pane.ok_or("experimental anchor pane not admitted")?,command,cx)}
            client.send(command)
        });
        let Some(v) = &t.view else { return; };
        for start in range {
            if (!t.cache.contains_key(&start)||!t.selection_fresh.contains(&start))
                && !t
                    .pending_pages
                    .iter()
                    .any(|p| start >= *p && start < *p + DIRECTORY_PAGE)
                && t.pending_pages.len() < DIRECTORY_UI_PAGES
            {
                if fm_contracts::directory_timing::enabled(){fm_contracts::directory_timing::emit("ui_page_requested",&t.session.directory,serde_json::json!({"ticket":v.ticket,"start":start}));}
                match t.send_directory_command(&self.directories.client, DirectoryCommand::Page {
                    ticket: v.ticket,
                    revision: v.revision,
                    start,
                }, cx) {
                    Ok(()) => {
                        if t.pending_pages.is_empty() {
                            t.pending_pages_since = Some(Instant::now());
                        }
                        t.pending_pages.insert(start);
                    }
                    Err(e) => {
                        t.preview = e.into();
                    }
                }
            }
        }
        directory_marquee::feedback::commit_fresh_rows(&mut t.selection_fresh,false,
            directory_marquee::feedback::fresh_window(t.top,DIRECTORY_PAGE,DIRECTORY_UI_PAGES),
            std::iter::empty(),|index|t.cache.contains_key(&index));
    }
    fn scrollbar_content(&self, source: ListScrollSource, cx: &App) -> Option<f32> {
        let tab = &self.tabs[self.active];
        match source {
            ListScrollSource::Body {session, ticket, view} => {
                let body = self.body_results(cx)?;
                let state = body.read(cx);
                if body.entity_id() != view || tab.session.id != session || state.ticket() != ticket {return None;}
                Some(state.scroll.total())
            }
            ListScrollSource::Directory {owner, ..} => {
                let view = tab.view.as_ref()?;
                owner.accepts(tab.session.id, view, tab.directory_projection_current())
                    .then_some(tab.geometry.bands(view.rows) as f32 * tab.geometry.band_height)
            }
            ListScrollSource::Recycle {session, ticket} => {
                if tab.kind != TabKind::Recycle || tab.session.id != session {return None;}
                let hub = self.operations.read(cx);
                let page = hub.recycle.page(session).filter(|p| p.ticket == Some(ticket))?;
                Some(page.entries.len() as f32 * views::presentation::main_details_theme(self.theme.read(cx)).row_height)
            }
        }
    }
    fn drag_scroll(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let Some(drag) = self.scroll_drag else {return;};
        let Some(content) = self.scrollbar_content(drag.source, cx) else {self.scroll_drag = None; return;};
        let base = self.scroll_source_handle(Some(drag.source),cx);
        let current_bounds = base.bounds();
        let bounds = if current_bounds.size.height > px(0.) { current_bounds } else { drag.bounds };
        let geometry = scrollbar::Geometry::new(f32::from(bounds.size.height), content);
        let scroll = scroll_drag::offset(f32::from(bounds.size.height), content,
            f32::from(y - bounds.top()), drag.grab_fraction);
        base.set_offset(point(base.offset().x, px(-scroll)));
        match drag.source {
            ListScrollSource::Body {..} => {},
            ListScrollSource::Directory {owner, revision} => record(serde_json::json!({"event":"scrollbar_drag","ticket":owner.ticket,"revision":revision,"current_revision":self.tabs[self.active].view.as_ref().map(|view|view.revision),"offset":scroll,"max":geometry.max_scroll})),
            ListScrollSource::Recycle {ticket, ..} => record(serde_json::json!({"event":"recycle_scrollbar_drag","ticket":ticket,"offset":scroll,"max":geometry.max_scroll})),
        }
        cx.notify();
    }
    fn list_scrollbar(
        &mut self,
        count: usize,
        theme: &ThemeSnapshot,
        frame: &semantic::Frame,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> semantic::Semantic {
        let tab = &self.tabs[self.active];
        let source = tab.view.as_ref().map(|v| ListScrollSource::Directory {
            owner: scroll_drag::DirectoryOwner::capture(tab.session.id, v), revision: v.revision,
        });
        let pending = tab.navigation_frame.is_some();
        self.list_scrollbar_for(count, tab.geometry, source, theme, frame, Some(w), cx).disabled(pending)
    }
    pub(crate) fn list_scrollbar_for(&mut self, count: usize, view_geometry: views::Geometry,
        source: Option<ListScrollSource>, theme: &ThemeSnapshot, frame: &semantic::Frame,
        _w: Option<&mut Window>, cx: &mut Context<Self>) -> semantic::Semantic {
        let bounds = std::rc::Rc::new(std::cell::RefCell::new(Bounds::<Pixels>::default()));
        let layout_bounds = bounds.clone();
        let press_bounds = bounds.clone();
        let base = self.scroll_source_handle(source,cx);
        let paint_base = base.clone();
        let capture_owner = cx.weak_entity();
        let dragging = self.scroll_drag.is_some();
        let skin = theme.clone();
        let bar = div()
            .relative()
            .id("directory-scrollbar")
            .w(px(12.))
            .h_full()
            .flex_shrink_0()
            .child(
                canvas(
                    move |b, _, _| {
                        *layout_bounds.borrow_mut() = b;
                    },
                    move |b, _, w, cx| {
                        // Keep the admitted rail gesture ahead of row/child bubble
                        // handlers, including after a render replaces visible rows.
                        let owner = capture_owner.clone();
                        w.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                            if phase != DispatchPhase::Capture { return; }
                            if owner.update(cx, |s, cx| {
                                if s.scroll_drag.is_none() { return false; }
                                if e.pressed_button == Some(MouseButton::Left) {
                                    s.drag_scroll(e.position.y, cx);
                                } else { s.scroll_drag = None; cx.notify(); }
                                true
                            }).unwrap_or(false) { cx.stop_propagation(); }
                        });
                        let owner = capture_owner.clone();
                        w.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                                let _ = owner.update(cx, |s, cx| {
                                    if s.scroll_drag.take().is_some() { cx.notify(); }
                                });
                            }
                        });
                        let geometry = scrollbar::Geometry::new(
                            f32::from(b.size.height),
                            paint_base.content_height(view_geometry.bands(count) as f32 * view_geometry.band_height),
                        );
                        if geometry.max_scroll <= 0. { return; }
                        let top = geometry.thumb_top(-f32::from(paint_base.offset().y));
                        let thumb_width=scrollbar::animated_width("directory-rail-width",b,dragging,skin.animation_ms,skin.reduce_motion,w).min(f32::from(b.size.width));
                        let alpha=scrollbar::opacity("directory-rail-fade",b,f32::from(paint_base.offset().y),geometry.max_scroll,dragging,skin.reduce_motion,w,cx);
                        w.paint_quad(fill(b, scrollbar::ink(skin.raised,alpha)));
                        w.paint_quad(
                            fill(
                                Bounds::new(
                                    point(b.left() + (b.size.width-px(thumb_width))/2., b.top() + px(top)),
                                    size(px(thumb_width), px(geometry.thumb)),
                                ),
                                scrollbar::ink(skin.muted,alpha),
                            )
                            .corner_radii(px(skin.radius.min(thumb_width*0.5))),
                        );
                    },
                )
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    let Some(source) = source else {return;};
                    let Some(content) = s.scrollbar_content(source, cx) else {return;};
                    let b = *press_bounds.borrow();
                    let geometry = scrollbar::Geometry::new(f32::from(b.size.height), content);
                    let position = f32::from(e.position.y - b.top());
                    let grab_fraction = scroll_drag::grab_fraction(geometry,
                        -f32::from(base.offset().y), position);
                    if !matches!(source,ListScrollSource::Body{..}) {s.tabs[s.active].take_viewport_control("vertical-scrollbar");}
                    s.scroll_drag = Some(ScrollDrag {
                        source,
                        bounds: b,
                        grab_fraction,
                    });
                    s.drag_scroll(e.position.y, cx);
                    w.focus(&s.focus);
                    cx.stop_propagation();
                }),
            );
        semantic::element(
            bar,
            35,
            1,
            fm_platform_windows::accessibility::Role::ScrollBar,
            fm_settings::localization::tr(if matches!(source, Some(ListScrollSource::Recycle {..})) {
                "回收站滚动条"
            } else { "文件列表滚动条" }),
            None,
            None,
            frame,
        )
    }
    fn select(
        &mut self,
        index: usize,
        modifiers: Modifiers,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_model(index, modifiers, cx);
        w.focus(&self.focus);
    }
    fn modified_folder_click(&mut self,index:usize,modifiers:Modifiers,cx:&mut Context<Self>)->bool {
        let Some(row)=self.row(index).cloned() else {return false;};
        let tab=&self.tabs[self.active];
        if tab.kind!=TabKind::Directory || tab.sleeping || tab.unavailable || !row.available || !row.entry.is_dir || row.entry.is_link {return false;}
        let Some(depth)=self.preferences.read(cx).prefs.recursive_click.depth_for(
            modifiers.control,modifiers.shift,modifiers.alt,modifiers.platform) else{return false;};
        self.item_interaction.cancel_context();self.cancel_inline_rename("recursive-modifier",false,cx);
        self.expand(Some(row.id),if depth==0{Expansion::All}else{Expansion::Depth(depth)},cx);true
    }
    fn select_model(&mut self, index: usize, modifiers: Modifiers, cx: &mut Context<Self>) {
        self.tabs[self.active].click_intent=None;
        self.tabs[self.active].sibling_restore=None;self.tabs[self.active].sibling_restore_ack=None;self.tabs[self.active].sibling_restore_wait_view=false;
        self.pending_tree_left234=None;
        if !self.directory_projection_current() { return; }
        let Some(row) = self.row(index).cloned() else {
            return;
        };
        self.cancel_inline_rename("selection", false, cx);
        self.workspace_policy.cancel_rename();
        self.tabs[self.active].defer_restored_media = false;
        if self.modified_folder_click(index,modifiers,cx) {return;}
        let selection = if modifiers.shift {
            SelectionCommand::RangeFrom {
                anchor: self.tabs[self.active].anchor.unwrap_or(row.id),
                end: index,
                additive: modifiers.control,
            }
        } else {
            SelectionCommand::One {
                row: row.id,
                toggle: modifiers.control,
            }
        };
        self.commit_row_selection(row.id, row.entry, selection, cx);
    }
    fn commit_row_selection(
        &mut self,
        row: RowId,
        entry: Entry,
        selection: SelectionCommand,
        cx: &mut Context<Self>,
    ) {
        self.selection_intent_started();
        self.accessibility_epoch += 1;
        let tab = &mut self.tabs[self.active];
        let Some(view) = &tab.view else { return; };
        let keep_anchor = matches!(selection, SelectionCommand::RangeFrom { .. });
        let stable = tab.kind == TabKind::Directory && tab.options.query.is_none()
            && tab.options.search.is_none() && matches!(selection, SelectionCommand::One { toggle: false, .. })
            && entry.file.id.volume != 0 && entry.file.id.object != 0;
        let command = if stable {
            let (reply, receive) = std::sync::mpsc::sync_channel(1);
            tab.click_intent = Some(directory_click_intent::Pending::new(
                view.ticket, view.query_generation, row, entry.clone(), tab.provisional_epoch, receive,
            ));
            DirectoryCommand::SelectVisibleRow {
                ticket: view.ticket, query_generation: view.query_generation, row, expected: entry.file.clone(),
                provisional_epoch: tab.provisional_epoch, reply,
            }
        } else {
            DirectoryCommand::Select { ticket: view.ticket, revision: view.revision, selection, primary: Some(row) }
        };
        if let Err(error) = tab.send_directory_command(&self.directories.client, command, cx) {
            tab.click_intent = None;
            tab.preview = error.into();
            return;
        }
        tab.note_memory_selection_queued();
        tab.selection_fresh.clear();
        tab.keep_anchor = keep_anchor;
        if !keep_anchor {
            tab.anchor = Some(row);
        }
        tab.primary = Some((row, entry.file.clone()));
        tab.panes.inspector_entry = Some(entry);
        cx.notify();
    }
    fn operation_error(&self, message: String, cx: &mut Context<Self>) {
        diagnostics::append(diagnostics::Log::Runtime, &message);
        self.operations.update(cx, |h, cx| {
            h.message = message;
            cx.notify();
        });
    }
    fn operation_notice(&self, message: String, cx: &mut Context<Self>) {
        self.operations.update(cx, |h, cx| {
            h.message = message;
            cx.notify();
        });
    }
    fn capture_action(&mut self, action: CapturedAction, cx: &mut Context<Self>) {
        let recycle_id = match &action { CapturedAction::Execute(r) if matches!(r.command, FileCommand::Recycle) => Some(r.captured.id), _ => None };
        if let Some(id)=recycle_id {
            self.operations.update(cx,|hub,cx|{hub.delete_feedback.preflight(id);cx.notify();});
        }
        self.capture_action_inner(action, cx);
        if let Some(id)=recycle_id {
            if !self.pending_operations.contains_key(&id) {
                self.operations.update(cx,|hub,cx|{hub.delete_feedback.error(id,hub.message.clone());cx.notify();});
            }
        }
    }
    fn directory_capture_command(&self, view: &ViewSummary, request: u64, one: Option<RowId>) -> DirectoryCommand {
        let reply = self.directories.reply.clone();
        if one.is_some() {
            DirectoryCommand::Capture { ticket: view.ticket, revision: view.revision, request, one, reply }
        } else {
            DirectoryCommand::CaptureSelection {
                ticket: view.ticket, revision: view.revision,
                expected_selection_revision: view.selection_revision, request, one, reply,
            }
        }
    }
    fn capture_action_inner(&mut self, action: CapturedAction, cx: &mut Context<Self>) {
        if let CapturedAction::Clipboard(cut) = action {
            self.capture_file_clipboard(cut, cx);
            return;
        }
        let recycle = matches!(&action,CapturedAction::Execute(r) if matches!(r.command, FileCommand::Recycle));
        if !self.directory_projection_current() {
            if recycle { self.operation_error(fm_settings::localization::tr("列表尚未就绪，未移到回收站").into(),cx); }
            else if matches!(&action, CapturedAction::Execute(_)) {
                self.operation_error(fm_settings::localization::tr("当前目录尚未就绪").into(), cx);
            }
            return;
        }
        if self.selection_intent_pending() {
            self.operation_error(fm_settings::localization::tr("operation.selection_pending").into(),cx);
            return;
        }
        if self.pending_operations.len() >= 4 {
            self.operation_error(fm_settings::localization::tr("选择捕获队列已满").into(), cx);
            return;
        }
        let Some(view) = &self.tabs[self.active].view else {
            if recycle {self.operation_error(fm_settings::localization::tr("列表尚未就绪，未移到回收站").into(),cx);}
            return;
        };
        let request = match &action {
            CapturedAction::Execute(r) => r.captured.id,
            CapturedAction::System(r, _, _) => r.id,
            CapturedAction::NativeDrag(_) => next(),
            _ => next(),
        };
        let bound_open=match &action {
            CapturedAction::System(request,Some(row),_) if request.command==SystemCommand::Open && view.cache_epoch!=0 =>
                self.tabs[self.active].cache.values().find(|r|r.id==*row && r.available && r.entry.is_dir && !r.entry.is_link)
                    .filter(|r|r.entry.file.id.volume!=0 && r.entry.file.id.object!=0).map(|r|(*row,r.entry.clone())),
            _=>None,
        };
        let bound_open_capture=bound_open.is_some();
        let command=if let Some((row,expected))=bound_open {
            DirectoryCommand::CaptureOpenDirectory {ticket:view.ticket,revision:view.revision,
                query_generation:view.query_generation,request,row,expected,reply:self.directories.reply.clone()}
        } else {
            self.directory_capture_command(view, request, match &action {
                CapturedAction::System(_, one, _) => *one,
                _ => None,
            })
        };
        if fm_contracts::directory_timing::enabled() {fm_contracts::directory_timing::emit("ui_capture_queued",std::path::Path::new(""),serde_json::json!({"ticket":view.ticket,"request":request,"bound_open":bound_open_capture}));}
        match self.send_directory_command(command, cx) {
            Ok(()) => {
                if let CapturedAction::System(r, _, _) = &action {
                    if r.command == SystemCommand::Open {
                        self.operations.update(cx, |h, _| h.navigation_intents.begin(r.session, r.id));
                    }
                }
                self.pending_operations.insert(request, action);
                // A request can land just after an idle (250 ms) maintenance
                // wait begins. Arm the normal active cadence for all routes,
                // including search providers without a capture notifier.
                self.directories.wake_handle().notify();
                if recycle { self.operations.update(cx, |hub,cx| {
                    if !hub.busy {
                        hub.message=fm_settings::localization::tr("正在核对选择，尚未移到回收站").into();
                        hub.terminal_message=None;
                        cx.notify();
                    }
                }); }
            }
            Err(e) => self.operation_error(e, cx),
        }
    }
    fn system_command(
        &mut self,
        command: SystemCommand,
        origin: CommandOrigin,
        one: Option<RowId>,
        cx: &mut Context<Self>,
    ) {
        // Re-capture before choosing a real single-item Shell sheet or multi-item summary.
        if command == SystemCommand::Properties {
            self.request_properties(one,cx);return;
        }
        let origin = if self.accessibility_dispatch {
            CommandOrigin::Accessibility
        } else {
            origin
        };
        let request = SystemRequest {
            schema: SYSTEM_COMMAND_SCHEMA,
            id: next(),
            origin,
            session: self.tabs[self.active].session.id,
            command,
            files: Vec::new(),
        };
        self.menu = false;
        let usage = (command == SystemCommand::Open).then(|| self.search_open_context(cx)).flatten();
        self.capture_action(CapturedAction::System(request, one, usage), cx);
        cx.notify();
    }
    fn selected_command(
        &mut self,
        command: FileCommand,
        origin: CommandOrigin,
        cx: &mut Context<Self>,
    ) {
        let target = if matches!(
            command,
            FileCommand::Rename { .. } | FileCommand::BatchRename { .. }
        ) {
            self.tabs[self.active]
                .primary
                .as_ref()
                .and_then(|(_, f)| f.path.parent())
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| self.tabs[self.active].session.directory.clone())
        } else {
            self.tabs[self.active].session.directory.clone()
        };
        let origin = if self.accessibility_dispatch {
            CommandOrigin::Accessibility
        } else {
            origin
        };
        let id=next();
        let is_recycle=matches!(command, FileCommand::Recycle);
        match Runtime::capture(id, origin, OperationKind::Copy, vec![], &target) {
            Ok(captured) => self.capture_action(
                CapturedAction::Execute(FileRequest {
                    schema: OPERATION_SCHEMA,
                    captured,
                    command,
                }),
                cx,
            ),
            Err(e) => {
                if is_recycle {self.operations.update(cx,|hub,cx|{hub.delete_feedback.error(id,e.clone());cx.notify();});}
                self.operation_error(e,cx);
            }
        }
    }
    fn new_item(&mut self, directory: bool, cx: &mut Context<Self>) {
        self.new_file_format(if directory { NewFileFormat::Folder } else { NewFileFormat::Txt }, cx);
    }
    fn submit_name(&mut self, cx: &mut Context<Self>) {
        if let Some((operation,capture))=&self.functionality.reference_rename {
            if self.naming.as_ref().is_some_and(|request|request.captured.id==*operation)
                && !self.reference_capture_matches(capture,cx) {
                self.naming=None;self.functionality.reference_rename=None;
                self.operation_error(fm_settings::localization::tr("引用已变化，重命名未执行；请重新打开目标菜单").into(),cx);return;
            }
        }
        if self.workspace_policy.inline_rename.is_some() {
            let name = self.name_input.read(cx).buffer.text.clone();
            if self.naming.as_ref().and_then(|request| request.captured.sources.first())
                .and_then(|file| file.path.file_name()).is_some_and(|current| current == name.as_str()) {
                self.cancel_inline_rename("unchanged", true, cx);
                return;
            }
            record(serde_json::json!({"event":"inline_rename_submit","row":self.tabs[self.active].primary.as_ref().map(|(id,_)|*id),"scroll":[f32::from(self.tabs[self.active].scroll.0.borrow().base_handle.offset().y),f32::from(self.tabs[self.active].horizontal.offset().x)]}));
        }
        if self.validate_new_file_submission(cx).is_err() {
            cx.notify();
            return;
        }
        if let Some(mut request) = self.naming.take() {
            let name = self.name_input.read(cx).buffer.text.clone();
            let pending_focus = (self.workspace_policy.inline_create.is_some()
                || self.workspace_policy.inline_rename.is_some()).then(|| {
                directory_focus::OperationFocus::capture(&self.tabs[self.active], &request, &name)
            }).flatten();
            self.workspace_policy.cancel_rename();
            self.workspace_policy.pending_operation_focus = pending_focus;
            self.name_input.update(cx, |input, _| {
                input.role = input::InputRole::Standard;
                input.inline_name_size = None;
            });
            match &mut request.command {
                FileCommand::Rename { name: current }
                | FileCommand::Create { name: current, .. }
                | FileCommand::CreateFromTemplate { name: current, .. } => *current = name,
                _ => return,
            };
            self.operations.update(cx, |h, cx| h.request(request, cx));
            self.restore_list_focus = true;
            cx.notify();
        }
    }
    fn paste_files(&mut self, cx: &mut Context<Self>) {
        self.waiting_file_paste = None;
        self.paste_files_sequence(None, 0, cx);
    }
    fn ready_paste_target(&self, cx: &App) -> Option<(LocatedFile, Ticket)> {
        // Open is asynchronous: its capture and native validation can still be
        // pending while session.directory names the previous folder. Never
        // silently dispatch a transfer to that stale destination.
        let tab = &self.tabs[self.active];
        let hub = self.operations.read(cx);
        let capture_pending = self.pending_operations.values().any(|action|
            matches!(action, CapturedAction::System(request, _, _)
                if request.command == SystemCommand::Open && request.session == tab.session.id));
        crate::paste_destination::ready_target(
            &tab.session.directory,
            tab.kind == TabKind::Directory && tab.directory_projection_current(),
            capture_pending || hub.navigation_intents.blocked(tab.session.id),
            hub.system_cancellations.values().any(|(session, _)| *session == tab.session.id),
            hub.system_navigations.iter().any(|(_, session, _, _)| *session == tab.session.id),
        ).and_then(|path| {
            let view = tab.view.as_ref()?;
            let root = view.root_file.as_ref().filter(|root| root.path == path)?;
            Some((root.clone(), view.ticket))
        })
    }
    fn paste_files_sequence(&mut self, expected_sequence: Option<u32>, attempt: usize, cx: &mut Context<Self>) {
        let target = self.ready_paste_target(cx);
        let Some((target, ticket)) = target else {
            self.operation_error(fm_settings::localization::tr("当前目录尚未就绪").into(), cx);
            return;
        };
        use clipboard_transfer::PasteTarget;
        if expected_sequence.is_none() && attempt == 0 {
            if self.wait_for_file_clipboard(PasteTarget::Local(target.clone(), ticket), cx) { return; }
            if self.paste_remote_selection(&target, cx) { return; }
        }
        let sequence = fm_platform_windows::file_clipboard::sequence();
        use fm_platform_windows::file_clipboard::DirectoryPaste;
        let clipboard = match fm_platform_windows::file_clipboard::read_for_paste(self.native_handle) {
            Ok(Some(DirectoryPaste::Files(files))) if expected_sequence.is_none_or(|expected| expected == files.sequence) => files,
            Ok(Some(content)) if expected_sequence.is_none() => {
                self.create_from_clipboard(&target.path, content, cx);
                return;
            }
            Ok(_) => {
                self.operation_error(fm_settings::localization::tr("context.reason.clipboard").into(), cx);
                return;
            }
            Err(e) => {
                self.retry_clipboard_read(PasteTarget::Local(target, ticket), expected_sequence, sequence, attempt, e, cx);
                return;
            }
        };
        let own = self
            .operations
            .read(cx)
            .clipboard
            .as_ref()
            .filter(|published| published.sequence == clipboard.sequence && published.is_cut() == clipboard.cut
                && published.files.iter().map(|file| &file.path).eq(clipboard.paths.iter()))
            .map(|published| published.files.clone());
        let files = match own {
            Some(files) => Ok(files),
            None => clipboard
                .paths
                .iter()
                .map(|p| fm_platform_windows::locate(p))
                .collect::<Result<Vec<_>, _>>(),
        };
        let files = match files {
            Ok(files) => files,
            Err(e) => {
                self.operation_error(e.to_string(), cx);
                return;
            }
        };
        let kind = if clipboard.cut {
            OperationKind::Move
        } else {
            OperationKind::Copy
        };
        match Runtime::capture(next(), CommandOrigin::Keyboard, kind, files, &target.path) {
            Ok(intent) if intent.target == target => {
                let id = intent.id;
                self.operations.update(cx, |h, cx| {
                    if h.admit_file_request(intent.into(), None, cx) && clipboard.cut {
                        h.cut_paste = Some((id, clipboard.sequence, self.native_handle));
                    }
                });
            }
            Ok(_) => self.operation_error(fm_settings::localization::tr("目标文件夹已变化，请重新粘贴").into(), cx),
            Err(e) => self.operation_error(e, cx),
        }
    }
    fn key_selection(&mut self, key: &str, modifiers: Modifiers, cx: &mut Context<Self>) {
        self.pending_tree_left234=None;
        if !self.is_primary && self.quick_folder.content.mode==fm_settings::search_preferences::GlobalSearchMode::Text {return;}
        if self.is_primary && !self.directory_projection_current() { return; }
        let t = &mut self.tabs[self.active];
        let Some(v) = &t.view else {
            return;
        };
        if v.rows == 0 {
            return;
        }
        if !self.is_primary && (v.ticket.session != t.session.id
            || v.query_generation != t.query_generation
            || !matches!(t.session.state, LoadState::Complete | LoadState::Empty | LoadState::Partial(_)))
        {
            return;
        }
        let geometry = if self.is_primary { t.geometry } else {
            views::Geometry::new(views::LayoutKind::Details, 620., 60., 13., 8., 32., 100)
        };
        let viewport = t.scroll.0.borrow().base_handle.bounds().size.height;
        let page = if self.is_primary { geometry.page_bands(f32::from(viewport)) }
            else { self.search_panel.read(cx).quick_page_rows(cx) };
        let quick_order = self.search_panel.read(cx).quick_actor_order();
        let quick_order = (!self.is_primary && !quick_order.is_empty()).then_some(quick_order);
        let index = if let Some(order) = quick_order {
            let current = v.primary_index.and_then(|index| order.iter().position(|&i| i == index));
            views::navigation::destination(key, current, order.len(), 1, page).map(|i| order[i])
        } else {
            views::navigation::in_geometry(key, v.primary_index,
                if self.is_primary { v.rows } else { v.rows.min(50) }, geometry, page)
        };
        let Some(index) = index else {
            return;
        };
        let selection = if modifiers.shift {
            if let Some(anchor) = t.anchor {
                quick_order.and_then(|order| {
                    let from = order.iter().position(|i| t.cache.get(i).is_some_and(|row| row.id == anchor))?;
                    let to = order.iter().position(|&i| i == index)?;
                    Some(SelectionCommand::Indices {
                        indices: order[from.min(to)..=from.max(to)].to_vec(),
                        mode: if modifiers.control { fm_contracts::SelectionMode::Add }
                            else { fm_contracts::SelectionMode::Replace },
                        expected_selection_revision: v.selection_revision,
                    })
                }).unwrap_or(SelectionCommand::RangeFrom { anchor, end: index, additive: modifiers.control })
            } else {
                SelectionCommand::Index {
                    index,
                    toggle: false,
                }
            }
        } else {
            SelectionCommand::Index {
                index,
                toggle: modifiers.control,
            }
        };
        self.directory_marquee.selection_intent();
        t.source_intent.cancel();t.source_intent=Cancel::default();
        t.click_intent=None;t.sibling_restore=None;t.sibling_restore_ack=None;t.sibling_restore_wait_view=false;
        t.keep_anchor = modifiers.shift;
        let navigation_ticket = v.ticket;
        let navigation_query_generation = v.query_generation;
        let primary = if matches!(selection, SelectionCommand::Indices { .. }) {
            t.cache.get(&index).map(|row| row.id)
        } else { None };
        if let Err(e) = t.send_directory_command(&self.directories.client, DirectoryCommand::Select {
            ticket: v.ticket,
            revision: v.revision,
            selection,
            primary,
        }, cx) {
            t.preview = e.into();
        } else {
            t.note_memory_selection_queued();
            t.selection_fresh.clear();
            if !self.is_primary {
                self.search_panel.update(cx, |p, cx| p.navigate_result(navigation_ticket, navigation_query_generation, index, cx));
            }
            // Keyboard navigation can unmount the previously focused virtual row.
            // Keep subsequent shortcuts on the stable list focus without moving its scroll.
            if self.is_primary {
                self.restore_list_focus = true;
            }
            self.reveal_view_source(index);
        }
        cx.notify();
    }
    fn selected_operation(
        &mut self,
        kind: OperationKind,
        origin: CommandOrigin,
        cx: &mut Context<Self>,
    ) {
        if !self.directory_projection_current(){
            self.operation_error("Directory view is still being confirmed; no operation was started".into(),cx);return;
        }
        if self.selection_intent_pending() {self.operation_error(fm_settings::localization::tr("operation.selection_pending").into(),cx);return;}
        let t = &self.tabs[self.active];
        let Some(v) = &t.view else {
            return;
        };
        let drag = FileDrag {
            preview:Default::default(),native_press:Default::default(),
            destination: Default::default(),
            source:FileDragSource::Directory {
                client:self.directory_capture_port(v.ticket,cx),ticket:v.ticket,revision:v.revision,selection_revision:v.selection_revision,
                one:None,
            },
            claim:self.directory_source_claim(),
            count: v.selected,
            icons:self.directory_drag_icons(None),
            theme: self.theme.clone(),
        };
        if !self.operations.read(cx).user_operations {
            self.drag_operation(&drag, self.target.clone(), kind, origin, cx);
            return;
        }
        if self.operation_target_picker.is_some() || self.session_closing.is_some() || self.operations.read(cx).busy {
            self.operation_error(fm_settings::localization::tr("请先完成当前操作或目标选择").into(), cx); return;
        }
        if drag.count == 0 { return; }
        let session = self.tabs[self.active].session.id;
        let owner = self.native_handle;
        let response = crate::file_dialog::prompt_for_paths(PathPromptOptions {
            files: false, directories: true, multiple: false,
            prompt: Some(fm_settings::localization::tr("选择操作目标文件夹").into()),
        }, cx);
        self.operation_target_picker = Some(cx.spawn(async move |host, cx| {
            let response = response.await;
            let _ = host.update(cx, |host, cx| {
                host.operation_target_picker = None;
                if host.session_closing.is_some() || host.native_handle != owner
                    || host.tabs.get(host.active).is_none_or(|tab| tab.session.id != session) { return; }
                match response {
                    Ok(Ok(Some(paths))) if paths.len() == 1 => {
                        // FileDrag retains the pre-dialog actor ticket/revision and a one-shot claim.
                        // Selection/navigation changes are rejected by the original capture path.
                        host.drag_operation(&drag, paths[0].clone(), kind, origin, cx);
                    }
                    Ok(Ok(None)) => {},
                    _ => host.operation_error(fm_settings::localization::tr("目标选择未完成，未启动文件操作").into(), cx),
                }
                cx.notify();
            });
        }));
    }
    fn drag_operation(
        &mut self,
        source: &FileDrag,
        target: PathBuf,
        kind: OperationKind,
        origin: CommandOrigin,
        cx: &mut Context<Self>,
    ) {
        self.drag_operation_checked(source, target, None, kind, origin, cx);
    }
    fn drop_files_checked(
        &mut self, source: &FileDrag, target: PathBuf, expected: Option<FileId>,
        modifiers: Modifiers, origin: CommandOrigin, cx: &mut Context<Self>,
    ) {
        self.drop_directory_internal(source,target,expected,modifiers,origin,None,cx);
    }
    fn drag_operation_checked(
        &mut self,
        source: &FileDrag,
        target: PathBuf,
        expected: Option<FileId>,
        kind: OperationKind,
        origin: CommandOrigin,
        cx: &mut Context<Self>,
    ) {
        if matches!(&source.source,FileDragSource::Space(_)) {
            self.drop_directory_internal(source,target,expected,Modifiers{control:kind==OperationKind::Copy,shift:kind==OperationKind::Move,..Default::default()},origin,None,cx);
            return;
        }
        if !source.claim.valid(){self.operation_error("Selection changed before drag handoff; no operation was started".into(),cx);return;}
        if !source.claim.take(){return;}
        if let FileDragSource::Collection(reference)=&source.source {
            self.drop_collection_files(reference,target,expected,kind,origin,cx);return;
        }
        let FileDragSource::Directory{client,ticket,revision,selection_revision,one}=&source.source else{return;};
        if self.pending_operations.len() >= 4 {
            return;
        }
        let origin = if self.accessibility_dispatch {
            CommandOrigin::Accessibility
        } else {
            origin
        };
        let request = next();
        match fm_application::file_drop::capture(request, origin, kind, vec![], &target, expected) {
            Ok(intent) => {
                // Captures the source projection and target object now. A changed source rejects.
                match client.send(DirectoryCommand::CaptureSelection {
                    ticket:*ticket,
                    revision:*revision,
                    expected_selection_revision:*selection_revision,
                    request,
                    one:*one,
                    reply: self.directories.reply.clone(),
                }) {
                    Ok(()) => {
                        self.pending_operations
                            .insert(request, CapturedAction::Execute(intent.into()));
                        self.pending_drag_claims.insert(request,source.claim.clone());
                        // A moved source row can disappear before Undo is pressed.
                        // Keep keyboard commands on the stable directory container.
                        self.restore_list_focus = true;
                        cx.notify();
                    }
                    Err(e) => self.operations.update(cx, |h, cx| {
                        h.message = e;
                        cx.notify();
                    }),
                }
            }
            Err(e) => self.operations.update(cx, |h, cx| {
                h.message = e;
                cx.notify();
            }),
        }
    }
    fn external_checked(
        &mut self, paths: &ExternalPaths, target: PathBuf, expected: Option<FileId>,
        origin: CommandOrigin, cx: &mut Context<Self>,
    ) {
        self.drop_directory_external(paths,target,expected,origin,None,cx);
    }
    fn cancel_active_operation(&mut self, cx: &mut Context<Self>) {
        // File-operation controls must leave the directory actor's capture token
        // live. Cancelling that independent task prevents the next selection
        // from being captured, even after the operation has reached its terminal.
        let session = self.tabs[self.active].session.id;
        self.operations.update(cx, |h, cx| {
            h.navigation_intents.cancel(session);
            h.runtime.cancel_operation();
            for (origin, cancel) in h.system_cancellations.values() {
                if *origin == session {
                    cancel.cancel();
                }
            }
            cx.notify();
        });
        self.restore_list_focus = true;
        cx.notify();
    }
    fn clear_focused_file_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let tab = &self.tabs[self.active];
        if !matches!(tab.kind, TabKind::Directory | TabKind::Search)
            || !tab.directory_projection_current()
            || tab.navigation_frame.is_some()
        {
            return false;
        }
        let Some(view) = tab.view.as_ref() else { return false; };
        if view.selected == 0 && !self.selection_intent_pending() {
            return false;
        }
        let command = DirectoryCommand::Select {
            ticket: view.ticket,
            revision: view.revision,
            selection: SelectionCommand::Clear,
            primary: None,
        };
        self.selection_intent_started();
        let tab = &mut self.tabs[self.active];
        match tab.send_directory_command(&self.directories.client, command, cx) {
            Ok(()) => {
                tab.anchor = None;
                tab.keep_anchor = false;
                tab.note_memory_selection_queued();
                tab.selection_fresh.clear();
                self.accessibility_epoch += 1;
                cx.notify();
            }
            Err(error) => self.operation_error(error, cx),
        }
        true
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.dismiss_operation_decision(cx) { return; }
        if self.waiting_file_paste.take().is_some() { return; }
        self.pending_tree_left234=None;
        self.cancel_native_drag_capture();
        if self.functionality.toolbar_inline_edit{self.close_toolbar_editor(cx);return;}
        if self.show_history{self.close_operation_details(None,cx);return;}
        if workspace_host::close_owner_operation_details(self, cx) { return; }
        if self.directory_marquee_cancel(cx) {return;}
        if self.cancel_inline_rename("escape", true, cx) { return; }
        if self.operations.read(cx).busy || self.operations.read(cx).system_pending > 0 {
            self.cancel_active_operation(cx);
            return;
        }
        self.cancel_collection_drop(cx);
        self.cancel_settings_delete(cx);
        let owner=cx.entity_id().as_u64();
        self.operations.update(cx,|h,cx|{
            if h.shell.controller.binding().is_some_and(|b|b.owner==owner) {
                h.shell.controller.close();cx.notify();
            }
        });
        self.close_file_context(cx);
        self.workspace_policy.cancel_rename();
        if self.tabs[self.active].kind == TabKind::Recycle {self.cancel_recycle(cx);return;}
        if matches!(self.tabs[self.active].kind, TabKind::Directory | TabKind::Search)
            && self.cancel_file_cut(cx) { return; }
        if self.clear_focused_file_selection(cx) {return;}
        // Decide before dispatch. Cancelling the page revokes its ticket and
        // would make a completed projection look obsolete to the shared path.
        let idle_directory = self.tabs[self.active].keep_listing_on_escape();
        let page_cancel = !idle_directory && self.tabs[self.active].kind == TabKind::Search;
        if page_cancel {
            self.search_page_event(search_ui::SearchPageEvent {
                session: self.tabs[self.active].session.id,
                action: search_ui::SearchPageAction::Search(search_ui::SearchEvent::Cancel),
            }, cx);
        }
        let t = &mut self.tabs[self.active];
        // Escape cancels a gesture, not the lifetime of an already loaded directory.
        // Keep the task token live for subsequent independently captured drags.
        if idle_directory {
            t.source_intent.cancel();
            t.source_intent = Cancel::default();
        } else {
            t.task.cancel();
        }
        t.session.cancel(Lane::Preview);
        if let Some(media) = &t.media {
            media.update(cx, |m, cx| m.deactivate(cx));
        }
        if !idle_directory {
            if !page_cancel && record_enabled() && t.options.query.is_some() {
                record(serde_json::json!({"event":"folder_search_cancelled","session":t.session.id,
                    "scope":format!("{:?}",t.search_scope),"generation":t.query_generation,"reason":"escape"}));
            }
            t.session.state = LoadState::Cancelled;
        }
        let navigating = t.navigation_frame.take().is_some();
        let pending_projection = t.directory_ticket.is_some_and(|ticket| t.view.as_ref().is_none_or(|view|
            view.ticket != ticket || (view.rows == 0 && matches!(view.state, LoadState::Loading | LoadState::Unknown))));
        let decision = directory_cancel_policy::decide(navigating,t.relocating,pending_projection,
            t.view.as_ref().map(|view|directory_cancel_policy::Snapshot {
                directory_page:t.kind==TabKind::Directory,rows:view.rows,cached_rows:t.cache.len(),
                directory:t.session.directory.as_path(),bound_root:t.root_file.as_ref(),view_root:view.root_file.as_ref(),
                query_generation:t.query_generation,view_query_generation:view.query_generation,
            }));
        if decision != directory_cancel_policy::Decision::KeepCurrent {
            // Revoke late RootBinding as well as actor delivery. Retained rows are
            // passive: no directory_ticket is restored or relabelled as current.
            t.retire_directory_generation();
            t.relocating = false;
            t.navigation_expected = None;
            t.pending_pages.clear();
            if decision == directory_cancel_policy::Decision::RetireClear {
                t.view = None;
                t.cache.clear();
                t.primary = None;
            }
        }
        let session = t.session.id;
        for tab in &mut self.tabs {if let Some(pending)=&mut tab.pending_tab_admission {
            if pending.source_session==session||pending.ticket.session==session {pending.cancel_requested=true;}
        }}
        self.operations.update(cx, |h, _| h.navigation_intents.cancel(session));
        self.pending_operations.retain(|_, action| match action {
            CapturedAction::System(request, _, _) => request.session != session,
            CapturedAction::NativeDrag(binding) if binding.ticket.session == session => {
                binding.press.cancel.cancel(); false
            }
            _ => true,
        });
        self.pending_drag_claims.retain(|request,_|self.pending_operations.contains_key(request));
        self.operations.update(cx, |h, _| {
            h.runtime.cancel_operation();
            for (origin, cancel) in h.system_cancellations.values() {
                if *origin == session {
                    cancel.cancel();
                }
            }
        });
        cx.notify();
    }
    fn toggle_search(&mut self, cx: &mut Context<Self>) {
        if !quick_hotkey::launcher_enabled(&self.preferences.read(cx).prefs) {
            self.open_global_search_page(cx);
            return;
        }
        let at=fm_platform_windows::quick_hotkey::placement::Invocation::capture(self.native_handle);
        cx.defer(move|cx|quick_hotkey::toggle_at(at,cx));
    }
    fn open_search(&mut self, cx: &mut Context<Self>) {
        if !quick_hotkey::launcher_enabled(&self.preferences.read(cx).prefs) {
            self.open_global_search_page(cx);
            return;
        }
        let at=fm_platform_windows::quick_hotkey::placement::Invocation::capture(self.native_handle);
        cx.defer(move |cx| {
            quick_hotkey::open_at(at, cx);
        });
    }
    fn button(
        &self,
        id: &'static str,
        label: &str,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.command_button(id, label, action, true, cx)
    }
    fn icon_button(
        &self,
        id: &'static str,
        label: &str,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.command_button(id, label, action, false, cx)
    }
    fn command_button(
        &self, id: &'static str, label: &str,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        show_label: bool, cx: &mut Context<Self>,
    ) -> AnyElement {
        self.command_button_layout(id, label, action, show_label, false, cx)
    }
    fn sidebar_command(
        &self, id: &'static str, label: &str,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        compact: bool, cx: &mut Context<Self>,
    ) -> AnyElement {
        self.command_button_layout(id, label, action, !compact, true, cx)
    }
    fn command_button_layout(
        &self,
        id: &'static str,
        label: &str,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        show_label: bool,
        sidebar: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.command_button_layout_with_glyph(id, label, action, show_label, sidebar, None, cx)
    }
    fn command_button_layout_with_glyph(
        &self,
        id: &'static str,
        label: &str,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        show_label: bool,
        sidebar: bool,
        glyph: Option<ui_catalog::Glyph>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let node_id = button_ids::node(id);
        let frame = self
            .accessibility_frame
            .as_ref()
            .expect("frame initialized before controls");
        let state = self.chrome_action_state(id, cx);
        let enabled = state.enabled;
        let checked = state.checked;
        let expansion = self.toolbar_menu_expanded(id, cx);
        let active = checked || expansion == Some(true)
            || (id == "filter-menu" && self.search_filter_applied());
        // Preserve the primary action's surface during temporary disablement.
        // The command and accessibility route still use the authoritative gate.
        let tab = &self.tabs[self.active];
        let pending_new = self.is_primary && id == "toolbar-new-folder" && !enabled
            && tab.kind == TabKind::Directory && !tab.sleeping && !tab.unavailable && !tab.relocating
            && { let hub = self.operations.read(cx);
                !hub.operation_ids_exhausted
                    && !hub.history.as_ref().is_some_and(|history| history.outcome_unknown)
                    && tab.view.as_ref().and_then(|view| view.root_file.as_ref()).is_some_and(|root| {
                        (hub.busy && root.path == tab.session.directory)
                            || tab.navigation_frame.as_ref().is_some_and(|frame| root.path == frame.source)
                    }) };
        let command = ui_catalog::from_action_key(id);
        let toggled = matches!(
            command,
            Some(
                ui_catalog::CommandId::Menu
                    | ui_catalog::CommandId::FolderSizeMenu
                    | ui_catalog::CommandId::ViewMenu
                    | ui_catalog::CommandId::PreviewPane
                    | ui_catalog::CommandId::ShowHiddenFiles
                    | ui_catalog::CommandId::OperationHistory
                    | ui_catalog::CommandId::SearchCase
                    | ui_catalog::CommandId::SearchPath
                    | ui_catalog::CommandId::SearchRegex
                    | ui_catalog::CommandId::SearchGrammar
            )
        );
        let radio = matches!(
            command,
            Some(
                ui_catalog::CommandId::ScopeDirectory
                    | ui_catalog::CommandId::ScopeSubtree
                    | ui_catalog::CommandId::ScopeGlobal
            )
        );
        let presentation = ui_catalog::from_action_key(id).map(|command| {
            let mut presentation = ui_catalog::resolve(command, state);
            if id == "toolbar-recycle" {
                presentation.spec.label = chrome_ui::toolbar_plan::operation_label(
                    id, presentation.spec.label, self.permanent_toolbar_delete(cx),
                );
            }
            if command == ui_catalog::CommandId::Rename
                && self.tabs[self.active].view.as_ref().is_some_and(|view| view.selected > 1)
            {
                presentation.spec.label = fm_settings::localization::tr("批量重命名");
            }
            if let Some(glyph) = glyph { presentation.spec.icon = Some(glyph); }
            presentation
        });
        let toolbar_item=self.preview_toolbar(cx).item(id);
        let default_label = chrome_ui::toolbar_plan::toolbar_label(id, presentation.as_ref().map_or(label, |p| p.spec.label), self.theme.read(cx), self.is_primary);
        let label=toolbar_item.accessible_text(default_label);
        let fixed_navigation = matches!(id, "back" | "forward" | "up" | "refresh" | "settings" | "menu");
        let show_label = (show_label || (fixed_navigation && toolbar_item.text_visible())) &&
            toolbar_item.label.as_deref() != Some("");
        let content = presentation
            .as_ref()
            .map(|p| if sidebar { ui_style::sidebar_command_content(p, label, show_label, self.theme.read(cx)) }
                else { self.configured_command_content(id, p, show_label, cx) })
            .unwrap_or_else(|| div().child(label.to_owned()));
        let tooltip=match id {
            "menu"=>fm_settings::localization::tr("更多").to_owned(),
            "new-file-window"=>fm_settings::localization::tr("在新窗口打开当前文件夹").to_owned(),
            "split-workspace"=>fm_settings::localization::tr("切换分栏").to_owned(),
            "preview-pane"=>fm_settings::localization::tr("在当前窗口显示文件预览与详细信息，可与空格弹出预览同时使用。").to_owned(),
            "folder-size-menu"=>self.folder_size_toggle_label(),
            _=>presentation.as_ref().map(|p|p.tooltip(cx)).unwrap_or_else(||label.to_owned()),
        };
        let tooltip_owner=cx.entity().downgrade();
        let tooltip_theme = self.theme.read(cx).clone();
        let metrics = ui_style::Metrics::new(&tooltip_theme);
        let focus = self.semantic_focus(node_id, cx);
        let click_focus = focus.clone();
        let key_focus = focus.clone();
        let run: semantic::Command = std::rc::Rc::new(action);
        let click = run.clone();
        let key = run.clone();
        let t = self.theme.read(cx);
        let main_control = self.is_primary && (sidebar || matches!(id,
            "back" | "forward" | "up" | "refresh" | "search" | "advanced-search"
            | "new-tab" | "new-file-window" | "split-workspace" | "operation-history"
            | "toolbar-new-folder" | "toolbar-cut" | "toolbar-copy" | "toolbar-paste"
            | "toolbar-rename" | "toolbar-recycle" | "sort-menu" | "view-menu"
            | "preview-pane" | "collection" | "menu" | "pin-current" | "show-hidden-files" | "filter-menu" | "folder-size-menu")
            || chrome_ui::toolbar_plan::RECYCLE_ACTIONS.contains(&id)
            || fm_settings::ToolbarAction::ALL.iter().any(|a| a.key(false) == id));
        let component_tooltip = main_control && presentation.as_ref().and_then(|p|p.spec.icon).is_some();
        let compact_tool = sidebar && show_label && matches!(id,"open-recycle-bin"|"settings");
        let visual = if component_tooltip {
            let icon = presentation.as_ref().and_then(|p|p.spec.icon).unwrap();
            if sidebar {
                chrome_ui::sidebar_item(id, label.to_owned(),
                    chrome_ui::Icon::Shared(icon).render(t,if compact_tool {chrome_ui::sidebar_tool_icon_size(t)} else {if show_label {chrome_ui::ChromeRoles::SIDEBAR_ICON} else {20.}},t.text).into_any_element(),
                    checked, if show_label { chrome_ui::Density::Full } else { chrome_ui::Density::Rail }, t)
                    .when(compact_tool,|d|d.h(px(chrome_ui::sidebar_tool_height(t))))
            } else if id=="pin-current" {
                chrome_ui::sidebar_heading_action(id,ui_catalog::Glyph::Add,label,t)
            } else {
                chrome_ui::toolbar_action_face(id, label.to_owned(), icon,
                    toolbar_item.icon_visible(), show_label, enabled, active, pending_new, !self.is_picker(), t)

            }
        } else {
            div()
                .id(id)
                .track_focus(&focus)
                .px(px(if show_label { t.gap * 1.25 } else { t.gap }))
                .h(px(if id == "new-tab" { 34. } else { metrics.control_height }))
                .when(id == "new-tab", |d| d.w(px(36.)).px(px(0.)))
                .flex_shrink_0()
                .text_color(rgb(if enabled { t.text } else { t.muted }))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(metrics.control_radius))
                .bg(crate::ui_style::surface(&t, if active {
                    t.selected
                } else if show_label || id == "new-tab" {
                    t.raised
                } else {
                    t.canvas
                }))
                .when(enabled, |d| {
                    let hover = if id == "new-tab" {
                        rgb(ui_style::blend(t.accent, t.canvas, 0.16)).into()
                    } else {
                        ui_style::command_hover_surface(&t, active)
                    };
                    d.cursor_pointer().hover(|s| s.bg(hover))
                })
                .when(sidebar, |d| ui_style::sidebar_row(d, &t).justify_start()
                    .bg(ui_style::surface(&t, t.canvas))).child(content)
        };
        semantic::element(
            visual.track_focus(&focus)
                .when(!component_tooltip || matches!(id,"new-file-window"|"split-workspace"|"folder-size-menu"), |d| d.tooltip(move |_, cx| {
                    if id=="folder-size-menu" {return folder_size_hint::build(tooltip_owner.clone(),cx);}
                    cx.new(|_| ui_style::Hint {
                        text: tooltip.clone(),
                        theme: tooltip_theme.clone(),
                    })
                    .into()
                }))
                .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                    if e.is_keyboard() { cx.stop_propagation(); return; }
                    if enabled && s.chrome_action_enabled(id, cx) {
                        w.focus(&click_focus);
                        click(s, cx);
                    }
                }))
                .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                    if enabled
                        && key_focus.is_focused(w)
                        && matches!(e.keystroke.key.as_str(), "enter" | "space")
                    {
                        cx.stop_propagation();
                        if !e.is_held || (expansion.is_none() && id!="folder-size-menu" && !id.starts_with("conflict-") && !id.starts_with("recycle-")) {key(s, cx);}
                    }
                })),
            node_id,
            1,
            if radio {
                fm_platform_windows::accessibility::Role::RadioButton
            } else {
                fm_platform_windows::accessibility::Role::Button
            },
            label,
            Some(semantic::Route::Button { key: id, run }),
            Some(focus),
            frame,
        )
        .disabled(!enabled)
        .focus_on_accent(self.is_primary && !self.is_picker() && id=="toolbar-new-folder" && enabled)
        .when(toggled || radio, |element| element.checked(checked))
        .when_some(expansion, |element, expanded| element.expanded(expanded))
        .into_any_element()
    }
    fn semantic_focus(&self, id: u64, cx: &mut Context<Self>) -> FocusHandle {
        self.accessibility_focus
            .borrow_mut()
            .entry(id)
            .or_insert_with(|| cx.focus_handle())
            .clone()
    }
    fn semantic_row_id(&self, session: u64, file: RowId) -> u64 {
        let mut ids = self.accessibility_ids.borrow_mut();
        if let Some(id) = ids.get(&(session, file)) {
            return *id;
        }
        if ids.len() >= 4096 {
            let retained: std::collections::HashSet<_> = self
                .accessibility_frame
                .as_ref()
                .map(|f| f.borrow().routes.keys().map(|id| id.0).collect())
                .unwrap_or_default();
            ids.retain(|_, id| retained.contains(id));
            self.accessibility_focus
                .borrow_mut()
                .retain(|id, _| *id < semantic::ROW_NODE_BASE || retained.contains(id));
        }
        *ids.entry((session, file)).or_insert_with(|| {
            let sequence = next();
            assert!(sequence < semantic::ROW_NODE_BASE);
            semantic::ROW_NODE_BASE | sequence
        })
    }
    fn attach_accessibility(&mut self, mut bridge: fm_platform_windows::accessibility::Bridge) {
        // Wake the same drain as directory completions. Keep all epoch, focus
        // and dialog checks on the UI thread, without an extra polling timer.
        let wake = self.directories.wake_handle();
        bridge.set_wake_callback(std::sync::Arc::new(move || wake.notify()));
        self.accessibility = Some(std::rc::Rc::new(std::cell::RefCell::new(bridge)));
    }

    fn accessibility_actions(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        use fm_platform_windows::accessibility::{Action, ActionData};
        for mut item in std::mem::take(&mut self.accessibility_pending) {
            if workspace_host::route_pane_accessibility(self,&mut item,w,cx) {continue;}
            let target = item.request.target_node;
            let route = self
                .accessibility_frame
                .as_ref()
                .and_then(|f| f.borrow().routes.get(&target).cloned());
            if route.is_none()
                || item.epoch != self.accessibility_epoch && !self.accepts_file_menu_click(target, item.request.action)
            {
                record(
                    serde_json::json!({"event":"accessibility_stale","node":target.0,"captured_epoch":item.epoch,"current_epoch":self.accessibility_epoch}),
                );
                continue;
            }
            let route = route.unwrap();
            if !self.permits_operation_decision_route(&route, cx) { continue; }
            let action = item.request.action;
            if action == Action::Focus { self.focus_visibility.keyboard.set(true); }
            record(
                serde_json::json!({"event":"accessibility_action","node":target.0,"action":format!("{action:?}")}),
            );
            match route {
                semantic::Route::FileContextCommand { generation, command }
                    if self.file_menu_accessibility_current(generation) =>
                {
                    if action == Action::Focus {
                        if let Some(focus) = self.accessibility_frame.as_ref()
                            .and_then(|frame| frame.borrow().focus_handles.get(&target).cloned()) {
                            w.focus(&focus);
                        }
                    } else if action == Action::Click {
                        self.accessibility_dispatch = true;
                        self.activate_accessible_file_context_command(command, cx);
                        self.accessibility_dispatch = false;
                    }
                }
                semantic::Route::FileContextCommand { .. } => {}
                semantic::Route::PickerConfirm if self.is_picker() && action == Action::Click => {
                    self.picker_trigger_confirm(w, cx);
                }
                semantic::Route::PickerCancel if self.is_picker() && action == Action::Click => {
                    self.picker_cancel(Some(w), cx);
                }
                semantic::Route::PickerUseWindows if self.is_picker() && action == Action::Click => {
                    self.picker_switch_to_system(w, cx);
                }
                semantic::Route::PickerConfirm | semantic::Route::PickerCancel | semantic::Route::PickerUseWindows => {}
                semantic::Route::InlineCreate { session } => {
                    // Selecting the pending item commits its editor, just like activating its icon.
                    if self.inline_create_visible() && self.tabs[self.active].session.id==session
                        && matches!(item.request.data,Some(ActionData::CustomAction(-20001))) {
                        self.submit_name(cx);
                    }
                }
                semantic::Route::Input(kind) => {
                    let input = match kind {
                        semantic::InputKind::Batch(i) => {
                            let Some(f) = &self.batch_rename else {
                                continue;
                            };
                            let Some(input) = f.inputs.get(i as usize) else {
                                continue;
                            };
                            input
                        }
                        semantic::InputKind::Path => &self.path_input,
                        semantic::InputKind::Query => &self.query_input,
                        semantic::InputKind::Filter => &self.filter_input,
                        semantic::InputKind::Depth => &self.depth_input,
                        semantic::InputKind::Name => &self.name_input,
                        semantic::InputKind::PrefFont => &self.pref_font,
                        semantic::InputKind::PrefNameSize => &self.pref_name_size,
                        semantic::InputKind::PrefDetailsSize => &self.pref_details_size,
                        semantic::InputKind::PrefDepth => &self.pref_depth,
                        semantic::InputKind::PinName => &self.pin_name,
                        semantic::InputKind::SettingsQuery => &self.settings_query,
                    };
                    if action == Action::Focus {
                        w.focus(&input.read(cx).focus);
                    }
                    if action == Action::SetValue {
                        if let Some(ActionData::Value(value)) = item.request.data {
                            input.update(cx, |i, cx| {
                                i.buffer = TextBuffer {
                                    text: value.replace(['\r', '\n'], " "),
                                    ..Default::default()
                                };
                                let end = i.buffer.text.len();
                                i.buffer.selection = end..end;
                                i.buffer.anchor = end;
                                cx.notify();
                            });
                        }
                    }
                }
                semantic::Route::InputEntity(input) => {
                    if action == Action::Focus {
                        w.focus(&input.read(cx).focus);
                    }
                    if action == Action::SetValue {
                        if let Some(ActionData::Value(value)) = item.request.data {
                            input.update(cx, |i, cx| {
                                i.buffer = TextBuffer {
                                    text: value.replace(['\r', '\n'], " "),
                                    ..Default::default()
                                };
                                let end = i.buffer.text.len();
                                i.buffer.selection = end..end;
                                i.buffer.anchor = end;
                                cx.notify();
                            });
                        }
                    }
                }
                semantic::Route::Button { key, run } => {
                    if action == Action::Focus {
                        let focus = self.accessibility_frame.as_ref()
                            .and_then(|f| f.borrow().focus_handles.get(&target).cloned())
                            .unwrap_or_else(|| self.semantic_focus(target.0, cx));
                        w.focus(&focus);
                    }
                    let picker_expanded = self.font_picker.open.is_some_and(|kind| kind.id() == target.0);
                    let picker_action = key == "settings-font-picker" && (
                        action == Action::Expand && !picker_expanded || action == Action::Collapse && picker_expanded);
                    let disclosure_expanded = (matches!(key, "settings-disclosure" | "search-disclosure"
                        | "receipt-disclosure" | "diagnostic-disclosure" | "sidebar-disclosure" | "operation-history")
                        || self.toolbar_menu_expanded(key, cx).is_some()).then(|| {
                        self.accessibility_frame.as_ref().and_then(|f| {
                            f.borrow().nodes.get(&target).and_then(|(node, _)| node.is_expanded())
                        })
                    }).flatten();
                    let disclosure_action = disclosure_expanded.is_some_and(|expanded| {
                        action == Action::Expand && !expanded || action == Action::Collapse && expanded
                    });
                    if (action == Action::Click || picker_action || disclosure_action) && self.chrome_action_enabled(key, cx) {
                        record(serde_json::json!({"event":"accessibility_command","key":key}));
                        self.accessibility_dispatch = true;
                        run(self, cx);
                        self.accessibility_dispatch = false;
                        // Requests in this drained batch share a frame. Mirror the accepted
                        // state immediately so a second Expand/Collapse stays idempotent.
                        if let Some(expanded) = disclosure_expanded {
                            let accepted = match action {
                                Action::Expand => true,
                                Action::Collapse => false,
                                _ => !expanded,
                            };
                            if let Some(frame) = &self.accessibility_frame {
                                if let Some((node, _)) = frame.borrow_mut().nodes.get_mut(&target) {
                                    node.set_expanded(accepted);
                                }
                            }
                        }
                    }
                }
                semantic::Route::WindowControl(area) => {
                    if action == Action::Click {
                        self.window_control(area, w, cx);
                    } else if action == Action::Focus {
                        w.focus(&self.semantic_focus(target.0, cx));
                    }
                }
                semantic::Route::CollectionScroll {epoch,revision} => {
                    if action==Action::Focus{w.focus(&self.semantic_focus(target.0,cx));}
                    else if action==Action::SetValue{if let Some(ActionData::NumericValue(value))=item.request.data{self.collection_set_scroll(epoch,revision,value,cx);}}
                }
                semantic::Route::CollectionList {epoch,revision} => {
                    if self.collection_current(epoch,revision,cx) {w.focus(&self.collection.focus);}
                }
                semantic::Route::CollectionRow {epoch,revision,id} => {
                    if !self.collection_current(epoch,revision,cx){continue;}
                    let selected=self.collection.controller.selection().selected.contains(&id);
                    let mode=match &item.request.data {Some(ActionData::CustomAction(m)) if action==Action::CustomAction=>Some(*m),_=>None};
                    if action==Action::Click || mode==Some(-20001) || mode==Some(-20002)&&!selected || mode==Some(-20003)&&selected {
                        self.collection_click(revision,id,Modifiers{control:mode==Some(-20002)||mode==Some(-20003),..Default::default()},cx);
                    }
                    w.focus(&self.collection.focus);
                }
                semantic::Route::RecycleList { session } => {
                    if self.tabs[self.active].kind==TabKind::Recycle && self.tabs[self.active].session.id==session {
                        w.focus(&self.focus);
                    }
                }
                semantic::Route::RecycleRow { session,ticket,identity,revision,presentation } => {
                    let selected=self.operations.read(cx).recycle.page(session)
                        .filter(|p|p.ticket==Some(ticket)).is_some_and(|p|p.is_selected(&identity));
                    let mode=match &item.request.data {Some(ActionData::CustomAction(m)) if action==Action::CustomAction=>Some(*m),_=>None};
                    if action==Action::Click || mode==Some(-20001) || mode==Some(-20002)&&!selected || mode==Some(-20003)&&selected {
                        self.recycle_semantic_select(session,ticket,identity,revision,presentation,mode==Some(-20002)||mode==Some(-20003),cx);
                    }
                    w.focus(&self.focus);
                }
                semantic::Route::Row { session, file } => {
                    if !self.directory_projection_current() || self.tabs[self.active].session.id != session {
                        continue;
                    }
                    if let Some(index) = self.tabs[self.active]
                        .cache
                        .iter()
                        .find_map(|(i, row)| (row.id == file).then_some(*i))
                    {
                        let selection_mode = match &item.request.data {
                            Some(ActionData::CustomAction(mode))
                                if action == Action::CustomAction =>
                            {
                                Some(*mode)
                            }
                            _ => None,
                        };
                        if matches!(selection_mode,Some(-20002|-20003))&&!self.directory_selection_is_fresh(index){
                            record(serde_json::json!({"event":"directory_selection_deferred","session":session,"row":file,"reason":"selection_flags_not_fresh","mode":selection_mode}));
                            continue;
                        }
                        let selected = self.tabs[self.active]
                            .cache
                            .get(&index)
                            .is_some_and(|r| r.selected);
                        let select = action == Action::Click
                            || selection_mode == Some(-20001)
                            || selection_mode == Some(-20002) && !selected
                            || selection_mode == Some(-20003) && selected;
                        if select {
                            self.select(
                                index,
                                Modifiers {
                                    control: selection_mode == Some(-20002)
                                        || selection_mode == Some(-20003),
                                    ..Default::default()
                                },
                                w,
                                cx,
                            );
                        }
                        w.focus(&self.semantic_focus(target.0, cx));
                    }
                }
                semantic::Route::Tab(index) => {
                    if action == Action::Click {
                        let owner = self.tabs[index].session.id;
                        self.activate_page_host(owner, cx);
                    }
                    w.focus(&self.semantic_focus(target.0, cx));
                }
                semantic::Route::Pinned(id) => {
                    if action == Action::Click {
                        self.open_pin(id, cx);
                    }
                    w.focus(&self.semantic_focus(target.0, cx));
                }
                semantic::Route::Media(which) => {
                    if let Some(media) = &self.tabs[self.active].media {
                        if action == Action::Click {
                            media.update(cx, |m, cx| m.command(which, cx));
                        } else if action == Action::Focus {
                            w.focus(&media.read(cx).focus(which as usize));
                        }
                    }
                }
                semantic::Route::MediaSeek => {
                    if let Some(media) = &self.tabs[self.active].media {
                        if action == Action::Focus {
                            w.focus(&media.read(cx).focus(7));
                        } else if action == Action::SetValue {
                            if let Some(ActionData::NumericValue(value)) = item.request.data {
                                media.update(cx, |m, cx| m.seek_seconds(value, cx));
                            }
                        }
                    }
                }
                semantic::Route::MediaVolume => {
                    if let Some(media) = &self.tabs[self.active].media {
                        if action == Action::Focus {
                            w.focus(&media.read(cx).focus(9));
                        } else if action == Action::SetValue {
                            if let Some(ActionData::NumericValue(value)) = item.request.data {
                                media.update(cx, |m, cx| m.set_volume(value, cx));
                            }
                        }
                    }
                }
                semantic::Route::Scroll { session, handle } => {
                    if self.tabs[self.active].session.id == session {
                        if action == Action::Focus {
                            w.focus(&self.semantic_focus(target.0, cx));
                        } else if action == Action::SetValue {
                            if let Some(ActionData::NumericValue(value)) = item.request.data {
                                if value.is_finite() {
                                    self.tabs[self.active].take_viewport_control("accessibility-scroll");
                                    let old = handle.offset();
                                    handle.set_offset(point(px(-(value as f32).clamp(0., f32::from(handle.max_offset().width))), old.y));
                                }
                            }
                        }
                    }
                }
                semantic::Route::FolderSizeControl{session,id,restart}=>{
                    if action==Action::Focus{w.focus(&self.semantic_focus(target.0,cx));}
                    else if action==Action::Click{workspace_host::folder_size_control(self,session,id,restart,cx);}
                }
                semantic::Route::InspectorWidth{session}=>{
                    if self.tabs[self.active].session.id==session{
                        if action==Action::Focus{w.focus(&self.semantic_focus(target.0,cx));}
                        else if action==Action::SetValue{if let Some(ActionData::NumericValue(value))=item.request.data{workspace_host::set_accessible_inspector_width(self,session,value,w,cx);}}
                    }
                }
                semantic::Route::Markdown{session,file,run,..}=>{
                    if crate::preview_window::markdown_view::outline_a11y::host_matches(session,self.tabs[self.active].session.id,
                        self.tabs[self.active].primary.as_ref().is_some_and(|(_,current)|*current==file),
                        self.tabs[self.active].preview_mode==crate::preview_window::PaneMode::Preview && workspace_host::selected_file::document_mode(self,cx)==fm_application::preview_model::markdown::Mode::Rendered) {
                        run(action,item.request.data.as_ref(),w,cx);
                    }
                }
                semantic::Route::TextReader{session,file,generation,state,kind}=>{
                    if self.tabs[self.active].session.id==session && self.tabs[self.active].preview_mode==crate::preview_window::PaneMode::Preview
                        && self.tabs[self.active].primary.as_ref().is_some_and(|(_,current)|*current==file)
                        && generation.is_none_or(|generation|state.borrow().generation==generation) {
                        crate::preview_window::text_reader::find_ui::native(&state,kind,action,item.request.data.as_ref(),w,cx);
                    }
                }
                semantic::Route::TextScroll{session,file,generation,state}=>{
                    if self.tabs[self.active].session.id==session && self.tabs[self.active].primary.as_ref().is_some_and(|(_,current)|*current==file)
                        && state.borrow().generation==generation {
                        if action==Action::Focus {w.focus(&self.semantic_focus(target.0,cx));}
                        else if action==Action::SetValue {if let Some(ActionData::NumericValue(value))=item.request.data{state.borrow().set(value);}}
                    }
                }
                semantic::Route::HistoryScroll{generation,panel}=>{
                    if action==Action::Focus{if let Some(focus)=self.accessibility_frame.as_ref().and_then(|f|f.borrow().focus_handles.get(&target).cloned()){w.focus(&focus);}}
                    else if action==Action::SetValue{if let Some(ActionData::NumericValue(value))=item.request.data{
                        let _=panel.update(cx,|panel,cx|{if panel.popup_open_for(generation){panel.set_scroll(value,cx);}});
                    }}
                }
                semantic::Route::DiagnosticScroll{request,owner}=>{
                    if action==Action::Focus{if let Some(focus)=self.accessibility_frame.as_ref().and_then(|f|f.borrow().focus_handles.get(&target).cloned()){w.focus(&focus);}}
                    else if action==Action::SetValue{if let Some(ActionData::NumericValue(value))=item.request.data{
                        let local=owner.entity_id()==cx.entity_id();record(serde_json::json!({"event":"diagnostic_scroll_request","request":request,"local_owner":local,"value":value}));
                        if local{self.set_diagnostic_scroll(request,value,cx);}else{let _=owner.update(cx,|host,cx|host.set_diagnostic_scroll(request,value,cx));}
                    }}
                }
                semantic::Route::Preview => {}
                semantic::Route::List => w.focus(&self.focus),
            }
            cx.notify();
        }
    }
}
impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(io) = &self.session_io { for (request,_) in &self.session_leases { io.release_pin(*request); } }
        if self.workspace.is_none() { lifecycle::forget(self.native_handle); }
        for tab in &self.tabs {
            tab.task.cancel();
            let _ = self
                .directories
                .client
                .send(DirectoryCommand::Close(tab.session.id));
        }
    }
}
impl Browser {
    #[cfg(all(windows, feature = "experimental-native-filename-index"))]
    fn observe_search_window(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.search_window_active = w.is_window_active();
        let handle = w.window_handle();
        if self.search_activation.as_ref().is_some_and(|(owner, _)| owner.window_id() == handle.window_id()) {
            return;
        }
        if !self.tabs.iter().any(|t| t.kind == TabKind::Search) { return; }
        let subscription = cx.observe_window_activation(w, |browser, window, _| {
            browser.search_window_active = window.is_window_active();
            browser.sync_directory_presentation();
        });
        self.search_activation = Some((handle, subscription));
    }

    pub(crate) fn sync_directory_presentation(&self) {
        // Every visible pane remains visible even without keyboard focus. Native
        // window activation/minimization is deliberately not used as a proxy.
        let host_visible=self.workspace.as_ref().and_then(|b|b.embedded.as_ref()).map_or(true,|b|b.is_presented());
        for (index,tab) in self.tabs.iter().enumerate() {
            let Some(ticket) = tab.directory_ticket else { continue; };
            let presented = host_visible && index == self.active && !tab.sleeping;
            if tab.kind == TabKind::Directory {
                self.directories.client.presentation(ticket, presented);
            }
            #[cfg(all(windows, feature = "experimental-native-filename-index"))]
            if tab.kind == TabKind::Search && tab.search_scope == SearchScope::Global {
                fm_application::lertaro_query::present_search(ticket, presented && self.search_window_active);
            }
        }
    }
}
impl Render for Browser {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)] real_gpui_tab_tests::observe_render(self,w,cx);
        self.file_context_icons.trim(w);
        let _ui_build = self.tabs.get(self.active).map(|t|diagnostic_trace::SlowUiSpan::new("ui_slow_render_build",&t.session.directory));
        let _render_build_perf=self.tabs.get(self.active).map(|t|diagnostic_trace::RenderBuildSpan::new(self.native_handle,t.session.id,t.directory_ticket,t.view.as_ref().map(|v|v.revision),t.query_generation));
        w.set_async_external_moves(true);
        self.cancel_stale_marquee(w,cx);
        self.sidebar_drag_tick(cx);
        // Clicking an unfocused FilesMate window and immediately fast-dragging fires
        // WM_LBUTTONDOWN + WM_MOUSEMOVE before GPUI's async WM_ACTIVATE callback flips
        // is_window_active() to true. Do not tear down a live left-button drag press.
        let live_pointer_drag = self.item_interaction.drag_press().is_some()
            && fm_platform_windows::native_drag::left_button_down();
        if !w.is_window_active() && !live_pointer_drag {
            self.cancel_pointer_gestures("inactive_render", w, cx);
        }
        #[cfg(all(windows, feature = "experimental-native-filename-index"))]
        self.observe_search_window(w, cx);
        workspace_host::prepare_panes(self,cx);
        workspace_host::tick_column_reorder(self,w,cx);
        self.sync_directory_presentation();
        // Restore this tab's remembered pane before interpreting focus left by
        // the previous tab as a new pane activation.
        if std::mem::take(&mut self.restore_history_focus) && !self.show_history
            && self.file_history_visible(cx) && self.history_panel.read(cx).focus_handle(cx).contains_focused(w, cx)
        {
            let trigger = self.semantic_focus(button_ids::node("operation-history"), cx);
            w.focus(&trigger);
        }
        if std::mem::take(&mut self.restore_list_focus) {
            workspace_host::restore_active_pane_focus(self,w,cx);
        }
        workspace_host::activate_focused_pane(self,w,cx);
        self.sync_git(w,cx);
        // Hosted/embedded Browsers must never overwrite their owning Host's native title.
        if self.workspace.is_none() {
            let title = self.page_window_title(cx);
            self.window_title.sync(title, w);
        }
        self.tick_sidebar_motion(w,cx);
        self.tick_remote_drawer_motion(w, cx);
        if self.is_primary { workspace_host::sync_inspector(self,cx); }
        self.sync_navigation_popups(cx);
        // Changing a folder tab dismisses the old directory's popups. Keep
        // subsequent keys on the tab strip when it initiated the navigation.
        if self.restore_list_focus && workspace_host::folder_strip_has_focus(self, w, cx) {
            self.restore_list_focus = false;
        }
        if std::mem::take(&mut self.functionality.toolbar_focus_editor) {w.focus(&self.semantic_focus(56530,cx));}
        if std::mem::take(&mut self.functionality.toolbar_focus_label) {
            if let Some((_,input))=&self.functionality.label_edit {w.focus(&input.read(cx).focus);}
        }
        if std::mem::take(&mut self.functionality.focus_path) {self.focus_address(w,cx);}
        self.sync_inline_rename(cx);
        self.sync_collection(cx);
        self.synchronize_functionality(cx);
        self.file_tab_hover_tick(w,cx);
        self.insertion_tick(w,cx);
        view_thumbnail_source::install_once(self, cx);
        if self.view_thumbnail_scope().is_none() {
            self.suspend_view_thumbnails(cx);
        }
        if !matches!(self.tabs[self.active].kind, TabKind::Directory | TabKind::Search) {
            ui_icons::system::clear_viewport(cx.entity_id().as_u64());
        }
        self.flush_view_thumbnail_atlas(w, cx);
        for (i, tab) in self.tabs.iter().enumerate() {
            if i != self.active {
                if let Some(media) = &tab.media {
                    media.update(cx, |m, cx| m.deactivate(cx));
                }
            }
        }
        let focus_inline_name = std::mem::take(&mut self.workspace_policy.focus_inline_rename);
        if focus_inline_name {
            w.focus(&self.name_input.read(cx).focus);
        }

        if !self.accessibility_pending.is_empty() && !self.accessibility_scheduled {
            self.accessibility_scheduled = true;
            let entity = cx.entity();
            w.defer(cx, move |w, cx| {
                entity.update(cx, |s, cx| {
                    s.accessibility_scheduled = false;
                    s.accessibility_actions(w, cx);
                })
            });
        }
        if self.tabs[self.active].kind != TabKind::Settings { self.font_picker.open=None; }
        if !self.file_history_visible(cx) && self.show_history {
            self.suspend_operation_details(cx);
        }
        let frame = semantic::frame(self.accessibility_epoch, self.theme.read(cx).clone());
        frame.borrow_mut().focus_visibility = Some(self.focus_visibility.clone());
        self.history_panel.update(cx,|panel,_|panel.semantic_frame=Some(frame.clone()));
        let context_popup = self.render_file_context(w, &frame, cx);
        let chrome_popup = self.render_chrome_overlay(&frame, w, cx);
        self.accessibility_frame = Some(frame.clone());
        self.present_recycle_owners(w, cx);
        let lock_owners_popup = self.render_lock_owners(w,cx);
        let properties_popup = self.render_properties(w,cx);
        let command_palette_popup = self.render_command_palette(w, cx);
        let directory_feedback_popup = self.render_directory_feedback(w, cx);
        if !self.is_picker() {
            if !self.transfer_ui.init_attempted {
                self.init_transfer_runtime(cx);
            }
            if self.is_primary {
                self.sync_transfer_active_dir();
            }
        }
        let transfer_overlays = self.render_transfer_overlays(w, cx);
        if self.is_primary && !self.is_picker() {
            let dirs = self.tabs.iter()
                .filter(|t| t.kind == TabKind::Directory && !t.session.directory.as_os_str().is_empty())
                .map(|t| t.session.directory.as_path());
            file_dialog::sync_open_tab_directories(dirs, cx);
        }
        if self.is_picker() {
            self.picker_sync_selection(cx);
        }
        if self.last_scale != Some(w.scale_factor()) {
            self.last_scale = Some(w.scale_factor());
            if fm_contracts::directory_timing::enabled() {
                fm_contracts::directory_timing::emit("ui_graphics_context",&self.tabs[self.active].session.directory,
                    serde_json::json!({"scale":w.scale_factor(),"gpu":w.gpu_specs()}));
            }
            record(
                serde_json::json!({"event":"render_scale","scale":w.scale_factor(),"hwnd":self.native_handle}),
            );
        }
        let t = self.theme.read(cx).clone();
        let metrics = ui_style::Metrics::new(&t);
        let (window_material, window_opacity, hardware_rendering) = {
            let prefs = &self.preferences.read(cx).prefs;
            (prefs.window_material(), prefs.background_opacity, prefs.runtime.hardware_rendering)
        };
        let picker = self.is_picker();
        let wallpaper_active = self.is_primary && !picker
            && window_material.has_background_image()
            && window_material.image_opacity > 0;
        crate::window_material::sync_window_backdrop(
            w,
            cx,
            &window_material,
            window_opacity,
            &t,
            hardware_rendering && !picker,
            self.is_primary,
        );
        let directory_backdrop = if self.is_primary && !picker
            && self.workspace.is_none()
            && !matches!(
                self.tabs[self.active].kind,
                TabKind::Home | TabKind::Recycle | TabKind::Settings | TabKind::Space
            )
        {
            crate::window_material::render_backdrop_layers(&window_material, window_opacity, &t, cx)
        } else {
            None
        };
        let root_canvas_bg: Hsla = if picker {
            crate::ui_style::picker_canvas(&t)
        } else if directory_backdrop.is_some() {
            gpui::transparent_black()
        } else {
            crate::ui_style::layered_canvas(&t, t.canvas, wallpaper_active)
        };
        let page_search = self.tabs[self.active].kind == TabKind::Search;
        // The disclosure owns editor visibility; accepted queries and drafts survive folding it.
        let local_search = self.tabs[self.active].kind == TabKind::Directory && self.advanced_search;
        let tab = &self.tabs[self.active];
        let folder_field = (self.is_primary && tab.kind == TabKind::Directory
            && !self.advanced_search && !tab.sleeping && !tab.unavailable && self.session_closing.is_none())
            .then_some(tab.session.id);
        let active_search = (!self.is_primary && self.quick_presentation.interactive())
            || local_search || folder_field.is_some() || self.listing_filter_active(cx);
        let query_busy = self.tabs[self.active].session.state == LoadState::Loading;
        self.search_panel.update(cx, |panel, cx| {
            panel.bind_folder_field(folder_field, cx);
            panel.set_active(active_search, cx);
            panel.busy(query_busy, cx);
        });
        if !self.is_primary {
            if self.quick_presentation.hidden() { return div().size_full().into_any_element(); }
            let decision = self.operation_decision_open(cx);
            let overlay = self.render_operation_decision(w, &frame, cx);
            return div().size_full().relative().flex().flex_col()
                .when(decision, conflict_card::isolate_navigation)
                .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                    s.operation_decision_key(e, w, cx);
                }))
                .child(div().flex_1().min_h_0().child(self.render_quick_search(&frame, w, cx)))
                .child(self.render_settings_operation_feedback(&frame, w, cx))
                .when_some(chrome_popup, |d, menu| d.child(deferred(menu).with_priority(100)))
                .children(overlay).into_any_element();
        }
        let viewport_width = workspace_host::pane_chrome_width(self,w);
        let panel_width = workspace_host::pane_viewport_width(self,w,cx);
        let density = chrome_ui::Density::for_width(viewport_width);
        let compact = !density.sidebar_labels();
        let sidebar_width = self.main_sidebar_width(viewport_width,density,cx);
        let content_sidebar = if workspace_host::panel_mode(self) { 0. } else { sidebar_width };
        let alphabet_lane_width = self.alphabet_lane_width(cx);
        let content_width = (panel_width - content_sidebar - 12. - alphabet_lane_width
            - if workspace_host::panel_mode(self) { 0. } else { workspace_host::inspector_footprint(self,w,cx) }
            - if page_search { t.gap * 3. } else { 0. }).max(96.);
        self.prepare_view_geometry(content_width, focus_inline_name, cx);
        let tab = &self.tabs[self.active];
        let count = self.count();
        let state = fm_settings::localization::format("{} 项 · 已选择 {}{}", &[("0", format!("{}", if tab.options.query.is_some() { tab.total } else { count })), ("1", format!("{}", tab.view.as_ref().map(|v| v.selected).unwrap_or(0))), ("2", format!("{}", match &tab.session.state {
                LoadState::Loading => fm_settings::localization::tr(" · 正在加载"),
                LoadState::Cancelled => fm_settings::localization::tr(" · 已取消"),
                LoadState::Failed(reason) => fm_settings::localization::tr(directory_read_status::directory_status_suffix(reason)),
                LoadState::Partial(_) if tab.view.as_ref().is_some_and(crate::directory_read_status::supplemental_only_partial) => "",
                LoadState::Partial(_) => fm_settings::localization::tr(" · 部分可用"),
                _ => "",
            }))]);
        let state = if let Some(frame) = &tab.navigation_frame {
            let source = frame.source.file_name().unwrap_or(frame.source.as_os_str()).to_string_lossy();
            let target = tab.session.directory.file_name().unwrap_or(tab.session.directory.as_os_str()).to_string_lossy();
            if frame.started.elapsed() < DIRECTORY_LOADING_DELAY {
                target.into_owned()
            } else {
                format!("{source} \u{2192} {target}{}", fm_settings::localization::tr(" \u{00b7} 正在加载"))
            }
        } else { format!("{state}{}", self.selection_size_label()) };
        let state = if tab.navigation_frame.is_none()
            && let Some(n) = tab.view.as_ref().and_then(|v| tab.scan_progress.completed(v))
        {
            format!("{state} · {} {n}", fm_settings::localization::tr("已扫描文件夹条目"))
        } else { state };
        let state = match tab.search_page.as_ref().and_then(|page| page.editor.read(cx).body_result_counts(cx)) {
            Some((results, selected)) => fm_settings::localization::format(
                "{} 项 · 已选择 {}{}",
                &[("0", results.to_string()), ("1", selected.to_string()), ("2", String::new())],
            ),
            None => state,
        };
        let top = self.render_toolbar(compact, viewport_width - sidebar_width, w, cx);
        let tab_motion_at = Instant::now();
        let tab_motion_duration = ui_style::motion_duration(&t, ui_style::MotionRole::Selection)
            .min(Duration::from_millis(140));
        let tabs = &self.tabs;
        if self.approved_chrome.tab_turn.advance(tabs[self.active].session.id,
            tab_motion_at, tab_motion_duration, |id| tabs.iter().any(|tab| tab.session.id == id))
        {
            w.request_animation_frame();
        }
        let tab_divider = chrome_ui::TabStripDivider::default();
        // Caption space is independent of the scrolling, compressible tabs.
        let tab_metrics = chrome_ui::metrics(&t);
        let has_window_controls = self.workspace.as_ref().is_none_or(|b| b.ordinary_chrome && b.embedded.is_none());
        let tab_plan = chrome_ui::adaptive_tab_plan(viewport_width,
            if has_window_controls { 108. } else { 0. }, tab_metrics.control_height + tab_metrics.gap);
        let title_limit = self.preferences.read(cx).prefs.workspace.tab_title_limit;
        let show_tab_icons = self.preferences.read(cx).prefs.workspace.show_tab_icons;
        let mut tab_font = chrome_ui::tab_caption_font(&t);
        // Size for the selected weight up front so switching never resizes a title.
        tab_font.weight = FontWeight::MEDIUM;
        let measure = |caption: &str| ui_elided_label::tab_title_width(caption,
            chrome_ui::TAB_TITLE_SIZE, tab_font.clone(), rgb(t.text).into(), w).ceil();
        let editing = self.top_tab_rename.as_ref().and_then(|(target, field)| {
            let position = target.caption_position(self, cx)?;
            let index = self.tabs.iter().position(|tab| tab.session.id == target.group)?;
            let field_width = (measure(&field.read(cx).buffer.text) + 16.).clamp(100., 180.);
            Some((index, position, field.clone(), field_width))
        });
        let advanced_tabs = self.top_tabs_enabled(cx);
        let mut presentations = self.tabs.iter().enumerate().map(|(index, tab)| {
            let pane_labels = workspace_host::group_labels(tab, cx);
            let mut label = tab.strip_label(cx);
            let display = ui_elided_label::limit_tab_title(&label, title_limit).into_owned();
            let pane_titles = pane_labels.iter().enumerate().map(|(position, (name, selected))| {
                let text = ui_elided_label::split_tab_title(name, title_limit, position, pane_labels.len()).into_owned();
                let width = chrome_ui::pane_caption_width(ui_elided_label::tab_title_width(
                    &text, chrome_ui::TAB_TITLE_SIZE,
                    Font { weight: FontWeight::SEMIBOLD, ..tab_font.clone() }, rgb(t.text).into(), w));
                chrome_ui::PaneTabCaption { text, selected: *selected, width }
            }).collect::<Vec<_>>();
            let width = if let Some((_, position, _, field_width)) = editing.as_ref().filter(|(at, ..)| *at == index) {
                let siblings = pane_titles.iter().enumerate().filter(|(pane, _)| pane != position)
                    .map(|(_, caption)| caption.width).sum::<f32>();
                if pane_titles.is_empty() {
                    chrome_ui::tab_caption_width(*field_width, show_tab_icons) + 28.
                } else {
                    chrome_ui::PANE_EDIT_RESERVE + field_width + siblings
                }
            } else if pane_titles.is_empty() {
                chrome_ui::tab_caption_width(measure(&display), show_tab_icons)
            } else {
                label = pane_labels.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(" · ");
                chrome_ui::pane_group_width(&pane_titles, advanced_tabs && tab.top_pinned)
            };
            (label, display, pane_labels, pane_titles, width)
        }).collect::<Vec<_>>();
        let editor_index = editing.as_ref().map(|(index, ..)| *index);
        let priority = editor_index.or_else(|| (!presentations[self.active].3.is_empty()).then_some(self.active));
        let fitted = tab_plan.fit_with_priority(presentations.iter().map(|(_, _, _, panes, width)| (*width, panes.len())), priority);
        for (index, ((_, _, _, group, width), fitted_width)) in presentations.iter_mut().zip(fitted).enumerate() {
            *width = fitted_width;
            if group.is_empty() { continue; }
            let edit = editing.as_ref().filter(|(at, ..)| *at == index)
                .map(|(_, position, _, field_width)| (*position, *field_width));
            let reserve = if edit.is_some() { chrome_ui::PANE_EDIT_RESERVE } else { 0. };
            chrome_ui::fit_pane_captions(group, fitted_width - reserve, edit);
        }
        let tab_widths = self.tabs.iter().zip(&presentations)
            .map(|(tab, (_, _, _, _, width))| (tab.session.id, *width))
            .chain(std::iter::once((0, tab_metrics.control_height + tab_metrics.gap))).collect::<Vec<_>>();
        self.functionality.insertion.borrow_mut().begin_tabs_with_widths(&tab_widths, Instant::now());
        let reveal_index = editor_index.unwrap_or(self.active);
        let reveal_key = (self.tabs[reveal_index].session.id, reveal_index, self.tabs.len(), viewport_width.to_bits());
        let reveal_extent = tab_widths.iter().take(reveal_index + 1).map(|(_, width)| width).sum::<f32>();
        if self.approved_chrome.tab_strip_reveal != Some(reveal_key)
            || self.approved_chrome.tab_strip_reveal_extent != reveal_extent {
            self.approved_chrome.tab_strip_reveal = Some(reveal_key);
            self.approved_chrome.tab_strip_reveal_extent = reveal_extent;
            // GPUI prepaint computes child bounds before refreshing viewport bounds.
            // Defer once to the completed frame; never force scrolling every render.
            let epoch = self.approved_chrome.tab_strip_scroll_epoch;
            let window_width_bits = f32::from(w.viewport_size().width).to_bits();
            let owner = cx.weak_entity();
            w.on_next_frame(move |window, cx| {
                let actual_window_width_bits = f32::from(window.viewport_size().width).to_bits();
                let _ = owner.update(cx, |s, cx| {
                    if workspace_host::pane_chrome_width(s, window).to_bits() == reveal_key.3
                        && s.approved_chrome.tab_strip_reveal_extent == reveal_extent
                        && s.tabs.len() == reveal_key.2
                        && s.tabs.get(reveal_key.1).is_some_and(|tab| tab.session.id == reveal_key.0)
                        && chrome_ui::tab_reveal_is_current(s.approved_chrome.tab_strip_reveal,
                            reveal_key, s.approved_chrome.tab_strip_scroll_epoch, epoch,
                            actual_window_width_bits, window_width_bits) {
                        // Reveal the end gutters with the first and last tabs.
                        let reveal_index = if reveal_key.1 == 0 { 0 }
                            else if reveal_key.1 + 1 == reveal_key.2 { reveal_key.2 + 1 }
                            else { reveal_key.1 + 1 };
                        s.approved_chrome.tab_strip_scroll.scroll_to_item(reveal_index);
                        cx.notify();
                    }
                });
            });
        }
        let tab_items = self.tabs.iter().zip(presentations).enumerate().map(|(i, (tab, presentation))| {
                        let is_directory = tab.kind == TabKind::Directory;
                        let target = tab.session.directory.clone();
                        let target_id = tab.root_file.as_ref().map(|f| f.id);
                        let tab_session = tab.session.id;
                        let for_internal = target.clone();
                        let active = i == self.active;
                        let (label, display, pane_labels, pane_titles, face_width) = presentation;
                        let focus = self.semantic_focus(100 + i as u64, cx).tab_stop(active);
                        let key_focus = focus.clone();
                        // Compensate the legacy inactive-face inset: equal actual widths,
                        // with the same allocation also used by the drag preview.
                        let tab_width = chrome_ui::adaptive_tab_input_width(face_width, active);
                        let drive_letter = is_directory.then(|| chrome_ui::drive_identity::root_letter(&target)).flatten();
                        let show_icon = show_tab_icons && pane_labels.is_empty();
                        let drag_preview = navigation::TabDragPreview {
                            label: if pane_titles.is_empty() { display.clone() } else {
                                pane_titles.iter().map(|caption| caption.text.as_str()).collect::<Vec<_>>().join(" · ")
                            }, kind: tab.kind, drive_letter, show_icon, active, width: tab_width,
                            show_separator: i + 1 != self.active, theme: t.clone(),pick_x:0.,
                            #[cfg(windows)]
                            pick_y: 0.,
                            #[cfg(windows)]
                            overlay: None,
                        };
                        // Keep the original slot and handlers; only its paint becomes
                        // a placeholder. A separate divider prevents a hidden active
                        // face from leaving its joined outline in the source strip.
                        let source_placeholder = tab_detach::source_placeholder(cx.entity_id(), tab_session, cx);
                        let hint_folder = tab.root_file.clone().filter(|_| is_directory && target_id.is_some());
                        let face_divider = if source_placeholder {
                            chrome_ui::TabStripDivider::default()
                        } else {
                            tab_divider.clone().with_lift(self.approved_chrome.tab_turn.lift(tab_session, tab_motion_at))
                        };
                        let icon = show_icon.then(|| {
                            let folder = (is_directory && ui_icons::locations::enabled(&t))
                                .then(|| known_folder_labels::known_folder(&target)).flatten();
                            navigation::tab_location_slot(tab.kind, drive_letter, folder, &t)
                        });
                        let pinned = advanced_tabs && tab.top_pinned;
                        let close = if pinned && pane_labels.is_empty() {
                            div().size(px(chrome_ui::ChromeRoles::TAB_CLOSE_SLOT)).flex_shrink_0()
                                .flex().items_center().justify_center()
                                .child(ui_style::glyph(ui_catalog::Glyph::Pin, 12., t.accent))
                                .into_any_element()
                        } else if pane_labels.is_empty() {
                            self.render_tab_close(tab_session, 58000 + i as u64, &frame, cx)
                        } else { div().into_any_element() };
                        let accessible_label = if pinned {
                            format!("{} · {label}", fm_settings::localization::tr("已固定"))
                        } else {
                            label.clone()
                        };
                        let decorate = |index, segment| {
                            workspace_host::segment_handle(tab, index, pane_labels[index].0.clone(), segment, pinned, t.clone(), &frame, cx)
                        };
                        let hover_progress = self.tab_hover_progress(tab_session);
                        if let Some((_, position, input, _)) = editing.as_ref().filter(|(index, ..)| *index == i) {
                            let input_id = input.entity_id();
                            let (field, actions) = self.tab_name_editor(input, &frame, cx);
                            let face = chrome_ui::editing_tab_in_strip(("tab", tab_session), display, icon, actions,
                                active, tab_width, &t, face_divider, i + 1 != self.active, &pane_titles, *position, field)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_action(cx.listener(move |s, _: &CancelTask, _, cx| {
                                    s.finish_top_tab_rename(input_id, false, cx);
                                    cx.stop_propagation();
                                }));
                            return self.motion_tab_target(Some(tab_session), face.into_any_element(), w, cx);
                        }
                        let item=semantic::element(
                            {let face=
                            chrome_ui::tab_on_surface_with_segments(("tab", tab_session), display,
                                icon, close,
                                active, tab_width, &t, t.panel, face_divider, i + 1 != self.active, &pane_titles, Some(&decorate))
                                .relative()
                                .when_some(hover_progress, |d, progress| {
                                    d.child(
                                        div()
                                            .absolute()
                                            .left(px(6.))
                                            .right(px(6.))
                                            .bottom(px(1.))
                                            .h(px(2.5))
                                            .rounded(px(2.))
                                            .bg(rgba((t.accent << 8) | 0x30))
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(relative(progress.clamp(0.08, 1.0)))
                                                    .rounded(px(2.))
                                                    .bg(rgb(t.accent)),
                                            ),
                                    )
                                })
                                .tooltip(tab_hint::live(cx.weak_entity(), move |browser, cx| {
                                    browser.tabs.iter().find(|tab| tab.session.id == tab_session)
                                        .map(|tab| tab.strip_hint(cx))
                                }))
                                .when(source_placeholder, |d| {
                                    let lifted = self.functionality.insertion.borrow().source_lifted(2,tab_session);
                                    d.opacity(if lifted { 0. } else { 0.35 })
                                })
                                .block_mouse_except_scroll().track_focus(&focus)
                                .on_mouse_down(MouseButton::Left,move|e:&MouseDownEvent,w,cx|{
                                    tab_detach::observe_tab_down(tab_session,e,w,cx);
                                })
                                .on_mouse_down(MouseButton::Middle,cx.listener(move|s,_,_,cx|{
                                    s.close_named_tab(tab_session,cx);cx.stop_propagation();
                                }))
                                .on_mouse_down(MouseButton::Right,cx.listener(move|s,e:&MouseDownEvent,w,cx|{
                                    s.tab_context(Some(tab_session),e.position,w,cx);cx.stop_propagation();
                                }))
                                .on_drag(
                                    self.captured_tab_drag(i, cx),
                                    move |d: &navigation::TabDrag, offset, w, cx| {
                                        tab_detach::arm(d,w,cx);
                                        let mut data=drag_preview.clone();
                                        data.pick_x=f32::from(offset.x);
                                        #[cfg(windows)]
                                        { data.pick_y = f32::from(offset.y); data.overlay = Some(Default::default()); }
                                        let preview=cx.new(|_| data);
                                        tab_detach::bind_preview(d,&preview,w,cx);
                                        preview
                                    },
                                )
                                .on_drag_move(cx.listener(move |s, e: &DragMoveEvent<FileDrag>, w, cx| {
                                    if let Some(folder) = &hint_folder {
                                        drag_destination::offer(e, w, cx, folder, 1, e.bounds);
                                    }
                                    if is_directory { s.file_tab_hover_move(tab_session,e,w,cx); }
                                }))
                                .on_drag_move(cx.listener(move |s, e: &DragMoveEvent<workspace_host::FolderTabDrag>, w, cx| {
                                    let drag = e.drag(cx);
                                    if !drag.handled.get() && drag.can_leave_pane() {
                                        s.tab_drag_hover_move(tab_session, None, e.bounds, e.event.position, w, cx);
                                    }
                                }))
                                .on_drag_move(cx.listener(move |s, e: &DragMoveEvent<workspace_host::PaneTitleDrag>, w, cx| {
                                    s.tab_drag_hover_move(tab_session, None, e.bounds, e.event.position, w, cx);
                                }))
                                .on_drop(cx.listener(move |s, d: &navigation::TabDrag, w, cx| {
                                    s.motion_tab_drop(d, Some(tab_session), w, cx)
                                }))
                                .on_drop(cx.listener(move |s, d: &workspace_host::PaneTitleDrag, _, cx| {
                                    workspace_host::drop_onto_tabs(s, d, Some(tab_session), cx)
                                }))
                                .on_drop(cx.listener(move |s, d: &workspace_host::FolderTabDrag, _, cx| {
                                    workspace_host::drop_folder_tab_onto_tabs(s, d, Some(tab_session), cx)
                                }))
                                .on_click(cx.listener(move |s, event: &ClickEvent, window, cx| {
                                    if event.standard_click() { s.activate_top_tab_from_strip(tab_session, window, cx); }
                                    cx.stop_propagation();
                                }))
                                .on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                                    if !key_focus.is_focused(window) || event.keystroke.modifiers.modified() { return; }
                                    let Some(direction) = tab_interaction::policy::keyboard_tab_direction(&event.keystroke.key) else { return; };
                                    s.step_top_tab_from_strip(tab_session, direction, window, cx);
                                    cx.stop_propagation();
                                }))
                                .on_drop(cx.listener(move |s, files: &ExternalPaths, _, cx| {
                                    if is_directory {
                                        if target_id.is_some() {
                                            s.external_checked(
                                                files,
                                                target.clone(),
                                                target_id,
                                                CommandOrigin::Tab,
                                                cx,
                                            )
                                        } else {
                                            s.operation_error(
                                                fm_settings::localization::tr("目录目标尚未就绪，未投放文件").into(),
                                                cx,
                                            )
                                        }
                                    }
                                }))
                                .when(is_directory, |face| face.on_drop(cx.listener(move |s, files: &FileDrag, w, cx| {
                                    if target_id.is_some() {
                                        s.drop_files_checked(
                                            files,
                                            for_internal.clone(),
                                            target_id,
                                            w.modifiers(),
                                            CommandOrigin::Tab,
                                            cx,
                                        )
                                    } else {
                                        s.operation_error(fm_settings::localization::tr("目录目标尚未就绪，未投放文件").into(), cx)
                                    }
                                })))
                                .when(tab.kind == TabKind::Recycle, |face| self.recycle_file_drop_target(face, CommandOrigin::Tab, 3, cx));
                            #[cfg(test)] let face=real_gpui_tab_tests::observe_source(face,tab_session);
                            face},
                            100 + i as u64,
                            1,
                            fm_platform_windows::accessibility::Role::Tab,
                            accessible_label,
                            Some(semantic::Route::Button { key: "activate-tab", run: std::rc::Rc::new(move |s, cx| {
                                s.activate_page_host(tab_session, cx);
                            }) }),
                            Some(focus),
                            &frame,
                        )
                        .selected(active).into_any_element();
                        self.motion_tab_target(Some(tab_session),item,w,cx)
        }).collect::<Vec<_>>();
        // The expanding slot accepts file drops, but its blank remainder must
        // not occlude the caption hitbox. Only the + button is a client target.
        // The insertion wrapper measures an auto-height face. A percentage
        // height here cannot provide that face with a definite cross size, so
        // the + may bottom-align at its button height rather than center on tabs.
        let add_button = self.tab_folder_drop_target(
            div().id("new-tab-button-hit-area").occlude().flex_shrink_0()
                .on_drop(cx.listener(|s, d: &workspace_host::PaneTitleDrag, _, cx| {
                    workspace_host::drop_onto_tabs(s, d, None, cx)
                }))
                .on_drop(cx.listener(|s, d: &workspace_host::FolderTabDrag, _, cx| {
                    workspace_host::drop_folder_tab_onto_tabs(s, d, None, cx)
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(|s, event: &MouseDownEvent, window, cx| {
                    s.tab_context(None, event.position, window, cx); cx.stop_propagation();
                }))
                .child(self.icon_button("new-tab", "＋", |s, cx| s.new_navigation_tab(cx), cx)),
            None, cx,
        );
        let new_tab = self.tab_folder_drop_target(div().id("new-tab-hit-area").w_full()
            .h(px(tab_metrics.tab_height)).flex().items_center()
            .on_drop(cx.listener(|s, d: &workspace_host::PaneTitleDrag, _, cx| {
                workspace_host::drop_onto_tabs(s, d, None, cx)
            }))
            .on_drop(cx.listener(|s, d: &workspace_host::FolderTabDrag, _, cx| {
                workspace_host::drop_folder_tab_onto_tabs(s, d, None, cx)
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(|s, event: &MouseDownEvent, window, cx| {
                s.tab_context(None, event.position, window, cx); cx.stop_propagation();
            }))
            .child(add_button), None, cx);
        let controls = if has_window_controls {
            let win_controls = self.render_window_controls(&frame, cx);
            #[cfg(windows)]
            let elevated = fm_platform_windows::elevation::is_elevated();
            #[cfg(not(windows))]
            let elevated = false;
            if elevated {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .px(px(7.))
                            .py(px(2.))
                            .rounded(px(999.))
                            .border_1()
                            .border_color(rgba(0xF59E0B70))
                            .bg(rgba(0xF59E0B22))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(if crate::ui_style::color_math::dark_surface(t.canvas) { 0xFCD34D } else { 0xB45309 }))
                            .child(fm_settings::localization::tr("管理员")),
                    )
                    .child(win_controls)
                    .into_any_element()
            } else {
                win_controls
            }
        } else {
            div().into_any_element()
        };
        let new_tab=self.motion_tab_target(None,new_tab.into_any_element(),w,cx);
        let owns_caption = self.workspace.as_ref().is_none_or(|binding| binding.embedded.is_none());
        let wheel_switches = owns_caption && self.preferences.read(cx).prefs.workspace.wheel_switches_tabs;
        // Own hitbox excludes ancestor tab/file drop targets from this caption region.
        let caption_reserve = div().id("tab-strip-caption-drag").size_full()
            .when(wheel_switches, |d| d.block_mouse_except_scroll())
            .when(!wheel_switches, |d| d.occlude())
            .when(owns_caption, |d| d.window_control_area(WindowControlArea::Drag))
            .on_mouse_up(MouseButton::Right, cx.listener(|s, event: &MouseUpEvent, window, cx| {
                s.tab_context(None, event.position, window, cx);
                cx.stop_propagation();
            }));
        let tabs = chrome_ui::adaptive_tab_strip_in(self.render_tab_picker_trigger(cx), tab_items,
            new_tab, controls, &t, tab_divider, caption_reserve.into_any_element(),
            &self.approved_chrome.tab_strip_scroll)
            .when(wheel_switches, |d| d.capture_scroll_wheel(cx.listener(Self::wheel_top_tab_from_strip)))
            .on_scroll_wheel(cx.listener(|s, _, _, _| {
                // A user wheel gesture wins over a pending automatic reveal.
                s.approved_chrome.tab_strip_scroll_epoch = s.approved_chrome.tab_strip_scroll_epoch.wrapping_add(1);
            }))
            // Hosted Browsers still mount a visible strip; embedded pane
            // Browsers do not own caption chrome.
            .when(self.workspace.as_ref().is_none_or(|binding| binding.embedded.is_none()), |d| d.window_control_area(WindowControlArea::Drag))
            .on_drop(cx.listener(|s, d: &navigation::TabDrag, w, cx| s.motion_tab_drop(d, None, w, cx)))
            .on_mouse_down(MouseButton::Right,cx.listener(|s,e:&MouseDownEvent,w,cx|{
                s.tab_context(None,e.position,w,cx);cx.stop_propagation();
            }));
        let tabs = if self.is_picker() {
            self.render_picker_header(&t, &frame, cx)
        } else {
            tabs.relative().child(tab_detach::surface(cx.weak_entity(), t.accent)).into_any_element()
        };
        if self.profile_compat.open {
            let page=self.render_compat_manager(&frame,cx);
            return workspace_host::mount_panes(self,tabs,page,w,cx);
        }
        if matches!(self.tags.mode, host_tags::Mode::Results(_)) {
            let picker_footer = self.is_picker().then(|| self.render_picker_footer(&t, &frame, w, cx));
            let filtered = self.render_tag_file_browser(tabs, density, viewport_width, content_width, sidebar_width, &frame, w, cx);
            return div().size_full().relative().flex().flex_col()
                .child(div().flex_1().min_h_0().child(filtered))
                .children(picker_footer)
                .when_some(lock_owners_popup, |d, panel| d.child(deferred(panel).with_priority(110)))
                .when_some(transfer_overlays, |d, panel| d.child(deferred(panel).with_priority(122)))
                .when_some(chrome_popup, |d, menu| d.child(deferred(menu).with_priority(100))).into_any_element();
        }
        if matches!(self.tabs[self.active].kind, TabKind::Home | TabKind::Space) {
            let picker_footer = self.is_picker().then(|| self.render_picker_footer(&t, &frame, w, cx));
            let ntfs_banner = self.render_ntfs_first_run_banner(cx);
            let page=div().size_full().relative().flex().flex_col()
                .font(ui_style::font(&t)).text_size(px(t.font_size)).text_color(rgb(t.text))
                .children(ntfs_banner)
                .child(div().flex_1().min_h_0().child(self.render_home_page(div().h(px(0.)), &frame, w, cx)))
                .children(picker_footer)
                .child(self.render_settings_operation_feedback(&frame, w, cx))
                .when_some(self.render_tag_selection_card(&frame, w, cx), |d, card| d.child(deferred(card).with_priority(125)))
                .when_some(lock_owners_popup, |d, panel| d.child(deferred(panel).with_priority(110)))
                .when_some(properties_popup, |d, panel| d.child(deferred(panel).with_priority(111)))
                .when_some(command_palette_popup, |d, panel| d.child(deferred(panel).with_priority(126)))
                .when_some(transfer_overlays, |d, panel| d.child(deferred(panel).with_priority(122)))
                .when_some(chrome_popup, |d, menu| d.child(deferred(menu).with_priority(100))).into_any_element();
            return workspace_host::mount_panes(self,tabs,page,w,cx);
        }
        if self.tabs[self.active].kind == TabKind::Recycle {
            let picker_footer = self.is_picker().then(|| self.render_picker_footer(&t, &frame, w, cx));
            let page=div().size_full().relative().flex().flex_col()
                .font(ui_style::font(&t)).text_size(px(t.font_size)).text_color(rgb(t.text))
                .child(div().flex_1().min_h_0().child(self.render_recycle_page(top,&frame,w,cx)))
                .children(picker_footer)
                .child(self.render_settings_operation_feedback(&frame, w, cx))
                .when_some(self.render_tag_selection_card(&frame, w, cx), |d, card| d.child(deferred(card).with_priority(125)))
                .when_some(lock_owners_popup, |d, panel| d.child(deferred(panel).with_priority(110)))
                .when_some(properties_popup, |d, panel| d.child(deferred(panel).with_priority(111)))
                .when_some(command_palette_popup, |d, panel| d.child(deferred(panel).with_priority(126)))
                .when_some(transfer_overlays, |d, panel| d.child(deferred(panel).with_priority(122)))
                .when_some(chrome_popup, |d, menu| d.child(deferred(menu).with_priority(100))).into_any_element();
            return workspace_host::mount_panes(self,tabs,page,w,cx);
        }
        if self.tabs[self.active].kind == TabKind::Settings {
            let available = (panel_width - content_sidebar - 1.).max(1.);
            let body = self.render_settings(available, w, &frame, cx);
            let sidebar = self.render_main_sidebar(density, viewport_width, &frame, cx);
            let sidebar = if workspace_host::panel_mode(self) { sidebar } else {
                workspace_host::resizable_sidebar(self, sidebar, sidebar_width, &frame, cx)
            };
            let navigation = self.render_global_page_navigation(viewport_width, &frame, w, cx);
            let status = chrome_ui::status("", self.render_main_recent(&frame, cx), &t).into_any_element();
            let shell = workspace_host::page_shell(self, chrome_ui::ShellSlots {
                tabs: div().h(px(0.)).into_any_element(), navigation, sidebar,
                bookmarks: self.render_bookmark_bar(viewport_width, sidebar_width, w, cx),
                toolbar: div().into_any_element(), collection: None, content: body, preview: None, status,
            }, &t, w, cx);
            let font_popup = self.render_font_picker(w, &frame, cx);
            let feedback = self.render_settings_operation_feedback(&frame,w,cx);
            let root=main_chrome::workspace_actions(div(), cx).size_full().relative().flex().flex_col().text_color(rgb(t.text)).font(ui_style::font(&t)).text_size(px(t.font_size)).track_focus(&self.focus).key_context("Browser")
                .on_action(cx.listener(|s,_:&NewTab,_,cx|s.new_navigation_tab(cx)))
                .on_action(cx.listener(|s,_:&NewFileWindow,_,cx|workspace_host::open_from_browser(s,false,cx)))
                .on_action(cx.listener(|s,_:&SplitWorkspace,_,cx|workspace_host::request_split(s,cx)))
                .on_action(cx.listener(|s,_:&BackDirectory,_,cx|s.history(false,cx)))
                .on_action(cx.listener(|s,_:&ForwardDirectory,_,cx|s.history(true,cx)))
                .on_action(cx.listener(|s,_:&PinCurrent,_,cx|s.pin_current(cx)))
                .on_action(cx.listener(|s,_:&ShiftTabLeft,w,cx|s.shift_tab_from_focus(false,w,cx)))
                .on_action(cx.listener(|s,_:&ShiftTabRight,w,cx|s.shift_tab_from_focus(true,w,cx)))
                .on_action(cx.listener(|s,_:&OpenSettings,_,cx|s.open_settings(cx)))
                .on_action(cx.listener(|s,_:&CloseTab,_,cx|s.close_active_tab(cx)))
                .on_action(cx.listener(|s,_:&FocusAddress,w,cx|s.focus_address(w,cx)))
                .on_action(cx.listener(|s,_:&NewSearch,w,cx|{s.focus_settings_search(w,cx)}))
                .on_action(cx.listener(|s,_:&ReopenClosedTab,_,cx|s.reopen_closed_tab(cx)))
                .on_action(cx.listener(|s,_:&SleepTab,_,cx|s.sleep_active_tab(cx)))
                .on_action(cx.listener(|s,_:&CancelTask,w,cx|{if !s.dismiss_transfer_popups(cx) && !s.dismiss_lock_owners(w,cx) && !s.cancel_address_edit(w,cx) && !s.dismiss_context_popup(cx) && !s.close_active_settings_picker(cx){s.close_font_picker(cx);}cx.stop_propagation();}))
                .on_key_down(cx.listener(|s,e:&KeyDownEvent,_,cx|{if s.operation_decision_open(cx){return;}if s.font_picker_key(&e.keystroke.key,e.is_held,cx){cx.stop_propagation();return;}if matches!(e.keystroke.key.as_str(),"pagedown"|"pageup"){let (category,scroll)=s.settings_category_scroll(cx);let old=scroll.offset();let maximum=scroll.max_offset();let next=(old.y+px(if e.keystroke.key=="pagedown"{-200.}else{200.})).clamp(-maximum.height,px(0.));scroll.set_offset(point(old.x.clamp(-maximum.width,px(0.)),next));record(serde_json::json!({"event":"settings_scroll","category":category,"y":f32::from(scroll.offset().y)}));cx.notify();}}))
                .capture_key_down(cx.listener(|s, e:&KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" && !e.is_held && s.dismiss_transfer_popups(cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if s.operation_decision_open(cx) { return; }
                    let key = e.keystroke.key.as_str();
                    let mods = e.keystroke.modifiers;
                    if let Some(page) = s.active_settings_presentation() {
                        let handler = page.read(cx).list_shortcut.clone();
                        if let Some(handler) = handler { handler(e, cx); }
                    }
                    if mods.control && mods.shift && !mods.alt && !mods.platform && key == "z" {
                        if !e.is_held { s.step_preferences(true, cx); }
                        cx.stop_propagation();
                    }
                }))
                .child(shell).child(feedback).children(font_popup)
                .when_some(lock_owners_popup, |d, panel| d.child(deferred(panel).with_priority(110)))
                .when_some(transfer_overlays, |d, panel| d.child(deferred(panel).with_priority(122)))
                .when_some(chrome_popup, |d, menu| d.child(deferred(menu).with_priority(100)));
            let root = self.with_operation_decision(root, w, &frame, cx);
            let page = semantic::element(root, 1, 1, fm_platform_windows::accessibility::Role::Window,
                "FilesMate", None, None, &frame).root(workspace_host::pane_native_bridge(self)).into_any_element();
            return workspace_host::mount_panes(self,tabs,page,w,cx);
        }
        let sidebar = self.render_main_sidebar(density, viewport_width, &frame, cx);
        let sidebar = workspace_host::resizable_sidebar(self,sidebar,sidebar_width,&frame,cx);
        let list = self.render_directory_view(count, &frame, cx);
        let (rail_width, rail_height) = self.directory_marquee.viewport.get()
            .map_or((content_width, f32::from(w.viewport_size().height) - 160.),
                |b| (f32::from(b.size.width), f32::from(b.size.height)));
        let alphabet = self.render_alphabet_rail(rail_width, rail_height, &t, w, &frame, cx);
        let (alphabet_lane, alphabet_overlay) = if alphabet_lane_width > 0. {
            (alphabet, None)
        } else {
            (None, alphabet)
        };
        let body_view = self.body_results(cx);
        let body_layout = body_view.as_ref().map(|v| {
            let state = v.read(cx);
            (self.body_geometry(state,cx), state.hits().len(), state.ticket(), v.entity_id())
        });
        let scrollbar = if let Some((g, n, ticket, view)) = body_layout {
            self.list_scrollbar_for(n,g,Some(ListScrollSource::Body {session:self.tabs[self.active].session.id,ticket,view}),&t,&frame,Some(w),cx)
        } else {self.list_scrollbar(self.directory_display_count(count), &t, &frame, w, cx)};
        let header_height = if self.tabs[self.active].geometry.kind == views::LayoutKind::Details {
            views::presentation::header_height(&self.view_presentation_theme(cx))
        } else { 0. };
        let scrollbar = div().w(px(12.)).h_full().flex_shrink_0().flex().flex_col()
            .child(div().h(px(header_height)).flex_shrink_0())
            .child(div().flex_1().min_h_0().child(scrollbar));
        let layout = self.view_columns(cx);
        let width = if self.tabs[self.active].geometry.kind == views::LayoutKind::Details {
            layout.content_width
        } else if self.tabs[self.active].geometry.kind == views::LayoutKind::List {
            body_layout.map_or_else(|| self.tabs[self.active].geometry.horizontal_extent(self.directory_display_count(count)), |(g,n,_,_)| g.horizontal_extent(n))
        } else {
            content_width
        };
        let horizontal = self.tabs[self.active].horizontal.clone();
        let header_owner = self.tabs[self.active].session.id;
        let header_source = self.tabs[self.active].view.as_ref().map(search_ui::ResultIdentity::from_view);
        let search_header = self.tabs[self.active].options.search.as_ref().map(|saved| {
            let current = views::header_columns::from_id(&saved.sort);
            let descending = saved.descending;
            views::SearchHeader {
                column: current,
                descending,
                run: std::rc::Rc::new(move |column, s, cx| {
                    let Some(id) = views::header_columns::id(column) else {
                        return;
                    };
                    let Some(sort) = fm_query::ordering::SortColumn::from_id(id) else {
                        return;
                    };
                    let Some(source) = header_source else { return; };
                    s.sort_search_header(header_owner, source, sort,
                        views::header_columns::descending_for_click(current, descending, column), cx);
                }),
            }
        });
        let header = self.render_view_header_with_search(search_header, &frame, cx);
        let drop_root_external = if page_search || !self.directory_projection_current() { None } else { self.tabs[self.active].root_file.clone() };
        let drop_root_internal = drop_root_external.clone();
        let drop_root_remote = drop_root_external.clone();
        let drop_root_attachments = drop_root_external.clone();
        let drop_root_hint = drop_root_external.clone();
        let drop_root_remote_hint = drop_root_remote.clone();
        let drop_root_owner = cx.weak_entity();
        let tab = &self.tabs[self.active];
        // Navigation can retain the old list until the destination is ready.
        // Keep its identity until the real first page commits.
        let displayed = tab.navigation_frame.as_ref()
            .map_or(tab.session.directory.as_path(), |frame| frame.source.as_path());
        let transition = self.approved_chrome.view_transition.observe(
            tab.session.id, displayed, tab_motion_at, ui_style::content_duration(&t),
            self.preferences.read(cx).prefs.folder_transition_animation);
        let list = if let Some(sample) = transition {
            ui_style::appear_content_switch(
                div().flex_1().min_h_0().w_full().flex().flex_col().child(list), sample, w,
            ).into_any_element()
        } else {
            list
        };
        let table = div().flex().flex_col().flex_1().min_w_0().min_h_0()
            .child(div().relative().flex().flex_1().min_w_0().min_h_0()
                .child(div()
                    .id("details-horizontal")
                    .min_w_0()
                    .flex_1()
                    .h_full()
                    .min_h_0()
                    .overflow_x_scroll()
                    // Vertical wheel events belong to the row list. GPUI's
                    // default axis fallback otherwise also pans this table.
                    .when(self.tabs[self.active].geometry.kind == views::LayoutKind::Details, |mut d| {
                        d.style().restrict_scroll_to_axis = Some(true);
                        d
                    })
                    .track_scroll(&horizontal)
                    .child(div().w(px(width)).min_w_full().flex_shrink_0().h_full()
                        .flex().flex_col().child(header).child(list)))
                .child(scrollbar)
                .children(alphabet_overlay))
            .child(self.render_horizontal_scrollbar(self.tabs[self.active].geometry, width, &frame, cx));
        let ntfs_banner = self.render_ntfs_first_run_banner(cx);
        let body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .children(ntfs_banner)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .bg(crate::ui_style::surface(&t, t.panel))
                            .when(self.is_primary && self.tabs[self.active].geometry.kind == views::LayoutKind::Details, |d| {
                                let local_dual_active = self.remote_drawer_visible(cx) && !self.transfer_ui.remote_drawer.active;
                                views::presentation::details_surface(d, &t)
                                    .when(local_dual_active, |s| s.border_color(rgba((t.accent << 8) | 0x55)))
                            })
                            .child(table)
                            .children(alphabet_lane)
                    .on_mouse_down(MouseButton::Right,cx.listener(move |s,e:&MouseDownEvent,w,cx| {
                        if !page_search && s.open_directory_background_shell(e.position,w,cx) {
                            cx.stop_propagation();
                            return;
                        }
                        if s.is_primary {
                            s.approved_chrome.anchors.insert("directory-blank-menu",e.position);
                            s.queue_main_menu("directory-blank-menu",cx);
                        }else{s.open_view_menu_at(e.position,cx);}
                        cx.stop_propagation();
                    }))
                    // Search results have no root directory drop target; a
                    // verified folder result keeps its own row-level handler.
                    .when(!page_search, |surface| surface.on_drag_move(move |e: &DragMoveEvent<FileDrag>, w, cx| {
                        if let Some(folder) = &drop_root_hint {
                            drag_destination::offer(e, w, cx, folder, 0, e.bounds);
                        }
                    })
                    .on_drag_move(move |e: &DragMoveEvent<transfer_ui::RemoteFileDrag>, w, cx| {
                        if let Some(folder) = &drop_root_remote_hint
                            && drop_root_owner.upgrade().is_some_and(|owner| {
                                owner.read(cx).can_hint_remote_drop(e.drag(cx), folder, cx)
                            })
                        {
                            drag_destination::offer_remote(e, w, cx, folder, 0, e.bounds);
                        }
                    })
                    .on_drop(cx.listener(move |s, files: &ExternalAttachments, _, cx| {
                        if let Some(target) = drop_root_attachments.clone() {
                            s.drop_external_attachments(files, target, cx);
                        }
                        cx.stop_propagation();
                    }))
                    .on_drop(cx.listener(move |s, files: &transfer_ui::RemoteFileDrag, _, cx| {
                        if let Some(target) = drop_root_remote.clone() {
                            s.remote_drop_into_local(files, target, cx);
                        } else {
                            s.operation_error(fm_settings::localization::tr("目录目标尚未就绪，未投放文件").into(), cx);
                        }
                        cx.stop_propagation();
                    }))
                    .on_drop(cx.listener(move |s, files: &ExternalPaths, _, cx| {
                        if let Some(target) = drop_root_external.clone() {
                            s.external_checked(
                                files,
                                target.path,
                                Some(target.id),
                                CommandOrigin::ExternalDrop,
                                cx,
                            );
                        } else {
                            s.operation_error(fm_settings::localization::tr("目录目标尚未就绪，未投放文件").into(), cx)
                        }
                    }))
                    .on_drop(cx.listener(move |s, files: &FileDrag, w, cx| {
                        if let Some(target) = drop_root_internal.clone() {
                            s.drop_files_checked(
                                files,
                                target.path,
                                Some(target.id),
                                w.modifiers(),
                                CommandOrigin::List,
                                cx,
                            );
                        } else {
                            s.operation_error(fm_settings::localization::tr("目录目标尚未就绪，未投放文件").into(), cx)
                        }
                    }))),
            ),
            );
        // Local search belongs to this Browser's pane, including while another
        // pane contributes the shared window chrome. Keep its existing editor entity.
        let pane_local_search=local_search && workspace_host::panel_mode(self);
        if local_search {
            let owner=cx.entity().downgrade();let session=self.tabs[self.active].session.id;
            self.search_panel.update(cx,|panel,_|panel.bind_local_scope_owner(owner,session));
        }
        let body=if pane_local_search {
            div().w_full().flex_1().min_w_0().min_h_0().flex().flex_col()
                .child(div().w_full().min_w_0().flex_shrink_0().flex().flex_col().px(px(t.gap * 1.5)).pb(px(t.gap))
                    .child(search_ui::SearchPanel::render_local_in_frame(&self.search_panel,&frame,cx)))
                .child(body).into_any_element()
        } else {body.into_any_element()};
        let body = self.mount_search_page_body(body, &frame, w, cx);
        let hub = self.operations.read(cx);
        let undo_depth = hub.undo_depth;
        let busy = hub.busy || self.tabs[self.active].session.state == LoadState::Loading;
        let navigation = if page_search {
            self.render_search_page_navigation(viewport_width,&frame,w,cx)
        } else if local_search {
            self.render_main_location_navigation(viewport_width, &frame, w, cx)
        } else { self.render_main_navigation(viewport_width, &frame, w, cx) };
        let show_tree_tools = self.tree_tools && !local_search;
        let collection = div().flex().flex_col().flex_shrink_0()
                            .when(local_search && !pane_local_search, |d| {
                                d.child(div().px(px(t.gap * 1.5)).pb(px(t.gap)).child(
                                    search_ui::SearchPanel::render_local_in_frame(
                                        &self.search_panel,
                                        &frame,
                                        cx,
                                    ),
                                ))
                            })
                            .child(self.render_collection_panel(w,&frame,cx))
                            .when(show_tree_tools, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap_2()
                                        .px_3()
                                        .child(self.button(
                                            "query-grammar",
                                            if self.tabs[self.active].options.query_extended {
                                                fm_settings::localization::tr("增强语法：AND OR NOT 括号")
                                            } else {
                                                fm_settings::localization::tr("旧版语法：| !")
                                            },
                                            |s, cx| {
                                                s.tabs[s.active].options.query_extended =
                                                    !s.tabs[s.active].options.query_extended;
                                                s.submit_search_panel(cx);
                                            },
                                            cx,
                                        ))
                                        .child(self.button(
                                            "query-case",
                                            if self.tabs[self.active].options.query_case {
                                                fm_settings::localization::tr("区分大小写：开")
                                            } else {
                                                fm_settings::localization::tr("区分大小写：关")
                                            },
                                            |s, cx| {
                                                s.tabs[s.active].options.query_case =
                                                    !s.tabs[s.active].options.query_case;
                                                s.submit_search_panel(cx);
                                            },
                                            cx,
                                        ))
                                        .child(self.button(
                                            "query-path",
                                            if self.tabs[self.active].options.query_path {
                                                fm_settings::localization::tr("匹配路径：开")
                                            } else {
                                                fm_settings::localization::tr("匹配路径：关")
                                            },
                                            |s, cx| {
                                                s.tabs[s.active].options.query_path =
                                                    !s.tabs[s.active].options.query_path;
                                                s.submit_search_panel(cx);
                                            },
                                            cx,
                                        ))
                                        .child(self.button(
                                            "query-regex",
                                            if self.tabs[self.active].options.query_regex {
                                                fm_settings::localization::tr("正则：开")
                                            } else {
                                                fm_settings::localization::tr("正则：关")
                                            },
                                            |s, cx| {
                                                s.tabs[s.active].options.query_regex =
                                                    !s.tabs[s.active].options.query_regex;
                                                s.submit_search_panel(cx);
                                            },
                                            cx,
                                        )),
                                )
                            })
                            .when(show_tree_tools, |d| {
                                d.child(
                                    div()
                                        .px_3()
                                        .pb_2()
                                        .flex()
                                        .flex_wrap()
                                        .gap_2()
                                        .child(self.button(
                                            "scope-dir",
                                            fm_settings::localization::tr("当前目录"),
                                            |s, cx| s.scope(SearchScope::Directory, cx),
                                            cx,
                                        ))
                                        .child(self.button(
                                            "scope-tree",
                                            fm_settings::localization::tr("包含子树"),
                                            |s, cx| s.scope(SearchScope::Subtree, cx),
                                            cx,
                                        ))
                                        .child(self.button(
                                            "scope-global",
                                            fm_settings::localization::tr("全局（登记根）"),
                                            |s, cx| s.scope(SearchScope::Global, cx),
                                            cx,
                                        ))
                                        .child(fm_settings::localization::format("范围：{}", &[("0", format!("{}", match self.search_panel.read(cx).snapshot(cx).scope_id.as_str() {
                                                "directory" => fm_settings::localization::tr("当前目录"),
                                                "subtree" => fm_settings::localization::tr("当前目录及子树"),
                                                _ => fm_settings::localization::tr("已登记根；不代表所有磁盘"),
                                            }))])),
                                )
                            })
                            .when(self.menu, |d| {
                                d.child(
                                    div()
                                        .id("command-menu-scroll")
                                        .max_h(px(220.))
                                        .overflow_y_scroll()
                                        .px_3()
                                        .py_2()
                                        .flex()
                                        .gap_2()
                                        .bg(crate::ui_style::surface(&t, t.panel))
                                        .flex_wrap()
                                        .when(!self.preview_sidebar, |d| d.child(self.button(
                                            "preview", fm_settings::localization::tr("独立预览"), |s, cx| { s.menu = false; s.preview_popup(cx); }, cx,
                                        )))
                                        .child(self.render_tab_commands(cx))
                                        .child(self.render_toolbar_overflow(cx))
                                        .child(self.render_folder_size_commands(cx))
                                        .children(self.render_shell_commands(
                                            &[
                                                ("system-open", SystemCommand::Open),
                                                ("system-open-with", SystemCommand::OpenWith),
                                                ("system-reveal", SystemCommand::Reveal),
                                                ("system-properties", SystemCommand::Properties),
                                                ("system-copy-path", SystemCommand::CopyPath),
                                                ("system-explorer", SystemCommand::Explorer),
                                                ("system-terminal", SystemCommand::Terminal),
                                            ],
                                            cx,
                                        ))
                                        .child(self.button(
                                            "clipboard-copy",
                                            fm_settings::localization::tr("复制"),
                                            |s, cx| {
                                                s.capture_action(
                                                    CapturedAction::Clipboard(false),
                                                    cx,
                                                )
                                            },
                                            cx,
                                        ))
                                        .child(self.button(
                                            "clipboard-cut",
                                            fm_settings::localization::tr("剪切"),
                                            |s, cx| {
                                                s.capture_action(
                                                    CapturedAction::Clipboard(true),
                                                    cx,
                                                )
                                            },
                                            cx,
                                        ))
                                        .child(self.button(
                                            "clipboard-paste",
                                            fm_settings::localization::tr("粘贴"),
                                            |s, cx| s.paste_files(cx),
                                            cx,
                                        ))
                                        .child(self.button(
                                            "batch-rename",
                                            fm_settings::localization::tr("批量重命名"),
                                            |s, cx| {
                                                s.selected_command(
                                                    FileCommand::BatchRename {
                                                        rule: RenameRule::default(),
                                                        targets: Vec::new(),
                                                    },
                                                    CommandOrigin::Menu,
                                                    cx,
                                                )
                                            },
                                            cx,
                                        ))
                                        .child(self.button(
                                            "rename",
                                            fm_settings::localization::tr("重命名"),
                                            |s, cx| {
                                                s.selected_command(
                                                    FileCommand::Rename {
                                                        name: String::new(),
                                                    },
                                                    CommandOrigin::Menu,
                                                    cx,
                                                )
                                            },
                                            cx,
                                        ))
                                        .child(self.render_new_file_menu(cx))
                                        .child(self.button(
                                            "recycle",
                                            fm_settings::localization::tr(if self.preferences.read(cx).prefs.operations.permanent_delete {
                                                "operation.permanent_delete"
                                            } else { "移到回收站" }),
                                            |s, cx| {
                                                s.selected_command(
                                                    FileCommand::Recycle,
                                                    CommandOrigin::Menu,
                                                    cx,
                                                )
                                            },
                                            cx,
                                        ))
                                        .child(self.button(
                                            "undo",
                                            &fm_settings::localization::format("撤销 ({undo_depth})", &[("undo_depth", format!("{}", undo_depth))]),
                                            |s, cx| s.undo_recent(cx),
                                            cx,
                                        )),
                                )
                            })
                            .when(self.naming.is_some() && self.workspace_policy.inline_rename.is_none() && self.workspace_policy.inline_create.is_none(), |d| {
                                d.child(
                        div()
                            .px_3()
                            .py_2()
                            .flex()
                            .gap_2()
                            .bg(crate::ui_style::surface(&t, t.raised))
                            .child(
                                div().w(px(320.)).child(
                                    self.render_inline_name_editor(1,&frame,cx),
                                ),
                            )
                            .child(self.button(
                                "name-ok",
                                fm_settings::localization::tr("确认名称"),
                                |s, cx| s.submit_name(cx),
                                cx,
                            ))
                            .child(self.button(
                                "name-cancel",
                                fm_settings::localization::tr("取消命名"),
                                |s, cx| {
                                    s.naming = None;
                                    cx.notify();
                                },
                                cx,
                            )),
                    )
                            })
                            .when(self.menu, |d| {
                                d.child(
                                    div()
                                        .px_3()
                                        .py_2()
                                        .flex()
                                        .gap_2()
                                        .bg(crate::ui_style::surface(&t, t.panel))
                                        .child(self.button(
                                            "menu-copy",
                                            fm_settings::localization::tr("复制到目标"),
                                            |s, cx| {
                                                s.selected_operation(
                                                    OperationKind::Copy,
                                                    CommandOrigin::Menu,
                                                    cx,
                                                )
                                            },
                                            cx,
                                        ))
                                        .child(self.button(
                                            "menu-expand",
                                            fm_settings::localization::tr("展开全部"),
                                            |s, cx| s.expand(None, Expansion::All, cx),
                                            cx,
                                        ))
                                        .child(self.button(
                                            "menu-collapse",
                                            fm_settings::localization::tr("全部折叠"),
                                            |s, cx| s.expand(None, Expansion::Collapse, cx),
                                            cx,
                                        ))
                                        .child(self.button(
                                            "menu-depth",
                                            fm_settings::localization::tr("按层展开"),
                                            |s, cx| s.expand_depth(cx),
                                            cx,
                                        ))
                                        .child(self.button(
                                            "menu-move",
                                            fm_settings::localization::tr("移动到目标"),
                                            |s, cx| {
                                                s.selected_operation(
                                                    OperationKind::Move,
                                                    CommandOrigin::Menu,
                                                    cx,
                                                )
                                            },
                                            cx,
                                        )),
                                )
                            })
                            .when(show_tree_tools, |d| {
                                d.child(
                        div()
                            .px_3()
                            .pb_2()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(self.button(
                                "expand-all",
                                fm_settings::localization::tr("展开全部"),
                                |s, cx| s.expand(None, Expansion::All, cx),
                                cx,
                            ))
                            .child(self.button(
                                "collapse-all",
                                fm_settings::localization::tr("全部折叠"),
                                |s, cx| s.expand(None, Expansion::Collapse, cx),
                                cx,
                            ))
                            .child(
                                div().w(px(74.)).child(
                                    semantic::element(
                                        self.depth_input.clone(),
                                        6,
                                        1,
                                        fm_platform_windows::accessibility::Role::TextInput,
                                        fm_settings::localization::tr("展开层数"),
                                        Some(semantic::Route::Input(semantic::InputKind::Depth)),
                                        Some(self.depth_input.read(cx).focus.clone()),
                                        &frame,
                                    )
                                    .value(self.depth_input.read(cx).buffer.text.clone()),
                                ),
                            )
                            .child(self.button("depth", fm_settings::localization::tr("按层展开"), |s, cx| s.expand_depth(cx), cx))
                            .child(self.button(
                                "sort-name",
                                fm_settings::localization::tr("名称"),
                                |s, cx| {
                                    s.tabs[s.active].capture_sort_viewport();
                                    s.tabs[s.active].options.sort = SortKey::Name;
                                    s.apply_options(cx);
                                },
                                cx,
                            ))
                            .child(self.button(
                                "sort-size",
                                fm_settings::localization::tr("大小"),
                                |s, cx| {
                                    s.tabs[s.active].capture_sort_viewport();
                                    s.tabs[s.active].options.sort = SortKey::Size;
                                    s.apply_options(cx);
                                },
                                cx,
                            ))
                            .child(self.button(
                                "sort-modified",
                                fm_settings::localization::tr("修改时间"),
                                |s, cx| {
                                    s.tabs[s.active].capture_sort_viewport();
                                    s.tabs[s.active].options.sort = SortKey::Modified;
                                    s.apply_options(cx);
                                },
                                cx,
                            ))
                            .child(self.button(
                                "sort-type",
                                fm_settings::localization::tr("类型"),
                                |s, cx| {
                                    s.tabs[s.active].capture_sort_viewport();
                                    s.tabs[s.active].options.sort = SortKey::Type;
                                    s.apply_options(cx);
                                },
                                cx,
                            ))
                            .child(self.button(
                                "descending",
                                fm_settings::localization::tr("升/降序"),
                                |s, cx| {
                                    let tab=&mut s.tabs[s.active];
                                    let intent=tab.new_sort_viewport_intent();
                                    sort_viewport_intent::toggle_descending(&mut tab.sort_viewport,&mut tab.options,intent);
                                    tab.record_sort_capture("explicit-descending-toggle","new-user-intent");
                                    s.apply_options(cx);
                                },
                                cx,
                            ))
                            .child(
                                div().flex_1().child(
                                    semantic::element(
                                        self.filter_input.clone(),
                                        5,
                                        1,
                                        fm_platform_windows::accessibility::Role::TextInput,
                                        fm_settings::localization::tr("已读取目录树筛选"),
                                        Some(semantic::Route::Input(semantic::InputKind::Filter)),
                                        Some(self.filter_input.read(cx).focus.clone()),
                                        &frame,
                                    )
                                    .value(self.filter_input.read(cx).buffer.text.clone()),
                                ),
                            )
                            .child(self.button(
                                "filter",
                                fm_settings::localization::tr("筛选"),
                                |s, cx| {
                                    s.tabs[s.active].options.filter =
                                        s.filter_input.read(cx).buffer.text.clone();
                                    s.apply_options(cx);
                                },
                                cx,
                            )),
                    )
                            })
;
        let content = div().flex().flex_col().flex_1().min_h_0().min_w_0()
            .child(if self.batch_rename.is_some() { self.render_batch(&frame, content_width, w, cx) } else { body })
            .when(self.view_menu.open, |d| d.child(self.render_view_menu(w, cx)));
        let search_details=self.search_status_details_button(&frame,cx);
        let mut state = state;
        if let Some(notice) = self.body_results(cx).as_ref().map(|body| body.read(cx).query_notice())
            && !notice.is_empty()
        {
            state.push_str(" · ");
            state.push_str(notice);
        }
        let mut state = if let Some((_, message)) = &self.functionality.navigation_drop_notice {
            format!("{state} · {message}")
        } else { state };
        if self.remote_drawer_visible(cx)
            && self.transfer_ui.remote_drawer.source.is_some()
            && !self.transfer_ui.remote_drawer.needs_pairing
        {
            let rd = &self.transfer_ui.remote_drawer;
            let count = rd.entries.len().to_string();
            let summary = if rd.selection.len() > 0 {
                fm_settings::localization::format("{count} 项 · 已选 {selected_count} 项",
                    &[("count", count), ("selected_count", rd.selection.len().to_string())])
            } else {
                fm_settings::localization::format("{count} 项", &[("count", count)])
            };
            state.push_str(&format!(" · {} {} · {summary}",
                fm_settings::localization::tr("远端设备"), rd.title));
        }
        let status_content = div().min_w_0().truncate().child(state.clone()).into_any_element();
        let icon_zoom = self.render_footer_zoom(viewport_width, &t, w, &frame, cx);
        let status_actions = div().flex().min_w_0().items_center().gap(px(t.gap))
            .children(icon_zoom)
            .children(search_details)
            .child(self.render_main_recent(&frame,cx))
            .when(!page_search && self.tabs[self.active].options.query.is_some() && self.tabs[self.active].total > MAX_PAGE, |d| {
                d.child(fm_settings::localization::format("第 {} 页", &[("0", format!("{}", self.tabs[self.active].offset / MAX_PAGE + 1))]))
                    .child(self.icon_button("previous",fm_settings::localization::tr("上一页"),|s,cx|s.search(s.tabs[s.active].offset.saturating_sub(MAX_PAGE),cx),cx))
                    .child(self.icon_button("next",fm_settings::localization::tr("下一页"),|s,cx| {
                        let offset=s.tabs[s.active].offset+MAX_PAGE;
                        if offset<s.tabs[s.active].total {s.search(offset,cx);}
                    },cx))
            });
        let inspector = workspace_host::render_inspector(self,w,&frame,cx);
        let inspector = self.render_remote_drawer_or_inspector(inspector, w, cx);
        let status_bar = chrome_ui::status_with_content(status_content, status_actions.into_any_element(), &t)
            .when(t.explorer, |bar| bar.bg(ui_style::surface(&t, t.raised)));
        let (bookmarks_slot, status_slot) = if self.is_picker() {
            (div().into_any_element(), self.render_picker_footer(&t, &frame, w, cx))
        } else {
            (
                self.render_bookmark_bar(viewport_width, sidebar_width, w, cx),
                semantic::element(status_bar, 69640, 1, fm_platform_windows::accessibility::Role::Label, state, None, None, &frame).into_any_element(),
            )
        };
        let shell = workspace_host::pane_shell(self,tabs,chrome_ui::ShellSlots {
            tabs: div().h(px(0.)).into_any_element(), navigation, sidebar,
            bookmarks: bookmarks_slot, toolbar: top,
            collection: Some(collection.into_any_element()),
            content: content.into_any_element(), preview: inspector,
            status: status_slot,
        }, w, cx);
        let operation_decision = self.operation_decision_open(cx);
        let operation_overlay = self.render_operation_decision(w, &frame, cx);
        let isolate_file_actions = operation_decision || self.git_open() || self.tags.mode == host_tags::Mode::Selection
            || self.tags.inline_definition || self.properties.is_some();
        semantic::element(
            main_chrome::workspace_actions(div(), cx)
                .size_full()
                .relative()
                .flex()
                .flex_col()
                .bg(root_canvas_bg)
                .text_color(rgb(t.text))
                .font(ui_style::font(&t))
                .text_size(px(t.font_size))
                .track_focus(&self.focus)
                .key_context(host_tags::keyboard::root_context(isolate_file_actions))
                .when(isolate_file_actions, host_tags::keyboard::isolate_file_actions)
                .on_drag_move(cx.listener(|s, e: &DragMoveEvent<FileDrag>, w, cx| {
                    s.external_drag_move(e, w, cx)
                }))
                .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, w, cx| {
                    if workspace_host::resize_inspector(s,e,w,cx) {return;}
                    if e.pressed_button == Some(MouseButton::Left) {
                        s.drag_scroll(e.position.y, cx)
                    } else { s.scroll_drag = None }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|s, _, _, _| { s.scroll_drag = None; s.preview_resize = None; }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|s, _, _, _| { s.scroll_drag = None; s.preview_resize = None; }),
                )
                .when(operation_decision || self.git_open(),conflict_card::isolate_navigation)
                .on_action(cx.listener(|s, _: &NewTab, _, cx| s.new_navigation_tab(cx)))
                .on_action(cx.listener(|s, _: &NewFileWindow, _, cx| workspace_host::open_from_browser(s, false, cx)))
                .on_action(cx.listener(|s, _: &SplitWorkspace, _, cx| workspace_host::request_split(s, cx)))
                .on_action(cx.listener(|s, _: &ReopenClosedTab, _, cx| s.reopen_closed_tab(cx)))
                .on_action(cx.listener(|s, _: &SleepTab, _, cx| s.sleep_active_tab(cx)))
                .on_action(cx.listener(|s, _: &BackDirectory, _, cx| s.history(false, cx)))
                .on_action(cx.listener(|s, _: &ForwardDirectory, _, cx| s.history(true, cx)))
                .on_action(cx.listener(|s, _: &ParentDirectory, _, cx| s.navigate_parent(cx)))
                .on_action(cx.listener(|s, _: &FocusAddress, w, cx| s.focus_address(w, cx)))
                .on_action(cx.listener(|s, _: &PinCurrent, _, cx| s.pin_current(cx)))
                .on_action(cx.listener(|s, _: &ShiftTabLeft, w, cx| s.shift_tab_from_focus(false, w, cx)))
                .on_action(cx.listener(|s, _: &ShiftTabRight, w, cx| s.shift_tab_from_focus(true, w, cx)))
                .on_action(cx.listener(|s, _: &OpenSettings, _, cx| s.open_settings(cx)))
                .on_action(cx.listener(|s, _: &CloseTab, _, cx| s.close_active_tab(cx)))
                .on_action(cx.listener(|s, _: &OpenSelected, _, cx| {
                    s.system_command(SystemCommand::Open, CommandOrigin::Keyboard, None, cx)
                }))
                .on_action(cx.listener(|s, _: &OpenWithSelected, _, cx| {
                    s.system_command(SystemCommand::OpenWith, CommandOrigin::Keyboard, None, cx)
                }))
                .on_action(cx.listener(|s, _: &RevealSelected, _, cx| {
                    s.system_command(SystemCommand::Reveal, CommandOrigin::Keyboard, None, cx)
                }))
                .on_action(cx.listener(|s, _: &PropertiesSelected, _, cx| {
                    s.system_command(SystemCommand::Properties, CommandOrigin::Keyboard, None, cx)
                }))
                .on_action(cx.listener(|s, _: &CopyPathSelected, _, cx| {
                    s.system_command(SystemCommand::CopyPath, CommandOrigin::Keyboard, None, cx)
                }))
                .on_action(cx.listener(|s, _: &Refresh, _, cx| {
                    if s.remote_drawer_is_active(cx) {
                        s.with_remote_drawer_owner(cx, |root, cx| root.remote_drawer_refresh(cx));
                    } else {
                        s.refresh_active(cx);
                    }
                }))
                .on_action(cx.listener(|s, _: &CancelTask, window, cx| {
                    if s.dismiss_operation_decision(cx) { cx.stop_propagation(); return; }
                    if s.show_history && s.history_panel.read(cx).focus_handle(cx).contains_focused(window, cx) {
                        s.close_operation_details(None, cx);
                        cx.stop_propagation();
                        return;
                    }
                    if s.tags.mode == host_tags::Mode::Selection || s.tags.inline_definition {
                        s.close_tag_page(cx);cx.stop_propagation();return;
                    }
                    if s.cancel_pointer_gestures("escape_key",window,cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if s.command_palette.open {
                        s.close_command_palette(window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    if s.dismiss_transfer_popups(cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if s.properties.is_some() || s.properties_requests.pending() {s.close_properties(cx);s.properties_focus_return=false;window.focus(&s.focus);cx.notify();cx.stop_propagation();return;}
                    if s.escape_git(cx) || s.dismiss_lock_owners(window, cx) {cx.stop_propagation();return;}
                    if s.cancel_collection_drop(cx) {cx.stop_propagation();return;}
                    if s.dismiss_context_popup(cx) {cx.stop_propagation();return;}
                    if s.cancel_address_edit(window, cx) { cx.stop_propagation(); return; }
                    if s.picker_dismiss_filter_menu(cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if s.view_menu.open {
                        s.close_view_menu(cx)
                    } else if !s.active_search_panel(cx).update(cx, |p, cx| p.dismiss_popup(cx)) {
                        if s.is_picker() {
                            s.picker_cancel(Some(window), cx);
                        } else {
                            s.cancel(cx);
                        }
                    }
                }))
                .on_action(cx.listener(|s, _: &CopyTarget, _, cx| {
                    s.selected_operation(OperationKind::Copy, CommandOrigin::Keyboard, cx)
                }))
                .on_action(cx.listener(|s, _: &MoveTarget, _, cx| {
                    s.selected_operation(OperationKind::Move, CommandOrigin::Keyboard, cx)
                }))
                .on_action(cx.listener(|s, _: &NewSearch, _, cx| s.toggle_search(cx)))
                .on_action(cx.listener(|s, _: &CopyFiles, _, cx| {
                    s.capture_action(CapturedAction::Clipboard(false), cx)
                }))
                .on_action(cx.listener(|s, _: &CutFiles, _, cx| {
                    s.capture_action(CapturedAction::Clipboard(true), cx)
                }))
                .on_action(cx.listener(|s, _: &PasteFiles, w, cx| {
                    if (s.workspace_policy.inline_rename.is_some() || s.workspace_policy.inline_create.is_some()) && s.name_input.read(cx).focus.is_focused(w) {
                        record(serde_json::json!({"event":"inline_rename_blocked_global_paste"}));
                        cx.stop_propagation();
                        return;
                    }
                    record(serde_json::json!({"event":"file_paste_action"}));
                    s.paste_files(cx)
                }))
                .on_action(cx.listener(|s, _: &RenameFile, _, cx| {
                    s.request_item_rename(CommandOrigin::Keyboard, cx)
                }))
                .on_action(cx.listener(|s, _: &RecycleFiles, _, cx| {
                    s.selected_command(FileCommand::Recycle, CommandOrigin::Keyboard, cx)
                }))
                .on_action(cx.listener(|s, _: &NewFolder, _, cx| {
                    if s.remote_drawer_is_active(cx) {
                        s.with_remote_drawer_owner(cx, |root, cx| root.remote_drawer_begin_new_folder(cx));
                    } else {
                        s.new_item(true, cx);
                    }
                }))
                .capture_any_mouse_down(cx.listener(|s, event: &MouseDownEvent, _, cx| {
                    s.dismiss_pending_shell_menu(cx);
                    if let Some(paste) = &mut s.workspace_policy.pasted { paste.cancel_rename(); }
                    s.item_interaction.pointer_down();
                    if event.button != MouseButton::Left { s.item_interaction.pointer_up(); }
                    s.pending_operations.retain(|_, action| !matches!(action, CapturedAction::NativeDrag(_)));
                }))
                .capture_any_mouse_up(cx.listener(|s, event: &MouseUpEvent, _, _| {
                    if event.button == MouseButton::Left {
                        s.item_interaction.pointer_up();
                        s.pending_operations.retain(|_, action| !matches!(action, CapturedAction::NativeDrag(_)));
                    }
                }))
                .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                    if e.keystroke.key == "escape" && s.dismiss_pending_shell_menu(cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if e.keystroke.key == "escape" && !e.is_held && s.dismiss_transfer_popups(cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if s.operation_decision_open(cx) { return; }
                    if s.git_open() {
                        if e.keystroke.key == "escape" {
                            if !e.is_held { s.escape_git(cx); }
                            cx.stop_propagation();
                        }
                        return;
                    }
                    let mods = e.keystroke.modifiers;
                    if e.keystroke.key == "p" && mods.control && mods.shift && !mods.alt && !mods.platform
                        && s.operations.read(cx).conflict.is_none()
                        && s.properties.is_none() && s.naming.is_none() && s.batch_rename.is_none()
                    {
                        if !e.is_held {
                            s.close_file_context(cx);
                            s.queue_main_menu("command-palette", cx);
                        }
                        cx.stop_propagation();
                        return;
                    }
                    if matches!(e.keystroke.key.as_str(), "k" | "j")
                        && mods.control && !mods.shift && !mods.alt && !mods.platform
                        && s.operations.read(cx).conflict.is_none()
                        && s.properties.is_none() && s.naming.is_none() && s.batch_rename.is_none()
                    {
                        if !e.is_held {
                            s.close_file_context(cx);
                            let mode = if e.keystroke.key == "j" {
                                command_palette::PaletteMode::FrecencyJump
                            } else {
                                command_palette::PaletteMode::Commands
                            };
                            if s.command_palette.open && s.command_palette.mode == mode {
                                s.close_command_palette(w, cx);
                            } else {
                                s.open_command_palette(mode, w, cx);
                            }
                        }
                        cx.stop_propagation();
                        return;
                    }
                    if s.command_palette.open { return; }
                    // Capture observes commands even when a row stops Bubble.
                    // Modifier-only transitions may still choose OLE copy/move.
                    if !matches!(e.keystroke.key.as_str(), "control" | "shift" | "alt" | "cmd" | "super" | "meta") {
                        s.cancel_native_drag_capture();
                     }
                     if shortcuts::matching(shortcuts::Command::QuickPreview, &e.keystroke, cx)
                         && matches!(s.tabs[s.active].kind,TabKind::Directory|TabKind::Search)
                         && !s.file_context_requested() && !s.view_menu.open && !s.approved_chrome.has_popup()
                         && s.properties.is_none() && s.naming.is_none() && s.batch_rename.is_none()
                         && (s.focus.is_focused(w)||s.accessibility_focus.borrow().iter().any(|(id,focus)|
                             *id>=semantic::ROW_NODE_BASE&&focus.is_focused(w))) {
                         s.route_preview_trigger(fm_contracts::item_interaction::PreviewTrigger::Space {
                             held:e.is_held,modified:false,text_input:false
                         },cx);
                         cx.stop_propagation();
                     }
                }))
                .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                    if s.operation_decision_key(e,w,cx){return;}
                    if s.command_palette.open { return; }
                    // Keep Tab traversal before the card's file-list isolation.
                    if chrome_ui::route_tab(e,w,cx) { return; }
                    // Card controls and Input have already handled their keys.
                    // Never route the remainder to the obscured file list.
                    if s.git_open() || s.tags.mode == host_tags::Mode::Selection || s.tags.inline_definition { return; }
                    if workspace_host::cycle_pane_key(s,e,w,cx) { return; }
                    s.item_interaction.cancel_context();
                    if s.view_menu.open {
                        s.view_menu_key(&e.keystroke.key, w, cx);
                        cx.stop_propagation();
                        return;
                    }
                    let modifiers = e.keystroke.modifiers;
                    if navigation_shortcuts::context_menu_key(&e.keystroke.key, modifiers.shift,
                        modifiers.control || modifiers.alt || modifiers.platform) {
                        if !e.is_held { s.keyboard_file_context(w, cx); }
                        cx.stop_propagation();
                        return;
                    }
                    let list_focused = s.focus.is_focused(w)
                        || s.accessibility_focus.borrow().iter().any(|(id, focus)| {
                            *id >= semantic::ROW_NODE_BASE && focus.is_focused(w)
                        });
                    if list_focused && !s.is_picker() && !s.file_context_requested() && !s.view_menu.open
                        && !s.approved_chrome.has_popup() && s.properties.is_none() && s.naming.is_none() && s.batch_rename.is_none()
                        && matches!(s.tabs[s.active].kind, TabKind::Directory|TabKind::Search)
                        && e.keystroke.modifiers.control && e.keystroke.modifiers.shift
                        && !e.keystroke.modifiers.alt && !e.keystroke.modifiers.platform
                        && let Ok(slot @ 1..=9)=e.keystroke.key.parse::<u8>()
                        && !shortcuts::Command::all().any(|c|shortcuts::matching(c,&e.keystroke,cx))
                        && let Some(file)=s.single_tool_file()
                        && let Some(tool)=s.preferences.read(cx).prefs.external_tools.iter().find(|t|t.shortcut==slot && t.matches(&file.path)).cloned()
                    {
                        if !e.is_held {s.run_tool(tool,vec![file],cx)}
                        cx.stop_propagation();
                        return;
                    }
                    if list_focused && s.view_tree_key(&e.keystroke.key, e.keystroke.modifiers, cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if list_focused && e.keystroke.key == "enter" && !e.keystroke.modifiers.alt {
                        if !e.is_held {s.system_command(SystemCommand::Open, CommandOrigin::Keyboard, None, cx);}
                        cx.stop_propagation();
                    }
                    if list_focused && shortcuts::matching(shortcuts::Command::QuickPreview, &e.keystroke, cx)
                    {
                        s.route_preview_trigger(fm_contracts::item_interaction::PreviewTrigger::Space {
                            held: e.is_held, modified: false, text_input: false,
                        }, cx);
                        cx.stop_propagation();
                    }
                    if list_focused && e.keystroke.key == "a" && e.keystroke.modifiers.control {
                        if !s.directory_projection_current() {
                            cx.stop_propagation();
                            return;
                        }
                        s.tabs[s.active].click_intent=None;
                s.tabs[s.active].sibling_restore=None;s.tabs[s.active].sibling_restore_ack=None;s.tabs[s.active].sibling_restore_wait_view=false;
                s.selection_intent_started();
                        s.accessibility_epoch += 1;
                        if let Some(v) = &s.tabs[s.active].view {
                            if s.send_directory_command(DirectoryCommand::Select {
                                ticket: v.ticket,
                                revision: v.revision,
                                selection: SelectionCommand::All,
                                primary: None,
                            }, cx).is_ok(){s.tabs[s.active].note_memory_selection_queued();s.tabs[s.active].selection_fresh.clear();}
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }
                    if list_focused
                        && matches!(
                            e.keystroke.key.as_str(),
                            "up" | "down"
                                | "left"
                                | "right"
                                | "home"
                                | "end"
                                | "pageup"
                                | "pagedown"
                        )
                    {
                        s.key_selection(&e.keystroke.key, e.keystroke.modifiers, cx);
                        cx.stop_propagation();
                    }
                }))
                .children(directory_backdrop)
                .child(shell)
                .children(self.render_listing_filter(&frame,cx))
                .when_some(self.render_name_validation_hint(w,&frame,cx),|root,hint|root.child(deferred(hint).with_priority(120)))
                .child(self.render_settings_operation_feedback(&frame, w, cx))
                .when_some(context_popup, |root, menu| root.child(menu))
                .when_some(self.render_tag_selection_card(&frame,w,cx), |root, card| root.child(deferred(card).with_priority(125)))
                .when_some(self.render_git(w,cx), |root, panel| root.child(deferred(panel).with_priority(118)))
                .when_some(lock_owners_popup, |root, panel| root.child(deferred(panel).with_priority(110)))
                .when_some(properties_popup, |root, panel| root.child(deferred(panel).with_priority(111)))
                .when_some(command_palette_popup, |root, panel| root.child(deferred(panel).with_priority(126)))
                .when_some(transfer_overlays, |root, panel| root.child(deferred(panel).with_priority(122)))
                .when_some(directory_feedback_popup, |root, panel| root.child(deferred(panel).with_priority(115)))
                .when_some(chrome_popup, |root, menu| root.child(deferred(menu).with_priority(100)))
                .children(operation_overlay),
            1,
            1,
            fm_platform_windows::accessibility::Role::Window,
            "FilesMate",
            None,
            None,
            &frame,
        )
        .root(workspace_host::pane_native_bridge(self))
        .into_any_element()
    }
}
fn open_browser(
    path: PathBuf,
    root: PathBuf,
    target: PathBuf,
    theme: Entity<ThemeSnapshot>,
    ops: Entity<OperationHub>,
    search: bool,
    position: Option<Point<Pixels>>,
    display: Option<DisplayId>,
    directories: Option<DirectoryRuntime>,
    cx: &mut App,
) {
    #[cfg(windows)]
    let placement = (!search && position.is_none() &&
        display.is_none_or(|id|cx.primary_display().is_some_and(|primary|primary.id()==id)))
        .then(||settings::entity(cx).read(cx).prefs.extensions.get(fm_platform_windows::window_placement::KEY).cloned())
        .flatten()
        .and_then(|value|serde_json::from_value::<fm_platform_windows::window_placement::Saved>(value).ok());
    let search_height = search_ui::initial_quick_height(theme.read(cx));
    let width_limit = if search {
        let target = display.and_then(|id| cx.displays().into_iter().find(|d| d.id() == id))
            .or_else(|| cx.primary_display());
        target.map_or(search_ui::QUICK_PREFERRED_WIDTH, |d| (f32::from(d.bounds().size.width) - 16.).max(1.))
    } else { 1120. };
    let initial_width = if search { search_ui::QUICK_PREFERRED_WIDTH.min(width_limit) } else { 1120. };
    let bounds = position
        .map(|p| {
            Bounds::new(
                p,
                size(
                    px(initial_width),
                    px(if search { search_height } else { 700. }),
                ),
            )
        })
        .unwrap_or_else(|| {
            Bounds::centered(
                display,
                size(
                    px(initial_width),
                    px(if search { search_height } else { 700. }),
                ),
                cx,
            )
        });
    // A diagnostic launcher can use a normal HWND for Windows accessibility replay.
    #[cfg(feature = "internal-diagnostics")]
    let search_popup = search && !std::env::var_os("FILESMATE_QA_LAUNCHER_VISIBLE").is_some_and(|flag| {
        if flag != "owned-fixture" { return false; }
        let args: Vec<String> = std::env::args().collect();
        let settings = value(&args, "--settings-dir").map(PathBuf::from);
        let data = value(&args, "--data-dir").map(PathBuf::from);
        settings.zip(data).is_some_and(|(settings, data)| {
            let root = settings.parent();
            root == data.parent()
                && root.and_then(std::path::Path::file_name).is_some_and(|name| name == "launcher-keyboard-fixture")
        })
    });
    #[cfg(not(feature = "internal-diagnostics"))]
    let search_popup = search;
    #[cfg(windows)]
    let mut restore_maximized = false;
    #[cfg(windows)]
    let restore_maximized_at_creation = &mut restore_maximized;
    let result = cx.open_window(
        WindowOptions {
            #[cfg(windows)]
            clip_composition_corners: !search,
            display_id: display,
            kind: if search_popup { WindowKind::PopUp } else { WindowKind::Normal },
            is_resizable: true,
            is_minimizable: !search,
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(
                    if search {
                        fm_settings::localization::tr("FilesMate Rust · 搜索")
                    } else {
                        "FilesMate"
                    }
                    .into(),
                ),
                appears_transparent: true,
                ..Default::default()
            }),
            window_min_size: Some(size(
                px(if search { 560_f32.min(width_limit) } else { 480. }),
                px(if search { search_ui::QUICK_MINIMUM_HEIGHT } else { 420. }),
            )),
            focus: false,
            show: false,
            ..Default::default()
        },
        move |window, cx| {
            #[cfg(windows)]
            if let Some(maximized) = placement.as_ref().and_then(|saved| {
                fm_platform_windows::window_placement::restore_hidden(
                    crate::host_search::native_window_handle(window), saved,
                )
            }) {
                *restore_maximized_at_creation = maximized;
                window.sync_native_geometry(cx);
            }
            crate::ui_scale::observe(window, cx);
            let entity =
                cx.new(|cx| Browser::new(path, root, target, theme, ops, display, !search, None, directories, None, cx));
            crate::shared_preferences::skin_editor::theme_policy::observe(settings::entity(cx), window, cx).detach();
            let weak = entity.downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                weak.update(cx, |s, cx| s.request_window_close(window,cx))
                    .unwrap_or(true)
            });
            entity.update(cx, |s, cx| {
                s.session_window = Some(window.window_handle());
                if crate::TRACE.get().is_some() {
                    tab_detach::observe_lifecycle("window_activation","initial",cx.entity_id(),None,window,cx);
                    cx.observe_window_activation(window,|_,w,cx| {
                        tab_detach::observe_lifecycle("window_activation","activation_changed",cx.entity_id(),None,w,cx);
                    }).detach();
                }
                if search { s.observe_quick_activation(window, cx); }
                else {
                    cx.observe_window_activation(window, |browser, window, cx| {
                        if window.is_window_active() { browser.retry_disconnected_drives(false, cx); }
                    }).detach();
                }
            });
            entity
        },
    );
    match result {
        Ok(handle) => {
            if !search {
                cx.set_global(PrimaryWindow(handle));
            } else {
                cx.set_global(IndependentSearchWindow(handle));
            }
            handle
                .update(cx, |browser, w, cx| {
                    browser.is_primary=!search;
                    if let Ok(h) = raw_window_handle::HasWindowHandle::window_handle(w) {
                        if let raw_window_handle::RawWindowHandle::Win32(h) = h.as_raw() {
                            browser.native_handle = h.hwnd.get();
                            if !search {app_lifecycle::register(w.window_handle(),browser.native_handle,cx);}
                            let bridge=if search {fm_platform_windows::accessibility::Bridge::new(h.hwnd.get())}
                                else {fm_platform_windows::accessibility::Bridge::workspace(h.hwnd.get())};
                            browser.attach_accessibility(bridge);
                            if TRACE.get().is_some() {
                                match fm_platform_windows::window_observer::attach(h.hwnd.get()) {
                                    Ok(observer) => browser.native_observer = Some(observer),
                                    Err(error) => record(serde_json::json!({"event":"native_observer_error","error":error.to_string()})),
                                }
                            }
                            // Quick stays hidden until its captured invocation has positioned it.
                            if !search {
                                #[cfg(windows)]
                                w.hold_initial_visibility();
                                #[cfg(windows)]
                                let maximized = restore_maximized
                                    && fm_platform_windows::window_placement::show_maximized(h.hwnd.get());
                                #[cfg(windows)]
                                if maximized {
                                    w.sync_native_geometry(cx);
                                }
                                #[cfg(not(windows))]
                                let maximized = false;
                                if !maximized {
                                    fm_platform_windows::show_without_activation(h.hwnd.get());
                                }
                            }
                        }
                    }
                    w.refresh();
                })
                .ok();
        }
        Err(e) => eprintln!("open window: {e}"),
    }
}

pub(crate) fn open_picker_browser(
    start_dir: PathBuf,
    init: file_dialog::PickerInit,
    cx: &mut App,
) -> Option<WindowHandle<Browser>> {
    let Some(services) = cx.try_global::<PickerAppServices>().cloned() else {
        let mut reply = init.reply;
        reply.cancel();
        return None;
    };
    let handoff = init.handoff;
    let is_save = matches!(init.mode, file_dialog::DialogMode::SaveFile { .. });
    // Native window bounds are in OS DIPs. Account for the separate FilesMate
    // zoom before the handoff is clamped to its owner's monitor work area.
    let zoom = if handoff.is_some() {
        f32::from(settings::entity(cx).read(cx).prefs.ui_scale_percent) / 100.
    } else { 1. };
    let picker_w = 1120.0_f32 * zoom;
    let picker_h = 720.0_f32 * zoom;
    let bounds = if let Some(h) = handoff {
        let scale = h.target_rect.scale();
        // Preserve negative coordinates on left/top secondary monitors instead of clamping to primary!
        let left = (h.target_rect.left + (h.target_rect.width() - (picker_w * scale) as i32) / 2) as f32 / scale;
        let top = (h.target_rect.top + (h.target_rect.height() - (picker_h * scale) as i32) / 2) as f32 / scale;
        Bounds::new(point(px(left), px(top)), size(px(picker_w), px(picker_h)))
    } else {
        Bounds::centered(services.display, size(px(picker_w), px(picker_h)), cx)
    };
    let win_title = format!("FilesMate · {}", init.title);
    let init_slot = std::rc::Rc::new(std::cell::RefCell::new(Some(init)));
    let init_for_window = init_slot.clone();
    let result = cx.open_window(
        WindowOptions {
            // Keep DirectComposition enabled on the picker window for smoother drag/resize;
            // Quick Preview uses its own separate floating window.
            #[cfg(windows)]
            host_native_children: false,
            display_id: services.display,
            kind: WindowKind::Normal,
            is_resizable: true,
            is_minimizable: true,
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(win_title.into()),
                appears_transparent: true,
                ..Default::default()
            }),
            window_min_size: Some(size(px(720.), px(480.))),
            focus: true,
            show: false,
            ..Default::default()
        },
        move |window, cx| {
            crate::ui_scale::observe(window, cx);
            let picker_init = init_for_window.borrow_mut().take();
            let theme = file_dialog::picker_theme(&services.theme, cx);
            let entity = cx.new(|cx| {
                Browser::new_with_picker(
                    start_dir,
                    services.root,
                    services.target,
                    theme,
                    services.operations,
                    services.display,
                    true,
                    None,
                    None,
                    None,
                    picker_init,
                    cx,
                )
            });
            crate::shared_preferences::skin_editor::theme_policy::observe(
                settings::entity(cx),
                window,
                cx,
            )
            .detach();
            let weak = entity.downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                weak.update(cx, |s, cx| s.request_window_close(window, cx))
                    .unwrap_or(true)
            });
            entity.update(cx, |s, _| {
                s.session_window = Some(window.window_handle());
                if !is_save {
                    s.restore_list_focus = true;
                }
                if let Ok(h) = raw_window_handle::HasWindowHandle::window_handle(window) {
                    if let raw_window_handle::RawWindowHandle::Win32(h) = h.as_raw() {
                        s.native_handle = h.hwnd.get();
                        let bridge = fm_platform_windows::accessibility::Bridge::workspace(h.hwnd.get());
                        s.attach_accessibility(bridge);
                    }
                }
            });
            let hwnd = host_search::native_window_handle(window);
            #[cfg(windows)]
            if let Some(finished) = file_dialog::use_client_caption(hwnd) {
                let picker = entity.downgrade();
                cx.spawn(async move |cx| {
                    while finished.recv().await.is_ok() {
                        if picker.update(cx, |_, cx| cx.notify()).is_err() { break; }
                    }
                }).detach();
            }
            if let Some(h) = handoff {
                fm_platform_windows::dialog_companion::set_active_picker_hwnd(hwnd);
                fm_platform_windows::dialog_companion::center_topmost_over(
                    hwnd,
                    h.target_rect,
                    picker_w,
                    picker_h,
                );
                window.activate_window();
                let handle = window.window_handle();
                cx.defer(move |cx| {
                    fm_platform_windows::dialog_companion::center_topmost_over(
                        hwnd,
                        h.target_rect,
                        picker_w,
                        picker_h,
                    );
                    let _ = handle.update(cx, |_, window, _| {
                        window.activate_window();
                    });
                });
            } else {
                fm_platform_windows::show_without_activation(hwnd);
                window.activate_window();
            }
            entity
        },
    );
    match result {
        Ok(handle) => Some(handle),
        Err(e) => {
            eprintln!("open picker browser: {e}");
            if let Some(mut init) = init_slot.borrow_mut().take() {
                init.reply.cancel();
            }
            None
        }
    }
}
fn value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|s| s == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}
fn preview_return_focus(owner: Option<gpui::AnyWindowHandle>, source: gpui::WeakEntity<Browser>) -> std::rc::Rc<dyn Fn(&mut gpui::App)> {
    std::rc::Rc::new(move |cx: &mut gpui::App| {
        let Some(source) = source.upgrade() else {
            record(serde_json::json!({"event":"preview_return_focus_skipped","reason":"source_closed"}));
            return;
        };
        let Some(owner) = owner else { return; };
        let result = owner.update(cx, |root, window, cx| {
            let source_id = source.entity_id();
            let browser = match root.downcast::<Browser>() {
                Ok(browser) => (browser.entity_id() == source_id).then_some(browser),
                Err(root) => root.downcast::<workspace_host::Host>().ok().and_then(|host| {
                    host.update(cx, |host, _| {
                        let (panel, browser) = host.topology.panels.iter()
                            .find(|panel| panel.content.entity_id() == source_id)
                            .map(|panel| (panel.id, panel.content.clone()))?;
                        host.topology.focus(panel).ok()?;
                        Some(browser)
                    })
                }),
            };
            let Some(browser) = browser else {
                record(serde_json::json!({"event":"preview_return_focus_skipped","reason":"source_not_in_owner"}));
                return;
            };
            if browser.read(cx).session_window.map(|handle| handle.window_id()) != Some(owner.window_id()) {
                record(serde_json::json!({"event":"preview_return_focus_skipped","reason":"owner_rebound"}));
                return;
            }
            browser.update(cx, |browser, cx| {
                if !browser.is_primary && !browser.quick_presentation.interactive() { return; }
                window.activate_window();
                workspace_host::restore_active_pane_focus(browser, window, cx);
                record(serde_json::json!({"event":"preview_return_focus_applied","hwnd":browser.native_handle}));
            });
        });
        if result.is_err() {
            record(serde_json::json!({"event":"preview_return_focus_skipped","reason":"owner_closed"}));
        }
    })
}

mod body_content;
fn fixed_keys() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("ctrl-alt-0", ResetApplicationScale, None),
        KeyBinding::new("ctrl-n", NewFileWindow, Some("Browser && !TextInput")),
        KeyBinding::new("ctrl-alt-2", SplitWorkspace, Some("Browser && !TextInput")),
        KeyBinding::new("ctrl-d", PinCurrent, Some("Browser && !TextInput")),
        KeyBinding::new("ctrl-shift-left", ShiftTabLeft, Some("Browser && !TextInput")),
        KeyBinding::new("ctrl-shift-right", ShiftTabRight, Some("Browser && !TextInput")),
        KeyBinding::new("ctrl-,", OpenSettings, Some("Browser")),
        KeyBinding::new("escape", CancelTask, Some("Browser")),
        KeyBinding::new("ctrl-f", NewSearch, Some("Browser && !QuickSearch && !TextInput && !PreviewTextReader")),
        KeyBinding::new("ctrl-f", FindPreviewText, Some("PreviewTextReader")),
        KeyBinding::new("ctrl-shift-t", ReopenClosedTab, Some("Browser && !TextInput")),
        KeyBinding::new("ctrl-alt-w", SleepTab, Some("Browser && !TextInput")),
    ]
}

fn main() {
    #[cfg(windows)]
    if let Some(code) = fm_platform_windows::ntfs::run_layout_worker_if_requested() {
        std::process::exit(code);
    }
    diagnostics::install_panic_hook();
    // This frozen GPUI also serves internal builds. Remove its private probes in
    // this process before any worker or UI thread can read and cache them.
    #[cfg(all(windows, not(feature = "internal-diagnostics")))]
    for name in ["FM_FONT63_DIAG_DIR", "FILESMATE_UI_INTERVAL_PROBE",
                 "FILESMATE_DRAW_STAGE_PROBE", "FILESMATE_DIAGNOSTIC_GPU_SELECTION"] {
        unsafe { std::env::remove_var(name); }
    }
    if std::env::args_os().any(|a| a == "--lock-owner-worker") {std::process::exit(host_lock_owners::worker_entry());}
    if std::env::args_os().any(|a| a == "--audio-waveform-worker") {
        std::process::exit(media_controls::waveform_worker());
    }
    #[cfg(windows)]
    if let Some(code) = fm_platform_windows::elevation::run_helper_if_requested(fm_operations::coordinator::run_permission_transfer) {
        std::process::exit(code);
    }
    if let Some(code) = fm_platform_windows::shell_commands::handoff::run_helper_if_requested() {
        std::process::exit(code);
    }
    if let Some(code) = fm_platform_windows::system_icons::run_helper_if_requested() {
        std::process::exit(code);
    }
    if let Some(code) =
        fm_platform_windows::shell_commands::features::run_open_with_helper_if_requested()
    {
        std::process::exit(code);
    }
    if std::env::args_os().any(|a| a == "--media-worker") {
        std::process::exit(fm_application::media_worker());
    }
    if std::env::args_os().any(|a| a == "--preview-worker-session") {
        std::process::exit(fm_application::preview_worker_session());
    }
    if std::env::args_os().any(|a| a == "--preview-worker") {
        std::process::exit(fm_application::preview_worker());
    }
    if let Some(code) = mcp::run_if_requested() {
        std::process::exit(code);
    }
    // Share exact legacy Shell decoding with integration status; retain all admission below.
    debug_console::init();
    let args = fm_platform_windows::system_integration::registered_launch_args();
    // A managed MCP write can request a short-lived confirmation host. No
    // commands, file paths or authorization decisions come from this flag.
    let review_only = args.len() == 2 && args[1] == "--mcp-review-only";
    #[cfg(windows)]
    if args.len() == 2 && args[1] == "--repair-associations-after-install" {
        let result = fm_platform_windows::system_integration::repair_associations_after_install();
        std::process::exit(if result.is_ok() { 0 } else { 1 });
    }
    #[cfg(windows)]
    if args.len() == 2 && args[1] == "--restore-default-folders" {
        let result = fm_platform_windows::system_integration::restore_default_folders_for_uninstall();
        std::process::exit(if result.is_ok() { 0 } else { 1 });
    }
    #[cfg(not(feature = "internal-diagnostics"))]
    if args.iter().skip(1).any(|arg| matches!(arg.split('=').next(), Some("--trace" | "--smoke-ms"))) {
        eprintln!("This build does not support private diagnostic arguments.");
        std::process::exit(2);
    }
    #[cfg(filesmate_private61)]
    if args.iter().skip(1).any(|arg| {
        let flag = arg.split('=').next().unwrap_or("");
        matches!(flag, "--legacy-settings-dir" | "--search-source-record" | "--sample-root" | "--sample-peer")
            || flag.starts_with("--experimental-compact-")
    }) {
        eprintln!("Unsupported profile or source override for this private build.");
        std::process::exit(2);
    }
    let exe = std::env::current_exe().unwrap();
    #[cfg(windows)]
    let native_snapshot = match native_search_launch::read_snapshot(&args) {
        Ok(storage) => storage,
        Err(error) => startup_error::exit("Rust 文件名索引", error, &exe),
    };
    #[cfg(all(windows, not(feature = "experimental-native-filename-index")))]
    let _ = native_snapshot;
    #[cfg(not(windows))]
    if args.iter().skip(1).any(|arg| arg.split('=').next() == Some("--native-search-snapshot")) {
        startup_error::exit("Rust 文件名索引", "This build does not include native filename search", &exe);
    }
    let compact_launch=match compact_launch_args::parse(&args){Ok(v)=>v,Err(e)=>startup_error::exit("Experimental launch arguments",&e,&exe)};
    let read_scope=match fm_application::ReadScope::from_sample_args(&args) {
        Ok(scope)=>scope,
        Err(error)=>startup_error::exit("Private index read binding",&error,&exe),
    };
    // A malformed sample flag never becomes normal-user mode, even if value()
    // would have returned None. Binding precedes shared runtimes/profile startup.
    use fm_platform_windows::system_integration::shell_locations;
    let open_arg = value(&args, "--open");
    let normal_read_scope = read_scope.volume_allowed();
    let open_recycle_bin = args.iter().skip(1).any(|arg| arg == "--open-recycle-bin");
    if open_recycle_bin && (!normal_read_scope || compact_launch.is_some() || open_arg.is_some()) {
        startup_error::exit("打开回收站", "当前启动参数无法打开回收站。", &exe);
    }
    let (open_path, open_this_pc) = match open_arg.as_deref() {
        Some(path) => match shell_locations::input_name(path) {
            Some(name) => {
                if !normal_read_scope || compact_launch.is_some() {
                    startup_error::exit("打开系统位置", "当前启动模式无法打开 Windows 系统位置。", &exe);
                }
                match shell_locations::resolve(name) {
                    Ok(shell_locations::Target::Home) => (None, true),
                    Ok(shell_locations::Target::SystemAbout) => {
                        if let Err(code) = shell_locations::open_system_about() {
                            // Shell dispatch precedes profile loading, so use the Windows UI language.
                            let detail = fm_settings::localization::format("shell.about.open_failed", &[("code", code.to_string())]);
                            startup_error::report("FilesMate", &detail);
                            std::process::exit(2);
                        }
                        return;
                    }
                    Ok(shell_locations::Target::Directory(directory)) => (Some(directory), false),
                    Ok(shell_locations::Target::Explorer(location)) => {
                        if let Err(error) = location.open() {
                            startup_error::exit("打开系统位置", &error, &exe);
                        }
                        return;
                    }
                    Err(error) => startup_error::exit("打开系统位置", &error, &exe),
                }
            }
            None => {
                let result = fm_platform_windows::system_integration::registered_open_literal(&args)
                    .map(Ok).unwrap_or_else(|| std::env::current_dir().map_err(|e| e.to_string())
                        .and_then(|base| fm_application::input_path::expand(std::path::Path::new(path), &base)));
                match result {
                    Ok(path) => (Some(path), false),
                    Err(error) => startup_error::exit("打开路径", &error, &exe),
                }
            }
        },
        None => (None, false),
    };
    if let Some(path)=&open_path {
        if let Err(error)=read_scope.authorize(path) {
            startup_error::exit("Private initial read",&error,&exe);
        }
    }
    if let Err(error)=fm_application::configure_index_read_scope(read_scope) {
        startup_error::exit("Private index read configuration",&error,&exe);
    }
    // Development layouts have a project ancestor; shallow portable layouts do not.
    let project = exe.ancestors().nth(3).unwrap_or_else(|| exe.parent().unwrap()).to_path_buf();
    let portable = args.iter().any(|argument| argument == "--portable");
    let installed = args.iter().any(|argument| argument == "--installed");
    if portable && installed {
        startup_error::exit("启动参数", "Conflicting installed/portable profile mode", &exe);
    }
    let profile_request = fm_settings::profile_paths::Request {
        mode: if portable { fm_settings::profile_paths::RequestedMode::Portable }
            else if installed { fm_settings::profile_paths::RequestedMode::Installed }
            else { fm_settings::profile_paths::RequestedMode::Auto },
        data_override: compact_launch.as_ref().map(|a|a.data.clone()).or_else(||value(&args, "--data-dir").map(PathBuf::from)),
        settings_override: compact_launch.as_ref().map(|a|a.settings.clone()).or_else(||value(&args, "--settings-dir").map(PathBuf::from)),
        local_app_data: std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
    };
    let profile = match fm_settings::profile_paths::resolve(&exe, &profile_request) {
        Ok(profile) => profile,
        Err(error) => startup_error::exit("配置路径", &error, &exe),
    };
    #[cfg(all(windows, feature = "experimental-native-filename-index"))]
    if let Some(storage) = &native_snapshot {
        if !normal_read_scope || compact_launch.is_some() || !native_search_launch::ordinary_index_allowed(&args)
            || profile.mode != fm_settings::profile_paths::Mode::Explicit
        {
            startup_error::exit("Rust 文件名索引", "Native search preview requires a separate --data-dir and ordinary read scope", &exe);
        }
        let path_key = |path: &std::path::Path| path.to_string_lossy().replace('/', "\\").to_lowercase();
        let snapshot_key = path_key(storage);
        if [&profile.data_directory, &profile.settings_directory].iter().any(|path| {
            let key = path_key(path);
            key == snapshot_key || key.starts_with(&(snapshot_key.trim_end_matches('\\').to_owned() + "\\"))
        }) {
            startup_error::exit("Rust 文件名索引", "Preview profile must be outside the read-only snapshot directory", &exe);
        }
    }
    let direct_legacy = value(&args, "--legacy-settings-dir").map(PathBuf::from);
    if let Err(error) = profile.admit_startup(direct_legacy.as_deref()) {
        startup_error::exit("配置检查", &error, &exe);
    }
    if let Err(error) = profile.check_test_install_owner() {
        startup_error::exit("测试配置归属", &error, &exe);
    }
    // No owner binding, settings write or lifecycle work precedes coordination.
    let open_target=match &open_path {
        Some(path)=>match fm_application::input_path::resolve_normalized(path){Ok(target)=>Some(target),Err(error)=>startup_error::exit("打开路径",&error,&exe)},
        None=>None,
    };
    use fm_settings::single_instance::Target as LaunchTarget;
    let launch_target = if open_recycle_bin {
        LaunchTarget::RecycleBin
    } else if open_this_pc {
        LaunchTarget::ThisPc
    } else {
        open_path.map_or(LaunchTarget::Activate, LaunchTarget::Path)
    };
    #[cfg(windows)]
    if let Some(wait_pid) = value(&args, "--wait-pid").and_then(|s| s.parse::<u32>().ok()) {
        fm_platform_windows::elevation::wait_for_pid_exit(wait_pid, 10_000);
    }
    let instance = {
        let coordination = if compact_launch.is_some() || review_only {
            fm_settings::single_instance::coordinate(&profile, false)
        } else {
            fm_settings::single_instance::coordinate_target(&profile, &launch_target)
        };
        match coordination {
            Ok(fm_settings::single_instance::Launch::Activated) => return,
            Ok(fm_settings::single_instance::Launch::Primary(primary)) => std::sync::Arc::new(primary),
            Err(error) => startup_error::exit("FilesMate profile coordination", &error.to_string(), &exe),
        }
    };
    if let Err(error) = profile.bind_test_install_owner() {
        startup_error::exit("测试配置归属", &error, &exe);
    }
    let data_dir = profile.data_directory.clone();
    // Wait for single-instance ownership, not for settings, index or GPU
    // initialization. A forwarding process must never steal the selection.
    let launch_selection = if normal_read_scope && !review_only && compact_launch.is_none()
        && matches!(&launch_target, LaunchTarget::Path(_))
    {
        open_target.as_ref().and_then(shell_reveal::PendingSelection::begin)
    } else {
        None
    };
    let update_owner = updates::owner(&exe, &profile);
    diagnostics::set_profile(&data_dir);
    #[cfg(all(windows, feature = "experimental-native-filename-index"))]
    fm_application::lertaro_query::set_search_scratch_directory(&data_dir);
    #[cfg(windows)]
    if normal_read_scope && !review_only && compact_launch.is_none()
        && (matches!(profile.mode, fm_settings::profile_paths::Mode::Installed | fm_settings::profile_paths::Mode::TestInstalled)
            && fm_platform_windows::system_integration::policy::launch_supported(&args[1..], false)
            || profile.mode == fm_settings::profile_paths::Mode::Portable)
    {
        let _ = std::thread::Builder::new()
            .name("fm-startup-integration".into())
            .spawn(|| {
                if let Err(error) = fm_platform_windows::system_integration::upgrade_default_folder_integration() {
                    record(serde_json::json!({"event":"default_folder_integration_upgrade","error":error}));
                }
            });
    }
    // The existing exclusive Store lock is still authoritative, including an
    // older host or unknown writer with no activation endpoint. Fail before data
    // configuration/lifecycle can write anything on its behalf.
    // Friendly fresh-profile refusal only; reservation, Store lock and Source
    // identity/inventory remain the actual ownership/admission authority.
    if compact_launch.as_ref().is_some_and(|a|matches!(a.mode,compact_launch_args::Mode::Create)) {
        for name in ["settings.json","settings.bak","compact-startup-v1.json","compact-startup-v1.pending"] {
            match std::fs::symlink_metadata(profile.settings_directory.join(name)) {
                Ok(_)=>startup_error::exit("Experimental create profile","Create requires a fresh explicit profile; existing settings/registry left unchanged",&exe),
                Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
                Err(e)=>startup_error::exit("Experimental create profile",&e.to_string(),&exe),
            }
        }
    }
    let (mut store, mut loaded) =
        match fm_settings::Store::open_with_admission(profile.settings_directory.clone(), None, |prefs| {
            #[cfg(windows)]
            if normal_read_scope && compact_launch.is_none() && !cfg!(filesmate_private61)
                && value(&args, "--sample-root").is_none() && value(&args, "--sample-peer").is_none()
            {
                navigation::seed_default_pins(prefs);
            }
        }, |document| {
            if document["preferences"].get(fm_application::profile_compat::PREFERENCE_KEY).is_some() {
                let admission = (|| -> Result<(), String> {
                    let snapshot: fm_settings::Snapshot =
                        serde::Deserialize::deserialize(document).map_err(|e| e.to_string())?;
                    fm_application::profile_compat::admit(&data_dir, &snapshot.preferences)?;
                    Ok(())
                })();
                if let Err(error) = admission { startup_error::exit("兼容配置检查", &error, &exe); }
            }
            Ok(())
        }) {
            Ok((store, loaded)) => (store, loaded),
            Err(error) => startup_error::exit("FilesMate settings", &error.to_string(), &exe),
        };
    let backup_paths = fm_application::profile_backup::Paths {
        settings: profile.settings_directory.clone(),
        data: data_dir.clone(),
    };
    let backup_available = normal_read_scope && compact_launch.is_none() && !cfg!(filesmate_private61);
    let backup_result = if backup_available || fm_application::profile_backup::recovery_required(&backup_paths) {
        fm_settings::localization::apply_preference(loaded.snapshot.preferences.language);
        let result = fm_application::profile_backup::apply_pending(&backup_paths, &mut store, &mut loaded);
        if let Err(error) = &result {
            record(serde_json::json!({"event":"configuration_import_failed","error":error}));
            if fm_application::profile_backup::recovery_required(&backup_paths) {
                startup_error::exit(fm_settings::localization::tr("profile.backup.recovery_failed"), error, &exe);
            }
        }
        result
    } else {
        Ok(None)
    };
    if !review_only && loaded.writable && normal_read_scope && compact_launch.is_none()
        && loaded.snapshot.preferences.navigation.pins.iter().any(|pin| pin.default_folder.is_some())
        && let Some(revision) = loaded.snapshot.revision.checked_add(1)
    {
        let mut redirected = loaded.snapshot.clone();
        if known_folder_labels::rebind_pins(&mut redirected.preferences) {
            redirected.revision = revision;
            if store.save(&redirected).is_ok() { loaded.snapshot = redirected; }
        }
    }
    if !review_only && loaded.writable {diagnostics::schedule_cleanup(&loaded.snapshot.preferences);}
    #[cfg(windows)]
    if !review_only && normal_read_scope && compact_launch.is_none() && loaded.writable
        && matches!(profile.mode, fm_settings::profile_paths::Mode::Installed | fm_settings::profile_paths::Mode::Portable)
    {
        let choice = loaded.snapshot.preferences.desktop_recycle_bin();
        if let Err(error) = fm_platform_windows::system_integration::sync_recycle_bin(choice) {
            record(serde_json::json!({"event":"desktop_recycle_bin_integration","error":error}));
        }
    }
    let first_use = store.fresh_initialization() && loaded.writable && launch_target == LaunchTarget::Activate
        && compact_launch.is_none() && normal_read_scope
        && !cfg!(filesmate_private61);
    #[cfg(feature="experimental-compact-index")]
    let compact_prepared=match compact_launch.as_ref(){Some(args)=>{
        let scope=fm_application::ReadScope::ordinary();
        match compact_launch_config::prepare(args,&profile,&loaded,&scope,&fm_contracts::Cancel::default()){
            Ok(v)=>Some(v),Err(error)=>startup_error::exit("Explicit compact policy/source",&error,&exe),
        }
    },None=>None};
    if let Err(error) = fm_application::configure_data_directory(&data_dir) {
        startup_error::exit("数据目录初始化", &error.to_string(), &exe);
    }
    // Lifecycle heartbeats update this private directory even when its parent
    // is being browsed. Exclude only known output subtrees before native queue
    // admission; keep the profile parent and genuine file siblings observable.
    let index_output = match fm_application::standard_index_directory(
        &data_dir.join("directories-v2").join(format!("process-{}", std::process::id()))) {
        Ok(path) => path,
        Err(error) => startup_error::exit("Index output path", &error, &exe),
    };
    let mut owned_outputs = ["lifecycle","directories-v2","metadata-v1","search-v4",body_content::indexed::INDEX_DIRECTORY]
        .into_iter().map(|name|data_dir.join(name)).collect::<Vec<_>>();
    owned_outputs.push(index_output.clone());
    #[cfg(feature="experimental-compact-index")]
    owned_outputs.push(compact_product_startup::output_directory(&data_dir));
    fm_application::register_directory_output_directories(owned_outputs).expect("owned output registration");
    if let Err(error) = lifecycle::start(data_dir.clone()) {
        startup_error::exit("运行状态初始化", &error.to_string(), &exe);
    }
    fm_platform_windows::set_preview_application_identity().expect("preview application identity");
    // Explicit sample arguments always retain isolated acceptance mode. There is no override.
    let user_operations = value(&args, "--sample-root").is_none() && value(&args, "--sample-peer").is_none();
    if !user_operations && value(&args, "--sample-root").is_none() {
        eprintln!("--sample-peer requires an explicit --sample-root"); return;
    }
    let root = compact_launch.as_ref().map(|a|a.root.to_string_lossy().into_owned()).or_else(||value(&args, "--sample-root"))
        .map(PathBuf::from)
        .unwrap_or_else(|| project.join("samples"));
    let folder_default = if cfg!(filesmate_private61) {
        exe.parent().unwrap().join("Workspace")
    } else if compact_launch.is_some() {
        root.clone()
    } else {
        root.join("inbox")
    };
    let path = open_target.as_ref().map(|target|target.directory.path.clone())
        .unwrap_or_else(|| folder_default.clone());
    let peer = value(&args, "--sample-peer").map(PathBuf::from);
    let target = peer.as_ref().unwrap_or(&root).join("target");
    let mut sample_roots = vec![root.clone()];
    if let Some(peer) = peer {
        sample_roots.push(peer);
    }
    let position = value(&args, "--x")
        .zip(value(&args, "--y"))
        .and_then(|(x, y)| {
            Some(point(
                px(x.parse::<f32>().ok()?),
                px(y.parse::<f32>().ok()?),
            ))
        });
    #[cfg(feature = "internal-diagnostics")]
    let close_ms = value(&args, "--smoke-ms").and_then(|s| s.parse::<u64>().ok());
    #[cfg(feature = "internal-diagnostics")]
    if let Some(p) = value(&args, "--trace") {
        let path:PathBuf=p.into();
        let _=fm_application::register_directory_diagnostic_file(path.clone());
        let _ = TRACE.set(path);
    }
    #[cfg(feature="experimental-compact-hot-display")] fm_application::initialize_hot_diagnostics();
    if TRACE.get().is_some() {
        record(serde_json::json!({"event":"operation_scope","mode":if user_operations {"user_captured"} else {"isolated_samples"},"isolated_roots":if user_operations {&[][..]} else {&sample_roots}}));
        fm_application::set_decoder_observer(|metrics| {
            record(serde_json::json!({"event":"decoder_resources","metrics":metrics}))
        });
    }
    // Only initial startup is fatal. Later windows retain their existing
    // allocation/error policy, and this runtime is passed through exactly once.
    // Bind the ordinary multi-source index before any shared directory service starts.
    // Main settings Store/Loaded are retained by the existing preferences owner below.
    #[cfg(all(windows, feature = "native-search-default"))]
    let native_runtime = {
        let native_default = !review_only && native_snapshot.is_none() && normal_read_scope
            && compact_launch.is_none() && native_search_launch::ordinary_index_allowed(&args);
        if native_default {
            native_search_runtime::enable();
        }
        if native_default {
            match native_search_runtime::start(&profile, &loaded.snapshot.preferences) {
                Ok(runtime) => Some(runtime),
                Err(error) => {
                    native_search_runtime::unavailable(error);
                    None
                }
            }
        } else {
            None
        }
    };
    #[cfg(all(windows, feature = "experimental-native-filename-index"))]
    if let Some(storage) = &native_snapshot {
        let started = Instant::now();
        let quick_limit = search_ui::QUICK_FILE_LIMIT as u32 + 1;
        if let Err(error) = fm_application::lertaro_query::configure_native_snapshot(storage, quick_limit) {
            startup_error::exit("Rust 文件名索引", &error, &exe);
        }
        record(serde_json::json!({"event":"native_filename_snapshot_ready", "elapsed_ms":started.elapsed().as_millis()}));
    }
    #[cfg(feature="experimental-compact-index")]
    let product_index = if !review_only && compact_product_startup::enabled(&args,compact_launch.is_some()) {
        match {
            #[cfg(all(windows, feature = "experimental-native-filename-index"))]
            let external = (cfg!(feature = "native-search-default") || native_snapshot.is_some())
                && native_search_launch::ordinary_index_allowed(&args);
            #[cfg(not(all(windows, feature = "experimental-native-filename-index")))]
            let external = false;
            if external{compact_product_startup::start_external()}else{compact_product_startup::start(&profile)}
        } {
            Ok(client)=>Some(client),
            Err(error)=>startup_error::exit("新索引初始化",&error,&exe),
        }
    } else {
        if let Err(error)=fm_application::configure_legacy_index_route() {
            startup_error::exit("显式测试索引路由",&error,&exe);
        }
        None
    };
    // Open the private catalog while the UI thread initializes the graphics
    // and text systems. The first window still requires a confirmed runtime.
    let initial_directory_job = std::thread::Builder::new().name("fm-initial-directory".into())
        .spawn(DirectoryRuntime::new);
    let activation = Some(instance.clone());
    let settings_directory = profile.settings_directory.clone();
    let mcp_settings_dir = profile.settings_directory.clone();
    let mcp_data_dir = profile.data_directory.clone();
    fm_application::view_thumbnails::persist_thumbnails(loaded.snapshot.preferences.view.thumbnails.persist);
    gpui::set_hardware_rendering_enabled(loaded.snapshot.preferences.runtime.hardware_rendering);
    let application = Application::new().with_assets(ui_icons::Assets);
    let initial_directories = {
        let runtime = initial_directory_job.map_err(|error| error.to_string()).and_then(|thread| {
            thread.join().map_err(|_| "Directory initialization thread stopped".to_owned())?
        });
        runtime.unwrap_or_else(|error| startup_error::exit(
            "目录与索引初始化",
            &startup_error::directory_runtime_detail(&index_output, &error),
            &exe,
        ))
    };
    let restart_exe = exe.clone();
    application.run(move |cx| {
        if backup_available {
            profile_backup_ui::install(backup_paths, backup_result, cx);
        }
        preview_window::pdf_navigation::configure_positions(settings_directory.join("pdf-reading-positions.json"), loaded.writable, cx);
        if TRACE.get().is_some() {
            record(serde_json::json!({"event":"profile_routed","mode":format!("{:?}",profile.mode),"data_dir":profile.data_directory,"settings_dir":profile.settings_directory}));
            record(serde_json::json!({"event":"settings_loaded","snapshot":loaded.snapshot,"notice":loaded.notice,"writable":loaded.writable}));
        }
        ui_icons::system::configure(loaded.snapshot.preferences.effective_system_file_icons(), cx);
        let theme = cx.new(|_| loaded.snapshot.preferences.theme(loaded.snapshot.revision));
        let browser_theme=theme.clone();
        let launch=move |cx:&mut App|->Result<(),String>{
        let theme=browser_theme;
        let ops = cx.new(|cx| OperationHub::new(sample_roots, user_operations, cx));
        host_recycle_page::empty_executor::install(cx);
        cx.on_action(|_: &ResetApplicationScale, cx| {
            settings::entity(cx).update(cx, |state, cx| {
                if state.sidebar_writable() { state.change(|p| p.ui_scale_percent = 100, cx); }
            });
        });
        shortcuts::install(cx);
        let primary = cx.primary_display().map(|d| d.id());
        let display = if args.iter().any(|s| s == "--secondary") {
            cx.displays()
                .into_iter()
                .find(|d| Some(d.id()) != primary)
                .map(|d| d.id())
        } else {
            primary
        };
        workspace_policy::install_initial_launch(launch_target, launch_selection, cx);
        updates::install(update_owner, ops.clone(), cx);
        app_lifecycle::install(ops.clone(),activation,review_only,cx);
        app_lifecycle::install_mcp_bridge(&mcp_settings_dir, &mcp_data_dir, cx);
        quick_hotkey::install(root.clone(),target.clone(),folder_default,theme.clone(),ops.clone(),display,cx);
        if !review_only {
            let (explicit, auto) = {
                let prefs = &shared_preferences::entity(cx).read(cx).prefs;
                (prefs.dialog_companion_explicit(), prefs.dialog_companion_auto_handoff())
            };
            if let Some(enabled) = explicit {
                dialog_companion::configure(enabled, auto, cx);
            } else {
                // Default follows whether "默认资源管理器" (DefaultFolders) is enabled;
                // query off the UI thread so fresh installs never hijack dialogs prematurely.
                dialog_companion::configure(false, auto, cx);
                let task = cx.background_executor().spawn(async move {
                    let snap = fm_platform_windows::system_integration::toggle_snapshot();
                    matches!(
                        snap.folder,
                        Ok(fm_platform_windows::system_integration::toggle_policy::State::On
                            | fm_platform_windows::system_integration::toggle_policy::State::DefaultOnly
                            | fm_platform_windows::system_integration::toggle_policy::State::MovedPortable)
                    )
                });
                cx.spawn(async move |cx| {
                    let folders_on = task.await;
                    let _ = cx.update(|cx| {
                        let (enabled, auto) = {
                            let prefs = &shared_preferences::entity(cx).read(cx).prefs;
                            (
                                prefs.dialog_companion_enabled_with_default(folders_on),
                                prefs.dialog_companion_auto_handoff(),
                            )
                        };
                        dialog_companion::configure(enabled, auto, cx);
                    });
                }).detach();
            }
        }
        cx.set_global(PickerAppServices {
            root: root.clone(),
            target: target.clone(),
            theme: theme.clone(),
            operations: ops.clone(),
            display,
        });
        if review_only {
            cx.on_window_closed(app_lifecycle::after_window_closed).detach();
            return Ok(());
        }
        open_browser(path, root, target, theme, ops, false, position, display, Some(initial_directories), cx);
        if first_use {
            if let Some(primary) = cx.try_global::<PrimaryWindow>().map(|p| p.0) {
                let _ = primary.update(cx, |host, _, cx| host.open_first_use_settings(cx));
            }
        }
        #[cfg(feature="m14-replay")]
        m14_replay::start(cx);
        cx.on_window_closed(app_lifecycle::after_window_closed).detach();
        #[cfg(feature = "internal-diagnostics")]
        if let Some(ms) = close_ms {
            cx.spawn(async move |cx| {
                Timer::after(Duration::from_millis(ms)).await;
                cx.update(app_lifecycle::request_exit).ok();
            })
            .detach();
        }
        if cx.try_global::<PrimaryWindow>().is_none() {
            return Err("initial Browser window was not created".into());
        }
        // The normal GUI has a primary window. Boot COM on the background
        // executor without making initial drawing wait for STA initialization.
        cx.background_executor().spawn(async {
            if !app_lifecycle::exiting() {
                if let Err(error) = fm_platform_windows::shell_commands::handoff::prewarm_default_open() {
                    eprintln!("Default-open STA startup: {error}");
                }
            }
        }).detach();
        Ok(())
        };
        #[cfg(feature="experimental-compact-index")]
        if let Some(prepared)=compact_prepared {
            if let Err(error)=compact_startup::set_exit_policy(cx,prepared.exit_timeout){startup_error::exit("Experimental exit policy",&error,&exe);}
            match compact_owner::install_with_create_default(cx,store,loaded,theme,Some(prepared.config),compact_launch.as_ref().is_some_and(|a|matches!(a.mode,compact_launch_args::Mode::Create))){
                Ok(_)=>{if let Err(error)=compact_startup::start(cx,launch){startup_error::exit("Experimental startup window",&error,&exe);}},
                Err(rejected)=>startup_error::exit("Experimental owner installation",&rejected.error,&exe),
            }
            return;
        }
        let preferences = cx.new(|_| settings::State::new(store, loaded, theme.clone()));
        cx.set_global(settings::Shared(preferences));
        #[cfg(all(windows, feature = "native-search-default"))]
        if normal_read_scope {
            native_search_launch::migrate_launcher_mode(&settings_directory, cx);
        }
        if let Err(error)=launch(cx){eprintln!("initial Browser: {error}");cx.quit();}
    });
    fm_platform_windows::shell_commands::handoff::shutdown_default_open();
    timer_wake_probe::flush();
    gpui::flush_ui_interval_probe();
    ui_icons::system::finish_background();
    fm_application::shutdown_index_background();
    #[cfg(feature="experimental-compact-index")]
    if let Some(client)=product_index {
        if let Err(error)=client.shutdown(std::time::Duration::from_secs(30)) {
            eprintln!("新索引未完成正常关闭，下次启动将检查恢复状态：{error}");
            record(serde_json::json!({"event":"product_index_shutdown_failed","error":error}));
        }
    }
    #[cfg(all(windows, feature = "native-search-default"))]
    if let Some(runtime) = native_runtime {
        runtime.shutdown();
    }
    #[cfg(all(windows, feature = "experimental-native-filename-index"))]
    if fm_application::lertaro_query::configured() {
        let _ = fm_application::lertaro_query::shutdown();
    }
    lifecycle::stopped();
    drop(instance);
    if app_lifecycle::take_import_restart() {
        profile_backup_ui::restart(&restart_exe, &profile_request);
    }
}

#[cfg(all(test,windows))]
mod folder_size_normal_refresh_gpui_tests;
#[cfg(test)]
mod folder_size_sort_gpui_tests;

#[cfg(all(test, windows, feature = "internal-diagnostics", feature = "experimental-compact-index"))]
mod interaction_retention_gpui_tests;

#[cfg(all(test, windows, feature = "internal-diagnostics", feature = "experimental-compact-index"))]
mod reference_motion_gpui_tests;

#[cfg(test)]
mod default_ranking_search_gpui_tests;
