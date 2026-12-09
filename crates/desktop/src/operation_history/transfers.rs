use super::{HistoryAction, HistoryPanel, compact_row::{card_description, card_header, card_surface, local_today, time_group}};
use crate::{transfer_ui::l10n, ui_catalog::Glyph};
use fm_contracts::ThemeSnapshot;
use fm_transfer::{ProtocolKind, TransferDirection, TransferStatus, TransferTaskSnapshot, format_bytes, format_speed};
use gpui::{prelude::*, *};
use std::collections::{BTreeSet, VecDeque};

pub(super) struct Notice {
    id: String,
    at: u64,
    message: String,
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
            Self::Notice(_) => l10n("跨设备传输", "跨裝置傳輸", "Device transfer", "デバイス間転送"),
        }
    }

    fn icon(&self) -> Glyph {
        match self {
            Self::Task(task) if task.direction == TransferDirection::Receive => Glyph::Download,
            Self::Task(_) => Glyph::Upload,
            Self::Notice(_) => Glyph::Share,
        }
    }

    fn detail(&self) -> String {
        let task = match self {
            Self::Task(task) => task,
            Self::Notice(notice) => return notice.message.clone(),
        };
        let progress = (task.progress_ratio() * 100.0).round();
        let status = match task.status {
            TransferStatus::Running => {
                if task.total_bytes == 0 { format_bytes(task.transferred_bytes) }
                else { format!("{} · {progress}% · {}/{}", format_speed(task.speed_bps), task.completed_files, task.total_files) }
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

    fn notification_title(&self) -> &'static str {
        match self {
            Self::Task(task) if task.status == TransferStatus::Failed =>
                l10n("传输失败", "傳輸失敗", "Transfer failed", "転送に失敗"),
            Self::Task(task) if task.direction == TransferDirection::Receive =>
                l10n("已接收文件", "已接收檔案", "File received", "ファイルを受信しました"),
            Self::Task(task) if task.protocol == ProtocolKind::WebDrop =>
                l10n("手机端下载完成", "手機端下載完成", "Phone download complete", "スマートフォンでダウンロード完了"),
            Self::Task(_) => l10n("文件已发送", "檔案已傳送", "Files sent", "ファイルを送信しました"),
            Self::Notice(_) => self.title(),
        }
    }

    fn subject(&self) -> Option<&str> {
        match self {
            Self::Task(task) => Some(if task.current_file.is_empty() { task.target_label.as_str() } else { task.current_file.as_str() }),
            Self::Notice(_) => None,
        }.filter(|text| !text.is_empty())
    }

    fn error(&self) -> bool {
        matches!(self, Self::Task(task) if task.status == TransferStatus::Failed)
    }

    fn can_hide(&self) -> bool {
        !matches!(self, Self::Task(task) if task.is_active())
    }
}

#[derive(Clone)]
pub(crate) struct TransferNotification {
    pub key: String,
    pub title: String,
    pub detail: String,
    pub icon: Glyph,
    pub error: bool,
}

#[derive(Default)]
pub(super) struct Records {
    tasks: Vec<TransferTaskSnapshot>,
    notices: VecDeque<Notice>,
    hidden: BTreeSet<String>,
    pending: usize,
    initialized: bool,
    notification: Option<String>,
    pub(super) expanded: Option<String>,
}

impl Records {
    pub(super) fn records(&self) -> impl Iterator<Item = Record<'_>> {
        self.tasks.iter().map(Record::Task).chain(self.notices.iter().map(Record::Notice))
            .filter(|record| !self.hidden.contains(record.id()))
    }

    pub(super) fn count(&self) -> usize {
        self.records().count() + self.pending
    }

    pub(super) fn clear_finished(&mut self) {
        self.tasks.retain(TransferTaskSnapshot::is_active);
        self.notices.clear();
        self.hidden.clear();
        self.expanded = None;
        self.notification = None;
    }
}

impl HistoryPanel {
    pub(crate) fn sync_transfer_tasks(&mut self, tasks: &[TransferTaskSnapshot], pending: usize,
        notify: bool, cx: &mut Context<Self>) {
        let transfers = &mut self.transfers;
        let completion = (notify && transfers.initialized).then(|| tasks.iter()
            .filter(|task| matches!(task.status, TransferStatus::Completed | TransferStatus::Failed))
            .filter(|task| !transfers.tasks.iter().any(|old| old.id == task.id && old.status == task.status))
            .max_by_key(|task| task.finished_ms.unwrap_or(task.started_ms))
            .map(|task| task.id.clone())).flatten();
        transfers.initialized = true;
        if transfers.tasks != tasks || transfers.pending != pending {
            transfers.tasks = tasks.to_vec();
            transfers.pending = pending;
            transfers.hidden.retain(|id| tasks.iter().any(|task| task.id == *id));
            cx.notify();
        }
        if let Some(id) = completion {
            self.show_transfer_notification(id, cx);
        }
    }

