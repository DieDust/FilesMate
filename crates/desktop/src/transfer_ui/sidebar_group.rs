//! Left Sidebar "附近与远程" (Group::Devices) section with drag-to-send & quick remote browsing.

use super::{ServerModalKind, device_glyph, l10n};
use crate::{Browser, FileDrag, chrome_ui as chrome, semantic, ui_catalog::Glyph, ui_style};
use fm_settings::sidebar::Group;
use fm_transfer::ProtocolKind;
use gpui::{prelude::*, *};

impl Browser {
    pub(crate) fn render_devices_sidebar(
        &mut self,
        density: chrome::Density,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let compact = !density.sidebar_labels();
        let collapsed = self.sidebar_collapsed(Group::Devices, cx);
        let scanning = self.transfer_ui.snapshot.scanning;

        let add_btn = (!compact).then(|| {
            let add_tip = l10n(
                "连接 WebDAV / SFTP 服务器",
                "連線 WebDAV / SFTP 伺服器",
                "Connect WebDAV / SFTP server",
                "WebDAV / SFTP サーバーへ接続",
            );
            let t_add = t.clone();
            div()
                .id("sidebar-devices-add-server")
                .size(px(chrome::metrics(&t).control_height))
                .rounded(px(ui_style::CornerRadii::new(&t).control))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|d| d.bg(ui_style::role_surface(&t, ui_style::SurfaceRole::ControlHover)))
                .tooltip(move |_, cx| {
                    cx.new(|_| ui_style::Hint {
                        text: add_tip.into(),
                        theme: t_add.clone(),
                    })
                    .into()
                })
                .on_click(cx.listener(|s, _, _, cx| {
                    s.open_add_server_modal(ServerModalKind::WebDav, cx);
                    cx.stop_propagation();
                }))
                .child(ui_style::glyph(Glyph::Add, 12., t.muted))
                .into_any_element()
        });

        let heading_row = self.sidebar_group_heading(
            Group::Devices,
            fm_settings::localization::tr("附近与远程"),
            chrome::Icon::Shared(Glyph::Devices),
            add_btn,
            density,
            frame,
            cx,
        );

