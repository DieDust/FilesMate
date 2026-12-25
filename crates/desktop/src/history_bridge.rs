use crate::*;
use fm_operations::coordinator::{
    Coordinator,
    history::{HistorySnapshot, RecoveryReview, RecoveryStatus},
};
use operation_history::{HistoryAction, WorkspaceKey, WorkspaceRecord};
fn empty_history() -> HistorySnapshot {
    HistorySnapshot {
        checks: Default::default(),
        next_operation_id: Some(1),
        undo: vec![],
        redo: vec![],
        preserved: vec![],
        recent: vec![],
        retained_bytes: 0,
        can_undo: false,
        can_redo: false,
        outcome_unknown: false,
        completed_move: None, shell_recovery: Vec::new(),
    }
}
impl OperationHub {
    pub(super) fn history_command(&mut self, command: FileCommand, cx: &mut Context<Self>) {
        let enabled = self.history.as_ref().is_some_and(|s| match command {
            FileCommand::Undo => operation_history::undo_target(s, false).is_some(),
            FileCommand::Redo => operation_history::redo_target(s, false).is_some(),
            _ => false,
        });
        if !self.settings_delete_available() || self.operation_policy.pending_delete().is_some() || !enabled { return; }
        let owned_history = fm_application::owned_history_directory();
        let Some(root) = (if self.user_operations { Some(&owned_history) } else { self.roots.first() }) else {
            return;
        };
        match Runtime::capture(
            next(),
            CommandOrigin::Menu,
            OperationKind::Copy,
            vec![],
            root,
        ) {
            Ok(captured) => self.request(
                FileRequest {
                    schema: OPERATION_SCHEMA,
                    captured,
                    command,
                },
                cx,
            ),
            Err(e) => {
                self.message = e;
                cx.notify();
            }
        }
    }
    pub(super) fn history_command_expected(&mut self,command:FileCommand,expected:u64,cx:&mut Context<Self>) {
        let busy=!self.settings_delete_available() || self.operation_policy.pending_delete().is_some();
        let target=self.history.as_ref().and_then(|s|match command {
            FileCommand::Undo=>operation_history::undo_target(s,busy),
            FileCommand::Redo=>operation_history::redo_target(s,busy),_=>None,
        });
        if target!=Some(expected) {self.message=fm_settings::localization::tr("操作记录已变化，请重新选择撤销或重做").into();self.history_ui_revision=self.history_ui_revision.wrapping_add(1);cx.notify();return;}
        self.history_command(command,cx);
    }
    pub(super) fn review_history(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.system_pending>0 || self.recycle.is_busy() || fm_platform_windows::native_drag::is_active() {
            self.message=fm_settings::localization::tr("history.recovery.busy").into();cx.notify();return;
        }
        let generation = self.history_generation.wrapping_add(1);
        match self.runtime.review_owned_history(generation) {
            Ok(()) => {
                self.history_generation = generation;
                self.history_pending = Some(generation);
                self.busy = true;
                self.progress = None;
                self.message = fm_settings::localization::tr("history.recovery.checking").into();
            }
            Err(e) => self.message = e,
        }
        self.history_ui_revision = self.history_ui_revision.wrapping_add(1);
        cx.notify();
    }
    pub(super) fn resume_history(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.busy || self.system_pending>0 || self.recycle.is_busy() || fm_platform_windows::native_drag::is_active() {
            self.message=fm_settings::localization::tr("history.recovery.busy").into();cx.notify();return;
        }
        if !self
            .journals
            .iter()
            .any(|j| j.path == path && j.review.status == RecoveryStatus::Ready)
        {
            self.message = fm_settings::localization::tr("history.recovery.required").into();
            cx.notify();
            return;
        }
        let generation = self.history_generation.wrapping_add(1);
        match self
            .runtime
            .resume_owned_history(generation, self.roots.clone(), path.clone())
        {
            Ok(()) => {
                self.history_generation = generation;
                self.history_pending = Some(generation);
                self.busy = true;
                self.progress = None;
                self.message = fm_settings::localization::tr("history.recovery.loading").into();
            }
            Err(e) => self.message = e,
        }
        record(
            serde_json::json!({"event":"history_resume_requested","generation":generation,"path":path}),
        );
        self.history_ui_revision = self.history_ui_revision.wrapping_add(1);
        cx.notify();
    }
    pub(super) fn accept_history_review(
        &mut self,
        generation: u64,
        result: Result<Vec<(PathBuf, RecoveryReview)>, String>,
    ) {
        if self.history_pending != Some(generation) {
            return;
        }
        self.history_pending = None;
        self.busy = false;
        self.runtime.operation_finished();
        match result {
            Ok(reviews) => {
                self.journals = reviews
                    .into_iter()
                    .map(|(path, review)| operation_history::JournalReview { path, review })
                    .collect();
                self.message = fm_settings::localization::format(
                    "history.recovery.checked", &[("count", self.journals.len().to_string())],
                );
            }
            Err(e) => self.message = e,
        }
        record(
            serde_json::json!({"event":"history_review_terminal","generation":generation,"journals":self.journals.len(),"message":self.message}),
        );
    }

