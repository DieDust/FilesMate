use super::{HubTab, ServerModalKind, hub_window, l10n};
use crate::{Browser, chrome_context::Menu, settings_tab::category::Category, ui_catalog::Glyph};
use fm_transfer::RemoteSource;
use gpui::{ClipboardItem, Context, Pixels, Point, Window};

#[derive(Clone)]
pub(super) enum DevicesMenu {
    Section,
    QuickSend,
    RemoteDrawer,
    QrDrop,
    Target(RemoteSource),
}

impl Browser {
    pub(super) fn open_devices_context(
        &mut self,
        target: DevicesMenu,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut menu = Menu::default();
        match target {
            DevicesMenu::Section => {
                menu.add(
                    62820,
                    l10n(
                        "添加 IP / 服务器…",
                        "新增 IP / 伺服器…",
                        "Add IP or server…",
                        "IP またはサーバーを追加…",
                    ),
                    Glyph::Add.into(),
                    true,
                    |host, cx| host.open_add_server_modal(ServerModalKind::WebDav, cx),
                );
                self.add_scan_command(&mut menu);
            }
            DevicesMenu::QuickSend => {
                menu.add(
                    62821,
                    l10n(
                        "打开快传",
                        "開啟快傳",
                        "Open Quick Send",
                        "クイック送信を開く",
                    ),
                    Glyph::QuickSend.into(),
                    true,
                    Self::open_quick_send_for_selection,
                );
                self.add_scan_command(&mut menu);
            }
            DevicesMenu::RemoteDrawer => {
                let drawer = &self.transfer_ui.remote_drawer;
                if drawer.open {
                    menu.add(
                        62822,
                        l10n(
                            "刷新远端目录",
                            "重新整理遠端目錄",
                            "Refresh remote folder",
                            "リモートフォルダーを更新",
                        ),
                        Glyph::Refresh.into(),
                        drawer.source.is_some() && !drawer.needs_pairing,
                        Self::remote_drawer_refresh,
                    );
                    menu.add(
                        62823,
                        l10n(
                            "关闭远端文件抽屉",
                            "關閉遠端檔案抽屜",
                            "Close Remote Drawer",
                            "リモートドロワーを閉じる",
                        ),
                        Glyph::ClosePane.into(),
                        true,
                        Self::close_remote_drawer,
                    );
                } else {
                    menu.add(
                        62824,
                        l10n(
                            "打开远端文件抽屉",
                            "開啟遠端檔案抽屜",
                            "Open Remote Drawer",
                            "リモートドロワーを開く",
                        ),
                        Glyph::RemoteDrawer.into(),
                        true,
                        Self::open_remote_drawer_launcher,
                    );
                }
            }
            DevicesMenu::QrDrop => {
                menu.add(
                    62825,
                    l10n(
                        "打开扫码收发",
                        "開啟掃碼收發",
                        "Open QR Web Drop",
                        "QR ウェブ転送を開く",
                    ),
                    Glyph::QrCode.into(),
                    true,
                    Self::start_web_drop_for_selection,
                );
                if self.transfer_ui.snapshot.web_drop.is_some() {
                    menu.add(
                        62826,
                        l10n(
                            "复制扫码链接",
                            "複製掃碼連結",
                            "Copy Web Drop link",
                            "転送リンクをコピー",
                        ),
                        Glyph::Link.into(),
                        true,
                        |host, cx| {
                            if let Some(drop) = host
                                .transfer_ui
                                .service
                                .as_ref()
                                .and_then(|svc| svc.snapshot().web_drop)
                            {
                                cx.write_to_clipboard(ClipboardItem::new_string(drop.url));
                            }
                        },
                    );
                    menu.add(
                        62827,
                        l10n(
                            "打开接收目录",
                            "開啟接收目錄",
                            "Open receive folder",
                            "受信フォルダーを開く",
                        ),
                        Glyph::Folder.into(),
                        true,
                        |host, cx| {
                            if let Some(drop) = host
                                .transfer_ui
                                .service
                                .as_ref()
                                .and_then(|svc| svc.snapshot().web_drop)
                            {
                                host.open_transfer_directory_tab(drop.upload_target_dir, cx);
                            }
                        },
                    );
                    menu.add(
                        62828,
                        l10n(
                            "停止扫码会话",
                            "停止掃碼工作階段",
                            "Stop Web Drop session",
                            "QR ウェブ転送を停止",
                        ),
                        Glyph::Stop.into(),
                        true,
                        |host, cx| {
                            if let Some(service) = &host.transfer_ui.service {
                                service.stop_web_drop();
                                host.transfer_ui.snapshot = service.snapshot();
                                cx.notify();
                            }
                        },
                    );
                }
            }
            DevicesMenu::Target(source) => self.add_device_commands(&mut menu, source, cx),
        }
        menu.separator();
        menu.add(
            62829,
            l10n(
                "设备与传输设置…",
                "裝置與傳輸設定…",
                "Device and transfer settings…",
                "デバイスと転送の設定…",
            ),
            Glyph::Settings.into(),
            true,
            |host, cx| host.open_settings_category(Category::Devices.index(), cx),
        );
        menu.sidebar_groups(self, Some(fm_settings::sidebar::Group::Devices), cx);
        menu.open(self, anchor, window, cx);
    }

