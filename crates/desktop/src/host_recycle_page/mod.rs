//! Existing Browser tab projection and the shared OperationHub boundary.
pub mod coordinator;
mod render;
pub(crate) mod empty_entry;
pub(crate) mod empty_executor;
pub(crate) mod empty_motion;
pub(crate) mod interaction;
mod selection;
mod projection;
#[cfg(test)]
mod empty_gpui_tests;
use crate::*;
use fm_recycle_bin::{Failure, RecycleIdentity};
use selection::Intent;
pub use coordinator::Coordinator;

pub(super) fn track_browser(cx: &mut Context<Browser>) {
    cx.on_release(|browser,cx| {
        let sessions=browser.tabs.iter().filter(|t|t.kind==TabKind::Recycle).map(|t|t.session.id).collect::<Vec<_>>();
        if sessions.is_empty() {return;}
        browser.operations.update(cx,|hub,cx| {
            for session in sessions {hub.recycle.close(session);}
            hub.runtime.wake_handle().notify();
            cx.notify();
        });
    }).detach();
}
impl OperationHub {
    pub(super) fn begin_recorded_recycle(
        &mut self,
        command: FileCommand,
        start: impl FnOnce(&mut Coordinator, u64) -> Result<fm_recycle_bin::RecycleTicket, Failure>,
        cx: &mut Context<Self>,
    ) {
        let blocked = self.busy || self.system_pending > 0
            || fm_platform_windows::native_drag::is_active() || self.operation_ids_exhausted
            || self.history.as_ref().is_some_and(|history| history.outcome_unknown);
        if blocked {
            self.message = failure_text(&Failure::new(fm_recycle_bin::ErrorKind::Busy, "A shared operation is still running"));
            cx.notify();
            return;
        }
        let operation = next();
        let empty = matches!(command, FileCommand::EmptyRecycleBin);
        let receipt = match self.runtime.begin_recycle_receipt(operation, command.clone(), self.roots.clone()) {
            Ok(receipt) => receipt,
            Err(error) => {
                self.message = error;
                self.terminal_message = None;
                cx.notify();
                return;
            }
        };
        let preferences = operation_preferences_host::snapshot(cx).operations;
        self.recycle_receipt = Some((receipt, preferences));
        self.delete_feedback.start(operation, &command, None, None);
        match start(&mut self.recycle, operation) {
            Ok(ticket) => {
                self.busy = true;
                self.progress = None;
                self.terminal_message = None;
                self.message = fm_settings::localization::tr(if empty {
                    "正在执行已确认的回收站清空请求"
                } else {
                    "恢复所选回收站项目中"
                }).into();
                if empty {
                    record(serde_json::json!({"event":"recycle_empty_started","ticket":ticket,"explicit_confirmation":true}));
                } else {
                    record(serde_json::json!({"event":"recycle_command_started","ticket":ticket,"restore":true}));
                }
                self.runtime.wake_handle().notify();
            }
            Err(error) => self.finish_recorded_recycle(operation, vec![empty_receipt(Some(&error))], cx),
        }
        cx.notify();
    }

    fn finish_recorded_recycle(&mut self, operation: u64, items: Vec<ItemReceipt>, cx: &mut Context<Self>) {
        if self.recycle_receipt.as_ref().is_none_or(|(receipt, _)| receipt.operation() != operation) {
            return;
        }
        let (receipt, preferences) = self.recycle_receipt.take().unwrap();
        match self.runtime.finish_recycle_receipt(receipt, items) {
            Ok((report, history)) => {
                self.accept_operation_effects(fm_operations::preferences::Effects::from_report(&report, &preferences, Vec::new()));
                self.accept_file_report(report, history, cx);
            }
            Err(error) => {
                self.runtime.operation_finished();
                self.busy = false;
                self.progress = None;
                self.terminal_message = None;
                self.message = format!("{} · {error}", fm_settings::localization::tr("结果待核对"));
                self.delete_feedback.finish_unknown(operation, error);
                if let Some(history) = &mut self.history {
                    history.outcome_unknown = true;
                    history.can_undo = false;
                    history.can_redo = false;
                }
            }
        }
        self.history_ui_revision = self.history_ui_revision.wrapping_add(1);
    }

