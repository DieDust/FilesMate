//! Frosted-glass Transfer Popovers & Micro-Interactions:
//! 1. Quick Send Popover (click = send to default inbox; hover 360ms / chevron = spring-expand target folders)
//! 2. Bottom Status Bar Live Transfer Capsule + 24-bar Throughput Sparkline Queue Popover
//! 3. Incoming Transfer & 6-Digit Pairing Request Floating Glass Cards
//! 4. Vector GPUI QR Code Web Drop Modal
//! 5. Add WebDAV / SFTP Server Modal

use super::{ServerModalKind, device_glyph, l10n, next_permission, permission_label};
use crate::{Browser, ui_catalog::Glyph, ui_style};
use fm_transfer::{
    ProtocolKind, TransferDirection, TransferStatus, encode_qr, format_bytes, format_speed,
};
use gpui::{prelude::*, *};

impl Browser {
    /// Bottom status bar right-side Live Transfer Capsule (placed right next to 操作记录).
    /// Completely hidden when Cross-Device Transfer is disabled.
    pub(crate) fn render_transfer_status_capsule(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.is_picker()
            || !self.is_primary
            || !self.preferences.read(cx).prefs.transfer.enabled
        {
            return div().into_any_element();
        }
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let snap = &self.transfer_ui.snapshot;
        let active_count = snap.active_count();
        let speed = snap.active_speed_bps();
        let online_peers = snap.peers.iter().filter(|p| p.online).count();
        let incoming = snap.incoming_transfers.len() + snap.incoming_pairings.len();

        let (label, highlight) = if active_count > 0 {
            let pct = snap
                .tasks
                .iter()
                .find(|task| task.status == TransferStatus::Running)
                .map(|task| (task.progress_ratio() * 100.0).round() as u32)
                .unwrap_or(0);
            let arrow = snap
                .tasks
                .iter()
                .find(|task| task.status == TransferStatus::Running)
                .map(|task| {
                    if task.direction == TransferDirection::Send {
                        "↑"
                    } else {
                        "↓"
                    }
                })
                .unwrap_or("⇅");
            (format!("{arrow} {} · {pct}%", format_speed(speed)), true)
        } else if incoming > 0 {
            (format!("待确认 ({incoming})"), true)
        } else if online_peers > 0 {
            (format!("{} · {online_peers}", fm_settings::localization::tr("快传")), false)
        } else {
            (fm_settings::localization::tr("快传").to_owned(), false)
        };

        let dark = t.skin == fm_contracts::Skin::Dark;
        let active_bg = rgba((t.accent << 8) | if dark { 0x30 } else { 0x1a });

        div()
            .id("status-transfer-capsule")
            .h(px(24.))
            .px(px(8.))
            .rounded(px(radii.control))
            .flex()
            .items_center()
            .gap(px(5.))
            .cursor_pointer()
            .when(highlight || self.transfer_ui.queue_open, |d| d.bg(active_bg))
            .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
            .on_click(cx.listener(|s, _, _, cx| {
                s.open_quick_send_for_selection(cx);
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(|s, _, _, cx| {
                s.init_transfer_runtime(cx);
                s.transfer_ui.queue_open = !s.transfer_ui.queue_open;
                s.transfer_ui.quick_send_open = false;
                cx.notify();
                cx.stop_propagation();
            }))
            .child(ui_style::glyph(
                Glyph::Share,
                11.,
                if highlight { t.accent } else { t.muted },
            ))
            .child(
                div()
                    .text_size(px(t.details_font_size))
                    .text_color(rgb(if highlight { t.accent } else { t.text }))
                    .child(label),
            )
            .into_any_element()
    }

    /// Renders all active transfer overlays above the Browser surface.
    pub(crate) fn render_transfer_overlays(
        &mut self,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.is_picker() || !self.is_primary {
            return None;
        }
        let has_incoming = !self.transfer_ui.snapshot.incoming_transfers.is_empty()
            || !self.transfer_ui.snapshot.incoming_pairings.is_empty();
        let has_flyout = self.transfer_ui.flyout_notice.is_some();
        if !self.transfer_ui.has_any_popup() && !has_incoming && !has_flyout {
            return None;
        }

        let quick_send = self
            .transfer_ui
            .quick_send_open
            .then(|| self.render_quick_send_popover(cx));
        let queue_popover = self
            .transfer_ui
            .queue_open
            .then(|| self.render_queue_popover(cx));
        let incoming_stack = has_incoming.then(|| self.render_incoming_toasts(cx));
        let web_drop_modal = self
            .transfer_ui
            .web_drop_modal_open
            .then(|| self.render_web_drop_modal(cx));
        let server_modal = self
            .transfer_ui
            .server_modal
            .is_some()
            .then(|| self.render_add_server_modal(cx));
        let flyout = self
            .transfer_ui
            .flyout_notice
            .as_ref()
            .map(|(msg, _)| self.render_flyout_toast(msg.clone(), cx));

        Some(
            div()
                .absolute()
                .inset_0()
                .size_full()
                .children(quick_send)
                .children(queue_popover)
                .children(incoming_stack)
                .children(flyout)
                .children(web_drop_modal)
                .children(server_modal)
                .into_any_element(),
        )
    }

    fn render_quick_send_popover(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let snap = &self.transfer_ui.snapshot;
        let sources = self.transfer_ui.quick_send_sources.clone();
        let expanded_id = self.transfer_ui.expanded_peer_id.clone();
        let scanning = snap.scanning;
        let manual_input = self.transfer_ui.manual_ip_input.clone();
        let manual_busy = self.transfer_ui.manual_connecting;
        let manual_err = self.transfer_ui.manual_error.clone();

        let source_summary = if sources.is_empty() {
            l10n(
                "未选中文件（仍可浏览或扫码收发）",
                "未選取檔案（仍可瀏覽或掃碼收發）",
                "No files selected (browse or QR drop available)",
                "ファイル未選択（閲覧または QR 送受信可能）",
            )
            .to_owned()
        } else if sources.len() == 1 {
            format!(
                "准备发送：{}",
                sources[0]
                    .file_name()
                    .map_or_else(String::new, |s| s.to_string_lossy().into_owned())
            )
        } else {
            format!("准备发送 {} 个文件 / 文件夹（默认复制）", sources.len())
        };

        let peer_cards: Vec<AnyElement> = snap
            .peers
            .iter()
            .enumerate()
            .map(|(idx, peer)| {
                let peer_id = peer.id.clone();
                let peer_id_hover = peer.id.clone();
                let peer_id_expand = peer.id.clone();
                let peer_id_browse = peer.id.clone();
                let sources_click = sources.clone();
                let is_expanded = expanded_id.as_deref() == Some(peer.id.as_str());
                let is_fm = peer.protocol == ProtocolKind::FilesMateLan;
                let badge_color = if is_fm { 0x10b981 } else { 0xf59e0b };
                let targets = peer.quick_targets.clone();
                let can_expand = !targets.is_empty();

                div()
                    .id(("quick-send-peer-card", idx))
                    .w_full()
                    .rounded(px(radii.surface))
                    .border_1()
                    .border_color(rgb(ui_style::blend(t.border, t.panel, 0.55)))
                    .bg(ui_style::surface(&t, t.panel))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_hover(cx.listener(move |s, hovered: &bool, _, cx| {
                        if *hovered && can_expand {
                            s.hover_peer_for_spring_expand(peer_id_hover.clone(), cx);
                        }
                    }))
                    .child(
                        div()
                            .id(("quick-send-peer-hit", idx))
                            .w_full()
                            .px(px(12.))
                            .py(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .cursor_pointer()
                            .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.send_paths_to_peer(
                                    peer_id.clone(),
                                    sources_click.clone(),
                                    None,
                                    cx,
                                );
                                cx.stop_propagation();
                            }))
                            .child(
                                div()
                                    .size(px(34.))
                                    .rounded(px(10.))
                                    .bg(rgba((badge_color << 8) | 0x20))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(ui_style::glyph(
                                        device_glyph(peer.device_kind, peer.protocol),
                                        16.,
                                        badge_color,
                                    )),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(t.text))
                                            .child(peer.alias.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.))
                                            .text_color(rgb(t.muted))
                                            .child(format!(
                                                "{} · {}:{} · {}",
                                                if is_fm { "FilesMate" } else { "LocalSend" },
                                                peer.ip,
                                                peer.localsend_port,
                                                l10n("单击直发默认目录", "單擊直發預設目錄", "Click to send", "クリックで送信")
                                            )),
                                    ),
                            )
                            .when(is_fm, |d| {
                                d.child(
                                    div()
                                        .id(("quick-send-browse", idx))
                                        .px(px(8.))
                                        .py(px(4.))
                                        .rounded(px(radii.control))
                                        .bg(ui_style::surface(&t, t.canvas))
                                        .text_size(px(11.))
                                        .text_color(rgb(t.accent))
                                        .cursor_pointer()
                                        .hover(|d| d.bg(ui_style::surface(&t, t.selected)))
                                        .on_click(cx.listener(move |s, _, _, cx| {
                                            s.transfer_ui.quick_send_open = false;
                                            s.open_remote_peer(peer_id_browse.clone(), cx);
                                            cx.stop_propagation();
                                        }))
                                        .child(l10n("远端浏览", "遠端瀏覽", "Browse", "閲覧")),
                                )
                            })
                            .when(can_expand, |d| {
                                d.child(
                                    div()
                                        .id(("quick-send-expand", idx))
                                        .size(px(24.))
                                        .rounded(px(radii.control))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|d| d.bg(ui_style::surface(&t, t.selected)))
                                        .on_click(cx.listener(move |s, _, _, cx| {
                                            if s.transfer_ui.expanded_peer_id.as_deref()
                                                == Some(peer_id_expand.as_str())
                                            {
                                                s.transfer_ui.expanded_peer_id = None;
                                            } else {
                                                s.transfer_ui.expanded_peer_id =
                                                    Some(peer_id_expand.clone());
                                            }
                                            cx.notify();
                                            cx.stop_propagation();
                                        }))
                                        .child(ui_style::glyph(
                                            if is_expanded {
                                                Glyph::Up
                                            } else {
                                                Glyph::ChevronDown
                                            },
                                            11.,
                                            t.muted,
                                        )),
                                )
                            }),
                    )
                    .when(is_expanded && can_expand, |d| {
                        let pid = peer.id.clone();
                        let srcs = sources.clone();
                        d.child(
                            div()
                                .w_full()
                                .px(px(12.))
                                .pb(px(10.))
                                .pt(px(6.))
                                .border_t_1()
                                .border_color(rgb(ui_style::blend(t.border, t.panel, 0.45)))
                                .bg(ui_style::surface(&t, t.canvas))
                                .flex()
                                .flex_col()
                                .gap(px(5.))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(rgb(t.muted))
                                        .child(l10n(
                                            "定向发送到指定目录：",
                                            "定向傳送到指定目錄：",
                                            "Send directly to folder:",
                                            "送信先フォルダーを選択:",
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(px(5.))
                                        .children(targets.into_iter().enumerate().map(|(ti, root)| {
                                            let p = pid.clone();
                                            let s_paths = srcs.clone();
                                            let rid = root.id.clone();
                                            let rlabel = root.label.clone();
                                            div()
                                                .id(("quick-send-target", idx * 32 + ti))
                                                .px(px(8.))
                                                .py(px(4.))
                                                .rounded(px(radii.control))
                                                .bg(ui_style::surface(&t, t.panel))
                                                .border_1()
                                                .border_color(rgb(ui_style::blend(t.border, t.panel, 0.5)))
                                                .cursor_pointer()
                                                .hover(|d| d.bg(ui_style::surface(&t, t.selected)))
                                                .text_size(px(11.5))
                                                .text_color(rgb(t.text))
                                                .on_click(cx.listener(move |s, _, _, cx| {
                                                    s.send_paths_to_peer(
                                                        p.clone(),
                                                        s_paths.clone(),
                                                        Some((rid.clone(), String::new(), rlabel.clone())),
                                                        cx,
                                                    );
                                                    cx.stop_propagation();
                                                }))
                                                .child(root.label)
                                        })),
                                ),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        div()
            .id("quick-send-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, _, cx| {
                s.transfer_ui.quick_send_open = false;
                cx.notify();
            }))
            .child(
                div()
                    .id("quick-send-popover")
                    .absolute()
                    .top(px(74.))
                    .right(px(22.))
                    .w(px(420.))
                    .max_h(px(540.))
                    .rounded(px(radii.surface))
                    .overflow_hidden()
                    .border_1()
                    .border_color(rgb(ui_style::blend(t.border, t.panel, 0.7)))
                    .bg(ui_style::surface(&t, t.canvas))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(14.))
                            .py(px(12.))
                            .border_b_1()
                            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.5)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(ui_style::glyph(Glyph::Share, 15., t.accent))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(t.text))
                                            .child(l10n("极速快传", "極速快傳", "Quick Send", "クイック送信")),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        div()
                                            .id("quick-send-scan-btn")
                                            .px(px(8.))
                                            .py(px(4.))
                                            .rounded(px(radii.control))
                                            .cursor_pointer()
                                            .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .text_size(px(11.5))
                                            .text_color(rgb(if scanning { t.accent } else { t.muted }))
                                            .on_click(cx.listener(|s, _, _, cx| {
                                                if let Some(svc) = &s.transfer_ui.service {
                                                    svc.trigger_scan();
                                                }
                                                cx.stop_propagation();
                                            }))
                                            .child(ui_style::glyph(Glyph::Refresh, 11.5, if scanning { t.accent } else { t.muted }))
                                            .child(if scanning {
                                                l10n("扫描中...", "掃描中...", "Scanning...", "検索中...")
                                            } else {
                                                l10n("刷新", "重新整理", "Scan", "更新")
                                            }),
                                    )
                                    .child(
                                        div()
                                            .id("quick-send-close-btn")
                                            .size(px(24.))
                                            .rounded(px(radii.control))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                            .on_click(cx.listener(|s, _, _, cx| {
                                                s.transfer_ui.quick_send_open = false;
                                                cx.notify();
                                                cx.stop_propagation();
                                            }))
                                            .child(ui_style::glyph(Glyph::Close, 11., t.muted)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .px(px(14.))
                            .py(px(8.))
                            .bg(ui_style::surface(&t, t.panel))
                            .border_b_1()
                            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.45)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(rgb(t.muted))
                                    .child(source_summary),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(10.5))
                                    .text_color(rgb(t.muted))
                                    .child(format!("{}:{}", snap.local_ip, snap.localsend_port)),
                            ),
                    )
                    .child(
                        div()
                            .id("quick-send-peers-scroll")
                            .flex_1()
                            .min_h(px(110.))
                            .max_h(px(270.))
                            .overflow_y_scroll()
                            .p(px(12.))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .when(peer_cards.is_empty(), |d| {
                                d.child(
                                    div()
                                        .py(px(18.))
                                        .text_center()
                                        .text_size(px(12.))
                                        .text_color(rgb(t.muted))
                                        .child(l10n(
                                            "局域网内暂未发现其他 FilesMate 或 LocalSend 设备\n可直接在下方输入 IP:端口，或生成二维码给手机扫码",
                                            "區域網路內暫未發現其他 FilesMate 或 LocalSend 裝置\n可直接在下方輸入 IP:連接埠，或產生二維碼給手機掃碼",
                                            "No FilesMate or LocalSend peers detected yet.\nEnter IP:Port below or share via QR Web Drop.",
                                            "同一 LAN 上に FilesMate / LocalSend が見つかりません。\n下の IP:ポート入力か QR ウェブ送受信をご利用ください。",
                                        )),
                                )
                            })
                            .children(peer_cards),
                    )
                    .child(
                        div()
                            .px(px(12.))
                            .py(px(10.))
                            .border_t_1()
                            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.5)))
                            .bg(ui_style::surface(&t, t.panel))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(div().flex_1().min_w_0().h(px(28.)).child(manual_input))
                                    .child(
                                        div()
                                            .id("quick-send-manual-connect")
                                            .px(px(10.))
                                            .h(px(28.))
                                            .rounded(px(radii.control))
                                            .bg(rgb(t.accent))
                                            .flex()
                                            .items_center()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(t.on_accent))
                                            .when(!manual_busy, |d| {
                                                d.cursor_pointer()
                                                    .hover(|d| d.opacity(0.9))
                                                    .on_click(cx.listener(|s, _, _, cx| {
                                                        s.trigger_manual_peer_probe(cx);
                                                        cx.stop_propagation();
                                                    }))
                                            })
                                            .child(if manual_busy {
                                                l10n("探测中...", "探測中...", "Probing...", "接続中...")
                                            } else {
                                                l10n("添加 IP", "新增 IP", "Connect", "追加")
                                            }),
                                    ),
                            )
                            .when_some(manual_err, |d, err| {
                                d.child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(0xef4444))
                                        .child(err),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .id("quick-send-qr-btn")
                                            .flex_1()
                                            .py(px(7.))
                                            .rounded(px(radii.control))
                                            .bg(ui_style::surface(&t, t.canvas))
                                            .border_1()
                                            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.55)))
                                            .cursor_pointer()
                                            .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .gap(px(6.))
                                            .text_size(px(12.))
                                            .text_color(rgb(t.text))
                                            .on_click(cx.listener(|s, _, _, cx| {
                                                s.start_web_drop_for_selection(cx);
                                                cx.stop_propagation();
                                            }))
                                            .child(ui_style::glyph(Glyph::QrCode, 13., t.accent))
                                            .child(l10n("二维码网页收发", "二維碼網頁收發", "QR Web Drop", "QR ウェブ送受信")),
                                    )
                                    .child(
                                        div()
                                            .id("quick-send-server-btn")
                                            .flex_1()
                                            .py(px(7.))
                                            .rounded(px(radii.control))
                                            .bg(ui_style::surface(&t, t.canvas))
                                            .border_1()
                                            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.55)))
                                            .cursor_pointer()
                                            .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .gap(px(6.))
                                            .text_size(px(12.))
                                            .text_color(rgb(t.text))
                                            .on_click(cx.listener(|s, _, _, cx| {
                                                s.open_add_server_modal(ServerModalKind::WebDav, cx);
                                                cx.stop_propagation();
                                            }))
                                            .child(ui_style::glyph(Glyph::Files, 13., 0x3b82f6))
                                            .child(l10n("WebDAV / SFTP", "WebDAV / SFTP", "WebDAV / SFTP", "WebDAV / SFTP")),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_queue_popover(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let snap = &self.transfer_ui.snapshot;
        let max_speed = snap
            .speed_history_bps
            .iter()
            .copied()
            .max()
            .unwrap_or(1)
            .max(1024);

        // 24-bar throughput Sparkline
        let spark_bars = snap.speed_history_bps.iter().enumerate().map(|(i, &bps)| {
            let ratio = (bps as f32 / max_speed as f32).clamp(0.06, 1.0);
            div()
                .id(("spark-bar", i))
                .flex_1()
                .h(px(26. * ratio))
                .rounded_t(px(2.))
                .bg(if bps > 0 {
                    Hsla::from(rgb(t.accent))
                } else {
                    ui_style::surface(&t, t.hover)
                })
        });

        let task_rows: Vec<AnyElement> = snap
            .tasks
            .iter()
            .enumerate()
            .map(|(idx, task)| {
                let tid = task.id.clone();
                let open_dir = task.destination_dir.clone();
                let pct = (task.progress_ratio() * 100.0).round() as u32;
                let dir_glyph = if task.direction == TransferDirection::Send {
                    Glyph::Upload
                } else {
                    Glyph::Download
                };
                let status_color = match task.status {
                    TransferStatus::Running => t.accent,
                    TransferStatus::Completed => 0x10b981,
                    TransferStatus::Failed => 0xef4444,
                    TransferStatus::Cancelled => t.muted,
                    _ => 0xf59e0b,
                };
                let status_text = match task.status {
                    TransferStatus::Running => format!(
                        "{} · {pct}% ({}/{})",
                        format_speed(task.speed_bps),
                        task.completed_files,
                        task.total_files
                    ),
                    TransferStatus::Completed => format!(
                        "已完成 · {} 个文件 · {}",
                        task.total_files,
                        format_bytes(task.transferred_bytes)
                    ),
                    TransferStatus::Failed => task
                        .error
                        .clone()
                        .unwrap_or_else(|| "传输失败".to_owned()),
                    TransferStatus::Cancelled => "已取消".to_owned(),
                    _ => "等待对方确认...".to_owned(),
                };
                div()
                    .id(("transfer-task-row", idx))
                    .w_full()
                    .p(px(10.))
                    .rounded(px(radii.surface))
                    .border_1()
                    .border_color(rgb(ui_style::blend(t.border, t.panel, 0.5)))
                    .bg(ui_style::surface(&t, t.panel))
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(ui_style::glyph(dir_glyph, 12.5, status_color))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(t.text))
                                    .child(format!(
                                        "{} · {}",
                                        task.peer_alias,
                                        if task.current_file.is_empty() {
                                            task.target_label.as_str()
                                        } else {
                                            task.current_file.as_str()
                                        }
                                    )),
                            )
                            .when(task.status == TransferStatus::Running, |d| {
                                d.child(
                                    div()
                                        .id(("task-cancel", idx))
                                        .px(px(6.))
                                        .py(px(2.))
                                        .rounded(px(radii.control))
                                        .cursor_pointer()
                                        .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                        .text_size(px(10.5))
                                        .text_color(rgb(0xef4444))
                                        .on_click(cx.listener(move |s, _, _, cx| {
                                            if let Some(svc) = &s.transfer_ui.service {
                                                svc.cancel_task(&tid);
                                            }
                                            cx.stop_propagation();
                                        }))
                                        .child(l10n("取消", "取消", "Cancel", "中止")),
                                )
                            })
                            .when_some(
                                open_dir.filter(|_| task.status == TransferStatus::Completed),
                                |d, dir| {
                                    d.child(
                                        div()
                                            .id(("task-open-dir", idx))
                                            .px(px(6.))
                                            .py(px(2.))
                                            .rounded(px(radii.control))
                                            .cursor_pointer()
                                            .hover(|d| d.bg(ui_style::surface(&t, t.selected)))
                                            .text_size(px(10.5))
                                            .text_color(rgb(t.accent))
                                            .on_click(cx.listener(move |s, _, _, cx| {
                                                s.transfer_ui.queue_open = false;
                                                s.open_transfer_directory_tab(dir.clone(), cx);
                                                cx.stop_propagation();
                                            }))
                                            .child(l10n("打开目录", "開啟目錄", "Open", "開く")),
                                    )
                                },
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(4.))
                            .rounded(px(999.))
                            .bg(ui_style::surface(&t, t.hover))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(task.progress_ratio()))
                                    .bg(rgb(status_color)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(if task.status == TransferStatus::Failed {
                                0xef4444
                            } else {
                                t.muted
                            }))
                            .truncate()
                            .child(status_text),
                    )
                    .into_any_element()
            })
            .collect();

        div()
            .id("queue-popover-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, _, cx| {
                s.transfer_ui.queue_open = false;
                cx.notify();
            }))
            .child(
                div()
                    .id("transfer-queue-popover")
                    .absolute()
                    .bottom(px(34.))
                    .right(px(18.))
                    .w(px(400.))
                    .max_h(px(460.))
                    .rounded(px(radii.surface))
                    .overflow_hidden()
                    .border_1()
                    .border_color(rgb(ui_style::blend(t.border, t.panel, 0.7)))
                    .bg(ui_style::surface(&t, t.canvas))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(14.))
                            .py(px(10.))
                            .rounded_t(px(radii.surface))
                            .border_b_1()
                            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.5)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(t.text))
                                            .child(fm_settings::localization::tr("传输队列")),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(10.5))
                                            .text_color(rgb(t.muted))
                                            .child(format!(
                                                "{} · LocalSend {}:{} · QUIC {}",
                                                snap.local_alias,
                                                snap.local_ip,
                                                snap.localsend_port,
                                                snap.fmlink_port
                                            )),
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
                                            .id("queue-open-settings")
                                            .px(px(7.))
                                            .py(px(3.))
                                            .rounded(px(radii.control))
                                            .cursor_pointer()
                                            .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                            .text_size(px(11.))
                                            .text_color(rgb(t.accent))
                                            .on_click(cx.listener(|s, _, _, cx| {
                                                s.transfer_ui.queue_open = false;
                                                s.open_settings_category(
                                                    crate::settings_tab::category::Category::Devices
                                                        .index(),
                                                    cx,
                                                );
                                                cx.stop_propagation();
                                            }))
                                            .child(l10n("设置", "設定", "Settings", "設定")),
                                    )
                                    .child(
                                        div()
                                            .id("queue-clear-done")
                                            .px(px(7.))
                                            .py(px(3.))
                                            .rounded(px(radii.control))
                                            .cursor_pointer()
                                            .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                            .text_size(px(11.))
                                            .text_color(rgb(t.muted))
                                            .on_click(cx.listener(|s, _, _, cx| {
                                                if let Some(svc) = &s.transfer_ui.service {
                                                    svc.clear_finished_tasks();
                                                }
                                                cx.stop_propagation();
                                            }))
                                            .child(l10n("清空已完成", "清除已完成", "Clear", "クリア")),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .px(px(14.))
                            .py(px(8.))
                            .bg(ui_style::surface(&t, t.panel))
                            .border_b_1()
                            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.45)))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .text_size(px(10.5))
                                    .text_color(rgb(t.muted))
                                    .child(l10n("实时吞吐率", "即時吞吐量", "Live Throughput", "リアルタイム速度"))
                                    .child(format_speed(snap.active_speed_bps())),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(28.))
                                    .flex()
                                    .items_end()
                                    .gap(px(2.))
                                    .children(spark_bars),
                            ),
                    )
                    .child(
                        div()
                            .id("transfer-queue-list")
                            .flex_1()
                            .min_h(px(90.))
                            .max_h(px(280.))
                            .rounded_b(px(radii.surface))
                            .overflow_y_scroll()
                            .p(px(10.))
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .when(task_rows.is_empty(), |d| {
                                d.child(
                                    div()
                                        .py(px(22.))
                                        .text_center()
                                        .text_size(px(12.))
                                        .text_color(rgb(t.muted))
                                        .child(l10n(
                                            "当前没有进行中的跨设备传输",
                                            "目前沒有進行中的跨裝置傳輸",
                                            "No active device transfers",
                                            "進行中の転送はありません",
                                        )),
                                )
                            })
                            .children(task_rows),
                    ),
            )
            .into_any_element()
    }

    fn render_incoming_toasts(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let snap = &self.transfer_ui.snapshot;
        let grant_perm = self.transfer_ui.pairing_grant_perm;

        let transfer_cards = snap
            .incoming_transfers
            .iter()
            .enumerate()
            .map(|(idx, prompt)| {
                let sid_rej = prompt.session_id.clone();
                let sid_acc = prompt.session_id.clone();
                let sid_trust = prompt.session_id.clone();
                let target_acc = prompt.target_dir.clone();
                let target_trust = prompt.target_dir.clone();
                let preview_names: String = prompt
                    .files
                    .iter()
                    .take(3)
                    .map(|f| f.name.as_str())
                    .collect::<Vec<_>>()
                    .join("、");
                div()
                    .id(("incoming-transfer-card", idx))
                    .w(px(360.))
                    .p(px(14.))
                    .rounded(px(radii.surface))
                    .border_1()
                    .border_color(rgb(t.accent))
                    .bg(ui_style::surface(&t, t.canvas))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(ui_style::glyph(
                                device_glyph(prompt.sender_device_kind, prompt.protocol),
                                16.,
                                t.accent,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(t.text))
                                            .child(format!("{} 请求发送文件", prompt.sender_alias)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(rgb(t.muted))
                                            .child(format!(
                                                "{} · {} 个文件 · {}",
                                                prompt.sender_ip,
                                                prompt.files.len(),
                                                format_bytes(prompt.total_bytes)
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .px(px(8.))
                            .py(px(6.))
                            .rounded(px(radii.control))
                            .bg(ui_style::surface(&t, t.panel))
                            .text_size(px(11.5))
                            .text_color(rgb(t.muted))
                            .truncate()
                            .child(preview_names),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(6.))
                            .child(
                                div()
                                    .id(("incoming-reject", idx))
                                    .px(px(10.))
                                    .py(px(5.))
                                    .rounded(px(radii.control))
                                    .cursor_pointer()
                                    .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                    .text_size(px(12.))
                                    .text_color(rgb(t.muted))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if let Some(svc) = &s.transfer_ui.service {
                                            svc.respond_incoming_transfer(&sid_rej, false, None, false);
                                        }
                                        cx.stop_propagation();
                                    }))
                                    .child(l10n("拒绝", "拒絕", "Decline", "拒否")),
                            )
                            .child(
                                div()
                                    .id(("incoming-accept", idx))
                                    .px(px(10.))
                                    .py(px(5.))
                                    .rounded(px(radii.control))
                                    .bg(ui_style::surface(&t, t.selected))
                                    .cursor_pointer()
                                    .text_size(px(12.))
                                    .text_color(rgb(t.accent))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if let Some(svc) = &s.transfer_ui.service {
                                            svc.respond_incoming_transfer(
                                                &sid_acc,
                                                true,
                                                Some(target_acc.clone()),
                                                false,
                                            );
                                        }
                                        cx.stop_propagation();
                                    }))
                                    .child(l10n("接收", "接收", "Accept", "受信")),
                            )
                            .child(
                                div()
                                    .id(("incoming-accept-trust", idx))
                                    .px(px(10.))
                                    .py(px(5.))
                                    .rounded(px(radii.control))
                                    .bg(rgb(t.accent))
                                    .cursor_pointer()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(t.on_accent))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if let Some(svc) = &s.transfer_ui.service {
                                            svc.respond_incoming_transfer(
                                                &sid_trust,
                                                true,
                                                Some(target_trust.clone()),
                                                true,
                                            );
                                        }
                                        cx.stop_propagation();
                                    }))
                                    .child(l10n("接收并信任", "接收並信任", "Accept & Trust", "受信して信頼")),
                            ),
                    )
            });

        let pairing_cards = snap
            .incoming_pairings
            .iter()
            .enumerate()
            .map(|(idx, prompt)| {
                let rid_rej = prompt.request_id.clone();
                let rid_ok = prompt.request_id.clone();
                let spaced_code = if prompt.pairing_code.len() == 6 {
                    format!(
                        "{} {}",
                        &prompt.pairing_code[..3],
                        &prompt.pairing_code[3..]
                    )
                } else {
                    prompt.pairing_code.clone()
                };
                div()
                    .id(("incoming-pairing-card", idx))
                    .w(px(360.))
                    .p(px(14.))
                    .rounded(px(radii.surface))
                    .border_1()
                    .border_color(rgb(0x0284c7))
                    .bg(ui_style::surface(&t, t.canvas))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(ui_style::glyph(Glyph::Shield, 16., 0x0284c7))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(t.text))
                                    .child(format!("{} 请求配对实时浏览", prompt.peer_alias)),
                            ),
                    )
                    .child(
                        div()
                            .py(px(8.))
                            .rounded(px(radii.control))
                            .bg(rgba((0x0284c7 << 8) | 0x18))
                            .text_center()
                            .text_size(px(22.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(0x0284c7))
                            .child(spaced_code),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(11.5))
                            .child(
                                div()
                                    .text_color(rgb(t.muted))
                                    .child(l10n("授予权限（点击切换）：", "授予權限（點擊切換）：", "Grant permission:", "付与権限:")),
                            )
                            .child(
                                div()
                                    .id(("pairing-perm-cycle", idx))
                                    .px(px(8.))
                                    .py(px(3.))
                                    .rounded(px(radii.control))
                                    .bg(ui_style::surface(&t, t.panel))
                                    .cursor_pointer()
                                    .text_color(rgb(t.accent))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.transfer_ui.pairing_grant_perm =
                                            next_permission(s.transfer_ui.pairing_grant_perm);
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                    .child(permission_label(grant_perm)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id(("pairing-reject", idx))
                                    .px(px(10.))
                                    .py(px(5.))
                                    .rounded(px(radii.control))
                                    .cursor_pointer()
                                    .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                    .text_size(px(12.))
                                    .text_color(rgb(t.muted))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if let Some(svc) = &s.transfer_ui.service {
                                            svc.respond_pairing(&rid_rej, false, grant_perm);
                                        }
                                        cx.stop_propagation();
                                    }))
                                    .child(l10n("拒绝", "拒絕", "Decline", "拒否")),
                            )
                            .child(
                                div()
                                    .id(("pairing-approve", idx))
                                    .px(px(12.))
                                    .py(px(5.))
                                    .rounded(px(radii.control))
                                    .bg(rgb(0x0284c7))
                                    .cursor_pointer()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(t.on_accent))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if let Some(svc) = &s.transfer_ui.service {
                                            svc.respond_pairing(&rid_ok, true, grant_perm);
                                        }
                                        cx.stop_propagation();
                                    }))
                                    .child(l10n("批准配对", "核准配對", "Approve Pair", "承認")),
                            ),
                    )
            });

        div()
            .absolute()
            .bottom(px(38.))
            .right(px(18.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .children(pairing_cards)
            .children(transfer_cards)
            .into_any_element()
    }

    fn render_web_drop_modal(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let wd = self.transfer_ui.snapshot.web_drop.clone();
        let copied = self.transfer_ui.web_drop_copied;

        let qr_widget = wd.as_ref().and_then(|s| encode_qr(&s.url)).map(|matrix| {
            let cell = (188.0 / matrix.size as f32).floor().max(3.0);
            let total_px = cell * matrix.size as f32;
            div()
                .p(px(12.))
                .rounded(px(12.))
                .bg(rgb(0xffffff))
                .child(
                    div()
                        .size(px(total_px))
                        .flex()
                        .flex_col()
                        .children((0..matrix.size).map(|y| {
                            div()
                                .w(px(total_px))
                                .h(px(cell))
                                .flex()
                                .flex_row()
                                .children((0..matrix.size).map(|x| {
                                    div()
                                        .size(px(cell))
                                        .bg(rgb(if matrix.get(x, y) { 0x111827 } else { 0xffffff }))
                                }))
                        })),
                )
        });

        let url_text = wd
            .as_ref()
            .map(|s| s.url.clone())
            .unwrap_or_else(|| "正在启动本地网页服务...".into());
        let stats_text = wd.as_ref().map(|s| {
            format!(
                "已分享 {} 个文件 · 网页已下载 {} 次 · 已接收手机上传 {} 个文件",
                s.shared_files.len(),
                s.downloaded_count,
                s.uploaded_count
            )
        });
        let url_copy = url_text.clone();

        div()
            .id("web-drop-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000048))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, _, cx| {
                s.transfer_ui.web_drop_modal_open = false;
                cx.notify();
            }))
            .child(
                div()
                    .id("web-drop-modal")
                    .w(px(380.))
                    .p(px(20.))
                    .rounded(px(radii.surface))
                    .border_1()
                    .border_color(rgb(ui_style::blend(t.border, t.panel, 0.7)))
                    .bg(ui_style::surface(&t, t.canvas))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(ui_style::glyph(Glyph::QrCode, 16., t.accent))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(t.text))
                                            .child(fm_settings::localization::tr("扫码网页收发")),
                                    ),
                            )
                            .child(
                                div()
                                    .id("web-drop-close")
                                    .size(px(24.))
                                    .rounded(px(radii.control))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.transfer_ui.web_drop_modal_open = false;
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                    .child(ui_style::glyph(Glyph::Close, 11., t.muted)),
                            ),
                    )
                    .child(
                        div()
                            .text_center()
                            .text_size(px(12.))
                            .text_color(rgb(t.muted))
                            .child(l10n(
                                "手机与电脑在同一 Wi-Fi 下，直接扫码即可在浏览器下载或向电脑上传文件（免装 App）",
                                "手機與電腦在同一 Wi-Fi 下，直接掃碼即可在瀏覽器下載或向電腦上傳檔案（免裝 App）",
                                "Scan with any phone on the same Wi-Fi to download or upload directly in browser",
                                "同じ Wi-Fi 上のスマホで読み取るとアプリ不要でブラウザ送受信できます",
                            )),
                    )
                    .children(qr_widget)
                    .child(
                        div()
                            .w_full()
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(radii.control))
                            .bg(ui_style::surface(&t, t.panel))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(rgb(t.text))
                                    .child(url_text),
                            )
                            .child(
                                div()
                                    .id("web-drop-copy")
                                    .px(px(8.))
                                    .py(px(3.))
                                    .rounded(px(radii.control))
                                    .bg(rgb(t.accent))
                                    .cursor_pointer()
                                    .text_size(px(11.))
                                    .text_color(rgb(t.on_accent))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            url_copy.clone(),
                                        ));
                                        s.transfer_ui.web_drop_copied = true;
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                    .child(if copied {
                                        l10n("已复制", "已複製", "Copied", "コピー済み")
                                    } else {
                                        l10n("复制链接", "複製連結", "Copy", "コピー")
                                    }),
                            ),
                    )
                    .when_some(stats_text, |d, st| {
                        d.child(div().text_size(px(11.)).text_color(rgb(t.muted)).child(st))
                    })
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("web-drop-stop")
                                    .px(px(12.))
                                    .py(px(6.))
                                    .rounded(px(radii.control))
                                    .bg(rgba((0xef4444 << 8) | 0x1a))
                                    .cursor_pointer()
                                    .text_size(px(12.))
                                    .text_color(rgb(0xef4444))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        if let Some(svc) = &s.transfer_ui.service {
                                            svc.stop_web_drop();
                                        }
                                        s.transfer_ui.web_drop_modal_open = false;
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                    .child(l10n("停止网页共享", "停止網頁共享", "Stop Sharing", "共有を停止")),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_add_server_modal(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(modal) = &self.transfer_ui.server_modal else {
            return div().into_any_element();
        };
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let is_dav = modal.kind == ServerModalKind::WebDav;
        let label_inp = modal.label.clone();
        let host_inp = modal.url_or_host.clone();
        let port_inp = modal.port.clone();
        let user_inp = modal.username.clone();
        let secret_inp = modal.password_or_key.clone();
        let dir_inp = modal.remote_dir.clone();
        let allow_http = modal.allow_insecure_http;
        let allow_self = modal.allow_self_signed_tls;
        let err = modal.error.clone();

        div()
            .id("add-server-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000048))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, _, cx| {
                s.transfer_ui.server_modal = None;
                cx.notify();
            }))
            .child(
                div()
                    .id("add-server-modal")
                    .w(px(430.))
                    .p(px(18.))
                    .rounded(px(radii.surface))
                    .border_1()
                    .border_color(rgb(ui_style::blend(t.border, t.panel, 0.7)))
                    .bg(ui_style::surface(&t, t.canvas))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(t.text))
                                    .child(fm_settings::localization::tr("连接远程服务器")),
                            )
                            .child(
                                div()
                                    .id("add-server-close")
                                    .size(px(24.))
                                    .rounded(px(radii.control))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.transfer_ui.server_modal = None;
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                    .child(ui_style::glyph(Glyph::Close, 11., t.muted)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(
                                div()
                                    .id("srv-kind-dav")
                                    .flex_1()
                                    .py(px(6.))
                                    .rounded(px(radii.control))
                                    .text_center()
                                    .cursor_pointer()
                                    .bg(if is_dav {
                                        Hsla::from(rgb(t.accent))
                                    } else {
                                        ui_style::surface(&t, t.panel)
                                    })
                                    .text_size(px(12.))
                                    .text_color(rgb(if is_dav { t.on_accent } else { t.text }))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.open_add_server_modal(ServerModalKind::WebDav, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child("WebDAV (NAS / Alist / 网盘)"),
                            )
                            .child(
                                div()
                                    .id("srv-kind-sftp")
                                    .flex_1()
                                    .py(px(6.))
                                    .rounded(px(radii.control))
                                    .text_center()
                                    .cursor_pointer()
                                    .bg(if !is_dav {
                                        Hsla::from(rgb(t.accent))
                                    } else {
                                        ui_style::surface(&t, t.panel)
                                    })
                                    .text_size(px(12.))
                                    .text_color(rgb(if !is_dav { t.on_accent } else { t.text }))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.open_add_server_modal(ServerModalKind::Sftp, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child("SFTP (SSH 服务器)"),
                            ),
                    )
                    .child(self.modal_field("名称", label_inp, &t))
                    .child(self.modal_field(
                        if is_dav { "WebDAV 地址 (URL)" } else { "主机名 / IP" },
                        host_inp,
                        &t,
                    ))
                    .when(!is_dav, |d| d.child(self.modal_field("端口", port_inp, &t)))
                    .child(self.modal_field("用户名", user_inp, &t))
                    .child(self.modal_field(
                        if is_dav {
                            "密码（使用 Windows DPAPI 加密存储）"
                        } else {
                            "SSH 私钥路径（可选，留空走 ssh-agent）"
                        },
                        secret_inp,
                        &t,
                    ))
                    .when(!is_dav, |d| d.child(self.modal_field("默认远端目录", dir_inp, &t)))
                    .when(is_dav, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .id("srv-allow-http")
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .text_color(rgb(t.muted))
                                        .on_click(cx.listener(|s, _, _, cx| {
                                            if let Some(m) = &mut s.transfer_ui.server_modal {
                                                m.allow_insecure_http = !m.allow_insecure_http;
                                            }
                                            cx.notify();
                                            cx.stop_propagation();
                                        }))
                                        .child(if allow_http { "☑" } else { "☐" })
                                        .child("允许明文 HTTP 连接（仅建议在受信任局域网使用）"),
                                )
                                .child(
                                    div()
                                        .id("srv-allow-self-tls")
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .text_color(rgb(t.muted))
                                        .on_click(cx.listener(|s, _, _, cx| {
                                            if let Some(m) = &mut s.transfer_ui.server_modal {
                                                m.allow_self_signed_tls = !m.allow_self_signed_tls;
                                            }
                                            cx.notify();
                                            cx.stop_propagation();
                                        }))
                                        .child(if allow_self { "☑" } else { "☐" })
                                        .child("信任自签名 HTTPS 证书（适用于家庭 NAS）"),
                                ),
                        )
                    })
                    .when_some(err, |d, msg| {
                        d.child(div().text_size(px(11.5)).text_color(rgb(0xef4444)).child(msg))
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .pt(px(4.))
                            .child(
                                div()
                                    .id("srv-cancel")
                                    .px(px(12.))
                                    .py(px(6.))
                                    .rounded(px(radii.control))
                                    .cursor_pointer()
                                    .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                    .text_size(px(12.))
                                    .text_color(rgb(t.muted))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.transfer_ui.server_modal = None;
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                    .child(l10n("取消", "取消", "Cancel", "キャンセル")),
                            )
                            .child(
                                div()
                                    .id("srv-save")
                                    .px(px(14.))
                                    .py(px(6.))
                                    .rounded(px(radii.control))
                                    .bg(rgb(t.accent))
                                    .cursor_pointer()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(t.on_accent))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.save_server_modal(cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(l10n("保存并连接", "儲存並連線", "Save & Connect", "保存して接続")),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn modal_field(
        &self,
        label: &'static str,
        inp: Entity<crate::input::Input>,
        t: &fm_contracts::ThemeSnapshot,
    ) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(div().text_size(px(11.5)).text_color(rgb(t.muted)).child(label))
            .child(div().w_full().h(px(30.)).child(inp))
            .into_any_element()
    }

    fn render_flyout_toast(&self, msg: String, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        div()
            .absolute()
            .bottom(px(36.))
            .left(px(240.))
            .px(px(12.))
            .py(px(7.))
            .rounded(px(radii.control))
            .border_1()
            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.7)))
            .bg(ui_style::surface(&t, t.canvas))
            .shadow_md()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(ui_style::glyph(Glyph::Share, 12., t.accent))
            .child(div().text_size(px(12.)).text_color(rgb(t.text)).child(msg))
            .into_any_element()
    }
}
