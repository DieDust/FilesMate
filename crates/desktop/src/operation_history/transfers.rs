use super::{HistoryAction, HistoryPanel, compact_row::{card_description, card_header, card_surface, local_today, time_group}};
use crate::{transfer_ui::l10n, ui_catalog::Glyph};
use fm_contracts::ThemeSnapshot;
use fm_transfer::{ProtocolKind, TransferDirection, TransferStatus, TransferTaskSnapshot, format_bytes, format_speed};
use gpui::{prelude::*, *};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub(super) struct Notice {
    id: String,
    at: u64,
    order: u64,
    message: String,
    activity: Option<RemoteActivity>,
}

struct RemoteActivity {
    title: &'static str,
    subject: String,
    icon: Glyph,
    status: TransferStatus,
    dismissed: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Record<'a> {
    Task(&'a TransferTaskSnapshot),
    Notice(&'a Notice),
}

impl Record<'_> {
    fn id(&self) -> &str {
        match self { Self::Task(task) => &task.id, Self::Notice(notice) => &notice.id }
    }

    pub(super) fn at(&self) -> u64 {
        match self {
            Self::Task(task) => task.finished_ms.unwrap_or(task.started_ms),
            Self::Notice(notice) => notice.at,
        }
    }

    fn title(&self) -> &'static str {
        match self {
            Self::Task(task) if task.direction == TransferDirection::Receive =>
                l10n("接收文件", "接收檔案", "Receive files", "ファイルを受信"),
            Self::Task(task) if task.protocol == ProtocolKind::WebDrop =>
                l10n("手机端下载", "手機端下載", "Phone download", "スマートフォンでダウンロード"),
            Self::Task(_) => l10n("发送文件", "傳送檔案", "Send files", "ファイルを送信"),
            Self::Notice(notice) => notice.activity.as_ref().map_or(
                l10n("跨设备传输", "跨裝置傳輸", "Device transfer", "デバイス間転送"), |activity| activity.title),
        }
    }

    fn icon(&self) -> Glyph {
        match self {
            Self::Task(task) if task.direction == TransferDirection::Receive => Glyph::Download,
            Self::Task(_) => Glyph::Upload,
            Self::Notice(notice) => notice.activity.as_ref().map_or(Glyph::Share, |activity| activity.icon),
        }
    }

    fn detail(&self) -> String {
        let task = match self {
            Self::Task(task) => task,
            Self::Notice(notice) => return notice.message.clone(),
        };
        let count = format!("{}/{}", task.completed_files, task.total_files);
        let status = match task.status {
            TransferStatus::Running => {
                if task.total_bytes > 0 && task.transferred_bytes >= task.total_bytes {
                    let verifying = l10n("正在确认传输结果…", "正在確認傳輸結果…", "Confirming transfer…", "転送結果を確認中…");
                    format!("{verifying} · {count}")
                } else if let Some(ratio) = self.progress() {
                    let percent = (ratio * 100.).floor();
                    let activity = if task.speed_bps > 0 { format_speed(task.speed_bps) } else { format_bytes(task.transferred_bytes) };
                    format!("{activity} · {percent}% · {count}")
                } else {
                    let active = l10n("正在传输", "正在傳輸", "Transferring", "転送中");
                    if task.transferred_bytes > 0 { format!("{active} · {}", format_bytes(task.transferred_bytes)) }
                    else { format!("{active} · {count}") }
                }
            }
            TransferStatus::PendingApproval =>
                l10n("等待确认", "等候確認", "Waiting for approval", "承認を待機中").into(),
            TransferStatus::Paused => fm_settings::localization::tr("已暂停").into(),
            TransferStatus::Cancelled => l10n("已取消", "已取消", "Cancelled", "キャンセル済み").into(),
            TransferStatus::Failed => task.error.clone().unwrap_or_else(|| l10n("传输失败", "傳輸失敗", "Transfer failed", "転送に失敗").into()),
            TransferStatus::Completed => {
                let done = if task.direction == TransferDirection::Receive {
                    l10n("已接收", "已接收", "Received", "受信済み")
                } else { l10n("已完成", "已完成", "Completed", "完了") };
                format!("{done} · {} · {}", task.completed_files, format_bytes(task.transferred_bytes))
            }
        };
        let peer = if task.protocol == ProtocolKind::WebDrop {
            l10n("扫码网页", "掃碼網頁", "QR web page", "QR ウェブページ")
        } else { &task.peer_alias };
        format!("{peer} · {status}")
    }

