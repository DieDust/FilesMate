//! Persistent reminders for file operations, backed by the existing progress and receipt data.
use crate::*;
use crate::operation_dialog::{Action, Tone};
use fm_settings::localization::tr;
use fm_platform_windows::accessibility::Role;
use std::{collections::HashSet, sync::Arc, time::{Duration, Instant}};

fn running()->&'static str {fm_settings::localization::tr("正在移到回收站")}
fn unsuccessful()->&'static str {tr("未移到回收站")}
fn successful()->&'static str {tr("已移到回收站")}
fn busy_hint()->&'static str {tr("文件或文件夹被占用。请关闭正在使用它的程序后重试。")}
fn access_hint()->&'static str {tr("访问被拒绝，请检查权限。")}
fn unknown_hint()->&'static str {tr("结果未确认，请先检查原位置和回收站。")}
fn lock(error:&str)->bool {
    let e=error.trim_end().to_ascii_lowercase();
    ["(os error 32)","(os error 33)","(0x80070020)","(0x80070021)"].iter().any(|suffix|e.ends_with(suffix))
}
fn denied(error:&str)->bool{
    let e=error.trim_end().to_ascii_lowercase();
    e.ends_with("(os error 5)")||e.ends_with("(0x80070005)")
}
fn target(file:&LocatedFile)->String {file.path.display().to_string()}
fn lines(s:String)->String {s.chars().map(|c|if c.is_control() && c!='\n'{' '}else{c}).take(1024).collect()}
#[derive(Clone)]
struct Notice {
    order: u64,
    id: u64,
    kind: Option<FileOperationKind>,
    active: bool,
    complete: bool,
    total: Option<u64>,
    title: String,
    details: String,
    completed_items: Option<String>,
    path: Option<String>,
    explorer: Option<LocatedFile>,
    recycled_batch: Option<(String, usize)>,
    error: bool,
    expires: Option<Instant>,
    retry: Option<FileRequest>,
    retained: Option<Arc<RetainedRecycleItems>>,
}

#[derive(Clone)]
struct RetainedRecycleItems {
    files: Vec<LocatedFile>,
    other_issues: bool,
}

fn confirmed_identity(file: &LocatedFile) -> bool {
    file.id.volume != 0 && file.id.object != 0
}

impl Notice {
    fn new(id: u64, title: String, details: String, error: bool) -> Self {
        Self {
            order: next(),
            id,
            kind: None,
            active: false,
            complete: false,
            total: None,
            title,
            details: lines(details),
            completed_items: None,
            path: None,
            explorer: None,
            recycled_batch: None,
            error,
            expires: Some(Instant::now() + notification_card::RESULT_RETENTION),
            retry: None,
            retained: None,
        }
    }

    fn result(&mut self, title: String, details: String, error: bool) {
        self.active = false;
        self.complete = false;
        self.title = title;
        self.details = lines(details);
        self.completed_items = None;
        self.expires = Some(Instant::now() + notification_card::RESULT_RETENTION);
        self.error = error;
    }
}

fn active_items(progress: &FileOperationProgress, total: u64) -> u64 {
    let items = &progress.items;
    items.completed.saturating_add(items.skipped).saturating_add(items.failed)
        .saturating_add(items.cancelled).saturating_add(items.outcome_unknown).min(total)
}

fn stage_title(command: &FileCommand) -> Option<&'static str> {
    use fm_settings::localization::tr;
    Some(match command {
        FileCommand::Transfer(OperationKind::Copy) => tr("正在复制"),
        FileCommand::Transfer(OperationKind::Move) => tr("正在移动"),
        FileCommand::Recycle => running(),
        FileCommand::DeleteNetwork { .. } => tr("operation.network_deleting"),
        FileCommand::DeletePermanent => tr("operation.permanent_deleting"),
        FileCommand::RestoreRecycleBin => tr("正在恢复所选项目…"),
        FileCommand::EmptyRecycleBin => tr("正在清空回收站…"),
        _ => return None,
    })
}

#[derive(Default)]
pub(super) struct State {
    temporary: Option<Notice>,
    eject: Option<Notice>,
    cards: Vec<Notice>,
    active: Option<u64>,
    pub(super) locked_recycle: Option<FileRequest>,
    pub(super) recycle_status: Option<(u64, String)>,
    // Map the initial recycle check to its confirmation. None means the
    // user cancelled. Only the UI copy of history uses this association.
    choices: std::collections::HashMap<u64, Option<u64>>,
}

impl State {
    pub(super) fn offered_delete(
        &mut self,
        report: &FileReport,
        confirmation: u64,
        recent: &[fm_operations::coordinator::history::HistoryEntry],
    ) -> bool {
        use crate::operation_feedback_model::recycle_failure;
        self.choices.retain(|id, _| recent.iter().any(|entry| entry.report.operation == *id));
        self.choices.insert(report.operation, Some(confirmation));
        // A real failure in another item must remain visible.
        if report.items.iter().any(|item| {
            !matches!(item.state, ItemState::Complete) && recycle_failure(item).is_none()
        }) {
            return false;
        }
        self.cards.retain(|card| card.id != report.operation);
        true
    }

    pub(super) fn cancel_choice(&mut self, confirmation: u64) {
        for choice in self.choices.values_mut() {
            if *choice == Some(confirmation) {
                *choice = None;
            }
        }
    }

    /// The journal retains both receipts. A capacity check is not a second
    /// failed user operation. Never drop successful, undoable batch members.
    pub(super) fn present_choices(&self, recent: &mut Vec<fm_operations::coordinator::history::HistoryEntry>) {
        use crate::operation_feedback_model::recycle_failure;
        recent.retain_mut(|entry| {
            let report = &mut entry.report;
            if entry.direction.is_some() || !matches!(report.command, FileCommand::Recycle) {
                return true;
            }
            let Some(decision) = self.choices.get(&report.operation) else { return true };
            if decision.is_some() && !report.items.is_empty()
                && report.items.iter().all(|item| recycle_failure(item).is_some())
            {
                return false;
            }
            for item in &mut report.items {
                if recycle_failure(item).is_some() {
                    item.state = if decision.is_none() { ItemState::Cancelled } else { ItemState::Skipped };
                }
            }
            true
        });
    }