    pub(crate) fn push_transfer_notice(&mut self, message: String, notify: bool, cx: &mut Context<Self>) {
        if message.is_empty() || self.transfers.notices.front().is_some_and(|notice| notice.message == message) {
            return;
        }
        let id = format!("transfer-notice-{}", crate::next());
        self.transfers.notices.push_front(Notice { id: id.clone(), at: super::recorded_now(), message });
        self.transfers.notices.truncate(24);
        if notify {
            self.show_transfer_notification(id, cx);
        }
        cx.notify();
    }

    fn show_transfer_notification(&mut self, key: String, cx: &mut Context<Self>) {
        self.transfers.notification = Some(key.clone());
        cx.notify();
        cx.spawn(async move |panel, cx| {
            Timer::after(std::time::Duration::from_secs(7)).await;
            let _ = panel.update(cx, |panel, cx| panel.dismiss_transfer_notification(&key, cx));
        }).detach();
    }

    pub(crate) fn transfer_notification(&self) -> Option<TransferNotification> {
        let key = self.transfers.notification.as_ref()?;
        let record = self.transfers.records().find(|record| record.id() == key)?;
        let details = record.detail();
        Some(TransferNotification {
            key: key.clone(),
            title: record.notification_title().into(),
            detail: record.subject().map_or_else(|| details.clone(), |name| format!("{name} · {details}")),
            icon: record.icon(),
            error: record.error(),
        })
    }

    pub(crate) fn dismiss_transfer_notification(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.transfers.notification.as_deref() == Some(key) {
            self.transfers.notification = None;
            cx.notify();
        }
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
        if self.transfers.tasks.iter().any(|task| task.id == id && !task.is_active()) {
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
        let (state, color) = match record {
            Record::Task(task) if task.status == TransferStatus::Completed =>
                (Glyph::Check, if t.canvas < 0x808080 { 0xadd4bd } else { 0x008566 }),
            _ if record.error() => (Glyph::Info, t.danger),
            Record::Task(_) => (Glyph::History, t.muted),
            Record::Notice(_) => (Glyph::Info, t.accent),
        };
        let description = card_description(record.title(), record.subject(), &detail, if record.error() { color } else { t.muted }, t);
        let header = card_header(self.button(row_id.clone(), "", action.clone(), true, t, cx),
            record.icon(), description, state, color, Some(record.at()), expanded, t);
        let row = card_surface(row_id, expanded, t)
            .child(div().w_full().min_w_0().flex().p(px(3.))
                .child(self.disclosure(9_760_000 + index as u64, &caption, action, expanded, header, cx)))
            .when_some(match record {
                Record::Task(task) if task.status == TransferStatus::Running && task.total_bytes > 0 => Some(task.progress_ratio()),
                _ => None,
            }, |card, ratio| card.child(div().mx(px(10.)).mb(px(6.)).h(px(3.)).rounded_full()
                .bg(rgba((t.border << 8) | 0x85)).child(div().h_full().w(relative(ratio)).rounded_full().bg(rgb(t.accent)))))
            .when(expanded, |card| card.child(self.transfer_record_details(index, record, t, cx)));
        row.into_any_element()
    }

    fn transfer_record_details(&self, index: usize, record: Record<'_>, t: &ThemeSnapshot,
        cx: &mut Context<Self>) -> Div {
        let mut details = div().w_full().min_w_0().px(px(10.)).pb(px(8.)).flex().flex_col().gap(px(6.))
            .text_size(px(t.details_font_size)).text_color(rgb(t.muted));
        let mut actions = div().flex().items_center().justify_end().gap(px(6.));
        match record {
            Record::Task(task) => {
                if let Some(path) = &task.destination_dir {
                    details = details.child(div().min_w_0().flex().items_center().gap(px(8.))
                        .child(l10n("接收目录", "接收目錄", "Receive folder", "受信フォルダー"))
                        .child(div().min_w_0().flex_1().h(px(22.)).overflow_hidden()
                            .child(super::middle_ellipsis::render(path.display().to_string(), t))));
                    if task.status == TransferStatus::Completed {
                        actions = actions.child(self.row_action(9_761_000 + index as u64,
                            l10n("打开接收目录", "開啟接收目錄", "Open receive folder", "受信フォルダーを開く"),
                            HistoryAction::OpenTransferFolder(path.clone()), true, t, cx));
                    }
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