        let mut rows: Vec<AnyElement> = Vec::new();
        if !collapsed {
            let peers = self.transfer_ui.snapshot.peers.clone();
            let active_remote_source = self.transfer_ui.remote_drawer.source.clone();
            let drawer_open = self.transfer_ui.remote_drawer.open;

            for (idx, peer) in peers.iter().enumerate() {
                let peer_id = peer.id.clone();
                let peer_id_drop = peer.id.clone();
                let selected = drawer_open
                    && active_remote_source
                        == Some(fm_transfer::RemoteSource::FmLink {
                            peer_id: peer.id.clone(),
                        });
                let dot_color = if !peer.online {
                    t.muted
                } else if peer.protocol == ProtocolKind::FilesMateLan {
                    0x10b981
                } else {
                    0xf59e0b
                };
                let badge = if peer.protocol == ProtocolKind::FilesMateLan {
                    "FM"
                } else {
                    "LS"
                };
                let icon = div()
                    .relative()
                    .size(px(16.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui_style::glyph(
                        device_glyph(peer.device_kind, peer.protocol),
                        13.,
                        if selected { t.accent } else { t.text },
                    ))
                    .child(
                        div()
                            .absolute()
                            .right(px(-1.))
                            .bottom(px(-1.))
                            .size(px(6.))
                            .rounded(px(999.))
                            .bg(rgb(dot_color)),
                    );

                let peer_id_sem = peer.id.clone();
                let peer_label = peer.alias.clone();
                let row_el = div()
                    .id(("sidebar-peer", idx))
                    .w_full()
                    .h(px(chrome::sidebar_tool_height(&t)))
                    .px(px(if compact { 4. } else { 8. }))
                    .rounded(px(ui_style::CornerRadii::new(&t).control))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(ui_style::surface(&t, t.selected)))
                    .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                    .child(icon)
                    .when(!compact, |d| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(t.font_size - 0.5))
                                .text_color(rgb(if peer.online { t.text } else { t.muted }))
                                .child(peer.alias.clone()),
                        )
                        .child(
                            div()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(rgba(((if peer.protocol == ProtocolKind::FilesMateLan {
                                    0x10b981
                                } else {
                                    0xf59e0b
                                }) << 8)
                                    | 0x22))
                                .text_size(px(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(dot_color))
                                .child(badge),
                        )
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.open_remote_peer(peer_id.clone(), cx);
                        cx.stop_propagation();
                    }))
                    .on_drop(cx.listener(move |s, _drag: &FileDrag, _, cx| {
                        let paths = s.selected_local_paths_for_transfer();
                        s.send_paths_to_peer(peer_id_drop.clone(), paths, None, cx);
                        cx.stop_propagation();
                    }));
                rows.push(
                    semantic::element(
                        row_el,
                        62490 + idx as u64,
                        1,
                        fm_platform_windows::accessibility::Role::Button,
                        peer_label,
                        Some(semantic::Route::Button {
                            key: "sidebar-peer",
                            run: std::rc::Rc::new(move |s, cx| {
                                s.open_remote_peer(peer_id_sem.clone(), cx);
                            }),
                        }),
                        None,
                        frame,
                    )
                    .into_any_element(),
                );
            }

            // Saved WebDAV servers
            let webdavs = self.preferences.read(cx).prefs.transfer.webdav_servers.clone();
            for (idx, srv) in webdavs.iter().enumerate() {
                let sid = srv.id.clone();
                let selected = drawer_open
                    && active_remote_source
                        == Some(fm_transfer::RemoteSource::WebDav {
                            server_id: srv.id.clone(),
                        });
                rows.push(
                    div()
                        .id(("sidebar-webdav", idx))
                        .w_full()
                        .h(px(chrome::sidebar_tool_height(&t)))
                        .px(px(if compact { 4. } else { 8. }))
                        .rounded(px(ui_style::CornerRadii::new(&t).control))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .cursor_pointer()
                        .when(selected, |d| d.bg(ui_style::surface(&t, t.selected)))
                        .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                        .child(ui_style::glyph(
                            Glyph::Globe,
                            13.,
                            if selected { t.accent } else { 0x3b82f6 },
                        ))
                        .when(!compact, |d| {
                            d.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(t.font_size - 0.5))
                                    .text_color(rgb(t.text))
                                    .child(srv.label.clone()),
                            )
                            .child(
                                div()
                                    .px(px(5.))
                                    .py(px(1.))
                                    .rounded(px(4.))
                                    .bg(rgba((0x3b82f6 << 8) | 0x20))
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0x3b82f6))
                                    .child("DAV"),
                            )
                        })
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.open_remote_webdav(sid.clone(), cx);
                            cx.stop_propagation();
                        }))
                        .into_any_element(),
                );
            }

            // Saved SFTP servers
            let sftps = self.preferences.read(cx).prefs.transfer.sftp_servers.clone();
            for (idx, srv) in sftps.iter().enumerate() {
                let sid = srv.id.clone();
                let selected = drawer_open
                    && active_remote_source
                        == Some(fm_transfer::RemoteSource::Sftp {
                            server_id: srv.id.clone(),
                        });
                rows.push(
                    div()
                        .id(("sidebar-sftp", idx))
                        .w_full()
                        .h(px(chrome::sidebar_tool_height(&t)))
                        .px(px(if compact { 4. } else { 8. }))
                        .rounded(px(ui_style::CornerRadii::new(&t).control))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .cursor_pointer()
                        .when(selected, |d| d.bg(ui_style::surface(&t, t.selected)))
                        .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                        .child(ui_style::glyph(
                            Glyph::Globe,
                            13.,
                            if selected { t.accent } else { 0x8b5cf6 },
                        ))
                        .when(!compact, |d| {
                            d.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(t.font_size - 0.5))
                                    .text_color(rgb(t.text))
                                    .child(srv.label.clone()),
                            )
                            .child(
                                div()
                                    .px(px(5.))
                                    .py(px(1.))
                                    .rounded(px(4.))
                                    .bg(rgba((0x8b5cf6 << 8) | 0x20))
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0x8b5cf6))
                                    .child("SFTP"),
                            )
                        })
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.open_remote_sftp(sid.clone(), cx);
                            cx.stop_propagation();
                        }))
                        .into_any_element(),
                );
            }

            // Quick utility entries: Quick Send & QR Web Drop
            if !compact && peers.is_empty() && webdavs.is_empty() && sftps.is_empty() {
                rows.push(
                    div()
                        .px(px(10.))
                        .py(px(2.))
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(rgb(t.muted))
                        .child(if scanning {
                            l10n("正在搜索局域网设备...", "正在搜尋區域網路裝置...", "Scanning LAN...", "LAN を検索中...")
                        } else {
                            l10n(
                                "暂无附近设备",
                                "暫無附近裝置",
                                "No nearby devices",
                                "周辺デバイスなし",
                            )
                        })
                        .into_any_element(),
                );
            }

            let qs_label = fm_settings::localization::tr("快传");
            let qs_btn = div()
                .id("sidebar-devices-quick-send")
                .w_full()
                .h(px(chrome::sidebar_tool_height(&t)))
                .px(px(if compact { 4. } else { 8. }))
                .rounded(px(ui_style::CornerRadii::new(&t).control))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                .child(ui_style::glyph(Glyph::Share, 12.5, t.accent))
                .when(!compact, |d| {
                    d.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.font_size - 0.5))
                            .text_color(rgb(t.text))
                            .child(qs_label),
                    )
                })
                .on_click(cx.listener(|s, _, _, cx| {
                    s.open_quick_send_for_selection(cx);
                    cx.stop_propagation();
                }));
            rows.push(
                semantic::element(
                    qs_btn,
                    62480,
                    1,
                    fm_platform_windows::accessibility::Role::Button,
                    qs_label,
                    Some(semantic::Route::Button {
                        key: "sidebar-quick-send",
                        run: std::rc::Rc::new(|s, cx| s.open_quick_send_for_selection(cx)),
                    }),
                    None,
                    frame,
                )
                .into_any_element(),
            );

            let drawer_label = l10n("远端文件抽屉", "遠端檔案抽屜", "Remote Drawer", "リモートドロワー");
            let drawer_btn = div()
                .id("sidebar-devices-remote-drawer")
                .w_full()
                .h(px(chrome::sidebar_tool_height(&t)))
                .px(px(if compact { 4. } else { 8. }))
                .rounded(px(ui_style::CornerRadii::new(&t).control))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .when(drawer_open, |d| d.bg(ui_style::surface(&t, t.selected)))
                .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                .child(ui_style::glyph(
                    Glyph::OpenPane,
                    12.5,
                    if drawer_open { t.accent } else { t.muted },
                ))
                .when(!compact, |d| {
                    d.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.font_size - 0.5))
                            .text_color(rgb(t.text))
                            .child(drawer_label),
                    )
                })
                .on_click(cx.listener(|s, _, _, cx| {
                    s.open_remote_drawer_launcher(cx);
                    cx.stop_propagation();
                }));
            rows.push(
                semantic::element(
                    drawer_btn,
                    62482,
                    1,
                    fm_platform_windows::accessibility::Role::Button,
                    drawer_label,
                    Some(semantic::Route::Button {
                        key: "sidebar-remote-drawer",
                        run: std::rc::Rc::new(|s, cx| s.open_remote_drawer_launcher(cx)),
                    }),
                    None,
                    frame,
                )
                .into_any_element(),
            );

            let qr_label = fm_settings::localization::tr("扫码网页收发");
            let qr_btn = div()
                .id("sidebar-devices-web-drop")
                .w_full()
                .h(px(chrome::sidebar_tool_height(&t)))
                .px(px(if compact { 4. } else { 8. }))
                .rounded(px(ui_style::CornerRadii::new(&t).control))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                .child(ui_style::glyph(Glyph::QrCode, 12.5, t.muted))
                .when(!compact, |d| {
                    d.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.font_size - 0.5))
                            .text_color(rgb(t.text))
                            .child(qr_label),
                    )
                })
                .on_click(cx.listener(|s, _, _, cx| {
                    s.start_web_drop_for_selection(cx);
                    cx.stop_propagation();
                }));
            rows.push(
                semantic::element(
                    qr_btn,
                    62481,
                    1,
                    fm_platform_windows::accessibility::Role::Button,
                    qr_label,
                    Some(semantic::Route::Button {
                        key: "sidebar-web-drop",
                        run: std::rc::Rc::new(|s, cx| s.start_web_drop_for_selection(cx)),
                    }),
                    None,
                    frame,
                )
                .into_any_element(),
            );
        }

        chrome::sidebar_group(heading_row, rows, false, &t).into_any_element()
    }
}