    pub(super) fn take_locked_recycle(&mut self) -> Option<FileRequest> {
        let request = self.locked_recycle.take()?;
        // The dialog replaces the toast, never its durable history entry.
        self.cards.retain(|card| card.id != request.captured.id);
        Some(request)
    }

    pub(super) fn started(&mut self, request: &FileRequest) {
        self.locked_recycle = None;
        self.start(request.captured.id, &request.command, Some(request.captured.sources.len() as u64),
            request.captured.sources.first().map(target));
        if matches!(request.command, FileCommand::Transfer(OperationKind::Move))
            && request.captured.sources.iter().any(|s| s.id.volume != request.captured.target.id.volume)
            && let Some(card) = self.cards.last_mut().filter(|card| card.id == request.captured.id)
        {
            card.title = tr("cross_move.checking").into();
        }
    }

    pub(super) fn start(&mut self, id: u64, command: &FileCommand, total: Option<u64>, path: Option<String>) {
        self.recycle_status = None;
        let Some(title) = stage_title(command) else { return; };
        self.hide_preflight(id);
        self.active = Some(id);
        let mut card = Notice::new(id, title.into(), String::new(), false);
        card.kind = Some(FileOperationKind::for_command(command));
        card.active = true;
        card.expires = None;
        card.total = total;
        card.path = path;
        self.cards.push(card);
    }

    pub(super) fn running_id(&self) -> Option<u64> { self.active }

    pub(super) fn preflight(&mut self, id: u64) {
        let mut notice = Notice::new(id, fm_settings::localization::tr("正在核对选择，尚未移到回收站").into(),
            String::new(), false);
        notice.expires = Some(Instant::now() + Duration::from_secs(15));
        self.temporary = Some(notice);
    }

    pub(super) fn hide_preflight(&mut self, id: u64) {
        if self.temporary.as_ref().is_some_and(|notice| notice.id == id) {
            self.temporary = None;
        }
    }

    pub(super) fn error(&mut self, id: u64, detail: String) {
        self.hide_preflight(id);
        if let Some(card) = self.cards.iter_mut().find(|card| card.id == id) {
            card.result(unsuccessful().into(), detail, true);
        } else {
            self.cards.push(Notice::new(id, unsuccessful().into(), detail, true));
        }
    }

    pub(super) fn permission_retry_result(&mut self, id: u64, message: &str, success: bool) {
        // Retain independent warnings (e.g. a second item too large for the bin).
        self.cards.retain(|card| card.id != id || card.active || card.retained.is_some()
            || card.retry.is_some() || card.explorer.is_some());
        self.cards.push(Notice::new(id, message.to_owned(), String::new(), !success));
    }

    pub(super) fn settings_result(&mut self, title: String, details: String, error: bool) {
        self.temporary = Some(Notice::new(next(), title, details, error));
    }

    // Ejection can overlap a file operation. Keep its status separate from
    // deletion preflight and permission decisions, including on repeated attempts.
    pub(super) fn eject_status(&mut self, title: String, details: String, success: Option<bool>) {
        let mut notice = Notice::new(next(), title, details, success == Some(false));
        notice.complete = success == Some(true);
        notice.active = success.is_none();
        if notice.active { notice.expires = Some(Instant::now() + Duration::from_secs(15)); }
        self.eject = Some(notice);
    }

    pub(super) fn expire(&mut self) -> bool {
        let now = Instant::now();
        let count = self.cards.len();
        self.cards.retain(|notice| notice.expires.is_none_or(|until| now < until));
        let expired_temporary = self.temporary.as_ref().and_then(|notice| notice.expires)
            .is_some_and(|until| now >= until);
        if expired_temporary { self.temporary = None; }
        let expired_eject = self.eject.as_ref().and_then(|notice| notice.expires)
            .is_some_and(|until| now >= until);
        if expired_eject { self.eject = None; }
        expired_eject || expired_temporary || self.cards.len() != count
    }

    pub(super) fn clear_finished(&mut self) {
        self.cards.retain(|card| card.active);
        if self.eject.as_ref().is_some_and(|notice| !notice.active) { self.eject = None; }
    }

    fn dismiss(&mut self, order: u64) {
        if self.temporary.as_ref().is_some_and(|notice| notice.order == order) {
            self.temporary = None;
        }
        if self.eject.as_ref().is_some_and(|notice| notice.order == order) { self.eject = None; }
        self.cards.retain(|notice| notice.order != order);
    }

    fn take_retry(&mut self, order: u64) -> Option<FileRequest> {
        let request = self.cards.iter_mut().find(|notice| notice.order == order)?.retry.take()?;
        self.dismiss(order);
        Some(request)
    }

    pub(super) fn finish_unknown(&mut self, id: u64, detail: String) {
        if self.active != Some(id) { return; }
        self.active = None;
        if let Some(card) = self.cards.iter_mut().find(|card| card.id == id) {
            card.result(fm_settings::localization::tr("结果待核对").into(), detail, true);
        }
    }

    pub(super) fn finish(&mut self, report: &FileReport, request: Option<&FileRequest>, notify: bool) {
        self.reconcile_recycle_notices(report, request);
        if self.active != Some(report.operation) { return; }
        self.active = None;
        let Some(index) = self.cards.iter().position(|notice| notice.id == report.operation) else { return; };
        let card = &mut self.cards[index];
        match request.filter(|_| matches!(report.command, FileCommand::Recycle)) {
            Some(request) => finish_recycle(card, report, request),
            None => finish_operation(card, report),
        }
        if !notify && !card.error {
            self.cards.remove(index);
        }
    }