    pub(super) fn pump_recycle(&mut self, cx: &mut Context<Self>) {
        let batch=self.recycle.pump();
        let feedback_ticked = self.recycle.tick_empty_feedback(std::time::Instant::now());
        if let Some(mut progress)=batch.progress {
            progress.phase = progress_label(&progress);
            self.message = progress.phase.clone();
            self.progress = Some(progress);
        }
        let receipt = batch.empty_receipt.as_ref().map(|(operation, failure)| {
            (*operation, vec![empty_receipt(failure.as_ref())])
        }).or_else(|| {
            if !batch.restore_terminal { return None; }
            let completion = &self.recycle.completion;
            completion.ticket.map(|ticket| (ticket.operation, restore_receipts(&completion.items)))
        });
        if let Some((operation, items)) = receipt {
            self.finish_recorded_recycle(operation, items, cx);
        } else if batch.terminal {
            self.busy = false;
            self.progress = None;
            self.message = batch.errors.iter().take(3).map(failure_text).collect::<Vec<_>>().join(" · ");
        }
        if !batch.directories.is_empty() || batch.outcome_unknown {
            self.changed_paths=batch.directories;
            fm_application::reconcile_directory_changes(self.changed_paths.clone(), None);
            self.resync_required=batch.outcome_unknown;
            self.revision=self.revision.wrapping_add(1);
            self.locations.push_back((self.revision,vec![]));
            while self.locations.len()>8 {self.locations.pop_front();}
        }
        if batch.budget_exhausted {self.runtime.wake_handle().notify();}
        if batch.changed || feedback_ticked {
            self.history_ui_revision=self.history_ui_revision.wrapping_add(1);
            cx.notify();
        }
    }
    fn begin_recycle(&mut self, session: u64, restore: bool, cx: &mut Context<Self>) {
        if restore {
            self.begin_recorded_recycle(FileCommand::RestoreRecycleBin,
                |recycle, operation| recycle.restore(session, false, operation), cx);
            return;
        }
        let blocked = self.busy || self.system_pending > 0 || fm_platform_windows::native_drag::is_active();
        match self.recycle.list(session, blocked, next()) {
            Ok(ticket) => {
                self.busy = true;
                self.progress = None;
                self.message = fm_settings::localization::tr("正在读取回收站").into();
                record(serde_json::json!({"event":"recycle_command_started","ticket":ticket,"restore":false}));
                self.runtime.wake_handle().notify();
            }
            Err(error) => self.message = failure_text(&error),
        }
        cx.notify();
    }
}

fn empty_receipt(failure: Option<&Failure>) -> ItemReceipt {
    let state = failure.map_or(ItemState::Complete, |failure| match failure.kind {
        fm_recycle_bin::ErrorKind::Cancelled => ItemState::Cancelled,
        fm_recycle_bin::ErrorKind::OutcomeUnknown => ItemState::OutcomeUnknown(failure_text(failure)),
        _ => ItemState::Failed(failure_text(failure)),
    });
    ItemReceipt {
        item: 0,
        source: None,
        destination: None,
        state,
        source_removed: false,
        undoable: false,
    }
}

fn restore_receipts(items: &[fm_recycle_bin::RestoreItemReport]) -> Vec<ItemReceipt> {
    if items.is_empty() {
        return vec![empty_receipt(Some(&Failure::new(
            fm_recycle_bin::ErrorKind::OutcomeUnknown, "Recycle service returned no restore result",
        )))];
    }
    items.iter().enumerate().map(|(item, result)| {
        let original = &result.identity.original_path;
        let (state, path, source_removed) = match &result.result {
            OperationResult::Complete { destination, source_removed } => {
                (ItemState::Complete, destination, *source_removed)
            }
            OperationResult::Cancelled => (ItemState::Cancelled, original, false),
            OperationResult::Failed { message, published, source_retained } => {
                (ItemState::Failed(message.clone()), published.as_ref().unwrap_or(original), !source_retained)
            }
            OperationResult::OutcomeUnknown { message } => {
                (ItemState::OutcomeUnknown(message.clone()), original, false)
            }
        };
        ItemReceipt {
            item,
            source: None,
            destination: Some(LocatedFile { id: result.identity.file_id, path: path.clone() }),
            state,
            source_removed,
            undoable: false,
        }
    }).collect()
}

