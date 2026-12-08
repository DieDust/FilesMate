use super::{HistoryAction, HistoryPanel, compact_row::time_caption};
use crate::{transfer_ui::l10n, ui_catalog::Glyph, ui_style};
use fm_contracts::ThemeSnapshot;
use fm_transfer::{
    TransferDirection, TransferStatus, TransferTaskSnapshot, format_bytes, format_speed,
};
use gpui::{prelude::*, *};
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Records {
    tasks: Vec<TransferTaskSnapshot>,
    notices: VecDeque<String>,
    pending: usize,
}

impl Records {
    pub(super) fn count(&self) -> usize {
        self.tasks.len() + self.notices.len() + self.pending
    }

    pub(super) fn clear_finished(&mut self) {
        self.tasks.retain(TransferTaskSnapshot::is_active);
        self.notices.clear();
    }
}

impl HistoryPanel {
    pub(crate) fn sync_transfer_tasks(
        &mut self,
        tasks: &[TransferTaskSnapshot],
        pending: usize,
        cx: &mut Context<Self>,
    ) {
        if self.transfers.tasks != tasks || self.transfers.pending != pending {
            self.transfers.tasks = tasks.to_vec();
            self.transfers.pending = pending;
            cx.notify();
        }
    }

    pub(crate) fn push_transfer_notice(&mut self, message: String, cx: &mut Context<Self>) {
        if message.is_empty() || self.transfers.notices.front() == Some(&message) {
            return;
        }
        self.transfers.notices.push_front(message);
        self.transfers.notices.truncate(24);
        cx.notify();
    }

    pub(super) fn render_transfers(
        &self,
        t: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.transfers.tasks.is_empty() && self.transfers.notices.is_empty() {
            return None;
        }
        let title = l10n("快传记录", "快傳記錄", "Transfer activity", "転送履歴");
        Some(
            div()
                .id("history-transfer-activity")
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(
                    div()
                        .text_size(px(t.details_font_size))
                        .text_color(rgb(t.muted))
                        .child(title),
                )
                .children(
                    self.transfers
                        .tasks
                        .iter()
                        .enumerate()
                        .map(|(index, task)| self.transfer_row(index, task, t, cx)),
                )
                .children(self.transfers.notices.iter().map(|message| {
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .p(px(7.))
                        .rounded(px(ui_style::CornerRadii::new(t).control))
                        .bg(ui_style::surface(t, t.raised))
                        .child(ui_style::glyph(Glyph::Share, 13., t.accent))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(t.details_font_size))
                                .child(message.clone()),
                        )
                }))
                .into_any_element(),
        )
    }

    fn transfer_row(
        &self,
        index: usize,
        task: &TransferTaskSnapshot,
        t: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> Div {
        let sent = task.direction == TransferDirection::Send;
        let title = if task.current_file.is_empty() {
            task.peer_alias.clone()
        } else {
            format!("{} · {}", task.peer_alias, task.current_file)
        };
        let progress = (task.progress_ratio() * 100.0).round();
        let detail = match task.status {
            TransferStatus::Running => format!(
                "{} · {progress}% · {}/{}",
                format_speed(task.speed_bps),
                task.completed_files,
                task.total_files
            ),
            TransferStatus::PendingApproval => l10n(
                "等待对方确认",
                "等候對方確認",
                "Waiting for approval",
                "相手の確認を待機中",
            )
            .to_owned(),
            TransferStatus::Paused => fm_settings::localization::tr("已暂停").to_owned(),
            TransferStatus::Cancelled => l10n(
                "已取消传送",
                "已取消傳送",
                "Transfer cancelled",
                "転送をキャンセルしました",
            )
            .to_owned(),
            TransferStatus::Failed => task.error.clone().unwrap_or_else(|| {
                l10n(
                    "传送失败",
                    "傳送失敗",
                    "Transfer failed",
                    "転送に失敗しました",
                )
                .to_owned()
            }),
            TransferStatus::Completed => {
                let done = if sent {
                    l10n("已送达", "已送達", "Sent", "送信済み")
                } else {
                    l10n("已接收", "已接收", "Received", "受信済み")
                };
                format!(
                    "{done} · {}/{} · {}",
                    task.completed_files,
                    task.total_files,
                    format_bytes(task.transferred_bytes)
                )
            }
        };
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(5.))
            .p(px(7.))
            .rounded(px(ui_style::CornerRadii::new(t).control))
            .border_1()
            .border_color(rgba((t.border << 8) | 0x70))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(ui_style::glyph(
                        if sent { Glyph::Upload } else { Glyph::Download },
                        13.,
                        t.accent,
                    ))
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .when(task.cancellation_available(), |row| {
                        row.child(self.row_action(
                            9_740_000 + index as u64,
                            l10n(
                                "取消传送",
                                "取消傳送",
                                "Cancel transfer",
                                "転送をキャンセル",
                            ),
                            HistoryAction::CancelTransfer(task.id.clone()),
                            true,
                            t,
                            cx,
                        ))
                    })
                    .when_some(
                        task.destination_dir
                            .clone()
                            .filter(|_| task.status == TransferStatus::Completed),
                        |row, path| {
                            row.child(self.row_action(
                                9_741_000 + index as u64,
                                l10n(
                                    "打开接收目录",
                                    "開啟接收目錄",
                                    "Open receive folder",
                                    "受信フォルダーを開く",
                                ),
                                HistoryAction::OpenTransferFolder(path),
                                true,
                                t,
                                cx,
                            ))
                        },
                    ),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(t.details_font_size))
                            .text_color(rgb(if task.status == TransferStatus::Failed {
                                t.danger
                            } else {
                                t.muted
                            }))
                            .child(detail),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(t.details_font_size))
                            .text_color(rgb(t.muted))
                            .child(time_caption(
                                task.finished_ms.or(Some(task.started_ms)),
                                true,
                            )),
                    ),
            )
            .when(task.status == TransferStatus::Running, |row| {
                row.child(
                    div()
                        .w_full()
                        .h(px(3.))
                        .rounded_full()
                        .bg(rgb(t.border))
                        .child(
                            div()
                                .w(relative(task.progress_ratio()))
                                .h_full()
                                .rounded_full()
                                .bg(rgb(t.accent)),
                        ),
                )
            })
    }
}