    fn progress(&self) -> Option<f32> {
        match self {
            Self::Task(task) if task.is_active()
                && ((task.total_bytes > 0 && task.transferred_bytes > 0)
                    || (task.total_files > 0 && task.completed_files > 0)) =>
                Some(task.progress_ratio().min(0.99)),
            _ => None,
        }
    }

    fn status(&self) -> Option<TransferStatus> {
        match self {
            Self::Task(task) => Some(task.status),
            Self::Notice(notice) => notice.activity.as_ref().map(|activity| activity.status),
        }
    }

    fn active(&self) -> bool {
        matches!(self.status(), Some(TransferStatus::Running | TransferStatus::PendingApproval | TransferStatus::Paused))
    }

    fn subject(&self) -> Option<&str> {
        match self {
            Self::Task(task) => Some(if task.current_file.is_empty() { task.target_label.as_str() } else { task.current_file.as_str() }),
            Self::Notice(notice) => notice.activity.as_ref().map(|activity| activity.subject.as_str()),
        }.filter(|text| !text.is_empty())
    }

    fn error(&self) -> bool {
        self.status() == Some(TransferStatus::Failed)
    }

    fn can_hide(&self) -> bool {
        !self.active()
    }
}

pub(crate) struct TransferNotification {
    pub key: String,
    pub order: u64,
    pub title: &'static str,
    pub subject: Option<String>,
    pub detail: String,
    pub icon: Glyph,
    pub error: bool,
    pub active: bool,
    pub complete: bool,
    pub progress: Option<f32>,
    pub in_history: bool,
}

struct PostedTask {
    order: u64,
    task: TransferTaskSnapshot,
}

#[derive(Default)]
pub(super) struct Records {
    tasks: Vec<TransferTaskSnapshot>,
    notices: VecDeque<Notice>,
    hidden: BTreeSet<String>,
    pending: usize,
    initialized: bool,
    posted: BTreeMap<String, PostedTask>,
    temporary: Option<String>,
    pub(super) expanded: Option<String>,
}

impl Records {
    pub(super) fn records(&self) -> impl Iterator<Item = Record<'_>> {
        self.tasks.iter().map(Record::Task)
            .chain(self.notices.iter().map(Record::Notice))
            .filter(|record| !self.hidden.contains(record.id()))
    }

    pub(super) fn count(&self) -> usize {
        self.records().count() + self.pending
    }

    pub(super) fn clear_finished(&mut self) {
        self.tasks.retain(TransferTaskSnapshot::is_active);
        self.posted.retain(|_, posted| posted.task.is_active());
        self.notices.retain(|notice| Record::Notice(notice).active());
        self.hidden.clear();
        self.expanded = None;
        self.temporary = None;
    }

    fn sync_tasks(&mut self, tasks: &[TransferTaskSnapshot], pending: usize, primary: bool) -> bool {
        let changed = self.tasks != tasks || self.pending != pending;
        if changed && primary {
            for task in tasks.iter().rev() {
                if let Some(posted) = self.posted.get_mut(&task.id) {
                    if posted.task != *task {
                        posted.task = task.clone();
                    }
                } else if (self.initialized || task.is_active())
                    && !self.tasks.iter().any(|previous| previous.id == task.id)
                {
                    self.posted.insert(task.id.clone(), PostedTask {
                        order: crate::next(),
                        task: task.clone(),
                    });
                }
            }
            // The service retains only a bounded number of finished tasks.
            // Keep their posted cards, but discard activity from a stopped service.
            self.posted.retain(|id, posted| !posted.task.is_active()
                || tasks.iter().any(|task| &task.id == id));
        }
        self.initialized = true;
        if changed {
            self.tasks = tasks.to_vec();
            self.pending = pending;
            self.hidden.retain(|id| tasks.iter().any(|task| task.id == *id));
        }
        changed
    }

    fn notification(record: Record<'_>, order: u64, in_history: bool) -> TransferNotification {
        TransferNotification {
            key: record.id().to_owned(),
            order,
            title: record.title(),
            subject: record.subject().map(str::to_owned),
            detail: record.detail(),
            icon: record.icon(),
            error: record.error(),
            active: record.active(),
            complete: record.status() == Some(TransferStatus::Completed),
            progress: record.progress(),
            in_history,
        }
    }
}

impl HistoryPanel {
    pub(crate) fn sync_transfer_tasks(&mut self, tasks: &[TransferTaskSnapshot], pending: usize,
        primary: bool, cx: &mut Context<Self>) {
        if self.transfers.sync_tasks(tasks, pending, primary) {
            cx.notify();
        }
    }