    fn can_continue_file_operations(&self) -> bool {
        !self.busy && self.system_pending == 0 && !self.recycle.is_busy()
            && !self.operation_ids_exhausted && self.operation_policy.pending_delete().is_none()
            && self.shell.reservation.is_none() && self.shell.controller.is_stopped()
            && !fm_platform_windows::native_drag::is_active()
            && self.history.as_ref().is_some_and(|history| history.outcome_unknown)
    }

    fn continue_file_operations(&mut self, cx: &mut Context<Self>) {
        if !self.can_continue_file_operations() {
            return;
        }
        let generation = self.history_generation.wrapping_add(1);
        match self.runtime.continue_file_operations(generation) {
            Ok(()) => {
                self.history_generation = generation;
                self.history_pending = Some(generation);
                self.busy = true;
                self.progress = None;
                self.message = fm_settings::localization::tr("history.starting_new_record").into();
            }
            Err(error) => self.message = fm_settings::localization::format(
                "history.continue_failed", &[("error", error)],
            ),
        }
        self.history_ui_revision = self.history_ui_revision.wrapping_add(1);
        cx.notify();
    }

    pub(super) fn accept_history_resume(
        &mut self,
        generation: u64,
        result: Result<std::sync::Arc<std::sync::Mutex<Coordinator>>, String>,
        continuing: bool,
    ) {
        if self.history_pending != Some(generation) {
            return;
        }
        self.history_pending = None;
        match result.and_then(|coordinator| self.runtime.install_history(coordinator)) {
            Ok(snapshot) => {
                match snapshot.next_operation_id {
                    Some(n) if n < i64::MAX as u64 => {
                        IDS.fetch_max(n, Ordering::Relaxed);
                        self.operation_ids_exhausted = false;
                    }
                    _ => self.operation_ids_exhausted = true,
                }
                self.undo_depth = snapshot.undo.len();
                self.history = Some(snapshot);
                if continuing {
                    self.resync_required = true;
                    self.revision = self.revision.wrapping_add(1);
                    self.message = fm_settings::localization::tr("history.file_operations_continued").into();
                } else {
                    self.message = fm_settings::localization::tr("history.recovery.loaded").into();
                }
            }
            Err(e) => {
                self.runtime.operation_finished();
                self.message = if continuing {
                    fm_settings::localization::format("history.continue_failed", &[("error", e)])
                } else {
                    e
                };
            }
        }
        self.busy = false;
        record(
            serde_json::json!({"event":"history_resume_terminal","generation":generation,"continuing":continuing,"message":self.message}),
        );
    }
}
impl Browser {
    fn workspace_history(&self, cx: &App) -> Vec<WorkspaceRecord> {
        let tabs_can_reopen = self.tabs.len() < fm_settings::TAB_LIMIT && self.session_closing.is_none();
        let tags_are_idle = self.tag_history_idle();
        self.tag_deletions().iter().map(|deletion| WorkspaceRecord {
            key: WorkspaceKey::DeletedTag(deletion.id),
            title: "history.workspace.deleted_tag",
            subject: if deletion.count == 1 { deletion.name.clone() } else {
                fm_settings::localization::format("history.workspace.tag_count", &[("count", deletion.count.to_string())])
            },
            at_ms: Some(deletion.at_ms),
            restored: deletion.restored,
            can_undo: tags_are_idle && !deletion.restored,
        }).chain(self.closed_tabs.iter().rev().filter(|tab| tab.session_action).map(|tab| WorkspaceRecord {
            key: WorkspaceKey::ClosedTab(tab.id),
            title: "history.workspace.closed_tab",
            subject: tab.display_title(),
            at_ms: tab.at_ms,
            restored: tab.restored,
            can_undo: tabs_can_reopen && !tab.restored,
        })).chain(self.preferences.read(cx).appearance_history()).collect()
    }