    fn reconcile_recycle_notices(&mut self, report: &FileReport, request: Option<&FileRequest>) {
        let Some(request) = request.filter(|request| request.captured.id == report.operation
            && std::mem::discriminant(&request.command) == std::mem::discriminant(&report.command)
            && matches!(report.command, FileCommand::DeletePermanent | FileCommand::DeleteNetwork { .. } | FileCommand::Recycle))
        else { return; };
        let removed: HashSet<_> = report.items.iter()
            .filter(|item| item.source_removed && matches!(item.state, ItemState::Complete))
            .filter_map(|item| item.source.as_ref().filter(|file| confirmed_identity(file)
                && request.captured.sources.get(item.item) == Some(*file)))
            .map(|file| (file.id, file.path.as_path()))
            .collect();
        if removed.is_empty() { return; }

        self.cards.retain_mut(|card| {
            let Some(retained) = &mut card.retained else { return true; };
            let removed_here = |file: &LocatedFile| removed.contains(&(file.id, file.path.as_path()));
            if !retained.files.iter().any(removed_here) { return true; }
            let retained = Arc::make_mut(retained);
            retained.files.retain(|file| !removed_here(file));
            let first = retained.files.first();
            if first.is_none() && !retained.other_issues { return false; }

            // A later receipt settles only its own identities. Keep unresolved
            // items visible and update any path and actions that referred to a removed file.
            card.path = first.map(target);
            card.explorer = first.cloned();
            card.retry = None;
            card.details = if retained.other_issues {
                tr("先前的回收操作还有未处理的项目，请查看记录。").into()
            } else {
                tr("还有 {count} 项未移到回收站，请查看记录。")
                    .replace("{count}", &retained.files.len().to_string())
            };
            true
        });
    }

}

fn finish_operation(card: &mut Notice, report: &FileReport) {
    use fm_settings::localization::tr;
    let total = card.total.unwrap_or(report.items.len() as u64);
    let deletion = matches!(report.command, FileCommand::DeletePermanent | FileCommand::DeleteNetwork { .. });
    let completed = report.items.iter()
        .filter(|item| matches!(item.state, ItemState::Complete) && (!deletion || item.source_removed))
        .count() as u64;
    // The coordinator returns a single, unbound failure when it rejects
    // the entire selection before admission. No member is unaccounted for.
    let rejected = matches!(report.command, FileCommand::Transfer(OperationKind::Move))
        && report.changed.is_empty() && matches!(report.items.as_slice(), [item]
            if !item.source_removed && !item.undoable && item.source.is_none()
                && item.destination.is_none() && matches!(&item.state, ItemState::Failed(_) | ItemState::Cancelled));
    let unknown = report.items.iter().any(|item| matches!(item.state, ItemState::OutcomeUnknown(_))
        || (deletion && matches!(item.state, ItemState::Complete) && !item.source_removed))
        || (!rejected && report.items.len() as u64 != total) || total == 0;
    let error = report.items.iter().find_map(crate::operation_feedback_model::file_failure);
    let retained = matches!(report.command, FileCommand::Transfer(OperationKind::Move))
        && report.items.iter().any(|item| matches!(item.state, ItemState::Cancelled)
            && !item.source_removed && item.destination.is_some() && item.undoable);
    let state = if unknown { tr("结果待核对") }
        else if completed == total { tr("已完成") }
        else if completed > 0 { tr("部分完成") }
        else if error.is_some() { tr("失败") }
        else if report.items.iter().any(|item| matches!(item.state, ItemState::Cancelled)) { tr("已取消") }
        else { tr("已跳过") };
    let title = format!("{} · {state}", crate::operation_history::command_label(&report.command));
    let completed_items = (total > 1).then(|| {
        tr("已完成 {done}/{total} 项")
            .replace("{done}", &completed.to_string()).replace("{total}", &total.to_string())
    });
    if error.is_some() {
        card.path = report.items.iter().find(|item| matches!(item.state, ItemState::Failed(_) | ItemState::OutcomeUnknown(_)))
            .and_then(|item| item.source.as_ref()).map(target);
    }
    let detail = error.map(|s| crate::operation_feedback_model::display_file_errors(s).into_owned())
        .unwrap_or_else(|| if retained { tr("cross_move.retained").into() } else { String::new() });
    card.result(title, detail, unknown || error.is_some() || retained);
    card.complete = !unknown && completed == total;
    card.completed_items = completed_items;
}

