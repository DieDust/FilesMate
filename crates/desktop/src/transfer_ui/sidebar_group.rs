//! Left Sidebar "附近与远程" (Group::Devices) section with full batch drag-and-drop fast transfer
//! (FileDrag + ExternalPaths) on LAN peers, WebDAV/SFTP servers, Quick Send, QR Drop, and group header.

use super::{ServerModalKind, device_glyph, l10n, sidebar_menu::DevicesMenu};
use crate::{Browser, FileDrag, chrome_ui as chrome, drag_destination, semantic, ui_catalog::Glyph, ui_style};
use fm_settings::sidebar::Group;
use fm_transfer::{ProtocolKind, RemoteSource};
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
        let accent = t.accent;

        let add_btn = (!compact).then(|| {
            let add_tip = l10n(
                "添加固定 IP / WebDAV / SFTP",
                "新增固定 IP / WebDAV / SFTP",
                "Add IP / WebDAV / SFTP",
                "IP / WebDAV / SFTP を追加",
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
                .on_mouse_down(MouseButton::Right, cx.listener(|s, event: &MouseDownEvent, window, cx| {
                    s.open_devices_context(DevicesMenu::Section, event.position, window, cx);
                    cx.stop_propagation();
                }))
                .on_click(cx.listener(|s, _, _, cx| {
                    s.open_add_server_modal(ServerModalKind::WebDav, cx);
                    cx.stop_propagation();
                }))
                .child(ui_style::glyph(Glyph::Add, 12., t.muted))
                .into_any_element()
        });

        // Allow dropping selected files straight onto the "附近与远程" heading for instant default transfer!
        let heading_inner = self.sidebar_group_heading(
            Group::Devices,
            fm_settings::localization::tr("附近与远程"),
            chrome::Icon::Shared(Glyph::Devices),
            add_btn,
            density,
            frame,
            cx,
        );
        let heading_row = div()
            .id("sidebar-devices-heading-drop")
            .on_mouse_down(MouseButton::Right, cx.listener(|s, event: &MouseDownEvent, window, cx| {
                s.open_devices_context(DevicesMenu::Section, event.position, window, cx);
                cx.stop_propagation();
            }))
            .w_full()
            .rounded(px(ui_style::CornerRadii::new(&t).control))
            .drag_over::<FileDrag>(move |s, _, _, _| s.bg(rgba((accent << 8) | 0x1a)))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(rgba((accent << 8) | 0x1a)))
            .on_drag_move(move |ev: &DragMoveEvent<FileDrag>, w, cx| {
                drag_destination::offer_transfer(
                    ev,
                    w,
                    cx,
                    l10n("快速传送到默认设备", "快速傳送到預設裝置", "Quick send to default device", "既定デバイスへクイック送信").into(),
                    4,
                    ev.bounds,
                );
            })
            .on_drop(cx.listener(|s, drag: &FileDrag, _, cx| {
                let paths = s.drag_source_paths(drag);
                s.quick_drop_paths_to_default_or_hub(paths, cx);
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| {
                s.quick_drop_paths_to_default_or_hub(crate::external_drag::transfer_drop_paths(paths, cx), cx);
                cx.stop_propagation();
            }))
            .child(heading_inner)
            .into_any_element();

        let mut rows: Vec<AnyElement> = Vec::new();
        if !collapsed {
            let snapshot = &self.transfer_ui.snapshot;
            let active_remote_source = self.transfer_ui.remote_drawer.source.clone();
            let drawer_open = self.transfer_ui.remote_drawer.open;

            for (idx, peer) in snapshot.nearby_peers().enumerate() {
                let peer_id = peer.id.clone();
                let source = RemoteSource::FmLink { peer_id: peer.id.clone() };
                let peer_id_drop = peer.id.clone();
                let peer_id_ext = peer.id.clone();
                let drag_hint = format!(
                    "{}{}",
                    l10n("发送到 ", "傳送到 ", "Send to ", "送信先: "),
                    peer.alias
                );
                let selected = drawer_open
                    && active_remote_source
                        == Some(fm_transfer::RemoteSource::FmLink {
                            peer_id: peer.id.clone(),
                        });
                let dot_color = if peer.protocol == ProtocolKind::FilesMateLan {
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
                    .border_1()
                    .border_color(rgba(0x00000000))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(ui_style::surface(&t, t.selected)))
                    .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                    .drag_over::<FileDrag>(move |s, _, _, _| {
                        s.bg(rgba((accent << 8) | 0x22))
                            .border_color(rgba((accent << 8) | 0x88))
                    })
                    .drag_over::<ExternalPaths>(move |s, _, _, _| {
                        s.bg(rgba((accent << 8) | 0x22))
                            .border_color(rgba((accent << 8) | 0x88))
                    })
                    .on_drag_move(move |ev: &DragMoveEvent<FileDrag>, w, cx| {
                        drag_destination::offer_transfer(ev, w, cx, drag_hint.clone(), 5, ev.bounds);
                    })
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
                    .on_mouse_down(MouseButton::Right, cx.listener(move |s, event: &MouseDownEvent, window, cx| {
                        s.open_devices_context(DevicesMenu::Target(source.clone()), event.position, window, cx);
                        cx.stop_propagation();
                    }))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.toggle_remote_sidebar_source(RemoteSource::FmLink { peer_id: peer_id.clone() }, cx);
                        cx.stop_propagation();
                    }))
                    .on_drop(cx.listener(move |s, drag: &FileDrag, _, cx| {
                        let paths = s.drag_source_paths(drag);
                        s.send_paths_to_peer(peer_id_drop.clone(), paths, None, cx);
                        cx.stop_propagation();
                    }))
                    .on_drop(cx.listener(move |s, paths: &ExternalPaths, _, cx| {
                        s.send_paths_to_peer(peer_id_ext.clone(), crate::external_drag::transfer_drop_paths(paths, cx), None, cx);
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
                                s.toggle_remote_sidebar_source(RemoteSource::FmLink { peer_id: peer_id_sem.clone() }, cx);
                            }),
                        }),
                        None,
                        frame,
                    )
                    .into_any_element(),
                );
            }

            // Saved WebDAV servers (click to browse in right drawer, drop batch of files to upload immediately!)
            let webdavs = self.preferences.read(cx).prefs.transfer.webdav_servers.clone();
            for (idx, srv) in webdavs.iter().enumerate() {
                let sid = srv.id.clone();
                let sid_drop = srv.id.clone();
                let sid_ext = srv.id.clone();
                let drag_hint = format!(
                    "{}{} (WebDAV)",
                    l10n("上传到 ", "上傳到 ", "Upload to ", "アップロード先: "),
                    srv.label
                );
                let selected = drawer_open
                    && active_remote_source
                        == Some(fm_transfer::RemoteSource::WebDav {
                            server_id: srv.id.clone(),
                        });
                rows.push(
                    div()
                        .id(("sidebar-webdav", idx))
                        .w_full()
                        .on_mouse_down(MouseButton::Right, cx.listener({
                            let source = RemoteSource::WebDav { server_id: srv.id.clone() };
                            move |s, event: &MouseDownEvent, window, cx| {
                                s.open_devices_context(DevicesMenu::Target(source.clone()), event.position, window, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .h(px(chrome::sidebar_tool_height(&t)))
                        .px(px(if compact { 4. } else { 8. }))
                        .rounded(px(ui_style::CornerRadii::new(&t).control))
                        .border_1()
                        .border_color(rgba(0x00000000))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .cursor_pointer()
                        .when(selected, |d| d.bg(ui_style::surface(&t, t.selected)))
                        .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                        .drag_over::<FileDrag>(|s, _, _, _| {
                            s.bg(rgba((0x3b82f6 << 8) | 0x22))
                                .border_color(rgba((0x3b82f6 << 8) | 0x88))
                        })
                        .drag_over::<ExternalPaths>(|s, _, _, _| {
                            s.bg(rgba((0x3b82f6 << 8) | 0x22))
                                .border_color(rgba((0x3b82f6 << 8) | 0x88))
                        })
                        .on_drag_move(move |ev: &DragMoveEvent<FileDrag>, w, cx| {
                            drag_destination::offer_transfer(ev, w, cx, drag_hint.clone(), 5, ev.bounds);
                        })
                        .child(ui_style::glyph(
                            Glyph::Files,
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
                            s.toggle_remote_sidebar_source(RemoteSource::WebDav { server_id: sid.clone() }, cx);
                            cx.stop_propagation();
                        }))
                        .on_drop(cx.listener(move |s, drag: &FileDrag, _, cx| {
                            let paths = s.drag_source_paths(drag);
                            s.upload_paths_to_webdav(sid_drop.clone(), paths, None, cx);
                            cx.stop_propagation();
                        }))
                        .on_drop(cx.listener(move |s, paths: &ExternalPaths, _, cx| {
                            s.upload_paths_to_webdav(sid_ext.clone(), crate::external_drag::transfer_drop_paths(paths, cx), None, cx);
                            cx.stop_propagation();
                        }))
                        .into_any_element(),
                );
            }

            // Saved SFTP servers (click to browse in right drawer, drop batch of files to upload immediately!)
            let sftps = self.preferences.read(cx).prefs.transfer.sftp_servers.clone();
            for (idx, srv) in sftps.iter().enumerate() {
                let sid = srv.id.clone();
                let sid_drop = srv.id.clone();
                let sid_ext = srv.id.clone();
                let drag_hint = format!(
                    "{}{} (SFTP)",
                    l10n("上传到 ", "上傳到 ", "Upload to ", "アップロード先: "),
                    srv.label
                );
                let selected = drawer_open
                    && active_remote_source
                        == Some(fm_transfer::RemoteSource::Sftp {
                            server_id: srv.id.clone(),
                        });
                rows.push(
                    div()
                        .id(("sidebar-sftp", idx))
                        .w_full()
                        .on_mouse_down(MouseButton::Right, cx.listener({
                            let source = RemoteSource::Sftp { server_id: srv.id.clone() };
                            move |s, event: &MouseDownEvent, window, cx| {
                                s.open_devices_context(DevicesMenu::Target(source.clone()), event.position, window, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .h(px(chrome::sidebar_tool_height(&t)))
                        .px(px(if compact { 4. } else { 8. }))
                        .rounded(px(ui_style::CornerRadii::new(&t).control))
                        .border_1()
                        .border_color(rgba(0x00000000))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .cursor_pointer()
                        .when(selected, |d| d.bg(ui_style::surface(&t, t.selected)))
                        .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                        .drag_over::<FileDrag>(|s, _, _, _| {
                            s.bg(rgba((0x8b5cf6 << 8) | 0x22))
                                .border_color(rgba((0x8b5cf6 << 8) | 0x88))
                        })
                        .drag_over::<ExternalPaths>(|s, _, _, _| {
                            s.bg(rgba((0x8b5cf6 << 8) | 0x22))
                                .border_color(rgba((0x8b5cf6 << 8) | 0x88))
                        })
                        .on_drag_move(move |ev: &DragMoveEvent<FileDrag>, w, cx| {
                            drag_destination::offer_transfer(ev, w, cx, drag_hint.clone(), 5, ev.bounds);
                        })
                        .child(ui_style::glyph(
                            Glyph::Files,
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
                            s.toggle_remote_sidebar_source(RemoteSource::Sftp { server_id: sid.clone() }, cx);
                            cx.stop_propagation();
                        }))
                        .on_drop(cx.listener(move |s, drag: &FileDrag, _, cx| {
                            let paths = s.drag_source_paths(drag);
                            s.upload_paths_to_sftp(sid_drop.clone(), paths, None, cx);
                            cx.stop_propagation();
                        }))
                        .on_drop(cx.listener(move |s, paths: &ExternalPaths, _, cx| {
                            s.upload_paths_to_sftp(sid_ext.clone(), crate::external_drag::transfer_drop_paths(paths, cx), None, cx);
                            cx.stop_propagation();
                        }))
                        .into_any_element(),
                );
            }

            if !compact && snapshot.nearby_peers().next().is_none() && webdavs.is_empty() && sftps.is_empty() {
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
                            l10n("暂无附近设备", "暫無附近裝置", "No nearby devices", "周辺デバイスなし")
                        })
                        .into_any_element(),
                );
            }

            // "快传" entry — click opens floating Transfer Hub; drag-and-drop immediately sends to default target or opens Hub!
            let qs_label = fm_settings::localization::tr("快传");
            let qs_btn = div()
                .id("sidebar-devices-quick-send")
                .on_mouse_down(MouseButton::Right, cx.listener(|s, event: &MouseDownEvent, window, cx| {
                    s.open_devices_context(DevicesMenu::QuickSend, event.position, window, cx);
                    cx.stop_propagation();
                }))
                .w_full()
                .h(px(chrome::sidebar_tool_height(&t)))
                .px(px(if compact { 4. } else { 8. }))
                .rounded(px(ui_style::CornerRadii::new(&t).control))
                .border_1()
                .border_color(rgba(0x00000000))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                .drag_over::<FileDrag>(move |s, _, _, _| {
                    s.bg(rgba((accent << 8) | 0x22))
                        .border_color(rgba((accent << 8) | 0x88))
                })
                .drag_over::<ExternalPaths>(move |s, _, _, _| {
                    s.bg(rgba((accent << 8) | 0x22))
                        .border_color(rgba((accent << 8) | 0x88))
                })
                .on_drag_move(move |ev: &DragMoveEvent<FileDrag>, w, cx| {
                    drag_destination::offer_transfer(
                        ev,
                        w,
                        cx,
                        l10n("快速传送到默认设备", "快速傳送到預設裝置", "Quick send to default", "既定デバイスへ送信").into(),
                        5,
                        ev.bounds,
                    );
                })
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
                }))
                .on_drop(cx.listener(|s, drag: &FileDrag, _, cx| {
                    let paths = s.drag_source_paths(drag);
                    s.quick_drop_paths_to_default_or_hub(paths, cx);
                    cx.stop_propagation();
                }))
                .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| {
                    s.quick_drop_paths_to_default_or_hub(crate::external_drag::transfer_drop_paths(paths, cx), cx);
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
                .on_mouse_down(MouseButton::Right, cx.listener(|s, event: &MouseDownEvent, window, cx| {
                    s.open_devices_context(DevicesMenu::RemoteDrawer, event.position, window, cx);
                    cx.stop_propagation();
                }))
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
                    s.toggle_remote_drawer_launcher(cx);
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
                        run: std::rc::Rc::new(|s, cx| s.toggle_remote_drawer_launcher(cx)),
                    }),
                    None,
                    frame,
                )
                .into_any_element(),
            );

            // "扫码网页收发" entry — drag-and-drop directly starts/updates live QR Web Drop for phone download!
            let qr_label = fm_settings::localization::tr("扫码网页收发");
            let qr_btn = div()
                .id("sidebar-devices-web-drop")
                .on_mouse_down(MouseButton::Right, cx.listener(|s, event: &MouseDownEvent, window, cx| {
                    s.open_devices_context(DevicesMenu::QrDrop, event.position, window, cx);
                    cx.stop_propagation();
                }))
                .w_full()
                .h(px(chrome::sidebar_tool_height(&t)))
                .px(px(if compact { 4. } else { 8. }))
                .rounded(px(ui_style::CornerRadii::new(&t).control))
                .border_1()
                .border_color(rgba(0x00000000))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                .drag_over::<FileDrag>(move |s, _, _, _| {
                    s.bg(rgba((accent << 8) | 0x22))
                        .border_color(rgba((accent << 8) | 0x88))
                })
                .drag_over::<ExternalPaths>(move |s, _, _, _| {
                    s.bg(rgba((accent << 8) | 0x22))
                        .border_color(rgba((accent << 8) | 0x88))
                })
                .on_drag_move(move |ev: &DragMoveEvent<FileDrag>, w, cx| {
                    drag_destination::offer_transfer(
                        ev,
                        w,
                        cx,
                        l10n("生成二维码发给手机", "產生 QR Code 傳給手機", "Share via QR Drop", "QR でスマホへ共有").into(),
                        5,
                        ev.bounds,
                    );
                })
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
                }))
                .on_drop(cx.listener(|s, drag: &FileDrag, _, cx| {
                    let paths = s.drag_source_paths(drag);
                    s.start_web_drop_with_paths(paths, cx);
                    cx.stop_propagation();
                }))
                .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| {
                    s.start_web_drop_with_paths(crate::external_drag::transfer_drop_paths(paths, cx), cx);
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