    pub(super) fn recent_undo_action(&self, cx: &App) -> Option<HistoryAction> {
        if self.tag_deletion_pending() || self.session_closing.is_some() { return None; }
        let hub = self.operations.read(cx);
        let history = hub.history.as_ref();
        let busy = !hub.settings_delete_available() || hub.operation_policy.pending_delete().is_some();
        let file = history.and_then(|view| operation_history::undo_target(view, busy))
            .map(|id| (id, history.and_then(|view| view.recent.iter().rev()
                .find(|entry| entry.report.operation == id)).and_then(|entry| entry.recorded_at_ms)));
        let deleted = self.tag_deletions().iter().find(|tag| !tag.restored)
            .map(|tag| (WorkspaceKey::DeletedTag(tag.id), Some(tag.at_ms), self.tag_history_idle()));
        let closed = self.closed_tabs.iter().rev().find(|tab| tab.session_action && !tab.restored)
            .map(|tab| (WorkspaceKey::ClosedTab(tab.id), tab.at_ms, self.tabs.len() < fm_settings::TAB_LIMIT));
        let settings = self.preferences.read(cx).settings_history_step(false)
            .filter(|step| step.appearance || self.tabs[self.active].kind == TabKind::Settings)
            .map(|step| (WorkspaceKey::DisplaySettings(step.id), Some(step.at_ms), true));
        let workspace = [deleted, closed, settings].into_iter().flatten().max_by_key(|(_, at, _)| *at);
        match (workspace, file) {
            (Some((key, time, available)), file) if file.is_none_or(|(_, at)| time >= at) =>
                available.then_some(HistoryAction::UndoWorkspace(key)),
            (_, Some((id, _))) => Some(HistoryAction::UndoOperation(id)),
            _ => None,
        }
    }

    pub(super) fn undo_recent(&mut self, cx: &mut Context<Self>) {
        if let Some(action) = self.recent_undo_action(cx) { self.history_action(action, cx); }
    }