fn finish_recycle(card: &mut Notice, r: &FileReport, request: &FileRequest) {
        let total=request.captured.sources.len();
        let done=r.items.iter().filter(|item|matches!(item.state,ItemState::Complete)&&item.source_removed).count();
        let matches_selection = r.items.len() == total && r.items.iter().enumerate()
            .all(|(index, item)| item.item == index && item.source.as_ref() == request.captured.sources.get(index));
        let complete = total > 0 && done == total && matches_selection;
        if complete {
            let recycled_batch = if total > 1 {
                request.captured.sources[0].path.file_name()
                    .map(|name| (lines(name.to_string_lossy().into_owned()), total))
            } else {
                None
            };
            let detail = if total > 1 && recycled_batch.is_none() {
                fm_settings::localization::format("{} 项", &[("0", total.to_string())])
            } else {
                String::new()
            };
            card.result(successful().into(), detail, false);
            card.complete = true;
            card.recycled_batch = recycled_batch;
            card.path = (total == 1).then(|| target(&request.captured.sources[0]));
            return;
        }
        if matches_selection && crate::operation_feedback_model::recycle_cancelled_cleanly(r) {
            let title = if done == 0 { tr("已取消").into() }
                else { format!("{} {done}/{total}", successful()) };
            card.result(title, String::new(), false);
            card.path = None;
            return;
        }
        let uncertain=r.items.is_empty() || r.items.len()!=total || r.items.iter().any(|i|matches!(i.state,ItemState::OutcomeUnknown(_)) || (matches!(i.state,ItemState::Complete)!=i.source_removed));
        let title=if done>0 {format!("{} {done}/{total}",successful())}else if uncertain {tr("移到回收站的结果未确认").into()}else{unsuccessful().into()};
        let bad=r.items.iter().find(|i|matches!(i.state,ItemState::OutcomeUnknown(_)))
            .or_else(||r.items.iter().find(|i|!matches!(i.state,ItemState::Complete)||!i.source_removed));
        let mut retry=false;let mut details=String::new();
        let path = bad.and_then(|item| item.source.as_ref()).map(target);
        if let Some(i)=bad {
            match &i.state {
                ItemState::Failed(e) if crate::operation_feedback_model::recycle_in_use(i)
                    || (!i.source_removed && lock(e)) => {
                    details.push_str(busy_hint());
                    // Keep the original identity and require an explicit, single-item retry.
                    retry = total == 1 && matches_selection && r.operation == request.captured.id
                        && matches!(request.command, FileCommand::Recycle) && matches!(r.command, FileCommand::Recycle)
                        && !i.undoable && i.destination.is_none() && i.source.as_ref().is_some_and(confirmed_identity);
                }
                ItemState::Failed(e)=>{
                    if i.source_removed{details.push_str(unknown_hint());details.push('\n');}
                    else if denied(e) {details.push_str(access_hint());details.push('\n');}
                    let friendly=crate::operation_feedback_model::recycle_error_details(r);
                    if let Some(reason) = crate::operation_feedback_model::retained_message(i) {
                        details.push_str(reason);
                    } else {
                        details.push_str(if friendly.len() == 1 { &friendly[0] } else { e });
                    }
                }
                ItemState::OutcomeUnknown(e) => details.push_str(
                    crate::operation_feedback_model::unconfirmed_recycle_message(e).unwrap_or_else(unknown_hint)
                ),
                ItemState::Cancelled=>details.push_str(tr("已取消")),
                ItemState::Skipped=>details.push_str(tr("已跳过")),
                ItemState::Complete=>details.push_str(unknown_hint()),
            }
        } else {details.push_str(unknown_hint());}
        card.result(title, details, true);
        card.path = path;
        card.explorer = bad.filter(|item| crate::operation_feedback_model::recycle_native_refusal(item))
            .and_then(|item| item.source.clone());
        card.retry = retry.then(|| request.clone());
        if matches_selection {
            let files: Vec<_> = r.items.iter()
                .filter(|item| crate::operation_feedback_model::recycle_native_refusal(item)
                    || crate::operation_feedback_model::recycle_in_use(item)
                    || crate::operation_feedback_model::recycle_failure(item).is_some())
                .filter_map(|item| item.source.as_ref().filter(|file| confirmed_identity(file)).cloned())
                .collect();
            if !files.is_empty() {
                card.retained = Some(Arc::new(RetainedRecycleItems {
                    other_issues: done + files.len() != total,
                    files,
                }));
            }
        }
}

fn notice_node(order: u64) -> u64 {
    897_600_000_000 + order.saturating_mul(16).min(u64::MAX - 897_600_000_016)
}

fn item_counts(done: u64, total: u64) -> String {
    tr("已处理 {done}/{total} 项")
        .replace("{done}", &done.to_string()).replace("{total}", &total.to_string())
}

enum OperationCard {
    File(Notice),
    Transfer(crate::operation_history::TransferNotification),
}

impl OperationCard {
    fn presentation(&self) -> (u64, bool) {
        match self {
            Self::File(notice) => (notice.order, notice.active),
            Self::Transfer(notice) => (notice.order, notice.active),
        }
    }
}

impl Browser {
    pub(crate) fn render_operation_notifications(&self, frame: &semantic::Frame, window: &Window,
        cx: &mut Context<Self>) -> Div {
        let prefs = &self.preferences.read(cx).prefs.operations;
        let (progress, notify, enabled) = (prefs.show_progress, prefs.notify, prefs.show_notification_cards);
        let hub = self.operations.read(cx);
        // A decision is part of the active operation even with passive notices
        // disabled. Never replace it with a second "failed" toast.
        if !self.operation_decision_open(cx)
            && !(self.show_history && self.file_history_visible(cx))
            && let Some((decision, running)) = hub.pending_elevation.as_ref().map(|p| (p, false))
                .or_else(|| hub.elevation_running.as_ref().map(|(_, p)| (p, true)))
            && decision.op.batch().is_some()
        {
            return self.permission_card(&decision.clone(), running, window, frame, cx);
        }
        let local = hub.delete_feedback.cards.iter().filter(|notice| {
            if notice.active { progress } else { notice.error || notify }
        }).chain(hub.delete_feedback.temporary.iter())
            .chain(hub.delete_feedback.eject.iter().filter(|notice| {
                if notice.active { progress } else { notice.error || notify }
            }))
            .max_by_key(|notice| notice.order).cloned().map(OperationCard::File);
        let latest = local.into_iter().chain(self.history_panel.read(cx).transfer_notifications(progress, notify)
            .map(OperationCard::Transfer)).max_by_key(|card| card.presentation().0);
        let Some(card) = latest else { return div(); };

        let (order, running) = card.presentation();
        let now = Instant::now();
        let theme = self.theme.read(cx).clone();
        let mut slot = self.operation_notice.get();
        let presentation = slot.update(order, running, enabled, now, notification_card::exit_duration(&theme));
        self.operation_notice.set(slot);
        let Some(presentation) = presentation else { return div(); };
        if let Some(at) = presentation.wake {
            cx.spawn(async move |browser, cx| {
                Timer::after(at.saturating_duration_since(Instant::now())).await;
                let _ = browser.update(cx, |browser, cx| {
                    if browser.operation_notice.get().wake_at == Some(at) { cx.notify(); }
                });
            }).detach();
        }
        if (self.show_history && self.file_history_visible(cx)) || self.operation_decision_open(cx) {
            return div();
        }

        let width = notification_card::operation_width(f32::from(window.viewport_size().width), &theme);
        let body = match card {
            OperationCard::File(notice) => self.render_file_notice(notice, width, frame, cx),
            OperationCard::Transfer(notice) => self.render_transfer_progress_notice(notice, width, frame, cx),
        };
        let card = notification_card::animate(body, order, presentation.leaving, &theme);
        div().child(Self::anchor_operation_panel(window, &theme, card, 90))
    }