fn progress_label(progress: &fm_contracts::OperationProgress) -> String {
    if progress.phase == "Emptying Recycle Bin permanently" {
        if let Some(step) = fm_recycle_bin::EmptyProgress::from_operation_progress(progress) {
            if step.total_items > 0 && step.completed_items > 0 {
                return fm_settings::localization::format(
                    "已清理 {done} / {total} 项",
                    &[
                        ("done", step.completed_items.min(step.total_items).to_string()),
                        ("total", step.total_items.to_string()),
                    ],
                );
            }
        }
    }
    progress_text(&progress.phase)
}

fn progress_text(phase: &str) -> String {
    use fm_settings::localization::{format, tr};
    if let Some(position) = phase.strip_prefix("Restoring Recycle Bin item ") {
        return format("正在恢复 {position}…", &[("position", position.to_owned())]);
    }
    match phase {
        "Reading Recycle Bin" => tr("正在读取回收站").into(),
        phase if phase.starts_with("Reading Recycle Bin: ") => tr("正在读取回收站").into(),
        "Resolving selected Recycle Bin identities" => tr("正在恢复所选项目…").into(),
        "Recycle Bin restore finished" => tr("回收站恢复完成").into(),
        "Emptying Recycle Bin permanently" => tr("正在清空回收站…").into(),
        _ => phase.to_owned(),
    }
}

fn failure_text(error:&Failure)->String {
    match error.hresult {
        Some(code)=>format!("{} · {:?} · HRESULT 0x{:08X}",error.message,error.kind,code as u32),
        None=>format!("{} · {:?}",error.message,error.kind),
    }
}
impl Browser {
    /// Called from the normal UI drain. Hidden pages remain dirty until activated.
    pub(crate) fn refresh_visible_recycle(&mut self, cx: &mut Context<Self>) {
        let hidden=coordinator::hidden_list_sessions(
            self.tabs.iter().map(|tab|(tab.session.id,tab.kind==TabKind::Recycle)),
            self.tabs.get(self.active).map(|tab|tab.session.id));
        if hidden.iter().any(|session|self.operations.read(cx).recycle.cancellable_list(*session)) {
            self.operations.update(cx,|hub,cx| {
                let mut changed=false;
                for session in hidden {changed |= hub.recycle.cancel_hidden_list(session);}
                if changed {hub.runtime.wake_handle().notify();cx.notify();}
            });
        }
        let Some(tab)=self.tabs.get(self.active).filter(|tab|tab.kind==TabKind::Recycle) else {return;};
        let session=tab.session.id;
        let hub=self.operations.read(cx);
        if !hub.recycle.refresh_required(session) || hub.busy || hub.system_pending>0
            || hub.recycle.is_busy() || fm_platform_windows::native_drag::is_active() {return;}
        self.operations.update(cx,|hub,cx|hub.begin_recycle(session,false,cx));
    }