    pub(super) fn sync_history_panel(&mut self, cx: &mut Context<Self>) {
        let owner=cx.entity_id().as_u64();let visible=self.show_history;
        self.operations.update(cx,|hub,_|hub.runtime.set_history_checks_visible(owner,visible));
        let hub = self.operations.read(cx);
        let settings_redo = self.preferences.read(cx).settings_history_target(true);
        let workspace_records = self.workspace_history(cx);
        let panel = self.history_panel.read(cx);
        if self.seen_history_revision == hub.history_ui_revision && panel.settings_redo == settings_redo
            && panel.workspace_records == workspace_records {
            return;
        }
        self.seen_history_revision = hub.history_ui_revision;
        let mut raw = hub.history.clone().unwrap_or_else(empty_history);
        hub.delete_feedback.present_choices(&mut raw.recent);
        let prefs = operation_preferences_host::snapshot(cx);
        let snapshot = fm_operations::preferences::history_for_display(raw.clone(), &prefs.operations).unwrap_or(raw);
        let busy = !hub.settings_delete_available() || hub.operation_policy.pending_delete().is_some();
        let expanded=self.show_history;
        let active_operation=hub.busy;
        let can_continue_files = hub.can_continue_file_operations();
        let progress = prefs.operations.show_progress.then(|| hub.progress.clone()).flatten();
        let live_progress = hub.file_progress.as_ref()
            .filter(|progress| prefs.operations.show_progress && !progress.status.terminal()).cloned();
        let journals = hub.journals.clone();
        let settings_activity = hub.settings_activity.clone();
        self.history_panel.update(cx, |panel, cx| {
            panel.workspace_records = workspace_records;
            panel.settings_activity = settings_activity;
            panel.settings_redo = settings_redo;
            panel.can_continue_files = can_continue_files;
            panel.configure_popup(expanded,cx);
            panel.active_operation(active_operation, live_progress);
            panel.update(snapshot, busy, progress, journals, cx)
        });
    }
    pub(super) fn history_action(&mut self, action: HistoryAction, cx: &mut Context<Self>) {
        match action {
            HistoryAction::UndoOperation(id)=>self.operations.update(cx,|h,cx|h.history_command_expected(FileCommand::Undo,id,cx)),
            HistoryAction::RedoOperation(id)=>self.operations.update(cx,|h,cx|h.history_command_expected(FileCommand::Redo,id,cx)),
            HistoryAction::RedoSettings(edit) => {
                if self.preferences.read(cx).settings_history_target(true) == Some(edit) {
                    self.step_preferences(true, cx);
                }
            }
            HistoryAction::UndoWorkspace(WorkspaceKey::DisplaySettings(edit)) => {
                if self.preferences.read(cx).settings_history_target(false) == Some(edit) {
                    self.step_preferences(false, cx);
                }
            }
            HistoryAction::UndoWorkspace(WorkspaceKey::DeletedTag(event)) => self.undo_tag_deletion(event, cx),
            HistoryAction::UndoWorkspace(WorkspaceKey::ClosedTab(id)) => self.reopen_history_tab(id, cx),
            HistoryAction::RemoveWorkspaceRecord(WorkspaceKey::ClosedTab(id)) => {
                let count = self.closed_tabs.len();
                self.closed_tabs.retain(|tab| tab.id != id);
                if self.closed_tabs.len() != count { self.persist_closed_history_removal(cx); }
                self.sync_history_panel(cx);
                cx.notify();
            }
            HistoryAction::RemoveWorkspaceRecord(WorkspaceKey::DisplaySettings(edit)) => {
                self.preferences.update(cx, |prefs, cx| prefs.hide_appearance_history(Some(edit), cx));
                self.sync_history_panel(cx);
                cx.notify();
            }
            HistoryAction::RemoveWorkspaceRecord(WorkspaceKey::DeletedTag(_)) => cx.notify(),
            HistoryAction::ClearRecords => {
                if let Some(service) = &self.transfer_ui.service {
                    service.clear_finished_tasks();
                    self.transfer_ui.snapshot = service.snapshot();
                    self.sync_transfer_history(cx);
                }
                if self.closed_tabs.iter().any(|tab| tab.session_action) {
                    self.closed_tabs.retain(|tab| !tab.session_action);
                    self.persist_closed_history_removal(cx);
                }
                self.preferences.update(cx, |prefs, cx| prefs.hide_appearance_history(None, cx));
                self.operations.update(cx, |hub, cx| {
                    hub.settings_activity.clear();
                    hub.delete_feedback.clear_finished();
                    hub.history_ui_revision = hub.history_ui_revision.wrapping_add(1);
                    cx.notify();
                });
                self.sync_history_panel(cx);
                cx.notify();
            }
            HistoryAction::Undo => self.undo_recent(cx),
            HistoryAction::Redo => self
                .operations
                .update(cx, |h, cx| h.history_command(FileCommand::Redo, cx)),
            HistoryAction::Cancel => {
                if self.operations.read(cx).recycle.is_busy() {
                    self.operations.update(cx,|hub,cx| {
                        hub.recycle.cancel_running();hub.runtime.wake_handle().notify();cx.notify();
                    });
                } else { self.cancel_active_operation(cx); }
            }
            HistoryAction::CancelTransfer(id) => {
                if let Some(service) = &self.transfer_ui.service {
                    service.cancel_task(&id);
                    self.transfer_ui.snapshot = service.snapshot();
                    self.sync_transfer_history(cx);
                    cx.notify();
                }
            }
            HistoryAction::OpenTransferFolder(path) => self.open_transfer_directory_tab(path, cx),
            HistoryAction::CopyTransferPath(path) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(path));
                self.operation_notice(crate::transfer_ui::l10n(
                    "已复制接收目录", "已複製接收目錄", "Receive folder copied", "受信フォルダーをコピーしました",
                ).into(), cx);
            }
            HistoryAction::ReviewJournal(_) => {
                self.operations.update(cx, |h, cx| h.review_history(cx))
            }
            HistoryAction::ResumeJournal(path) => self
                .operations
                .update(cx, |h, cx| h.resume_history(path, cx)),
            HistoryAction::ContinueFileOperations => self.operations.update(cx, |hub, cx| {
                hub.continue_file_operations(cx);
            }),
            HistoryAction::JournalFolder(path)=>{
                if self.operations.read(cx).journals.iter().any(|journal|journal.path==path) {
                    if let Some(parent)=path.parent() {
                        let parent=parent.to_owned();
                        record(serde_json::json!({"event":"history_recovery_folder","path":parent}));
                        self.show_history=false;
                        self.navigate_at(self.active,parent,cx);
                    }
                }
            }
            HistoryAction::Locate(file) => self.locate_captured_file(file, cx),
            HistoryAction::OpenRecycleBin => {
                self.close_operation_details(self.operation_notification(cx), cx);
                self.open_recycle_page(cx);
            }
            HistoryAction::CopyPath(file) => {
                // Copy the recorded text, also when the operation moved the source away.
                if let Err(error) = fm_platform_windows::file_clipboard::write_paths(
                    self.native_handle, std::slice::from_ref(&file),
                ) {
                    self.operation_error(error.to_string(), cx);
                }
            }
            HistoryAction::Open(file) => {
                let request = SystemRequest {
                    schema: SYSTEM_COMMAND_SCHEMA,
                    id: next(),
                    origin: CommandOrigin::Menu,
                    session: self.tabs[self.active].session.id,
                    command: SystemCommand::Open,
                    files: vec![file],
                };
                let owner = self.native_handle;
                self.operations
                    .update(cx, |h, cx| h.system(request, owner, cx));
            }
            _ => {}
        }
    }
}
