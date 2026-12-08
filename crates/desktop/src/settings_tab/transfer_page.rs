//! Native Settings Page for "设备与传输" (Category::Devices):
//! - LocalSend v2.1 & FM-Link QUIC service configuration
//! - Blacklist (Default) / Whitelist drive & folder access control
//! - Trusted Peers permission management
//! - Saved WebDAV & SFTP servers

use crate::{
    Browser,
    transfer_ui::{
        ServerModalKind, l10n, next_permission, permission_label, settings_perm_to_transfer,
        transfer_perm_to_settings,
    },
    ui_catalog::Glyph,
    ui_style,
};
use fm_settings::transfer::ShareAccessMode;
use gpui::{prelude::*, *};

impl Browser {
    pub(crate) fn render_settings_transfer_page(
        &mut self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.init_transfer_runtime(cx);
        if !self.transfer_ui.settings_synced {
            self.sync_transfer_settings_inputs(cx);
        }
        let design = self.settings_design(cx);
        let inner = design.panel(width).content;
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let tp = self.preferences.read(cx).prefs.transfer.clone();
        let snap = self.transfer_ui.snapshot.clone();
        let is_blacklist = tp.access_mode == ShareAccessMode::Blacklist;

        let alias_input = self.transfer_ui.settings_alias.clone();
        let pin_input = self.transfer_ui.settings_pin.clone();
        let custom_path_input = self.transfer_ui.settings_custom_path.clone();

        // Card 1: 本机身份与局域网服务
        let identity_body = self
            .settings_stack(cx)
            .child(self.settings_content_row(
                l10n("启用跨设备局域网传输", "啟用跨裝置區域網路傳輸", "Enable LAN Device Transfer", "LAN デバイス転送を有効にする"),
                l10n(
                    "兼容 LocalSend v2.1 与 FilesMate 双端 QUIC 实时远端浏览",
                    "相容 LocalSend v2.1 與 FilesMate 雙端 QUIC 即時遠端瀏覽",
                    "Compatible with LocalSend v2.1 and FilesMate QUIC live browsing",
                    "LocalSend v2.1 および FilesMate QUIC リモート閲覧に対応",
                ),
                inner,
                72.,
                self.transfer_toggle_pill(
                    "transfer-set-enabled",
                    tp.enabled,
                    &t,
                    |s, cx| {
                        s.preferences.update(cx, |st, cx| {
                            st.change(|p| p.transfer.enabled = !p.transfer.enabled, cx);
                        });
                        s.sync_transfer_preferences(cx);
                    },
                    cx,
                ),
                cx,
            ))
            .child(self.settings_divider(cx))
            .child(self.settings_content_row(
                l10n("本机设备名称", "本機裝置名稱", "Device Name", "デバイス名"),
                &format!(
                    "{}:{} (LocalSend) · QUIC {}",
                    snap.local_ip, snap.localsend_port, snap.fmlink_port
                ),
                inner,
                260.,
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().w(px(190.)).h(px(28.)).child(alias_input))
                    .child(
                        div()
                            .id("transfer-save-alias")
                            .px(px(10.))
                            .h(px(28.))
                            .rounded(px(radii.control))
                            .bg(rgb(t.accent))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.on_accent))
                            .on_click(cx.listener(|s, _, _, cx| {
                                let name = s
                                    .transfer_ui
                                    .settings_alias
                                    .read(cx)
                                    .buffer
                                    .text
                                    .trim()
                                    .to_owned();
                                if !name.is_empty() {
                                    s.preferences.update(cx, |st, cx| {
                                        st.change(|p| p.transfer.device_alias = name, cx);
                                    });
                                    s.sync_transfer_preferences(cx);
                                    s.set_flyout_notice("已更新本机设备名称".into(), cx);
                                }
                                cx.stop_propagation();
                            }))
                            .child(l10n("应用", "套用", "Apply", "適用")),
                    )
                    .into_any_element(),
                cx,
            ))
            .child(self.settings_divider(cx))
            .child(self.settings_content_row(
                l10n("默认接收文件夹", "預設接收資料夾", "Default Receive Folder", "既定の受信フォルダー"),
                &tp.default_receive_dir
                    .clone()
                    .unwrap_or_else(fm_transfer::default_receive_directory)
                    .display()
                    .to_string(),
                inner,
                140.,
                div()
                    .id("transfer-open-inbox")
                    .px(px(10.))
                    .py(px(5.))
                    .rounded(px(radii.control))
                    .bg(ui_style::surface(&t, t.panel))
                    .border_1()
                    .border_color(rgb(ui_style::blend(t.border, t.panel, 0.55)))
                    .cursor_pointer()
                    .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                    .text_size(px(11.5))
                    .text_color(rgb(t.text))
                    .on_click(cx.listener(|s, _, _, cx| {
                        let dir = s
                            .preferences
                            .read(cx)
                            .prefs
                            .transfer
                            .default_receive_dir
                            .clone()
                            .unwrap_or_else(fm_transfer::default_receive_directory);
                        let _ = std::fs::create_dir_all(&dir);
                        s.navigate(dir, cx);
                        cx.stop_propagation();
                    }))
                    .child(l10n("打开目录", "開啟目錄", "Open Folder", "フォルダーを開く"))
                    .into_any_element(),
                cx,
            ))
            .child(self.settings_divider(cx))
            .child(self.settings_content_row(
                l10n("受信任设备自动接收", "受信任裝置自動接收", "Auto-accept from trusted devices", "信頼済みデバイスを自動受信"),
                l10n(
                    "已信任的电脑/手机发来文件时免确认直接保存到接收目录",
                    "已信任的電腦/手機傳來檔案時免確認直接儲存到接收目錄",
                    "Trusted peers save files immediately without confirmation prompts",
                    "信頼済みデバイスからの送信を確認なしで自動保存します",
                ),
                inner,
                72.,
                self.transfer_toggle_pill(
                    "transfer-set-autoaccept",
                    tp.auto_accept_trusted,
                    &t,
                    |s, cx| {
                        s.preferences.update(cx, |st, cx| {
                            st.change(
                                |p| p.transfer.auto_accept_trusted = !p.transfer.auto_accept_trusted,
                                cx,
                            );
                        });
                        s.sync_transfer_preferences(cx);
                    },
                    cx,
                ),
                cx,
            ))
            .child(self.settings_divider(cx))
            .child(self.settings_content_row(
                l10n("接收 PIN 码保护", "接收 PIN 碼保護", "Require Receive PIN", "受信 PIN 保護"),
                l10n(
                    "开启后 LocalSend 需输入匹配 PIN 码才可发送文件",
                    "開啟後 LocalSend 需輸入符合的 PIN 碼才可傳送檔案",
                    "Require matching PIN code for incoming LocalSend uploads",
                    "有効にすると LocalSend 受信時に PIN コードを要求します",
                ),
                inner,
                220.,
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(self.transfer_toggle_pill(
                        "transfer-set-pin-on",
                        tp.require_pin,
                        &t,
                        |s, cx| {
                            s.preferences.update(cx, |st, cx| {
                                st.change(|p| p.transfer.require_pin = !p.transfer.require_pin, cx);
                            });
                            s.sync_transfer_preferences(cx);
                        },
                        cx,
                    ))
                    .child(div().w(px(90.)).h(px(28.)).child(pin_input))
                    .child(
                        div()
                            .id("transfer-save-pin")
                            .px(px(8.))
                            .h(px(28.))
                            .rounded(px(radii.control))
                            .bg(ui_style::surface(&t, t.panel))
                            .border_1()
                            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.55)))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(rgb(t.text))
                            .on_click(cx.listener(|s, _, _, cx| {
                                let pin = s
                                    .transfer_ui
                                    .settings_pin
                                    .read(cx)
                                    .buffer
                                    .text
                                    .trim()
                                    .to_owned();
                                s.preferences.update(cx, |st, cx| {
                                    st.change(|p| p.transfer.pin = pin, cx);
                                });
                                s.sync_transfer_preferences(cx);
                                s.set_flyout_notice("已保存 PIN 设置".into(), cx);
                                cx.stop_propagation();
                            }))
                            .child(l10n("保存", "儲存", "Save", "保存")),
                    )
                    .into_any_element(),
                cx,
            ));

        // Card 2: 远端访问控制（黑名单默认 / 白名单自由切换）
        let drives = fm_transfer::enumerate_local_drives();
        let drive_chips = drives.into_iter().enumerate().map(|(idx, (letter, path, _, _))| {
            let key = fm_transfer::sanitize::normalize_compare_key(&path);
            let marked = if is_blacklist {
                tp.blacklist_paths
                    .iter()
                    .any(|p| fm_transfer::sanitize::normalize_compare_key(p) == key)
            } else {
                tp.whitelist_roots
                    .iter()
                    .any(|r| fm_transfer::sanitize::normalize_compare_key(&r.path) == key)
            };
            let label = format!("本地磁盘 ({letter})");
            let label_click = label.clone();
            let path_click = path.clone();
            let chip_color = if is_blacklist {
                if marked { 0xef4444 } else { 0x10b981 }
            } else if marked {
                0x10b981
            } else {
                t.muted
            };
            let status_tag = if is_blacklist {
                if marked { "已拉黑禁止" } else { "允许访问" }
            } else if marked {
                "白名单放行"
            } else {
                "未开放"
            };
            div()
                .id(("share-drive-chip", idx))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(radii.control))
                .border_1()
                .border_color(rgb(if marked {
                    chip_color
                } else {
                    ui_style::blend(t.border, t.panel, 0.55)
                }))
                .bg(if marked {
                    Hsla::from(rgba((chip_color << 8) | 0x18))
                } else {
                    ui_style::surface(&t, t.panel)
                })
                .cursor_pointer()
                .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                .flex()
                .items_center()
                .gap(px(6.))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.toggle_drive_in_share_policy(path_click.clone(), label_click.clone(), cx);
                    cx.stop_propagation();
                }))
                .child(ui_style::glyph(Glyph::Devices, 12., chip_color))
                .child(div().text_size(px(12.)).text_color(rgb(t.text)).child(letter))
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(rgb(chip_color))
                        .child(status_tag),
                )
        });

        let custom_rules: Vec<AnyElement> = if is_blacklist {
            tp.blacklist_paths
                .iter()
                .enumerate()
                .map(|(idx, p)| {
                    let remove_idx = idx;
                    div()
                        .id(("bl-rule-row", idx))
                        .w_full()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(radii.control))
                        .bg(ui_style::surface(&t, t.canvas))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(rgb(t.text))
                                .child(format!("禁止访问：{}", p.display())),
                        )
                        .child(
                            div()
                                .id(("bl-rule-del", idx))
                                .px(px(7.))
                                .py(px(2.))
                                .rounded(px(radii.control))
                                .cursor_pointer()
                                .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                .text_size(px(11.))
                                .text_color(rgb(0xef4444))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.preferences.update(cx, |st, cx| {
                                        st.change(
                                            |prefs| {
                                                if remove_idx < prefs.transfer.blacklist_paths.len() {
                                                    prefs.transfer.blacklist_paths.remove(remove_idx);
                                                }
                                            },
                                            cx,
                                        );
                                    });
                                    s.sync_transfer_preferences(cx);
                                    cx.stop_propagation();
                                }))
                                .child(l10n("移除", "移除", "Remove", "削除")),
                        )
                        .into_any_element()
                })
                .collect()
        } else {
            tp.whitelist_roots
                .iter()
                .enumerate()
                .map(|(idx, r)| {
                    let remove_idx = idx;
                    div()
                        .id(("wl-rule-row", idx))
                        .w_full()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(radii.control))
                        .bg(ui_style::surface(&t, t.canvas))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(rgb(t.text))
                                .child(format!("允许访问：{} ({})", r.label, r.path.display())),
                        )
                        .child(
                            div()
                                .id(("wl-rule-del", idx))
                                .px(px(7.))
                                .py(px(2.))
                                .rounded(px(radii.control))
                                .cursor_pointer()
                                .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                .text_size(px(11.))
                                .text_color(rgb(0xef4444))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.preferences.update(cx, |st, cx| {
                                        st.change(
                                            |prefs| {
                                                if remove_idx < prefs.transfer.whitelist_roots.len() {
                                                    prefs.transfer.whitelist_roots.remove(remove_idx);
                                                }
                                            },
                                            cx,
                                        );
                                    });
                                    s.sync_transfer_preferences(cx);
                                    cx.stop_propagation();
                                }))
                                .child(l10n("移除", "移除", "Remove", "削除")),
                        )
                        .into_any_element()
                })
                .collect()
        };

        let access_body = self
            .settings_stack(cx)
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("share-mode-blacklist")
                            .flex_1()
                            .p(px(10.))
                            .rounded(px(radii.control))
                            .border_1()
                            .border_color(rgb(if is_blacklist {
                                t.accent
                            } else {
                                ui_style::blend(t.border, t.panel, 0.55)
                            }))
                            .bg(if is_blacklist {
                                Hsla::from(rgba((t.accent << 8) | 0x1a))
                            } else {
                                ui_style::surface(&t, t.canvas)
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.preferences.update(cx, |st, cx| {
                                    st.change(
                                        |p| p.transfer.access_mode = ShareAccessMode::Blacklist,
                                        cx,
                                    );
                                });
                                s.sync_transfer_preferences(cx);
                                cx.stop_propagation();
                            }))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(if is_blacklist { t.accent } else { t.text }))
                                    .child(l10n("黑名单模式（默认）", "黑名單模式（預設）", "Blacklist Mode (Default)", "ブラックリスト方式（既定）")),
                            )
                            .child(
                                div()
                                    .mt(px(3.))
                                    .text_size(px(11.))
                                    .text_color(rgb(t.muted))
                                    .child(l10n(
                                        "添加不允许远端访问的盘或目录，其余磁盘默认对已配对信任设备开放",
                                        "新增不允許遠端存取的磁碟或目錄，其餘磁碟預設對已配對信任裝置開放",
                                        "Exclude blocked drives/folders; other drives are accessible to paired peers",
                                        "拒否するドライブ・フォルダーを指定し、その他を信頼済み端末に公開",
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .id("share-mode-whitelist")
                            .flex_1()
                            .p(px(10.))
                            .rounded(px(radii.control))
                            .border_1()
                            .border_color(rgb(if !is_blacklist {
                                t.accent
                            } else {
                                ui_style::blend(t.border, t.panel, 0.55)
                            }))
                            .bg(if !is_blacklist {
                                Hsla::from(rgba((t.accent << 8) | 0x1a))
                            } else {
                                ui_style::surface(&t, t.canvas)
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.preferences.update(cx, |st, cx| {
                                    st.change(
                                        |p| p.transfer.access_mode = ShareAccessMode::Whitelist,
                                        cx,
                                    );
                                });
                                s.sync_transfer_preferences(cx);
                                cx.stop_propagation();
                            }))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(if !is_blacklist { t.accent } else { t.text }))
                                    .child(l10n("白名单模式", "白名單模式", "Whitelist Mode", "ホワイトリスト方式")),
                            )
                            .child(
                                div()
                                    .mt(px(3.))
                                    .text_size(px(11.))
                                    .text_color(rgb(t.muted))
                                    .child(l10n(
                                        "仅允许访问下方明确添加的盘/目录（以及默认接收文件夹）",
                                        "僅允許存取下方明確新增的磁碟/目錄（以及預設接收資料夾）",
                                        "Only explicitly added drives/folders (plus Inbox) are accessible",
                                        "明示的に追加したドライブ・フォルダーと受信箱のみ公開",
                                    )),
                            ),
                    ),
            )
            .child(
                div()
                    .pt(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(t.muted))
                            .child(if is_blacklist {
                                l10n("点击磁盘快速加入/移出黑名单：", "點擊磁碟快速加入/移出黑名單：", "Click drives to block/unblock:", "ドライブをクリックして拒否設定:")
                            } else {
                                l10n("点击磁盘快速加入/移出白名单：", "點擊磁碟快速加入/移出白名單：", "Click drives to allow/revoke:", "ドライブをクリックして許可設定:")
                            }),
                    )
                    .child(div().flex().flex_wrap().gap(px(6.)).children(drive_chips)),
            )
            .child(
                div()
                    .pt(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().flex_1().min_w_0().h(px(28.)).child(custom_path_input))
                    .child(
                        div()
                            .id("share-add-custom-path")
                            .px(px(10.))
                            .h(px(28.))
                            .rounded(px(radii.control))
                            .bg(rgb(t.accent))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.on_accent))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.add_custom_share_policy_path(cx);
                                cx.stop_propagation();
                            }))
                            .child(if is_blacklist {
                                l10n("添加至黑名单", "新增至黑名單", "Add to Blacklist", "ブラックリスト追加")
                            } else {
                                l10n("添加至白名单", "新增至白名單", "Add to Whitelist", "ホワイトリスト追加")
                            }),
                    ),
            )
            .when(!custom_rules.is_empty(), |d| {
                d.child(div().pt(px(4.)).flex().flex_col().gap(px(4.)).children(custom_rules))
            })
            .child(self.settings_divider(cx))
            .child(self.settings_content_row(
                l10n("向信任设备暴露当前活动窗口目录", "向信任裝置暴露目前活動視窗目錄", "Expose active window folder", "アクティブフォルダーを送信先に公開"),
                l10n(
                    "跨设备拖拽默认永远为复制；远端删除默认移入对方系统回收站",
                    "跨裝置拖曳預設永遠為複製；遠端刪除預設移至對方系統回收筒",
                    "Cross-device drag always copies by default; remote delete moves to Recycle Bin",
                    "デバイス間ドラッグは常にコピー、リモート削除は相手のごみ箱へ移動します",
                ),
                inner,
                72.,
                self.transfer_toggle_pill(
                    "transfer-set-expose-active",
                    tp.expose_active_folder_target,
                    &t,
                    |s, cx| {
                        s.preferences.update(cx, |st, cx| {
                            st.change(
                                |p| {
                                    p.transfer.expose_active_folder_target =
                                        !p.transfer.expose_active_folder_target;
                                },
                                cx,
                            );
                        });
                        s.sync_transfer_preferences(cx);
                    },
                    cx,
                ),
                cx,
            ));

        // Card 3: 已信任设备与权限管理
        let trusted_rows: Vec<AnyElement> = tp
            .trusted_peers
            .iter()
            .enumerate()
            .map(|(idx, peer)| {
                let fp = peer.fingerprint.clone();
                let fp_del = peer.fingerprint.clone();
                let current_perm = settings_perm_to_transfer(peer.permission);
                let next_p = transfer_perm_to_settings(next_permission(current_perm));
                div()
                    .id(("trusted-peer-row", idx))
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(radii.control))
                    .bg(ui_style::surface(&t, t.canvas))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(t.text))
                                    .child(peer.alias.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(10.5))
                                    .text_color(rgb(t.muted))
                                    .child(format!(
                                        "指纹 {}... · {}",
                                        &peer.fingerprint[..12.min(peer.fingerprint.len())],
                                        peer.last_ip.as_deref().unwrap_or("局域网")
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .id(("trusted-perm-btn", idx))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(radii.control))
                            .bg(ui_style::surface(&t, t.panel))
                            .border_1()
                            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.55)))
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(rgb(t.accent))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.preferences.update(cx, |st, cx| {
                                    st.change(
                                        |p| {
                                            if let Some(row) = p
                                                .transfer
                                                .trusted_peers
                                                .iter_mut()
                                                .find(|r| r.fingerprint == fp)
                                            {
                                                row.permission = next_p;
                                            }
                                        },
                                        cx,
                                    );
                                });
                                s.sync_transfer_preferences(cx);
                                cx.stop_propagation();
                            }))
                            .child(permission_label(current_perm)),
                    )
                    .child(
                        div()
                            .id(("trusted-revoke-btn", idx))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(radii.control))
                            .cursor_pointer()
                            .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                            .text_size(px(11.5))
                            .text_color(rgb(0xef4444))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.preferences.update(cx, |st, cx| {
                                    st.change(
                                        |p| p.transfer.trusted_peers.retain(|r| r.fingerprint != fp_del),
                                        cx,
                                    );
                                });
                                s.sync_transfer_preferences(cx);
                                cx.stop_propagation();
                            }))
                            .child(l10n("取消信任", "取消信任", "Revoke", "解除")),
                    )
                    .into_any_element()
            })
            .collect();

        let trusted_body = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .when(trusted_rows.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(t.muted))
                        .child(l10n(
                            "暂无已信任设备。当你在入站卡片点击「接收并信任」或完成 6 位配对后，设备会出现在此处。",
                            "暫無已信任裝置。當你在入站卡片點擊「接收並信任」或完成 6 位配對後，裝置會出現在此處。",
                            "No trusted devices yet. Approve a pairing or click Accept & Trust on an incoming transfer.",
                            "信頼済みデバイスはまだありません。ペアリング承認または「受信して信頼」で追加されます。",
                        )),
                )
            })
            .children(trusted_rows);

        // Card 4: WebDAV / SFTP 公网与远程服务器
        let mut server_rows: Vec<AnyElement> = Vec::new();
        for (idx, dav) in tp.webdav_servers.iter().enumerate() {
            let sid = dav.id.clone();
            let sid_del = dav.id.clone();
            server_rows.push(
                div()
                    .id(("set-dav-row", idx))
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(radii.control))
                    .bg(ui_style::surface(&t, t.canvas))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(t.text))
                                    .child(format!("WebDAV · {}", dav.label)),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(rgb(t.muted))
                                    .child(dav.url.clone()),
                            ),
                    )
                    .child(
                        div()
                            .id(("set-dav-open", idx))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(radii.control))
                            .bg(ui_style::surface(&t, t.panel))
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(rgb(t.accent))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.open_remote_webdav(sid.clone(), cx);
                                cx.stop_propagation();
                            }))
                            .child(l10n("打开", "開啟", "Open", "開く")),
                    )
                    .child(
                        div()
                            .id(("set-dav-del", idx))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(radii.control))
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(rgb(0xef4444))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.preferences.update(cx, |st, cx| {
                                    st.change(
                                        |p| p.transfer.webdav_servers.retain(|x| x.id != sid_del),
                                        cx,
                                    );
                                });
                                s.sync_transfer_preferences(cx);
                                cx.stop_propagation();
                            }))
                            .child(l10n("删除", "刪除", "Delete", "削除")),
                    )
                    .into_any_element(),
            );
        }
        for (idx, sf) in tp.sftp_servers.iter().enumerate() {
            let sid = sf.id.clone();
            let sid_del = sf.id.clone();
            server_rows.push(
                div()
                    .id(("set-sftp-row", idx))
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(radii.control))
                    .bg(ui_style::surface(&t, t.canvas))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(t.text))
                                    .child(format!("SFTP · {}", sf.label)),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(rgb(t.muted))
                                    .child(format!("{}@{}:{}", sf.username, sf.host, sf.port)),
                            ),
                    )
                    .child(
                        div()
                            .id(("set-sftp-open", idx))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(radii.control))
                            .bg(ui_style::surface(&t, t.panel))
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(rgb(t.accent))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.open_remote_sftp(sid.clone(), cx);
                                cx.stop_propagation();
                            }))
                            .child(l10n("打开", "開啟", "Open", "開く")),
                    )
                    .child(
                        div()
                            .id(("set-sftp-del", idx))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(radii.control))
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(rgb(0xef4444))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.preferences.update(cx, |st, cx| {
                                    st.change(
                                        |p| p.transfer.sftp_servers.retain(|x| x.id != sid_del),
                                        cx,
                                    );
                                });
                                s.sync_transfer_preferences(cx);
                                cx.stop_propagation();
                            }))
                            .child(l10n("删除", "刪除", "Delete", "削除")),
                    )
                    .into_any_element(),
            );
        }

        let servers_body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("settings-add-webdav")
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(radii.control))
                            .bg(rgb(t.accent))
                            .cursor_pointer()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.on_accent))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.open_add_server_modal(ServerModalKind::WebDav, cx);
                                cx.stop_propagation();
                            }))
                            .child(l10n("+ 添加 WebDAV 服务器", "+ 新增 WebDAV 伺服器", "+ Add WebDAV Server", "+ WebDAV サーバー追加")),
                    )
                    .child(
                        div()
                            .id("settings-add-sftp")
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(radii.control))
                            .bg(ui_style::surface(&t, t.canvas))
                            .border_1()
                            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.55)))
                            .cursor_pointer()
                            .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                            .text_size(px(12.))
                            .text_color(rgb(t.text))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.open_add_server_modal(ServerModalKind::Sftp, cx);
                                cx.stop_propagation();
                            }))
                            .child(l10n("+ 添加 SFTP 服务器", "+ 新增 SFTP 伺服器", "+ Add SFTP Server", "+ SFTP サーバー追加")),
                    ),
            )
            .when(server_rows.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(t.muted))
                        .child(l10n(
                            "支持连接公网/局域网自建 WebDAV（Alist、Nextcloud、群晖 NAS 等）与 OpenSSH SFTP 服务器，密码经 Windows DPAPI 加密保存。",
                            "支援連線公網/區域網路自建 WebDAV（Alist、Nextcloud、NAS 等）與 OpenSSH SFTP 伺服器，密碼經 Windows DPAPI 加密儲存。",
                            "Connect to WebDAV (Alist, Nextcloud, NAS) or SFTP servers. Passwords are protected via Windows DPAPI.",
                            "WebDAV（Alist、Nextcloud、NAS）および SFTP サーバーに接続できます。パスワードは Windows DPAPI で暗号化されます。",
                        )),
                )
            })
            .children(server_rows);

        self.settings_stack(cx)
            .child(self.settings_card(
                "settings-transfer-identity",
                l10n("本机身份与局域网服务（LocalSend v2.1 + FM-Link QUIC）", "本機身分與區域網路服務（LocalSend v2.1 + FM-Link QUIC）", "Device Identity & LAN Service", "デバイス ID と LAN 転送サービス"),
                width,
                identity_body,
                cx,
            ))
            .child(self.settings_card(
                "settings-transfer-access",
                l10n("远端共享访问控制（黑名单 / 白名单）", "遠端共享存取控制（黑名單 / 白名單）", "Remote Share Access Control (Blacklist / Whitelist)", "リモート共有アクセス制御（ブラック／ホワイトリスト）"),
                width,
                access_body,
                cx,
            ))
            .child(self.settings_card(
                "settings-transfer-trusted",
                l10n("已信任设备与远端权限", "已信任裝置與遠端權限", "Trusted Devices & Permissions", "信頼済みデバイスと権限"),
                width,
                trusted_body,
                cx,
            ))
            .child(self.settings_card(
                "settings-transfer-servers",
                l10n("公网与远程服务器（WebDAV / SFTP）", "公網與遠端伺服器（WebDAV / SFTP）", "Remote Servers (WebDAV / SFTP)", "リモートサーバー（WebDAV / SFTP）"),
                width,
                servers_body,
                cx,
            ))
            .into_any_element()
    }

    fn transfer_toggle_pill(
        &self,
        id: &'static str,
        checked: bool,
        t: &fm_contracts::ThemeSnapshot,
        on_toggle: fn(&mut Browser, &mut Context<Browser>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .w(px(40.))
            .h(px(22.))
            .p(px(2.))
            .rounded(px(999.))
            .cursor_pointer()
            .bg(if checked {
                Hsla::from(rgb(t.accent))
            } else {
                ui_style::surface(t, t.hover)
            })
            .flex()
            .items_center()
            .when(checked, |d| d.justify_end())
            .on_click(cx.listener(move |s, _, _, cx| {
                on_toggle(s, cx);
                cx.stop_propagation();
            }))
            .child(div().size(px(16.)).rounded(px(999.)).bg(rgb(0xffffff)))
            .into_any_element()
    }
}