    fn render_transfer_progress_notice(&self, notice: crate::operation_history::TransferNotification,
        width: f32, frame: &semantic::Frame, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme.read(cx).clone();
        let accent = notification_card::status_ink(&t, notice.error, notice.complete);
        let node = notice_node(notice.order);
        let dismiss_key = notice.key.clone();
        let close = self.management_action(node + 2, fm_settings::localization::tr("关闭"), ui_catalog::Glyph::Close,
            true, move |host, cx| {
                host.history_panel.update(cx, |panel, cx| panel.dismiss_transfer_notification(&dismiss_key, cx));
                cx.notify();
            }, cx);
        let description = crate::operation_history::notification_description(notice.title,
            notice.subject.as_deref(), &notice.detail, if notice.error { accent } else { t.muted }, &t);
        let accessible = [Some(notice.title), notice.subject.as_deref(), Some(notice.detail.as_str())]
            .into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let title = semantic::element(description, node + 1, 1, Role::Label, accessible, None, None, frame);
        let glyph = if notice.error { ui_catalog::Glyph::Info } else if notice.complete { ui_catalog::Glyph::Check } else { notice.icon };
        let badge = notification_card::status_badge(&t, glyph, accent, 32., notice.active.then_some(notice.order));
        notification_card::floating(&t, ("operation-transfer-notice", notice.order), width)
            .child(notification_card::heading(badge, title, close))
            .when(notice.active, |body| body.child(crate::notification_card::progress_meter(notice.order,
                notice.progress, &t, accent)))
            .when(notice.in_history && self.file_history_visible(cx), |body| body.child(div().w_full().flex().justify_end()
                .child(operation_dialog::button(self, Action { key: "transfer-notice-history", node: node + 3 },
                    fm_settings::localization::tr("history.card.view_activity"), Tone::Neutral, true,
                    move |host, cx| host.open_transfer_record(Some(&notice.key), cx), frame, cx))))
    }

