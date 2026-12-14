//! Native Settings Page for "设备与传输" (Category::Devices)
//! Built strictly with FilesMate's native settings components so Light/Dark mode,
//! typography, switches, segmented controls, borders, and rounded corners match
//! "常规" and "搜索与索引" 100%.

use crate::{
    Browser,
    transfer_ui::{
        HubTab, l10n, next_permission, permission_label, settings_perm_to_transfer,
        transfer_perm_to_settings,
    },
    ui_catalog::Glyph,
    ui_style,
};
use fm_settings::transfer::ShareAccessMode;
use gpui::{prelude::*, *};

const ID_ENABLED: u64 = 84100;
const ID_OPEN_HUB: u64 = 84101;
const ID_APPLY_ALIAS: u64 = 84102;
const ID_PICK_INBOX: u64 = 84103;
const ID_OPEN_INBOX: u64 = 84104;
const ID_TARGET_DEFAULT: u64 = 84105;
const ID_TARGET_ASK: u64 = 84106;
const ID_AUTO_ACCEPT: u64 = 84107;
const ID_REQUIRE_PIN: u64 = 84108;
const ID_SAVE_PIN: u64 = 84109;
const ID_MODE_BLACKLIST: u64 = 84110;
const ID_MODE_WHITELIST: u64 = 84111;
const ID_PICK_RULE_DIR: u64 = 84112;
const ID_ADD_RULE_PATH: u64 = 84113;
const ID_OPEN_SERVERS_HUB: u64 = 84114;
const ID_DRIVE_BASE: u64 = 84120;
const ID_RULE_REMOVE_BASE: u64 = 84200;
const ID_MANUAL_REMOVE_BASE: u64 = 84350;
const ID_TRUSTED_PERM_BASE: u64 = 84500;
const ID_TRUSTED_REMOVE_BASE: u64 = 84650;
const ID_WEBDAV_OPEN_BASE: u64 = 84800;
const ID_WEBDAV_DEL_BASE: u64 = 84880;
const ID_SFTP_OPEN_BASE: u64 = 84960;
const ID_SFTP_DEL_BASE: u64 = 85040;