    pub(crate) fn push_transfer_notice(&mut self, message: String, notify: bool, cx: &mut Context<Self>) {
        if message.is_empty() || self.transfers.notices.front().is_some_and(|notice|
            notice.activity.is_none() && notice.message == message) {
            return;
        }
        let order = crate::next();
        let id = format!("transfer-notice-{order}");
        self.transfers.notices.push_front(Notice {
            id: id.clone(), order, at: super::recorded_now(), message, activity: None,
        });
        let mut ordinary_records = 0;
        self.transfers.notices.retain(|notice| {
            if notice.activity.is_some() { return true; }
            ordinary_records += 1;
            ordinary_records <= 24
        });
        if notify {
            self.transfers.temporary = Some(id.clone());
            cx.spawn(async move |panel, cx| {
                Timer::after(std::time::Duration::from_secs(7)).await;
                let _ = panel.update(cx, |panel, cx| panel.dismiss_transfer_notification(&id, cx));
            }).detach();
        }
        cx.notify();
    }

    pub(crate) fn begin_remote_activity(&mut self, title: &'static str, subject: String, icon: Glyph,
        cx: &mut Context<Self>) -> String {
        let order = crate::next();
        let id = format!("remote-operation-{order}");
        let message = l10n("正在等待服务器确认…", "正在等候伺服器確認…",
            "Waiting for the server…", "サーバーの確認を待機中…");
        self.transfers.notices.push_front(Notice {
            id: id.clone(), order, at: super::recorded_now(), message: message.into(),
            activity: Some(RemoteActivity { title, subject, icon, status: TransferStatus::Running, dismissed: false }),
        });
        cx.notify();
        id
    }

    pub(crate) fn finish_remote_activity(&mut self, key: &str, result: Result<(), String>, cx: &mut Context<Self>) {
        if let Some(notice) = self.transfers.notices.iter_mut().find(|notice| notice.id == key)
            && let Some(activity) = &mut notice.activity
        {
            notice.at = super::recorded_now();
            activity.status = if result.is_ok() { TransferStatus::Completed } else { TransferStatus::Failed };
            notice.message = result.err().unwrap_or_else(|| fm_settings::localization::tr("已完成").into());
            cx.notify();
        }
    }