    fn add_scan_command(&self, menu: &mut Menu) {
        menu.add(
            62830,
            l10n(
                "刷新附近设备",
                "重新整理附近裝置",
                "Refresh nearby devices",
                "周辺デバイスを更新",
            ),
            Glyph::Refresh.into(),
            self.transfer_ui.service.is_some(),
            |host, _| {
                if let Some(service) = &host.transfer_ui.service {
                    service.trigger_scan();
                }
            },
        );
    }

    fn add_device_commands(&self, menu: &mut Menu, source: RemoteSource, cx: &Context<Self>) {
        let (key, peer) = match &source {
            RemoteSource::FmLink { peer_id } => (
                peer_id.clone(),
                self.transfer_ui
                    .snapshot
                    .nearby_peers()
                    .find(|peer| &peer.id == peer_id),
            ),
            RemoteSource::WebDav { server_id } => (format!("webdav:{server_id}"), None),
            RemoteSource::Sftp { server_id } => (format!("sftp:{server_id}"), None),
        };
        if !matches!(source, RemoteSource::FmLink { .. })
            || peer.is_some_and(|peer| peer.supports_fmlink())
        {
            let target = source.clone();
            menu.add(
                62831,
                l10n(
                    "浏览远端文件",
                    "瀏覽遠端檔案",
                    "Browse remote files",
                    "リモートファイルを表示",
                ),
                Glyph::RemoteDrawer.into(),
                true,
                move |host, cx| match &target {
                    RemoteSource::FmLink { peer_id } => host.open_remote_peer(peer_id.clone(), cx),
                    RemoteSource::WebDav { server_id } => {
                        host.open_remote_webdav(server_id.clone(), cx)
                    }
                    RemoteSource::Sftp { server_id } => {
                        host.open_remote_sftp(server_id.clone(), cx)
                    }
                },
            );
        }
        let selected = self.transfer_source(cx);
        let endpoint = self.endpoint_for(&source, cx);
        menu.add(
            62832,
            l10n(
                "选择并发送文件…",
                "選取並傳送檔案…",
                "Send files…",
                "ファイルを送信…",
            ),
            Glyph::QuickSend.into(),
            true,
            move |host, cx| {
                let endpoint = endpoint.clone();
                host.prepare_transfer(selected.clone(), cx, move |host, paths, cx| {
                    let Some(target) = endpoint.filter(|target| host.endpoint_current(target, cx)) else {
                        host.transfer_destination_changed(cx);
                        return;
                    };
                    host.open_quick_send_for_target(paths, target, false, cx);
                });
            },
        );
        if self
            .preferences
            .read(cx)
            .prefs
            .transfer
            .default_target_peer_id
            .as_deref()
            != Some(key.as_str())
        {
            menu.add(
                62833,
                l10n(
                    "设为默认传送目标",
                    "設為預設傳送目標",
                    "Set as default destination",
                    "既定の転送先に設定",
                ),
                Glyph::Pin.into(),
                true,
                move |host, cx| {
                    host.preferences.update(cx, |state, cx| {
                        state.change(
                            |prefs| prefs.transfer.default_target_peer_id = Some(key.clone()),
                            cx,
                        );
                    });
                },
            );
        }

        match source {
            RemoteSource::FmLink { .. } => {
                if let Some(address) = peer.and_then(|peer| peer.localsend_socket()) {
                    menu.add(
                        62834,
                        l10n(
                            "复制设备地址",
                            "複製裝置位址",
                            "Copy device address",
                            "デバイスアドレスをコピー",
                        ),
                        Glyph::Copy.into(),
                        true,
                        move |_, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(address.to_string()))
                        },
                    );
                }
            }
            RemoteSource::WebDav { .. } | RemoteSource::Sftp { .. } => {
                menu.add(
                    62835,
                    l10n(
                        "编辑服务器…",
                        "編輯伺服器…",
                        "Edit server…",
                        "サーバーを編集…",
                    ),
                    Glyph::Rename.into(),
                    true,
                    move |host, cx| {
                        host.open_transfer_hub_window(Vec::new(), HubTab::Servers, cx);
                        hub_window::edit_saved_server(&source, cx);
                    },
                );
            }
        }
    }
}