    fn render_file_notice(&self, n: Notice, width: f32, frame: &semantic::Frame, cx: &mut Context<Self>) -> Stateful<Div> {
        use fm_settings::localization::tr;
        let hub = self.operations.read(cx);
        let live = hub.file_progress.as_ref().filter(|progress| n.active && progress.operation == n.id
            && !progress.status.terminal());
        let legacy = hub.progress.as_ref().filter(|progress| n.active && progress.operation == n.id);
        let copying = matches!(n.kind, Some(FileOperationKind::Copy | FileOperationKind::Move));
        let finishing = copying && live.is_some_and(|p| p.phase == "copy-pause-window-ended"
            || p.current_bytes.is_some_and(|bytes| bytes.total.is_some_and(|total| bytes.completed >= total)));
        let title = match live.map(|p| p.status) {
            Some(FileProgressStatus::Paused) => tr("已暂停").into(),
            Some(FileProgressStatus::CancelRequested) => tr("history.card.cancelling").into(),
            _ if live.is_some_and(|p| p.phase == "cross-verify") => tr("cross_move.verifying").into(),
            _ if finishing => tr("正在校验并保存…").into(),
            _ if n.kind == Some(FileOperationKind::Move) && live.is_some_and(|p|p.current_index.is_some()) => tr("正在移动").into(),
            _ => live.and_then(crate::operation_feedback_model::recycle_stage).map(String::from).unwrap_or(n.title),
        };
        let counts = if let Some(OperationProgressDetail::Steps { completed, total, .. }) =
            legacy.and_then(|progress| progress.detail.as_ref()) {
            Some(((*completed).min(*total), *total))
        } else {
            n.total.map(|total| (live.map_or(0, |progress| active_items(progress, total)), total))
        };
        let ratio = live.and_then(|p| p.percentage).map(|p| f32::from(p.value) / 100.)
            .or_else(|| {
                let (done, total) = counts.filter(|(_, total)| *total > 0)?;
                let fractional_item = if copying && done < total {
                    live.and_then(|p| p.current_bytes).and_then(|bytes| {
                        bytes.total.filter(|total| *total > 0).map(|total| bytes.completed.min(total) as f32 / total as f32)
                    }).unwrap_or(0.)
                } else { 0. };
                (copying || legacy.is_some() || live.is_some_and(|p| p.counters_reliable))
                    .then_some((done as f32 + fractional_item) / total as f32)
            })
            .map(|ratio| ratio.min(0.99));
        let path = live.and_then(|progress| progress.source.as_ref()).map(target).or(n.path);
        let recorded = !n.active && self.file_history_visible(cx) && hub.history.as_ref().is_some_and(|history|
            history.recent.iter().any(|entry| entry.report.operation == n.id && entry.direction.is_none()));
        let view_history = recorded || (n.active && hub.delete_feedback.running_id() == Some(n.id)
            && self.file_history_visible(cx));
        let detail = match counts {
            Some((done, total)) if copying && !finishing => ratio.map_or_else(|| item_counts(done, total),
                |ratio| format!("{:.0}% · {}", (ratio * 100.).floor(), item_counts(done, total))),
            Some((done, total)) if total > 0 => item_counts(done, total),
            _ => legacy.map_or_else(String::new, |progress| progress.phase.clone()),
        };
        let theme = self.theme.read(cx).clone();
        let order = n.order;
        let node = notice_node(order);
        let accent = notification_card::status_ink(&theme, n.error, n.complete);
        let close = self.management_action(node + 2, tr("关闭"), ui_catalog::Glyph::Close,
            true, move |host, cx| {
                host.operations.update(cx, |hub, cx| {
                    hub.delete_feedback.dismiss(order);
                    cx.notify();
                });
            }, cx);
        let detail = if n.active { detail.as_str() } else { "" };
        let mut description = crate::operation_history::notification_description(&title, None, detail, theme.muted, &theme);
        if let Some(path) = path {
            let path_text = crate::operation_dialog::line("operation-notice-path", path.clone(), &theme,
                crate::ui_elided_label::Elide::Directory).text_color(rgb(theme.muted)).overflow_hidden();
            description = description.child(semantic::element(path_text, node + 5, 1, Role::Label, path, None, None, frame));
        }
        if let Some((name, count)) = n.recycled_batch {
            let suffix = tr("等 {count} 项")
                .replace("{count}", &count.to_string());
            let accessible = format!("{name} {suffix}");
            let summary = div().w_full().min_w_0().flex().items_center().gap(px(4.))
                .text_size(px(theme.details_font_size)).text_color(rgb(theme.muted))
                .child(div().min_w_0().truncate().child(name))
                .child(div().flex_shrink_0().whitespace_nowrap().child(suffix));
            description = description.child(semantic::element(summary, node + 6, 1, Role::Label,
                accessible, None, None, frame));
        }
        let accessible = if detail.is_empty() { title } else { format!("{title} · {detail}") };
        let heading = semantic::element(description, node + 1, 1, Role::Label, accessible, None, None, frame);
        let glyph = if n.error { ui_catalog::Glyph::Info } else if n.complete { ui_catalog::Glyph::Check } else {
            n.kind.map_or(if n.active { ui_catalog::Glyph::Up } else { ui_catalog::Glyph::Check },
                crate::operation_history::operation_glyph)
        };
        let badge = notification_card::status_badge(&theme, glyph, accent, 32., n.active.then_some(order));
        let mut body = notification_card::floating(&theme, ("operation-file-notice", order), width)
            .child(notification_card::heading(badge, heading, close))
            .when(n.active, |body| body.child(crate::notification_card::progress_meter(order, ratio, &theme, accent)));
        if !n.details.is_empty() {
            let detail = div().whitespace_normal().text_size(px(theme.details_font_size))
                .text_color(rgb(theme.muted)).child(n.details.clone());
            body = body.child(div().id("delete-feedback-text").w_full().min_w_0()
                .max_h(px(82.)).overflow_y_scroll().child(
                    semantic::element(detail, node + 4, 1, Role::Label, n.details, None, None, frame)));
        }
        let mut actions = div().min_w_0().flex().items_center().justify_end().gap(px(theme.gap));
        let show_explorer = n.explorer.is_some();
        if let Some(file) = n.explorer {
            actions = actions.child(operation_dialog::button(self, Action { key: "file-notice-locate", node: node + 7 },
                tr("operation.recycle.open_explorer"), Tone::Neutral, true, move |host, cx| {
                    let request = SystemRequest {
                        schema: SYSTEM_COMMAND_SCHEMA, id: next(), origin: CommandOrigin::Menu,
                        session: host.tabs[host.active].session.id, command: SystemCommand::Explorer,
                        files: vec![file.clone()],
                    };
                    let owner = host.native_handle;
                    host.operations.update(cx, |hub, cx| hub.system(request, owner, cx));
                }, frame, cx));
        }
        let can_retry = n.retry.is_some();
        if can_retry {
            let allowed = n.retry.as_ref().is_some_and(|request| self.operations.read(cx).allows_recycle_retry(request, cx));
            actions = actions.child(operation_dialog::button(self, Action { key: "file-notice-retry", node: node + 8 },
                tr("重试"), Tone::Neutral, allowed, move |host, cx| {
                host.operations.update(cx,|h,cx|{
                    if let Some(mut request) = h.delete_feedback.take_retry(order)
                        && h.allows_recycle_retry(&request, cx)
                    {
                        request.captured.id = next();
                        h.request(request, cx);
                    }
                });
            }, frame, cx));
        }
        if view_history {
            let operation = recorded.then_some(n.id);
            actions = actions.child(operation_dialog::button(self, Action { key: "file-notice-history", node: node + 9 },
                tr("history.card.view_activity"), Tone::Neutral, true,
                move |host, cx| host.request_operation_details(operation, cx), frame, cx));
        }
        if let Some(summary) = n.completed_items {
            let text = div().w_full().min_w_0().whitespace_normal()
                .text_size(px(theme.details_font_size))
                .line_height(px((theme.details_font_size * 1.25).ceil()))
                .text_color(rgb(theme.muted))
                .child(summary.clone());
            let text = semantic::element(text, node + 3, 1, Role::Label, summary, None, None, frame);
            // Give the localized count a definite line width even when the
            // history or retry controls wrap to a second row.
            body = body.child(text);
        }
        if can_retry || view_history || show_explorer {
            body = body.child(actions.w_full().flex_wrap());
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eject_progress_and_retry_replace_only_the_eject_card() {
        let mut state = State::default();
        state.preflight(959);
        let report = |state: &mut State, key, success| {
            state.eject_status(tr("drive.eject").into(), tr(key).into(), success);
            let card = state.eject.as_ref().unwrap();
            assert_eq!(card.details, tr(key));
            assert_eq!(card.active, success.is_none());
            assert_eq!(card.complete, success == Some(true));
            assert_eq!(card.error, success == Some(false));
            assert_eq!(state.temporary.as_ref().unwrap().id, 959);
            card.order
        };
        report(&mut state, "drive.eject.working", None);
        let failed = report(&mut state, "drive.eject.unsupported", Some(false));
        let retry = report(&mut state, "drive.eject.working", None);
        let success = report(&mut state, "drive.eject.done", Some(true));
        assert!(success > retry && retry > failed);
        state.dismiss(failed);
        assert_eq!(state.eject.as_ref().unwrap().order, success);
        state.eject.as_mut().unwrap().expires = Some(Instant::now());
        assert!(state.expire());
        assert!(state.eject.is_none() && state.temporary.is_some());
    }

    #[test]
    fn cross_move_rejection_is_localized_for_a_whole_selection() {
        use fm_settings::localization::{Language, lookup};
        let keys = [
            "cross_move.checking", "cross_move.verifying", "cross_move.volume",
            "cross_move.special", "cross_move.hard_links", "cross_move.permissions",
            "cross_move.metadata_changed", "cross_move.budget", "cross_move.capacity",
            "cross_move.stage", "cross_move.verify", "cross_move.retained",
            "cross_move.history", "cross_move.legacy",
        ];
        for language in Language::ALL {
            for key in keys {
                let message = lookup(language, key).unwrap();
                assert!(!message.trim().is_empty() && !message.contains("cross_move."));
            }
        }
        let mut card = Notice::new(100, String::new(), String::new(), false);
        card.total = Some(3);
        let mut report = FileReport {
            operation: 100, command: FileCommand::Transfer(OperationKind::Move),
            items: vec![fm_contracts::ItemReceipt {
                item: 0, source: None, destination: None, source_removed: false, undoable: false,
                state: ItemState::Failed("cross_move.hard_links".into()),
            }],
            undo_depth: 0, changed: vec![],
        };
        finish_operation(&mut card, &report);
        assert!(card.error && !card.complete && card.title.contains(tr("失败")));
        assert_eq!(card.details, tr("cross_move.hard_links"));
        report.items[0].state = ItemState::Failed(
            "Cross-volume MOVE disabled: complete-tree attributes, compression, sparse extents, hard links and ACL fidelity are not implemented and verified; entire batch refused before admission".into()
        );
        finish_operation(&mut card, &report);
        assert_eq!(card.details, tr("cross_move.legacy"));
        report.items[0].state = ItemState::Cancelled;
        finish_operation(&mut card, &report);
        assert!(card.title.contains(tr("已取消")) && !card.complete && !card.error);
    }

    #[test]
    fn capacity_check_yields_one_visible_outcome_without_editing_the_receipt() {
        use fm_contracts::ItemReceipt;
        use fm_operations::coordinator::history::HistoryEntry;
        use fm_platform_windows::direct_recycle::OVER_CAPACITY;
        let file = LocatedFile {
            id: fm_contracts::FileId { volume: 2, object: 6 },
            path: PathBuf::from("C:/temporary/example"),
        };
        let receipt = ItemReceipt {
            item: 0, source: Some(file), destination: None,
            state: ItemState::Failed(OVER_CAPACITY.into()), source_removed: false, undoable: false,
        };
        let mut original = vec![HistoryEntry {
            direction: None, relocations: vec![], recorded_at_ms: None,
            report: FileReport {
                operation: 100, command: FileCommand::Recycle, items: vec![receipt.clone()],
                undo_depth: 0, changed: vec![],
            },
        }];
        let mut state = State::default();
        state.start(100, &FileCommand::Recycle, Some(1), None);
        state.finish_unknown(100, "intermediate".into());
        assert!(state.offered_delete(&original[0].report, 101, &original));
        assert!(state.cards.is_empty());
        let mut shown = original.clone();
        state.present_choices(&mut shown);
        assert!(shown.is_empty());
        state.cancel_choice(999);
        shown = original.clone();
        state.present_choices(&mut shown);
        assert!(shown.is_empty());
        state.cancel_choice(101);
        shown = original.clone();
        state.present_choices(&mut shown);
        assert!(matches!(shown[0].report.items[0].state, ItemState::Cancelled));
        assert!(matches!(original[0].report.items[0].state, ItemState::Failed(_)));

        original[0].report.items.push(ItemReceipt {
            item: 1, state: ItemState::Complete, source_removed: true, undoable: true, ..receipt.clone()
        });
        assert!(state.offered_delete(&original[0].report, 102, &original));
        shown = original.clone();
        state.present_choices(&mut shown);
        assert!(matches!(shown[0].report.items[0].state, ItemState::Skipped));
        assert!(shown[0].report.items[1].undoable);
        original[0].report.items.push(ItemReceipt {
            item: 2, state: ItemState::Failed("access denied".into()), ..receipt
        });
        assert!(!state.offered_delete(&original[0].report, 103, &original));
        shown = original.clone();
        state.present_choices(&mut shown);
        assert!(matches!(&shown[0].report.items[2].state, ItemState::Failed(e) if e == "access denied"));
    }

    #[test]
    fn a_new_operation_does_not_replace_finished_cards() {
        let mut state = State::default();
        let command = FileCommand::DeletePermanent;
        state.start(11, &command, Some(1), None);
        state.finish_unknown(11, "Outcome unconfirmed".into());
        let first = state.cards[0].order;
        state.preflight(12);
        state.start(12, &command, Some(1), None);
        assert_eq!(state.cards.iter().map(|card| card.id).collect::<Vec<_>>(), [11, 12]);
        assert!(!state.expire());
        state.dismiss(first);
        assert_eq!(state.cards[0].id, 12);
    }

    #[test]
    fn dismissal_does_not_clear_running_operation_or_reopen_at_completion() {
        let mut state = State::default();
        let command = FileCommand::DeletePermanent;
        state.start(11, &command, Some(1), None);
        state.dismiss(state.cards[0].order);
        assert_eq!(state.running_id(), Some(11));
        state.finish_unknown(11, "Outcome unconfirmed".into());
        assert!(state.cards.is_empty());
        assert!(state.running_id().is_none());
    }

    #[test]
    fn completed_batch_keeps_a_file_name_and_total_for_the_notice() {
        let sources: Vec<_> = ["Notes.txt", "Photo.jpg", "Draft.docx", "Archive.zip"]
            .iter().enumerate().map(|(index, name)| LocatedFile {
                id: fm_contracts::FileId { volume: 1, object: index as u64 + 1 },
                path: PathBuf::from(r"C:\Fixture").join(name),
            }).collect();
        let mut state = State::default();
        let request = FileRequest {
            schema: fm_contracts::OPERATION_SCHEMA,
            captured: fm_contracts::OperationIntent {
                id: 21,
                origin: CommandOrigin::List,
                kind: fm_contracts::OperationKind::Move,
                sources: sources.clone(),
                target: sources[0].clone(),
            },
            command: FileCommand::Recycle,
        };
        state.started(&request);
        state.finish(&FileReport {
            operation: 21,
            command: FileCommand::Recycle,
            items: sources.into_iter().enumerate().map(|(item, source)| fm_contracts::ItemReceipt {
                item, source: Some(source), destination: None, state: ItemState::Complete,
                source_removed: true, undoable: false,
            }).collect(),
            undo_depth: 0,
            changed: Vec::new(),
        }, Some(&request), true);
        let notice = &state.cards[0];
        assert!(!notice.active);
        assert!(notice.expires.is_some());
        assert_eq!(notice.recycled_batch, Some(("Notes.txt".into(), 4)));
        assert!(notice.details.is_empty());
    }

    #[test]
    fn recycle_access_usb_retained_card_is_localized_and_has_no_automatic_retry() {
        use fm_settings::localization::{self, Language};
        let source = LocatedFile {
            id: fm_contracts::FileId { volume: 12, object: 56 },
            path: PathBuf::from(r"H:\Recordings"),
        };
        let request = FileRequest {
            schema: fm_contracts::OPERATION_SCHEMA, command: FileCommand::Recycle,
            captured: fm_contracts::OperationIntent {
                id: 23, origin: CommandOrigin::Keyboard, kind: fm_contracts::OperationKind::Copy,
                target: LocatedFile { id: fm_contracts::FileId { volume: source.id.volume, object: 0 }, path: PathBuf::from(r"H:\") },
                sources: vec![source.clone()],
            },
        };
        let report = FileReport {
            operation: 23, command: FileCommand::Recycle,
            items: vec![fm_contracts::ItemReceipt {
                item: 0, source: Some(source.clone()), destination: None, source_removed: false,
                state: ItemState::Failed(fm_platform_windows::mutations::RECYCLE_FAILED.into()),
                undoable: false,
            }],
            undo_depth: 0, changed: Vec::new(),
        };
        assert!(crate::operation_feedback_model::permanent_delete_alternative(&request, &report).is_none());
        // In isolated locale runs the test process has its own localization state.
        let initial = localization::current();
        if let Ok(tag) = std::env::var("FM_TEST_RECYCLE_LANGUAGE") {
            localization::set_current(Language::ALL.into_iter().find(|l| l.tag() == tag).unwrap());
        }
        let mut state = State::default();
        state.started(&request);
        state.finish(&report, Some(&request), true);
        let notice = &state.cards[0];
        assert_eq!(notice.explorer.as_ref(), Some(&source));
        assert!(notice.retry.is_none() && notice.error && !notice.active);
        assert_eq!(notice.details, tr("operation.recycle.native_refusal"));
        assert_eq!(notice.title, tr("未移到回收站"));
        assert_eq!(notice.path.as_deref(), Some(r"H:\Recordings"));
        println!("{} {} {}", localization::current().tag(), notice.title, notice.details);
        localization::set_current(initial);
    }

    #[test]
    fn confirmed_delete_retires_only_the_recycle_warnings_it_resolves() {
        fn request(id: u64, command: FileCommand, sources: Vec<LocatedFile>) -> FileRequest {
            FileRequest {
                schema: fm_contracts::OPERATION_SCHEMA,
                captured: fm_contracts::OperationIntent {
                    id, origin: CommandOrigin::Keyboard, kind: OperationKind::Copy,
                    target: sources[0].clone(), sources,
                },
                command,
            }
        }
        fn result(request: &FileRequest, confirmed: bool) -> FileReport {
            FileReport {
                operation: request.captured.id, command: request.command.clone(),
                items: request.captured.sources.iter().enumerate().map(|(item, source)| fm_contracts::ItemReceipt {
                    item, source: Some(source.clone()), destination: None,
                    state: if confirmed { ItemState::Complete } else {
                        ItemState::Failed(fm_platform_windows::mutations::RECYCLE_UNAVAILABLE.into())
                    },
                    source_removed: confirmed, undoable: false,
                }).collect(),
                undo_depth: 0, changed: Vec::new(),
            }
        }

        let a = LocatedFile { id: fm_contracts::FileId { volume: 2, object: 1 }, path: PathBuf::from("H:/a.bin") };
        let b = LocatedFile { id: fm_contracts::FileId { volume: 2, object: 2 }, path: PathBuf::from("H:/b.bin") };
        let recycle = request(1, FileCommand::Recycle, vec![a.clone(), b.clone()]);
        let mut state = State::default();
        state.started(&recycle);
        state.finish(&result(&recycle, false), Some(&recycle), true);
        assert_eq!(state.cards[0].retained.as_ref().unwrap().files, [a.clone(), b.clone()]);

        let replacement = LocatedFile { id: fm_contracts::FileId { volume: 2, object: 3 }, ..a.clone() };
        let delete = request(2, FileCommand::DeletePermanent, vec![replacement]);
        state.started(&delete);
        state.finish(&result(&delete, true), Some(&delete), false);
        assert_eq!(state.cards[0].retained.as_ref().unwrap().files.len(), 2);

        let delete = request(3, FileCommand::DeletePermanent, vec![a]);
        state.started(&delete);
        state.finish(&result(&delete, true), Some(&delete), false);
        assert_eq!(state.cards[0].retained.as_ref().unwrap().files, [b.clone()]);
        assert_eq!(state.cards[0].explorer.as_ref(), Some(&b));

        let delete = request(4, FileCommand::DeletePermanent, vec![b]);
        state.started(&delete);
        state.finish(&result(&delete, true), Some(&delete), true);
        assert_eq!(state.cards.len(), 1);
        assert_eq!(state.cards[0].id, 4);
        assert!(!state.cards[0].active);
        assert!(!state.cards[0].error);
    }

}

#[cfg(test)]
#[path = "removable_recycle_tests.rs"]
mod removable_recycle_tests;

#[cfg(test)]
#[path = "recycle_card_tests.rs"]
mod recycle_card_tests;