    fn recycle_selection_error(&self, error: selection::Error, cx: &mut Context<Self>) {
        let message = match error {
            selection::Error::Unknown => "选择区域含有未核实的项目，请刷新后重试。",
            selection::Error::Limit => "回收站最多选择256项，请缩小选择范围。",
        };
        self.operation_error(fm_settings::localization::tr(message).into(), cx);
    }
    fn recycle_projection(&self, cx: &App) -> Option<projection::Projection> {
        let tab = &self.tabs[self.active];
        if tab.kind != TabKind::Recycle { return None; }
        let hub = self.operations.read(cx);
        let page = hub.recycle.page(tab.session.id)?;
        let stamp = projection::Stamp { session: tab.session.id, ticket: page.ticket?,
            revision: hub.recycle.revision(), presentation: self.recycle_input.presentation };
        let mut cached = self.recycle_input.projection.borrow_mut();
        if !cached.as_mut().is_some_and(|projection| projection.retag(stamp, page.entries.len())) {
            *cached = Some(projection::Projection::new(stamp, &page.entries, &tab.options,
                self.recycle_input.filter.as_ref().map(|(_, filter)| filter)));
        }
        cached.clone()
    }
    fn recycle_projection_current(&self, stamp: projection::Stamp, cx: &App) -> bool {
        let tab = &self.tabs[self.active];
        let hub = self.operations.read(cx);
        tab.kind == TabKind::Recycle && tab.session.id == stamp.session
            && self.recycle_input.presentation == stamp.presentation && hub.recycle.revision() == stamp.revision
            && hub.recycle.page(stamp.session).is_some_and(|p| p.ticket == Some(stamp.ticket) && !p.running)
    }
    fn recycle_selection_intent(&mut self, session: u64, ticket: fm_recycle_bin::RecycleTicket,
        intent: Intent, expected: Option<projection::Stamp>, cx: &mut Context<Self>) -> bool {
        let Some(projection) = self.recycle_projection(cx).filter(|p| p.stamp.session == session
            && p.stamp.ticket == ticket && expected.is_none_or(|stamp| p.stamp == stamp)) else { return false; };
        let applied = self.operations.update(cx, |hub, cx| {
            if hub.recycle.revision() != projection.stamp.revision { return Ok(false); }
            let Some(page) = hub.recycle.page(session).filter(|p| p.ticket == Some(ticket) && !p.running) else { return Ok(false); };
            let rows = projection.sources.iter().map(|i| page.entries.get(*i).and_then(|e| e.identity.as_ref())).collect::<Vec<_>>();
            let base = rows.iter().flatten().filter(|id| page.is_selected(id)).copied().collect::<Vec<_>>();
            let ids = selection::plan(&rows, &base, intent, fm_recycle_bin::MAX_SELECTION)?
                .into_iter().cloned().collect::<Vec<_>>();
            let changed = hub.recycle.replace_selection(session, ticket, &ids);
            if changed { cx.notify(); }
            Ok(changed)
        });
        match applied {
            Ok(applied) => { if applied { cx.notify(); } applied }
            Err(error) => { self.recycle_selection_error(error, cx); false }
        }
    }
    fn recycle_row_click(&mut self, stamp: projection::Stamp, index: usize,
        expected: &RecycleIdentity, modifiers: Modifiers, cx: &mut Context<Self>) {
        if !self.recycle_projection_current(stamp, cx) { return; }
        let Some(projection) = self.recycle_projection(cx) else { return; };
        let anchor = {
            let hub = self.operations.read(cx);
            let Some(page) = hub.recycle.page(stamp.session) else { return; };
            if projection.source(stamp, index, &page.entries, Some(expected)).is_none() { return; }
            self.tabs[self.active].recycle_anchor.as_ref()
                .and_then(|id| projection.position(&page.entries, id)).unwrap_or(index)
        };
        let intent = if modifiers.shift { Intent::Range { anchor, end: index, additive: modifiers.control } }
            else { Intent::One { index, toggle: modifiers.control } };
        if self.recycle_selection_intent(stamp.session, stamp.ticket, intent, Some(stamp), cx) {
            self.tabs[self.active].recycle_cursor = Some(expected.clone());
            if !modifiers.shift { self.tabs[self.active].recycle_anchor = Some(expected.clone()); }
        }
    }
    fn recycle_icon_toggle(&mut self, stamp: projection::Stamp, index: usize,
        expected: &RecycleIdentity, cx: &mut Context<Self>) {
        self.recycle_row_click(stamp, index, expected, Modifiers { control: true, ..Modifiers::default() }, cx);
    }
    pub(super) fn recycle_action_state(&self,key:&str,cx:&App)->ui_catalog::CommandState {
        if key=="open-recycle-bin" {return ui_catalog::CommandState::enabled(self.is_primary);}
        let Some(session) = self.active_recycle_session(cx) else {
            return ui_catalog::CommandState::enabled(false);
        };
        if key=="recycle-empty" {
            let ticket=self.operations.read(cx).recycle.page(session).and_then(|p|p.ticket);
            return ui_catalog::CommandState::enabled(empty_entry::available(self,session,ticket,cx));
        }
        let hub=self.operations.read(cx);
        let page=hub.recycle.page(session);
        let allowed=page.is_some_and(|p|match key {
            "recycle-refresh"=>!hub.busy && hub.system_pending==0 && !hub.recycle.is_busy() && !fm_platform_windows::native_drag::is_active(),
            "recycle-restore"=>!hub.busy && hub.system_pending==0 && !hub.recycle.is_busy()
                && !fm_platform_windows::native_drag::is_active() && !p.running && p.selected_count()>0 && !hub.recycle.refresh_required(session)
                && !hub.operation_ids_exhausted && !hub.history.as_ref().is_some_and(|h|h.outcome_unknown),
            "recycle-cancel"=>p.running,
            "recycle-entry"=>!p.running,
            _=>false,
        });
        ui_catalog::CommandState::enabled(allowed)
    }
    pub(super) fn active_recycle_session(&self, cx: &App) -> Option<u64> {
        let tab = self.tabs.get(self.active)?;
        (tab.kind == TabKind::Recycle && !tab.sleeping && self.session_closing.is_none()
            && self.operations.read(cx).recycle.page(tab.session.id).is_some()).then_some(tab.session.id)
    }
    pub(crate) fn recycle_filter_draft(&self) -> fm_query::suggestions::SavedSearch {
        self.recycle_input.filter.as_ref().map_or_else(Default::default, |(saved, _)| saved.clone())
    }
    pub(crate) fn apply_recycle_filter(&mut self, saved: fm_query::suggestions::SavedSearch, cx: &mut Context<Self>) {
        let Some(session) = self.active_recycle_session(cx) else { return; };
        let result = (|| {
            saved.validate_listing_filter()?;
            let categories = self.preferences.read(cx).prefs.search.category_values()?;
            let category = categories.iter().find(|category| category.id == saved.category_id)
                .ok_or_else(|| fm_settings::localization::tr("分类已删除，请重新选择").to_owned())?;
            fm_index::EntryPredicate::new(&saved.query, category)
        })();
        let filter = match result {
            Ok(filter) => filter,
            Err(error) => { self.operation_error(fm_settings::localization::validation_error(&error), cx); return; }
        };
        if self.recycle_filter_draft() == saved { return; }
        // Filter changes must not leave hidden items selected for Restore.
        let ticket = self.operations.read(cx).recycle.page(session)
            .filter(|page| page.selected_count() > 0).and_then(|page| page.ticket);
        if let Some(ticket) = ticket {
            if !self.operations.update(cx, |hub, cx| {
                let cleared = hub.recycle.replace_selection(session, ticket, &[]);
                if cleared { cx.notify(); }
                cleared
            }) { return; }
        }
        self.tabs[self.active].recycle_anchor = None;
        self.tabs[self.active].recycle_cursor = None;
        self.recycle_input.filter = Some((saved, filter));
        self.refresh_recycle_projection(cx);
    }
    pub(crate) fn refresh_recycle_projection(&mut self, cx: &mut Context<Self>) {
        self.recycle_marquee_cancel(cx);
        self.recycle_input.invalidate_presentation();
        self.tabs[self.active].scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.accessibility_epoch += 1;
        cx.notify();
    }
    pub(super) fn recycle_toolbar_command(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(session) = self.active_recycle_session(cx) else { return; };
        if !self.chrome_action_enabled(key, cx) { return; }
        let ticket = self.operations.read(cx).recycle.page(session).and_then(|p| p.ticket);
        match key {
            "recycle-empty" => empty_entry::request(self, session, ticket, cx),
            "recycle-restore" => {
                if let Some(ticket) = ticket { self.restore_recycle_if_current(session, ticket, cx); }
            }
            "recycle-refresh" => self.recycle_command(session, false, cx),
            "recycle-cancel" => self.cancel_recycle(cx),
            _ => {}
        }
    }
    fn restore_recycle_if_current(&mut self,session:u64,ticket:fm_recycle_bin::RecycleTicket,cx:&mut Context<Self>) {
        if !self.chrome_action_enabled("recycle-restore",cx) {return;}
        if !self.operations.read(cx).recycle.page(session).is_some_and(|p|p.ticket==Some(ticket)) {return;}
        self.recycle_command(session,true,cx);
    }
    pub(super) fn open_recycle_page(&mut self,cx:&mut Context<Self>) {
        if crate::workspace_host::route_outer_page(self, cx, |owner, cx| owner.open_recycle_page(cx)) {
            return;
        }
        self.open_recycle_page_local(cx);
    }
    pub(crate) fn open_recycle_page_local(&mut self,cx:&mut Context<Self>) -> bool {
        if !self.is_primary {self.operation_error(fm_settings::localization::tr("请在文件窗口打开回收站").into(),cx);return false;}
        if let Some(index)=self.tabs.iter().position(|t|t.kind==TabKind::Recycle) {
            let activated = self.activate_page_host(self.tabs[index].session.id,cx);
            self.restore_list_focus=activated;
            return activated;
        }
        if self.tabs.len()>=fm_settings::TAB_LIMIT {self.operation_error(fm_settings::localization::tr("标签已满，请先关闭一个标签").into(),cx);return false;}
        let index=match self.add_tab_content(PathBuf::new(),TabKind::Recycle,cx){Ok(i)=>i,Err(e)=>{self.operation_error(e,cx);return false;}};
        let session=self.tabs[index].session.id;
        let opened=self.operations.update(cx,|hub,cx| {
            let result=hub.recycle.open(session);
            if result.is_ok(){hub.begin_recycle(session,false,cx);}
            result
        });
        if let Err(error)=opened {
            self.tabs.remove(index);self.operation_error(failure_text(&error),cx);return false;
        }
        let activated = self.activate_page_host(session,cx);
        self.restore_list_focus=activated;
        cx.notify();
        activated
    }
    pub(super) fn recycle_command(&mut self,session:u64,restore:bool,cx:&mut Context<Self>) {
        if self.tabs[self.active].session.id!=session || self.tabs[self.active].kind!=TabKind::Recycle {return;}
        if !restore {self.tabs[self.active].recycle_cursor=None;self.tabs[self.active].recycle_anchor=None;}
        self.operations.update(cx,|hub,cx| {
            if !restore { hub.recycle.clear_empty_feedback_on_manual_refresh(session); }
            hub.begin_recycle(session,restore,cx);
        });
    }
    pub(super) fn cancel_recycle(&mut self,cx:&mut Context<Self>) {
        if self.recycle_marquee_cancel(cx) { return; }
        let session=self.tabs[self.active].session.id;
        if let Some(projection) = self.recycle_projection(cx) {
            let stamp = projection.stamp;
            let has_selection = self.operations.read(cx).recycle.page(session)
                .is_some_and(|page| !page.running && page.selected_count() != 0);
            if has_selection && self.recycle_selection_intent(session, stamp.ticket, Intent::Clear, Some(stamp), cx) {
                self.tabs[self.active].recycle_anchor = None;
                self.tabs[self.active].recycle_cursor = None;
                return;
            }
        }
        self.operations.update(cx,|hub,cx| {
            hub.recycle.cancel(session);
            hub.runtime.wake_handle().notify();
            cx.notify();
        });
    }
    pub(crate) fn recycle_semantic_select(&mut self, session: u64, ticket: fm_recycle_bin::RecycleTicket,
        identity: RecycleIdentity, revision: u64, presentation: u64, additive: bool, cx: &mut Context<Self>) {
        let stamp = projection::Stamp { session, ticket, revision, presentation };
        if self.recycle_projection_current(stamp, cx) { self.recycle_select(session, ticket, identity, additive, cx); }
    }
    pub(super) fn recycle_select(&mut self, session: u64, ticket: fm_recycle_bin::RecycleTicket, identity: RecycleIdentity,
        additive: bool, cx: &mut Context<Self>) {
        let Some(projection) = self.recycle_projection(cx).filter(|p| p.stamp.session == session && p.stamp.ticket == ticket) else { return; };
        let index = self.operations.read(cx).recycle.page(session).filter(|p| !p.running)
            .and_then(|p| projection.position(&p.entries, &identity));
        let Some(index) = index else { return; };
        if self.recycle_selection_intent(session, ticket, Intent::One { index, toggle: additive }, Some(projection.stamp), cx) {
            self.tabs[self.active].recycle_anchor = Some(identity.clone());
            self.tabs[self.active].recycle_cursor = Some(identity);
        }
    }
    fn recycle_key(&mut self, key: &str, modifiers: Modifiers, cx: &mut Context<Self>) -> bool {
        if !matches!(key, "up" | "down" | "home" | "end" | "pageup" | "pagedown" | "space")
            && !(modifiers.control && key == "a") { return false; }
        let session = self.tabs[self.active].session.id;
        let Some(projection) = self.recycle_projection(cx) else { return false; };
        let (ticket, index, identity, intent) = {
            let hub = self.operations.read(cx);
            let Some(page) = hub.recycle.page(session).filter(|p| !p.running) else { return false; };
            let Some(ticket) = page.ticket else { return false; };
            let entries = projection.sources.iter().filter_map(|i| page.entries.get(*i)).collect::<Vec<_>>();
            let Some(first) = entries.iter().position(|e| e.identity.is_some()) else { return false; };
            if modifiers.control && key == "a" { (ticket, None, None, Some(Intent::All)) }
            else {
                let old = self.tabs[self.active].recycle_cursor.as_ref()
                    .and_then(|id| entries.iter().position(|e| e.identity.as_ref() == Some(id))).unwrap_or(first);
                let height = f32::from(self.tabs[self.active].scroll.0.borrow().base_handle.bounds().size.height);
                let step = (height / render::row_height(self.theme.read(cx)).max(1.)).floor().max(1.) as usize;
                let wanted = match key {
                    "up" => old.saturating_sub(1), "down" => (old + 1).min(entries.len() - 1),
                    "home" => 0, "end" => entries.len() - 1, "pageup" => old.saturating_sub(step),
                    "pagedown" => (old + step).min(entries.len() - 1), _ => old,
                };
                let next = if matches!(key, "up" | "end" | "pageup") {
                    (0..=wanted).rev().find(|i| entries[*i].identity.is_some()).unwrap_or(old)
                } else { (wanted..entries.len()).find(|i| entries[*i].identity.is_some()).unwrap_or(old) };
                let anchor = self.tabs[self.active].recycle_anchor.as_ref()
                    .and_then(|id| entries.iter().position(|e| e.identity.as_ref() == Some(id))).unwrap_or(old);
                let intent = if modifiers.shift { Some(Intent::Range { anchor, end: next, additive: modifiers.control }) }
                    else if modifiers.control && key != "space" { None }
                    else { Some(Intent::One { index: next, toggle: key == "space" }) };
                (ticket, Some(next), entries[next].identity.clone(), intent)
            }
        };
        if let Some(intent) = intent {
            if !self.recycle_selection_intent(session, ticket, intent, Some(projection.stamp), cx) { return true; }
        }
        if let Some(identity) = identity {
            self.tabs[self.active].recycle_cursor = Some(identity.clone());
            if !modifiers.shift && !(modifiers.control && key != "space") { self.tabs[self.active].recycle_anchor = Some(identity); }
        }
        if let Some(index) = index {
            let scroll = &self.tabs[self.active].scroll;
            let base = scroll.0.borrow().base_handle.clone();
            let top = -f32::from(base.offset().y);
            let viewport = f32::from(base.bounds().size.height);
            let row = render::row_height(self.theme.read(cx));
            if index as f32 * row < top { scroll.scroll_to_item(index, ScrollStrategy::Top); }
            else if (index + 1) as f32 * row > top + viewport { scroll.scroll_to_item(index, ScrollStrategy::Bottom); }
        }
        cx.notify(); true
    }
}