    pub(crate) fn transfer_notifications(&self, progress: bool, notify: bool)
        -> impl Iterator<Item = TransferNotification> + '_ {
        let transfers = &self.transfers;
        transfers.posted.values()
            .filter(move |posted| if posted.task.is_active() { progress }
                else { notify || posted.task.status == TransferStatus::Failed })
            .map(|posted| Records::notification(Record::Task(&posted.task), posted.order,
                transfers.tasks.iter().any(|task| task.id == posted.task.id)))
            .chain(transfers.notices.iter().filter(move |notice| match &notice.activity {
                Some(activity) => !activity.dismissed && match activity.status {
                    TransferStatus::Running => progress,
                    TransferStatus::Failed => true,
                    _ => notify,
                },
                None => notify && transfers.temporary.as_ref() == Some(&notice.id),
            }).map(|notice| Records::notification(Record::Notice(notice), notice.order, true)))
    }

    pub(crate) fn dismiss_transfer_notification(&mut self, key: &str, cx: &mut Context<Self>) {
        let mut changed = self.transfers.posted.remove(key).is_some();
        if let Some(activity) = self.transfers.notices.iter_mut().find(|notice| notice.id == key)
            .and_then(|notice| notice.activity.as_mut())
        {
            activity.dismissed = true;
            changed = true;
        }
        if self.transfers.temporary.as_deref() == Some(key) {
            self.transfers.temporary = None;
            changed = true;
        }
        if changed { cx.notify(); }
    }

    pub(crate) fn reveal_transfer_record(&mut self, preferred: Option<&str>, cx: &mut Context<Self>) {
        let record = if let Some(key) = preferred {
            self.transfers.records().find(|record| record.id() == key)
        } else {
            self.transfers.records().max_by_key(Record::at)
        };
        let Some((key, group)) = record.map(|record| (record.id().to_owned(), time_group(Some(record.at()), local_today()))) else { return; };
        self.open_transfer_record(key, cx);
        self.groups[group] = true;
        self.scroll.set_offset(Point::default());
        cx.notify();
    }

    fn open_transfer_record(&mut self, id: String, cx: &mut Context<Self>) {
        self.receipt_selection.clear();
        self.pending_hide = None;
        self.selected = None;
        self.transfers.expanded = Some(id);
        cx.notify();
    }

    pub(super) fn select_transfer_record(&mut self, id: String, cx: &mut Context<Self>) {
        if self.transfers.expanded.as_ref() == Some(&id) {
            self.transfers.expanded = None;
            cx.notify();
        } else if self.transfers.records().any(|record| record.id() == id) {
            self.open_transfer_record(id, cx);
        }
    }

    pub(super) fn hide_transfer_record(&mut self, id: &str, cx: &mut Context<Self>) {
        let allowed = self.transfers.records().any(|record| record.id() == id && record.can_hide());
        if !allowed { return; }
        if self.transfers.tasks.iter().any(|task| task.id == id) {
            self.transfers.hidden.insert(id.to_owned());
        }
        self.transfers.notices.retain(|notice| notice.id != id);
        if self.transfers.expanded.as_deref() == Some(id) {
            self.transfers.expanded = None;
        }
        self.dismiss_transfer_notification(id, cx);
        cx.notify();
    }

    pub(super) fn render_transfer_record(&self, index: usize, record: Record<'_>, t: &ThemeSnapshot,
        cx: &mut Context<Self>) -> AnyElement {
        let id = record.id();
        let expanded = self.transfers.expanded.as_deref() == Some(id);
        let row_id: SharedString = format!("history-transfer-{id}").into();
        let action = HistoryAction::SelectTransfer(id.to_owned());
        let detail = record.detail();
        let caption = record.subject().map_or_else(|| format!("{} · {detail}", record.title()),
            |name| format!("{} · {name} · {detail}", record.title()));
        let caption = match record {
            Record::Task(task) if expanded && task.remote_destination.is_some() =>
                format!("{caption} · {}", task.remote_destination.as_deref().unwrap_or_default()),
            _ => caption,
        };
        let (state, color) = match record.status() {
            Some(TransferStatus::Completed) =>
                (Glyph::Check, if t.canvas < 0x808080 { 0xadd4bd } else { 0x008566 }),
            _ if record.error() => (Glyph::Info, t.danger),
            Some(_) => (Glyph::History, t.muted),
            None => (Glyph::Info, t.accent),
        };
        let description = card_description(record.title(), record.subject(), &detail, if record.error() { color } else { t.muted }, t);
        let header = card_header(self.button(row_id.clone(), "", action.clone(), true, t, cx),
            record.icon(), description, state, color, Some(record.at()), expanded, t);
        let row = card_surface(row_id, expanded, t)
            .child(div().w_full().min_w_0().flex().p(px(3.))
                .child(self.disclosure(9_760_000 + index as u64, &caption, action, expanded, header, cx)))
            .when_some(record.progress(), |card, ratio| card.child(div().mx(px(10.)).mb(px(6.)).h(px(3.)).rounded_full()
                .bg(rgba((t.border << 8) | 0x85)).child(div().h_full().w(relative(ratio)).rounded_full().bg(rgb(t.accent)))))
            .when(record.active() && record.progress().is_none(), |card| card.child(div().mx(px(10.)).mb(px(6.))
                .child(crate::notification_card::progress_meter(9_760_000 + index as u64, None, t, t.accent))))
            .when(expanded, |card| card.child(self.transfer_record_details(index, record, t, cx)));
        row.into_any_element()
    }

    fn transfer_record_details(&self, index: usize, record: Record<'_>, t: &ThemeSnapshot,
        cx: &mut Context<Self>) -> Div {
        let mut details = div().w_full().min_w_0().px(px(10.)).pb(px(8.)).flex().flex_col().gap(px(6.))
            .text_size(px(t.details_font_size)).text_color(rgb(t.muted));
        let mut actions = div().w_full().min_w_0().flex().flex_wrap().items_center().justify_end().gap(px(6.));
        match record {
            Record::Task(task) => {
                let send = task.direction == TransferDirection::Send && task.protocol != ProtocolKind::WebDrop;
                let local = task.destination_dir.as_ref().filter(|_| task.direction == TransferDirection::Receive);
                let remote = task.remote_destination.as_ref().filter(|_| send);
                let folder = local.map(|path| path.display().to_string()).or_else(|| remote.cloned());
                if let Some(path) = folder {
                    let label = l10n("接收目录", "接收目錄", "Receive folder", "受信フォルダー");
                    details = details.child(div().w_full().min_w_0().flex().items_center().gap(px(8.))
                        .child(div().flex_none().child(label))
                        .child(div().min_w_0().flex_1().text_color(rgb(t.text))
                            .child(crate::ui_elided_label::label(path, t.details_font_size,
                                crate::ui_elided_label::Elide::Middle).with_clipped_tooltip(Some(t)))));
                } else if send {
                    let target = if task.target_label.is_empty() || task.target_label == "默认接收目录" {
                        fm_settings::localization::tr("默认接收目录")
                    } else { &task.target_label };
                    let reason = if task.is_active() {
                        l10n("等待确认", "等候確認", "Awaiting confirmation", "確認待ち")
                    } else {
                        l10n("对方未提供路径", "對方未提供路徑", "Path not shared", "パスは非公開です")
                    };
                    details = details.child(div().w_full().min_w_0().whitespace_normal()
                        .child(format!("{target} · {reason}")));
                }
                if let Some(path) = remote {
                    actions = actions.child(self.row_action(9_764_000 + index as u64,
                        fm_settings::localization::tr("复制路径"),
                        HistoryAction::CopyTransferPath(path.clone()), true, t, cx));
                } else if let Some(path) = local && task.status == TransferStatus::Completed {
                    actions = actions.child(self.row_action(9_761_000 + index as u64,
                        l10n("打开接收目录", "開啟接收目錄", "Open receive folder", "受信フォルダーを開く"),
                        HistoryAction::OpenTransferFolder(path.clone()), true, t, cx));
                }
                if let Some(error) = &task.error {
                    details = details.child(div().whitespace_normal().text_color(rgb(t.danger)).child(error.clone()));
                }
                if task.cancellation_available() {
                    actions = actions.child(self.row_action(9_762_000 + index as u64,
                        l10n("取消传送", "取消傳送", "Cancel transfer", "転送をキャンセル"),
                        HistoryAction::CancelTransfer(task.id.clone()), true, t, cx));
                }
            }
            Record::Notice(notice) => details = details.child(div().whitespace_normal().child(notice.message.clone())),
        }
        if record.can_hide() {
            actions = actions.child(self.row_action(9_763_000 + index as u64,
                fm_settings::localization::tr("history.workspace.remove_record"),
                HistoryAction::HideTransfer(record.id().to_owned()), true, t, cx));
        }
        details.child(actions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    fn task(id: &str, status: TransferStatus, transferred_bytes: u64) -> TransferTaskSnapshot {
        TransferTaskSnapshot {
            id: id.into(), direction: TransferDirection::Send, protocol: ProtocolKind::FilesMateLan,
            peer_alias: "Peer".into(), target_label: String::new(), remote_destination: None, destination_dir: None,
            total_files: 1, completed_files: usize::from(status == TransferStatus::Completed),
            current_file: "sample.bin".into(), total_bytes: 100, transferred_bytes, speed_bps: 10,
            status, error: None, started_ms: 1, finished_ms: None,
            can_cancel: false, can_pause: false, can_retry: false,
        }
    }

    #[test]
    fn progress_and_completion_reuse_one_card_and_preserve_other_tasks() {
        let mut records = Records::default();
        records.sync_tasks(&[task("old", TransferStatus::Completed, 100)], 0, true);
        assert!(records.posted.is_empty());
        records.sync_tasks(&[task("a", TransferStatus::Running, 0)], 0, true);
        let order = records.posted["a"].order;
        records.sync_tasks(&[task("b", TransferStatus::Running, 0), task("a", TransferStatus::Running, 100)], 0, true);
        assert_eq!(records.posted.len(), 2);
        assert_eq!(Record::Task(&records.posted["a"].task).progress(), Some(0.99));
        records.sync_tasks(&[task("b", TransferStatus::Running, 6), task("a", TransferStatus::Completed, 100)], 0, true);
        assert_eq!(records.posted["a"].order, order);
        assert_eq!(records.posted["a"].task.status, TransferStatus::Completed);
        records.clear_finished();
        assert!(records.posted.contains_key("b"));
        assert!(!records.posted.contains_key("a"));
    }

    #[test]
    fn closing_a_running_card_leaves_the_receipt_and_does_not_reopen_on_finish() {
        let mut records = Records::default();
        records.sync_tasks(&[task("a", TransferStatus::Running, 0)], 0, true);
        records.posted.remove("a");
        records.sync_tasks(&[task("a", TransferStatus::Completed, 100)], 0, true);
        assert!(records.posted.is_empty());
        assert!(records.records().any(|record| record.id() == "a"));
    }
}