impl Browser {
    pub(crate) fn render_settings_transfer_page(
        &mut self,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.preferences.read(cx).prefs.transfer.enabled {
            self.init_transfer_runtime(cx);
        }
        if !self.transfer_ui.settings_synced {
            self.sync_transfer_settings_inputs(cx);
        }

        let d = self.settings_design(cx);
        let inner = d.panel(width).content;
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let prefs_state = self.preferences.read(cx);
        let writable = prefs_state.sidebar_writable();
        let tp = prefs_state.prefs.transfer.clone();
        drop(prefs_state);

        let snap = self.transfer_ui.snapshot.clone();
        let is_blacklist = tp.access_mode == ShareAccessMode::Blacklist;
        let receive_dir = tp
            .default_receive_dir
            .clone()
            .unwrap_or_else(fm_transfer::default_receive_directory);
        let receive_dir_text = receive_dir.display().to_string();

        let alias_input = self.transfer_ui.settings_alias.clone();
        let pin_input = self.transfer_ui.settings_pin.clone();
        let custom_path_input = self.transfer_ui.settings_custom_path.clone();

        // Status subtitle (never shows ":0")
        let service_status_text = if !tp.enabled {
            l10n(
                "当前未开启；开启后将在侧栏显示「附近与远程」并启动局域网互传服务",
                "目前未開啟；開啟後將在側欄顯示「附近與遠端」並啟動區域網路互傳服務",
                "Disabled; turn on to show Nearby & Remote in sidebar and start LAN discovery",
                "無効です。オンにするとサイドバーに「周辺とリモート」が表示され LAN 検出を開始します",
            )
            .to_owned()
        } else if snap.running && snap.localsend_port > 0 && !snap.local_ip.is_empty() {
            fm_settings::localization::format("服务运行中 · 本机 {}:{} (LocalSend) · QUIC {}", &[("0", (snap.local_ip).to_string()), ("1", (snap.localsend_port).to_string()), ("2", (snap.fmlink_port).to_string())])
        } else if let Some(notice) = &snap.status_notice {
            fm_settings::localization::format("服务状态：{notice}", &[("notice", notice.to_string())])
        } else {
            l10n(
                "正在启动局域网发现与传输服务…",
                "正在啟動區域網路探索與傳輸服務…",
                "Starting LAN discovery & transfer runtime…",
                "LAN 検出と転送サービスを起動中…",
            )
            .to_owned()
        };

        // ── Card 1: 本机服务与接收设置 ──────────────────────────────────────────────
        let target_labels = [
            l10n("使用默认地址", "使用預設地址", "Default Folder", "既定フォルダー"),
            l10n("每次询问地址", "每次詢問地址", "Ask Every Time", "毎回確認する"),
        ];
        let target_seg_width = self.settings_choice_row_width(&target_labels, window, cx) + 12.;
        let target_group = ui_style::ChoiceGroup::new(
            "settings-transfer-target-mode",
            Some(if tp.ask_target_on_send { ID_TARGET_ASK } else { ID_TARGET_DEFAULT }),
            &t,
        )
        .segmented_track();
        let target_choices = div()
            .flex()
            .flex_wrap()
            .items_center()
            .p(px(3.))
            .gap(px(2.))
            .child(target_group.item(
                ID_TARGET_DEFAULT,
                self.settings_segment_radio_choice(
                    ID_TARGET_DEFAULT,
                    target_labels[0],
                    !tp.ask_target_on_send,
                    writable,
                    |s, cx| {
                        s.preferences.update(cx, |st, cx| {
                            st.change(|p| p.transfer.ask_target_on_send = false, cx);
                        });
                        s.sync_transfer_preferences(cx);
                    },
                    cx,
                ),
            ))
            .child(target_group.item(
                ID_TARGET_ASK,
                self.settings_segment_radio_choice(
                    ID_TARGET_ASK,
                    target_labels[1],
                    tp.ask_target_on_send,
                    writable,
                    |s, cx| {
                        s.preferences.update(cx, |st, cx| {
                            st.change(|p| p.transfer.ask_target_on_send = true, cx);
                        });
                        s.sync_transfer_preferences(cx);
                    },
                    cx,
                ),
            ));
        let target_control = self.settings_keyboard_choices(
            vec![ID_TARGET_DEFAULT, ID_TARGET_ASK],
            div().flex().items_center().child(target_group.finish(target_choices)),
            cx,
        );

        let receive_path_pill = {
            let tip = receive_dir_text.clone();
            let tip_theme = t.clone();
            div()
                .id("transfer-receive-dir-pill")
                .w_full()
                .min_w_0()
                .px(px(10.))
                .py(px(7.))
                .rounded(px(radii.control))
                .border_1()
                .border_color(rgb(ui_style::blend(t.border, t.panel, 0.56)))
                .bg(ui_style::surface(&t, t.canvas))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_color(rgb(t.muted))
                .tooltip(move |_, cx| {
                    cx.new(|_| ui_style::Hint {
                        text: tip.clone(),
                        theme: tip_theme.clone(),
                    })
                    .into()
                })
                .child(
                    div()
                        .size(px(22.))
                        .flex_none()
                        .rounded(px(radii.row))
                        .bg(rgba((t.accent << 8) | 0x16))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(ui_style::glyph(Glyph::Folder, 12., t.accent)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family("Consolas")
                        .child(crate::ui_elided_label::label(
                            receive_dir_text,
                            d.description,
                            crate::ui_elided_label::Elide::Middle,
                        )),
                )
        };

        let receive_note = format!(
            "{}{}",
            l10n("当前默认保存至：", "目前預設儲存至：", "Current inbox: ", "現在の保存先: "),
            receive_dir.to_string_lossy()
        );
        let receive_actions = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(self.settings_button(
                ID_PICK_INBOX,
                l10n("更改目录…", "變更目錄…", "Change…", "変更…"),
                writable,
                |s, cx| s.choose_transfer_receive_dir(cx),
                cx,
            ))
            .child(self.settings_button(
                ID_OPEN_INBOX,
                l10n("打开目录", "開啟目錄", "Open Folder", "開く"),
                true,
                |s, cx| s.open_transfer_receive_dir(cx),
                cx,
            ));

        let mut service_body = self
            .settings_stack(cx)
            .child(self.settings_content_row(
                l10n("启用跨设备文件传输", "啟用跨裝置檔案傳輸", "Enable Cross-Device Transfer", "クロスデバイス転送を有効にする"),
                &service_status_text,
                inner,
                d.toggle_width,
                self.settings_toggle_available(
                    ID_ENABLED,
                    l10n("启用跨设备文件传输", "啟用跨裝置檔案傳輸", "Enable Cross-Device Transfer", "クロスデバイス転送を有効にする"),
                    tp.enabled,
                    writable,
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
            .when(tp.enabled, |col| {
                col.child(self.settings_divider(cx)).child(self.settings_content_row(
                    l10n("独立悬浮快传窗口", "獨立懸浮快傳視窗", "Floating Transfer Hub", "フローティング転送ウィンドウ"),
                    l10n(
                        "可自由拖拽位置与置顶，支持多设备选择、直接拖入发送、手机扫码与 WebDAV / SFTP",
                        "可自由拖曳位置與置頂，支援多裝置選擇、直接拖入傳送、手機掃碼與 WebDAV / SFTP",
                        "Draggable, pinnable window for multi-device drag-drop, QR Web Drop, and WebDAV/SFTP",
                        "ドラッグ移動・最前面固定対応。複数デバイス選択、ドロップ送信、QR、WebDAV/SFTP を統合",
                    ),
                    inner,
                    156.,
                    self.settings_primary_button(
                        ID_OPEN_HUB,
                        l10n("打开快传窗口", "開啟快傳視窗", "Open Transfer Hub", "転送ウィンドウを開く"),
                        true,
                        |s, cx| s.open_transfer_hub_window(Vec::new(), HubTab::Send, cx),
                        cx,
                    ),
                    cx,
                ))
            })
            .child(self.settings_divider(cx))
            .child(self.settings_content_row(
                l10n("本机设备名称", "本機裝置名稱", "Device Name", "デバイス名"),
                l10n(
                    "局域网内其他 FilesMate 或 LocalSend 设备看到本机时显示的名称",
                    "區域網路內其他 FilesMate 或 LocalSend 裝置看到本機時顯示的名稱",
                    "Name shown to nearby FilesMate and LocalSend devices",
                    "同一 LAN の FilesMate / LocalSend に表示される名前",
                ),
                inner,
                268.,
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().w(px(184.)).h(px(d.control_height)).child(alias_input))
                    .child(self.settings_button(
                        ID_APPLY_ALIAS,
                        l10n("应用", "套用", "Apply", "適用"),
                        writable,
                        |s, cx| {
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
                                s.record_transfer_notice(fm_settings::localization::tr("已更新本机设备名称").into(), cx);
                            }
                        },
                        cx,
                    ))
                    .into_any_element(),
                cx,
            ))
            .child(self.settings_divider(cx))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .py(px(d.row_padding))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.))
                                    .child(self.settings_subtitle(
                                        l10n("默认接收文件夹", "預設接收資料夾", "Default Receive Folder", "既定の受信フォルダー"),
                                        cx,
                                    ))
                                    .child(self.settings_note(&receive_note, cx)),
                            )
                            .child(receive_actions),
                    )
                    .child(receive_path_pill),
            )
            .child(self.settings_divider(cx))
            .child(self.settings_content_row(
                l10n("发送目标目录策略", "傳送目標目錄策略", "Send Target Folder", "送信先フォルダー設定"),
                l10n(
                    "默认将拖入的文件直接发往对方默认接收目录；选择「每次询问」后发送前会先选择目标目录",
                    "預設將拖入的檔案直接發往對方預設接收目錄；選擇「每次詢問」後傳送前會先選擇目標目錄",
                    "Send directly to receiver's default inbox, or prompt to choose a folder each time",
                    "既定フォルダーへ直接送信するか、送信前に毎回保存先を選択するかを設定します",
                ),
                inner,
                target_seg_width,
                target_control.into_any_element(),
                cx,
            ))
            .child(self.settings_divider(cx))
            .child(self.settings_content_row(
                l10n("受信任设备自动接收", "受信任裝置自動接收", "Auto-accept from trusted devices", "信頼済みデバイスを自動受信"),
                l10n(
                    "已信任的电脑或手机发来文件时免弹窗确认，直接保存到默认接收目录",
                    "已信任的電腦或手機傳來檔案時免彈窗確認，直接儲存到預設接收目錄",
                    "Save incoming transfers from trusted peers automatically without prompting",
                    "信頼済みデバイスからのファイルを確認なしで既定フォルダーに保存します",
                ),
                inner,
                d.toggle_width,
                self.settings_toggle_available(
                    ID_AUTO_ACCEPT,
                    l10n("受信任设备自动接收", "受信任裝置自動接收", "Auto-accept from trusted devices", "信頼済みデバイスを自動受信"),
                    tp.auto_accept_trusted,
                    writable,
                    |s, cx| {
                        s.preferences.update(cx, |st, cx| {
                            st.change(|p| p.transfer.auto_accept_trusted = !p.transfer.auto_accept_trusted, cx);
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
                    "开启后通过 LocalSend 向本机发送文件时需输入匹配的 PIN 码",
                    "開啟後透過 LocalSend 向本機傳送檔案時需輸入符合的 PIN 碼",
                    "Require a matching PIN code for incoming LocalSend transfers",
                    "LocalSend 受信時に一致する PIN コードの入力を要求します",
                ),
                inner,
                d.toggle_width,
                self.settings_toggle_available(
                    ID_REQUIRE_PIN,
                    l10n("接收 PIN 码保护", "接收 PIN 碼保護", "Require Receive PIN", "受信 PIN 保護"),
                    tp.require_pin,
                    writable,
                    |s, cx| {
                        s.preferences.update(cx, |st, cx| {
                            st.change(|p| p.transfer.require_pin = !p.transfer.require_pin, cx);
                        });
                        s.sync_transfer_preferences(cx);
                    },
                    cx,
                ),
                cx,
            ));

        if tp.require_pin {
            service_body = service_body.child(
                div()
                    .w_full()
                    .pb(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(self.settings_note(
                        l10n("当前 PIN 码：", "目前 PIN 碼：", "PIN code:", "PIN コード:"),
                        cx,
                    ))
                    .child(div().w(px(140.)).h(px(d.control_height)).child(pin_input))
                    .child(self.settings_button(
                        ID_SAVE_PIN,
                        l10n("保存 PIN", "儲存 PIN", "Save PIN", "PIN を保存"),
                        writable,
                        |s, cx| {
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
                            s.record_transfer_notice(fm_settings::localization::tr("已保存 PIN 码").into(), cx);
                        },
                        cx,
                    )),
            );
        }

        // ── Card 2: 远端访问控制（黑名单默认 / 白名单）──────────────────────────────
        let mode_labels = [
            l10n("黑名单模式（默认）", "黑名單模式（預設）", "Blacklist (Default)", "ブラックリスト（既定）"),
            l10n("白名单模式", "白名單模式", "Whitelist", "ホワイトリスト"),
        ];
        let mode_seg_width = self.settings_choice_row_width(&mode_labels, window, cx) + 12.;
        let mode_group = ui_style::ChoiceGroup::new(
            "settings-transfer-access-mode",
            Some(if is_blacklist { ID_MODE_BLACKLIST } else { ID_MODE_WHITELIST }),
            &t,
        )
        .segmented_track();
        let mode_choices = div()
            .flex()
            .flex_wrap()
            .items_center()
            .p(px(3.))
            .gap(px(2.))
            .child(mode_group.item(
                ID_MODE_BLACKLIST,
                self.settings_segment_radio_choice(
                    ID_MODE_BLACKLIST,
                    mode_labels[0],
                    is_blacklist,
                    writable,
                    |s, cx| {
                        s.preferences.update(cx, |st, cx| {
                            st.change(|p| p.transfer.access_mode = ShareAccessMode::Blacklist, cx);
                        });
                        s.sync_transfer_preferences(cx);
                    },
                    cx,
                ),
            ))
            .child(mode_group.item(
                ID_MODE_WHITELIST,
                self.settings_segment_radio_choice(
                    ID_MODE_WHITELIST,
                    mode_labels[1],
                    !is_blacklist,
                    writable,
                    |s, cx| {
                        s.preferences.update(cx, |st, cx| {
                            st.change(|p| p.transfer.access_mode = ShareAccessMode::Whitelist, cx);
                        });
                        s.sync_transfer_preferences(cx);
                    },
                    cx,
                ),
            ));
        let mode_control = self.settings_keyboard_choices(
            vec![ID_MODE_BLACKLIST, ID_MODE_WHITELIST],
            div().flex().items_center().child(mode_group.finish(mode_choices)),
            cx,
        );

        let drives = fm_transfer::enumerate_local_drives();
        let drive_chips: Vec<AnyElement> = drives.into_iter().enumerate().map(|(idx, (letter, path, _, _))| {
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
            // In blacklist mode: checked = allowed (not in blacklist); unchecked = blocked.
            // In whitelist mode: checked = allowed (in whitelist).
            let allowed = if is_blacklist { !marked } else { marked };
            let label = format!("{letter}:");
            let path_toggle = path.clone();
            let letter_toggle = letter.clone();
            self.settings_available_choice(
                ID_DRIVE_BASE + idx as u64,
                &label,
                allowed,
                writable,
                move |s, cx| {
                    let target_key = fm_transfer::sanitize::normalize_compare_key(&path_toggle);
                    s.preferences.update(cx, |st, cx| {
                        st.change(
                            |p| {
                                if p.transfer.access_mode == ShareAccessMode::Blacklist {
                                    if let Some(pos) = p.transfer.blacklist_paths.iter().position(|x| {
                                        fm_transfer::sanitize::normalize_compare_key(x) == target_key
                                    }) {
                                        p.transfer.blacklist_paths.remove(pos);
                                    } else {
                                        p.transfer.blacklist_paths.push(path_toggle.clone());
                                    }
                                } else if let Some(pos) = p.transfer.whitelist_roots.iter().position(|r| {
                                    fm_transfer::sanitize::normalize_compare_key(&r.path) == target_key
                                }) {
                                    p.transfer.whitelist_roots.remove(pos);
                                } else {
                                    p.transfer.whitelist_roots.push(
                                        fm_settings::transfer::SharedRootSetting {
                                            id: format!("drive-{}", letter_toggle.to_ascii_lowercase()),
                                            label: format!("{letter_toggle}:"),
                                            path: path_toggle.clone(),
                                        },
                                    );
                                }
                            },
                            cx,
                        );
                    });
                    s.sync_transfer_preferences(cx);
                },
                cx,
            )
        }).collect();

        let custom_rules: Vec<AnyElement> = if is_blacklist {
            tp.blacklist_paths
                .iter()
                .enumerate()
                .map(|(idx, path)| {
                    let path_rm = path.clone();
                    let text = fm_settings::localization::format("禁止访问：{}", &[("0", (path.display()).to_string())]);
                    self.transfer_native_item_row(
                        &text,
                        "",
                        Glyph::Shield,
                        0xef4444,
                        vec![self.settings_button(
                            ID_RULE_REMOVE_BASE + idx as u64,
                            l10n("移除", "移除", "Remove", "削除"),
                            writable,
                            move |s, cx| {
                                let k = fm_transfer::sanitize::normalize_compare_key(&path_rm);
                                s.preferences.update(cx, |st, cx| {
                                    st.change(
                                        |p| {
                                            p.transfer.blacklist_paths.retain(|x| {
                                                fm_transfer::sanitize::normalize_compare_key(x) != k
                                            });
                                        },
                                        cx,
                                    );
                                });
                                s.sync_transfer_preferences(cx);
                            },
                            cx,
                        )],
                        cx,
                    )
                })
                .collect()
        } else {
            tp.whitelist_roots
                .iter()
                .enumerate()
                .map(|(idx, root)| {
                    let id_rm = root.id.clone();
                    let text = fm_settings::localization::format("允许访问：{} ({})", &[("0", (root.label).to_string()), ("1", (root.path.display()).to_string())]);
                    self.transfer_native_item_row(
                        &text,
                        "",
                        Glyph::Folder,
                        0x10b981,
                        vec![self.settings_button(
                            ID_RULE_REMOVE_BASE + idx as u64,
                            l10n("移除", "移除", "Remove", "削除"),
                            writable,
                            move |s, cx| {
                                s.preferences.update(cx, |st, cx| {
                                    st.change(
                                        |p| p.transfer.whitelist_roots.retain(|r| r.id != id_rm),
                                        cx,
                                    );
                                });
                                s.sync_transfer_preferences(cx);
                            },
                            cx,
                        )],
                        cx,
                    )
                })
                .collect()
        };

        let access_body = self
            .settings_stack(cx)
            .child(self.settings_content_row(
                l10n("访问控制模式", "存取控制模式", "Access Control Mode", "アクセス制御モード"),
                if is_blacklist {
                    l10n(
                        "黑名单模式：下方勾选的磁盘允许已配对设备访问，取消勾选或添加到列表的目录将被禁止访问。",
                        "黑名單模式：下方勾選的磁碟允許已配對裝置存取，取消勾選或新增至清單的目錄將被禁止存取。",
                        "Blacklist mode: checked drives are accessible to paired peers; unchecked or listed paths are blocked.",
                        "ブラックリスト：チェックされたドライブのみ許可し、一覧のフォルダーを拒否します。",
                    )
                } else {
                    l10n(
                        "白名单模式：仅允许已配对设备访问下方明确勾选的磁盘、添加的目录及默认接收目录。",
                        "白名單模式：僅允許已配對裝置存取下方明確勾選的磁碟、新增的目錄及預設接收目錄。",
                        "Whitelist mode: paired peers can only access explicitly checked drives, listed paths, and the inbox.",
                        "ホワイトリスト：明示的に許可したドライブとフォルダーのみアクセス可能です。",
                    )
                },
                inner,
                mode_seg_width,
                mode_control.into_any_element(),
                cx,
            ))
            .child(self.settings_divider(cx))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(d.card_gap / 2.))
                    .child(self.settings_subtitle(
                        l10n("允许远端访问的磁盘", "允許遠端存取的磁碟", "Allowed Local Drives", "アクセス許可ドライブ"),
                        cx,
                    ).mr(px(6.)))
                    .children(drive_chips),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().h(px(d.control_height)).child(custom_path_input))
                    .child(self.settings_button(
                        ID_PICK_RULE_DIR,
                        l10n("选择文件夹…", "選擇資料夾…", "Browse…", "参照…"),
                        writable,
                        |s, cx| s.choose_transfer_access_dir(cx),
                        cx,
                    ))
                    .child(self.settings_button(
                        ID_ADD_RULE_PATH,
                        if is_blacklist {
                            l10n("加入黑名单", "加入黑名單", "Block Path", "拒否に追加")
                        } else {
                            l10n("加入白名单", "加入白名單", "Allow Path", "許可に追加")
                        },
                        writable,
                        |s, cx| s.add_transfer_custom_access_path(cx),
                        cx,
                    )),
            )
            .children(custom_rules);

        // ── Card 3: 已保存 IP 与已信任设备 ────────────────────────────────────────
        let manual_rows: Vec<AnyElement> = tp
            .saved_manual_peers
            .iter()
            .enumerate()
            .map(|(idx, addr)| {
                let addr_rm = addr.clone();
                self.transfer_native_item_row(
                    addr,
                    l10n("固定 IP 设备 · 自动周期扫描在线状态", "固定 IP 裝置 · 自動週期掃描連線狀態", "Saved IP · auto-probed", "保存済み IP・自動検出"),
                    Glyph::Devices,
                    t.accent,
                    vec![self.settings_button(
                        ID_MANUAL_REMOVE_BASE + idx as u64,
                        l10n("移除", "移除", "Remove", "削除"),
                        writable,
                        move |s, cx| {
                            s.preferences.update(cx, |st, cx| {
                                st.change(|p| p.transfer.saved_manual_peers.retain(|a| a != &addr_rm), cx);
                            });
                            s.sync_transfer_preferences(cx);
                        },
                        cx,
                    )],
                    cx,
                )
            })
            .collect();

        let trusted_rows: Vec<AnyElement> = tp
            .trusted_peers
            .iter()
            .enumerate()
            .map(|(idx, peer)| {
                let fp_perm = peer.fingerprint.clone();
                let fp_rm = peer.fingerprint.clone();
                let current_perm = settings_perm_to_transfer(peer.permission);
                let detail = format!(
                    "{} · {}",
                    peer.last_ip.as_deref().unwrap_or(fm_settings::localization::tr("局域网设备")),
                    &peer.fingerprint[..peer.fingerprint.len().min(12)]
                );
                self.transfer_native_item_row(
                    &peer.alias,
                    &detail,
                    Glyph::DesktopPc,
                    0x10b981,
                    vec![
                        self.settings_button(
                            ID_TRUSTED_PERM_BASE + idx as u64,
                            permission_label(current_perm),
                            writable,
                            move |s, cx| {
                                let next = transfer_perm_to_settings(next_permission(current_perm));
                                s.preferences.update(cx, |st, cx| {
                                    st.change(
                                        |p| {
                                            if let Some(tp) = p
                                                .transfer
                                                .trusted_peers
                                                .iter_mut()
                                                .find(|x| x.fingerprint == fp_perm)
                                            {
                                                tp.permission = next;
                                            }
                                        },
                                        cx,
                                    );
                                });
                                s.sync_transfer_preferences(cx);
                            },
                            cx,
                        ),
                        self.settings_button(
                            ID_TRUSTED_REMOVE_BASE + idx as u64,
                            l10n("取消信任", "取消信任", "Revoke", "解除"),
                            writable,
                            move |s, cx| {
                                s.preferences.update(cx, |st, cx| {
                                    st.change(
                                        |p| p.transfer.trusted_peers.retain(|x| x.fingerprint != fp_rm),
                                        cx,
                                    );
                                });
                                s.sync_transfer_preferences(cx);
                            },
                            cx,
                        ),
                    ],
                    cx,
                )
            })
            .collect();

        let trusted_body = self
            .settings_stack(cx)
            .when(manual_rows.is_empty() && trusted_rows.is_empty(), |d| {
                d.child(self.settings_note(
                    l10n(
                        "尚未添加固定 IP 或配对设备。可在「快传」窗口中添加对方 IP 或点击「远端浏览」完成首次配对。",
                        "尚未新增固定 IP 或配對裝置。可在「快傳」視窗中新增對方 IP 或點擊「遠端瀏覽」完成首次配對。",
                        "No saved IPs or paired devices yet. Add an IP or start pairing from the Transfer Hub.",
                        "保存済み IP やペアリング済みデバイスはまだありません。転送ウィンドウから追加できます。",
                    ),
                    cx,
                ))
            })
            .children(manual_rows)
            .children(trusted_rows);

        // ── Card 4: 远程服务器（WebDAV / SFTP）────────────────────────────────────
        let mut server_rows: Vec<AnyElement> = Vec::new();
        for (idx, srv) in tp.webdav_servers.iter().enumerate() {
            let sid_open = srv.id.clone();
            let sid_del = srv.id.clone();
            server_rows.push(self.transfer_native_item_row(
                &srv.label,
                &format!("WebDAV · {}", srv.url),
                Glyph::Files,
                0x3b82f6,
                vec![
                    self.settings_button(
                        ID_WEBDAV_OPEN_BASE + idx as u64,
                        l10n("远端浏览", "遠端瀏覽", "Browse", "閲覧"),
                        true,
                        move |s, cx| s.open_remote_webdav(sid_open.clone(), cx),
                        cx,
                    ),
                    self.settings_button(
                        ID_WEBDAV_DEL_BASE + idx as u64,
                        l10n("删除", "刪除", "Delete", "削除"),
                        writable,
                        move |s, cx| {
                            s.preferences.update(cx, |st, cx| {
                                st.change(|p| p.transfer.webdav_servers.retain(|x| x.id != sid_del), cx);
                            });
                            s.sync_transfer_preferences(cx);
                        },
                        cx,
                    ),
                ],
                cx,
            ));
        }
        for (idx, srv) in tp.sftp_servers.iter().enumerate() {
            let sid_open = srv.id.clone();
            let sid_del = srv.id.clone();
            server_rows.push(self.transfer_native_item_row(
                &srv.label,
                &format!("SFTP · {}@{}:{}", srv.username, srv.host, srv.port),
                Glyph::Files,
                0x8b5cf6,
                vec![
                    self.settings_button(
                        ID_SFTP_OPEN_BASE + idx as u64,
                        l10n("远端浏览", "遠端瀏覽", "Browse", "閲覧"),
                        true,
                        move |s, cx| s.open_remote_sftp(sid_open.clone(), cx),
                        cx,
                    ),
                    self.settings_button(
                        ID_SFTP_DEL_BASE + idx as u64,
                        l10n("删除", "刪除", "Delete", "削除"),
                        writable,
                        move |s, cx| {
                            s.preferences.update(cx, |st, cx| {
                                st.change(|p| p.transfer.sftp_servers.retain(|x| x.id != sid_del), cx);
                            });
                            s.sync_transfer_preferences(cx);
                        },
                        cx,
                    ),
                ],
                cx,
            ));
        }

        let servers_body = self
            .settings_stack(cx)
            .child(self.settings_content_row(
                l10n("连接公网或局域网服务器", "連線公網或區域網路伺服器", "Connect WebDAV / SFTP Servers", "WebDAV / SFTP サーバー接続"),
                l10n(
                    "密码使用 Windows DPAPI 本机加密存储；连接后可在主窗口右侧远端抽屉直接浏览与双向复制",
                    "密碼使用 Windows DPAPI 本機加密儲存；連線後可在主視窗右側遠端抽屜直接瀏覽與雙向複製",
                    "Passwords are encrypted via Windows DPAPI; browse connected servers in the right Remote Drawer",
                    "パスワードは Windows DPAPI で暗号化保存され、右ドロワーから直接閲覧できます",
                ),
                inner,
                168.,
                self.settings_button(
                    ID_OPEN_SERVERS_HUB,
                    l10n("添加 / 管理服务器", "新增 / 管理伺服器", "Manage Servers", "サーバーを管理"),
                    true,
                    |s, cx| s.open_transfer_hub_window(Vec::new(), HubTab::Servers, cx),
                    cx,
                ),
                cx,
            ))
            .children(server_rows);

        self.settings_sections(cx)
            .child(self.settings_card_with_icon(
                "transfer-service",
                l10n("跨设备传输与接收", "跨裝置傳輸與接收", "Device Transfer & Inbox", "デバイス転送と受信"),
                Some(Glyph::Share),
                width,
                service_body,
                cx,
            ))
            .child(self.settings_card_with_icon(
                "transfer-access",
                l10n("远端访问控制（黑名单 / 白名单）", "遠端存取控制（黑名單 / 白名單）", "Remote Access Control", "リモートアクセス制御"),
                Some(Glyph::Shield),
                width,
                access_body,
                cx,
            ))
            .child(self.settings_card_with_icon(
                "transfer-trusted",
                l10n("固定 IP 与已信任设备", "固定 IP 與已信任裝置", "Saved IPs & Trusted Devices", "保存済み IP と信頼済みデバイス"),
                Some(Glyph::Devices),
                width,
                trusted_body,
                cx,
            ))
            .child(self.settings_card_with_icon(
                "transfer-servers",
                l10n("远程服务器（WebDAV / SFTP）", "遠端伺服器（WebDAV / SFTP）", "Remote Servers (WebDAV / SFTP)", "リモートサーバー (WebDAV / SFTP)"),
                Some(Glyph::Files),
                width,
                servers_body,
                cx,
            ))
            .into_any_element()
    }

    fn transfer_native_item_row(
        &self,
        title: &str,
        detail: &str,
        icon: Glyph,
        tint: u32,
        actions: Vec<AnyElement>,
        cx: &App,
    ) -> AnyElement {
        let t = self.theme.read(cx);
        let d = self.settings_design(cx);
        let radii = ui_style::CornerRadii::new(t);
        div()
            .w_full()
            .min_w_0()
            .px(px(12.))
            .py(px(9.))
            .rounded(px(radii.control))
            .border_1()
            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.56)))
            .bg(ui_style::surface(t, t.canvas))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .size(px(26.))
                    .flex_none()
                    .rounded(px(radii.row))
                    .bg(rgba((tint << 8) | 0x18))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui_style::glyph(icon, 13., tint)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(d.field))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.text))
                            .child(title.to_owned()),
                    )
                    .when(!detail.is_empty(), |col| {
                        col.child(
                            div()
                                .truncate()
                                .text_size(px(d.description))
                                .text_color(rgb(t.muted))
                                .child(detail.to_owned()),
                        )
                    }),
            )
            .child(div().flex_none().flex().items_center().gap(px(6.)).children(actions))
            .into_any_element()
    }

    fn choose_transfer_receive_dir(&mut self, cx: &mut Context<Self>) {
        let response = crate::file_dialog::prompt_for_paths(
            PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some(
                    l10n("选择默认接收文件夹", "選擇預設接收資料夾", "Choose Default Receive Folder", "既定の受信フォルダーを選択")
                        .into(),
                ),
            },
            cx,
        );
        cx.spawn(async move |host, cx| {
            let picked = match response.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            if let Some(dir) = picked {
                let _ = host.update(cx, |s, cx| {
                    s.preferences.update(cx, |st, cx| {
                        st.change(|p| p.transfer.default_receive_dir = Some(dir.clone()), cx);
                    });
                    s.sync_transfer_preferences(cx);
                    s.record_transfer_notice(fm_settings::localization::format("默认接收目录已更新：{}", &[("0", (dir.display()).to_string())]), cx);
                });
            }
        })
        .detach();
    }

    fn open_transfer_receive_dir(&mut self, cx: &mut Context<Self>) {
        let dir = self
            .preferences
            .read(cx)
            .prefs
            .transfer
            .default_receive_dir
            .clone()
            .unwrap_or_else(fm_transfer::default_receive_directory);
        let _ = std::fs::create_dir_all(&dir);
        self.open_transfer_directory_tab(dir, cx);
    }

    fn choose_transfer_access_dir(&mut self, cx: &mut Context<Self>) {
        let is_blacklist =
            self.preferences.read(cx).prefs.transfer.access_mode == ShareAccessMode::Blacklist;
        let response = crate::file_dialog::prompt_for_paths(
            PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some(
                    if is_blacklist {
                        l10n("选择要禁止远端访问的文件夹", "選擇要禁止遠端存取的資料夾", "Choose Folder to Block", "拒否するフォルダーを選択")
                    } else {
                        l10n("选择要允许远端访问的文件夹", "選擇要允許遠端存取的資料夾", "Choose Folder to Allow", "許可するフォルダーを選択")
                    }
                    .into(),
                ),
            },
            cx,
        );
        cx.spawn(async move |host, cx| {
            let picked = match response.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            if let Some(path) = picked {
                let _ = host.update(cx, |s, cx| {
                    s.add_transfer_access_path_value(path, cx);
                });
            }
        })
        .detach();
    }

    fn add_transfer_custom_access_path(&mut self, cx: &mut Context<Self>) {
        let raw = self
            .transfer_ui
            .settings_custom_path
            .read(cx)
            .buffer
            .text
            .trim()
            .to_owned();
        if raw.is_empty() {
            return;
        }
        let path = std::path::PathBuf::from(&raw);
        if !path.is_absolute() {
            self.record_transfer_notice(fm_settings::localization::tr("请输入完整绝对路径，例如 D:\\Work").into(), cx);
            return;
        }
        self.transfer_ui.settings_custom_path.update(cx, |inp, cx| {
            inp.buffer.text.clear();
            inp.buffer.selection = 0..0;
            cx.notify();
        });
        self.add_transfer_access_path_value(path, cx);
    }

    fn add_transfer_access_path_value(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        let key = fm_transfer::sanitize::normalize_compare_key(&path);
        self.preferences.update(cx, |st, cx| {
            st.change(
                |p| {
                    if p.transfer.access_mode == ShareAccessMode::Blacklist {
                        if !p
                            .transfer
                            .blacklist_paths
                            .iter()
                            .any(|x| fm_transfer::sanitize::normalize_compare_key(x) == key)
                        {
                            p.transfer.blacklist_paths.push(path.clone());
                        }
                    } else if !p
                        .transfer
                        .whitelist_roots
                        .iter()
                        .any(|r| fm_transfer::sanitize::normalize_compare_key(&r.path) == key)
                    {
                        let label = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.display().to_string());
                        p.transfer
                            .whitelist_roots
                            .push(fm_settings::transfer::SharedRootSetting {
                                id: format!("root-{}", p.transfer.whitelist_roots.len() + 1),
                                label,
                                path: path.clone(),
                            });
                    }
                },
                cx,
            );
        });
        self.sync_transfer_preferences(cx);
    }
}
