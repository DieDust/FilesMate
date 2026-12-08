//! Right Remote Device Drawer — docks cleanly at the right edge without breaking 1/2/3/4 split panes!
//! Supports FM-Link QUIC (real-time dual-PC browse/mkdir/rename/recycle/copy/preview), WebDAV, and SFTP.

use super::{RemoteInlineAction, l10n, permission_label};
use crate::{Browser, FileDrag, ui_catalog::Glyph, ui_style};
use fm_transfer::{RemoteRootKind, format_bytes};
use gpui::{prelude::*, *};

impl Browser {
    pub(crate) fn render_remote_drawer_or_inspector(
        &mut self,
        inspector: Option<AnyElement>,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.transfer_ui.remote_drawer.open
            || self.is_picker()
            || !self.preferences.read(cx).prefs.transfer.enabled
        {
            return inspector;
        }
        Some(self.render_remote_drawer_panel(inspector.is_some(), cx))
    }

    fn render_remote_drawer_panel(
        &mut self,
        has_inspector_behind: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let dark = t.skin == fm_contracts::Skin::Dark;
        let accent_bar_color = if dark { 0x38bdf8 } else { 0x0284c7 };

        let rd = &self.transfer_ui.remote_drawer;
        let width = if rd.expanded_wide { 560. } else { 384. };
        let title = rd.title.clone();
        let proto = rd.protocol_badge.clone();
        let perm = rd.permission;
        let roots = rd.roots.clone();
        let current_root_id = rd.current_root_id.clone();
        let current_rel_path = rd.current_rel_path.clone();
        let selected_rel = rd.selected_rel.clone();
        let loading = rd.loading;
        let error = rd.error.clone();
        let needs_pairing = rd.needs_pairing;
        let pairing_busy = rd.pairing_busy;
        let pairing_status = rd.pairing_status.clone();
        let inline_action = rd.inline_action.clone();
        let preview = rd.preview.clone();
        let filter_query = rd.filter_input.read(cx).buffer.text.trim().to_lowercase();
        let entries: Vec<_> = rd
            .entries
            .iter()
            .filter(|e| filter_query.is_empty() || e.name.to_lowercase().contains(&filter_query))
            .cloned()
            .collect();
        let can_back = rd.history_pos > 0;
        let can_fwd = rd.history_pos + 1 < rd.history.len();
        let can_up = !current_rel_path.trim_matches('/').is_empty();
        let filter_input = rd.filter_input.clone();
        let inline_input = rd.inline_input.clone();

        // Top header bar with Transmit-style cyan/blue remote identity strip
        let header = div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.55)))
            .bg(ui_style::surface(&t, t.panel))
            .child(div().w_full().h(px(2.5)).bg(rgb(accent_bar_color)))
            .child(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(ui_style::glyph(Glyph::Devices, 14., accent_bar_color))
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
                                    .child(title),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(10.5))
                                    .text_color(rgb(t.muted))
                                    .child(format!("{proto} · {}", permission_label(perm))),
                            ),
                    )
                    .child(
                        div()
                            .id("remote-drawer-wide")
                            .size(px(24.))
                            .rounded(px(radii.control))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.transfer_ui.remote_drawer.expanded_wide =
                                    !s.transfer_ui.remote_drawer.expanded_wide;
                                cx.notify();
                                cx.stop_propagation();
                            }))
                            .child(ui_style::glyph(
                                if rd.expanded_wide {
                                    Glyph::ClosePane
                                } else {
                                    Glyph::OpenPane
                                },
                                12.,
                                t.muted,
                            )),
                    )
                    .child(
                        div()
                            .id("remote-drawer-refresh")
                            .size(px(24.))
                            .rounded(px(radii.control))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.remote_drawer_refresh(cx);
                                cx.stop_propagation();
                            }))
                            .child(ui_style::glyph(Glyph::Refresh, 12., t.muted)),
                    )
                    .child(
                        div()
                            .id("remote-drawer-close")
                            .size(px(24.))
                            .rounded(px(radii.control))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.transfer_ui.remote_drawer.open = false;
                                cx.notify();
                                cx.stop_propagation();
                            }))
                            .child(ui_style::glyph(Glyph::Close, 11.5, t.muted)),
                    ),
            )
            .when(has_inspector_behind, |d| {
                d.child(
                    div()
                        .px(px(10.))
                        .pb(px(6.))
                        .text_size(px(10.5))
                        .text_color(rgb(t.muted))
                        .child(l10n(
                            "关闭此抽屉后自动恢复右侧预览面板 · 左侧分屏保持不变",
                            "關閉此抽屜後自動恢復右側預覽面板 · 左側分割保持不變",
                            "Close drawer to return to preview · split panes untouched",
                            "閉じるとプレビューへ戻ります・分割ペインは維持",
                        )),
                )
            });

        // Root pills strip (reflects host Blacklist/Whitelist policy!)
        let root_strip = (!roots.is_empty()).then(|| {
            div()
                .w_full()
                .flex_none()
                .px(px(10.))
                .py(px(6.))
                .border_b_1()
                .border_color(rgb(ui_style::blend(t.border, t.panel, 0.45)))
                .flex()
                .flex_wrap()
                .gap(px(5.))
                .children(roots.into_iter().enumerate().map(|(idx, root)| {
                    let is_active = root.id == current_root_id;
                    let rid = root.id.clone();
                    let icon = match root.kind {
                        RemoteRootKind::Inbox => Glyph::Download,
                        RemoteRootKind::ActiveFolder => Glyph::Open,
                        RemoteRootKind::Drive => Glyph::Devices,
                        RemoteRootKind::WebDav | RemoteRootKind::Sftp => Glyph::Globe,
                        RemoteRootKind::Folder => Glyph::Folder,
                    };
                    div()
                        .id(("remote-root-pill", idx))
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(radii.control))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(11.5))
                        .bg(if is_active {
                            Hsla::from(rgba((accent_bar_color << 8) | 0x26))
                        } else {
                            ui_style::surface(&t, t.hover)
                        })
                        .text_color(rgb(if is_active { accent_bar_color } else { t.text }))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.remote_drawer_navigate(rid.clone(), String::new(), true, cx);
                            cx.stop_propagation();
                        }))
                        .child(ui_style::glyph(icon, 11., if is_active { accent_bar_color } else { t.muted }))
                        .child(root.label)
                }))
        });

        // Navigation + Action toolbar
        let has_source = self.transfer_ui.remote_drawer.source.is_some();
        let toolbar = (has_source && !needs_pairing).then(|| {
            let has_sel = selected_rel.is_some();
            let path_display = if current_rel_path.is_empty() {
                "/".to_owned()
            } else {
                format!("/{current_rel_path}")
            };
            div()
                .w_full()
                .flex_none()
                .px(px(8.))
                .py(px(6.))
                .border_b_1()
                .border_color(rgb(ui_style::blend(t.border, t.panel, 0.45)))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(
                            div()
                                .id("remote-nav-back")
                                .size(px(24.))
                                .rounded(px(radii.control))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(can_back, |d| {
                                    d.cursor_pointer()
                                        .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                        .on_click(cx.listener(|s, _, _, cx| {
                                            s.remote_drawer_history(false, cx);
                                            cx.stop_propagation();
                                        }))
                                })
                                .child(ui_style::glyph(
                                    Glyph::Back,
                                    11.5,
                                    if can_back { t.text } else { t.muted },
                                )),
                        )
                        .child(
                            div()
                                .id("remote-nav-fwd")
                                .size(px(24.))
                                .rounded(px(radii.control))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(can_fwd, |d| {
                                    d.cursor_pointer()
                                        .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                        .on_click(cx.listener(|s, _, _, cx| {
                                            s.remote_drawer_history(true, cx);
                                            cx.stop_propagation();
                                        }))
                                })
                                .child(ui_style::glyph(
                                    Glyph::Forward,
                                    11.5,
                                    if can_fwd { t.text } else { t.muted },
                                )),
                        )
                        .child(
                            div()
                                .id("remote-nav-up")
                                .size(px(24.))
                                .rounded(px(radii.control))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(can_up, |d| {
                                    d.cursor_pointer()
                                        .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                        .on_click(cx.listener(|s, _, _, cx| {
                                            s.remote_drawer_up(cx);
                                            cx.stop_propagation();
                                        }))
                                })
                                .child(ui_style::glyph(
                                    Glyph::Up,
                                    11.5,
                                    if can_up { t.text } else { t.muted },
                                )),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(px(7.))
                                .py(px(3.))
                                .rounded(px(radii.control))
                                .bg(ui_style::surface(&t, t.canvas))
                                .text_size(px(11.5))
                                .text_color(rgb(t.muted))
                                .truncate()
                                .child(path_display),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(4.))
                        .child(self.remote_action_pill(
                            "remote-act-upload",
                            Glyph::Upload,
                            l10n("上传选中", "上傳選取", "Upload", "送信"),
                            perm.can_write(),
                            &t,
                            |s, cx| {
                                let paths = s.selected_local_paths_for_transfer();
                                s.remote_drawer_upload_local_paths(paths, cx);
                            },
                            cx,
                        ))
                        .child(self.remote_action_pill(
                            "remote-act-download",
                            Glyph::Download,
                            l10n("下载", "下載", "Download", "取得"),
                            has_sel,
                            &t,
                            |s, cx| s.remote_drawer_download_selected(cx),
                            cx,
                        ))
                        .child(self.remote_action_pill(
                            "remote-act-preview",
                            Glyph::Preview,
                            l10n("预览", "預覽", "Preview", "プレビュー"),
                            has_sel,
                            &t,
                            |s, cx| s.remote_drawer_preview_selected(cx),
                            cx,
                        ))
                        .child(self.remote_action_pill(
                            "remote-act-mkdir",
                            Glyph::NewFolder,
                            l10n("新建", "新增", "New", "新規"),
                            perm.can_write(),
                            &t,
                            |s, cx| {
                                s.transfer_ui.remote_drawer.inline_action =
                                    Some(RemoteInlineAction::NewFolder);
                                s.transfer_ui
                                    .remote_drawer
                                    .inline_input
                                    .update(cx, |i, cx| {
                                        i.buffer.text = "新建文件夹".into();
                                        i.buffer.selection = 0..i.buffer.text.len();
                                        i.buffer.anchor = 0;
                                        cx.notify();
                                    });
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(self.remote_action_pill(
                            "remote-act-rename",
                            Glyph::Rename,
                            l10n("重命名", "重新命名", "Rename", "名前変更"),
                            has_sel && perm.can_write(),
                            &t,
                            |s, cx| {
                                if let Some(sel) = s.transfer_ui.remote_drawer.selected_rel.clone()
                                    && let Some(entry) = s
                                        .transfer_ui
                                        .remote_drawer
                                        .entries
                                        .iter()
                                        .find(|e| e.rel_path == sel)
                                {
                                    let orig = entry.name.clone();
                                    s.transfer_ui.remote_drawer.inline_action =
                                        Some(RemoteInlineAction::Rename {
                                            rel_path: sel,
                                            original: orig.clone(),
                                        });
                                    s.transfer_ui
                                        .remote_drawer
                                        .inline_input
                                        .update(cx, |i, cx| {
                                            i.buffer.text = orig;
                                            i.buffer.selection = 0..i.buffer.text.len();
                                            i.buffer.anchor = 0;
                                            cx.notify();
                                        });
                                    cx.notify();
                                }
                            },
                            cx,
                        ))
                        .child(self.remote_action_pill(
                            "remote-act-recycle",
                            Glyph::Recycle,
                            l10n("删除", "刪除", "Delete", "削除"),
                            has_sel && perm.can_recycle(),
                            &t,
                            |s, cx| s.remote_drawer_recycle_selected(cx),
                            cx,
                        )),
                )
                .child(div().w_full().h(px(28.)).child(filter_input))
        });

        // Inline mkdir / rename editor bar
        let inline_bar = inline_action.map(|act| {
            let label = match act {
                RemoteInlineAction::NewFolder => l10n("新建文件夹名称：", "新增資料夾名稱：", "New folder:", "新規フォルダー:"),
                RemoteInlineAction::Rename { .. } => l10n("重命名为：", "重新命名為：", "Rename to:", "新しい名前:"),
            };
            div()
                .w_full()
                .flex_none()
                .px(px(10.))
                .py(px(6.))
                .bg(rgba((accent_bar_color << 8) | 0x16))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().text_size(px(11.5)).text_color(rgb(t.text)).child(label))
                .child(div().flex_1().min_w_0().h(px(26.)).child(inline_input))
                .child(
                    div()
                        .id("remote-inline-ok")
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(radii.control))
                        .bg(rgb(t.accent))
                        .text_size(px(11.5))
                        .text_color(rgb(t.on_accent))
                        .cursor_pointer()
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.remote_drawer_commit_inline(cx);
                            cx.stop_propagation();
                        }))
                        .child(l10n("确定", "確定", "OK", "確定")),
                )
                .child(
                    div()
                        .id("remote-inline-cancel")
                        .px(px(6.))
                        .py(px(4.))
                        .rounded(px(radii.control))
                        .cursor_pointer()
                        .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                        .text_size(px(11.5))
                        .text_color(rgb(t.muted))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.transfer_ui.remote_drawer.inline_action = None;
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child(l10n("取消", "取消", "Cancel", "キャンセル")),
                )
        });

        // Main body: Launcher (no device selected yet) OR Pairing gate OR File list
        let body: AnyElement = if !has_source {
            let peers = self.transfer_ui.snapshot.peers.clone();
            let davs = self.preferences.read(cx).prefs.transfer.webdav_servers.clone();
            let sftps = self.preferences.read(cx).prefs.transfer.sftp_servers.clone();
            let mut choices: Vec<AnyElement> = Vec::new();
            for (idx, peer) in peers.iter().enumerate() {
                if !peer.supports_fmlink() {
                    continue;
                }
                let pid = peer.id.clone();
                choices.push(
                    div()
                        .id(("drawer-pick-peer", idx))
                        .w_full()
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(px(radii.control))
                        .border_1()
                        .border_color(rgb(ui_style::blend(t.border, t.panel, 0.56)))
                        .bg(ui_style::surface(&t, t.panel))
                        .cursor_pointer()
                        .hover(|d| d.border_color(rgb(accent_bar_color)))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.open_remote_peer(pid.clone(), cx);
                            cx.stop_propagation();
                        }))
                        .child(ui_style::glyph(Glyph::DesktopPc, 14., 0x10b981))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(t.text))
                                .child(peer.alias.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(rgb(t.muted))
                                .child(peer.ip.clone()),
                        )
                        .into_any_element(),
                );
            }
            for (idx, srv) in davs.iter().enumerate() {
                let sid = srv.id.clone();
                choices.push(
                    div()
                        .id(("drawer-pick-dav", idx))
                        .w_full()
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(px(radii.control))
                        .border_1()
                        .border_color(rgb(ui_style::blend(t.border, t.panel, 0.56)))
                        .bg(ui_style::surface(&t, t.panel))
                        .cursor_pointer()
                        .hover(|d| d.border_color(rgb(accent_bar_color)))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.open_remote_webdav(sid.clone(), cx);
                            cx.stop_propagation();
                        }))
                        .child(ui_style::glyph(Glyph::Globe, 14., 0x3b82f6))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(rgb(t.text))
                                .child(srv.label.clone()),
                        )
                        .child(div().text_size(px(10.5)).text_color(rgb(0x3b82f6)).child("WebDAV"))
                        .into_any_element(),
                );
            }
            for (idx, srv) in sftps.iter().enumerate() {
                let sid = srv.id.clone();
                choices.push(
                    div()
                        .id(("drawer-pick-sftp", idx))
                        .w_full()
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(px(radii.control))
                        .border_1()
                        .border_color(rgb(ui_style::blend(t.border, t.panel, 0.56)))
                        .bg(ui_style::surface(&t, t.panel))
                        .cursor_pointer()
                        .hover(|d| d.border_color(rgb(accent_bar_color)))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.open_remote_sftp(sid.clone(), cx);
                            cx.stop_propagation();
                        }))
                        .child(ui_style::glyph(Glyph::Globe, 14., 0x8b5cf6))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(rgb(t.text))
                                .child(srv.label.clone()),
                        )
                        .child(div().text_size(px(10.5)).text_color(rgb(0x8b5cf6)).child("SFTP"))
                        .into_any_element(),
                );
            }
            div()
                .flex_1()
                .w_full()
                .p(px(18.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .child(
                    div()
                        .size(px(44.))
                        .rounded(px(12.))
                        .bg(rgba((accent_bar_color << 8) | 0x1c))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(ui_style::glyph(Glyph::OpenPane, 20., accent_bar_color)),
                )
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(t.text))
                        .child("选择要实时浏览的远端设备"),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(px(11.5))
                        .text_color(rgb(t.muted))
                        .child("远端文件会固定在右侧抽屉内，不干扰左侧本地分屏；支持双向拖拽复制、新建、重命名与预览。"),
                )
                .children(choices)
                .child(
                    div()
                        .pt(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .id("drawer-launch-hub")
                                .px(px(12.))
                                .py(px(6.))
                                .rounded(px(radii.control))
                                .bg(rgb(t.accent))
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(t.on_accent))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.open_transfer_hub_window(Vec::new(), super::HubTab::Send, cx);
                                    cx.stop_propagation();
                                }))
                                .child("打开快传添加 IP"),
                        )
                        .child(
                            div()
                                .id("drawer-launch-srv")
                                .px(px(12.))
                                .py(px(6.))
                                .rounded(px(radii.control))
                                .border_1()
                                .border_color(rgb(ui_style::blend(t.border, t.panel, 0.56)))
                                .bg(ui_style::surface(&t, t.panel))
                                .cursor_pointer()
                                .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                .text_size(px(11.5))
                                .text_color(rgb(t.text))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.open_transfer_hub_window(Vec::new(), super::HubTab::Servers, cx);
                                    cx.stop_propagation();
                                }))
                                .child("连接 WebDAV / SFTP"),
                        ),
                )
                .into_any_element()
        } else if needs_pairing {
            div()
                .flex_1()
                .w_full()
                .p(px(20.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .child(
                    div()
                        .size(px(48.))
                        .rounded(px(14.))
                        .bg(rgba((accent_bar_color << 8) | 0x22))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(ui_style::glyph(Glyph::Shield, 24., accent_bar_color)),
                )
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(t.text))
                        .child(l10n(
                            "需要首次安全配对",
                            "需要首次安全配對",
                            "First-time Pairing Required",
                            "初回ペアリングが必要です",
                        )),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(px(12.))
                        .text_color(rgb(t.muted))
                        .child(l10n(
                            "点击下方按钮向对方电脑发送配对请求，对方确认后即可实时浏览、双向复制及管理共享目录。",
                            "點擊下方按鈕向對方電腦傳送配對要求，對方確認後即可即時瀏覽、雙向複製及管理共享目錄。",
                            "Send a pairing request to this peer. Once approved, you can live-browse and transfer files.",
                            "相手 PC へペアリング要求を送信します。承認後、リアルタイム閲覧と送受信が可能になります。",
                        )),
                )
                .when_some(pairing_status, |d, msg| {
                    d.child(
                        div()
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(radii.control))
                            .bg(rgba((accent_bar_color << 8) | 0x1a))
                            .text_size(px(11.5))
                            .text_color(rgb(accent_bar_color))
                            .child(msg),
                    )
                })
                .when_some(error.clone(), |d, err| {
                    d.child(
                        div()
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(radii.control))
                            .bg(rgba((0xef4444 << 8) | 0x1c))
                            .text_size(px(11.5))
                            .text_color(rgb(0xef4444))
                            .child(err),
                    )
                })
                .child(
                    div()
                        .id("remote-drawer-start-pair")
                        .px(px(16.))
                        .py(px(8.))
                        .rounded(px(radii.control))
                        .bg(rgb(t.accent))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(t.on_accent))
                        .when(!pairing_busy, |d| {
                            d.cursor_pointer()
                                .hover(|d| d.opacity(0.92))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.remote_drawer_request_pairing(cx);
                                    cx.stop_propagation();
                                }))
                        })
                        .child(if pairing_busy {
                            l10n("等待对方确认...", "等待對方確認...", "Waiting for approval...", "承認待ち...")
                        } else {
                            l10n("发起安全配对请求", "發起安全配對要求", "Request Pairing", "ペアリングを要求")
                        }),
                )
                .into_any_element()
        } else {
            let list_rows = entries.into_iter().enumerate().map(|(idx, entry)| {
                let is_sel = selected_rel.as_deref() == Some(entry.rel_path.as_str());
                let rel_click = entry.rel_path.clone();
                let rel_dbl = entry.rel_path.clone();
                let is_dir = entry.is_dir;
                let rid = current_root_id.clone();
                let glyph = if is_dir {
                    Glyph::Folder
                } else {
                    Glyph::Document
                };
                let icon_color = if is_dir { 0xf59e0b } else { t.muted };
                div()
                    .id(("remote-entry-row", idx))
                    .w_full()
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(radii.control))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .when(is_sel, |d| d.bg(ui_style::surface(&t, t.selected)))
                    .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                    .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                        s.transfer_ui.remote_drawer.selected_rel = Some(rel_click.clone());
                        if e.click_count() >= 2 {
                            if is_dir {
                                s.remote_drawer_navigate(rid.clone(), rel_dbl.clone(), true, cx);
                            } else {
                                s.remote_drawer_preview_selected(cx);
                            }
                        } else {
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }))
                    .child(ui_style::glyph(glyph, 14., icon_color))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.5))
                            .text_color(rgb(t.text))
                            .child(entry.name),
                    )
                    .when(!is_dir, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(px(11.))
                                .text_color(rgb(t.muted))
                                .child(format_bytes(entry.size)),
                        )
                    })
            });

            div()
                .id("remote-drawer-list")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .p(px(6.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .when_some(error, |d, err| {
                    d.child(
                        div()
                            .mb(px(6.))
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(radii.control))
                            .bg(rgba((0xef4444 << 8) | 0x1a))
                            .text_size(px(11.5))
                            .text_color(rgb(0xef4444))
                            .child(err),
                    )
                })
                .when(loading, |d| {
                    d.child(
                        div()
                            .px(px(10.))
                            .py(px(12.))
                            .text_size(px(12.))
                            .text_color(rgb(t.muted))
                            .child(l10n("正在加载远端目录...", "正在載入遠端目錄...", "Loading remote folder...", "読み込み中...")),
                    )
                })
                .children(list_rows)
                .into_any_element()
        };

        // Optional inline Streaming Quick Preview card
        let preview_card = preview.map(|pv| {
            div()
                .w_full()
                .max_h(px(210.))
                .flex_none()
                .border_t_1()
                .border_color(rgb(ui_style::blend(t.border, t.panel, 0.55)))
                .bg(ui_style::surface(&t, t.canvas))
                .p(px(10.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(t.text))
                                .child(format!("{} · {}", pv.file_name, format_bytes(pv.size))),
                        )
                        .child(
                            div()
                                .id("remote-preview-close")
                                .size(px(20.))
                                .rounded(px(radii.control))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.transfer_ui.remote_drawer.preview = None;
                                    cx.notify();
                                    cx.stop_propagation();
                                }))
                                .child(ui_style::glyph(Glyph::Close, 10., t.muted)),
                        ),
                )
                .child(
                    div()
                        .id("remote-preview-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .text_size(px(11.5))
                        .text_color(rgb(if pv.error.is_some() { 0xef4444 } else { t.muted }))
                        .child(if pv.loading {
                            l10n("流式拉取预览中...", "串流擷取預覽中...", "Streaming preview...", "プレビュー取得中...").to_owned()
                        } else if let Some(err) = pv.error {
                            err
                        } else {
                            pv.text_preview.unwrap_or_default()
                        }),
                )
        });

        let footer = div()
            .w_full()
            .flex_none()
            .px(px(10.))
            .py(px(6.))
            .border_t_1()
            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.5)))
            .bg(ui_style::surface(&t, t.panel))
            .text_size(px(10.5))
            .text_color(rgb(t.muted))
            .child(l10n(
                "拖入本地文件默认复制 · 远端删除默认移入对方回收站",
                "拖入本機檔案預設複製 · 遠端刪除預設移至對方回收筒",
                "Drop files to copy · Remote delete moves to peer Recycle Bin",
                "ドロップでコピー転送・リモート削除は相手のごみ箱へ移動",
            ));

        div()
            .id("remote-device-drawer")
            .w(px(width))
            .h_full()
            .min_h_0()
            .flex_none()
            .flex()
            .flex_col()
            .bg(ui_style::surface(&t, t.sidebar))
            .border_l_1()
            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.6)))
            .on_drop(cx.listener(|s, _drag: &FileDrag, _, cx| {
                let paths = s.selected_local_paths_for_transfer();
                s.remote_drawer_upload_local_paths(paths, cx);
                cx.stop_propagation();
            }))
            .child(header)
            .children(root_strip)
            .children(toolbar)
            .children(inline_bar)
            .child(body)
            .children(preview_card)
            .child(footer)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn remote_action_pill(
        &self,
        id: &'static str,
        glyph: Glyph,
        label: &'static str,
        enabled: bool,
        t: &fm_contracts::ThemeSnapshot,
        run: fn(&mut Browser, &mut Context<Browser>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .px(px(7.))
            .py(px(3.5))
            .rounded(px(ui_style::CornerRadii::new(t).control))
            .bg(ui_style::surface(t, t.panel))
            .border_1()
            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.5)))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(11.))
            .text_color(rgb(if enabled { t.text } else { t.muted }))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|d| d.bg(ui_style::surface(t, t.hover)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        run(s, cx);
                        cx.stop_propagation();
                    }))
            })
            .when(!enabled, |d| d.opacity(0.48))
            .child(ui_style::glyph(glyph, 11., if enabled { t.accent } else { t.muted }))
            .child(label)
            .into_any_element()
    }
}
